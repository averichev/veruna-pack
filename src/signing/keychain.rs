//! A local opt-in for one checkout and one committed production configuration.
//! Nothing in a release profile can select a Keychain account or service.
use super::{Material, expand, read_secret};
use crate::{config::Project, native::Delivery};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    env, fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalSigning {
    repository: PathBuf,
    private_key_file: PathBuf,
    service: String,
    account: String,
}

fn protected(path: &Path, root: &Path) -> Result<()> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_file()
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o077 == 0
            && path.is_absolute()
            && path.canonicalize()? == path
            && !path.starts_with(root),
        "Файл настройки подписи и ключ должны принадлежать владельцу, иметь права 600 и находиться вне репозитория без симлинков"
    );
    Ok(())
}

fn lookup(service: &str, account: &str) -> Result<Zeroizing<String>> {
    let result = Command::new("/usr/bin/security")
        .env_clear()
        .args(["find-generic-password", "-s", service, "-a", account, "-w"])
        .output()
        .context("Не удалось открыть связку ключей macOS")?;
    let bytes = Zeroizing::new(result.stdout);
    ensure!(
        result.status.success(),
        "Связка ключей macOS не выдала пароль ключа обновлений"
    );
    let text = std::str::from_utf8(&bytes).context("Для пароля в связке ключей нужен UTF-8")?;
    let value = text.strip_suffix('\n').unwrap_or(text);
    ensure!(!value.is_empty(), "В связке ключей пустой пароль");
    Ok(Zeroizing::new(value.to_owned()))
}

pub(super) fn load(project: &Project) -> Result<Option<Material>> {
    let signing = &project.config.signing;
    if project.config.native.as_ref().and_then(|n| n.delivery) != Some(Delivery::Production)
        || signing.private_key_file.is_some()
        || env::var_os(&signing.private_key_env).is_some()
        || signing
            .password_env
            .as_ref()
            .is_some_and(|k| env::var_os(k).is_some())
    {
        return Ok(None);
    }
    let Some(home) = env::var_os("HOME") else {
        return Ok(None);
    };
    let dir = PathBuf::from(home).join(".config/veruna-pack/signing");
    load_at(project, &dir, lookup)
}

fn load_at(
    project: &Project,
    dir: &Path,
    password: impl FnOnce(&str, &str) -> Result<Zeroizing<String>>,
) -> Result<Option<Material>> {
    let path = dir.join(format!("{}.toml", project.fingerprint));
    if !path.try_exists()? {
        return Ok(None);
    }
    let root = project.root.canonicalize()?;
    protected(&path, &root)?;
    let cfg: LocalSigning = toml::from_str(&fs::read_to_string(path)?)
        .map_err(|_| anyhow::anyhow!("Проверьте локальные настройки подписи VerunaPack"))?;
    ensure!(
        cfg.repository == root,
        "Ключ обновлений привязан к другой рабочей копии"
    );
    ensure!(
        !cfg.service.is_empty() && !cfg.account.is_empty(),
        "Укажите service и account связки ключей"
    );
    let key = expand(&cfg.private_key_file)?;
    protected(&key, &root)?;
    let pem = Zeroizing::new(read_secret(project, &key)?);
    ensure!(
        pem.starts_with("-----BEGIN ENCRYPTED PRIVATE KEY-----"),
        "Для связки ключей нужен зашифрованный PKCS#8"
    );
    Material::decode(project, pem, password(&cfg.service, &cfg.account)?).map(Some)
}

#[test]
fn operator_file_binds_keychain_to_checkout_and_fingerprint() -> Result<()> {
    use crate::test_support::Fixture;
    use ed25519_dalek::{SigningKey, pkcs8::EncodePrivateKey};
    use pkcs8::{PrivateKeyInfo, pkcs5::pbes2::Parameters};
    use std::os::unix::fs::{PermissionsExt, symlink};

    let f = Fixture::new("0.1.0", false);
    let mut project = f.project();
    let dir = f.temp.path().canonicalize()?;
    let key = dir.join("encrypted.pem");
    let der = SigningKey::from_bytes(&[7; 32]).to_pkcs8_der()?;
    let params = Parameters::pbkdf2_sha256_aes256cbc(1000, &[2; 16], &[3; 16]).unwrap();
    let pem = PrivateKeyInfo::try_from(der.as_bytes())?
        .encrypt_with_params(params, "fixture password")?
        .to_pem("ENCRYPTED PRIVATE KEY", pkcs8::LineEnding::LF)?;
    fs::write(&key, pem.as_bytes())?;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let cfg = dir.join(format!("{}.toml", project.fingerprint));
    fs::write(
        &cfg,
        format!(
            "repository = '{}'\nprivate_key_file = '{}'\nservice = 'test'\naccount = 'signer'\n",
            project.root.canonicalize()?.display(),
            key.display()
        ),
    )?;
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o600))?;
    let never = |_: &str, _: &str| -> Result<Zeroizing<String>> { panic!("unexpected lookup") };
    assert!(matches!(
        load_at(&project, &dir, |service, account| {
            assert_eq!((service, account), ("test", "signer"));
            Ok(Zeroizing::new("fixture password".into()))
        })?,
        Some(Material::Ed25519(_))
    ));
    let error = load_at(&project, &dir, |_, _| {
        Ok(Zeroizing::new("wrong password".into()))
    })
    .err()
    .unwrap()
    .to_string();
    assert!(!error.contains("wrong password"));
    let mut other = project.clone();
    other.root = tempfile::tempdir_in(&dir)?.keep();
    assert!(load_at(&other, &dir, never).is_err());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644))?;
    assert!(load_at(&project, &dir, never).is_err());
    let moved = key.with_extension("other");
    fs::rename(&key, &moved)?;
    fs::set_permissions(&moved, fs::Permissions::from_mode(0o600))?;
    symlink(moved, key)?;
    assert!(load_at(&project, &dir, never).is_err());
    project.fingerprint = "b".repeat(64);
    assert!(load_at(&project, &dir, never)?.is_none());
    Ok(())
}
