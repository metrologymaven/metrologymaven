//! Draws the items of a laid-out page as a PDF content stream. Spec node `RPT.OUTPUT.PDF.DRAW`.
//!
//! The texts are those of [`crate::layout`], which takes them unchanged from the formatter; nothing here
//! formats, rounds or converts a value.

use crate::layout::{Item, LaidPage, Rect};
use crate::text::pdf::{fmt_milli, milli_points, text_object};
use crate::text::{FontId, Subset, TextError};
use std::collections::BTreeMap;

/// The subset and the resource name of each font.
pub(crate) type Fonts = BTreeMap<FontId, (String, Subset)>;

/// `re` with its operands: PDF counts from the bottom left corner of the page.
fn rectangle(page: &LaidPage, r: &Rect) -> String {
    let [x, y, w, h] = [r.x, page.height - r.y - r.height, r.width, r.height].map(|n| fmt_milli(milli_points(n)));
    format!("{x} {y} {w} {h} re")
}

pub(crate) fn content(page: &LaidPage, fonts: &Fonts) -> Result<Vec<u8>, TextError> {
    let mut out = Vec::new();
    for b in &page.boxes {
        if b.clip {
            out.extend_from_slice(format!("q\n{} W n\n", rectangle(page, &b.rect)).as_bytes());
        }
        for item in &b.items {
            match item {
                Item::Rule(rect) => out.extend_from_slice(format!("{} f\n", rectangle(page, rect)).as_bytes()),
                Item::Line { x, y, runs } => {
                    let mut x = *x;
                    for run in runs {
                        let (name, subset) = fonts
                            .get(&run.font)
                            .ok_or_else(|| TextError::FontUnknown { font: run.font.as_str().to_owned() })?;
                        out.extend_from_slice(&text_object(name, subset, run, x, page.height - y)?);
                        x += run.advance_um();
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
