//! KNP-1 stack-allocated Dual Simplex fast path for small box-bounded LP subproblems of
//! [`crate::seq`] (`n <= 8`, `m <= 4096`, `P == None`, `Nonneg` cones only).
//!
//! Solves:
//! ```text
//! min   q^T x
//! s.t.  A x + s = b,        s >= 0   (rows 0..m)
//!        x_j   + s_u =  hi_j, s_u >= 0   (row m + 2*j)
//!       -x_j   + s_l = -lo_j, s_l >= 0   (row m + 2*j + 1)
//! ```
//!
//! Every step-bounded LP in `seq::iterate` carries finite box bounds `lo <= x <= hi`, which
//! immediately yields a condition-1 diagonal dual-feasible basis (`±I_n`, `y_B = |q| >= 0`,
//! zero Phase-1). The basis inverse `A_B^{-1}` (`<= 8 x 8`) lives on the stack (`[f64; 64]`),
//! Bland's anti-cycling rule activates after 4 consecutive zero-step dual pivots, periodic
//! refactorization bounds drift, and a strict `1e-10` primal/dual/complementarity/duality-gap
//! verification runs on the full boxed LP before returning. Any ill-conditioning, infeasibility,
//! non-finite value, pivot cap, or failed verification returns `None`, failing closed to
//! [`crate::conic::solve_lp`].
//!
//! # Determinism (KNP-1)
//!
//! Single-threaded, no `unsafe`, no panics/unwraps, no FMA, no `f64::min`/`max`/`clamp` (or
//! `.min()`/`.max()`/`.clamp()` on any type), no `sqrt`, no hash containers, no I/O, fixed
//! ascending loop order, and `fid_num::red::dot` for the returned objective.

use fid_num::red;

use crate::conic::{Cone, ConicProblem, ConicResiduals, ConicSolution};

/// Maximum number of variables handled by the stack Dual Simplex fast path.
pub(crate) const MAX_N: usize = 8;
/// Maximum number of problem rows (excluding the `2 * n` box rows).
pub(crate) const MAX_M: usize = 4096;

/// Compact stack capacity for small problems (`m * n <= 128` = 1 KiB, e.g., 32x4 Datum A).
const STACK_SMALL_LEN: usize = 128;
/// Medium stack capacity for unpacked row-major matrix `A` (`m * n <= 512` = 4 KiB).
const STACK_MAT_LEN: usize = 512;
/// Maximum basis matrix entries (`MAX_N * MAX_N`).
const MAX_NN: usize = MAX_N * MAX_N;
/// Consecutive zero-step dual pivots before switching to Bland's anti-cycling rule.
const BLAND_STREAK: u32 = 4;
/// Refactorize `A_B` from original rows after this many rank-1 updates.
const REFACTOR_EVERY: u32 = 16;
/// Hard cap on dual simplex pivots before failing closed to `conic::solve_lp`.
const MAX_PIVOTS: u32 = 512;
/// Strict KKT verification tolerance before returning a fast-path solution.
const VERIFY_TOL: f64 = 1e-10;
/// Strict relative noise tolerance for negative basis multipliers (`y_raw < 0`).
const NEG_Y_TOL: f64 = 1e-12;
/// Extreme data magnitude guard (leave extreme-exponent scaling to Clarabel).
const MAX_DATA_MAG: f64 = 1e100;
/// Minimum positive objective norm handled on the fast path (tiny non-zero `q` fails closed).
const MIN_POS_Q: f64 = 1e-100;
/// Maximum dynamic range ratio across nonzero row norms (including unit box rows); wider ratios
/// fail closed to Clarabel, which performs Ruiz equilibration.
const MAX_ROW_NORM_RATIO: f64 = 1e6;

#[inline]
fn larger_f64(a: f64, b: f64) -> f64 {
    if a > b {
        a
    } else {
        b
    }
}

/// Exact ascending-order dot product `0.0 + row[0]*x[0] + ... + row[n-1]*x[n-1]` (no FMA).
#[inline]
fn row_dot(row: &[f64], x: &[f64; MAX_N], n: usize) -> f64 {
    match n {
        4 => {
            if let [r0, r1, r2, r3] = *row {
                return (((0.0 + r0 * x[0]) + r1 * x[1]) + r2 * x[2]) + r3 * x[3];
            }
        }
        3 => {
            if let [r0, r1, r2] = *row {
                return ((0.0 + r0 * x[0]) + r1 * x[1]) + r2 * x[2];
            }
        }
        _ => {}
    }
    let mut dot = 0.0_f64;
    for (j, &rj) in row.iter().enumerate().take(n) {
        dot += rj * x[j];
    }
    dot
}

/// Exact ascending-order magnitude dot product `sum_{j < n} |row[j] * x[j]|` (no FMA).
#[inline]
fn row_abs_dot(row: &[f64], x: &[f64; MAX_N], n: usize) -> f64 {
    let mut acc = 0.0_f64;
    for (j, &rj) in row.iter().enumerate().take(n) {
        acc += (rj * x[j]).abs();
    }
    acc
}

/// Dense row-major representation of `A` (`m x n`), kept on the stack when `m * n <= 512`.
#[allow(clippy::large_enum_variant)]
enum RowMat {
    Small { buf: [f64; STACK_SMALL_LEN], n: usize },
    Stack { buf: [f64; STACK_MAT_LEN], n: usize },
    Heap { buf: Vec<f64>, n: usize },
}

impl RowMat {
    fn from_csc(problem: &ConicProblem) -> Option<(RowMat, f64, f64)> {
        let a = problem.a();
        let (m, n) = (a.nrows, a.ncols);
        let total = m.checked_mul(n)?;
        let mut mat = if total <= STACK_SMALL_LEN {
            RowMat::Small { buf: [0.0; STACK_SMALL_LEN], n }
        } else if total <= STACK_MAT_LEN {
            RowMat::Stack { buf: [0.0; STACK_MAT_LEN], n }
        } else {
            RowMat::Heap { buf: vec![0.0; total], n }
        };
        let slice = mat.as_mut_slice();
        let mut a_max = 0.0_f64;
        for col in 0..n {
            let lo = *a.colptr.get(col)?;
            let hi = *a.colptr.get(col + 1)?;
            let rows = a.rowval.get(lo..hi)?;
            let vals = a.nzval.get(lo..hi)?;
            for (&r, &v) in rows.iter().zip(vals) {
                if !v.is_finite() {
                    return None;
                }
                let av = v.abs();
                if av > a_max {
                    a_max = av;
                }
                let slot = slice.get_mut(r.checked_mul(n)?.checked_add(col)?)?;
                *slot = v;
            }
        }
        let mut a_row_min_pos = f64::INFINITY;
        for row in mat.as_slice().get(..total)?.chunks_exact(n) {
            let mut rn = 0.0_f64;
            for &v in row {
                let av = v.abs();
                if av > rn {
                    rn = av;
                }
            }
            if rn > 0.0 && rn < a_row_min_pos {
                a_row_min_pos = rn;
            }
        }
        Some((mat, a_max, a_row_min_pos))
    }

    #[inline]
    fn as_slice(&self) -> &[f64] {
        match self {
            RowMat::Small { buf, .. } => buf.as_slice(),
            RowMat::Stack { buf, .. } => buf.as_slice(),
            RowMat::Heap { buf, .. } => buf.as_slice(),
        }
    }

    #[inline]
    fn as_mut_slice(&mut self) -> &mut [f64] {
        match self {
            RowMat::Small { buf, .. } => buf.as_mut_slice(),
            RowMat::Stack { buf, .. } => buf.as_mut_slice(),
            RowMat::Heap { buf, .. } => buf.as_mut_slice(),
        }
    }

    #[inline]
    fn row(&self, r: usize) -> Option<&[f64]> {
        let n = match self {
            RowMat::Small { n, .. } | RowMat::Stack { n, .. } | RowMat::Heap { n, .. } => *n,
        };
        let off = r * n;
        self.as_slice().get(off..off + n)
    }
}

#[inline]
fn basis_contains(basis: &[usize; MAX_N], n: usize, basis_mask: u128, row: usize) -> bool {
    if row < 128 {
        return (basis_mask & (1_u128 << row)) != 0;
    }
    let mut k = 0;
    while k < n {
        if basis[k] == row {
            return true;
        }
        k += 1;
    }
    false
}

/// Copies row `r` (either problem row `0..m` or box row `m..m+2*n`) into `dst[0..n]` and
/// returns its right-hand side `b_r`.
#[inline]
#[allow(clippy::too_many_arguments)]
fn load_row(
    mat: &RowMat,
    b: &[f64],
    lower: &[f64],
    upper: &[f64],
    m: usize,
    n: usize,
    r: usize,
    dst: &mut [f64; MAX_N],
) -> Option<f64> {
    if r < m {
        let row = mat.row(r)?;
        dst.get_mut(..n)?.copy_from_slice(row.get(..n)?);
        b.get(r).copied()
    } else {
        let off = r - m;
        let j = off / 2;
        if j >= n {
            return None;
        }
        for slot in dst.iter_mut().take(n) {
            *slot = 0.0;
        }
        if off % 2 == 0 {
            dst[j] = 1.0;
            upper.get(j).copied()
        } else {
            dst[j] = -1.0;
            lower.get(j).map(|v| -*v)
        }
    }
}

/// Assembles the `n x n` basis matrix `A_B` (row-major in `out[0..n*n]`) from original rows.
#[allow(clippy::too_many_arguments)]
fn assemble_basis_matrix(
    mat: &RowMat,
    b: &[f64],
    lower: &[f64],
    upper: &[f64],
    m: usize,
    n: usize,
    basis: &[usize; MAX_N],
    a_b: &mut [f64; MAX_NN],
    b_b: &mut [f64; MAX_N],
) -> Option<()> {
    let mut row_buf = [0.0_f64; MAX_N];
    for k in 0..n {
        let rhs = load_row(mat, b, lower, upper, m, n, basis[k], &mut row_buf)?;
        b_b[k] = rhs;
        let off = k * n;
        a_b.get_mut(off..off + n)?.copy_from_slice(row_buf.get(..n)?);
    }
    Some(())
}

/// Computes `A_B^{-1}` via Gauss-Jordan elimination with partial pivoting on the stack.
/// Returns `None` if `A_B` is singular, ill-conditioned (pivot <= `1e-13 * norm`), or
/// produces any non-finite entry.
fn invert_matrix(src: &[f64; MAX_NN], n: usize) -> Option<[f64; MAX_NN]> {
    let mut lhs = [0.0_f64; MAX_NN];
    let mut inv = [0.0_f64; MAX_NN];
    let mut norm = 0.0_f64;
    for i in 0..n {
        for j in 0..n {
            let v = src[i * n + j];
            if !v.is_finite() {
                return None;
            }
            lhs[i * n + j] = v;
            let av = v.abs();
            if av > norm {
                norm = av;
            }
        }
        inv[i * n + i] = 1.0;
    }
    if norm == 0.0 || !norm.is_finite() {
        return None;
    }
    let piv_floor = 1e-13 * norm;
    for col in 0..n {
        let mut piv_row = col;
        let mut piv_abs = lhs[col * n + col].abs();
        for r in (col + 1)..n {
            let a = lhs[r * n + col].abs();
            if a > piv_abs {
                piv_abs = a;
                piv_row = r;
            }
        }
        if !piv_abs.is_finite() || piv_abs <= piv_floor {
            return None;
        }
        if piv_row != col {
            for j in 0..n {
                lhs.swap(col * n + j, piv_row * n + j);
                inv.swap(col * n + j, piv_row * n + j);
            }
        }
        let inv_p = 1.0 / lhs[col * n + col];
        if !inv_p.is_finite() {
            return None;
        }
        lhs[col * n + col] = 1.0;
        for j in (col + 1)..n {
            lhs[col * n + j] *= inv_p;
        }
        for j in 0..n {
            inv[col * n + j] *= inv_p;
        }
        for r in 0..n {
            if r == col {
                continue;
            }
            let factor = lhs[r * n + col];
            if factor == 0.0 {
                continue;
            }
            lhs[r * n + col] = 0.0;
            for j in (col + 1)..n {
                lhs[r * n + j] -= factor * lhs[col * n + j];
            }
            for j in 0..n {
                inv[r * n + j] -= factor * inv[col * n + j];
            }
        }
    }
    for &v in inv.iter().take(n * n) {
        if !v.is_finite() {
            return None;
        }
    }
    Some(inv)
}

/// Factors `P A = L U` once on the stack (`n <= 8`) and solves BOTH `A x = b_in` and
/// `A^T y = c_in` directly from that single LU factorization.
fn solve_primal_dual_lu(
    src: &[f64; MAX_NN],
    b_in: &[f64; MAX_N],
    c_in: &[f64; MAX_N],
    n: usize,
) -> Option<([f64; MAX_N], [f64; MAX_N])> {
    let mut lu = [0.0_f64; MAX_NN];
    let mut norm = 0.0_f64;
    for i in 0..n {
        if !b_in[i].is_finite() || !c_in[i].is_finite() {
            return None;
        }
        for j in 0..n {
            let v = src[i * n + j];
            if !v.is_finite() {
                return None;
            }
            lu[i * n + j] = v;
            let av = v.abs();
            if av > norm {
                norm = av;
            }
        }
    }
    if norm == 0.0 || !norm.is_finite() {
        return None;
    }
    let piv_floor = 1e-13 * norm;
    let mut prow = [0, 1, 2, 3, 4, 5, 6, 7];
    for col in 0..n {
        let mut piv_row = col;
        let mut piv_abs = lu[col * n + col].abs();
        for r in (col + 1)..n {
            let v = lu[r * n + col].abs();
            if v > piv_abs {
                piv_abs = v;
                piv_row = r;
            }
        }
        if !piv_abs.is_finite() || piv_abs <= piv_floor {
            return None;
        }
        if piv_row != col {
            for j in 0..n {
                lu.swap(col * n + j, piv_row * n + j);
            }
            prow.swap(col, piv_row);
        }
        let piv = lu[col * n + col];
        for r in (col + 1)..n {
            let factor = lu[r * n + col] / piv;
            if !factor.is_finite() {
                return None;
            }
            lu[r * n + col] = factor;
            if factor == 0.0 {
                continue;
            }
            for j in (col + 1)..n {
                lu[r * n + j] -= factor * lu[col * n + j];
            }
        }
    }

    // Primal: L u = P b_in, then U x = u.
    let mut u = [0.0_f64; MAX_N];
    for i in 0..n {
        let mut s = b_in[prow[i]];
        for j in 0..i {
            s -= lu[i * n + j] * u[j];
        }
        if !s.is_finite() {
            return None;
        }
        u[i] = s;
    }
    let mut x = [0.0_f64; MAX_N];
    for i in (0..n).rev() {
        let mut s = u[i];
        for j in (i + 1)..n {
            s -= lu[i * n + j] * x[j];
        }
        let val = s / lu[i * n + i];
        if !val.is_finite() {
            return None;
        }
        x[i] = val;
    }

    // Dual: A^T = U^T L^T P => U^T v = c_in, L^T w = v, y[prow[i]] = w[i].
    let mut v = [0.0_f64; MAX_N];
    for i in 0..n {
        let mut s = c_in[i];
        for j in 0..i {
            s -= lu[j * n + i] * v[j];
        }
        let val = s / lu[i * n + i];
        if !val.is_finite() {
            return None;
        }
        v[i] = val;
    }
    let mut w = [0.0_f64; MAX_N];
    for i in (0..n).rev() {
        let mut s = v[i];
        for j in (i + 1)..n {
            s -= lu[j * n + i] * w[j];
        }
        if !s.is_finite() {
            return None;
        }
        w[i] = s;
    }
    let mut y = [0.0_f64; MAX_N];
    for i in 0..n {
        y[prow[i]] = w[i];
    }
    Some((x, y))
}

#[inline]
fn recompute_xy(
    h: &[f64; MAX_NN],
    b_basis: &[f64; MAX_N],
    q: &[f64],
    n: usize,
    x: &mut [f64; MAX_N],
    y_b: &mut [f64; MAX_N],
) -> Option<()> {
    for (i, xi_slot) in x.iter_mut().enumerate().take(n) {
        let mut xi = 0.0_f64;
        let off = i * n;
        for (k, &bk) in b_basis.iter().enumerate().take(n) {
            xi += h[off + k] * bk;
        }
        if !xi.is_finite() {
            return None;
        }
        *xi_slot = xi;
    }
    for k in 0..n {
        let mut yk = 0.0_f64;
        for i in 0..n {
            yk += h[i * n + k] * q[i];
        }
        let val = -yk;
        if !val.is_finite() {
            return None;
        }
        y_b[k] = val;
    }
    Some(())
}

/// Solves `A_B x = b_B`, `A_B^T y = -q` via single stack LU factorization, enforces the strict
/// `1e-10` per-row primal, local box, per-column dual, per-row complementarity, and unfloored
/// strong-duality KKT checks over all `m + 2n` rows, and returns `(stripped_solution, box_free,
/// basis)` on pass.
#[allow(clippy::too_many_arguments)]
fn verify_basis_solution(
    mat: &RowMat,
    q: &[f64],
    b: &[f64],
    lower: &[f64],
    upper: &[f64],
    m: usize,
    n: usize,
    q_inf: f64,
    basis: &[usize; MAX_N],
    pivots: u32,
) -> Option<(ConicSolution, bool, [usize; MAX_N])> {
    let mut a_b = [0.0_f64; MAX_NN];
    let mut b_basis = [0.0_f64; MAX_N];
    assemble_basis_matrix(mat, b, lower, upper, m, n, basis, &mut a_b, &mut b_basis)?;
    let mut neg_q = [0.0_f64; MAX_N];
    for i in 0..n {
        neg_q[i] = -q[i];
    }
    let (x_final, y_raw) = solve_primal_dual_lu(&a_b, &b_basis, &neg_q, n)?;

    let mut y_clean = [0.0_f64; MAX_N];
    let mut col_scale = [0.0_f64; MAX_N];
    if q_inf == 0.0 {
        for &yk in y_raw.iter().take(n) {
            if yk != 0.0 {
                return None;
            }
        }
    } else {
        for k in 0..n {
            y_clean[k] = if y_raw[k] < 0.0 { 0.0 } else { y_raw[k] };
        }
        // Per-column dual scale: max(|q_j|, sum_k |a_b[k, j] * y_clean[k]|), never floored at 1.0.
        for j in 0..n {
            let mut abs_sum = 0.0_f64;
            for k in 0..n {
                abs_sum += (a_b[k * n + j] * y_clean[k]).abs();
            }
            let cs = larger_f64(q[j].abs(), abs_sum);
            if !cs.is_finite() {
                return None;
            }
            col_scale[j] = cs;
        }
        // Strict per-row multiplier non-negativity against local row/column dual scale.
        for k in 0..n {
            if y_raw[k] < 0.0 {
                let neg_y = -y_raw[k];
                let r = basis[k];
                if r >= m {
                    let j = (r - m) / 2;
                    let limit = NEG_Y_TOL * col_scale[j];
                    if !limit.is_finite() || neg_y > limit {
                        return None;
                    }
                } else {
                    let mut any_pos_col = false;
                    for j in 0..n {
                        let a_kj = a_b[k * n + j].abs();
                        if a_kj > 0.0 {
                            any_pos_col = true;
                            let pert = neg_y * a_kj;
                            let limit = NEG_Y_TOL * col_scale[j];
                            if col_scale[j] == 0.0 || !pert.is_finite() || !limit.is_finite() || pert > limit {
                                return None;
                            }
                        }
                    }
                    if !any_pos_col {
                        return None;
                    }
                }
            }
        }
    }

    // Strict per-bound box primal feasibility check before allocating `s`.
    // Upper row `x_j <= upper[j]` uses `max(|upper[j]|, |x[j]|)` and lower row `-x_j <= -lower[j]`
    // uses `max(|lower[j]|, |x[j]|)` so a large opposite bound cannot inflate tolerance.
    let mut res_primal = 0.0_f64;
    for j in 0..n {
        let su = upper[j] - x_final[j];
        let sl = x_final[j] - lower[j];
        if !su.is_finite() || !sl.is_finite() {
            return None;
        }
        if su < 0.0 {
            let upper_scale = larger_f64(upper[j].abs(), x_final[j].abs());
            let upper_limit = VERIFY_TOL * upper_scale;
            let v = -su;
            if !upper_limit.is_finite() || v > upper_limit {
                return None;
            }
            res_primal = larger_f64(res_primal, v);
        }
        if sl < 0.0 {
            let lower_scale = larger_f64(lower[j].abs(), x_final[j].abs());
            let lower_limit = VERIFY_TOL * lower_scale;
            let v = -sl;
            if !lower_limit.is_finite() || v > lower_limit {
                return None;
            }
            res_primal = larger_f64(res_primal, v);
        }
    }

    // Per-row primal feasibility check over all `m` problem rows (no global scale, no floor at
    // 1.0, and using exact `row_abs_dot` so unrelated large variables cannot pollute a row).
    let mut s = Vec::with_capacity(m);
    let mat_rows = mat.as_slice().get(..m * n)?;
    for (row, &br) in mat_rows.chunks_exact(n).zip(b.iter()) {
        let dot = row_dot(row, &x_final, n);
        let sr = br - dot;
        if !sr.is_finite() {
            return None;
        }
        if sr < 0.0 {
            let abs_dot = row_abs_dot(row, &x_final, n);
            let net_scale = larger_f64(br.abs(), dot.abs());
            let net_limit = VERIFY_TOL * net_scale;
            let roundoff_floor = 16.0 * f64::EPSILON * abs_dot;
            let v = -sr;
            if !net_limit.is_finite() || !roundoff_floor.is_finite() || (v > net_limit && v > roundoff_floor) {
                return None;
            }
            res_primal = larger_f64(res_primal, v);
        }
        s.push(sr);
    }

    // Per-component dual stationarity: |g_j| <= VERIFY_TOL * max(|q_j|, sum_k |a_b[k, j] * y_clean[k]|).
    let mut res_dual = 0.0_f64;
    for j in 0..n {
        let mut g = q[j];
        for k in 0..n {
            g += a_b[k * n + j] * y_clean[k];
        }
        if !g.is_finite() {
            return None;
        }
        let ga = g.abs();
        let dual_limit = VERIFY_TOL * col_scale[j];
        if !dual_limit.is_finite() || ga > dual_limit {
            return None;
        }
        res_dual = larger_f64(res_dual, ga);
    }

    // Per-row complementarity on every basic row (nonbasic rows have y == 0 identically),
    // unified with primal net_scale + roundoff_floor for problem rows and per-bound scales for
    // box rows, guarding against both `comp_limit == +Inf` overflow and `y * sr` underflow.
    for k in 0..n {
        let r = basis[k];
        let (sr, sr_limit) = if r < m {
            let sr = *s.get(r)?;
            let br = *b.get(r)?;
            let row = mat.row(r)?;
            let dot = row_dot(row, &x_final, n);
            let abs_dot = row_abs_dot(row, &x_final, n);
            let net_limit = VERIFY_TOL * larger_f64(br.abs(), dot.abs());
            let roundoff_floor = 16.0 * f64::EPSILON * abs_dot;
            if !net_limit.is_finite() || !roundoff_floor.is_finite() {
                return None;
            }
            (sr, larger_f64(net_limit, roundoff_floor))
        } else {
            let off = r - m;
            let j = off / 2;
            let (sr, box_scale) = if off % 2 == 0 {
                (upper[j] - x_final[j], larger_f64(upper[j].abs(), x_final[j].abs()))
            } else {
                (x_final[j] - lower[j], larger_f64(lower[j].abs(), x_final[j].abs()))
            };
            let lim = VERIFY_TOL * box_scale;
            if !lim.is_finite() {
                return None;
            }
            (sr, lim)
        };
        let comp = (y_clean[k] * sr).abs();
        let comp_limit = y_clean[k] * sr_limit;
        if !comp.is_finite() || !comp_limit.is_finite() || comp > comp_limit {
            return None;
        }
        if y_clean[k] > 0.0 && sr.abs() > sr_limit {
            return None;
        }
    }

    // Strong duality: |q^T x + b_B^T y_B| <= VERIFY_TOL * max(|p_obj|, |d_obj|, |q|^T |x|, |b_B|^T |y_B|)
    // (unfloored at 1.0; exact zero required when obj_scale == 0.0).
    let p_obj = red::dot(q, x_final.get(..n)?).ok()?;
    let mut abs_qx = 0.0_f64;
    for j in 0..n {
        abs_qx += (q[j] * x_final[j]).abs();
    }
    let mut bty = 0.0_f64;
    let mut abs_bty = 0.0_f64;
    for k in 0..n {
        let term = b_basis[k] * y_clean[k];
        bty += term;
        abs_bty += term.abs();
    }
    let d_obj = -bty;
    if !p_obj.is_finite() || !d_obj.is_finite() {
        return None;
    }
    let gap_abs = (p_obj - d_obj).abs();
    let obj_scale = larger_f64(larger_f64(p_obj.abs(), d_obj.abs()), larger_f64(abs_qx, abs_bty));
    if !gap_abs.is_finite() || !obj_scale.is_finite() {
        return None;
    }
    let gap_rel = if obj_scale == 0.0 {
        if gap_abs != 0.0 {
            return None;
        }
        0.0
    } else {
        let gr = gap_abs / obj_scale;
        if !gr.is_finite() || gr > VERIFY_TOL {
            return None;
        }
        gr
    };

    // Fail closed if clamped negative multipliers `y_raw[k] < 0.0` could yield a non-negligible
    // objective improvement across the trust-region box, measured strictly against the un-polluted
    // net objective scale `max(|p_obj|, |d_obj|)` and exact per-coordinate box `span`.
    if q_inf > 0.0 {
        let net_obj_scale = larger_f64(p_obj.abs(), d_obj.abs());
        let obj_limit = VERIFY_TOL * net_obj_scale;
        if !obj_limit.is_finite() {
            return None;
        }
        let mut total_imp = 0.0_f64;
        for k in 0..n {
            if y_raw[k] < 0.0 {
                let neg_y = -y_raw[k];
                let r = basis[k];
                if r >= m {
                    let j = (r - m) / 2;
                    let span = upper[j] - lower[j];
                    if !span.is_finite() || span < 0.0 {
                        return None;
                    }
                    if span > 0.0 {
                        if net_obj_scale == 0.0 || obj_limit < f64::MIN_POSITIVE {
                            return None;
                        }
                        let imp = neg_y * span;
                        if !imp.is_finite() {
                            return None;
                        }
                        total_imp += imp;
                    }
                } else {
                    for j in 0..n {
                        let a_kj = a_b[k * n + j].abs();
                        if a_kj > 0.0 {
                            let span = upper[j] - lower[j];
                            if !span.is_finite() || span < 0.0 {
                                return None;
                            }
                            if span > 0.0 {
                                if net_obj_scale == 0.0 || obj_limit < f64::MIN_POSITIVE {
                                    return None;
                                }
                                let ab = a_kj * span;
                                let term = if ab >= f64::MIN_POSITIVE {
                                    neg_y * ab
                                } else {
                                    let t1 = (neg_y * a_kj) * span;
                                    let t2 = (neg_y * span) * a_kj;
                                    if !t1.is_finite() || !t2.is_finite() {
                                        return None;
                                    }
                                    larger_f64(t1, t2)
                                };
                                if !term.is_finite() {
                                    return None;
                                }
                                total_imp += term;
                            }
                        }
                    }
                }
            }
        }
        if !total_imp.is_finite() || total_imp > obj_limit {
            return None;
        }
    }

    // Strip box multipliers, returning problem rows `0..m` only. Never mark `box_free = true`
    // when any basic row had a clamped-negative multiplier (`y_raw[k] < 0.0`) or any basic box
    // row had a nonzero multiplier.
    let mut y = vec![0.0_f64; m];
    let mut box_free = true;
    for k in 0..n {
        if y_raw[k] < 0.0 {
            box_free = false;
        }
        let r = basis[k];
        if r < m {
            if let Some(slot) = y.get_mut(r) {
                *slot = y_clean[k];
            }
        } else if y_clean[k] > 0.0 {
            box_free = false;
        }
    }

    Some((
        ConicSolution {
            x: x_final.get(..n)?.to_vec(),
            y,
            s,
            objective: p_obj,
            iterations: pivots,
            residuals: ConicResiduals { primal: res_primal, dual: res_dual, gap_abs, gap_rel },
        },
        box_free,
        *basis,
    ))
}

/// Attempts to solve the box-bounded LP `min q^T x s.t. A x <= b, lower <= x <= upper` via
/// KNP-1 stack-allocated Dual Simplex. When `warm_basis` is provided, tests that candidate
/// basis directly via a single LU solve + full `1e-10` KKT check (0 pivots when optimal); on
/// miss, runs full dual simplex from the condition-1 box corner. Returns `(solution, box_free,
/// optimal_basis)` or `None` (failing closed to [`crate::conic::solve_lp`]).
pub(crate) fn solve_boxed_lp_warm(
    local: &ConicProblem,
    lower: &[f64],
    upper: &[f64],
    warm_basis: Option<&[usize; MAX_N]>,
) -> Option<(ConicSolution, bool, [usize; MAX_N])> {
    if local.p().is_some() || !local.cones().iter().all(|c| matches!(c, Cone::Nonneg(_))) {
        return None;
    }
    let n = local.n();
    let m = local.m();
    if n == 0 || n > MAX_N || m > MAX_M || lower.len() != n || upper.len() != n {
        return None;
    }
    let q = local.q();
    let b = local.b();
    let mut q_inf = 0.0_f64;
    let mut b_max = 0.0_f64;
    for j in 0..n {
        let (qj, lo, hi) = (q[j], lower[j], upper[j]);
        if !qj.is_finite() || !lo.is_finite() || !hi.is_finite() || lo > hi {
            return None;
        }
        q_inf = larger_f64(q_inf, qj.abs());
        b_max = larger_f64(b_max, lo.abs());
        b_max = larger_f64(b_max, hi.abs());
    }
    for &br in b {
        if !br.is_finite() {
            return None;
        }
        b_max = larger_f64(b_max, br.abs());
    }
    if q_inf > 0.0 && q_inf < MIN_POS_Q {
        return None;
    }
    let (mat, a_max, a_row_min_pos) = RowMat::from_csc(local)?;
    if a_max > MAX_DATA_MAG || b_max > MAX_DATA_MAG || q_inf > MAX_DATA_MAG {
        return None;
    }
    // Fail closed to Clarabel (Ruiz equilibration) if nonzero row scaling dynamic range exceeds
    // MAX_ROW_NORM_RATIO across problem rows and the unit-coefficient box rows.
    if a_max > 0.0 {
        let max_rn = larger_f64(1.0, a_max);
        let min_rn = if a_row_min_pos < 1.0 { a_row_min_pos } else { 1.0 };
        let ratio_limit = MAX_ROW_NORM_RATIO * min_rn;
        if !ratio_limit.is_finite() || max_rn > ratio_limit {
            return None;
        }
    }

    // 0-pivot warm-basis trial: when the previous iteration's optimal basis already satisfies
    // full `1e-10` primal/dual/complementarity/strong-duality KKT on this subproblem, return it
    // directly without pivoting.
    if let Some(wb) = warm_basis {
        let total_rows = m + 2 * n;
        let mut valid = true;
        for i in 0..n {
            if wb[i] >= total_rows {
                valid = false;
                break;
            }
            for j in (i + 1)..n {
                if wb[i] == wb[j] {
                    valid = false;
                    break;
                }
            }
        }
        if valid {
            if let Some(res) = verify_basis_solution(&mat, q, b, lower, upper, m, n, q_inf, wb, 0) {
                return Some(res);
            }
        }
    }

    // Initial condition-1 diagonal dual-feasible basis from the trust-region box.
    let mut basis = [0_usize; MAX_N];
    let mut basis_mask = 0_u128;
    let mut b_basis = [0.0_f64; MAX_N];
    let mut h = [0.0_f64; MAX_NN];
    let mut x = [0.0_f64; MAX_N];
    let mut y_b = [0.0_f64; MAX_N];
    for j in 0..n {
        let br = if q[j] >= 0.0 {
            b_basis[j] = -lower[j];
            h[j * n + j] = -1.0;
            x[j] = lower[j];
            y_b[j] = q[j];
            m + 2 * j + 1
        } else {
            b_basis[j] = upper[j];
            h[j * n + j] = 1.0;
            x[j] = upper[j];
            y_b[j] = -q[j];
            m + 2 * j
        };
        basis[j] = br;
        if br < 128 {
            basis_mask |= 1_u128 << br;
        }
    }

    let mut pivots = 0_u32;
    let mut since_refactor = 0_u32;
    let mut degenerate_streak = 0_u32;
    let mut a_b = [0.0_f64; MAX_NN];
    let mut row_p = [0.0_f64; MAX_N];
    let mut alpha = [0.0_f64; MAX_N];

    let mut optimal = false;
    while pivots < MAX_PIVOTS {
        let bland = degenerate_streak >= BLAND_STREAK;

        // Pricing: find a violated nonbasic constraint using exact net_scale + IEEE-754 dot
        // roundoff floor for problem rows and per-bound scales for box rows (Bland: lowest index;
        // else most violated `-s`).
        let mut enter: Option<usize> = None;
        let mut best_neg_s = 0.0_f64;
        let mat_rows = mat.as_slice().get(..m * n)?;
        for (r, (row, &br)) in mat_rows.chunks_exact(n).zip(b.iter()).enumerate() {
            if basis_contains(&basis, n, basis_mask, r) {
                continue;
            }
            let dot = row_dot(row, &x, n);
            let s = br - dot;
            if !s.is_finite() {
                return None;
            }
            if s < 0.0 {
                let abs_dot = row_abs_dot(row, &x, n);
                let net_scale = larger_f64(br.abs(), dot.abs());
                let net_tol = 1e-12 * net_scale;
                let roundoff_floor = 16.0 * f64::EPSILON * abs_dot;
                if !net_tol.is_finite() || !roundoff_floor.is_finite() {
                    return None;
                }
                let primal_tol = larger_f64(net_tol, roundoff_floor);
                let neg_s = -s;
                if neg_s > primal_tol {
                    if bland {
                        enter = Some(r);
                        break;
                    }
                    if neg_s > best_neg_s {
                        best_neg_s = neg_s;
                        enter = Some(r);
                    }
                }
            }
        }
        if !bland || enter.is_none() {
            for j in 0..n {
                let ru = m + 2 * j;
                if !basis_contains(&basis, n, basis_mask, ru) {
                    let su = upper[j] - x[j];
                    if !su.is_finite() {
                        return None;
                    }
                    if su < 0.0 {
                        let upper_scale = larger_f64(upper[j].abs(), x[j].abs());
                        let upper_tol = 1e-12 * upper_scale;
                        if !upper_tol.is_finite() {
                            return None;
                        }
                        let neg_s = -su;
                        if neg_s > upper_tol {
                            if bland {
                                enter = Some(ru);
                                break;
                            }
                            if neg_s > best_neg_s {
                                best_neg_s = neg_s;
                                enter = Some(ru);
                            }
                        }
                    }
                }
                let rl = m + 2 * j + 1;
                if !basis_contains(&basis, n, basis_mask, rl) {
                    let sl = x[j] - lower[j];
                    if !sl.is_finite() {
                        return None;
                    }
                    if sl < 0.0 {
                        let lower_scale = larger_f64(lower[j].abs(), x[j].abs());
                        let lower_tol = 1e-12 * lower_scale;
                        if !lower_tol.is_finite() {
                            return None;
                        }
                        let neg_s = -sl;
                        if neg_s > lower_tol {
                            if bland {
                                enter = Some(rl);
                                break;
                            }
                            if neg_s > best_neg_s {
                                best_neg_s = neg_s;
                                enter = Some(rl);
                            }
                        }
                    }
                }
            }
        }

        let Some(p) = enter else {
            optimal = true;
            break;
        };

        let b_p = load_row(&mat, b, lower, upper, m, n, p, &mut row_p)?;
        let mut a_p_max = 0.0_f64;
        for &v in row_p.iter().take(n) {
            a_p_max = larger_f64(a_p_max, v.abs());
        }
        if a_p_max == 0.0 {
            return None;
        }

        // Compute alpha = H^T a_p. If suspiciously small and H has accumulated updates,
        // refactorize once and recompute before giving up.
        let mut alpha_max = 0.0_f64;
        for k in 0..n {
            let mut ak = 0.0_f64;
            for i in 0..n {
                ak += h[i * n + k] * row_p[i];
            }
            if !ak.is_finite() {
                return None;
            }
            alpha[k] = ak;
            alpha_max = larger_f64(alpha_max, ak.abs());
        }
        if alpha_max <= 1e-13 * a_p_max {
            if since_refactor == 0 {
                return None;
            }
            assemble_basis_matrix(&mat, b, lower, upper, m, n, &basis, &mut a_b, &mut b_basis)?;
            h = invert_matrix(&a_b, n)?;
            recompute_xy(&h, &b_basis, q, n, &mut x, &mut y_b)?;
            since_refactor = 0;
            continue;
        }

        // Dual ratio test: min_{k: alpha[k] > piv_tol} y_b[k] / alpha[k].
        let mut y_inf = q_inf;
        for &yk in y_b.iter().take(n) {
            y_inf = larger_f64(y_inf, yk.abs());
        }
        if !y_inf.is_finite() {
            return None;
        }
        let piv_tol = 1e-12 * alpha_max;
        let mut leave: Option<usize> = None;
        let mut best_ratio = f64::INFINITY;
        for k in 0..n {
            if y_b[k] < -1e-9 * y_inf {
                return None;
            }
            let ak = alpha[k];
            if ak <= piv_tol {
                continue;
            }
            let yk = if y_b[k] < 0.0 { 0.0 } else { y_b[k] };
            let ratio = yk / ak;
            if !ratio.is_finite() {
                return None;
            }
            match leave {
                None => {
                    leave = Some(k);
                    best_ratio = ratio;
                }
                Some(cur) => {
                    if ratio < best_ratio {
                        leave = Some(k);
                        best_ratio = ratio;
                    } else if ratio == best_ratio {
                        let prefer = if bland {
                            basis[k] < basis[cur]
                        } else {
                            ak > alpha[cur] || (ak == alpha[cur] && basis[k] < basis[cur])
                        };
                        if prefer {
                            leave = Some(k);
                        }
                    }
                }
            }
        }
        let Some(l) = leave else {
            // Dual unbounded (primal infeasible) -> fail closed to Clarabel.
            return None;
        };

        let ratio_scaled = best_ratio * alpha_max;
        if !ratio_scaled.is_finite() {
            return None;
        }
        if ratio_scaled <= 1e-13 * y_inf {
            degenerate_streak += 1;
        } else {
            degenerate_streak = 0;
        }

        let old_row = basis[l];
        if old_row < 128 {
            basis_mask &= !(1_u128 << old_row);
        }
        if p < 128 {
            basis_mask |= 1_u128 << p;
        }
        basis[l] = p;
        b_basis[l] = b_p;
        pivots += 1;
        since_refactor += 1;

        let need_refactor = since_refactor >= REFACTOR_EVERY || alpha[l] < 1e-8 * alpha_max;
        if need_refactor {
            assemble_basis_matrix(&mat, b, lower, upper, m, n, &basis, &mut a_b, &mut b_basis)?;
            h = invert_matrix(&a_b, n)?;
            since_refactor = 0;
        } else {
            let inv_al = 1.0 / alpha[l];
            if !inv_al.is_finite() {
                return None;
            }
            let mut h_max = 0.0_f64;
            let mut h_finite = true;
            for i in 0..n {
                let h_il = h[i * n + l] * inv_al;
                h[i * n + l] = h_il;
                if !h_il.is_finite() {
                    h_finite = false;
                }
                h_max = larger_f64(h_max, h_il.abs());
                for k in 0..n {
                    if k != l {
                        let v = h[i * n + k] - h_il * alpha[k];
                        h[i * n + k] = v;
                        if !v.is_finite() {
                            h_finite = false;
                        }
                        h_max = larger_f64(h_max, v.abs());
                    }
                }
            }
            if !h_finite || !h_max.is_finite() || h_max > 1e12 {
                assemble_basis_matrix(&mat, b, lower, upper, m, n, &basis, &mut a_b, &mut b_basis)?;
                h = invert_matrix(&a_b, n)?;
                since_refactor = 0;
            }
        }
        recompute_xy(&h, &b_basis, q, n, &mut x, &mut y_b)?;
    }

    if !optimal {
        return None;
    }

    verify_basis_solution(&mat, q, b, lower, upper, m, n, q_inf, &basis, pivots)
}

/// Cold-start wrapper for unit tests.
#[cfg(test)]
pub(crate) fn solve_boxed_lp(local: &ConicProblem, lower: &[f64], upper: &[f64]) -> Option<(ConicSolution, bool)> {
    solve_boxed_lp_warm(local, lower, upper, None).map(|(sol, bf, _)| (sol, bf))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::conic::{solve_lp, ConicProblemBuilder, Csc};

    fn dense_to_csc(rows: &[Vec<f64>], n: usize) -> Csc {
        let m = rows.len();
        let mut colptr = Vec::with_capacity(n + 1);
        let mut rowval = Vec::new();
        let mut nzval = Vec::new();
        colptr.push(0);
        for j in 0..n {
            for (r, row) in rows.iter().enumerate() {
                let v = row[j];
                if v != 0.0 {
                    rowval.push(r);
                    nzval.push(v);
                }
            }
            colptr.push(rowval.len());
        }
        Csc::new(m, n, colptr, rowval, nzval)
    }

    fn solve_ref_with_box(local: &ConicProblem, lower: &[f64], upper: &[f64]) -> ConicSolution {
        let a = local.a();
        let (m, n) = (a.nrows, a.ncols);
        let mut colptr = vec![0];
        let mut rowval = Vec::new();
        let mut nzval = Vec::new();
        for j in 0..n {
            let (lo, hi) = (a.colptr[j], a.colptr[j + 1]);
            rowval.extend_from_slice(&a.rowval[lo..hi]);
            nzval.extend_from_slice(&a.nzval[lo..hi]);
            rowval.extend([m + 2 * j, m + 2 * j + 1]);
            nzval.extend([1.0, -1.0]);
            colptr.push(rowval.len());
        }
        let mut b = local.b().to_vec();
        for (&lo, &hi) in lower.iter().zip(upper) {
            b.extend([hi, -lo]);
        }
        let mut cones = local.cones().to_vec();
        cones.push(Cone::Nonneg(2 * n));
        let full =
            ConicProblemBuilder::new(local.q().to_vec(), Csc::new(m + 2 * n, n, colptr, rowval, nzval), b, cones)
                .build()
                .unwrap();
        solve_lp(&full).unwrap()
    }

    #[test]
    fn matches_clarabel_on_minimax_and_l1_planes() {
        // 4x4 grid with 11-row degenerate minimax active set (mirrors Datum A structure).
        let mut rows = Vec::new();
        let mut b = Vec::new();
        for ix in 0..4_u32 {
            for iy in 0..4_u32 {
                let u = -0.75 + 0.5 * f64::from(ix);
                let v = -0.75 + 0.5 * f64::from(iy);
                let w = -0.5 * f64::from((ix + iy) % 3);
                // Side 0: -u a - v b - c <= -w
                rows.push(vec![-u, -v, -1.0, 0.0]);
                b.push(-w);
                // Side 1:  u a + v b + e <=  w
                rows.push(vec![u, v, 0.0, 1.0]);
                b.push(w);
            }
        }
        let prob = ConicProblemBuilder::new(
            vec![0.0, 0.0, 1.0, -1.0],
            dense_to_csc(&rows, 4),
            b,
            vec![Cone::Nonneg(rows.len())],
        )
        .build()
        .unwrap();
        let lower = [-1.0, -1.0, -2.0, -2.0];
        let upper = [1.0, 1.0, 2.0, 2.0];
        let (fast, box_free) = solve_boxed_lp(&prob, &lower, &upper).expect("fast dual simplex must solve");
        let ref_sol = solve_ref_with_box(&prob, &lower, &upper);
        assert!(box_free, "interior optimum must be box_free");
        assert!((fast.objective - ref_sol.objective).abs() < 1e-11, "{} vs {}", fast.objective, ref_sol.objective);
        assert_eq!(fast.y.len(), prob.m());
        assert_eq!(fast.s.len(), prob.m());
        assert!(fast.residuals.primal <= VERIFY_TOL);
        assert!(fast.residuals.dual <= VERIFY_TOL);
        assert!(fast.residuals.gap_rel <= VERIFY_TOL);
        // Also test active box bound (small radius).
        let lo_tight = [-0.05, -0.05, -0.05, -0.05];
        let hi_tight = [0.05, 0.05, 0.05, 0.05];
        let fast_t = solve_boxed_lp(&prob, &lo_tight, &hi_tight);
        // Tight box around 0 is infeasible because w ranges from 0 to -1, so c >= 0, e <= -1;
        // fast path must fail closed (None) for primal-infeasible subproblem!
        assert!(fast_t.is_none());
    }

    #[test]
    fn matches_clarabel_on_heap_backed_large_m_and_8_vars() {
        // m = 200 (> STACK_MAT_LEN / 8 = 64 -> exercises Heap RowMat path) and n = 8 (MAX_N).
        let n = MAX_N;
        let m = 200;
        let mut rows = Vec::with_capacity(m);
        let mut b = Vec::with_capacity(m);
        for i in 0..m {
            let t = (i as f64 + 1.0) / (m as f64);
            let mut row = Vec::with_capacity(n);
            let mut sum = 0.0;
            for j in 0..n {
                let c = ((i * 7 + j * 13 + 3) % 19) as f64 * 0.1 - 0.9 + 0.05 * t;
                row.push(c);
                sum += c.abs();
            }
            rows.push(row);
            b.push(0.25 * sum + 0.5);
        }
        let q = vec![-1.2, 0.7, -0.4, 1.5, -0.8, 0.3, -1.1, 0.9];
        let prob = ConicProblemBuilder::new(q, dense_to_csc(&rows, n), b, vec![Cone::Nonneg(m)]).build().unwrap();
        let lower = [-1.5; MAX_N];
        let upper = [1.5; MAX_N];
        let (fast, _) = solve_boxed_lp(&prob, &lower, &upper).expect("8-var heap LP must solve");
        let ref_sol = solve_ref_with_box(&prob, &lower, &upper);
        assert!((fast.objective - ref_sol.objective).abs() < 1e-10, "{} vs {}", fast.objective, ref_sol.objective);
    }

    #[test]
    fn bland_anti_cycling_resolves_degenerate_bundle() {
        // 20 redundant constraints all passing through the exact same optimal corner (0, 0, 0),
        // with q = [0, 0, 1] forcing multiple zero-step dual pivots and triggering Bland's rule.
        let mut rows = Vec::new();
        let mut b = Vec::new();
        for k in 0..20_u32 {
            let a = f64::from(k) * 0.125 - 1.0;
            let c = f64::from((k * 5) % 11) * 0.25 - 1.0;
            rows.push(vec![a, c, -1.0]);
            b.push(0.0);
        }
        let prob =
            ConicProblemBuilder::new(vec![0.0, 0.0, 1.0], dense_to_csc(&rows, 3), b, vec![Cone::Nonneg(rows.len())])
                .build()
                .unwrap();
        let lower = [-1.0, -1.0, -1.0];
        let upper = [1.0, 1.0, 1.0];
        let (fast, _) = solve_boxed_lp(&prob, &lower, &upper).expect("degenerate LP must solve");
        let ref_sol = solve_ref_with_box(&prob, &lower, &upper);
        assert!((fast.objective - ref_sol.objective).abs() < 1e-11);
    }

    #[test]
    fn fails_closed_on_unsupported_or_degenerate_inputs() {
        // 1. Oversized n > MAX_N.
        let n_big = MAX_N + 1;
        let prob_big =
            ConicProblemBuilder::new(vec![1.0; n_big], Csc::zeros(1, n_big), vec![1.0], vec![Cone::Nonneg(1)])
                .build()
                .unwrap();
        assert!(solve_boxed_lp(&prob_big, &vec![-1.0; n_big], &vec![1.0; n_big]).is_none());

        // 2. Non-Nonneg cone (Cone::Zero).
        let prob_zero =
            ConicProblemBuilder::new(vec![1.0], dense_to_csc(&[vec![1.0]], 1), vec![0.0], vec![Cone::Zero(1)])
                .build()
                .unwrap();
        assert!(solve_boxed_lp(&prob_zero, &[-1.0], &[1.0]).is_none());

        // 3. Quadratic term P != None.
        let prob_qp =
            ConicProblemBuilder::new(vec![1.0], dense_to_csc(&[vec![1.0]], 1), vec![1.0], vec![Cone::Nonneg(1)])
                .p(Csc::new(1, 1, vec![0, 1], vec![0], vec![1.0]))
                .build()
                .unwrap();
        assert!(solve_boxed_lp(&prob_qp, &[-1.0], &[1.0]).is_none());

        // 4. Infinite or inverted box bounds.
        let prob_ok =
            ConicProblemBuilder::new(vec![1.0], dense_to_csc(&[vec![1.0]], 1), vec![1.0], vec![Cone::Nonneg(1)])
                .build()
                .unwrap();
        assert!(solve_boxed_lp(&prob_ok, &[f64::NEG_INFINITY], &[1.0]).is_none());
        assert!(solve_boxed_lp(&prob_ok, &[2.0], &[1.0]).is_none());

        // 5. Primal infeasible constraints: x <= -2 and -x <= -2.
        let prob_inf = ConicProblemBuilder::new(
            vec![1.0],
            dense_to_csc(&[vec![1.0], vec![-1.0]], 1),
            vec![-2.0, -2.0],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        assert!(solve_boxed_lp(&prob_inf, &[-5.0], &[5.0]).is_none());

        // 6. Extreme ill-conditioning (nearly parallel rows with 1e-15 separation).
        let prob_ill = ConicProblemBuilder::new(
            vec![-1.0, -1.0],
            dense_to_csc(&[vec![1.0, 1.0], vec![1.0, 1.0 + 1e-15]], 2),
            vec![0.0, -1e-15],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        // Either fails closed (None) or returns a verified solution matching 1e-10 KKT!
        if let Some((sol, _)) = solve_boxed_lp(&prob_ill, &[-10.0, -10.0], &[10.0, 10.0]) {
            assert!(sol.residuals.primal <= VERIFY_TOL);
            assert!(sol.residuals.dual <= VERIFY_TOL);
            assert!(sol.residuals.gap_rel <= VERIFY_TOL);
        }
    }

    #[test]
    fn warm_basis_hits_zero_pivots_and_falls_back_on_stale_or_invalid_basis() {
        let mut rows = Vec::new();
        let mut b = Vec::new();
        for ix in 0..4_u32 {
            for iy in 0..4_u32 {
                let u = -0.75 + 0.5 * f64::from(ix);
                let v = -0.75 + 0.5 * f64::from(iy);
                let w = 0.05 * u - 0.03 * v + 0.01 * ((ix + iy) % 3) as f64;
                rows.push(vec![-u, -v, -1.0, 0.0]);
                b.push(-w);
                rows.push(vec![u, v, 0.0, 1.0]);
                b.push(w);
            }
        }
        let prob = ConicProblemBuilder::new(
            vec![0.0, 0.0, 1.0, -1.0],
            dense_to_csc(&rows, 4),
            b,
            vec![Cone::Nonneg(rows.len())],
        )
        .build()
        .unwrap();
        let lower = [-1.0; 4];
        let upper = [1.0; 4];
        let (cold, cold_bf, opt_basis) = solve_boxed_lp_warm(&prob, &lower, &upper, None).unwrap();
        assert!(cold_bf, "interior vertex must be box_free");
        assert!(cold.iterations > 0);

        // Warm-starting with the optimal basis hits the 0-pivot LU KKT fast path identically.
        let (warm, warm_bf, warm_b) = solve_boxed_lp_warm(&prob, &lower, &upper, Some(&opt_basis)).unwrap();
        assert_eq!(warm.iterations, 0);
        assert_eq!(warm_bf, cold_bf);
        assert_eq!(warm_b, opt_basis);
        assert_eq!(warm.objective.to_bits(), cold.objective.to_bits());
        assert_eq!(warm.x, cold.x);

        // Slope-clamped box is feasible and box-active (`box_free == false`); stale interior
        // `opt_basis` misses the 0-pivot check and falls back cleanly to dual simplex.
        let tight_lo = [-0.01, -0.01, -1.0, -1.0];
        let tight_hi = [0.01, 0.01, 1.0, 1.0];
        let (tight, tight_bf, _) = solve_boxed_lp_warm(&prob, &tight_lo, &tight_hi, Some(&opt_basis)).unwrap();
        assert!(!tight_bf);
        let ref_tight = solve_ref_with_box(&prob, &tight_lo, &tight_hi);
        assert!((tight.objective - ref_tight.objective).abs() < 1e-10);

        // Infeasible box fails closed (`None`) even when given a previously optimal `warm_basis`.
        assert!(solve_boxed_lp_warm(&prob, &[-0.01; 4], &[0.01; 4], Some(&opt_basis)).is_none());

        // Duplicate or out-of-range warm_basis entries are cleanly ignored (fallback to cold-start).
        let dup_basis = [0, 0, 1, 2, 0, 0, 0, 0];
        let (dup_sol, _, _) = solve_boxed_lp_warm(&prob, &lower, &upper, Some(&dup_basis)).unwrap();
        assert!((dup_sol.objective - cold.objective).abs() < 1e-12);
        let oob_basis = [999, 1, 2, 3, 0, 0, 0, 0];
        let (oob_sol, _, _) = solve_boxed_lp_warm(&prob, &lower, &upper, Some(&oob_basis)).unwrap();
        assert!((oob_sol.objective - cold.objective).abs() < 1e-12);
    }

    #[test]
    fn small_scale_feasible_and_infeasible_constraints_are_never_ignored() {
        // Wave-1 Repro A1: unfloored per-row primal & box tolerances across 1e-13..1e-100.
        for &scale in &[1e-13_f64, 1e-14, 1e-15, 1e-20, 1e-50, 1e-100] {
            // Feasible: min -x s.t. x <= 0 on [-scale, scale] -> exact x* = 0.0, box_free = true.
            let prob_feas =
                ConicProblemBuilder::new(vec![-1.0], dense_to_csc(&[vec![1.0]], 1), vec![0.0], vec![Cone::Nonneg(1)])
                    .build()
                    .unwrap();
            let (sol, box_free) =
                solve_boxed_lp(&prob_feas, &[-scale], &[scale]).expect("small-scale feasible LP must solve");
            assert!(box_free, "scale={scale:e}: interior x*=0 must be box_free");
            assert!(sol.x[0].abs() <= 1e-12 * scale, "scale={scale:e}: x={} violated x<=0", sol.x[0]);

            // Strictly infeasible: x <= -scale and -x <= -scale on [-scale, scale] -> None.
            let prob_infeas = ConicProblemBuilder::new(
                vec![1.0],
                dense_to_csc(&[vec![1.0], vec![-1.0]], 1),
                vec![-scale, -scale],
                vec![Cone::Nonneg(2)],
            )
            .build()
            .unwrap();
            assert!(
                solve_boxed_lp(&prob_infeas, &[-scale], &[scale]).is_none(),
                "scale={scale:e}: strictly infeasible LP must return None"
            );
        }
    }

    #[test]
    fn small_and_multiscale_q_rejects_stale_warm_basis_and_negative_box_multipliers() {
        // Wave-1 Repro A2: min +q * x s.t. x <= 10 on [-1, 1] with stale warm_basis = [upper_0].
        for &qv in &[1e-11_f64, 1e-12, 1e-15, 1e-50, 1e-100] {
            let prob =
                ConicProblemBuilder::new(vec![qv], dense_to_csc(&[vec![1.0]], 1), vec![10.0], vec![Cone::Nonneg(1)])
                    .build()
                    .unwrap();
            let stale_upper = [1, 0, 0, 0, 0, 0, 0, 0];
            let (sol, box_free, basis) = solve_boxed_lp_warm(&prob, &[-1.0], &[1.0], Some(&stale_upper))
                .expect("small-q LP must recover true minimum after rejecting stale warm basis");
            assert!(!box_free, "q={qv:e}: lower bound is active so box_free must be false");
            assert_eq!(basis[0], 2, "q={qv:e}: optimal basis must be lower_0 (row 2)");
            assert!((sol.x[0] + 1.0).abs() <= 1e-12, "q={qv:e}: expected x=-1, got {}", sol.x[0]);
            assert!((sol.objective + qv).abs() <= 1e-12 * qv, "q={qv:e}: obj={}", sol.objective);
        }

        // Sub-threshold nonzero q (0 < q_inf < MIN_POS_Q) fails closed.
        let prob_tiny_q =
            ConicProblemBuilder::new(vec![1e-101], dense_to_csc(&[vec![1.0]], 1), vec![10.0], vec![Cone::Nonneg(1)])
                .build()
                .unwrap();
        assert!(solve_boxed_lp(&prob_tiny_q, &[-1.0], &[1.0]).is_none());

        // Exact zero objective (q_inf == 0.0) succeeds with strict zero multipliers.
        let prob_zero_q =
            ConicProblemBuilder::new(vec![0.0], dense_to_csc(&[vec![1.0]], 1), vec![0.5], vec![Cone::Nonneg(1)])
                .build()
                .unwrap();
        let (sol_z, _, _) = solve_boxed_lp_warm(&prob_zero_q, &[-1.0], &[1.0], None).unwrap();
        assert!(sol_z.x[0] <= 0.5 && sol_z.x[0] >= -1.0);
        assert_eq!(sol_z.y[0], 0.0);

        // Wave-1 Repro A2b: min x_0 + 1e12 * x_1 s.t. x_0 <= 10 on [-1, 1]^2 with stale
        // warm_basis = [upper_0 (1), lower_1 (4)] (produces y_raw = [-1.0, 1e12]).
        let prob_a2b = ConicProblemBuilder::new(
            vec![1.0, 1e12],
            dense_to_csc(&[vec![1.0, 0.0]], 2),
            vec![10.0],
            vec![Cone::Nonneg(1)],
        )
        .build()
        .unwrap();
        let stale_a2b = [1, 4, 0, 0, 0, 0, 0, 0];
        let (sol_a2b, bf_a2b, _) =
            solve_boxed_lp_warm(&prob_a2b, &[-1.0, -1.0], &[1.0, 1.0], Some(&stale_a2b)).unwrap();
        assert!(!bf_a2b);
        assert!((sol_a2b.x[0] + 1.0).abs() <= 1e-12, "expected x0=-1, got {}", sol_a2b.x[0]);
        assert!((sol_a2b.x[1] + 1.0).abs() <= 1e-12, "expected x1=-1, got {}", sol_a2b.x[1]);

        // Coupled multi-scale q: A_B = [[1, 1], [0, -1]] with q = [1.0, 1e12] gives y_raw = [-1.0, 1e12-1];
        // warm_basis = [row 0, lower_1 (4)] must be rejected via per-column dual stationarity & sign check.
        let prob_coupled = ConicProblemBuilder::new(
            vec![1.0, 1e12],
            dense_to_csc(&[vec![1.0, 1.0]], 2),
            vec![0.0],
            vec![Cone::Nonneg(1)],
        )
        .build()
        .unwrap();
        let stale_coupled = [0, 4, 0, 0, 0, 0, 0, 0];
        let (sol_c, _, _) =
            solve_boxed_lp_warm(&prob_coupled, &[-1.0, -1.0], &[1.0, 1.0], Some(&stale_coupled)).unwrap();
        assert!((sol_c.x[0] + 1.0).abs() <= 1e-12 && (sol_c.x[1] + 1.0).abs() <= 1e-12);
    }

    #[test]
    fn multiscale_primal_infeasible_box_escape_and_modest_mix_are_sound() {
        // Wave-1 Repro A5f-4: inactive 1e6*x1 <= 2e6 + active x0,x1 <= 1e-7 in box [-1e-6, 1e-6].
        for &big in &[1e5_f64, 1e6] {
            let prob = ConicProblemBuilder::new(
                vec![-1.0, -1.0],
                dense_to_csc(&[vec![0.0, big], vec![1.0, 0.0], vec![0.0, 1.0], vec![-1.0, 0.0], vec![0.0, -1.0]], 2),
                vec![2.0 * big, 1e-7, 1e-7, 1.0, 1.0],
                vec![Cone::Nonneg(5)],
            )
            .build()
            .unwrap();
            let (sol, box_free) =
                solve_boxed_lp(&prob, &[-1e-6, -1e-6], &[1e-6, 1e-6]).expect("A5f-4 modest mix must solve");
            assert!(box_free);
            assert!((sol.x[0] - 1e-7).abs() <= 1e-17, "big={big:e}: x0={}", sol.x[0]);
            assert!((sol.x[1] - 1e-7).abs() <= 1e-17, "big={big:e}: x1={}", sol.x[1]);
        }
        // Ratio > 1e6 fails closed to Clarabel (Ruiz equilibration).
        let prob_wide = ConicProblemBuilder::new(
            vec![-1.0, -1.0],
            dense_to_csc(&[vec![0.0, 1e7], vec![1.0, 0.0]], 2),
            vec![2e7, 1e-7],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        assert!(solve_boxed_lp(&prob_wide, &[-1e-6, -1e-6], &[1e-6, 1e-6]).is_none());

        // Wave-1 Repro A3/A5f-2: big*x1 <= big, x0 <= -1, -x0 <= -1 (strictly infeasible).
        // Tested both below (`1e4`, `1e6`) and above (`1e13..1e149`) the dynamic-range gate.
        for &big in &[1e4_f64, 1e6, 1e13, 1e15, 1e50, 1e100, 1e149] {
            let prob = ConicProblemBuilder::new(
                vec![1.0, 0.0],
                dense_to_csc(&[vec![0.0, big], vec![1.0, 0.0], vec![-1.0, 0.0]], 2),
                vec![big, -1.0, -1.0],
                vec![Cone::Nonneg(3)],
            )
            .build()
            .unwrap();
            assert!(
                solve_boxed_lp(&prob, &[-2.0, -2.0], &[2.0, 2.0]).is_none(),
                "big={big:e}: strictly infeasible multi-scale LP must return None"
            );
        }

        // Wave-1 Repro A5d/A5f-3c: -big*x0 <= -100*big (x0 >= 100) in box [-1, 1] -> zero box escape!
        for &big in &[1e5_f64, 1e6, 1e12, 1e15] {
            let prob = ConicProblemBuilder::new(
                vec![1.0],
                dense_to_csc(&[vec![-big]], 1),
                vec![-100.0 * big],
                vec![Cone::Nonneg(1)],
            )
            .build()
            .unwrap();
            assert!(
                solve_boxed_lp(&prob, &[-1.0], &[1.0]).is_none(),
                "big={big:e}: box-infeasible LP must never escape [-1, 1]"
            );
        }

        // All-zero infeasible row `0 * x <= -1e-20` fails closed.
        let prob_zrow =
            ConicProblemBuilder::new(vec![1.0], Csc::zeros(1, 1), vec![-1e-20], vec![Cone::Nonneg(1)]).build().unwrap();
        assert!(solve_boxed_lp(&prob_zrow, &[-1.0], &[1.0]).is_none());
    }

    #[test]
    fn extreme_magnitudes_and_comp_limit_overflow_fail_closed() {
        // Wave-1 Repro A4: a_max = 1e149, q = 1e149, b = 1e149, x in [-1e20, 1e20] -> None.
        let prob_a4 =
            ConicProblemBuilder::new(vec![1e149], dense_to_csc(&[vec![1e149]], 1), vec![1e149], vec![Cone::Nonneg(1)])
                .build()
                .unwrap();
        assert!(solve_boxed_lp(&prob_a4, &[-1e20], &[1e20]).is_none());

        // Directly exercise `verify_basis_solution` when `comp_limit = VERIFY_TOL * y * local_scale`
        // overflows to `+Inf` (bypassing MAX_DATA_MAG) to prove the `!comp_limit.is_finite()` guard.
        let prob_ovf =
            ConicProblemBuilder::new(vec![-1e170], dense_to_csc(&[vec![1.0]], 1), vec![1e170], vec![Cone::Nonneg(1)])
                .build()
                .unwrap();
        let (mat, _, _) = RowMat::from_csc(&prob_ovf).unwrap();
        let basis = [0, 0, 0, 0, 0, 0, 0, 0];
        assert!(verify_basis_solution(&mat, prob_ovf.q(), prob_ovf.b(), &[-1e170], &[1e170], 1, 1, 1e170, &basis, 0,)
            .is_none());
    }

    #[test]
    fn large_unrelated_variable_cannot_pollute_per_row_primal_tolerance() {
        // x1 sits at 1e12 while x0 has tiny constraints (1e-7 scale) with zero coefficient on x1.
        // Feasible: min -x0 - x1 s.t. x1 <= 1e12, x0 <= 1e-7 -> must enforce x0 == 1e-7.
        let prob_feas = ConicProblemBuilder::new(
            vec![-1.0, -1.0],
            dense_to_csc(&[vec![0.0, 1.0], vec![1.0, 0.0]], 2),
            vec![1e12, 1e-7],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        let (sol, _) =
            solve_boxed_lp(&prob_feas, &[-1e-6, 0.0], &[1e-6, 1e12]).expect("disjoint-scale feasible LP must solve");
        assert!((sol.x[0] - 1e-7).abs() <= 1e-17, "x0={} ignored x0<=1e-7", sol.x[0]);
        assert!((sol.x[1] - 1e12).abs() <= 1.0, "x1={}", sol.x[1]);

        // Infeasible in x0 only: x0 <= -1e-7 and -x0 <= -1e-7 alongside x1 <= 1e12 -> None.
        let prob_infeas = ConicProblemBuilder::new(
            vec![1.0, -1.0],
            dense_to_csc(&[vec![0.0, 1.0], vec![1.0, 0.0], vec![-1.0, 0.0]], 2),
            vec![1e12, -1e-7, -1e-7],
            vec![Cone::Nonneg(3)],
        )
        .build()
        .unwrap();
        assert!(
            solve_boxed_lp(&prob_infeas, &[-1e-6, 0.0], &[1e-6, 1e12]).is_none(),
            "large unrelated x1=1e12 must not blind x0 infeasibility at 1e-7"
        );
    }

    #[test]
    fn asymmetric_box_per_bound_scales_prevent_escapes_and_wrong_objectives() {
        // Wave-2 Repro B2a: feasible 2D LP on [0, hi]^2 where x1 = 0 is active (true obj = -10*rhs0).
        for &(hi, rhs0, rhs1) in &[(1e6_f64, 1e-8_f64, 2e-7_f64), (1e8, 1e-6, 2e-5), (1e15, 1e1, 2e2)] {
            let prob = ConicProblemBuilder::new(
                vec![-10.0, -1.0],
                dense_to_csc(&[vec![1.0, 1.0], vec![2.0, 0.0]], 2),
                vec![rhs0, rhs1],
                vec![Cone::Nonneg(2)],
            )
            .build()
            .unwrap();
            let (sol, bf) =
                solve_boxed_lp(&prob, &[0.0, 0.0], &[hi, hi]).expect("B2a asymmetric-box feasible LP must solve");
            assert!(!bf, "B2a hi={hi:e}: lower_1 is active so box_free must be false");
            assert!(sol.x[1] >= 0.0, "B2a hi={hi:e}: x1={} escaped lower=0.0", sol.x[1]);
            assert!((sol.x[0] - rhs0).abs() <= 1e-12 * rhs0, "B2a hi={hi:e}: x0={}", sol.x[0]);
            assert!(sol.x[1].abs() <= 1e-12 * rhs0, "B2a hi={hi:e}: x1={}", sol.x[1]);
            let exp_obj = -10.0 * rhs0;
            assert!(
                (sol.objective - exp_obj).abs() <= 1e-11 * exp_obj.abs(),
                "B2a hi={hi:e}: expected obj={exp_obj:e}, got {:e}",
                sol.objective
            );
        }

        // Wave-2 Repro B2d: mirror upper-bound escape on [-1e8, 0.0]^2.
        let prob_b2d = ConicProblemBuilder::new(
            vec![10.0, 1.0],
            dense_to_csc(&[vec![-1.0, -1.0], vec![-2.0, 0.0]], 2),
            vec![1e-6, 2e-5],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        let (sol_d, bf_d) =
            solve_boxed_lp(&prob_b2d, &[-1e8, -1e8], &[0.0, 0.0]).expect("B2d asymmetric-upper feasible LP must solve");
        assert!(!bf_d, "B2d: upper_1 is active so box_free must be false");
        assert!(sol_d.x[1] <= 0.0, "B2d: x1={} escaped upper=0.0", sol_d.x[1]);
        assert!((sol_d.x[0] + 1e-6).abs() <= 1e-17, "B2d: x0={}", sol_d.x[0]);
        assert!((sol_d.objective + 1e-5).abs() <= 1e-16, "B2d: obj={}", sol_d.objective);

        // Wave-2 Repro B2b + unit-scale [0.0, 1.0] x <= -1e-13: strictly infeasible asymmetric box.
        for &(hi, v) in &[(1e6_f64, 1e-7_f64), (1e8, 1e-5), (1e10, 1e-6), (1.0, 1e-13)] {
            let prob =
                ConicProblemBuilder::new(vec![-1.0], dense_to_csc(&[vec![1.0]], 1), vec![-v], vec![Cone::Nonneg(1)])
                    .build()
                    .unwrap();
            assert!(
                solve_boxed_lp(&prob, &[0.0], &[hi]).is_none(),
                "B2b hi={hi:e}, v={v:e}: strictly infeasible asymmetric box must return None"
            );
        }

        // Wave-2 Repro B2c: warm-basis feasible negative-box escape min +x s.t. -x <= 10 on [0, 1e15].
        let prob_b2c =
            ConicProblemBuilder::new(vec![1.0], dense_to_csc(&[vec![-1.0]], 1), vec![10.0], vec![Cone::Nonneg(1)])
                .build()
                .unwrap();
        let stale_row0 = [0, 0, 0, 0, 0, 0, 0, 0];
        let (sol_c, bf_c, basis_c) = solve_boxed_lp_warm(&prob_b2c, &[0.0], &[1e15], Some(&stale_row0))
            .expect("B2c must reject stale warm basis and solve to x=0");
        assert!(!bf_c, "B2c: lower_0 is active");
        assert_eq!(basis_c[0], 2, "B2c: optimal basis must be lower_0 (row 2)");
        assert!(sol_c.x[0] >= 0.0 && sol_c.x[0].abs() <= 1e-12, "B2c: x={}", sol_c.x[0]);

        // Reviewer-2 2D asymmetric box: min x0 + 10*x1 s.t. -x0 - x1 <= -1e-5 on [-1e8, 0] x [0, 1].
        let prob_2d = ConicProblemBuilder::new(
            vec![1.0, 10.0],
            dense_to_csc(&[vec![-1.0, -1.0]], 2),
            vec![-1e-5],
            vec![Cone::Nonneg(1)],
        )
        .build()
        .unwrap();
        let (sol_2d, bf_2d) =
            solve_boxed_lp(&prob_2d, &[-1e8, 0.0], &[0.0, 1.0]).expect("2D asymmetric box LP must solve");
        assert!(!bf_2d, "2D asymmetric box: upper_0 is active");
        assert!(sol_2d.x[0] <= 0.0 && sol_2d.x[0].abs() <= 1e-16, "2D: x0={}", sol_2d.x[0]);
        assert!((sol_2d.x[1] - 1e-5).abs() <= 1e-16, "2D: x1={}", sol_2d.x[1]);
        assert!((sol_2d.objective - 1e-4).abs() <= 1e-15, "2D: obj={}", sol_2d.objective);
    }

    #[test]
    fn zero_col_scale_negative_multipliers_are_rejected() {
        // Wave-2 Repro B1a (unit-scale 3x3) and B1c (multi-scale qbig): q[0] == 0.0, stale
        // warm_basis = [0, 1, 2] yields y_raw = [y_neg, y_neg, qbig] with col_scale[0] == 0.0.
        let cases = [
            (1e-12_f64, 1.0_f64, 0.5_f64, 1e15_f64),
            (1e-6, 1e6, 0.5, 1e8),
            (1e-6, 1e7, 5.0, 1e8),
            (1e-5, 1e8, 5.0, 1e7),
        ];
        let stale = [0, 1, 2, 0, 0, 0, 0, 0];
        for &(eps, qbig, neg_y, box_t) in &cases {
            let rows = vec![vec![1.0, eps, 0.0], vec![-1.0, 0.0, eps], vec![0.0, -1.0, 1.0]];
            let q = vec![0.0, qbig + neg_y * eps, -(qbig - neg_y * eps)];
            let prob = ConicProblemBuilder::new(q, dense_to_csc(&rows, 3), vec![0.0, 0.0, 1.0], vec![Cone::Nonneg(3)])
                .build()
                .unwrap();
            let lo = [-box_t; 3];
            let hi = [box_t; 3];

            // Direct verify_basis_solution on the stale negative-multiplier basis must return None.
            let (mat, _, _) = RowMat::from_csc(&prob).unwrap();
            let q_inf = larger_f64(prob.q()[1].abs(), prob.q()[2].abs());
            assert!(
                verify_basis_solution(&mat, prob.q(), prob.b(), &lo, &hi, 3, 3, q_inf, &stale, 0).is_none(),
                "B1 (eps={eps:e}, qbig={qbig:e}): verify_basis_solution must reject y_raw=-{neg_y}"
            );

            // Warm-start solve must either reject stale basis and find strictly better box optimum,
            // or fail closed (None) to Clarabel — never accepting suboptimal obj = -qbig / bf = true.
            if let Some((sol, bf, _)) = solve_boxed_lp_warm(&prob, &lo, &hi, Some(&stale)) {
                assert!(!bf, "B1 (eps={eps:e}, qbig={qbig:e}): true optimum is box-active");
                assert!(
                    sol.objective < -qbig - 10.0,
                    "B1 (eps={eps:e}, qbig={qbig:e}): returned suboptimal obj={:e}",
                    sol.objective
                );
            }
        }
    }

    #[test]
    fn dual_ratio_exact_tiebreak_and_neg_y_objective_guard_prevent_b3() {
        // Wave-2 Repro B3: cond(A) = 2 near-parallel dual ratios with large box [-t, t]^2.
        for &(qsc, dq, t) in &[(1e6_f64, 1e-9_f64, 1e8_f64), (1e14, 1e-1, 1e15)] {
            let prob = ConicProblemBuilder::new(
                vec![-(0.5 * qsc - dq), qsc + dq],
                dense_to_csc(&[vec![1.0, 1.0], vec![0.5, -1.0]], 2),
                vec![0.0, 0.0],
                vec![Cone::Nonneg(2)],
            )
            .build()
            .unwrap();
            let lo = [-t, -t];
            let hi = [t, t];

            // Direct verify_basis_solution on suboptimal [row 0, row 1] (x = [0, 0]) must reject!
            let (mat, _, _) = RowMat::from_csc(&prob).unwrap();
            let q_inf = larger_f64(prob.q()[0].abs(), prob.q()[1].abs());
            let subopt = [0, 1, 0, 0, 0, 0, 0, 0];
            assert!(
                verify_basis_solution(&mat, prob.q(), prob.b(), &lo, &hi, 2, 2, q_inf, &subopt, 0).is_none(),
                "B3 qsc={qsc:e}: verify_basis_solution must reject suboptimal [0, 0] with negative y_raw"
            );

            // Both cold-start and warm-start from [0, 1] must never return suboptimal [0, 0] / bf = true.
            for wb in [None, Some(&subopt)] {
                if let Some((sol, bf, _)) = solve_boxed_lp_warm(&prob, &lo, &hi, wb) {
                    assert!(!bf, "B3 qsc={qsc:e}: true box optimum must have box_free = false");
                    assert!(
                        sol.objective < -0.1,
                        "B3 qsc={qsc:e}: returned suboptimal obj={:e} at x={:?}",
                        sol.objective,
                        sol.x
                    );
                    assert!((sol.x[0] + t).abs() <= 1e-10 * t, "B3 qsc={qsc:e}: x0={:e}", sol.x[0]);
                    assert!((sol.x[1] + 0.5 * t).abs() <= 1e-10 * t, "B3 qsc={qsc:e}: x1={:e}", sol.x[1]);
                }
            }
        }
    }

    #[test]
    fn catastrophic_row_cancellation_fails_closed() {
        // Wave-2 Repro B4: strictly infeasible x0 - x1 <= -1, -x0 + x1 <= -1 on [-L, L]^2.
        for &l in &[1e12_f64, 1e13, 1e14] {
            let prob = ConicProblemBuilder::new(
                vec![-1.0, -1.0],
                dense_to_csc(&[vec![1.0, -1.0], vec![-1.0, 1.0]], 2),
                vec![-1.0, -1.0],
                vec![Cone::Nonneg(2)],
            )
            .build()
            .unwrap();
            assert!(
                solve_boxed_lp(&prob, &[-l, -l], &[l, l]).is_none(),
                "B4 L={l:e}: catastrophic row cancellation on infeasible LP must fail closed"
            );
        }
    }

    #[test]
    fn moderate_row_cancellation_pricing_and_verification_are_sound() {
        // 1a. Wave-3 C4b cold-start 3D feasible LP (`q2 = 1e3, coeff = 1e-3`, ratio ~8e7):
        // x_0 - x_1 <= 1, -x_0 + x_1 - 1e-3*x_2 <= -1.00005, -x_2 <= 0, x_0 <= 4e7
        // -> true x* = [4e7, 4e7 - 1, 0.05], obj* = -79,999,949.0 (NOT -79,999,999.0).
        let prob_3d_fast = ConicProblemBuilder::new(
            vec![-1.0, -1.0, 1e3],
            dense_to_csc(&[vec![1.0, -1.0, 0.0], vec![-1.0, 1.0, -1e-3], vec![0.0, 0.0, -1.0], vec![1.0, 0.0, 0.0]], 3),
            vec![1.0, -1.00005, 0.0, 4e7],
            vec![Cone::Nonneg(4)],
        )
        .build()
        .unwrap();
        let (sol_3d_fast, _) = solve_boxed_lp(&prob_3d_fast, &[-4e7, -4e7, 0.0], &[4e7, 4e7, 100.0])
            .expect("3D C4b-FEAS (q2=1e3, coeff=1e-3) cold-start LP must solve");
        assert!((sol_3d_fast.x[0] - 4e7).abs() <= 1e-4, "3D C4b-FEAS fast: x0={}", sol_3d_fast.x[0]);
        assert!((sol_3d_fast.x[1] - (4e7 - 1.0)).abs() <= 1e-4, "3D C4b-FEAS fast: x1={}", sol_3d_fast.x[1]);
        assert!((sol_3d_fast.x[2] - 0.05).abs() <= 1e-4, "3D C4b-FEAS fast: x2={}", sol_3d_fast.x[2]);
        assert!(
            (sol_3d_fast.objective + 79_999_949.0).abs() <= 1e-1,
            "3D C4b-FEAS fast: expected obj=-7.9999949e7, got {:e}",
            sol_3d_fast.objective
        );

        // 1b. Wave-3 C4b cold-start 3D feasible LP (`q2 = 1e6, coeff = 1e-5`, ratio ~8e7):
        // true x* = [4e7, 4e7 - 1, 5.0], obj* = -74,999,999.0. Must NEVER accept the infeasible
        // wrong vertex [4e7, 39999998.99995, 0.0] (obj = -79,999,999.0); either solves accurately
        // or fails closed (`None`, since 1-pass LU gap_rel ~4.2e-10 > VERIFY_TOL) to Clarabel.
        let prob_3d = ConicProblemBuilder::new(
            vec![-1.0, -1.0, 1e6],
            dense_to_csc(&[vec![1.0, -1.0, 0.0], vec![-1.0, 1.0, -1e-5], vec![0.0, 0.0, -1.0], vec![1.0, 0.0, 0.0]], 3),
            vec![1.0, -1.00005, 0.0, 4e7],
            vec![Cone::Nonneg(4)],
        )
        .build()
        .unwrap();
        let (mat_3d, _, _) = RowMat::from_csc(&prob_3d).unwrap();
        let wrong_3d_basis = [4, 1, 9, 0, 0, 0, 0, 0];
        assert!(
            verify_basis_solution(
                &mat_3d,
                prob_3d.q(),
                prob_3d.b(),
                &[-4e7, -4e7, 0.0],
                &[4e7, 4e7, 100.0],
                4,
                3,
                1e6,
                &wrong_3d_basis,
                0,
            )
            .is_none(),
            "3D C4b-FEAS (q2=1e6, coeff=1e-5): must reject wrong infeasible vertex [4e7, 4e7-1.00005, 0]"
        );
        match solve_boxed_lp(&prob_3d, &[-4e7, -4e7, 0.0], &[4e7, 4e7, 100.0]) {
            Some((sol_3d, _)) => {
                assert!((sol_3d.x[0] - 4e7).abs() <= 1e-4, "3D C4b-FEAS: x0={}", sol_3d.x[0]);
                assert!((sol_3d.x[1] - (4e7 - 1.0)).abs() <= 1e-4, "3D C4b-FEAS: x1={}", sol_3d.x[1]);
                assert!((sol_3d.x[2] - 5.0).abs() <= 1e-3, "3D C4b-FEAS: x2={}", sol_3d.x[2]);
                assert!(
                    (sol_3d.objective + 74_999_999.0).abs() <= 1e3,
                    "3D C4b-FEAS: expected obj=-7.4999999e7, got {:e}",
                    sol_3d.objective
                );
            }
            None => {
                // Fail-closed to Clarabel recovers the true optimum `-74,999,999.0`.
                let ref_3d = solve_ref_with_box(&prob_3d, &[-4e7, -4e7, 0.0], &[4e7, 4e7, 100.0]);
                assert!(
                    (ref_3d.objective + 74_999_999.0).abs() <= 1.0,
                    "3D C4b-FEAS Clarabel fallback: got {:e}",
                    ref_3d.objective
                );
            }
        }

        // 2. Wave-3 C4b cold-start 2D feasible LP (`L = 4e7`):
        // x_0 - x_1 <= 1.0, -x_0 + (1 + 2e-12)*x_1 <= -1.0 + 4e-5 -> exact f64 intersection
        // x_1 = ((-1 + 4e-5) + 1) / ((1 + 2e-12) - 1) ~ 2.00004424e7, obj ~ -4.00008859e7 (NOT -8e7).
        let a11 = 1.0_f64 + 2e-12;
        let b1 = -1.0_f64 + 4e-5;
        let prob_2d = ConicProblemBuilder::new(
            vec![-1.0, -1.0],
            dense_to_csc(&[vec![1.0, -1.0], vec![-1.0, a11]], 2),
            vec![1.0, b1],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        let (sol_2d, _) =
            solve_boxed_lp(&prob_2d, &[-4e7, -4e7], &[4e7, 4e7]).expect("2D C4b-FEAS cold-start LP must solve");
        let exact_x1 = (b1 + 1.0) / (a11 - 1.0);
        let exact_x0 = exact_x1 + 1.0;
        let exact_obj = -(exact_x0 + exact_x1);
        assert!(
            (sol_2d.objective - exact_obj).abs() <= 1e-4,
            "2D C4b-FEAS: expected obj={exact_obj:e}, got {:e} at x={:?}",
            sol_2d.objective,
            sol_2d.x
        );
        assert!((sol_2d.x[0] - exact_x0).abs() <= 1e-4, "2D C4b-FEAS: x0={}", sol_2d.x[0]);
        assert!((sol_2d.x[1] - exact_x1).abs() <= 1e-4, "2D C4b-FEAS: x1={}", sol_2d.x[1]);

        // 3. Wave-3 C4b-INFEAS (`L = 4e7, v = 5e-5`): strictly infeasible LP must return None.
        let prob_infeas = ConicProblemBuilder::new(
            vec![-1.0, -1.0],
            dense_to_csc(&[vec![1.0, -1.0], vec![-1.0, 1.0]], 2),
            vec![1.0, -(1.0 + 5e-5)],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        assert!(
            solve_boxed_lp(&prob_infeas, &[-4e7, -4e7], &[4e7, 4e7]).is_none(),
            "C4b-INFEAS (L=4e7, v=5e-5) must return None"
        );

        // 4. Wave-3 C4b-WARM-0.5PCT (`L = 4e7, v = 5e-3`): warm-start on [row 1, upper_0] must
        // fail closed (both verify_basis_solution and solve_boxed_lp_warm return None).
        let prob_warm_infeas = ConicProblemBuilder::new(
            vec![-1.0, -1.0],
            dense_to_csc(&[vec![1.0, -1.0], vec![-1.0, 1.0]], 2),
            vec![1.0, -(1.0 + 5e-3)],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        let wb = [1, 2, 0, 0, 0, 0, 0, 0];
        let (mat, _, _) = RowMat::from_csc(&prob_warm_infeas).unwrap();
        assert!(
            verify_basis_solution(
                &mat,
                prob_warm_infeas.q(),
                prob_warm_infeas.b(),
                &[-4e7, -4e7],
                &[4e7, 4e7],
                2,
                2,
                1.0,
                &wb,
                0,
            )
            .is_none(),
            "C4b-WARM-0.5PCT: verify_basis_solution must reject 0.5% row violation"
        );
        assert!(
            solve_boxed_lp_warm(&prob_warm_infeas, &[-4e7, -4e7], &[4e7, 4e7], Some(&wb)).is_none(),
            "C4b-WARM-0.5PCT: warm-start infeasible LP must return None"
        );
    }

    #[test]
    fn neg_y_objective_guard_uses_net_scale_exact_span_and_underflow_hardening() {
        // 1. Wave-3 4D C3a-B3: zero-sum (x_0, x_1) inflates abs_qx while (x_2, x_3) has B3;
        // warm_basis = [0, 1, 2, 3] must be rejected so solve reaches obj = -0.15625 (NOT 0.0).
        let prob_4d = ConicProblemBuilder::new(
            vec![1e5, -1e5, -(0.5e6 - 1e-9), 1e6 + 1e-9],
            dense_to_csc(
                &[
                    vec![-1.0, 0.0, 0.0, 0.0],
                    vec![0.0, 1.0, 0.0, 0.0],
                    vec![0.0, 0.0, 1.0, 1.0],
                    vec![0.0, 0.0, 0.5, -1.0],
                ],
                4,
            ),
            vec![-1e6, 1e6, 0.0, 0.0],
            vec![Cone::Nonneg(4)],
        )
        .build()
        .unwrap();
        let lo_4d = [-1e6, -1e6, -1e8, -1e8];
        let hi_4d = [1e6, 1e6, 1e8, 1e8];
        let wb_4d = [0, 1, 2, 3, 0, 0, 0, 0];
        let (mat_4d, _, _) = RowMat::from_csc(&prob_4d).unwrap();
        assert!(
            verify_basis_solution(&mat_4d, prob_4d.q(), prob_4d.b(), &lo_4d, &hi_4d, 4, 4, 1e6 + 1e-9, &wb_4d, 0)
                .is_none(),
            "4D C3a-B3: verify_basis_solution must reject suboptimal warm basis [0, 1, 2, 3]"
        );
        let (sol_4d, bf_4d, _) = solve_boxed_lp_warm(&prob_4d, &lo_4d, &hi_4d, Some(&wb_4d))
            .expect("4D C3a-B3 warm-start must fall back to dual simplex and solve");
        assert!(!bf_4d, "4D C3a-B3: true optimum is box-active");
        assert!(sol_4d.iterations > 0, "4D C3a-B3: must not accept stale basis in 0 pivots");
        assert!(
            (sol_4d.objective + 0.15625).abs() <= 1e-6,
            "4D C3a-B3: expected obj=-0.15625, got {:e}",
            sol_4d.objective
        );

        // 2. Wave-3 2D C3a problem-row opposite-sign rejection (`abs_qx` cancellation):
        // A = [[1, 0], [-1, 1]], b = [1e6, 0], q = [qsc + neg_y, -qsc] on [-1e8, 1e8]^2.
        // At warm_basis = [0, 1], x = [1e6, 1e6], subopt obj = +neg_y*1e6, true obj = -neg_y*1e8.
        let wb_2d = [0, 1, 0, 0, 0, 0, 0, 0];
        for &(qsc, neg_y) in &[(1e12_f64, 0.5_f64), (1e10, 5e-3), (1e8, 5e-5)] {
            let prob = ConicProblemBuilder::new(
                vec![qsc + neg_y, -qsc],
                dense_to_csc(&[vec![1.0, 0.0], vec![-1.0, 1.0]], 2),
                vec![1e6, 0.0],
                vec![Cone::Nonneg(2)],
            )
            .build()
            .unwrap();
            let lo = [-1e8, -1e8];
            let hi = [1e8, 1e8];
            let (mat, _, _) = RowMat::from_csc(&prob).unwrap();
            assert!(
                verify_basis_solution(&mat, prob.q(), prob.b(), &lo, &hi, 2, 2, qsc + neg_y, &wb_2d, 0).is_none(),
                "2D C3a qsc={qsc:e}: verify_basis_solution must reject opposite-sign warm basis"
            );
            let (sol, bf, _) = solve_boxed_lp_warm(&prob, &lo, &hi, Some(&wb_2d))
                .expect("2D C3a warm-start must recover true negative optimum");
            assert!(!bf);
            assert!(sol.iterations > 0);
            let true_opt = -neg_y * 1e8;
            assert!(
                (sol.objective - true_opt).abs() <= 1e-3 * true_opt.abs(),
                "2D C3a qsc={qsc:e}: expected obj={true_opt:e}, got {:e}",
                sol.objective
            );
        }

        // 3. Wave-3 2D C3a-BOX box-row opposite-sign rejection:
        // Replace row 0 with upper[0] = 1e6, keeping row 0 = [-1, 1] <= 0; warm_basis = [upper_0 (1), row 0 (0)].
        let prob_box = ConicProblemBuilder::new(
            vec![1e12 + 0.5, -1e12],
            dense_to_csc(&[vec![-1.0, 1.0]], 2),
            vec![0.0],
            vec![Cone::Nonneg(1)],
        )
        .build()
        .unwrap();
        let lo_box = [-1e8, -1e8];
        let hi_box = [1e6, 1e8];
        let wb_box = [1, 0, 0, 0, 0, 0, 0, 0];
        let (mat_box, _, _) = RowMat::from_csc(&prob_box).unwrap();
        assert!(
            verify_basis_solution(&mat_box, prob_box.q(), prob_box.b(), &lo_box, &hi_box, 1, 2, 1e12 + 0.5, &wb_box, 0)
                .is_none(),
            "2D C3a-BOX: verify_basis_solution must reject opposite-sign box warm basis"
        );
        let (sol_box, bf_box, _) = solve_boxed_lp_warm(&prob_box, &lo_box, &hi_box, Some(&wb_box))
            .expect("2D C3a-BOX warm-start must recover true optimum -5e7");
        assert!(!bf_box);
        assert!(sol_box.iterations > 0);
        assert!((sol_box.objective + 5e7).abs() <= 1e4, "2D C3a-BOX: expected obj=-5e7, got {:e}", sol_box.objective);

        // 4. Wave-3 C3b exact `span` vs `bound_mag` factor-of-2 rejection (no `abs_qx` cancellation):
        // p_obj = d_obj = 1e12, obj_limit = 100.0; neg_y = 7.5e-7 on [-1e8, 1e8]^2 gives
        // neg_y * bound_mag = 75.0 <= 100.0 (old bug), while neg_y * span = 150.0 > 100.0 (rejected).
        let prob_c3b = ConicProblemBuilder::new(
            vec![1e6 + 7.5e-7, -1e6],
            dense_to_csc(&[vec![1.0, 0.0], vec![-1.0, 1.0]], 2),
            vec![1e6, -1e6],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        let (mat_c3b, _, _) = RowMat::from_csc(&prob_c3b).unwrap();
        assert!(
            verify_basis_solution(
                &mat_c3b,
                prob_c3b.q(),
                prob_c3b.b(),
                &[-1e8, -1e8],
                &[1e8, 1e8],
                2,
                2,
                1e6 + 7.5e-7,
                &wb_2d,
                0,
            )
            .is_none(),
            "C3b: exact span = upper - lower must reject factor-of-2 neg_y improvement"
        );

        // 5. Wave-3 C3c subnormal `obj_limit == 0.0` rejection:
        // p_obj = d_obj = 1e-320 (subnormal), obj_limit = VERIFY_TOL * 1e-320 == 0.0;
        // y_raw = [-1e-113, 1e-100], span = 2e-212 -> neg_y * span underflows to 0.0,
        // yet `obj_limit < f64::MIN_POSITIVE` must still fail closed.
        let prob_c3c = ConicProblemBuilder::new(
            vec![1e-100 + 1e-113, -1e-100],
            dense_to_csc(&[vec![1.0, 0.0], vec![-1.0, 1.0]], 2),
            vec![0.0, -1e-220],
            vec![Cone::Nonneg(2)],
        )
        .build()
        .unwrap();
        let lo_c3c = [-1e-212, -1e-212];
        let hi_c3c = [1e-212, 1e-212];
        let (mat_c3c, _, _) = RowMat::from_csc(&prob_c3c).unwrap();
        assert!(
            verify_basis_solution(&mat_c3c, prob_c3c.q(), prob_c3c.b(), &lo_c3c, &hi_c3c, 2, 2, 1e-100, &wb_2d, 0)
                .is_none(),
            "C3c: subnormal obj_limit == 0.0 with negative multiplier must fail closed"
        );
        if let Some((sol_c3c, _, _)) = solve_boxed_lp_warm(&prob_c3c, &lo_c3c, &hi_c3c, Some(&wb_2d)) {
            assert!(sol_c3c.iterations > 0, "C3c: must not accept stale basis in 0 pivots");
        }

        // 6. Reviewer-2 4x4 `a_kj * span` intermediate underflow rejection:
        // a_{0,1} * span[1] = 1e-165 * 2e-160 == 0.0 in f64 while (1e82 * 1e-165) * 2e-160 = 2e-243
        // >> obj_limit = 1e-255; warm_basis = [0, 1, 2, 3] must be rejected so solve reaches ~-1.01e-243.
        let prob_uf = ConicProblemBuilder::new(
            vec![-(1e95 - 1e82), 1e-70 + 1e-83, -1e-70, -1e95],
            dense_to_csc(
                &[
                    vec![1.0, 1e-165, 0.0, 0.0],
                    vec![1.0, 0.0, 0.0, 1.0],
                    vec![0.0, -1.0, 1.0, 0.0],
                    vec![0.0, 0.0, 1.0, 0.0],
                ],
                4,
            ),
            vec![0.0, 0.0, 1e-175, 0.0],
            vec![Cone::Nonneg(4)],
        )
        .build()
        .unwrap();
        let lo_uf = [0.0, -1e-160, -1e-160, 0.0];
        let hi_uf = [0.0, 1e-160, 1e-160, 0.0];
        let (mat_uf, _, _) = RowMat::from_csc(&prob_uf).unwrap();
        assert!(
            verify_basis_solution(&mat_uf, prob_uf.q(), prob_uf.b(), &lo_uf, &hi_uf, 4, 4, 1e95, &wb_4d, 0).is_none(),
            "4x4 a_kj*span underflow: verify_basis_solution must reject suboptimal warm basis"
        );
        if let Some((sol_uf, _, _)) = solve_boxed_lp_warm(&prob_uf, &lo_uf, &hi_uf, Some(&wb_4d)) {
            assert!(sol_uf.iterations > 0, "4x4 underflow: must not accept stale basis in 0 pivots");
            assert!(sol_uf.objective < -1e-244, "4x4 underflow: expected obj ~ -1.01e-243, got {:e}", sol_uf.objective);
        }
    }
}
