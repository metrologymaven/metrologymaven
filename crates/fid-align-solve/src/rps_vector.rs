//! Vector-point iterative locked-direction solve (spec node `ALN.RPS.VECTOR.LOOP`,
//! REQ-ALN.RPS.VECTOR.LOOP-001 to -008).
//!
//! [`solve_vector_points`] is the pure R1 entry the sheet-metal vector-point alignment and the
//! iterative 3-2-1 share. Every [`VectorPoint`] has a nominal position `n_i`, a nominal unit
//! vector `d_i` and a lock flag. A [`DeviationProvider`] says where each point's measured
//! counterpart `q_i` lies (data coordinates) under the current pose, or why it has none;
//! [`HitProvider`] is the discrete-hit implementation (the counterpart is the hit itself). The
//! pose `T` maps data coordinates to the nominal (parent) frame.
//!
//! # Iteration (REQ-001, -002, -005)
//!
//! A *state* `k` is everything computed at the pose `T_k` (`T_0` the start pose): for every
//! point, in index order, the provider's counterpart `q_i` (or its exclusion), the moved point
//! `y_i = T_k(q_i)` (`fid-geo-frame`'s pinned `apply_point`) and the signed deviation
//! `e_i = (y_i - n_i) · d_i` with `dot3(a, b) = (a0 b0 + a1 b1) + a2 b2`. The *effective
//! locks* are the locked points with a counterpart. The run: state 0 at the start pose; then,
//! for `k = 1, 2, ..`, the pose `T_k` is the minimiser of `sum e_i(T)^2` over the effective
//! locks of state `k - 1` with their counterparts held fixed, `e_i(T) = (T(q_i) - n_i) · d_i`,
//! found by the kernel Gauss-Newton driver `fid_solv::nlls::solve` (column-pivoted Householder
//! QR steps, never normal equations; [`INNER_NLLS`]) starting from `T_{k-1}`; then state `k` is
//! evaluated at `T_k`.
//!
//! The pose is parameterised by `ALN.BFIT.CONSTR` with no locks, the parent frame as the lock
//! frame and the caller's start pose: `T(p) = D(p) ∘ start`, `D(p)(x) = Rz(c) Ry(b) Rx(a) x + t`,
//! `p = (tx, ty, tz, a, b, c)`; [`linearise`] gives the pose and its derivative
//! (`jacobian_rows`), so `de_i/dp = d_iᵀ (dT(q_i)/dp)` in the order of `dot3`. A `b` beyond
//! `B_MAX` (80 degrees from the start pose) is refused with `lock_parameterisation_singular`.
//!
//! The *largest change* of state `k` is the total-order maximum of `|e_i^(k) - e_i^(k-1)|`
//! over the locked points with a counterpart in both states (`None` when there is none). The
//! run stops with [`VectorStatus::Converged`] at the first `k` whose largest change is below
//! the threshold (strictly), whose set of excluded locked points equals that of state
//! `k - 1` (a changed exclusion set is never read as settled: [`VectorIteration::exclusions_changed`])
//! **and** where no more than the threshold is left ([`VectorOutput::rest`], D-091): with six
//! effective locks the largest locked deviation itself, with more the estimate of
//! `ALN.BFIT.STOP` from the changes, or twice the change that the next solve would make, if that is larger;
//! otherwise with [`VectorStatus::NotConverged`] after `max_iterations` solves. The history
//! (`ALN.QA.HIST`) has one row per solve: the objective `sum e_i^2` of state `k` over its
//! effective locks (`red::sum_sq`), the translation increment `red::norm2(t_k - t_{k-1})` of
//! the pose translations (how far the image of the data origin moved), the rotation increment
//! `atan2(|ΔR - ΔRᵀ|_vee / 2, (tr ΔR - 1) / 2)` of `ΔR = R_k R_{k-1}ᵀ` and the effective lock
//! count; it is closed with `converged(deviation_change)` or `limit(max_iterations)`.
//!
//! # Degrees of freedom (REQ-003, -004)
//!
//! Every state checks the rank of its locked-direction Jacobian, after exclusions, before any
//! solve starts from it (and the final state too, so a returned pose always rests on six
//! independent locks). Its rows are the twist derivatives of the effective locks' deviations
//! with the rotation pivot at their centroid `c` (`red::mean` per coordinate) and the rotation
//! columns divided by the length scale `L = red::norm2(y - c) / sqrt(m)` (the RMS distance from
//! `c`; `L = 0` leaves them undivided): `[d_i | ((y_i - c) × d_i) / L]`, so the singular values
//! are dimensionless and do not depend on where the part sits in the frame. The rank is the
//! number of singular values (`fid_num::la::svd`) not below [`RPS_RANK_REL`] times the largest
//! (`0` when the largest is `0` or there is no effective lock). Rank below 6 is
//! `rps_dof_mismatch` with the declared lock count, the effective count, the rank and the
//! excluded points. With rank 6 there are at least six effective locks: exactly six is mode
//! [`VectorMode::Exact`], more is [`VectorMode::LeastSquares`] (recorded per state).
//!
//! The inner solve's rotations pivot at the parent-frame origin (the parameterisation above),
//! while the rank check pivots at the centroid. A part very far from the frame origin compared
//! with its extent can therefore pass the rank check and still be refused by the inner solver,
//! never worked around. In the tests, a panel of about 2 mm converges at `1e5` m (100 km;
//! column-scaled condition about `1.4e9`), ends as `solver_iteration_limit` at `3e7` m
//! (30,000 km), as `solver_ill_conditioned` at `1e8` m (100,000 km) and as
//! `solver_rank_deficient` at `1e9` m; distances in between are not tested. Because the rank
//! check is scaled, such a case is reported under the solver's code, not as
//! `rps_dof_mismatch`, which the unscaled rule of REQ-003 would give.
//!
//! # Threshold resolution
//!
//! A change below the rounding of the deviations cannot be told from that rounding. The floor
//! of state `k` is `total_max(THRESHOLD_FLOOR_M, THRESHOLD_REL * m_k)`, `m_k` the largest
//! coordinate magnitude of the nominal positions and the moved counterparts (an underflowing
//! product leaves the absolute floor); a threshold below it is `threshold_below_resolution`,
//! checked at every state. A threshold is refused, never clamped. [`THRESHOLD_REL`] (`2^-44`,
//! 512 units of roundoff) is `[unverified]`: not calibrated.
//!
//! # Result (REQ-007)
//!
//! The returned pose is that of the last state, as a [`CertifiedPose`] of the run's constraint
//! set. [`VectorOutput::final_pose`] is `Some` only for a converged run; a run stopped by the
//! iteration limit gives its last pose through [`VectorOutput::not_converged_pose`] only, so a
//! non-converged pose is never presented as final. [`VectorOutput::points`] lists every point
//! at the returned pose: its deviation along its nominal vector and the offset `y_i - n_i`, with
//! status locked, `not_locked` (reported, not fitted) or excluded with the provider's reason (no
//! deviation). The residual report (`ALN.QA.REPORT`) has one entry per point in index order
//! (input 0, item = the point index): kind `locked_direction` for locked points, `point` for
//! unlocked ones, residual the deviation and vector the offset; unlocked points are rejected
//! `not_locked`, excluded points rejected with their reason, residual the placeholder `0` and
//! no vector. The diagnostics (`ALN.QA.COND`) are [`crate::diagnose`] of the final state's
//! twist rows `[d_i | y_i × d_i]` over all six parameters, with the effective locks' moved
//! points for the length scale, at the default threshold, with the history attached.
//!
//! [`VectorOutput::provisional`] names the `[unverified]` rules a result rests on (D-045): the
//! rank threshold, the inner stopping rule, the resolution floor, the default ill-conditioning
//! threshold of the diagnostics and, when the caller did not set one, the default change
//! threshold.
//!
//! # Refusals before the run (in this order)
//!
//! 1. no points is `no_points`; more than [`MAX_VECTOR_POINTS`] is `input_limit`;
//! 2. per point, in index order: the name (empty, longer than [`MAX_POINT_NAME_BYTES`], a
//!    control character or U+FEFF is `invalid_name`), a NaN or infinite nominal or vector
//!    component (`nan_input`), a vector whose norm differs from 1 by more than
//!    [`UNIT_VECTOR_TOL`] (`non_unit_vector`);
//! 3. two points with the same name (`duplicate_name`, after sorting the names).
//!
//! The parameters are checked when [`VectorParams`] is made. During the run: provider errors
//! (`provider_error`, with the point and iteration), an exclusion reason `not_locked`
//! (`bad_exclusion_reason`: it would read as an unlocked point), a NaN or infinity in a
//! counterpart, moved point, deviation or objective (`nan_in_iteration`), the inner solver's
//! refusals (`solver_iteration_limit`, `solver_rank_deficient`, `solver_ill_conditioned`; a
//! non-finite value inside it, including an overflowing moved point in its residuals, is
//! `nan_in_iteration`; any other `fid-num` refusal inside it is `numeric`), and every upstream
//! refusal under its own code.
//!
//! # Determinism (REQ-008)
//!
//! D0 ([`VECTOR_DETERMINISM`]): single-threaded, fixed schedule, index order, fixed-order
//! reductions, one IEEE operation at a time (no FMA, no `f64::min`/`max`, no hash
//! containers). Work is bounded: at most [`MAX_VECTOR_ITERATIONS`] solves of at most
//! [`INNER_NLLS`]`.max_iter` steps over at most [`MAX_VECTOR_POINTS`] points. Nothing panics.
//! The per-point and per-iteration buffers are reserved fallibly (`try_reserve_exact`), and the
//! inner driver reserves its own the same way; the remaining allocations are small and not
//! fallible: the exclusion reasons copied into the result, the copy of the history attached to
//! the diagnostics, the boxed solver error and the error and display strings.
//!
//! # Performance
//!
//! The budget (200 points, 50 iterations in under 10 ms with the hit provider) is
//! `[unverified]`: not measured.

use core::cell::Cell;
use core::fmt;

use fid_geo_frame::xform::{mat_mul, transpose};
use fid_geo_frame::{FrameId, FrameTree, Rigid, Transform};
use fid_num::la::{svd, Mat, MAX_DIM};
use fid_num::{f, red, NumError};
use fid_solv::nlls::{self, Method, NllsConfig, NllsProblem, SolverError, StopReason};
use fid_types::{Determinism, SideEffect};

use crate::cond::{diagnose, AlignmentDiagnostics, CondError, Threshold, ThresholdBasis};
use crate::constr::{
    linearise, validate, CertifiedPose, ConstrError, ConstraintSet, Dof, DofLocks, FrameContext, Linearisation,
    LockFrameRef, WeightSpec,
};
use crate::hist::{ConvergenceHistory, HistError, HistoryRecorder, IterationRow, Outcome, StoppedBy};
use crate::report::{
    Disposition, Entry, EntryKind, EntryRef, RejectReason, ReportBuilder, ReportError, ResidualReport,
};
use crate::stop::{Track, REST_SAFETY, STEP_ROUNDING};

type V3 = [f64; 3];

/// Algorithm ID of [`solve_vector_points`].
pub const VECTOR_ALGORITHM_ID: &str = "align.rps.vector_points@1.1.0";
/// The algorithm ID of a run with [`VectorParams::of_version_1_0`].
pub const VECTOR_ALGORITHM_1_0: &str = "align.rps.vector_points@1.0.0";
/// The determinism class of [`solve_vector_points`] (REQ-ALN.RPS.VECTOR.LOOP-008).
pub const VECTOR_DETERMINISM: Determinism = Determinism::D0;
/// The side-effect class of [`solve_vector_points`]: a pure read (R1).
pub const VECTOR_SIDE_EFFECT: SideEffect = SideEffect::R1;
/// The default change threshold, metres (REQ-005), `[unverified]`.
pub const DEFAULT_VECTOR_THRESHOLD_M: f64 = 1e-6;
/// The default threshold where a point lies on a surface, metres (D-091).
pub const SURFACE_THRESHOLD_M: f64 = 1e-9;
/// The default iteration limit (REQ-005).
pub const DEFAULT_VECTOR_MAX_ITERATIONS: u32 = 50;
/// The largest accepted iteration limit, so a run is bounded.
pub const MAX_VECTOR_ITERATIONS: u32 = 10_000;
/// The most vector points one run takes (the row limit of a `fid_num::la` matrix).
pub const MAX_VECTOR_POINTS: usize = MAX_DIM;
/// The longest point name, in bytes.
pub const MAX_POINT_NAME_BYTES: usize = 128;
/// A singular value below this times the largest does not count towards the rank (REQ-003),
/// `[unverified]`.
pub const RPS_RANK_REL: f64 = 1e-9;
/// The largest accepted `| |d| - 1 |` of a nominal vector, `[unverified]`: not calibrated
/// against real vector-point data (a vector is used as given, not renormalised, so a deviation
/// is off by at most this relative amount).
pub const UNIT_VECTOR_TOL: f64 = 1e-12;
/// The absolute part of the threshold resolution floor, metres.
pub const THRESHOLD_FLOOR_M: f64 = 1e-15;
/// The relative part of the threshold resolution floor, `2^-44` `[unverified]`: times the
/// largest coordinate magnitude of the nominal positions and moved counterparts.
pub const THRESHOLD_REL: f64 = 1.0 / 17_592_186_044_416.0;
/// The inner solve's configuration, pinned: undamped Gauss-Newton (REQ-002), at most 100 steps,
/// stopping on a zero residual, a gradient below `1e-10 |r|` (a least-squares optimum), a
/// scaled step below `1e-6 (|d p| + 1e-6)` (an exactly determined system at its rounding
/// floor), or a predicted and an actual cost reduction both at most `1e-14` times the cost
/// (`tol_cost`, the driver's cost test); rank and condition limits as the driver's defaults. The step tolerance is
/// `[unverified]`: its absolute part (`1e-12`, in the units of the column-scaled step) is above
/// the roughly `2^-53`-relative rounding of the residuals for coordinates up to a few hundred
/// metres; a system whose conditioning amplifies that rounding past it ends as
/// `solver_iteration_limit`, never as a result.
pub const INNER_NLLS: NllsConfig = NllsConfig {
    method: Method::GaussNewton,
    max_iter: 100,
    tol_grad: 1e-10,
    tol_step: 1e-6,
    tol_cost: 1e-14,
    cond_limit: 1e12,
    rank_tol: 1e-12,
    lm_tau: 1e-3,
};

const NOT_LOCKED: &str = "not_locked";
const OP: &str = "align.rps.vector";

// ------------------------------------------------------------------ inputs

/// Where a vector point's measured counterpart comes from. The loop only carries it; a
/// provider resolves it ([`HitProvider`] takes hits only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceRef {
    /// A discrete hit: the index into the hit list.
    Hit(u64),
    /// A measured surface (`ALN.RPS.VECTOR.SURF`): an opaque surface ID.
    Surface(u64),
}

/// One vector point (REQ-ALN.RPS.VECTOR-001).
#[derive(Debug, Clone, PartialEq)]
pub struct VectorPoint {
    /// A unique name.
    pub name: String,
    /// The nominal position, parent frame, metres.
    pub nominal: V3,
    /// The nominal unit vector, parent frame.
    pub vector: V3,
    /// Whether the point locks its direction (is fitted).
    pub locked: bool,
    /// The measured source.
    pub source: SourceRef,
}

/// A point's measured counterpart under a pose, or why it has none.
#[derive(Debug, Clone, PartialEq)]
pub enum Counterpart {
    /// The counterpart, data coordinates.
    At(V3),
    /// No counterpart; the reason is reported (it may not be `not_locked`).
    Excluded(RejectReason),
}

/// A provider's refusal, passed through as `provider_error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderError {
    code: &'static str,
}

impl ProviderError {
    /// A refusal with its stable code.
    pub const fn new(code: &'static str) -> ProviderError {
        ProviderError { code }
    }

    /// The provider's code.
    pub const fn code(&self) -> &'static str {
        self.code
    }
}

/// Re-evaluates where point `i`'s measured counterpart lies under `pose` (REQ-001).
pub trait DeviationProvider {
    /// The counterpart of point `i` (the index into the points of the run) under `pose`.
    fn counterpart(&self, i: usize, pose: &Rigid) -> Result<Counterpart, ProviderError>;
}

/// The discrete-hit provider: the counterpart of a point is its hit, whatever the pose.
#[derive(Debug, Clone, PartialEq)]
pub struct HitProvider<'a> {
    hits: &'a [V3],
    map: Vec<usize>,
}

impl<'a> HitProvider<'a> {
    /// Maps each point's [`SourceRef::Hit`] onto `hits`. Refuses (`invalid_hit_source`) a
    /// point whose source is not a hit, a hit index out of range and two points sharing one
    /// hit; a NaN or infinite hit used by a point is `nan_input`. Points are not otherwise
    /// checked here ([`solve_vector_points`] does).
    pub fn new(points: &[VectorPoint], hits: &'a [V3]) -> Result<HitProvider<'a>, VectorError> {
        if points.len() > MAX_VECTOR_POINTS {
            return Err(VectorError::InputLimit { what: "points", count: points.len(), max: MAX_VECTOR_POINTS });
        }
        let mut map = reserve(points.len())?;
        for (index, p) in points.iter().enumerate() {
            let SourceRef::Hit(h) = p.source else {
                return Err(VectorError::InvalidHitSource { index, reason: "not_a_hit" });
            };
            let out_of_range = VectorError::InvalidHitSource { index, reason: "hit_out_of_range" };
            let j = usize::try_from(h).map_err(|_| out_of_range.clone())?;
            let hit = hits.get(j).ok_or(out_of_range)?;
            if !finite3(hit) {
                return Err(VectorError::NanInput { index, field: "hit" });
            }
            map.push(j);
        }
        let mut order = reserve(map.len())?;
        order.extend(0..map.len());
        order.sort_unstable_by_key(|&i| (map.get(i).copied(), i));
        for w in order.windows(2) {
            if let [a, b] = *w {
                if map.get(a) == map.get(b) {
                    return Err(VectorError::InvalidHitSource { index: b, reason: "shared_hit" });
                }
            }
        }
        Ok(HitProvider { hits, map })
    }
}

impl DeviationProvider for HitProvider<'_> {
    fn counterpart(&self, i: usize, _pose: &Rigid) -> Result<Counterpart, ProviderError> {
        let hit = self.map.get(i).and_then(|&j| self.hits.get(j)).ok_or(ProviderError::new("point_out_of_range"))?;
        Ok(Counterpart::At(*hit))
    }
}

/// The threshold and iteration limit (REQ-005). Nothing has a hidden default: the defaults
/// are named and recorded as such.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VectorParams {
    threshold_m: f64,
    max_iterations: u32,
    basis: ThresholdBasis,
    /// The rule of version 1.0.0, which looks at the last change alone.
    earlier: bool,
}

impl VectorParams {
    /// `1e-6 m` (`[unverified]`, recorded as `default_unverified`) and 50 iterations.
    pub const DEFAULT: VectorParams = VectorParams {
        threshold_m: DEFAULT_VECTOR_THRESHOLD_M,
        max_iterations: DEFAULT_VECTOR_MAX_ITERATIONS,
        basis: ThresholdBasis::DefaultUnverified,
        earlier: false,
    };
    /// The same for points on a surface, `1e-9 m`: there the counterparts slide, and a small change says less (D-091).
    pub const SURFACE_DEFAULT: VectorParams =
        VectorParams { threshold_m: SURFACE_THRESHOLD_M, ..VectorParams::DEFAULT };

    /// Caller-set values: a finite threshold above zero (`invalid_threshold`; it is checked
    /// against the resolution floor during the run) and `1..=MAX_VECTOR_ITERATIONS` iterations
    /// (`invalid_max_iterations`).
    pub fn new(threshold_m: f64, max_iterations: u32) -> Result<VectorParams, VectorError> {
        if !(threshold_m.is_finite() && threshold_m > 0.0) {
            return Err(VectorError::InvalidThreshold { value: threshold_m });
        }
        if !(1..=MAX_VECTOR_ITERATIONS).contains(&max_iterations) {
            return Err(VectorError::InvalidMaxIterations { value: max_iterations });
        }
        Ok(VectorParams { threshold_m, max_iterations, basis: ThresholdBasis::Caller, earlier: false })
    }

    /// These parameters with the rule of version 1.0.0, for the runs that are recorded with it: `converged` as soon
    /// as the last change is below the threshold.
    pub fn of_version_1_0(self) -> VectorParams {
        VectorParams { earlier: true, ..self }
    }

    /// The change threshold, metres.
    pub fn threshold_m(&self) -> f64 {
        self.threshold_m
    }

    /// The iteration limit.
    pub fn max_iterations(&self) -> u32 {
        self.max_iterations
    }

    /// Whether the threshold is the default or the caller's.
    pub fn basis(&self) -> ThresholdBasis {
        self.basis
    }
}

impl Default for VectorParams {
    fn default() -> Self {
        VectorParams::DEFAULT
    }
}

// ------------------------------------------------------------------ errors

/// Every way [`solve_vector_points`] and [`HitProvider::new`] refuse. Codes are stable;
/// upstream refusals keep their own code.
#[derive(Debug, Clone, PartialEq)]
pub enum VectorError {
    /// No vector points.
    NoPoints,
    /// A size budget was exceeded.
    InputLimit { what: &'static str, count: usize, max: usize },
    /// A point name is empty, too long, or holds a control character or U+FEFF.
    InvalidName { index: usize, reason: &'static str },
    /// Two points share a name.
    DuplicateName { first: usize, second: usize },
    /// A NaN or infinite input component; `field` is `nominal`, `vector` or `hit`.
    NanInput { index: usize, field: &'static str },
    /// A nominal vector whose norm is not within [`UNIT_VECTOR_TOL`] of 1.
    NonUnitVector { index: usize, norm: f64 },
    /// A threshold that is not finite and above zero.
    InvalidThreshold { value: f64 },
    /// An iteration limit outside `1..=MAX_VECTOR_ITERATIONS`.
    InvalidMaxIterations { value: u32 },
    /// The threshold is below the resolution floor of a state.
    ThresholdBelowResolution { threshold: f64, floor: f64, iteration: u64 },
    /// A point's source cannot be resolved by [`HitProvider`].
    InvalidHitSource { index: usize, reason: &'static str },
    /// The effective locks of a state do not fix six independent DoF (REQ-003).
    RpsDofMismatch { iteration: u64, locks: usize, effective: usize, rank: usize, excluded: Vec<u64> },
    /// A NaN or infinity during the run; `op` names the step, `point` the point when one.
    NanInIteration { iteration: u64, point: Option<usize>, op: &'static str },
    /// The provider refused.
    Provider { iteration: u64, point: usize, error: ProviderError },
    /// The provider excluded a point with the reason `not_locked`.
    BadExclusionReason { iteration: u64, point: usize },
    /// The inner Gauss-Newton solve refused (the solve into `iteration`).
    Solver { iteration: u64, error: Box<SolverError> },
    /// The pose parameterisation refused (`lock_parameterisation_singular`, ...).
    Constraint { iteration: u64, error: ConstrError },
    /// The convergence history refused.
    History(HistError),
    /// The diagnostics refused.
    Cond(CondError),
    /// The residual report refused.
    Report(ReportError),
    /// A `fid-num` operation refused.
    Numeric { iteration: u64, error: NumError },
    /// A buffer could not be reserved.
    AllocationFailed,
    /// A fault that cannot be the caller's mistake.
    Internal(&'static str),
}

impl VectorError {
    /// Stable code; upstream errors give their own code.
    pub fn code(&self) -> &'static str {
        match self {
            VectorError::NoPoints => "no_points",
            VectorError::InputLimit { .. } => "input_limit",
            VectorError::InvalidName { .. } => "invalid_name",
            VectorError::DuplicateName { .. } => "duplicate_name",
            VectorError::NanInput { .. } => "nan_input",
            VectorError::NonUnitVector { .. } => "non_unit_vector",
            VectorError::InvalidThreshold { .. } => "invalid_threshold",
            VectorError::InvalidMaxIterations { .. } => "invalid_max_iterations",
            VectorError::ThresholdBelowResolution { .. } => "threshold_below_resolution",
            VectorError::InvalidHitSource { .. } => "invalid_hit_source",
            VectorError::RpsDofMismatch { .. } => "rps_dof_mismatch",
            VectorError::NanInIteration { .. } => "nan_in_iteration",
            VectorError::Provider { .. } => "provider_error",
            VectorError::BadExclusionReason { .. } => "bad_exclusion_reason",
            VectorError::Solver { error, .. } => match **error {
                SolverError::IterationLimit { .. } => "solver_iteration_limit",
                SolverError::RankDeficient { .. } => "solver_rank_deficient",
                SolverError::IllConditioned { .. } => "solver_ill_conditioned",
                SolverError::NonFinite { .. } => "nan_in_iteration",
                SolverError::InvalidConfig { .. } => "solver_invalid_config",
                SolverError::Numeric { .. } => "numeric",
            },
            VectorError::Constraint { error, .. } => error.code(),
            VectorError::History(e) => e.code(),
            VectorError::Cond(e) => e.code(),
            VectorError::Report(e) => e.code(),
            VectorError::Numeric { .. } => "numeric",
            VectorError::AllocationFailed => "allocation_failed",
            VectorError::Internal(_) => "internal",
        }
    }

    /// The iteration (state) the error happened in, when it happened during the run.
    pub fn iteration(&self) -> Option<u64> {
        match self {
            VectorError::ThresholdBelowResolution { iteration, .. }
            | VectorError::RpsDofMismatch { iteration, .. }
            | VectorError::NanInIteration { iteration, .. }
            | VectorError::Provider { iteration, .. }
            | VectorError::BadExclusionReason { iteration, .. }
            | VectorError::Solver { iteration, .. }
            | VectorError::Constraint { iteration, .. }
            | VectorError::Numeric { iteration, .. } => Some(*iteration),
            _ => None,
        }
    }
}

impl fmt::Display for VectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            VectorError::NoPoints | VectorError::AllocationFailed => Ok(()),
            VectorError::InputLimit { what, count, max } => write!(f, " ({count} {what}, at most {max})"),
            VectorError::InvalidName { index, reason } => write!(f, " (point {index}: {reason})"),
            VectorError::DuplicateName { first, second } => write!(f, " (points {first} and {second})"),
            VectorError::NanInput { index, field } => write!(f, " (point {index}: {field})"),
            VectorError::NonUnitVector { index, norm } => write!(f, " (point {index}: norm {norm:e})"),
            VectorError::InvalidThreshold { value } => write!(f, " ({value:e} m)"),
            VectorError::InvalidMaxIterations { value } => write!(f, " ({value} not in 1..={MAX_VECTOR_ITERATIONS})"),
            VectorError::ThresholdBelowResolution { threshold, floor, iteration } => {
                write!(f, " ({threshold:e} m below the floor {floor:e} m at iteration {iteration})")
            }
            VectorError::InvalidHitSource { index, reason } => write!(f, " (point {index}: {reason})"),
            VectorError::RpsDofMismatch { iteration, locks, effective, rank, excluded } => write!(
                f,
                " (iteration {iteration}: {locks} locks, {effective} effective, rank {rank}, excluded {excluded:?})"
            ),
            VectorError::NanInIteration { iteration, point, op } => match point {
                Some(p) => write!(f, " ({op} of point {p} at iteration {iteration})"),
                None => write!(f, " ({op} at iteration {iteration})"),
            },
            VectorError::Provider { iteration, point, error } => {
                write!(f, " ({} for point {point} at iteration {iteration})", error.code())
            }
            VectorError::BadExclusionReason { iteration, point } => {
                write!(f, " (point {point} at iteration {iteration})")
            }
            VectorError::Solver { iteration, error } => write!(f, " (solve into iteration {iteration}: {error})"),
            VectorError::Constraint { iteration, error } => write!(f, " (iteration {iteration}: {error})"),
            VectorError::History(e) => write!(f, " ({e})"),
            VectorError::Cond(e) => write!(f, " ({e})"),
            VectorError::Report(e) => write!(f, " ({e})"),
            VectorError::Numeric { iteration, error } => write!(f, " (iteration {iteration}: {error})"),
            VectorError::Internal(s) => write!(f, " ({s})"),
        }
    }
}

impl std::error::Error for VectorError {}

// ------------------------------------------------------------------ output

/// Exactly six effective locks, or more (REQ-004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VectorMode {
    /// Six effective locks: the locked deviations are solved to zero.
    Exact,
    /// More than six: their sum of squares is minimised.
    LeastSquares,
}

impl VectorMode {
    /// `exact` or `least_squares`.
    pub const fn code(self) -> &'static str {
        match self {
            VectorMode::Exact => "exact",
            VectorMode::LeastSquares => "least_squares",
        }
    }
}

/// How the run ended (REQ-005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VectorStatus {
    /// The largest locked-deviation change fell below the threshold.
    Converged,
    /// The iteration limit was reached first.
    NotConverged,
}

impl VectorStatus {
    /// `converged` or `not_converged`.
    pub const fn code(self) -> &'static str {
        match self {
            VectorStatus::Converged => "converged",
            VectorStatus::NotConverged => "not_converged",
        }
    }
}

/// A point's role at the returned pose (REQ-007).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointStatus {
    /// Locked and fitted.
    Locked,
    /// Not locked: reported, not fitted (`not_locked`).
    NotLocked,
    /// No counterpart, with the provider's reason.
    Excluded(RejectReason),
}

impl PointStatus {
    /// `locked`, `not_locked` or the exclusion reason.
    pub fn code(&self) -> &str {
        match self {
            PointStatus::Locked => "locked",
            PointStatus::NotLocked => NOT_LOCKED,
            PointStatus::Excluded(r) => r.as_str(),
        }
    }
}

/// One point at the returned pose (REQ-007).
#[derive(Debug, Clone, PartialEq)]
pub struct PointResult {
    /// The point's index in the input.
    pub index: u64,
    /// The signed deviation along the nominal vector, metres; `None` when excluded.
    pub deviation_m: Option<f64>,
    /// `y - n`, the moved counterpart's offset from the nominal position, metres; `None` when
    /// excluded.
    pub offset_m: Option<V3>,
    /// Locked, not locked or excluded.
    pub status: PointStatus,
}

/// What the inner Gauss-Newton solve into a state reported.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InnerSolve {
    /// Accepted steps.
    pub steps: usize,
    /// Residual evaluations.
    pub evaluations: usize,
    /// Why it stopped.
    pub stop: StopReason,
    /// Its final sum of squares (over the counterparts of the previous state).
    pub cost: f64,
    /// The condition estimate of its column-scaled Jacobian at the solution.
    pub cond: f64,
}

/// The status of one state (iteration 0 is the start pose).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VectorIteration {
    /// The iteration, 0 for the start.
    pub iteration: u64,
    /// `sum e_i^2` over the state's effective locks.
    pub objective: f64,
    /// The largest locked-deviation change from the previous state (`None` for 0, or when no
    /// locked point has a counterpart in both).
    pub max_change_m: Option<f64>,
    /// The set of excluded locked points differs from the previous state's.
    pub exclusions_changed: bool,
    /// Effective locks.
    pub n_effective: u64,
    /// Excluded points (locked or not).
    pub n_excluded: u64,
    /// The rank of the locked-direction Jacobian (6: a smaller one is refused).
    pub rank: usize,
    /// Exact or least squares.
    pub mode: VectorMode,
    /// The translation increment of the solve into this state, metres (`None` for 0).
    pub d_translation: Option<f64>,
    /// The rotation increment of the solve into this state, radians (`None` for 0).
    pub d_rotation: Option<f64>,
    /// The inner solve into this state (`None` for 0).
    pub inner: Option<InnerSolve>,
}

/// An `[unverified]` rule a result rests on (D-045).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VectorProvisional {
    /// The rank threshold [`RPS_RANK_REL`].
    RankThreshold,
    /// The default change threshold [`DEFAULT_VECTOR_THRESHOLD_M`] (only when used).
    DefaultChangeThreshold,
    /// The inner stopping rule [`INNER_NLLS`].
    InnerStopRule,
    /// The resolution floor [`THRESHOLD_REL`].
    ThresholdResolution,
    /// The default ill-conditioning threshold of the diagnostics.
    DefaultCondThreshold,
}

impl VectorProvisional {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            VectorProvisional::RankThreshold => "rank_threshold",
            VectorProvisional::DefaultChangeThreshold => "default_change_threshold",
            VectorProvisional::InnerStopRule => "inner_stop_rule",
            VectorProvisional::ThresholdResolution => "threshold_resolution",
            VectorProvisional::DefaultCondThreshold => "default_cond_threshold",
        }
    }
}

/// The result of [`solve_vector_points`]. The parts agree by construction, so they are only
/// readable.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorOutput {
    status: VectorStatus,
    pose: CertifiedPose,
    mode: VectorMode,
    last_iteration: u64,
    params: VectorParams,
    history: ConvergenceHistory,
    iterations: Vec<VectorIteration>,
    points: Vec<PointResult>,
    excluded: Vec<u64>,
    report: ResidualReport,
    diagnostics: AlignmentDiagnostics,
    provisional: Vec<VectorProvisional>,
    rest: Option<f64>,
    unsettled: Vec<u64>,
}

impl VectorOutput {
    /// What is estimated to be left of the locked deviations, metres (D-091). With exactly six locks it is the largest
    /// deviation itself. With more it is estimated from how the changes shrink, no proven bound, and `None` when they
    /// do not shrink steadily. Always `None` for a run of version 1.0.0.
    pub fn rest(&self) -> Option<f64> {
        self.rest
    }

    /// The locked points that kept a run from settling: those that found or lost the surface in the last iteration, or
    /// if there are none those that changed by the threshold or more, ascending. Empty for a converged run.
    pub fn unsettled(&self) -> &[u64] {
        &self.unsettled
    }

    /// What would help a run that did not converge.
    pub fn advice(&self) -> Option<&'static str> {
        if self.status == VectorStatus::Converged {
            None
        } else if self.iterations.last().is_some_and(|i| i.exclusions_changed) {
            Some("points find and lose the surface in turn: move them away from holes and edges, or unlock them")
        } else if self.rest.is_some() {
            Some("the changes still shrink: raise max_iterations, or allow a larger threshold")
        } else if self.last_iteration < 3 {
            Some("too few solves to tell how near it is: raise max_iterations")
        } else {
            Some("the deviations do not settle: move the unsettled points away from steps and edges, or unlock them")
        }
    }

    /// Converged or not converged.
    pub fn status(&self) -> VectorStatus {
        self.status
    }

    /// The converged pose (data coordinates to the parent frame); `None` when the run did not
    /// converge.
    pub fn final_pose(&self) -> Option<&CertifiedPose> {
        match self.status {
            VectorStatus::Converged => Some(&self.pose),
            VectorStatus::NotConverged => None,
        }
    }

    /// The last pose of a run that did not converge (never a final pose); `None` when it did.
    pub fn not_converged_pose(&self) -> Option<&CertifiedPose> {
        match self.status {
            VectorStatus::Converged => None,
            VectorStatus::NotConverged => Some(&self.pose),
        }
    }

    /// The mode of the returned state.
    pub fn mode(&self) -> VectorMode {
        self.mode
    }

    /// The number of solves (the returned state's iteration).
    pub fn last_iteration(&self) -> u64 {
        self.last_iteration
    }

    /// The parameters the run used.
    pub fn params(&self) -> VectorParams {
        self.params
    }

    /// The algorithm ID, [`VECTOR_ALGORITHM_ID`].
    pub fn algorithm_id(&self) -> &'static str {
        if self.params.earlier {
            VECTOR_ALGORITHM_1_0
        } else {
            VECTOR_ALGORITHM_ID
        }
    }

    /// The convergence history (one row per solve). Its `final_pose()` is the returned pose:
    /// for a run stopped by the limit that is the last, non-converged pose, and `stopped_by()`
    /// is then `limit(max_iterations)`, so read it together with [`VectorOutput::status`].
    pub fn history(&self) -> &ConvergenceHistory {
        &self.history
    }

    /// One status per state, 0 to [`VectorOutput::last_iteration`].
    pub fn iterations(&self) -> &[VectorIteration] {
        &self.iterations
    }

    /// Every point at the returned pose, in index order.
    pub fn points(&self) -> &[PointResult] {
        &self.points
    }

    /// The points excluded at the returned pose, ascending.
    pub fn excluded(&self) -> &[u64] {
        &self.excluded
    }

    /// The residual report at the returned pose.
    pub fn report(&self) -> &ResidualReport {
        &self.report
    }

    /// The diagnostics of the returned state, with the history attached.
    pub fn diagnostics(&self) -> &AlignmentDiagnostics {
        &self.diagnostics
    }

    /// The `[unverified]` rules this result rests on (D-045), ascending.
    pub fn provisional(&self) -> &[VectorProvisional] {
        &self.provisional
    }
}

// ------------------------------------------------------------------ helpers

fn reserve<T>(n: usize) -> Result<Vec<T>, VectorError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| VectorError::AllocationFailed)?;
    Ok(v)
}

fn finite3(v: &V3) -> bool {
    v.iter().all(|x| x.is_finite())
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

fn check_name(index: usize, name: &str) -> Result<(), VectorError> {
    let bad = |reason| Err(VectorError::InvalidName { index, reason });
    if name.is_empty() {
        return bad("empty");
    }
    if name.len() > MAX_POINT_NAME_BYTES {
        return bad("too_long");
    }
    if name.chars().any(char::is_control) {
        return bad("control_character");
    }
    if name.contains('\u{feff}') {
        return bad("byte_order_mark");
    }
    Ok(())
}

fn check_points(points: &[VectorPoint]) -> Result<(), VectorError> {
    if points.is_empty() {
        return Err(VectorError::NoPoints);
    }
    if points.len() > MAX_VECTOR_POINTS {
        return Err(VectorError::InputLimit { what: "points", count: points.len(), max: MAX_VECTOR_POINTS });
    }
    for (index, p) in points.iter().enumerate() {
        check_name(index, &p.name)?;
        if !finite3(&p.nominal) {
            return Err(VectorError::NanInput { index, field: "nominal" });
        }
        if !finite3(&p.vector) {
            return Err(VectorError::NanInput { index, field: "vector" });
        }
        let norm = red::norm2(&p.vector).map_err(|_| VectorError::NanInput { index, field: "vector" })?;
        if (norm - 1.0).abs() > UNIT_VECTOR_TOL {
            return Err(VectorError::NonUnitVector { index, norm });
        }
    }
    let mut order = reserve(points.len())?;
    order.extend(0..points.len());
    order.sort_unstable_by(|&a, &b| {
        let na = points.get(a).map(|p| p.name.as_bytes());
        let nb = points.get(b).map(|p| p.name.as_bytes());
        na.cmp(&nb).then(a.cmp(&b))
    });
    for w in order.windows(2) {
        if let [a, b] = *w {
            if points.get(a).map(|p| &p.name) == points.get(b).map(|p| &p.name) {
                let (first, second) = if a < b { (a, b) } else { (b, a) };
                return Err(VectorError::DuplicateName { first, second });
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ one state

struct State {
    iteration: u64,
    lin: Linearisation,
    /// Counterparts, data coordinates (`None`: excluded).
    q: Vec<Option<V3>>,
    /// Moved counterparts `T_k(q_i)`, parent frame.
    y: Vec<Option<V3>>,
    /// Deviations along the nominal vectors.
    dev: Vec<Option<f64>>,
    /// Exclusion reasons.
    reasons: Vec<Option<RejectReason>>,
    /// Effective locks, ascending.
    active: Vec<usize>,
    /// Excluded points, ascending.
    excluded: Vec<usize>,
    objective: f64,
    rank: usize,
}

impl State {
    fn mode(&self) -> VectorMode {
        if self.active.len() == 6 {
            VectorMode::Exact
        } else {
            VectorMode::LeastSquares
        }
    }

    fn status(
        &self,
        max_change_m: Option<f64>,
        exclusions_changed: bool,
        inner: Option<InnerSolve>,
    ) -> VectorIteration {
        VectorIteration {
            iteration: self.iteration,
            objective: self.objective,
            max_change_m,
            exclusions_changed,
            n_effective: self.active.len() as u64,
            n_excluded: self.excluded.len() as u64,
            rank: self.rank,
            mode: self.mode(),
            d_translation: None,
            d_rotation: None,
            inner,
        }
    }

    /// The moved counterparts and vectors of the effective locks.
    fn active_rows(&self, points: &[VectorPoint]) -> Result<(Vec<V3>, Vec<V3>), VectorError> {
        let mut ys = reserve(self.active.len())?;
        let mut ds = reserve(self.active.len())?;
        for &i in &self.active {
            let (Some(Some(y)), Some(p)) = (self.y.get(i), points.get(i)) else {
                return Err(VectorError::Internal("active index"));
            };
            ys.push(*y);
            ds.push(p.vector);
        }
        Ok((ys, ds))
    }
}

fn evaluate(
    points: &[VectorPoint],
    provider: &dyn DeviationProvider,
    lin: Linearisation,
    iteration: u64,
    threshold: f64,
) -> Result<State, VectorError> {
    let n = points.len();
    let pose = lin.pose();
    let tr = Transform::Rigid(pose);
    let num = |error| VectorError::Numeric { iteration, error };
    let nan = |point, op| VectorError::NanInIteration { iteration, point: Some(point), op };
    let mut q = reserve(n)?;
    let mut y = reserve(n)?;
    let mut dev = reserve(n)?;
    let mut reasons = reserve(n)?;
    let mut active = reserve(n)?;
    let mut excluded = Vec::new();
    let mut active_dev = reserve(n)?;
    let mut mag = 0.0f64;
    for (i, p) in points.iter().enumerate() {
        for x in &p.nominal {
            mag = f::total_max(mag, x.abs()).map_err(num)?;
        }
        match provider.counterpart(i, &pose) {
            Err(error) => return Err(VectorError::Provider { iteration, point: i, error }),
            Ok(Counterpart::At(qi)) => {
                if !finite3(&qi) {
                    return Err(nan(i, "counterpart"));
                }
                let yi = tr.apply_point(&qi).map_err(|_| nan(i, "moved"))?;
                let e = dot3(&sub(&yi, &p.nominal), &p.vector);
                if !e.is_finite() {
                    return Err(nan(i, "deviation"));
                }
                for x in &yi {
                    mag = f::total_max(mag, x.abs()).map_err(num)?;
                }
                if p.locked {
                    active.push(i);
                    active_dev.push(e);
                }
                q.push(Some(qi));
                y.push(Some(yi));
                dev.push(Some(e));
                reasons.push(None);
            }
            Ok(Counterpart::Excluded(reason)) => {
                if reason.as_str() == NOT_LOCKED {
                    return Err(VectorError::BadExclusionReason { iteration, point: i });
                }
                excluded.try_reserve(1).map_err(|_| VectorError::AllocationFailed)?;
                excluded.push(i);
                q.push(None);
                y.push(None);
                dev.push(None);
                reasons.push(Some(reason));
            }
        }
    }
    let floor = f::total_max(THRESHOLD_FLOOR_M, THRESHOLD_REL * mag).map_err(num)?;
    if threshold < floor {
        return Err(VectorError::ThresholdBelowResolution { threshold, floor, iteration });
    }
    let objective = red::sum_sq(&active_dev).map_err(|_| VectorError::NanInIteration {
        iteration,
        point: None,
        op: "objective",
    })?;
    let mut st = State { iteration, lin, q, y, dev, reasons, active, excluded, objective, rank: 0 };
    let (ys, ds) = st.active_rows(points)?;
    st.rank = locked_rank(&ys, &ds, iteration)?;
    if st.rank < 6 {
        let mut ex = reserve(st.excluded.len())?;
        ex.extend(st.excluded.iter().map(|&i| i as u64));
        return Err(VectorError::RpsDofMismatch {
            iteration,
            locks: points.iter().filter(|p| p.locked).count(),
            effective: st.active.len(),
            rank: st.rank,
            excluded: ex,
        });
    }
    Ok(st)
}

/// The rank of the centroid-pivoted, length-scaled locked-direction Jacobian (module docs).
fn locked_rank(ys: &[V3], ds: &[V3], iteration: u64) -> Result<usize, VectorError> {
    let m = ys.len();
    if m == 0 {
        return Ok(0);
    }
    if ds.len() != m {
        return Err(VectorError::Internal("rank rows"));
    }
    let num = |error| VectorError::Numeric { iteration, error };
    let nan = |op| VectorError::NanInIteration { iteration, point: None, op };
    let mut coord = reserve(m)?;
    let mut c = [0.0f64; 3];
    for (k, ck) in c.iter_mut().enumerate() {
        coord.clear();
        for y in ys {
            coord.push(match k {
                0 => y[0],
                1 => y[1],
                _ => y[2],
            });
        }
        *ck = red::mean(&coord).map_err(|_| nan("centroid"))?;
    }
    let mut devs = reserve(m.saturating_mul(3))?;
    for y in ys {
        devs.extend_from_slice(&sub(y, &c));
    }
    let l = red::norm2(&devs).map_err(|_| nan("length_scale"))? / f::sqrt(m as f64).map_err(num)?;
    let s = if l > 0.0 { l } else { 1.0 };
    let mut data = reserve(m.saturating_mul(6))?;
    for (y, d) in ys.iter().zip(ds) {
        let w = cross(&sub(y, &c), d);
        let row = [d[0], d[1], d[2], w[0] / s, w[1] / s, w[2] / s];
        if row.iter().any(|x| !x.is_finite()) {
            return Err(nan("rank_rows"));
        }
        data.extend_from_slice(&row);
    }
    let a = Mat::new(m, 6, data).map_err(num)?;
    let dec = svd(&a, 0.0).map_err(num)?;
    let sigma = dec.sigma();
    let smax = sigma.first().copied().unwrap_or(0.0);
    if smax <= 0.0 {
        return Ok(0);
    }
    let tol = RPS_RANK_REL * smax;
    Ok(sigma.iter().filter(|&&x| x >= tol).count())
}

/// The largest locked-deviation change and whether the excluded locked set changed.
fn compare(points: &[VectorPoint], a: &State, b: &State, iteration: u64) -> Result<(Option<f64>, bool), VectorError> {
    let mut max: Option<f64> = None;
    let mut changed = false;
    for ((p, ea), eb) in points.iter().zip(&a.dev).zip(&b.dev) {
        if !p.locked {
            continue;
        }
        match (ea, eb) {
            (Some(x), Some(y)) => {
                let d = (y - x).abs();
                if !d.is_finite() {
                    return Err(VectorError::NanInIteration { iteration, point: None, op: "change" });
                }
                max = Some(match max {
                    None => d,
                    Some(m) => f::total_max(m, d).map_err(|error| VectorError::Numeric { iteration, error })?,
                });
            }
            (None, None) => {}
            _ => changed = true,
        }
    }
    Ok((max, changed))
}

/// `(dt, dr)` from pose `a` to pose `b` (module docs).
fn increments(a: &Rigid, b: &Rigid, iteration: u64) -> Result<(f64, f64), VectorError> {
    let num = |error| VectorError::Numeric { iteration, error };
    let (ta, tb) = (a.t(), b.t());
    let dt = red::norm2(&[tb[0] - ta[0], tb[1] - ta[1], tb[2] - ta[2]]).map_err(num)?;
    let d = mat_mul(&b.r(), &transpose(&a.r()));
    let vee = [d[2][1] - d[1][2], d[0][2] - d[2][0], d[1][0] - d[0][1]];
    let s = red::norm2(&vee).map_err(num)? * 0.5;
    let c = (((d[0][0] + d[1][1]) + d[2][2]) - 1.0) * 0.5;
    let dr = f::atan2(s, c).map_err(num)?;
    if !(dt.is_finite() && dr.is_finite()) {
        return Err(VectorError::NanInIteration { iteration, point: None, op: "increments" });
    }
    Ok((dt, dr))
}

// ------------------------------------------------------------------ the inner solve

struct Inner<'a> {
    cs: &'a ConstraintSet,
    q: Vec<V3>,
    n: Vec<V3>,
    d: Vec<V3>,
    /// Why `eval` refused, kept so that it is reported under its own code.
    fault: Cell<Option<InnerFault>>,
}

/// A refusal inside the inner residual evaluation.
enum InnerFault {
    /// The parameterisation refused (`lock_parameterisation_singular`, ...).
    Constraint(ConstrError),
    /// A moved point overflowed at a trial pose.
    MovedPoint,
}

impl<'a> Inner<'a> {
    fn new(cs: &'a ConstraintSet, st: &State, points: &[VectorPoint]) -> Result<Inner<'a>, VectorError> {
        let m = st.active.len();
        let (mut q, mut n, mut d) = (reserve(m)?, reserve(m)?, reserve(m)?);
        for &i in &st.active {
            let (Some(Some(qi)), Some(p)) = (st.q.get(i), points.get(i)) else {
                return Err(VectorError::Internal("active index"));
            };
            q.push(*qi);
            n.push(p.nominal);
            d.push(p.vector);
        }
        Ok(Inner { cs, q, n, d, fault: Cell::new(None) })
    }

    fn fail(&self, error: ConstrError) -> NumError {
        self.fault.set(Some(InnerFault::Constraint(error)));
        NumError::Domain { op: OP, detail: "pose_parameterisation" }
    }

    fn overflow(&self) -> NumError {
        self.fault.set(Some(InnerFault::MovedPoint));
        NumError::Infinite { op: OP, index: None }
    }
}

impl NllsProblem for Inner<'_> {
    fn n_params(&self) -> usize {
        6
    }

    fn n_resid(&self) -> usize {
        self.q.len()
    }

    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let m = self.q.len();
        if r.len() != m {
            return Err(NumError::LengthMismatch { op: OP, a: r.len(), b: m });
        }
        if j.len() != m.saturating_mul(6) {
            return Err(NumError::LengthMismatch { op: OP, a: j.len(), b: m.saturating_mul(6) });
        }
        let lin = linearise(self.cs, p).map_err(|e| self.fail(e))?;
        let tr = Transform::Rigid(lin.pose());
        let rows = r.iter_mut().zip(j.chunks_exact_mut(6));
        let pts = self.q.iter().zip(self.n.iter().zip(&self.d));
        for ((ri, ji), (q, (n, d))) in rows.zip(pts) {
            let y = tr.apply_point(q).map_err(|_| self.overflow())?;
            *ri = dot3(&sub(&y, n), d);
            let [g0, g1, g2] = lin.jacobian_rows(q).map_err(|e| self.fail(e))?;
            for (slot, (a, (b, c))) in ji.iter_mut().zip(g0.iter().zip(g1.iter().zip(&g2))) {
                *slot = (d[0] * a + d[1] * b) + d[2] * c;
            }
        }
        Ok(())
    }
}

fn inner_solve(
    cs: &ConstraintSet,
    st: &State,
    points: &[VectorPoint],
    iteration: u64,
) -> Result<(Linearisation, InnerSolve), VectorError> {
    let prob = Inner::new(cs, st, points)?;
    let res = match nlls::solve(&prob, &st.lin.params(), &INNER_NLLS) {
        Ok(res) => res,
        Err(error) => {
            return Err(match prob.fault.take() {
                Some(InnerFault::Constraint(error)) => VectorError::Constraint { iteration, error },
                Some(InnerFault::MovedPoint) => {
                    VectorError::NanInIteration { iteration, point: None, op: "inner_moved" }
                }
                None => VectorError::Solver { iteration, error: Box::new(error) },
            })
        }
    };
    let lin = linearise(cs, &res.p).map_err(|error| VectorError::Constraint { iteration, error })?;
    let inner = InnerSolve {
        steps: res.iterations,
        evaluations: res.evaluations,
        stop: res.stop_reason,
        cost: res.cost,
        cond: res.cond,
    };
    Ok((lin, inner))
}

// ------------------------------------------------------------------ the result

fn build_points(points: &[VectorPoint], st: &State) -> Result<Vec<PointResult>, VectorError> {
    let mut out = reserve(points.len())?;
    for (i, (p, ((y, dev), reason))) in points.iter().zip(st.y.iter().zip(&st.dev).zip(&st.reasons)).enumerate() {
        let (deviation_m, offset_m, status) = match (y, dev, reason) {
            (Some(y), Some(e), None) => {
                let status = if p.locked { PointStatus::Locked } else { PointStatus::NotLocked };
                (Some(*e), Some(sub(y, &p.nominal)), status)
            }
            (None, None, Some(r)) => (None, None, PointStatus::Excluded(r.clone())),
            _ => return Err(VectorError::Internal("point state")),
        };
        out.push(PointResult { index: i as u64, deviation_m, offset_m, status });
    }
    Ok(out)
}

fn build_report(points: &[VectorPoint], results: &[PointResult]) -> Result<ResidualReport, VectorError> {
    let mut b = ReportBuilder::new();
    for (p, r) in points.iter().zip(results) {
        let kind = if p.locked { EntryKind::LockedDirection } else { EntryKind::Point };
        let disposition = match &r.status {
            PointStatus::Locked => Disposition::Used,
            PointStatus::NotLocked => {
                Disposition::Rejected(RejectReason::new(NOT_LOCKED).map_err(VectorError::Report)?)
            }
            PointStatus::Excluded(reason) => Disposition::Rejected(reason.clone()),
        };
        let entry = Entry {
            reference: EntryRef { input: 0, item: r.index },
            kind,
            residual_m: r.deviation_m.unwrap_or(0.0),
            vector_m: r.offset_m,
            weight: None,
        };
        b.push(entry, disposition).map_err(VectorError::Report)?;
    }
    b.finish().map_err(VectorError::Report)
}

fn final_diagnostics(
    points: &[VectorPoint],
    st: &State,
    history: &ConvergenceHistory,
) -> Result<AlignmentDiagnostics, VectorError> {
    let (ys, ds) = st.active_rows(points)?;
    let mut data = reserve(ys.len().saturating_mul(6))?;
    for (y, d) in ys.iter().zip(&ds) {
        let w = cross(y, d);
        data.extend_from_slice(&[d[0], d[1], d[2], w[0], w[1], w[2]]);
    }
    let diag = diagnose(&data, &Dof::ALL, &ys, Threshold::DEFAULT).map_err(VectorError::Cond)?;
    Ok(diag.with_history(history.clone()))
}

fn far(a: f64, b: f64) -> f64 {
    let b = b.abs();
    if b > a {
        b
    } else {
        a
    }
}

/// The largest change of a locked deviation by the next solve, with the counterparts held where they are. `None` when
/// there is no such solve.
fn next_change(
    cs: &ConstraintSet,
    st: &State,
    points: &[VectorPoint],
    iteration: u64,
) -> Result<Option<f64>, VectorError> {
    let lin = match inner_solve(cs, st, points, iteration) {
        Ok((lin, _)) => lin,
        Err(VectorError::AllocationFailed) => return Err(VectorError::AllocationFailed),
        Err(_) => return Ok(None),
    };
    let to = Transform::Rigid(lin.pose());
    let mut most = 0.0;
    for &i in &st.active {
        let (Some(Some(q)), Some(Some(e)), Some(p)) = (st.q.get(i), st.dev.get(i), points.get(i)) else {
            return Err(VectorError::Internal("active index"));
        };
        let Ok(y) = to.apply_point(q) else { return Ok(None) };
        most = far(most, dot3(&sub(&y, &p.nominal), &p.vector) - e);
    }
    Ok(Some(most).filter(|m| m.is_finite()))
}

/// By how much the rate at which the changes shrink may rise from solve to solve, as a part of what is left to 1: for
/// one up to 1/2, as `ALN.BFIT.STOP` REQ-007 has it, and for a slower one.
const RISE: [f64; 2] = [0.5, 0.05];

/// What the next solve would change with the counterparts held, without taking it: now and one solve before.
///
/// When all counterparts slide by the part q, a solve gets 1 - q of the way and all that follow get the whole, which is
/// that change. When they slide by different parts it can be more. But a slow part shows in this number long before it
/// shows in the changes themselves, so the rate at which it shrinks is that of the slowest part.
/// While that rate still rises another slow part is on its way, and there is no estimate.
#[derive(Default)]
struct Ahead {
    now: Option<f64>,
    before: Option<f64>,
    /// The rate one solve before.
    rate: Option<f64>,
    floor: f64,
}

impl Ahead {
    fn q(&self) -> Option<f64> {
        Some(self.now? / self.before?).filter(|q| q.is_finite())
    }

    fn push(&mut self, change: Option<f64>, floor: f64) {
        self.rate = self.q().filter(|_| change.is_some());
        (self.before, self.now, self.floor) = (self.now.filter(|_| change.is_some()), change, floor);
    }

    /// The estimate of what is left after a solve that made the largest change `last`.
    fn last(&self, last: Option<f64>) -> Option<f64> {
        let now = self.now?;
        if now <= self.floor {
            return Some(REST_SAFETY * now);
        }
        let q = self.q()?;
        let rises = self.rate.is_some_and(|r| q - r > RISE[usize::from(q > 0.5)] * (1.0 - q));
        (q < 1.0 && !rises).then(|| REST_SAFETY * far(now, last.unwrap_or(0.0) * q / (1.0 - q)))
    }
}

/// The locked points that found or lost their counterpart from `a` to `b`. If there are none, those that changed by
/// `threshold` or more: a point that comes and goes moves all others.
fn restless(points: &[VectorPoint], a: &State, b: &State, threshold: f64) -> Vec<u64> {
    let rows = || points.iter().zip(a.dev.iter().zip(&b.dev)).enumerate().filter(|(_, (p, _))| p.locked);
    let flips = rows().filter(|(_, (_, (x, y)))| x.is_some() != y.is_some());
    let flips: Vec<u64> = flips.map(|(i, _)| i as u64).collect();
    if !flips.is_empty() {
        return flips;
    }
    let far = |x: &Option<f64>, y: &Option<f64>| x.zip(*y).is_some_and(|(x, y)| (y - x).abs() >= threshold);
    rows().filter(|(_, (_, (x, y)))| far(x, y)).map(|(i, _)| i as u64).collect()
}

// ------------------------------------------------------------------ the entry point

/// The vector-point locked-direction solve (module docs; REQ-ALN.RPS.VECTOR.LOOP-001 to
/// -008). `start` is `T_0`, data coordinates to the parent frame.
pub fn solve_vector_points(
    points: &[VectorPoint],
    provider: &dyn DeviationProvider,
    params: &VectorParams,
    start: &Rigid,
) -> Result<VectorOutput, VectorError> {
    check_points(points)?;
    let threshold = params.threshold_m();
    let tree = FrameTree::new();
    let fctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let constr = |iteration| move |error| VectorError::Constraint { iteration, error };
    let cs = validate(DofLocks::NONE, LockFrameRef::Parent, &fctx, start, &WeightSpec::default(), points.len())
        .map_err(constr(0))?;
    let lin0 = linearise(&cs, &[0.0; 6]).map_err(constr(0))?;
    let mut cur = evaluate(points, provider, lin0, 0, threshold)?;
    let mut statuses = reserve(1)?;
    statuses.push(cur.status(None, false, None));
    let mut recorder = HistoryRecorder::new();
    let mut status = VectorStatus::NotConverged;
    let reach =
        |st: &State| st.y.iter().flatten().chain(points.iter().map(|p| &p.nominal)).flatten().copied().fold(1.0, far);
    let mut track = Track::with_floor(STEP_ROUNDING * reach(&cur));
    let (mut rest, mut unsettled) = (None, Vec::new());
    let mut ahead = Ahead::default();
    for k in 1..=u64::from(params.max_iterations()) {
        let (lin, inner) = inner_solve(&cs, &cur, points, k)?;
        let (dt, dr) = increments(&cur.lin.pose(), &lin.pose(), k)?;
        let next = evaluate(points, provider, lin, k, threshold)?;
        let (max_change, changed) = compare(points, &cur, &next, k)?;
        recorder
            .record(IterationRow {
                iteration: k,
                objective: next.objective,
                d_translation: dt,
                d_rotation: dr,
                n_used: next.active.len() as u64,
            })
            .map_err(VectorError::History)?;
        let mut row = next.status(max_change, changed, Some(inner));
        row.d_translation = Some(dt);
        row.d_rotation = Some(dr);
        statuses.try_reserve(1).map_err(|_| VectorError::AllocationFailed)?;
        statuses.push(row);
        let before = core::mem::replace(&mut cur, next);
        let small = !changed && max_change.is_some_and(|c| c < threshold);
        if params.earlier {
            if small {
                status = VectorStatus::Converged;
                break;
            }
            continue;
        }
        match max_change {
            Some(change) if !changed => track.step(change),
            // Other points hold the part now, so that the changes before say nothing.
            _ => track.restart(),
        }
        if cur.mode() != VectorMode::Exact {
            ahead.push(next_change(&cs, &cur, points, k)?.filter(|_| !changed), STEP_ROUNDING * reach(&cur));
        }
        rest = if cur.mode() == VectorMode::Exact {
            // Six locks can be met, so what is left of them is left.
            Some(cur.active.iter().filter_map(|&i| cur.dev.get(i).copied().flatten()).map(f64::abs).fold(0.0, far))
        } else {
            track.rest()
        };
        if small && rest.is_some_and(|r| r <= threshold) {
            if cur.mode() == VectorMode::Exact {
                status = VectorStatus::Converged;
                break;
            }
            rest = rest.zip(ahead.last(max_change)).map(|(a, b)| far(a, b));
            if rest.is_some_and(|r| r <= threshold) {
                status = VectorStatus::Converged;
                break;
            }
        }
        if k == u64::from(params.max_iterations()) {
            unsettled = restless(points, &before, &cur, threshold);
        }
    }
    let stopped_by = match status {
        VectorStatus::Converged => StoppedBy::new(Outcome::Converged, "deviation_change"),
        VectorStatus::NotConverged => StoppedBy::new(Outcome::Limit, "max_iterations"),
    }
    .map_err(VectorError::History)?;
    let history = recorder.finish(stopped_by, &cs, cur.lin.certified()).map_err(VectorError::History)?;
    let diagnostics = final_diagnostics(points, &cur, &history)?;
    let results = build_points(points, &cur)?;
    let report = build_report(points, &results)?;
    let mut excluded = reserve(cur.excluded.len())?;
    excluded.extend(cur.excluded.iter().map(|&i| i as u64));
    let mut provisional = reserve(5)?;
    provisional.extend_from_slice(&[
        VectorProvisional::RankThreshold,
        VectorProvisional::InnerStopRule,
        VectorProvisional::ThresholdResolution,
        VectorProvisional::DefaultCondThreshold,
    ]);
    if params.basis() == ThresholdBasis::DefaultUnverified {
        provisional.push(VectorProvisional::DefaultChangeThreshold);
    }
    provisional.sort_unstable();
    Ok(VectorOutput {
        status,
        pose: cur.lin.certified().clone(),
        mode: cur.mode(),
        last_iteration: cur.iteration,
        params: *params,
        history,
        iterations: statuses,
        points: results,
        excluded,
        report,
        diagnostics,
        provisional,
        rest,
        unsettled,
    })
}
