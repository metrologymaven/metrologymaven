//! The canonical form of a direction is a fixed point (REQ-KRN.LSQ.TRAIT-007, decision D-057):
//! normalising a direction that is already the output of `normalize_direction`,
//! `normalize_direction2` or `unit_direction` returns it bit for bit, so
//! `f.canonical()?.canonical()? == f.canonical()?` for every feature.
//!
//! Seeded inputs come from the kernel's counter-based generator (`fid_num::rng`), plain
//! IEEE-754 `+`, `-`, `*`, `/` and the kernel's own `red::norm2`; the other inputs are bit
//! patterns or single correctly rounded quotients. So every case is the same bits on x86-64,
//! ARM64 and wasm32. Pinned output bits come from an independent Python model of `red::norm2`
//! and of the rule, not from this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_fit::contract::{
    encode_feature, normalize_direction, normalize_direction2, unit_direction, Fit, FitError, FitParams, FittedFeature,
    Method, PointsView, UNIT_DIRECTION_TOL, V2, V3,
};
use fid_fit::ls_lin::{Line2Ls, Line3Ls, PlaneLs};
use fid_fit::tan_plane::{TanPlane, TanPlaneParams};
use fid_fit::tan_rock::{MaterialSide, TanVariant};
use fid_num::red;
use fid_num::rng::{Address, Cursor};

const SEED: u64 = 0xD057_0000_2026_1201;

fn bits<const K: usize>(v: [f64; K]) -> [u64; K] {
    v.map(f64::to_bits)
}

fn from_bits3(b: [u64; 3]) -> V3 {
    b.map(f64::from_bits)
}

/// `2^k` for `k` in `[-1022, 1023]`.
fn pow2(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// A seeded direction: components uniform in `[-1, 1)`, never all tiny, times `2^k (1 + t)`
/// with `k` in `[-40, 40]` and `t` in `[0, 1)`, so the lengths cover 24 decades and the
/// mantissas are arbitrary.
fn direction<const K: usize>(c: &mut Cursor) -> [f64; K] {
    loop {
        let mut v = [0.0; K];
        for x in v.iter_mut() {
            *x = 2.0 * c.uniform_f64() - 1.0;
        }
        let k = (c.next_u64() % 81) as i32 - 40;
        let s = pow2(k) * (1.0 + c.uniform_f64());
        if v.iter().any(|x| x.abs() > 1e-3) {
            return v.map(|x| x * s);
        }
    }
}

fn cursor(stream: u64) -> Cursor {
    Cursor::new(Address { seed: SEED, stream }, 0)
}

/// A unit vector with every component then moved by up to 12 units in the last place: the
/// neighbourhood of unit length in which the rule decides between "unit length already" and
/// "divide".
fn near_unit<const K: usize>(c: &mut Cursor) -> [f64; K] {
    let d: [f64; K] = direction(c);
    let len = red::norm2(&d).unwrap();
    d.map(|x| {
        let u = x / len;
        let k = c.next_u64() % 25;
        let magnitude = (u.to_bits() & (u64::MAX >> 1)) + 12;
        let moved = f64::from_bits(magnitude - k.min(magnitude));
        if u.is_sign_negative() {
            -moved
        } else {
            moved
        }
    })
}

fn near_one(len: f64) -> bool {
    (len - 1.0).abs() <= UNIT_DIRECTION_TOL
}

/// The vector of the report that led to D-057. Its first normalisation is unchanged by the
/// decision (the input is not near unit length); the second one used to move every component
/// by one unit in the last place.
#[test]
fn reported_vector_is_a_fixed_point() {
    let v = from_bits3([0xbfdd_d55f_fe45_790c, 0x3fda_7d4c_cd87_0b90, 0xbfe0_cce7_1e23_e9f8]);
    let u1 = normalize_direction(v).unwrap();
    assert_eq!(bits(u1), [0x3fe2_4d70_98a1_972b, 0xbfe0_403f_761b_012b, 0x3fe4_9d1b_5042_abb9]);
    let u2 = normalize_direction(u1).unwrap();
    assert_eq!(bits(u2), bits(u1), "a canonical direction changed when normalised again");
}

/// A direction on which plain division by the length never settles: dividing `A` by its
/// computed length gives `B` and dividing `B` gives `A` again (found with an independent
/// Python model of the rule before D-057). Both are canonical now.
#[test]
fn alternating_pair_is_two_fixed_points() {
    let a = from_bits3([0x3fe7_6419_f7b5_faa2, 0x3fd1_3f28_689c_45cf, 0x3fe4_0ff6_249c_ff8d]);
    let b = from_bits3([0x3fe7_6419_f7b5_faa3, 0x3fd1_3f28_689c_45d0, 0x3fe4_0ff6_249c_ff8e]);
    assert_eq!(red::norm2(&a).unwrap(), 1.0 - f64::EPSILON / 2.0);
    assert_eq!(red::norm2(&b).unwrap(), 1.0 + f64::EPSILON);
    for u in [a, b] {
        assert_eq!(bits(normalize_direction(u).unwrap()), bits(u));
        assert_eq!(bits(unit_direction(u).unwrap()), bits(u));
    }
}

/// `(2, 3, 6) / 7`: the canonical direction is the correctly rounded quotient in every component.
/// Its computed length is `1 - 2^-53`, so before D-057 a second normalisation moved every
/// component one unit up (the value `fixtures/fit/lin-synth-v1` pinned for this direction).
#[test]
fn two_three_six_over_seven_is_correctly_rounded() {
    let u = normalize_direction([2.0, 3.0, 6.0]).unwrap();
    assert_eq!(bits(u), bits([2.0 / 7.0, 3.0 / 7.0, 6.0 / 7.0]));
    assert_eq!(red::norm2(&u).unwrap(), 1.0 - f64::EPSILON / 2.0);
    assert_eq!(bits(normalize_direction(u).unwrap()), bits(u));
    assert_eq!(bits(normalize_direction([-2.0, -3.0, -6.0]).unwrap()), bits(u));
}

/// The two branches of the rule at the edge of the tolerance. A single-axis vector has
/// computed length `|x|` exactly, so it is unit length already for `|x - 1| <= 3 * 2^-52` and
/// is returned unchanged (the sign rule still applies), and just outside it is divided, to
/// exactly 1.
#[test]
fn tolerance_edges_are_pinned() {
    assert_eq!(UNIT_DIRECTION_TOL.to_bits(), 0x3cc8_0000_0000_0000, "3 * 2^-52");
    // 1 - 6 * 2^-53, 1 + 6 * 2^-53, the floats next to 1, and 1.
    let inside: [u64; 5] = [
        0x3fef_ffff_ffff_fffa,
        0x3ff0_0000_0000_0003,
        0x3fef_ffff_ffff_ffff,
        0x3ff0_0000_0000_0001,
        0x3ff0_0000_0000_0000,
    ];
    // The floats just below 1 - 6 * 2^-53 and just above 1 + 6 * 2^-53.
    let outside: [u64; 2] = [0x3fef_ffff_ffff_fff9, 0x3ff0_0000_0000_0004];
    for (b, kept) in inside.iter().map(|b| (*b, true)).chain(outside.iter().map(|b| (*b, false))) {
        let x = f64::from_bits(b);
        assert_eq!(red::norm2(&[x, 0.0, 0.0]).unwrap(), x);
        assert_eq!(near_one(x), kept, "{b:016x}");
        let want = if kept { x } else { 1.0 };
        assert_eq!(bits(normalize_direction([x, 0.0, 0.0]).unwrap()), bits([want, 0.0, 0.0]), "{b:016x}");
        assert_eq!(bits(normalize_direction([-0.0, -x, 0.0]).unwrap()), bits([0.0, want, 0.0]), "{b:016x}");
        assert_eq!(bits(unit_direction([0.0, -0.0, -x]).unwrap()), bits([0.0, 0.0, -want]), "{b:016x}");
        assert_eq!(bits(normalize_direction2([0.0, -x]).unwrap()), bits([0.0, want]), "{b:016x}");
    }
}

/// The same edge with two components. `(1, 1.25 * 2^-25, 0)` has computed length
/// `1 + 6 * 2^-53` (sum of squares `1 + 12 * 2^-53`) and is kept. `(1, 1.5 * 2^-25, 0)` has
/// computed length `1 + 8 * 2^-53` (sum of squares `1 + 18 * 2^-53`) and is divided; it is the
/// vector of the D-057 review: with a tolerance of `2^-50` it was kept, and `fid-filter`,
/// which accepts a sum of squares within `16 * 2^-53` of 1, refused it.
#[test]
fn tolerance_edge_with_two_components() {
    let kept = [1.0, f64::from_bits(0x3e64_0000_0000_0000), 0.0];
    assert_eq!(red::norm2(&kept).unwrap(), 1.0 + 3.0 * f64::EPSILON);
    assert_eq!(red::sum_sq(&kept).unwrap(), 1.0 + 6.0 * f64::EPSILON);
    assert_eq!(bits(normalize_direction(kept).unwrap()), bits(kept));

    let divided = [1.0, f64::from_bits(0x3e68_0000_0000_0000), 0.0];
    assert_eq!(red::norm2(&divided).unwrap(), 1.0 + 4.0 * f64::EPSILON);
    assert_eq!(red::sum_sq(&divided).unwrap(), 1.0 + 9.0 * f64::EPSILON);
    let u = normalize_direction(divided).unwrap();
    assert_eq!(bits(u), [0x3fef_ffff_ffff_fff8, 0x3e67_ffff_ffff_fffa, 0]);
    assert_eq!(red::sum_sq(&u).unwrap(), 1.0 + f64::EPSILON);
    assert_eq!(bits(normalize_direction(u).unwrap()), bits(u));

    // A tangential-plane normal from the same review (an oriented axis: the sign is kept).
    let n = from_bits3([0x3fe3_0878_2bd7_f5e8, 0xbfe2_24b1_5b75_babe, 0xbfe2_3c7b_ad05_9953]);
    assert_eq!(red::sum_sq(&n).unwrap(), 1.0 + 9.0 * f64::EPSILON);
    let u = unit_direction(n).unwrap();
    assert_eq!(bits(u), [0x3fe3_0878_2bd7_f5e3, 0xbfe2_24b1_5b75_bab9, 0xbfe2_3c7b_ad05_994e]);
    assert_eq!(bits(unit_direction(u).unwrap()), bits(u));
}

/// The ends of the accepted range of lengths. The fixed point holds "for every accepted
/// input", so the smallest accepted length (all components subnormal, the length rounding up
/// to exactly `2^-1022`), lengths near overflow (the largest exponent, where `red::norm2`
/// scales in two steps) and a subnormal next to a huge component are pinned here; the seeded
/// cases only cover lengths from `2^-40` to `2^41`.
#[test]
fn extreme_lengths_are_fixed_points() {
    let sub = f64::from_bits(0x000b_504f_333f_9de6);
    assert_eq!(red::norm2(&[sub, sub, 0.0]).unwrap(), f64::MIN_POSITIVE);
    let below = f64::from_bits(0x000b_504f_333f_9de5);
    assert_eq!(normalize_direction([below, sub, 0.0]).unwrap_err(), FitError::InvalidDirection);
    let max = f64::MAX;
    assert!(matches!(normalize_direction([max, max, 0.0]), Err(FitError::Num(_))));
    let top = f64::from_bits(0x7fe0_0000_0000_0000); // 2^1023
    let cases: [(V3, [u64; 3]); 6] = [
        ([sub, sub, 0.0], [0x3fe6_a09e_667f_3bcc, 0x3fe6_a09e_667f_3bcc, 0]),
        ([top, -top, 0.0], [0x3fe6_a09e_667f_3bcc, 0xbfe6_a09e_667f_3bcc, 0]),
        ([max / 2.0, max / 4.0, -max / 4.0], [0x3fea_20bd_700c_2c3e, 0x3fda_20bd_700c_2c3e, 0xbfda_20bd_700c_2c3e]),
        ([1e300, 5e-324, -1e300], [0x3fe6_a09e_667f_3bcc, 0, 0xbfe6_a09e_667f_3bcc]),
        ([1e-300, -1e-300, 1e-300], [0x3fe2_79a7_4590_331c, 0xbfe2_79a7_4590_331c, 0x3fe2_79a7_4590_331c]),
        // 2^-1022 with two subnormal components, 2^-1070 and 2^-1074.
        (
            [f64::MIN_POSITIVE, f64::from_bits(0x10), f64::from_bits(1)],
            [0x3ff0_0000_0000_0000, 0x3cf0_0000_0000_0000, 0x3cb0_0000_0000_0000],
        ),
    ];
    for (d, want) in cases {
        let u = normalize_direction(d).unwrap();
        assert_eq!(bits(u), want, "{d:?}");
        assert!(near_one(red::norm2(&u).unwrap()), "{d:?}");
        assert_eq!(bits(normalize_direction(u).unwrap()), bits(u), "{d:?}");
        assert_eq!(bits(unit_direction(u).unwrap()), bits(u), "{d:?}");
    }
}

/// What a canonical direction guarantees (D-057): its `red::norm2` is within
/// [`UNIT_DIRECTION_TOL`] of 1, its sum of squares is within `14 * 2^-53` of 1 (inside the
/// `16 * 2^-53` that `fid_filter::disclose::UNIT_LENGTH_TOL` accepts, which bounds the
/// tolerance from above), and its negation normalises back to it bit for bit. Half of the
/// inputs are arbitrary directions; the other half sit within a few units in the last place
/// of unit length, where a direction is either kept or divided.
#[test]
fn canonical_directions_are_unit_within_the_tolerance() {
    let (mut c3, mut c2) = (cursor(5), cursor(6));
    let unit_sq = |u: &[f64]| (red::sum_sq(u).unwrap() - 1.0).abs() <= 7.0 * f64::EPSILON;
    let (mut kept, mut divided) = (0usize, 0usize);
    for i in 0..40_000 {
        let near = i % 2 == 1;
        let d: V3 = if near { near_unit(&mut c3) } else { direction(&mut c3) };
        if near {
            if near_one(red::norm2(&d).unwrap()) {
                kept += 1;
            } else {
                divided += 1;
            }
        }
        let u = normalize_direction(d).unwrap();
        assert!(near_one(red::norm2(&u).unwrap()) && unit_sq(&u), "case {i}: {u:?}");
        assert_eq!(bits(normalize_direction(u).unwrap()), bits(u), "case {i}");
        let o = unit_direction(d).unwrap();
        assert!(near_one(red::norm2(&o).unwrap()) && unit_sq(&o), "case {i}: {o:?}");
        assert_eq!(bits(normalize_direction(u.map(|x| -x)).unwrap()), bits(u), "case {i}");
        assert_eq!(bits(unit_direction(u.map(|x| -x)).unwrap()), bits(u.map(|x| 0.0 - x)), "case {i}");
        let e: V2 = if near { near_unit(&mut c2) } else { direction(&mut c2) };
        let w = normalize_direction2(e).unwrap();
        assert!(near_one(red::norm2(&w).unwrap()) && unit_sq(&w), "case {i}: {w:?}");
        assert_eq!(bits(normalize_direction2(w).unwrap()), bits(w), "case {i}");
        assert_eq!(bits(normalize_direction2(w.map(|x| -x)).unwrap()), bits(w), "case {i}");
    }
    // Both branches of the rule are met among the near-unit inputs.
    assert!(kept > 2_000 && divided > 2_000, "kept {kept}, divided {divided}");
}

/// 20 000 seeded directions for each of the three functions: the second pass is the identity.
#[test]
fn seeded_directions_are_fixed_points() {
    const N: usize = 20_000;
    let (mut c3, mut c2) = (cursor(1), cursor(2));
    let (mut moved_nd, mut moved_nd_ud, mut moved_ud, mut moved_nd2) = (0usize, 0usize, 0usize, 0usize);
    for _ in 0..N {
        let d: V3 = direction(&mut c3);
        let u = normalize_direction(d).unwrap();
        moved_nd += usize::from(bits(normalize_direction(u).unwrap()) != bits(u));
        // A sign-normalised direction is also a fixed point of the sign-free rule.
        moved_nd_ud += usize::from(bits(unit_direction(u).unwrap()) != bits(u));
        let o = unit_direction(d).unwrap();
        moved_ud += usize::from(bits(unit_direction(o).unwrap()) != bits(o));
        let e: V2 = direction(&mut c2);
        let w = normalize_direction2(e).unwrap();
        moved_nd2 += usize::from(bits(normalize_direction2(w).unwrap()) != bits(w));
    }
    assert_eq!(
        (moved_nd, moved_nd_ud, moved_ud, moved_nd2),
        (0, 0, 0, 0),
        "of {N} directions each, the second pass changed (normalize_direction twice, unit_direction of a \
         normalize_direction result, unit_direction twice, normalize_direction2 twice)"
    );
}

/// The count the report gives ("of 1 000 seeded plane normals ..."), on this file's own
/// seeded normals: a plane canonicalised twice equals the plane canonicalised once, and stays
/// equal over 100 further passes.
#[test]
fn seeded_plane_normals_settle_at_once() {
    let mut c = cursor(3);
    let (mut second, mut third, mut never) = (0usize, 0usize, 0usize);
    for _ in 0..1000 {
        let n: V3 = direction(&mut c);
        let p: V3 = direction(&mut c);
        let f1 = FittedFeature::Plane { p, n }.canonical().unwrap();
        let f2 = f1.canonical().unwrap();
        let f3 = f2.canonical().unwrap();
        let key = |f: &FittedFeature| encode_feature(f).unwrap();
        second += usize::from(key(&f2) != key(&f1));
        third += usize::from(key(&f3) != key(&f2));
        let mut f = f3;
        let mut settled = false;
        for _ in 0..100 {
            let g = f.canonical().unwrap();
            settled = key(&g) == key(&f);
            f = g;
            if settled {
                break;
            }
        }
        never += usize::from(!settled);
    }
    assert_eq!(
        (second, third, never),
        (0, 0, 0),
        "of 1000 plane normals: changed by the second pass, still changing after it, not settled in 100 more"
    );
}

/// Every primitive that carries a direction: canonical twice equals canonical once, bit for
/// bit (compared through the canonical feature bytes).
#[test]
fn canonical_features_are_fixed_points() {
    use FittedFeature as F;
    let mut c = cursor(4);
    for i in 0..2000 {
        let p: V3 = direction(&mut c);
        let n: V3 = direction(&mut c);
        let d: V3 = direction(&mut c);
        let p2: V2 = direction(&mut c);
        let d2: V2 = direction(&mut c);
        let feats = [
            F::Line2 { p: p2, d: d2 },
            F::Line3 { p, d },
            F::Plane { p, n },
            F::Circle3 { c: p, n, r: 0.25 },
            F::Cylinder { p, d, r: 0.25 },
            F::Cone { apex: p, d, half_angle: 0.5 },
            F::Torus { c: p, n, major_r: 2.0, minor_r: 0.5 },
            F::Slot { c: p, n, d, length: 3.0, width: 1.0 },
            F::Rectangle { c: p, n, d, length: 3.0, width: 1.0 },
            F::Ellipse { c: p, n, d, a: 3.0, b: 1.0 },
            F::Paraboloid { apex: p, d, focal: 0.25 },
        ];
        for f in feats {
            let once = f.canonical().unwrap();
            let twice = once.canonical().unwrap();
            assert_eq!(encode_feature(&twice).unwrap(), encode_feature(&once).unwrap(), "case {i}: {f:?}");
        }
    }
}

/// Tilted planes, lines and near-flat plates, fitted through the `Fit` trait: the feature a fit
/// returns is its own canonical form, bit for bit. `FitResult::assemble` canonicalises the
/// feature, and before D-057 a second `canonical` moved about a third of these directions.
/// The plates are flat to `1e-10` m over 0.1 m, so the tangential plane's normal differs from
/// the least-squares start normal by far less than `1e-8` rad: the raw normal is then within
/// the tolerance of unit length and is one of the directions the rule leaves undivided.
#[test]
fn fit_results_are_fixed_points() {
    let mut c = cursor(7);
    let mut uni = |lo: f64, hi: f64| lo + (hi - lo) * c.uniform_f64();
    let fixed = |name: &str, f: &FittedFeature| {
        let again = f.canonical().unwrap();
        assert_eq!(encode_feature(&again).unwrap(), encode_feature(f).unwrap(), "{name}: {f:?}");
    };
    let ls = FitParams::new(Method::LeastSquares);
    for i in 0..300 {
        // A plane z = a x + b y with 1 um noise, a 3D line along a seeded direction, and the
        // plane's points again as a 2D line in the default projection plane.
        let (a, b) = (uni(-1.0, 1.0), uni(-1.0, 1.0));
        let (dx, dy, dz) = (uni(-1.0, 1.0), uni(-1.0, 1.0), uni(0.25, 1.0));
        let (mut plane, mut line) = (Vec::new(), Vec::new());
        for _ in 0..12 {
            let (x, y) = (uni(-0.05, 0.05), uni(-0.05, 0.05));
            plane.extend_from_slice(&[x, y, a * x + b * y + uni(-1e-6, 1e-6)]);
            let t = uni(-0.05, 0.05);
            line.extend_from_slice(&[t * dx + uni(-1e-6, 1e-6), t * dy + uni(-1e-6, 1e-6), t * dz]);
        }
        let plane_pts = PointsView::new(&plane, None).unwrap();
        let line_pts = PointsView::new(&line, None).unwrap();
        fixed(&format!("plane {i}"), &PlaneLs.fit(&plane_pts, &ls, None).unwrap().feature);
        fixed(&format!("line3 {i}"), &Line3Ls.fit(&line_pts, &ls, None).unwrap().feature);
        fixed(&format!("line2 {i}"), &Line2Ls.fit(&line_pts, &ls, None).unwrap().feature);
    }
    let side = MaterialSide::outward([0.0, 0.0, 1.0]).unwrap();
    let tan = TanPlane::new(TanPlaneParams::new(Some(TanVariant::ExternalMinimax), side, 1e-12, 1e-9)).unwrap();
    let params = FitParams::new(Method::Tangential);
    for i in 0..40 {
        let mut plate = Vec::new();
        for k in 0..16 {
            let (x, y) = (f64::from(k % 4) / 32.0, f64::from(k / 4) / 32.0);
            plate.extend_from_slice(&[x + uni(-1e-3, 1e-3), y + uni(-1e-3, 1e-3), uni(-1e-10, 1e-10)]);
        }
        let pts = PointsView::new(&plate, None).unwrap();
        fixed(&format!("plate {i}"), &tan.fit(&pts, &params, Some(1)).unwrap().feature);
    }
}
