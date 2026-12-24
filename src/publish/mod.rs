//! Only send files from the verified private copy.
mod endpoint;
mod http;
mod local;
mod mapping;
mod production;
mod public;
#[cfg(test)]
mod tests;
mod wizard;

use crate::{
    artifacts::{self, Artifact},
    config::{Profile, Project},
    native::{Delivery, production::Policy},
    plan, staging,
};
use anyhow::{Context, Result, ensure};

use serde_json::json;
use std::{collections::BTreeSet, env, fs, path::Path};

use endpoint::Endpoint;
use mapping::{Release, Upload};
pub use wizard::together;

struct Bundle {
    plan: plan::Plan,
    digest: String,
    dir: tempfile::TempDir,
    slug: String,
    origin: Option<String>,
    release: Release,
}

impl Bundle {
    fn private_dir() -> Result<tempfile::TempDir> {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        Ok(builder.prefix("veruna-publish-").tempdir()?)
    }

    fn verify(project: &Project, directory: &Path) -> Result<Self> {
        ensure!(
            project.config.profile == Profile::NativeDesktop && project.targets().len() == 2,
            "Для этого режима нужен полный native-desktop двух ОС (--platform all)"
        );
        Self::prepare(project, directory, None)
    }

    fn prepare(project: &Project, directory: &Path, endpoint: Option<&Endpoint>) -> Result<Self> {
        let plan = plan::calculate(project)?;
        Self::prepare_plan(project, directory, endpoint, plan)
    }

    fn prepare_plan(
        project: &Project,
        directory: &Path,
        endpoint: Option<&Endpoint>,
        plan: plan::Plan,
    ) -> Result<Self> {
        ensure!(plan.version.is_some(), "Нет плана для текущего коммита");
        if project.config.profile == Profile::NativeDesktop {
            ensure!(
                project.targets().len() == 2 || plan.publication_blocked,
                "Для стенда нужен полный выпуск native-desktop"
            );
        }
        ensure!(
            directory.symlink_metadata()?.is_dir(),
            "Нужен каталог выпуска без symlink"
        );
        let dir = Self::private_dir()?;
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
            !manifest.publication_blocked || plan.publication_blocked,
            "Отдельную сборку можно отправить только через мастер publish"
        );
        artifacts::verify(project, &plan, dir.path())?;
        let digest = artifacts::digest(&dir.path().join("SHA256SUMS"))?.1;
        // verify already compared every Spec (including names and roles) to the plan.
        let artifacts = mapping::uploads(&manifest.profile, manifest.artifacts)?;
        if manifest.profile == Profile::NativeDesktop {
            ensure!(
                artifacts
                    .iter()
                    .map(|a| &a.file)
                    .collect::<BTreeSet<_>>()
                    .len()
                    == 3 * project.targets().len(),
                "Нужны три разных файла для каждой ОС"
            );
        }
        let release = Release {
            version: manifest.version,
            notes: fs::read_to_string(dir.path().join("CHANGELOG.md"))?,
            artifacts,
        };
        Ok(Self {
            dir,
            slug: endpoint.map_or(manifest.application, |e| e.slug.clone()),
            origin: endpoint
                .map(|e| e.origin.clone())
                .or_else(|| plan.origin.clone()),
            plan,
            digest,
            release,
        })
    }

    // Both directories must independently pass the single-target checks for
    // this exact plan. Only move files from their verified private copies.
    fn pair(project: &Project) -> Result<Self> {
        let plan = plan::local_pair(project)?;
        let version = plan
            .version
            .as_ref()
            .context("Нет выпуска для текущего коммита")?
            .to_string();
        let dir = Self::private_dir()?;
        let mut uploads = Vec::new();
        let mut sums = String::new();
        for target in project.targets() {
            let mut selected = project.clone();
            selected.select_platform(&target.os)?;
            let component = plan.for_target(&selected);
            let path = project.root.join(component.release_dir.as_ref().unwrap());
            let checked = Self::prepare_plan(&selected, &path, None, component)
                .with_context(|| format!("Проверьте сборку {}. Для обеих ОС выполните veruna-pack build --platform all", path.display()))?;
            for file in checked.release.artifacts {
                let destination = dir.path().join(&file.filename);
                ensure!(
                    !destination.try_exists()?,
                    "Совпали имена файлов двух платформ"
                );
                fs::rename(checked.dir.path().join(&file.filename), destination)?;
                sums.push_str(&format!("{}  {}\n", file.sha256, file.filename));
                uploads.push(file);
            }
        }
        fs::write(dir.path().join("SHA256SUMS"), sums)?;
        let digest = artifacts::digest(&dir.path().join("SHA256SUMS"))?.1;
        Ok(Self {
            dir,
            digest,
            origin: project.origin.clone(),
            slug: project.config.slug.clone(),
            release: Release {
                version,
                notes: plan.changelog.clone(),
                artifacts: uploads,
            },
            plan,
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
        endpoint::validate_slug(&self.slug)?;
        plan::check_notes(&self.release.notes)?;
        ensure!(
            (1..=64).contains(&self.release.artifacts.len())
                && serde_json::to_vec(&self.release)?.len() <= 256 * 1024,
            "Превышены ограничения Релизов на число артефактов или размер JSON"
        );
        let mut keys = BTreeSet::new();
        for a in &self.release.artifacts {
            ensure!(
                a.filename.len() <= 255
                    && (1..=32).contains(&a.file_type.len())
                    && a.file_type.as_bytes()[0].is_ascii_alphanumeric(),
                "Недопустимое имя или формат {}",
                a.filename
            );
            ensure!(
                keys.insert((&a.target, &a.distribution_role, &a.file_type)),
                "В Релизах нельзя повторять сочетание {} / {} / {}. Проверьте bundle.artifacts",
                a.target,
                a.distribution_role,
                a.file_type
            );
        }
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
            println!(
                "{}",
                json!({
                    "version":self.release.version, "origin":self.origin, "application":self.slug,
                    "delivery":mode, "test_only":self.plan.test_only, "slug":self.slug,
                    "source_commit":self.plan.source_commit, "config_sha256":project.fingerprint,
                    "product_id":project.identifier(), "digest":self.digest, "notes":self.release.notes,
                    "signatures":{"jws":true, "kid":kid, "macos_distribution":mac, "windows_authenticode":windows},
                    "can_publish":reason.is_none(), "reason":reason, "release":self.release, "parts":self.release.parts(),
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
    Wizard,
    Preview,
    Staging,
    CheckOnly,
    Remote,
    Production { version: String, digest: String },
}

pub fn run(
    project: &Project,
    directory: Option<&Path>,
    mode: Mode,
    json: bool,
    manifest_url: Option<&str>,
) -> Result<()> {
    let endpoint = Endpoint::resolve(project, manifest_url)?;
    if directory.is_none() || matches!(mode, Mode::Wizard) {
        return wizard::run(project, directory, mode, json, endpoint);
    }
    let directory = directory.unwrap();
    let mut selected = project.clone();
    if selected.platform.is_none() {
        selected.select_release_directory(directory)?;
    }
    if project.config.profile != Profile::NativeDesktop
        || (selected.platform.is_some()
            && project.config.native.as_ref().and_then(|n| n.delivery)
                == Some(Delivery::Production))
    {
        ensure!(
            !matches!(mode, Mode::Production { .. } | Mode::Staging),
            "Отдельную сборку, standalone или Tauri отправляйте через мастер publish"
        );
        let bundle = Bundle::prepare(&selected, directory, endpoint.as_ref())?;
        return wizard::check(&selected, &bundle, mode, json);
    }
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
