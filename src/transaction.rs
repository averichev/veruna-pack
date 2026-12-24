use crate::{
    artifacts, build as profiles,
    config::{Project, ReleaseLayout},
    git,
    native::{Delivery, production},
    plan::{self, Plan},
    signing::Material,
};
use anyhow::{Context, Result, ensure};
use std::{
    fmt::Display,
    fs::{self, File, TryLockError},
    path::{Path, PathBuf},
};

pub fn build(
    project: &mut Project,
    ask_platform: bool,
    windows_stage: Option<&Path>,
    from_head: bool,
) -> Result<()> {
    ensure!(
        windows_stage.is_none() || project.config.native.is_some(),
        "--windows-stage поддерживается только в native-desktop"
    );
    eprintln!(
        "veruna-pack: приложение {} ({})",
        project.config.slug,
        project.config.app.display()
    );
    execute(
        project,
        ask_platform,
        from_head,
        windows_stage,
        |snapshot, plan, output, cache, material| {
            profiles::run(snapshot, plan, output, cache, material, windows_stage)
        },
        artifacts::verify,
    )
}

fn open_lock(path: &Path) -> Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("Не удалось открыть файл блокировки {}", path.display()))
}

// A concurrently spawning child can briefly hold a copy of the descriptor
// until exec. Explicitly unlock at the end of each critical section instead
// of relying on the last copy of the file being closed.
struct HeldLock(File);

impl Drop for HeldLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn require_lock(
    path: &Path,
    acquire: fn(&File) -> Result<(), TryLockError>,
    busy: impl Display,
) -> Result<HeldLock> {
    let file = open_lock(path)?;
    match acquire(&file) {
        Ok(()) => Ok(HeldLock(file)),
        Err(TryLockError::WouldBlock) => anyhow::bail!("{busy}"),
        Err(TryLockError::Error(error)) => Err(error).context("Не удалось установить блокировку"),
    }
}

fn unchanged(project: &Project, expected: &Plan, from_head: bool) -> Result<()> {
    git::check_tree(project, from_head.then_some(&expected.source_commit))?;
    let reloaded = project.reload_at(project.root.clone())?;
    ensure!(
        reloaded.fingerprint == project.fingerprint,
        "Конфигурация изменилась во время сборки"
    );
    let actual = plan::calculate(&reloaded)?;
    ensure!(
        actual.source_commit == expected.source_commit
            && actual.previous_tag == expected.previous_tag
            && actual.previous_build == expected.previous_build
            && actual.tag == expected.tag
            && actual.version == expected.version
            && actual.release_dir == expected.release_dir
            && actual.changelog == expected.changelog
            && actual.files == expected.files,
        "Исходники или релизные теги изменились во время сборки коммита {}. Повторите build для нового плана.",
        expected.source_commit
    );
    Ok(())
}

fn current_release_status(project: &Project, tag: Option<&str>) -> String {
    let Some(tag) = tag else {
        return "В истории этой ветки ещё нет релизных тегов.".into();
    };
    let version = tag.trim_start_matches('v');
    let directory = project
        .root
        .join(project.release_path(version, project.platform.as_ref()));
    let path = directory.display();
    let location = match directory.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => format!("Каталог выпуска: {path}"),
        Ok(_) => format!("По пути выпуска ожидался каталог: {path}"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut location = format!("Локальный каталог выпуска не найден: {path}");
            if project.platform.is_none() && project.config.targets.len() > 1 {
                for target in project.targets() {
                    let partial = project
                        .root
                        .join(project.release_path(version, Some(target)));
                    if partial.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                        location.push_str(&format!(
                            "\nКаталог для {}: {}",
                            target.os,
                            partial.display()
                        ));
                    }
                }
            }
            location
        }
        Err(error) => format!("Не удалось проверить каталог выпуска {path}: {error}"),
    };
    format!("Текущий выпуск: {tag}\n{location}")
}

fn prepare_output_dir(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut directory = root.to_owned();
    for part in relative {
        directory.push(part);
        match fs::create_dir(&directory) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => ensure!(
                directory.symlink_metadata()?.is_dir(),
                "{} должен быть каталогом без symlink",
                directory.display()
            ),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Не удалось создать каталог {}", directory.display())
                });
            }
        }
    }
    Ok(directory)
}

// One application lock covers both local builds. Each target has its own version,
// output directory and atomic commit, just like a single-platform invocation.
struct BuildSession {
    publication: PathBuf,
    cache: PathBuf,
    material: Option<Material>,
    from_head: bool,
}

fn build_plans(project: &Project, windows_stage: Option<&Path>) -> Result<Vec<(Project, Plan)>> {
    let local_all = project.platform.is_none()
        && project.config.native.as_ref().and_then(|n| n.delivery) == Some(Delivery::Production)
        && windows_stage.is_none()
        && !production::distribution_requested(project);
    if !local_all {
        return Ok(vec![(project.clone(), plan::calculate(project)?)]);
    }

    let head = git::head(&project.root)?;
    let mut plans = Vec::new();
    for target in project.targets() {
        let mut selected = project.clone();
        selected.select_platform(&target.os)?;
        let plan = plan::calculate(&selected)?;
        ensure!(plan.publication_blocked, "Ожидается локальная сборка");
        ensure!(
            plan.source_commit == head,
            "Коммит изменился во время расчёта версий. Повторите build."
        );
        plans.push((selected, plan));
    }
    Ok(plans)
}

fn execute(
    project: &mut Project,
    ask_platform: bool,
    from_head: bool,
    windows_stage: Option<&Path>,
    builder: impl Fn(&Project, &Plan, &Path, &Path, &Material) -> Result<()>,
    verify: impl Fn(&Project, &Plan, &Path) -> Result<()>,
) -> Result<()> {
    let common = git::common_dir(&project.root)?;
    // Older CLIs take this lock exclusively for the whole build.
    let _legacy = require_lock(
        &common.join("veruna-pack.lock"),
        File::try_lock_shared,
        "В этом Git-репозитории уже запущен veruna-pack build предыдущей версии. Дождитесь его завершения.",
    )?;
    let (scope, description) = match project.release_layout() {
        ReleaseLayout::Flat => (String::new(), "этого репозитория".to_owned()),
        ReleaseLayout::Prefixed(slug) => (format!("app-{slug}"), format!("приложения {slug}")),
        ReleaseLayout::Grouped(group) => (format!("group-{group}"), format!("группы {group}")),
    };
    let locks = common.join("veruna-pack-locks");
    let scope_dir = locks.join(&scope);
    fs::create_dir_all(&scope_dir)?;
    let _build = require_lock(
        &scope_dir.join("build.lock"),
        File::try_lock,
        format_args!("Для {description} уже запущен veruna-pack build"),
    )?;

    if ask_platform {
        project.prompt_platform()?;
    }
    let mut session = BuildSession {
        publication: locks.join("publish.lock"),
        cache: common.join("veruna-pack-cache").join(scope),
        material: None,
        from_head,
    };
    let plans = {
        let lock = open_lock(&session.publication)?;
        lock.lock_shared()?;
        let _held = HeldLock(lock);
        build_plans(project, windows_stage)?
    };
    let multiple = plans.len() > 1;
    for (selected, plan) in plans {
        if multiple {
            eprintln!(
                "veruna-pack: локальная сборка {}",
                plan.platforms.join(", ")
            );
        }
        run_plan(&mut session, &selected, plan, &builder, &verify)?;
    }
    Ok(())
}

fn run_plan(
    session: &mut BuildSession,
    project: &Project,
    plan: Plan,
    builder: &impl Fn(&Project, &Plan, &Path, &Path, &Material) -> Result<()>,
    verify: &impl Fn(&Project, &Plan, &Path) -> Result<()>,
) -> Result<()> {
    let from_head = session.from_head;
    ensure!(
        !from_head || plan.publication_blocked,
        "--from-head доступен только для локальных сборок из production-профиля"
    );
    if plan.version.is_none() {
        if let Some(build) = &plan.previous_build {
            println!(
                "Нового выпуска нет\nПоследняя локальная сборка: {} ({})",
                build.version, build.source_commit
            );
            return Ok(());
        }
        println!(
            "Нового выпуска нет\n{}",
            current_release_status(project, plan.previous_tag.as_deref())
        );
        return Ok(());
    }
    if from_head {
        eprintln!(
            "veruna-pack: сборка из коммита {}. Незакоммиченные изменения не войдут в комплект.",
            plan.source_commit
        );
    }
    git::check_tree(project, from_head.then_some(&plan.source_commit))?;
    let relative = plan.release_dir.as_ref().unwrap();
    let output = prepare_output_dir(&project.root, relative.parent().unwrap())?;
    let destination = project.root.join(relative);
    if destination.try_exists()? {
        verify(project, &plan, &destination)
            .map_err(|error| release_conflict(project, &plan, &destination, error))?;
        finalize(
            project,
            &plan,
            &session.publication,
            &destination,
            None,
            from_head,
        )?;
    } else {
        // Private keys are loaded only for a new build; verification/recovery needs public keys only.
        let material = match &session.material {
            Some(material) => material,
            None => session.material.insert(Material::load(project)?),
        };
        let work = tempfile::Builder::new()
            .prefix(".work-")
            .tempdir_in(&output)?;
        let source = work.path().join("source");
        git::snapshot(
            &project.root,
            &plan.source_commit,
            &source,
            &work.path().join("source.tar"),
        )?;
        fs::remove_file(work.path().join("source.tar"))?;
        let staged_project = project.reload_at(source).context(
            "Snapshot должен содержать манифесты, закреплённую идентичность и используемые настройки",
        )?;
        ensure!(
            staged_project.fingerprint == project.fingerprint,
            "Локальная конфигурация отличается от Git snapshot"
        );
        let staged = work.path().join("release");
        fs::create_dir(&staged)?;
        let result = (|| -> Result<()> {
            builder(&staged_project, &plan, &staged, &session.cache, material)?;
            artifacts::finish(&staged_project, &plan, &staged, material)?;
            verify(&staged_project, &plan, &staged)?;
            if !plan.local_windows() && production::requires_policy(project, &plan) {
                production::Policy::load(project)?.audit_mac(project, &plan, &staged)?;
            }
            for entry in fs::read_dir(&staged)? {
                File::open(entry?.path())?.sync_all()?;
            }
            File::open(&staged)?.sync_all()?;
            finalize(
                project,
                &plan,
                &session.publication,
                &destination,
                Some(&staged),
                from_head,
            )
        })();
        if let Err(error) = result {
            if !staged.exists() {
                return Err(error);
            }
            let diagnostics = work.keep();
            return Err(error).with_context(|| {
                format!(
                    "Сборка не завершена. Диагностика сохранена: {}",
                    diagnostics.display()
                )
            });
        }
    }
    if plan.publication_blocked {
        println!(
            "{}\nКаталог: {}\nКоммит: {}",
            plan.warning(),
            destination.display(),
            plan.source_commit
        );
        return Ok(());
    }
    let tag = plan.tag.as_ref().unwrap();
    if project.config.push_tag {
        eprintln!(
            "veruna-pack: параметр push_tag устарел. Тег {tag} сохранён только в локальном Git."
        );
    }
    print!(
        "Готовый выпуск: {}\nТег: {tag}\nКоммит: {}\n\nПримечания к релизу:\n\n{}",
        destination.display(),
        plan.source_commit,
        plan.changelog
    );
    Ok(())
}

fn finalize(
    project: &Project,
    plan: &Plan,
    publication: &Path,
    destination: &Path,
    staged: Option<&Path>,
    from_head: bool,
) -> Result<()> {
    // Recheck the plan, publish the directory and set the shared tag as one critical section.
    let lock = open_lock(publication)?;
    lock.lock()?;
    let _held = HeldLock(lock);
    unchanged(project, plan, from_head)?;
    if let Some(staged) = staged {
        ensure!(
            !destination.try_exists()?,
            "Каталог назначения появился во время сборки: {}",
            destination.display()
        );
        publish(staged, destination)
            .context("Не удалось атомарно сохранить выпуск без перезаписи")?;
        File::open(destination.parent().unwrap())?.sync_all()?;
    } else {
        eprintln!(
            "veruna-pack: выпуск {} для коммита {} уже собран и проверен",
            plan.version.as_ref().unwrap(),
            plan.source_commit
        );
    }
    if plan.publication_blocked {
        return Ok(());
    }
    git::annotate(
        project,
        plan.tag.as_ref().unwrap(),
        &plan.source_commit,
        &plan.changelog,
    )
    .context("Готовый выпуск сохранён. Повторите build, чтобы завершить локальный тег")
}

fn shell_path(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

fn conflict_backup(destination: &Path) -> Option<std::path::PathBuf> {
    let name = destination.file_name()?.to_string_lossy();
    for suffix in 1.. {
        let candidate = destination.with_file_name(format!(".conflict-{name}-{suffix}"));
        match fs::symlink_metadata(&candidate) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(candidate),
            Err(_) => return None,
            Ok(_) => (),
        }
    }
    None
}

fn release_conflict(
    project: &Project,
    plan: &Plan,
    destination: &Path,
    error: anyhow::Error,
) -> anyhow::Error {
    let cli = match &project.config_path {
        Some(path) => format!("veruna-pack --config {}", shell_path(path)),
        None => "veruna-pack".into(),
    };
    let platform = project
        .platform
        .as_ref()
        .map_or(String::new(), |t| format!(" --platform {}", t.os));
    let mut message = format!(
        "Существующий выпуск конфликтует с планом или повреждён: {}\n\
         Ожидается версия {}; тег {}; исходный коммит {}\n\n\
         Причина:\n{error:#}\n\n\
         Файлы выпуска и Git-теги сохранены без изменений.\n\n\
         Как исправить:\n\
         1. Если выпуск уже опубликован: восстановите полный комплект из доверенной копии \
         и используйте его исходный коммит и настройки. Новые изменения выпускайте под следующей версией.\n\
         2. Если это незавершённая локальная сборка: сохраните каталог под другим именем и повторите build.\n",
        destination.display(),
        plan.version.as_ref().unwrap(),
        plan.tag.as_deref().unwrap_or("не создаётся"),
        plan.source_commit
    );
    if let Some(backup) = conflict_backup(destination) {
        message.push_str(&format!(
            "\nКоманды для варианта 2 (из корня проекта):\n  cd {}\n  mv -n {} {}\n  {cli} build{platform}\n",
            shell_path(&project.root),
            shell_path(destination),
            shell_path(&backup)
        ));
    }
    message.push_str(&format!(
        "\nДля сверки текущего плана: {cli} plan{platform}"
    ));
    anyhow::anyhow!(message)
}

fn publish(source: &Path, destination: &Path) -> Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let source = CString::new(source.as_os_str().as_bytes())?;
        let destination = CString::new(destination.as_os_str().as_bytes())?;
        // C strings remain alive through the syscall. Exclusive rename preserves
        // even an empty destination created after the userspace existence check.
        #[cfg(target_os = "macos")]
        let result =
            unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                destination.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        ensure!(result == 0, "rename: {}", std::io::Error::last_os_error());
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        ensure!(!destination.exists(), "Каталог назначения уже существует");
        fs::rename(source, destination)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        selection::Selection,
        test_support::{Fixture, fake_build, verify_transaction},
    };
    use std::cell::Cell;

    fn execute(
        project: &Project,
        builder: impl Fn(&Project, &Plan, &Path, &Path, &Material) -> Result<()>,
        verify: impl Fn(&Project, &Plan, &Path) -> Result<()>,
    ) -> Result<()> {
        super::execute(&mut project.clone(), false, false, None, builder, verify)
    }

    #[test]
    fn current_release_reports_the_tag_and_local_directory_when_available() {
        let f = Fixture::new("1.2.3", false);
        let project = f.project();
        let releases = project.root.join("releases");
        let directory = releases.join("1.2.3");
        let tag = Some("v1.2.3");

        assert_eq!(
            current_release_status(&project, None),
            "В истории этой ветки ещё нет релизных тегов."
        );
        assert_eq!(
            current_release_status(&project, tag),
            format!(
                "Текущий выпуск: v1.2.3\nЛокальный каталог выпуска не найден: {}",
                directory.display()
            )
        );
        assert!(!releases.exists());

        fs::create_dir_all(&directory).unwrap();
        assert_eq!(
            current_release_status(&project, tag),
            format!(
                "Текущий выпуск: v1.2.3\nКаталог выпуска: {}",
                directory.display()
            )
        );
    }

    #[test]
    fn chosen_binary_builds_from_snapshot_and_repeats() {
        let f = Fixture::seeded(false);
        f.use_defaults();
        fs::create_dir(f.root.join("src/bin")).unwrap();
        fs::write(f.root.join("src/bin/admin.rs"), "fn main() {}\n").unwrap();
        fs::write(
            f.root.join("release.toml"),
            format!(
                "[signing]\nprivate_key_file = '{}'\n",
                f.temp.path().join("test-key.pem").display()
            ),
        )
        .unwrap();
        f.commit("chore: use automatic release configuration");
        let project = Project::discover(
            &f.root,
            Selection::with_prompt(|_, options, default| {
                assert_eq!(options, ["admin", "sample"]);
                assert_eq!(options[default], "sample");
                Ok(0)
            }),
        )
        .unwrap();
        assert_eq!(project.config.slug, "admin");
        execute(&project, fake_build, verify_transaction).unwrap();
        let tag = f.git(&["rev-parse", "v0.3.0"]);
        fs::remove_file(f.temp.path().join("test-key.pem")).unwrap();
        execute(
            &project,
            |_, _, _, _, _| panic!("repeat must not rebuild"),
            verify_transaction,
        )
        .unwrap();
        assert_eq!(f.git(&["rev-parse", "v0.3.0"]), tag);
    }

    #[test]
    fn platform_choice_is_replayed_in_the_snapshot_and_keeps_releases_independent() -> Result<()> {
        let f = Fixture::seeded(false);
        let mut config = f.project().config;
        config.targets.retain(|target| target.os != "linux");
        fs::write(f.root.join("release.toml"), toml::to_string(&config)?)?;
        f.commit("chore: configure desktop targets");
        let mut project = Project::discover(
            &f.root,
            Selection::with_prompt(|_, options, default| {
                assert_eq!(
                    options,
                    ["Все платформы", "Windows (x86_64)", "macOS (aarch64)"]
                );
                assert_eq!(default, 0);
                Ok(1)
            }),
        )?;
        super::execute(
            &mut project,
            true,
            false,
            None,
            |snapshot, plan, out, cache, key| {
                assert_eq!(snapshot.targets(), &config.targets[..1]);
                assert_eq!(plan.platforms, ["windows-x86_64"]);
                fake_build(snapshot, plan, out, cache, key)
            },
            verify_transaction,
        )?;
        let partial = f.root.join("releases/0.3.0-windows-x86_64");
        let sums = fs::read(partial.join("SHA256SUMS"))?;
        let tag = f.git(&["rev-parse", "v0.3.0"]);
        assert!(!f.release().exists());

        let mut all = f.project();
        assert!(all.select_platform("linux").is_err());
        let all_plan = plan::calculate(&all)?;
        assert!(verify_transaction(&all, &all_plan, &partial).is_err());
        execute(&all, fake_build, verify_transaction)?;
        verify_transaction(&all, &all_plan, &f.release())?;
        all.select_release_directory(&partial)?;
        verify_transaction(&all, &plan::calculate(&all)?, &partial)?;
        assert_eq!(fs::read(partial.join("SHA256SUMS"))?, sums);
        assert_eq!(f.git(&["rev-parse", "v0.3.0"]), tag);
        Ok(())
    }

    #[test]
    fn success_and_repeat_preserve_tag_checksums_and_changelog() {
        let f = Fixture::seeded(false);
        let p = f.project();
        let original_plan = plan::calculate(&p).unwrap();
        execute(&p, fake_build, verify_transaction).unwrap();
        let sums = fs::read(f.release().join("SHA256SUMS")).unwrap();
        let tag = f.git(&["rev-parse", "v0.3.0"]);
        let object = git::bytes(&f.root, &["cat-file", "tag", "v0.3.0"]).unwrap();
        let annotation = String::from_utf8(object)
            .unwrap()
            .split_once("\n\n")
            .unwrap()
            .1
            .to_owned();
        assert_eq!(annotation, original_plan.changelog);
        assert_eq!(
            annotation,
            fs::read_to_string(f.release().join("CHANGELOG.md")).unwrap()
        );
        assert_eq!(
            git::tag_commit(&f.root, "v0.3.0").unwrap().unwrap(),
            original_plan.source_commit
        );
        fs::remove_file(f.temp.path().join("test-key.pem")).unwrap();
        execute(
            &p,
            |_, _, _, _, _| panic!("repeat must not rebuild"),
            verify_transaction,
        )
        .unwrap();
        assert_eq!(sums, fs::read(f.release().join("SHA256SUMS")).unwrap());
        assert_eq!(tag, f.git(&["rev-parse", "v0.3.0"]));
    }

    #[test]
    fn two_profiles_share_the_git_tag_and_keep_separate_signed_releases() -> Result<()> {
        let f = Fixture::seeded(false);
        let client_dir = f.root.join("apps/client");
        fs::create_dir_all(&client_dir)?;
        fs::copy(f.root.join("Cargo.toml"), client_dir.join("Cargo.toml"))?;
        let mut config = f.project().config;
        config.app = "apps/client".into();
        config.slug = "client".into();
        config.exclude.clear();
        fs::write(client_dir.join("release.toml"), toml::to_string(&config)?)?;
        f.commit("feat: add second release profile");
        fs::create_dir(f.root.join("vpn-manager"))?;
        fs::write(f.root.join("vpn-manager/README.md"), "client-only change\n")?;
        f.git(&["add", "vpn-manager"]);
        f.git(&["commit", "-m", "fix: client-only change"]);

        let server = f.project();
        let client = Project::discover(&client_dir, Selection::default())?;
        let releases = f.root.join("releases");
        execute(&server, fake_build, verify_transaction)?;
        // Simulate a full server release saved by the previous CLI.
        fs::rename(releases.join("sample-0.3.0"), f.release())?;
        let sums = fs::read(f.release().join("SHA256SUMS"))?;
        let tag = f.git(&["rev-parse", "v0.3.0"]);
        assert_eq!(
            server.release_path("0.3.0", None),
            Path::new("releases/0.3.0")
        );
        assert_eq!(
            client.release_path("0.3.0", None),
            Path::new("releases/client-0.3.0")
        );
        execute(&client, fake_build, verify_transaction)?;
        let full = releases.join("client-0.3.0");
        assert!(
            !fs::read_to_string(f.release().join("CHANGELOG.md"))?.contains("client-only change")
        );
        assert!(fs::read_to_string(full.join("CHANGELOG.md"))?.contains("client-only change"));
        let mut windows = client.clone();
        windows.select_platform("windows")?;
        execute(&windows, fake_build, verify_transaction)?;
        let partial = releases.join("client-0.3.0-windows-x86_64");
        let mut detected =
            Project::discover_profile(&f.root, Selection::default(), Some(&partial))?;
        assert_eq!(detected.config.slug, "client");
        detected.select_release_directory(&partial)?;
        assert_eq!(detected.platform, windows.platform);
        for (project, directory) in [
            (&server, f.release()),
            (&client, full),
            (&detected, partial),
        ] {
            verify_transaction(project, &plan::calculate(project)?, &directory)?;
        }
        fs::remove_file(f.temp.path().join("test-key.pem"))?;
        for project in [&server, &client, &windows] {
            execute(
                project,
                |_, _, _, _, _| panic!("repeat must only verify"),
                verify_transaction,
            )?;
        }
        assert_eq!(fs::read(f.release().join("SHA256SUMS"))?, sums);
        assert_eq!(f.git(&["rev-parse", "v0.3.0"]), tag);
        Ok(())
    }

    #[test]
    fn parallel_profiles_with_different_plans_publish_only_the_first_version() -> Result<()> {
        let f = Fixture::new("0.2.4", false);
        f.base("v0.2.4");
        let client_dir = f.root.join("vpn-manager");
        fs::create_dir(&client_dir)?;
        let mut config = f.project().config;
        config.slug = "client".into();
        config.exclude.clear();
        fs::write(client_dir.join("release.toml"), toml::to_string(&config)?)?;
        f.commit("fix: shared fix");
        fs::write(client_dir.join("feature"), "client feature")?;
        f.git(&["add", "vpn-manager"]);
        f.git(&["commit", "-m", "feat: client feature"]);

        let server = f.project();
        let client = Project::discover(&client_dir, Selection::default())?;
        let result = execute(
            &server,
            |project, plan, output, cache, key| {
                assert_eq!(plan.tag.as_deref(), Some("v0.2.5"));
                execute(
                    &client,
                    |project, plan, output, client_cache, key| {
                        assert_ne!(client_cache, cache);
                        assert_eq!(plan.tag.as_deref(), Some("v0.3.0"));
                        fake_build(project, plan, output, client_cache, key)
                    },
                    verify_transaction,
                )?;
                fake_build(project, plan, output, cache, key)
            },
            verify_transaction,
        );
        assert!(format!("{:#}", result.unwrap_err()).contains("Повторите build"));
        assert!(!server.root.join("releases/sample-0.2.5").exists());
        assert!(git::tag_object(&f.root, "v0.2.5")?.is_none());
        let tag = f.git(&["rev-parse", "v0.3.0"]);
        execute(&server, fake_build, verify_transaction)?;
        for project in [&server, &client] {
            let plan = plan::calculate(project)?;
            verify_transaction(
                project,
                &plan,
                &f.root.join(plan.release_dir.as_ref().unwrap()),
            )?;
        }
        assert_eq!(f.git(&["rev-parse", "v0.3.0"]), tag);
        Ok(())
    }

    #[test]
    fn grouped_profiles_build_concurrently_and_reuse_their_own_directories() -> Result<()> {
        use std::{sync::mpsc, thread, time::Duration};

        let f = Fixture::seeded(false);
        let mut config = f.project().config;
        config.release_group = Some("batch".into());
        fs::write(f.root.join("release.toml"), toml::to_string(&config)?)?;
        let ui = f.root.join("apps/console");
        fs::create_dir_all(&ui)?;
        config.slug = "sample-ui".into();
        config.release_group = Some("interactive".into());
        fs::write(ui.join("release.toml"), toml::to_string(&config)?)?;
        f.commit("chore: group release output");

        let batch = f.project();
        let console = Project::discover(&ui, Selection::default())?;
        let mut windows = console.clone();
        windows.select_platform("windows")?;
        let builds = [
            (&batch, Path::new("releases/batch/0.3.0")),
            (&console, Path::new("releases/interactive/0.3.0")),
            (
                &windows,
                Path::new("releases/interactive/0.3.0-windows-x86_64"),
            ),
        ];
        for (project, path) in builds {
            let plan = plan::calculate(project)?;
            assert_eq!(plan.release_dir.as_deref(), Some(path));
            assert!(
                plan.display()
                    .contains(&path.join("release.json").display().to_string())
            );
            assert!(!f.root.join(path).exists());
        }
        let worktree = f.temp.path().join("worktree");
        f.git(&["worktree", "add", "--detach", worktree.to_str().unwrap()]);
        let mut duplicate = Project::load(&worktree.join("release.toml"), Selection::default())?;
        duplicate.select_platform("windows")?;

        let (started, first_cache) = mpsc::channel();
        let (resume, second_started) = mpsc::channel();
        let timeout = Duration::from_secs(30);
        thread::scope(|threads| -> Result<()> {
            let batch = &batch;
            let first = threads.spawn(move || {
                execute(
                    batch,
                    |project, plan, output, cache, key| {
                        started.send(cache.to_owned())?;
                        second_started.recv_timeout(timeout)?;
                        fake_build(project, plan, output, cache, key)
                    },
                    verify_transaction,
                )
            });
            let first_cache = first_cache.recv_timeout(timeout)?;
            let busy = build(&mut duplicate, false, None, false).unwrap_err();
            assert!(
                busy.to_string().contains("Для группы batch уже запущен"),
                "{busy:#}"
            );
            execute(
                &console,
                |project, plan, output, cache, key| {
                    assert_ne!(cache, first_cache);
                    resume.send(())?;
                    fake_build(project, plan, output, cache, key)
                },
                verify_transaction,
            )?;
            first.join().unwrap()
        })?;
        let tag = f.git(&["rev-parse", "v0.3.0"]);
        assert_eq!(
            f.git(&["rev-parse", "v0.3.0^{commit}"]),
            git::head(&f.root)?
        );
        execute(&windows, fake_build, verify_transaction)?;
        let partial = console.root.join(builds[2].1);
        let mut detected =
            Project::discover_profile(&f.root, Selection::default(), Some(&partial))?;
        detected.select_release_directory(&partial)?;
        assert_eq!(detected.config.slug, console.config.slug);
        assert_eq!(detected.platform, windows.platform);
        assert!(
            current_release_status(&detected, Some("v0.3.0"))
                .contains(&partial.display().to_string())
        );

        fs::remove_file(f.temp.path().join("test-key.pem"))?;
        for (project, _) in builds {
            execute(
                project,
                |_, _, _, _, _| panic!("already built"),
                verify_transaction,
            )?;
        }
        assert_eq!(f.git(&["rev-parse", "v0.3.0"]), tag);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn output_symlinks_cannot_redirect_grouped_builds() -> Result<()> {
        let f = Fixture::seeded(false);
        let mut config = f.project().config;
        config.release_group = Some("batch".into());
        fs::write(f.root.join("release.toml"), toml::to_string(&config)?)?;
        f.commit("chore: group release output");
        let project = f.project();
        let outside = f.temp.path().join("outside");
        fs::create_dir(&outside)?;
        let releases = f.root.join("releases");
        for link in [&releases, &releases.join("batch")] {
            fs::create_dir_all(link.parent().unwrap())?;
            std::os::unix::fs::symlink(&outside, link)?;
            let error = execute(
                &project,
                |_, _, _, _, _| panic!("unexpected build"),
                verify_transaction,
            )
            .unwrap_err();
            assert!(error.to_string().contains("без symlink"));
            assert_eq!(fs::read_dir(&outside)?.count(), 0);
            fs::remove_file(link)?;
        }
        Ok(())
    }

    #[test]
    fn third_build_failure_publishes_neither_directory_nor_tag() {
        let f = Fixture::seeded(false);
        let p = f.project();
        let result = execute(
            &p,
            |project, plan, output, cache, material| {
                fake_build(project, plan, output, cache, material)?;
                anyhow::bail!("third platform failed")
            },
            verify_transaction,
        );
        assert!(result.is_err());
        assert!(!f.release().exists());
        assert!(git::tag_commit(&f.root, "v0.3.0").unwrap().is_none());
        assert!(
            fs::read_dir(f.root.join("releases")).unwrap().any(|e| e
                .unwrap()
                .path()
                .join("release")
                .is_dir())
        );
    }

    #[test]
    fn wrong_signature_publishes_neither_directory_nor_tag() {
        let f = Fixture::seeded(false);
        let p = f.project();
        let result = execute(&p, fake_build, |project, plan, output| {
            let wrong =
                Material::Ed25519(Box::new(ed25519_dalek::SigningKey::from_bytes(&[9; 32])));
            artifacts::finish(project, plan, output, &wrong)?;
            verify_transaction(project, plan, output)
        });
        assert!(format!("{:#}", result.unwrap_err()).contains("подпись"));
        assert!(!f.release().exists());
        assert!(git::tag_commit(&f.root, "v0.3.0").unwrap().is_none());
    }

    #[test]
    fn amended_release_builds_the_next_minor_and_preserves_the_original() -> Result<()> {
        let f = Fixture::new("0.18.0", false);
        f.base("v0.18.0");
        f.commit("feat: original mail search");
        let p = f.project();
        execute(&p, fake_build, verify_transaction)?;
        let original_tag = f.git(&["rev-parse", "v0.19.0"]);
        let original_sums = f.root.join("releases/0.19.0/SHA256SUMS");
        let sums = fs::read(&original_sums)?;

        f.git(&["commit", "--amend", "-m", "feat: revised mail search"]);
        f.commit("feat: server update");
        let plan = plan::calculate(&p)?;
        assert_eq!(plan.previous_tag.as_deref(), Some("v0.18.0"));
        assert_eq!(plan.tag.as_deref(), Some("v0.20.0"));
        assert_eq!(plan.bump.as_deref(), Some("minor"));
        assert!(plan.changelog.contains("revised mail search"));
        assert!(plan.changelog.contains("server update"));
        assert!(!plan.changelog.contains("original mail search"));
        assert!(git::tag_object(&f.root, "v0.20.0")?.is_none());
        assert!(!f.root.join("releases/0.20.0").exists());

        execute(&p, fake_build, verify_transaction)?;
        assert_eq!(
            f.git(&["rev-parse", "v0.20.0^{commit}"]),
            plan.source_commit
        );
        assert_eq!(plan::calculate(&p)?.changelog, plan.changelog);
        execute(
            &p,
            |_, _, _, _, _| panic!("repeat must only verify"),
            verify_transaction,
        )?;
        assert_eq!(f.git(&["rev-parse", "v0.19.0"]), original_tag);
        assert_eq!(fs::read(original_sums)?, sums);
        Ok(())
    }

    #[test]
    fn tag_claimed_during_build_is_preserved_and_the_retry_replans() -> Result<()> {
        let f = Fixture::seeded(false);
        let other = git::head(&f.root)?;
        f.git(&["commit", "--amend", "-m", "chore: revised cache"]);
        let p = f.project();
        let result = execute(
            &p,
            |project, plan, output, cache, material| {
                fake_build(project, plan, output, cache, material)?;
                f.git(&["tag", "v0.3.0", &other]);
                Ok(())
            },
            verify_transaction,
        );
        assert!(format!("{:#}", result.unwrap_err()).contains("изменились во время сборки"));
        assert!(!f.release().exists());
        assert!(git::annotate(&p, "v0.3.0", &git::head(&f.root)?, "notes").is_err());
        assert_eq!(f.git(&["rev-parse", "v0.3.0"]), other);
        assert_eq!(plan::calculate(&p)?.tag.as_deref(), Some("v0.4.0"));
        Ok(())
    }

    #[test]
    fn resume_after_publication_finishes_tag_without_keys_or_build() {
        let f = Fixture::seeded(false);
        let p = f.project();
        execute(&p, fake_build, verify_transaction).unwrap();
        let sums = fs::read(f.release().join("SHA256SUMS")).unwrap();
        f.git(&["tag", "-d", "v0.3.0"]);
        fs::remove_file(f.temp.path().join("test-key.pem")).unwrap();
        execute(
            &p,
            |_, _, _, _, _| panic!("must only complete tag"),
            verify_transaction,
        )
        .unwrap();
        assert_eq!(sums, fs::read(f.release().join("SHA256SUMS")).unwrap());
        assert_eq!(f.git(&["cat-file", "-t", "v0.3.0"]), "tag");
    }

    #[test]
    fn successive_builds_tag_each_fix_locally_even_with_legacy_push_enabled() {
        let f = Fixture::new("0.9.0", true);
        f.base("v0.9.0");
        f.commit("fix(updater): поддержать переход с v1");
        let p = f.project();
        let first = git::head(&f.root).unwrap();
        execute(&p, fake_build, verify_transaction).unwrap();
        assert_eq!(f.git(&["rev-parse", "v0.9.1^{commit}"]), first);

        let origin = f.bare_origin();
        f.commit("fix(ui): перенести обновления в настройки");
        let second = git::head(&f.root).unwrap();
        execute(&p, fake_build, verify_transaction).unwrap();
        assert_eq!(f.git(&["rev-parse", "v0.9.2^{commit}"]), second);
        assert!(git::read(&origin, &["for-each-ref"]).unwrap().is_empty());
    }

    #[test]
    fn incomplete_release_reports_missing_extra_and_recovery_without_changes() {
        let f = Fixture::seeded(false);
        let p = f.project();
        let plan = plan::calculate(&p).unwrap();
        fs::create_dir_all(f.release()).unwrap();
        let binary = "sample-0.3.0-linux-x86_64";
        for (name, contents) in [
            (binary, "binary"),
            ("build.json", "{}"),
            ("SHA256SUMS", "old"),
        ] {
            fs::write(f.release().join(name), contents).unwrap();
        }
        fs::remove_file(f.temp.path().join("test-key.pem")).unwrap();
        let message = format!(
            "{:#}",
            execute(
                &p,
                |_, _, _, _, _| panic!("must preserve incomplete release"),
                verify_transaction,
            )
            .unwrap_err()
        );
        assert!(message.contains(&format!("Отсутствуют файлы ({}):", plan.files.len() - 2)));
        assert!(message.contains("\n  CHANGELOG.md\n"));
        assert!(message.contains("\n  release.json\n"));
        assert!(message.contains("\n  sample-0.3.0-windows-x86_64.exe\n"));
        assert!(message.contains("Лишние файлы (1):\n  build.json"));
        assert!(message.contains("Найден build.json без release.json"));
        assert!(message.contains(&plan.source_commit));
        assert!(message.find("Причина:").unwrap() < message.find("Как исправить:").unwrap());
        assert!(message.contains("Если выпуск уже опубликован"));
        assert!(message.contains("mv -n"));
        assert!(message.contains("veruna-pack --config 'release.toml' build"));
        assert_eq!(
            fs::read_to_string(f.release().join(binary)).unwrap(),
            "binary"
        );
        assert_eq!(
            fs::read_to_string(f.release().join("build.json")).unwrap(),
            "{}"
        );
        assert_eq!(
            fs::read_to_string(f.release().join("SHA256SUMS")).unwrap(),
            "old"
        );
        assert_eq!(fs::read_dir(f.release()).unwrap().count(), 3);
        assert!(git::tag_commit(&f.root, "v0.3.0").unwrap().is_none());
        assert!(!f.root.join("releases/.conflict-0.3.0-1").exists());
    }

    #[cfg(unix)]
    #[test]
    fn recovery_commands_preserve_copies_and_quote_paths_and_custom_config() {
        use std::os::unix::fs::PermissionsExt;

        let mut f = Fixture::seeded(false);
        let root = f
            .root
            .with_file_name("Копия с 'кавычкой' $(printf expanded)");
        fs::rename(&f.root, &root).unwrap();
        f.root = root;
        let config = "release 'custom' $(printf expanded).toml";
        fs::rename(f.root.join("release.toml"), f.root.join(config)).unwrap();
        f.commit("chore: rename release configuration");
        let p = Project::load(&f.root.join(config), Selection::default()).unwrap();
        let plan = plan::calculate(&p).unwrap();
        fs::create_dir_all(f.release()).unwrap();
        fs::write(f.release().join("keep.txt"), "diagnostics").unwrap();
        let previous = f.root.join("releases/.conflict-0.3.0-1");
        fs::write(&previous, "previous diagnostics").unwrap();
        let symlink = f.root.join("releases/.conflict-0.3.0-2");
        std::os::unix::fs::symlink("missing", &symlink).unwrap();
        let message =
            release_conflict(&p, &plan, &f.release(), anyhow::anyhow!("test")).to_string();
        let commands = message
            .lines()
            .filter(|line| line.starts_with("  "))
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join("\n");
        let stub = f.temp.path().join("veruna-pack");
        fs::write(&stub, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
        let current_path = std::env::var_os("PATH").unwrap_or_default();
        let search_path = std::env::join_paths(
            std::iter::once(f.temp.path().to_path_buf())
                .chain(std::env::split_paths(&current_path)),
        )
        .unwrap();
        let result = std::process::Command::new("sh")
            .env("PATH", search_path)
            .args(["-c", &commands])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            String::from_utf8(result.stdout).unwrap(),
            format!("--config\n{config}\nbuild\n")
        );
        assert!(!f.release().exists());
        assert_eq!(
            fs::read_to_string(f.root.join("releases/.conflict-0.3.0-3/keep.txt")).unwrap(),
            "diagnostics"
        );
        assert_eq!(
            fs::read_to_string(previous).unwrap(),
            "previous diagnostics"
        );
        assert!(
            fs::symlink_metadata(symlink)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn manifest_conflict_reports_every_mismatched_field() {
        let f = Fixture::seeded(false);
        let p = f.project();
        execute(&p, fake_build, verify_transaction).unwrap();
        let path = f.release().join("release.json");
        let mut manifest: artifacts::Manifest =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        manifest.source_commit = "0".repeat(40);
        manifest.config_sha256 = "1".repeat(64);
        manifest.version = "9.9.9".into();
        manifest.previous_tag = None;
        artifacts::write_json(&path, &manifest).unwrap();
        let before = fs::read(&path).unwrap();
        let tag = f.git(&["rev-parse", "v0.3.0"]);
        let message = format!(
            "{:#}",
            execute(
                &p,
                |_, _, _, _, _| panic!("must preserve conflicting release"),
                verify_transaction,
            )
            .unwrap_err()
        );
        assert!(message.contains(&format!(
            "source_commit: ожидается \"{}\"; в выпуске \"{}\"",
            git::head(&f.root).unwrap(),
            manifest.source_commit
        )));
        assert!(message.contains(&format!(
            "config_sha256: ожидается \"{}\"; в выпуске \"{}\"",
            p.fingerprint, manifest.config_sha256
        )));
        assert!(message.contains("version: ожидается \"0.3.0\"; в выпуске \"9.9.9\""));
        assert!(message.contains("previous_tag: ожидается \"v0.2.4\"; в выпуске null"));
        assert_eq!(fs::read(path).unwrap(), before);
        assert_eq!(f.git(&["rev-parse", "v0.3.0"]), tag);
    }

    #[test]
    fn artifact_metadata_conflict_identifies_fields() {
        let f = Fixture::seeded(false);
        let p = f.project();
        execute(&p, fake_build, verify_transaction).unwrap();
        let path = f.release().join("release.json");
        let mut manifest: artifacts::Manifest =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        manifest.artifacts[0].spec.os = "other".into();
        manifest.artifacts[0].spec.roles = vec!["installer".into()];
        artifacts::write_json(&path, &manifest).unwrap();
        let plan = plan::calculate(&p).unwrap();
        let message = format!(
            "{:#}",
            verify_transaction(&p, &plan, &f.release()).unwrap_err()
        );
        assert!(message.contains("sample-0.3.0-linux-x86_64"));
        assert!(message.contains("os: ожидается \"linux\"; в выпуске \"other\""));
        assert!(
            message.contains(
                "roles: ожидается [\"executable\",\"updater\"]; в выпуске [\"installer\"]"
            )
        );
    }

    #[test]
    fn corrupt_release_is_preserved_without_rebuild() {
        let f = Fixture::seeded(false);
        let p = f.project();
        execute(&p, fake_build, verify_transaction).unwrap();
        let file = f.release().join("sample-0.3.0-linux-x86_64");
        let (size, hash) = artifacts::digest(&file).unwrap();
        let tag = f.git(&["rev-parse", "v0.3.0"]);
        for contents in [b"damage".to_vec(), vec![], vec![b'X'; size as usize]] {
            fs::write(&file, &contents).unwrap();
            let (actual_size, actual_hash) = artifacts::digest(&file).unwrap();
            let message = format!(
                "{:#}",
                execute(
                    &p,
                    |_, _, _, _, _| panic!("must preserve corrupt release"),
                    verify_transaction
                )
                .unwrap_err()
            );
            assert!(message.contains("Повреждён файл sample-0.3.0-linux-x86_64"));
            assert!(message.contains(&format!(
                "Размер: ожидается {size} байт; фактически {actual_size} байт"
            )));
            assert!(message.contains(&format!(
                "SHA-256: ожидается {hash}; фактически {actual_hash}"
            )));
            assert_eq!(fs::read(&file).unwrap(), contents);
            assert_eq!(tag, f.git(&["rev-parse", "v0.3.0"]));
        }
    }

    #[test]
    fn source_change_during_build_blocks_publication() {
        let f = Fixture::seeded(false);
        let p = f.project();
        let result = execute(
            &p,
            |project, plan, output, cache, material| {
                assert_ne!(project.root, f.root);
                assert!(!project.root.join(".git").exists());
                fake_build(project, plan, output, cache, material)?;
                f.commit("fix: source changed while building");
                Ok(())
            },
            verify_transaction,
        );
        assert!(format!("{:#}", result.unwrap_err()).contains("изменились во время сборки"));
        assert!(!f.release().exists());
        assert!(git::tag_commit(&f.root, "v0.3.0").unwrap().is_none());
    }

    #[test]
    fn dirty_sources_stop_before_keys_and_compilers() {
        let f = Fixture::seeded(false);
        let p = f.project();
        fs::write(f.root.join("untracked"), "do not omit me").unwrap();
        fs::remove_file(f.temp.path().join("test-key.pem")).unwrap();
        let called = Cell::new(false);
        assert!(
            execute(
                &p,
                |_, _, _, _, _| {
                    called.set(true);
                    Ok(())
                },
                verify_transaction
            )
            .is_err()
        );
        assert!(!called.get());
        assert!(!f.release().exists());
    }

    #[test]
    fn running_older_cli_keeps_its_repository_lock() -> Result<()> {
        let f = Fixture::seeded(false);
        let mut p = f.project();
        let legacy = open_lock(&git::common_dir(&f.root)?.join("veruna-pack.lock"))?;
        legacy.try_lock()?;
        assert!(
            build(&mut p, true, None, false)
                .unwrap_err()
                .to_string()
                .contains("предыдущей версии")
        );
        legacy.unlock()?;
        execute(
            &p,
            |project, plan, output, cache, key| {
                assert!(matches!(legacy.try_lock(), Err(TryLockError::WouldBlock)));
                fake_build(project, plan, output, cache, key)
            },
            verify_transaction,
        )?;
        legacy.try_lock()?;
        Ok(())
    }

    #[test]
    fn exclusive_publication_preserves_even_empty_existing_directory() {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("source");
        let destination = work.path().join("destination");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("file"), "content").unwrap();
        fs::create_dir(&destination).unwrap();
        assert!(publish(&source, &destination).is_err());
        assert!(source.join("file").is_file());
        assert!(!destination.join("file").exists());
    }
}
