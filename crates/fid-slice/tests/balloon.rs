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
use fid_slice::balloon::{write_sample, Accept, BalloonError, Ballooned, Drawing, SAMPLE_DRAWING, SAMPLE_NAME};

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
3,1,,,Diameter,12.00,-0.05,+0.05,deviation,,mm,,ASME (edition not stated),,,not_evaluated,\r
5,1,,,Length,45.00,-0.01,+0.02,deviation,,mm,,ASME (edition not stated),,,not_evaluated,\r
";

fn bracket() -> PathBuf {
    fixture("vector_bracket.pdf")
}

fn sample() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/slice/sample-drawing.pdf")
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

/// Accepts proposals of the list as it is.
fn accept(drawing: &Drawing, which: &Accept, out: &Path) -> Result<Ballooned, BalloonError> {
    drawing.balloon(drawing.list_id(), which, out)
}

/// The cells of a table. None of the texts here has a line break in it.
fn cells(csv: &str) -> Vec<Vec<String>> {
    let row = |line: &str| {
        let (mut cells, mut quoted) = (vec![String::new()], false);
        for c in line.chars() {
            match c {
                '"' => quoted = !quoted,
                ',' if !quoted => cells.push(String::new()),
                c => cells.last_mut().unwrap().push(c),
            }
        }
        cells
    };
    csv.lines().skip(1).map(row).collect()
}

/// What the list has to say about a row of the table.
fn as_listed(row: &[String]) -> String {
    let [_, _, _, _, kind, nominal, lower, upper, limits, tolerance, unit, more, ..] = row else { panic!("{row:?}") };
    let mut out = vec![kind.clone(), nominal.clone()];
    if !limits.is_empty() {
        out.push(format!("limits {lower} to {upper} ({limits})"));
    }
    if !tolerance.is_empty() {
        out.push(format!("tolerance {tolerance}"));
    }
    out.push(unit.clone());
    out.extend(more.split("; ").filter(|m| !m.is_empty()).map(|m| format!("[{m}]")));
    out.retain(|part| !part.is_empty());
    format!("read as: {}", out.join(" "))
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
        "read as: Length 120.0 limits -0.1 to +0.1 (deviation) mm\n",
        "read as: Diameter 6.50 tolerance H7 mm [dimension.limits.fit.zone: HOLE] [number of features: 2]\n",
        "(one balloon for 2 features)",
        "read as: Position tolerance dia 0.05 (M) | A | B | C mm\n",
    ] {
        assert!(list.contains(reading), "{reading}: {list}");
    }
    assert_eq!(list.matches("NOT READY").count(), 5);
    assert!(list.ends_with(&format!("\nList {}: 15 proposals, 10 ready.\n", drawing.list_id())), "{list}");
}

/// A person decides on the list alone, so it must say what the table will say, in every cell.
#[test]
fn the_table_says_what_the_list_said() {
    for (file, unit, rows) in [(bracket(), Some(Unit::Mm), 10), (sample(), None, 9)] {
        let drawing = Drawing::read(&file, parse_dialect_wire("ASME"), unit).unwrap();
        let out = folder(&format!("cells-{}", file.file_stem().unwrap().to_str().unwrap()));
        let made = accept(&drawing, &Accept::AllReady, &out).unwrap();
        let table = cells(&std::fs::read_to_string(out.join("form3-starter.csv")).unwrap());
        assert_eq!(table.len(), rows);
        for text in [drawing.listing(), made.summary()] {
            let listed: Vec<&str> = text.lines().map(str::trim).filter(|l| l.starts_with("read as: ")).collect();
            assert_eq!(listed, table.iter().map(|row| as_listed(row)).collect::<Vec<_>>());
        }
        std::fs::remove_dir_all(out).unwrap();
    }
}

/// The drawing is read again when a person accepts. Nothing is written unless it gives the list they read.
#[test]
fn only_the_list_that_was_read_can_be_accepted() {
    let mm = read(Some(Unit::Mm));
    assert_eq!(mm.list_id(), read(Some(Unit::Mm)).list_id());
    assert!(mm.list_id().len() == 16 && mm.list_id().bytes().all(|b| b.is_ascii_hexdigit()));
    let iso = Drawing::read(&bracket(), parse_dialect_wire("ISO"), Some(Unit::Mm)).unwrap();
    let out = folder("other-list");
    for other in [read(Some(Unit::Inch)), iso, Drawing::read(&sample(), parse_dialect_wire("ASME"), None).unwrap()] {
        let e = other.balloon(mm.list_id(), &Accept::AllReady, &out).unwrap_err();
        assert!(e.to_string().starts_with("this is not the list that --list names"), "{e}");
    }
    // The same texts in another file: a comment behind the end.
    let folder = folder("other-file");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("vector_bracket.pdf");
    let mut bytes = std::fs::read(bracket()).unwrap();
    std::fs::write(&file, &bytes).unwrap();
    let id = || Drawing::read(&file, parse_dialect_wire("ASME"), Some(Unit::Mm)).unwrap().list_id().to_owned();
    assert_eq!(id(), mm.list_id());
    bytes.extend(b"% changed\n");
    std::fs::write(&file, &bytes).unwrap();
    assert_ne!(id(), mm.list_id());
    assert!(!out.exists());
    std::fs::remove_dir_all(folder).unwrap();
}

/// A page with a text in signs that nobody can read as letters, and a text beside the sheet.
const UNREADABLE: &str = "%PDF-1.7
1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj
2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj
3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 500] /Contents 4 0 R /Resources << /Font << /Z 5 0 R /H 6 0 R >> >> >>\nendobj
4 0 obj\n<< /Length 94 >>\nstream\nBT /Z 12 Tf 100 100 Td (34) Tj ET BT /H 12 Tf 100 200 Td (12.0) Tj 800 0 Td (99.0) Tj ET      \nendstream\nendobj
5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats /Encoding /WinAnsiEncoding >>\nendobj
6 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj
";

/// What the program could not read is in the list too.
#[test]
fn what_was_not_read_is_listed() {
    let mut pdf = UNREADABLE.to_owned();
    let mut table = String::from("xref\n0 7\n0000000000 65535 f \n");
    for n in 1..7 {
        table += &format!("{:010} 00000 n \n", pdf.find(&format!("\n{n} 0 obj")).unwrap() + 1);
    }
    let at = pdf.len();
    pdf += &format!("{table}trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n");
    let folder = folder("unreadable");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.pdf"), pdf).unwrap();
    let list = Drawing::read(&folder.join("a.pdf"), None, None).unwrap().listing();
    for said in ["  ! not read: pdf_text_unreadable\n", "  ! texts outside of the sheet, not listed here: 1\n"] {
        assert!(list.contains(said), "{said}: {list}");
    }
    std::fs::remove_dir_all(folder).unwrap();
}

/// The unit is nowhere on the bracket. Without it, nothing is ready, and the list says why.
#[test]
fn a_unit_that_nobody_states_is_not_assumed() {
    let drawing = read(None);
    assert!(drawing.proposals().proposals.iter().all(|p| p.characteristic.is_none()));
    assert!(drawing.listing().contains("state it with --unit"));
    let out = folder("no-unit");
    let e = accept(&drawing, &Accept::AllReady, &out).unwrap_err();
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
        ("2X Ø6.50 ±0.05", "Diameter 6.50 limits -0.05 to +0.05 (deviation) mm [number of features: 2]"),
        ("Ø12.00 +0.02/-0.01", "Diameter 12.00 limits -0.01 to +0.02 (deviation) mm"),
        ("⌖ Ø0.1 Ⓜ A B C", "Position tolerance dia 0.1 (M) | A | B | C mm"),
        ("⊥ Ø0.02 A", "Perpendicularity tolerance dia 0.02 | A mm"),
        ("⏥ 0.01", "Flatness tolerance 0.01 mm"),
        ("60.00 ±0.05", "Length 60.00 limits -0.05 to +0.05 (deviation) mm"),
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
    // Where the holes are is basic: the tolerance is in the frames.
    for basic in ["15", "45", "30"] {
        let at = list.find(&format!("\"{basic}\"")).unwrap_or_else(|| panic!("{basic}: {list}"));
        let next: Vec<&str> = list[at..].lines().skip(1).take(2).map(str::trim).collect();
        assert!(next[0].starts_with("NOT READY") && next[1].contains("drawn_box"), "{basic}: {list}");
    }
    assert!(list.ends_with(": 14 proposals, 9 ready.\n"), "{list}");

    let made = accept(&drawing, &Accept::AllReady, &out).unwrap();
    assert_eq!(made.left_out.len(), 5);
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
    let made = accept(&read(Some(Unit::Mm)), &Accept::parse("3,5").unwrap(), &out).unwrap();
    assert_eq!(made.pack.balloon_count, 2);
    assert_eq!(names(&out), ["ballooned.pdf", "form3-starter.csv"].map(String::from).into());
    assert_eq!(std::fs::read_to_string(out.join("form3-starter.csv")).unwrap(), TABLE);
    assert_eq!(made.left_out.len(), 13);
    let summary = made.summary();
    for (i, (t, _)) in CALLOUTS.iter().enumerate().filter(|(i, _)| ![2, 4].contains(i)) {
        assert!(summary.contains(&format!("{:>3}  \"{t}\"", i + 1)), "{t}: {summary}");
    }
    let accepted = "Balloons placed: 2\n    3  \"Ø12.00 ±0.05\"\n       read as: Diameter 12.00 limits -0.05 to +0.05 (deviation) mm\n    5 ";
    assert!(summary.starts_with(accepted), "{summary}");
    let (_, left_out) = summary.split_once("LEFT OUT").unwrap();
    assert!(!left_out.contains("12.00"), "{summary}");
    assert!(summary.contains(&format!("into {}\n", out.display().to_string().replace('\\', "\\\\"))), "{summary}");
    std::fs::remove_dir_all(out).unwrap();
}

#[test]
fn the_same_decision_gives_the_same_files() {
    let files = ["a", "b"].map(|name| {
        let out = folder(&format!("same-{name}"));
        accept(&read(Some(Unit::Mm)), &Accept::AllReady, &out).unwrap();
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
    for (which, error) in [("3,6", "report.proposal_incomplete: proposal 6"), ("3,16", "there is no proposal 16")] {
        let e = accept(&read(Some(Unit::Mm)), &Accept::parse(which).unwrap(), &out).unwrap_err();
        assert_eq!(e.to_string(), error);
    }
    let no_dialect = Drawing::read(&bracket(), None, Some(Unit::Mm)).unwrap();
    assert!(no_dialect.listing().contains("with --dialect before you accept"));
    let e = accept(&no_dialect, &Accept::AllReady, &out).unwrap_err();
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
    let e = accept(&read(Some(Unit::Mm)), &Accept::AllReady, &out).unwrap_err();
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
    let id = read(Some(Unit::Mm)).list_id().to_owned();
    let end = format!("Nothing is accepted yet. To accept, add --list {id} --accept … --out …\n");
    assert!(text(&list.stdout).ends_with(&end), "{}", text(&list.stdout));
    assert!(!out.exists());

    // Without the standard nothing can be accepted, so no id is offered that would never be valid.
    let bare = program(&["--balloon", &file]);
    assert!(text(&bare.stdout).ends_with("before you accept.\nNothing in this list can be accepted.\n"));
    let decision = ["--list", &id, "--accept", "all", "--out", &dir, "--json"];
    // The person read mm. Inches would be in the table here.
    let other = program(&[&["--balloon", &file, "--dialect", "asme", "--unit", "in"][..], &decision].concat());
    assert_eq!(other.status.code(), Some(1));
    assert!(text(&other.stdout).contains("this is not the list that --list names"), "{}", text(&other.stdout));
    assert!(!out.exists());
    let made = program(&[&["--balloon", &file, "--dialect", "asme", "--unit", "mm"][..], &decision].concat());
    assert_eq!(made.status.code(), Some(0), "{}", text(&made.stderr));
    let CValue::Obj(envelope) = parse(&made.stdout).unwrap() else { panic!() };
    assert!(envelope.values().any(|v| matches!(v, CValue::Obj(m) if m.contains_key("result"))), "{envelope:?}");
    assert_eq!(names(&out).len(), 2);
    std::fs::remove_dir_all(&out).unwrap();

    let demo = program(&["--balloon-demo", "--out", &dir]);
    assert_eq!(demo.status.code(), Some(0), "{}", text(&demo.stderr));
    let shown = text(&demo.stdout);
    let (list, rest) = shown.split_once("The demo accepts all that is ready.").unwrap();
    assert!(list.starts_with("Drawing sha256:") && list.contains("14 proposals, 9 ready."), "{shown}");
    assert!(rest.contains("Balloons placed: 9\n") && rest.contains("LEFT OUT"), "{shown}");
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
        (&["--balloon", &file, "--accept", "all"], "--list, --accept and --out go together"),
        (&["--balloon", &file, "--out", &dir], "--list, --accept and --out go together"),
        (&["--balloon", &file, "--list", "0"], "--list, --accept and --out go together"),
        (&["--balloon", &file, "--accept", "all", "--out", &dir], "--list, --accept and --out go together"),
        (&["--balloon", &file, "--list", "0", "--accept", "all", "--out", &dir], "this is not the list"),
        (&["--balloon", &file, "--balloon", &file], "--balloon: only one drawing at a time"),
        (&["--balloon", &file, "--balloon-demo", "--out", &dir], "--balloon-demo: only one drawing at a time"),
        (&["--balloon-demo", "--balloon", &file, "--out", &dir], "--balloon: only one drawing at a time"),
        (&["--balloon-demo", "--out", &dir, "--list", "0"], "--balloon-demo takes only"),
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
        (&["--balloon", "no\u{202e}such.pdf"], "no\\u{202e}such.pdf: "),
        (&["--balloon", concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")], "the drawing cannot be read: "),
    ] {
        let o = program(args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(text(&o.stderr).contains(error), "{args:?}: {}", text(&o.stderr));
        assert!(o.stdout.is_empty() && !out.exists(), "{args:?}");
    }
}
