use crate::config::Target;
use anyhow::{Context, Result, bail};
use dialoguer::{Select, console::style, theme::ColorfulTheme};
use std::{
    ffi::{OsStr, OsString},
    io::{self, IsTerminal},
};

pub enum Choice<'a> {
    Application(&'static str),
    Binary(&'a str),
}

type Prompt = fn(&str, &[String], usize) -> Result<usize>;

#[derive(Clone, Debug, Default)]
pub struct Selection {
    prompt: Option<Prompt>,
    application: Option<OsString>,
    binary: Option<OsString>,
}

impl Selection {
    pub fn interactive() -> bool {
        let ci = std::env::var("CI")
            .is_ok_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"));
        !ci && io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()
    }

    pub fn for_cli(json: bool) -> Self {
        if !json && Self::interactive() {
            Self::with_prompt(prompt)
        } else {
            Self::default()
        }
    }

    pub fn with_prompt(prompt: Prompt) -> Self {
        Self {
            prompt: Some(prompt),
            ..Self::default()
        }
    }

    pub fn replay(&self) -> Self {
        Self {
            prompt: None,
            ..self.clone()
        }
    }

    pub fn profile(&self, labels: &[String]) -> Result<usize> {
        let Some(select) = self.prompt else {
            bail!(
                "Найдено несколько профилей выпуска. Укажите --config <путь> или перейдите в каталог приложения.\n  {}",
                labels.join("\n  ")
            );
        };
        select("Выберите приложение", labels, 0)
    }

    pub fn platform<'a>(&self, targets: &'a [Target]) -> Result<Option<&'a Target>> {
        let Some(select) = self.prompt.filter(|_| targets.len() > 1) else {
            return Ok(None);
        };
        let mut labels = vec!["Все платформы".to_owned()];
        for target in targets {
            let os = match target.os.as_str() {
                "linux" => "Linux",
                "windows" => "Windows",
                "macos" => "macOS",
                os => os,
            };
            labels.push(format!("{os} ({})", target.arch));
        }
        let index = select("Для какой платформы собрать приложение?", &labels, 0)?;
        Ok(index.checked_sub(1).map(|i| &targets[i]))
    }

    pub fn choose<T: AsRef<OsStr>>(
        &mut self,
        choice: Choice<'_>,
        mut options: Vec<T>,
    ) -> Result<T> {
        let answer = match choice {
            Choice::Application(_) => &mut self.application,
            Choice::Binary(_) => &mut self.binary,
        };
        if let Some(previous) = answer.as_deref() {
            return options
                .into_iter()
                .find(|item| item.as_ref() == previous)
                .with_context(|| {
                    format!(
                        "Выбранная цель {} больше недоступна",
                        previous.to_string_lossy().escape_debug()
                    )
                });
        }
        match options.len() {
            0 => match choice {
                Choice::Application(_) => bail!(
                    "Не найдено Rust/Tauri-приложение. Для нестандартной структуры укажите app в release.toml"
                ),
                Choice::Binary(package) => bail!(
                    "В пакете {package} не найдено исполняемых файлов Cargo. Проверьте цели [[bin]] в Cargo.toml"
                ),
            },
            1 => return Ok(options.pop().unwrap()),
            _ => {}
        }
        let labels: Vec<_> = options
            .iter()
            .map(|item| item.as_ref().to_string_lossy().escape_debug().to_string())
            .collect();
        let (title, hint, default) = match choice {
            Choice::Application(kind) => (
                format!("Найдено несколько {kind}-приложений"),
                "Укажите app в release.toml",
                0,
            ),
            Choice::Binary(package) => (
                format!(
                    "Выберите исполняемый файл пакета {}",
                    package.escape_debug()
                ),
                "Задайте package.default-run в Cargo.toml или rust.binary в release.toml",
                options
                    .iter()
                    .position(|item| item.as_ref() == OsStr::new(package))
                    .unwrap_or(0),
            ),
        };
        let Some(select) = self.prompt else {
            bail!("{title}: {}. {hint}", labels.join(", "));
        };
        let index = select(&title, &labels, default)?;
        let selected = options.swap_remove(index);
        *answer = Some(selected.as_ref().to_owned());
        Ok(selected)
    }
}

pub fn prompt(title: &str, labels: &[String], default: usize) -> Result<usize> {
    eprintln!("↑/↓ или Tab/Shift+Tab — перемещение, Enter — выбор, Esc — отмена");
    let theme = ColorfulTheme {
        active_item_prefix: style("●".to_owned()).for_stderr().green(),
        inactive_item_prefix: style("○".to_owned()).for_stderr(),
        ..ColorfulTheme::default()
    };
    Select::with_theme(&theme)
        .with_prompt(title)
        .items(labels)
        .default(default)
        .interact_opt()
        .context("Не удалось прочитать выбор в терминале")?
        .context("Выбор отменён")
}
