//! Renderer-facing plan and its stable encoding. Row numbers are zero-based throughout.

use super::Overflow;
use crate::doc::model::obj;
use crate::doc::{BlockId, PageId};
use crate::layout::frame::BlockFrame;
use crate::layout::page::{LayoutError, Length};
use fid_canon::CValue;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    pub block: BlockId,
    /// Half-open range of original rows. Ranges partition the block in order.
    pub rows: Range<u32>,
    /// Draw rows `0..repeat_header_rows` above the original rows on this page.
    pub repeat_header_rows: u32,
    /// The drawing area can be shorter than an authored frame after clipping at a body edge.
    pub frame: BlockFrame,
    /// A single row exceeds the entire printable body and must be clipped.
    pub clipped: bool,
}

impl Fragment {
    fn to_value(&self) -> CValue {
        obj([
            ("block", CValue::Str(self.block.uuid().to_string())),
            (
                "rows",
                obj([
                    ("start", CValue::Str(self.rows.start.to_string())),
                    ("end", CValue::Str(self.rows.end.to_string())),
                ]),
            ),
            ("repeat_header_rows", CValue::Str(self.repeat_header_rows.to_string())),
            ("frame", self.frame.to_value()),
            ("clipped", CValue::Bool(self.clipped)),
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPage {
    /// Continuations use the originating page's effective layout, including overrides.
    pub source_page: PageId,
    pub fragments: Vec<Fragment>,
}

impl PlannedPage {
    fn to_value(&self) -> CValue {
        obj([
            ("source_page", CValue::Str(self.source_page.uuid().to_string())),
            ("fragments", CValue::Arr(self.fragments.iter().map(Fragment::to_value).collect())),
        ])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowWarning {
    BlockOverflow(Overflow),
    RowTooTall { page: PageId, block: BlockId, row: u32, height: Length },
}

impl FlowWarning {
    pub fn code(&self) -> &'static str {
        match self {
            Self::BlockOverflow(w) => w.code(),
            Self::RowTooTall { .. } => "report.row_too_tall",
        }
    }

    pub fn to_value(&self) -> CValue {
        match self {
            Self::BlockOverflow(w) => w.to_value(),
            Self::RowTooTall { page, block, row, height } => obj([
                ("code", CValue::Str(self.code().into())),
                ("block", CValue::Str(block.uuid().to_string())),
                ("page", CValue::Str(page.uuid().to_string())),
                ("row", CValue::Str(row.to_string())),
                ("height", CValue::Str(height.to_string())),
            ]),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PagePlan {
    pub pages: Vec<PlannedPage>,
    pub warnings: Vec<FlowWarning>,
}

impl PagePlan {
    pub fn to_value(&self) -> CValue {
        obj([
            ("pages", CValue::Arr(self.pages.iter().map(PlannedPage::to_value).collect())),
            ("warnings", CValue::Arr(self.warnings.iter().map(FlowWarning::to_value).collect())),
        ])
    }

    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, LayoutError> {
        fid_canon::to_canonical_bytes(&self.to_value()).map_err(|_| LayoutError::StoreInvalid("page plan"))
    }
}
