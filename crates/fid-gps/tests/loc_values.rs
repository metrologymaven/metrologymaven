//! Spec nodes GDT.LOC.LRES, GDT.LOC.ORIENT.ZONE and GDT.LOC.POS.RFS: the value functions against
//! the references of `fixtures/gdt/loc/make_value_fixtures.py`, which shares no code with them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_gps::drf::build::{Dof, DofSet};
use fid_gps::loc::derive::{Axis, DerivedElement};
use fid_gps::loc::orient::{orientation_value, FreeRotationPolicy, OrientZoneKind, Toleranced};
use fid_gps::loc::payload::{direction_deviation, drf_deviation, DrfView, LocElement, LocError, LocPayload};
use fid_gps::loc::pose::{ExactPose, FreeZone, Placed, PoseError, ZonePose};
use fid_gps::loc::position::{position_of_centre, position_rfs, PosError, PosZone, TruePosition};
use std::cell::RefCell;
use std::path::Path;

type V3 = [f64; 3];
/// The tolerance that the leaves state, in metres.
const TOL: f64 = 1e-12;

fn fixture(name: &str) -> CValue {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt/loc").join(name);
    fid_canon::parse(&std::fs::read(path).unwrap()).unwrap()
}

fn get<'a>(v: &'a CValue, k: &str) -> &'a CValue {
    if let CValue::Obj(o) = v {
        &o[k]
    } else {
        panic!("{k}")
    }
}

fn items(v: &CValue) -> &[CValue] {
    if let CValue::Arr(a) = v {
        a
    } else {
        panic!("array")
    }
}

fn text(v: &CValue) -> &str {
    if let CValue::Str(s) = v {
        s
    } else {
        panic!("text")
    }
}

fn num(v: &CValue) -> f64 {
    f64::from_bits(u64::from_str_radix(text(v).strip_prefix("0x").unwrap(), 16).unwrap())
}

fn vec3(v: &CValue) -> V3 {
    let a = items(v);
    [num(&a[0]), num(&a[1]), num(&a[2])]
}

fn list(v: &CValue) -> Vec<V3> {
    items(v).iter().map(vec3).collect()
}

fn frame(v: &CValue) -> DrfView {
    let axes = list(get(v, "axes"));
    let free: Vec<Dof> = items(get(v, "free")).iter().map(|d| Dof::parse(text(d)).unwrap()).collect();
    DrfView::new(vec3(get(v, "origin")), [axes[0], axes[1], axes[2]], DofSet::of(&free)).unwrap()
}

#[track_caller]
fn near(got: f64, want: f64, tol: f64) {
    assert!((got - want).abs() <= tol, "{got:e} is not {want:e}");
}

/// AC-1, AC-2 and AC-4 of GDT.LOC.LRES.
#[test]
fn lres_deviations_are_along_the_axes_of_the_frame() {
    let f = fixture("lres_rotated_drf.json");
    let (actual, nominal) = (vec3(get(&f, "actual")), vec3(get(&f, "nominal")));
    let got = drf_deviation(actual, nominal, &frame(get(&f, "drf"))).unwrap();
    // The stated 1e-15 m is about the rounding of a coordinate of 0.3 m, 6e-17 m.
    got.iter().zip(vec3(get(&f, "dev_drf"))).for_each(|(g, w)| near(*g, w, 1e-15));

    // tan(x) = x + x^3 / 3, and a direction (x, 0, 1) is not unit; so turn by sin and cos.
    let x = 1e-6_f64;
    let turned = [x - x * x * x / 6.0, 0.0, 1.0 - x * x / 2.0];
    near(direction_deviation([0.0, 0.0, 1.0], turned).unwrap(), 1e-6, 1e-18);
    // A dot product alone would lose this angle.
    near(direction_deviation([1.0, 0.0, 0.0], [1.0, 1e-9, 0.0]).unwrap(), 1e-9, 1e-24);

    let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let bad = |axes| DrfView::new([0.0; 3], axes, DofSet::EMPTY).unwrap_err();
    assert_eq!(bad([[1.0, 1e-9, 0.0], id[1], id[2]]), LocError::BadDrfBasis);
    assert_eq!(bad([[2.0, 0.0, 0.0], id[1], id[2]]), LocError::BadDrfBasis);
    // Left-handed.
    assert_eq!(bad([id[1], id[0], id[2]]), LocError::BadDrfBasis);
    assert_eq!(bad([[f64::NAN, 0.0, 0.0], id[1], id[2]]), LocError::NanInput);
    let whole = DrfView::new([0.0; 3], id, DofSet::EMPTY).unwrap();
    assert_eq!(drf_deviation([f64::NAN, 0.0, 0.0], [0.0; 3], &whole), Err(LocError::NanInput));
}

/// Whether `v` is valid under `schema`, for the keywords that the schema of the payload has. Any
/// other keyword fails.
fn valid(schema: &CValue, v: &CValue) -> bool {
    let CValue::Obj(s) = schema else { panic!() };
    s.iter().all(|(keyword, want)| match (keyword.as_str(), v) {
        ("type", CValue::Obj(_)) => text(want) == "object",
        ("type", CValue::Arr(_)) => text(want) == "array",
        ("type", CValue::Str(_)) => text(want) == "string",
        ("additionalProperties", CValue::Obj(o)) => {
            *want == CValue::Bool(false)
                && o.keys().all(|k| matches!(get(schema, "properties"), CValue::Obj(p) if p.contains_key(k)))
        }
        ("properties", CValue::Obj(o)) => {
            let CValue::Obj(p) = want else { panic!() };
            o.iter().all(|(k, v)| p.get(k).is_none_or(|s| valid(s, v)))
        }
        ("required", CValue::Obj(o)) => items(want).iter().all(|k| o.contains_key(text(k))),
        ("items", CValue::Arr(a)) => a.iter().all(|x| valid(want, x)),
        ("minItems", CValue::Arr(a)) => a.len() as f64 >= num_of(want),
        ("maxItems", CValue::Arr(a)) => a.len() as f64 <= num_of(want),
        ("enum", v) => items(want).contains(v),
        ("pattern", CValue::Str(x)) => {
            assert_eq!(text(want), "^0x[0-9a-f]{16}$");
            let digits = x.strip_prefix("0x").unwrap_or("");
            digits.len() == 16 && digits.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        }
        _ => false,
    })
}

fn num_of(v: &CValue) -> f64 {
    if let CValue::Num(x) = v {
        *x
    } else {
        panic!()
    }
}

/// AC-5 of GDT.LOC.LRES: the payload of AC-1 is valid under the schema, and its canonical bytes are
/// pinned; CI runs this on every platform.
#[test]
fn lres_payload_of_the_fixture_is_the_same_everywhere() {
    let f = fixture("lres_rotated_drf.json");
    let dev = drf_deviation(vec3(get(&f, "actual")), vec3(get(&f, "nominal")), &frame(get(&f, "drf"))).unwrap();
    let p = LocPayload {
        value_si: 1e-4,
        element: LocElement::CentrePoint,
        dev_drf: Some(dev),
        dir_dev_rad: Some(direction_deviation([0.0, 0.0, 1.0], [0.6, 0.0, 0.8]).unwrap()),
        actual_size: None,
        virtual_condition: None,
        stated: 2e-4,
        bonus: None,
    };
    let v = p.to_cvalue().unwrap();
    assert!(valid(&LocPayload::schema(), &v));
    assert!(!valid(&LocPayload::schema(), &CValue::Obj(Default::default())));
    let bytes = fid_canon::to_canonical_bytes(&v).unwrap();
    assert_eq!(String::from_utf8(bytes).unwrap(), LRES_PIN);
}

const LRES_PIN: &str = r#"{"dev_drf":["0x3ef4f8b588e36d72","0xbee4f8b588e347ce","0x0000000000000000"],"dir_dev_rad":"0x3fe4978fa3269ee1","element":"centre_point","stated_m":"0x3f2a36e2eb1c432d","value_si":"0x3f1a36e2eb1c432d"}"#;

/// AC-3 and AC-5 of GDT.LOC.LRES: what does not apply is left out, and the schema says so.
#[test]
fn lres_payload_leaves_out_what_does_not_apply() {
    let rfs = LocPayload {
        value_si: 1e-4,
        element: LocElement::Axis,
        dev_drf: Some([3e-5, 4e-5, -0.0]),
        dir_dev_rad: Some(0.0),
        actual_size: None,
        virtual_condition: None,
        stated: 2e-4,
        bonus: None,
    };
    let CValue::Obj(o) = rfs.to_cvalue().unwrap() else { panic!() };
    let keys: Vec<&str> = o.keys().map(String::as_str).collect();
    assert_eq!(keys, ["dev_drf", "dir_dev_rad", "element", "stated_m", "value_si"]);
    assert_eq!(items(&o["dev_drf"])[2], CValue::Str("0x0000000000000000".to_owned()));
    let full =
        LocPayload { actual_size: Some(0.01), virtual_condition: Some(0.0098), bonus: Some(1e-5), ..rfs.clone() };
    let schema = LocPayload::schema();
    for p in [&rfs, &full] {
        assert!(valid(&schema, &p.to_cvalue().unwrap()));
    }
    assert_eq!(LocPayload { bonus: Some(f64::NAN), ..rfs }.to_cvalue(), Err(LocError::NanInput));
}

/// AC-1, AC-3 and AC-4 of GDT.LOC.ORIENT.ZONE.
#[test]
fn orientation_of_a_plane() {
    let mut turned = 0;
    for case in items(get(&fixture("orient_plane_tilted.json"), "cases")) {
        let name = text(get(case, "name"));
        let drf = frame(get(case, "drf"));
        let points: Vec<V3> = list(get(case, "points")).into_iter().map(|p| drf.point(p)).collect();
        let direction = vec3(get(case, "direction"));
        let run = |policy| {
            orientation_value(
                Toleranced::Points(&points),
                OrientZoneKind::TwoPlanes,
                direction,
                &drf,
                policy,
                &ExactPose,
            )
        };
        let got = run(FreeRotationPolicy::Optimize).unwrap();
        near(got.value_m, num(get(case, "value_m")), TOL);
        if name.starts_with("free_rotation") {
            turned += 1;
            assert!(got.optimised, "{name}");
            assert_eq!(run(FreeRotationPolicy::Unsupported), Err(PoseError::Unsupported { reason: "free_rotation" }));
        } else {
            // The datum fixes this zone, so the policy says nothing about it.
            assert_eq!(run(FreeRotationPolicy::Unsupported).unwrap(), got);
            let (hi, lo) = got.extremes;
            assert_eq!(points[hi][2] - points[lo][2], got.value_m, "{name}");
        }
    }
    assert_eq!(turned, 6);
}

/// AC-2 of GDT.LOC.ORIENT.ZONE, and the refusals of the function.
#[test]
fn orientation_of_an_axis_and_of_line_elements() {
    let f = fixture("orient_axis_bowed.json");
    let drf = frame(get(&f, "drf"));
    let points: Vec<V3> = list(get(&f, "points")).into_iter().map(|p| drf.point(p)).collect();
    let up = vec3(get(&f, "direction"));
    let run = |e: Toleranced<'_>, z, d, drf: &DrfView| {
        orientation_value(e, z, d, drf, FreeRotationPolicy::Optimize, &ExactPose)
    };
    let got = run(Toleranced::Points(&points), OrientZoneKind::Cylinder, up, &drf).unwrap();
    near(got.value_m, num(get(&f, "value_m")), TOL);
    assert!(!got.optimised);

    // Line elements: 1, 3 and 2 um of spread.
    let lines: Vec<Vec<V3>> =
        [1.0, 3.0, 2.0].iter().map(|h| vec![[0.0, 0.0, 0.0], [0.01, 0.0, h * 1e-6], [0.02, 0.0, 0.0]]).collect();
    let worst = run(Toleranced::LineElements(&lines), OrientZoneKind::TwoPlanes, up, &drf).unwrap();
    assert_eq!((worst.value_m, worst.attaining_element, worst.extremes), (3e-6, Some(1), (1, 0)));

    let refused = |e, z, d| run(e, z, d, &drf).unwrap_err().code();
    assert_eq!(refused(Toleranced::Points(&[]), OrientZoneKind::TwoPlanes, up), "empty_points");
    assert_eq!(refused(Toleranced::Points(&points), OrientZoneKind::Cylinder, [0.0, 0.0, 1.1]), "non_unit_direction");
    let nan = [[0.0, f64::NAN, 0.0]];
    assert_eq!(refused(Toleranced::Points(&nan), OrientZoneKind::TwoPlanes, up), "nan_input");
    // An axis along a datum plane that lets it turn: no exact answer, so no value.
    let a_only =
        DrfView::new([0.0; 3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], up], DofSet::of(&[Dof::Tx, Dof::Ty, Dof::Rz]));
    let e = run(Toleranced::Points(&points), OrientZoneKind::Cylinder, [1.0, 0.0, 0.0], &a_only.unwrap());
    assert_eq!(e, Err(PoseError::Unsupported { reason: "free_rotation" }));
}

/// A face at 30 degrees to datum A alone: the zone may turn about the normal of A. The reference is a walk
/// round the whole turn in 20 000 steps, which shares no code with the bounds: the answer is never above
/// what it finds, and no further below than the size can fall within half a step.
#[test]
fn a_leaning_face_may_turn_about_the_datum() {
    let (sin, cos) = (0.5f64, 0.75f64.sqrt());
    let a_only = DrfView::new(
        [0.0; 3],
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        DofSet::of(&[Dof::Tx, Dof::Ty, Dof::Rz]),
    )
    .unwrap();
    let nominal = [0.0, sin, -cos];
    // Pseudo-random numbers between -1 and 1.
    let mut state = 7u64;
    let mut noise = || {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as f64 / f64::from(1u32 << 30) - 1.0
    };
    for case in 0..60 {
        // A face of 40 x 20 mm that is turned by up to 5 degrees and rough by up to 20 um; every fourth is rough
        // by 5 mm, so that the normal has several places with nearly the same size.
        let (turned, rough) = (0.087 * noise(), if case % 4 == 3 { 5e-3 } else { 2e-5 * noise().abs() });
        let points: Vec<V3> = (0..25)
            .map(|i| {
                let (u, v) = (0.01 * f64::from(i % 5), 0.005 * f64::from(i / 5));
                let off = rough * noise();
                let [x, y, z] = [u, v * cos + off * sin, v * sin - off * cos];
                [x * turned.cos() - y * turned.sin(), x * turned.sin() + y * turned.cos(), z]
            })
            .collect();
        let run = |points: &[V3], policy| {
            orientation_value(
                Toleranced::Points(points),
                OrientZoneKind::TwoPlanes,
                nominal,
                &a_only,
                policy,
                &ExactPose,
            )
        };
        let got = run(&points, FreeRotationPolicy::Optimize).unwrap();
        assert!(got.optimised);
        let size = |n: V3| {
            let h = points.iter().map(|p| p[0] * n[0] + p[1] * n[1] + p[2] * n[2]);
            let (low, high) = h.fold((f64::MAX, f64::MIN), |(l, g), x| (l.min(x), g.max(x)));
            high - low
        };
        let steps = 20_000;
        let round = |k: i32| f64::from(k) * std::f64::consts::TAU / f64::from(steps);
        let walked = (0..steps).map(|k| size([sin * round(k).cos(), sin * round(k).sin(), -cos]));
        let walked = walked.fold(f64::MAX, f64::min);
        // Two points are at most 46 mm apart across the axis.
        let fall = 0.055 * sin * round(1) / 2.0;
        assert!(got.value_m <= walked + 1e-15, "{case}: {} {walked}", got.value_m);
        assert!(got.value_m >= walked - fall, "{case}: {} {walked}", got.value_m);
        // The direction that is given has the size that is given, and stands at the angle.
        assert!((size(got.direction) - got.value_m).abs() < 1e-15 && (got.direction[2] + cos).abs() < 1e-15);
        // Turned about the datum, the face has the same size.
        let other: Vec<V3> = points.iter().map(|p| [-p[1] + 0.3, p[0] - 0.2, p[2]]).collect();
        near(run(&other, FreeRotationPolicy::Optimize).unwrap().value_m, got.value_m, 2.0 * TOL);
        let fixed = run(&points, FreeRotationPolicy::Unsupported);
        assert_eq!(fixed, Err(PoseError::Unsupported { reason: "free_rotation" }));
    }
}

/// AC-1, AC-2 and AC-4 of GDT.LOC.POS.RFS, and the least zone over the free moves.
#[test]
fn position_of_an_axis_and_of_a_centre() {
    let f = fixture("pos_hole_offset.json");
    for case in items(get(&f, "cases")) {
        let name = text(get(case, "name"));
        let drf = frame(get(case, "drf"));
        let axis = get(case, "axis");
        let up = vec3(get(case, "true_direction"));
        let nominal = TruePosition { point: vec3(get(case, "true_point")), direction: Some(up) };
        let d = vec3(get(axis, "direction"));
        // An axis that was derived the other way round has the same position.
        for d in [d, d.map(|x| -x)] {
            let axis = Axis::new(vec3(get(axis, "point")), d, num(get(axis, "extent"))).unwrap();
            let got = position_rfs(&DerivedElement::Axis(axis), &nominal, PosZone::Cylinder, &drf, &ExactPose).unwrap();
            assert!((got.value_m - num(get(case, "value_m"))).abs() < TOL, "{name}: {}", got.value_m);
            got.deviation.iter().zip(vec3(get(case, "deviation"))).for_each(|(g, w)| near(*g, w, TOL));
            if let CValue::Num(i) = get(case, "driving_index") {
                assert_eq!(got.driving_index as f64, *i, "{name}");
            }
            if let CValue::Str(_) = get(case, "direction_rad") {
                near(got.direction_rad.unwrap(), num(get(case, "direction_rad")), 1e-12);
            }
            assert_eq!(got.zone.optimised, !drf.free().is_empty(), "{name}");
        }
    }
    let c = get(&f, "centre");
    let nominal = TruePosition { point: vec3(get(c, "true_point")), direction: None };
    let got = position_of_centre(vec3(get(c, "centre")), &nominal, &frame(get(c, "drf")), &ExactPose).unwrap();
    near(got.value_m, num(get(c, "value_m")), TOL);
    got.deviation.iter().zip(vec3(get(c, "deviation"))).for_each(|(g, w)| near(*g, w, TOL));
}

/// AC-3 of GDT.LOC.POS.RFS: the solver gets the free degrees of freedom of the frame, and its
/// placement is what the result reports.
#[test]
fn position_hands_the_free_moves_to_the_solver() {
    struct Stub(RefCell<Vec<DofSet>>);
    impl ZonePose for Stub {
        fn place(&self, zone: &FreeZone, points: &[V3], free: DofSet) -> Result<Placed, PoseError> {
            self.0.borrow_mut().push(free);
            assert_eq!(points.len(), 2);
            assert!(matches!(zone, FreeZone::Cylinder { .. }));
            let (origin, direction) = ([9.0; 3], [0.0, 0.0, 1.0]);
            Ok(Placed { size_m: 0.5, driving_index: 1, opposite_index: None, origin, direction, optimised: true })
        }
    }
    let free = DofSet::of(&[Dof::Tx, Dof::Ty, Dof::Rz]);
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let drf = DrfView::new([0.0; 3], axes, free).unwrap();
    let axis = DerivedElement::Axis(Axis::new([0.0; 3], axes[2], 0.01).unwrap());
    let nominal = TruePosition { point: [0.0; 3], direction: Some(axes[2]) };
    let stub = Stub(RefCell::new(Vec::new()));
    let got = position_rfs(&axis, &nominal, PosZone::Cylinder, &drf, &stub).unwrap();
    assert_eq!((got.value_m, got.zone.origin, got.driving_index), (0.5, [9.0; 3], 1));
    assert_eq!(*stub.0.borrow(), [free]);
    let sphere = position_rfs(&axis, &nominal, PosZone::Sphere, &drf, &stub);
    assert_eq!(sphere.unwrap_err(), PosError::ZoneShape);
}
