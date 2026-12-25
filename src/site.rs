use crate::{node, process};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

// The marker also keeps the generated folder out of Git without editing a project.
const MARKER: &str = "# veruna-pack website-dist\n*\n";

pub struct Site {
    source: PathBuf,
    output: PathBuf,
}

impl Site {
    pub fn discover(directory: &Path) -> Result<Option<Self>> {
        for dir in directory.ancestors() {
            if ["release.toml", "Cargo.toml", "src-tauri/tauri.conf.json"]
                .iter()
                .any(|file| dir.join(file).is_file())
            {
                break;
            }
            if matches!(
                dir.file_name().and_then(|s| s.to_str()),
                Some("site" | "website")
            ) {
                let index = dir.join("index.html");
                ensure!(index.is_file(), "Нет главной страницы {}", index.display());
                let parent = if dir.join(".git").exists() {
                    dir
                } else {
                    dir.parent().context("Нет родительского каталога сайта")?
                };
                return Ok(Some(Self {
                    source: dir.to_owned(),
                    output: parent.join("website-dist"),
                }));
            }
            if dir.join(".git").exists() {
                break;
            }
        }
        Ok(None)
    }

    pub fn plan(&self, json: bool) -> Result<()> {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "profile": "website",
                    "source_dir": self.source,
                    "output_dir": self.output,
                }))?
            );
        } else {
            println!(
                "Статический сайт: {}\nРезультат: {}",
                self.source.display(),
                self.output.display()
            );
        }
        Ok(())
    }

    pub fn build(&self) -> Result<()> {
        let tools = tempfile::tempdir()?;
        let cwd = tools.path();
        for (name, bytes) in [
            (
                "package.json",
                include_str!("../build-support/website/package.json"),
            ),
            (
                "package-lock.json",
                include_str!("../build-support/website/package-lock.json"),
            ),
            (
                "build.mjs",
                include_str!("../build-support/website/build.mjs"),
            ),
            (
                "sizes.mjs",
                include_str!("../build-support/website/sizes.mjs"),
            ),
        ] {
            fs::write(cwd.join(name), bytes)?;
        }
        let node = node::resolve_for(cwd, Path::new("."), &[])?;
        process::run(
            node.isolated("npm", cwd)?.args([
                "ci",
                "--prefer-offline",
                "--no-audit",
                "--no-fund",
                "--ignore-scripts",
                "--include=optional",
            ]),
            "подготовка инструментов сборки сайта",
        )?;

        let stage = tempfile::Builder::new()
            .prefix(".website-dist-")
            .tempdir_in(self.output.parent().unwrap())?;
        let next = stage.path().join("next");
        fs::create_dir(&next)?;
        let mut build = node.isolated("node", cwd)?;
        for key in ["PUBLIC_SITE_URL", "CHROME_PATH"] {
            if let Some(value) = std::env::var_os(key) {
                build.env(key, value);
            }
        }
        process::run(
            build.arg("build.mjs").arg(&self.source).arg(&next),
            "оптимизация сайта",
        )?;
        ensure!(
            next.join("index.html").is_file(),
            "Сборка не создала index.html"
        );
        fs::write(next.join(".gitignore"), MARKER)?;
        self.replace(stage, &next)?;
        println!("Сайт собран: {}", self.output.display());
        Ok(())
    }

    fn replace(&self, stage: tempfile::TempDir, next: &Path) -> Result<()> {
        let previous = stage.path().join("previous");
        let exists = match self.output.symlink_metadata() {
            Ok(meta) => {
                let marker = self.output.join(".gitignore");
                ensure!(
                    meta.is_dir()
                        && (fs::read_dir(&self.output)?.next().is_none()
                            || (marker.symlink_metadata().is_ok_and(|m| m.is_file())
                                && fs::read_to_string(marker).is_ok_and(|text| text == MARKER))),
                    "В {} уже есть посторонние файлы или ссылка. Переместите их перед сборкой",
                    self.output.display()
                );
                fs::rename(&self.output, &previous)?;
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = fs::rename(next, &self.output) {
            if exists && let Err(restore) = fs::rename(&previous, &self.output) {
                let _ = stage.keep();
                anyhow::bail!(
                    "Ошибка замены сайта: {error}. Ошибка восстановления: {restore}. Предыдущая сборка сохранена в {}",
                    previous.display()
                );
            }
            return Err(error).context("Не удалось заменить сборку сайта");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_unmanaged_output_and_restores_managed_output_after_a_failed_move() -> Result<()> {
        let project = tempfile::tempdir()?;
        let source = project.path().join("site");
        fs::create_dir(&source)?;
        fs::write(source.join("index.html"), "page")?;
        let site = Site::discover(&source)?.unwrap();
        let replace = || {
            let stage = tempfile::tempdir_in(project.path())?;
            let next = stage.path().join("missing");
            site.replace(stage, &next)
        };
        fs::create_dir(&site.output)?;
        let file = site.output.join("index.html");
        fs::write(&file, "old")?;
        assert!(replace().unwrap_err().to_string().contains("посторонние"));
        fs::write(site.output.join(".gitignore"), MARKER)?;
        assert!(replace().unwrap_err().to_string().contains("заменить"));
        assert_eq!(fs::read_to_string(&file)?, "old");
        #[cfg(unix)]
        {
            let other = project.path().join("other");
            fs::rename(&site.output, &other)?;
            std::os::unix::fs::symlink(other, &site.output)?;
            assert!(replace().unwrap_err().to_string().contains("посторонние"));
            assert_eq!(fs::read_to_string(file)?, "old");
        }
        Ok(())
    }

    #[test]
    fn application_manifests_take_precedence_and_site_detection_stops_at_git() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("website");
        let nested = source.join("nested");
        fs::create_dir_all(nested.join(".git"))?;
        fs::write(source.join("index.html"), "page")?;
        assert!(Site::discover(&nested)?.is_none());
        fs::write(source.join("Cargo.toml"), "")?;
        assert!(Site::discover(&source)?.is_none());
        Ok(())
    }
}
