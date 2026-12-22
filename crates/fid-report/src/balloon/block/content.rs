//! What a `drawing` block shows when its report is generated.

use super::payload::DrawingPayload;
use crate::balloon::auto_text::SheetRect;
use crate::balloon::register::BalloonRegister;
use crate::balloon::sheet::{round_half_even_u128, SheetId, SheetInfo, SheetPoint};
use crate::doc::kind::PayloadError;
use crate::doc::model::obj;
use crate::doc::ReportError;
use crate::fmt::Catalog;
use crate::layout::frame::BlockFrame;
use crate::tmpl::slot::Outcome;
use fid_canon::CValue;
use fid_gdt::chars::dprof::CharId;
use fid_store::cas::BlobRef;
use std::collections::BTreeMap;

fn int(n: impl ToString) -> CValue {
    CValue::Str(n.to_string())
}

/// A place in the frame of the block, from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockPoint {
    pub x: i64,
    pub y: i64,
}

impl BlockPoint {
    pub fn to_value(self) -> CValue {
        obj([("x", int(self.x)), ("y", int(self.y))])
    }
}

/// The exact map from the sheet to the frame: `x' = (num * x + dx) / den`, and the same for `y`
/// with `dy`, in lowest terms. Only a mapped point is rounded, half to even, once (REQ-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transform {
    pub num: i128,
    pub den: i128,
    pub dx: i128,
    pub dy: i128,
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

impl Transform {
    /// Puts the centre of `region` on the centre of the frame (REQ-007). All inputs are lengths
    /// of at most 10^7, so that no product here comes near the limits of `i128`.
    fn new(region: SheetRect, (w, h): (i64, i64), payload: &DrawingPayload) -> Transform {
        let [x0, y0, x1, y1, w, h] = [region.x0, region.y0, region.x1, region.y1, w, h].map(i128::from);
        let (rw, rh) = (x1 - x0, y1 - y0);
        let (num, den) = match payload.scale {
            Some(s) => (i128::from(s.num()), i128::from(s.den())),
            None if w * rh <= h * rw => (w, rw),
            None => (h, rh),
        };
        // Twice the scale's terms, because the middle may lie on a half.
        let (dx, dy) = (w * den - (x0 + x1) * num, h * den - (y0 + y1) * num);
        let (num, den) = (2 * num, 2 * den);
        let g = [num, dx, dy].into_iter().fold(den, gcd).max(1);
        Transform { num: num / g, den: den / g, dx: dx / g, dy: dy / g }
    }

    /// `None` if the result is not an `i64`.
    pub fn map(&self, p: SheetPoint) -> Option<BlockPoint> {
        let axis = |c: i64, d: i128| {
            let n = i128::from(c).checked_mul(self.num)?.checked_add(d)?;
            let size = i128::try_from(round_half_even_u128(n.unsigned_abs(), self.den.unsigned_abs())).ok()?;
            i64::try_from(if n < 0 { -size } else { size }).ok()
        };
        Some(BlockPoint { x: axis(p.x, self.dx)?, y: axis(p.y, self.dy)? })
    }

    pub fn to_value(&self) -> CValue {
        obj([("den", int(self.den)), ("dx", int(self.dx)), ("dy", int(self.dy)), ("num", int(self.num))])
    }
}

/// The size of the balloons on paper. It does not change with the scale of the sheet, so that
/// the numbers stay readable. These are the built-in values until `UX.REPORT` publishes a style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphStyle {
    /// Half the height of a balloon, and its radius while it is a circle.
    pub radius: i64,
    /// Type size of the number (the default is 8 pt).
    pub type_size: i64,
    /// Width of one digit of the number.
    pub digit_width: i64,
    /// Width of the outline and of the leader.
    pub line_width: i64,
}

/// Most digits that fit in a circle; a longer number makes the balloon wider.
const DIGITS_IN_CIRCLE: i64 = 3;

impl GlyphStyle {
    pub const DEFAULT: GlyphStyle = GlyphStyle { radius: 350, type_size: 283, digit_width: 160, line_width: 25 };

    /// Half the width of the balloon for `number`: the radius, or more if it is a pill.
    fn half_width(&self, number: u32) -> i64 {
        let digits = i64::from(number.checked_ilog10().unwrap_or(0)) + 1;
        self.radius + (digits - DIGITS_IN_CIRCLE).max(0) * self.digit_width / 2
    }

    pub fn to_value(&self) -> CValue {
        obj([
            ("digit_width", int(self.digit_width)),
            ("line_width", int(self.line_width)),
            ("radius", int(self.radius)),
            ("type_size", int(self.type_size)),
        ])
    }
}

/// A decision as a colour role and a symbol of `design/tokens/status.json` and a word of the
/// catalogue, so that it can be read without the colour (REQ-003).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeMark {
    pub colour_role: &'static str,
    pub symbol: &'static str,
    pub label: String,
}

impl OutcomeMark {
    /// `None` is a characteristic without a result.
    pub fn new(outcome: Option<Outcome>, catalog: &Catalog) -> OutcomeMark {
        let (colour_role, symbol, key) = match outcome {
            Some(Outcome::Conforms) => ("status.conforms", "state.conforms", "report.outcome.conforms"),
            Some(Outcome::Nonconforms) => ("status.nonconforms", "state.nonconforms", "report.outcome.nonconforms"),
            Some(Outcome::Indeterminate) => {
                ("status.indeterminate", "state.indeterminate", "report.outcome.indeterminate")
            }
            Some(Outcome::NotDecidable) => {
                ("status.not-decidable", "state.not-decidable", "report.outcome.not_decidable")
            }
            None => ("status.not-evaluated", "state.not-evaluated", "report.outcome.not_evaluated"),
        };
        OutcomeMark { colour_role, symbol, label: catalog.text(key).to_string() }
    }

    pub fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_string());
        obj([("colour_role", text(self.colour_role)), ("label", text(&self.label)), ("symbol", text(self.symbol))])
    }
}

/// One balloon as vectors (REQ-004): a leader from `anchor` to `label` if there is one, over it
/// a filled shape with its centre at `label`, and in it the number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glyph {
    pub number: u32,
    pub anchor: BlockPoint,
    pub label: BlockPoint,
    pub leader: bool,
    /// Half the width of the shape. More than the style's radius makes a pill of it.
    pub half_width: i64,
    pub outcome: Option<OutcomeMark>,
}

impl Glyph {
    pub fn to_value(&self) -> CValue {
        obj([
            ("anchor", self.anchor.to_value()),
            ("half_width", int(self.half_width)),
            ("label", self.label.to_value()),
            ("leader", CValue::Bool(self.leader)),
            ("number", int(self.number)),
            ("outcome", self.outcome.as_ref().map_or(CValue::Null, OutcomeMark::to_value)),
        ])
    }
}

/// Why a balloon of the sheet has no glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOut {
    /// Its anchor is not in the crop (REQ-005).
    OutsideCrop,
    /// At the fixed scale its anchor is not in the frame (REQ-008).
    OutsideFrame,
    /// Its anchor is not on the sheet, whose size was changed after it was placed (REQ-012).
    OutsideSheet,
    /// Its anchor is in the frame, but no part of the balloon is (REQ-011).
    LabelOutsideFrame,
}

impl LeftOut {
    pub const fn as_str(self) -> &'static str {
        match self {
            LeftOut::OutsideCrop => "outside_crop",
            LeftOut::OutsideFrame => "outside_frame",
            LeftOut::OutsideSheet => "outside_sheet",
            LeftOut::LabelOutsideFrame => "label_outside_frame",
        }
    }
}

/// The content of a `drawing` block. `glyphs`, `excluded` and `cut` go up by number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawingContent {
    pub sheet: SheetId,
    /// The image of a scanned sheet. `None` for a PDF, which the renderer finds by the sheet.
    pub image: Option<BlobRef>,
    /// The part of the sheet to show. At a fixed scale it may be larger than the frame, which
    /// cuts it off.
    pub region: SheetRect,
    /// Width and height of the frame.
    pub frame: (i64, i64),
    pub transform: Transform,
    pub style: GlyphStyle,
    pub glyphs: Vec<Glyph>,
    /// Balloons of the sheet that are not shown, and why.
    pub excluded: Vec<(u32, LeftOut)>,
    /// Balloons of which the frame shows only a part.
    pub cut: Vec<u32>,
}

impl DrawingContent {
    pub fn to_value(&self) -> CValue {
        let image =
            self.image.map(|b| obj([("digest", CValue::Str(b.digest.as_str().to_string())), ("size", int(b.size))]));
        let excluded =
            |(n, why): &(u32, LeftOut)| obj([("number", int(n)), ("reason", CValue::Str(why.as_str().into()))]);
        obj([
            ("cut", CValue::Arr(self.cut.iter().map(int).collect())),
            ("excluded", CValue::Arr(self.excluded.iter().map(excluded).collect())),
            ("frame", obj([("h", int(self.frame.1)), ("w", int(self.frame.0))])),
            ("glyphs", CValue::Arr(self.glyphs.iter().map(Glyph::to_value).collect())),
            ("image", image.unwrap_or(CValue::Null)),
            ("region", self.region.to_value()),
            ("sheet", CValue::Str(self.sheet.to_string())),
            ("style", self.style.to_value()),
            ("transform", self.transform.to_value()),
        ])
    }
}

/// The state that a block is resolved against: that of the journal head for which the report is
/// generated (REQ-002).
#[derive(Clone, Copy)]
pub struct Sources<'a> {
    pub register: &'a BalloonRegister,
    pub sheets: &'a dyn SheetInfo,
    /// The decision on each characteristic that has a result.
    pub outcomes: &'a BTreeMap<CharId, Outcome>,
    pub catalog: &'a Catalog,
}

/// The content of a block with this payload in this frame. The same input gives the same
/// content. Only the size of the frame matters, not its place on the page.
pub fn resolve(payload: &DrawingPayload, frame: &BlockFrame, from: Sources<'_>) -> Result<DrawingContent, ReportError> {
    let refuse = |field, reason| ReportError::InvalidBlockPayload(PayloadError::new(field, reason));
    frame.check().map_err(|_| refuse("/frame", "bad_size"))?;
    let region = payload.region(from.sheets)?;
    let revision = from.sheets.revision(payload.sheet).ok_or_else(|| refuse("/sheet", "no_such_sheet"))?;
    let on_sheet = from.sheets.bounds(payload.sheet).map(|(w, h)| SheetRect::new(0, 0, w, h));
    let (w, h) = (frame.w, frame.h);
    let style = GlyphStyle::DEFAULT;
    let mut out = DrawingContent {
        sheet: payload.sheet,
        image: from.sheets.image(payload.sheet),
        region,
        frame: (w, h),
        transform: Transform::new(region, (w, h), payload),
        style,
        glyphs: Vec::new(),
        excluded: Vec::new(),
        cut: Vec::new(),
    };
    for b in from.register.list(revision).into_iter().filter(|b| b.sheet == payload.sheet) {
        let inside = |r: SheetRect| (r.x0..=r.x1).contains(&b.anchor.x) && (r.y0..=r.y1).contains(&b.anchor.y);
        if !on_sheet.is_some_and(inside) {
            out.excluded.push((b.number, LeftOut::OutsideSheet));
            continue;
        }
        if !inside(region) {
            out.excluded.push((b.number, LeftOut::OutsideCrop));
            continue;
        }
        let map = |p| out.transform.map(p).ok_or_else(|| refuse("/scale", "too_large"));
        let (anchor, label) = (map(b.anchor)?, map(b.label)?);
        if !(0..=w).contains(&anchor.x) || !(0..=h).contains(&anchor.y) {
            out.excluded.push((b.number, LeftOut::OutsideFrame));
            continue;
        }
        let half_width = style.half_width(b.number);
        let gone = |c: i64, half: i64, side: i64| c <= -half || c >= side + half;
        if gone(label.x, half_width, w) || gone(label.y, style.radius, h) {
            out.excluded.push((b.number, LeftOut::LabelOutsideFrame));
            continue;
        }
        let fits = |c: i64, half: i64, side: i64| (half..=side - half).contains(&c);
        if !fits(label.x, half_width, w) || !fits(label.y, style.radius, h) {
            out.cut.push(b.number);
        }
        let outcome = || OutcomeMark::new(from.outcomes.get(&b.characteristic).copied(), from.catalog);
        out.glyphs.push(Glyph {
            number: b.number,
            anchor,
            label,
            leader: payload.show_leaders,
            half_width,
            outcome: payload.outcome_marking.then(outcome),
        });
    }
    Ok(out)
}
