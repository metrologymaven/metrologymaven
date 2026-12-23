//! Initial estimates for axial primitives. Spec node `KRN.LSQ.INIT`.
//!
//! [`cylinder_start`], [`cone_start`] and [`torus_start`] turn a point set into an
//! [`AxialStart`]: a reference frame on the start axis and the seeded multi-start
//! specification ([`StartSpec`] of `KRN.SOLV.MSTART`) that the axial least-squares fits
//! (`KRN.LSQ.AXIS`) run, so every axial fit starts the same way on every host (D0).
//!
//! # Pinned procedure
//!
//! 1. **Checks.** [`check_points`] with [`Thresholds::default`] for the primitive: too few
//!    points is [`FitError::TooFewPoints`] (cylinder 5, cone 6, torus 7), collinear or
//!    coplanar data is [`FitError::Collinear`] / [`FitError::Coplanar`]. Everything below
//!    runs on the centred, scaled data `q_i` of [`Centred`] (RMS distance in `[1, 2)`).
//! 2. **Candidate directions** (cylinder and cone), in this order:
//!    - when the view has unit normals, the right singular vector of the `n x 3` normal matrix
//!      with the smallest singular value (the smallest-eigenvalue eigenvector of the normals'
//!      scatter, by the blocked QR and Jacobi rules of `contract::data_shape`);
//!    - the three principal axes of the centred data ([`data_shape`], descending singular
//!      values);
//!    - the 13 lattice directions [`LATTICE`] (a `3 x 3 x 3` lattice up to sign), normalised.
//! 3. **Basis of a direction** `d` (unit): `k` = the coordinate axis with the smallest `|d_k|`
//!    (ties to the lower index); `e1 = unit(d x E_k)`, `e2 = d x e1` (component formulas, no
//!    FMA).
//! 4. **Algebraic circle** (Kasa) of the projections `u_i = red::dot(q_i, e1)`,
//!    `v_i = red::dot(q_i, e2)`: the blocked QR fold of rows
//!    `[u_i, v_i, 1, -(u_i u_i + v_i v_i)]` gives a `4 x 4` factor `R`; `(D, E, F)` =
//!    `fid_num::la::lstsq` of its leading `3 x 3` block and the first three entries of its last
//!    column (`rel_tol = DEFAULT_RANK_TOL`); the algebraic residual is `|R_33|` (the norm of the
//!    least-squares residual); centre `(-D / 2, -E / 2)`, `r^2 = (D^2 + E^2) / 4 - F`. A
//!    candidate whose solve is rank deficient, or whose `r^2` is not positive and finite, is
//!    degenerate (`residual = None`).
//! 5. **Primary** (cylinder): the non-degenerate candidates are ranked by residual in total
//!    order (a stable sort, so ties keep the candidate order). No non-degenerate candidate is
//!    [`FitError::IllConditioned`] `{ cond: None }`. Each of the [`REFINED`] best-ranked is
//!    refined by a pinned pattern search on the same residual (see `refine`): steps
//!    [`REFINE_STEPS`], at most [`REFINE_MOVES`] moves each. The lowest refined residual wins
//!    (total order, ties to the better-ranked candidate); `selected` is the index of the
//!    candidate it was refined from. The 16 fixed candidates alone can be 15 degrees off when
//!    the principal axes are mixed (a cylinder whose length is near `sqrt(6)` radii), and
//!    refining only the best one can converge about 90 degrees off: on a half cylinder of
//!    length near 1.066 radii (where `L^2 / 12` equals the transverse variance of a half
//!    circle) the best fixed candidate can lie in the basin of a perpendicular direction.
//! 6. **Cone**: the candidates of step 2 are scored, ranked and refined as in steps 4 and 5
//!    but with the algebraic cone of `cone_circle` (a circle whose radius varies linearly with
//!    the axial coordinate) instead of the circle, which a cone's projections do not fit at
//!    its true axis; that gives the axis and the centre `P`. Then, per point
//!    `t_i = red::dot(q_i - P, d)`
//!    and `rho_i = red::norm2(q_i - P - t_i d)`; a line `rho = r_ref + s t` by the blocked QR of
//!    rows `[1, t_i, rho_i]` and `lstsq` of the leading `2 x 2` block. If `s < 0` the axis is
//!    reversed (`d -> -d`, `e2 -> -e2`, `s -> -s`), so `d` points from the apex into the cone.
//!    `half_angle = f::atan(s)`; the apex is `P - (r_ref / s) d` (none when `s == 0`). `r_ref`
//!    not positive is [`FitError::IllConditioned`] `{ cond: None }`.
//! 7. **Torus**: candidates are the principal axes, the plane-fit normal (smallest singular
//!    value) first, then the other two, then the [`LATTICE`] directions. Each is scored by a
//!    fixed-axis torus fit (see `tube`: Gauss-Newton on the algebraic tube residuals from
//!    [`TORUS_START_SCALES`] starts on both sides of the data); the candidates are ranked and
//!    the [`REFINED`] best refined and selected as in step 5 on that score. Centre, major radius
//!    `R`, the tube-centre plane height `h0` and `r = f::sqrt(s)` come from the fixed-axis fit
//!    at the final axis. The plane
//!    fit alone is about 30 degrees off on a fat quarter torus, and the algebraic circle of a
//!    thick partial annulus is far from the tube-centre circle, which is why the score is a fit.
//! 8. **Anchor.** The frame point is the circle centre `P = u_c e1 + v_c e2` in the plane
//!    through the centroid, the foot of the perpendicular from the centroid onto the axis (the
//!    axis point at the data's mid-height; for the torus lifted by `h0` to the tube-centre
//!    plane), mapped back to SI metres; directions are unchanged
//!    by the map; lengths are multiplied by the power-of-two scale (exact).
//! 9. **Start specification.** Parameters relative to the frame (see [`AxisFrame::line`]):
//!    cylinder `[a, b, u, v, r]`, cone `[a, b, u, v, r_ref, half_angle]`, torus
//!    `[a, b, u, v, R, r]`; the axis is `unit(d + a e1 + b e2)` through `point + u e1 + v e2`.
//!    The primary has `a = b = u = v = 0`. Half widths: `a, b`: `f::tan(pi / 12)` (15 degrees
//!    [unverified]); `u, v`: `0.1 * rms` with `rms` the RMS distance of the points to the start
//!    axis in metres (10 % [unverified]); every other parameter 0. Count [`DEFAULT_COUNT`],
//!    the caller's seed, stream [`STREAM_CYLINDER`] / [`STREAM_CONE`] / [`STREAM_TORUS`].
//!    Agreement tolerances [unverified]: `1e-6` for `a`, `b` and `half_angle`, `1e-6 * rms`
//!    for every length.
//!
//! # Determinism
//!
//! Every sum, dot product and norm is a `fid_num::red` reduction; square roots, tangents and
//! arctangents go through `fid_num::f`; every minimum is a total-order comparison; no FMA, no
//! hash containers, fixed-order loops bounded by the point count. The result is bit-identical
//! on x86-64, ARM64 and wasm32 (D0). Nothing panics.

use core::cmp::Ordering;

use fid_num::la::{lstsq, sym_eig, Mat};
use fid_num::rng::{Address, Cursor};
use fid_num::{f, red, NumError};
use fid_solv::mstart::StartSpec;

use crate::contract::{
    check, check_points, data_shape, normalize_direction, pow2, probe_scale_exp, reduce_centroid_opt, shape_of_rows,
    tsqr, unit_direction, Centred, DataShape, Degeneracy, FitError, Normalisation, PointsView, Primitive, Thresholds,
    DEFAULT_RANK_TOL, TWO_PI, V3,
};

const OP: &str = "fit.init";

/// Fixed block size for deterministic pairwise moment reduction.
const MOMENT_BLOCK: usize = red::BLOCK;

/// Default start count, the primary included (REQ-KRN.LSQ.INIT-005).
pub const DEFAULT_COUNT: u32 = 8;

/// `fid_num::rng` stream of the cylinder starts.
pub const STREAM_CYLINDER: u64 = 1;
/// `fid_num::rng` stream of the cone starts.
pub const STREAM_CONE: u64 = 2;
/// `fid_num::rng` stream of the torus starts.
pub const STREAM_TORUS: u64 = 3;

/// Relative half width of the position box: 10 % of the RMS radius [unverified].
pub const POSITION_BOX: f64 = 0.1;

/// Steps of the primary refinement (tangent offsets, about 8, 4, 2, 1, 0.5, 0.25, 0.12 and
/// 0.06 degrees: `2^-3` to `2^-10`).
pub const REFINE_STEPS: [f64; 8] = [0.125, 0.0625, 0.03125, 0.015625, 0.0078125, 0.00390625, 0.001953125, 0.0009765625];

/// Largest major radius of a torus candidate in the centred units (RMS distance in `[1, 2)`):
/// a larger circle is treated as degenerate (the tube is then nearly straight and the score no
/// longer locates the axis).
pub const TORUS_MAX_MAJOR: f64 = 8.0;

/// Start scales of the fixed-axis torus fit (multiples of the algebraic circle's radius).
pub const TORUS_START_SCALES: [f64; 3] = [1.0, 2.0, 4.0];

/// Relative decrease of `red::norm2(f)` at or below which the fixed-axis torus fit stops.
pub const TORUS_GN_RTOL: f64 = 1e-6;

/// Candidates refined (the lowest-scoring ones), for every primitive (REQ-001, -003, -004).
pub const REFINED: usize = 3;

/// Torus candidates refined: [`REFINED`] (kept for callers of the first version).
pub const TORUS_REFINED: usize = REFINED;

/// Gauss-Newton steps of the fixed-axis torus fit that scores a torus axis candidate.
pub const TORUS_GN_STEPS: usize = 30;

/// Moves per refinement step, at most.
pub const REFINE_MOVES: usize = 16;

/// Relative agreement tolerance of every start parameter [unverified].
pub const AGREEMENT_TOL: f64 = 1e-6;

/// The 13 fixed hemisphere directions (a `3 x 3 x 3` lattice up to sign, first nonzero
/// component positive), unnormalised, in this pinned order.
pub const LATTICE: [[f64; 3]; 13] = [
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, 1.0, -1.0],
    [1.0, 1.0, 1.0],
    [1.0, 1.0, -1.0],
    [1.0, -1.0, 1.0],
    [1.0, -1.0, -1.0],
];

/// Pre-normalised [`LATTICE`] directions, bit-identical to `unit_direction(LATTICE[k])`.
const fn lattice_unit_table() -> [V3; 13] {
    const SQRT2: f64 = core::f64::consts::SQRT_2;
    const SQRT3: f64 = 1.732_050_807_568_877_2;
    let mut out = [[0.0; 3]; 13];
    let mut i = 0;
    while i < 13 {
        let v = LATTICE[i];
        let n2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
        let denom = if n2 == 1.0 {
            1.0
        } else if n2 == 2.0 {
            SQRT2
        } else {
            SQRT3
        };
        out[i] = [v[0] / denom, v[1] / denom, v[2] / denom];
        i += 1;
    }
    out
}

const LATTICE_UNIT: [V3; 13] = lattice_unit_table();

/// Where a candidate direction came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateSource {
    /// The smallest-eigenvalue eigenvector of the normals' scatter (REQ-002).
    Normals,
    /// Principal axis `k` of the centred data (0 = largest singular value).
    Principal(u8),
    /// Entry `k` of [`LATTICE`].
    Lattice(u8),
}

/// One evaluated candidate direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub source: CandidateSource,
    /// Unit direction (the same in SI and in the centred frame).
    pub direction: V3,
    /// The candidate's score on the centred, scaled data, before refinement: the algebraic
    /// circle residual (cylinder), the algebraic cone residual (cone) or the final
    /// `red::norm2` of the fixed-axis torus fit (torus); `None` when degenerate.
    pub residual: Option<f64>,
}

/// The start axis: a point on it (SI metres), its unit direction and two unit vectors that
/// complete a right-handed orthonormal frame `(e1, e2, axis)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisFrame {
    pub point: V3,
    pub axis: V3,
    pub e1: V3,
    pub e2: V3,
}

impl AxisFrame {
    /// The axis line of the parameters `p = [a, b, u, v, ..]`: direction
    /// `unit(axis + a e1 + b e2)` through `point + u e1 + v e2` (component formulas, no FMA).
    ///
    /// # Errors
    ///
    /// [`FitError::InvalidParams`] for fewer than 4 parameters; [`FitError::InvalidDirection`]
    /// or a numeric error for a degenerate direction.
    pub fn line(&self, p: &[f64]) -> Result<(V3, V3), FitError> {
        let (Some(&a), Some(&b), Some(&u), Some(&v)) = (p.first(), p.get(1), p.get(2), p.get(3)) else {
            return Err(FitError::InvalidParams { field: "params" });
        };
        let mut d = [0.0; 3];
        let mut x = [0.0; 3];
        for k in 0..3 {
            d[k] = (self.axis[k] + a * self.e1[k]) + b * self.e2[k];
            x[k] = (self.point[k] + u * self.e1[k]) + v * self.e2[k];
        }
        Ok((x, unit_direction(d)?))
    }
}

/// The start of one axial fit (REQ-KRN.LSQ.INIT-005), every field echoed for journaling.
#[derive(Debug, Clone, PartialEq)]
pub struct AxialStart {
    pub primitive: Primitive,
    /// The frame the parameters are relative to.
    pub frame: AxisFrame,
    /// The multi-start specification for `fid_solv::mstart`.
    pub spec: StartSpec,
    /// Every evaluated candidate direction, in evaluation order: for the cylinder and cone the
    /// normals' direction (when normals are given), the three principal axes and the 13
    /// [`LATTICE`] directions; for the torus the three principal axes (plane-fit normal first)
    /// and the 13 [`LATTICE`] directions.
    pub candidates: Vec<Candidate>,
    /// Index into `candidates` of the candidate whose refinement gave the primary direction
    /// (the primary is the refined direction, not `candidates[selected].direction`).
    pub selected: usize,
    /// RMS distance of the points to the start axis (metres).
    pub rms_radius: f64,
    /// The cone apex (SI metres), when the radius line is not flat.
    pub apex: Option<V3>,
}

/// The algebraic circle of one direction (centred frame).
#[derive(Debug, Clone, Copy)]
struct Circle {
    e1: V3,
    e2: V3,
    centre: [f64; 2],
    r: f64,
    residual: f64,
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Step 3. Also the frame rule of `ls_cyl` (KRN.LSQ.AXIS.CYL) when it re-anchors the axis.
pub(crate) fn basis(d: V3) -> Result<(V3, V3), FitError> {
    let mut k = 0;
    for j in 1..3 {
        if f::total_cmp(d[j].abs(), d[k].abs())? == Ordering::Less {
            k = j;
        }
    }
    let mut ek = [0.0; 3];
    ek[k] = 1.0;
    let e1 = unit_direction(cross(d, ek))?;
    let e2 = cross(d, e1);
    Ok((e1, e2))
}

/// Fast 3D unit normalisation avoiding `red::norm2(&[3])` overhead when `||v||^2` lies in the
/// normal range `[1e-250, 1e250]`, falling back to `unit_direction` otherwise.
#[inline]
pub(crate) fn unit_dir_fast(v: V3) -> Result<V3, FitError> {
    let n2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if (1e-250..=1e250).contains(&n2) {
        let inv = 1.0 / f::sqrt(n2)?;
        return Ok([v[0] * inv, v[1] * inv, v[2] * inv]);
    }
    unit_direction(v)
}

/// Fast orthonormal frame `(e1, e2)` for a finite unit direction `d` using `unit_dir_fast`.
/// Fails closed to [`basis`] if any component of `d` is non-finite.
#[inline]
pub(crate) fn basis_fast(d: V3) -> Result<(V3, V3), FitError> {
    if !(d[0].is_finite() && d[1].is_finite() && d[2].is_finite()) {
        return basis(d);
    }
    let a0 = d[0].abs();
    let a1 = d[1].abs();
    let a2 = d[2].abs();
    let c = if a0 <= a1 && a0 <= a2 {
        [0.0, d[2], -d[1]]
    } else if a1 <= a2 {
        [-d[2], 0.0, d[0]]
    } else {
        [d[1], -d[0], 0.0]
    };
    let e1 = unit_dir_fast(c)?;
    let e2 = unit_dir_fast(cross(d, e1))?;
    Ok((e1, e2))
}

fn point(xyz: &[f64], i: usize) -> Result<V3, FitError> {
    let s = xyz.get(3 * i..3 * i + 3).ok_or(FitError::BadLength { len: xyz.len() })?;
    Ok([s[0], s[1], s[2]])
}

/// The algebraic model a direction is scored with for cone and torus starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Model {
    Cone,
    Torus,
}

/// Step 6/7 scoring for the unit direction `d`; `None` when degenerate.
fn fit(c: &Centred, d: V3, model: Model) -> Result<Option<Circle>, FitError> {
    match model {
        Model::Cone => cone_circle(c, d),
        Model::Torus => tube(c, d).map(|t| t.map(|t| t.k)),
    }
}

/// Step 7's score of the direction `d`: a torus with axis direction `d` fitted to the
/// algebraic residuals `f_i = (rho_i - R)^2 + (h_i - h0)^2 - s` in the unknowns
/// `(u_c, v_c, R, h0, s)` (`rho_i = f::hypot(u_i - u_c, v_i - v_c)`, `h_i = red::dot(q_i, d)`,
/// `s = r^2`) by at most [`TORUS_GN_STEPS`] Gauss-Newton steps, each halved up to 10 times until
/// `red::norm2(f)` decreases (no decrease, or a decrease of at most [`TORUS_GN_RTOL`] of the norm
/// after the step is taken, ends the iteration); each step solves the blocked QR
/// fold of rows `[J_i, -f_i]` (`J_i` the analytic gradient of `f_i`) with `lstsq`.
///
/// The fit is run from up to `2 * TORUS_START_SCALES.len()` starts and the lowest final
/// `red::norm2(f)` wins (ties to the earlier start). The algebraic circle of step 4 (centre `c`,
/// radius `R_a`) and `g`, the unit vector from the projected centroid (the origin) to `c`, give
/// first, for each `m` of [`TORUS_START_SCALES`], `R = m R_a` and the centre `c + g (R - R_a)`
/// (for `m > 1` only when `c` is not the origin), then, when `c` is not the origin, for each `m`
/// the mirrored start `R = m R_a` with the centre `-g R` (on the other side of the data). `h0`
/// is `red::mean(h)` and `s` the mean of `(rho_i - R)^2 + (h_i - h0)^2`. The algebraic circle
/// of a thick partial annulus underestimates `R` and pulls the centre towards the data, so the
/// larger starts reach the true basin of a quarter torus; on a fat quarter torus (minor radius
/// 0.45 major radii and more) it can even curve the wrong way, with `c` on the far side of the
/// data from the true centre, which the mirrored starts cover.
///
/// A start is discarded when a solve is rank deficient, a value is not finite, `R` or `s` is not
/// positive, or `R` exceeds [`TORUS_MAX_MAJOR`] (a near-straight tube fits any direction along
/// it); all discarded is degenerate (`None`).
fn tube(c: &Centred, d: V3) -> Result<Option<Tube>, FitError> {
    let Some(k0) = circle(c, d)? else { return Ok(None) };
    let xyz = c.xyz();
    let n = c.len();
    let mut uvh = Vec::with_capacity(n);
    for i in 0..n {
        let q = point(xyz, i)?;
        uvh.push([red::dot(&q, &k0.e1)?, red::dot(&q, &k0.e2)?, red::dot(&q, &d)?]);
    }
    let hs: Vec<f64> = uvh.iter().map(|x| x[2]).collect();
    let h_mean = red::mean(&hs)?;
    let residuals = |x: &[f64; 5]| -> Result<(Vec<f64>, Vec<f64>), FitError> {
        let mut f = Vec::with_capacity(n);
        let mut rho = Vec::with_capacity(n);
        for p in &uvh {
            let r = f::hypot(p[0] - x[0], p[1] - x[1])?;
            let (a, b) = (r - x[2], p[2] - x[3]);
            rho.push(r);
            f.push((a * a + b * b) - x[4]);
        }
        Ok((f, rho))
    };
    let gn = |mut x: [f64; 5]| -> Result<Option<[f64; 5]>, FitError> {
        let mut current = red::norm2(&residuals(&x)?.0)?;
        for _ in 0..TORUS_GN_STEPS {
            let r = tsqr::<6, _>(n, |i, out| {
                let p = uvh.get(i).ok_or(FitError::BadLength { len: n })?;
                let rho = f::hypot(p[0] - x[0], p[1] - x[1])?;
                let (a, b) = (rho - x[2], p[2] - x[3]);
                let fi = (a * a + b * b) - x[4];
                let (gu, gv) = if rho > 0.0 { (-(p[0] - x[0]) / rho, -(p[1] - x[1]) / rho) } else { (0.0, 0.0) };
                *out = [2.0 * a * gu, 2.0 * a * gv, -2.0 * a, -2.0 * b, -1.0, -fi];
                Ok(())
            })?;
            let mut rows = [[0.0; 5]; 5];
            let mut rhs = [0.0; 5];
            for i in 0..5 {
                rows[i].copy_from_slice(&r[i][..5]);
                rhs[i] = r[i][5];
            }
            let sol = match lstsq(&Mat::from_rows(&rows)?, &rhs, DEFAULT_RANK_TOL) {
                Ok(s) if s.diag.rank == 5 => s,
                Ok(_) => return Ok(None),
                Err(e) if fid_num::la::LaError::of(&e).is_some() => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let mut alpha = 1.0;
            let mut moved = false;
            for _ in 0..11 {
                let mut trial = x;
                for (tj, dj) in trial.iter_mut().zip(&sol.x) {
                    *tj += alpha * dj;
                }
                if trial.iter().all(|v| v.is_finite()) {
                    let v = red::norm2(&residuals(&trial)?.0)?;
                    if f::total_cmp(v, current)? == Ordering::Less {
                        x = trial;
                        // Converged: the decrease is at most TORUS_GN_RTOL of the norm.
                        moved = current - v > TORUS_GN_RTOL * current;
                        current = v;
                        break;
                    }
                }
                alpha *= 0.5;
            }
            if !moved {
                break;
            }
        }
        if x[2] > 0.0 && x[4] > 0.0 && x[2] <= TORUS_MAX_MAJOR {
            Ok(Some(x))
        } else {
            Ok(None)
        }
    };
    let cn = f::hypot(k0.centre[0], k0.centre[1])?;
    let mut starts: Vec<[f64; 5]> = Vec::with_capacity(2 * TORUS_START_SCALES.len());
    for &m in &TORUS_START_SCALES {
        if m != 1.0 && cn <= 0.0 {
            continue;
        }
        let big = m * k0.r;
        let shift = if m == 1.0 { 0.0 } else { (big - k0.r) / cn };
        starts.push([k0.centre[0] + shift * k0.centre[0], k0.centre[1] + shift * k0.centre[1], big, h_mean, 0.0]);
    }
    if cn > 0.0 {
        let g = [k0.centre[0] / cn, k0.centre[1] / cn];
        for &m in &TORUS_START_SCALES {
            let big = m * k0.r;
            starts.push([-(g[0] * big), -(g[1] * big), big, h_mean, 0.0]);
        }
    }
    let mut best: Option<([f64; 5], f64)> = None;
    for mut x0 in starts {
        x0[4] = red::mean(&residuals(&x0)?.0)?;
        if let Some(x) = gn(x0)? {
            let v = red::norm2(&residuals(&x)?.0)?;
            let better = match &best {
                None => true,
                Some((_, b)) => f::total_cmp(v, *b)? == Ordering::Less,
            };
            if better {
                best = Some((x, v));
            }
        }
    }
    let Some((x, v)) = best else { return Ok(None) };
    let (_, rho) = residuals(&x)?;
    let k = Circle { e1: k0.e1, e2: k0.e2, centre: [x[0], x[1]], r: x[2], residual: v };
    Ok(Some(Tube { k, h0: x[3], s: x[4], rho }))
}

/// Step 7's fitted torus for one axis direction (centred units).
#[derive(Debug, Clone)]
struct Tube {
    k: Circle,
    h0: f64,
    s: f64,
    rho: Vec<f64>,
}

/// Step 6's algebraic cone of the direction `d`: `(u - u_c)^2 + (v - v_c)^2 = (r0 + s t)^2`
/// written linearly as `u^2 + v^2 + D u + E v + F + G t + H t^2 = 0` with
/// `t_i = red::dot(q_i, d)`; rows `[u_i, v_i, 1, t_i, t_i t_i, -(u_i u_i + v_i v_i)]`, the
/// blocked QR fold, `lstsq` of the leading `5 x 5` block; residual `|R_55|`; centre
/// `(-D / 2, -E / 2)`. Rank below 5 is degenerate. (`r` is not used for the cone and is 0.)
fn cone_circle(c: &Centred, d: V3) -> Result<Option<Circle>, FitError> {
    let (e1, e2) = basis(d)?;
    let xyz = c.xyz();
    let r = tsqr::<6, _>(c.len(), |i, out| {
        let q = point(xyz, i)?;
        let (u, v, t) = (red::dot(&q, &e1)?, red::dot(&q, &e2)?, red::dot(&q, &d)?);
        *out = [u, v, 1.0, t, t * t, -(u * u + v * v)];
        Ok(())
    })?;
    let mut rows = [[0.0; 5]; 5];
    let mut rhs = [0.0; 5];
    for i in 0..5 {
        rows[i].copy_from_slice(&r[i][..5]);
        rhs[i] = r[i][5];
    }
    let a = Mat::from_rows(&rows)?;
    let sol = match lstsq(&a, &rhs, DEFAULT_RANK_TOL) {
        Ok(s) => s,
        Err(e) if fid_num::la::LaError::of(&e).is_some() => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if sol.diag.rank < 5 {
        return Ok(None);
    }
    let centre = [-sol.x[0] / 2.0, -sol.x[1] / 2.0];
    Ok(Some(Circle { e1, e2, centre, r: 0.0, residual: r[5][5].abs() }))
}

/// Step 4's algebraic circle as `(e1, e2, centre, r)`.
pub(crate) type Kasa = (V3, V3, [f64; 2], f64);

/// Step 4's algebraic circle for the unit direction `d` as `(e1, e2, centre, r)`, `None` when
/// degenerate: the start of `ls_cyl`'s fixed-axis-direction fit (KRN.LSQ.AXIS.CYL).
pub(crate) fn kasa(c: &Centred, d: V3) -> Result<Option<Kasa>, FitError> {
    Ok(circle(c, d)?.map(|k| (k.e1, k.e2, k.centre, k.r)))
}

/// Fallible exact-capacity allocation helper (no aborts on OOM).
pub(crate) fn alloc_vec<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    Ok(v)
}

/// Fixed-order pairwise block-tree accumulator using a `u32` bitmask (D0 bit-identical across
/// x86-64, ARM64, wasm32; 20 slots supports `256 * 2^20 = 268M` points > `MAX_POINTS`).
struct MomentTree<const N: usize> {
    slots: [[f64; N]; 20],
    mask: u32,
}

impl<const N: usize> MomentTree<N> {
    #[inline]
    fn new() -> Self {
        Self { slots: [[0.0_f64; N]; 20], mask: 0 }
    }

    #[inline]
    fn push(&mut self, mut acc: [f64; N]) {
        let mut bit = 1u32;
        for slot in &mut self.slots {
            if (self.mask & bit) != 0 {
                for k in 0..N {
                    acc[k] += slot[k];
                }
                self.mask &= !bit;
                bit <<= 1;
            } else {
                *slot = acc;
                self.mask |= bit;
                return;
            }
        }
    }

    #[inline]
    fn finish(&self) -> [f64; N] {
        let mut rem = self.mask & ((1u32 << 20) - 1);
        if rem == 0 {
            return [0.0_f64; N];
        }
        let hi = (31 - rem.leading_zeros()) as usize;
        let mut out = self.slots[hi];
        rem &= !(1u32 << hi);
        while rem != 0 {
            let i = (31 - rem.leading_zeros()) as usize;
            for k in 0..N {
                out[k] += self.slots[i][k];
            }
            rem &= !(1u32 << i);
        }
        out
    }
}

/// Precomputed 35 scalar moments (`M0..M4`) of a centred, scaled point cloud, plus derived
/// contractions for O(1) Kasa algebraic-circle Gram matrix evaluation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moments35 {
    pub(crate) n: usize,
    /// `[x, y, z]`
    pub(crate) m1: [f64; 3],
    /// `[xx, xy, xz, yy, yz, zz]`
    pub(crate) m2: [f64; 6],
    /// `[xxx, xxy, xxz, xyy, xyz, xzz, yyy, yyz, yzz, zzz]`
    pub(crate) m3: [f64; 10],
    /// `[xxxx, xxxy, xxxz, xxyy, xxyz, xxzz, xyyy, xyyz, xyzz, xzzz, yyyy, yyyz, yyzz, yzzz, zzzz]`
    pub(crate) m4: [f64; 15],
    /// `sum |q|^2 q`
    s1: [f64; 3],
    /// `sum |q|^2 q_a q_b` (`[xx, xy, xz, yy, yz, zz]`)
    s2_mat: [f64; 6],
    /// `sum |q|^4`
    s2: f64,
}

/// Pre-validated centred point cloud with Structure-of-Arrays coordinates, 35 moments, and
/// degeneracy/principal shape, shared between `init` and `ls_cyl`. AoS `Centred` is materialised
/// lazily only on cold fallback paths.
pub(crate) struct PreparedCylinder {
    pub(crate) map: Normalisation,
    pub(crate) deg: Degeneracy,
    pub(crate) qx: Vec<f64>,
    pub(crate) qy: Vec<f64>,
    pub(crate) qz: Vec<f64>,
    pub(crate) moments: Option<Moments35>,
}

impl PreparedCylinder {
    #[inline]
    pub(crate) fn map(&self) -> &Normalisation {
        &self.map
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.qx.len()
    }

    /// Reconstructs the exact AoS [`Centred`] view from `(map, qx, qy, qz)` on cold fallback paths.
    #[cold]
    pub(crate) fn to_centred(&self) -> Result<Centred, FitError> {
        interleave_centred(self.map, &self.qx, &self.qy, &self.qz)
    }
}

#[cold]
fn interleave_centred(map: Normalisation, qx: &[f64], qy: &[f64], qz: &[f64]) -> Result<Centred, FitError> {
    let n = qx.len();
    let mut xyz = alloc_vec(n * 3)?;
    for ((&x, &y), &z) in qx.iter().zip(qy).zip(qz) {
        xyz.push(x);
        xyz.push(y);
        xyz.push(z);
    }
    Ok(Centred::from_parts(map, xyz))
}

/// Borrowed or lazily materialised [`Centred`] view so cold fallbacks allocate AoS `xyz` at most once.
enum CentredRef<'a> {
    Borrowed(&'a Centred),
    Lazy { map: Normalisation, soa: Soa<'a>, cache: Option<Centred> },
}

impl<'a> CentredRef<'a> {
    #[cold]
    fn get(&mut self) -> Result<&Centred, FitError> {
        match self {
            CentredRef::Borrowed(c) => Ok(c),
            CentredRef::Lazy { map, soa, cache } => {
                if cache.is_none() {
                    *cache = Some(interleave_centred(*map, soa.x, soa.y, soa.z)?);
                }
                match cache.as_ref() {
                    Some(c) => Ok(c),
                    None => Err(FitError::Num(NumError::Domain { op: OP, detail: "centred_cache" })),
                }
            }
        }
    }
}

type SoaMoments = (Vec<f64>, Vec<f64>, Vec<f64>, Option<Moments35>);

/// Four register-resident 2-wide sweeps computing the 34 scalar moments (`M1..M4`) of one
/// `<= MOMENT_BLOCK` L1-hot slice (D0 bit-identical).
#[inline(never)]
fn moment_block(bx: &[f64], by: &[f64], bz: &[f64]) -> [f64; 34] {
    let (cx, rx) = bx.as_chunks::<2>();
    let (cy, ry) = by.as_chunks::<2>();
    let (cz, rz) = bz.as_chunks::<2>();

    // Sweep 1: M1 (3) + M2 (6) = 9 [f64; 2] accumulators (register-resident).
    let (mut m_x, mut m_y, mut m_z) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    let (mut m_xx, mut m_xy, mut m_xz) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    let (mut m_yy, mut m_yz, mut m_zz) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    for ((px, py), pz) in cx.iter().zip(cy).zip(cz) {
        let (x0, x1) = (px[0], px[1]);
        let (y0, y1) = (py[0], py[1]);
        let (z0, z1) = (pz[0], pz[1]);
        m_x[0] += x0;
        m_x[1] += x1;
        m_y[0] += y0;
        m_y[1] += y1;
        m_z[0] += z0;
        m_z[1] += z1;
        m_xx[0] += x0 * x0;
        m_xx[1] += x1 * x1;
        m_xy[0] += x0 * y0;
        m_xy[1] += x1 * y1;
        m_xz[0] += x0 * z0;
        m_xz[1] += x1 * z1;
        m_yy[0] += y0 * y0;
        m_yy[1] += y1 * y1;
        m_yz[0] += y0 * z0;
        m_yz[1] += y1 * z1;
        m_zz[0] += z0 * z0;
        m_zz[1] += z1 * z1;
    }
    if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
        m_x[0] += x0;
        m_y[0] += y0;
        m_z[0] += z0;
        m_xx[0] += x0 * x0;
        m_xy[0] += x0 * y0;
        m_xz[0] += x0 * z0;
        m_yy[0] += y0 * y0;
        m_yz[0] += y0 * z0;
        m_zz[0] += z0 * z0;
    }

    // Sweep 2: M3 (10 [f64; 2] accumulators, register-resident).
    let (mut m_xxx, mut m_xxy, mut m_xxz) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    let (mut m_xyy, mut m_xyz, mut m_xzz) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    let (mut m_yyy, mut m_yyz, mut m_yzz, mut m_zzz) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    for ((px, py), pz) in cx.iter().zip(cy).zip(cz) {
        let (x0, x1) = (px[0], px[1]);
        let (y0, y1) = (py[0], py[1]);
        let (z0, z1) = (pz[0], pz[1]);
        let (xx0, xx1) = (x0 * x0, x1 * x1);
        let (yy0, yy1) = (y0 * y0, y1 * y1);
        let (zz0, zz1) = (z0 * z0, z1 * z1);
        m_xxx[0] += xx0 * x0;
        m_xxx[1] += xx1 * x1;
        m_xxy[0] += xx0 * y0;
        m_xxy[1] += xx1 * y1;
        m_xxz[0] += xx0 * z0;
        m_xxz[1] += xx1 * z1;
        m_xyy[0] += x0 * yy0;
        m_xyy[1] += x1 * yy1;
        m_xyz[0] += (x0 * y0) * z0;
        m_xyz[1] += (x1 * y1) * z1;
        m_xzz[0] += x0 * zz0;
        m_xzz[1] += x1 * zz1;
        m_yyy[0] += yy0 * y0;
        m_yyy[1] += yy1 * y1;
        m_yyz[0] += yy0 * z0;
        m_yyz[1] += yy1 * z1;
        m_yzz[0] += y0 * zz0;
        m_yzz[1] += y1 * zz1;
        m_zzz[0] += zz0 * z0;
        m_zzz[1] += zz1 * z1;
    }
    if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
        let (xx0, yy0, zz0) = (x0 * x0, y0 * y0, z0 * z0);
        m_xxx[0] += xx0 * x0;
        m_xxy[0] += xx0 * y0;
        m_xxz[0] += xx0 * z0;
        m_xyy[0] += x0 * yy0;
        m_xyz[0] += (x0 * y0) * z0;
        m_xzz[0] += x0 * zz0;
        m_yyy[0] += yy0 * y0;
        m_yyz[0] += yy0 * z0;
        m_yzz[0] += y0 * zz0;
        m_zzz[0] += zz0 * z0;
    }

    // Sweep 3: M4 first 8 [f64; 2] accumulators (register-resident).
    let (mut m_xxxx, mut m_xxxy, mut m_xxxz, mut m_xxyy) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    let (mut m_xxyz, mut m_xxzz, mut m_xyyy, mut m_xyyz) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    for ((px, py), pz) in cx.iter().zip(cy).zip(cz) {
        let (x0, x1) = (px[0], px[1]);
        let (y0, y1) = (py[0], py[1]);
        let (z0, z1) = (pz[0], pz[1]);
        let (xx0, xx1) = (x0 * x0, x1 * x1);
        let (yy0, yy1) = (y0 * y0, y1 * y1);
        let (zz0, zz1) = (z0 * z0, z1 * z1);
        let (xxx0, xxx1) = (xx0 * x0, xx1 * x1);
        m_xxxx[0] += xx0 * xx0;
        m_xxxx[1] += xx1 * xx1;
        m_xxxy[0] += xxx0 * y0;
        m_xxxy[1] += xxx1 * y1;
        m_xxxz[0] += xxx0 * z0;
        m_xxxz[1] += xxx1 * z1;
        m_xxyy[0] += xx0 * yy0;
        m_xxyy[1] += xx1 * yy1;
        m_xxyz[0] += (xx0 * y0) * z0;
        m_xxyz[1] += (xx1 * y1) * z1;
        m_xxzz[0] += xx0 * zz0;
        m_xxzz[1] += xx1 * zz1;
        m_xyyy[0] += x0 * (yy0 * y0);
        m_xyyy[1] += x1 * (yy1 * y1);
        m_xyyz[0] += (x0 * yy0) * z0;
        m_xyyz[1] += (x1 * yy1) * z1;
    }
    if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
        let (xx0, yy0, zz0) = (x0 * x0, y0 * y0, z0 * z0);
        let xxx0 = xx0 * x0;
        m_xxxx[0] += xx0 * xx0;
        m_xxxy[0] += xxx0 * y0;
        m_xxxz[0] += xxx0 * z0;
        m_xxyy[0] += xx0 * yy0;
        m_xxyz[0] += (xx0 * y0) * z0;
        m_xxzz[0] += xx0 * zz0;
        m_xyyy[0] += x0 * (yy0 * y0);
        m_xyyz[0] += (x0 * yy0) * z0;
    }

    // Sweep 4: M4 remaining 7 [f64; 2] accumulators (register-resident).
    let (mut m_xyzz, mut m_xzzz, mut m_yyyy, mut m_yyyz) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    let (mut m_yyzz, mut m_yzzz, mut m_zzzz) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
    for ((px, py), pz) in cx.iter().zip(cy).zip(cz) {
        let (x0, x1) = (px[0], px[1]);
        let (y0, y1) = (py[0], py[1]);
        let (z0, z1) = (pz[0], pz[1]);
        let (yy0, yy1) = (y0 * y0, y1 * y1);
        let (zz0, zz1) = (z0 * z0, z1 * z1);
        let (zzz0, zzz1) = (zz0 * z0, zz1 * z1);
        m_xyzz[0] += (x0 * y0) * zz0;
        m_xyzz[1] += (x1 * y1) * zz1;
        m_xzzz[0] += x0 * zzz0;
        m_xzzz[1] += x1 * zzz1;
        m_yyyy[0] += yy0 * yy0;
        m_yyyy[1] += yy1 * yy1;
        m_yyyz[0] += (yy0 * y0) * z0;
        m_yyyz[1] += (yy1 * y1) * z1;
        m_yyzz[0] += yy0 * zz0;
        m_yyzz[1] += yy1 * zz1;
        m_yzzz[0] += y0 * zzz0;
        m_yzzz[1] += y1 * zzz1;
        m_zzzz[0] += zz0 * zz0;
        m_zzzz[1] += zz1 * zz1;
    }
    if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
        let (yy0, zz0) = (y0 * y0, z0 * z0);
        let zzz0 = zz0 * z0;
        m_xyzz[0] += (x0 * y0) * zz0;
        m_xzzz[0] += x0 * zzz0;
        m_yyyy[0] += yy0 * yy0;
        m_yyyz[0] += (yy0 * y0) * z0;
        m_yyzz[0] += yy0 * zz0;
        m_yzzz[0] += y0 * zzz0;
        m_zzzz[0] += zz0 * zz0;
    }

    [
        m_x[0] + m_x[1],
        m_y[0] + m_y[1],
        m_z[0] + m_z[1],
        m_xx[0] + m_xx[1],
        m_xy[0] + m_xy[1],
        m_xz[0] + m_xz[1],
        m_yy[0] + m_yy[1],
        m_yz[0] + m_yz[1],
        m_zz[0] + m_zz[1],
        m_xxx[0] + m_xxx[1],
        m_xxy[0] + m_xxy[1],
        m_xxz[0] + m_xxz[1],
        m_xyy[0] + m_xyy[1],
        m_xyz[0] + m_xyz[1],
        m_xzz[0] + m_xzz[1],
        m_yyy[0] + m_yyy[1],
        m_yyz[0] + m_yyz[1],
        m_yzz[0] + m_yzz[1],
        m_zzz[0] + m_zzz[1],
        m_xxxx[0] + m_xxxx[1],
        m_xxxy[0] + m_xxxy[1],
        m_xxxz[0] + m_xxxz[1],
        m_xxyy[0] + m_xxyy[1],
        m_xxyz[0] + m_xxyz[1],
        m_xxzz[0] + m_xxzz[1],
        m_xyyy[0] + m_xyyy[1],
        m_xyyz[0] + m_xyyz[1],
        m_xyzz[0] + m_xyzz[1],
        m_xzzz[0] + m_xzzz[1],
        m_yyyy[0] + m_yyyy[1],
        m_yyyz[0] + m_yyyz[1],
        m_yyzz[0] + m_yyzz[1],
        m_yzzz[0] + m_yzzz[1],
        m_zzzz[0] + m_zzzz[1],
    ]
}

fn finalize_moments35(n: usize, m: &[f64; 34]) -> Option<Moments35> {
    if !m.iter().all(|v| v.is_finite()) {
        return None;
    }
    let m1 = [m[0], m[1], m[2]];
    let m2 = [m[3], m[4], m[5], m[6], m[7], m[8]];
    let m3 = [m[9], m[10], m[11], m[12], m[13], m[14], m[15], m[16], m[17], m[18]];
    let m4 = [m[19], m[20], m[21], m[22], m[23], m[24], m[25], m[26], m[27], m[28], m[29], m[30], m[31], m[32], m[33]];
    let s1 = [m3[0] + m3[3] + m3[5], m3[1] + m3[6] + m3[8], m3[2] + m3[7] + m3[9]];
    let s2_mat = [
        m4[0] + m4[3] + m4[5],
        m4[1] + m4[6] + m4[8],
        m4[2] + m4[7] + m4[9],
        m4[3] + m4[10] + m4[12],
        m4[4] + m4[11] + m4[13],
        m4[5] + m4[12] + m4[14],
    ];
    let s2 = s2_mat[0] + s2_mat[3] + s2_mat[5];
    if !s1.iter().all(|v| v.is_finite()) || !s2_mat.iter().all(|v| v.is_finite()) || !s2.is_finite() {
        return None;
    }
    Some(Moments35 { n, m1, m2, m3, m4, s1, s2_mat, s2 })
}

/// Converts centred AoS `c.xyz()` into SoA `(qx, qy, qz)` while accumulating the 35 moments
/// `M0..M4` in deterministic `MOMENT_BLOCK`-partitioned sweeps. Returns `None` for the moments
/// if any coordinate exceeds `1e50` (preventing 4th-power overflow) or any moment is non-finite.
fn extract_soa_and_moments(c: &Centred) -> Result<SoaMoments, FitError> {
    let n = c.len();
    let xyz = c.xyz();
    let mut qx = alloc_vec(n)?;
    let mut qy = alloc_vec(n)?;
    let mut qz = alloc_vec(n)?;
    let mut max_abs = 0.0_f64;
    for chunk in xyz.chunks_exact(3) {
        let (x, y, z) = (chunk[0], chunk[1], chunk[2]);
        qx.push(x);
        qy.push(y);
        qz.push(z);
        let ax = x.abs();
        let ay = y.abs();
        let az = z.abs();
        if ax > max_abs {
            max_abs = ax;
        }
        if ay > max_abs {
            max_abs = ay;
        }
        if az > max_abs {
            max_abs = az;
        }
    }
    if !(max_abs.is_finite() && max_abs <= 1e50) {
        return Ok((qx, qy, qz, None));
    }

    let m = if n <= MOMENT_BLOCK {
        moment_block(&qx, &qy, &qz)
    } else {
        let mut tree = MomentTree::<34>::new();
        let mut idx = 0usize;
        while idx < n {
            let end = if n - idx < MOMENT_BLOCK { n } else { idx + MOMENT_BLOCK };
            tree.push(moment_block(&qx[idx..end], &qy[idx..end], &qz[idx..end]));
            idx = end;
        }
        tree.finish()
    };
    Ok((qx, qy, qz, finalize_moments35(n, &m)))
}

/// Direct 2-pass `(Normalisation, qx, qy, qz, Moments35)` builder skipping intermediate AoS
/// `Centred` allocation. Returns `Ok(None)` on extreme scales, power-of-two scale boundaries, or
/// overflow so `prepare_cylinder_cloud` falls back cleanly to exact `Centred::new(pts)`.
fn try_prepare_fast(pts: &PointsView<'_>) -> Result<Option<(Normalisation, SoaMoments)>, FitError> {
    let n = pts.len();
    let xyz = pts.xyz();
    let Some(centroid) = reduce_centroid_opt(xyz, n) else {
        return Ok(None);
    };
    let Some(exp) = probe_scale_exp(xyz, n, centroid) else {
        return Ok(None);
    };
    let inv_s = pow2(-exp);
    let (cx, cy, cz) = (centroid[0], centroid[1], centroid[2]);
    let mut qx = alloc_vec(n)?;
    let mut qy = alloc_vec(n)?;
    let mut qz = alloc_vec(n)?;
    let mut bx = [0.0_f64; MOMENT_BLOCK];
    let mut by = [0.0_f64; MOMENT_BLOCK];
    let mut bz = [0.0_f64; MOMENT_BLOCK];
    let mut tree = MomentTree::<34>::new();
    let mut single_m = [0.0_f64; 34];
    let single = n <= MOMENT_BLOCK;
    let mut max_abs = 0.0_f64;
    let mut idx = 0usize;
    while idx < n {
        let len = if n - idx < MOMENT_BLOCK { n - idx } else { MOMENT_BLOCK };
        let end = idx + len;
        let chunk_xyz = &xyz[3 * idx..3 * end];
        let mut block_max = 0.0_f64;
        for (k, p) in chunk_xyz.chunks_exact(3).enumerate() {
            let x = (p[0] - cx) * inv_s;
            let y = (p[1] - cy) * inv_s;
            let z = (p[2] - cz) * inv_s;
            bx[k] = x;
            by[k] = y;
            bz[k] = z;
            let ax = x.abs();
            let ay = y.abs();
            let az = z.abs();
            if ax > block_max {
                block_max = ax;
            }
            if ay > block_max {
                block_max = ay;
            }
            if az > block_max {
                block_max = az;
            }
        }
        if !(block_max.is_finite() && block_max <= 1e50) {
            return Ok(None);
        }
        if block_max > max_abs {
            max_abs = block_max;
        }
        let sx = &bx[..len];
        let sy = &by[..len];
        let sz = &bz[..len];
        qx.extend_from_slice(sx);
        qy.extend_from_slice(sy);
        qz.extend_from_slice(sz);
        let blk_m = moment_block(sx, sy, sz);
        if single {
            single_m = blk_m;
        } else {
            tree.push(blk_m);
        }
        idx = end;
    }
    if !(max_abs.is_finite() && max_abs <= 1e50) {
        return Ok(None);
    }
    let m = if single { single_m } else { tree.finish() };
    let Some(moments) = finalize_moments35(n, &m) else {
        return Ok(None);
    };
    let tr = (moments.m2[0] + moments.m2[3]) + moments.m2[5];
    if !(tr.is_finite() && tr > 0.0) {
        return Ok(None);
    }
    let rms_scaled = f::sqrt(tr / (n as f64))?;
    if !(1.0 + 1e-9..=2.0 - 1e-9).contains(&rms_scaled) {
        return Ok(None);
    }
    let map = Normalisation::from_parts(centroid, exp);
    Ok(Some((map, (qx, qy, qz, Some(moments)))))
}

#[inline]
fn quad_sym3(m: &[f64; 6], a: V3, b: V3) -> f64 {
    let ax = a[0] * m[0] + a[1] * m[1] + a[2] * m[2];
    let ay = a[0] * m[1] + a[1] * m[3] + a[2] * m[4];
    let az = a[0] * m[2] + a[1] * m[4] + a[2] * m[5];
    ax * b[0] + ay * b[1] + az * b[2]
}

impl Moments35 {
    /// Evaluates the symmetric `4 x 4` Kasa Gram matrix `A(d)^T A(d)` for rows
    /// `[u_i, v_i, 1, -(u_i^2 + v_i^2)]` in O(1) from the 35 precomputed moments.
    /// Returns `(n3x3_upper, b, g33)` where `n3x3_upper = [g00, g01, g02, g11, g12, g22]`
    /// and `b = [g03, g13, g23]`.
    #[inline]
    fn kasa_gram(&self, e1: V3, e2: V3, d: V3) -> ([f64; 6], [f64; 3], f64) {
        let g22 = self.n as f64;
        let g02 = e1[0] * self.m1[0] + e1[1] * self.m1[1] + e1[2] * self.m1[2];
        let g12 = e2[0] * self.m1[0] + e2[1] * self.m1[1] + e2[2] * self.m1[2];
        let g00 = quad_sym3(&self.m2, e1, e1);
        let g01 = quad_sym3(&self.m2, e1, e2);
        let g11 = quad_sym3(&self.m2, e2, e2);
        let g23 = -(g00 + g11);

        let (dx, dy, dz) = (d[0], d[1], d[2]);
        let dxx = dx * dx;
        let dyy = dy * dy;
        let dzz = dz * dz;
        let dxy2 = 2.0 * dx * dy;
        let dxz2 = 2.0 * dx * dz;
        let dyz2 = 2.0 * dy * dz;

        let m3 = &self.m3;
        let px = dxx * m3[0] + dyy * m3[3] + dzz * m3[5] + dxy2 * m3[1] + dxz2 * m3[2] + dyz2 * m3[4];
        let py = dxx * m3[1] + dyy * m3[6] + dzz * m3[8] + dxy2 * m3[3] + dxz2 * m3[4] + dyz2 * m3[7];
        let pz = dxx * m3[2] + dyy * m3[7] + dzz * m3[9] + dxy2 * m3[4] + dxz2 * m3[5] + dyz2 * m3[8];
        let qx = px - self.s1[0];
        let qy = py - self.s1[1];
        let qz = pz - self.s1[2];
        let g03 = e1[0] * qx + e1[1] * qy + e1[2] * qz;
        let g13 = e2[0] * qx + e2[1] * qy + e2[2] * qz;

        let m4 = &self.m4;
        let t4 = (dxx * dxx) * m4[0]
            + (dyy * dyy) * m4[10]
            + (dzz * dzz) * m4[14]
            + 4.0
                * ((dxx * dx * dy) * m4[1]
                    + (dxx * dx * dz) * m4[2]
                    + (dyy * dy * dx) * m4[6]
                    + (dyy * dy * dz) * m4[11]
                    + (dzz * dz * dx) * m4[9]
                    + (dzz * dz * dy) * m4[13])
            + 6.0 * ((dxx * dyy) * m4[3] + (dxx * dzz) * m4[5] + (dyy * dzz) * m4[12])
            + 12.0 * ((dxx * dy * dz) * m4[4] + (dyy * dx * dz) * m4[7] + (dzz * dx * dy) * m4[8]);
        let st2 = quad_sym3(&self.s2_mat, d, d);
        let g33 = (self.s2 - 2.0 * st2) + t4;
        ([g00, g01, g02, g11, g12, g22], [g03, g13, g23], g33)
    }
}

/// Validates threshold bounds identically to `contract::degen::check_thresholds`.
fn check_thresholds_bounds(t: &Thresholds) -> Result<(), FitError> {
    if !((0.0..1.0).contains(&t.rank_tol)) {
        return Err(FitError::InvalidParams { field: "thresholds.rank_tol" });
    }
    if !((0.0..=TWO_PI).contains(&t.min_coverage)) {
        return Err(FitError::InvalidParams { field: "thresholds.min_coverage" });
    }
    if !((0.0..1.0).contains(&t.eig_ratio_max)) {
        return Err(FitError::InvalidParams { field: "thresholds.eig_ratio_max" });
    }
    if !(t.planarity_ratio_min.is_finite() && t.planarity_ratio_min >= 1.0) {
        return Err(FitError::InvalidParams { field: "thresholds.planarity_ratio_min" });
    }
    if !(t.cond_max.is_finite() && t.cond_max >= 1.0) {
        return Err(FitError::InvalidParams { field: "thresholds.cond_max" });
    }
    Ok(())
}

/// Weyl-certified `Degeneracy` for a cylinder from the precomputed `3 x 3` scatter matrix `m2`.
/// Returns `Ok(Some(deg))` when `sym_eig(m2)` proves `rank == 3` with large margin above both
/// `t.rank_tol` and `1e-4`; otherwise returns `Ok(None)` so the caller falls back to exact
/// `contract::check` (`tsqr::<3>`).
fn cylinder_degeneracy_from_m2(n: usize, m2: &[f64; 6], t: &Thresholds) -> Result<Option<Degeneracy>, FitError> {
    let mat = Mat::from_rows(&[[m2[0], m2[1], m2[2]], [m2[1], m2[3], m2[4]], [m2[2], m2[4], m2[5]]])?;
    let eig = match sym_eig(&mat, 0.0) {
        Ok(e) => e,
        Err(_) => return Ok(None),
    };
    let vals = eig.values();
    let (l0, l1, l2) = (vals[0], vals[1], vals[2]);
    if !(l2.is_finite() && l2 > 0.0 && l1.is_finite() && l0.is_finite()) {
        return Ok(None);
    }
    let delta = 1e-10 * l2;
    let rt2 = t.rank_tol * t.rank_tol;
    // Require s2 / s0 > 1e-4 (so eigenvectors and singular values of M2 = Q^T Q are highly
    // accurate) AND Weyl-certified rank == 3 under t.rank_tol.
    if l0 <= 1e-8 * l2 || (l0 - delta) <= rt2 * (l2 + delta) {
        return Ok(None);
    }
    let vecs = eig.vectors().data();
    let col = |j: usize| [vecs[j], vecs[3 + j], vecs[6 + j]];
    let axes = [normalize_direction(col(2))?, normalize_direction(col(1))?, normalize_direction(col(0))?];
    let s0 = f::sqrt(l2)?;
    let s1 = f::sqrt(l1)?;
    let s2 = f::sqrt(l0)?;
    let cond = s0 / s2;
    if !cond.is_finite() {
        return Ok(None);
    }
    Ok(Some(Degeneracy { n, rank: 3, cond, shape: DataShape { singular_values: [s0, s1, s2], axes }, coverage: None }))
}

/// Validates point count, centres and scales the cloud into SoA coordinates and 35 moments,
/// and runs the Weyl-certified cylinder degeneracy check (falling back to exact `Centred::new` /
/// `contract::check` whenever near-coplanar, collinear, ill-conditioned, or at an extreme scale).
pub(crate) fn prepare_cylinder_cloud(pts: &PointsView<'_>, t: &Thresholds) -> Result<PreparedCylinder, FitError> {
    check_thresholds_bounds(t)?;
    let need = Primitive::Cylinder.requirement().min_points;
    if pts.len() < need {
        return Err(FitError::TooFewPoints { n: pts.len(), need });
    }
    if let Some((map, (qx, qy, qz, moments))) = try_prepare_fast(pts)? {
        let deg = match moments {
            Some(ref m) => match cylinder_degeneracy_from_m2(qx.len(), &m.m2, t)? {
                Some(d) => d,
                None => {
                    let c = interleave_centred(map, &qx, &qy, &qz)?;
                    check(Primitive::Cylinder, &c, t)?
                }
            },
            None => {
                let c = interleave_centred(map, &qx, &qy, &qz)?;
                check(Primitive::Cylinder, &c, t)?
            }
        };
        return Ok(PreparedCylinder { map, deg, qx, qy, qz, moments });
    }
    let c = Centred::new(pts)?;
    let (qx, qy, qz, moments) = extract_soa_and_moments(&c)?;
    let deg = match moments {
        Some(ref m) => match cylinder_degeneracy_from_m2(c.len(), &m.m2, t)? {
            Some(d) => d,
            None => check(Primitive::Cylinder, &c, t)?,
        },
        None => check(Primitive::Cylinder, &c, t)?,
    };
    let map = *c.map();
    Ok(PreparedCylinder { map, deg, qx, qy, qz, moments })
}

/// Borrowed Structure-of-Arrays view of centred, scaled coordinates.
#[derive(Clone, Copy)]
struct Soa<'a> {
    x: &'a [f64],
    y: &'a [f64],
    z: &'a [f64],
}

/// Cancellation-free Kasa residual `||D u + E v + F + (u^2 + v^2)||_2` directly from SoA buffers
/// in deterministic `MOMENT_BLOCK` order (used only when `g33 - y^T y` approaches cancellation).
fn kasa_residual_soa(soa: Soa<'_>, e1: V3, e2: V3, dd: f64, ee: f64, ff: f64) -> Result<f64, FitError> {
    let n = soa.x.len();
    let (e1x, e1y, e1z) = (e1[0], e1[1], e1[2]);
    let (e2x, e2y, e2z) = (e2[0], e2[1], e2[2]);
    let mut tree = MomentTree::<1>::new();
    let mut idx = 0usize;
    while idx < n {
        let end = if n - idx < MOMENT_BLOCK { n } else { idx + MOMENT_BLOCK };
        let (cx, rx) = soa.x[idx..end].as_chunks::<2>();
        let (cy, ry) = soa.y[idx..end].as_chunks::<2>();
        let (cz, rz) = soa.z[idx..end].as_chunks::<2>();
        let mut s0 = 0.0_f64;
        let mut s1 = 0.0_f64;
        for ((px, py), pz) in cx.iter().zip(cy).zip(cz) {
            let u0 = px[0] * e1x + py[0] * e1y + pz[0] * e1z;
            let v0 = px[0] * e2x + py[0] * e2y + pz[0] * e2z;
            let r0 = (u0 * u0 + v0 * v0) + (dd * u0 + ee * v0 + ff);
            s0 += r0 * r0;

            let u1 = px[1] * e1x + py[1] * e1y + pz[1] * e1z;
            let v1 = px[1] * e2x + py[1] * e2y + pz[1] * e2z;
            let r1 = (u1 * u1 + v1 * v1) + (dd * u1 + ee * v1 + ff);
            s1 += r1 * r1;
        }
        if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
            let u0 = x0 * e1x + y0 * e1y + z0 * e1z;
            let v0 = x0 * e2x + y0 * e2y + z0 * e2z;
            let r0 = (u0 * u0 + v0 * v0) + (dd * u0 + ee * v0 + ff);
            s0 += r0 * r0;
        }
        tree.push([s0 + s1]);
        idx = end;
    }
    let sum_sq = tree.finish()[0];
    Ok(f::sqrt(sum_sq)?)
}

/// Fast O(1) Kasa circle evaluation from `Moments35`, with exact `tsqr::<4>` fallback whenever
/// the `3 x 3` normal matrix is non-SPD, ill-conditioned (`cond_2(R) > 1e4`, i.e.,
/// `cond_2(N) > 1e8`), non-finite, or gives non-positive `r^2`. When `need_residual` is `false`,
/// the caller ignores `Circle::residual`, so the cancellation-safe `O(n)` residual pass is skipped.
fn circle_from_moments(
    c: &mut CentredRef<'_>,
    soa: Soa<'_>,
    moments: Option<&Moments35>,
    d: V3,
    need_residual: bool,
) -> Result<Option<Circle>, FitError> {
    let Some(m) = moments else {
        return circle(c.get()?, d);
    };
    let (e1, e2) = basis_fast(d)?;
    let (nm, b, g33) = m.kasa_gram(e1, e2, d);
    // Guard against quartic cancellation in g33 = sum (u^2 + v^2)^2 relative to the uncancelled
    // quartic scale m.s2 = sum |q|^4 (protects g33, g03, and g13 on slender L/R >= ~30 cylinders).
    if !(g33.is_finite() && m.s2.is_finite() && g33 > 1e-6 * m.s2) {
        return circle(c.get()?, d);
    }
    // 3x3 upper-triangular Cholesky R^T R = N.
    let (n00, n01, n02, n11, n12, n22) = (nm[0], nm[1], nm[2], nm[3], nm[4], nm[5]);
    if !(n00.is_finite() && n00 > 0.0) {
        return circle(c.get()?, d);
    }
    let r00 = f::sqrt(n00)?;
    let r01 = n01 / r00;
    let r02 = n02 / r00;
    let d1 = n11 - r01 * r01;
    if !(d1.is_finite() && d1 > 0.0) {
        return circle(c.get()?, d);
    }
    let r11 = f::sqrt(d1)?;
    let r12 = (n12 - r01 * r02) / r11;
    let d2 = (n22 - r02 * r02) - r12 * r12;
    if !(d2.is_finite() && d2 > 0.0) {
        return circle(c.get()?, d);
    }
    let r22 = f::sqrt(d2)?;

    // Exact 3x3 upper-triangular inverse R^-1 and Frobenius condition upper bound:
    // cond_2(R)^2 <= ||R||_F^2 * ||R^-1||_F^2. Threshold 1e8 => cond_2(R) <= 1e4 (cond(N) <= 1e8).
    let i00 = 1.0 / r00;
    let i11 = 1.0 / r11;
    let i22 = 1.0 / r22;
    let i01 = -(r01 * i11) * i00;
    let i12 = -(r12 * i22) * i11;
    let i02 = -(r01 * i12 + r02 * i22) * i00;
    let fro_r2 = (r00 * r00 + r01 * r01 + r02 * r02) + (r11 * r11 + r12 * r12) + r22 * r22;
    let fro_inv2 = (i00 * i00 + i01 * i01 + i02 * i02) + (i11 * i11 + i12 * i12) + i22 * i22;
    let cond2_ub = fro_r2 * fro_inv2;
    if !(cond2_ub.is_finite() && cond2_ub <= 1e8) {
        return circle(c.get()?, d);
    }

    // Forward solve R^T y = b, back solve R x = y.
    let y0 = b[0] * i00;
    let y1 = (b[1] - r01 * y0) * i11;
    let y2 = ((b[2] - r02 * y0) - r12 * y1) * i22;

    let ff = y2 * i22;
    let ee = (y1 - r12 * ff) * i11;
    let dd = ((y0 - r01 * ee) - r02 * ff) * i00;

    let r2 = (dd * dd + ee * ee) / 4.0 - ff;
    if !(dd.is_finite() && ee.is_finite() && ff.is_finite() && r2.is_finite() && r2 > 0.0) {
        return circle(c.get()?, d);
    }

    let y_sq = (y0 * y0 + y1 * y1) + y2 * y2;
    let res2 = g33 - y_sq;
    let residual = if need_residual {
        let r = if res2.is_finite() && res2 > 1e-10 * m.s2 {
            f::sqrt(res2)?
        } else {
            kasa_residual_soa(soa, e1, e2, dd, ee, ff)?
        };
        if !r.is_finite() {
            return circle(c.get()?, d);
        }
        r
    } else {
        if !res2.is_finite() {
            return circle(c.get()?, d);
        }
        0.0
    };
    Ok(Some(Circle { e1, e2, centre: [-dd / 2.0, -ee / 2.0], r: f::sqrt(r2)?, residual }))
}

/// Fast Kasa algebraic circle for `PreparedCylinder` (used by fixed-direction fits and Rule 9 in `ls_cyl`).
pub(crate) fn kasa_prepared(prep: &PreparedCylinder, d: V3) -> Result<Option<Kasa>, FitError> {
    let soa = Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
    let mut cref = CentredRef::Lazy { map: prep.map, soa, cache: None };
    Ok(circle_from_moments(&mut cref, soa, prep.moments.as_ref(), d, false)?.map(|k| (k.e1, k.e2, k.centre, k.r)))
}

/// The direction that is most nearly square to all of the unit normals: the axis of a cylinder that has them.
pub(crate) fn least_axis(normals: &[f64]) -> Result<V3, FitError> {
    Ok(shape_of_rows(normals)?.axes[2])
}

/// The start specification about a known axis (centred, scaled units): through `p`, the foot of the
/// centroid, along the unit direction `d`, with radius `r`. No candidate is evaluated.
pub(crate) fn cylinder_start_on(
    prep: &PreparedCylinder,
    seed: u64,
    p: V3,
    d: V3,
    r: f64,
) -> Result<AxialStart, FitError> {
    let soa = Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
    let mut cref = CentredRef::Lazy { map: prep.map, soa, cache: None };
    let (e1, e2) = basis(d)?;
    let k = Circle { e1, e2, centre: [red::dot(&p, &e1)?, red::dot(&p, &e2)?], r, residual: 0.0 };
    let rms = prep.map.inverse_length(radial_rms_soa(&mut cref, soa, &k, d)?)?;
    let r = prep.map.inverse_length(r)?;
    Ok(AxialStart {
        primitive: Primitive::Cylinder,
        frame: frame_of_map(&prep.map, d, &k)?,
        spec: spec(vec![0.0, 0.0, 0.0, 0.0, r], rms, seed, STREAM_CYLINDER, &[])?,
        candidates: Vec::new(),
        selected: 0,
        rms_radius: rms,
        apex: None,
    })
}

/// Step 4 for the unit direction `d`; `None` when degenerate.
fn circle(c: &Centred, d: V3) -> Result<Option<Circle>, FitError> {
    let (e1, e2) = basis(d)?;
    let xyz = c.xyz();
    let r = tsqr::<4, _>(c.len(), |i, out| {
        let q = point(xyz, i)?;
        let (u, v) = (red::dot(&q, &e1)?, red::dot(&q, &e2)?);
        *out = [u, v, 1.0, -(u * u + v * v)];
        Ok(())
    })?;
    let a = Mat::from_rows(&[[r[0][0], r[0][1], r[0][2]], [r[1][0], r[1][1], r[1][2]], [r[2][0], r[2][1], r[2][2]]])?;
    let sol = match lstsq(&a, &[r[0][3], r[1][3], r[2][3]], DEFAULT_RANK_TOL) {
        Ok(s) => s,
        Err(e) if fid_num::la::LaError::of(&e).is_some() => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if sol.diag.rank < 3 {
        return Ok(None);
    }
    let (dd, ee, ff) = (sol.x[0], sol.x[1], sol.x[2]);
    let centre = [-dd / 2.0, -ee / 2.0];
    let r2 = (dd * dd + ee * ee) / 4.0 - ff;
    if !(r2.is_finite() && r2 > 0.0) {
        return Ok(None);
    }
    Ok(Some(Circle { e1, e2, centre, r: f::sqrt(r2)?, residual: r[3][3].abs() }))
}

/// Pattern search on the cylinder circle score using the O(1) 35-moment evaluator.
fn refine_circle_moments(
    c: &mut CentredRef<'_>,
    soa: Soa<'_>,
    moments: Option<&Moments35>,
    mut d: V3,
    mut k: Circle,
) -> Result<(V3, Circle), FitError> {
    for &h in &REFINE_STEPS {
        for _ in 0..REFINE_MOVES {
            let (e1, e2) = (k.e1, k.e2);
            let mut best: Option<(V3, Circle)> = None;
            for (e, sg) in [(e1, 1.0), (e1, -1.0), (e2, 1.0), (e2, -1.0)] {
                let t = sg * h;
                let nd = unit_dir_fast([d[0] + t * e[0], d[1] + t * e[1], d[2] + t * e[2]])?;
                if let Some(nk) = circle_from_moments(c, soa, moments, nd, true)? {
                    let better = match &best {
                        None => true,
                        Some((_, b)) => f::total_cmp(nk.residual, b.residual)? == Ordering::Less,
                    };
                    if better {
                        best = Some((nd, nk));
                    }
                }
            }
            match best {
                Some((nd, nk)) if f::total_cmp(nk.residual, k.residual)? == Ordering::Less => {
                    d = nd;
                    k = nk;
                }
                _ => break,
            }
        }
    }
    Ok((d, k))
}

/// Ranks scored cylinder candidates and refines the best [`REFINED`] using the moment evaluator.
fn refine_best_circle_moments(
    c: &mut CentredRef<'_>,
    soa: Soa<'_>,
    moments: Option<&Moments35>,
    scored_dirs: &mut [(usize, V3, Circle)],
) -> Result<(usize, V3, Circle), FitError> {
    for k in 1..scored_dirs.len() {
        let mut p = k;
        while p > 0 && f::total_cmp(scored_dirs[p].2.residual, scored_dirs[p - 1].2.residual)? == Ordering::Less {
            scored_dirs.swap(p, p - 1);
            p -= 1;
        }
    }
    let mut best: Option<(usize, V3, Circle)> = None;
    for &(idx, d, k) in scored_dirs.iter().take(REFINED) {
        let (rd, rk) = refine_circle_moments(c, soa, moments, d, k)?;
        let better = match &best {
            None => true,
            Some((_, _, b)) => f::total_cmp(rk.residual, b.residual)? == Ordering::Less,
        };
        if better {
            best = Some((idx, rd, rk));
        }
    }
    best.ok_or(FitError::IllConditioned { cond: None })
}

/// Step 5b: pattern search on the algebraic residual from the selected direction `d`. For each
/// step `h` of [`REFINE_STEPS`] (radians, as tangent offsets): with the basis of the current
/// direction, the four neighbours `unit(d + h e1)`, `unit(d - h e1)`, `unit(d + h e2)`,
/// `unit(d - h e2)` are evaluated in that order; the one with the lowest residual (total order,
/// ties to the earlier) replaces the current direction if it is strictly lower, and the step is
/// repeated (at most [`REFINE_MOVES`] moves per step); otherwise the next, smaller step follows.
/// Degenerate neighbours are skipped.
fn refine(c: &Centred, mut d: V3, mut k: Circle, model: Model) -> Result<(V3, Circle), FitError> {
    for &h in &REFINE_STEPS {
        for _ in 0..REFINE_MOVES {
            let (e1, e2) = (k.e1, k.e2);
            let mut best: Option<(V3, Circle)> = None;
            for (e, sg) in [(e1, 1.0), (e1, -1.0), (e2, 1.0), (e2, -1.0)] {
                let t = sg * h;
                let nd = unit_direction([d[0] + t * e[0], d[1] + t * e[1], d[2] + t * e[2]])?;
                if let Some(nk) = fit(c, nd, model)? {
                    let better = match &best {
                        None => true,
                        Some((_, b)) => f::total_cmp(nk.residual, b.residual)? == Ordering::Less,
                    };
                    if better {
                        best = Some((nd, nk));
                    }
                }
            }
            match best {
                Some((nd, nk)) if f::total_cmp(nk.residual, k.residual)? == Ordering::Less => {
                    d = nd;
                    k = nk;
                }
                _ => break,
            }
        }
    }
    Ok((d, k))
}

/// Steps 2 and 5: the candidates, the index the primary was refined from and the primary.
fn axis_candidates(
    pts: &PointsView<'_>,
    c: &Centred,
    model: Model,
) -> Result<(Vec<Candidate>, usize, V3, Circle), FitError> {
    let mut dirs: Vec<(CandidateSource, V3)> = Vec::with_capacity(17);
    if let Some(normals) = pts.normals() {
        dirs.push((CandidateSource::Normals, shape_of_rows(normals)?.axes[2]));
    }
    let shape = data_shape(c)?;
    for (k, &a) in shape.axes.iter().enumerate() {
        dirs.push((CandidateSource::Principal(k as u8), a));
    }
    for (k, l) in LATTICE.iter().enumerate() {
        dirs.push((CandidateSource::Lattice(k as u8), unit_direction(*l)?));
    }
    let mut cands = Vec::with_capacity(dirs.len());
    let mut scored_dirs: Vec<(usize, V3, Circle)> = Vec::with_capacity(dirs.len());
    for (idx, (source, d)) in dirs.into_iter().enumerate() {
        let scored = fit(c, d, model)?;
        cands.push(Candidate { source, direction: d, residual: scored.map(|k| k.residual) });
        if let Some(k) = scored {
            scored_dirs.push((idx, d, k));
        }
    }
    let (sel, d, k) = refine_best(c, scored_dirs, model)?;
    Ok((cands, sel, d, k))
}

/// Steps 2 and 5 for cylinders using precomputed `DataShape`, SoA buffers, and `Moments35`.
fn cylinder_axis_candidates(
    pts: &PointsView<'_>,
    c: &mut CentredRef<'_>,
    shape: &DataShape,
    soa: Soa<'_>,
    moments: Option<&Moments35>,
) -> Result<(Vec<Candidate>, usize, V3, Circle), FitError> {
    let mut dirs = [(CandidateSource::Normals, [0.0; 3]); 17];
    let mut n_dirs = 0usize;
    if let Some(normals) = pts.normals() {
        dirs[n_dirs] = (CandidateSource::Normals, shape_of_rows(normals)?.axes[2]);
        n_dirs += 1;
    }
    for (k, &a) in shape.axes.iter().enumerate() {
        dirs[n_dirs] = (CandidateSource::Principal(k as u8), a);
        n_dirs += 1;
    }
    for (k, &l) in LATTICE_UNIT.iter().enumerate() {
        dirs[n_dirs] = (CandidateSource::Lattice(k as u8), l);
        n_dirs += 1;
    }
    let mut cands = alloc_vec(n_dirs)?;
    const ZERO_CIRCLE: Circle = Circle { e1: [0.0; 3], e2: [0.0; 3], centre: [0.0; 2], r: 0.0, residual: 0.0 };
    let mut scored_dirs = [(0usize, [0.0; 3], ZERO_CIRCLE); 17];
    let mut n_scored = 0usize;
    for (idx, &(source, d)) in dirs[..n_dirs].iter().enumerate() {
        let scored = circle_from_moments(c, soa, moments, d, true)?;
        cands.push(Candidate { source, direction: d, residual: scored.map(|k| k.residual) });
        if let Some(k) = scored {
            scored_dirs[n_scored] = (idx, d, k);
            n_scored += 1;
        }
    }
    let (sel, d, k) = refine_best_circle_moments(c, soa, moments, &mut scored_dirs[..n_scored])?;
    Ok((cands, sel, d, k))
}

/// Steps 5 and 7: ranks the scored candidates `(index, direction, score)` by score (a stable
/// insertion sort in total order, so ties keep the candidate order), refines each of the
/// [`REFINED`] best-ranked and returns the lowest refined score (ties to the better-ranked
/// candidate) with the index of the candidate it was refined from. None scored is
/// [`FitError::IllConditioned`] `{ cond: None }`.
fn refine_best(
    c: &Centred,
    mut scored_dirs: Vec<(usize, V3, Circle)>,
    model: Model,
) -> Result<(usize, V3, Circle), FitError> {
    for k in 1..scored_dirs.len() {
        let mut p = k;
        while p > 0 && f::total_cmp(scored_dirs[p].2.residual, scored_dirs[p - 1].2.residual)? == Ordering::Less {
            scored_dirs.swap(p, p - 1);
            p -= 1;
        }
    }
    let mut best: Option<(usize, V3, Circle)> = None;
    for &(idx, d, k) in scored_dirs.iter().take(REFINED) {
        let (rd, rk) = refine(c, d, k, model)?;
        let better = match &best {
            None => true,
            Some((_, _, b)) => f::total_cmp(rk.residual, b.residual)? == Ordering::Less,
        };
        if better {
            best = Some((idx, rd, rk));
        }
    }
    best.ok_or(FitError::IllConditioned { cond: None })
}

/// The circle centre `u_c e1 + v_c e2` in the centred frame (step 8).
fn centre_point(k: &Circle) -> V3 {
    let mut p = [0.0; 3];
    for (j, pj) in p.iter_mut().enumerate() {
        *pj = k.centre[0] * k.e1[j] + k.centre[1] * k.e2[j];
    }
    p
}

/// The frame of a circle along `d` (centred frame), mapped to SI (step 8).
fn frame_of_map(map: &Normalisation, d: V3, k: &Circle) -> Result<AxisFrame, FitError> {
    Ok(AxisFrame { point: map.inverse(centre_point(k))?, axis: d, e1: k.e1, e2: k.e2 })
}

/// The frame of a circle along `d` (centred frame), mapped to SI (step 8).
fn frame_of(c: &Centred, d: V3, k: &Circle) -> Result<AxisFrame, FitError> {
    frame_of_map(c.map(), d, k)
}

/// RMS distance of the centred points to the line through `p` with unit direction `d`
/// (centred units), with the per-point `t_i` and `rho_i`.
fn radial(c: &Centred, p: V3, d: V3) -> Result<(Vec<f64>, Vec<f64>, f64), FitError> {
    let xyz = c.xyz();
    let n = c.len();
    let mut ts = Vec::with_capacity(n);
    let mut rhos = Vec::with_capacity(n);
    for i in 0..n {
        let q = point(xyz, i)?;
        let w = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
        let t = red::dot(&w, &d)?;
        let perp = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
        ts.push(t);
        rhos.push(red::norm2(&perp)?);
    }
    let rms = red::norm2(&rhos)? / f::sqrt(n as f64)?;
    Ok((ts, rhos, rms))
}

/// Zero-allocation RMS radial distance to the axis line `(centre, e1, e2)` in centred units,
/// computed directly from SoA buffers in deterministic `MOMENT_BLOCK` order (falling back to
/// `radial` if any intermediate overflows).
fn radial_rms_soa(c: &mut CentredRef<'_>, soa: Soa<'_>, k: &Circle, d: V3) -> Result<f64, FitError> {
    let n = soa.x.len();
    let (e1x, e1y, e1z) = (k.e1[0], k.e1[1], k.e1[2]);
    let (e2x, e2y, e2z) = (k.e2[0], k.e2[1], k.e2[2]);
    let (uc, vc) = (k.centre[0], k.centre[1]);
    let mut tree = MomentTree::<1>::new();
    let mut idx = 0usize;
    while idx < n {
        let end = if n - idx < MOMENT_BLOCK { n } else { idx + MOMENT_BLOCK };
        let (cx, rx) = soa.x[idx..end].as_chunks::<2>();
        let (cy, ry) = soa.y[idx..end].as_chunks::<2>();
        let (cz, rz) = soa.z[idx..end].as_chunks::<2>();
        let mut s0 = 0.0_f64;
        let mut s1 = 0.0_f64;
        for ((px, py), pz) in cx.iter().zip(cy).zip(cz) {
            let du0 = (px[0] * e1x + py[0] * e1y + pz[0] * e1z) - uc;
            let dv0 = (px[0] * e2x + py[0] * e2y + pz[0] * e2z) - vc;
            s0 += du0 * du0 + dv0 * dv0;

            let du1 = (px[1] * e1x + py[1] * e1y + pz[1] * e1z) - uc;
            let dv1 = (px[1] * e2x + py[1] * e2y + pz[1] * e2z) - vc;
            s1 += du1 * du1 + dv1 * dv1;
        }
        if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
            let du0 = (x0 * e1x + y0 * e1y + z0 * e1z) - uc;
            let dv0 = (x0 * e2x + y0 * e2y + z0 * e2z) - vc;
            s0 += du0 * du0 + dv0 * dv0;
        }
        tree.push([s0 + s1]);
        idx = end;
    }
    let sum_sq = tree.finish()[0];
    if sum_sq.is_finite() && sum_sq > 0.0 {
        Ok(f::sqrt(sum_sq / n as f64)?)
    } else {
        Ok(radial(c.get()?, centre_point(k), d)?.2)
    }
}

/// The numbers of at most `most` of `n` points, ascending: one from each of so many equal runs, at a place that
/// changes from run to run. An even stride would take the points of one scan line only when the lines of a
/// scan take turns.
pub(crate) fn some_of(n: usize, most: usize) -> Result<Vec<usize>, NumError> {
    let run = n.div_ceil(if most > 0 { most } else { 1 });
    if run < 2 {
        return Ok((0..n).collect());
    }
    let mut cursor = Cursor::new(Address { seed: 0, stream: SOME_STREAM }, 0);
    let mut out = Vec::with_capacity(n / run + 1);
    for first in (0..n).step_by(run) {
        let left = if n - first < run { n - first } else { run };
        out.push(first + cursor.below(left as u64)? as usize);
    }
    Ok(out)
}

/// The stream of [`some_of`].
const SOME_STREAM: u64 = 21;

fn spec(primary: Vec<f64>, rms: f64, seed: u64, stream: u64, angle_params: &[usize]) -> Result<StartSpec, FitError> {
    let t15 = f::tan(core::f64::consts::PI / 12.0)?;
    let n = primary.len();
    let mut half_widths = vec![0.0; n];
    let mut tolerances = vec![AGREEMENT_TOL * rms; n];
    half_widths[0] = t15;
    half_widths[1] = t15;
    half_widths[2] = POSITION_BOX * rms;
    half_widths[3] = POSITION_BOX * rms;
    tolerances[0] = AGREEMENT_TOL;
    tolerances[1] = AGREEMENT_TOL;
    for &k in angle_params {
        if let Some(t) = tolerances.get_mut(k) {
            *t = AGREEMENT_TOL;
        }
    }
    Ok(StartSpec { primary, half_widths, count: DEFAULT_COUNT, seed, stream, tolerances })
}

/// Builds the cylinder start from a pre-validated [`PreparedCylinder`], reusing its normalisation,
/// SoA buffers, 35 moments, and principal axes.
pub(crate) fn cylinder_start_prepared(
    pts: &PointsView<'_>,
    prep: &PreparedCylinder,
    seed: u64,
) -> Result<AxialStart, FitError> {
    let soa = Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
    let mut cref = CentredRef::Lazy { map: prep.map, soa, cache: None };
    let (candidates, selected, d, k) =
        cylinder_axis_candidates(pts, &mut cref, &prep.deg.shape, soa, prep.moments.as_ref())?;
    let frame = frame_of_map(&prep.map, d, &k)?;
    let rms_c = radial_rms_soa(&mut cref, soa, &k, d)?;
    let rms = prep.map.inverse_length(rms_c)?;
    let r = prep.map.inverse_length(k.r)?;
    let spec = spec(vec![0.0, 0.0, 0.0, 0.0, r], rms, seed, STREAM_CYLINDER, &[])?;
    Ok(AxialStart { primitive: Primitive::Cylinder, frame, spec, candidates, selected, rms_radius: rms, apex: None })
}

/// Builds the cylinder start from already-validated `(c, deg)` without re-running
/// [`check_points`] or [`data_shape`].
#[allow(dead_code)]
pub(crate) fn cylinder_start_centred(
    pts: &PointsView<'_>,
    c: &Centred,
    deg: &Degeneracy,
    seed: u64,
) -> Result<AxialStart, FitError> {
    let (qx, qy, qz, moments) = extract_soa_and_moments(c)?;
    let soa = Soa { x: &qx, y: &qy, z: &qz };
    let mut cref = CentredRef::Borrowed(c);
    let (candidates, selected, d, k) = cylinder_axis_candidates(pts, &mut cref, &deg.shape, soa, moments.as_ref())?;
    let frame = frame_of(c, d, &k)?;
    let rms_c = radial_rms_soa(&mut cref, soa, &k, d)?;
    let rms = c.map().inverse_length(rms_c)?;
    let r = c.map().inverse_length(k.r)?;
    let spec = spec(vec![0.0, 0.0, 0.0, 0.0, r], rms, seed, STREAM_CYLINDER, &[])?;
    Ok(AxialStart { primitive: Primitive::Cylinder, frame, spec, candidates, selected, rms_radius: rms, apex: None })
}

/// The cylinder start (REQ-KRN.LSQ.INIT-001, -002, -005, -006): parameters `[a, b, u, v, r]`.
///
/// # Errors
///
/// [`FitError::TooFewPoints`] below 5 points, [`FitError::Collinear`] / [`FitError::Coplanar`]
/// for degenerate data, [`FitError::IllConditioned`] `{ cond: None }` when every candidate is
/// degenerate (REQ-006), and numeric errors.
pub fn cylinder_start(pts: &PointsView<'_>, seed: u64) -> Result<AxialStart, FitError> {
    let prep = prepare_cylinder_cloud(pts, &Thresholds::default())?;
    cylinder_start_prepared(pts, &prep, seed)
}

/// The cone start (REQ-KRN.LSQ.INIT-003, -005, -006): parameters
/// `[a, b, u, v, r_ref, half_angle]`, `r_ref` the radius at the frame point (mid-height).
///
/// # Errors
///
/// As [`cylinder_start`] (below 6 points), and [`FitError::IllConditioned`] when the radius at
/// mid-height is not positive.
pub fn cone_start(pts: &PointsView<'_>, seed: u64) -> Result<AxialStart, FitError> {
    let (c, _) = check_points(Primitive::Cone, pts, &Thresholds::default())?;
    let (candidates, selected, d, k) = axis_candidates(pts, &c, Model::Cone)?;
    let p = centre_point(&k);
    let (ts, rhos, rms_c) = radial(&c, p, d)?;
    let r = tsqr::<3, _>(c.len(), |i, out| {
        *out = [
            1.0,
            *ts.get(i).ok_or(FitError::BadLength { len: ts.len() })?,
            *rhos.get(i).ok_or(FitError::BadLength { len: rhos.len() })?,
        ];
        Ok(())
    })?;
    let a = Mat::from_rows(&[[r[0][0], r[0][1]], [r[1][0], r[1][1]]])?;
    let sol = lstsq(&a, &[r[0][2], r[1][2]], DEFAULT_RANK_TOL)?;
    let (r_ref_c, mut s) = (sol.x[0], sol.x[1]);
    if !(r_ref_c.is_finite() && r_ref_c > 0.0 && s.is_finite()) {
        return Err(FitError::IllConditioned { cond: None });
    }
    let mut frame = frame_of(&c, d, &k)?;
    if s < 0.0 {
        s = -s;
        frame.axis = [-d[0] + 0.0, -d[1] + 0.0, -d[2] + 0.0];
        frame.e2 = [-frame.e2[0] + 0.0, -frame.e2[1] + 0.0, -frame.e2[2] + 0.0];
    }
    let half_angle = f::atan(s)?;
    let r_ref = c.map().inverse_length(r_ref_c)?;
    let apex = if s > 0.0 {
        let back = r_ref / s;
        let ax = frame.axis;
        Some([frame.point[0] - back * ax[0], frame.point[1] - back * ax[1], frame.point[2] - back * ax[2]])
    } else {
        None
    };
    let rms = c.map().inverse_length(rms_c)?;
    let spec = spec(vec![0.0, 0.0, 0.0, 0.0, r_ref, half_angle], rms, seed, STREAM_CONE, &[5])?;
    Ok(AxialStart { primitive: Primitive::Cone, frame, spec, candidates, selected, rms_radius: rms, apex })
}

/// The torus start (REQ-KRN.LSQ.INIT-004, -005, -006): parameters `[a, b, u, v, R, r]`.
///
/// # Errors
///
/// As [`cylinder_start`] (below 7 points): [`FitError::IllConditioned`] `{ cond: None }` when
/// the fixed-axis torus fit is degenerate for every candidate direction (or, which the refinement
/// rules out in practice, at the refined axis).
pub fn torus_start(pts: &PointsView<'_>, seed: u64) -> Result<AxialStart, FitError> {
    let (c, deg) = check_points(Primitive::Torus, pts, &Thresholds::default())?;
    let mut candidates = Vec::with_capacity(16);
    let mut scored_dirs: Vec<(usize, V3, Circle)> = Vec::with_capacity(16);
    let mut dirs: Vec<(CandidateSource, V3)> = Vec::with_capacity(16);
    for k in [2_usize, 1, 0] {
        dirs.push((CandidateSource::Principal(k as u8), deg.shape.axes[k]));
    }
    for (k, l) in LATTICE.iter().enumerate() {
        dirs.push((CandidateSource::Lattice(k as u8), unit_direction(*l)?));
    }
    for (idx, (source, d)) in dirs.into_iter().enumerate() {
        let scored = fit(&c, d, Model::Torus)?;
        candidates.push(Candidate { source, direction: d, residual: scored.map(|t| t.residual) });
        if let Some(t) = scored {
            scored_dirs.push((idx, d, t));
        }
    }
    let (selected, d, _) = refine_best(&c, scored_dirs, Model::Torus)?;
    let t = tube(&c, d)?.ok_or(FitError::IllConditioned { cond: None })?;
    let k = t.k;
    let minor_c = f::sqrt(t.s)?;
    let rms_c = red::norm2(&t.rho)? / f::sqrt(c.len() as f64)?;
    // The frame point is the torus centre: the circle centre lifted to the tube-centre plane.
    let mut frame = frame_of(&c, d, &k)?;
    let lift = c.map().inverse_length(t.h0)?;
    for j in 0..3 {
        frame.point[j] += lift * d[j];
    }
    let (major, minor, rms) =
        (c.map().inverse_length(k.r)?, c.map().inverse_length(minor_c)?, c.map().inverse_length(rms_c)?);
    let spec = spec(vec![0.0, 0.0, 0.0, 0.0, major, minor], rms, seed, STREAM_TORUS, &[])?;
    Ok(AxialStart { primitive: Primitive::Torus, frame, spec, candidates, selected, rms_radius: rms, apex: None })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn lattice_is_thirteen_directions_up_to_sign() {
        for (i, a) in LATTICE.iter().enumerate() {
            let first = a.iter().find(|x| **x != 0.0).copied().unwrap();
            assert!(first > 0.0);
            for b in &LATTICE[i + 1..] {
                let neg = [-b[0], -b[1], -b[2]];
                assert!(a != b && *a != neg);
            }
        }
    }

    /// REQ-006: every candidate degenerate is `IllConditioned { cond: None }`, for every model.
    /// From valid input this is unreachable for the circle score (rank-3 data has a candidate
    /// whose projections have rank 3, and the Kasa `r^2` of rank-3 projections is a mean of
    /// squares), so the selection rule is tested with no scored candidate.
    #[test]
    fn all_degenerate_is_ill_conditioned() {
        let xyz = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        let c = Centred::new(&PointsView::new(&xyz, None).unwrap()).unwrap();
        let (qx, qy, qz, moments) = extract_soa_and_moments(&c).unwrap();
        let soa = Soa { x: &qx, y: &qy, z: &qz };
        let mut cref = CentredRef::Borrowed(&c);
        assert_eq!(
            refine_best_circle_moments(&mut cref, soa, moments.as_ref(), &mut []).unwrap_err(),
            FitError::IllConditioned { cond: None }
        );
        for model in [Model::Cone, Model::Torus] {
            assert_eq!(refine_best(&c, Vec::new(), model).unwrap_err(), FitError::IllConditioned { cond: None });
        }
    }

    #[test]
    fn lattice_unit_matches_unit_direction_bits() {
        for (i, &l) in LATTICE.iter().enumerate() {
            let expected = unit_direction(l).unwrap();
            for k in 0..3 {
                assert_eq!(LATTICE_UNIT[i][k].to_bits(), expected[k].to_bits(), "LATTICE[{i}][{k}]");
            }
        }
    }

    #[test]
    fn direct_prepare_matches_centred_and_moments_bits() {
        let make_cloud = |n: usize, r: f64, len: f64, off: [f64; 3]| {
            let mut xyz = Vec::with_capacity(n * 3);
            for i in 0..n {
                let th = (i as f64) * (core::f64::consts::TAU * 7.0 / (n as f64));
                let z = -0.5 * len + ((i as f64) / ((n - 1) as f64)) * len;
                xyz.push(off[0] + r * fid_num::f::cos(th).unwrap());
                xyz.push(off[1] + r * fid_num::f::sin(th).unwrap());
                xyz.push(off[2] + z);
            }
            xyz
        };
        let cases = [
            // Normal scale, > MOMENT_BLOCK
            make_cloud(600, 0.0125, 0.08, [0.055, 0.031, -0.024]),
            // Large offset (1 km) with tiny cylinder
            make_cloud(300, 0.01, 0.04, [1_000.0, -2_000.0, 500.0]),
            // Tiny scale (sub-nanometre)
            make_cloud(120, 1e-12, 5e-12, [0.0, 0.0, 0.0]),
            // Near power-of-two RMS boundary (forces boundary check / fallback)
            make_cloud(64, 1.0, 0.001, [0.0, 0.0, 0.0]),
        ];
        for (idx, xyz) in cases.iter().enumerate() {
            let view = PointsView::new(xyz, None).unwrap();
            let prep = prepare_cylinder_cloud(&view, &Thresholds::default()).unwrap();
            let ref_c = Centred::new(&view).unwrap();
            let (rx, ry, rz, ref_m) = extract_soa_and_moments(&ref_c).unwrap();
            assert_eq!(prep.map.scale_exp(), ref_c.map().scale_exp(), "case {idx} exp");
            for k in 0..3 {
                assert_eq!(prep.map.centroid()[k].to_bits(), ref_c.map().centroid()[k].to_bits(), "case {idx} c[{k}]");
            }
            assert_eq!(prep.qx.len(), rx.len());
            for i in 0..rx.len() {
                assert_eq!(prep.qx[i].to_bits(), rx[i].to_bits(), "case {idx} qx[{i}]");
                assert_eq!(prep.qy[i].to_bits(), ry[i].to_bits(), "case {idx} qy[{i}]");
                assert_eq!(prep.qz[i].to_bits(), rz[i].to_bits(), "case {idx} qz[{i}]");
            }
            let (pm, rm) = (prep.moments.unwrap(), ref_m.unwrap());
            for k in 0..3 {
                assert_eq!(pm.m1[k].to_bits(), rm.m1[k].to_bits(), "case {idx} m1[{k}]");
            }
            for k in 0..6 {
                assert_eq!(pm.m2[k].to_bits(), rm.m2[k].to_bits(), "case {idx} m2[{k}]");
            }
            for k in 0..10 {
                assert_eq!(pm.m3[k].to_bits(), rm.m3[k].to_bits(), "case {idx} m3[{k}]");
            }
            for k in 0..15 {
                assert_eq!(pm.m4[k].to_bits(), rm.m4[k].to_bits(), "case {idx} m4[{k}]");
            }
        }
    }

    #[test]
    fn basis_is_orthonormal() {
        for l in LATTICE {
            let d = unit_direction(l).unwrap();
            let (e1, e2) = basis(d).unwrap();
            let dot = |x: V3, y: V3| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
            assert!(dot(e1, d).abs() < 1e-15 && dot(e2, d).abs() < 1e-15 && dot(e1, e2).abs() < 1e-15);
            assert!((dot(e1, e1) - 1.0).abs() < 1e-15 && (dot(e2, e2) - 1.0).abs() < 1e-15);
            // right-handed: e1 x e2 = d
            let c = cross(e1, e2);
            assert!((0..3).all(|k| (c[k] - d[k]).abs() < 1e-15));
        }
    }

    #[test]
    fn moments_kasa_matches_tsqr_circle() {
        let mut xyz = Vec::with_capacity(60 * 3);
        for iz in 0..5 {
            let z = -0.02 + (iz as f64) * 0.01;
            for k in 0..12 {
                let th = (k as f64) * (core::f64::consts::TAU / 12.0);
                let r = 0.015 + if (k + iz) % 2 == 0 { 5e-5 } else { -5e-5 };
                xyz.push(0.03 + r * fid_num::f::cos(th).unwrap());
                xyz.push(-0.02 + r * fid_num::f::sin(th).unwrap());
                xyz.push(z);
            }
        }
        let view = PointsView::new(&xyz, None).unwrap();
        let prep = prepare_cylinder_cloud(&view, &Thresholds::default()).unwrap();
        let prep_c = prep.to_centred().unwrap();
        let soa = Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
        let mut cref = CentredRef::Borrowed(&prep_c);
        for l in LATTICE {
            let d = unit_direction(l).unwrap();
            let exact = circle(&prep_c, d).unwrap();
            let fast = circle_from_moments(&mut cref, soa, prep.moments.as_ref(), d, true).unwrap();
            assert_eq!(exact.is_some(), fast.is_some(), "presence mismatch for {l:?}");
            if let (Some(e), Some(f)) = (exact, fast) {
                assert!((e.r - f.r).abs() < 1e-11, "r mismatch for {l:?}");
                assert!((e.centre[0] - f.centre[0]).abs() < 1e-11);
                assert!((e.centre[1] - f.centre[1]).abs() < 1e-11);
                assert!((e.residual - f.residual).abs() <= 1e-10 * (1.0 + e.residual));
            }
        }
        let s1 = cylinder_start(&view, 99).unwrap();
        let s2 = cylinder_start_centred(&view, &prep_c, &prep.deg, 99).unwrap();
        assert_eq!(s1.selected, s2.selected);
        assert_eq!(s1.frame.axis, s2.frame.axis);
        assert_eq!(s1.spec.primary, s2.spec.primary);
    }

    #[test]
    fn moments_kasa_falls_back_cleanly_on_slender_cylinders() {
        // Defensive checks on `basis_fast`: non-finite d fails closed; e2 is unit-length.
        assert!(basis_fast([1.0, 0.0, f64::NAN]).is_err());
        let tilted_raw = [0.3_f64, -0.4, 0.8660254037844386];
        let tilted_n = fid_num::f::sqrt(
            tilted_raw[0] * tilted_raw[0] + tilted_raw[1] * tilted_raw[1] + tilted_raw[2] * tilted_raw[2],
        )
        .unwrap();
        let tilted = [tilted_raw[0] / tilted_n, tilted_raw[1] / tilted_n, tilted_raw[2] / tilted_n];
        let (te1, te2) = basis_fast(tilted).unwrap();
        let e2_norm2 = te2[0] * te2[0] + te2[1] * te2[1] + te2[2] * te2[2];
        assert!((e2_norm2 - 1.0).abs() < 1e-15, "e2 norm2={e2_norm2}");
        let e12_dot = te1[0] * te2[0] + te1[1] * te2[1] + te1[2] * te2[2];
        assert!(e12_dot.abs() < 1e-15, "e1.e2={e12_dot}");

        let next_unit = |state: &mut u64| -> f64 {
            *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = *state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            let u = ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
            2.0 * u - 1.0
        };

        let diag_n = fid_num::f::sqrt(3.0).unwrap();
        let diag = [1.0 / diag_n, 1.0 / diag_n, 1.0 / diag_n];
        let axes = [tilted, diag, [0.0, 0.0, 1.0]];
        let radius = 0.001_f64;

        // Slender cylinders L/R in [100 .. 20000], clean and 1e-3 * r noisy.
        for &d in &axes {
            let (e1, e2) = basis_fast(d).unwrap();
            for &aspect in &[100.0_f64, 300.0, 1000.0, 5000.0, 20000.0] {
                let length = aspect * radius;
                for &noise_rel in &[0.0_f64, 1e-3] {
                    let mut rng = 0x51E0_0001_u64 ^ aspect.to_bits() ^ noise_rel.to_bits();
                    let mut xyz = Vec::with_capacity(200 * 3);
                    for iz in 0..20 {
                        let t = -0.5 * length + (iz as f64) * (length / 19.0);
                        for k in 0..10 {
                            let th = (k as f64) * (core::f64::consts::TAU / 10.0);
                            let ct = fid_num::f::cos(th).unwrap();
                            let st = fid_num::f::sin(th).unwrap();
                            let r = radius * (1.0 + noise_rel * next_unit(&mut rng));
                            for c in 0..3 {
                                xyz.push(t * d[c] + r * (ct * e1[c] + st * e2[c]));
                            }
                        }
                    }
                    let view = PointsView::new(&xyz, None).unwrap();
                    let prep = prepare_cylinder_cloud(&view, &Thresholds::default()).unwrap();
                    let prep_c = prep.to_centred().unwrap();
                    let start = cylinder_start_prepared(&view, &prep, 0).unwrap();
                    let c0 = &start.candidates[0];
                    let exact0 = circle(&prep_c, c0.direction).unwrap().unwrap();
                    let got0 = c0.residual.unwrap();
                    let err0 = (got0 - exact0.residual).abs();
                    assert!(
                        err0 <= 1e-10 * exact0.residual + 1e-15,
                        "aspect={aspect} noise={noise_rel}: got={got0:e} exact={:e}",
                        exact0.residual
                    );

                    // Verify top-1 candidate ranking matches exact TSQR on the noisy L/R=1000..5000 cases.
                    if noise_rel > 0.0 && (aspect == 1000.0 || aspect == 5000.0) {
                        let mut best_got = (usize::MAX, f64::INFINITY);
                        let mut best_exact = (usize::MAX, f64::INFINITY);
                        for (idx, cand) in start.candidates.iter().enumerate() {
                            let exact = circle(&prep_c, cand.direction).unwrap();
                            assert_eq!(cand.residual.is_some(), exact.is_some());
                            if let (Some(gr), Some(ek)) = (cand.residual, exact) {
                                let err = (gr - ek.residual).abs();
                                assert!(
                                    err <= 1e-10 * ek.residual + 1e-15,
                                    "cand[{idx}] aspect={aspect}: got={gr:e} exact={:e}",
                                    ek.residual
                                );
                                if gr < best_got.1 {
                                    best_got = (idx, gr);
                                }
                                if ek.residual < best_exact.1 {
                                    best_exact = (idx, ek.residual);
                                }
                            }
                        }
                        assert_eq!(best_got.0, best_exact.0, "ranking flip at aspect={aspect}");
                    }
                }
            }
        }

        // Asymmetric needle (R/L = 1e-4, skewed axial distribution z = L * (f^2 - 1/3)).
        let (ne1, ne2) = basis_fast(tilted).unwrap();
        let needle_l = 1.0_f64;
        let needle_r = 1e-4_f64;
        let mut needle_xyz = Vec::with_capacity(400 * 3);
        for i in 0..400 {
            let f_u = (i as f64) / 399.0;
            let t = needle_l * (f_u * f_u - 1.0 / 3.0);
            let th = ((i % 20) as f64) * (core::f64::consts::TAU / 20.0);
            let ct = fid_num::f::cos(th).unwrap();
            let st = fid_num::f::sin(th).unwrap();
            for c in 0..3 {
                needle_xyz.push(t * tilted[c] + needle_r * (ct * ne1[c] + st * ne2[c]));
            }
        }
        let nview = PointsView::new(&needle_xyz, None).unwrap();
        let nprep = prepare_cylinder_cloud(&nview, &Thresholds::default()).unwrap();
        let nprep_c = nprep.to_centred().unwrap();
        let nstart = cylinder_start_prepared(&nview, &nprep, 42).unwrap();
        let nc0 = &nstart.candidates[0];
        let nexact0 = circle(&nprep_c, nc0.direction).unwrap().unwrap();
        let ngot0 = nc0.residual.unwrap();
        assert!(
            (ngot0 - nexact0.residual).abs() <= 1e-10 * nexact0.residual + 1e-15,
            "asymmetric needle R/L=1e-4: got={ngot0:e} exact={:e}",
            nexact0.residual
        );
    }
}
