//! Greedy row placement for a fixed-width frame (`RPT.DESIGN.PLACE.FLOW`).

use super::{invalid, BreakMode, BreakRule, FlowWarning, Fragment, Overflow, PagePlan, PlannedPage};
use crate::doc::{Block, BlockId, PageId, Report, MAX_PAGES};
use crate::layout::frame::{BlockFrame, ReportFrames};
use crate::layout::page::{LayoutError, Length, Rect, ReportLayout};
use std::collections::BTreeMap;

/// Measurement failures use the same typed errors as the rest of report layout.
pub type MeasureError = LayoutError;

/// The renderer measures once per block at the authored width. Heights include the
/// original headers and are positive integer counts of 0.01 mm, in row order.
pub trait RowMeasure {
    fn rows(&self, block: &Block, frame_width: Length) -> Result<Vec<Length>, MeasureError>;
}

/// Produce physical pages in source order. Ordinary blocks share the authored page in
/// z-order. A continuation gets its own body before the next source page, so it cannot
/// overwrite another block's frame. No document IDs are allocated or changed.
pub fn paginate(
    report: &Report,
    layouts: &ReportLayout,
    frames: &ReportFrames,
    measure: &dyn RowMeasure,
) -> Result<PagePlan, LayoutError> {
    let mut plan = PagePlan::default();
    for page in report.pages() {
        let source = page.id();
        let body = layouts.effective(&source).0.check()?;
        // Preserve deliberately empty document pages. Otherwise create a page
        // only when placing a fragment, including when the first row must move.
        if page.blocks().is_empty() {
            add_page(&mut plan, source)?;
            continue;
        }
        let mut flow = Flow { plan: &mut plan, source, body, anchor: None };
        let mut blocks: BTreeMap<_, _> = page.blocks().iter().map(|b| (b.id(), b)).collect();
        for id in frames.ordered_blocks(page) {
            let block = blocks.remove(&id).ok_or(invalid("z_order", "unexpected_block"))?;
            let frame = frames.get(&id).ok_or(invalid("frame", "no_frame"))?;
            frame.check()?;
            let rule = frames.breaks.get(&id).copied().unwrap_or_default();
            let heights = measure.rows(block, frame.w)?;
            flow.place(id, frame, rule, &heights)?;
        }
        if !blocks.is_empty() {
            return Err(invalid("z_order", "missing_block"));
        }
    }
    Ok(plan)
}

fn add_page(plan: &mut PagePlan, source_page: PageId) -> Result<usize, LayoutError> {
    let index = plan.pages.len();
    if index >= MAX_PAGES {
        return Err(invalid("pages", "too_many"));
    }
    plan.pages.push(PlannedPage { source_page, fragments: Vec::new() });
    Ok(index)
}

struct Flow<'a> {
    plan: &'a mut PagePlan,
    source: PageId,
    body: Rect,
    /// Page for authored positions. Later z-layers still belong here after a table splits.
    anchor: Option<usize>,
}

impl Flow<'_> {
    fn fragments(&mut self, index: usize) -> Result<&mut Vec<Fragment>, LayoutError> {
        self.plan.pages.get_mut(index).map(|p| &mut p.fragments).ok_or(LayoutError::StoreInvalid("page plan"))
    }

    fn place(
        &mut self,
        block: BlockId,
        frame: BlockFrame,
        rule: BreakRule,
        heights: &[Length],
    ) -> Result<(), LayoutError> {
        let count = u32::try_from(heights.len()).map_err(|_| invalid("rows", "too_many"))?;
        let headers = rule.repeat_header_rows.min(count);
        let mut header_height = 0;
        let mut total: Length = 0;
        for (i, &height) in heights.iter().enumerate() {
            if height <= 0 {
                return Err(invalid("row_height", "not_positive"));
            }
            total = total.checked_add(height).ok_or(invalid("rows", "height_overflow"))?;
            if i < headers as usize {
                header_height = total;
            }
        }

        let mut overflow = Overflow::of(block, self.source, frame, self.body);
        let keep = rule.mode == BreakMode::KeepTogether;
        if keep && total > self.body.height {
            // No body can keep these rows together. Warn once and split the group
            // so each printable row remains visible.
            overflow.bottom = overflow.bottom.max(total - self.body.height);
        }
        if overflow.any() {
            self.plan.warnings.push(FlowWarning::BlockOverflow(overflow));
        }

        let fresh = BlockFrame { y: 0, h: self.body.height, ..frame };
        let force = rule.mode == BreakMode::NewPageBefore;
        if force {
            self.anchor = None;
        }
        // The authored frame passed BlockFrame::check. Its visible intersection
        // with the body can be shorter than the minimum authored frame height.
        let y = frame.y.max(0);
        let h = (frame.y + frame.h).min(self.body.height) - y;
        let mut slot = if force { fresh } else { BlockFrame { y, h, ..frame } };
        let first = heights.first().copied().unwrap_or(0);
        let needed = if keep && total <= self.body.height { total } else { first };
        let mut target = if !heights.is_empty() && needed > slot.h {
            // Dedicated continuation. No other block may share a clipped row's page.
            slot = fresh;
            add_page(self.plan, self.source)?
        } else if let Some(anchor) = self.anchor {
            anchor
        } else {
            let index = add_page(self.plan, self.source)?;
            self.anchor = Some(index);
            index
        };
        if heights.is_empty() {
            let frame = if force { fresh } else { frame };
            self.fragments(target)?.push(Fragment { block, rows: 0..0, repeat_header_rows: 0, frame, clipped: false });
            return Ok(());
        }

        // Each pass consumes at least one original row. Repeating a header never
        // advances the original range. Do not repeat a partially placed header, or
        // one that would prevent the first pending row from fitting on an empty body.
        let mut rows = heights.iter().copied().peekable();
        let mut cursor = 0;
        while let Some(&next) = rows.peek() {
            if cursor > 0 {
                target = add_page(self.plan, self.source)?;
                slot = fresh;
            }
            let start = cursor;
            let mut repeat_header_rows = 0;
            let clipped = next > self.body.height;
            if clipped {
                self.plan.warnings.push(FlowWarning::RowTooTall {
                    page: self.source,
                    block,
                    row: cursor,
                    height: next,
                });
                rows.next();
                cursor += 1;
            } else {
                let mut space = slot.h;
                if start >= headers && header_height <= space - next {
                    repeat_header_rows = headers;
                    space -= header_height;
                }
                while let Some(height) = rows.next_if(|&height| height <= space) {
                    space -= height;
                    cursor += 1;
                }
            }
            if cursor == start {
                return Err(invalid("rows", "no_progress"));
            }
            self.fragments(target)?.push(Fragment {
                block,
                rows: start..cursor,
                repeat_header_rows,
                frame: slot,
                clipped,
            });
        }
        Ok(())
    }
}
