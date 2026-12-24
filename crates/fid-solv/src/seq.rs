//! Sequential linearisation driver (spec node KRN.SOLV.SEQ).
//!
//! Minimum-zone, maximum-inscribed and tangential problems for curved features are non-convex
//! in the axis or centre. [`solve`] linearises such a problem about the current point, solves
//! the local LP (or SOCP) with a step bound, accepts or rejects the step, and repeats until the
//! active set is stable. On success it hands the final subproblem solution to the certificate
//! pipeline ([`crate::cert::certify`], KRN.SOLV.CERT.CT) and returns **only** the certified
//! result: the iterate never leaves this module as a value. [`solve_multi`] runs [`solve`] from
//! the seeded starts of [`crate::mstart`] and flags the certificate `local_optimum_only` when the
//! certified results of the starts disagree, or when a start converged but could not be
//! certified.
//!
//! # Procedure (pinned)
//!
//! 1. **Checks**, in this order (each failure is [`SeqCause::InvalidInput`] naming the field):
//!    the config ([`SeqConfig::check`]); `n_params() >= 1`; `scales()` of length `n`, each
//!    finite and positive; the start of length `n` and finite; the outer region, if any, of
//!    length `n` with `lo <= hi` (either end may be infinite, neither NaN) and the start inside
//!    it; `data_scale()` finite and positive (its own error is [`SeqCause::Callback`]). Then
//!    `objective(start)` must be finite.
//! 2. **Iteration** `k = 1, 2, ..`: if `radius < radius_min` the result is
//!    [`SeqCause::StepBoundCollapsed`]. Otherwise `local_problem(p)` gives the local problem in
//!    the step `dp` (`n` variables, no quadratic term, row `i` the constraint labelled
//!    `row_labels()[i]`) and the model objective at `dp = 0`, `m0`; the model is
//!    `m(dp) = m0 + q'dp`.
//! 3. **Step bound** (REQ-006): with `t_j = radius * scale_j`, the box
//!    `max(-t_j, lo_j - p_j) <= dp_j <= min(t_j, hi_j - p_j)` (the outer region, when given,
//!    intersected in) is appended as the last `2 n` rows, one nonnegative cone: row `m + 2 j`
//!    is `dp_j <= upper_j`, row `m + 2 j + 1` is `-dp_j <= -lower_j`. An LP stays an LP.
//! 4. **Solve** with `conic::solve_lp` (`conic::solve_socp` when the local problem has a
//!    second-order cone). A primal infeasibility status (also the reduced-accuracy one) is
//!    [`SeqCause::SubproblemInfeasible`]; every other conic failure is [`SeqCause::Conic`].
//! 5. **Classify**: the step-bound rows are stripped and `cert::active::extract` runs on the
//!    local problem with `cfg.thresholds`; its **strongly active** rows (sorted) are this
//!    iteration's active set (also when the extraction reports `ActiveSetUndetermined`, which
//!    carries them).
//! 6. **Step test.** `predicted = f(p) - m(dp)` with `f` = [`LinearisableProblem::objective`];
//!    the step bound is *active* when some `|dp_j| >= BOUND_ACTIVE_FRAC * t_j`. With
//!    `tol = decrease_tol_rel * max(|f(p)|, DECREASE_FLOOR_REL * data_scale)`, a step whose bound is inactive and
//!    whose `|predicted| <= tol` is a **null step** (the model offers no change beyond the
//!    tolerance) and is not taken. Every other step is evaluated: `p+ = p + dp` (clamped into
//!    the outer region), `rho = (f(p) - f(p+)) / predicted` (undefined when `predicted <= 0`,
//!    so a negative predicted decrease shrinks the radius), the step is accepted iff
//!    `rho > 0.1`, and the radius is updated by REQ-007: `rho < 0.25` (or undefined) gives
//!    `radius / 4`; `rho > 0.75` with the bound active gives `min(2 radius, radius_max)`;
//!    otherwise it is unchanged.
//! 7. **Stop rule** (REQ-002). A *moving* iteration is one that changed the point or the
//!    radius; every evaluated step is one (a rejected step always shrinks the radius).
//!    `stable` counts the consecutive moving iterations whose active set equals the previous
//!    moving iteration's; a null step never advances it. The run stops with success
//!    - on a **null step** whose active set equals the last moving iteration's set, with
//!      `stable >= stable_iters` (the null step's subproblem is new: the point or radius
//!      changed since the last one); or
//!    - on an **accepted** step with the bound inactive, `stable >= stable_iters` and step norm
//!      `max_j |dp_j| / scale_j <= step_tol_rel * (1 + max_j |p_j| / scale_j)`.
//!
//!    A null step that does not stop the run shrinks the radius (`radius / 4`), so the next
//!    subproblem differs; that makes it a moving iteration. A bound-active step is never a
//!    success, so a radius that keeps shrinking ends in `StepBoundCollapsed` (REQ-003). After
//!    `max_iter` iterations of a phase without success the result is
//!    [`SeqCause::IterationLimit`].
//! 8. **Certify** (REQ-005): `cert::certify` on the local problem of the last iteration and its
//!    solution with the step-bound rows removed (REQ-006), with `cfg.kind` and `cfg.cert`. Its
//!    error is [`SeqCause::Cert`] and no value (fail closed: a `certificate_failed` is never
//!    replaced by the iterate).
//! 9. **Outer region** (REQ-004). The region confines the iterates. If certification fails
//!    and the final iterate lies within `boundary_tol_rel * scale_j` of the region's boundary,
//!    the loop continues from that point **without** the region (phase 2, with its own budget of
//!    `max_iter` iterations; the reported iteration count goes on) and the new final subproblem
//!    is certified. Every error of phase 2 (including its certification) carries
//!    `on_trust_boundary = true` and `converged = true`: the first phase converged on the
//!    boundary, and the box-free problem may be unbounded. The flags are then computed from the
//!    **certified** parameters and their proven bounds only: a certified point outside the
//!    region is [`SeqCause::OutsideOuterRegion`] with `on_trust_boundary = true` and no value;
//!    a certified point whose enclosure, widened by `boundary_tol_rel * scale_j`, reaches the
//!    boundary is returned with `on_trust_boundary = true`. So every start that certifies the
//!    same point gets the same flag.
//!
//! Every error carries the last active set, the radius and the iteration count, and no value
//! (REQ-003).
//!
//! # What a certificate proves
//!
//! A certificate proves a KKT point with `n` independent active rows and positive multipliers,
//! that is a **strict local minimum** of the problem. It does not prove a global one. Nor does
//! `local_optimum_only = false`: that only says the starts of [`solve_multi`] that were tried
//! did not disagree.
//!
//! # What reaches a digest
//!
//! Only the [`Certified`] result, whose certificate is built from the recomputed active-set
//! optimum (REQ-KRN.SOLV-006). [`SeqOutcome::iterations`] and [`SeqOutcome::history`] come from
//! the iterates; they are diagnostics, never values of record, and callers must not journal
//! them as results. [`SeqOutcome::on_trust_boundary`] comes from the certified parameters.
//! [`solve_multi`] compares the starts by their **certified** values and parameters, so
//! `local_optimum_only` does not depend on an iterate either.
//!
//! # Determinism
//!
//! D0 (REQ-010): single-threaded, no FMA, no `f64::min`/`max` (total-order helpers of
//! `fid_num::f`), no hash containers, no I/O; the dot product of the model goes through
//! `fid_num::red`. The conic solver is the KNP-1 patched `fid-clarabel`, whose results are
//! bit-identical on x86-64, ARM64 and wasm32, so the iterate path and the final active set are
//! too. Reference: Conn, Gould and Toint, Trust-Region Methods, SIAM 2000 [unverified chapter].

use core::fmt;

use fid_num::f::{total_max, total_min};
use fid_num::{red, NumError};

use crate::cert::active::{check_labels_sorted_and_unique, strongly_active_only, Thresholds};
use crate::cert::ct::{certify_with_labels, CertCache, DEFAULT_THRESHOLD_REL};
use crate::cert::{ActiveSetProblem, CertConfig, CertError, CertKind, Certified, RowLabel};
use crate::conic::{
    solve_lp, solve_socp, Cone, ConicCause, ConicError, ConicProblem, ConicProblemBuilder, ConicSolution, Csc,
};
use crate::mstart::{self, MultiStartError, MultiStartOutcome, StartError, StartSpec, StartSummary};

/// Default iteration limit.
pub const DEFAULT_MAX_ITER: u32 = 100;
/// Default number of consecutive iterations with an unchanged active set (REQ-008,
/// [unverified]).
pub const DEFAULT_STABLE_ITERS: u32 = 3;
/// Default relative step tolerance (REQ-008, [unverified]).
pub const DEFAULT_STEP_TOL_REL: f64 = 1e-12;
/// Default relative decrease tolerance of the null-step rule, relative to
/// `max(|f(p)|, DECREASE_FLOOR_REL * data_scale)` ([unverified]).
pub const DEFAULT_DECREASE_TOL_REL: f64 = 1e-9;
/// Floor of the objective magnitude in the null-step tolerance, relative to the problem's data
/// scale (`ActiveSetProblem::data_scale`, the largest coordinate magnitude): `2^-10`. With the
/// default `decrease_tol_rel` the floor is about `1e-12 * data_scale`, two orders below the
/// conic solver's relative tolerances (`1e-10`) and above the decrease noise of a converged
/// subproblem (about `1e-14 * data_scale` measured on a 1 um circle 300 mm from the origin,
/// fixture `mzc-far`), so a small objective far from the origin still reaches a null step,
/// while the floor (`3e-10` mm there) stays far below the feature size ([unverified]).
pub const DECREASE_FLOOR_REL: f64 = 1.0 / 1024.0;
/// Default relative distance (in units of `scale_j`) within which the final point counts as on
/// the outer region's boundary ([unverified]).
pub const DEFAULT_BOUNDARY_TOL_REL: f64 = 1e-6;
/// Default initial radius, in units of the scales.
pub const DEFAULT_RADIUS_0: f64 = 1.0;
/// Default smallest radius, in units of the scales (`2^-40`).
pub const DEFAULT_RADIUS_MIN: f64 = 1.0 / 1_099_511_627_776.0;
/// Default largest radius, in units of the scales.
pub const DEFAULT_RADIUS_MAX: f64 = 1024.0;

/// A step is accepted only when `rho` exceeds this (REQ-007, [unverified]).
pub const RHO_ACCEPT: f64 = 0.1;
/// Below this `rho` the radius shrinks (REQ-007, [unverified]).
pub const RHO_SHRINK: f64 = 0.25;
/// Above this `rho`, with the bound active, the radius grows (REQ-007, [unverified]).
pub const RHO_EXPAND: f64 = 0.75;
/// Shrink divisor (REQ-007).
pub const SHRINK_DIVISOR: f64 = 4.0;
/// Growth factor (REQ-007).
pub const EXPAND_FACTOR: f64 = 2.0;
/// The step bound counts as active when some `|dp_j|` reaches this fraction of its bound (the
/// interior-point solution stays strictly inside the box).
pub const BOUND_ACTIVE_FRAC: f64 = 0.999;

/// A non-convex problem the driver can linearise: the [`ActiveSetProblem`] that certifies the
/// result plus the local model. Implemented by `KRN.MZ`, `KRN.ENV`, `GDT.ZONE.POSE.LIN` and
/// test problems.
pub trait LinearisableProblem: ActiveSetProblem {
    /// Per-parameter scales (finite, positive) of the step bound `|dp_j| <= radius * scale_j`
    /// and of the step norm.
    fn scales(&self) -> Vec<f64>;

    /// The local problem about `p`, in the step `dp` (`n_params` variables): minimise `q'dp`
    /// subject to the linearised constraints, with **row `i` the constraint labelled
    /// `row_labels()[i]`** (the certificate pipeline reads the rows in that order), every row of
    /// the nonnegative cone for certification, and no quadratic term. The `f64` is the model
    /// objective at zero step, `m0`, so that `m0 + q'dp` models the objective at `p + dp`.
    fn local_problem(&self, p: &[f64]) -> Result<(ConicProblem, f64), CertError>;

    /// The merit the driver minimises, evaluated at any point, including points where the
    /// constraints are slightly violated (for example the objective plus an exact penalty
    /// `M * max(0, max_i g_i)` with `M` above the sum of the multipliers). At a feasible point it
    /// should equal the model at zero step, and it should not be below it elsewhere, so the
    /// predicted decrease `f(p) - m(dp)` is not negative.
    fn objective(&self, p: &[f64]) -> Result<f64, CertError>;

    /// An optional outer trust region: per-parameter absolute bounds `(lo, hi)` (either end may
    /// be infinite) that the iterates of the first phase satisfy, for example the MIC centre
    /// region of `KRN.ENV`. `None` (the default) for none.
    ///
    /// **Contract:** after the first phase stops on the region's boundary without a
    /// certificate, the driver continues without the region, so `local_problem`, `objective`
    /// and the [`ActiveSetProblem`] callbacks may then be evaluated **outside** it. Implementers
    /// must define them everywhere, or return an error there, which the driver reports as
    /// [`SeqCause::Callback`] with `on_trust_boundary = true` and no value (fail closed).
    fn outer_region(&self) -> Option<Vec<(f64, f64)>> {
        None
    }
}

/// Constants of the driver. All of them are the caller's (REQ-008); [`SeqConfig::new`] gives
/// the documented defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeqConfig {
    /// Iteration limit (at least 1).
    pub max_iter: u32,
    /// Consecutive iterations with an unchanged active set needed to stop (at least 1).
    pub stable_iters: u32,
    /// Relative step tolerance of the stop rule (finite, not negative).
    pub step_tol_rel: f64,
    /// Relative decrease tolerance of the null-step rule, times
    /// `max(|f(p)|, DECREASE_FLOOR_REL * data_scale)` (finite, not negative).
    pub decrease_tol_rel: f64,
    /// Relative boundary tolerance, times `scale_j`, added to the certified parameter bound
    /// when deciding `on_trust_boundary` (finite, not negative).
    pub boundary_tol_rel: f64,
    /// Initial radius (finite, positive).
    pub radius_0: f64,
    /// Smallest radius; below it the run ends with `StepBoundCollapsed` (finite, not negative).
    pub radius_min: f64,
    /// Largest radius (finite, at least `radius_0`).
    pub radius_max: f64,
    /// Relative thresholds of the per-iteration active-set classification.
    pub thresholds: Thresholds,
    /// What the certified optimum is.
    pub kind: CertKind,
    /// Constants of the certificate pipeline.
    pub cert: CertConfig,
}

impl SeqConfig {
    /// The defaults (REQ-008: 100 iterations, 3 stable iterations, `1e-12` relative step
    /// tolerance) for an optimum of `kind`.
    pub fn new(kind: CertKind) -> SeqConfig {
        SeqConfig {
            max_iter: DEFAULT_MAX_ITER,
            stable_iters: DEFAULT_STABLE_ITERS,
            step_tol_rel: DEFAULT_STEP_TOL_REL,
            decrease_tol_rel: DEFAULT_DECREASE_TOL_REL,
            boundary_tol_rel: DEFAULT_BOUNDARY_TOL_REL,
            radius_0: DEFAULT_RADIUS_0,
            radius_min: DEFAULT_RADIUS_MIN,
            radius_max: DEFAULT_RADIUS_MAX,
            thresholds: Thresholds { slack_rel: DEFAULT_THRESHOLD_REL, mult_rel: DEFAULT_THRESHOLD_REL },
            kind,
            cert: CertConfig::default(),
        }
    }

    /// Checks the config. `radius_min` above `radius_0` is allowed: the run then ends at once
    /// with `StepBoundCollapsed`.
    ///
    /// # Errors
    ///
    /// [`SeqCause::InvalidInput`] naming the first failing field.
    pub fn check(&self) -> Result<(), SeqCause> {
        let invalid = |field: &'static str| Err(SeqCause::InvalidInput { field });
        let nonneg = |v: f64| v.is_finite() && v >= 0.0;
        if self.max_iter == 0 {
            return invalid("max_iter");
        }
        if self.stable_iters == 0 {
            return invalid("stable_iters");
        }
        if !nonneg(self.step_tol_rel) {
            return invalid("step_tol_rel");
        }
        if !nonneg(self.decrease_tol_rel) {
            return invalid("decrease_tol_rel");
        }
        if !nonneg(self.boundary_tol_rel) {
            return invalid("boundary_tol_rel");
        }
        if !(self.radius_0.is_finite() && self.radius_0 > 0.0) {
            return invalid("radius_0");
        }
        if !nonneg(self.radius_min) {
            return invalid("radius_min");
        }
        if !(self.radius_max.is_finite() && self.radius_max >= self.radius_0) {
            return invalid("radius_max");
        }
        if !nonneg(self.thresholds.slack_rel) || !nonneg(self.thresholds.mult_rel) {
            return invalid("thresholds");
        }
        Ok(())
    }
}

/// Why a run ended without a value.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum SeqCause {
    /// An input or config value is outside its domain (`field` names it).
    InvalidInput {
        /// The failing input.
        field: &'static str,
    },
    /// A [`LinearisableProblem`] or [`ActiveSetProblem`] callback returned an error.
    Callback(CertError),
    /// A `fid-num` operation failed (a non-finite value).
    Numeric(NumError),
    /// The iteration limit was reached without the stop rule holding (REQ-003).
    IterationLimit,
    /// A step-bounded subproblem is primal infeasible (REQ-003).
    SubproblemInfeasible,
    /// The radius fell below `radius_min` (REQ-003).
    StepBoundCollapsed,
    /// A subproblem solve failed for another reason.
    Conic(ConicError),
    /// The active-set classification or the certificate pipeline failed (including
    /// `certificate_failed`); no value is returned.
    Cert(CertError),
    /// The certified point lies outside the caller's outer region (REQ-004, AC-4); the
    /// certified result is not returned.
    OutsideOuterRegion,
}

impl SeqCause {
    /// A stable snake_case code per variant, for logs and output pins (`Debug` output is not a
    /// stable format).
    pub fn code(&self) -> &'static str {
        match self {
            SeqCause::InvalidInput { .. } => "invalid_input",
            SeqCause::Callback(_) => "callback",
            SeqCause::Numeric(_) => "numeric",
            SeqCause::IterationLimit => "iteration_limit",
            SeqCause::SubproblemInfeasible => "subproblem_infeasible",
            SeqCause::StepBoundCollapsed => "step_bound_collapsed",
            SeqCause::Conic(_) => "conic",
            SeqCause::Cert(_) => "cert",
            SeqCause::OutsideOuterRegion => "outside_outer_region",
        }
    }
}

/// A run that ended without a value (REQ-003): the cause and the last diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct SolverError {
    /// Why the run ended.
    pub cause: SeqCause,
    /// The strongly active rows of the last classified subproblem, sorted (empty before the
    /// first one).
    pub active_set: Vec<RowLabel>,
    /// The radius at the end.
    pub radius: f64,
    /// Iterations completed.
    pub iterations: u32,
    /// The certified point reaches the outer region's boundary (set only with
    /// [`SeqCause::OutsideOuterRegion`]; computed from the certified parameters and their proven
    /// bounds, never from an iterate).
    pub on_trust_boundary: bool,
    /// The loop met its stop rule; the run then failed certification or the region check.
    /// [`solve_multi`] treats such a start as disagreeing.
    pub converged: bool,
}

impl fmt::Display for SolverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "seq: {} after {} iterations (radius {:e}, {} active rows",
            self.cause.code(),
            self.iterations,
            self.radius,
            self.active_set.len()
        )?;
        if self.on_trust_boundary {
            write!(f, ", on the outer trust boundary")?;
        }
        write!(f, ")")?;
        match &self.cause {
            SeqCause::InvalidInput { field } => write!(f, ": {field}"),
            SeqCause::Callback(e) | SeqCause::Cert(e) => write!(f, ": {e}"),
            SeqCause::Numeric(e) => write!(f, ": {e}"),
            SeqCause::Conic(e) => write!(f, ": {e}"),
            SeqCause::IterationLimit
            | SeqCause::SubproblemInfeasible
            | SeqCause::StepBoundCollapsed
            | SeqCause::OutsideOuterRegion => Ok(()),
        }
    }
}

impl core::error::Error for SolverError {}

/// Diagnostics of one iteration. Never part of a digest or a value of record.
#[derive(Debug, Clone, PartialEq)]
pub struct IterSummary {
    /// Iteration number, from 1.
    pub iteration: u32,
    /// Radius the subproblem was solved with.
    pub radius: f64,
    /// `f(p) - m(dp)`.
    pub predicted: f64,
    /// `f(p) - f(p + dp)` (`None` for a null step).
    pub actual: Option<f64>,
    /// `actual / predicted` (`None` for a null step or when `predicted <= 0`).
    pub rho: Option<f64>,
    /// `max_j |dp_j| / scale_j` of the proposed step.
    pub step_norm: f64,
    /// The step bound was active.
    pub bound_active: bool,
    /// A null step (see the module docs).
    pub null_step: bool,
    /// The step was accepted.
    pub accepted: bool,
    /// Size of the strongly active set.
    pub active_rows: usize,
    /// Consecutive moving iterations (point or radius changed) with an unchanged active set,
    /// after this one.
    pub stable: u32,
}

/// A successful run: the certified result and diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct SeqOutcome {
    /// The certified result (the only value of record).
    pub certified: Certified,
    /// Iterations performed (diagnostic).
    pub iterations: u32,
    /// The certified point's proven enclosure, widened by `boundary_tol_rel * scale_j`, reaches
    /// the outer region's boundary (REQ-004), so the caller can raise its own typed error.
    /// Computed from the certified parameters only, so every start that certifies the same
    /// point gets the same flag.
    pub on_trust_boundary: bool,
    /// Per-iteration diagnostics; never enter a digest.
    pub history: Vec<IterSummary>,
}

/// A [`solve_multi`] run that produced no value.
#[derive(Debug, Clone, PartialEq)]
pub enum MultiError {
    /// The multi-start run failed (every start failed, or the start spec was rejected).
    Start(MultiStartError<SolverError>),
    /// Setting `local_optimum_only` on the selected certificate failed (a defect; fail closed).
    Flag(CertError),
}

impl fmt::Display for MultiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MultiError::Start(e) => write!(f, "seq: {e}"),
            MultiError::Flag(e) => write!(f, "seq: local_optimum_only could not be set: {e}"),
        }
    }
}

impl core::error::Error for MultiError {}

/// The mutable state of a run, so that every error can carry the last diagnostics.
struct State {
    active_set: Vec<RowLabel>,
    radius: f64,
    iterations: u32,
}

impl State {
    fn fail(&self, cause: SeqCause) -> SolverError {
        SolverError {
            cause,
            active_set: self.active_set.clone(),
            radius: self.radius,
            iterations: self.iterations,
            on_trust_boundary: false,
            converged: false,
        }
    }
}

/// The checked inputs of a run.
struct Checked {
    scales: Vec<f64>,
    data_scale: f64,
    region: Option<Vec<(f64, f64)>>,
    labels: Vec<RowLabel>,
    labels_sorted: bool,
    first_dup_label: Option<RowLabel>,
}

/// The last subproblem of a converged run: the local problem and its solution without the
/// step-bound rows, and the final point.
struct Final {
    local: ConicProblem,
    solution: ConicSolution,
    p: Vec<f64>,
}

/// Optional per-parameter outer trust-region bounds `(lo, hi)`.
type OuterRegion = Option<Vec<(f64, f64)>>;

/// Reusable multi-start session for a fixed `(problem, cfg)` pair.
///
/// Validates problem-level invariants (`cfg`, `scales`, `outer_region`, `data_scale`,
/// `row_labels`) once and caches per-active-set certification outcomes across starts of the same
/// problem. Because certification depends strictly on `(problem, set, kind, cfg)` and never on
/// solver iterates (`REQ-KRN.SOLV.CERT.CT-003`), every call to [`SeqSession::solve`] produces
/// bit-identical results and errors to [`solve`].
pub struct SeqSession<'a, P: LinearisableProblem + ?Sized> {
    problem: &'a P,
    cfg: SeqConfig,
    /// Pre-validated `(n_params, scales)` or the first problem/config error.
    head: Result<(usize, Vec<f64>), SeqCause>,
    /// Lazily validated `outer_region` populated on the first finite `n`-length start.
    region: Option<Result<OuterRegion, SeqCause>>,
    /// Lazily validated `Checked` populated on the first in-region start.
    checked: Option<Result<Checked, SeqCause>>,
    /// Per-candidate-set certification cache across starts of this problem.
    cert_cache: CertCache,
}

impl<'a, P: LinearisableProblem + ?Sized> SeqSession<'a, P> {
    /// Creates a multi-start session for `problem` and `cfg`.
    pub fn new(problem: &'a P, cfg: &SeqConfig) -> SeqSession<'a, P> {
        let head = check_head(problem, cfg);
        SeqSession { problem, cfg: *cfg, head, region: None, checked: None, cert_cache: CertCache::default() }
    }

    /// Runs the pinned sequential linearisation procedure from `start`, reusing pre-checked
    /// problem invariants and cached active-set certificates.
    pub fn solve(&mut self, start: &[f64]) -> Result<SeqOutcome, SolverError> {
        let st = State { active_set: Vec::new(), radius: self.cfg.radius_0, iterations: 0 };
        let (n, scales_ref) = match &self.head {
            Ok((n, s)) => (*n, s),
            Err(c) => return Err(st.fail(c.clone())),
        };
        if start.len() != n || !start.iter().all(|v| v.is_finite()) {
            return Err(st.fail(invalid("start")));
        }
        if self.region.is_none() {
            self.region = Some(check_region(self.problem, n));
        }
        let region_ref = match self.region.as_ref() {
            Some(Ok(r)) => r,
            Some(Err(c)) => return Err(st.fail(c.clone())),
            None => return Err(st.fail(invalid("outer_region"))),
        };
        if let Some(r) = region_ref {
            if !r.iter().zip(start).all(|((lo, hi), x)| lo <= x && x <= hi) {
                return Err(st.fail(invalid("start")));
            }
        }
        if self.checked.is_none() {
            self.checked = Some(check_tail(self.problem, scales_ref.clone(), region_ref.clone()));
        }
        let checked = match self.checked.as_ref() {
            Some(Ok(c)) => c,
            Some(Err(c)) => return Err(st.fail(c.clone())),
            None => return Err(st.fail(invalid("start"))),
        };
        solve_with_checked(self.problem, start, &self.cfg, checked, Some(&mut self.cert_cache))
    }
}

fn check_head<P: LinearisableProblem + ?Sized>(problem: &P, cfg: &SeqConfig) -> Result<(usize, Vec<f64>), SeqCause> {
    cfg.check()?;
    let n = problem.n_params();
    if n == 0 {
        return Err(invalid("n_params"));
    }
    let scales = problem.scales();
    if scales.len() != n || !scales.iter().all(|s| s.is_finite() && *s > 0.0) {
        return Err(invalid("scales"));
    }
    Ok((n, scales))
}

fn check_region<P: LinearisableProblem + ?Sized>(problem: &P, n: usize) -> Result<OuterRegion, SeqCause> {
    let region = problem.outer_region();
    if let Some(r) = &region {
        if r.len() != n || !r.iter().all(|(lo, hi)| !lo.is_nan() && !hi.is_nan() && lo <= hi) {
            return Err(invalid("outer_region"));
        }
    }
    Ok(region)
}

fn check_tail<P: LinearisableProblem + ?Sized>(
    problem: &P,
    scales: Vec<f64>,
    region: OuterRegion,
) -> Result<Checked, SeqCause> {
    let data_scale = problem.data_scale().map_err(SeqCause::Callback)?;
    if !(data_scale.is_finite() && data_scale > 0.0) {
        return Err(invalid("data_scale"));
    }
    let labels = problem.row_labels();
    let (labels_sorted, first_dup_label) = check_labels_sorted_and_unique(&labels);
    Ok(Checked { scales, data_scale, region, labels, labels_sorted, first_dup_label })
}

fn solve_with_checked<P: LinearisableProblem + ?Sized>(
    problem: &P,
    start: &[f64],
    cfg: &SeqConfig,
    checked: &Checked,
    mut cache: Option<&mut CertCache>,
) -> Result<SeqOutcome, SolverError> {
    let mut st = State { active_set: Vec::new(), radius: cfg.radius_0, iterations: 0 };
    let mut history = Vec::with_capacity(8);
    let region = checked.region.as_deref();
    let mut fin = iterate(problem, start, cfg, checked, region, &mut st, &mut history)?;
    let mut result = certify_with_labels(
        problem,
        &fin.local,
        &fin.solution,
        cfg.kind,
        &cfg.cert,
        &checked.labels,
        checked.data_scale,
        cache.as_deref_mut(),
    );
    if let (Err(_), Some(r)) = (&result, region) {
        if near_boundary(&fin.p, &checked.scales, r, cfg.boundary_tol_rel) {
            // Phase 2: the outer region stopped the iterates short of a KKT point. Continue
            // without it, so the certified point (not the iterate) decides the boundary flag.
            // Any error from here on follows a converged run that stopped on the boundary.
            let flagged = |e: SolverError| SolverError { on_trust_boundary: true, converged: true, ..e };
            fin = iterate(problem, &fin.p, cfg, checked, None, &mut st, &mut history).map_err(flagged)?;
            result = certify_with_labels(
                problem,
                &fin.local,
                &fin.solution,
                cfg.kind,
                &cfg.cert,
                &checked.labels,
                checked.data_scale,
                cache,
            );
            if let Err(e) = result {
                return Err(flagged(st.fail(SeqCause::Cert(e))));
            }
        }
    }
    let certified = result.map_err(|e| SolverError { converged: true, ..st.fail(SeqCause::Cert(e)) })?;
    let (on_trust_boundary, outside) = match region {
        Some(r) => certified_boundary(
            certified.params(),
            certified.certificate().param_bounds(),
            &checked.scales,
            r,
            cfg.boundary_tol_rel,
        ),
        None => (false, false),
    };
    if outside {
        return Err(SolverError { on_trust_boundary: true, converged: true, ..st.fail(SeqCause::OutsideOuterRegion) });
    }
    Ok(SeqOutcome { certified, iterations: st.iterations, on_trust_boundary, history })
}

/// Runs the driver from `start` (see the module docs for the pinned procedure) and returns the
/// certified result only.
///
/// # Errors
///
/// [`SolverError`] with the cause, the last active set and diagnostics, and no value.
pub fn solve<P: LinearisableProblem + ?Sized>(
    problem: &P,
    start: &[f64],
    cfg: &SeqConfig,
) -> Result<SeqOutcome, SolverError> {
    let st = State { active_set: Vec::new(), radius: cfg.radius_0, iterations: 0 };
    let checked = check_inputs(problem, start, cfg).map_err(|c| st.fail(c))?;
    solve_with_checked(problem, start, cfg, &checked, None)
}

/// Runs [`solve`] from every start of `spec` in index order through [`mstart::run`]
/// (REQ-009). Starts are compared by their **certified** value and parameters; the selected
/// start's certificate gets `local_optimum_only` when the certified results disagree within
/// `spec.tolerances`, **or** when any start converged (met the stop rule) but then failed
/// certification or left the outer region: such a start found a different point that the run
/// cannot vouch for, so it is never counted as agreeing. [`MultiStartOutcome::agreement`] keeps
/// mstart's meaning (agreement of the certified results); [`MultiStartOutcome::local_optimum_only`]
/// is the flag set on the certificate.
///
/// # Errors
///
/// [`MultiError::Start`] when the spec is rejected or every start fails (with each start's
/// [`SolverError`]), [`MultiError::Flag`] if the flag cannot be set.
pub fn solve_multi<P: LinearisableProblem + ?Sized>(
    problem: &P,
    spec: &StartSpec,
    cfg: &SeqConfig,
) -> Result<MultiStartOutcome<SeqOutcome, SolverError>, MultiError> {
    let mut session = SeqSession::new(problem, cfg);
    let mut out = mstart::run(spec, |start| {
        let outcome = session.solve(start)?;
        let value = outcome.certified.value();
        let params = outcome.certified.params().to_vec();
        Ok((outcome, value, params))
    })
    .map_err(MultiError::Start)?;
    let converged_but_failed =
        out.per_start.iter().any(|s| matches!(s, StartSummary::Failed(StartError::Solver(e)) if e.converged));
    if converged_but_failed {
        out.local_optimum_only = true;
    }
    if out.local_optimum_only {
        out.best.certified.set_local_optimum_only().map_err(MultiError::Flag)?;
    }
    Ok(out)
}

fn invalid(field: &'static str) -> SeqCause {
    SeqCause::InvalidInput { field }
}

/// Step 1 of the procedure: input checks.
fn check_inputs<P: LinearisableProblem + ?Sized>(
    problem: &P,
    start: &[f64],
    cfg: &SeqConfig,
) -> Result<Checked, SeqCause> {
    cfg.check()?;
    let n = problem.n_params();
    if n == 0 {
        return Err(invalid("n_params"));
    }
    let scales = problem.scales();
    if scales.len() != n || !scales.iter().all(|s| s.is_finite() && *s > 0.0) {
        return Err(invalid("scales"));
    }
    if start.len() != n || !start.iter().all(|v| v.is_finite()) {
        return Err(invalid("start"));
    }
    let region = problem.outer_region();
    if let Some(r) = &region {
        if r.len() != n || !r.iter().all(|(lo, hi)| !lo.is_nan() && !hi.is_nan() && lo <= hi) {
            return Err(invalid("outer_region"));
        }
        if !r.iter().zip(start).all(|((lo, hi), x)| lo <= x && x <= hi) {
            return Err(invalid("start"));
        }
    }
    let data_scale = problem.data_scale().map_err(SeqCause::Callback)?;
    if !(data_scale.is_finite() && data_scale > 0.0) {
        return Err(invalid("data_scale"));
    }
    let labels = problem.row_labels();
    let (labels_sorted, first_dup_label) = check_labels_sorted_and_unique(&labels);
    Ok(Checked { scales, data_scale, region, labels, labels_sorted, first_dup_label })
}

fn objective_at<P: LinearisableProblem + ?Sized>(problem: &P, p: &[f64]) -> Result<f64, SeqCause> {
    let f = problem.objective(p).map_err(SeqCause::Callback)?;
    fid_num::check_finite("seq.objective", f).map_err(SeqCause::Numeric)
}

/// Stack-or-heap scratch buffer for `n`-length `f64` vectors in `iterate`.
enum SmallBuf {
    Stack([f64; crate::seq_lp::MAX_N], usize),
    Heap(Vec<f64>),
}

impl SmallBuf {
    fn zeros(n: usize) -> SmallBuf {
        if n <= crate::seq_lp::MAX_N {
            SmallBuf::Stack([0.0_f64; crate::seq_lp::MAX_N], n)
        } else {
            SmallBuf::Heap(vec![0.0_f64; n])
        }
    }

    fn from_slice(src: &[f64]) -> SmallBuf {
        let n = src.len();
        if n <= crate::seq_lp::MAX_N {
            let mut arr = [0.0_f64; crate::seq_lp::MAX_N];
            if let Some(dst) = arr.get_mut(..n) {
                dst.copy_from_slice(src);
            }
            SmallBuf::Stack(arr, n)
        } else {
            SmallBuf::Heap(src.to_vec())
        }
    }

    #[inline]
    fn as_slice(&self) -> &[f64] {
        match self {
            SmallBuf::Stack(arr, n) => arr.get(..*n).unwrap_or(&[]),
            SmallBuf::Heap(v) => v.as_slice(),
        }
    }

    #[inline]
    fn as_mut_slice(&mut self) -> &mut [f64] {
        match self {
            SmallBuf::Stack(arr, n) => arr.get_mut(..*n).unwrap_or(&mut []),
            SmallBuf::Heap(v) => v.as_mut_slice(),
        }
    }

    fn into_vec(self) -> Vec<f64> {
        match self {
            SmallBuf::Stack(arr, n) => arr.get(..n).unwrap_or(&[]).to_vec(),
            SmallBuf::Heap(v) => v,
        }
    }
}

/// Steps 2 to 7: the loop from `start` with the iterates confined to `region`, at most
/// `max_iter` iterations. Returns the last subproblem of a converged run. The iteration count
/// in `st` goes on across calls.
fn iterate<P: LinearisableProblem + ?Sized>(
    problem: &P,
    start: &[f64],
    cfg: &SeqConfig,
    checked: &Checked,
    region: Option<&[(f64, f64)]>,
    st: &mut State,
    history: &mut Vec<IterSummary>,
) -> Result<Final, SolverError> {
    let scales = &checked.scales;
    let n = scales.len();
    let mut p = SmallBuf::from_slice(start);
    let mut f_p = objective_at(problem, p.as_slice()).map_err(|c| st.fail(c))?;
    let mut last_moving: Option<Vec<RowLabel>> = None;
    let mut stable: u32 = 0;
    // Stack-allocated scratch vectors for small `n` (zero per-solve heap allocations).
    let mut bounds = SmallBuf::zeros(n);
    let mut lower = SmallBuf::zeros(n);
    let mut upper = SmallBuf::zeros(n);
    let mut p_new = SmallBuf::zeros(n);
    // When a linear subproblem's proven global optimum `dp*` has zero box multipliers
    // (`box_free == true`) and `p` does not move (only `radius` shrinks), `(dp*, y*, s*)` remains
    // a proven global KKT optimum of the shrunken-box LP whenever `lo_new <= dp* <= hi_new`, and
    // `st.active_set` already holds its exact strongly-active set.
    let mut cached_box_free: Option<(ConicProblem, f64, ConicSolution, f64, f64)> = None;
    let is_linear = problem.is_linear();
    let mut warm_basis: Option<[usize; crate::seq_lp::MAX_N]> = None;
    // Each call (phase) has its own budget of `max_iter` iterations; `st.iterations` counts on.
    for _ in 0..cfg.max_iter {
        if st.radius < cfg.radius_min {
            return Err(st.fail(SeqCause::StepBoundCollapsed));
        }
        let radius = st.radius;
        for (dst, &s) in bounds.as_mut_slice().iter_mut().zip(scales) {
            *dst = radius * s;
        }
        step_box_into(p.as_slice(), bounds.as_slice(), region, lower.as_mut_slice(), upper.as_mut_slice())
            .map_err(|c| st.fail(c))?;
        let reused = if let Some((c_local, c_m0, c_sol, c_qdp, c_step_norm)) = cached_box_free.take() {
            let inside = c_sol
                .x
                .iter()
                .zip(lower.as_slice().iter().zip(upper.as_slice()))
                .all(|(&d, (&lo, &hi))| d >= lo && d <= hi);
            if inside {
                st.iterations += 1;
                Some((c_local, c_m0, c_sol, true, Some((c_qdp, c_step_norm))))
            } else {
                None
            }
        } else {
            None
        };
        let (local, m0, stripped, box_free, cached_metrics) = match reused {
            Some(v) => v,
            None => {
                let (local, m0) = problem.local_problem(p.as_slice()).map_err(|e| st.fail(SeqCause::Callback(e)))?;
                if local.n() != n || local.p().is_some() {
                    return Err(st.fail(invalid("local_problem")));
                }
                fid_num::check_finite("seq.model0", m0).map_err(|e| st.fail(SeqCause::Numeric(e)))?;
                let fast = if is_linear
                    && !local.has_soc()
                    && n <= crate::seq_lp::MAX_N
                    && local.m() <= crate::seq_lp::MAX_M
                {
                    crate::seq_lp::solve_boxed_lp_warm(&local, lower.as_slice(), upper.as_slice(), warm_basis.as_ref())
                } else {
                    None
                };
                let (stripped, box_free) = match fast {
                    Some((sol, bf, basis)) => {
                        warm_basis = Some(basis);
                        st.iterations += 1;
                        (sol, bf)
                    }
                    None => {
                        warm_basis = None;
                        let full = append_box(&local, lower.as_slice(), upper.as_slice()).map_err(|c| st.fail(c))?;
                        let solved = if full.has_soc() { solve_socp(&full) } else { solve_lp(&full) };
                        let sol = solved.map_err(|e| st.fail(conic_cause(e)))?;
                        st.iterations += 1;
                        (strip(&local, &sol).map_err(|c| st.fail(c))?, false)
                    }
                };
                st.active_set = strongly_active(
                    problem,
                    &local,
                    &stripped,
                    &checked.labels,
                    checked.labels_sorted,
                    checked.first_dup_label,
                    &cfg.thresholds,
                )
                .map_err(|c| st.fail(c))?;
                (local, m0, stripped, box_free, None)
            }
        };

        let dp = &stripped.x;
        let num = |e: NumError| SeqCause::Numeric(e);
        let (qdp, step_norm) = match cached_metrics {
            Some(v) => v,
            None => (
                red::dot(local.q(), dp).map_err(|e| st.fail(num(e)))?,
                scaled_norm(dp, scales).map_err(|e| st.fail(num(e)))?,
            ),
        };
        let predicted = f_p - (m0 + qdp);
        let bound_active = dp.iter().zip(bounds.as_slice()).any(|(d, b)| d.abs() >= BOUND_ACTIVE_FRAC * b);
        let floor = DECREASE_FLOOR_REL * checked.data_scale;
        let dec_tol = cfg.decrease_tol_rel * total_max(f_p.abs(), floor).map_err(|e| st.fail(num(e)))?;
        let null_step = !bound_active && predicted.abs() <= dec_tol;
        let (mut actual, mut rho, mut accepted) = (None, None, false);
        let mut summary = IterSummary {
            iteration: st.iterations,
            radius,
            predicted,
            actual,
            rho,
            step_norm,
            bound_active,
            null_step,
            accepted,
            active_rows: st.active_set.len(),
            stable,
        };
        if null_step {
            // The step is not taken. Success only when this subproblem's set equals the last
            // moving iteration's set and that set was stable over enough moving iterations.
            if last_moving.as_ref() == Some(&st.active_set) && stable >= cfg.stable_iters {
                history.push(summary);
                return Ok(Final { local, solution: stripped, p: p.into_vec() });
            }
            // Not yet stable: shrink the radius so the next subproblem differs (this makes the
            // iteration a moving one; a repeat of the same subproblem would add no evidence).
            st.radius = radius / SHRINK_DIVISOR;
        } else {
            advance_into(p.as_slice(), dp, region, p_new.as_mut_slice()).map_err(|c| st.fail(c))?;
            let f_new = objective_at(problem, p_new.as_slice()).map_err(|c| st.fail(c))?;
            let act = f_p - f_new;
            actual = Some(act);
            rho = if predicted > 0.0 { Some(act / predicted) } else { None };
            accepted = rho.is_some_and(|r| r > RHO_ACCEPT);
            st.radius = match rho {
                Some(r) if r >= RHO_SHRINK => {
                    if r > RHO_EXPAND && bound_active {
                        total_min(EXPAND_FACTOR * radius, cfg.radius_max).map_err(|e| st.fail(num(e)))?
                    } else {
                        radius
                    }
                }
                _ => radius / SHRINK_DIVISOR,
            };
            if accepted {
                p.as_mut_slice().copy_from_slice(p_new.as_slice());
                f_p = f_new;
            }
        }
        // Every iteration that gets here changed the point or the radius (a moving iteration).
        let same_set = last_moving.as_ref() == Some(&st.active_set);
        stable = if same_set { stable.saturating_add(1) } else { 0 };
        if !same_set {
            last_moving = Some(st.active_set.clone());
        }
        summary.actual = actual;
        summary.rho = rho;
        summary.accepted = accepted;
        summary.stable = stable;
        history.push(summary);
        let p_norm = scaled_norm(p.as_slice(), scales).map_err(|e| st.fail(num(e)))?;
        let step_tol = cfg.step_tol_rel * (1.0 + p_norm);
        if accepted && !bound_active && stable >= cfg.stable_iters && step_norm <= step_tol {
            return Ok(Final { local, solution: stripped, p: p.into_vec() });
        }
        if !accepted && box_free {
            cached_box_free = Some((local, m0, stripped, qdp, step_norm));
        }
    }
    Err(st.fail(SeqCause::IterationLimit))
}

fn conic_cause(e: ConicError) -> SeqCause {
    match e {
        ConicError::Solver(s)
            if matches!(s.cause, ConicCause::PrimalInfeasible | ConicCause::AlmostPrimalInfeasible) =>
        {
            SeqCause::SubproblemInfeasible
        }
        e => SeqCause::Conic(e),
    }
}

/// `max_j |x_j| / scale_j` (in total order; every value finite).
fn scaled_norm(x: &[f64], scales: &[f64]) -> Result<f64, NumError> {
    x.iter().zip(scales).try_fold(0.0_f64, |acc, (v, s)| total_max(acc, v.abs() / s))
}

/// Writes the step box of step 3: `[max(-t_j, lo_j - p_j), min(t_j, hi_j - p_j)]` into
/// pre-sized `lower` and `upper`.
fn step_box_into(
    p: &[f64],
    bounds: &[f64],
    region: Option<&[(f64, f64)]>,
    lower: &mut [f64],
    upper: &mut [f64],
) -> Result<(), SeqCause> {
    for (j, ((&x, &t), (lo_dst, hi_dst))) in
        p.iter().zip(bounds).zip(lower.iter_mut().zip(upper.iter_mut())).enumerate()
    {
        if !t.is_finite() {
            return Err(invalid("radius"));
        }
        let (mut lo, mut hi) = (-t, t);
        if let Some(&(rlo, rhi)) = region.and_then(|r| r.get(j)) {
            lo = total_max(lo, rlo - x).map_err(SeqCause::Numeric)?;
            hi = total_min(hi, rhi - x).map_err(SeqCause::Numeric)?;
        }
        if lo > hi {
            return Err(SeqCause::SubproblemInfeasible);
        }
        *lo_dst = lo;
        *hi_dst = hi;
    }
    Ok(())
}

/// The step box of step 3: `[max(-t_j, lo_j - p_j), min(t_j, hi_j - p_j)]`.
#[cfg(test)]
fn step_box(p: &[f64], bounds: &[f64], region: Option<&[(f64, f64)]>) -> Result<(Vec<f64>, Vec<f64>), SeqCause> {
    let mut lower = vec![0.0_f64; p.len()];
    let mut upper = vec![0.0_f64; p.len()];
    step_box_into(p, bounds, region, &mut lower, &mut upper)?;
    Ok((lower, upper))
}

/// Writes `p + dp`, clamped into the outer region, every value finite, into `out`.
fn advance_into(p: &[f64], dp: &[f64], region: Option<&[(f64, f64)]>, out: &mut [f64]) -> Result<(), SeqCause> {
    for (j, ((&x, &d), dst)) in p.iter().zip(dp).zip(out.iter_mut()).enumerate() {
        let mut y = x + d;
        if let Some(&(lo, hi)) = region.and_then(|r| r.get(j)) {
            if y < lo {
                y = lo;
            }
            if y > hi {
                y = hi;
            }
        }
        *dst = fid_num::check_finite("seq.point", y).map_err(SeqCause::Numeric)?;
    }
    Ok(())
}

/// The local problem with the step-bound rows appended (step 3): rows `m + 2 j` (`dp_j <=
/// upper_j`) and `m + 2 j + 1` (`-dp_j <= -lower_j`), one nonnegative cone of `2 n` rows.
fn append_box(local: &ConicProblem, lower: &[f64], upper: &[f64]) -> Result<ConicProblem, SeqCause> {
    let a = local.a();
    let (m, n) = (a.nrows, a.ncols);
    let mut colptr = Vec::with_capacity(n + 1);
    let mut rowval = Vec::with_capacity(a.nnz() + 2 * n);
    let mut nzval = Vec::with_capacity(a.nnz() + 2 * n);
    colptr.push(0);
    for j in 0..n {
        let (Some(&lo), Some(&hi)) = (a.colptr.get(j), a.colptr.get(j + 1)) else {
            return Err(invalid("local_problem"));
        };
        let (Some(rows), Some(vals)) = (a.rowval.get(lo..hi), a.nzval.get(lo..hi)) else {
            return Err(invalid("local_problem"));
        };
        rowval.extend_from_slice(rows);
        nzval.extend_from_slice(vals);
        rowval.extend([m + 2 * j, m + 2 * j + 1]);
        nzval.extend([1.0, -1.0]);
        colptr.push(rowval.len());
    }
    let mut b = local.b().to_vec();
    for (lo, hi) in lower.iter().zip(upper) {
        b.extend([*hi, -*lo]);
    }
    let mut cones = local.cones().to_vec();
    cones.push(Cone::Nonneg(2 * n));
    ConicProblemBuilder::new(local.q().to_vec(), Csc::new(m + 2 * n, n, colptr, rowval, nzval), b, cones)
        .build()
        .map_err(SeqCause::Conic)
}

/// The solution without the step-bound rows (REQ-006).
fn strip(local: &ConicProblem, sol: &ConicSolution) -> Result<ConicSolution, SeqCause> {
    let m = local.m();
    let (Some(y), Some(s)) = (sol.y.get(..m), sol.s.get(..m)) else {
        return Err(invalid("solution"));
    };
    Ok(ConicSolution {
        x: sol.x.clone(),
        y: y.to_vec(),
        s: s.to_vec(),
        objective: sol.objective,
        iterations: sol.iterations,
        residuals: sol.residuals,
    })
}

/// The strongly active rows of a stripped subproblem solution (step 5).
fn strongly_active<P: ActiveSetProblem + ?Sized>(
    problem: &P,
    local: &ConicProblem,
    solution: &ConicSolution,
    labels: &[RowLabel],
    labels_sorted: bool,
    first_dup_label: Option<RowLabel>,
    thresholds: &Thresholds,
) -> Result<Vec<RowLabel>, SeqCause> {
    strongly_active_only(local, solution, labels, labels_sorted, first_dup_label, problem.expected_active(), thresholds)
        .map_err(SeqCause::Cert)
}

/// Whether the iterate `p` lies within `tol * scale_j` of a finite end of the outer region (used
/// only to decide whether to continue without the region; never reported).
fn near_boundary(p: &[f64], scales: &[f64], region: &[(f64, f64)], tol: f64) -> bool {
    p.iter().zip(scales).zip(region).any(|((&x, &s), &(lo, hi))| {
        let near = tol * s;
        (lo.is_finite() && x - lo <= near) || (hi.is_finite() && hi - x <= near)
    })
}

/// The boundary flags of a **certified** point: `(on_trust_boundary, outside)`. `outside` when
/// some certified `p_j` lies beyond a finite end of the region; `on_trust_boundary` when the
/// proven enclosure `p_j +- param_bounds_j`, widened by `tol * scale_j`, reaches a finite end
/// (or the point is outside).
fn certified_boundary(p: &[f64], bounds: &[f64], scales: &[f64], region: &[(f64, f64)], tol: f64) -> (bool, bool) {
    let (mut touch, mut outside) = (false, false);
    for (((&x, &b), &s), &(lo, hi)) in p.iter().zip(bounds).zip(scales).zip(region) {
        let reach = b + tol * s;
        if (lo.is_finite() && x < lo) || (hi.is_finite() && x > hi) {
            outside = true;
        }
        if (lo.is_finite() && x - reach <= lo) || (hi.is_finite() && x + reach >= hi) {
            touch = true;
        }
    }
    (touch || outside, outside)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_box_intersects_the_outer_region() {
        let (lo, hi) = step_box(&[0.0, 1.0], &[0.5, 0.5], Some(&[(-0.25, 10.0), (0.0, 1.25)])).unwrap_or_default();
        assert_eq!(lo, vec![-0.25, -0.5]);
        assert_eq!(hi, vec![0.5, 0.25]);
        assert_eq!(step_box(&[0.0], &[f64::INFINITY], None), Err(invalid("radius")));
    }

    #[test]
    fn boundary_test_uses_finite_ends_only() {
        let inf = f64::INFINITY;
        assert!(near_boundary(&[1.0], &[1.0], &[(-inf, 1.0)], 0.0));
        assert!(!near_boundary(&[0.5], &[1.0], &[(-inf, inf)], 1e300));
        assert!(near_boundary(&[0.9], &[1.0], &[(0.0, 1.0)], 0.1));
        assert!(!near_boundary(&[0.5], &[1.0], &[(0.0, 1.0)], 0.1));
        let r = [(0.0, 1.0)];
        assert_eq!(certified_boundary(&[0.5], &[0.1], &[1.0], &r, 0.0), (false, false));
        assert_eq!(certified_boundary(&[0.95], &[0.1], &[1.0], &r, 0.0), (true, false));
        assert_eq!(certified_boundary(&[0.8], &[0.1], &[1.0], &r, 0.1), (true, false));
        assert_eq!(certified_boundary(&[1.5], &[0.0], &[1.0], &r, 0.0), (true, true));
        assert_eq!(certified_boundary(&[-0.5], &[0.0], &[1.0], &[(0.0, inf)], 0.0), (true, true));
    }

    #[test]
    fn config_checks() {
        let ok = SeqConfig::new(CertKind::Zone);
        assert_eq!(ok.check(), Ok(()));
        let field = |c: SeqConfig| match c.check() {
            Err(SeqCause::InvalidInput { field }) => field,
            _ => "ok",
        };
        assert_eq!(field(SeqConfig { max_iter: 0, ..ok }), "max_iter");
        assert_eq!(field(SeqConfig { stable_iters: 0, ..ok }), "stable_iters");
        assert_eq!(field(SeqConfig { step_tol_rel: f64::NAN, ..ok }), "step_tol_rel");
        assert_eq!(field(SeqConfig { decrease_tol_rel: -1.0, ..ok }), "decrease_tol_rel");
        assert_eq!(field(SeqConfig { boundary_tol_rel: f64::INFINITY, ..ok }), "boundary_tol_rel");
        assert_eq!(field(SeqConfig { radius_0: 0.0, ..ok }), "radius_0");
        assert_eq!(field(SeqConfig { radius_min: -1.0, ..ok }), "radius_min");
        assert_eq!(field(SeqConfig { radius_max: 0.5, ..ok }), "radius_max");
        assert_eq!(field(SeqConfig { radius_min: 2.0, ..ok }), "ok");
    }
}
