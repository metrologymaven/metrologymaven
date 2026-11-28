//! CAD assemblies and instance placement (spec node `GEO.CAD.ASSY`).
//!
//! - [`model`]: [`Instance`], [`InstancePath`], per-instance entity IDs, the sorted
//!   [`InstanceIndex`] and the [`InstanceView`] (`GEO.CAD.ASSY.MODEL`).
//! - [`flat`]: [`flatten`], an assembly tree turned into a [`FlattenPlan`] of placed
//!   instances, their frames and the rejected occurrences, with the placement checks of
//!   [`classify_placement`] (`GEO.CAD.ASSY.FLAT`).
//!
//! The commands (`GEO.CAD.ASSY.CMD`) are another leaf.

pub mod flat;
pub mod model;

pub use flat::{
    classify_placement, flatten, flatten_with, AsmNode, AssemblyTree, EmptyReason, FlatError, FlattenLimits,
    FlattenPlan, FrameParent, FrameSpec, Occurrence, Placement, PlacementError, PlacementReason, Rejected,
    COMPONENT_COST, INSTANCE_COST, MAX_ASSEMBLY_DEPTH, MAX_OCCURRENCES, MAX_PLAN_BYTES, MIN_SCALE_SQ, REJECTED_COST,
    UNIFORM_SCALE_TOL,
};
pub use model::{
    AssyModelError, BodyId, Instance, InstanceEntityId, InstanceId, InstanceIndex, InstanceIx, InstancePath,
    InstanceView, ASSY_NAMESPACE, MAX_INSTANCE_ENTITIES, MAX_PATH_DEPTH,
};
