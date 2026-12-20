#![allow(clippy::unwrap_used)]
use fid_outreach::site::host::serve_check;
use std::{fs, path::PathBuf};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/site").join(name)
}
#[test]
fn portable_and_sorted() {
    for prefix in ["/", "/mirror/site/"] {
        let report = serve_check(&fixture("build/expected"), prefix).unwrap();
        assert!(report.checked > 0);
        assert!(report.failures.is_empty(), "{report:?}");
    }
    let root = fixture("host/broken");
    let a = serve_check(&root, "/mirror/site/").unwrap();
    assert_eq!(
        a.failures,
        vec![
            ("docs/index.html".into(), "../missing/index.html".into(), 404),
            ("style.css".into(), "fonts/x.woff2".into(), 404)
        ]
    );
    assert_eq!(a, serve_check(&root, "/mirror/site/").unwrap());
    assert_eq!(serve_check(&fixture("host/absolute"), "/").unwrap().exit(), 0);
    assert_eq!(
        serve_check(&fixture("host/absolute"), "/mirror/site/").unwrap().failures,
        vec![("index.html".into(), "/apps/".into(), 404)]
    );
}

#[test]
fn local_styles_srcset_and_escaped_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("index.html"),r##"<img srcset="good.svg 1x, gone.svg 2x" style="background:url('missing.png')"><a href="#id">anchor</a><a href="//off.invalid">remote</a><a href="..%2Foutside">escape</a><style>@import 'missing.css';</style>"##).unwrap();
    fs::write(root.join("good.svg"), "<svg/>").unwrap();
    fs::write(root.join("ok.css"), r#"/*url(ignored)*/ body{background:url(good.svg);content:"url(ignored)"}"#)
        .unwrap();
    let report = serve_check(root, "/").unwrap();
    assert_eq!(report.checked, 5);
    assert_eq!(
        report.failures.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(),
        ["..%2Foutside", "gone.svg", "missing.css", "missing.png"]
    );
}
#[test]
fn guide_matches_ci() {
    let guide = include_str!("../../../site/SELF-HOSTING.md");
    let ci = include_str!("../../../.github/workflows/site.yml");
    for token in ["python site/build.py", "index.html", "build-manifest.json", "## Optional headers"] {
        assert!(guide.contains(token));
    }
    for line in guide.lines().filter(|s| {
        s.starts_with("cargo run --locked -p fid-outreach -- site serve-check") || s.starts_with("python site/")
    }) {
        assert!(ci.contains(line));
    }
}
