#![cfg(target_os = "macos")]

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{SigningKey, pkcs8::EncodePrivateKey};
use std::{fs, io::Read, process::Command};

#[test]
fn cli_native_desktop() {
    run("mock");
}

#[test]
#[ignore = "Requires vpk 1.2.161 on PATH. Packages a test app and synthetic PE, never runs installers"]
fn real_vpk_with_test_binaries() {
    run("real");
}

fn run(mode: &str) {
    let dir = tempfile::Builder::new()
        .prefix("native test ")
        .tempdir()
        .unwrap();
    let mut seed = [0; 32];
    fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut seed)
        .unwrap();
    let key = SigningKey::from_bytes(&seed);
    let public = URL_SAFE_NO_PAD.encode(key.verifying_key().as_bytes());
    fs::write(
        dir.path().join("test.pem"),
        key.to_pkcs8_pem(pkcs8::LineEnding::LF).unwrap().as_bytes(),
    )
    .unwrap();
    let result = Command::new("python3")
        .args([
            "-B",
            "tests/native/cli.py",
            env!("CARGO_BIN_EXE_veruna-pack"),
        ])
        .arg(dir.path())
        .arg(public)
        .arg(mode)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
