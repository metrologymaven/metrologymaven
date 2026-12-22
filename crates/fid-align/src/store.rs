//! What every command that creates an alignment checks and stores in the same way.

use crate::element::{Alignment, AlignmentStatus, ParentRef};
use crate::error::AlignError;
use crate::hier::{chain_depth, HierError, MAX_HIERARCHY_DEPTH};
use crate::model::{AlignmentModel, MAX_ALIGNMENTS};
use crate::residuals::ResidualStore;
use fid_align_solve::ResidualReport;
use fid_dep::{EdgeIndex, EdgesSet};
use fid_uuid::Uuid;

/// The parent a new alignment may hang from: known, solved, and not at the depth limit.
pub(crate) fn usable_parent(model: &AlignmentModel, edges: &EdgeIndex, pid: Uuid) -> Result<ParentRef, AlignError> {
    if model.get(&pid).is_some_and(|parent| parent.status() != AlignmentStatus::Ok) {
        return Err(AlignError::ParentUnusable(pid));
    }
    recorded_parent(model, edges, pid)
}

/// The parent of a run that the journal has. It was usable then; whether it still counts as usable is not
/// for the replay to say.
pub(crate) fn recorded_parent(model: &AlignmentModel, edges: &EdgeIndex, pid: Uuid) -> Result<ParentRef, AlignError> {
    let parent = model.get(&pid).ok_or(AlignError::NotFound(pid))?;
    if !edges.contains(&pid) {
        return Err(AlignError::NotFound(pid));
    }
    let depth = chain_depth(model, pid).map_err(|e| match e {
        HierError::HierarchyTooDeep { depth } => AlignError::HierarchyTooDeep(depth),
        HierError::NotFound(id) => AlignError::NotFound(id),
        _ => AlignError::Internal("parent hierarchy invalid"),
    })? + 1;
    if depth > MAX_HIERARCHY_DEPTH {
        return Err(AlignError::HierarchyTooDeep(depth));
    }
    Ok(ParentRef { id: pid, digest: parent.digest() })
}

/// Refuses a new run before its ID is drawn if its alignment or its report would not fit. A replay
/// does not ask this: its report may be held already, which [`store_new`] accepts.
pub(crate) fn ensure_room(model: &AlignmentModel, reports: &ResidualStore) -> Result<(), AlignError> {
    if model.len() >= MAX_ALIGNMENTS {
        return Err(AlignError::InputLimit("alignments"));
    }
    if reports.len() >= MAX_ALIGNMENTS {
        return Err(AlignError::InputLimit("reports"));
    }
    Ok(())
}

/// Stores a new alignment, its edges and its report: all three or, on any error, none.
pub(crate) fn store_new(
    model: &mut AlignmentModel,
    edges: &mut EdgeIndex,
    reports: &mut ResidualStore,
    alignment: &Alignment,
    set: &EdgesSet,
    report: &ResidualReport,
) -> Result<(), AlignError> {
    // Everything that can be refused is checked before the first change.
    if model.len() >= MAX_ALIGNMENTS {
        return Err(AlignError::InputLimit("alignments"));
    }
    if model.get(&alignment.id()).is_some() {
        return Err(AlignError::IdCollision(alignment.id()));
    }
    let report_id = alignment.report().id;
    reports.check_insert(report_id, report)?;
    edges.apply(std::slice::from_ref(set)).map_err(AlignError::Edge)?;
    reports.insert(report_id, report.clone())?;
    model.insert_stored(alignment.clone())
}
