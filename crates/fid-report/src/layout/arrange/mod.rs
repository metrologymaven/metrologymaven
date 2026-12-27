//! Selection geometry, page-local groups and stacking order (RPT.DESIGN.PLACE.ARRANGE).
//! The document is borrowed read-only. All changes live in [`ReportFrames`].

mod geometry;
#[cfg(test)]
mod tests;

use crate::doc::model::obj;
use crate::doc::{is_v7, BlockId, PageId, Report, MAX_BLOCKS};
use crate::layout::edit::Edit;
use crate::layout::frame::ReportFrames;
use crate::layout::page::{LayoutError, ReportLayout};
use fid_canon::CValue;
use fid_project::Uuid;
use std::collections::BTreeSet;

fn invalid(field: &'static str, reason: &'static str) -> LayoutError {
    LayoutError::LayoutInvalid { field, reason }
}

/// Resolve the live selection in one pass over the report. A stale frame alone
/// does not establish membership, and a block cannot be selected twice.
fn selection(report: &Report, blocks: &[Uuid], min: usize) -> Result<(PageId, BTreeSet<BlockId>), LayoutError> {
    if blocks.len() < min {
        return Err(invalid("blocks", "too_few"));
    }
    if blocks.len() > MAX_BLOCKS {
        return Err(invalid("blocks", "too_many"));
    }
    let mut wanted: BTreeSet<_> = blocks.iter().copied().collect();
    if wanted.len() != blocks.len() {
        return Err(invalid("blocks", "duplicate"));
    }
    let mut page_id = None;
    let mut members = BTreeSet::new();
    for page in report.pages() {
        for block in page.blocks() {
            if wanted.remove(&block.id().uuid()) {
                if page_id.is_some_and(|id| id != page.id()) {
                    return Err(invalid("blocks", "different_pages"));
                }
                page_id = Some(page.id());
                members.insert(block.id());
            }
        }
        if wanted.is_empty() {
            return Ok((page.id(), members));
        }
    }
    let missing = wanted.first().ok_or(invalid("blocks", "too_few"))?;
    Err(LayoutError::NotFound(*missing))
}

/// Check membership before observing a new group ID and again on exact replay.
pub(crate) fn group_members(
    report: &Report,
    frames: &ReportFrames,
    blocks: &[Uuid],
) -> Result<BTreeSet<BlockId>, LayoutError> {
    let (_, members) = selection(report, blocks, 2)?;
    if frames.groups.values().any(|existing| !members.is_disjoint(existing)) {
        return Err(invalid("blocks", "already_grouped"));
    }
    Ok(members)
}

/// Apply a single arrangement operation to the proposed state. Preview, commit
/// and replay use the same geometry and ordering rules.
pub fn apply(
    report: &Report,
    layout: &ReportLayout,
    frames: &mut ReportFrames,
    edit: &Edit,
) -> Result<CValue, LayoutError> {
    match edit {
        Edit::Align { blocks, mode, reference } => {
            let (page, ids) = selection(report, blocks, 1)?;
            let body = match reference.as_str() {
                "selection" => None,
                "body" => Some(layout.effective(&page).0.check()?),
                _ => return Err(invalid("reference", "unknown")),
            };
            let mut selected = Vec::with_capacity(ids.len());
            for id in ids {
                let frame = frames.get(&id).ok_or(invalid("blocks", "no_frame"))?;
                frame.check()?;
                selected.push((id, frame));
            }
            geometry::align(&mut selected, mode, body)?;
            for (_, frame) in &selected {
                frame.check()?;
            }
            let result = CValue::Obj(selected.iter().map(|(b, f)| (b.uuid().to_string(), f.to_value())).collect());
            frames.frames.extend(selected);
            Ok(obj([("frames", result)]))
        }
        Edit::Group { blocks, group } => {
            let members = group_members(report, frames, blocks)?;
            if !is_v7(group) {
                return Err(invalid("group", "not_uuid_v7"));
            }
            if report.knows_id(group) || frames.groups.contains_key(group) {
                return Err(invalid("group", "duplicate"));
            }
            frames.groups.insert(*group, members);
            Ok(obj([("group", CValue::Str(group.to_string()))]))
        }
        Edit::Ungroup { group } => {
            frames.groups.remove(group).ok_or(LayoutError::NotFound(*group))?;
            Ok(obj([("group", CValue::Null)]))
        }
        Edit::Order { block, op } => {
            let page = report
                .pages()
                .iter()
                .find(|p| p.blocks().iter().any(|b| b.id().uuid() == *block))
                .ok_or(LayoutError::NotFound(*block))?;
            let mut order = frames.ordered_blocks(page);
            reorder(&mut order, *block, op)?;
            let result = CValue::Arr(order.iter().copied().map(BlockId::to_value).collect());
            frames.z_order.insert(page.id(), order);
            Ok(obj([("z_order", result)]))
        }
        Edit::Break { .. } => Err(invalid("action", "not_arrangement")),
    }
}

/// Back-to-front, with one-step moves stopping at the boundary. The source
/// exists and the destination is at most the length after removal.
fn reorder(order: &mut Vec<BlockId>, block: Uuid, op: &str) -> Result<(), LayoutError> {
    let at = order.iter().position(|id| id.uuid() == block).ok_or(LayoutError::NotFound(block))?;
    let last = order.len() - 1;
    let target = match op {
        "front" => last,
        "back" => 0,
        "forward" => (at + 1).min(last),
        "backward" => at.saturating_sub(1),
        _ => return Err(invalid("op", "unknown")),
    };
    let moved = order.remove(at);
    order.insert(target, moved);
    Ok(())
}
