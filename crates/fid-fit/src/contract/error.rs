//! The fit error taxonomy (REQ-KRN.LSQ.TRAIT-004, Design "Errors").

use core::fmt;

use fid_num::NumError;
use fid_solv::nlls::{Diagnostics, NllsConfig, SolverError};

use super::primitive::{Method, Primitive};
use super::V3;
// `TanVariant` lives in `tan_rock` because spec node KRN.ENV.TAN.ROCK owns it (with the
// defined-pairs table); the contract's error type names it only so that an undefined
// (primitive, variant) pair can be reported with both values (REQ-KRN.ENV.TAN.ROCK-004).
// `tan_rock` itself depends on the contract, never the other way round for behaviour: this is
// a type-only reference within one crate, so no module cycle in logic arises.
use crate::tan_rock::TanVariant;

/// Why a fit, a check or a contract operation returned no result. Every variant carries
/// the numbers that explain it; nothing is ever replaced by a silent best effort.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FitError {
    /// A NaN or an infinity in the coordinates of point `index` (zero-based point index).
    NonFinite { index: usize },
    /// A non-zero subnormal coordinate (magnitude below `2^-1022`) in point `index`: it
    /// carries fewer than 53 significant bits, so it is refused rather than used.
    Subnormal { index: usize },
    /// A NaN or an infinity in the normal of point `index`.
    NonFiniteNormal { index: usize },
    /// The normal of point `index` is not unit length within [`super::UNIT_NORMAL_TOL`].
    NonUnitNormal { index: usize },
    /// The coordinate buffer length is not a multiple of 3.
    BadLength { len: usize },
    /// The normal buffer length (`normals`) differs from the coordinate buffer length
    /// (`points`); both are element counts.
    LengthMismatch { points: usize, normals: usize },
    /// More points than [`super::MAX_POINTS`].
    TooLarge { n: usize, max: usize },
    /// Fewer points than the primitive needs.
    TooFewPoints { n: usize, need: usize },
    /// The centred data has numerical rank 0 or 1 (all points coincide or lie on a line)
    /// where the primitive needs more. `cond` is the ratio of the largest singular value to
    /// the one the primitive needs (`+inf` when that one is zero).
    Collinear { n: usize, rank: usize, cond: f64 },
    /// The centred data has numerical rank 2 (all points in a plane) where the primitive
    /// needs rank 3.
    Coplanar { n: usize, rank: usize, cond: f64 },
    /// The angular coverage of circle-type data (radians) is below the threshold `need`.
    InsufficientCoverage { n: usize, coverage: f64, need: f64 },
    /// A Jacobian condition estimate above the configured limit (`None`: beyond the `f64`
    /// range).
    IllConditioned { cond: Option<f64> },
    /// An iteration did not converge within its bound. `reason` says which bound; `last` holds
    /// the NLLS driver's last diagnostics when the driver hit it.
    NotConverged { iterations: usize, reason: NotConvergedReason, last: Option<Diagnostics> },
    /// The method is not defined for the primitive.
    MethodUndefined { primitive: Primitive, method: Method },
    /// The tangential variant is not defined for the primitive (`tan_rock::DEFINED_PAIRS`).
    /// Its code is `method_undefined`, like [`FitError::MethodUndefined`].
    TanMethodUndefined { primitive: Primitive, variant: TanVariant },
    /// Two or more candidates for the same contact set share the best objective bit for bit
    /// but carry different features (for example opposite-sign normals). There is no rule
    /// that may pick one, so the rocking report refuses them (`tan_rock::rock_report`).
    /// `first_contact` and `contacts` (the set's lowest point index and size) identify the set.
    AmbiguousCandidate { first_contact: u32, contacts: usize },
    /// Every start of a sequential-linearisation run (`fid_solv::seq`, used by the tangential
    /// fits) ended without a certified value. `cause` is the `SeqCause::code()` of the first
    /// start's failure (`certificate_failed` failures are `cert`), `starts` the number of starts
    /// tried. No iterate is ever returned in place of a certified result. Code `solver`.
    SeqFailed { cause: &'static str, starts: u32 },
    /// The tangential variant has no formulation the certificate pipeline can certify with a
    /// free normal (`tan_plane`: constrained L2, whose optimum is in general not a vertex). Use
    /// a fixed normal, or another variant. Code `not_certifiable`.
    NotCertifiable { variant: TanVariant },
    /// A certified tangential result leaves point `index` on the material-free side by
    /// `violation` metres, more than the recorded `side_tol`. Code `side_violation`.
    SideViolation { index: usize, violation: f64 },
    /// A parameter is out of range; `field` names it (for example `thresholds.rank_tol`).
    InvalidParams { field: &'static str },
    /// A maximum inscribed fit's final centre or axis point lies on, within `boundary_tol` of,
    /// or beyond its trust region's boundary (`mic_tr`, KRN.ENV.MIC.TR): the envelope is not
    /// bounded by the data, so none is returned. `boundary_distance_m` is the signed distance
    /// to the nearest facet plane (metres, negative outside). Code `unbounded_envelope`.
    UnboundedEnvelope { boundary_distance_m: f64 },
    /// What was asked for does not exist for these points (`tan_cyl`: `no_feasible_tangent`, a given radius
    /// that is proven not to fit in or around them with an axis near the start; `no_contact`, one with which
    /// the best cylinder found touches no point). Code `undefined`.
    Undefined { reason: &'static str },
    /// A direction vector is zero or too small to normalise (norm below `2^-1022`).
    InvalidDirection,
    /// An ill-posed cone (`ls_cone`, KRN.LSQ.AXIS.CONE): its fitted `half_angle` (radians) is
    /// within the configured threshold of 0 (near-cylinder) or of `pi / 2` (near-plane), or the
    /// condition estimate `cond` of the scaled Jacobian at the fit is above the cone's limit
    /// (for example a short axial extent), or a later solve round about the fit is
    /// ill-conditioned or rank deficient; through the `Fit` trait also an axis whose standard
    /// uncertainty is above the cone's limit. `cond` is `None` beyond the `f64` range. Code
    /// `ill_conditioned`, like [`FitError::IllConditioned`].
    IllPosedCone { half_angle: f64, cond: Option<f64> },
    /// A fit refused because a named shape measure is too close to a degenerate value
    /// (`ls_ell`, KRN.LSQ.PLAN2D.ELL: `measure` `axis_ratio` with `value = b / a` within the
    /// configured `ratio_tol` of 1, a near-circle whose orientation is undefined). Code
    /// `ill_conditioned`, like [`FitError::IllConditioned`].
    IllConditionedMeasure { measure: &'static str, value: f64 },
    /// A segment of a planar outline with too few points to determine it (`ls_slot`, `ls_rect`,
    /// KRN.LSQ.PLAN2D): `segment` counts from 0 in the order that the fit documents. Code
    /// `under_sampled`.
    UnderSampled { segment: usize, required: usize, actual: usize },
    /// The points do not lie in their order along the curve (`ls_poly`, KRN.LSQ.CURVE.POLY): point `index`
    /// falls behind the one before by more than the limit. Code `not_ordered`.
    NotOrdered { index: usize },
    /// A converged least-squares fit whose residual RMS `rms` is not below `bound` (by a
    /// relative margin), the RMS of the best plane its feature family tends to as the radius
    /// grows (both metres). The family's least-squares infimum is at most the bound's, so the fit
    /// is not the global optimum, or none exists (`ls_cyl`, KRN.LSQ.AXIS.CYL). Code
    /// `implausible_fit`.
    ImplausibleFit { rms: f64, bound: f64 },
    /// A fit that carries a warning flag, refused by the `Fit` trait so a generic caller never
    /// receives it unflagged (fail closed): `local_optimum_only` (the starts disagree) and
    /// `suspect_axis` (axis weakly determined or wrong, with its `rms_ratio`). The flagged fit
    /// itself is available from the method's own entry point (`ls_cyl::fit_cylinder`). Code
    /// `flagged_fit`.
    FlaggedFit { local_optimum_only: bool, suspect_axis: bool, rms_ratio: f64 },
    /// The points lie about as well on up to three other cylinders, whose axes are more than 30 degrees from that of the
    /// fit, so they do not show which one the feature is (`ls_cyl::check_one_axis`). Code `axis_ambiguous`.
    AxisAmbiguous {
        own: Seen,
        others: [Option<Seen>; 3],
        /// The least and the largest radius of all of them, metres.
        radii: [f64; 2],
        /// A direction was given, and all of them are within 30 degrees of it.
        near: bool,
    },
    /// Every start of a multi-start run (`fid_solv::mstart`) failed. `starts` is the number
    /// of starts and `first` the code of the primary start's error. Code `multi_start`.
    MultiStartFailed { starts: u32, first: &'static str },
    /// The caller no longer wants the fit (`PointsView::asking`). Code `cancelled`.
    Cancelled,
    /// The nonlinear least-squares driver failed (rank deficiency and the other driver
    /// errors that have no dedicated variant here).
    Solver(SolverError),
    /// A numeric kernel error (non-finite intermediate, overflow, allocation failure, ...).
    Num(NumError),
}

impl FitError {
    /// Every [`FitError::code`].
    pub const CODES: [&'static str; 29] = [
        "non_finite",
        "subnormal",
        "non_finite_normal",
        "non_unit_normal",
        "bad_length",
        "length_mismatch",
        "too_large",
        "too_few_points",
        "collinear",
        "coplanar",
        "insufficient_coverage",
        "ill_conditioned",
        "under_sampled",
        "not_ordered",
        "not_converged",
        "method_undefined",
        "ambiguous_candidate",
        "solver",
        "not_certifiable",
        "side_violation",
        "invalid_params",
        "unbounded_envelope",
        "undefined",
        "invalid_direction",
        "implausible_fit",
        "flagged_fit",
        "multi_start",
        "cancelled",
        "numeric",
    ];

    /// A stable machine-readable code.
    pub const fn code(&self) -> &'static str {
        match self {
            FitError::NonFinite { .. } => "non_finite",
            FitError::Subnormal { .. } => "subnormal",
            FitError::NonFiniteNormal { .. } => "non_finite_normal",
            FitError::NonUnitNormal { .. } => "non_unit_normal",
            FitError::BadLength { .. } => "bad_length",
            FitError::LengthMismatch { .. } => "length_mismatch",
            FitError::TooLarge { .. } => "too_large",
            FitError::TooFewPoints { .. } => "too_few_points",
            FitError::Collinear { .. } => "collinear",
            FitError::Coplanar { .. } => "coplanar",
            FitError::InsufficientCoverage { .. } => "insufficient_coverage",
            FitError::IllConditioned { .. }
            | FitError::IllPosedCone { .. }
            | FitError::IllConditionedMeasure { .. } => "ill_conditioned",
            FitError::UnderSampled { .. } => "under_sampled",
            FitError::NotOrdered { .. } => "not_ordered",
            FitError::NotConverged { .. } => "not_converged",
            FitError::MethodUndefined { .. } | FitError::TanMethodUndefined { .. } => "method_undefined",
            FitError::AmbiguousCandidate { .. } => "ambiguous_candidate",
            FitError::SeqFailed { .. } => "solver",
            FitError::NotCertifiable { .. } => "not_certifiable",
            FitError::SideViolation { .. } => "side_violation",
            FitError::InvalidParams { .. } => "invalid_params",
            FitError::UnboundedEnvelope { .. } => "unbounded_envelope",
            FitError::Undefined { .. } => "undefined",
            FitError::InvalidDirection => "invalid_direction",
            FitError::ImplausibleFit { .. } => "implausible_fit",
            FitError::FlaggedFit { .. } => "flagged_fit",
            FitError::AxisAmbiguous { .. } => "axis_ambiguous",
            FitError::MultiStartFailed { .. } => "multi_start",
            FitError::Cancelled => "cancelled",
            FitError::Solver(_) => "solver",
            FitError::Num(_) => "numeric",
        }
    }
}

impl fmt::Display for FitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FitError::NonFinite { index } => write!(f, "fit: non-finite coordinate in point {index}"),
            FitError::Subnormal { index } => write!(f, "fit: subnormal coordinate in point {index}"),
            FitError::NonFiniteNormal { index } => write!(f, "fit: non-finite normal at point {index}"),
            FitError::NonUnitNormal { index } => write!(f, "fit: normal at point {index} is not unit length"),
            FitError::BadLength { len } => write!(f, "fit: coordinate buffer length {len} is not a multiple of 3"),
            FitError::LengthMismatch { points, normals } => {
                write!(f, "fit: normals length {normals} differs from coordinates length {points}")
            }
            FitError::TooLarge { n, max } => write!(f, "fit: {n} points exceed the limit {max}"),
            FitError::TooFewPoints { n, need } => write!(f, "fit: {n} points, need at least {need}"),
            FitError::Collinear { n, rank, cond } => {
                write!(f, "fit: collinear data ({n} points, rank {rank}, cond {cond:e})")
            }
            FitError::Coplanar { n, rank, cond } => {
                write!(f, "fit: coplanar data ({n} points, rank {rank}, cond {cond:e})")
            }
            FitError::InsufficientCoverage { n, coverage, need } => {
                write!(f, "fit: angular coverage {coverage:e} rad below {need:e} rad ({n} points)")
            }
            FitError::IllConditioned { cond: Some(c) } => write!(f, "fit: ill-conditioned (cond {c:e})"),
            FitError::IllConditioned { cond: None } => write!(f, "fit: ill-conditioned (cond beyond range)"),
            FitError::IllPosedCone { half_angle, cond: Some(c) } => {
                write!(f, "fit: ill-posed cone (half-angle {half_angle:e} rad, cond {c:e})")
            }
            FitError::IllPosedCone { half_angle, cond: None } => {
                write!(f, "fit: ill-posed cone (half-angle {half_angle:e} rad, cond beyond range)")
            }
            FitError::IllConditionedMeasure { measure, value } => {
                write!(f, "fit: ill-conditioned ({measure} {value:e})")
            }
            FitError::UnderSampled { segment, required, actual } => {
                write!(f, "fit: segment {segment} has {actual} points of its own and needs {required}")
            }
            FitError::NotOrdered { index } => {
                write!(f, "fit: point {index} lies behind the point before it: the points have to be in their order along the curve")
            }
            FitError::NotConverged { iterations, reason, .. } => {
                write!(f, "fit: not converged after {iterations} iterations ({})", reason.as_str())
            }
            FitError::MethodUndefined { primitive, method: Method::MinimumZone } => {
                write!(f, "fit: no minimum-zone fit is offered for {}", primitive.slug())
            }
            FitError::MethodUndefined { primitive, method } => {
                write!(f, "fit: method {} undefined for {}", method.slug(), primitive.slug())
            }
            FitError::TanMethodUndefined { primitive, variant } => {
                write!(f, "fit: tangential variant {} undefined for {}", variant.slug(), primitive.slug())
            }
            FitError::AmbiguousCandidate { first_contact, contacts } => write!(
                f,
                "fit: candidates for the contact set starting at point {first_contact} ({contacts} contacts) tie on the objective with different features"
            ),
            FitError::SeqFailed { cause, starts } => {
                write!(f, "fit: no certified result from {starts} starts (first failure: {cause})")
            }
            FitError::NotCertifiable { variant } => {
                write!(f, "fit: tangential variant {} cannot be certified with a free normal", variant.slug())
            }
            FitError::SideViolation { index, violation } => {
                write!(f, "fit: point {index} lies {violation:e} m on the material-free side, beyond side_tol")
            }
            FitError::InvalidParams { field } => write!(f, "fit: invalid parameter {field}"),
            FitError::Undefined { reason: reason @ "no_feasible_tangent" } => write!(
                f,
                "fit: undefined ({reason}): there is no such cylinder with its axis within half a radius of the least-squares one; whether there is one with an axis farther away was not looked at"
            ),
            FitError::Undefined { reason: reason @ NO_AXIS_NEAR } => write!(
                f,
                "fit: undefined ({reason}): the cylinder found from the direction in `near` has its axis more than 30 degrees from it. If that direction is right, the points do not hold the feature well enough: measure more of them, over a longer part of it"
            ),
            FitError::Undefined { reason } => write!(f, "fit: undefined ({reason})"),
            FitError::UnboundedEnvelope { boundary_distance_m } => write!(
                f,
                "fit: unbounded envelope (centre {boundary_distance_m:e} m from the trust-region boundary)"
            ),
            FitError::InvalidDirection => write!(f, "fit: zero or too small direction vector"),
            FitError::ImplausibleFit { rms, bound } => {
                write!(f, "fit: residual RMS {rms:e} m is not below the bounding plane's {bound:e} m (not the global optimum, or none exists)")
            }
            FitError::AxisAmbiguous { own, others, radii: [least, most], near } => {
                write!(
                    f,
                    "fit: not proven, because the points also lie on other cylinders{}, with diameters from {:.3} ",
                    if *near { " near the given direction" } else { "" },
                    2000.0 * least,
                )?;
                if *most > FLAT {
                    write!(f, "mm to a plane")?;
                } else {
                    write!(f, "to {:.3} mm", 2000.0 * most)?;
                }
                write!(f, ", and do not show which one the feature is: {own}")?;
                for other in others.iter().flatten() {
                    write!(f, ", or {other}")?;
                }
                if *near {
                    write!(f, ". Measure points at one more height, for example half way, and more around it, or give the exact direction of the axis where the call takes a `direction`")
                } else {
                    write!(f, ". Measure points at one more height, for example half way, or say about where the axis of the feature points: near = [0, 0, 1] if that is along z")
                }
            }
            FitError::FlaggedFit { suspect_axis: true, .. } => write!(
                f,
                "fit: refused, because the points do not show well enough where the axis is (suspect_axis): measure more points, all around the feature and over a longer part of it, or give the direction of the axis if this fit takes one"
            ),
            FitError::FlaggedFit { local_optimum_only, .. } => write!(
                f,
                "fit: refused, because a better fit is not ruled out (local_optimum_only {local_optimum_only}): measure more points, spread over the whole feature"
            ),
            FitError::MultiStartFailed { starts, first } => {
                write!(f, "fit: all {starts} starts failed (primary start: {first})")
            }
            FitError::Cancelled => write!(f, "fit: cancelled"),
            FitError::Solver(e) => write!(f, "fit: {e}"),
            FitError::Num(e) => write!(f, "fit: {e}"),
        }
    }
}

impl core::error::Error for FitError {}

/// The reason of [`FitError::Undefined`] for a cylinder whose axis is not near the given direction.
pub const NO_AXIS_NEAR: &str = "no_axis_near";

/// One of the cylinders that points lie on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    /// Metres.
    pub radius: f64,
    pub direction: V3,
}

/// Metres: a message calls a cylinder of a larger radius a plane.
pub(crate) const FLAT: f64 = 5.0;

/// To one decimal, without a sign for nothing.
fn tenths(x: f64) -> f64 {
    let t = (x * 10.0).round() / 10.0;
    if t == 0.0 {
        0.0
    } else {
        t
    }
}

impl fmt::Display for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.radius > FLAT {
            return write!(f, "a plane");
        }
        let [x, y, z] = self.direction.map(tenths);
        write!(f, "diameter {:.3} mm along [{x}, {y}, {z}]", self.radius * 2000.0)
    }
}

impl From<NumError> for FitError {
    fn from(e: NumError) -> Self {
        FitError::Num(e)
    }
}

/// Which bound an iteration hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotConvergedReason {
    /// The NLLS driver accepted `max_iter` steps without a stop.
    MaxIter,
    /// The NLLS driver rejected `fid_solv::nlls::MAX_TRIALS` consecutive trial steps.
    TrialsExhausted,
    /// The degeneracy checks' Jacobi iteration used all its sweeps.
    JacobiSweeps,
    /// The duality gap of a convex envelope fit is above its limit (`mcc_cvx`).
    DualityGap,
    /// The part is so large that the rounding of its coordinates alone is above that limit.
    RoundingAboveLimit,
}

impl NotConvergedReason {
    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            NotConvergedReason::MaxIter => "max_iter",
            NotConvergedReason::TrialsExhausted => "trials_exhausted",
            NotConvergedReason::JacobiSweeps => "jacobi_sweeps",
            NotConvergedReason::DualityGap => "duality_gap",
            NotConvergedReason::RoundingAboveLimit => "rounding_above_limit",
        }
    }
}

impl FitError {
    /// Maps an NLLS driver error run under `cfg`. `IterationLimit { last }` becomes
    /// [`FitError::NotConverged`] keeping `last`: reason [`NotConvergedReason::MaxIter`] when
    /// `last.iterations == cfg.max_iter` (the driver checks the step limit before trying a
    /// step, so only the limit can stop it there), else
    /// [`NotConvergedReason::TrialsExhausted`]. `IllConditioned` becomes
    /// [`FitError::IllConditioned`]; every other driver error is kept as [`FitError::Solver`].
    pub fn from_solver(e: SolverError, cfg: &NllsConfig) -> FitError {
        match e {
            SolverError::IterationLimit { last } => FitError::NotConverged {
                iterations: last.iterations,
                reason: if last.iterations == cfg.max_iter {
                    NotConvergedReason::MaxIter
                } else {
                    NotConvergedReason::TrialsExhausted
                },
                last: Some(last),
            },
            SolverError::IllConditioned { cond, .. } => FitError::IllConditioned { cond },
            other => FitError::Solver(other),
        }
    }
}

impl From<SolverError> for FitError {
    /// Without the configuration an `IterationLimit` cannot be told apart, so it is kept
    /// whole as [`FitError::Solver`] (with its diagnostics); use [`FitError::from_solver`] to
    /// get [`FitError::NotConverged`] with its reason. `IllConditioned` becomes
    /// [`FitError::IllConditioned`]; every other driver error is [`FitError::Solver`].
    fn from(e: SolverError) -> Self {
        match e {
            SolverError::IllConditioned { cond, .. } => FitError::IllConditioned { cond },
            other => FitError::Solver(other),
        }
    }
}

/// The error for a buffer that could not be reserved (`try_reserve_exact` failed).
pub(crate) fn alloc_failed(op: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op, detail: "allocation_failed" })
}

/// An empty vector with capacity for exactly `n` elements, reserved fallibly.
pub(crate) fn alloc<T>(op: &'static str, n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| alloc_failed(op))?;
    Ok(v)
}
