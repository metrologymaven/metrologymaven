//! Fixed-order reductions. Spec node `KRN.NUM.RED`.
//!
//! Every reduction here is a function of the input values, their order and the length only
//! (REQ-KRN.NUM.RED-003, REQ-KRN.NUM-004): there is no threading, no SIMD dispatch and no
//! FMA, and every operation is a plain IEEE-754 binary64 `+`, `-`, `*`, `/` or the correctly
//! rounded [`crate::f::sqrt`], so the result is bit-identical on x86-64, ARM64 and wasm32.
//! The rule below is pinned in the leaf's Design section; any other implementation must
//! reproduce it exactly.
//!
//! # The summation rule (REQ-KRN.NUM.RED-001)
//!
//! 1. The input is split into consecutive blocks of [`BLOCK`] = 256 elements (the last block
//!    may be shorter).
//! 2. Each block is summed in index order with Neumaier compensation, starting from
//!    `(s, c) = (-0.0, -0.0)`: for each `x`, `t = s + x`; if `|s| >= |x|` then
//!    `c = c + ((s - t) + x)`, else `c = c + ((x - t) + s)`; then `s = t`.
//! 3. The block pairs `(s, c)` are combined by a fixed binary tree over block index: a range
//!    of `k >= 2` blocks is split into a left half of `floor(k / 2)` blocks and the remaining
//!    right half, each half is reduced recursively, and the two pairs are combined as
//!    `s = s1 + s2`, `e = (s1 - s) + s2` if `|s1| >= |s2|` else `(s2 - s) + s1`,
//!    `c = (c1 + c2) + e`.
//! 4. The result is `s` if `c == 0`, else `s + c`.
//!
//! Signed zeros: starting from `-0.0` and returning `s` when `c` is zero makes the sign of a
//! zero result follow IEEE 754 addition: the sum is `-0.0` exactly when the input is non-empty
//! and every element is `-0.0`, and `+0.0` for every other zero result (including the empty
//! input). (`s + c` would turn a `-0.0` sum into `+0.0`, because the compensation of an
//! all-`-0.0` block is `+0.0`.)
//!
//! # Errors (REQ-KRN.NUM.RED-004, REQ-KRN.NUM-007)
//!
//! - [`dot`] on slices of different lengths gives [`NumError::LengthMismatch`] (checked
//!   first).
//! - An input NaN gives [`NumError::NotANumber`] and an input infinity
//!   [`NumError::Infinite`], with `index` the first offending element. Inputs are scanned
//!   before any arithmetic. [`dot`] scans all of `a`, then all of `b`, and names the slice in
//!   the operation: `red.dot.a` or `red.dot.b`.
//! - A product in [`dot`] or [`sum_sq`] that overflows gives [`NumError::Infinite`] with the
//!   index of the first such product and operation `red.dot` / `red.sum_sq`.
//! - An overflow anywhere in the accumulation gives [`NumError::Infinite`] with
//!   `index: None`, even if the exact result would be finite (for example
//!   `[MAX, MAX, -MAX]`): an intermediate infinity is never compensated away. [`mean`] is
//!   defined through the sum, so `mean([MAX, MAX])` is this error too.
//! - [`mean`] of an empty slice gives [`NumError::EmptyInput`]; the other reductions of an
//!   empty slice return `+0.0`.

use crate::err::{check_finite_slice, NumError};

/// Block length of the fixed partition (REQ-KRN.NUM.RED-001). A future parallel caller must
/// use exactly these blocks and the tree described in the module documentation.
pub const BLOCK: usize = 256;

/// A Neumaier accumulator: running sum and compensation.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pair {
    s: f64,
    c: f64,
}

/// One branchless Neumaier compensation step (bit-identical to the documented rule).
#[inline]
fn neumaier_step(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    let cond = s.abs() >= x.abs();
    let hi = if cond { *s } else { x };
    let lo = if cond { x } else { *s };
    *c += (hi - t) + lo;
    *s = t;
}

/// Cold slow path when a lockstep multi-block reduction encounters a non-finite product:
/// scans the blocks in exact ascending index order to report the lowest failing index.
#[cold]
fn first_non_finite_index<F: Fn(usize) -> f64>(
    op: &'static str,
    term: &F,
    lo: usize,
    hi: usize,
) -> Result<Pair, NumError> {
    for i in lo..hi {
        if !term(i).is_finite() {
            return Err(NumError::Infinite { op, index: Some(i) });
        }
    }
    Err(NumError::Infinite { op, index: None })
}

/// Neumaier sum of one block whose terms are already guaranteed finite.
#[inline]
fn block_sum_finite<F: Fn(usize) -> f64>(term: &F, lo: usize, hi: usize) -> Pair {
    let mut s = -0.0_f64;
    let mut c = -0.0_f64;
    for i in lo..hi {
        neumaier_step(&mut s, &mut c, term(i));
    }
    Pair { s, c }
}

/// Neumaier sum of two full consecutive blocks in lockstep, bit-identical to `combine(b0, b1)`.
#[inline]
fn block_sum_2_finite<F: Fn(usize) -> f64>(term: &F, lo: usize) -> Pair {
    let mut s0 = -0.0_f64;
    let mut c0 = -0.0_f64;
    let mut s1 = -0.0_f64;
    let mut c1 = -0.0_f64;
    let lo1 = lo + BLOCK;
    for k in 0..BLOCK {
        neumaier_step(&mut s0, &mut c0, term(lo + k));
        neumaier_step(&mut s1, &mut c1, term(lo1 + k));
    }
    combine(Pair { s: s0, c: c0 }, Pair { s: s1, c: c1 })
}

/// Neumaier sum of three full consecutive blocks in lockstep, bit-identical to
/// `combine(b0, combine(b1, b2))` (`left = 3 / 2 = 1`).
#[inline]
fn block_sum_3_finite<F: Fn(usize) -> f64>(term: &F, lo: usize) -> Pair {
    let mut s0 = -0.0_f64;
    let mut c0 = -0.0_f64;
    let mut s1 = -0.0_f64;
    let mut c1 = -0.0_f64;
    let mut s2 = -0.0_f64;
    let mut c2 = -0.0_f64;
    let lo1 = lo + BLOCK;
    let lo2 = lo + 2 * BLOCK;
    for k in 0..BLOCK {
        neumaier_step(&mut s0, &mut c0, term(lo + k));
        neumaier_step(&mut s1, &mut c1, term(lo1 + k));
        neumaier_step(&mut s2, &mut c2, term(lo2 + k));
    }
    combine(Pair { s: s0, c: c0 }, combine(Pair { s: s1, c: c1 }, Pair { s: s2, c: c2 }))
}

/// Neumaier sum of four full consecutive blocks in lockstep, bit-identical to
/// `combine(combine(b0, b1), combine(b2, b3))`.
#[inline]
fn block_sum_4_finite<F: Fn(usize) -> f64>(term: &F, lo: usize) -> Pair {
    let mut s0 = -0.0_f64;
    let mut c0 = -0.0_f64;
    let mut s1 = -0.0_f64;
    let mut c1 = -0.0_f64;
    let mut s2 = -0.0_f64;
    let mut c2 = -0.0_f64;
    let mut s3 = -0.0_f64;
    let mut c3 = -0.0_f64;
    let lo1 = lo + BLOCK;
    let lo2 = lo + 2 * BLOCK;
    let lo3 = lo + 3 * BLOCK;
    for k in 0..BLOCK {
        neumaier_step(&mut s0, &mut c0, term(lo + k));
        neumaier_step(&mut s1, &mut c1, term(lo1 + k));
        neumaier_step(&mut s2, &mut c2, term(lo2 + k));
        neumaier_step(&mut s3, &mut c3, term(lo3 + k));
    }
    combine(
        combine(Pair { s: s0, c: c0 }, Pair { s: s1, c: c1 }),
        combine(Pair { s: s2, c: c2 }, Pair { s: s3, c: c3 }),
    )
}

/// Neumaier sum of one block, in index order. Terms are computed once each; a term that is
/// not finite (an overflowing product) stops the reduction with its index.
#[inline]
fn block_sum_checked<F: Fn(usize) -> f64>(op: &'static str, term: &F, lo: usize, hi: usize) -> Result<Pair, NumError> {
    let mut s = -0.0_f64;
    let mut c = -0.0_f64;
    for i in lo..hi {
        let x = term(i);
        if !x.is_finite() {
            return Err(NumError::Infinite { op, index: Some(i) });
        }
        neumaier_step(&mut s, &mut c, x);
    }
    Ok(Pair { s, c })
}

/// Checked lockstep sum of two full consecutive blocks, preserving lowest-index error reporting.
#[inline]
fn block_sum_2_checked<F: Fn(usize) -> f64>(op: &'static str, term: &F, lo: usize) -> Result<Pair, NumError> {
    let mut s0 = -0.0_f64;
    let mut c0 = -0.0_f64;
    let mut s1 = -0.0_f64;
    let mut c1 = -0.0_f64;
    let lo1 = lo + BLOCK;
    for k in 0..BLOCK {
        let x0 = term(lo + k);
        let x1 = term(lo1 + k);
        if !(x0.is_finite() && x1.is_finite()) {
            return first_non_finite_index(op, term, lo, lo + 2 * BLOCK);
        }
        neumaier_step(&mut s0, &mut c0, x0);
        neumaier_step(&mut s1, &mut c1, x1);
    }
    Ok(combine(Pair { s: s0, c: c0 }, Pair { s: s1, c: c1 }))
}

/// Checked lockstep sum of three full consecutive blocks, preserving lowest-index error reporting.
#[inline]
fn block_sum_3_checked<F: Fn(usize) -> f64>(op: &'static str, term: &F, lo: usize) -> Result<Pair, NumError> {
    let mut s0 = -0.0_f64;
    let mut c0 = -0.0_f64;
    let mut s1 = -0.0_f64;
    let mut c1 = -0.0_f64;
    let mut s2 = -0.0_f64;
    let mut c2 = -0.0_f64;
    let lo1 = lo + BLOCK;
    let lo2 = lo + 2 * BLOCK;
    for k in 0..BLOCK {
        let x0 = term(lo + k);
        let x1 = term(lo1 + k);
        let x2 = term(lo2 + k);
        if !(x0.is_finite() && x1.is_finite() && x2.is_finite()) {
            return first_non_finite_index(op, term, lo, lo + 3 * BLOCK);
        }
        neumaier_step(&mut s0, &mut c0, x0);
        neumaier_step(&mut s1, &mut c1, x1);
        neumaier_step(&mut s2, &mut c2, x2);
    }
    Ok(combine(Pair { s: s0, c: c0 }, combine(Pair { s: s1, c: c1 }, Pair { s: s2, c: c2 })))
}

/// Checked lockstep sum of four full consecutive blocks, preserving lowest-index error reporting.
#[inline]
fn block_sum_4_checked<F: Fn(usize) -> f64>(op: &'static str, term: &F, lo: usize) -> Result<Pair, NumError> {
    let mut s0 = -0.0_f64;
    let mut c0 = -0.0_f64;
    let mut s1 = -0.0_f64;
    let mut c1 = -0.0_f64;
    let mut s2 = -0.0_f64;
    let mut c2 = -0.0_f64;
    let mut s3 = -0.0_f64;
    let mut c3 = -0.0_f64;
    let lo1 = lo + BLOCK;
    let lo2 = lo + 2 * BLOCK;
    let lo3 = lo + 3 * BLOCK;
    for k in 0..BLOCK {
        let x0 = term(lo + k);
        let x1 = term(lo1 + k);
        let x2 = term(lo2 + k);
        let x3 = term(lo3 + k);
        if !(x0.is_finite() && x1.is_finite() && x2.is_finite() && x3.is_finite()) {
            return first_non_finite_index(op, term, lo, lo + 4 * BLOCK);
        }
        neumaier_step(&mut s0, &mut c0, x0);
        neumaier_step(&mut s1, &mut c1, x1);
        neumaier_step(&mut s2, &mut c2, x2);
        neumaier_step(&mut s3, &mut c3, x3);
    }
    Ok(combine(
        combine(Pair { s: s0, c: c0 }, Pair { s: s1, c: c1 }),
        combine(Pair { s: s2, c: c2 }, Pair { s: s3, c: c3 }),
    ))
}

/// Combines two block pairs: error-free-style sum of the main parts, compensations added.
#[inline]
fn combine(a: Pair, b: Pair) -> Pair {
    let s = a.s + b.s;
    let cond = a.s.abs() >= b.s.abs();
    let hi = if cond { a.s } else { b.s };
    let lo = if cond { b.s } else { a.s };
    let e = (hi - s) + lo;
    Pair { s, c: (a.c + b.c) + e }
}

/// Reduces blocks `[first, first + count)` of a sequence of guaranteed-finite terms by exact
/// recursive halves, unrolling full 2-, 3-, and 4-block leaves in lockstep.
fn tree_finite<F: Fn(usize) -> f64>(term: &F, n: usize, first: usize, count: usize) -> Pair {
    let lo = first * BLOCK;
    if count == 1 {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        return block_sum_finite(term, lo, hi);
    }
    if count == 4 && n - lo >= 4 * BLOCK {
        return block_sum_4_finite(term, lo);
    }
    if count == 3 && n - lo >= 3 * BLOCK {
        return block_sum_3_finite(term, lo);
    }
    if count == 2 && n - lo >= 2 * BLOCK {
        return block_sum_2_finite(term, lo);
    }
    let left = count / 2;
    let a = tree_finite(term, n, first, left);
    let b = tree_finite(term, n, first + left, count - left);
    combine(a, b)
}

/// Reduces blocks `[first, first + count)` of a sequence of length `n` by recursive halves.
/// Blocks are visited left to right, so the first failing term is the lowest index.
fn tree_checked<F: Fn(usize) -> f64>(
    op: &'static str,
    term: &F,
    n: usize,
    first: usize,
    count: usize,
) -> Result<Pair, NumError> {
    let lo = first * BLOCK;
    if count == 1 {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        return block_sum_checked(op, term, lo, hi);
    }
    if count == 4 && n - lo >= 4 * BLOCK {
        return block_sum_4_checked(op, term, lo);
    }
    if count == 3 && n - lo >= 3 * BLOCK {
        return block_sum_3_checked(op, term, lo);
    }
    if count == 2 && n - lo >= 2 * BLOCK {
        return block_sum_2_checked(op, term, lo);
    }
    let left = count / 2;
    let a = tree_checked(op, term, n, first, left)?;
    let b = tree_checked(op, term, n, first + left, count - left)?;
    Ok(combine(a, b))
}

#[inline]
fn finish_pair(op: &'static str, p: Pair) -> Result<f64, NumError> {
    // Infinities and NaNs are sticky through `+` and `-`, so an overflow anywhere in the
    // accumulation shows up in the final pair or in the final addition.
    if !p.s.is_finite() || !p.c.is_finite() {
        return Err(NumError::Infinite { op, index: None });
    }
    let r = if p.c == 0.0 { p.s } else { p.s + p.c };
    if r.is_finite() {
        Ok(r)
    } else {
        Err(NumError::Infinite { op, index: None })
    }
}

/// The summation rule over guaranteed-finite `term(0), ..., term(n - 1)`.
#[inline]
fn fixed_sum_finite<F: Fn(usize) -> f64>(op: &'static str, n: usize, term: F) -> Result<f64, NumError> {
    if n == 0 {
        return Ok(0.0);
    }
    let p = tree_finite(&term, n, 0, n.div_ceil(BLOCK));
    finish_pair(op, p)
}

/// The summation rule over `term(0), ..., term(n - 1)`, checking each term for overflow.
#[inline]
fn fixed_sum_checked<F: Fn(usize) -> f64>(op: &'static str, n: usize, term: F) -> Result<f64, NumError> {
    if n == 0 {
        return Ok(0.0);
    }
    let p = tree_checked(op, &term, n, 0, n.div_ceil(BLOCK))?;
    finish_pair(op, p)
}

/// Slice-specialized single-block Neumaier sum (zero per-element bounds checks).
#[inline]
fn block_sum_slice(xs: &[f64]) -> Pair {
    let mut s = -0.0_f64;
    let mut c = -0.0_f64;
    for &x in xs {
        neumaier_step(&mut s, &mut c, x);
    }
    Pair { s, c }
}

/// Slice-specialized 2-block lockstep Neumaier sum (bit-identical to `combine(b0, b1)`).
#[inline]
fn block_sum_2_slice(xs: &[f64], lo: usize) -> Pair {
    let b0 = &xs[lo..lo + BLOCK];
    let b1 = &xs[lo + BLOCK..lo + 2 * BLOCK];
    let mut s = [-0.0_f64; 2];
    let mut c = [-0.0_f64; 2];
    for k in 0..BLOCK {
        neumaier_step(&mut s[0], &mut c[0], b0[k]);
        neumaier_step(&mut s[1], &mut c[1], b1[k]);
    }
    combine(Pair { s: s[0], c: c[0] }, Pair { s: s[1], c: c[1] })
}

/// Slice-specialized 3-block lockstep Neumaier sum (bit-identical to `combine(b0, combine(b1, b2))`).
#[inline]
fn block_sum_3_slice(xs: &[f64], lo: usize) -> Pair {
    let b0 = &xs[lo..lo + BLOCK];
    let b1 = &xs[lo + BLOCK..lo + 2 * BLOCK];
    let b2 = &xs[lo + 2 * BLOCK..lo + 3 * BLOCK];
    let mut s = [-0.0_f64; 3];
    let mut c = [-0.0_f64; 3];
    for k in 0..BLOCK {
        neumaier_step(&mut s[0], &mut c[0], b0[k]);
        neumaier_step(&mut s[1], &mut c[1], b1[k]);
        neumaier_step(&mut s[2], &mut c[2], b2[k]);
    }
    combine(Pair { s: s[0], c: c[0] }, combine(Pair { s: s[1], c: c[1] }, Pair { s: s[2], c: c[2] }))
}

/// Slice-specialized 4-block lockstep Neumaier sum (bit-identical to `combine(combine(b0, b1), combine(b2, b3))`).
#[inline]
fn block_sum_4_slice(xs: &[f64], lo: usize) -> Pair {
    let b0 = &xs[lo..lo + BLOCK];
    let b1 = &xs[lo + BLOCK..lo + 2 * BLOCK];
    let b2 = &xs[lo + 2 * BLOCK..lo + 3 * BLOCK];
    let b3 = &xs[lo + 3 * BLOCK..lo + 4 * BLOCK];
    let mut s0 = [-0.0_f64; 2];
    let mut c0 = [-0.0_f64; 2];
    let mut s1 = [-0.0_f64; 2];
    let mut c1 = [-0.0_f64; 2];
    for k in 0..BLOCK {
        neumaier_step(&mut s0[0], &mut c0[0], b0[k]);
        neumaier_step(&mut s0[1], &mut c0[1], b1[k]);
        neumaier_step(&mut s1[0], &mut c1[0], b2[k]);
        neumaier_step(&mut s1[1], &mut c1[1], b3[k]);
    }
    combine(
        combine(Pair { s: s0[0], c: c0[0] }, Pair { s: s0[1], c: c0[1] }),
        combine(Pair { s: s1[0], c: c1[0] }, Pair { s: s1[1], c: c1[1] }),
    )
}

/// Binary-tree reduction over a finite slice `xs` with zero inner-loop bounds checks.
fn tree_slice(xs: &[f64], first: usize, count: usize) -> Pair {
    let n = xs.len();
    let lo = first * BLOCK;
    if count == 1 {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        return block_sum_slice(&xs[lo..hi]);
    }
    if count == 4 && n - lo >= 4 * BLOCK {
        return block_sum_4_slice(xs, lo);
    }
    if count == 3 && n - lo >= 3 * BLOCK {
        return block_sum_3_slice(xs, lo);
    }
    if count == 2 && n - lo >= 2 * BLOCK {
        return block_sum_2_slice(xs, lo);
    }
    let left = count / 2;
    let a = tree_slice(xs, first, left);
    let b = tree_slice(xs, first + left, count - left);
    combine(a, b)
}

/// Slice-specialized scaled sum of squares `(x * d1)^2` for `norm2` when `d2 == 1.0`.
#[inline]
fn block_sum_sq_scale1(xs: &[f64], d1: f64) -> Pair {
    let mut s = -0.0_f64;
    let mut c = -0.0_f64;
    for &x in xs {
        let y = x * d1;
        neumaier_step(&mut s, &mut c, y * y);
    }
    Pair { s, c }
}

#[inline]
fn block_sum_2_sq_scale1(xs: &[f64], lo: usize, d1: f64) -> Pair {
    let b0 = &xs[lo..lo + BLOCK];
    let b1 = &xs[lo + BLOCK..lo + 2 * BLOCK];
    let mut s = [-0.0_f64; 2];
    let mut c = [-0.0_f64; 2];
    for k in 0..BLOCK {
        let y0 = b0[k] * d1;
        let y1 = b1[k] * d1;
        neumaier_step(&mut s[0], &mut c[0], y0 * y0);
        neumaier_step(&mut s[1], &mut c[1], y1 * y1);
    }
    combine(Pair { s: s[0], c: c[0] }, Pair { s: s[1], c: c[1] })
}

#[inline]
fn block_sum_3_sq_scale1(xs: &[f64], lo: usize, d1: f64) -> Pair {
    let b0 = &xs[lo..lo + BLOCK];
    let b1 = &xs[lo + BLOCK..lo + 2 * BLOCK];
    let b2 = &xs[lo + 2 * BLOCK..lo + 3 * BLOCK];
    let mut s = [-0.0_f64; 3];
    let mut c = [-0.0_f64; 3];
    for k in 0..BLOCK {
        let y0 = b0[k] * d1;
        let y1 = b1[k] * d1;
        let y2 = b2[k] * d1;
        neumaier_step(&mut s[0], &mut c[0], y0 * y0);
        neumaier_step(&mut s[1], &mut c[1], y1 * y1);
        neumaier_step(&mut s[2], &mut c[2], y2 * y2);
    }
    combine(Pair { s: s[0], c: c[0] }, combine(Pair { s: s[1], c: c[1] }, Pair { s: s[2], c: c[2] }))
}

#[inline]
fn block_sum_4_sq_scale1(xs: &[f64], lo: usize, d1: f64) -> Pair {
    let b0 = &xs[lo..lo + BLOCK];
    let b1 = &xs[lo + BLOCK..lo + 2 * BLOCK];
    let b2 = &xs[lo + 2 * BLOCK..lo + 3 * BLOCK];
    let b3 = &xs[lo + 3 * BLOCK..lo + 4 * BLOCK];
    let mut s0 = [-0.0_f64; 2];
    let mut c0 = [-0.0_f64; 2];
    let mut s1 = [-0.0_f64; 2];
    let mut c1 = [-0.0_f64; 2];
    for k in 0..BLOCK {
        let y0 = b0[k] * d1;
        let y1 = b1[k] * d1;
        let y2 = b2[k] * d1;
        let y3 = b3[k] * d1;
        neumaier_step(&mut s0[0], &mut c0[0], y0 * y0);
        neumaier_step(&mut s0[1], &mut c0[1], y1 * y1);
        neumaier_step(&mut s1[0], &mut c1[0], y2 * y2);
        neumaier_step(&mut s1[1], &mut c1[1], y3 * y3);
    }
    combine(
        combine(Pair { s: s0[0], c: c0[0] }, Pair { s: s0[1], c: c0[1] }),
        combine(Pair { s: s1[0], c: c1[0] }, Pair { s: s1[1], c: c1[1] }),
    )
}

fn tree_sq_scale1(xs: &[f64], d1: f64, first: usize, count: usize) -> Pair {
    let n = xs.len();
    let lo = first * BLOCK;
    if count == 1 {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        return block_sum_sq_scale1(&xs[lo..hi], d1);
    }
    if count == 4 && n - lo >= 4 * BLOCK {
        return block_sum_4_sq_scale1(xs, lo, d1);
    }
    if count == 3 && n - lo >= 3 * BLOCK {
        return block_sum_3_sq_scale1(xs, lo, d1);
    }
    if count == 2 && n - lo >= 2 * BLOCK {
        return block_sum_2_sq_scale1(xs, lo, d1);
    }
    let left = count / 2;
    let a = tree_sq_scale1(xs, d1, first, left);
    let b = tree_sq_scale1(xs, d1, first + left, count - left);
    combine(a, b)
}

/// Sum of `xs` by the fixed block-and-tree rule.
pub fn sum(xs: &[f64]) -> Result<f64, NumError> {
    const OP: &str = "red.sum";
    check_finite_slice(OP, xs)?;
    if xs.is_empty() {
        return Ok(0.0);
    }
    finish_pair(OP, tree_slice(xs, 0, xs.len().div_ceil(BLOCK)))
}

/// Dot product: the sum (by the fixed rule) of the plain products `a[i] * b[i]` (no FMA),
/// each computed once.
pub fn dot(a: &[f64], b: &[f64]) -> Result<f64, NumError> {
    const OP: &str = "red.dot";
    if a.len() != b.len() {
        return Err(NumError::LengthMismatch { op: OP, a: a.len(), b: b.len() });
    }
    check_finite_slice("red.dot.a", a)?;
    check_finite_slice("red.dot.b", b)?;
    fixed_sum_checked(OP, a.len(), |i| a[i] * b[i])
}

/// Sum of squares: the sum (by the fixed rule) of the plain products `x[i] * x[i]`.
pub fn sum_sq(xs: &[f64]) -> Result<f64, NumError> {
    const OP: &str = "red.sum_sq";
    check_finite_slice(OP, xs)?;
    fixed_sum_checked(OP, xs.len(), |i| xs[i] * xs[i])
}

/// `2^k` for `k` in `[-1022, 1023]` (always a normal number, so exact).
#[inline]
fn pow2(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// Exponent `e` with `2^e <= m < 2^(e + 1)`, for finite `m > 0` (subnormals included).
#[inline]
pub(crate) fn exponent(m: f64) -> i32 {
    let b = m.to_bits();
    let biased = ((b >> 52) & 0x7FF) as i32;
    if biased == 0 {
        // Subnormal: m = mantissa * 2^-1074 with the top set bit at 63 - leading_zeros.
        (63 - b.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

/// The factors `(d1, d2)` with `d1 * d2 = 2^-e`, each a normal power of two, used as
/// `(x * d1) * d2` to scale by `2^-e` (shared with `la::cond_triangular`).
#[inline]
pub(crate) fn pow2_scale_factors(e: i32) -> (f64, f64) {
    if e > 1022 {
        (pow2(-1022), pow2(1022 - e))
    } else if e >= -1022 {
        (pow2(-e), 1.0)
    } else {
        (pow2(1022), pow2(-e - 1022))
    }
}

/// Euclidean norm without intermediate overflow. With `e` the binary exponent of the
/// total-order maximum `m` of `|x|` (`2^e <= m < 2^(e+1)`), every element is scaled by
/// `2^-e` (a power-of-two multiply, in two steps when `2^-e` is not normal), the squares
/// are summed by the fixed rule, and the result is `f::sqrt(sum) * 2^e` (one rounding, only
/// if the result is subnormal). Returns `+0.0` if the slice is empty or all zeros.
pub fn norm2(xs: &[f64]) -> Result<f64, NumError> {
    const OP: &str = "red.norm2";
    // Fused finite scan and max(|x|): for finite values, `m` starts at `+0.0` and `x.abs()`
    // is non-negative with sign bit 0, so `ax > m` is bit-identical to `f::total_max`.
    let mut m = 0.0_f64;
    for (i, &x) in xs.iter().enumerate() {
        if !x.is_finite() {
            return if x.is_nan() {
                Err(NumError::NotANumber { op: OP, index: Some(i) })
            } else {
                Err(NumError::Infinite { op: OP, index: Some(i) })
            };
        }
        let ax = x.abs();
        if ax > m {
            m = ax;
        }
    }
    if m == 0.0 {
        return Ok(0.0);
    }
    let e = exponent(m);
    // Multiply by 2^-e in at most two normal power-of-two factors. Scaling up is exact; a
    // scaled-down element can round only if it lands below 2^-1022, and its square then
    // underflows to zero whatever the rounding, so no value of record changes.
    // Every scaled magnitude is < 2, so `y * y < 4` is always finite.
    let (d1, d2) = pow2_scale_factors(e);
    let s = if d2 == 1.0 {
        finish_pair(OP, tree_sq_scale1(xs, d1, 0, xs.len().div_ceil(BLOCK)))?
    } else {
        fixed_sum_finite(OP, xs.len(), |i| {
            let y = xs[i] * d1 * d2;
            y * y
        })?
    };
    let r = crate::f::sqrt(s)?;
    // Scale back by 2^e: for e < -1022, first 2^(e+1022) (stays normal, exact), then 2^-1022.
    let r = if e >= -1022 { r * pow2(e) } else { r * pow2(e + 1022) * pow2(-1022) };
    if r.is_finite() {
        Ok(r)
    } else {
        Err(NumError::Infinite { op: OP, index: None })
    }
}

/// Arithmetic mean: [`sum`] divided by the length (one correctly rounded division).
/// `EmptyInput` for an empty slice; an overflowing sum is an error even if the mean is not.
pub fn mean(xs: &[f64]) -> Result<f64, NumError> {
    const OP: &str = "red.mean";
    if xs.is_empty() {
        return Err(NumError::EmptyInput { op: OP });
    }
    check_finite_slice(OP, xs)?;
    let s = finish_pair(OP, tree_slice(xs, 0, xs.len().div_ceil(BLOCK)))?;
    // Slice lengths of f64 never exceed 2^53, so the conversion is exact.
    Ok(s / xs.len() as f64)
}

/// Deterministic Neumaier accumulator of one [`BLOCK`]-aligned leaf or reduced subtree.
///
/// Parallel callers (outside the single-threaded kernel) compute one `BlockAcc` per contiguous
/// [`BLOCK`]-element slice chunk across any thread schedule and combine them in block-index order
/// via [`reduce_tree`], producing results bit-identical to [`sum`], [`dot`], or [`sum_sq`]
/// regardless of thread count (`REQ-KRN.NUM.RED-001`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockAcc(Pair);

/// Reduces one contiguous chunk (typically `<= BLOCK` elements) with Neumaier compensation,
/// matching leaf step 2 of [`sum`].
pub fn reduce_block_slice(block: &[f64]) -> Result<BlockAcc, NumError> {
    const OP: &str = "red.block_slice";
    if block.is_empty() {
        return Err(NumError::EmptyInput { op: OP });
    }
    check_finite_slice(OP, block)?;
    Ok(BlockAcc(block_sum_slice(block)))
}

/// Reduces one contiguous dot-product chunk (`a.len() == b.len()`) with Neumaier compensation,
/// matching leaf step 2 of [`dot`].
pub fn reduce_block_dot(a: &[f64], b: &[f64]) -> Result<BlockAcc, NumError> {
    const OP: &str = "red.block_dot";
    if a.len() != b.len() {
        return Err(NumError::LengthMismatch { op: OP, a: a.len(), b: b.len() });
    }
    if a.is_empty() {
        return Err(NumError::EmptyInput { op: OP });
    }
    check_finite_slice("red.block_dot.a", a)?;
    check_finite_slice("red.block_dot.b", b)?;
    Ok(BlockAcc(block_sum_checked(OP, &|i| a[i] * b[i], 0, a.len())?))
}

/// Reduces one contiguous sum-of-squares chunk with Neumaier compensation, matching leaf step 2
/// of [`sum_sq`].
pub fn reduce_block_sum_sq(block: &[f64]) -> Result<BlockAcc, NumError> {
    const OP: &str = "red.block_sum_sq";
    if block.is_empty() {
        return Err(NumError::EmptyInput { op: OP });
    }
    check_finite_slice(OP, block)?;
    Ok(BlockAcc(block_sum_checked(OP, &|i| block[i] * block[i], 0, block.len())?))
}

/// Combines two [`BlockAcc`] accumulators in left-to-right order using the pinned Neumaier tree
/// combination rule (step 3 of `REQ-KRN.NUM.RED-001`).
#[inline]
pub fn combine_acc(left: BlockAcc, right: BlockAcc) -> BlockAcc {
    BlockAcc(combine(left.0, right.0))
}

fn tree_blocks(blocks: &[BlockAcc]) -> Pair {
    match blocks {
        [] => Pair { s: 0.0, c: 0.0 },
        [only] => only.0,
        _ => {
            let mid = blocks.len() / 2;
            combine(tree_blocks(&blocks[..mid]), tree_blocks(&blocks[mid..]))
        }
    }
}

/// Reduces a slice of [`BLOCK`]-aligned [`BlockAcc`] leaves in the exact pinned recursive
/// `floor(k / 2)` binary tree order (`REQ-KRN.NUM.RED-001`).
///
/// For any input split into `xs.chunks(BLOCK)`, computing `reduce_block_slice` / `reduce_block_dot`
/// / `reduce_block_sum_sq` on each chunk (on 1 or N threads) and passing the resulting slice to
/// `reduce_tree` is bit-identical to [`sum`] / [`dot`] / [`sum_sq`]. Returns `+0.0` when `blocks`
/// is empty.
pub fn reduce_tree(blocks: &[BlockAcc]) -> Result<f64, NumError> {
    const OP: &str = "red.reduce_tree";
    if blocks.is_empty() {
        return Ok(0.0);
    }
    finish_pair(OP, tree_blocks(blocks))
}
