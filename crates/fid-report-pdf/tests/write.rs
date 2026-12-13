//! `RPT.OUTPUT.PDF.WRITE` and `.DRAW`. `fixtures/rpt/output/pdf/check_pdf.py` reads the recorded file without
//! this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::parse;
use fid_report_pdf::layout::{lay_out, Item, LaidBox, LaidPage, Layout, Rect, Setup};
use fid_report_pdf::text::{FontSet, TextError};
use fid_report_pdf::write::write;
use fid_types::Digest;

const BRACKET: &str = include_str!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
const GOLDEN: &[u8] = include_bytes!("../../../fixtures/rpt/output/pdf/bracket_3stage.pdf");
/// Stands for the record of `RPT.OUTPUT.META`, with what has to be escaped.
const META: &str = r#"{"renderer":"pdf","schema":"export_meta@1","title":"a (b) \\ c"}"#;

fn digest() -> Digest {
    Digest::parse("sha256:0fa667804bc86bcbeaed7544a69c2d38486b2eebaac9fd66045b93cb9aed56fe").unwrap()
}

fn find(file: &[u8], part: &str) -> usize {
    file.windows(part.len()).filter(|w| *w == part.as_bytes()).count()
}

/// AC-1, AC-6: the bracket report gives the recorded bytes on every platform. After a change that is meant,
/// set `FID_BLESS` to record it anew.
#[test]
fn ac1_the_bracket_report_gives_the_recorded_file() {
    let fonts = FontSet::bundled().unwrap();
    let layout = lay_out(&parse(BRACKET.as_bytes()).unwrap(), &Setup::default(), &fonts).unwrap();
    let file = write(&layout, &fonts, &digest(), META).unwrap();
    if std::env::var_os("FID_BLESS").is_some() {
        std::fs::write("../../fixtures/rpt/output/pdf/bracket_3stage.pdf", &file).unwrap();
        return;
    }
    assert!(file == GOLDEN, "the file has changed");
    // AC-3: the ID is the digest's first half, and there is no date.
    assert!(file.ends_with(b"%%EOF\n"));
    let id = "/ID [<0fa667804bc86bcbeaed7544a69c2d38> <0fa667804bc86bcbeaed7544a69c2d38>]";
    assert_eq!([find(&file, id), find(&file, "Date"), find(&file, "(D:")], [1, 0, 0]);
}

/// One page of 100 mm x 50 mm with this box.
fn page(clip: bool, items: Vec<Item>) -> Layout {
    let rect = Rect { x: 10_000, y: 20_000, width: 25_400, height: 12_700 };
    let boxes = vec![LaidBox { block: "b".into(), rect, clip, items }];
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
    assert_eq!(drawn(&page(false, vec![rule.clone()])), "72.000 71.280 144.000 0.720 re f\n");
    let clipped = "q\n28.346 49.039 72.000 36.000 re W n\n72.000 71.280 144.000 0.720 re f\nQ\n";
    assert_eq!(drawn(&page(true, vec![rule])), clipped);

    // Two fonts in one line: the second starts where the first ends.
    let fonts = FontSet::bundled().unwrap();
    let run = |id: usize, text| fonts.shape(&fonts.fonts()[id].entry().id, text, 3_528).unwrap().runs.remove(0);
    let (a, b) = (run(0, "ab"), run(1, "c"));
    let second = 25_400 + a.advance_um();
    let line = Item::Line { x: 25_400, y: 37_300, runs: vec![a, b] };
    let at = |um: i64| format!("{:.3}", um as f64 * 72.0 / 25_400.0);
    let shown = drawn(&page(false, vec![line]));
    let lines: Vec<&str> = shown.lines().filter(|l| l.ends_with("Td")).collect();
    assert_eq!(lines, ["72.000 36.000 Td".to_owned(), format!("{} 36.000 Td", at(second))]);
}

/// A record that is not ASCII is written in UTF-16, and one with parentheses is escaped.
#[test]
fn the_record_is_a_text_string() {
    let of = |meta: &str| {
        let file = write(&page(false, vec![]), &FontSet::bundled().unwrap(), &digest(), meta).unwrap();
        let file = String::from_utf8_lossy(&file).into_owned();
        let start = file.split_once("/ExportMeta ").unwrap().1;
        start.split_once(" /Producer (Metrology Maven) >>").unwrap().0.to_owned()
    };
    assert_eq!(of(r#"{"a":"(b\\)"}"#), r#"({"a":"\(b\\\\\)"})"#);
    assert_eq!(of("é\u{1d538}"), "<FEFF00E9D835DD38>");
    assert_eq!(of("a\nb"), "<FEFF0061000A0062>");
}

/// A font that the set does not have is refused.
#[test]
fn an_unknown_font_is_refused() {
    let fonts = FontSet::bundled().unwrap();
    let mut run = fonts.shape(&fonts.fonts()[0].entry().id, "a", 3_528).unwrap().runs.remove(0);
    run.font = fid_report_pdf::text::FontId::new("other").unwrap();
    let layout = page(false, vec![Item::Line { x: 0, y: 0, runs: vec![run] }]);
    let e = write(&layout, &fonts, &digest(), "{}").unwrap_err();
    assert_eq!(e, TextError::FontUnknown { font: "other".into() });
}
