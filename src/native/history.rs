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

// The version belongs to the application. The target only determines which
// signed description and files authenticate a local build.
pub fn local_history(
    project: &Project,
    head: &str,
    range: &str,
    base: &Version,
) -> Result<(Option<LocalBuild>, Option<Version>)> {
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
    let commits = git::read(&project.root, &["rev-list", range])?;
    let ancestors: HashSet<_> = commits.lines().collect();
    let mut highest = base.clone();
    let mut latest = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(target) = project
            .config
            .targets
            .iter()
            .find(|target| name.to_string_lossy().ends_with(&target.release_name("")))
        else {
            continue;
        };
        let dir = entry.path();
        let Ok((saved, _)) = artifacts::read_manifest(&dir.join("release.json")) else {
            continue;
        };
        let Ok(version) = stable_version(&saved.version) else {
            continue;
        };
        if &version <= base
            || version < highest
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
        if version > highest {
            highest = version;
            latest.clear();
        }
        latest.push((saved, dir, target));
    }
    let Some((saved, dir, _)) = latest.first() else {
        return Ok((None, None));
    };
    // Verify even at HEAD: the sibling may be the only source of the version
    // for a platform that has not been built yet. Never depend on read_dir order.
    for (candidate, path, target) in &latest {
        super::update::check_build(project, candidate, path, target).with_context(|| {
            format!("Не удалось проверить предыдущую сборку {}", path.display())
        })?;
        ensure!(
            candidate.source_commit == saved.source_commit
                && (saved.source_commit != head
                    || candidate.previous_build == saved.previous_build),
            "У локальных сборок версии {highest} разная история. Проверьте каталоги в releases/"
        );
    }
    if saved.source_commit == head {
        // The previous directory may have been archived. Recompute the changes
        // from the recorded range; build/verify still check this entire release.
        if let Some(previous) = &saved.previous_build {
            ensure!(
                previous.source_commit != head
                    && ancestors.contains(previous.source_commit.as_str())
                    && &previous.version > base
                    && previous.version < highest
                    && previous.version.pre.is_empty()
                    && previous.version.build.is_empty(),
                "Неверная предыдущая сборка в {}",
                dir.display()
            );
        }
        return Ok((saved.previous_build.clone(), Some(highest)));
    }
    Ok((
        Some(LocalBuild {
            version: highest,
            source_commit: saved.source_commit.clone(),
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

    fn production() -> Result<(crate::test_support::Fixture, Project, Project, Project)> {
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
        let mut win = all.clone();
        win.select_platform("windows")?;
        Ok((f, all, mac, win))
    }

    #[test]
    fn one_version_across_platforms_retries_and_tagged_distributions() -> Result<()> {
        let (f, all, mac, win) = production()?;
        let first = plan::calculate(&mac)?;
        assert_eq!(first.version, Some(Version::new(0, 3, 0)));
        save(&mac, &first)?;
        assert_eq!(first, plan::calculate(&mac)?);
        assert_eq!(plan::calculate(&win)?.version, first.version);

        f.commit("docs: guide");
        for project in [&mac, &win, &all] {
            assert!(plan::calculate(project)?.version.is_none());
        }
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
        let windows = plan::calculate(&win)?;
        assert_eq!(windows.version, second.version);
        assert_eq!(windows.changelog, second.changelog);
        assert_eq!(windows.previous_build, second.previous_build);
        save(&win, &windows)?;
        assert_eq!(second, plan::calculate(&mac)?);
        save(&mac, &second)?;
        assert_eq!(windows, plan::calculate(&win)?);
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
        assert_eq!(full.tag.as_deref(), Some("v0.4.1"));
        assert!(full.changelog.contains("first") && full.previous_build.is_none());
        assert!(f.git(&["tag"]).is_empty());
        assert_eq!(plan::calculate(&win)?.version, full.version);
        save(&mac, &third)?;
        assert_eq!(plan::calculate(&all)?, full);
        f.base("v0.4.1");
        assert_eq!(plan::calculate(&mac)?.changelog, third.changelog);
        fs::rename(f.root.join("releases"), f.temp.path().join("archive-all"))?;
        let tagged = plan::calculate(&all)?;
        assert_eq!(tagged.changelog, full.changelog);
        assert_eq!(tagged.version, full.version);
        f.commit("feat: fourth");
        for project in [&mac, &win, &all] {
            assert_eq!(
                plan::calculate(project)?.version,
                Some(Version::new(0, 5, 0))
            );
        }
        Ok(())
    }

    #[test]
    fn divergent_histories_resume_from_the_highest_version_once() -> Result<()> {
        let (f, all, mac, win) = production()?;
        let first = plan::calculate(&mac)?;
        save(&mac, &first)?;
        f.commit("feat: second");
        let second = plan::calculate(&mac)?;
        // Simulate the old independent Windows sequence, which started later.
        fs::rename(f.root.join("releases"), f.temp.path().join("original"))?;
        let older = plan::calculate(&win)?;
        assert_eq!(older.version, Some(Version::new(0, 3, 0)));
        save(&win, &older)?;
        save(&mac, &second)?;
        let aligned = plan::calculate(&win)?;
        assert_eq!(aligned.version, Some(Version::new(0, 4, 0)));
        assert_eq!(aligned.previous_build, second.previous_build);
        assert_eq!(aligned.changelog, second.changelog);
        f.commit("fix: shared");
        for project in [&mac, &win, &all] {
            assert_eq!(
                plan::calculate(project)?.version,
                Some(Version::new(0, 4, 1))
            );
        }
        let new_win = plan::calculate(&win)?;
        save(&win, &new_win)?;
        let new_mac = plan::calculate(&mac)?;
        assert_eq!(new_mac.version, new_win.version);
        assert_eq!(new_mac.previous_build, new_win.previous_build);
        save(&mac, &new_mac)?;
        verify_transaction(
            &win,
            &older,
            &f.root.join(older.release_dir.as_ref().unwrap()),
        )?;
        Ok(())
    }

    #[test]
    fn checks_the_other_platform_signature_and_files_even_at_head() -> Result<()> {
        let (f, all, mac, win) = production()?;
        let first = plan::calculate(&mac)?;
        save(&mac, &first)?;
        let dir = f.root.join(first.release_dir.unwrap());
        fs::write(dir.join("Fyva-osx-universal-Setup.pkg"), b"changed")?;
        assert!(plan::calculate(&win).is_err());
        f.commit("fix: second");
        for project in [&mac, &win, &all] {
            assert!(
                plan::calculate(project)
                    .unwrap_err()
                    .to_string()
                    .contains("предыдущую сборку")
            );
        }
        Ok(())
    }
}
