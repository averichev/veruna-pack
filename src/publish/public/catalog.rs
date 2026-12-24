//! Releases reserves a version across the application, but latest is per target and role.
use super::*;
use semver::Version;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Page {
    items: Vec<Latest>,
    limit: usize,
    offset: usize,
    total: usize,
}

// serde's BTreeMap silently overwrites duplicate keys. Reject ambiguous manifests.
pub(super) type Roles = Unique<Unique<Latest>>;
pub(super) struct Unique<T>(BTreeMap<String, T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Unique<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
            type Value = Unique<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("объект без повторяющихся ключей")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut values = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if values.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("Повтор ключа в манифесте"));
                    }
                }
                Ok(Unique(values))
            }
        }
        d.deserialize_map(Visitor(std::marker::PhantomData))
    }
}

#[derive(Default, PartialEq, Serialize)]
pub(in crate::publish) struct Catalog {
    pub versions: Vec<Version>,
    pub latest: BTreeMap<String, Version>,
    // Retain full metadata only for the current releases and the requested version.
    #[serde(skip)]
    pub(super) entries: BTreeMap<String, Latest>,
}

impl Catalog {
    pub fn read(agent: &Agent, base: &str, slug: &str, candidate: Option<&str>) -> Result<Self> {
        let doc = manifest(agent, base, slug)?;
        let mut catalog = Self::default();
        let mut offset = 0;
        let mut total = None;
        let mut seen = BTreeSet::new();
        loop {
            let url = format!(
                "{base}/api/v1/public/applications/{slug}/releases?limit=20&offset={offset}"
            );
            let bytes = get(agent, &url)?
                .with_config()
                .limit(2 * 1024 * 1024)
                .read_to_vec()?;
            let page: Page = serde_json::from_slice(&bytes)
                .map_err(|_| anyhow::anyhow!("Неверная публичная история Releases"))?;
            ensure!(
                page.offset == offset
                    && page.limit == 20
                    && page.total <= 100_000
                    && page.items.len() == (page.total.saturating_sub(offset)).min(20)
                    && total.is_none_or(|t| t == page.total),
                "Состав истории изменился, повторите проверку"
            );
            total = Some(page.total);
            offset += page.items.len();
            if catalog.versions.is_empty() {
                ensure!(
                    doc.releases.len() == usize::from(page.total != 0),
                    "Манифест и история расходятся по наличию выпусков"
                );
                if let Some(first) = doc.releases.first() {
                    check_projection(first, &page.items[0], None)?;
                }
            }
            for entry in page.items {
                catalog.add(entry, &doc.latest_by_type, &mut seen, candidate)?;
            }
            if offset == page.total {
                break;
            }
        }
        for (role, targets) in doc.latest_by_type.0 {
            for target in targets.0.into_keys() {
                ensure!(
                    seen.contains(&(role.clone(), target)),
                    "Текущая версия в манифесте отсутствует в истории"
                );
            }
        }
        Ok(catalog)
    }

    fn add(
        &mut self,
        mut entry: Latest,
        roles: &Roles,
        seen: &mut BTreeSet<(String, String)>,
        candidate: Option<&str>,
    ) -> Result<()> {
        let version = Version::parse(&entry.version).context("Неверная версия в истории")?;
        ensure!(
            self.versions
                .last()
                .is_none_or(|last| last.cmp_precedence(&version).is_gt()),
            "История изменилась или содержит повтор версии"
        );
        ensure!(
            !entry.artifacts.is_empty(),
            "В истории есть выпуск без файлов"
        );
        let mut retain = Some(entry.version.as_str()) == candidate;
        // The history is sorted by descending SemVer precedence. The first stable
        // occurrence of each role/target must match the independent manifest view.
        if version.pre.is_empty() {
            for i in 0..entry.artifacts.len() {
                let file = &entry.artifacts[i];
                let key = (file.purpose.clone(), file.target.clone());
                if !seen.insert(key.clone()) {
                    continue;
                }
                self.latest
                    .entry(key.1.clone())
                    .or_insert_with(|| version.clone());
                retain = true;
                // Tauri updaters only appear in the history.
                if key.0 != "updater" {
                    let latest = roles
                        .0
                        .get(&key.0)
                        .and_then(|targets| targets.0.get(&key.1))
                        .context("Нет текущей роли или платформы в манифесте")?;
                    check_projection(latest, &entry, Some(&key))?;
                    for item in &latest.artifacts {
                        if let Some(jws) = &item.signed_metadata {
                            ensure!(key.0 == "executable", "Неожиданная подпись в манифесте");
                            let artifact = entry
                                .artifacts
                                .iter_mut()
                                .find(|f| f.id == item.id)
                                .context("Нет файла с подписью")?;
                            artifact.signed_metadata = Some(jws.clone());
                        }
                    }
                }
            }
        }
        self.versions.push(version);
        if retain {
            self.entries.insert(entry.version.clone(), entry);
        }
        Ok(())
    }

    pub fn is_current(&self, bundle: &Bundle) -> bool {
        bundle
            .release
            .artifacts
            .iter()
            .all(|a| self.latest.get(&a.target) == bundle.plan.version.as_ref())
    }

    pub fn check_version<'a>(
        &self,
        version: &Version,
        targets: impl Iterator<Item = &'a str>,
    ) -> Result<()> {
        ensure!(
            !self
                .versions
                .iter()
                .any(|v| v.cmp_precedence(version).is_eq()),
            "Версия {version} уже занята в Релизах. Дополнить её через API нельзя"
        );
        for target in targets {
            if let Some(latest) = self.latest.get(target) {
                ensure!(
                    version.cmp_precedence(latest).is_gt(),
                    "Понижение версии запрещено. На сервере {target} {latest}"
                );
            }
        }
        Ok(())
    }

    pub fn allow(&self, bundle: &Bundle) -> Result<()> {
        self.check_version(
            bundle.plan.version.as_ref().unwrap(),
            bundle.release.artifacts.iter().map(|a| a.target.as_str()),
        )
    }

    pub fn verify(&self, agent: &Agent, bundle: &Bundle, receipt: Option<u64>) -> Result<()> {
        let version = &bundle.release.version;
        let entry = self
            .entries
            .get(version)
            .context("Выпуск не найден в истории")?;
        entry.validate_time(receipt)?;
        ensure!(
            entry.notes == bundle.release.notes.trim()
                && entry.artifacts.len() == bundle.release.artifacts.len(),
            "У опубликованной версии другое описание или состав"
        );
        let mut ids = BTreeSet::new();
        let mut downloads = Vec::new();
        for a in &bundle.release.artifacts {
            let f = entry
                .artifacts
                .iter()
                .find(|f| {
                    f.target == a.target
                        && f.purpose == a.distribution_role
                        && f.format == a.file_type
                })
                .context("Отсутствует ожидаемый файл в истории")?;
            ensure!(
                ids.insert(&f.id)
                    && f.size_bytes == a.size_bytes
                    && f.sha256 == a.sha256
                    && f.filename.as_ref() == Some(&a.filename),
                "Другая сборка в Релизах. Не совпадает {}",
                a.filename
            );
            if a.standalone_signature.is_some()
                && self.latest.get(&a.target) == bundle.plan.version.as_ref()
            {
                let jws =
                    std::fs::read_to_string(bundle.dir.path().join(format!("{}.jws", a.filename)))?;
                ensure!(
                    f.signed_metadata.as_deref() == Some(jws.trim()),
                    "В манифесте другая JWS"
                );
            }
            let url = remote::checked_url(
                f,
                bundle.origin.as_deref().context("Нет адреса Релизов")?,
                &bundle.slug,
                version,
            )?;
            downloads.push((a, url));
        }
        for (a, url) in downloads {
            compare(get(agent, &url)?, bundle, a)
                .with_context(|| format!("Проверка {}", a.filename))?;
        }
        Ok(())
    }
}

fn check_projection(view: &Latest, entry: &Latest, key: Option<&(String, String)>) -> Result<()> {
    let files = entry
        .artifacts
        .iter()
        .filter(|a| key.is_none_or(|(role, target)| *role == a.purpose && *target == a.target));
    ensure!(
        view.version == entry.version
            && view.notes == entry.notes
            && view.published_at == entry.published_at
            && view.artifacts.len() == files.clone().count(),
        "Манифест и история расходятся по версии, описанию, времени или составу"
    );
    view.validate_time(None)?;
    for file in files {
        let public = view
            .artifacts
            .iter()
            .find(|f| f.id == file.id)
            .context("Манифест и история расходятся по ID файла")?;
        let mut reference = file.clone();
        reference.filename = None;
        reference
            .signed_metadata
            .clone_from(&public.signed_metadata);
        ensure!(
            public == &reference,
            "Манифест и история расходятся по метаданным файла"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    // Local HTTP only. No token, redirect, CA changes or production requests.
    fn read(doc: Value, items: Vec<Value>) -> Result<Catalog> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}", listener.local_addr()?);
        let mut responses = vec![("/sample/manifest.json?limit=1".to_string(), doc)];
        let total = items.len();
        for offset in (0..total.max(1)).step_by(20) {
            responses.push((format!("/api/v1/public/applications/sample/releases?limit=20&offset={offset}"),
                json!({"limit":20,"offset":offset,"total":total,"items":items[offset..(offset+20).min(total)]})));
        }
        let server = std::thread::spawn(move || {
            for (url, body) in responses {
                let (mut client, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(&client).lines().map(Result::unwrap);
                assert_eq!(lines.next().unwrap(), format!("GET {url} HTTP/1.1"));
                for line in lines.take_while(|line| !line.is_empty()) {
                    assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                }
                let data = body.to_string();
                write!(
                    client,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{data}",
                    data.len()
                )
                .unwrap();
            }
        });
        let agent = Agent::config_builder().proxy(None).build().new_agent();
        let result = Catalog::read(&agent, &base, "sample", None);
        server.join().unwrap();
        result
    }

    fn item(version: &str, target: &str) -> Value {
        json!({"version":version,"notes":"changes","published_at":"2026-01-15T00:00:00Z",
            "artifacts":[{"id":"32c034a9-e93f-4832-9176-cbad7a4846ad","target":target,"format":"exe",
                "purpose":"installer","sha256":"a".repeat(64),"size_bytes":10,"download_url":"https://example.test/download"}]})
    }

    #[test]
    fn catalog_requires_consistent_empty_and_nonempty_views() -> Result<()> {
        let mut doc = json!({"schema_version":2,"app":"sample","latest_by_type":{"installer":{},"archive":{}},"releases":[]});
        assert!(read(doc.clone(), vec![])?.versions.is_empty());
        let release = item("1.0.0", "windows-x86_64");
        assert!(read(doc.clone(), vec![release.clone()]).is_err());
        doc["releases"] = json!([release]);
        doc["latest_by_type"]["installer"]["windows-x86_64"] = release.clone();
        let mut bad = release.clone();
        bad["published_at"] = json!("2026-01-16T00:00:00Z");
        assert!(read(doc.clone(), vec![bad]).is_err());
        doc["latest_by_type"]["installer"]["windows-x86_64"]["version"] = json!("1.0.1");
        assert!(read(doc, vec![release]).is_err());
        Ok(())
    }

    #[test]
    fn version_reservations_are_global_and_upgrades_are_per_platform() -> Result<()> {
        let mut items = vec![item("2.0.0-beta.1", "windows-x86_64")];
        for i in (0..20).rev() {
            items.push(item(&format!("1.0.{i}"), "darwin-universal"));
        }
        items.push(item("0.3.1+build", "windows-x86_64"));
        let doc = json!({"schema_version":2,"app":"sample","releases":[items[0]],
            "latest_by_type":{"installer":{"darwin-universal":items[1],"windows-x86_64":items[21]}}});
        let catalog = read(doc, items)?;
        assert_eq!(catalog.versions.len(), 22);
        let check = |version: &str, target: &str| {
            catalog.check_version(&Version::parse(version).unwrap(), [target].into_iter())
        };
        assert!(check("0.3.1", "windows-x86_64").is_err());
        assert!(check("1.0.9", "windows-x86_64").is_err());
        assert!(check("0.3.2", "darwin-universal").is_err());
        check("0.3.2", "windows-x86_64")?;
        check("1.0.20", "darwin-universal")?;
        Ok(())
    }
}
