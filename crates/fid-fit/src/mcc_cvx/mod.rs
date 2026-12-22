//! Minimum circumscribed 2D circle and sphere. Spec node `KRN.ENV.MCC.CVX`.
//!
//! The smallest circle (in a projection plane) or sphere that contains every point: the mating
//! envelope of a shaft section or a ball. The problem is convex, so its optimum is global and a
//! duality gap proves it. [`fit_mcc_circle2d`] and [`fit_mcc_sphere`] return the full [`MccBall`];
//! [`MccCircle2Fit`] and [`MccSphereFit`] implement [`Fit`] for `fit.circle2.mc@1.0.0` and
//! `fit.sphere.mc@1.0.0`. The IDs use the shared contract's slugs, as `mcc_cyl` and `mic_cirsph`;
//! the leaf's text says `circle2d` / `mcc`.
//!
//! # Pinned procedure
//!
//! 1. **Parameters.** [`FitParams::validate`]; the method must be
//!    [`Method::MinimumCircumscribed`], the weights uniform; a projection plane is accepted for the
//!    circle, no constraint for the sphere (`InvalidParams` `method` / `weights` / `constraints`).
//!    A primitive outside [`MCC_DEFINED`] is `MethodUndefined` ([`check_defined`], REQ-004).
//! 2. **Projection** (circle), as `mic_cirsph`: `ls_lin::projection_frame`, subnormal coordinates
//!    flushed to `+0`, `z = 0`.
//! 3. **Checks.** `contract::check_points` (count and rank: `TooFewPoints`, `Collinear`,
//!    `Coplanar`). Angular coverage is not checked: the enclosing problem is well posed on any arc.
//!    Everything below runs on the centred, scaled points `q_i`.
//! 4. **Conic solve** (`cone`). `min r` subject to `|q_i - c| <= r`, one second-order cone per
//!    point, by `fid_solv::conic::solve_socp`. A cloud of more than [`CONE_MAX`] points is solved
//!    on the extreme points of [`mic_tr::DIRS2`] or [`mic_tr::DIRS3`] and an even stride; the
//!    points left out are handled by rule 5. A failed solve is `SeqFailed{cause: "conic"}`.
//! 5. **Contact set.** The `dim + 2` points of largest cone multiplier (ties by index) give a first
//!    basis; then the exchange: the point farthest from the centre, over **every** point, enters,
//!    and the smallest ball of basis plus that point (at most `dim + 2` points, every subset of 2
//!    to `dim + 1` tried, `basis`; when rounding leaves none that holds them all, the one whose
//!    centre reaches them with the smallest radius) is the next one. The radius grows strictly, so
//!    the exchange ends; it stops when no point is outside by more than [`OUTSIDE_REL`], or at
//!    [`MAX_EXCHANGES`] (`NotConverged`). No solver iterate survives into the result.
//! 6. **Duality gap** (REQ-002). The multipliers `l_k` are the barycentric weights of the centre in
//!    the contacts, negative ones set to 0, scaled to sum 1. For any `c'` and any such weights
//!    `max_i |q_i - c'|^2 >= sum_k l_k |q_k - c'|^2 >= sum_k l_k |w_k|^2 - |sum_k l_k w_k|^2` with
//!    `w_k = q_k - c` (the variance identity), so the square root of the right side is a lower
//!    bound of every enclosing radius. `gap = max_i |q_i - c| - ` that bound, plus
//!    `64 EPSILON (r + max |c_j|)` for the rounding of both. A gap above [`GAP_TOL`] (metres) is
//!    `NotConverged`; when the rounding alone is above it, as for a radius beyond some 35 to 70 m, the
//!    reason is `rounding_above_limit`.
//! 7. **Result.** The radius is recomputed from the contacts (their largest distance from the
//!    centre). A point outside by more than [`INSIDE_TOL`] is `SideViolation`.
//!
//! The leaf's Design names `cert::certify` for the certificate. That pipeline proves a vertex with
//! as many active rows as parameters, and the smallest circle on two diametral points has one row
//! fewer, so it cannot certify it. The weak duality of rule 6 covers every contact count, needs no
//! rank and bounds the global optimum itself.
//!
//! D0, KNP-1: single thread, no FMA, `fid_num::red` sums, no `f64::min`/`max`, no hashing. The fits
//! draw no random number and ignore the seed.

#![allow(clippy::needless_range_loop)]

mod basis;
mod cone;

use core::cmp::Ordering;

use fid_kci::AlgorithmId;
use fid_num::{f, red, NumError};
use fid_types::Determinism;

use crate::contract::{
    self, algorithm_id, check_points, command_row, CommandRow, Constraint, Fit, FitDiagnostics, FitError, FitParams,
    FitResult, FittedFeature, Method, NotConvergedReason, PointsView, Primitive, StopReason, Weights, V3,
};
use crate::ls_lin::projection_frame;
use crate::mic_tr;
use crate::xchk::Enclosing;
use basis::Ball;

/// Algorithm version of `fit.circle2.mc` and `fit.sphere.mc`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// The primitives of this module.
pub const PRIMITIVES: [Primitive; 2] = [Primitive::Circle2, Primitive::Sphere];
/// The primitives with a minimum circumscribed fit (REQ-KRN.ENV.MCC.CVX-004). A 3D circle is
/// projected to `circle2` by the caller.
pub const MCC_DEFINED: [Primitive; 3] = [Primitive::Circle2, Primitive::Sphere, Primitive::Cylinder];
/// Most points in the conic problem (rule 4).
pub const CONE_MAX: usize = 256;
/// Relative excess below which no point is outside (rule 5).
pub const OUTSIDE_REL: f64 = 1.0 / (1u64 << 48) as f64;
/// Most exchanges (rule 5).
pub const MAX_EXCHANGES: usize = 10_000;
/// Largest accepted duality gap, metres (rule 6).
pub const GAP_TOL: f64 = 1e-12;
/// Largest accepted excess of a point over the radius, metres (rule 7).
pub const INSIDE_TOL: f64 = 1e-12;

const OP: &str = "fit.mcc_cvx";

/// `fit.circle2.mc@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MccCircle2Fit;

/// `fit.sphere.mc@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MccSphereFit;

/// A minimum circumscribed circle or sphere with its proof (REQ-002).
#[derive(Debug, Clone, PartialEq)]
pub struct MccBall {
    pub algorithm: AlgorithmId,
    /// `Circle2` (projection-plane coordinates) or `Sphere`, metres.
    pub feature: FittedFeature,
    /// `|p_i - c| - r` per point, metres (not above [`INSIDE_TOL`]).
    pub residuals: Vec<f64>,
    /// Point indices of the contact set, ascending: 2 to 3 for a circle, 2 to 4 for a sphere.
    pub contacts: Vec<u32>,
    /// The multipliers of the contacts, not negative, sum 1.
    pub multipliers: Vec<f64>,
    /// Proven bound of the radius above the global minimum, metres (rule 6).
    pub duality_gap: f64,
    /// `max(0, max_i residual)`, metres.
    pub max_violation: f64,
    /// Exchanges of rule 5 (a diagnostic).
    pub exchanges: usize,
    /// The exchange started from the conic solution (rule 4; a diagnostic).
    pub conic_start: bool,
}

/// Why a fit and the Welzl ball of `KRN.ENV.XCHK` disagree (REQ-003).
#[derive(Debug, Clone, PartialEq)]
pub struct Disagreement {
    pub case_id: String,
    /// Euclidean distance of the centres and difference of the radii, metres.
    pub centre: f64,
    pub radius: f64,
    pub tol: f64,
}

pub(crate) fn alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| domain("allocation_failed"))?;
    Ok(v)
}

pub(crate) fn domain(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

/// `Ok` for a primitive of [`MCC_DEFINED`], else `MethodUndefined` (REQ-004).
pub fn check_defined(p: Primitive) -> Result<(), FitError> {
    if MCC_DEFINED.contains(&p) {
        Ok(())
    } else {
        Err(FitError::MethodUndefined { primitive: p, method: Method::MinimumCircumscribed })
    }
}

/// The algorithm ID of `p` here: `MethodUndefined` outside [`MCC_DEFINED`], `InvalidParams` for the
/// cylinder, which is `mcc_cyl`'s.
pub fn algorithm(p: Primitive) -> Result<AlgorithmId, FitError> {
    check_defined(p)?;
    if !PRIMITIVES.contains(&p) {
        return Err(FitError::InvalidParams { field: "primitive" });
    }
    algorithm_id(p, Method::MinimumCircumscribed, VERSION)
}

fn own_id(p: Primitive) -> AlgorithmId {
    AlgorithmId {
        module: "fit".to_string(),
        feature: p.slug().to_string(),
        method: Method::MinimumCircumscribed.slug().to_string(),
        version: VERSION,
    }
}

/// The two algorithm IDs, in [`PRIMITIVES`] order.
pub fn algorithm_ids() -> [AlgorithmId; 2] {
    PRIMITIVES.map(own_id)
}

/// The command data rows `fit.mc_circle2@1` and `fit.mc_sphere@1` (W2, dry run R1, D0).
pub fn command_rows() -> Result<Vec<CommandRow>, FitError> {
    PRIMITIVES.iter().map(|&p| command_row(p, Method::MinimumCircumscribed, VERSION, Determinism::D0)).collect()
}

fn check_params(p: Primitive, pts: &PointsView<'_>, params: &FitParams) -> Result<(), FitError> {
    params.validate(pts)?;
    if params.method != Method::MinimumCircumscribed {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    let ok = |c: &Constraint| matches!(c, Constraint::ProjectionPlane { .. }) && p == Primitive::Circle2;
    if !params.constraints.iter().all(ok) {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    Ok(())
}

/// The points in the coordinates of the projection plane, `z = 0` (rule 2).
pub(crate) fn project(pts: &PointsView<'_>, params: &FitParams) -> Result<Vec<f64>, FitError> {
    let (p0, e1, e2) = projection_frame(params)?;
    let flush = |x: f64| if x.is_subnormal() { 0.0 } else { x };
    let mut buf = alloc(pts.xyz().len())?;
    for x in pts.xyz().chunks_exact(3) {
        let dx = [x[0] - p0[0], x[1] - p0[1], x[2] - p0[2]];
        buf.push(flush(red::dot(&dx, &e1)?));
        buf.push(flush(red::dot(&dx, &e2)?));
        buf.push(0.0);
    }
    Ok(buf)
}

/// The minimum circumscribed circle in the projection plane (default `z = 0`).
///
/// # Errors
///
/// `InvalidParams` (rule 1), `TooFewPoints`, `Collinear`, `NotConverged` (rules 5 and 6), `SideViolation` (rule 7) and `Num`.
pub fn fit_mcc_circle2d(pts: &PointsView<'_>, params: &FitParams) -> Result<MccBall, FitError> {
    check_params(Primitive::Circle2, pts, params)?;
    let buf = project(pts, params)?;
    run(Primitive::Circle2, &PointsView::new(&buf, None)?, params)
}

/// The minimum circumscribed sphere.
///
/// # Errors
///
/// As [`fit_mcc_circle2d`], and `Coplanar`.
pub fn fit_mcc_sphere(pts: &PointsView<'_>, params: &FitParams) -> Result<MccBall, FitError> {
    check_params(Primitive::Sphere, pts, params)?;
    run(Primitive::Sphere, pts, params)
}

fn point(q: &[f64], i: u32) -> Result<V3, FitError> {
    let k = 3 * i as usize;
    let s = q.get(k..k + 3).ok_or(domain("point_index"))?;
    Ok([s[0], s[1], s[2]])
}

/// The distance of every point from `c`.
fn distances(q: &[f64], c: V3) -> Result<Vec<f64>, FitError> {
    let mut out = alloc(q.len() / 3)?;
    for p in q.chunks_exact(3) {
        out.push(red::norm2(&[p[0] - c[0], p[1] - c[1], p[2] - c[2]])?);
    }
    Ok(out)
}

/// The largest value and its first index.
fn largest(d: &[f64]) -> Result<(usize, f64), FitError> {
    let mut best = (0, 0.0);
    for (i, &x) in d.iter().enumerate() {
        if f::total_cmp(x, best.1)? == Ordering::Greater {
            best = (i, x);
        }
    }
    Ok(best)
}

/// Rule 5.
fn exchange(q: &[f64], dim: usize, first: &[u32]) -> Result<(Ball, Vec<f64>, usize), FitError> {
    let mut ball = basis::smallest(q, dim, first)?;
    for k in 0..MAX_EXCHANGES {
        let d = distances(q, ball.c)?;
        let (i, far) = largest(&d)?;
        let i = i as u32;
        if far <= ball.r * (1.0 + OUTSIDE_REL) || ball.set.contains(&i) {
            return Ok((ball, d, k));
        }
        let mut set = ball.set.clone();
        set.push(i);
        let next = basis::smallest(q, dim, &set)?;
        // A radius that does not grow is rounding: rule 6 decides whether the ball is good enough.
        if next.r <= ball.r {
            return Ok((ball, d, k));
        }
        ball = next;
    }
    Err(FitError::NotConverged { iterations: MAX_EXCHANGES, reason: NotConvergedReason::MaxIter, last: None })
}

/// Rule 6, in scaled units: the multipliers, the gap below the enclosing radius `ub`, and the part of it
/// that is rounding.
fn duality(q: &[f64], ball: &Ball, ub: f64) -> Result<(Vec<f64>, f64, f64), FitError> {
    let mut l = alloc(ball.weights.len())?;
    for &w in &ball.weights {
        l.push(if w > 0.0 { w } else { 0.0 });
    }
    let total = red::sum(&l)?;
    if !(total.is_finite() && total > 0.0) {
        return Err(domain("multipliers"));
    }
    let (mut sq, mut xs) = (alloc(l.len())?, [Vec::new(), Vec::new(), Vec::new()]);
    for (lk, &i) in l.iter_mut().zip(&ball.set) {
        *lk /= total;
        let p = point(q, i)?;
        let w = [p[0] - ball.c[0], p[1] - ball.c[1], p[2] - ball.c[2]];
        sq.push(*lk * red::sum_sq(&w)?);
        for (x, wj) in xs.iter_mut().zip(w) {
            x.push(*lk * wj);
        }
    }
    let m = [red::sum(&xs[0])?, red::sum(&xs[1])?, red::sum(&xs[2])?];
    let lb2 = f::total_max(red::sum(&sq)? - red::sum_sq(&m)?, 0.0)?;
    let mut cmax = 0.0;
    for x in ball.c {
        cmax = f::total_max(cmax, x.abs())?;
    }
    let rounding = (64.0 * f64::EPSILON) * (ub + cmax);
    Ok((l, f::total_max(ub - f::sqrt(lb2)?, 0.0)? + rounding, rounding))
}

/// A smallest enclosing ball in the coordinates of its points.
pub(crate) struct Enclosed {
    pub centre: V3,
    pub contacts: Vec<u32>,
    pub gap: f64,
}

/// Rules 4 to 6 on the points `q` themselves (stride 3), which the caller has centred and scaled.
pub(crate) fn enclosing(q: &[f64], dim: usize) -> Result<Enclosed, FitError> {
    let first = cone::solve(q, dim)?.unwrap_or(vec![0, largest(&distances(q, point(q, 0)?)?)?.0 as u32]);
    let (ball, d, _) = exchange(q, dim, &first)?;
    let (_, gap, _) = duality(q, &ball, largest(&d)?.1)?;
    Ok(Enclosed { centre: ball.c, contacts: ball.set, gap })
}

fn run(prim: Primitive, view: &PointsView<'_>, params: &FitParams) -> Result<MccBall, FitError> {
    let dim = if prim == Primitive::Circle2 { 2 } else { 3 };
    let mut th = params.thresholds;
    th.min_coverage = 0.0;
    let (c, _) = check_points(prim, view, &th)?;
    let (map, q) = (*c.map(), c.xyz());

    let conic = cone::solve(q, dim)?;
    let conic_start = conic.is_some();
    let first = match conic {
        Some(ids) => ids,
        None => vec![0, largest(&distances(q, point(q, 0)?)?)?.0 as u32],
    };
    let (ball, d, exchanges) = exchange(q, dim, &first)?;
    let (_, ub) = largest(&d)?;
    let (multipliers, gap, rounding) = duality(q, &ball, ub)?;
    let duality_gap = map.inverse_length(gap)?;
    if f::total_cmp(duality_gap, GAP_TOL)? == Ordering::Greater {
        let too_large = f::total_cmp(map.inverse_length(rounding)?, GAP_TOL)? == Ordering::Greater;
        let reason = if too_large { NotConvergedReason::RoundingAboveLimit } else { NotConvergedReason::DualityGap };
        return Err(FitError::NotConverged { iterations: exchanges, reason, last: None });
    }

    let mut r = 0.0;
    for &i in &ball.set {
        r = f::total_max(r, *d.get(i as usize).ok_or(domain("point_index"))?)?;
    }
    let mut residuals = alloc(d.len())?;
    for &x in &d {
        residuals.push(map.inverse_length(x - r)?);
    }
    let (at, worst) = largest(&residuals)?;
    if f::total_cmp(worst, INSIDE_TOL)? == Ordering::Greater {
        return Err(FitError::SideViolation { index: at, violation: worst });
    }
    let b = ball.c;
    let scaled =
        if dim == 2 { FittedFeature::Circle2 { c: [b[0], b[1]], r } } else { FittedFeature::Sphere { c: b, r } };
    Ok(MccBall {
        algorithm: own_id(prim),
        feature: map.inverse_feature(&scaled)?.canonical()?,
        residuals,
        contacts: ball.set,
        multipliers,
        duality_gap,
        max_violation: worst,
        exchanges,
        conic_start,
    })
}

/// Compares a fit with the Welzl ball of the same points (REQ-003): the distance of the centres and
/// the difference of the radii within `tol` metres, or a [`Disagreement`] that names `case_id`.
pub fn check_agreement(case_id: &str, fit: &MccBall, xchk: &Enclosing, tol: f64) -> Result<(), Disagreement> {
    let (c, r) = match fit.feature {
        FittedFeature::Circle2 { c, r } => ([c[0], c[1], 0.0], r),
        FittedFeature::Sphere { c, r } => (c, r),
        _ => ([f64::INFINITY; 3], f64::INFINITY),
    };
    let e = xchk.centre;
    let centre = red::norm2(&[c[0] - e[0], c[1] - e[1], c[2] - e[2]]).unwrap_or(f64::INFINITY);
    let radius = (r - xchk.radius).abs();
    if centre <= tol && radius <= tol {
        Ok(())
    } else {
        Err(Disagreement { case_id: case_id.to_string(), centre, radius, tol })
    }
}

/// The contract summary: the contacts as support and the duality gap as gap, stop `exchange`.
pub fn to_fit_result(m: MccBall) -> Result<FitResult, FitError> {
    let rank = if m.feature.primitive() == Primitive::Circle2 { 3 } else { 4 };
    let diagnostics = FitDiagnostics { grad_norm: 0.0, rank, cond: 0.0, iterations: 0, stop: StopReason::Exchange };
    let mut support = alloc(m.contacts.len())?;
    support.extend(m.contacts.iter().map(|&i| i as usize));
    let cert = contract::Certificate { support, gap: m.duality_gap };
    FitResult::assemble(&m.feature, m.residuals, diagnostics, Some(cert), m.algorithm)
}

impl Fit for MccCircle2Fit {
    fn algorithm_id(&self) -> AlgorithmId {
        own_id(Primitive::Circle2)
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_mcc_circle2d(pts, params)?)
    }
}

impl Fit for MccSphereFit {
    fn algorithm_id(&self) -> AlgorithmId {
        own_id(Primitive::Sphere)
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_mcc_sphere(pts, params)?)
    }
}

const _: () = assert!(CONE_MAX > mic_tr::FACETS_2D);
