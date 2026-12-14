//! The ballooned PDF (`fid_report::balloon::auto_export`, `RPT.BALLOON.AUTO.EXPORT`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kdec::{NotDecidableReason, Outcome};
use fid_project::Uuid;
use fid_report::balloon::auto_export::ballooned_pdf;
use fid_report::balloon::auto_text::{extract_pdf_page, SheetRect};
use fid_report::balloon::block::{BlockPoint, DrawingContent, Glyph, GlyphStyle, OutcomeMark, Transform};
use fid_report::balloon::sheet::SheetId;
use fid_report::fmt::Catalog;

fn sheet_id() -> SheetId {
    SheetId::new(Uuid::from_bytes([0x01, 0x90, 0, 0, 0, 0x09, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 1])).unwrap()
}

fn bracket() -> Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/rpt/balloon/auto/vector_bracket.pdf");
    std::fs::read(path).unwrap()
}

fn content(glyphs: Vec<Glyph>) -> DrawingContent {
    DrawingContent {
        sheet: sheet_id(),
        image: None,
        region: SheetRect::new(0, 0, 1, 1),
        frame: (1, 1),
        transform: Transform { num: 1, den: 1, dx: 0, dy: 0 },
        style: GlyphStyle::DEFAULT,
        glyphs,
        excluded: Vec::new(),
        cut: Vec::new(),
    }
}

fn balloon(number: u32, x: i64, y: i64, outcome: Option<Option<Outcome>>) -> Glyph {
    Glyph {
        number,
        anchor: BlockPoint { x: x - 900, y: y + 700 },
        label: BlockPoint { x, y },
        leader: true,
        half_width: if number > 999 { 430 } else { 350 },
        outcome: outcome.map(|o| OutcomeMark::new(o, &Catalog::english())),
    }
}

fn balloons() -> Vec<Glyph> {
    let states = [
        None,
        Some(Some(Outcome::Conforms)),
        Some(Some(Outcome::Nonconforms)),
        Some(Some(Outcome::Indeterminate)),
        Some(Some(Outcome::NotDecidable(NotDecidableReason::LabelOnly))),
        Some(None),
        None,
    ];
    let numbers = [1, 22, 333, 4, 5, 6, 7777];
    (0i64..).zip(numbers).zip(states).map(|((i, n), state)| balloon(n, 2000 + 2300 * i, 2000, state)).collect()
}

#[test]
fn every_number_is_in_the_middle_of_its_balloon() {
    let source = bracket();
    let read = |pdf: &[u8]| extract_pdf_page(sheet_id(), pdf, 0, true).unwrap().map;
    let before = read(&source).runs;
    let out = ballooned_pdf(&source, &[(0, content(balloons()))]).unwrap();
    assert!(out.starts_with(&source));
    let after = read(&out).runs;
    assert_eq!(after.len(), before.len() + 7);
    assert!(before.iter().all(|run| after.iter().any(|r| r.text == run.text && r.bbox == run.bbox)));
    for b in balloons() {
        let text = b.number.to_string();
        let near =
            |r: &SheetRect| (r.x0 + r.x1 - 2 * b.label.x).abs() <= 3 && (r.y0 - 400..r.y1 + 400).contains(&b.label.y);
        let run = after.iter().find(|r| r.text.untrusted_value().as_str() == text && near(&r.bbox));
        let run = run.unwrap_or_else(|| panic!("{text} is not in its balloon"));
        assert_eq!(run.font_h_cmm, 283);
        // At least a quarter of the type size is free beside a number of three digits.
        assert!(run.bbox.x1 - run.bbox.x0 + 2 * 283 / 4 <= 2 * b.half_width, "{text}");
    }
    assert_eq!(out, ballooned_pdf(&source, &[(0, content(balloons()))]).unwrap(), "the same bytes");
}

/// Each decision has an outline of its own, not only a colour.
#[test]
fn decisions_differ_without_colour() {
    let drawn = |outcome| {
        let out = ballooned_pdf(&bracket(), &[(0, content(vec![balloon(8, 5000, 5000, outcome)]))]).unwrap();
        let text = String::from_utf8_lossy(&out[bracket().len()..]).into_owned();
        let line = text.lines().find(|l| l.starts_with("q ") && l.ends_with("B Q")).unwrap().to_string();
        let second = text.lines().filter(|l| l.ends_with("h S")).count();
        (line[line.find('[').unwrap()..line.find(" d ").unwrap()].to_string(), second)
    };
    let mut seen = Vec::new();
    for outcome in [
        Some(Outcome::Conforms),
        Some(Outcome::Nonconforms),
        Some(Outcome::Indeterminate),
        Some(Outcome::NotDecidable(NotDecidableReason::LabelOnly)),
        None,
    ] {
        let outline = drawn(Some(outcome));
        assert!(!seen.contains(&outline), "{outcome:?}: {outline:?}");
        seen.push(outline);
    }
    assert_eq!(drawn(None), seen[0], "without marking: a closed line");
}
