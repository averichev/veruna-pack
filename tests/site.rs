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
            &["build", "--lighthouse", "unknown"],
            &["plan", "--config", "../release.toml"],
        ] {
            assert!(!cli(&dir).args(args).output().unwrap().status.success());
        }
    }
    assert!(!root.join("website-dist").exists());
    assert!(!root.join("releases").exists());
}

#[test]
fn plans_astro_from_the_project_root_and_its_pages_without_running_node() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("Фотограф на Astro");
    let pages = root.join("app/pages");
    fs::create_dir_all(&pages)?;
    fs::create_dir(root.join(".git"))?;
    fs::write(root.join("astro.config.ts"), "export default {}")?;
    fs::write(
        root.join("package.json"),
        r#"{
          "devDependencies": {"astro":"7.5.3"},
          "scripts": {"release": "npm run check && PUBLIC_SITE_URL=${PUBLIC_SITE_URL:-https://photos.example.org} npm test"}
        }"#,
    )?;
    for dir in [&root, &pages] {
        let json = success(cli(dir).env("PATH", "").args(["plan", "--json"]).output()?);
        let plan: Value = serde_json::from_str(&json)?;
        assert_eq!(plan["profile"], "website");
        assert_eq!(plan["builder"], "astro");
        assert_eq!(
            plan["lighthouse_dir"],
            root.join("website-lighthouse").to_str().unwrap()
        );
        assert_eq!(plan["public_site_url"], "https://photos.example.org");
        assert_eq!(
            plan["public_site_url_source"],
            "package.json#scripts.release"
        );
        assert_eq!(plan["source_dir"], root.to_str().unwrap());
        assert_eq!(
            plan["output_dir"],
            root.join("website-dist").to_str().unwrap()
        );
    }
    assert!(!root.join("website-dist").exists());
    assert!(!root.join("website-lighthouse").exists());
    assert!(!root.join("node_modules").exists());
    assert!(
        !cli(&pages)
            .args(["build", "--platform", "all"])
            .output()?
            .status
            .success()
    );
    Ok(())
}

#[test]
fn plan_reads_only_the_site_url_and_respects_an_explicit_override() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("site");
    fs::create_dir(&dir)?;
    fs::write(dir.join("index.html"), "<h1>Сайт</h1>")?;
    fs::write(
        dir.join(".env"),
        "PUBLIC_SITE_URL=https://default.example.org",
    )?;
    fs::write(
        dir.join(".env.production"),
        "TOKEN=secret-sentinel\nexport PUBLIC_SITE_URL = 'https://photos.example.org/' # production\n",
    )?;
    let plan = success(cli(&dir).arg("plan").output()?);
    assert!(plan.contains("PUBLIC_SITE_URL=https://photos.example.org (.env.production)"));
    assert!(!plan.contains("secret-sentinel"));
    fs::write(
        dir.join(".env.production.local"),
        "PUBLIC_SITE_URL=https://user:secret-sentinel@example.org",
    )?;
    let rejected = cli(&dir).arg("build").output()?;
    assert!(!rejected.status.success());
    let error = String::from_utf8(rejected.stderr)?;
    assert!(error.contains(".env.production.local") && error.contains("PUBLIC_SITE_URL"));
    assert!(!error.contains("secret-sentinel"));
    let plan = success(
        cli(&dir)
            .env("PUBLIC_SITE_URL", "https://override.example.org")
            .arg("plan")
            .output()?,
    );
    assert!(plan.contains("PUBLIC_SITE_URL=https://override.example.org"));
    Ok(())
}

#[test]
#[ignore = "Uses real Node.js/npm, Chrome and Lighthouse with a local stand-in for the Astro CLI"]
fn builds_astro_in_isolation_and_keeps_all_generated_pages() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("Фото и видео");
    let output = root.join("website-dist");
    fs::create_dir_all(root.join("app/pages"))?;
    success(
        Command::new("git")
            .current_dir(&root)
            .args(["init", "-b", "main"])
            .output()?,
    );
    fs::write(root.join("astro.config.mjs"), "export default {}")?;
    fs::write(
        root.join("package.json"),
        r#"{
        "devDependencies": {"astro": "file:fixture"},
        "scripts": {
            "postinstall": "exit 1", "build": "exit 1",
            "release": "exit 1 && PUBLIC_SITE_URL=${PUBLIC_SITE_URL:-https://photos.example.org} npm test"
        }
    }"#,
    )?;
    fs::create_dir(root.join("fixture"))?;
    fs::write(
        root.join("fixture/package.json"),
        r#"{"name":"astro","version":"1.0.0","bin":{"astro":"cli.mjs"}}"#,
    )?;
    fs::write(
        root.join("fixture/cli.mjs"),
        r#"#!/usr/bin/env node
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
assert.deepEqual(process.argv.slice(2, 4), ['build', '--outDir']);
assert.equal(process.env.RELEASES_TOKEN, undefined);
assert.equal(process.env.OTHER_SECRET, undefined);
for (const path of ['.env', 'ignored', 'dist', 'website-dist', 'website-lighthouse', 'node_modules/keep']) {
    assert(!existsSync(path), path);
}
const out = process.argv[4];
mkdirSync(out + '/portfolio');
writeFileSync(out + '/index.html', readFileSync('app/pages/index.astro'));
writeFileSync(out + '/portfolio/index.html', process.env.PUBLIC_SITE_URL);
writeFileSync(out + '/unused.js', 'function dormant(){return "' + 'x'.repeat(160 * 1024) + '"}');
if (existsSync('robots.txt')) writeFileSync(out + '/robots.txt', readFileSync('robots.txt'));
"#,
    )?;
    success(
        Command::new("npm")
            .current_dir(&root)
            .args([
                "install",
                "--offline",
                "--package-lock-only",
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
            ])
            .output()?,
    );
    fs::write(root.join(".gitignore"), "ignored\n")?;
    for file in ["ignored", "node_modules/keep", "dist/index.html"] {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, "keep")?;
    }
    let page = root.join("app/pages/index.astro");
    fs::write(root.join(".env"), "OTHER_SECRET=private")?;
    let html = r#"<!doctype html><html lang="ru"><body style="background:white">
        <p style="color:#ddd">Рабочая копия</p><script src="/unused.js"></script></body></html>"#;
    fs::write(&page, html)?;
    let build = || {
        cli(&root.join("app/pages"))
            .env("RELEASES_TOKEN", "private")
            .arg("build")
            .output()
    };
    success(build()?);
    assert_eq!(fs::read_to_string(output.join("index.html"))?, html);
    assert_eq!(
        fs::read_to_string(output.join("portfolio/index.html"))?,
        "https://photos.example.org"
    );
    assert_eq!(fs::read_to_string(root.join("node_modules/keep"))?, "keep");
    assert_eq!(fs::read_to_string(root.join("dist/index.html"))?, "keep");
    let sitemap = fs::read_to_string(output.join("sitemap.xml"))?;
    assert!(sitemap.contains("<loc>https://photos.example.org/</loc>"));
    assert!(sitemap.contains("<loc>https://photos.example.org/portfolio/</loc>"));
    assert!(
        fs::read_to_string(output.join("robots.txt"))?
            .contains("Sitemap: https://photos.example.org/sitemap.xml")
    );
    let reports = root.join("website-lighthouse");
    let results: Value = serde_json::from_slice(&fs::read(reports.join("summary.json"))?)?;
    assert_eq!(results.as_array().unwrap().len(), 2);
    assert_eq!(results[0]["device"], "mobile");
    assert_eq!(results[0]["route"], "/");
    assert_eq!(results[1]["route"], "/portfolio/");
    assert!(reports.join("mobile/portfolio/index.html").is_file());
    assert!(!output.join("summary.json").exists());
    let issues = results[0]["issues"].as_array().unwrap();
    assert!(
        issues
            .iter()
            .any(|issue| issue["id"] == "unused-javascript" && issue["detail"][0] == "/unused.js"),
        "{results}"
    );
    assert!(
        issues.iter().any(|issue| issue["id"] == "color-contrast"),
        "{results}"
    );
    assert!(
        issues.iter().any(|issue| issue["id"] == "document-title"),
        "{results}"
    );

    fs::write(&page, "Новая версия")?;
    fs::write(
        root.join("robots.txt"),
        "<!doctype html><html>Ошибка</html>",
    )?;
    let failed = build()?;
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("robots.txt"));
    assert_eq!(fs::read_to_string(output.join("index.html"))?, html);
    fs::remove_file(page)?;
    assert!(!build()?.status.success());
    assert_eq!(fs::read_to_string(output.join("index.html"))?, html);
    Ok(())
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
    let production = dir.join(".env.production");
    fs::write(&production, "PUBLIC_SITE_URL=https://example.org").unwrap();
    let built = cli(&dir)
        .env("CHROME_PATH", root.join("missing-chrome"))
        .arg("build")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&built.stderr).contains("CHROME_PATH"));
    assert!(String::from_utf8_lossy(&built.stderr).contains("Lighthouse"));
    assert!(!root.join("website-lighthouse").exists());
    success(built);
    let html = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(html.contains("<style>") && !html.contains("stylesheet"));
    assert!(html.contains("ready") && !html.contains("module.js"));
    assert!(html.contains("defer=") && html.contains("image/avif"));
    assert!(html.contains(r#"width="640" height="360""#));
    assert!(html.contains(r#"sizes="50vw""#) && !html.contains("data-sizes"));
    assert!(html.contains(r#"sizes="min(100vw, 640px)""#));
    assert!(html.contains(" 2x") && !html.contains("./assets/photo.png"));
    assert!(html.contains(r#"rel="canonical" href="https://example.org/""#));
    assert!(
        fs::read_to_string(out.join("sitemap.xml"))
            .unwrap()
            .contains("<loc>https://example.org/</loc>")
    );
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
    assert!(!out.join(".env").exists() && !out.join(".env.production").exists());
    assert!(!dir.join("node_modules").exists());
    assert_eq!(fs::read_to_string(dir.join("index.html")).unwrap(), source);

    fs::remove_file(production).unwrap();
    fs::write(root.join("outside.css"), "body{}").unwrap();
    fs::write(assets.join("style.css"), "@import '../../outside.css';").unwrap();
    let failed = cli(&dir).arg("build").output().unwrap();
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("outside.css"));
    assert_eq!(fs::read_to_string(out.join("index.html")).unwrap(), html);

    fs::write(dir.join("index.html"), "<h1>Обновлено</h1>").unwrap();
    success(
        cli(&dir)
            .args(["build", "--lighthouse", "off"])
            .output()
            .unwrap(),
    );
    assert!(!root.join("website-lighthouse").exists());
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
    success(
        cli(&dir)
            .args(["build", "--lighthouse", "off"])
            .output()
            .unwrap(),
    );
    let result = fs::read_to_string(tmp.path().join("website-dist/index.html")).unwrap();
    assert!(result.contains(r#"<source type="image/avif" sizes="(max-width: 613px) 75vw, 25vw""#));
    assert!(result.contains(r#"sizes="clamp(120px, 20vw, 250px)""#));
    assert!(result.contains(r#"sizes="calc(50vw - 24px)""#));
    assert!(result.contains(r#"sizes="min(100vw, 640px)""#));
    assert!(result.contains(r#"sizes="33vw""#) && result.contains(r#"sizes="41vw""#));
    assert!(!result.contains("data-veruna-probe") && !result.contains("data-sizes"));
    assert_eq!(fs::read_to_string(dir.join("index.html")).unwrap(), html);
}
