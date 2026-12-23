//! Minimum circumscribed cylinder. Spec node `KRN.ENV.MCC.CYL`.
//!
//! The smallest cylinder containing every point: the mating envelope of a shaft and the datum
//! simulator of an external cylindrical datum feature. [`fit_mcc_cylinder`] returns the full
//! [`MccCylinder`] (contacts, certificate, flags, multi-start record); [`MccCylinderFit`]
//! implements [`Fit`] for `fit.cylinder.mc@1.0.0` and fails closed on a flagged fit.
//!
//! # Pinned procedure
//!
//! 1. **Parameters.** [`FitParams::validate`]; the method must be
//!    [`Method::MinimumCircumscribed`], the weights uniform; the only constraint accepted is a
//!    fixed axis direction (`InvalidParams` `method` / `weights` / `constraints` otherwise).
//! 2. **Checks.** [`check_points`] for the cylinder (5 points, rank 3); the fit runs on the
//!    centred, scaled data `q_i` of [`Centred`].
//! 3. **Disc test** (REQ-004). With `n` the smallest principal axis of [`data_shape`] and
//!    `(e1, e2)` its basis (`KRN.LSQ.INIT` step 3), `thickness` is the range of `q . n` and
//!    `width` half the larger of the ranges of `q . e1` and `q . e2`. `thickness < DISC_RATIO *
//!    width` is [`FitError::IllConditioned`] with `cond = width / thickness` (a disc rather
//!    than a cylinder: the axis is then the disc normal and the radius is set by a ring of
//!    points with no axial extent to fix the tilt).
//! 4. **Frame and start.** Free direction: the least-squares cylinder of
//!    `ls_cyl::fit_cylinder` (seed as given) gives the axis `A` and `P0`, the foot of the
//!    perpendicular from the centroid (mid-height); its errors pass through, and a flagged
//!    least-squares fit (`local_optimum_only` or `suspect_axis`) makes this fit
//!    `local_optimum_only` (its start may be on a wrong axis). Fixed direction: `A` the
//!    constraint made unit length, `P0` the centroid. `(E1, E2)` by the basis rule. At the frame
//!    axis, `R0` is the largest distance of a point to it (a feasible radius), `w0 = R0 -` the
//!    smallest (the zone about that axis) and `L` the range of `q . A`.
//! 5. **Formulation** (`problem`): parameters `(a, b, u, v, R)` (fixed direction `(u, v, R)`)
//!    relative to the frame, rows `rho_i - R <= 0`, objective `R`; each `fid_solv::seq` step is
//!    the LP of the linearised rows. The merit is `R + 2 max(0, max_i (rho_i - R))` (the
//!    multipliers sum to 1). Step scales `1` for `a`, `b` and `R0` for `u`, `v`, `R`.
//! 6. **Starts.** `fid_solv::seq::solve` (`CertKind::Envelope`, default constants) through
//!    `fid_solv::mstart::run_listed` from the starts of the `StartSpec` with primary `[0, 0, 0, 0, R0]`, half widths `[w0 / L, w0 / L, w0, w0, 0]`
//!    (the tilt and offset the zone allows), [`DEFAULT_COUNT`] starts, the seed (or
//!    [`DEFAULT_SEED`]) and stream [`STREAM`]; tolerances [`AGREE_TOL`] (tangents) and
//!    `AGREE_TOL * R0` (lengths). Each start's radius is then lifted to the largest point
//!    distance to its axis, so every start is feasible (an infeasible start's first trust
//!    region can be too small to restore feasibility, `subproblem_infeasible`). As in
//!    `seq::solve_multi`, a start that met its stop rule but did not certify sets
//!    `local_optimum_only`. Fixed direction: one start `[0, 0, R0]`. The radius's step scale
//!    is `problem::R_SCALE` times `R0`, so the radius can always absorb an iterate's violation. Every start's result
//!    is certified by `fid_solv::cert::certify` inside `seq` (fail closed); no certified start
//!    is [`FitError::SeqFailed`] with the first start's cause.
//! 7. **Result.** From the selected certificate: the axis, the contacts (the points of its
//!    active set, ascending), the radius **recomputed from the contacts and the final axis**
//!    (the largest contact distance) and every point's distance to the axis. The largest excess
//!    of a point over that radius is `max_violation`; above [`INSIDE_TOL`] (metres) it is
//!    [`FitError::SideViolation`] (fail closed).
//! 8. **Optimality.** The certificate proves a KKT point with `n` independent active rows and
//!    positive multipliers: a **strict local minimum** ([`Optimality::StrictLocal`]). With a
//!    fixed direction the problem is convex (the smallest circle enclosing the projections), so
//!    the certified point is the **global** minimum ([`Optimality::Global`]) and
//!    `local_optimum_only` is false (REQ-003).
//! 9. **Wrong-axis guards.** Agreement of the starts is not proof of correctness (review of
//!    #358): every start can converge to the same wrong axis.
//!    - **Certificate.** `R0` is the radius of a feasible cylinder (the frame axis), so the
//!      global minimum is at most `R0`: a certified radius above `(1 + CERT_MARGIN) R0` is not
//!      the global optimum ([`FitError::ImplausibleFit`] with `rms` the radius and `bound`
//!      `R0`).
//!    - **Flag.** `zone_ratio = w / w0` with `w = R -` the smallest point distance (the zone
//!      about the fitted axis). The envelope of the measured surface has about the zone of the
//!      least-squares axis; a fit whose zone exceeds [`SUSPECT_ZONE_RATIO`] times it has moved
//!      the axis off the surface's (for example a short arc whose enclosing cylinder collapses
//!      onto its chord) and sets `suspect_axis`: axis weakly determined or wrong
//!      \[unverified threshold\].
//! 10. **Trait (fail closed).** [`MccCylinderFit`]'s [`Fit::fit`] refuses a fit with
//!     `local_optimum_only` or `suspect_axis`, and a [`Optimality::StrictLocal`] fit whose
//!     global cross-check (rule 11) did not pass, as [`FitError::FlaggedFit`];
//!     [`fit_mcc_cylinder`] returns flagged fits with their flags.
//! 11. **Global cross-check** (free direction only; reviews of #374). Every start lies in a
//!     small box about the least-squares axis, so a certified strict local minimum can be far
//!     from the global one (a short pilot diameter with ovality: the near-axis minimum is
//!     beaten by a tilted or crosswise cylinder), and a check along a few fixed directions
//!     can miss the better one. `global` runs a branch and bound over a cap cover of every
//!     axis direction (icosahedral faces split into four), with lower bounds over a cap from
//!     a farthest pair and from a support set (Lipschitz in the direction) and upper bounds
//!     from feasible cylinders at cap centres; its documentation has the bounds and their
//!     proofs. With `R` the certified radius and `tol = CROSS_TOL * R +` the certificate's
//!     value bound, the outcome is `passed` (no cylinder smaller than `R - tol`), `better` (a
//!     feasible cylinder smaller than that) or `inconclusive` (the depth or work limit ran
//!     out). Anything but `passed` makes the fit `local_optimum_only` (so refused by the
//!     trait). The better cylinder is not returned (it is feasible, not a certified minimum).
//! 12. **Without a certificate.** Form below a millionth of the size, evenly spaced points, or ovals
//!     whose opposite points carry the envelope give no certified start. The axis is then that of
//!     `radial` from the frame axis (free direction), or the smallest circle of the projections with
//!     its duality gap (`mcc_cvx`, fixed direction). A free axis rests on rule 11 alone and is
//!     `SeqFailed`, with the first start's cause, unless that passes. The same path takes over when a
//!     point lies outside a certified radius (rule 7), and when rule 11 finds a better cylinder whose
//!     direction is within [`NEAR_AXIS`] of the fit's: that one belongs to the same surface.
//! 13. **Tolerance of the cross-check.** First `CROSS_TOL * R` plus the certificate's bound; when that is
//!     inconclusive, [`FORM_TOL`] of the zone about the fitted axis. `gap` is the one that passed.
//!
//! 14. **Round the feature.** A short part also fits into a smaller cylinder that lies across it, and rule 11 finds that
//!     one. It says nothing of the part's size. [`Fit::fit_flagged`], which gives an answer with its words, then looks
//!     for a smaller cylinder among the axes that still go through the feature: those that lean from the least-squares
//!     axis by at most the angle whose tangent is the length over the diameter. Leaning so far a perfect shaft is at
//!     its widest; farther on the cylinder lies across it. A better one found there is the next start, at most
//!     [`MAX_RESTARTS`] times. The result is flagged if that proof fails, or if the axis is at the end of the
//!     region. A fit with `suspect_axis` is refused here too: its axis is not that of the surface.
//! 15. **One axis.** With few points another cylinder can lie across the feature and fit them as well. A free fit of
//!     such points is refused by the trait and by [`fit_round_the_feature`] without a direction to go by
//!     ([`FitError::AxisAmbiguous`]).
//!
//! # Determinism
//!
//! D0 for a given seed: single thread, no FMA, no `f64::min`/`max`, every sum, dot product and
//! norm through `fid_num::red`, the KNP-1 conic solver of `fid-solv`, no hash containers.

pub(crate) mod global;
mod problem;

/// Rule 11's lower bound for three projected points (the smallest enclosing circle's radius,
/// or half the longest side for a nearly degenerate triangle); public for the fixture test.
pub use global::mec3;

use core::cmp::Ordering;

use fid_kci::AlgorithmId;
use fid_num::{f, red, NumError};
use fid_solv::cert::{CertKind, Certificate};
use fid_solv::mstart::{self, MultiStartError, StartError, StartOrigin, StartSpec, StartSummary};
use fid_solv::seq::{self, SeqConfig, SolverError};
use fid_types::Determinism;

use crate::basin;
use crate::contract::{
    self, algorithm_id, check_points, command_row, data_shape, foot_of_perpendicular, normalize_direction,
    unit_direction, Centred, CommandRow, Constraint, Fit, FitDiagnostics, FitError, FitParams, FitResult,
    FittedFeature, Method, PointsView, Primitive, Stop, StopReason, Weights, V3,
};
use crate::init;
use crate::ls_cyl;
use crate::mcc_cvx;
use crate::proof;
use crate::radial::{Cloud, Goal, Radial, Shape};
use problem::{Frame, Mcc};

/// Algorithm version of `fit.cylinder.mc`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// Seed when `seed` is `None`.
pub const DEFAULT_SEED: u64 = 0;
/// Start count (the primary included).
pub const DEFAULT_COUNT: u32 = 8;
/// `fid_num::rng` stream of the starts (INIT uses 1 to 3).
pub const STREAM: u64 = 4;
/// Cap tests of the coarse proof of rule 14: a pilot of 100 mm and 2.5 mm long needs 1.4 million, in 3 s.
const ROUND_CAPS: u32 = 1 << 21;
/// Most restarts from a better axis that still goes through the feature (rule 14).
pub const MAX_RESTARTS: u32 = 8;
/// Agreement tolerance of the certified starts: tangents, and times `R0` for lengths
/// \[unverified\].
pub const AGREE_TOL: f64 = 1e-9;
/// Disc test: `thickness < DISC_RATIO * width` is `IllConditioned` (rule 3) \[unverified\].
pub const DISC_RATIO: f64 = 0.01;
/// Largest accepted excess of a point over the recomputed radius, metres (rule 7).
pub const INSIDE_TOL: f64 = 1e-12;
/// Relative margin of the certificate rule (rule 9).
pub const CERT_MARGIN: f64 = 1e-9;
/// `zone_ratio` above which `suspect_axis` is set (rule 9) \[unverified\].
pub const SUSPECT_ZONE_RATIO: f64 = 3.0;
/// Relative tolerance of the global cross-check, on top of the certificates' value bounds
/// (rule 11).
pub const CROSS_TOL: f64 = 1e-9;

/// The wider tolerance of the cross-check, as a fraction of the zone about the axis (rule 13).
pub const FORM_TOL: f64 = 0.01;
/// Chord of the directions about the axis in which a better cylinder is one of the same surface (rule
/// 12) \[unverified\].
pub const NEAR_AXIS: f64 = 0.1;
/// Cap tests of the first look (rule 13).
const FIRST_CAPS: u32 = 1 << 15;

const OP: &str = "fit.mcc_cyl";

/// The trait implementation of `fit.cylinder.mc@1.0.0` (rule 10).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MccCylinderFit;

/// What the certificate proves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Optimality {
    /// A strict local minimum (free direction).
    StrictLocal,
    /// The global minimum (fixed direction: a convex problem).
    Global,
}

impl Optimality {
    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Optimality::StrictLocal => "strict_local",
            Optimality::Global => "global",
        }
    }
}

/// The outcome of the global cross-check (rule 11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrossOutcome {
    /// No cylinder, in any direction, is smaller than the fit's radius less `tol`.
    Passed,
    /// A feasible cylinder is smaller: the fit is not the global minimum.
    Better,
    /// The work limits ran out before every cap was decided.
    Inconclusive,
}

impl CrossOutcome {
    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            CrossOutcome::Passed => "passed",
            CrossOutcome::Better => "better",
            CrossOutcome::Inconclusive => "inconclusive",
        }
    }
}

/// The global cross-check of a free-direction fit (rule 11).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrossCheck {
    pub outcome: CrossOutcome,
    /// Cap tests and full (all-point) tests run, and the deepest cap level reached.
    pub caps: u32,
    pub full_tests: u32,
    pub depth: u32,
    /// `better`: a direction (unit) and the radius of a feasible cylinder along it (metres),
    /// smaller than the fit's.
    pub better: Option<(V3, f64)>,
}

/// A minimum circumscribed cylinder with its record (REQ-002).
#[derive(Debug, Clone, PartialEq)]
pub struct MccCylinder {
    pub algorithm: AlgorithmId,
    /// The cylinder through the foot of the perpendicular from the centroid (metres), axis
    /// canonical, radius recomputed from the contacts (rule 7).
    pub feature: FittedFeature,
    /// Signed distance of each point to the surface (`rho_i - R`, metres; not above
    /// `INSIDE_TOL`).
    pub residuals: Vec<f64>,
    /// Point indices of the certified active set, ascending.
    pub contacts: Vec<u32>,
    /// `max(0, max_i (rho_i - R))`, metres.
    pub max_violation: f64,
    /// The certificate of the selected start, `local_optimum_only` set when flagged; `None` when no
    /// start was certified (rule 12).
    pub certificate: Option<Certificate>,
    /// How far the radius can be from the smallest one, metres: the tolerance of the cross-check that
    /// passed, or the duality gap of a fixed direction, and `max_violation`, by which a point stands out of the
    /// radius of the contacts. Without a proof it is the radius.
    pub gap: f64,
    pub optimality: Optimality,
    /// The certified starts agree (`mstart`'s agreement).
    pub agreement: bool,
    /// Starts disagree, a start converged but did not certify, the least-squares start was
    /// flagged, or the global cross-check did not pass.
    pub local_optimum_only: bool,
    /// The global cross-check (rule 11; `None` for a fixed direction) and whether it passed
    /// (true for a fixed direction, whose certified minimum is global).
    pub cross_check: Option<CrossCheck>,
    pub cross_check_passed: bool,
    /// The cross-check that passed looked at every direction, and not only at those round the feature (rule 14).
    pub everywhere: bool,
    /// Axis weakly determined or wrong (rule 9).
    pub suspect_axis: bool,
    /// `R0` (metres) and `w / w0` (rule 9).
    pub start_radius: f64,
    pub zone_ratio: f64,
    /// The starts (frame parameters, scaled units) and one outcome per start: the certified
    /// value and parameters, or the start's error.
    pub starts: Vec<Vec<f64>>,
    pub per_start: Vec<StartSummary<SolverError>>,
    pub best_index: u32,
    pub origin: StartOrigin,
}

fn alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    Ok(v)
}

fn cert_err(e: fid_solv::cert::CertError) -> FitError {
    match e {
        fid_solv::cert::CertError::Numeric(n) => FitError::Num(n),
        _ => FitError::Num(NumError::Domain { op: OP, detail: "problem" }),
    }
}

/// The algorithm ID.
pub fn algorithm() -> AlgorithmId {
    algorithm_id(Primitive::Cylinder, Method::MinimumCircumscribed, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Cylinder.slug().to_string(),
        method: Method::MinimumCircumscribed.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row `fit.mc_cylinder@1` (W2, dry run R1, D0 per seed).
pub fn mcc_command_row() -> Result<CommandRow, FitError> {
    command_row(Primitive::Cylinder, Method::MinimumCircumscribed, VERSION, Determinism::D0)
}

fn seq_cause(e: &StartError<SolverError>) -> &'static str {
    match e {
        StartError::Solver(s) => s.cause.code(),
        StartError::Numeric(_) => "numeric",
        StartError::ParamLength { .. } => "param_length",
    }
}

/// Rule 3.
fn disc_test(c: &Centred) -> Result<(), FitError> {
    let n = data_shape(c)?.axes[2];
    let (e1, e2) = init::basis(n)?;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for q in c.xyz().chunks_exact(3) {
        for (k, d) in [n, e1, e2].iter().enumerate() {
            let x = red::dot(q, d)?;
            lo[k] = f::total_min(lo[k], x)?;
            hi[k] = f::total_max(hi[k], x)?;
        }
    }
    let thickness = hi[0] - lo[0];
    let width = f::total_max(hi[1] - lo[1], hi[2] - lo[2])? / 2.0;
    if f::total_cmp(thickness, DISC_RATIO * width)? == Ordering::Less {
        let cond = if thickness > 0.0 { Some(width / thickness) } else { None };
        return Err(FitError::IllConditioned { cond });
    }
    Ok(())
}

/// Rule 1. Returns the fixed direction, if any.
fn constraints(pts: &PointsView<'_>, params: &FitParams) -> Result<Option<V3>, FitError> {
    params.validate(pts)?;
    if params.method != Method::MinimumCircumscribed {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if params
        .constraints
        .iter()
        .any(|c| !matches!(c, Constraint::FixedAxisDirection(_) | Constraint::NearAxisDirection(_)))
    {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    Ok(params.fixed_axis_direction())
}

/// The frame from the least-squares fit (rule 4) and whether that fit was flagged.
fn ls_frame(
    pts: &PointsView<'_>,
    params: &FitParams,
    c: &Centred,
    near: Option<V3>,
    seed: u64,
) -> Result<(Frame, bool), FitError> {
    let mut lp = FitParams::new(Method::LeastSquares);
    lp.thresholds = params.thresholds;
    let any = ls_cyl::fit_any_cylinder(pts, &lp, Some(seed));
    let ls = match near.or(params.near_axis_direction()) {
        // The best of all is taken as it is where it is the one that is meant.
        Some(d) if !any.as_ref().is_ok_and(|ls| ls_cyl::is_near(ls, d)) => {
            ls_cyl::fit_cylinder_near(pts, &lp, d, Some(seed))?
        }
        _ => any?,
    };
    let (p, d) = match ls.result.feature {
        FittedFeature::Cylinder { p, d, .. } => (p, d),
        _ => return Err(FitError::InvalidParams { field: "start" }),
    };
    let a = unit_direction(d)?;
    let (e1, e2) = init::basis(a)?;
    Ok((Frame { p0: c.map().forward(p)?, a, e1, e2 }, ls.local_optimum_only || ls.suspect_axis))
}

/// The fit from the least-squares start (or the fixed direction), with its record.
///
/// # Errors
///
/// `InvalidParams` (rule 1), the checks' errors, `IllConditioned` (disc, rule 3), the
/// least-squares fit's errors, [`FitError::SeqFailed`] when no start certifies,
/// [`FitError::SideViolation`] and [`FitError::ImplausibleFit`] (rules 7 and 9).
pub fn fit_mcc_cylinder(pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<MccCylinder, FitError> {
    near_mcc(pts, params, None, seed)
}

/// [`fit_mcc_cylinder`] about the least-squares axis near a direction.
fn near_mcc(
    pts: &PointsView<'_>,
    params: &FitParams,
    near: Option<V3>,
    seed: Option<u64>,
) -> Result<MccCylinder, FitError> {
    let fixed = constraints(pts, params)?;
    let (c, _) = check_points(Primitive::Cylinder, pts, &params.thresholds)?;
    disc_test(&c)?;
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let (fr, ls_flagged) = match fixed {
        Some(fd) => {
            let a = normalize_direction(fd)?;
            let (e1, e2) = init::basis(a)?;
            (Frame { p0: [0.0; 3], a, e1, e2 }, false)
        }
        None => ls_frame(pts, params, &c, near, seed)?,
    };
    if fixed.is_some() {
        return run((&c, pts.stop()), fr, false, ls_flagged, seed);
    }
    free((&c, pts.stop()), fr, ls_flagged, seed)
}

/// Rules 11 to 13 about [`run`] for a free direction.
fn free(c: Asked<'_>, fr: Frame, ls_flagged: bool, seed: u64) -> Result<MccCylinder, FitError> {
    let m = checked(c, fr, ls_flagged, seed)?;
    if m.certificate.is_none() && !m.cross_check_passed {
        let cause = m.per_start.first().map_or("no_starts", |s| match s {
            StartSummary::Failed(e) => seq_cause(e),
            StartSummary::Converged { .. } => "side_violation",
        });
        return Err(FitError::SeqFailed { cause, starts: DEFAULT_COUNT });
    }
    Ok(m)
}

/// [`free`] without the refusal of a fit that has neither a certificate nor a proof.
fn checked(c: Asked<'_>, fr: Frame, ls_flagged: bool, seed: u64) -> Result<MccCylinder, FitError> {
    let mut m = run(c, fr, true, ls_flagged, seed)?;
    cross_check(c, &mut m)?;
    let better = m.cross_check.filter(|x| x.outcome == CrossOutcome::Better).and_then(|x| x.better);
    if let (Some((d, _)), FittedFeature::Cylinder { d: a, .. }) = (better, &m.feature) {
        let away = |s: f64| red::norm2(&[d[0] - s * a[0], d[1] - s * a[1], d[2] - s * a[2]]);
        if f::total_min(away(1.0)?, away(-1.0)?)? <= NEAR_AXIS {
            let (e1, e2) = init::basis(d)?;
            let near = Frame { p0: fr.p0, a: d, e1, e2 };
            let failed = Failed { cause: "better_axis", starts: m.starts.clone(), per_start: m.per_start.clone() };
            if let Ok(mut n) = uncertified(c, near, true, ls_flagged, m.start_radius, failed) {
                cross_check(c, &mut n)?;
                if n.cross_check_passed {
                    m = n;
                }
            }
            c.1.go_on()?;
        }
    }
    Ok(m)
}

/// The fit for whoever takes an answer with its words, and whether it is proven to be the smallest cylinder that goes
/// round the feature (rule 14). Of a proof that is about the region only, `cross_check` is the one in the region,
/// there is no certificate, and `local_optimum_only` is false. Without a proof that flag is set and `gap` is the radius.
///
/// `near` is the direction of the feature, where it is known, for example from the CAD model. The least-squares axis at
/// the middle of the region is then the one near it. With few points another cylinder can lie across the feature and
/// fit as well. Whoever gives `near` looks at how far the axis is from it.
///
/// # Errors
///
/// As [`fit_mcc_cylinder`], but not for want of a certified start, and without `near`
/// [`FitError::AxisAmbiguous`]. The caller looks at `suspect_axis`.
pub fn fit_round_the_feature(
    pts: &PointsView<'_>,
    params: &FitParams,
    near: Option<V3>,
    seed: Option<u64>,
) -> Result<(MccCylinder, bool), FitError> {
    let ((mut m, proven), doubt) = match near {
        Some(_) => (round(pts, params, near, false, seed)?, None),
        // Whoever knows no direction hears that the points do not show one.
        None => ls_cyl::of_one_axis(
            pts,
            params,
            |(m, _): &(MccCylinder, bool)| &m.feature,
            |near| round(pts, params, near, false, seed),
        )?,
    };
    flagged(&mut m, proven);
    m.local_optimum_only |= doubt.is_some();
    Ok((m, proven))
}

/// The smallest cylinder round a feature whose direction is about `near`, proven to a hundredth of the form at least,
/// and whether that proof is about every axis or only about those that go through the feature (rule 14); `None` without
/// one. For a datum, which is taken with such a proof: a finer one is not looked for, and nothing is searched twice.
///
/// # Errors
///
/// As [`fit_mcc_cylinder`], but not for want of a certified start. The caller looks at `suspect_axis` and at how far the
/// axis is from `near`.
pub fn fit_datum_cylinder(
    pts: &PointsView<'_>,
    params: &FitParams,
    near: V3,
    seed: Option<u64>,
) -> Result<(MccCylinder, Option<bool>), FitError> {
    let (mut m, proven) = round(pts, params, Some(near), true, seed)?;
    let everywhere = m.everywhere;
    flagged(&mut m, proven);
    Ok((m, proven.then_some(everywhere)))
}

fn flagged(m: &mut MccCylinder, proven: bool) {
    if !proven {
        // Nothing is known then of how small it can be.
        (m.gap, m.local_optimum_only) = (radius(m), true);
    } else if m.local_optimum_only && m.cross_check_passed {
        // The flag was about the starts. The search has looked at every axis in the region.
        (m.local_optimum_only, m.certificate) = (false, None);
    }
}

fn axis(m: &MccCylinder) -> Option<V3> {
    match m.feature {
        FittedFeature::Cylinder { d, .. } => Some(d),
        _ => None,
    }
}

fn round(
    pts: &PointsView<'_>,
    params: &FitParams,
    near: Option<V3>,
    coarse: bool,
    seed: Option<u64>,
) -> Result<(MccCylinder, bool), FitError> {
    if constraints(pts, params)?.is_some() {
        return fit_mcc_cylinder(pts, params, seed).map(|m| (m, true));
    }
    let (c, _) = check_points(Primitive::Cylinder, pts, &params.thresholds)?;
    disc_test(&c)?;
    let c = (&c, pts.stop());
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let (fr, ls_flagged) = ls_frame(pts, params, c.0, near, seed)?;
    let mut m = checked(c, fr, ls_flagged, seed)?;
    let off = near.is_some_and(|near| !axis(&m).is_some_and(|d| ls_cyl::near_axis(d, near)));
    if m.cross_check_passed && coarse && !off {
        return Ok((m, true));
    }
    if off {
        // The start of what follows is the axis of the feature, not that of a cylinder across it.
        let failed = Failed { cause: "better_axis", starts: m.starts.clone(), per_start: m.per_start.clone() };
        m = uncertified(c, fr, true, ls_flagged, m.start_radius, failed)?;
    }
    if m.cross_check_passed && m.gap <= f::total_max(proof::ABS, proof::REL * m.stats_span())? {
        return Ok((m, true));
    }
    let q = c.0.xyz();
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for x in q.chunks_exact(3) {
        let t = red::dot(x, &fr.a)?;
        lo = f::total_min(lo, t)?;
        hi = f::total_max(hi, t)?;
    }
    let map = *c.0.map();
    // The chord of the tilt whose tangent is the length over the diameter.
    let r0 = map.forward_length(m.start_radius)?;
    let (x, y) = (2.0 * r0, hi - lo);
    let cos = x / red::norm2(&[x, y])?;
    let reach = f::sqrt(2.0 * (1.0 - cos))?;
    for _ in 0..=MAX_RESTARTS {
        let FittedFeature::Cylinder { p, d, r } = m.feature else {
            return Err(FitError::InvalidParams { field: "feature" });
        };
        let (p, r) = (map.forward(p)?, map.forward_length(r)?);
        let chord = |s: f64| red::norm2(&[d[0] - s * fr.a[0], d[1] - s * fr.a[1], d[2] - s * fr.a[2]]);
        // At the end of the region a smaller one goes on beyond it.
        if f::total_min(chord(1.0)?, chord(-1.0)?)? > 0.99 * reach {
            return Ok((m, false));
        }
        let (tight, wide) = tolerances(&m, r, &map)?;
        let near = basin::circumscribed(q, (p, d), r, &m.contacts)?;
        let mut found = None;
        // Between the two what a user takes for proven: half of `proof::REL`, for the rest of the gap.
        let fine = f::total_max(tight, 0.5 * (proof::REL / FORM_TOL) * wide)?;
        for (tol, caps) in [(tight, FIRST_CAPS), (fine, global::MAX_CAPS), (wide, ROUND_CAPS)] {
            if coarse && caps == global::MAX_CAPS {
                continue;
            }
            let limits = (caps, global::MAX_FULL);
            let s = global::search_region((q, c.1), &m.contacts, r, tol, limits, (d, near), Some((fr.a, reach)))?;
            let open = s.outcome == CrossOutcome::Inconclusive;
            found = Some((s, tol));
            if !open {
                break;
            }
        }
        let Some((s, tol)) = found else { return Ok((m, false)) };
        if s.outcome == CrossOutcome::Passed {
            m.gap = map.inverse_length(tol)? + m.max_violation;
            if !m.cross_check_passed {
                let (caps, full_tests, depth) = (s.caps, s.full, s.depth);
                m.cross_check = Some(CrossCheck { outcome: s.outcome, caps, full_tests, depth, better: None });
                (m.cross_check_passed, m.local_optimum_only, m.certificate) = (true, false, None);
                m.everywhere = false;
            }
            return Ok((m, true));
        }
        // A coarser proof than this one may be there already.
        let Some((better, _)) = s.better else {
            let coarse = m.cross_check_passed;
            return Ok((m, coarse));
        };
        let a = normalize_direction(better)?;
        let (e1, e2) = init::basis(a)?;
        let failed = Failed { cause: "better_axis", starts: m.starts.clone(), per_start: m.per_start.clone() };
        let n = uncertified(c, Frame { p0: fr.p0, a, e1, e2 }, true, ls_flagged, m.start_radius, failed);
        c.1.go_on()?;
        match n {
            Ok(n) if radius(&n) < radius(&m) => m = n,
            _ => return Ok((m, false)),
        }
    }
    Ok((m, false))
}

impl MccCylinder {
    /// The spread of the residuals.
    fn stats_span(&self) -> f64 {
        let (lo, hi) = self.residuals.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), r| {
            (if *r < lo { *r } else { lo }, if *r > hi { *r } else { hi })
        });
        hi - lo
    }
}

fn radius(m: &MccCylinder) -> f64 {
    if let FittedFeature::Cylinder { r, .. } = m.feature {
        r
    } else {
        f64::INFINITY
    }
}

/// Rule 13: the tolerance that is tried first, and the one that is enough; scaled units.
fn tolerances(m: &MccCylinder, r: f64, map: &contract::Normalisation) -> Result<(f64, f64), FitError> {
    let tight = CROSS_TOL * r + m.certificate.as_ref().map_or(0.0, Certificate::value_bound);
    // The zone about the axis: the residuals reach from minus it to 0.
    let mut zone = 0.0;
    for x in &m.residuals {
        zone = f::total_max(zone, -x)?;
    }
    Ok((tight, f::total_max(tight, FORM_TOL * map.forward_length(zone)?)?))
}

/// The fit from a caller-supplied frame (SI metres: a point on the start axis and its
/// direction), as the command's start override. Free direction only.
///
/// # Errors
///
/// As [`fit_mcc_cylinder`].
pub fn fit_mcc_cylinder_from(
    pts: &PointsView<'_>,
    params: &FitParams,
    point: V3,
    axis: V3,
    seed: Option<u64>,
) -> Result<MccCylinder, FitError> {
    if constraints(pts, params)?.is_some() {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    let (c, _) = check_points(Primitive::Cylinder, pts, &params.thresholds)?;
    disc_test(&c)?;
    let a = unit_direction(axis)?;
    let (e1, e2) = init::basis(a)?;
    let fr = Frame { p0: c.map().forward(point)?, a, e1, e2 };
    let seed = seed.unwrap_or(DEFAULT_SEED);
    free((&c, pts.stop()), fr, false, seed)
}

/// Rule 11: the global cross-check of a free-direction fit `m`. Sets `m.cross_check`,
/// `m.cross_check_passed` and, when it did not pass, `local_optimum_only` (on the record and
/// the certificate).
fn cross_check((c, stop): Asked<'_>, m: &mut MccCylinder) -> Result<(), FitError> {
    let map = *c.map();
    let (p, d, r) = match m.feature {
        FittedFeature::Cylinder { p, d, r } => (map.forward(p)?, d, map.forward_length(r)?),
        _ => return Err(FitError::InvalidParams { field: "feature" }),
    };
    let (tight, wide) = tolerances(m, r, &map)?;
    let near = basin::circumscribed(c.xyz(), (p, d), r, &m.contacts)?;
    let mut s = global::search_about((c.xyz(), stop), &m.contacts, r, tight, (d, near), FIRST_CAPS)?;
    let mut tol = tight;
    if s.outcome == CrossOutcome::Inconclusive {
        s = global::search_about((c.xyz(), stop), &m.contacts, r, wide, (d, near), global::MAX_CAPS)?;
        tol = wide;
    }
    let better = match s.better {
        Some((d, ub)) => Some((normalize_direction(d)?, map.inverse_length(ub)?)),
        None => None,
    };
    let passed = s.outcome == CrossOutcome::Passed;
    m.cross_check = Some(CrossCheck { outcome: s.outcome, caps: s.caps, full_tests: s.full, depth: s.depth, better });
    m.cross_check_passed = passed;
    if passed {
        m.gap = map.inverse_length(tol)? + m.max_violation;
    } else {
        // Nothing is known then of how small it can be.
        m.gap = radius(m);
        m.local_optimum_only = true;
        if let Some(cert) = m.certificate.as_mut().filter(|c| !c.flags().local_optimum_only) {
            cert.set_local_optimum_only()
                .map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "cert_flag" }))?;
        }
    }
    Ok(())
}

/// The points, and the question whether the fit is still wanted.
type Asked<'a> = (&'a Centred, Stop<'a>);

fn run((c, stop): Asked<'_>, fr: Frame, dir: bool, ls_flagged: bool, seed: u64) -> Result<MccCylinder, FitError> {
    let map = *c.map();
    let mut data_scale = 0.0_f64;
    for &x in c.xyz() {
        data_scale = f::total_max(data_scale, x.abs())?;
    }
    let mut prob = Mcc { q: c.xyz(), fr, dir, len_scale: 1.0, data_scale, r0: 1.0, stop };
    let zero: Vec<f64> = if dir { vec![0.0; 5] } else { vec![0.0; 3] };
    let (r0, lo0) = prob.extremes(&zero).map_err(cert_err)?;
    let w0 = r0 - lo0;
    let mut tlo = f64::INFINITY;
    let mut thi = f64::NEG_INFINITY;
    for q in c.xyz().chunks_exact(3) {
        let t = red::dot(q, &fr.a)?;
        tlo = f::total_min(tlo, t)?;
        thi = f::total_max(thi, t)?;
    }
    let len = thi - tlo;
    prob.r0 = r0;
    prob.len_scale = r0;
    data_scale = f::total_max(data_scale, r0)?;
    prob.data_scale = data_scale;
    let tilt = if len > 0.0 { w0 / len } else { 0.0 };
    let spec = if dir {
        StartSpec {
            primary: vec![0.0, 0.0, 0.0, 0.0, r0],
            half_widths: vec![tilt, tilt, w0, w0, 0.0],
            count: DEFAULT_COUNT,
            seed,
            stream: STREAM,
            tolerances: vec![AGREE_TOL, AGREE_TOL, AGREE_TOL * r0, AGREE_TOL * r0, AGREE_TOL * r0],
        }
    } else {
        StartSpec {
            primary: vec![0.0, 0.0, r0],
            half_widths: vec![0.0; 3],
            count: 1,
            seed,
            stream: STREAM,
            tolerances: vec![AGREE_TOL * r0; 3],
        }
    };
    let cfg = SeqConfig::new(CertKind::Envelope);
    // Rule 6: the seeded starts, each lifted to a feasible radius (the largest distance to its
    // axis), so every start's first subproblem is feasible at a zero step.
    let generated = mstart::generate_starts(&spec).map_err(|_| FitError::InvalidParams { field: "start_spec" })?;
    let mut starts = alloc(generated.len())?;
    for mut st in generated {
        let (hi, _) = prob.extremes(&st).map_err(cert_err)?;
        if let Some(r) = st.last_mut() {
            *r = hi;
        }
        starts.push(st);
    }
    let out = match mstart::run_listed(&starts, &spec.tolerances, |start| {
        let o = seq::solve(&prob, start, &cfg)?;
        let value = o.certified.value();
        let params = o.certified.params().to_vec();
        Ok((o, value, params))
    }) {
        Ok(o) => o,
        Err(MultiStartError::AllFailed(errs)) => {
            stop.go_on()?;
            let cause = errs.first().map_or("no_starts", seq_cause);
            let per_start = errs.into_iter().map(StartSummary::Failed).collect();
            let failed = Failed { cause, starts, per_start };
            return uncertified((c, stop), fr, dir, ls_flagged, map.inverse_length(r0)?, failed);
        }
        Err(MultiStartError::InvalidSpec(_)) => return Err(FitError::InvalidParams { field: "start_spec" }),
    };
    stop.go_on()?;
    // As `seq::solve_multi`: a start that met its stop rule but did not certify found a point
    // the run cannot vouch for, so it never counts as agreeing.
    let converged_but_failed =
        out.per_start.iter().any(|s| matches!(s, StartSummary::Failed(StartError::Solver(e)) if e.converged));
    let certified = &out.best.certified;
    let p = certified.params().to_vec();
    let mut contacts: Vec<u32> = alloc(certified.certificate().active_set().len())?;
    contacts.extend(certified.certificate().active_set().iter().map(|l| l.point));
    contacts.sort_unstable();
    let dists = prob.distances(&p).map_err(cert_err)?;
    // Rule 7: the radius from the contacts and the final axis.
    let mut r = 0.0_f64;
    for &k in &contacts {
        r = f::total_max(r, *dists.get(k as usize).ok_or(FitError::InvalidParams { field: "contacts" })?)?;
    }
    let mut lo = f64::INFINITY;
    let mut res = alloc(dists.len())?;
    let mut worst = (0usize, 0.0_f64);
    for (i, &d) in dists.iter().enumerate() {
        let e = map.inverse_length(d - r)?;
        if f::total_cmp(e, worst.1)? == Ordering::Greater {
            worst = (i, e);
        }
        lo = f::total_min(lo, d)?;
        res.push(e);
    }
    if f::total_cmp(worst.1, INSIDE_TOL)? == Ordering::Greater {
        let failed = Failed { cause: "side_violation", starts: out.starts, per_start: out.per_start };
        return uncertified((c, stop), fr, dir, ls_flagged, map.inverse_length(r0)?, failed);
    }
    let r_si = map.inverse_length(r)?;
    let r0_si = map.inverse_length(r0)?;
    if f::total_cmp(r, (1.0 + CERT_MARGIN) * r0)? == Ordering::Greater {
        return Err(FitError::ImplausibleFit { rms: r_si, bound: r0_si });
    }
    let zone_ratio = if w0 > 0.0 { (r - lo) / w0 } else { f64::INFINITY };
    let suspect = f::total_cmp(zone_ratio, SUSPECT_ZONE_RATIO)? == Ordering::Greater;
    let (foot, d) = prob.line(&p).map_err(cert_err)?;
    let feature = map.inverse_feature(&FittedFeature::Cylinder { p: foot, d, r })?.canonical()?;
    let local_optimum_only = dir && (out.local_optimum_only || converged_but_failed || ls_flagged);
    let mut certificate = out.best.certified.clone().into_certificate();
    if local_optimum_only && !certificate.flags().local_optimum_only {
        certificate
            .set_local_optimum_only()
            .map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "cert_flag" }))?;
    }
    Ok(MccCylinder {
        algorithm: algorithm(),
        feature,
        residuals: res,
        contacts,
        max_violation: f::total_max(0.0, worst.1)?,
        gap: map.inverse_length(certificate.value_bound())? + f::total_max(0.0, worst.1)?,
        certificate: Some(certificate),
        optimality: if dir { Optimality::StrictLocal } else { Optimality::Global },
        agreement: out.agreement,
        local_optimum_only,
        cross_check: None,
        // A fixed direction is global (rule 8); a free one is set by rule 11.
        cross_check_passed: !dir,
        everywhere: true,
        suspect_axis: suspect,
        start_radius: r0_si,
        zone_ratio,
        starts: out.starts,
        per_start: out.per_start,
        best_index: out.best_index,
        origin: out.origin,
    })
}

/// The starts that gave no certified result, and why.
struct Failed {
    cause: &'static str,
    starts: Vec<Vec<f64>>,
    per_start: Vec<StartSummary<SolverError>>,
}

/// Rule 12: the fit without a certificate from the frame axis.
fn uncertified(
    (c, stop): Asked<'_>,
    fr: Frame,
    dir: bool,
    ls_flagged: bool,
    start_radius: f64,
    failed: Failed,
) -> Result<MccCylinder, FitError> {
    let map = *c.map();
    let refuse = || FitError::SeqFailed { cause: failed.cause, starts: if dir { DEFAULT_COUNT } else { 1 } };
    let (frame, cloud) = Cloud::about(c.xyz(), (fr.p0, fr.a), (fr.e1, fr.e2), stop)?;
    let (x, contacts, gap) = if dir {
        if cloud.h <= 0.0 {
            return Err(refuse());
        }
        let fit = Radial { shape: Shape::Axis(&cloud), goal: Goal::Outer, region: None, stop };
        let b = fit.best(&[0.0; 4])?;
        let x = <[f64; 4]>::try_from(b.x.as_slice()).map_err(|_| refuse())?;
        (x, b.outer, 0.0)
    } else {
        let flat: Vec<f64> = cloud.l.chunks_exact(3).flat_map(|p| [p[0], p[1], 0.0]).collect();
        let b = mcc_cvx::enclosing(&flat, 2)?;
        ([b.centre[0], b.centre[1], b.centre[0], b.centre[1]], b.contacts, b.gap)
    };
    let (a, b) = (frame.out(x[0], x[1], -cloud.h), frame.out(x[2], x[3], cloud.h));
    let d = if dir { unit_direction([b[0] - a[0], b[1] - a[1], b[2] - a[2]])? } else { fr.a };
    let foot = foot_of_perpendicular([0.0; 3], a, d)?;
    let dists = cloud.distances(&x)?;
    let (mut r, mut lo) = (0.0, f64::INFINITY);
    for &x in &dists {
        r = f::total_max(r, x)?;
        lo = f::total_min(lo, x)?;
    }
    let residuals = dists.iter().map(|x| map.inverse_length(x - r)).collect::<Result<Vec<_>, _>>()?;
    let start = cloud.distances(&[0.0; 4])?;
    let (mut hi0, mut lo0) = (0.0, f64::INFINITY);
    for &x in &start {
        hi0 = f::total_max(hi0, x)?;
        lo0 = f::total_min(lo0, x)?;
    }
    let zone_ratio = if hi0 > lo0 { (r - lo) / (hi0 - lo0) } else { 1.0 };
    Ok(MccCylinder {
        algorithm: algorithm(),
        feature: map.inverse_feature(&FittedFeature::Cylinder { p: foot, d, r })?.canonical()?,
        residuals,
        contacts,
        max_violation: 0.0,
        certificate: None,
        gap: map.inverse_length(gap)?,
        optimality: if dir { Optimality::StrictLocal } else { Optimality::Global },
        agreement: false,
        local_optimum_only: dir && ls_flagged,
        cross_check: None,
        cross_check_passed: !dir,
        everywhere: true,
        suspect_axis: f::total_cmp(zone_ratio, SUSPECT_ZONE_RATIO)? == Ordering::Greater,
        start_radius,
        zone_ratio,
        starts: failed.starts,
        per_start: failed.per_start,
        best_index: 0,
        origin: StartOrigin::Listed,
    })
}

impl Fit for MccCylinderFit {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm()
    }

    /// Rule 10: fails closed on a flagged fit ([`to_fit_result`]).
    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        match ls_cyl::of_one_axis(pts, params, |m: &MccCylinder| &m.feature, |near| near_mcc(pts, params, near, seed))?
        {
            (_, Some(doubt)) => Err(doubt),
            (m, None) => to_fit_result(m),
        }
    }

    /// Rule 14: an answer without a proof is given with its flag.
    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        fit_round_the_feature(pts, params, None, seed).and_then(|(m, _)| with_flag(m))
    }
}

/// Rule 10: the contract summary of a fit, refusing a flagged one ([`FitError::FlaggedFit`]).
/// Diagnostics: rank the parameter count, `cond` the
/// certificate's condition estimate, `grad_norm` 0 and `iterations` 0 (iterates are not values
/// of record), stop `exchange`; the contract certificate has the contacts as support and as gap the
/// tolerance of the cross-check that passed (rule 13), or the bound of a fixed direction.
///
/// # Errors
///
/// [`FitError::FlaggedFit`] for a flagged fit, and the contract's assembly errors.
pub fn to_fit_result(m: MccCylinder) -> Result<FitResult, FitError> {
    // A strict local minimum is accepted only with a passed cross-check (rule 11); a fit
    // without one is reported as `local_optimum_only`.
    let unchecked = m.optimality == Optimality::StrictLocal && !m.cross_check_passed;
    if m.local_optimum_only || m.suspect_axis || unchecked {
        return Err(FitError::FlaggedFit {
            local_optimum_only: m.local_optimum_only || unchecked,
            suspect_axis: m.suspect_axis,
            rms_ratio: m.zone_ratio,
        });
    }
    assemble(m)
}

/// The contract summary of `m` with its flag `local_optimum_only`; one whose axis is not that of the surface is refused.
///
/// # Errors
///
/// [`FitError::FlaggedFit`] for `suspect_axis`, and the contract's assembly errors.
pub fn with_flag(m: MccCylinder) -> Result<(FitResult, bool), FitError> {
    if m.suspect_axis {
        return to_fit_result(m).map(|r| (r, false));
    }
    let flag = m.local_optimum_only;
    assemble(m).map(|r| (r, flag))
}

fn assemble(m: MccCylinder) -> Result<FitResult, FitError> {
    let diagnostics = FitDiagnostics {
        grad_norm: 0.0,
        rank: if m.optimality == Optimality::Global { 3 } else { 5 },
        cond: m.certificate.as_ref().map_or(0.0, Certificate::cond),
        iterations: 0,
        stop: StopReason::Exchange,
    };
    let mut support = alloc(m.contacts.len())?;
    support.extend(m.contacts.iter().map(|&i| i as usize));
    let cert = contract::Certificate { support, gap: m.gap };
    FitResult::assemble(&m.feature, m.residuals, diagnostics, Some(cert), m.algorithm)
}
