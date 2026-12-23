//! The surface best-fit iteration loop and its R1 entry point (spec node `ALN.BFIT.ICP.LOOP`).
//!
//! [`bestfit`] is the pure function SCAN, GDT, CMM, `ALN.PRE.GLOBAL` and the command call:
//! it moves the in-scope measured points by the current pose, finds their correspondences
//! (`ALN.BFIT.ICP.CORR`), applies the outlier policy if one is set (`KRN.OUT.POL`, crate
//! `fid-filter`), builds the residual rows (`ALN.BFIT.ICP.METRIC`), solves the reduced
//! weighted linear least-squares step by Householder QR (`KRN.NUM.LA.QR`), updates the pose
//! through `ALN.BFIT.CONSTR` and feeds [`StopMonitor`] (`ALN.BFIT.STOP`), until the monitor
//! gives a terminal verdict. It returns the pose with its [`ResidualReport`]
//! (`ALN.QA.REPORT`), [`ConvergenceHistory`] (`ALN.QA.HIST`), [`AlignmentDiagnostics`]
//! (`ALN.QA.COND`), the exclusion record and one [`IterationStatus`] per iteration.
//!
//! # Iteration (REQ-ALN.BFIT.ICP.LOOP-001, -002, -004)
//!
//! A *state* is everything computed at one pose `P_k` (iteration `k`, `P_0` the start pose of
//! the constraint set, `k` the number of steps taken). [`evaluate`](self) computes it, in
//! this order:
//!
//! 1. `y_i = P_k(x_i)` for every in-scope measured point (`fid-geo-frame`'s pinned
//!    `apply_point`), in measured-index order: the moved points, in the frame
//!    [`BestfitParams::frame`] (the parent alignment's frame, where the reference lives);
//! 2. the resolution floor of that iteration (below) is checked against `max_corr_distance`
//!    and the outlier gate;
//! 3. [`correspond`] on the moved points with `max_corr_distance`, the scope's reference
//!    patches and [`BestfitParams::threads`];
//! 4. the *eligible* points: a valid correspondence ([`super::CorrReason::Hit`]) and a positive
//!    combined weight (`ConstraintSet::combined_weights`);
//! 5. fewer than [`MIN_ROWS`] rows from the eligible points is `insufficient_correspondences`
//!    (REQ-008); then, if an outlier policy is set, [`fid_filter::policy::apply`] runs on the
//!    eligible points with their *signed correspondence distances* (below); the excluded
//!    points get weight 0 for this iteration; fewer than [`MIN_ROWS`] rows remaining is
//!    `insufficient_correspondences` with the count;
//! 6. the moved points, feet and normals are taken into the lock frame
//!    (`L⁻¹`, `apply_point` and `apply_dir`) and [`build_rows`] gives the weighted rows and
//!    their twist Jacobian with all six columns (built against an internal unlocked
//!    constraint set over the in-scope points, so that no column is dropped yet). With
//!    `point_to_plane` a point whose foot is on an edge or a corner takes the direction to its foot
//!    in place of the normal (REQ-012): the distance along a normal jumps when the foot comes there
//!    from a face, and the run then goes back and forth;
//! 7. the objective `f_k = red::sum_sq(r)` (KRN.NUM.RED, fixed order), the weighted sum of
//!    squared rows;
//! 8. the twist columns are mapped onto the `ALN.BFIT.CONSTR` parameters (below) and the
//!    free columns kept by [`reduced_jacobian`] of the run's constraint set.
//!
//! The run: state 0 at `P_0`, then `StopMonitor::new(stop, f_0)`. For `k = 1, 2, ...`: the
//! cancellation flag is read (`cancelled`); the free-parameter Jacobian of state `k - 1` is
//! checked for observability (below); the step `δ = argmin |J δ + r|` is solved; the free
//! parameters become `p_k = p_{k-1} + δ` (one IEEE addition each) and [`linearise`] gives
//! the certified pose `P_k` (`lock_drift`, `lock_parameterisation_singular` pass through);
//! state `k` is evaluated; one history row and one [`IterationStatus`] are appended;
//! `StopMonitor::update(k, dt_k, dr_k, f_k)` gives the verdict. A terminal verdict ends the
//! run. So every iteration moves the points by the current pose, corresponds, masks, builds
//! rows, solves and updates the pose (REQ-001); the correspondence of the pose a step
//! produced is the first half of the next iteration and supplies that pose's objective.
//!
//! With scope global and no outlier policy every point with a correspondence and a non-zero
//! weight contributes to every iteration (REQ-002): eligibility is the only filter.
//!
//! # Mapping the step onto the parameters
//!
//! `ALN.BFIT.ICP.METRIC`'s columns are the derivatives for a small motion
//! `y ↦ y + ω × y + v` of the moved point in lock-frame coordinates. `ALN.BFIT.CONSTR`
//! parameterises the pose as `D(q) = R q + t` in the lock frame, `R = Rz(c) Ry(b) Rx(a)`, so
//! `dy = dt + Σ_j dθ_j ω_j × (y - t)` with `ω_a = Rz Ry e_x = (cc cb, sc cb, -sb)`,
//! `ω_b = Rz e_y = (-sc, cc, 0)`, `ω_c = e_z`, i.e. the twist is `v = dt + t × ω`,
//! `ω = Σ_j dθ_j ω_j`. A twist row `[g_v | g_ω]` therefore becomes the parameter row
//!
//! ```text
//! [g_v0, g_v1, g_v2, dot3(g_v, t × ω_a) + dot3(g_ω, ω_a), .. ω_b .., .. ω_c ..]
//! ```
//!
//! with `dot3(a, b) = (a0 b0 + a1 b1) + a2 b2`, `t × ω` by the pinned cross product, and `t`,
//! `sin`, `cos` exactly as [`linearise`] used them. This is the exact Jacobian of the rows
//! with respect to the `ALN.BFIT.CONSTR` parameters at `p_k` (Gauss-Newton on the parameters
//! themselves), so a locked parameter is never an unknown and the locks are certified on
//! every pose. At `p = 0` the mapping is the identity, bit for bit.
//!
//! # The step (Householder QR, never normal equations)
//!
//! `fid_num::la` matrices hold at most [`MAX_DIM`] rows, so the augmented rows `[J | r]`
//! (`n + 1` columns, `n` the free parameter count) are reduced by a fixed-block Householder
//! QR as `ALN.QA.COND` does: `T = qr(rows[0 .. min(M, 4096)]).r()`, then while rows remain
//! `T = qr([T; next min(remaining, 4096 - (n + 1)) rows]).r()` (`fid_num::la::qr`, no
//! pivoting, `rel_tol = 0`; zero rows are appended when there are fewer than `n + 1` rows).
//! With `R` the leading `n x n` triangle of `T` and `c` the first `n` entries of its last
//! column (`Qᵀ r`), the step is `δ = solve_upper(R, -c, 0)`; an exactly zero pivot is
//! `singular_step`.
//!
//! # The faster step of point to point (REQ-009, D-092)
//!
//! The ordinary step of `point_to_point` pulls every point towards its present foot, which slides along the
//! surface as the part moves. On smooth faces it only gains a constant factor per iteration, 0.79 to 0.999 on
//! the benchmark. Once a step leaves more than a quarter of the objective, another one is taken. **The objective is
//! the same,** `sum w |y - q|^2`, and so is its gradient, `2 w (y - q) dy`, because a foot that is
//! nearest does not change the distance to first order. Only the model of the curvature differs. With `u` the unit vector from the foot to the point, the three rows of a
//! point become
//!
//! - one along `u` with the distance as its value;
//! - where an edge or a corner holds the foot, which shows in `u` not being along the normal: one across `u` and
//!   the edge, value 0. The foot does not slide in that direction;
//! - the others, value 0, times the root of the *pull*. With pull 1 this is the ordinary step again, which never
//!   raises the objective. With pull 0 it is the full step of Gauss and Newton.
//!
//! It starts with pull 0. A step that raises the objective by more than rounding, whose rows leave a free
//! direction open, or that fails in any other way is not taken: the ordinary one is, and the next try has more
//! pull (from 1/64, by a factor of 8). After a step that is taken it has less.
//!
//! # The end (REQ-010 of `ALN.BFIT.STOP`, D-092)
//!
//! When a step is within the tolerances, or the steps shrink by less than half, the step of Newton is calculated from
//! the pose just reached. Its gradient is that of the iteration, `J^T r`. The derivative of that is put together from
//! all points: for each, how its foot follows when the point is moved a little along the face. That takes two more
//! searches for the feet. The step is then taken as the next one, unless it raises the objective. The run ends `ok`
//! when the step of Newton after that has shrunk so far that what is left is within the tolerances: a curvature that
//! is wrong would show there. Where the step is rounding already it is not taken. If there is none, nothing holds the
//! part where it is, and the run goes on without an `ok`.
//!
//! # Observability
//!
//! Before each step the free-parameter Jacobian of the state it starts from goes through
//! [`diagnose_reduced`] (`ALN.QA.COND`: length-scaled singular values, its unobservable
//! ratio with the rounding guard) with the used points in lock-frame coordinates. An
//! `unobservable_dof` warning refuses the step with `unobservable_step`, naming the count and
//! the weakest motion: a rank-deficient system never produces a pose. The final diagnostics
//! are the same call on the returned state, with the convergence history attached. That
//! state's Jacobian was never stepped from, so it is not refused; if it is unobservable and
//! the run converged, the result carries [`LoopWarning::FinalStateUnobservable`] as well, so
//! that the condition is not visible in the diagnostics alone.
//!
//! # Increments
//!
//! `dt_k` is `red::norm2` of `t_k - t_{k-1}` (the translation parameters, metres: how far the
//! image of the lock-frame origin moved); `dr_k` is the angle of `ΔR = R_k R_{k-1}ᵀ`
//! (rotations of the certified poses), `atan2(|ΔR - ΔRᵀ|_vee / 2, (tr ΔR - 1) / 2)` with
//! `fid_num::f::atan2` and `red::norm2`: the true rotation angle between the iterates.
//!
//! # Outlier policy (REQ-003)
//!
//! The policy ([`PolicySpec`]) runs every iteration on the eligible points of that iteration
//! (in measured-index order), with the moved points as the view and, as both the residuals
//! and the nominal distances, the *signed correspondence distance* `s_i = dist_i` if
//! `n_i · (y_i - q_i) >= 0`, else `-dist_i` (parent frame). The loop has no fitted feature to
//! give; `fid-filter`'s gate and statistics methods do not read it, so the unread argument is
//! a point at the origin, and RANSAC (whose consensus fits the target primitive) is refused
//! with `outlier_policy_unsupported`. Policy errors (`too_few_remaining`,
//! `excessive_exclusion`, ...) pass through. The output records the policy of the returned
//! state as a [`LoopExclusion`]: the algorithm ID, the canonical parameter encoding, the
//! excluded measured indices and the SHA-256 digest of that set as an
//! [`ExclusionMask`] over all measured points (`point_count u32 | indices u32`, little-endian,
//! `KRN.OUT.POL`), and the method's status (why an empty mask is empty).
//!
//! It is not a `KRN.OUT.DISC` `ExclusionRecord`: the impact disclosure (the result with and
//! without the exclusion, and their differences) is **not provided**. DISC holds a fitted
//! feature before and after, and a rigid pose is not a `FittedFeature`, so DISC cannot hold
//! it; disclosing a pose's impact (a second run without the policy, the pose and statistics
//! differences) is left to a follow-up leaf.
//!
//! # Resolution floor
//!
//! A distance limit below the rounding of the moved points and their feet cannot be told
//! from that rounding. The floor of iteration `k` is
//! `total_max(MAX_DISTANCE_FLOOR_M, MAX_DISTANCE_REL * m_k)`, with `m_k` the largest
//! coordinate magnitude of the moved in-scope points (an underflowing product leaves the
//! absolute floor). `max_corr_distance` below it is `invalid_max_distance`; a nominal gate
//! below it, or a tolerance band limit of smaller magnitude (zero included), is
//! `invalid_outlier_gate`. Both are checked against the absolute floor before the run and
//! against the floor of every iteration; a limit is refused, never clamped.
//! [`MAX_DISTANCE_REL`] (`2^-44`, 512 units of roundoff) is `[unverified]`: not calibrated.
//!
//! # Result (REQ-004)
//!
//! A converged run returns its last state: [`BestfitOutput::final_pose`] is the pose and the
//! status is `ok`. A stopped run (`stopped(max_iterations)`, `stopped(diverged)`) returns the
//! lowest-objective state (the start included; a tie keeps the earlier one and is flagged
//! with [`IterationStatus::best_tie`]) with status `not_converged`:
//! [`BestfitOutput::final_pose`] is `None` and the pose is only readable as
//! [`BestfitOutput::not_converged_pose`], so a non-converged pose is never presented as
//! final. The history is finished with the returned certified pose.
//!
//! The report has one entry per measured point, in measured-index order (input 0, item = the
//! measured index, kind `point`): at the returned pose, the signed distance along the
//! reference normal `n · (y - q)` and the vector `y - q` (metres, parent frame). Points that
//! did not contribute are rejected with the reason: `out_of_scope`, the correspondence
//! reason (`no_hit`, `beyond_max_distance`, `normal_undefined`; their residual is the
//! placeholder `0` without a vector, as they have no signed distance), `zero_weight` or
//! `outlier`. The report carries weights when every combined weight is positive.
//!
//! Every iteration's status is in [`BestfitOutput::iterations`] (iteration 0 = the start):
//! the verdict, objective, increments, parameters, the correspondence summary and the count
//! of correspondence notes, the policy's exclusion count and method status, the used points
//! and rows, and the conditioning warning of the step's Jacobian. A converged run whose last
//! objective is strictly above the lowest one seen carries [`LoopWarning::ConvergedAboveBest`];
//! one whose final Jacobian is unobservable carries [`LoopWarning::FinalStateUnobservable`].
//! Objectives of different iterations may sum over different points (correspondences and
//! exclusions change); each is the objective of its own pose's rows. The correspondence notes of the returned state are in
//! [`BestfitOutput::notes`] (measured indices). [`BestfitOutput::provisional`] names the
//! `[unverified]` rules the result rests on (D-045).
//!
//! # Refusals before the run (in this order)
//!
//! 1. `measured.len() != constraints.n_points()` is `point_count_mismatch`;
//! 2. the measured scope: empty, not strictly ascending or out of range is `invalid_scope`;
//! 3. `threads` outside `1..=256` is `invalid_threads`;
//! 4. `max_corr_distance` NaN, infinite or below [`MAX_DISTANCE_FLOOR_M`] is
//!    `invalid_max_distance`;
//! 5. the outlier policy: [`PolicySpec::validate`], more measured points than a mask covers
//!    (`policy_point_limit`), RANSAC (`outlier_policy_unsupported`), a gate below the floor
//!    (`invalid_outlier_gate`);
//! 6. [`StopCriteria::validate`].
//!
//! Then the errors of the leaf's Design: `insufficient_correspondences`, `nan_in_iteration`
//! (from the monitor), `lock_parameterisation_singular`, `cancelled`, the policy errors; and
//! every upstream refusal under its own code with the iteration it happened in.
//!
//! # Determinism (REQ-006)
//!
//! D0 ([`BESTFIT_DETERMINISM`]). The only parallel work is inside [`correspond`], whose output
//! is byte-identical for any thread count; everything else is single-threaded, in index
//! order, with fixed-order reductions, one IEEE operation at a time (no FMA, no
//! `f64::min`/`max`, no hash containers). Nothing panics; buffers are reserved fallibly.
//!
//! # Performance
//!
//! REQ-007 (1,000,000 points against 1,000,000 triangles from a prealigned start in under
//! 5 s) is `[unverified]`: not measured.

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use fid_filter::gate::{NominalGate, ToleranceBand};
use fid_filter::policy::{apply, ExclusionMask, MethodStatus, OutlierPolicy, PolicyError, PolicyMethod, PolicySpec};
use fid_filter::stat::{NSigma, RobustScale};
use fid_fit::contract::{FittedFeature, PointsView, MAX_POINTS as POLICY_MAX_POINTS};
use fid_geo_dist::batch::MAX_THREADS;
use fid_geo_frame::xform::{mat_mul, transpose};
use fid_geo_frame::{FrameId, FrameTree, Rigid, Transform};
use fid_geo_types::{FrameRef, PointSet};
use fid_num::la::{qr, solve_upper, Mat, MAX_DIM};
use fid_num::{f, red, NumError};
use fid_types::{Determinism, SideEffect};

use super::corr::{
    correspond_within, Border, CorrError, CorrNote, CorrOptions, CorrOutput, CorrSummary, Hold, Reference,
};
use super::curve;
use super::metric::{build_rows, Metric, MetricError};
use super::{Correspondences, MAX_DISTANCE_FLOOR_M};
use crate::cond::{
    diagnose_reduced, AlignmentDiagnostics, CondError, CondWarning, MotionKind, Threshold, ThresholdBasis,
};
use crate::constr::{
    linearise, reduced_jacobian, validate, CertifiedPose, ConstrError, ConstraintSet, DofLocks, FrameContext, Jacobian,
    Linearisation, LockFrameRef, WeightSpec,
};
use crate::hist::{ConvergenceHistory, HistError, HistoryRecorder, IterationRow};
use crate::newton;
use crate::report::{
    Disposition, Entry, EntryKind, EntryRef, RejectReason, ReportBuilder, ReportError, ResidualReport,
};
use crate::stop::{
    extent, FitStatus, Next, Rest, StopCriteria, StopError, StopMonitor, Stopped, Verdict, ADVICE_OPEN, STEP_ROUNDING,
};

type V3 = [f64; 3];

/// The determinism class of [`bestfit`] (REQ-ALN.BFIT.ICP.LOOP-006).
pub const BESTFIT_DETERMINISM: Determinism = Determinism::D0;
/// The side-effect class of [`bestfit`]: a pure read (R1).
pub const BESTFIT_SIDE_EFFECT: SideEffect = SideEffect::R1;
/// Fewest residual rows an iteration may solve with (REQ-ALN.BFIT.ICP.LOOP-008).
pub const MIN_ROWS: u64 = 6;
/// The relative part of the resolution floor, `2^-44` `[unverified]`: times the largest
/// coordinate magnitude of the moved points.
pub const MAX_DISTANCE_REL: f64 = 1.0 / 17_592_186_044_416.0;

// ------------------------------------------------------------------ parameters

/// Which measured points and which reference entities take part. Resolution of selectors is
/// `ALN.BFIT.LOCAL`'s; this is its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scope<'a> {
    /// In-scope measured indices, strictly ascending; `None` is every point (global).
    pub measured: Option<&'a [u64]>,
    /// Reference patches as [`CorrOptions::patches`]; `None` is the whole reference.
    pub patches: Option<&'a [u64]>,
}

impl Scope<'_> {
    /// The global scope: every measured point, the whole reference.
    pub const GLOBAL: Scope<'static> = Scope { measured: None, patches: None };

    /// True for the global scope.
    pub fn is_global(&self) -> bool {
        self.measured.is_none() && self.patches.is_none()
    }
}

/// Everything [`bestfit`] runs with. Nothing has a hidden default.
#[derive(Debug, Clone, Copy)]
pub struct BestfitParams<'a> {
    /// The parent alignment's frame: the pose maps measured coordinates into it, and the
    /// reference must be in it (`frame_mismatch` otherwise).
    pub frame: FrameRef,
    /// The scope.
    pub scope: Scope<'a>,
    /// The metric.
    pub metric: Metric,
    /// The validated locks, lock frame, start pose and weights (`ALN.BFIT.CONSTR`); its point
    /// count is the measured count.
    pub constraints: &'a ConstraintSet,
    /// The outlier policy, applied every iteration; `None` excludes nothing.
    pub outlier: Option<PolicySpec>,
    /// The stopping criteria (`ALN.BFIT.STOP`).
    pub stop: StopCriteria,
    /// The maximum correspondence distance in metres, `None` for no limit.
    pub max_corr_distance: Option<f64>,
    /// Worker threads of the correspondence search, `1..=256`. Does not change the output.
    pub threads: usize,
    /// The ill-conditioning threshold of the diagnostics (`ALN.QA.COND`).
    pub cond_threshold: Threshold,
}

// ------------------------------------------------------------------ errors

/// Every way [`bestfit`] refuses. Codes are stable; upstream refusals keep their own code.
#[derive(Debug, Clone, PartialEq)]
pub enum BestfitError {
    /// The measured count differs from the constraint set's point count.
    PointCountMismatch { measured: u64, constraint_points: usize },
    /// The measured scope is empty, not strictly ascending or out of range.
    InvalidScope { reason: &'static str },
    /// The thread count is not in `1..=256`.
    InvalidThreads { threads: usize },
    /// `max_corr_distance` is not finite or below the resolution floor (`iteration` is
    /// `None` for the check before the run).
    InvalidMaxDistance { value: f64, floor: f64, iteration: Option<u64> },
    /// The outlier method cannot be applied by the loop.
    OutlierPolicyUnsupported { method: &'static str },
    /// A gate or band limit of smaller magnitude than the resolution floor.
    InvalidOutlierGate { field: &'static str, value: f64, floor: f64, iteration: Option<u64> },
    /// More measured points than an exclusion mask covers.
    PolicyPointLimit { points: u64, max: usize },
    /// Fewer than [`MIN_ROWS`] rows after correspondence and masking (REQ-008).
    InsufficientCorrespondences { iteration: u64, rows: u64 },
    /// The Jacobian the step would solve has an unobservable direction.
    UnobservableStep { iteration: u64, count: usize, weakest: String },
    /// The step's triangle has an exactly zero pivot.
    SingularStep { iteration: u64 },
    /// The cancellation flag was set. No result is returned.
    Cancelled { iteration: u64 },
    /// A value overflowed; `op` names the step.
    NonFinite { iteration: u64, op: &'static str },
    /// A buffer could not be reserved.
    AllocationFailed,
    /// A fault that cannot be the caller's mistake.
    Internal(&'static str),
    /// The correspondence search refused.
    Corr { iteration: u64, error: CorrError },
    /// The residual rows refused.
    Metric { iteration: u64, error: MetricError },
    /// The constraint set refused (`lock_drift`, `lock_parameterisation_singular`, ...).
    Constraint { iteration: u64, error: ConstrError },
    /// The outlier policy refused (`iteration` is `None` for the check before the run).
    Policy { iteration: Option<u64>, error: PolicyError },
    /// The stop monitor refused (`nan_in_iteration`, `invalid_stop_criteria`, ...); `iteration`
    /// is `None` for the check before the run.
    Stop { iteration: Option<u64>, error: StopError },
    /// The convergence history refused.
    History(HistError),
    /// The diagnostics refused.
    Cond { iteration: u64, error: CondError },
    /// The residual report refused.
    Report(ReportError),
    /// A `fid-num` operation refused.
    Numeric { iteration: u64, error: NumError },
}

impl BestfitError {
    /// Stable code; upstream errors give their own code.
    pub fn code(&self) -> &'static str {
        match self {
            BestfitError::PointCountMismatch { .. } => "point_count_mismatch",
            BestfitError::InvalidScope { .. } => "invalid_scope",
            BestfitError::InvalidThreads { .. } => "invalid_threads",
            BestfitError::InvalidMaxDistance { .. } => "invalid_max_distance",
            BestfitError::OutlierPolicyUnsupported { .. } => "outlier_policy_unsupported",
            BestfitError::InvalidOutlierGate { .. } => "invalid_outlier_gate",
            BestfitError::PolicyPointLimit { .. } => "policy_point_limit",
            BestfitError::InsufficientCorrespondences { .. } => "insufficient_correspondences",
            BestfitError::UnobservableStep { .. } => "unobservable_step",
            BestfitError::SingularStep { .. } => "singular_step",
            BestfitError::Cancelled { .. } => "cancelled",
            BestfitError::NonFinite { .. } => "non_finite",
            BestfitError::AllocationFailed => "allocation_failed",
            BestfitError::Internal(_) => "internal",
            BestfitError::Corr { error, .. } => error.code(),
            BestfitError::Metric { error, .. } => error.code(),
            BestfitError::Constraint { error, .. } => error.code(),
            BestfitError::Policy { error, .. } => error.code(),
            BestfitError::Stop { error, .. } => error.code(),
            BestfitError::History(e) => e.code(),
            BestfitError::Cond { error, .. } => error.code(),
            BestfitError::Report(e) => e.code(),
            BestfitError::Numeric { .. } => "numeric",
        }
    }

    /// The iteration the error happened in, when it happened during the run.
    pub fn iteration(&self) -> Option<u64> {
        match self {
            BestfitError::InvalidMaxDistance { iteration, .. }
            | BestfitError::InvalidOutlierGate { iteration, .. }
            | BestfitError::Policy { iteration, .. }
            | BestfitError::Stop { iteration, .. } => *iteration,
            BestfitError::InsufficientCorrespondences { iteration, .. }
            | BestfitError::UnobservableStep { iteration, .. }
            | BestfitError::SingularStep { iteration }
            | BestfitError::Cancelled { iteration }
            | BestfitError::NonFinite { iteration, .. }
            | BestfitError::Corr { iteration, .. }
            | BestfitError::Metric { iteration, .. }
            | BestfitError::Constraint { iteration, .. }
            | BestfitError::Cond { iteration, .. }
            | BestfitError::Numeric { iteration, .. } => Some(*iteration),
            _ => None,
        }
    }
}

impl fmt::Display for BestfitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            BestfitError::PointCountMismatch { measured, constraint_points } => {
                write!(f, " ({measured} measured points, constraint set covers {constraint_points})")
            }
            BestfitError::InvalidScope { reason } => write!(f, " ({reason})"),
            BestfitError::InvalidThreads { threads } => write!(f, " ({threads} not in 1..=256)"),
            BestfitError::InvalidMaxDistance { value, floor, .. } => write!(f, " ({value:e} m, floor {floor:e} m)"),
            BestfitError::OutlierPolicyUnsupported { method } => write!(f, " ({method})"),
            BestfitError::InvalidOutlierGate { field, value, floor, .. } => {
                write!(f, " ({field} = {value:e} m, floor {floor:e} m)")
            }
            BestfitError::PolicyPointLimit { points, max } => write!(f, " ({points} points, at most {max})"),
            BestfitError::InsufficientCorrespondences { iteration, rows } => {
                write!(f, " ({rows} rows at iteration {iteration}, at least {MIN_ROWS} needed)")
            }
            BestfitError::UnobservableStep { iteration, count, weakest } => {
                write!(f, " ({count} unobservable at iteration {iteration}; weakest: {weakest})")
            }
            BestfitError::SingularStep { iteration } | BestfitError::Cancelled { iteration } => {
                write!(f, " (iteration {iteration})")
            }
            BestfitError::NonFinite { iteration, op } => write!(f, " ({op} at iteration {iteration})"),
            BestfitError::Internal(s) => write!(f, " ({s})"),
            BestfitError::Corr { iteration, error } => write!(f, " (iteration {iteration}: {error})"),
            BestfitError::Metric { iteration, error } => write!(f, " (iteration {iteration}: {error})"),
            BestfitError::Constraint { iteration, error } => write!(f, " (iteration {iteration}: {error})"),
            BestfitError::Policy { error, .. } => write!(f, " ({error})"),
            BestfitError::Stop { error, .. } => write!(f, " ({error})"),
            BestfitError::History(e) => write!(f, " ({e:?})"),
            BestfitError::Cond { iteration, error } => write!(f, " (iteration {iteration}: {error})"),
            BestfitError::Report(e) => write!(f, " ({e:?})"),
            BestfitError::Numeric { iteration, error } => write!(f, " (iteration {iteration}: {error})"),
            BestfitError::AllocationFailed => Ok(()),
        }
    }
}

impl std::error::Error for BestfitError {}

// ------------------------------------------------------------------ output

/// What the outlier policy of the returned state excluded (REQ-ALN.BFIT.ICP.LOOP-003). Not a
/// `KRN.OUT.DISC` record: it carries no impact disclosure (module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct LoopExclusion {
    algorithm: String,
    params: Vec<u8>,
    excluded: Vec<u64>,
    digest: fid_types::Digest,
    eligible: u64,
    status: MethodStatus,
}

impl LoopExclusion {
    /// The policy's algorithm ID, `filter.outlier.<method>@<semver>`.
    pub fn algorithm(&self) -> &str {
        &self.algorithm
    }

    /// The canonical encoding of the [`PolicySpec`] (its parameters).
    pub fn params(&self) -> &[u8] {
        &self.params
    }

    /// The excluded measured indices, ascending.
    pub fn excluded(&self) -> &[u64] {
        &self.excluded
    }

    /// The number of excluded points (zero is recorded too).
    pub fn n_excluded(&self) -> u64 {
        self.excluded.len() as u64
    }

    /// SHA-256 of the excluded set over all measured points ([`ExclusionMask::digest`]).
    pub fn excluded_digest(&self) -> fid_types::Digest {
        self.digest
    }

    /// The number of points the policy was applied to (the eligible points).
    pub fn eligible(&self) -> u64 {
        self.eligible
    }

    /// The method's status: for an empty mask, why it is empty.
    pub fn status(&self) -> MethodStatus {
        self.status
    }
}

/// The status of one iteration (iteration 0 is the start pose).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IterationStatus {
    /// The iteration, 0 for the start.
    pub iteration: u64,
    /// The monitor's verdict (`None` for iteration 0).
    pub verdict: Option<Verdict>,
    /// The objective at this iteration's pose.
    pub objective: f64,
    /// The translation increment of the step into this pose, metres (`None` for 0).
    pub d_translation: Option<f64>,
    /// The rotation increment of the step into this pose, radians (`None` for 0).
    pub d_rotation: Option<f64>,
    /// The six `ALN.BFIT.CONSTR` parameters of this pose, locked ones `+0`.
    pub params: [f64; 6],
    /// The correspondence outcome counts.
    pub correspondence: CorrSummary,
    /// Correspondence notes (non-default normal rules upstream).
    pub notes: u64,
    /// Eligible points (valid correspondence, positive weight).
    pub eligible: u64,
    /// Points the outlier policy excluded.
    pub excluded: u64,
    /// The outlier method's status, when a policy is set.
    pub policy_status: Option<MethodStatus>,
    /// Points that contributed rows.
    pub n_used: u64,
    /// Residual rows solved with.
    pub n_rows: u64,
    /// The objective equals the best one so far, which was kept (the earlier iteration wins
    /// a tie, `ALN.BFIT.STOP`).
    pub best_tie: bool,
    /// The conditioning warning (`ill_conditioned`) of the Jacobian this iteration's step was
    /// solved with (`None` for iteration 0 or no warning; an unobservable one is refused).
    pub step_conditioning: Option<CondWarning>,
}

/// An `[unverified]` rule a result rests on (D-045).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProvisionalRule {
    /// The unobservable-ratio guard of `ALN.QA.COND`, which decides whether a step is taken.
    UnobservableGuard,
    /// The default ill-conditioning threshold of the diagnostics.
    DefaultCondThreshold,
    /// The resolution floor of a distance limit (GEO.DIST foot accuracy, [`MAX_DISTANCE_REL`]).
    DistanceFloor,
}

impl ProvisionalRule {
    /// Stable code: `unobservable_guard`, `default_cond_threshold`, `distance_floor`.
    pub const fn code(self) -> &'static str {
        match self {
            ProvisionalRule::UnobservableGuard => "unobservable_guard",
            ProvisionalRule::DefaultCondThreshold => "default_cond_threshold",
            ProvisionalRule::DistanceFloor => "distance_floor",
        }
    }
}

/// A warning on a finished run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LoopWarning {
    /// The run converged, but an earlier iteration had a strictly lower objective (for
    /// example after a rise shorter than `divergence_window`); `ALN.BFIT.STOP` keeps the
    /// converged pose, and the lower one is named here (`ALN.BFIT.STOP` Open questions). An
    /// equal objective is a tie, flagged in [`IterationStatus::best_tie`], not this warning.
    ConvergedAboveBest { best_iteration: u64, best_objective: f64 },
    /// The run converged, but the Jacobian of the returned (final) state has `count`
    /// unobservable directions (`ALN.QA.COND` `unobservable_dof`); `weakest` is the weakest
    /// motion. That state was never stepped from, so the step check did not refuse it; the
    /// pose is not determined in those directions by the final correspondences.
    FinalStateUnobservable { count: usize, weakest: MotionKind },
}

impl LoopWarning {
    /// Stable code: `converged_above_best`, `final_state_unobservable`.
    pub const fn code(&self) -> &'static str {
        match self {
            LoopWarning::ConvergedAboveBest { .. } => "converged_above_best",
            LoopWarning::FinalStateUnobservable { .. } => "final_state_unobservable",
        }
    }
}

/// The result of [`bestfit`]. The parts agree by construction, so they are only readable.
#[derive(Debug, Clone, PartialEq)]
pub struct BestfitOutput {
    status: FitStatus,
    verdict: Verdict,
    rest: Option<Rest>,
    advice: Option<&'static str>,
    open: bool,
    pose: CertifiedPose,
    held: [f64; 6],
    pose_iteration: u64,
    last_iteration: u64,
    metric: Metric,
    report: ResidualReport,
    history: ConvergenceHistory,
    diagnostics: AlignmentDiagnostics,
    exclusion: Option<LoopExclusion>,
    iterations: Vec<IterationStatus>,
    notes: Vec<CorrNote>,
    provisional: Vec<ProvisionalRule>,
    warnings: Vec<LoopWarning>,
}

impl BestfitOutput {
    /// `ok` for a converged run, `not_converged` for a stopped one.
    pub fn status(&self) -> FitStatus {
        self.status
    }

    /// The terminal verdict, naming the rule that fired (the stop reason).
    pub fn verdict(&self) -> Verdict {
        self.verdict
    }

    /// What is estimated to be left between the pose of the last iteration and the one the run is heading for
    /// (D-092). An estimate from the steps of the run, not a proven bound; `None` when the steps give none.
    pub fn rest(&self) -> Option<Rest> {
        self.rest
    }

    /// What would help when the run did not converge.
    pub fn advice(&self) -> Option<&'static str> {
        self.advice
    }

    /// The steps of a run that did not converge came to rest within the tolerances, and only a direction that nothing holds
    /// kept it from ending `ok`; not a place where the part can tip to either side. [`BestfitOutput::not_converged_pose`] is
    /// the best place of the run, and `false` is returned where that has another number of points than the last one.
    pub fn rests_where_open(&self) -> bool {
        let eligible = |k: u64| self.iterations.iter().find(|s| s.iteration == k).map(|s| s.eligible);
        let same = eligible(self.pose_iteration).is_some_and(|n| eligible(self.last_iteration) == Some(n));
        self.open && same && self.verdict == Verdict::Stopped(Stopped::Stalled)
    }

    /// The parameters `tx, ty, tz, a, b, c` of the returned pose in the lock frame, relative to the start, as
    /// the solver held them: a locked one is exactly 0. [`CertifiedPose::relative`] has them computed back
    /// from the pose, with its rounding.
    pub fn held_params(&self) -> [f64; 6] {
        self.held
    }

    /// The converged pose; `None` when the run did not converge.
    pub fn final_pose(&self) -> Option<&CertifiedPose> {
        match self.status {
            FitStatus::Ok => Some(&self.pose),
            FitStatus::NotConverged => None,
        }
    }

    /// The lowest-objective pose of a run that did not converge (never a final pose);
    /// `None` when the run converged.
    pub fn not_converged_pose(&self) -> Option<&CertifiedPose> {
        match self.status {
            FitStatus::Ok => None,
            FitStatus::NotConverged => Some(&self.pose),
        }
    }

    /// The iteration whose pose is returned.
    pub fn pose_iteration(&self) -> u64 {
        self.pose_iteration
    }

    /// The iteration at which the run ended.
    pub fn last_iteration(&self) -> u64 {
        self.last_iteration
    }

    /// The metric.
    pub fn metric(&self) -> Metric {
        self.metric
    }

    /// The metric's algorithm ID.
    pub fn algorithm_id(&self) -> &'static str {
        self.metric.algorithm_id()
    }

    /// The residual report at the returned pose.
    pub fn report(&self) -> &ResidualReport {
        &self.report
    }

    /// The convergence history.
    pub fn history(&self) -> &ConvergenceHistory {
        &self.history
    }

    /// The diagnostics of the returned state, with the history attached.
    pub fn diagnostics(&self) -> &AlignmentDiagnostics {
        &self.diagnostics
    }

    /// The exclusion record of the returned state, when a policy is set.
    pub fn exclusion(&self) -> Option<&LoopExclusion> {
        self.exclusion.as_ref()
    }

    /// One status per iteration, 0 to [`BestfitOutput::last_iteration`].
    pub fn iterations(&self) -> &[IterationStatus] {
        &self.iterations
    }

    /// The correspondence notes of the returned state, measured indices ascending.
    pub fn notes(&self) -> &[CorrNote] {
        &self.notes
    }

    /// The `[unverified]` rules this result rests on (D-045), ascending.
    pub fn provisional(&self) -> &[ProvisionalRule] {
        &self.provisional
    }

    /// Warnings on the run.
    pub fn warnings(&self) -> &[LoopWarning] {
        &self.warnings
    }
}

// ------------------------------------------------------------------ helpers

fn non_finite<E>(iteration: u64, op: &'static str) -> impl Fn(E) -> BestfitError {
    move |_| BestfitError::NonFinite { iteration, op }
}

fn reserve<T>(n: usize) -> Result<Vec<T>, BestfitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| BestfitError::AllocationFailed)?;
    Ok(v)
}

pub(super) fn dot3(a: &V3, b: &V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

pub(super) fn cross(a: &V3, b: &V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(super) fn sub(a: &V3, b: &V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scope_indices(measured: Option<&[u64]>, n: usize) -> Result<Vec<usize>, BestfitError> {
    let Some(ids) = measured else {
        let mut v = reserve(n)?;
        v.extend(0..n);
        return Ok(v);
    };
    if ids.is_empty() {
        return Err(BestfitError::InvalidScope { reason: "empty_measured_scope" });
    }
    let mut v = reserve(ids.len())?;
    let mut prev: Option<u64> = None;
    for &id in ids {
        if prev.is_some_and(|p| id <= p) {
            return Err(BestfitError::InvalidScope { reason: "measured_scope_not_ascending" });
        }
        let i =
            usize::try_from(id).map_err(|_| BestfitError::InvalidScope { reason: "measured_scope_out_of_range" })?;
        if i >= n {
            return Err(BestfitError::InvalidScope { reason: "measured_scope_out_of_range" });
        }
        v.push(i);
        prev = Some(id);
    }
    Ok(v)
}

/// The resolution floor of the moved points (module docs).
fn resolution_floor(moved: &[V3], iteration: u64) -> Result<f64, BestfitError> {
    let mut m = 0.0f64;
    for p in moved {
        for x in p {
            m = f::total_max(m, x.abs()).map_err(|e| BestfitError::Numeric { iteration, error: e })?;
        }
    }
    f::total_max(MAX_DISTANCE_FLOOR_M, MAX_DISTANCE_REL * m).map_err(|e| BestfitError::Numeric { iteration, error: e })
}

fn check_max_distance(d: f64, floor: f64, iteration: Option<u64>) -> Result<(), BestfitError> {
    if d.is_finite() && d >= floor {
        Ok(())
    } else {
        Err(BestfitError::InvalidMaxDistance { value: d, floor, iteration })
    }
}

// ------------------------------------------------------------------ the policy

#[derive(Debug, Clone, Copy)]
enum Method {
    Gate(NominalGate),
    Band(ToleranceBand),
    NSigma(NSigma),
    Robust(RobustScale),
}

impl Method {
    fn as_dyn(&self) -> &dyn PolicyMethod {
        match self {
            Method::Gate(m) => m,
            Method::Band(m) => m,
            Method::NSigma(m) => m,
            Method::Robust(m) => m,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Policy {
    spec: PolicySpec,
    method: Method,
}

impl Policy {
    fn new(spec: &PolicySpec, n_measured: u64) -> Result<Policy, BestfitError> {
        let pol = |error| BestfitError::Policy { iteration: None, error };
        spec.validate().map_err(pol)?;
        if n_measured > POLICY_MAX_POINTS as u64 {
            return Err(BestfitError::PolicyPointLimit { points: n_measured, max: POLICY_MAX_POINTS });
        }
        let method = match spec.policy {
            OutlierPolicy::NominalGate { max_distance_m } => {
                Method::Gate(NominalGate::new(max_distance_m).map_err(pol)?)
            }
            OutlierPolicy::ToleranceBand { lower_m, upper_m } => {
                Method::Band(ToleranceBand::new(lower_m, upper_m).map_err(pol)?)
            }
            OutlierPolicy::NSigma { k, side } => Method::NSigma(NSigma::new(k, side).map_err(pol)?),
            OutlierPolicy::RobustScale { k, scale, side } => {
                Method::Robust(RobustScale::new(k, scale, side).map_err(pol)?)
            }
            OutlierPolicy::Ransac { .. } => return Err(BestfitError::OutlierPolicyUnsupported { method: "ransac" }),
        };
        let p = Policy { spec: *spec, method };
        p.check_floor(MAX_DISTANCE_FLOOR_M, None)?;
        Ok(p)
    }

    /// A gate or band limit of smaller magnitude than `floor` is refused.
    fn check_floor(&self, floor: f64, iteration: Option<u64>) -> Result<(), BestfitError> {
        let limits: &[(&'static str, f64)] = match self.spec.policy {
            OutlierPolicy::NominalGate { max_distance_m } => &[("max_distance_m", max_distance_m)],
            OutlierPolicy::ToleranceBand { lower_m, upper_m } => &[("lower_m", lower_m), ("upper_m", upper_m)],
            _ => &[],
        };
        for &(field, value) in limits {
            if value.abs() < floor {
                return Err(BestfitError::InvalidOutlierGate { field, value, floor, iteration });
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ one state

pub(super) struct Ctx<'a, 'r, 's, 'b> {
    pub(super) params: &'a BestfitParams<'a>,
    pub(super) reference: Reference<'r, 's, 'b>,
    n_measured: usize,
    /// In-scope measured indices, ascending.
    scope: Vec<usize>,
    /// In-scope measured coordinates.
    xs: Vec<V3>,
    /// In-scope combined weights.
    pub(super) weights: Vec<f64>,
    /// Unlocked constraint set over the in-scope points, for six-column rows.
    free_cs: ConstraintSet,
    /// Parent frame to lock frame.
    lock_inv: Transform,
    policy: Option<Policy>,
    /// The border of the chosen patches.
    pub(super) border: Border,
}

pub(super) struct State {
    iteration: u64,
    pub(super) lin: Linearisation,
    /// Moved in-scope points, parent frame.
    pub(super) moved: Vec<V3>,
    pub(super) corr: CorrOutput,
    /// In-scope positions the policy excluded, ascending.
    excluded: Vec<usize>,
    exclusion: Option<LoopExclusion>,
    r: Vec<f64>,
    jp: Jacobian,
    used_l: Vec<V3>,
    /// The normals at the feet of the used points, lock frame, and their weights.
    used_n: Vec<(V3, f64)>,
    objective: f64,
    eligible: u64,
    n_used: u64,
    n_rows: u64,
}

impl State {
    fn status(
        &self,
        verdict: Option<Verdict>,
        steps: Option<(f64, f64)>,
        best_tie: bool,
        step_conditioning: Option<CondWarning>,
    ) -> IterationStatus {
        IterationStatus {
            iteration: self.iteration,
            verdict,
            objective: self.objective,
            d_translation: steps.map(|s| s.0),
            d_rotation: steps.map(|s| s.1),
            params: self.lin.params(),
            correspondence: self.corr.summary(),
            notes: self.corr.notes().len() as u64,
            eligible: self.eligible,
            excluded: self.excluded.len() as u64,
            policy_status: self.exclusion.as_ref().map(|e| e.status),
            n_used: self.n_used,
            n_rows: self.n_rows,
            best_tie,
            step_conditioning,
        }
    }
}

/// The signed correspondence distance of a valid point (module docs).
fn signed_distance(y: &V3, q: &V3, n: &V3, dist: f64) -> f64 {
    if dot3(n, &sub(y, q)) >= 0.0 {
        dist
    } else {
        -dist
    }
}

fn evaluate(
    ctx: &Ctx<'_, '_, '_, '_>,
    lin: Linearisation,
    iteration: u64,
    cancel: &AtomicBool,
) -> Result<State, BestfitError> {
    let p = ctx.params;
    // 1. Moved points.
    let pose = Transform::Rigid(lin.pose());
    let mut moved = reserve(ctx.xs.len())?;
    for x in &ctx.xs {
        moved.push(pose.apply_point(x).map_err(non_finite(iteration, "moved"))?);
    }
    // 2. Resolution floor.
    let floor = resolution_floor(&moved, iteration)?;
    if let Some(d) = p.max_corr_distance {
        check_max_distance(d, floor, Some(iteration))?;
    }
    if let Some(pol) = &ctx.policy {
        pol.check_floor(floor, Some(iteration))?;
    }
    // 3. Correspondences.
    let ps = PointSet::from_points(p.frame, &moved).map_err(non_finite(iteration, "moved"))?;
    let opts = CorrOptions { max_distance: p.max_corr_distance, patches: p.scope.patches, threads: p.threads };
    let corr = correspond_within(&ps, ctx.reference, &opts, Some(&ctx.border), cancel).map_err(|e| match e {
        CorrError::Cancelled => BestfitError::Cancelled { iteration },
        error => BestfitError::Corr { iteration, error },
    })?;
    drop(ps);
    let c = corr.correspondences();
    let n = moved.len();
    if [c.foot.len(), c.normal.len(), c.entity.len(), c.dist.len(), c.valid.len(), c.reason.len()]
        .iter()
        .any(|&l| l != n)
    {
        return Err(BestfitError::Internal("correspondence length"));
    }
    // 4. Eligible points.
    let mut eligible = reserve(n)?;
    for (s, (v, w)) in c.valid.iter().zip(&ctx.weights).enumerate() {
        if *v && *w > 0.0 {
            eligible.push(s);
        }
    }
    let rpp = p.metric.rows_per_point() as u64;
    let rows_before = (eligible.len() as u64).saturating_mul(rpp);
    if rows_before < MIN_ROWS {
        return Err(BestfitError::InsufficientCorrespondences { iteration, rows: rows_before });
    }
    // 5. Outlier policy.
    let mut excluded: Vec<usize> = Vec::new();
    let mut exclusion = None;
    if let Some(pol) = &ctx.policy {
        let polerr = |error| BestfitError::Policy { iteration: Some(iteration), error };
        let mut xyz = reserve(eligible.len().saturating_mul(3))?;
        let mut sd = reserve(eligible.len())?;
        for &s in &eligible {
            let (Some(y), Some(q), Some(nv), Some(d)) = (moved.get(s), c.foot.get(s), c.normal.get(s), c.dist.get(s))
            else {
                return Err(BestfitError::Internal("eligible index"));
            };
            xyz.extend_from_slice(y);
            sd.push(signed_distance(y, q, nv, *d));
        }
        let view = PointsView::new(&xyz, None)
            .map_err(|e| polerr(PolicyError::InvalidParameter { field: "points", reason: e.code() }))?;
        // Unread by the supported methods (module docs).
        let fit = FittedFeature::Point { c: [0.0; 3] };
        let nominal = if pol.spec.policy.kind().needs_nominal() { Some(sd.as_slice()) } else { None };
        let reduced = apply(&pol.spec, pol.method.as_dyn(), &view, &fit, &sd, nominal).map_err(polerr)?;
        let ex = reduced.exclusion();
        excluded = reserve(ex.excluded().len())?;
        let mut measured_ix: Vec<u32> = reserve(ex.excluded().len())?;
        for &e in ex.excluded() {
            let s = eligible.get(e as usize).copied().ok_or(BestfitError::Internal("mask index"))?;
            let i = ctx.scope.get(s).copied().ok_or(BestfitError::Internal("scope index"))?;
            excluded.push(s);
            measured_ix.push(u32::try_from(i).map_err(|_| BestfitError::Internal("mask index"))?);
        }
        let excluded_measured: Vec<u64> = measured_ix.iter().map(|&i| u64::from(i)).collect();
        let mask = ExclusionMask::new(ctx.n_measured, measured_ix).map_err(polerr)?;
        exclusion = Some(LoopExclusion {
            algorithm: ex.algorithm().to_string(),
            params: ex.params().to_vec(),
            excluded: excluded_measured,
            digest: mask.digest(),
            eligible: eligible.len() as u64,
            status: ex.status(),
        });
    }
    let n_used = eligible.len().checked_sub(excluded.len()).ok_or(BestfitError::Internal("excluded count"))? as u64;
    let n_rows = n_used.saturating_mul(rpp);
    if n_rows < MIN_ROWS {
        return Err(BestfitError::InsufficientCorrespondences { iteration, rows: n_rows });
    }
    let mut w_eff = ctx.weights.clone();
    for &s in &excluded {
        let w = w_eff.get_mut(s).ok_or(BestfitError::Internal("excluded index"))?;
        *w = 0.0;
    }
    // 6. Lock-frame rows.
    let li = &ctx.lock_inv;
    let mut moved_l = reserve(n)?;
    for y in &moved {
        moved_l.push(li.apply_point(y).map_err(non_finite(iteration, "lock_frame"))?);
    }
    let mut foot_l = reserve(n)?;
    for q in &c.foot {
        foot_l.push(li.apply_point(q).map_err(non_finite(iteration, "lock_frame"))?);
    }
    let mut normal_l = reserve(n)?;
    for nv in &c.normal {
        normal_l.push(li.apply_dir(nv).map_err(non_finite(iteration, "lock_frame"))?);
    }
    // At an edge or a corner the distance is that to the edge or the corner, and not one along a normal: that would
    // jump when the foot comes there from a face.
    if p.metric == Metric::PointToPlane {
        let blur = blur_of(ctx, &moved, iteration)?;
        for (s, ((n, (y, q)), hold)) in
            normal_l.iter_mut().zip(moved_l.iter().zip(&foot_l)).zip(corr.holds()).enumerate()
        {
            let v = sub(y, q);
            let d = red::norm2(&v).map_err(|error| BestfitError::Numeric { iteration, error })?;
            if *hold == Hold::Free || d <= blur || c.valid.get(s) != Some(&true) {
                continue;
            }
            *n = v.map(|x| x / d);
        }
    }
    let corr_l = Correspondences {
        foot: foot_l,
        normal: normal_l,
        entity: c.entity.clone(),
        dist: c.dist.clone(),
        valid: c.valid.clone(),
        reason: c.reason.clone(),
    };
    let mut used_n = reserve(n_used as usize)?;
    for (s, (nv, w)) in corr_l.normal.iter().zip(&w_eff).enumerate() {
        if *w > 0.0 && c.valid.get(s) == Some(&true) {
            used_n.push((*nv, *w));
        }
    }
    let rows = build_rows(p.metric, &moved_l, &corr_l, &w_eff, &ctx.free_cs)
        .map_err(|error| BestfitError::Metric { iteration, error })?;
    drop(corr_l);
    if rows.len() as u64 != n_rows {
        return Err(BestfitError::Internal("row count"));
    }
    // 7. Objective.
    let objective = red::sum_sq(rows.r()).map_err(|error| BestfitError::Numeric { iteration, error })?;
    // 8. Parameter Jacobian.
    let jp6 = parameter_rows(&lin, rows.j(), iteration)?;
    let jp = reduced_jacobian(p.constraints, &jp6).map_err(|error| BestfitError::Constraint { iteration, error })?;
    drop(jp6);
    let mut used_l = reserve(n_used as usize)?;
    for (s, (y, w)) in moved_l.iter().zip(&w_eff).enumerate() {
        if *w > 0.0 && c.valid.get(s) == Some(&true) {
            used_l.push(*y);
        }
    }
    let r = rows.r().to_vec();
    Ok(State {
        iteration,
        lin,
        moved,
        corr,
        excluded,
        exclusion,
        r,
        jp,
        used_l,
        used_n,
        objective,
        eligible: eligible.len() as u64,
        n_used,
        n_rows,
    })
}

/// How far rounding moves a point: a vector to a foot that is shorter points anywhere.
fn blur_of(ctx: &Ctx<'_, '_, '_, '_>, moved: &[V3], iteration: u64) -> Result<f64, BestfitError> {
    let numeric = |error| BestfitError::Numeric { iteration, error };
    let (reach, _, _) = extent(moved, &[0.0; 3]);
    let (far, _, _) = extent(&ctx.xs, &[0.0; 3]);
    let far = f::total_max(1.0, reach).and_then(|x| f::total_max(x, far)).map_err(numeric)?;
    Ok(STEP_ROUNDING * far)
}

/// The twist rows mapped onto the six `ALN.BFIT.CONSTR` parameters (module docs).
fn parameter_rows(lin: &Linearisation, twist: &Jacobian, iteration: u64) -> Result<Vec<[f64; 6]>, BestfitError> {
    if twist.cols() != 6 {
        return Err(BestfitError::Internal("twist columns"));
    }
    let map = TwistMap::new(lin);
    let mut out = reserve(twist.rows())?;
    for row in twist.data().chunks_exact(6) {
        let Ok(&row) = <&[f64; 6]>::try_from(row) else {
            return Err(BestfitError::Internal("twist row"));
        };
        out.push(map.row(row).ok_or(BestfitError::NonFinite { iteration, op: "parameter_jacobian" })?);
    }
    Ok(out)
}

/// The chain rule from a twist in lock-frame coordinates to the parameters at one linearisation
/// (module docs). The feature best-fit uses it too.
pub(crate) struct TwistMap {
    w: [V3; 3],
    u: [V3; 3],
}

impl TwistMap {
    pub(crate) fn new(lin: &Linearisation) -> TwistMap {
        let p = lin.params();
        let [_, sb, sc] = lin.sin();
        let [_, cb, cc] = lin.cos();
        let t = [p[0], p[1], p[2]];
        let w = [[cc * cb, sc * cb, -sb], [-sc, cc, 0.0], [0.0, 0.0, 1.0]];
        TwistMap { w, u: [cross(&t, &w[0]), cross(&t, &w[1]), cross(&t, &w[2])] }
    }

    /// The axes of the turns by the three angles, in the lock frame.
    pub(crate) fn axes(&self) -> &[V3; 3] {
        &self.w
    }

    /// `[g_v | g_w]` as a row over `(tx, ty, tz, a, b, c)`; `None` when it is not finite.
    pub(crate) fn row(&self, [g0, g1, g2, g3, g4, g5]: [f64; 6]) -> Option<[f64; 6]> {
        let gv = [g0, g1, g2];
        let gw = [g3, g4, g5];
        let e = |j: usize| dot3(&gv, &self.u[j]) + dot3(&gw, &self.w[j]);
        let r = [gv[0], gv[1], gv[2], e(0), e(1), e(2)];
        r.iter().all(|x| x.is_finite()).then_some(r)
    }
}

// ------------------------------------------------------------------ the step

/// `δ = argmin |J δ + r|` by fixed-block Householder QR of `[J | r]` (module docs).
pub(crate) fn solve_step(jp: &Jacobian, r: &[f64], iteration: u64) -> Result<Vec<f64>, BestfitError> {
    let num = |error| BestfitError::Numeric { iteration, error };
    let n = jp.cols();
    let m = jp.rows();
    if n == 0 || r.len() != m {
        return Err(BestfitError::Internal("step shape"));
    }
    let w = n + 1;
    let total = if m < w { w } else { m };
    let mut tri: Option<Vec<f64>> = None;
    let mut pos = 0usize;
    while pos < total {
        let (head, room) = match &tri {
            Some(t) => (t.len() / w, MAX_DIM - w),
            None => (0, MAX_DIM),
        };
        let remaining = total - pos;
        let take = if remaining < room { remaining } else { room };
        let mut block = reserve((head + take) * w)?;
        if let Some(t) = &tri {
            block.extend_from_slice(t);
        }
        for i in pos..pos + take {
            if i < m {
                let (Some(row), Some(ri)) = (jp.row(i), r.get(i)) else {
                    return Err(BestfitError::Internal("step row"));
                };
                block.extend_from_slice(row);
                block.push(*ri);
            } else {
                block.extend(core::iter::repeat_n(0.0, w));
            }
        }
        let a = Mat::new(head + take, w, block).map_err(num)?;
        let fac = qr(&a, 0.0).map_err(num)?;
        tri = Some(fac.r().map_err(num)?.into_data());
        pos += take;
    }
    let t = tri.ok_or(BestfitError::Internal("step triangle"))?;
    if t.len() != w * w {
        return Err(BestfitError::Internal("step triangle"));
    }
    let mut rr = reserve(n * n)?;
    let mut rhs = reserve(n)?;
    for row in t.chunks_exact(w).take(n) {
        let (Some(lead), Some(last)) = (row.get(..n), row.get(n)) else {
            return Err(BestfitError::Internal("step triangle"));
        };
        rr.extend_from_slice(lead);
        rhs.push(-*last);
    }
    let rm = Mat::new(n, n, rr).map_err(num)?;
    match solve_upper(&rm, &rhs, 0.0) {
        Ok(x) => Ok(x),
        Err(NumError::Singular { .. }) => Err(BestfitError::SingularStep { iteration }),
        Err(error) => Err(num(error)),
    }
}

/// The rows of a step of point to point on the squared distances (module docs), with one kind of gradient for every
/// `pull`: of the three rows of a point the one along the vector to its foot, whose value is the distance, and up
/// to two across it, whose value is 0. The part across is there in full where the foot is held by an edge, and
/// `pull` times elsewhere. `None` when these rows do not determine every free direction.
fn distance_rows(
    st: &State,
    cs: &ConstraintSet,
    blur: f64,
    pull: f64,
    iteration: u64,
) -> Result<Option<(Jacobian, Vec<f64>)>, BestfitError> {
    let numeric = |error| BestfitError::Numeric { iteration, error };
    let cols = st.jp.cols();
    let mut data = reserve(st.used_n.len().saturating_mul(3 * cols))?;
    let mut r = reserve(st.used_n.len().saturating_mul(3))?;
    let root = f::sqrt(pull).map_err(numeric)?;
    for (k, (normal, w)) in st.used_n.iter().enumerate() {
        let Some(&v) = st.r.get(3 * k..3 * k + 3).and_then(|x| <&V3>::try_from(x).ok()) else {
            return Err(BestfitError::Internal("distance rows"));
        };
        let mut row = |u: &V3, scale: f64, value: f64| {
            for j in 0..cols {
                let at = |i: usize| st.jp.row(3 * k + i).and_then(|row| row.get(j)).copied().unwrap_or(0.0);
                data.push(scale * dot3(u, &[at(0), at(1), at(2)]));
            }
            r.push(value);
        };
        let d = red::norm2(&v).map_err(numeric)?;
        // A vector as short as the rounding of the coordinates points anywhere.
        let short = f::sqrt(*w).map_err(numeric)? * blur;
        if d <= short {
            row(normal, 1.0, dot3(&v, normal));
            continue;
        }
        let u = v.map(|x| x / d);
        row(&u, 1.0, d);
        // Inside a smooth face the vector is along the normal. If not, an edge or a corner holds the foot: the edge
        // is across both, and the point cannot slide in the third direction.
        let edge = cross(&u, normal);
        let tilt = red::norm2(&edge).map_err(numeric)?;
        let held = tilt * d > EDGE_TILT * d + short;
        if held {
            let edge = edge.map(|x| x / tilt);
            row(&cross(&u, &edge), 1.0, 0.0);
            if pull > 0.0 {
                row(&edge, root, 0.0);
            }
        } else if pull > 0.0 {
            let axis = if u[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let across = cross(&u, &axis);
            let size = red::norm2(&across).map_err(numeric)?;
            let across = across.map(|x| x / size);
            row(&across, root, 0.0);
            row(&cross(&u, &across), root, 0.0);
        }
    }
    let jp = Jacobian::from_rows(cols, data).ok_or(BestfitError::Internal("distance rows"))?;
    let d = match diagnose_reduced(&jp, cs.locks(), &st.used_l, Threshold::DEFAULT) {
        Ok(d) => d,
        Err(_) => return Ok(None),
    };
    let open = d.warnings().iter().any(|w| matches!(w, CondWarning::UnobservableDof { .. }));
    Ok((!open).then_some((jp, r)))
}

/// The rows of a step of `point_to_plane` that pulls every point towards its foot, three for each: the same gradient
/// as the rows of the metric, and as much resistance to every motion.
fn pulled_rows(st: &State, cs: &ConstraintSet, iteration: u64) -> Result<(Jacobian, Vec<f64>), BestfitError> {
    let numeric = |error| BestfitError::Numeric { iteration, error };
    let map = TwistMap::new(&st.lin);
    let free: Vec<usize> = cs.locks().free().map(|d| d as usize).collect();
    let mut data = reserve(st.used_n.len().saturating_mul(3 * free.len()))?;
    let mut r = reserve(st.used_n.len().saturating_mul(3))?;
    for (((n, w), y), value) in st.used_n.iter().zip(&st.used_l).zip(&st.r) {
        let root = f::sqrt(*w).map_err(numeric)?;
        for (k, along) in n.iter().enumerate() {
            let e: V3 = core::array::from_fn(|i| if i == k { root } else { 0.0 });
            let [a, b, c] = cross(y, &e);
            let row = map.row([e[0], e[1], e[2], a, b, c]);
            let row = row.ok_or(BestfitError::NonFinite { iteration, op: "parameter_jacobian" })?;
            data.extend(free.iter().filter_map(|d| row.get(*d).copied()));
            r.push(value * along);
        }
    }
    let rows = Jacobian::from_rows(free.len(), data).ok_or(BestfitError::Internal("pulled rows"))?;
    Ok((rows, r))
}

/// Refuses an unobservable step; returns the diagnostics' other warning (`ill_conditioned`).
fn check_observable(
    st: &State,
    cs: &ConstraintSet,
    threshold: Threshold,
    iteration: u64,
) -> Result<Option<CondWarning>, BestfitError> {
    let d = diagnose_reduced(&st.jp, cs.locks(), &st.used_l, threshold)
        .map_err(|error| BestfitError::Cond { iteration, error })?;
    let mut other = None;
    for w in d.warnings() {
        if let CondWarning::UnobservableDof { count } = w {
            return Err(BestfitError::UnobservableStep { iteration, count: *count, weakest: d.weakest_dof().name() });
        }
        other = Some(*w);
    }
    Ok(other)
}

/// What to do about a run of point to point that did not converge.
const ADVICE_PLANE: &str =
    "use the metric point_to_plane, which has the same solution on smooth faces, or start nearer to it";
/// An ordinary step of point to point that leaves more than this part of the objective is slow.
const SLOW: f64 = 0.25;
/// The part of [`STEP_ROUNDING`] that a distance is off by the rounding of the coordinates, 4 units of roundoff.
const DISTANCE_ROUNDING: f64 = 0.062_5;
/// The sine of the angle to the normal from which on an edge or a corner holds a foot.
const EDGE_TILT: f64 = 1e-6;
/// How much of the pull comes in at least after a step that failed, and what counts as none.
const PULL_LEAST: f64 = 0.015_625;
/// By which factor the pull changes.
const PULL_FACTOR: f64 = 8.0;

/// The step of Newton from the state `st` ([`crate::newton`]), with the curvature that every point adds there. The
/// points that take part now do, whatever a limit or a policy would say of them a little to the side. An
/// error says why there is none.
fn whole_step(
    ctx: &Ctx<'_, '_, '_, '_>,
    st: &State,
    finer: i32,
    cancel: &AtomicBool,
) -> Result<Vec<f64>, newton::Lack> {
    let known = || {
        let locks = ctx.params.constraints.locks();
        let valid = &st.corr.correspondences().valid;
        let out = |s: &usize| st.excluded.binary_search(s).is_ok();
        let used: Vec<usize> = (0..ctx.xs.len())
            .filter(|s| valid.get(*s) == Some(&true) && ctx.weights.get(*s).is_some_and(|w| *w > 0.0) && !out(s))
            .collect();
        let (reach, _, _) = extent(&st.moved, &[0.0; 3]);
        let least = if reach > 0.0 { reach } else { 1.0 };
        let (corners, size) = newton::corners(used.iter().filter_map(|s| ctx.xs.get(*s).copied()), least)?;
        let free: Vec<usize> = locks.free().map(|d| d as usize).collect();
        let mut motion = Vec::with_capacity(24 * free.len());
        for c in &corners {
            for row in st.lin.jacobian_rows(c).ok()? {
                motion.extend(free.iter().filter_map(|d| row.get(*d).copied()));
            }
        }
        let directions = newton::directions(motion, free.len())?;
        let blur = STEP_ROUNDING * DISTANCE_ROUNDING * reach;
        let (g, noise) =
            curve::curvature(ctx, st, &used, &free, &directions, (curve::nudge(size, blur, finer), blur), cancel)?;
        Some((g, noise, directions))
    };
    let (g, noise, directions) = known().ok_or(newton::Lack::Unknown)?;
    newton::solve(&g, &(st.jp.clone(), st.r.clone()), &directions, noise)
}

/// Where `step` leads from `at`: the free parameters, the pose and the increments.
fn go(
    cs: &ConstraintSet,
    at: &Linearisation,
    free: &[f64],
    step: &[f64],
    k: u64,
) -> Result<(Vec<f64>, Linearisation, f64, f64), BestfitError> {
    let mut next = reserve(free.len())?;
    for (a, d) in free.iter().zip(step) {
        next.push(a + d);
    }
    let lin = linearise(cs, &next).map_err(|error| BestfitError::Constraint { iteration: k, error })?;
    let (dt, dr) = increments(at, &lin, k)?;
    Ok((next, lin, dt, dr))
}

type Advanced = (Vec<f64>, f64, f64, State);

/// The state after `step`, with the free parameters and the increments.
fn advance(
    ctx: &Ctx<'_, '_, '_, '_>,
    cur: &State,
    free: &[f64],
    step: &[f64],
    k: u64,
    cancel: &AtomicBool,
) -> Result<Advanced, BestfitError> {
    let (next, lin, dt, dr) = go(ctx.params.constraints, &cur.lin, free, step, k)?;
    let st = evaluate(ctx, lin, k, cancel)?;
    Ok((next, dt, dr, st))
}

/// `(dt, dr)` of the step from `a` to `b` (module docs).
pub(crate) fn increments(a: &Linearisation, b: &Linearisation, iteration: u64) -> Result<(f64, f64), BestfitError> {
    let num = |error| BestfitError::Numeric { iteration, error };
    let (pa, pb) = (a.params(), b.params());
    let dt = red::norm2(&[pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]]).map_err(num)?;
    let d = mat_mul(&b.pose().r(), &transpose(&a.pose().r()));
    let vee = [d[2][1] - d[1][2], d[0][2] - d[2][0], d[1][0] - d[0][1]];
    let s = red::norm2(&vee).map_err(num)? * 0.5;
    let c = (((d[0][0] + d[1][1]) + d[2][2]) - 1.0) * 0.5;
    let dr = f::atan2(s, c).map_err(num)?;
    if !(dt.is_finite() && dr.is_finite()) {
        return Err(BestfitError::NonFinite { iteration, op: "increments" });
    }
    Ok((dt, dr))
}

// ------------------------------------------------------------------ the report

fn reason(code: &str) -> Result<Disposition, BestfitError> {
    Ok(Disposition::Rejected(RejectReason::new(code).map_err(BestfitError::Report)?))
}

fn build_report(ctx: &Ctx<'_, '_, '_, '_>, st: &State) -> Result<ResidualReport, BestfitError> {
    let all = ctx.params.constraints.combined_weights();
    let weighted = all.iter().all(|w| *w > 0.0);
    let c = st.corr.correspondences();
    let mut b = ReportBuilder::new();
    let mut scope = ctx.scope.iter().enumerate().peekable();
    let mut excluded = st.excluded.iter().peekable();
    for (i, &wi) in all.iter().enumerate() {
        let weight = if weighted { Some(wi) } else { None };
        let in_scope = match scope.peek() {
            Some(&(s, &m)) if m == i => {
                scope.next();
                Some(s)
            }
            _ => None,
        };
        let (residual_m, vector_m, disposition) = match in_scope {
            None => (0.0, None, reason("out_of_scope")?),
            Some(s) => {
                let is_excluded = excluded.peek().is_some_and(|&&e| e == s);
                if is_excluded {
                    excluded.next();
                }
                let (Some(&valid), Some(&why)) = (c.valid.get(s), c.reason.get(s)) else {
                    return Err(BestfitError::Internal("report index"));
                };
                if !valid {
                    (0.0, None, reason(why.code())?)
                } else {
                    let (Some(y), Some(q), Some(nv)) = (st.moved.get(s), c.foot.get(s), c.normal.get(s)) else {
                        return Err(BestfitError::Internal("report index"));
                    };
                    let d = sub(y, q);
                    // At an edge or a corner the distance is that to it, as in the objective.
                    let held = st.corr.holds().get(s) == Some(&Hold::Held);
                    let sd = match c.dist.get(s) {
                        Some(dist) if held => signed_distance(y, q, nv, *dist),
                        _ => dot3(nv, &d),
                    };
                    let disp = if wi == 0.0 {
                        reason("zero_weight")?
                    } else if is_excluded {
                        reason("outlier")?
                    } else {
                        Disposition::Used
                    };
                    (sd, Some(d), disp)
                }
            }
        };
        let entry = Entry {
            reference: EntryRef { input: 0, item: i as u64 },
            kind: EntryKind::Point,
            residual_m,
            vector_m,
            weight,
        };
        b.push(entry, disposition).map_err(BestfitError::Report)?;
    }
    b.finish().map_err(BestfitError::Report)
}

// ------------------------------------------------------------------ the entry point

/// The surface best-fit of `measured` to `reference` (module docs;
/// REQ-ALN.BFIT.ICP.LOOP-001 to -006, -008). The start pose is the constraint set's.
pub fn bestfit(
    measured: &PointSet,
    reference: Reference<'_, '_, '_>,
    params: &BestfitParams<'_>,
    cancel: &AtomicBool,
) -> Result<BestfitOutput, BestfitError> {
    let cs = params.constraints;
    // 1. Counts.
    let n_measured = usize::try_from(measured.len())
        .ok()
        .filter(|&n| n == cs.n_points())
        .ok_or(BestfitError::PointCountMismatch { measured: measured.len(), constraint_points: cs.n_points() })?;
    // 2. Scope.
    let scope = scope_indices(params.scope.measured, n_measured)?;
    // 3. Threads.
    if params.threads == 0 || params.threads > MAX_THREADS {
        return Err(BestfitError::InvalidThreads { threads: params.threads });
    }
    // 4. Maximum distance.
    if let Some(d) = params.max_corr_distance {
        check_max_distance(d, MAX_DISTANCE_FLOOR_M, None)?;
    }
    // 5. Outlier policy.
    let policy = match &params.outlier {
        None => None,
        Some(spec) => Some(Policy::new(spec, measured.len())?),
    };
    // 6. Stop criteria.
    params.stop.validate().map_err(|error| BestfitError::Stop { iteration: None, error })?;

    let mut xs = reserve(scope.len())?;
    let mut weights = reserve(scope.len())?;
    for &i in &scope {
        xs.push(measured.point(i as u64).ok_or(BestfitError::Internal("measured index"))?);
        weights.push(cs.combined_weights().get(i).copied().ok_or(BestfitError::Internal("weight index"))?);
    }
    let tree = FrameTree::new();
    let fctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let free_cs =
        validate(DofLocks::NONE, LockFrameRef::Parent, &fctx, &Rigid::IDENTITY, &WeightSpec::default(), xs.len())
            .map_err(|error| BestfitError::Constraint { iteration: 0, error })?;
    let lock_inv = Transform::Rigid(cs.lock_frame())
        .inverse()
        .map_err(|_| BestfitError::NonFinite { iteration: 0, op: "lock_frame" })?;
    let border =
        Border::of(reference, params.scope.patches).map_err(|error| BestfitError::Corr { iteration: 0, error })?;
    let ctx = Ctx { params, reference, n_measured, scope, xs, weights, free_cs, lock_inv, policy, border };

    let constr = |iteration| move |error| BestfitError::Constraint { iteration, error };
    let mut free = reserve(cs.n_free())?;
    free.extend(core::iter::repeat_n(0.0, cs.n_free()));
    let lin0 = linearise(cs, &free).map_err(constr(0))?;
    let mut cur = evaluate(&ctx, lin0, 0, cancel)?;
    let mut statuses = reserve(1)?;
    statuses.push(cur.status(None, None, false, None));
    // The shifts are those of the origin of the lock frame. The image of the origin of the data counts as a
    // point, because that is the translation of the pose.
    let mut places = cur.moved.clone();
    places.push(cur.lin.pose().t());
    let (_, _, lever) = extent(&places, &cs.lock_frame().t());
    let (reach, size, _) = extent(&cur.moved, &[0.0; 3]);
    let mut monitor = StopMonitor::new(params.stop, cur.objective)
        .map_err(|error| BestfitError::Stop { iteration: Some(0), error })?
        .with_extent(reach, size, lever);
    let numeric = |error| BestfitError::Numeric { iteration: 0, error };
    let far = f::total_max(1.0, reach).and_then(|x| f::total_max(x, lever)).map_err(numeric)?;
    let blur = STEP_ROUNDING * far;
    let weight = red::sum(&ctx.weights).map_err(numeric)?;
    // How much rounding can change an objective when every distance is off by `e`: `2 e sum(w d) + e^2 sum(w)`, the
    // first sum by the inequality of Cauchy and Schwarz.
    let noise = |objective: f64| {
        let e = blur * DISTANCE_ROUNDING;
        2.0 * e * f::sqrt(objective * weight).unwrap_or(0.0) + weight * e * e
    };
    let mut recorder = HistoryRecorder::new();
    // The best state when it is not `cur`.
    let mut best: Option<State> = None;
    let mut verdict = Verdict::Continue;
    // The part of the pull in the steps of point to point: 1 is the ordinary step.
    let (mut slow, mut pull) = (false, 1.0f64);
    // How often a step of Newton did not hold what it promised.
    let mut finer = 0i32;
    // Why the last iteration had no step of Newton.
    let mut lack = None;
    let (mut whole, mut again, mut pause): (Option<Vec<f64>>, u64, u64) = (None, 0, 2);
    for k in 1..=params.stop.max_iterations {
        if cancel.load(Ordering::Acquire) {
            return Err(BestfitError::Cancelled { iteration: k });
        }
        let conditioning = check_observable(&cur, cs, params.cond_threshold, k)?;
        let (mut taken, mut failed) = (None, false);
        let better = |a: &Advanced| a.3.objective <= cur.objective + noise(cur.objective);
        if let Some(step) = whole.take() {
            taken = match advance(&ctx, &cur, &free, &step, k, cancel) {
                Err(e @ (BestfitError::Cancelled { .. } | BestfitError::AllocationFailed)) => return Err(e),
                Err(_) => None,
                Ok(a) => Some(a).filter(better),
            };
            failed = taken.is_none();
            finer += i32::from(failed);
        }
        // Only the steps of Newton that were taken say whether the curvature is right.
        let tried = taken.is_some();
        if taken.is_none() && slow && pull < 1.0 {
            // Whatever goes wrong on the way to try is a reason to take the ordinary step, not to end the run.
            let attempt = || -> Result<Option<Advanced>, BestfitError> {
                let Some((jd, rd)) = distance_rows(&cur, cs, blur, pull, k)? else { return Ok(None) };
                advance(&ctx, &cur, &free, &solve_step(&jd, &rd, k)?, k, cancel).map(Some)
            };
            taken = match attempt() {
                Err(e @ (BestfitError::Cancelled { .. } | BestfitError::AllocationFailed)) => return Err(e),
                Err(_) => None,
                Ok(found) => found.filter(better),
            };
            pull = match taken {
                Some(_) if pull <= PULL_LEAST => 0.0,
                Some(_) => pull / PULL_FACTOR,
                None => f::total_max(PULL_LEAST, pull * PULL_FACTOR).unwrap_or(1.0),
            };
        }
        let was_whole = tried;
        let (next, dt, dr, st) = match taken {
            Some(taken) => taken,
            None => {
                let ordinary = advance(&ctx, &cur, &free, &solve_step(&cur.jp, &cur.r, k)?, k, cancel)?;
                // Next to edges a step along the distances can go too far. The one that pulls every point towards its
                // foot never raises the objective.
                let kinks = params.metric == Metric::PointToPlane && cur.corr.holds().contains(&Hold::Held);
                if kinks && !better(&ordinary) {
                    let (rows, r) = pulled_rows(&cur, cs, k)?;
                    advance(&ctx, &cur, &free, &solve_step(&rows, &r, k)?, k, cancel)?
                } else {
                    ordinary
                }
            }
        };
        recorder
            .record(IterationRow {
                iteration: k,
                objective: st.objective,
                d_translation: dt,
                d_rotation: dr,
                n_used: st.n_used,
            })
            .map_err(BestfitError::History)?;
        let (prev_best, _) = monitor.best();
        let mut onward: Option<Vec<f64>> = None;
        let newton = was_whole.then_some((dt, dr));
        lack = None;
        verdict = monitor
            .update_with(k, dt, dr, st.objective, || {
                let ends = dt <= params.stop.translation_tol && dr <= params.stop.rotation_tol;
                if !ends && k < again {
                    return None;
                }
                let step = match whole_step(&ctx, &st, finer, cancel) {
                    Ok(step) => step,
                    Err(why) => {
                        (failed, lack) = (true, Some(why));
                        return None;
                    }
                };
                let (to, _, dt, dr) = go(cs, &st.lin, &next, &step, k).ok()?;
                let slow = |(t, r): (f64, f64)| dt > 0.5 * t && dr > 0.5 * r;
                finer += i32::from(newton.is_some_and(slow));
                onward = Some(to.iter().zip(&next).map(|(a, b)| a - b).collect());
                Some(Next::Checked { now: (dt, dr), before: newton })
            })
            .map_err(|error| BestfitError::Stop { iteration: Some(k), error })?;
        if cancel.load(Ordering::Acquire) {
            return Err(BestfitError::Cancelled { iteration: k });
        }
        // Where it failed it is tried again, but not at once: it costs more than an ordinary step.
        if failed {
            (again, pause) = (k.saturating_add(pause), pause.saturating_mul(2));
        }
        // The step of Newton is taken when it is known and the run does not end with it.
        whole = onward.filter(|_| !verdict.is_terminal());
        // The faster step is taken once the ordinary one is slow. What the steps before tell about their shrinking
        // does not hold for it.
        if !slow && params.metric == Metric::PointToPoint && st.objective > cur.objective * SLOW {
            (slow, pull) = (true, 0.0);
            if !verdict.is_terminal() {
                monitor.restart();
            }
        }
        let (best_k, best_f) = monitor.best();
        let tie = best_k != k && st.objective == best_f;
        let prev = core::mem::replace(&mut cur, st);
        if best_k == k {
            best = None;
        } else if prev_best == prev.iteration {
            best = Some(prev);
        }
        statuses.try_reserve(1).map_err(|_| BestfitError::AllocationFailed)?;
        statuses.push(cur.status(Some(verdict), Some((dt, dr)), tie, conditioning));
        free = next;
        if verdict.is_terminal() {
            break;
        }
    }
    if !verdict.is_terminal() {
        return Err(BestfitError::Internal("no terminal verdict"));
    }
    let outcome = monitor.outcome().ok_or(BestfitError::Internal("no outcome"))?;
    let pose_iteration = outcome.pose_iteration();
    let fin = if pose_iteration == cur.iteration {
        cur
    } else {
        best.filter(|b| b.iteration == pose_iteration).ok_or(BestfitError::Internal("best state"))?
    };
    // Its own rows hold every direction, so that only these show that the part can slide.
    let open = outcome.unsteady()
        && params.metric == Metric::PointToPoint
        && distance_rows(&fin, cs, blur, 0.0, pose_iteration)?.is_none_or(|(rows, _)| {
            diagnose_reduced(&rows, cs.locks(), &fin.used_l, params.cond_threshold)
                .is_ok_and(|d| !d.warnings().is_empty())
        });
    let stopped_by = outcome.stopped_by().map_err(BestfitError::History)?;
    let history = recorder.finish(stopped_by, cs, fin.lin.certified()).map_err(BestfitError::History)?;
    let diagnostics = diagnose_reduced(&fin.jp, cs.locks(), &fin.used_l, params.cond_threshold)
        .map_err(|error| BestfitError::Cond { iteration: pose_iteration, error })?
        .with_history(history.clone());
    let report = build_report(&ctx, &fin)?;
    let mut notes = reserve(fin.corr.notes().len())?;
    for nt in fin.corr.notes() {
        let s = usize::try_from(nt.index).map_err(|_| BestfitError::Internal("note index"))?;
        let i = ctx.scope.get(s).copied().ok_or(BestfitError::Internal("note index"))?;
        notes.push(CorrNote { index: i as u64, kind: nt.kind });
    }
    let mut warnings = Vec::new();
    let (best_iteration, best_objective) = monitor.best();
    if outcome.status() == FitStatus::Ok && best_iteration != pose_iteration && best_objective < fin.objective {
        warnings.push(LoopWarning::ConvergedAboveBest { best_iteration, best_objective });
    }
    if outcome.status() == FitStatus::Ok {
        for w in diagnostics.warnings() {
            if let CondWarning::UnobservableDof { count } = w {
                let weakest = diagnostics.weakest_dof().kind();
                warnings.push(LoopWarning::FinalStateUnobservable { count: *count, weakest });
            }
        }
    }
    let mut provisional = vec![ProvisionalRule::UnobservableGuard];
    if params.cond_threshold.basis() == ThresholdBasis::DefaultUnverified {
        provisional.push(ProvisionalRule::DefaultCondThreshold);
    }
    let gated = matches!(
        params.outlier.map(|s| s.policy),
        Some(OutlierPolicy::NominalGate { .. } | OutlierPolicy::ToleranceBand { .. })
    );
    if params.max_corr_distance.is_some() || gated {
        provisional.push(ProvisionalRule::DistanceFloor);
    }
    Ok(BestfitOutput {
        status: outcome.status(),
        verdict: outcome.verdict(),
        rest: outcome.rest(),
        advice: match (params.metric, outcome.advice()) {
            (Metric::PointToPoint, Some(_)) if open => Some(ADVICE_OPEN),
            (Metric::PointToPoint, Some(_)) if outcome.unsteady() => Some(ADVICE_PLANE),
            (_, advice) => advice,
        },
        open: outcome.open() && lack == Some(newton::Lack::Open),
        held: fin.lin.params(),
        pose: fin.lin.certified().clone(),
        pose_iteration,
        last_iteration: outcome.last_iteration(),
        metric: params.metric,
        report,
        history,
        diagnostics,
        exclusion: fin.exclusion.clone(),
        iterations: statuses,
        notes,
        provisional,
        warnings,
    })
}
