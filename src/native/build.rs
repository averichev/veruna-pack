use super::{Names, Native, package, read_limited, stage};
use crate::{
    artifacts,
    config::{Project, Target},
    plan::Plan,
    process,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{env, fs, path::Path};

const VPK_VERSION: &str = "1.2.161";

fn option(name: &str) -> Result<Option<String>> {
    let Some(value) = env::var_os(name) else {
        return Ok(None);
    };
    let value = value
        .into_string()
        .map_err(|_| anyhow::anyhow!("{name}: ожидается UTF-8"))?;
    ensure!(
        !value.trim().is_empty() && !value.starts_with('-') && !value.chars().any(char::is_control),
        "Некорректное значение {name}"
    );
    Ok(Some(value))
}

fn preflight(project: &Project) -> Result<()> {
    // vpk 1.2.161 has no --version switch. The help banner contains the CLI version.
    let hint = format!(
        "Нужен vpk {VPK_VERSION}. Установите отдельно: dotnet tool install --tool-path \"$HOME/.local/bin\" vpk --version {VPK_VERSION}"
    );
    let help = process::capture(
        process::command(project, "vpk", &project.root).args(["--help", "--skip-updates"]),
        "vpk --help",
    )
    .context(hint.clone())?;
    let found = help
        .lines()
        .find_map(|line| line.trim().strip_prefix("Velopack CLI "))
        .and_then(|s| s.split([',', ' ']).next());
    ensure!(found == Some(VPK_VERSION), "{hint}");
    Ok(())
}

pub fn build(
    project: &Project,
    native: &Native,
    plan: &Plan,
    output: &Path,
    cache: &Path,
    windows_stage: Option<&Path>,
) -> Result<()> {
    eprintln!("veruna-pack: {}", plan.warning());
    let has_windows = project.targets().iter().any(|t| t.os == "windows");
    ensure!(
        has_windows || windows_stage.is_none(),
        "Для отдельной сборки macOS не указывайте --windows-stage"
    );
    let issuer = if super::production::requires_policy(project, plan) {
        let policy = super::production::Policy::load(project)?;
        policy.check_build_env(project)?;
        Some(policy)
    } else {
        if plan.publication_blocked {
            let warning = if has_windows {
                "Установщик Windows без подписи Authenticode."
            } else {
                "PKG без Developer ID Installer и нотариализации."
            };
            eprintln!("veruna-pack: {warning} Подпись обновления Ed25519 обязательна.");
        }
        None
    };
    let version = plan.version.as_ref().unwrap().to_string();
    let work = output.parent().unwrap();
    // An explicit Windows input is always checked before running any build scripts.
    // Only an unpublished, unsigned Windows-only build can use the host script.
    let windows = if let Some(path) = windows_stage {
        Some(stage::windows(
            native.windows.as_ref().unwrap(),
            plan,
            path,
            &work.join("windows"),
        )?)
    } else {
        ensure!(
            !has_windows || (plan.local_windows() && issuer.is_none()),
            "Для новой Windows-сборки укажите --windows-stage <каталог>"
        );
        None
    };
    preflight(project)?;
    for target in project.targets() {
        let input = match &windows {
            Some(path) if target.os == "windows" => path.clone(),
            _ => stage::local(
                project,
                native,
                &version,
                target,
                &work.join(&target.os),
                &cache.join("native-desktop"),
            )?,
        };
        let dir = work.join(format!("vpk-{}", target.os));
        fs::create_dir(&dir)?;
        let channel = native.channel(target);
        let mut cmd = process::command(project, "vpk", work);
        let mut signed_windows = false;
        let mut icon_digest = None;
        let mut signed_pkg = false;
        let mut notarized = false;
        let (exe, signer) = if target.os == "windows" {
            cmd.args(["[win]", "pack", "--runtime", "win-x64"]);
            let windows = native.windows.as_ref().unwrap();
            let exe = &windows.main_exe;
            if let Some(icon) = &windows.icon {
                let path = project.root.join(&project.config.app).join(icon);
                icon_digest = Some(artifacts::digest(&path)?);
                cmd.arg("--icon").arg(path);
            }
            if let Some(tool) = option("VERUNA_WINDOWS_SIGNER")? {
                ensure!(
                    Path::new(&tool).is_absolute()
                        && tool
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c)),
                    "Укажите абсолютный путь к локальному скрипту подписи без пробелов и параметров"
                );
                artifacts::regular(Path::new(&tool))?;
                package::require_certificate(&fs::read(input.join(exe))?, exe)?;
                // The application is already signed before stage.json is written.
                cmd.args([
                    "--signTemplate",
                    &format!("{tool} {{{{file}}}}"),
                    "--signParallel",
                    "1",
                    "--signExclude",
                    &format!(r"(?i)(^|[\\/]){}$", regex::escape(exe)),
                ]);
                signed_windows = true;
            }
            (exe, None)
        } else {
            let mac = native.macos.as_ref().unwrap();
            let identity = stage::signing_identity(project, &input)?;
            if let Some(policy) = &issuer {
                ensure!(
                    identity.eq_ignore_ascii_case(&policy.mac_app_sha1),
                    "Сертификат приложения отличается от Developer ID издателя"
                );
            }
            cmd.arg("pack");
            if let Some(installer) = option("VERUNA_MACOS_INSTALLER_IDENTITY")? {
                ensure!(
                    identity != "-",
                    "Для подписанного pkg нужна постоянная подпись приложения"
                );
                cmd.args(["--signInstallIdentity", &installer]);
                signed_pkg = true;
            }
            if let Some(profile) = option("VERUNA_MACOS_NOTARY_PROFILE")? {
                ensure!(
                    signed_pkg,
                    "Для нотариализации укажите VERUNA_MACOS_INSTALLER_IDENTITY"
                );
                cmd.args(["--notaryProfile", &profile]);
                notarized = true;
            }
            cmd.args([
                "--bundleId",
                &mac.bundle_id,
                "--packTitle",
                mac.bundle.trim_end_matches(".app"),
                "--signAppIdentity",
                &identity,
            ]);
            (&mac.main_exe, Some(identity))
        };
        cmd.args([
            "--skip-updates",
            "--packId",
            &native.pack_id,
            "--packVersion",
            &version,
            "--channel",
            channel,
            "--mainExe",
            exe,
            "--delta",
            "None",
            "--noPortable",
            "--packDir",
        ])
        .arg(&input)
        .arg("--outputDir")
        .arg(&dir);
        // Record the staged bytes before vpk can touch its input. Signing the
        // macOS bundle changes Mach-O bytes, but must preserve the whole plist.
        let original = if target.os == "windows" {
            exe.as_str()
        } else {
            "Contents/Info.plist"
        };
        let digest = artifacts::digest(&input.join(original))?;
        process::run(&mut cmd, &format!("vpk pack ({channel})"))?;
        let names = native.names(project, &version, target);
        check_index(native, target, &version, &dir, &names)?;
        let installer = dir.join(&names.installer);
        if signed_pkg {
            process::run(
                process::command(project, "pkgutil", work)
                    .arg("--check-signature")
                    .arg(&installer),
                "подпись pkg",
            )?;
        }
        if notarized {
            process::run(
                process::command(project, "xcrun", work)
                    .args(["stapler", "validate"])
                    .arg(&installer),
                "билет нотариализации pkg",
            )?;
        }
        if signed_windows {
            package::windows_hashes(native, &dir.join(&names.package), &installer)?;
        }
        package::check_input(
            project,
            &dir.join(&names.package),
            original,
            digest,
            icon_digest,
            signer.as_deref().map(|id| (exe.as_str(), id)),
        )?;
        for name in [names.package, names.installer] {
            fs::rename(dir.join(&name), output.join(&name))?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Index {
    #[serde(rename = "Assets")]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Asset {
    package_id: String,
    version: String,
    #[serde(rename = "Type")]
    kind: String,
    file_name: String,
    size: u64,
    #[serde(rename = "SHA256")]
    sha256: String,
    channel: Option<String>,
}

fn check_index(
    native: &Native,
    target: &Target,
    version: &str,
    dir: &Path,
    names: &Names,
) -> Result<()> {
    let channel = native.channel(target);
    let index = format!("releases.{channel}.json");
    let mut required = vec![
        names.installer.clone(),
        names.package.clone(),
        index.clone(),
    ];
    let service = [
        format!("assets.{channel}.json"),
        format!("RELEASES-{channel}"),
    ];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Имя vpk не UTF-8"))?;
        ensure!(
            entry.file_type()?.is_file(),
            "Ожидается обычный файл vpk: {name}"
        );
        if let Some(i) = required.iter().position(|file| file == &name) {
            required.remove(i);
        } else {
            ensure!(service.contains(&name), "Лишний файл vpk: {name}");
        }
    }
    ensure!(required.is_empty(), "Нет файлов vpk: {required:?}");
    let index: Index = serde_json::from_slice(&read_limited(&dir.join(index), 1024 * 1024)?)?;
    let [asset] = index.assets.as_slice() else {
        anyhow::bail!("Ожидается ровно один Full в индексе vpk")
    };
    ensure!(
        asset.kind == "Full"
            && asset.package_id == native.pack_id
            && asset.version == version
            && asset.file_name == names.package
            && asset.channel.as_deref().is_none_or(|c| c == channel),
        "Неверные продукт, версия, канал, тип или имя Full в индексе vpk"
    );
    let (size, hash) = artifacts::digest(&dir.join(&names.package))?;
    ensure!(
        size > 0 && asset.size == size && asset.sha256.eq_ignore_ascii_case(&hash),
        "Размер или SHA-256 Full не соответствует индексу vpk"
    );
    Ok(())
}
