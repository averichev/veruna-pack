//! Public read-only preflight. The catalog is paginated independently of latest_by_type.
use super::*;
use crate::{artifacts, config::Project, native};
use semver::Version;
use serde_json::{Value, json};
use std::io;

#[derive(Deserialize)]
struct Page {
    items: Vec<Latest>,
    limit: usize,
    offset: usize,
    total: usize,
}

fn number(raw: &str) -> Result<Version> {
    let v = crate::config::stable_version(raw)
        .map_err(|_| anyhow::anyhow!("Нестандартная версия native-desktop"))?;
    ensure!(
        [v.major, v.minor, v.patch]
            .into_iter()
            .all(|n| n <= u16::MAX as u64),
        "Версия превышает предел native-desktop"
    );
    Ok(v)
}

fn current(doc: &Manifest) -> Result<Option<Version>> {
    match &doc.latest_by_type {
        Current::Empty(roles) => {
            ensure!(
                (roles.is_empty()
                    || (roles.contains_key("installer") && roles.contains_key("archive")))
                    && doc.releases.is_empty(),
                "Есть история без однозначной текущей версии"
            );
            Ok(None)
        }
        Current::Complete(r) => {
            let versions = [
                &r.installer.mac,
                &r.archive.mac,
                &r.installer.win,
                &r.archive.win,
            ]
            .map(|latest| number(&latest.version))
            .into_iter()
            .collect::<Result<Vec<_>>>()?;
            ensure!(
                versions.iter().all(|v| v == &versions[0]),
                "Конфликт версий installer/archive. macOS {}/{}, Windows {}/{}",
                versions[0],
                versions[1],
                versions[2],
                versions[3]
            );
            r.validate_time(None)?;
            Ok(Some(versions[0].clone()))
        }
    }
}

struct History {
    current: Option<Latest>,
    candidate: Option<Latest>,
}

fn history(
    agent: &Agent,
    base: &str,
    slug: &str,
    latest: Option<&Version>,
    candidate: &Version,
) -> Result<History> {
    let mut offset = 0;
    let mut total = None;
    let mut seen = BTreeSet::new();
    let mut result = History {
        current: None,
        candidate: None,
    };
    loop {
        let url =
            format!("{base}/api/v1/public/applications/{slug}/releases?limit=20&offset={offset}");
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
        for entry in page.items {
            let v = Version::parse(&entry.version).context("Неверная версия в истории")?;
            ensure!(seen.insert(v.clone()), "Дублирующаяся версия в истории");
            if !v.pre.is_empty() {
                continue;
            }
            ensure!(
                latest.is_some_and(|top| !v.cmp_precedence(top).is_gt()),
                "История не соответствует latest_by_type"
            );
            if Some(&v) == latest {
                result.current = Some(entry);
            } else if v == *candidate {
                result.candidate = Some(entry);
            }
        }
        if offset == page.total {
            break;
        }
    }
    ensure!(
        latest.is_some() == result.current.is_some(),
        "Отсутствует актуальная версия в истории"
    );
    Ok(result)
}

fn checked_url(file: &Remote, base: &str, slug: &str, version: &str) -> Result<String> {
    ensure!(
        uuid::Uuid::parse_str(&file.id).is_ok_and(|v| !v.is_nil() && v.to_string() == file.id),
        "Недопустимый UUID"
    );
    let url = format!(
        "{base}/{slug}/releases/{version}/artifacts/{}/download",
        file.id
    );
    ensure!(
        file.download_url == url,
        "Артефакт с чужим origin, путём или UUID"
    );
    Ok(url)
}

// For older releases derive the names from the local profile, authenticate their
// signed commit and compare both JWS with the same pinned identity as the candidate.
fn verify_entry(
    agent: &Agent,
    project: &Project,
    bundle: &Bundle,
    entry: &Latest,
    roles: Option<&Roles>,
) -> Result<Value> {
    let mut plan = bundle.plan.clone();
    plan.version = Some(number(&entry.version)?);
    let same = entry.version == bundle.release.version;
    ensure!(
        entry.artifacts.len() == 6 && (!same || entry.notes == bundle.release.notes.trim()),
        "Конфликт версии, состава или notes в истории"
    );
    let mut ids = BTreeSet::new();
    let mut downloads = Vec::new();
    for spec in artifacts::specs(project, &plan) {
        let upload = Upload::try_from(artifacts::Artifact {
            spec,
            size_bytes: 0,
            sha256: String::new(),
        })?;
        let f = entry
            .artifacts
            .iter()
            .find(|f| {
                f.target == upload.target
                    && f.purpose == upload.distribution_role
                    && f.format == upload.file_type
            })
            .context("Отсутствует файл указанной роли, цели или формата")?;
        ensure!(
            f.filename.as_ref() == Some(&upload.filename)
                && f.signed_metadata.is_none()
                && ids.insert(&f.id)
                && f.sha256.len() == 64
                && f.sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                && (1..=if f.format == "json" {
                    8192
                } else {
                    512 * 1024 * 1024
                })
                    .contains(&f.size_bytes),
            "Неверные метаданные файла {}",
            upload.filename
        );
        if let Some(roles) = roles {
            let latest = roles.latest(&upload)?;
            let mut reference = f.clone();
            reference.filename = None;
            ensure!(
                latest.notes == entry.notes
                    && latest.published_at == entry.published_at
                    && latest.artifacts.len() == if f.purpose == "installer" { 1 } else { 2 }
                    && latest.artifacts.contains(&reference),
                "История и latest_by_type не совпадают для {}",
                upload.filename
            );
        }
        if same {
            let local = bundle
                .release
                .artifacts
                .iter()
                .find(|a| a.file == upload.file)
                .context("Нет локальной части")?;
            ensure!(
                local.sha256 == f.sha256
                    && local.size_bytes == f.size_bytes
                    && local.filename == upload.filename,
                "Версия занята другим комплектом. Конфликт {}",
                upload.filename
            );
        }
        let url = checked_url(
            f,
            bundle.origin.as_deref().unwrap(),
            &bundle.slug,
            &entry.version,
        )?;
        downloads.push((upload, f, url));
    }
    let dir = tempfile::tempdir()?;
    let mut files = vec![];
    for (upload, f, url) in downloads {
        let path = dir.path().join(&upload.filename);
        let mut reader = get(agent, &url)?.into_reader().take(f.size_bytes + 1);
        let mut output = File::create_new(&path)?;
        ensure!(
            io::copy(&mut reader, &mut output)? == f.size_bytes
                && artifacts::digest(&path)?.1 == f.sha256,
            "Неверные байты {}",
            upload.filename
        );
        files.push(json!({"part":upload.file,"artifact":f}));
    }
    let native = project.config.native.as_ref().unwrap();
    if !same {
        let names = native.names(project, &entry.version, &project.targets()[0]);
        plan.source_commit = native::described_commit(&dir.path().join(names.update))?;
    }
    for target in project.targets() {
        native::verify(project, native, &plan, dir.path(), target)?;
    }
    Ok(
        json!({"version":entry.version,"source_commit":plan.source_commit,"published_at":entry.published_at,"files":files}),
    )
}

pub(in crate::publish) fn inspect(
    agent: &Agent,
    project: &Project,
    bundle: &Bundle,
    receipt: Option<u64>,
) -> Result<Value> {
    let origin = bundle.origin.as_deref().context("Нет адреса Releases")?;
    let doc = manifest(agent, origin, &bundle.slug)?;
    let latest = current(&doc)?;
    let version = number(&bundle.release.version)?;
    let records = history(agent, origin, &bundle.slug, latest.as_ref(), &version)?;
    let mut remote = None;
    let mut historical = None;
    let state =
        if let (Current::Complete(roles), Some(entry)) = (&doc.latest_by_type, &records.current) {
            let same = entry.version == bundle.release.version;
            if same {
                roles.validate_time(receipt)?;
            }
            remote = Some(verify_entry(agent, project, bundle, entry, Some(roles))?);
            if same {
                "published"
            } else if let Some(older) = records.candidate {
                historical = Some(verify_entry(agent, project, bundle, &older, None)?);
                "historical"
            } else {
                ensure!(
                    version > number(&entry.version)?,
                    "Понижение версии запрещено. На сервере {}",
                    entry.version
                );
                "upgrade"
            }
        } else {
            "first"
        };
    Ok(
        json!({"state":state,"origin":origin,"slug":bundle.slug,"version":version,"digest":bundle.digest,
        "source_commit":bundle.plan.source_commit,"current":remote,"historical":historical,"public_verified":state=="published"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_consistent_empty_manifest_is_a_first_release() -> Result<()> {
        let mut data = json!({"app":"sample","schema_version":2,"latest_by_type":{"installer":{},"archive":{}},"releases":[]});
        let read = |doc: &Value| -> Result<_> { current(&serde_json::from_value(doc.clone())?) };
        assert_eq!(read(&data)?, None);
        let item = json!({"version":"0.2.9","published_at":"2026-01-15T00:00:00Z","artifacts":[],"notes":""});
        data["releases"] = json!([item]);
        assert!(read(&data).is_err());
        for role in ["installer", "archive"] {
            for target in ["windows-x86_64", "darwin-universal"] {
                data["latest_by_type"][role][target] = item.clone();
            }
        }
        assert!(number("0.2.10")? > read(&data)?.unwrap());
        for v in ["0.2.10", "0.2.9-beta", "0.2.09", "0.2.65536"] {
            data["latest_by_type"]["archive"]["windows-x86_64"]["version"] = json!(v);
            assert!(read(&data).is_err());
        }
        Ok(())
    }

    #[test]
    fn public_links_are_exact_and_tests_never_contact_production() -> Result<()> {
        let id = "32c034a9-e93f-4832-9176-cbad7a4846ad";
        let url = format!("https://example.test/test/releases/1.2.3/artifacts/{id}/download");
        let mut file: Remote = serde_json::from_value(
            json!({"id":id,"purpose":"archive","target":"darwin-universal",
            "format":"json","download_url":url,"sha256":"a".repeat(64),"size_bytes":10}),
        )?;
        let check = |f: &Remote| checked_url(f, "https://example.test", "test", "1.2.3");
        assert_eq!(check(&file)?, url);
        for fake in [
            url.replace("example.test", "other.test"),
            url.replace(id, "other"),
            format!("{url}?q"),
            format!("{url}#f"),
        ] {
            file.download_url = fake;
            assert!(check(&file).is_err());
        }
        Ok(())
    }
}
