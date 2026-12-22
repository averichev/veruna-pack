use super::{Bundle, Upload};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
};
use ureq::Agent;

#[derive(Deserialize)]
struct Manifest {
    schema_version: u32,
    app: String,
    latest_by_type: BTreeMap<String, BTreeMap<String, Latest>>,
}

#[derive(Deserialize)]
struct Latest {
    version: String,
    notes: String,
    artifacts: Vec<Remote>,
}

#[derive(Deserialize)]
struct Remote {
    id: String,
    target: String,
    purpose: String,
    format: String,
    size_bytes: u64,
    sha256: String,
    download_url: String,
}

fn get(agent: &Agent, url: &str) -> Result<ureq::Body> {
    let response = agent
        .get(url)
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|_| anyhow::anyhow!("Ошибка сети или TLS при GET"))?;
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

pub(super) fn check(agent: &Agent, origin: &str, bundle: &Bundle) -> Result<()> {
    let slug = &bundle.slug;
    let version = &bundle.release.version;
    let bytes = get(agent, &format!("{origin}/{slug}/manifest.json?limit=1"))?
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()?;
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    ensure!(
        manifest.schema_version == 2 && manifest.app == *slug,
        "Неверная схема или приложение"
    );
    let mut ids = BTreeSet::new();
    let mut downloads = Vec::new();
    for a in &bundle.release.artifacts {
        let latest = manifest
            .latest_by_type
            .get(&a.distribution_role)
            .and_then(|map| map.get(&a.target))
            .context("В манифесте нет цели или роли")?;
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
                && remote.size_bytes == a.size_bytes
                && remote.sha256 == a.sha256,
            "Метаданные не совпадают для {}",
            a.filename
        );
        let id = &remote.id;
        let url = format!("{origin}/{slug}/releases/{version}/artifacts/{id}/download");
        ensure!(
            uuid::Uuid::parse_str(id).is_ok_and(|value| value.to_string() == *id)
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
