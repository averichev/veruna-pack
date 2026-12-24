use super::{public::Catalog, *};
use crate::{
    git,
    selection::{self, Selection},
};
use dialoguer::{Confirm, Input};
use ureq::Agent;

pub fn together(project: &Project, mode: Mode, json: bool) -> Result<()> {
    ensure!(
        matches!(
            mode,
            Mode::Preview | Mode::Remote | Mode::CheckOnly | Mode::Wizard
        ),
        "Две локальные сборки можно отправлять только через мастер"
    );
    ensure!(
        !matches!(mode, Mode::Wizard) || Selection::interactive(),
        "Мастер публикации требует терминал вне CI. Для проверки используйте publish --together --dry-run"
    );
    let bundle = Bundle::pair(project)?;
    if !matches!(mode, Mode::Wizard) {
        return check(project, &bundle, mode, json);
    }
    let agent = http::agent(ureq::tls::TlsConfig::default());
    let origin = bundle.origin.as_deref().context("Нет адреса Релизов")?;
    let remote = Catalog::read(&agent, origin, &bundle.slug, None)?;
    print_remote(&remote);
    publish(project, &bundle, &agent, &remote)
}

fn print_remote(catalog: &Catalog) {
    if catalog.versions.is_empty() {
        println!("Опубликованных версий пока нет.");
    } else {
        println!(
            "Последние версии в Релизах · {}",
            catalog
                .versions
                .iter()
                .take(5)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
        for (target, version) in &catalog.latest {
            println!("  {} · {version}", target.escape_debug());
        }
    }
}

fn print_local(local: &[local::Candidate]) {
    println!("Локальные сборки");
    if local.is_empty() {
        println!("  В releases/ нет комплектов этого приложения. Выполните veruna-pack build.");
    }
    for item in local {
        println!(
            "  {} · {}",
            item.label(),
            item.reason.as_deref().unwrap_or("к проверке")
        );
    }
}

enum Choice {
    Directory(std::path::PathBuf),
    Together(semver::Version),
}

fn choose(project: &Project, local: &[local::Candidate]) -> Result<Option<Choice>> {
    let choices: Vec<_> = local.iter().filter(|item| item.reason.is_none()).collect();
    if choices.is_empty() {
        println!("Нет новых комплектов для отправки.");
        return Ok(None);
    }
    let mut labels = Vec::new();
    let mut options = Vec::new();
    if project.platform.is_none()
        && project.config.native.as_ref().and_then(|n| n.delivery) == Some(Delivery::Production)
        && let Some(mac) = choices
            .iter()
            .find(|item| item.targets == ["darwin-universal"])
        && choices
            .iter()
            .any(|item| item.targets == ["windows-x86_64"] && item.version == mac.version)
    {
        labels.push(format!("{} · macOS и Windows одним выпуском", mac.version));
        options.push(Choice::Together(mac.version.clone()));
    }
    for item in choices {
        labels.push(item.label());
        options.push(Choice::Directory(project.root.join(&item.directory)));
    }
    labels.push("Завершить без отправки".into());
    let index = selection::prompt("Какой комплект проверить и опубликовать?", &labels, 0)?;
    Ok(options.into_iter().nth(index))
}

pub(super) fn run(
    project: &Project,
    directory: Option<&Path>,
    mode: Mode,
    json: bool,
    mut endpoint: Option<Endpoint>,
) -> Result<()> {
    let wizard = matches!(mode, Mode::Wizard);
    let mut local = if directory.is_none() {
        local::scan(project)?
    } else {
        vec![]
    };
    if matches!(mode, Mode::Preview) {
        if json {
            println!(
                "{}",
                json!({"application":project.config.slug,
                "manifest_url":endpoint.as_ref().map(Endpoint::manifest), "local":local})
            );
        } else {
            print_local(&local);
        }
        return Ok(());
    }
    ensure!(
        !wizard || Selection::interactive(),
        "Мастер публикации требует терминал вне CI. Для просмотра используйте publish --dry-run или publish --check-remote --json"
    );
    if wizard && endpoint.is_none() && project.config.profile != Profile::NativeDesktop {
        let url: String = Input::new()
            .with_prompt("Адрес манифеста приложения в Релизах")
            .default(format!(
                "{}/{}/manifest.json",
                staging::PRODUCTION,
                project.config.slug
            ))
            .interact_text()?;
        endpoint = Endpoint::resolve(project, Some(&url))?;
    }
    let Some(endpoint) = endpoint else {
        if !json {
            print_local(&local);
        }
        anyhow::bail!(if project.config.profile == Profile::NativeDesktop {
            "Для локального тестового профиля нет адреса Релизов. Нужна сборка с native.delivery"
        } else {
            "Задайте --manifest-url https://сервер/приложение/manifest.json"
        });
    };
    if !json {
        println!("{} · {}", project.config.slug, endpoint.manifest());
    }
    let agent = http::agent(ureq::tls::TlsConfig::default());
    let remote =
        Catalog::read(&agent, &endpoint.origin, &endpoint.slug, None).inspect_err(|_| {
            if !json && directory.is_none() {
                print_local(&local)
            }
        })?;
    for item in &mut local {
        item.compare(&remote);
    }
    if json {
        println!(
            "{}",
            json!({"application":project.config.slug, "slug":endpoint.slug,
            "manifest_url":endpoint.manifest(), "remote":remote, "local":local})
        );
        return Ok(());
    }
    print_remote(&remote);
    if directory.is_none() {
        print_local(&local);
    }
    if !wizard {
        return Ok(());
    }
    let path = match directory {
        Some(dir) => dir.to_path_buf(),
        None => match choose(project, &local)? {
            Some(Choice::Directory(path)) => path,
            Some(Choice::Together(version)) => {
                let bundle = Bundle::pair(project)?;
                ensure!(
                    bundle.plan.version.as_ref() == Some(&version),
                    "План выпуска изменился. Повторите выбор."
                );
                return publish(project, &bundle, &agent, &remote);
            }
            None => return Ok(()),
        },
    };
    let mut selected = project.clone();
    if selected.platform.is_none() {
        selected.select_release_directory(&path)?;
    }
    println!("Проверяю состав, подписи и контрольные суммы…");
    let bundle = Bundle::prepare(&selected, &path, Some(&endpoint))?;
    publish(&selected, &bundle, &agent, &remote)
}

fn summary(bundle: &Bundle) {
    println!(
        "\n{} {} · {}",
        bundle.slug,
        bundle.release.version,
        bundle.plan.platforms.join(", ")
    );
    println!(
        "Коммит {}\nSHA-256 файла SHA256SUMS · {}",
        bundle.plan.source_commit, bundle.digest
    );
    println!("\n{}", bundle.release.notes);
    for a in &bundle.release.artifacts {
        let size = if a.size_bytes < 1_000_000 {
            format!("{} Б", a.size_bytes)
        } else {
            format!("{:.2} МБ", a.size_bytes as f64 / 1_000_000.0)
        };
        println!(
            "  {} · {} · {} · {size}",
            a.target, a.distribution_role, a.filename
        );
    }
    for part in bundle.release.parts() {
        if part.filename.ends_with(".sig") || part.filename.ends_with(".jws") {
            println!("  Подпись · {}", part.filename);
        }
    }
    if bundle.plan.publication_blocked {
        let checks = if bundle.plan.is_local_pair() {
            "Developer ID, нотариализация и Authenticode"
        } else if bundle.plan.local_windows() {
            "Authenticode"
        } else {
            "Developer ID и нотариализация"
        };
        println!(
            "\nЛокальная сборка без тега. Подписи обновлений JWS проверены.\nМастер не проверяет системные подписи ({checks})."
        );
    }
}

fn authorize(project: &Project, bundle: &Bundle) -> Result<()> {
    bundle.validate_release()?;
    ensure!(bundle.origin.is_some(), "Нет адреса манифеста Релизов");
    if bundle.plan.delivery == Some(Delivery::Staging) {
        return bundle.eligible();
    }
    production::environment()?;
    ensure!(
        !bundle.plan.test_only,
        "Тестовый комплект нельзя публиковать"
    );
    if bundle.plan.publication_blocked {
        ensure!(
            bundle.plan.is_local_pair() == project.platform.is_none()
                && bundle.release.artifacts.len() == 3 * project.targets().len()
                && bundle.plan.delivery == Some(Delivery::Production)
                && bundle.origin.as_deref() == Some(staging::PRODUCTION)
                && bundle.plan.tag.is_none(),
            "Неверная локальная сборка native-desktop"
        );
    } else {
        let tag = bundle.plan.tag.as_deref().context("Нет тега выпуска")?;
        ensure!(
            git::tag_commit(&project.root, tag)?.as_deref() == Some(&bundle.plan.source_commit),
            "Нужен локальный тег {tag} на коммите сборки"
        );
    }
    Ok(())
}

pub(super) fn check(project: &Project, bundle: &Bundle, mode: Mode, json: bool) -> Result<()> {
    bundle.validate_release()?;
    let reason = authorize(project, bundle).err().map(|e| e.to_string());
    let mut report = json!({"application":project.config.slug,"slug":bundle.slug,
        "origin":bundle.origin,"version":bundle.release.version,"digest":bundle.digest,
        "platforms":bundle.plan.platforms,"source_commit":bundle.plan.source_commit,
        "delivery":bundle.plan.delivery,"config_sha256":project.fingerprint,
        "manifest_url":bundle.origin.as_ref().map(|origin| format!("{origin}/{}/manifest.json",bundle.slug)),
        "requires_wizard":true,"can_publish":reason.is_none(),"reason":reason,
        "release":bundle.release,"parts":bundle.release.parts()});
    if matches!(mode, Mode::Preview) {
        if json {
            println!("{report}");
        } else {
            summary(bundle);
            if let Some(reason) = reason {
                println!("Отправка недоступна. {reason}");
            } else if bundle.plan.is_local_pair() {
                println!("Для совместной отправки запустите veruna-pack publish --together");
            } else {
                println!("Для отправки запустите veruna-pack publish");
            }
        }
        return Ok(());
    }
    let agent = http::agent(ureq::tls::TlsConfig::default());
    let origin = bundle
        .origin
        .as_deref()
        .context("Задайте адрес манифеста через --manifest-url")?;
    let remote = Catalog::read(&agent, origin, &bundle.slug, Some(&bundle.release.version))?;
    let version = bundle.plan.version.as_ref().unwrap();
    let found = remote.versions.contains(version);
    let state = if found {
        remote.verify(&agent, bundle, None)?;
        if remote.is_current(bundle) {
            "published"
        } else {
            "historical"
        }
    } else {
        remote.allow(bundle)?;
        if remote.latest.is_empty() {
            "first"
        } else {
            "upgrade"
        }
    };
    if json {
        report["state"] = json!(state);
        report["remote"] = json!(remote);
        report["public_verified"] = json!(found);
        report["can_publish"] = json!(!found && reason.is_none());
        println!("{report}");
    } else {
        print_remote(&remote);
        if found {
            println!("Файлы версии {version} в Релизах проверены.");
        } else {
            println!("Версия {version} свободна.");
        }
    }
    ensure!(
        found || !matches!(mode, Mode::CheckOnly),
        "Выпуск не найден"
    );
    Ok(())
}

fn confirm(project: &Project, bundle: &Bundle) -> Result<bool> {
    let origin = bundle.origin.as_deref().context("Нет адреса")?;
    let version = &bundle.release.version;
    if project.platform.is_some() {
        println!(
            "Только {}. Добавить другую платформу к версии {version} через API позже нельзя.",
            bundle.plan.platforms.join(", ")
        );
    }
    let destination = format!("{origin}/{}", bundle.slug);
    if !Confirm::new()
        .with_prompt(format!("Опубликовать {version} на {destination}?"))
        .default(false)
        .interact()?
    {
        return Ok(false);
    }
    let expected = if bundle.plan.delivery == Some(Delivery::Production)
        && !bundle.plan.publication_blocked
    {
        format!("{version} {}", bundle.digest)
    } else if project.config.profile != Profile::NativeDesktop && origin != staging::PRODUCTION {
        format!("{destination} {version}")
    } else {
        format!("{} {version}", bundle.plan.platforms.join(","))
    };
    let typed: String = Input::new()
        .with_prompt(format!("Для подтверждения введите «{expected}»"))
        .allow_empty(true)
        .interact_text()?;
    Ok(typed == expected)
}

fn publish(project: &Project, bundle: &Bundle, agent: &Agent, remote: &Catalog) -> Result<()> {
    authorize(project, bundle)?;
    remote.allow(bundle)?;
    summary(bundle);
    let production =
        bundle.plan.delivery == Some(Delivery::Production) && !bundle.plan.publication_blocked;
    if production {
        // Preserve the publisher's independent policy, journal, proofs and exact approval.
        production::run(project, bundle, Mode::Remote, agent, false)?;
    }
    if !confirm(project, bundle)? {
        println!("Публикация отменена. Файлы не отправлены.");
        return Ok(());
    }
    if production {
        return production::run(
            project,
            bundle,
            Mode::Production {
                version: bundle.release.version.clone(),
                digest: bundle.digest.clone(),
            },
            agent,
            false,
        );
    }
    let token = http::token(true)?;
    let origin = bundle.origin.as_deref().unwrap();
    let latest = Catalog::read(agent, origin, &bundle.slug, None)?;
    ensure!(
        &latest == remote,
        "После выбора изменилось состояние Релизов. Повторите проверку"
    );
    let current = project.reload_at(project.root.clone())?;
    let paired = bundle.plan.is_local_pair();
    let current_plan = if paired {
        plan::local_pair(&current)?
    } else {
        plan::calculate(&current)?
    };
    ensure!(
        current.fingerprint == project.fingerprint && current_plan == bundle.plan,
        "После выбора изменился проект или план выпуска. Повторите проверку"
    );
    authorize(&current, bundle)?;
    let receipt = http::post_with_token(agent, origin, bundle, token)?;
    println!(
        "Релизы приняли выпуск. {}",
        serde_json::to_string(&receipt)?
    );
    public::check(agent, origin, bundle, Some(receipt.published_at)).context(if paired {
        "POST принят, но чтение не подтверждено. Повторите только publish --together --check-only"
    } else {
        "POST принят, но чтение не подтверждено. Повторите только publish <каталог> --check-only"
    })?;
    println!(
        "Опубликована и проверена версия {} · {origin}/{}",
        bundle.release.version, bundle.slug
    );
    Ok(())
}
