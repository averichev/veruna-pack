//! Public read-only preflight. The catalog is paginated independently of latest_by_type.
use super::*;
use crate::{artifacts, config::Project, native};
use semver::Version;
use serde_json::{Value, json};
use std::io;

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

pub(super) fn checked_url(file: &Remote, base: &str, slug: &str, version: &str) -> Result<String> {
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
) -> Result<Value> {
    let mut plan = bundle.plan.clone();
    plan.version = Some(number(&entry.version)?);
    let same = entry.version == bundle.release.version;
    let mut selected = project.clone();
    if entry.artifacts.len() == 3 {
        let target = &entry.artifacts[0].target;
        selected.platform = Some(
            project
                .config
                .targets
                .iter()
                .find(|t| format!("{}-{}", t.protocol_os(), t.arch) == *target)
                .context("Неизвестная платформа в истории")?
                .clone(),
        );
    } else {
        selected.platform = None;
    }
    let project = &selected;
    entry.validate_time(None)?;
    ensure!(
        entry.artifacts.len() == 3 * project.targets().len()
            && (!same
                || (entry.notes == bundle.release.notes.trim()
                    && entry.artifacts.len() == bundle.release.artifacts.len())),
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
    let version = number(&bundle.release.version)?;
    let records = Catalog::read(agent, origin, &bundle.slug, Some(&bundle.release.version))?;
    let mut current = Vec::new();
    for v in records.latest.values().collect::<BTreeSet<_>>() {
        let entry = &records.entries[&v.to_string()];
        current.push(verify_entry(agent, project, bundle, entry)?);
    }
    let remote = match current.len() {
        0 => Value::Null,
        1 => current.pop().unwrap(),
        _ => Value::Array(current),
    };
    let mut historical = None;
    let state = if let Some(entry) = records.entries.get(&bundle.release.version) {
        entry.validate_time(receipt)?;
        if records.is_current(bundle) {
            "published"
        } else {
            historical = Some(verify_entry(agent, project, bundle, entry)?);
            "historical"
        }
    } else {
        records.allow(bundle)?;
        if records.latest.is_empty() {
            "first"
        } else {
            "upgrade"
        }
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
    fn versions_are_canonical_and_fit_native_packages() -> Result<()> {
        assert!(number("0.2.10")? > number("0.2.9")?);
        for v in ["0.2.9-beta", "0.2.09", "0.2.65536"] {
            assert!(number(v).is_err());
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
