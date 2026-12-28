//! Crate-private pure KNP-1 IEEE-754 binary64 Double-Double (`Dd`) arithmetic and fixed-order
//! `BLOCK = 256` binary tree reductions.
//!
//! Strictly obeys KNP-1 rules: zero FMA, zero libm calls outside `fid_num::f`, zero `.min`/`.max`/
//! `.clamp`/`.pow*`/`.sqrt` methods, zero `-0.0` leakage, and exact odd symmetry under negation.

use core::cmp::Ordering;

use fid_num::err::NumError;
use fid_num::f::{total_cmp, total_max};
use fid_num::red::BLOCK;

use crate::num_ops::{binary_exponent, norm_zero, scale_by_pow2};

/// Veltkamp binary64 splitting constant `2^27 + 1`.
const VELTKAMP_SPLIT: f64 = 134_217_729.0;

/// Canonical non-overlapping IEEE-754 binary64 double-double value `hi + lo`.
///
/// Invariants preserved across every constructor and operator:
/// - `fl(hi + lo) == hi` (`|lo| <= 0.5 * ulp(hi)` when normal);
/// - `hi == 0.0 => lo == 0.0`;
/// - Neither `hi` nor `lo` is `-0.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Dd {
    pub(crate) hi: f64,
    pub(crate) lo: f64,
}

impl Dd {
    /// Additive identity `(+0.0, +0.0)`.
    pub(crate) const ZERO: Self = Self { hi: 0.0, lo: 0.0 };
    /// Multiplicative identity `(1.0, +0.0)`.
    pub(crate) const ONE: Self = Self { hi: 1.0, lo: 0.0 };

    /// Wraps a single `f64` as a canonical `Dd` with `-0.0` normalized to `+0.0`.
    #[inline]
    pub(crate) fn from_f64(x: f64) -> Self {
        Self { hi: norm_zero(x), lo: 0.0 }
    }

    /// Returns `true` iff both limbs are finite.
    #[inline]
    pub(crate) fn is_finite(self) -> bool {
        self.hi.is_finite() && self.lo.is_finite()
    }

    /// Exact sign negation preserving the zero-`-0.0` invariant.
    #[inline]
    pub(crate) fn neg(self) -> Self {
        Self { hi: norm_zero(-self.hi), lo: norm_zero(-self.lo) }
    }

    /// Accurate 20-FLOP `AccurateDWPlusDW` (Joldes-Muller-Popescu Alg. 6 / Bailey) addition.
    ///
    /// Preserves canonical non-overlapping limbs and `<= 3 * 2^-106` relative accuracy even under
    /// catastrophic cancellation (`self.hi ≈ -rhs.hi`), where 11-FLOP sloppy addition fails.
    #[inline]
    pub(crate) fn add(self, rhs: Self) -> Self {
        let s = two_sum(self.hi, rhs.hi);
        let t = two_sum(self.lo, rhs.lo);
        let c = s.lo + t.hi;
        let v = quick_two_sum(s.hi, c);
        let w = t.lo + v.lo;
        quick_two_sum(v.hi, w)
    }

    /// Accurate subtraction `self - rhs` preserving strict odd symmetry.
    #[inline]
    pub(crate) fn sub(self, rhs: Self) -> Self {
        self.add(rhs.neg())
    }

    /// Double-double multiplication (`<= 5 * 2^-106` relative error, zero FMA, zero `-0.0` leak).
    #[inline]
    pub(crate) fn mul(self, rhs: Self) -> Self {
        if self.hi == 0.0 || rhs.hi == 0.0 {
            return Self::ZERO;
        }
        let p = two_prod(self.hi, rhs.hi);
        let c = self.hi * rhs.lo + self.lo * rhs.hi;
        quick_two_sum(p.hi, norm_zero(p.lo + c))
    }

    /// Double-double by `f64` multiplication (zero FMA, zero `-0.0` leak).
    #[inline]
    pub(crate) fn mul_f64(self, rhs: f64) -> Self {
        if self.hi == 0.0 || rhs == 0.0 {
            return Self::ZERO;
        }
        let p = two_prod(self.hi, rhs);
        quick_two_sum(p.hi, norm_zero(p.lo + self.lo * rhs))
    }

    /// Three-term accurate double-double division (`<= 3 * 2^-106` relative error).
    pub(crate) fn div(self, rhs: Self, op: &'static str) -> Result<Self, NumError> {
        if self.hi.is_nan() || self.lo.is_nan() || rhs.hi.is_nan() || rhs.lo.is_nan() {
            return Err(NumError::NotANumber { op, index: None });
        }
        if !self.is_finite() || !rhs.is_finite() {
            return Err(NumError::Infinite { op, index: None });
        }
        if rhs.hi == 0.0 {
            return Err(NumError::Domain { op, detail: "division by zero" });
        }
        if self.hi == 0.0 {
            return Ok(Self::ZERO);
        }
        let q1 = self.hi / rhs.hi;
        if !q1.is_finite() {
            return Err(NumError::Infinite { op, index: None });
        }
        let r1 = self.sub(rhs.mul_f64(q1));
        let q2 = r1.hi / rhs.hi;
        let r2 = r1.sub(rhs.mul_f64(q2));
        let q3 = r2.hi / rhs.hi;
        let out = quick_two_sum(q1, q2).add(Self::from_f64(q3));
        if !out.is_finite() {
            return Err(NumError::Infinite { op, index: None });
        }
        Ok(out)
    }

    /// Double-double square root via sanctioned `fid_num::f::sqrt` plus one DD Heron/Newton step
    /// (`<= 2^-104` relative error).
    pub(crate) fn dd_sqrt(self, op: &'static str) -> Result<Self, NumError> {
        if self.hi.is_nan() || self.lo.is_nan() {
            return Err(NumError::NotANumber { op, index: None });
        }
        if !self.is_finite() {
            return Err(NumError::Infinite { op, index: None });
        }
        if self.hi < 0.0 {
            return Err(NumError::Domain { op, detail: "square root of negative value" });
        }
        if self.hi == 0.0 {
            return Ok(Self::ZERO);
        }
        let s = fid_num::f::sqrt(self.hi)?;
        let rem = self.sub(two_prod(s, s));
        let corr = rem.div(Self::from_f64(2.0 * s), op)?;
        let out = Self::from_f64(s).add(corr);
        if !out.is_finite() {
            return Err(NumError::Infinite { op, index: None });
        }
        Ok(out)
    }
}

/// Knuth (1969) error-free 6-FLOP transformation `a + b == hi + lo`.
#[inline]
pub(crate) fn two_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    let bb = s - a;
    let lo = (a - (s - bb)) + (b - bb);
    Dd { hi: norm_zero(s), lo: norm_zero(lo) }
}

/// Dekker (1971) error-free 3-FLOP transformation requiring `exponent(a) >= exponent(b)` or `a == 0.0`.
#[inline]
pub(crate) fn quick_two_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    let lo = b - (s - a);
    Dd { hi: norm_zero(s), lo: norm_zero(lo) }
}

/// Veltkamp binary64 split into non-overlapping 26-bit/27-bit halves (safe for `|a| < 2^997`).
#[inline]
fn split(a: f64) -> (f64, f64) {
    let c = VELTKAMP_SPLIT * a;
    let hi = c - (c - a);
    (hi, a - hi)
}

/// Dekker error-free 17-FLOP product `a * b == hi + lo` (zero FMA, zero `-0.0` leak).
#[inline]
pub(crate) fn two_prod(a: f64, b: f64) -> Dd {
    if a == 0.0 || b == 0.0 {
        return Dd::ZERO;
    }
    let p = a * b;
    if p == 0.0 {
        // Underflow below 2^-1075: both product and remainder are zero (prevents -0.0 leak).
        return Dd::ZERO;
    }
    let (ah, al) = split(a);
    let (bh, bl) = split(b);
    let err = ((ah * bh - p) + ah * bl + al * bh) + al * bl;
    Dd { hi: p, lo: norm_zero(err) }
}

/// Deterministic total ordering on finite canonical `Dd` values via `fid_num::f::total_cmp`.
pub(crate) fn dd_total_cmp(a: Dd, b: Dd) -> Result<Ordering, NumError> {
    let ord = total_cmp(a.hi, b.hi)?;
    if ord == Ordering::Equal {
        total_cmp(a.lo, b.lo)
    } else {
        Ok(ord)
    }
}

/// Fixed-order binary tree reduction matching `fid_num::red::BLOCK = 256` leaf partitioning.
fn dd_tree_reduce<F>(n: usize, term: &F, first: usize, count: usize) -> Result<Dd, NumError>
where
    F: Fn(usize) -> Result<Dd, NumError>,
{
    if count == 0 {
        return Ok(Dd::ZERO);
    }
    if count == 1 {
        let lo = first * BLOCK;
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        let mut acc = Dd::ZERO;
        for i in lo..hi {
            acc = acc.add(term(i)?);
        }
        return Ok(acc);
    }
    let left = count / 2;
    let a = dd_tree_reduce(n, term, first, left)?;
    let b = dd_tree_reduce(n, term, first + left, count - left)?;
    Ok(a.add(b))
}

/// Fixed-order `BLOCK = 256` binary tree sum over `xs`.
pub(crate) fn dd_sum_tree(xs: &[Dd], op: &'static str) -> Result<Dd, NumError> {
    let n = xs.len();
    if n == 0 {
        return Ok(Dd::ZERO);
    }
    let blocks = n.div_ceil(BLOCK);
    let acc = dd_tree_reduce(
        n,
        &|i| {
            let x = xs[i];
            if x.hi.is_nan() || x.lo.is_nan() {
                return Err(NumError::NotANumber { op, index: Some(i) });
            }
            if !x.is_finite() {
                return Err(NumError::Infinite { op, index: Some(i) });
            }
            Ok(x)
        },
        0,
        blocks,
    )?;
    if !acc.is_finite() {
        return Err(NumError::Infinite { op, index: None });
    }
    Ok(acc)
}

/// Fixed-order `BLOCK = 256` binary tree arithmetic mean over non-empty `xs`.
pub(crate) fn dd_mean_tree(xs: &[Dd], op: &'static str) -> Result<Dd, NumError> {
    if xs.is_empty() {
        return Err(NumError::EmptyInput { op });
    }
    dd_sum_tree(xs, op)?.div(Dd::from_f64(xs.len() as f64), op)
}

/// Fixed-order `BLOCK = 256` binary tree dot product over equal-length `a` and `b`.
pub(crate) fn dd_dot_tree(a: &[Dd], b: &[Dd], op: &'static str) -> Result<Dd, NumError> {
    if a.len() != b.len() {
        return Err(NumError::LengthMismatch { op, a: a.len(), b: b.len() });
    }
    let n = a.len();
    if n == 0 {
        return Ok(Dd::ZERO);
    }
    let blocks = n.div_ceil(BLOCK);
    let acc = dd_tree_reduce(
        n,
        &|i| {
            let xa = a[i];
            let xb = b[i];
            if xa.hi.is_nan() || xa.lo.is_nan() || xb.hi.is_nan() || xb.lo.is_nan() {
                return Err(NumError::NotANumber { op, index: Some(i) });
            }
            if !xa.is_finite() || !xb.is_finite() {
                return Err(NumError::Infinite { op, index: Some(i) });
            }
            Ok(xa.mul(xb))
        },
        0,
        blocks,
    )?;
    if !acc.is_finite() {
        return Err(NumError::Infinite { op, index: None });
    }
    Ok(acc)
}

/// Overflow- and underflow-free Euclidean norm `||xs||_2` pre-scaled by `binary_exponent(max |hi|)`.
pub(crate) fn dd_norm2(xs: &[Dd], op: &'static str) -> Result<Dd, NumError> {
    let n = xs.len();
    if n == 0 {
        return Ok(Dd::ZERO);
    }
    let mut m = 0.0_f64;
    for (i, &x) in xs.iter().enumerate() {
        if x.hi.is_nan() || x.lo.is_nan() {
            return Err(NumError::NotANumber { op, index: Some(i) });
        }
        if !x.is_finite() {
            return Err(NumError::Infinite { op, index: Some(i) });
        }
        m = total_max(m, x.hi.abs())?;
    }
    if m == 0.0 {
        return Ok(Dd::ZERO);
    }
    let e = binary_exponent(m);
    let blocks = n.div_ceil(BLOCK);
    let sq = dd_tree_reduce(
        n,
        &|i| {
            let x = xs[i];
            let s = Dd { hi: norm_zero(scale_by_pow2(x.hi, -e, op)?), lo: norm_zero(scale_by_pow2(x.lo, -e, op)?) };
            Ok(s.mul(s))
        },
        0,
        blocks,
    )?;
    if !sq.is_finite() {
        return Err(NumError::Infinite { op, index: None });
    }
    let r = sq.dd_sqrt(op)?;
    let out = Dd { hi: norm_zero(scale_by_pow2(r.hi, e, op)?), lo: norm_zero(scale_by_pow2(r.lo, e, op)?) };
    if !out.is_finite() {
        return Err(NumError::Infinite { op, index: None });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use core::cmp::Ordering;

    use fid_num::err::NumError;

    use crate::dd::{dd_dot_tree, dd_mean_tree, dd_norm2, dd_sum_tree, dd_total_cmp, two_prod, two_sum, Dd};
    use crate::num_ops::power_of_two;

    #[test]
    fn two_sum_preserves_lsb_on_opposite_sign_exponent_jump() {
        // 1.0 + 2^-52 minus (-1.0) jumps exponent from 0 to 1; plain f64 drops 2^-52, two_sum keeps it.
        let eps = power_of_two(-52);
        let a = 1.0 + eps;
        let d = two_sum(a, 1.0);
        assert_eq!(d.hi, 2.0);
        assert_eq!(d.lo, eps);
        assert_eq!(two_sum(-a, -1.0), d.neg());

        // Exact cancellation yields canonical (+0.0, +0.0) with zero sign bit.
        let z = two_sum(a, -a);
        assert_eq!(z.hi.to_bits(), 0);
        assert_eq!(z.lo.to_bits(), 0);
    }

    #[test]
    fn two_prod_exactness_and_zero_neg_zero_guards() {
        let a = 1.0 + power_of_two(-27);
        let b = 1.0 + power_of_two(-26);
        let p = two_prod(a, b);
        assert_eq!(p.hi, 1.0 + power_of_two(-26) + power_of_two(-27));
        assert_eq!(p.lo, power_of_two(-53));
        assert_eq!(two_prod(-a, b), p.neg());

        // Signed-zero and deep underflow must never leak -0.0.
        let z1 = two_prod(-1.0, 0.0);
        assert_eq!(z1.hi.to_bits(), 0);
        assert_eq!(z1.lo.to_bits(), 0);
        let z2 = two_prod(1e-200, -1e-200);
        assert_eq!(z2.hi.to_bits(), 0);
        assert_eq!(z2.lo.to_bits(), 0);
    }

    #[test]
    fn dd_add_complete_and_near_cancellation() {
        let tiny = power_of_two(-80);
        let big = Dd { hi: 1.0, lo: tiny };
        let neg_big = Dd { hi: -1.0, lo: power_of_two(-82) };
        let diff = big.add(neg_big);
        assert_eq!(diff.hi, tiny + power_of_two(-82));
        assert_eq!(diff.lo.to_bits(), 0);

        // Exact cancellation of both limbs -> (+0.0, +0.0).
        let exact_zero = big.sub(big);
        assert_eq!(exact_zero.hi.to_bits(), 0);
        assert_eq!(exact_zero.lo.to_bits(), 0);
    }

    #[test]
    fn dd_div_and_dd_sqrt_accuracy_better_than_1e30() -> Result<(), NumError> {
        let op = "dd.test";
        let three = Dd::from_f64(3.0);
        let third = Dd::ONE.div(three, op)?;
        let prod = third.mul(three);
        let div_err = prod.sub(Dd::ONE);
        assert!(div_err.hi.abs() <= 1e-30, "div_err = {:e}", div_err.hi);

        let two = Dd::from_f64(2.0);
        let root2 = two.dd_sqrt(op)?;
        let sq_err = root2.mul(root2).sub(two);
        assert!(sq_err.hi.abs() <= 1e-30, "sq_err = {:e}", sq_err.hi);

        assert_eq!(dd_total_cmp(root2, Dd::ONE)?, Ordering::Greater);
        Ok(())
    }

    #[test]
    fn dd_tree_reductions_odd_symmetry_across_multiple_blocks() -> Result<(), NumError> {
        let op = "dd.tree.test";
        let n = 513usize; // > 2 * BLOCK (256)
        let mut xs = Vec::with_capacity(n);
        let mut neg_xs = Vec::with_capacity(n);
        let mut ys = Vec::with_capacity(n);
        for i in 0..n {
            let v = two_sum(1e6, ((i % 19) as f64 - 9.0) * 1e-9);
            let w = Dd::from_f64(((i % 13) as f64 - 6.0) * 0.25);
            xs.push(v);
            neg_xs.push(v.neg());
            ys.push(w);
        }
        let s_pos = dd_sum_tree(&xs, op)?;
        let s_neg = dd_sum_tree(&neg_xs, op)?;
        assert_eq!(s_neg.hi.to_bits(), s_pos.neg().hi.to_bits());
        assert_eq!(s_neg.lo.to_bits(), s_pos.neg().lo.to_bits());

        let m_pos = dd_mean_tree(&xs, op)?;
        let m_neg = dd_mean_tree(&neg_xs, op)?;
        assert_eq!(m_neg.hi.to_bits(), m_pos.neg().hi.to_bits());
        assert_eq!(m_neg.lo.to_bits(), m_pos.neg().lo.to_bits());

        let d_pos = dd_dot_tree(&xs, &ys, op)?;
        let d_neg = dd_dot_tree(&neg_xs, &ys, op)?;
        assert_eq!(d_neg.hi.to_bits(), d_pos.neg().hi.to_bits());
        assert_eq!(d_neg.lo.to_bits(), d_pos.neg().lo.to_bits());

        // Extreme-scale norm2 must never overflow or underflow.
        let huge = [Dd::from_f64(1e300), Dd::from_f64(-1e300)];
        let n_huge = dd_norm2(&huge, op)?;
        assert!(n_huge.is_finite());
        let expected = Dd::from_f64(2.0).dd_sqrt(op)?.mul_f64(1e300);
        let rel = n_huge.sub(expected).hi.abs() / expected.hi;
        assert!(rel <= 1e-30, "huge norm2 rel_err = {rel:e}");
        Ok(())
    }
}
