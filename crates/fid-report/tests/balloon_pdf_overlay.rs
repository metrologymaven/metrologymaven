//! Drawing over the pages of a PDF (`fid_report::balloon::auto_text::overlay_pages`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_project::Uuid;
use fid_report::balloon::auto_text::{
    extract_pdf_page, overlay_pages, AutoTextError, ExtractedPage, PageDrawing, SharedObjects, SheetRect,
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
    PageDrawing { page, size: (0, 0), content: content.into_bytes() }
}

/// Draws on sheets that are as large as the pages.
fn draw(pdf: &[u8], drawings: &[PageDrawing]) -> Result<Vec<u8>, AutoTextError> {
    let id = SheetId::parse("01900000-0009-7000-8000-000000000001").unwrap();
    let size = |page| extract_pdf_page(id, pdf, page, true).map_or((0, 0), |p| p.sheet_bounds_cmm);
    let sized = drawings.iter().map(|d| PageDrawing { page: d.page, size: size(d.page), content: d.content.clone() });
    overlay_pages(pdf, &sized.collect::<Vec<_>>(), shared)
}

fn over(pdf: &[u8], drawings: &[PageDrawing]) -> Vec<u8> {
    let out = draw(pdf, drawings).unwrap();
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
        "q 2 0 0 2 5 5 cm Q Q q 0 0 9 9 re f Q",
        "BT /N 12 Tf 30 60 Td (LOW) Tj",
        "/OC /MC0 BDC /P << /MCID 1 >> BDC",
        "0 0 m 400 300 l",
        "q BI /W 5 /H 1 /BPC 8 /CS /G ID Q Q q EI 2 0 0 2 5 5 cm",
        "",
    ] {
        check(&page_file(&format!("{own} /Contents 4 0 R"), "", content), 0, 700, 1500, content);
        check(&page_file(&format!("{own} /Contents [4 0 R 4 0 R]"), "", content), 0, 700, 1500, content);
    }
    // A state that is restored once too often, where that changes nothing that is seen. Twice it would.
    for content in ["Q BT /N 12 Tf 30 60 Td (LOW) Tj ET", "0 0 9 9 re f .5 0 0 .5 9 9 cm Q"] {
        let twice = page_file(&format!("{own} /Contents [4 0 R 4 0 R]"), "", content);
        assert_eq!(draw(&twice, &[mark(0, 700, 1500, "1")]).unwrap_err().code(), "report.pdf_malformed", "{content}");
        check(&page_file(&format!("{own} /Contents 4 0 R"), "", content), 0, 700, 1500, content);
    }
    check(&page_file(own, "", ""), 0, 700, 1500, "no content");
    check(&page_file("/MediaBox [0 0 400 300]", "", ""), 0, 700, 1500, "no resources");
}

/// Contents after which a mark would not be seen, or on which readers do not agree.
#[test]
fn contents_that_are_refused() {
    let own = "/MediaBox [0 0 400 300] /Contents 4 0 R /Resources 6 0 R";
    for content in [
        "BT (abc",
        "BT (abc) Tj [(a) 5",
        "BT <4142",
        "BI /W 5 /H 1 /BPC 8 /CS /G ID abcde",
        "/Span << /A (x",
        // A reader that takes no notice of the `Q` shows this at half the size.
        ".5 0 0 .5 100 50 cm Q BT /N 12 Tf 30 60 Td (LOW) Tj ET",
        "q Q 0 0 9 9 re W n Q 0 0 99 99 re f",
        // This operator sets the spacing too.
        "BT 9 9 (a b) \" ET Q BT (a b) Tj ET",
        "1 0 0 rg Q 0 0 99 99 re f",
    ] {
        assert!(draw(&page_file(own, "", content), &[mark(0, 700, 1500, "1")]).is_err(), "{content}");
    }
}

/// What is left open is closed before the mark: a text, a layer that may be hidden, and a path.
#[test]
fn what_is_left_open_is_closed() {
    let own = "/MediaBox [0 0 400 300] /Contents 4 0 R /Resources 6 0 R";
    for (content, closed) in [
        ("BT /OC /MC0 BDC q", "\nET\nEMC\nQ\nQ\nq "),
        ("/OC /MC0 BDC /A BMC EMC /B BMC", "\nEMC\nEMC\nQ\nq "),
        ("0 0 m 9 9 l", "\nn\nQ\nq "),
        ("EMC 0 0 m 9 9 l S", "\nQ\nq "),
    ] {
        let out = over(&page_file(own, "", content), &[mark(0, 700, 1500, "1")]);
        let text = String::from_utf8_lossy(&out).into_owned();
        let update = &text[text.find("%%EOF").unwrap()..];
        assert!(update.contains(&format!("stream\n{closed}")), "{content}: {update}");
    }
}

/// A name may have any byte. One that is not UTF-8 stays as it is, or the form with the drawing is lost.
#[test]
fn names_stay_as_they_are_written() {
    let drawing = "BT /N 12 Tf 30 60 Td (LOW) Tj ET";
    let objects = |name: &str| {
        file(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>".into(),
                "<< /Type /Pages /Kids [3 3 R] /Count 1 >>".into(),
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R /Resources 6 0 R >>".into(),
                stream(&format!("/{name} Do")),
                "null".into(),
                format!("<< /Font << /N 7 0 R >> /XObject << /{name} 8 0 R /FidOverlay null >> >>"),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
                format!(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 400 300] /Length {} >>\nstream\n{drawing}\nendstream",
                    drawing.len()
                ),
            ],
            "",
        )
    };
    for name in ["Zeichn#FCng", "a#20b", "a#23b", "Z#C3#BC"] {
        let pdf = objects(name);
        assert_eq!(extract(&pdf, 0).map.runs.len(), 1, "{name}");
        let out = check(&pdf, 0, 700, 1500, name);
        let update = String::from_utf8_lossy(&out[pdf.len()..]).into_owned();
        assert!(update.contains(&format!(" /{name} 8 0 R")), "{update}");
    }
    // The byte itself instead of its number.
    let put = |pdf: Vec<u8>| -> Vec<u8> {
        let mut pdf = pdf;
        while let Some(at) = pdf.windows(3).position(|w| w == b"~~~") {
            pdf.splice(at..at + 3, [b'x', 0xFC, b'y']);
        }
        pdf
    };
    let pdf = put(objects("~~~"));
    let out = check(&pdf, 0, 700, 1500, "the byte FC");
    assert!(out[pdf.len()..].windows(8).any(|w| w == b"/x\xFCy 8 0"));
}

/// The place of a mark is one of the sheet, so the page has to be as large as the sheet.
#[test]
fn a_page_of_another_size_is_refused() {
    let pdf = page_file("/MediaBox [0 0 600 400] /Contents 4 0 R", "", "");
    let at = |size| {
        let drawing = PageDrawing { size, ..mark(0, 700, 1500, "1") };
        overlay_pages(&pdf, &[drawing], shared).is_ok()
    };
    // 600 x 400 points.
    assert_eq!([at((21_167, 14_111)), at((21_166, 14_112))], [true, true]);
    assert_eq!([at((21_165, 14_111)), at((21_167, 14_113)), at((63_500, 42_333))], [false; 3]);
}

/// Many names take little time, and the last one of two that are the same counts.
#[test]
fn a_page_with_many_names() {
    let names: String = (0..60_000).map(|i| format!("/X{i} 9 0 R ")).collect();
    let page = format!("/MediaBox [0 0 400 300] /Contents 4 0 R /Resources << /XObject << /X7 8 0 R {names} >> >>");
    let pdf = page_file(&page, "", "");
    let began = std::time::Instant::now();
    let out = draw(&pdf, &[mark(0, 0, 0, "1")]).unwrap();
    assert!(began.elapsed().as_secs() < 20, "{:?}", began.elapsed());
    let update = String::from_utf8_lossy(&out[pdf.len()..]).into_owned();
    assert!(update.contains("/X7 9 0 R") && !update.contains("/X7 8 0 R") && update.contains("/X59999 9 0 R"));
}

/// `null` is the same as no entry, so the one of the parent counts.
#[test]
fn entries_without_a_value() {
    // So is a reference to an object that is not there.
    for none in ["null", "77 0 R"] {
        let page = format!("/MediaBox [0 0 400 300] /Contents 4 0 R /Resources {none}");
        let pdf = page_file(&page, "/Resources 6 0 R", "");
        let out = over(&pdf, &[mark(0, 700, 1500, "1")]);
        assert!(String::from_utf8_lossy(&out[pdf.len()..]).contains("/Font << /N 7 0 R >>"), "{none}");
        let page = format!("/MediaBox [0 0 400 300] /Contents 4 0 R /Resources << /XObject {none} >>");
        check(&page_file(&page, "", ""), 0, 700, 1500, &page);
    }
}

/// Readers do not take object numbers above 8 388 607, whatever the file says is free.
#[test]
fn a_wrong_number_of_objects() {
    for (size, first) in [("10", 10), ("500", 500), ("10000000", 10), ("4294967290", 10), ("-3", 10)] {
        let pdf = page_file("/MediaBox [0 0 400 300] /Contents 4 0 R", "", "");
        let text = String::from_utf8(pdf).unwrap().replace("/Size 10 ", &format!("/Size {size} "));
        let out = over(text.as_bytes(), &[mark(0, 700, 1500, "1")]);
        let update = String::from_utf8_lossy(&out[text.len()..]).into_owned();
        assert!(update.starts_with(&format!("\n{first} 0 obj")), "{size}: {update}");
    }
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
    let code = |pdf: &[u8], drawings: &[PageDrawing]| draw(pdf, drawings).unwrap_err().code();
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
