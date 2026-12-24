use crate::{
    config::{BundleKind, Profile, Project, Target, stable_version},
    inspect,
    plan::Plan,
    signing,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, io::Read, path::Path};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub os: String,
    pub protocol_os: String,
    pub arch: String,
    pub update_targets: Vec<String>,
    pub roles: Vec<String>,
    pub name: String,
    pub signature: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    #[serde(flatten)]
    pub spec: Spec,
    pub size_bytes: u64,
    pub sha256: String,
}
impl std::ops::Deref for Artifact {
    type Target = Spec;
    fn deref(&self) -> &Spec {
        &self.spec
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<crate::native::Delivery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publication_blocked: bool,
    pub schema_version: u8,
    pub application: String,
    pub identifier: String,
    pub profile: Profile,
    pub version: String,
    pub cli_version: String,
    pub source_commit: String,
    pub previous_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_build: Option<crate::native::LocalBuild>,
    pub tag: Option<String>,
    pub config_sha256: String,
    pub artifacts: Vec<Artifact>,
}

pub fn read_manifest(path: &Path) -> Result<(Manifest, semver::Version)> {
    regular(path)?;
    let manifest: Manifest = serde_json::from_slice(&fs::read(path)?)
        .with_context(|| format!("Не удалось прочитать метаданные {}", path.display()))?;
    let version =
        stable_version(&manifest.cli_version).context("Некорректная cli_version в release.json")?;
    Ok((manifest, version))
}

pub fn belongs_to(project: &Project, directory: &Path) -> bool {
    directory.symlink_metadata().is_ok_and(|info| info.is_dir())
        && read_manifest(&directory.join("release.json")).is_ok_and(|(saved, _)| {
            saved.application == project.config.slug
                && saved.identifier == project.identifier()
                && saved.profile == project.config.profile
        })
}

pub fn stem(project: &Project, version: &str, target: &Target) -> String {
    format!(
        "{}-{version}-{}-{}",
        project.config.slug, target.os, target.arch
    )
}

pub fn standalone_name(project: &Project, version: &str, target: &Target) -> String {
    let ext = match target.os.as_str() {
        "windows" => Some("exe"),
        "macos" => Some("tool"),
        _ => project
            .config
            .rust
            .as_ref()
            .and_then(|r| r.linux_extension.as_deref()),
    };
    let name = stem(project, version, target);
    match ext {
        Some(ext) => format!("{name}.{ext}"),
        None => name,
    }
}

pub fn specs(project: &Project, plan: &Plan) -> Vec<Spec> {
    release_specs(project, plan, false)
}

fn release_specs(project: &Project, plan: &Plan, legacy_deb_updater: bool) -> Vec<Spec> {
    let version = plan.version.as_ref().unwrap().to_string();
    let mut result = Vec::new();
    for target in project.targets() {
        let name = stem(project, &version, target);
        let mut add = |name: String, roles: &[&str], signed: bool| {
            let signature = signed.then(|| {
                format!(
                    "{name}.{}",
                    if project.config.profile == Profile::Standalone {
                        "jws"
                    } else {
                        "sig"
                    }
                )
            });
            let spec = Spec {
                os: target.os.clone(),
                protocol_os: target.protocol_os().into(),
                arch: target.arch.clone(),
                update_targets: target.update_targets(&project.config.profile),
                roles: roles.iter().map(|s| (*s).into()).collect(),
                name,
                signature: signature.clone(),
            };
            result.push(spec.clone());
            if let Some(name) = signature {
                result.push(Spec {
                    name,
                    roles: vec!["signature".into()],
                    signature: None,
                    ..spec
                });
            }
        };
        match (&project.config.profile, target.os.as_str()) {
            (Profile::NativeDesktop, _) => {
                let names = project
                    .config
                    .native
                    .as_ref()
                    .unwrap()
                    .names(project, &version, target);
                add(names.installer, &["installer"], false);
                add(names.package, &["archive"], false);
                add(names.update, &["archive"], false);
            }
            (Profile::Standalone, _) => {
                add(
                    standalone_name(project, &version, target),
                    &["executable", "updater"],
                    true,
                );
                if let Some(bundle) = &project.config.bundle {
                    for artifact in &bundle.artifacts {
                        let role = match artifact.kind {
                            BundleKind::Executable => "executable",
                            BundleKind::TarGz => "archive",
                        };
                        add(artifact.filename(&version, target), &[role], false);
                    }
                }
            }
            (Profile::Tauri, "macos") => {
                add(format!("{name}.dmg"), &["installer"], false);
                add(format!("{name}.app.tar.gz"), &["updater"], true);
            }
            (Profile::Tauri, "linux") if legacy_deb_updater => {
                add(format!("{name}.deb"), &["installer", "updater"], true)
            }
            (Profile::Tauri, "linux") => {
                add(format!("{name}.deb"), &["installer"], true);
                add(format!("{name}.AppImage"), &["updater"], true);
            }
            (Profile::Tauri, "windows") => {
                add(format!("{name}-setup.exe"), &["installer", "updater"], true)
            }
            _ => unreachable!(),
        }
    }
    result
}

pub fn release_files(specs: &[Spec]) -> Vec<String> {
    let mut files: Vec<_> = specs.iter().map(|spec| spec.name.clone()).collect();
    files.extend([
        "CHANGELOG.md".into(),
        "release.json".into(),
        "SHA256SUMS".into(),
    ]);
    files.sort();
    files
}

pub fn regular(path: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(path)
            .with_context(|| format!("Отсутствует {}", path.display()))?
            .file_type()
            .is_file(),
        "Ожидается обычный файл: {}",
        path.display()
    );
    Ok(())
}
pub fn digest(path: &Path) -> Result<(u64, String)> {
    regular(path)?;
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = [0; 1024 * 64];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hash.update(&buffer[..n]);
    }
    Ok((size, format!("{:x}", hash.finalize())))
}
pub fn record(directory: &Path, spec: Spec) -> Result<Artifact> {
    let (size_bytes, sha256) = digest(&directory.join(&spec.name))?;
    ensure!(size_bytes > 0, "Пустой файл: {}", spec.name);
    Ok(Artifact {
        spec,
        size_bytes,
        sha256,
    })
}
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    fs::write(path, bytes)?;
    Ok(())
}

pub fn finish(
    project: &Project,
    plan: &Plan,
    directory: &Path,
    material: &signing::Material,
) -> Result<()> {
    let specs = specs(project, plan);
    if let signing::Material::Ed25519(key) = material {
        if let Some(native) = &project.config.native {
            crate::native::sign(project, native, plan, directory, key)?;
        }
        for spec in specs.iter().filter(|s| s.signature.is_some()) {
            let artifact = record(directory, spec.clone())?;
            fs::write(
                directory.join(spec.signature.as_ref().unwrap()),
                signing::sign_jws(
                    project,
                    &plan.version.as_ref().unwrap().to_string(),
                    &artifact,
                    key,
                )?,
            )?;
        }
    }
    let artifacts: Vec<_> = specs
        .into_iter()
        .map(|spec| record(directory, spec))
        .collect::<Result<_>>()?;
    let manifest = Manifest {
        delivery: plan.delivery,
        origin: plan.origin.clone(),
        test_only: plan.test_only,
        publication_blocked: plan.publication_blocked,
        schema_version: 1,
        application: project.config.slug.clone(),
        identifier: project.identifier().into(),
        profile: project.config.profile.clone(),
        version: plan.version.as_ref().unwrap().to_string(),
        cli_version: env!("CARGO_PKG_VERSION").into(),
        source_commit: plan.source_commit.clone(),
        previous_tag: plan.previous_tag.clone(),
        previous_build: plan.previous_build.clone(),
        tag: plan.tag.clone(),
        config_sha256: project.fingerprint.clone(),
        artifacts,
    };
    fs::write(directory.join("CHANGELOG.md"), &plan.changelog)?;
    let path = directory.join("release.json");
    if manifest.profile == Profile::NativeDesktop {
        // The native update JSON carries the JWS. Keep the legacy manifest
        // serialization (including null detached signatures) unchanged.
        let mut json = serde_json::to_value(&manifest)?;
        for entry in json["artifacts"].as_array_mut().unwrap() {
            entry.as_object_mut().unwrap().remove("signature");
        }
        write_json(&path, &json)?;
    } else {
        write_json(&path, &manifest)?;
    }
    fs::write(directory.join("SHA256SUMS"), sums(directory, &plan.files)?)?;
    Ok(())
}

fn sums(directory: &Path, names: &[String]) -> Result<String> {
    let mut sums = String::new();
    for name in names.iter().filter(|n| *n != "SHA256SUMS") {
        sums.push_str(&format!("{}  {name}\n", digest(&directory.join(name))?.1));
    }
    Ok(sums)
}

fn metadata_differences(expected: serde_json::Value, actual: serde_json::Value) -> String {
    let mut differences = Vec::new();
    for (field, expected) in expected.as_object().expect("metadata is an object") {
        let actual = &actual[field];
        if expected != actual {
            differences.push(format!(
                "  {field}: ожидается {expected}; в выпуске {actual}"
            ));
        }
    }
    differences.join("\n")
}

pub fn verify(project: &Project, plan: &Plan, directory: &Path) -> Result<()> {
    verify_using(project, plan, directory, inspect::verify)
}

pub fn verify_using(
    project: &Project,
    plan: &Plan,
    directory: &Path,
    inspect: impl Fn(&Project, &Plan, &Path, &Spec) -> Result<()>,
) -> Result<()> {
    ensure!(
        plan.version.is_some(),
        "Для текущего коммита не рассчитан выпуск"
    );
    ensure!(
        fs::symlink_metadata(directory)?.file_type().is_dir(),
        "Ожидается каталог выпуска без symlink: {}",
        directory.display()
    );
    let absolute = directory.canonicalize()?;
    let directory = absolute.as_path();
    let names: BTreeSet<_> = fs::read_dir(directory)?
        .map(|entry| {
            entry?
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Имя не UTF-8"))
        })
        .collect::<Result<_>>()?;
    let saved = read_manifest(&directory.join("release.json"));
    let legacy_deb_updater = saved
        .as_ref()
        .is_ok_and(|(_, v)| *v < semver::Version::new(0, 2, 0));
    let expected = release_specs(project, plan, legacy_deb_updater);
    let files = release_files(&expected);
    let expected_names: BTreeSet<_> = files.iter().cloned().collect();
    if names != expected_names {
        let missing: Vec<_> = expected_names.difference(&names).cloned().collect();
        let extra: Vec<_> = names.difference(&expected_names).cloned().collect();
        let list = |names: &[String]| {
            if names.is_empty() {
                " нет".into()
            } else {
                format!("\n  {}", names.join("\n  "))
            }
        };
        let legacy_hint = if names.contains("build.json") && !names.contains("release.json") {
            "\nНайден build.json без release.json: это не полный комплект VerunaPack."
        } else {
            ""
        };
        anyhow::bail!(
            "Неверный состав выпуска {}\nОтсутствуют файлы ({}):{}\nЛишние файлы ({}):{}{legacy_hint}",
            directory.display(),
            missing.len(),
            list(&missing),
            extra.len(),
            list(&extra)
        );
    }
    for name in &names {
        regular(&directory.join(name))?;
    }
    ensure!(
        fs::read_to_string(directory.join("CHANGELOG.md"))? == plan.changelog,
        "CHANGELOG.md не соответствует диапазону Git {}..{}",
        plan.previous_build
            .as_ref()
            .map(|b| b.source_commit.as_str())
            .or(plan.previous_tag.as_deref())
            .unwrap_or("начало истории"),
        plan.source_commit
    );
    let (manifest, _) = saved?;
    ensure!(
        manifest.test_only == plan.test_only,
        "Неверная отметка test_only"
    );
    ensure!(
        manifest.publication_blocked == plan.publication_blocked,
        "Неверная отметка publication_blocked"
    );
    let differences = metadata_differences(
        serde_json::json!({
            "schema_version": 1,
            "application": project.config.slug,
            "identifier": project.identifier(),
            "profile": project.config.profile,
            "version": plan.version.as_ref().map(ToString::to_string),
            "source_commit": plan.source_commit,
            "previous_tag": plan.previous_tag,
            "previous_build": plan.previous_build,
            "tag": plan.tag,
            "config_sha256": project.fingerprint,
            "delivery": plan.delivery,
            "origin": plan.origin,
        }),
        serde_json::to_value(&manifest)?,
    );
    ensure!(
        differences.is_empty(),
        "release.json не соответствует плану:\n{differences}"
    );
    ensure!(
        manifest.artifacts.len() == expected.len(),
        "Неверное число артефактов в release.json: ожидается {}, в выпуске {}",
        expected.len(),
        manifest.artifacts.len()
    );
    for (artifact, spec) in manifest.artifacts.iter().zip(expected) {
        let differences = metadata_differences(
            serde_json::to_value(&spec)?,
            serde_json::to_value(&artifact.spec)?,
        );
        ensure!(
            differences.is_empty(),
            "Метаданные артефакта в release.json не соответствуют плану: {}\n{differences}",
            spec.name
        );
        let (size_bytes, sha256) = digest(&directory.join(&spec.name))?;
        ensure!(
            size_bytes > 0 && artifact.size_bytes == size_bytes && artifact.sha256 == sha256,
            "Повреждён файл {}\n  Размер: ожидается {} байт; фактически {} байт\n  SHA-256: ожидается {}; фактически {}",
            spec.name,
            artifact.size_bytes,
            size_bytes,
            artifact.sha256,
            sha256
        );
        if let Some(signature) = &spec.signature {
            let signature_path = directory.join(signature);
            let signature = fs::read_to_string(&signature_path)
                .with_context(|| format!("Не удалось прочитать {}", signature_path.display()))?;
            match project.config.profile {
                Profile::NativeDesktop => {
                    anyhow::bail!("Для native-desktop ожидается подписанный JSON")
                }
                Profile::Standalone => {
                    signing::verify_jws(project, &manifest.version, artifact, &signature)
                }
                Profile::Tauri => {
                    signing::verify_tauri(project, &directory.join(&spec.name), &signature)
                }
            }
            .with_context(|| format!("Проверка подписи {}", signature_path.display()))?;
        }
        if spec.roles != ["signature"] {
            inspect(project, plan, directory, &spec)
                .with_context(|| format!("Проверка {}", spec.name))?;
        }
    }
    ensure!(
        fs::read_to_string(directory.join("SHA256SUMS"))? == sums(directory, &files)?,
        "SHA256SUMS повреждён или не покрывает все файлы"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        build::collect_tauri,
        test_support::{Fixture, verify_transaction},
    };
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[test]
    fn declared_companions_are_required_and_hashed_with_the_signed_release() -> Result<()> {
        let fixture = Fixture::seeded(false);
        let config = fixture.root.join("release.toml");
        let base = fs::read_to_string(&config)?;
        let bundle = r#"
[bundle]
script = 'package.sh'
artifacts = [{name='admin', kind='executable'}, {name='assets', kind='tar-gz'}]
"#;
        fs::write(fixture.root.join("package.sh"), "exit 0")?;
        fs::write(&config, base + bundle)?;
        fixture.commit("chore: describe bundle");
        let project = fixture.discover()?;
        let plan = crate::plan::calculate(&project)?;
        let output = fixture.release();
        fs::create_dir_all(&output)?;
        let material = signing::Material::load(&project)?;
        crate::test_support::fake_build(&project, &plan, &output, &output, &material)?;
        finish(&project, &plan, &output, &material)?;
        verify_transaction(&project, &plan, &output)?;
        let (manifest, _) = read_manifest(&output.join("release.json"))?;
        for (name, role) in [
            ("admin-0.3.0-linux-x86_64", "executable"),
            ("assets-0.3.0-linux-x86_64.tar.gz", "archive"),
        ] {
            let artifact = manifest.artifacts.iter().find(|a| a.name == name).unwrap();
            assert_eq!(artifact.roles, [role]);
            assert!(artifact.signature.is_none());
            assert!(plan.files.contains(&name.to_owned()));
        }
        let archive = output.join("assets-0.3.0-linux-x86_64.tar.gz");
        fs::write(&archive, "modified")?;
        assert!(verify_transaction(&project, &plan, &output).is_err());
        fs::remove_file(archive)?;
        assert!(finish(&project, &plan, &output, &material).is_err());
        Ok(())
    }

    #[test]
    fn tauri_linux_verifies_signed_appimages_and_legacy_deb_releases() -> Result<()> {
        let fixture = Fixture::seeded(false);
        let mut project = fixture.project();
        project.config.profile = Profile::Tauri;
        project.config.targets.retain(|t| t.os == "linux");
        let keys = minisign::KeyPair::generate_unencrypted_keypair()?;
        project.identity = serde_json::json!({
            "identifier": "com.example.sample",
            "plugins": {"updater": {"pubkey": STANDARD.encode(keys.pk.to_box()?.to_string())}}
        });
        let plan = crate::plan::calculate(&project)?;
        let bundle = fixture.temp.path().join("bundle");
        let output = fixture.release();
        fs::create_dir_all(&output)?;
        for (folder, suffix) in [("deb", "deb"), ("appimage", "AppImage")] {
            fs::create_dir_all(bundle.join(folder))?;
            let package = bundle
                .join(folder)
                .join(format!("Sample_0.3.0_amd64.{suffix}"));
            fs::write(&package, suffix)?;
            let signature = minisign::sign(
                Some(&keys.pk),
                &keys.sk,
                fs::File::open(&package)?,
                None,
                None,
            )?;
            fs::write(
                package.with_added_extension("sig"),
                STANDARD.encode(signature.into_string()),
            )?;
        }
        collect_tauri(
            &project,
            "0.3.0",
            &project.config.targets[0],
            &bundle,
            &output,
        )?;
        let material = signing::Material::Tauri {
            encoded: Default::default(),
            password: Default::default(),
        };
        finish(&project, &plan, &output, &material)?;
        verify_transaction(&project, &plan, &output)?;
        let manifest_path = output.join("release.json");
        let mut legacy: Manifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
        let deb = &legacy.artifacts[0];
        let image = &legacy.artifacts[2];
        assert_eq!(deb.roles, ["installer"]);
        assert_eq!(image.roles, ["updater"]);
        assert_eq!(image.update_targets, ["linux-x86_64"]);
        assert_eq!(image.name, "sample-0.3.0-linux-x86_64.AppImage");
        let image_sig = output.join(image.signature.as_ref().unwrap());
        assert_eq!(
            image_sig,
            output.join("sample-0.3.0-linux-x86_64.AppImage.sig")
        );
        fs::copy(output.join(deb.signature.as_ref().unwrap()), &image_sig)?;
        finish(&project, &plan, &output, &material)?;
        let error = verify_transaction(&project, &plan, &output).unwrap_err();
        assert!(format!("{error:#}").contains("Неверная подпись Tauri"));

        fs::remove_file(&image_sig)?;
        let error = verify_transaction(&project, &plan, &output).unwrap_err();
        assert!(error.to_string().contains("Отсутствуют файлы (1)"));
        assert!(
            error
                .to_string()
                .contains("sample-0.3.0-linux-x86_64.AppImage.sig")
        );
        fs::remove_file(output.join(&image.name))?;
        assert!(
            verify_transaction(&project, &plan, &output)
                .unwrap_err()
                .to_string()
                .contains("Отсутствуют файлы (2)")
        );

        legacy.cli_version = "0.1.0".into();
        legacy.artifacts.truncate(2);
        legacy.artifacts[0].spec.roles.push("updater".into());
        write_json(&manifest_path, &legacy)?;
        let old_files = release_files(&release_specs(&project, &plan, true));
        fs::write(output.join("SHA256SUMS"), sums(&output, &old_files)?)?;
        verify_transaction(&project, &plan, &output)
    }
}
