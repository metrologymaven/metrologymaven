//! Drawing over the pages of a PDF (`fid_report::balloon::auto_text::overlay_pages`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_project::Uuid;
use fid_report::balloon::auto_text::{
    extract_pdf_page, overlay_pages, ExtractedPage, PageDrawing, SharedObjects, SheetRect,
};
use fid_report::balloon::sheet::SheetId;
use std::path::PathBuf;

fn extract(pdf: &[u8], page: u32) -> ExtractedPage {
    let id = [0x01, 0x90, 0, 0, 0, 0x09, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 1];
    extract_pdf_page(SheetId::new(Uuid::from_bytes(id)).unwrap(), pdf, page, true).unwrap()
}

fn shared(first: u32) -> SharedObjects {
    let font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>";
    SharedObjects { objects: vec![font.to_vec()], resources: format!("<< /Font << /N {first} 0 R >> >>").into_bytes() }
}

/// A box of 10 x 6 mm with its upper left corner at (x, y), and a text in it that begins 1 mm from the
/// left on a line 4 mm down, 3 mm high.
fn mark(page: u32, x: i64, y: i64, text: &str) -> PageDrawing {
    let (tx, ty) = (x + 100, y + 400);
    let content = format!("20 w {x} {y} 1000 600 re S BT /N 300 Tf 1 0 0 -1 {tx} {ty} Tm ({text}) Tj ET");
    PageDrawing { page, content: content.into_bytes() }
}

fn over(pdf: &[u8], drawings: &[PageDrawing]) -> Vec<u8> {
    let out = overlay_pages(pdf, drawings, shared).unwrap();
    assert_eq!(&out[..pdf.len()], pdf, "the drawing's own bytes stay");
    out
}

/// The page has what it had before, and the mark where it was put.
fn check(pdf: &[u8], page: u32, x: i64, y: i64, what: &str) -> Vec<u8> {
    // A text of three characters that is not on the page yet.
    let text = format!("<{}>", extract(pdf, page).map.runs.len() % 10);
    let out = over(pdf, &[mark(page, x, y, &text)]);
    let (old, new) = (extract(pdf, page), extract(&out, page));
    assert_eq!(old.sheet_bounds_cmm, new.sheet_bounds_cmm, "{what}");
    let (marks, rest): (Vec<_>, Vec<_>) = new.map.runs.iter().partition(|r| r.text.untrusted_value().as_str() == text);
    assert_eq!(marks.len(), 1, "{what}: {text}");
    let want = SheetRect::new(x + 100, y + 160, x + 640, y + 460);
    let got = marks[0].bbox;
    let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
    assert!(off.iter().all(|d| d.abs() <= 1), "{what}: {got:?} for {want:?}");
    assert_eq!((marks[0].angle_mdeg, marks[0].font_h_cmm), (0, 300), "{what}: upright as seen");
    let same = |r: &fid_report::balloon::auto_text::TextRun| (r.text.clone(), r.bbox, r.angle_mdeg);
    let old: Vec<_> = old.map.runs.iter().map(same).collect();
    assert_eq!(rest.into_iter().map(same).collect::<Vec<_>>(), old, "{what}");
    assert!(new.map.frame_boxes.iter().any(|b| (b.x0 - x).abs() <= 1 && (b.y1 - y - 600).abs() <= 1), "{what}");
    out
}

#[test]
fn a_mark_is_where_it_was_put_on_files_of_other_programs() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon/auto");
    let names = [
        "chromium",
        "matplotlib_type3",
        "matplotlib_type42",
        "mupdf",
        "pdftex",
        "reportlab_helvetica",
        "reportlab_truetype",
    ];
    let mut files: Vec<_> = names.iter().map(|n| dir.join(format!("producers/{n}.pdf"))).collect();
    files.extend([dir.join("vector_bracket.pdf"), dir.join("scanned_only.pdf")]);
    for path in files {
        let pdf = std::fs::read(&path).unwrap();
        let what = path.display().to_string();
        let once = check(&pdf, 0, 1234, 2345, &what);
        // A file that was drawn over can be drawn over again.
        let twice = check(&once, 0, 5000, 3000, &what);
        assert_eq!(extract(&twice, 0).map.runs.len(), extract(&pdf, 0).map.runs.len() + 2, "{what}");
        assert_eq!(
            once,
            over(&pdf, &[mark(0, 1234, 2345, &format!("<{}>", extract(&pdf, 0).map.runs.len() % 10))]),
            "{what}: the same bytes again"
        );
    }
}

fn file(objects: &[String], trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (i, body) in objects.iter().enumerate() {
        // The page has a generation other than 0.
        let generation = if i == 2 { 3 } else { 0 };
        table.push_str(&format!("{:010} {generation:05} n \n", out.len()));
        out.extend(format!("{} {generation} obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let at = out.len();
    out.extend(table.as_bytes());
    out.extend(
        format!("trailer\n<< /Size {} /Root 1 0 R {trailer} >>\nstartxref\n{at}\n%%EOF", objects.len() + 1).as_bytes(),
    );
    out
}

fn stream(content: &str) -> String {
    format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len())
}

/// A file whose page has the given entries. Resources, boxes and rotation may come from its parent.
fn page_file(page: &str, parent: &str, content: &str) -> Vec<u8> {
    file(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            format!("<< /Type /Pages /Kids [3 3 R] /Count 1 {parent} >>"),
            format!("<< /Type /Page /Parent 2 0 R {page} >>"),
            stream(content),
            "[4 0 R 4 0 R]".into(),
            "<< /Font << /N 7 0 R >> /XObject 8 0 R >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            "<< /FidOverlay 9 0 R >>".into(),
            "<< /Subtype /Form /Length 0 >>\nstream\n\nendstream".into(),
        ],
        "/Info 7 0 R /ID [<AB28> (second)]",
    )
}

#[test]
fn turned_and_shifted_pages() {
    let content = "BT /N 12 Tf 30 60 Td (LOW) Tj ET";
    for rotate in [0, 90, 180, 270, -90, 360] {
        for (media, crop, unit) in [
            ("[0 0 400 300]", "", ""),
            ("[10 -20 410 280]", "/CropBox [60 10 360 250]", ""),
            ("[400 300 0 0]", "", "/UserUnit 2.5"),
        ] {
            let page = format!("/MediaBox {media} {crop} /Rotate {rotate} {unit} /Contents 4 0 R /Resources 6 0 R");
            check(&page_file(&page, "", content), 0, 700, 1500, &page);
            let page = format!("{unit} /Contents 5 0 R");
            let parent = format!("/MediaBox {media} {crop} /Rotate {rotate} /Resources 6 0 R");
            check(&page_file(&page, &parent, content), 0, 700, 1500, &parent);
        }
    }
}

/// What the page's own content does to the graphics state has no effect on the mark.
#[test]
fn contents_that_do_not_clean_up() {
    let own = "/MediaBox [0 0 400 300] /Resources 6 0 R";
    for content in [
        "2 0 0 2 5 5 cm BT /N 12 Tf 30 60 Td (LOW) Tj ET",
        "q 2 0 0 2 5 5 cm q 3 0 0 3 1 1 cm",
        "Q Q 2 0 0 2 5 5 cm q q Q",
        "q Q Q 2 0 0 2 5 5 cm Q 3 0 0 3 1 1 cm q q q Q",
        "q BI /W 5 /H 1 /BPC 8 /CS /G ID Q Q q EI 2 0 0 2 5 5 cm",
        "",
    ] {
        check(&page_file(&format!("{own} /Contents 4 0 R"), "", content), 0, 700, 1500, content);
        check(&page_file(&format!("{own} /Contents [4 0 R 4 0 R]"), "", content), 0, 700, 1500, content);
    }
    check(&page_file(own, "", ""), 0, 700, 1500, "no content");
    check(&page_file("/MediaBox [0 0 400 300]", "", ""), 0, 700, 1500, "no resources");
}

#[test]
fn the_update_keeps_what_it_does_not_change() {
    let page = "/MediaBox [0 0 400 300] /Contents 4 0 R /Resources 6 0 R /Annots [<< /T (a \\) /Contents >>) >>] \
                /A#20B 1.2345678901 /LastModified <AB>";
    let out = over(&page_file(page, "", "q Q"), &[mark(0, 0, 0, "1")]);
    let text = String::from_utf8_lossy(&out);
    let update = &text[text.find("%%EOF").unwrap()..];
    for kept in
        ["3 3 obj", "/Annots [<< /T (a \\) /Contents >>) >>]", "/A#20B 1.2345678901", "/LastModified <AB>", "/N 7 0 R"]
    {
        assert!(update.contains(kept), "{kept} in {update}");
    }
    assert!(update.contains("/FidOverlay 9 0 R /FidOverlay2 "), "{update}");
    assert!(update.contains("/Size 14 /Prev ") && update.contains("/Root 1 0 R /Info 7 0 R /ID [<AB28> <"), "{update}");
}

#[test]
fn what_cannot_be_drawn_over() {
    let pdf = page_file("/MediaBox [0 0 400 300]", "", "");
    let code = |pdf: &[u8], drawings: &[PageDrawing]| overlay_pages(pdf, drawings, shared).unwrap_err().code();
    assert_eq!(code(&pdf, &[mark(1, 0, 0, "1")]), "report.not_found");
    assert_eq!(code(&pdf, &[mark(0, 0, 0, "1"), mark(0, 0, 0, "2")]), "report.pdf_malformed");
    let locked = file(&["<< /Type /Catalog /Pages 2 0 R >>".into()], "/Encrypt 2 0 R");
    assert_eq!(code(&locked, &[]), "report.pdf_malformed");
    // One page object for two pages.
    let twice = file(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 3 R 3 3 R] /Count 2 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".into(),
        ],
        "",
    );
    assert_eq!(code(&twice, &[mark(0, 0, 0, "1"), mark(1, 0, 0, "2")]), "report.pdf_malformed");
    // Parents in a circle without an end.
    let circle = file(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /Parent 2 0 R >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".into(),
        ],
        "",
    );
    assert_eq!(code(&circle, &[mark(0, 0, 0, "1")]), "report.pdf_malformed");
}
