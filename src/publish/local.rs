use super::*;
use crate::{
    config::{ReleaseLayout, stable_version},
    git,
};
use semver::Version;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Serialize)]
pub(super) struct Candidate {
    pub directory: PathBuf,
    pub version: Version,
    pub targets: Vec<String>,
    pub reason: Option<String>,
}

impl Candidate {
    pub fn label(&self) -> String {
        format!(
            "{} · {} · {}",
            self.version,
            self.targets.join(", "),
            self.directory.display()
        )
    }

    pub fn compare(&mut self, remote: &public::Catalog) {
        if self.reason.is_none() {
            self.reason = remote
                .check_version(&self.version, self.targets.iter().map(String::as_str))
                .err()
                .map(|e| e.to_string());
        }
    }
}

// Read only the manifest and file metadata for the inventory. No keys, execution or unpacking
// until the operator chooses a directory. The inventory never authorizes a POST.
pub(super) fn scan(project: &Project) -> Result<Vec<Candidate>> {
    let mut parent = project.root.join("releases");
    if !parent.try_exists()? {
        return Ok(vec![]);
    }
    ensure!(
        parent.symlink_metadata()?.is_dir(),
        "releases должен быть каталогом без symlink"
    );
    if let ReleaseLayout::Grouped(group) = project.release_layout() {
        parent.push(group);
        if !parent.try_exists()? {
            return Ok(vec![]);
        }
        ensure!(
            parent.symlink_metadata()?.is_dir(),
            "Недопустимый каталог группы"
        );
    }
    let head = git::head(&project.root)?;
    let mut result = Vec::new();
    for item in fs::read_dir(parent)? {
        let item = item?;
        if !item.file_type()?.is_dir() || item.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = item.path();
        let Ok((saved, _)) = artifacts::read_manifest(&path.join("release.json")) else {
            continue;
        };
        if saved.application != project.config.slug
            || saved.profile != project.config.profile
            || saved.identifier != project.identifier()
        {
            continue;
        }
        let Ok(version) = stable_version(&saved.version) else {
            continue;
        };
        let mut selected = project.clone();
        selected.select_release_directory(&path)?;
        if project.platform.is_some() && selected.platform != project.platform {
            continue;
        }
        let directory = project.release_path(&saved.version, selected.platform.as_ref());
        if project.root.join(&directory) != path {
            continue;
        }
        let targets = selected
            .targets()
            .iter()
            .map(|t| format!("{}-{}", t.protocol_os(), t.arch))
            .collect();
        let reason = if saved.source_commit != head {
            Some("другой коммит")
        } else if saved.config_sha256 != project.fingerprint {
            Some("изменились настройки сборки")
        } else if saved.profile == Profile::NativeDesktop && saved.delivery.is_none() {
            Some("локальный тестовый комплект")
        } else if saved.test_only && selected.platform.is_some() {
            Some("для стенда нужны обе платформы")
        } else if !complete(&path, &saved.artifacts)? {
            Some("неверный состав или размер файлов")
        } else if !saved.publication_blocked
            && git::tag_commit(&project.root, &format!("v{version}"))?.as_ref() != Some(&head)
        {
            Some("нет тега на коммите сборки, повторите build")
        } else {
            None
        };
        result.push(Candidate {
            directory,
            version,
            targets,
            reason: reason.map(str::to_owned),
        });
    }
    result.sort_by(|a, b| {
        b.version
            .cmp(&a.version)
            .then_with(|| a.directory.cmp(&b.directory))
    });
    Ok(result)
}

fn complete(path: &Path, artifacts: &[Artifact]) -> Result<bool> {
    let mut files = std::collections::BTreeMap::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Ok(false);
        }
        files.insert(entry.file_name(), entry.metadata()?.len());
    }
    // Never use a path from an unverified manifest for filesystem access.
    for name in ["CHANGELOG.md", "release.json", "SHA256SUMS"] {
        if files.remove(std::ffi::OsStr::new(name)).unwrap_or_default() == 0 {
            return Ok(false);
        }
    }
    Ok(!artifacts.is_empty()
        && artifacts.iter().all(|a| {
            a.size_bytes > 0 && files.remove(std::ffi::OsStr::new(&a.name)) == Some(a.size_bytes)
        })
        && files.is_empty())
}
