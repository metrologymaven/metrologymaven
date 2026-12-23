//! Fixed frames in resolved_report@1. All lengths are canonical signed decimal
//! strings in hundredths of a millimetre, relative to the body origin.

use super::{content, Block, Flow, Item, LaidBox, LayoutError, Rect, Section, Shaper, MAX_LENGTH, UM};
use fid_canon::CValue;
use std::collections::BTreeSet;

/// Mirrors the bounds of fid_report::layout::frame without pulling storage into wasm.
pub(super) fn read(id: &str, value: &CValue) -> Result<Option<Rect>, LayoutError> {
    if value == &CValue::Null {
        return Ok(None);
    }
    let invalid = || LayoutError::UnsupportedBlock { block: id.to_owned(), reason: "invalid designer frame".into() };
    let fields = content::object(value).map_err(|_| invalid())?;
    if fields.len() != 4 {
        return Err(invalid());
    }
    let length = |key, min| {
        let raw = content::text(fields, key).map_err(|_| invalid())?;
        let n = raw.parse::<i64>().map_err(|_| invalid())?;
        if !(min..=MAX_LENGTH).contains(&n) || n.to_string() != raw {
            return Err(invalid());
        }
        Ok(n * UM)
    };
    Ok(Some(Rect {
        x: length("x", -MAX_LENGTH)?,
        y: length("y", -MAX_LENGTH)?,
        width: length("width", 100)?,
        height: length("height", 100)?,
    }))
}

/// Measure with the same shaper, line breaks, signs and table rules as normal flow.
/// A frame owns exactly one box and cannot advance the surrounding page cursor.
pub(super) fn place(
    block: &Block,
    relative: Rect,
    section: &Section,
    chrome: Option<(usize, usize)>,
    shaper: &mut Shaper,
    overflow: &mut BTreeSet<String>,
) -> Result<LaidBox, LayoutError> {
    // Fixed placements refer to the authored body. A tall running header shifts
    // ordinary flow but must not move an explicitly placed box.
    let body = section.body(&super::Margins::default());
    let sheet = Rect { x: 0, y: 0, width: section.setup.width * UM, height: section.setup.height * UM };
    shaper.block.clone_from(&block.id);
    shaper.count(block.id.len().saturating_add(std::mem::size_of::<LaidBox>()))?;
    let rect = Rect { x: body.x + relative.x, y: body.y + relative.y, ..relative };
    let mut inner = Flow::endless(rect);
    match chrome {
        Some((n, total)) => inner.chrome(block, n, total, shaper)?,
        None => inner.block(std::slice::from_ref(block), shaper)?,
    }
    let bottom = rect.y + rect.height;
    let right = rect.x + rect.width;
    let area = if chrome.is_some() { sheet } else { body };
    let outside = rect.x < area.x || rect.y < area.y || right > area.x + area.width || bottom > area.y + area.height;
    let visible = right > 0 && bottom > 0 && rect.x < sheet.width && rect.y < sheet.height;
    let mut exceeded = outside || inner.y > bottom;
    // Part of the content is not on the sheet at all, as opposed to a frame that only leaves the body.
    let mut lost = rect.x < 0 || rect.y < 0 || inner.y > bottom.min(sheet.height);
    // Omit invisible text from both the font subset and the searchable PDF stream.
    // The painter applies the exact rectangular clip to the remaining glyphs.
    let items = inner
        .pages
        .into_iter()
        .flatten()
        .flat_map(|b| b.items)
        .filter_map(|item| match item {
            _ if !visible => None,
            Item::Line { x, y, ref runs } => {
                let end = runs.iter().fold(x, |a, r| a.saturating_add(r.advance_um()));
                exceeded |= end > right;
                lost |= end > right.min(sheet.width);
                // Style::baseline reserves one fifth of the em below the baseline.
                // Keep partially visible lines for the actual rectangular PDF clip.
                let size = runs.iter().map(|r| r.size_um).max().unwrap_or_default();
                let top = y - (size - size / 5);
                (top < bottom.min(sheet.height) && y + size / 5 > 0 && x < sheet.width && end > 0).then_some(item)
            }
            // The clip cuts off what of a picture is outside.
            Item::Tone(_) | Item::Picture { .. } => Some(item),
            Item::Rule(mut r) => {
                r.height = r.height.min(bottom - r.y);
                (r.height > 0).then_some(Item::Rule(r))
            }
        })
        .collect();
    // A clipped table would drop rows, and with them results that do not conform, from the page and
    // from its searchable text. A clipped text could keep a value and lose the note that calls it
    // claimed or provisional. The frame has to be larger.
    let refused = match &block.content {
        content::Content::Table(_) => Some("the table does not fit into its designer frame"),
        content::Content::Text { parts, notes, .. }
            if !notes.is_empty() || parts.iter().any(|p| matches!(p, content::Part::Whole(_))) =>
        {
            Some("the text has a value and does not fit into its designer frame")
        }
        content::Content::Text { .. } | content::Content::Picture(_) => None,
    };
    if let Some(reason) = refused.filter(|_| lost) {
        return Err(LayoutError::UnsupportedBlock { block: block.id.clone(), reason: reason.into() });
    }
    if exceeded {
        overflow.insert(block.id.clone());
    }
    Ok(LaidBox { block: block.id.clone(), rect, items, clip: true })
}
