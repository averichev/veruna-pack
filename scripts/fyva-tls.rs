// Copy into examples/ of a disposable SDK checkout at Fyva's pinned revision.
#[path = "../src/transport.rs"]
mod transport;
use transport::{Https, Transport};
use veruna_desktop_updates::{Error, Result};

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let production = std::env::args().nth(1).as_deref() == Some("--production");
    let origin = if production {
        "https://app.releases.veruna.systems".to_owned()
    } else {
        std::env::var("VERUNA_STAGING_ORIGIN")?
    };
    let url = url::Url::parse(&origin)?;
    if url.scheme() != "https"
        || url.origin().ascii_serialization() != origin.trim_end_matches('/')
        || (!production
            && matches!(
                url.host_str().unwrap_or("").trim_end_matches('.'),
                "app.releases.veruna.systems" | "updates.example.test"
            ))
    {
        return Err("Expected a canonical staging HTTPS origin".into());
    }
    let bytes = Https::default().bytes(&url.join("fyva/manifest.json?limit=1")?, 1024 * 1024)?;
    let doc: serde_json::Value = serde_json::from_slice(&bytes)?;
    if doc["schema_version"] != 2 || doc["app"] != "fyva" {
        return Err("Unexpected manifest".into());
    }
    println!("SDK TLS and manifest v2 OK");
    Ok(())
}
