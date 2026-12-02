//! Acceptance tests AC-1..AC-4 for `KRN.CONS.OPS.INTLIN` (`fid_construct::ops_intlin`).
//!
//! Fixture `fixtures/cons/intlin-v1` is written by the standard-library Python generator
//! `fixtures/cons/make_intlin_fixtures.py`: exact rational references (AC-1 to AC-3) and
//! SHA-256 digests of an independent IEEE-754 model of the pinned arithmetic (AC-4). No
//! expected value comes from this crate: the hand-written cases use inputs whose exact result
//! is worked out in the comment beside them (where a result is asserted bit for bit, or an
//! outcome depends on how a product rounds, the generator's `check_hand_cases` confirms it
//! with the same model and oracle), or integer inputs classified by integer arithmetic in the
//! test. Uses `include_str!` so every test runs identically on x86-64, ARM64 and
//! `wasm32-wasip1`.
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
use fid_num::NumError;

const LINE_LINE_3D: &str = include_str!("../../../fixtures/cons/intlin-v1/line_line_3d.tsv");
const LINE_LINE_2D: &str = include_str!("../../../fixtures/cons/intlin-v1/line_line_2d.tsv");
const LINE_PLANE: &str = include_str!("../../../fixtures/cons/intlin-v1/line_plane.tsv");
const PLANE_PLANE: &str = include_str!("../../../fixtures/cons/intlin-v1/plane_plane.tsv");
const PLANE3: &str = include_str!("../../../fixtures/cons/intlin-v1/plane3.tsv");
const PLANE3_PERP: &str = include_str!("../../../fixtures/cons/intlin-v1/plane3_perp.tsv");
const PLANE3_FLAT: &str = include_str!("../../../fixtures/cons/intlin-v1/plane3_flat.tsv");
const SKEW: &str = include_str!("../../../fixtures/cons/intlin-v1/skew.tsv");
const NEAR_PARALLEL: &str = include_str!("../../../fixtures/cons/intlin-v1/near_parallel.tsv");
const PINS: &str = include_str!("../../../fixtures/cons/intlin-v1/pins.tsv");

/// AC-1 tolerance: relative to `max(1 m, |reference point|)`; absolute for unit directions.
const REL_TOL: f64 = 1e-12;
/// Tolerance of a measured angle against its exact reference, radians.
const ANGLE_TOL: f64 = 1e-12;
/// How far below pi/2 the measured angle of three perpendicular planes may be, radians: the
/// arcsine of a quotient next to 1 turns one unit in its last place into about 1.5e-8 rad.
const PERP_ANGLE_TOL: f64 = 1e-7;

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

/// The same inputs with every line direction and plane normal multiplied by `factor`.
fn rescaled(geoms: &[ElementGeom<'static>], factor: f64) -> Vec<ElementGeom<'static>> {
    let scale = |g: &ElementGeom<'static>| match g {
        ElementGeom::Feature(FittedFeature::Line3 { p, d }) => line3(*p, d.map(|c| c * factor)),
        ElementGeom::Feature(FittedFeature::Line2 { p, d }) => line2(*p, d.map(|c| c * factor)),
        ElementGeom::Feature(FittedFeature::Plane { p, n }) => plane(*p, n.map(|c| c * factor)),
        other => other.clone(),
    };
    geoms.iter().map(scale).collect()
}

/// The outcome without its element: what an error path is compared on.
fn outcome(kind: Kind, geoms: &[ElementGeom<'_>], params: &ConstructParams) -> Result<(), ConstructError> {
    let got = eval(kind, geoms, params).map(|_| ());
    // The trait method agrees with `evaluate_with_diagnostics`.
    assert_eq!(run(&Any::new(kind), geoms, params).map(|_| ()), got, "{kind:?}");
    got
}

/// A hand-written case: the variant's inputs and the outcome they must have.
type Case = (Kind, Vec<ElementGeom<'static>>, Result<(), ConstructError>);

/// splitmix64, for the seeded integer cases.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// An integer in `-max..=max`.
    fn int(&mut self, max: i64) -> i64 {
        (self.next() % (2 * max as u64 + 1)) as i64 - max
    }

    /// A vector with integer components in `-9..=9`, not all zero.
    fn vec(&mut self) -> [i64; 3] {
        loop {
            let v = [self.int(9), self.int(9), self.int(9)];
            if v != [0, 0, 0] {
                return v;
            }
        }
    }

    /// A vector with integer components in `-2^49..2^49`, the first two not zero.
    fn wide(&mut self) -> [i64; 3] {
        loop {
            let v = [0; 3].map(|_| (self.next() >> 14) as i64 - (1 << 49));
            if v[0] != 0 && v[1] != 0 {
                return v;
            }
        }
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[(self.next() % from.len() as u64) as usize]
    }
}

fn icross(a: [i64; 3], b: [i64; 3]) -> [i64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn idot(a: [i64; 3], b: [i64; 3]) -> i64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn iscale(a: [i64; 3], k: i64) -> [i64; 3] {
    a.map(|c| c * k)
}

fn iadd(a: [i64; 3], b: [i64; 3]) -> [i64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Small integers are exact in binary64.
fn fv(a: [i64; 3]) -> [f64; 3] {
    a.map(|c| c as f64)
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
    ac1_file("plane_plane", Kind::PlanePlane, PLANE_PLANE, 18, |i, r, elem, diag| {
        let (p, d) = line_of(elem);
        let (want_p, want_d) = (v3(r, 12), v3(r, 15));
        assert!(dist(p, want_p) <= REL_TOL * size(want_p), "plane_plane point {i}");
        assert!(dist(d, want_d) <= REL_TOL, "plane_plane direction {i}");
        // Only two lines have a skew distance; the other variants report exactly +0.0.
        assert_eq!(diag.skew_distance_m.to_bits(), 0.0f64.to_bits(), "plane_plane skew {i}");
    });
    ac1_file("plane3", Kind::Plane3, PLANE3, 21, |i, r, elem, diag| {
        let want = v3(r, 18);
        assert!(dist(point_of(elem), want) <= REL_TOL * size(want), "plane3 point {i}");
        assert_eq!(diag.skew_distance_m.to_bits(), 0.0f64.to_bits(), "plane3 skew {i}");
    });
}

/// Three mutually perpendicular planes in general position: the ordinary three datum planes.
/// The quotient `|det| / max sij` of the last angle check is then 1 to rounding and can round
/// to one unit in the last place above 1, where the arcsine has no value; the variant limits
/// it to 1.
#[test]
fn req001_three_mutually_perpendicular_planes_in_general_position() {
    let params = params();
    // By hand: normals that are orthonormal to rounding, every plane through (1, 2, 3). The
    // exact intersection is that point, and because the three planes share their stored point
    // the right-hand side of the solve is zero: the result is the point bit for bit.
    let n = [
        [0xbfd1892ad783a7c0_u64, 0x3fe9d3ada7125b38, 0xbfe0bc70641462fa].map(f64::from_bits),
        [0xbfcd0887ea4a86ce_u64, 0xbfe2a5833d2c7dbf, 0xbfe8f8f2ae0394c7].map(f64::from_bits),
        [0xbfede83e1b99cbec_u64, 0xbfb85eb890c5f2f8, 0x3fd5ef3747a610c4].map(f64::from_bits),
    ];
    for i in 0..3 {
        for j in 0..3 {
            let want = if i == j { 1.0 } else { 0.0 };
            assert!((dot(n[i], n[j]) - want).abs() <= 1e-15, "the hand normals are orthonormal to rounding");
        }
    }
    let c = [1.0, 2.0, 3.0];
    let geoms = [plane(c, n[0]), plane(c, n[1]), plane(c, n[2])];
    let (elem, diag) = eval(Kind::Plane3, &geoms, &params).unwrap();
    assert_eq!(point_of(&elem), c);
    assert!(diag.angle_rad <= FRAC_PI_2 && FRAC_PI_2 - diag.angle_rad <= 1e-15, "angle {}", diag.angle_rad);
    assert_eq!(run(&Any::new(Kind::Plane3), &geoms, &params).unwrap().output(), &elem);

    // Seeded: 400 such triples, each normal of its own length and sign, each plane through
    // its own point, a quarter of them 1 km from the origin. The generator asserts that the
    // quotient of its model rounds above 1 in at least a twentieth of them.
    let all = rows(PLANE3_PERP);
    assert_eq!(all.len().to_string(), pin("plane3_perp.cases"));
    let mut far = 0;
    for (i, r) in all.iter().enumerate() {
        assert_eq!(r.len(), 22, "case {i}");
        let geoms = Kind::Plane3.inputs(r);
        let ev = run(&Any::new(Kind::Plane3), &geoms, &params).unwrap_or_else(|e| panic!("case {i}: {e}"));
        let (elem, diag) = eval(Kind::Plane3, &geoms, &params).unwrap();
        assert_eq!(ev.output(), &elem, "case {i}");
        let want = v3(r, 18);
        assert!(dist(point_of(&elem), want) <= REL_TOL * size(want), "case {i}: point");
        assert_on_inputs(Kind::Plane3, r, &elem, &diag, &format!("plane3_perp case {i}"));
        // The exact angle is pi/2 to rounding; the measured one is never above pi/2 and at
        // most `PERP_ANGLE_TOL` below it (not the 1e-12 rad of the other files).
        assert!((r[21] - FRAC_PI_2).abs() <= 1e-15, "case {i}: reference angle {}", r[21]);
        assert!(diag.angle_rad <= FRAC_PI_2, "case {i}: angle {}", diag.angle_rad);
        assert!(FRAC_PI_2 - diag.angle_rad <= PERP_ANGLE_TOL, "case {i}: angle {}", diag.angle_rad);
        assert_eq!(diag.skew_distance_m.to_bits(), 0.0f64.to_bits(), "case {i}");
        if size(v3(r, 0)) > 800.0 {
            far += 1;
        }
    }
    assert_eq!(far, all.len() / 4, "cases 1 km from the origin");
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

/// The exact tests have no hidden tolerance: inputs 1e-15 rad from parallel, a thousand times
/// closer than the fixture's nearest case, are not undefined. At a zero angular threshold
/// they give their element, and at 1e-8 rad they are ill-conditioned with the measured angle.
///
/// Every direction used is a unit vector in binary64 (`1 + 1e-30` rounds to 1), so the unit
/// vectors are the inputs themselves, the sine of each angle is the component `1e-15` and its
/// cosine is 1: the measured angle is `atan2(1e-15, 1)`, which rounds to `1e-15`. Each pair of
/// inputs meets at the origin exactly.
#[test]
fn req003_inputs_1e_15_rad_from_parallel_are_ill_conditioned_and_not_undefined() {
    let zero = ConstructParams::new(0.0, 0.0).unwrap();
    let params = ConstructParams::new(1e-8, 1e-6).unwrap();
    let tiny = 1e-15_f64;
    let (o, x, y, z) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    // The second line passes through the origin too: (2, 2e-15, 0) = 2 (1, 1e-15, 0).
    let cases: [(Kind, Vec<ElementGeom<'static>>); 5] = [
        (Kind::LineLine3, vec![line3(o, x), line3([2.0, 2.0 * tiny, 0.0], [1.0, tiny, 0.0])]),
        (Kind::LineLine2, vec![line2([0.0, 0.0], [1.0, 0.0]), line2([2.0, 2.0 * tiny], [1.0, tiny])]),
        // The line through (-1, 0, -1e-15) along (1, 0, 1e-15) meets the plane z = 0 at the origin.
        (Kind::LinePlane, vec![line3([-1.0, 0.0, -tiny], [1.0, 0.0, tiny]), plane(o, z)]),
        // Two planes through the origin whose normals are 1e-15 rad apart: the y axis.
        (Kind::PlanePlane, vec![plane(o, z), plane(o, [tiny, 0.0, 1.0])]),
        // The same two planes and the plane y = 0 meet at the origin. The first pair is the
        // nearly parallel one, and its angle is the first one checked.
        (Kind::Plane3, vec![plane(o, z), plane(o, [tiny, 0.0, 1.0]), plane(o, y)]),
    ];
    for (kind, geoms) in cases {
        let (elem, diag) = eval(kind, &geoms, &zero).unwrap_or_else(|e| panic!("{kind:?}: {e}"));
        if kind == Kind::PlanePlane {
            assert_eq!(line_of(&elem), (o, y), "{kind:?}");
        } else {
            assert_eq!(point_of(&elem), o, "{kind:?}");
        }
        assert_eq!(diag.angle_rad.to_bits(), tiny.to_bits(), "{kind:?}: angle {}", diag.angle_rad);
        assert_eq!(diag.skew_distance_m.to_bits(), 0.0f64.to_bits(), "{kind:?}");
        assert_eq!(run(&Any::new(kind), &geoms, &zero).unwrap().output(), &elem, "{kind:?}");

        let Err(ConstructError::IllConditioned(c)) = eval(kind, &geoms, &params) else {
            panic!("{kind:?}: expected IllConditioned")
        };
        assert_eq!(c.measure(), Measure::Angle, "{kind:?}");
        assert_eq!(c.value().to_bits(), tiny.to_bits(), "{kind:?}: value {}", c.value());
        assert_eq!(c.threshold().to_bits(), 1e-8f64.to_bits(), "{kind:?}");
        assert_eq!(outcome(kind, &geoms, &params), Err(ConstructError::IllConditioned(c)), "{kind:?}");
    }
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
    // The reason of a pair comes from that pair's own two points, and the pairs are tested in
    // the order 12, 13, 23. All three planes z = 0, z = 1, z = 0: the pair 12 is parallel
    // although the pair 13 is the same plane twice.
    assert_eq!(eval(Kind::Plane3, &[plane(o, z), plane(z, z), plane(diag_xy, z)], &p), parallel);
    // Pair 23 (z = 0 and z = 7) with the first plane's point at the height of the third.
    let (h, h2) = ([0.0, 0.0, 7.0], [1.0, 1.0, 7.0]);
    assert_eq!(eval(Kind::Plane3, &[plane(h, x), plane(o, z), plane(h2, z)], &p), parallel);
    // Pair 13 (z = 0 and z = 7) with the second plane's point at the height of the third.
    assert_eq!(eval(Kind::Plane3, &[plane(o, z), plane(h, x), plane(h2, z)], &p), parallel);
    // Pair 13 is the plane z = 7 twice; the second plane's point is not in it.
    assert_eq!(eval(Kind::Plane3, &[plane([3.0, 4.0, 7.0], z), plane(o, x), plane(h2, z)], &p), coincident);
    // Pair 23 is the plane z = 0 twice, or z = 0 and z = 1; the first plane's point is in neither.
    let off = [5.0, 0.0, 7.0];
    assert_eq!(eval(Kind::Plane3, &[plane(off, x), plane(o, z), plane(diag_xy, z)], &p), coincident);
    assert_eq!(eval(Kind::Plane3, &[plane(off, x), plane(o, z), plane([1.0, 1.0, 1.0], z)], &p), parallel);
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
    // The exact tests also come before the skew rule: exactly parallel lines one metre apart
    // are `parallel` under the strict rule, not `skew`, and the same line twice is `coincident`.
    assert_eq!(eval(Kind::LineLine3, &[line3(o, x), line3(y, x)], &strict), parallel);
    assert_eq!(eval(Kind::LineLine3, &[line3(o, x), line3([5.0, 0.0, 0.0], x)], &strict), coincident);
}

/// Exactly parallel and coincident inputs whose direction vectors differ in length. Their
/// unit vectors are rounded separately and are not exactly parallel (for (1, 3, 0) and
/// (7, 21, 0) they differ in the last bit), so the exact tests must also look at the vectors
/// as supplied. Undefined is decided for the exact inputs, whatever the thresholds.
#[test]
fn exactly_degenerate_inputs_of_unequal_length_are_undefined_under_every_threshold() {
    let parallel = Err(undefined(UndefinedReason::Parallel));
    let coincident = Err(undefined(UndefinedReason::Coincident));
    let o = [0.0, 0.0, 0.0];
    let z = [0.0, 0.0, 1.0];
    let (a, a7) = ([1.0, 3.0, 0.0], [7.0, 21.0, 0.0]);
    let (b, b7) = ([1.0, 3.0, 5.0], [7.0, 21.0, 35.0]);
    let e1 = [1.0, 0.0, 0.0];
    let cases: Vec<Case> = vec![
        // Two lines along (1, 3, 0), 3 / sqrt(10) m apart; in 3D, in 2D, and antiparallel.
        (Kind::LineLine3, vec![line3(o, a), line3(e1, a7)], parallel),
        (Kind::LineLine3, vec![line3(o, a7), line3(e1, neg(a))], parallel),
        (Kind::LineLine2, vec![line2([0.0, 0.0], [1.0, 3.0]), line2([1.0, 0.0], [7.0, 21.0])], parallel),
        // The same line twice: (2, 6, 10) = 2 (1, 3, 5) is on the line through the origin.
        (Kind::LineLine3, vec![line3(o, b), line3([2.0, 6.0, 10.0], b)], coincident),
        (Kind::LineLine3, vec![line3(o, b), line3([2.0, 6.0, 10.0], neg(b7))], coincident),
        (Kind::LineLine2, vec![line2([0.0, 0.0], [1.0, 3.0]), line2([2.0, 6.0], [7.0, 21.0])], coincident),
        // A line along (1, 1, 3) and a plane with normal (3, 3, -2): 3 + 3 - 6 = 0. The line
        // through (0, 0, 1) is off the plane, the line through the origin lies in it; both
        // are `parallel`.
        (Kind::LinePlane, vec![line3(z, [1.0, 1.0, 3.0]), plane(o, [3.0, 3.0, -2.0])], parallel),
        (Kind::LinePlane, vec![line3(o, [7.0, 7.0, 21.0]), plane(o, [3.0, 3.0, -2.0])], parallel),
        // Two planes with normals along (1, 3, 0), through the origin and through (1, 0, 0).
        (Kind::PlanePlane, vec![plane(o, a), plane(e1, a7)], parallel),
        (Kind::PlanePlane, vec![plane(o, a7), plane(e1, neg(a))], parallel),
        // The same plane twice: (5, 0, -1) is in the plane through the origin with normal
        // (1, 3, 5), because 5 + 0 - 5 = 0.
        (Kind::PlanePlane, vec![plane(o, b), plane([5.0, 0.0, -1.0], b)], coincident),
        (Kind::PlanePlane, vec![plane(o, b), plane([5.0, 0.0, -1.0], neg(b7))], coincident),
        // Three planes, one pair parallel, in each position (12, 13, 23); (3, -1, 0) is in
        // the plane through the origin with normal (1, 3, 0).
        (Kind::Plane3, vec![plane(o, a), plane(e1, a7), plane(o, z)], parallel),
        (Kind::Plane3, vec![plane(o, a), plane(o, z), plane(e1, a7)], parallel),
        (Kind::Plane3, vec![plane(o, z), plane(o, a), plane(e1, a7)], parallel),
        (Kind::Plane3, vec![plane(o, a), plane([3.0, -1.0, 0.0], a7), plane(o, z)], coincident),
        (Kind::Plane3, vec![plane(o, a), plane(o, z), plane([3.0, -1.0, 0.0], a7)], coincident),
        (Kind::Plane3, vec![plane(o, z), plane(o, a), plane([3.0, -1.0, 0.0], a7)], coincident),
        // The same with the plane through the origin with normal (1, 3, 5) given twice.
        (Kind::Plane3, vec![plane(o, b), plane([5.0, 0.0, -1.0], b7), plane(o, z)], coincident),
        (Kind::Plane3, vec![plane(o, b), plane(o, z), plane([5.0, 0.0, -1.0], b7)], coincident),
        (Kind::Plane3, vec![plane(o, z), plane(o, b), plane([5.0, 0.0, -1.0], b7)], coincident),
        // A prism: (11, 7, 12) = 2 (1, 2, 3) + 3 (3, 1, 2), no two normals parallel. The first
        // two planes meet in the line through the origin along (1, 7, -5), which never meets
        // the third plane 11 x + 7 y + 12 z = 12.
        (
            Kind::Plane3,
            vec![plane(o, [1.0, 2.0, 3.0]), plane(o, [3.0, 1.0, 2.0]), plane(z, [11.0, 7.0, 12.0])],
            parallel,
        ),
        // The same normals with all three planes through the origin: a common line.
        (
            Kind::Plane3,
            vec![plane(o, [1.0, 2.0, 3.0]), plane(o, [3.0, 1.0, 2.0]), plane(o, [11.0, 7.0, 12.0])],
            parallel,
        ),
    ];
    for (n, (kind, geoms, want)) in cases.iter().enumerate() {
        for threshold in [0.0, 1e-16, 1e-12, 1e-8, 1.0] {
            let p = ConstructParams::new(threshold, 1e-6).unwrap();
            assert_eq!(&outcome(*kind, geoms, &p), want, "case {n} ({kind:?}) at threshold {threshold:e}");
            // Every direction and normal rescaled at once: by 2^600 and 2^-600, far outside
            // the range in which a product of two components is representable, and by -3,
            // which is not a power of two. Still the exact inputs' answer.
            for factor in [2f64.powi(600), 2f64.powi(-600), -3.0] {
                let scaled = rescaled(geoms, factor);
                assert_eq!(&outcome(*kind, &scaled, &p), want, "case {n} ({kind:?}) rescaled by {factor:e}");
            }
        }
    }
    // Under the strict rule too: the exact tests come before the skew rule.
    let strict = with_rule(&ConstructParams::new(1e-8, 1e-6).unwrap(), LineLineRule::Strict);
    assert_eq!(outcome(Kind::LineLine3, &[line3(o, a), line3(e1, a7)], &strict), parallel);
}

/// The other half of every exact test: inputs that are not exactly degenerate although their
/// unit vectors are. `a` is (2, 1, 0) with its first component one unit in the last place
/// smaller, 4.4e-17 rad from (2, 1, 0) and from being perpendicular to (1, -2, 0). The tests
/// on the vectors as supplied do not fire (those products are exact and not zero), but the
/// unit vectors of `a` and of (2, 1, 0) are exactly parallel in binary64: the measured sine, or
/// the dot product with the unit normal, is exactly zero, and the result could only be formed
/// by dividing by it. The variant reports `Undefined` under every threshold instead. Likewise
/// three planes with the normals (1, 1, 0), (0, 1, 1) and (1 + 2^-52, 2, 1): their triple
/// product is 2^-52, that of the unit normals exactly zero. The generator's `check_hand_cases`
/// confirms each of these statements, and each outcome, with its model.
#[test]
fn inputs_whose_unit_vectors_are_exactly_degenerate_are_undefined() {
    let parallel = Err(undefined(UndefinedReason::Parallel));
    let coincident = Err(undefined(UndefinedReason::Coincident));
    let (o, x, z) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let a = [f64::from_bits(0x3fff_ffff_ffff_ffff), 1.0, 0.0];
    assert_eq!(2.0 - a[0], f64::EPSILON);
    let (b, b3, n) = ([2.0, 1.0, 0.0], [6.0, 3.0, 0.0], [1.0, -2.0, 0.0]);
    // A point of the line through the origin along `a`: 2 a, which is exact.
    let on = [2.0 * a[0], 2.0, 0.0];
    let nearly = [f64::from_bits(0x3ff0_0000_0000_0001), 2.0, 1.0];
    let cases: Vec<Case> = vec![
        (Kind::LineLine3, vec![line3(o, a), line3(z, b)], parallel),
        (Kind::LineLine3, vec![line3(o, a), line3(z, b3)], parallel),
        (Kind::LineLine3, vec![line3(o, a), line3(on, b3)], coincident),
        (Kind::LineLine2, vec![line2([0.0, 0.0], [a[0], 1.0]), line2([0.0, 1.0], [6.0, 3.0])], parallel),
        (Kind::LineLine2, vec![line2([0.0, 0.0], [a[0], 1.0]), line2([on[0], 2.0], [2.0, 1.0])], coincident),
        (Kind::LinePlane, vec![line3(z, a), plane(o, n)], parallel),
        // The reason of two planes comes from the normal as supplied: (1, 0, 0) is off the
        // plane through the origin with normal `a`, (0, 0, 1) is in it.
        (Kind::PlanePlane, vec![plane(o, a), plane(x, b3)], parallel),
        (Kind::PlanePlane, vec![plane(o, a), plane(z, b3)], coincident),
        // Three planes with that pair in each position, then the same plane twice.
        (Kind::Plane3, vec![plane(o, a), plane(x, b3), plane(o, z)], parallel),
        (Kind::Plane3, vec![plane(o, a), plane(o, z), plane(x, b3)], parallel),
        (Kind::Plane3, vec![plane(o, z), plane(o, a), plane(x, b3)], parallel),
        (Kind::Plane3, vec![plane(o, a), plane(z, b3), plane(o, z)], coincident),
        // No two planes nearly parallel; the triple product of the unit normals is zero.
        (Kind::Plane3, vec![plane(o, [1.0, 1.0, 0.0]), plane(o, [0.0, 1.0, 1.0]), plane(z, nearly)], parallel),
    ];
    for (i, (kind, geoms, want)) in cases.iter().enumerate() {
        for threshold in [0.0, 1e-8, 1.0] {
            let p = ConstructParams::new(threshold, 1e-6).unwrap();
            assert_eq!(&outcome(*kind, geoms, &p), want, "case {i} ({kind:?}) at threshold {threshold:e}");
        }
    }
}

/// Seeded integer inputs, classified by integer arithmetic: a pair of lines or planes is
/// undefined exactly when the cross product of the two integer directions is zero, a line and
/// a plane when the integer dot product is zero, three planes when a pair is parallel or the
/// integer triple product is zero. Components are at most 9 in magnitude when drawn and stay
/// below 1 000 after the multiplications below, so every product and sum the variants form on
/// the vectors as supplied is exact in binary64, and so is the difference of the integer points.
#[test]
fn seeded_integer_inputs_are_undefined_exactly_when_integer_arithmetic_says_so() {
    let parallel = Err(undefined(UndefinedReason::Parallel));
    let coincident = Err(undefined(UndefinedReason::Coincident));
    let thresholds = [ConstructParams::new(0.0, 0.0).unwrap(), ConstructParams::new(1e-8, 1e-6).unwrap()];
    let factors = [3, 5, 6, 7, 9, 10, 11, 13, -3, -7, -13];
    let mut rng = SplitMix(20261202);
    let mut seen = [0usize; 12];
    let check = |kind: Kind, geoms: Vec<ElementGeom<'static>>, want: Option<&Result<(), ConstructError>>| {
        for p in &thresholds {
            let got = outcome(kind, &geoms, p);
            match want {
                Some(w) => assert_eq!(&got, w, "{kind:?}: {geoms:?}"),
                // Not degenerate: an element. The smallest angle between two such integer
                // directions is far above 1e-8 rad (its sine is at least 1 / 243).
                None => assert_eq!(got, Ok(()), "{kind:?}: {geoms:?}"),
            }
        }
    };
    for _ in 0..1500 {
        let (d, e) = (rng.vec(), rng.vec());
        let k = rng.pick(&factors);
        let (p1, t) = (rng.vec(), rng.vec());

        // Two lines (or two planes) with exactly parallel directions d and k d. The second
        // point is on the first line (plane) in half of the cases.
        let on_line = iadd(p1, iscale(d, rng.int(4)));
        let p2 = if rng.next() % 2 == 0 { on_line } else { iadd(p1, t) };
        let w = [p2[0] - p1[0], p2[1] - p1[1], p2[2] - p1[2]];
        let same_line = icross(w, d) == [0, 0, 0];
        let want = if same_line { &coincident } else { &parallel };
        check(Kind::LineLine3, vec![line3(fv(p1), fv(d)), line3(fv(p2), fv(iscale(d, k)))], Some(want));
        seen[usize::from(same_line)] += 1;
        // In the plane through p1 with normal d: p1 + d x t.
        let in_plane = iadd(p1, icross(d, t));
        let q2 = if rng.next() % 2 == 0 { in_plane } else { iadd(p1, t) };
        let same_plane = idot(d, [q2[0] - p1[0], q2[1] - p1[1], q2[2] - p1[2]]) == 0;
        let want = if same_plane { &coincident } else { &parallel };
        check(Kind::PlanePlane, vec![plane(fv(p1), fv(d)), plane(fv(q2), fv(iscale(d, k)))], Some(want));
        seen[2 + usize::from(same_plane)] += 1;

        // Two directions that are not parallel: an element (skew lines give the midpoint).
        if icross(d, e) != [0, 0, 0] {
            check(Kind::LineLine3, vec![line3(fv(p1), fv(d)), line3(fv(p2), fv(iscale(e, k)))], None);
            check(Kind::PlanePlane, vec![plane(fv(p1), fv(d)), plane(fv(p2), fv(iscale(e, k)))], None);
            seen[4] += 1;

            // A line along d and a plane whose normal d x e is exactly perpendicular to it.
            let n = iscale(icross(d, e), rng.pick(&[1, 2, 3, 5]));
            assert_eq!(idot(n, d), 0);
            check(Kind::LinePlane, vec![line3(fv(p1), fv(iscale(d, k))), plane(fv(p2), fv(n))], Some(&parallel));
            seen[5] += 1;

            // Three planes whose third normal is an integer combination of the other two: no
            // pair is parallel and the triple product is zero.
            let (ca, cb) = (rng.pick(&[1, 2, 3, -2]), rng.pick(&[1, 3, -1, -5]));
            let n3 = iadd(iscale(d, ca), iscale(e, cb));
            assert_eq!(idot(d, icross(e, n3)), 0);
            check(
                Kind::Plane3,
                vec![plane(fv(p1), fv(d)), plane(fv(p2), fv(e)), plane(fv(t), fv(n3))],
                Some(&parallel),
            );
            seen[6] += 1;

            // Three planes of which two are parallel (normals d and k d), the pair in each
            // position in turn. The pairs are tested in the order 12, 13, 23 and the reason
            // comes from the two points of the parallel pair.
            let trio = [(p1, d), (q2, iscale(d, k)), (t, e)];
            let planes = rng.pick(&[[0, 1, 2], [0, 2, 1], [2, 0, 1]]).map(|i: usize| trio[i]);
            let pairs = [(0, 1), (0, 2), (1, 2)];
            let (i, j) = pairs.into_iter().find(|&(i, j)| icross(planes[i].1, planes[j].1) == [0, 0, 0]).unwrap();
            let (pi, pj) = (planes[i].0, planes[j].0);
            let same = idot(planes[i].1, [pj[0] - pi[0], pj[1] - pi[1], pj[2] - pi[2]]) == 0;
            let geoms = planes.iter().map(|(p, n)| plane(fv(*p), fv(*n))).collect();
            check(Kind::Plane3, geoms, Some(if same { &coincident } else { &parallel }));
            seen[9 + usize::from(same)] += 1;
        }
        // A line and a plane that are not parallel.
        if idot(d, e) != 0 {
            check(Kind::LinePlane, vec![line3(fv(p1), fv(d)), plane(fv(p2), fv(iscale(e, k)))], None);
            seen[7] += 1;
        }
        // Three planes in general position.
        let f = rng.vec();
        if idot(d, icross(e, f)) != 0 {
            check(Kind::Plane3, vec![plane(fv(p1), fv(d)), plane(fv(p2), fv(iscale(e, k))), plane(fv(t), fv(f))], None);
            seen[8] += 1;
        } else if icross(d, e) != [0, 0, 0] && icross(d, f) != [0, 0, 0] && icross(e, f) != [0, 0, 0] {
            // Coplanar normals met by chance, no pair parallel.
            check(Kind::Plane3, vec![plane(fv(p1), fv(d)), plane(fv(p2), fv(e)), plane(fv(t), fv(f))], Some(&parallel));
            seen[11] += 1;
        }
    }
    // Every class but the last (coplanar normals met by chance) is well represented.
    for (class, count) in seen.iter().enumerate().take(11) {
        assert!(*count >= 300, "class {class}: {count} cases");
    }
}

/// Exactly parallel inputs whose products are not exact in binary64. The components have
/// 50-bit significands (`n / 2^50` with a seeded integer `n`), and a parallel partner is 3, 5
/// or 7 times the vector, which is exact because it needs at most three more bits. The cross
/// product of the two vectors as supplied is still exactly zero: the two products in each of
/// its components are the same real number and so round to the same double. The points and
/// offsets are small integers, so the reason is decided by integer arithmetic here.
#[test]
fn seeded_full_width_parallel_inputs_are_undefined() {
    let parallel = Err(undefined(UndefinedReason::Parallel));
    let coincident = Err(undefined(UndefinedReason::Coincident));
    let zero = ConstructParams::new(0.0, 0.0).unwrap();
    let params = ConstructParams::new(1e-8, 1e-6).unwrap();
    // `n / 2^50`, exact for |n| < 2^53.
    let f = |n: [i64; 3]| n.map(|c| c as f64 / 2f64.powi(50));
    let mut rng = SplitMix(20261203);
    let mut limit = (0, 0);
    for _ in 0..500 {
        let (n, m) = (rng.wide(), rng.wide());
        let k = rng.pick(&[3, 5, 7, -3, -5, -7]);
        let p1 = rng.vec();
        // An offset with components in -4..=4, so that its products with n stay below 2^53.
        let t = loop {
            let t = [rng.int(4), rng.int(4), rng.int(4)];
            if t != [0, 0, 0] {
                break t;
            }
        };
        let p2 = iadd(p1, t);
        let (d, dk) = (f(n), f(iscale(n, k)));
        let on_line = if icross(t, n) == [0, 0, 0] { coincident } else { parallel };
        let in_plane = if idot(n, t) == 0 { coincident } else { parallel };
        // A normal exactly perpendicular to n: (n1, -n0, 0), or three times it.
        let perp = f(iscale([n[1], -n[0], 0], rng.pick(&[1, 3])));
        for p in [&zero, &params] {
            // Two lines, two planes: parallel, or the same one when the second point is the first.
            assert_eq!(outcome(Kind::LineLine3, &[line3(fv(p1), d), line3(fv(p2), dk)], p), on_line);
            assert_eq!(outcome(Kind::LineLine3, &[line3(fv(p1), dk), line3(fv(p1), d)], p), coincident);
            assert_eq!(outcome(Kind::PlanePlane, &[plane(fv(p1), d), plane(fv(p2), dk)], p), in_plane);
            assert_eq!(outcome(Kind::PlanePlane, &[plane(fv(p1), dk), plane(fv(p1), d)], p), coincident);
            // A line and a plane: n . (n1, -n0, 0) = 0.
            assert_eq!(outcome(Kind::LinePlane, &[line3(fv(p1), dk), plane(fv(p2), perp)], p), parallel);
            // Three planes with the parallel pair in each position.
            let third = plane(fv(t), f(m));
            let pair = [plane(fv(p1), d), plane(fv(p2), dk)];
            assert_eq!(outcome(Kind::Plane3, &[pair[0].clone(), pair[1].clone(), third.clone()], p), in_plane);
            assert_eq!(outcome(Kind::Plane3, &[pair[0].clone(), third.clone(), pair[1].clone()], p), in_plane);
            assert_eq!(outcome(Kind::Plane3, &[third.clone(), pair[0].clone(), pair[1].clone()], p), in_plane);
        }

        // The limit of the exact tests (module documentation): normals n, m and n + m are
        // exactly coplanar, but their triple product is a sum of rounded products and need not
        // be exactly zero. Whatever the exact tests see, the planes are refused under the
        // fixture threshold, because their measured angle is of rounding size; which of the
        // two refusals it is, and the outcome at a zero threshold, are not pinned.
        let coplanar = [plane(fv(p1), f(n)), plane(fv(p2), f(m)), plane(fv(t), f(iadd(n, m)))];
        match outcome(Kind::Plane3, &coplanar, &params) {
            Err(ConstructError::Undefined { reason: UndefinedReason::Parallel }) => limit.0 += 1,
            Err(ConstructError::IllConditioned(c)) => {
                assert!(c.value() < 1e-14, "{}", c.value());
                limit.1 += 1;
            }
            other => panic!("exactly coplanar normals at 1e-8 rad: {other:?}"),
        }
    }
    // The split is reported, not asserted (`-- --nocapture`); the leaf's notes quote it.
    println!("exactly coplanar normals at 1e-8 rad: {} undefined, {} ill-conditioned", limit.0, limit.1);
    assert_eq!(limit.0 + limit.1, 500);
}

/// The three-plane solve runs under a relative tolerance of zero: no hidden threshold decides
/// rank. Once the angle checks stand aside (a zero angular threshold), planes that are
/// degenerate to rounding are still solved, and only a factor that is exactly singular in
/// binary64 is refused, as `Undefined(parallel)`.
#[test]
fn req001_three_plane_solve_has_no_hidden_rank_tolerance() {
    let zero = ConstructParams::new(0.0, 0.0).unwrap();
    let params = params();
    let (o, x, y, z) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);

    // By hand: the planes x = 0 and y = 0 meet in the z axis, which the plane through
    // (0, 0, 1) with normal (1, 1, 1e-13) crosses at (0, 0, 1), at an angle whose sine is
    // 1e-13 / sqrt(2 + 1e-26). A relative rank tolerance as small as 1e-12 would refuse them.
    let tilted = [plane(o, x), plane(o, y), plane(z, [1.0, 1.0, 1e-13])];
    let (elem, diag) = eval(Kind::Plane3, &tilted, &zero).unwrap();
    assert_eq!(point_of(&elem), z);
    let want = 1e-13 / 2f64.sqrt();
    assert!((diag.angle_rad - want).abs() <= 1e-15 * want, "angle {}", diag.angle_rad);
    assert_eq!(run(&Any::new(Kind::Plane3), &tilted, &zero).unwrap().output(), &elem);
    let Err(ConstructError::IllConditioned(c)) = eval(Kind::Plane3, &tilted, &params) else {
        panic!("expected IllConditioned at 1e-8 rad")
    };
    assert_eq!(c.value().to_bits(), diag.angle_rad.to_bits());

    // Seeded (fixture plane3_flat.tsv): three planes through one point whose normals are
    // coplanar to rounding, so the exact answer is that point and the right-hand side of the
    // solve is zero. Which factors are exactly singular is decided by the generator's model
    // of the solve; no exact test fires on any row.
    let (mut solved, mut singular) = (0, 0);
    for (n, line) in data_lines(PLANE3_FLAT).enumerate() {
        let t: Vec<&str> = line.split('\t').collect();
        assert_eq!(t.len(), 1 + 18 + 2, "row {n}");
        let r: Vec<f64> = t[1..19].iter().map(|s| unhex(s)).collect();
        let (angle, value) = (unhex(t[19]), unhex(t[20]));
        let geoms = Kind::Plane3.inputs(&r);
        let point = v3(&r, 0);
        assert!(v3(&r, 6) == point && v3(&r, 12) == point, "row {n}: one common point");
        assert!(value > 0.0 && value < 1e-15 && (value - angle).abs() <= 1e-15, "row {n}: {value:e}");
        match t[0] {
            "ok" => {
                let (elem, diag) = eval(Kind::Plane3, &geoms, &zero).unwrap_or_else(|e| panic!("row {n}: {e}"));
                assert_eq!(point_of(&elem), point, "row {n}");
                assert_eq!(diag.angle_rad.to_bits(), value.to_bits(), "row {n}: angle {:e}", diag.angle_rad);
                assert_eq!(run(&Any::new(Kind::Plane3), &geoms, &zero).unwrap().output(), &elem, "row {n}");
                solved += 1;
            }
            "undefined" => {
                assert_eq!(outcome(Kind::Plane3, &geoms, &zero), Err(undefined(UndefinedReason::Parallel)), "row {n}");
                singular += 1;
            }
            other => panic!("row {n}: {other}"),
        }
        // The refusal of a singular factor follows the angle checks: under the fixture
        // threshold every row, solved or not, is ill-conditioned with the measured angle.
        let Err(ConstructError::IllConditioned(c)) = eval(Kind::Plane3, &geoms, &params) else {
            panic!("row {n}: expected IllConditioned at 1e-8 rad")
        };
        assert_eq!(c.measure(), Measure::Angle, "row {n}");
        assert_eq!(c.value().to_bits(), value.to_bits(), "row {n}: value {:e}", c.value());
    }
    assert_eq!((solved + singular).to_string(), pin("plane3_flat.cases"));
    assert_eq!(solved.to_string(), pin("plane3_flat.ok"));
    assert!(solved >= 10 && singular >= 5, "{solved} solved, {singular} singular");

    // The triple the review of the first build named as reaching the singular factor (three
    // planes through the origin; exact triple product of the normals 4.3e-18, not zero). It
    // is still undefined at a zero threshold, but no longer through the solve: the triple
    // product of its normals as supplied rounds to exactly zero, so an exact test refuses it
    // first (the generator's `check_hand_cases` confirms both statements). The rows above
    // are the cases the solve itself decides.
    let review = [
        [0xbfe0b611c40e668e_u64, 0x3fd6edbb0e6ab6ca, 0x3fe8c3d6a4ffa854].map(f64::from_bits),
        [0x3fd86ac54c2c55bc_u64, 0xbfeb819da5c4b3f7, 0xbfd5c2172ee0a595].map(f64::from_bits),
        [0x3fb2894db3d89d0e_u64, 0xbfeefc52e63b8bd5, 0x3fce998745636d2a].map(f64::from_bits),
    ];
    let geoms = [plane(o, review[0]), plane(o, review[1]), plane(o, review[2])];
    assert_eq!(outcome(Kind::Plane3, &geoms, &zero), Err(undefined(UndefinedReason::Parallel)));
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

const FILES: [(&str, Kind, &str); 7] = [
    ("line_line_3d", Kind::LineLine3, LINE_LINE_3D),
    ("line_line_2d", Kind::LineLine2, LINE_LINE_2D),
    ("line_plane", Kind::LinePlane, LINE_PLANE),
    ("plane_plane", Kind::PlanePlane, PLANE_PLANE),
    ("plane3", Kind::Plane3, PLANE3),
    ("plane3_perp", Kind::Plane3, PLANE3_PERP),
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

    // The wire form of the rule: the named count `rule` (0 or 1) in the canonical parameter
    // bytes. Its digest goes into every declaration and `construct.*` journal event made with
    // a named rule, so the name and the encoding are pinned by the generator's bytes.
    for (key, rule) in [("default", LineLineRule::CommonPerpendicularMidpoint), ("strict", LineLineRule::Strict)] {
        let named = with_rule(&params, rule);
        assert_eq!(String::from_utf8(named.canonical_bytes()).unwrap(), pin(&format!("params.rule_{key}")), "{key}");
        assert_eq!(named.digest().as_str(), pin(&format!("params_digest.rule_{key}")), "{key}");
        let decl = Any::new(Kind::LineLine3).declare(&named);
        let want = pin(&format!("decl.line_line.rule_{key}"));
        assert_eq!(String::from_utf8(decl.canonical_bytes()).unwrap(), want, "{key}");
    }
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
            // Every direction and normal of the case at once: the product of two components
            // then lies near 2^1200 or 2^-1200, outside the binary64 range, so an exact test
            // that multiplied the vectors as supplied without first bringing each back to
            // unit scale would overflow or see zeros.
            for factor in [2f64.powi(600), 2f64.powi(-600), -2f64.powi(-600)] {
                let got = eval(kind, &rescaled(&kind.inputs(r), factor), &params)
                    .unwrap_or_else(|e| panic!("{name} case {i}, all directions times {factor:e}: {e}"));
                assert_eq!(got.0.canonical_bytes(), want.0.canonical_bytes(), "{name} case {i} times {factor:e}");
                assert_eq!(got.1.skew_distance_m.to_bits(), want.1.skew_distance_m.to_bits());
                assert_eq!(got.1.angle_rad.to_bits(), want.1.angle_rad.to_bits());
            }
        }
    }
}

/// Directions and normals at the two ends of the binary64 range. The power of two that brings
/// a vector whose largest component is in the top binade back to unit scale is not a normal
/// number and is applied in two factors; the largest component of a valid direction can also
/// be subnormal. Such inputs behave exactly as the same directions at unit scale.
#[test]
fn directions_at_the_ends_of_the_binary64_range_behave_as_at_unit_scale() {
    let p = ConstructParams::new(1e-8, 1e-6).unwrap();
    let parallel = Err(undefined(UndefinedReason::Parallel));
    let (o, q) = ([0.0, 0.0, 0.0], [1.0, 2.0, 5.0]);
    // (c, s): directions c (+-1, +-1, +-1) s. With c = 3 and s = 2^-1024 the largest component
    // is subnormal and the norm is just inside the normal range; with c = 4 and s = 2^1021 the
    // largest component is 2^1023.
    let ends = [(3.0, f64::from_bits(1 << 50)), (4.0, f64::from_bits(0x7FC0_0000_0000_0000))];
    assert_eq!((ends[0].1, ends[1].1), (f64::MIN_POSITIVE / 4.0, 2f64.powi(1021)));
    for (c, s) in ends {
        let at = |scale: f64, v: [f64; 3]| v.map(|x| x * c * scale);
        // Not degenerate, and exactly degenerate against a partner of ordinary size:
        // (1, 1, 1) is parallel to (7, 7, 7), perpendicular to (1, -1, 0), and coplanar with
        // (1, -1, 1) and (1, 0, 1).
        let build = |scale: f64| -> Vec<(Kind, Vec<ElementGeom<'static>>, bool)> {
            let (a, b, c3, n) = (
                at(scale, [1.0, 1.0, 1.0]),
                at(scale, [1.0, -1.0, 1.0]),
                at(scale, [1.0, 1.0, -1.0]),
                at(scale, [1.0, -1.0, 0.0]),
            );
            let seven = [7.0, 7.0, 7.0];
            vec![
                (Kind::LineLine3, vec![line3(o, a), line3(q, b)], false),
                (Kind::LineLine3, vec![line3(o, a), line3(q, seven)], true),
                (Kind::LinePlane, vec![line3(q, a), plane(o, b)], false),
                (Kind::LinePlane, vec![line3(q, a), plane(o, n)], true),
                (Kind::PlanePlane, vec![plane(o, a), plane(q, b)], false),
                (Kind::PlanePlane, vec![plane(o, a), plane(q, seven)], true),
                (Kind::Plane3, vec![plane(o, a), plane(q, b), plane(o, c3)], false),
                (Kind::Plane3, vec![plane(o, a), plane(q, seven), plane(o, c3)], true),
                (Kind::Plane3, vec![plane(o, a), plane(q, b), plane(o, [1.0, 0.0, 1.0])], true),
            ]
        };
        for ((kind, extreme, degenerate), (_, unit, _)) in build(s).into_iter().zip(build(1.0)) {
            if degenerate {
                assert_eq!(outcome(kind, &extreme, &p), parallel, "{kind:?} at {s:e}");
            } else {
                let want = eval(kind, &unit, &p).unwrap_or_else(|e| panic!("{kind:?} at unit scale: {e}"));
                assert_eq!(eval(kind, &extreme, &p), Ok(want), "{kind:?} at {s:e}");
            }
        }
    }

    // Both vectors in the top binade, exactly parallel and of unequal length: (1, 3, 0) 2^1022
    // and (7, 21, 0) 2^1019. Their unit vectors are not parallel (as for (1, 3, 0) and
    // (7, 21, 0) themselves), so only the test on the vectors as supplied can find them, and a
    // product of two of their components as stored is beyond the binary64 range.
    let z = [0.0, 0.0, 1.0];
    let (top, top7) = ([1.0, 3.0, 0.0].map(|c| c * 2f64.powi(1022)), [7.0, 21.0, 0.0].map(|c| c * 2f64.powi(1019)));
    assert!(top[1] > f64::MAX / 2.0 && top7[1] > f64::MAX / 2.0 && (top[1] * top7[0]).is_infinite());
    for threshold in [0.0, 1e-8] {
        let p = ConstructParams::new(threshold, 1e-6).unwrap();
        assert_eq!(outcome(Kind::LineLine3, &[line3(o, top), line3(q, top7)], &p), parallel);
        assert_eq!(outcome(Kind::PlanePlane, &[plane(o, top), plane(q, top7)], &p), parallel);
        assert_eq!(outcome(Kind::Plane3, &[plane(o, top), plane(q, top7), plane(o, z)], &p), parallel);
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
    // The cases above fail before the result is formed. These reach each variant's last check
    // with an infinite coordinate and no NaN, and must name the variant's own operation:
    // two lines that meet at (1.2e308, 0, 0), where the sum of the two closest points
    // overflows before it is halved; a line through (1.7e308, 1.7e308, 1.7e308) along
    // (1, 1, 1) and the plane x = -1.7e308, whose distance along x overflows; and the planes
    // x + y = 2.4e308, x - y = 1.2e308 and z = 0, which meet at x = 1.8e308, beyond `f64::MAX`.
    let (m, q) = (1.2e308, 1.7e308);
    let infinite = |op| Err(ConstructError::Num(NumError::Infinite { op, index: None }));
    let cases: [(Kind, Vec<ElementGeom<'static>>, &str); 3] = [
        (
            Kind::LineLine3,
            vec![line3([m, 0.0, 0.0], y), line3([m, 0.0, 0.0], [1.0, 1.0, 0.0])],
            "construct.intersect.line_line",
        ),
        (
            Kind::LinePlane,
            vec![line3([q, q, q], [1.0, 1.0, 1.0]), plane([-q, 0.0, 0.0], x)],
            "construct.intersect.line_plane",
        ),
        (
            Kind::Plane3,
            vec![plane([m, m, 0.0], [1.0, 1.0, 0.0]), plane([m, 0.0, 0.0], [1.0, -1.0, 0.0]), plane(o, z)],
            "construct.intersect.plane3",
        ),
    ];
    for (kind, geoms, op) in cases {
        assert_eq!(outcome(kind, &geoms, &p), infinite(op), "{kind:?}");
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

// ------------------------------------------------------------------ the Design's performance budget

/// The Design's budget, less than 1 microsecond per intersection, measured on `evaluate` with
/// bound inputs over the first 500 cases of each AC-1 file (best of 7 passes of 100 rounds), on
/// an optimised build of an otherwise idle machine:
/// `cargo test --release -p fid-construct --test ops_intlin -- --ignored design_budget --nocapture`.
///
/// The budget is asserted for the three variants that meet it. `plane3` does not (the leaf's
/// Open questions record the measurement and the open decision): its time is printed, not
/// asserted.
#[test]
#[ignore = "benchmark: run with --release on reference hardware"]
fn design_budget_one_microsecond_per_intersection() {
    if cfg!(debug_assertions) {
        panic!("run the benchmark with --release");
    }
    let params = params();
    let budget_ns = 1000.0;
    for (name, kind, tsv, asserted) in [
        ("line_line (3D)", Kind::LineLine3, LINE_LINE_3D, true),
        ("line_line (2D)", Kind::LineLine2, LINE_LINE_2D, true),
        ("line_plane", Kind::LinePlane, LINE_PLANE, true),
        ("plane_plane", Kind::PlanePlane, PLANE_PLANE, true),
        ("plane3", Kind::Plane3, PLANE3, false),
    ] {
        let cases: Vec<Vec<ElementGeom<'static>>> = rows(tsv).iter().take(500).map(|r| kind.inputs(r)).collect();
        let c = Any::new(kind);
        let decl = c.declare(&params);
        let bound: Vec<Inputs<'_>> = cases.iter().map(|g| Inputs::bind(&decl, g).unwrap()).collect();
        let rounds = 100;
        let mut best = f64::INFINITY;
        let mut ok = 0usize;
        for _ in 0..7 {
            let start = std::time::Instant::now();
            for _ in 0..rounds {
                for b in &bound {
                    ok += usize::from(std::hint::black_box(c.evaluate(std::hint::black_box(b), &params)).is_ok());
                }
            }
            let ns = start.elapsed().as_secs_f64() * 1e9 / (rounds * bound.len()) as f64;
            if ns < best {
                best = ns;
            }
        }
        assert_eq!(ok, 7 * rounds * bound.len(), "{name}");
        println!("{name}: {best:.0} ns per evaluation (budget {budget_ns:.0} ns, asserted: {asserted})");
        if asserted {
            assert!(best < budget_ns, "{name}: {best:.0} ns per evaluation");
        }
    }
}
