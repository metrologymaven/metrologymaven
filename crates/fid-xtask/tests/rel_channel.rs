//! Acceptance criteria of spec node ECO.REL.PROC.CHANNEL. Expected files come from
//! `fixtures/rel/channel/make_fixtures.py`, which also checks them against the JSON Schemas.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> String {
    format!("{}/../../fixtures/rel/channel/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("fid-rel-channel-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rel(args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_fid-xtask")).arg("rel").args(args).output().unwrap();
    (o.status.code().unwrap(), String::from_utf8(o.stderr).unwrap())
}

fn promote(case: &str) -> (i32, String) {
    let (history, issues) = (fixture(&format!("{case}/history.json")), fixture(&format!("{case}/issues.json")));
    rel(&["promote-check", "--tag", "v1.4.0", "--history", &history, "--issues", &issues])
}

/// AC-1, AC-2, AC-3 and the other refusals of a promotion.
#[test]
fn a_beta_becomes_stable_after_its_soak() {
    for ok in ["promote-ok", "promote-quiet"] {
        assert_eq!(promote(ok), (0, String::new()), "{ok}");
    }
    for (case, line) in [
        ("promote-early", "PROMOTE-SOAK 6<7\n".to_string()),
        ("promote-blocker", "PROMOTE-BLOCKER #41\n".to_string()),
        ("promote-unassigned", "PROMOTE-BLOCKER #42\n".to_string()),
        ("promote-loose", "PROMOTE-BLOCKER #43\nPROMOTE-BLOCKER #44\nPROMOTE-BLOCKER #45\n".to_string()),
        ("promote-commit", format!("PROMOTE-COMMIT {}\n", "c".repeat(40))),
        ("promote-no-beta", "PROMOTE-NO-BETA 1.4.0\n".to_string()),
    ] {
        assert_eq!(promote(case), (1, line), "{case}");
    }
    // Only a beta tag proves a beta, whatever channel the history states.
    let t = Temp::new("nightly-as-beta");
    let history = std::fs::read_to_string(fixture("promote-ok/history.json")).unwrap();
    let changed = history.replace("v1.4.0-beta.1", "v1.4.0-nightly.20261101");
    assert_ne!(changed, history);
    let (path, issues) = (format!("{}/history.json", t.path()), fixture("promote-ok/issues.json"));
    std::fs::write(&path, changed).unwrap();
    let r = rel(&["promote-check", "--tag", "v1.4.0", "--history", &path, "--issues", &issues]);
    assert!(r.0 == 2 && r.1.contains("is no beta tag"), "{r:?}");

    let history = fixture("promote-ok/history.json");
    let bad = rel(&["promote-check", "--tag", "v1.4.0-beta.2", "--history", &history, "--issues", &history]);
    assert!(bad.0 == 2 && bad.1.starts_with("INPUT-PARSE"), "{bad:?}");
}

fn manifest(artefacts: &str, release: &str, out: &Temp, extra: &[&str]) -> (i32, String) {
    let (plan, release, venues) = (fixture("package-plan.json"), fixture(release), fixture("venues.toml"));
    let mut args = vec!["manifest", "--artefacts", artefacts, "--plan", &plan, "--release", &release];
    args.extend(["--venues", &venues, "--out", out.path()]);
    args.extend(extra);
    rel(&args)
}

/// AC-4: the manifest of six artefacts is the reference's, byte for byte.
#[test]
fn the_manifest_lists_every_artefact() {
    let t = Temp::new("manifest");
    assert_eq!(manifest(&fixture("artefacts"), "release.json", &t, &[]), (0, String::new()));
    assert!(std::fs::read(t.0.join("release-manifest.json")).unwrap() == read("expected-manifest.json"));
}

/// REQ-007 and files nobody planned: refused, and nothing is written.
#[test]
fn the_manifest_refuses_a_wrong_key_and_an_unknown_file() {
    let t = Temp::new("refuse");
    let all = fixture("artefacts");
    assert_eq!(
        manifest(&all, "release.json", &t, &["--key-class", "nightly"]),
        (1, "MANIFEST-NIGHTLY-KEY stable\n".into())
    );
    // The plan is for 1.4.0, not for the beta.
    assert_eq!(manifest(&all, "release-beta.json", &t, &[]).0, 2);
    let files = t.0.join("files");
    std::fs::create_dir(&files).unwrap();
    std::fs::write(files.join("notes.txt"), "x").unwrap();
    let r = manifest(files.to_str().unwrap(), "release.json", &t, &[]);
    assert_eq!(r.0, 1);
    assert!(r.1.contains("MANIFEST-UNPLANNED notes.txt\n"));
    // Every planned file is asked for, the variants the builders write among them.
    assert_eq!(r.1.matches("MANIFEST-MISSING ").count(), 5, "{}", r.1);
    assert!(!t.0.join("release-manifest.json").exists());
}

fn feed(channel: &str, manifest: &str, previous: Option<&str>, out: &Temp, extra: &[&str]) -> (i32, String) {
    feed_at("2026-12-01T09:00:00Z", channel, manifest, previous, out, extra)
}

fn feed_at(
    at: &str,
    channel: &str,
    manifest: &str,
    previous: Option<&str>,
    out: &Temp,
    extra: &[&str],
) -> (i32, String) {
    let (manifest, previous) = (fixture(manifest), previous.map(fixture));
    let mut args =
        vec!["feed", "--channel", channel, "--manifest", &manifest, "--out", out.path(), "--published-at", at];
    if let Some(p) = &previous {
        args.extend(["--previous", p]);
    }
    args.extend(extra);
    rel(&args)
}

fn written(t: &Temp, channel: &str) -> Vec<u8> {
    std::fs::read(t.0.join(format!("{channel}.json"))).unwrap()
}

/// REQ-003 and REQ-006: the next feed is the reference's, twice.
#[test]
fn the_next_feed_continues_the_sequence() {
    let t = Temp::new("feed");
    for _ in 0..2 {
        let r = feed("stable", "expected-manifest.json", Some("previous-stable.json"), &t, &[]);
        assert_eq!(r, (0, String::new()));
        assert!(written(&t, "stable") == read("expected-stable.json"));
    }
}

/// AC-5: a sequence that does not grow is refused, and so are an older release, a forgotten
/// previous feed and a manifest of another channel.
#[test]
fn a_feed_never_goes_back() {
    let t = Temp::new("back");
    let previous = Some("previous-stable.json");
    let m = "expected-manifest.json";
    assert_eq!(feed("stable", m, previous, &t, &["--sequence", "12"]), (1, "FEED-SEQUENCE 12<=12\n".into()));
    assert_eq!(feed("stable", m, Some("previous-newer.json"), &t, &[]), (1, "FEED-OLDER 1.4.0<1.5.0\n".into()));
    assert_eq!(feed("stable", m, None, &t, &[]).0, 2);
    assert_eq!(feed("beta", m, None, &t, &["--first"]).0, 2);
    assert_eq!(std::fs::read_dir(&t.0).unwrap().count(), 0);
    assert_eq!(feed("stable", m, None, &t, &["--first"]).0, 0);
    assert!(String::from_utf8(written(&t, "stable")).unwrap().contains("\"sequence\":1,\"signing_key\":\"release\"}"));
}

/// A feed is renewed without a new release: it lives from the day it is published, and never from
/// an earlier day than the one before. The same version cannot come back with other files.
#[test]
fn a_feed_can_be_renewed_but_not_changed() {
    let t = Temp::new("renew");
    let (m, previous) = ("expected-manifest.json", Some("expected-stable.json"));
    assert_eq!(feed_at("2027-11-20T09:00:00Z", "stable", m, previous, &t, &[]), (0, String::new()));
    assert!(written(&t, "stable") == read("expected-renewed.json"));
    let early = feed_at("2026-12-01T08:59:59Z", "stable", m, previous, &t, &[]);
    assert!(early.0 == 1 && early.1.starts_with("FEED-TIME"), "{early:?}");
    let before = feed_at("2027-01-01T00:00:00Z", "stable", m, Some("expected-renewed.json"), &t, &[]);
    assert!(before.0 == 1 && before.1.starts_with("FEED-TIME"), "{before:?}");

    let change = |from: &str, to: &str| {
        let text = String::from_utf8(read("expected-stable.json")).unwrap();
        assert!(text.contains(from));
        let path = t.0.join("changed.json");
        std::fs::write(&path, text.replacen(from, to, 1)).unwrap();
        path.to_str().unwrap().to_string()
    };
    let run = |previous: &str| {
        let m = fixture(m);
        let at = "2027-01-01T00:00:00Z";
        let args = ["feed", "--channel", "stable", "--manifest", &m, "--previous", previous];
        rel(&[&args[..], &["--published-at", at, "--out", t.path()]].concat())
    };
    assert_eq!(run(&change("\"sha256\":\"", "\"sha256\":\"0")), (1, "FEED-CHANGED 1.4.0\n".into()));
    let gone = run(&change("\"latest\"", "\"newest\""));
    assert!(gone.0 == 2 && gone.1.contains("no `latest`"), "{gone:?}");
}

/// REQ-007: a nightly feed is marked for the nightly key and lives for 14 days.
#[test]
fn a_nightly_feed_is_for_the_nightly_key() {
    let t = Temp::new("nightly");
    assert_eq!(feed("nightly", "manifest-nightly.json", None, &t, &["--first"]), (0, String::new()));
    assert!(written(&t, "nightly") == read("expected-nightly.json"));
}

/// AC-6: the lts feed holds the supported lines only; a line past its last day or marked as ended
/// is left out, and no release of such a line is announced.
#[test]
fn the_lts_feed_lists_supported_lines() {
    let t = Temp::new("lts");
    let lines = fixture("lts-lines.toml");
    assert!(Path::new(&lines).exists());
    let extra = ["--lts-lines", lines.as_str()];
    assert_eq!(feed("lts", "manifest-lts.json", Some("previous-lts.json"), &t, &extra), (0, String::new()));
    assert!(written(&t, "lts") == read("expected-lts.json"));
    // A client takes a line without an entry for ended, so a supported one is not left out unless the
    // operator says that it ends.
    let two = format!("{}/lines.toml", t.path());
    let more = std::fs::read_to_string(&lines).unwrap().replace("end = \"2026-11-30\"", "end = \"2030-11-30\"");
    std::fs::write(&two, more).unwrap();
    let first = |extra: &[&str]| {
        let _ = std::fs::remove_file(t.0.join("lts.json"));
        let args = [&["--first", "--lts-lines", two.as_str()][..], extra].concat();
        let r = feed("lts", "manifest-lts.json", None, &t, &args);
        (r.0, r.1, t.0.join("lts.json").exists())
    };
    assert_eq!(first(&[]), (1, "FEED-LINE-ABSENT 1.1\n".into(), false));
    assert_eq!(first(&["--line-ends", "1.1"]), (0, String::new(), true));
    // It names a line that is supported and left out, and nothing else.
    for wrong in ["1.2", "1.0", "1.1,1.2", "1", ""] {
        let r = first(&["--line-ends", wrong]);
        assert!(r.0 == 2 && !r.2, "{wrong:?}: {r:?}");
    }
    assert_eq!(feed("stable", "manifest-lts.json", None, &t, &["--first", "--line-ends", "1.1"]).0, 2);
    let ended = feed("lts", "manifest-lts-ended.json", Some("previous-lts.json"), &t, &extra);
    assert_eq!(ended, (1, "FEED-LTS-LINE 1.1\n".into()));
}

/// The project's own venue list reads with the fields `rel manifest` needs.
#[test]
fn the_repository_venues_are_usable() {
    let t = Temp::new("venues");
    let venues = format!("{}/../../release/venues.toml", env!("CARGO_MANIFEST_DIR"));
    let (plan, release, files) = (fixture("package-plan.json"), fixture("release.json"), fixture("artefacts"));
    let r = rel(&[
        "manifest",
        "--artefacts",
        &files,
        "--plan",
        &plan,
        "--release",
        &release,
        "--venues",
        &venues,
        "--out",
        t.path(),
    ]);
    assert_eq!(r, (0, String::new()));
}
