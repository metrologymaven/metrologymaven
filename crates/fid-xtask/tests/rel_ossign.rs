//! Acceptance criteria of spec node ECO.REL.SIGN.OSSIGN that need no Windows or macOS. The `packages`
//! workflow has the tools of those two look at packages with test certificates.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::rel::ossign::{
    check, macos_answer, no_entitlements, published, readiness, windows_answer, System, Wanted,
};
use fid_xtask::rel::version::Channel;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("fid-rel-ossign-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("files")).unwrap();
        std::fs::create_dir_all(dir.join("checks")).unwrap();
        Temp(dir)
    }
    fn put(&self, name: &str, content: impl AsRef<[u8]>) {
        std::fs::write(self.0.join(name), content).unwrap();
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wanted(publisher: &str, production: bool) -> Wanted {
    Wanted { publisher: publisher.into(), key: None, production }
}

#[test]
fn an_answer_of_windows_is_read_strictly() {
    let good = "status=Valid\r\npublisher=CN=We, O=We\r\ntimestamp=yes\r\n";
    let we = wanted("CN=We, O=We", true);
    assert_eq!(windows_answer(good, &we), Ok(()));
    for (from, to) in [
        ("Valid", "UnknownError"),
        ("Valid", "HashMismatch"),
        ("Valid", "NotSigned"),
        ("CN=We, O=We", "CN=We, O=We2"),
        ("CN=We, O=We", ""),
        ("timestamp=yes", "timestamp=no"),
        ("timestamp=yes\r\n", ""),
        ("timestamp=yes", "timestamp=yes\r\nmore"),
    ] {
        assert!(windows_answer(&good.replace(from, to), &we).is_err(), "{from} {to}");
    }
    assert_eq!(windows_answer(&good.replace("=yes", "=no"), &wanted("CN=We, O=We", false)), Ok(()));
}

#[test]
fn an_answer_of_macos_is_read_strictly() {
    let good = "Executable=/tmp/fid\nIdentifier=fid\nFormat=Mach-O thin (arm64)\n\
        CodeDirectory v=20500 size=300 flags=0x10000(runtime) hashes=5+2 location=embedded\nSignature size=9000\n\
        Authority=Developer ID Application: We (ABCDE12345)\nTimestamp=22 Dec 2026 at 10:00:00\n\
        TeamIdentifier=ABCDE12345\nSealed Resources=none\n";
    let we = wanted("ABCDE12345", true);
    assert_eq!(macos_answer(good, &we), Ok(()));
    assert_eq!(macos_answer(&good.replace("(runtime)", "(library-validation,runtime)"), &we), Ok(()));
    for (from, to) in [
        ("TeamIdentifier=ABCDE12345", "TeamIdentifier=ABCDE12346"),
        ("TeamIdentifier=ABCDE12345", "TeamIdentifier=not set"),
        ("TeamIdentifier=ABCDE12345\n", ""),
        ("Sealed Resources=none", "TeamIdentifier=OTHER"),
        ("0x10000(runtime)", "0x0(none)"),
        ("(runtime)", "(noruntime)"),
        ("Timestamp=22 Dec 2026 at 10:00:00", "Signed Time=22 Dec 2026 at 10:00:00"),
    ] {
        assert!(macos_answer(&good.replace(from, to), &we).is_err(), "{from} {to}");
    }
    let adhoc = "CodeDirectory v=20400 size=1 flags=0x2(adhoc) hashes=1+0\nSignature=adhoc\nTeamIdentifier=not set\n";
    assert_eq!(macos_answer(adhoc, &wanted("adhoc", false)), Ok(()));
    assert!(macos_answer(adhoc, &wanted("adhoc", true)).is_err());
    assert!(macos_answer(good, &wanted("adhoc", false)).is_err());
}

#[test]
fn without_a_certificate_nothing_passes_for_production() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../release/os-publishers.toml");
    for system in [System::Windows, System::Macos, System::Rpm] {
        assert!(published(&file, system).unwrap_err().contains("no certificate yet"));
    }
    let t = Temp::new("publishers");
    t.put("p.toml", "[windows]\npublisher = \"CN=We\"\n[rpm]\npublisher = \"AB\"\n");
    assert_eq!(published(&t.0.join("p.toml"), System::Windows), Ok(wanted("CN=We", true)));
    assert!(published(&t.0.join("p.toml"), System::Rpm).unwrap_err().contains("no packaging key"));
}

const FILES: [(&str, &str); 6] = [
    ("a.msi", "windows"),
    ("a.zip", "windows"),
    ("a.tar.gz", "macos"),
    ("a.rpm", "ubuntu"),
    ("a.deb", "ubuntu"),
    ("a.msi.spdx.json", ""),
];

/// A release and what the three systems found: everything good.
fn release(t: &Temp) {
    let sha = |s: &str| fid_canon::digest_bytes(s.as_bytes()).to_string().replace("sha256:", "");
    let list: Vec<String> = FILES.iter().map(|(n, os)| format!(r#"{{"name":"{n}","os":"{os}"}}"#)).collect();
    t.put("m.json", format!(r#"{{"artefacts":[{}]}}"#, list.join(",")));
    FILES.iter().for_each(|(n, _)| t.put(&format!("files/{n}"), n));
    for (system, names) in [("windows", &["a.msi", "a.zip"][..]), ("macos", &["a.tar.gz"]), ("rpm", &["a.rpm"])] {
        let rows: Vec<String> =
            names.iter().map(|n| format!(r#"{{"name":"{n}","sha256":"{}","signature":"verified"}}"#, sha(n))).collect();
        let report = format!(r#"{{"files":[{}],"mode":"production","system":"{system}"}}"#, rows.join(","));
        t.put(&format!("checks/os-check-{system}.json"), report);
    }
}

fn result(t: &Temp, channel: Channel) -> (String, bool) {
    let (b, pass) = readiness(channel, &t.0.join("m.json"), &t.0.join("files"), &t.0.join("checks")).unwrap();
    (String::from_utf8(b).unwrap(), pass)
}

#[test]
fn a_release_passes_when_every_file_was_found_good() {
    let t = Temp::new("pass");
    release(&t);
    let (text, pass) = result(&t, Channel::Stable);
    assert!(pass, "{text}");
    for field in ["windows_signatures", "macos_signatures", "rpm_signatures"] {
        assert!(text.contains(&format!("\"{field}\":\"verified\"")), "{text}");
    }
    assert!(text.contains("\"verdict\":\"pass\"") && text.contains("\"mode\":\"production\""));
    assert!(!text.contains("a.deb") && !text.contains("spdx"));
}

/// AC-4 and its like: any gap blocks and is named.
#[test]
fn a_gap_blocks_the_release_and_is_named() {
    type Change = fn(&Temp);
    fn edit(t: &Temp, file: &str, from: &str, to: &str) {
        let path = t.0.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from));
        std::fs::write(path, text.replacen(from, to, 1)).unwrap();
    }
    let cases: [(&str, Change); 7] = [
        ("nobody looked at the files of macos", |t| {
            std::fs::remove_file(t.0.join("checks/os-check-macos.json")).unwrap()
        }),
        ("a.rpm: nobody looked at this file", |t| t.put("files/a.rpm", "changed afterwards")),
        ("a.msi: f2: no timestamp", |t| {
            edit(t, "checks/os-check-windows.json", "\"verified\"", "\"bad\",\"reason\":\"f2: no timestamp\"");
        }),
        ("signed with test certificates", |t| edit(t, "checks/os-check-rpm.json", "production", "test")),
        ("nobody looked at the files of rpm", |t| {
            std::fs::copy(t.0.join("checks/os-check-macos.json"), t.0.join("checks/os-check-rpm.json")).unwrap();
        }),
        ("a.zip: nobody looked at this file", |t| edit(t, "checks/os-check-windows.json", "a.zip", "b.zip")),
        ("the release has no file for rpm", |t| edit(t, "m.json", "a.rpm", "b.deb")),
    ];
    for (why, change) in cases {
        let t = Temp::new("gap");
        release(&t);
        change(&t);
        let (text, pass) = result(&t, Channel::Beta);
        assert!(!pass && text.contains("\"verdict\":\"block\"") && text.contains(why), "{why}: {text}");
    }
}

/// AC-5
#[test]
fn a_nightly_build_passes_and_says_that_it_is_not_signed() {
    let t = Temp::new("nightly");
    release(&t);
    std::fs::remove_dir_all(t.0.join("checks")).unwrap();
    let (text, pass) = result(&t, Channel::Nightly);
    assert!(pass && text.contains("\"unsigned_os\":true") && !text.contains("verified"), "{text}");
}

/// AC-3, with the tools themselves and a key made here: signed, not signed, with another key, changed.
#[test]
fn rpm_accepts_the_packaging_key_and_no_other() {
    let there = |tool: &str| Command::new(tool).arg("--version").output().is_ok();
    if !["gpg", "rpmsign", "rpmkeys"].into_iter().all(there) {
        // Set where the tools have to be there, so that nothing is skipped unseen.
        assert!(std::env::var_os("FID_NEEDS_RPM").is_none(), "gpg or rpm is not here");
        eprintln!("skipped: gpg or rpm is not here");
        return;
    }
    let t = Temp::new("rpm");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pkg = root.join("fixtures/rel/pkglinux");
    let made = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["rel", "pkg-linux", "--package", "fid-verify", "--plan"])
        .arg(pkg.join("plan.json"))
        .arg("--bin")
        .arg(pkg.join("bin"))
        .arg("--registration")
        .arg(pkg.join("registration.toml"))
        .arg("--metadata")
        .arg(root.join("fixtures/rel/notices/metadata.json"))
        .arg("--out")
        .arg(t.0.join("made"))
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let rpm = std::fs::read_dir(t.0.join("made")).unwrap().map(|e| e.unwrap().path());
    let rpm = std::fs::read(rpm.into_iter().find(|p| p.extension().is_some_and(|e| e == "rpm")).unwrap()).unwrap();

    // Short, since the agent of gpg has a socket in it.
    let home = PathBuf::from(format!("/tmp/fid-gpg-{}", std::process::id()));
    std::fs::create_dir(&home).unwrap();
    Command::new("chmod").arg("700").arg(&home).status().unwrap();
    let gpg = |args: &[&str]| {
        let o = Command::new("gpg").arg("--batch").args(args).env("GNUPGHOME", &home).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    };
    let mut keys = Vec::new();
    for who in ["one", "two"] {
        gpg(&["--quiet", "--passphrase", "", "--quick-gen-key", &format!("TEST {who}"), "rsa2048", "sign", "1d"]);
        t.put(&format!("{who}.asc"), gpg(&["--armor", "--export", &format!("TEST {who}")]));
        let shown = String::from_utf8(gpg(&["--with-colons", "--list-keys", &format!("TEST {who}")])).unwrap();
        let line = shown.lines().find_map(|l| l.strip_prefix("fpr:")).unwrap();
        keys.push(line.trim_matches(':').to_string());
    }
    let sign = |file: &str, who: &str| {
        let o = Command::new("rpmsign")
            .args(["--define", &format!("_gpg_name TEST {who}"), "--addsign"])
            .arg(t.0.join(file))
            .env("GNUPGHOME", &home)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    for f in ["good", "bare", "other", "changed"] {
        t.put(&format!("files/{f}.rpm"), &rpm);
    }
    sign("files/good.rpm", "one");
    sign("files/other.rpm", "two");
    sign("files/changed.rpm", "one");
    // What the tool itself signs is the approved package with another signature.
    for f in ["good", "other"] {
        let signed = std::fs::read(t.0.join(format!("files/{f}.rpm"))).unwrap();
        assert!(signed != rpm);
        assert_eq!(fid_xtask::rel::same::compare("a.rpm", &rpm, &signed), Ok(()));
    }
    let mut b = std::fs::read(t.0.join("files/changed.rpm")).unwrap();
    *b.last_mut().unwrap() ^= 1;
    t.put("files/changed.rpm", b);
    let _ = Command::new("gpgconf").args(["--kill", "gpg-agent"]).env("GNUPGHOME", &home).status();
    std::fs::remove_dir_all(&home).unwrap();

    let list = ["good", "bare", "other", "changed"].map(|f| format!(r#"{{"name":"{f}.rpm","os":"ubuntu"}}"#));
    t.put("m.json", format!(r#"{{"artefacts":[{}]}}"#, list.join(",")));
    let one = Wanted { publisher: keys[0].clone(), key: Some(t.0.join("one.asc")), production: false };
    let found = check(System::Rpm, &t.0.join("m.json"), &t.0.join("files"), &one).unwrap();
    let text = String::from_utf8(found).unwrap();
    assert_eq!(text.matches("\"signature\":\"verified\"").count(), 1, "{text}");
    let good = text.find("good.rpm").unwrap();
    assert!(text[good..].contains("\"signature\":\"verified\""), "{text}");
    // The fingerprint and the key have to belong together.
    let mixed = Wanted { publisher: keys[1].clone(), ..one };
    assert!(check(System::Rpm, &t.0.join("m.json"), &t.0.join("files"), &mixed).is_err());
}

#[test]
fn entitlements_are_refused() {
    assert_eq!(no_entitlements(true, ""), Ok(()));
    assert_eq!(no_entitlements(true, "\n"), Ok(()));
    let list = "<?xml version=\"1.0\"?><plist><dict><key>com.apple.security.cs.disable-library-validation</key><true/>";
    assert!(no_entitlements(true, list).is_err());
    assert!(no_entitlements(false, "").is_err());
}
