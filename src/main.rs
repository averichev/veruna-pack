mod artifacts;
mod build;
mod config;
mod discovery;
mod git;
mod inspect;
mod native;
mod node;
mod plan;
mod process;
mod publish;
mod selection;
mod signing;
mod site;
mod staging;
#[cfg(test)]
mod test_support;
mod transaction;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Путь к профилю выпуска. По умолчанию профиль выбирается по каталогу приложения.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Выбрать платформу из настроек приложения. all включает все настроенные платформы.
    #[arg(long, global = true, value_parser = ["linux", "windows", "macos", "all"])]
    platform: Option<String>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Показать план сборки приложения или сайта без записи файлов.
    Plan {
        #[arg(long)]
        json: bool,
    },
    /// Собрать сайт на Astro, HTML-сайт из site/ или website/ либо выпуск приложения.
    /// Локальные сборки macOS и Windows используют последний коммит без незакоммиченных изменений.
    Build {
        // Keep 0.8.1 and 0.8.2 scripts working. Local builds now always use HEAD.
        #[arg(long, hide = true)]
        from_head: bool,
        /// Каталог stage.json и payload из доверенной Windows-сборки native-desktop.
        /// Без этого параметра и настроек распространения production собирает Windows на Mac.
        #[arg(long, value_name = "DIR")]
        windows_stage: Option<PathBuf>,
        #[arg(long, value_parser = ["mobile", "desktop", "both", "off"],
              help = "Проверка сайта в\u{00a0}Lighthouse. По\u{00a0}умолчанию используется мобильный режим")]
        lighthouse: Option<String>,
    },
    /// Verify an existing release using the application's pinned public key.
    Verify { directory: PathBuf },
    /// Мастер публикации в Релизы. С каталогом по умолчанию только локальная проверка.
    Publish {
        /// Без каталога найти сборки в releases/ выбранного приложения.
        #[arg(group = "source")]
        directory: Option<PathBuf>,
        /// Проверить обе локальные сборки macOS и Windows для одного выпуска через мастер.
        #[arg(long, group = "source", conflicts_with_all = ["production", "staging", "manifest_url"])]
        together: bool,
        /// Открыть мастер для конкретного комплекта. Требуется терминал.
        #[arg(long, group = "publish_mode", conflicts_with = "json")]
        wizard: bool,
        /// Адрес https://сервер/приложение/manifest.json для standalone или Tauri.
        #[arg(long, value_name = "URL")]
        manifest_url: Option<String>,
        /// Проверить комплект или показать список локальных сборок без сети.
        #[arg(long, group = "publish_mode")]
        dry_run: bool,
        /// Отправить один выпуск на изолированный стенд и проверить чтение.
        #[arg(long, group = "publish_mode", requires = "directory")]
        staging: bool,
        /// Опубликовать только одобренные версию и SHA-256 файла SHA256SUMS.
        #[arg(long, group="publish_mode", requires_all=["directory","confirm_version","confirm_sha256"])]
        production: bool,
        #[arg(long, requires = "production")]
        confirm_version: Option<String>,
        #[arg(long, requires = "production")]
        confirm_sha256: Option<String>,
        /// Проверить публичную историю и подготовить снимок перед отправкой.
        #[arg(long, group = "publish_mode")]
        check_remote: bool,
        /// Повторить только публичные GET без токена и POST.
        #[arg(long, group = "publish_mode", requires = "source")]
        check_only: bool,
        #[arg(long)]
        json: bool,
    },
}

fn run() -> Result<()> {
    let args = Cli::parse();
    if args.config.is_none()
        && matches!(args.command, Action::Plan { .. } | Action::Build { .. })
        && let Some(site) = site::Site::discover(&std::env::current_dir()?)?
    {
        anyhow::ensure!(args.platform.is_none(), "Сайт собирается без --platform");
        return match args.command {
            Action::Plan { json } => site.plan(json),
            Action::Build {
                windows_stage: None,
                from_head: false,
                lighthouse,
            } => site.build(lighthouse.as_deref().unwrap_or("mobile")),
            _ => {
                anyhow::bail!("Сайт собирается из текущих файлов без --windows-stage и --from-head")
            }
        };
    }
    if let Action::Build {
        lighthouse: Some(_),
        ..
    } = &args.command
    {
        anyhow::bail!("Параметр --lighthouse доступен только при\u{00a0}сборке сайта");
    }
    let selection = selection::Selection::for_cli(match &args.command {
        Action::Publish {
            wizard,
            directory,
            json,
            ..
        } => *json || (!wizard && directory.is_some()),
        Action::Plan { json } => *json,
        _ => false,
    });
    let mut project = match (args.config, &args.command) {
        (Some(path), _) => config::Project::load(&path, selection)?,
        (
            None,
            Action::Verify { directory }
            | Action::Publish {
                directory: Some(directory),
                ..
            },
        ) => config::Project::discover_profile(
            &std::env::current_dir()?,
            selection,
            Some(directory),
        )?,
        (None, _) => config::Project::discover(&std::env::current_dir()?, selection)?,
    };
    if let Some(os) = &args.platform {
        project.select_platform(os)?;
    }
    match args.command {
        Action::Plan { json } => {
            let plan = plan::calculate(&project)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                print!("{}", plan.display());
            }
        }
        Action::Build {
            windows_stage,
            from_head,
            ..
        } => transaction::build(
            &mut project,
            args.platform.is_none(),
            windows_stage.as_deref(),
            from_head,
        )?,
        Action::Publish {
            directory,
            together,
            wizard,
            manifest_url,
            dry_run,
            staging,
            production,
            confirm_version,
            confirm_sha256,
            check_remote,
            check_only,
            json,
        } => {
            let mode = if production {
                publish::Mode::Production {
                    version: confirm_version.unwrap(),
                    digest: confirm_sha256.unwrap(),
                }
            } else if staging {
                publish::Mode::Staging
            } else if check_remote {
                publish::Mode::Remote
            } else if check_only {
                publish::Mode::CheckOnly
            } else if wizard || (directory.is_none() && !dry_run && !json) {
                publish::Mode::Wizard
            } else {
                publish::Mode::Preview
            };
            if together {
                return publish::together(&project, mode, json);
            }
            publish::run(
                &project,
                directory.as_deref(),
                mode,
                json,
                manifest_url.as_deref(),
            )?;
        }
        Action::Verify { directory } => {
            if args.platform.is_none() {
                project.select_release_directory(&directory)?;
            }
            let plan = plan::calculate(&project)?;
            artifacts::verify(&project, &plan, &directory)?;
            if plan.delivery.is_some() {
                eprintln!("{}", plan.warning());
            }
            println!("Проверен выпуск: {}", directory.display());
        }
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("veruna-pack: {error:#}");
        std::process::exit(1);
    }
}
