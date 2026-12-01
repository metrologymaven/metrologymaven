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
/// Extreme data magnitude guard (leave extreme-exponent scaling to Clarabel).
const MAX_DATA_MAG: f64 = 1e150;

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

/// Dense row-major representation of `A` (`m x n`), kept on the stack when `m * n <= 512`.
#[allow(clippy::large_enum_variant)]
enum RowMat {
    Small { buf: [f64; STACK_SMALL_LEN], n: usize },
    Stack { buf: [f64; STACK_MAT_LEN], n: usize },
    Heap { buf: Vec<f64>, n: usize },
}

impl RowMat {
    fn from_csc(problem: &ConicProblem) -> Option<(RowMat, f64)> {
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
        Some((mat, a_max))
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
/// `1e-10` primal/dual/complementarity/strong-duality KKT check over all `m + 2n` rows, and
/// returns `(stripped_solution, box_free, basis)` on pass.
#[allow(clippy::too_many_arguments)]
fn verify_basis_solution(
    mat: &RowMat,
    q: &[f64],
    b: &[f64],
    lower: &[f64],
    upper: &[f64],
    m: usize,
    n: usize,
    a_max: f64,
    b_scale: f64,
    q_scale: f64,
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
    for k in 0..n {
        if y_raw[k] < -VERIFY_TOL * q_scale {
            return None;
        }
        y_clean[k] = if y_raw[k] < 0.0 { 0.0 } else { y_raw[k] };
    }

    // Strict 1e-10 verification over the FULL boxed LP (all m + 2n constraints).
    let mut x_inf = 0.0_f64;
    for &xj in x_final.iter().take(n) {
        x_inf = larger_f64(x_inf, xj.abs());
    }
    let scale_p = larger_f64(b_scale, a_max * x_inf);
    if !scale_p.is_finite() {
        return None;
    }

    // Fast box primal feasibility check before allocating `s`.
    let mut res_primal = 0.0_f64;
    let primal_limit = VERIFY_TOL * scale_p;
    for j in 0..n {
        let su = upper[j] - x_final[j];
        let sl = x_final[j] - lower[j];
        if !su.is_finite() || !sl.is_finite() {
            return None;
        }
        if su < 0.0 {
            res_primal = larger_f64(res_primal, -su);
        }
        if sl < 0.0 {
            res_primal = larger_f64(res_primal, -sl);
        }
    }
    if res_primal > primal_limit {
        return None;
    }

    let mut s = Vec::with_capacity(m);
    let mat_rows = mat.as_slice().get(..m * n)?;
    for (row, &br) in mat_rows.chunks_exact(n).zip(b.iter()) {
        let sr = br - row_dot(row, &x_final, n);
        if !sr.is_finite() {
            return None;
        }
        if sr < 0.0 {
            res_primal = larger_f64(res_primal, -sr);
            if res_primal > primal_limit {
                return None;
            }
        }
        s.push(sr);
    }

    // Dual stationarity: ||A_B^T y_clean + q||_inf <= VERIFY_TOL * q_scale.
    let mut res_dual = 0.0_f64;
    for j in 0..n {
        let mut g = q[j];
        for k in 0..n {
            g += a_b[k * n + j] * y_clean[k];
        }
        if !g.is_finite() {
            return None;
        }
        res_dual = larger_f64(res_dual, g.abs());
    }
    if res_dual > VERIFY_TOL * q_scale {
        return None;
    }

    // Complementarity on every basic row (nonbasic rows have y == 0 identically).
    let comp_limit = VERIFY_TOL * scale_p * q_scale;
    for k in 0..n {
        let r = basis[k];
        let sr = if r < m {
            *s.get(r)?
        } else {
            let off = r - m;
            let j = off / 2;
            if off % 2 == 0 {
                upper[j] - x_final[j]
            } else {
                x_final[j] - lower[j]
            }
        };
        let comp = (y_clean[k] * sr).abs();
        if !comp.is_finite() || comp > comp_limit {
            return None;
        }
    }

    // Strong duality: |q^T x + b_B^T y_B| / max(1, |p_obj|, |d_obj|) <= VERIFY_TOL.
    let p_obj = red::dot(q, x_final.get(..n)?).ok()?;
    let mut bty = 0.0_f64;
    for k in 0..n {
        bty += b_basis[k] * y_clean[k];
    }
    let d_obj = -bty;
    if !p_obj.is_finite() || !d_obj.is_finite() {
        return None;
    }
    let gap_abs = (p_obj - d_obj).abs();
    let obj_scale = larger_f64(1.0, larger_f64(p_obj.abs(), d_obj.abs()));
    let gap_rel = gap_abs / obj_scale;
    if !gap_abs.is_finite() || !gap_rel.is_finite() || gap_rel > VERIFY_TOL {
        return None;
    }

    // Strip box multipliers, returning problem rows `0..m` only, plus whether zero box rows
    // carry positive multipliers (box_free).
    let mut y = vec![0.0_f64; m];
    let mut box_free = true;
    for k in 0..n {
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
    let mut q_scale = 1.0_f64;
    let mut b_scale = 1.0_f64;
    for j in 0..n {
        let (qj, lo, hi) = (q[j], lower[j], upper[j]);
        if !qj.is_finite() || !lo.is_finite() || !hi.is_finite() || lo > hi {
            return None;
        }
        q_scale = larger_f64(q_scale, qj.abs());
        b_scale = larger_f64(b_scale, lo.abs());
        b_scale = larger_f64(b_scale, hi.abs());
    }
    for &br in b {
        if !br.is_finite() {
            return None;
        }
        b_scale = larger_f64(b_scale, br.abs());
    }
    let (mat, a_max) = RowMat::from_csc(local)?;
    if a_max > MAX_DATA_MAG || b_scale > MAX_DATA_MAG || q_scale > MAX_DATA_MAG {
        return None;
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
            if let Some(res) = verify_basis_solution(&mat, q, b, lower, upper, m, n, a_max, b_scale, q_scale, wb, 0) {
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
        let mut x_inf = 0.0_f64;
        for &xj in x.iter().take(n) {
            x_inf = larger_f64(x_inf, xj.abs());
        }
        let step_scale = larger_f64(b_scale, a_max * x_inf);
        if !step_scale.is_finite() {
            return None;
        }
        let primal_tol = 1e-12 * step_scale;
        let bland = degenerate_streak >= BLAND_STREAK;

        // Pricing: find a violated nonbasic constraint (Bland: lowest index; else most violated).
        let mut enter: Option<usize> = None;
        let mut best_s = -primal_tol;
        let mat_rows = mat.as_slice().get(..m * n)?;
        for (r, (row, &br)) in mat_rows.chunks_exact(n).zip(b.iter()).enumerate() {
            if basis_contains(&basis, n, basis_mask, r) {
                continue;
            }
            let s = br - row_dot(row, &x, n);
            if !s.is_finite() {
                return None;
            }
            if s < -primal_tol {
                if bland {
                    enter = Some(r);
                    break;
                }
                if s < best_s {
                    best_s = s;
                    enter = Some(r);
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
                    if su < -primal_tol {
                        if bland {
                            enter = Some(ru);
                            break;
                        }
                        if su < best_s {
                            best_s = su;
                            enter = Some(ru);
                        }
                    }
                }
                let rl = m + 2 * j + 1;
                if !basis_contains(&basis, n, basis_mask, rl) {
                    let sl = x[j] - lower[j];
                    if !sl.is_finite() {
                        return None;
                    }
                    if sl < -primal_tol {
                        if bland {
                            enter = Some(rl);
                            break;
                        }
                        if sl < best_s {
                            best_s = sl;
                            enter = Some(rl);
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
        if alpha_max <= 1e-13 * larger_f64(1.0, a_p_max) {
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
        let piv_tol = 1e-12 * larger_f64(1.0, alpha_max);
        let mut leave: Option<usize> = None;
        let mut best_ratio = f64::INFINITY;
        for k in 0..n {
            if y_b[k] < -1e-9 * q_scale {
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
                    let tie_eps = 1e-14 * (1.0 + best_ratio);
                    if ratio < best_ratio - tie_eps {
                        leave = Some(k);
                        best_ratio = ratio;
                    } else if ratio <= best_ratio + tie_eps {
                        let prefer = if bland {
                            basis[k] < basis[cur]
                        } else {
                            ak > alpha[cur] || (ak == alpha[cur] && basis[k] < basis[cur])
                        };
                        if prefer {
                            leave = Some(k);
                            if ratio < best_ratio {
                                best_ratio = ratio;
                            }
                        }
                    }
                }
            }
        }
        let Some(l) = leave else {
            // Dual unbounded (primal infeasible) -> fail closed to Clarabel.
            return None;
        };

        if best_ratio <= 1e-13 * q_scale {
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
            for i in 0..n {
                let h_il = h[i * n + l] * inv_al;
                h[i * n + l] = h_il;
                h_max = larger_f64(h_max, h_il.abs());
                for k in 0..n {
                    if k != l {
                        let v = h[i * n + k] - h_il * alpha[k];
                        h[i * n + k] = v;
                        h_max = larger_f64(h_max, v.abs());
                    }
                }
            }
            if !h_max.is_finite() || h_max > 1e12 {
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

    verify_basis_solution(&mat, q, b, lower, upper, m, n, a_max, b_scale, q_scale, &basis, pivots)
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
}
