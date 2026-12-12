//! Acceptance criteria of spec node GDT.ZONE.ZTYPE (AC-1 .. AC-5) for the zone shapes, plus
//! the error order and limits pinned in the leaf's Design. Expected values come from the
//! independent stdlib-Python reference `fixtures/gdt/zone/make_shapes_fixtures.py`:
//! `shapes_analytic.json` (exact-rational oracle) and `shapes_random_v1.json` (the pinned
//! binary64 expressions re-implemented in Python over 1 000 000 Philox points). The property
//! test checks invariants only and needs no expected values.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_geo_frame::Rigid;
use fid_gps::zone::shape::{Pose, Usage, ZoneError, ZoneInput, ZoneShape, P3};
use fid_num::rng::{Address, Cursor};
use std::collections::BTreeMap;
use std::path::Path;

fn fixture(name: &str) -> CValue {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt/zone").join(name);
    fid_canon::parse(&std::fs::read(path).unwrap()).unwrap()
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(m) => m,
        other => panic!("not an object: {other:?}"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        other => panic!("not an array: {other:?}"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        other => panic!("not a string: {other:?}"),
    }
}

fn int(v: &CValue) -> u64 {
    match v {
        CValue::Num(x) => {
            assert!(*x >= 0.0 && x.fract() == 0.0);
            *x as u64
        }
        other => panic!("not a number: {other:?}"),
    }
}

/// An f64 written as "0x" + 16 hex digits of its bits.
fn hf(v: &CValue) -> f64 {
    let s = st(v);
    f64::from_bits(u64::from_str_radix(s.strip_prefix("0x").unwrap(), 16).unwrap())
}

fn p3(v: &CValue) -> P3 {
    let a = arr(v);
    assert_eq!(a.len(), 3);
    [hf(&a[0]), hf(&a[1]), hf(&a[2])]
}

fn shape_of(v: &CValue) -> ZoneShape {
    let m = obj(v);
    match st(&m["kind"]) {
        "two_planes" => ZoneShape::TwoPlanes,
        "two_lines" => ZoneShape::TwoLines { plane: p3(&m["plane"]) },
        "cylinder" => ZoneShape::Cylinder,
        "circle" => ZoneShape::Circle { plane: p3(&m["plane"]) },
        "sphere" => ZoneShape::Sphere,
        "offset" => ZoneShape::Offset { disposition_shift: hf(&m["disposition_shift"]) },
        other => panic!("unknown shape {other}"),
    }
}

fn pose_of(v: &CValue) -> Pose {
    let m = obj(v);
    Pose::new(p3(&m["origin"]), p3(&m["direction"]))
}

/// Ordered distance in ulps between two finite doubles.
fn ulps(a: f64, b: f64) -> u64 {
    fn key(x: f64) -> i64 {
        let u = x.to_bits() as i64;
        if u >= 0 {
            u
        } else {
            -(u & i64::MAX)
        }
    }
    key(a).abs_diff(key(b))
}

struct Case {
    name: String,
    shape: ZoneShape,
    pose: Pose,
    points: Vec<P3>,
    deviations: Option<Vec<f64>>,
    expect: BTreeMap<String, CValue>,
}

impl Case {
    fn input(&self) -> ZoneInput<'_> {
        match &self.deviations {
            Some(d) => ZoneInput::Deviations { points: &self.points, deviations: d },
            None => ZoneInput::Points(&self.points),
        }
    }
}

fn analytic_cases() -> Vec<Case> {
    let v = fixture("shapes_analytic.json");
    assert_eq!(st(&obj(&v)["leaf"]), "GDT.ZONE.ZTYPE");
    arr(&obj(&v)["cases"])
        .iter()
        .map(|c| {
            let m = obj(c);
            Case {
                name: st(&m["name"]).to_string(),
                shape: shape_of(&m["shape"]),
                pose: pose_of(&m["pose"]),
                points: arr(&m["points"]).iter().map(p3).collect(),
                deviations: m.get("deviations").map(|d| arr(d).iter().map(hf).collect()),
                expect: obj(&m["expect"]).clone(),
            }
        })
        .collect()
}

/// AC-1 (sizes and driving indices), AC-2 (the `tie_*` cases) and AC-4 (the `err_*` cases).
#[test]
fn ac1_ac2_ac4_analytic_fixture() {
    let cases = analytic_cases();
    assert!(cases.len() >= 60);
    let (mut ok, mut err) = (0, 0);
    let mut classes = Vec::new();
    for c in &cases {
        let got = c.shape.usage(&c.pose, c.input());
        if let Some(code) = c.expect.get("error") {
            let e = got.expect_err(&c.name);
            assert_eq!(e.code(), st(code), "{}: {e}", c.name);
            err += 1;
            continue;
        }
        let u = got.unwrap_or_else(|e| panic!("{}: {e}", c.name));
        let want = hf(&c.expect["size"]);
        assert_eq!(u64::from(u.driving_index), int(&c.expect["index"]), "{}", c.name);
        // Every success case: the Design's absolute bound (plus 1 ulp of the expected size).
        let tol = hf(&c.expect["abs_tol"]);
        assert!((u.size_m - want).abs() <= tol, "{}: {} vs {want} (tol {tol:e})", c.name, u.size_m);
        // Stronger agreement only for the fixture classes that have it.
        match st(&c.expect["check"]) {
            "bits" => assert_eq!(u.size_m.to_bits(), want.to_bits(), "{}: {} vs {want}", c.name, u.size_m),
            "ulp1" => assert!(ulps(u.size_m, want) <= 1, "{}: {} vs {want}", c.name, u.size_m),
            "abs_bound" => {}
            other => panic!("{}: check class {other}", c.name),
        }
        classes.push(st(&c.expect["check"]).to_string());
        ok += 1;
    }
    assert!(ok >= 30 && err >= 30, "{ok} ok, {err} err");
    for class in ["bits", "ulp1", "abs_bound"] {
        assert!(classes.iter().any(|k| k == class), "{class}");
    }
    // The documented underflow: a point 1e-163 m off the reference reads size 0.
    let tiny = cases.iter().find(|c| c.name == "hard_sphere_1e_163").unwrap();
    assert_eq!(tiny.shape.usage(&tiny.pose, tiny.input()).unwrap().size_m, 0.0);
    // Every shape is covered by at least one successful and one empty-set case.
    for kind in ["two_planes", "two_lines", "cylinder", "circle", "sphere", "offset"] {
        assert!(cases.iter().any(|c| c.shape.name() == kind && c.expect.contains_key("size")), "{kind}");
        assert!(cases.iter().any(|c| c.shape.name() == kind && c.name.starts_with("err_empty")), "{kind}");
    }
}

/// AC-3: `contains` is true at the usage size (also the oracle's size when it is exact) and
/// false one f64 below it; error inputs give the same error as `usage`.
#[test]
fn ac3_contains_exact_boundary() {
    for c in analytic_cases() {
        let Ok(u) = c.shape.usage(&c.pose, c.input()) else {
            let e = c.shape.usage(&c.pose, c.input()).unwrap_err();
            assert_eq!(c.shape.contains(&c.pose, 1.0, c.input()), Err(e), "{}", c.name);
            continue;
        };
        assert_eq!(c.shape.contains(&c.pose, u.size_m, c.input()), Ok(true), "{}", c.name);
        assert_eq!(c.shape.contains(&c.pose, u.size_m.next_down(), c.input()), Ok(false), "{}", c.name);
        assert_eq!(c.shape.contains(&c.pose, u.size_m.next_up(), c.input()), Ok(true), "{}", c.name);
        if st(&c.expect["check"]) == "bits" {
            let want = hf(&c.expect["size"]);
            assert_eq!(c.shape.contains(&c.pose, want, c.input()), Ok(true), "{}", c.name);
            assert_eq!(c.shape.contains(&c.pose, want.next_down(), c.input()), Ok(false), "{}", c.name);
        }
    }
}

#[test]
fn contains_size_rules() {
    let pose = Pose::new([0.0; 3], [0.0, 0.0, 1.0]);
    let pts = [[0.0, 0.0, 0.25]];
    let s = ZoneShape::TwoPlanes;
    assert_eq!(s.contains(&pose, 0.5, ZoneInput::Points(&pts)), Ok(true));
    assert_eq!(s.contains(&pose, -0.5, ZoneInput::Points(&pts)), Ok(false));
    assert_eq!(s.contains(&pose, f64::NAN, ZoneInput::Points(&pts)), Err(ZoneError::NanInput));
    assert_eq!(s.contains(&pose, f64::INFINITY, ZoneInput::Points(&pts)), Err(ZoneError::NonFiniteInput));
    // Emptiness is checked before the size.
    assert_eq!(s.contains(&pose, f64::NAN, ZoneInput::Points(&[])), Err(ZoneError::EmptyPoints));
    // A zero-size zone contains points lying exactly on the datum plane, and -0.0 == 0.0.
    let on = [[3.0, -2.0, 0.0]];
    assert_eq!(s.contains(&pose, 0.0, ZoneInput::Points(&on)), Ok(true));
    assert_eq!(s.contains(&pose, -0.0, ZoneInput::Points(&on)), Ok(true));
}

/// AC-2 beyond the fixture: many identical maxima, the first wins, for every shape.
#[test]
fn ac2_first_of_many_ties() {
    let pose = Pose::new([0.0; 3], [0.0, 0.0, 1.0]);
    let pts: Vec<P3> = (0..100).map(|i| if i < 7 { [0.0, 0.0, 0.0] } else { [0.5, 0.0, 0.5] }).collect();
    let devs: Vec<f64> = (0..100).map(|i| if i < 7 { 0.0 } else { 0.5 }).collect();
    for shape in [
        ZoneShape::TwoPlanes,
        ZoneShape::TwoLines { plane: [0.0, 1.0, 0.0] },
        ZoneShape::Cylinder,
        ZoneShape::Circle { plane: [0.0, 0.0, 1.0] },
        ZoneShape::Sphere,
    ] {
        assert_eq!(shape.usage(&pose, ZoneInput::Points(&pts)).unwrap().driving_index, 7, "{}", shape.name());
    }
    let off = ZoneShape::Offset { disposition_shift: 0.0 };
    let u = off.usage(&pose, ZoneInput::Deviations { points: &pts, deviations: &devs }).unwrap();
    assert_eq!(u, Usage { size_m: 1.0, driving_index: 7 });
}

#[test]
fn error_details_and_display() {
    let pose = Pose::new([0.0; 3], [0.0, 0.0, 1.1]);
    let e = ZoneShape::TwoPlanes.usage(&pose, ZoneInput::Points(&[[0.0; 3]])).unwrap_err();
    match e {
        ZoneError::NonUnitDirection { norm } => assert!((norm - 1.1).abs() < 1e-15),
        other => panic!("{other:?}"),
    }
    assert!(e.to_string().starts_with("non_unit_direction"));
    let off = ZoneShape::Offset { disposition_shift: 0.0 };
    let e = off.usage(&pose, ZoneInput::Deviations { points: &[[0.0; 3]; 3], deviations: &[0.0; 2] }).unwrap_err();
    assert_eq!(e, ZoneError::DeviationCountMismatch { points: 3, deviations: 2 });
    assert_eq!(e.code(), "deviation_count_mismatch");
    let pose = Pose::new([0.0; 3], [0.0, 0.0, 1.0]);
    let e = ZoneShape::Sphere.usage(&pose, ZoneInput::Points(&[[0.0; 3], [1e200, 0.0, 0.0]])).unwrap_err();
    assert_eq!(e, ZoneError::Overflow { index: 1 });
    assert_eq!(e.to_string(), "overflow (point 1)");
}

#[test]
fn pose_from_rigid_copies_origin_and_local_z() {
    // A quarter turn about x: local z maps to -y.
    let r = [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]];
    let t = Rigid::new(r, [0.5, -0.25, 2.0]).unwrap();
    let pose = Pose::from_rigid(&t);
    assert_eq!(pose, Pose::new([0.5, -0.25, 2.0], [0.0, -1.0, 0.0]));
    // Two planes normal to -y through (., -0.25, .): a point at y = 0.5 is 0.75 away.
    let u = ZoneShape::TwoPlanes.usage(&pose, ZoneInput::Points(&[[9.0, 0.5, -4.0]])).unwrap();
    assert_eq!(u, Usage { size_m: 1.5, driving_index: 0 });
    let pose = Pose::from_rigid(&Rigid::IDENTITY);
    assert_eq!(pose, Pose::new([0.0; 3], [0.0, 0.0, 1.0]));
}

fn uniform_pm1(c: &mut Cursor) -> f64 {
    2.0 * c.uniform_f64() - 1.0
}

fn digest_hex(bytes: &[u8]) -> String {
    let d = fid_canon::digest_bytes(bytes).to_string();
    d.strip_prefix("sha256:").unwrap().to_string()
}

/// AC-5, part 1: 1 000 000 points from seed 0x5eed give the bits the Python re-implementation
/// of the pinned expressions gives (whole set and 1 000 chunks per shape); this test runs on
/// Linux, Windows, macOS and wasm32 in CI.
#[test]
fn ac5_one_million_points_bit_identical() {
    let v = fixture("shapes_random_v1.json");
    let m = obj(&v);
    assert_eq!(st(&m["seed"]), "0x5eed");
    let count = int(&m["count"]) as usize;
    let chunk = int(&m["chunk"]) as usize;
    assert_eq!((count, chunk), (1_000_000, 1_000));
    let mut c0 = Cursor::new(Address { seed: 0x5eed, stream: 0 }, 0);
    let pts: Vec<P3> = (0..count).map(|_| [uniform_pm1(&mut c0), uniform_pm1(&mut c0), uniform_pm1(&mut c0)]).collect();
    let mut c1 = Cursor::new(Address { seed: 0x5eed, stream: 1 }, 0);
    let devs: Vec<f64> = (0..count).map(|_| uniform_pm1(&mut c1)).collect();
    // The generators agree.
    for (i, p) in arr(&m["first_points"]).iter().enumerate() {
        assert_eq!(p3(p).map(f64::to_bits), pts[i].map(f64::to_bits));
    }
    for (i, d) in arr(&m["first_deviations"]).iter().enumerate() {
        assert_eq!(hf(d).to_bits(), devs[i].to_bits());
    }
    let pose = pose_of(&m["pose"]);
    let shapes = arr(&m["shapes"]);
    assert_eq!(shapes.len(), 6);
    for s in shapes {
        let s = obj(s);
        let shape = shape_of(&s["shape"]);
        let input = |a: usize, b: usize| match shape {
            ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts[a..b], deviations: &devs[a..b] },
            _ => ZoneInput::Points(&pts[a..b]),
        };
        let u = shape.usage(&pose, input(0, count)).unwrap();
        assert_eq!(u.size_m.to_bits(), hf(&s["size"]).to_bits(), "{}", shape.name());
        assert_eq!(u64::from(u.driving_index), int(&s["index"]), "{}", shape.name());
        assert_eq!(shape.contains(&pose, u.size_m, input(0, count)), Ok(true));
        let mut bytes = Vec::with_capacity(12 * count / chunk);
        for k in (0..count).step_by(chunk) {
            let uk = shape.usage(&pose, input(k, k + chunk)).unwrap();
            bytes.extend_from_slice(&uk.size_m.to_bits().to_le_bytes());
            bytes.extend_from_slice(&uk.driving_index.to_le_bytes());
        }
        assert_eq!(digest_hex(&bytes), st(&s["chunk_sha256"]), "{}", shape.name());
    }
}

fn unit(v: P3) -> Option<P3> {
    let n = ((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).sqrt();
    (n > 0.125).then(|| v.map(|x| x / n))
}

fn random_unit(c: &mut Cursor) -> P3 {
    loop {
        if let Some(u) = unit([uniform_pm1(c), uniform_pm1(c), uniform_pm1(c)]) {
            return u;
        }
    }
}

fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// AC-5, part 2: 10 000 seeded cases (seed 0x5eed, stream 2): the usage size is always
/// contained, the next lower f64 never is, and the driving index is the first point whose
/// own (single-point) usage equals the size, with no point exceeding it.
#[test]
fn ac5_property_contains_own_usage() {
    let mut c = Cursor::new(Address { seed: 0x5eed, stream: 2 }, 0);
    for case in 0..10_000 {
        let n = 1 + c.below(64).unwrap() as usize;
        let scale = [1e-3, 1.0, 1e3][c.below(3).unwrap() as usize];
        let origin = [uniform_pm1(&mut c), uniform_pm1(&mut c), uniform_pm1(&mut c)].map(|x| x * scale);
        let direction = random_unit(&mut c);
        let shape = match c.below(6).unwrap() {
            0 => ZoneShape::TwoPlanes,
            1 => loop {
                if let Some(plane) = unit(cross(direction, random_unit(&mut c))) {
                    break ZoneShape::TwoLines { plane };
                }
            },
            2 => ZoneShape::Cylinder,
            3 => ZoneShape::Circle { plane: random_unit(&mut c) },
            4 => ZoneShape::Sphere,
            _ => ZoneShape::Offset { disposition_shift: uniform_pm1(&mut c) * scale },
        };
        let pose = Pose::new(origin, direction);
        let pts: Vec<P3> = (0..n)
            .map(|_| [uniform_pm1(&mut c), uniform_pm1(&mut c), uniform_pm1(&mut c)].map(|x| x * scale))
            .collect();
        let devs: Vec<f64> = (0..n).map(|_| uniform_pm1(&mut c) * scale).collect();
        let input = |a: usize, b: usize| match shape {
            ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts[a..b], deviations: &devs[a..b] },
            _ => ZoneInput::Points(&pts[a..b]),
        };
        let u = shape.usage(&pose, input(0, n)).unwrap_or_else(|e| panic!("case {case}: {e}"));
        assert!(u.size_m >= 0.0);
        assert_eq!(shape.contains(&pose, u.size_m, input(0, n)), Ok(true), "case {case}");
        assert_eq!(shape.contains(&pose, u.size_m.next_down(), input(0, n)), Ok(false), "case {case}");
        let d = u.driving_index as usize;
        for j in 0..n {
            let s = shape.usage(&pose, input(j, j + 1)).unwrap().size_m;
            assert!(s <= u.size_m, "case {case} point {j}");
            if j < d {
                assert!(s < u.size_m, "case {case}: earlier tie {j} < {d}");
            } else if j == d {
                assert_eq!(s.to_bits(), u.size_m.to_bits(), "case {case}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Scalar reference oracle (verbatim original pinned-expression specification)
// used for bit-exact differential verification across all 6 shapes.
// ---------------------------------------------------------------------------

mod scalar_ref {
    use fid_gps::zone::shape::{Pose, Usage, ZoneError, ZoneInput, ZoneShape, IN_PLANE_TOL, MAX_POINTS, P3, UNIT_TOL};

    fn dot3(a: &P3, b: &P3) -> f64 {
        (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
    }

    fn sub(p: &P3, o: &P3) -> P3 {
        [p[0] - o[0], p[1] - o[1], p[2] - o[2]]
    }

    fn root(s: f64) -> f64 {
        if s.is_finite() {
            fid_num::f::sqrt(s).unwrap_or(f64::INFINITY)
        } else {
            f64::INFINITY
        }
    }

    fn off_axis(a: &P3, r: &P3) -> f64 {
        let h = dot3(a, r);
        let q = [r[0] - h * a[0], r[1] - h * a[1], r[2] - h * a[2]];
        root(dot3(&q, &q))
    }

    #[derive(Default)]
    struct Scan {
        nan: bool,
        inf: bool,
    }

    impl Scan {
        fn one(&mut self, x: f64) {
            self.nan |= x.is_nan();
            self.inf |= x.is_infinite();
        }
        fn vec(&mut self, v: &P3) {
            for x in v {
                self.one(*x);
            }
        }
        fn result(&self) -> Result<(), ZoneError> {
            if self.nan {
                Err(ZoneError::NanInput)
            } else if self.inf {
                Err(ZoneError::NonFiniteInput)
            } else {
                Ok(())
            }
        }
    }

    fn check_unit(d: &P3) -> Result<(), ZoneError> {
        let norm = root(dot3(d, d));
        if (norm - 1.0).abs() > UNIT_TOL {
            Err(ZoneError::NonUnitDirection { norm })
        } else {
            Ok(())
        }
    }

    fn index_u32(i: usize) -> Result<u32, ZoneError> {
        u32::try_from(i).map_err(|_| ZoneError::TooManyPoints { count: i })
    }

    fn max_doubled(n: usize, w: impl Fn(usize) -> f64) -> Result<Usage, ZoneError> {
        let mut best = 0.0;
        let mut best_i = 0usize;
        for i in 0..n {
            let wi = w(i);
            if !wi.is_finite() {
                return Err(ZoneError::Overflow { index: index_u32(i)? });
            }
            if i == 0 || wi > best {
                best = wi;
                best_i = i;
            }
        }
        let driving_index = index_u32(best_i)?;
        let size_m = 2.0 * best;
        if !size_m.is_finite() {
            return Err(ZoneError::Overflow { index: driving_index });
        }
        Ok(Usage { size_m, driving_index })
    }

    fn validate(shape: &ZoneShape, pose: &Pose, input: ZoneInput<'_>, size: Option<f64>) -> Result<(), ZoneError> {
        let is_offset = matches!(shape, ZoneShape::Offset { .. });
        let (points, deviations) = match input {
            ZoneInput::Points(points) if !is_offset => (points, None),
            ZoneInput::Deviations { points, deviations } if is_offset => (points, Some(deviations)),
            _ => return Err(ZoneError::InputKindMismatch),
        };
        if let Some(d) = deviations {
            if d.len() != points.len() {
                return Err(ZoneError::DeviationCountMismatch { points: points.len(), deviations: d.len() });
            }
        }
        if points.is_empty() {
            return Err(ZoneError::EmptyPoints);
        }
        if points.len() > MAX_POINTS {
            return Err(ZoneError::TooManyPoints { count: points.len() });
        }
        let mut scan = Scan::default();
        scan.vec(&pose.origin);
        scan.vec(&pose.direction);
        match shape {
            ZoneShape::TwoLines { plane } | ZoneShape::Circle { plane } => scan.vec(plane),
            ZoneShape::Offset { disposition_shift } => scan.one(*disposition_shift),
            ZoneShape::TwoPlanes | ZoneShape::Cylinder | ZoneShape::Sphere => {}
        }
        if let Some(s) = size {
            scan.one(s);
        }
        for p in points {
            scan.vec(p);
        }
        for d in deviations.unwrap_or(&[]) {
            scan.one(*d);
        }
        scan.result()?;

        check_unit(&pose.direction)?;
        match shape {
            ZoneShape::TwoLines { plane } => {
                check_unit(plane)?;
                let dot = dot3(&pose.direction, plane);
                if dot.abs() > IN_PLANE_TOL {
                    return Err(ZoneError::DirectionNotInPlane { dot });
                }
            }
            ZoneShape::Circle { plane } => check_unit(plane)?,
            _ => {}
        }
        Ok(())
    }

    fn evaluate(shape: &ZoneShape, pose: &Pose, input: ZoneInput<'_>) -> Result<Usage, ZoneError> {
        let o = &pose.origin;
        let n = &pose.direction;
        match (shape, input) {
            (ZoneShape::Offset { disposition_shift }, ZoneInput::Deviations { deviations, .. }) => {
                let c = *disposition_shift;
                max_doubled(deviations.len(), |i| (deviations[i] - c).abs())
            }
            (ZoneShape::TwoPlanes | ZoneShape::TwoLines { .. }, ZoneInput::Points(pts)) => {
                max_doubled(pts.len(), |i| dot3(n, &sub(&pts[i], o)).abs())
            }
            (ZoneShape::Cylinder, ZoneInput::Points(pts)) => max_doubled(pts.len(), |i| off_axis(n, &sub(&pts[i], o))),
            (ZoneShape::Circle { plane }, ZoneInput::Points(pts)) => {
                max_doubled(pts.len(), |i| off_axis(plane, &sub(&pts[i], o)))
            }
            (ZoneShape::Sphere, ZoneInput::Points(pts)) => max_doubled(pts.len(), |i| {
                let r = sub(&pts[i], o);
                root(dot3(&r, &r))
            }),
            _ => Err(ZoneError::InputKindMismatch),
        }
    }

    pub fn usage_ref(shape: &ZoneShape, pose: &Pose, input: ZoneInput<'_>) -> Result<Usage, ZoneError> {
        validate(shape, pose, input, None)?;
        evaluate(shape, pose, input)
    }

    pub fn contains_ref(shape: &ZoneShape, pose: &Pose, size: f64, input: ZoneInput<'_>) -> Result<bool, ZoneError> {
        validate(shape, pose, input, Some(size))?;
        Ok(evaluate(shape, pose, input)?.size_m <= size)
    }
}

fn assert_err_bit_eq(got: ZoneError, want: ZoneError, ctx: &str) {
    match (got, want) {
        (ZoneError::NonUnitDirection { norm: a }, ZoneError::NonUnitDirection { norm: b }) => {
            assert_eq!(a.to_bits(), b.to_bits(), "{ctx}: NonUnitDirection norm bits");
        }
        (ZoneError::DirectionNotInPlane { dot: a }, ZoneError::DirectionNotInPlane { dot: b }) => {
            assert_eq!(a.to_bits(), b.to_bits(), "{ctx}: DirectionNotInPlane dot bits");
        }
        (a, b) => assert_eq!(a, b, "{ctx}"),
    }
}

fn assert_usage_bit_eq(got: Result<Usage, ZoneError>, want: Result<Usage, ZoneError>, ctx: &str) {
    match (got, want) {
        (Ok(a), Ok(b)) => {
            assert_eq!(a.size_m.to_bits(), b.size_m.to_bits(), "{ctx}: size_m bits ({} vs {})", a.size_m, b.size_m);
            assert_eq!(a.driving_index, b.driving_index, "{ctx}: driving_index");
        }
        (Err(a), Err(b)) => assert_err_bit_eq(a, b, ctx),
        (a, b) => panic!("{ctx}: mismatch got={a:?} want={b:?}"),
    }
}

fn assert_contains_bit_eq(got: Result<bool, ZoneError>, want: Result<bool, ZoneError>, ctx: &str) {
    match (got, want) {
        (Ok(a), Ok(b)) => assert_eq!(a, b, "{ctx}: contains bool"),
        (Err(a), Err(b)) => assert_err_bit_eq(a, b, ctx),
        (a, b) => panic!("{ctx}: mismatch got={a:?} want={b:?}"),
    }
}

/// Group 1: 2-way and 3-way pigeonhole `sqrt` ties (`s_a < s_b` with `sqrt(s_a) == sqrt(s_b)`)
/// must preserve the lowest index both within chunk 0 and across chunk boundaries.
#[test]
fn pigeonhole_sqrt_ties_preserve_lowest_index() {
    let pose = Pose::new([0.0; 3], [0.0, 0.0, 1.0]);
    let round_shapes = [ZoneShape::Cylinder, ZoneShape::Circle { plane: [0.0, 0.0, 1.0] }, ZoneShape::Sphere];

    // 2-way pigeonhole pair: s0 = 1.0, s1 = 1.0 + 2^-52, sqrt(s0) == sqrt(s1) == 1.0.
    let p2_0: P3 = [1.0, 0.0, 0.0];
    let p2_1: P3 = [1.0, f64::from_bits(0x3e50_0000_0000_0000), 0.0];
    let s2_0 = p2_0[0] * p2_0[0] + p2_0[1] * p2_0[1];
    let s2_1 = p2_1[0] * p2_1[0] + p2_1[1] * p2_1[1];
    assert_eq!(s2_0.to_bits(), 0x3ff0_0000_0000_0000);
    assert_eq!(s2_1.to_bits(), 0x3ff0_0000_0000_0001);
    assert_eq!(fid_num::f::sqrt(s2_0).unwrap().to_bits(), fid_num::f::sqrt(s2_1).unwrap().to_bits());

    for shape in round_shapes {
        for pair in [[p2_0, p2_1], [p2_1, p2_0]] {
            // Within chunk 0
            let u = shape.usage(&pose, ZoneInput::Points(&pair)).unwrap();
            assert_eq!(u.size_m.to_bits(), 2.0_f64.to_bits(), "2-way in-chunk {}", shape.name());
            assert_eq!(u.driving_index, 0, "2-way in-chunk {}", shape.name());

            // Across chunk boundaries
            for (i0, i1) in [(0usize, 64usize), (63, 64), (64, 65), (63, 129)] {
                let mut pts = vec![[0.0; 3]; i1 + 5];
                pts[i0] = pair[0];
                pts[i1] = pair[1];
                let got = shape.usage(&pose, ZoneInput::Points(&pts));
                let want = scalar_ref::usage_ref(&shape, &pose, ZoneInput::Points(&pts));
                assert_usage_bit_eq(got, want, &format!("2-way ({i0},{i1}) {}", shape.name()));
                let u = got.unwrap();
                assert_eq!(u.driving_index, i0 as u32);
                assert_eq!(u.size_m.to_bits(), 2.0_f64.to_bits());
            }
        }
    }

    // 3-way pigeonhole triple: s0 < s1 < s2 all rounding to identical sqrt.
    let x = f64::from_bits(0x3ff6_a09e_667f_3bca);
    let q = [
        [x, f64::from_bits(0x3e5f_ffff_ffff_fffd), 0.0],
        [x, f64::from_bits(0x3e61_e377_9b97_f4a5), 0.0],
        [x, f64::from_bits(0x3e63_988e_1409_212b), 0.0],
    ];
    let sqs = q.map(|p| p[0] * p[0] + p[1] * p[1]);
    assert_eq!(sqs[0].to_bits(), 0x3fff_ffff_ffff_fffd);
    assert_eq!(sqs[1].to_bits(), 0x3fff_ffff_ffff_fffe);
    assert_eq!(sqs[2].to_bits(), 0x3fff_ffff_ffff_ffff);
    let want_r = f64::from_bits(0x3ff6_a09e_667f_3bcc);
    for s in sqs {
        assert_eq!(fid_num::f::sqrt(s).unwrap().to_bits(), want_r.to_bits());
    }
    let want_size_bits = (2.0 * want_r).to_bits();

    let perms = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    for shape in round_shapes {
        for perm in perms {
            // Within chunk 0 (n = 3)
            let tri = [q[perm[0]], q[perm[1]], q[perm[2]]];
            let got = shape.usage(&pose, ZoneInput::Points(&tri));
            let want = scalar_ref::usage_ref(&shape, &pose, ZoneInput::Points(&tri));
            assert_usage_bit_eq(got, want, &format!("3-way in-chunk {perm:?} {}", shape.name()));
            let u = got.unwrap();
            assert_eq!(u.driving_index, 0);
            assert_eq!(u.size_m.to_bits(), want_size_bits);

            // Across chunk boundaries: (0, 64, 129) and (63, 64, 65)
            for (i0, i1, i2) in [(0usize, 64usize, 129usize), (63, 64, 65)] {
                let mut pts = vec![[0.0; 3]; i2 + 4];
                pts[i0] = q[perm[0]];
                pts[i1] = q[perm[1]];
                pts[i2] = q[perm[2]];
                let got = shape.usage(&pose, ZoneInput::Points(&pts));
                let want = scalar_ref::usage_ref(&shape, &pose, ZoneInput::Points(&pts));
                assert_usage_bit_eq(got, want, &format!("3-way ({i0},{i1},{i2}) {perm:?} {}", shape.name()));
                let u = got.unwrap();
                assert_eq!(u.driving_index, i0 as u32);
                assert_eq!(u.size_m.to_bits(), want_size_bits);

                // Strictly larger point placed after a tightened pigeonhole tie still wins.
                pts.push([2.0, 0.0, 0.0]);
                let last = pts.len() - 1;
                let got2 = shape.usage(&pose, ZoneInput::Points(&pts));
                let want2 = scalar_ref::usage_ref(&shape, &pose, ZoneInput::Points(&pts));
                assert_usage_bit_eq(got2, want2, &format!("3-way+winner ({i0},{i1},{i2}) {}", shape.name()));
                assert_eq!(got2.unwrap().driving_index, last as u32);
            }
        }
    }
}

/// Group 2: Huge coordinates (`1e155..1e308`), exact overflow index across chunk boundaries,
/// doubling overflow, and `Offset` non-false-overflow on huge finite `points`.
#[test]
fn huge_coords_and_overflow_indices() {
    let pose = Pose::new([0.0; 3], [0.0, 0.0, 1.0]);
    let round_shapes = [ZoneShape::Cylinder, ZoneShape::Circle { plane: [0.0, 0.0, 1.0] }, ZoneShape::Sphere];
    let linear_shapes = [ZoneShape::TwoPlanes, ZoneShape::TwoLines { plane: [0.0, 1.0, 0.0] }];

    for idx in [0usize, 63, 64, 65, 199] {
        let n = idx + 5;
        // 1e155..1e200 overflows square in Cylinder/Circle/Sphere; finite in TwoPlanes/TwoLines/Offset.
        for huge in [1e155_f64, 1e200_f64] {
            let mut pts = vec![[0.0; 3]; n];
            pts[idx] = [huge, 0.0, huge];
            for shape in round_shapes {
                assert_eq!(
                    shape.usage(&pose, ZoneInput::Points(&pts)),
                    Err(ZoneError::Overflow { index: idx as u32 }),
                    "round huge={huge:e} idx={idx} {}",
                    shape.name()
                );
                assert_eq!(
                    shape.contains(&pose, 1.0, ZoneInput::Points(&pts)),
                    Err(ZoneError::Overflow { index: idx as u32 }),
                    "round contains huge={huge:e} idx={idx} {}",
                    shape.name()
                );
            }
            for shape in linear_shapes {
                let got = shape.usage(&pose, ZoneInput::Points(&pts));
                let want = scalar_ref::usage_ref(&shape, &pose, ZoneInput::Points(&pts));
                assert_usage_bit_eq(got, want, &format!("linear huge={huge:e} idx={idx} {}", shape.name()));
                assert_eq!(got.unwrap().driving_index, idx as u32);
            }
            let devs = vec![huge; n];
            let off = ZoneShape::Offset { disposition_shift: 0.0 };
            let got = off.usage(&pose, ZoneInput::Deviations { points: &pts, deviations: &devs });
            let want = scalar_ref::usage_ref(&off, &pose, ZoneInput::Deviations { points: &pts, deviations: &devs });
            assert_usage_bit_eq(got, want, &format!("offset huge={huge:e} idx={idx}"));
        }

        // 8e307: 2 * 8e307 = 1.6e308 < f64::MAX (finite in TwoPlanes/TwoLines/Offset).
        let mut pts_8 = vec![[0.0; 3]; n];
        pts_8[idx] = [0.0, 0.0, 8e307];
        for shape in linear_shapes {
            let u = shape.usage(&pose, ZoneInput::Points(&pts_8)).unwrap();
            assert_eq!(u.size_m.to_bits(), (2.0 * 8e307_f64).to_bits());
            assert_eq!(u.driving_index, idx as u32);
        }
        let mut devs_8 = vec![0.0; n];
        devs_8[idx] = 8e307;
        let off = ZoneShape::Offset { disposition_shift: 0.0 };
        let u = off.usage(&pose, ZoneInput::Deviations { points: &pts_8, deviations: &devs_8 }).unwrap();
        assert_eq!(u.size_m.to_bits(), (2.0 * 8e307_f64).to_bits());
        assert_eq!(u.driving_index, idx as u32);

        // 1e308: finite w, doubling overflows -> Overflow { index: driving_index }.
        let mut pts_dbl = vec![[0.0; 3]; n];
        pts_dbl[idx] = [0.0, 0.0, 1e308];
        for shape in linear_shapes {
            assert_eq!(shape.usage(&pose, ZoneInput::Points(&pts_dbl)), Err(ZoneError::Overflow { index: idx as u32 }));
            assert_eq!(
                shape.contains(&pose, 1.0, ZoneInput::Points(&pts_dbl)),
                Err(ZoneError::Overflow { index: idx as u32 })
            );
        }
        let mut devs_dbl = vec![0.0; n];
        devs_dbl[idx] = 1e308;
        assert_eq!(
            off.usage(&pose, ZoneInput::Deviations { points: &pts_dbl, deviations: &devs_dbl }),
            Err(ZoneError::Overflow { index: idx as u32 })
        );
    }

    // Two overflowing points: lowest overflowing index wins.
    let mut pts_two = vec![[0.0; 3]; 140];
    pts_two[64] = [1e200, 0.0, 0.0];
    pts_two[129] = [1e200, 0.0, 0.0];
    assert_eq!(ZoneShape::Sphere.usage(&pose, ZoneInput::Points(&pts_two)), Err(ZoneError::Overflow { index: 64 }));

    // Per-point overflow at idx 129 beats doubling-only overflow at idx 0.
    let shifted_pose = Pose::new([0.0, 0.0, -1e308], [0.0, 0.0, 1.0]);
    let mut pts_per_pt = vec![[0.0, 0.0, -1e308]; 140];
    pts_per_pt[0] = [0.0, 0.0, 0.0]; // w = 1e308 (finite, doubling overflows)
    pts_per_pt[129] = [0.0, 0.0, 1e308]; // r2 = 1e308 - (-1e308) = +Inf (per-point overflow)
    let got = ZoneShape::TwoPlanes.usage(&shifted_pose, ZoneInput::Points(&pts_per_pt));
    let want = scalar_ref::usage_ref(&ZoneShape::TwoPlanes, &shifted_pose, ZoneInput::Points(&pts_per_pt));
    assert_usage_bit_eq(got, want, "per-point overflow beats doubling overflow");
    assert_eq!(got, Err(ZoneError::Overflow { index: 129 }));

    // Offset with huge finite points `[1e308, -1e308, 1e308]` and finite devs MUST return Ok.
    let huge_pts = vec![[1e308, -1e308, 1e308]; 200];
    let mut small_devs = vec![0.001; 200];
    small_devs[131] = -0.005;
    let off = ZoneShape::Offset { disposition_shift: 0.002 };
    let got = off.usage(&pose, ZoneInput::Deviations { points: &huge_pts, deviations: &small_devs });
    let want = scalar_ref::usage_ref(&off, &pose, ZoneInput::Deviations { points: &huge_pts, deviations: &small_devs });
    assert_usage_bit_eq(got, want, "offset huge finite points must not false-overflow");
    assert_eq!(got.unwrap().driving_index, 131);
}

/// Group 3: Subnormals and underflow flush (`1e-160..1e-320` and `f64::from_bits(1)`)
/// across chunk boundaries for all 6 shapes.
#[test]
fn subnormals_and_underflow_parity() {
    let pose = Pose::new([0.0; 3], [0.0, 0.0, 1.0]);
    let shapes = [
        ZoneShape::TwoPlanes,
        ZoneShape::TwoLines { plane: [0.0, 1.0, 0.0] },
        ZoneShape::Cylinder,
        ZoneShape::Circle { plane: [0.0, 0.0, 1.0] },
        ZoneShape::Sphere,
        ZoneShape::Offset { disposition_shift: 0.0 },
    ];
    let flushed_vals = [1e-163_f64, 1e-200, 1e-320, f64::from_bits(1)];

    for n in [1usize, 64, 65, 130] {
        for v in flushed_vals {
            let pts = vec![[v, 0.0, v]; n];
            let devs = vec![v; n];
            for shape in shapes {
                let input = match shape {
                    ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
                    _ => ZoneInput::Points(&pts),
                };
                let got = shape.usage(&pose, input);
                let want = scalar_ref::usage_ref(&shape, &pose, input);
                assert_usage_bit_eq(got, want, &format!("subnormal n={n} v={v:e} {}", shape.name()));
                let u = got.unwrap();
                assert_eq!(u.driving_index, 0);
                if matches!(shape, ZoneShape::Cylinder | ZoneShape::Circle { .. } | ZoneShape::Sphere) {
                    assert_eq!(u.size_m.to_bits(), 0.0_f64.to_bits(), "flush to +0.0 {}", shape.name());
                }
            }
        }

        // Subnormal s_i > +0.0 (1e-160 -> s = 1e-320 subnormal > 0.0) beats flushed 1e-163 across chunks.
        for winner in [0usize, 63, 64, 65, 129] {
            if winner >= n {
                continue;
            }
            let mut pts = vec![[1e-163, 0.0, 1e-163]; n];
            pts[winner] = [1e-160, 0.0, 1e-160];
            let mut devs = vec![1e-163; n];
            devs[winner] = 1e-160;
            for shape in shapes {
                let input = match shape {
                    ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
                    _ => ZoneInput::Points(&pts),
                };
                let got = shape.usage(&pose, input);
                let want = scalar_ref::usage_ref(&shape, &pose, input);
                assert_usage_bit_eq(got, want, &format!("subnormal beat n={n} w={winner} {}", shape.name()));
                assert_eq!(got.unwrap().driving_index, winner as u32);
                assert!(got.unwrap().size_m > 0.0);
            }
        }
    }
}

/// Group 4: Signed zeros (`-0.0`) always produce `+0.0` (`0x0000_0000_0000_0000`),
/// `driving_index == 0`, and `contains(-0.0) == Ok(true)`.
#[test]
fn signed_zeros_produce_positive_zero_size() {
    let pose = Pose::new([-0.0; 3], [-1.0, 0.0, 0.0]);
    let shapes = [
        ZoneShape::TwoPlanes,
        ZoneShape::TwoLines { plane: [0.0, -1.0, 0.0] },
        ZoneShape::Cylinder,
        ZoneShape::Circle { plane: [0.0, 0.0, -1.0] },
        ZoneShape::Sphere,
        ZoneShape::Offset { disposition_shift: -0.0 },
    ];
    for n in [1usize, 64, 65, 130] {
        let pts = vec![[-0.0; 3]; n];
        let devs = vec![-0.0; n];
        for shape in shapes {
            let input = match shape {
                ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
                _ => ZoneInput::Points(&pts),
            };
            let u = shape.usage(&pose, input).unwrap();
            assert_eq!(u.size_m.to_bits(), 0.0_f64.to_bits(), "signed zero n={n} {}", shape.name());
            assert_eq!(u.driving_index, 0, "signed zero idx n={n} {}", shape.name());
            assert_eq!(shape.contains(&pose, -0.0, input), Ok(true));
            assert_eq!(shape.contains(&pose, 0.0, input), Ok(true));
            assert_eq!(shape.contains(&pose, (-0.0_f64).next_down(), input), Ok(false));
        }
    }
}

/// Group 5: `NaN`, `+Inf`, and `-Inf` in every coordinate `(0, 1, 2)` and deviation at
/// chunk boundaries (`0, 1, 63, 64, 65, 127, 128, last`) across all 6 shapes and both
/// axis-aligned (`0.0 * Inf = NaN` edge) and tilted poses.
#[test]
fn nan_and_inf_at_chunk_boundaries() {
    let inv63 = 1.0 / 63.0;
    let tilted_dir = [-38.0 * inv63, -34.0 * inv63, 37.0 * inv63];
    let tilted_plane = [31.0 * inv63, -53.0 * inv63, -16.0 * inv63];
    let poses_and_shapes: [(Pose, [ZoneShape; 6]); 2] = [
        (
            Pose::new([0.0; 3], [0.0, 0.0, 1.0]),
            [
                ZoneShape::TwoPlanes,
                ZoneShape::TwoLines { plane: [0.0, 1.0, 0.0] },
                ZoneShape::Cylinder,
                ZoneShape::Circle { plane: [0.0, 0.0, 1.0] },
                ZoneShape::Sphere,
                ZoneShape::Offset { disposition_shift: 0.25 },
            ],
        ),
        (
            Pose::new([0.0625, -0.03125, 0.046875], tilted_dir),
            [
                ZoneShape::TwoPlanes,
                ZoneShape::TwoLines { plane: tilted_plane },
                ZoneShape::Cylinder,
                ZoneShape::Circle { plane: tilted_plane },
                ZoneShape::Sphere,
                ZoneShape::Offset { disposition_shift: -0.125 },
            ],
        ),
    ];

    for (pose, shapes) in poses_and_shapes {
        for n in [1usize, 2, 63, 64, 65, 128, 129, 200] {
            let mut positions = vec![0usize, 1, 63, 64, 65, 127, 128, n - 1];
            positions.retain(|&i| i < n);
            positions.sort_unstable();
            positions.dedup();

            for &idx in &positions {
                for (bad, want) in [
                    (f64::NAN, ZoneError::NanInput),
                    (f64::INFINITY, ZoneError::NonFiniteInput),
                    (f64::NEG_INFINITY, ZoneError::NonFiniteInput),
                ] {
                    for coord in 0..3 {
                        let mut pts = vec![[0.1, -0.2, 0.3]; n];
                        pts[idx][coord] = bad;
                        let devs = vec![0.05; n];
                        for shape in shapes {
                            let input = match shape {
                                ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
                                _ => ZoneInput::Points(&pts),
                            };
                            assert_eq!(
                                shape.usage(&pose, input),
                                Err(want),
                                "pt bad={bad} n={n} idx={idx} c={coord} {}",
                                shape.name()
                            );
                            assert_eq!(
                                shape.contains(&pose, 10.0, input),
                                Err(want),
                                "pt contains bad={bad} n={n} idx={idx} c={coord} {}",
                                shape.name()
                            );
                        }
                    }
                    // Also inject bad value into deviations for Offset.
                    let pts = vec![[0.1, -0.2, 0.3]; n];
                    let mut devs = vec![0.05; n];
                    devs[idx] = bad;
                    let off = shapes[5];
                    let input = ZoneInput::Deviations { points: &pts, deviations: &devs };
                    assert_eq!(off.usage(&pose, input), Err(want));
                    assert_eq!(off.contains(&pose, 10.0, input), Err(want));
                }
            }
        }
    }
}

/// Group 6: Full cross-precedence error matrix across chunks (`n = 200`) for all 6 shapes.
#[test]
fn error_precedence_exhaustive() {
    let n = 200usize;
    let valid_pose = Pose::new([0.0; 3], [0.0, 0.0, 1.0]);
    let bad_dir_pose = Pose::new([0.0; 3], [0.0, 0.0, 2.0]);
    let inf_origin_pose = Pose::new([f64::NEG_INFINITY, 0.0, 0.0], [0.0, 0.0, 1.0]);

    let shapes = [
        ZoneShape::TwoPlanes,
        ZoneShape::TwoLines { plane: [0.0, 1.0, 0.0] },
        ZoneShape::Cylinder,
        ZoneShape::Circle { plane: [0.0, 0.0, 1.0] },
        ZoneShape::Sphere,
        ZoneShape::Offset { disposition_shift: 0.0 },
    ];

    // (a) Invalid NonUnitDirection + NaN at idx 199 -> NanInput.
    // (b) Invalid NonUnitDirection + ±Inf at idx 199 -> NonFiniteInput.
    for (bad, want) in [
        (f64::NAN, ZoneError::NanInput),
        (f64::INFINITY, ZoneError::NonFiniteInput),
        (f64::NEG_INFINITY, ZoneError::NonFiniteInput),
    ] {
        let mut pts = vec![[0.0; 3]; n];
        pts[199] = [0.0, bad, 0.0];
        let devs = vec![0.0; n];
        for shape in shapes {
            let input = match shape {
                ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
                _ => ZoneInput::Points(&pts),
            };
            assert_eq!(shape.usage(&bad_dir_pose, input), Err(want), "(a/b) dir {}", shape.name());
            assert_eq!(shape.contains(&bad_dir_pose, 1.0, input), Err(want), "(a/b) dir contains {}", shape.name());
        }
        // Also DirectionNotInPlane (TwoLines) and non-unit plane (TwoLines, Circle).
        let not_in_plane = ZoneShape::TwoLines { plane: [0.0, 0.0, 1.0] };
        assert_eq!(not_in_plane.usage(&valid_pose, ZoneInput::Points(&pts)), Err(want));
        let bad_plane_lines = ZoneShape::TwoLines { plane: [0.0, 2.0, 0.0] };
        assert_eq!(bad_plane_lines.usage(&valid_pose, ZoneInput::Points(&pts)), Err(want));
        let bad_plane_circle = ZoneShape::Circle { plane: [0.0, 0.0, 2.0] };
        assert_eq!(bad_plane_circle.usage(&valid_pose, ZoneInput::Points(&pts)), Err(want));
    }

    // (c) Overflow at idx 0 + NaN at idx 199 -> NanInput.
    // (d) Overflow at idx 0 + ±Inf at idx 199 -> NonFiniteInput.
    for (bad, want) in [
        (f64::NAN, ZoneError::NanInput),
        (f64::INFINITY, ZoneError::NonFiniteInput),
        (f64::NEG_INFINITY, ZoneError::NonFiniteInput),
    ] {
        for shape in shapes {
            let mut pts = vec![[0.0; 3]; n];
            let mut devs = vec![0.0; n];
            match shape {
                ZoneShape::TwoPlanes | ZoneShape::TwoLines { .. } => pts[0] = [0.0, 0.0, 1e308],
                ZoneShape::Cylinder | ZoneShape::Circle { .. } | ZoneShape::Sphere => pts[0] = [1e200, 0.0, 0.0],
                ZoneShape::Offset { .. } => devs[0] = 1e308,
            }
            pts[199] = [bad, 0.0, 0.0];
            let input = match shape {
                ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
                _ => ZoneInput::Points(&pts),
            };
            let got = shape.usage(&valid_pose, input);
            let expected = scalar_ref::usage_ref(&shape, &valid_pose, input);
            assert_usage_bit_eq(got, expected, &format!("(c/d) {}", shape.name()));
            assert_eq!(got, Err(want));
        }
    }

    // (e) +Inf at idx 0 + NaN at idx 199 -> NanInput.
    for shape in shapes {
        let mut pts = vec![[0.0; 3]; n];
        pts[0] = [f64::INFINITY, 0.0, 0.0];
        pts[199] = [0.0, 0.0, f64::NAN];
        let devs = vec![0.0; n];
        let input = match shape {
            ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
            _ => ZoneInput::Points(&pts),
        };
        assert_eq!(shape.usage(&valid_pose, input), Err(ZoneError::NanInput), "(e) {}", shape.name());
    }

    // (f) contains(f64::INFINITY) + NaN at idx 199 -> NanInput; inf pose origin + NaN at idx 199 -> NanInput.
    for shape in shapes {
        let mut pts = vec![[0.0; 3]; n];
        pts[199] = [0.0, f64::NAN, 0.0];
        let devs = vec![0.0; n];
        let input = match shape {
            ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
            _ => ZoneInput::Points(&pts),
        };
        assert_eq!(
            shape.contains(&valid_pose, f64::INFINITY, input),
            Err(ZoneError::NanInput),
            "(f) size {}",
            shape.name()
        );
        assert_eq!(shape.usage(&inf_origin_pose, input), Err(ZoneError::NanInput), "(f) origin {}", shape.name());
    }

    // (g) contains(-1.0) + Overflow at idx 199 -> Overflow { index: 199 } (never early-exits Ok(false)).
    for shape in shapes {
        let mut pts = vec![[0.0; 3]; n];
        let mut devs = vec![0.0; n];
        match shape {
            ZoneShape::TwoPlanes | ZoneShape::TwoLines { .. } => pts[199] = [0.0, 0.0, 1e308],
            ZoneShape::Cylinder | ZoneShape::Circle { .. } | ZoneShape::Sphere => pts[199] = [1e200, 0.0, 0.0],
            ZoneShape::Offset { .. } => devs[199] = 1e308,
        }
        let input = match shape {
            ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
            _ => ZoneInput::Points(&pts),
        };
        assert_eq!(
            shape.contains(&valid_pose, -1.0, input),
            Err(ZoneError::Overflow { index: 199 }),
            "(g) {}",
            shape.name()
        );
    }

    // (h) Offset Overflow dev at idx 0 (both per-point and doubling) + NaN/Inf point at idx 199.
    for (shift, bad, want) in [
        (-f64::MAX, f64::NAN, ZoneError::NanInput),
        (-f64::MAX, f64::INFINITY, ZoneError::NonFiniteInput),
        (0.0, f64::NAN, ZoneError::NanInput),
        (0.0, f64::NEG_INFINITY, ZoneError::NonFiniteInput),
    ] {
        let mut pts = vec![[0.0; 3]; n];
        pts[199] = [0.0, 0.0, bad];
        let mut devs = vec![0.0; n];
        devs[0] = f64::MAX;
        let off = ZoneShape::Offset { disposition_shift: shift };
        assert_eq!(off.usage(&valid_pose, ZoneInput::Deviations { points: &pts, deviations: &devs }), Err(want));
    }

    // (i) Offset Inf point at idx 0 + NaN dev at idx 199 -> NanInput (and vice versa).
    {
        let mut pts = vec![[0.0; 3]; n];
        pts[0] = [f64::INFINITY, 0.0, 0.0];
        let mut devs = vec![0.0; n];
        devs[199] = f64::NAN;
        let off = ZoneShape::Offset { disposition_shift: 0.0 };
        assert_eq!(
            off.usage(&valid_pose, ZoneInput::Deviations { points: &pts, deviations: &devs }),
            Err(ZoneError::NanInput)
        );
    }
    {
        let mut pts = vec![[0.0; 3]; n];
        pts[199] = [0.0, f64::NAN, 0.0];
        let mut devs = vec![0.0; n];
        devs[0] = f64::NEG_INFINITY;
        let off = ZoneShape::Offset { disposition_shift: 0.0 };
        assert_eq!(
            off.usage(&valid_pose, ZoneInput::Deviations { points: &pts, deviations: &devs }),
            Err(ZoneError::NanInput)
        );
    }
}

/// Group 7: 2,400-case differential property test comparing the optimized implementation
/// bit-for-bit against the verbatim original scalar oracle across chunk boundaries,
/// ascending/descending/all-ties distributions, tilted & axis-aligned poses, and fault injection.
#[test]
fn reference_oracle_bit_exact_parity() {
    let mut c = Cursor::new(Address { seed: 0x5eed_cafe, stream: 7 }, 0);
    let sizes = [1usize, 2, 3, 63, 64, 65, 127, 128, 129, 257];
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    for case in 0..2_400usize {
        let n = sizes[case % sizes.len()];
        let scale = [1e-160, 1e-6, 1.0, 1e6][c.below(4).unwrap() as usize];
        let axis_aligned = (case & 1) == 0;
        let direction = if axis_aligned { axes[c.below(3).unwrap() as usize] } else { random_unit(&mut c) };
        let origin = [uniform_pm1(&mut c), uniform_pm1(&mut c), uniform_pm1(&mut c)].map(|x| x * scale);
        let mut pose = Pose::new(origin, direction);

        let shape = match case % 6 {
            0 => ZoneShape::TwoPlanes,
            1 => {
                let plane = if axis_aligned {
                    axes[(c.below(2).unwrap() as usize + 1) % 3]
                } else {
                    loop {
                        if let Some(pl) = unit(cross(direction, random_unit(&mut c))) {
                            break pl;
                        }
                    }
                };
                // Ensure axis-aligned plane is orthogonal to direction unless fault-injecting.
                let plane = if (direction[0] * plane[0] + direction[1] * plane[1] + direction[2] * plane[2]).abs() > 0.5
                {
                    [direction[1], direction[2], direction[0]]
                } else {
                    plane
                };
                ZoneShape::TwoLines { plane }
            }
            2 => ZoneShape::Cylinder,
            3 => ZoneShape::Circle {
                plane: if axis_aligned { axes[c.below(3).unwrap() as usize] } else { random_unit(&mut c) },
            },
            4 => ZoneShape::Sphere,
            _ => ZoneShape::Offset { disposition_shift: uniform_pm1(&mut c) * scale },
        };

        let pattern = (case / 6) % 5;
        let mut pts: Vec<P3> = Vec::with_capacity(n);
        let mut devs: Vec<f64> = Vec::with_capacity(n);
        let base_p = [uniform_pm1(&mut c) * scale, uniform_pm1(&mut c) * scale, uniform_pm1(&mut c) * scale];
        let base_d = uniform_pm1(&mut c) * scale;
        for i in 0..n {
            match pattern {
                // Strictly ascending magnitude (worst-case every-chunk rescan).
                0 => {
                    let t = (i as f64 + 1.0) / (n as f64);
                    pts.push([origin[0] + t * scale, origin[1] + 0.5 * t * scale, origin[2] - 0.25 * t * scale]);
                    devs.push(t * scale);
                }
                // Strictly descending magnitude (maximum pruning).
                1 => {
                    let t = ((n - i) as f64) / (n as f64);
                    pts.push([origin[0] + t * scale, origin[1] - 0.5 * t * scale, origin[2] + 0.25 * t * scale]);
                    devs.push(t * scale);
                }
                // All ties.
                2 => {
                    pts.push(base_p);
                    devs.push(base_d);
                }
                // Random points.
                _ => {
                    pts.push([uniform_pm1(&mut c), uniform_pm1(&mut c), uniform_pm1(&mut c)].map(|x| x * scale));
                    devs.push(uniform_pm1(&mut c) * scale);
                }
            }
        }

        // Periodic fault injection (~20% of cases).
        let mut contains_size = 0.5 * scale;
        if pattern == 4 {
            let fault = c.below(8).unwrap();
            let idx = c.below(n as u64).unwrap() as usize;
            let coord = c.below(3).unwrap() as usize;
            match fault {
                0 => pts[idx][coord] = f64::NAN,
                1 => pts[idx][coord] = f64::INFINITY,
                2 => pts[idx][coord] = f64::NEG_INFINITY,
                3 => {
                    pts[idx][coord] = 1e200;
                    devs[idx] = 1e308;
                }
                4 => pose.direction[0] *= 1.5,
                5 => {
                    pose.origin[coord] = f64::INFINITY;
                    if c.below(2).unwrap() == 0 {
                        pts[n - 1][0] = f64::NAN;
                    }
                }
                6 => {
                    devs[idx] = f64::NAN;
                    pts[0][0] = f64::INFINITY;
                }
                _ => contains_size = if c.below(2).unwrap() == 0 { f64::NAN } else { -1.0 },
            }
        }

        let input = match shape {
            ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
            _ => ZoneInput::Points(&pts),
        };
        let ctx = format!("case={case} n={n} pat={pattern} {}", shape.name());
        assert_usage_bit_eq(shape.usage(&pose, input), scalar_ref::usage_ref(&shape, &pose, input), &ctx);
        assert_contains_bit_eq(
            shape.contains(&pose, contains_size, input),
            scalar_ref::contains_ref(&shape, &pose, contains_size, input),
            &ctx,
        );
    }
}

/// Group 8: 10,000-point tilted and axis-aligned clouds with planted ties (`137`, `2911`)
/// across all 6 shapes: bit-exact scalar oracle agreement, exact `contains` boundary,
/// and 5-run D0 determinism.
#[test]
fn ten_k_tilted_and_axis_aligned_d0() {
    const N: usize = 10_000;
    const PRIMARY: usize = 137;
    const TIE: usize = 2911;

    // Exact rational SO(3) rotation from quaternion [7, 2, -3, 1] (nq = 63).
    let q = [7.0_f64, 2.0, -3.0, 1.0];
    let nq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    let (w, x, y, z) = (q[0], q[1], q[2], q[3]);
    let rot = [
        [(w * w + x * x - y * y - z * z) / nq, 2.0 * (x * y - w * z) / nq, 2.0 * (x * z + w * y) / nq],
        [2.0 * (x * y + w * z) / nq, (w * w - x * x + y * y - z * z) / nq, 2.0 * (y * z - w * x) / nq],
        [2.0 * (x * z - w * y) / nq, 2.0 * (y * z + w * x) / nq, (w * w - x * x - y * y + z * z) / nq],
    ];
    let tilted_rigid = Rigid::new(rot, [0.0625, -0.03125, 0.046875]).unwrap();
    let tilted_pose = Pose::from_rigid(&tilted_rigid);
    let tilted_u = [rot[0][0], rot[1][0], rot[2][0]];
    let tilted_v = [rot[0][1], rot[1][1], rot[2][1]];
    let tilted_n = tilted_pose.direction;

    let configs: [(&str, Pose, P3, P3, P3); 2] = [
        ("tilted", tilted_pose, tilted_u, tilted_v, tilted_n),
        ("axis", Pose::new([0.0; 3], [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ];

    for (label, pose, u_ax, v_ax, n_ax) in configs {
        let mut c = Cursor::new(Address { seed: 0x20ce_1000, stream: if label == "tilted" { 0 } else { 1 } }, 0);
        let o = pose.origin;
        let peak_d = 2.0e-5_f64;
        let mut pts = Vec::with_capacity(N);
        let mut devs = Vec::with_capacity(N);
        for i in 0..N {
            let (su, sv, sw, dev) = if i == PRIMARY || i == TIE {
                (0.6 * peak_d, 0.8 * peak_d, peak_d, peak_d)
            } else {
                (
                    0.5 * peak_d * uniform_pm1(&mut c),
                    0.5 * peak_d * uniform_pm1(&mut c),
                    0.85 * peak_d * uniform_pm1(&mut c),
                    0.85 * peak_d * uniform_pm1(&mut c),
                )
            };
            pts.push([
                o[0] + su * u_ax[0] + sv * v_ax[0] + sw * n_ax[0],
                o[1] + su * u_ax[1] + sv * v_ax[1] + sw * n_ax[1],
                o[2] + su * u_ax[2] + sv * v_ax[2] + sw * n_ax[2],
            ]);
            devs.push(dev);
        }

        let shapes = [
            ZoneShape::TwoPlanes,
            ZoneShape::TwoLines { plane: u_ax },
            ZoneShape::Cylinder,
            ZoneShape::Circle { plane: n_ax },
            ZoneShape::Sphere,
            ZoneShape::Offset { disposition_shift: 0.0 },
        ];
        for shape in shapes {
            let input = match shape {
                ZoneShape::Offset { .. } => ZoneInput::Deviations { points: &pts, deviations: &devs },
                _ => ZoneInput::Points(&pts),
            };
            let want = scalar_ref::usage_ref(&shape, &pose, input).unwrap();
            assert_eq!(want.driving_index, PRIMARY as u32, "{label} {}", shape.name());
            let mut first = None;
            for rep in 0..5 {
                let got = shape.usage(&pose, input).unwrap();
                assert_usage_bit_eq(Ok(got), Ok(want), &format!("{label} rep={rep} {}", shape.name()));
                if let Some(prev) = first {
                    assert_usage_bit_eq(Ok(got), Ok(prev), &format!("{label} d0 rep={rep} {}", shape.name()));
                } else {
                    first = Some(got);
                }
            }
            let u = first.unwrap();
            assert_eq!(shape.contains(&pose, u.size_m, input), Ok(true), "{label} {}", shape.name());
            assert_eq!(shape.contains(&pose, u.size_m.next_down(), input), Ok(false), "{label} {}", shape.name());
        }
    }
}
