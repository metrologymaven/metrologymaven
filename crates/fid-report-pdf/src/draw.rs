//! Draws the items of a laid-out page as a PDF content stream. Spec node `RPT.OUTPUT.PDF.DRAW`.
//!
//! The texts are those of [`crate::layout`], which takes them unchanged from the formatter; nothing here
//! formats, rounds or converts a value.

use crate::layout::{Item, LaidPage, Rect, Tone};
use crate::text::pdf::{check_coord, fmt_milli, milli_points, text_object};
use crate::text::{FontId, Subset, TextError};
use fid_types::Digest;
use std::collections::BTreeMap;

/// The subset and the resource name of each font.
pub(crate) type Fonts = BTreeMap<FontId, (String, Subset)>;

/// The resource name of each picture.
pub(crate) type Names = BTreeMap<Digest, String>;

/// `height` is the height of the page: PDF counts from the bottom left corner.
fn rule(height: i64, r: &Rect) -> Result<String, TextError> {
    for length in [r.x, r.y, r.width, r.height] {
        check_coord(length)?;
    }
    let [x, y, w, h] = [r.x, height - r.y - r.height, r.width, r.height].map(|n| fmt_milli(milli_points(n)));
    Ok(format!("{x} {y} {w} {h} re f\n"))
}

/// An image fills the unit square, which the matrix makes as large as `r`.
fn picture(height: i64, r: &Rect, name: &str) -> Result<String, TextError> {
    for length in [r.x, r.y, r.width, r.height] {
        check_coord(length)?;
    }
    let [x, y, w, h] = [r.x, height - r.y - r.height, r.width, r.height].map(|n| fmt_milli(milli_points(n)));
    Ok(format!("q\n{w} 0 0 {h} {x} {y} cm /{name} Do\nQ\n"))
}

/// Round absolute edges so adjacent frames share a boundary even at fractional points.
fn clip(height: i64, r: &Rect) -> Result<String, TextError> {
    if r.width <= 0 || r.height <= 0 {
        return Err(TextError::Limit { what: "non-positive clip size" });
    }
    // Page height and all four components are bounded before adding or subtracting.
    for n in [r.x, r.y, r.width, r.height] {
        check_coord(n)?;
    }
    let edges = [r.x, height - r.y - r.height, r.x + r.width, height - r.y];
    for edge in edges {
        check_coord(edge)?;
    }
    let [left, bottom, right, top] = edges.map(milli_points);
    let [x, y, w, h] = [left, bottom, right - left, top - bottom].map(fmt_milli);
    Ok(format!("q\n{x} {y} {w} {h} re W n\n"))
}

pub(crate) fn content(page: &LaidPage, fonts: &Fonts, pictures: &Names) -> Result<Vec<u8>, TextError> {
    check_coord(page.height)?;
    let mut out = Vec::new();
    for b in &page.boxes {
        if b.clip {
            out.extend_from_slice(clip(page.height, &b.rect)?.as_bytes());
        }
        for item in &b.items {
            match item {
                Item::Tone(tone) => out.extend_from_slice(match tone {
                    Tone::Black => b"0 g\n",
                    Tone::Grey => b"0.4 g\n",
                    Tone::Light => b"0.9 g\n",
                }),
                Item::Rule(rect) => out.extend_from_slice(rule(page.height, rect)?.as_bytes()),
                Item::Picture { rect, png } => {
                    let name =
                        pictures.get(&png.digest).ok_or(TextError::Limit { what: "a picture without a name" })?;
                    out.extend_from_slice(picture(page.height, rect, name)?.as_bytes());
                }
                Item::Line { x, y, runs } => {
                    check_coord(*y)?;
                    let mut x = *x;
                    for run in runs {
                        let (name, subset) = fonts
                            .get(&run.font)
                            .ok_or_else(|| TextError::FontUnknown { font: run.font.as_str().to_owned() })?;
                        out.extend_from_slice(&text_object(name, subset, run, x, page.height - y)?);
                        x = run
                            .glyphs
                            .iter()
                            .try_fold(x, |pos, g| pos.checked_add(g.advance_um))
                            .ok_or(TextError::Limit { what: "text advance overflow" })?;
                    }
                }
            }
        }
        if b.clip {
            out.extend_from_slice(b"Q\n");
        }
    }
    Ok(out)
}
