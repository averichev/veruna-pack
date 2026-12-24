use super::Bundle;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use ureq::{
    Agent,
    http::HeaderValue,
    unversioned::multipart::{Form, Part},
};
use zeroize::Zeroizing;

pub(super) fn agent(tls: ureq::tls::TlsConfig) -> Agent {
    Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .timeout_per_write(Some(Duration::from_secs(60)))
        .timeout_global(Some(Duration::from_secs(1800)))
        .user_agent("veruna-pack")
        .build()
        .into()
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub(super) struct Receipt {
    #[serde(skip_deserializing)]
    pub(super) http_status: u16,
    version: String,
    status: String,
    pub(super) release_id: String,
    pub(super) published_at: u64,
}

fn parse_receipt(code: u16, bytes: &[u8], version: &str) -> Result<Receipt> {
    let mut r: Receipt =
        serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("Нет корректной квитанции"))?;
    ensure!(
        r.status == "published"
            && r.version == version
            && r.published_at > 0
            && uuid::Uuid::parse_str(&r.release_id)
                .is_ok_and(|id| !id.is_nil() && id.to_string() == r.release_id),
        "Неверная квитанция Releases"
    );
    r.http_status = code;
    Ok(r)
}

const UNKNOWN: &str = "Результат POST неизвестен. Сначала выполните veruna-pack publish <каталог> --check-remote --json. Для пары локальных сборок вместо каталога укажите --together. Только при отсутствии версии повторите исходную команду с теми же файлами и CHANGELOG.md, без пересборки.";

fn rejection(code: u16) -> &'static str {
    match code {
        300..=399 => "Перенаправление запрещено",
        401 => "Ошибка авторизации, проверьте RELEASES_TOKEN",
        403 => "Запрещены приложение или транспорт",
        408 => "Таймаут сервера. Результат неизвестен. Сначала проверьте --check-remote",
        409 => "Конфликт выпуска. Остановитесь, удалённая версия сохранена",
        413 => "Превышен допустимый размер запроса или файла",
        422 => "Проверьте контрольную сумму SHA-256, размер и метаданные артефактов",
        503 => "Хранилище занято. Результат неизвестен. Сначала проверьте --check-remote",
        507 => {
            "В хранилище недостаточно места. Результат неизвестен. Сначала проверьте --check-remote"
        }
        500..=599 => UNKNOWN,
        _ => "Сервер отклонил публикацию",
    }
}

#[derive(Debug)]
pub(super) struct Rejected(pub u16);
impl std::fmt::Display for Rejected {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "HTTP {}. {}", self.0, rejection(self.0))
    }
}
impl std::error::Error for Rejected {}

fn multipart<'a>(bundle: &'a Bundle, json: &'a [u8]) -> Result<Form<'a>> {
    let mut form = Form::new().part("release", Part::bytes(json).mime_str("application/json")?);
    for part in bundle.release.parts() {
        form = form.file(part.name, bundle.dir.path().join(part.filename))?;
    }
    Ok(form)
}

pub(super) fn post(agent: &Agent, origin: &str, bundle: &Bundle) -> Result<Receipt> {
    post_with_token(agent, origin, bundle, token(false)?)
}

pub(super) fn token(interactive: bool) -> Result<Zeroizing<String>> {
    // VarError::NotUnicode includes the raw environment value in its Display.
    match std::env::var("RELEASES_TOKEN") {
        Ok(value) => Ok(Zeroizing::new(value)),
        Err(std::env::VarError::NotPresent) if interactive => {
            let term = dialoguer::console::Term::stderr();
            term.write_str("Токен публикации приложения (ввод скрыт) › ")?;
            Ok(Zeroizing::new(term.read_secure_line()?))
        }
        Err(_) => anyhow::bail!("Не задан корректный RELEASES_TOKEN"),
    }
}

pub(super) fn post_with_token(
    agent: &Agent,
    origin: &str,
    bundle: &Bundle,
    token: Zeroizing<String>,
) -> Result<Receipt> {
    #[cfg(test)]
    ensure!(url::Url::parse(origin)?.host_str() == Some("127.0.0.1"));
    ensure!(
        !token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic()),
        "Некорректный RELEASES_TOKEN"
    );
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", token.as_str()))?;
    auth.set_sensitive(true);
    let bytes = serde_json::to_vec(&bundle.release)?;
    let form = multipart(bundle, &bytes)?;
    // Send once. A transport failure can also occur after the SQLite commit.
    let mut response = agent
        .post(format!("{origin}/api/v1/publish/{}", bundle.slug))
        .header("Authorization", auth)
        .header("Expect", "100-continue")
        .send(form)
        .map_err(|err| match err {
            ureq::Error::Timeout(_) => anyhow::anyhow!("Таймаут. {UNKNOWN}"),
            _ => anyhow::anyhow!("Ошибка сети или TLS. {UNKNOWN}"),
        })?;
    let code = response.status().as_u16();
    if !matches!(code, 200 | 201) {
        return Err(Rejected(code).into());
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(16 * 1024)
        .read_to_vec()
        .map_err(|_| anyhow::anyhow!(UNKNOWN))?;
    parse_receipt(code, &bytes, &bundle.release.version).context(UNKNOWN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::publish::{Release, Upload};
    use std::{fs, io::Read};

    #[test]
    fn release_is_first_files_are_streamed_by_their_original_names() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("app.exe"), b"\0binary\xff")?;
        let b = Bundle {
            plan: crate::plan::calculate(
                &crate::test_support::Fixture::new("0.2.0", false).project(),
            )?,
            digest: String::new(),
            dir,
            origin: None,
            slug: "test".into(),
            release: Release {
                version: "0.2.1".into(),
                notes: "notes\n".into(),
                artifacts: vec![Upload {
                    target: "windows-x86_64".into(),
                    distribution_role: "installer".into(),
                    file_type: "exe".into(),
                    file: "win_installer".into(),
                    filename: "app.exe".into(),
                    signature: None,
                    standalone_signature: None,
                    size_bytes: 8,
                    sha256: "a".repeat(64),
                }],
            },
        };
        let json = serde_json::to_vec(&b.release)?;
        let mut form = multipart(&b, &json)?;
        let boundary = form.boundary().to_owned();
        let mut bytes = vec![];
        form.read_to_end(&mut bytes)?;
        let parts = String::from_utf8_lossy(&bytes).to_lowercase();
        let mut parts = parts.split(&boundary);
        let first = parts.nth(1).unwrap();
        assert!(
            first.contains("name=\"release\"") && first.contains("content-type: application/json")
        );
        assert!(!first.contains("filename") && !first.contains("signature"));
        let file = parts.next().unwrap();
        assert!(file.contains("name=\"win_installer\"") && file.contains("filename=\"app.exe\""));
        assert!(bytes.windows(8).any(|s| s == b"\0binary\xff"));
        assert_eq!(parts.count(), 1);
        Ok(())
    }

    #[test]
    fn receipt_and_status() -> Result<()> {
        let data = serde_json::json!({"status":"published", "version":"0.2.1", "release_id":"a68973aa-b060-4d06-890a-83e4ea44b366", "published_at":1795521600, "ignored":"secret"});
        for code in [200, 201] {
            let r = parse_receipt(code, &serde_json::to_vec(&data)?, "0.2.1")?;
            assert_eq!(r.http_status, code);
            assert!(!serde_json::to_string(&r)?.contains("secret"));
        }
        for (field, value) in [
            ("status", "draft"),
            ("version", "0.2.2"),
            ("release_id", "bad"),
            ("published_at", ""),
        ] {
            let mut bad = data.clone();
            bad[field] = value.into();
            assert!(parse_receipt(201, &serde_json::to_vec(&bad)?, "0.2.1").is_err());
        }
        let statuses = [307, 401, 403, 408, 409, 413, 422, 503, 507];
        assert_eq!(
            statuses
                .map(rejection)
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            statuses.len()
        );
        Ok(())
    }
}
