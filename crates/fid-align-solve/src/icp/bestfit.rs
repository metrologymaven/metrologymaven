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
//!    constraint set over the in-scope points, so that no column is dropped yet);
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
use fid_geo_frame::{Rigid, Transform};
use fid_geo_types::{FrameRef, PointSet};
use fid_num::la::LaError;
use fid_num::{f, red, NumError};
use fid_types::{Determinism, SideEffect};

use super::corr::{correspond_prepared, CorrError, CorrNote, CorrOutput, CorrSummary, PreparedRef, Reference};
use super::metric::{Metric, MetricError, NORMAL_TOL};
use super::{CorrReason, MAX_DISTANCE_FLOOR_M};
use crate::cond::{
    centroid_and_length, check_observability_from_r, diagnose_from_r, diagnose_from_r_with_scale, AlignmentDiagnostics,
    CondError, CondWarning, MotionKind, Threshold, ThresholdBasis,
};
use crate::constr::{linearise, CertifiedPose, ConstrError, ConstraintSet, Linearisation, MAX_JACOBIAN_ROWS};
use crate::hist::{ConvergenceHistory, HistError, HistoryRecorder, IterationRow};
use crate::report::{
    Disposition, Entry, EntryKind, EntryRef, RejectReason, ReportBuilder, ReportError, ResidualReport,
};
use crate::stop::{FitStatus, StopCriteria, StopError, StopMonitor, Verdict};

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
    pose: CertifiedPose,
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

fn dot3(a: &V3, b: &V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross(a: &V3, b: &V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: &V3, b: &V3) -> V3 {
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

struct Ctx<'a, 'r, 's, 'b, 'e> {
    params: &'a BestfitParams<'a>,
    reference: Reference<'r, 's, 'b>,
    external_prepared: Option<&'e PreparedRef<'r, 's, 'b, 'a>>,
    prepared: Option<PreparedRef<'r, 's, 'b, 'a>>,
    n_measured: usize,
    /// In-scope measured indices, ascending.
    scope: Vec<usize>,
    /// In-scope measured coordinates.
    xs: Vec<V3>,
    /// In-scope combined weights.
    weights: Vec<f64>,
    /// True when every in-scope weight equals `1.0`.
    all_unit_weights: bool,
    /// Parent frame to lock frame.
    lock_inv: Transform,
    /// True when the lock frame equals the parent frame (`Rigid::IDENTITY`).
    lock_is_identity: bool,
    /// Precomputed `(centroid, rms_length_scale)` of `xs` for O(1) rigid-isometry scaling during
    /// intermediate observability checks when all in-scope points are used in the parent frame.
    base_scale: Option<(V3, f64)>,
    /// Recycled column-major QR workspace buffer across iterations (avoids per-iteration alloc/zero).
    scratch_cols: Option<Vec<f64>>,
    /// Free DoF column indices (first `n_free` entries).
    free_cols: [usize; 6],
    n_free: usize,
    policy: Option<Policy>,
}

struct State {
    iteration: u64,
    lin: Linearisation,
    /// Moved in-scope points, parent frame.
    moved: Vec<V3>,
    corr: CorrOutput,
    /// In-scope positions the policy excluded, ascending.
    excluded: Vec<usize>,
    exclusion: Option<LoopExclusion>,
    /// Column-major `[col_0 | ... | col_{n_cols - 1} | r]` buffer (`n_rows_usize * (n_cols + 1)`),
    /// consumed in place by [`State::ensure_qr`].
    qr_cols: Vec<f64>,
    qr_max_abs: f64,
    n_rows_usize: usize,
    n_cols: usize,
    /// Used points in lock frame, or `None` when identical to `self.moved`.
    used_l: Option<Vec<V3>>,
    /// Stack-allocated cached `(r_tri [n*n row-major upper triangle], rhs [len n])`.
    qr_cache: Option<([f64; 36], [f64; 6])>,
    objective: f64,
    eligible: u64,
    n_used: u64,
    n_rows: u64,
}

impl State {
    #[inline]
    fn used_points(&self) -> &[V3] {
        match &self.used_l {
            Some(v) => v,
            None => &self.moved,
        }
    }

    fn ensure_qr(
        &mut self,
        iteration: u64,
        recycle: Option<&mut Option<Vec<f64>>>,
    ) -> Result<(&[f64], &[f64]), BestfitError> {
        let n = self.n_cols;
        if self.qr_cache.is_none() {
            let mut cols = core::mem::take(&mut self.qr_cols);
            let pair = qr_reduce_cols_in_place(&mut cols, self.n_rows_usize, n, self.qr_max_abs, iteration)?;
            if let Some(slot) = recycle {
                *slot = Some(cols);
            }
            self.qr_cache = Some(pair);
        }
        match &self.qr_cache {
            Some((r_tri, rhs)) => Ok((&r_tri[..n * n], &rhs[..n])),
            None => Err(BestfitError::Internal("qr cache")),
        }
    }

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
    ctx: &mut Ctx<'_, '_, '_, '_, '_>,
    lin: Linearisation,
    iteration: u64,
    hints: Option<(&[u64], &[bool])>,
    cancel: &AtomicBool,
) -> Result<State, BestfitError> {
    let p = ctx.params;
    // 1-2. Fused moved points (exact `fid_geo_frame::xform::apply_point` op order) + resolution floor.
    let r_mat = lin.pose().r();
    let t_vec = lin.pose().t();
    let mut moved = reserve(ctx.xs.len())?;
    let mut max_coord = 0.0_f64;
    for x in &ctx.xs {
        let y0 = ((r_mat[0][0] * x[0] + r_mat[0][1] * x[1]) + r_mat[0][2] * x[2]) + t_vec[0];
        let y1 = ((r_mat[1][0] * x[0] + r_mat[1][1] * x[1]) + r_mat[1][2] * x[2]) + t_vec[1];
        let y2 = ((r_mat[2][0] * x[0] + r_mat[2][1] * x[1]) + r_mat[2][2] * x[2]) + t_vec[2];
        if !(y0.is_finite() && y1.is_finite() && y2.is_finite()) {
            return Err(BestfitError::NonFinite { iteration, op: "moved" });
        }
        let a0 = y0.abs();
        if a0 > max_coord {
            max_coord = a0;
        }
        let a1 = y1.abs();
        if a1 > max_coord {
            max_coord = a1;
        }
        let a2 = y2.abs();
        if a2 > max_coord {
            max_coord = a2;
        }
        moved.push([y0, y1, y2]);
    }
    let floor = f::total_max(MAX_DISTANCE_FLOOR_M, MAX_DISTANCE_REL * max_coord)
        .map_err(|e| BestfitError::Numeric { iteration, error: e })?;
    if let Some(d) = p.max_corr_distance {
        check_max_distance(d, floor, Some(iteration))?;
    }
    if let Some(pol) = &ctx.policy {
        pol.check_floor(floor, Some(iteration))?;
    }
    // 3. Correspondences (lazily prepare reference on iteration 0 to preserve refusal order).
    let prepared = match ctx.external_prepared {
        Some(ext) => ext,
        None => {
            if ctx.prepared.is_none() {
                let prep = PreparedRef::new(p.frame, ctx.reference, p.scope.patches)
                    .map_err(|error| BestfitError::Corr { iteration, error })?;
                ctx.prepared = Some(prep);
            }
            ctx.prepared.as_ref().ok_or(BestfitError::Internal("prepared ref"))?
        }
    };
    let corr =
        correspond_prepared(&moved, prepared, p.max_corr_distance, p.threads, hints, cancel).map_err(|e| match e {
            CorrError::Cancelled => BestfitError::Cancelled { iteration },
            error => BestfitError::Corr { iteration, error },
        })?;
    let c = corr.correspondences();
    let n = moved.len();
    if [c.foot.len(), c.normal.len(), c.entity.len(), c.dist.len(), c.valid.len(), c.reason.len()]
        .iter()
        .any(|&l| l != n)
    {
        return Err(BestfitError::Internal("correspondence length"));
    }
    // 4-5. Eligible count & optional outlier policy (skip `eligible` Vec alloc when no policy).
    let rpp = p.metric.rows_per_point() as u64;
    let mut excluded: Vec<usize> = Vec::new();
    let mut exclusion = None;
    let eligible_count: usize;
    if let Some(pol) = &ctx.policy {
        let mut eligible = reserve(n)?;
        for (s, (v, w)) in c.valid.iter().zip(&ctx.weights).enumerate() {
            if *v && *w > 0.0 {
                eligible.push(s);
            }
        }
        eligible_count = eligible.len();
        let rows_before = (eligible_count as u64).saturating_mul(rpp);
        if rows_before < MIN_ROWS {
            return Err(BestfitError::InsufficientCorrespondences { iteration, rows: rows_before });
        }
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
            eligible: eligible_count as u64,
            status: ex.status(),
        });
    } else if ctx.all_unit_weights {
        eligible_count = corr.summary().hits as usize;
        let rows_before = (eligible_count as u64).saturating_mul(rpp);
        if rows_before < MIN_ROWS {
            return Err(BestfitError::InsufficientCorrespondences { iteration, rows: rows_before });
        }
    } else {
        let mut cnt = 0usize;
        for (v, w) in c.valid.iter().zip(&ctx.weights) {
            if *v && *w > 0.0 {
                cnt += 1;
            }
        }
        eligible_count = cnt;
        let rows_before = (eligible_count as u64).saturating_mul(rpp);
        if rows_before < MIN_ROWS {
            return Err(BestfitError::InsufficientCorrespondences { iteration, rows: rows_before });
        }
    }
    let n_used = eligible_count.checked_sub(excluded.len()).ok_or(BestfitError::Internal("excluded count"))? as u64;
    let n_rows = n_used.saturating_mul(rpp);
    if n_rows < MIN_ROWS {
        return Err(BestfitError::InsufficientCorrespondences { iteration, rows: n_rows });
    }
    let n_rows_usize = usize::try_from(n_rows).map_err(|_| BestfitError::Internal("row count"))?;
    if n_rows_usize > MAX_JACOBIAN_ROWS {
        return Err(BestfitError::Metric { iteration, error: MetricError::InputLimit("rows") });
    }

    // 6-8. Fused lock-frame transform, weighted residual rows, parameter Jacobian mapping, and
    // free-column reduction written DIRECTLY into column-major `[col_0 | ... | col_{n-1} | r]`.
    let (qr_cols, qr_max_abs, used_l) =
        build_parameter_system(ctx, &lin, &moved, c, &excluded, n_used as usize, n_rows_usize, iteration)?;
    let r_start = ctx.n_free * n_rows_usize;
    let objective = red::sum_sq(&qr_cols[r_start..r_start + n_rows_usize])
        .map_err(|error| BestfitError::Numeric { iteration, error })?;

    Ok(State {
        iteration,
        lin,
        moved,
        corr,
        excluded,
        exclusion,
        qr_cols,
        qr_max_abs,
        n_rows_usize,
        n_cols: ctx.n_free,
        used_l,
        qr_cache: None,
        objective,
        eligible: eligible_count as u64,
        n_used,
        n_rows,
    })
}

#[inline(always)]
fn fmax_finite(a: f64, b: f64) -> f64 {
    if b > a {
        b
    } else {
        a
    }
}

type ParameterSystem = (Vec<f64>, f64, Option<Vec<V3>>);

#[allow(clippy::too_many_arguments)]
fn build_parameter_system(
    ctx: &mut Ctx<'_, '_, '_, '_, '_>,
    lin: &Linearisation,
    moved: &[V3],
    c: &super::Correspondences,
    excluded: &[usize],
    n_used: usize,
    n_rows: usize,
    iteration: u64,
) -> Result<ParameterSystem, BestfitError> {
    let metric = ctx.params.metric;
    let n_free = ctx.n_free;
    let w_cols = n_free + 1;
    let free_cols = &ctx.free_cols[..n_free];
    let params = lin.params();
    let [_, sb, sc] = lin.sin();
    let [_, cb, cc] = lin.cos();
    let t = [params[0], params[1], params[2]];
    let w_ax = [[cc * cb, sc * cb, -sb], [-sc, cc, 0.0], [0.0, 0.0, 1.0]];
    let u_ax = [cross(&t, &w_ax[0]), cross(&t, &w_ax[1]), cross(&t, &w_ax[2])];

    let total_len = n_rows.checked_mul(w_cols).ok_or(BestfitError::Internal("jacobian size"))?;
    let mut cols = match ctx.scratch_cols.take() {
        Some(mut buf) if buf.capacity() >= total_len => {
            if buf.len() < total_len {
                buf.resize(total_len, 0.0);
            } else {
                buf.truncate(total_len);
            }
            buf
        }
        _ => {
            let mut buf = reserve(total_len)?;
            buf.resize(total_len, 0.0);
            buf
        }
    };
    let capture_used = !(ctx.lock_is_identity && n_used == moved.len());
    let mut used_l = if capture_used { Some(reserve(n_used)?) } else { None };
    let mut max_abs = 0.0_f64;

    // Fast specialized path: unlocked 6-DoF point-to-plane in parent frame with unit weights and
    // no outlier exclusions (hoists all per-point branch checks outside the loop).
    if metric == Metric::PointToPlane
        && n_free == 6
        && ctx.lock_is_identity
        && ctx.all_unit_weights
        && excluded.is_empty()
    {
        let (c0, rest) = cols.split_at_mut(n_rows);
        let (c1, rest) = rest.split_at_mut(n_rows);
        let (c2, rest) = rest.split_at_mut(n_rows);
        let (c3, rest) = rest.split_at_mut(n_rows);
        let (c4, rest) = rest.split_at_mut(n_rows);
        let (c5, cr) = rest.split_at_mut(n_rows);
        let mut row = 0usize;
        for s in 0..moved.len() {
            let valid = c.valid[s];
            if valid != (c.reason[s] == CorrReason::Hit) {
                return Err(BestfitError::Metric {
                    iteration,
                    error: MetricError::InconsistentCorrespondence { index: s },
                });
            }
            if !valid {
                continue;
            }
            let x = moved[s];
            let q = c.foot[s];
            let nv = c.normal[s];
            let nn = (nv[0] * nv[0] + nv[1] * nv[1]) + nv[2] * nv[2];
            if (nn - 1.0).abs() > NORMAL_TOL {
                return Err(BestfitError::Metric { iteration, error: MetricError::NonUnitNormal { index: s } });
            }
            let d = [x[0] - q[0], x[1] - q[1], x[2] - q[2]];
            if let Some(ul) = &mut used_l {
                ul.push(x);
            }
            let res = (nv[0] * d[0] + nv[1] * d[1]) + nv[2] * d[2];
            let gw = [x[1] * nv[2] - x[2] * nv[1], x[2] * nv[0] - x[0] * nv[2], x[0] * nv[1] - x[1] * nv[0]];
            if !res.is_finite()
                || !(nv[0].is_finite() && nv[1].is_finite() && nv[2].is_finite())
                || !(gw[0].is_finite() && gw[1].is_finite() && gw[2].is_finite())
            {
                return Err(BestfitError::Metric { iteration, error: MetricError::NonFinite { index: s } });
            }
            let r3 = dot3(&nv, &u_ax[0]) + dot3(&gw, &w_ax[0]);
            let r4 = dot3(&nv, &u_ax[1]) + dot3(&gw, &w_ax[1]);
            let r5 = dot3(&nv, &u_ax[2]) + dot3(&gw, &w_ax[2]);
            if !(r3.is_finite() && r4.is_finite() && r5.is_finite()) {
                return Err(BestfitError::NonFinite { iteration, op: "parameter_jacobian" });
            }
            c0[row] = nv[0];
            c1[row] = nv[1];
            c2[row] = nv[2];
            c3[row] = r3;
            c4[row] = r4;
            c5[row] = r5;
            cr[row] = res;
            let m01 = fmax_finite(nv[0].abs(), nv[1].abs());
            let m23 = fmax_finite(nv[2].abs(), r3.abs());
            let m45 = fmax_finite(r4.abs(), r5.abs());
            let mr = fmax_finite(fmax_finite(m01, m23), fmax_finite(m45, res.abs()));
            max_abs = fmax_finite(max_abs, mr);
            row += 1;
        }
        if row != n_rows {
            return Err(BestfitError::Internal("row count"));
        }
        return Ok((cols, max_abs, used_l));
    }

    let mut ex_pos = 0usize;
    let li = &ctx.lock_inv;
    let mut row = 0usize;

    for s in 0..moved.len() {
        let is_excluded = excluded.get(ex_pos) == Some(&s);
        if is_excluded {
            ex_pos += 1;
        }
        let w = if is_excluded { 0.0 } else { ctx.weights[s] };
        let valid = c.valid[s];
        if valid != (c.reason[s] == CorrReason::Hit) {
            return Err(BestfitError::Metric {
                iteration,
                error: MetricError::InconsistentCorrespondence { index: s },
            });
        }
        if !valid || w == 0.0 {
            continue;
        }
        let x = if ctx.lock_is_identity {
            moved[s]
        } else {
            li.apply_point(&moved[s]).map_err(non_finite(iteration, "lock_frame"))?
        };
        let q = if ctx.lock_is_identity {
            c.foot[s]
        } else {
            li.apply_point(&c.foot[s]).map_err(non_finite(iteration, "lock_frame"))?
        };
        let nv = if ctx.lock_is_identity {
            c.normal[s]
        } else {
            li.apply_dir(&c.normal[s]).map_err(non_finite(iteration, "lock_frame"))?
        };
        if metric == Metric::PointToPlane {
            let nn = (nv[0] * nv[0] + nv[1] * nv[1]) + nv[2] * nv[2];
            if (nn - 1.0).abs() > NORMAL_TOL {
                return Err(BestfitError::Metric { iteration, error: MetricError::NonUnitNormal { index: s } });
            }
        }
        let sw = if w == 1.0 {
            1.0
        } else {
            f::sqrt(w).map_err(|_| BestfitError::Metric { iteration, error: MetricError::NonFinite { index: s } })?
        };
        let d = [x[0] - q[0], x[1] - q[1], x[2] - q[2]];
        if let Some(ul) = &mut used_l {
            ul.push(x);
        }
        match metric {
            Metric::PointToPlane => {
                let dot = (nv[0] * d[0] + nv[1] * d[1]) + nv[2] * d[2];
                let res = dot * sw;
                let cr = [x[1] * nv[2] - x[2] * nv[1], x[2] * nv[0] - x[0] * nv[2], x[0] * nv[1] - x[1] * nv[0]];
                let gv = [nv[0] * sw, nv[1] * sw, nv[2] * sw];
                let gw = [cr[0] * sw, cr[1] * sw, cr[2] * sw];
                if !res.is_finite() || gv.iter().any(|v| !v.is_finite()) || gw.iter().any(|v| !v.is_finite()) {
                    return Err(BestfitError::Metric { iteration, error: MetricError::NonFinite { index: s } });
                }
                let row6 = [
                    gv[0],
                    gv[1],
                    gv[2],
                    dot3(&gv, &u_ax[0]) + dot3(&gw, &w_ax[0]),
                    dot3(&gv, &u_ax[1]) + dot3(&gw, &w_ax[1]),
                    dot3(&gv, &u_ax[2]) + dot3(&gw, &w_ax[2]),
                ];
                if row6.iter().any(|v| !v.is_finite()) {
                    return Err(BestfitError::NonFinite { iteration, op: "parameter_jacobian" });
                }
                for (j, &col) in free_cols.iter().enumerate() {
                    let val = row6[col];
                    let a = val.abs();
                    if a > max_abs {
                        max_abs = a;
                    }
                    cols[j * n_rows + row] = val;
                }
                let ar = res.abs();
                if ar > max_abs {
                    max_abs = ar;
                }
                cols[n_free * n_rows + row] = res;
                row += 1;
            }
            Metric::PointToPoint => {
                let twist_rows = [
                    [1.0, 0.0, 0.0, 0.0, x[2], -x[1]],
                    [0.0, 1.0, 0.0, -x[2], 0.0, x[0]],
                    [0.0, 0.0, 1.0, x[1], -x[0], 0.0],
                ];
                for (k, tw) in twist_rows.iter().enumerate() {
                    let res = d[k] * sw;
                    let gv = [tw[0] * sw, tw[1] * sw, tw[2] * sw];
                    let gw = [tw[3] * sw, tw[4] * sw, tw[5] * sw];
                    if !res.is_finite() || gv.iter().any(|v| !v.is_finite()) || gw.iter().any(|v| !v.is_finite()) {
                        return Err(BestfitError::Metric { iteration, error: MetricError::NonFinite { index: s } });
                    }
                    let row6 = [
                        gv[0],
                        gv[1],
                        gv[2],
                        dot3(&gv, &u_ax[0]) + dot3(&gw, &w_ax[0]),
                        dot3(&gv, &u_ax[1]) + dot3(&gw, &w_ax[1]),
                        dot3(&gv, &u_ax[2]) + dot3(&gw, &w_ax[2]),
                    ];
                    if row6.iter().any(|v| !v.is_finite()) {
                        return Err(BestfitError::NonFinite { iteration, op: "parameter_jacobian" });
                    }
                    for (j, &col) in free_cols.iter().enumerate() {
                        let val = row6[col];
                        let a = val.abs();
                        if a > max_abs {
                            max_abs = a;
                        }
                        cols[j * n_rows + row] = val;
                    }
                    let ar = res.abs();
                    if ar > max_abs {
                        max_abs = ar;
                    }
                    cols[n_free * n_rows + row] = res;
                    row += 1;
                }
            }
        }
    }
    if row != n_rows {
        return Err(BestfitError::Internal("row count"));
    }
    Ok((cols, max_abs, used_l))
}

// ------------------------------------------------------------------ the step

/// Bounded chunk height for direct column-major Householder QR of `[J | r]`.
const QR_CHUNK_ROWS: usize = 4096;

/// Branchless Knuth TwoSum accumulation step (zero branches, no FMA, KNP-1).
#[inline(always)]
fn two_sum_step(sum: &mut f64, comp: &mut f64, x: f64) {
    let t = *sum + x;
    let v = t - *sum;
    *comp += (*sum - (t - v)) + (x - v);
    *sum = t;
}

/// 64-element blocked 4-way unrolled unscaled Euclidean norm (used when inputs are within
/// `[1e-100, 1e100]` so squares cannot overflow or underflow). Error stays bounded by ~16u
/// even for millions of rows via TwoSum across blocks.
#[inline]
fn norm2_fast_64(xs: &[f64]) -> Result<f64, NumError> {
    let (mut sum, mut comp) = (0.0_f64, 0.0_f64);
    for blk in xs.chunks(64) {
        let (mut s0, mut s1, mut s2, mut s3) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
        let mut ch = blk.chunks_exact(4);
        for c in &mut ch {
            s0 += c[0] * c[0];
            s1 += c[1] * c[1];
            s2 += c[2] * c[2];
            s3 += c[3] * c[3];
        }
        for &x in ch.remainder() {
            s0 += x * x;
        }
        two_sum_step(&mut sum, &mut comp, (s0 + s1) + (s2 + s3));
    }
    let tot = sum + comp;
    if !tot.is_finite() || tot < 1e-200 {
        return norm2_scaled_knp1(xs);
    }
    f::sqrt(tot)
}

/// KNP-1 scaled fallback Euclidean norm for extreme magnitudes (`< 1e-100` or `> 1e100`).
#[inline]
fn norm2_scaled_knp1(xs: &[f64]) -> Result<f64, NumError> {
    let mut scale = 0.0_f64;
    for &x in xs {
        if x.is_nan() {
            return Err(NumError::NotANumber { op: "qr.norm2", index: None });
        }
        let a = x.abs();
        if !a.is_finite() {
            return Err(NumError::Infinite { op: "qr.norm2", index: None });
        }
        if a > scale {
            scale = a;
        }
    }
    if scale == 0.0 {
        return Ok(0.0);
    }
    let inv = 1.0 / scale;
    let use_mul = inv.is_finite() && inv > 0.0;
    let (mut sum, mut comp) = (0.0_f64, 0.0_f64);
    for blk in xs.chunks(64) {
        let (mut s0, mut s1) = (0.0_f64, 0.0_f64);
        if use_mul {
            let mut ch = blk.chunks_exact(2);
            for c in &mut ch {
                let x0 = c[0] * inv;
                let x1 = c[1] * inv;
                s0 += x0 * x0;
                s1 += x1 * x1;
            }
            for &x in ch.remainder() {
                let v = x * inv;
                s0 += v * v;
            }
        } else {
            for &x in blk {
                let v = x / scale;
                s0 += v * v;
            }
        }
        two_sum_step(&mut sum, &mut comp, s0 + s1);
    }
    let sum_sq = sum + comp;
    if !sum_sq.is_finite() {
        return Err(NumError::Infinite { op: "qr.norm2", index: None });
    }
    let root = f::sqrt(if sum_sq < 0.0 { 0.0 } else { sum_sq })?;
    let out = scale * root;
    if !out.is_finite() {
        return Err(NumError::Infinite { op: "qr.norm2", index: None });
    }
    Ok(out)
}

/// 64-element blocked 4-way unrolled dot product with TwoSum across blocks (KNP-1, zero FMA,
/// fixed deterministic order, auto-vectorizable inner loop).
#[inline]
fn dot_fast_64(a: &[f64], b: &[f64]) -> Result<f64, NumError> {
    let (mut sum, mut comp) = (0.0_f64, 0.0_f64);
    let mut off = 0usize;
    let len = a.len();
    while off < len {
        let end = if off + 64 < len { off + 64 } else { len };
        let ab = &a[off..end];
        let bb = &b[off..end];
        let (mut s0, mut s1, mut s2, mut s3) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
        let mut ca = ab.chunks_exact(4);
        let mut cb = bb.chunks_exact(4);
        for (xa, xb) in (&mut ca).zip(&mut cb) {
            s0 += xa[0] * xb[0];
            s1 += xa[1] * xb[1];
            s2 += xa[2] * xb[2];
            s3 += xa[3] * xb[3];
        }
        for (&xa, &xb) in ca.remainder().iter().zip(cb.remainder()) {
            s0 += xa * xb;
        }
        two_sum_step(&mut sum, &mut comp, (s0 + s1) + (s2 + s3));
        off = end;
    }
    let out = sum + comp;
    if !out.is_finite() {
        return Err(NumError::Infinite { op: "qr.dot", index: None });
    }
    Ok(out)
}

/// In-place Householder QR of a column-major `rows x w_cols` block (`w_cols <= 7`, `rows >= w_cols`),
/// reducing the first `k_limit` columns (`n` on the final chunk, `w_cols` on intermediate chunks)
/// and returning the upper `w_cols x w_cols` triangle. Zero heap allocations!
fn qr_reduce_block_in_place(
    work: &mut [f64],
    rows: usize,
    w_cols: usize,
    k_limit: usize,
    use_unscaled_norm: bool,
    iteration: u64,
) -> Result<[f64; 49], BestfitError> {
    let num = |error| BestfitError::Numeric { iteration, error };
    for k in 0..k_limit {
        let (left, right) = work.split_at_mut((k + 1) * rows);
        let col_k = &mut left[k * rows..(k + 1) * rows];
        let v = &mut col_k[k..rows];
        let xnorm =
            if use_unscaled_norm { norm2_fast_64(v).map_err(num)? } else { norm2_scaled_knp1(v).map_err(num)? };
        if xnorm == 0.0 {
            continue;
        }
        let alpha = v[0];
        let beta = if alpha > 0.0 { -xnorm } else { xnorm };
        let u0 = alpha - beta;
        if !u0.is_finite() {
            return Err(num(NumError::Infinite { op: "la.qr", index: Some(k) }));
        }
        v[0] = 1.0;
        let inv_u0 = 1.0 / u0;
        if inv_u0.is_finite() && inv_u0 != 0.0 {
            for val in v[1..].iter_mut() {
                *val *= inv_u0;
            }
        } else {
            for val in v[1..].iter_mut() {
                *val /= u0;
            }
        }
        let tau = (beta - alpha) / beta;
        let rem_cols = w_cols - k - 1;
        for rel in 0..rem_cols {
            let col_j = &mut right[rel * rows + k..(rel + 1) * rows];
            let s = tau * dot_fast_64(v, col_j).map_err(num)?;
            if !s.is_finite() {
                return Err(num(NumError::Infinite { op: "la.qr", index: Some(k) }));
            }
            let mut ch_c = col_j.chunks_exact_mut(4);
            let mut ch_v = v.chunks_exact(4);
            for (xc, xv) in (&mut ch_c).zip(&mut ch_v) {
                xc[0] -= s * xv[0];
                xc[1] -= s * xv[1];
                xc[2] -= s * xv[2];
                xc[3] -= s * xv[3];
            }
            for (ci, &vi) in ch_c.into_remainder().iter_mut().zip(ch_v.remainder()) {
                *ci -= s * vi;
            }
        }
        v[0] = beta;
    }

    let mut tri = [0.0_f64; 49];
    for row in 0..w_cols {
        for col in row..w_cols {
            let val = work[col * rows + row];
            if !val.is_finite() {
                return Err(num(NumError::Infinite { op: "la.qr", index: Some(row) }));
            }
            tri[row * w_cols + col] = val;
        }
    }
    Ok(tri)
}

/// Reduces column-major `[col_0 | ... | col_{n-1} | r]` (`m x (n + 1)`, `1 <= n <= 6`) in place
/// to stack-allocated `(r_tri [n*n], rhs [n])`.
fn qr_reduce_cols_in_place(
    cols: &mut [f64],
    m: usize,
    n: usize,
    max_abs: f64,
    iteration: u64,
) -> Result<([f64; 36], [f64; 6]), BestfitError> {
    let num = |error| BestfitError::Numeric { iteration, error };
    if n == 0 || n > 6 {
        return Err(BestfitError::Internal("step shape"));
    }
    let w_cols = n + 1;
    if cols.len() != m * w_cols {
        return Err(BestfitError::Internal("step shape"));
    }
    if max_abs != 0.0 && max_abs < f64::MIN_POSITIVE {
        return Err(num(NumError::Domain { op: "la.qr", detail: LaError::Subnormal.detail() }));
    }
    let use_unscaled = (1e-100..=1e100).contains(&max_abs);

    let t = if m >= w_cols && m <= QR_CHUNK_ROWS {
        // Single-chunk zero-allocation in-place fast path!
        qr_reduce_block_in_place(cols, m, w_cols, n, use_unscaled, iteration)?
    } else {
        // Multi-chunk (`m > 4096`) or padded (`m < n + 1`) fallback.
        let total = if m < w_cols { w_cols } else { m };
        let mut tri: Option<[f64; 49]> = None;
        let mut work: Vec<f64> = Vec::new();
        let mut pos = 0usize;
        while pos < total {
            let (head, room) = match tri {
                Some(_) => (w_cols, QR_CHUNK_ROWS - w_cols),
                None => (0, QR_CHUNK_ROWS),
            };
            let remaining = total - pos;
            let take = if remaining < room { remaining } else { room };
            let rows = head + take;
            let need = rows.checked_mul(w_cols).ok_or(BestfitError::AllocationFailed)?;
            work.clear();
            if work.capacity() < need {
                work.try_reserve_exact(need - work.len()).map_err(|_| BestfitError::AllocationFailed)?;
            }
            work.resize(need, 0.0);
            if let Some(prev) = &tri {
                for col in 0..w_cols {
                    let base = col * rows;
                    for row in 0..head {
                        work[base + row] = prev[row * w_cols + col];
                    }
                }
            }
            let real_end = if pos + take < m { pos + take } else { m };
            let real_count = real_end.saturating_sub(pos);
            for col in 0..w_cols {
                let src = &cols[col * m + pos..col * m + pos + real_count];
                let dst = &mut work[col * rows + head..col * rows + head + real_count];
                dst.copy_from_slice(src);
            }
            let k_limit = if pos + take < total { w_cols } else { n };
            let next_tri = qr_reduce_block_in_place(&mut work, rows, w_cols, k_limit, use_unscaled, iteration)?;
            tri = Some(next_tri);
            pos += take;
        }
        tri.ok_or(BestfitError::Internal("step triangle"))?
    };

    let mut r_tri = [0.0_f64; 36];
    let mut rhs = [0.0_f64; 6];
    for row in 0..n {
        for col in row..n {
            r_tri[row * n + col] = t[row * w_cols + col];
        }
        rhs[row] = -t[row * w_cols + n];
    }
    Ok((r_tri, rhs))
}

/// `δ = argmin |J δ + r|` using stack upper-triangular back-substitution on cached `(R, rhs)`.
fn solve_step(st: &mut State, iteration: u64) -> Result<[f64; 6], BestfitError> {
    let num = |error| BestfitError::Numeric { iteration, error };
    let n = st.n_cols;
    let (r_tri, rhs) = st.ensure_qr(iteration, None)?;
    let mut x = [0.0_f64; 6];
    for i in (0..n).rev() {
        let diag = r_tri[i * n + i];
        if diag == 0.0 {
            return Err(BestfitError::SingularStep { iteration });
        }
        let mut acc = rhs[i];
        for j in (i + 1)..n {
            acc -= r_tri[i * n + j] * x[j];
        }
        let xi = acc / diag;
        if !xi.is_finite() {
            return Err(num(NumError::Infinite { op: "la.solve_upper", index: Some(i) }));
        }
        x[i] = xi;
    }
    Ok(x)
}

/// Refuses an unobservable step; returns the diagnostics' other warning (`ill_conditioned`).
fn check_observable(
    st: &mut State,
    ctx: &mut Ctx<'_, '_, '_, '_, '_>,
    cs: &ConstraintSet,
    threshold: Threshold,
    iteration: u64,
) -> Result<Option<CondWarning>, BestfitError> {
    let m = st.n_rows_usize;
    let n = st.n_cols;
    let _ = st.ensure_qr(iteration, Some(&mut ctx.scratch_cols))?;
    let r_tri = match &st.qr_cache {
        Some((r, _)) => &r[..n * n],
        None => return Err(BestfitError::Internal("qr cache")),
    };
    // When all in-scope points are used in the parent frame (`used_l.is_none()`), a rigid motion
    // preserves RMS length scale (`|R(x - c0)| = |x - c0|`) and maps centroid to `R c0 + t`.
    if st.used_l.is_none() {
        if let Some((c0, len0)) = ctx.base_scale {
            let r_mat = st.lin.pose().r();
            let t_vec = st.lin.pose().t();
            let ck = [
                ((r_mat[0][0] * c0[0] + r_mat[0][1] * c0[1]) + r_mat[0][2] * c0[2]) + t_vec[0],
                ((r_mat[1][0] * c0[0] + r_mat[1][1] * c0[1]) + r_mat[1][2] * c0[2]) + t_vec[1],
                ((r_mat[2][0] * c0[0] + r_mat[2][1] * c0[1]) + r_mat[2][2] * c0[2]) + t_vec[2],
            ];
            if ck[0].is_finite() && ck[1].is_finite() && ck[2].is_finite() {
                let res = check_observability_from_r(r_tri, m, cs.locks(), st.moved.len(), ck, len0, threshold)
                    .map_err(|error| BestfitError::Cond { iteration, error })?;
                return match res {
                    Ok(warn) => Ok(warn),
                    Err((count, weakest)) => Err(BestfitError::UnobservableStep { iteration, count, weakest }),
                };
            }
        }
    }
    let d = diagnose_from_r(r_tri, m, cs.locks(), st.used_points(), threshold)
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

/// `(dt, dr)` of the step from `a` to `b` (module docs).
fn increments(a: &Linearisation, b: &Linearisation, iteration: u64) -> Result<(f64, f64), BestfitError> {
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

fn build_report(ctx: &Ctx<'_, '_, '_, '_, '_>, st: &State) -> Result<ResidualReport, BestfitError> {
    let all = ctx.params.constraints.combined_weights();
    let weighted = all.iter().all(|w| *w > 0.0);
    let c = st.corr.correspondences();
    let mut b = ReportBuilder::with_capacity(all.len(), weighted).map_err(BestfitError::Report)?;
    // Fast path: global scope, all hits valid, no exclusions, and all weights positive.
    if ctx.scope.len() == all.len() && st.excluded.is_empty() && st.n_used as usize == all.len() && weighted {
        for (i, &wi) in all.iter().enumerate() {
            let y = st.moved[i];
            let q = c.foot[i];
            let nv = c.normal[i];
            let d = sub(&y, &q);
            let sd = dot3(&nv, &d);
            b.push_used_point(i as u64, sd, d, Some(wi)).map_err(BestfitError::Report)?;
        }
        return b.finish().map_err(BestfitError::Report);
    }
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
                    let sd = dot3(nv, &d);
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
    bestfit_with_prepared(measured, reference, None, params, cancel)
}

/// Same as [`bestfit`], reusing a pre-validated [`PreparedRef`] built for `params.frame` and
/// `params.scope.patches`. Bit-identical to [`bestfit`].
pub(crate) fn bestfit_with_prepared<'a, 'r, 's, 'b>(
    measured: &PointSet,
    reference: Reference<'r, 's, 'b>,
    external_prepared: Option<&PreparedRef<'r, 's, 'b, 'a>>,
    params: &'a BestfitParams<'a>,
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
    let mut all_unit_weights = true;
    for &i in &scope {
        xs.push(measured.point(i as u64).ok_or(BestfitError::Internal("measured index"))?);
        let wi = cs.combined_weights().get(i).copied().ok_or(BestfitError::Internal("weight index"))?;
        if wi != 1.0 {
            all_unit_weights = false;
        }
        weights.push(wi);
    }
    let lock_frame = cs.lock_frame();
    let lock_is_identity = lock_frame == Rigid::IDENTITY;
    let lock_inv = if lock_is_identity {
        Transform::Rigid(Rigid::IDENTITY)
    } else {
        Transform::Rigid(lock_frame)
            .inverse()
            .map_err(|_| BestfitError::NonFinite { iteration: 0, op: "lock_frame" })?
    };
    let base_scale = if lock_is_identity { centroid_and_length(&xs) } else { None };
    let mut free_cols = [0usize; 6];
    let mut n_free = 0usize;
    for d in cs.locks().free() {
        free_cols[n_free] = d.index();
        n_free += 1;
    }
    let mut ctx = Ctx {
        params,
        reference,
        external_prepared,
        prepared: None,
        n_measured,
        scope,
        xs,
        weights,
        all_unit_weights,
        lock_inv,
        lock_is_identity,
        base_scale,
        scratch_cols: None,
        free_cols,
        n_free,
        policy,
    };

    let constr = |iteration| move |error| BestfitError::Constraint { iteration, error };
    let mut free = [0.0_f64; 6];
    let lin0 = linearise(cs, &free[..n_free]).map_err(constr(0))?;
    let mut cur = evaluate(&mut ctx, lin0, 0, None, cancel)?;
    let mut statuses = reserve(1)?;
    statuses.push(cur.status(None, None, false, None));
    let mut monitor = StopMonitor::new(params.stop, cur.objective)
        .map_err(|error| BestfitError::Stop { iteration: Some(0), error })?;
    let mut recorder = HistoryRecorder::new();
    // The best state when it is not `cur`.
    let mut best: Option<State> = None;
    let mut verdict = Verdict::Continue;
    for k in 1..=params.stop.max_iterations {
        if cancel.load(Ordering::Acquire) {
            return Err(BestfitError::Cancelled { iteration: k });
        }
        let conditioning = check_observable(&mut cur, &mut ctx, cs, params.cond_threshold, k)?;
        let step = solve_step(&mut cur, k)?;
        let mut next = [0.0_f64; 6];
        for j in 0..n_free {
            next[j] = free[j] + step[j];
        }
        let lin = linearise(cs, &next[..n_free]).map_err(constr(k))?;
        let (dt, dr) = increments(&cur.lin, &lin, k)?;
        let prev_c = cur.corr.correspondences();
        let hints = Some((prev_c.entity.as_slice(), prev_c.valid.as_slice()));
        let st = evaluate(&mut ctx, lin, k, hints, cancel)?;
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
        verdict = monitor
            .update(k, dt, dr, st.objective)
            .map_err(|error| BestfitError::Stop { iteration: Some(k), error })?;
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
    let mut fin = if pose_iteration == cur.iteration {
        cur
    } else {
        best.filter(|b| b.iteration == pose_iteration).ok_or(BestfitError::Internal("best state"))?
    };
    let stopped_by = outcome.stopped_by().map_err(BestfitError::History)?;
    let history = recorder.finish(stopped_by, cs, fin.lin.certified()).map_err(BestfitError::History)?;
    let fin_rows = fin.n_rows_usize;
    let fin_cols = fin.n_cols;
    let _ = fin.ensure_qr(pose_iteration, None)?;
    let fin_r = match &fin.qr_cache {
        Some((r, _)) => &r[..fin_cols * fin_cols],
        None => return Err(BestfitError::Internal("qr cache")),
    };
    let raw_diag = if fin.used_l.is_none() {
        if let Some((c0, len0)) = ctx.base_scale {
            let r_mat = fin.lin.pose().r();
            let t_vec = fin.lin.pose().t();
            let ck = [
                ((r_mat[0][0] * c0[0] + r_mat[0][1] * c0[1]) + r_mat[0][2] * c0[2]) + t_vec[0],
                ((r_mat[1][0] * c0[0] + r_mat[1][1] * c0[1]) + r_mat[1][2] * c0[2]) + t_vec[1],
                ((r_mat[2][0] * c0[0] + r_mat[2][1] * c0[1]) + r_mat[2][2] * c0[2]) + t_vec[2],
            ];
            if ck[0].is_finite() && ck[1].is_finite() && ck[2].is_finite() {
                Some(
                    diagnose_from_r_with_scale(
                        fin_r,
                        fin_rows,
                        cs.locks(),
                        fin.moved.len(),
                        ck,
                        len0,
                        params.cond_threshold,
                    )
                    .map_err(|error| BestfitError::Cond { iteration: pose_iteration, error })?,
                )
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let diagnostics = match raw_diag {
        Some(d) => d,
        None => diagnose_from_r(fin_r, fin_rows, cs.locks(), fin.used_points(), params.cond_threshold)
            .map_err(|error| BestfitError::Cond { iteration: pose_iteration, error })?,
    }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod qr_mixed_scale_tests {
    use super::*;
    use fid_num::la::{qr as ref_qr, Mat};

    #[test]
    fn norm2_fast_64_handles_subnormal_underflow_overflow_and_nan() {
        let tiny = [1e-165_f64, 2e-165, 2e-165];
        let n_tiny = norm2_fast_64(&tiny).expect("tiny norm2 must succeed");
        assert!((n_tiny - 3e-165).abs() <= 1e-179, "tiny norm2={n_tiny:e}");

        let sub = [3e-158_f64, 4e-158, 0.0, 0.0, 0.0];
        let n_sub = norm2_fast_64(&sub).expect("subnormal-sq norm2 must succeed");
        assert!((n_sub - 5e-158).abs() <= 1e-172, "sub norm2={n_sub:e}");

        let zeros = [0.0_f64; 17];
        assert_eq!(norm2_fast_64(&zeros).expect("zero norm2"), 0.0);

        let huge = [3e200_f64, 4e200];
        let n_huge = norm2_fast_64(&huge).expect("overflow-sq norm2 must succeed via scaled fallback");
        assert!((n_huge - 5e200).abs() <= 1e186, "huge norm2={n_huge:e}");

        assert!(matches!(norm2_fast_64(&[1.0, f64::NAN]), Err(NumError::NotANumber { .. })));
        assert!(matches!(norm2_fast_64(&[1.0, f64::INFINITY]), Err(NumError::Infinite { .. })));
    }

    #[test]
    fn qr_reduce_cols_in_place_mixed_scale_matches_fid_num_qr() {
        // Test BOTH single-chunk (m = 48 <= 4096) and multi-chunk (m = 4200 > 4096) with
        // O(1) translation columns alongside O(1e-165) (square underflows to 0) and O(1e-158)
        // (square is subnormal) rotation/residual columns!
        for &m in &[48usize, 4200usize] {
            let n = 6usize;
            let w_cols = n + 1;
            let mut cols = vec![0.0_f64; m * w_cols];
            let mut max_abs = 0.0_f64;
            for row in 0..m {
                let t = (row as f64 + 1.0) / (m as f64 + 1.0);
                let t2 = t * t;
                let t3 = t2 * t;
                let t4 = t2 * t2;
                let t5 = t4 * t;
                let t6 = t3 * t3;
                let vals = [
                    1.0 + 0.3 * t,
                    -0.7 + 1.1 * t2,
                    0.5 - 0.9 * t + 0.4 * t3,
                    // Rotation columns at 1e-165 (squares underflow to 0.0) and 1e-158 (subnormal sq),
                    // linearly independent from cols 0..3 via t^4, t^5, t^6 and sign-alternating parity.
                    1e-165 * (0.8 * t4 - 0.3 * t + if row % 2 == 0 { 0.4 } else { -0.4 }),
                    1e-158 * (1.2 * t5 - 0.5 * t2 + if row % 3 == 0 { 0.3 } else { -0.2 }),
                    1e-165 * (0.6 * t6 - 1.4 * t + if row % 5 == 0 { 0.5 } else { -0.3 }),
                    // Residual column at 1e-165
                    1e-165 * (0.25 + 0.5 * t3 - 0.15 * t5 + if row % 7 == 0 { 0.2 } else { -0.1 }),
                ];
                for c in 0..w_cols {
                    cols[c * m + row] = vals[c];
                    let a = vals[c].abs();
                    if a > max_abs {
                        max_abs = a;
                    }
                }
            }
            assert!(max_abs >= 1.0, "must exercise use_unscaled=true branch");

            // Reference: chunked fid_num::la::qr matching original ALN.BFIT.ICP.LOOP contract.
            let mut ref_tri: Option<Vec<f64>> = None;
            let mut pos = 0usize;
            while pos < m {
                let (head, room) = match ref_tri {
                    Some(_) => (w_cols, QR_CHUNK_ROWS - w_cols),
                    None => (0, QR_CHUNK_ROWS),
                };
                let take = if m - pos < room { m - pos } else { room };
                let rows = head + take;
                let mut data = vec![0.0_f64; rows * w_cols];
                if let Some(prev) = &ref_tri {
                    for r in 0..head {
                        for c in 0..w_cols {
                            data[r * w_cols + c] = prev[r * w_cols + c];
                        }
                    }
                }
                for r in 0..take {
                    for c in 0..w_cols {
                        data[(head + r) * w_cols + c] = cols[c * m + (pos + r)];
                    }
                }
                let mat = Mat::new(rows, w_cols, data).expect("ref mat");
                let fqr = ref_qr(&mat, 0.0).expect("ref qr");
                let r_m = fqr.r().expect("r mat");
                let mut next = vec![0.0_f64; w_cols * w_cols];
                for r in 0..w_cols {
                    for c in r..w_cols {
                        next[r * w_cols + c] = r_m.get(r, c).expect("r entry");
                    }
                }
                ref_tri = Some(next);
                pos += take;
            }
            let r_ref = ref_tri.expect("ref tri");
            let mut r_mat = [0.0_f64; 36];
            let mut rhs_ref = [0.0_f64; 6];
            for r in 0..n {
                for c in r..n {
                    r_mat[r * n + c] = r_ref[r * w_cols + c];
                }
                rhs_ref[r] = -r_ref[r * w_cols + n];
            }

            let (r_got, rhs_got) = qr_reduce_cols_in_place(&mut cols, m, n, max_abs, 0).expect("fast qr");

            // Check every diagonal |R[k,k]| is nonzero and matches reference to <= 1e-13 relative!
            for k in 0..n {
                let d_ref = r_mat[k * n + k].abs();
                let d_got = r_got[k * n + k].abs();
                assert!(d_ref > 0.0 && d_got > 0.0, "m={m} col {k} collapsed: got={d_got:e} ref={d_ref:e}");
                let rel = (d_got - d_ref).abs() / d_ref;
                assert!(rel <= 1e-13, "m={m} col {k} diag rel err {rel:e} (got={d_got:e} ref={d_ref:e})");
            }
            // Check sign-aligned upper triangular rows [R | rhs] match reference closely!
            for r in 0..n {
                let sign = if (r_got[r * n + r] >= 0.0) == (r_mat[r * n + r] >= 0.0) { 1.0 } else { -1.0 };
                let row_scale = r_mat[r * n + r].abs();
                for c in r..n {
                    let g = sign * r_got[r * n + c];
                    let e = r_mat[r * n + c];
                    let denom = if e.abs() > row_scale { e.abs() } else { row_scale };
                    assert!((g - e).abs() <= 1e-12 * denom, "m={m} R[{r},{c}] mismatch: got={g:e} ref={e:e}");
                }
                let g_rhs = sign * rhs_got[r];
                let e_rhs = rhs_ref[r];
                let denom = if e_rhs.abs() > 1e-180 { e_rhs.abs() } else { 1e-180 };
                assert!((g_rhs - e_rhs).abs() <= 1e-11 * denom, "m={m} rhs[{r}] mismatch: got={g_rhs:e} ref={e_rhs:e}");
            }
        }
    }
}
