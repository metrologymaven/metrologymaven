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

/// A form shows the same looks as in the PDF, and none of them is only a colour.
#[test]
fn a_form_has_its_looks() {
    let ResolvedReport { provenance, mut pages, warnings, .. } = bracket();
    let block = pages[0].blocks.iter_mut().find(|b| b.kind.as_str() == "table").unwrap();
    let payload = r#"{"schema":"resolved_table@1","header":["",""],"row_notes":[[],["[a] a note"]],
        "form_look":{"band":"Part <1>","widths":["40","60"]},"rows":[
        [{"kind":"text","text":"Name","look":"label"},{"kind":"text","text":"not given","look":"faint"}],
        [{"kind":"text","text":"Size","look":"label"},{"kind":"text","text":"8.031 mm","look":"marked"}]]}"#;
    block.payload = fid_canon::parse(payload.as_bytes()).unwrap();
    let page = text(&ResolvedReport::finalize(provenance, pages, warnings).unwrap());
    for shown in [
        "<table class=\"f\">\n<caption>Part &lt;1&gt;</caption>\n<colgroup><col style=\"width:30%\"><col",
        "<th scope=\"row\" class=\"t l\">Name</th><td class=\"t g\">not given</td>",
        // A row that is copied out of the file keeps what its signs stand for.
        "<td class=\"t s m\">8.031 mm</td><td class=\"t n\">[a] a note</td></tr>",
        // A part number without a break widens neither the table nor the paper.
        "overflow-wrap:anywhere",
    ] {
        assert!(page.contains(shown), "{shown}");
    }
    assert_eq!(page.matches("[a] a note").count(), 1);
}

/// The looks of forms change nothing for a report without a form. The digests are the ones of the files before
/// there were forms.
#[test]
fn a_report_without_a_form_stays_as_it_was() {
    let digest = |report: &ResolvedReport| {
        fid_types::Digest::from_bytes(fid_canon::digest_bytes(&html(report).unwrap().0).0).as_str().to_owned()
    };
    assert_eq!(digest(&bracket()), "sha256:f332e57eb44baa0ea83ba87489ab0c4045981bdc95b2d305ae23b42373e4da19");
    let ResolvedReport { provenance, mut pages, warnings, .. } = bracket();
    let block = pages[0].blocks.iter_mut().find(|b| b.kind.as_str() == "table").unwrap();
    let payload = r#"{"schema":"resolved_table@1","header":["Name",""],
        "rows":[[{"kind":"text","text":"Bore"},{"kind":"missing","text":"not provided"}]]}"#;
    block.payload = fid_canon::parse(payload.as_bytes()).unwrap();
    assert_eq!(
        digest(&ResolvedReport::finalize(provenance, pages, warnings).unwrap()),
        "sha256:e767646f0f4cb7d79e195e4fb5f9ec5f08cd1164e14ad73dc8ebb4cda920e929"
    );
}
