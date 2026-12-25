use super::*;
use crate::{config::Profile, plan, test_support::Fixture};

fn config() -> String {
    include_str!("../../examples/fyva.release.toml")
        .replace("release/identity.json", "identity.json")
}

pub(super) fn fixture(seed: &str) -> Fixture {
    let f = Fixture::new(seed, false);
    fs::write(f.root.join("run.sh"), "#!/bin/sh\nexit 1\n").unwrap();
    fs::write(f.root.join("release.toml"), config()).unwrap();
    f.commit("chore: test configuration");
    f
}

#[test]
fn explicit_profile_only_and_safe_names() -> Result<()> {
    let f = fixture("0.2.0");
    let file = f.root.join("release.toml");
    let settings = config();
    for (from, to) in [
        ("profile = \"native-desktop\"", ""),
        ("native-desktop", "standalone"),
        ("stage_script", "stage"),
        ("pack_id = \"Fyva\"", ""),
        ("pack_id = \"Fyva\"", "pack_id = \"../Fyva\""),
        ("Fyva.app", "Fyva/Bad.app"),
        ("local.fyva.Fyva", "invalid id"),
        ("run.sh", "../script"),
        ("run.sh", "/tmp/script"),
        ("identity.json", "../identity.json"),
        ("fyva.exe", "C:\\\\bad.exe"),
        ("fyva.exe", "Squirrel.exe"),
        ("fyva.exe", "cOn.exe"),
        ("fyva.exe", "LPT1.app.exe"),
        ("win-x64", "osx-universal"),
        ("win-x64", "WIN-x64"),
        ("windows", "linux"),
        ("universal", "aarch64"),
        ("[native]", "[native]\nversion = \"1.1.1\""),
    ] {
        fs::write(&file, settings.replacen(from, to, 1))?;
        let error = f.discover().expect_err(from);
        assert!(!format!("{error:#}").contains("src/main.rs"));
    }
    fs::write(&file, settings.replace("stage_script", "typo"))?;
    let error = format!("{:#}", f.discover().unwrap_err());
    assert!(
        error.contains("typo") && error.contains("stage_script"),
        "{error}"
    );
    for table in ["frontend", "tauri", "bundle", "rust"] {
        fs::write(&file, format!("{settings}\n[{table}]\n"))?;
        assert!(f.discover().is_err(), "{table}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("run.sh", f.root.join("link"))?;
        fs::write(&file, settings.replace("run.sh", "link"))?;
        assert!(f.discover().is_err());
    }
    Ok(())
}

#[test]
fn windows_icon_is_an_optional_source_file() -> Result<()> {
    let f = fixture("0.2.0");
    let settings = f.root.join("release.toml");
    let write = |path: &str| {
        fs::write(
            &settings,
            config().replace(
                "[native.windows]",
                &format!("[native.windows]\nicon = '{path}'"),
            ),
        )
    };
    let original = f.discover()?;
    for path in ["../logo.ico", "/logo.ico", "run.sh", "missing.ico"] {
        write(path)?;
        assert!(format!("{:#}", f.discover().unwrap_err()).contains("native.windows.icon"));
    }
    let file = f.root.join("logo.ico");
    fs::write(&file, b"fixture")?;
    write("logo.ico")?;
    assert_ne!(original.fingerprint, f.discover()?.fingerprint);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&file, f.root.join("link.ico"))?;
        write("link.ico")?;
        assert!(f.discover().is_err());
    }
    Ok(())
}

#[test]
fn native_version_limits_apply_after_bump_and_to_tags() -> Result<()> {
    let f = fixture("1.2.65534");
    let p = f.discover()?;
    let empty = plan::calculate(&p)?;
    assert!(empty.version.is_none() && empty.files.is_empty() && empty.release_dir.is_none());
    f.commit("fix: last patch");
    let plan = plan::calculate(&p)?;
    assert_eq!(plan.version.unwrap().to_string(), "1.2.65535");
    f.base("v1.2.65535");
    f.commit("fix: overflow");
    assert!(
        plan::calculate(&p)
            .unwrap_err()
            .to_string()
            .contains("65535")
    );
    f.base("v65536.0.0");
    assert!(
        plan::calculate(&p)
            .unwrap_err()
            .to_string()
            .contains("65535")
    );
    Ok(())
}

#[test]
fn one_target_and_universal_mapping() -> Result<()> {
    let f = fixture("0.2.0");
    f.commit("feat: native desktop");
    let p = f.discover()?;
    let mac = &p.config.targets[0];
    assert_eq!(mac.rust(&p.config), "universal-apple-darwin");
    assert_eq!(mac.update_targets(&p.config.profile), ["darwin-universal"]);
    assert_eq!(
        mac.update_targets(&Profile::Tauri),
        ["darwin-aarch64", "darwin-x86_64"]
    );
    assert_eq!(
        p.config.targets[1].rust(&p.config),
        "x86_64-pc-windows-msvc"
    );
    for os in ["macos", "windows"] {
        let mut c = p.config.clone();
        c.targets.retain(|t| t.os == os);
        if os == "macos" {
            c.native.as_mut().unwrap().windows = None;
        } else {
            c.native.as_mut().unwrap().macos = None;
            fs::remove_file(f.root.join("run.sh"))?;
        }
        fs::write(f.root.join("release.toml"), toml::to_string(&c)?)?;
        let mut project = f.discover()?;
        project.select_platform(os)?;
        let plan = plan::calculate(&project)?;
        assert_eq!(plan.files.len(), 6);
        assert_eq!(plan.release_dir.unwrap(), Path::new("releases/0.3.0"));
        assert!(project.select_platform("linux").is_err());
    }
    Ok(())
}

#[test]
fn pinned_identity_and_configuration_affect_the_snapshot() -> Result<()> {
    let f = fixture("0.2.0");
    let project = f.discover()?;
    let file = f.root.join("identity.json");
    let mut identity = project.identity.clone();
    identity["product_id"] = "ec08b95c-a062-4d85-b309-8a7a3d138391".into();
    artifacts::write_json(&file, &identity)?;
    assert_ne!(project.fingerprint, f.discover()?.fingerprint);
    identity["updates"]["public_key"]["x"] = "malformed".into();
    artifacts::write_json(&file, &identity)?;
    assert!(f.discover().is_err());
    artifacts::write_json(&file, &project.identity)?;
    fs::write(
        f.root.join("release.toml"),
        config().replace("win-x64", "win-beta"),
    )?;
    assert_ne!(project.fingerprint, f.discover()?.fingerprint);
    Ok(())
}
