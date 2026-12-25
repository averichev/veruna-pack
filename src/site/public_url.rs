use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, path::Path};
use url::Url;

pub(super) struct PublicUrl {
    pub value: String,
    pub source: &'static str,
}

impl PublicUrl {
    pub fn resolve(dir: &Path, explicit: Option<String>) -> Result<Option<Self>> {
        if let Some(value) = explicit.filter(|s| !s.is_empty()) {
            return Self::parse(&value, "окружение").map(Some);
        }

        for name in [
            ".env.production.local",
            ".env.production",
            ".env.local",
            ".env",
        ] {
            if let Some(contents) = read_file(dir, name)?
                && let Some(value) = dotenv_value(&contents)
            {
                return Self::parse(value, name).map(Some);
            }
        }

        // A plain HTML site may have an unrelated or invalid package.json.
        if let Some(contents) = read_file(dir, "package.json")?
            && let Ok(package) = serde_json::from_str::<Value>(&contents)
        {
            for (name, source) in [
                ("release", "package.json#scripts.release"),
                ("build", "package.json#scripts.build"),
            ] {
                if let Some(script) = package["scripts"][name].as_str()
                    && let Some(value) = script_value(script)
                {
                    return Self::parse(&value, source).map(Some);
                }
            }
        }
        Ok(None)
    }

    fn parse(value: &str, source: &'static str) -> Result<Self> {
        // Only a public origin may appear in the plan or build log. Never echo
        // rejected values, which may contain credentials or other .env data.
        let invalid = || {
            format!(
                "{source}: укажите в PUBLIC_SITE_URL корневой адрес сайта с http:// или https:// без учётных данных, пути, параметров и фрагмента"
            )
        };
        let url = Url::parse(value).ok().with_context(invalid)?;
        let (_, authority) = value
            .strip_suffix('/')
            .unwrap_or(value)
            .split_once("://")
            .with_context(invalid)?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && !authority.is_empty()
                && !authority.contains(['/', '@', '?', '#', '$', '`', '\\', '%'])
                && !value.chars().any(|c| c.is_whitespace() || c.is_control()),
            "{}",
            invalid()
        );
        Ok(Self {
            value: url.origin().ascii_serialization(),
            source,
        })
    }
}

fn read_file(dir: &Path, name: &str) -> Result<Option<String>> {
    let path = dir.join(name);
    if !path.try_exists()? || !path.symlink_metadata()?.is_file() {
        return Ok(None);
    }
    fs::read_to_string(&path)
        .map(Some)
        .with_context(|| format!("Не удалось прочитать {}", path.display()))
}

fn dotenv_value(contents: &str) -> Option<&str> {
    contents.lines().rev().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        let key = key.trim();
        if key.strip_prefix("export ").unwrap_or(key).trim() != "PUBLIC_SITE_URL" {
            return None;
        }
        let value = value.split_once(" #").map_or(value, |(v, _)| v).trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        Some(value).filter(|s| !s.is_empty())
    })
}

// Inspect assignment words only. Never run npm scripts or expand shell code.
fn script_value(script: &str) -> Option<String> {
    let words = shell_words::split(script).ok()?;
    for command in words.split(|w| matches!(w.as_str(), "&&" | "||" | ";")) {
        for word in command {
            if matches!(word.as_str(), "env" | "cross-env" | "export") {
                continue;
            }
            let Some((key, raw)) = word.split_once('=') else {
                break;
            };
            if key != "PUBLIC_SITE_URL" {
                continue;
            }
            let raw = raw.trim_end_matches(';');
            let value = raw
                .strip_prefix("${PUBLIC_SITE_URL:-")
                .and_then(|s| s.strip_suffix('}'))
                .unwrap_or(raw);
            if !value.is_empty() && !value.contains(['$', '`']) {
                return Some(value.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_literal_and_default_assignments_without_interpreting_commands() {
        for script in [
            "PUBLIC_SITE_URL='https://photos.example.org' astro build",
            r#"npm run check && PUBLIC_SITE_URL="${PUBLIC_SITE_URL:-https://photos.example.org}" npm test"#,
            "cross-env NODE_ENV=production PUBLIC_SITE_URL=https://photos.example.org astro build",
        ] {
            assert_eq!(
                script_value(script).as_deref(),
                Some("https://photos.example.org")
            );
        }
        for script in [
            "echo PUBLIC_SITE_URL=https://photos.example.org",
            "OTHER_PUBLIC_SITE_URL=https://photos.example.org astro build",
            "PUBLIC_SITE_URL=$(cat .env) astro build",
            "PUBLIC_SITE_URL=https://$HOST astro build",
        ] {
            assert!(script_value(script).is_none());
        }
    }

    #[test]
    fn rejects_credentials_and_non_root_addresses() {
        for value in [
            "https://user:pass@example.org",
            "https://example.org/path/..",
            "https://example.org?token=secret",
            "https://example.org/#start",
            "file:///index.html",
            "https:example.org",
        ] {
            assert!(PublicUrl::parse(value, ".env").is_err());
        }
    }
}
