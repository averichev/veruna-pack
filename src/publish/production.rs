//! Single-use approval applies to the exact local bytes and the observed public baseline.
use super::{Bundle, Mode, Policy, http, public};
use crate::{
    config::Project,
    git,
    native::{
        Delivery,
        production::{read_report, save},
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{env, fs::File, path::Path};
use ureq::Agent;

pub(super) fn environment() -> Result<()> {
    ensure!(
        env::var_os("VERUNA_STAGING_ORIGIN").is_none(),
        "Отделите окружение production от стенда"
    );
    Ok(())
}

fn confirmed(mode: &Mode, version: &str, digest: &str) -> Result<bool> {
    match mode {
        Mode::Production {
            version: v,
            digest: d,
        } => {
            ensure!(
                v == version,
                "--confirm-version не совпадает с версией плана"
            );
            ensure!(
                d == digest,
                "--confirm-sha256 не совпадает с SHA-256 файла SHA256SUMS"
            );
            Ok(true)
        }
        Mode::CheckOnly | Mode::Remote => Ok(false),
        _ => bail!("Нельзя отправить production в режиме стенда"),
    }
}

fn existing(path: &Path) -> Result<Option<Value>> {
    if path.try_exists()? {
        Ok(Some(read_report(path)?))
    } else {
        Ok(None)
    }
}

fn baseline(path: &Path, current: &Value, send: bool) -> Result<()> {
    match existing(path)? {
        None if !send => save(path, current, false),
        None => bail!("До согласования комплекта выполните --check-remote"),
        Some(previous) => {
            ensure!(
                previous == *current,
                "Состояние Releases изменилось после проверки. Требуется повторное согласование"
            );
            Ok(())
        }
    }
}

// These are operator-controlled records from clean VMs, never input from the application bundle.
pub(super) fn acceptance(root: &Path) -> Result<()> {
    let mut staging = None;
    for (name, platform) in [("macos", "darwin"), ("windows", "win32")] {
        let doc = read_report(&root.join(format!("staging-{name}.json")))?;
        let pid = doc["pid"].as_u64().unwrap_or_default();
        let old = doc["after"].as_u64().unwrap_or_default();
        let v = crate::config::stable_version(doc["version"].as_str().unwrap_or_default())?;
        let commit = doc["source_commit"].as_str().unwrap_or_default();
        let release = (v, commit.to_owned(), doc["config_sha256"].clone());
        ensure!(
            pid > 0
                && old > 0
                && pid != old
                && doc["platform"] == platform
                && doc["delivery"] == "staging"
                && matches!(commit.len(), 40 | 64)
                && commit.bytes().all(|b| b.is_ascii_hexdigit())
                && ["sha256", "config_sha256", "package_sha256"]
                    .iter()
                    .all(|key| {
                        doc[key].as_str().is_some_and(|s| {
                            s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                    })
                && doc["path"].as_str().is_some_and(|s| !s.is_empty())
                && staging.as_ref().is_none_or(|a| a == &release),
            "Нет подтверждения перезапуска на стенде {name}"
        );
        staging = Some(release);
    }
    Ok(())
}

fn record(bundle: &Bundle, status: &str, receipt: &Value) -> Value {
    json!({"status":status,"slug":bundle.slug,"origin":bundle.origin,"version":bundle.release.version,
        "digest":bundle.digest,"source_commit":bundle.plan.source_commit,"receipt":receipt})
}

fn same_receipt(previous: &Value, next: &http::Receipt) -> Result<()> {
    if !previous.is_null() {
        ensure!(
            next.http_status == 200
                && previous["release_id"] == next.release_id
                && previous["published_at"] == next.published_at,
            "Не совпадают ID или время повторной публикации"
        );
    }
    Ok(())
}

pub(super) fn run(
    project: &Project,
    bundle: &Bundle,
    mode: Mode,
    agent: &Agent,
    json_output: bool,
) -> Result<()> {
    ensure!(
        bundle.plan.delivery == Some(Delivery::Production) && !bundle.plan.test_only,
        "Для --production нужен новый комплект с delivery=production"
    );
    environment()?;
    let policy = Policy::load(project)?;
    let publisher = Publisher {
        root: &policy.root,
        origin: &policy.origin,
        agent,
        json_output,
    };
    dispatch(project, bundle, mode, publisher, || {
        acceptance(&policy.root)?;
        policy.mac_proof(project, &bundle.plan, bundle.dir.path(), &bundle.digest)?;
        policy.windows_proof(project, &bundle.plan, bundle.dir.path(), &bundle.digest)?;
        policy.audit_mac(project, &bundle.plan, bundle.dir.path())
    })
}

pub(super) struct Publisher<'a> {
    pub root: &'a Path,
    pub origin: &'a str,
    pub agent: &'a Agent,
    pub json_output: bool,
}

// The loopback harness exercises the exact same journal, locks, remote reads and
// single POST, substituting only the operator's OS-specific attestations.
pub(super) fn dispatch(
    project: &Project,
    bundle: &Bundle,
    mode: Mode,
    publisher: Publisher<'_>,
    authorize: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let Publisher {
        root,
        origin,
        agent,
        json_output,
    } = publisher;
    ensure!(
        bundle.origin.as_deref() == Some(origin),
        "Адрес издателя отличается от сборки"
    );
    let send = confirmed(&mode, &bundle.release.version, &bundle.digest)?;
    bundle.validate_release()?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("publish.lock"))?;
    lock.try_lock()
        .context("Уже выполняется публикация или проверка")?;
    let before = root.join(format!("{}.before.json", bundle.digest));
    let receipt_path = root.join(format!("{}.receipt.json", bundle.digest));
    let state = root.join(format!(
        "{}-{}.status.json",
        bundle.slug, bundle.release.version
    ));
    let prior = existing(&state)?.unwrap_or(Value::Null);
    ensure!(
        prior.is_null() || prior["digest"] == bundle.digest,
        "Для этой версии уже предпринималась отправка другого комплекта"
    );
    let first = existing(&receipt_path)?;
    if let Some(first) = &first {
        ensure!(
            prior["receipt"].is_null() || prior["receipt"] == *first,
            "Квитанции не совпадают"
        );
    }
    let known = first.as_ref().unwrap_or(&prior["receipt"]);
    if send {
        ensure!(prior["status"] != "conflict", "Выпуск остановлен после 409");
        git::clean(project)?;
        ensure!(
            git::tag_commit(&project.root, bundle.plan.tag.as_deref().unwrap())?.as_deref()
                == Some(&bundle.plan.source_commit),
            "Нужен локальный тег сборки на исходном коммите"
        );
    }
    let report = public::inspect(agent, project, bundle, known["published_at"].as_u64())?;
    let snapshot = root.join(format!("{}.remote.json", bundle.digest));
    if report["state"] == "published" || report["state"] == "historical" {
        save(&snapshot, &report, true)?;
        if report["state"] == "published" && prior["status"] != "conflict" {
            save(&state, &record(bundle, "public_verified", known), true)?;
        }
        println!("{report}");
        ensure!(
            report["state"] == "published",
            "Выпуск найден и проверен в истории, сейчас доступна другая версия. POST запрещён"
        );
        return Ok(());
    }
    ensure!(
        !matches!(mode, Mode::CheckOnly)
            && known.is_null()
            && prior["status"] != "public_verified"
            && !snapshot.try_exists()?,
        "Опубликованная версия не подтверждена. Повторите только --check-remote"
    );
    baseline(&before, &report, send)?;
    if !send {
        println!("{report}");
        return Ok(());
    }

    authorize()?;
    ensure!(
        env::var_os("RELEASES_TOKEN").is_some(),
        "Не задан RELEASES_TOKEN"
    );
    // Run the expensive OS checks before the final GET. Never infer consent from a token.
    let last = public::inspect(agent, project, bundle, None)?;
    baseline(&before, &last, true)?;
    save(&state, &record(bundle, "unknown", known), true)?;
    let receipt = match http::post(agent, origin, bundle) {
        Ok(value) => value,
        Err(error) => {
            if let Some(http::Rejected(status)) = error.downcast_ref::<http::Rejected>() {
                let reason = match status {
                    409 => "conflict",
                    408 | 500..=599 => "unknown",
                    _ => "rejected",
                };
                save(&state, &record(bundle, reason, known), true)?;
            }
            return Err(error);
        }
    };
    let pending = record(bundle, "published_unverified", &json!(receipt));
    if let Err(e) = save(&state, &pending, true) {
        println!("{pending}");
        return Err(
            e.context("POST принят, ошибка записи квитанции. Повторите только --check-remote")
        );
    }
    let verified = (|| -> Result<()> {
        if let Some(previous) = existing(&receipt_path)? {
            same_receipt(&previous, &receipt)?;
        } else {
            save(&receipt_path, &json!(receipt), false)?;
        }
        let after = public::inspect(agent, project, bundle, Some(receipt.published_at))?;
        ensure!(
            after["state"] == "published",
            "Текущая версия не подтверждена"
        );
        save(&snapshot, &after, true)?;
        Ok(())
    })();
    let result = if verified.is_ok() {
        record(bundle, "public_verified", &json!(receipt))
    } else {
        pending
    };
    if !json_output {
        eprintln!("Квитанция Releases сохранена вне каталога выпуска");
    }
    println!("{result}");
    verified.context("Опубликовано, проверка не пройдена. Повторите только --check-remote")?;
    save(&state, &result, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_consent_and_no_silent_reapproval() -> Result<()> {
        let mode = Mode::Production {
            version: "0.2.1".into(),
            digest: "a".repeat(64),
        };
        assert!(confirmed(&mode, "0.2.1", &"a".repeat(64))?);
        assert!(confirmed(&mode, "0.2.2", &"a".repeat(64)).is_err());
        assert!(confirmed(&mode, "0.2.1", &"b".repeat(64)).is_err());
        assert!(confirmed(&Mode::Staging, "0.2.1", &"a".repeat(64)).is_err());
        assert!(!confirmed(&Mode::Remote, "0.2.1", "")?);
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("before.json");
        let before = json!({"current":{"version":"0.2.0"}});
        assert!(baseline(&path, &before, true).is_err());
        baseline(&path, &before, false)?;
        baseline(&path, &before, true)?;
        for send in [true, false] {
            assert!(baseline(&path, &json!({"current":{"version":"0.2.1"}}), send).is_err());
        }
        assert_eq!(read_report(&path)?, before);
        Ok(())
    }

    #[test]
    fn both_live_restarts_are_required() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut report = json!({"version":"0.2.1","pid":129,"after":128,"sha256":"9".repeat(64),
            "delivery":"staging","source_commit":"d".repeat(40),
            "config_sha256":"a".repeat(64),"package_sha256":"b".repeat(64),
            "path":"/Applications/App","platform":"darwin"});
        save(&tmp.path().join("staging-macos.json"), &report, false)?;
        assert!(acceptance(tmp.path()).is_err());
        let path = tmp.path().join("staging-windows.json");
        report["platform"] = json!("win32");
        save(&path, &report, false)?;
        acceptance(tmp.path())?;
        for (field, val) in [
            ("after", json!(129)),
            ("platform", json!("darwin")),
            ("version", json!("0.2.0")),
            ("sha256", json!("")),
            ("source_commit", json!("e".repeat(40))),
            ("config_sha256", json!("e".repeat(64))),
            ("delivery", json!("production")),
        ] {
            let mut bad = report.clone();
            bad[field] = val;
            save(&path, &bad, true)?;
            assert!(acceptance(tmp.path()).is_err());
        }
        Ok(())
    }

    #[test]
    fn safe_notes_and_replay_receipt() -> Result<()> {
        use crate::plan::check_notes;
        check_notes("## 0.2.1\nИсправлено переключение раскладки")?;
        for text in [
            "https://build.internal/123",
            "Bearer value",
            "-----BEGIN PRIVATE KEY-----",
            "RELEASES_TOKEN=secret",
        ] {
            assert!(check_notes(text).is_err());
        }
        let prior =
            json!({"version":"0.2.1","release_id":"aaa","published_at":1,"status":"published"});
        let mut receipt: http::Receipt = serde_json::from_value(prior.clone())?;
        receipt.http_status = 200;
        same_receipt(&prior, &receipt)?;
        receipt.published_at = 2;
        assert!(same_receipt(&prior, &receipt).is_err());
        receipt.published_at = 1;
        receipt.release_id = "other".into();
        assert!(same_receipt(&prior, &receipt).is_err());
        Ok(())
    }
}
