//! Acceptance criteria of spec node `RPT.OUTPUT.SHEET.XLSX`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_project::uuid_v5;
use fid_report::bind::ResolvedReport;
use fid_report::doc::BlockKindId;
use fid_report_out::sheet::cell::{Cell, HeaderCell, SafeText, SheetTable};
use fid_report_out::sheet::xlsx::{
    check, prepare, render, workbook, XlsxRequest, MAX_COLUMNS, MAX_ROWS, MAX_TABLES, MAX_TEXT,
};
use fid_report_out::ExportSink;
use fid_report_pdf::picture::{Pictures, NO_PICTURES};
use fid_types::Digest;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

const BRACKET: &[u8] = include_bytes!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
const INJECTION: &[u8] = include_bytes!("../../../fixtures/rpt/output/sheet/injection.json");
const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/rpt/output/sheet/bracket.xlsx");

/// An export root `exports`.
struct Root {
    dir: PathBuf,
    set: RootSet,
    local: BTreeSet<RootId>,
}

impl Root {
    fn new(test: &str) -> Root {
        let dir = std::env::temp_dir().join(format!("fid-report-xlsx-{}-{test}", std::process::id()));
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

    fn files(&self) -> Vec<(String, Vec<u8>)> {
        let entries = fs::read_dir(&self.dir).unwrap().map(|e| e.unwrap());
        entries.map(|e| (e.file_name().into_string().unwrap(), fs::read(e.path()).unwrap())).collect()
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

fn request(report: &ResolvedReport, overwrite: bool) -> XlsxRequest<'_> {
    XlsxRequest { report, pictures: &NO_PICTURES, root: "root://exports", name: "bracket.xlsx", overwrite, si: false }
}

fn table(columns: usize, rows: Vec<Vec<Cell>>) -> SheetTable {
    let header = (0..columns).map(|_| HeaderCell { text: SafeText::new("H"), unit: None }).collect();
    SheetTable { name: "table_01".into(), block: "block-7".into(), header, rows }
}

fn number(canonical: &str) -> Cell {
    let decimals = canonical.split_once('.').map_or(0, |(_, part)| part.len());
    Cell::Number { canonical: canonical.into(), decimals }
}

/// The part `name` of a workbook, whose entries are not compressed.
fn part(book: &[u8], name: &str) -> String {
    let word = |at: usize, n: usize| book[at..at + n].iter().rev().fold(0, |v, &b| v << 8 | usize::from(b));
    let mut at = 0;
    while book[at..].starts_with(b"PK\x03\x04") {
        let (size, start) = (word(at + 18, 4), at + 30 + word(at + 26, 2));
        if &book[at + 30..start] == name.as_bytes() {
            return String::from_utf8(book[start..start + size].to_vec()).unwrap();
        }
        at = start + size;
    }
    panic!("{name}")
}

/// What is between the tags of the first sheet's rows, one text for each row.
fn rows(table: &SheetTable) -> Vec<String> {
    let sheet = part(&render(std::slice::from_ref(table), "{}").unwrap(), "xl/worksheets/sheet1.xml");
    let data = sheet.split_once("<sheetData>").unwrap().1.split_once("</sheetData>").unwrap().0;
    data.split("</row>").filter(|r| !r.is_empty()).map(str::to_owned).collect()
}

/// AC-1, AC-5: the bracket report gives the recorded bytes, each time, with one event. `check_xlsx.py`
/// reads the recorded file without this crate. After a change that is meant, set `FID_BLESS` to record it
/// anew.
#[test]
fn ac1_the_workbook_has_the_recorded_bytes() {
    let root = Root::new("ac1");
    let report = bracket();
    let dry = check(&request(&report, false), &root.sink(), Principal::Agent).unwrap();
    assert!(root.files().is_empty());
    for overwrite in [false, true] {
        let prepared = prepare(&request(&report, overwrite), &root.sink(), Principal::Agent).unwrap();
        assert_eq!(prepared.receipt(), &dry);
        let CValue::Obj(event) = prepared.event() else { panic!() };
        assert_eq!(event["files"], CValue::Arr(vec![dry.to_value()]));
        assert_eq!(event["report"], CValue::Str(report.digest.as_str().to_owned()));
        let renderer = [("id", "xlsx"), ("version", "1.3.0")].map(|(k, v)| (k.to_owned(), CValue::Str(v.into())));
        assert_eq!(event["renderer"], CValue::Obj(renderer.into()));
        assert_eq!(event["type"], CValue::Str("report.export_spreadsheet@1".into()));
        assert_eq!(event["overwrite"], CValue::Bool(overwrite));
        assert_eq!(prepared.place().unwrap(), dry);
    }
    let files = root.files();
    assert_eq!((files.len(), files[0].0.as_str()), (1, "bracket.xlsx"));
    if std::env::var_os("FID_BLESS").is_some() {
        fs::write(GOLDEN, &files[0].1).unwrap();
    }
    assert!(files[0].1 == fs::read(GOLDEN).unwrap(), "not the recorded bytes");
}

/// AC-2: a text that could be a formula is a text with an apostrophe.
#[test]
fn ac2_texts_are_never_formulas() {
    let CValue::Arr(cases) = parse(INJECTION).unwrap() else { panic!() };
    for case in &cases {
        let CValue::Arr(case) = case else { panic!() };
        let [CValue::Str(source), CValue::Bool(formula)] = &case[..] else { panic!("{case:?}") };
        let text = rows(&table(1, vec![vec![Cell::Text(SafeText::new(source))]])).swap_remove(1);
        if source.is_empty() {
            assert_eq!(text, "<row r=\"2\">");
            continue;
        }
        let start = "<row r=\"2\"><c r=\"A2\" s=\"0\" t=\"inlineStr\"><is><t xml:space=\"preserve\">";
        let shown = text.strip_prefix(start).and_then(|t| t.strip_suffix("</t></is></c>")).unwrap();
        assert_eq!(shown.starts_with('\'') && !source.starts_with('\''), *formula, "{source:?}");
    }
    // A title is a text like any other.
    let mut titled = table(1, vec![]);
    titled.header[0].text = SafeText::new("=1+1");
    assert!(rows(&titled)[0].contains(">'=1+1</t>"));
}

/// REQ-002: a number is a number where the program shows all its digits, and a text elsewhere.
#[test]
fn numbers_show_the_digits_they_have() {
    let kept = [
        "0",
        "12",
        "-0.5",
        "0.000",
        "1.2300",
        "123456789012345",
        "0.00123456789012345",
        "-100000.000000000000",
        "0.00000000000000000001",
    ];
    let other = [
        "1234567890.1234567",
        "1234567890123456",
        "1000000000000000",
        "0.1234567890123456",
        "-0.000",
        "-0",
        "0.000000000000000000001",
    ];
    for canonical in kept {
        let row = rows(&table(1, vec![vec![number(canonical)]])).swap_remove(1);
        assert_eq!(row, format!("<row r=\"2\"><c r=\"A2\" s=\"2\"><v>{canonical}</v></c>"));
    }
    for canonical in other {
        let row = rows(&table(1, vec![vec![number(canonical)]])).swap_remove(1);
        let text = format!("s=\"0\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{canonical}</t>");
        assert!(row.contains(&text), "{row}");
    }
    // A number that is a text makes no format, and no column that the format does not allow.
    let long = format!("0.{}", "1".repeat(300));
    let book = render(&[table(1, vec![vec![number(&long)]])], "{}").unwrap();
    assert!(!part(&book, "xl/styles.xml").contains("numFmts"));
    assert!(part(&book, "xl/worksheets/sheet1.xml").contains("width=\"63\""));
    // One format for each number of decimals, and columns that are wide enough.
    let cells = ["1.25", "7", "0.50", "-12345678901.1250"].map(number).to_vec();
    let mut two = cells.clone();
    two.reverse();
    let book = render(&[table(4, vec![cells]), table(4, vec![two])], "{}").unwrap();
    let styles = part(&book, "xl/styles.xml");
    let formats = "<numFmts count=\"3\"><numFmt numFmtId=\"164\" formatCode=\"0\"/>\
                   <numFmt numFmtId=\"165\" formatCode=\"0.00\"/><numFmt numFmtId=\"166\" formatCode=\"0.0000\"/>";
    assert!(styles.contains(formats), "{styles}");
    assert!(styles.contains("<cellXfs count=\"5\">"));
    let sheet = part(&book, "xl/worksheets/sheet2.xml");
    let first = "<c r=\"A2\" s=\"4\"><v>-12345678901.1250</v></c><c r=\"B2\" s=\"3\"><v>0.50</v></c>\
                 <c r=\"C2\" s=\"2\"><v>7</v></c><c r=\"D2\" s=\"3\"><v>1.25</v></c>";
    assert!(sheet.contains(first), "{sheet}");
    assert!(
        sheet.contains("<col min=\"1\" max=\"1\" width=\"20\" customWidth=\"1\"/><col min=\"2\" max=\"2\" width=\"7\"")
    );
}

#[test]
fn texts_come_back_as_they_were() {
    for (text, xml) in [
        ("a < b & \"c\" > d", "a &lt; b &amp; \"c\" &gt; d"),
        (" two\nlines\t", " two\nlines\t"),
        ("cr\r\n", "cr_x000D_\n"),
        ("\u{1}\u{ffff}", "_x0001__xFFFF_"),
        ("\0\u{8}\u{b}\u{1f}\u{fffe}\u{7f}", "_x0000__x0008__x000B__x001F__xFFFE_\u{7f}"),
        // The `_` of the next character's escape must not end one that the text has begun.
        ("_x000D\u{1}", "_x005F_x000D_x0001_"),
        ("_x003D\r_x003D", "_x005F_x003D_x000D__x003D"),
        ("_x003Dé _x003D\n", "_x003Dé _x003D\n"),
        ("_x000D_ _x00e4_", "_x005F_x000D_ _x005F_x00e4_"),
        ("_x_ _x12345_ _x00G0_ _x0", "_x_ _x12345_ _x00G0_ _x0"),
        ("_x00µ_", "_x00µ_"),
    ] {
        let row = rows(&table(1, vec![vec![Cell::Text(SafeText::new(text))]])).swap_remove(1);
        assert!(row.contains(&format!("<t xml:space=\"preserve\">{xml}</t>")), "{text:?}: {row}");
    }
}

/// Every text of five of these pieces is read as it was written. The reader turns each `_x000D_` into its
/// character, from left to right.
#[test]
fn no_text_reads_as_another_one() {
    let pieces = ["_", "x", "_x", "003D", "_x003D", "\u{1}", "\r", "é"];
    let mut cells = Vec::new();
    for mut n in 0..8_usize.pow(5) {
        let mut text = String::from("a");
        for _ in 0..5 {
            text += pieces[n % 8];
            n /= 8;
        }
        cells.push(vec![Cell::Text(SafeText::new(&text))]);
    }
    let table = table(1, cells);
    for (row, cells) in rows(&table)[1..].iter().zip(&table.rows) {
        let mut rest = row.split_once("\"preserve\">").unwrap().1.split_once("</t>").unwrap().0;
        let mut read = String::new();
        while let Some(c) = rest.chars().next() {
            let code = rest.strip_prefix("_x").and_then(|r| r.split_at_checked(4)).filter(|(_, r)| r.starts_with('_'));
            let code = code.and_then(|(hex, _)| u32::from_str_radix(hex, 16).ok()).and_then(char::from_u32);
            read.push(code.unwrap_or(c));
            rest = &rest[if code.is_some() { 7 } else { c.len_utf8() }..];
        }
        let Cell::Text(text) = &cells[0] else { panic!() };
        assert_eq!(read, text.safe(), "{row}");
    }
}

/// AC-4, REQ-005, and the other limits of the format.
#[test]
fn ac4_a_table_over_a_limit_is_refused() {
    let refused = |t: SheetTable| render(&[t], "{}").unwrap_err().to_string();
    let empty = |n: usize| vec![vec![Cell::Empty]; n];
    assert_eq!(refused(table(1, empty(MAX_ROWS))), "report.unsupported_block{block-7: too many rows}");
    assert!(rows(&table(1, empty(MAX_ROWS - 1))).last().unwrap().starts_with("<row r=\"1048576\">"));
    assert_eq!(refused(table(MAX_COLUMNS + 1, Vec::new())), "report.unsupported_block{block-7: too many columns}");
    let header = rows(&table(MAX_COLUMNS, Vec::new())).swap_remove(0);
    for name in ["A1", "Z1", "AA1", "AZ1", "BA1", "ZZ1", "AAA1", "XFD1"] {
        assert_eq!(header.matches(&format!("<c r=\"{name}\" ")).count(), 1, "{name}");
    }
    assert_eq!(refused(table(0, Vec::new())), "report.unsupported_block{block-7: no columns}");
    // Each of these counts as two.
    let text = |n: usize| vec![vec![Cell::Text(SafeText::new(&"\u{1f527}".repeat(n)))]];
    assert_eq!(rows(&table(1, text(MAX_TEXT / 2))).len(), 2);
    let long = "report.unsupported_block{block-7: a text that is too long}";
    assert_eq!(refused(table(1, text(MAX_TEXT / 2 + 1))), long);
    let record = render(&[table(1, Vec::new())], &"x".repeat(MAX_TEXT + 1)).unwrap_err().to_string();
    assert_eq!(record, "report.unsupported_block{a metadata record that is too long}");
    let many = render(&vec![table(1, Vec::new()); MAX_TABLES + 1], "{}").unwrap_err().to_string();
    assert_eq!(many, "report.unsupported_block{too many tables}");
}

#[test]
fn refusals_have_the_code_of_the_step() {
    let root = Root::new("refused");
    let report = bracket();
    let mut no_table = bracket();
    no_table.pages.clear();
    let ok = request(&report, false);
    for (request, code) in [
        (XlsxRequest { si: true, ..ok }, "report.units_mismatch"),
        (XlsxRequest { report: &no_table, ..ok }, "report.unsupported_block"),
        (XlsxRequest { name: "bracket.csv", ..ok }, "report.export_name_invalid"),
        (XlsxRequest { name: "bracket.xlsx.csv", ..ok }, "report.export_name_invalid"),
        (XlsxRequest { name: "../x.xlsx", ..ok }, "report.export_name_invalid"),
        (XlsxRequest { root: "C:/", ..ok }, "raw_path_forbidden"),
        (XlsxRequest { root: "root://other", ..ok }, "root_not_found"),
    ] {
        assert_eq!(prepare(&request, &root.sink(), Principal::Agent).unwrap_err().code(), code);
        assert_eq!(check(&request, &root.sink(), Principal::Agent).unwrap_err().code(), code);
    }
    assert!(root.files().is_empty());
    fs::write(root.dir.join("bracket.xlsx"), b"mine").unwrap();
    for result in [
        prepare(&ok, &root.sink(), Principal::Agent).map(|_| ()),
        check(&ok, &root.sink(), Principal::Agent).map(|_| ()),
    ] {
        assert_eq!(result.unwrap_err().to_string(), "report.export_exists{bracket.xlsx}");
    }
    assert_eq!(root.files(), [("bracket.xlsx".to_owned(), b"mine".to_vec())]);
}

/// The metadata record is the last sheet, and names this renderer.
#[test]
fn the_last_sheet_is_the_metadata_record() {
    let book = workbook(&bracket(), false, &NO_PICTURES).unwrap();
    let names = part(&book, "xl/workbook.xml");
    let sheets: Vec<&str> = names.split("<sheet name=\"").skip(1).map(|s| s.split_once('"').unwrap().0).collect();
    assert_eq!(sheets, ["T01", "T02", "meta"]);
    let meta = part(&book, "xl/worksheets/sheet3.xml");
    let json = meta.split_once("\"preserve\">").unwrap().1.split_once("</t>").unwrap().0;
    let record = parse(json.as_bytes()).unwrap();
    assert_eq!(to_canonical_bytes(&record).unwrap(), json.as_bytes());
    let CValue::Obj(record) = record else { panic!() };
    assert_eq!(to_canonical_bytes(&record["renderer"]).unwrap(), br#"{"id":"xlsx","version":"1.3.0"}"#);
}

/// The notes that a table can have for each row change nothing for a table that has none. The digest was that
/// of the file before there were such notes. Since then only the version of the renderer in the sheet of the metadata
/// has changed, to 1.3.0.
#[test]
fn a_table_without_notes_of_its_rows_stays_as_it_was() {
    let mut report = bracket();
    let block = report.pages.iter_mut().flat_map(|p| &mut p.blocks).find(|b| b.kind.as_str() == "table").unwrap();
    // A value that has labels, one without any and a missing one.
    let plain = r#"{"schema":"resolved_table@1","header":["Name","Measured",""],"rows":[
        [{"kind":"text","text":"Bore"},{"kind":"value","value":{"canonical":"8.031","display":"8.031","formatter":"fmt.length@1","labels":["interpretation: provisional"],"markers":[],"side":"above","unit":"mm"}},{"kind":"missing","text":"not provided"}],
        [{"kind":"text","text":"Depth"},{"kind":"value","value":{"canonical":"12.5","display":"12.5","formatter":"fmt.length@1","labels":[],"markers":[],"side":"not_applicable","unit":"mm"}},{"kind":"text","text":""}]]}"#;
    block.payload = parse(plain.as_bytes()).unwrap();
    let digest =
        fid_types::Digest::from_bytes(fid_canon::digest_bytes(&workbook(&report, false, &NO_PICTURES).unwrap()).0);
    assert_eq!(digest.as_str(), "sha256:ca158b24106a2e305ba6e112d032848f06285189049d57b2f725fc05a14f06ac");
}

/// What the report does not show is on a sheet with that name, not on one more numbered sheet.
#[test]
fn what_is_missing_is_on_a_sheet_that_says_so() {
    let mut report = bracket();
    let mut block = report.pages[0].blocks[0].clone();
    block.kind = fid_report::doc::BlockKindId::new("text").unwrap();
    let text = |t: &str| CValue::Str(t.to_owned());
    let payload = [
        ("schema", text("resolved_text@1")),
        ("key", text(ResolvedReport::LEFT_OUT_KEY)),
        ("text", text("1 mesh is not in this report: Scan.")),
    ];
    block.payload = CValue::Obj(payload.map(|(k, v)| (k.to_owned(), v)).into());
    report.pages[0].blocks.push(block);
    let book = workbook(&report, false, &NO_PICTURES).unwrap();
    let names = part(&book, "xl/workbook.xml");
    let sheets: Vec<&str> = names.split("<sheet name=\"").skip(1).map(|s| s.split_once('"').unwrap().0).collect();
    assert_eq!(sheets, ["T01", "T02", "Not in this report", "meta"]);
    assert!(part(&book, "xl/worksheets/sheet3.xml").contains("1 mesh is not in this report: Scan."));
}

/// A PNG in RGB of 2 by 1, without its pixels: an export does not look at them.
fn small_png() -> Vec<u8> {
    let chunk = |kind: &[u8], data: &[u8]| [&(data.len() as u32).to_be_bytes()[..], kind, data, &[0; 4]].concat();
    let header = [0, 0, 0, 2, 0, 0, 0, 1, 8, 2, 0, 0, 0];
    [b"\x89PNG\r\n\x1a\n".to_vec(), chunk(b"IHDR", &header), chunk(b"IDAT", b"pixels"), chunk(b"IEND", b"")].concat()
}

/// The report with a picture before its first table, and the file of it.
fn with_picture() -> (ResolvedReport, Pictures) {
    let file = small_png();
    let digest = Digest::from_bytes(fid_canon::digest_bytes(&file).0);
    let ResolvedReport { provenance, mut pages, warnings, .. } = bracket();
    let blocks = &mut pages[0].blocks;
    let at = blocks.iter().position(|b| b.kind.as_str() == "table").unwrap();
    let mut picture = blocks[at].clone();
    picture.id = uuid_v5(&picture.id, b"picture");
    picture.kind = BlockKindId::new("picture").unwrap();
    let payload = format!(
        r#"{{"alt":"The scan \"a<b\"","digest":"{}","height":"1","key":"k","lines":["Seen from +x & +y."],"schema":"resolved_picture@1","width":"2"}}"#,
        digest.as_str()
    );
    picture.payload = fid_canon::parse(payload.as_bytes()).unwrap();
    blocks.insert(at, picture);
    (ResolvedReport::finalize(provenance, pages, warnings).unwrap(), Pictures::from([(digest, file.into())]))
}

/// `RPT.MODEL.BLOCKS.CMPVIEW`: a picture is on the sheet of the table that follows it, below the rows.
#[test]
fn a_picture_is_below_its_table() {
    let (report, files) = with_picture();
    let book = workbook(&report, false, &files).unwrap();
    let file = small_png();
    assert!(book.windows(file.len()).any(|w| w == file));
    let sheet = part(&book, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("Seen from +x &amp; +y.") && sheet.contains("<drawing r:id=\"rId1\"/>"), "{sheet}");
    let rows = |sheet: &str| sheet.matches("<row ").count();
    let before = rows(&part(&workbook(&bracket(), false, &files).unwrap(), "xl/worksheets/sheet1.xml"));
    // An empty row, the line, and the picture below it. Rows are counted from 0 there.
    assert!(sheet.contains(&format!("<row r=\"{}\"", before + 2)), "{sheet}");
    let drawing = part(&book, "xl/drawings/drawing1.xml");
    assert!(drawing.contains(&format!("<xdr:row>{}</xdr:row>", before + 2)), "{drawing}");
    assert!(drawing.contains("descr=\"The scan &quot;a&lt;b&quot;\""), "{drawing}");
    assert!(part(&book, "xl/drawings/_rels/drawing1.xml.rels").contains("../media/image1.png"));
    assert!(part(&book, "[Content_Types].xml").contains("Extension=\"png\""));
    let lost = workbook(&report, false, &NO_PICTURES).unwrap();
    assert!(part(&lost, "xl/worksheets/sheet1.xml").contains("The picture is missing here"));
    assert!(!part(&lost, "[Content_Types].xml").contains("png"));
}
