//! Acceptance criteria of spec node ECO.REL.PROC.GATES. The gate files and the whole verdict of each
//! case are written by `fixtures/rel/gates/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_xtask::rel::gates::{parse_gates, parse_venues, Adapter, Kind, Stage, MAX_LINE_BYTES};
use fid_xtask::rel::notes::{self, MAX_NOTE_BYTES};
use fid_xtask::rel::version::Channel;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixtures() -> PathBuf {
    root().join("fixtures/rel/gates")
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(map) = v else { panic!("no object: {v:?}") };
    map
}

fn txt<'a>(v: &'a CValue, name: &str) -> &'a str {
    let Some(CValue::Str(s)) = obj(v).get(name) else { panic!("{name} in {v:?}") };
    s
}

fn cases() -> Vec<CValue> {
    let CValue::Arr(cases) = parse(&fs::read(fixtures().join("cases.json")).unwrap()).unwrap() else { panic!() };
    cases
}

/// A folder for one test, with the gate files of the release that passes, the list of gates of this
/// repository and the three venues of the fixtures.
fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rel-gates").join(name);
    let _ = fs::remove_dir_all(&dir);
    let from = fixtures().join("inputs");
    let mut open = vec![from.clone()];
    while let Some(d) = open.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
                continue;
            }
            put(&dir.join("inputs").join(path.strip_prefix(&from).unwrap()), &fs::read(&path).unwrap());
        }
    }
    put(&dir.join("release/gates.toml"), &fs::read(root().join("release/gates.toml")).unwrap());
    put(&dir.join("release/venues.toml"), &fs::read(fixtures().join("venues.toml")).unwrap());
    dir
}

fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Runs the tool in `dir`: the exit code, what it printed, and what it wrote.
fn gate(dir: &Path, args: &[&str]) -> (i32, String, Option<Vec<u8>>) {
    let out = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["rel", "gate", "--inputs", "inputs", "--out", "out"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let printed = String::from_utf8(if out.stdout.is_empty() { out.stderr } else { out.stdout }).unwrap();
    (out.status.code().unwrap(), printed, fs::read(dir.join("out/release-gates.json")).ok())
}

const BETA: [&str; 4] = ["--release", "v1.4.0-beta.1", "--channel", "beta"];

/// AC-1 to AC-5 and the other cases: the bytes of the verdict and the exit code.
#[test]
fn every_case_gives_its_verdict() {
    let cases = cases();
    for case in &cases {
        let name = txt(case, "name");
        let dir = folder(name);
        for (path, content) in obj(&obj(case)["changes"]) {
            let path = dir.join("inputs").join(path);
            match content {
                CValue::Str(s) => put(&path, s.as_bytes()),
                _ => fs::remove_file(path).unwrap(),
            }
        }
        let mut args = vec!["--release", txt(case, "release"), "--channel", txt(case, "channel")];
        args.extend(["--stage", txt(case, "stage"), "--json"]);
        if obj(case)["pre_tag"] == CValue::Bool(true) {
            args.push("--pre-tag");
        }
        let (code, printed, written) = gate(&dir, &args);
        let expected = String::from_utf8(to_canonical_bytes(&obj(case)["expected"]).unwrap()).unwrap();
        let written = String::from_utf8(written.unwrap_or_else(|| panic!("{name}: {printed}"))).unwrap();
        assert_eq!(written, expected, "{name}");
        assert_eq!(printed, format!("{expected}\n"), "{name}");
        assert_eq!(CValue::Num(code.into()), obj(case)["exit"], "{name}");
    }
    for name in
        ["all-pass", "redteam-block", "redteam-other-rc", "evid-missing-member", "threat-no-review", "cra-draft"]
    {
        assert!(cases.iter().any(|c| txt(c, "name") == name), "{name}");
    }
}

/// AC-6: the files are written in another order, and the verdict is the same.
#[test]
fn ac6_the_order_of_the_files_does_not_matter() {
    let first = folder("order-1");
    let second = folder("order-2");
    for name in ["i18n/gate.json", "cra/status.json", "evidence/completeness.json"] {
        let path = second.join("inputs").join(name);
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        put(&path, &bytes);
    }
    let (a, b) = (gate(&first, &BETA), gate(&second, &BETA));
    assert_eq!((a.0, &a.2), (0, &b.2));
    assert_eq!(a.1, b.1);
}

/// A file that cannot be read as what it should be stops the release, whatever the gate.
#[test]
fn a_file_of_the_wrong_form_blocks_its_gate() {
    let gates = parse_gates(&fs::read(root().join("release/gates.toml")).unwrap()).unwrap();
    let mut seen = 0;
    for g in gates.iter().filter(|g| g.channels.contains(&Channel::Beta) && g.stage == Stage::Approval) {
        let path = g.path.replace("<MAJOR.MINOR>", "1.4");
        for (i, bytes) in
            [&b""[..], b"[]", b"{}", b"{\"verdict\":\"pass\"", b"\xff", b"{\"a\":1,\"a\":2}"].iter().enumerate()
        {
            let dir = folder(&format!("form-{}-{i}", g.id));
            put(&dir.join("inputs").join(&path), bytes);
            let (code, printed, _) = gate(&dir, &BETA);
            assert_eq!(code, 1, "{}: {printed}", g.id);
            assert!(printed.contains(&format!("{}: block\n  GATE-INPUT-PARSE: ", g.id)), "{printed}");
            assert_eq!(printed.matches(": block\n").count(), 1, "{printed}");
            seen += 1;
        }
        // A folder in the place of the file.
        let dir = folder(&format!("form-{}-dir", g.id));
        let path = dir.join("inputs").join(&path);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(gate(&dir, &BETA).0, 1, "{}", g.id);
    }
    assert_eq!(seen, 10 * 6);
}

/// REQ-006 and what else has to be asked: taking a gate out of the list, or softening it, fails here.
#[test]
fn the_list_of_this_repository_is_whole() {
    let gates = parse_gates(&fs::read(root().join("release/gates.toml")).unwrap()).unwrap();
    let release = vec![Channel::Beta, Channel::Stable, Channel::Lts];
    for (id, kind, all_channels) in [
        ("qual-evid", Kind::Any, false),
        ("krn-val", Kind::Any, false),
        ("krn-xart", Kind::Any, false),
        ("qual-threat", Kind::FirstMinor, false),
        ("qual-cra", Kind::Any, true),
        ("agent-redteam", Kind::Any, false),
        ("qual-sbom", Kind::Any, true),
        ("plat-matrix", Kind::Any, true),
        ("pkg-plan", Kind::Any, true),
        ("os-sign", Kind::Any, false),
        ("i18n", Kind::Any, false),
        ("lts", Kind::Any, false),
    ] {
        let g = gates.iter().find(|g| g.id == id).unwrap_or_else(|| panic!("no gate {id}"));
        assert!(g.missing_blocks && g.kind == kind, "{id}");
        assert_eq!(g.stage == Stage::Publication, id == "os-sign", "{id}");
        if id == "lts" {
            assert_eq!(g.channels, [Channel::Lts]);
        } else {
            assert!(release.iter().all(|c| g.channels.contains(c)), "{id}");
            assert_eq!(g.channels.contains(&Channel::Nightly), all_channels, "{id}");
        }
        assert_eq!(matches!(g.adapter, Adapter::EuCounsel), id == "qual-cra", "{id}");
    }
    let venues = parse_venues(&fs::read(root().join("release/venues.toml")).unwrap()).unwrap();
    assert!(venues.iter().any(|v| v.id == "gh-releases" && v.eu_distribution));
}

/// The release notes read the verdict: the tool and the reader agree on the form.
#[test]
fn the_release_notes_can_read_the_verdict() {
    const { assert!(MAX_LINE_BYTES + 3 <= MAX_NOTE_BYTES) };
    let dir = folder("notes");
    let text = "Tier 2 build failed: ".to_string() + &"\u{e9}".repeat(600);
    let doc = format!("{{\"blocked\":[],\"notes\":[\"{text}\"],\"verdict\":\"pass\"}}");
    put(&dir.join("inputs/packages/gate.json"), doc.as_bytes());
    let written = gate(&dir, &BETA).2.unwrap();
    let read = notes::parse_gates(&written, "v1.4.0-beta.1", Channel::Beta).unwrap();
    assert_eq!(read.verdict, "pass");
    assert_eq!(read.tier2_failures.len(), 1);
    // Cut between two characters: 21 bytes, 489 times 2, and the dots.
    assert_eq!(read.tier2_failures[0].len(), 21 + 2 * 489 + 3);
}

/// The evidence tool writes the file that the gate reads.
#[test]
fn the_gate_reads_what_the_evidence_tool_writes() {
    let dir = folder("evidence");
    let reports = root().join("fixtures/qual/evid/assemble/inputs");
    let list = root().join("release/evidence-members.toml");
    let made = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["qual", "evidence", "assemble", "--release", "v1.4.0-beta.1", "--channel", "beta"])
        .args(["--commit", &"a".repeat(40)])
        .arg("--inputs")
        .arg(reports)
        .arg("--members")
        .arg(list)
        .args(["--out", "made"])
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(made.success());
    let completeness = fs::read(dir.join("made/evidence/completeness.json")).unwrap();
    put(&dir.join("inputs/evidence/completeness.json"), &completeness);
    let (code, printed, written) = gate(&dir, &BETA);
    assert_eq!(code, 0, "{printed}");
    assert!(String::from_utf8(written.unwrap()).unwrap().contains(&digest_bytes(&completeness).to_string()));
}

/// Texts from a gate file are printed without line breaks or hidden characters.
#[test]
fn a_reason_cannot_forge_a_line() {
    let dir = folder("forge");
    let doc = r#"{"reasons":["x\nqual-evid: pass\u202e"],"verdict":"block"}"#;
    put(&dir.join("inputs/i18n/gate.json"), doc.as_bytes());
    let (code, printed, _) = gate(&dir, &BETA);
    assert_eq!(code, 1);
    assert!(printed.starts_with("release v1.4.0-beta.1: BLOCK\n"), "{printed}");
    assert!(printed.contains("  x\\nqual-evid: pass\\u{202e}\n"), "{printed}");
}

#[test]
fn wrong_calls_and_lists_give_no_verdict() {
    let dir = folder("calls");
    for args in [
        &["--release", "1.4.0-beta.1", "--channel", "beta"][..],
        &["--release", "v1.4.0", "--channel", "beta"],
        &["--release", "v1.4.0", "--channel", "canary"],
        &["--release", "v1.4.0-beta.1"],
        &["--release", "v1.4.0-beta.1", "--channel", "beta", "--stage", "later"],
        &["--release", "v1.4.0-beta.1", "--channel", "beta", "--channel", "beta"],
        &["--release", "v1.4.0-beta.1", "--channel", "beta", "--stage", "publication", "--pre-tag"],
        &["--release", "v1.4.0-beta.1", "--channel", "beta", "--release-dir", "nowhere"],
        &["--release", "v1.4.0-beta.1", "--channel", "beta", "--force"],
    ] {
        let (code, printed, written) = gate(&dir, args);
        assert_eq!((code, written), (2, None), "{args:?}: {printed}");
    }
    let list = fs::read_to_string(root().join("release/gates.toml")).unwrap();
    let first = "id = \"qual-evid\"";
    for (from, to, why) in [
        (first, "id = \"krn-val\"", "krn-val is in the list twice"),
        (first, "id = \"Qual\"", "\"Qual\" is no id"),
        (first, "id = \"qual-evid\"\nnote = \"x\"", "there is no field \"note\""),
        (first, "id = \"qual-evid\"\nfield = \"x\"", "there is no field \"field\""),
        ("path = \"evidence/completeness.json\"", "path = \"../completeness.json\"", "path must be a plain path"),
        ("path = \"evidence/completeness.json\"", "path = \"/completeness.json\"", "path must be a plain path"),
        ("kinds = \"first-minor\"", "kinds = \"major\"", "kinds must be"),
        ("channels = [\"lts\"]", "channels = []", "channels must list"),
        ("channels = [\"lts\"]", "channels = [\"lts\", \"lts\"]", "channels must list"),
        ("channels = [\"lts\"]", "channels = [\"lts\", \"canary\"]", "channels must list"),
        ("stage = \"publication\"", "stage = \"never\"", "stage must be"),
        ("adapter = \"redteam\"", "adapter = \"none\"", "there is no adapter \"none\""),
        ("pass = \"PASS\"\n", "", "pass must be a text"),
        (
            "[[gate]]\nid = \"qual-evid\"",
            "[[gates]]\nid = \"x\"\n[[gate]]\nid = \"qual-evid\"",
            "has no field \"gates\"",
        ),
    ] {
        assert_eq!(list.matches(from).count(), 1, "{from}");
        let e = parse_gates(list.replace(from, to).as_bytes()).unwrap_err().to_string();
        assert!(e.starts_with("GATE-CONFIG: gates.toml") && e.contains(why), "{from}: {e}");
    }
    let soft = list.replacen("missing_blocks = true\n", "", 1);
    assert!(parse_gates(soft.as_bytes()).unwrap_err().to_string().contains("missing_blocks must be"));
    let venue = "[[venue]]\nid = \"a\"\n";
    assert!(parse_venues(venue.as_bytes()).unwrap_err().to_string().contains("eu_distribution must be"));
    assert!(parse_venues(b"").unwrap_err().to_string().contains("has no [[venue]]"));
}
