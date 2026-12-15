//! The ballooned PDF (`fid_report::balloon::auto_export`, `RPT.BALLOON.AUTO.EXPORT`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_kdec::{NotDecidableReason, Outcome};
use fid_project::Uuid;
use fid_report::balloon::auto_export::ballooned_pdf;
use fid_report::balloon::auto_text::{extract_pdf_page, ExtractedPage, SheetRect, SheetSegment};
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
        region: SheetRect::new(0, 0, 42_000, 29_700),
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

fn has_leader(page: &ExtractedPage, b: &Glyph) -> bool {
    let ends = [b.anchor.x, b.anchor.y, b.label.x, b.label.y];
    let same = |s: &SheetSegment| [s.x0, s.y0, s.x1, s.y1].iter().zip(ends).all(|(got, want)| (got - want).abs() <= 1);
    page.segments.iter().any(same)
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
        // Half the height of a digit above the baseline, which is a fifth of the type size above the box's end.
        let middle = run.bbox.y1 - 283 / 5 - 709 * 283 / 2000;
        assert!((middle - b.label.y).abs() <= 2, "{text}: {middle}");
        // At least a quarter of the type size is free beside a number of three digits.
        assert!(run.bbox.x1 - run.bbox.x0 + 2 * 283 / 4 <= 2 * b.half_width, "{text}");
    }
    // Each balloon is as large as its glyph says, with a line from the feature to its middle.
    let page = extract_pdf_page(sheet_id(), &out, 0, true).unwrap();
    for b in balloons() {
        let (x, y) = (b.label.x, b.label.y);
        let around = |r: &SheetRect| {
            let off = [r.x0 - (x - b.half_width), r.x1 - (x + b.half_width), r.y0 - (y - 350), r.y1 - (y + 350)];
            off.iter().all(|d| d.abs() <= 1)
        };
        assert!(page.map.frame_boxes.iter().any(around), "{}", b.number);
        assert!(has_leader(&page, &b), "{}", b.number);
    }
    let bare: Vec<Glyph> = balloons().into_iter().map(|b| Glyph { leader: false, ..b }).collect();
    let bare = extract_pdf_page(sheet_id(), &ballooned_pdf(&source, &[(0, content(bare))]).unwrap(), 0, true).unwrap();
    assert!(balloons().iter().all(|b| !has_leader(&bare, b)));

    assert_eq!(out, ballooned_pdf(&source, &[(0, content(balloons()))]).unwrap(), "the same bytes");
}

/// The colour of the line around a balloon in 1/1000: one number for a grey, or red, green and blue.
fn stroke(outcome: Option<Outcome>) -> Vec<u32> {
    let out = ballooned_pdf(&bracket(), &[(0, content(vec![balloon(8, 5000, 5000, Some(outcome))]))]).unwrap();
    let text = String::from_utf8_lossy(&out[bracket().len()..]).into_owned();
    let line = text.lines().find(|l| l.starts_with("q ") && l.ends_with("B Q")).unwrap();
    let numbers = line[2..].split(' ').take_while(|w| !matches!(*w, "G" | "RG"));
    let thousandths = |w: &str| {
        let (whole, part) = w.split_once('.').unwrap_or((w, ""));
        format!("{whole}{part:0<3}").parse().unwrap()
    };
    numbers.map(thousandths).collect()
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
    let tokens = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/status.json")).unwrap();
    let tokens = fid_canon::parse(&tokens).unwrap();
    let member = |v: &CValue, key: &str| match v {
        CValue::Obj(m) => m[key].clone(),
        other => panic!("{other:?}"),
    };
    let light = member(&member(&tokens, "themes"), "light");
    let mut seen = Vec::new();
    for (name, outcome) in [
        ("conforms", Some(Outcome::Conforms)),
        ("nonconforms", Some(Outcome::Nonconforms)),
        ("indeterminate", Some(Outcome::Indeterminate)),
        ("not-decidable", Some(Outcome::NotDecidable(NotDecidableReason::LabelOnly))),
        ("not-evaluated", None),
    ] {
        // The colour is that of the design tokens, to 1/1000.
        let CValue::Str(hex) = member(&light, name) else { panic!("{name}") };
        let token = u32::from_str_radix(&hex[1..], 16).unwrap().to_be_bytes();
        let mut used = stroke(outcome);
        if let [grey] = used[..] {
            used = vec![grey; 3];
        }
        let close = |(got, want): (&u32, &u8)| (got * 255).abs_diff(u32::from(*want) * 1000) <= 255;
        assert!(used.iter().zip(&token[1..]).all(close), "{name}: {used:?} for {hex}");

        let outline = drawn(Some(outcome));
        assert!(!seen.contains(&outline), "{outcome:?}: {outline:?}");
        seen.push(outline);
    }
    assert_eq!(drawn(None), seen[0], "without marking: a closed line");
    let want = [("[] 0", 0), ("[] 0", 1), ("[120 80] 0", 0), ("[120 70 1 70] 0", 0), ("[1 70] 0", 0)];
    assert_eq!(seen, want.map(|(line, second)| (line.to_string(), second)));
}

/// A number can be read: black on white, and the form shows all of the sheet.
#[test]
fn the_number_is_black_on_white() {
    let out = ballooned_pdf(&bracket(), &[(0, content(balloons()))]).unwrap();
    let text = String::from_utf8_lossy(&out[bracket().len()..]).into_owned();
    assert_eq!(text.matches("/BBox [0 0 42000 29700]").count(), 1);
    let filled: Vec<&str> = text.lines().filter(|l| l.ends_with("B Q")).collect();
    let numbers: Vec<&str> = text.lines().filter(|l| l.ends_with(" Tj ET")).collect();
    assert_eq!((filled.len(), numbers.len()), (7, 7));
    assert!(filled.iter().all(|l| l.contains(" 1 g [")), "{filled:?}");
    assert!(numbers.iter().all(|l| l.starts_with("BT 0 g /N ")), "{numbers:?}");
}
