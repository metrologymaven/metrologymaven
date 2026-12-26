//! Exact-sign adaptive-precision planar geometric predicates (REQ-KRN.MZ.VOR-004).
//!
//! Follows Shewchuk (1997), "Adaptive Precision Floating-Point Arithmetic and Fast Robust
//! Geometric Predicates", built purely from IEEE-754 binary64 `+`, `-`, `*` without FMA
//! (`mul_add` is never used; two-product uses Dekker/Veltkamp splitting with `2^27 + 1`),
//! zero `unsafe`, zero heap allocation, and KNP-1 compliance.

/// Veltkamp/Dekker split constant: `2^27 + 1` for IEEE-754 binary64 (53-bit significand).
const SPLITTER: f64 = 134_217_729.0;

/// Half machine epsilon `eps = 2^-53` for IEEE-754 binary64 (Shewchuk 1997).
const EPS: f64 = 1.110_223_024_625_156_5e-16;
/// Shewchuk `ccwerrboundA` = `(3 + 16 * eps) * eps`.
const ORIENT2D_ERRBOUND_A: f64 = (3.0 + 16.0 * EPS) * EPS;
/// Shewchuk `iccerrboundA` = `(10 + 96 * eps) * eps`.
const INCIRCLE_ERRBOUND_A: f64 = (10.0 + 96.0 * EPS) * EPS;
/// Shewchuk `iccerrboundB` = `(4 + 48 * eps) * eps`.
const INCIRCLE_ERRBOUND_B: f64 = (4.0 + 48.0 * EPS) * EPS;

#[inline]
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let x = a + b;
    let b_virt = x - a;
    let a_virt = x - b_virt;
    let b_round = b - b_virt;
    let a_round = a - a_virt;
    (x, a_round + b_round)
}

#[inline]
fn two_diff(a: f64, b: f64) -> (f64, f64) {
    let x = a - b;
    let b_virt = a - x;
    let a_virt = x + b_virt;
    let b_round = b_virt - b;
    let a_round = a - a_virt;
    (x, a_round + b_round)
}

#[inline]
fn two_diff_tail(a: f64, b: f64, x: f64) -> f64 {
    let b_virt = a - x;
    let a_virt = x + b_virt;
    let b_round = b_virt - b;
    let a_round = a - a_virt;
    a_round + b_round
}

#[inline]
fn split(a: f64) -> (f64, f64) {
    let c = SPLITTER * a;
    let a_big = c - a;
    let a_hi = c - a_big;
    let a_lo = a - a_hi;
    (a_hi, a_lo)
}

/// Exact error-free product `a * b = x + y` using Dekker splitting (no FMA).
#[inline]
fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let x = a * b;
    let (a_hi, a_lo) = split(a);
    let (b_hi, b_lo) = split(b);
    let err1 = x - (a_hi * b_hi);
    let err2 = err1 - (a_lo * b_hi);
    let err3 = err2 - (a_hi * b_lo);
    let y = (a_lo * b_lo) - err3;
    (x, y)
}

#[inline]
fn two_one_diff(a1: f64, a0: f64, b: f64) -> (f64, f64, f64) {
    let (i, x0) = two_diff(a0, b);
    let (x2, x1) = two_sum(a1, i);
    (x2, x1, x0)
}

#[inline]
fn two_two_diff(a1: f64, a0: f64, b1: f64, b0: f64) -> [f64; 4] {
    let (j, r0, x0) = two_one_diff(a1, a0, b0);
    let (x3, x2, x1) = two_one_diff(j, r0, b1);
    [x0, x1, x2, x3]
}

/// Fixed-capacity non-overlapping floating-point expansion stored on the stack.
/// Components are ordered from smallest to largest magnitude (Shewchuk convention).
struct Expansion<const CAP: usize> {
    buf: [f64; CAP],
    len: usize,
}

impl<const CAP: usize> Expansion<CAP> {
    fn from_slice(src: &[f64]) -> Self {
        let mut buf = [0.0; CAP];
        let mut len = 0;
        for &v in src {
            if v != 0.0 && len < CAP {
                buf[len] = v;
                len += 1;
            }
        }
        Expansion { buf, len }
    }

    fn as_slice(&self) -> &[f64] {
        &self.buf[..self.len]
    }

    #[inline]
    fn estimate(&self) -> f64 {
        let mut s = 0.0_f64;
        for &v in &self.buf[..self.len] {
            s += v;
        }
        s
    }

    /// Exact sign of the expansion (`-1`, `0`, or `+1`).
    fn sign(&self) -> i8 {
        // Compress first to guarantee the most-significant non-zero component carries the true sign.
        let compressed = compress::<CAP>(self.as_slice());
        for &v in compressed.as_slice().iter().rev() {
            if v > 0.0 {
                return 1;
            }
            if v < 0.0 {
                return -1;
            }
        }
        0
    }
}

/// Shewchuk `fast_expansion_sum_zeroelim`: exact sum of two non-overlapping expansions.
fn expansion_sum_zeroelim<const CAP: usize>(e: &[f64], f: &[f64]) -> Expansion<CAP> {
    let mut out = [0.0; CAP];
    let mut h_idx = 0usize;

    let mut ei = 0usize;
    let mut fi = 0usize;

    let mut q = match (e.get(ei), f.get(fi)) {
        (Some(&ev), Some(&fv)) => {
            if (fv > ev) == (fv > -ev) {
                ei += 1;
                ev
            } else {
                fi += 1;
                fv
            }
        }
        (Some(&ev), None) => {
            ei += 1;
            ev
        }
        (None, Some(&fv)) => {
            fi += 1;
            fv
        }
        (None, None) => return Expansion { buf: out, len: 0 },
    };

    while ei < e.len() || fi < f.len() {
        let next = match (e.get(ei), f.get(fi)) {
            (Some(&ev), Some(&fv)) => {
                if (fv > ev) == (fv > -ev) {
                    ei += 1;
                    ev
                } else {
                    fi += 1;
                    fv
                }
            }
            (Some(&ev), None) => {
                ei += 1;
                ev
            }
            (None, Some(&fv)) => {
                fi += 1;
                fv
            }
            (None, None) => break,
        };
        let (q_new, hh) = two_sum(q, next);
        q = q_new;
        if hh != 0.0 && h_idx < CAP {
            out[h_idx] = hh;
            h_idx += 1;
        }
    }

    if q != 0.0 && h_idx < CAP {
        out[h_idx] = q;
        h_idx += 1;
    }

    Expansion { buf: out, len: h_idx }
}

/// Shewchuk `scale_expansion_zeroelim`: exact product of an expansion with a scalar `b`.
fn scale_expansion_zeroelim<const CAP: usize>(e: &[f64], b: f64) -> Expansion<CAP> {
    let mut out = [0.0; CAP];
    if e.is_empty() || b == 0.0 {
        return Expansion { buf: out, len: 0 };
    }
    let mut h_idx = 0usize;
    let (mut q, hh0) = two_prod(e[0], b);
    if hh0 != 0.0 && h_idx < CAP {
        out[h_idx] = hh0;
        h_idx += 1;
    }
    for &en in e.iter().skip(1) {
        let (p1, p0) = two_prod(en, b);
        let (sum, hh1) = two_sum(q, p0);
        if hh1 != 0.0 && h_idx < CAP {
            out[h_idx] = hh1;
            h_idx += 1;
        }
        let (q_new, hh2) = two_sum(p1, sum);
        q = q_new;
        if hh2 != 0.0 && h_idx < CAP {
            out[h_idx] = hh2;
            h_idx += 1;
        }
    }
    if q != 0.0 && h_idx < CAP {
        out[h_idx] = q;
        h_idx += 1;
    }
    Expansion { buf: out, len: h_idx }
}

/// Shewchuk `compress`: removes redundant overlaps while preserving exact sum.
fn compress<const CAP: usize>(e: &[f64]) -> Expansion<CAP> {
    let mut out = [0.0; CAP];
    if e.is_empty() {
        return Expansion { buf: out, len: 0 };
    }
    let mut tmp = [0.0; CAP];
    let mut bottom = e.len() - 1;
    let mut q = e[bottom];
    let mut top = bottom;
    for idx in (0..bottom).rev() {
        let (q_new, small) = two_sum(q, e[idx]);
        if small != 0.0 {
            tmp[top] = q_new;
            top -= 1;
            q = small;
        } else {
            q = q_new;
        }
    }
    tmp[top] = q;

    let mut h_idx = 0usize;
    let mut q2 = tmp[top];
    for &v in tmp.iter().take(bottom + 1).skip(top + 1) {
        let (q_new, small) = two_sum(v, q2);
        if small != 0.0 && h_idx < CAP {
            out[h_idx] = small;
            h_idx += 1;
        }
        q2 = q_new;
    }
    if q2 != 0.0 && h_idx < CAP {
        out[h_idx] = q2;
        h_idx += 1;
    }
    bottom = h_idx;
    Expansion { buf: out, len: bottom }
}

/// Negates every term of an expansion in place.
fn negate_slice<const CAP: usize>(src: &[f64]) -> Expansion<CAP> {
    let mut buf = [0.0; CAP];
    let mut len = 0;
    for &v in src {
        if v != 0.0 && len < CAP {
            buf[len] = -v;
            len += 1;
        }
    }
    Expansion { buf, len }
}

/// Exact expansion of `det([[pa.x, pa.y], [pb.x, pb.y]]) = pa.x * pb.y - pa.y * pb.x`.
#[inline]
fn cross_exact(a: [f64; 2], b: [f64; 2]) -> [f64; 4] {
    let (p1, p0) = two_prod(a[0], b[1]);
    let (q1, q0) = two_prod(a[1], b[0]);
    two_two_diff(p1, p0, q1, q0)
}

/// Exact-sign 2D orientation predicate (`orient2d`).
///
/// Returns:
/// - `+1` if `(a, b, c)` are strictly counter-clockwise (`det > 0`),
/// - `-1` if strictly clockwise (`det < 0`),
/// - `0` if collinear (`det == 0`).
#[inline]
pub fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> i8 {
    let det_left = (a[0] - c[0]) * (b[1] - c[1]);
    let det_right = (a[1] - c[1]) * (b[0] - c[0]);
    let det = det_left - det_right;
    let det_sum = det_left.abs() + det_right.abs();
    let err_bound = ORIENT2D_ERRBOUND_A * det_sum;
    if det > err_bound {
        return 1;
    }
    if det < -err_bound {
        return -1;
    }
    orient2d_exact(a, b, c)
}

/// `(b - a) x (c - a)`, twice the signed area, to at least eight digits: from the exact expansion
/// where the plain difference loses more. It always has the sign of [`orient2d`].
#[inline]
pub(crate) fn orient2d_value(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    let left = (b[0] - a[0]) * (c[1] - a[1]);
    let right = (b[1] - a[1]) * (c[0] - a[0]);
    let det = left - right;
    if det.abs() > 1e-8 * (left.abs() + right.abs()) {
        return det;
    }
    orient2d_value_slow(a, b, c)
}

#[cold]
#[inline(never)]
fn orient2d_value_slow(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    // The components do not overlap, so the sum from the smallest up is right to the last digit.
    compress::<16>(orient2d_expansion(a, b, c).as_slice()).as_slice().iter().fold(0.0, |sum, v| sum + v)
}

/// Exact fallback for `orient2d` using expansion arithmetic over `a×b + b×c + c×a`.
#[cold]
#[inline(never)]
pub fn orient2d_exact(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> i8 {
    orient2d_expansion(a, b, c).sign()
}

fn orient2d_expansion(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Expansion<16> {
    let ab = Expansion::<16>::from_slice(&cross_exact(a, b));
    let bc = Expansion::<16>::from_slice(&cross_exact(b, c));
    let ca = Expansion::<16>::from_slice(&cross_exact(c, a));
    let ab_bc = expansion_sum_zeroelim::<16>(ab.as_slice(), bc.as_slice());
    expansion_sum_zeroelim::<16>(ab_bc.as_slice(), ca.as_slice())
}

/// Exact-sign 2D in-circle predicate (`incircle`).
///
/// Assuming `(a, b, c)` is counter-clockwise:
/// - `+1` if `d` lies strictly inside the circumcircle of `(a, b, c)`,
/// - `-1` if `d` lies strictly outside,
/// - `0` if `a, b, c, d` are cocircular.
///
/// (If `(a, b, c)` is clockwise, the sign is reversed, matching the determinant sign.)
#[inline]
pub fn incircle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> i8 {
    let adx = a[0] - d[0];
    let bdx = b[0] - d[0];
    let cdx = c[0] - d[0];
    let ady = a[1] - d[1];
    let bdy = b[1] - d[1];
    let cdy = c[1] - d[1];

    let bdxcdy = bdx * cdy;
    let cdxbdy = cdx * bdy;
    let alift = adx * adx + ady * ady;

    let cdxady = cdx * ady;
    let adxcdy = adx * cdy;
    let blift = bdx * bdx + bdy * bdy;

    let adxbdy = adx * bdy;
    let bdxady = bdx * ady;
    let clift = cdx * cdx + cdy * cdy;

    let det = alift * (bdxcdy - cdxbdy) + blift * (cdxady - adxcdy) + clift * (adxbdy - bdxady);
    let permanent = (bdxcdy.abs() + cdxbdy.abs()) * alift
        + (cdxady.abs() + adxcdy.abs()) * blift
        + (adxbdy.abs() + bdxady.abs()) * clift;
    // Include subnormal-product additive error guard (`<= 2*eta*(alift+blift+clift) + 4*eta`,
    // eta = 2^-1074 ~ 5e-324) so mixed huge + tiny coordinates can never fool Stage A.
    let err_bound = INCIRCLE_ERRBOUND_A * permanent + 1.0e-310 * (alift + blift + clift) + 1.0e-310;
    if det > err_bound {
        return 1;
    }
    if det < -err_bound {
        return -1;
    }
    incircle_adapt_b(a, b, c, d, adx, bdx, cdx, ady, bdy, cdy, permanent)
}

/// Shewchuk Stage B adaptive filter (`CAP <= 96`, ~1.5 KiB stack vs 20 KiB for `incircle_exact`),
/// falling back to `incircle_exact` only when the shifted determinant still lies inside
/// `INCIRCLE_ERRBOUND_B * permanent` and subtraction tails are non-zero.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn incircle_adapt_b(
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    d: [f64; 2],
    adx: f64,
    bdx: f64,
    cdx: f64,
    ady: f64,
    bdy: f64,
    cdy: f64,
    permanent: f64,
) -> i8 {
    // Require every non-zero coordinate difference to lie in [1e-60, 1e60] so no chained
    // Dekker `two_prod` (up to 4 factors) can underflow into subnormals or overflow.
    let safe_diff = |x: f64| x == 0.0 || (1e-60..=1e60).contains(&x.abs());
    if safe_diff(adx)
        && safe_diff(bdx)
        && safe_diff(cdx)
        && safe_diff(ady)
        && safe_diff(bdy)
        && safe_diff(cdy)
        && (1e-200..=1e200).contains(&permanent)
    {
        let bc = cross_exact([bdx, bdy], [cdx, cdy]);
        let ca = cross_exact([cdx, cdy], [adx, ady]);
        let ab = cross_exact([adx, ady], [bdx, bdy]);

        let axbc = scale_expansion_zeroelim::<8>(&bc, adx);
        let axxbc = scale_expansion_zeroelim::<16>(axbc.as_slice(), adx);
        let aybc = scale_expansion_zeroelim::<8>(&bc, ady);
        let ayybc = scale_expansion_zeroelim::<16>(aybc.as_slice(), ady);
        let adet = expansion_sum_zeroelim::<32>(axxbc.as_slice(), ayybc.as_slice());

        let bxca = scale_expansion_zeroelim::<8>(&ca, bdx);
        let bxxca = scale_expansion_zeroelim::<16>(bxca.as_slice(), bdx);
        let byca = scale_expansion_zeroelim::<8>(&ca, bdy);
        let byyca = scale_expansion_zeroelim::<16>(byca.as_slice(), bdy);
        let bdet = expansion_sum_zeroelim::<32>(bxxca.as_slice(), byyca.as_slice());

        let cxab = scale_expansion_zeroelim::<8>(&ab, cdx);
        let cxxab = scale_expansion_zeroelim::<16>(cxab.as_slice(), cdx);
        let cyab = scale_expansion_zeroelim::<8>(&ab, cdy);
        let cyyab = scale_expansion_zeroelim::<16>(cyab.as_slice(), cdy);
        let cdet = expansion_sum_zeroelim::<32>(cxxab.as_slice(), cyyab.as_slice());

        let abdet = expansion_sum_zeroelim::<64>(adet.as_slice(), bdet.as_slice());
        let fin1 = expansion_sum_zeroelim::<96>(abdet.as_slice(), cdet.as_slice());

        let det = fin1.estimate();
        let err_bound = INCIRCLE_ERRBOUND_B * permanent;
        if det > err_bound {
            return 1;
        }
        if det < -err_bound {
            return -1;
        }
        // If all 6 coordinate differences are exact (zero tails), `fin1` is the exact determinant.
        let adxtail = two_diff_tail(a[0], d[0], adx);
        let bdxtail = two_diff_tail(b[0], d[0], bdx);
        let cdxtail = two_diff_tail(c[0], d[0], cdx);
        let adytail = two_diff_tail(a[1], d[1], ady);
        let bdytail = two_diff_tail(b[1], d[1], bdy);
        let cdytail = two_diff_tail(c[1], d[1], cdy);
        if adxtail == 0.0
            && bdxtail == 0.0
            && cdxtail == 0.0
            && adytail == 0.0
            && bdytail == 0.0
            && cdytail == 0.0
            && det.is_finite()
        {
            return fin1.sign();
        }
    }
    incircle_exact(a, b, c, d)
}

/// Exact fallback for `incircle` (Shewchuk `incircleexact` formulation, with exact fixed-point
/// 8704-bit stack integer fallback when any non-zero coordinate lies outside `[1e-60, 1e60]`).
///
/// Evaluates the exact 4x4 determinant:
/// `| ax  ay  ax^2+ay^2  1 |`
/// `| bx  by  bx^2+by^2  1 |`
/// `| cx  cy  cx^2+cy^2  1 |`
/// `| dx  dy  dx^2+dy^2  1 |`
/// expanded by the third column (`l_i = x_i^2 + y_i^2`):
/// `l_a * (bc + cd + db) - l_b * (cd + da + ac) + l_c * (da + ab + bd) - l_d * (ab + bc + ca)`
/// where each 2x2 minor is exact (len 4) and multiplied by `x^2` and `y^2` via two `scale_expansion`s.
#[cold]
#[inline(never)]
pub fn incircle_exact(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> i8 {
    let safe_coord = |x: f64| x == 0.0 || (1e-60..=1e60).contains(&x.abs());
    if !(safe_coord(a[0])
        && safe_coord(a[1])
        && safe_coord(b[0])
        && safe_coord(b[1])
        && safe_coord(c[0])
        && safe_coord(c[1])
        && safe_coord(d[0])
        && safe_coord(d[1]))
    {
        return incircle_exact_bigint(a, b, c, d);
    }

    let ab = cross_exact(a, b);
    let bc = cross_exact(b, c);
    let cd = cross_exact(c, d);
    let da = cross_exact(d, a);
    let ac = cross_exact(a, c);
    let bd = cross_exact(b, d);

    let ca = negate_slice::<4>(&ac);
    let db = negate_slice::<4>(&bd);

    // Minor for a: bc + cd + db (sign +1)
    let m_a = sum3_16(&bc, &cd, db.as_slice());
    // Minor for b: cd + da + ac (sign -1)
    let m_b = sum3_16(&cd, &da, &ac);
    // Minor for c: da + ab + bd (sign +1)
    let m_c = sum3_16(&da, &ab, &bd);
    // Minor for d: ab + bc + ca (sign -1)
    let m_d = sum3_16(&ab, &bc, ca.as_slice());

    let term_a = lift_term(m_a.as_slice(), a);
    let term_b = negate_slice::<128>(lift_term(m_b.as_slice(), b).as_slice());
    let term_c = lift_term(m_c.as_slice(), c);
    let term_d = negate_slice::<128>(lift_term(m_d.as_slice(), d).as_slice());

    let ab_tot = expansion_sum_zeroelim::<256>(term_a.as_slice(), term_b.as_slice());
    let cd_tot = expansion_sum_zeroelim::<256>(term_c.as_slice(), term_d.as_slice());
    let total = expansion_sum_zeroelim::<512>(ab_tot.as_slice(), cd_tot.as_slice());
    total.sign()
}

/// Exact zero-heap stack-allocated integer evaluator for `incircle` across the entire finite
/// IEEE-754 binary64 universe (subnormals `2^-1074` through `f64::MAX`), immune to Dekker
/// `two_prod` subnormal underflow and overflow.
#[cold]
#[inline(never)]
fn incircle_exact_bigint(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> i8 {
    if !(a[0].is_finite()
        && a[1].is_finite()
        && b[0].is_finite()
        && b[1].is_finite()
        && c[0].is_finite()
        && c[1].is_finite()
        && d[0].is_finite()
        && d[1].is_finite())
    {
        return 0;
    }
    // Every finite f64 is `(-1)^neg * mant * 2^exp` with `mant < 2^53`, `exp in [-1074, 971]`.
    // A 4-factor monomial has bit position `e1+e2+e3+e4 in [-4296, 3884]` and 212-bit mantissa,
    // so summing 48 monomials fits strictly inside 136 * 64 = 8704 bits with >300 bits headroom.
    const LIMBS: usize = 136;
    const MIN_EXP: i32 = -4296;

    #[inline]
    fn decode(x: f64) -> (bool, u64, i32) {
        let bits = x.to_bits();
        let neg = (bits >> 63) != 0;
        let raw_exp = ((bits >> 52) & 0x7ff) as i32;
        let frac = bits & 0x000f_ffff_ffff_ffff;
        if raw_exp == 0 {
            if frac == 0 {
                (false, 0, 0)
            } else {
                (neg, frac, -1074)
            }
        } else {
            (neg, (1u64 << 52) | frac, raw_exp - 1075)
        }
    }

    #[inline]
    fn mul_u128_wide(p1: u128, p2: u128) -> [u64; 4] {
        let a0 = (p1 as u64) as u128;
        let a1 = p1 >> 64;
        let b0 = (p2 as u64) as u128;
        let b1 = p2 >> 64;
        let t0 = a0 * b0;
        let w0 = t0 as u64;
        let c0 = t0 >> 64;
        let t1 = a0 * b1 + c0;
        let t2 = a1 * b0;
        let (mid, ov1) = t1.overflowing_add(t2);
        let w1 = mid as u64;
        let c1 = (mid >> 64) + ((ov1 as u128) << 64);
        let hi = a1 * b1 + c1;
        [w0, w1, hi as u64, (hi >> 64) as u64]
    }

    #[inline]
    fn add_shifted(acc: &mut [u64; LIMBS], w: [u64; 4], shift: usize) {
        let word = shift / 64;
        let bit = shift % 64;
        let s = if bit == 0 {
            [w[0], w[1], w[2], w[3], 0]
        } else {
            let r = 64 - bit;
            [
                w[0] << bit,
                (w[1] << bit) | (w[0] >> r),
                (w[2] << bit) | (w[1] >> r),
                (w[3] << bit) | (w[2] >> r),
                w[3] >> r,
            ]
        };
        let mut carry = 0u128;
        for (k, &sk) in s.iter().enumerate() {
            let idx = word + k;
            if idx < LIMBS {
                let sum = (acc[idx] as u128) + (sk as u128) + carry;
                acc[idx] = sum as u64;
                carry = sum >> 64;
            }
        }
        let mut idx = word + 5;
        while carry != 0 && idx < LIMBS {
            let sum = (acc[idx] as u128) + carry;
            acc[idx] = sum as u64;
            carry = sum >> 64;
            idx += 1;
        }
    }

    let pts = [
        [decode(a[0]), decode(a[1])],
        [decode(b[0]), decode(b[1])],
        [decode(c[0]), decode(c[1])],
        [decode(d[0]), decode(d[1])],
    ];

    let mut pos = [0u64; LIMBS];
    let mut neg = [0u64; LIMBS];

    let mut add_monomial =
        |term_neg: bool, f1: (bool, u64, i32), f2: (bool, u64, i32), f3: (bool, u64, i32), f4: (bool, u64, i32)| {
            if f1.1 == 0 || f2.1 == 0 || f3.1 == 0 || f4.1 == 0 {
                return;
            }
            let is_neg = term_neg ^ f1.0 ^ f2.0 ^ f3.0 ^ f4.0;
            let p1 = (f1.1 as u128) * (f2.1 as u128);
            let p2 = (f3.1 as u128) * (f4.1 as u128);
            let w = mul_u128_wide(p1, p2);
            let shift = (f1.2 + f2.2 + f3.2 + f4.2 - MIN_EXP) as usize;
            if is_neg {
                add_shifted(&mut neg, w, shift);
            } else {
                add_shifted(&mut pos, w, shift);
            }
        };

    // Minor pairs for each vertex i in [a, b, c, d]:
    // + l_a*(bc + cd + db) - l_b*(cd + da + ac) + l_c*(da + ab + bd) - l_d*(ab + bc + ca)
    type MinorTerm = (usize, bool, [(usize, usize); 3]);
    const TERMS: [MinorTerm; 4] = [
        (0, false, [(1, 2), (2, 3), (3, 1)]),
        (1, true, [(2, 3), (3, 0), (0, 2)]),
        (2, false, [(3, 0), (0, 1), (1, 3)]),
        (3, true, [(0, 1), (1, 2), (2, 0)]),
    ];
    for &(pi, term_neg, pairs) in &TERMS {
        for &coord in &pts[pi] {
            for &(u, v) in &pairs {
                // + coord^2 * (pts[u][0]*pts[v][1] - pts[u][1]*pts[v][0])
                add_monomial(term_neg, coord, coord, pts[u][0], pts[v][1]);
                add_monomial(!term_neg, coord, coord, pts[u][1], pts[v][0]);
            }
        }
    }

    for k in (0..LIMBS).rev() {
        if pos[k] > neg[k] {
            return 1;
        }
        if pos[k] < neg[k] {
            return -1;
        }
    }
    0
}

fn sum3_16(x: &[f64], y: &[f64], z: &[f64]) -> Expansion<16> {
    let xy = expansion_sum_zeroelim::<16>(x, y);
    expansion_sum_zeroelim::<16>(xy.as_slice(), z)
}

/// Computes `minor * (p.x * p.x + p.y * p.y)` exactly.
fn lift_term(minor: &[f64], p: [f64; 2]) -> Expansion<128> {
    let mx = scale_expansion_zeroelim::<64>(minor, p[0]);
    let mxx = scale_expansion_zeroelim::<64>(mx.as_slice(), p[0]);
    let my = scale_expansion_zeroelim::<64>(minor, p[1]);
    let myy = scale_expansion_zeroelim::<64>(my.as_slice(), p[1]);
    expansion_sum_zeroelim::<128>(mxx.as_slice(), myy.as_slice())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod pred_stage_b_tests {
    use super::*;

    #[test]
    fn incircle_adaptive_matches_exact_across_adversarial_cocircular_and_extreme_scales() {
        // Exact Pythagorean unit-circle points: (1,0), (0,1), (-1,0), (0,-1), (0.6,0.8), (-0.8,0.6)
        let base = [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0], [0.6, 0.8], [-0.8, 0.6]];
        // Perturb d by -2..=+2 ULPs across multiple scales to hit Stage A, Stage B, exact-tails,
        // and Stage D exact fallback paths.
        for &scale in &[1.0_f64, 1e-40, 1e40, 1e-100, 1e80] {
            for &off in &[0.0_f64, 1e3 * scale, -1e6 * scale] {
                for &eps_mul in &[-4.0, -1.0, 0.0, 1.0, 4.0, 1e-15, -1e-15, 1e-16, -1e-16] {
                    let a = [off + scale * base[0][0], off + scale * base[0][1]];
                    let b = [off + scale * base[1][0], off + scale * base[1][1]];
                    let c = [off + scale * base[2][0], off + scale * base[2][1]];
                    let d = [off + scale * (base[4][0] + eps_mul * 1e-15), off + scale * base[4][1]];
                    if a[0].is_finite() && d[0].is_finite() {
                        let s_adapt = incircle(a, b, c, d);
                        let s_exact = incircle_exact(a, b, c, d);
                        let s_big = incircle_exact_bigint(a, b, c, d);
                        assert_eq!(
                            s_adapt, s_exact,
                            "adapt vs exact mismatch at scale={scale:e} off={off:e} eps={eps_mul:e}"
                        );
                        assert_eq!(
                            s_adapt, s_big,
                            "adapt vs bigint mismatch at scale={scale:e} off={off:e} eps={eps_mul:e}"
                        );
                    }
                }
            }
        }
        // Mixed huge + tiny differences that would fail unguarded Stage B.
        let a = [1e70, 0.0];
        let b = [0.0, 1e-70];
        let c = [-1e-70, 0.0];
        let d = [0.0, 0.0];
        assert_eq!(incircle(a, b, c, d), incircle_exact(a, b, c, d));

        // Adversarial mixed-scale case where max_d == 1e60 and b/c ~ 1e-158 would cause
        // Dekker two_prod subnormal underflow inside Stage B if non-zero diffs were not gated.
        let a2 = [1e60, 0.0];
        let b2 = [1.649_999_999_999_995_2e-158, 1.85e-158];
        let c2 = [2.474_999_999_999_993e-158, 2.775e-158];
        let d2 = [0.0, 0.0];
        assert_eq!(incircle(a2, b2, c2, d2), -1);
        assert_eq!(incircle(a2, b2, c2, d2), incircle_exact(a2, b2, c2, d2));
    }
}
