//! CLI acceptance and negative cases for OUTR.SITE.CLAIM and OUTR.SITE.GEN.BUILD.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::{parse, CValue};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr")
}

fn cap(dir: &Path, out: &Path, code: i32) -> Vec<u8> {
    let r = Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
        .current_dir(dir)
        .args(["cap-check", "--parity", "parity.json", "--src", "pages", "--json", "--out"])
        .arg(out)
        .output()
        .unwrap();
    assert_eq!(r.status.code(), Some(code), "{r:?}");
    if code == 2 {
        assert!(!out.exists());
        assert!(String::from_utf8_lossy(&r.stderr).contains("parity.json"));
    } else {
        assert_eq!(fs::read(out).unwrap().as_slice(), r.stdout.strip_suffix(b"\n").unwrap());
    }
    r.stdout
}

#[test]
fn capability_diagnostics_and_exit_codes() {
    let tmp = tempfile::tempdir().unwrap();
    let check = |name: &str, code| cap(&fixtures().join("claim").join(name), &tmp.path().join(name), code);
    assert_eq!(check("ok", 0), b"{\"findings\":[],\"release\":\"v0.1.0\"}\n");
    for (name, file, line, id, kind) in [
        ("not-live", "pages/network.md", 3, "SA.NET.02", "not_live"),
        ("unknown", "pages/unknown.md", 1, "XX.YY.99", "unknown_capability"),
        ("html", "pages/inspect.html", 2, "GOM.ALN.04", "not_live"),
    ] {
        let json = check(name, 1);
        assert_eq!(json, check(name, 1));
        assert_eq!(String::from_utf8(json).unwrap(),
            format!("{{\"findings\":[{{\"file\":\"{file}\",\"id\":\"{id}\",\"kind\":\"{kind}\",\"line\":{line},\"release\":\"v0.1.0\"}}],\"release\":\"v0.1.0\"}}\n"));
    }
    assert!(check("bad-parity", 2).is_empty());
}

#[test]
fn malformed_multiple_and_ambiguous_claims_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("pages")).unwrap();
    let parity = dir.join("parity.json");
    fs::write(&parity, r#"{"release":"v1","rows":[]}"#).unwrap();
    fs::write(dir.join("pages/z.html"), "<span data-cap=noquotes>").unwrap();
    fs::write(dir.join("pages/a.md"), "<!-- cap: ZZ.1 --> <!-- cap: AA.2 -->\n<!-- cap: oops -->\n<!-- cap: XX.YY.00")
        .unwrap();
    let json = cap(dir, &dir.join("out"), 1);
    let CValue::Obj(obj) = parse(&json).unwrap() else { panic!() };
    let CValue::Arr(rows) = &obj["findings"] else { panic!() };
    assert_eq!(rows.len(), 5);
    let text = String::from_utf8(json).unwrap();
    assert!(text.find("AA.2").unwrap() < text.find("ZZ.1").unwrap());
    assert_eq!(text.matches("malformed_tag").count(), 3);
    fs::write(parity, r#"{"release":"v1","rows":[{"seed_id":"ZZ.1","live":true},{"seed_id":"ZZ.1","live":false}]}"#)
        .unwrap();
    cap(dir, &dir.join("bad"), 2);
}

fn build(site: &Path, out: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
        .args(["site", "build", "--site"])
        .arg(site)
        .arg("--out")
        .arg(out)
        .args(["--revision", "abc123", "--revision-date", "2026-11-17"])
        .output()
        .unwrap()
}

fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(path) = todo.pop() {
        for item in fs::read_dir(path).unwrap() {
            let path = item.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                files.insert(path.strip_prefix(root).unwrap().to_owned(), fs::read(path).unwrap());
            }
        }
    }
    files
}

#[test]
fn deterministic_static_site() {
    let root = fixtures().join("site/build");
    let tmp = tempfile::tempdir().unwrap();
    let reversed = tmp.path().join("reversed");
    for (name, bytes) in tree(&root.join("minimal")).into_iter().rev() {
        let path = reversed.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let expected = tree(&root.join("expected"));
    for (i, src) in [root.join("minimal"), reversed].iter().enumerate() {
        let out = tmp.path().join(i.to_string());
        let r = build(src, &out);
        assert!(r.status.success(), "{r:?}");
        let actual = tree(&out);
        assert_eq!(actual.keys().collect::<Vec<_>>(), expected.keys().collect::<Vec<_>>());
        for (file, bytes) in &actual {
            assert_eq!(bytes, &expected[file], "{}", file.display());
            if file.extension().is_some_and(|s| s == "html") {
                let html = std::str::from_utf8(bytes).unwrap();
                assert!(html.contains("abc123") && html.contains("build-manifest.json"));
                assert!(!html.contains("href=\"/") && !html.contains("://"));
            }
        }
        let r = build(src, &out);
        assert_eq!(r.status.code(), Some(1));
        assert_eq!(tree(&out), actual);
    }
}

#[test]
fn failed_builds_never_publish_partial_output() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    for (name, detail) in [
        ("bad-ext", "deploy.php"),
        ("claim-fail", "not_live SA.NET.02"),
        ("literal-colour", "#ff0000"),
        ("collision", "download/index.html: Markdown and download"),
    ] {
        let r = build(&fixtures().join("site/build").join(name), &out);
        assert_eq!(r.status.code(), Some(1), "{r:?}");
        assert!(String::from_utf8_lossy(&r.stderr).contains(detail), "{r:?}");
        assert!(!out.exists());
    }
    let src = tmp.path().join("site");
    fs::create_dir_all(src.join("pages")).unwrap();
    fs::write(src.join("inputs.lock.toml"), "").unwrap();
    for url in ["/absolute", "//foreign", "javascript:alert(1)", "https://other.example/"] {
        fs::write(src.join("pages/index.html"), format!("+++\ntitle = \"Unsafe\"\n+++\n<a href=\"{url}\">Bad</a>"))
            .unwrap();
        assert_eq!(build(&src, &out).status.code(), Some(1), "{url}");
        assert!(!out.exists());
    }
    fs::write(src.join("pages/index.html"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    assert_eq!(build(&src, &out).status.code(), Some(2));
    assert!(!out.exists());
}
