//! Stopping criteria and non-convergence handling of iterative best-fits (spec node
//! `ALN.BFIT.STOP`, REQ-ALN.BFIT.STOP-001 to -006, parent REQ-ALN.BFIT-005, -007).
//!
//! One rule set for every iterative best-fit (ICP, feature best-fit): [`StopCriteria`] holds
//! the user-settable criteria and their documented defaults, a [`StopMonitor`] is fed one
//! iteration at a time and answers with a [`Verdict`] naming the rule that fired, and
//! [`StopMonitor::outcome`] maps a terminal verdict to the alignment status the caller
//! records. A run the monitor stopped (`stopped(max_iterations)` or `stopped(diverged)`)
//! always maps to `not_converged` with the lowest-objective pose seen; nothing here can turn
//! a stopped run into one that looks converged.
//!
//! # Criteria (REQ-001, REQ-005)
//!
//! | Name | Unit | Default | Valid values |
//! |---|---|---|---|
//! | `max_iterations` | 1 | 100 | integer `1..=100_000` |
//! | `translation_tol` | m | 1e-9 | finite, `>= 0` |
//! | `rotation_tol` | rad | 1e-9 | finite, `>= 0` |
//! | `objective_rel_tol` | 1 | 1e-12 | finite, `>= 0` |
//! | `divergence_window` | 1 | 5 | integer `1..=100_000` |
//!
//! [`StopCriteria::validate`] checks the fields in that order and fails on the first bad one
//! with `invalid_stop_criteria` naming it. `-0.0` counts as zero. Beyond the spec's "negative
//! or NaN", an infinite tolerance is refused (it would declare every run converged at its
//! first iteration) and so is a `divergence_window` of 0 (it would stop every run at once).
//! [`StopCriteria::from_settings`] applies user settings given by these names on top of the
//! defaults, in input order, refusing an unknown name (`unknown_stop_criterion`), a name given
//! twice (`duplicate_stop_criterion`) and a non-integral value for an integer criterion
//! (`invalid_stop_criteria`). [`STOP_CRITERIA_DECL`] is the registry-manifest `convergence`
//! declaration of the five criteria (REQ-006).
//!
//! # Monitor (REQ-002, REQ-003)
//!
//! [`StopMonitor::new`] takes the criteria (validated, then `-0.0` tolerances stored as
//! `+0.0`, so that a zero tolerance accepts a zero change) and the objective `f_0` of the start pose
//! (iteration 0). [`StopMonitor::update`] takes iteration `k` (exactly one more than the last,
//! starting at 1, else `stop_bad_iteration`), the translation increment `dt` (m), the rotation
//! increment `dr` (rad) and the objective `f_k`, and:
//!
//! 1. refuses after a terminal verdict (`stop_monitor_finished`);
//! 2. refuses a NaN in `dt`, `dr` or the objective, in that order, with `nan_in_iteration`
//!    naming the input; then an infinite value or a negative increment with
//!    `invalid_iteration_value` naming it. A refused update leaves the monitor unchanged.
//!    `-0.0` is read as `+0.0`;
//! 3. computes the relative objective change `rel = |f_k - f_{k-1}| / max(|f_{k-1}|, 1e-300)`
//!    (IEEE 754 subtraction and division, no FMA; an overflow to `+inf` is a large change);
//!    counts the run of consecutive iterations with `rel <= objective_rel_tol` and the run of
//!    consecutive iterations with `f_k > f_{k-1}` (a strict rise; iteration 1 compares with
//!    `f_0`);
//! 4. keeps the best pose: the iteration with the lowest objective, `f_0` included (a tie keeps
//!    the earlier iteration);
//! 5. returns the first verdict that applies, in this order:
//!    - `stopped(diverged)` when the rise run has reached `divergence_window`;
//!    - `converged(increment)` when `dt <= translation_tol` and `dr <= rotation_tol`, the estimated
//!      [`Rest`] of both, for which the caller is asked, is within these too
//!      ([`StopMonitor::update_with`]);
//!    - `stopped(stalled)` when the small-change run has reached 2, there is no estimate and neither kind of
//!      step has become shorter over the last four, or when only rounding is left and the tolerances are below it;
//!    - `stopped(max_iterations)` when `k == max_iterations`;
//!    - `continue` otherwise.
//!
//! # What is left (REQ-007, D-092)
//!
//! A small last step does not mean that the pose is near the one the run is heading for. When every step
//! shrinks by the factor `q`, a last step `s` leaves `s q / (1 - q)`, which is 32 s for `q` = 0.97. So a run
//! is `ok` only when that is small. `q` is the largest of the last three ratios of successive steps, and the
//! result is doubled ([`REST_SAFETY`]), which covers a `q` that still rises half way to 1. There is no
//! estimate, and so no `ok`, with fewer than two ratios (one is enough when the step is rounding), when a
//! ratio is 1 or more, and when the newest is above an earlier one by more than `(1 - q) / 2`. Steps below
//! [`STEP_ROUNDING`] times the coordinates are taken for rounding; two of these in a row leave
//! `2 s / (1 - q)`, s the longer one, and no estimate is below twice an eighth of that rounding.
//!
//! Steps can hide a slow part of the motion behind faster ones for as long as these last. So a fit is asked for the
//! step of Newton from the pose just reached before it ends, and also when its steps shrink by less than half
//! ([`Next::Whole`], REQ-010). It has the curvature in it and is the whole way when the fit is near. Twice that step
//! is the estimate then, and the ratios do not count.
//! A caller that is not sure of its curvature takes that step first ([`Next::Checked`]): the step of Newton after it is
//! far shorter if the curvature is right, and by how much says what is left (REQ-012).
//! A caller that has no such step can show its next one ([`Next::Part`]): its ratio to the last step counts as the
//! newest one, and the estimate contains twice that step and what the steps after it would add.
//! It is still an estimate and no proven bound.
//!
//! All comparisons are IEEE total order on finite values ([`f64::total_cmp`]); the maximum is
//! `fid_num::f::total_max`. There is no sum, so no reduction is involved. Divergence is
//! checked before convergence so that a run whose objective kept rising is never reported as
//! converged, even if its last step was small; convergence is checked before the iteration
//! limit, so a run that converges on its last allowed iteration is converged (REQ-003 "without
//! convergence").
//!
//! # Outcome (REQ-004)
//!
//! After a terminal verdict, [`StopMonitor::outcome`] gives a [`StopOutcome`]: for
//! `converged(..)` the status `ok` and the pose of the last iteration; for `stopped(..)` the
//! status `not_converged` and the pose of the best iteration (possibly 0, the start pose). The
//! caller keeps the poses: after each `update`, `best().0 == k` says the pose of iteration `k`
//! is the new best. [`StopOutcome::stopped_by`] is the [`StoppedBy`] of the convergence
//! history (ALN.QA.HIST), named by a declared criterion of [`STOP_CRITERIA_DECL`]:
//! `converged(translation_tol)` (the increment rule), `converged(objective_rel_tol)`,
//! `limit(max_iterations)`, `limit(objective_rel_tol)` (stalled) or `diverged(divergence_window)`. The increment rule uses both
//! increment tolerances and is recorded under `translation_tol` (maintainer decision on the
//! #570 review, so that every history name is a declared criterion name).
//!
//! D0: integer and IEEE comparison logic only, single-threaded, no hash containers.

use core::cmp::Ordering;
use core::fmt;

use crate::hist::{HistError, Outcome, StoppedBy};

/// Default `max_iterations` (REQ-001).
pub const DEFAULT_MAX_ITERATIONS: u64 = 100;
/// Default `translation_tol` in metres (REQ-001).
pub const DEFAULT_TRANSLATION_TOL: f64 = 1e-9;
/// Default `rotation_tol` in radians (REQ-001).
pub const DEFAULT_ROTATION_TOL: f64 = 1e-9;
/// Default `objective_rel_tol`, dimensionless (REQ-001).
pub const DEFAULT_OBJECTIVE_REL_TOL: f64 = 1e-12;
/// Default `divergence_window`, in iterations (REQ-001).
pub const DEFAULT_DIVERGENCE_WINDOW: u64 = 5;
/// The largest accepted `max_iterations` and `divergence_window` (REQ-005).
pub const MAX_STOP_ITERATIONS: u64 = 100_000;
/// The floor of the relative-change denominator `max(|f_{k-1}|, 1e-300)`.
pub const OBJECTIVE_DENOM_FLOOR: f64 = 1e-300;
/// How many consecutive small relative changes make `stopped(stalled)` (REQ-008).
pub const OBJECTIVE_RUN: u64 = 2;

/// One criterion of the registry-manifest `convergence` block (the shape `fid-xtask
/// convergence-check` reads: name, unit, default as a JSON decimal string, meaning).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CriterionDecl {
    /// The criterion name, also the key of [`StopCriteria::from_settings`].
    pub name: &'static str,
    /// The unit symbol (`1` for counts and ratios).
    pub unit: &'static str,
    /// The default as a JSON decimal number.
    pub default: &'static str,
    /// One sentence on what the criterion does.
    pub meaning: &'static str,
}

/// The `convergence` declaration every iterative best-fit command carries in its registry
/// manifest entry (REQ-006), in the order of [`StopCriteria`]'s fields.
pub const STOP_CRITERIA_DECL: [CriterionDecl; 5] = [
    CriterionDecl {
        name: "max_iterations",
        unit: "1",
        default: "100",
        meaning: "Stop with stopped(max_iterations) and status not_converged when this many iterations ran without convergence.",
    },
    CriterionDecl {
        name: "translation_tol",
        unit: "m",
        default: "1e-9",
        meaning: "Converged when the last shift and the estimated shift still to come are at or below this (and the rotation too).",
    },
    CriterionDecl {
        name: "rotation_tol",
        unit: "rad",
        default: "1e-9",
        meaning: "Converged when the last turn and the estimated turn still to come are at or below this (and the translation too).",
    },
    CriterionDecl {
        name: "objective_rel_tol",
        unit: "1",
        default: "1e-12",
        meaning: "Stop with not_converged when the objective changes by no more than this twice and the steps do not shrink.",
    },
    CriterionDecl {
        name: "divergence_window",
        unit: "1",
        default: "5",
        meaning: "Stop with stopped(diverged) and status not_converged when the objective rose on this many consecutive iterations.",
    },
];

/// Every error of this module. Errors are values; nothing here panics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopError {
    /// A criterion is negative, NaN, infinite, not an integer where one is needed, or out of
    /// range. Code `invalid_stop_criteria`.
    InvalidStopCriteria {
        /// The criterion name.
        field: &'static str,
    },
    /// A setting names no criterion. Code `unknown_stop_criterion`.
    UnknownCriterion,
    /// A setting names a criterion already set. Code `duplicate_stop_criterion`.
    DuplicateCriterion {
        /// The criterion name.
        field: &'static str,
    },
    /// A NaN input. Code `nan_in_iteration`.
    NanInIteration {
        /// The iteration (0 for the start objective).
        iteration: u64,
        /// `dt`, `dr` or `objective`.
        field: &'static str,
    },
    /// An infinite input or a negative increment. Code `invalid_iteration_value`.
    InvalidIterationValue {
        /// The iteration (0 for the start objective).
        iteration: u64,
        /// `dt`, `dr` or `objective`.
        field: &'static str,
    },
    /// An iteration number that is not the last one plus one. Code `stop_bad_iteration`.
    BadIteration {
        /// The iteration the monitor expected.
        expected: u64,
        /// The iteration it was given.
        found: u64,
    },
    /// An update after a terminal verdict. Code `stop_monitor_finished`.
    Finished,
}

impl StopError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            StopError::InvalidStopCriteria { .. } => "invalid_stop_criteria",
            StopError::UnknownCriterion => "unknown_stop_criterion",
            StopError::DuplicateCriterion { .. } => "duplicate_stop_criterion",
            StopError::NanInIteration { .. } => "nan_in_iteration",
            StopError::InvalidIterationValue { .. } => "invalid_iteration_value",
            StopError::BadIteration { .. } => "stop_bad_iteration",
            StopError::Finished => "stop_monitor_finished",
        }
    }

    /// The criterion or input the error names, if any.
    pub fn field(&self) -> Option<&'static str> {
        match self {
            StopError::InvalidStopCriteria { field }
            | StopError::DuplicateCriterion { field }
            | StopError::NanInIteration { field, .. }
            | StopError::InvalidIterationValue { field, .. } => Some(field),
            _ => None,
        }
    }
}

impl fmt::Display for StopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StopError::InvalidStopCriteria { field } | StopError::DuplicateCriterion { field } => {
                write!(f, "{}: {field}", self.code())
            }
            StopError::NanInIteration { iteration, field } | StopError::InvalidIterationValue { iteration, field } => {
                write!(f, "{}: {field} at iteration {iteration}", self.code())
            }
            StopError::BadIteration { expected, found } => {
                write!(f, "{}: expected {expected}, found {found}", self.code())
            }
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for StopError {}

/// The user-settable stopping criteria (REQ-001). Construct with [`StopCriteria::default`] or
/// [`StopCriteria::from_settings`]; [`StopMonitor::new`] validates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StopCriteria {
    /// Iterations allowed before `stopped(max_iterations)`.
    pub max_iterations: u64,
    /// Translation-increment tolerance (m).
    pub translation_tol: f64,
    /// Rotation-increment tolerance (rad).
    pub rotation_tol: f64,
    /// Relative objective-change tolerance.
    pub objective_rel_tol: f64,
    /// Consecutive rising iterations before `stopped(diverged)`.
    pub divergence_window: u64,
}

impl Default for StopCriteria {
    fn default() -> StopCriteria {
        StopCriteria {
            max_iterations: DEFAULT_MAX_ITERATIONS,
            translation_tol: DEFAULT_TRANSLATION_TOL,
            rotation_tol: DEFAULT_ROTATION_TOL,
            objective_rel_tol: DEFAULT_OBJECTIVE_REL_TOL,
            divergence_window: DEFAULT_DIVERGENCE_WINDOW,
        }
    }
}

/// Whether `x` is a usable tolerance: finite and not below zero (`-0.0` is zero).
fn tol_ok(x: f64) -> bool {
    x.is_finite() && plus_zero(x).total_cmp(&0.0) != Ordering::Less
}

/// Whether `n` is a usable iteration count.
fn count_ok(n: u64) -> bool {
    (1..=MAX_STOP_ITERATIONS).contains(&n)
}

/// `n` when `x` is an integer in `1..=MAX_STOP_ITERATIONS`.
fn count_from(x: f64) -> Option<u64> {
    if !x.is_finite()
        || x.total_cmp(&1.0) == Ordering::Less
        || x.total_cmp(&(MAX_STOP_ITERATIONS as f64)) == Ordering::Greater
    {
        return None;
    }
    // In range, so the cast is exact on the integer part; equality checks integrality.
    let n = x as u64;
    if n as f64 == x {
        Some(n)
    } else {
        None
    }
}

impl StopCriteria {
    /// Checks every field in declaration order; the first bad one fails with
    /// `invalid_stop_criteria` naming it (REQ-005).
    pub fn validate(&self) -> Result<(), StopError> {
        let bad = |field| Err(StopError::InvalidStopCriteria { field });
        if !count_ok(self.max_iterations) {
            return bad("max_iterations");
        }
        if !tol_ok(self.translation_tol) {
            return bad("translation_tol");
        }
        if !tol_ok(self.rotation_tol) {
            return bad("rotation_tol");
        }
        if !tol_ok(self.objective_rel_tol) {
            return bad("objective_rel_tol");
        }
        if !count_ok(self.divergence_window) {
            return bad("divergence_window");
        }
        Ok(())
    }

    /// The defaults with `settings` applied in order, by the names of
    /// [`STOP_CRITERIA_DECL`]. Fails on the first unknown name (`unknown_stop_criterion`),
    /// repeated name (`duplicate_stop_criterion`) or bad value (`invalid_stop_criteria`:
    /// negative, NaN, infinite, or for `max_iterations` and `divergence_window` not an
    /// integer in `1..=100_000`).
    pub fn from_settings(settings: &[(&str, f64)]) -> Result<StopCriteria, StopError> {
        let mut c = StopCriteria::default();
        let mut seen = [false; 5];
        for &(name, value) in settings {
            let idx = STOP_CRITERIA_DECL.iter().position(|d| d.name == name).ok_or(StopError::UnknownCriterion)?;
            let field = STOP_CRITERIA_DECL[idx].name;
            if seen[idx] {
                return Err(StopError::DuplicateCriterion { field });
            }
            seen[idx] = true;
            let bad = StopError::InvalidStopCriteria { field };
            match idx {
                0 => c.max_iterations = count_from(value).ok_or(bad)?,
                4 => c.divergence_window = count_from(value).ok_or(bad)?,
                _ => {
                    if !tol_ok(value) {
                        return Err(bad);
                    }
                    let v = plus_zero(value);
                    match idx {
                        1 => c.translation_tol = v,
                        2 => c.rotation_tol = v,
                        _ => c.objective_rel_tol = v,
                    }
                }
            }
        }
        c.validate()?;
        Ok(c)
    }
}

/// Which convergence rule fired (REQ-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Converged {
    /// Both increments and what is estimated to be left within their tolerances.
    Increment,
    /// The objective did not change any more. No run of a [`StopMonitor`] ends with it since D-092. It is in older records,
    /// and a registration has it that came to rest where a direction is open, always with a warning.
    Objective,
}

/// Which stopping rule fired without convergence (REQ-003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stopped {
    /// The iteration limit was reached.
    MaxIterations,
    /// The objective rose on `divergence_window` consecutive iterations.
    Diverged,
    /// The objective stays the same and the steps do not shrink, or the tolerances are below the rounding.
    Stalled,
}

/// The monitor's answer to one iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Keep iterating.
    Continue,
    /// The run converged.
    Converged(Converged),
    /// The run stopped without converging.
    Stopped(Stopped),
}

impl Verdict {
    /// The text form: `continue`, `converged(increment)`, `converged(objective)`,
    /// `stopped(max_iterations)`, `stopped(diverged)` or `stopped(stalled)`.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Continue => "continue",
            Verdict::Converged(Converged::Increment) => "converged(increment)",
            Verdict::Converged(Converged::Objective) => "converged(objective)",
            Verdict::Stopped(Stopped::MaxIterations) => "stopped(max_iterations)",
            Verdict::Stopped(Stopped::Diverged) => "stopped(diverged)",
            Verdict::Stopped(Stopped::Stalled) => "stopped(stalled)",
        }
    }

    /// Whether the run ends here.
    pub fn is_terminal(self) -> bool {
        self != Verdict::Continue
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The alignment status a terminal verdict maps to (REQ-004), in the status vocabulary of
/// the alignment element (ALN.MODEL.ELEM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitStatus {
    /// The run converged. Wire `ok`.
    Ok,
    /// The run stopped without converging; dependent results are blocked from release
    /// (ALN.MODEL.ADOPT). Wire `not_converged`.
    NotConverged,
}

impl FitStatus {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            FitStatus::Ok => "ok",
            FitStatus::NotConverged => "not_converged",
        }
    }
}

/// How a finished run ends: the terminal verdict, the status and which iteration's pose the
/// alignment uses. Only [`StopMonitor::outcome`] makes one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StopOutcome {
    verdict: Verdict,
    last_iteration: u64,
    pose_iteration: u64,
    pose_objective: f64,
    rest: Option<Rest>,
    /// Too few steps to tell how they shrink.
    few: bool,
    /// The steps came to rest, but the full step did not confirm that.
    open: bool,
}

impl StopOutcome {
    /// What is estimated to be left after the last iteration, a converged run always has it. Of a stopped run
    /// it is about the last iteration, which is not always that of the pose.
    pub fn rest(&self) -> Option<Rest> {
        self.rest
    }

    /// What would help a run that did not converge.
    pub fn advice(&self) -> Option<&'static str> {
        match (self.verdict, self.rest) {
            (Verdict::Converged(_), _) => None,
            (Verdict::Stopped(Stopped::Diverged), _) => {
                Some("the fit gets worse: start nearer to the solution, or leave out points that do not belong to it")
            }
            (Verdict::Stopped(Stopped::Stalled), _) if self.open => Some(ADVICE_OPEN),
            (Verdict::Stopped(Stopped::Stalled), Some(_)) => Some(
                "the tolerances are below the rounding of the data: allow at least the estimated rest, or add points",
            ),
            (Verdict::Stopped(Stopped::Stalled), None) => {
                Some("the steps do not get smaller: check the outliers and the edges, or lock a direction")
            }
            (_, Some(_)) => Some("the steps still shrink: raise max_iterations, or allow larger tolerances"),
            (_, None) if self.few => Some("too few steps to tell how near it is: raise max_iterations"),
            (_, None) => Some("the steps do not shrink steadily: start nearer to the solution, or lock a direction"),
        }
    }

    /// The run did not converge because its steps do not shrink steadily, or go on for too long.
    pub fn unsteady(&self) -> bool {
        let stopped = matches!(self.verdict, Verdict::Stopped(Stopped::MaxIterations | Stopped::Stalled));
        stopped && self.rest.is_none() && !self.few && !self.open
    }

    /// The steps came to rest where nothing holds the part.
    pub(crate) fn open(&self) -> bool {
        self.open
    }

    /// The terminal verdict (never `continue`).
    pub fn verdict(&self) -> Verdict {
        self.verdict
    }

    /// `ok` for a converged run, `not_converged` for a stopped one.
    pub fn status(&self) -> FitStatus {
        match self.verdict {
            Verdict::Converged(_) => FitStatus::Ok,
            Verdict::Continue | Verdict::Stopped(_) => FitStatus::NotConverged,
        }
    }

    /// The iteration at which the run ended.
    pub fn last_iteration(&self) -> u64 {
        self.last_iteration
    }

    /// The iteration whose pose the alignment uses: the last one when converged, the
    /// lowest-objective one (0 = the start pose) when stopped.
    pub fn pose_iteration(&self) -> u64 {
        self.pose_iteration
    }

    /// The objective of that pose.
    pub fn pose_objective(&self) -> f64 {
        self.pose_objective
    }

    /// The stopping criterion for the convergence history (ALN.QA.HIST). The names are
    /// fixed and valid, so this does not fail in practice; the `Result` is `StoppedBy::new`'s.
    pub fn stopped_by(&self) -> Result<StoppedBy, HistError> {
        let (outcome, name) = match self.verdict {
            Verdict::Converged(Converged::Increment) => (Outcome::Converged, "translation_tol"),
            Verdict::Converged(Converged::Objective) => (Outcome::Converged, "objective_rel_tol"),
            Verdict::Stopped(Stopped::Diverged) => (Outcome::Diverged, "divergence_window"),
            Verdict::Stopped(Stopped::Stalled) => (Outcome::Limit, "objective_rel_tol"),
            Verdict::Continue | Verdict::Stopped(Stopped::MaxIterations) => (Outcome::Limit, "max_iterations"),
        };
        StoppedBy::new(outcome, name)
    }
}

/// `+0.0` for either zero, else `x`.
fn plus_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

/// The rounding of a step, as a multiple of the largest coordinate: 64 units of roundoff.
pub const STEP_ROUNDING: f64 = 7.105_427_357_601_002e-15;
/// The part of [`STEP_ROUNDING`] that an estimate counts at least, 8 units of roundoff. Steps up to
/// [`STEP_ROUNDING`] are taken for rounding, but what they leave is mostly far less.
const PART: f64 = 0.125;
/// The safety factor of [`Rest`]: the shrink factor may still rise half way to 1.
pub const REST_SAFETY: f64 = 2.0;
/// How many of the last shrink factors an estimate looks at.
const RATIOS: usize = 3;
/// A step that is so much shorter than the one before has left every slow part of the motion behind.
const DROP: f64 = 1e-3;
/// Steps that shrink by less than this over two steps do not get smaller.
const STUCK: f64 = 0.999;

/// What is estimated to be left between the pose of an iteration and the pose the run is heading for. An
/// estimate from the steps of the run, not a proven bound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rest {
    /// Metres: how far any point of the data may still move, that is the shift of the point whose steps were
    /// counted and what the rest of the turn adds at the end of the lever ([`StopMonitor::with_extent`]).
    pub translation: f64,
    /// Radians.
    pub rotation: f64,
}

fn larger(a: f64, b: f64) -> f64 {
    if b.total_cmp(&a) == Ordering::Greater {
        b
    } else {
        a
    }
}

/// What to do when no full step confirms the end.
pub(crate) const ADVICE_OPEN: &str =
    "nothing holds the part where it is: a direction is open, or it can tip to either side; lock it, or add points";

/// What a caller says of the way from a pose to the one the run is heading for: metres and radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Next {
    /// The step of Newton, with the curvature: near the minimum it is the whole way. It counts twice.
    Whole(f64, f64),
    /// The step of Newton with a curvature that has not shown itself yet, and the one that was taken last, if the last
    /// step was one. If the curvature is right, this one is far shorter. By how much says what is left.
    Checked { now: (f64, f64), before: Option<(f64, f64)> },
    /// The next step of the run, which may be a part of the way only. It counts with its ratio to the last one.
    Part(f64, f64),
}

impl Next {
    fn is_real(&self) -> bool {
        let (Next::Whole(t, r) | Next::Part(t, r) | Next::Checked { now: (t, r), .. }) = *self;
        [t, r].iter().all(|x| x.is_finite() && *x >= 0.0)
    }
}

/// The larger one of each.
pub(crate) fn larger_rest(a: Rest, b: Rest) -> Rest {
    Rest { translation: larger(a.translation, b.translation), rotation: larger(a.rotation, b.rotation) }
}

/// The steps of one quantity.
#[derive(Debug, Clone, Default)]
pub(crate) struct Track {
    floor: f64,
    /// No estimate is below twice this.
    least: f64,
    /// The last steps as they are, the newest last.
    steps: Vec<f64>,
    /// The last step, not below `floor`.
    last: Option<f64>,
    /// The last two steps were rounding.
    settled: bool,
    /// The last shrink factors, the newest last.
    ratios: Vec<f64>,
}

impl Track {
    pub(crate) fn with_floor(floor: f64) -> Track {
        Track { floor, least: floor * PART, ..Track::default() }
    }

    pub(crate) fn step(&mut self, step: f64) {
        if self.steps.len() > RATIOS {
            self.steps.remove(0);
        }
        self.steps.push(step);
        let step = if step.total_cmp(&self.floor) == Ordering::Less { self.floor } else { step };
        self.settled = self.last == Some(self.floor) && step == self.floor;
        if let Some(last) = self.last.filter(|_| !self.settled) {
            if self.ratios.len() == RATIOS {
                self.ratios.remove(0);
            }
            self.ratios.push(step / last);
        }
        self.last = Some(step);
    }

    pub(crate) fn restart(&mut self) {
        (self.last, self.settled) = (None, false);
        self.ratios.clear();
        self.steps.clear();
    }

    /// The last step is above `tol` and more than half as long as the one before.
    fn slow(&self, tol: f64) -> bool {
        let long = self.last.is_some_and(|s| s.total_cmp(&tol) == Ordering::Greater);
        long && self.ratios.last().is_some_and(|q| q.total_cmp(&0.5) == Ordering::Greater)
    }

    /// The last two steps are about as long as the two before, or all is rounding. In pairs, because long and short
    /// steps can take turns while both shrink.
    fn stuck(&self) -> bool {
        let pair = |s: &[f64]| s.iter().copied().fold(0.0, larger);
        let (old, new) = self.steps.split_at(self.steps.len() / 2);
        let same = pair(new).total_cmp(&(STUCK * pair(old))) != Ordering::Less;
        self.settled || self.steps.len() > RATIOS && same
    }

    /// What is left when the next step of Newton is `now` and the last one was `before`: that and all after it, twice.
    /// The rounding of the data does not shrink.
    fn after(&self, now: f64, before: Option<f64>) -> Option<f64> {
        let shrunk = before.filter(|_| !self.rounds(now)).map_or(0.0, |b| now / b);
        let room = 1.0 - shrunk;
        (room.total_cmp(&0.0) == Ordering::Greater).then_some(REST_SAFETY * now / room)
    }

    fn rounds(&self, step: f64) -> bool {
        step.total_cmp(&self.floor) != Ordering::Greater
    }

    /// What is left when the next full step is `next`: that, and what the steps after it add.
    pub(crate) fn rest_with(&self, next: f64) -> Option<f64> {
        let mut then = self.clone();
        then.step(next);
        Some(REST_SAFETY * next + then.rest()?)
    }

    pub(crate) fn rest(&self) -> Option<f64> {
        let step = self.last?;
        let mut newest = self.steps.iter().rev().map(|s| larger(*s, self.least));
        let now = newest.next()?;
        let before = newest.next().unwrap_or(now);
        if self.settled {
            // A slow part of the motion does not end at once: what was before such a drop says nothing about the rest.
            let drop = self.ratios.iter().rposition(|q| q.total_cmp(&DROP) == Ordering::Less).unwrap_or(0);
            let since = self.ratios.iter().skip(drop).copied();
            let q = since.filter(|q| q.total_cmp(&1.0) == Ordering::Less).fold(0.0, larger);
            return Some(REST_SAFETY * larger(before, now) / (1.0 - q));
        }
        let (newest, earlier) = self.ratios.split_last()?;
        if earlier.is_empty() && step.total_cmp(&self.floor) == Ordering::Greater {
            return None;
        }
        let q = self.ratios.iter().copied().fold(0.0, larger);
        let room = 1.0 - q;
        let rose = earlier.iter().any(|e| (newest - e).total_cmp(&(room / 2.0)) == Ordering::Greater);
        if room.total_cmp(&0.0) != Ordering::Greater || rose {
            return None;
        }
        // Never less than the rounding: that is in the pose as well. A step of rounding says nothing better.
        if step == self.floor {
            return Some(REST_SAFETY * now / room);
        }
        Some(larger(REST_SAFETY * now * q / room, REST_SAFETY * self.least))
    }
}

/// The per-iteration stopping monitor (REQ-002 to REQ-004).
#[derive(Debug, Clone)]
pub struct StopMonitor {
    translation: Track,
    rotation: Track,
    lever: f64,
    criteria: StopCriteria,
    last_iteration: u64,
    prev_objective: f64,
    small_run: u64,
    rise_run: u64,
    best_iteration: u64,
    best_objective: f64,
    terminal: Option<Verdict>,
    /// What is left from the last pose, when it was asked for.
    next: Option<Next>,
    unconfirmed: bool,
    /// It was asked for at the end, and nothing holds the part.
    open: bool,
}

impl StopMonitor {
    /// A monitor for `criteria` (validated) starting from a pose with objective
    /// `start_objective` (iteration 0). The three tolerances are kept with `-0.0` as `+0.0`.
    pub fn new(criteria: StopCriteria, start_objective: f64) -> Result<StopMonitor, StopError> {
        criteria.validate()?;
        let criteria = StopCriteria {
            translation_tol: plus_zero(criteria.translation_tol),
            rotation_tol: plus_zero(criteria.rotation_tol),
            objective_rel_tol: plus_zero(criteria.objective_rel_tol),
            ..criteria
        };
        let f0 = check_value(0, "objective", start_objective, false)?;
        let track = Track::with_floor(STEP_ROUNDING);
        Ok(StopMonitor {
            translation: track.clone(),
            rotation: track,
            lever: 0.0,
            criteria,
            last_iteration: 0,
            prev_objective: f0,
            small_run: 0,
            rise_run: 0,
            best_iteration: 0,
            best_objective: f0,
            terminal: None,
            next: None,
            unconfirmed: false,
            open: false,
        })
    }

    /// Coordinates up to `reach` metres of data with the extent `size` metres. Steps that rounding makes grow
    /// with both; without this 1 m is assumed for each. `lever` is the largest distance of the data from the point
    /// whose shifts are given to [`StopMonitor::update`]: a turn that is still to come moves them by that much
    /// more. Without this the rest is for that point only.
    pub fn with_extent(mut self, reach: f64, size: f64, lever: f64) -> StopMonitor {
        let one = |x: f64| if x.is_finite() && x.total_cmp(&1.0) == Ordering::Greater { x } else { 1.0 };
        let slim = if size.total_cmp(&0.0) == Ordering::Greater { one(reach / size) } else { 1.0 };
        self.rotation.floor = STEP_ROUNDING * slim;
        self.translation.floor = STEP_ROUNDING * slim * one(reach);
        self.rotation.least = self.rotation.floor * PART;
        // What the turn does to far points is in the lever.
        self.translation.least = STEP_ROUNDING * PART * one(reach);
        self.lever = if lever.is_finite() { lever.abs() } else { 0.0 };
        self
    }

    /// The steps before this say nothing about those to come, because the way to step has changed.
    pub fn restart(&mut self) {
        (self.next, self.unconfirmed, self.open) = (None, false, false);
        self.translation.restart();
        self.rotation.restart();
    }

    /// Whether the last step was within the tolerances, but what is left is not, or is not known (REQ-010).
    pub fn unconfirmed(&self) -> bool {
        self.unconfirmed
    }

    /// What is estimated to be left after the last iteration: twice the step of Newton where that was asked for,
    /// else from how the steps shrink. `None` when they do not shrink steadily, when there are too few of them,
    /// or when nothing holds the part.
    pub fn rest(&self) -> Option<Rest> {
        let whole = |translation: f64, rotation: f64| {
            // Never less than the rounding of the data.
            let rotation = larger(rotation, REST_SAFETY * self.rotation.least);
            let translation = larger(translation, REST_SAFETY * self.translation.least);
            Rest { translation: translation + self.lever * rotation, rotation }
        };
        match self.next {
            Some(Next::Whole(t, r)) => Some(whole(REST_SAFETY * t, REST_SAFETY * r)),
            Some(Next::Checked { now, before }) => {
                let before = before.map_or([None; 2], |(t, r)| [Some(t), Some(r)]);
                Some(whole(self.translation.after(now.0, before[0])?, self.rotation.after(now.1, before[1])?))
            }
            Some(Next::Part(t, r)) => {
                let translation = larger(self.translation.rest()?, self.translation.rest_with(t)?);
                Some(whole(translation, larger(self.rotation.rest()?, self.rotation.rest_with(r)?)))
            }
            None if self.open => None,
            None => Some(whole(self.translation.rest()?, self.rotation.rest()?)),
        }
    }

    /// The criteria in force.
    pub fn criteria(&self) -> &StopCriteria {
        &self.criteria
    }

    /// The last iteration fed (0 before the first update).
    pub fn last_iteration(&self) -> u64 {
        self.last_iteration
    }

    /// [`StopMonitor::update_with`] for a caller that has no full step to show. Then nothing confirms the end.
    pub fn update(&mut self, iter: u64, dt: f64, dr: f64, objective: f64) -> Result<Verdict, StopError> {
        self.feed(iter, [dt, dr, objective], None::<fn() -> Option<Next>>)
    }

    /// Feeds iteration `iter` and returns the verdict (rules in the [module documentation](self)). A refused
    /// update changes nothing.
    ///
    /// `next` is asked when the last step is within the tolerances, and also when the steps shrink slowly, so that the
    /// caller can go the whole way. It says what is left from the pose just reached,
    /// see [`Next`]. `None` says that nothing holds the part there, and then the run does not end `ok`.
    pub fn update_with(
        &mut self,
        iter: u64,
        dt: f64,
        dr: f64,
        objective: f64,
        next: impl FnOnce() -> Option<Next>,
    ) -> Result<Verdict, StopError> {
        self.feed(iter, [dt, dr, objective], Some(next))
    }

    fn feed(
        &mut self,
        iter: u64,
        [dt, dr, objective]: [f64; 3],
        next: Option<impl FnOnce() -> Option<Next>>,
    ) -> Result<Verdict, StopError> {
        if self.terminal.is_some() {
            return Err(StopError::Finished);
        }
        let expected = self.last_iteration.saturating_add(1);
        if iter != expected {
            return Err(StopError::BadIteration { expected, found: iter });
        }
        for (field, x) in [("dt", dt), ("dr", dr), ("objective", objective)] {
            if x.is_nan() {
                return Err(StopError::NanInIteration { iteration: iter, field });
            }
        }
        let dt = check_value(iter, "dt", dt, true)?;
        let dr = check_value(iter, "dr", dr, true)?;
        let f = check_value(iter, "objective", objective, false)?;

        let prev = self.prev_objective;
        let denom = fid_num::f::total_max(prev.abs(), OBJECTIVE_DENOM_FLOOR)
            .map_err(|_| StopError::NanInIteration { iteration: iter, field: "objective" })?;
        let rel = (f - prev).abs() / denom;
        if rel.is_nan() {
            return Err(StopError::NanInIteration { iteration: iter, field: "objective" });
        }
        let small_run = if rel.total_cmp(&self.criteria.objective_rel_tol) != Ordering::Greater {
            self.small_run.saturating_add(1)
        } else {
            0
        };
        let rise_run = if f.total_cmp(&prev) == Ordering::Greater { self.rise_run.saturating_add(1) } else { 0 };

        self.translation.step(dt);
        self.rotation.step(dr);
        let within = |x: f64, tol: f64| x.total_cmp(&tol) != Ordering::Greater;
        let before = core::mem::replace(&mut self.unconfirmed, false);
        self.next = None;
        let near = |m: &Self| {
            m.rest().is_some_and(|r| {
                within(r.translation, m.criteria.translation_tol) && within(r.rotation, m.criteria.rotation_tol)
            })
        };
        let small = within(dt, self.criteria.translation_tol) && within(dr, self.criteria.rotation_tol);
        let slow =
            self.translation.slow(self.criteria.translation_tol) || self.rotation.slow(self.criteria.rotation_tol);
        let next = next.filter(|_| small || slow);
        let asked = next.is_some();
        self.next = next.and_then(|n| n()).filter(Next::is_real);
        self.open = small && asked && self.next.is_none();
        // A step of Newton that nothing has checked is taken first, unless it is rounding.
        let checked = match self.next {
            Some(Next::Checked { now, before: None }) => self.translation.rounds(now.0) && self.rotation.rounds(now.1),
            _ => true,
        };
        let confirmed = small && !self.open && checked && near(self);
        self.unconfirmed = small && !confirmed;
        let rest = self.rest();
        // Two steps of Newton within the tolerances that are not in order yet: the next one tells.
        let between = small && matches!(self.next, Some(Next::Checked { .. }));
        let full = self.translation.ratios.len() == RATIOS || self.rotation.ratios.len() == RATIOS;
        let verdict = if rise_run >= self.criteria.divergence_window {
            Verdict::Stopped(Stopped::Diverged)
        } else if confirmed {
            Verdict::Converged(Converged::Increment)
        } else if (small_run >= OBJECTIVE_RUN
            && full
            && !between
            && rest.is_none()
            && self.translation.stuck()
            && self.rotation.stuck())
            || (self.translation.settled && self.rotation.settled && (!small || before))
        {
            Verdict::Stopped(Stopped::Stalled)
        } else if iter >= self.criteria.max_iterations {
            Verdict::Stopped(Stopped::MaxIterations)
        } else {
            Verdict::Continue
        };

        self.last_iteration = iter;
        self.prev_objective = f;
        self.small_run = small_run;
        self.rise_run = rise_run;
        if f.total_cmp(&self.best_objective) == Ordering::Less {
            self.best_iteration = iter;
            self.best_objective = f;
        }
        if verdict.is_terminal() {
            self.terminal = Some(verdict);
        }
        Ok(verdict)
    }

    /// The lowest-objective iteration so far and its objective (iteration 0 is the start
    /// pose; a tie keeps the earlier iteration).
    pub fn best(&self) -> (u64, f64) {
        (self.best_iteration, self.best_objective)
    }

    /// The terminal verdict, once there is one.
    pub fn verdict(&self) -> Option<Verdict> {
        self.terminal
    }

    /// The outcome of a finished run (REQ-004); `None` while the run continues.
    pub fn outcome(&self) -> Option<StopOutcome> {
        let verdict = self.terminal?;
        let (pose_iteration, pose_objective) = match verdict {
            Verdict::Converged(_) => (self.last_iteration, self.prev_objective),
            Verdict::Continue | Verdict::Stopped(_) => (self.best_iteration, self.best_objective),
        };
        let rest = self.rest();
        let few = self.translation.ratios.len().max(self.rotation.ratios.len()) < 2;
        Some(StopOutcome {
            verdict,
            last_iteration: self.last_iteration,
            pose_iteration,
            pose_objective,
            rest,
            few,
            open: self.open,
        })
    }
}

/// The largest coordinate of `points`, the largest side of their bounding box, and a bound on their distance from
/// `centre`, for [`StopMonitor::with_extent`].
pub(crate) fn extent(points: &[[f64; 3]], centre: &[f64; 3]) -> (f64, f64, f64) {
    let max = larger;
    let (mut reach, mut size, mut lever) = (0.0, 0.0, 0.0);
    for (k, c) in centre.iter().enumerate() {
        let axis = || points.iter().filter_map(|p| p.get(k)).copied();
        let high = axis().fold(f64::NEG_INFINITY, max);
        let low = -axis().map(|x| -x).fold(f64::NEG_INFINITY, max);
        reach = max(reach, max(high.abs(), low.abs()));
        size = max(size, high - low);
        let side = max((high - c).abs(), (low - c).abs());
        lever += side * side;
    }
    (reach, size, fid_num::f::sqrt(lever).unwrap_or(f64::MAX))
}

/// `x` with `-0.0` as `+0.0`, or the error for a NaN, an infinity or (for an increment) a
/// negative value.
fn check_value(iteration: u64, field: &'static str, x: f64, increment: bool) -> Result<f64, StopError> {
    if x.is_nan() {
        return Err(StopError::NanInIteration { iteration, field });
    }
    let x = plus_zero(x);
    if !x.is_finite() || (increment && x.total_cmp(&0.0) == Ordering::Less) {
        return Err(StopError::InvalidIterationValue { iteration, field });
    }
    Ok(x)
}
