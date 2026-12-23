//! Acceptance criteria of spec node `RPT.OUTPUT.SHEET.CSV`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_report::bind::{ResolvedPage, ResolvedReport};
use fid_report_out::sheet::csv::{
    check, files, files_of, leftovers, planned_event, prepare, CsvRequest, DecimalMark, MAX_TABLES,
};
use fid_report_out::sheet::SheetExportError;
use fid_report_out::{ExportError, ExportMeta, ExportReceipt, ExportSink, ExportedFile, RendererVersion};
use fid_report_pdf::picture::NO_PICTURES;
use fid_types::Digest;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

const BRACKET: &[u8] = include_bytes!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
const INJECTION: &[u8] = include_bytes!("../../../fixtures/rpt/output/sheet/injection.json");
/// Written by `make_csv_fixtures.py`, which does not use this crate.
const EXPECTED: [(&str, &[u8]); 3] = [
    ("bracket-01.csv", include_bytes!("../../../fixtures/rpt/output/sheet/bracket-01.csv")),
    ("bracket-02.csv", include_bytes!("../../../fixtures/rpt/output/sheet/bracket-02.csv")),
    ("bracket-meta.json", include_bytes!("../../../fixtures/rpt/output/sheet/bracket-meta.json")),
];

/// An export root `exports`.
struct Root {
    dir: PathBuf,
    set: RootSet,
    local: BTreeSet<RootId>,
}

impl Root {
    fn new(test: &str) -> Root {
        let dir = std::env::temp_dir().join(format!("fid-report-csv-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let id = RootId::new("exports").unwrap();
        let mut set = RootSet::new();
        set.insert(id.clone(), RootAccess::Export, &dir);
        Root { dir, set, local: [id].into() }
    }

    fn sink(&self) -> ExportSink<'_> {
        ExportSink::new(&self.set, &self.local)
    }

    /// Names and contents, sorted.
    fn files(&self) -> Vec<(String, Vec<u8>)> {
        let entries = fs::read_dir(&self.dir).unwrap().map(|e| e.unwrap());
        let mut files: Vec<_> =
            entries.map(|e| (e.file_name().into_string().unwrap(), fs::read(e.path()).unwrap())).collect();
        files.sort();
        files
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        fs::write(self.dir.join(name), bytes).unwrap();
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn bracket() -> ResolvedReport {
    ResolvedReport::from_canonical_bytes(BRACKET).unwrap()
}

fn request(report: &ResolvedReport, overwrite: bool) -> CsvRequest<'_> {
    CsvRequest {
        report,
        root: "root://exports",
        base: "bracket",
        overwrite,
        si: false,
        decimal_mark: DecimalMark::Point,
    }
}

fn expected() -> Vec<(String, Vec<u8>)> {
    EXPECTED.iter().map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec())).collect()
}

/// The CSV file of a table of one column with these texts.
fn column(title: &str, texts: &[&str]) -> String {
    let json = |t: &str| String::from_utf8(to_canonical_bytes(&CValue::Str(t.to_owned())).unwrap()).unwrap();
    let rows: Vec<String> = texts.iter().map(|t| format!(r#"[{{"kind":"text","text":{}}}]"#, json(t))).collect();
    csv_of(&format!(r#"{{"header":[{}],"rows":[{}],"schema":"resolved_table@1"}}"#, json(title), rows.join(",")))
}

/// The CSV file of a report with only this table.
fn csv_of(payload: &str) -> String {
    let mut report = bracket();
    for page in &mut report.pages {
        page.blocks.retain(|b| b.kind.as_str() == "table");
    }
    report.pages.retain(|p| !p.blocks.is_empty());
    report.pages.truncate(1);
    report.pages[0].blocks.truncate(1);
    report.pages[0].blocks[0].payload = parse(payload.as_bytes()).unwrap();
    String::from_utf8(files(&report, "t", false, DecimalMark::Point).unwrap().swap_remove(0).1).unwrap()
}

/// What a program reads that splits fields at `separator` and takes quotes away only around a field.
fn read_by(csv: &str, separator: char) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut chars = csv.chars().peekable();
    while let Some(c) = chars.next() {
        let field = fields.last_mut().unwrap();
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => field.extend(chars.next()),
            '"' if quoted => quoted = false,
            '"' if field.is_empty() => quoted = true,
            '\r' if !quoted && chars.peek() == Some(&'\n') => {}
            c if !quoted && (c == separator || c == '\n') => fields.push(String::new()),
            c => field.push(c),
        }
    }
    fields
}

/// AC-1: the files of the bracket report are the expected ones, with one event that lists them.
#[test]
fn ac1_the_bracket_report_gives_the_expected_files() {
    let root = Root::new("ac1");
    let report = bracket();
    let prepared = prepare(&request(&report, false), &root.sink(), Principal::Agent).unwrap();
    assert!(root.files().iter().all(|(name, _)| name.starts_with(".fid-tmp-")), "{:?}", root.files());
    let (event, receipts) = (prepared.event(), prepared.receipts());
    assert_eq!(prepared.place().unwrap(), receipts);
    assert_eq!(root.files(), expected());

    let named: Vec<_> = receipts.iter().map(|r| (r.name.as_str(), r.bytes)).collect();
    assert_eq!(named, EXPECTED.map(|(name, bytes)| (name, bytes.len() as u64)));
    let CValue::Obj(event) = event else { panic!() };
    assert_eq!(event["files"], CValue::Arr(receipts.iter().map(ExportReceipt::to_value).collect()));
    assert_eq!(event["report"], CValue::Str(report.digest.as_str().to_owned()));
    let renderer = [("id", "csv"), ("version", "1.4.0")].map(|(k, v)| (k.to_owned(), CValue::Str(v.into())));
    assert_eq!(event["renderer"], CValue::Obj(renderer.into()));
    assert_eq!(
        (&event["type"], &event["overwrite"]),
        (&CValue::Str("report.export_csv@1".into()), &CValue::Bool(false))
    );
    let receipt = String::from_utf8(to_canonical_bytes(&receipts[0].to_value()).unwrap()).unwrap();
    let digest = receipts[0].sha256.as_str();
    assert_eq!(
        receipt,
        format!(r#"{{"bytes":"154","name":"bracket-01.csv","root":"root://exports","sha256":"{digest}"}}"#)
    );
}

/// AC-2: a second export replaces the files with the same bytes.
#[test]
fn ac2_a_second_export_gives_the_same_bytes() {
    let root = Root::new("ac2");
    let report = bracket();
    root.put("bracket-02.csv", b"older");
    for _ in 0..2 {
        let prepared = prepare(&request(&report, true), &root.sink(), Principal::Agent).unwrap();
        let CValue::Obj(event) = prepared.event() else { panic!() };
        assert_eq!(event["overwrite"], CValue::Bool(true));
        prepared.place().unwrap();
        assert_eq!(root.files(), expected());
    }
}

/// AC-3: no text can be taken for a formula, whichever separator the reader uses.
#[test]
fn ac3_no_field_starts_like_a_formula() {
    let CValue::Arr(cases) = parse(INJECTION).unwrap() else { panic!() };
    let text = |case: &CValue| match case {
        CValue::Arr(c) => match &c[0] {
            CValue::Str(s) => s.clone(),
            _ => panic!(),
        },
        _ => panic!(),
    };
    let fixture: Vec<String> = cases.iter().map(text).collect();
    let inside = [
        "ok;=1+1",
        "ok; +1",
        "ok\t@A1",
        "ok\n-1",
        "ok\r\n\u{ff1d}1",
        "ok\r=1",
        "ok;\"=1+1\"",
        "a,b;=1",
        "ok; \u{a0}=1",
        "ok;\u{feff}=1",
    ];
    let all: Vec<&str> = fixture.iter().map(String::as_str).chain(inside).collect();
    let csv = column("=1;+1", &all);
    // As the first column, and as the second, where a quote is inside the field for other separators.
    let second = format!("1,{}", csv.replace("\r\n", "\r\n1,"));
    let hidden = |c: char| c == '"' || c.is_whitespace() || fid_types::text::is_forbidden_char(c);
    // Some programs start a line at a lone CR.
    let lines = second.replace("\r\n", "\n").replace('\r', "\n");
    for csv in [&csv, &second, &lines] {
        for separator in [',', ';', '\t'] {
            for field in read_by(csv, separator) {
                let first = field.trim_start_matches(hidden).chars().next();
                let formula =
                    matches!(first, Some('=' | '+' | '-' | '@' | '\u{ff1d}' | '\u{ff0b}' | '\u{ff0d}' | '\u{ff20}'));
                assert!(!formula, "{field:?} at {separator:?} in {csv:?}");
            }
        }
    }
    // A program that splits at semicolons takes a line as one cell, so none may start with a minus.
    let number = |canonical: &str| {
        let members = r#""display":"1","labels":[],"markers":[],"unit":"1""#;
        format!(r#"{{"kind":"value","value":{{"canonical":"{canonical}",{members}}}}}"#)
    };
    let row = |v: &str| format!(r#"[{},{{"kind":"text","text":"2+cmd|' /C calc'!A0"}}]"#, number(v));
    let table = |rows: &[String]| {
        csv_of(&format!(r#"{{"header":["V","T"],"rows":[{}],"schema":"resolved_table@1"}}"#, rows.join(",")))
    };
    assert_eq!(table(&[row("5")]), "V,T\r\n5,2+cmd|' /C calc'!A0\r\n");
    let expected = "Row,V,T\r\n1,5,2+cmd|' /C calc'!A0\r\n2,-5,2+cmd|' /C calc'!A0\r\n";
    assert_eq!(table(&[row("5"), row("-5")]), expected);
    // Elsewhere in the line it is no start.
    assert_eq!(table(&[format!("[{},{}]", number("5"), number("-5"))]), "V,T\r\n5,-5\r\n");
    // With the right separator the texts are there, each with its apostrophe.
    let read = read_by(&csv, ',');
    assert_eq!(read[0], "'=1;'+1");
    assert_eq!(read[1], "'=HYPERLINK(\"https://example.invalid\",\"click\")");
    assert_eq!(read.last().unwrap(), "");
    assert!(read.contains(&"ok;'=1+1".to_owned()) && read.contains(&"a=1".to_owned()));
}

#[test]
fn fields_are_quoted_where_they_have_to_be() {
    let csv = column("Text, \"all\"", &["a,b", "say \"x\"", "two\nlines", "cr\rhere", "plain; text - 1", "", "µ°"]);
    let expected = [
        "\"Text, \"\"all\"\"\"",
        "\"a,b\"",
        "\"say \"\"x\"\"\"",
        "\"two\nlines\"",
        "\"cr\rhere\"",
        "plain; text - 1",
        "\"\"",
        "µ°",
        "",
    ];
    assert_eq!(csv, expected.join("\r\n"));
}

#[test]
fn direct_render_cannot_use_a_number_to_bypass_text_quoting() {
    use fid_report_out::sheet::cell::{Cell, HeaderCell, SafeText, SheetTable};
    use fid_report_out::sheet::csv::render;

    let number = |s: &str, decimals| Cell::Number { canonical: s.into(), decimals };
    let table = SheetTable {
        name: "table_01".into(),
        block: "test".into(),
        header: vec![HeaderCell { text: SafeText::new("Value"), unit: None }],
        rows: vec![
            vec![number("1.250", 3)],
            vec![number("1.250", 1)],
            vec![number("=1+1", 0)],
            vec![number("1,2;\"\u{200b}＝1\t@2\r\n+3", 0)],
        ],
    };
    let csv = render(&table, DecimalMark::Point);
    assert_eq!(read_by(&csv, ','), ["Value", "1.250", "'1.250", "'=1+1", "'1,2;\"\u{200b}'＝1\t'@2\r\n'+3", ""]);
    assert!(csv.starts_with("Value\r\n1.250\r\n"));
    let plus = SheetTable { rows: vec![vec![number("+0.1", 1)]], ..table };
    assert_eq!(read_by(&render(&plus, DecimalMark::Point), ','), ["Value", "'+0.1", ""]);
}

/// AC-4: an existing file stops the export before anything is in place.
#[test]
fn ac4_an_existing_file_leaves_everything_as_it_was() {
    let root = Root::new("ac4");
    let report = bracket();
    root.put("bracket-02.csv", b"mine");
    let before = root.files();
    for result in [
        prepare(&request(&report, false), &root.sink(), Principal::Agent).map(|_| ()),
        check(&request(&report, false), &root.sink(), Principal::Agent).map(|_| ()),
    ] {
        let e = result.unwrap_err();
        assert_eq!(
            (e.code(), e.to_string().as_str()),
            ("report.export_exists", "report.export_exists{bracket-02.csv}")
        );
        assert_eq!(root.files(), before);
    }
}

/// AC-5: compare the printed digits, including trailing zeroes. The PDF writer's
/// shaped lines are checked against the PDF's decoded text by check_pdf.py.
#[test]
fn ac5_every_number_matches_the_corresponding_pdf_text() {
    use fid_report_pdf::layout::{lay_out, Item, Setup};
    use fid_report_pdf::text::FontSet;

    let report = bracket();
    let exported = files(&report, "bracket", false, DecimalMark::Point).unwrap();
    let mut csv = Vec::new();
    for (i, (_, bytes)) in exported.iter().take(2).enumerate() {
        // The first table numbers its three stages. In the second, CSV orders
        // each characteristic by stage, PDF by measured/deviation/uncertainty.
        let columns: &[usize] = if i == 0 { &[0] } else { &[2, 6, 12, 18, 7, 13, 19, 8, 14, 20] };
        for line in std::str::from_utf8(bytes).unwrap().lines().skip(1) {
            let fields = read_by(line, ',');
            csv.extend(columns.iter().map(|&c| fields[c].clone()));
        }
    }
    let layout = lay_out(&report.to_value(), &Setup::default(), &FontSet::bundled().unwrap(), &NO_PICTURES).unwrap();
    let golden = include_str!("../../../fixtures/rpt/output/layout/bracket_3stage.layout.json");
    assert!(layout.to_canonical_bytes().unwrap() == golden.trim_end().as_bytes());
    let ids: Vec<_> = report
        .pages
        .iter()
        .flat_map(|p| &p.blocks)
        .filter(|b| b.kind.as_str() == "table")
        .map(|b| b.id.to_string())
        .collect();
    let mut printed = Vec::new();
    for block in layout.pages.iter().flat_map(|p| &p.boxes) {
        for item in &block.items {
            let Item::Line { runs, .. } = item else { continue };
            let text: String = runs.iter().map(|r| r.text.as_str()).collect();
            if block.block == ids[0] && text.parse::<u32>().is_ok() {
                printed.push(text);
            } else if block.block == ids[1] {
                if let Some((digits, _)) = text.split_once(" mm") {
                    printed.push(digits.to_owned());
                }
            }
        }
    }
    assert_eq!(printed.len(), 3 + 50 * 10);
    assert_eq!(csv, printed);
}

/// AC-6: a file that appears after the checks is not replaced, and the error names what is in place.
#[test]
fn a_move_that_fails_names_the_files_in_place() {
    let report = bracket();
    let cases = [("bracket-01.csv", None), ("bracket-02.csv", Some("bracket-01.csv"))];
    for (late, placed) in cases {
        let root = Root::new(&format!("late-{late}"));
        let prepared = prepare(&request(&report, false), &root.sink(), Principal::Agent).unwrap();
        root.put(late, b"other");
        let e = prepared.place().unwrap_err();
        let mut left = vec![(late.to_owned(), b"other".to_vec())];
        match placed {
            None => assert!(matches!(e, SheetExportError::Export(ExportError::Exists { .. })), "{e}"),
            Some(name) => {
                assert_eq!(e.code(), "report.export_partial");
                let text = format!("report.export_partial{{report.export_exists{{{late}}}; in place: {name}}}");
                assert_eq!(e.to_string(), text);
                left.insert(0, expected().swap_remove(0));
            }
        }
        assert_eq!(root.files(), left);
    }
}

/// File numbers go on after 99, up to a limit.
#[test]
fn many_tables_have_a_name_each() {
    let mut report = bracket();
    let page = report.pages.iter_mut().find(|p| p.blocks.iter().any(|b| b.kind.as_str() == "table")).unwrap();
    page.blocks.retain(|b| b.kind.as_str() == "table");
    let block = page.blocks[0].clone();
    let page = page.clone();
    let of = |n: usize| ResolvedReport {
        pages: vec![ResolvedPage { blocks: vec![block.clone(); n], ..page.clone() }],
        ..report.clone()
    };
    let names: Vec<String> =
        files(&of(MAX_TABLES), "b", false, DecimalMark::Point).unwrap().into_iter().map(|(n, _)| n).collect();
    assert_eq!((names[0].as_str(), names[99].as_str(), names[199].as_str()), ("b-01.csv", "b-100.csv", "b-200.csv"));
    let e = files(&of(MAX_TABLES + 1), "b", false, DecimalMark::Point).unwrap_err();
    assert_eq!(e.to_string(), "report.unsupported_block{too many tables}");
}

/// A dry run gives the receipts of the export and changes nothing; an export that is given up neither.
#[test]
fn a_dry_run_changes_nothing() {
    let root = Root::new("dry");
    let report = bracket();
    let dry = check(&request(&report, false), &root.sink(), Principal::Agent).unwrap();
    assert!(root.files().is_empty());
    let prepared = prepare(&request(&report, false), &root.sink(), Principal::Agent).unwrap();
    assert_eq!(prepared.receipts(), dry);
    drop(prepared);
    assert!(root.files().is_empty());
    root.put("bracket-01.csv", b"older");
    assert_eq!(check(&request(&report, true), &root.sink(), Principal::Agent).unwrap(), dry);
    assert_eq!(root.files(), [("bracket-01.csv".to_owned(), b"older".to_vec())]);
}

#[test]
fn refusals_have_the_code_of_the_step() {
    let root = Root::new("refused");
    let report = bracket();
    let mut no_table = bracket();
    no_table.pages.clear();
    let ok = request(&report, false);
    for (request, code) in [
        (CsvRequest { si: true, ..ok }, "report.units_mismatch"),
        (CsvRequest { report: &no_table, ..ok }, "report.unsupported_block"),
        (CsvRequest { base: "", ..ok }, "report.export_name_invalid"),
        (CsvRequest { base: "../x", ..ok }, "report.export_name_invalid"),
        (CsvRequest { root: "C:/", ..ok }, "raw_path_forbidden"),
        (CsvRequest { root: "root://other", ..ok }, "root_not_found"),
    ] {
        assert_eq!(prepare(&request, &root.sink(), Principal::Agent).unwrap_err().code(), code);
        assert_eq!(check(&request, &root.sink(), Principal::Agent).unwrap_err().code(), code);
    }
    assert!(root.files().is_empty());
}

/// The notes that a table can have for each row change nothing for a table that has none. The digest is the one
/// of the file before there were such notes.
#[test]
fn a_table_without_notes_of_its_rows_stays_as_it_was() {
    let csv = csv_of(PLAIN);
    assert_eq!(csv.lines().count(), 3, "{csv}");
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(csv.as_bytes()).0);
    assert_eq!(digest.as_str(), "sha256:2359faf27354de9d12a9245eb966723d9b22970bef4176b7158b4d0223189e91");
}

/// A table with a value that has labels, a value without any and a missing one.
const PLAIN: &str = r#"{"schema":"resolved_table@1","header":["Name","Measured",""],"rows":[
    [{"kind":"text","text":"Bore"},{"kind":"value","value":{"canonical":"8.031","display":"8.031","formatter":"fmt.length@1","labels":["interpretation: provisional"],"markers":[],"side":"above","unit":"mm"}},{"kind":"missing","text":"not provided"}],
    [{"kind":"text","text":"Depth"},{"kind":"value","value":{"canonical":"12.5","display":"12.5","formatter":"fmt.length@1","labels":[],"markers":[],"side":"not_applicable","unit":"mm"}},{"kind":"text","text":""}]]}"#;

/// What the report does not show is in a file of its own after the tables, and changes none of those.
#[test]
fn what_is_missing_is_in_the_last_file() {
    let before = fid_report_out::sheet::csv::files(&bracket(), "b", false, DecimalMark::Point).unwrap();
    let mut report = bracket();
    let mut block = report.pages[0].blocks[0].clone();
    block.kind = fid_report::doc::BlockKindId::new("text").unwrap();
    let text = |t: &str| CValue::Str(t.to_owned());
    let payload = [
        ("schema", text("resolved_text@1")),
        ("key", text(ResolvedReport::LEFT_OUT_KEY)),
        ("text", text("1 mesh is not in this report: Scan, first.\n=1 other")),
    ];
    block.payload = CValue::Obj(payload.map(|(k, v)| (k.to_owned(), v)).into());
    report.pages[0].blocks.push(block);
    let after = fid_report_out::sheet::csv::files(&report, "b", false, DecimalMark::Point).unwrap();
    let tables = before.len() - 1;
    assert_eq!(after[..tables], before[..tables]);
    assert_eq!(after.len(), before.len() + 1);
    let (name, bytes) = &after[tables];
    assert_eq!(name, "b-not-in-report.csv");
    // The file can stay beside those of a later export, so it says of which report it is.
    let of = format!("{},{}\r\n", report.digest.as_str(), report.provenance.head.digest().as_str());
    let header = "Not in this report,Report,State of the project\r\n";
    let expected = format!("{header}\"1 mesh is not in this report: Scan, first.\",{of}'=1 other,{of}");
    assert_eq!(String::from_utf8(bytes.clone()).unwrap(), expected);
}

/// Files that the export before wrote and this one does not replace are named, also before anything is written. A file
/// that somebody else put there, or changed, is never called one of them, whatever its name is.
#[test]
fn only_files_that_the_export_before_wrote_are_named() {
    let root = Root::new("leftovers");
    let report = bracket();
    let now = request(&report, true);
    let none: [&str; 0] = [];
    for name in ["bracket-01.csv", "bracket-03.csv", "bracket-12.csv", "bracket-not-in-report.csv"] {
        fs::write(root.dir.join(name), b"part,length\r\n12,20.03\r\n").unwrap();
    }
    let named = || {
        let planned = check(&now, &root.sink(), Principal::Agent).unwrap();
        leftovers(&now, &root.sink(), &planned, vec![]).unwrap()
    };
    // No export has been here, and a record that is none or an old one says nothing.
    assert_eq!(named(), none);
    let meta = root.dir.join("bracket-meta.json");
    for record in ["", "{}", "[1]", r#"{"schema":"export_meta@1"}"#, r#"{"files":[{}],"schema":"export_meta@1"}"#] {
        fs::write(&meta, record).unwrap();
        assert_eq!(named(), none, "{record}");
    }
    // One with 3 tables and a list of what is missing.
    let old: [(&str, &[u8]); 3] =
        [("bracket-03.csv", b"three"), ("bracket-04.csv", b"four"), ("bracket-not-in-report.csv", b"missing")];
    for (name, bytes) in old {
        fs::write(root.dir.join(name), bytes).unwrap();
    }
    let strange =
        [("../a-03.csv", &b"x"[..]), ("a-03.csv", b"x"), ("bracket-05.csv", b"gone"), ("bracket-1.csv", b"x")];
    fs::write(root.dir.join("a-03.csv"), b"x").unwrap();
    fs::write(root.dir.join("bracket-1.csv"), b"x").unwrap();
    let first = [("bracket-01.csv", &b"first"[..])];
    let files = old.iter().chain(&strange).chain(&first).map(|(name, bytes)| ExportedFile {
        name: (*name).to_owned(),
        bytes: bytes.len() as u64,
        sha256: Digest::from_bytes(fid_canon::digest_bytes(bytes).0),
    });
    let renderer = RendererVersion::new("csv", "1.3.0").unwrap();
    let record = ExportMeta::new(&report, renderer).with_files(files.collect());
    fs::write(&meta, record.to_canonical_bytes().unwrap()).unwrap();
    assert_eq!(named(), old.map(|(name, _)| name));
    // Somebody keeps measurements under the name of an old table.
    fs::write(root.dir.join("bracket-04.csv"), b"mine").unwrap();
    let left = ["bracket-03.csv", "bracket-not-in-report.csv"];
    let staged = prepare(&now, &root.sink(), Principal::Agent).unwrap();
    assert_eq!(leftovers(&now, &root.sink(), &staged.receipts(), vec![]).unwrap(), left);
    staged.place().unwrap();
    assert_eq!(fs::read(root.dir.join("bracket-12.csv")).unwrap(), b"part,length\r\n12,20.03\r\n");
    assert_eq!(fs::read(root.dir.join("bracket-04.csv")).unwrap(), b"mine");
    // The next export finds the record of this one, which replaced all its files.
    assert_eq!(named(), none);
    // The journal knows every export into this folder. Another one with a table of the same name is in another folder.
    let file = |name: &str, bytes: &[u8], root: &str| {
        let sha256 = Digest::from_bytes(fid_canon::digest_bytes(bytes).0);
        format!(
            r#"{{"bytes":"{}","name":"{name}","root":"root://{root}","sha256":"{}"}}"#,
            bytes.len(),
            sha256.as_str()
        )
    };
    let event = |command: &str, files: &[String]| {
        parse(format!(r#"{{"files":[{}],"type":"{command}"}}"#, files.join(",")).as_bytes()).unwrap()
    };
    let old_files = old.map(|(name, bytes)| file(name, bytes, "exports"));
    let earlier = files_of(&event("report.export_csv@1", &old_files), "root://exports");
    assert_eq!(earlier.len(), 3);
    let planned = check(&now, &root.sink(), Principal::Agent).unwrap();
    let found = leftovers(&now, &root.sink(), &planned, earlier).unwrap();
    assert_eq!(found, left);
    assert!(files_of(&event("report.export_html@1", &old_files), "root://exports").is_empty());
    assert!(files_of(&event("report.export_csv@1", &old_files), "root://other").is_empty());
    // What a real export journals can be read back, and a dry run plans the same event with the older files in it.
    let staged = prepare(&now, &root.sink(), Principal::Agent).unwrap();
    assert_eq!(files_of(&staged.event(), "root://exports").len(), planned.len());
    let CValue::Obj(mut event) = planned_event(&now, &planned, &found) else { panic!() };
    let names = event.remove("leftovers").unwrap();
    assert_eq!(names, CValue::Arr(left.map(|n| CValue::Str(n.to_owned())).into()));
    assert_eq!(CValue::Obj(event), staged.event());
}

/// AC-8: a spreadsheet that is set to decimal commas splits at semicolons and reads the numbers right.
#[test]
fn ac8_numbers_with_decimal_commas() {
    use fid_report_out::sheet::cell::{Cell, HeaderCell, SafeText, SheetTable};
    use fid_report_out::sheet::csv::render;

    let text = |s: &str| Cell::Text(SafeText::new(s));
    let number = |s: &str, decimals| Cell::Number { canonical: s.into(), decimals };
    let table = SheetTable {
        name: "table_01".into(),
        block: "test".into(),
        header: ["Value [mm]", "Note", "Limits", "Points"]
            .map(|t| HeaderCell { text: SafeText::new(t), unit: None })
            .into(),
        rows: vec![vec![number("20.013", 3), text("a;b"), text("min 19.95 mm, max 20.05 mm"), number("1200", 0)]],
    };
    let csv = render(&table, DecimalMark::Comma);
    assert_eq!(csv, "Value [mm];Note;Limits;Points\r\n20,013;\"a;b\";min 19.95 mm, max 20.05 mm;1200\r\n");
    // A cell that the report marks as nothing but quantities, as it does with limits, follows the option.
    let mut marked = table.clone();
    marked.rows[0][2] = Cell::Quantities(SafeText::new("min 19.95 mm, max 20.05 mm"));
    let csv = render(&marked, DecimalMark::Comma);
    assert_eq!(csv, "Value [mm];Note;Limits;Points\r\n20,013;\"a;b\";min 19,95 mm, max 20,05 mm;1200\r\n");
    assert_eq!(render(&marked, DecimalMark::Point), render(&table, DecimalMark::Point));
    let first = "Value [mm],Note,Limits,Points\r\n20.013,a;b,\"min 19.95 mm, max 20.05 mm\",1200\r\n";
    assert_eq!(render(&table, DecimalMark::Point), first);
    // A row that starts with a negative number has its own number in front here too.
    let table = SheetTable { header: table.header[..1].into(), rows: vec![vec![number("-0.5", 1)]], ..table };
    assert_eq!(render(&table, DecimalMark::Comma), "Row;Value [mm]\r\n1;-0,5\r\n");
    let report = bracket();
    let root = Root::new("comma");
    let comma = CsvRequest { decimal_mark: DecimalMark::Comma, ..request(&report, false) };
    let CValue::Obj(event) = prepare(&comma, &root.sink(), Principal::Agent).unwrap().event() else { panic!() };
    assert_eq!(event["decimal_mark"], CValue::Str("comma".into()));
}

/// The facts of a comparison are for calculating too: a number is a number, and its unit is beside it.
#[test]
fn facts_have_their_numbers_and_units_in_columns() {
    let rows = [
        ("Scan", "", "4711"),
        ("Points", "19980", "19 980"),
        ("Lowest", "-0.2970 mm", "-0.2970 mm"),
        ("Highest", "0.2030 mm", "+0.2030 mm"),
        ("Remark", "", "-x is open"),
    ];
    let rows = rows.map(|(name, number, shown)| {
        let number = if number.is_empty() { String::new() } else { format!(r#""number":"{number}","#) };
        format!(r#"[{{"kind":"text","text":"{name}"}},{{"kind":"source_value",{number}"text":"{shown}"}}]"#)
    });
    let of = |header: &str| {
        csv_of(&format!(r#"{{"header":[{header}],"rows":[{}],"schema":"resolved_table@1"}}"#, rows.join(",")))
    };
    let facts = "Name,Value,Unit\r\nScan,4711,\r\nPoints,19980,\r\nLowest,-0.2970,mm\r\nHighest,0.2030,mm\r\n\
                 Remark,'-x is open,\r\n";
    assert_eq!(of(r#""","""#), facts);
    // A table with titles has the unit in the title, as before, and no plus and no groups either.
    let titled = of(r#""Name","Is""#);
    assert!(titled.contains("19980") && titled.contains("0.2030") && !titled.contains('+'), "{titled}");
}
