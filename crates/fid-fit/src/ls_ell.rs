//! Least-squares orthogonal-distance ellipse. Spec node `KRN.LSQ.PLAN2D.ELL`.
//!
//! [`EllipseLs`] implements [`Fit`] for `fit.ellipse.ls@1.0.0`: the ellipse in a caller-given
//! plane that minimises the sum of squared orthogonal (geometric) in-plane distances of the
//! projected points (REQ-001). [`fit_ellipse`] returns the same fit with the ellipse's own report
//! ([`EllipseFit`]: plane centre, semi-axes, orientation in `[0, pi)`, the algebraic start and
//! its objective, the largest foot-point tangent residual) under explicit [`EllipseOptions`].
//!
//! # Pinned procedure
//!
//! 1. **Parameters.** [`FitParams::validate`]; the method must be least squares and the weights
//!    uniform ([`FitError::InvalidParams`] `method` / `weights`). The only accepted constraint is
//!    the projection plane (the caller's plane); any other is [`FitError::InvalidParams`]
//!    `constraints`. [`EllipseOptions::validate`] checks `ratio_tol` (finite, in `[0, 1)`, else
//!    [`FitError::InvalidParams`] `ellipse.ratio_tol`).
//! 2. **Projection and checks.** With `(p0, e1, e2)` of `ls_lin::projection_frame` (default the
//!    plane `z = 0`), each point becomes `(u, v, 0)` with `u = red::dot(x - p0, e1)`,
//!    `v = red::dot(x - p0, e2)` (a subnormal result flushed to `+0.0`, as `ls_rnd`'s circle2).
//!    `contract::check_points` for the ellipse (5 points, rank 2: `TooFewPoints`, `Collinear`)
//!    centres and scales them; the fit runs on the scaled plane coordinates `q_i = (u_i, v_i)`
//!    of [`Centred`] (scale `s = 2^e`).
//! 3. **Algebraic start** (ellipse-specific direct least squares, Fitzgibbon, Pilu and Fisher
//!    1999 [unverified citation], in the reduced form of Halir and Flusser 1998 [unverified
//!    citation]). The rows `[u, v, 1, u u, u v, v v]` are folded by the contract's blocked QR to
//!    a `6 x 6` upper triangular factor `[[R11, R12], [0, R22]]` (`3 x 3` blocks). For a conic
//!    `A u u + B u v + C v v + D u + E v + F = 0` with `a1 = (A, B, C)`, `a2 = (D, E, F)`, the
//!    algebraic objective is `|R11 a2 + R12 a1|^2 + |R22 a1|^2`, so `a2 = -R11^-1 R12 a1` and
//!    `a1` minimises `|R22 a1|^2` subject to the ellipse constraint `a1^T C1 a1 = 4 A C - B B = 1`
//!    (`C1 = [[0, 0, 2], [0, -1, 0], [2, 0, 0]]`). The generalised eigenproblem
//!    `R22^T R22 a1 = lambda C1 a1` is solved through `fid_num::la::svd` of `R22 = U S V^T` and
//!    `fid_num::la::sym_eig` of the symmetric `K = S^-1 (V^T C1 V) S^-1`: `a1 = V S^-1 z` with
//!    `z` the eigenvector of the largest eigenvalue, which must be positive (`K` has the inertia
//!    of `C1`, one positive eigenvalue, when `R22` is not singular). When the smallest singular
//!    value is at or below `thresholds.rank_tol` times the largest (points on one conic, up to
//!    rounding), `a1` is that singular vector. `a2` by `fid_num::la::solve_upper` on `R11` under
//!    `thresholds.rank_tol`. `a1` is negated if `A + C < 0`. The conic must be an ellipse:
//!    `det = 4 A C - B B > 0` and, with the centre `(u0, v0) = ((B E - 2 C D) / det,
//!    (B D - 2 A E) / det)` and `Fc = F + (D u0 + E v0) / 2`, `Fc < 0`; then
//!    `lp = (A + C) / 2 + hypot((A - C) / 2, B / 2)`, `lm = det / (4 lp)`, `a = sqrt(-Fc / lm)`,
//!    `b = sqrt(-Fc / lp)` and the major-axis angle `0.5 atan2(B, A - C) + pi / 2`, normalised
//!    into `[0, pi)` (rule 6). A failed factor, solve or eigenproblem, or a conic that is not an
//!    ellipse, is [`FitError::IllConditioned`] (`cond: None`).
//! 4. **Axis ratio (REQ-003).** For the start and again for the final ellipse, with `a >= b`:
//!    `1 - b / a <= ratio_tol` is [`FitError::IllConditionedMeasure`] with measure
//!    `axis_ratio` and value `b / a` (one division; `1 - b / a` is exact for `b / a >= 0.5`): the
//!    orientation of a near-circle is undefined. A near-circular start is refused before the
//!    iteration, whose orientation column would vanish.
//! 5. **Model and foot points (REQ-002).** Parameters `(u_c, v_c, a, b, theta)` in scaled units.
//!    Per point, with `(sn, cs) = (f::sin(theta), f::cos(theta))`, the local coordinates are
//!    `x = cs du + sn dv`, `y = cs dv - sn du` (`du = u - u_c`, `dv = v - v_c`); the semi-axes
//!    are `|a|`, `|b|` (the same curve for either sign, so a trial step through zero is not an
//!    error; the Jacobian columns carry the sign, and an exact zero is a numeric
//!    `zero_semi_axis`). [`foot_point`] finds the foot `p = (|a| c, |b| s)` with outward unit
//!    normal `n` (bounded Newton on the foot-point equation, at most [`FOOT_MAX_ITER`]
//!    evaluations, tangent residual at most [`FOOT_TOL_M`] metres, `FOOT_TOL_M / s` scaled); the
//!    residual is the signed orthogonal distance `(x - p) . n` (positive outside). The Jacobian
//!    row, the foot held fixed (its variation is orthogonal to `n`), with `nw = R(theta) n`, is
//!    `[-nw_x, -nw_y, -sign(a) n_x p_x / |a|, -sign(b) n_y p_y / |b|, n_x p_y - n_y p_x]`. A foot
//!    point that misses its tolerance stops the solve (numeric `foot_point_not_converged`).
//! 6. **Solve and normal form.** One `fid_solv::nlls::solve` under `params.nlls` from the start;
//!    solver errors map by `FitError::from_solver`. Then `a = |a|`, `b = |b|`; if `a < b` they are
//!    swapped and `theta` is increased by `pi / 2`; `theta` is brought into `[0, pi)` by adding or
//!    subtracting `core::f64::consts::PI` (at most 64 times each way, else a numeric
//!    `angle_range`). Rule 4 is applied to the result, then the solver's condition estimate above
//!    `thresholds.cond_max` is [`FitError::IllConditioned`] with that estimate.
//! 7. **Result.** The residuals and the largest tangent residual are recomputed with the model of
//!    rule 5 at the normal-form parameters, so they belong to the reported ellipse. In the plane:
//!    centre `Normalisation::inverse2(u_c, v_c)` (metres in the frame of rule 2), semi-axes
//!    `a s`, `b s`, orientation `theta` from `e1` towards `e2` ([`Ellipse2`]). In space:
//!    `FittedFeature::Ellipse { c: p0 + u e1 + v e2, n: e1 x e2, d: cos(theta) e1 +
//!    sin(theta) e2, a, b }`, canonicalised by `FitResult::assemble`; residuals in metres
//!    (`* s`, exact). Diagnostics are the solver's (`FitDiagnostics::from_nlls`). The algebraic
//!    start and its objective (the same model at the start, `red::sum_sq` of the residuals in
//!    metres) are reported with the fit (AC-1).
//!
//! # Determinism
//!
//! Every sum, dot product and norm is a `fid_num::red` reduction; square roots, `hypot`, sines,
//! cosines, arc cosines and arctangents go through `fid_num::f`; comparisons use total order or
//! plain IEEE-754 comparisons of finite values; there is no FMA and no hash container, and every
//! loop is bounded. The fit is deterministic (D0), ignores the seed and never sets
//! `local_optimum_only`: one start from a closed-form estimate. Nothing panics.

use core::cmp::Ordering;
use core::f64::consts::{FRAC_PI_2, PI};

use fid_kci::AlgorithmId;
use fid_num::la::{solve_upper, svd, sym_eig, LaError, Mat};
use fid_num::{f, red, NumError};
use fid_solv::nlls::{self, NllsProblem, NllsResult};
use fid_types::Determinism;

use crate::contract::{
    algorithm_id, check_points, command_row, tsqr, Centred, CommandRow, Constraint, Field, Fit, FitDiagnostics,
    FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, ValueType, Weights, V2, V3,
};
use crate::ls_lin::projection_frame;

/// Algorithm version of `fit.ellipse.ls`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);

/// Default `ratio_tol` (REQ-003): a fit whose `b / a` is within `1e-3` of 1 is refused
/// [unverified]. The leaf names no default; this one leaves room for the `b / a = 0.98` cases of
/// AC-1.
pub const DEFAULT_RATIO_TOL: f64 = 1e-3;

/// Most evaluations of the foot-point equation per point (REQ-002).
pub const FOOT_MAX_ITER: usize = 50;

/// Largest accepted tangent residual of a foot point, metres (REQ-002) [unverified].
pub const FOOT_TOL_M: f64 = 1e-12;

/// Unit roundoff `2^-53`.
const U: f64 = 1.0 / 9_007_199_254_740_992.0;

/// Most additions or subtractions of `pi` in the angle normal form (rule 6).
const ANGLE_STEPS: usize = 64;

const OP: &str = "fit.ls_ell";

/// Least-squares orthogonal-distance ellipse, `fit.ellipse.ls@1.0.0`. Through [`Fit`] it runs
/// with [`EllipseOptions::default`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EllipseLs;

/// The ellipse's own options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EllipseOptions {
    /// A fit (or start) with `1 - b / a <= ratio_tol` is refused (REQ-003). Finite, in `[0, 1)`.
    pub ratio_tol: f64,
}

impl Default for EllipseOptions {
    fn default() -> Self {
        EllipseOptions { ratio_tol: DEFAULT_RATIO_TOL }
    }
}

impl EllipseOptions {
    /// [`FitError::InvalidParams`] `ellipse.ratio_tol` unless `ratio_tol` is finite and in
    /// `[0, 1)`.
    pub fn validate(&self) -> Result<(), FitError> {
        if (0.0..1.0).contains(&self.ratio_tol) {
            Ok(())
        } else {
            Err(FitError::InvalidParams { field: "ellipse.ratio_tol" })
        }
    }
}

/// An ellipse in the coordinates of the fit's plane (rule 2's frame), metres and radians:
/// `a >= b > 0`, `angle` in `[0, pi)` from `e1` towards `e2`. Built only by this module.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ellipse2 {
    centre: V2,
    a: f64,
    b: f64,
    angle: f64,
}

impl Ellipse2 {
    /// The centre in plane coordinates (metres).
    pub fn centre(&self) -> V2 {
        self.centre
    }

    /// The semi-major axis (metres).
    pub fn a(&self) -> f64 {
        self.a
    }

    /// The semi-minor axis (metres).
    pub fn b(&self) -> f64 {
        self.b
    }

    /// The major-axis orientation in `[0, pi)` (radians, from `e1` towards `e2`).
    pub fn angle(&self) -> f64 {
        self.angle
    }
}

/// A fitted ellipse with its own report (REQ-004). Built only by [`fit_ellipse`].
#[derive(Debug, Clone, PartialEq)]
pub struct EllipseFit {
    result: FitResult,
    plane: Ellipse2,
    start: Ellipse2,
    start_sse: f64,
    sse: f64,
    max_tangent_residual: f64,
}

impl EllipseFit {
    /// The contract result (feature in space, residuals, statistics, diagnostics).
    pub fn result(&self) -> &FitResult {
        &self.result
    }

    /// The contract result, by value.
    pub fn into_result(self) -> FitResult {
        self.result
    }

    /// The fitted ellipse in plane coordinates.
    pub fn ellipse(&self) -> &Ellipse2 {
        &self.plane
    }

    /// The algebraic start (rule 3), in plane coordinates.
    pub fn start(&self) -> &Ellipse2 {
        &self.start
    }

    /// Sum of squared orthogonal residuals at the start (square metres; rule 7).
    pub fn start_sse(&self) -> f64 {
        self.start_sse
    }

    /// Sum of squared orthogonal residuals of the fit (square metres, `red::sum_sq` of the
    /// reported residuals).
    pub fn sse(&self) -> f64 {
        self.sse
    }

    /// The largest foot-point tangent residual of the fit's residuals, metres: a first-order
    /// upper bound, the computed residual plus its rounding bound ([`foot_point`]).
    pub fn max_tangent_residual(&self) -> f64 {
        self.max_tangent_residual
    }
}

/// A foot point on the ellipse `x^2 / a^2 + y^2 / b^2 = 1` in its own frame ([`foot_point`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Foot {
    /// The foot `(a c, b s)` with `(c, s)` an approximation of `(cos phi, sin phi)`.
    pub point: V2,
    /// Outward unit normal at the foot.
    pub normal: V2,
    /// Signed orthogonal distance `(q - point) . normal` (positive outside).
    pub distance: f64,
    /// `(|g| + e_g) / |T|`: the computed tangent component of `q - point` plus its first-order
    /// rounding bound (see [`foot_point`]), in the units of the inputs.
    pub tangent_residual: f64,
    /// Evaluations of the foot-point equation (0 for the closed-form cases).
    pub iterations: usize,
}

fn dom(detail: &'static str) -> NumError {
    NumError::Domain { op: OP, detail }
}

fn alloc<T>(n: usize) -> Result<Vec<T>, NumError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| dom("allocation_failed"))?;
    Ok(v)
}

/// The tangent residual of `(c, s)` for the first-quadrant point `(x, y)` on the ellipse with
/// semi-axes `aa >= bb > 0`: `g = (d2 s) c - (x aa) s + (y bb) c` with `d2 = aa aa - bb bb`
/// (`g = (q - p) . T` for `p = (aa c, bb s)`, `T = (-aa s, bb c)`), its rounding bound
/// `e_g = 8 u ((aa aa + bb bb) s c + x aa s + y bb c)` and `|T| = hypot(aa s, bb c)`.
fn tangent(aa: f64, bb: f64, x: f64, y: f64, c: f64, s: f64) -> Result<(f64, f64, f64), NumError> {
    let d2 = aa * aa - bb * bb;
    let (xa, yb) = (x * aa, y * bb);
    let g = ((d2 * s) * c - xa * s) + yb * c;
    let mag = ((aa * aa + bb * bb) * s) * c + xa * s + yb * c;
    let eg = (8.0 * U) * mag;
    let tn = f::hypot(aa * s, bb * c)?;
    if !(tn > 0.0 && g.is_finite() && eg.is_finite()) {
        return Err(dom("foot_point_degenerate"));
    }
    Ok((g, eg, tn))
}

/// The foot in the first quadrant (`x, y >= 0`, `aa >= bb > 0`): `(c, s, residual, iterations)`.
fn foot_quadrant(aa: f64, bb: f64, x: f64, y: f64, tol: f64) -> Result<(f64, f64, f64, usize), NumError> {
    let accept = |c: f64, s: f64, k: usize| -> Result<Option<(f64, f64, f64, usize)>, NumError> {
        let (g, eg, tn) = tangent(aa, bb, x, y, c, s)?;
        let res = (g.abs() + eg) / tn;
        Ok(if res <= tol { Some((c, s, res, k)) } else { None })
    };
    // Closed forms on the axes (Eberly's case analysis): on the minor axis the foot is the
    // co-vertex (also for the centre itself, where the two co-vertices tie and `+b` is taken);
    // on the major axis it is the vertex, or inside the evolute's cusp the interior root
    // `cos phi = x aa / (aa aa - bb bb)`.
    let closed = if x == 0.0 {
        Some((0.0, 1.0))
    } else if y == 0.0 {
        let d2 = aa * aa - bb * bb;
        let xa = x * aa;
        if xa < d2 {
            let c = xa / d2;
            Some((c, f::sqrt((1.0 - c) * (1.0 + c))?))
        } else {
            Some((1.0, 0.0))
        }
    } else {
        None
    };
    if let Some((c, s)) = closed {
        return accept(c, s, 0)?.ok_or(dom("foot_point_not_converged"));
    }
    // Safeguarded Newton on g(phi) over [0, pi/2]: g(0) = y bb > 0 and g(pi/2) = -x aa < 0, with
    // one root in between (the first-quadrant foot is unique). A Newton step outside the
    // bracket is replaced by bisection.
    let (mut lo, mut hi) = (0.0, FRAC_PI_2);
    let mut phi = f::atan2(aa * y, bb * x)?;
    for k in 1..=FOOT_MAX_ITER {
        let (s, c) = (f::sin(phi)?, f::cos(phi)?);
        if let Some(out) = accept(c, s, k)? {
            return Ok(out);
        }
        let (g, _, _) = tangent(aa, bb, x, y, c, s)?;
        match g.partial_cmp(&0.0) {
            Some(Ordering::Greater) => lo = phi,
            Some(Ordering::Less) => hi = phi,
            _ => break,
        }
        let d2 = aa * aa - bb * bb;
        let dg = (d2 * (c * c - s * s) - (x * aa) * c) - (y * bb) * s;
        let mut next = phi - g / dg;
        if !(next > lo && next < hi) {
            next = lo + (hi - lo) * 0.5;
        }
        if next == phi {
            break;
        }
        phi = next;
    }
    Err(dom("foot_point_not_converged"))
}

/// The foot point of `(x, y)` on the ellipse `x^2 / a^2 + y^2 / b^2 = 1` (semi-axes `a`, `b`
/// along the frame's axes, either order), REQ-002.
///
/// The problem is reduced to `aa >= bb` (swapping the axes) and to the first quadrant (by the
/// signs of `x` and `y`; `-0.0` counts as positive). On an axis the foot is closed form (rule of
/// Eberly's case analysis); otherwise Newton on the foot-point equation
/// `g(phi) = (aa^2 - bb^2) sin phi cos phi - x aa sin phi + y bb cos phi = 0` (the tangent
/// component of `q - p`), safeguarded by bisection on `[0, pi/2]`, at most [`FOOT_MAX_ITER`]
/// evaluations. A foot is accepted when `(|g| + e_g) / |T| <= tol`, with `e_g` the first-order
/// rounding bound of `g` (8 unit roundoffs of the sum of its terms' magnitudes) and
/// `|T| = hypot(aa sin phi, bb cos phi)`, so the accepted tangent residual is bounded by `tol`
/// to first order; otherwise numeric `foot_point_not_converged`.
///
/// Errors (numeric, op `fit.ls_ell`): `a` or `b` not finite and positive, `x` or `y` not finite,
/// or `tol` not finite and positive (`foot_point_input`); a degenerate tangent
/// (`foot_point_degenerate`); the tolerance missed (`foot_point_not_converged`).
pub fn foot_point(a: f64, b: f64, x: f64, y: f64, tol: f64) -> Result<Foot, NumError> {
    let ok = |v: f64| v.is_finite() && v > 0.0;
    if !(ok(a) && ok(b) && ok(tol) && x.is_finite() && y.is_finite()) {
        return Err(dom("foot_point_input"));
    }
    let swap = a < b;
    let (aa, bb, xs, ys) = if swap { (b, a, y, x) } else { (a, b, x, y) };
    let (sx, sy) = (if xs < 0.0 { -1.0 } else { 1.0 }, if ys < 0.0 { -1.0 } else { 1.0 });
    let (c, s, res, k) = foot_quadrant(aa, bb, xs.abs(), ys.abs(), tol)?;
    let (px, py) = (sx * (aa * c), sy * (bb * s));
    let (gx, gy) = (bb * c, aa * s);
    let gn = f::hypot(gx, gy)?;
    if gn.is_nan() || gn <= 0.0 {
        return Err(dom("foot_point_degenerate"));
    }
    let (nx, ny) = (sx * (gx / gn), sy * (gy / gn));
    let distance = (xs - px) * nx + (ys - py) * ny;
    let (point, normal) = if swap { ([py, px], [ny, nx]) } else { ([px, py], [nx, ny]) };
    Ok(Foot { point, normal, distance, tangent_residual: res, iterations: k })
}

/// Rule 5: the orthogonal-distance model on scaled plane data `q` (xyz triples, `z = 0`).
struct Model<'a> {
    q: &'a [f64],
    tol: f64,
}

/// `(u_c, v_c, a, b, theta)`.
fn params5(x: &[f64]) -> Result<[f64; 5], NumError> {
    match x.get(..5) {
        Some(&[u, v, a, b, t]) => Ok([u, v, a, b, t]),
        _ => Err(dom("param_count")),
    }
}

impl Model<'_> {
    /// Residuals into `r`, Jacobian rows into `j` (when given); returns the largest tangent
    /// residual (scaled units).
    fn run(&self, x: &[f64], r: &mut [f64], mut j: Option<&mut [f64]>) -> Result<f64, NumError> {
        let [uc, vc, pa, pb, th] = params5(x)?;
        let (a, b) = (pa.abs(), pb.abs());
        if !(a > 0.0 && b > 0.0) {
            return Err(dom("zero_semi_axis"));
        }
        let (sa, sb) = (if pa < 0.0 { -1.0 } else { 1.0 }, if pb < 0.0 { -1.0 } else { 1.0 });
        let (sn, cs) = (f::sin(th)?, f::cos(th)?);
        let mut worst = 0.0;
        for (i, qi) in self.q.chunks_exact(3).enumerate() {
            let (qu, qv) = match *qi {
                [qu, qv, _] => (qu, qv),
                _ => return Err(dom("point_len")),
            };
            let (du, dv) = (qu - uc, qv - vc);
            let (xl, yl) = (cs * du + sn * dv, cs * dv - sn * du);
            let ft = foot_point(a, b, xl, yl, self.tol)?;
            *r.get_mut(i).ok_or(dom("resid_len"))? = ft.distance;
            worst = f::total_max(worst, ft.tangent_residual)?;
            if let Some(jac) = j.as_deref_mut() {
                let [px, py] = ft.point;
                let [nx, ny] = ft.normal;
                let (nwx, nwy) = (cs * nx - sn * ny, sn * nx + cs * ny);
                match jac.get_mut(5 * i..5 * i + 5) {
                    Some([j0, j1, j2, j3, j4]) => {
                        *j0 = -nwx;
                        *j1 = -nwy;
                        *j2 = -(sa * (nx * px / a));
                        *j3 = -(sb * (ny * py / b));
                        *j4 = nx * py - ny * px;
                    }
                    _ => return Err(dom("jac_len")),
                }
            }
        }
        Ok(worst)
    }
}

impl NllsProblem for Model<'_> {
    fn n_params(&self) -> usize {
        5
    }

    fn n_resid(&self) -> usize {
        self.q.len() / 3
    }

    fn eval(&self, x: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        self.run(x, r, Some(j)).map(|_| ())
    }
}

fn ill() -> FitError {
    FitError::IllConditioned { cond: None }
}

/// Maps a linear-algebra failure (singular, rank deficient, no convergence) to `ill()`; other
/// numeric errors stay numeric.
fn la(e: NumError) -> FitError {
    if LaError::of(&e).is_some() {
        ill()
    } else {
        FitError::Num(e)
    }
}

/// Rule 6: `theta` into `[0, pi)`.
pub(crate) fn norm_angle(theta: f64) -> Result<f64, FitError> {
    let mut t = theta;
    let mut k = 0;
    while t < 0.0 {
        k += 1;
        if k > ANGLE_STEPS {
            return Err(FitError::Num(dom("angle_range")));
        }
        t += PI;
    }
    let mut k = 0;
    while t >= PI {
        k += 1;
        if k > ANGLE_STEPS {
            return Err(FitError::Num(dom("angle_range")));
        }
        t -= PI;
    }
    if !t.is_finite() {
        return Err(FitError::Num(dom("angle_range")));
    }
    Ok(t + 0.0)
}

/// Scaled geometry `(u_c, v_c, a, b, theta)` with `a >= b > 0` and `theta` in `[0, pi)`.
type Geom = [f64; 5];

/// Rule 6's normal form of solver parameters: `|a|`, `|b|`, swapped (with `theta + pi / 2`) when
/// `|a| < |b|`, `theta` into `[0, pi)`.
fn normal_form(p: &[f64]) -> Result<Geom, FitError> {
    let [uc, vc, pa, pb, th] = params5(p)?;
    let (mut a, mut b, mut theta) = (pa.abs(), pb.abs(), th);
    if a < b {
        core::mem::swap(&mut a, &mut b);
        theta += FRAC_PI_2;
    }
    Ok([uc, vc, a, b, norm_angle(theta)?])
}

/// Rule 3: the ellipse-constrained algebraic start on the scaled data.
fn algebraic_start(c: &Centred, rank_tol: f64) -> Result<Geom, FitError> {
    let xyz = c.xyz();
    let r = tsqr::<6, _>(c.len(), |i, out| {
        let (u, v) = match xyz.get(3 * i..3 * i + 3) {
            Some(&[u, v, _]) => (u, v),
            _ => return Err(FitError::BadLength { len: xyz.len() }),
        };
        *out = [u, v, 1.0, u * u, u * v, v * v];
        Ok(())
    })?;
    let block = |i0: usize, j0: usize| -> Result<Mat, FitError> {
        let mut d = alloc(9)?;
        for row in r.iter().skip(i0).take(3) {
            d.extend_from_slice(row.get(j0..j0 + 3).ok_or(FitError::Num(dom("block")))?);
        }
        Ok(Mat::new(3, 3, d)?)
    };
    let (r11, r12, r22) = (block(0, 0)?, block(0, 3)?, block(3, 3)?);
    let dec = svd(&r22, rank_tol).map_err(la)?;
    let sig = match *dec.sigma() {
        [s0, s1, s2] => [s0, s1, s2],
        _ => return Err(FitError::Num(dom("svd_shape"))),
    };
    let v = dec.v();
    let vm = |i: usize, j: usize| v.get(i, j).map_err(la);
    let (smax, smin) = (sig[0], sig[2]);
    if smax.is_nan() || smax <= 0.0 {
        return Err(ill());
    }
    let mut a1 = [0.0; 3];
    if smin <= rank_tol * smax {
        // Points on one conic (to rounding): its coefficients are the null vector.
        for (k, ak) in a1.iter_mut().enumerate() {
            *ak = vm(k, 2)?;
        }
    } else {
        // G = V^T C1 V with C1 = [[0, 0, 2], [0, -1, 0], [2, 0, 0]].
        let mut g = [[0.0; 3]; 3];
        for (i, gi) in g.iter_mut().enumerate() {
            for (j, gij) in gi.iter_mut().enumerate() {
                let (v0i, v1i, v2i) = (vm(0, i)?, vm(1, i)?, vm(2, i)?);
                let (v0j, v1j, v2j) = (vm(0, j)?, vm(1, j)?, vm(2, j)?);
                *gij = (2.0 * (v0i * v2j) - v1i * v1j) + 2.0 * (v2i * v0j);
            }
        }
        let mut k = [[0.0; 3]; 3];
        for ((ki, gi), si) in k.iter_mut().zip(g).zip(sig) {
            for ((kij, gij), sj) in ki.iter_mut().zip(gi).zip(sig) {
                *kij = (gij / si) / sj;
            }
        }
        // Symmetrise exactly: K is symmetric in exact arithmetic, its two rounded halves may
        // differ in the last bit; `(x + y) * 0.5` is the same for both orders.
        let mut s = alloc(9)?;
        for (i, ki) in k.iter().enumerate() {
            for (j, kij) in ki.iter().enumerate() {
                let kji = k.get(j).and_then(|row| row.get(i)).ok_or(FitError::Num(dom("block")))?;
                s.push((kij + kji) * 0.5);
            }
        }
        let km = Mat::new(3, 3, s)?;
        let eig = sym_eig(&km, rank_tol).map_err(la)?;
        let mu = match *eig.values() {
            [_, _, mu] => mu,
            _ => return Err(FitError::Num(dom("eig_shape"))),
        };
        if mu.is_nan() || mu <= 0.0 {
            return Err(ill());
        }
        let z = [eig.vectors().get(0, 2)?, eig.vectors().get(1, 2)?, eig.vectors().get(2, 2)?];
        let w = [z[0] / sig[0], z[1] / sig[1], z[2] / sig[2]];
        for (k, ak) in a1.iter_mut().enumerate() {
            *ak = red::dot(&[vm(k, 0)?, vm(k, 1)?, vm(k, 2)?], &w)?;
        }
    }
    if a1[0] + a1[2] < 0.0 {
        for ak in a1.iter_mut() {
            *ak = -*ak;
        }
    }
    let mut rhs = [0.0; 3];
    for (i, ri) in rhs.iter_mut().enumerate() {
        let row = r12.row(i)?;
        *ri = -red::dot(row, &a1)?;
    }
    match *solve_upper(&r11, &rhs, rank_tol).map_err(la)?.as_slice() {
        [d, e, ff] => conic_geometry([a1[0], a1[1], a1[2], d, e, ff]),
        _ => Err(FitError::Num(dom("solve_shape"))),
    }
}

/// Rule 3's conversion of `A u u + B u v + C v v + D u + E v + F = 0` (with `A + C > 0`) to
/// `(u_c, v_c, a, b, theta)`; [`FitError::IllConditioned`] when it is not a real ellipse.
fn conic_geometry(k: [f64; 6]) -> Result<Geom, FitError> {
    let [a, b, c, d, e, ff] = k;
    let det = 4.0 * (a * c) - b * b;
    if !(det.is_finite() && det > 0.0) {
        return Err(ill());
    }
    let u0 = (b * e - 2.0 * (c * d)) / det;
    let v0 = (b * d - 2.0 * (a * e)) / det;
    let fc = ff + (d * u0 + e * v0) / 2.0;
    let lp = (a + c) / 2.0 + f::hypot((a - c) / 2.0, b / 2.0)?;
    if !(fc.is_finite() && fc < 0.0 && lp.is_finite() && lp > 0.0) {
        return Err(ill());
    }
    let lm = det / (4.0 * lp);
    let sa = f::sqrt(-fc / lm)?;
    let sb = f::sqrt(-fc / lp)?;
    let theta = norm_angle(0.5 * f::atan2(b, a - c)? + FRAC_PI_2)?;
    let g = [u0, v0, sa, sb, theta];
    if g.iter().all(|x| x.is_finite()) && sb > 0.0 {
        Ok(g)
    } else {
        Err(ill())
    }
}

/// Rule 4 on `(a, b)` with `a >= b`.
fn check_ratio(a: f64, b: f64, opts: &EllipseOptions) -> Result<(), FitError> {
    let ratio = b / a;
    if 1.0 - ratio <= opts.ratio_tol {
        return Err(FitError::IllConditionedMeasure { measure: "axis_ratio", value: ratio });
    }
    Ok(())
}

fn id() -> AlgorithmId {
    // Least squares is defined for every primitive, so this cannot fail; the fallback keeps the
    // function total without a panic path.
    algorithm_id(Primitive::Ellipse, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Ellipse.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row of `fit.ls_ellipse@1` (W2, dry run R1, D0): the contract's common row
/// plus `ellipse.ratio_tol` (required) as a parameter, and the plane report (`ellipse.centre`,
/// `ellipse.angle`, `ellipse.max_tangent_residual`; optional, written by the command layer) as
/// results.
pub fn ellipse_command_row() -> Result<CommandRow, FitError> {
    let mut row = command_row(Primitive::Ellipse, Method::LeastSquares, VERSION, Determinism::D0)?;
    const D: Option<(&str, &str)> = Some(("dimensionless", "1"));
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const A: Option<(&str, &str)> = Some(("angle", "rad"));
    let params = [Field { name: "ellipse.ratio_tol", ty: ValueType::Number, quantity: D, required: true }];
    let extra = [
        Field { name: "ellipse.centre", ty: ValueType::NumberArray, quantity: L, required: false },
        Field { name: "ellipse.angle", ty: ValueType::Number, quantity: A, required: false },
        Field { name: "ellipse.max_tangent_residual", ty: ValueType::Number, quantity: L, required: false },
    ];
    let oom = |_| FitError::Num(dom("allocation_failed"));
    row.params.try_reserve_exact(params.len()).map_err(oom)?;
    row.params.extend_from_slice(&params);
    row.result.try_reserve_exact(extra.len()).map_err(oom)?;
    row.result.extend_from_slice(&extra);
    Ok(row)
}

/// Rule 1.
fn check_params(pts: &PointsView<'_>, params: &FitParams, opts: &EllipseOptions) -> Result<(), FitError> {
    params.validate(pts)?;
    if params.method != Method::LeastSquares {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if !matches!(params.weights, Weights::Uniform) {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if params.constraints.iter().any(|c| !matches!(c, Constraint::ProjectionPlane { .. })) {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    opts.validate()
}

fn flush(x: f64) -> f64 {
    if x.is_subnormal() {
        0.0
    } else {
        x
    }
}

/// Residuals (metres), their `red::sum_sq` and the largest tangent residual (metres) of `g`.
fn evaluate(model: &Model<'_>, g: &Geom, c: &Centred) -> Result<(Vec<f64>, f64, f64), FitError> {
    let n = c.len();
    let mut r = alloc(n)?;
    r.resize(n, 0.0);
    let worst = model.run(g, &mut r, None)?;
    let map = c.map();
    for ri in r.iter_mut() {
        *ri = map.inverse_length(*ri)?;
    }
    let sse = red::sum_sq(&r)?;
    Ok((r, sse, map.inverse_length(worst)?))
}

/// Rule 7: the plane ellipse in metres.
fn plane_ellipse(c: &Centred, g: &Geom) -> Result<Ellipse2, FitError> {
    let map = c.map();
    Ok(Ellipse2 {
        centre: map.inverse2([g[0], g[1]])?,
        a: map.inverse_length(g[2])?,
        b: map.inverse_length(g[3])?,
        angle: g[4],
    })
}

/// Fits the least-squares ellipse (the module documentation's procedure) and returns it with
/// the ellipse's report. The seed is ignored.
pub fn fit_ellipse(pts: &PointsView<'_>, params: &FitParams, opts: &EllipseOptions) -> Result<EllipseFit, FitError> {
    check_params(pts, params, opts)?;
    let (p0, e1, e2) = projection_frame(params)?;
    let mut buf = alloc(pts.xyz().len())?;
    for x in pts.xyz().chunks_exact(3) {
        let dx = match *x {
            [x0, x1, x2] => [x0 - p0[0], x1 - p0[1], x2 - p0[2]],
            _ => return Err(FitError::BadLength { len: pts.xyz().len() }),
        };
        buf.push(flush(red::dot(&dx, &e1)?));
        buf.push(flush(red::dot(&dx, &e2)?));
        buf.push(0.0);
    }
    let view = PointsView::new(&buf, None)?;
    let (c, _) = check_points(Primitive::Ellipse, &view, &params.thresholds)?;
    let start = algebraic_start(&c, params.thresholds.rank_tol)?;
    check_ratio(start[2], start[3], opts)?;
    let tol = c.map().forward_length(FOOT_TOL_M)?;
    if tol.is_nan() || tol <= 0.0 {
        return Err(FitError::Num(dom("foot_tolerance_underflow")));
    }
    let model = Model { q: c.xyz(), tol };
    let (_, start_sse, _) = evaluate(&model, &start, &c)?;
    let res: NllsResult =
        nlls::solve(&model, &start, &params.nlls).map_err(|e| FitError::from_solver(e, &params.nlls))?;
    let g = normal_form(&res.p)?;
    check_ratio(g[2], g[3], opts)?;
    if f::total_cmp(res.cond, params.thresholds.cond_max)? == Ordering::Greater {
        return Err(FitError::IllConditioned { cond: Some(res.cond) });
    }
    let (residuals, sse, worst) = evaluate(&model, &g, &c)?;
    let plane = plane_ellipse(&c, &g)?;
    let start = plane_ellipse(&c, &start)?;
    let (cos_t, sin_t) = (f::cos(plane.angle)?, f::sin(plane.angle)?);
    let [u, v] = plane.centre;
    let cen: V3 = core::array::from_fn(|k| (p0[k] + u * e1[k]) + v * e2[k]);
    let d: V3 = core::array::from_fn(|k| cos_t * e1[k] + sin_t * e2[k]);
    let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
    let feature = FittedFeature::Ellipse { c: cen, n, d, a: plane.a, b: plane.b };
    let result = FitResult::assemble(&feature, residuals, FitDiagnostics::from_nlls(&res), None, id())?;
    Ok(EllipseFit { result, plane, start, start_sse, sse, max_tangent_residual: worst })
}

impl Fit for EllipseLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        Ok(fit_ellipse(pts, params, &EllipseOptions::default())?.into_result())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule 6, every branch: the swap, negative semi-axes, angles below 0 and at or above `pi`,
    /// a tiny negative angle (whose `+ pi` rounds to `pi`), and the step bound.
    #[test]
    fn normal_form_branches() -> Result<(), FitError> {
        assert_eq!(normal_form(&[1.0, 2.0, 3.0, 2.0, 0.5])?, [1.0, 2.0, 3.0, 2.0, 0.5]);
        assert_eq!(normal_form(&[0.0, 0.0, -3.0, -2.0, 0.5])?, [0.0, 0.0, 3.0, 2.0, 0.5]);
        assert_eq!(normal_form(&[0.0, 0.0, 2.0, 3.0, 0.25])?, [0.0, 0.0, 3.0, 2.0, 0.25 + FRAC_PI_2]);
        assert_eq!(normal_form(&[0.0, 0.0, 2.0, 3.0, 2.0])?[4], (2.0 + FRAC_PI_2) - PI);
        assert_eq!(normal_form(&[0.0, 0.0, 3.0, 2.0, -0.5])?[4], -0.5 + PI);
        assert_eq!(normal_form(&[0.0, 0.0, 3.0, 2.0, PI])?[4], 0.0);
        assert_eq!(normal_form(&[0.0, 0.0, 3.0, 2.0, -1e-30])?[4].to_bits(), 0.0f64.to_bits());
        assert_eq!(normal_form(&[0.0, 0.0, 3.0, 2.0, -0.0])?[4].to_bits(), 0.0f64.to_bits());
        let far = normal_form(&[0.0, 0.0, 3.0, 2.0, 1e6]);
        assert_eq!(far, Err(FitError::Num(dom("angle_range"))));
        let far = normal_form(&[0.0, 0.0, 3.0, 2.0, -1e6]);
        assert_eq!(far, Err(FitError::Num(dom("angle_range"))));
        assert_eq!(normal_form(&[0.0; 4]), Err(FitError::Num(dom("param_count"))));
        Ok(())
    }

    /// Rule 3's conic conversion: a circle, a rotated ellipse, and the refusals (a hyperbola, an
    /// imaginary ellipse).
    #[test]
    fn conic_geometry_cases() -> Result<(), FitError> {
        // u^2 / 4 + v^2 - 1 = 0: a = 2, b = 1 along u.
        let g = conic_geometry([0.25, 0.0, 1.0, 0.0, 0.0, -1.0])?;
        assert_eq!(g, [0.0, 0.0, 2.0, 1.0, 0.0]);
        // The same rotated by pi / 2: u^2 + v^2 / 4 - 1 = 0, major axis along v.
        let g = conic_geometry([1.0, 0.0, 0.25, 0.0, 0.0, -1.0])?;
        assert_eq!(g[..4], [0.0, 0.0, 2.0, 1.0]);
        assert_eq!(g[4], FRAC_PI_2);
        assert_eq!(conic_geometry([1.0, 0.0, -1.0, 0.0, 0.0, -1.0]), Err(ill()));
        assert_eq!(conic_geometry([1.0, 0.0, 1.0, 0.0, 0.0, 1.0]), Err(ill()));
        Ok(())
    }
}
