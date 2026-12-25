use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::GzDecoder;
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
};

fn cli(cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_veruna-pack"));
    command.current_dir(cwd).env_remove("PUBLIC_SITE_URL");
    command
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn photo() -> Vec<u8> {
    // 640 x 360 monochrome PNG.
    STANDARD
        .decode(concat!(
            "iVBORw0KGgoAAAANSUhEUgAAAoAAAAFoAQAAAADvSXf8AAAAMklEQVR42u3BAQ0AAADCoPdP",
            "7ewBFAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA3cegAATDOVLsAAAAASUVORK5CYII="
        ))
        .unwrap()
}

#[test]
fn plans_both_site_layouts_before_loading_the_parent_application() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("Мой проект");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("release.toml"), "invalid").unwrap();
    for name in ["site", "website"] {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(dir.join("index.html"), "<h1>Привет</h1>").unwrap();
        let json = success(
            cli(&dir.join("assets"))
                .args(["plan", "--json"])
                .output()
                .unwrap(),
        );
        let plan: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(plan["profile"], "website");
        assert_eq!(plan["source_dir"], dir.to_str().unwrap());
        assert_eq!(
            plan["output_dir"],
            root.join("website-dist").to_str().unwrap()
        );
        for args in [
            &["build", "--platform", "all"][..],
            &["build", "--windows-stage", "stage"],
            &["build", "--from-head"],
            &["plan", "--config", "../release.toml"],
        ] {
            assert!(!cli(&dir).args(args).output().unwrap().status.success());
        }
    }
    assert!(!root.join("website-dist").exists());
    assert!(!root.join("releases").exists());
}

#[test]
#[ignore = "Uses real Node.js/npm and the locked web compiler dependencies"]
fn builds_optimized_site_from_working_files_and_preserves_previous_build_on_error() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("website");
    let out = root.join("website-dist");
    let assets = dir.join("assets");
    fs::create_dir_all(&assets).unwrap();
    fs::write(dir.join("package.json"), "not a project dependency").unwrap();
    fs::write(dir.join(".env"), "private").unwrap();
    fs::write(assets.join("font.woff2"), "test font").unwrap();
    fs::write(assets.join("OFL.txt"), "test license").unwrap();
    fs::write(
        assets.join("style.css"),
        "@font-face { font-family: Demo; src: url(font.woff2) }",
    )
    .unwrap();
    fs::write(
        dir.join("module.js"),
        "import { x } from './x.js'; console.log(x);",
    )
    .unwrap();
    fs::write(dir.join("x.js"), "export const x = 'ready';").unwrap();
    fs::write(dir.join("classic.js"), "/* drop me */ const shared = 1;").unwrap();
    fs::write(assets.join("photo.png"), photo()).unwrap();
    let source = r#"<!doctype html><html lang="ru"><head>
      <title>Тест</title>
      <link rel="preload" href="assets/font.woff2" as="font" crossorigin>
      <link rel="stylesheet" href="assets/style.css">
      <script type="module" src="module.js"></script>
      <script src="classic.js" defer></script>
      </head><body><h1>Тест</h1>
      <picture><img src="assets/photo.png" alt="" data-sizes="50vw" fetchpriority="high"></picture>
      <img src="assets/photo.png" alt="" srcset="./assets/photo.png 2x">
      <img src="assets/photo.png" alt="" style="width: 128px">
      </body></html>"#;
    // Include enough text for the precompression threshold.
    let source = source.replace(
        "</body>",
        &format!("<p>{}</p></body>", "Текст. ".repeat(100)),
    );
    fs::write(dir.join("index.html"), &source).unwrap();
    let built = cli(&dir)
        .env("PUBLIC_SITE_URL", "https://example.org")
        .env("CHROME_PATH", root.join("missing-chrome"))
        .arg("build")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&built.stderr).contains("CHROME_PATH"));
    success(built);
    let html = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(html.contains("<style>") && !html.contains("stylesheet"));
    assert!(html.contains("ready") && !html.contains("module.js"));
    assert!(html.contains("defer=") && html.contains("image/avif"));
    assert!(html.contains(r#"width="640" height="360""#));
    assert!(html.contains(r#"sizes="50vw""#) && !html.contains("data-sizes"));
    assert!(html.contains(r#"sizes="min(100vw, 640px)""#));
    assert!(html.contains(" 2x") && !html.contains("./assets/photo.png"));
    assert!(html.contains("canonical") && out.join("sitemap.xml").is_file());
    assert!(
        fs::read_to_string(out.join("robots.txt"))
            .unwrap()
            .contains("https://example.org/sitemap.xml")
    );
    let font = html.split('"').find(|s| s.ends_with(".woff2")).unwrap();
    assert!(html.contains(&format!("url({font})")));
    for url in regex::Regex::new(r"\./assets/[\w.-]+")
        .unwrap()
        .find_iter(&html)
    {
        assert!(out.join(url.as_str()).is_file(), "{url:?}");
    }
    assert!(out.join("OFL.txt").is_file() && out.join("index.html.br").is_file());
    let mut unzipped = String::new();
    GzDecoder::new(fs::File::open(out.join("index.html.gz")).unwrap())
        .read_to_string(&mut unzipped)
        .unwrap();
    assert_eq!(unzipped, html);
    assert!(!out.join(".env").exists() && !dir.join("node_modules").exists());
    assert_eq!(fs::read_to_string(dir.join("index.html")).unwrap(), source);

    fs::write(root.join("outside.css"), "body{}").unwrap();
    fs::write(assets.join("style.css"), "@import '../../outside.css';").unwrap();
    let failed = cli(&dir).arg("build").output().unwrap();
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("outside.css"));
    assert_eq!(fs::read_to_string(out.join("index.html")).unwrap(), html);

    fs::write(dir.join("index.html"), "<h1>Обновлено</h1>").unwrap();
    success(cli(&dir).arg("build").output().unwrap());
    assert!(
        fs::read_to_string(out.join("index.html"))
            .unwrap()
            .contains("Обновлено")
    );
    assert!(!out.join("sitemap.xml").exists() && !out.join(font).exists());
}

#[test]
#[ignore = "Uses real Node.js/npm and an installed Chrome or Chromium"]
fn measures_each_image_in_its_layout_without_running_page_scripts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("site");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("photo.png"), photo()).unwrap();
    fs::write(
        dir.join("layout.css"),
        r#"
        picture { display: grid; grid-template-columns: 25vw 1fr; }
        picture img { width: 100%; }
        @media (max-width: 613px) { picture { grid-template-columns: 75vw; } }
        .thumb { width: clamp(120px, 20vw, 250px); }
        .inset { width: calc(50vw - 24px); }
    "#,
    )
    .unwrap();
    let html = r#"<!doctype html>
      <link rel="stylesheet" href="layout.css">
      <picture><img src="photo.png" alt=""></picture>
      <img class="thumb" src="photo.png" alt="">
      <img class="inset" src="photo.png" alt="">
      <img hidden src="photo.png" alt="">
      <img src="photo.png" alt="" data-sizes="33vw">
      <img src="photo.png" alt="" sizes="41vw" data-sizes="42vw">
      <script>document.querySelector('.thumb').style.width = '500px'</script>"#;
    fs::write(dir.join("index.html"), html).unwrap();
    success(cli(&dir).arg("build").output().unwrap());
    let result = fs::read_to_string(tmp.path().join("website-dist/index.html")).unwrap();
    assert!(result.contains(r#"<source type="image/avif" sizes="(max-width: 613px) 75vw, 25vw""#));
    assert!(result.contains(r#"sizes="clamp(120px, 20vw, 250px)""#));
    assert!(result.contains(r#"sizes="calc(50vw - 24px)""#));
    assert!(result.contains(r#"sizes="min(100vw, 640px)""#));
    assert!(result.contains(r#"sizes="33vw""#) && result.contains(r#"sizes="41vw""#));
    assert!(!result.contains("data-veruna-probe") && !result.contains("data-sizes"));
    assert_eq!(fs::read_to_string(dir.join("index.html")).unwrap(), html);
}
