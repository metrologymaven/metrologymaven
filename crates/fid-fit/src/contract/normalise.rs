//! Centring and isotropic scaling with an exact inverse map (REQ-KRN.LSQ.TRAIT-003).
//!
//! # Pinned rule
//!
//! For a view of `n >= 1` points:
//!
//! 1. **Centroid.** `c_k = red::mean(column k)` for `k = 0, 1, 2`, each column gathered in
//!    point order.
//! 2. **Centred data.** `d[3i + k] = x[3i + k] - c_k` (one subtraction).
//! 3. **RMS distance.** `rms = red::norm2(d) / f::sqrt(n)` over the whole interleaved buffer
//!    `d` (so `rms^2` is the mean squared distance to the centroid).
//! 4. **Scale.** `s = 2^e` with `2^e <= rms < 2^(e + 1)` (the binary exponent of `rms`,
//!    subnormal values included); `s = 1` when `rms == 0`. The scale is the RMS distance
//!    rounded down to a power of two, so the scaled data has RMS distance in `[1, 2)` and
//!    scaling and unscaling are exact.
//! 5. **Forward map.** `q = (x - c) / s` per coordinate; lengths `l / s`.
//! 6. **Inverse map.** `x = q * s + c` per coordinate (a product and a sum, no FMA); lengths
//!    `l * s`; directions, angles, spline knots and degrees unchanged.
//!
//! Dividing or multiplying by a power of two is exact unless the result leaves the normal
//! range, so the only roundings are the centring subtraction and the final addition: a round
//! trip `x -> q -> x'` is within one rounding of each, and exact whenever `x - c` is exact
//! (for example when `x` and `c` are within a factor of 2, Sterbenz).
//!
//! Errors: an empty view is [`FitError::TooFewPoints`]; an overflowing mean, difference or
//! norm is [`FitError::Num`]; allocation failure is [`FitError::Num`] with detail
//! `allocation_failed`.

use fid_num::{f, red, NumError};

use super::error::{alloc, FitError};
use super::points::PointsView;
use super::primitive::{FittedFeature, V2, V3};

const OP: &str = "fit.normalise";

/// The centring-and-scaling map of one point set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Normalisation {
    centroid: V3,
    exp: i32,
}

/// A centred and scaled copy of a point set with its map.
#[derive(Debug, Clone, PartialEq)]
pub struct Centred {
    map: Normalisation,
    xyz: Vec<f64>,
}

const BLOCK: usize = red::BLOCK;

/// `2^k` for `k` in `[-1074, 1023]` (subnormal below `-1022`), exact.
#[inline]
pub(crate) fn pow2(k: i32) -> f64 {
    if k >= -1022 {
        f64::from_bits(((k + 1023) as u64) << 52)
    } else {
        f64::from_bits(1u64 << (k + 1074))
    }
}

/// Exponent `e` with `2^e <= m < 2^(e + 1)`, for finite `m > 0` (subnormals included).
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

fn finite(x: f64) -> Result<f64, FitError> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(FitError::Num(NumError::Infinite { op: OP, index: None }))
    }
}

#[derive(Clone, Copy)]
struct Pair {
    s: f64,
    c: f64,
}

#[inline]
fn knuth_step(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    let v = t - *s;
    *c += (*s - (t - v)) + (x - v);
    *s = t;
}

#[inline]
fn combine_pair(a: Pair, b: Pair) -> Pair {
    let s = a.s + b.s;
    let cond = a.s.abs() >= b.s.abs();
    let hi = if cond { a.s } else { b.s };
    let lo = if cond { b.s } else { a.s };
    let e = (hi - s) + lo;
    Pair { s, c: (a.c + b.c) + e }
}

struct TreeReducer3 {
    counts: [usize; 32],
    left_val: [[Pair; 3]; 32],
    has_left: [bool; 32],
    depth: usize,
    result: [Pair; 3],
}

impl TreeReducer3 {
    fn new(blocks: usize) -> Self {
        let mut counts = [0usize; 32];
        counts[0] = blocks;
        Self {
            counts,
            left_val: [[Pair { s: 0.0, c: 0.0 }; 3]; 32],
            has_left: [false; 32],
            depth: 1,
            result: [Pair { s: 0.0, c: 0.0 }; 3],
        }
    }

    #[inline]
    fn push(&mut self, mut val: [Pair; 3]) {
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
            for m in 0..3 {
                val[m] = combine_pair(lv[m], val[m]);
            }
            self.depth -= 1;
        }
        self.result = val;
    }

    #[inline]
    fn finish(self) -> [Pair; 3] {
        self.result
    }
}

#[inline]
fn finish_pair_opt(p: Pair) -> Option<f64> {
    if !p.s.is_finite() || !p.c.is_finite() {
        return None;
    }
    let r = if p.c == 0.0 { p.s } else { p.s + p.c };
    if r.is_finite() {
        Some(r)
    } else {
        None
    }
}

#[inline]
fn block_centroid_1(xyz: &[f64]) -> [Pair; 3] {
    let mut sx = xyz[0];
    let mut cx = 0.0_f64;
    let mut sy = xyz[1];
    let mut cy = 0.0_f64;
    let mut sz = xyz[2];
    let mut cz = 0.0_f64;
    for p in xyz[3..].chunks_exact(3) {
        knuth_step(&mut sx, &mut cx, p[0]);
        knuth_step(&mut sy, &mut cy, p[1]);
        knuth_step(&mut sz, &mut cz, p[2]);
    }
    [Pair { s: sx, c: cx }, Pair { s: sy, c: cy }, Pair { s: sz, c: cz }]
}

#[inline(never)]
fn block_centroid_4(xyz: &[f64], lo_pt: usize) -> [[Pair; 4]; 3] {
    let b0 = &xyz[3 * lo_pt..3 * (lo_pt + BLOCK)];
    let b1 = &xyz[3 * (lo_pt + BLOCK)..3 * (lo_pt + 2 * BLOCK)];
    let b2 = &xyz[3 * (lo_pt + 2 * BLOCK)..3 * (lo_pt + 3 * BLOCK)];
    let b3 = &xyz[3 * (lo_pt + 3 * BLOCK)..3 * (lo_pt + 4 * BLOCK)];
    let mut out = [[Pair { s: 0.0, c: 0.0 }; 4]; 3];
    for (coord, dst) in out.iter_mut().enumerate() {
        let mut s0 = [b0[coord], b1[coord]];
        let mut c0 = [0.0_f64; 2];
        let mut s1 = [b2[coord], b3[coord]];
        let mut c1 = [0.0_f64; 2];
        for k in 1..BLOCK {
            let p = 3 * k + coord;
            knuth_step(&mut s0[0], &mut c0[0], b0[p]);
            knuth_step(&mut s0[1], &mut c0[1], b1[p]);
            knuth_step(&mut s1[0], &mut c1[0], b2[p]);
            knuth_step(&mut s1[1], &mut c1[1], b3[p]);
        }
        *dst = [
            Pair { s: s0[0], c: c0[0] },
            Pair { s: s0[1], c: c0[1] },
            Pair { s: s1[0], c: c1[0] },
            Pair { s: s1[1], c: c1[1] },
        ];
    }
    out
}

/// Zero-allocation exact centroid reduction over interleaved `xyz`, bit-identical to
/// `[red::mean(col_0), red::mean(col_1), red::mean(col_2)]`. Returns `None` if any intermediate
/// overflows so the caller falls back to `red::mean`.
pub(crate) fn reduce_centroid_opt(xyz: &[f64], n: usize) -> Option<V3> {
    if n == 0 || xyz.len() != 3 * n {
        return None;
    }
    let blocks = n.div_ceil(BLOCK);
    let mut reducer = TreeReducer3::new(blocks);
    let mut lo = 0usize;
    while lo + 4 * BLOCK <= n {
        let ps = block_centroid_4(xyz, lo);
        for b in 0..4 {
            reducer.push([ps[0][b], ps[1][b], ps[2][b]]);
        }
        lo += 4 * BLOCK;
    }
    while lo < n {
        let hi = if n - lo < BLOCK { n } else { lo + BLOCK };
        reducer.push(block_centroid_1(&xyz[3 * lo..3 * hi]));
        lo = hi;
    }
    let pairs = reducer.finish();
    let sx = finish_pair_opt(pairs[0])?;
    let sy = finish_pair_opt(pairs[1])?;
    let sz = finish_pair_opt(pairs[2])?;
    let nf = n as f64;
    Some([sx / nf, sy / nf, sz / nf])
}

/// Fast `O(min(n, 256))` scale-exponent probe so a fused second pass can compute exact
/// `q = (x - c) * 2^-exp` directly. Restricts `exp` to `[-1022, 1008]` so both `2^exp` and
/// `2^-exp` are normal powers of two and `red::norm2(&d)` cannot overflow.
pub(crate) fn probe_scale_exp(xyz: &[f64], n: usize, c: V3) -> Option<i32> {
    if n == 0 || xyz.len() != 3 * n {
        return None;
    }
    let step = if n > 256 { n / 256 } else { 1 };
    let mut max_abs = 0.0_f64;
    let mut i = 0usize;
    while i < n {
        let off = 3 * i;
        let dx = xyz[off] - c[0];
        let dy = xyz[off + 1] - c[1];
        let dz = xyz[off + 2] - c[2];
        if !(dx.is_finite() && dy.is_finite() && dz.is_finite()) {
            return None;
        }
        let ax = dx.abs();
        let ay = dy.abs();
        let az = dz.abs();
        if ax > max_abs {
            max_abs = ax;
        }
        if ay > max_abs {
            max_abs = ay;
        }
        if az > max_abs {
            max_abs = az;
        }
        i += step;
    }
    if max_abs == 0.0 || !max_abs.is_finite() {
        return None;
    }
    let e_m = exponent(max_abs);
    let (d1, d2) = if e_m > 1022 {
        (pow2(-1022), pow2(1022 - e_m))
    } else if e_m >= -1022 {
        (pow2(-e_m), 1.0)
    } else {
        (pow2(1022), pow2(-e_m - 1022))
    };
    let mut sum_sq = 0.0_f64;
    let mut count = 0usize;
    let mut j = 0usize;
    while j < n {
        let off = 3 * j;
        let ux = (xyz[off] - c[0]) * d1 * d2;
        let uy = (xyz[off + 1] - c[1]) * d1 * d2;
        let uz = (xyz[off + 2] - c[2]) * d1 * d2;
        sum_sq += ux * ux + uy * uy + uz * uz;
        count += 1;
        j += step;
    }
    let rms_scaled = f::sqrt(sum_sq / (count as f64)).ok()?;
    let rms = if e_m >= -1022 { rms_scaled * pow2(e_m) } else { rms_scaled * pow2(e_m + 1022) * pow2(-1022) };
    if rms == 0.0 || !rms.is_finite() {
        return None;
    }
    let exp = exponent(rms);
    if (-1022..=1008).contains(&exp) {
        Some(exp)
    } else {
        None
    }
}

impl Normalisation {
    /// The identity map (centroid 0, scale 1).
    pub const IDENTITY: Normalisation = Normalisation { centroid: [0.0; 3], exp: 0 };

    /// Constructs a normalisation map from an already-certified `(centroid, exp)` pair.
    #[inline]
    pub(crate) fn from_parts(centroid: V3, exp: i32) -> Self {
        Normalisation { centroid, exp }
    }

    /// The centroid `c` (metres).
    pub fn centroid(&self) -> V3 {
        self.centroid
    }

    /// The binary exponent `e` of the scale `s = 2^e`.
    pub fn scale_exp(&self) -> i32 {
        self.exp
    }

    /// The scale `s = 2^e` (metres per scaled unit).
    pub fn scale(&self) -> f64 {
        pow2(self.exp)
    }

    /// `(p - c) / s` per coordinate.
    pub fn forward(&self, p: V3) -> Result<V3, FitError> {
        let s = self.scale();
        let mut q = [0.0; 3];
        for ((qk, pk), ck) in q.iter_mut().zip(p).zip(self.centroid) {
            *qk = finite(finite(pk - ck)? / s)?;
        }
        Ok(q)
    }

    /// `q * s + c` per coordinate.
    pub fn inverse(&self, q: V3) -> Result<V3, FitError> {
        let s = self.scale();
        let mut p = [0.0; 3];
        for ((pk, qk), ck) in p.iter_mut().zip(q).zip(self.centroid) {
            *pk = finite(finite(qk * s)? + ck)?;
        }
        Ok(p)
    }

    /// The 2D inverse map, with the centroid's x and y.
    pub fn inverse2(&self, q: V2) -> Result<V2, FitError> {
        let s = self.scale();
        Ok([finite(finite(q[0] * s)? + self.centroid[0])?, finite(finite(q[1] * s)? + self.centroid[1])?])
    }

    /// A length in metres to scaled units: `l / s`.
    pub fn forward_length(&self, l: f64) -> Result<f64, FitError> {
        finite(l / self.scale())
    }

    /// A scaled length back to metres: `l * s`.
    pub fn inverse_length(&self, l: f64) -> Result<f64, FitError> {
        finite(l * self.scale())
    }

    /// Maps a feature fitted in scaled coordinates back to metres: positions by
    /// [`Normalisation::inverse`] ([`Normalisation::inverse2`] for 2D features), radii,
    /// lengths, widths, semi-axes and focal lengths by [`Normalisation::inverse_length`];
    /// directions, angles, knots and degrees unchanged.
    pub fn inverse_feature(&self, feat: &FittedFeature) -> Result<FittedFeature, FitError> {
        use FittedFeature as F;
        let p3 = |v: &V3| self.inverse(*v);
        let l = |x: &f64| self.inverse_length(*x);
        Ok(match feat {
            F::Point { c } => F::Point { c: p3(c)? },
            F::Line2 { p, d } => F::Line2 { p: self.inverse2(*p)?, d: *d },
            F::Line3 { p, d } => F::Line3 { p: p3(p)?, d: *d },
            F::Plane { p, n } => F::Plane { p: p3(p)?, n: *n },
            F::Circle2 { c, r } => F::Circle2 { c: self.inverse2(*c)?, r: l(r)? },
            F::Circle3 { c, n, r } => F::Circle3 { c: p3(c)?, n: *n, r: l(r)? },
            F::Sphere { c, r } => F::Sphere { c: p3(c)?, r: l(r)? },
            F::Cylinder { p, d, r } => F::Cylinder { p: p3(p)?, d: *d, r: l(r)? },
            F::Cone { apex, d, half_angle } => F::Cone { apex: p3(apex)?, d: *d, half_angle: *half_angle },
            F::Torus { c, n, major_r, minor_r } => {
                F::Torus { c: p3(c)?, n: *n, major_r: l(major_r)?, minor_r: l(minor_r)? }
            }
            F::Slot { c, n, d, length, width } => {
                F::Slot { c: p3(c)?, n: *n, d: *d, length: l(length)?, width: l(width)? }
            }
            F::Rectangle { c, n, d, length, width } => {
                F::Rectangle { c: p3(c)?, n: *n, d: *d, length: l(length)?, width: l(width)? }
            }
            F::Ellipse { c, n, d, a, b } => F::Ellipse { c: p3(c)?, n: *n, d: *d, a: l(a)?, b: l(b)? },
            F::Paraboloid { apex, d, focal } => F::Paraboloid { apex: p3(apex)?, d: *d, focal: l(focal)? },
            F::Polyline { vertices } => F::Polyline { vertices: self.map_points(vertices)? },
            F::Spline { degree, knots, control } => {
                let mut k = alloc(OP, knots.len())?;
                k.extend_from_slice(knots);
                F::Spline { degree: *degree, knots: k, control: self.map_points(control)? }
            }
        })
    }

    fn map_points(&self, src: &[V3]) -> Result<Vec<V3>, FitError> {
        let mut out = alloc(OP, src.len())?;
        for v in src {
            out.push(self.inverse(*v)?);
        }
        Ok(out)
    }
}

impl Centred {
    /// Constructs a `Centred` cloud from an already-certified `(map, xyz)` pair.
    #[inline]
    pub(crate) fn from_parts(map: Normalisation, xyz: Vec<f64>) -> Self {
        Centred { map, xyz }
    }

    /// Centres and scales `pts` by the pinned rule of the module documentation.
    pub fn new(pts: &PointsView<'_>) -> Result<Centred, FitError> {
        let n = pts.len();
        if n == 0 {
            return Err(FitError::TooFewPoints { n: 0, need: 1 });
        }
        let xyz = pts.xyz();
        let centroid = match reduce_centroid_opt(xyz, n) {
            Some(c) => c,
            None => {
                let mut col = alloc(OP, n)?;
                let mut c_out = [0.0; 3];
                for (k, c) in c_out.iter_mut().enumerate() {
                    col.clear();
                    col.extend(xyz.iter().skip(k).step_by(3).copied());
                    *c = red::mean(&col)?;
                }
                c_out
            }
        };
        let mut d = alloc(OP, xyz.len())?;
        let (cx, cy, cz) = (centroid[0], centroid[1], centroid[2]);
        for p in xyz.chunks_exact(3) {
            d.push(finite(p[0] - cx)?);
            d.push(finite(p[1] - cy)?);
            d.push(finite(p[2] - cz)?);
        }
        let rms = finite(red::norm2(&d)? / f::sqrt(n as f64)?)?;
        let exp = if rms == 0.0 { 0 } else { exponent(rms) };
        if exp != 0 {
            if (-1022..=1022).contains(&exp) {
                let inv_s = pow2(-exp);
                for x in d.iter_mut() {
                    *x *= inv_s;
                }
            } else {
                let s = pow2(exp);
                for x in d.iter_mut() {
                    *x /= s;
                }
            }
        }
        Ok(Centred { map: Normalisation { centroid, exp }, xyz: d })
    }

    /// The map.
    pub fn map(&self) -> &Normalisation {
        &self.map
    }

    /// The centred, scaled coordinates (same layout as [`PointsView::xyz`]).
    pub fn xyz(&self) -> &[f64] {
        &self.xyz
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.xyz.len() / 3
    }

    /// Whether there is no point (never true for a value built by [`Centred::new`]).
    pub fn is_empty(&self) -> bool {
        self.xyz.is_empty()
    }
}
