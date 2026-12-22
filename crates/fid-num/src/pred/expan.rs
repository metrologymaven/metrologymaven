//! Error-free transforms and floating-point expansions (`KRN.NUM.PRED.EXPAN`).
//!
//! The transforms split a sum, a difference or a product of two numbers into the rounded result and
//! its exact error, with `+`, `-` and `*` alone: Knuth 1969 (`two_sum`), Dekker 1971 (`fast_two_sum`,
//! `split`) and Shewchuk 1997 (Discrete and Computational Geometry 18(3); the rest). An [`Expansion`]
//! is a sum of such parts, the smallest first, without zeros and without overlap, so that its last
//! part has the sign of the sum.
//!
//! Everything here is exact as long as nothing underflows or overflows. [`within`] says from the
//! coordinates alone that a determinant of a given degree cannot; the predicates ask it first. An
//! operation that runs out of room, or meets a part that is subnormal or not finite, returns `None`,
//! and the caller evaluates the whole predicate in [`super::bigint`] instead.

use crate::NumError;

/// `2^27 + 1`.
const SPLITTER: f64 = 134_217_729.0;
/// `2^996`: from here on `SPLITTER * x` could overflow.
const SPLIT_SCALED: u64 = 0x7e30_0000_0000_0000;
/// The first number whose upper half would round to `2^1024`.
const SPLIT_LIMIT: u64 = 0x7fef_ffff_fc00_0000;
/// `2^28` and `2^-28`.
const UP: f64 = 268_435_456.0;
const DOWN: f64 = 1.0 / UP;

/// Exponents of the coordinates for which a determinant of degree 2, 3, 4 and 5 is exact: every
/// coordinate that is not 0 has a magnitude from `2^first` to `2^second`. With `d` the degree,
/// `d * (first - 52) - 54 >= -1008`, so no part of a product is subnormal even after differences that
/// cancel 52 bits.
const WINDOWS: [(i32, i32); 4] = [(-425, 500), (-265, 330), (-185, 245), (-135, 195)];

/// Whether a determinant of `degree` in `coords` neither underflows nor overflows.
pub(crate) fn within(degree: usize, coords: &[f64]) -> bool {
    let Some((lo, hi)) = degree.checked_sub(2).and_then(|k| WINDOWS.get(k)) else { return false };
    let bits = |e: i32| ((e + 1023) as u64) << 52;
    coords.iter().all(|x| {
        let m = x.to_bits() & !(1 << 63);
        m == 0 || (bits(*lo) <= m && m <= bits(*hi))
    })
}

/// 0, or finite and not subnormal.
pub(crate) fn usual(x: f64) -> bool {
    x == 0.0 || x.is_normal()
}

/// `a + b` as (rounded, error), for `|a| >= |b|`.
#[inline]
pub(crate) fn fast_two_sum(a: f64, b: f64) -> (f64, f64) {
    let x = a + b;
    (x, b - (x - a))
}

/// `a + b` as (rounded, error).
#[inline]
pub(crate) fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let x = a + b;
    let bv = x - a;
    let av = x - bv;
    (x, (a - av) + (b - bv))
}

/// `a - b` as (rounded, error).
#[inline]
pub(crate) fn two_diff(a: f64, b: f64) -> (f64, f64) {
    let x = a - b;
    let bv = a - x;
    let av = x + bv;
    (x, (a - av) + (bv - b))
}

/// `a` as a sum of two numbers of at most 26 bits.
///
/// # Errors
///
/// `Infinite` for the finite numbers from `0x7feffffffc000000` on, whose upper half would be `2^1024`,
/// and for infinities; `NotANumber`.
pub(crate) fn split(a: f64) -> Result<(f64, f64), NumError> {
    let m = a.to_bits() & !(1 << 63);
    if a.is_nan() {
        return Err(NumError::NotANumber { op: "split", index: None });
    }
    if m >= SPLIT_LIMIT {
        return Err(NumError::Infinite { op: "split", index: None });
    }
    let half = |a: f64| {
        let c = SPLITTER * a;
        let hi = c - (c - a);
        (hi, a - hi)
    };
    if m < SPLIT_SCALED {
        return Ok(half(a));
    }
    let (hi, lo) = half(a * DOWN);
    Ok((hi * UP, lo * UP))
}

/// `a * b` as (rounded, error); exact when neither overflows and no partial product underflows.
/// `None` when a factor cannot be split.
#[inline]
pub(crate) fn two_product(a: f64, b: f64) -> Option<(f64, f64)> {
    let x = a * b;
    let ((ahi, alo), (bhi, blo)) = (split(a).ok()?, split(b).ok()?);
    let e = ((x - ahi * bhi) - alo * bhi) - ahi * blo;
    Some((x, alo * blo - e))
}

// The spec node's set of transforms is complete; the predicates use the differences and not these sums.
/// `(a1 + a0) + b`, the largest part first, for an expansion `a1 + a0`.
#[cfg_attr(not(test), allow(dead_code))]
#[inline]
pub(crate) fn two_one_sum(a1: f64, a0: f64, b: f64) -> (f64, f64, f64) {
    let (i, x0) = two_sum(a0, b);
    let (x2, x1) = two_sum(a1, i);
    (x2, x1, x0)
}

/// `(a1 + a0) - b`.
#[inline]
pub(crate) fn two_one_diff(a1: f64, a0: f64, b: f64) -> (f64, f64, f64) {
    let (i, x0) = two_diff(a0, b);
    let (x2, x1) = two_sum(a1, i);
    (x2, x1, x0)
}

/// `(a1 + a0) + (b1 + b0)`, the largest part first.
#[cfg_attr(not(test), allow(dead_code))]
#[inline]
pub(crate) fn two_two_sum(a: (f64, f64), b: (f64, f64)) -> [f64; 4] {
    let (j, r, x0) = two_one_sum(a.0, a.1, b.1);
    let (x3, x2, x1) = two_one_sum(j, r, b.0);
    [x3, x2, x1, x0]
}

/// `(a1 + a0) - (b1 + b0)`, the largest part first.
#[inline]
pub(crate) fn two_two_diff(a: (f64, f64), b: (f64, f64)) -> [f64; 4] {
    let (j, r, x0) = two_one_diff(a.0, a.1, b.1);
    let (x3, x2, x1) = two_one_diff(j, r, b.0);
    [x3, x2, x1, x0]
}

/// At most `CAP` numbers, the smallest first, that do not overlap; none is 0.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Expansion<const CAP: usize> {
    buf: [f64; CAP],
    len: usize,
}

impl<const CAP: usize> Expansion<CAP> {
    pub(crate) const ZERO: Self = Expansion { buf: [0.0; CAP], len: 0 };

    /// The parts given with the largest first.
    pub(crate) fn of(parts: &[f64]) -> Option<Self> {
        let mut out = Self::ZERO;
        for x in parts.iter().rev() {
            out.push(*x)?;
        }
        Some(out)
    }

    pub(crate) fn parts(&self) -> &[f64] {
        self.buf.get(..self.len).unwrap_or(&[])
    }

    /// Appends a part that is not 0. `None` when it is subnormal or not finite, or without room.
    fn push(&mut self, x: f64) -> Option<()> {
        if x == 0.0 {
            return Some(());
        }
        if !x.is_normal() {
            return None;
        }
        *self.buf.get_mut(self.len)? = x;
        self.len += 1;
        Some(())
    }

    /// The sum with one number.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn grow_expansion(&self, b: f64) -> Option<Self> {
        let (mut q, mut out) = (b, Self::ZERO);
        for e in self.parts() {
            let (sum, err) = two_sum(q, *e);
            out.push(err)?;
            q = sum;
        }
        out.push(q)?;
        Some(out)
    }

    /// The sum with another expansion; both strongly non-overlapping, and so is the result.
    pub(crate) fn expansion_sum_zeroelim<const M: usize, const OUT: usize>(
        &self,
        f: &Expansion<M>,
    ) -> Option<Expansion<OUT>> {
        let (mut e, mut f) = (self.parts().iter().peekable(), f.parts().iter().peekable());
        // The parts of both by magnitude, the smallest first.
        let mut next = || match (e.peek(), f.peek()) {
            (Some(x), Some(y)) if y.abs() < x.abs() => f.next(),
            (Some(_), _) => e.next(),
            (None, _) => f.next(),
        };
        let mut out = Expansion::ZERO;
        let Some(mut q) = next().copied() else { return Some(out) };
        let mut first = true;
        while let Some(x) = next() {
            let (sum, err) = if first { fast_two_sum(*x, q) } else { two_sum(q, *x) };
            first = false;
            out.push(err)?;
            q = sum;
        }
        out.push(q)?;
        Some(out)
    }

    /// The product with one number.
    pub(crate) fn scale_expansion_zeroelim<const OUT: usize>(&self, b: f64) -> Option<Expansion<OUT>> {
        let mut out = Expansion::ZERO;
        let Some((first, rest)) = self.parts().split_first() else { return Some(out) };
        let (mut q, err) = two_product(*first, b)?;
        out.push(err)?;
        for e in rest {
            let (hi, lo) = two_product(*e, b)?;
            let (sum, err) = two_sum(q, lo);
            out.push(err)?;
            let (top, err) = fast_two_sum(hi, sum);
            out.push(err)?;
            q = top;
        }
        out.push(q)?;
        Some(out)
    }

    /// The same sum in few parts, of which the last is it to within an ulp.
    pub(crate) fn compress(&self) -> Option<Self> {
        let mut g = Self::ZERO;
        let Some((last, rest)) = self.parts().split_last() else { return Some(g) };
        // Downwards, the largest first, and then upwards again.
        let mut q = *last;
        for e in rest.iter().rev() {
            let (sum, err) = fast_two_sum(q, *e);
            if err != 0.0 {
                g.push(sum)?;
                q = err;
            } else {
                q = sum;
            }
        }
        let mut out = Self::ZERO;
        for e in g.parts().iter().rev() {
            let (sum, err) = fast_two_sum(*e, q);
            out.push(err)?;
            q = sum;
        }
        out.push(q)?;
        Some(out)
    }

    /// The sum of the parts in floating point, the smallest first.
    pub(crate) fn estimate(&self) -> f64 {
        self.parts().iter().fold(0.0, |q, e| q + e)
    }

    /// The sign of the sum: that of the largest part.
    pub(crate) fn expansion_sign(&self) -> super::Sign {
        super::Sign::of(self.parts().last().copied().unwrap_or(0.0))
    }
}
