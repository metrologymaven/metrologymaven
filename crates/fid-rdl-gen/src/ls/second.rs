//! Second-order certificate of the written reference: the Hessian of half the sum of squared
//! residuals, `J^T J + sum_i r_i Hess(r_i)`, must be positive definite there, so the reference
//! is a strict local minimum and not a saddle or a maximum that Gauss-Newton contracted onto.
//!
//! The Hessian is the central difference of the exact analytic gradient `J^T r` with step
//! `2^-80` of each parameter's scale, symmetrised, then scaled to `S H S` with the same scales.
//! Its truncation error is of order `2^-160` and its rounding error of order `2^-176` relative to
//! the largest entry, far below the refusal margin: a Cholesky pivot of `S H S` at or below
//! `2^-100` times the largest diagonal entry is refused.

use crate::hp::{Hp, HpError};

use super::geom::{eval_all, Solution, V3};

/// Relative step `2^-80` of the central differences.
const STEP_EXP: i32 = -80;
/// Relative Cholesky pivot floor `2^-100`.
pub const PIVOT_FLOOR_EXP: i32 = -100;

/// Why a matrix failed the positive-definiteness check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdRefusal {
    /// The matrix is empty or not square.
    NotSquare,
    /// An entry is not finite.
    NonFinite,
    /// Cholesky pivot `index` is at or below `2^-100` of the largest diagonal entry
    /// (`ratio` = pivot / largest diagonal entry; negative for an indefinite matrix).
    Pivot { index: usize, ratio: Hp },
}

/// Cholesky positive-definiteness check of the symmetric matrix `h` (rows). Returns the
/// smallest pivot divided by the largest diagonal entry, which is above `2^-100` on success.
pub fn positive_definite_margin(h: &[Vec<Hp>]) -> Result<Hp, PdRefusal> {
    let k = h.len();
    if k == 0 || h.iter().any(|row| row.len() != k) {
        return Err(PdRefusal::NotSquare);
    }
    if h.iter().any(|row| row.iter().any(|v| !v.is_finite())) {
        return Err(PdRefusal::NonFinite);
    }
    let at = |i: usize, j: usize| h.get(i).and_then(|row| row.get(j)).copied().unwrap_or(Hp::OVERFLOW);
    let mut max_diag = Hp::ZERO;
    for i in 0..k {
        if at(i, i) > max_diag {
            max_diag = at(i, i);
        }
    }
    if !max_diag.is_finite() || max_diag.is_zero() {
        return Err(PdRefusal::Pivot { index: 0, ratio: Hp::ZERO });
    }
    let floor = max_diag.try_scale_pow2(PIVOT_FLOOR_EXP).map_err(|_| PdRefusal::NonFinite)?;
    // Lower-triangular factor, row by row.
    let mut l: Vec<Vec<Hp>> = Vec::with_capacity(k);
    let mut min_ratio: Option<Hp> = None;
    for i in 0..k {
        let mut row = Vec::with_capacity(i + 1);
        for j in 0..=i {
            let mut s = at(i, j);
            let lj = l.get(j);
            if j == i {
                for a in &row {
                    s = s - *a * *a;
                }
            } else {
                for (a, b) in row.iter().zip(lj.into_iter().flatten()).take(j) {
                    s = s - *a * *b;
                }
            }
            if j == i {
                let ratio = (s / max_diag).map_err(|_| PdRefusal::NonFinite)?;
                if s <= floor {
                    return Err(PdRefusal::Pivot { index: i, ratio });
                }
                if min_ratio.map_or(true, |m| ratio < m) {
                    min_ratio = Some(ratio);
                }
                row.push(s.sqrt().map_err(|_| PdRefusal::NonFinite)?);
            } else {
                let ljj = lj.and_then(|r| r.get(j)).copied().unwrap_or(Hp::OVERFLOW);
                row.push((s / ljj).map_err(|_| PdRefusal::NonFinite)?);
            }
        }
        l.push(row);
    }
    min_ratio.ok_or(PdRefusal::NotSquare)
}

/// Exact gradient `J^T r` at `q`.
fn gradient(sol: &Solution, points: &[V3], q: &[Hp]) -> Result<Vec<Hp>, HpError> {
    let (res, jac) = eval_all(sol, points, q)?;
    let k = q.len();
    let mut g = vec![Hp::ZERO; k];
    for (row, r) in jac.iter().zip(res.iter()) {
        for (gi, j) in g.iter_mut().zip(row.iter()) {
            *gi = *gi + *j * *r;
        }
    }
    Ok(g)
}

/// The scaled Hessian `S H S` at `q` (rows), `S = diag(scales)`.
pub(crate) fn scaled_hessian(sol: &Solution, points: &[V3], q: &[Hp], scales: &[Hp]) -> Result<Vec<Vec<Hp>>, HpError> {
    let k = q.len();
    if scales.len() != k {
        return Err(HpError::Domain("parameter scales have the wrong length"));
    }
    // cols[c][r] = d g_r / d q_c, scaled by s_c s_r.
    let mut cols: Vec<Vec<Hp>> = Vec::with_capacity(k);
    for (c, sc) in scales.iter().enumerate() {
        let step = sc.try_scale_pow2(STEP_EXP)?;
        let mut qp = q.to_vec();
        let mut qm = q.to_vec();
        if let (Some(a), Some(b)) = (qp.get_mut(c), qm.get_mut(c)) {
            *a = *a + step;
            *b = *b - step;
        }
        let gp = gradient(sol, points, &qp)?;
        let gm = gradient(sol, points, &qm)?;
        let two_step = step.try_scale_pow2(1)?;
        let mut col = Vec::with_capacity(k);
        for ((p, m), sr) in gp.iter().zip(gm.iter()).zip(scales.iter()) {
            col.push(((*p - *m) / two_step)? * *sc * *sr);
        }
        cols.push(col);
    }
    let at = |r: usize, c: usize| cols.get(c).and_then(|col| col.get(r)).copied().unwrap_or(Hp::OVERFLOW);
    let mut h = Vec::with_capacity(k);
    for r in 0..k {
        let mut row = Vec::with_capacity(k);
        for c in 0..k {
            row.push((at(r, c) + at(c, r)).scale_pow2(-1).checked_finite()?);
        }
        h.push(row);
    }
    Ok(h)
}
