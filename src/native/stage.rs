use super::{BINARY_LIMIT, Mac, Native, Windows, read_limited};
use crate::{
    artifacts,
    config::{Project, Target},
    inspect,
    plan::Plan,
    process,
};
use anyhow::{Context, Result, bail, ensure};
use goblin::pe::{PE, resource::VersionField};
use serde::Deserialize;
use std::{
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn only(directory: &Path, names: &[&str]) -> Result<()> {
    ensure!(
        directory.symlink_metadata()?.is_dir(),
        "Ожидается каталог без symlink: {}",
        directory.display()
    );
    let mut actual = fs::read_dir(directory)?
        .map(|entry| {
            entry?
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Имя не UTF-8"))
        })
        .collect::<Result<Vec<_>>>()?;
    actual.sort();
    ensure!(
        actual == names,
        "Неверный состав {}: ожидается {names:?}, получено {actual:?}",
        directory.display()
    );
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    delivery: Option<super::Delivery>,
    config_sha256: Option<String>,
    source_commit: String,
    version: String,
    target: String,
    file_name: String,
    size_bytes: u64,
    sha256: String,
}

pub(super) fn windows(
    settings: &Windows,
    plan: &Plan,
    source: &Path,
    dest: &Path,
) -> Result<PathBuf> {
    only(source, &["payload", "stage.json"])?;
    let payload = source.join("payload");
    only(&payload, &[&settings.main_exe])?;
    let stage: Stage =
        serde_json::from_slice(&read_limited(&source.join("stage.json"), 16 * 1024)?)?;
    let version = plan.version.as_ref().unwrap().to_string();
    if plan.delivery == Some(super::Delivery::Production)
        || stage.delivery.is_some()
        || stage.config_sha256.is_some()
    {
        ensure!(
            stage.delivery == plan.delivery
                && stage.config_sha256 == plan.config_sha256
                && stage.config_sha256.is_some(),
            "stage.json не соответствует режиму или отпечатку профиля"
        );
    }
    ensure!(
        stage.source_commit == plan.source_commit
            && stage.version == version
            && stage.target == "windows-x86_64"
            && stage.file_name == settings.main_exe,
        "stage.json не соответствует коммиту, версии, цели или имени EXE из плана"
    );
    let file = payload.join(&settings.main_exe);
    artifacts::regular(&file)?;
    ensure!(
        fs::metadata(&file)?.len() == stage.size_bytes
            && (1..=BINARY_LIMIT).contains(&stage.size_bytes),
        "Неверный размер EXE"
    );
    fs::create_dir(dest)?;
    let copy = dest.join(&settings.main_exe);
    fs::copy(&file, &copy)?;
    ensure!(
        artifacts::digest(&copy)? == (stage.size_bytes, stage.sha256),
        "Размер или SHA-256 копии EXE не совпал со stage.json"
    );
    windows_exe(&read_limited(&copy, BINARY_LIMIT)?, &version)?;
    Ok(dest.to_owned())
}

pub(super) fn pe_gui(bytes: &[u8]) -> Result<PE<'_>> {
    let pe = PE::parse(bytes).context("Повреждённый PE")?;
    let opt = pe
        .header
        .optional_header
        .as_ref()
        .context("Нет PE optional header")?;
    ensure!(
        pe.is_64
            && !pe.is_lib
            && pe.header.coff_header.machine == goblin::pe::header::COFF_MACHINE_X86_64
            && pe.header.coff_header.characteristics & 2 != 0
            && opt.windows_fields.subsystem == 2,
        "Ожидается PE x64 GUI"
    );
    Ok(pe)
}

pub(super) fn windows_exe(bytes: &[u8], version: &str) -> Result<()> {
    let pe = pe_gui(bytes)?;
    let info = pe
        .resource_data
        .and_then(|data| data.version_info)
        .context("Нет ресурса VERSIONINFO")?;
    let fixed = info
        .fixed_info
        .filter(|i| i.is_valid())
        .context("Неверный VS_FIXEDFILEINFO")?;
    // goblin 0.10.7's file_version() reads the file date. Use the actual version DWORDs.
    let numeric = format!("{version}.0");
    ensure!(
        VersionField::from_ms_ls(fixed.file_version_ms, fixed.file_version_ls).to_string()
            == numeric
            && VersionField::from_ms_ls(fixed.product_version_ms, fixed.product_version_ls)
                .to_string()
                == numeric
            && info.string_info.file_version().as_deref() == Some(version)
            && info.string_info.product_version().as_deref() == Some(version),
        "VERSIONINFO: ожидаются FileVersion и ProductVersion {version} ({numeric})"
    );
    Ok(())
}

pub(super) fn plist(settings: &Mac, version: &str, data: &[u8]) -> Result<plist::Value> {
    let plist = plist::Value::from_reader(std::io::Cursor::new(data))?;
    let fields = plist
        .as_dictionary()
        .context("Info.plist не является словарём")?;
    for (name, value) in [
        ("CFBundleVersion", version),
        ("CFBundleShortVersionString", version),
        ("CFBundleIdentifier", &settings.bundle_id),
        ("CFBundleExecutable", &settings.main_exe),
    ] {
        ensure!(
            fields.get(name).and_then(plist::Value::as_string) == Some(value),
            "Info.plist: ожидается {name} = {value}"
        );
    }
    Ok(plist)
}

pub(super) fn codesign(project: &Project, app: &Path) -> Result<()> {
    process::capture(
        process::command(project, "codesign", &project.root)
            .args(["--verify", "--strict", "--all-architectures"])
            .arg(app),
        "проверка подписи .app",
    )?;
    Ok(())
}

// vpk signs again after adding UpdateMac. Use the actual leaf from both slices,
// never a display name, the first available key or a product-specific setting.
pub(super) fn signing_identity(project: &Project, code: &Path) -> Result<String> {
    let temp = tempfile::tempdir()?;
    let leaf = |arch: &str| -> Result<Option<Vec<u8>>> {
        let output = process::command(project, "/usr/bin/codesign", temp.path())
            .args(["--display", "--verbose", "--arch", arch])
            .arg(format!("--extract-certificates={arch}-"))
            .arg(code)
            .output()?;
        let detail = String::from_utf8_lossy(&output.stderr);
        ensure!(output.status.success(), "Чтение подписи {arch}: {detail}");
        let cert = temp.path().join(format!("{arch}-0"));
        if !cert.try_exists()? {
            ensure!(
                detail.lines().any(|line| line == "Signature=adhoc"),
                "Не удалось определить сертификат подписи {arch}"
            );
            return Ok(None);
        }
        Ok(Some(read_limited(&cert, 1024 * 1024)?))
    };
    let cert = leaf("arm64")?;
    ensure!(cert == leaf("x86_64")?, "Разные подписи arm64 и x86_64");
    if cert.is_none() {
        return Ok("-".into());
    }
    // codesign uses the SHA-1 fingerprint as an exact Keychain selector.
    let hash = process::capture(
        process::command(project, "/usr/bin/shasum", temp.path()).args(["-a", "1", "arm64-0"]),
        "отпечаток сертификата macOS",
    )?;
    let id = hash.split_whitespace().next().unwrap_or_default();
    ensure!(
        id.len() == 40 && id.bytes().all(|c| c.is_ascii_hexdigit()),
        "Некорректный отпечаток сертификата macOS"
    );
    Ok(id.to_owned())
}

fn check_version(project: &Project, exe: &Path, version: &str) -> Result<()> {
    let mut stdout = tempfile::tempfile()?;
    let mut child = process::command(project, exe, &project.root)
        .arg("--version")
        .stdout(stdout.try_clone()?)
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Ошибка --version: {status}");
            break;
        }
        if start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Истёк таймаут --version");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    stdout.rewind()?;
    let mut bytes = Vec::new();
    stdout.take(128).read_to_end(&mut bytes)?;
    ensure!(
        bytes == format!("{version}\n").as_bytes(),
        "Приложение не подтвердило версию {version}"
    );
    Ok(())
}

pub(super) fn local(
    project: &Project,
    native: &Native,
    version: &str,
    target: &Target,
    output: &Path,
    cache: &Path,
) -> Result<PathBuf> {
    let settings = native.macos.as_ref().context("Нет скрипта сборки на Mac")?;
    let app = project.root.join(&project.config.app);
    let script = app.join(&settings.stage_script);
    artifacts::regular(&script)?;
    fs::create_dir(output)?;
    fs::create_dir_all(cache)?;
    let platform = format!("{}-{}", target.os, target.arch);
    process::run(
        process::command(project, &script, &app)
            .arg("--stage")
            .env("VERUNA_RELEASE_VERSION", version)
            .env("VERUNA_TARGET", &platform)
            .env("VERUNA_OUTPUT_DIR", output)
            .env("CARGO_TARGET_DIR", cache),
        &format!("подготовка {platform}"),
    )?;
    if target.os == "windows" {
        let exe = &native.windows.as_ref().unwrap().main_exe;
        only(output, &[exe])?;
        windows_exe(&read_limited(&output.join(exe), BINARY_LIMIT)?, version)?;
        return Ok(output.to_owned());
    }
    only(output, &[&settings.bundle])?;
    let bundle = output.join(&settings.bundle);
    for dir in ["", "Contents", "Contents/MacOS", "Contents/Resources"] {
        ensure!(
            bundle.join(dir).symlink_metadata()?.is_dir(),
            "Ожидается каталог пакета без symlink"
        );
    }
    plist(
        settings,
        version,
        &read_limited(&bundle.join("Contents/Info.plist"), 1024 * 1024)?,
    )?;
    let exe = bundle.join("Contents/MacOS").join(&settings.main_exe);
    inspect::executable(&read_limited(&exe, BINARY_LIMIT)?, target, false)?;
    codesign(project, &bundle)?;
    check_version(project, &exe, version)?;
    Ok(bundle)
}
