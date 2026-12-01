//! Outward-rounded interval arithmetic for the proven error bounds of [`super::recompute`].
//!
//! Every operation computes its bounds in the default IEEE-754 binary64 round-to-nearest mode
//! (the FP environment `fid-num` checks) and then widens each bound by one step to the
//! neighbouring float: the lower bound to [`next_down`] of the rounded value, the upper bound to
//! [`next_up`]. A finite round-to-nearest result lies within half a unit in the last place of the
//! exact value, so the exact value lies between the two neighbours of the rounded one (this
//! holds for subnormal results and for results that round to zero too). Hence every interval
//! returned here contains the exact real result of the operation on every pair of reals in the
//! operand intervals. No FMA and no `f64::min`/`f64::max` are used (KNP-1): products and
//! quotients check finiteness up front and order their finite end points with explicit
//! `<=`/`>=` comparisons (bit-identical to `fid_num::f::total_min`/`total_max` after outward
//! rounding).
//!
//! An interval whose bound is not finite is never returned: an operation that would produce one
//! fails with [`CertError::BoundNotProven`] (`Overflow`), so a bound is either proven and finite
//! or absent.

use fid_num::f;

use crate::cert::{BoundFailure, CertError};

/// The next float above finite `x` (`+0.0` and `-0.0` both step to the smallest subnormal).
/// For `f64::MAX` the result is `+inf`, which every caller rejects. Any NaN payload (including
/// max-payload qNaN `0x7fff_ffff_ffff_ffff` / `0xffff_ffff_ffff_ffff`) stays NaN and never
/// wraps to a finite float. Branchless IEEE-754 bit step, bit-identical on every finite `f64`.
#[inline]
pub(crate) fn next_up(x: f64) -> f64 {
    let b = x.to_bits();
    let abs = b & 0x7fff_ffff_ffff_ffff;
    let is_zero = abs == 0;
    let is_nan = abs > 0x7ff0_0000_0000_0000;
    let stepped = if (b >> 63) == 0 { b.wrapping_add(1) } else { b.wrapping_sub(1) };
    let res = if is_zero { 1 } else { stepped };
    f64::from_bits(if is_nan { b } else { res })
}

/// The next float below finite `x`.
#[inline]
pub(crate) fn next_down(x: f64) -> f64 {
    -next_up(-x)
}

#[inline]
fn overflow() -> CertError {
    CertError::BoundNotProven { reason: BoundFailure::Overflow }
}

/// A closed interval `[lo, hi]` of reals with finite `f64` end points, `lo <= hi`.
///
/// Built only through [`Interval::point`] and [`Interval::new`], which check both conditions;
/// every operation keeps them and rounds outward (see the module docs), so the result encloses
/// the exact real result. Callers of the certificate pipeline implement the enclosure methods of
/// [`super::ActiveSetProblem`] with these operations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Interval {
    lo: f64,
    hi: f64,
}

impl Interval {
    /// The degenerate interval `[x, x]`. `InvalidInput { field: "interval" }` unless `x` is
    /// finite.
    #[inline]
    pub fn point(x: f64) -> Result<Interval, CertError> {
        if x.is_finite() {
            Ok(Interval { lo: x, hi: x })
        } else {
            Err(CertError::InvalidInput { field: "interval" })
        }
    }

    /// The interval `[lo, hi]`. `InvalidInput { field: "interval" }` unless both are finite and
    /// `lo <= hi`.
    #[inline]
    pub fn new(lo: f64, hi: f64) -> Result<Interval, CertError> {
        if lo.is_finite() && hi.is_finite() && lo <= hi {
            Ok(Interval { lo, hi })
        } else {
            Err(CertError::InvalidInput { field: "interval" })
        }
    }

    /// From bounds that are already outward rounded; non-finite is `Overflow`.
    #[inline]
    fn checked(lo: f64, hi: f64) -> Result<Interval, CertError> {
        if lo.is_finite() && hi.is_finite() && lo <= hi {
            Ok(Interval { lo, hi })
        } else {
            Err(overflow())
        }
    }

    /// The lower end point.
    #[inline]
    pub fn lo(self) -> f64 {
        self.lo
    }

    /// The upper end point.
    #[inline]
    pub fn hi(self) -> f64 {
        self.hi
    }

    /// Whether the real number `x` lies in the interval.
    #[inline]
    pub fn contains(self, x: f64) -> bool {
        self.lo <= x && x <= self.hi
    }

    /// An upper bound of `|x|` over the interval (exact: `max(|lo|, |hi|)`).
    #[inline]
    pub fn mag(self) -> f64 {
        let (a, b) = (self.lo.abs(), self.hi.abs());
        if a > b {
            a
        } else {
            b
        }
    }

    /// `-x` (exact).
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn neg(self) -> Interval {
        Interval { lo: -self.hi, hi: -self.lo }
    }

    /// `x + y`, rounded outward.
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, o: Interval) -> Result<Interval, CertError> {
        Interval::checked(next_down(self.lo + o.lo), next_up(self.hi + o.hi))
    }

    /// `x - y`, rounded outward.
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, o: Interval) -> Result<Interval, CertError> {
        Interval::checked(next_down(self.lo - o.hi), next_up(self.hi - o.lo))
    }

    /// `x * y`, rounded outward: the least and greatest of the four end-point products.
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn mul(self, o: Interval) -> Result<Interval, CertError> {
        if o.lo.to_bits() == o.hi.to_bits() {
            let y = o.lo;
            if self.lo.to_bits() == self.hi.to_bits() {
                let p = self.lo * y;
                if !p.is_finite() {
                    return Err(overflow());
                }
                return Interval::checked(next_down(p), next_up(p));
            }
            let (p0, p1) = (self.lo * y, self.hi * y);
            if !(p0.is_finite() && p1.is_finite()) {
                return Err(overflow());
            }
            let (lo, hi) = if p0 <= p1 { (p0, p1) } else { (p1, p0) };
            return Interval::checked(next_down(lo), next_up(hi));
        }
        if self.lo.to_bits() == self.hi.to_bits() {
            let x = self.lo;
            let (p0, p1) = (x * o.lo, x * o.hi);
            if !(p0.is_finite() && p1.is_finite()) {
                return Err(overflow());
            }
            let (lo, hi) = if p0 <= p1 { (p0, p1) } else { (p1, p0) };
            return Interval::checked(next_down(lo), next_up(hi));
        }
        let (p0, p1, p2, p3) = (self.lo * o.lo, self.lo * o.hi, self.hi * o.lo, self.hi * o.hi);
        if !(p0.is_finite() && p1.is_finite() && p2.is_finite() && p3.is_finite()) {
            return Err(overflow());
        }
        let (lo01, hi01) = if p0 <= p1 { (p0, p1) } else { (p1, p0) };
        let (lo23, hi23) = if p2 <= p3 { (p2, p3) } else { (p3, p2) };
        let lo = if lo01 <= lo23 { lo01 } else { lo23 };
        let hi = if hi01 >= hi23 { hi01 } else { hi23 };
        Interval::checked(next_down(lo), next_up(hi))
    }

    /// `x / y`, rounded outward. `Overflow` unless `0` lies strictly outside `y`.
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn div(self, o: Interval) -> Result<Interval, CertError> {
        if o.contains(0.0) {
            return Err(overflow());
        }
        if self.lo.to_bits() == self.hi.to_bits() {
            let x = self.lo;
            let (q0, q1) = (x / o.lo, x / o.hi);
            if !(q0.is_finite() && q1.is_finite()) {
                return Err(overflow());
            }
            let (lo, hi) = if q0 <= q1 { (q0, q1) } else { (q1, q0) };
            return Interval::checked(next_down(lo), next_up(hi));
        }
        let (q0, q1, q2, q3) = (self.lo / o.lo, self.lo / o.hi, self.hi / o.lo, self.hi / o.hi);
        if !(q0.is_finite() && q1.is_finite() && q2.is_finite() && q3.is_finite()) {
            return Err(overflow());
        }
        let (lo01, hi01) = if q0 <= q1 { (q0, q1) } else { (q1, q0) };
        let (lo23, hi23) = if q2 <= q3 { (q2, q3) } else { (q3, q2) };
        let lo = if lo01 <= lo23 { lo01 } else { lo23 };
        let hi = if hi01 >= hi23 { hi01 } else { hi23 };
        Interval::checked(next_down(lo), next_up(hi))
    }

    /// `x^2`, rounded outward (tighter than `x * x` when the interval contains 0).
    #[inline]
    pub fn sqr(self) -> Result<Interval, CertError> {
        let (a, b) = (self.lo.abs(), self.hi.abs());
        let (small, big) = if a < b { (a, b) } else { (b, a) };
        let lo = if self.contains(0.0) { 0.0 } else { next_down(small * small) };
        // The square of a real is nonnegative, so a lower bound below 0 is raised to 0.
        let lo = if lo < 0.0 { 0.0 } else { lo };
        Interval::checked(lo, next_up(big * big))
    }

    /// `sqrt(x)`, rounded outward (`fid_num::f::sqrt` is correctly rounded). `Overflow` if the
    /// interval reaches below 0.
    #[inline]
    pub fn sqrt(self) -> Result<Interval, CertError> {
        if self.lo < 0.0 {
            return Err(overflow());
        }
        let lo = f::sqrt(self.lo).map_err(|_| overflow())?;
        let hi = f::sqrt(self.hi).map_err(|_| overflow())?;
        let lo = next_down(lo);
        Interval::checked(if lo < 0.0 { 0.0 } else { lo }, next_up(hi))
    }

    /// An upper bound of the real `|x - c|` over the interval, for a finite float `c`.
    #[inline]
    pub(crate) fn dist_from(self, c: f64) -> Result<f64, CertError> {
        let d = self.sub(Interval { lo: c, hi: c })?;
        Ok(d.mag())
    }
}

/// An upper bound of the real `a + b` for nonnegative finite `a`, `b`.
#[inline]
pub(crate) fn add_up(a: f64, b: f64) -> Result<f64, CertError> {
    let s = next_up(a + b);
    if s.is_finite() {
        Ok(s)
    } else {
        Err(overflow())
    }
}

/// An upper bound of the real `a * b` for nonnegative finite `a`, `b`.
#[inline]
pub(crate) fn mul_up(a: f64, b: f64) -> Result<f64, CertError> {
    let p = next_up(a * b);
    if p.is_finite() {
        Ok(p)
    } else {
        Err(overflow())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn neighbours() {
        assert_eq!(next_up(0.0).to_bits(), 1);
        assert_eq!(next_up(-0.0).to_bits(), 1);
        assert_eq!(next_down(0.0), -f64::from_bits(1));
        assert_eq!(next_up(1.0), 1.0 + f64::EPSILON);
        assert_eq!(next_down(1.0), 1.0 - f64::EPSILON / 2.0);
        assert_eq!(next_up(-1.0), -1.0 + f64::EPSILON / 2.0);
        assert_eq!(next_up(f64::MAX), f64::INFINITY);
        assert_eq!(next_up(-f64::from_bits(1)), -0.0);
    }

    #[test]
    fn enclosures() {
        let p = |x| Interval::point(x).unwrap();
        // 0.1 + 0.2: the exact sum of the two doubles lies inside.
        let s = p(0.1).add(p(0.2)).unwrap();
        assert!(s.lo() < 0.1 + 0.2 && 0.1 + 0.2 < s.hi());
        let m = Interval::new(-2.0, 3.0).unwrap().mul(Interval::new(-5.0, 1.0).unwrap()).unwrap();
        assert!(m.lo() <= -15.0 && m.hi() >= 10.0 && m.lo() > -15.0001 && m.hi() < 10.0001);
        let q = Interval::new(-0.5, 0.5).unwrap().sqr().unwrap();
        assert_eq!(q.lo(), 0.0);
        assert!(q.hi() >= 0.25);
        let r = p(2.0).sqrt().unwrap();
        assert!(r.lo() < r.hi() && r.contains(f::sqrt(2.0).unwrap()));
        assert!(p(1.0).div(Interval::new(-1.0, 1.0).unwrap()).is_err());
        assert!(Interval::new(1.0, 0.0).is_err());
        assert!(Interval::point(f64::NAN).is_err());
        assert!(p(f64::MAX).add(p(f64::MAX)).is_err());
        assert!(Interval::new(-1.0, 1.0).unwrap().sqrt().is_err());
        assert_eq!(p(-3.0).neg(), p(3.0));
        assert_eq!(Interval::new(-4.0, 3.0).unwrap().mag(), 4.0);
    }

    #[test]
    fn branchless_next_up_down_matches_reference_for_all_special_values() {
        let ref_next_up = |x: f64| -> f64 {
            if x == 0.0 {
                return f64::from_bits(1);
            }
            let b = x.to_bits();
            if x > 0.0 {
                f64::from_bits(b + 1)
            } else {
                f64::from_bits(b - 1)
            }
        };
        let ref_next_down = |x: f64| -> f64 { -ref_next_up(-x) };

        let samples = [
            0.0_f64,
            -0.0,
            f64::from_bits(1),
            -f64::from_bits(1),
            f64::from_bits(2),
            -f64::from_bits(2),
            f64::MIN_POSITIVE,
            -f64::MIN_POSITIVE,
            f64::from_bits(f64::MIN_POSITIVE.to_bits() - 1),
            -f64::from_bits(f64::MIN_POSITIVE.to_bits() - 1),
            1e-300,
            -1e-300,
            0.5,
            -0.5,
            1.0,
            -1.0,
            1.0 + f64::EPSILON,
            -(1.0 + f64::EPSILON),
            1e200,
            -1e200,
            f64::MAX,
            -f64::MAX,
        ];
        for &x in &samples {
            let up = next_up(x);
            let dn = next_down(x);
            assert_eq!(up.to_bits(), ref_next_up(x).to_bits(), "next_up({x:?})");
            assert_eq!(dn.to_bits(), ref_next_down(x).to_bits(), "next_down({x:?})");
            assert!(dn < x && x < up, "strict enclosure for {x:?}");
        }
        // Non-finite inputs never produce a valid checked interval, and max-payload qNaNs never
        // wrap to finite +-0.0.
        assert!(!next_up(f64::MAX).is_finite());
        assert!(!next_down(-f64::MAX).is_finite());
        assert!(!next_up(f64::INFINITY).is_finite());
        assert!(!next_down(f64::NEG_INFINITY).is_finite());
        for &nan_bits in &[
            0x7ff0_0000_0000_0001_u64,
            0x7ff8_0000_0000_0000_u64,
            0x7fff_ffff_ffff_ffff_u64,
            0xfff0_0000_0000_0001_u64,
            0xfff8_0000_0000_0000_u64,
            0xffff_ffff_ffff_ffff_u64,
        ] {
            let q = f64::from_bits(nan_bits);
            assert!(!next_up(q).is_finite(), "next_up(0x{nan_bits:016x}) must stay non-finite");
            assert!(!next_down(q).is_finite(), "next_down(0x{nan_bits:016x}) must stay non-finite");
        }
        assert!(Interval::point(f64::INFINITY).is_err());
        assert!(Interval::point(f64::NEG_INFINITY).is_err());
        assert!(Interval::new(f64::NAN, 1.0).is_err());
        assert!(Interval::new(0.0, f64::INFINITY).is_err());
    }

    #[test]
    fn interval_mul_and_div_match_four_endpoint_reference_bit_for_bit() {
        let ref_mul = |a: Interval, b: Interval| -> Result<Interval, CertError> {
            let ps = [a.lo() * b.lo(), a.lo() * b.hi(), a.hi() * b.lo(), a.hi() * b.hi()];
            let (mut lo, mut hi) = (ps[0], ps[0]);
            for &p in &ps[1..] {
                lo = fid_num::f::total_min(lo, p).map_err(|_| overflow())?;
                hi = fid_num::f::total_max(hi, p).map_err(|_| overflow())?;
            }
            Interval::checked(next_down(lo), next_up(hi))
        };
        let ref_div = |a: Interval, b: Interval| -> Result<Interval, CertError> {
            if b.contains(0.0) {
                return Err(overflow());
            }
            let qs = [a.lo() / b.lo(), a.lo() / b.hi(), a.hi() / b.lo(), a.hi() / b.hi()];
            let (mut lo, mut hi) = (qs[0], qs[0]);
            for &q in &qs[1..] {
                lo = fid_num::f::total_min(lo, q).map_err(|_| overflow())?;
                hi = fid_num::f::total_max(hi, q).map_err(|_| overflow())?;
            }
            Interval::checked(next_down(lo), next_up(hi))
        };

        let ivs = [
            Interval::point(0.0).unwrap(),
            Interval::point(-0.0).unwrap(),
            Interval::point(1.0).unwrap(),
            Interval::point(-2.5).unwrap(),
            Interval::point(f64::from_bits(1)).unwrap(),
            Interval::point(f64::MIN_POSITIVE).unwrap(),
            Interval::point(f64::MAX).unwrap(),
            Interval::new(-0.0, 0.0).unwrap(),
            Interval::new(-3.0, -1.0).unwrap(),
            Interval::new(-2.0, 4.0).unwrap(),
            Interval::new(0.25, 1.5).unwrap(),
            Interval::new(1e-200, 1e-100).unwrap(),
            Interval::new(1e200, f64::MAX).unwrap(),
            Interval::new(-f64::MAX, -1e200).unwrap(),
        ];
        for &a in &ivs {
            for &b in &ivs {
                match (a.mul(b), ref_mul(a, b)) {
                    (Ok(g), Ok(w)) => {
                        assert_eq!(g.lo().to_bits(), w.lo().to_bits(), "mul lo {a:?} * {b:?}");
                        assert_eq!(g.hi().to_bits(), w.hi().to_bits(), "mul hi {a:?} * {b:?}");
                    }
                    (Err(ge), Err(we)) => assert_eq!(ge, we, "mul err {a:?} * {b:?}"),
                    (g, w) => panic!("mul mismatch {a:?} * {b:?}: {g:?} vs {w:?}"),
                }
                match (a.div(b), ref_div(a, b)) {
                    (Ok(g), Ok(w)) => {
                        assert_eq!(g.lo().to_bits(), w.lo().to_bits(), "div lo {a:?} / {b:?}");
                        assert_eq!(g.hi().to_bits(), w.hi().to_bits(), "div hi {a:?} / {b:?}");
                    }
                    (Err(ge), Err(we)) => assert_eq!(ge, we, "div err {a:?} / {b:?}"),
                    (g, w) => panic!("div mismatch {a:?} / {b:?}: {g:?} vs {w:?}"),
                }
            }
        }
    }
}
