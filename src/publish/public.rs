use super::{Bundle, Upload};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
mod catalog;
mod remote;
pub(super) use catalog::Catalog;
pub(super) use remote::inspect;
use std::{collections::BTreeSet, fs::File, io::Read};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ureq::Agent;

#[derive(Deserialize)]
struct Manifest {
    schema_version: u32,
    app: String,
    latest_by_type: catalog::Roles,
    releases: Vec<Latest>,
}

#[derive(Deserialize, PartialEq)]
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

impl Latest {
    fn validate_time(&self, receipt: Option<u64>) -> Result<()> {
        let date = OffsetDateTime::parse(&self.published_at, &Rfc3339)
            .map_err(|_| anyhow::anyhow!("Неверная дата публикации Releases"))?;
        ensure!(
            date.unix_timestamp() > 0
                && date.nanosecond() == 0
                && receipt.is_none_or(|t| t == date.unix_timestamp() as u64),
            "Неверное время публикации или расхождение с квитанцией"
        );
        Ok(())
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
    let catalog = Catalog::read(agent, origin, &bundle.slug, Some(&bundle.release.version))?;
    ensure!(
        catalog.is_current(bundle),
        "Версия не стала текущей для всех выбранных платформ"
    );
    catalog.verify(agent, bundle, receipt_time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn timestamp_matches_receipt() -> Result<()> {
        let latest = json!({
            "version":"0.2.1", "notes":"", "published_at":"2026-01-01T00:00:00Z", "artifacts":[]
        });
        let mut entry: Latest = serde_json::from_value(latest)?;
        entry.validate_time(Some(1767225600))?;
        entry.validate_time(None)?;
        assert!(entry.validate_time(Some(1767225601)).is_err());
        entry.published_at = "yesterday".into();
        assert!(entry.validate_time(None).is_err());
        Ok(())
    }

    #[test]
    fn duplicate_roles_and_targets_cannot_hide_a_conflict() {
        let entry = r#"{"version":"0.2.1","notes":"","published_at":"2026-01-01T00:00:00Z","artifacts":[]}"#;
        let targets = format!(r#"{{"darwin-universal":{entry},"windows-x86_64":{entry}}}"#);
        let document = format!(r#"{{"installer":{targets},"archive":{targets}}}"#);
        assert!(serde_json::from_str::<catalog::Roles>(&document).is_ok());
        for (field, value) in [("installer", targets.as_str()), ("windows-x86_64", entry)] {
            let key = format!(r#""{field}":"#);
            let duplicate = document.replacen(&key, &format!("{key}{value},{key}"), 1);
            assert!(serde_json::from_str::<catalog::Roles>(&duplicate).is_err());
        }
    }
}
