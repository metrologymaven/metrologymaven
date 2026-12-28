//! Least-squares point, line and plane fits. Spec node `KRN.LSQ.LIN`.
//!
//! Four closed-form orthogonal-distance least-squares fits implementing
//! [`crate::contract::Fit`]: [`PointLs`] (`fit.point.ls@1.0.0`), [`Line2Ls`]
//! (`fit.line2.ls@1.0.0`), [`Line3Ls`] (`fit.line3.ls@1.0.0`) and [`PlaneLs`]
//! (`fit.plane.ls@1.0.0`). The algorithm-ID feature segments are the contract's primitive
//! slugs (`line2`, `line3`), which `FitResult::assemble` requires.
//!
//! # Pinned rules
//!
//! Every fit works on the centred, scaled data `q` of [`Centred`] (scale `s = 2^e`), and every
//! sum and dot product is a `fid_num::red` call; products and sums outside them are single
//! IEEE-754 operations (no FMA).
//!
//! 1. **Parameters.** [`FitParams::validate`] first; then the method must be least squares
//!    and the weights uniform ([`FitError::InvalidParams`] `method` / `weights`); the only
//!    constraints accepted are a fixed axis direction (line2, line3: the line direction;
//!    plane: the normal) and, for line2, a projection plane. Any other constraint is
//!    [`FitError::InvalidParams`] `constraints`.
//! 2. **Checks.** Without a fixed direction, `contract::check_points` for the primitive
//!    (count, rank, so `TooFewPoints` / `Collinear` come from there). With a fixed direction
//!    only the count `n >= 1` is checked (`TooFewPoints { need: 1 }`): the fit is then
//!    defined for any non-empty point set.
//! 3. **Scatter.** `S[j][k] = red::dot(col_j, col_k)` for `j <= k` over the coordinate columns
//!    of `q` in point order (`3 x 3`; `2 x 2` for line2), mirrored to the lower triangle.
//!    Eigenpairs by `fid_num::la::sym_eig` (spec node `KRN.NUM.LA.EIG`: cyclic Jacobi with
//!    its pinned power-of-two scaling, thresholds, sort and sign) with `rel_tol = 0` (its
//!    rank is not used): eigenvalues ascending in total order, eigenvector `k` the matching
//!    column. Its `NoConvergence` is [`FitError::NotConverged`] (reason `JacobiSweeps`,
//!    iterations the sweep limit); any other error of it is [`FitError::Num`].
//! 4. **Direction and conditioning.** line3: `d` = eigenvector of the largest eigenvalue,
//!    relevant pair `(la, lb) = (l_2, l_1)`; plane: `n` = eigenvector of the smallest,
//!    `(la, lb) = (l_1, l_0)`; line2: `d` = eigenvector of the larger, `(la, lb) = (l_1, l_0)`.
//!    The eigenvalue ratio is `ratio = total_max(0, lb) / la`; `ratio >
//!    thresholds.eig_ratio_max` (or `la <= 0`, or a non-finite ratio) is
//!    [`FitError::IllConditioned`] carrying the ratio (`None` when it is not finite): the
//!    competing eigenvalue is too close to the defining one for a unique direction.
//!    Why a ratio, and the default `0.9`: for a perturbation `E` of the scatter matrix (rounding,
//!    or the noise of the data) with `||E||_2 = eps * la`, the direction turns by at most
//!    `eps * la / (la - lb) = eps / (1 - ratio)` radians (Davis-Kahan sin-theta bound, to
//!    first order). `ratio <= 0.9` bounds that amplification by 10. The ratio of the
//!    eigenvalues (second moments) is unaffected by the size or units of the data, and a
//!    shape whose two moments are equal in the noise-free geometry (a circle or ring for a
//!    line, an isotropic blob or a circle for a plane's in-plane pair) has a ratio near 1
//!    whatever the noise, while a long line or a flat patch has a ratio near 0. Directions
//!    go through `normalize_direction` (`normalize_direction2` for line2). A fixed direction
//!    is `normalize_direction` of the constraint (for line2 see rule 7) and its ratio is 0
//!    (no competing direction).
//! 5. **Feature.** Every feature passes through the centroid: the scaled feature has its
//!    point at the origin and is mapped back with `Normalisation::inverse_feature`, so the
//!    point is `0 * s + c` = the `red::mean` centroid.
//! 6. **Residuals** (metres, scaled value times `s` by `Normalisation::inverse_length`):
//!    point: `red::norm2(q_i)` (distance to the centroid, never negative); line3:
//!    `t_i = red::dot(q_i, d)`, `w_i = q_i - t_i d` per component, residual
//!    `red::norm2(w_i)` (distance, never negative); plane: `red::dot(q_i, n)` (signed, positive
//!    on the normal's side); line2: `d_0 q_iv - d_1 q_iu` (signed in-plane distance, positive
//!    to the left of `d`), with `t_i` and `w_i` as for line3 in two components.
//! 7. **Line2 projection.** The plane is the projection-plane constraint `(p0, n0)`, or the
//!    plane through the origin with normal `(0, 0, 1)` when there is none. `n` =
//!    `normalize_direction(n0)`; `k` = the axis with the smallest `|n_k|` (lowest index on
//!    ties); `e1 = normalize_direction(a - n_k n)` with `a` the unit vector of axis `k`;
//!    `e2 = unit_direction(n x e1)` (cross product component by component). For `n = (0,0,1)`
//!    the frame is `e1 = (1,0,0)`, `e2 = (0,1,0)`. Each point maps to
//!    `u = red::dot(x - p0, e1)`, `v = red::dot(x - p0, e2)` (a non-zero `|u|` or `|v|` below
//!    `2^-1022` becomes `+0.0`), and the fit runs on the points `(u, v, 0)`; the result
//!    `Line2 { p, d }` is in these plane coordinates (metres). A fixed direction `f` is
//!    projected: `g = (red::dot(f', e1), red::dot(f', e2))` with `f' =
//!    normalize_direction(f)`; `red::norm2(g) <= thresholds.rank_tol` (the direction is
//!    within that sine of the plane normal) is [`FitError::InvalidParams`]
//!    `constraints.fixed_axis_direction`; else `d = normalize_direction2(g)`.
//! 8. **Diagnostics** (scaled units, objective `1/2 sum r_i^2`). The gradient over the free
//!    parameters is reported by its `red::norm2`: point `[sum q_x, sum q_y, sum q_z]`;
//!    line3 `[sum w_x, sum w_y, sum w_z, dot(t, w_x), dot(t, w_y), dot(t, w_z)]` (the last
//!    three dropped with a fixed direction); line2 the same in two components; plane
//!    `[sum r, dot(r, P_x), dot(r, P_y), dot(r, P_z)]` with `P_i = q_i - r_i n` (the last
//!    three dropped with a fixed normal). The rank is the number of free parameters (point 3;
//!    line3 4, fixed 2; line2 2, fixed 1; plane 3, fixed 1), full whenever the checks and the
//!    conditioning test passed; `cond` is the eigenvalue ratio of rule 4 (0 for the point and
//!    for fixed directions); iterations 0; stop
//!    `closed_form`.
//!
//! The fits are deterministic (D0) and ignore the seed.

// Indexed loops mirror the pinned rules (and the Python model in
// `fixtures/fit/make_lin_fixtures.py`) term by term.
#![allow(clippy::needless_range_loop)]

use fid_num::la::{sym_eig, Mat, MAX_DIM};
use fid_num::{f, red, NumError};
use fid_types::Determinism;

use crate::contract::{
    algorithm_id, check_points, command_row, normalize_direction, normalize_direction2, unit_direction, AlgorithmId,
    Centred, CommandRow, Constraint, Fit, FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method,
    NotConvergedReason, PointsView, Primitive, ResidualStats, StopReason, Weights, V2, V3,
};

/// Version of all four algorithms.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);

/// The primitives fitted by this module, in the order of [`command_rows`].
pub const PRIMITIVES: [Primitive; 4] = [Primitive::Point, Primitive::Line2, Primitive::Line3, Primitive::Plane];

const OP: &str = "fit.ls_lin";

/// Least-squares point (centroid), `fit.point.ls@1.0.0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PointLs;

/// Least-squares 2D line in a projection plane, `fit.line2.ls@1.0.0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Line2Ls;

/// Least-squares 3D line, `fit.line3.ls@1.0.0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Line3Ls;

/// Least-squares plane, `fit.plane.ls@1.0.0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaneLs;

/// The command data rows of `fit.ls_point@1`, `fit.ls_line2@1`, `fit.ls_line3@1` and
/// `fit.ls_plane@1` (W2 with R1 dry run, D0), in [`PRIMITIVES`] order.
pub fn command_rows() -> Result<Vec<CommandRow>, FitError> {
    let mut rows = alloc(PRIMITIVES.len())?;
    for p in PRIMITIVES {
        rows.push(command_row(p, Method::LeastSquares, VERSION, Determinism::D0)?);
    }
    Ok(rows)
}

fn alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    Ok(v)
}

fn id(p: Primitive) -> AlgorithmId {
    // `least squares` is defined for every primitive, so this cannot fail; the fallback keeps
    // the function total without a panic path.
    algorithm_id(p, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: p.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// Rule 1. Returns the fixed direction, if any.
fn params_for(p: Primitive, pts: &PointsView<'_>, params: &FitParams) -> Result<Option<V3>, FitError> {
    params.validate(pts)?;
    if params.method != Method::LeastSquares {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if !matches!(params.weights, Weights::Uniform) {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    for c in &params.constraints {
        let ok = match c {
            Constraint::FixedAxisDirection(_) => p != Primitive::Point,
            Constraint::ProjectionPlane { .. } => p == Primitive::Line2,
            Constraint::FixedRadius(_) => false,
        };
        if !ok {
            return Err(FitError::InvalidParams { field: "constraints" });
        }
    }
    Ok(params.fixed_axis_direction())
}

/// Rule 2.
fn centre(p: Primitive, pts: &PointsView<'_>, params: &FitParams, fixed: bool) -> Result<Centred, FitError> {
    if fixed {
        if pts.is_empty() {
            return Err(FitError::TooFewPoints { n: 0, need: 1 });
        }
        Centred::new(pts)
    } else {
        Ok(check_points(p, pts, &params.thresholds)?.0)
    }
}

/// The first `K` coordinate columns of the scaled data, in point order.
fn columns<const K: usize>(c: &Centred) -> Result<[Vec<f64>; K], FitError> {
    let n = c.len();
    let mut cols: [Vec<f64>; K] = core::array::from_fn(|_| Vec::new());
    for col in cols.iter_mut() {
        *col = alloc(n)?;
    }
    for q in c.xyz().as_chunks::<3>().0 {
        for (col, &x) in cols.iter_mut().zip(q) {
            col.push(x);
        }
    }
    Ok(cols)
}

/// Rule 3: the scatter matrix of the columns (upper triangle filled, lower mirrored).
fn scatter<const K: usize>(cols: &[Vec<f64>; K]) -> Result<[[f64; K]; K], FitError> {
    let mut s = [[0.0; K]; K];
    for j in 0..K {
        for k in j..K {
            let v = red::dot(&cols[j], &cols[k])?;
            s[j][k] = v;
            s[k][j] = v;
        }
    }
    Ok(s)
}

/// Eigenpairs of a `K x K` scatter matrix (rule 3): `(values, vectors)` with `values`
/// ascending and `vectors[k]` the eigenvector of `values[k]`.
fn eig<const K: usize>(s: &[[f64; K]; K]) -> Result<([f64; K], [[f64; K]; K]), FitError> {
    let mut data = alloc(K * K)?;
    for row in s {
        data.extend_from_slice(row);
    }
    let e = match sym_eig(&Mat::new(K, K, data)?, 0.0) {
        Ok(e) => e,
        Err(NumError::NoConvergence { sweeps, .. }) => {
            return Err(FitError::NotConverged {
                iterations: sweeps,
                reason: NotConvergedReason::JacobiSweeps,
                last: None,
            })
        }
        Err(e) => return Err(FitError::Num(e)),
    };
    let (vals, vecs) = (e.values(), e.vectors().data());
    if vals.len() != K || vecs.len() != K * K {
        return Err(FitError::Num(NumError::Domain { op: OP, detail: "eig_shape" }));
    }
    let mut values = [0.0; K];
    let mut vectors = [[0.0; K]; K];
    for k in 0..K {
        values[k] = vals[k];
        for r in 0..K {
            vectors[k][r] = vecs[r * K + k];
        }
    }
    Ok((values, vectors))
}

/// Rule 4: the eigenvalue ratio `total_max(0, lb) / la` of the pair `(la, lb)`, `la >= lb`,
/// accepted when at most `max`.
fn eig_ratio(la: f64, lb: f64, max: f64) -> Result<f64, FitError> {
    if la <= 0.0 || !la.is_finite() {
        return Err(FitError::IllConditioned { cond: None });
    }
    let ratio = f::total_max(0.0, lb)? / la;
    if ratio.is_finite() && ratio <= max {
        Ok(ratio)
    } else {
        Err(FitError::IllConditioned { cond: if ratio.is_finite() { Some(ratio) } else { None } })
    }
}

fn diagnostics(grad: &[f64], rank: usize, cond: f64) -> Result<FitDiagnostics, FitError> {
    Ok(FitDiagnostics { grad_norm: red::norm2(grad)?, rank, cond, iterations: 0, stop: StopReason::ClosedForm })
}

/// Residual and gradient parts shared by the 3D and 2D lines (rules 6 and 8): for each point
/// `t_i = red::dot(q_i, d)` and `w_i = q_i - t_i d`; returns `(t, w columns)`.
fn line_parts<const K: usize>(c: &Centred, d: &[f64; K]) -> Result<(Vec<f64>, [Vec<f64>; K]), FitError> {
    let n = c.len();
    let mut t = alloc(n)?;
    let mut w: [Vec<f64>; K] = core::array::from_fn(|_| Vec::new());
    for col in w.iter_mut() {
        *col = alloc(n)?;
    }
    for q in c.xyz().as_chunks::<3>().0 {
        let ti = red::dot(&q[..K], d)?;
        t.push(ti);
        for k in 0..K {
            w[k].push(q[k] - ti * d[k]);
        }
    }
    Ok((t, w))
}

/// Gradient of a line fit (rule 8): sums of `w`, then (when the direction is free) dot
/// products of `t` with `w`.
fn line_grad<const K: usize>(t: &[f64], w: &[Vec<f64>; K], free_dir: bool) -> Result<Vec<f64>, FitError> {
    let mut g = alloc(2 * K)?;
    for col in w {
        g.push(red::sum(col)?);
    }
    if free_dir {
        for col in w {
            g.push(red::dot(t, col)?);
        }
    }
    Ok(g)
}

fn finish(
    p: Primitive,
    c: &Centred,
    feature: FittedFeature,
    residuals: Vec<f64>,
    diag: FitDiagnostics,
) -> Result<FitResult, FitError> {
    let feature = c.map().inverse_feature(&feature)?;
    FitResult::assemble(&feature, residuals, diag, None, id(p))
}

impl Fit for PointLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id(Primitive::Point)
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        params_for(Primitive::Point, pts, params)?;
        let c = centre(Primitive::Point, pts, params, false)?;
        let map = *c.map();
        let mut res = alloc(c.len())?;
        for q in c.xyz().as_chunks::<3>().0 {
            res.push(map.inverse_length(red::norm2(q)?)?);
        }
        let cols = columns::<3>(&c)?;
        let grad = [red::sum(&cols[0])?, red::sum(&cols[1])?, red::sum(&cols[2])?];
        let diag = diagnostics(&grad, 3, 0.0)?;
        finish(Primitive::Point, &c, FittedFeature::Point { c: [0.0; 3] }, res, diag)
    }
}

impl Fit for Line3Ls {
    fn algorithm_id(&self) -> AlgorithmId {
        id(Primitive::Line3)
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        let fixed = params_for(Primitive::Line3, pts, params)?;
        let c = centre(Primitive::Line3, pts, params, fixed.is_some())?;
        let (d, cond) = match fixed {
            Some(f) => (normalize_direction(f)?, 0.0),
            None => {
                let (vals, vecs) = eig(&scatter(&columns::<3>(&c)?)?)?;
                let cond = eig_ratio(vals[2], vals[1], params.thresholds.eig_ratio_max)?;
                (normalize_direction(vecs[2])?, cond)
            }
        };
        let map = *c.map();
        let (t, w) = line_parts::<3>(&c, &d)?;
        let mut res = alloc(c.len())?;
        for i in 0..c.len() {
            res.push(map.inverse_length(red::norm2(&[w[0][i], w[1][i], w[2][i]])?)?);
        }
        let grad = line_grad(&t, &w, fixed.is_none())?;
        let diag = diagnostics(&grad, if fixed.is_some() { 2 } else { 4 }, cond)?;
        finish(Primitive::Line3, &c, FittedFeature::Line3 { p: [0.0; 3], d }, res, diag)
    }
}

const BLOCK: usize = red::BLOCK;

/// Minimum non-zero residual magnitude (`2^-300`) for certifying `red::sum(r * s) == red::sum(r) * s`
/// without subnormal intermediates when `|exp| <= 200`.
const R_TINY_THRESH: f64 = f64::from_bits(((1023 - 300) as u64) << 52);

/// Minimum non-zero scaled coordinate magnitude (`2^-128`, ~23 orders of magnitude below
/// `f64::EPSILON`) for certifying that every `tsqr::<3>` Householder reflector (`H_0`, `H_1`)
/// across all `MAX_DIM = 4096` blocks is strictly normal and orthogonal to `O(eps_mach)`:
/// - With `2^-128 <= |q_ij| < 2^13` (`tr < 4 * MAX_POINTS = 2^26`), any non-zero `xnorm_0 >= 2^-128`,
///   `|u0| < 2^15`, and non-zero `|v_0[i]| >= 2^-143` (LSB `>= 2^-195`), so `H_0` is orthogonal to
///   `O(eps_mach)` in every block.
/// - By `H_0` orthogonality over at most `4099` blocks (`MAX_POINTS = 2^24`), whenever
///   `R_{b-1}[1,1] == 0`, any non-zero `R_{b-1}[0,1]` satisfies `|R_{b-1}[0,1]| >= 2^-129` (LSB
///   `>= 2^-181`). Every non-zero product `v_0[i] * w[1][i]` has magnitude `>= 2^-271` and LSB
///   `>= 2^-323`; by binary64 power-of-two lattice closure `|red::dot(v_0, col_1)|` is either `0`
///   or `>= 2^-323`, `|s| >= 2^-323`, and every non-zero entry of `w[1][1..m]` after `H_0` is
///   `>= 2^-466` (`|s * v_0[i]| >= 2^-466` for zero entries; `>= 2^-181` for non-zero entries).
///   Hence the first non-zero `xnorm_1 >= 2^-466 >> f64::MIN_POSITIVE` (even `xnorm_1^2 >= 2^-932
///   >> f64::MIN_POSITIVE`), and since `v_0[1] == 0` leaves `R_{b-1}[1,1]` untouched, `|R_b[1,1]|`
///   stays monotonically `>= 2^-466` across all subsequent blocks (`k = 2` calls no `reflect`).
/// - Exact `+0.0` and `-0.0` do not trigger this threshold, keeping flat axis-aligned planes on
///   the fast path.
const Q_TINY_THRESH: f64 = f64::from_bits(((1023 - 128) as u64) << 52);

#[derive(Clone, Copy)]
struct Pair {
    s: f64,
    c: f64,
}

/// Reusable 40 KiB L1-resident scratch tile for 4-block transposed passes (`[[f64; 4]; 256]` per
/// coordinate plus `[[f64; 256]; 4]` residual staging buffer), avoiding repeated stack zeroing and
/// eliminating the double-write of `res.resize(len, 0.0)`.
struct Tile4 {
    qx: [[f64; 4]; BLOCK],
    qy: [[f64; 4]; BLOCK],
    qz: [[f64; 4]; BLOCK],
    r: [[f64; 4]; BLOCK],
    out: [[f64; BLOCK]; 4],
}

impl Tile4 {
    fn new() -> Self {
        Self {
            qx: [[0.0; 4]; BLOCK],
            qy: [[0.0; 4]; BLOCK],
            qz: [[0.0; 4]; BLOCK],
            r: [[0.0; 4]; BLOCK],
            out: [[0.0; BLOCK]; 4],
        }
    }
}

/// Knuth TwoSum compensation step: bit-identical to Neumaier for every finite pair without
/// intermediate overflow (Boldo, Graillat & Muller 2017); any overflow in `t - *s` makes `*c`
/// non-finite and triggers the exact `plane_ls_reference` fallback.
#[inline]
fn knuth_step(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    let v = t - *s;
    *c += (*s - (t - v)) + (x - v);
    *s = t;
}

/// FastTwoSum step when `|*s| >= |x|` is mathematically guaranteed (regardless of sign):
/// bit-identical to Neumaier with 4 FP ops instead of 7.
#[inline]
fn fast_two_sum(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    *c += (*s - t) + x;
    *s = t;
}

#[inline]
fn combine(a: Pair, b: Pair) -> Pair {
    let s = a.s + b.s;
    let cond = a.s.abs() >= b.s.abs();
    let hi = if cond { a.s } else { b.s };
    let lo = if cond { b.s } else { a.s };
    let e = (hi - s) + lo;
    Pair { s, c: (a.c + b.c) + e }
}

/// Exact `O(log blocks)` streaming binary-tree reducer matching `fid_num::red`'s `left = count / 2`
/// recursive split. Lets every pass process 4 full `BLOCK`-element chunks in lockstep even when
/// `blocks` splits into odd subtrees (e.g. `100_000` points -> `391` blocks -> `3 + 3` subtrees),
/// while combining all leaf pairs in 100% bit-identical binary-tree order.
struct TreeReducer<const M: usize> {
    counts: [usize; 32],
    left_val: [[Pair; M]; 32],
    has_left: [bool; 32],
    depth: usize,
    result: [Pair; M],
}

impl<const M: usize> TreeReducer<M> {
    fn new(blocks: usize) -> Self {
        let mut counts = [0usize; 32];
        counts[0] = blocks;
        Self {
            counts,
            left_val: [[Pair { s: 0.0, c: 0.0 }; M]; 32],
            has_left: [false; 32],
            depth: 1,
            result: [Pair { s: 0.0, c: 0.0 }; M],
        }
    }

    #[inline]
    fn push(&mut self, mut val: [Pair; M]) {
        while self.counts[self.depth - 1] > 1 {
            let c = self.counts[self.depth - 1];
            self.counts[self.depth] = c / 2;
            self.has_left[self.depth] = false;
            self.depth += 1;
        }
        self.depth -= 1;
        while self.depth > 0 {
            let top = self.depth - 1;
            if !self.has_left[top] {
                self.left_val[top] = val;
                self.has_left[top] = true;
                let c = self.counts[top];
                self.counts[self.depth] = c - c / 2;
                self.has_left[self.depth] = false;
                self.depth += 1;
                return;
            }
            let lv = self.left_val[top];
            for m in 0..M {
                val[m] = combine(lv[m], val[m]);
            }
            self.depth -= 1;
        }
        self.result = val;
    }

    #[inline]
    fn finish(self) -> [Pair; M] {
        self.result
    }
}

#[inline]
fn pairs4(s0: [f64; 2], c0: [f64; 2], s1: [f64; 2], c1: [f64; 2]) -> [Pair; 4] {
    [Pair { s: s0[0], c: c0[0] }, Pair { s: s0[1], c: c0[1] }, Pair { s: s1[0], c: c1[0] }, Pair { s: s1[1], c: c1[1] }]
}

#[inline]
fn finish_pair_opt(p: Pair) -> Option<f64> {
    if !p.s.is_finite() || !p.c.is_finite() {
        return None;
    }
    let r = if p.c == 0.0 { p.s } else { p.s + p.c };
    if r.is_finite() {
        Some(r)
    } else {
        None
    }
}

/// `2^k` for `k` in `[-1022, 1023]` (normal power of two, exact).
#[inline]
fn pow2(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// Binary exponent `e` with `2^e <= m < 2^(e + 1)`, for finite `m > 0` (subnormals included).
#[inline]
fn exponent(m: f64) -> i32 {
    let b = m.to_bits();
    let biased = ((b >> 52) & 0x7FF) as i32;
    if biased == 0 {
        (63 - b.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

/// Exact 3-element branchless Knuth TwoSum dot product, bit-identical to `red::dot(&[a0,a1,a2], &n)`
/// for bounded scaled coordinates (`|a_k| <= 8192`, `|n_k| <= 1`, overflow impossible).
#[inline]
fn dot3_exact(a0: f64, a1: f64, a2: f64, n: V3) -> f64 {
    let x0 = a0 * n[0];
    let x1 = a1 * n[1];
    let x2 = a2 * n[2];
    let t1 = x0 + x1;
    let v1 = t1 - x0;
    let e1 = (x0 - (t1 - v1)) + (x1 - v1);
    let t2 = t1 + x2;
    let v2 = t2 - t1;
    let e2 = (t1 - (t2 - v2)) + (x2 - v2);
    let c2 = e1 + e2;
    if c2 == 0.0 {
        t2
    } else {
        t2 + c2
    }
}

/// Pass 1 single-block centroid sum (`xyz` length `3 * pts_in_block`, non-empty).
#[inline]
fn block_centroid_1(xyz: &[f64]) -> [Pair; 3] {
    let mut sx = xyz[0];
    let mut cx = 0.0_f64;
    let mut sy = xyz[1];
    let mut cy = 0.0_f64;
    let mut sz = xyz[2];
    let mut cz = 0.0_f64;
    for p in xyz[3..].as_chunks::<3>().0 {
        knuth_step(&mut sx, &mut cx, p[0]);
        knuth_step(&mut sy, &mut cy, p[1]);
        knuth_step(&mut sz, &mut cz, p[2]);
    }
    [Pair { s: sx, c: cx }, Pair { s: sy, c: cy }, Pair { s: sz, c: cz }]
}

/// Pass 1 four-block lockstep direct strided centroid sum (zero copy, 2 × `f64x2` Knuth per axis),
/// returning `[coord][block]` individual pairs for `TreeReducer`.
#[inline(never)]
fn block_centroid_4(xyz: &[f64], lo_pt: usize) -> [[Pair; 4]; 3] {
    let b0 = &xyz[3 * lo_pt..3 * (lo_pt + BLOCK)];
    let b1 = &xyz[3 * (lo_pt + BLOCK)..3 * (lo_pt + 2 * BLOCK)];
    let b2 = &xyz[3 * (lo_pt + 2 * BLOCK)..3 * (lo_pt + 3 * BLOCK)];
    let b3 = &xyz[3 * (lo_pt + 3 * BLOCK)..3 * (lo_pt + 4 * BLOCK)];
    let mut out = [[Pair { s: 0.0, c: 0.0 }; 4]; 3];
    for coord in 0..3 {
        let mut s0 = [b0[coord], b1[coord]];
        let mut c0 = [0.0_f64; 2];
        let mut s1 = [b2[coord], b3[coord]];
        let mut c1 = [0.0_f64; 2];
        for k in 1..BLOCK {
            let p = 3 * k + coord;
            knuth_step(&mut s0[0], &mut c0[0], b0[p]);
            knuth_step(&mut s0[1], &mut c0[1], b1[p]);
            knuth_step(&mut s1[0], &mut c1[0], b2[p]);
            knuth_step(&mut s1[1], &mut c1[1], b3[p]);
        }
        out[coord] = pairs4(s0, c0, s1, c1);
    }
    out
}

fn reduce_centroid(xyz: &[f64], n: usize) -> [Pair; 3] {
    let blocks = n.div_ceil(BLOCK);
    let mut red = TreeReducer::<3>::new(blocks);
    let mut lo = 0usize;
    while lo + 4 * BLOCK <= n {
        let ps = block_centroid_4(xyz, lo);
        for b in 0..4 {
            red.push([ps[0][b], ps[1][b], ps[2][b]]);
        }
        lo += 4 * BLOCK;
    }
    while lo < n {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        red.push(block_centroid_1(&xyz[3 * lo..3 * hi]));
        lo = hi;
    }
    red.finish()
}

/// Fast O(min(n, 256)) scale exponent probe so Pass 2 computes exact `q = (x - c) * 2^-exp` directly.
fn probe_scale_exp(xyz: &[f64], n: usize, c: V3) -> Option<i32> {
    let step = if n > 256 { n / 256 } else { 1 };
    let mut max_abs = 0.0_f64;
    let mut i = 0usize;
    while i < n {
        let off = 3 * i;
        let dx = xyz[off] - c[0];
        let dy = xyz[off + 1] - c[1];
        let dz = xyz[off + 2] - c[2];
        if !(dx.is_finite() && dy.is_finite() && dz.is_finite()) {
            return None;
        }
        let ax = dx.abs();
        let ay = dy.abs();
        let az = dz.abs();
        if ax > max_abs {
            max_abs = ax;
        }
        if ay > max_abs {
            max_abs = ay;
        }
        if az > max_abs {
            max_abs = az;
        }
        i += step;
    }
    if max_abs == 0.0 || !max_abs.is_finite() {
        return None;
    }
    let e_m = exponent(max_abs);
    let (d1, d2) = if e_m > 1022 {
        (pow2(-1022), pow2(1022 - e_m))
    } else if e_m >= -1022 {
        (pow2(-e_m), 1.0)
    } else {
        (pow2(1022), pow2(-e_m - 1022))
    };
    let mut sum_sq = 0.0_f64;
    let mut count = 0usize;
    let mut j = 0usize;
    while j < n {
        let off = 3 * j;
        let ux = (xyz[off] - c[0]) * d1 * d2;
        let uy = (xyz[off + 1] - c[1]) * d1 * d2;
        let uz = (xyz[off + 2] - c[2]) * d1 * d2;
        sum_sq += ux * ux + uy * uy + uz * uz;
        count += 1;
        j += step;
    }
    let rms_scaled = f::sqrt(sum_sq / (count as f64)).ok()?;
    let rms = if e_m >= -1022 { rms_scaled * pow2(e_m) } else { rms_scaled * pow2(e_m + 1022) * pow2(-1022) };
    if rms == 0.0 || !rms.is_finite() {
        return None;
    }
    let exp = exponent(rms);
    // `Centred::new` evaluates `red::norm2(&d)` before dividing by `sqrt(n)`, so unscaled
    // `||d||_2 = sqrt(tr) * 2^exp` must stay strictly below `f64::MAX` to prevent both overflow
    // and any 1-ULP boundary divergence against `red::norm2(&d)`. Because `PointsView::MAX_POINTS
    // = 2^24` and Pass 2 certifies `rms_scaled < 2`, `tr < 4 * n <= 2^26` (`sqrt(tr) < 2^13`), so
    // `exp <= 1008` guarantees `red::norm2(&d) < 2^1021 << f64::MAX` on both free-normal and
    // fixed-normal paths at zero runtime cost.
    if (-1022..=1008).contains(&exp) {
        Some(exp)
    } else {
        None
    }
}

#[inline]
fn max4(m: [f64; 4]) -> f64 {
    let a = if m[0] > m[1] { m[0] } else { m[1] };
    let b = if m[2] > m[3] { m[2] } else { m[3] };
    if a > b {
        a
    } else {
        b
    }
}

/// Pure 4-block transposed deinterleave + centering/scaling into `tile.{qx,qy,qz}` (24 KiB L1).
/// Kept separate from max/dot3 so all constants stay in XMM registers with zero stack spills.
#[inline(never)]
fn deint_scale_4(xyz: &[f64], lo_pt: usize, c: V3, inv_s: f64, tile: &mut Tile4) {
    let b0 = &xyz[3 * lo_pt..3 * (lo_pt + BLOCK)];
    let b1 = &xyz[3 * (lo_pt + BLOCK)..3 * (lo_pt + 2 * BLOCK)];
    let b2 = &xyz[3 * (lo_pt + 2 * BLOCK)..3 * (lo_pt + 3 * BLOCK)];
    let b3 = &xyz[3 * (lo_pt + 3 * BLOCK)..3 * (lo_pt + 4 * BLOCK)];
    let cx = c[0];
    let cy = c[1];
    let cz = c[2];
    for k in 0..BLOCK {
        let p = 3 * k;
        tile.qx[k] = [(b0[p] - cx) * inv_s, (b1[p] - cx) * inv_s, (b2[p] - cx) * inv_s, (b3[p] - cx) * inv_s];
        tile.qy[k] =
            [(b0[p + 1] - cy) * inv_s, (b1[p + 1] - cy) * inv_s, (b2[p + 1] - cy) * inv_s, (b3[p + 1] - cy) * inv_s];
        tile.qz[k] =
            [(b0[p + 2] - cz) * inv_s, (b1[p + 2] - cz) * inv_s, (b2[p + 2] - cz) * inv_s, (b3[p + 2] - cz) * inv_s];
    }
}

/// Vectorized max-abs over an L1-resident `[[f64; 4]; BLOCK]` transposed tile.
#[inline]
fn max_abs_tr(a: &[[f64; 4]; BLOCK]) -> f64 {
    let mut m0 = [0.0_f64; 2];
    let mut m1 = [0.0_f64; 2];
    for ak in a {
        let a0 = ak[0].abs();
        let a1 = ak[1].abs();
        let a2 = ak[2].abs();
        let a3 = ak[3].abs();
        if a0 > m0[0] {
            m0[0] = a0;
        }
        if a1 > m0[1] {
            m0[1] = a1;
        }
        if a2 > m1[0] {
            m1[0] = a2;
        }
        if a3 > m1[1] {
            m1[1] = a3;
        }
    }
    max4([m0[0], m0[1], m1[0], m1[1]])
}

/// Branchless check for `0.0 < |q| < Q_TINY_THRESH` (exact `±0.0`, `±Inf`, and `NaN` are `false`).
#[inline]
fn is_tiny_q(q: f64) -> bool {
    let a = q.abs();
    (a > 0.0) & (a < Q_TINY_THRESH)
}

#[cold]
#[inline(never)]
fn has_tiny_q_tile(a: &[[f64; 4]; BLOCK]) -> bool {
    for ak in a {
        if is_tiny_q(ak[0]) || is_tiny_q(ak[1]) || is_tiny_q(ak[2]) || is_tiny_q(ak[3]) {
            return true;
        }
    }
    false
}

/// Vectorized max-abs fused with branchless `min` filter for `0.0 < |q| < Q_TINY_THRESH` over an
/// L1-resident `[[f64; 4]; BLOCK]` transposed tile (zero spills, paired `maxpd`/`minpd`).
#[inline]
fn max_abs_and_tiny_tr(a: &[[f64; 4]; BLOCK]) -> (f64, bool) {
    let mut m0 = [0.0_f64; 2];
    let mut m1 = [0.0_f64; 2];
    let mut lo0 = [Q_TINY_THRESH; 2];
    let mut lo1 = [Q_TINY_THRESH; 2];
    for ak in a {
        let a0 = ak[0].abs();
        let a1 = ak[1].abs();
        let a2 = ak[2].abs();
        let a3 = ak[3].abs();
        if a0 > m0[0] {
            m0[0] = a0;
        }
        if a1 > m0[1] {
            m0[1] = a1;
        }
        if a2 > m1[0] {
            m1[0] = a2;
        }
        if a3 > m1[1] {
            m1[1] = a3;
        }
        if a0 < lo0[0] {
            lo0[0] = a0;
        }
        if a1 < lo0[1] {
            lo0[1] = a1;
        }
        if a2 < lo1[0] {
            lo1[0] = a2;
        }
        if a3 < lo1[1] {
            lo1[1] = a3;
        }
    }
    let mr0 = if m0[0] > m1[0] { m0[0] } else { m1[0] };
    let mr1 = if m0[1] > m1[1] { m0[1] } else { m1[1] };
    let mx = if mr0 > mr1 { mr0 } else { mr1 };
    let lr0 = if lo0[0] < lo1[0] { lo0[0] } else { lo1[0] };
    let lr1 = if lo0[1] < lo1[1] { lo0[1] } else { lo1[1] };
    let mn = if lr0 < lr1 { lr0 } else { lr1 };
    let tiny = if mn < Q_TINY_THRESH && mx > 0.0 { has_tiny_q_tile(a) } else { false };
    (mx, tiny)
}

#[cold]
#[inline(never)]
fn has_tiny_r_tile(r: &[[f64; 4]; BLOCK]) -> bool {
    for rk in r {
        if (rk[0].abs() < R_TINY_THRESH && rk[0] != 0.0)
            || (rk[1].abs() < R_TINY_THRESH && rk[1] != 0.0)
            || (rk[2].abs() < R_TINY_THRESH && rk[2] != 0.0)
            || (rk[3].abs() < R_TINY_THRESH && rk[3] != 0.0)
        {
            return true;
        }
    }
    false
}

#[inline]
fn sq4_tr_fast(a: &[[f64; 4]; BLOCK], m2: f64) -> [Pair; 4] {
    let a0 = a[0];
    let mut s0 = [a0[0] * a0[0], a0[1] * a0[1]];
    let mut c0 = [0.0_f64; 2];
    let mut s1 = [a0[2] * a0[2], a0[3] * a0[3]];
    let mut c1 = [0.0_f64; 2];
    let m2_ok = m2.is_finite();
    let mut k = 1usize;
    while k < BLOCK {
        if m2_ok && s0[0] >= m2 && s0[1] >= m2 && s1[0] >= m2 && s1[1] >= m2 {
            break;
        }
        let ak = a[k];
        knuth_step(&mut s0[0], &mut c0[0], ak[0] * ak[0]);
        knuth_step(&mut s0[1], &mut c0[1], ak[1] * ak[1]);
        knuth_step(&mut s1[0], &mut c1[0], ak[2] * ak[2]);
        knuth_step(&mut s1[1], &mut c1[1], ak[3] * ak[3]);
        k += 1;
    }
    while k < BLOCK {
        let ak = a[k];
        fast_two_sum(&mut s0[0], &mut c0[0], ak[0] * ak[0]);
        fast_two_sum(&mut s0[1], &mut c0[1], ak[1] * ak[1]);
        fast_two_sum(&mut s1[0], &mut c1[0], ak[2] * ak[2]);
        fast_two_sum(&mut s1[1], &mut c1[1], ak[3] * ak[3]);
        k += 1;
    }
    pairs4(s0, c0, s1, c1)
}

/// Signed `FastTwoSum`-accelerated 4-block dot product over L1-resident tiles.
/// Every product `p = a[k][b] * b[k][b]` satisfies `|p| <= m_ab`, so whenever all 4 lanes satisfy
/// `|s_b| >= (CHUNK + 1) * m_ab` (finite), every step of the next `CHUNK` iterations is
/// mathematically guaranteed to satisfy `|s_b| >= |p|`, where `fast_two_sum` is bit-identical to
/// `neumaier_step` / `knuth_step` (regardless of sign) at half the FP add count.
#[inline(never)]
fn dot4_tr_fast(a: &[[f64; 4]; BLOCK], b: &[[f64; 4]; BLOCK], m_ab: f64) -> [Pair; 4] {
    const CHUNK: usize = 8;
    let a0 = a[0];
    let b0 = b[0];
    let mut s0 = [a0[0] * b0[0], a0[1] * b0[1]];
    let mut c0 = [0.0_f64; 2];
    let mut s1 = [a0[2] * b0[2], a0[3] * b0[3]];
    let mut c1 = [0.0_f64; 2];
    let thresh = ((CHUNK + 1) as f64) * m_ab;
    let thresh_ok = thresh.is_finite();
    let mut k = 1usize;
    while k < BLOCK {
        let end = (k + CHUNK).min(BLOCK);
        if thresh_ok && s0[0].abs() >= thresh && s0[1].abs() >= thresh && s1[0].abs() >= thresh && s1[1].abs() >= thresh
        {
            while k < end {
                let ak = a[k];
                let bk = b[k];
                fast_two_sum(&mut s0[0], &mut c0[0], ak[0] * bk[0]);
                fast_two_sum(&mut s0[1], &mut c0[1], ak[1] * bk[1]);
                fast_two_sum(&mut s1[0], &mut c1[0], ak[2] * bk[2]);
                fast_two_sum(&mut s1[1], &mut c1[1], ak[3] * bk[3]);
                k += 1;
            }
        } else {
            while k < end {
                let ak = a[k];
                let bk = b[k];
                knuth_step(&mut s0[0], &mut c0[0], ak[0] * bk[0]);
                knuth_step(&mut s0[1], &mut c0[1], ak[1] * bk[1]);
                knuth_step(&mut s1[0], &mut c1[0], ak[2] * bk[2]);
                knuth_step(&mut s1[1], &mut c1[1], ak[3] * bk[3]);
                k += 1;
            }
        }
    }
    pairs4(s0, c0, s1, c1)
}

#[inline]
fn gdot4_tr(r: &[[f64; 4]; BLOCK], q: &[[f64; 4]; BLOCK], nk: f64) -> [Pair; 4] {
    let r0 = r[0];
    let q0 = q[0];
    let mut s0 = [r0[0] * (q0[0] - r0[0] * nk), r0[1] * (q0[1] - r0[1] * nk)];
    let mut c0 = [0.0_f64; 2];
    let mut s1 = [r0[2] * (q0[2] - r0[2] * nk), r0[3] * (q0[3] - r0[3] * nk)];
    let mut c1 = [0.0_f64; 2];
    for k in 1..BLOCK {
        let rk = r[k];
        let qk = q[k];
        knuth_step(&mut s0[0], &mut c0[0], rk[0] * (qk[0] - rk[0] * nk));
        knuth_step(&mut s0[1], &mut c0[1], rk[1] * (qk[1] - rk[1] * nk));
        knuth_step(&mut s1[0], &mut c1[0], rk[2] * (qk[2] - rk[2] * nk));
        knuth_step(&mut s1[1], &mut c1[1], rk[3] * (qk[3] - rk[3] * nk));
    }
    pairs4(s0, c0, s1, c1)
}

/// Sterbenz-accelerated exact `dot3` over flat contiguous `1024`-element views of
/// `tile.{qx,qy,qz}` -> `tile.r` so LLVM emits contiguous `movupd` vector loads and stores
/// (zero strided `movsd`/`movhpd` gathers, zero stack spills).
/// Whenever `|t2| < 0.25 * |x2|` for all 1024 points in the tile, Sterbenz's Lemma proves
/// `t2 = t1 + x2` is exact (`e2 == +0.0`, `t2 != -0.0`), cutting `dot3` from 14 to 8 adds; any
/// tile with a point failing Sterbenz falls back to exact full `dot3_exact`.
#[inline(never)]
fn dot3_tile_4(tile: &mut Tile4, n_dir: V3) {
    let nx = n_dir[0];
    let ny = n_dir[1];
    let nz = n_dir[2];
    let qx = tile.qx.as_flattened();
    let qy = tile.qy.as_flattened();
    let qz = tile.qz.as_flattened();
    let rr = tile.r.as_flattened_mut();
    let mut bad_sterbenz = false;
    for i in 0..4 * BLOCK {
        let x0 = qx[i] * nx;
        let x1 = qy[i] * ny;
        let x2 = qz[i] * nz;
        let t1 = x0 + x1;
        let v1 = t1 - x0;
        let e1 = (x0 - (t1 - v1)) + (x1 - v1);
        let t2 = t1 + x2;
        let sterbenz_ok = t2.abs() < 0.25 * x2.abs();
        bad_sterbenz |= !sterbenz_ok;
        rr[i] = t2 + e1;
    }
    if bad_sterbenz {
        for i in 0..4 * BLOCK {
            rr[i] = dot3_exact(qx[i], qy[i], qz[i], n_dir);
        }
    }
}

/// Fuses `g[0]`, scaled residual staging in `tile.out`, `min/max`, branchless tiny-residual
/// filter, and contiguous `res.extend_from_slice` appends. Splits `g0` and staging/extrema into
/// two L1-hot passes over the 8 KiB `tile.r` slice so every accumulator stays in XMM registers
/// with zero stack spills and zero per-point branches.
#[inline(never)]
fn flush_res_g0_4(tile: &mut Tile4, res: &mut Vec<f64>, s: f64) -> ([Pair; 4], f64, f64, bool) {
    // Pass A: pure 4-block `g0` Knuth reduction over 8 KiB L1-resident `tile.r` (zero spills).
    let rk0 = tile.r[0];
    let mut s0 = [rk0[0], rk0[1]];
    let mut c0 = [0.0_f64; 2];
    let mut s1 = [rk0[2], rk0[3]];
    let mut c1 = [0.0_f64; 2];
    for k in 1..BLOCK {
        let rk = tile.r[k];
        knuth_step(&mut s0[0], &mut c0[0], rk[0]);
        knuth_step(&mut s0[1], &mut c0[1], rk[1]);
        knuth_step(&mut s1[0], &mut c1[0], rk[2]);
        knuth_step(&mut s1[1], &mut c1[1], rk[3]);
    }

    // Pass B: scale `r * s` -> `tile.out`, track min/max and branchless `min |r|` (zero branches).
    let mut mn0 = [rk0[0] * s, rk0[1] * s];
    let mut mn1 = [rk0[2] * s, rk0[3] * s];
    let mut mx0 = mn0;
    let mut mx1 = mn1;
    let mut lo0 = [R_TINY_THRESH; 2];
    let mut lo1 = [R_TINY_THRESH; 2];
    for k in 0..BLOCK {
        let rk = tile.r[k];
        let m0 = rk[0] * s;
        let m1 = rk[1] * s;
        let m2 = rk[2] * s;
        let m3 = rk[3] * s;
        tile.out[0][k] = m0;
        tile.out[1][k] = m1;
        tile.out[2][k] = m2;
        tile.out[3][k] = m3;
        if m0 < mn0[0] {
            mn0[0] = m0;
        }
        if m1 < mn0[1] {
            mn0[1] = m1;
        }
        if m2 < mn1[0] {
            mn1[0] = m2;
        }
        if m3 < mn1[1] {
            mn1[1] = m3;
        }
        if m0 > mx0[0] {
            mx0[0] = m0;
        }
        if m1 > mx0[1] {
            mx0[1] = m1;
        }
        if m2 > mx1[0] {
            mx1[0] = m2;
        }
        if m3 > mx1[1] {
            mx1[1] = m3;
        }
        let a0 = rk[0].abs();
        let a1 = rk[1].abs();
        let a2 = rk[2].abs();
        let a3 = rk[3].abs();
        if a0 < lo0[0] {
            lo0[0] = a0;
        }
        if a1 < lo0[1] {
            lo0[1] = a1;
        }
        if a2 < lo1[0] {
            lo1[0] = a2;
        }
        if a3 < lo1[1] {
            lo1[1] = a3;
        }
    }

    for b in 0..4 {
        res.extend_from_slice(&tile.out[b]);
    }
    let mna = if mn0[0] < mn0[1] { mn0[0] } else { mn0[1] };
    let mnb = if mn1[0] < mn1[1] { mn1[0] } else { mn1[1] };
    let mxa = if mx0[0] > mx0[1] { mx0[0] } else { mx0[1] };
    let mxb = if mx1[0] > mx1[1] { mx1[0] } else { mx1[1] };
    let loa = if lo0[0] < lo0[1] { lo0[0] } else { lo0[1] };
    let lob = if lo1[0] < lo1[1] { lo1[0] } else { lo1[1] };
    let min_abs_r = if loa < lob { loa } else { lob };
    let any_tiny_r = if min_abs_r < R_TINY_THRESH { has_tiny_r_tile(&tile.r) } else { false };
    (pairs4(s0, c0, s1, c1), if mna < mnb { mna } else { mnb }, if mxa > mxb { mxa } else { mxb }, any_tiny_r)
}

/// Pass 2 single-block 6-way scatter on `q = (x - c) * inv_s`: `[sxx, syy, szz, sxy, sxz, syz]`,
/// plus `any_tiny_q` (true iff any scaled coordinate satisfies `0.0 < |q| < Q_TINY_THRESH`).
#[inline]
fn block_scatter_1(xyz: &[f64], c: V3, inv_s: f64) -> ([Pair; 6], bool) {
    let cx = c[0];
    let cy = c[1];
    let cz = c[2];
    let qx0 = (xyz[0] - cx) * inv_s;
    let qy0 = (xyz[1] - cy) * inv_s;
    let qz0 = (xyz[2] - cz) * inv_s;
    let mut any_tiny = is_tiny_q(qx0) | is_tiny_q(qy0) | is_tiny_q(qz0);
    let mut s0 = [qx0 * qx0, qy0 * qy0];
    let mut c0 = [0.0_f64; 2];
    let mut s1 = [qz0 * qz0, qx0 * qy0];
    let mut c1 = [0.0_f64; 2];
    let mut s2 = [qx0 * qz0, qy0 * qz0];
    let mut c2 = [0.0_f64; 2];
    for p in xyz[3..].as_chunks::<3>().0 {
        let qx = (p[0] - cx) * inv_s;
        let qy = (p[1] - cy) * inv_s;
        let qz = (p[2] - cz) * inv_s;
        any_tiny |= is_tiny_q(qx) | is_tiny_q(qy) | is_tiny_q(qz);
        knuth_step(&mut s0[0], &mut c0[0], qx * qx);
        knuth_step(&mut s0[1], &mut c0[1], qy * qy);
        knuth_step(&mut s1[0], &mut c1[0], qz * qz);
        knuth_step(&mut s1[1], &mut c1[1], qx * qy);
        knuth_step(&mut s2[0], &mut c2[0], qx * qz);
        knuth_step(&mut s2[1], &mut c2[1], qy * qz);
    }
    (
        [
            Pair { s: s0[0], c: c0[0] },
            Pair { s: s0[1], c: c0[1] },
            Pair { s: s1[0], c: c1[0] },
            Pair { s: s1[1], c: c1[1] },
            Pair { s: s2[0], c: c2[0] },
            Pair { s: s2[1], c: c2[1] },
        ],
        any_tiny,
    )
}

/// Pass 2 four-block L1-transposed 6-way scatter (`24 KiB` in `tile.{qx,qy,qz}`): uses `FastTwoSum`
/// on non-negative diagonals once `s >= max(|q|)^2` and chunked signed `FastTwoSum` on
/// off-diagonals once `|s| >= 9 * m_ab`, returning `[entry][block]` individual pairs for
/// `TreeReducer`, the tile's `max |q|`, and whether any `0.0 < |q| < Q_TINY_THRESH`.
#[inline(never)]
fn block_scatter_4(xyz: &[f64], lo_pt: usize, c: V3, inv_s: f64, tile: &mut Tile4) -> ([[Pair; 4]; 6], f64, bool) {
    deint_scale_4(xyz, lo_pt, c, inv_s, tile);
    let (mxv, tx) = max_abs_and_tiny_tr(&tile.qx);
    let (myv, ty) = max_abs_and_tiny_tr(&tile.qy);
    let (mzv, tz) = max_abs_and_tiny_tr(&tile.qz);
    let mxy = if mxv > myv { mxv } else { myv };
    let tile_max = if mxy > mzv { mxy } else { mzv };
    let pairs = [
        sq4_tr_fast(&tile.qx, mxv * mxv),
        sq4_tr_fast(&tile.qy, myv * myv),
        sq4_tr_fast(&tile.qz, mzv * mzv),
        dot4_tr_fast(&tile.qx, &tile.qy, mxv * myv),
        dot4_tr_fast(&tile.qx, &tile.qz, mxv * mzv),
        dot4_tr_fast(&tile.qy, &tile.qz, myv * mzv),
    ];
    (pairs, tile_max, tx | ty | tz)
}

fn reduce_scatter(xyz: &[f64], n: usize, c: V3, inv_s: f64, tile: &mut Tile4) -> ([Pair; 6], f64, bool) {
    let blocks = n.div_ceil(BLOCK);
    let mut red = TreeReducer::<6>::new(blocks);
    // Max `|q_ij|` across the first `MAX_DIM = 4096` points (`tsqr` block 0). When `n > MAX_DIM`,
    // `MAX_DIM = 4 * (4 * BLOCK)` is covered exactly by the first 4 tiles (`lo = 0, 1024, 2048,
    // 3072`) with 4 scalar comparisons total across the entire fit.
    let mut first_block_max = 0.0_f64;
    let mut any_tiny_q = false;
    let mut lo = 0usize;
    while lo + 4 * BLOCK <= n {
        let (ps, tile_max, tile_tiny) = block_scatter_4(xyz, lo, c, inv_s, tile);
        if lo < MAX_DIM && tile_max > first_block_max {
            first_block_max = tile_max;
        }
        any_tiny_q |= tile_tiny;
        for b in 0..4 {
            red.push([ps[0][b], ps[1][b], ps[2][b], ps[3][b], ps[4][b], ps[5][b]]);
        }
        lo += 4 * BLOCK;
    }
    while lo < n {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        let (p, blk_tiny) = block_scatter_1(&xyz[3 * lo..3 * hi], c, inv_s);
        any_tiny_q |= blk_tiny;
        red.push(p);
        lo = hi;
    }
    (red.finish(), first_block_max, any_tiny_q)
}

/// Pass 2 (fixed-normal variant): trace-only `sxx, syy, szz` to certify `exp` without off-diagonals.
#[inline]
fn block_diag_sq_1(xyz: &[f64], c: V3, inv_s: f64) -> [Pair; 3] {
    let qx0 = (xyz[0] - c[0]) * inv_s;
    let qy0 = (xyz[1] - c[1]) * inv_s;
    let qz0 = (xyz[2] - c[2]) * inv_s;
    let mut sx = qx0 * qx0;
    let mut cx = 0.0_f64;
    let mut sy = qy0 * qy0;
    let mut cy = 0.0_f64;
    let mut sz = qz0 * qz0;
    let mut cz = 0.0_f64;
    for p in xyz[3..].as_chunks::<3>().0 {
        let qx = (p[0] - c[0]) * inv_s;
        let qy = (p[1] - c[1]) * inv_s;
        let qz = (p[2] - c[2]) * inv_s;
        knuth_step(&mut sx, &mut cx, qx * qx);
        knuth_step(&mut sy, &mut cy, qy * qy);
        knuth_step(&mut sz, &mut cz, qz * qz);
    }
    [Pair { s: sx, c: cx }, Pair { s: sy, c: cy }, Pair { s: sz, c: cz }]
}

#[inline(never)]
fn block_diag_sq_4(xyz: &[f64], lo_pt: usize, c: V3, inv_s: f64, tile: &mut Tile4) -> [[Pair; 4]; 3] {
    deint_scale_4(xyz, lo_pt, c, inv_s, tile);
    let mxv = max_abs_tr(&tile.qx);
    let myv = max_abs_tr(&tile.qy);
    let mzv = max_abs_tr(&tile.qz);
    [sq4_tr_fast(&tile.qx, mxv * mxv), sq4_tr_fast(&tile.qy, myv * myv), sq4_tr_fast(&tile.qz, mzv * mzv)]
}

fn reduce_diag_sq(xyz: &[f64], n: usize, c: V3, inv_s: f64, tile: &mut Tile4) -> [Pair; 3] {
    let blocks = n.div_ceil(BLOCK);
    let mut red = TreeReducer::<3>::new(blocks);
    let mut lo = 0usize;
    while lo + 4 * BLOCK <= n {
        let ps = block_diag_sq_4(xyz, lo, c, inv_s, tile);
        for b in 0..4 {
            red.push([ps[0][b], ps[1][b], ps[2][b]]);
        }
        lo += 4 * BLOCK;
    }
    while lo < n {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        red.push(block_diag_sq_1(&xyz[3 * lo..3 * hi], c, inv_s));
        lo = hi;
    }
    red.finish()
}

struct Pass3Free {
    g: [Pair; 4],
    min_res: f64,
    max_res: f64,
    any_tiny_r: bool,
}

#[inline]
fn block_res_grad_free_1(xyz: &[f64], res: &mut Vec<f64>, c: V3, inv_s: f64, s: f64, n_dir: V3) -> Pass3Free {
    let cx = c[0];
    let cy = c[1];
    let cz = c[2];
    let nx = n_dir[0];
    let ny = n_dir[1];
    let nz = n_dir[2];

    let qx0 = (xyz[0] - cx) * inv_s;
    let qy0 = (xyz[1] - cy) * inv_s;
    let qz0 = (xyz[2] - cz) * inv_s;
    let r0 = dot3_exact(qx0, qy0, qz0, n_dir);
    let rm0 = r0 * s;
    res.push(rm0);
    let mut min_res = rm0;
    let mut max_res = rm0;
    let mut any_tiny_r = r0.abs() < R_TINY_THRESH && r0 != 0.0;

    let mut gs0 = [r0, r0 * (qx0 - r0 * nx)];
    let mut gc0 = [0.0_f64; 2];
    let mut gs1 = [r0 * (qy0 - r0 * ny), r0 * (qz0 - r0 * nz)];
    let mut gc1 = [0.0_f64; 2];

    for p in xyz[3..].as_chunks::<3>().0 {
        let qx = (p[0] - cx) * inv_s;
        let qy = (p[1] - cy) * inv_s;
        let qz = (p[2] - cz) * inv_s;
        let ri = dot3_exact(qx, qy, qz, n_dir);
        let rm = ri * s;
        res.push(rm);
        if rm < min_res {
            min_res = rm;
        }
        if rm > max_res {
            max_res = rm;
        }
        if ri.abs() < R_TINY_THRESH && ri != 0.0 {
            any_tiny_r = true;
        }
        knuth_step(&mut gs0[0], &mut gc0[0], ri);
        knuth_step(&mut gs0[1], &mut gc0[1], ri * (qx - ri * nx));
        knuth_step(&mut gs1[0], &mut gc1[0], ri * (qy - ri * ny));
        knuth_step(&mut gs1[1], &mut gc1[1], ri * (qz - ri * nz));
    }

    Pass3Free {
        g: [
            Pair { s: gs0[0], c: gc0[0] },
            Pair { s: gs0[1], c: gc0[1] },
            Pair { s: gs1[0], c: gc1[0] },
            Pair { s: gs1[1], c: gc1[1] },
        ],
        min_res,
        max_res,
        any_tiny_r,
    }
}

fn reduce_res_grad_free(
    xyz: &[f64],
    res: &mut Vec<f64>,
    c: V3,
    inv_s: f64,
    s: f64,
    n_dir: V3,
    tile: &mut Tile4,
) -> Pass3Free {
    let n = xyz.len() / 3;
    let blocks = n.div_ceil(BLOCK);
    let mut red = TreeReducer::<4>::new(blocks);
    let mut min_res = f64::INFINITY;
    let mut max_res = f64::NEG_INFINITY;
    let mut any_tiny_r = false;
    let mut lo = 0usize;
    while lo + 4 * BLOCK <= n {
        deint_scale_4(xyz, lo, c, inv_s, tile);
        dot3_tile_4(tile, n_dir);
        let (g0, mn, mx, tiny) = flush_res_g0_4(tile, res, s);
        let g1 = gdot4_tr(&tile.r, &tile.qx, n_dir[0]);
        let g2 = gdot4_tr(&tile.r, &tile.qy, n_dir[1]);
        let g3 = gdot4_tr(&tile.r, &tile.qz, n_dir[2]);
        for b in 0..4 {
            red.push([g0[b], g1[b], g2[b], g3[b]]);
        }
        if mn < min_res {
            min_res = mn;
        }
        if mx > max_res {
            max_res = mx;
        }
        any_tiny_r |= tiny;
        lo += 4 * BLOCK;
    }
    while lo < n {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        let p = block_res_grad_free_1(&xyz[3 * lo..3 * hi], res, c, inv_s, s, n_dir);
        red.push(p.g);
        if p.min_res < min_res {
            min_res = p.min_res;
        }
        if p.max_res > max_res {
            max_res = p.max_res;
        }
        any_tiny_r |= p.any_tiny_r;
        lo = hi;
    }
    Pass3Free { g: red.finish(), min_res, max_res, any_tiny_r }
}

struct Pass3Fixed {
    g0: Pair,
    min_res: f64,
    max_res: f64,
    any_tiny_r: bool,
}

#[inline]
fn block_res_grad_fixed_1(xyz: &[f64], res: &mut Vec<f64>, c: V3, inv_s: f64, s: f64, n_dir: V3) -> Pass3Fixed {
    let cx = c[0];
    let cy = c[1];
    let cz = c[2];
    let qx0 = (xyz[0] - cx) * inv_s;
    let qy0 = (xyz[1] - cy) * inv_s;
    let qz0 = (xyz[2] - cz) * inv_s;
    let r0 = dot3_exact(qx0, qy0, qz0, n_dir);
    let rm0 = r0 * s;
    res.push(rm0);
    let mut min_res = rm0;
    let mut max_res = rm0;
    let mut any_tiny_r = r0.abs() < R_TINY_THRESH && r0 != 0.0;
    let mut gs = r0;
    let mut gc = 0.0_f64;

    for p in xyz[3..].as_chunks::<3>().0 {
        let qx = (p[0] - cx) * inv_s;
        let qy = (p[1] - cy) * inv_s;
        let qz = (p[2] - cz) * inv_s;
        let ri = dot3_exact(qx, qy, qz, n_dir);
        let rm = ri * s;
        res.push(rm);
        if rm < min_res {
            min_res = rm;
        }
        if rm > max_res {
            max_res = rm;
        }
        if ri.abs() < R_TINY_THRESH && ri != 0.0 {
            any_tiny_r = true;
        }
        knuth_step(&mut gs, &mut gc, ri);
    }

    Pass3Fixed { g0: Pair { s: gs, c: gc }, min_res, max_res, any_tiny_r }
}

fn reduce_res_grad_fixed(
    xyz: &[f64],
    res: &mut Vec<f64>,
    c: V3,
    inv_s: f64,
    s: f64,
    n_dir: V3,
    tile: &mut Tile4,
) -> Pass3Fixed {
    let n = xyz.len() / 3;
    let blocks = n.div_ceil(BLOCK);
    let mut red = TreeReducer::<1>::new(blocks);
    let mut min_res = f64::INFINITY;
    let mut max_res = f64::NEG_INFINITY;
    let mut any_tiny_r = false;
    let mut lo = 0usize;
    while lo + 4 * BLOCK <= n {
        deint_scale_4(xyz, lo, c, inv_s, tile);
        dot3_tile_4(tile, n_dir);
        let (g0, mn, mx, tiny) = flush_res_g0_4(tile, res, s);
        for g in g0 {
            red.push([g]);
        }
        if mn < min_res {
            min_res = mn;
        }
        if mx > max_res {
            max_res = mx;
        }
        any_tiny_r |= tiny;
        lo += 4 * BLOCK;
    }
    while lo < n {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        let p = block_res_grad_fixed_1(&xyz[3 * lo..3 * hi], res, c, inv_s, s, n_dir);
        red.push([p.g0]);
        if p.min_res < min_res {
            min_res = p.min_res;
        }
        if p.max_res > max_res {
            max_res = p.max_res;
        }
        any_tiny_r |= p.any_tiny_r;
        lo = hi;
    }
    Pass3Fixed { g0: red.finish()[0], min_res, max_res, any_tiny_r }
}

/// Exact reference `PlaneLs` implementation (used as seamless fallback for extreme scales,
/// power-of-two scale boundaries, near-collinear inputs, and bit-exact unit verification).
fn plane_ls_reference(pts: &PointsView<'_>, params: &FitParams, fixed: Option<V3>) -> Result<FitResult, FitError> {
    let c = centre(Primitive::Plane, pts, params, fixed.is_some())?;
    let (n, cond) = match fixed {
        Some(f) => (normalize_direction(f)?, 0.0),
        None => {
            let (vals, vecs) = eig(&scatter(&columns::<3>(&c)?)?)?;
            let cond = eig_ratio(vals[1], vals[0], params.thresholds.eig_ratio_max)?;
            (normalize_direction(vecs[0])?, cond)
        }
    };
    let map = *c.map();
    let len = c.len();
    let mut r = alloc(len)?;
    for q in c.xyz().as_chunks::<3>().0 {
        r.push(red::dot(q, &n)?);
    }
    let mut g = alloc(4)?;
    g.push(red::sum(&r)?);
    if fixed.is_none() {
        let mut pc: [Vec<f64>; 3] = [alloc(len)?, alloc(len)?, alloc(len)?];
        for (q, &ri) in c.xyz().as_chunks::<3>().0.iter().zip(&r) {
            for k in 0..3 {
                pc[k].push(q[k] - ri * n[k]);
            }
        }
        for col in &pc {
            g.push(red::dot(&r, col)?);
        }
    }
    let mut res = alloc(len)?;
    for &ri in &r {
        res.push(map.inverse_length(ri)?);
    }
    let diag = diagnostics(&g, if fixed.is_some() { 1 } else { 3 }, cond)?;
    finish(Primitive::Plane, &c, FittedFeature::Plane { p: [0.0; 3], n }, res, diag)
}

impl Fit for PlaneLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id(Primitive::Plane)
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        let fixed = params_for(Primitive::Plane, pts, params)?;
        let len = pts.len();
        if fixed.is_some() {
            if len == 0 {
                return Err(FitError::TooFewPoints { n: 0, need: 1 });
            }
        } else if len < 3 {
            return Err(FitError::TooFewPoints { n: len, need: 3 });
        }

        let xyz = pts.xyz();
        let len_f = len as f64;

        // Pass 1: exact BLOCK = 256 binary-tree centroid (zero allocations).
        // Any non-finite sum (or spurious Knuth `t - s` overflow near `f64::MAX`) falls back to
        // `plane_ls_reference` for exact `Centred::new` / `red::mean` semantics.
        let c_pairs = reduce_centroid(xyz, len);
        let (Some(sx), Some(sy), Some(sz)) =
            (finish_pair_opt(c_pairs[0]), finish_pair_opt(c_pairs[1]), finish_pair_opt(c_pairs[2]))
        else {
            return plane_ls_reference(pts, params, fixed);
        };
        let centroid = [sx / len_f, sy / len_f, sz / len_f];

        // Probe scale exponent `exp` so Pass 2 computes exact `q = (x - c) * 2^-exp` directly.
        let Some(exp) = probe_scale_exp(xyz, len, centroid) else {
            return plane_ls_reference(pts, params, fixed);
        };
        let inv_s = pow2(-exp);
        let s = pow2(exp);

        // Single reusable 40 KiB L1-resident scratch tile shared across Pass 2 and Pass 3.
        let mut tile = Tile4::new();

        // Pass 2 + eigensolve + Weyl rank certification.
        let (n_dir, cond) = match fixed {
            Some(f_dir) => {
                let d_pairs = reduce_diag_sq(xyz, len, centroid, inv_s, &mut tile);
                let (Some(sxx), Some(syy), Some(szz)) =
                    (finish_pair_opt(d_pairs[0]), finish_pair_opt(d_pairs[1]), finish_pair_opt(d_pairs[2]))
                else {
                    return plane_ls_reference(pts, params, fixed);
                };
                let tr = (sxx + syy) + szz;
                if !(tr.is_finite() && tr > 0.0) {
                    return plane_ls_reference(pts, params, fixed);
                }
                let rms_scaled = f::sqrt(tr / len_f)?;
                if !(1.0 + 1e-9..=2.0 - 1e-9).contains(&rms_scaled) {
                    return plane_ls_reference(pts, params, fixed);
                }
                (normalize_direction(f_dir)?, 0.0)
            }
            None => {
                let (sc, first_block_max, any_tiny_q) = reduce_scatter(xyz, len, centroid, inv_s, &mut tile);
                // Certify both `tsqr::<3>` scale validity (no `LaError::Subnormal`) and Householder
                // reflector orthogonality (`||R^T R - S||_2 << delta = 1e-10 * l2` for the Weyl
                // rank check below):
                // - `!any_tiny_q` ensures every non-zero `|q_ij| >= Q_TINY_THRESH = 2^-128`, so
                //   every `tsqr` reflector (`H_0`, `H_1`) across all `MAX_DIM = 4096` blocks is
                //   strictly normal (`xnorm_0 >= 2^-128`, `xnorm_1 >= 2^-466 >> f64::MIN_POSITIVE`)
                //   and orthogonal to `O(eps_mach)`, certifying BOTH `||R_k||_F` preservation across
                //   every fold AND `||R^T R - S||_2 << delta`.
                // - For `len <= MAX_DIM`, `rms_scaled >= 1` guarantees `max |q| >= 1/sqrt(3) >>
                //   f64::MIN_POSITIVE`. For `len > MAX_DIM`, `first_block_max >= 4 * MIN_POSITIVE`
                //   (finite) additionally guards all-zero block 0 followed by normal block 1+,
                //   certifying `max |R_0| >= (4 / sqrt(6)) * MIN_POSITIVE > 1.6 * MIN_POSITIVE` and
                //   (with `!any_tiny_q` orthogonality) non-shrinking `||R_k||_F` on all later blocks.
                if any_tiny_q
                    || (len > MAX_DIM && (first_block_max < 4.0 * f64::MIN_POSITIVE || !first_block_max.is_finite()))
                {
                    return plane_ls_reference(pts, params, fixed);
                }
                let (Some(sxx), Some(syy), Some(szz), Some(sxy), Some(sxz), Some(syz)) = (
                    finish_pair_opt(sc[0]),
                    finish_pair_opt(sc[1]),
                    finish_pair_opt(sc[2]),
                    finish_pair_opt(sc[3]),
                    finish_pair_opt(sc[4]),
                    finish_pair_opt(sc[5]),
                ) else {
                    return plane_ls_reference(pts, params, fixed);
                };
                let tr = (sxx + syy) + szz;
                if !(tr.is_finite() && tr > 0.0) {
                    return plane_ls_reference(pts, params, fixed);
                }
                let rms_scaled = f::sqrt(tr / len_f)?;
                if !(1.0 + 1e-9..=2.0 - 1e-9).contains(&rms_scaled) {
                    return plane_ls_reference(pts, params, fixed);
                }
                let s_mat = [[sxx, sxy, sxz], [sxy, syy, syz], [sxz, syz, szz]];
                let Ok((vals, vecs)) = eig(&s_mat) else {
                    return plane_ls_reference(pts, params, fixed);
                };
                // Weyl-certified rank >= 2 check MUST run before `eig_ratio` so `Collinear`
                // retains exact priority over `IllConditioned`.
                let l2 = vals[2];
                let l1 = vals[1];
                let rt = params.thresholds.rank_tol;
                let delta = 1e-10 * l2;
                if !(l2 > 0.0 && l1 - delta > (rt * rt) * (l2 + delta)) {
                    return plane_ls_reference(pts, params, fixed);
                }
                let cond = eig_ratio(vals[1], vals[0], params.thresholds.eig_ratio_max)?;
                (normalize_direction(vecs[0])?, cond)
            }
        };

        // Pass 3: allocate ONLY the returned `res: Vec<f64>` and fuse residuals, gradient, min/max.
        let mut res = alloc(len)?;
        let (diag, mut min_res, mut max_res, g0, any_tiny_r) = if fixed.is_none() {
            let p3 = reduce_res_grad_free(xyz, &mut res, centroid, inv_s, s, n_dir, &mut tile);
            if !(p3.min_res.is_finite() && p3.max_res.is_finite()) {
                return plane_ls_reference(pts, params, fixed);
            }
            let (Some(g0), Some(g1), Some(g2), Some(g3)) = (
                finish_pair_opt(p3.g[0]),
                finish_pair_opt(p3.g[1]),
                finish_pair_opt(p3.g[2]),
                finish_pair_opt(p3.g[3]),
            ) else {
                return plane_ls_reference(pts, params, fixed);
            };
            let diag = diagnostics(&[g0, g1, g2, g3], 3, cond)?;
            (diag, p3.min_res, p3.max_res, g0, p3.any_tiny_r)
        } else {
            let p3 = reduce_res_grad_fixed(xyz, &mut res, centroid, inv_s, s, n_dir, &mut tile);
            if !(p3.min_res.is_finite() && p3.max_res.is_finite()) {
                return plane_ls_reference(pts, params, fixed);
            }
            let Some(g0) = finish_pair_opt(p3.g0) else {
                return plane_ls_reference(pts, params, fixed);
            };
            let diag = diagnostics(&[g0], 1, cond)?;
            (diag, p3.min_res, p3.max_res, g0, p3.any_tiny_r)
        };

        // Resolve exact total-order sign of zero extrema if min or max is ±0.0.
        if max_res == 0.0 {
            max_res = if res.iter().any(|x| x.to_bits() == 0) { 0.0 } else { -0.0 };
        }
        if min_res == 0.0 {
            min_res = if res.iter().any(|x| x.to_bits() == (-0.0_f64).to_bits()) { -0.0 } else { 0.0 };
        }

        // Exact mean of `res`: `red::sum(r * s) == red::sum(r) * s` bit-for-bit whenever no
        // non-zero residual or intermediate hits subnormal/overflow; otherwise exact `red::mean`.
        let mean = if exp == 0 {
            g0 / len_f
        } else if !any_tiny_r && (-200..=200).contains(&exp) {
            (g0 * s) / len_f
        } else {
            red::mean(&res)?
        };

        // Match `Normalisation::inverse([0.0; 3])`: `0.0 * s + c_k = 0.0 + c_k` (turns -0.0 into +0.0).
        let p = [0.0 + centroid[0], 0.0 + centroid[1], 0.0 + centroid[2]];
        let feature = FittedFeature::Plane { p, n: n_dir }.canonical()?;

        // Pass 4: fused single-pass zero-allocation `rms` + `std_dev`.
        let stats = ResidualStats::of_with_summary(&res, mean, min_res, max_res)?;
        Ok(FitResult {
            feature,
            residuals: res,
            stats,
            diagnostics: diag,
            certificate: None,
            algorithm: id(Primitive::Plane),
        })
    }
}

/// The in-plane frame of rule 7: `(p0, e1, e2)`.
pub fn projection_frame(params: &FitParams) -> Result<(V3, V3, V3), FitError> {
    let (p0, n0) = params.projection_plane().unwrap_or(([0.0; 3], [0.0, 0.0, 1.0]));
    let n = normalize_direction(n0)?;
    let mut k = 0usize;
    for j in 1..3 {
        if n[j].abs() < n[k].abs() {
            k = j;
        }
    }
    let mut a = [0.0; 3];
    a[k] = 1.0;
    let nk = n[k];
    let e1 = normalize_direction([a[0] - nk * n[0], a[1] - nk * n[1], a[2] - nk * n[2]])?;
    let cross = [n[1] * e1[2] - n[2] * e1[1], n[2] * e1[0] - n[0] * e1[2], n[0] * e1[1] - n[1] * e1[0]];
    let e2 = unit_direction(cross)?;
    Ok((p0, e1, e2))
}

/// How far the points lie from the projection plane: the smallest and the largest distance in metres,
/// positive on the side of `e1 x e2` of [`projection_frame`]. No fit in the plane sees them, so this is
/// where a plane shows that does not suit the points. Each distance is `red::dot(x - p0, n)` with
/// `n = normalize_direction(n0)`.
pub fn off_plane(pts: &PointsView<'_>, params: &FitParams) -> Result<(f64, f64), FitError> {
    let (p0, n0) = params.projection_plane().unwrap_or(([0.0; 3], [0.0, 0.0, 1.0]));
    let n = normalize_direction(n0)?;
    let mut limits: Option<(f64, f64)> = None;
    for x in pts.xyz().as_chunks::<3>().0 {
        let h = red::dot(&[x[0] - p0[0], x[1] - p0[1], x[2] - p0[2]], &n)?;
        let (lo, hi) = limits.unwrap_or((h, h));
        limits = Some((f::total_min(lo, h)?, f::total_max(hi, h)?));
    }
    limits.ok_or(FitError::TooFewPoints { n: 0, need: 1 })
}

fn flush(x: f64) -> f64 {
    if x.is_subnormal() {
        0.0
    } else {
        x
    }
}

impl Fit for Line2Ls {
    fn algorithm_id(&self) -> AlgorithmId {
        id(Primitive::Line2)
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        let fixed = params_for(Primitive::Line2, pts, params)?;
        let (p0, e1, e2) = projection_frame(params)?;
        let fixed2 = match fixed {
            Some(f) => {
                let f = normalize_direction(f)?;
                let g = [red::dot(&f, &e1)?, red::dot(&f, &e2)?];
                if red::norm2(&g)? <= params.thresholds.rank_tol {
                    return Err(FitError::InvalidParams { field: "constraints.fixed_axis_direction" });
                }
                Some(normalize_direction2(g)?)
            }
            None => None,
        };
        let mut buf = alloc(pts.xyz().len())?;
        for x in pts.xyz().as_chunks::<3>().0 {
            let dx = [x[0] - p0[0], x[1] - p0[1], x[2] - p0[2]];
            buf.push(flush(red::dot(&dx, &e1)?));
            buf.push(flush(red::dot(&dx, &e2)?));
            buf.push(0.0);
        }
        let view = PointsView::new(&buf, None)?;
        let c = centre(Primitive::Line2, &view, params, fixed2.is_some())?;
        let (d, cond): (V2, f64) = match fixed2 {
            Some(d) => (d, 0.0),
            None => {
                let (vals, vecs) = eig(&scatter(&columns::<2>(&c)?)?)?;
                let cond = eig_ratio(vals[1], vals[0], params.thresholds.eig_ratio_max)?;
                (normalize_direction2(vecs[1])?, cond)
            }
        };
        let map = *c.map();
        let (t, w) = line_parts::<2>(&c, &d)?;
        let mut res = alloc(c.len())?;
        for q in c.xyz().as_chunks::<3>().0 {
            res.push(map.inverse_length(d[0] * q[1] - d[1] * q[0])?);
        }
        let grad = line_grad(&t, &w, fixed2.is_none())?;
        let diag = diagnostics(&grad, if fixed2.is_some() { 1 } else { 2 }, cond)?;
        finish(Primitive::Line2, &c, FittedFeature::Line2 { p: [0.0; 2], d }, res, diag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{encode, Constraint, Method};

    fn assert_fit_bit_identical(
        label: &str,
        got: &Result<FitResult, FitError>,
        expected: &Result<FitResult, FitError>,
    ) {
        match (got, expected) {
            (Ok(a), Ok(b)) => {
                assert_eq!(a.algorithm, b.algorithm, "{label}: algorithm");
                match (&a.feature, &b.feature) {
                    (FittedFeature::Plane { p: pa, n: na }, FittedFeature::Plane { p: pb, n: nb }) => {
                        for k in 0..3 {
                            assert_eq!(pa[k].to_bits(), pb[k].to_bits(), "{label}: p[{k}]");
                            assert_eq!(na[k].to_bits(), nb[k].to_bits(), "{label}: n[{k}]");
                        }
                    }
                    _ => assert_eq!(a.feature, b.feature, "{label}: feature kind"),
                }
                assert_eq!(a.residuals.len(), b.residuals.len(), "{label}: residuals len");
                for (i, (&ra, &rb)) in a.residuals.iter().zip(&b.residuals).enumerate() {
                    assert_eq!(ra.to_bits(), rb.to_bits(), "{label}: residual[{i}] ({ra} vs {rb})");
                }
                assert_eq!(a.stats.n, b.stats.n, "{label}: stats.n");
                assert_eq!(a.stats.rms.to_bits(), b.stats.rms.to_bits(), "{label}: stats.rms");
                assert_eq!(a.stats.max.to_bits(), b.stats.max.to_bits(), "{label}: stats.max");
                assert_eq!(a.stats.min.to_bits(), b.stats.min.to_bits(), "{label}: stats.min");
                assert_eq!(a.stats.mean.to_bits(), b.stats.mean.to_bits(), "{label}: stats.mean");
                assert_eq!(a.stats.std_dev.to_bits(), b.stats.std_dev.to_bits(), "{label}: stats.std_dev");
                assert_eq!(a.diagnostics.grad_norm.to_bits(), b.diagnostics.grad_norm.to_bits(), "{label}: grad_norm");
                assert_eq!(a.diagnostics.rank, b.diagnostics.rank, "{label}: rank");
                assert_eq!(a.diagnostics.cond.to_bits(), b.diagnostics.cond.to_bits(), "{label}: cond");
                assert_eq!(a.diagnostics.iterations, b.diagnostics.iterations, "{label}: iterations");
                assert_eq!(a.diagnostics.stop, b.diagnostics.stop, "{label}: stop");
                assert_eq!(encode(a), encode(b), "{label}: canonical encode bytes");
            }
            (Err(ea), Err(eb)) => assert_eq!(ea, eb, "{label}: error mismatch"),
            _ => assert_eq!(got.is_ok(), expected.is_ok(), "{label}: got={got:?}, expected={expected:?}"),
        }
    }

    fn synth_plane(n: usize, seed: u64, origin: V3, span: f64, noise: f64) -> Vec<f64> {
        let u = [0.6, 0.8, 0.0];
        let v = [-0.48, 0.36, 0.8];
        let w = [0.64, -0.48, 0.6];
        let mut st = seed;
        let mut next_s = || {
            st = st.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = st;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            2.0 * ((z >> 11) as f64 * (1.0 / ((1u64 << 53) as f64))) - 1.0
        };
        let mut xyz = Vec::with_capacity(3 * n);
        for _ in 0..n {
            let su = next_s() * span;
            let sv = next_s() * span;
            let sw = next_s() * noise;
            xyz.push(origin[0] + su * u[0] + sv * v[0] + sw * w[0]);
            xyz.push(origin[1] + su * u[1] + sv * v[1] + sw * w[1]);
            xyz.push(origin[2] + su * u[2] + sv * v[2] + sw * w[2]);
        }
        xyz
    }

    fn check_plane_case(label: &str, xyz: &[f64], params: &FitParams) {
        if let Ok(pts) = PointsView::new(xyz, None) {
            let fixed = params_for(Primitive::Plane, &pts, params).ok().flatten();
            let got = PlaneLs.fit(&pts, params, None);
            let expected = plane_ls_reference(&pts, params, fixed);
            assert_fit_bit_identical(label, &got, &expected);
        }
    }

    #[test]
    fn plane_ls_fast_matches_reference_across_block_boundaries() {
        let params = FitParams::new(Method::LeastSquares);
        for &n in &[3usize, 4, 255, 256, 257, 511, 512, 513, 767, 768, 769, 1023, 1024, 1025, 2500] {
            // Exact tilted plane (exercises Sterbenz fast path).
            let exact = synth_plane(n, 0x1000 + n as u64, [0.042, -0.017, 0.115], 0.25, 0.0);
            check_plane_case(&format!("exact_n={n}"), &exact, &params);
            // Noisy thick cloud (exercises `bad_sterbenz` exact fallback).
            let noisy = synth_plane(n, 0x2000 + n as u64, [-1.5, 2.25, 0.75], 0.5, 0.05);
            check_plane_case(&format!("noisy_n={n}"), &noisy, &params);
        }
    }

    #[test]
    fn plane_ls_fast_matches_reference_on_extremes_fixed_normal_and_errors() {
        let params = FitParams::new(Method::LeastSquares);

        // Far-from-origin (+1 km).
        let far = synth_plane(1100, 77, [1_000.0, -2_500.0, 500.0], 0.05, 1e-6);
        check_plane_case("far_origin", &far, &params);

        // Axis-aligned exact z = 0 plane (signed zeros in residuals & extrema).
        let mut z0 = Vec::with_capacity(3 * 1050);
        for i in 0..1050 {
            let t = i as f64;
            z0.push(t * 0.001 - 0.5);
            z0.push(((i * 37) % 101) as f64 * 0.01 - 0.5);
            z0.push(if i % 2 == 0 { -0.0 } else { 0.0 });
        }
        check_plane_case("axis_aligned_z0", &z0, &params);

        // Tiny and huge scales, plus subnormal residual noise.
        let tiny = synth_plane(1050, 81, [0.0, 0.0, 0.0], 1e-200, 1e-205);
        check_plane_case("tiny_scale", &tiny, &params);
        let huge = synth_plane(1050, 83, [0.0, 0.0, 0.0], 1e200, 1e195);
        check_plane_case("huge_scale", &huge, &params);
        let sub_r = synth_plane(1050, 85, [0.0, 0.0, 0.0], 1.0, 1e-310);
        check_plane_case("subnormal_residual", &sub_r, &params);

        // Fixed-normal mode across block counts including n = 1 and n = 2.
        let mut fixed_params = FitParams::new(Method::LeastSquares);
        fixed_params.constraints.push(Constraint::FixedAxisDirection([0.64, -0.48, 0.6]));
        for &n in &[1usize, 2, 255, 256, 1024, 1025] {
            let pts = synth_plane(n, 0x3000 + n as u64, [0.1, -0.2, 0.3], 0.3, 1e-4);
            check_plane_case(&format!("fixed_n={n}"), &pts, &fixed_params);
        }

        // Degenerate error precedence: collinear must remain Collinear, duplicates DuplicatePoints.
        let mut collin = Vec::with_capacity(3 * 1050);
        for i in 0..1050 {
            let t = i as f64 * 1e-3;
            collin.push(t);
            collin.push(2.0 * t);
            collin.push(-3.0 * t);
        }
        check_plane_case("collinear_1050", &collin, &params);

        let dups = vec![1.25_f64; 3 * 1050];
        check_plane_case("duplicate_1050", &dups, &params);

        // Extreme cancellative coordinates near f64::MAX (exercises Knuth overflow fallback).
        let huge_cancel = vec![f64::MAX, 0.0, 0.0, -1.0e308, 1.0, 0.0, 0.0, -1.0, 0.0, 1.0, 1.0, 0.0];
        check_plane_case("huge_cancellative", &huge_cancel, &params);
    }

    fn check_plane_case_expect_err(label: &str, xyz: &[f64], params: &FitParams, expected_err: &FitError) {
        let pts_res = PointsView::new(xyz, None);
        assert!(pts_res.is_ok(), "{label}: PointsView::new failed: {pts_res:?}");
        check_plane_case(label, xyz, params);
        if let Ok(pts) = pts_res {
            let got = PlaneLs.fit(&pts, params, None);
            assert_eq!(got.as_ref().err(), Some(expected_err), "{label}: expected exact error");
        }
    }

    #[test]
    fn plane_ls_fast_matches_reference_on_norm2_overflow_boundary() {
        let free = FitParams::new(Method::LeastSquares);
        let mut fixed_z = FitParams::new(Method::LeastSquares);
        fixed_z.constraints.push(Constraint::FixedAxisDirection([0.0, 0.0, 1.0]));
        let norm2_inf = FitError::Num(NumError::Infinite { op: "red.norm2", index: None });

        // Exact minimum n = 5 planar reproducer (`a = 1.5 * 2^1022`): `rms < 2^1023` while
        // `red::norm2(&d) = sqrt(18) * 2^1022 > f64::MAX` in `Centred::new`.
        let s = f64::from_bits(((1023 + 1022) as u64) << 52);
        let a = 1.5 * s;
        let pts5 = [a, a, 0.0, -a, -a, 0.0, -a, a, 0.0, a, -a, 0.0, 0.0, 0.0, 0.0];
        check_plane_case_expect_err("norm2_overflow_n5_free", &pts5, &free, &norm2_inf);
        check_plane_case_expect_err("norm2_overflow_n5_fixed", &pts5, &fixed_z, &norm2_inf);

        // n = 8 planar (`5e307`, free & fixed) and isotropic alternating (must report `Infinite`,
        // not `IllConditioned`).
        let v = 5.0e307;
        let pts8_planar =
            [v, v, 0.0, -v, -v, 0.0, -v, v, 0.0, v, -v, 0.0, v, v, 0.0, -v, -v, 0.0, -v, v, 0.0, v, -v, 0.0];
        check_plane_case_expect_err("norm2_overflow_n8_planar_free", &pts8_planar, &free, &norm2_inf);
        check_plane_case_expect_err("norm2_overflow_n8_planar_fixed", &pts8_planar, &fixed_z, &norm2_inf);

        let pts8_iso = [v, v, v, -v, -v, -v, v, v, -v, -v, -v, v, v, -v, v, -v, v, -v, -v, v, v, v, -v, -v];
        check_plane_case_expect_err("norm2_overflow_n8_iso_free", &pts8_iso, &free, &norm2_inf);

        // n = 1024 planar (`5e306`, 4-block fast-path size, free & fixed).
        let u = 5.0e306;
        let mut pts1024 = Vec::with_capacity(3 * 1024);
        for _ in 0..256 {
            pts1024.extend_from_slice(&[u, u, 0.0, -u, -u, 0.0, -u, u, 0.0, u, -u, 0.0]);
        }
        check_plane_case_expect_err("norm2_overflow_n1024_free", &pts1024, &free, &norm2_inf);
        check_plane_case_expect_err("norm2_overflow_n1024_fixed", &pts1024, &fixed_z, &norm2_inf);
    }

    #[test]
    fn plane_ls_fast_matches_reference_on_tsqr_subnormal_blocks() {
        assert_eq!(MAX_DIM % (4 * BLOCK), 0);
        let free = FitParams::new(Method::LeastSquares);
        let subnormal_err = FitError::Num(NumError::Domain { op: "la.qr", detail: "subnormal_input" });

        // n = 4352 (`s = 32`): valid `PointsView` with zero subnormal inputs, yet `q[4095].z =
        // f64::MIN_POSITIVE / 32` is subnormal in `tsqr` block 0 (`0..4096`).
        let mut pts4352 = vec![0.0_f64; 3 * 4096];
        pts4352[3 * 4095 + 2] = f64::MIN_POSITIVE;
        for q in 0..64 {
            let z0 = if q == 0 { -f64::MIN_POSITIVE } else { 0.0 };
            pts4352.extend_from_slice(&[100.0, 100.0, z0, -100.0, -100.0, 0.0, -100.0, 100.0, 0.0, 100.0, -100.0, 0.0]);
        }
        check_plane_case_expect_err("tsqr_subnormal_n4352_s32", &pts4352, &free, &subnormal_err);

        // n = 5120 (`s = 2`): `q[4095].z = f64::MIN_POSITIVE / 2` is subnormal in `tsqr` block 0.
        let mut pts5120 = vec![0.0_f64; 3 * 4096];
        pts5120[3 * 4095 + 2] = f64::MIN_POSITIVE;
        for q in 0..256 {
            let z0 = if q == 0 { -f64::MIN_POSITIVE } else { 0.0 };
            pts5120.extend_from_slice(&[5.0, 5.0, z0, -5.0, -5.0, 0.0, -5.0, 5.0, 0.0, 5.0, -5.0, 0.0]);
        }
        check_plane_case_expect_err("tsqr_subnormal_n5120_s2", &pts5120, &free, &subnormal_err);

        // n = 9213 (`s = 2`): all-zero `tsqr` block 0 (`first_block_max == 0.0`) followed by a
        // subnormal-max `tsqr` block 1 (`4096..8189`), then normal plane points (`8189..9213`).
        let mut pts9213 = vec![0.0_f64; 3 * 8189];
        pts9213[3 * 8188 + 2] = f64::MIN_POSITIVE;
        for q in 0..256 {
            let z0 = if q == 0 { -f64::MIN_POSITIVE } else { 0.0 };
            pts9213.extend_from_slice(&[5.0, 5.0, z0, -5.0, -5.0, 0.0, -5.0, 5.0, 0.0, 5.0, -5.0, 0.0]);
        }
        check_plane_case_expect_err("tsqr_subnormal_zero_block0_n9213_s2", &pts9213, &free, &subnormal_err);
    }

    #[test]
    fn plane_ls_fast_matches_reference_on_nonorth_qr_3a_minimal_n4() {
        let mp = f64::MIN_POSITIVE;
        let mp_p1 = f64::from_bits(mp.to_bits() + 1);
        let mp_p2 = f64::from_bits(mp.to_bits() + 2);

        let mut p_rt05 = FitParams::new(Method::LeastSquares);
        p_rt05.thresholds.rank_tol = 0.5;
        let mut p_rt1e4 = FitParams::new(Method::LeastSquares);
        p_rt1e4.thresholds.rank_tol = 1e-4;

        // Reproducer 3A: minimal n = 4, exp = 0 (s = 1.0), zero subnormal input coordinates.
        // Centring produces q_x = [0, +2^-1074, -2^-1074, 0], making H_0 non-orthogonal (3.25x
        // energy inflation on col 1) so `tsqr` reports `Collinear` while scatter eigenvalues pass.
        let pts_3a_05 = [mp_p1, 1.2, 1.2, mp_p2, -1.2, 0.0, mp, 1.2, -1.2, mp_p1, -1.2, 0.0];
        let pts_3a_1e4 = [mp_p1, 1.5, 0.00025, mp_p2, -1.5, 0.0, mp, 1.5, -0.00025, mp_p1, -1.5, 0.0];
        for (label, pts, params) in [
            ("nonorth_qr_3a_n4_exp0_rt05", &pts_3a_05[..], &p_rt05),
            ("nonorth_qr_3a_n4_exp0_rt1e4", &pts_3a_1e4[..], &p_rt1e4),
        ] {
            let view = PointsView::new(pts, None);
            assert!(view.is_ok(), "{label}: PointsView::new failed: {view:?}");
            check_plane_case(label, pts, params);
            if let Ok(v) = view {
                let got = PlaneLs.fit(&v, params, None);
                assert!(matches!(got, Err(FitError::Collinear { n: 4, rank: 1, .. })), "{label}: got={got:?}");
            }
        }
    }

    #[test]
    fn plane_ls_fast_matches_reference_on_nonorth_qr_3b_all3_o1_n7() {
        let mp = f64::MIN_POSITIVE;
        let s52 = pow2(52);
        let root_6_8 = f::sqrt(6.0 / 8.0);
        assert!(root_6_8.is_ok(), "sqrt(6/8) must succeed");
        let r68 = root_6_8.unwrap_or(0.0);
        let b = 1.358_f64;

        let mut p_rt05 = FitParams::new(Method::LeastSquares);
        p_rt05.thresholds.rank_tol = 0.5;
        let mut p_rt1e4 = FitParams::new(Method::LeastSquares);
        p_rt1e4.thresholds.rank_tol = 1e-4;

        // Reproducer 3B: n = 7, exp = 52, all 3 columns O(1) (`sxx, syy, szz` all O(1)); exact
        // dyadic H_0 leaves a subnormal residual in col 1 so H_1 becomes non-orthogonal.
        for (label, ratio, params) in [
            ("nonorth_qr_3b_all3_o1_n7_rt05", 0.65_f64, &p_rt05),
            ("nonorth_qr_3b_all3_o1_n7_rt1e4", 1.25e-4_f64, &p_rt1e4),
        ] {
            let a = ratio * r68 * b;
            let (xa, zb) = (a * s52, b * s52);
            let pts_3b =
                [0.0, 0.0, 0.0, xa, xa, zb, -xa, -xa, zb, xa, xa, -zb, -xa, -xa, -zb, 0.0, mp, -zb, 0.0, -mp, zb];
            let view = PointsView::new(&pts_3b, None);
            assert!(view.is_ok(), "{label}: PointsView::new failed: {view:?}");
            check_plane_case(label, &pts_3b, params);
            if let Ok(v) = view {
                let got = PlaneLs.fit(&v, params, None);
                assert!(matches!(got, Err(FitError::Collinear { n: 7, rank: 1, .. })), "{label}: got={got:?}");
            }
        }
    }

    #[test]
    fn plane_ls_fast_matches_reference_on_nonorth_qr_3c_full3d_n8192() {
        let mp = f64::MIN_POSITIVE;
        let s52 = pow2(52);
        let mut p_rt05 = FitParams::new(Method::LeastSquares);
        p_rt05.thresholds.rank_tol = 0.5;

        // Reproducer 3C: n = 8192, exp = 52, full-3D l0 = O(1) cloud where Block 0 has normal
        // `first_block_max = 75.0 >> 4 * MIN_POSITIVE` plus subnormal q_x = ±2^-1074 at indices
        // 1..3 (zero at index 0 so `probe_scale_exp` selects `exp = 52`), and Block 1 has full-3D
        // orthogonal scatter:
        // - 4A (`x_bg = 0.65`): unguarded fast path returned `Ok(Plane)` vs reference `Collinear`.
        // - 4B (`x_bg = 1.32`): unguarded fast path returned `Err(IllConditioned)` vs `Collinear`.
        for (label, x_bg) in [
            ("nonorth_qr_3c_4a_full3d_n8192_ok_vs_collinear", 0.65_f64),
            ("nonorth_qr_3c_4b_full3d_n8192_illcond_vs_collinear", 1.32_f64),
        ] {
            let mut pts_3c = vec![0.0_f64; 3 * 8192];
            let y0 = 75.0 * s52;
            pts_3c[3] = mp;
            pts_3c[4] = -y0;
            pts_3c[6] = -mp;
            pts_3c[7] = y0;
            let (xs, ys, zs) = (x_bg * s52, 0.7 * s52, 1.35 * s52);
            let mut idx = 4096usize;
            for _ in 0..512 {
                for &sx in &[xs, -xs] {
                    for &sy in &[ys, -ys] {
                        for &sz in &[zs, -zs] {
                            let off = 3 * idx;
                            pts_3c[off] = sx;
                            pts_3c[off + 1] = sy;
                            pts_3c[off + 2] = sz;
                            idx += 1;
                        }
                    }
                }
            }
            let view = PointsView::new(&pts_3c, None);
            assert!(view.is_ok(), "{label}: PointsView::new failed: {view:?}");
            check_plane_case(label, &pts_3c, &p_rt05);
            if let Ok(v) = view {
                let got = PlaneLs.fit(&v, &p_rt05, None);
                assert!(matches!(got, Err(FitError::Collinear { n: 8192, rank: 1, .. })), "{label}: got={got:?}");
            }
        }
    }

    #[test]
    fn plane_ls_any_tiny_q_preserves_exact_zero_fast_path_and_catches_tail() {
        let just_below = f64::from_bits(Q_TINY_THRESH.to_bits() - 1);
        assert!(!is_tiny_q(0.0));
        assert!(!is_tiny_q(-0.0));
        assert!(!is_tiny_q(Q_TINY_THRESH));
        assert!(!is_tiny_q(-Q_TINY_THRESH));
        assert!(!is_tiny_q(f64::INFINITY));
        assert!(!is_tiny_q(f64::NEG_INFINITY));
        assert!(!is_tiny_q(f64::NAN));
        assert!(is_tiny_q(f64::from_bits(1)));
        assert!(is_tiny_q(-f64::from_bits(1)));
        assert!(is_tiny_q(f64::MIN_POSITIVE));
        assert!(is_tiny_q(-f64::MIN_POSITIVE));
        assert!(is_tiny_q(just_below));
        assert!(is_tiny_q(-just_below));

        // Exact-zero flat plane (`z = ±0.0`) must keep `any_tiny_q == false` across both
        // `block_scatter_1` (`n = 16`) and `block_scatter_4` + `block_scatter_1` (`n = 1050`),
        // staying on the fast path with bit-exact parity.
        let params = FitParams::new(Method::LeastSquares);
        let mut tile = Tile4::new();
        for &n in &[16usize, 1050] {
            let mut z0 = Vec::with_capacity(3 * n);
            for i in 0..n {
                let t = i as f64;
                z0.push(t * 0.001 - 0.5);
                z0.push(((i * 37) % 101) as f64 * 0.01 - 0.5);
                z0.push(if i % 2 == 0 { -0.0 } else { 0.0 });
            }
            let c_pairs = reduce_centroid(&z0, n);
            let cx = finish_pair_opt(c_pairs[0]).unwrap_or(0.0) / (n as f64);
            let cy = finish_pair_opt(c_pairs[1]).unwrap_or(0.0) / (n as f64);
            let cz = finish_pair_opt(c_pairs[2]).unwrap_or(0.0) / (n as f64);
            let centroid = [cx, cy, cz];
            let scale_e = probe_scale_exp(&z0, n, centroid);
            assert!(scale_e.is_some(), "flat_z0_n={n}: expected fast-path scale exponent");
            let inv_s = pow2(-scale_e.unwrap_or(0));
            let (_, _, any_tiny_q) = reduce_scatter(&z0, n, centroid, inv_s, &mut tile);
            assert!(!any_tiny_q, "flat_z0_n={n}: exact z = ±0.0 must not trigger any_tiny_q");
            check_plane_case(&format!("flat_z0_fast_path_n={n}"), &z0, &params);
        }

        // Tail-block tiny coordinate at index 1024 (after a normal 1024-point 4-block tile) must
        // be caught by `block_scatter_1`.
        let mut tail_pts = Vec::with_capacity(3 * 1025);
        for i in 0..1024 {
            let sx = if i % 2 == 0 { 1.0 } else { -1.0 };
            let sy = if (i / 2) % 2 == 0 { 1.0 } else { -1.0 };
            tail_pts.extend_from_slice(&[sx, sy, 0.0]);
        }
        tail_pts.extend_from_slice(&[0.0, 0.0, just_below]);
        let (_, _, tail_tiny) = reduce_scatter(&tail_pts, 1025, [0.0, 0.0, 0.0], 1.0, &mut tile);
        assert!(tail_tiny, "tail point in block_scatter_1 must trigger any_tiny_q");
    }

    #[test]
    fn dot4_tr_fast_and_flush_res_tiny_r_bit_exact_parity() {
        // Construct a 4-block tile whose products grow past `(CHUNK + 1) * m_ab`, reverse sign
        // to cross back below `thresh`, and cross back into negative `FastTwoSum` territory.
        let mut a = [[0.0_f64; 4]; BLOCK];
        let mut b = [[0.0_f64; 4]; BLOCK];
        for k in 0..BLOCK {
            for lane in 0..4 {
                let phase = if k < 64 {
                    1.0
                } else if k < 160 {
                    -1.0
                } else {
                    1.0
                };
                let scale = 1.0 + ((k * 17 + lane * 31) % 29) as f64 * 0.03125;
                let sign_a = if (k + lane) % 3 == 0 { -1.0 } else { 1.0 };
                a[k][lane] = sign_a * scale;
                b[k][lane] = sign_a * phase * (1.0 + ((k * 13 + lane * 7) % 19) as f64 * 0.0625);
            }
        }
        let m_ab = max_abs_tr(&a) * max_abs_tr(&b);
        let fast = dot4_tr_fast(&a, &b, m_ab);
        let inf_guard = dot4_tr_fast(&a, &b, f64::INFINITY);
        for lane in 0..4 {
            let mut s = a[0][lane] * b[0][lane];
            let mut c = 0.0_f64;
            for k in 1..BLOCK {
                knuth_step(&mut s, &mut c, a[k][lane] * b[k][lane]);
            }
            assert_eq!(fast[lane].s.to_bits(), s.to_bits(), "lane={lane} s mismatch");
            assert_eq!(fast[lane].c.to_bits(), c.to_bits(), "lane={lane} c mismatch");
            assert_eq!(inf_guard[lane].s.to_bits(), s.to_bits(), "lane={lane} inf_guard s mismatch");
            assert_eq!(inf_guard[lane].c.to_bits(), c.to_bits(), "lane={lane} inf_guard c mismatch");
        }

        // Verify `flush_res_g0_4` catches a single tiny non-zero residual (`< R_TINY_THRESH`)
        // while staying false on exact zeros, and matches `plane_ls_reference` bit-for-bit.
        let mut tile = Tile4::new();
        tile.r[123][2] = f64::from_bits(R_TINY_THRESH.to_bits() - 1);
        let mut out = Vec::with_capacity(4 * BLOCK);
        let (_, _, _, tiny) = flush_res_g0_4(&mut tile, &mut out, 1.0);
        assert!(tiny, "non-zero residual below R_TINY_THRESH must trigger has_tiny_r_tile");

        let mut zero_tile = Tile4::new();
        zero_tile.r[0][0] = -0.0;
        let mut out_zero = Vec::with_capacity(4 * BLOCK);
        let (_, _, _, tiny_zero) = flush_res_g0_4(&mut zero_tile, &mut out_zero, 1.0);
        assert!(!tiny_zero, "exact ±0.0 residuals must not trigger has_tiny_r_tile");

        // End-to-end tilted plane with tiny residual scale (matches `plane_ls_reference` bit-for-bit).
        let params = FitParams::new(Method::LeastSquares);
        let tiny_res = synth_plane(2048, 0xCAFE_0001, [0.042, -0.017, 0.115], 0.25, 1e-220);
        check_plane_case("tiny_res_2048", &tiny_res, &params);
        let thick_noisy = synth_plane(2048, 0xCAFE_0002, [-0.5, 0.25, 0.75], 0.5, 0.08);
        check_plane_case("thick_noisy_2048", &thick_noisy, &params);
    }
}
