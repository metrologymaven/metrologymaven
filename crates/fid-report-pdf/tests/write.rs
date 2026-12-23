//! `RPT.OUTPUT.PDF.WRITE` and `.DRAW`. `fixtures/rpt/output/pdf/check_pdf.py` reads the recorded file without
//! this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::parse;
use fid_report_pdf::layout::{lay_out, Item, LaidBox, LaidPage, Layout, LayoutWarning, Rect, Setup};
use fid_report_pdf::picture::NO_PICTURES;
use fid_report_pdf::text::{FontSet, TextError};
use fid_report_pdf::write::write;
use fid_types::Digest;

const BRACKET: &str = include_str!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
const GOLDEN: &[u8] = include_bytes!("../../../fixtures/rpt/output/pdf/bracket_3stage.pdf");
/// The record of the CSV export of the same report, which names that renderer and its version.
const META: &str = include_str!("../../../fixtures/rpt/output/sheet/bracket-meta.json");

fn digest() -> Digest {
    Digest::parse("sha256:feac9be153f4e573cce6b2851ef3cab3b7e3602de7f5353d8e97811cf6073862").unwrap()
}

fn find(file: &[u8], part: &str) -> usize {
    file.windows(part.len()).filter(|w| *w == part.as_bytes()).count()
}

/// AC-1, AC-6: the bracket report gives the recorded bytes on every platform. After a change that is meant,
/// set `FID_BLESS` to record it anew.
#[test]
fn ac1_the_bracket_report_gives_the_recorded_file() {
    let fonts = FontSet::bundled().unwrap();
    let layout = lay_out(&parse(BRACKET.as_bytes()).unwrap(), &Setup::default(), &fonts, &NO_PICTURES).unwrap();
    const CSV: &str = r#""id":"csv","version":"1.4.0""#;
    assert_eq!(META.matches(CSV).count(), 1);
    // Only an export of several files names them.
    let meta = format!("{{{}", &META[META.find(r#""formatters""#).unwrap()..]);
    let file = write(&layout, &fonts, &digest(), &meta.replace(CSV, r#""id":"pdf","version":"1.2.0""#)).unwrap();
    if std::env::var_os("FID_BLESS").is_some() {
        std::fs::write("../../fixtures/rpt/output/pdf/bracket_3stage.pdf", &file).unwrap();
        return;
    }
    assert!(file == GOLDEN, "the file has changed");
    // AC-3: the ID is the digest's first half, and there is no date.
    assert!(file.ends_with(b"%%EOF\n"));
    let id = "/ID [<feac9be153f4e573cce6b2851ef3cab3> <feac9be153f4e573cce6b2851ef3cab3>]";
    assert_eq!([find(&file, id), find(&file, "Date"), find(&file, "(D:")], [1, 0, 0]);
}

/// One page of 100 mm x 50 mm with a box of these items.
fn page(items: Vec<Item>) -> Layout {
    let rect = Rect { x: 10_000, y: 20_000, width: 25_400, height: 12_700 };
    let boxes = vec![LaidBox { block: "b".into(), rect, clip: false, items }];
    Layout { pages: vec![LaidPage { width: 100_000, height: 50_000, boxes }], warnings: vec![] }
}

/// The content stream of the only page.
fn drawn(layout: &Layout) -> String {
    let file = write(layout, &FontSet::bundled().unwrap(), &digest(), "{}").unwrap();
    let file = String::from_utf8_lossy(&file).into_owned();
    let last = file.rsplit("stream\n").nth(1).unwrap();
    last.strip_suffix("\nend").unwrap().to_owned()
}

/// AC-3 of DRAW in spirit: places are exact to a thousandth of a point, from the bottom of the page.
#[test]
fn items_are_drawn_where_they_are() {
    let rule = Item::Rule(Rect { x: 25_400, y: 24_600, width: 50_800, height: 254 });
    assert_eq!(drawn(&page(vec![rule])), "72.000 71.280 144.000 0.720 re f\n");

    // Two fonts in one line: the second starts where the first ends.
    let fonts = FontSet::bundled().unwrap();
    let run = |id: usize, text| fonts.shape(&fonts.fonts()[id].entry().id, text, 3_528).unwrap().runs.remove(0);
    let (a, b) = (run(0, "ab"), run(1, "c"));
    let second = 25_400 + a.advance_um();
    let line = Item::Line { x: 25_400, y: 37_300, runs: vec![a, b] };
    // 25 400 um are 72 points, so 127 um are 360 thousandths of a point.
    let at = |um: i64| {
        let thousandths = (um * 360 + 63) / 127;
        format!("{}.{:03}", thousandths / 1000, thousandths % 1000)
    };
    let shown = drawn(&page(vec![line]));
    let lines: Vec<&str> = shown.lines().filter(|l| l.ends_with("Td")).collect();
    assert_eq!(lines, ["72.000 36.000 Td".to_owned(), format!("{} 36.000 Td", at(second))]);
}

/// LAYOUT AC-5: inspect the page stream of a real PDF. A wide rule and a line of text must
/// both be clipped, and neither clip may affect the next box.
#[test]
fn designer_frames_clip_to_shared_edges_and_restore_the_page() {
    let fonts = FontSet::bundled().unwrap();
    let runs = fonts.shape(&fonts.fonts()[0].entry().id, "overflow", 3_528).unwrap().runs;
    let line = Item::Line { x: 25_400, y: 34_760, runs };
    let text = drawn(&page(vec![line.clone()]));
    assert!(text.contains("72.000 43.200 Td\n"));
    let wide = Item::Rule(Rect { x: 0, y: 11_900, width: 76_200, height: 25_400 });
    let outside = Item::Rule(Rect { x: 76_200, y: 24_346, width: 12_700, height: 254 });
    let rect = Rect { x: 15_000, y: 20_000, width: 15_000, height: 15_000 };
    let mut layout = page(vec![outside]);
    let boxes = &mut layout.pages[0].boxes;
    boxes.insert(0, LaidBox { block: "left".into(), rect, clip: true, items: vec![wide.clone(), line] });
    boxes.insert(1, LaidBox { block: "right".into(), rect: Rect { x: 30_000, ..rect }, clip: true, items: vec![wide] });

    // 15 mm rounds to 42.520 pt, but doubling that would bleed 0.001 pt past 30 mm.
    let rule = "0.000 36.000 216.000 72.000 re f\n";
    assert_eq!(
        drawn(&layout),
        format!(
            "q\n42.520 42.520 42.519 42.519 re W n\n{rule}{text}Q\n\
             q\n85.039 42.520 42.520 42.519 re W n\n{rule}Q\n\
             216.000 72.000 36.000 0.720 re f\n"
        )
    );
}

/// A record that is not ASCII is written in UTF-16, and one with parentheses is escaped.
#[test]
fn the_record_is_a_text_string() {
    let of = |meta: &str| {
        let file = write(&page(vec![]), &FontSet::bundled().unwrap(), &digest(), meta).unwrap();
        let file = String::from_utf8_lossy(&file).into_owned();
        let start = file.split_once("/ExportMeta ").unwrap().1;
        start.split_once(" /Producer (Metrology Maven) >>").unwrap().0.to_owned()
    };
    assert_eq!(of(r#"{"a":"(b\\)"}"#), r#"({"a":"\(b\\\\\)"})"#);
    assert_eq!(of("é\u{1d538}"), "<FEFF00E9D835DD38>");
    assert_eq!(of("a\nb"), "<FEFF0061000A0062>");
    assert_eq!(of("~\u{7f}"), "<FEFF007E007F>");
}

/// A font that the set does not have is refused.
#[test]
fn an_unknown_font_is_refused() {
    let fonts = FontSet::bundled().unwrap();
    let mut run = fonts.shape(&fonts.fonts()[0].entry().id, "a", 3_528).unwrap().runs.remove(0);
    run.font = fid_report_pdf::text::FontId::new("other").unwrap();
    let layout = page(vec![Item::Line { x: 0, y: 0, runs: vec![run] }]);
    let e = write(&layout, &fonts, &digest(), "{}").unwrap_err();
    assert_eq!(e, TextError::FontUnknown { font: "other".into() });
}

/// The objects of a file, found through its cross-reference table as a reader does.
fn objects(file: &[u8]) -> Vec<String> {
    let text = |bytes: &[u8]| bytes.iter().map(|&b| char::from(b)).collect::<String>();
    let end = text(&file[file.len() - 40..]);
    let start: usize = end.split_once("startxref\n").unwrap().1.split_once('\n').unwrap().0.parse().unwrap();
    let table = text(&file[start..]);
    let (table, trailer) = table.split_once("trailer\n").unwrap();
    let offsets: Vec<usize> =
        table.split('\n').filter_map(|l| l.strip_suffix(" 00000 n ")).map(|n| n.parse().unwrap()).collect();
    assert!(trailer.contains(&format!("/Size {} ", offsets.len() + 1)));
    assert!(table.starts_with(&format!("xref\n0 {}\n", offsets.len() + 1)));
    let ends = offsets[1..].iter().chain([&start]);
    let object = |((i, &at), &end): ((usize, &usize), &usize)| {
        let object = text(&file[at..end]);
        let object = object.strip_prefix(&format!("{} 0 obj\n", i + 1)).unwrap().to_owned();
        object.strip_suffix("\nendobj\n").unwrap().to_owned()
    };
    offsets.iter().enumerate().zip(ends).map(object).collect()
}

/// Many pages of different sizes with three fonts: every page has its size, its contents and the fonts, and
/// the texts show the glyphs of their own font.
#[test]
fn a_long_file_can_be_read_back() {
    let fonts = FontSet::bundled().unwrap();
    let run = |i: usize, text: &str| fonts.shape(&fonts.fonts()[i % 3].entry().id, text, 3_528).unwrap().runs.remove(0);
    let items = |i: usize| vec![Item::Line { x: 1_000, y: 10_000, runs: (0..4).map(|k| run(i + k, "abc")).collect() }];
    let page = |i: usize| {
        let (width, height) = (25_400 * (1 + i as i64), 254_000 - 12_700 * i as i64);
        let boxes =
            vec![LaidBox { block: "b".into(), rect: Rect { x: 0, y: 0, width, height }, clip: false, items: items(i) }];
        LaidPage { width, height, boxes }
    };
    let warnings = vec![LayoutWarning::GlyphMissing { block: "b".into(), code_point: 0x4e2d }];
    let layout = Layout { pages: (0..12).map(page).collect(), warnings };
    let meta = format!(r#"{{"long":"{}"}}"#, "0123456789".repeat(1_000));
    let objects = objects(&write(&layout, &fonts, &digest(), &meta).unwrap());
    let kids: Vec<String> = (0..12).map(|i| format!("{} 0 R", 19 + 2 * i)).collect();
    assert_eq!(objects[1], format!("<< /Type /Pages /Kids [{}] /Count 12 >>", kids.join(" ")));
    assert!(objects[2].contains(&meta));
    for (i, name) in [3, 8, 13].into_iter().zip(["F1", "F2", "F3"]) {
        assert!(objects[i].starts_with("<< /Type /Font /Subtype /Type0"), "{name}");
    }
    let mut by_font: Vec<&str> = (0..3).map(|i| fonts.fonts()[i].entry().id.as_str()).collect();
    by_font.sort_unstable();
    for i in 0..12 {
        let object = &objects[18 + 2 * i];
        let size = format!("/MediaBox [0 0 {}.000 {}.000]", 72 * (i + 1), 720 - 36 * i);
        assert!(object.contains(&size), "{object}");
        assert!(object.contains("/Font << /F1 4 0 R /F2 9 0 R /F3 14 0 R >>"), "{object}");
        assert!(object.ends_with(&format!("/Contents {} 0 R >>", 20 + 2 * i)), "{object}");
        let drawn: Vec<&str> = objects[19 + 2 * i].lines().filter_map(|l| l.strip_suffix(" 10.001 Tf")).collect();
        let expected = (0..4).map(|k| {
            let font = fonts.fonts()[(i + k) % 3].entry().id.as_str();
            format!("/F{}", 1 + by_font.iter().position(|f| *f == font).unwrap())
        });
        assert_eq!(drawn, expected.collect::<Vec<_>>());
    }
}

/// A layout that the engine would not make is refused, not drawn somewhere.
#[test]
fn places_outside_of_the_limits_are_refused() {
    let fonts = FontSet::bundled().unwrap();
    let refused = |layout: Layout| {
        let e = write(&layout, &fonts, &digest(), "{}").unwrap_err();
        assert!(matches!(e, TextError::Limit { .. }), "{e}");
    };
    let run = fonts.shape(&fonts.fonts()[0].entry().id, "a", 3_528).unwrap().runs.remove(0);
    for far in [i64::MIN, -10_000_001, 10_000_001, i64::MAX] {
        for (x, y) in [(far, 0), (0, far)] {
            refused(page(vec![Item::Line { x, y, runs: vec![run.clone()] }]));
            refused(page(vec![Item::Rule(Rect { x, y, width: 1, height: 1 })]));
            refused(page(vec![Item::Rule(Rect { x: 0, y: 0, width: x, height: y })]));
        }
    }
    for size in [0, -1, 10_000_001, i64::MAX] {
        for (width, height) in [(size, 1), (1, size)] {
            refused(Layout { pages: vec![LaidPage { width, height, boxes: vec![] }], warnings: vec![] });
        }
    }
    refused(Layout { pages: vec![], warnings: vec![] });
}

#[test]
fn invalid_clips_and_overflowing_advances_are_refused() {
    let fonts = FontSet::bundled().unwrap();
    let refused = |rect, items| {
        let mut layout = page(items);
        let b = &mut layout.pages[0].boxes[0];
        b.clip = true;
        b.rect = rect;
        let e = write(&layout, &fonts, &digest(), "{}").unwrap_err();
        assert!(matches!(e, TextError::Limit { .. }), "{e}");
    };
    let rect = Rect { x: 0, y: 0, width: 100, height: 100 };
    for far in [i64::MIN, i64::MAX, -10_000_001, 10_000_001] {
        refused(Rect { x: far, ..rect }, vec![]);
        refused(Rect { y: far, ..rect }, vec![]);
    }
    for size in [i64::MIN, -1, 0, 10_000_001, i64::MAX] {
        refused(Rect { width: size, ..rect }, vec![]);
        refused(Rect { height: size, ..rect }, vec![]);
    }
    // Valid individual operands can still give an out-of-range PDF boundary.
    refused(Rect { x: 10_000_000, ..rect }, vec![]);
    refused(Rect { y: -10_000_000, ..rect }, vec![]);
    let mut runs = fonts.shape(&fonts.fonts()[0].entry().id, "ab", 3_528).unwrap().runs;
    runs[0].glyphs[0].advance_um = i64::MAX;
    refused(rect, vec![Item::Line { x: 0, y: 10, runs }]);
}
