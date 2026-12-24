use crate::{
    artifacts,
    config::{Project, stable_version},
    git,
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Plan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<crate::native::Delivery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publication_blocked: bool,
    pub source_commit: String,
    pub previous_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_build: Option<crate::native::LocalBuild>,
    pub tag: Option<String>,
    pub version: Option<Version>,
    pub release_dir: Option<PathBuf>,
    pub bump: Option<String>,
    pub platforms: Vec<String>,
    pub files: Vec<String>,
    pub changelog: String,
}

static HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z][a-z0-9-]*)(?:\(([^()\r\n]+)\))?(!)?:\s+(.+)$").unwrap());
static FOOTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z -]*(?:: | #)").unwrap());

#[derive(Debug)]
struct Change {
    impact: u8,
    group: usize,
    text: String,
}

fn change(message: &str) -> Option<Change> {
    let mut lines = message.lines();
    let header = lines.next()?;
    let captures = HEADER.captures(header)?;
    let kind = captures.get(1)?.as_str();
    let scope = captures.get(2).map(|s| s.as_str());
    let mut explanation = Vec::new();
    let mut in_breaking = false;
    let mut breaking = captures.get(3).is_some();
    for line in lines {
        if let Some(text) = line
            .strip_prefix("BREAKING CHANGE:")
            .or_else(|| line.strip_prefix("BREAKING-CHANGE:"))
        {
            breaking = true;
            in_breaking = true;
            explanation.push(text.trim().to_owned());
        } else if in_breaking {
            if FOOTER.is_match(line) {
                in_breaking = false;
            } else {
                explanation.push(line.to_owned());
            }
        }
    }
    let (impact, group) = if breaking {
        (3, 0)
    } else {
        match kind {
            "feat" => (2, 1),
            "fix" => (1, 2),
            "perf" => (1, 3),
            "deps" => (1, 4),
            "revert" => (1, 5),
            _ => return None,
        }
    };
    let title = captures.get(4)?.as_str();
    let mut text = if let Some(scope) = scope {
        format!("**{scope}:** {title}")
    } else {
        title.to_owned()
    };
    let explanation = explanation.join("\n");
    if !explanation.trim().is_empty() {
        text.push_str("\n\n");
        text.push_str(explanation.trim());
    }
    Some(Change {
        impact,
        group,
        text,
    })
}

const GROUPS: [&str; 6] = [
    "Что изменится при обновлении",
    "Новое",
    "Исправления",
    "Производительность",
    "Обновления зависимостей",
    "Откаты",
];

fn next_version(root: &Path, base: &Version, impact: u8) -> Result<(Version, String)> {
    let mut version = base.clone();
    loop {
        let bump = if impact == 3 && base.major >= 1 {
            version.major = version.major.checked_add(1).context("SemVer overflow")?;
            version.minor = 0;
            version.patch = 0;
            "major"
        } else if impact >= 2 {
            version.minor = version.minor.checked_add(1).context("SemVer overflow")?;
            version.patch = 0;
            "minor"
        } else {
            version.patch = version.patch.checked_add(1).context("SemVer overflow")?;
            "patch"
        };
        if git::tag_object(root, &format!("v{version}"))?.is_none() {
            return Ok((version, bump.into()));
        }
    }
}

// Catch obvious mistakes before printing a preview. The owner still reviews the public text.
pub(crate) fn check_notes(notes: &str) -> Result<()> {
    let text = notes.to_ascii_lowercase();
    ensure!(
        ![
            "-----begin ",
            "bearer ",
            "releases_token=",
            "fyva_signing_key=",
            "fyva_key_passphrase=",
            "file://",
            "://localhost",
            "://127.",
            ".internal/",
            ".local/"
        ]
        .iter()
        .any(|marker| text.contains(marker)),
        "Проверьте источник CHANGELOG.md. Обнаружен признак секрета или внутренней ссылки"
    );
    Ok(())
}

fn changes(project: &Project, range: &str) -> Result<(u8, BTreeMap<usize, Vec<String>>)> {
    let log = git::bytes(
        &project.root,
        &["log", "--reverse", "--format=%H%x00%B%x00", range],
    )?;
    let log = String::from_utf8(log)?;
    let mut parts = log.split('\0');
    let mut groups: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut impact = 0;
    let mut seen = BTreeSet::new();
    while let (Some(commit), Some(message)) = (parts.next(), parts.next()) {
        let commit = commit.trim();
        if commit.is_empty() {
            continue;
        }
        ensure!(
            [40, 64].contains(&commit.len()) && commit.bytes().all(|c| c.is_ascii_hexdigit()),
            "Неверный SHA в Git log (сообщения с NUL не поддерживаются)"
        );
        if !seen.insert(commit) {
            continue;
        }
        let Some(change) = change(message) else {
            continue;
        };
        let paths = git::bytes(
            &project.root,
            &[
                "diff-tree",
                "--root",
                "--no-commit-id",
                "--name-only",
                "-r",
                "-m",
                "-z",
                commit,
            ],
        )?;
        let paths: Vec<_> = paths.split(|b| *b == 0).filter(|p| !p.is_empty()).collect();
        if !paths.is_empty()
            && paths
                .iter()
                .all(|p| std::str::from_utf8(p).is_ok_and(|s| project.excluded(Path::new(s))))
        {
            continue;
        }
        impact = impact.max(change.impact);
        groups.entry(change.group).or_default().push(change.text);
    }
    Ok((impact, groups))
}

pub fn calculate(project: &Project) -> Result<Plan> {
    let local = project.platform.is_some()
        && project.config.native.as_ref().and_then(|n| n.delivery)
            == Some(crate::native::Delivery::Production);
    calculate_inner(project, local)
}

// Local builds share a plan but have separate directories, even when both
// platforms are selected. This plan can never reserve a distribution tag.
pub fn local_pair(project: &Project) -> Result<Plan> {
    ensure!(
        project.platform.is_none()
            && project.config.native.as_ref().and_then(|n| n.delivery)
                == Some(crate::native::Delivery::Production),
        "Нужны обе платформы профиля native-desktop с delivery = production"
    );
    calculate_inner(project, true)
}

fn calculate_inner(project: &Project, publication_blocked: bool) -> Result<Plan> {
    git::complete(&project.root)?;
    let sha = git::head(&project.root)?;
    if project.origin.is_some() {
        crate::staging::check_sources(project, &sha)?;
    }
    let tags = git::read(&project.root, &["tag", "--color=never", "--merged", &sha])?;
    let mut stable = Vec::new();
    for tag in tags.lines() {
        if let Some(value) = tag.strip_prefix('v')
            && let Ok(version) = stable_version(value)
        {
            stable.push((
                version,
                tag.to_owned(),
                git::tag_commit(&project.root, tag)?
                    .with_context(|| format!("Тег {tag} исчез во время расчёта версии"))?,
            ));
        }
    }
    stable.sort_by(|a, b| b.0.cmp(&a.0));
    let at_head = stable.iter().find(|(_, _, commit)| commit == &sha);
    let previous = stable
        .iter()
        .find(|(_, tag, _)| at_head.is_none_or(|(_, current, _)| tag != current));
    if let (Some(current), Some(previous)) = (at_head, previous) {
        ensure!(
            current.0 > previous.0,
            "Версия тега на HEAD не выше предыдущего достижимого релиза"
        );
    }
    let delivery = project.config.native.as_ref().and_then(|n| n.delivery);
    let production = delivery == Some(crate::native::Delivery::Production);
    let mut base = previous.map(|(v, _, _)| v).unwrap_or(&project.base_version);
    let tag_range = previous
        .map(|(_, _, commit)| format!("{commit}..{sha}"))
        .unwrap_or_else(|| sha.clone());
    // Both local targets and the publisher must choose the same number. A
    // tagged distribution must also remain verifiable from a clean Git clone.
    let (previous_build, existing_version) =
        if production && (at_head.is_none() || publication_blocked) {
            crate::native::local_history(project, &sha, &tag_range, base)?
        } else {
            (None, None)
        };
    let (impact, mut groups) = if let Some(build) = &previous_build {
        base = &build.version;
        changes(project, &format!("{}..{sha}", build.source_commit))?
    } else {
        changes(project, &tag_range)?
    };
    let (version, bump) = if let Some((version, _, _)) = at_head {
        (Some(version.clone()), None)
    } else if impact == 0 {
        (None, None)
    } else {
        let (version, bump) = next_version(&project.root, base, impact)?;
        (Some(version), Some(bump))
    };
    if let Some(existing) = existing_version {
        ensure!(
            version.as_ref() == Some(&existing),
            "Версия локальной сборки {existing} для {sha} не соответствует истории изменений"
        );
    }
    if project.config.native.is_some()
        && let Some(v) = &version
    {
        ensure!(
            [v.major, v.minor, v.patch]
                .into_iter()
                .all(|n| n <= u16::MAX as u64),
            "Версия native-desktop {v}: каждое число X.Y.Z должно быть от 0 до 65535"
        );
    }
    let mut changelog = String::new();
    if let Some(version) = &version {
        // Full release notes always span Git tags, including after the new
        // tag has been created and local build directories have been archived.
        if !publication_blocked && previous_build.is_some() {
            groups = changes(project, &tag_range)?.1;
        }
        changelog = format!("# Версия {version}\n");
        for (index, entries) in groups {
            changelog.push_str(&format!("\n## {}\n\n", GROUPS[index]));
            for entry in entries {
                changelog.push_str("- ");
                changelog.push_str(&entry.replace('\n', "\n  "));
                changelog.push('\n');
            }
        }
    }
    if production {
        check_notes(&changelog)?;
    }
    let mut plan = Plan {
        config_sha256: project
            .config
            .native
            .as_ref()
            .map(|_| project.fingerprint.clone()),
        delivery,
        origin: project.origin.clone(),
        test_only: project.config.native.is_some() && !production,
        source_commit: sha,
        previous_tag: previous.map(|(_, t, _)| t.clone()),
        previous_build: if publication_blocked {
            previous_build
        } else {
            None
        },
        tag: None,
        publication_blocked,
        version,
        release_dir: None,
        bump,
        platforms: Vec::new(),
        files: Vec::new(),
        changelog,
    };
    plan.set_targets(project);
    Ok(plan)
}

impl Plan {
    pub fn for_target(&self, selected: &Project) -> Self {
        let mut plan = self.clone();
        plan.set_targets(selected);
        plan
    }

    pub fn local_windows(&self) -> bool {
        self.publication_blocked && self.platforms == ["windows-x86_64"]
    }

    pub fn is_local_pair(&self) -> bool {
        self.publication_blocked && self.platforms.len() == 2
    }

    pub fn warning(&self) -> &'static str {
        if self.is_local_pair() {
            "Локальные сборки macOS и Windows без тега. Отправка только через мастер publish."
        } else if self.local_windows() {
            "Production для Windows. Отдельная сборка без тега. Отправка только через мастер publish."
        } else if self.publication_blocked {
            "Production для macOS. Отдельная сборка без тега. Отправка только через мастер publish."
        } else if self.delivery == Some(crate::native::Delivery::Production) {
            "Production. Отправка требует явного подтверждения версии и SHA-256."
        } else if self.delivery.is_some() {
            "Только для изолированного стенда"
        } else {
            "Тестовый комплект native-desktop. Не устанавливать и не публиковать."
        }
    }

    fn set_targets(&mut self, project: &Project) {
        self.platforms = project
            .targets()
            .iter()
            .map(|t| format!("{}-{}", t.os, t.arch))
            .collect();
        if let Some(version) = &self.version {
            self.tag = (!self.publication_blocked).then(|| format!("v{version}"));
            self.release_dir = (!self.is_local_pair())
                .then(|| project.release_path(&version.to_string(), project.platform.as_ref()));
            self.files = artifacts::release_files(&artifacts::specs(project, self));
        }
    }

    pub fn display(&self) -> String {
        let mut output = format!(
            "Исходный коммит: {}\nПредыдущий тег: {}\n",
            self.source_commit,
            self.previous_tag.as_deref().unwrap_or("нет")
        );
        if let Some(build) = &self.previous_build {
            output.push_str(&format!(
                "Предыдущая локальная сборка: {} ({})\n",
                build.version, build.source_commit
            ));
        }
        if self.test_only || self.delivery.is_some() {
            output.push_str(self.warning());
            output.push('\n');
            if let Some(origin) = &self.origin {
                output.push_str(&format!("Адрес Releases: {origin}\n"));
            }
        }
        if let Some(version) = &self.version {
            output.push_str(&format!(
                "Версия: {version}\nБудущий тег: {}\nПлатформы: {}\nФайлы:\n",
                self.tag.as_deref().unwrap_or("не создаётся"),
                self.platforms.join(", ")
            ));
            let directory = self.release_dir.as_deref().unwrap_or(Path::new(""));
            for file in &self.files {
                output.push_str(&format!("  {}\n", directory.join(file).display()));
            }
            output.push('\n');
            output.push_str(&self.changelog);
        } else {
            output.push_str("Нового выпуска нет\n");
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conventional_and_breaking() {
        assert!(change("Merge branch 'topic'").is_none());
        assert!(change("chore(ci): cache").is_none());
        for kind in ["fix", "perf", "deps", "revert"] {
            assert_eq!(
                change(&format!("{kind}(client): details")).unwrap().impact,
                1
            );
        }
        assert_eq!(
            change("feat(search): поиск по ИНН").unwrap().text,
            "**search:** поиск по ИНН"
        );
        for marker in ["BREAKING CHANGE:", "BREAKING-CHANGE:"] {
            let c = change(&format!("refactor(api): новый формат\n\n{marker} перенесите поле\nи перезапустите\n\nReviewed-by: somebody")).unwrap();
            assert_eq!(c.impact, 3);
            assert!(c.text.contains("перенесите поле\nи перезапустите"));
            assert!(!c.text.contains("Reviewed-by"));
        }
        assert_eq!(change("chore!: incompatible").unwrap().group, 0);
    }

    #[test]
    fn acceptance_plan_and_tagged_head_have_identical_changes() {
        let f = crate::test_support::Fixture::seeded(false);
        let p = f.project();
        let before = f.git(&["status", "--porcelain", "--untracked-files=all"]);
        std::fs::remove_file(f.temp.path().join("test-key.pem")).unwrap();
        let plan = calculate(&p).unwrap();
        assert_eq!(plan.version.unwrap().to_string(), "0.3.0");
        assert_eq!(plan.previous_tag.as_deref(), Some("v0.2.4"));
        assert_eq!(plan.changelog.matches("\n- ").count(), 2);
        assert!(!plan.changelog.contains("кеш"));
        assert!(!f.root.join("releases").exists());
        assert_eq!(
            before,
            f.git(&["status", "--porcelain", "--untracked-files=all"])
        );
        f.base("v0.3.0");
        let tagged = calculate(&p).unwrap();
        assert_eq!(tagged.changelog, plan.changelog);
        assert_eq!(tagged.previous_tag.as_deref(), Some("v0.2.4"));
        assert_eq!(tagged.version.unwrap().to_string(), "0.3.0");
    }

    #[test]
    fn initial_and_breaking_rules() {
        for (seed, message, expected) in [
            ("0.2.4", "feat: new", Some("0.3.0")),
            ("0.2.4", "fix: repair", Some("0.2.5")),
            ("0.2.4", "feat!: incompatible", Some("0.3.0")),
            (
                "1.2.4",
                "refactor: internals\n\nBREAKING CHANGE: migrate",
                Some("2.0.0"),
            ),
            ("0.2.4", "docs: manual", None),
        ] {
            let f = crate::test_support::Fixture::new(seed, false);
            f.commit(message);
            assert_eq!(
                calculate(&f.project())
                    .unwrap()
                    .version
                    .map(|v| v.to_string())
                    .as_deref(),
                expected
            );
        }
    }

    #[test]
    fn technical_and_independent_product_commits_do_not_release() {
        let f = crate::test_support::Fixture::new("0.2.4", false);
        f.base("v0.2.4");
        f.commit("docs: guide");
        std::fs::create_dir(f.root.join("vpn-manager")).unwrap();
        std::fs::write(f.root.join("vpn-manager/product.txt"), "another product").unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-m", "feat!: independent VPN change"]);
        assert!(calculate(&f.project()).unwrap().version.is_none());
        std::fs::write(
            f.root.join("vpn-manager/product.txt"),
            "dirty independent product",
        )
        .unwrap();
        git::clean(&f.project()).unwrap();
        f.commit("deps(sqlite): update");
        assert_eq!(
            calculate(&f.project())
                .unwrap()
                .version
                .unwrap()
                .to_string(),
            "0.2.5"
        );
    }

    #[test]
    fn semver_order_and_unreachable_tags() {
        let f = crate::test_support::Fixture::new("0.1.0", false);
        f.base("v0.9.9");
        f.commit("chore: base");
        f.base("v0.10.0");
        f.commit("fix: repair");
        let plan = calculate(&f.project()).unwrap();
        assert_eq!(plan.tag.as_deref(), Some("v0.10.1"));
        f.git(&["checkout", "--orphan", "unrelated"]);
        f.commit("feat: unrelated");
        f.base("v9.0.0");
        f.git(&["checkout", "main"]);
        assert_eq!(calculate(&f.project()).unwrap(), plan);
    }

    #[test]
    fn occupied_versions_are_skipped_with_the_same_semver_bump() -> Result<()> {
        for (base, change, reserved, expected, bump) in [
            (
                "1.2.3",
                "fix: patch",
                ["v1.2.4", "v1.2.5", "v1.2.7"],
                "v1.2.6",
                "patch",
            ),
            (
                "0.17.8",
                "fix!: before 1.0",
                ["v0.18.0", "v0.19.0", "v0.21.0"],
                "v0.20.0",
                "minor",
            ),
            (
                "1.2.3",
                "feat!: breaking",
                ["v2.0.0", "v3.0.0", "v5.0.0"],
                "v4.0.0",
                "major",
            ),
        ] {
            let f = crate::test_support::Fixture::new(base, false);
            f.git(&["checkout", "--orphan", "other"]);
            f.commit("feat: unrelated");
            for tag in reserved {
                f.base(tag);
            }
            f.git(&["checkout", "main"]);
            f.commit(change);
            let plan = calculate(&f.project())?;
            assert!(plan.previous_tag.is_none());
            assert_eq!(plan.tag.as_deref(), Some(expected));
            assert_eq!(plan.bump.as_deref(), Some(bump));
            assert!(!plan.changelog.contains("unrelated"));
        }
        Ok(())
    }

    #[test]
    fn shallow_history_is_actionable_error() {
        let f = crate::test_support::Fixture::seeded(false);
        let clone = f.temp.path().join("shallow");
        let result = std::process::Command::new("git")
            .args(["clone", "--depth", "1"])
            .arg(format!("file://{}", f.root.display()))
            .arg(&clone)
            .output()
            .unwrap();
        assert!(result.status.success());
        let project = Project::load(&clone.join("release.toml"), Default::default()).unwrap();
        assert!(
            format!("{:#}", calculate(&project).unwrap_err())
                .contains("git fetch --unshallow --tags origin")
        );
    }

    #[test]
    fn promisor_history_fails_without_attempting_lazy_fetch() {
        let f = crate::test_support::Fixture::seeded(false);
        f.git(&["config", "remote.origin.promisor", "true"]);
        f.git(&[
            "config",
            "remote.origin.url",
            "https://invalid.example.invalid/repo",
        ]);
        assert!(format!("{:#}", calculate(&f.project()).unwrap_err()).contains("promisor/partial"));
    }

    #[test]
    fn multiple_tags_on_head_use_highest_and_an_empty_range_from_previous() {
        let f = crate::test_support::Fixture::new("0.1.0", false);
        f.base("v0.1.0");
        f.commit("feat: same source");
        f.base("v0.2.4");
        f.base("v0.3.0");
        let plan = calculate(&f.project()).unwrap();
        assert_eq!(plan.version.unwrap().to_string(), "0.3.0");
        assert_eq!(plan.previous_tag.as_deref(), Some("v0.2.4"));
        assert_eq!(plan.changelog, "# Версия 0.3.0\n");
    }
}
