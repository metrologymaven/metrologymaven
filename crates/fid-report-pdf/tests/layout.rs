//! `RPT.OUTPUT.PDF.LAYOUT`. The documents are compiled in, so the same tests run on x86-64, ARM64 and
//! wasm32. All of them check [`sound`], which knows nothing of how the pages were made.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_report_pdf::layout::{
    lay_out, Item, LaidBox, LaidPage, Layout, LayoutError, LayoutWarning, PageSetup, Rect, Setup, Tone, MAX_PAGES,
};
use fid_report_pdf::picture::NO_PICTURES;
use fid_report_pdf::text::{DefaultStyle, FontSet};

const BRACKET: &str = include_str!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
const GOLDEN: &str = include_str!("../../../fixtures/rpt/output/layout/bracket_3stage.layout.json");

/// The body of the default page, in micrometres.
const BODY: Rect = Rect { x: 20_000, y: 20_000, width: 170_000, height: 257_000 };

fn laid(report: &str, setup: &Setup) -> Result<Layout, LayoutError> {
    lay_out(&parse(report.as_bytes()).unwrap(), setup, &FontSet::bundled().unwrap(), &NO_PICTURES)
}

fn lay(report: &str) -> Layout {
    let layout = laid(report, &Setup::default()).unwrap();
    sound(&layout, &PageSetup::default());
    layout
}

/// A report of these pages, each a list of blocks.
fn report(pages: &[&[String]]) -> String {
    let page = |(i, blocks): (usize, &&[String])| format!(r#"{{"id":"page-{i}","blocks":[{}]}}"#, blocks.join(","));
    let pages: Vec<String> = pages.iter().enumerate().map(page).collect();
    format!(
        r#"{{"schema":"resolved_report@1","schema_version":"1","digest":"sha256:d1","pages":[{}]}}"#,
        pages.join(",")
    )
}

fn block(id: &str, kind: &str, payload: &str) -> String {
    format!(r#"{{"id":"{id}","kind":"{kind}","frame":null,"payload":{payload}}}"#)
}

/// A text block.
fn words(id: &str, text: &str) -> String {
    block(id, "text", &format!(r#"{{"schema":"resolved_text@1","runs":[{{"kind":"literal","text":"{text}"}}]}}"#))
}

/// `fid_report::bind::gen::BlockFrame::to_value` writes decimal strings
/// with the full dimension names. Coordinates start at the body origin.
fn framed(block: String, x: i64, y: i64, width: i64, height: i64) -> String {
    let rect = format!(r#""frame":{{"height":"{height}","width":"{width}","x":"{x}","y":"{y}"}}"#);
    block.replacen(r#""frame":null"#, &rect, 1)
}

fn placed<'a>(page: &'a LaidPage, id: &str) -> &'a LaidBox {
    let mut found = page.boxes.iter().filter(|b| b.block == id);
    let one = found.next().unwrap_or_else(|| panic!("missing box for {id}"));
    assert!(found.next().is_none(), "duplicate box for {id}");
    one
}

/// A table of texts.
fn table(id: &str, titles: &[&str], rows: &[Vec<String>]) -> String {
    let list = |cells: Vec<String>| format!("[{}]", cells.join(","));
    let titles = list(titles.iter().map(|t| format!("\"{t}\"")).collect());
    let cell = |t: &String| format!(r#"{{"kind":"text","text":"{t}"}}"#);
    let rows = list(rows.iter().map(|r| list(r.iter().map(cell).collect())).collect());
    block(id, "table", &format!(r#"{{"schema":"resolved_table@1","header":{titles},"rows":{rows}}}"#))
}

/// A value of this text, with a unit, and markers and labels if there are any.
fn value(display: &str, unit: &str, markers: &[&str], labels: &[&str]) -> String {
    let markers: Vec<String> = markers.iter().map(|m| format!(r#"{{"key":"k","text":"{m}"}}"#)).collect();
    let labels: Vec<String> = labels.iter().map(|l| format!("\"{l}\"")).collect();
    format!(
        r#"{{"canonical":"?","display":"{display}","unit":"{unit}","markers":[{}],"labels":[{}]}}"#,
        markers.join(","),
        labels.join(",")
    )
}

/// The texts of a page with where they start, in the order in which they are drawn.
fn texts(page: &LaidPage) -> Vec<(i64, i64, String)> {
    let line = |item: &Item| match item {
        Item::Line { x, y, runs } => Some((*x, *y, runs.iter().map(|r| r.text.as_str()).collect())),
        Item::Rule(_) | Item::Tone(_) | Item::Picture { .. } => None,
    };
    page.boxes.iter().flat_map(|b| &b.items).filter_map(line).collect()
}

fn shown(page: &LaidPage) -> Vec<String> {
    texts(page).into_iter().map(|t| t.2).collect()
}

/// Whether nothing is outside of the page's margins or of its box, and no two texts touch.
fn sound(layout: &Layout, setup: &PageSetup) {
    let (right, bottom) = ((setup.width - setup.right) * 10, (setup.height - setup.bottom) * 10);
    for page in &layout.pages {
        assert_eq!((page.width, page.height), (setup.width * 10, setup.height * 10));
        let mut taken: Vec<Rect> = Vec::new();
        for b in &page.boxes {
            let r = b.rect;
            assert!(r.x >= setup.left * 10 && r.y >= setup.top * 10, "{r:?}");
            assert!(r.x + r.width <= right && r.y + r.height <= bottom, "{r:?}");
            // A light ground lies under the texts and lines of its cell.
            let mut ground = false;
            for item in &b.items {
                let of_item = match item {
                    Item::Tone(tone) => {
                        ground = *tone == Tone::Light;
                        continue;
                    }
                    Item::Rule(rule) => *rule,
                    Item::Picture { rect, .. } => *rect,
                    Item::Line { x, y, runs } => {
                        let (size, width) = (runs[0].size_um, runs.iter().map(|r| r.advance_um()).sum());
                        Rect { x: *x, y: y - size * 4 / 5, width, height: size }
                    }
                };
                assert!(of_item.x >= r.x && of_item.x + of_item.width <= r.x + r.width, "{of_item:?} in {r:?}");
                assert!(of_item.y >= r.y && of_item.y + of_item.height <= r.y + r.height, "{of_item:?} in {r:?}");
                if ground {
                    continue;
                }
                let apart = |t: &Rect| {
                    t.x + t.width <= of_item.x
                        || of_item.x + of_item.width <= t.x
                        || t.y + t.height <= of_item.y
                        || of_item.y + of_item.height <= t.y
                };
                // Comparing with the last few hundred is enough, because pages are filled downwards.
                assert!(taken.iter().rev().take(400).all(apart), "{of_item:?}");
                taken.push(of_item);
            }
        }
    }
}

/// AC-1: the bracket report gives the recorded list. After a change that is meant, set `FID_BLESS` to
/// record it anew.
#[test]
fn ac1_the_bracket_report_gives_the_recorded_list() {
    let layout = lay(BRACKET);
    let bytes = layout.to_canonical_bytes().unwrap();
    if std::env::var_os("FID_BLESS").is_some() {
        std::fs::write("../../fixtures/rpt/output/layout/bracket_3stage.layout.json", &bytes).unwrap();
        return;
    }
    assert!(bytes == GOLDEN.trim_end().as_bytes(), "the list has changed");
    assert_eq!(layout.warnings, []);
}

/// AC-5. The same resolved frame on two pages uses each page's own
/// body origin, including the reserved header area. All four lengths
/// deliberately end in fractions of a millimetre.
#[test]
fn ac5_frames_place_text_and_tables_exactly_in_page_micrometres() {
    let mut setup = Setup::default();
    let custom = PageSetup { left: 1_111, top: 1_222, header: 733, ..PageSetup::default() };
    setup.pages.insert("page-0".into(), custom);
    let first = [
        framed(words("caption", "Inspection"), 123, 456, 5_031, 1_129),
        framed(table("results", &["Part", "Result"], &[vec!["A".into(), "OK".into()]]), 7_409, 2_859, 8_667, 5_012),
    ];
    let second = [framed(words("again", "Inspection"), 123, 456, 5_031, 1_129)];
    let doc = report(&[&first, &second]);
    let layout = laid(&doc, &setup).unwrap();
    assert!(layout.warnings.is_empty());
    let [a, b] = &layout.pages[..] else { panic!("one page per section") };
    assert_eq!(placed(a, "caption").rect, Rect { x: 12_340, y: 24_110, width: 50_310, height: 11_290 });
    assert_eq!(placed(a, "results").rect, Rect { x: 85_200, y: 48_140, width: 86_670, height: 50_120 });
    assert_eq!(placed(b, "again").rect, Rect { x: 21_230, y: 24_560, width: 50_310, height: 11_290 });
    assert_eq!(shown(a), ["Inspection", "Part", "Result", "A", "OK"]);
    assert_eq!(shown(b), ["Inspection"]);
    assert!(placed(a, "results").items.iter().any(|i| matches!(i, Item::Rule(_))));
    sound(&layout, &custom);
    assert_eq!(layout.to_canonical_bytes().unwrap(), laid(&doc, &setup).unwrap().to_canonical_bytes().unwrap());
}

/// AC-5. A tall fixed block neither consumes flow space nor creates a
/// continuation page. The two retained lines have a combined height of
/// exactly 9,600 micrometres.
#[test]
fn ac5_clipping_one_frame_preserves_the_other_boxes_and_reports_its_id() {
    let before = words("before", "Before");
    let after = words("after", "After");
    let normal = lay(&report(&[&[before.clone(), after.clone()]]));
    let text = ["first", "second", &vec!["clipped"; 120].join("\\n")].join("\\n");
    let fixed = framed(words("fixed", &text), 2_537, 5_257, 6_109, 960);
    let peer = framed(words("peer", "Peer"), 9_000, 5_257, 4_000, 960);
    let doc = report(&[&[before, fixed, peer, after]]);
    let layout = lay(&doc);
    let [page] = &layout.pages[..] else { panic!("fixed overflow changed page count") };
    for id in ["before", "after"] {
        assert_eq!(placed(page, id), placed(&normal.pages[0], id));
    }
    assert_eq!(placed(page, "peer").rect, Rect { x: 110_000, y: 72_570, width: 40_000, height: 9_600 });
    let fixed = placed(page, "fixed");
    assert_eq!(fixed.rect, Rect { x: 45_370, y: 72_570, width: 61_090, height: 9_600 });
    assert!(fixed.clip);
    let visible = shown(page);
    assert!(visible.iter().any(|t| t == "first"));
    assert!(visible.iter().any(|t| t == "second"));
    assert!(visible.iter().any(|t| t == "Peer"));
    assert!(!visible.iter().any(|t| t.contains("clipped")));
    assert_eq!(layout.warnings, [LayoutWarning::BlockOverflow { block: "fixed".into() }]);
    assert_eq!(layout.warnings[0].code(), "report.block_overflow");
    let bytes = layout.to_canonical_bytes().unwrap();
    assert_eq!(bytes, lay(&doc).to_canonical_bytes().unwrap());
    let encoded = String::from_utf8(bytes).unwrap();
    assert!(encoded.contains(r#""block":"fixed","code":"report.block_overflow""#));
}

/// REQ-007: a frame that would cut a value or its note refuses the text. The value would stay on the page
/// and "claimed" or "provisional" would not.
#[test]
fn frame_height_is_compared_to_full_line_height_including_label_notes() {
    let text_of = |labels: &[&str]| {
        let measured = value("5.123", "mm", &[], labels);
        format!(r#"{{"schema":"resolved_text@1","runs":[{{"kind":"value","value":{measured}}}]}}"#)
    };
    let payload = text_of(&["claimed"]);
    let at = |payload: &str, height| {
        let measured = framed(block("value", "text", payload), 0, 0, 8_000, height);
        laid(&report(&[&[measured]]), &Setup::default())
    };
    // A body line plus a small note uses 4,800 + 3,100 micrometres.
    let exact = at(&payload, 790).unwrap();
    assert!(exact.warnings.is_empty());
    assert_eq!(shown(&exact.pages[0]), ["5.123 mm [a]", "[a] claimed"]);
    sound(&exact, &PageSetup::default());
    assert_eq!(shown(&at(&text_of(&[]), 480).unwrap().pages[0]), ["5.123 mm"]);
    let provisional = text_of(&["provisional"]);
    for (payload, height) in [(&payload, 100), (&payload, 480), (&payload, 789), (&provisional, 480)] {
        match at(payload, height).unwrap_err() {
            LayoutError::UnsupportedBlock { block, reason } => {
                assert_eq!(block, "value");
                assert_eq!(reason, "the text has a value and does not fit into its designer frame");
            }
            other => panic!("{other}"),
        }
    }
    let err = at(&text_of(&[]), 479).unwrap_err();
    assert!(matches!(err, LayoutError::UnsupportedBlock { block, .. } if block == "value"));

    // Text without a value is clipped, and partly visible ink stays even if the baseline is below the clip.
    for height in [100, 345, 480, 789] {
        let clipped = framed(words("words", "first\\nsecond"), 0, 0, 8_000, height);
        let layout = laid(&report(&[&[clipped]]), &Setup::default()).unwrap();
        let b = placed(&layout.pages[0], "words");
        assert_eq!((b.rect.height, b.clip), (height * 10, true));
        assert_eq!(layout.warnings, [LayoutWarning::BlockOverflow { block: "words".into() }]);
        if height <= 480 {
            assert_eq!(shown(&layout.pages[0]), ["first"]);
        }
    }
    // Framing must not bypass validation of a missing labels member.
    let bad = payload.replace(r#","labels":["claimed"]"#, "");
    let malformed = framed(block("bad", "text", &bad), 0, 0, 8_000, 100);
    let err = laid(&report(&[&[malformed]]), &Setup::default()).unwrap_err();
    assert!(matches!(err, LayoutError::UnsupportedBlock { block, .. } if block == "bad"));
}

/// A table that its frame would cut is refused: the rows below the cut could hold the one result that
/// does not conform. The same table in a frame with room for it is laid out without a warning.
#[test]
fn a_table_that_its_frame_would_cut_is_refused() {
    let mut rows: Vec<Vec<_>> = (1..=8).map(|i| vec![format!("R{i}"), "conforms".to_owned()]).collect();
    rows.push(vec!["R9".into(), "does not conform".into()]);
    let try_frame = |x, y, width, height| {
        let fixed = framed(table("grid", &["Part", "Decision"], &rows), x, y, width, height);
        laid(&report(&[&[words("text", "Before"), fixed]]), &Setup::default())
    };
    let fits = try_frame(200, 600, 9_000, 9_000).unwrap();
    assert_eq!(fits.warnings, []);
    assert!(shown(&fits.pages[0]).iter().any(|s| s == "does not conform"));
    // Too low, below the edge of the sheet, and left of it.
    for (x, y, width, height) in [(200, 600, 9_000, 1_440), (200, 27_000, 9_000, 9_000), (-9_000, 600, 9_000, 9_000)] {
        match try_frame(x, y, width, height).unwrap_err() {
            LayoutError::UnsupportedBlock { block, reason } => {
                assert_eq!(
                    (block.as_str(), reason.as_ref()),
                    ("grid", "the table does not fit into its designer frame")
                );
            }
            other => panic!("{other}"),
        }
    }
}

/// A frame after a long block belongs to the first sheet. Framed running
/// text follows the section on every continuation sheet, including its
/// final page numbers. Negative coordinates are valid in the page margin.
#[test]
fn framed_header_and_footer_repeat_without_reflowing_the_section() {
    let body = words("main", &vec!["row"; 125].join("\\n"));
    let baseline = lay(&report(&[std::slice::from_ref(&body)]));
    let header = block("head", "header", r#"{"schema":"resolved_text@1","text":"Section"}"#);
    let footer = block(
        "foot",
        "footer",
        concat!(
            r#"{"schema":"resolved_text@1","runs":[{"kind":"literal","text":"Page "},"#,
            r#"{"kind":"page_placeholder","field":"page_number"},{"kind":"literal","text":" of "},"#,
            r#"{"kind":"page_placeholder","field":"page_count"},{"kind":"literal","text":"\nhidden"}]}"#,
        ),
    );
    let blocks = [
        framed(header, -781, -345, 3_000, 310),
        body,
        framed(words("badge", "Badge"), 8_000, -501, 2_000, 480),
        framed(footer, 8_000, 25_800, 3_000, 310),
    ];
    let layout = laid(&report(&[&blocks]), &Setup::default()).unwrap();
    let count = layout.pages.len();
    assert!(count > 1);
    assert_eq!(count, baseline.pages.len());
    // The header may occupy the margin. An ordinary badge in that same
    // margin must warn, as must the clipped footer, once across all sheets.
    assert_eq!(layout.warnings.len(), 2);
    for id in ["badge", "foot"] {
        assert!(layout.warnings.contains(&LayoutWarning::BlockOverflow { block: id.into() }));
    }
    for (i, page) in layout.pages.iter().enumerate() {
        assert_eq!(placed(page, "main"), placed(&baseline.pages[i], "main"));
        assert_eq!(placed(page, "head").rect, Rect { x: 12_190, y: 16_550, width: 30_000, height: 3_100 });
        assert_eq!(placed(page, "foot").rect, Rect { x: 100_000, y: 278_000, width: 30_000, height: 3_100 });
        let visible = shown(page);
        assert!(visible.iter().any(|t| t == "Section"));
        assert!(visible.contains(&format!("Page {} of {count}", i + 1)));
        assert!(!visible.iter().any(|t| t == "hidden"));
        assert_eq!(visible.iter().filter(|t| *t == "Badge").count(), usize::from(i == 0));
    }
}

/// The configured body origin is a property of the drawing. Measuring a
/// taller header can move the first flowing line, never a designer frame.
#[test]
fn measured_headers_reserve_flow_space_without_shifting_fixed_coordinates() {
    let mut setup = Setup::default();
    setup.default.top = 1_923;
    setup.default.header = 120;
    let blocks = [
        block("automatic", "header", r#"{"schema":"resolved_text@1","text":"one\ntwo"}"#),
        framed(block("fixed-head", "header", r#"{"schema":"resolved_text@1","text":"ID"}"#), 5_000, -500, 1_000, 310),
        words("flow", "Opening"),
        framed(words("fixed", "Result"), 222, 1_600, 4_000, 480),
    ];
    let layout = laid(&report(&[&blocks]), &setup).unwrap();
    let page = &layout.pages[0];
    // Top plus two 3,100-micrometre lines and the 3,000-micrometre gap.
    assert_eq!(placed(page, "flow").rect.y, 28_430);
    // For both fixed boxes the configured origin is 19,230 + 1,200.
    assert_eq!(placed(page, "fixed").rect, Rect { x: 22_220, y: 36_430, width: 40_000, height: 4_800 });
    assert_eq!(placed(page, "fixed-head").rect.y, 15_430);
    assert!(layout.warnings.is_empty(), "{:?}", layout.warnings);
}

#[test]
fn normal_frames_warn_at_every_body_edge_and_keep_the_requested_position() {
    // All the boxes fit the sheet and their content fits the frame. Only the
    // last box fits the body, touching the right and bottom limits exactly.
    for (x, y, outside) in
        [(-200, 300, true), (300, -120, true), (16_950, 500, true), (300, 25_400, true), (15_000, 25_220, false)]
    {
        let block = framed(words("edge", "Edge"), x, y, 2_000, 480);
        let layout = laid(&report(&[&[block]]), &Setup::default()).unwrap();
        let page = &layout.pages[0];
        assert_eq!(
            placed(page, "edge").rect,
            Rect { x: BODY.x + x * 10, y: BODY.y + y * 10, width: 20_000, height: 4_800 }
        );
        assert_eq!(shown(page), ["Edge"]);
        if outside {
            assert_eq!(layout.warnings, [LayoutWarning::BlockOverflow { block: "edge".into() }]);
        } else {
            assert!(layout.warnings.is_empty());
        }
    }
}

#[test]
fn off_sheet_boxes_keep_their_rect_but_cannot_leave_searchable_text() {
    let header = block("head", "header", r#"{"schema":"resolved_text@1","text":"Header"}"#);
    let footer = block("foot", "footer", r#"{"schema":"resolved_text@1","text":"Hidden footer"}"#);
    let blocks = [
        framed(header, 1_000, -2_010, 3_000, 310),
        framed(words("away", "Hidden result"), -7_000, 1_200, 3_000, 480),
        framed(footer, 0, 27_710, 3_000, 310),
        words("visible", "Visible"),
    ];
    let layout = laid(&report(&[&blocks]), &Setup::default()).unwrap();
    let [page] = &layout.pages[..] else { panic!("off-sheet frame started another page") };
    let normal = placed(page, "away");
    let footer = placed(page, "foot");
    assert_eq!(normal.rect, Rect { x: -50_000, y: 32_000, width: 30_000, height: 4_800 });
    assert_eq!(footer.rect, Rect { x: 20_000, y: 297_100, width: 30_000, height: 3_100 });
    assert!(normal.items.is_empty() && footer.items.is_empty());
    assert_eq!(placed(page, "head").rect.y, -100);
    assert!(shown(page).iter().any(|s| s == "Visible"));
    assert!(!String::from_utf8(layout.to_canonical_bytes().unwrap()).unwrap().contains("Hidden"));
    assert_eq!(layout.warnings.len(), 3);
    for block in ["away", "foot", "head"] {
        assert!(layout.warnings.contains(&LayoutWarning::BlockOverflow { block: block.into() }));
    }
}

#[test]
fn one_overwide_glyph_warns_even_when_the_frame_is_exactly_one_line_tall() {
    let cell = framed(words("wide", "W"), 0, 0, 100, 480);
    let layout = laid(&report(&[&[cell]]), &Setup::default()).unwrap();
    let b = placed(&layout.pages[0], "wide");
    assert_eq!(b.rect, Rect { width: 1_000, height: 4_800, ..BODY });
    assert!(b.clip);
    assert_eq!(layout.warnings, [LayoutWarning::BlockOverflow { block: "wide".into() }]);
}

#[test]
fn frame_width_controls_wrapping_and_missing_glyphs_keep_their_block() {
    let label = "Wide word wraps at its own frame edge";
    let blocks = [
        framed(words("narrow", label), 0, 0, 2_000, 6_000),
        framed(words("wide", label), 0, 6_500, 16_000, 480),
        framed(words("glyph", "\u{4e2d} \u{4e2d}"), 0, 8_000, 4_000, 480),
    ];
    let layout = lay(&report(&[&blocks]));
    let page = &layout.pages[0];
    assert!(placed(page, "narrow").items.len() > 1);
    assert_eq!(placed(page, "wide").items.len(), 1);
    assert!(page.boxes.iter().all(|b| b.clip));
    assert_eq!(layout.warnings, [LayoutWarning::GlyphMissing { block: "glyph".into(), code_point: 0x4e2d }]);
    // The text about it touches no frame.
    assert_eq!(layout.pages.len(), 2);
    assert!(shown(&layout.pages[1]).join(" ").contains("a box stands for each of them: U+4E2D."));
}

/// The page sends nobody to the HTML export for a character that it does not show either.
#[test]
fn the_text_about_boxes_says_what_another_export_shows() {
    for (text, says) in [
        ("\u{4e2d}", "U+4E2D. The HTML export shows them."),
        (r"a\tb\u202e", "U+0009, U+202E. They control how a text is set and are no letters or signs."),
        (r"a\t\u4e2d", "U+0009, U+4E2D. The HTML export shows them, except those that only control how a text is set."),
    ] {
        let layout = lay(&report(&[&[words("w", text)]]));
        let page = shown(&layout.pages[0]).join(" ");
        assert!(page.contains(says), "{text:?}: {page}");
    }
}

#[test]
fn invalid_resolved_frame_shapes_and_lengths_are_refused_by_block_id() {
    let good = framed(words("bad", "x"), 100, 200, 300, 400);
    let bad = [
        good.replace(r#""x":"100""#, r#""x":100"#),
        good.replace(r#""x":"100""#, r#""x":"-200001""#),
        good.replace(r#""x":"100""#, r#""x":"-0""#),
        good.replace(r#""y":"200""#, r#""y":"0200""#),
        good.replace(r#""y":"200""#, r#""y":"+200""#),
        good.replace(r#""y":"200""#, r#""y":"2.00""#),
        good.replace(r#""width":"300""#, r#""width":"99""#),
        good.replace(r#""height":"400""#, r#""height":"200001""#),
        good.replace(r#""width":"300""#, r#""width":"9223372036854775808""#),
        good.replace(r#""height":"400""#, r#""height":"-1""#),
        good.replace(r#""width":"300""#, r#""width":"300","extra":null"#),
        good.replace(r#""width""#, r#""w""#).replace(r#""height""#, r#""h""#),
    ];
    for input in bad {
        let e = laid(&report(&[&[input]]), &Setup::default()).unwrap_err();
        assert_eq!(e, LayoutError::UnsupportedBlock { block: "bad".into(), reason: "invalid designer frame".into() });
    }
}

/// The members `key` of `v` at any depth.
fn all<'a>(v: &'a CValue, key: &str, found: &mut Vec<&'a CValue>) {
    match v {
        CValue::Obj(o) => {
            for (k, v) in o {
                if k == key {
                    found.push(v);
                }
                all(v, key, found);
            }
        }
        CValue::Arr(items) => items.iter().for_each(|v| all(v, key, found)),
        _ => {}
    }
}

/// Every value of the bracket report is there as often as in the report, with its digits and its unit, and
/// every page says what the labels of its values are.
#[test]
fn every_value_is_shown_with_its_labels() {
    let layout = lay(BRACKET);
    let parsed = parse(BRACKET.as_bytes()).unwrap();
    let (mut displays, mut labels) = (Vec::new(), Vec::new());
    all(&parsed, "display", &mut displays);
    all(&parsed, "labels", &mut labels);
    let string = |v: &CValue| match v {
        CValue::Str(s) => s.clone(),
        _ => panic!("{v:?}"),
    };
    let mut expected: Vec<String> = displays.iter().map(|v| format!("{} mm", string(v))).collect();
    let all_shown: Vec<String> = layout.pages.iter().flat_map(shown).collect();
    let digits = |t: &&String| t.contains(" mm");
    let mut found: Vec<String> =
        all_shown.iter().filter(digits).map(|t| t.split(" [").next().unwrap().to_owned()).collect();
    expected.sort_unstable();
    found.sort_unstable();
    assert_eq!(found.len(), 500);
    assert_eq!(found, expected);
    for page in &layout.pages {
        let text = shown(page).join(" ");
        for label in labels.iter().flat_map(|l| match l {
            CValue::Arr(items) => items.iter().map(string).collect::<Vec<_>>(),
            _ => panic!(),
        }) {
            assert!(text.contains(&label), "{label}");
        }
    }
}

/// AC-2, AC-6: every page of a long table starts with its titles, and the footer counts the pages. The
/// fields are known only after everything has its place.
#[test]
fn ac2_every_page_has_the_titles_and_its_number() {
    let rows: Vec<Vec<String>> = (1..=500).map(|i| vec![format!("R{i}"), format!("text of row {i}")]).collect();
    let field = |name| format!(r#"{{"kind":"page_placeholder","field":"{name}"}}"#);
    let literal = |text| format!(r#"{{"kind":"literal","text":"{text}"}}"#);
    let chrome = |id, kind, runs: &[String]| {
        block(id, kind, &format!(r#"{{"schema":"resolved_text@1","runs":[{}]}}"#, runs.join(",")))
    };
    let footer = chrome("f", "footer", &[literal("Page "), field("page_number"), literal(" of "), field("page_count")]);
    let digest = r#"{"kind":"page_text","field":"resolved_report_digest","text":"sha256:00"}"#.to_owned();
    let header = chrome("h", "header", &[literal("Report "), digest]);
    let first = [footer, table("t", &["No.", "Text"], &rows), header];
    let layout = lay(&report(&[&first, &[words("w", "no footer here")]]));
    let count = layout.pages.len();
    assert_eq!(count, 11);
    let mut seen = Vec::new();
    for (i, page) in layout.pages[..count - 1].iter().enumerate() {
        let texts = shown(page);
        assert_eq!(texts[..2], ["No.", "Text"]);
        assert_eq!(texts[texts.len() - 2..], ["Report sha256:d1".to_owned(), format!("Page {} of {count}", i + 1)]);
        seen.extend(texts.into_iter().filter(|t| t.starts_with('R') && !t.starts_with("Report")));
        // The header is at the top margin, the footer at the bottom one, and the table between them.
        let rects: Vec<Rect> = page.boxes.iter().map(|b| b.rect).collect();
        assert_eq!(rects[1].y, 20_000);
        assert_eq!(rects[0].y, rects[1].y + rects[1].height + 3_000);
        assert!(rects[0].y + rects[0].height + 3_000 <= rects[2].y);
        assert_eq!(rects[2].y + rects[2].height, 277_000);
    }
    let expected: Vec<String> = rows.iter().map(|r| r[0].clone()).collect();
    assert_eq!(seen, expected);
    assert_eq!(shown(&layout.pages[count - 1]), ["no footer here"]);

    // With areas of its own the header is in them, and the body keeps clear of them.
    let mut setup = Setup::default();
    setup.pages.insert("page-0".into(), PageSetup { header: 2_000, footer: 3_000, ..PageSetup::default() });
    let layout = laid(&report(&[&first, &[words("w", "x")]]), &setup).unwrap();
    sound(&layout, &PageSetup::default());
    let tops: Vec<i64> = layout.pages[0].boxes.iter().map(|b| b.rect.y).collect();
    assert_eq!(tops, [40_000, 20_000, 250_000]);
}

/// AC-3: columns that do not fit next to each other come in groups, each with the first column in front.
#[test]
fn ac3_a_wide_table_comes_in_groups_of_columns() {
    let titles: Vec<String> = (0..12).map(|i| format!("T{i}")).collect();
    let row = |r: i32| (0..12).map(|c| format!("r{r}c{c} and some more text")).collect::<Vec<_>>();
    let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
    let layout = lay(&report(&[&[table("t", &titles, &[row(0), row(1)])]]));
    let texts = texts(&layout.pages[0]);
    let mut groups: Vec<Vec<&str>> = Vec::new();
    let mut last = i64::MIN;
    for (_, y, text) in texts.iter().filter(|t| t.2.starts_with('T')) {
        if *y != last {
            groups.push(Vec::new());
        }
        last = *y;
        groups.last_mut().unwrap().push(text);
    }
    assert_eq!(
        groups,
        [&["T0", "T1", "T2", "T3", "T4"][..], &["T0", "T5", "T6", "T7", "T8"], &["T0", "T9", "T10", "T11"]]
    );
    // There is a gap between two groups.
    let items = &layout.pages[0].boxes[0].items;
    let gaps = items.windows(2).filter_map(|pair| match pair {
        [Item::Rule(rule), Item::Line { y, runs, .. }] if runs[0].text == "T0" => Some(y - rule.y),
        _ => None,
    });
    assert!(gaps.clone().count() == 2 && gaps.clone().all(|g| g > 3_000 + 2_646), "{:?}", gaps.collect::<Vec<_>>());
    // Each cell is there once, and those of the first column once in each group.
    for (cell, times) in [("r1c0 and", 3), ("r0c11 and", 1), ("r1c5 and", 1)] {
        assert_eq!(texts.iter().filter(|t| t.2.starts_with(cell)).count(), times, "{cell}");
    }
}

/// Two columns that cannot be next to each other as they are get narrower, and a table without rows shows
/// its titles.
#[test]
fn columns_get_narrower_if_they_must() {
    let rows = [vec!["x".repeat(150), "y".repeat(150)]];
    let texts = shown(&lay(&report(&[&[table("t", &["A", "B"], &rows)]])).pages[0]);
    for c in ["x", "y"] {
        assert_eq!(texts.iter().filter(|t| t.starts_with(c)).map(String::len).sum::<usize>(), 150);
    }
    let layout = lay(&report(&[&[table("t", &["A", "B"], &[])]]));
    assert_eq!(shown(&layout.pages[0]), ["A", "B"]);
}

/// AC-4: a text and a row that are higher than a page go on on the next one, and nothing is lost.
#[test]
fn ac4_what_is_higher_than_a_page_goes_on() {
    let long: Vec<String> = (0..9_000).map(|i| format!("w{i}")).collect();
    let long = long.join(" ");
    let layout = lay(&report(&[&[words("a", &long)]]));
    assert!(layout.pages.len() > 2);
    let lines: Vec<String> = layout.pages.iter().flat_map(shown).collect();
    assert_eq!(lines.join(" "), long);
    // Each line is as long as it can be: the next word would not have fitted.
    let fonts = FontSet::bundled().unwrap();
    let font = fonts.default_style(DefaultStyle::Body).unwrap();
    for pair in lines.windows(2) {
        let more = format!("{} {}", pair[0], pair[1].split(' ').next().unwrap());
        assert!(fonts.shape(font, &more, 3_528).unwrap().advance_um() > BODY.width, "{more}");
    }

    let rows = [vec!["before".into(), "x".into()], vec!["tall".into(), long.clone()], vec!["after".into(), "y".into()]];
    let layout = lay(&report(&[&[table("t", &["A", "B"], &rows)]]));
    assert!(layout.pages.len() > 2);
    let mut tall = Vec::new();
    for page in &layout.pages {
        let shown = shown(page);
        assert_eq!(shown[..2], ["A", "B"]);
        tall.extend(shown.into_iter().filter(|t| t.starts_with('w')));
    }
    assert_eq!(tall.join(" "), long);
    assert_eq!(layout.warnings, []);

    // Also where the last line leaves hardly any room for the ruled line under it, or none.
    let tall = |n: usize| table("t", &["A"], &[vec![vec!["x"; n].join("\\n")]]);
    let mut setup = Setup::default();
    for more in (0..360).step_by(5) {
        setup.default.height = 29_700 + more;
        for n in 69..=71 {
            let layout = laid(&report(&[&[tall(n)]]), &setup).unwrap();
            sound(&layout, &setup.default);
            assert_eq!(layout.pages.iter().flat_map(shown).filter(|t| t == "x").count(), n);
        }
    }

    // A word that is wider than its line is broken between two characters.
    let word = "x".repeat(400);
    assert_eq!(shown(&lay(&report(&[&[words("a", &word)]])).pages[0]).concat(), word);
    // Line ends are kept, also two in a row, and so are the spaces in front of a line.
    let layout = lay(&report(&[&[words("a", "one\\r\\n\\n  two ")]]));
    let lines = texts(&layout.pages[0]);
    assert_eq!(lines.iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["one", "  two"]);
    assert_eq!(lines[1].1 - lines[0].1, 2 * 4_800);
}

/// Rows that belong together stay together, and a heading stays with what comes after it.
#[test]
fn what_belongs_together_is_not_torn_apart() {
    let stage = |m| format!(r#"{{"stage_id":"s","measured":{m},"deviation":null,"uncertainty":null,"decision":null}}"#);
    let row = |i: i32| {
        let cell = stage(value(&format!("{i}.0"), "mm", &[], &[]));
        format!(r#"{{"name":"C{i}","characteristic_id":"id","nominal":null,"cells":[{cell}]}}"#)
    };
    let rows: Vec<String> = (0..60).map(row).collect();
    let of_stages = format!(r#"{{"schema":"resolved_table@1","stages":["s"],"rows":[{}]}}"#, rows.join(","));
    let heading = r#"{"schema":"resolved_text@1","key":"a.heading","text":"Heading"}"#;
    let blocks = |lines: usize| {
        [words("w", &"x\\n".repeat(lines)), block("h", "text", heading), block("t", "table", &of_stages)]
    };
    for lines in 20..60 {
        let layout = lay(&report(&[&blocks(lines)]));
        for page in &layout.pages {
            let texts = shown(page);
            let of = |t: &str| texts.iter().filter(|s| *s == t).count();
            assert_eq!(of("Measured"), of("Decision"), "{lines}");
            assert!(of("Heading") == 0 || of("Measured") > 0, "{lines}");
        }
    }
}

/// A value has its unit and its markers next to it, and each set of labels has a sign of its own.
#[test]
fn values_have_their_units_markers_and_signs() {
    let cell = |v: String| format!(r#"{{"kind":"value","value":{v}}}"#);
    let uncertainty = |v: String| format!(r#"{{"kind":"uncertainty","class":"UEC-1","value":{v}}}"#);
    let outcome = r#"{"kind":"outcome","outcome":{"labels":["L1"],"rule":"dr:x@1","text":"does not conform"}}"#;
    let runs = [
        cell(value("1,250", "mm", &[], &[])),
        cell(value("0.5", "1", &["rounds to the limit", "two"], &["L1"])),
        uncertainty(value("3", "um", &[], &["L1", "UEC-1"])),
        uncertainty(value("4", "um", &[], &["L1"])),
        uncertainty(value("5", "um", &[], &[])),
        outcome.to_owned(),
        cell(value("7", "mm", &[], &["L1"])),
        r#"{"kind":"missing","text":"no result"}"#.to_owned(),
    ];
    let expected = [
        "1,250 mm",
        "0.5 (rounds to the limit; two) [a]",
        "3 um [b]",
        "4 um [b]",
        "5 um [c]",
        "does not conform [d]",
        "7 mm [a]",
        "no result",
    ];
    let notes = ["[a] L1", "[b] L1; UEC-1", "[c] UEC-1", "[d] L1; dr:x@1"];
    // In a text, with a line end after each.
    let end = r#"{"kind":"literal","text":"\n"}"#;
    let payload = format!(r#"{{"schema":"resolved_text@1","runs":[{},{end}]}}"#, runs.join(&format!(",{end},")));
    let in_text = shown(&lay(&report(&[&[block("b", "text", &payload)]])).pages[0]);
    assert_eq!(in_text, [&expected[..], &notes].concat());
    // In the rows of a table.
    let rows: Vec<String> = runs.iter().map(|r| format!("[{r}]")).collect();
    let payload = format!(r#"{{"schema":"resolved_table@1","header":["V"],"rows":[{}]}}"#, rows.join(","));
    let in_table = shown(&lay(&report(&[&[block("b", "table", &payload)]])).pages[0]);
    assert_eq!(in_table, [&["V"], &expected[..], &notes].concat());
}

/// After `[z]` comes `[aa]`. Notes that would fill the pages come once, after the table.
#[test]
fn many_notes_come_after_the_table() {
    let cell = |i: i32| format!(r#"[{{"kind":"value","value":{}}}]"#, value("1", "mm", &[], &[&format!("L{i}")]));
    let payload = |n| {
        let rows: Vec<String> = (0..n).map(cell).collect();
        format!(r#"{{"schema":"resolved_table@1","header":["V"],"rows":[{}]}}"#, rows.join(","))
    };
    let layout = lay(&report(&[&[block("b", "table", &payload(730))]]));
    let texts: Vec<String> = layout.pages.iter().flat_map(shown).collect();
    let notes: Vec<&String> = texts.iter().filter(|t| t.starts_with('[')).collect();
    assert_eq!(notes.len(), 730);
    for (i, note) in [(0, "[a] L0"), (25, "[z] L25"), (26, "[aa] L26"), (701, "[zz] L701"), (702, "[aaa] L702")] {
        assert_eq!(notes[i], note);
    }
    assert!(texts[texts.len() - 730..].iter().all(|t| t.starts_with('[')));
    // So do those that take more than a quarter of the page.
    for (n, times) in [(20, 2), (21, 1)] {
        let rows: Vec<String> = (0..100).map(|i| cell(i % n)).collect();
        let payload = format!(r#"{{"schema":"resolved_table@1","header":["V"],"rows":[{}]}}"#, rows.join(","));
        let layout = lay(&report(&[&[block("b", "table", &payload)]]));
        assert!(layout.pages.len() >= 2);
        let count = layout.pages.iter().flat_map(shown).filter(|t| t == "[a] L0").count();
        assert_eq!(count, if times == 1 { 1 } else { layout.pages.len() }, "{n}");
    }
    // A few are on every page. What comes after the table has the whole page again.
    let rows: Vec<String> = (0..200).map(|i| cell(i % 3)).collect();
    let payload = format!(r#"{{"schema":"resolved_table@1","header":["V"],"rows":[{}]}}"#, rows.join(","));
    let layout = lay(&report(&[&[block("b", "table", &payload), words("w", &"after\\n".repeat(150))]]));
    let of_table = layout.pages.iter().filter(|p| p.boxes[0].block == "b");
    assert_eq!(of_table.clone().count(), 4);
    for page in of_table {
        assert_eq!(shown(page).iter().filter(|t| t.starts_with('[')).count(), 3);
    }
    let full = layout.pages[4].boxes[0].rect;
    assert!(full.y == 20_000 && full.y + full.height > 277_000 - 4_800, "{full:?}");
}

/// Two characteristics of one name are told apart by their IDs, and a stage without a result says so.
#[test]
fn rows_and_stages_can_be_told_apart() {
    let row = |name: &str, id: &str, cells: &str| {
        format!(r#"{{"name":"{name}","characteristic_id":"{id}","nominal":null,"cells":[{cells}]}}"#)
    };
    let stages = |rows: &[String]| {
        format!(r#"{{"schema":"resolved_table@1","stages":["s1","s2"],"rows":[{}]}}"#, rows.join(","))
    };
    let none = |id: &str| format!(r#"{{"stage_id":"{id}","status":"no result"}}"#);
    let both = format!("{},{}", none("s1"), none("s2"));
    let rows = [row("A", "id-1", &both), row("B", "id-2", &both), row("A", "id-3", &both)];
    let texts = shown(&lay(&report(&[&[block("t", "table", &stages(&rows))]])).pages[0]);
    for (text, times) in [("id-1", 1), ("id-2", 0), ("id-3", 1), ("no result", 6), ("Stage 2", 1), ("s2", 1)] {
        assert_eq!(texts.iter().filter(|t| *t == text).count(), times, "{text}");
    }
    let reason = |cells: String| match laid(
        &report(&[&[block("t", "table", &stages(&[row("A", "i", &cells)]))]]),
        &Setup::default(),
    ) {
        Err(LayoutError::UnsupportedBlock { reason, .. }) => reason,
        other => panic!("{other:?}"),
    };
    assert_eq!(reason(format!("{},{}", none("s2"), none("s1"))), "a cell of another stage than its column");
    assert_eq!(reason(none("s1")), "a row with another number of stages");
    let hidden = both.replacen(r#""status""#, r#""decision":{"text":"does not conform"},"status""#, 1);
    assert_eq!(reason(hidden), "a stage with a status and a result");
}

/// What cannot be shown is refused, with the block that is to blame.
#[test]
fn refusals_name_the_block() {
    let code = |report: &str, setup: &Setup| {
        let e = laid(report, setup).unwrap_err();
        assert!(e.to_string().starts_with(e.code()), "{e}");
        e.to_string()
    };
    let default = Setup::default();
    let of = |b: String| code(&report(&[&[words("ok", "x"), b]]), &default);
    assert_eq!(of(block("c", "chart", "{}")), "report.unsupported_block{c}: no layout for this kind");
    let number = r#"{"schema":"resolved_text@1","runs":[{"kind":"page_placeholder","field":"page_number"}]}"#;
    assert_eq!(
        of(block("n", "text", number)),
        "report.unsupported_block{n}: a page number outside of a header or footer"
    );
    let in_frame = words("f", "x").replace(r#""frame":null"#, r#""frame":{"x":"0"}"#);
    assert_eq!(of(in_frame), "report.unsupported_block{f}: invalid designer frame");
    let long = words("l", &"x".repeat(1024 * 1024 + 1));
    assert_eq!(of(long), "report.unsupported_block{l}: text longer than MAX_TEXT_BYTES");
    assert!(of(table("t", &["A", "B"], &[vec!["1".into()]])).starts_with("report.unsupported_block{t}: a row with"));
    let tall = table("t", &[&"a ".repeat(40_000)], &[]);
    assert_eq!(of(tall), "report.unsupported_block{t}: a header higher than the page");
    // Below that there is room for at least one line of each row.
    for lines in 60..80 {
        let titles = vec!["a"; lines].join("\\n");
        match laid(&report(&[&[table("t", &[&titles], &[vec!["x\\nx".into()]])]]), &default) {
            Ok(layout) => assert_eq!(layout.pages.iter().flat_map(shown).filter(|t| t == "x").count(), 2),
            Err(e) => assert!(lines > 65 && matches!(e, LayoutError::UnsupportedBlock { .. }), "{lines} {e}"),
        }
    }
    assert_eq!(code(&report(&[]), &default), "report.resolved_invalid{no pages}");
    assert_eq!(code(&report(&[&[]]).replace("report@1", "report@2"), &default), "report.resolved_invalid{schema}");
    let other = report(&[&[]]).replace(r#""schema_version":"1""#, r#""schema_version":"2""#);
    assert_eq!(code(&other, &default), "report.resolved_invalid{schema_version}");
    let page = |change: fn(&mut PageSetup)| {
        let mut setup = Setup::default();
        change(&mut setup.default);
        code(&report(&[&[]]), &setup)
    };
    assert_eq!(page(|p| p.left = 17_001), "report.layout_invalid{body_width, less than 20 mm}");
    assert_eq!(page(|p| p.header = 23_701), "report.layout_invalid{body_height, less than 20 mm}");
    assert!(page(|p| p.top = -1).starts_with("report.layout_invalid{page, "));
    assert_eq!(laid(&report(&[&[]]), &default).unwrap().pages.len(), 1);

    let empty: Vec<&[String]> = vec![&[]; MAX_PAGES];
    assert_eq!(laid(&report(&empty), &default).unwrap().pages.len(), MAX_PAGES);
    assert_eq!(code(&report(&[&empty[..], &[&[]]].concat()), &default), "report.too_many_pages{5000}");
    let lines = words("w", &"x\\n".repeat(53 * MAX_PAGES));
    assert_eq!(code(&report(&[&[lines]]), &default), "report.too_many_pages{5000}");
}

/// A character that no font has gives one warning, however often it is there.
#[test]
fn a_missing_character_is_reported_once() {
    let layout = lay(&report(&[&[words("a", "\u{4e2d} \u{4e2d}"), words("b", "\u{4e2d}")]]));
    let codes: Vec<_> = layout.warnings.iter().map(|w| format!("{} {w:?}", w.code())).collect();
    assert_eq!(codes, ["report.glyph_missing GlyphMissing { block: \"a\", code_point: 20013 }"]);
    let bytes = String::from_utf8(layout.to_canonical_bytes().unwrap()).unwrap();
    let warning = r#""warnings":[{"block":"a","code":"report.glyph_missing","detail":"U+4E2D"}]}"#;
    assert!(bytes.ends_with(warning), "{bytes}");
}

/// A table by stage: for each characteristic its name and, for each stage, the measured digits.
fn by_stage(stages: usize, names: &[&str], digits: impl Fn(usize, usize) -> String, more: &str) -> String {
    let null = r#""deviation":null,"uncertainty":null"#;
    let outcome = r#""decision":{"labels":["provisional"],"rule":null,"text":"nonconforms"}"#;
    let row = |(i, name): (usize, &&str)| {
        let cell = |s: usize| {
            let measured = value(&digits(i, s), "mm", &[], &["claimed"]);
            format!(r#"{{"stage_id":"s{s}","measured":{measured},{null},{outcome}}}"#)
        };
        let cells: Vec<String> = (0..stages).map(cell).collect();
        let nominal = value("12.000", "mm", &[], &[]);
        let cells = cells.join(",");
        format!(r#"{{"name":"{name}","characteristic_id":"id{i}","nominal":{nominal},"cells":[{cells}]}}"#)
    };
    let rows: Vec<String> = names.iter().enumerate().map(row).collect();
    let ids: Vec<String> = (0..stages).map(|s| format!("\"s{s}\"")).collect();
    let (ids, rows) = (ids.join(","), rows.join(","));
    format!(r#"{{"schema":"resolved_table@1",{more}"stages":[{ids}],"rows":[{rows}]}}"#)
}

/// REQ-011: a value keeps its digits on one line, however long the names next to it are and however narrow
/// the page is, or the table is refused. Nothing touches or leaves the page. Of the widths, 105 mm is that of A6,
/// 148 mm that of A5 and 210 mm that of A4. A page of 100 mm had such a table when the unit of a value could still stand
/// on a line of its own.
#[test]
fn digits_are_never_torn_apart() {
    let (mut shown_, mut refused) = (0, 0);
    for length in [1, 30, 120, 200, 300, 1_000, 5_000] {
        let name = "N".repeat(length);
        let table = by_stage(2, &[&name, "Pin"], |i, s| format!("-12.34{i}{s}"), "");
        let report = report(&[&[block("t", "table", &table)]]);
        for width in [7_000, 8_000, 10_000, 10_500, 14_000, 14_800, 21_000] {
            let mut setup = Setup::default();
            setup.default.width = width;
            match laid(&report, &setup) {
                Ok(layout) => {
                    sound(&layout, &setup.default);
                    let texts: Vec<String> = layout.pages.iter().flat_map(shown).collect();
                    for digits in ["-12.3400", "-12.3401", "-12.3410", "-12.3411"] {
                        let lines = texts.iter().filter(|t| t.split(' ').next() == Some(digits));
                        assert_eq!(lines.count(), 1, "{length} {width} {digits}");
                    }
                    assert_eq!(texts.iter().filter(|t| t.starts_with("nonconforms")).count(), 4);
                    shown_ += 1;
                }
                Err(e) => {
                    // On a page of 100 mm the unit of a value would have to stand on a line of its own.
                    assert!(width < 14_000, "{length} {width}");
                    let e = e.to_string();
                    let start =
                        "report.unsupported_block{t}: columns that are too wide for the page; the widest value is \"";
                    assert!(e.starts_with(start) && e.contains("in the column \"Stage 1 s0\" of \"N"), "{e}");
                    refused += 1;
                }
            }
        }
    }
    assert!(shown_ >= 21 && refused > 0, "{shown_} {refused}");

    // In a text a value goes to the next line as a whole, also after a word that it touches.
    let long = format!("-1.{}", "5".repeat(80));
    let run = |v: &str| format!(r#"{{"kind":"value","value":{}}}"#, value(v, "mm", &[], &[]));
    let literal = format!(r#"{{"kind":"literal","text":"{}"}}"#, "x".repeat(60));
    let text = |runs: &str| block("b", "text", &format!(r#"{{"schema":"resolved_text@1","runs":[{runs}]}}"#));
    let texts = shown(&lay(&report(&[&[text(&format!("{literal},{}", run(&long)))]])).pages[0]);
    assert_eq!(texts, ["x".repeat(60), format!("{long} mm")]);
    // So does one after several lines of the author.
    for lines in [2, 30] {
        let literal = format!(r#"{{"kind":"literal","text":"{}{}"}}"#, "a\\n".repeat(lines), "x".repeat(60));
        let texts = shown(&lay(&report(&[&[text(&format!("{literal},{}", run(&long)))]])).pages[0]);
        assert_eq!(texts[lines..], ["x".repeat(60), format!("{long} mm")]);
    }
    let e = laid(&report(&[&[text(&run(&"5".repeat(400)))]]), &Setup::default()).unwrap_err();
    assert_eq!(
        e.to_string(),
        "report.unsupported_block{b}: \"5555555555555555555555555555555555555555\u{2026}\" is wider than its line"
    );
}

/// REQ-003: a page that starts within the rows of a characteristic says again which one it is.
#[test]
fn every_result_has_its_characteristic_on_the_same_page() {
    let mut torn = 0;
    let tall = vec!["tall"; 66].join("\\n");
    for names in [["Bore", "Pin"], [tall.as_str(), "Pin"]] {
        let report = report(&[&[block("t", "table", &by_stage(1, &names, |i, _| format!("{i}.5"), ""))]]);
        for height in (6_300..9_000).step_by(50).chain([29_700]) {
            let mut setup = Setup::default();
            setup.default.height = height;
            let layout = laid(&report, &setup).unwrap();
            sound(&layout, &setup.default);
            for page in &layout.pages {
                let texts = texts(page);
                let first = texts.iter().find(|t| t.0 > 21_000 && RESULTS.contains(&t.2.as_str()));
                if let Some((_, y, result)) = first {
                    // On the line of the first result of the page, or the long name ends above it.
                    let beside = |t: &&(i64, i64, String)| t.1 == *y || t.1 < *y && names[0] != "Bore";
                    let name = texts.iter().filter(beside).find(|t| ["Bore", "Pin", "tall", "id0"].contains(&&*t.2));
                    assert!(name.is_some_and(|n| n.0 == 21_000), "{height}");
                    assert!(texts.iter().filter(beside).any(|t| t.2 == "12.000 mm"), "{height}");
                    torn += i32::from(result != "Measured");
                }
            }
            let shown: Vec<String> = layout.pages.iter().flat_map(shown).collect();
            assert_eq!(shown.iter().filter(|t| t.starts_with("nonconforms")).count(), 2);
            assert!(names[0] == "Bore" || shown.iter().filter(|t| *t == "tall").count() >= 66);
        }
    }
    assert!(torn > 10, "{torn}");
}

const RESULTS: [&str; 4] = ["Measured", "Deviation", "Uncertainty", "Decision"];

/// REQ-004: a table by stage whose stages do not fit repeats the name, the nominal and the name of the
/// result in front of each group of stages.
#[test]
fn every_group_of_stages_names_its_rows() {
    let layout = lay(&report(&[&[block("t", "table", &by_stage(9, &["Bore", "Pin"], |i, s| format!("{i}.{s}"), ""))]]));
    let texts: Vec<(i64, i64, String)> = layout.pages.iter().flat_map(texts).collect();
    let groups = texts.iter().filter(|t| t.2 == "Result").count();
    assert!(groups > 1);
    for (text, times) in [("Bore", 1), ("12.000 mm", 2), ("Measured", 2), ("Decision", 2)] {
        assert_eq!(texts.iter().filter(|t| t.2 == text).count(), times * groups, "{text}");
    }
    for stage in 0..9 {
        // The column of each value is under the title of its stage.
        let title = texts.iter().position(|t| t.2 == format!("Stage {}", stage + 1)).unwrap();
        for digits in [format!("0.{stage} mm [a]"), format!("1.{stage} mm [a]")] {
            let of_value = texts[title..].iter().find(|t| t.2 == digits).unwrap();
            assert_eq!(of_value.0, texts[title].0, "{digits}");
        }
    }
}

/// Names that look the same, or like nothing, have their ID with them.
#[test]
fn names_that_look_the_same_have_their_id() {
    let ids = |names: &[&str]| {
        let layout = lay(&report(&[&[block("t", "table", &by_stage(1, names, |_, _| "1".into(), ""))]]));
        let texts: Vec<String> = layout.pages.iter().flat_map(shown).collect();
        (0..names.len()).map(|i| texts.iter().any(|t| *t == format!("id{i}"))).collect::<Vec<_>>()
    };
    assert_eq!(ids(&["A", "B 2", "\u{d8}12 \u{b1}0.1", "A", "Pin"]), [true, false, false, true, false]);
    for name in ["", " ", "A ", " A", "A  B", "A\u{a0}", "A\u{200b}", "\u{4e2d}", "\u{391}", "A\u{ad}B", "A\\nB"] {
        let shown = ids(&["A", name]);
        assert_eq!(shown, [false, true], "{name:?}");
    }
    // The fonts have every character of a name that has no ID.
    let plain: String = ('!'..='~').chain('\u{a1}'..='\u{ac}').chain('\u{ae}'..='\u{ff}').collect();
    assert_eq!(lay(&report(&[&[words("w", &plain.replace('\\', "\\\\").replace('"', "\\\""))]])).warnings, []);
}

/// The wire words of `fid_report::blocks::table::ColumnSource`, which this crate does not depend on.
fn fid_report_columns() -> Vec<&'static str> {
    let source = include_str!("../../fid-report/src/blocks/table.rs");
    let (source, _) = source.split_once("pub fn parse(s: &str) -> Option<ColumnSource>").unwrap();
    let words = source.lines().filter_map(|l| l.trim().strip_prefix("ColumnSource::")?.split_once(" => \""));
    let words: Vec<&str> = words.filter_map(|(_, word)| word.strip_suffix("\",")).collect();
    assert_eq!(words.len(), 16);
    words
}

/// A column of the template that the report does not have is named, or the table is refused.
#[test]
fn columns_that_are_not_there_are_named() {
    let of = |keys: &[&str]| {
        let columns: Vec<String> = keys.iter().map(|k| format!(r#"{{"key":"{k}","title":"T {k}"}}"#)).collect();
        let more = format!(r#""columns":[{}],"#, columns.join(","));
        let table = by_stage(1, &["Bore"], |_, _| "1".into(), &more);
        laid(&report(&[&[block("t", "table", &table)]]), &Setup::default())
    };
    let layout = of(&["char_id", "nominal", "limits", "measured", "deviation", "uncertainty", "decision"]).unwrap();
    sound(&layout, &PageSetup::default());
    let note = r#"This report does not have the column "T limits"."#;
    assert_eq!(shown(&layout.pages[0]).last().unwrap(), note);
    let warnings: Vec<_> = layout.warnings.iter().map(|w| format!("{} {w:?}", w.code())).collect();
    assert_eq!(warnings, [r#"report.column_absent ColumnAbsent { block: "t", column: "limits" }"#]);
    let e = of(&["outcome", "count"]).unwrap_err();
    assert_eq!(e.to_string(), "report.unsupported_block{t}: a column that the report does not have");
    assert_eq!(of(&["char_id", "measured"]).unwrap().warnings, []);
    // The words that a template can have: none is refused, and the ID is shown if it is asked for.
    for column in fid_report_columns() {
        let layout = of(&[column]).unwrap();
        let absent = ["lower_limit", "upper_limit", "type", "evaluation_basis", "source_label", "run", "tag"];
        assert_eq!(layout.warnings.len(), usize::from(absent.contains(&column)), "{column}");
        assert_eq!(shown(&layout.pages[0]).contains(&"id0".to_owned()), column == "id", "{column}");
    }
}

/// The limits stand below the nominal value, if the report has them.
#[test]
fn limits_are_shown() {
    let value = |text: &str, marker: &str| {
        let marker = if marker.is_empty() { String::new() } else { format!(r#"{{"key":"m","text":"{marker}"}}"#) };
        format!(r#"{{"canonical":"{text}","display":"{text}","labels":[],"markers":[{marker}],"unit":"mm"}}"#)
    };
    let row = |limits: &str| {
        let cells = r#"{"stage_id":"s1","status":"no result"}"#;
        format!(r#"{{"name":"A","characteristic_id":"i"{limits},"nominal":{},"cells":[{cells}]}}"#, value("10", ""))
    };
    let of = |rows: &[String]| {
        let columns = r#"[{"key":"limits","title":"Limits"},{"key":"upper_limit","title":"Most"}]"#;
        let table = format!(
            r#"{{"schema":"resolved_table@1","columns":{columns},"stages":["s1"],"rows":[{}]}}"#,
            rows.join(",")
        );
        laid(&report(&[&[block("t", "table", &table)]]), &Setup::default())
    };
    let sides = |lower: &str, upper: &str| format!(r#","limits":{{"lower":{lower},"upper":{upper}}}"#);
    let both = sides(&value("9.985", ""), &value("10.015", "rounded"));
    let layout = of(&[row(&both)]).unwrap();
    let texts = shown(&layout.pages[0]);
    assert_eq!(layout.warnings, []);
    let wanted = ["Nominal and limits", "10 mm", "min 9.985 mm", "max 10.015 mm (rounded)"];
    for text in wanted {
        assert_eq!(texts.iter().filter(|t| *t == text).count(), 1, "{text} {texts:?}");
    }
    let one = shown(&of(&[row(&sides("null", &value("1", "")))]).unwrap().pages[0]);
    assert!(one.contains(&"max 1 mm".to_owned()) && !one.iter().any(|t| t.starts_with("min")));
    let none = of(&[row(r#","limits":null"#)]).unwrap();
    assert!(none.warnings.is_empty() && !shown(&none.pages[0]).iter().any(|t| t.starts_with("max")));
    // Reports made before they had limits say so, and no report has them in some rows only.
    assert_eq!(of(&[row("")]).unwrap().warnings.len(), 2);
    for rows in [[row(&both), row("")], [row(""), row(&both)]] {
        assert_eq!(of(&rows).unwrap_err().to_string(), "report.unsupported_block{t}: a member is missing");
    }
}

/// Both limits stay in the table, whichever rows of results it leaves out because all of them say the same.
#[test]
fn a_limit_does_not_go_with_a_row_that_is_left_out() {
    let of = |uncertainty: [&str; 2], decision: [&str; 2]| {
        let row = |i: usize| {
            let uncertainty = format!(r#"{{"kind":"uncertainty_{}","text":"{}"}}"#, uncertainty[i], uncertainty[i]);
            let decision = format!(r#"{{"labels":[],"outcome":"NOT_DECIDABLE","rule":null,"text":"{}"}}"#, decision[i]);
            let cells = format!(
                r#"{{"stage_id":"s","measured":{},"deviation":null,"uncertainty":{uncertainty},"decision":{decision}}}"#,
                value("1", "mm", &[], &[])
            );
            let [nominal, lower, upper] = ["10", "9", "11"].map(|n| value(n, "mm", &[], &[]));
            let limits = format!(r#"{{"lower":{lower},"upper":{upper}}}"#);
            format!(
                r#"{{"name":"A{i}","characteristic_id":"i{i}","limits":{limits},"nominal":{nominal},"cells":[{cells}]}}"#
            )
        };
        let rows = [row(0), row(1)].join(",");
        let table = format!(r#"{{"schema":"resolved_table@1","stages":["s"],"rows":[{rows}]}}"#);
        shown(&laid(&report(&[&[block("t", "table", &table)]]), &Setup::default()).unwrap().pages[0]).join(" | ")
    };
    for uncertainty in [["not_evaluated"; 2], ["not_evaluated", "class"]] {
        for decision in [["one"; 2], ["one", "other"]] {
            let texts = of(uncertainty, decision);
            for limit in ["10 mm", "min 9 mm", "max 11 mm"] {
                assert_eq!(texts.matches(limit).count(), 2, "{limit}: {texts}");
            }
        }
    }
}

/// Tables with notes, groups of columns and a heading, at many places of the page: nothing is below the
/// margin, and no heading stands alone.
#[test]
fn a_table_can_start_anywhere() {
    let heading = block("h", "text", r#"{"schema":"resolved_text@1","key":"a.heading","text":"Heading"}"#);
    let titles: Vec<String> = (0..12).map(|i| format!("T{i}")).collect();
    let cell = |label: &str| format!(r#"{{"kind":"value","value":{}}}"#, value("1234567.125", "mm", &[], &[label]));
    for (rows, labels) in [(5, 1), (3, 8), (2, 18)] {
        let row = |r: i32| {
            let cells: Vec<String> = (0..12).map(|c| cell(&format!("label {}", (r * 12 + c) % labels))).collect();
            format!("[{}]", cells.join(","))
        };
        let rows: Vec<String> = (0..rows).map(row).collect();
        let (titles, rows) = (format!("\"{}\"", titles.join("\",\"")), rows.join(","));
        let payload = format!(r#"{{"schema":"resolved_table@1","header":[{titles}],"rows":[{rows}]}}"#);
        for lines in 1..54 {
            let before = words("w", &vec!["x"; lines].join("\\n"));
            let blocks = [before, heading.clone(), heading.clone(), block("t", "table", &payload)];
            for page in &lay(&report(&[&blocks])).pages {
                let texts = shown(page);
                let headings = texts.iter().filter(|t| *t == "Heading").count();
                assert!(headings == 0 || headings == 2 && texts.iter().any(|t| t.starts_with("1234567")), "{lines}");
            }
        }
    }
}

/// A table of facts has no titles, and no empty row in their place.
#[test]
fn a_table_without_titles_starts_with_its_first_row() {
    let rows = [vec!["Signed".to_owned(), "No".to_owned()]];
    let height = |titles: &[&str]| placed(&lay(&report(&[&[table("t", titles, &rows)]])).pages[0], "t").rect.height;
    let (without, with) = (height(&["", ""]), height(&["Fact", "Value"]));
    assert!(without > 0 && with - without > 3_000, "{without} {with}");
}

/// Each kind of uncertainty is shown, and what is unknown is refused.
#[test]
fn every_kind_of_cell_is_shown_or_refused() {
    let of = |uncertainty: &str| {
        let cells = format!(
            r#"{{"stage_id":"s","measured":{},"deviation":null,"uncertainty":{uncertainty},"decision":null}}"#,
            value("1", "mm", &[], &[])
        );
        let row = format!(r#"{{"name":"A","characteristic_id":"id","nominal":null,"cells":[{cells}]}}"#);
        let table = format!(r#"{{"schema":"resolved_table@1","stages":["s"],"rows":[{row}]}}"#);
        laid(&report(&[&[block("t", "table", &table)]]), &Setup::default()).map(|l| shown(&l.pages[0]))
    };
    let shown_with = |kind: &str, text: &str| of(&format!(r#"{{"kind":"{kind}","text":"{text}"}}"#)).unwrap();
    assert!(shown_with("uncertainty_not_evaluated", "not evaluated")
        .contains(&"Uncertainty of every value: not evaluated.".to_owned()));
    assert!(shown_with("uncertainty_class", "UEC-3").contains(&"UEC-3".to_owned()));
    for unknown in [r#"{"kind":"new","text":"x"}"#, r#"{"text":"x"}"#, r#""x""#, r#"{"kind":"uncertainty"}"#] {
        assert!(matches!(of(unknown), Err(LayoutError::UnsupportedBlock { .. })), "{unknown}");
    }
    let refused = |payload: &str| match laid(&report(&[&[block("t", "table", payload)]]), &Setup::default()) {
        Err(LayoutError::UnsupportedBlock { reason, .. }) => reason,
        other => panic!("{other:?}"),
    };
    let item = r#"{"schema":"resolved_table@1","stages":[],"rows":[{"item_kind":"run","name":"A"}]}"#;
    assert_eq!(refused(item), "rows of stages, runs or elements are not supported");
    assert_eq!(refused("{}"), "a table without a repeated row is not supported");
    assert_eq!(refused(r#"{"schema":"resolved_table@2"}"#), "no layout for this kind");
}

/// The labels of a value in a footer are explained in it.
#[test]
fn a_footer_has_its_notes() {
    let run = format!(r#"{{"kind":"value","value":{}}}"#, value("1", "mm", &[], &["claimed"]));
    let payload = format!(r#"{{"schema":"resolved_text@1","runs":[{run}]}}"#);
    let layout = lay(&report(&[&[block("f", "footer", &payload), words("w", "x")]]));
    assert_eq!(shown(&layout.pages[0]), ["x", "1 mm [a]", "[a] claimed"]);
}

/// Many spaces take pages like other characters, so a report of nothing else has an end.
#[test]
fn spaces_have_an_end() {
    let name = format!("A{}B", " ".repeat(20_000));
    let layout = lay(&report(&[&[block("t", "table", &by_stage(1, &[&name], |_, _| "1".into(), ""))]]));
    assert!((2..40).contains(&layout.pages.len()), "{}", layout.pages.len());
}

/// A row with several lines goes to the next page as a whole, also if its characteristic does not fit on one.
#[test]
fn a_row_that_fits_on_a_page_is_not_split() {
    let words = vec!["word"; 60].join(" ");
    let missing = format!(r#""uncertainty":{{"kind":"missing","text":"{words}"}}"#);
    let tall = vec!["tall"; 40].join("\\n");
    let table = by_stage(1, &[&tall], |_, _| "1".into(), "").replace(r#""uncertainty":null"#, &missing);
    let report = report(&[&[block("t", "table", &table)]]);
    let mut seen = 0;
    for height in (12_000..18_000).step_by(90) {
        let mut setup = Setup::default();
        setup.default.height = height;
        let layout = laid(&report, &setup).unwrap();
        sound(&layout, &setup.default);
        let on = layout.pages.iter().map(|p| shown(p).iter().filter(|t| t.starts_with("word")).count());
        let on: Vec<usize> = on.filter(|n| *n > 0).collect();
        assert_eq!(on.len(), 1, "{height} {on:?}");
        seen += 1;
    }
    assert!(seen > 60);
}

/// At every place of the page: a heading is followed by the text it belongs to, the titles of an empty table
/// fit, and notes are only on the pages of their table.
#[test]
fn the_end_of_a_page_is_in_order() {
    let heading = block("h", "text", r#"{"schema":"resolved_text@1","key":"a.heading","text":"Heading"}"#);
    let empty = block("e", "table", r#"{"schema":"resolved_table@1","header":["Empty","B"],"rows":[]}"#);
    let full = block("t", "table", &by_stage(1, &["Bore", "Pin"], |i, _| format!("{i}.5"), ""));
    for lines in 1..60 {
        let before = || words("w", &vec!["x"; lines].join("\\n"));
        for page in &lay(&report(&[&[before(), heading.clone(), words("v", "after")]])).pages {
            let texts = shown(page);
            assert_eq!(texts.contains(&"Heading".to_owned()), texts.contains(&"after".to_owned()), "{lines}");
        }
        let pages = lay(&report(&[&[before(), empty.clone()]])).pages;
        assert_eq!(pages.iter().flat_map(shown).filter(|t| t == "Empty").count(), 1);
        for page in &lay(&report(&[&[before(), full.clone()]])).pages {
            let texts = shown(page);
            assert_eq!(texts.iter().any(|t| t.starts_with("[a]")), texts.contains(&"Result".to_owned()), "{lines}");
        }
    }
}

/// REQ-011 for a table of rows: next to long texts a value keeps its digits on one line.
#[test]
fn values_of_plain_tables_are_never_torn_apart() {
    let text = |n: usize| format!(r#"{{"kind":"text","text":"{}"}}"#, "N".repeat(n));
    let number = |v: &str| format!(r#"{{"kind":"value","value":{}}}"#, value(v, "mm", &[], &[]));
    for length in [1, 100, 1_000] {
        for (columns, width) in [(2, 8_500), (4, 10_000), (4, 21_000)] {
            let cells: Vec<String> =
                (0..columns).flat_map(|c| [text(length), number(&format!("-123456789.12345{c}"))]).collect();
            let titles: Vec<String> = (0..2 * columns).map(|c| format!("\"T{c}\"")).collect();
            let (titles, cells) = (titles.join(","), cells.join(","));
            let payload = format!(r#"{{"schema":"resolved_table@1","header":[{titles}],"rows":[[{cells}]]}}"#);
            let mut setup = Setup::default();
            setup.default.width = width;
            let layout = laid(&report(&[&[block("t", "table", &payload)]]), &setup).unwrap();
            sound(&layout, &setup.default);
            let texts: Vec<String> = layout.pages.iter().flat_map(shown).collect();
            for c in 0..columns {
                // The unit may be on the next line.
                let digits = format!("-123456789.12345{c}");
                assert!(texts.iter().any(|t| t.split(' ').next() == Some(&digits)), "{length} {width} {texts:?}");
            }
        }
    }
}

/// The room for a footer is that of the widest page number, so the body never runs into it.
#[test]
fn wide_page_numbers_have_room() {
    let many = words("w", &vec!["x"; 600].join("\\n"));
    let mut heights = std::collections::BTreeSet::new();
    for length in 110..150 {
        let literal = format!(r#"{{"kind":"literal","text":"{}"}}"#, "n".repeat(length));
        let runs = format!(
            r#"{literal},{{"kind":"page_placeholder","field":"page_number"}},{{"kind":"literal","text":"/"}},{{"kind":"page_placeholder","field":"page_count"}}"#
        );
        let footer = block("f", "footer", &format!(r#"{{"schema":"resolved_text@1","runs":[{runs}]}}"#));
        let layout = lay(&report(&[&[footer, many.clone()]]));
        assert!(layout.pages.len() > 9);
        for page in &layout.pages {
            heights.insert(page.boxes.iter().find(|b| b.block == "f").unwrap().rect.height);
        }
    }
    assert_eq!(heights.len(), 2, "{heights:?}");
}

/// A heading stays with a table whose first row or first characteristic is higher than what is left of a page,
/// or than a page.
#[test]
fn a_heading_stays_with_a_table_of_tall_rows() {
    let heading = block("h", "text", r#"{"schema":"resolved_text@1","key":"a.heading","text":"Heading"}"#);
    for height in [2, 30, 64, 66, 68, 70, 150] {
        let tall = vec!["tall"; height].join("\\n");
        let plain =
            format!(r#"{{"schema":"resolved_table@1","header":["T"],"rows":[[{{"kind":"text","text":"{tall}"}}]]}}"#);
        for (table, first) in [(plain, "T"), (by_stage(1, &[&tall], |_, _| "1".into(), ""), "Characteristic")] {
            for lines in 0..60 {
                let before = words("w", &vec!["x"; lines + 1].join("\\n"));
                let layout = lay(&report(&[&[before, heading.clone(), block("t", "table", &table)]]));
                for page in &layout.pages {
                    let texts = shown(page);
                    if let Some(at) = texts.iter().position(|t| t == "Heading") {
                        assert!(texts[at..].iter().any(|t| t == first), "{height} {lines}");
                        assert!(texts[at..].iter().any(|t| t == "tall"), "{height} {lines}");
                    }
                }
                let count = layout.pages.iter().flat_map(shown).filter(|t| t == "tall").count();
                assert!(count >= height, "{height} {lines} {count}");
            }
        }
    }
}

/// Titles and notes that come again on every page count as well: a small file cannot ask for endless text.
#[test]
fn repeated_text_has_an_end() {
    let mut setup = Setup::default();
    (setup.default.width, setup.default.height) = (84_100, 118_900);
    let title = "n".repeat(120_000);
    let cell = format!(r#"[{{"kind":"text","text":"{}"}}]"#, vec!["x"; 60].join("\\n"));
    let rows = vec![cell; 1_000].join(",");
    let table = format!(r#"{{"schema":"resolved_table@1","header":["{title}"],"rows":[{rows}]}}"#);
    let e = laid(&report(&[&[block("t", "table", &table)]]), &setup).unwrap_err();
    assert_eq!(e.to_string(), "report.unsupported_block{t}: more text than a report may have");
}

/// A row that is higher than a page starts where there is room for a line of it, and the rows after it are not
/// torn apart.
#[test]
fn a_row_higher_than_a_page_starts_at_once() {
    let heading = block("h", "text", r#"{"schema":"resolved_text@1","key":"a.heading","text":"Heading"}"#);
    let row = |word: &str, n: usize| format!(r#"[{{"kind":"text","text":"{}"}}]"#, vec![word; n].join("\\n"));
    for before in 1..60 {
        for tall in [70, 80, 90, 100] {
            let rows = format!("{},{}", row("tall", tall), row("next", 20));
            let table = format!(r#"{{"schema":"resolved_table@1","header":["T"],"rows":[{rows}]}}"#);
            let table = block("t", "table", &table);
            let words = words("w", &vec!["x"; before].join("\\n"));
            for blocks in [vec![words.clone(), table.clone()], vec![words, heading.clone(), table]] {
                let layout = lay(&report(&[&blocks]));
                let on = |word: &str| -> Vec<usize> {
                    layout.pages.iter().map(|p| shown(p).iter().filter(|t| *t == word).count()).collect()
                };
                assert!(on("tall")[0] > 0 || before > 45, "{before} {:?}", on("tall"));
                assert_eq!(on("next").iter().filter(|n| **n > 0).count(), 1, "{before} {:?}", on("next"));
            }
        }
    }
}

/// A form: a bar with its heading, a box around every cell, and cells that look as they say.
fn form(look: &str, rows: &str) -> String {
    let payload = format!(
        r#"{{"schema":"resolved_table@1","header":["","Value"],"rows":{rows},"form_look":{look},"none":"nothing"}}"#
    );
    block("f", "table", &payload)
}

#[test]
fn a_form_has_boxes_and_marks() {
    const LOOK: &str = r#"{"band":"Part","widths":["40","60"]}"#;
    const ROWS: &str = r#"[[{"kind":"text","text":"Name","look":"label"},{"kind":"text","text":"not given","look":"faint"}],
        [{"kind":"text","text":"Size","look":"label"},{"kind":"text","text":"8.031 mm","look":"marked"}]]"#;
    let layout = lay(&report(&[&[form(LOOK, ROWS)]]));
    assert_eq!(shown(&layout.pages[0]), ["Part", "Value", "Name", "not given", "Size", "8.031 mm"]);
    let fonts = FontSet::bundled().unwrap();
    let strong = fonts.default_style(DefaultStyle::Strong).unwrap().clone();
    let mut tone = Tone::Black;
    let (mut grounds, mut toned, mut upright) = (vec![], vec![], std::collections::BTreeSet::new());
    for item in layout.pages[0].boxes.iter().flat_map(|b| &b.items) {
        match item {
            Item::Tone(t) => tone = *t,
            Item::Rule(rect) if tone == Tone::Light => grounds.push((rect.x - BODY.x, rect.width)),
            Item::Rule(rect) if rect.height > rect.width => drop(upright.insert(rect.x - BODY.x)),
            Item::Line { runs, .. } => {
                toned.push((runs[0].text.clone(), tone, runs[0].font == strong));
            }
            Item::Rule(_) | Item::Picture { .. } => {}
        }
    }
    assert_eq!(tone, Tone::Black, "what comes after the form is black");
    // The bar, both titles, the label and the label with the marked value.
    let (all, left, right) = ((100, 169_800), (100, 67_900), (68_100, 101_800));
    assert_eq!(grounds, [all, left, right, left, left, right]);
    assert_eq!(upright.into_iter().collect::<Vec<_>>(), [0, 68_000, 169_900]);
    let of = |text: &str| toned.iter().find(|(t, ..)| t == text).map(|(_, tone, strong)| (*tone, *strong)).unwrap();
    assert_eq!(of("not given"), (Tone::Grey, false));
    assert_eq!(of("8.031 mm"), (Tone::Black, true), "a mark is in bold type too");
    assert_eq!(of("Name"), (Tone::Black, false));

    let empty = lay(&report(&[&[form(LOOK, "[]")]]));
    assert_eq!(shown(&empty.pages[0]), ["Part", "Value", "nothing"]);
    // The widths are a wish: a value that does not fit gets the room that it needs.
    let long = format!(r#"[[{{"kind":"source_value","text":"{}"}},{{"kind":"text","text":"x"}}]]"#, "8".repeat(60));
    assert!(shown(&lay(&report(&[&[form(LOOK, &long)]])).pages[0]).contains(&"8".repeat(60)));

    for bad in
        [r#"{"widths":["40"]}"#, r#"{"widths":["40","61"]}"#, r#"{"widths":["0","9"]}"#, r#"{"widths":["x","9"]}"#]
    {
        let refused = laid(&report(&[&[form(bad, ROWS)]]), &Setup::default());
        assert!(matches!(refused, Err(LayoutError::UnsupportedBlock { .. })), "{bad}");
    }
    let odd = ROWS.replace("faint", "tiny");
    assert!(laid(&report(&[&[form(LOOK, &odd)]]), &Setup::default()).is_err());
}

/// A form that has no room for its heading and its first row starts on the next page.
#[test]
fn the_heading_of_a_form_stays_with_its_first_row() {
    let row = r#"[[{"kind":"text","text":"Name","look":"label"},{"kind":"text","text":"x"}]]"#;
    let heading = block("h", "text", r#"{"schema":"resolved_text@1","key":"a.heading","text":"Heading"}"#);
    let of = |lines: usize, band: &str| {
        let above = words("w", &vec!["w"; lines].join("\\n"));
        let look = format!(r#"{{"band":"{band}"}}"#);
        laid(&report(&[&[above, heading.clone(), form(&look, row)]]), &Setup::default())
    };
    // The bar has one line, two or a part number without a break.
    for band in ["Part", "Part\\nof two lines", &format!("Part\\n{}", "8".repeat(200))] {
        for lines in 1..60 {
            let layout = of(lines, band).unwrap();
            let with = |text: &str| layout.pages.iter().position(|p| shown(p).iter().any(|t| t == text)).unwrap();
            assert_eq!((with("Heading"), with("Part")), (with("Name"), with("Name")), "{lines} {band}");
        }
    }
    let e = of(1, &vec!["Part"; 100].join("\\n")).unwrap_err();
    assert_eq!(e.to_string(), "report.unsupported_block{f}: a heading of a form that leaves no room for a row");
}

/// The label, value, label and value of a form stay beside each other, whatever is in them.
#[test]
fn a_form_is_never_split_into_groups() {
    let cell = |kind: &str, text: &str| format!(r#"{{"kind":"{kind}","text":"{text}"}}"#);
    let of = |kind: &str, first: &str, second: &str| {
        let row = [cell("text", "Part number"), cell(kind, first), cell("text", "Serial number"), cell(kind, second)];
        let payload = format!(
            r#"{{"schema":"resolved_table@1","header":["","","",""],"rows":[[{}]],"form_look":{{"band":"Part","widths":["24","26","24","26"]}}}}"#,
            row.join(",")
        );
        laid(&report(&[&[block("f", "table", &payload)]]), &Setup::default())
    };
    // Where each text starts, and how far down.
    let lines = |layout: &Layout| -> Vec<(String, i64, i64)> {
        let items = layout.pages[0].boxes.iter().flat_map(|b| &b.items);
        let line = |item: &Item| match item {
            Item::Line { x, y, runs } => Some((runs.iter().map(|r| r.text.as_str()).collect(), *x, *y)),
            _ => None,
        };
        items.filter_map(line).collect()
    };
    let long = "8".repeat(200);
    // A text without a break is broken in its cell; a value is not, and the labels make room for it.
    for (kind, value, whole) in [("text", long.as_str(), false), ("source_value", &long[..60], true)] {
        let layout = of(kind, value, "SN").unwrap();
        let lines = lines(&layout);
        let at = |text: &str| lines.iter().find(|(t, ..)| t.starts_with(text)).map(|(_, x, y)| (*x, *y)).unwrap();
        let (part, serial, own) = (at("Part "), at("Serial"), at("SN"));
        assert!(part.0 < serial.0 && serial.0 < own.0 && part.1 == serial.1 && serial.1 == own.1, "{lines:?}");
        let digits: Vec<_> = lines.iter().filter(|(t, ..)| t.starts_with('8')).collect();
        assert!(digits.iter().all(|(_, x, _)| part.0 < *x && *x < serial.0));
        assert_eq!(digits.iter().map(|(t, ..)| t.len()).sum::<usize>(), value.len());
        assert_eq!(digits.len() == 1, whole);
    }
    let refused = of("source_value", &long[..60], &long[..60]).unwrap_err();
    assert_eq!(refused.to_string(), "report.unsupported_block{f}: a form with values too wide for the page; the widest value is \"8888888888888888888888888888888888888888\u{2026}\" of \"Part number\"");
}

/// The texts of the lines of a page, in the order in which they are drawn.
fn all_lines(layout: &Layout) -> Vec<String> {
    let items = layout.pages.iter().flat_map(|page| page.boxes.iter().flat_map(|b| &b.items));
    let line = |item: &Item| match item {
        Item::Line { runs, .. } => Some(runs.iter().map(|run| run.text.as_str()).collect::<String>()),
        _ => None,
    };
    items.filter_map(line).collect()
}

/// No line ends within a number, between a number and its unit, or within the number of a balloon, also where a
/// table gives them as texts and is too narrow for all its words.
#[test]
fn a_number_is_never_broken() {
    const VALUE: &str = "-12500.012345 mm";
    let cell = |kind: &str, text: &str| format!(r#"{{"kind":"{kind}","text":"{text}"}}"#);
    let row = [
        cell("source_value", "C1021"),
        cell("text", "Diameter: 12500.000000 mm +0.025000 / 0\\nOther limits in the source file: min 12499.950000 mm"),
        cell("text", "-12500.012345 mm, below min"),
        cell("text", "not decided"),
        cell("source_value", "SN-2026-000123-A"),
        cell("text", &"transcribed".repeat(6)),
    ];
    let header = ["Balloon", "Design requirement", "Measured result [a]", "Conformance decision", "Serial", "Tool"];
    let table = |form: &str, times: usize| {
        let row = row.join(",");
        let more = vec![cell("text", VALUE); times].join(",");
        let header: Vec<_> =
            header.iter().copied().chain(vec!["Measured"; times]).map(|h| format!("\"{h}\"")).collect();
        let row = if times == 0 { row } else { format!("{row},{more}") };
        format!(r#"{{"schema":"resolved_table@1","header":[{}],"rows":[[{row}]]{form}}}"#, header.join(","))
    };
    let look = r#","form_look":{"widths":["8","26","18","18","15","15"]}"#;
    for payload in [table(look, 0), table("", 0), table("", 8)] {
        let lines = all_lines(&lay(&report(&[&[block("t", "table", &payload)]])));
        for kept in ["C1021", "12500.000000 mm", "+0.025000 / 0", "12499.950000 mm", VALUE, "SN-2026-000123-A"] {
            assert!(lines.iter().any(|line| line.contains(kept)), "{kept}: {lines:?}");
        }
        for title in ["Balloon", "requirement", "Conformance"] {
            assert!(lines.iter().any(|line| line.contains(title)), "{title}: {lines:?}");
        }
    }
    // Other ways to write a number or an identifier, with more and more columns until there is no room for all.
    for (kept, least) in [
        ("\u{d8}12500.000", 10),
        ("R12500.0005", 10),
        ("12500.001-12500.025", 10),
        ("12500.001\u{2013}12500.025", 10),
        ("12500.0005mm", 10),
        ("1.2500005e-6", 10),
        ("1.25x10^-5", 10),
        ("2.5E-05 / mm", 10),
        ("12.5 cm", 10),
        ("12.5 inch", 10),
        ("12.5 kg", 10),
        ("12.5 \u{b0}C", 10),
        ("25 N / mm\u{b2}", 10),
        ("0.1234567890123456789012345678901234567890 mm", 4),
        ("1234567890123456.000001\u{2013}1234567890123456.000002", 3),
    ] {
        let refused = (1..40).find(|more| {
            let cells = [vec![cell("text", kept)], vec![cell("source_value", "of"); *more]].concat().join(",");
            let header = vec!["\"x\""; 1 + more].join(",");
            let payload =
                format!(r#"{{"schema":"resolved_table@1","header":[{header}],"rows":[[{cells}]],"form_look":{{}}}}"#);
            let Ok(layout) = laid(&report(&[&[block("t", "table", &payload)]]), &Setup::default()) else { return true };
            let lines = all_lines(&layout);
            assert!(lines.iter().any(|line| line == kept), "{kept}: {lines:?}");
            false
        });
        assert!(refused.is_some_and(|more| more > least), "{kept}: {refused:?}");
    }
    // A paragraph, too, and a page that has no room for a number has no report.
    for blanks in 0..40 {
        let text = format!("{} {VALUE} and \u{b1}0.020 mm", "x".repeat(60 + blanks));
        let lines = all_lines(&lay(&report(&[&[words("w", &text)]])));
        assert!(lines.iter().any(|line| line.contains(VALUE)), "{lines:?}");
        assert!(lines.iter().any(|line| line.contains("\u{b1}0.020 mm")), "{lines:?}");
    }
    let wide = table(r#","form_look":{}"#, 6);
    let refused = laid(&report(&[&[block("t", "table", &wide)]]), &Setup::default()).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "report.unsupported_block{t}: a form with values too wide for the page; the widest value is \"-12500.012345 mm, \
         below min\" in the column \"Measured result [a]\" of \"C1021\""
    );
}

/// The name of a part or an order in a text is broken only where its column has no room for it.
#[test]
fn an_identifier_in_a_text_stays_whole_where_it_can() {
    let table = |more: usize| {
        let cells = [
            vec![r#"{"kind":"text","text":"SN-HOUSING-2026-0001 / 23"}"#.to_owned()],
            vec![r#"{"kind":"text","text":"some words of free text in the way"}"#.to_owned(); more],
        ];
        let header = vec!["\"x\""; 1 + more].join(",");
        format!(r#"{{"schema":"resolved_table@1","header":[{header}],"rows":[[{}]]}}"#, cells.concat().join(","))
    };
    for more in 1..5 {
        let lines = all_lines(&lay(&report(&[&[block("t", "table", &table(more))]])));
        assert!(lines.iter().any(|line| line.contains("SN-HOUSING-2026-0001")), "{more}: {lines:?}");
    }
}

/// A note of a table with its own signs is below it once, and no sign can have two meanings.
#[test]
fn a_table_with_signs_of_its_own() {
    let labelled = format!(r#"{{"kind":"value","value":{}}}"#, value("8.031", "mm", &[], &["claimed"]));
    let of = |cell: &str, notes: &str| {
        let rows = format!(r#"[{cell}],[{{"kind":"text","text":"2 mm [a]"}}]"#);
        let payload = format!(r#"{{"schema":"resolved_table@1","header":["T"],"rows":[{rows}],{notes}}}"#);
        laid(&report(&[&[block("t", "table", &payload)]]), &Setup::default())
    };
    let plain = r#"{"kind":"text","text":"1 mm [b]"}"#;
    let both = r#""row_notes":[["[b] rounded","[a] claimed"],["[a] claimed"]]"#;
    let layout = of(plain, both).unwrap();
    assert_eq!(shown(&layout.pages[0]), ["T", "1 mm [b]", "2 mm [a]", "[a] claimed", "[b] rounded"]);
    for (cell, notes, why) in [
        (labelled.as_str(), both, "a table with signs of its own and values with labels"),
        (plain, r#""row_notes":[["[a] claimed"],["[a] rounded"]]"#, "a sign with two meanings"),
        (plain, r#""row_notes":[["claimed"],[]]"#, "a note without a sign"),
        (plain, r#""notes":["[a] claimed"]"#, "notes that do not say to which rows they belong"),
    ] {
        let e = of(cell, notes).unwrap_err();
        assert_eq!(e.to_string(), format!("report.unsupported_block{{t}}: {why}"));
    }
}

/// The looks of forms change nothing for a table that does not ask for them. The digest is the one of the
/// layout before there were forms.
#[test]
fn a_table_that_is_no_form_stays_as_it_was() {
    let labelled = value("8.031", "mm", &[], &["interpretation: provisional"]);
    let rows = format!(
        r#"[[{{"kind":"text","text":"Bore"}},{{"kind":"value","value":{labelled}}},{{"kind":"missing","text":"not provided"}}]]"#
    );
    let plain = format!(r#"{{"schema":"resolved_table@1","header":["Name","Value",""],"rows":{rows}}}"#);
    let empty = r#"{"schema":"resolved_table@1","header":["Name"],"rows":[]}"#;
    let layout = lay(&report(&[&[words("w", "Above"), block("t", "table", &plain), block("e", "table", empty)]]));
    let digest = fid_canon::digest_bytes(&layout.to_canonical_bytes().unwrap());
    assert_eq!(
        fid_types::Digest::from_bytes(digest.0).as_str(),
        "sha256:666dbf58ca049aab5fd95563d8d6a2f0f14f61f10062adafd632e8f014155655"
    );
}

/// A table by stage that is too wide for the page has the stage in front of each group of its columns.
#[test]
fn a_split_table_repeats_the_stage() {
    let titles = ["Characteristic", "Stage", "Value", "Nominal", "Limits", "Compared", "Status", "Source"];
    let long = "a rather long text of a cell";
    let row = |stage: &str| {
        let cells = ["Height", stage, "20.010 mm", long, long, long, long, long];
        let cells: Vec<String> = cells.iter().map(|c| format!(r#"{{"kind":"source_value","text":"{c}"}}"#)).collect();
        format!("[{}]", cells.join(","))
    };
    let table = |named: &str| {
        let titles: Vec<String> = titles.iter().map(|t| format!("\"{t}\"")).collect();
        let rows = ["Op 10", "Op 20"].map(row).join(",");
        format!(r#"{{"schema":"resolved_table@1","header":[{}],{named}"rows":[{rows}]}}"#, titles.join(","))
    };
    let times = |payload: &str, text: &str| {
        let layout = lay(&report(&[&[block("t", "table", payload)]]));
        all_lines(&layout).iter().filter(|line| *line == text).count()
    };
    let both = table(r#""named":"2","#);
    let groups = times(&both, "Characteristic");
    assert!(groups > 1, "the table has to be split");
    for text in ["Stage", "Op 10", "Op 20"] {
        assert_eq!(times(&both, text), groups, "{text}");
        assert_eq!(times(&table(""), text), 1, "{text}");
    }
    for named in ["0", "3", "two"] {
        let payload = table(&format!(r#""named":"{named}","#));
        assert!(laid(&report(&[&[block("t", "table", &payload)]]), &Setup::default()).is_err(), "{named}");
    }
}

/// `1 000 mm` is one number, also in the name of a characteristic. Numbers of a list are not.
#[test]
fn a_number_with_blanks_is_whole() {
    use fid_report_pdf::layout::content::unbroken;
    let kept = |text: &str| -> Vec<String> { unbroken(text, false).into_iter().map(|r| text[r].to_owned()).collect() };
    for (text, whole) in [
        ("Bore at 1 000 mm depth", "1 000 mm"),
        ("(-12 500.25 um)", "(-12 500.25 um)"),
        ("Length 1 000 000 mm, left", "1 000 000 mm,"),
        ("at most 1 250, then", "1 250,"),
    ] {
        assert!(kept(text).iter().any(|k| k == whole), "{text}: {:?}", kept(text));
    }
    for apart in ["Bore 12 25", "Bore 1000 250", "Bore 1 0000", "Bore 1, 250"] {
        assert!(kept(apart).iter().all(|k| !k.contains(' ')), "{apart}: {:?}", kept(apart));
    }
    let list = ["100"; 40].join(" ");
    assert!(kept(&list).iter().all(|k| k.len() <= 19), "a list of numbers has room on every page");
}
