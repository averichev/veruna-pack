// Included only in tests::client of a disposable copy of Fyva's pinned SDK.
// Use its real HTTPS reader, protocol, cache and UpdateManager. The fixture
// provides an isolated locator and a recorder instead of an installed app.
#[test]
#[ignore = "scripts/fyva-releases.py smoke"]
fn staging_client() {
    use std::{env, time::Duration};
    use ureq::tls::{Certificate, RootCerts, TlsConfig};

    let var = |key| env::var(key).unwrap();
    let os = match var("TEST_OS").as_str() {
        "mac" => MAC,
        "win" => WIN,
        _ => panic!("unknown platform"),
    };
    let origin = var("TEST_ORIGIN");
    let url = Url::parse(&origin).unwrap();
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    let cert = Certificate::from_pem(&fs::read(var("TEST_CA")).unwrap()).unwrap();
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::new_with_certs(&[cert]))
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("veruna-desktop-updates")
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .new_agent();
    let identity = fs::read(var("TEST_IDENTITY")).unwrap();
    let installed = var("TEST_INSTALLED");
    let mut f = Fixture::new(os, &installed, "0.2.1");
    let launch = |paths: &VelopackLocatorConfig| {
        let mut client = Client::new(Config {
            releases: &origin,
            ..config(os, &identity, &installed)
        })
        .unwrap();
        client.transport = Arc::new(transport::for_test(agent.clone()));
        client.sdk.fixture = Some(paths.clone());
        client
    };
    f.client = launch(&f.config);
    let marker = f.config.RootAppDir.join("invoked");
    match var("TEST_CASE").as_str() {
        "current" | "older" => {
            assert!(matches!(f.client.check(), Ok(Check::UpToDate)));
        }
        "signature" => {
            assert!(matches!(f.client.check(), Err(Error::Signature)));
        }
        "interrupted" => {
            let candidate = f.candidate();
            let result = f.client.download(&candidate, |_| {});
            assert!(matches!(result, Err(Error::Network(_) | Error::Integrity)));
            assert!(!f.cached().exists());
            assert!(
                fs::read_dir(&f.config.PackagesDir)
                    .unwrap()
                    .all(|e| { e.unwrap().path().extension().is_none_or(|s| s != "partial") })
            );
        }
        "roundtrip" => {
            let candidate = f.candidate();
            assert_eq!(candidate.target(), os.target());
            assert_eq!(candidate.version().to_string(), "0.2.1");
            assert!(!f.cached().exists());
            let ready = f.client.download(&candidate, |_| {}).unwrap();
            assert_eq!(ready.version(), candidate.version());
            assert_eq!(
                fs::metadata(f.cached()).unwrap().len(),
                candidate.size_bytes()
            );
            drop((ready, candidate));
            // No consent on ordinary exit. A fresh client must re-read the signed
            // description, but a valid cached package costs no second GET.
            f.client = launch(&f.config);
            let fresh = f.candidate();
            let cached = f.client.download(&fresh, |_| {}).unwrap();
            assert!(matches!(f.client.request_apply(cached), Err(Error::Sdk(_))));
            install_recorder(&f);
            let ready = f.client.download(&fresh, |_| {}).unwrap();
            let mut file = fs::OpenOptions::new().write(true).open(f.cached()).unwrap();
            file.write_all(b"XX").unwrap();
            drop(file);
            assert!(matches!(
                f.client.request_apply(ready),
                Err(Error::CorruptCache)
            ));
            assert!(!marker.exists());
            fs::remove_file(f.cached()).unwrap();
            let retry = f.candidate();
            let prepared = f.client.download(&retry, |_| {}).unwrap();
            assert_eq!(f.client.request_apply(prepared).unwrap(), ExitRequired);
            for _ in 0..500 {
                if marker.is_file() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let args = fs::read_to_string(marker).unwrap();
            let args: Vec<_> = args.lines().collect();
            assert_eq!(&args[..2], ["apply", "--package"]);
            assert_eq!(Path::new(args[2]), f.cached());
            assert_eq!(args[3], "--waitPid");
            assert_eq!(args[4], std::process::id().to_string());
            assert!(!args.contains(&"--norestart"));
            return;
        }
        _ => panic!("unknown scenario"),
    }
    assert!(!marker.exists());
}
