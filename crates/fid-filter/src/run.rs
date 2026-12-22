//! Reject and refit. Spec node `KRN.OUT.RUN`.
//!
//! [`reject_outliers`] fits all points, lets a policy judge them by that fit, fits the kept ones, and goes
//! on until the policy leaves out the same points twice, or for `max_iterations` rounds.
//!
//! # Pinned rules
//!
//! 1. A **policy on residuals** (`nsigma`, `robust_scale`) judges by a fit. One iteration is one application
//!    of the policy to **all** points, by their residuals against the current fit, so a point that was left
//!    out can return. The first fit is that of all points.
//! 2. When the policy leaves out the points that the current fit already lacks (none, for the first), the
//!    current fit stands and the stop is [`StopCondition::FixedPoint`]. Otherwise the kept points are fitted
//!    anew, in their order. A set that an earlier iteration had is [`StopCondition::Cycle`]: the run would
//!    go round for ever. After `max_iterations` iterations the stop is [`StopCondition::IterationLimit`].
//!    The last fit is the result, and the excluded set of the record is the one that it lacks.
//! 3. A **policy on the points** (`ransac`, `nominal_gate`, `tolerance_band`) reads neither a fit nor
//!    residuals, so it judges once, before anything is fitted, and another iteration would give the same:
//!    one iteration, [`StopCondition::FixedPoint`].
//! 4. The fit of all points can be refused just because of the points that have to go: with outliers a
//!    sphere looks flat to its fit, or seen from one side. For a policy on the points that is no obstacle.
//!    For one on residuals the points are then fitted again with the thresholds `planarity_ratio_min` 1 and
//!    `min_coverage` 0, only to have residuals to judge by. That helps against a few points that stand out
//!    by less than the size of the part. It does not against one far away: such a fit follows that point,
//!    or is refused too, and the error is [`RunError::NoFirstFit`]; `ransac` is the policy for that. The
//!    final fit always has the thresholds of the call. The record says with which error the fit of all
//!    points was refused, and has no fit before the exclusion.
//! 5. Residuals are computed from the features, for every fit, by one rule with the signs of `fid-fit`; a
//!    feature without such a rule (slot, rectangle, curves) is refused by a policy on residuals. A point
//!    whose residual, or its distance from their median, is at most [`ROUNDING`] times the largest coordinate
//!    stays: between exact points a scale of rounding errors tells nothing.
//! 6. The guards of [`crate::policy::apply`] hold in every iteration. The first error ends the run and
//!    there is no result.
//! 7. The record compares the fit of all points with the final one (`KRN.OUT.DISC`).
//! 8. The caller's `cancelled` is asked before every fit and every round of `ransac`.
//!
//! Weights belong to points, and here points go: only uniform weights are taken.

use core::fmt;

use fid_fit::contract::{Fit, FitError, FitParams, FitResult, FittedFeature, PointsView, Weights};
use fid_fit::ls_lin::projection_frame;
use fid_num::f::total_max;

use crate::disclose::{DiscloseError, ExclusionRecord};
use crate::gate::{NominalGate, ToleranceBand};
use crate::policy::{
    apply, ExclusionMask, MethodStatus, OutlierPolicy, PolicyError, PolicyKind, PolicyMethod, PolicySpec, ReducedPoints,
};
use crate::ransac::Ransac;
use crate::residual::residuals;
use crate::stat::{median, NSigma, RobustScale};

/// Largest accepted `max_iterations`, so that every run is bounded.
pub const MAX_ITERATIONS: u32 = 1000;
/// Largest residual that is rounding, times the largest coordinate (rule 5) [unverified].
pub const ROUNDING: f64 = 64.0 * f64::EPSILON;

/// Why a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopCondition {
    /// The policy left out the same points as before.
    FixedPoint,
    /// It left out the points of an earlier iteration, but not of the last.
    Cycle,
    /// Neither happened in `max_iterations` iterations.
    IterationLimit,
}

impl StopCondition {
    /// Every value.
    pub const ALL: [StopCondition; 3] =
        [StopCondition::FixedPoint, StopCondition::Cycle, StopCondition::IterationLimit];

    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            StopCondition::FixedPoint => "fixed_point",
            StopCondition::Cycle => "cycle",
            StopCondition::IterationLimit => "iteration_limit",
        }
    }
}

/// The final fit and how it came about.
#[derive(Debug, Clone, PartialEq)]
#[must_use = "the fit leaves out the points of its record"]
pub struct RejectOutcome {
    /// The fit to the kept points; its residuals are theirs, in their order.
    pub fit: FitResult,
    /// The fit may be a local optimum only ([`Fit::fit_flagged`]).
    pub local_optimum_only: bool,
    pub record: ExclusionRecord,
    pub iterations: u32,
    pub stop: StopCondition,
}

/// Why there is no outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum RunError {
    /// A fit failed. Boxed: `FitError` is large.
    Fit(Box<FitError>),
    /// The policy, its parameters or a guard.
    Policy(PolicyError),
    /// The record could not be made.
    Disclose(DiscloseError),
    /// The points as they are cannot be fitted, and a policy on residuals needs a fit to judge by.
    NoFirstFit(Box<FitError>),
    /// The caller cancelled the run.
    Cancelled,
}

impl RunError {
    /// Stable code: that of the error inside.
    pub fn code(&self) -> &'static str {
        match self {
            RunError::Fit(e) | RunError::NoFirstFit(e) => e.code(),
            RunError::Policy(e) => e.code(),
            RunError::Disclose(e) => e.code(),
            RunError::Cancelled => "cancelled",
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Fit(e) => write!(f, "{}: {e}", e.code()),
            RunError::Policy(e) => e.fmt(f),
            RunError::Disclose(e) => e.fmt(f),
            RunError::NoFirstFit(e) => write!(
                f,
                "{}: {e}; this policy judges by a fit of all points, and points far from the feature prevent one: the policy ransac needs none",
                e.code()
            ),
            RunError::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl core::error::Error for RunError {}

impl From<FitError> for RunError {
    fn from(e: FitError) -> Self {
        RunError::Fit(Box::new(e))
    }
}

impl From<PolicyError> for RunError {
    fn from(e: PolicyError) -> Self {
        RunError::Policy(e)
    }
}

impl From<DiscloseError> for RunError {
    fn from(e: DiscloseError) -> Self {
        RunError::Disclose(e)
    }
}

fn wrong(field: &'static str, reason: &'static str) -> RunError {
    RunError::Policy(PolicyError::InvalidParameter { field, reason })
}

fn method(spec: &PolicySpec, params: &FitParams) -> Result<Box<dyn PolicyMethod>, PolicyError> {
    Ok(match spec.policy {
        OutlierPolicy::NSigma { k, side } => Box::new(NSigma::new(k, side)?),
        OutlierPolicy::RobustScale { k, scale, side } => Box::new(RobustScale::new(k, scale, side)?),
        OutlierPolicy::Ransac { .. } => Box::new(Ransac::new(spec.policy, spec.target, params)?),
        OutlierPolicy::NominalGate { max_distance_m } => Box::new(NominalGate::new(max_distance_m)?),
        OutlierPolicy::ToleranceBand { lower_m, upper_m } => Box::new(ToleranceBand::new(lower_m, upper_m)?),
    })
}

/// A mask that is there already, under the policy that made it.
struct Judged<'a> {
    by: &'a dyn PolicyMethod,
    mask: ExclusionMask,
    status: MethodStatus,
}

impl PolicyMethod for Judged<'_> {
    fn policy(&self) -> OutlierPolicy {
        self.by.policy()
    }

    fn version(&self) -> (u32, u32, u32) {
        self.by.version()
    }

    fn exclude(
        &self,
        _pts: &PointsView<'_>,
        _fit: &FittedFeature,
        _residuals: &[f64],
        _nominal_dist: Option<&[f64]>,
    ) -> Result<ExclusionMask, PolicyError> {
        Ok(self.mask.clone())
    }

    fn exclude_reported(
        &self,
        _pts: &PointsView<'_>,
        _fit: &FittedFeature,
        _residuals: &[f64],
        _nominal_dist: Option<&[f64]>,
    ) -> Result<(ExclusionMask, MethodStatus), PolicyError> {
        Ok((self.mask.clone(), self.status))
    }
}

struct Run<'a> {
    fit: &'a dyn Fit,
    pts: &'a PointsView<'a>,
    params: &'a FitParams,
    seed: Option<u64>,
    spec: &'a PolicySpec,
    nominal: Option<&'a [f64]>,
    cancelled: &'a dyn Fn() -> bool,
}

type Fitted = (FitResult, bool);

impl Run<'_> {
    fn fitted(&self, pts: &PointsView<'_>, params: &FitParams) -> Result<Fitted, RunError> {
        if (self.cancelled)() {
            return Err(RunError::Cancelled);
        }
        Ok(self.fit.fit_flagged(pts, params, self.seed)?)
    }

    /// The outcome of a set that the fit `last` lacks; `first` is the fit of all points or its refusal.
    fn outcome(
        &self,
        first: Result<Fitted, RunError>,
        last: Option<Fitted>,
        reduced: &ReducedPoints,
        (iterations, stop): (u32, StopCondition),
    ) -> Result<RejectOutcome, RunError> {
        let x = reduced.exclusion();
        let snapshot = |r: &FitResult| (r.feature.clone(), r.stats);
        // Without an exclusion the result is the fit of all points, or its refusal.
        let Some((fit, flag)) = last.filter(|_| reduced.is_reduced()) else {
            let (fit, local_optimum_only) = first?;
            let record = ExclusionRecord::from_exclusion(x, None)?;
            return Ok(RejectOutcome { fit, local_optimum_only, record, iterations, stop });
        };
        let record = match first {
            Ok((first, _)) => ExclusionRecord::from_exclusion(x, Some((snapshot(&first), snapshot(&fit))))?,
            Err(e) => ExclusionRecord::without_before(
                x.algorithm().clone(),
                x.params().to_vec(),
                x.point_count(),
                x.excluded().to_vec(),
                x.status(),
                (e.code(), snapshot(&fit)),
            )?,
        };
        Ok(RejectOutcome { fit, local_optimum_only: flag, record, iterations, stop })
    }

    /// Rule 3.
    fn on_points(&self, method: &dyn PolicyMethod) -> Result<RejectOutcome, RunError> {
        let none = FittedFeature::Point { c: [0.0; 3] };
        let zeros = vec![0.0; self.pts.len()];
        let reduced = if self.spec.policy.kind() == PolicyKind::Ransac {
            let ransac = Ransac::new(self.spec.policy, self.spec.target, self.params)?;
            let kept = ransac.consensus_until(self.pts, self.cancelled)?.ok_or(RunError::Cancelled)?;
            let mask = ransac.others(self.pts, kept)?;
            let judged = Judged { by: method, mask, status: MethodStatus::Decided };
            apply(self.spec, &judged, self.pts, &none, &zeros, self.nominal)?
        } else {
            apply(self.spec, method, self.pts, &none, &zeros, self.nominal)?
        };
        let first = match self.fitted(self.pts, self.params) {
            Err(RunError::Cancelled) => return Err(RunError::Cancelled),
            r => r,
        };
        let last = if reduced.is_reduced() { Some(self.fitted(&reduced.view()?, self.params)?) } else { None };
        self.outcome(first, last, &reduced, (1, StopCondition::FixedPoint))
    }

    /// Rule 5.
    fn judge(&self, method: &dyn PolicyMethod, r: &FitResult) -> Result<ReducedPoints, RunError> {
        let frame = projection_frame(self.params)?;
        let res = residuals(&r.feature, self.pts, frame).map_err(PolicyError::Num)?;
        let res = res.ok_or_else(|| wrong("target", "unsupported"))?;
        let mut size = 0.0;
        for x in self.pts.xyz() {
            size = total_max(size, x.abs()).map_err(PolicyError::Num)?;
        }
        let (least, middle) = (ROUNDING * size, median(&res)?);
        let (mask, status) = method.exclude_reported(self.pts, &r.feature, &res, self.nominal)?;
        let real = |i: &u32| res.get(*i as usize).is_none_or(|r| r.abs() > least && (r - middle).abs() > least);
        let mask = ExclusionMask::new(self.pts.len(), mask.indices().iter().copied().filter(real).collect())?;
        Ok(apply(self.spec, &Judged { by: method, mask, status }, self.pts, &r.feature, &res, self.nominal)?)
    }

    /// Rules 1, 2 and 4.
    fn on_residuals(&self, method: &dyn PolicyMethod, max_iterations: u32) -> Result<RejectOutcome, RunError> {
        let first = match self.fitted(self.pts, self.params) {
            Err(RunError::Cancelled) => return Err(RunError::Cancelled),
            r => r,
        };
        let mut lenient = self.params.clone();
        lenient.thresholds.planarity_ratio_min = 1.0;
        lenient.thresholds.min_coverage = 0.0;
        // What cannot be fitted leniently either keeps its first error.
        let start = match &first {
            Ok(f) => f.clone(),
            Err(e) => match (self.fitted(self.pts, &lenient), e) {
                (Ok(f), _) => f,
                (Err(RunError::Cancelled), _) => return Err(RunError::Cancelled),
                (Err(_), RunError::Fit(e)) => return Err(RunError::NoFirstFit(e.clone())),
                (Err(_), e) => return Err(e.clone()),
            },
        };
        let mut last: Option<Fitted> = None;
        let mut seen: Vec<Vec<u32>> = vec![Vec::new()];
        let mut iterations = 0;
        loop {
            let reduced = self.judge(method, last.as_ref().map_or(&start.0, |f| &f.0))?;
            iterations += 1;
            let out = reduced.exclusion().excluded();
            let stop = match seen.iter().position(|s| s == out) {
                Some(k) if k + 1 == seen.len() => Some(StopCondition::FixedPoint),
                Some(_) => Some(StopCondition::Cycle),
                None if iterations >= max_iterations => Some(StopCondition::IterationLimit),
                None => None,
            };
            let fixed = stop == Some(StopCondition::FixedPoint);
            // The thresholds of the call count for the result; on the way the lenient ones do where the
            // points still hold too many outliers.
            if fixed && last.is_none() {
                return self.outcome(first, None, &reduced, (iterations, StopCondition::FixedPoint));
            }
            let view = reduced.view()?;
            let next = match self.fitted(&view, self.params) {
                Err(RunError::Fit(_)) if stop.is_none() => self.fitted(&view, &lenient)?,
                r => r?,
            };
            if let Some(stop) = stop {
                return self.outcome(first, Some(next), &reduced, (iterations, stop));
            }
            seen.push(out.to_vec());
            last = Some(next);
        }
    }
}

/// Fits `pts` by `fit` without the points that `spec` leaves out. `params` and `seed` go to every fit;
/// `nominal` is the signed distance of every point to nominal, for a gate policy and no other.
/// `cancelled` is asked again and again (rule 8).
pub fn reject_outliers(
    fit: &dyn Fit,
    pts: &PointsView<'_>,
    (params, seed): (&FitParams, Option<u64>),
    (spec, max_iterations): (&PolicySpec, u32),
    nominal: Option<&[f64]>,
    cancelled: &dyn Fn() -> bool,
) -> Result<RejectOutcome, RunError> {
    spec.validate()?;
    if fit.algorithm_id().feature != spec.target.slug() {
        return Err(wrong("target", "not_of_the_fit"));
    }
    if !(1..=MAX_ITERATIONS).contains(&max_iterations) {
        return Err(wrong("max_iterations", "out_of_range"));
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" }.into());
    }
    params.validate(pts)?;
    let method = method(spec, params)?;
    let run = Run { fit, pts, params, seed, spec, nominal, cancelled };
    match spec.policy.kind() {
        PolicyKind::NSigma | PolicyKind::RobustScale => run.on_residuals(method.as_ref(), max_iterations),
        PolicyKind::Ransac | PolicyKind::NominalGate | PolicyKind::ToleranceBand => run.on_points(method.as_ref()),
    }
}
