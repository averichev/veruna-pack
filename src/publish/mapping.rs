use super::*;
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct Release {
    pub version: String,
    pub notes: String,
    pub artifacts: Vec<Upload>,
}

#[derive(Serialize)]
pub(super) struct Upload {
    pub target: String,
    pub distribution_role: String,
    pub file_type: String,
    pub file: String,
    pub size_bytes: u64,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standalone_signature: Option<String>,
    #[serde(skip)]
    pub filename: String,
}

impl TryFrom<Artifact> for Upload {
    type Error = anyhow::Error;
    fn try_from(a: Artifact) -> Result<Self> {
        let [target] = a.update_targets.as_slice() else {
            anyhow::bail!("Ожидается одна цель")
        };
        let [role] = a.roles.as_slice() else {
            anyhow::bail!("Ожидается одна роль")
        };
        let (prefix, installer) = match (a.os.as_str(), a.protocol_os.as_str(), a.arch.as_str()) {
            ("macos", "darwin", "universal") => ("mac", "pkg"),
            ("windows", "windows", "x86_64") => ("win", "exe"),
            _ => anyhow::bail!("Неверная платформа native-desktop"),
        };
        ensure!(
            *target == format!("{}-{}", a.protocol_os, a.arch) && a.signature.is_none(),
            "Неверные метаданные {}",
            a.name
        );
        let extension = a.name.rsplit_once('.').context("Нет расширения")?.1;
        let kind = match (role.as_str(), extension) {
            ("installer", ext) if ext == installer => "installer",
            ("archive", "nupkg") if a.name.ends_with("-full.nupkg") => "package",
            ("archive", "json") if a.name.ends_with("-update.json") => "update",
            _ => anyhow::bail!("Недопустимая роль или формат {}", a.name),
        };
        Ok(Self {
            target: target.clone(),
            distribution_role: role.clone(),
            file_type: extension.to_owned(),
            file: format!("{prefix}_{kind}"),
            size_bytes: a.size_bytes,
            sha256: a.sha256,
            filename: a.spec.name,
            signature: None,
            standalone_signature: None,
        })
    }
}

#[derive(Serialize)]
pub(super) struct Part<'a> {
    pub name: &'a str,
    pub filename: String,
}

impl Release {
    // A Windows installer/updater pair references the same multipart file twice.
    pub fn parts(&self) -> Vec<Part<'_>> {
        let mut files = BTreeSet::new();
        let mut parts = Vec::new();
        for a in &self.artifacts {
            if files.insert(&a.file) {
                parts.push(Part {
                    name: &a.file,
                    filename: a.filename.clone(),
                });
            }
            if let Some(name) = &a.signature {
                parts.push(Part {
                    name,
                    filename: format!("{}.sig", a.filename),
                });
            }
            if let Some(name) = &a.standalone_signature {
                parts.push(Part {
                    name,
                    filename: format!("{}.jws", a.filename),
                });
            }
        }
        parts
    }
}

// Input has already been checked against artifacts::specs, including every detached signature.
pub(super) fn uploads(profile: &Profile, artifacts: Vec<Artifact>) -> Result<Vec<Upload>> {
    if *profile == Profile::NativeDesktop {
        return artifacts.into_iter().map(Upload::try_from).collect();
    }
    let mut uploads = Vec::new();
    for (i, a) in artifacts.iter().enumerate() {
        if a.roles == ["signature"] {
            continue;
        }
        let target = format!("{}-{}", a.protocol_os, a.arch);
        let suffix = format!("-{}-{}", a.os, a.arch);
        let format = if a.name.ends_with(".tar.gz") {
            "tar.gz"
        } else if a.name.ends_with(&suffix) {
            ensure!(
                a.os == a.protocol_os,
                "Релизы требуют суффикс -{target} у файла без расширения {}",
                a.name
            );
            "bin"
        } else {
            a.name.rsplit_once('.').context("Нет расширения")?.1
        }
        .to_ascii_lowercase();
        let standalone = *profile == Profile::Standalone;
        for role in &a.roles {
            // Local standalone "updater" means an executable with JWS. The API
            // reserves the updater role exclusively for signed Tauri packages.
            if standalone && role == "updater" {
                continue;
            }
            let updater = role == "updater";
            ensure!(
                !updater || matches!(format.as_str(), "tar.gz" | "appimage" | "exe"),
                "Несовместимый формат обновления Tauri {format}"
            );
            let jws = standalone && a.signature.is_some();
            if updater || jws {
                let ext = if jws { "jws" } else { "sig" };
                let expected = format!("{}.{ext}", a.name);
                ensure!(
                    a.signature.as_deref() == Some(&expected)
                        && artifacts.iter().any(|s| s.name == expected
                            && s.roles == ["signature"]
                            && s.size_bytes <= if jws { 4096 } else { 16384 }),
                    "Нет допустимой подписи {expected}"
                );
            }
            uploads.push(Upload {
                target: target.clone(),
                distribution_role: role.clone(),
                file_type: format.clone(),
                file: format!("file_{i}"),
                filename: a.name.clone(),
                signature: updater.then(|| format!("sig_{i}")),
                standalone_signature: jws.then(|| format!("jws_{i}")),
                size_bytes: a.size_bytes,
                sha256: a.sha256.clone(),
            });
        }
    }
    Ok(uploads)
}
