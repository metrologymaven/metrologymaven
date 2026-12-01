//! The canonical form of a direction is a fixed point (REQ-KRN.LSQ.TRAIT-007, decision D-057):
//! normalising a direction that is already the output of `normalize_direction`,
//! `normalize_direction2` or `unit_direction` returns it bit for bit, so
//! `f.canonical()?.canonical()? == f.canonical()?` for every feature.
//!
//! Seeded inputs come from the kernel's counter-based generator (`fid_num::rng`) and plain
//! IEEE-754 `+`, `-`, `*`; the other inputs are bit patterns or single correctly rounded
//! quotients. So every case is the same bits on x86-64, ARM64 and wasm32.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_fit::contract::{
    encode_feature, normalize_direction, normalize_direction2, unit_direction, FittedFeature, UNIT_DIRECTION_TOL, V2,
    V3,
};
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
/// computed length `|x|` exactly, so it is unit length already for `|x - 1| <= 2^-50` and is
/// returned unchanged (the sign rule still applies), and just outside it is divided, to
/// exactly 1.
#[test]
fn tolerance_edges_are_pinned() {
    assert_eq!(UNIT_DIRECTION_TOL.to_bits(), 0x3cd0_0000_0000_0000, "2^-50");
    // 1 - 2^-50, 1 + 2^-50, the floats next to 1, and 1.
    let inside: [u64; 5] = [
        0x3fef_ffff_ffff_fff8,
        0x3ff0_0000_0000_0004,
        0x3fef_ffff_ffff_ffff,
        0x3ff0_0000_0000_0001,
        0x3ff0_0000_0000_0000,
    ];
    // The floats just below 1 - 2^-50 and just above 1 + 2^-50.
    let outside: [u64; 2] = [0x3fef_ffff_ffff_fff7, 0x3ff0_0000_0000_0005];
    for (b, kept) in inside.iter().map(|b| (*b, true)).chain(outside.iter().map(|b| (*b, false))) {
        let x = f64::from_bits(b);
        assert_eq!(red::norm2(&[x, 0.0, 0.0]).unwrap(), x);
        assert_eq!((x - 1.0).abs() <= UNIT_DIRECTION_TOL, kept, "{b:016x}");
        let want = if kept { x } else { 1.0 };
        assert_eq!(bits(normalize_direction([x, 0.0, 0.0]).unwrap()), bits([want, 0.0, 0.0]), "{b:016x}");
        assert_eq!(bits(normalize_direction([-0.0, -x, 0.0]).unwrap()), bits([0.0, want, 0.0]), "{b:016x}");
        assert_eq!(bits(unit_direction([0.0, -0.0, -x]).unwrap()), bits([0.0, 0.0, -want]), "{b:016x}");
        assert_eq!(bits(normalize_direction2([0.0, -x]).unwrap()), bits([0.0, want]), "{b:016x}");
    }
}

/// What a canonical direction guarantees (D-057): its `red::norm2` is within
/// [`UNIT_DIRECTION_TOL`] of 1, and its negation normalises back to it bit for bit.
#[test]
fn canonical_directions_are_unit_within_the_tolerance() {
    let (mut c3, mut c2) = (cursor(5), cursor(6));
    let near_unit = |len: f64| (len - 1.0).abs() <= UNIT_DIRECTION_TOL;
    for i in 0..20_000 {
        let d: V3 = direction(&mut c3);
        let u = normalize_direction(d).unwrap();
        assert!(near_unit(red::norm2(&u).unwrap()), "case {i}: {u:?}");
        assert!(near_unit(red::norm2(&unit_direction(d).unwrap()).unwrap()), "case {i}");
        assert_eq!(bits(normalize_direction(u.map(|x| -x)).unwrap()), bits(u), "case {i}");
        assert_eq!(bits(unit_direction(u.map(|x| -x)).unwrap()), bits(u.map(|x| 0.0 - x)), "case {i}");
        let e: V2 = direction(&mut c2);
        let w = normalize_direction2(e).unwrap();
        assert!(near_unit(red::norm2(&w).unwrap()), "case {i}: {w:?}");
        assert_eq!(bits(normalize_direction2(w.map(|x| -x)).unwrap()), bits(w), "case {i}");
    }
}

/// 20 000 seeded directions for each of the three functions: the second pass is the identity.
#[test]
fn seeded_directions_are_fixed_points() {
    const N: usize = 20_000;
    let (mut c3, mut c2) = (cursor(1), cursor(2));
    let (mut moved_nd, mut moved_ud, mut moved_nd2) = (0usize, 0usize, 0usize);
    for _ in 0..N {
        let d: V3 = direction(&mut c3);
        let u = normalize_direction(d).unwrap();
        moved_nd += usize::from(bits(normalize_direction(u).unwrap()) != bits(u));
        // A sign-normalised direction is also a fixed point of the sign-free rule.
        moved_nd += usize::from(bits(unit_direction(u).unwrap()) != bits(u));
        let o = unit_direction(d).unwrap();
        moved_ud += usize::from(bits(unit_direction(o).unwrap()) != bits(o));
        let e: V2 = direction(&mut c2);
        let w = normalize_direction2(e).unwrap();
        moved_nd2 += usize::from(bits(normalize_direction2(w).unwrap()) != bits(w));
    }
    assert_eq!(
        (moved_nd, moved_ud, moved_nd2),
        (0, 0, 0),
        "of {N} directions each, the second pass changed (normalize_direction, unit_direction, \
         normalize_direction2)"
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
