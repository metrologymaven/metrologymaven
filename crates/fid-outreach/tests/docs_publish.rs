//! OUTR.DOCS.FRAME.ED and OUTR.DOCS.FRAME.BUNDLE, including a real docs-build run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::tempdir;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/docs").join(name)
}

fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, current: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(current).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(path.strip_prefix(root).unwrap().into(), fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn copy_site(site: &Path) {
    for (rel, bytes) in files(&fixture("ed/site")) {
        let path = site.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

fn run(args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fid-outreach")).args(args).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(code), "{args:?}\n{text}");
    text
}

fn editions(site: &Path, support: &Path, code: i32) -> String {
    run(&["docs-editions", "--json", "--site", site.to_str().unwrap(), "--support", support.to_str().unwrap()], code)
}

#[test]
fn editions_update_notices_and_retire_a_stale_alias() {
    let tmp = tempdir().unwrap();
    let site = tmp.path();
    copy_site(site);
    let read = |p: &str| fs::read_to_string(site.join(p)).unwrap();
    let result = editions(site, &fixture("ed/support.toml"), 0);
    assert!(result.contains(r#""latest":"v0.2.0""#));
    let alias = read("latest/index.html");
    assert!(alias.contains("url=../v0.2.0/index.html"));
    assert!(alias.contains("href=\"../v0.2.0/index.html\""));
    let list = read("versions.html");
    let (current, archive) = list.split_once("<h2>Archive</h2>").unwrap();
    assert!(current.contains("<h2>Supported</h2>"));
    assert!(current.find("v0.3.0-beta.1").unwrap() < current.find("v0.2.0").unwrap());
    assert!(archive.contains("v0.1.0") && !current.contains("v0.1.0"));
    assert!(read("v0.1.0/book/units.html").contains("href=\"../../latest/index.html\""));
    assert!(read("v0.1.0/index.html").contains("Edition v0.1.0 is no longer supported."));
    assert!(read("v0.2.0/index.html").contains("<!-- edition-notice:begin --><!-- edition-notice:end -->"));
    let before = files(site);
    assert_eq!(editions(site, &fixture("ed/support.toml"), 0), result);
    assert_eq!(files(site), before);
    assert!(editions(site, &fixture("ed/beta-only.toml"), 1).contains("no_stable_edition"));
    assert!(!site.join("latest").exists());
    assert!(read("v0.1.0/book/units.html").contains("href=\"../../versions.html\""));
    assert!(read("v0.2.0/index.html").contains("Edition v0.2.0 is no longer supported."));
    editions(site, &fixture("ed/support.toml"), 0);
    assert_eq!(files(site), before);
}

#[test]
fn newest_by_semver_skips_pre_releases_and_missing_editions() {
    let tmp = tempdir().unwrap();
    let site = tmp.path();
    let mut toml = String::new();
    for tag in ["v1.2.0", "v1.10.0", "v2.0.0-rc.1", "v3.0.0"] {
        toml.push_str(&format!("[[release]]\ntag = '{tag}'\nchannel = 'stable'\nsupported = true\n"));
        if tag != "v3.0.0" {
            fs::create_dir(site.join(tag)).unwrap();
            fs::write(site.join(tag).join("index.html"), "<!-- edition-notice -->").unwrap();
        }
    }
    let support = site.join("support.toml");
    fs::write(&support, &toml).unwrap();
    let result = editions(site, &support, 1);
    assert!(result.contains("edition_not_in_site v3.0.0"));
    assert!(result.contains(r#""latest":"v1.10.0""#));
    fs::write(&support, toml.repeat(2)).unwrap();
    let before = files(site);
    assert!(editions(site, &support, 2).contains("support_parse"));
    assert_eq!(files(site), before);
}

fn bundle(edition: &Path, out: &Path, code: i32) -> String {
    run(&["docs-bundle", "--edition", edition.to_str().unwrap(), "--out", out.to_str().unwrap()], code)
}

#[test]
fn static_only_and_absolute_link_checks_precede_output() {
    let tmp = tempdir().unwrap();
    let out = tmp.path().join("dist");
    assert!(bundle(&fixture("bundle/php"), &out, 1).contains("not_static x.php"));
    let edition = tmp.path().join("v0.2.0");
    fs::create_dir(&edition).unwrap();
    for target in ["/index.html", "//docs.metrologymaven.io/", "HTTPS://docs.metrologymaven.io:443/x", "file:///x"] {
        fs::write(edition.join("index.html"), format!("<p>Page</p>\n<A HREF='{target}'>test</A>")).unwrap();
        assert!(bundle(&edition, &out, 1).contains("absolute_link index.html:2"));
        assert!(!out.exists());
    }
    fs::write(edition.join("index.html"), "<a href='https://example.org/'>Source</a>").unwrap();
    bundle(&edition, &out, 0);
}

#[test]
fn reproducible_zip_with_verified_checksum_and_static_search() {
    let tmp = tempdir().unwrap();
    let site = tmp.path().join("site");
    let edition = site.join("v0.2.0");
    let out = tmp.path().join("out");
    run(
        &[
            "docs-build",
            "--src",
            fixture("frame/src").to_str().unwrap(),
            "--ref",
            fixture("frame/ref").to_str().unwrap(),
            "--release",
            "v0.2.0",
            "--out",
            site.to_str().unwrap(),
        ],
        0,
    );
    let result = bundle(&edition, &out, 0);
    let bytes = fs::read(out.join("docs-v0.2.0.zip")).unwrap();
    let checksum = format!("{:x}  docs-v0.2.0.zip\n", Sha256::digest(&bytes));
    assert_eq!(result, checksum);
    assert_eq!(fs::read_to_string(out.join("docs-v0.2.0.zip.sha256")).unwrap(), checksum);
    let before = files(&out);
    bundle(&edition, &out, 0);
    assert_eq!(files(&out), before);
    // Use an independent reader to check the central directory, CRCs and every inflated byte.
    let verify = r#"
import pathlib, sys, zipfile
source = pathlib.Path(sys.argv[1])
with zipfile.ZipFile(sys.argv[2]) as z:
    expected = {'docs-v0.2.0/' + p.relative_to(source).as_posix(): p for p in source.rglob('*') if p.is_file()}
    assert z.namelist() == sorted(expected)
    assert {'docs-v0.2.0/' + f for f in ('index.html', 'search.html', 'search.js', 'search-index.js')} <= expected.keys()
    for e in z.infolist():
        assert e.date_time == (1980, 1, 1, 0, 0, 0) and not e.extra
        assert e.external_attr >> 16 == 0o100644 and e.compress_type == zipfile.ZIP_DEFLATED
        assert z.read(e) == expected[e.filename].read_bytes()
"#;
    let python = if cfg!(windows) { "python" } else { "python3" };
    assert!(Command::new(python)
        .args(["-c", verify])
        .arg(edition)
        .arg(out.join("docs-v0.2.0.zip"))
        .status()
        .unwrap()
        .success());
}
