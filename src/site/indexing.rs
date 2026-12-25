use anyhow::{Context, Result, ensure};
use html5gum::{DefaultEmitter, Token, Tokenizer};
use serde::Serialize;
use std::{collections::BTreeSet, fs, io::Write, path::Path};
use url::Url;

#[derive(Serialize)]
pub(super) struct Page {
    file: String,
    route: String,
    #[serde(skip)]
    canonical: Option<String>,
    #[serde(skip)]
    noindex: bool,
}

fn metadata(html: &str) -> (Option<String>, bool) {
    let mut emitter = DefaultEmitter::default();
    // Ignore markup in inline scripts, titles and styles.
    emitter.naively_switch_states(true);
    let mut canonical = None;
    let mut noindex = false;
    for token in Tokenizer::new_with_emitter(html, emitter).flatten() {
        let tag = match token {
            Token::EndTag(tag) if tag.name == b"head" => break,
            Token::StartTag(tag) if tag.name == b"body" => break,
            Token::StartTag(tag) => tag,
            _ => continue,
        };
        let attr = |name: &str| {
            tag.attributes
                .get(name.as_bytes())
                .and_then(|v| std::str::from_utf8(&v.value).ok())
                .unwrap_or_default()
                .trim()
        };
        if tag.name == b"link"
            && attr("rel")
                .split_ascii_whitespace()
                .any(|r| r.eq_ignore_ascii_case("canonical"))
            && !attr("href").is_empty()
        {
            canonical.get_or_insert_with(|| attr("href").to_owned());
        }
        if tag.name == b"meta" {
            let robots = ["robots", "googlebot"]
                .iter()
                .any(|n| attr("name").eq_ignore_ascii_case(n));
            noindex |= attr("http-equiv").eq_ignore_ascii_case("refresh")
                || (robots
                    && attr("content")
                        .split([',', ' ', '\t', '\n', '\r'])
                        .any(|s| {
                            s.eq_ignore_ascii_case("noindex") || s.eq_ignore_ascii_case("none")
                        }));
        }
    }
    (canonical, noindex)
}

fn collect(root: &Path, dir: &Path, pages: &mut Vec<Page>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        ensure!(
            kind.is_file() || kind.is_dir(),
            "Посторонняя ссылка или специальный файл в\u{00a0}сборке: {}",
            path.display()
        );
        if kind.is_dir() {
            collect(root, &path, pages)?;
        } else if path.extension().is_some_and(|ext| ext == "html") {
            let file = path
                .strip_prefix(root)?
                .to_str()
                .context("Имя страницы должно быть в\u{00a0}UTF-8")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            if file.split('/').any(|s| s.starts_with('.'))
                || matches!(
                    file.as_str(),
                    "404.html" | "500.html" | "404/index.html" | "500/index.html"
                )
            {
                continue;
            }
            // Only strip a whole index.html path segment. Encode each segment once.
            let route = if entry.file_name() == "index.html" {
                file.strip_suffix("index.html").unwrap()
            } else {
                &file
            };
            let mut url = Url::parse("https://site.invalid/")?;
            url.path_segments_mut().unwrap().extend(route.split('/'));
            let html = fs::read_to_string(&path)
                .with_context(|| format!("Не\u{00a0}удалось прочитать {file}"))?;
            let (canonical, noindex) = metadata(&html);
            pages.push(Page {
                file,
                route: url.path().to_owned(),
                canonical,
                noindex,
            });
        }
    }
    Ok(())
}

fn http_url(value: &str) -> Option<Url> {
    Url::parse(value).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && !value.contains(char::is_whitespace)
    })
}

fn check_robots(contents: &str) -> Result<()> {
    for (i, line) in contents.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = line.split_once(':').unwrap_or_default();
        let key = key.trim();
        let value = value.trim();
        let valid = if key.eq_ignore_ascii_case("sitemap") {
            http_url(value).is_some()
        } else if key.eq_ignore_ascii_case("user-agent") {
            !value.is_empty()
        } else {
            // Preserve extensions supported by individual crawlers.
            !key.is_empty()
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        };
        ensure!(
            valid,
            "robots.txt, строка {}. Проверьте директиву и\u{00a0}её значение",
            i + 1
        );
    }
    Ok(())
}

fn check_sitemap(contents: &str) -> Result<()> {
    let document = roxmltree::Document::parse(contents)?;
    let root = document.root_element();
    let item = match root.tag_name().name() {
        "urlset" => "url",
        "sitemapindex" => "sitemap",
        _ => anyhow::bail!("Ожидается корневой элемент urlset или sitemapindex"),
    };
    let mut entries = root.children().filter(|n| n.has_tag_name(item)).peekable();
    ensure!(entries.peek().is_some(), "В\u{00a0}карте сайта нет адресов");
    for entry in entries {
        let location = entry
            .children()
            .find(|n| n.has_tag_name("loc"))
            .and_then(|n| n.text())
            .map(str::trim)
            .and_then(http_url);
        ensure!(
            location.is_some(),
            "В\u{00a0}<{item}> нужен <loc> с\u{00a0}полным адресом HTTP или HTTPS"
        );
    }
    Ok(())
}

fn write_sitemap(root: &Path, origin: &Url, pages: &[Page]) -> Result<bool> {
    let mut urls = BTreeSet::new();
    for page in pages.iter().filter(|page| !page.noindex) {
        let mut url = origin.join(&page.route)?;
        if let Some(canonical) = &page.canonical {
            let Ok(canonical) = url.join(canonical) else {
                continue;
            };
            if canonical.origin() != origin.origin()
                || !canonical.username().is_empty()
                || canonical.password().is_some()
            {
                continue;
            }
            url = canonical;
            url.set_fragment(None);
        }
        urls.insert(url);
    }
    if urls.is_empty() {
        eprintln!("veruna-pack: нет страниц для\u{00a0}карты сайта");
        return Ok(false);
    }
    let mut file = fs::File::create_new(root.join("sitemap.xml"))?;
    writeln!(file, r#"<?xml version="1.0" encoding="UTF-8"?>"#)?;
    writeln!(
        file,
        r#"<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">"#
    )?;
    for url in &urls {
        let escaped = url.as_str().replace('&', "&amp;").replace('\'', "&apos;");
        writeln!(file, "  <url><loc>{escaped}</loc></url>")?;
    }
    writeln!(file, "</urlset>")?;
    eprintln!("veruna-pack: создан sitemap.xml, адресов {}", urls.len());
    Ok(true)
}

pub(super) fn prepare(root: &Path, public_url: Option<&str>) -> Result<Vec<Page>> {
    let mut pages = Vec::new();
    collect(root, root, &mut pages)?;
    pages.sort_by(|a, b| a.route.cmp(&b.route));

    // Astro may obtain its public URL from project code that we never evaluate ourselves.
    let origin = public_url.and_then(http_url).or_else(|| {
        pages
            .iter()
            .find(|p| p.route == "/")?
            .canonical
            .as_deref()
            .and_then(http_url)
            .filter(|url| url.path() == "/" && url.query().is_none())
    });
    let robots = root.join("robots.txt");
    let has_robots = robots.try_exists()?;
    if has_robots {
        check_robots(
            &fs::read_to_string(&robots).context("Не\u{00a0}удалось прочитать robots.txt")?,
        )?;
    }
    let mut sitemap = None;
    for name in ["sitemap.xml", "sitemap-index.xml"] {
        let path = root.join(name);
        if path.try_exists()? {
            check_sitemap(
                &fs::read_to_string(path)
                    .with_context(|| format!("Не\u{00a0}удалось прочитать {name}"))?,
            )
            .with_context(|| format!("Ошибка в\u{00a0}{name}"))?;
            sitemap.get_or_insert(name);
        }
    }
    if sitemap.is_none() {
        if let Some(origin) = &origin {
            if write_sitemap(root, origin, &pages)? {
                sitemap = Some("sitemap.xml");
            }
        } else {
            eprintln!(
                "veruna-pack: для\u{00a0}создания sitemap.xml укажите PUBLIC_SITE_URL или корневой canonical главной страницы"
            );
        }
    }
    if !has_robots {
        let mut file = fs::File::create_new(robots)?;
        writeln!(file, "User-agent: *\nAllow: /")?;
        if let (Some(origin), Some(name)) = (origin, sitemap) {
            writeln!(file, "\nSitemap: {}", origin.join(name)?)?;
        }
        eprintln!("veruna-pack: создан robots.txt");
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_actual_pages_with_root_canonical_and_respects_indexing_metadata() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        for (file, html) in [
            (
                "index.html",
                r#"<head>
                <script>const text = '<meta name="robots" content="noindex">'</script>
                <link HREF="https://photos.example/" rel="Canonical"></head>"#,
            ),
            ("services/corporate/index.html", "<h1>Съёмка</h1>"),
            ("about.html", r#"<link rel="canonical" href="/about">"#),
            (
                "other.html",
                r#"<link rel="canonical" href="https://cdn.example/about">"#,
            ),
            ("alias.html", r#"<link rel="canonical" href="/about">"#),
            (
                "redirect.html",
                r#"<meta http-equiv="refresh" content="0;url=/">"#,
            ),
            (
                "closed/index.html",
                r#"<meta name="ROBOTS" content="follow, NOINDEX">"#,
            ),
            ("404.html", "missing"),
            ("500/index.html", "error"),
            ("а & б/index.html", "text"),
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, html)?;
        }

        let pages = prepare(root, None)?;
        assert_eq!(pages[0].route, "/");
        assert!(pages.iter().any(|p| p.route == "/closed/"));
        assert!(
            !pages
                .iter()
                .any(|p| p.route == "/404.html" || p.route == "/500/")
        );
        let xml = fs::read_to_string(root.join("sitemap.xml"))?;
        check_sitemap(&xml)?;
        assert_eq!(xml.matches("<loc>").count(), 4);
        for path in [
            "/",
            "/about",
            "/services/corporate/",
            "/%D0%B0%20&amp;%20%D0%B1/",
        ] {
            assert!(
                xml.contains(&format!("<loc>https://photos.example{path}</loc>")),
                "{xml}"
            );
        }
        let robots = fs::read_to_string(root.join("robots.txt"))?;
        assert!(robots.contains("Sitemap: https://photos.example/sitemap.xml"));
        Ok(())
    }

    #[test]
    fn preserves_robots_and_astro_sitemap_index() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let robots = "# test\nUser-agent: *\nDisallow: /internal/\nCrawl-delay: 5\n";
        let index = "<sitemapindex><sitemap><loc>https://example.org/sitemap-0.xml</loc></sitemap></sitemapindex>";
        fs::write(root.join("index.html"), "page")?;
        fs::write(root.join("robots.txt"), robots)?;
        fs::write(root.join("sitemap-index.xml"), index)?;
        prepare(root, Some("https://example.org"))?;
        assert_eq!(fs::read_to_string(root.join("robots.txt"))?, robots);
        assert_eq!(fs::read_to_string(root.join("sitemap-index.xml"))?, index);
        assert!(!root.join("sitemap.xml").exists());
        fs::remove_file(root.join("robots.txt"))?;
        prepare(root, Some("https://example.org"))?;
        assert!(
            fs::read_to_string(root.join("robots.txt"))?
                .contains("Sitemap: https://example.org/sitemap-index.xml")
        );
        Ok(())
    }

    #[test]
    fn does_not_invent_an_origin_or_list_a_noindex_site() -> Result<()> {
        for origin in [None, Some("https://example.org")] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path();
            let html = if origin.is_some() {
                "<meta name=robots content=none>"
            } else {
                "<link rel=canonical href='/'>"
            };
            fs::write(root.join("index.html"), html)?;
            prepare(root, origin)?;
            assert!(!root.join("sitemap.xml").exists());
            assert!(!fs::read_to_string(root.join("robots.txt"))?.contains("Sitemap:"));
        }
        Ok(())
    }

    #[test]
    fn rejects_html_instead_of_index_files_and_bad_addresses() {
        for robots in [
            "<!doctype html>",
            "<html>error</html>",
            "User-agent:",
            "Sitemap: /sitemap.xml",
        ] {
            assert!(check_robots(robots).is_err(), "{robots}");
        }
        for xml in [
            "<html>error</html>",
            "<urlset/>",
            "<urlset><url/></urlset>",
            "<urlset><url><loc>/</loc></url></urlset>",
            "<urlset>",
        ] {
            assert!(check_sitemap(xml).is_err(), "{xml}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn never_serves_links_outside_the_build() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("output");
        fs::create_dir(&root)?;
        fs::write(root.join("index.html"), "page")?;
        std::os::unix::fs::symlink(tmp.path(), root.join("assets"))?;
        assert!(prepare(&root, None).is_err());
        Ok(())
    }
}
