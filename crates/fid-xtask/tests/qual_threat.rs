//! Acceptance criteria of spec node QUAL.THREAT.REG. The fixtures and the expected files are
//! written by `fixtures/qual/threat/reg/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::qual::input::{self, MAX_INPUT_BYTES};
use fid_xtask::qual::threat::{
    parse_feed, parse_register, ThreatError, AREAS, MAX_TEXT_CHARS, MODEL_FILE, SUMMARY_FILE,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("fixtures/qual/threat/reg").join(name)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// An empty folder for the files of one test.
fn folder(name: &str) -> PathBuf {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qual-threat").join(name);
    let _ = std::fs::remove_dir_all(&out);
    out
}

fn tool(args: &[&Path]) -> (i32, String) {
    let run = Command::new(env!("CARGO_BIN_EXE_fid-xtask")).args(["qual", "threat"]).args(args).output().unwrap();
    (run.status.code().unwrap(), String::from_utf8(run.stdout).unwrap())
}

/// `check` of `register` with the spec tree and the feed of the `ok` fixture.
fn check(register: &Path, out: &Path) -> (i32, String) {
    let (spec, feed) = (fixture("ok/spec"), fixture("ok/feed.json"));
    let p = Path::new;
    tool(&[p("check"), p("--register"), register, p("--spec"), &spec, p("--advisories"), &feed, p("--out"), out])
}

fn render(register: &Path, preamble: &Path, out: &Path) -> (i32, String) {
    let p = Path::new;
    tool(&[p("render"), p("--register"), register, p("--preamble"), preamble, p("--out"), out])
}

/// The check of a fixture that fails, which writes nothing.
fn fails(name: &str) -> String {
    let out = folder(name);
    let (code, printed) = check(&fixture(name).join("register.toml"), &out);
    assert_eq!(code, 1, "{printed}");
    assert!(!out.exists(), "{name}");
    printed
}

#[test]
fn ac1_ac7_a_whole_register_gives_the_summary() {
    let first = folder("ok");
    let (code, printed) = check(&fixture("ok/register.toml"), &first);
    assert_eq!((code, printed.as_str()), (0, "threat check: ok, 10 entries\n"));
    let summary = read(&first.join(SUMMARY_FILE));
    assert_eq!(summary, read(&fixture("ok/expected-summary.json")));
    let second = folder("ok-again");
    assert_eq!(check(&fixture("ok/register.toml"), &second).0, 0);
    assert_eq!(read(&second.join(SUMMARY_FILE)), summary);
    // A check that fails does not leave the result of the check before it.
    assert_eq!(check(&fixture("missing-area/register.toml"), &second).0, 1);
    assert!(!second.join(SUMMARY_FILE).exists());
    // The release notes read it.
    assert_eq!(fid_xtask::rel::notes::parse_threat_summary(summary.as_bytes()).unwrap(), 2);
}

#[test]
fn ac2_an_area_without_a_threat_fails() {
    assert_eq!(fails("missing-area"), "THREAT-AREA driver_hosts: no entry for this area\n");
}

#[test]
fn ac3_a_requirement_that_does_not_exist_fails() {
    assert_eq!(
        fails("bad-req"),
        "THREAT-REQ TM-005 REQ-SYN00-003: no node of the spec tree has this requirement\n\
         THREAT-REQ TM-005 REQ-SYN00-005: no node of the spec tree has this requirement\n\
         THREAT-REQ TM-008 REQ-CORE.BUS-999: no node of the spec tree has this requirement\n"
    );
}

#[test]
fn ac4_a_high_risk_needs_an_issue() {
    assert_eq!(fails("high-no-issue"), "THREAT-ISSUE TM-007: a high residual risk needs an issue\n");
}

#[test]
fn ac5_an_embargoed_entry_shows_no_detail() {
    for name in ["ok", "embargoed"] {
        let out = folder(&format!("render-{name}"));
        let (code, printed) = render(&fixture(name).join("register.toml"), &fixture("ok/preamble.md"), &out);
        assert_eq!((code, printed.as_str()), (0, "threat render: ok, 10 entries\n"));
        let model = read(&out.join(MODEL_FILE));
        assert_eq!(model, read(&fixture(name).join("expected-model.md")), "{name}");
        // TM-004 is the one with the embargo.
        for detail in ["Outside 6", "thing 6", "Control 6a", "team 6"] {
            assert_eq!(model.contains(detail), name == "ok", "{name}: {detail}");
        }
        assert!(model.contains("### TM-004: Signing keys\n") && !model.contains("FID-2027-0003"));
    }
    let (code, printed) = check(&fixture("embargoed/register.toml"), &folder("embargoed"));
    assert_eq!(code, 0, "{printed}");
}

#[test]
fn ac6_an_advisory_that_is_not_published_needs_an_embargo() {
    assert_eq!(fails("leak"), "THREAT-LEAK TM-004: FID-2027-0003 is not published, so the entry must be embargoed\n");
}

const ENTRY: &str = r#"schema = "qual-threat-register/1"
[[threat]]
id = "TM-001"
area = "mcp"
boundary = "A to B"
vector = "Somebody does it."
residual = "low"
owner = "team"
[[threat.controls]]
text = "It is refused."
node = "SYN00"
requirements = ["REQ-SYN00-001"]
"#;

/// The faults of `ENTRY` with `from` replaced by `to`, as `field: reason`.
fn faults(from: &str, to: &str) -> Vec<String> {
    assert_eq!(ENTRY.matches(from).count(), 1, "{from}");
    match parse_register(ENTRY.replace(from, to).as_bytes()) {
        Ok(_) => Vec::new(),
        Err(all) => all
            .into_iter()
            .map(|e| match &e {
                ThreatError::Field(entry, field, m) => {
                    assert_eq!((entry.as_str(), e.exit_code()), ("TM-001", 1));
                    format!("{field}: {m}")
                }
                other => other.to_string(),
            })
            .collect(),
    }
}

/// REQ-002: what an entry lacks is named by entry and field.
#[test]
fn a_field_that_is_missing_or_wrong_is_named() {
    assert_eq!(parse_register(ENTRY.as_bytes()).unwrap().len(), 1);
    let one = |from: &str, to: &str, field: &str| {
        let all = faults(from, to);
        assert!(all.len() == 1 && all[0].starts_with(&format!("{field}: ")), "{from} -> {to}: {all:?}");
    };
    one("area = \"mcp\"", "", "area");
    one("\"mcp\"", "\"MCP\"", "area");
    one("boundary = \"A to B\"", "", "boundary");
    one("\"A to B\"", "\" \"", "boundary");
    one("vector = \"Somebody does it.\"", "", "vector");
    one("residual = \"low\"", "", "residual");
    one("\"low\"", "\"none\"", "residual");
    one("owner = \"team\"", "", "owner");
    one("owner = \"team\"", "owner = \"team\"\nembargoed = \"no\"", "embargoed");
    one("owner = \"team\"", "owner = \"team\"\nembargo = true", "\"embargo\"");
    one("text = \"It is refused.\"", "", "controls[1].text");
    one("text = \"It is refused.\"", "text = \"It is refused.\"\nnote = \"x\"", "controls[1].\"note\"");
    one("node = \"SYN00\"", "", "controls[1].node");
    one("\"SYN00\"", "\"syn00\"", "controls[1].node");
    one("\"SYN00\"", "\"SYN01\"", "controls[1].requirements");
    one("[\"REQ-SYN00-001\"]", "[]", "controls[1].requirements");
    for wrong in ["REQ-SYN00-1", "REQ-SYN00-0001", "REQ-SYN00-00a"] {
        one("[\"REQ-SYN00-001\"]", &format!("[\"REQ-SYN00-001\", \"{wrong}\"]"), "controls[1].requirements");
    }
    let controls = &ENTRY[ENTRY.find("[[threat.controls]]").unwrap()..];
    one(controls, "", "controls");
    one(controls, "controls = []\n", "controls");
    one(controls, "controls = [1]\n", "controls[1]");
    // Every fault at once.
    assert_eq!(faults("vector = \"Somebody does it.\"\nresidual = \"low\"\n", "").len(), 2);
}

#[test]
fn an_issue_and_an_advisory_have_their_form() {
    let with = |line: &str| faults("owner = \"team\"", &format!("owner = \"team\"\n{line}"));
    let issues = "https://github.com/metrologymaven/metrologymaven/issues/";
    assert!(with(&format!("issue = \"{issues}12\"")).is_empty());
    for wrong in ["", "0", "012", "12#x", "1x", "1234567890"] {
        assert_eq!(with(&format!("issue = \"{issues}{wrong}\"")).len(), 1, "{wrong}");
    }
    assert_eq!(with("issue = \"https://example.com/issues/12\"").len(), 1);
    assert_eq!(with("issue = 12").len(), 1);
    assert!(with("advisory = \"FID-2027-0001\"").is_empty());
    for wrong in ["FID-2027-001", "FID-27-0001", "fid-2027-0001", "FID-2027-0001 ", "FID-2027-000x"] {
        assert_eq!(with(&format!("advisory = \"{wrong}\"")).len(), 1, "{wrong}");
    }
}

/// The texts stand in a page as they are, so nothing in them may be more than text.
#[test]
fn a_text_that_is_more_than_text_is_refused() {
    let text = |s: &str| faults("\"Somebody does it.\"", &format!("{:?}", s)).len();
    for active in [
        "a `b`",
        "*a*",
        "[a](b)",
        "<img>",
        "a | b",
        "a @someone",
        "see #12",
        "&lt;",
        "ftp://x",
        "WWW.example.com",
        "a\\b",
        "a ] b",
        "a > b",
        "_a_",
        "~~a~~",
        "$a$",
        "a :warning: b",
        "see GH-12",
        "(gh-1)",
        "as in 0a1b2c3",
        "as in DEADBEEF1",
    ] {
        assert_eq!(text(active), 1, "{active}");
    }
    for hidden in ["a\nb", " a", "a ", ""] {
        assert_eq!(text(hidden), 1, "{hidden:?}");
    }
    assert_eq!(text("a\u{202e}b"), 1);
    assert_eq!(text(&"a".repeat(MAX_TEXT_CHARS)), 0);
    assert_eq!(text(&"a".repeat(MAX_TEXT_CHARS + 1)), 1);
    for plain in [
        "Ångström, 50 % (half); it's \"so\".",
        "It says: no, defaced 123456 times; TM-001, high-1, a GH-file and 8f3a1:",
        &format!("{}1", "a".repeat(40)),
    ] {
        assert_eq!(text(plain), 0, "{plain}");
    }
}

#[test]
fn ids_are_well_formed_and_differ() {
    assert_eq!(
        parse_register(ENTRY.replace("TM-001", "TM-1").as_bytes()).unwrap_err(),
        [ThreatError::Field("entry 1".into(), "id".into(), "must be TM-NNN".into())]
    );
    let twice = format!("{ENTRY}{}", &ENTRY[ENTRY.find("[[threat]]").unwrap()..]);
    // A fault of the ID hides no other fault of the entry.
    let fields = |text: &str| -> Vec<String> {
        let all = parse_register(text.as_bytes()).unwrap_err();
        all.iter().map(|e| e.to_string().split(':').next().unwrap().to_string()).collect()
    };
    let no_owner = |text: &str| text.replace("owner = \"team\"\n", "");
    assert_eq!(
        fields(&no_owner(&ENTRY.replace("TM-001", "x"))),
        ["THREAT-FIELD entry 1 id", "THREAT-FIELD entry 1 owner"]
    );
    let owner = "THREAT-FIELD TM-001 owner";
    assert_eq!(fields(&no_owner(&twice)), [owner, "THREAT-FIELD TM-001 id", owner]);
    assert_eq!(
        parse_register(twice.as_bytes()).unwrap_err(),
        [ThreatError::Field("TM-001".into(), "id".into(), "is there twice".into())]
    );
}

#[test]
fn an_input_has_a_largest_size() {
    let dir = folder("size");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("input");
    std::fs::write(&file, vec![b'#'; MAX_INPUT_BYTES]).unwrap();
    assert_eq!(input::read(&file).unwrap().len(), MAX_INPUT_BYTES);
    std::fs::write(&file, vec![b'#'; MAX_INPUT_BYTES + 1]).unwrap();
    assert!(input::read(&file).unwrap_err().contains("larger than"));
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn what_cannot_be_read_is_exit_2() {
    for wrong in ["", "schema = 1", "schema = \"qual-threat-register/2\"", "schema =", "\u{feff}x"] {
        let e = parse_register(wrong.as_bytes()).unwrap_err();
        assert!(matches!(e[..], [ThreatError::Parse(_)]) && e[0].exit_code() == 2, "{wrong}");
    }
    assert!(parse_register(ENTRY.replace("[[threat]]", "more = 1\n[[threat]]").as_bytes()).is_err());
    assert!(parse_register(b"\xff").is_err());
    for wrong in [
        "",
        "[]",
        r#"{"schema":"qual-advisory-feed/2","advisories":[]}"#,
        r#"{"schema":"qual-advisory-feed/1"}"#,
        r#"{"schema":"qual-advisory-feed/1","advisories":[{}]}"#,
        r#"{"schema":"qual-advisory-feed/1","advisories":[{"id":"CVE-1"}]}"#,
        r#"{"schema":"qual-advisory-feed/1","advisories":["FID-2027-0001"]}"#,
    ] {
        assert!(matches!(parse_feed(wrong.as_bytes()), Err(ThreatError::Parse(_))), "{wrong}");
    }
    let out = folder("unreadable");
    let (p, ok) = (Path::new, fixture("ok/register.toml"));
    let (empty, feed) = (folder("empty"), fixture("ok/feed.json"));
    std::fs::create_dir_all(&empty).unwrap();
    // A spec tree without a node would make every requirement unknown.
    let args = [p("check"), p("--register"), &ok, p("--spec"), &empty, p("--advisories"), &feed, p("--out"), &out];
    let (code, printed) = tool(&args);
    assert!(code == 2 && printed.starts_with("THREAT-PARSE: the spec tree: "), "{printed}");
    assert_eq!(check(p("no-such-file"), &out).0, 2);
    assert_eq!(tool(&args[..7]).0, 2);
    // An option of the other command is bad usage, which prints nothing on the output.
    let (bad, text) = ((2, String::new()), fixture("ok/preamble.md"));
    assert_eq!(tool(&[&args[..], &[p("--preamble"), &text]].concat()), bad);
    let render = [p("render"), p("--register"), &ok, p("--preamble"), &text, p("--out"), &out];
    assert_eq!(tool(&[&render[..], &[p("--spec"), &empty]].concat()), bad);
    assert_eq!(tool(&[p("look")]).0, 2);
    assert_eq!(tool(&[]).0, 2);
    assert!(!out.exists());
    // The folder for the files is a file.
    assert_eq!(check(&ok, &feed).0, 2);
}

/// The register of this repository passes against its own spec, and `MODEL.md` was rendered from it.
#[test]
fn the_register_of_the_repository_is_whole_and_rendered() {
    let dir = root().join("security/threat");
    let (register, spec, feed) = (dir.join("register.toml"), root().join("spec"), root().join("advisories/feed.json"));
    let (p, out) = (Path::new, folder("repository"));
    let (code, printed) =
        tool(&[p("check"), p("--register"), &register, p("--spec"), &spec, p("--advisories"), &feed, p("--out"), &out]);
    assert_eq!(code, 0, "{printed}");
    assert_eq!(render(&register, &dir.join("PREAMBLE.md"), &out).0, 0);
    let fresh = read(&out.join(MODEL_FILE));
    assert!(
        fresh == read(&dir.join(MODEL_FILE)),
        "MODEL.md is stale: run `cargo xtask qual threat render` as register.toml says"
    );
    // Nothing that has no fix is in a public file.
    assert!(parse_register(read(&register).as_bytes()).unwrap().iter().all(|t| !t.embargoed));
    assert_eq!(AREAS.len(), 10);
}

/// Several files are written all or none, and a file that was there before stays when its new
/// version cannot be written.
#[test]
fn output_files_come_together() {
    use fid_xtask::qual::input::write_files;
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("threat-write-files");
    let _ = std::fs::remove_dir_all(&out);
    // A folder that is not empty stands where the second file belongs.
    std::fs::create_dir_all(out.join("b.md/in-the-way")).unwrap();
    let files = |a: &str| [("sub/a.json", a.as_bytes().to_vec()), ("b.md", b"b".to_vec())];
    assert!(write_files(&out, &files("1")).unwrap_err().contains("b.md"));
    assert!(!out.join("sub/a.json").exists());
    std::fs::remove_dir_all(out.join("b.md")).unwrap();
    write_files(&out, &files("2")).unwrap();
    assert_eq!(std::fs::read(out.join("sub/a.json")).unwrap(), b"2");
    // The new version of the second file cannot be written: its old one stays.
    std::fs::create_dir_all(out.join(".b.md.tmp/in-the-way")).unwrap();
    assert!(write_files(&out, &files("3")).unwrap_err().contains("b.md"));
    assert_eq!(std::fs::read(out.join("b.md")).unwrap(), b"b");
    assert!(!out.join("sub/a.json").exists());
}
