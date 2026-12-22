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
    for (a, b) in [
        ("--staging", "--dry-run"),
        ("--staging", "--check-only"),
        ("--dry-run", "--check-only"),
    ] {
        assert!(crate::Cli::try_parse_from(["vp", "publish", "directory", a, b]).is_err());
    }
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
    network(
        &bundle,
        env::var("TEST_MODE")? == "post",
        true,
        &http::agent(tls),
    )
}
