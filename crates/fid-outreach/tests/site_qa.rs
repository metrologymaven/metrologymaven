//! Browser integration runs on machines with the pinned executable.
//! cargo test -p fid-outreach --test site_qa -- --include-ignored --test-threads=1
#![allow(clippy::unwrap_used)]
use fid_outreach::qa::{
    canonical,
    crawl::{self, Options},
    run,
};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/site/qa").join(name)
}
fn options(root: &str) -> Options {
    Options {
        root: fixture("crawl").join(root),
        pages: None,
        public_origin: Some("https://site.example".into()),
        browser: None,
    }
}
fn browser_version() -> String {
    include_str!("../../../site/qa-browser.toml").parse::<toml::Table>().unwrap()["version"]
        .as_str()
        .unwrap()
        .to_owned()
}
#[test]
fn config_is_strict_before_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("site-qa.toml");
    let clean = fs::read_to_string(fixture("run/clean/site-qa.toml")).unwrap();
    for (from, to, key) in [
        ("root = \"dist\"", "", "root"),
        ("size_budget_kb = 500", "size_budget_kb = false", "size_budget_kb"),
        (
            "size_overrides = []",
            "size_overrides = [{page=\"index.html\",budget_kb=700,reason=\" \"}]",
            "size_overrides",
        ),
        ("public_origin = \"https://site.example\"", "public_origin = 7", "public_origin"),
        ("lint_sources = [\"src/**/*.md\"]", "lint_sources = \"src.md\"", "lint_sources"),
    ] {
        fs::write(&config, clean.replace(from, to)).unwrap();
        assert!(matches!(run::run(&config),Err(reason) if reason==format!("QA-CONFIG {key}")));
    }
}

#[test]
#[ignore = "requires the browser in site/qa-browser.toml"]
fn audit_intercepts_requests_before_the_proxy_and_has_stable_logs() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stopped = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&stopped);
    let proxy = thread::spawn(move || {
        let mut received = Vec::new();
        while !done.load(Ordering::Relaxed) {
            if let Ok((mut conn, _)) = listener.accept() {
                let _ = conn.set_read_timeout(Some(Duration::from_millis(100)));
                let mut buf = [0u8; 4096];
                let n = conn.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                if request.contains(".example") || request.contains("http://127.0.0.1:") {
                    received.push(request.into_owned());
                }
                let _ = conn.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else {
                thread::sleep(Duration::from_millis(5));
            }
        }
        received
    });
    let version = browser_version();
    let audit = |name: &str| crawl::run_pinned(&options(name), &version, Some(addr)).unwrap();
    let clean = audit("clean");
    assert_eq!(clean.pages.len(), 5);
    assert!(clean.findings().is_empty());
    for page in &clean.pages {
        assert_eq!(page.status, 200);
        assert!(page.requests.iter().any(|r| r.kind == "Font" && r.bytes > 0));
        assert!(page.requests.iter().all(|r| r.own_origin));
    }
    assert_eq!(canonical(&clean.json()).unwrap(), canonical(&audit("clean").json()).unwrap());
    for (fixture, url) in [
        ("font-cdn", "https://fonts.example.com/css"),
        ("script-beacon", "https://stats.example.net/hit"),
        ("lazy-image", "https://image.example.org/lazy.svg"),
    ] {
        let report = audit(fixture);
        let failures = report.findings();
        assert_eq!(failures.len(), 1, "{report:?}");
        assert_eq!(failures[0]["url"], url);
        let initiator = &failures[0]["initiator"];
        if fixture == "font-cdn" {
            assert_eq!(initiator["type"], "parser");
            assert_eq!(initiator["line"], 2);
        }
        if fixture == "script-beacon" {
            assert_eq!(initiator["url"], "/send.js");
        }
    }
    let public = audit("public-origin");
    assert!(public.findings().is_empty());
    assert!(public.pages[0].requests.iter().any(|r| r.url == "https://site.example/app.js" && r.bytes > 0));
    assert!(
        matches!(crawl::run_pinned(&options("clean"),"0.0.0",Some(addr)),Err(msg) if msg.starts_with("CRAWL-BROWSER"))
    );
    stopped.store(true, Ordering::Relaxed);
    assert!(proxy.join().unwrap().is_empty());
}

fn expect_gates(config: &Path, statuses: [&str; 4], exit: u8) -> Value {
    let report = run::run(config).unwrap();
    assert_eq!(report.exit, exit, "{}", report.value);
    let gates = report.value["gates"].as_array().unwrap();
    assert_eq!(gates.len(), 4);
    for (gate, status) in gates.iter().zip(statuses) {
        assert_eq!(gate["status"], status, "{}", report.value);
    }
    report.value
}

#[test]
#[ignore = "requires the browser in site/qa-browser.toml"]
fn run_all_gates_and_exact_byte_budget() {
    let clean = fixture("run/clean/site-qa.toml");
    let first = expect_gates(&clean, ["pass"; 4], 0);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let dist = root.join("other-root");
    fs::create_dir_all(&dist).unwrap();
    let note = root.join("note.md");
    fs::write(&note, "Our fit is certified.").unwrap();
    let rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fid-brand-lint/rules/claim-rules.toml");
    let config = root.join("site-qa.toml");
    let raw = fs::read_to_string(&clean)
        .unwrap()
        .replace("\"dist\"", "\"other-root\"")
        .replace("https://site.example", "https://second.example")
        .replace("src/**/*.md", "note.md")
        .replace("../../../../../../crates/fid-brand-lint/rules/claim-rules.toml", &rules.to_string_lossy())
        .replace("../../a11y/clean/tokens.json", &fixture("a11y/clean/tokens.json").to_string_lossy())
        .replace("suppressions.json", &fixture("run/clean/suppressions.json").to_string_lossy())
        .replace('\\', "/");
    fs::write(&config, &raw).unwrap();
    for name in ["index.html", "style.css", "logo.svg"] {
        fs::copy(fixture("run/clean/dist").join(name), dist.join(name)).unwrap();
    }
    let lint = expect_gates(&config, ["pass", "pass", "fail", "pass"], 1);
    assert_eq!(lint["gates"][2]["findings"][0]["rule"], "CL001");
    assert_eq!(lint, expect_gates(&config, ["pass", "pass", "fail", "pass"], 1));
    assert_ne!(first["config_sha256"], lint["config_sha256"]);
    fs::write(&note, "Release notes.").unwrap();
    let font = fs::read(fixture("crawl/clean/abc.ttf")).unwrap();
    let mut css = fs::read_to_string(dist.join("style.css")).unwrap();
    css.push_str("@font-face{font-family:Audit;src:url(abc.ttf)}h1{font-family:Audit}/*");
    css.push_str(&"x".repeat(620_000 - css.len() - font.len() - 2));
    css.push_str("*/");
    fs::write(dist.join("abc.ttf"), font).unwrap();
    fs::write(dist.join("style.css"), css).unwrap();
    let svg = fs::read_to_string(dist.join("logo.svg")).unwrap();
    fs::write(dist.join("logo.svg"), format!("{svg}<!--{}-->", "x".repeat(3_000_000))).unwrap();
    let heavy = expect_gates(&config, ["pass", "pass", "pass", "fail"], 1);
    let expected = 620_000 + dist.join("index.html").metadata().unwrap().len();
    assert_eq!(heavy["gates"][3]["findings"][0]["bytes"], expected);
    let override_cfg = raw.replace(
        "size_overrides = []",
        "size_overrides = [{page=\"index.html\",budget_kb=700,reason=\"type specimen\"}]",
    );
    fs::write(&config, override_cfg).unwrap();
    let valid = expect_gates(&config, ["pass"; 4], 0);
    assert_eq!(valid["overrides"][0]["reason"], "type specimen");
}
