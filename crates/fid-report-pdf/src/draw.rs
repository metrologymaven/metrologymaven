//! Draws the items of a laid-out page as a PDF content stream. Spec node `RPT.OUTPUT.PDF.DRAW`.
//!
//! The texts are those of [`crate::layout`], which takes them unchanged from the formatter; nothing here
//! formats, rounds or converts a value.

use crate::layout::{Item, LaidPage, Rect};
use crate::text::pdf::{check_coord, fmt_milli, milli_points, text_object};
use crate::text::{FontId, Subset, TextError};
use std::collections::BTreeMap;

/// The subset and the resource name of each font.
pub(crate) type Fonts = BTreeMap<FontId, (String, Subset)>;

/// `height` is the height of the page: PDF counts from the bottom left corner.
fn rule(height: i64, r: &Rect) -> Result<String, TextError> {
    for length in [r.x, r.y, r.width, r.height] {
        check_coord(length)?;
    }
    let [x, y, w, h] = [r.x, height - r.y - r.height, r.width, r.height].map(|n| fmt_milli(milli_points(n)));
    Ok(format!("{x} {y} {w} {h} re f\n"))
}

pub(crate) fn content(page: &LaidPage, fonts: &Fonts) -> Result<Vec<u8>, TextError> {
    let mut out = Vec::new();
    for item in page.boxes.iter().flat_map(|b| &b.items) {
        match item {
            Item::Rule(rect) => out.extend_from_slice(rule(page.height, rect)?.as_bytes()),
            Item::Line { x, y, runs } => {
                check_coord(*y)?;
                let mut x = *x;
                for run in runs {
                    let (name, subset) = fonts
                        .get(&run.font)
                        .ok_or_else(|| TextError::FontUnknown { font: run.font.as_str().to_owned() })?;
                    out.extend_from_slice(&text_object(name, subset, run, x, page.height - y)?);
                    // `text_object` refuses a start outside of the limits, so this sum stays small.
                    x += run.advance_um();
                }
            }
        }
    }
    Ok(out)
}
