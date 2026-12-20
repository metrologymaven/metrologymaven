//! OUTR.SITE.DL AC-1..9 and OUTR.SITE.PAGES.BLOG AC-1..6 through the offline site builder.
//! The renderer's own dropped-row check is exercised in site::dl.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_outreach::site::dl;
use roxmltree::{Document, Node};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/site").join(case)
}

fn run(source: &Path, out: &Path, epoch: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
        .args(["site", "build", "--site"])
        .arg(source)
        .arg("--out")
        .arg(out)
        .args(["--revision", "abc123", "--revision-date", "2026-11-17"])
        .env("SOURCE_DATE_EPOCH", epoch)
        .output()
        .unwrap()
}

fn diagnostics(result: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr))
}

fn golden(case: &str, paths: &[&str]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let site = fixture(case);
    for epoch in ["0", "1798761600"] {
        let out = root.path().join(epoch);
        let result = run(&site, &out, epoch);
        assert!(result.status.success(), "{}", diagnostics(&result));
        for path in paths {
            assert_eq!(
                fs::read_to_string(out.join(path)).unwrap(),
                fs::read_to_string(site.join("expected").join(path)).unwrap(),
                "{case} {path}"
            );
        }
    }
    root
}

#[test]
fn downloads_include_exact_manifest_names_urls_and_sha256() {
    let root = golden("dl/ok", &["download/index.html"]);
    let page = fs::read_to_string(root.path().join("0/download/index.html")).unwrap();
    assert_eq!(dl::anchor("v0.1.0"), "release-v0.1.0");
    assert!(page.find("Latest stable").unwrap() < page.find("Latest beta").unwrap());
    for os in ["macos", "windows", "linux"] {
        assert_eq!(page.matches(&format!("https://maven.example/verify/#{os}")).count(), 3);
    }
    for (tag, date) in [("v0.1.0", "2026-10-18"), ("v0.1.0-beta.1", "2026-10-10")] {
        let raw = fs::read(fixture("dl/ok/inputs").join(tag).join("release-manifest.json")).unwrap();
        let CValue::Obj(top) = fid_canon::parse(&raw).unwrap() else { panic!("manifest") };
        let Some(CValue::Arr(items)) = top.get("artefacts") else { panic!("artefacts") };
        let mut expected = BTreeMap::new();
        for item in items {
            let CValue::Obj(file) = item else { panic!("artefact") };
            let text = |key: &str| match file.get(key) {
                Some(CValue::Str(s)) => s.as_str(),
                _ => panic!("field {key}"),
            };
            expected.insert(text("name"), (text("url"), text("sha256")));
        }
        let start = page.find(&format!("<section id=\"release-{tag}\">")).unwrap();
        let end = page[start..].find("</section>").unwrap() + "</section>".len();
        let section = &page[start..start + end];
        assert!(section.contains(date));
        let doc = Document::parse(section).unwrap();
        let mut shown = BTreeMap::new();
        for row in doc.descendants().filter(|n| n.has_tag_name("tr")) {
            if let Some(digest) = row.descendants().find(|n| n.has_tag_name("code")) {
                let link = row.descendants().find(|n| n.has_tag_name("a")).unwrap();
                let pair = (link.attribute("href").unwrap(), digest.text().unwrap());
                assert!(shown.insert(link.text().unwrap(), pair).is_none());
            }
        }
        assert_eq!(shown.len(), 9);
        assert_eq!(shown, expected);
    }
}

#[test]
fn no_release_no_artefact_links() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("out");
    let result = run(&fixture("dl/none"), &out, "1");
    assert!(result.status.success(), "{}", diagnostics(&result));
    let page = fs::read_to_string(out.join("download/index.html")).unwrap();
    assert!(page.contains("No release has been published yet"));
    assert!(!page.contains("https://releases.maven.example"));
}

#[test]
fn malformed_metadata_and_oversized_posts_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path();
    let out = base.join("out");
    let blog = base.join("blog");
    fs::create_dir(&blog).unwrap();
    for file in ["site.toml", "inputs.lock.toml"] {
        fs::copy(fixture("pages/blog/date-mismatch").join(file), base.join(file)).unwrap();
    }
    let path = blog.join("2026-10-01-news.md");
    for (meta, expected) in [
        ("kind = 'news'\nrelease = 'v0.1.0'", "BLOG-RELEASE"),
        ("kind = 'release_notes'\nrelease = '../outside'", "BLOG-RELEASE"),
        ("kind = 'video'", "BLOG-KIND"),
        ("kind = [", "BLOG-FRONT"),
    ] {
        fs::write(&path, format!("+++\ntitle = 'Title'\ndate = 2026-10-01\nsummary = 'Text'\n{meta}\n+++\n")).unwrap();
        let result = run(base, &out, "1");
        assert_eq!(result.status.code(), Some(1), "{}", diagnostics(&result));
        assert!(diagnostics(&result).contains(expected), "{}", diagnostics(&result));
        assert!(!out.exists());
    }
    fs::write(&path, "x".repeat(1024 * 1024 + 1)).unwrap();
    let result = run(base, &out, "1");
    assert_eq!(result.status.code(), Some(2), "{}", diagnostics(&result));
    assert!(!out.exists());
}

fn text<'a>(node: Node<'a, '_>, tag: &str) -> &'a str {
    node.children().find(|n| n.has_tag_name(tag)).unwrap().text().unwrap()
}

#[test]
fn blog_matches_golden_pages_and_ordered_atom_entries() {
    let paths = [
        "blog/index.html",
        "blog/feed.xml",
        "blog/2026-10-19-angles/index.html",
        "blog/2026-10-19-lab/index.html",
        "blog/2026-10-18-v010/index.html",
        "blog/2026-10-09-first/index.html",
    ];
    let root = golden("pages/blog/ok", &paths);
    let out = root.path().join("0");
    let note = fs::read_to_string(out.join(paths[4])).unwrap();
    assert!(note.contains("href=\"../../download/index.html#release-v0.1.0\""));
    let xml = fs::read_to_string(out.join("blog/feed.xml")).unwrap();
    let doc = Document::parse(&xml).unwrap();
    let feed = doc.root_element();
    assert!(feed.has_tag_name(("http://www.w3.org/2005/Atom", "feed")));
    assert_eq!(text(feed, "id"), "https://maven.example/sandbox/blog/");
    assert_eq!(text(feed, "updated"), "2026-10-19T00:00:00Z");
    assert!(!text(feed, "title").is_empty());
    let entries: Vec<_> = feed.children().filter(|n| n.has_tag_name("entry")).collect();
    assert_eq!(entries.len(), 4);
    assert_eq!(text(entries[0], "title"), "Angles & planes");
    assert_eq!(text(entries[0], "summary"), "What does <0.1° mean?");
    for (entry, path) in entries.iter().zip(&paths[2..]) {
        let url = format!("https://maven.example/sandbox/{}", path.trim_end_matches("index.html"));
        let link = entry.children().find(|n| n.has_tag_name("link")).unwrap();
        assert_eq!(text(*entry, "id"), url);
        assert_eq!(link.attribute("href"), Some(url.as_str()));
        assert_eq!(text(*entry, "updated"), format!("{}T00:00:00Z", &path[5..15]));
        assert!(!text(*entry, "title").is_empty());
        assert!(!text(*entry, "summary").is_empty());
    }
}

#[test]
fn invalid_inputs_fail_without_partial_site() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("out");
    for (case, diagnostic) in [
        ("dl/foreign-host", "DL-HOST https://downloads.example.net/v0.1.0/fid.msi v0.1.0"),
        ("dl/http-url", "DL-HOST http://releases.maven.example/v0.1.0/fid.msi v0.1.0"),
        ("dl/no-sig", "DL-NO-SIG v0.1.0"),
        ("pages/blog/date-mismatch", "BLOG-DATE blog/2026-11-01-hello.md"),
        ("pages/blog/unknown-release", "BLOG-RELEASE blog/2026-11-10-v999.md v9.9.9"),
        ("pages/blog/bad-name", "BLOG-NAME blog/Hello World.md"),
    ] {
        let result = run(&fixture(case), &out, "1");
        let output = diagnostics(&result);
        assert_eq!(result.status.code(), Some(1), "{case} {output}");
        assert!(output.contains(diagnostic), "{case} {output}");
        assert!(!out.exists());
    }
}
