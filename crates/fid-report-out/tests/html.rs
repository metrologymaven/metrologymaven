//! The HTML export of D-102.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_canon::CValue;
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_report::bind::ResolvedReport;
use fid_report_out::html::{check, html, prepare, HtmlRequest};
use fid_report_out::{ExportError, ExportSink};
use fid_report_pdf::layout::{lay_out, Item, Setup};
use fid_report_pdf::text::FontSet;
use std::collections::BTreeSet;

const BRACKET: &[u8] = include_bytes!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");

fn bracket() -> ResolvedReport {
    ResolvedReport::from_canonical_bytes(BRACKET).unwrap()
}

fn text(report: &ResolvedReport) -> String {
    String::from_utf8(html(report).unwrap().0).unwrap()
}

fn with_first_text(value: &str) -> ResolvedReport {
    let ResolvedReport { provenance, mut pages, warnings, .. } = bracket();
    let block = pages[0].blocks.iter_mut().find(|b| b.kind.as_str() == "text").unwrap();
    let CValue::Obj(payload) = &mut block.payload else { panic!() };
    payload.insert("text".into(), CValue::Str(value.into()));
    ResolvedReport::finalize(provenance, pages, warnings).unwrap()
}

/// The values of the file are the ones of the PDF, in the same number: digits, signs and units.
#[test]
fn every_value_of_the_pdf_is_in_the_html() {
    let report = bracket();
    let page = text(&report);
    let layout = lay_out(&report.to_value(), &Setup::default(), &FontSet::bundled().unwrap()).unwrap();
    let mut lines = 0;
    for block in layout.pages.iter().flat_map(|p| &p.boxes) {
        for item in &block.items {
            let Item::Line { runs, .. } = item else { continue };
            let line: String = runs.iter().map(|r| r.text.as_str()).collect();
            if line.contains(" mm") {
                lines += 1;
                assert!(page.contains(&format!(">{line}</td>")), "{line}");
            }
        }
    }
    assert!(lines >= 500, "{lines}");
    assert_eq!(page, text(&report), "D0");
    assert!(page.contains(report.digest.as_str()));
}

/// A name from a source file cannot become markup, load anything or change the order of what is read.
#[test]
fn text_of_a_project_stays_text() {
    let hostile = "<script src=https://example.invalid/x></script> \"&\" 1.5\u{202e}9.8\u{7}";
    let page = text(&with_first_text(hostile));
    assert!(!page.contains("<script"));
    assert!(page.contains(
        "&lt;script src=https://example.invalid/x&gt;&lt;/script&gt; &quot;&amp;&quot; 1.5\u{fffd}9.8\u{fffd}"
    ));
    for loads in ["http-equiv=\"refresh\"", "<link", "<img", "url(", "@import", "<iframe"] {
        assert!(!page.contains(loads), "{loads}");
    }
    assert!(page.contains("default-src 'none'"));
}

#[test]
fn the_file_and_the_event_have_the_receipt_of_the_dry_run() {
    let dir = std::env::temp_dir().join(format!("fid-report-html-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let id = RootId::new("exports").unwrap();
    let mut set = RootSet::new();
    set.insert(id.clone(), RootAccess::Export, &dir);
    let local: BTreeSet<RootId> = [id].into();
    let sink = ExportSink::new(&set, &local);
    let report = bracket();
    let request = HtmlRequest { report: &report, root: "root://exports", name: "bracket.html", overwrite: false };

    let (dry, warnings) = check(&request, &sink, Principal::Agent).unwrap();
    assert!(warnings.is_empty() && std::fs::read_dir(&dir).unwrap().next().is_none());
    let prepared = prepare(&request, &sink, Principal::Agent).unwrap();
    let CValue::Obj(event) = prepared.event() else { panic!() };
    assert_eq!(event["type"], CValue::Str("report.export_html@1".into()));
    assert_eq!(event["files"], CValue::Arr(vec![dry.to_value()]));
    assert_eq!(prepared.place().unwrap(), dry);
    assert_eq!(std::fs::read(dir.join("bracket.html")).unwrap(), html(&report).unwrap().0);

    // Neither over a file nor under a name with another ending.
    assert!(prepare(&request, &sink, Principal::Agent).is_err());
    let other = HtmlRequest { name: "bracket.txt", ..request };
    assert_eq!(check(&other, &sink, Principal::Agent).unwrap_err().to_string(), ExportError::NameInvalid.to_string());
    std::fs::remove_dir_all(dir).unwrap();
}
