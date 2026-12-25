//! Native stages are inputs to Velopack. Only the two final files per platform
//! and their signed description leave the transaction's private work directory.
mod build;
mod history;
mod package;
pub(crate) mod production;
mod stage;
mod update;

pub use build::build;
pub use history::{LocalBuild, local_history};
pub use update::{described_commit, sign, verify};

use crate::{
    artifacts,
    config::{Config, Project, Target, relative},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    Staging,
    Production,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Native {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    pack_id: String,
    macos: Option<Mac>,
    windows: Option<Windows>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Mac {
    stage_script: PathBuf,
    bundle: String,
    bundle_id: String,
    main_exe: String,
    channel: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Windows {
    main_exe: String,
    channel: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<PathBuf>,
}

fn name(s: &str) -> bool {
    s.len() <= 100
        && s.split('.').all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphanumeric())
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        })
}

fn windows_name(value: &str) -> bool {
    // Windows reserves device names even when they have an extension.
    let stem = value
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    name(value)
        && !matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN")
        && !matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
}

impl Native {
    pub fn validate(&self, targets: &[Target]) -> Result<()> {
        if self.delivery == Some(Delivery::Production) {
            ensure!(
                targets.len() == 2 && self.macos.is_some() && self.windows.is_some(),
                "Production требует macOS Universal и Windows x64"
            );
        }
        ensure!(name(&self.pack_id), "Некорректный native.pack_id");
        for t in targets {
            ensure!(
                match t.os.as_str() {
                    "macos" => self.macos.is_some(),
                    "windows" => self.windows.is_some(),
                    _ => false,
                },
                "Нет секции [native.{}]",
                t.os
            );
        }
        let valid_channel = |s: &str| name(s) && s == s.to_ascii_lowercase();
        if let Some(m) = &self.macos {
            relative(&m.stage_script).context("native.macos.stage_script")?;
            ensure!(
                m.bundle.strip_suffix(".app").is_some_and(name),
                "Некорректный native.macos.bundle"
            );
            ensure!(
                name(&m.bundle_id) && !m.bundle_id.contains('_'),
                "Некорректный native.macos.bundle_id"
            );
            ensure!(
                name(&m.main_exe)
                    && !m.main_exe.eq_ignore_ascii_case("UpdateMac")
                    && !m.main_exe.eq_ignore_ascii_case("sq.version"),
                "Некорректный native.macos.main_exe"
            );
            ensure!(
                valid_channel(&m.channel),
                "Некорректный native.macos.channel"
            );
        }
        if let Some(w) = &self.windows {
            if let Some(icon) = &w.icon {
                relative(icon).context("native.windows.icon")?;
                ensure!(
                    icon.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("ico")),
                    "Для native.windows.icon требуется файл .ico"
                );
            }
            ensure!(
                windows_name(&self.pack_id),
                "Недопустимый native.pack_id для Windows"
            );
            ensure!(
                w.main_exe.strip_suffix(".exe").is_some_and(windows_name)
                    && !w.main_exe.eq_ignore_ascii_case("Squirrel.exe")
                    && !w
                        .main_exe
                        .eq_ignore_ascii_case(&format!("{}_ExecutionStub.exe", self.pack_id)),
                "Некорректный native.windows.main_exe"
            );
            ensure!(
                valid_channel(&w.channel),
                "Некорректный native.windows.channel"
            );
            ensure!(
                self.macos.as_ref().is_none_or(|m| m.channel != w.channel),
                "Каналы native должны различаться"
            );
        }
        Ok(())
    }

    pub fn validate_paths(&self, root: &Path, config: &Config, settings: &Path) -> Result<()> {
        let source = |path: &Path| -> Result<()> {
            let full = root.join(path);
            artifacts::regular(&full)?;
            let resolved = full.canonicalize()?;
            let relative = resolved.strip_prefix(root)?;
            ensure!(
                resolved == full
                    && !relative.starts_with(".git")
                    && !relative.starts_with("releases")
                    && !config.exclude.iter().any(|e| relative.starts_with(e)),
                "Ожидается файл в исходниках без symlink: {}",
                path.display()
            );
            Ok(())
        };
        source(settings)?;
        if self.delivery.is_some() {
            source(&config.app.join("release/updates.toml"))?;
            source(&config.app.join("release.toml"))?;
        }
        source(&config.app.join("Cargo.toml"))?;
        source(config.signing.identity.as_ref().unwrap())?;
        if let Some(m) = &self.macos {
            source(&config.app.join(&m.stage_script)).context("native.macos.stage_script")?;
        }
        if let Some(icon) = self.windows.as_ref().and_then(|w| w.icon.as_ref()) {
            source(&config.app.join(icon)).context("native.windows.icon")?;
        }
        Ok(())
    }

    fn channel(&self, target: &Target) -> &str {
        if target.os == "macos" {
            &self.macos.as_ref().unwrap().channel
        } else {
            &self.windows.as_ref().unwrap().channel
        }
    }

    pub fn names(&self, project: &Project, version: &str, target: &Target) -> Names {
        let id = &self.pack_id;
        let channel = self.channel(target);
        let ext = if target.os == "macos" { "pkg" } else { "exe" };
        // DefaultName.GetSuggestedReleaseName omits the default Windows channel.
        let suffix = if target.os == "windows" && channel == "win" {
            String::new()
        } else {
            format!("-{channel}")
        };
        Names {
            package: format!("{id}-{version}{suffix}-full.nupkg"),
            installer: format!("{id}-{channel}-Setup.{ext}"),
            update: format!("{}-update.json", artifacts::stem(project, version, target)),
        }
    }
}

pub struct Names {
    pub package: String,
    pub installer: String,
    pub update: String,
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    artifacts::regular(path)?;
    ensure!(
        (1..=limit).contains(&fs::metadata(path)?.len()),
        "Недопустимый размер {}",
        path.display()
    );
    Ok(fs::read(path)?)
}

const BINARY_LIMIT: u64 = 256 * 1024 * 1024;

#[cfg(test)]
mod tests;
