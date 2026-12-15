//! Overflow and row flow for preview and export (`RPT.DESIGN.PLACE.FLOW`).
//! Frames are body-relative, so the page margins never enter the comparisons.
//! The renderer owns measurement. This module only consumes integer heights.

mod paginate;
mod plan;

pub use paginate::{paginate, MeasureError, RowMeasure};
pub use plan::{FlowWarning, Fragment, PagePlan, PlannedPage};

use crate::doc::model::obj;
use crate::doc::{BlockId, PageId, Report};
use crate::layout::frame::{BlockFrame, ReportFrames};
use crate::layout::page::{LayoutError, Length, Rect, ReportLayout};
use fid_canon::CValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BreakMode {
    #[default]
    Continue,
    NewPageBefore,
    KeepTogether,
}

impl BreakMode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Continue => "continue_on_next_page",
            Self::NewPageBefore => "new_page_before",
            Self::KeepTogether => "keep_together",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "continue_on_next_page" => Some(Self::Continue),
            "new_page_before" => Some(Self::NewPageBefore),
            "keep_together" => Some(Self::KeepTogether),
            _ => None,
        }
    }
}

/// Blocks without an explicit rule continue with no repeated header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BreakRule {
    pub mode: BreakMode,
    pub repeat_header_rows: u32,
}

fn invalid(field: &'static str, reason: &'static str) -> LayoutError {
    LayoutError::LayoutInvalid { field, reason }
}

impl BreakRule {
    pub fn to_value(&self) -> CValue {
        obj([
            ("mode", CValue::Str(self.mode.name().into())),
            ("repeat_header_rows", CValue::Str(self.repeat_header_rows.to_string())),
        ])
    }

    /// Exact stored form. In particular, no sign or leading zero is allowed on the count.
    pub fn from_value(v: &CValue) -> Result<Self, LayoutError> {
        let CValue::Obj(fields) = v else { return Err(invalid("rule", "not_object")) };
        if fields.len() != 2 {
            return Err(invalid("rule", "unexpected_keys"));
        }
        let mode = match fields.get("mode") {
            Some(CValue::Str(s)) => BreakMode::parse(s),
            _ => None,
        }
        .ok_or(invalid("mode", "unknown"))?;
        let repeat_header_rows = match fields.get("repeat_header_rows") {
            Some(CValue::Str(s)) if s.len() <= 10 => s.parse::<u32>().ok().filter(|n| n.to_string() == *s),
            _ => None,
        }
        .ok_or(invalid("repeat_header_rows", "invalid_count"))?;
        Ok(Self { mode, repeat_header_rows })
    }
}

/// Distances outside the body in 0.01 mm. All four sides are included in a single warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overflow {
    pub block: BlockId,
    pub page: PageId,
    pub left: Length,
    pub top: Length,
    pub right: Length,
    pub bottom: Length,
}

impl Overflow {
    fn of(block: BlockId, page: PageId, f: BlockFrame, body: Rect) -> Self {
        // The designer can inspect a frame before committing it. These operations are
        // exact for all validated geometry and cannot wrap for an invalid draft.
        Self {
            block,
            page,
            left: f.x.saturating_neg().max(0),
            top: f.y.saturating_neg().max(0),
            right: f.x.saturating_add(f.w).saturating_sub(body.width).max(0),
            bottom: f.y.saturating_add(f.h).saturating_sub(body.height).max(0),
        }
    }

    fn any(&self) -> bool {
        self.left > 0 || self.top > 0 || self.right > 0 || self.bottom > 0
    }

    pub const fn code(&self) -> &'static str {
        "report.block_overflow"
    }

    pub fn to_value(&self) -> CValue {
        obj([
            ("code", CValue::Str(self.code().into())),
            ("block", CValue::Str(self.block.uuid().to_string())),
            ("page", CValue::Str(self.page.uuid().to_string())),
            ("left", CValue::Str(self.left.to_string())),
            ("top", CValue::Str(self.top.to_string())),
            ("right", CValue::Str(self.right.to_string())),
            ("bottom", CValue::Str(self.bottom.to_string())),
        ])
    }
}

/// Checks placed blocks on each live page in paint order. Unplaced blocks have no
/// geometry to inspect here. Pagination requires every block to have a frame.
pub fn check_overflow(report: &Report, layouts: &ReportLayout, frames: &ReportFrames) -> Vec<Overflow> {
    let mut warnings = Vec::new();
    for page in report.pages() {
        let body = layouts.effective(&page.id()).0.body();
        for id in frames.ordered_blocks(page) {
            if let Some(frame) = frames.get(&id) {
                let warning = Overflow::of(id, page.id(), frame, body);
                if warning.any() {
                    warnings.push(warning);
                }
            }
        }
    }
    warnings
}
