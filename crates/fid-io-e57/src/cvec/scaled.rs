//! `offset + scale × raw` in binary64 with one rounding (REQ-IO.CLOUD.E57.CVEC-002).
//!
//! The exact value is formed in integer arithmetic and rounded once, to nearest with ties to
//! even, so the result is the one a fused multiply-add would give. No floating-point
//! multiply-add is used (KNP-1): every input is split into an integer significand and a
//! power-of-two exponent, the product `scale × raw` is an exact integer of at most 116 bits,
//! and the sum with `offset` is formed exactly in a 256-bit integer. When the two terms'
//! exponents are so far apart that the smaller one lies below a quarter of the larger one's
//! last possible rounding step, the smaller term is replaced by a one-bit sticky term of the
//! same sign far below that step, which cannot change the rounding (see [`round_sum`]).

/// A 256-bit unsigned integer, four little-endian 64-bit limbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct U256([u64; 4]);

impl U256 {
    fn from_u128(v: u128) -> U256 {
        U256([v as u64, (v >> 64) as u64, 0, 0])
    }

    /// `self << s` for `s < 256`; bits shifted past bit 255 are lost (callers keep values
    /// below 2^226, see [`round_sum`]).
    fn shifted_left(&self, s: u32) -> U256 {
        let limbs = (s / 64) as usize;
        let bits = s % 64;
        let mut out = [0u64; 4];
        for (i, slot) in out.iter_mut().enumerate() {
            if i < limbs {
                continue;
            }
            let src = i - limbs;
            let lo = self.0.get(src).copied().unwrap_or(0);
            let mut v = lo << bits;
            if bits > 0 && src > 0 {
                v |= self.0.get(src - 1).copied().unwrap_or(0) >> (64 - bits);
            }
            *slot = v;
        }
        U256(out)
    }

    fn plus(&self, o: &U256) -> U256 {
        let mut out = [0u64; 4];
        let mut carry = 0u64;
        for ((slot, x), y) in out.iter_mut().zip(self.0.iter()).zip(o.0.iter()) {
            let (s1, c1) = x.overflowing_add(*y);
            let (s2, c2) = s1.overflowing_add(carry);
            *slot = s2;
            carry = u64::from(c1) + u64::from(c2);
        }
        U256(out)
    }

    /// `self - o` for `self >= o`.
    fn minus(&self, o: &U256) -> U256 {
        let mut out = [0u64; 4];
        let mut borrow = 0u64;
        for ((slot, x), y) in out.iter_mut().zip(self.0.iter()).zip(o.0.iter()) {
            let (d1, b1) = x.overflowing_sub(*y);
            let (d2, b2) = d1.overflowing_sub(borrow);
            *slot = d2;
            borrow = u64::from(b1) + u64::from(b2);
        }
        U256(out)
    }

    fn compare(&self, o: &U256) -> std::cmp::Ordering {
        for (x, y) in self.0.iter().rev().zip(o.0.iter().rev()) {
            match x.cmp(y) {
                std::cmp::Ordering::Equal => continue,
                other => return other,
            }
        }
        std::cmp::Ordering::Equal
    }

    /// Number of significant bits (0 for zero).
    fn bit_len(&self) -> u32 {
        for (i, l) in self.0.iter().enumerate().rev() {
            if *l != 0 {
                return 64 * i as u32 + (64 - l.leading_zeros());
            }
        }
        0
    }

    fn bit(&self, i: u32) -> bool {
        self.0.get((i / 64) as usize).is_some_and(|l| (l >> (i % 64)) & 1 == 1)
    }

    /// True if any of bits `0..i` is set.
    fn any_below(&self, i: u32) -> bool {
        let i = i.min(256);
        let full = (i / 64) as usize;
        if self.0.iter().take(full).any(|&l| l != 0) {
            return true;
        }
        let rest = i % 64;
        rest > 0 && self.0.get(full).is_some_and(|l| l & ((1u64 << rest) - 1) != 0)
    }

    /// `self >> s` truncated to its low 64 bits.
    fn shr_low64(&self, s: u32) -> u64 {
        if s >= 256 {
            return 0;
        }
        let limbs = (s / 64) as usize;
        let bits = s % 64;
        let lo = self.0.get(limbs).copied().unwrap_or(0) >> bits;
        let hi = if bits > 0 { self.0.get(limbs + 1).copied().unwrap_or(0) << (64 - bits) } else { 0 };
        lo | hi
    }
}

/// A finite binary64 as `(negative, significand, exponent)` with `|x| = significand × 2^exponent`,
/// `significand < 2^53`, `exponent >= -1074`.
fn decompose(x: f64) -> (bool, u64, i32) {
    let bits = x.to_bits();
    let neg = bits >> 63 == 1;
    let field = ((bits >> 52) & 0x7FF) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    if field == 0 {
        (neg, frac, -1074)
    } else {
        (neg, frac | (1u64 << 52), field - 1075)
    }
}

/// `2^k` for `-1022 <= k <= 1023`.
fn pow2(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// `q × 2^e` for an integer `q <= 2^53` and a value known to be representable, or `None` if
/// it overflows binary64.
fn compose(q: u64, e: i32) -> Option<f64> {
    if q == 0 {
        return Some(0.0);
    }
    let top = 63 - q.leading_zeros() as i32;
    if top + e > 1023 {
        return None;
    }
    // q <= 2^53, so the conversion is exact.
    let mut x = q as f64;
    let mut e = e;
    if e < -1000 {
        // q × 2^-1000 is a normal number, so exact; the second step lands on the
        // representable result, so it is exact too.
        x *= pow2(-1000);
        e += 1000;
    }
    if e != 0 {
        x *= pow2(e);
    }
    Some(x)
}

/// Rounds `±m × 2^e` (exact) to binary64, to nearest, ties to even. `None` on overflow.
fn round_wide(neg: bool, m: &U256, e: i32) -> Option<f64> {
    let len = m.bit_len() as i32;
    if len == 0 {
        return Some(if neg { -0.0 } else { 0.0 });
    }
    let top = len - 1 + e;
    if top > 1023 {
        return None;
    }
    // Significant bits available at this magnitude: 53 for normal results, fewer below.
    let precision = if top >= -1022 { 53 } else { top + 1075 };
    let drop = len - precision;
    let (q, scale) = if drop <= 0 {
        // Fewer bits than the precision: exact. len <= 53 here, so it fits u64.
        (m.shr_low64(0), e)
    } else {
        let d = drop as u32;
        let mut q = m.shr_low64(d);
        let half = m.bit(d - 1);
        let sticky = m.any_below(d - 1);
        if half && (sticky || q & 1 == 1) {
            q += 1;
        }
        (q, e + drop)
    };
    let v = compose(q, scale)?;
    Some(if neg { -v } else { v })
}

/// Exact `±a × 2^ea + ±b × 2^eb`, rounded once. Both magnitudes are non-zero; one is below
/// 2^117 and the other below 2^53.
///
/// With `H` the term of larger exponent `eh` and `L` the other, of `lbits` bits: if
/// `eh - el >= lbits + 55`, then `|L| < 2^(eh-55)` while `|H| >= 2^eh`, so the exact sum lies
/// within `2^(eh-55)` of `H` and its magnitude is at least `2^(eh-1)`. Every rounding boundary
/// near it (a binary64 number or a midpoint) is a multiple of `2^(eh-54)` or coarser, and `H`
/// is a multiple of `2^eh`, so either `H` is a boundary and the sum lies strictly inside the
/// gap next to it on `L`'s side, or `H` is at least `2^eh` from every boundary. Either way
/// replacing `L` by `±2^(eh-56)` (same sign, also below `2^(eh-54)`) gives the same rounding.
/// Otherwise the larger-exponent term is shifted left by less than `117 + 55` (if it is the
/// 53-bit term) or `53 + 55` (if it is the 116-bit term) bits, so every value stays below
/// 2^226.
fn round_sum(an: bool, a: u128, ea: i32, bn: bool, b: u128, eb: i32) -> Option<f64> {
    let ((hn, hm, he), (ln, lm, le)) = if ea >= eb { ((an, a, ea), (bn, b, eb)) } else { ((bn, b, eb), (an, a, ea)) };
    let lbits = 128 - lm.leading_zeros() as i32;
    let gap = he - le;
    let (h, l, e) = if gap >= lbits + 55 {
        (U256::from_u128(hm).shifted_left(56), U256::from_u128(1), he - 56)
    } else {
        (U256::from_u128(hm).shifted_left(gap as u32), U256::from_u128(lm), le)
    };
    if hn == ln {
        return round_wide(hn, &h.plus(&l), e);
    }
    match h.compare(&l) {
        std::cmp::Ordering::Equal => Some(0.0),
        std::cmp::Ordering::Greater => round_wide(hn, &h.minus(&l), e),
        std::cmp::Ordering::Less => round_wide(ln, &l.minus(&h), e),
    }
}

/// `offset + scale × raw` with one rounding (to nearest, ties to even), the value a fused
/// multiply-add gives, computed without one.
///
/// Signed zeros follow IEEE 754 for `fma(scale, raw, offset)`: the product of a zero has the
/// sign `sign(scale) XOR (raw < 0)`; a zero sum is `-0` only if both terms are zeros of
/// negative sign, and an exact cancellation of non-zero terms gives `+0`.
///
/// `None` if `scale` or `offset` is not finite, or if the result overflows binary64 (rounds
/// to an infinity): such a value is never returned as a decoded coordinate.
pub fn scaled_value(scale: f64, offset: f64, raw: i64) -> Option<f64> {
    if !scale.is_finite() || !offset.is_finite() {
        return None;
    }
    let (sn, sm, se) = decompose(scale);
    let (on, om, oe) = decompose(offset);
    let pn = sn != (raw < 0);
    let pm = u128::from(sm) * u128::from(raw.unsigned_abs());
    match (pm == 0, om == 0) {
        (true, true) => Some(if pn && on { -0.0 } else { 0.0 }),
        (true, false) => Some(offset),
        (false, true) => round_wide(pn, &U256::from_u128(pm), se),
        (false, false) => round_sum(pn, pm, se, on, u128::from(om), oe),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_shift_and_bits() {
        let one = U256::from_u128(1);
        for s in [0u32, 1, 63, 64, 65, 127, 128, 200, 255] {
            let v = one.shifted_left(s);
            assert_eq!(v.bit_len(), s + 1);
            assert!(v.bit(s));
            assert!(!v.any_below(s));
            assert!(v.any_below(s + 1));
        }
        let x = U256::from_u128(u128::MAX).shifted_left(100);
        assert_eq!(x.bit_len(), 228);
        assert_eq!(x.shr_low64(100), u64::MAX);
        assert_eq!(x.shr_low64(300), 0);
        assert!(!x.bit(300));
        assert_eq!(x.minus(&x), U256([0; 4]));
    }

    #[test]
    fn decompose_parts() {
        assert_eq!(decompose(1.0), (false, 1u64 << 52, -52));
        assert_eq!(decompose(-0.0), (true, 0, -1074));
        assert_eq!(decompose(f64::from_bits(1)), (false, 1, -1074));
    }
}
