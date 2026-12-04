//! Householder QR in [`Hp`] for the null-space projection and the Gauss-Newton polish steps.
//!
//! The matrix is given by rows (`m` rows of `k` entries, `m >= k >= 1`), the shape the residual
//! evaluation returns. A diagonal entry of `R` at or below `2^-200` times the largest one is a
//! rank deficiency and is refused with [`HpError::Singular`].

use crate::hp::{Hp, HpError};

/// Relative rank floor `2^-200` on the diagonal of `R`.
const RANK_FLOOR_EXP: i32 = -200;

/// A Householder QR factorisation `A = Q R`.
#[derive(Debug, Clone)]
pub(crate) struct Qr {
    k: usize,
    /// Householder vectors `v_j` (length `m - j`) and `beta_j = 2 / (v_j . v_j)`.
    refl: Vec<(Vec<Hp>, Hp)>,
    /// Columns of the upper-triangular `R`: column `j` holds `R[0..=j][j]`.
    r: Vec<Vec<Hp>>,
}

/// `y <- (I - beta v v^T) y` for `y` of the same length as `v`.
fn reflect(v: &[Hp], beta: Hp, y: &mut [Hp]) {
    let mut s = Hp::ZERO;
    for (vi, yi) in v.iter().zip(y.iter()) {
        s = s + *vi * *yi;
    }
    let f = beta * s;
    for (vi, yi) in v.iter().zip(y.iter_mut()) {
        *yi = *yi - f * *vi;
    }
}

impl Qr {
    /// Factorises the `m x k` matrix given by `rows`.
    pub(crate) fn factor(rows: &[Vec<Hp>]) -> Result<Qr, HpError> {
        let m = rows.len();
        let k = rows.first().map_or(0, Vec::len);
        if k == 0 || m < k || rows.iter().any(|row| row.len() != k) {
            return Err(HpError::Singular);
        }
        let mut cols: Vec<Vec<Hp>> =
            (0..k).map(|j| rows.iter().map(|row| row.get(j).copied().unwrap_or(Hp::OVERFLOW)).collect()).collect();
        if cols.iter().any(|c| c.iter().any(|v| !v.is_finite())) {
            return Err(HpError::Domain("non-finite matrix entry"));
        }
        let mut refl = Vec::with_capacity(k);
        let mut r = Vec::with_capacity(k);
        for j in 0..k {
            let (_, rest) = cols.split_at_mut(j);
            let Some((cur, later)) = rest.split_first_mut() else {
                return Err(HpError::Singular);
            };
            let (head, tail) = cur.split_at(j);
            let mut sq = Hp::ZERO;
            for &x in tail {
                sq = sq + x * x;
            }
            if sq.is_zero() {
                return Err(HpError::Singular);
            }
            let nrm = sq.sqrt()?;
            let x0 = tail.first().copied().ok_or(HpError::Singular)?;
            let alpha = if x0.is_negative() { nrm } else { -nrm };
            let mut v = tail.to_vec();
            if let Some(v0) = v.first_mut() {
                *v0 = x0 - alpha;
            }
            let mut vsq = Hp::ZERO;
            for &vi in &v {
                vsq = vsq + vi * vi;
            }
            let beta = (Hp::TWO / vsq)?;
            let mut rcol = head.to_vec();
            rcol.push(alpha);
            for col in later.iter_mut() {
                if let Some(y) = col.get_mut(j..) {
                    reflect(&v, beta, y);
                }
            }
            refl.push((v, beta));
            r.push(rcol);
        }
        let mut max_diag = Hp::ZERO;
        let mut min_diag: Option<Hp> = None;
        for (j, col) in r.iter().enumerate() {
            let d = col.get(j).copied().ok_or(HpError::Singular)?.abs();
            if d > max_diag {
                max_diag = d;
            }
            if min_diag.map_or(true, |m| d < m) {
                min_diag = Some(d);
            }
        }
        let floor = max_diag.try_scale_pow2(RANK_FLOOR_EXP)?;
        match min_diag {
            Some(d) if d > floor => Ok(Qr { k, refl, r }),
            _ => Err(HpError::Singular),
        }
    }

    /// `b <- Q^T b`.
    fn apply_qt(&self, b: &mut [Hp]) {
        for (j, (v, beta)) in self.refl.iter().enumerate() {
            if let Some(y) = b.get_mut(j..) {
                reflect(v, *beta, y);
            }
        }
    }

    /// `b <- Q b`.
    fn apply_q(&self, b: &mut [Hp]) {
        for (j, (v, beta)) in self.refl.iter().enumerate().rev() {
            if let Some(y) = b.get_mut(j..) {
                reflect(v, *beta, y);
            }
        }
    }

    /// The component of `z` orthogonal to the column space: `Q diag(0_k, I) Q^T z`.
    pub(crate) fn project_out(&self, z: &[Hp]) -> Vec<Hp> {
        let mut y = z.to_vec();
        self.apply_qt(&mut y);
        for yi in y.iter_mut().take(self.k) {
            *yi = Hp::ZERO;
        }
        self.apply_q(&mut y);
        y
    }

    /// Leverage of every row (added for `UNC.RDL.GEN.STRESS`): the diagonal of the projector
    /// onto the column space, `h_i = sum_c Q[i][c]^2` over the first `k` columns of `Q`. The
    /// leverages sum to `k`.
    pub(crate) fn leverages(&self) -> Vec<Hp> {
        let m = self.refl.first().map_or(0, |(v, _)| v.len());
        let mut h = vec![Hp::ZERO; m];
        for c in 0..self.k {
            let mut y = vec![Hp::ZERO; m];
            if let Some(e) = y.get_mut(c) {
                *e = Hp::ONE;
            }
            self.apply_q(&mut y);
            for (hi, yi) in h.iter_mut().zip(y.iter()) {
                *hi = *hi + *yi * *yi;
            }
        }
        h
    }

    /// `|R^-1|_F^2`, the squared Frobenius norm of the pseudo-inverse of `A` (added for
    /// `UNC.RDL.GEN.GEOM`): column `c` of `R^-1` by back substitution of `R x = e_c`.
    pub(crate) fn inverse_frobenius_sq(&self) -> Result<Hp, HpError> {
        let r_at = |i: usize, j: usize| self.r.get(j).and_then(|col| col.get(i)).copied().ok_or(HpError::Singular);
        let mut total = Hp::ZERO;
        for c in 0..self.k {
            let mut x = vec![Hp::ZERO; c + 1];
            for i in (0..=c).rev() {
                let mut s = if i == c { Hp::ONE } else { Hp::ZERO };
                for (j, xj) in x.iter().enumerate().skip(i + 1) {
                    s = s - r_at(i, j)? * *xj;
                }
                let xi = (s / r_at(i, i)?)?;
                total = (total + xi * xi).checked_finite()?;
                if let Some(slot) = x.get_mut(i) {
                    *slot = xi;
                }
            }
        }
        Ok(total)
    }

    /// The least-squares solution `x = argmin |A x - b|`.
    pub(crate) fn solve(&self, b: &[Hp]) -> Result<Vec<Hp>, HpError> {
        let mut y = b.to_vec();
        self.apply_qt(&mut y);
        let mut x = vec![Hp::ZERO; self.k];
        for i in (0..self.k).rev() {
            let mut s = y.get(i).copied().ok_or(HpError::Singular)?;
            for (j, col) in self.r.iter().enumerate().skip(i + 1) {
                let rij = col.get(i).copied().ok_or(HpError::Singular)?;
                let xj = x.get(j).copied().ok_or(HpError::Singular)?;
                s = s - rij * xj;
            }
            let rii = self.r.get(i).and_then(|c| c.get(i)).copied().ok_or(HpError::Singular)?;
            let xi = (s / rii)?;
            if let Some(slot) = x.get_mut(i) {
                *slot = xi;
            }
        }
        Ok(x)
    }
}
