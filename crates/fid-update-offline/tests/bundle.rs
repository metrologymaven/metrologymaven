//! Acceptance criteria of spec node PLAT.DEPLOY.UPDATE.VERIFY over `fixtures/plat/deploy/update/`
//! (test keys, written by `make_fixtures.py`). AC-5, the run without a network, is
//! `the_check_needs_no_network` and REQ-006's `no_network_crate_is_linked`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::to_canonical_bytes;
use fid_platform_core::matrix::{Arch, OsFamily};
use fid_sign_core::PublicKey;
use fid_types::Digest;
use fid_update_offline::bundle::{verify, verify_with, BundleFiles, FileReason, Folder, Installed, Refusal};
use fid_update_offline::keys::{KeyClass, KeySet};
use semver::Version;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plat/deploy/update").join(name)
}

fn trusted() -> KeySet {
    let pem = std::fs::read_to_string(fixture("keys/A.pem")).unwrap();
    KeySet::from_installed([(KeyClass::Release, PublicKey::from_pem(&pem).unwrap())])
}

fn installed(version: &str) -> Installed {
    Installed { version: Version::parse(version).unwrap(), os: OsFamily::Windows, arch: Arch::X86_64 }
}

fn check(name: &str, version: &str) -> Result<(String, usize), Refusal> {
    verify(&fixture(name), &trusted(), &installed(version), false)
        .map(|b| (b.manifest.version.to_string(), b.manifest.files.len()))
}

fn mismatch(relpath: &str, reason: FileReason) -> Refusal {
    Refusal::FileMismatch { relpath: relpath.into(), reason }
}

/// AC-1, and the same bundle signed by a key that replaced a key that replaced the shipped one.
#[test]
fn ac1_a_genuine_bundle_verifies() {
    for name in ["ok", "ok-rotated"] {
        assert_eq!(check(name, "1.2.0"), Ok(("1.3.0".into(), 4)), "{name}");
    }
    for name in ["rotated-too-early", "rotated-passed-on"] {
        assert_eq!(check(name, "1.2.0"), Err(Refusal::SignatureInvalid), "{name}");
    }
    // One signature that may sign the version is enough, wherever its key sorts.
    let key = |n: &str| PublicKey::from_pem(&std::fs::read_to_string(fixture(n)).unwrap()).unwrap().fingerprint();
    let mut before = 0;
    for n in ["B", "C", "D"] {
        before += usize::from(key(&format!("keys/{n}.pem")) < key("keys/A.pem"));
        let name = format!("two-signatures-{}", n.to_lowercase());
        assert_eq!(check(&name, "1.2.0"), Ok(("1.3.0".into(), 4)), "{name}");
    }
    assert!((1..3).contains(&before), "both orders are needed");
}

/// AC-2: a changed byte, and files that are missing or not listed.
#[test]
fn ac2_every_file_must_match() {
    assert_eq!(check("tampered-file", "1.2.0"), Err(mismatch("app/fid.exe", FileReason::Digest)));
    assert_eq!(check("extra-file", "1.2.0"), Err(mismatch("app/extra.dll", FileReason::Unlisted)));
}

/// A bundle that records what is opened.
struct Recorded(Folder, RefCell<Vec<String>>);

impl BundleFiles for Recorded {
    fn envelope(&self) -> std::io::Result<Vec<u8>> {
        self.1.borrow_mut().push("envelope".into());
        self.0.envelope()
    }
    fn list(&self) -> Result<Vec<String>, String> {
        self.1.borrow_mut().push("list".into());
        let mut files = self.0.list()?;
        files.retain(|f| f != "app/licences/LICENSE.md");
        Ok(files)
    }
    fn hash(&self, relpath: &str) -> Option<(Digest, u64)> {
        self.1.borrow_mut().push(relpath.into());
        self.0.hash(relpath)
    }
}

/// AC-3: nothing but the envelope is opened before its signature holds.
#[test]
fn ac3_a_bad_signature_stops_before_any_file() {
    for (name, refusal) in [
        ("unsigned", Refusal::SignatureMissing),
        ("signed-by-unknown", Refusal::SignatureInvalid),
        ("wrong-type", Refusal::WrongPayloadType),
    ] {
        let files = Recorded(Folder(fixture(name)), RefCell::default());
        let r = verify_with(&files, &fixture(name), &trusted(), &installed("1.2.0"), false);
        assert_eq!(r, Err(refusal), "{name}");
        assert_eq!(*files.1.borrow(), ["envelope"], "{name}");
    }
    // A genuine one: files in byte order, up to the first that does not match (here a missing one).
    let files = Recorded(Folder(fixture("ok")), RefCell::default());
    let r = verify_with(&files, &fixture("ok"), &trusted(), &installed("1.2.0"), false);
    assert_eq!(r, Err(mismatch("app/licences/LICENSE.md", FileReason::Missing)));
    assert_eq!(*files.1.borrow(), ["envelope", "list", "app/fid.exe"]);
}

/// AC-4 and REQ-004: versions and platform.
#[test]
fn ac4_versions_and_platform() {
    assert_eq!(check("ok", "1.4.0"), Err(Refusal::Downgrade));
    assert_eq!(check("ok", "1.3.0"), Err(Refusal::SameVersion));
    assert_eq!(check("ok", "1.0.9"), Err(Refusal::NotUpgradableFrom));
    // A beta counts as its release, but is below a range that begins there.
    assert_eq!(check("ok", "1.2.0-beta.1"), Ok(("1.3.0".into(), 4)));
    for below in ["1.1.0-beta.1", "1.0.9-beta.1"] {
        assert_eq!(check("ok", below), Err(Refusal::NotUpgradableFrom), "{below}");
    }
    let back = verify(&fixture("ok"), &trusted(), &installed("1.4.0"), true).unwrap();
    assert_eq!(back.manifest.version.to_string(), "1.3.0");
    for other in [
        Installed { os: OsFamily::Ubuntu, ..installed("1.2.0") },
        Installed { arch: Arch::Aarch64, ..installed("1.2.0") },
    ] {
        assert_eq!(verify(&fixture("ok"), &trusted(), &other, true), Err(Refusal::WrongPlatform));
    }
}

/// REQ-007: a signed manifest that names a path outside the bundle is malformed.
#[test]
fn a_path_outside_the_bundle_is_malformed() {
    let r = check("bad-path", "1.2.0").unwrap_err();
    assert_eq!(r.code(), "Malformed", "{r:?}");
}

/// REQ-006 and AC-5: the whole check runs in a process that has no network at all.
#[cfg(target_os = "linux")]
#[test]
fn the_check_needs_no_network() {
    use std::process::Command;
    const INNER: &str = "FID_UPDATE_OFFLINE_INNER";
    if std::env::var_os(INNER).is_some() {
        let err = std::net::TcpStream::connect("192.0.2.1:9").unwrap_err();
        assert_eq!(err.raw_os_error(), Some(101), "the sandbox has a network: {err}");
        assert_eq!(check("ok", "1.2.0"), Ok(("1.3.0".into(), 4)));
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let test = ["--exact", "the_check_needs_no_network", "--nocapture"];
    let run = |program: &str, args: &[&str]| {
        let mut c = Command::new(program);
        c.args(args).arg("env").arg(format!("{INNER}=1")).arg(&exe).args(test).output()
    };
    // Unprivileged where the system allows it, else through sudo, as `net_guard_suite` does.
    let first = run("unshare", &["-r", "-n", "--"]).unwrap();
    let ok = first.status.success() || run("sudo", &["-n", "unshare", "--net", "--"]).is_ok_and(|o| o.status.success());
    assert!(ok, "{}{}", String::from_utf8_lossy(&first.stdout), String::from_utf8_lossy(&first.stderr));
}

/// REQ-006: no crate that talks to a network is in the tree.
#[test]
fn no_network_crate_is_linked() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let args = ["tree", "--offline", "-e", "normal", "--prefix", "none", "--manifest-path", manifest];
    let out = std::process::Command::new(cargo).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let tree = String::from_utf8(out.stdout).unwrap();
    for name in ["fid-net", "ureq", "rustls", "hyper", "reqwest", "curl", "mio", "socket2", "tokio"] {
        assert!(!tree.lines().any(|l| l.split(' ').next() == Some(name)), "{name} is linked");
    }
}

/// AC-6: the result is the same document each time.
#[test]
fn ac6_results_are_deterministic() {
    let run = |name: &str| match verify(&fixture(name), &trusted(), &installed("1.2.0"), false) {
        Ok(b) => String::from_utf8(to_canonical_bytes(&b.to_cvalue()).unwrap()).unwrap(),
        Err(r) => String::from_utf8(to_canonical_bytes(&r.to_cvalue()).unwrap()).unwrap(),
    };
    assert_eq!(run("tampered-file"), run("tampered-file"));
    assert_eq!(
        run("tampered-file"),
        r#"{"refusal":{"check":"FileMismatch","reason":"digest","relpath":"app/fid.exe"},"status":"refused"}"#
    );
    assert!(run("ok").contains(r#""status":"verified","version":"1.3.0""#));
}
