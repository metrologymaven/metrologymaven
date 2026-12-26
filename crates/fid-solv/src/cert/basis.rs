//! Exact tied-pool basis reduction for linear problems (spec node KRN.SOLV.CERT.AS,
//! REQ-KRN.SOLV.CERT.AS-007).
//!
//! Given the small-slack rows of an LP solution (the *pool*) whose candidate count exceeds
//! [`super::active::MAX_CANDIDATES`], [`reduce`] picks **one** basis: `n` linearly independent
//! pool rows with nonnegative multipliers, the Carathéodory reduction of the multiplier system
//!
//! ```text
//! sum_k y_k a_k = -q,   y >= 0      (a_k = row k of A, k over the pool; q = the LP objective)
//! ```
//!
//! that is, the dual feasibility condition `A^T y + q = 0` of `min q^T x, A x + s = b, s >= 0`
//! restricted to the pool. The basis is the result of a phase-1 simplex with **Bland's rule** on
//! that system, columns taken in label order, from the all-artificial start: entering column =
//! the lowest-indexed column with a negative reduced cost, leaving row = the lowest-indexed
//! basic variable among the ratio-test ties. Every pivot decision is a sign or an order of exact
//! integers: the `f64` data are exact dyadic rationals, each column is scaled by its own power of
//! two to integers (a positive scale changes no sign), and the tableau is updated by
//! fraction-free (Bareiss) pivoting with exact division, so there is no rounding anywhere and no
//! sign is ever guessed. The result depends only on `A`, `q` and the pool (the multipliers `y`
//! and slacks `s` of the solution enter only through the classification), so a vertex and an
//! interior solution of the same tied LP give the same basis. It is not independent of the
//! solving path when `q` itself comes from an iterate (`KRN.SOLV.SEQ`'s linearisation at its
//! final iterate): two paths ending at slightly different iterates may choose different bases.
//!
//! **Cost.** At most `MAX_PIVOTS_PER_COLUMN * (m + n) * n` pivots (Bland's rule cannot cycle;
//! the cap only bounds the work), each updating the `(n + 1) x (m + n + 1)` tableau with two
//! products and one exact division per entry; the entries are minors of the scaled data, so
//! their size is at most about `n` times the bit length of one scaled column entry plus
//! `log2(n!)`.
//!
//! The basis is still only a proposal: `KRN.SOLV.CERT.RECOMP` and `KRN.SOLV.CERT.KKT` decide
//! whether it is certified. `None` (fail closed) when the pool has no basis with nonnegative
//! multipliers, its rows do not span `R^n`, or the pivot cap is reached.

use core::cmp::Ordering;

/// Pivots per tableau column and row before the reduction gives up (fail closed): the cap is
/// `MAX_PIVOTS_PER_COLUMN * (m + n) * n`. Bland's rule cannot cycle, so this only bounds the
/// work; a phase 1 on `n` rows typically needs a few pivots per row.
const MAX_PIVOTS_PER_COLUMN: usize = 4;

// ------------------------------------------------------------------ exact integers

/// Inline 64-bit limb count (6 * 64 = 384 bits on the stack: covers 4x4 53-bit Bareiss minors
/// and wide-exponent `rhs_bar` without heap spill).
const INLINE_LIMBS: usize = 6;
/// Medium stack capacity for intermediate products/dividends (`<= 832` bits: covers `6 x 6` limb
/// products plus carry without heap spill).
const MID_STACK_LIMBS: usize = 13;
/// Large stack limb capacity for exact division dividends (16 * 64 = 1024 bits).
const DIV_STACK_LIMBS: usize = 16;

/// Unsigned magnitude in little-endian 64-bit limbs without trailing zero limbs.
/// Canonical invariant: `<= INLINE_LIMBS` limbs always use `Small` (zero has `len == 0`);
/// `> INLINE_LIMBS` limbs always use `Big`.
#[derive(Debug)]
enum Mag {
    Small { len: u8, d: [u64; INLINE_LIMBS] },
    Big(Vec<u64>),
}

impl Clone for Mag {
    #[inline]
    fn clone(&self) -> Self {
        match self {
            Mag::Small { len, d } => Mag::Small { len: *len, d: *d },
            Mag::Big(v) => Mag::Big(v.clone()),
        }
    }
}

impl Mag {
    #[inline]
    fn zero() -> Mag {
        Mag::Small { len: 0, d: [0; INLINE_LIMBS] }
    }

    #[inline]
    fn one() -> Mag {
        let mut d = [0_u64; INLINE_LIMBS];
        d[0] = 1;
        Mag::Small { len: 1, d }
    }

    #[inline]
    fn from_u64(v: u64) -> Mag {
        if v == 0 {
            Mag::zero()
        } else {
            let mut d = [0_u64; INLINE_LIMBS];
            d[0] = v;
            Mag::Small { len: 1, d }
        }
    }

    #[inline]
    fn from_u128_limbs(lo: u64, hi: u64) -> Mag {
        if hi != 0 {
            let mut d = [0_u64; INLINE_LIMBS];
            d[0] = lo;
            d[1] = hi;
            Mag::Small { len: 2, d }
        } else {
            Mag::from_u64(lo)
        }
    }

    #[inline]
    fn as_slice(&self) -> &[u64] {
        match self {
            Mag::Small { len, d } => d.get(..usize::from(*len)).unwrap_or(&[]),
            Mag::Big(v) => v.as_slice(),
        }
    }

    #[inline]
    fn is_zero(&self) -> bool {
        match self {
            Mag::Small { len, .. } => *len == 0,
            Mag::Big(v) => v.is_empty(),
        }
    }

    #[inline]
    fn is_one(&self) -> bool {
        matches!(self, Mag::Small { len: 1, d } if d[0] == 1)
    }

    #[inline]
    fn from_small(mut len: usize, d: [u64; INLINE_LIMBS]) -> Mag {
        if len > INLINE_LIMBS {
            len = INLINE_LIMBS;
        }
        while len > 0 && d.get(len - 1) == Some(&0) {
            len -= 1;
        }
        Mag::Small { len: len as u8, d }
    }

    fn from_slice(s: &[u64]) -> Mag {
        let mut len = s.len();
        while len > 0 && s.get(len - 1) == Some(&0) {
            len -= 1;
        }
        if len <= INLINE_LIMBS {
            let mut d = [0_u64; INLINE_LIMBS];
            if let (Some(dst), Some(src)) = (d.get_mut(..len), s.get(..len)) {
                dst.copy_from_slice(src);
            }
            Mag::Small { len: len as u8, d }
        } else {
            Mag::Big(s.get(..len).unwrap_or(&[]).to_vec())
        }
    }

    fn from_vec(mut v: Vec<u64>) -> Mag {
        while v.last() == Some(&0) {
            v.pop();
        }
        if v.len() <= INLINE_LIMBS {
            let mut d = [0_u64; INLINE_LIMBS];
            for (dst, &src) in d.iter_mut().zip(&v) {
                *dst = src;
            }
            Mag::Small { len: v.len() as u8, d }
        } else {
            Mag::Big(v)
        }
    }
}

/// A signed integer of unbounded size: sign and canonical little-endian 64-bit limbs
/// (zero is `neg = false`, no limbs). Values up to 256 bits stay inline on the stack.
#[derive(Debug, Clone)]
pub(crate) struct Int {
    neg: bool,
    mag: Mag,
}

impl PartialEq for Int {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.neg == other.neg && self.mag.as_slice() == other.mag.as_slice()
    }
}

impl Eq for Int {}

#[inline]
fn cmp_mag(a: &[u64], b: &[u64]) -> Ordering {
    if a.len() != b.len() {
        return a.len().cmp(&b.len());
    }
    for (x, y) in a.iter().rev().zip(b.iter().rev()) {
        if x != y {
            return x.cmp(y);
        }
    }
    Ordering::Equal
}

fn add_mag(a: &[u64], b: &[u64]) -> Mag {
    if a.is_empty() {
        return Mag::from_slice(b);
    }
    if b.is_empty() {
        return Mag::from_slice(a);
    }
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    if long.len() <= INLINE_LIMBS {
        let mut d = [0_u64; INLINE_LIMBS];
        let mut carry = 0_u128;
        for (i, &x) in long.iter().enumerate() {
            let s = u128::from(x) + u128::from(short.get(i).copied().unwrap_or(0)) + carry;
            if let Some(slot) = d.get_mut(i) {
                *slot = s as u64;
            }
            carry = s >> 64;
        }
        if carry == 0 {
            return Mag::Small { len: long.len() as u8, d };
        }
        if long.len() < INLINE_LIMBS {
            if let Some(slot) = d.get_mut(long.len()) {
                *slot = carry as u64;
            }
            return Mag::Small { len: (long.len() + 1) as u8, d };
        }
        let mut out = Vec::with_capacity(INLINE_LIMBS + 1);
        out.extend_from_slice(&d);
        out.push(carry as u64);
        return Mag::Big(out);
    }
    let mut out = Vec::with_capacity(long.len() + 1);
    let mut carry = 0_u128;
    for (i, &x) in long.iter().enumerate() {
        let s = u128::from(x) + u128::from(short.get(i).copied().unwrap_or(0)) + carry;
        out.push(s as u64);
        carry = s >> 64;
    }
    if carry > 0 {
        out.push(carry as u64);
    }
    Mag::Big(out)
}

/// `a - b` for `|a| >= |b|`.
fn sub_mag(a: &[u64], b: &[u64]) -> Mag {
    if b.is_empty() {
        return Mag::from_slice(a);
    }
    if a.len() <= INLINE_LIMBS {
        let mut d = [0_u64; INLINE_LIMBS];
        let mut borrow = 0_u64;
        for (i, &x) in a.iter().enumerate() {
            let y = b.get(i).copied().unwrap_or(0);
            let (d1, b1) = x.overflowing_sub(y);
            let (d2, b2) = d1.overflowing_sub(borrow);
            if let Some(slot) = d.get_mut(i) {
                *slot = d2;
            }
            borrow = u64::from(b1 || b2);
        }
        return Mag::from_small(a.len(), d);
    }
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0_u64;
    for (i, &x) in a.iter().enumerate() {
        let y = b.get(i).copied().unwrap_or(0);
        let (d1, b1) = x.overflowing_sub(y);
        let (d2, b2) = d1.overflowing_sub(borrow);
        out.push(d2);
        borrow = u64::from(b1 || b2);
    }
    Mag::from_vec(out)
}

/// Multiplies `a` and `b` into stack slice `dst` (`dst.len() >= a.len() + b.len()`),
/// returning the trimmed limb length.
#[inline]
fn mul_into(a: &[u64], b: &[u64], dst: &mut [u64]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    if a.len() == 1 && b.len() == 1 {
        let (Some(&x), Some(&y)) = (a.first(), b.first()) else {
            return 0;
        };
        let p = u128::from(x) * u128::from(y);
        if let Some(s0) = dst.first_mut() {
            *s0 = p as u64;
        }
        let hi = (p >> 64) as u64;
        if hi == 0 {
            return 1;
        }
        if let Some(s1) = dst.get_mut(1) {
            *s1 = hi;
        }
        return 2;
    }
    let prod_len = a.len() + b.len();
    for slot in dst.iter_mut().take(prod_len) {
        *slot = 0;
    }
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0_u128;
        for (j, &y) in b.iter().enumerate() {
            let k = i + j;
            let cur = dst.get(k).copied().unwrap_or(0);
            let t = u128::from(x) * u128::from(y) + u128::from(cur) + carry;
            if let Some(slot) = dst.get_mut(k) {
                *slot = t as u64;
            }
            carry = t >> 64;
        }
        if let Some(slot) = dst.get_mut(i + b.len()) {
            *slot = carry as u64;
        }
    }
    let mut len = prod_len;
    while len > 0 && dst.get(len - 1) == Some(&0) {
        len -= 1;
    }
    len
}

/// Computes `(-1)^a_neg * a + (-1)^b_neg * b` into stack buffer `dst` (`dst.len() >= max(a.len(), b.len()) + 1`),
/// returning `(neg, trimmed_len)`.
#[inline]
fn add_signed_into(a_neg: bool, a: &[u64], b_neg: bool, b: &[u64], dst: &mut [u64]) -> (bool, usize) {
    if a_neg == b_neg {
        let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
        let mut carry = 0_u128;
        for (i, &x) in long.iter().enumerate() {
            let s = u128::from(x) + u128::from(short.get(i).copied().unwrap_or(0)) + carry;
            if let Some(slot) = dst.get_mut(i) {
                *slot = s as u64;
            }
            carry = s >> 64;
        }
        let mut len = long.len();
        if carry > 0 {
            if let Some(slot) = dst.get_mut(len) {
                *slot = carry as u64;
            }
            len += 1;
        }
        return (a_neg && len > 0, len);
    }
    let (res_neg, hi, lo) = match cmp_mag(a, b) {
        Ordering::Equal => return (false, 0),
        Ordering::Greater => (a_neg, a, b),
        Ordering::Less => (b_neg, b, a),
    };
    let mut borrow = 0_u64;
    for (i, &x) in hi.iter().enumerate() {
        let y = lo.get(i).copied().unwrap_or(0);
        let (d1, b1) = x.overflowing_sub(y);
        let (d2, b2) = d1.overflowing_sub(borrow);
        if let Some(slot) = dst.get_mut(i) {
            *slot = d2;
        }
        borrow = u64::from(b1 || b2);
    }
    let mut len = hi.len();
    while len > 0 && dst.get(len - 1) == Some(&0) {
        len -= 1;
    }
    (res_neg && len > 0, len)
}

fn mul_mag(a: &[u64], b: &[u64]) -> Mag {
    if a.is_empty() || b.is_empty() {
        return Mag::zero();
    }
    if a.len() == 1 && b.len() == 1 {
        let (Some(&x), Some(&y)) = (a.first(), b.first()) else {
            return Mag::zero();
        };
        let p = u128::from(x) * u128::from(y);
        return Mag::from_u128_limbs(p as u64, (p >> 64) as u64);
    }
    let prod_len = a.len() + b.len();
    if prod_len <= INLINE_LIMBS {
        let mut d = [0_u64; INLINE_LIMBS];
        let len = mul_into(a, b, &mut d);
        return Mag::Small { len: len as u8, d };
    }
    let mut out = vec![0_u64; prod_len];
    let len = mul_into(a, b, &mut out);
    out.truncate(len);
    Mag::from_vec(out)
}

/// Multiplicative inverse of an odd `u64` modulo `2^64` via Newton-Raphson lifting.
#[inline]
fn mod_inv_u64(d0: u64) -> u64 {
    let mut x = d0; // d0 * d0 == 1 (mod 8): 3 bits
    x = x.wrapping_mul(2_u64.wrapping_sub(d0.wrapping_mul(x))); // 6 bits
    x = x.wrapping_mul(2_u64.wrapping_sub(d0.wrapping_mul(x))); // 12 bits
    x = x.wrapping_mul(2_u64.wrapping_sub(d0.wrapping_mul(x))); // 24 bits
    x = x.wrapping_mul(2_u64.wrapping_sub(d0.wrapping_mul(x))); // 48 bits
    x.wrapping_mul(2_u64.wrapping_sub(d0.wrapping_mul(x))) // 64 bits
}

/// Number of trailing zero bits of a nonzero limb slice.
#[inline]
fn trailing_zeros_mag(a: &[u64]) -> (usize, u32) {
    for (i, &w) in a.iter().enumerate() {
        if w != 0 {
            return (i, w.trailing_zeros());
        }
    }
    (a.len(), 0)
}

/// Checks that `a` has at least `tz_limbs` zero limbs followed by `tz_bits` zero bits.
#[inline]
fn has_trailing_zeros(a: &[u64], tz_limbs: usize, tz_bits: u32) -> bool {
    if a.len() <= tz_limbs {
        return false;
    }
    for &w in a.get(..tz_limbs).unwrap_or(&[]) {
        if w != 0 {
            return false;
        }
    }
    if tz_bits == 0 {
        return true;
    }
    let mask = (1_u64 << tz_bits) - 1;
    a.get(tz_limbs).copied().unwrap_or(0) & mask == 0
}

/// Shifts `a` right by `tz_limbs * 64 + tz_bits` into `dst`, returning the trimmed length.
#[inline]
fn shr_into(a: &[u64], tz_limbs: usize, tz_bits: u32, dst: &mut [u64]) -> usize {
    let rem = a.len().saturating_sub(tz_limbs);
    if rem == 0 {
        return 0;
    }
    if tz_bits == 0 {
        for (i, slot) in dst.iter_mut().take(rem).enumerate() {
            *slot = a.get(tz_limbs + i).copied().unwrap_or(0);
        }
    } else {
        let rshift = tz_bits;
        let lshift = 64 - tz_bits;
        for (i, slot) in dst.iter_mut().take(rem).enumerate() {
            let lo = a.get(tz_limbs + i).copied().unwrap_or(0) >> rshift;
            let hi = a.get(tz_limbs + i + 1).copied().unwrap_or(0) << lshift;
            *slot = lo | hi;
        }
    }
    let mut len = rem;
    while len > 0 && dst.get(len - 1) == Some(&0) {
        len -= 1;
    }
    len
}

/// Jebelean 2-adic exact division of `w[0..vn]` by odd `d[0..dn]` (`vn >= dn >= 1`,
/// `d[0].wrapping_mul(inv) == 1`), writing the quotient into `q[0..vn - dn + 1]`.
/// Returns `true` iff `w == q * d` with zero remainder (proven by tracking exact borrows and
/// confirming every limb of `w` is reduced to zero).
fn div_exact_odd_buf(w: &mut [u64], vn: usize, d: &[u64], inv: u64, q: &mut [u64]) -> bool {
    let dn = d.len();
    let q_len = vn - dn + 1;
    for i in 0..q_len {
        let wi = w.get(i).copied().unwrap_or(0);
        let qi = wi.wrapping_mul(inv);
        if let Some(slot) = q.get_mut(i) {
            *slot = qi;
        }
        if qi == 0 {
            continue;
        }
        let mut borrow = 0_u128;
        for (j, &dj) in d.iter().enumerate() {
            let p = u128::from(qi) * u128::from(dj) + borrow;
            let p_lo = p as u64;
            let p_hi = p >> 64;
            let Some(slot) = w.get_mut(i + j) else {
                return false;
            };
            let (diff, sub_b) = slot.overflowing_sub(p_lo);
            *slot = diff;
            borrow = p_hi + u128::from(sub_b);
        }
        let mut k = i + dn;
        while borrow > 0 {
            let Some(slot) = w.get_mut(k) else {
                return false;
            };
            let b_lo = borrow as u64;
            let b_hi = borrow >> 64;
            let (diff, sub_b) = slot.overflowing_sub(b_lo);
            *slot = diff;
            borrow = b_hi + u128::from(sub_b);
            k += 1;
        }
    }
    w.get(q_len..vn).unwrap_or(&[]).iter().all(|&x| x == 0)
}

/// Division-free 2-adic exact division when shifted dividend fits in `<= 2` limbs (`<= 128` bits).
#[inline]
fn div_exact_u128_odd(w0: u64, w1: u64, d_odd: &[u64], inv: u64) -> Option<Mag> {
    let dn = d_odd.len();
    if w1 == 0 {
        if dn != 1 {
            return None;
        }
        let d0 = *d_odd.first()?;
        if w0 < d0 {
            return None;
        }
        if w0 == d0 {
            return Some(Mag::one());
        }
        let q0 = w0.wrapping_mul(inv);
        if u128::from(q0) * u128::from(d0) != u128::from(w0) {
            return None;
        }
        return Some(Mag::from_u64(q0));
    }
    if dn == 1 {
        let d0 = *d_odd.first()?;
        let q0 = w0.wrapping_mul(inv);
        let p0 = u128::from(q0) * u128::from(d0);
        let (rem1, b1) = w1.overflowing_sub((p0 >> 64) as u64);
        if b1 {
            return None;
        }
        let q1 = rem1.wrapping_mul(inv);
        if u128::from(q1) * u128::from(d0) != u128::from(rem1) {
            return None;
        }
        return Some(Mag::from_u128_limbs(q0, q1));
    }
    if dn == 2 {
        let d0 = *d_odd.first()?;
        let d1 = *d_odd.get(1)?;
        if w1 < d1 || (w1 == d1 && w0 < d0) {
            return None;
        }
        if w1 == d1 && w0 == d0 {
            return Some(Mag::one());
        }
        let q0 = w0.wrapping_mul(inv);
        let p0 = u128::from(q0) * u128::from(d0);
        let p1 = u128::from(q0) * u128::from(d1) + (p0 >> 64);
        if (p0 as u64) != w0 || (p1 as u64) != w1 || (p1 >> 64) != 0 {
            return None;
        }
        return Some(Mag::from_u64(q0));
    }
    None
}

/// Exact division of magnitudes `a / b`, given pre-stripped odd `d_odd` and its 2-adic inverse.
fn div_exact_with_prepared(a: &[u64], tz_limbs: usize, tz_bits: u32, d_odd: &[u64], inv: u64) -> Option<Mag> {
    if a.is_empty() {
        return Some(Mag::zero());
    }
    if !has_trailing_zeros(a, tz_limbs, tz_bits) {
        return None;
    }
    let shifted_cap = a.len() - tz_limbs;
    // Fast path: power-of-two divisor (`d_odd == 1`) is just a right shift.
    if d_odd.len() == 1 && d_odd.first() == Some(&1) {
        if shifted_cap <= INLINE_LIMBS {
            let mut dst = [0_u64; INLINE_LIMBS];
            let len = shr_into(a, tz_limbs, tz_bits, &mut dst);
            return Some(Mag::Small { len: len as u8, d: dst });
        }
        let mut dst = vec![0_u64; shifted_cap];
        let len = shr_into(a, tz_limbs, tz_bits, &mut dst);
        dst.truncate(len);
        return Some(Mag::from_vec(dst));
    }
    // Zero-division 2-adic fast path when shifted dividend fits in <= 2 limbs (<= 128 bits).
    if shifted_cap <= 2 {
        let mut w = [0_u64; 2];
        let vn = shr_into(a, tz_limbs, tz_bits, &mut w);
        if vn == 0 {
            return Some(Mag::zero());
        }
        return div_exact_u128_odd(w[0], w[1], d_odd, inv);
    }
    // Compact stack path for dividends up to 832 bits (`MID_STACK_LIMBS` u64 limbs: typical
    // 4x4 Bareiss products including wide-exponent `rhs_bar`).
    if shifted_cap <= MID_STACK_LIMBS {
        let mut w = [0_u64; MID_STACK_LIMBS];
        let vn = shr_into(a, tz_limbs, tz_bits, &mut w);
        if vn <= 2 {
            return div_exact_u128_odd(w[0], w[1], d_odd, inv);
        }
        // 1-limb odd divisor: exact streaming 2-adic division (zero `cmp_mag`, zero `w` write).
        if d_odd.len() == 1 {
            let d0 = *d_odd.first()?;
            let mut q = [0_u64; MID_STACK_LIMBS];
            let mut borrow = 0_u64;
            for i in 0..vn {
                let qi = w[i].wrapping_sub(borrow).wrapping_mul(inv);
                let p = u128::from(qi) * u128::from(d0) + u128::from(borrow);
                borrow = (p >> 64) as u64;
                q[i] = qi;
            }
            if borrow != 0 {
                return None;
            }
            return Some(Mag::from_slice(q.get(..vn)?));
        }
        let w_slice = w.get(..vn)?;
        match cmp_mag(w_slice, d_odd) {
            Ordering::Less => return None,
            Ordering::Equal => return Some(Mag::one()),
            Ordering::Greater => {}
        }
        let mut q = [0_u64; MID_STACK_LIMBS];
        let q_len = vn - d_odd.len() + 1;
        if !div_exact_odd_buf(w.get_mut(..vn)?, vn, d_odd, inv, &mut q) {
            return None;
        }
        return Some(Mag::from_slice(q.get(..q_len)?));
    }
    // Larger stack path up to 1024 bits (16 u64 limbs).
    if shifted_cap <= DIV_STACK_LIMBS {
        let mut w = [0_u64; DIV_STACK_LIMBS];
        let vn = shr_into(a, tz_limbs, tz_bits, &mut w);
        let w_slice = w.get(..vn)?;
        match cmp_mag(w_slice, d_odd) {
            Ordering::Less => return None,
            Ordering::Equal => return Some(Mag::one()),
            Ordering::Greater => {}
        }
        let mut q = [0_u64; DIV_STACK_LIMBS];
        let q_len = vn - d_odd.len() + 1;
        if !div_exact_odd_buf(w.get_mut(..vn)?, vn, d_odd, inv, &mut q) {
            return None;
        }
        return Some(Mag::from_slice(q.get(..q_len)?));
    }
    // Arbitrary-precision heap fallback for dividends > 1024 bits.
    let mut w = vec![0_u64; shifted_cap];
    let vn = shr_into(a, tz_limbs, tz_bits, &mut w);
    let w_slice = w.get(..vn)?;
    match cmp_mag(w_slice, d_odd) {
        Ordering::Less => return None,
        Ordering::Equal => return Some(Mag::one()),
        Ordering::Greater => {}
    }
    let q_len = vn - d_odd.len() + 1;
    let mut q = vec![0_u64; q_len];
    if !div_exact_odd_buf(w.get_mut(..vn)?, vn, d_odd, inv, &mut q) {
        return None;
    }
    Some(Mag::from_vec(q))
}

/// Precomputed exact-division state for a fixed nonzero divisor `d` (reused across every cell
/// of a Bareiss pivot).
struct PreparedDivisor {
    neg: bool,
    tz_limbs: usize,
    tz_bits: u32,
    d_odd: Mag,
    inv: u64,
    is_pos_one: bool,
    is_pow2: bool,
}

impl PreparedDivisor {
    fn new(d: &Int) -> Option<PreparedDivisor> {
        let s = d.mag.as_slice();
        if s.is_empty() {
            return None;
        }
        if !d.neg && d.mag.is_one() {
            return Some(PreparedDivisor {
                neg: false,
                tz_limbs: 0,
                tz_bits: 0,
                d_odd: Mag::one(),
                inv: 1,
                is_pos_one: true,
                is_pow2: true,
            });
        }
        let (tz_limbs, tz_bits) = trailing_zeros_mag(s);
        let shifted_cap = s.len() - tz_limbs;
        let d_odd = if shifted_cap <= INLINE_LIMBS {
            let mut dst = [0_u64; INLINE_LIMBS];
            let len = shr_into(s, tz_limbs, tz_bits, &mut dst);
            Mag::Small { len: len as u8, d: dst }
        } else {
            let mut dst = vec![0_u64; shifted_cap];
            let len = shr_into(s, tz_limbs, tz_bits, &mut dst);
            dst.truncate(len);
            Mag::from_vec(dst)
        };
        let d0 = *d_odd.as_slice().first()?;
        let is_pow2 = d_odd.len_is_one_value_one();
        Some(PreparedDivisor { neg: d.neg, tz_limbs, tz_bits, d_odd, inv: mod_inv_u64(d0), is_pos_one: false, is_pow2 })
    }

    #[inline]
    fn div_exact_u128(&self, a_neg: bool, a: u128) -> Option<Int> {
        if a == 0 {
            return Some(Int::zero());
        }
        if self.is_pos_one {
            return Some(Int::norm(a_neg, Mag::from_u128_limbs(a as u64, (a >> 64) as u64)));
        }
        if self.tz_limbs == 0 {
            let shifted = if self.tz_bits == 0 {
                a
            } else {
                let mask = (1_u128 << self.tz_bits) - 1;
                if (a & mask) != 0 {
                    return None;
                }
                a >> self.tz_bits
            };
            let w0 = shifted as u64;
            let w1 = (shifted >> 64) as u64;
            if self.is_pow2 {
                return Some(Int::norm(a_neg != self.neg, Mag::from_u128_limbs(w0, w1)));
            }
            let q = div_exact_u128_odd(w0, w1, self.d_odd.as_slice(), self.inv)?;
            return Some(Int::norm(a_neg != self.neg, q));
        }
        if self.tz_limbs == 1 {
            if (a as u64) != 0 {
                return None;
            }
            let hi = (a >> 64) as u64;
            if self.tz_bits > 0 && (hi & ((1_u64 << self.tz_bits) - 1)) != 0 {
                return None;
            }
            let shifted = hi >> self.tz_bits;
            if self.is_pow2 {
                return Some(Int::norm(a_neg != self.neg, Mag::from_u64(shifted)));
            }
            let q = div_exact_u128_odd(shifted, 0, self.d_odd.as_slice(), self.inv)?;
            return Some(Int::norm(a_neg != self.neg, q));
        }
        None
    }

    #[inline]
    fn div_exact_slice(&self, a_neg: bool, a_mag: &[u64]) -> Option<Int> {
        if a_mag.is_empty() {
            return Some(Int::zero());
        }
        if self.is_pos_one {
            return Some(Int::norm(a_neg, Mag::from_slice(a_mag)));
        }
        let q = div_exact_with_prepared(a_mag, self.tz_limbs, self.tz_bits, self.d_odd.as_slice(), self.inv)?;
        Some(Int::norm(a_neg != self.neg, q))
    }

    #[inline]
    fn div_exact(&self, a: &Int) -> Option<Int> {
        if a.is_zero() {
            return Some(Int::zero());
        }
        if self.is_pos_one {
            return Some(a.clone());
        }
        let q =
            div_exact_with_prepared(a.mag.as_slice(), self.tz_limbs, self.tz_bits, self.d_odd.as_slice(), self.inv)?;
        Some(Int::norm(a.neg != self.neg, q))
    }
}

impl Mag {
    #[inline]
    fn len_is_one_value_one(&self) -> bool {
        self.is_one()
    }
}

fn add_signed(a_neg: bool, a_mag: &[u64], b_neg: bool, b_mag: &[u64]) -> Int {
    if a_neg == b_neg {
        return Int::norm(a_neg, add_mag(a_mag, b_mag));
    }
    match cmp_mag(a_mag, b_mag) {
        Ordering::Equal => Int::zero(),
        Ordering::Greater => Int::norm(a_neg, sub_mag(a_mag, b_mag)),
        Ordering::Less => Int::norm(b_neg, sub_mag(b_mag, a_mag)),
    }
}

impl Int {
    #[inline]
    pub(crate) fn zero() -> Int {
        Int { neg: false, mag: Mag::zero() }
    }

    #[inline]
    fn set_zero(&mut self) {
        self.neg = false;
        match &mut self.mag {
            Mag::Small { len, .. } => *len = 0,
            Mag::Big(_) => self.mag = Mag::zero(),
        }
    }

    #[inline]
    pub(crate) fn is_zero(&self) -> bool {
        self.mag.is_zero()
    }

    /// `(-1)^neg * m * 2^sh`.
    fn from_parts(neg: bool, m: u64, sh: u32) -> Int {
        if m == 0 {
            return Int::zero();
        }
        let limbs = (sh / 64) as usize;
        let bits = sh % 64;
        let w = u128::from(m) << bits;
        let lo = w as u64;
        let hi = (w >> 64) as u64;
        let needed = limbs + if hi != 0 { 2 } else { 1 };
        if needed <= INLINE_LIMBS {
            let mut d = [0_u64; INLINE_LIMBS];
            if let Some(slot) = d.get_mut(limbs) {
                *slot = lo;
            }
            if hi != 0 {
                if let Some(slot) = d.get_mut(limbs + 1) {
                    *slot = hi;
                }
            }
            return Int { neg, mag: Mag::Small { len: needed as u8, d } };
        }
        let mut mag = vec![0_u64; needed];
        if let Some(slot) = mag.get_mut(limbs) {
            *slot = lo;
        }
        if hi != 0 {
            if let Some(slot) = mag.get_mut(limbs + 1) {
                *slot = hi;
            }
        }
        Int { neg, mag: Mag::Big(mag) }
    }

    #[inline]
    pub(crate) fn sign(&self) -> Ordering {
        if self.mag.is_zero() {
            Ordering::Equal
        } else if self.neg {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    }

    #[inline]
    fn norm(neg: bool, mag: Mag) -> Int {
        Int { neg: neg && !mag.is_zero(), mag }
    }

    #[inline]
    fn negate_in_place(&mut self) {
        if !self.mag.is_zero() {
            self.neg = !self.neg;
        }
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn plus(&self, o: &Int) -> Int {
        add_signed(self.neg, self.mag.as_slice(), o.neg, o.mag.as_slice())
    }

    #[inline]
    pub(crate) fn minus(&self, o: &Int) -> Int {
        add_signed(self.neg, self.mag.as_slice(), !o.neg, o.mag.as_slice())
    }

    #[inline]
    pub(crate) fn times(&self, o: &Int) -> Int {
        Int::norm(self.neg != o.neg, mul_mag(self.mag.as_slice(), o.mag.as_slice()))
    }

    /// `self / o` when the division is exact; `None` for `o = 0` or a nonzero remainder.
    #[cfg(test)]
    pub(crate) fn div_exact(&self, o: &Int) -> Option<Int> {
        let prep = PreparedDivisor::new(o)?;
        prep.div_exact(self)
    }

    #[inline]
    pub(crate) fn compare(&self, o: &Int) -> Ordering {
        match (self.neg, o.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => cmp_mag(self.mag.as_slice(), o.mag.as_slice()),
            (true, true) => cmp_mag(o.mag.as_slice(), self.mag.as_slice()),
        }
    }
}

/// Exact comparison of `a * b` against `c * d` without heap allocation when both products fit
/// within `MID_STACK_LIMBS` (`<= 832` bits), falling back to full arbitrary-precision `Int::times`.
#[inline]
fn cmp_products(a: &Int, b: &Int, c: &Int, d: &Int) -> Ordering {
    let ab_zero = a.is_zero() || b.is_zero();
    let cd_zero = c.is_zero() || d.is_zero();
    if ab_zero && cd_zero {
        return Ordering::Equal;
    }
    let ab_neg = !ab_zero && (a.neg != b.neg);
    let cd_neg = !cd_zero && (c.neg != d.neg);
    if ab_zero {
        return if cd_neg { Ordering::Greater } else { Ordering::Less };
    }
    if cd_zero {
        return if ab_neg { Ordering::Less } else { Ordering::Greater };
    }
    if ab_neg != cd_neg {
        return if ab_neg { Ordering::Less } else { Ordering::Greater };
    }
    let a_s = a.mag.as_slice();
    let b_s = b.mag.as_slice();
    let c_s = c.mag.as_slice();
    let d_s = d.mag.as_slice();
    let mag_ord = if a_s.len() == 1 && b_s.len() == 1 && c_s.len() == 1 && d_s.len() == 1 {
        let p1 = u128::from(a_s.first().copied().unwrap_or(0)) * u128::from(b_s.first().copied().unwrap_or(0));
        let p2 = u128::from(c_s.first().copied().unwrap_or(0)) * u128::from(d_s.first().copied().unwrap_or(0));
        p1.cmp(&p2)
    } else if a_s.len() + b_s.len() <= MID_STACK_LIMBS && c_s.len() + d_s.len() <= MID_STACK_LIMBS {
        let mut p1 = [0_u64; MID_STACK_LIMBS];
        let mut p2 = [0_u64; MID_STACK_LIMBS];
        let l1 = mul_into(a_s, b_s, &mut p1);
        let l2 = mul_into(c_s, d_s, &mut p2);
        cmp_mag(p1.get(..l1).unwrap_or(&[]), p2.get(..l2).unwrap_or(&[]))
    } else {
        return a.times(b).compare(&c.times(d));
    };
    if ab_neg {
        mag_ord.reverse()
    } else {
        mag_ord
    }
}

/// A finite `x` as `(negative, significand, exponent)` with `|x| = significand * 2^exponent`.
#[inline]
fn decompose(x: f64) -> (bool, u64, i32) {
    let bits = x.to_bits();
    let negative = bits >> 63 == 1;
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1_u64 << 52) - 1);
    if biased == 0 {
        (negative, fraction, -1074)
    } else {
        (negative, fraction | (1_u64 << 52), biased - 1075)
    }
}

/// Scales the finite column `xs` (negated when `negate_all == true`) by one power of two into
/// exact integers pushed onto `out`. Uses a stack buffer when `xs.len() <= 16`.
fn scaled_column_into(xs: &[f64], negate_all: bool, out: &mut Vec<Int>) -> Option<()> {
    let n = xs.len();
    let mut emin: Option<i32> = None;
    if n <= 16 {
        let mut parts = [(false, 0_u64, 0_i32); 16];
        for (slot, &raw) in parts.iter_mut().zip(xs) {
            let x = if negate_all { -raw } else { raw };
            if !x.is_finite() {
                return None;
            }
            let (neg, m, e) = decompose(x);
            if m == 0 {
                *slot = (neg, 0, e);
            } else {
                let tz = m.trailing_zeros();
                let e_adj = e + tz as i32;
                emin = match emin {
                    None => Some(e_adj),
                    Some(cur) if e_adj < cur => Some(e_adj),
                    some => some,
                };
                *slot = (neg, m >> tz, e_adj);
            }
        }
        let emin = emin.unwrap_or(0);
        for &(neg, m, e) in parts.iter().take(n) {
            if m == 0 {
                out.push(Int::zero());
            } else {
                let sh = u32::try_from(e - emin).ok()?;
                out.push(Int::from_parts(neg, m, sh));
            }
        }
        return Some(());
    }
    let mut parts = Vec::with_capacity(n);
    for &raw in xs {
        let x = if negate_all { -raw } else { raw };
        if !x.is_finite() {
            return None;
        }
        let (neg, m, e) = decompose(x);
        if m == 0 {
            parts.push((neg, 0, e));
        } else {
            let tz = m.trailing_zeros();
            let e_adj = e + tz as i32;
            emin = match emin {
                None => Some(e_adj),
                Some(cur) if e_adj < cur => Some(e_adj),
                some => some,
            };
            parts.push((neg, m >> tz, e_adj));
        }
    }
    let emin = emin.unwrap_or(0);
    for &(neg, m, e) in &parts {
        if m == 0 {
            out.push(Int::zero());
        } else {
            let sh = u32::try_from(e - emin).ok()?;
            out.push(Int::from_parts(neg, m, sh));
        }
    }
    Some(())
}

/// The finite column `xs` times one power of two, as exact integers (positive scale).
#[cfg(test)]
fn scaled_column(xs: &[f64]) -> Option<Vec<Int>> {
    let mut out = Vec::with_capacity(xs.len());
    scaled_column_into(xs, false, &mut out)?;
    Some(out)
}

// ------------------------------------------------------------------ exact Revised Bareiss Phase 1

/// Stack-accumulated exact integer dot product `sum_j a[j] * b[j]` (zero heap allocations for
/// all sums up to 576 bits; spills seamlessly to unbounded `Int` above that).
fn dot_int(a: &[Int], b: &[Int]) -> Int {
    let mut acc_neg = false;
    let mut acc = [0_u64; MID_STACK_LIMBS];
    let mut acc_len = 0_usize;
    let mut prod = [0_u64; MID_STACK_LIMBS];
    let mut tmp = [0_u64; MID_STACK_LIMBS];
    let mut spill: Option<Int> = None;

    for (x, y) in a.iter().zip(b) {
        if x.is_zero() || y.is_zero() {
            continue;
        }
        if let Some(ref mut sp) = spill {
            let p = x.times(y);
            *sp = add_signed(sp.neg, sp.mag.as_slice(), p.neg, p.mag.as_slice());
            continue;
        }
        let xs = x.mag.as_slice();
        let ys = y.mag.as_slice();
        let p_neg = x.neg != y.neg;
        let pn = xs.len() + ys.len();
        if pn < MID_STACK_LIMBS && acc_len < MID_STACK_LIMBS {
            let plen = mul_into(xs, ys, &mut prod);
            if acc_len == 0 {
                if let (Some(dst), Some(src)) = (acc.get_mut(..plen), prod.get(..plen)) {
                    dst.copy_from_slice(src);
                }
                acc_len = plen;
                acc_neg = p_neg && plen > 0;
            } else {
                let (n_neg, n_len) = add_signed_into(
                    acc_neg,
                    acc.get(..acc_len).unwrap_or(&[]),
                    p_neg,
                    prod.get(..plen).unwrap_or(&[]),
                    &mut tmp,
                );
                if let (Some(dst), Some(src)) = (acc.get_mut(..n_len), tmp.get(..n_len)) {
                    dst.copy_from_slice(src);
                }
                acc_len = n_len;
                acc_neg = n_neg;
            }
            continue;
        }
        let cur = Int::norm(acc_neg, Mag::from_slice(acc.get(..acc_len).unwrap_or(&[])));
        let p = x.times(y);
        spill = Some(add_signed(cur.neg, cur.mag.as_slice(), p.neg, p.mag.as_slice()));
    }
    match spill {
        Some(sp) => sp,
        None => Int::norm(acc_neg, Mag::from_slice(acc.get(..acc_len).unwrap_or(&[]))),
    }
}

/// Sign of the exact integer dot product `sum_j a[j] * b[j]` without constructing a result `Int`
/// when the sum fits in `MID_STACK_LIMBS` limbs.
fn dot_int_sign(a: &[Int], b: &[Int]) -> Ordering {
    let mut acc_neg = false;
    let mut acc = [0_u64; MID_STACK_LIMBS];
    let mut acc_len = 0_usize;
    let mut prod = [0_u64; MID_STACK_LIMBS];
    let mut tmp = [0_u64; MID_STACK_LIMBS];
    let mut spill: Option<Int> = None;

    for (x, y) in a.iter().zip(b) {
        if x.is_zero() || y.is_zero() {
            continue;
        }
        if let Some(ref mut sp) = spill {
            let p = x.times(y);
            *sp = add_signed(sp.neg, sp.mag.as_slice(), p.neg, p.mag.as_slice());
            continue;
        }
        let xs = x.mag.as_slice();
        let ys = y.mag.as_slice();
        let p_neg = x.neg != y.neg;
        let pn = xs.len() + ys.len();
        if pn < MID_STACK_LIMBS && acc_len < MID_STACK_LIMBS {
            let plen = mul_into(xs, ys, &mut prod);
            if acc_len == 0 {
                if let (Some(dst), Some(src)) = (acc.get_mut(..plen), prod.get(..plen)) {
                    dst.copy_from_slice(src);
                }
                acc_len = plen;
                acc_neg = p_neg && plen > 0;
            } else {
                let (n_neg, n_len) = add_signed_into(
                    acc_neg,
                    acc.get(..acc_len).unwrap_or(&[]),
                    p_neg,
                    prod.get(..plen).unwrap_or(&[]),
                    &mut tmp,
                );
                if let (Some(dst), Some(src)) = (acc.get_mut(..n_len), tmp.get(..n_len)) {
                    dst.copy_from_slice(src);
                }
                acc_len = n_len;
                acc_neg = n_neg;
            }
            continue;
        }
        let cur = Int::norm(acc_neg, Mag::from_slice(acc.get(..acc_len).unwrap_or(&[])));
        let p = x.times(y);
        spill = Some(add_signed(cur.neg, cur.mag.as_slice(), p.neg, p.mag.as_slice()));
    }
    match spill {
        Some(sp) => sp.sign(),
        None => {
            if acc_len == 0 {
                Ordering::Equal
            } else if acc_neg {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
    }
}

/// Computes `(a * b) / d` using a 1-limb `u128` fast path or stack scratch.
#[inline]
fn bareiss_mul_div(
    a_neg: bool,
    a_s: &[u64],
    b_neg: bool,
    b_s: &[u64],
    a: &Int,
    b: &Int,
    prep: &PreparedDivisor,
) -> Option<Int> {
    if a_s.len() == 1 && b_s.len() == 1 {
        let (&x, &y) = (a_s.first()?, b_s.first()?);
        return prep.div_exact_u128(a_neg != b_neg, u128::from(x) * u128::from(y));
    }
    if a_s.len() + b_s.len() <= MID_STACK_LIMBS {
        let mut p = [0_u64; MID_STACK_LIMBS];
        let len = mul_into(a_s, b_s, &mut p);
        return prep.div_exact_slice(a_neg != b_neg, p.get(..len)?);
    }
    let mut v = a.times(b);
    if !v.is_zero() {
        v.neg = a_neg != b_neg;
    }
    prep.div_exact(&v)
}

/// Computes `(prs * slot - ais * pk) / d` using a 1-limb `u128` fast path or stack limb scratch
/// (zero intermediate `Int` allocations for all products up to 512 bits).
#[inline]
fn bareiss_cell(prs: &Int, slot: &Int, ais: &Int, pk: &Int, prep: &PreparedDivisor) -> Option<Int> {
    let prs_s = prs.mag.as_slice();
    let slot_s = slot.mag.as_slice();
    let ais_s = ais.mag.as_slice();
    let pk_s = pk.mag.as_slice();
    if prs_s.len() == 1 && slot_s.len() == 1 && ais_s.len() == 1 && pk_s.len() == 1 {
        let p1 = u128::from(*prs_s.first()?) * u128::from(*slot_s.first()?);
        let p2 = u128::from(*ais_s.first()?) * u128::from(*pk_s.first()?);
        let n1 = prs.neg != slot.neg;
        let n2 = !(ais.neg != pk.neg);
        if n1 == n2 {
            if let Some(sum) = p1.checked_add(p2) {
                return prep.div_exact_u128(n1, sum);
            }
        } else {
            return match p1.cmp(&p2) {
                Ordering::Equal => Some(Int::zero()),
                Ordering::Greater => prep.div_exact_u128(n1, p1 - p2),
                Ordering::Less => prep.div_exact_u128(n2, p2 - p1),
            };
        }
    }
    let n1 = prs_s.len() + slot_s.len();
    let n2 = ais_s.len() + pk_s.len();
    if n1 < MID_STACK_LIMBS && n2 < MID_STACK_LIMBS {
        let mut p1 = [0_u64; MID_STACK_LIMBS];
        let mut p2 = [0_u64; MID_STACK_LIMBS];
        let mut diff = [0_u64; MID_STACK_LIMBS];
        let l1 = mul_into(prs_s, slot_s, &mut p1);
        let l2 = mul_into(ais_s, pk_s, &mut p2);
        let (d_neg, d_len) =
            add_signed_into(prs.neg != slot.neg, p1.get(..l1)?, !(ais.neg != pk.neg), p2.get(..l2)?, &mut diff);
        return prep.div_exact_slice(d_neg, diff.get(..d_len)?);
    }
    let v = prs.times(slot).minus(&ais.times(pk));
    prep.div_exact(&v)
}

/// Exact fraction-free (Bareiss) pivot on the revised `n x (n + 1)` matrix `[M | rhs_bar]`
/// (`M = d * B^-1`, `rhs_bar = d * B^-1 b_0`) given the entering column `u = d * B^-1 a_s` and
/// leaving row `r`. Produces the exact same `[M | rhs_bar]` and denominator `d` as pivoting the
/// full `(n + 1) x (m + n + 1)` tableau, while updating only `(n - 1) * (n + 1)` cells.
fn bareiss_pivot_revised(mr: &mut [Int], n: usize, u: &[Int], d: &mut Int, r: usize) -> Option<()> {
    let width = n + 1;
    let r_start = r.checked_mul(width)?;
    let prs = u.get(r)?.clone();
    if prs.is_zero() {
        return None;
    }
    let prep = PreparedDivisor::new(d)?;
    let prs_eq_d = prs == *d;
    let prs_s = prs.mag.as_slice();
    let (before, from_r) = mr.split_at_mut(r_start);
    let (pivot_row, after) = from_r.split_at_mut(width);
    for i in 0..n {
        if i == r {
            continue;
        }
        let row = if i < r {
            let off = i * width;
            before.get_mut(off..off + width)?
        } else {
            let off = (i - r - 1) * width;
            after.get_mut(off..off + width)?
        };
        let ais = u.get(i)?;
        if ais.is_zero() {
            if prs_eq_d {
                continue;
            }
            for slot in row.iter_mut() {
                if !slot.is_zero() {
                    let slot_s = slot.mag.as_slice();
                    *slot = bareiss_mul_div(prs.neg, prs_s, slot.neg, slot_s, &prs, slot, &prep)?;
                }
            }
            continue;
        }
        let ais_s = ais.mag.as_slice();
        for (slot, pk) in row.iter_mut().zip(pivot_row.iter()) {
            let slot_zero = slot.is_zero();
            let pk_zero = pk.is_zero();
            if slot_zero && pk_zero {
                continue;
            }
            if slot_zero {
                let pk_s = pk.mag.as_slice();
                *slot = bareiss_mul_div(!ais.neg, ais_s, pk.neg, pk_s, ais, pk, &prep)?;
            } else if pk_zero {
                let slot_s = slot.mag.as_slice();
                *slot = bareiss_mul_div(prs.neg, prs_s, slot.neg, slot_s, &prs, slot, &prep)?;
            } else {
                *slot = bareiss_cell(&prs, slot, ais, pk, &prep)?;
            }
        }
    }
    *d = prs;
    Some(())
}

#[inline]
fn actual_sign(x_sgn: Ordering, d_sgn: Ordering) -> Ordering {
    match (x_sgn, d_sgn) {
        (Ordering::Equal, _) => Ordering::Equal,
        (a, Ordering::Greater) => a,
        (a, _) => a.reverse(),
    }
}

#[inline]
fn basis_contains(basis: &[usize], basis_mask: u128, k: usize) -> bool {
    if k < 128 {
        (basis_mask & (1_u128 << k)) != 0
    } else {
        basis.contains(&k)
    }
}

const FAST_MAX_N: usize = 8;
const FAST_MAX_ELEMS: usize = 256;

enum FastReduce {
    Done(Option<Vec<usize>>),
    Overflow,
}

#[inline]
fn i128_sign(v: i128) -> Ordering {
    v.cmp(&0)
}

#[inline]
fn scaled_column_i128(xs: &[f64], negate_all: bool, max_entry_bits: u32, dst: &mut [i128]) -> Option<bool> {
    let n = xs.len();
    let mut parts = [(false, 0_u64, 0_i32); FAST_MAX_N];
    let mut emin: Option<i32> = None;
    for (slot, &raw) in parts.iter_mut().zip(xs) {
        let x = if negate_all { -raw } else { raw };
        if !x.is_finite() {
            // Non-finite input -> exact failure (not i128 overflow).
            return Some(false);
        }
        let (neg, m, e) = decompose(x);
        if m == 0 {
            *slot = (neg, 0, e);
        } else {
            let tz = m.trailing_zeros();
            let e_adj = e + tz as i32;
            emin = match emin {
                None => Some(e_adj),
                Some(cur) if e_adj < cur => Some(e_adj),
                some => some,
            };
            *slot = (neg, m >> tz, e_adj);
        }
    }
    let emin = emin.unwrap_or(0);
    for (slot, &(neg, m, e)) in dst.iter_mut().zip(parts.iter().take(n)) {
        if m == 0 {
            *slot = 0;
        } else {
            let sh = u32::try_from(e - emin).ok()?;
            let mbits = 64 - m.leading_zeros();
            if sh.saturating_add(mbits) > max_entry_bits {
                return None;
            }
            let mag = i128::from(m) << sh;
            *slot = if neg { -mag } else { mag };
        }
    }
    Some(true)
}

#[inline]
fn dot_i128(a: &[i128], b: &[i128]) -> Option<i128> {
    let mut acc = 0_i128;
    for (&x, &y) in a.iter().zip(b) {
        if x != 0 && y != 0 {
            acc = acc.checked_add(x.checked_mul(y)?)?;
        }
    }
    Some(acc)
}

#[inline]
fn bareiss_pivot_i128(mr: &mut [i128], n: usize, u: &[i128; FAST_MAX_N], d: &mut i128, r: usize) -> Option<()> {
    let width = n + 1;
    let prs = u[r];
    let dd = *d;
    if prs == 0 || dd == 0 {
        return None;
    }
    let r_start = r * width;
    let (before, from_r) = mr.split_at_mut(r_start);
    let (pivot_row, after) = from_r.split_at_mut(width);
    for (i, &ais) in u.iter().enumerate().take(n) {
        if i == r {
            continue;
        }
        let row = if i < r {
            before.get_mut(i * width..(i + 1) * width)?
        } else {
            let off = (i - r - 1) * width;
            after.get_mut(off..off + width)?
        };
        if ais == 0 {
            if prs == dd {
                continue;
            }
            for slot in row.iter_mut() {
                let sv = *slot;
                if sv != 0 {
                    let num = prs.checked_mul(sv)?;
                    if dd == 1 {
                        *slot = num;
                    } else {
                        if num.checked_rem(dd)? != 0 {
                            return None;
                        }
                        *slot = num.checked_div(dd)?;
                    }
                }
            }
            continue;
        }
        for (slot, &pk) in row.iter_mut().zip(pivot_row.iter()) {
            let sv = *slot;
            if sv == 0 && pk == 0 {
                continue;
            }
            let num = if sv == 0 {
                ais.checked_mul(pk)?.checked_neg()?
            } else if pk == 0 {
                prs.checked_mul(sv)?
            } else {
                prs.checked_mul(sv)?.checked_sub(ais.checked_mul(pk)?)?
            };
            if dd == 1 {
                *slot = num;
            } else {
                if num.checked_rem(dd)? != 0 {
                    return None;
                }
                *slot = num.checked_div(dd)?;
            }
        }
    }
    *d = prs;
    Some(())
}

/// Zero-allocation exact checked `i128` Revised Bareiss Phase-1 Simplex for `n <= 8` with
/// small-integer inputs (dyadic fractions whose `n x n` minors stay within `i128`). Exits in
/// `O(n)` before pivoting when entry bit widths would overflow `i128`, avoiding wasted pivots
/// before `reduce_flat_bigint`.
fn try_reduce_i128(rows_flat: &[f64], m: usize, q: &[f64]) -> FastReduce {
    let n = q.len();
    if n == 0 || n > FAST_MAX_N || m < n {
        return FastReduce::Overflow;
    }
    let Some(total) = m.checked_mul(n) else {
        return FastReduce::Overflow;
    };
    if rows_flat.len() != total {
        return FastReduce::Done(None);
    }
    // Conservative entry-bit budget so an n x n Bareiss product fits in i128 without wasted pivots.
    let max_entry_bits = 118_u32 / (n as u32);

    let mut rhs = [0_i128; FAST_MAX_N];
    match scaled_column_i128(q, true, max_entry_bits, rhs.get_mut(..n).unwrap_or(&mut [])) {
        Some(true) => {}
        Some(false) => return FastReduce::Done(None),
        None => return FastReduce::Overflow,
    }

    let mut a_stack = [0_i128; FAST_MAX_ELEMS];
    let mut a_heap = Vec::new();
    let a_cols: &mut [i128] = if total <= FAST_MAX_ELEMS {
        a_stack.get_mut(..total).unwrap_or(&mut [])
    } else {
        a_heap.resize(total, 0_i128);
        a_heap.as_mut_slice()
    };
    for k in 0..m {
        let Some(src) = rows_flat.get(k * n..(k + 1) * n) else {
            return FastReduce::Done(None);
        };
        let Some(dst) = a_cols.get_mut(k * n..(k + 1) * n) else {
            return FastReduce::Done(None);
        };
        match scaled_column_i128(src, false, max_entry_bits, dst) {
            Some(true) => {}
            Some(false) => return FastReduce::Done(None),
            None => return FastReduce::Overflow,
        }
    }
    for j in 0..n {
        if rhs[j] < 0 {
            let Some(nr) = rhs[j].checked_neg() else {
                return FastReduce::Overflow;
            };
            rhs[j] = nr;
            for k in 0..m {
                let Some(nv) = a_cols[k * n + j].checked_neg() else {
                    return FastReduce::Overflow;
                };
                a_cols[k * n + j] = nv;
            }
        }
    }

    let width = n + 1;
    let mut mr = [0_i128; FAST_MAX_N * (FAST_MAX_N + 1)];
    for i in 0..n {
        mr[i * width + i] = 1;
        mr[i * width + n] = rhs[i];
    }

    let mut basis = [0_usize; FAST_MAX_N];
    let mut basis_mask = 0_u128;
    for (i, slot) in basis.iter_mut().take(n).enumerate() {
        let b = m + i;
        *slot = b;
        if b < 128 {
            basis_mask |= 1_u128 << b;
        }
    }
    let mut artificial_count = n;
    let mut d = 1_i128;

    let max_pivots = MAX_PIVOTS_PER_COLUMN.saturating_mul(m + n).saturating_mul(n);
    let mut pi = [0_i128; FAST_MAX_N];
    let mut u = [0_i128; FAST_MAX_N];
    let mut converged = false;

    for _ in 0..max_pivots {
        if artificial_count == 0 {
            converged = true;
            break;
        }
        for slot in pi.iter_mut().take(n) {
            *slot = 0;
        }
        for (i, &bi) in basis.iter().take(n).enumerate() {
            if bi < m {
                continue;
            }
            for j in 0..n {
                let Some(s) = pi[j].checked_add(mr[i * width + j]) else {
                    return FastReduce::Overflow;
                };
                pi[j] = s;
            }
        }

        let d_sgn = i128_sign(d);
        let pi_slice = pi.get(..n).unwrap_or(&[]);
        let basis_slice = basis.get(..n).unwrap_or(&[]);
        let mut enter: Option<usize> = None;
        for k in 0..m {
            if basis_contains(basis_slice, basis_mask, k) {
                continue;
            }
            let Some(col) = a_cols.get(k * n..(k + 1) * n) else {
                return FastReduce::Overflow;
            };
            let Some(dot) = dot_i128(pi_slice, col) else {
                return FastReduce::Overflow;
            };
            if actual_sign(i128_sign(dot), d_sgn) == Ordering::Greater {
                enter = Some(k);
                break;
            }
        }
        if enter.is_none() {
            for (j, &pj) in pi_slice.iter().enumerate() {
                let k = m + j;
                if basis_contains(basis_slice, basis_mask, k) {
                    continue;
                }
                let Some(rc) = d.checked_sub(pj) else {
                    return FastReduce::Overflow;
                };
                if actual_sign(i128_sign(rc), d_sgn) == Ordering::Less {
                    enter = Some(k);
                    break;
                }
            }
        }
        let Some(s) = enter else {
            converged = true;
            break;
        };

        if s < m {
            let Some(col) = a_cols.get(s * n..(s + 1) * n) else {
                return FastReduce::Overflow;
            };
            for (i, ui) in u.iter_mut().enumerate().take(n) {
                let Some(row) = mr.get(i * width..i * width + n) else {
                    return FastReduce::Overflow;
                };
                let Some(val) = dot_i128(row, col) else {
                    return FastReduce::Overflow;
                };
                *ui = val;
            }
        } else {
            let j = s - m;
            for (i, ui) in u.iter_mut().enumerate().take(n) {
                *ui = mr[i * width + j];
            }
        }

        let mut best: Option<usize> = None;
        for i in 0..n {
            let ais = u[i];
            if actual_sign(i128_sign(ais), d_sgn) != Ordering::Greater {
                continue;
            }
            best = match best {
                None => Some(i),
                Some(b) => {
                    let ri = mr[i * width + n];
                    let rb = mr[b * width + n];
                    let abs_ = u[b];
                    let ord = if ri == 0 && rb == 0 {
                        Ordering::Equal
                    } else {
                        let (Some(lhs), Some(rhs_p)) = (ri.checked_mul(abs_), rb.checked_mul(ais)) else {
                            return FastReduce::Overflow;
                        };
                        let mut o = lhs.cmp(&rhs_p);
                        if ais != 0 && abs_ != 0 && ((ais < 0) != (abs_ < 0)) {
                            o = o.reverse();
                        }
                        o
                    };
                    match ord {
                        Ordering::Less => Some(i),
                        Ordering::Greater => Some(b),
                        Ordering::Equal => {
                            if basis[i] < basis[b] {
                                Some(i)
                            } else {
                                Some(b)
                            }
                        }
                    }
                }
            };
        }
        let Some(r) = best else {
            return FastReduce::Done(None);
        };
        if bareiss_pivot_i128(&mut mr, n, &u, &mut d, r).is_none() {
            return FastReduce::Overflow;
        }
        let old = basis[r];
        if old < 128 {
            basis_mask &= !(1_u128 << old);
        }
        if s < 128 {
            basis_mask |= 1_u128 << s;
        }
        if old >= m && s < m {
            artificial_count -= 1;
        } else if old < m && s >= m {
            artificial_count += 1;
        }
        basis[r] = s;
    }

    if !converged {
        return FastReduce::Done(None);
    }
    if artificial_count > 0 {
        let mut obj = 0_i128;
        for (i, &bi) in basis.iter().take(n).enumerate() {
            if bi >= m {
                let Some(next) = obj.checked_sub(mr[i * width + n]) else {
                    return FastReduce::Overflow;
                };
                obj = next;
            }
        }
        if obj != 0 {
            return FastReduce::Done(None);
        }
        for r in 0..n {
            if basis[r] < m {
                continue;
            }
            let Some(row_m) = mr.get(r * width..r * width + n) else {
                return FastReduce::Overflow;
            };
            let basis_slice = basis.get(..n).unwrap_or(&[]);
            let mut enter: Option<usize> = None;
            for k in 0..m {
                if basis_contains(basis_slice, basis_mask, k) {
                    continue;
                }
                let Some(col) = a_cols.get(k * n..(k + 1) * n) else {
                    return FastReduce::Overflow;
                };
                let Some(val) = dot_i128(row_m, col) else {
                    return FastReduce::Overflow;
                };
                if val != 0 {
                    enter = Some(k);
                    break;
                }
            }
            let Some(s) = enter else {
                return FastReduce::Done(None);
            };
            let Some(col) = a_cols.get(s * n..(s + 1) * n) else {
                return FastReduce::Overflow;
            };
            for (i, ui) in u.iter_mut().enumerate().take(n) {
                let Some(row) = mr.get(i * width..i * width + n) else {
                    return FastReduce::Overflow;
                };
                let Some(val) = dot_i128(row, col) else {
                    return FastReduce::Overflow;
                };
                *ui = val;
            }
            if bareiss_pivot_i128(&mut mr, n, &u, &mut d, r).is_none() {
                return FastReduce::Overflow;
            }
            let old = basis[r];
            if old < 128 {
                basis_mask &= !(1_u128 << old);
            }
            if s < 128 {
                basis_mask |= 1_u128 << s;
            }
            basis[r] = s;
        }
    }
    let mut out = basis.get(..n).unwrap_or(&[]).to_vec();
    out.sort_unstable();
    if out.iter().any(|&k| k >= m) {
        return FastReduce::Done(None);
    }
    FastReduce::Done(Some(out))
}

/// The basis of the module docs on a flat row-major `m x n` matrix `rows_flat`, returning
/// positions into `0..m` ascending. Exact Revised Bareiss Phase-1 Simplex: uses a zero-alloc
/// checked `i128` path for small-bitwidth inputs and unbounded 6-limb-inline `Int` Revised
/// Bareiss otherwise, reproducing the full Bland-order Bareiss tableau pivot-for-pivot.
pub(crate) fn reduce_flat(rows_flat: &[f64], m: usize, q: &[f64]) -> Option<Vec<usize>> {
    let n = q.len();
    if n == 0 || m < n || rows_flat.len() != m.checked_mul(n)? {
        return None;
    }
    if let FastReduce::Done(res) = try_reduce_i128(rows_flat, m, q) {
        return res;
    }
    reduce_flat_bigint(rows_flat, m, q)
}

/// Arbitrary-precision `Int` Revised Bareiss Phase-1 Simplex (unbounded fallback when `i128`
/// overflows or `n > FAST_MAX_N`).
fn reduce_flat_bigint(rows_flat: &[f64], m: usize, q: &[f64]) -> Option<Vec<usize>> {
    let n = q.len();
    if n == 0 || m < n || rows_flat.len() != m.checked_mul(n)? {
        return None;
    }
    // Right-hand side `-q` scaled to exact integers.
    let mut rhs = Vec::with_capacity(n);
    scaled_column_into(q, true, &mut rhs)?;
    // Structural columns `0..m`, flat (`a_cols[k * n .. (k + 1) * n]`), each scaled by its own
    // positive power of two to exact integers.
    let mut a_cols = Vec::with_capacity(m.checked_mul(n)?);
    for k in 0..m {
        scaled_column_into(rows_flat.get(k * n..(k + 1) * n)?, false, &mut a_cols)?;
    }
    // Flip rows with a negative right-hand side so the all-artificial start is primal feasible.
    for j in 0..n {
        if rhs.get(j)?.sign() == Ordering::Less {
            rhs.get_mut(j)?.negate_in_place();
            for k in 0..m {
                a_cols.get_mut(k * n + j)?.negate_in_place();
            }
        }
    }

    // Revised tableau `[M | rhs_bar]` of shape `n x (n + 1)`, initialized to `[I_n | rhs]`.
    let width = n + 1;
    let mut mr: Vec<Int> = Vec::with_capacity(n.checked_mul(width)?);
    for i in 0..n {
        for j in 0..n {
            mr.push(if i == j { Int::from_parts(false, 1, 0) } else { Int::zero() });
        }
        mr.push(rhs.get(i)?.clone());
    }

    let mut basis: Vec<usize> = (m..m + n).collect();
    let mut basis_mask = 0_u128;
    for &b in &basis {
        if b < 128 {
            basis_mask |= 1_u128 << b;
        }
    }
    let mut artificial_count = n;
    let mut d = Int::from_parts(false, 1, 0);

    let max_pivots = MAX_PIVOTS_PER_COLUMN.saturating_mul(m + n).saturating_mul(n);
    let mut pi: Vec<Int> = (0..n).map(|_| Int::zero()).collect();
    let mut u: Vec<Int> = (0..n).map(|_| Int::zero()).collect();
    let mut converged = false;

    for _ in 0..max_pivots {
        if artificial_count == 0 {
            converged = true;
            break;
        }
        // Dual multipliers `pi[j] = sum_{i: basis[i] >= m} M[i, j]`.
        for slot in &mut pi {
            slot.set_zero();
        }
        for (i, &bi) in basis.iter().enumerate() {
            if bi < m {
                continue;
            }
            let row = mr.get(i * width..i * width + n)?;
            for (pj, entry) in pi.iter_mut().zip(row) {
                if !entry.is_zero() {
                    *pj = add_signed(pj.neg, pj.mag.as_slice(), entry.neg, entry.mag.as_slice());
                }
            }
        }

        // Bland pricing: lowest column `k in 0..m+n` with negative reduced cost `T[n, k] / d < 0`.
        // Structural `k < m`: `T[n, k] = -dot(pi, A_k)` -> `< 0` iff `actual(dot, d) == Greater`.
        // Artificial `k = m + j`: `T[n, k] = d - pi[j]`.
        let d_sgn = d.sign();
        let mut enter: Option<usize> = None;
        for k in 0..m {
            if basis_contains(&basis, basis_mask, k) {
                continue;
            }
            let sgn = dot_int_sign(&pi, a_cols.get(k * n..(k + 1) * n)?);
            if actual_sign(sgn, d_sgn) == Ordering::Greater {
                enter = Some(k);
                break;
            }
        }
        if enter.is_none() {
            for (j, pj) in pi.iter().enumerate() {
                let k = m + j;
                if basis_contains(&basis, basis_mask, k) {
                    continue;
                }
                let rc = d.minus(pj);
                if actual_sign(rc.sign(), d_sgn) == Ordering::Less {
                    enter = Some(k);
                    break;
                }
            }
        }
        let Some(s) = enter else {
            converged = true;
            break;
        };

        // Compute entering column `u = M * A_s` (or `M[:, s - m]` if artificial).
        if s < m {
            let col = a_cols.get(s * n..(s + 1) * n)?;
            for (i, ui) in u.iter_mut().enumerate() {
                *ui = dot_int(mr.get(i * width..i * width + n)?, col);
            }
        } else {
            let j = s - m;
            for (i, ui) in u.iter_mut().enumerate() {
                *ui = mr.get(i * width + j)?.clone();
            }
        }

        // Ratio test over rows with `u[i] / d > 0`; ties to the lowest basic index.
        let mut best: Option<usize> = None;
        for i in 0..n {
            let ais = u.get(i)?;
            if actual_sign(ais.sign(), d_sgn) != Ordering::Greater {
                continue;
            }
            best = match best {
                None => Some(i),
                Some(b) => {
                    let ri = mr.get(i * width + n)?;
                    let rb = mr.get(b * width + n)?;
                    let abs_ = u.get(b)?;
                    let ord = if ri.is_zero() && rb.is_zero() {
                        Ordering::Equal
                    } else {
                        let mut o = cmp_products(ri, abs_, rb, ais);
                        if !ais.is_zero() && !abs_.is_zero() && (ais.neg != abs_.neg) {
                            o = o.reverse();
                        }
                        o
                    };
                    match ord {
                        Ordering::Less => Some(i),
                        Ordering::Greater => Some(b),
                        Ordering::Equal => {
                            if basis.get(i)? < basis.get(b)? {
                                Some(i)
                            } else {
                                Some(b)
                            }
                        }
                    }
                }
            };
        }
        let r = best?;
        bareiss_pivot_revised(&mut mr, n, &u, &mut d, r)?;
        let old = *basis.get(r)?;
        if old < 128 {
            basis_mask &= !(1_u128 << old);
        }
        if s < 128 {
            basis_mask |= 1_u128 << s;
        }
        if old >= m && s < m {
            artificial_count -= 1;
        } else if old < m && s >= m {
            artificial_count += 1;
        }
        *basis.get_mut(r)? = s;
    }

    if !converged {
        return None;
    }
    if artificial_count > 0 {
        // Feasible only if the phase-1 objective `-sum_{i: basis[i] >= m} rhs_bar[i]` is 0.
        let mut obj = Int::zero();
        for (i, &bi) in basis.iter().enumerate() {
            if bi >= m {
                let entry = mr.get(i * width + n)?;
                if !entry.is_zero() {
                    obj = obj.minus(entry);
                }
            }
        }
        if obj.sign() != Ordering::Equal {
            return None;
        }
        // Drive the remaining (zero-level) artificials out: lowest structural column with a
        // nonzero entry `M[r, :] * A_k` in row `r`; none means the pool rows do not span R^n.
        for r in 0..n {
            if *basis.get(r)? < m {
                continue;
            }
            let row_m = mr.get(r * width..r * width + n)?;
            let mut enter: Option<usize> = None;
            for k in 0..m {
                if basis_contains(&basis, basis_mask, k) {
                    continue;
                }
                if dot_int_sign(row_m, a_cols.get(k * n..(k + 1) * n)?) != Ordering::Equal {
                    enter = Some(k);
                    break;
                }
            }
            let s = enter?;
            let col = a_cols.get(s * n..(s + 1) * n)?;
            for (i, ui) in u.iter_mut().enumerate() {
                *ui = dot_int(mr.get(i * width..i * width + n)?, col);
            }
            bareiss_pivot_revised(&mut mr, n, &u, &mut d, r)?;
            let old = *basis.get(r)?;
            if old < 128 {
                basis_mask &= !(1_u128 << old);
            }
            if s < 128 {
                basis_mask |= 1_u128 << s;
            }
            *basis.get_mut(r)? = s;
        }
    }
    basis.sort_unstable();
    if basis.iter().any(|&k| k >= m) {
        return None;
    }
    Some(basis)
}

/// The basis of the module docs: positions into `rows` (pool order), ascending. `rows[k]` is
/// row `k` of `A` restricted to the `n` columns, `q` the objective (length `n`).
#[cfg(test)]
pub(crate) fn reduce(rows: &[Vec<f64>], q: &[f64]) -> Option<Vec<usize>> {
    let n = q.len();
    let m = rows.len();
    if n == 0 || m < n || rows.iter().any(|r| r.len() != n) {
        return None;
    }
    let mut flat = Vec::with_capacity(m.checked_mul(n)?);
    for r in rows {
        flat.extend_from_slice(r);
    }
    reduce_flat(&flat, m, q)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn int(v: i64) -> Int {
        Int::from_parts(v < 0, v.unsigned_abs(), 0)
    }

    #[test]
    fn integer_arithmetic() {
        let a = Int::from_parts(false, u64::MAX, 70);
        let b = Int::from_parts(true, 12345, 3);
        let p = a.times(&b);
        assert_eq!(p.div_exact(&b), Some(a.clone()));
        assert_eq!(p.div_exact(&a), Some(b.clone()));
        assert_eq!(a.plus(&b).minus(&b), a);
        assert_eq!(int(7).div_exact(&int(2)), None);
        assert_eq!(int(-12).div_exact(&int(4)), Some(int(-3)));
        assert_eq!(int(0).div_exact(&int(0)), None);
        assert_eq!(int(-3).compare(&int(2)), Ordering::Less);
        assert_eq!(int(5).minus(&int(5)), Int::zero());
        // Multi-limb divisor across 1..8 inline limbs, 9..16 stack div limbs, and >16 heap limbs.
        let mut x = Int::from_parts(false, 0xdead_beef_1234_5678, 0);
        for k in 1..40_u64 {
            let y = Int::from_parts(k % 3 == 0, k.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1, (k * 7) as u32);
            let z = x.times(&y);
            assert_eq!(z.div_exact(&y), Some(x.clone()), "{k}");
            assert_eq!(z.plus(&int(1)).div_exact(&y), None, "{k}");
            x = z.plus(&int(k as i64));
        }
    }

    #[test]
    fn cmp_products_matches_times_compare_across_all_paths() {
        let vals = [
            Int::zero(),
            int(1),
            int(-1),
            Int::from_parts(false, u64::MAX, 0),
            Int::from_parts(true, u64::MAX, 0),
            Int::from_parts(false, 0xdead_beef_1234_5678, 192),
            Int::from_parts(true, 0xdead_beef_1234_5679, 192),
            Int::from_parts(false, 0x1234_5678_9abc_def1, 448),
            Int::from_parts(true, 0x1234_5678_9abc_def1, 448),
        ];
        for a in &vals {
            for b in &vals {
                for c in &vals {
                    for d in &vals {
                        assert_eq!(cmp_products(a, b, c, d), a.times(b).compare(&c.times(d)));
                    }
                }
            }
        }
    }

    #[test]
    fn exact_division_limb_boundaries_and_max_borrow() {
        // Exercise 1-limb, 2-limb, 3..8-limb stack, 9..16-limb stack, and >16-limb (>1024-bit)
        // heap spill, plus power-of-two divisors and the maximal borrow=2^64 boundary.
        let all_ones = |limbs: usize, neg: bool| -> Int {
            let mag = Mag::from_vec(vec![u64::MAX; limbs]);
            Int::norm(neg, mag)
        };
        for &d_limbs in &[1_usize, 2, 3, 5, 8, 9, 12] {
            for &q_limbs in &[1_usize, 2, 4, 8, 10] {
                let d = all_ones(d_limbs, d_limbs % 2 == 1);
                let q = all_ones(q_limbs, q_limbs % 2 == 0);
                let prod = d.times(&q);
                assert_eq!(prod.div_exact(&d), Some(q.clone()), "d={d_limbs} q={q_limbs}");
                assert_eq!(prod.div_exact(&q), Some(d.clone()), "rev d={d_limbs} q={q_limbs}");
                assert_eq!(prod.plus(&int(1)).div_exact(&d), None, "+1 d={d_limbs} q={q_limbs}");
                assert_eq!(prod.minus(&int(1)).div_exact(&d), None, "-1 d={d_limbs} q={q_limbs}");
                // Shift by powers of 2 to exercise trailing-zero stripping on both sides.
                let pow2 = Int::from_parts(false, 1, 73);
                let prod_s = prod.times(&pow2);
                let d_s = d.times(&pow2);
                assert_eq!(prod_s.div_exact(&d_s), Some(q.clone()), "sh d={d_limbs} q={q_limbs}");
                assert_eq!(prod_s.div_exact(&pow2), Some(prod.clone()), "pow2 d={d_limbs} q={q_limbs}");
                assert_eq!(prod.div_exact(&pow2), None, "not_pow2 d={d_limbs} q={q_limbs}");
            }
        }
        // Zero dividend with non-zero divisor is zero; smaller dividend fails.
        let big = all_ones(10, false);
        assert_eq!(Int::zero().div_exact(&big), Some(Int::zero()));
        assert_eq!(all_ones(9, false).div_exact(&big), None);
        // Verify addition carry right at INLINE_LIMBS = 8 spills cleanly to Big and subtracts back.
        let eight_ones = all_ones(INLINE_LIMBS, false);
        let spilled = eight_ones.plus(&int(1));
        assert!(matches!(spilled.mag, Mag::Big(_)));
        assert_eq!(spilled.minus(&int(1)), eight_ones);
        assert!(matches!(spilled.minus(&int(1)).mag, Mag::Small { .. }));
    }

    #[test]
    fn scaled_columns_are_exact() {
        let c = scaled_column(&[0.5, -3.0, 0.0]).unwrap();
        assert_eq!(c, vec![int(1), int(-6), int(0)]);
        assert!(scaled_column(&[f64::NAN]).is_none());
    }

    /// A planar Carathéodory example: -q = (0, 1) from four rows; the lowest feasible pair in
    /// Bland order.
    #[test]
    fn reduces_to_a_nonnegative_basis() {
        let rows = vec![vec![1.0, 1.0], vec![-1.0, 1.0], vec![0.0, 1.0], vec![2.0, 1.0]];
        let q = [0.0, -1.0];
        let b = reduce(&rows, &q).unwrap();
        assert_eq!(b.len(), 2);
        // Check y >= 0 for the chosen pair by Cramer's rule.
        let (r0, r1) = (&rows[b[0]], &rows[b[1]]);
        let det = r0[0] * r1[1] - r1[0] * r0[1];
        let y0 = (-q[0] * r1[1] - r1[0] * -q[1]) / det;
        let y1 = (r0[0] * -q[1] - (-q[0]) * r0[1]) / det;
        assert!(det != 0.0 && y0 >= 0.0 && y1 >= 0.0, "{b:?}");
        // No nonnegative combination: -q outside the cone of the rows.
        assert_eq!(reduce(&[vec![1.0, 0.0], vec![0.0, 1.0]], &[1.0, 1.0]), None);
        // Rows that do not span R^2.
        assert_eq!(reduce(&[vec![1.0, 0.0], vec![2.0, 0.0]], &[-1.0, 0.0]), None);
    }

    /// Naive full-tableau Bareiss Phase-1 Bland oracle for parity verification.
    fn reduce_naive_tableau(rows: &[Vec<f64>], q: &[f64]) -> Option<Vec<usize>> {
        let n = q.len();
        let m = rows.len();
        if n == 0 || m < n || rows.iter().any(|r| r.len() != n) {
            return None;
        }
        let mut cols = Vec::with_capacity(m);
        for r in rows {
            cols.push(scaled_column(r)?);
        }
        let rhs_neg: Vec<f64> = q.iter().map(|v| -v).collect();
        let rhs = scaled_column(&rhs_neg)?;
        let width = m + n + 1;
        let mut t: Vec<Vec<Int>> = Vec::with_capacity(n + 1);
        for j in 0..n {
            let flip = rhs[j].sign() == Ordering::Less;
            let mut row = Vec::with_capacity(width);
            for c in &cols {
                let mut v = c[j].clone();
                if flip {
                    v.negate_in_place();
                }
                row.push(v);
            }
            for a in 0..n {
                row.push(if a == j { Int::from_parts(false, 1, 0) } else { Int::zero() });
            }
            let mut rv = rhs[j].clone();
            if flip {
                rv.negate_in_place();
            }
            row.push(rv);
            t.push(row);
        }
        let mut cost = vec![Int::zero(); width];
        for (k, slot) in cost.iter_mut().enumerate() {
            if (m..m + n).contains(&k) {
                continue;
            }
            let mut acc = Int::zero();
            for row_i in t.iter().take(n) {
                acc = acc.minus(&row_i[k]);
            }
            *slot = acc;
        }
        t.push(cost);
        let mut basis: Vec<usize> = (m..m + n).collect();
        let mut d = Int::from_parts(false, 1, 0);
        let pivot = |t: &mut Vec<Vec<Int>>, d: &mut Int, r: usize, s: usize| -> Option<()> {
            let prs = t[r][s].clone();
            for i in 0..t.len() {
                if i == r {
                    continue;
                }
                let ais = t[i][s].clone();
                for k in 0..width {
                    if k == s {
                        t[i][k] = Int::zero();
                    } else {
                        let num = prs.times(&t[i][k]).minus(&ais.times(&t[r][k]));
                        t[i][k] = num.div_exact(d)?;
                    }
                }
            }
            *d = prs;
            Some(())
        };
        let max_pivots = MAX_PIVOTS_PER_COLUMN.saturating_mul(m + n).saturating_mul(n);
        let mut converged = false;
        for _ in 0..max_pivots {
            let d_sgn = d.sign();
            let Some(s) = (0..m + n).find(|&k| actual_sign(t[n][k].sign(), d_sgn) == Ordering::Less) else {
                converged = true;
                break;
            };
            let mut best: Option<usize> = None;
            for i in 0..n {
                if actual_sign(t[i][s].sign(), d_sgn) != Ordering::Greater {
                    continue;
                }
                best = match best {
                    None => Some(i),
                    Some(b) => {
                        let mut o = t[i][width - 1].times(&t[b][s]).compare(&t[b][width - 1].times(&t[i][s]));
                        if !t[i][s].is_zero() && !t[b][s].is_zero() && (t[i][s].neg != t[b][s].neg) {
                            o = o.reverse();
                        }
                        match o {
                            Ordering::Less => Some(i),
                            Ordering::Greater => Some(b),
                            Ordering::Equal => {
                                if basis[i] < basis[b] {
                                    Some(i)
                                } else {
                                    Some(b)
                                }
                            }
                        }
                    }
                };
            }
            let r = best?;
            pivot(&mut t, &mut d, r, s)?;
            basis[r] = s;
        }
        if !converged || t[n][width - 1].sign() != Ordering::Equal {
            return None;
        }
        for r in 0..n {
            if basis[r] < m {
                continue;
            }
            let s = (0..m).find(|&k| !basis.contains(&k) && t[r][k].sign() != Ordering::Equal)?;
            pivot(&mut t, &mut d, r, s)?;
            basis[r] = s;
        }
        basis.sort_unstable();
        if basis.iter().any(|&k| k >= m) {
            return None;
        }
        Some(basis)
    }

    #[test]
    fn revised_bareiss_matches_full_tableau_across_i128_inline6_and_heap_paths() {
        // 1. Small-dyadic pool (exercises try_reduce_i128 fast path + zero-level artificial cleanup).
        let small_rows = vec![
            vec![1.0, 0.5, -1.0],
            vec![-1.0, 0.5, -1.0],
            vec![0.0, -1.0, -1.0],
            vec![0.5, -0.5, -1.0],
            vec![-0.5, -0.5, -1.0],
            vec![0.25, 0.25, -1.0],
        ];
        let small_q = [0.0, 0.0, 1.0];
        let flat_small: Vec<f64> = small_rows.iter().flatten().copied().collect();
        assert!(matches!(try_reduce_i128(&flat_small, small_rows.len(), &small_q), FastReduce::Done(Some(_))));
        assert_eq!(reduce(&small_rows, &small_q), reduce_naive_tableau(&small_rows, &small_q));
        assert_eq!(
            reduce_flat_bigint(&flat_small, small_rows.len(), &small_q),
            reduce_naive_tableau(&small_rows, &small_q)
        );

        // 2. Datum-A-style 53-bit rotated pool with wide-exponent q (|q0| ~ 2^-80, q2 = 1):
        //    exercises INLINE_LIMBS = 6 + MID_STACK_LIMBS = 13 + 1..4-limb exact divisions.
        let mut s = 0x9e37_79b9_7f4a_7c15_u64;
        let mut draw = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            ((s >> 11) as f64 / (1_u64 << 53) as f64) * 2.0 - 1.0
        };
        let mut rot_rows = Vec::new();
        for i in 0..12 {
            let u = draw();
            let v = draw();
            if i % 2 == 0 {
                rot_rows.push(vec![-u, -v, -1.0, 0.0]);
            } else {
                rot_rows.push(vec![u, v, 0.0, 1.0]);
            }
        }
        let rot_q = [1.234567890123456e-24, -9.876543210987654e-25, 1.0, -1.0];
        let flat_rot: Vec<f64> = rot_rows.iter().flatten().copied().collect();
        assert!(matches!(try_reduce_i128(&flat_rot, rot_rows.len(), &rot_q), FastReduce::Overflow));
        assert_eq!(reduce(&rot_rows, &rot_q), reduce_naive_tableau(&rot_rows, &rot_q));

        // 3. Extreme exponent spread (> 450 bits -> forces Mag::Big heap spill beyond INLINE_LIMBS=6).
        let huge_rows =
            vec![vec![1.0, 1e-140, -1.0], vec![-1.0, 1e-140, -1.0], vec![0.0, -1.0, -1.0], vec![0.5, 0.5, -1.0]];
        let huge_q = [1e-145, -1e-142, 1.0];
        assert_eq!(reduce(&huge_rows, &huge_q), reduce_naive_tableau(&huge_rows, &huge_q));

        // 4. Infeasible and rank-deficient pools match on both i128 and bigint paths.
        let inf_rows = vec![vec![1.0, 0.0], vec![0.0, 1.0], vec![1.0, 1.0]];
        let inf_q = [1.0, 1.0];
        assert_eq!(reduce(&inf_rows, &inf_q), None);
        assert_eq!(reduce_naive_tableau(&inf_rows, &inf_q), None);

        let dep_rows = vec![vec![1.0, 2.0, 3.0], vec![2.0, 4.0, 6.0], vec![3.0, 6.0, 9.0]];
        let dep_q = [-1.0, -2.0, -3.0];
        assert_eq!(reduce(&dep_rows, &dep_q), None);
        assert_eq!(reduce_naive_tableau(&dep_rows, &dep_q), None);
    }

    #[test]
    fn streaming_one_limb_exact_div_boundaries() {
        for &d0 in &[3_u64, 5, 0xffff_ffff_ffff_ffff_u64, 0x9e37_79b9_7f4a_7c15_u64] {
            let d = Int::from_parts(false, d0, 0);
            let prep = PreparedDivisor::new(&d).unwrap();
            for limbs in 3..=10_usize {
                let q = Int::norm(
                    false,
                    Mag::from_vec((0..limbs).map(|i| 0xabcd_0001_u64.wrapping_mul((i + 1) as u64)).collect()),
                );
                let prod = q.times(&d);
                assert_eq!(prep.div_exact(&prod), Some(q.clone()), "d0={d0} limbs={limbs}");
                assert_eq!(prep.div_exact(&prod.plus(&int(1))), None, "+1 d0={d0} limbs={limbs}");
                assert_eq!(prep.div_exact(&prod.minus(&int(1))), None, "-1 d0={d0} limbs={limbs}");
            }
            // Dividend strictly smaller than d0 must fail closed.
            assert_eq!(prep.div_exact(&Int::from_parts(false, d0 - 1, 0)), None);
        }
    }
}
