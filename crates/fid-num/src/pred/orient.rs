//! On which side of a line or a plane a point lies (`KRN.NUM.PRED.ORIENT`).

use super::expan::{two_diff, two_product, two_two_diff, within, Expansion};
use super::{exact_diff, exact_minor, filter, Dyadic, Sign};
use crate::{check_finite_slice, NumError};

// The bounds of Shewchuk 1997 with eps = 2^-53, rounded up.
/// `(3 + 8 eps) eps`.
pub const RESULT_ERRBOUND: f64 = f64::from_bits(0x3cb8_0000_0000_0002);
/// `(3 + 16 eps) eps`.
pub const CCW_ERRBOUND_A: f64 = f64::from_bits(0x3cb8_0000_0000_0004);
/// `(2 + 12 eps) eps`.
pub const CCW_ERRBOUND_B: f64 = f64::from_bits(0x3cb0_0000_0000_0003);
/// `(9 + 64 eps) eps^2`.
pub const CCW_ERRBOUND_C: f64 = f64::from_bits(0x3982_0000_0000_0004);
/// `(7 + 56 eps) eps`.
pub const O3D_ERRBOUND_A: f64 = f64::from_bits(0x3ccc_0000_0000_0007);
/// `(3 + 28 eps) eps`.
pub const O3D_ERRBOUND_B: f64 = f64::from_bits(0x3cb8_0000_0000_0007);
/// `(26 + 288 eps) eps^2`.
pub const O3D_ERRBOUND_C: f64 = f64::from_bits(0x399a_0000_0000_0009);
/// `(4 + 32 eps) eps`: above `(4 eps + 4 eps^2 + eps^3) (1 + eps)^3`, the bound of a dot product of three
/// rounded differences.
pub const PLANE_SIDE_ERRBOUND_A: f64 = f64::from_bits(0x3cc0_0000_0000_0004);

/// Part of the sum of magnitudes above which the floating-point value of [`orient2d_value`] has eight
/// digits.
const VALUE_GUARD: f64 = 1e-7;

/// The exact differences of [`orient2d`] as (rounded, error).
struct Tails {
    acx: (f64, f64),
    acy: (f64, f64),
    bcx: (f64, f64),
    bcy: (f64, f64),
}

impl Tails {
    fn new(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Tails {
        Tails {
            acx: two_diff(a[0], c[0]),
            acy: two_diff(a[1], c[1]),
            bcx: two_diff(b[0], c[0]),
            bcy: two_diff(b[1], c[1]),
        }
    }

    /// The determinant, exact.
    fn whole(&self) -> Option<Expansion<16>> {
        let minor = |a: f64, b: f64, c: f64, d: f64| -> Option<Expansion<4>> {
            Expansion::of(&two_two_diff(two_product(a, d)?, two_product(b, c)?))
        };
        let ((ax, axt), (ay, ayt)) = (self.acx, self.acy);
        let ((bx, bxt), (by, byt)) = (self.bcx, self.bcy);
        let one: Expansion<8> = minor(ax, ay, bx, by)?.expansion_sum_zeroelim(&minor(axt, ay, bxt, by)?)?;
        let two: Expansion<8> = minor(ax, ayt, bx, byt)?.expansion_sum_zeroelim(&minor(axt, ayt, bxt, byt)?)?;
        one.expansion_sum_zeroelim(&two)
    }
}

/// The determinant as a dyadic number.
fn dyadic2(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Result<Dyadic, NumError> {
    let row = |p: [f64; 2]| Ok::<_, NumError>((exact_diff(p[0], c[0])?, exact_diff(p[1], c[1])?));
    let ((ax, ay), (bx, by)) = (row(a)?, row(b)?);
    exact_minor(&ax, &ay, &bx, &by)
}

/// The floating-point determinant and its two products.
fn rounded2(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> (f64, [f64; 2]) {
    let left = (a[0] - c[0]) * (b[1] - c[1]);
    let right = (a[1] - c[1]) * (b[0] - c[0]);
    (left - right, [left, right])
}

/// The side of the directed line from `a` to `b` on which `c` lies: `Pos` to the left, which is when
/// `a`, `b`, `c` are counter-clockwise, `Neg` to the right and `Zero` on it. It is the sign of
/// `(a - c) x (b - c)`.
///
/// # Errors
///
/// `NotANumber` or `Infinite` with the index of the coordinate in `[a, b, c]`.
pub fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Result<Sign, NumError> {
    let all = [a[0], a[1], b[0], b[1], c[0], c[1]];
    check_finite_slice("pred.orient2d", &all)?;
    if within(2, &all) {
        let (det, parts) = rounded2(a, b, c);
        let permanent = parts[0].abs() + parts[1].abs();
        if let Some(s) = filter(det, CCW_ERRBOUND_A, permanent, &parts) {
            return Ok(s);
        }
        if let Some(s) = adapt2(&Tails::new(a, b, c), permanent) {
            return Ok(s);
        }
    }
    Ok(dyadic2(a, b, c)?.sign())
}

/// Rules 4 and 5.
fn adapt2(t: &Tails, permanent: f64) -> Option<Sign> {
    let ((acx, acxt), (acy, acyt), (bcx, bcxt), (bcy, bcyt)) = (t.acx, t.acy, t.bcx, t.bcy);
    let b = Expansion::<4>::of(&two_two_diff(two_product(acx, bcy)?, two_product(acy, bcx)?))?;
    if [acxt, acyt, bcxt, bcyt] == [0.0; 4] {
        return Some(b.expansion_sign());
    }
    let det = b.estimate();
    if det.abs() >= CCW_ERRBOUND_B * permanent {
        return Some(Sign::of(det));
    }
    let bound = CCW_ERRBOUND_C * permanent + RESULT_ERRBOUND * det.abs();
    let det = det + ((acx * bcyt + bcy * acxt) - (acy * bcxt + bcx * acyt));
    if det.abs() >= bound && bound > 0.0 {
        return Some(Sign::of(det));
    }
    t.whole().map(|w| w.expansion_sign())
}

/// The determinant of [`orient2d`], twice the signed area of the triangle: at least eight digits of it
/// where it is a normal number, and always its sign, 0 only when it is 0.
///
/// # Errors
///
/// As [`orient2d`], and `Infinite` without an index when the determinant is beyond `f64::MAX`.
pub fn orient2d_value(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Result<f64, NumError> {
    const OP: &str = "pred.orient2d_value";
    let all = [a[0], a[1], b[0], b[1], c[0], c[1]];
    check_finite_slice(OP, &all)?;
    if within(2, &all) {
        let (det, parts) = rounded2(a, b, c);
        if filter(det, VALUE_GUARD, parts[0].abs() + parts[1].abs(), &parts).is_some() {
            return Ok(det);
        }
        // The last part of a compressed expansion is its sum to within an ulp.
        let whole = Tails::new(a, b, c).whole().and_then(|w| w.compress());
        if let Some(w) = whole {
            return Ok(w.parts().last().copied().unwrap_or(0.0));
        }
    }
    dyadic2(a, b, c)?.to_f64_preserving_sign(OP)
}

/// The side of the plane through `a`, `b` and `c` on which `d` lies: `Pos` when `d` sees them clockwise,
/// `Neg` when it sees them counter-clockwise, `Zero` on the plane. It is the sign of
/// `det [a - d; b - d; c - d]` (the convention of Shewchuk 1997).
///
/// # Errors
///
/// `NotANumber` or `Infinite` with the index of the coordinate in `[a, b, c, d]`.
pub fn orient3d(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> Result<Sign, NumError> {
    let all = [a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2], d[0], d[1], d[2]];
    check_finite_slice("pred.orient3d", &all)?;
    if within(3, &all) {
        if let Some(s) = floating3(a, b, c, d) {
            return Ok(s);
        }
    }
    let row =
        |p: [f64; 3]| Ok::<_, NumError>([exact_diff(p[0], d[0])?, exact_diff(p[1], d[1])?, exact_diff(p[2], d[2])?]);
    let (a, b, c) = (row(a)?, row(b)?, row(c)?);
    let term = |p: &[Dyadic; 3], q: &[Dyadic; 3], r: &[Dyadic; 3]| p[2].mul(&exact_minor(&q[0], &q[1], &r[0], &r[1])?);
    Ok(term(&a, &b, &c)?.add(&term(&b, &c, &a)?)?.add(&term(&c, &a, &b)?)?.sign())
}

/// Rules 3 and 4.
fn floating3(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> Option<Sign> {
    let row = |p: [f64; 3]| [two_diff(p[0], d[0]), two_diff(p[1], d[1]), two_diff(p[2], d[2])];
    let rows = [row(a), row(b), row(c)];
    // The rows by turns: z of the first times the minor of the other two.
    let turns = [[rows[0], rows[1], rows[2]], [rows[1], rows[2], rows[0]], [rows[2], rows[0], rows[1]]];
    let (mut dets, mut permanent) = ([0.0; 3], 0.0);
    let mut parts = [0.0; 9];
    for ((det, part), [p, q, r]) in dets.iter_mut().zip(parts.chunks_exact_mut(3)).zip(&turns) {
        let (left, right) = (q[0].0 * r[1].0, q[1].0 * r[0].0);
        *det = p[2].0 * (left - right);
        permanent += (left.abs() + right.abs()) * p[2].0.abs();
        part.copy_from_slice(&[left, right, *det]);
    }
    let det = dets[0] + dets[1] + dets[2];
    if let Some(s) = filter(det, O3D_ERRBOUND_A, permanent, &parts) {
        return Some(s);
    }
    let mut sum = Expansion::<24>::ZERO;
    for [p, q, r] in &turns {
        let minor = two_two_diff(two_product(q[0].0, r[1].0)?, two_product(q[1].0, r[0].0)?);
        let part: Expansion<8> = Expansion::<4>::of(&minor)?.scale_expansion_zeroelim(p[2].0)?;
        sum = sum.expansion_sum_zeroelim(&part)?;
    }
    if rows.iter().flatten().all(|x| x.1 == 0.0) {
        return Some(sum.expansion_sign());
    }
    let det = sum.estimate();
    if det.abs() >= O3D_ERRBOUND_B * permanent && permanent > 0.0 {
        return Some(Sign::of(det));
    }
    let bound = O3D_ERRBOUND_C * permanent + RESULT_ERRBOUND * det.abs();
    let mut more = 0.0;
    for [p, q, r] in &turns {
        let tails = (q[0].0 * r[1].1 + r[1].0 * q[0].1) - (q[1].0 * r[0].1 + r[0].0 * q[1].1);
        more += p[2].0 * tails + p[2].1 * (q[0].0 * r[1].0 - q[1].0 * r[0].0);
    }
    let det = det + more;
    (det.abs() >= bound && bound > 0.0).then(|| Sign::of(det))
}

/// The side of the plane through `origin` on which `point` lies: `Pos` where `normal` points to. It is
/// the sign of `normal . (point - origin)`; the normal need not have unit length.
///
/// # Errors
///
/// `NotANumber` or `Infinite` with the index of the coordinate in `[origin, normal, point]`.
pub fn plane_side(origin: [f64; 3], normal: [f64; 3], point: [f64; 3]) -> Result<Sign, NumError> {
    let (o, n, p) = (origin, normal, point);
    let all = [o[0], o[1], o[2], n[0], n[1], n[2], p[0], p[1], p[2]];
    check_finite_slice("pred.plane_side", &all)?;
    if within(2, &all) {
        let parts = [n[0] * (p[0] - o[0]), n[1] * (p[1] - o[1]), n[2] * (p[2] - o[2])];
        let permanent = parts[0].abs() + parts[1].abs() + parts[2].abs();
        if let Some(s) = filter(parts[0] + parts[1] + parts[2], PLANE_SIDE_ERRBOUND_A, permanent, &parts) {
            return Ok(s);
        }
        let whole = || -> Option<Sign> {
            let mut sum = Expansion::<12>::ZERO;
            for ((n, p), o) in n.iter().zip(p).zip(o) {
                let (d, tail) = two_diff(p, o);
                let part: Expansion<4> = Expansion::<2>::of(&[d, tail])?.scale_expansion_zeroelim(*n)?;
                sum = sum.expansion_sum_zeroelim(&part)?;
            }
            Some(sum.expansion_sign())
        };
        if let Some(s) = whole() {
            return Ok(s);
        }
    }
    let mut sum = Dyadic::from_f64(0.0)?;
    for ((n, p), o) in n.iter().zip(p).zip(o) {
        sum = sum.add(&Dyadic::from_f64(*n)?.mul(&exact_diff(p, o)?)?)?;
    }
    Ok(sum.sign())
}
