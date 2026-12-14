//! The stored payload of a `drawing` block and its kind.

use crate::balloon::auto_text::SheetRect;
use crate::balloon::sheet::{SheetId, SheetInfo};
use crate::doc::kind::{BlockKind, PayloadError};
use crate::doc::model::{obj, BlockKindId, CanonicalJson};
use crate::doc::ReportError;
use fid_canon::CValue;

/// Kind ID of the block.
pub const DRAWING_KIND: &str = "drawing";
pub const DRAWING_VERSION: u32 = 1;

/// Largest number on either side of a [`Scale`].
pub const MAX_SCALE_TERM: u32 = 9999;

/// A fixed scale as a drawing states it: `1:2` shows 2 mm of the sheet as 1 mm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    num: u32,
    den: u32,
}

impl Scale {
    /// `None` unless both numbers are from 1 to [`MAX_SCALE_TERM`].
    pub fn new(num: u32, den: u32) -> Option<Scale> {
        let ok = |n| (1..=MAX_SCALE_TERM).contains(&n);
        (ok(num) && ok(den)).then_some(Scale { num, den })
    }

    /// Reads `1:2`. No signs, spaces or leading zeros.
    pub fn parse(text: &str) -> Option<Scale> {
        let term = |s: &str| {
            let plain = !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit());
            plain.then(|| s.parse().ok()).flatten()
        };
        let (num, den) = text.split_once(':')?;
        Scale::new(term(num)?, term(den)?)
    }

    pub fn num(self) -> u32 {
        self.num
    }

    pub fn den(self) -> u32 {
        self.den
    }

    fn to_text(self) -> String {
        format!("{}:{}", self.num, self.den)
    }
}

/// What a `drawing` block shows: `{crop, outcome_marking, scale, sheet, show_leaders}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawingPayload {
    pub sheet: SheetId,
    /// The part of the sheet to show; `None` is the whole sheet.
    pub crop: Option<SheetRect>,
    /// `None` fits the sheet or the crop into the frame of the block (REQ-007).
    pub scale: Option<Scale>,
    /// Mark each balloon with the decision on its characteristic (REQ-003).
    pub outcome_marking: bool,
    pub show_leaders: bool,
}

const KEYS: [&str; 5] = ["crop", "outcome_marking", "scale", "sheet", "show_leaders"];

fn fault(field: &str, reason: &'static str) -> PayloadError {
    PayloadError::new(field, reason)
}

impl DrawingPayload {
    pub fn to_value(&self) -> CValue {
        obj([
            ("crop", self.crop.map_or(CValue::Null, SheetRect::to_value)),
            ("outcome_marking", CValue::Bool(self.outcome_marking)),
            ("scale", self.scale.map_or(CValue::Null, |s| CValue::Str(s.to_text()))),
            ("sheet", CValue::Str(self.sheet.to_string())),
            ("show_leaders", CValue::Bool(self.show_leaders)),
        ])
    }

    /// The strict reader of [`DrawingPayload::to_value`]: every key is there and no other.
    pub fn from_value(v: &CValue) -> Result<DrawingPayload, PayloadError> {
        let CValue::Obj(m) = v else { return Err(fault("/", "not_an_object")) };
        if let Some(k) = m.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(fault(&format!("/{k}"), "unknown_field"));
        }
        let at = |k: &str| m.get(k).ok_or_else(|| fault(&format!("/{k}"), "missing"));
        let flag = |k: &str| match at(k)? {
            CValue::Bool(b) => Ok(*b),
            _ => Err(fault(&format!("/{k}"), "not_a_boolean")),
        };
        let sheet = match at("sheet")? {
            CValue::Str(s) => SheetId::parse(s).map_err(|_| fault("/sheet", "not_a_sheet_id"))?,
            _ => return Err(fault("/sheet", "not_a_sheet_id")),
        };
        let scale = match at("scale")? {
            CValue::Null => None,
            CValue::Str(s) => Some(Scale::parse(s).ok_or_else(|| fault("/scale", "not_a_scale"))?),
            _ => return Err(fault("/scale", "not_a_scale")),
        };
        let crop = match at("crop")? {
            CValue::Null => None,
            v => Some(crop(v)?),
        };
        let (outcome_marking, show_leaders) = (flag("outcome_marking")?, flag("show_leaders")?);
        Ok(DrawingPayload { sheet, crop, scale, outcome_marking, show_leaders })
    }

    /// The region of the sheet that the block shows. Fails if the sheet is not there or not
    /// ready, or if the crop is not inside it (REQ-006). Checked when the block is set and again
    /// when it is resolved, because the size of a scanned sheet can be changed.
    pub(super) fn region(&self, sheets: &dyn SheetInfo) -> Result<SheetRect, ReportError> {
        let refuse = |field, reason| Err(ReportError::InvalidBlockPayload(fault(field, reason)));
        let Some((w, h)) = sheets.bounds(self.sheet) else {
            let known = sheets.revision(self.sheet).is_some();
            return refuse("/sheet", if known { "sheet_not_ready" } else { "no_such_sheet" });
        };
        match self.crop {
            Some(c) if c.x0 >= c.x1 || c.y0 >= c.y1 => refuse("/crop", "empty"),
            Some(c) if c.x0 < 0 || c.y0 < 0 || c.x1 > w || c.y1 > h => refuse("/crop", "outside_the_sheet"),
            Some(c) => Ok(c),
            None => Ok(SheetRect::new(0, 0, w, h)),
        }
    }
}

fn crop(v: &CValue) -> Result<SheetRect, PayloadError> {
    let r = SheetRect::from_value(v).map_err(|_| fault("/crop", "not_a_rectangle"))?;
    // The reader of `SheetRect` puts swapped corners in order and takes other spellings.
    if r.to_value() != *v {
        return Err(fault("/crop", "not_a_rectangle"));
    }
    if r.x0 < 0 || r.y0 < 0 {
        return Err(fault("/crop", "outside_the_sheet"));
    }
    if r.x0 == r.x1 || r.y0 == r.y1 {
        return Err(fault("/crop", "empty"));
    }
    Ok(r)
}

/// The block kind `drawing`. Its payload has no value fields.
#[derive(Debug, Clone, Copy, Default)]
pub struct DrawingKind;

impl BlockKind for DrawingKind {
    fn id(&self) -> BlockKindId {
        BlockKindId::from_literal(DRAWING_KIND)
    }

    fn version(&self) -> u32 {
        DRAWING_VERSION
    }

    fn validate(&self, payload: &CanonicalJson) -> Result<(), PayloadError> {
        DrawingPayload::from_value(payload.value()).map(|_| ())
    }

    fn value_fields(&self, _: &CanonicalJson) -> Result<Vec<String>, PayloadError> {
        Ok(Vec::new())
    }
}
