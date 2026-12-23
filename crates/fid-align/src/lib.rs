//! The alignment element of Metrology Maven. Spec node `ALN.MODEL.ELEM`
//! (`spec/aln/model/elem/NODE.md`); every choice below is pinned in that node's Design.
//!
//! - [`element`]: the [`Alignment`] type, its RFC 8785 canonical form, strict decoding and
//!   its content digest (REQ-001, REQ-003).
//! - [`solver`]: the [`AlignmentSolver`] contract and the sorted [`SolverRegistry`] that
//!   recompute looks solvers up in, by exact algorithm ID and version (REQ-007).
//! - [`model`]: [`AlignmentModel`], the wrapper that turns a solver output into an element,
//!   registers its dependency edges, and recomputes alignments in place (REQ-002, REQ-004 to
//!   REQ-007).
//! - [`command`]: `align.list_alignments@1` and `align.get_alignment@1` (R0), with one handler
//!   behind the CLI and MCP forms so both return the same bytes (REQ-008).
//! - [`residuals`]: `align.get_residuals@1` (R0, spec node `ALN.QA.REPORT`), the paged read of
//!   an alignment's [`ResidualReport`] (built in the kernel crate `fid-align-solve`), and the
//!   [`ResidualStore`] that keeps reports by the ID an alignment's `report` reference names.
//! - [`diagnostics`]: `align.get_diagnostics@1` (R0, spec node `ALN.QA.COND`), the read of the
//!   conditioning diagnostics (computed by `fid_align_solve::diagnose`) and convergence history
//!   stored with an alignment's residual report.
//! - [`hier`]: alignment parent chain, mirror frames in `GEO.FRAME.TREE`, `compose_to_root`,
//!   `check_parent`, `align.set_parent@1` (W2) and transform invalidation (`ALN.MODEL.HIER.CHAIN`).
//! - [`runs`]: the one path of every solver command from its parameters to an alignment of a
//!   [`workspace::Workspace`]: solving, journaling, replay, restoring and recompute.
//! - [`active`]: the active alignment, `align.set_active@1` (W2, `ALN.MODEL.ACTIVE`) and the stamp an
//!   evaluation takes from it.
//! - [`library`]: saved ways to align, `align.save_alignment@1` and `align.recall_alignment@1` (W2,
//!   `ALN.MODEL.LIB`).
//! - [`compare`]: `align.compare_alignments@1` (R1, `ALN.QA.CMP`).
//! - [`scope`]: best-fit scope resolution, [`resolve_scope`] (R1, spec node `ALN.BFIT.LOCAL`):
//!   global or local selectors to the measured index set and reference patch set the ICP loop
//!   runs with, and their digests.
//!
//! Nothing here panics; every input is bounded and every refusal is a typed [`AlignError`].
//! No floating-point arithmetic happens in this crate: values are copied bit for bit.

pub mod active;
pub mod adopt;
pub mod command;
pub mod compare;
pub mod datum_gate;
pub mod diagnostics;
pub mod doubts;
pub mod element;
mod error;
pub mod hier;
pub mod library;
mod lineage;
pub mod marks;
pub mod matrix;
pub mod model;
pub mod names;
pub mod pairs;
pub mod residuals;
pub mod rps321;
pub mod rps_run;
pub mod runs;
pub mod scope;
pub mod solver;
pub mod statement;
mod store;
pub mod words;
pub mod workspace;

pub use active::{AlignmentStamp, SET_ACTIVE};
pub use adopt::{Adoption, Blocker, Change, Custody, ADOPT_ALIGNMENT};
pub use command::{
    command_defs, get_alignment, invoke_cli, invoke_cli_with, invoke_mcp, invoke_mcp_with, list_alignments,
    ActivityEntry, GetParams, ListParams, Surface, CLI_GET, CLI_LIST, GET_ALIGNMENT, LIST_ALIGNMENTS, MAX_PARAMS_BYTES,
    MAX_PARAMS_DEPTH, MCP_GET, MCP_LIST,
};
pub use compare::COMPARE_ALIGNMENTS;
pub use datum_gate::{
    resolve_datum_chain, DatumFeatureType, DatumModifier, DatumPrecedence, DatumRef, DialectContext, GateError,
    ResolvedDatum, ResolvedDatumChain,
};
pub use diagnostics::{get_diagnostics, DiagnosticsParams, CLI_DIAGNOSTICS, GET_DIAGNOSTICS, MCP_DIAGNOSTICS};
pub use element::{
    transform_from, Alignment, AlignmentStatus, ElementRef, InputRef, ParamSet, ParentRef, PrincipalKind, Provenance,
    ProvenanceState, ReportRef, MAX_ELEMENT_BYTES, MAX_INPUTS, MAX_PARAMS, MAX_PARAM_NAME, MAX_PRINCIPAL_BYTES,
};
pub use error::{AlignError, MAX_CODE_BYTES};
pub use hier::{
    chain_depth, check_parent, compose_to_root, invoke_set_parent_cli, invoke_set_parent_mcp, mirror_frame_id,
    replay_set_parent, set_parent, set_parent_command_def, sync_recompute_entry, update_alignment_transform,
    AlignmentHierarchy, HierError, MirrorFrame, ParentTarget, SetParentCommit, SetParentEvent, SetParentParams,
    SetParentResult, TransformUpdated, CLI_SET_PARENT, MAX_EVENT_BYTES, MAX_HIERARCHY_DEPTH, MCP_SET_PARENT,
    SET_PARENT,
};
pub use marks::{LIST_FRAMES, NOT_USABLE, OLD_321_ORIGIN, OLD_321_ORIGIN_WORDS};
pub use matrix::{
    invoke_set_matrix_cli, invoke_set_matrix_mcp, replay_set_matrix, set_matrix, set_matrix_command_def,
    ConversionRecord, SetMatrixCommit, SetMatrixError, SetMatrixEvent, SetMatrixForm, SetMatrixParams, TrsRotationSpec,
    CLI_SET_MATRIX, MAX_MATRIX_EVENT_BYTES, MAX_SOURCE_CHARS, MCP_SET_MATRIX, SET_MATRIX,
};
pub use model::{
    AlignmentModel, CreateRequest, Created, ElementLookup, RecomputeEntry, RecomputeItem, MAX_ALIGNMENTS,
    MAX_RECOMPUTE_NODES,
};
pub use pairs::{
    invoke_point_pairs_cli, invoke_point_pairs_mcp, replay_point_pairs, run_point_pairs, run_point_pairs_command_def,
    PointPairInput, RunPointPairsCommit, RunPointPairsError, RunPointPairsEvent, RunPointPairsParams,
    CLI_RUN_POINT_PAIRS, MAX_PAIRS, MAX_PAIRS_EVENT_BYTES, MCP_RUN_POINT_PAIRS, RUN_POINT_PAIRS,
};
pub use residuals::{
    get_residuals, ResidualStore, ResidualsParams, CLI_RESIDUALS, DEFAULT_PAGE, GET_RESIDUALS, MAX_PAGE, MCP_RESIDUALS,
};
pub use rps321::{
    invoke_321_cli, invoke_321_mcp, replay_321, run_321, run_321_command_def, Rps321Elements, Run321Commit,
    Run321Error, Run321Event, Run321Mode, Run321Params, CLI_RUN_321, MAX_321_EVENT_BYTES, MAX_RPS_ELEMENTS,
    MCP_RUN_321, RUN_321,
};
pub use scope::{
    resolve_scope, BestfitScope, ResolvedScope, ScopeError, ScopeSide, ScopeView, Selector, Side, MAX_INLINE_RANGES,
    MAX_INLINE_RANGES_TOTAL, MAX_QUERY_NODES, MAX_SELECTORS, MIN_POINTS, SCOPE_SCHEMA,
};
pub use solver::{AlignmentSolver, SolveStatus, SolverError, SolverOutput, SolverRegistry, MAX_SOLVERS};
pub use statement::FITS_ANOTHER_WAY;

/// The conditioning diagnostics (kernel crate `fid-align-solve`, ALN.QA.COND).
pub use fid_align_solve::{diagnose, AlignmentDiagnostics, CondError, CondWarning, Threshold, ThresholdBasis};
/// The residual report and its builder (kernel crate `fid-align-solve`, ALN.QA.REPORT).
pub use fid_align_solve::{
    Disposition, Entry, EntryKind, EntryRef, RejectReason, ReportBuilder, ReportError, ResidualReport, ResidualStats,
};
/// The frame transform type every alignment stores (GEO.FRAME.XFORM).
pub use fid_geo_frame::Transform;
/// The algorithm ID type (`module.feature.method@major.minor.patch`), shared with the kernel.
pub use fid_kci::AlgorithmId;
pub use workspace::WITH_UNIT;
