//! On which side of a circle or a sphere a point lies (`KRN.NUM.PRED.SPHERE`).

use super::expan::{two_diff, two_product, two_two_diff, within, Expansion};
use super::orient::RESULT_ERRBOUND;
use super::{exact_diff, exact_minor, filter, Dyadic, Sign};
use crate::{check_finite_slice, NumError};

// The bounds of Shewchuk 1997 with eps = 2^-53, rounded up.
/// `(10 + 96 eps) eps`.
pub const ICC_ERRBOUND_A: f64 = f64::from_bits(0x3cd4_0000_0000_0006);
/// `(4 + 48 eps) eps`.
pub const ICC_ERRBOUND_B: f64 = f64::from_bits(0x3cc0_0000_0000_0006);
/// `(44 + 576 eps) eps^2`.
pub const ICC_ERRBOUND_C: f64 = f64::from_bits(0x39a6_0000_0000_0009);
/// `(16 + 224 eps) eps`.
pub const ISP_ERRBOUND_A: f64 = f64::from_bits(0x3ce0_0000_0000_0007);
/// `(5 + 72 eps) eps`.
pub const ISP_ERRBOUND_B: f64 = f64::from_bits(0x3cc4_0000_0000_0009);
/// `(71 + 1408 eps) eps^2`. Pinned with the others; [`insphere`] goes to the exact number instead of the
/// correction that it bounds.
pub const ISP_ERRBOUND_C: f64 = f64::from_bits(0x39b1_c000_0000_000b);

/// `a d - b c` of rounded differences, exact.
fn minor(a: f64, b: f64, c: f64, d: f64) -> Option<Expansion<4>> {
    Expansion::of(&two_two_diff(two_product(a, d)?, two_product(b, c)?))
}

/// Whether `d` lies in the circle through `a`, `b` and `c`, which are counter-clockwise: `Pos` inside,
/// `Neg` outside, `Zero` on it; the other sign when they are clockwise.
///
/// # Errors
///
/// `NotANumber` or `Infinite` with the index of the coordinate in `[a, b, c, d]`.
pub fn incircle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Result<Sign, NumError> {
    let all = [a[0], a[1], b[0], b[1], c[0], c[1], d[0], d[1]];
    check_finite_slice("pred.incircle", &all)?;
    if within(4, &all) {
        if let Some(s) = floating_circle(a, b, c, d) {
            return Ok(s);
        }
    }
    let row = |p: [f64; 2]| Ok::<_, NumError>([exact_diff(p[0], d[0])?, exact_diff(p[1], d[1])?]);
    let (a, b, c) = (row(a)?, row(b)?, row(c)?);
    let term = |p: &[Dyadic; 2], q: &[Dyadic; 2], r: &[Dyadic; 2]| {
        p[0].mul(&p[0])?.add(&p[1].mul(&p[1])?)?.mul(&exact_minor(&q[0], &q[1], &r[0], &r[1])?)
    };
    Ok(term(&a, &b, &c)?.add(&term(&b, &c, &a)?)?.add(&term(&c, &a, &b)?)?.sign())
}

/// Rules 3 and 4 of the module.
fn floating_circle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<Sign> {
    let row = |p: [f64; 2]| [two_diff(p[0], d[0]), two_diff(p[1], d[1])];
    let rows = [row(a), row(b), row(c)];
    let turns = [[rows[0], rows[1], rows[2]], [rows[1], rows[2], rows[0]], [rows[2], rows[0], rows[1]]];
    let (mut dets, mut permanent, mut parts) = ([0.0; 3], 0.0, [0.0; 15]);
    for ((det, part), [p, q, r]) in dets.iter_mut().zip(parts.chunks_exact_mut(5)).zip(&turns) {
        let (left, right) = (q[0].0 * r[1].0, q[1].0 * r[0].0);
        let (xx, yy) = (p[0].0 * p[0].0, p[1].0 * p[1].0);
        *det = (xx + yy) * (left - right);
        permanent += (left.abs() + right.abs()) * (xx + yy);
        part.copy_from_slice(&[left, right, xx, yy, *det]);
    }
    let det = dets[0] + dets[1] + dets[2];
    if let Some(s) = filter(det, ICC_ERRBOUND_A, permanent, &parts) {
        return Some(s);
    }
    let mut sum = Expansion::<96>::ZERO;
    for [p, q, r] in &turns {
        let m = minor(q[0].0, q[1].0, r[0].0, r[1].0)?;
        for x in [p[0].0, p[1].0] {
            let part: Expansion<16> = m.scale_expansion_zeroelim::<8>(x)?.scale_expansion_zeroelim(x)?;
            sum = sum.expansion_sum_zeroelim(&part)?;
        }
    }
    if rows.iter().flatten().all(|x| x.1 == 0.0) {
        return Some(sum.expansion_sign());
    }
    let det = sum.estimate();
    if det.abs() >= ICC_ERRBOUND_B * permanent && permanent > 0.0 {
        return Some(Sign::of(det));
    }
    let bound = ICC_ERRBOUND_C * permanent + RESULT_ERRBOUND * det.abs();
    let mut more = 0.0;
    for [p, q, r] in &turns {
        let tails = (q[0].0 * r[1].1 + r[1].0 * q[0].1) - (q[1].0 * r[0].1 + r[0].0 * q[1].1);
        let lift = p[0].0 * p[0].0 + p[1].0 * p[1].0;
        let lift_tail = 2.0 * (p[0].0 * p[0].1 + p[1].0 * p[1].1);
        more += lift * tails + lift_tail * (q[0].0 * r[1].0 - q[1].0 * r[0].0);
    }
    let det = det + more;
    (det.abs() >= bound && bound > 0.0).then(|| Sign::of(det))
}

/// The minors of two rows that the determinant of four rows `a b c d` needs, by the rows.
const PAIRS: [(usize, usize); 6] = [(0, 1), (1, 2), (2, 3), (3, 0), (0, 2), (1, 3)];
/// For each row its cofactor without the lift: the sign, and three times a row's z with a sign and a
/// minor of [`PAIRS`].
type Cofactor = (f64, [(usize, f64, usize); 3]);
const COFACTORS: [Cofactor; 4] = [
    // -bcd = -(bz cd - cz bd + dz bc)
    (-1.0, [(1, 1.0, 2), (2, -1.0, 5), (3, 1.0, 1)]),
    // cda = cz da + dz ac + az cd
    (1.0, [(2, 1.0, 3), (3, 1.0, 4), (0, 1.0, 2)]),
    // -dab = -(dz ab + az bd + bz da)
    (-1.0, [(3, 1.0, 0), (0, 1.0, 5), (1, 1.0, 3)]),
    // abc = az bc - bz ac + cz ab
    (1.0, [(0, 1.0, 1), (1, -1.0, 4), (2, 1.0, 0)]),
];

/// Whether `e` lies in the sphere through `a`, `b`, `c` and `d` with `orient3d(a, b, c, d) == Pos`: `Pos`
/// inside, `Neg` outside, `Zero` on it; the other sign when that is `Neg`.
///
/// # Errors
///
/// `NotANumber` or `Infinite` with the index of the coordinate in `[a, b, c, d, e]`.
pub fn insphere(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3], e: [f64; 3]) -> Result<Sign, NumError> {
    let mut all = [0.0; 15];
    for (to, from) in all.iter_mut().zip([a, b, c, d, e].iter().flatten()) {
        *to = *from;
    }
    check_finite_slice("pred.insphere", &all)?;
    let rows = [a, b, c, d];
    if within(5, &all) {
        if let Some(s) = floating_sphere(rows, e) {
            return Ok(s);
        }
    }
    let row =
        |p: [f64; 3]| Ok::<_, NumError>([exact_diff(p[0], e[0])?, exact_diff(p[1], e[1])?, exact_diff(p[2], e[2])?]);
    let r = [row(a)?, row(b)?, row(c)?, row(d)?];
    let mut minors = Vec::new();
    minors.try_reserve_exact(6).map_err(|_| NumError::Domain { op: "pred.insphere", detail: "allocation_failed" })?;
    for (i, j) in PAIRS {
        minors.push(exact_minor(&r[i][0], &r[i][1], &r[j][0], &r[j][1])?);
    }
    let mut sum = Dyadic::from_f64(0.0)?;
    for ((sign, terms), p) in COFACTORS.iter().zip(&r) {
        let mut cofactor = Dyadic::from_f64(0.0)?;
        for (z, s, m) in terms {
            let t = r[*z][2].mul(&minors[*m])?;
            cofactor = cofactor.add(&if s * sign < 0.0 { t.negated() } else { t })?;
        }
        let lift = p[0].mul(&p[0])?.add(&p[1].mul(&p[1])?)?.add(&p[2].mul(&p[2])?)?;
        sum = sum.add(&lift.mul(&cofactor)?)?;
    }
    Ok(sum.sign())
}

/// Rules 3 and 4 of the module, without the correction.
fn floating_sphere(rows: [[f64; 3]; 4], e: [f64; 3]) -> Option<Sign> {
    let rows = rows.map(|p| [two_diff(p[0], e[0]), two_diff(p[1], e[1]), two_diff(p[2], e[2])]);
    let r = rows.map(|p| p.map(|x| x.0));
    let (mut det, mut permanent, mut sound) = ([0.0; 4], 0.0, true);
    let mut minors = [(0.0, 0.0); 6];
    for (m, (i, j)) in minors.iter_mut().zip(PAIRS) {
        let (left, right) = (r[i][0] * r[j][1], r[i][1] * r[j][0]);
        *m = (left - right, left.abs() + right.abs());
        sound = sound && super::expan::usual(left) && super::expan::usual(right);
    }
    for ((det, (sign, terms)), p) in det.iter_mut().zip(&COFACTORS).zip(&r) {
        let t = terms.map(|(z, s, m)| (s * sign * r[z][2] * minors[m].0, r[z][2].abs() * minors[m].1));
        let squares = p.map(|x| x * x);
        let lift = squares[0] + squares[1] + squares[2];
        *det = lift * (t[0].0 + t[1].0 + t[2].0);
        permanent += lift * (t[0].1 + t[1].1 + t[2].1);
        sound = sound && squares.iter().chain([&*det]).chain(t.iter().map(|t| &t.0)).all(|x| super::expan::usual(*x));
    }
    if sound {
        let whole = (det[3] + det[2]) + (det[1] + det[0]);
        if let Some(s) = filter(whole, ISP_ERRBOUND_A, permanent, &[]) {
            return Some(s);
        }
    }
    let mut sum = Expansion::<1152>::ZERO;
    for ((sign, terms), p) in COFACTORS.iter().zip(&r) {
        let mut cofactor = Expansion::<24>::ZERO;
        for (z, s, m) in terms {
            let (i, j) = PAIRS[*m];
            let part: Expansion<8> =
                minor(r[i][0], r[i][1], r[j][0], r[j][1])?.scale_expansion_zeroelim(s * sign * r[*z][2])?;
            cofactor = cofactor.expansion_sum_zeroelim(&part)?;
        }
        for x in p {
            let part: Expansion<96> = cofactor.scale_expansion_zeroelim::<48>(*x)?.scale_expansion_zeroelim(*x)?;
            sum = sum.expansion_sum_zeroelim(&part)?;
        }
    }
    if rows.iter().flatten().all(|x| x.1 == 0.0) {
        return Some(sum.expansion_sign());
    }
    let det = sum.estimate();
    (det.abs() >= ISP_ERRBOUND_B * permanent && permanent > 0.0).then(|| Sign::of(det))
}
