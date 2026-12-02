//! Acceptance tests AC-1..AC-4 and REQ-001, REQ-002 and REQ-004 of `KRN.CONS.OPS.OFFS`
//! (`fid_construct::ops_offs`). REQ-003 is not met as worded: no variant can return
//! `IllConditioned` for a direction that cannot be normalised, because the contract refuses
//! such an input first. The test named `req3_...` pins what the contract returns instead
//! (the leaf's NODE.md records the deviation).
//!
//! Expected values come from `fixtures/cons/make_offs_fixtures.py` (stdlib Python, never this
//! crate). Each fixture case carries a `ref` (the exact closed form, rounded once) and a `pin`
//! (the binary64 result of the pinned operation sequence); `pins.txt` holds canonical bytes,
//! digests and the generator's counts for canonical inputs. Uses `include_str!` so every
//! test runs identically on x86-64, ARM64 and `wasm32-wasip1`: a result that equals the
//! committed pins on each of them is bit-identical across them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, run, ConstructAlgorithmId, ConstructError, ConstructParams, Construction, ElementGeom, ElementId,
    InputKind, QuantityKind, Scalar, UndefinedReason,
};
use fid_construct::ops_offs::{
    OffsetCircleAxial, OffsetCircleRadial, OffsetLineDir, OffsetPlaneNormal, OffsetPointDir, ALG_OFFSET_CIRCLE_AXIAL,
    ALG_OFFSET_CIRCLE_RADIAL, ALG_OFFSET_LINE_DIR, ALG_OFFSET_PLANE_NORMAL, ALG_OFFSET_POINT_DIR, PARAM_DISTANCE,
};
use fid_fit::contract::{FittedFeature, Primitive, V3};
use fid_kci::kci::sha256_digest;
use fid_num::NumError;

const PLANE_NORMAL: &str = include_str!("../../../fixtures/cons/offs-v1/plane_normal.tsv");
const POINT_DIR: &str = include_str!("../../../fixtures/cons/offs-v1/point_dir.tsv");
const LINE_DIR: &str = include_str!("../../../fixtures/cons/offs-v1/line_dir.tsv");
const CIRCLE_AXIAL: &str = include_str!("../../../fixtures/cons/offs-v1/circle_axial.tsv");
const CIRCLE_RADIAL: &str = include_str!("../../../fixtures/cons/offs-v1/circle_radial.tsv");
const CIRCLE_RADIAL_LIMIT: &str = include_str!("../../../fixtures/cons/offs-v1/circle_radial_limit.tsv");
const PINS: &str = include_str!("../../../fixtures/cons/offs-v1/pins.txt");

/// Cases per variant (AC-1).
const N_CASES: usize = 1000;

// ------------------------------------------------------------------ fixture reading

fn id1() -> ElementId {
    ElementId::parse("00000000-0000-7000-8000-000000000001").unwrap()
}

fn id2() -> ElementId {
    ElementId::parse("00000000-0000-7000-8000-000000000002").unwrap()
}

/// The parameters of the fixture: both general thresholds 1e-6, plus the distance.
fn params(distance: f64) -> ConstructParams {
    base_params().with(PARAM_DISTANCE, QuantityKind::Length, distance).unwrap()
}

fn base_params() -> ConstructParams {
    ConstructParams::new(1e-6, 1e-6).unwrap()
}

fn pin(key: &str) -> &'static str {
    let prefix = format!("{key}=");
    PINS.lines()
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| l.strip_prefix(prefix.as_str()))
        .unwrap_or_else(|| panic!("pins.txt has no key {key}"))
}

/// The tab-separated tokens of one data line, read left to right.
struct Tokens<'a> {
    items: std::str::Split<'a, char>,
}

impl<'a> Tokens<'a> {
    fn word(&mut self) -> &'a str {
        self.items.next().expect("missing column")
    }

    fn f(&mut self) -> f64 {
        let t = self.word();
        assert_eq!(t.len(), 16, "not a binary64 bit pattern: {t}");
        f64::from_bits(u64::from_str_radix(t, 16).unwrap())
    }

    fn v3(&mut self) -> V3 {
        [self.f(), self.f(), self.f()]
    }

    fn end(mut self) {
        assert_eq!(self.items.next(), None, "unread column");
    }
}

fn data_lines(tsv: &'static str) -> impl Iterator<Item = Tokens<'static>> {
    tsv.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| Tokens { items: l.split('\t') })
}

fn point(c: V3) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Point { c })
}

fn line(p: V3, d: V3) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Line3 { p, d })
}

fn plane(p: V3, n: V3) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Plane { p, n })
}

fn circle(c: V3, n: V3, r: f64) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Circle3 { c, n, r })
}

/// A direction element of the fixture: `line` (its direction) or `plane` (its normal).
fn direction_element(t: &mut Tokens<'_>) -> ElementGeom<'static> {
    let kind = t.word();
    let (p, v) = (t.v3(), t.v3());
    match kind {
        "line" => line(p, v),
        "plane" => plane(p, v),
        other => panic!("unknown direction element kind {other}"),
    }
}

/// One fixture case: the inputs in declared order, the distance, the closed-form reference
/// and the pinned binary64 result.
struct Case {
    inputs: Vec<ElementGeom<'static>>,
    distance: f64,
    reference: FittedFeature,
    pin: FittedFeature,
}

fn plane_normal_cases() -> Vec<Case> {
    data_lines(PLANE_NORMAL)
        .map(|mut t| {
            let inputs = vec![plane(t.v3(), t.v3())];
            let distance = t.f();
            let reference = FittedFeature::Plane { p: t.v3(), n: t.v3() };
            let pin = FittedFeature::Plane { p: t.v3(), n: t.v3() };
            t.end();
            Case { inputs, distance, reference, pin }
        })
        .collect()
}

fn point_dir_cases() -> Vec<Case> {
    data_lines(POINT_DIR)
        .map(|mut t| {
            let inputs = vec![point(t.v3()), direction_element(&mut t)];
            let distance = t.f();
            let reference = FittedFeature::Point { c: t.v3() };
            let pin = FittedFeature::Point { c: t.v3() };
            t.end();
            Case { inputs, distance, reference, pin }
        })
        .collect()
}

fn line_dir_cases() -> Vec<Case> {
    data_lines(LINE_DIR)
        .map(|mut t| {
            let inputs = vec![line(t.v3(), t.v3()), direction_element(&mut t)];
            let distance = t.f();
            let reference = FittedFeature::Line3 { p: t.v3(), d: t.v3() };
            let pin = FittedFeature::Line3 { p: t.v3(), d: t.v3() };
            t.end();
            Case { inputs, distance, reference, pin }
        })
        .collect()
}

fn circle_cases(tsv: &'static str) -> Vec<Case> {
    data_lines(tsv)
        .map(|mut t| {
            let inputs = vec![circle(t.v3(), t.v3(), t.f())];
            let distance = t.f();
            let reference = FittedFeature::Circle3 { c: t.v3(), n: t.v3(), r: t.f() };
            let pin = FittedFeature::Circle3 { c: t.v3(), n: t.v3(), r: t.f() };
            t.end();
            Case { inputs, distance, reference, pin }
        })
        .collect()
}

/// Calls `$f(name, make, cases)` for each of the five variants on its fixture file.
macro_rules! each_variant {
    ($f:expr) => {
        $f("plane_normal", || OffsetPlaneNormal::new(id1()).unwrap(), &plane_normal_cases());
        $f("point_dir", || OffsetPointDir::new(id1(), id2()).unwrap(), &point_dir_cases());
        $f("line_dir", || OffsetLineDir::new(id1(), id2()).unwrap(), &line_dir_cases());
        $f("circle_axial", || OffsetCircleAxial::new(id1()).unwrap(), &circle_cases(CIRCLE_AXIAL));
        $f("circle_radial", || OffsetCircleRadial::new(id1()).unwrap(), &circle_cases(CIRCLE_RADIAL));
    };
}

// ------------------------------------------------------------------ feature comparison

fn feature<'a>(g: &'a ElementGeom<'_>) -> &'a FittedFeature {
    match g {
        ElementGeom::Feature(f) => f,
        other => panic!("not a feature: {other:?}"),
    }
}

/// `(location, direction, radius)` of the four feature kinds the offsets read and return.
fn parts(f: &FittedFeature) -> (V3, Option<V3>, Option<f64>) {
    match *f {
        FittedFeature::Point { c } => (c, None, None),
        FittedFeature::Line3 { p, d } => (p, Some(d), None),
        FittedFeature::Plane { p, n } => (p, Some(n), None),
        FittedFeature::Circle3 { c, n, r } => (c, Some(n), Some(r)),
        ref other => panic!("unexpected feature {other:?}"),
    }
}

fn bits3(v: V3) -> [u64; 3] {
    [v[0].to_bits(), v[1].to_bits(), v[2].to_bits()]
}

/// The output feature of a successful evaluation.
fn output<C: Construction>(c: &C, inputs: &[ElementGeom<'_>], p: &ConstructParams, ctx: &str) -> FittedFeature {
    match run(c, inputs, p) {
        Ok(e) => e.output().as_feature().unwrap_or_else(|| panic!("{ctx}: not a feature")).clone(),
        Err(e) => panic!("{ctx}: {e}"),
    }
}

/// AC-1: `got` agrees with the closed-form `want` within 1e-12 relative. The location is
/// compared relative to the largest magnitude among the offset element's location
/// coordinates and the distance, a direction component relative to 1 (unit vectors), a
/// radius relative to the larger of the input radius and the distance magnitude.
fn assert_close(got: &FittedFeature, want: &FittedFeature, input: &FittedFeature, distance: f64, ctx: &str) {
    const TOL: f64 = 1e-12;
    assert_eq!(got.primitive(), want.primitive(), "{ctx}");
    let (got_l, got_d, got_r) = parts(got);
    let (want_l, want_d, want_r) = parts(want);
    let (in_l, _, in_r) = parts(input);
    let scale = in_l.iter().fold(distance.abs(), |m, x| m.max(x.abs()));
    for i in 0..3 {
        let dev = (got_l[i] - want_l[i]).abs();
        assert!(dev <= TOL * scale, "{ctx}: location[{i}] {:e} vs {:e} (scale {scale:e})", got_l[i], want_l[i]);
    }
    assert_eq!(got_d.is_some(), want_d.is_some(), "{ctx}");
    if let (Some(g), Some(w)) = (got_d, want_d) {
        for i in 0..3 {
            assert!((g[i] - w[i]).abs() <= TOL, "{ctx}: direction[{i}] {:e} vs {:e}", g[i], w[i]);
        }
    }
    assert_eq!(got_r.is_some(), want_r.is_some(), "{ctx}");
    if let (Some(g), Some(w), Some(r)) = (got_r, want_r, in_r) {
        assert!((g - w).abs() <= TOL * r.max(distance.abs()), "{ctx}: radius {g:e} vs {w:e}");
    }
}

/// `got` is `want`, bit for bit.
fn assert_bits(got: &FittedFeature, want: &FittedFeature, ctx: &str) {
    assert_eq!(got.primitive(), want.primitive(), "{ctx}");
    let (got_l, got_d, got_r) = parts(got);
    let (want_l, want_d, want_r) = parts(want);
    assert_eq!(bits3(got_l), bits3(want_l), "{ctx}: location {got_l:?} vs {want_l:?}");
    assert_eq!(got_d.map(bits3), want_d.map(bits3), "{ctx}: direction {got_d:?} vs {want_d:?}");
    assert_eq!(got_r.map(f64::to_bits), want_r.map(f64::to_bits), "{ctx}: radius {got_r:?} vs {want_r:?}");
}

// ------------------------------------------------------------------ AC-1

fn closed_form<C: Construction>(name: &str, make: impl Fn() -> C, cases: &[Case]) {
    assert_eq!(cases.len(), N_CASES, "{name}");
    let c = make();
    for (i, case) in cases.iter().enumerate() {
        let ctx = format!("{name} case {i}");
        let got = output(&c, &case.inputs, &params(case.distance), &ctx);
        assert_close(&got, &case.reference, feature(&case.inputs[0]), case.distance, &ctx);
    }
}

#[test]
fn ac1_each_variant_matches_1000_closed_form_cases_within_1e_12() {
    each_variant!(closed_form);
}

// ------------------------------------------------------------------ AC-4 (and REQ-004)

/// The line an evaluation contributes to the harness digest of `pins.txt`: the canonical
/// element bytes, or `error:undefined:<reason>` for a refused evaluation.
fn outcome_line<C: Construction>(c: &C, inputs: &[ElementGeom<'_>], p: &ConstructParams, ctx: &str) -> Vec<u8> {
    match run(c, inputs, p) {
        Ok(e) => e.output().canonical_bytes(),
        Err(ConstructError::Undefined { reason }) => format!("error:undefined:{}", reason.as_str()).into_bytes(),
        Err(e) => panic!("{ctx}: {e}"),
    }
}

/// Runs the `KRN.CONS.DECL` harness on every case (each input replaced by the same input of
/// the next case) and compares the result with the case's pin bit for bit. The digest over
/// all outcomes, replace-then-evaluate included, must equal the one the fixture generator
/// computed on its own.
fn harness_and_pins<C: Construction>(name: &str, make: impl Fn() -> C, cases: &[Case]) {
    assert_eq!(cases.len(), N_CASES, "{name}");
    let mut stream: Vec<u8> = Vec::new();
    let mut refused = 0;
    for (i, case) in cases.iter().enumerate() {
        let ctx = format!("{name} case {i}");
        let p = params(case.distance);
        let next = &cases[(i + 1) % cases.len()].inputs;
        let first = match harness::check(&make, &p, &case.inputs, next) {
            Ok(Ok(evaluation)) => evaluation,
            other => panic!("{ctx}: {other:?}"),
        };
        assert_bits(first.output().as_feature().unwrap(), &case.pin, &ctx);
        assert_eq!(first.decl().params_digest(), &p.digest(), "{ctx}");
        stream.extend_from_slice(&first.output().canonical_bytes());
        stream.push(b'\n');
        for k in 0..case.inputs.len() {
            let mut mixed = case.inputs.clone();
            mixed[k] = next[k].clone();
            let bytes = outcome_line(&make(), &mixed, &p, &ctx);
            refused += usize::from(bytes.starts_with(b"error:"));
            stream.extend_from_slice(&bytes);
            stream.push(b'\n');
        }
    }
    // The committed digest pins the bytes on every platform CI runs.
    assert_eq!(sha256_digest(&stream).as_str(), pin(&format!("{name}.harness.digest")), "{name}");
    // Only a radial offset can be refused, and the fixture does exercise that outcome in the
    // harness (a case's inward distance applied to the next case's smaller circle).
    assert_eq!(refused > 0, name == "circle_radial", "{name}: {refused} refused");
}

#[test]
fn ac4_harness_repeat_and_replace_are_bit_identical_and_match_the_committed_pins() {
    each_variant!(harness_and_pins);
}

// ------------------------------------------------------------------ AC-2 (and REQ-002)

#[test]
fn ac2_radial_offset_to_a_non_positive_radius_is_undefined() {
    let undefined = ConstructError::Undefined { reason: UndefinedReason::NonPositiveRadius };
    assert_eq!(UndefinedReason::NonPositiveRadius.as_str(), "non_positive_radius");
    assert_eq!(undefined.code(), "undefined");

    // AC-2: a 5 mm circle and a radial offset of -6 mm.
    let five_mm = [circle([0.01, 0.02, 0.03], [0.0, 0.0, 1.0], 0.005)];
    let radial = OffsetCircleRadial::new(id1()).unwrap();
    assert_eq!(run(&radial, &five_mm, &params(-0.006)).map(|_| ()), Err(undefined));
    // The radius reaching exactly zero is refused too; one that stays positive is not.
    assert_eq!(run(&radial, &five_mm, &params(-0.005)).map(|_| ()), Err(undefined));
    let inside = output(&radial, &five_mm, &params(-0.001), "1 mm inside");
    assert_bits(
        &inside,
        &FittedFeature::Circle3 { c: [0.01, 0.02, 0.03], n: [0.0, 0.0, 1.0], r: 0.005 + -0.001 },
        "1 mm inside",
    );
    // The refusal is an outcome like any other for the recompute harness: repeat and
    // replace-then-evaluate (here by a 10 mm circle, which the offset leaves defined) agree.
    let ten_mm = [circle([0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.010)];
    let make = || OffsetCircleRadial::new(id1()).unwrap();
    assert_eq!(harness::check(make, &params(-0.006), &five_mm, &ten_mm).map(|r| r.map(|_| ())), Ok(Err(undefined)));
    assert!(matches!(harness::check(make, &params(-0.006), &ten_mm, &five_mm), Ok(Ok(_))));
    // Only the radial variant can be refused: the same circle moves -6 mm along its axis.
    let axial = output(&OffsetCircleAxial::new(id1()).unwrap(), &five_mm, &params(-0.006), "axial");
    assert_bits(
        &axial,
        &FittedFeature::Circle3 { c: [0.01, 0.02, 0.03 + -0.006], n: [0.0, 0.0, 1.0], r: 0.005 },
        "axial",
    );

    // The limit: radii one binary64 step either side of zero, decided in the fixture by the
    // sign of the exact rational sum.
    let (mut ok, mut refused) = (0, 0);
    for (i, mut t) in data_lines(CIRCLE_RADIAL_LIMIT).enumerate() {
        let ctx = format!("limit case {i}");
        let (c, n, r, d) = (t.v3(), t.v3(), t.f(), t.f());
        if i == 0 {
            // The first row is AC-2 itself: 5 mm and -6 mm as authored, converted once to metres.
            assert_eq!((r.to_bits(), d.to_bits()), (0.005_f64.to_bits(), (-0.006_f64).to_bits()));
        }
        let expected = t.word();
        let got = run(&radial, &[circle(c, n, r)], &params(d));
        match expected {
            "ok" => {
                let radius = t.f();
                let got = got.unwrap_or_else(|e| panic!("{ctx}: {e}"));
                let FittedFeature::Circle3 { r: got_r, .. } = *got.output().as_feature().unwrap() else {
                    panic!("{ctx}: not a circle")
                };
                assert!(got_r > 0.0, "{ctx}");
                assert_eq!(got_r.to_bits(), radius.to_bits(), "{ctx}");
                ok += 1;
            }
            "non_positive_radius" => {
                assert_eq!(t.word(), "-");
                assert_eq!(got.map(|_| ()), Err(undefined), "{ctx}");
                refused += 1;
            }
            other => panic!("{ctx}: unknown expectation {other}"),
        }
        t.end();
    }
    assert_eq!((ok, refused), (81, 122));
}

// ------------------------------------------------------------------ AC-3 (and REQ-004)

fn declarations<C: Construction>(name: &str, make: impl Fn() -> C, cases: &[Case]) {
    let (one_mm, two_mm) = (params(0.001), params(0.002));
    let c = make();
    let (d1, d2) = (c.declare(&one_mm), c.declare(&two_mm));
    // AC-3: the same offset with distances 1 mm and 2 mm has different parameter digests.
    assert_ne!(d1.params_digest(), d2.params_digest(), "{name}");
    assert_eq!(d1.params_digest().as_str(), pin("params.1mm.digest"), "{name}");
    assert_eq!(d2.params_digest().as_str(), pin("params.2mm.digest"), "{name}");
    assert_eq!(String::from_utf8(d1.canonical_bytes()).unwrap(), pin(&format!("{name}.decl.1mm.bytes")));
    assert_eq!(String::from_utf8(d2.canonical_bytes()).unwrap(), pin(&format!("{name}.decl.2mm.bytes")));
    // Declaring again gives the same bytes; a fresh construction too.
    assert_eq!(d1.canonical_bytes(), make().declare(&params(0.001)).canonical_bytes(), "{name}");
    // The evaluation runs under the declaration that holds the distance, and the two
    // distances give different elements.
    let inputs = &cases[1].inputs;
    let (e1, e2) = (run(&c, inputs, &one_mm).unwrap(), run(&c, inputs, &two_mm).unwrap());
    assert_eq!(e1.decl().params_digest(), d1.params_digest(), "{name}");
    assert_eq!(e2.decl().params_digest(), d2.params_digest(), "{name}");
    assert_ne!(e1.output_digest(), e2.output_digest(), "{name}");
    // The distance is required and must be a length: there is no default.
    let missing = ConstructError::MissingParam { name: PARAM_DISTANCE };
    assert_eq!(run(&c, inputs, &base_params()).map(|_| ()), Err(missing), "{name}");
    let as_angle = base_params().with(PARAM_DISTANCE, QuantityKind::Angle, 0.001).unwrap();
    assert_eq!(run(&c, inputs, &as_angle).map(|_| ()), Err(missing), "{name}");
}

#[test]
fn ac3_the_distance_is_part_of_the_parameter_digest() {
    assert_eq!(PARAM_DISTANCE, "distance");
    let (one_mm, two_mm) = (params(0.001), params(0.002));
    assert_eq!(String::from_utf8(one_mm.canonical_bytes()).unwrap(), pin("params.1mm.bytes"));
    assert_eq!(String::from_utf8(two_mm.canonical_bytes()).unwrap(), pin("params.2mm.bytes"));
    assert_eq!(one_mm.digest().as_str(), pin("params.1mm.digest"));
    assert_eq!(two_mm.digest().as_str(), pin("params.2mm.digest"));
    assert_ne!(one_mm.digest(), two_mm.digest());
    // Sign and the last bit of the distance are in the digest; the two zeros are one value.
    assert_ne!(one_mm.digest(), params(-0.001).digest());
    assert_ne!(one_mm.digest(), params(f64::from_bits(0.001_f64.to_bits() + 1)).digest());
    assert_eq!(params(0.0).digest(), params(-0.0).digest());
    assert_eq!(one_mm.get(PARAM_DISTANCE, QuantityKind::Length), Ok(0.001));
    each_variant!(declarations);
}

// ------------------------------------------------------------------ REQ-001

/// Every case: the orientation and the sizes of the result are those of the canonical form
/// of the offset element, bit for bit, and a zero distance returns its location (`-0.0`
/// coordinates as `+0.0`).
fn unchanged_parameters<C: Construction>(name: &str, make: impl Fn() -> C, cases: &[Case]) {
    let c = make();
    let mut zero_distances = 0;
    for (i, case) in cases.iter().enumerate() {
        let ctx = format!("{name} case {i}");
        let got = output(&c, &case.inputs, &params(case.distance), &ctx);
        let canonical = feature(&case.inputs[0]).canonical().unwrap();
        let (got_l, got_d, got_r) = parts(&got);
        let (in_l, in_d, in_r) = parts(&canonical);
        assert_eq!(got_d.map(bits3), in_d.map(bits3), "{ctx}: orientation changed");
        if name == "circle_radial" {
            assert_eq!(bits3(got_l), bits3(in_l.map(|x| x + 0.0)), "{ctx}: centre changed");
        } else {
            assert_eq!(got_r.map(f64::to_bits), in_r.map(f64::to_bits), "{ctx}: radius changed");
            if case.distance == 0.0 {
                assert_eq!(bits3(got_l), bits3(in_l.map(|x| x + 0.0)), "{ctx}: moved by a zero distance");
                zero_distances += 1;
            }
        }
        assert!(got_l.iter().all(|x| x.to_bits() != (-0.0_f64).to_bits()), "{ctx}: -0.0 coordinate");
    }
    assert!(name == "circle_radial" || zero_distances >= N_CASES / 10, "{name}: {zero_distances}");
}

#[test]
fn req1_orientation_and_other_parameters_are_unchanged() {
    each_variant!(unchanged_parameters);
}

/// The number of binary64 values from `a` to `b` on the ordered line of finite values (both
/// zeros at the same place): 0 when they are the same value.
fn steps(a: f64, b: f64) -> u64 {
    let magnitude = |x: f64| x.to_bits() & (u64::MAX >> 1);
    if a.is_sign_negative() == b.is_sign_negative() {
        magnitude(a).abs_diff(magnitude(b))
    } else {
        magnitude(a) + magnitude(b)
    }
}

fn pinned_count(key: &str) -> u64 {
    pin(key).parse().unwrap_or_else(|e| panic!("pins.txt: {key} is not a count: {e}"))
}

/// REQ-001 for inputs that are already canonical, which is what a fit or an earlier
/// construction hands over. The contract canonicalises every result, and the direction rule
/// of `KRN.LSQ.TRAIT` is not idempotent: applied to a unit vector it can move a component by
/// a binary64 step or two. So the orientation of a canonical element is unchanged by an
/// offset only up to those steps, not bit for bit. How many of the fixture's cases move, and
/// by how much at most, is computed by the fixture generator's own model of the rule
/// (`pins.txt`, the `recanonical` keys) and must be found here exactly; a canonical form that
/// becomes idempotent changes those pins to zero. The sizes are unchanged bit for bit, a zero
/// distance returns the location bit for bit, and the result still agrees with the closed
/// form within AC-1's tolerance.
fn canonical_inputs<C: Construction>(name: &str, make: impl Fn() -> C, cases: &[Case]) {
    let c = make();
    let (mut changed, mut max_steps, mut zero_distances) = (0, 0, 0);
    for (i, case) in cases.iter().enumerate() {
        let ctx = format!("{name} case {i}, canonical inputs");
        let inputs: Vec<ElementGeom<'static>> =
            case.inputs.iter().map(|g| ElementGeom::Feature(feature(g).canonical().unwrap())).collect();
        let got = output(&c, &inputs, &params(case.distance), &ctx);
        assert_close(&got, &case.reference, feature(&inputs[0]), case.distance, &ctx);
        let (got_l, got_d, got_r) = parts(&got);
        let (in_l, in_d, in_r) = parts(feature(&inputs[0]));
        assert_eq!(got_d.is_some(), in_d.is_some(), "{ctx}");
        if let (Some(g), Some(d)) = (got_d, in_d) {
            let moved = (0..3).map(|k| steps(g[k], d[k])).max().unwrap();
            changed += u64::from(moved > 0);
            max_steps = max_steps.max(moved);
        }
        if name == "circle_radial" {
            assert_eq!(got_r.map(f64::to_bits), in_r.map(|r| (r + case.distance).to_bits()), "{ctx}: radius");
            assert_eq!(bits3(got_l), bits3(in_l.map(|x| x + 0.0)), "{ctx}: centre changed");
        } else {
            assert_eq!(got_r.map(f64::to_bits), in_r.map(f64::to_bits), "{ctx}: radius changed");
            if case.distance == 0.0 {
                assert_eq!(bits3(got_l), bits3(in_l.map(|x| x + 0.0)), "{ctx}: moved by a zero distance");
                zero_distances += 1;
            }
        }
    }
    assert!(name == "circle_radial" || zero_distances >= N_CASES / 10, "{name}: {zero_distances}");
    let pinned = if name == "point_dir" {
        // The result is a point: it has no direction, so nothing can move.
        (0, 0)
    } else {
        (pinned_count(&format!("{name}.recanonical.changed")), pinned_count(&format!("{name}.recanonical.max_steps")))
    };
    assert_eq!((changed, max_steps), pinned, "{name}: (cases whose direction moved, largest move in steps)");
    // The bound the leaf's notes state.
    assert!(max_steps <= 2, "{name}: a component moved by {max_steps} binary64 steps");
}

#[test]
fn req1_a_canonical_element_keeps_its_orientation_within_two_binary64_steps() {
    assert_eq!(steps(1.0, 1.0), 0);
    assert_eq!(steps(0.0, -0.0), 0);
    assert_eq!(steps(1.0, f64::from_bits(1.0_f64.to_bits() + 2)), 2);
    assert_eq!(steps(-1.0, f64::from_bits((-1.0_f64).to_bits() + 1)), 1);
    assert_eq!(steps(f64::from_bits(1), -f64::from_bits(2)), 3);
    each_variant!(canonical_inputs);
}

#[test]
fn req1_offset_sense_is_the_canonical_direction_whatever_the_supplied_sign() {
    // A top face at z = 20 mm whose normal is exactly along z, offset by -5 mm: the result
    // is 5 mm below it, whichever way the normal is supplied. This holds because the first
    // two components of the normal are exactly zero; the next test shows a normal a hair
    // off z.
    let offset = OffsetPlaneNormal::new(id1()).unwrap();
    let p = params(-0.005);
    let up = run(&offset, &[plane([0.1, 0.2, 0.02], [0.0, 0.0, 1.0])], &p).unwrap();
    assert_bits(
        up.output().as_feature().unwrap(),
        &FittedFeature::Plane { p: [0.1, 0.2, 0.02 + -0.005], n: [0.0, 0.0, 1.0] },
        "5 mm below",
    );
    // The same plane given with the opposite normal, or with a normal scaled by a power of
    // two, is the same geometry and gives the same bytes.
    for n in [[0.0, 0.0, -1.0], [-0.0, 0.0, 2.0], [0.0, -0.0, -0.5]] {
        let other = run(&offset, &[plane([0.1, 0.2, 0.02], n)], &p).unwrap();
        assert_eq!(other.output().canonical_bytes(), up.output().canonical_bytes(), "{n:?}");
        assert_eq!(other.output_digest(), up.output_digest(), "{n:?}");
    }

    // On fixture cases: negating and doubling the supplied direction (an exact scaling)
    // changes nothing, for the element's own direction and for a direction element. Any
    // other length changes the result by no more than the rounding of the normalisation.
    let flip = |g: &ElementGeom<'static>| match *feature(g) {
        FittedFeature::Plane { p, n } => plane(p, n.map(|x| -2.0 * x)),
        FittedFeature::Line3 { p, d } => line(p, d.map(|x| -2.0 * x)),
        FittedFeature::Circle3 { c, n, r } => circle(c, n.map(|x| -2.0 * x), r),
        ref other => panic!("{other:?}"),
    };
    fn same<C: Construction>(c: &C, a: &[ElementGeom<'static>], b: &[ElementGeom<'static>], d: f64, ctx: &str) {
        let p = params(d);
        assert_eq!(
            run(c, a, &p).unwrap().output().canonical_bytes(),
            run(c, b, &p).unwrap().output().canonical_bytes(),
            "{ctx}"
        );
    }
    for (i, case) in plane_normal_cases().iter().enumerate().take(200) {
        let ctx = format!("plane {i}");
        same(&offset, &case.inputs, &[flip(&case.inputs[0])], case.distance, &ctx);
        let FittedFeature::Plane { p: p0, n } = *feature(&case.inputs[0]) else { panic!("{ctx}: not a plane") };
        let tripled = output(&offset, &[plane(p0, n.map(|x| 3.0 * x))], &params(case.distance), &ctx);
        let as_given = output(&offset, &case.inputs, &params(case.distance), &ctx);
        assert_close(&tripled, &as_given, feature(&case.inputs[0]), case.distance, &ctx);
    }
    let axial = OffsetCircleAxial::new(id1()).unwrap();
    let radial = OffsetCircleRadial::new(id1()).unwrap();
    for (i, case) in circle_cases(CIRCLE_AXIAL).iter().enumerate().take(200) {
        same(&axial, &case.inputs, &[flip(&case.inputs[0])], case.distance, &format!("axial {i}"));
        same(&radial, &case.inputs, &[flip(&case.inputs[0])], 0.25, &format!("radial {i}"));
    }
    let point_dir = OffsetPointDir::new(id1(), id2()).unwrap();
    for (i, case) in point_dir_cases().iter().enumerate().take(200) {
        let flipped = [case.inputs[0].clone(), flip(&case.inputs[1])];
        same(&point_dir, &case.inputs, &flipped, case.distance, &format!("point_dir {i}"));
    }
    let line_dir = OffsetLineDir::new(id1(), id2()).unwrap();
    for (i, case) in line_dir_cases().iter().enumerate().take(200) {
        let flipped = [flip(&case.inputs[0]), flip(&case.inputs[1])];
        same(&line_dir, &case.inputs, &flipped, case.distance, &format!("line_dir {i}"));
    }
}

#[test]
fn req1_directions_a_hair_apart_are_offset_to_opposite_sides() {
    // The sense is the canonical direction, and its sign is the sign of the first component
    // of the supplied direction that is not zero, however small that component is. So the
    // side is not continuous in the direction: the first two normals below are 2e-9 rad
    // apart, and the same -5 mm puts the plane 5 mm below z = 20 mm for one and 5 mm above
    // it for the other. For a measured face that component is noise, so the sign of the
    // distance alone does not fix the side (module documentation of `ops_offs`, "Sense").
    // This pins that behaviour of `construct.offset.*@1.0.0`; the expected values are those
    // of the fixture generator's model of the pinned sequence, not of this crate.
    let offset = OffsetPlaneNormal::new(id1()).unwrap();
    let five_mm_back = params(-0.005);
    let at = [0.1, 0.2, 0.02];
    let least = f64::from_bits(1);
    for (n, want_p, want_n) in [
        ([1e-9, 0.0, 1.0], [0.099999999995, 0.2, 0.015], [1e-9, 0.0, 1.0]),
        ([-1e-9, 0.0, 1.0], [0.099999999995, 0.2, 0.025], [1e-9, 0.0, -1.0]),
        // The smallest binary64 magnitude decides in the same way.
        ([least, 0.0, 1.0], [0.1, 0.2, 0.015], [least, 0.0, 1.0]),
        ([-least, 0.0, 1.0], [0.1, 0.2, 0.025], [least, 0.0, -1.0]),
        // With a first component of exactly zero, the second decides.
        ([0.0, 1e-9, 1.0], [0.1, 0.199999999995, 0.015], [0.0, 1e-9, 1.0]),
        ([-0.0, -1e-9, 1.0], [0.1, 0.199999999995, 0.025], [0.0, 1e-9, -1.0]),
    ] {
        let ctx = format!("plane with normal {n:?}");
        let got = output(&offset, &[plane(at, n)], &five_mm_back, &ctx);
        assert_bits(&got, &FittedFeature::Plane { p: want_p, n: want_n }, &ctx);
    }

    // Every variant that moves along a direction flips in the same way: 1 mm from the origin
    // along (1e-9, 0, 1) ends at z = +1 mm, along (-1e-9, 0, 1) at z = -1 mm. The radial
    // offset has no such side: a positive distance always enlarges the circle.
    let one_mm = params(0.001);
    let origin = [0.0; 3];
    let along_x = 1.0000000000000002e-12; // 0.001 * 1e-9, rounded: not the binary64 nearest 1e-12
    let axial = OffsetCircleAxial::new(id1()).unwrap();
    let radial = OffsetCircleRadial::new(id1()).unwrap();
    let point_dir = OffsetPointDir::new(id1(), id2()).unwrap();
    let line_dir = OffsetLineDir::new(id1(), id2()).unwrap();
    for (n, side) in [([1e-9, 0.0, 1.0], 1.0), ([-1e-9, 0.0, 1.0], -1.0)] {
        let ctx = format!("direction {n:?}");
        let end = [along_x, 0.0, side * 0.001];
        let canonical = [1e-9, 0.0, side];
        let got = output(&axial, &[circle(origin, n, 0.01)], &one_mm, &ctx);
        assert_bits(&got, &FittedFeature::Circle3 { c: end, n: canonical, r: 0.01 }, &ctx);
        for direction in [line(at, n), plane(at, n)] {
            let got = output(&point_dir, &[point(origin), direction.clone()], &one_mm, &ctx);
            assert_bits(&got, &FittedFeature::Point { c: end }, &ctx);
            let got = output(&line_dir, &[line(origin, [1.0, 0.0, 0.0]), direction], &one_mm, &ctx);
            assert_bits(&got, &FittedFeature::Line3 { p: end, d: [1.0, 0.0, 0.0] }, &ctx);
        }
        let got = output(&radial, &[circle(origin, n, 0.01)], &one_mm, &ctx);
        assert_bits(&got, &FittedFeature::Circle3 { c: origin, n: canonical, r: 0.01 + 0.001 }, &ctx);
    }
}

#[test]
fn req1_only_the_direction_of_a_direction_element_matters() {
    let point_dir = OffsetPointDir::new(id1(), id2()).unwrap();
    let line_dir = OffsetLineDir::new(id1(), id2()).unwrap();
    let p = params(0.0125);
    let c = [0.3, -0.2, 0.9];
    let v = [1.0, -2.0, 2.0];
    // A line or a plane, wherever it lies, gives the same offset.
    let want = run(&point_dir, &[point(c), line([0.0; 3], v)], &p).unwrap();
    for direction in [line([5.0, 6.0, 7.0], v), plane([0.0; 3], v), plane([-1.0, 0.5, 2.0], v)] {
        let got = run(&point_dir, &[point(c), direction], &p).unwrap();
        assert_eq!(got.output().canonical_bytes(), want.output().canonical_bytes());
    }
    // (1, -2, 2) / 3 is the canonical direction: the point moves 12.5 mm along it.
    let FittedFeature::Point { c: q } = *want.output().as_feature().unwrap() else { panic!("not a point") };
    for i in 0..3 {
        assert!((q[i] - (c[i] + 0.0125 * v[i] / 3.0)).abs() <= 1e-15, "{q:?}");
    }

    // A line offset along a direction parallel to itself is not an error: its direction is
    // unchanged and its reference point moves along the line (declared twice, the element
    // is its own direction).
    let itself = OffsetLineDir::new(id1(), id1()).unwrap();
    assert_eq!(itself.declare(&p).edge_inputs(), vec![id1()]);
    let l = line([0.1, 0.2, 0.3], [0.0, 3.0, -4.0]);
    let moved = run(&itself, &[l.clone(), l.clone()], &p).unwrap();
    let FittedFeature::Line3 { p: q, d } = *moved.output().as_feature().unwrap() else { panic!("not a line") };
    assert_eq!(bits3(d), bits3([0.0, 0.6, -0.8]));
    assert_eq!(bits3(q), bits3([0.1, 0.2 + 0.0125 * 0.6, 0.3 + 0.0125 * -0.8]));
    // The line element and a separate direction element with the same direction agree.
    let apart = run(&line_dir, &[l, plane([9.0, 9.0, 9.0], [0.0, -6.0, 8.0])], &p).unwrap();
    assert_eq!(apart.output().canonical_bytes(), moved.output().canonical_bytes());
}

// ------------------------------------------------------------------ REQ-003 and error paths

#[test]
fn req3_a_direction_that_cannot_be_normalised_gives_a_typed_error_and_no_element() {
    // REQ-003 asks for `IllConditioned` (direction norm) and is not met as worded: the
    // contract's input binding refuses a zero or sub-floor direction first, with the index
    // of the element, and no variant can be reached with one. This pins what is returned
    // instead; `ops_offs` unit-tests that its own normalisation reports the same error.
    let p = params(0.001);
    let tiny = f64::MIN_POSITIVE / 4.0;
    for v in [[0.0, 0.0, 0.0], [-0.0, 0.0, -0.0], [0.0, tiny, 0.0], [tiny, -tiny, tiny]] {
        let refused = |index| ConstructError::InvalidFeature { index: Some(index), code: "invalid_direction" };
        let point_dir = OffsetPointDir::new(id1(), id2()).unwrap();
        let line_dir = OffsetLineDir::new(id1(), id2()).unwrap();
        let (c, l) = (point([1.0, 2.0, 3.0]), line([1.0, 2.0, 3.0], [1.0, 0.0, 0.0]));
        for direction in [line([0.0; 3], v), plane([0.0; 3], v)] {
            assert_eq!(run(&point_dir, &[c.clone(), direction.clone()], &p).map(|_| ()), Err(refused(1)), "{v:?}");
            assert_eq!(run(&line_dir, &[l.clone(), direction], &p).map(|_| ()), Err(refused(1)), "{v:?}");
        }
        let plane_normal = OffsetPlaneNormal::new(id1()).unwrap();
        assert_eq!(run(&plane_normal, &[plane([0.0; 3], v)], &p).map(|_| ()), Err(refused(0)), "{v:?}");
        let axial = OffsetCircleAxial::new(id1()).unwrap();
        assert_eq!(run(&axial, &[circle([0.0; 3], v, 0.01)], &p).map(|_| ()), Err(refused(0)), "{v:?}");
    }
    // At the floor the direction is defined and the offset runs.
    let at_floor = [0.0, 0.0, -f64::MIN_POSITIVE];
    let got = output(&OffsetPlaneNormal::new(id1()).unwrap(), &[plane([0.0; 3], at_floor)], &p, "at the floor");
    assert_bits(&got, &FittedFeature::Plane { p: [0.0, 0.0, 0.001], n: [0.0, 0.0, 1.0] }, "at the floor");
}

#[test]
fn wrong_kinds_counts_and_overflow_are_typed_errors() {
    let p = params(0.001);
    let wrong = |index, expected, got| ConstructError::WrongInputKind {
        index,
        expected: InputKind::Feature(expected),
        got: InputKind::Feature(got),
    };
    let a_point = point([1.0, 2.0, 3.0]);
    let a_line = line([0.0; 3], [0.0, 0.0, 1.0]);
    let a_plane = plane([0.0; 3], [0.0, 0.0, 1.0]);
    let a_circle = circle([0.0; 3], [0.0, 0.0, 1.0], 0.01);
    let a_sphere = ElementGeom::Feature(FittedFeature::Sphere { c: [0.0; 3], r: 0.01 });
    let line2 = ElementGeom::Feature(FittedFeature::Line2 { p: [0.0, 0.0], d: [1.0, 0.0] });
    let circle2 = ElementGeom::Feature(FittedFeature::Circle2 { c: [0.0, 0.0], r: 0.01 });
    let a_length = ElementGeom::Scalar(Scalar::new(0.001, QuantityKind::Length).unwrap());

    let plane_normal = OffsetPlaneNormal::new(id1()).unwrap();
    let point_dir = OffsetPointDir::new(id1(), id2()).unwrap();
    let line_dir = OffsetLineDir::new(id1(), id2()).unwrap();
    let axial = OffsetCircleAxial::new(id1()).unwrap();
    let radial = OffsetCircleRadial::new(id1()).unwrap();

    // The offset element must be of the variant's kind (3D lines and circles only).
    for (got, kind) in [(&a_line, Primitive::Line3), (&a_circle, Primitive::Circle3), (&a_point, Primitive::Point)] {
        let e = run(&plane_normal, std::slice::from_ref(got), &p).map(|_| ());
        assert_eq!(e, Err(wrong(0, Primitive::Plane, kind)));
    }
    for (got, kind) in [(&a_plane, Primitive::Plane), (&a_line, Primitive::Line3)] {
        let e = run(&point_dir, &[got.clone(), a_line.clone()], &p).map(|_| ());
        assert_eq!(e, Err(wrong(0, Primitive::Point, kind)));
    }
    for (got, kind) in [(&line2, Primitive::Line2), (&a_plane, Primitive::Plane), (&a_point, Primitive::Point)] {
        let e = run(&line_dir, &[got.clone(), a_line.clone()], &p).map(|_| ());
        assert_eq!(e, Err(wrong(0, Primitive::Line3, kind)));
    }
    for (got, kind) in [(&circle2, Primitive::Circle2), (&a_sphere, Primitive::Sphere), (&a_plane, Primitive::Plane)] {
        let one = std::slice::from_ref(got);
        assert_eq!(run(&axial, one, &p).map(|_| ()), Err(wrong(0, Primitive::Circle3, kind)));
        assert_eq!(run(&radial, one, &p).map(|_| ()), Err(wrong(0, Primitive::Circle3, kind)));
    }
    // A direction element is a 3D line or a plane; an element without a direction of that
    // kind is refused with its index (the error names the first accepted kind).
    for (got, kind) in [
        (&a_point, Primitive::Point),
        (&a_sphere, Primitive::Sphere),
        (&a_circle, Primitive::Circle3),
        (&line2, Primitive::Line2),
    ] {
        let e = run(&point_dir, &[a_point.clone(), got.clone()], &p).map(|_| ());
        assert_eq!(e, Err(wrong(1, Primitive::Line3, kind)));
        let e = run(&line_dir, &[a_line.clone(), got.clone()], &p).map(|_| ());
        assert_eq!(e, Err(wrong(1, Primitive::Line3, kind)));
    }
    assert_eq!(
        run(&point_dir, &[a_point.clone(), a_length.clone()], &p).map(|_| ()),
        Err(ConstructError::WrongInputKind {
            index: 1,
            expected: InputKind::AnyFeature,
            got: InputKind::Scalar(QuantityKind::Length)
        })
    );
    assert_eq!(
        run(&plane_normal, &[a_length], &p).map(|_| ()),
        Err(ConstructError::WrongInputKind {
            index: 0,
            expected: InputKind::Feature(Primitive::Plane),
            got: InputKind::Scalar(QuantityKind::Length)
        })
    );

    // Input counts are those of the declaration.
    let count = |expected, got| ConstructError::InputCount { expected, got };
    assert_eq!(run(&point_dir, std::slice::from_ref(&a_point), &p).map(|_| ()), Err(count(2, 1)));
    assert_eq!(run(&line_dir, std::slice::from_ref(&a_line), &p).map(|_| ()), Err(count(2, 1)));
    assert_eq!(run(&plane_normal, &[a_plane.clone(), a_line.clone()], &p).map(|_| ()), Err(count(1, 2)));
    assert_eq!(run(&axial, &[], &p).map(|_| ()), Err(count(1, 0)));
    assert_eq!(run(&radial, &[a_circle.clone(), a_circle.clone()], &p).map(|_| ()), Err(count(1, 2)));

    // A non-finite input never reaches a variant.
    let nan_plane = plane([f64::NAN, 0.0, 0.0], [0.0, 0.0, 1.0]);
    assert_eq!(run(&plane_normal, &[nan_plane], &p).map(|_| ()).map_err(|e| e.code()), Err("invalid_feature"));
    let inf_dir = line([0.0; 3], [f64::INFINITY, 0.0, 0.0]);
    let e = run(&point_dir, &[a_point.clone(), inf_dir], &p).map(|_| ());
    assert_eq!(e.map_err(|e| e.code()), Err("invalid_feature"));
    // Nor does a direction whose norm is not a binary64 value (finite components, a norm
    // above the largest finite value): the contract refuses it with the numeric code.
    let numeric = |index| ConstructError::InvalidFeature { index: Some(index), code: "numeric" };
    let too_long = [f64::MAX, f64::MAX, 0.0];
    assert_eq!(run(&plane_normal, &[plane([0.0; 3], too_long)], &p).map(|_| ()), Err(numeric(0)));
    assert_eq!(run(&point_dir, &[a_point, line([0.0; 3], too_long)], &p).map(|_| ()), Err(numeric(1)));

    // A result that overflows is a numeric error, not an element.
    let far = params(1.5e308);
    let infinite = |op| ConstructError::Num(NumError::Infinite { op, index: None });
    let e = run(&plane_normal, &[plane([0.0, 0.0, 1.5e308], [0.0, 0.0, 1.0])], &far).map(|_| ());
    assert_eq!(e, Err(infinite("construct.offset.plane_normal")));
    let e = run(&point_dir, &[point([0.0, 1.5e308, 0.0]), line([0.0; 3], [0.0, 1.0, 0.0])], &far).map(|_| ());
    assert_eq!(e, Err(infinite("construct.offset.point_dir")));
    let along_x = plane([0.0; 3], [1.0, 0.0, 0.0]);
    let e = run(&line_dir, &[line([1.5e308, 0.0, 0.0], [0.0, 1.0, 0.0]), along_x], &far).map(|_| ());
    assert_eq!(e, Err(infinite("construct.offset.line_dir")));
    let e = run(&axial, &[circle([0.0, 0.0, 1.5e308], [0.0, 0.0, 1.0], 0.01)], &far).map(|_| ());
    assert_eq!(e, Err(infinite("construct.offset.circle_axial")));
    let e = run(&radial, &[circle([0.0; 3], [0.0, 0.0, 1.0], 1.5e308)], &far).map(|_| ());
    assert_eq!(e, Err(infinite("construct.offset.circle_radial")));
}

#[test]
fn errors_are_reported_in_the_documented_order() {
    // The order of the module documentation of `ops_offs` ("Errors"), with two errors
    // present at once.
    let a_sphere = ElementGeom::Feature(FittedFeature::Sphere { c: [0.0; 3], r: 0.01 });
    let one = [a_sphere.clone()];
    let two = [a_sphere.clone(), a_sphere];
    let plane_normal = OffsetPlaneNormal::new(id1()).unwrap();
    let point_dir = OffsetPointDir::new(id1(), id2()).unwrap();
    let line_dir = OffsetLineDir::new(id1(), id2()).unwrap();
    let axial = OffsetCircleAxial::new(id1()).unwrap();
    let radial = OffsetCircleRadial::new(id1()).unwrap();

    // The checks of the contract come first: the input count, then the validity of each
    // input, whatever the parameters hold.
    let no_distance = base_params();
    let e = run(&plane_normal, &two, &no_distance).map(|_| ());
    assert_eq!(e, Err(ConstructError::InputCount { expected: 1, got: 2 }));
    let e = run(&plane_normal, &[plane([0.0; 3], [0.0; 3])], &no_distance).map(|_| ());
    assert_eq!(e, Err(ConstructError::InvalidFeature { index: Some(0), code: "invalid_direction" }));

    // 1. Then the distance: when it is missing, or is not a length, that is the error even if
    //    every input is of the wrong kind.
    let missing = ConstructError::MissingParam { name: PARAM_DISTANCE };
    let as_angle = base_params().with(PARAM_DISTANCE, QuantityKind::Angle, 0.001).unwrap();
    for p in [&no_distance, &as_angle] {
        assert_eq!(run(&plane_normal, &one, p).map(|_| ()), Err(missing), "plane_normal");
        assert_eq!(run(&point_dir, &two, p).map(|_| ()), Err(missing), "point_dir");
        assert_eq!(run(&line_dir, &two, p).map(|_| ()), Err(missing), "line_dir");
        assert_eq!(run(&axial, &one, p).map(|_| ()), Err(missing), "circle_axial");
        assert_eq!(run(&radial, &one, p).map(|_| ()), Err(missing), "circle_radial");
    }

    // 2. Then the kinds, the offset element before the direction element: with both of the
    //    wrong kind, the error names input 0.
    let p = params(0.001);
    let wrong = |expected| ConstructError::WrongInputKind {
        index: 0,
        expected: InputKind::Feature(expected),
        got: InputKind::Feature(Primitive::Sphere),
    };
    assert_eq!(run(&point_dir, &two, &p).map(|_| ()), Err(wrong(Primitive::Point)));
    assert_eq!(run(&line_dir, &two, &p).map(|_| ()), Err(wrong(Primitive::Line3)));
}

// ------------------------------------------------------------------ algorithm IDs and declarations

#[test]
fn algorithm_ids_and_input_roles_are_those_of_the_spec_node() {
    fn check<C: Construction>(c: &C, id: &str, variant: &str, roles: &[&str]) {
        let decl = c.declare(&params(0.001));
        assert_eq!(decl.algorithm(), &ConstructAlgorithmId::parse(id).unwrap());
        assert_eq!(decl.algorithm().to_string(), format!("construct.offset.{variant}@1.0.0"));
        assert_eq!((decl.algorithm().op(), decl.algorithm().variant()), ("offset", variant));
        assert_eq!(decl.algorithm().version(), (1, 0, 0));
        let got: Vec<&str> = decl.inputs().iter().map(|r| r.role().as_str()).collect();
        assert_eq!(got, roles, "{id}");
        let ids: Vec<ElementId> = decl.inputs().iter().map(|r| r.id()).collect();
        assert_eq!(ids, [id1(), id2()][..roles.len()], "{id}");
    }
    check(&OffsetPlaneNormal::new(id1()).unwrap(), ALG_OFFSET_PLANE_NORMAL, "plane_normal", &["plane"]);
    check(&OffsetPointDir::new(id1(), id2()).unwrap(), ALG_OFFSET_POINT_DIR, "point_dir", &["point", "direction"]);
    check(&OffsetLineDir::new(id1(), id2()).unwrap(), ALG_OFFSET_LINE_DIR, "line_dir", &["line", "direction"]);
    check(&OffsetCircleAxial::new(id1()).unwrap(), ALG_OFFSET_CIRCLE_AXIAL, "circle_axial", &["circle"]);
    check(&OffsetCircleRadial::new(id1()).unwrap(), ALG_OFFSET_CIRCLE_RADIAL, "circle_radial", &["circle"]);
}
