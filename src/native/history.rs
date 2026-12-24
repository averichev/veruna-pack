use crate::{
    artifacts,
    config::{Project, ReleaseLayout, stable_version},
    git,
};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LocalBuild {
    pub version: Version,
    pub source_commit: String,
}

// Separate builds have no tag. Only use a signed ancestor for this application
// and target. A build at HEAD is a repeat, never a new version.
pub fn local_history(
    project: &Project,
    head: &str,
    range: &str,
    base: &Version,
) -> Result<(Option<LocalBuild>, Option<Version>)> {
    let target = project.platform.as_ref().unwrap();
    let mut parent = project.root.join("releases");
    if let ReleaseLayout::Grouped(group) = project.release_layout() {
        parent.push(group);
    }
    if !parent.try_exists()? {
        return Ok((None, None));
    }
    ensure!(
        parent.symlink_metadata()?.is_dir(),
        "Ожидается каталог без symlink: {}",
        parent.display()
    );
    let suffix = target.release_name("");
    let commits = git::read(&project.root, &["rev-list", range])?;
    let ancestors: HashSet<_> = commits.lines().collect();
    let mut latest = None;
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || !entry.file_name().to_string_lossy().ends_with(&suffix) {
            continue;
        }
        let dir = entry.path();
        let Ok((saved, _)) = artifacts::read_manifest(&dir.join("release.json")) else {
            continue;
        };
        let Ok(version) = stable_version(&saved.version) else {
            continue;
        };
        if &version <= base
            || !ancestors.contains(saved.source_commit.as_str())
            || !saved.publication_blocked
            || saved.test_only
            || saved.tag.is_some()
            || saved.delivery != Some(super::Delivery::Production)
            || saved.application != project.config.slug
            || saved.identifier != project.identifier()
            || saved.profile != project.config.profile
            || dir
                != project
                    .root
                    .join(project.release_path(&saved.version, Some(target)))
        {
            continue;
        }
        if latest.as_ref().is_none_or(|(v, _, _)| &version > v) {
            latest = Some((version, saved, dir));
        }
    }
    let Some((version, saved, dir)) = latest else {
        return Ok((None, None));
    };
    if saved.source_commit == head {
        // The previous directory may have been archived. Recompute the changes
        // from the recorded range; build/verify still check this entire release.
        if let Some(previous) = &saved.previous_build {
            ensure!(
                previous.source_commit != head
                    && ancestors.contains(previous.source_commit.as_str())
                    && &previous.version > base
                    && previous.version < version
                    && previous.version.pre.is_empty()
                    && previous.version.build.is_empty(),
                "Неверная предыдущая сборка в {}",
                dir.display()
            );
        }
        return Ok((saved.previous_build, Some(version)));
    }
    super::update::check_build(project, &saved, &dir)
        .with_context(|| format!("Не удалось проверить предыдущую сборку {}", dir.display()))?;
    Ok((
        Some(LocalBuild {
            version,
            source_commit: saved.source_commit,
        }),
        None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        plan,
        signing::Material,
        test_support::{fake_build, verify_transaction},
    };
    use ed25519_dalek::SigningKey;
    use std::path::Path;

    fn save(project: &Project, plan: &plan::Plan) -> Result<()> {
        let out = project.root.join(plan.release_dir.as_ref().unwrap());
        fs::create_dir_all(&out)?;
        let key = Material::Ed25519(Box::new(SigningKey::from_bytes(&[7; 32])));
        fake_build(project, plan, &out, Path::new(""), &key)?;
        artifacts::finish(project, plan, &out, &key)?;
        verify_transaction(project, plan, &out)
    }

    #[test]
    fn tagless_builds_advance_only_for_their_target_and_new_changes() -> Result<()> {
        let f = crate::native::tests::fixture("0.2.0");
        let config = f.root.join("release.toml");
        fs::write(
            &config,
            fs::read_to_string(&config)?.replace("[native]", "[native]\ndelivery='production'"),
        )?;
        fs::create_dir(f.root.join("release"))?;
        fs::write(
            f.root.join("release/updates.toml"),
            format!("origin='{}'", crate::staging::PRODUCTION),
        )?;
        f.commit("feat: first");
        let all = f.discover()?;
        let mut mac = all.clone();
        mac.select_platform("macos")?;
        let first = plan::calculate(&mac)?;
        assert_eq!(first.version, Some(Version::new(0, 3, 0)));
        save(&mac, &first)?;
        assert_eq!(first, plan::calculate(&mac)?);

        f.commit("docs: guide");
        assert!(plan::calculate(&mac)?.version.is_none());
        f.commit("fix: repair");
        f.commit("feat: second");
        let second = plan::calculate(&mac)?;
        assert_eq!(second.version, Some(Version::new(0, 4, 0)));
        assert_eq!(
            second.previous_build.as_ref().unwrap().source_commit,
            first.source_commit
        );
        assert!(second.changelog.contains("second") && second.changelog.contains("repair"));
        assert!(!second.changelog.contains("first"));
        assert!(second.publication_blocked && second.tag.is_none());
        save(&mac, &second)?;
        assert_eq!(second, plan::calculate(&mac)?);
        fs::rename(
            f.root.join(first.release_dir.unwrap()),
            f.temp.path().join("archive"),
        )?;
        assert_eq!(second, plan::calculate(&mac)?);
        f.commit("fix: third");
        let third = plan::calculate(&mac)?;
        assert_eq!(third.version, Some(Version::new(0, 4, 1)));
        assert_eq!(third.changelog.matches("\n- ").count(), 1);
        let full = plan::calculate(&all)?;
        assert_eq!(full.tag.as_deref(), Some("v0.3.0"));
        assert!(full.changelog.contains("first") && full.previous_build.is_none());
        assert!(f.git(&["tag"]).is_empty());
        let mut win = all.clone();
        win.select_platform("windows")?;
        assert_eq!(plan::calculate(&win)?.version, full.version);

        let dir = f.root.join(second.release_dir.unwrap());
        fs::write(dir.join("Fyva-osx-universal-Setup.pkg"), b"changed")?;
        assert!(
            plan::calculate(&mac)
                .unwrap_err()
                .to_string()
                .contains("предыдущую сборку")
        );
        assert_eq!(plan::calculate(&all)?, full);
        Ok(())
    }
}
