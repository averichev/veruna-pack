//! Map only a fully verified, private native release to the Releases API.
mod http;
mod public;
#[cfg(test)]
mod tests;

use crate::{
    artifacts::{self, Artifact},
    config::{Profile, Project},
    plan, staging,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::json;
use std::{collections::BTreeSet, env, fs, path::Path};

#[derive(Serialize)]
struct Release {
    version: String,
    notes: String,
    artifacts: Vec<Upload>,
}

#[derive(Serialize)]
struct Upload {
    target: String,
    distribution_role: String,
    file_type: String,
    file: String,
    size_bytes: u64,
    sha256: String,
    #[serde(skip)]
    filename: String,
}

impl TryFrom<Artifact> for Upload {
    type Error = anyhow::Error;
    fn try_from(a: Artifact) -> Result<Self> {
        let [target] = a.update_targets.as_slice() else {
            anyhow::bail!("Ожидается одна цель")
        };
        let [role] = a.roles.as_slice() else {
            anyhow::bail!("Ожидается одна роль")
        };
        let (prefix, installer) = match (a.os.as_str(), a.protocol_os.as_str(), a.arch.as_str()) {
            ("macos", "darwin", "universal") => ("mac", "pkg"),
            ("windows", "windows", "x86_64") => ("win", "exe"),
            _ => anyhow::bail!("Неверная платформа native-desktop"),
        };
        ensure!(
            *target == format!("{}-{}", a.protocol_os, a.arch) && a.signature.is_none(),
            "Неверные метаданные {}",
            a.name
        );
        let extension = a.name.rsplit_once('.').context("Нет расширения")?.1;
        let kind = match (role.as_str(), extension) {
            ("installer", ext) if ext == installer => "installer",
            ("archive", "nupkg") if a.name.ends_with("-full.nupkg") => "package",
            ("archive", "json") if a.name.ends_with("-update.json") => "update",
            _ => anyhow::bail!("Недопустимая роль или формат {}", a.name),
        };
        Ok(Self {
            target: target.clone(),
            distribution_role: role.clone(),
            file_type: extension.to_owned(),
            file: format!("{prefix}_{kind}"),
            size_bytes: a.size_bytes,
            sha256: a.sha256,
            filename: a.spec.name,
        })
    }
}

struct Bundle {
    dir: tempfile::TempDir,
    slug: String,
    origin: Option<String>,
    release: Release,
}

impl Bundle {
    fn verify(project: &Project, directory: &Path) -> Result<Self> {
        ensure!(
            project.config.profile == Profile::NativeDesktop && project.targets().len() == 2,
            "Для publish нужен полный native-desktop двух ОС (--platform all)"
        );
        let plan = plan::calculate(project)?;
        ensure!(
            plan.test_only && plan.files.len() == 9,
            "Нет полного плана для текущего коммита"
        );
        ensure!(
            directory.symlink_metadata()?.is_dir(),
            "Нужен каталог выпуска без symlink"
        );
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.prefix("veruna-publish-").tempdir()?;
        // Never reopen the original files after verification, even for notes.
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Имя не UTF-8"))?;
            ensure!(
                plan.files.contains(&name) && entry.file_type()?.is_file(),
                "Лишний файл или ссылка в выпуске: {name}"
            );
            fs::copy(entry.path(), dir.path().join(name))?;
        }
        artifacts::verify(project, &plan, dir.path())?;
        let (manifest, _) = artifacts::read_manifest(&dir.path().join("release.json"))?;
        // verify already compared every Spec (including names and roles) to the plan.
        let artifacts = manifest
            .artifacts
            .into_iter()
            .map(Upload::try_from)
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            artifacts
                .iter()
                .map(|a| &a.file)
                .collect::<BTreeSet<_>>()
                .len()
                == 6,
            "Нужны шесть разных частей для двух ОС"
        );
        let release = Release {
            version: manifest.version,
            notes: fs::read_to_string(dir.path().join("CHANGELOG.md"))?,
            artifacts,
        };
        Ok(Self {
            dir,
            slug: manifest.application,
            origin: plan.origin,
            release,
        })
    }

    fn eligible(&self) -> Result<()> {
        staging::authorize(
            self.origin.as_deref(),
            env::var("VERUNA_STAGING_ORIGIN").ok().as_deref(),
        )?;
        ensure!(
            self.release.notes.chars().count() <= 20_000
                && !self
                    .release
                    .notes
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
            "CHANGELOG.md не соответствует ограничениям Releases"
        );
        ensure!(
            self.slug.len() <= 64
                && !self.slug.contains('_')
                && !self.slug.starts_with('-')
                && !self.slug.ends_with('-'),
            "Недопустимый slug Releases"
        );
        Ok(())
    }

    fn preview(&self, json: bool) {
        let reason = self.eligible().err().map(|e| e.to_string());
        if json {
            let parts: Vec<_> = self
                .release
                .artifacts
                .iter()
                .map(|a| json!({"name":a.file, "filename":a.filename}))
                .collect();
            println!(
                "{}",
                json!({
                    "version":self.release.version, "origin":self.origin, "application":self.slug,
                    "can_publish":reason.is_none(), "reason":reason, "release":self.release, "parts":parts,
                })
            );
        } else {
            println!(
                "Предпросмотр {} {} · {}",
                self.slug,
                self.release.version,
                self.origin.as_deref().unwrap_or("локально")
            );
            for a in &self.release.artifacts {
                println!("  {}  {}  {} Б", a.file, a.filename, a.size_bytes);
            }
            if let Some(reason) = reason {
                println!("Отправка запрещена. {reason}");
            } else {
                println!("Для отправки укажите --staging");
            }
        }
    }
}

pub fn run(
    project: &Project,
    directory: &Path,
    send: bool,
    check_only: bool,
    json: bool,
) -> Result<()> {
    let bundle = Bundle::verify(project, directory)?;
    if bundle.origin.is_some() {
        eprintln!("Только для изолированного стенда");
    }
    if !send && !check_only {
        bundle.preview(json);
        return Ok(());
    }
    network(
        &bundle,
        send,
        json,
        &http::agent(ureq::tls::TlsConfig::default()),
    )
}

fn network(bundle: &Bundle, send: bool, json: bool, agent: &ureq::Agent) -> Result<()> {
    bundle.eligible()?;
    let origin = bundle.origin.as_deref().context("Нет адреса стенда")?;
    let receipt = if send {
        let receipt = http::post(agent, origin, bundle)?;
        if !json {
            println!("POST принят. {}", serde_json::to_string(&receipt)?);
        }
        Some(receipt)
    } else {
        None
    };
    let checked = public::check(
        agent,
        origin,
        bundle,
        receipt.as_ref().map(|r| r.published_at),
    );
    if json {
        println!(
            "{}",
            json!({"origin":origin, "version":bundle.release.version, "receipt":receipt,
            "public_verified":checked.is_ok()})
        );
    } else if checked.is_ok() {
        println!(
            "Публичный манифест и шесть файлов {} проверены",
            bundle.release.version
        );
    }
    checked.context(if send {
        "POST принят, но публичное чтение не подтверждено. Повторите только veruna-pack publish <каталог> --check-only"
    } else { "Публичное чтение не подтверждено" })
}
