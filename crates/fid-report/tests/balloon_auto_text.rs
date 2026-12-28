//! Acceptance and robustness tests for `RPT.BALLOON.AUTO.TEXT` (`fid_report::balloon::auto_text`, AC-1 to AC-5).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{to_canonical_bytes, CValue};
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_project::Uuid;
use fid_report::balloon::auto_text::{
    command_def, execute, extract_drawing_text, extract_pdf_page, render_sheet_tile, AutoTextError,
    ExtractDrawingTextParams, PageKind, SheetRect, EXTRACT_DRAWING_TEXT,
};
use fid_report::balloon::sheet::{
    add_drawing_balloon, AddDrawingParams, DeterministicV7Gen, DrawingStore, ImportEnv, MemoryDrawingBlobs, RevisionId,
    SheetId,
};

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities here")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

fn auto_fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon/auto")
}

fn part_rev_id(seq: u8) -> RevisionId {
    let bytes = [0x01, 0x90, 0x00, 0x00, 0x00, 0x02, 0x70, 0x00, 0x80, 0x00, 0, 0, 0, 0, 0, seq];
    RevisionId::new(Uuid::from_bytes(bytes)).expect("valid uuidv7")
}

fn import_auto_fixture(
    store: &mut DrawingStore,
    blobs: &mut MemoryDrawingBlobs,
    ids: &mut DeterministicV7Gen,
    filename: &str,
    dn: &str,
) -> SheetId {
    let mut roots = RootSet::new();
    roots.insert(RootId::new("auto").expect("root id"), RootAccess::Import, auto_fixtures_dir());
    let mut env = ImportEnv { roots: &roots, principal: Principal::Agent, blobs, ids };
    let res = add_drawing_balloon(
        store,
        &mut env,
        &AddDrawingParams {
            part_rev: part_rev_id(1),
            file: format!("root://auto/{filename}"),
            drawing_number: dn.into(),
            revision_label: "A".into(),
            title: None,
            dry_run: false,
        },
    )
    .expect("import auto fixture");
    res.sheets[0].id
}

fn build_pdf(objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = BTreeMap::new();
    for (num, body) in objects {
        offsets.insert(*num, out.len());
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let max_num = offsets.keys().copied().max().unwrap_or(0);
    let xref_pos = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", max_num + 1).as_bytes());
    for i in 1..=max_num {
        if let Some(off) = offsets.get(&i) {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        } else {
            out.extend_from_slice(b"0000000000 65535 f \n");
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n", max_num + 1).as_bytes(),
    );
    out
}

// ------------------------------------------------------------------ AC-1 & AC-4

/// What the importer and the extraction say of the size of a page whose page tree and which itself have these
/// entries, and where its text begins.
fn both_readers(tree: &str, page: &str) -> [Option<(i64, i64, i64)>; 2] {
    let content = "BT /F1 10 Tf 60 10 Td (X) Tj ET";
    let pdf = build_pdf(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, format!("<< /Kids [3 0 R] /Count 1 {tree} >>").into_bytes()),
        (3, format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes()),
        (4, format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()).into_bytes()),
        (5, b"2.5".to_vec()),
    ]);
    let id = SheetId::new(Uuid::from_bytes([1, 0x90, 0, 0, 0, 9, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 1])).unwrap();
    let read = extract_pdf_page(id, &pdf, 0, false).ok();
    let read = read.map(|p| (p.sheet_bounds_cmm.0, p.sheet_bounds_cmm.1, p.map.runs[0].bbox.x0));
    let x = read.map_or(0, |r| r.2);
    let sheet = fid_io_draw::read_drawing_bytes(None, &pdf).ok();
    [sheet.map(|d| (d.pages[0].width_cmm, d.pages[0].height_cmm, x)), read]
}

/// A sheet is as large as its page, whichever of the two readers says how large that is, and a text stays at its
/// distance from the edge that is seen.
#[test]
fn the_page_is_as_large_as_its_sheet() {
    for (tree, page, want) in [
        ("/UserUnit 2 /MediaBox [0 0 200 100]", "", (7056, 3528, 2117)),
        ("/MediaBox [0 0 200 100]", "/UserUnit 2", (14_111, 7056, 4233)),
        ("/MediaBox [0 0 200 100]", "/UserUnit 5 0 R", (17_639, 8819, 5292)),
        ("/MediaBox [0 0 200 100]", "/UserUnit 0", (7056, 3528, 2117)),
        ("/MediaBox [0 0 200 100]", "/CropBox [50 0 250 80]", (5292, 2822, 353)),
        ("/CropBox [-50 -50 250 80]", "/MediaBox [200 100 0 0]", (7056, 2822, 2117)),
        ("", "/CropBox [50 0 200 100]", (5292, 3528, 353)),
        // Turned, with its line on the edge: the box of a text begins a fifth of its height below the line.
        ("/Rotate 90 /MediaBox [0 0 200 100]", "/Rotate null /CropBox [0 10 900 900]", (3175, 7056, -71)),
        ("/MediaBox [0 0 200 100]", "/Rotate 45", (7056, 3528, 2117)),
    ] {
        // A node of the tree need not say that it is one.
        for tree in [format!("/Type /Pages {tree}"), tree.to_string()] {
            assert_eq!(both_readers(&tree, page), [Some(want); 2], "{tree} {page}");
        }
    }
    // Nothing of the page is seen, or it has no size.
    for crop in ["[200 0 300 100]", "[900 900 950 950]", "[0 0 0 0]"] {
        let page = format!("/MediaBox [0 0 200 100] /CropBox {crop}");
        assert_eq!(both_readers("/Type /Pages", &page), [None; 2], "{crop}");
    }
    assert_eq!(both_readers("/Type /Pages", ""), [None; 2]);
}

#[test]
fn ac1_and_ac4_vector_bracket_ground_truth_and_determinism() {
    let mut store = DrawingStore::new();
    let mut blobs = MemoryDrawingBlobs::new();
    let mut ids = DeterministicV7Gen::new(1_760_000_100_000);
    let sheet_id = import_auto_fixture(&mut store, &mut blobs, &mut ids, "vector_bracket.pdf", "BRK-01");

    let map1 =
        extract_drawing_text(&store, &blobs, &ExtractDrawingTextParams { sheet: sheet_id, include_frame_boxes: true })
            .expect("extract vector_bracket.pdf");

    assert_eq!(map1.page_kind, PageKind::Vector);
    assert_eq!(map1.runs.len(), 15, "expected 12 dimensions + 3 GD&T frames");
    assert_eq!(map1.frame_boxes.len(), 3, "expected 3 GD&T callout frame boxes");

    // Load committed ground-truth JSON and assert every callout matches within +-5 units (0.05 mm).
    let truth_raw = std::fs::read(auto_fixtures_dir().join("vector_bracket.truth.json")).expect("read truth");
    let truth_val = fid_canon::parse(&truth_raw).expect("parse truth json");
    let CValue::Obj(tm) = &truth_val else { panic!("truth not object") };
    let CValue::Arr(truth_runs) = tm.get("runs").expect("runs") else { panic!("truth runs") };
    assert_eq!(truth_runs.len(), 15);

    for tr in truth_runs {
        let CValue::Obj(rm) = tr else { panic!("run obj") };
        let CValue::Str(want_text) = rm.get("text").expect("text") else { panic!("text") };
        let CValue::Obj(bm) = rm.get("bbox").expect("bbox") else { panic!("bbox") };
        let get_num = |k: &str| -> i64 {
            match bm.get(k) {
                Some(CValue::Num(f)) => *f as i64,
                _ => panic!("missing {k}"),
            }
        };
        let (wx0, wy0, wx1, wy1) = (get_num("x0"), get_num("y0"), get_num("x1"), get_num("y1"));
        let found = map1
            .runs
            .iter()
            .find(|r| r.text.untrusted_value().as_str() == want_text)
            .unwrap_or_else(|| panic!("callout {want_text:?} not found in {:?}", map1.runs));
        assert!(
            (found.bbox.x0 - wx0).abs() <= 5
                && (found.bbox.y0 - wy0).abs() <= 5
                && (found.bbox.x1 - wx1).abs() <= 5
                && (found.bbox.y1 - wy1).abs() <= 5,
            "callout {want_text:?} bbox {:?} deviates > 5 cmm from ({wx0},{wy0},{wx1},{wy1})",
            found.bbox
        );
        assert!((found.font_h_cmm - 350).abs() <= 5, "font height {} != 350", found.font_h_cmm);
        assert_eq!(found.angle_mdeg, 0);
    }

    // AC-4: Running twice produces byte-identical RFC 8785 canonical JSON and identical SheetRects.
    let map2 =
        extract_drawing_text(&store, &blobs, &ExtractDrawingTextParams { sheet: sheet_id, include_frame_boxes: true })
            .expect("second extract");
    assert_eq!(map1, map2);
    let bytes1 = to_canonical_bytes(&map1.to_value()).expect("canonical 1");
    let bytes2 = to_canonical_bytes(&map2.to_value()).expect("canonical 2");
    assert_eq!(bytes1, bytes2);

    // Registry CommandDef schema validation on params and output.
    let def = command_def().expect("command_def valid");
    assert_eq!(def.id.as_str(), "report.extract_drawing_text");
    let p_schema = Compiled::compile(&def.params_schema).expect("compile params");
    let r_schema = Compiled::compile(&def.result_schema).expect("compile result");
    let p_json = format!(r#"{{"sheet":"{sheet_id}","include_frame_boxes":true}}"#);
    let p_val = fid_canon::parse(p_json.as_bytes()).expect("parse params");
    assert!(p_schema.evaluate(&p_val, &NoHooks).is_ok());
    let out_val = execute(EXTRACT_DRAWING_TEXT, &p_val, &store, &blobs).expect("execute ok");
    assert!(r_schema.evaluate(&out_val, &NoHooks).is_ok());

    // REQ-005: Render a bounded RGBA8 cropped snippet around the first GD&T frame at 150 dpi.
    let fb = map1.frame_boxes[0];
    let tile = render_sheet_tile(
        &store,
        &blobs,
        sheet_id,
        SheetRect::new(fb.x0 - 500, fb.y0 - 500, fb.x1 + 500, fb.y1 + 500),
        150,
    )
    .expect("render tile ok");
    assert!(tile.width > 0 && tile.height > 0);
    assert_eq!(tile.rgba.len(), (tile.width as usize) * (tile.height as usize) * 4);
    // Confirm non-white ink pixels were rendered into the snippet.
    assert!(tile.rgba.as_chunks::<4>().0.iter().any(|px| px[0] != 0xFF || px[1] != 0xFF || px[2] != 0xFF));

    // Requesting > 300 dpi fails closed with limit_exceeded.
    let err = render_sheet_tile(&store, &blobs, sheet_id, fb, 600).expect_err("600 dpi must fail");
    assert_eq!(err.code(), "report.limit_exceeded");
}

// ------------------------------------------------------------------ AC-2

#[test]
fn ac2_scanned_only_pdf_classifies_raster_only_with_empty_runs() {
    let mut store = DrawingStore::new();
    let mut blobs = MemoryDrawingBlobs::new();
    let mut ids = DeterministicV7Gen::new(1_760_000_200_000);
    let sheet_id = import_auto_fixture(&mut store, &mut blobs, &mut ids, "scanned_only.pdf", "SCAN-01");

    let map =
        extract_drawing_text(&store, &blobs, &ExtractDrawingTextParams { sheet: sheet_id, include_frame_boxes: true })
            .expect("extract scanned_only.pdf");
    assert_eq!(map.page_kind, PageKind::RasterOnly);
    assert!(map.runs.is_empty());
}

// ------------------------------------------------------------------ AC-3 (hostile run bomb + gstate bomb + IO.CORP)

#[test]
fn ac3_hostile_100k_runs_and_gstate_bomb_fail_closed_no_panic() {
    let fake_sheet =
        SheetId::new(Uuid::from_bytes([0x01, 0x90, 0x00, 0x00, 0x00, 0x09, 0x70, 0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 1]))
            .expect("uuidv7");

    // 1. 60,000 synthetic text runs (> 50,000 cap) -> limit_exceeded, zero panics.
    let mut stream = String::from("BT /F1 10 Tf 10 10 Td\n");
    for _ in 0..60_000 {
        stream.push_str("(A) Tj\n");
    }
    stream.push_str("ET\n");
    let stream_obj = format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()).into_bytes();
    let pdf_runs = build_pdf(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 400] /Contents 4 0 R >>".to_vec()),
        (4, stream_obj),
    ]);
    let err = extract_pdf_page(fake_sheet, &pdf_runs, 0, true).expect_err("60k runs must fail");
    assert_eq!(err.code(), "report.limit_exceeded");
    match err {
        AutoTextError::LimitExceeded { limit, .. } => assert_eq!(limit, "text_runs"),
        other => panic!("expected LimitExceeded(text_runs), got {other:?}"),
    }

    // 2. Deep graphics state nesting (200 x 'q') -> limit_exceeded, zero panics.
    let q_bomb = "q ".repeat(200);
    let q_obj = format!("<< /Length {} >>\nstream\n{q_bomb}\nendstream", q_bomb.len()).into_bytes();
    let pdf_q = build_pdf(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 400] /Contents 4 0 R >>".to_vec()),
        (4, q_obj),
    ]);
    let err2 = extract_pdf_page(fake_sheet, &pdf_q, 0, true).expect_err("deep q nesting must fail");
    assert_eq!(err2.code(), "report.limit_exceeded");

    // 3. Hostile corpus seeds from IO.CORP never panic.
    let corp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/corp/hostile");
    if let Ok(entries) = std::fs::read_dir(&corp_dir) {
        for e in entries.flatten() {
            if let Ok(raw) = std::fs::read(e.path()) {
                let _ = extract_pdf_page(fake_sheet, &raw, 0, true);
            }
        }
    }
}

// ------------------------------------------------------------------ page rotation

/// `/Rotate` turns the page clockwise. The places are worked out by hand from the page, and two
/// other PDF programs (MuPDF and PDFium) put the text there too. The second page box does not
/// begin at the origin.
#[test]
fn a_turned_page_is_read_as_it_is_seen() {
    let sheet =
        SheetId::new(Uuid::from_bytes([0x01, 0x90, 0x00, 0x00, 0x00, 0x09, 0x70, 0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 3]))
            .expect("uuidv7");
    // Tenths of a point. The text begins at (300, 200) on a page of 4000 x 3000, is 216 wide and goes
    // from 24 below its line to 96 above; the box is 800 x 200 at (1000, 500).
    let seen = [
        (0, (4000, 3000), 0, [300, 2704, 516, 2824], [1000, 2300, 1800, 2500]),
        (90, (3000, 4000), 270_000, [176, 300, 296, 516], [500, 1000, 700, 1800]),
        (180, (4000, 3000), 180_000, [3484, 176, 3700, 296], [2200, 500, 3000, 700]),
        (270, (3000, 4000), 90_000, [2704, 3484, 2824, 3700], [2300, 2200, 2500, 3000]),
    ];
    let cmm = |tenths: i64| (tenths * 2540 + 360) / 720;
    let rect = |[x0, y0, x1, y1]: [i64; 4]| SheetRect::new(cmm(x0), cmm(y0), cmm(x1), cmm(y1));
    for (x, y) in [(0, 0), (10, 5)] {
        for (rotate, (w, h), angle, text, frame) in seen {
            let content =
                format!("BT /F1 12 Tf {} {} Td (LOW) Tj ET\n{} {} 80 20 re S\n", x + 30, y + 20, x + 100, y + 50);
            let page = format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [{x} {y} {} {}] /Rotate {rotate} /Contents 4 0 R \
                 /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Courier >> >> >> >>",
                x + 400,
                y + 300
            );
            let pdf = build_pdf(&[
                (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
                (3, page.into_bytes()),
                (4, format!("<< /Length {} >>\nstream\n{content}endstream", content.len()).into_bytes()),
            ]);
            let got = extract_pdf_page(sheet, &pdf, 0, true).expect("a page");
            assert_eq!(got.sheet_bounds_cmm, (cmm(w), cmm(h)), "{rotate}");
            assert_eq!(got.map.runs.len(), 1);
            assert_eq!(got.map.runs[0].angle_mdeg, angle, "{rotate}");
            assert_eq!(got.map.runs[0].bbox, rect(text), "{rotate}");
            assert_eq!(got.map.frame_boxes, [rect(frame)], "{rotate}");
        }
    }
}

/// A page 400 x 300 points with a text turned by 90 degrees, and with a rectangle of 80 x 20 points
/// turned by 30 degrees, whose lower left corner is at (100, 50).
#[test]
fn rotations_are_read_however_they_are_written() {
    let sheet =
        SheetId::new(Uuid::from_bytes([0x01, 0x90, 0x00, 0x00, 0x00, 0x09, 0x70, 0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 4]))
            .expect("uuidv7");
    let content = "BT /F1 12 Tf 0 1 -1 0 200 100 Tm (UP) Tj ET\n\
                   .8660254 .5 -.5 .8660254 100 50 cm 0 0 80 20 re S\n";
    let read = |page: &str, pages: &str| {
        let pdf = build_pdf(&[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, format!("<< /Type /Pages /Kids [3 0 R] /Count 1 {pages} >>").into_bytes()),
            (3, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R {page} >>").into_bytes()),
            (4, format!("<< /Length {} >>\nstream\n{content}endstream", content.len()).into_bytes()),
            (5, b"90".to_vec()),
            (6, b"2".to_vec()),
        ]);
        let got = extract_pdf_page(sheet, &pdf, 0, true).expect("a page");
        (got.sheet_bounds_cmm, got.map.runs[0].angle_mdeg, got.map.frame_boxes[0])
    };
    let cmm = |tenths: i64| (tenths * 2540 + 360) / 720;
    let (flat, turned) = ((cmm(4000), cmm(3000)), (cmm(3000), cmm(4000)));
    // From x = 100 - 20 sin 30 = 90 to 100 + 80 cos 30 = 169.28 points, and from y = 50 to
    // 50 + 80 sin 30 + 20 cos 30 = 107.32 from below.
    let tilted = SheetRect::new(3175, 6797, 5972, 8819);
    assert_eq!(read("", ""), (flat, 90_000, tilted));
    for (page, pages) in [
        ("/Rotate 90", ""),
        ("/Rotate 5 0 R", ""),
        ("/Rotate 90.0", ""),
        ("/Rotate -270", ""),
        ("/Rotate 450", ""),
        ("", "/Rotate 5 0 R"),
        ("/Rotate null", "/Rotate 90"),
        ("/Rotate 90", "/Rotate 180"),
    ] {
        let (bounds, angle, _) = read(page, pages);
        assert_eq!((bounds, angle), (turned, 0), "{page} {pages}");
    }
    // Not allowed by the standard: no rotation, neither of the places nor of the angles.
    for page in ["/Rotate 45", "/Rotate 90.5", "/Rotate /Up"] {
        assert_eq!(read(page, ""), (flat, 90_000, tilted), "{page}");
    }
    assert_eq!(read("/UserUnit 6 0 R", "").0, (cmm(8000), cmm(6000)));
}

// ------------------------------------------------------------------ 20-page performance check

#[test]
fn twenty_page_vector_drawing_extracts_under_1s() {
    let fake_sheet =
        SheetId::new(Uuid::from_bytes([0x01, 0x90, 0x00, 0x00, 0x00, 0x09, 0x70, 0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 2]))
            .expect("uuidv7");

    let mut content = String::new();
    for i in 0..25 {
        content.push_str(&format!("BT /F1 10 Tf {} {} Td (DIM-{i} 12.00) Tj ET\n", 50 + i * 20, 100 + i * 15));
    }
    let stream_obj = format!("<< /Length {} >>\nstream\n{content}endstream", content.len()).into_bytes();

    let mut objs: Vec<(u32, Vec<u8>)> = vec![(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec())];
    let kids: Vec<String> = (4..24).map(|i| format!("{i} 0 R")).collect();
    objs.push((2, format!("<< /Type /Pages /Kids [{}] /Count 20 >>", kids.join(" ")).into_bytes()));
    objs.push((3, stream_obj));
    for i in 4..24 {
        objs.push((i, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1190 842] /Contents 3 0 R >>".to_vec()));
    }
    let pdf = build_pdf(&objs);

    let t0 = Instant::now();
    for p in 0..20 {
        let ex = extract_pdf_page(fake_sheet, &pdf, p, true).expect("page ok");
        assert_eq!(ex.map.runs.len(), 25);
    }
    assert!(t0.elapsed().as_millis() < 1000, "20-page extraction exceeded 1 s budget");
}
