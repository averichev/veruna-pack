use super::{Native, package, read_limited};
use crate::{
    artifacts,
    config::{Project, Target},
    plan::Plan,
    signing,
};
use anyhow::Result;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use std::path::Path;

const TYPE: &str = "veruna-native-update+jws";

// A historical release is not required to be in the local Git checkout.
// This untrusted hint becomes usable only after verify() checks both JWS.
pub fn described_commit(path: &Path) -> Result<String> {
    use anyhow::{Context, ensure};
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let envelope: Envelope = serde_json::from_slice(&read_limited(path, 8192)?)?;
    let part = envelope.jws.split('.').nth(1).context("Нет payload JWS")?;
    let data: Payload = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part)?)?;
    let commit = data.source_commit;
    ensure!(
        matches!(commit.len(), 40 | 64) && commit.bytes().all(|c| c.is_ascii_hexdigit()),
        "Неверный source_commit"
    );
    Ok(commit)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    jws: String,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
struct Payload {
    schema_version: u8,
    product_id: String,
    slug: String,
    pack_id: String,
    version: String,
    source_commit: String,
    target: String,
    channel: String,
    package: File,
    installer: File,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
struct File {
    file_name: String,
    size_bytes: u64,
    sha256: String,
}

fn payload(
    project: &Project,
    native: &Native,
    version: &str,
    source_commit: &str,
    directory: &Path,
    target: &Target,
) -> Result<(Payload, String)> {
    let names = native.names(project, version, target);
    let measure = |file_name: String| -> Result<File> {
        let (size_bytes, sha256) = artifacts::digest(&directory.join(&file_name))?;
        Ok(File {
            file_name,
            size_bytes,
            sha256,
        })
    };
    Ok((
        Payload {
            schema_version: 1,
            product_id: project.identifier().into(),
            slug: project.config.slug.clone(),
            pack_id: native.pack_id.clone(),
            version: version.into(),
            source_commit: source_commit.into(),
            target: format!("{}-{}", target.protocol_os(), target.arch),
            channel: native.channel(target).to_owned(),
            package: measure(names.package)?,
            installer: measure(names.installer)?,
        },
        names.update,
    ))
}

pub fn sign(
    project: &Project,
    native: &Native,
    plan: &Plan,
    directory: &Path,
    key: &SigningKey,
) -> Result<()> {
    let version = plan.version.as_ref().unwrap().to_string();
    for target in project.targets() {
        let (data, name) = payload(
            project,
            native,
            &version,
            &plan.source_commit,
            directory,
            target,
        )?;
        let jws = signing::sign_compact(project, TYPE, &data, key)?;
        artifacts::write_json(&directory.join(name), &Envelope { jws })?;
    }
    Ok(())
}

// Checking a local predecessor needs the signed commit and file hashes only.
// Planning must not unpack or run an installer.
fn verified_payload(
    project: &Project,
    native: &Native,
    version: &str,
    source_commit: &str,
    directory: &Path,
    target: &Target,
) -> Result<Payload> {
    let (data, name) = payload(project, native, version, source_commit, directory, target)?;
    let envelope: Envelope = serde_json::from_slice(&read_limited(&directory.join(name), 8192)?)?;
    signing::verify_compact(project, TYPE, &data, &envelope.jws)?;
    Ok(data)
}

pub(super) fn check_build(
    project: &Project,
    saved: &artifacts::Manifest,
    directory: &Path,
) -> Result<()> {
    verified_payload(
        project,
        project.config.native.as_ref().unwrap(),
        &saved.version,
        &saved.source_commit,
        directory,
        project.platform.as_ref().unwrap(),
    )?;
    Ok(())
}

pub fn verify(
    project: &Project,
    native: &Native,
    plan: &Plan,
    directory: &Path,
    target: &Target,
) -> Result<()> {
    // Authenticate the bytes before asking any system tool to decode the installer.
    let data = verified_payload(
        project,
        native,
        &plan.version.as_ref().unwrap().to_string(),
        &plan.source_commit,
        directory,
        target,
    )?;
    package::verify(
        project,
        native,
        target,
        plan,
        &directory.join(data.package.file_name),
        &directory.join(data.installer.file_name),
    )
}

#[test]
fn golden_update_matches_an_independent_openssl_signature() -> Result<()> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use serde_json::Value;
    let project = super::tests::fixture("0.2.0").discover()?;
    let vector: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/native-update.json"))?;
    assert_eq!(
        project.identity["updates"]["public_key"],
        vector["public_key"]
    );
    let update: Envelope = serde_json::from_value(vector["update"].clone())?;
    let data: Payload = serde_json::from_value(vector["payload"].clone())?;
    let header = URL_SAFE_NO_PAD.decode(update.jws.split('.').next().unwrap())?;
    assert_eq!(serde_json::from_slice::<Value>(&header)?, vector["header"]);
    signing::verify_compact(&project, TYPE, &data, &update.jws)?;
    let key = SigningKey::from_bytes(&[7; 32]);
    assert_eq!(
        signing::sign_compact(&project, TYPE, &data, &key)?,
        update.jws
    );
    for incorrect in [
        signing::sign_compact(&project, "releases-standalone+jws", &data, &key)?,
        signing::sign_compact(&project, TYPE, &data, &SigningKey::from_bytes(&[1; 32]))?,
    ] {
        assert!(signing::verify_compact(&project, TYPE, &data, &incorrect).is_err());
    }
    let mut other: Payload = serde_json::from_value(vector["payload"].clone())?;
    other.product_id = "ec08b95c-a062-4d85-b309-8a7a3d138391".into();
    let wrong = signing::sign_compact(&project, TYPE, &other, &key)?;
    assert!(signing::verify_compact(&project, TYPE, &data, &wrong).is_err());
    Ok(())
}
