mod indexing;
mod public_url;

use crate::{git, node, process};
use anyhow::{Context, Result, ensure};
use public_url::PublicUrl;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

// The marker also keeps the generated folder out of Git without editing a project.
const MARKER: &str = "# veruna-pack website-dist\n*\n";
const REPORT_MARKER: &str = "# veruna-pack website-lighthouse\n*\n";
const CHROME: &str = include_str!("../build-support/website/chrome.mjs");

enum Builder {
    Html,
    Astro,
}

pub struct Site {
    source: PathBuf,
    output: PathBuf,
    builder: Builder,
    public_url: Option<PublicUrl>,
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
            let named_site = matches!(
                dir.file_name().and_then(|s| s.to_str()),
                Some("site" | "website")
            );
            let builder = if named_site && dir.join("index.html").is_file() {
                Some(Builder::Html)
            } else if dir.join("package.json").is_file()
                && ["mjs", "js", "ts", "mts"]
                    .iter()
                    .any(|ext| dir.join(format!("astro.config.{ext}")).is_file())
            {
                Some(Builder::Astro)
            } else {
                ensure!(
                    !named_site,
                    "Нет главной страницы {}",
                    dir.join("index.html").display()
                );
                None
            };
            if let Some(builder) = builder {
                let parent = if !named_site || dir.join(".git").exists() {
                    dir
                } else {
                    dir.parent().context("Нет родительского каталога сайта")?
                };
                return Ok(Some(Self {
                    source: dir.to_owned(),
                    output: parent.join("website-dist"),
                    builder,
                    public_url: PublicUrl::resolve(dir, std::env::var("PUBLIC_SITE_URL").ok())?,
                }));
            }
            if dir.join(".git").exists() {
                break;
            }
        }
        Ok(None)
    }

    fn reports(&self) -> PathBuf {
        self.output.with_file_name("website-lighthouse")
    }

    pub fn plan(&self, json: bool) -> Result<()> {
        let builder = match self.builder {
            Builder::Html => "HTML",
            Builder::Astro => "Astro",
        };
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "profile": "website",
                    "builder": builder.to_ascii_lowercase(),
                    "source_dir": self.source,
                    "output_dir": self.output,
                    "lighthouse_dir": self.reports(),
                    "public_site_url": self.public_url.as_ref().map(|url| &url.value),
                    "public_site_url_source": self.public_url.as_ref().map(|url| url.source),
                }))?
            );
        } else {
            println!(
                "Статический сайт ({builder}): {}\nРезультат: {}\nОтчёты Lighthouse: {}",
                self.source.display(),
                self.output.display(),
                self.reports().display()
            );
            if let Some(url) = &self.public_url {
                println!("PUBLIC_SITE_URL={} ({})", url.value, url.source);
            }
        }
        Ok(())
    }

    fn prepare_html(cwd: &Path) -> Result<()> {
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
            ("chrome.mjs", CHROME),
        ] {
            fs::write(cwd.join(name), bytes)?;
        }
        Ok(())
    }

    fn prepare_astro(&self, cwd: &Path) -> Result<()> {
        // Read the working files, including untracked pages, without copying local
        // caches or running npm ci in the user's checkout.
        let files = git::bytes(
            &self.source,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--",
                ".",
            ],
        )
        .context("Для сборки Astro откройте каталог сайта в Git-репозитории")?;
        for name in std::str::from_utf8(&files)?.split_terminator('\0') {
            let path = Path::new(name);
            if [
                "node_modules",
                ".astro",
                "dist",
                "website-dist",
                "website-lighthouse",
            ]
            .iter()
            .any(|dir| path.starts_with(dir))
                || name.starts_with(".env")
            {
                continue;
            }
            let file = self.source.join(path);
            if !file.try_exists()? {
                continue; // Tracked but deleted locally.
            }
            ensure!(
                file.symlink_metadata()?.is_file()
                    && file.canonicalize()?.starts_with(&self.source),
                "Ожидается обычный файл внутри сайта: {}",
                file.display()
            );
            let target = cwd.join(path);
            fs::create_dir_all(target.parent().unwrap())?;
            fs::copy(&file, target)
                .with_context(|| format!("Не удалось скопировать {}", file.display()))?;
        }
        ensure!(
            cwd.join("package-lock.json").is_file() || cwd.join("npm-shrinkwrap.json").is_file(),
            "Для сборки Astro нужен package-lock.json или npm-shrinkwrap.json в каталоге сайта"
        );
        Ok(())
    }

    fn install_tools(cwd: &Path) -> Result<node::Runtime> {
        let node = node::resolve_for(cwd, Path::new("."), &[])?;
        process::run(
            node.isolated("npm", cwd)?.args([
                "ci",
                "--prefer-offline",
                "--no-audit",
                "--no-fund",
                "--ignore-scripts",
                "--include=dev",
                "--include=optional",
            ]),
            "установка зависимостей во\u{00a0}временном каталоге",
        )?;
        Ok(node)
    }

    fn stage(&self, prefix: &str) -> Result<(tempfile::TempDir, PathBuf)> {
        let stage = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(self.output.parent().unwrap())?;
        // Keep partial HTML and reports out of Git throughout long builds.
        fs::write(stage.path().join(".gitignore"), "*\n")?;
        let next = stage.path().join("next");
        fs::create_dir(&next)?;
        Ok((stage, next))
    }

    pub fn build(&self, lighthouse: &str) -> Result<()> {
        let tools = tempfile::tempdir()?;
        let cwd = tools.path();
        match self.builder {
            Builder::Html => Self::prepare_html(cwd)?,
            Builder::Astro => self.prepare_astro(cwd)?,
        }
        let node = Self::install_tools(cwd)?;

        let (stage, next) = self.stage(".website-dist-")?;
        let mut build = node.isolated("node", cwd)?;
        if let Some(url) = &self.public_url {
            eprintln!(
                "veruna-pack: PUBLIC_SITE_URL={} ({})",
                url.value, url.source
            );
            build.env("PUBLIC_SITE_URL", &url.value);
        }
        match self.builder {
            Builder::Html => {
                if let Some(path) = std::env::var_os("CHROME_PATH") {
                    build.env("CHROME_PATH", path);
                }
                process::run(
                    build.arg("build.mjs").arg(&self.source).arg(&next),
                    "оптимизация сайта",
                )?;
            }
            Builder::Astro => {
                let astro = cwd.join("node_modules/.bin/astro");
                ensure!(
                    astro.is_file(),
                    "npm ci не установил команду astro. Проверьте зависимости сайта в package.json"
                );
                process::run(
                    build
                        .env("ASTRO_TELEMETRY_DISABLED", "1")
                        .arg(astro)
                        .args(["build", "--outDir"])
                        .arg(&next),
                    "сборка статического сайта на Astro",
                )?;
            }
        }
        ensure!(
            next.symlink_metadata()?.is_dir()
                && next
                    .join("index.html")
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file()),
            "Сборка не создала index.html в корне сайта. Проверьте, что сайт статический"
        );
        drop(tools);
        eprintln!("veruna-pack: проверка robots.txt и\u{00a0}карты сайта");
        let pages = indexing::prepare(&next, self.public_url.as_ref().map(|u| u.value.as_str()))?;
        fs::File::create_new(next.join(".gitignore"))
            .context("Не удалось создать служебный .gitignore в корне готового сайта")?
            .write_all(MARKER.as_bytes())?;
        Self::replace(&self.output, stage, &next, MARKER)?;
        println!("Сайт собран: {}", self.output.display());
        if lighthouse != "off"
            && let Err(error) = self.audit(&pages, lighthouse)
        {
            eprintln!(
                "veruna-pack: предупреждение. Отчёты Lighthouse не\u{00a0}обновлены. {error:#}"
            );
        }
        Ok(())
    }

    fn audit(&self, pages: &[indexing::Page], mode: &str) -> Result<()> {
        let tools = tempfile::tempdir()?;
        let cwd = tools.path();
        for (name, bytes) in [
            (
                "package.json",
                include_str!("../build-support/lighthouse/package.json"),
            ),
            (
                "package-lock.json",
                include_str!("../build-support/lighthouse/package-lock.json"),
            ),
            (
                "audit.mjs",
                include_str!("../build-support/lighthouse/audit.mjs"),
            ),
            ("chrome.mjs", CHROME),
        ] {
            fs::write(cwd.join(name), bytes)?;
        }
        fs::write(cwd.join("pages.json"), serde_json::to_vec(pages)?)?;
        let node = Self::install_tools(cwd)?;
        let output = self.reports();
        let (stage, next) = self.stage(".website-lighthouse-")?;
        let mut audit = node.isolated("node", cwd)?;
        if let Some(path) = std::env::var_os("CHROME_PATH") {
            audit.env("CHROME_PATH", path);
        }
        process::run(
            audit
                .arg("audit.mjs")
                .arg(&self.output)
                .arg(&next)
                .arg(mode),
            "локальная проверка сайта в\u{00a0}Lighthouse",
        )?;
        fs::File::create_new(next.join(".gitignore"))?.write_all(REPORT_MARKER.as_bytes())?;
        Self::replace(&output, stage, &next, REPORT_MARKER)?;
        println!("Отчёты Lighthouse: {}", output.display());
        Ok(())
    }

    fn replace(
        output: &Path,
        stage: tempfile::TempDir,
        next: &Path,
        expected_marker: &str,
    ) -> Result<()> {
        let previous = stage.path().join("previous");
        let exists = match output.symlink_metadata() {
            Ok(meta) => {
                let marker = output.join(".gitignore");
                ensure!(
                    meta.is_dir()
                        && (fs::read_dir(output)?.next().is_none()
                            || (marker.symlink_metadata().is_ok_and(|m| m.is_file())
                                && fs::read_to_string(marker)
                                    .is_ok_and(|text| text == expected_marker))),
                    "В {} уже есть посторонние файлы или ссылка. Переместите их перед сборкой",
                    output.display()
                );
                fs::rename(output, &previous)?;
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = fs::rename(next, output) {
            if exists && let Err(restore) = fs::rename(&previous, output) {
                let _ = stage.keep();
                anyhow::bail!(
                    "Ошибка замены каталога: {error}. Ошибка восстановления: {restore}. Предыдущая версия сохранена в\u{00a0}{}",
                    previous.display()
                );
            }
            return Err(error)
                .with_context(|| format!("Не\u{00a0}удалось заменить {}", output.display()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_partial_reports_out_of_git_and_protects_unmanaged_reports() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        git::bytes(root, &["init", "-b", "main"])?;
        let source = root.join("website");
        fs::create_dir(&source)?;
        fs::write(source.join("index.html"), "page")?;
        let site = Site::discover(&source)?.unwrap();
        let (stage, next) = site.stage(".website-lighthouse-")?;
        fs::write(next.join("report.html"), "report")?;
        let files = git::bytes(root, &["ls-files", "--others", "--exclude-standard"])?;
        assert_eq!(std::str::from_utf8(&files)?.trim(), "website/index.html");
        let reports = site.reports();
        fs::create_dir(&reports)?;
        fs::write(reports.join("notes"), "keep")?;
        assert!(Site::replace(&reports, stage, &next, REPORT_MARKER).is_err());
        assert_eq!(fs::read_to_string(reports.join("notes"))?, "keep");
        Ok(())
    }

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
            Site::replace(&site.output, stage, &next, MARKER)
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
    fn a_frontend_with_dist_is_not_enough_to_select_astro() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::create_dir(root.join(".git"))?;
        fs::create_dir(root.join("dist"))?;
        fs::write(root.join("dist/index.html"), "previous build")?;
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"build":"vite build"}}"#,
        )?;
        assert!(Site::discover(root)?.is_none());
        fs::write(root.join("astro.config.ts"), "")?;
        assert!(matches!(
            Site::discover(root)?.unwrap().builder,
            Builder::Astro
        ));
        fs::write(root.join("release.toml"), "")?;
        assert!(Site::discover(root)?.is_none());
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
