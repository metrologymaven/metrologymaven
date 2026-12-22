//! Reject and refit. Spec node `KRN.OUT.RUN`.
//!
//! [`reject_outliers`] fits all points, lets a policy judge them by that fit, fits the kept ones, and goes
//! on until the policy leaves out the same points twice, or for `max_iterations` rounds.
//!
//! # Pinned rules
//!
//! 1. One iteration is one application of the policy to **all** points, by their residuals against the
//!    current fit, so a point that was left out can return. The first fit is that of all points.
//! 2. When the policy leaves out the points that the current fit already lacks (none, for the first), the
//!    current fit stands and the stop is [`StopCondition::FixedPoint`]. Otherwise the kept points are
//!    fitted anew, in their order; after `max_iterations` iterations the stop is
//!    [`StopCondition::IterationLimit`], with the last such fit. The excluded set of the record is always
//!    the one that the final fit lacks.
//! 3. Residuals are computed from the features, for every fit, by one rule with the signs of `fid-fit`; a
//!    feature without such a rule (slot, rectangle, curves) is refused.
//! 4. The guards of [`crate::policy::apply`] hold in every iteration. The first error ends the run and
//!    there is no result.
//! 5. The record compares the fit of all points with the final one (`KRN.OUT.DISC`).
//!
//! Weights belong to points, and here points go: only uniform weights are taken.

use core::fmt;

use fid_fit::contract::{Fit, FitError, FitParams, FitResult, PointsView, Weights};
use fid_fit::ls_lin::projection_frame;

use crate::disclose::{DiscloseError, ExclusionRecord};
use crate::gate::{NominalGate, ToleranceBand};
use crate::policy::{apply, OutlierPolicy, PolicyError, PolicyMethod, PolicySpec, ReducedPoints};
use crate::ransac::Ransac;
use crate::residual::residuals;
use crate::stat::{NSigma, RobustScale};

/// Largest accepted `max_iterations`, so that every run is bounded.
pub const MAX_ITERATIONS: u32 = 1000;

/// Why a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopCondition {
    /// The policy left out the same points as before.
    FixedPoint,
    /// It had not after `max_iterations` iterations.
    IterationLimit,
}

impl StopCondition {
    /// Every value.
    pub const ALL: [StopCondition; 2] = [StopCondition::FixedPoint, StopCondition::IterationLimit];

    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            StopCondition::FixedPoint => "fixed_point",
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
}

impl RunError {
    /// Stable code: that of the error inside.
    pub fn code(&self) -> &'static str {
        match self {
            RunError::Fit(e) => e.code(),
            RunError::Policy(e) => e.code(),
            RunError::Disclose(e) => e.code(),
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Fit(e) => write!(f, "{}: {e}", e.code()),
            RunError::Policy(e) => e.fmt(f),
            RunError::Disclose(e) => e.fmt(f),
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

/// Fits `pts` by `fit` without the points that `spec` leaves out. `params` and `seed` go to every fit;
/// `nominal` is the signed distance of every point to nominal, for a gate policy and no other.
pub fn reject_outliers(
    fit: &dyn Fit,
    pts: &PointsView<'_>,
    (params, seed): (&FitParams, Option<u64>),
    spec: &PolicySpec,
    max_iterations: u32,
    nominal: Option<&[f64]>,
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
    let method = method(spec, params)?;
    let frame = projection_frame(params)?;
    let judge = |r: &FitResult| -> Result<ReducedPoints, RunError> {
        let res = residuals(&r.feature, pts, frame)
            .map_err(PolicyError::Num)?
            .ok_or_else(|| wrong("target", "unsupported"))?;
        Ok(apply(spec, method.as_ref(), pts, &r.feature, &res, nominal)?)
    };

    let (first, mut flag) = fit.fit_flagged(pts, params, seed)?;
    let mut last: Option<FitResult> = None;
    let mut lacks: Vec<u32> = Vec::new();
    let mut iterations = 0;
    let (stop, reduced) = loop {
        let reduced = judge(last.as_ref().unwrap_or(&first))?;
        iterations += 1;
        if reduced.exclusion().excluded() == lacks {
            break (StopCondition::FixedPoint, reduced);
        }
        lacks = reduced.exclusion().excluded().to_vec();
        let (next, f) = fit.fit_flagged(&reduced.view()?, params, seed)?;
        (last, flag) = (Some(next), f);
        if iterations >= max_iterations {
            break (StopCondition::IterationLimit, reduced);
        }
    };
    let snapshot = |r: &FitResult| (r.feature.clone(), r.stats);
    // Points that all came back are no exclusion, and the final fit is the first again.
    let last = last.filter(|_| reduced.is_reduced());
    let impact = last.as_ref().map(|l| (snapshot(&first), snapshot(l)));
    let record = ExclusionRecord::from_exclusion(reduced.exclusion(), impact)?;
    Ok(RejectOutcome { fit: last.unwrap_or(first), local_optimum_only: flag, record, iterations, stop })
}
