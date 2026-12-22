//! Exact dyadic numbers (`KRN.NUM.PRED.EXPAN`): `(-1)^neg * m * 2^exp` with an integer `m` in 32-bit
//! limbs. Every finite `f64` is one, and sums, differences and products of them are exact at every
//! scale. The predicates come here when a coordinate is so large or so small that floating-point
//! expansions could overflow or underflow, and for what no filter decides.

use core::cmp::Ordering;

use super::Sign;
use crate::NumError;

const OP: &str = "pred.dyadic";

/// `(-1)^neg * sum_k limbs[k] 2^(32 k) * 2^exp`, without zero limbs at the end; 0 is
/// `(false, [], 0)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dyadic {
    neg: bool,
    limbs: Vec<u32>,
    exp: i32,
}

fn alloc(n: usize) -> Result<Vec<u32>, NumError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| NumError::Domain { op: OP, detail: "allocation_failed" })?;
    Ok(v)
}

/// `limbs * 2^by`.
fn shifted(limbs: &[u32], by: u32) -> Result<Vec<u32>, NumError> {
    let (whole, bits) = ((by / 32) as usize, by % 32);
    let mut out = alloc(limbs.len() + whole + 1)?;
    out.resize(whole, 0);
    let mut carry = 0u64;
    for l in limbs {
        let x = (u64::from(*l) << bits) | carry;
        out.push(x as u32);
        carry = x >> 32;
    }
    out.push(carry as u32);
    Ok(out)
}

fn trim(limbs: &mut Vec<u32>) {
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
}

fn compare(a: &[u32], b: &[u32]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

/// `a + b`.
fn plus(a: &[u32], b: &[u32]) -> Result<Vec<u32>, NumError> {
    let n = if a.len() > b.len() { a.len() } else { b.len() };
    let mut out = alloc(n + 1)?;
    let mut carry = 0u64;
    for k in 0..n {
        let at = |v: &[u32]| u64::from(v.get(k).copied().unwrap_or(0));
        let x = at(a) + at(b) + carry;
        out.push(x as u32);
        carry = x >> 32;
    }
    out.push(carry as u32);
    trim(&mut out);
    Ok(out)
}

/// `a - b` for `a >= b`.
fn minus(a: &[u32], b: &[u32]) -> Result<Vec<u32>, NumError> {
    let mut out = alloc(a.len())?;
    let mut borrow = 0i64;
    for (k, x) in a.iter().enumerate() {
        let x = i64::from(*x) - i64::from(b.get(k).copied().unwrap_or(0)) + borrow;
        // The low 32 bits in two's complement, and -1 when it went below 0.
        out.push(x as u32);
        borrow = x >> 32;
    }
    trim(&mut out);
    Ok(out)
}

impl Dyadic {
    fn new(neg: bool, mut limbs: Vec<u32>, exp: i32) -> Dyadic {
        trim(&mut limbs);
        if limbs.is_empty() {
            Dyadic { neg: false, limbs, exp: 0 }
        } else {
            Dyadic { neg, limbs, exp }
        }
    }

    /// The value of a finite `x`.
    pub(crate) fn from_f64(x: f64) -> Result<Dyadic, NumError> {
        let bits = x.to_bits();
        let (frac, biased) = (bits & ((1 << 52) - 1), (bits >> 52 & 0x7ff) as i32);
        if biased == 0x7ff {
            crate::check_finite(OP, x)?;
        }
        let (m, exp) = if biased == 0 { (frac, -1074) } else { (frac | 1 << 52, biased - 1075) };
        let mut limbs = alloc(2)?;
        limbs.push(m as u32);
        limbs.push((m >> 32) as u32);
        Ok(Dyadic::new(bits >> 63 == 1, limbs, exp))
    }

    pub(crate) fn negated(mut self) -> Dyadic {
        self.neg = !self.neg && !self.limbs.is_empty();
        self
    }

    pub(crate) fn add(&self, other: &Dyadic) -> Result<Dyadic, NumError> {
        // The exponent of 0 says nothing.
        if self.limbs.is_empty() || other.limbs.is_empty() {
            return Ok(if self.limbs.is_empty() { other.clone() } else { self.clone() });
        }
        let exp = if self.exp < other.exp { self.exp } else { other.exp };
        let a = shifted(&self.limbs, self.exp.abs_diff(exp))?;
        let b = shifted(&other.limbs, other.exp.abs_diff(exp))?;
        let (a, b) = (Dyadic::new(self.neg, a, exp), Dyadic::new(other.neg, b, exp));
        if a.neg == b.neg {
            return Ok(Dyadic::new(a.neg, plus(&a.limbs, &b.limbs)?, exp));
        }
        Ok(match compare(&a.limbs, &b.limbs) {
            Ordering::Less => Dyadic::new(b.neg, minus(&b.limbs, &a.limbs)?, exp),
            _ => Dyadic::new(a.neg, minus(&a.limbs, &b.limbs)?, exp),
        })
    }

    pub(crate) fn sub(&self, other: &Dyadic) -> Result<Dyadic, NumError> {
        self.add(&other.clone().negated())
    }

    pub(crate) fn mul(&self, other: &Dyadic) -> Result<Dyadic, NumError> {
        let n = self.limbs.len() + other.limbs.len();
        let mut out = alloc(n)?;
        out.resize(n, 0u32);
        for (i, a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            // The row of `a`, and its carry into the limb after it, which is still 0.
            for (o, b) in out.iter_mut().skip(i).zip(other.limbs.iter().map(|b| u64::from(*b)).chain([0])) {
                let x = u64::from(*a) * b + u64::from(*o) + carry;
                *o = x as u32;
                carry = x >> 32;
            }
        }
        Ok(Dyadic::new(self.neg != other.neg, out, self.exp + other.exp))
    }

    pub(crate) fn sign(&self) -> Sign {
        match (self.limbs.is_empty(), self.neg) {
            (true, _) => Sign::Zero,
            (_, true) => Sign::Neg,
            _ => Sign::Pos,
        }
    }

    /// The nearest `f64`, ties to even, but the smallest subnormal instead of 0 for a number that is
    /// not 0.
    ///
    /// # Errors
    ///
    /// `Infinite` with `op` when it is beyond `f64::MAX`.
    pub(crate) fn to_f64_preserving_sign(&self, op: &'static str) -> Result<f64, NumError> {
        let Some(top) = self.limbs.last() else { return Ok(0.0) };
        let len = 32 * self.limbs.len() as i64 - i64::from(top.leading_zeros());
        // The weight of the last bit that is kept: 53 bits, fewer for a subnormal number.
        let first = i64::from(self.exp) + len;
        let last = if first - 53 > -1074 { first - 53 } else { -1074 };
        let drop = last - i64::from(self.exp);
        let bit = |k: i64| -> bool {
            let limb = usize::try_from(k.div_euclid(32)).ok().and_then(|i| self.limbs.get(i));
            limb.is_some_and(|l| l >> k.rem_euclid(32) & 1 == 1)
        };
        let mut m = (0..54).rev().fold(0u64, |m, k| m << 1 | u64::from(bit(drop + k)));
        let below = (0..if drop > 1 { drop - 1 } else { 0 }).any(bit);
        if bit(drop - 1) && (below || m & 1 == 1) {
            m += 1;
        }
        if m == 0 {
            m = 1;
        }
        // `m` has at most 53 bits, or is 2^53. In units of 2^last the bits of the result are those of `m`
        // plus the exponent: a carry runs into it by itself.
        let bits = match u64::try_from(last + 1074) {
            Ok(step) if step < 0x7ff => (step << 52) + m,
            _ => f64::INFINITY.to_bits(),
        };
        if bits >= f64::INFINITY.to_bits() {
            return Err(NumError::Infinite { op, index: None });
        }
        Ok(f64::from_bits(bits | u64::from(self.neg) << 63))
    }
}
