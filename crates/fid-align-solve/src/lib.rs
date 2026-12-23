//! Alignment kernel of Metrology Maven. Pure Rust, `f64` metres, single-threaded (except the
//! thread-count-independent correspondence search, `ALN.BFIT.ICP.CORR`, and surface provider,
//! `ALN.RPS.VECTOR.SURF`), no I/O, no `unsafe`;
//! floating-point primitives only through `fid-num` (KNP-1, CONSTITUTION §4).
//!
//! Modules land one spec leaf at a time; see `spec/aln/`. Implemented leaves:
//!
//! - `ALN.QA.REPORT`: [`report`], the one [`ResidualReport`] every alignment solver writes,
//!   its [`ReportBuilder`], the fixed-order statistics (RMS, weighted RMS, maximum absolute
//!   residual, used and rejected counts, all with units) and the report digest. The read
//!   command `align.get_residuals@1` lives in `fid-align` (engine layer), which stores
//!   reports next to the alignments that reference them.
//! - `ALN.BFIT.CONSTR`: [`constr`], degree-of-freedom locks in a named lock frame, the pose
//!   parameterisation and its reduced Jacobian, the lock certificate, and the per-point and
//!   per-region weight model, with the locks and weights digests.
//! - `ALN.QA.HIST`: [`hist`], the per-iteration [`ConvergenceHistory`] of iterative methods,
//!   its append-only [`HistoryRecorder`] (at most [`MAX_ITERATIONS`] rows, then
//!   `history_overflow`), the stopping criterion that fired and the certified final pose. The
//!   registry-manifest `convergence` block check and its documentation fragment live in
//!   `fid-xtask` (`convergence-check`, `convergence-doc`).
//! - `ALN.QA.COND`: [`cond`], [`diagnose`] of a free-parameter Jacobian: length-scaled
//!   singular values (fid-num QR and one-sided Jacobi SVD), the condition number, the weakest
//!   DoF and the `ill_conditioned` / `unobservable_dof` warnings, as [`AlignmentDiagnostics`]
//!   with the convergence history attached. The read command `align.get_diagnostics@1` lives
//!   in `fid-align`.
//! - `ALN.BFIT.STOP`: [`stop`], the best-fit [`StopCriteria`] with documented defaults and
//!   validation, the per-iteration [`StopMonitor`] and its [`Verdict`] naming the rule that
//!   fired, the mapping of a stopped run to status `not_converged` with the lowest-objective
//!   pose ([`StopOutcome`]), and the registry-manifest declaration [`STOP_CRITERIA_DECL`].
//! - `ALN.BFIT.ICP.METRIC`: [`icp`], [`build_rows`] of the point-to-point and point-to-plane
//!   metrics: weighted residual rows, their twist Jacobian reduced to the free columns through
//!   `ALN.BFIT.CONSTR`, and the metric's algorithm ID ([`Metric`]).
//! - `ALN.BFIT.ICP.CORR`: [`correspond`] in [`icp::corr`], the correspondence of every moved
//!   measured point on a mesh ([`fid_geo_dist::SignTarget`]) or CAD faces ([`CadReference`]):
//!   foot, outward unit normal (face normal, GEO.DIST.SIGN pseudo-normal at edges and
//!   vertices, CAD surface normal), entity and distance, or the reason there is none, filling
//!   [`Correspondences`]; byte-identical for any thread count. This is the one module that
//!   uses threads (scoped, through a block queue), with [`rps_surface`]; everything else is
//!   single-threaded.
//! - `ALN.BFIT.ICP.LOOP`: [`bestfit()`] in [`icp::bestfit`](mod@icp::bestfit), the surface best-fit loop and
//!   its R1 entry point: correspondences, the `KRN.OUT.POL` outlier policy (`fid-filter`) on
//!   the correspondence distances, the rows, the reduced step by fixed-block Householder QR,
//!   the certified pose update and the stop monitor, returning a [`BestfitOutput`] whose pose
//!   is final only when the run converged.
//! - `ALN.DATUM.DOF`: [`dof`], the degree-of-freedom accounting element-based and datum-system
//!   alignment share: the invariance subspace of each nominal feature ([`constrained_basis`]),
//!   the per-pair nominal and effective counts in priority order, the precedence projectors,
//!   the named free subspace and the unconstrained-DoF policy ([`accumulate`], [`DofAccount`]).
//! - `ALN.RPS.VECTOR.LOOP`: [`solve_vector_points`] in [`rps_vector`], the vector-point
//!   iterative locked-direction solve: a [`DeviationProvider`] (the discrete-hit
//!   [`HitProvider`]) re-evaluates each point's counterpart under the current pose, the kernel
//!   Gauss-Newton driver (`fid-solv`, QR steps) minimises the locked deviations along the
//!   nominal vectors, the rank check refuses fewer than six independent locks
//!   (`rps_dof_mismatch`), and the loop stops when the locked deviations stop changing.
//! - `ALN.RPS.VECTOR.SURF`: [`SurfaceProvider`] in [`rps_surface`], the measured-surface
//!   [`DeviationProvider`]: each point's nominal line, carried into the data frame by the
//!   current pose, is intersected with the measured mesh (GEO.DIST directional projection,
//!   nearest either side within the search length); none is `no_intersection`; a point-cloud
//!   source is refused; byte-identical for any thread count.
//! - `ALN.PRE.AMBIG`: [`filter_candidates`] in [`pre_ambig`], prealignment hints and ambiguity
//!   reporting: hint validation ([`validate_hints`]), removal of the candidates that violate
//!   the up-direction or allowed-axes hints (each with its reason), merging of candidates that
//!   differ only by a declared symmetry, deterministic ranking with every tie reported, and the
//!   `unique` / `ambiguous` / `chosen_by_user` outcome ([`AmbigOutcome`]), so a pose is never
//!   chosen silently.
//! - `ALN.PRE.GLOBAL.SAMPLE`: [`sample`](pre_sample::sample) in [`pre_sample`], prealignment
//!   down-sampling (one point per occupied voxel, seeded area sampling of meshes and CAD
//!   tessellations), principal-component normals oriented only when the sign is certified, and
//!   a 33-bin rigid-motion-invariant descriptor per sample (provisional, D-045), with
//!   `insufficient_data` below 100 measured samples.
//! - `ALN.RPS.LOCK`: [`rps_lock`], reference points with locked axes: the count and rank of the locks and the
//!   pose that meets six of them or balances more.
//! - `ALN.PRE.GLOBAL.HYPO`: [`pre_hypo`], pose hypotheses without a start: a seeded consensus over mutually
//!   nearest descriptors and the 24 matches of the principal axes.
//! - `ALN.PRE.GLOBAL.SCORE`: [`pre_score`], their refinement on the reference surface, the inlier score, the
//!   merging of equal poses and the ranked candidates.
//! - `ALN.DATUM.ELEM.LEVELS`: [`elements`], the alignment of features by priority, where a lower level moves
//!   only in the directions that the higher ones leave free.
//! - `ALN.BFIT.FEAT.SOLVE`: [`bestfit_features`] in [`feat_solve`], the weighted best-fit of features in 3D
//!   or in a working plane, with the refusal of feature sets that leave a direction open.
//! - `ALN.QA.CMP`: [`cmp`], how far two alignments are apart: the relative transform in closed form, the
//!   shift of an evaluation point in the frame of the first, the rotation angle and axis, the scale ratio.
//! - `ALN.BFIT.BENCH`: not in this library: the seeded best-fit accuracy and timing corpus, its
//!   harness and the generated results file are test utilities (`tests/bench/`, test
//!   `bfit_bench`), checked against the digests of the independent Python generator.

pub mod cmp;
pub mod cond;
pub mod constr;
pub mod dof;
pub mod elements;
pub mod feat_dev;
pub mod feat_solve;
pub mod hist;
pub mod icp;
pub mod matrix;
mod newton;
pub mod pairs;
mod pairs_locked;
pub mod pre_ambig;
pub mod pre_hypo;
pub mod pre_sample;
pub mod pre_score;
pub mod report;
pub mod rps321;
pub mod rps_lock;
pub mod rps_surface;
pub mod rps_vector;
pub mod stop;

pub use cmp::{compare, Comparison};
pub use cond::{
    diagnose, diagnose_reduced, AlignmentDiagnostics, Axis, CondError, CondWarning, MotionKind, PivotKind, Threshold,
    ThresholdBasis, WeakestDof, AXIS_COMPONENT, DEFAULT_ILL_THRESHOLD, MAX_COND_ROWS, MAX_SCALE_POINTS,
    UNOBSERVABLE_FLOOR, UNOBSERVABLE_GUARD,
};
pub use constr::{
    combined_weights, linearise, pose_from_params, reduced_jacobian, validate, verify_locks, CertifiedPose,
    ConstrError, ConstraintSet, Dof, DofLocks, FrameContext, Jacobian, Linearisation, LockFrameRef, RegionWeight,
    WeightInput, WeightSpec, B_MAX, LOCK_TOL,
};
pub use dof::{
    accumulate, constrained_basis, DofAccount, DofError, DofWarning, FeatureType, FreeDirective, FreeDof, Motion,
    NominalFeature, PairAccount, RadiusBasis, RuleBasis, Through, Twist, TwistBasis, UnconstrainedPolicy, DOF_NAME_TOL,
    DOF_NEAR_FACTOR, DOF_RANK_TOL, MAX_DOF_PAIRS,
};
// `feat_dev::{FeatureType, NominalFeature}` carry full per-type dimensions and are not the
// location-and-direction types of the same names that `dof` exports above, so they stay behind
// their module path.
pub use feat_dev::{
    deviation, perp_basis, DevError, DevLabel, DevOptions, Deviation, FeaturePair, FittedFeature, TwistJacobian, Vec3,
    WorkingPlane, MIN_DIR_NORM, WORKING_PLANE_TOL,
};
pub use feat_solve::{
    bestfit_features, FeatError, FeatMode, FeatOutput, FeatParams, FreeDirection, WeightedPair, FEATURES_ALGORITHM_ID,
};
pub use hist::{
    ConvergenceHistory, HistError, HistoryRecorder, IterationRow, Outcome, StoppedBy, MAX_CRITERION_BYTES,
    MAX_ITERATIONS,
};
pub use icp::{
    bestfit, build_rows, correspond, BestfitError, BestfitOutput, BestfitParams, CadReference, CorrError, CorrNote,
    CorrOptions, CorrOutput, CorrReason, CorrSummary, Correspondences, InputField, IterationStatus, LoopExclusion,
    LoopWarning, Metric, MetricError, NoteKind, OrientedFoot, OrientedReference, PointError, ProvisionalRule,
    Reference, Rows, Scope, BESTFIT_DETERMINISM, BESTFIT_SIDE_EFFECT, MAX_DISTANCE_FLOOR_M, MAX_DISTANCE_REL, MIN_ROWS,
    NORMAL_TOL, POINT_TO_PLANE_ALGORITHM_ID, POINT_TO_POINT_ALGORITHM_ID,
};
pub use matrix::{
    solve_matrix, MatrixError, MatrixInput, MatrixOrder, MatrixSolution, RotationInput, TransformDirection, DET_TOL,
    MATRIX_ALGORITHM_ID, ORTHONORMAL_TOL, QUAT_UNIT_TOL,
};
pub use pairs::{
    point_pairs_rigid, point_pairs_similarity, PairResidual, PairSolution, PairsError, SimilaritySolution,
    AMBIGUOUS_GAP_MIN, COLLINEAR_RATIO_MIN, MAX_LOCKED_ITERS, PAIRS_ALGORITHM_ID, SIMILARITY_ALGORITHM_ID,
};
pub use pre_ambig::{
    filter_candidates, validate_hints, AmbigError, AmbigKind, AmbigOptions, AmbigOutcome, PrealignHints, AMBIG_SCHEMA,
};
pub use report::{
    Disposition, Entry, EntryKind, EntryRef, EntryView, Length, LengthVec, RejectReason, ReportBuilder, ReportError,
    ResidualReport, ResidualStats, Unit, LAYOUT_TAG, LAYOUT_VERSION, MAX_ENTRIES, MAX_ITEM, MAX_REASONS,
    MAX_REASON_BYTES,
};
pub use rps321::{
    solve_321_elements, solve_321_three_points, DirectionSource, Hold321, Locus, Rps321Error, Rps321Solution,
    Rps321Tolerances, RpsElement, SignedAxis, DEFAULT_COLLINEAR_TOL_M, DEFAULT_PARALLEL_TOL_RAD,
    DEFAULT_TERTIARY_TOL_M, RPS321_ALGORITHM_ID, RPS321_ALGORITHM_ID_1_0,
};
pub use rps_surface::{
    MeasuredSource, SurfError, SurfaceEvaluation, SurfaceHit, SurfaceOutcome, SurfaceParams, SurfaceProvider,
    SurfaceProvisional, DEFAULT_SEARCH_LENGTH_M, NO_INTERSECTION, SURFACE_BLOCK, SURFACE_DETERMINISM,
    SURFACE_SIDE_EFFECT,
};
pub use rps_vector::{
    solve_vector_points, Counterpart, DeviationProvider, HitProvider, InnerSolve, PointResult, PointStatus,
    ProviderError, SourceRef, VectorError, VectorIteration, VectorMode, VectorOutput, VectorParams, VectorPoint,
    VectorProvisional, VectorStatus, DEFAULT_VECTOR_MAX_ITERATIONS, DEFAULT_VECTOR_THRESHOLD_M, INNER_NLLS,
    MAX_POINT_NAME_BYTES, MAX_VECTOR_ITERATIONS, MAX_VECTOR_POINTS, RPS_RANK_REL, SURFACE_THRESHOLD_M,
    THRESHOLD_FLOOR_M, THRESHOLD_REL, UNIT_VECTOR_TOL, VECTOR_ALGORITHM_1_0, VECTOR_ALGORITHM_ID, VECTOR_DETERMINISM,
    VECTOR_SIDE_EFFECT,
};
pub use stop::{
    Converged, CriterionDecl, FitStatus, Next, Rest, StopCriteria, StopError, StopMonitor, StopOutcome, Stopped,
    Verdict, DEFAULT_DIVERGENCE_WINDOW, DEFAULT_MAX_ITERATIONS, DEFAULT_OBJECTIVE_REL_TOL, DEFAULT_ROTATION_TOL,
    DEFAULT_TRANSLATION_TOL, MAX_STOP_ITERATIONS, OBJECTIVE_DENOM_FLOOR, OBJECTIVE_RUN, REST_SAFETY, STEP_ROUNDING,
    STOP_CRITERIA_DECL,
};
