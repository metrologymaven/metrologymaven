//! The HTML export of D-102.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_canon::CValue;
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_project::uuid_v5;
use fid_report::bind::ResolvedReport;
use fid_report::doc::BlockKindId;
use fid_report_out::html::{check, html, prepare, HtmlRequest};
use fid_report_out::ExportSink;
use fid_report_pdf::layout::{lay_out, Item, Setup};
use fid_report_pdf::picture::{Pictures, NO_PICTURES};
use fid_report_pdf::text::FontSet;
use fid_types::Digest;
use std::collections::BTreeSet;

const BRACKET: &[u8] = include_bytes!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");

fn bracket() -> ResolvedReport {
    ResolvedReport::from_canonical_bytes(BRACKET).unwrap()
}

fn text(report: &ResolvedReport) -> String {
    String::from_utf8(html(report, &NO_PICTURES).unwrap().0).unwrap()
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
    // Without the marks that keep a number and its unit on one line.
    let plain = page.replace("<span class=\"w\">", "").replace("</span>", "");
    let layout = lay_out(&report.to_value(), &Setup::default(), &FontSet::bundled().unwrap(), &NO_PICTURES).unwrap();
    let mut lines = 0;
    for block in layout.pages.iter().flat_map(|p| &p.boxes) {
        for item in &block.items {
            let Item::Line { runs, .. } = item else { continue };
            let line: String = runs.iter().map(|r| r.text.as_str()).collect();
            if line.contains(" mm") {
                lines += 1;
                assert!(plain.contains(&format!(">{line}</td>")), "{line}");
                assert!(!page.contains(&format!(">{line}</td>")), "{line} can be broken");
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
    let request = HtmlRequest {
        report: &report,
        pictures: &NO_PICTURES,
        root: "root://exports",
        name: "bracket.html",
        overwrite: false,
    };

    let (dry, warnings) = check(&request, &sink, Principal::Agent).unwrap();
    assert!(warnings.is_empty() && std::fs::read_dir(&dir).unwrap().next().is_none());
    let prepared = prepare(&request, &sink, Principal::Agent).unwrap();
    let CValue::Obj(event) = prepared.event() else { panic!() };
    assert_eq!(event["type"], CValue::Str("report.export_html@1".into()));
    assert_eq!(event["files"], CValue::Arr(vec![dry.to_value()]));
    assert_eq!(prepared.place().unwrap(), dry);
    assert_eq!(std::fs::read(dir.join("bracket.html")).unwrap(), html(&report, &NO_PICTURES).unwrap().0);

    // Neither over a file nor under a name with another ending.
    assert!(prepare(&request, &sink, Principal::Agent).is_err());
    let other = HtmlRequest { name: "bracket.txt", ..request };
    let said = "report.export_name_invalid: the name of this file has to end with .html.";
    assert_eq!(check(&other, &sink, Principal::Agent).unwrap_err().to_string(), said);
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
        "<table class=\"f\">\n<caption>Part <span class=\"w\">&lt;1&gt;</span></caption>\n<colgroup><col style=\"width:30%\"><col",
        "<th scope=\"row\" class=\"t l\">Name</th><td class=\"t g\">not given</td>",
        // A row that is copied out of the file keeps what its signs stand for.
        "<td class=\"t s m\"><span class=\"w\">8.031 mm</span></td><td class=\"t n\">[a] a note</td></tr>",
    ] {
        assert!(page.contains(shown), "{shown}");
    }
    assert_eq!(page.matches("[a] a note").count(), 1);
}

/// The looks of forms change nothing for a report without a form. The digests are new since a value outside a form
/// is marked to stay on one line, since no row goes over to the next page on paper, and since the page keeps a pixel
/// beside the tables on paper, with version 1.3.0 of the renderer.
#[test]
fn a_report_without_a_form_stays_as_it_was() {
    let digest = |report: &ResolvedReport| {
        fid_types::Digest::from_bytes(fid_canon::digest_bytes(&html(report, &NO_PICTURES).unwrap().0).0)
            .as_str()
            .to_owned()
    };
    assert_eq!(digest(&bracket()), "sha256:b6feda1de9b45b6689027997908a2bb88d7685e76598b84d019ce044d498eca7");
    let ResolvedReport { provenance, mut pages, warnings, .. } = bracket();
    let block = pages[0].blocks.iter_mut().find(|b| b.kind.as_str() == "table").unwrap();
    let payload = r#"{"schema":"resolved_table@1","header":["Name",""],
        "rows":[[{"kind":"text","text":"Bore"},{"kind":"missing","text":"not provided"}]]}"#;
    block.payload = fid_canon::parse(payload.as_bytes()).unwrap();
    assert_eq!(
        digest(&ResolvedReport::finalize(provenance, pages, warnings).unwrap()),
        "sha256:2867c7074d82aee19c104f7a7a1b9752296655df0c2cec807cec2e05a8a2614d"
    );
}

/// A form as a first article inspection has it, with larger numbers than usual.
fn large_values() -> ResolvedReport {
    let ResolvedReport { provenance, mut pages, warnings, .. } = bracket();
    let long = "Q".repeat(200);
    let form = |header: &str, widths: &str, cells: &[(&str, &str)]| {
        let cells: Vec<_> = cells.iter().map(|(k, t)| format!(r#"{{"kind":"{k}","text":"{t}"}}"#)).collect();
        let payload = format!(
            r#"{{"schema":"resolved_table@1","header":[{header}],"form_look":{{"widths":[{widths}]}},"rows":[[{}]],"row_notes":[["[a] interpretation: provisional"]]}}"#,
            cells.join(",")
        );
        fid_canon::parse(payload.as_bytes()).unwrap()
    };
    let characteristics = form(
        r#""Balloon","Design requirement","Measured result [a]","Conformance decision","Evaluation basis","Inspection equipment""#,
        r#""8","26","18","18","15","15""#,
        &[
            ("source_value", "C1021"),
            ("text", "Diameter: 12500.000000 mm +0.025000 / 0\\nOther limits in the source file: min 12499.950000 mm"),
            ("text", "-12500.012345 mm, below min"),
            ("text", "not decided"),
            ("text", "result of another program"),
            ("text", "transcribed: Shop CMM 4.2"),
        ],
    );
    let part = [("text", "Part identifier"), ("text", &long), ("text", "Serial"), ("source_value", "SN-2026-000123-A")];
    let part = form(r#""","","","""#, r#""24","26","24","26""#, &part);
    let mut tables = pages[0].blocks.iter_mut().filter(|b| b.kind.as_str() == "table");
    tables.next().unwrap().payload = characteristics;
    let mut second = pages[0].blocks.iter().find(|b| b.kind.as_str() == "table").unwrap().clone();
    second.id = fid_project::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0099);
    second.payload = part;
    pages[0].blocks.push(second);
    ResolvedReport::finalize(provenance, pages, warnings).unwrap()
}

/// What must stay on one line, also on paper.
const KEPT: [&str; 7] = [
    "C1021",
    "12500.000000 mm",
    "+0.025000 / 0",
    "12499.950000 mm",
    "-12500.012345 mm",
    "SN-2026-000123-A",
    "Conformance",
];

/// A number stays with its unit, and only a long word can be broken. The first one of `KEPT` has nothing in it at
/// which a browser would break it.
#[test]
fn numbers_are_marked_to_stay_whole() {
    let page = text(&large_values());
    for kept in &KEPT[1..6] {
        assert!(page.contains(&format!("<span class=\"w\">{kept}")), "{kept}: {page}");
    }
    assert!(page.contains(&format!("<span class=\"b\">{}</span>", "Q".repeat(200))));
    // Any other word that can be broken is a long one, and one with digits a very long one.
    let broken = page.split("<span class=\"b\">").skip(1).filter_map(|rest| rest.split('<').next());
    for word in broken {
        let named = word.contains(|c: char| c.is_ascii_digit());
        assert!(word.len() > if named { 24 } else { 6 }, "{word}");
    }
}

/// A browser breaks a word only at certain signs, so a number without them needs no mark. A digest goes on in the next
/// line, because the paper would cut it off.
#[test]
fn a_paragraph_keeps_its_numbers() {
    let ResolvedReport { provenance, mut pages, warnings, .. } = bracket();
    let digest = format!("sha256:{}", "ab".repeat(32));
    let said = format!("Limits 8.000-8.025 mm, value 8.031, file {digest}");
    let payload = format!(r#"{{"schema":"resolved_text@1","runs":[{{"kind":"literal","text":"{said}"}}]}}"#);
    let block = pages[0].blocks.iter_mut().find(|b| b.kind.as_str() == "text").unwrap();
    block.payload = fid_canon::parse(payload.as_bytes()).unwrap();
    let page = text(&ResolvedReport::finalize(provenance, pages, warnings).unwrap());
    let shown =
        format!("Limits <span class=\"w\">8.000-8.025 mm,</span> value <span class=\"w\">8.031,</span> file {digest}");
    assert!(page.contains(&shown) && page.contains(",p,h1,caption{overflow-wrap:anywhere}"), "{page}");
}

/// The lines of the file as Chromium prints it on A4, in the order of the cells. What is cut off at the edge of the
/// paper is not among them.
fn printed(html: &str) -> Vec<String> {
    use std::process::Command;
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fid-html-print-{}-{next}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (page, paper) = (dir.join("page.html"), dir.join("page.pdf"));
    // A4, as in most of the world; the browser of the test would take Letter. The font is a wide one, where there is
    // one: each computer has its own.
    std::fs::write(&page, html.replace("@page{", "@page{size:A4;").replace("sans-serif", "'DejaVu Sans'")).unwrap();
    let print = |browser: &str| {
        Command::new(browser)
            .args(["--headless", "--no-sandbox", "--disable-gpu", "--no-pdf-header-footer"])
            .arg(format!("--user-data-dir={}", dir.join("profile").display()))
            .arg(format!("--print-to-pdf={}", paper.display()))
            .arg(format!("file://{}", page.display()))
            .stdin(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    assert!(["google-chrome", "chromium", "chromium-browser"].into_iter().any(print), "no browser");
    let read = Command::new("pdftotext").arg("-raw").arg(&paper).arg("-").output().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    String::from_utf8(read.stdout).unwrap().lines().map(str::to_owned).collect()
}

fn without_blanks(text: &str) -> String {
    text.split_whitespace().collect()
}

/// `large_values` on paper: Chromium prints the file, and `pdftotext` reads the lines back. Run it with
/// `--ignored` where both programs are.
#[test]
#[ignore = "needs google-chrome or chromium, and pdftotext"]
fn no_number_is_broken_on_paper() {
    let shown = printed(&text(&large_values()));
    for kept in KEPT {
        assert!(shown.iter().any(|line| line.contains(kept)), "{kept}: {shown:?}");
    }
    assert_eq!(shown.concat().matches('Q').count(), 200, "nothing is cut off at the edge: {shown:?}");
}

/// `bracket` with one table: its titles and its rows, each cell with its kind.
fn with_table(titles: &[&str], rows: &[Vec<(&str, String)>]) -> ResolvedReport {
    let ResolvedReport { provenance, mut pages, warnings, .. } = bracket();
    let cell = |(kind, text): &(&str, String)| {
        fid_canon::CValue::Obj(
            [("kind", (*kind).to_owned()), ("text", text.clone())]
                .map(|(key, text)| (key.to_owned(), fid_canon::CValue::Str(text)))
                .into(),
        )
    };
    let list = fid_canon::CValue::Arr;
    let payload = [
        ("schema", fid_canon::CValue::Str("resolved_table@1".to_owned())),
        ("header", list(titles.iter().map(|t| fid_canon::CValue::Str((*t).to_owned())).collect())),
        ("rows", list(rows.iter().map(|row| list(row.iter().map(cell).collect())).collect())),
    ];
    let mut block = pages[0].blocks.iter().find(|b| b.kind.as_str() == "table").unwrap().clone();
    block.payload = fid_canon::CValue::Obj(payload.map(|(key, v)| (key.to_owned(), v)).into());
    pages.truncate(1);
    pages[0].blocks = vec![block];
    ResolvedReport::finalize(provenance, pages, warnings).unwrap()
}

/// Every cell of a table is on the paper, whatever the names are, with every value on one line. Where that cannot be,
/// the export says so.
#[test]
#[ignore = "needs google-chrome or chromium, and pdftotext"]
fn every_cell_is_on_the_paper() {
    let titles = [
        "Characteristic",
        "Value",
        "Nominal",
        "Deviation",
        "Limits",
        "Compared with the limits",
        "Status in the file",
        "Uncertainty in the file",
        "Measured",
        "Source",
    ];
    let long = "GEHAEUSE_LAGERSITZ_LINKS_VORDERSEITE_BOHRUNG_";
    let names = ["C1".to_owned(), long.repeat(2)[..66].to_owned(), long.repeat(3)[..130].to_owned()];
    for columns in [7, 8, 10] {
        let row = |name: &String| {
            let texts = [
                ("text", name.as_str()),
                ("source_value", "25.031 mm"),
                ("source_value", "25.000 mm"),
                ("source_value", "0.031 mm"),
                ("text", "min 24.980 mm, max 25.020 mm"),
                ("text", "above the upper limit"),
                ("text", "NOK"),
                ("source_value", "2.5E-05 / mm"),
                ("text", "2026-12-22T08:14:05Z"),
                ("text", "file 1 (Shop CMM 4.2), SN-HOUSING-2026-0001 / 23"),
            ];
            texts[..columns].iter().map(|(kind, text)| (*kind, (*text).to_owned())).collect::<Vec<_>>()
        };
        let rows: Vec<_> = names.iter().map(row).collect();
        let report = with_table(&titles[..columns], &rows);
        let (bytes, warnings) = html(&report, &NO_PICTURES).unwrap();
        assert!(warnings.is_empty(), "{columns}: {warnings:?}");
        let shown = printed(&String::from_utf8(bytes).unwrap());
        let all = without_blanks(&shown.concat());
        let of_titles = titles[..columns].iter().copied();
        for text in rows.iter().flatten().map(|(_, text)| text.as_str()).chain(of_titles) {
            assert!(all.contains(&without_blanks(text)), "{columns}: {text}: {shown:?}");
        }
        for value in ["25.031 mm", "25.000 mm", "0.031 mm", "24.980 mm", "25.020 mm"] {
            let lines = shown.iter().filter(|line| line.contains(value)).count();
            assert!(lines >= names.len(), "{columns}: {value}: {shown:?}");
        }
    }

    let twelve = (0..12).map(|n| ("source_value", format!("{n}2.500 mm"))).collect::<Vec<_>>();
    let shown = printed(&text(&with_table(&["T"; 12], std::slice::from_ref(&twelve))));
    assert!(twelve.iter().all(|(_, value)| shown.iter().any(|line| line.contains(value.as_str()))), "{shown:?}");
}

/// What has no room on the paper is said: a form is refused as in the PDF, and another table has a warning.
#[test]
fn a_table_that_is_too_wide_is_not_silent() {
    let titles: Vec<String> = (1..=12).map(|n| format!("T{n}")).collect();
    let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
    let row = vec![("source_value", "123456789012.12345678 mm".to_owned()); 12];
    let mut report = with_table(&titles, &[row]);
    let warnings = html(&report, &NO_PICTURES).unwrap().1;
    assert_eq!(warnings.iter().map(|w| w.code()).collect::<Vec<_>>(), ["report.table_wide"]);
    let fid_canon::CValue::Obj(payload) = &mut report.pages[0].blocks[0].payload else { panic!() };
    payload.insert("form_look".to_owned(), fid_canon::CValue::Obj(Default::default()));
    let ResolvedReport { provenance, pages, warnings, .. } = report;
    let report = ResolvedReport::finalize(provenance, pages, warnings).unwrap();
    let refused = html(&report, &NO_PICTURES).unwrap_err().to_string();
    assert_eq!(refused, fid_report_out::pdf::pdf(&report, &Default::default(), &NO_PICTURES).unwrap_err().to_string());
    assert!(refused.contains("a form with values too wide for the page"), "{refused}");
}

/// A table that is too wide loses no word of an outcome to it, and the warning says what a browser does.
#[test]
fn a_short_word_stays_whole_in_a_wide_table() {
    let titles: Vec<String> = (1..=12).map(|n| format!("T{n}")).collect();
    let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
    let mut row = vec![("source_value", "123456789012.12345678 mm".to_owned()); 10];
    row.push(("text", "NOK".to_owned()));
    row.push(("source_value", "below the lower limit".to_owned()));
    let (bytes, warnings) = html(&with_table(&titles, &[row]), &NO_PICTURES).unwrap();
    assert_eq!(warnings.len(), 1);
    let file = String::from_utf8(bytes).unwrap();
    // Only a word in a span of the class `b` can be broken.
    assert!(!file.contains("<span class=\"b\">"), "{file}");
    let said = fid_canon::to_canonical_bytes(&fid_report_out::commands::warning_value(&warnings[0])).unwrap();
    let said = String::from_utf8(said).unwrap();
    assert!(said.contains("prints the page smaller or without the last columns"), "{said}");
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

/// `RPT.MODEL.BLOCKS.CMPVIEW`: the picture is within the file, which still loads nothing from elsewhere.
#[test]
fn a_picture_is_in_the_file_itself() {
    let (report, files) = with_picture();
    let page = String::from_utf8(html(&report, &files).unwrap().0).unwrap();
    let src = page.split_once("src=\"data:image/png;base64,").unwrap().1.split_once('"').unwrap().0;
    // `\x89PNG`, as every such file starts, and the length that three bytes in four letters give.
    assert!(src.starts_with("iVBORw0KGgo"));
    assert_eq!(src.len(), small_png().len().div_ceil(3) * 4);
    assert!(page.contains(r#"alt="The scan &quot;a&lt;b&quot;""#));
    assert!(page.contains("Seen from +x &amp; +y."));
    assert!(page.contains("default-src 'none'; img-src data:; style-src 'unsafe-inline'"));
    let lost = String::from_utf8(html(&report, &NO_PICTURES).unwrap().0).unwrap();
    assert!(lost.contains("The picture is missing here") && !lost.contains("<img") && !lost.contains("img-src"));
}
