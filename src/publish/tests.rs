use super::*;
use crate::{selection::Selection, test_support::Fixture};

fn project() -> Fixture {
    let f = Fixture::new("0.2.0", false);
    fs::write(f.root.join("run.sh"), "").unwrap();
    fs::create_dir(f.root.join("release")).unwrap();
    fs::write(
        f.root.join("release/updates.toml"),
        "origin='https://STAGE.internal:443/'",
    )
    .unwrap();
    fs::write(
        f.root.join("release.toml"),
        include_str!("../../examples/fyva.release.toml")
            .replace("release/identity.json", "identity.json")
            .replace("[native]", "[native]\ndelivery='staging'"),
    )
    .unwrap();
    f.commit("fix: test");
    f
}

#[test]
fn publish_is_opt_in_and_modes_are_exclusive() {
    use clap::Parser;
    let cli = crate::Cli::try_parse_from(["vp", "publish", "directory"]).unwrap();
    assert!(matches!(
        cli.command,
        crate::Action::Publish {
            staging: false,
            check_only: false,
            ..
        }
    ));
    for args in [
        vec!["vp", "publish"],
        vec!["vp", "publish", "--check-remote", "--json"],
        vec!["vp", "publish", "directory", "--wizard"],
        vec!["vp", "publish", "--together", "--dry-run", "--json"],
        vec!["vp", "publish", "--together", "--check-only"],
    ] {
        assert!(crate::Cli::try_parse_from(args).is_ok());
    }
    for flag in ["--staging", "--production", "--check-only"] {
        assert!(crate::Cli::try_parse_from(["vp", "publish", flag]).is_err());
    }
    for flag in ["--staging", "--production", "directory"] {
        assert!(crate::Cli::try_parse_from(["vp", "publish", "--together", flag]).is_err());
    }
    for (a, b) in [
        ("--wizard", "--json"),
        ("--wizard", "--dry-run"),
        ("--wizard", "--staging"),
        ("--wizard", "--check-remote"),
        ("--staging", "--dry-run"),
        ("--staging", "--check-only"),
        ("--dry-run", "--check-only"),
        ("--check-remote", "--staging"),
        ("--check-remote", "--dry-run"),
    ] {
        assert!(crate::Cli::try_parse_from(["vp", "publish", "directory", a, b]).is_err());
    }
    let args = [
        "vp",
        "publish",
        "directory",
        "--production",
        "--confirm-version",
        "0.2.1",
        "--confirm-sha256",
        "digest",
    ];
    assert!(crate::Cli::try_parse_from(args).is_ok());
    for other in [
        "--staging",
        "--dry-run",
        "--check-remote",
        "--check-only",
        "--force",
    ] {
        assert!(crate::Cli::try_parse_from(args.into_iter().chain([other])).is_err());
    }
    for n in [4, 6] {
        assert!(crate::Cli::try_parse_from(&args[..n]).is_err());
    }
    assert!(crate::Cli::try_parse_from(args[..3].iter().chain(&args[4..])).is_err());
}

#[test]
fn production_requires_pinned_origin_and_three_committed_blobs() -> Result<()> {
    let f = project();
    let old = f.discover()?;
    let path = f.root.join("release.toml");
    fs::write(
        &path,
        fs::read_to_string(&path)?.replace("'staging'", "'production'"),
    )?;
    assert!(f.discover().is_err());
    let updates = f.root.join("release/updates.toml");
    for suffix in ["/other", "?q=1", "#frag", ":1234", "@other.test", ".test"] {
        fs::write(
            &updates,
            format!("origin='{}{suffix}'", staging::PRODUCTION),
        )?;
        assert!(f.discover().is_err());
    }
    fs::write(&updates, format!("origin='{}'", staging::PRODUCTION))?;
    f.commit("fix: production");
    let p = f.discover()?;
    let plan = plan::calculate(&p)?;
    assert_eq!(plan.delivery, Some(Delivery::Production));
    assert!(!plan.test_only);
    assert_ne!(p.fingerprint, old.fingerprint);
    assert_eq!(plan.config_sha256.as_ref(), Some(&p.fingerprint));
    let json = serde_json::to_value(&plan)?;
    assert_eq!(json["delivery"], "production");
    assert!(json.get("test_only").is_none());
    for file in ["release.toml", "identity.json", "release/updates.toml"] {
        let path = f.root.join(file);
        let bytes = fs::read(&path)?;
        fs::write(&path, [bytes.as_slice(), b"\n"].concat())?;
        let changed = f.discover()?;
        assert_ne!(p.fingerprint, changed.fingerprint);
        assert!(plan::calculate(&changed).is_err());
        fs::write(&path, bytes)?;
    }
    fs::remove_file(f.root.join("identity.json"))?;
    assert!(
        f.discover()
            .err()
            .unwrap()
            .to_string()
            .contains("владельца")
    );
    Ok(())
}

#[test]
fn staging_tracks_all_three_blobs() -> Result<()> {
    let f = project();
    let project = f.discover()?;
    let plan = plan::calculate(&project)?;
    assert!(plan.test_only && plan.display().contains("Только для изолированного стенда"));
    assert_eq!(plan.origin.as_deref(), Some("https://stage.internal"));
    for file in ["release.toml", "release/updates.toml", "identity.json"] {
        let path = f.root.join(file);
        let bytes = fs::read(&path)?;
        fs::write(&path, [bytes.as_slice(), b"\n"].concat())?;
        let modified = f.discover()?;
        assert_ne!(modified.fingerprint, project.fingerprint);
        assert!(plan::calculate(&modified).is_err());
        fs::write(path, bytes)?;
    }
    fs::write(
        f.root.join("release/updates.toml"),
        "origin='https://stage.internal'\npath='/'",
    )?;
    assert!(f.discover().is_err());
    Ok(())
}

#[test]
fn mapping_is_unambiguous() -> Result<()> {
    let f = project();
    let project = f.discover()?;
    let specs = artifacts::specs(&project, &plan::calculate(&project)?);
    let mut names = Vec::new();
    for spec in specs {
        let mut a = Artifact {
            spec,
            sha256: "a".repeat(64),
            size_bytes: 12,
        };
        names.push(Upload::try_from(a.clone())?.file);
        a.spec.update_targets.push("other".into());
        assert!(Upload::try_from(a.clone()).is_err());
        a.spec.update_targets.pop();
        a.spec.roles = vec!["updater".into()];
        assert!(Upload::try_from(a).is_err());
    }
    assert_eq!(
        names,
        [
            "mac_installer",
            "mac_package",
            "mac_update",
            "win_installer",
            "win_package",
            "win_update"
        ]
    );
    Ok(())
}

// The harness pins an ephemeral CA solely in this test process. There is no
// HTTP/CA switch in the CLI and no modification of the host's trust store.
#[test]
#[ignore = "scripts/fyva-releases.py smoke with a real isolated Releases"]
fn loopback() -> Result<()> {
    use ureq::tls::{Certificate, RootCerts, TlsConfig};
    let project = Project::discover(&env::current_dir()?, Selection::default())?;
    let bundle = Bundle::verify(&project, Path::new(&env::var("TEST_RELEASE_DIR")?))?;
    let origin = url::Url::parse(bundle.origin.as_deref().context("missing origin")?)?;
    ensure!(origin.host_str() == Some("127.0.0.1") && bundle.slug == "fyva");
    let cert = Certificate::from_pem(&fs::read(env::var("TEST_CA")?)?)?;
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::new_with_certs(&[cert]))
        .build();
    if env::var("TEST_MODE")? == "inspect" {
        let report = public::inspect(&http::agent(tls), &project, &bundle, None)?;
        println!("{report}");
        return Ok(());
    }
    if let Ok(root) = env::var("TEST_JOURNAL") {
        ensure!(bundle.plan.delivery == Some(Delivery::Staging) && bundle.plan.test_only);
        let mode = if env::var("TEST_MODE")? == "post" {
            Mode::Production {
                version: bundle.release.version.clone(),
                digest: bundle.digest.clone(),
            }
        } else {
            Mode::Remote
        };
        let publisher = production::Publisher {
            root: Path::new(&root),
            origin: origin.as_str().trim_end_matches('/'),
            agent: &http::agent(tls),
            json_output: true,
        };
        return production::dispatch(&project, &bundle, mode, publisher, || Ok(()));
    }
    network(
        &bundle,
        env::var("TEST_MODE")? == "post",
        true,
        &http::agent(tls),
    )
}

#[test]
fn public_destination_uses_the_app_identity_and_never_redirects_native() -> Result<()> {
    let f = Fixture::seeded(false);
    let mut p = f.project();
    let url = "https://example.test/public-name/manifest.json";
    assert!(Endpoint::resolve(&p, None)?.is_none());
    p.identity["updates"]["manifest_url"] = json!(url);
    assert_eq!(Endpoint::resolve(&p, None)?.unwrap().slug, "public-name");
    for invalid in [
        "https://example.test/other/manifest.json",
        "https://example.test/public-name/manifest.json?token=secret",
        "https://user:pw@example.test/public-name/manifest.json",
        "https://example.test/x/../public-name/manifest.json",
        "http://example.test/public-name/manifest.json",
        "https://example.test/api/manifest.json",
        "https://example.test/invalid_slug/manifest.json",
    ] {
        assert!(Endpoint::resolve(&p, Some(invalid)).is_err());
    }
    p.config.profile = Profile::Tauri;
    p.identity = json!({"plugins":{"updater":{"endpoints":[
        "https://example.test/api/v1/updates/tauri/public-name/{{target}}/{{arch}}/{{current_version}}"
    ]}}});
    assert_eq!(Endpoint::resolve(&p, None)?.unwrap().manifest(), url);
    p.identity["plugins"]["releases"] =
        json!({"manifestUrl": "https://other.test/public-name/manifest.json"});
    assert!(Endpoint::resolve(&p, None).is_err());
    let p = project().discover()?;
    assert!(Endpoint::resolve(&p, Some(url)).is_err());
    Ok(())
}

#[test]
fn multipart_contract_for_tauri_and_standalone() -> Result<()> {
    let f = Fixture::seeded(false);
    let mut project = f.project();
    let plan = plan::calculate(&project)?;
    let release = |p: &Project| -> Result<_> {
        let local = artifacts::specs(p, &plan)
            .into_iter()
            .map(|spec| Artifact {
                spec,
                size_bytes: 42,
                sha256: "1".repeat(64),
            })
            .collect();
        Ok(Release {
            version: "0.3.0".into(),
            notes: "notes".into(),
            artifacts: mapping::uploads(&p.config.profile, local)?,
        })
    };
    let standalone = release(&project)?;
    assert_eq!(standalone.artifacts.len(), 3);
    assert_eq!(standalone.parts().len(), 6);
    for (a, (target, format)) in standalone.artifacts.iter().zip([
        ("linux-x86_64", "bin"),
        ("windows-x86_64", "exe"),
        ("darwin-aarch64", "tool"),
    ]) {
        assert_eq!(a.target, target);
        assert_eq!(a.file_type, format);
        assert_eq!(a.distribution_role, "executable");
        assert!(a.standalone_signature.is_some() && a.signature.is_none());
        assert!(
            !serde_json::to_value(a)?
                .as_object()
                .unwrap()
                .contains_key("signature")
        );
    }
    project.config.profile = Profile::Tauri;
    project.config.targets[2].arch = "universal".into();
    let tauri = release(&project)?;
    assert_eq!(tauri.artifacts.len(), 6);
    assert_eq!(tauri.parts().len(), 8);
    assert!(
        !tauri
            .parts()
            .iter()
            .any(|p| p.filename.ends_with(".deb.sig"))
    );
    for (a, kind) in tauri
        .artifacts
        .iter()
        .zip(["deb", "appimage", "exe", "exe", "dmg", "tar.gz"])
    {
        assert_eq!(a.file_type, kind);
        assert_eq!(a.signature.is_some(), a.distribution_role == "updater");
        assert!(a.standalone_signature.is_none());
    }
    assert_eq!(tauri.artifacts[2].file, tauri.artifacts[3].file);
    assert_eq!(tauri.artifacts[5].target, "darwin-universal");
    Ok(())
}

// Use real JWS/minisign signatures with small deterministic files. Format inspection
// of the OS installers is exercised separately by the build and native CLI tests.
fn signed_fixture(tauri: bool) -> Result<Bundle> {
    use crate::{
        signing::Material,
        test_support::{fake_build, verify_transaction},
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    let f = Fixture::seeded(false);
    let mut p = f.project();
    let dir = tempfile::tempdir()?;
    let material = if tauri {
        p.config.profile = Profile::Tauri;
        p.config.targets[2].arch = "universal".into();
        Material::Tauri {
            encoded: Default::default(),
            password: Default::default(),
        }
    } else {
        Material::load(&p)?
    };
    let plan = plan::calculate(&p)?;
    fake_build(&p, &plan, dir.path(), dir.path(), &material)?;
    if tauri {
        let pair = minisign::KeyPair::generate_unencrypted_keypair()?;
        p.identity = json!({"identifier":"test.desktop","plugins":{"updater":{
            "pubkey":STANDARD.encode(pair.pk.to_box()?.to_string())}}});
        for spec in artifacts::specs(&p, &plan) {
            if let Some(sig) = spec.signature {
                let file = fs::File::open(dir.path().join(spec.name))?;
                let signed = minisign::sign(Some(&pair.pk), &pair.sk, file, Some("test"), None)?;
                fs::write(dir.path().join(sig), STANDARD.encode(signed.into_string()))?;
            }
        }
    }
    artifacts::finish(&p, &plan, dir.path(), &material)?;
    verify_transaction(&p, &plan, dir.path())?;
    let (saved, _) = artifacts::read_manifest(&dir.path().join("release.json"))?;
    let release = Release {
        version: saved.version,
        notes: plan.changelog.clone(),
        artifacts: mapping::uploads(&p.config.profile, saved.artifacts)?,
    };
    Ok(Bundle {
        plan,
        dir,
        release,
        slug: "fyva".into(),
        origin: None,
        digest: String::new(),
    })
}

#[test]
#[ignore = "scripts/check-publish.py with isolated Releases"]
fn profile_loopback() -> Result<()> {
    let mut native = None;
    let mut bundle = match env::var("TEST_PROFILE")?.as_str() {
        "standalone" => signed_fixture(false)?,
        "tauri" => signed_fixture(true)?,
        "pair" => {
            let project = Project::discover(&env::current_dir()?, Selection::default())?;
            let pair = Bundle::pair(&project)?;
            ensure!(pair.plan.publication_blocked && pair.release.artifacts.len() == 6);
            pair
        }
        "native" => {
            let path = std::path::PathBuf::from(env::var("TEST_RELEASE_DIR")?);
            let mut project = Project::discover(&env::current_dir()?, Selection::default())?;
            project.select_release_directory(&path)?;
            let bundle = Bundle::prepare(&project, &path, None)?;
            ensure!(bundle.plan.publication_blocked && bundle.slug == "fyva");
            native = Some(project);
            bundle
        }
        _ => anyhow::bail!("Unknown test profile"),
    };
    bundle.validate_release()?;
    let origin = format!(
        "http://127.0.0.1:{}",
        env::var("TEST_PORT")?.parse::<u16>()?
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let catalog = public::Catalog::read(&agent, &origin, &bundle.slug, None)?;
    catalog.allow(&bundle)?;
    bundle.origin = Some(origin.clone());
    let receipt = http::post(&agent, &origin, &bundle)?;
    ensure!(receipt.http_status == 201);
    public::check(&agent, &origin, &bundle, Some(receipt.published_at))?;
    let after = public::Catalog::read(&agent, &origin, &bundle.slug, None)?;
    ensure!(after.allow(&bundle).is_err() && after.is_current(&bundle));
    if let Some(project) = native {
        let report = public::inspect(&agent, &project, &bundle, Some(receipt.published_at))?;
        ensure!(report["state"] == "published");
    }
    println!(
        "{} {}",
        bundle.release.version,
        serde_json::to_string(&after)?
    );
    Ok(())
}
