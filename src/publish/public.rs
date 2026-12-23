use super::{Bundle, Upload};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
mod remote;
pub(super) use remote::inspect;
use std::{collections::BTreeSet, fs::File, io::Read};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ureq::Agent;

#[derive(Deserialize)]
struct Manifest {
    schema_version: u32,
    app: String,
    latest_by_type: Current,
    releases: Vec<Latest>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Current {
    Complete(Box<Roles>),
    Empty(std::collections::BTreeMap<String, Empty>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

// Derived structs reject duplicate keys for the four entries we publish.
// Other roles and targets may exist independently on Releases.
#[derive(Deserialize)]
struct Roles {
    installer: Targets,
    archive: Targets,
}

#[derive(Deserialize)]
struct Targets {
    #[serde(rename = "darwin-universal")]
    mac: Latest,
    #[serde(rename = "windows-x86_64")]
    win: Latest,
}

#[derive(Deserialize)]
struct Latest {
    version: String,
    published_at: String,
    notes: String,
    artifacts: Vec<Remote>,
}

#[derive(Deserialize, Serialize, Clone, PartialEq)]
struct Remote {
    id: String,
    target: String,
    purpose: String,
    format: String,
    size_bytes: u64,
    sha256: String,
    download_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    signed_metadata: Option<String>,
    filename: Option<String>,
}

impl Roles {
    fn validate_time(&self, receipt: Option<u64>) -> Result<()> {
        let timestamp = &self.installer.mac.published_at;
        let date = OffsetDateTime::parse(timestamp, &Rfc3339)
            .map_err(|_| anyhow::anyhow!("Неверная дата публикации Releases"))?;
        ensure!(
            date.unix_timestamp() > 0
                && date.nanosecond() == 0
                && receipt.is_none_or(|t| t == date.unix_timestamp() as u64)
                && [&self.installer.win, &self.archive.mac, &self.archive.win]
                    .iter()
                    .all(|entry| entry.published_at == *timestamp),
            "Время публикации в манифесте не совпадает между целями или с квитанцией"
        );
        Ok(())
    }

    fn latest(&self, upload: &Upload) -> Result<&Latest> {
        let targets = match upload.distribution_role.as_str() {
            "installer" => &self.installer,
            "archive" => &self.archive,
            _ => anyhow::bail!("Неизвестная роль"),
        };
        match upload.target.as_str() {
            "darwin-universal" => Ok(&targets.mac),
            "windows-x86_64" => Ok(&targets.win),
            _ => anyhow::bail!("Неизвестная цель"),
        }
    }
}

fn get(agent: &Agent, url: &str) -> Result<ureq::Body> {
    #[cfg(test)]
    ensure!(url::Url::parse(url)?.host_str() == Some("127.0.0.1"));
    let response = agent
        .get(url)
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|_| anyhow::anyhow!("Ошибка сети или TLS при GET"))?;
    ensure!(
        response.status().as_u16() != 404,
        "HTTP 404. Проверьте в панели Releases наличие приложения, статус active, видимость public и доступность файлов"
    );
    ensure!(
        response.status().as_u16() == 200,
        "GET вернул HTTP {}, перенаправления запрещены",
        response.status().as_u16()
    );
    ensure!(
        response
            .headers()
            .get("content-encoding")
            .is_none_or(|v| v == "identity"),
        "Неожиданное кодирование ответа"
    );
    Ok(response.into_body())
}

fn compare(body: ureq::Body, bundle: &Bundle, upload: &Upload) -> Result<()> {
    let mut remote = body.into_reader();
    let mut local = File::open(bundle.dir.path().join(&upload.filename))?;
    let mut expected = [0; 32768];
    let mut actual = [0; 32768];
    loop {
        let n = local.read(&mut expected)?;
        if n == 0 {
            break;
        }
        remote.read_exact(&mut actual[..n])?;
        ensure!(actual[..n] == expected[..n], "Скачанные байты не совпадают");
    }
    ensure!(remote.read(&mut actual)? == 0, "Лишние байты в ответе");
    Ok(())
}

fn manifest(agent: &Agent, origin: &str, slug: &str) -> Result<Manifest> {
    let bytes = get(agent, &format!("{origin}/{slug}/manifest.json?limit=1"))?
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Неполный или неоднозначный манифест Releases"))?;
    ensure!(
        manifest.schema_version == 2 && manifest.app == slug,
        "Неверная схема или приложение"
    );
    Ok(manifest)
}

pub(super) fn check(
    agent: &Agent,
    origin: &str,
    bundle: &Bundle,
    receipt_time: Option<u64>,
) -> Result<()> {
    let slug = &bundle.slug;
    let version = &bundle.release.version;
    let Current::Complete(roles) = manifest(agent, origin, slug)?.latest_by_type else {
        anyhow::bail!("Выпуск не найден")
    };
    roles.validate_time(receipt_time)?;
    let mut ids = BTreeSet::new();
    let mut downloads = Vec::new();
    for a in &bundle.release.artifacts {
        let latest = roles.latest(a)?;
        ensure!(
            latest.version == *version
                && latest.notes == bundle.release.notes.trim()
                && latest.artifacts.len()
                    == if a.distribution_role == "installer" {
                        1
                    } else {
                        2
                    },
            "Неверная версия, описание или состав для {}",
            a.target
        );
        let remote = latest
            .artifacts
            .iter()
            .find(|f| f.format == a.file_type)
            .context("Отсутствует формат файла")?;
        ensure!(
            remote.target == a.target
                && remote.purpose == a.distribution_role
                && remote.signed_metadata.is_none()
                && remote.size_bytes == a.size_bytes
                && remote.sha256 == a.sha256,
            "Метаданные не совпадают для {}",
            a.filename
        );
        let id = &remote.id;
        let url = format!("{origin}/{slug}/releases/{version}/artifacts/{id}/download");
        ensure!(
            uuid::Uuid::parse_str(id)
                .is_ok_and(|value| !value.is_nil() && value.to_string() == *id)
                && ids.insert(id)
                && remote.download_url == url,
            "Недопустимый адрес или повтор ID для {}",
            a.filename
        );
        downloads.push((a, url));
    }
    // Never follow a server-supplied URL. Each byte must equal the local JWS-verified copy.
    for (a, url) in downloads {
        compare(get(agent, &url)?, bundle, a)
            .with_context(|| format!("Проверка {}", a.filename))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_roles_and_both_targets_belong_to_one_publication() -> Result<()> {
        let latest = json!({
            "version":"0.2.1", "notes":"", "published_at":"2026-01-01T00:00:00Z", "artifacts":[]
        });
        let targets = json!({"darwin-universal":latest, "windows-x86_64":latest});
        let mut roles: Roles =
            serde_json::from_value(json!({"installer":targets, "archive":targets}))?;
        roles.validate_time(Some(1767225600))?;
        roles.validate_time(None)?;
        assert!(roles.validate_time(Some(1767225601)).is_err());
        roles.archive.win.published_at = "2026-01-01T00:00:01Z".into();
        assert!(roles.validate_time(None).is_err());
        roles.installer.mac.published_at = "yesterday".into();
        assert!(roles.validate_time(None).is_err());
        Ok(())
    }

    #[test]
    fn duplicate_roles_and_targets_cannot_hide_a_conflict() {
        let entry = r#"{"version":"0.2.1","notes":"","published_at":"2026-01-01T00:00:00Z","artifacts":[]}"#;
        let targets = format!(r#"{{"darwin-universal":{entry},"windows-x86_64":{entry}}}"#);
        let document = format!(r#"{{"installer":{targets},"archive":{targets}}}"#);
        assert!(serde_json::from_str::<Roles>(&document).is_ok());
        for (field, value) in [("installer", targets.as_str()), ("windows-x86_64", entry)] {
            let key = format!(r#""{field}":"#);
            let duplicate = document.replacen(&key, &format!("{key}{value},{key}"), 1);
            assert!(serde_json::from_str::<Roles>(&duplicate).is_err());
        }
    }
}
