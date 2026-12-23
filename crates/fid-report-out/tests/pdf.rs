//! The export of spec node `RPT.OUTPUT.PDF.WRITE`. The bytes of the file have their tests in `fid-report-pdf`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_canon::{to_canonical_bytes, CValue};
use fid_io_reg::{Principal, Replaced, RootAccess, RootId, RootSet};
use fid_report::bind::ResolvedReport;
use fid_report::doc::BlockKindId;
use fid_report_out::pdf::{check, prepare, PdfRequest};
use fid_report_out::{ExportReceipt, ExportSink};
use fid_report_pdf::layout::{PageSetup, Setup};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

const BRACKET: &[u8] = include_bytes!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
/// `fid-report-pdf` gives the same bytes, and `check_pdf.py` reads them.
const GOLDEN: &[u8] = include_bytes!("../../../fixtures/rpt/output/pdf/bracket_3stage.pdf");

/// An export root `exports`.
struct Root {
    dir: PathBuf,
    set: RootSet,
    local: BTreeSet<RootId>,
}

impl Root {
    fn new(test: &str) -> Root {
        let dir = std::env::temp_dir().join(format!("fid-report-pdf-{}-{test}", std::process::id()));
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

fn request<'a>(report: &'a ResolvedReport, setup: &'a Setup) -> PdfRequest<'a> {
    PdfRequest { report, setup, root: "root://exports", name: "bracket.pdf", overwrite: false }
}

/// AC-1, AC-5: each export gives the recorded file and one event, and a dry run gives the same receipt.
#[test]
fn ac1_the_export_writes_the_recorded_file() {
    let root = Root::new("ac1");
    let (report, setup) = (bracket(), Setup::default());
    let (dry, warnings) = check(&request(&report, &setup), &root.sink(), Principal::Agent).unwrap();
    assert!(root.files().is_empty() && warnings.is_empty());
    for overwrite in [false, true] {
        let request = PdfRequest { overwrite, ..request(&report, &setup) };
        let prepared = prepare(&request, &root.sink(), Principal::Agent).unwrap();
        // The second one replaces the first, and says so.
        let replaced = overwrite.then(|| Replaced { sha256: dry.sha256, bytes: dry.bytes });
        let dry = ExportReceipt { replaced, ..dry.clone() };
        assert_eq!((prepared.receipt(), prepared.warnings()), (&dry, &[][..]));
        let CValue::Obj(event) = prepared.event() else { panic!() };
        assert_eq!(event["files"], CValue::Arr(vec![dry.to_record()]));
        assert_eq!(event["report"], CValue::Str(report.digest.as_str().to_owned()));
        assert_eq!(event["type"], CValue::Str("report.export_pdf@1".into()));
        assert_eq!(event["overwrite"], CValue::Bool(overwrite));
        assert_eq!(prepared.place().unwrap(), dry);
    }
    let files = root.files();
    assert_eq!((files.len(), files[0].0.as_str()), (1, "bracket.pdf"));
    assert!(files[0].1 == GOLDEN, "not the recorded bytes");
}

/// REQ-004: two files of one report with different page set-ups have events that say why they differ.
#[test]
fn the_event_has_the_page_set_up() {
    let root = Root::new("setup");
    let report = bracket();
    let id = report.pages[0].id.to_string();
    let mut setup = Setup::default();
    let wide = PageSetup { width: 29_700, height: 21_000, footer: 500, ..PageSetup::default() };
    let export = |setup: &Setup| {
        let prepared = prepare(&request(&report, setup), &root.sink(), Principal::Agent).unwrap();
        let CValue::Obj(event) = prepared.event() else { panic!() };
        let text = |key: &str| String::from_utf8(to_canonical_bytes(&event[key]).unwrap()).unwrap();
        (prepared.receipt().sha256, text("page_setup"), text("renderer"))
    };
    let page = |width, height, footer| {
        format!(
            r#"{{"bottom":"2000","footer":"{footer}","header":"0","height":"{height}","left":"2000","right":"2000","top":"2000","width":"{width}"}}"#
        )
    };
    let (portrait, landscape) = (page(21_000, 29_700, 0), page(29_700, 21_000, 500));
    let first = export(&setup);
    assert_eq!(first.1, format!(r#"{{"default":{portrait},"pages":{{}}}}"#));
    assert_eq!(first.2, r#"{"id":"pdf","version":"1.1.0"}"#);
    setup.pages.insert(id.clone(), wide);
    let second = export(&setup);
    assert_eq!(second.1, format!(r#"{{"default":{portrait},"pages":{{"{id}":{landscape}}}}}"#));
    assert_ne!(first.0, second.0);
    // A page that is not there is a mistake.
    setup.pages.insert("other".into(), wide);
    let e = check(&request(&report, &setup), &root.sink(), Principal::Agent).unwrap_err();
    assert_eq!(e.to_string(), "report.layout_invalid{pages, a set-up of a page that the report does not have}");
}

/// What the pages do not show as it is comes back with the dry run and with the export.
#[test]
fn warnings_reach_the_caller() {
    let root = Root::new("warnings");
    let mut report = bracket();
    let CValue::Obj(heading) = &mut report.pages[0].blocks[0].payload else { panic!() };
    heading.insert("text".into(), CValue::Str("\u{4e2d}\u{6587}".into()));
    let setup = Setup::default();
    let (_, warnings) = check(&request(&report, &setup), &root.sink(), Principal::Agent).unwrap();
    assert_eq!(warnings.iter().map(|w| w.code()).collect::<Vec<_>>(), ["report.glyph_missing"; 2]);
    let prepared = prepare(&request(&report, &setup), &root.sink(), Principal::Agent).unwrap();
    assert_eq!(prepared.warnings(), warnings);
}

/// AC-4: a block that cannot be shown, a bad name and an existing file leave everything as it was.
#[test]
fn ac4_refusals_write_nothing() {
    let root = Root::new("ac4");
    let (report, setup) = (bracket(), Setup::default());
    let mut chart = bracket();
    chart.pages[0].blocks[0].kind = BlockKindId::new("chart").unwrap();
    let mut narrow = Setup::default();
    narrow.default.width = 100;
    let ok = request(&report, &setup);
    for (request, code) in [
        (PdfRequest { report: &chart, ..ok }, "report.unsupported_block"),
        (PdfRequest { setup: &narrow, ..ok }, "report.layout_invalid"),
        (PdfRequest { name: "bracket.xlsx", ..ok }, "report.export_name_invalid"),
        (PdfRequest { name: "bracket.pdf.csv", ..ok }, "report.export_name_invalid"),
        (PdfRequest { name: "../x.pdf", ..ok }, "report.export_name_invalid"),
        (PdfRequest { root: "C:/", ..ok }, "raw_path_forbidden"),
        (PdfRequest { root: "root://other", ..ok }, "root_not_found"),
    ] {
        assert_eq!(prepare(&request, &root.sink(), Principal::Agent).unwrap_err().code(), code);
        assert_eq!(check(&request, &root.sink(), Principal::Agent).unwrap_err().code(), code);
    }
    let of_chart = prepare(&PdfRequest { report: &chart, ..ok }, &root.sink(), Principal::Agent).unwrap_err();
    let id = chart.pages[0].blocks[0].id.to_string();
    assert!(of_chart.to_string().starts_with(&format!("report.unsupported_block{{{id}}}: ")), "{of_chart}");
    assert!(root.files().is_empty());
    fs::write(root.dir.join("bracket.pdf"), b"mine").unwrap();
    let refused = prepare(&ok, &root.sink(), Principal::Agent).unwrap_err().to_string();
    assert_eq!(refused, "report.export_exists{bracket.pdf}");
    assert_eq!(check(&ok, &root.sink(), Principal::Agent).unwrap_err().to_string(), refused);
    assert!(check(&PdfRequest { overwrite: true, ..ok }, &root.sink(), Principal::Agent).is_ok());
    assert_eq!(root.files(), [("bracket.pdf".to_owned(), b"mine".to_vec())]);
}
