//! Rigid point-pair transform solver (spec node `ALN.XFM.PAIRS`, `REQ-001`..`REQ-007`).
//!
//! Without locks: the Kabsch/Umeyama closed form, then Newton steps on the residuals, because the
//! cross-covariance squares the conditioning of thin point sets. With `ALN.BFIT.CONSTR` DoF locks:
//! a global search over the free angles (`pairs_locked`). Point sets that do not determine one
//! rotation are refused, never answered with an arbitrary one.
//!
//! Pure KNP-1 kernel math: SI metres, no I/O, no `unsafe`, no panics, no `HashMap`/`HashSet`,
//! no FMA, `fid_num::la::svd` and `fid_num::f::sqrt`, fixed-order reductions, NaN is
//! an error.

use crate::constr::{ConstrError, ConstraintSet};
use crate::pairs_locked::{self, solve_spd};
use crate::report::{Disposition, Entry, EntryKind, EntryRef, ReportBuilder, ResidualReport};
use core::cmp::Ordering;
use core::fmt;
use fid_geo_frame::xform::{mat_mul, mat_vec, transpose};
use fid_geo_frame::{Matrix3, Rigid, Similarity};
use fid_num::f as numf;
use fid_num::la::{svd, Mat};

/// Algorithm ID recorded on alignments created by `align.run_point_pairs@1`.
pub const PAIRS_ALGORITHM_ID: &str = "align.xfm.pairs@1.0.0";
/// Minimum ratio `sigma_2 / sigma_1` of the weighted centred points, measured or reference,
/// before refusing with `collinear_pairs` (`REQ-004`).
pub const COLLINEAR_RATIO_MIN: f64 = 1e-4;
/// Smallest curvature at the minimum, in any direction and relative to that of an exact fit,
/// before refusing with `ambiguous_rotation` (`REQ-007`). Only a mirrored, nearly symmetric set
/// comes below it.
pub const AMBIGUOUS_GAP_MIN: f64 = 1e-3;
/// Maximum Newton iterations per start in the locked case (`REQ-002`).
pub const MAX_LOCKED_ITERS: usize = 100;

/// Residual for one point pair (`REQ-005`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairResidual {
    pub index: u64,
    /// `R * measured + t - reference` in metres.
    pub vector_m: [f64; 3],
    /// Euclidean length `‖vector_m‖` in metres.
    pub length_m: f64,
    /// Non-negative weight applied to this pair (`1.0` when unweighted).
    pub weight: f64,
}

/// Solution returned by [`point_pairs_rigid`] (`REQ-001`..`REQ-005`).
#[derive(Debug, Clone, PartialEq)]
pub struct PairSolution {
    pub transform: Rigid,
    pub residuals: Vec<PairResidual>,
    pub weighted_rms_m: f64,
    pub max_len_m: f64,
    pub iterations: usize,
    pub report: ResidualReport,
}

/// Errors returned by [`point_pairs_rigid`] (`REQ-004`).
#[derive(Debug, Clone, PartialEq)]
pub enum PairsError {
    TooFewPairs {
        count: usize,
    },
    LengthMismatch {
        measured: usize,
        reference: usize,
    },
    InvalidWeight {
        index: u64,
    },
    CollinearPairs {
        ratio: f64,
    },
    /// The pairs fit more than one rotation equally well (`REQ-007`).
    AmbiguousRotation,
    /// The locked search stopped at its iteration limit (`REQ-002`).
    NotConverged,
    /// A NaN, an infinity, or a size beyond the `f64` range.
    NanInput,
    AllDofLocked,
    Constraint(ConstrError),
    SolveFailed(&'static str),
}

impl PairsError {
    pub fn code(&self) -> &'static str {
        match self {
            PairsError::TooFewPairs { .. } => "too_few_pairs",
            PairsError::LengthMismatch { .. } => "length_mismatch",
            PairsError::InvalidWeight { .. } => "invalid_weight",
            PairsError::CollinearPairs { .. } => "collinear_pairs",
            PairsError::AmbiguousRotation => "ambiguous_rotation",
            PairsError::NotConverged => "not_converged",
            PairsError::NanInput => "nan_input",
            PairsError::AllDofLocked => "all_dof_locked",
            PairsError::Constraint(e) => e.code(),
            PairsError::SolveFailed(_) => "solve_failed",
        }
    }
}

impl fmt::Display for PairsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PairsError::TooFewPairs { count } => write!(f, "too_few_pairs{{count={count}}}"),
            PairsError::LengthMismatch { measured, reference } => {
                write!(f, "length_mismatch{{measured={measured}, reference={reference}}}")
            }
            PairsError::InvalidWeight { index } => write!(f, "invalid_weight{{index={index}}}"),
            PairsError::CollinearPairs { ratio } => write!(f, "collinear_pairs{{ratio={ratio:e}}}"),
            PairsError::AmbiguousRotation => f.write_str("ambiguous_rotation"),
            PairsError::NotConverged => f.write_str("not_converged"),
            PairsError::NanInput => f.write_str("nan_input"),
            PairsError::AllDofLocked => f.write_str("all_dof_locked"),
            PairsError::Constraint(e) => e.fmt(f),
            PairsError::SolveFailed(msg) => write!(f, "solve_failed{{{msg}}}"),
        }
    }
}

impl std::error::Error for PairsError {}

impl From<ConstrError> for PairsError {
    fn from(e: ConstrError) -> Self {
        PairsError::Constraint(e)
    }
}

/// Solves for the rigid transform mapping `measured` onto `reference` minimizing weighted sum
/// of squared distances (`REQ-001`..`REQ-006`).
///
/// When `locks` is `None`, solves in closed form via weighted cross-covariance SVD with
/// Umeyama reflection correction (`det R = +1`) and refines the result. When `locks` is
/// `Some(cs)`, finds the global minimum over `cs`'s free parameters, holding locked components at
/// exactly `0`. Pairs that fit several rotations equally well are refused (`REQ-007`).
pub fn point_pairs_rigid(
    measured: &[[f64; 3]],
    reference: &[[f64; 3]],
    weights: Option<&[f64]>,
    locks: Option<&ConstraintSet>,
) -> Result<PairSolution, PairsError> {
    if measured.len() != reference.len() {
        return Err(PairsError::LengthMismatch { measured: measured.len(), reference: reference.len() });
    }
    let n = measured.len();
    if n < 3 {
        return Err(PairsError::TooFewPairs { count: n });
    }
    if let Some(ws) = weights {
        if ws.len() != n {
            return Err(PairsError::InvalidWeight { index: u64::try_from(ws.len()).unwrap_or(u64::MAX) });
        }
    }

    // Validate coordinates & weights in fixed order.
    let mut w_vec = Vec::with_capacity(n);
    let mut w_sum = 0.0_f64;
    let mut active_count = 0usize;
    for i in 0..n {
        check_vec3(measured[i])?;
        check_vec3(reference[i])?;
        let w = match weights {
            Some(ws) => ws[i],
            None => 1.0,
        };
        if !w.is_finite() || w < 0.0 {
            return Err(PairsError::InvalidWeight { index: u64::try_from(i).unwrap_or(u64::MAX) });
        }
        if w.total_cmp(&0.0) == Ordering::Greater {
            active_count += 1;
            w_sum += w;
        }
        w_vec.push(canonical_zero(w));
    }
    if !w_sum.is_finite() {
        return Err(PairsError::NanInput);
    }
    if active_count < 3 {
        return Err(PairsError::CollinearPairs { ratio: 0.0 });
    }

    // Weighted centroids.
    let mut p_bar = [0.0_f64; 3];
    let mut q_bar = [0.0_f64; 3];
    for i in 0..n {
        let w = w_vec[i];
        if w == 0.0 {
            continue;
        }
        for k in 0..3 {
            p_bar[k] += w * measured[i][k];
            q_bar[k] += w * reference[i][k];
        }
    }
    for k in 0..3 {
        p_bar[k] /= w_sum;
        q_bar[k] /= w_sum;
    }
    check_vec3(p_bar)?;
    check_vec3(q_bar)?;

    let s_rms = check_spread(measured, &w_vec, w_sum, p_bar)?;
    let (transform, iterations) = match locks {
        None => {
            check_spread(reference, &w_vec, w_sum, q_bar)?;
            (solve_unconstrained(measured, reference, &w_vec, w_sum, p_bar, q_bar, 1.0 / s_rms)?, 0usize)
        }
        Some(cs) => pairs_locked::solve(measured, reference, &w_vec, w_sum, cs)?,
    };

    build_solution(transform, 1.0, measured, reference, &w_vec, weights.is_some(), iterations)
}

/// Algorithm ID of [`point_pairs_similarity`].
pub const SIMILARITY_ALGORITHM_ID: &str = "align.xfm.similarity@1.0.0";

/// Solution of [`point_pairs_similarity`] (`REQ-ALN.XFM.SCALE-001`, `-002`).
#[derive(Debug, Clone, PartialEq)]
pub struct SimilaritySolution {
    pub transform: Similarity,
    /// The scale relative to 1, in parts per million.
    pub scale_ppm: f64,
    /// The residuals under `transform`. The member `transform` in here is its rigid part.
    pub pairs: PairSolution,
}

/// The similarity transform `s R x + t` that maps `measured` onto `reference` in weighted least squares
/// (Umeyama 1991).
///
/// The best rotation does not depend on the scale, so it is that of [`point_pairs_rigid`] with its
/// refinement and its refusals. Then `s = sum w q . R p / sum w |p|^2` over the centred points, and `t` maps
/// one centroid onto the other. A scale that is not above 0 is `solve_failed`.
pub fn point_pairs_similarity(
    measured: &[[f64; 3]],
    reference: &[[f64; 3]],
    weights: Option<&[f64]>,
) -> Result<SimilaritySolution, PairsError> {
    let r = point_pairs_rigid(measured, reference, weights, None)?.transform.r();
    let w: Vec<f64> = match weights {
        Some(ws) => ws.iter().map(|w| canonical_zero(*w)).collect(),
        None => vec![1.0; measured.len()],
    };
    let sum = |x: &[f64]| fid_num::red::sum(x).map_err(|_| PairsError::NanInput);
    let total = sum(&w)?;
    let mean = |points: &[[f64; 3]]| -> Result<[f64; 3], PairsError> {
        let mut out = [0.0; 3];
        for (k, o) in out.iter_mut().enumerate() {
            *o = sum(&points.iter().zip(&w).map(|(p, w)| w * p[k]).collect::<Vec<_>>())? / total;
        }
        Ok(out)
    };
    let (p_bar, q_bar) = (mean(measured)?, mean(reference)?);
    let (mut along, mut size) = (Vec::with_capacity(w.len()), Vec::with_capacity(w.len()));
    for ((p, q), w) in measured.iter().zip(reference).zip(&w) {
        let u = mat_vec(&r, &sub(*p, p_bar));
        along.push(w * dot(sub(*q, q_bar), u));
        size.push(w * dot(u, u));
    }
    let s = sum(&along)? / sum(&size)?;
    let moved = scale(mat_vec(&r, &p_bar), s);
    let t = core::array::from_fn(|k| canonical_zero(q_bar[k] - moved[k]));
    let rigid = Rigid::new(r, t).map_err(|_| PairsError::SolveFailed("non_rigid_svd"))?;
    let transform = Similarity::new(rigid, s).map_err(|_| PairsError::SolveFailed("scale"))?;
    let pairs = build_solution(rigid, s, measured, reference, &w, weights.is_some(), 0)?;
    Ok(SimilaritySolution { transform, scale_ppm: canonical_zero((s - 1.0) * 1e6), pairs })
}

/// The weighted RMS radius of the centred points, refusing a collinear set (`REQ-004`).
fn check_spread(points: &[[f64; 3]], w_vec: &[f64], w_sum: f64, mean: [f64; 3]) -> Result<f64, PairsError> {
    let mut rms_sq = 0.0_f64;
    for (x, &w) in points.iter().zip(w_vec) {
        if w > 0.0 {
            let c = sub(*x, mean);
            rms_sq += w * dot(c, c);
        }
    }
    let s_rms = numf::sqrt(rms_sq / w_sum).map_err(|_| PairsError::NanInput)?;
    let inv_s = 1.0 / s_rms;
    if s_rms.total_cmp(&0.0) != Ordering::Greater || !inv_s.is_finite() {
        return Err(PairsError::CollinearPairs { ratio: 0.0 });
    }
    let mut sp = [0.0_f64; 9];
    for (x, &w) in points.iter().zip(w_vec) {
        if w > 0.0 {
            let c = scale(sub(*x, mean), inv_s);
            let wn = w / w_sum;
            for a in 0..3 {
                for b in 0..3 {
                    sp[a * 3 + b] += wn * (c[a] * c[b]);
                }
            }
        }
    }
    let sp_mat = Mat::new(3, 3, sp.to_vec()).map_err(|_| PairsError::SolveFailed("scatter_mat"))?;
    let dec = svd(&sp_mat, 1e-15).map_err(|_| PairsError::SolveFailed("scatter_svd"))?;
    let ratio = match dec.sigma() {
        [s1, s2, ..] if *s1 > 0.0 && *s2 > 0.0 => numf::sqrt(s2 / s1).map_err(|_| PairsError::NanInput)?,
        _ => 0.0,
    };
    if ratio < COLLINEAR_RATIO_MIN {
        return Err(PairsError::CollinearPairs { ratio });
    }
    Ok(s_rms)
}

fn solve_unconstrained(
    measured: &[[f64; 3]],
    reference: &[[f64; 3]],
    w_vec: &[f64],
    w_sum: f64,
    p_bar: [f64; 3],
    q_bar: [f64; 3],
    inv_s: f64,
) -> Result<Rigid, PairsError> {
    let mut h_data = [0.0_f64; 9];
    for i in 0..measured.len() {
        let w = w_vec[i];
        if w == 0.0 {
            continue;
        }
        let pc = scale(sub(measured[i], p_bar), inv_s);
        let qc = scale(sub(reference[i], q_bar), inv_s);
        let wn = w / w_sum;
        for a in 0..3 {
            for b in 0..3 {
                h_data[a * 3 + b] += wn * (pc[a] * qc[b]);
            }
        }
    }
    let h_mat = Mat::new(3, 3, h_data.to_vec()).map_err(|_| PairsError::SolveFailed("h_mat"))?;
    let dec = svd(&h_mat, 1e-15).map_err(|_| PairsError::SolveFailed("h_svd"))?;
    let u = mat3_from_mat(dec.u())?;
    let v = mat3_from_mat(dec.v())?;
    let ut = transpose(&u);
    let r_raw = mat_mul(&v, &ut);
    let sign = if det3(&r_raw).total_cmp(&0.0) == Ordering::Less { -1.0 } else { 1.0 };
    // The rotation is unique only if sigma_2 + sign * sigma_3 > 0; `refine` applies the limit
    // `AMBIGUOUS_GAP_MIN`. Rounding leaves about 1e-16 of
    // sigma_1 in a vanishing sigma_2, which is far below what the collinearity check lets through.
    let (s1, s2, s3) = match dec.sigma() {
        [s1, s2, s3] => (*s1, *s2, *s3),
        _ => return Err(PairsError::SolveFailed("h_sigma")),
    };
    if s2 <= 1e-14 * s1 || s2 + sign * s3 <= 0.0 {
        return Err(PairsError::AmbiguousRotation);
    }
    let v_adj =
        [[v[0][0], v[0][1], v[0][2] * sign], [v[1][0], v[1][1], v[1][2] * sign], [v[2][0], v[2][1], v[2][2] * sign]];
    let r = refine(mat_mul(&v_adj, &ut), measured, reference, w_vec, w_sum, p_bar, q_bar)?;
    let r = canonical_mat3(r);
    let rp = mat_vec(&r, &p_bar);
    let t = [canonical_zero(q_bar[0] - rp[0]), canonical_zero(q_bar[1] - rp[1]), canonical_zero(q_bar[2] - rp[2])];
    Rigid::new(r, t).map_err(|_| PairsError::SolveFailed("non_rigid_svd"))
}

/// Newton steps on the rotation, with the gradient summed over the residuals. Refuses a minimum
/// that is too flat (`AMBIGUOUS_GAP_MIN`).
fn refine(
    mut r: Matrix3,
    measured: &[[f64; 3]],
    reference: &[[f64; 3]],
    w_vec: &[f64],
    w_sum: f64,
    p_bar: [f64; 3],
    q_bar: [f64; 3],
) -> Result<Matrix3, PairsError> {
    let mut last = f64::INFINITY;
    for _ in 0..6 {
        let mut s = [[0.0_f64; 3]; 3];
        // The same sum for an exact fit, where every `q` is `u`.
        let mut exact = [[0.0_f64; 3]; 3];
        let mut g = [0.0_f64; 3];
        for i in 0..measured.len() {
            if w_vec[i] <= 0.0 {
                continue;
            }
            let wn = w_vec[i] / w_sum;
            let u = mat_vec(&r, &sub(measured[i], p_bar));
            let q = sub(reference[i], q_bar);
            let e = sub(q, u);
            g[0] += wn * (u[1] * e[2] - u[2] * e[1]);
            g[1] += wn * (u[2] * e[0] - u[0] * e[2]);
            g[2] += wn * (u[0] * e[1] - u[1] * e[0]);
            for (row, qa) in s.iter_mut().zip(q) {
                for (x, ub) in row.iter_mut().zip(u) {
                    *x += wn * (qa * ub);
                }
            }
            for (row, ua) in exact.iter_mut().zip(u) {
                for (x, ub) in row.iter_mut().zip(u) {
                    *x += wn * (ua * ub);
                }
            }
        }
        let h = curvature(&s);
        let mut margin = h;
        for (row, e) in margin.iter_mut().zip(curvature(&exact)) {
            for (x, y) in row.iter_mut().zip(e) {
                *x -= AMBIGUOUS_GAP_MIN * y;
            }
        }
        if solve_spd(&margin, &g, 3, 0.0)?.is_none() {
            return Err(PairsError::AmbiguousRotation);
        }
        let Some(w) = solve_spd(&h, &g, 3, 0.0)? else {
            return Err(PairsError::AmbiguousRotation);
        };
        let size = norm3(w)?;
        if size >= 0.5 * last || size <= 1e-17 {
            break;
        }
        last = size;
        r = mat_mul(&small_rotation(w), &r);
    }
    Ok(r)
}

/// Curvature of the objective from the sum `s` of `q u^T`: `trace(s) I - sym(s)`.
fn curvature(s: &Matrix3) -> Matrix3 {
    let tr = (s[0][0] + s[1][1]) + s[2][2];
    let mut h = [[0.0_f64; 3]; 3];
    for a in 0..3 {
        for b in 0..3 {
            h[a][b] = if a == b { tr - s[a][a] } else { -0.5 * (s[a][b] + s[b][a]) };
        }
    }
    h
}

/// The rotation of the quaternion `(1, w / 2)`, which is `exp(w)` up to third order.
pub(crate) fn small_rotation(w: [f64; 3]) -> Matrix3 {
    let h = scale(w, 0.5);
    let n = 2.0 / (1.0 + dot(h, h));
    let [x, y, z] = h;
    [
        [1.0 - n * (y * y + z * z), n * (x * y - z), n * (x * z + y)],
        [n * (x * y + z), 1.0 - n * (x * x + z * z), n * (y * z - x)],
        [n * (x * z - y), n * (y * z + x), 1.0 - n * (x * x + y * y)],
    ]
}

fn build_solution(
    transform: Rigid,
    s: f64,
    measured: &[[f64; 3]],
    reference: &[[f64; 3]],
    w_vec: &[f64],
    weighted: bool,
    iterations: usize,
) -> Result<PairSolution, PairsError> {
    let r = transform.r();
    let t = transform.t();
    let n = measured.len();
    let mut residuals = Vec::with_capacity(n);
    let mut rb = ReportBuilder::new();
    let mut w_sum = 0.0_f64;
    let mut w_sq_sum = 0.0_f64;
    let mut max_len = 0.0_f64;

    for i in 0..n {
        let turned = mat_vec(&r, &measured[i]);
        let pred = add(if s == 1.0 { turned } else { scale(turned, s) }, t);
        let diff_raw = sub(pred, reference[i]);
        let vec_m = [canonical_zero(diff_raw[0]), canonical_zero(diff_raw[1]), canonical_zero(diff_raw[2])];
        let len_m = canonical_zero(norm3(vec_m)?);
        let w = w_vec[i];
        let idx = u64::try_from(i).unwrap_or(u64::MAX);
        if w.total_cmp(&0.0) == Ordering::Greater {
            w_sum += w;
            w_sq_sum += w * (len_m * len_m);
            if len_m.total_cmp(&max_len) == Ordering::Greater {
                max_len = len_m;
            }
        }
        residuals.push(PairResidual { index: idx, vector_m: vec_m, length_m: len_m, weight: w });
        let disp = if w.total_cmp(&0.0) == Ordering::Greater {
            Disposition::Used
        } else {
            Disposition::Rejected(
                crate::report::RejectReason::new("zero_weight")
                    .map_err(|_| PairsError::SolveFailed("reject_reason"))?,
            )
        };
        // The report takes only positive weights; a `zero_weight` entry carries a placeholder.
        let weight_opt = weighted.then_some(if w > 0.0 { w } else { 1.0 });
        rb.push(
            Entry {
                reference: EntryRef { input: 0, item: idx },
                kind: EntryKind::Pair,
                residual_m: len_m,
                vector_m: Some(vec_m),
                weight: weight_opt,
            },
            disp,
        )
        .map_err(|_| PairsError::SolveFailed("report_push"))?;
    }
    let weighted_rms_m = if w_sum.total_cmp(&0.0) == Ordering::Greater {
        canonical_zero(numf::sqrt(w_sq_sum / w_sum).map_err(|_| PairsError::NanInput)?)
    } else {
        0.0
    };
    let report = rb.finish().map_err(|_| PairsError::SolveFailed("report_finish"))?;
    Ok(PairSolution { transform, residuals, weighted_rms_m, max_len_m: canonical_zero(max_len), iterations, report })
}

// ------------------------------------------------------------------ KNP-1 helpers

fn check_vec3(v: [f64; 3]) -> Result<(), PairsError> {
    if v[0].is_finite() && v[1].is_finite() && v[2].is_finite() {
        Ok(())
    } else {
        Err(PairsError::NanInput)
    }
}

pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] * b[0]) + (a[1] * b[1])) + (a[2] * b[2])
}

pub(crate) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(v: [f64; 3], s: f64) -> [f64; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn norm3(v: [f64; 3]) -> Result<f64, PairsError> {
    check_vec3(v)?;
    let n2 = dot(v, v);
    if !n2.is_finite() {
        return Err(PairsError::NanInput);
    }
    numf::sqrt(n2).map_err(|_| PairsError::NanInput)
}

fn mat3_from_mat(m: &Mat) -> Result<Matrix3, PairsError> {
    if m.rows() != 3 || m.cols() != 3 {
        return Err(PairsError::SolveFailed("expected_3x3"));
    }
    let d = m.data();
    Ok([[d[0], d[1], d[2]], [d[3], d[4], d[5]], [d[6], d[7], d[8]]])
}

fn det3(r: &Matrix3) -> f64 {
    ((r[0][0] * ((r[1][1] * r[2][2]) - (r[1][2] * r[2][1]))) - (r[0][1] * ((r[1][0] * r[2][2]) - (r[1][2] * r[2][0]))))
        + (r[0][2] * ((r[1][0] * r[2][1]) - (r[1][1] * r[2][0])))
}

fn canonical_mat3(mut r: Matrix3) -> Matrix3 {
    for row in &mut r {
        for v in row {
            *v = canonical_zero(*v);
        }
    }
    r
}

fn canonical_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}
