//! The application's build profile selects the endpoint. The operator can only confirm it.
use crate::{config::Project, git, native::Delivery};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{fs, path::Path};
use url::Url;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Updates {
    origin: String,
}

pub const PRODUCTION: &str = "https://app.releases.veruna.systems";

pub fn read_origin(bytes: &[u8], mode: Delivery) -> Result<String> {
    let updates: Updates = toml::from_str(std::str::from_utf8(bytes)?)
        .map_err(|_| anyhow::anyhow!("В release/updates.toml ожидается только origin"))?;
    if mode == Delivery::Production {
        ensure!(
            updates.origin == PRODUCTION,
            "Production требует точного HTTPS origin издателя"
        );
        Ok(PRODUCTION.to_owned())
    } else {
        normalize(&updates.origin)
    }
}

pub(crate) fn https_origin(raw: &str) -> Result<String> {
    let invalid = "Ожидается HTTPS origin без учётных данных, пути, query и fragment";
    let url = Url::parse(raw).map_err(|_| anyhow::anyhow!(invalid))?;
    let authority = raw
        .strip_suffix('/')
        .unwrap_or(raw)
        .split_once("://")
        .context(invalid)?
        .1;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && !authority.is_empty()
            && !authority.ends_with(':')
            && !authority.contains(['/', '@', '\\', '%'])
            && !raw.chars().any(|c| c.is_whitespace() || c.is_control())
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url.port() != Some(0),
        "{invalid}"
    );
    Ok(url.origin().ascii_serialization())
}

fn normalize(raw: &str) -> Result<String> {
    let origin = https_origin(raw)?;
    let url = Url::parse(&origin)?;
    let host = url.host_str().context("Нет адреса стенда")?;
    ensure!(
        !matches!(
            host.trim_end_matches('.'),
            "updates.example.test" | "app.releases.veruna.systems"
        ),
        "Демонстрационный и публичный адреса запрещены для стенда"
    );
    Ok(origin)
}

pub fn authorize(built: Option<&str>, trusted: Option<&str>) -> Result<()> {
    let origin =
        built.context("Локальная сборка. Нужен новый выпуск с native.delivery = \"staging\"")?;
    let trusted = trusted.context("Не задан VERUNA_STAGING_ORIGIN")?;
    ensure!(
        normalize(trusted)? == origin,
        "VERUNA_STAGING_ORIGIN не совпадает с адресом сборки"
    );
    Ok(())
}

// Check the actual blobs, including ignored and assume-unchanged files. Git
// status alone cannot prove which settings were compiled into the application.
pub fn check_sources(project: &Project, commit: &str) -> Result<()> {
    let app = &project.config.app;
    let paths = [
        project
            .config_path
            .as_deref()
            .unwrap_or(Path::new("release.toml"))
            .to_owned(),
        app.join("release.toml"),
        app.join("Cargo.toml"),
        project.config.signing.identity.clone().unwrap(),
        app.join("release/updates.toml"),
    ];
    for path in paths {
        let path = path.strip_prefix(".").unwrap_or(&path);
        let object = format!("{commit}:{}", path.to_str().context("Путь не UTF-8")?);
        let expected = git::bytes(&project.root, &["cat-file", "blob", &object])?;
        ensure!(
            fs::read(project.root.join(path))? == expected,
            "{} отличается от снимка Git {commit}",
            path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_matching_staging_origin_is_allowed() {
        let built = "https://stage.internal";
        assert!(authorize(Some(built), Some("HTTPS://STAGE.INTERNAL:443/")).is_ok());
        assert!(authorize(Some(built), Some("https://stage.internal:1443")).is_err());
        assert!(authorize(None, Some(built)).is_err());
        assert!(authorize(Some(built), None).is_err());
        for raw in [
            "https://updates.example.test:5000/",
            "https://APP.releases.veruna.systems.:443/",
            "http://127.0.0.1",
            "https://user@stage.internal",
            "https://@stage.internal/",
            "https://stage.internal/.",
            "https://stage.internal/a/..",
            "https://stage.internal//",
            "https://stage.internal?x",
            "https://stage.internal/#",
            "https://stage.internal:",
            "https://stage.internal\\",
            "https://stage.internal\n",
            "https://st%61ge.internal",
        ] {
            assert!(normalize(raw).is_err(), "{raw}");
        }
    }
}
