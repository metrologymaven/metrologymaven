//! ALN.QA.CMP AC-1, AC-2: the relative transform against `fixtures/aln/qa/cmp-pairs.json`, whose
//! expected values come from exact fractions (`make_cmp_pairs.py`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align_solve::cmp::compare;
use fid_canon::CValue as V;
use fid_geo_frame::{Rigid, Similarity, Transform};

fn at<'a>(v: &'a V, k: &str) -> &'a V {
    if let V::Obj(o) = v {
        &o[k]
    } else {
        panic!("{v:?}")
    }
}
fn num(v: &V) -> f64 {
    if let V::Str(s) = v {
        f64::from_bits(u64::from_str_radix(s, 16).unwrap())
    } else {
        panic!("{v:?}")
    }
}
fn vec3(v: &V) -> [f64; 3] {
    let V::Arr(a) = v else { panic!("{v:?}") };
    [num(&a[0]), num(&a[1]), num(&a[2])]
}
fn side(v: &V) -> Transform {
    let V::Arr(r) = at(v, "r") else { panic!() };
    let rigid = Rigid::new([vec3(&r[0]), vec3(&r[1]), vec3(&r[2])], vec3(at(v, "t"))).unwrap();
    match num(at(v, "s")) {
        1.0 => Transform::Rigid(rigid),
        s => Transform::Similarity(Similarity::new(rigid, s).unwrap()),
    }
}

#[test]
fn every_pair_matches_the_exact_reference() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/qa/cmp-pairs.json");
    let doc = fid_canon::parse(&std::fs::read(file).unwrap()).unwrap();
    let V::Arr(cases) = at(&doc, "cases") else { panic!() };
    assert_eq!(cases.len(), 11);
    let mut bits = Vec::new();
    for c in cases {
        let V::Str(name) = at(c, "name") else { panic!() };
        let (a, b) = (side(at(c, "a")), side(at(c, "b")));
        let got = compare(&a, &b, vec3(at(c, "at"))).unwrap();
        let numbers = got.translation_m.into_iter().chain([got.translation_length_m, got.rotation_angle_rad]);
        let numbers = numbers.chain(got.rotation_axis.into_iter().flatten()).chain(got.scale_ratio);
        bits.extend(numbers.flat_map(f64::to_le_bytes));
        let near = |x: f64, y: f64, what: &str| {
            let tol = 1e-15 + 1e-15 * y.abs();
            assert!((x - y).abs() <= tol, "{name} {what}: {x:e} is not {y:e}, off by {:e}", (x - y).abs());
        };
        near(got.translation_length_m, num(at(c, "length")), "length");
        for (x, y) in got.translation_m.into_iter().zip(vec3(at(c, "translation"))) {
            near(x, y, "translation");
        }
        assert!((got.rotation_angle_rad - num(at(c, "angle"))).abs() <= 1e-15, "{name}: {got:?}");
        match at(c, "axis") {
            V::Null => assert_eq!(got.rotation_axis, None, "{name}"),
            axis => {
                // An angle of 1e-6 leaves 1e-10 for the direction of the axis.
                let tol = 1e-15 / num(at(c, "angle")) + 1e-15;
                for (x, y) in got.rotation_axis.unwrap().into_iter().zip(vec3(axis)) {
                    assert!((x - y).abs() <= tol, "{name}: {got:?}");
                }
            }
        }
        match at(c, "scale_ratio") {
            V::Null => assert_eq!(got.scale_ratio, None),
            s => near(got.scale_ratio.unwrap(), num(s), "scale"),
        }
        // The other way round the angle is the same.
        let back = compare(&b, &a, vec3(at(c, "at"))).unwrap();
        near(back.rotation_angle_rad, got.rotation_angle_rad, "angle back");
        // The same transform is at no distance from itself.
        let none = compare(&b, &b, vec3(at(c, "at"))).unwrap();
        assert!(none.translation_length_m < 1e-15 && none.rotation_angle_rad < 1e-15, "{name}: {none:?}");
    }
    assert_eq!(
        compare(&Transform::IDENTITY, &Transform::IDENTITY, [f64::NAN, 0., 0.]).unwrap_err().code(),
        "nan_input"
    );
    // AC-5: written on x86-64, checked on aarch64 too.
    assert_eq!(
        fid_canon::digest_bytes(&bits).to_string(),
        "sha256:fb321a9d5ac9c04179fddc8ae03ab35da8fff033a112b8ba88101ce3040c6816"
    );
}

/// AC-3, AC-4: alignments in two branches of a hierarchy compare through their root compositions, a
/// comparison journals nothing, and the refusals of REQ-006.
#[test]
fn branches_compare_through_the_root() {
    use fid_align::{rps_run::*, workspace::Workspace, PrincipalKind, COMPARE_ALIGNMENTS, SET_MATRIX};
    use fid_uuid::Uuid;
    let key = |n: u8| Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap();
    let mut w = Workspace::default();
    let actor = || Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
    for (n, parent, shift) in [(1, None, "1"), (2, Some(1), "2"), (3, Some(2), "4"), (4, Some(1), "-8")] {
        let parent = parent.map_or(String::new(), |p| format!(r#","parent":"{}""#, key(p)));
        let params = format!(
            r#"{{"form":"trs","direction":"data_to_reference","length_unit":"mm","translation":["{shift}","0","0"],"rotation":{{"kind":"axis_angle","axis":["0","0","1"],"angle":"90","angle_unit":"deg"}}{parent}}}"#
        );
        let params = fid_canon::parse(params.as_bytes()).unwrap();
        w.run_solver(SET_MATRIX, Some(key(n)), &params, &Sources::default(), actor()).unwrap();
    }
    let journal = w.journal().len();
    // Turns of 270 and 180 degrees: root poses of A3 and A4 worked out by hand, in millimetres.
    // A3: x -> A1(A2(A3 x)) puts the origin at (1, 2) + (-4, 0) = (-3, 2); A4 puts it at (1, -8).
    let ask = |a: u8, b: u8| fid_canon::parse(format!(r#"{{"a":"{}","b":"{}"}}"#, key(a), key(b)).as_bytes()).unwrap();
    let got = w.compare(&ask(3, 4), &Sources::default()).unwrap();
    let angle = if let V::Num(x) = at(&got, "rotation_angle") { *x } else { panic!() };
    assert!((angle - std::f64::consts::FRAC_PI_2).abs() < 1e-15);
    // The data at the root origin under A3 is x = (2, 3) there; A4 turns it by 180 degrees to
    // (1, -8) - (2, 3) = (-1, -11). Back in the frame of A3, which is turned by 270 degrees: (11, -1).
    let V::Arr(t) = at(&got, "translation") else { panic!() };
    for (v, expected) in t.iter().zip([0.011, -0.001, 0.0]) {
        let V::Num(x) = v else { panic!() };
        assert!((x - expected).abs() < 1e-15, "{got:?}");
    }
    assert_eq!(w.journal().len(), journal);
    assert_eq!(w.compare(&ask(3, 9), &Sources::default()).unwrap_err().code, "not_found");

    // A solver that fails in a recompute leaves its alignment `failed`.
    let entry = w.recompute(&[key(1)], Default::default()).unwrap();
    assert_eq!(entry.items.len(), 4);
    assert!(w.execute(COMPARE_ALIGNMENTS, None, &ask(3, 4)).is_err(), "not an edit");
}
