//! Ballooning of a 2D PDF drawing with `fid-slice`, from the file to the pack.
//!
//! What is expected of the drawings is written down by hand from them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use fid_canon::{parse, CValue};
use fid_gdt::chars::spec::types::parse_dialect_wire;
use fid_report::balloon::auto_parse::Unit;
use fid_slice::balloon::{write_sample, Accept, Drawing, SAMPLE_DRAWING, SAMPLE_NAME};

/// What the 15 callouts of the bracket say, and whether a balloon can be placed as it is.
const CALLOUTS: [(&str, bool); 15] = [
    ("120.0 ±0.1", true),
    ("60.00 ±0.05", true),
    ("Ø12.00 ±0.05", true),
    ("2X Ø6.50 H7", true),
    ("45.00 +0.02/-0.01", true),
    ("30.00", false),
    ("18.50 ±0.05", true),
    ("8.00 ±0.02", true),
    ("R4.0", false),
    ("M6x1.0-6H", false),
    ("2x45°", false),
    ("Ra 1.6", false),
    ("⌖ | Ø0.05 M | A | B | C", true),
    ("⊥ | 0.02 | A", true),
    ("⏥ | 0.01", true),
];

const TABLE: &str = "\
Balloon,Sheet,Zone,Characteristic,Type,Nominal,Lower limit,Upper limit,Limits are,Tolerance,Unit,Also required,Standards,Result,Result unit,Decision,Notes\r
3,1,,,Diameter,12.00,-0.05,+0.05,deviation,,mm,,,,,not_evaluated,\r
5,1,,,Length,45.00,-0.01,+0.02,deviation,,mm,,,,,not_evaluated,\r
";

fn bracket() -> PathBuf {
    fixture("vector_bracket.pdf")
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon/auto").join(name)
}

/// A new folder that does not exist yet.
fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fid-slice-balloon-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn names(dir: &Path) -> BTreeSet<String> {
    let files = std::fs::read_dir(dir).unwrap();
    files.map(|f| f.unwrap().file_name().into_string().unwrap()).collect()
}

fn read(unit: Option<Unit>) -> Drawing {
    Drawing::read(&bracket(), parse_dialect_wire("ASME"), unit).unwrap()
}

fn program(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fid-slice")).args(args).output().unwrap()
}

fn text(b: &[u8]) -> &str {
    std::str::from_utf8(b).unwrap()
}

#[test]
fn every_callout_is_listed_with_what_was_read() {
    let drawing = read(Some(Unit::Mm));
    let got: Vec<(String, bool)> = drawing
        .proposals()
        .proposals
        .iter()
        .map(|p| (p.callout.raw_text.untrusted_value().as_str().to_owned(), p.characteristic.is_some()))
        .collect();
    let got: Vec<(&str, bool)> = got.iter().map(|(t, ready)| (t.as_str(), *ready)).collect();
    assert_eq!(got, CALLOUTS);

    let list = drawing.listing();
    for (t, _) in CALLOUTS {
        assert!(list.contains(&format!("\"{t}\"")), "{t}: {list}");
    }
    for reading in [
        "read as: Length 120.0 limits -0.1 to +0.1 (deviation) mm",
        "read as: Diameter 6.50 tolerance H7 mm",
        "(one balloon for 2 features)",
        "read as: Position tolerance dia 0.05 (M) | A | B | C mm",
    ] {
        assert!(list.contains(reading), "{reading}: {list}");
    }
    assert_eq!(list.matches("NOT READY").count(), 5);
    assert!(list.ends_with("15 proposals, 10 ready. Nothing is accepted yet.\n"), "{list}");
}

/// The unit is nowhere on the bracket. Without it, nothing is ready, and the list says why.
#[test]
fn a_unit_that_nobody_states_is_not_assumed() {
    let drawing = read(None);
    assert!(drawing.proposals().proposals.iter().all(|p| p.characteristic.is_none()));
    assert!(drawing.listing().contains("state it with --unit"));
    let out = folder("no-unit");
    let e = drawing.balloon(&Accept::AllReady, &out).unwrap_err();
    assert_eq!(e.to_string(), "no proposal is ready, so there is nothing to accept");
    assert!(!out.exists());
}

/// The sample states its unit and its general tolerance in notes, like a real drawing. The unit is used, with a
/// word about it. The radius has no tolerance of its own, so a person has to look at it.
#[test]
fn the_sample_is_read_whole() {
    let out = folder("sample");
    let file = write_sample(&out).unwrap();
    let drawing = Drawing::read(&file, parse_dialect_wire("ASME"), None).unwrap();
    let list = drawing.listing();
    for (text, read_as) in [
        ("2X Ø6.50 ±0.05", "Diameter 6.50 limits -0.05 to +0.05 (deviation) mm"),
        ("Ø12.00 +0.02/-0.01", "Diameter 12.00 limits -0.01 to +0.02 (deviation) mm"),
        ("⌖ Ø0.1 Ⓜ A B C", "Position tolerance dia 0.1 (M) | A | B | C mm"),
        ("⊥ Ø0.02 A", "Perpendicularity tolerance dia 0.02 | A mm"),
        ("⏥ 0.01", "Flatness tolerance 0.01 mm"),
        ("60.00 ±0.05", "Length 60.00 limits -0.05 to +0.05 (deviation) mm"),
        ("90.00 ±0.05", "Length 90.00 limits -0.05 to +0.05 (deviation) mm"),
        ("120.0 ±0.1", "Length 120.0 limits -0.1 to +0.1 (deviation) mm"),
        ("18.50 ±0.05", "Length 18.50 limits -0.05 to +0.05 (deviation) mm"),
    ] {
        let at = list.find(&format!("\"{text}\"")).unwrap_or_else(|| panic!("{text}: {list}"));
        let next = list[at..].lines().nth(1).unwrap();
        assert_eq!(next.trim(), format!("read as: {read_as}"));
    }
    for other in ["General tolerances:\n       \"3. GENERAL TOLERANCE ±0.2\"", "4. BREAK SHARP EDGES"] {
        assert!(list.contains(other), "{other}: {list}");
    }
    assert!(list.ends_with("10 proposals, 9 ready. Nothing is accepted yet.\n"), "{list}");

    let made = drawing.balloon(&Accept::AllReady, &out).unwrap();
    assert_eq!(made.left_out.len(), 1);
    assert!(made.summary().contains("\"4X R4.0\""));
    assert!(made.pack.over_edge.is_empty());
    std::fs::remove_dir_all(out).unwrap();
}

/// A drawing can hold any text. None of it reaches a terminal as a command.
#[test]
fn texts_of_a_drawing_cannot_control_the_terminal() {
    let list = Drawing::read(&fixture("cut_off.pdf"), None, None).unwrap().listing();
    let lists = [list, read(None).listing()];
    assert!(lists.iter().all(|l| l.chars().all(|c| c == '\n' || !c.is_control())));
}

#[test]
fn only_accepted_proposals_get_a_balloon() {
    let out = folder("accepted");
    let made = read(Some(Unit::Mm)).balloon(&Accept::parse("3,5").unwrap(), &out).unwrap();
    assert_eq!(made.pack.balloon_count, 2);
    assert_eq!(names(&out), ["ballooned.pdf", "form3-starter.csv"].map(String::from).into());
    assert_eq!(std::fs::read_to_string(out.join("form3-starter.csv")).unwrap(), TABLE);
    assert_eq!(made.left_out.len(), 13);
    let summary = made.summary();
    for (i, (t, _)) in CALLOUTS.iter().enumerate().filter(|(i, _)| ![2, 4].contains(i)) {
        assert!(summary.contains(&format!("{:>3}  \"{t}\"", i + 1)), "{t}: {summary}");
    }
    assert!(!summary.contains("12.00"), "{summary}");
    std::fs::remove_dir_all(out).unwrap();
}

#[test]
fn the_same_decision_gives_the_same_files() {
    let files = ["a", "b"].map(|name| {
        let out = folder(&format!("same-{name}"));
        read(Some(Unit::Mm)).balloon(&Accept::AllReady, &out).unwrap();
        let files = ["ballooned.pdf", "form3-starter.csv"].map(|f| std::fs::read(out.join(f)).unwrap());
        std::fs::remove_dir_all(out).unwrap();
        files
    });
    assert_eq!(files[0], files[1]);
    assert!(files[0][0].starts_with(b"%PDF-"));
}

#[test]
fn what_cannot_be_accepted_writes_nothing() {
    let out = folder("refused");
    for (accept, error) in [("3,6", "report.proposal_incomplete: proposal 6"), ("3,16", "there is no proposal 16")] {
        let e = read(Some(Unit::Mm)).balloon(&Accept::parse(accept).unwrap(), &out).unwrap_err();
        assert_eq!(e.to_string(), error);
    }
    let no_dialect = Drawing::read(&bracket(), None, Some(Unit::Mm)).unwrap();
    assert!(no_dialect.listing().contains("with --dialect before you accept"));
    let e = no_dialect.balloon(&Accept::AllReady, &out).unwrap_err();
    assert!(e.to_string().starts_with("state the standard of the drawing"), "{e}");
    assert!(!out.exists());
}

#[test]
fn which_proposals() {
    let numbers = |n: &[u32]| Some(Accept::Numbers(n.iter().copied().collect()));
    assert_eq!(Accept::parse("all"), Some(Accept::AllReady));
    assert_eq!(Accept::parse("1"), numbers(&[1]));
    assert_eq!(Accept::parse("7,1,3-5,4"), numbers(&[1, 3, 4, 5, 7]));
    assert_eq!(Accept::parse("2000"), numbers(&[2000]));
    for bad in ["", "0", "ALL", "1,", "1;2", "5-3", "-3", "3-", "1 ,2", "+1", "01", "2001", "1-4000000000", "1-2-3"] {
        assert_eq!(Accept::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn a_scan_gives_no_balloons_and_says_so() {
    let drawing = Drawing::read(&fixture("scanned_only.pdf"), None, None).unwrap();
    assert!(drawing.proposals().proposals.is_empty());
    assert!(drawing.listing().contains("! report.raster_sheet_needs_ocr"));
}

/// Files that are there already are neither replaced nor mixed with new ones.
#[test]
fn files_in_the_folder_stay_as_they_are() {
    let out = folder("there");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("form3-starter.csv"), "mine").unwrap();
    let e = read(Some(Unit::Mm)).balloon(&Accept::AllReady, &out).unwrap_err();
    assert!(e.to_string().contains("export_exists"), "{e}");
    assert_eq!(names(&out), ["form3-starter.csv".to_owned()].into());
    assert_eq!(std::fs::read(out.join("form3-starter.csv")).unwrap(), b"mine");

    std::fs::write(out.join(SAMPLE_NAME), "mine").unwrap();
    assert!(write_sample(&out).is_err());
    assert_eq!(std::fs::read(out.join(SAMPLE_NAME)).unwrap(), b"mine");
    std::fs::remove_dir_all(out).unwrap();
}

#[test]
fn the_program_lists_first_and_writes_after_a_decision() {
    let (file, out) = (bracket().display().to_string(), folder("program"));
    let dir = out.display().to_string();
    let list = program(&["--balloon", &file, "--dialect", "asme", "--unit", "mm"]);
    assert_eq!(list.status.code(), Some(0));
    assert!(text(&list.stdout).ends_with("Nothing is accepted yet.\n"));
    assert!(!out.exists());

    let args = ["--balloon", &file, "--dialect", "asme", "--unit", "mm", "--accept", "all", "--out", &dir, "--json"];
    let made = program(&args);
    assert_eq!(made.status.code(), Some(0), "{}", text(&made.stderr));
    let CValue::Obj(envelope) = parse(&made.stdout).unwrap() else { panic!() };
    assert!(envelope.values().any(|v| matches!(v, CValue::Obj(m) if m.contains_key("result"))), "{envelope:?}");
    assert_eq!(names(&out).len(), 2);
    std::fs::remove_dir_all(&out).unwrap();

    let demo = program(&["--balloon-demo", "--out", &dir]);
    assert_eq!(demo.status.code(), Some(0), "{}", text(&demo.stderr));
    assert!(text(&demo.stdout).starts_with("9 balloons placed.\nLEFT OUT"), "{}", text(&demo.stdout));
    assert_eq!(std::fs::read(out.join(SAMPLE_NAME)).unwrap(), SAMPLE_DRAWING);
    assert_eq!(names(&out).len(), 3);
    std::fs::remove_dir_all(&out).unwrap();
}

#[test]
fn wrong_arguments_write_nothing() {
    let (file, out) = (bracket().display().to_string(), folder("wrong"));
    let dir = out.display().to_string();
    for (args, error) in [
        (&["--balloon"][..], "--balloon needs a PDF drawing"),
        (&["--balloon", &file, "--accept", "all"], "--accept and --out go together"),
        (&["--balloon", &file, "--out", &dir], "--accept and --out go together"),
        (&["--balloon", &file, "--accept", "some", "--out", &dir], "--accept needs all, or numbers"),
        (&["--balloon", &file, "--dialect", "din"], "--dialect is asme or iso"),
        (&["--balloon", &file, "--unit", "cm"], "--unit is mm or in"),
        (&["--balloon", &file, "--unit", "mm", "--unit", "in"], "--unit is given twice"),
        (&["--balloon", &file, "--unit"], "--unit needs a value"),
        (&["--balloon-demo"], "--balloon-demo needs --out"),
        (&["--balloon-demo", "--out", &dir, "--accept", "1"], "--balloon-demo takes only"),
        (&["--balloon-demo", "--demo", "--out", &dir], "do not go with"),
        (&["--demo", "--accept", "all", "--out", &dir], "--accept goes with --balloon"),
        (&["--balloon", "no such file.pdf"], "no such file.pdf: "),
        (&["--balloon", concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")], "the drawing cannot be read: "),
    ] {
        let o = program(args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(text(&o.stderr).contains(error), "{args:?}: {}", text(&o.stderr));
        assert!(o.stdout.is_empty() && !out.exists(), "{args:?}");
    }
}
