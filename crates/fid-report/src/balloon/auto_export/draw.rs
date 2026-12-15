//! Balloons as PDF operators, in the coordinates of the sheet: 0.01 mm, y downwards.

use crate::balloon::auto_text::{overlay_pages, AutoTextError, PageDrawing, SharedObjects};
use crate::balloon::block::{BlockPoint, DrawingContent, Glyph, GlyphStyle, OutcomeMark};
use std::fmt::Write as _;

/// Radius of the dot at the end of a leader.
const DOT_RADIUS: i64 = 40;

/// Width of a digit and height of the digits of Helvetica, in 1/1000 of the type size. The font is one of
/// the 14 that every reader has.
const DIGIT: (i64, i64) = (556, 709);

/// Distance from the centre of a quarter circle's end to its control point, in 1/10000 of the radius.
const ARC: i64 = 5523;

/// `source` with the balloons of `sheets` over its pages, which are counted from 0. The content of a sheet
/// has to be in the coordinates of the whole sheet.
pub fn ballooned_pdf(source: &[u8], sheets: &[(u32, DrawingContent)]) -> Result<Vec<u8>, AutoTextError> {
    let drawings: Vec<PageDrawing> = sheets
        .iter()
        .map(|(page, sheet)| PageDrawing {
            page: *page,
            size: (sheet.region.x1, sheet.region.y1),
            content: operators(&sheet.glyphs, &sheet.style).into_bytes(),
        })
        .collect();
    overlay_pages(source, &drawings, |first| SharedObjects {
        objects: vec![b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec()],
        resources: format!("<< /Font << /N {first} 0 R >> >>").into_bytes(),
    })
}

/// First all leaders, so that none of them goes over a number, then the balloons in their order.
fn operators(glyphs: &[Glyph], style: &GlyphStyle) -> String {
    let mut out = format!("{} w 1 J 1 j\n", style.line_width);
    for glyph in glyphs.iter().filter(|g| g.leader && g.anchor != g.label) {
        let (from, to) = (glyph.anchor, glyph.label);
        let _ = writeln!(out, "{} {} {} m {} {} l S", colour(glyph), from.x, from.y, to.x, to.y);
        shape(&mut out, from, DOT_RADIUS, DOT_RADIUS);
        out.push_str("f\n");
    }
    for glyph in glyphs {
        let BlockPoint { x, y } = glyph.label;
        let _ = write!(out, "q {} 1 g {} d ", colour(glyph), dashes(glyph.outcome.as_ref()));
        shape(&mut out, glyph.label, glyph.half_width, style.radius);
        out.push_str("B Q\n");
        if is(glyph, "state.nonconforms") {
            let gap = 2 * style.line_width;
            let _ = write!(out, "{} ", colour(glyph));
            shape(&mut out, glyph.label, glyph.half_width + gap, style.radius + gap);
            out.push_str("S\n");
        }
        let number = glyph.number.to_string();
        let digits = i64::try_from(number.len()).unwrap_or(0);
        let left = x - digits * DIGIT.0 * style.type_size / 2000;
        let base = y + DIGIT.1 * style.type_size / 2000;
        let _ = writeln!(out, "BT 0 g /N {} Tf 1 0 0 -1 {left} {base} Tm ({number}) Tj ET", style.type_size);
    }
    out
}

fn is(glyph: &Glyph, symbol: &str) -> bool {
    glyph.outcome.as_ref().is_some_and(|o| o.symbol == symbol)
}

/// Stroke and fill colour: black, or that of the decision in the light theme of
/// `design/tokens/status.json`.
fn colour(glyph: &Glyph) -> &'static str {
    match glyph.outcome.as_ref().map(|o| o.symbol) {
        Some("state.conforms") => "0 .294 .38 RG 0 .294 .38 rg",
        Some("state.nonconforms") => ".627 0 .075 RG .627 0 .075 rg",
        Some("state.indeterminate") => ".133 .114 .024 RG .133 .114 .024 rg",
        Some("state.not-decidable") => ".11 .122 .047 RG .11 .122 .047 rg",
        _ => "0 G 0 g",
    }
}

/// The outline shows the decision without the colour: a nonconforming value has a second line around it, and
/// what is not decided is not a closed line.
fn dashes(outcome: Option<&OutcomeMark>) -> &'static str {
    match outcome.map(|o| o.symbol) {
        Some("state.indeterminate") => "[120 80] 0",
        Some("state.not-decidable") => "[120 70 1 70] 0",
        Some("state.not-evaluated") => "[1 70] 0",
        _ => "[] 0",
    }
}

/// The path of a circle, or of a pill if it is wider than it is high.
fn shape(out: &mut String, at: BlockPoint, half_width: i64, radius: i64) {
    let straight = (half_width - radius).max(0);
    let c = radius * ARC / 10_000;
    let (left, right) = (at.x - straight, at.x + straight);
    let (top, bottom) = (at.y - radius, at.y + radius);
    let y = at.y;
    let _ = write!(out, "{right} {top} m ");
    for (side, x, [from, to]) in [(1, right, [top, bottom]), (-1, left, [bottom, top])] {
        let (far, near) = (x + side * radius, x + side * c);
        let up = side * c;
        let _ = write!(out, "{x} {from} l {near} {from} {far} {} {far} {y} c ", y - up);
        let _ = write!(out, "{far} {} {near} {to} {x} {to} c ", y + up);
    }
    out.push_str("h ");
}
