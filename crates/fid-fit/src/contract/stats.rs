//! Residual statistics, fit diagnostics and certificates (REQ-KRN.LSQ.TRAIT-005, -006).

use fid_num::{f, red, NumError};
use fid_solv::nlls::{NllsResult, StopReason as NllsStop};

use super::error::FitError;
use super::primitive::Primitive;

const OP: &str = "fit.stats";
const BLOCK: usize = red::BLOCK;

/// Statistics of the signed residuals, all through `fid_num::red` (REQ-KRN.LSQ.TRAIT-005).
///
/// Pinned rules, with `n` residuals `r`:
/// `rms = red::norm2(r) / f::sqrt(n)`; `max` and `min` are the total-order maximum and
/// minimum (`f::total_max`, `f::total_min`, so `+0.0 > -0.0`); `mean = red::mean(r)`;
/// `std_dev = red::norm2(r - mean) / f::sqrt(n)` (population form, divisor `n`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResidualStats {
    pub n: usize,
    pub rms: f64,
    pub max: f64,
    pub min: f64,
    pub mean: f64,
    pub std_dev: f64,
}

#[derive(Clone, Copy)]
struct Pair {
    s: f64,
    c: f64,
}

#[inline]
fn finite(x: f64) -> Result<f64, FitError> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(FitError::Num(NumError::Infinite { op: OP, index: None }))
    }
}

#[inline]
fn neumaier_step(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    let cond = s.abs() >= x.abs();
    let hi = if cond { *s } else { x };
    let lo = if cond { x } else { *s };
    *c += (hi - t) + lo;
    *s = t;
}

/// Knuth TwoSum compensation step: bit-identical to `neumaier_step` for every finite pair
/// without intermediate overflow (Boldo, Graillat & Muller 2017); any overflow in `t - *s`
/// makes `*c` non-finite and triggers the exact `red::mean` fallback.
#[inline]
fn knuth_step(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    let v = t - *s;
    *c += (*s - (t - v)) + (x - v);
    *s = t;
}

/// Neumaier step when both `*s >= 0.0` and `x >= 0.0` (eliminates sign masking).
#[inline]
fn neumaier_step_nonneg(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    let cond = *s >= x;
    let hi = if cond { *s } else { x };
    let lo = if cond { x } else { *s };
    *c += (hi - t) + lo;
    *s = t;
}

/// FastTwoSum step when `*s >= x >= 0.0` is mathematically guaranteed (e.g. `*s >= 4.0` and
/// `0 <= x < 4.0`): bit-identical to `neumaier_step` with zero comparisons or blends.
#[inline]
fn fast_two_sum_step(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    *c += (*s - t) + x;
    *s = t;
}

#[inline]
fn combine(a: Pair, b: Pair) -> Pair {
    let s = a.s + b.s;
    let cond = a.s.abs() >= b.s.abs();
    let hi = if cond { a.s } else { b.s };
    let lo = if cond { b.s } else { a.s };
    let e = (hi - s) + lo;
    Pair { s, c: (a.c + b.c) + e }
}

#[inline]
fn finish_pair(op: &'static str, p: Pair) -> Result<f64, FitError> {
    if !p.s.is_finite() || !p.c.is_finite() {
        return Err(FitError::Num(NumError::Infinite { op, index: None }));
    }
    let r = if p.c == 0.0 { p.s } else { p.s + p.c };
    if r.is_finite() {
        Ok(r)
    } else {
        Err(FitError::Num(NumError::Infinite { op, index: None }))
    }
}

/// `2^k` for `k` in `[-1022, 1023]` (always a normal power of two, exact).
#[inline]
fn pow2(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// Binary exponent `e` with `2^e <= m < 2^(e + 1)`, for finite `m > 0` (subnormals included).
#[inline]
fn exponent(m: f64) -> i32 {
    let b = m.to_bits();
    let biased = ((b >> 52) & 0x7FF) as i32;
    if biased == 0 {
        (63 - b.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

/// Factors `(d1, d2)` with `d1 * d2 = 2^-e`, matching `fid_num::red::norm2`.
#[inline]
fn pow2_scale_factors(e: i32) -> (f64, f64) {
    if e > 1022 {
        (pow2(-1022), pow2(1022 - e))
    } else if e >= -1022 {
        (pow2(-e), 1.0)
    } else {
        (pow2(1022), pow2(-e - 1022))
    }
}

#[inline]
fn abs_max_finite(a: f64, b: f64) -> f64 {
    let aa = a.abs();
    let ab = b.abs();
    if aa > ab {
        aa
    } else {
        ab
    }
}

#[inline]
fn finish_norm2(s_sum: f64, e: i32) -> Result<f64, FitError> {
    let r = f::sqrt(s_sum)?;
    let r = if e >= -1022 { r * pow2(e) } else { r * pow2(e + 1022) * pow2(-1022) };
    if r.is_finite() {
        Ok(r)
    } else {
        Err(FitError::Num(NumError::Infinite { op: "red.norm2", index: None }))
    }
}

/// Stack depth for `TreeReducer<M>`: `max_depth(blocks) = floor(log2(blocks - 1)) + 2`, so 64
/// slots are panic-free by construction for every possible 64-bit `usize` slice length
/// (`blocks <= usize::MAX / BLOCK + 1 <= 2^56`, `max_depth <= 57 < 64`).
const TREE_STACK: usize = 64;

/// Exact `O(log blocks)` streaming binary-tree reducer matching `fid_num::red`'s `left = count / 2`
/// recursive split. Lets every pass process 4 full `BLOCK`-element chunks in lockstep (even when
/// `blocks` splits into odd subtrees like `391 -> ... -> 3 + 3`) while combining all leaf pairs in
/// 100% bit-identical binary-tree order.
struct TreeReducer<const M: usize> {
    counts: [usize; TREE_STACK],
    left_val: [[Pair; M]; TREE_STACK],
    has_left: [bool; TREE_STACK],
    depth: usize,
    result: [Pair; M],
}

impl<const M: usize> TreeReducer<M> {
    fn new(blocks: usize) -> Self {
        let mut counts = [0usize; TREE_STACK];
        counts[0] = blocks;
        Self {
            counts,
            left_val: [[Pair { s: 0.0, c: 0.0 }; M]; TREE_STACK],
            has_left: [false; TREE_STACK],
            depth: 1,
            result: [Pair { s: 0.0, c: 0.0 }; M],
        }
    }

    #[inline]
    fn push(&mut self, mut val: [Pair; M]) {
        while self.counts[self.depth - 1] > 1 {
            let c = self.counts[self.depth - 1];
            self.counts[self.depth] = c / 2;
            self.has_left[self.depth] = false;
            self.depth += 1;
        }
        self.depth -= 1;
        while self.depth > 0 {
            let top = self.depth - 1;
            if !self.has_left[top] {
                self.left_val[top] = val;
                self.has_left[top] = true;
                let c = self.counts[top];
                self.counts[self.depth] = c - c / 2;
                self.has_left[self.depth] = false;
                self.depth += 1;
                return;
            }
            let lv = self.left_val[top];
            for m in 0..M {
                val[m] = combine(lv[m], val[m]);
            }
            self.depth -= 1;
        }
        self.result = val;
    }

    #[inline]
    fn finish(self) -> [Pair; M] {
        self.result
    }
}

/// Single-block Knuth TwoSum + min/max for finite slices (`xs` non-empty).
#[inline]
fn block_sum_minmax(xs: &[f64]) -> (Pair, f64, f64) {
    let mut s = xs[0];
    let mut c = 0.0_f64;
    let mut lo_v = xs[0];
    let mut hi_v = xs[0];
    for &x in &xs[1..] {
        knuth_step(&mut s, &mut c, x);
        if x < lo_v {
            lo_v = x;
        }
        if x > hi_v {
            hi_v = x;
        }
    }
    (Pair { s, c }, lo_v, hi_v)
}

/// Four-block lockstep Knuth TwoSum + min/max returning the 4 individual block pairs so
/// `TreeReducer` combines them in exact `left = count / 2` order for any total block count.
#[inline(never)]
fn block_sum_minmax_4(xs: &[f64], lo: usize) -> ([Pair; 4], f64, f64) {
    let b0 = &xs[lo..lo + BLOCK];
    let b1 = &xs[lo + BLOCK..lo + 2 * BLOCK];
    let b2 = &xs[lo + 2 * BLOCK..lo + 3 * BLOCK];
    let b3 = &xs[lo + 3 * BLOCK..lo + 4 * BLOCK];
    let mut s0 = [b0[0], b1[0]];
    let mut c0 = [0.0_f64; 2];
    let mut s1 = [b2[0], b3[0]];
    let mut c1 = [0.0_f64; 2];
    for k in 1..BLOCK {
        knuth_step(&mut s0[0], &mut c0[0], b0[k]);
        knuth_step(&mut s0[1], &mut c0[1], b1[k]);
        knuth_step(&mut s1[0], &mut c1[0], b2[k]);
        knuth_step(&mut s1[1], &mut c1[1], b3[k]);
    }
    let mut min0 = [b0[0], b1[0]];
    let mut max0 = [b0[0], b1[0]];
    let mut min1 = [b2[0], b3[0]];
    let mut max1 = [b2[0], b3[0]];
    for k in 1..BLOCK {
        let x0 = b0[k];
        let x1 = b1[k];
        let x2 = b2[k];
        let x3 = b3[k];
        if x0 < min0[0] {
            min0[0] = x0;
        }
        if x1 < min0[1] {
            min0[1] = x1;
        }
        if x2 < min1[0] {
            min1[0] = x2;
        }
        if x3 < min1[1] {
            min1[1] = x3;
        }
        if x0 > max0[0] {
            max0[0] = x0;
        }
        if x1 > max0[1] {
            max0[1] = x1;
        }
        if x2 > max1[0] {
            max1[0] = x2;
        }
        if x3 > max1[1] {
            max1[1] = x3;
        }
    }
    let mn0 = if min0[0] < min0[1] { min0[0] } else { min0[1] };
    let mn1 = if min1[0] < min1[1] { min1[0] } else { min1[1] };
    let mn = if mn0 < mn1 { mn0 } else { mn1 };
    let mx0 = if max0[0] > max0[1] { max0[0] } else { max0[1] };
    let mx1 = if max1[0] > max1[1] { max1[0] } else { max1[1] };
    let mx = if mx0 > mx1 { mx0 } else { mx1 };
    let ps = [
        Pair { s: s0[0], c: c0[0] },
        Pair { s: s0[1], c: c0[1] },
        Pair { s: s1[0], c: c1[0] },
        Pair { s: s1[1], c: c1[1] },
    ];
    (ps, mn, mx)
}

fn reduce_sum_minmax(xs: &[f64]) -> (Pair, f64, f64) {
    let n = xs.len();
    let blocks = n.div_ceil(BLOCK);
    let mut red = TreeReducer::<1>::new(blocks);
    let mut mn = xs[0];
    let mut mx = xs[0];
    let mut lo = 0usize;
    while lo + 4 * BLOCK <= n {
        let (ps, bmn, bmx) = block_sum_minmax_4(xs, lo);
        for p in ps {
            red.push([p]);
        }
        if bmn < mn {
            mn = bmn;
        }
        if bmx > mx {
            mx = bmx;
        }
        lo += 4 * BLOCK;
    }
    while lo < n {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        let (p, bmn, bmx) = block_sum_minmax(&xs[lo..hi]);
        red.push([p]);
        if bmn < mn {
            mn = bmn;
        }
        if bmx > mx {
            mx = bmx;
        }
        lo = hi;
    }
    (red.finish()[0], mn, mx)
}

/// Fused single-block scaled squared sums for both `r` (`d2 == 1.0`) and `r - mean` (`d2 == 1.0`).
#[inline]
fn block_dual_1(xs: &[f64], mean: f64, d1_r: f64, d1_d: f64) -> (Pair, Pair) {
    // Peel k = 0: every squared term is >= +0.0, so after k = 0 `(s, c) = (u0, +0.0)`.
    let x0 = xs[0];
    let yr0 = x0 * d1_r;
    let yd0 = (x0 - mean) * d1_d;
    let mut sr = yr0 * yr0;
    let mut cr = 0.0_f64;
    let mut sd = yd0 * yd0;
    let mut cd = 0.0_f64;
    let mut k = 1usize;
    let len = xs.len();
    while k < len {
        if sr >= 4.0 && sd >= 4.0 {
            break;
        }
        let x = xs[k];
        let yr = x * d1_r;
        let yd = (x - mean) * d1_d;
        neumaier_step_nonneg(&mut sr, &mut cr, yr * yr);
        neumaier_step_nonneg(&mut sd, &mut cd, yd * yd);
        k += 1;
    }
    while k < len {
        let x = xs[k];
        let yr = x * d1_r;
        let yd = (x - mean) * d1_d;
        fast_two_sum_step(&mut sr, &mut cr, yr * yr);
        fast_two_sum_step(&mut sd, &mut cd, yd * yd);
        k += 1;
    }
    (Pair { s: sr, c: cr }, Pair { s: sd, c: cd })
}

/// Four-block L1-hot dual norm2 leaf: splits `rms` and `std_dev` into two back-to-back loops
/// over the 8 KiB L1-resident tile so all accumulators stay in XMM0..XMM15 with zero spills,
/// returning all 4 individual `(pr, pd)` block pairs for `TreeReducer`.
#[inline(never)]
fn block_dual_4(xs: &[f64], lo: usize, mean: f64, d1_r: f64, d1_d: f64) -> ([Pair; 4], [Pair; 4]) {
    let b0 = &xs[lo..lo + BLOCK];
    let b1 = &xs[lo + BLOCK..lo + 2 * BLOCK];
    let b2 = &xs[lo + 2 * BLOCK..lo + 3 * BLOCK];
    let b3 = &xs[lo + 3 * BLOCK..lo + 4 * BLOCK];
    let pr = {
        let mut sr0 = [(b0[0] * d1_r) * (b0[0] * d1_r), (b1[0] * d1_r) * (b1[0] * d1_r)];
        let mut cr0 = [0.0_f64; 2];
        let mut sr1 = [(b2[0] * d1_r) * (b2[0] * d1_r), (b3[0] * d1_r) * (b3[0] * d1_r)];
        let mut cr1 = [0.0_f64; 2];
        let mut k = 1usize;
        while k < BLOCK {
            if sr0[0] >= 4.0 && sr0[1] >= 4.0 && sr1[0] >= 4.0 && sr1[1] >= 4.0 {
                break;
            }
            let yr0 = b0[k] * d1_r;
            let yr1 = b1[k] * d1_r;
            let yr2 = b2[k] * d1_r;
            let yr3 = b3[k] * d1_r;
            neumaier_step_nonneg(&mut sr0[0], &mut cr0[0], yr0 * yr0);
            neumaier_step_nonneg(&mut sr0[1], &mut cr0[1], yr1 * yr1);
            neumaier_step_nonneg(&mut sr1[0], &mut cr1[0], yr2 * yr2);
            neumaier_step_nonneg(&mut sr1[1], &mut cr1[1], yr3 * yr3);
            k += 1;
        }
        while k < BLOCK {
            let yr0 = b0[k] * d1_r;
            let yr1 = b1[k] * d1_r;
            let yr2 = b2[k] * d1_r;
            let yr3 = b3[k] * d1_r;
            fast_two_sum_step(&mut sr0[0], &mut cr0[0], yr0 * yr0);
            fast_two_sum_step(&mut sr0[1], &mut cr0[1], yr1 * yr1);
            fast_two_sum_step(&mut sr1[0], &mut cr1[0], yr2 * yr2);
            fast_two_sum_step(&mut sr1[1], &mut cr1[1], yr3 * yr3);
            k += 1;
        }
        [
            Pair { s: sr0[0], c: cr0[0] },
            Pair { s: sr0[1], c: cr0[1] },
            Pair { s: sr1[0], c: cr1[0] },
            Pair { s: sr1[1], c: cr1[1] },
        ]
    };
    let pd = {
        let mut sd0 =
            [((b0[0] - mean) * d1_d) * ((b0[0] - mean) * d1_d), ((b1[0] - mean) * d1_d) * ((b1[0] - mean) * d1_d)];
        let mut cd0 = [0.0_f64; 2];
        let mut sd1 =
            [((b2[0] - mean) * d1_d) * ((b2[0] - mean) * d1_d), ((b3[0] - mean) * d1_d) * ((b3[0] - mean) * d1_d)];
        let mut cd1 = [0.0_f64; 2];
        let mut k = 1usize;
        while k < BLOCK {
            if sd0[0] >= 4.0 && sd0[1] >= 4.0 && sd1[0] >= 4.0 && sd1[1] >= 4.0 {
                break;
            }
            let yd0 = (b0[k] - mean) * d1_d;
            let yd1 = (b1[k] - mean) * d1_d;
            let yd2 = (b2[k] - mean) * d1_d;
            let yd3 = (b3[k] - mean) * d1_d;
            neumaier_step_nonneg(&mut sd0[0], &mut cd0[0], yd0 * yd0);
            neumaier_step_nonneg(&mut sd0[1], &mut cd0[1], yd1 * yd1);
            neumaier_step_nonneg(&mut sd1[0], &mut cd1[0], yd2 * yd2);
            neumaier_step_nonneg(&mut sd1[1], &mut cd1[1], yd3 * yd3);
            k += 1;
        }
        while k < BLOCK {
            let yd0 = (b0[k] - mean) * d1_d;
            let yd1 = (b1[k] - mean) * d1_d;
            let yd2 = (b2[k] - mean) * d1_d;
            let yd3 = (b3[k] - mean) * d1_d;
            fast_two_sum_step(&mut sd0[0], &mut cd0[0], yd0 * yd0);
            fast_two_sum_step(&mut sd0[1], &mut cd0[1], yd1 * yd1);
            fast_two_sum_step(&mut sd1[0], &mut cd1[0], yd2 * yd2);
            fast_two_sum_step(&mut sd1[1], &mut cd1[1], yd3 * yd3);
            k += 1;
        }
        [
            Pair { s: sd0[0], c: cd0[0] },
            Pair { s: sd0[1], c: cd0[1] },
            Pair { s: sd1[0], c: cd1[0] },
            Pair { s: sd1[1], c: cd1[1] },
        ]
    };
    (pr, pd)
}

fn reduce_dual_sq_scale1(xs: &[f64], mean: f64, d1_r: f64, d1_d: f64) -> (Pair, Pair) {
    let n = xs.len();
    let blocks = n.div_ceil(BLOCK);
    let mut red = TreeReducer::<2>::new(blocks);
    let mut lo = 0usize;
    while lo + 4 * BLOCK <= n {
        let (pr, pd) = block_dual_4(xs, lo, mean, d1_r, d1_d);
        for b in 0..4 {
            red.push([pr[b], pd[b]]);
        }
        lo += 4 * BLOCK;
    }
    while lo < n {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        let (pr, pd) = block_dual_1(&xs[lo..hi], mean, d1_r, d1_d);
        red.push([pr, pd]);
        lo = hi;
    }
    let out = red.finish();
    (out[0], out[1])
}

/// Zero-allocation two-step-scaled squared sum of `r[i] - mean` for extreme exponents (`d2 != 1.0`).
fn tree_dev_sq_two_step(xs: &[f64], mean: f64, d1: f64, d2: f64, first: usize, count: usize) -> Pair {
    let n = xs.len();
    let lo = first * BLOCK;
    if count == 1 {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        let mut s = -0.0_f64;
        let mut c = -0.0_f64;
        for &x in &xs[lo..hi] {
            let y = (x - mean) * d1 * d2;
            neumaier_step(&mut s, &mut c, y * y);
        }
        return Pair { s, c };
    }
    let left = count / 2;
    let a = tree_dev_sq_two_step(xs, mean, d1, d2, first, left);
    let b = tree_dev_sq_two_step(xs, mean, d1, d2, first + left, count - left);
    combine(a, b)
}

/// Streaming `BLOCK = 256` summary accumulator computing `(mean, min, max)` while residuals are
/// emitted in L1-resident blocks, producing bit-identical `ResidualStats` to [`ResidualStats::of`].
pub(crate) struct SummaryAccum {
    reducer: TreeReducer<1>,
    min: f64,
    max: f64,
    have: bool,
}

impl SummaryAccum {
    /// Creates an accumulator expecting `n` residuals pushed in exact `BLOCK = 256` chunks
    /// (with only the final chunk shorter than `BLOCK`).
    pub(crate) fn new(n: usize) -> Self {
        Self { reducer: TreeReducer::<1>::new(n.div_ceil(BLOCK)), min: 0.0, max: 0.0, have: false }
    }

    /// Pushes one non-empty residual block (`1..=BLOCK` elements).
    #[inline]
    pub(crate) fn push_block(&mut self, xs: &[f64]) {
        let (p, bmn, bmx) = block_sum_minmax(xs);
        self.reducer.push([p]);
        if self.have {
            if bmn < self.min {
                self.min = bmn;
            }
            if bmx > self.max {
                self.max = bmx;
            }
        } else {
            self.min = bmn;
            self.max = bmx;
            self.have = true;
        }
    }

    /// Completes `ResidualStats` using the accumulated `(sum, min, max)` and `r`.
    pub(crate) fn finish(self, r: &[f64]) -> Result<ResidualStats, FitError> {
        let n = r.len();
        if n == 0 {
            return Err(FitError::Num(NumError::EmptyInput { op: "red.mean" }));
        }
        finish_stats_from_summary(r, self.reducer.finish()[0], self.min, self.max)
    }
}

fn finish_stats_from_summary(r: &[f64], sum_pair: Pair, mut min: f64, mut max: f64) -> Result<ResidualStats, FitError> {
    let n = r.len();
    // If any input was non-finite or a Knuth intermediate `t - s` overflowed near `f64::MAX`,
    // delegate to exact `red::mean` (preserves exact lowest-index NaN/Inf reporting and handles
    // extreme cancellative inputs like `[f64::MAX, -1e308]`).
    let mean = if sum_pair.s.is_finite() && sum_pair.c.is_finite() {
        let sum = if sum_pair.c == 0.0 { sum_pair.s } else { sum_pair.s + sum_pair.c };
        if sum.is_finite() {
            sum / (n as f64)
        } else {
            red::mean(r)?
        }
    } else {
        red::mean(r)?
    };
    // Resolve signed-zero total order (`+0.0 > -0.0`) when an extremum is zero.
    if max == 0.0 {
        max = if r.iter().any(|x| x.to_bits() == 0) { 0.0 } else { -0.0 };
    }
    if min == 0.0 {
        min = if r.iter().any(|x| x.to_bits() == (-0.0_f64).to_bits()) { -0.0 } else { 0.0 };
    }
    ResidualStats::of_with_summary(r, mean, min, max)
}

impl ResidualStats {
    /// The width of the zone of a minimum-zone fit of `p`, from its residuals: their range, or for a 3D
    /// line, whose residuals are distances from the axis, the diameter `2 max` of the cylinder. The zone of
    /// a cone, an ellipse, a slot, a rectangle and a given curve (a polyline) lies evenly about the feature: twice the largest residual
    /// without its sign.
    pub fn zone_width(&self, p: Primitive) -> f64 {
        if p == Primitive::Line3 {
            2.0 * self.max
        } else if matches!(
            p,
            Primitive::Cone | Primitive::Ellipse | Primitive::Slot | Primitive::Rectangle | Primitive::Polyline
        ) {
            2.0 * if self.max > -self.min { self.max } else { -self.min }
        } else {
            self.max - self.min
        }
    }

    /// Statistics of `r`. An empty slice is [`FitError::Num`] (`EmptyInput`); a NaN or
    /// infinity, or an overflow, is [`FitError::Num`].
    pub fn of(r: &[f64]) -> Result<ResidualStats, FitError> {
        if r.is_empty() {
            return Err(FitError::Num(NumError::EmptyInput { op: "red.mean" }));
        }
        let (sum_pair, min, max) = reduce_sum_minmax(r);
        finish_stats_from_summary(r, sum_pair, min, max)
    }

    /// Computes `rms` and `std_dev` in one zero-allocation pass given precomputed bit-exact
    /// `(mean, min, max)` over a non-empty finite slice `r`.
    pub(crate) fn of_with_summary(r: &[f64], mean: f64, min: f64, max: f64) -> Result<ResidualStats, FitError> {
        let n = r.len();
        let sqrt_n = f::sqrt(n as f64)?;
        let m_r = abs_max_finite(min, max);
        if m_r == 0.0 {
            let _ = finite(max - mean)?;
            let _ = finite(min - mean)?;
            return Ok(ResidualStats { n, rms: 0.0, max, min, mean, std_dev: 0.0 });
        }
        let e_r = exponent(m_r);
        let (d1_r, d2_r) = pow2_scale_factors(e_r);
        let d_hi = max - mean;
        let d_lo = min - mean;
        if d_hi.is_finite() && d_lo.is_finite() && d2_r == 1.0 {
            let m_d = abs_max_finite(d_lo, d_hi);
            if m_d == 0.0 {
                let rms = finite(red::norm2(r)? / sqrt_n)?;
                return Ok(ResidualStats { n, rms, max, min, mean, std_dev: 0.0 });
            }
            let e_d = exponent(m_d);
            let (d1_d, d2_d) = pow2_scale_factors(e_d);
            if d2_d == 1.0 {
                let (pair_r, pair_d) = reduce_dual_sq_scale1(r, mean, d1_r, d1_d);
                let s_r = finish_pair("red.norm2", pair_r)?;
                let norm2_r = finish_norm2(s_r, e_r)?;
                let rms = finite(norm2_r / sqrt_n)?;
                let s_d = finish_pair("red.norm2", pair_d)?;
                let norm2_d = finish_norm2(s_d, e_d)?;
                let std_dev = finite(norm2_d / sqrt_n)?;
                return Ok(ResidualStats { n, rms, max, min, mean, std_dev });
            }
        }
        // Extreme scale (`d2 != 1.0`) or `x - mean` overflow: preserve exact error priority (`rms` before `dev`).
        let rms = finite(red::norm2(r)? / sqrt_n)?;
        let d_hi = finite(d_hi)?;
        let d_lo = finite(d_lo)?;
        let m_d = abs_max_finite(d_lo, d_hi);
        let std_dev = if m_d == 0.0 {
            0.0
        } else {
            let e_d = exponent(m_d);
            let (d1_d, d2_d) = pow2_scale_factors(e_d);
            let pair_d = tree_dev_sq_two_step(r, mean, d1_d, d2_d, 0, n.div_ceil(BLOCK));
            let s_d = finish_pair("red.norm2", pair_d)?;
            let norm2_d = finish_norm2(s_d, e_d)?;
            finite(norm2_d / sqrt_n)?
        };
        Ok(ResidualStats { n, rms, max, min, mean, std_dev })
    }
}

/// Why a fit stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// A direct (non-iterative) method.
    ClosedForm,
    /// `fid_solv::nlls`: the residuals are exactly zero.
    ZeroResidual,
    /// `fid_solv::nlls`: the gradient test held.
    Gradient,
    /// `fid_solv::nlls`: the step test held.
    Step,
    /// `fid_solv::nlls`: the cost test held.
    Cost,
    /// An exchange or active-set method found no improving exchange (minimum zone,
    /// envelope).
    Exchange,
}

impl StopReason {
    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            StopReason::ClosedForm => "closed_form",
            StopReason::ZeroResidual => "zero_residual",
            StopReason::Gradient => "gradient",
            StopReason::Step => "step",
            StopReason::Cost => "cost",
            StopReason::Exchange => "exchange",
        }
    }
}

impl From<NllsStop> for StopReason {
    fn from(s: NllsStop) -> Self {
        match s {
            NllsStop::ZeroResidual => StopReason::ZeroResidual,
            NllsStop::Gradient => StopReason::Gradient,
            NllsStop::Step => StopReason::Step,
            NllsStop::Cost => StopReason::Cost,
        }
    }
}

/// Solver diagnostics of a fit (REQ-KRN.LSQ.TRAIT-006).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitDiagnostics {
    /// Norm of the objective gradient at the solution (in the fit's internal scaled units).
    pub grad_norm: f64,
    /// Numerical rank of the Jacobian (or of the design matrix of a direct method).
    pub rank: usize,
    /// Condition estimate of that matrix (`+inf` when singular or beyond range).
    pub cond: f64,
    /// Accepted iterations (0 for a direct method).
    pub iterations: usize,
    pub stop: StopReason,
}

impl FitDiagnostics {
    /// The diagnostics of a converged `fid_solv::nlls` run.
    pub fn from_nlls(r: &NllsResult) -> FitDiagnostics {
        FitDiagnostics {
            grad_norm: r.grad_norm,
            rank: r.rank,
            cond: r.cond,
            iterations: r.iterations,
            stop: r.stop_reason.into(),
        }
    }
}

/// Evidence that a result is optimal, for methods that produce it (minimum zone, envelope):
/// the indices of the supporting points and the remaining optimality gap (metres).
#[derive(Debug, Clone, PartialEq)]
pub struct Certificate {
    pub support: Vec<usize>,
    pub gap: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats_reference(r: &[f64]) -> Result<ResidualStats, FitError> {
        let n = r.len();
        let mean = red::mean(r)?;
        let mut min = r[0];
        let mut max = r[0];
        for &x in &r[1..] {
            if x.total_cmp(&min).is_lt() {
                min = x;
            }
            if x.total_cmp(&max).is_gt() {
                max = x;
            }
        }
        let sqrt_n = f::sqrt(n as f64)?;
        let rms = finite(red::norm2(r)? / sqrt_n)?;
        let mut dev = Vec::with_capacity(n);
        for &x in r {
            dev.push(finite(x - mean)?);
        }
        let std_dev = finite(red::norm2(&dev)? / sqrt_n)?;
        Ok(ResidualStats { n, rms, max, min, mean, std_dev })
    }

    fn assert_stats_bit_eq(a: &ResidualStats, b: &ResidualStats) {
        assert_eq!(a.n, b.n);
        assert_eq!(a.rms.to_bits(), b.rms.to_bits(), "rms mismatch: {} vs {}", a.rms, b.rms);
        assert_eq!(a.max.to_bits(), b.max.to_bits(), "max mismatch: {} vs {}", a.max, b.max);
        assert_eq!(a.min.to_bits(), b.min.to_bits(), "min mismatch: {} vs {}", a.min, b.min);
        assert_eq!(a.mean.to_bits(), b.mean.to_bits(), "mean mismatch: {} vs {}", a.mean, b.mean);
        assert_eq!(a.std_dev.to_bits(), b.std_dev.to_bits(), "std_dev mismatch: {} vs {}", a.std_dev, b.std_dev);
    }

    fn synth_vals(n: usize, seed: u64, scale: f64, offset: f64) -> Vec<f64> {
        let mut st = seed;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            st = st.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = st;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            let u = 2.0 * ((z >> 11) as f64 * (1.0 / ((1u64 << 53) as f64))) - 1.0;
            out.push(offset + scale * u);
        }
        out
    }

    #[test]
    fn residual_stats_bit_identical_across_block_boundaries() {
        for &n in &[1usize, 2, 3, 255, 256, 257, 511, 512, 513, 768, 1023, 1024, 1025, 2500] {
            let xs = synth_vals(n, 0xA11CE_u64.wrapping_add(n as u64), 1e-4, 3e-5);
            let got = ResidualStats::of(&xs);
            let expected = stats_reference(&xs);
            assert!(got.is_ok() && expected.is_ok(), "n={n}: got={got:?}, expected={expected:?}");
            if let (Ok(g), Ok(e)) = (got, expected) {
                assert_stats_bit_eq(&g, &e);
            }
        }
    }

    #[test]
    fn residual_stats_bit_identical_on_extremes_signed_zeros_and_errors() {
        let cases: Vec<Vec<f64>> = vec![
            vec![0.0; 1025],
            vec![-0.0; 1025],
            {
                let mut v = vec![-0.0; 513];
                v[300] = 0.0;
                v
            },
            vec![42.25; 1030],
            synth_vals(1100, 17, 1e-315, 0.0),
            synth_vals(1100, 19, 1e300, 0.0),
            vec![f64::MAX, -1.0e308, 0.0, 1.0],
        ];
        for (idx, xs) in cases.iter().enumerate() {
            let got = ResidualStats::of(xs);
            let expected = stats_reference(xs);
            assert_eq!(got.is_ok(), expected.is_ok(), "case {idx}: got={got:?}, expected={expected:?}");
            if let (Ok(g), Ok(e)) = (got, expected) {
                assert_stats_bit_eq(&g, &e);
            }
        }
        // Empty input and lowest-index NaN/Inf reporting must match `red::mean`.
        assert_eq!(ResidualStats::of(&[]), stats_reference(&[]));
        let mut with_nan = synth_vals(1100, 23, 1.0, 0.0);
        with_nan[777] = f64::NAN;
        with_nan[900] = f64::INFINITY;
        assert_eq!(ResidualStats::of(&with_nan), stats_reference(&with_nan));
        let mut with_inf = synth_vals(1100, 29, 1.0, 0.0);
        with_inf[512] = f64::NEG_INFINITY;
        assert_eq!(ResidualStats::of(&with_inf), stats_reference(&with_inf));
    }
}
