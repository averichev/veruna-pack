//! Map only a fully verified, private native release to the Releases API.
mod http;
mod production;
mod public;
#[cfg(test)]
mod tests;

use crate::{
    artifacts::{self, Artifact},
    config::{Profile, Project},
    native::{Delivery, production::Policy},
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
    plan: plan::Plan,
    digest: String,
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
            !plan.publication_blocked
                && (plan.test_only != (plan.delivery == Some(Delivery::Production)))
                && plan.files.len() == 9,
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
        let (manifest, _) = artifacts::read_manifest(&dir.path().join("release.json"))?;
        ensure!(
            !manifest.publication_blocked,
            "Отдельную сборку macOS публиковать нельзя. Нужен полный выпуск для двух ОС."
        );
        artifacts::verify(project, &plan, dir.path())?;
        let digest = artifacts::digest(&dir.path().join("SHA256SUMS"))?.1;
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
            origin: plan.origin.clone(),
            plan,
            digest,
            release,
        })
    }

    fn eligible(&self) -> Result<()> {
        ensure!(
            env::var_os("VERUNA_PRODUCTION_CONFIG").is_none(),
            "Отделите окружение стенда от production"
        );
        ensure!(
            self.plan.delivery != Some(Delivery::Production) && self.plan.test_only,
            "Режим --staging требует тестовый комплект стенда"
        );
        staging::authorize(
            self.origin.as_deref(),
            env::var("VERUNA_STAGING_ORIGIN").ok().as_deref(),
        )?;
        self.validate_release()
    }

    fn validate_release(&self) -> Result<()> {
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

    fn preview(&self, project: &Project, json: bool) -> Result<()> {
        let production = self.plan.delivery == Some(Delivery::Production);
        let mut mac = None;
        let mut windows = None;
        let eligibility = if production {
            Policy::load(project).and_then(|policy| {
                production::environment()?;
                let apple = policy.mac_proof(project, &self.plan, self.dir.path(), &self.digest);
                let ms = policy.windows_proof(project, &self.plan, self.dir.path(), &self.digest);
                mac = Some(apple.is_ok());
                windows = Some(ms.is_ok());
                apple?;
                ms?;
                self.validate_release()?;
                production::acceptance(&policy.root)
            })
        } else {
            self.eligible()
        };
        let reason = eligibility.err().map(|e| e.to_string());
        let (_, kid) = crate::signing::jwk(project)?;
        let mode = self.plan.delivery.map_or("local", |d| {
            if d == Delivery::Production {
                "production"
            } else {
                "staging"
            }
        });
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
                    "delivery":mode, "test_only":self.plan.test_only, "slug":self.slug,
                    "source_commit":self.plan.source_commit, "config_sha256":project.fingerprint,
                    "product_id":project.identifier(), "digest":self.digest, "notes":self.release.notes,
                    "signatures":{"jws":true, "kid":kid, "macos_distribution":mac, "windows_authenticode":windows},
                    "can_publish":reason.is_none(), "reason":reason, "release":self.release, "parts":parts,
                })
            );
        } else {
            println!(
                "Режим {mode} · {} · SHA256SUMS {}",
                self.plan.source_commit, self.digest
            );
            println!(
                "Предпросмотр {} {} · {}",
                self.slug,
                self.release.version,
                self.origin.as_deref().unwrap_or("локально")
            );
            println!(
                "{}\nОбе подписи JWS проверены · kid {kid}",
                self.release.notes
            );
            if production {
                let result = |value| match value {
                    Some(true) => "проверено",
                    Some(false) => "нет действительного отчёта",
                    None => "не проверено",
                };
                println!("Developer ID и нотариализация · {}", result(mac));
                println!("Authenticode · {}", result(windows));
            }
            for a in &self.release.artifacts {
                println!(
                    "  {}  {}  {}/{}  {}  {} Б  {}",
                    a.file,
                    a.target,
                    a.distribution_role,
                    a.file_type,
                    a.filename,
                    a.size_bytes,
                    a.sha256
                );
            }
            if let Some(reason) = reason {
                println!("Отправка запрещена. {reason}");
            } else if production {
                println!("Перед согласованием проверьте --check-remote и обе тестовые установки");
            } else {
                println!("Для отправки укажите --staging");
            }
        }
        Ok(())
    }
}

pub enum Mode {
    Preview,
    Staging,
    CheckOnly,
    Remote,
    Production { version: String, digest: String },
}

pub fn run(project: &Project, directory: &Path, mode: Mode, json: bool) -> Result<()> {
    let bundle = Bundle::verify(project, directory)?;
    if bundle.origin.is_some() {
        eprintln!("{}", bundle.plan.warning());
    }
    if matches!(mode, Mode::Preview) {
        return bundle.preview(project, json);
    }
    let agent = http::agent(ureq::tls::TlsConfig::default());
    if bundle.plan.delivery == Some(Delivery::Production) || matches!(mode, Mode::Production { .. })
    {
        return production::run(project, &bundle, mode, &agent, json);
    }
    if matches!(mode, Mode::Remote) {
        bundle.eligible()?;
        let report = public::inspect(&agent, project, &bundle, None)?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(());
    }
    network(&bundle, matches!(mode, Mode::Staging), json, &agent)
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
