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
mod selection;
mod signing;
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
    /// Read Git and project files, without building, writing files or opening keys.
    Plan {
        #[arg(long)]
        json: bool,
    },
    /// Build, verify and atomically save the release, then finish its Git tag.
    Build {
        /// Каталог stage.json и payload из доверенной Windows-сборки native-desktop.
        #[arg(long, value_name = "DIR")]
        windows_stage: Option<PathBuf>,
    },
    /// Verify an existing release using the application's pinned public key.
    Verify { directory: PathBuf },
}

fn run() -> Result<()> {
    let args = Cli::parse();
    let selection =
        selection::Selection::for_cli(matches!(args.command, Action::Plan { json: true }));
    let mut project = match (args.config, &args.command) {
        (Some(path), _) => config::Project::load(&path, selection)?,
        (None, Action::Verify { directory }) => config::Project::discover_profile(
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
        Action::Build { windows_stage } => transaction::build(
            &mut project,
            args.platform.is_none(),
            windows_stage.as_deref(),
        )?,
        Action::Verify { directory } => {
            let mut plan = plan::calculate(&project)?;
            if args.platform.is_none()
                && let Some(version) = &plan.version
            {
                project.select_release_directory(&directory, &version.to_string())?;
                plan.set_targets(&project);
            }
            artifacts::verify(&project, &plan, &directory)?;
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
