use crate::config::Project;
use anyhow::{Context, Result, ensure};
use std::{
    path::Path,
    process::{Command, Stdio},
};

pub fn command(project: &Project, program: impl AsRef<std::ffi::OsStr>, cwd: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd).stdin(Stdio::null());
    for name in [
        "RELEASES_TOKEN",
        "VERUNA_PRODUCTION_CONFIG",
        "VERUNA_STAGING_ORIGIN",
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_BUILD_TARGET",
        "CARGO_TARGET_DIR",
        "RUSTC",
        "CARGO_BUILD_RUSTC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "VERUNA_TARGET",
        "VERUNA_RELEASE_VERSION",
        "VERUNA_OUTPUT_DIR",
        "TAURI_SIGNING_PRIVATE_KEY",
        "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
    ] {
        cmd.env_remove(name);
    }
    // Build scripts inherit neither the selected publisher key nor keys from other
    // projects using the default signing environment convention.
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(|s| {
            s.as_bytes()
                .get(..4)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"VPK_"))
                || s.ends_with("_SIGNING_KEY")
                || s.ends_with("_KEY_PASSPHRASE")
        }) {
            cmd.env_remove(name);
        }
    }
    cmd.env_remove(&project.config.signing.private_key_env);
    if let Some(name) = &project.config.signing.password_env {
        cmd.env_remove(name);
    }
    if let Some(rust) = &project.config.rust {
        cmd.env_remove(&rust.version_env);
    }
    cmd
}

pub fn prepend_path(command: &mut Command, directory: &Path) -> Result<()> {
    let path = command
        .get_envs()
        .find(|(name, _)| *name == "PATH")
        .map(|(_, value)| value.unwrap_or_default().to_owned())
        .unwrap_or_else(|| std::env::var_os("PATH").unwrap_or_default());
    let paths = std::iter::once(directory.to_owned()).chain(std::env::split_paths(&path));
    command.env("PATH", std::env::join_paths(paths)?);
    Ok(())
}

pub fn run(cmd: &mut Command, label: &str) -> Result<()> {
    eprintln!("veruna-pack: {label}");
    let status = cmd
        .status()
        .with_context(|| format!("Не удалось запустить {label}"))?;
    ensure!(status.success(), "Ошибка {label}: {status}");
    Ok(())
}

pub fn capture(cmd: &mut Command, label: &str) -> Result<String> {
    let output = cmd
        .output()
        .with_context(|| format!("Не удалось запустить {label}"))?;
    ensure!(
        output.status.success(),
        "Ошибка {label}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().into())
}

pub fn cargo(project: &Project, cwd: &Path, toolchain: &str) -> Command {
    let mut cmd = command(project, "rustup", cwd);
    cmd.args(["run", toolchain, "cargo"]);
    cmd
}

pub fn tool_path(project: &Project, toolchain: &str, tool: &str) -> Result<String> {
    capture(
        command(project, "rustup", &project.root).args(["which", "--toolchain", toolchain, tool]),
        "определение Rust toolchain",
    )
}

#[test]
fn publisher_token_is_explicitly_removed_from_subprocesses() {
    let f = crate::test_support::Fixture::new("0.1.0", false);
    let child = command(&f.project(), "vpk", &f.root);
    assert!(
        child
            .get_envs()
            .any(|(k, v)| k == "RELEASES_TOKEN" && v.is_none())
    );
}
