//! Acceptance tests AC-1..AC-4 for `KRN.CONS.OPS.INTLIN` (`fid_construct::ops_intlin`).
//!
//! Fixture `fixtures/cons/intlin-v1` is written by the standard-library Python generator
//! `fixtures/cons/make_intlin_fixtures.py`: exact rational references (AC-1 to AC-3) and
//! SHA-256 digests of an independent IEEE-754 model of the pinned arithmetic (AC-4). No
//! expected value comes from this crate. Uses `include_str!` so every test runs identically
//! on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::f64::consts::FRAC_PI_2;

use fid_construct::contract::{
    harness, run, ConstructError, ConstructParams, ConstructedElement, Construction, DependencyDecl, ElementGeom,
    ElementId, InputKind, Inputs, Measure, QuantityKind, Scalar, UndefinedReason,
};
use fid_construct::ops_intlin::{
    IntersectDiagnostics, IntersectLineLine, IntersectLinePlane, IntersectPlane3, IntersectPlanePlane, LineLineRule,
    ALG_INTERSECT_LINE_LINE, ALG_INTERSECT_LINE_PLANE, ALG_INTERSECT_PLANE3, ALG_INTERSECT_PLANE_PLANE, PARAM_RULE,
};
use fid_fit::contract::{FittedFeature, PointsView, Primitive};
use fid_kci::kci::sha256_digest;

const LINE_LINE_3D: &str = include_str!("../../../fixtures/cons/intlin-v1/line_line_3d.tsv");
const LINE_LINE_2D: &str = include_str!("../../../fixtures/cons/intlin-v1/line_line_2d.tsv");
const LINE_PLANE: &str = include_str!("../../../fixtures/cons/intlin-v1/line_plane.tsv");
const PLANE_PLANE: &str = include_str!("../../../fixtures/cons/intlin-v1/plane_plane.tsv");
const PLANE3: &str = include_str!("../../../fixtures/cons/intlin-v1/plane3.tsv");
const SKEW: &str = include_str!("../../../fixtures/cons/intlin-v1/skew.tsv");
const NEAR_PARALLEL: &str = include_str!("../../../fixtures/cons/intlin-v1/near_parallel.tsv");
const PINS: &str = include_str!("../../../fixtures/cons/intlin-v1/pins.tsv");

/// AC-1 tolerance: relative to `max(1 m, |reference point|)`; absolute for unit directions.
const REL_TOL: f64 = 1e-12;
/// Tolerance of a measured angle against its exact reference, radians.
const ANGLE_TOL: f64 = 1e-12;

// ------------------------------------------------------------------ fixture access

fn data_lines(tsv: &'static str) -> impl Iterator<Item = &'static str> {
    tsv.lines().filter(|l| !l.is_empty() && !l.starts_with('#'))
}

fn unhex(s: &str) -> f64 {
    assert_eq!(s.len(), 16, "{s}");
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

fn rows(tsv: &'static str) -> Vec<Vec<f64>> {
    data_lines(tsv).map(|l| l.split('\t').map(unhex).collect()).collect()
}

fn pin(key: &str) -> &'static str {
    let found = data_lines(PINS).find_map(|l| l.split_once('\t').filter(|(k, _)| *k == key).map(|(_, v)| v));
    found.unwrap_or_else(|| panic!("no pin {key}"))
}

fn params() -> ConstructParams {
    ConstructParams::new(unhex(pin("angular_threshold")), unhex(pin("distance_threshold"))).unwrap()
}

fn digest(bytes: &[u8]) -> String {
    sha256_digest(bytes).as_str().to_string()
}

fn id(n: u8) -> ElementId {
    ElementId::parse(&format!("00000000-0000-7000-8000-00000000000{n}")).unwrap()
}

fn v3(r: &[f64], i: usize) -> [f64; 3] {
    [r[i], r[i + 1], r[i + 2]]
}

fn line3(p: [f64; 3], d: [f64; 3]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Line3 { p, d })
}

fn line2(p: [f64; 2], d: [f64; 2]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Line2 { p, d })
}

fn plane(p: [f64; 3], n: [f64; 3]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Plane { p, n })
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// `max(1, |a|)`: the length scale the AC-1 tolerance is relative to.
fn size(a: [f64; 3]) -> f64 {
    let n = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if n > 1.0 {
        n
    } else {
        1.0
    }
}

fn neg(a: [f64; 3]) -> [f64; 3] {
    [-a[0], -a[1], -a[2]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Distance from `x` to the line through `p` along `d` (any length).
fn off_line(x: [f64; 3], p: [f64; 3], d: [f64; 3]) -> f64 {
    dot(cross(sub(x, p), d), cross(sub(x, p), d)).sqrt() / dot(d, d).sqrt()
}

/// Distance from `x` to the plane through `q` with normal `n` (any length).
fn off_plane(x: [f64; 3], q: [f64; 3], n: [f64; 3]) -> f64 {
    dot(sub(x, q), n).abs() / dot(n, n).sqrt()
}

// ------------------------------------------------------------------ the four variants as one type

/// Which fixture file a case comes from (its input layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    LineLine3,
    LineLine2,
    LinePlane,
    PlanePlane,
    Plane3,
}

impl Kind {
    fn arity(self) -> usize {
        if self == Kind::Plane3 {
            3
        } else {
            2
        }
    }

    /// Number of input columns of a row.
    fn input_columns(self) -> usize {
        match self {
            Kind::LineLine2 => 8,
            Kind::Plane3 => 18,
            _ => 12,
        }
    }

    /// The inputs of a fixture row, in declared order.
    fn inputs(self, r: &[f64]) -> Vec<ElementGeom<'static>> {
        match self {
            Kind::LineLine3 => vec![line3(v3(r, 0), v3(r, 3)), line3(v3(r, 6), v3(r, 9))],
            Kind::LineLine2 => vec![line2([r[0], r[1]], [r[2], r[3]]), line2([r[4], r[5]], [r[6], r[7]])],
            Kind::LinePlane => vec![line3(v3(r, 0), v3(r, 3)), plane(v3(r, 6), v3(r, 9))],
            Kind::PlanePlane => vec![plane(v3(r, 0), v3(r, 3)), plane(v3(r, 6), v3(r, 9))],
            Kind::Plane3 => vec![plane(v3(r, 0), v3(r, 3)), plane(v3(r, 6), v3(r, 9)), plane(v3(r, 12), v3(r, 15))],
        }
    }
}

/// Any of the four constructions, so one harness loop covers them all.
enum Any {
    LineLine(IntersectLineLine),
    LinePlane(IntersectLinePlane),
    PlanePlane(IntersectPlanePlane),
    Plane3(IntersectPlane3),
}

impl Any {
    fn new(kind: Kind) -> Any {
        match kind {
            Kind::LineLine3 | Kind::LineLine2 => Any::LineLine(IntersectLineLine::new(id(1), id(2)).unwrap()),
            Kind::LinePlane => Any::LinePlane(IntersectLinePlane::new(id(1), id(2)).unwrap()),
            Kind::PlanePlane => Any::PlanePlane(IntersectPlanePlane::new(id(1), id(2)).unwrap()),
            Kind::Plane3 => Any::Plane3(IntersectPlane3::new(id(1), id(2), id(3)).unwrap()),
        }
    }

    fn with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, IntersectDiagnostics), ConstructError> {
        match self {
            Any::LineLine(c) => c.evaluate_with_diagnostics(inputs, params),
            Any::LinePlane(c) => c.evaluate_with_diagnostics(inputs, params),
            Any::PlanePlane(c) => c.evaluate_with_diagnostics(inputs, params),
            Any::Plane3(c) => c.evaluate_with_diagnostics(inputs, params),
        }
    }
}

impl Construction for Any {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        match self {
            Any::LineLine(c) => c.declare(params),
            Any::LinePlane(c) => c.declare(params),
            Any::PlanePlane(c) => c.declare(params),
            Any::Plane3(c) => c.declare(params),
        }
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        match self {
            Any::LineLine(c) => c.evaluate(inputs, params),
            Any::LinePlane(c) => c.evaluate(inputs, params),
            Any::PlanePlane(c) => c.evaluate(inputs, params),
            Any::Plane3(c) => c.evaluate(inputs, params),
        }
    }
}

/// Element and diagnostics of one evaluation, through the contract's own input binding.
fn eval(
    kind: Kind,
    geoms: &[ElementGeom<'_>],
    params: &ConstructParams,
) -> Result<(ConstructedElement, IntersectDiagnostics), ConstructError> {
    let c = Any::new(kind);
    let decl = c.declare(params);
    let bound = Inputs::bind(&decl, geoms)?;
    c.with_diagnostics(&bound, params)
}

fn point_of(e: &ConstructedElement) -> [f64; 3] {
    match e.as_feature() {
        Some(FittedFeature::Point { c }) => *c,
        other => panic!("expected a point, got {other:?}"),
    }
}

fn line_of(e: &ConstructedElement) -> ([f64; 3], [f64; 3]) {
    match e.as_feature() {
        Some(FittedFeature::Line3 { p, d }) => (*p, *d),
        other => panic!("expected a line, got {other:?}"),
    }
}

fn undefined(reason: UndefinedReason) -> ConstructError {
    ConstructError::Undefined { reason }
}

/// The geometric meaning of a result, checked against the inputs of row `r` without any
/// reference value: the point lies on both lines (half the skew distance from each), on the
/// line and the plane, or on all three planes; the line lies in both planes, is perpendicular
/// to both normals and its point is its point nearest the origin. Tolerance: the AC-1
/// tolerance at the scale of the result (directions: rounding of the cross product).
fn assert_on_inputs(kind: Kind, r: &[f64], elem: &ConstructedElement, diag: &IntersectDiagnostics, what: &str) {
    let lines = |p1, d1, p2, d2| {
        let c = point_of(elem);
        let half = 0.5 * diag.skew_distance_m;
        for (p, d) in [(p1, d1), (p2, d2)] {
            let off = off_line(c, p, d);
            assert!((off - half).abs() <= REL_TOL * size(c), "{what}: {off} from a line, skew {half}");
        }
    };
    match kind {
        Kind::LineLine3 => lines(v3(r, 0), v3(r, 3), v3(r, 6), v3(r, 9)),
        Kind::LineLine2 => lines([r[0], r[1], 0.0], [r[2], r[3], 0.0], [r[4], r[5], 0.0], [r[6], r[7], 0.0]),
        Kind::LinePlane => {
            let c = point_of(elem);
            assert!(off_line(c, v3(r, 0), v3(r, 3)) <= REL_TOL * size(c), "{what}: off the line");
            assert!(off_plane(c, v3(r, 6), v3(r, 9)) <= REL_TOL * size(c), "{what}: off the plane");
        }
        Kind::PlanePlane => {
            let (p, d) = line_of(elem);
            for (q, n) in [(v3(r, 0), v3(r, 3)), (v3(r, 6), v3(r, 9))] {
                assert!(off_plane(p, q, n) <= REL_TOL * size(p), "{what}: point off a plane");
                let lean = dot(d, n).abs() / dot(n, n).sqrt();
                assert!(lean <= 1e-14 / diag.angle_rad, "{what}: direction leans {lean} out of a plane");
            }
            assert!(dot(p, d).abs() <= REL_TOL * size(p), "{what}: not the point nearest the origin");
        }
        Kind::Plane3 => {
            let c = point_of(elem);
            for k in 0..3 {
                let off = off_plane(c, v3(r, 6 * k), v3(r, 6 * k + 3));
                assert!(off <= REL_TOL * size(c), "{what}: {off} off plane {k}");
            }
        }
    }
}

fn with_rule(p: &ConstructParams, rule: LineLineRule) -> ConstructParams {
    p.clone().with(PARAM_RULE, QuantityKind::Count, rule.as_param()).unwrap()
}

// ------------------------------------------------------------------ AC-1 (REQ-001)

/// Runs one fixture file: every case through `run` and through `evaluate_with_diagnostics`,
/// the element handed to `check` with the row and the measured angle against its reference.
fn ac1_file(
    name: &str,
    kind: Kind,
    tsv: &'static str,
    angle_col: usize,
    check: impl Fn(usize, &[f64], &ConstructedElement, &IntersectDiagnostics),
) {
    let params = params();
    let all = rows(tsv);
    assert_eq!(all.len(), 1000, "{name}");
    let mut far = 0;
    for (i, r) in all.iter().enumerate() {
        assert_eq!(r.len(), angle_col + 1, "{name} case {i}");
        let geoms = kind.inputs(r);
        let ev = run(&Any::new(kind), &geoms, &params).unwrap_or_else(|e| panic!("{name} case {i}: {e}"));
        let (elem, diag) = eval(kind, &geoms, &params).unwrap();
        assert_eq!(ev.output(), &elem, "{name} case {i}: run and evaluate_with_diagnostics differ");
        assert_eq!(ev.output_digest(), &elem.digest());
        assert!((diag.angle_rad - r[angle_col]).abs() <= ANGLE_TOL, "{name} case {i}: angle {}", diag.angle_rad);
        assert!(diag.angle_rad > 0.0 && diag.angle_rad <= FRAC_PI_2);
        check(i, r, &elem, &diag);
        assert_on_inputs(kind, r, &elem, &diag, &format!("{name} case {i}"));
        // The first input's point: a quarter of the cases sit about 1 km from the origin.
        let p = if kind == Kind::LineLine2 { [r[0], r[1], 0.0] } else { v3(r, 0) };
        if size(p) > 800.0 {
            far += 1;
        }
    }
    assert_eq!(far, 250, "{name}: cases 1 km from the origin");
}

#[test]
fn ac1_every_variant_matches_the_exact_references_within_1e_12() {
    ac1_file("line_line_3d", Kind::LineLine3, LINE_LINE_3D, 16, |i, r, elem, diag| {
        let want = v3(r, 12);
        assert!(dist(point_of(elem), want) <= REL_TOL * size(want), "line_line_3d point {i}");
        assert!((diag.skew_distance_m - r[15]).abs() <= REL_TOL * size(want), "line_line_3d skew {i}");
    });
    ac1_file("line_line_2d", Kind::LineLine2, LINE_LINE_2D, 10, |i, r, elem, diag| {
        let c = point_of(elem);
        let want = [r[8], r[9], 0.0];
        assert!(dist(c, want) <= REL_TOL * size(want), "line_line_2d point {i}");
        // A 2D intersection is the point (x, y, +0.0); 2D lines are never skew.
        assert_eq!(c[2].to_bits(), 0.0f64.to_bits(), "line_line_2d z {i}");
        assert_eq!(diag.skew_distance_m.to_bits(), 0.0f64.to_bits(), "line_line_2d skew {i}");
    });
    ac1_file("line_plane", Kind::LinePlane, LINE_PLANE, 15, |i, r, elem, diag| {
        let want = v3(r, 12);
        assert!(dist(point_of(elem), want) <= REL_TOL * size(want), "line_plane point {i}");
        assert_eq!(diag.skew_distance_m.to_bits(), 0.0f64.to_bits());
    });
    ac1_file("plane_plane", Kind::PlanePlane, PLANE_PLANE, 18, |i, r, elem, _| {
        let (p, d) = line_of(elem);
        let (want_p, want_d) = (v3(r, 12), v3(r, 15));
        assert!(dist(p, want_p) <= REL_TOL * size(want_p), "plane_plane point {i}");
        assert!(dist(d, want_d) <= REL_TOL, "plane_plane direction {i}");
    });
    ac1_file("plane3", Kind::Plane3, PLANE3, 21, |i, r, elem, _| {
        let want = v3(r, 18);
        assert!(dist(point_of(elem), want) <= REL_TOL * size(want), "plane3 point {i}");
    });
}

// ------------------------------------------------------------------ AC-2 (REQ-002)

#[test]
fn ac2_skew_lines_default_rule_midpoint_and_strict_rule_undefined() {
    // Two lines whose common perpendicular is the 0.3 mm segment from the origin along z.
    let gap = 3e-4;
    let geoms = [line3([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]), line3([0.0, 0.0, gap], [0.0, 1.0, 0.0])];
    let default = ConstructParams::new(1e-8, 1e-6).unwrap();

    // The default rule: the midpoint, and the skew distance in the diagnostics.
    let (elem, diag) = eval(Kind::LineLine3, &geoms, &default).unwrap();
    assert_eq!(point_of(&elem), [0.0, 0.0, 1.5e-4]);
    assert_eq!(diag.skew_distance_m.to_bits(), gap.to_bits());
    assert_eq!(diag.angle_rad.to_bits(), FRAC_PI_2.to_bits());
    assert_eq!(run(&Any::new(Kind::LineLine3), &geoms, &default).unwrap().output(), &elem);
    // Naming the default rule changes the parameter digest, not the element.
    let named = with_rule(&default, LineLineRule::CommonPerpendicularMidpoint);
    assert_ne!(named.digest(), default.digest());
    assert_eq!(eval(Kind::LineLine3, &geoms, &named).unwrap(), (elem.clone(), diag));

    // The strict rule with a 1 micrometre threshold: undefined (skew), no element.
    let strict = with_rule(&default, LineLineRule::Strict);
    assert_eq!(strict.distance_threshold(), 1e-6);
    assert_eq!(eval(Kind::LineLine3, &geoms, &strict), Err(undefined(UndefinedReason::Skew)));
    assert_eq!(run(&Any::new(Kind::LineLine3), &geoms, &strict).map(|_| ()), Err(undefined(UndefinedReason::Skew)));
    // "Above the threshold" is strict: a skew distance equal to the threshold is accepted,
    // and the strict rule then returns the same midpoint.
    let at = with_rule(&ConstructParams::new(1e-8, gap).unwrap(), LineLineRule::Strict);
    assert_eq!(eval(Kind::LineLine3, &geoms, &at).unwrap(), (elem.clone(), diag));
    let below = with_rule(&ConstructParams::new(1e-8, 2.9e-4).unwrap(), LineLineRule::Strict);
    assert_eq!(eval(Kind::LineLine3, &geoms, &below), Err(undefined(UndefinedReason::Skew)));

    // The same in general position (fixture skew.tsv, a quarter of it 1 km from the origin).
    let wide = with_rule(&ConstructParams::new(1e-8, 1e-3).unwrap(), LineLineRule::Strict);
    let all = rows(SKEW);
    assert_eq!(all.len(), 100);
    for (i, r) in all.iter().enumerate() {
        let geoms = Kind::LineLine3.inputs(r);
        let (elem, diag) = eval(Kind::LineLine3, &geoms, &default).unwrap();
        let want = v3(r, 12);
        assert!(dist(point_of(&elem), want) <= REL_TOL * size(want), "skew midpoint {i}");
        assert!((diag.skew_distance_m - r[15]).abs() <= REL_TOL * size(want), "skew distance {i}");
        assert!((diag.skew_distance_m - gap).abs() <= 1e-11, "skew distance {i} is 0.3 mm");
        assert_eq!(eval(Kind::LineLine3, &geoms, &strict), Err(undefined(UndefinedReason::Skew)), "strict {i}");
        assert_eq!(eval(Kind::LineLine3, &geoms, &wide).unwrap(), (elem, diag), "strict within 1 mm {i}");
    }
}

#[test]
fn req002_strict_rule_accepts_lines_that_meet_within_the_threshold() {
    let default = params();
    let strict = with_rule(&default, LineLineRule::Strict);
    let (mut meet, mut skew) = (0, 0);
    for (i, r) in rows(LINE_LINE_3D).iter().enumerate() {
        let geoms = Kind::LineLine3.inputs(r);
        let got = eval(Kind::LineLine3, &geoms, &strict);
        if r[15] < 0.5 * default.distance_threshold() {
            // Lines that meet to rounding: the strict rule gives the default rule's element.
            assert_eq!(got, eval(Kind::LineLine3, &geoms, &default), "case {i}");
            assert!(got.is_ok());
            meet += 1;
        } else {
            assert!(r[15] > 1.5 * default.distance_threshold(), "case {i}: no borderline case in the fixture");
            assert_eq!(got, Err(undefined(UndefinedReason::Skew)), "case {i}");
            skew += 1;
        }
    }
    assert_eq!((meet, skew), (625, 375));
    // Two 2D lines are never skew: the strict rule changes nothing, even with a zero threshold.
    let zero = with_rule(&ConstructParams::new(1e-8, 0.0).unwrap(), LineLineRule::Strict);
    for r in rows(LINE_LINE_2D).iter().take(50) {
        let geoms = Kind::LineLine2.inputs(r);
        assert_eq!(eval(Kind::LineLine2, &geoms, &zero), eval(Kind::LineLine2, &geoms, &default));
    }
}

// ------------------------------------------------------------------ AC-3 (REQ-003)

#[test]
fn ac3_planes_1e_10_rad_from_parallel_are_ill_conditioned_at_1e_8() {
    // (1e-10, 0, 1) is a unit vector in binary64: the planes are 1e-10 rad from parallel.
    let geoms = [plane([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]), plane([0.0, 0.0, 0.0], [1e-10, 0.0, 1.0])];
    let params = ConstructParams::new(1e-8, 1e-6).unwrap();
    let Err(ConstructError::IllConditioned(c)) = run(&Any::new(Kind::PlanePlane), &geoms, &params) else {
        panic!("expected IllConditioned")
    };
    assert_eq!(c.measure(), Measure::Angle);
    assert_eq!(c.measure().as_str(), "angle");
    assert_eq!(c.value().to_bits(), 1e-10f64.to_bits());
    assert_eq!(c.threshold().to_bits(), 1e-8f64.to_bits());
    assert_eq!(eval(Kind::PlanePlane, &geoms, &params), Err(ConstructError::IllConditioned(c)));

    // The comparison is strict: a threshold equal to the measured angle accepts the planes,
    // and so does a zero threshold. The line is the y axis through the origin.
    for threshold in [1e-10, 1e-11, 0.0] {
        let p = ConstructParams::new(threshold, 1e-6).unwrap();
        let (elem, diag) = eval(Kind::PlanePlane, &geoms, &p).unwrap();
        assert_eq!(line_of(&elem), ([0.0, 0.0, 0.0], [0.0, 1.0, 0.0]));
        assert_eq!(diag.angle_rad.to_bits(), 1e-10f64.to_bits());
    }
    // An angular threshold above pi/2 refuses every pair of planes.
    let right = [plane([0.0; 3], [0.0, 0.0, 1.0]), plane([0.0; 3], [1.0, 0.0, 0.0])];
    let Err(ConstructError::IllConditioned(c)) =
        eval(Kind::PlanePlane, &right, &ConstructParams::new(2.0, 1e-6).unwrap())
    else {
        panic!("expected IllConditioned")
    };
    assert_eq!(c.value().to_bits(), FRAC_PI_2.to_bits());
}

#[test]
fn req003_near_parallel_inputs_of_every_variant_are_ill_conditioned() {
    let params = params();
    let threshold = params.angular_threshold();
    let groups = [
        ("line_line_3d", Kind::LineLine3),
        ("line_line_2d", Kind::LineLine2),
        ("line_plane", Kind::LinePlane),
        ("plane_plane", Kind::PlanePlane),
        ("plane3_pair", Kind::Plane3),
        ("plane3_prism", Kind::Plane3),
    ];
    let mut seen = [(0, 0); 6];
    let mut pinned = 0;
    for (n, line) in data_lines(NEAR_PARALLEL).enumerate() {
        let t: Vec<&str> = line.split('\t').collect();
        let g = groups.iter().position(|(name, _)| *name == t[0]).unwrap_or_else(|| panic!("group {}", t[0]));
        let kind = groups[g].1;
        let cols = kind.input_columns();
        assert_eq!(t.len(), 2 + cols + 2, "row {n}");
        let r: Vec<f64> = t[2..2 + cols].iter().map(|s| unhex(s)).collect();
        let angle = unhex(t[2 + cols]);
        let geoms = kind.inputs(&r);
        let got = eval(kind, &geoms, &params);
        match t[1] {
            "ill_conditioned" => {
                assert!(angle < threshold);
                let Err(ConstructError::IllConditioned(c)) = got else { panic!("row {n} ({}): {got:?}", t[0]) };
                assert_eq!(c.measure(), Measure::Angle, "row {n}");
                assert_eq!(c.threshold().to_bits(), threshold.to_bits(), "row {n}");
                assert!(c.value() < threshold && (c.value() - angle).abs() <= 1e-15, "row {n}: {}", c.value());
                if t[3 + cols] != "-" {
                    assert_eq!(c.value().to_bits(), unhex(t[3 + cols]).to_bits(), "row {n} ({})", t[0]);
                    pinned += 1;
                }
                // The trait method returns the same error and no element.
                assert_eq!(run(&Any::new(kind), &geoms, &params).map(|_| ()), Err(ConstructError::IllConditioned(c)));
                seen[g].0 += 1;
            }
            "ok" => {
                assert!(angle > threshold);
                let (elem, diag) = got.unwrap_or_else(|e| panic!("row {n} ({}): {e}", t[0]));
                assert!((diag.angle_rad - angle).abs() <= 1e-15, "row {n}: {}", diag.angle_rad);
                // However badly conditioned (the angle is as small as 2e-8 rad, so the result
                // can be tens of thousands of kilometres away), the result lies on its inputs.
                assert_on_inputs(kind, &r, &elem, &diag, &format!("row {n} ({})", t[0]));
                seen[g].1 += 1;
            }
            other => panic!("row {n}: {other}"),
        }
    }
    // Every kind of angle of REQ-003 is covered on both sides of the threshold: two lines
    // (3D, 2D), a line and a plane, two planes, two of three planes, and three planes whose
    // normals are nearly coplanar.
    for (g, (ill, ok)) in seen.iter().enumerate() {
        assert!(*ill >= 10 && *ok >= 4, "{}: {ill} ill-conditioned, {ok} ok", groups[g].0);
    }
    assert_eq!(seen.iter().map(|(a, b)| a + b).sum::<usize>().to_string(), pin("near_parallel.cases"));
    assert!(pinned >= 120, "{pinned} measured angles pinned bit for bit");
}

#[test]
fn req003_three_planes_report_the_first_failing_pair_in_declared_order() {
    // Three nearly parallel planes: the normals are unit vectors in binary64, 1e-10 rad and
    // 3e-10 rad from z. Every pair is below the threshold; the pairs are checked in the order
    // 12, 13, 23 and the first one's angle is the reported value (not the smallest).
    let params = ConstructParams::new(1e-8, 1e-6).unwrap();
    let o = [0.0, 0.0, 0.0];
    let (a, b, c) = ([0.0, 0.0, 1.0], [1e-10, 0.0, 1.0], [0.0, 3e-10, 1.0]);
    let value = |n1, n2, n3| match eval(Kind::Plane3, &[plane(o, n1), plane(o, n2), plane(o, n3)], &params) {
        Err(ConstructError::IllConditioned(cond)) => {
            assert_eq!(cond.measure(), Measure::Angle);
            cond.value()
        }
        other => panic!("expected IllConditioned, got {other:?}"),
    };
    assert_eq!(value(a, b, c).to_bits(), 1e-10f64.to_bits());
    assert_eq!(value(a, c, b).to_bits(), 3e-10f64.to_bits());
    assert_eq!(value(b, a, c).to_bits(), 1e-10f64.to_bits());
    assert_eq!(value(c, a, b).to_bits(), 3e-10f64.to_bits());
    // With one nearly parallel pair in each position, that pair's angle is reported.
    let (x, y) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    assert_eq!(value(a, b, y).to_bits(), 1e-10f64.to_bits());
    assert_eq!(value(a, y, b).to_bits(), 1e-10f64.to_bits());
    assert_eq!(value(x, a, c).to_bits(), 3e-10f64.to_bits());
    // Exact tests still come first: with x as the third normal the three normals are exactly
    // coplanar, which is undefined whatever the angle of the nearly parallel pair.
    assert_eq!(
        eval(Kind::Plane3, &[plane(o, a), plane(o, b), plane(o, x)], &params),
        Err(undefined(UndefinedReason::Parallel))
    );
}

#[test]
fn exactly_parallel_and_coincident_inputs_are_undefined() {
    // A zero angular threshold: only the exact tests can refuse.
    let p = ConstructParams::new(0.0, 0.0).unwrap();
    let parallel = Err(undefined(UndefinedReason::Parallel));
    let coincident = Err(undefined(UndefinedReason::Coincident));
    let (o, x, y, z) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let diag_xy = [1.0, 1.0, 0.0];

    // Two lines: parallel (either orientation) or the same line.
    assert_eq!(eval(Kind::LineLine3, &[line3(o, x), line3(y, x)], &p), parallel);
    assert_eq!(eval(Kind::LineLine3, &[line3(o, x), line3(y, neg(x))], &p), parallel);
    assert_eq!(eval(Kind::LineLine3, &[line3(o, x), line3(o, x)], &p), coincident);
    assert_eq!(eval(Kind::LineLine3, &[line3(o, x), line3([4.0, 0.0, 0.0], [-2.0, 0.0, 0.0])], &p), coincident);
    assert_eq!(eval(Kind::LineLine2, &[line2([0.0, 0.0], [1.0, 0.0]), line2([0.0, 1.0], [-3.0, 0.0])], &p), parallel);
    assert_eq!(eval(Kind::LineLine2, &[line2([0.0, 0.0], [1.0, 0.0]), line2([2.0, 0.0], [1.0, 0.0])], &p), coincident);
    // A line parallel to a plane, off it or in it.
    assert_eq!(eval(Kind::LinePlane, &[line3(z, x), plane(o, z)], &p), parallel);
    assert_eq!(eval(Kind::LinePlane, &[line3(o, diag_xy), plane(o, z)], &p), parallel);
    // Two planes: parallel (either orientation) or the same plane.
    assert_eq!(eval(Kind::PlanePlane, &[plane(o, z), plane(z, z)], &p), parallel);
    assert_eq!(eval(Kind::PlanePlane, &[plane(o, z), plane(z, neg(z))], &p), parallel);
    assert_eq!(eval(Kind::PlanePlane, &[plane(o, z), plane(diag_xy, neg(z))], &p), coincident);
    // Three planes: each pair in turn parallel or coincident.
    assert_eq!(eval(Kind::Plane3, &[plane(o, z), plane(z, z), plane(o, x)], &p), parallel);
    assert_eq!(eval(Kind::Plane3, &[plane(o, z), plane(o, x), plane(z, z)], &p), parallel);
    assert_eq!(eval(Kind::Plane3, &[plane(o, x), plane(o, z), plane(z, z)], &p), parallel);
    assert_eq!(eval(Kind::Plane3, &[plane(o, z), plane(diag_xy, z), plane(o, x)], &p), coincident);
    assert_eq!(eval(Kind::Plane3, &[plane(o, z), plane(o, x), plane(diag_xy, z)], &p), coincident);
    assert_eq!(eval(Kind::Plane3, &[plane(o, x), plane(o, z), plane(diag_xy, z)], &p), coincident);
    // Three planes with coplanar normals and no parallel pair (a prism): the line of two is
    // parallel to the third.
    assert_eq!(eval(Kind::Plane3, &[plane(o, x), plane(o, y), plane(z, diag_xy)], &p), parallel);

    // Exact tests come first: the same inputs are undefined under any threshold.
    let wide = ConstructParams::new(1.0, 1.0).unwrap();
    assert_eq!(eval(Kind::LineLine3, &[line3(o, x), line3(y, x)], &wide), parallel);
    assert_eq!(eval(Kind::PlanePlane, &[plane(o, z), plane(z, z)], &wide), parallel);
    assert_eq!(eval(Kind::Plane3, &[plane(o, x), plane(o, y), plane(z, diag_xy)], &wide), parallel);
    // And an ill-conditioned pair of lines is reported as such before the skew rule is
    // applied: nearly parallel skew lines under the strict rule.
    let strict = with_rule(&ConstructParams::new(1e-8, 1e-6).unwrap(), LineLineRule::Strict);
    let near = [line3(o, x), line3(z, [1.0, 1e-10, 0.0])];
    assert!(matches!(eval(Kind::LineLine3, &near, &strict), Err(ConstructError::IllConditioned(_))));
}

#[test]
fn simple_intersections_are_exact() {
    let p = ConstructParams::new(1e-8, 1e-6).unwrap();
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    // Lines x = 2 and y = 3 in the plane z = 5.
    let (elem, diag) = eval(Kind::LineLine3, &[line3([2.0, 0.0, 5.0], y), line3([0.0, 3.0, 5.0], x)], &p).unwrap();
    assert_eq!(point_of(&elem), [2.0, 3.0, 5.0]);
    assert_eq!((diag.angle_rad, diag.skew_distance_m), (FRAC_PI_2, 0.0));
    let (elem, _) =
        eval(Kind::LineLine2, &[line2([2.0, 0.0], [0.0, 4.0]), line2([0.0, 3.0], [-0.5, 0.0])], &p).unwrap();
    assert_eq!(point_of(&elem), [2.0, 3.0, 0.0]);
    // The line through (2, 3, 0) along z meets the plane z = 5.
    let (elem, diag) = eval(Kind::LinePlane, &[line3([2.0, 3.0, 0.0], z), plane([0.0, 0.0, 5.0], neg(z))], &p).unwrap();
    assert_eq!(point_of(&elem), [2.0, 3.0, 5.0]);
    assert_eq!(diag.angle_rad, FRAC_PI_2);
    // Planes x = 2 and y = 3 meet in the line along z whose point nearest the origin is (2, 3, 0).
    let (elem, diag) = eval(Kind::PlanePlane, &[plane([2.0, 7.0, 9.0], x), plane([8.0, 3.0, -4.0], y)], &p).unwrap();
    assert_eq!(line_of(&elem), ([2.0, 3.0, 0.0], z));
    assert_eq!(diag.angle_rad, FRAC_PI_2);
    // Planes x = 2, y = 3 and z = 5.
    let three = [plane([2.0, 7.0, 9.0], x), plane([8.0, 3.0, -4.0], neg(y)), plane([1.0, 1.0, 5.0], z)];
    let (elem, diag) = eval(Kind::Plane3, &three, &p).unwrap();
    assert_eq!(point_of(&elem), [2.0, 3.0, 5.0]);
    assert_eq!(diag.angle_rad, FRAC_PI_2);
}

#[test]
fn a_zero_result_is_positive_zero_whatever_the_sign_of_the_input_zeros() {
    let p = ConstructParams::new(1e-8, 1e-6).unwrap();
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    // Every element through the origin, with the origin written as +0.0 and as -0.0, and the
    // zero components of the directions likewise.
    let minus = |v: [f64; 3]| v.map(|c| if c == 0.0 { -0.0 } else { c });
    let (o, m) = ([0.0; 3], [-0.0; 3]);
    let cases: [(Kind, Vec<ElementGeom<'static>>, Vec<ElementGeom<'static>>); 5] = [
        (Kind::LineLine3, vec![line3(o, x), line3(o, y)], vec![line3(m, minus(x)), line3(m, minus(y))]),
        (
            Kind::LineLine2,
            vec![line2([0.0, 0.0], [1.0, 0.0]), line2([0.0, 0.0], [0.0, 1.0])],
            vec![line2([-0.0, -0.0], [1.0, -0.0]), line2([-0.0, -0.0], [-0.0, 1.0])],
        ),
        (Kind::LinePlane, vec![line3(o, z), plane(o, z)], vec![line3(m, minus(z)), plane(m, minus(z))]),
        (Kind::PlanePlane, vec![plane(o, x), plane(o, y)], vec![plane(m, minus(x)), plane(m, minus(y))]),
        (
            Kind::Plane3,
            vec![plane(o, x), plane(o, y), plane(o, z)],
            vec![plane(m, minus(x)), plane(m, minus(y)), plane(m, minus(z))],
        ),
    ];
    for (kind, plus, minus) in cases {
        let (a, _) = eval(kind, &plus, &p).unwrap();
        let (b, _) = eval(kind, &minus, &p).unwrap();
        assert_eq!(a.canonical_bytes(), b.canonical_bytes(), "{kind:?}");
        // No sign bit anywhere in the canonical bytes: every number is +0.0 or positive.
        let text = String::from_utf8(a.canonical_bytes()).unwrap();
        let numbers: Vec<&str> = text.split('"').filter(|t| t.len() == 16).collect();
        assert!(numbers.len() >= 3, "{text}");
        for n in numbers {
            assert!(u64::from_str_radix(n, 16).unwrap() >> 63 == 0, "{kind:?}: {text}");
        }
    }
}

// ------------------------------------------------------------------ AC-4 (REQ-004)

const FILES: [(&str, Kind, &str); 6] = [
    ("line_line_3d", Kind::LineLine3, LINE_LINE_3D),
    ("line_line_2d", Kind::LineLine2, LINE_LINE_2D),
    ("line_plane", Kind::LinePlane, LINE_PLANE),
    ("plane_plane", Kind::PlanePlane, PLANE_PLANE),
    ("plane3", Kind::Plane3, PLANE3),
    ("skew", Kind::LineLine3, SKEW),
];

/// The harness on every fixture case, with the next case's inputs as replacements. The
/// digests of the outcomes (first evaluation, and each replace-then-evaluate) must equal the
/// committed pins, which the Python model computed without this crate: every platform CI
/// runs this test on (x86-64, ARM64, wasm32) therefore produces the same bytes.
#[test]
fn ac4_harness_holds_and_outcomes_match_the_cross_target_pins() {
    let params = params();
    assert_eq!(params.digest().as_str(), pin("params_digest"));
    for (name, kind, tsv) in FILES {
        let all: Vec<Vec<ElementGeom<'static>>> = rows(tsv).iter().map(|r| kind.inputs(r)).collect();
        assert_eq!(all.len().to_string(), pin(&format!("{name}.cases")), "{name}");
        let mut first = Vec::new();
        let mut replaced = vec![Vec::new(); kind.arity()];
        let mut skew = Vec::new();
        for (i, geoms) in all.iter().enumerate() {
            let next = &all[(i + 1) % all.len()];
            let outcome = harness::check(|| Any::new(kind), &params, geoms, next)
                .unwrap_or_else(|e| panic!("{name} case {i}: harness {e:?}"));
            let ev = outcome.unwrap_or_else(|e| panic!("{name} case {i}: {e}"));
            first.extend_from_slice(&ev.output().canonical_bytes());
            first.push(b'\n');
            for (k, bytes) in replaced.iter_mut().enumerate() {
                let mut mixed = geoms.clone();
                mixed[k] = next[k].clone();
                let ev = run(&Any::new(kind), &mixed, &params).unwrap_or_else(|e| panic!("{name} case {i}.{k}: {e}"));
                bytes.extend_from_slice(&ev.output().canonical_bytes());
                bytes.push(b'\n');
            }
            if kind == Kind::LineLine3 {
                let (_, diag) = eval(kind, geoms, &params).unwrap();
                skew.extend_from_slice(format!("{:016x}\n", diag.skew_distance_m.to_bits()).as_bytes());
            }
        }
        assert_eq!(digest(&first), pin(&format!("{name}.outputs")), "{name}: first outcomes");
        for (k, bytes) in replaced.iter().enumerate() {
            assert_eq!(digest(bytes), pin(&format!("{name}.replace.{k}")), "{name}: input {k} replaced");
        }
        if kind == Kind::LineLine3 {
            assert_eq!(digest(&skew), pin(&format!("{name}.skew")), "{name}: skew distances");
        }
    }
}

/// The harness also holds when the outcome is an error: near-parallel inputs, with the next
/// row of the same group as replacements.
#[test]
fn ac4_harness_holds_on_error_outcomes() {
    let params = params();
    let groups = [
        ("line_line_3d", Kind::LineLine3),
        ("line_line_2d", Kind::LineLine2),
        ("line_plane", Kind::LinePlane),
        ("plane_plane", Kind::PlanePlane),
        ("plane3_pair", Kind::Plane3),
        ("plane3_prism", Kind::Plane3),
    ];
    let strict = with_rule(&params, LineLineRule::Strict);
    let mut errors = 0;
    for (name, kind) in groups {
        let cols = kind.input_columns();
        let all: Vec<Vec<ElementGeom<'static>>> = data_lines(NEAR_PARALLEL)
            .map(|l| l.split('\t').collect::<Vec<_>>())
            .filter(|t| t[0] == name)
            .map(|t| kind.inputs(&t[2..2 + cols].iter().map(|s| unhex(s)).collect::<Vec<_>>()))
            .collect();
        assert_eq!(all.len(), 40, "{name}");
        for (i, geoms) in all.iter().enumerate() {
            let next = &all[(i + 1) % all.len()];
            for p in [&params, &strict] {
                let outcome = harness::check(|| Any::new(kind), p, geoms, next)
                    .unwrap_or_else(|e| panic!("{name} row {i}: harness {e:?}"));
                errors += usize::from(outcome.is_err());
            }
        }
    }
    assert!(errors >= 200, "{errors} error outcomes compared");
}

// ------------------------------------------------------------------ REQ-001: the contract

#[test]
fn req001_declarations_match_the_reference_bytes() {
    let params = params();
    for (variant, kind, alg, roles) in [
        ("line_line", Kind::LineLine3, ALG_INTERSECT_LINE_LINE, &["first", "second"][..]),
        ("line_plane", Kind::LinePlane, ALG_INTERSECT_LINE_PLANE, &["line", "plane"][..]),
        ("plane_plane", Kind::PlanePlane, ALG_INTERSECT_PLANE_PLANE, &["first", "second"][..]),
        ("plane3", Kind::Plane3, ALG_INTERSECT_PLANE3, &["first", "second", "third"][..]),
    ] {
        let decl = Any::new(kind).declare(&params);
        assert_eq!(decl.algorithm().to_string(), alg);
        assert_eq!(alg, format!("construct.intersect.{variant}@1.0.0"));
        assert_eq!(decl.inputs().iter().map(|r| r.role().as_str()).collect::<Vec<_>>(), roles);
        assert_eq!(decl.inputs().iter().map(|r| r.id()).collect::<Vec<_>>(), [id(1), id(2), id(3)][..roles.len()]);
        assert_eq!(String::from_utf8(decl.canonical_bytes()).unwrap(), pin(&format!("decl.{variant}")));
        // The declaration carries the digest of the parameters it was made under.
        let strict = with_rule(&params, LineLineRule::Strict);
        assert_ne!(Any::new(kind).declare(&strict).canonical_bytes(), decl.canonical_bytes());
    }
    assert_eq!(LineLineRule::CommonPerpendicularMidpoint.as_str(), "common_perpendicular_midpoint");
    assert_eq!(LineLineRule::Strict.as_str(), "strict");
    assert_eq!((LineLineRule::CommonPerpendicularMidpoint.as_param(), LineLineRule::Strict.as_param()), (0.0, 1.0));
}

#[test]
fn req001_wrong_input_counts_and_kinds_are_typed_errors() {
    let p = ConstructParams::new(1e-8, 1e-6).unwrap();
    let (o, x, z) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let l3 = || line3(o, x);
    let l2 = || line2([0.0, 0.0], [1.0, 0.0]);
    let pl = || plane(o, z);
    let wrong = |index, expected: Primitive, got: Primitive| {
        Err(ConstructError::WrongInputKind {
            index,
            expected: InputKind::Feature(expected),
            got: InputKind::Feature(got),
        })
    };
    use Primitive::{Line2, Line3, Plane, Point, Sphere};

    // Counts: one input missing, one too many.
    for kind in [Kind::LineLine3, Kind::LinePlane, Kind::PlanePlane] {
        assert_eq!(eval(kind, &[l3()], &p), Err(ConstructError::InputCount { expected: 2, got: 1 }));
        assert_eq!(eval(kind, &[l3(), pl(), pl()], &p), Err(ConstructError::InputCount { expected: 2, got: 3 }));
    }
    assert_eq!(eval(Kind::Plane3, &[pl(), pl()], &p), Err(ConstructError::InputCount { expected: 3, got: 2 }));

    // Two lines: both 3D or both 2D.
    assert_eq!(eval(Kind::LineLine3, &[pl(), l3()], &p), wrong(0, Line3, Plane));
    assert_eq!(eval(Kind::LineLine3, &[l3(), pl()], &p), wrong(1, Line3, Plane));
    assert_eq!(eval(Kind::LineLine3, &[l3(), l2()], &p), wrong(1, Line3, Line2));
    assert_eq!(eval(Kind::LineLine3, &[l2(), l3()], &p), wrong(1, Line2, Line3));
    assert_eq!(eval(Kind::LineLine3, &[l2(), pl()], &p), wrong(1, Line2, Plane));
    let ball = ElementGeom::Feature(FittedFeature::Sphere { c: o, r: 1.0 });
    assert_eq!(eval(Kind::LineLine3, &[ball.clone(), l3()], &p), wrong(0, Line3, Sphere));
    // A line then a plane, in that order; a 2D line is not accepted.
    assert_eq!(eval(Kind::LinePlane, &[pl(), l3()], &p), wrong(0, Line3, Plane));
    assert_eq!(eval(Kind::LinePlane, &[l3(), l3()], &p), wrong(1, Plane, Line3));
    assert_eq!(eval(Kind::LinePlane, &[l2(), pl()], &p), wrong(0, Line3, Line2));
    // Planes only.
    assert_eq!(eval(Kind::PlanePlane, &[l3(), pl()], &p), wrong(0, Plane, Line3));
    assert_eq!(eval(Kind::PlanePlane, &[pl(), ball], &p), wrong(1, Plane, Sphere));
    let pt = ElementGeom::Feature(FittedFeature::Point { c: o });
    assert_eq!(eval(Kind::Plane3, &[pl(), pl(), pt], &p), wrong(2, Plane, Point));
    assert_eq!(eval(Kind::Plane3, &[pl(), l3(), pl()], &p), wrong(1, Plane, Line3));

    // An input that is not a feature at all.
    let xyz = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let points = ElementGeom::Points(PointsView::new(&xyz, None).unwrap());
    assert_eq!(
        eval(Kind::LineLine3, &[points, l3()], &p),
        Err(ConstructError::WrongInputKind { index: 0, expected: InputKind::AnyFeature, got: InputKind::Points })
    );
    let scalar = ElementGeom::Scalar(Scalar::new(1.0, QuantityKind::Length).unwrap());
    assert_eq!(
        eval(Kind::PlanePlane, &[pl(), scalar], &p),
        Err(ConstructError::WrongInputKind {
            index: 1,
            expected: InputKind::Feature(Plane),
            got: InputKind::Scalar(QuantityKind::Length)
        })
    );
}

#[test]
fn rule_parameter_is_validated_and_never_guessed() {
    let base = ConstructParams::new(1e-8, 1e-6).unwrap();
    let geoms = [line3([0.0; 3], [1.0, 0.0, 0.0]), line3([0.0; 3], [0.0, 1.0, 0.0])];
    let bad = Err(ConstructError::InvalidParams { field: PARAM_RULE });
    // A count other than 0 or 1.
    let two = base.clone().with(PARAM_RULE, QuantityKind::Count, 2.0).unwrap();
    assert_eq!(eval(Kind::LineLine3, &geoms, &two), bad);
    // A rule of another quantity kind must not silently select the default.
    for kind in [QuantityKind::Dimensionless, QuantityKind::Length, QuantityKind::Angle] {
        let mistyped = base.clone().with(PARAM_RULE, kind, 1.0).unwrap();
        assert_eq!(eval(Kind::LineLine3, &geoms, &mistyped), bad);
        assert_eq!(eval(Kind::LineLine2, &[line2([0.0; 2], [1.0, 0.0]), line2([0.0; 2], [0.0, 1.0])], &mistyped), bad);
    }
    // The other variants take no rule and do not read one.
    let pl = [plane([0.0; 3], [0.0, 0.0, 1.0]), plane([0.0; 3], [1.0, 0.0, 0.0])];
    assert_eq!(eval(Kind::PlanePlane, &pl, &two).map(|(e, _)| e), eval(Kind::PlanePlane, &pl, &base).map(|(e, _)| e));
}

#[test]
fn flipping_or_rescaling_a_direction_changes_no_output_bit() {
    let params = params();
    for (name, kind, tsv) in FILES {
        for (i, r) in rows(tsv).iter().take(60).enumerate() {
            let want = eval(kind, &kind.inputs(r), &params).unwrap();
            // Negate, then rescale by a power of two (4, 2^600, 2^-600: exact scalings, the last
            // two far outside the range where squaring a component is safe), the direction or
            // normal of each input.
            for which in 0..kind.arity() {
                for factor in [-1.0, 4.0, 2f64.powi(600), 2f64.powi(-600)] {
                    let mut flipped = r.clone();
                    let (at, len) = if kind == Kind::LineLine2 { (4 * which + 2, 2) } else { (6 * which + 3, 3) };
                    for v in &mut flipped[at..at + len] {
                        *v *= factor;
                    }
                    let got = eval(kind, &kind.inputs(&flipped), &params).unwrap();
                    assert_eq!(got.0.canonical_bytes(), want.0.canonical_bytes(), "{name} case {i} input {which}");
                    assert_eq!(got.1.skew_distance_m.to_bits(), want.1.skew_distance_m.to_bits());
                    assert_eq!(got.1.angle_rad.to_bits(), want.1.angle_rad.to_bits());
                }
            }
        }
    }
}

#[test]
fn non_finite_inputs_and_overflow_fail_closed() {
    let p = ConstructParams::new(1e-8, 1e-6).unwrap();
    let (o, x, y, z) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    // NaN, infinity and a zero direction never reach the construction.
    for (index, geoms) in [
        (0, [line3([f64::NAN, 0.0, 0.0], x), line3(o, y)]),
        (1, [line3(o, x), line3(o, [0.0, f64::INFINITY, 0.0])]),
        (1, [line3(o, x), line3(o, [0.0, 0.0, 0.0])]),
    ] {
        let got = eval(Kind::LineLine3, &geoms, &p);
        assert!(matches!(got, Err(ConstructError::InvalidFeature { index: Some(i), .. }) if i == index), "{got:?}");
    }
    let got = eval(Kind::Plane3, &[plane(o, x), plane(o, y), plane([0.0, f64::NAN, 0.0], z)], &p);
    assert!(matches!(got, Err(ConstructError::InvalidFeature { index: Some(2), .. })), "{got:?}");

    // Finite inputs whose result overflows: a numeric error, never a non-finite element.
    let big = 1.5e308;
    let cases: [(Kind, Vec<ElementGeom<'static>>); 4] = [
        (Kind::LineLine3, vec![line3([big, 0.0, 0.0], y), line3([-big, 0.0, 0.0], [1.0, 1.0, 0.0])]),
        (Kind::LinePlane, vec![line3([big, 0.0, 0.0], [1.0, 0.0, 1.0]), plane([-big, 0.0, 0.0], x)]),
        (Kind::PlanePlane, vec![plane([big, 0.0, 0.0], x), plane([-big, 0.0, 0.0], [1.0, 1.0, 0.0])]),
        (Kind::Plane3, vec![plane([big, 0.0, 0.0], x), plane([-big, -big, 0.0], [1.0, 1.0, 0.0]), plane(o, z)]),
    ];
    for (kind, geoms) in cases {
        let got = eval(kind, &geoms, &p);
        assert_eq!(got.as_ref().map(|_| ()).map_err(|e| e.code()), Err("numeric"), "{kind:?}: {got:?}");
        assert_eq!(run(&Any::new(kind), &geoms, &p).map(|_| ()).map_err(|e| e.code()), Err("numeric"));
    }

    // Three planes whose points are a subnormal distance apart: `fid_num::la::lstsq` refuses a
    // right-hand side of subnormal scale, and the refusal is passed on as a numeric error
    // (planes through one common point, an all-zero right-hand side, are fine).
    let tiny = [0.0, 0.0, 1e-310];
    let got = eval(Kind::Plane3, &[plane(o, x), plane(o, y), plane(tiny, z)], &p);
    assert_eq!(got.as_ref().map(|_| ()).map_err(|e| e.code()), Err("numeric"), "{got:?}");
    let (elem, _) = eval(Kind::Plane3, &[plane(o, x), plane(o, y), plane(o, z)], &p).unwrap();
    assert_eq!(point_of(&elem), o);
}
