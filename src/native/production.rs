//! Publisher-controlled pins and evidence, never read from a release or a download.
use super::{Delivery, package, stage};
use crate::{artifacts, config::Project, plan::Plan, process, signing, staging};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

// Never silently drop a request for distribution signing on the selected platform.
pub(crate) fn distribution_requested(project: &Project) -> bool {
    env::var_os("VERUNA_PRODUCTION_CONFIG").is_some()
        || project
            .targets()
            .iter()
            .any(|target| match target.os.as_str() {
                "windows" => env::var_os("VERUNA_WINDOWS_SIGNER").is_some(),
                "macos" => {
                    env::var_os("VERUNA_MACOS_INSTALLER_IDENTITY").is_some()
                        || env::var_os("VERUNA_MACOS_NOTARY_PROFILE").is_some()
                }
                _ => false,
            })
}

pub(crate) fn requires_policy(project: &Project, plan: &Plan) -> bool {
    plan.delivery == Some(Delivery::Production)
        && (!plan.publication_blocked || distribution_requested(project))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub origin: String,
    slug: String,
    product_id: String,
    kid: String,
    config_sha256: String,
    mac_team: String,
    pub mac_app_sha1: String,
    mac_installer: String,
    #[serde(default)]
    windows_sha1: String,
    #[serde(skip)]
    pub root: PathBuf,
}

pub(crate) fn save(path: &Path, data: &Value, replace: bool) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Нет каталога отчётов")?)?;
    serde_json::to_writer_pretty(&mut temp, data)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}

pub(crate) fn read_report(path: &Path) -> Result<Value> {
    let data = super::read_limited(path, 2 * 1024 * 1024)?;
    serde_json::from_slice(&data).context("Неверный JSON отчёта издателя")
}

impl Policy {
    pub fn load(project: &Project) -> Result<Self> {
        let path = PathBuf::from(
            env::var_os("VERUNA_PRODUCTION_CONFIG")
                .context("Задайте VERUNA_PRODUCTION_CONFIG с независимыми данными издателя")?,
        );
        ensure!(
            path.is_absolute(),
            "Нужен абсолютный путь к настройкам издателя"
        );
        artifacts::regular(&path)?;
        let root = path
            .canonicalize()?
            .parent()
            .context("Нет каталога настроек")?
            .to_owned();
        ensure!(
            !root.starts_with(project.root.canonicalize()?),
            "Настройки издателя должны храниться вне исходников"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                [&root, &path].iter().all(|p| p
                    .metadata()
                    .is_ok_and(|m| m.permissions().mode() & 0o022 == 0)),
                "Закройте запись для группы и остальных в каталог издателя и конфигурацию"
            );
        }
        let mut policy: Self = toml::from_str(&fs::read_to_string(path)?)
            .map_err(|_| anyhow::anyhow!("Проверьте поля VERUNA_PRODUCTION_CONFIG"))?;
        policy.root = root;
        policy.validate(project)?;
        Ok(policy)
    }

    fn validate(&self, project: &Project) -> Result<()> {
        ensure!(
            project.config.native.as_ref().and_then(|n| n.delivery) == Some(Delivery::Production)
                && self.origin == staging::PRODUCTION
                && project.origin.as_deref() == Some(&self.origin)
                && project.config.slug == self.slug,
            "Режим, адрес или slug не совпадает с настройками издателя"
        );
        let (key, kid) = signing::jwk(project)?;
        ensure!(
            project.identifier() == self.product_id
                && kid == self.kid
                && !key.is_weak()
                && !uuid::Uuid::parse_str(&self.product_id)?.is_nil()
                && self.config_sha256 == project.fingerprint,
            "Изменились UUID, ключ издателя, профиль или адрес"
        );
        let thumb = |s: &str| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit());
        ensure!(
            self.mac_team.len() == 10
                && self
                    .mac_team
                    .bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                && self.mac_installer.starts_with("Developer ID Installer: ")
                && self
                    .mac_installer
                    .ends_with(&format!("({})", self.mac_team))
                && thumb(&self.mac_app_sha1)
                && (!project.targets().iter().any(|t| t.os == "windows")
                    || thumb(&self.windows_sha1)),
            "Не заданы доверенные сертификаты издателя"
        );
        Ok(())
    }

    pub fn check_build_env(&self, project: &Project) -> Result<()> {
        ensure!(
            !project.targets().iter().any(|t| t.os == "macos")
                || env::var("FYVA_SIGN_IDENTITY")
                    .is_ok_and(|s| s.eq_ignore_ascii_case(&self.mac_app_sha1))
                    && env::var("VERUNA_MACOS_INSTALLER_IDENTITY").ok().as_ref()
                        == Some(&self.mac_installer)
                    && env::var_os("VERUNA_MACOS_NOTARY_PROFILE").is_some(),
            "Для распространения нужны Developer ID Application, Developer ID Installer и нотариализация"
        );
        ensure!(
            !project.targets().iter().any(|t| t.os == "windows")
                || env::var_os("VERUNA_WINDOWS_SIGNER").is_some(),
            "Для распространения нужна подпись Windows (VERUNA_WINDOWS_SIGNER)"
        );
        Ok(())
    }

    pub fn path(&self, digest: &str, name: &str) -> PathBuf {
        self.root.join(format!("{digest}.{name}.json"))
    }

    fn mac_report(&self, project: &Project, plan: &Plan, dir: &Path) -> Result<Value> {
        let native = project.config.native.as_ref().unwrap();
        let target = project
            .targets()
            .iter()
            .find(|t| t.os == "macos")
            .context("Нет macOS")?;
        let version = plan.version.as_ref().unwrap().to_string();
        let names = native.names(project, &version, target);
        Ok(json!({
            "version":version, "commit":plan.source_commit, "config_sha256":project.fingerprint,
            "digest":artifacts::digest(&dir.join("SHA256SUMS"))?.1,
            "pkg":artifacts::digest(&dir.join(names.installer))?.1,
            "nupkg":artifacts::digest(&dir.join(names.package))?.1,
            "team":self.mac_team,"developer_id_application":self.mac_app_sha1,
            "developer_id_installer":self.mac_installer, "slices":["arm64","x86_64"],
            "codesign":true,"pkgutil":true,"stapler":true,"gatekeeper":true
        }))
    }

    // Run online OS assessments only at packaging and immediately before dispatch.
    // The local preview checks a digest-bound record from the protected builder.
    pub fn audit_mac(&self, project: &Project, plan: &Plan, dir: &Path) -> Result<()> {
        let native = project.config.native.as_ref().unwrap();
        let target = project
            .targets()
            .iter()
            .find(|t| t.os == "macos")
            .context("Нет macOS")?;
        let names = native.names(project, &plan.version.as_ref().unwrap().to_string(), target);
        let pkg = dir.join(names.installer);
        let temp = tempfile::tempdir()?;
        let run = |program: &str, args: &[&str], file: &Path| -> Result<String> {
            let result = process::command(project, program, temp.path())
                .env("LC_ALL", "C")
                .args(args)
                .arg(file)
                .output()?;
            ensure!(
                result.status.success(),
                "Не пройдена системная проверка {program} {args:?}"
            );
            Ok(format!(
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            ))
        };
        let details = run("/usr/sbin/pkgutil", &["--check-signature"], &pkg)?;
        ensure!(
            details
                .lines()
                .any(|l| l.trim() == format!("1. {}", self.mac_installer)),
            "Другая подпись Developer ID Installer"
        );
        run("/usr/bin/xcrun", &["stapler", "validate"], &pkg)?;
        run(
            "/usr/sbin/spctl",
            &["--assess", "--type", "install", "--verbose=4"],
            &pkg,
        )?;
        let expanded = temp.path().join("expanded");
        process::run(
            process::command(project, "/usr/sbin/pkgutil", temp.path())
                .arg("--expand-full")
                .arg(&pkg)
                .arg(&expanded),
            "проверка подписанного PKG",
        )?;
        let component = fs::read_dir(expanded)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .find(|p| p.extension().is_some_and(|ext| ext == "pkg"))
            .context("Нет компонента в pkg")?;
        let app = component
            .join("Payload")
            .join(&native.macos.as_ref().unwrap().bundle);
        run(
            "/usr/bin/codesign",
            &["--verify", "--deep", "--strict", "--all-architectures"],
            &app,
        )?;
        ensure!(
            stage::signing_identity(project, &app)?.eq_ignore_ascii_case(&self.mac_app_sha1),
            "Другой сертификат Developer ID Application"
        );
        for arch in ["arm64", "x86_64"] {
            let display = run(
                "/usr/bin/codesign",
                &["--display", "--verbose=4", "--arch", arch],
                &app,
            )?;
            ensure!(
                display
                    .lines()
                    .any(|l| l == format!("TeamIdentifier={}", self.mac_team))
                    && display
                        .lines()
                        .any(|l| l.starts_with("Authority=Developer ID Application: "))
                    && display.lines().any(|l| l.starts_with("Timestamp=")),
                "Нет подписи издателя с меткой времени {arch}"
            );
        }
        run(
            "/usr/sbin/spctl",
            &["--assess", "--type", "execute", "--verbose=4"],
            &app,
        )?;
        let report = self.mac_report(project, plan, dir)?;
        save(
            &self.path(report["digest"].as_str().unwrap(), "macos"),
            &report,
            true,
        )
    }

    pub fn mac_proof(
        &self,
        project: &Project,
        plan: &Plan,
        dir: &Path,
        digest: &str,
    ) -> Result<()> {
        ensure!(
            read_report(&self.path(digest, "macos"))? == self.mac_report(project, plan, dir)?,
            "Отчёт о подписи и нотариализации Mac не соответствует выпуску"
        );
        Ok(())
    }

    pub fn windows_proof(
        &self,
        project: &Project,
        plan: &Plan,
        dir: &Path,
        digest: &str,
    ) -> Result<()> {
        let report = read_report(&self.path(digest, "windows"))?;
        let native = project.config.native.as_ref().unwrap();
        let target = project
            .targets()
            .iter()
            .find(|t| t.os == "windows")
            .context("Нет Windows")?;
        let version = plan.version.as_ref().unwrap().to_string();
        let names = native.names(project, &version, target);
        let files =
            package::windows_hashes(native, &dir.join(names.package), &dir.join(names.installer))?;
        ensure!(
            report["digest"] == digest
                && report["version"] == version
                && report["commit"] == plan.source_commit
                && report["config_sha256"] == project.fingerprint
                && report["delivery"] == "production"
                && report["thumbprint"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&self.windows_sha1))
                && report["timestamped"] == true
                && report["signtool"] == true
                && report["files"] == json!(files),
            "Отчёт SignTool не соответствует сертификату, коммиту или файлам выпуска"
        );
        Ok(())
    }
}

#[test]
fn operator_pins_do_not_follow_project_changes() -> Result<()> {
    let fixture = super::tests::fixture("0.2.0");
    let file = fixture.root.join("release.toml");
    fs::write(
        &file,
        fs::read_to_string(&file)?.replace("[native]", "[native]\ndelivery='production'"),
    )?;
    fs::create_dir(fixture.root.join("release"))?;
    fs::write(
        fixture.root.join("release/updates.toml"),
        format!("origin='{}'", staging::PRODUCTION),
    )?;
    fixture.commit("fix: release");
    let project = fixture.discover()?;
    let (_, kid) = signing::jwk(&project)?;
    let mut pins = json!({
        "origin":staging::PRODUCTION,"slug":project.config.slug,
        "product_id":project.identifier(),"kid":kid,"config_sha256":project.fingerprint,
        "mac_team":"A123456789","mac_app_sha1":"B".repeat(40),
        "mac_installer":"Developer ID Installer: Publisher (A123456789)",
        "windows_sha1":"C".repeat(40)
    });
    let validate =
        |pins: &Value| serde_json::from_value::<Policy>(pins.clone())?.validate(&project);
    validate(&pins)?;
    for field in [
        "origin",
        "slug",
        "product_id",
        "kid",
        "config_sha256",
        "mac_team",
        "mac_installer",
        "windows_sha1",
    ] {
        let original = pins[field].take();
        pins[field] = json!("changed");
        assert!(validate(&pins).is_err());
        pins[field] = original;
    }
    Ok(())
}
