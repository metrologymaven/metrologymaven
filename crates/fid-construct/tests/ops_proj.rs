//! Acceptance tests AC-1..AC-4 (REQ-001..REQ-004) for `KRN.CONS.OPS.PROJ`
//! (`fid_construct::ops_proj`).
//!
//! Expected values come from `fixtures/cons/make_proj_fixtures.py` (stdlib Python, never this
//! crate): closed-form references in exact rational arithmetic (AC-1), the binary64 bit
//! pattern of every output and digests of the canonical outputs (AC-4), and seeded cases on
//! both sides of the angular threshold. The AC-2 and AC-3 cases and the boundary cases are
//! written out here from the spec. Uses `include_str!` so every test runs identically on
//! x86-64, ARM64 and `wasm32-wasip1`; the committed pins are what makes CI compare those
//! platforms bit for bit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, run, ConstructError, ConstructParams, ConstructedElement, Construction, ElementGeom, ElementId, InputKind,
    Inputs, Measure, QuantityKind, Scalar, UndefinedReason,
};
use fid_construct::ops_proj::{
    ProjectCirclePlane, ProjectLinePlane, ProjectPointLine, ProjectPointPlane, ProjectionDiagnostics,
    ALG_PROJECT_CIRCLE_PLANE, ALG_PROJECT_LINE_PLANE, ALG_PROJECT_POINT_LINE, ALG_PROJECT_POINT_PLANE, ROLE_CIRCLE,
    ROLE_LINE, ROLE_PLANE, ROLE_POINT,
};
use fid_fit::contract::{FittedFeature, PointsView, Primitive};
use fid_kci::kci::sha256_digest;
use fid_num::NumError;

const POINT_PLANE_TSV: &str = include_str!("../../../fixtures/cons/proj-v1/point_plane.tsv");
const POINT_LINE_TSV: &str = include_str!("../../../fixtures/cons/proj-v1/point_line.tsv");
const LINE_PLANE_TSV: &str = include_str!("../../../fixtures/cons/proj-v1/line_plane.tsv");
const CIRCLE_PLANE_TSV: &str = include_str!("../../../fixtures/cons/proj-v1/circle_plane.tsv");
const POINT_PLANE_PINS: &str = include_str!("../../../fixtures/cons/proj-v1/point_plane.pins.tsv");
const POINT_LINE_PINS: &str = include_str!("../../../fixtures/cons/proj-v1/point_line.pins.tsv");
const LINE_PLANE_PINS: &str = include_str!("../../../fixtures/cons/proj-v1/line_plane.pins.tsv");
const CIRCLE_PLANE_PINS: &str = include_str!("../../../fixtures/cons/proj-v1/circle_plane.pins.tsv");
const DEGENERATE_TSV: &str = include_str!("../../../fixtures/cons/proj-v1/degenerate.tsv");
const PINS_TXT: &str = include_str!("../../../fixtures/cons/proj-v1/pins.txt");

/// AC-1's tolerance [unverified tolerance in the spec]. Positions and distances are compared
/// relative to the case scale (the largest input coordinate or radius, at least 1 m), unit
/// directions absolutely, and radii and semi-axes relative to their own value.
const REL_TOL: f64 = 1e-12;

type V3 = [f64; 3];
type Diagnosed = Result<(ConstructedElement, ProjectionDiagnostics), ConstructError>;

// ------------------------------------------------------------------ helpers

fn id1() -> ElementId {
    ElementId::parse("00000000-0000-7000-8000-000000000001").unwrap()
}

fn id2() -> ElementId {
    ElementId::parse("00000000-0000-7000-8000-000000000002").unwrap()
}

/// The thresholds of the 1 000-case files.
fn params() -> ConstructParams {
    ConstructParams::new(1e-6, 1e-6).unwrap()
}

fn data_lines(text: &'static str) -> impl Iterator<Item = &'static str> {
    text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
}

fn parse_rows(tsv: &'static str) -> Vec<Vec<f64>> {
    data_lines(tsv).map(|l| l.split('\t').map(|t| t.parse::<f64>().unwrap()).collect()).collect()
}

fn pin(key: &str) -> &'static str {
    let prefix = format!("{key}=");
    data_lines(PINS_TXT).find_map(|l| l.strip_prefix(prefix.as_str())).unwrap()
}

fn v3(r: &[f64], i: usize) -> V3 {
    [r[i], r[i + 1], r[i + 2]]
}

fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot3(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn len3(a: V3) -> f64 {
    dot3(a, a).sqrt()
}

fn dist(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f64>().sqrt()
}

fn unit3(a: V3) -> V3 {
    let l = len3(a);
    [a[0] / l, a[1] / l, a[2] / l]
}

fn hex(x: f64) -> String {
    format!("{:016x}", x.to_bits())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Point,
    Line,
    Circle,
    Ellipse,
}

/// The numbers of a result in fixture order: point `c`; line `p d`; circle `c n r`; ellipse
/// `c n d a b`.
#[derive(Debug, Clone, PartialEq)]
struct Flat {
    kind: Kind,
    v: Vec<f64>,
}

fn flat(e: &ConstructedElement) -> Flat {
    match e.as_feature().unwrap() {
        FittedFeature::Point { c } => Flat { kind: Kind::Point, v: c.to_vec() },
        FittedFeature::Line3 { p, d } => Flat { kind: Kind::Line, v: [*p, *d].concat() },
        FittedFeature::Circle3 { c, n, r } => Flat { kind: Kind::Circle, v: [&c[..], &n[..], &[*r]].concat() },
        FittedFeature::Ellipse { c, n, d, a, b } => {
            Flat { kind: Kind::Ellipse, v: [&c[..], &n[..], &d[..], &[*a, *b]].concat() }
        }
        other => panic!("a projection returned {other:?}"),
    }
}

/// Compares a result with its reference. `dir_tol` is the tolerance of the direction the
/// construction computes (a projected line direction, an ellipse's major axis); `b_tol` the
/// tolerance of an ellipse's minor semi-axis relative to the major one, or `None` to compare
/// it relative to its own value.
fn assert_close(ctx: &str, got: &Flat, want: &Flat, scale: f64, dir_tol: f64, b_tol: Option<f64>) {
    assert_eq!(got.kind, want.kind, "{ctx}: kind");
    let (g, w) = (&got.v, &want.v);
    let position = |i: usize| {
        let e = dist(&g[i..i + 3], &w[i..i + 3]);
        assert!(e <= REL_TOL * scale, "{ctx}: position off by {e:e} (scale {scale:e})");
    };
    let direction = |i: usize, tol: f64, what: &str| {
        let e = dist(&g[i..i + 3], &w[i..i + 3]);
        assert!(e <= tol, "{ctx}: {what} off by {e:e} (tolerance {tol:e})");
        assert!((len3(v3(g, i)) - 1.0).abs() <= 4.0 * f64::EPSILON, "{ctx}: {what} is not unit");
    };
    let length = |i: usize, what: &str| {
        let e = (g[i] - w[i]).abs();
        assert!(e <= REL_TOL * w[i], "{ctx}: {what} {:e} vs {:e}", g[i], w[i]);
    };
    position(0);
    match got.kind {
        Kind::Point => {}
        Kind::Line => direction(3, dir_tol, "direction"),
        Kind::Circle => {
            direction(3, REL_TOL, "normal");
            length(6, "radius");
        }
        Kind::Ellipse => {
            direction(3, REL_TOL, "normal");
            direction(6, dir_tol, "major axis");
            length(9, "major semi-axis");
            match b_tol {
                None => length(10, "minor semi-axis"),
                Some(t) => {
                    let e = (g[10] - w[10]).abs();
                    assert!(e <= t * w[9], "{ctx}: minor semi-axis {:e} vs {:e}", g[10], w[10]);
                }
            }
            assert!(g[9] >= g[10] && g[10] > 0.0, "{ctx}: semi-axes not ordered");
        }
    }
}

/// One projection variant with its fixture files.
trait Variant: Construction + Sized {
    const NAME: &'static str;
    const REFS: &'static str;
    const PINS: &'static str;
    /// Columns of a row holding position coordinates (and the radius): the case scale.
    const POSITIONS: &'static [usize];

    fn make() -> Self;

    fn diagnose(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Diagnosed;

    /// The two inputs, in declared order, from the input columns of a row.
    fn geoms(r: &[f64]) -> [ElementGeom<'static>; 2];

    /// The reference result of a row and its distance.
    fn reference(r: &[f64]) -> (Flat, f64);

    /// The tokens of a pins row for a result and its distance.
    fn pin_tokens(f: &Flat, s: f64) -> Vec<String> {
        f.v.iter().chain([&s]).map(|x| hex(*x)).collect()
    }
}

impl Variant for ProjectPointPlane {
    const NAME: &'static str = "point_plane";
    const REFS: &'static str = POINT_PLANE_TSV;
    const PINS: &'static str = POINT_PLANE_PINS;
    const POSITIONS: &'static [usize] = &[0, 1, 2, 3, 4, 5];

    fn make() -> Self {
        ProjectPointPlane::new(id1(), id2()).unwrap()
    }

    fn diagnose(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Diagnosed {
        self.evaluate_with_diagnostics(inputs, params)
    }

    fn geoms(r: &[f64]) -> [ElementGeom<'static>; 2] {
        [point(v3(r, 0)), plane(v3(r, 3), v3(r, 6))]
    }

    fn reference(r: &[f64]) -> (Flat, f64) {
        (Flat { kind: Kind::Point, v: r[9..12].to_vec() }, r[12])
    }
}

impl Variant for ProjectPointLine {
    const NAME: &'static str = "point_line";
    const REFS: &'static str = POINT_LINE_TSV;
    const PINS: &'static str = POINT_LINE_PINS;
    const POSITIONS: &'static [usize] = &[0, 1, 2, 3, 4, 5];

    fn make() -> Self {
        ProjectPointLine::new(id1(), id2()).unwrap()
    }

    fn diagnose(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Diagnosed {
        self.evaluate_with_diagnostics(inputs, params)
    }

    fn geoms(r: &[f64]) -> [ElementGeom<'static>; 2] {
        [point(v3(r, 0)), line(v3(r, 3), v3(r, 6))]
    }

    fn reference(r: &[f64]) -> (Flat, f64) {
        (Flat { kind: Kind::Point, v: r[9..12].to_vec() }, r[12])
    }
}

impl Variant for ProjectLinePlane {
    const NAME: &'static str = "line_plane";
    const REFS: &'static str = LINE_PLANE_TSV;
    const PINS: &'static str = LINE_PLANE_PINS;
    const POSITIONS: &'static [usize] = &[0, 1, 2, 6, 7, 8];

    fn make() -> Self {
        ProjectLinePlane::new(id1(), id2()).unwrap()
    }

    fn diagnose(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Diagnosed {
        self.evaluate_with_diagnostics(inputs, params)
    }

    fn geoms(r: &[f64]) -> [ElementGeom<'static>; 2] {
        [line(v3(r, 0), v3(r, 3)), plane(v3(r, 6), v3(r, 9))]
    }

    fn reference(r: &[f64]) -> (Flat, f64) {
        (Flat { kind: Kind::Line, v: r[12..18].to_vec() }, r[18])
    }
}

impl Variant for ProjectCirclePlane {
    const NAME: &'static str = "circle_plane";
    const REFS: &'static str = CIRCLE_PLANE_TSV;
    const PINS: &'static str = CIRCLE_PLANE_PINS;
    const POSITIONS: &'static [usize] = &[0, 1, 2, 6, 7, 8, 9];

    fn make() -> Self {
        ProjectCirclePlane::new(id1(), id2()).unwrap()
    }

    fn diagnose(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Diagnosed {
        self.evaluate_with_diagnostics(inputs, params)
    }

    fn geoms(r: &[f64]) -> [ElementGeom<'static>; 2] {
        [circle(v3(r, 0), v3(r, 3), r[6]), plane(v3(r, 7), v3(r, 10))]
    }

    /// Columns `kind c n d a b s`: kind 0 is a circle (`d = 0`, `a = b = r`), kind 1 an ellipse.
    fn reference(r: &[f64]) -> (Flat, f64) {
        let f = if r[13] == 0.0 {
            assert_eq!((r[20], r[21], r[22]), (0.0, 0.0, 0.0));
            assert_eq!(r[23], r[24]);
            Flat { kind: Kind::Circle, v: [&r[14..20], &r[23..24]].concat() }
        } else {
            assert_eq!(r[13], 1.0);
            Flat { kind: Kind::Ellipse, v: r[14..25].to_vec() }
        };
        (f, r[25])
    }

    fn pin_tokens(f: &Flat, s: f64) -> Vec<String> {
        let (kind, v) = match f.kind {
            Kind::Circle => ("0", [&f.v[0..6], &[0.0, 0.0, 0.0, f.v[6], f.v[6]]].concat()),
            Kind::Ellipse => ("1", f.v.clone()),
            other => panic!("circle_plane returned {other:?}"),
        };
        [kind.to_string()].into_iter().chain(v.iter().chain([&s]).map(|x| hex(*x))).collect()
    }
}

/// Evaluates with diagnostics on a given construction value.
fn diagnose_on<V: Variant>(c: &V, geoms: &[ElementGeom<'static>; 2], params: &ConstructParams) -> Diagnosed {
    let decl = c.declare(params);
    let bound = Inputs::bind(&decl, geoms)?;
    c.diagnose(&bound, params)
}

/// Evaluates with diagnostics on a fresh construction value.
fn diagnose<V: Variant>(geoms: &[ElementGeom<'static>; 2], params: &ConstructParams) -> Diagnosed {
    diagnose_on(&V::make(), geoms, params)
}

fn case_scale<V: Variant>(r: &[f64]) -> f64 {
    V::POSITIONS.iter().fold(1.0, |m, &i| m.max(r[i].abs()))
}

fn same_bits(a: &Diagnosed, b: &Diagnosed) -> bool {
    match (a, b) {
        (Ok((x, dx)), Ok((y, dy))) => {
            x.canonical_bytes() == y.canonical_bytes()
                && dx.signed_distance_m.to_bits() == dy.signed_distance_m.to_bits()
        }
        (Err(x), Err(y)) => x == y,
        _ => false,
    }
}

// ------------------------------------------------------------------ AC-1

/// Every case of a variant's file against its closed-form reference. Returns the kinds.
fn check_references<V: Variant>() -> Vec<Kind> {
    let params = params();
    let rows = parse_rows(V::REFS);
    assert_eq!(rows.len(), 1000, "{}", V::NAME);
    let mut kinds = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let ctx = format!("{} case {i}", V::NAME);
        let (want, want_s) = V::reference(r);
        let (elem, diag) = diagnose::<V>(&V::geoms(r), &params).unwrap_or_else(|e| panic!("{ctx}: {e}"));
        let scale = case_scale::<V>(r);
        assert_close(&ctx, &flat(&elem), &want, scale, REL_TOL, None);
        let e = (diag.signed_distance_m - want_s).abs();
        assert!(e <= REL_TOL * scale, "{ctx}: distance off by {e:e} (scale {scale:e})");
        kinds.push(want.kind);
    }
    kinds
}

#[test]
fn ac1_all_four_variants_match_1000_seeded_closed_form_cases_within_1e_12() {
    assert!(check_references::<ProjectPointPlane>().iter().all(|k| *k == Kind::Point));
    assert!(check_references::<ProjectPointLine>().iter().all(|k| *k == Kind::Point));
    assert!(check_references::<ProjectLinePlane>().iter().all(|k| *k == Kind::Line));
    // One circle case in four has planes parallel within the threshold (REQ-003).
    let kinds = check_references::<ProjectCirclePlane>();
    assert_eq!(kinds.iter().filter(|k| **k == Kind::Circle).count(), 250);
    assert_eq!(kinds.iter().filter(|k| **k == Kind::Ellipse).count(), 750);
}

/// REQ-001 without the oracle: the results satisfy the defining properties of an orthogonal
/// projection, and the reported distance is the length of the displacement.
#[test]
fn req1_results_are_orthogonal_projections_and_distances_are_displacements() {
    let params = params();
    let tol = |scale: f64| 64.0 * f64::EPSILON * scale;
    for (i, r) in parse_rows(POINT_PLANE_TSV).iter().enumerate() {
        let (elem, diag) = diagnose::<ProjectPointPlane>(&ProjectPointPlane::geoms(r), &params).unwrap();
        let (x, p0, n, c) = (v3(r, 0), v3(r, 3), unit3(v3(r, 6)), v3(&flat(&elem).v, 0));
        let scale = case_scale::<ProjectPointPlane>(r);
        assert!(dot3(sub3(c, p0), n).abs() <= tol(scale), "case {i}: foot not in the plane");
        assert!(len3(cross3(sub3(x, c), n)) <= tol(scale), "case {i}: displacement not along the normal");
        assert!((len3(sub3(x, c)) - diag.signed_distance_m.abs()).abs() <= tol(scale), "case {i}: distance");
        // Projecting the foot again leaves it where it is.
        let again = diagnose::<ProjectPointPlane>(&[point(c), plane(p0, v3(r, 6))], &params).unwrap();
        assert!(dist(&flat(&again.0).v, &c) <= tol(scale) && again.1.signed_distance_m.abs() <= tol(scale));
    }
    for (i, r) in parse_rows(POINT_LINE_TSV).iter().enumerate() {
        let (elem, diag) = diagnose::<ProjectPointLine>(&ProjectPointLine::geoms(r), &params).unwrap();
        let (x, p, u, c) = (v3(r, 0), v3(r, 3), unit3(v3(r, 6)), v3(&flat(&elem).v, 0));
        let scale = case_scale::<ProjectPointLine>(r);
        assert!(len3(cross3(sub3(c, p), u)) <= tol(scale), "case {i}: foot not on the line");
        assert!(dot3(sub3(x, c), u).abs() <= tol(scale), "case {i}: displacement not perpendicular");
        assert!(diag.signed_distance_m >= 0.0, "case {i}: negative distance to a line");
        assert!((len3(sub3(x, c)) - diag.signed_distance_m).abs() <= tol(scale), "case {i}: distance");
    }
    for (i, r) in parse_rows(LINE_PLANE_TSV).iter().enumerate() {
        let geoms = ProjectLinePlane::geoms(r);
        let (elem, diag) = diagnose::<ProjectLinePlane>(&geoms, &params).unwrap();
        let f = flat(&elem);
        let (p0, n) = (v3(r, 6), unit3(v3(r, 9)));
        let scale = case_scale::<ProjectLinePlane>(r);
        assert!(dot3(sub3(v3(&f.v, 0), p0), n).abs() <= tol(scale), "case {i}: line point not in the plane");
        // The direction is written so that rounding leaves no component along the normal.
        assert!(dot3(v3(&f.v, 3), n).abs() <= 4.0 * f64::EPSILON, "case {i}: direction not in the plane");
        // The line's point goes where the point variant puts it, bit for bit.
        let pp = diagnose::<ProjectPointPlane>(&[point(v3(r, 0)), geoms[1].clone()], &params).unwrap();
        assert_eq!(flat(&pp.0).v, f.v[0..3], "case {i}");
        assert_eq!(pp.1.signed_distance_m.to_bits(), diag.signed_distance_m.to_bits(), "case {i}");
    }
    for (i, r) in parse_rows(CIRCLE_PLANE_TSV).iter().enumerate() {
        let geoms = ProjectCirclePlane::geoms(r);
        let (elem, diag) = diagnose::<ProjectCirclePlane>(&geoms, &params).unwrap();
        let f = flat(&elem);
        let n = unit3(v3(r, 10));
        // The result lies in the target plane: its normal is the plane's.
        assert!(len3(cross3(v3(&f.v, 3), n)) <= 4.0 * f64::EPSILON, "case {i}: normal");
        if f.kind == Kind::Ellipse {
            // The major axis lies in both planes and keeps the radius.
            assert!(dot3(v3(&f.v, 6), n).abs() <= REL_TOL, "case {i}: major axis not in the target plane");
            assert!(dot3(v3(&f.v, 6), unit3(v3(r, 3))).abs() <= REL_TOL, "case {i}: major axis not in the circle");
            assert_eq!(f.v[9].to_bits(), r[6].to_bits(), "case {i}: major semi-axis is the radius");
        } else {
            assert_eq!(f.v[6].to_bits(), r[6].to_bits(), "case {i}: radius unchanged");
        }
        let pp = diagnose::<ProjectPointPlane>(&[point(v3(r, 0)), geoms[1].clone()], &params).unwrap();
        assert_eq!(flat(&pp.0).v, f.v[0..3], "case {i}");
        assert_eq!(pp.1.signed_distance_m.to_bits(), diag.signed_distance_m.to_bits(), "case {i}");
    }
}

// ------------------------------------------------------------------ AC-2

#[test]
fn ac2_10_mm_circle_tilted_60_degrees_projects_to_an_ellipse_of_10_mm_and_5_mm() {
    let params = ConstructParams::new(1e-8, 1e-6).unwrap();
    // Normal 60 degrees from the plane normal: (sin 60, 0, cos 60) = (sqrt(3) / 2, 0, 1 / 2).
    let tilted = [3.0_f64.sqrt() / 2.0, 0.0, 0.5];
    let g = [circle([0.02, -0.01, 0.03], tilted, 0.010), plane([0.0, 0.0, 0.0], [0.0, 0.0, 1.0])];
    let ev = run(&ProjectCirclePlane::make(), &g, &params).unwrap();
    let FittedFeature::Ellipse { c, n, d, a, b } = *ev.output().as_feature().unwrap() else {
        panic!("expected Ellipse")
    };
    assert_eq!(a, 0.010);
    assert!((b - 0.005).abs() <= REL_TOL * 0.005, "minor semi-axis {b:e}");
    assert_eq!(c, [0.02, -0.01, 0.0]);
    assert_eq!(n, [0.0, 0.0, 1.0]);
    // The major axis is the direction common to both planes.
    assert_eq!(d, [0.0, 1.0, 0.0]);
    let (_, diag) = diagnose::<ProjectCirclePlane>(&g, &params).unwrap();
    assert_eq!(diag.signed_distance_m, 0.03);

    // The same circle and plane with both supplied normals negated: the same element.
    let flipped = [circle([0.02, -0.01, 0.03], [-tilted[0], 0.0, -0.5], 0.010), plane([0.0; 3], [0.0, 0.0, -1.0])];
    assert_eq!(run(&ProjectCirclePlane::make(), &flipped, &params).unwrap().output(), ev.output());

    // Tilted by 60 degrees about another axis, on a plane away from the origin.
    let g = [circle([1.0, 2.0, 3.0], [0.0, 0.5, 3.0_f64.sqrt() / 2.0], 0.010), plane([5.0, 0.5, 0.0], [0.0, 1.0, 0.0])];
    let ev = run(&ProjectCirclePlane::make(), &g, &params).unwrap();
    let FittedFeature::Ellipse { c, n, d, a, b } = *ev.output().as_feature().unwrap() else {
        panic!("expected Ellipse")
    };
    assert_eq!((a, c, n, d), (0.010, [1.0, 0.5, 3.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    assert!((b - 0.005).abs() <= REL_TOL * 0.005, "minor semi-axis {b:e}");
}

// ------------------------------------------------------------------ AC-3 and REQ-002

#[test]
fn ac3_line_1e_10_rad_from_the_plane_normal_with_a_1e_8_threshold_projects_to_a_point() {
    let c = ProjectLinePlane::make();
    let params = ConstructParams::new(1e-8, 1e-6).unwrap();
    let target = plane([0.0, 0.0, 0.25], [0.0, 0.0, 1.0]);
    // (1e-10, 0, 1) is unit length in binary64 and 1e-10 rad from the normal (0, 0, 1).
    let g = [line([0.5, -0.5, 2.0], [1e-10, 0.0, 1.0]), target.clone()];
    let projects_to_point = ConstructError::Undefined { reason: UndefinedReason::ProjectsToPoint };
    assert_eq!(run(&c, &g, &params).unwrap_err(), projects_to_point);
    assert_eq!(UndefinedReason::ProjectsToPoint.as_str(), "projects_to_point");
    assert_eq!(projects_to_point.code(), "undefined");
    // No element and no diagnostics travel with the error.
    assert_eq!(diagnose::<ProjectLinePlane>(&g, &params).unwrap_err(), projects_to_point);

    // The same line is a valid projection once the threshold is below its angle.
    let ev = run(&c, &g, &ConstructParams::new(1e-11, 1e-6).unwrap()).unwrap();
    assert_eq!(*ev.output().as_feature().unwrap(), FittedFeature::Line3 { p: [0.5, -0.5, 0.25], d: [1.0, 0.0, 0.0] });

    // Exactly perpendicular: undefined whatever the threshold, zero included, and whatever
    // the sign or length of the supplied directions.
    for d in [[0.0, 0.0, 1.0], [0.0, 0.0, -4.0]] {
        for thr in [0.0, 1e-8, 1.0] {
            let g = [line([0.5, -0.5, 2.0], d), target.clone()];
            assert_eq!(run(&c, &g, &ConstructParams::new(thr, 1e-6).unwrap()).unwrap_err(), projects_to_point);
        }
    }
    // A zero threshold refuses the exact case only: 1e-200 rad from the normal is still a line
    // (the square of that tilt underflows, the tilt itself must not).
    let g = [line([0.0; 3], [1e-200, 0.0, 1.0]), target.clone()];
    let ev = run(&c, &g, &ConstructParams::new(0.0, 0.0).unwrap()).unwrap();
    assert_eq!(*ev.output().as_feature().unwrap(), FittedFeature::Line3 { p: [0.0, 0.0, 0.25], d: [1.0, 0.0, 0.0] });

    // The other extreme: a line parallel to the plane keeps its direction and moves by its
    // distance to the plane.
    let (elem, diag) =
        diagnose::<ProjectLinePlane>(&[line([1.0, 2.0, 3.0], [0.0, -3.0, 0.0]), target], &params).unwrap();
    assert_eq!(*elem.as_feature().unwrap(), FittedFeature::Line3 { p: [1.0, 2.0, 0.25], d: [0.0, 1.0, 0.0] });
    assert_eq!(diag.signed_distance_m, 2.75);
}

/// REQ-002 and REQ-003 at the threshold itself. `atan2(5e-9, 1)` is `5e-9` (below `2^-27`
/// the arctangent of `x` rounds to `x`), so these angles are exact.
#[test]
fn thresholds_are_inclusive_except_the_ill_conditioned_band() {
    let angle = 5e-9_f64;
    let below = f64::from_bits(angle.to_bits() - 1);
    let above = f64::from_bits(angle.to_bits() + 1);
    let p = |thr: f64| ConstructParams::new(thr, 1e-6).unwrap();
    let target = plane([0.0; 3], [0.0, 0.0, 1.0]);

    // line_plane: perpendicular "within" the threshold includes an angle equal to it.
    let g = [line([0.0; 3], [angle, 0.0, 1.0]), target.clone()];
    let c = ProjectLinePlane::make();
    assert_eq!(
        run(&c, &g, &p(angle)).unwrap_err(),
        ConstructError::Undefined { reason: UndefinedReason::ProjectsToPoint }
    );
    assert!(run(&c, &g, &p(below)).is_ok());

    // circle_plane: parallel "within" the threshold includes an angle equal to it.
    let g = [circle([0.0; 3], [angle, 0.0, 1.0], 0.01), target.clone()];
    let c = ProjectCirclePlane::make();
    assert_eq!(flat(run(&c, &g, &p(angle)).unwrap().output()).kind, Kind::Circle);
    assert_eq!(flat(run(&c, &g, &p(below)).unwrap().output()).kind, Kind::Ellipse);

    // circle_plane edge-on: the contract's condition test is strict, so an angle from edge-on
    // equal to the threshold passes and one unit in the last place below it does not.
    let g = [circle([0.0; 3], [1.0, 0.0, angle], 0.01), target];
    let FittedFeature::Ellipse { a, b, .. } = *run(&c, &g, &p(angle)).unwrap().output().as_feature().unwrap() else {
        panic!("expected Ellipse")
    };
    assert_eq!((a, b), (0.01, 0.01 * angle));
    let ConstructError::IllConditioned(cond) = run(&c, &g, &p(above)).unwrap_err() else {
        panic!("expected IllConditioned")
    };
    assert_eq!((cond.measure(), cond.value(), cond.threshold()), (Measure::Angle, angle, above));
}

// ------------------------------------------------------------------ REQ-003

#[test]
fn req3_circle_is_a_circle_when_parallel_an_ellipse_otherwise_and_ill_conditioned_edge_on() {
    let c = ProjectCirclePlane::make();
    let params = ConstructParams::new(1e-8, 1e-6).unwrap();
    let target = plane([0.0, 0.0, 1.0], [0.0, 0.0, -2.0]);
    let on = |n: [f64; 3]| [circle([0.3, 0.4, 5.0], n, 0.0125), target.clone()];

    // Parallel, exactly and within the threshold: a circle of the same radius in the target.
    for n in [[0.0, 0.0, 1.0], [0.0, 0.0, -3.0], [5e-9, 0.0, 1.0], [0.0, -5e-9, -1.0]] {
        let ev = run(&c, &on(n), &params).unwrap();
        assert_eq!(
            *ev.output().as_feature().unwrap(),
            FittedFeature::Circle3 { c: [0.3, 0.4, 1.0], n: [0.0, 0.0, 1.0], r: 0.0125 },
            "{n:?}"
        );
        // The centre is 4 m from the plane, on the side its normalised normal (0, 0, 1) points to.
        assert_eq!(diagnose::<ProjectCirclePlane>(&on(n), &params).unwrap().1.signed_distance_m, 4.0);
    }

    // Just outside the parallel band: an ellipse whose semi-axes differ by r (1 - cos).
    let ev = run(&c, &on([1e-7, 0.0, 1.0]), &params).unwrap();
    let FittedFeature::Ellipse { a, b, d, .. } = *ev.output().as_feature().unwrap() else { panic!("expected Ellipse") };
    assert_eq!((a, d), (0.0125, [0.0, 1.0, 0.0]));
    assert!(b <= a && a - b <= 1e-12 * a, "b = {b:e}");

    // Edge-on, exactly: ill-conditioned with a measured angle of zero.
    for n in [[1.0, 0.0, 0.0], [0.0, -2.0, 0.0], [3.0, 4.0, 0.0]] {
        let ConstructError::IllConditioned(cond) = run(&c, &on(n), &params).unwrap_err() else {
            panic!("expected IllConditioned for {n:?}")
        };
        assert_eq!((cond.measure(), cond.threshold()), (Measure::Angle, 1e-8));
        assert_eq!(cond.measure().as_str(), "angle");
        assert_eq!(cond.value().to_bits(), 0.0_f64.to_bits(), "{n:?}");
    }
    // Edge-on within the threshold: the measured angle is the one left before edge-on.
    let ConstructError::IllConditioned(cond) = run(&c, &on([1.0, 0.0, 1e-10]), &params).unwrap_err() else {
        panic!("expected IllConditioned")
    };
    assert_eq!((cond.measure(), cond.value(), cond.threshold()), (Measure::Angle, 1e-10, 1e-8));
    // Outside the edge-on band: a thin ellipse.
    let ev = run(&c, &on([1.0, 0.0, 1e-7]), &params).unwrap();
    let FittedFeature::Ellipse { a, b, d, .. } = *ev.output().as_feature().unwrap() else { panic!("expected Ellipse") };
    assert_eq!((a, d), (0.0125, [0.0, 1.0, 0.0]));
    assert!((b - 0.0125e-7).abs() <= 1e-12 * a, "b = {b:e}");

    // A zero threshold refuses nothing but the exact case, which has no ellipse at all.
    let zero = ConstructParams::new(0.0, 0.0).unwrap();
    assert_eq!(
        run(&c, &on([1.0, 0.0, 0.0]), &zero).unwrap_err(),
        ConstructError::Undefined { reason: UndefinedReason::ZeroLength }
    );
    assert_eq!(flat(run(&c, &on([1.0, 0.0, 1e-10]), &zero).unwrap().output()).kind, Kind::Ellipse);
    assert_eq!(flat(run(&c, &on([0.0, 0.0, 1.0]), &zero).unwrap().output()).kind, Kind::Circle);
    assert_eq!(flat(run(&c, &on([1e-10, 0.0, 1.0]), &zero).unwrap().output()).kind, Kind::Ellipse);

    // Above pi / 4 the two bands overlap; the parallel test comes first (module documentation).
    let wide = ConstructParams::new(1.0, 1e-6).unwrap();
    assert_eq!(flat(run(&c, &on([1.0, 0.0, 1.0]), &wide).unwrap().output()).kind, Kind::Circle);
    assert!(matches!(run(&c, &on([1.0, 0.0, 0.1]), &wide).unwrap_err(), ConstructError::IllConditioned(_)));
}

/// One line of `degenerate.tsv`.
struct Degenerate {
    variant: &'static str,
    group: &'static str,
    threshold: f64,
    inputs: Vec<f64>,
    outcome: &'static str,
    detail: Vec<&'static str>,
}

fn degenerate_cases() -> Vec<Degenerate> {
    data_lines(DEGENERATE_TSV)
        .map(|l| {
            let t: Vec<&'static str> = l.split('\t').collect();
            let n = if t[0] == "line_plane" { 12 } else { 13 };
            Degenerate {
                variant: t[0],
                group: t[1],
                threshold: t[2].parse().unwrap(),
                inputs: t[3..3 + n].iter().map(|x| x.parse().unwrap()).collect(),
                outcome: t[3 + n],
                detail: t[4 + n..].to_vec(),
            }
        })
        .collect()
}

/// REQ-002, REQ-003: seeded cases at random orientations on both sides of the threshold.
#[test]
fn req2_req3_seeded_cases_on_both_sides_of_the_angular_threshold() {
    let cases = degenerate_cases();
    assert_eq!(cases.len(), 275);
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let ctx = format!("degenerate line {i} ({} {})", case.variant, case.group);
        let params = ConstructParams::new(case.threshold, 1e-6).unwrap();
        let r = &case.inputs;
        let (got, scale) = if case.variant == "line_plane" {
            (diagnose::<ProjectLinePlane>(&ProjectLinePlane::geoms(r), &params), case_scale::<ProjectLinePlane>(r))
        } else {
            assert_eq!(case.variant, "circle_plane");
            (
                diagnose::<ProjectCirclePlane>(&ProjectCirclePlane::geoms(r), &params),
                case_scale::<ProjectCirclePlane>(r),
            )
        };
        match case.outcome {
            "undefined" => {
                assert_eq!(case.detail, ["projects_to_point"], "{ctx}");
                assert_eq!(
                    got.unwrap_err(),
                    ConstructError::Undefined { reason: UndefinedReason::ProjectsToPoint },
                    "{ctx}"
                );
            }
            "ill_conditioned" => {
                assert_eq!(case.detail[0], "angle", "{ctx}");
                let want: f64 = case.detail[1].parse().unwrap();
                let ConstructError::IllConditioned(cond) = got.unwrap_err() else {
                    panic!("{ctx}: not ill-conditioned")
                };
                assert_eq!(cond.measure(), Measure::Angle, "{ctx}");
                assert_eq!(cond.threshold().to_bits(), case.threshold.to_bits(), "{ctx}");
                assert!(cond.value() >= 0.0 && cond.value() < cond.threshold(), "{ctx}");
                assert!(
                    (cond.value() - want).abs() <= 16.0 * f64::EPSILON,
                    "{ctx}: angle {:e} vs {want:e}",
                    cond.value()
                );
            }
            kind => {
                let v: Vec<f64> = case.detail.iter().map(|x| x.parse().unwrap()).collect();
                let (want, tail) = match kind {
                    "line" => (Flat { kind: Kind::Line, v: v[0..6].to_vec() }, &v[6..]),
                    "ellipse" => (Flat { kind: Kind::Ellipse, v: v[0..11].to_vec() }, &v[11..]),
                    other => panic!("{ctx}: outcome {other}"),
                };
                let (want_s, tan) = (tail[0], tail[1]);
                let (elem, diag) = got.unwrap_or_else(|e| panic!("{ctx}: {e}"));
                // A computed direction is conditioned by 1 / tan near the parallel configuration.
                let dir_tol = REL_TOL + 16.0 * f64::EPSILON * (1.0 / tan).max(1.0);
                assert_close(&ctx, &flat(&elem), &want, scale, dir_tol, Some(REL_TOL));
                assert!((diag.signed_distance_m - want_s).abs() <= REL_TOL * scale, "{ctx}: distance");
            }
        }
        if !seen.contains(&(case.group, case.outcome)) {
            seen.push((case.group, case.outcome));
        }
    }
    assert_eq!(
        seen,
        [
            ("perpendicular_exact", "undefined"),
            ("perpendicular_ac3", "undefined"),
            ("perpendicular_within", "undefined"),
            ("perpendicular_outside", "line"),
            ("edge_on_exact", "ill_conditioned"),
            ("edge_on_within", "ill_conditioned"),
            ("edge_on_outside", "ellipse"),
            ("parallel_outside", "ellipse"),
        ]
    );
}

// ------------------------------------------------------------------ AC-4 and REQ-004

/// The recompute-equivalence harness on every case of a variant (each case's inputs replaced,
/// one at a time, by the next case's), every output bit against the committed pins, and the
/// digests of the canonical outputs before and after each replacement.
fn check_harness_and_pins<V: Variant>() {
    let params = params();
    assert_eq!(String::from_utf8(params.canonical_bytes()).unwrap(), pin("params_bytes"));
    assert_eq!(
        String::from_utf8(V::make().declare(&params).canonical_bytes()).unwrap(),
        pin(&format!("{}.decl", V::NAME))
    );

    let geoms: Vec<[ElementGeom<'static>; 2]> = parse_rows(V::REFS).iter().map(|r| V::geoms(r)).collect();
    let pins: Vec<&str> = data_lines(V::PINS).collect();
    let n = geoms.len();
    assert_eq!(n.to_string(), pin("cases"));
    assert_eq!(pins.len(), n);

    let mut streams: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut push = |k: usize, outcome: &Diagnosed| {
        match outcome {
            Ok((elem, _)) => streams[k].extend_from_slice(&elem.canonical_bytes()),
            Err(e) => streams[k].extend_from_slice(format!("error:{}", e.code()).as_bytes()),
        }
        streams[k].push(b'\n');
    };
    // One construction value serves every case, so state kept from any earlier evaluation
    // would show against the fresh values.
    let used = V::make();
    let used_decl = used.declare(&params);
    let on_used = |g: &[ElementGeom<'static>; 2]| Inputs::bind(&used_decl, g).and_then(|b| used.diagnose(&b, &params));
    for i in 0..n {
        let ctx = format!("{} case {i}", V::NAME);
        let (own, next) = (&geoms[i], &geoms[(i + 1) % n]);

        // REQ-004: repeat, replace-then-evaluate and return are bit-identical.
        let eval = harness::check(V::make, &params, own, next)
            .unwrap_or_else(|e| panic!("{ctx}: harness {e:?}"))
            .unwrap_or_else(|e| panic!("{ctx}: {e}"));

        // The same for the diagnostics, which the harness does not see.
        let first = on_used(own);
        assert!(same_bits(&first, &on_used(own)), "{ctx}: repeat differs");
        let replaced = [[next[0].clone(), own[1].clone()], [own[0].clone(), next[1].clone()]];
        for (k, mixed) in replaced.iter().enumerate() {
            let recomputed = on_used(mixed);
            assert!(same_bits(&recomputed, &diagnose::<V>(mixed, &params)), "{ctx}: replacing input {k} differs");
            push(k + 1, &recomputed);
        }
        assert!(same_bits(&first, &on_used(own)), "{ctx}: state leaked");

        // Every output bit against the pin computed without this crate.
        let (elem, diag) = first.unwrap_or_else(|e| panic!("{ctx}: {e}"));
        assert_eq!(elem.canonical_bytes(), eval.output().canonical_bytes(), "{ctx}: evaluate and diagnostics differ");
        assert_eq!(V::pin_tokens(&flat(&elem), diag.signed_distance_m).join("\t"), pins[i], "{ctx}: output bits");
        push(0, &Ok((elem, diag)));
    }
    for (k, key) in ["outputs", "replace_source", "replace_target"].into_iter().enumerate() {
        let key = format!("{}.{key}", V::NAME);
        assert_eq!(sha256_digest(&streams[k]).as_str(), pin(&key), "{key} on {}", std::env::consts::ARCH);
    }
}

#[test]
fn ac4_point_plane_harness_and_committed_pins() {
    check_harness_and_pins::<ProjectPointPlane>();
}

#[test]
fn ac4_point_line_harness_and_committed_pins() {
    check_harness_and_pins::<ProjectPointLine>();
}

#[test]
fn ac4_line_plane_harness_and_committed_pins() {
    check_harness_and_pins::<ProjectLinePlane>();
}

#[test]
fn ac4_circle_plane_harness_and_committed_pins() {
    check_harness_and_pins::<ProjectCirclePlane>();
}

/// REQ-004 for the error outcomes: the harness holds across the result kinds and the errors.
#[test]
fn ac4_harness_holds_when_a_replacement_changes_the_outcome() {
    let params = ConstructParams::new(1e-8, 1e-6).unwrap();
    let target = plane([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);

    // A valid line replaced by a perpendicular one, and a valid plane by one square to the line.
    let outcome = harness::check(
        ProjectLinePlane::make,
        &params,
        &[line([1.0, 2.0, 3.0], [1.0, 1.0, 1.0]), target.clone()],
        &[line([1.0, 2.0, 3.0], [0.0, 0.0, 1.0]), plane([0.0; 3], [1.0, 1.0, 1.0])],
    )
    .unwrap();
    assert_eq!(flat(outcome.unwrap().output()).kind, Kind::Line);
    // An undefined projection first, defined after either replacement.
    let outcome = harness::check(
        ProjectLinePlane::make,
        &params,
        &[line([1.0, 2.0, 3.0], [0.0, 0.0, 1.0]), target.clone()],
        &[line([1.0, 2.0, 3.0], [1.0, 0.0, 1.0]), plane([0.0; 3], [1.0, 0.0, 0.0])],
    )
    .unwrap();
    assert_eq!(outcome.unwrap_err(), ConstructError::Undefined { reason: UndefinedReason::ProjectsToPoint });

    // An ellipse; the circle replaced by an edge-on one, the plane by one parallel to the circle.
    let tilted = [0.6, 0.0, 0.8];
    let outcome = harness::check(
        ProjectCirclePlane::make,
        &params,
        &[circle([1.0, 2.0, 3.0], tilted, 0.25), target.clone()],
        &[circle([1.0, 2.0, 3.0], [1.0, 0.0, 0.0], 0.25), plane([0.0; 3], tilted)],
    )
    .unwrap();
    assert_eq!(flat(outcome.unwrap().output()).kind, Kind::Ellipse);
    // An ill-conditioned projection first, a circle and an ellipse after the replacements.
    let outcome = harness::check(
        ProjectCirclePlane::make,
        &params,
        &[circle([1.0, 2.0, 3.0], [1.0, 0.0, 0.0], 0.25), target],
        &[circle([1.0, 2.0, 3.0], [0.0, 0.0, 1.0], 0.25), plane([0.0; 3], tilted)],
    )
    .unwrap();
    assert!(matches!(outcome.unwrap_err(), ConstructError::IllConditioned(_)));
}

// ------------------------------------------------------------------ REQ-001: contract and inputs

#[test]
fn req1_variants_declare_their_algorithm_and_roles() {
    let params = params();
    let role_names = |c: &dyn Construction| -> Vec<&'static str> {
        c.declare(&params).inputs().iter().map(|r| r.role().as_str()).collect()
    };
    let algorithm = |c: &dyn Construction| c.declare(&params).algorithm().to_string();

    let c = ProjectPointPlane::make();
    assert_eq!(
        (algorithm(&c).as_str(), role_names(&c)),
        ("construct.project.point_plane@1.0.0", vec!["point", "plane"])
    );
    let c = ProjectPointLine::make();
    assert_eq!((algorithm(&c).as_str(), role_names(&c)), ("construct.project.point_line@1.0.0", vec!["point", "line"]));
    let c = ProjectLinePlane::make();
    assert_eq!((algorithm(&c).as_str(), role_names(&c)), ("construct.project.line_plane@1.0.0", vec!["line", "plane"]));
    let c = ProjectCirclePlane::make();
    assert_eq!(
        (algorithm(&c).as_str(), role_names(&c)),
        ("construct.project.circle_plane@1.0.0", vec!["circle", "plane"])
    );
    assert_eq!(
        [ALG_PROJECT_POINT_PLANE, ALG_PROJECT_POINT_LINE, ALG_PROJECT_LINE_PLANE, ALG_PROJECT_CIRCLE_PLANE],
        [
            "construct.project.point_plane@1.0.0",
            "construct.project.point_line@1.0.0",
            "construct.project.line_plane@1.0.0",
            "construct.project.circle_plane@1.0.0"
        ]
    );
    assert_eq!([ROLE_POINT, ROLE_LINE, ROLE_CIRCLE, ROLE_PLANE], ["point", "line", "circle", "plane"]);

    // The declaration lists the two elements in input order and follows the thresholds.
    let decl = c.declare(&params);
    assert_eq!(decl.inputs().iter().map(|r| r.id()).collect::<Vec<_>>(), [id1(), id2()]);
    assert_eq!(decl.edge_inputs(), [id1(), id2()]);
    assert_ne!(decl.canonical_bytes(), c.declare(&ConstructParams::new(2e-6, 1e-6).unwrap()).canonical_bytes());
    // The contract lets one element be declared under both roles; evaluation then refuses it
    // by kind (an element cannot be both a point and a line).
    let both = ProjectPointLine::new(id1(), id1()).unwrap();
    assert_eq!(both.declare(&params).edge_inputs(), [id1()]);
    assert_eq!(
        run(&both, &[point([0.0; 3]), point([0.0; 3])], &params).unwrap_err(),
        ConstructError::WrongInputKind {
            index: 1,
            expected: InputKind::Feature(Primitive::Line3),
            got: InputKind::Feature(Primitive::Point)
        }
    );
}

#[test]
fn point_projections_report_the_signed_distance_and_keep_points_on_the_target() {
    let params = ConstructParams::new(0.0, 0.0).unwrap();
    let target = plane([0.0, 0.0, 0.5], [0.0, 0.0, 2.0]);
    let pp = |x: [f64; 3], t: &ElementGeom<'static>| {
        let (elem, diag) = diagnose::<ProjectPointPlane>(&[point(x), t.clone()], &params).unwrap();
        (flat(&elem).v, diag.signed_distance_m)
    };
    // 3 mm above the plane z = 0.5, 2 mm below it.
    assert_eq!(pp([1.0, -2.0, 0.503], &target), (vec![1.0, -2.0, 0.5], 0.503 - 0.5));
    assert_eq!(pp([1.0, -2.0, 0.498], &target), (vec![1.0, -2.0, 0.5], 0.498 - 0.5));
    // The sign follows the normalised normal (0, 0, 1), not the supplied one.
    assert_eq!(pp([1.0, -2.0, 0.503], &plane([0.0, 0.0, 0.5], [0.0, 0.0, -1.0])), (vec![1.0, -2.0, 0.5], 0.503 - 0.5));
    // A point of the plane stays where it is, at distance +0.0.
    let (c, s) = pp([7.0, 8.0, 0.5], &target);
    assert_eq!((c, s.to_bits()), (vec![7.0, 8.0, 0.5], 0.0_f64.to_bits()));
    // A normal whose first non-zero component is negative is negated: the side is that of (1, 0, 0).
    assert_eq!(pp([3.0, 1.0, 1.0], &plane([1.0, 0.0, 0.0], [-1.0, 0.0, 0.0])), (vec![1.0, 1.0, 1.0], 2.0));

    let axis = line([1.0, 1.0, 0.0], [0.0, 0.0, -3.0]);
    let pl = |x: [f64; 3]| {
        let (elem, diag) = diagnose::<ProjectPointLine>(&[point(x), axis.clone()], &params).unwrap();
        (flat(&elem).v, diag.signed_distance_m)
    };
    // A 3-4-5 triangle on either side of the line: the distance to a line is never negative.
    assert_eq!(pl([4.0, 5.0, 7.0]), (vec![1.0, 1.0, 7.0], 5.0));
    assert_eq!(pl([-2.0, -3.0, -7.0]), (vec![1.0, 1.0, -7.0], 5.0));
    let (c, s) = pl([1.0, 1.0, 42.0]);
    assert_eq!((c, s.to_bits()), (vec![1.0, 1.0, 42.0], 0.0_f64.to_bits()));
    // A distance whose square is beyond the binary64 range is still a distance.
    assert_eq!(pl([1e300, 1.0, 5.0]), (vec![1.0, 1.0, 5.0], 1e300));
}

/// Negating a supplied direction or scaling it by a power of two changes no output bit.
#[test]
fn sign_and_power_of_two_length_of_supplied_directions_change_no_bit() {
    fn check<V: Variant>(directions: &[usize]) {
        let params = params();
        for (i, r) in parse_rows(V::REFS).iter().enumerate().step_by(7) {
            let base = diagnose::<V>(&V::geoms(r), &params);
            assert!(base.is_ok(), "{} case {i}", V::NAME);
            for &at in directions {
                for factor in [-1.0, 0.25, -8.0] {
                    let mut changed = r.clone();
                    for x in &mut changed[at..at + 3] {
                        *x *= factor;
                    }
                    let other = diagnose::<V>(&V::geoms(&changed), &params);
                    assert!(same_bits(&base, &other), "{} case {i}: direction at column {at} times {factor}", V::NAME);
                }
            }
        }
    }
    check::<ProjectPointPlane>(&[6]);
    check::<ProjectPointLine>(&[6]);
    check::<ProjectLinePlane>(&[3, 9]);
    check::<ProjectCirclePlane>(&[3, 10]);
}

#[test]
fn wrong_input_kinds_counts_and_non_finite_values_are_typed_errors() {
    let params = params();
    let a_point = point([1.0, 2.0, 3.0]);
    let a_line = line([0.0; 3], [0.0, 1.0, 0.0]);
    let a_plane = plane([0.0; 3], [0.0, 0.0, 1.0]);
    let a_circle = circle([0.0; 3], [0.0, 0.0, 1.0], 0.5);
    let a_sphere = ElementGeom::Feature(FittedFeature::Sphere { c: [0.0; 3], r: 0.5 });
    let a_line2 = ElementGeom::Feature(FittedFeature::Line2 { p: [0.0; 2], d: [1.0, 0.0] });
    let a_scalar = ElementGeom::Scalar(Scalar::new(0.25, QuantityKind::Length).unwrap());
    let wrong = |index: usize, expected: Primitive, got: InputKind| ConstructError::WrongInputKind {
        index,
        expected: InputKind::Feature(expected),
        got,
    };
    let feature = InputKind::Feature;

    let c = ProjectPointPlane::make();
    let err = |g: [&ElementGeom<'static>; 2]| run(&c, &[g[0].clone(), g[1].clone()], &params).unwrap_err();
    assert_eq!(err([&a_plane, &a_plane]), wrong(0, Primitive::Point, feature(Primitive::Plane)));
    assert_eq!(err([&a_sphere, &a_plane]), wrong(0, Primitive::Point, feature(Primitive::Sphere)));
    assert_eq!(err([&a_point, &a_line]), wrong(1, Primitive::Plane, feature(Primitive::Line3)));
    assert_eq!(err([&a_point, &a_scalar]), wrong(1, Primitive::Plane, InputKind::Scalar(QuantityKind::Length)));

    let c = ProjectPointLine::make();
    let err = |g: [&ElementGeom<'static>; 2]| run(&c, &[g[0].clone(), g[1].clone()], &params).unwrap_err();
    assert_eq!(err([&a_line, &a_line]), wrong(0, Primitive::Point, feature(Primitive::Line3)));
    assert_eq!(err([&a_point, &a_plane]), wrong(1, Primitive::Line3, feature(Primitive::Plane)));
    assert_eq!(err([&a_point, &a_line2]), wrong(1, Primitive::Line3, feature(Primitive::Line2)));

    let c = ProjectLinePlane::make();
    let err = |g: [&ElementGeom<'static>; 2]| run(&c, &[g[0].clone(), g[1].clone()], &params).unwrap_err();
    assert_eq!(err([&a_point, &a_plane]), wrong(0, Primitive::Line3, feature(Primitive::Point)));
    assert_eq!(err([&a_line2, &a_plane]), wrong(0, Primitive::Line3, feature(Primitive::Line2)));
    assert_eq!(err([&a_line, &a_circle]), wrong(1, Primitive::Plane, feature(Primitive::Circle3)));
    // The first wrong input is the one reported.
    assert_eq!(err([&a_plane, &a_line]), wrong(0, Primitive::Line3, feature(Primitive::Plane)));

    let c = ProjectCirclePlane::make();
    let err = |g: [&ElementGeom<'static>; 2]| run(&c, &[g[0].clone(), g[1].clone()], &params).unwrap_err();
    assert_eq!(err([&a_sphere, &a_plane]), wrong(0, Primitive::Circle3, feature(Primitive::Sphere)));
    assert_eq!(err([&a_circle, &a_circle]), wrong(1, Primitive::Plane, feature(Primitive::Circle3)));

    // Input count, checked before any input is read.
    assert_eq!(
        run(&c, std::slice::from_ref(&a_circle), &params).unwrap_err(),
        ConstructError::InputCount { expected: 2, got: 1 }
    );
    let three = [a_circle.clone(), a_plane.clone(), a_plane.clone()];
    assert_eq!(run(&c, &three, &params).unwrap_err(), ConstructError::InputCount { expected: 2, got: 3 });

    // A NaN, an infinity or a direction without length never reaches a projection.
    let c = ProjectLinePlane::make();
    for bad in [
        line([f64::NAN, 0.0, 0.0], [0.0, 1.0, 0.0]),
        line([0.0; 3], [0.0, f64::INFINITY, 0.0]),
        line([0.0; 3], [0.0; 3]),
    ] {
        assert_eq!(run(&c, &[bad, a_plane.clone()], &params).unwrap_err().code(), "invalid_feature");
    }
    assert_eq!(
        run(&c, &[a_line.clone(), plane([0.0; 3], [0.0; 3])], &params).unwrap_err(),
        ConstructError::InvalidFeature { index: Some(1), code: "invalid_direction" }
    );

    // Finite inputs whose difference overflows: a numeric error naming the variant, no element.
    let far = plane([-1e308, 0.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(
        run(&ProjectPointPlane::make(), &[point([1e308, 0.0, 0.0]), far.clone()], &params).unwrap_err(),
        ConstructError::Num(NumError::Infinite { op: "construct.project.point_plane", index: None })
    );
    assert_eq!(
        run(&ProjectLinePlane::make(), &[line([1e308, 0.0, 0.0], [0.0, 1.0, 0.0]), far.clone()], &params).unwrap_err(),
        ConstructError::Num(NumError::Infinite { op: "construct.project.line_plane", index: None })
    );
    assert_eq!(
        run(&ProjectCirclePlane::make(), &[circle([1e308, 0.0, 0.0], [1.0, 1.0, 0.0], 1.0), far], &params).unwrap_err(),
        ConstructError::Num(NumError::Infinite { op: "construct.project.circle_plane", index: None })
    );
    let far_line = line([-1e308, 0.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(
        run(&ProjectPointLine::make(), &[point([1e308, 0.0, 0.0]), far_line], &params).unwrap_err(),
        ConstructError::Num(NumError::Infinite { op: "construct.project.point_line", index: None })
    );

    // A point set is not a point.
    static XYZ: [f64; 3] = [1.0, 2.0, 3.0];
    let a_point_set = ElementGeom::Points(PointsView::new(&XYZ, None).unwrap());
    assert_eq!(
        run(&ProjectPointPlane::make(), &[a_point_set, a_plane], &params).unwrap_err(),
        wrong(0, Primitive::Point, InputKind::Points)
    );
}

/// What a sweep of extreme inputs met.
#[derive(Debug, Default, PartialEq, Eq)]
struct Met {
    elements: usize,
    undefined: usize,
    ill_conditioned: usize,
    numeric: usize,
    refused_input: usize,
}

/// Evaluates every case twice under every threshold and checks that the outcome is the same
/// both times and is either a valid element with a finite distance or one of the typed errors.
fn sweep<V: Variant>(cases: &[[ElementGeom<'static>; 2]]) -> Met {
    let mut met = Met::default();
    let c = V::make();
    for threshold in [0.0, 1e-8, 1.0] {
        let params = ConstructParams::new(threshold, 0.0).unwrap();
        let decl = c.declare(&params);
        let eval = |g: &[ElementGeom<'static>; 2]| Inputs::bind(&decl, g).and_then(|b| c.diagnose(&b, &params));
        for (i, g) in cases.iter().enumerate() {
            let ctx = format!("{} extreme case {i}, threshold {threshold}", V::NAME);
            let outcome = eval(g);
            assert!(same_bits(&outcome, &eval(g)), "{ctx}: repeat differs");
            match outcome {
                Ok((elem, diag)) => {
                    let f = flat(&elem);
                    assert!(f.v.iter().all(|x| x.is_finite()), "{ctx}: {f:?}");
                    assert!(diag.signed_distance_m.is_finite(), "{ctx}");
                    assert!(!diag.signed_distance_m.is_sign_negative() || diag.signed_distance_m < 0.0, "{ctx}: -0.0");
                    let unit = |at: usize| (len3(v3(&f.v, at)) - 1.0).abs() <= 4.0 * f64::EPSILON;
                    match f.kind {
                        Kind::Point => {}
                        Kind::Line => assert!(unit(3), "{ctx}: {f:?}"),
                        Kind::Circle => assert!(unit(3) && f.v[6] > 0.0, "{ctx}: {f:?}"),
                        Kind::Ellipse => {
                            assert!(unit(3) && unit(6) && f.v[9] >= f.v[10] && f.v[10] > 0.0, "{ctx}: {f:?}")
                        }
                    }
                    met.elements += 1;
                }
                Err(ConstructError::Undefined { .. }) => met.undefined += 1,
                Err(ConstructError::IllConditioned(cond)) => {
                    assert!(cond.value() >= 0.0 && cond.value() < cond.threshold(), "{ctx}");
                    met.ill_conditioned += 1;
                }
                Err(ConstructError::Num(_)) => met.numeric += 1,
                Err(ConstructError::InvalidFeature { index: Some(_), .. }) => met.refused_input += 1,
                Err(other) => panic!("{ctx}: {other:?}"),
            }
        }
    }
    met
}

/// All input is hostile: coordinates, directions and radii at the ends of the binary64 range
/// give a valid element or a typed error, never a panic, a NaN or an invalid element.
#[test]
fn extreme_inputs_give_a_valid_element_or_a_typed_error() {
    let (big, tiny, sub) = (f64::MAX, f64::MIN_POSITIVE, 5e-324);
    let points: [V3; 7] = [
        [0.0; 3],
        [1.0, -2.0, 3.0],
        [big, big, big],
        [-big, 0.0, big],
        [sub, -sub, 0.0],
        [1e300, -1e300, 1e-300],
        [tiny, tiny, -tiny],
    ];
    // The last two are not directions: one overflows its own length, one has none.
    let directions: [V3; 9] = [
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 1.0],
        [1.0, 1e-17, 0.0],
        [-1e-200, 1e-200, 0.0],
        [1e300, -1e300, 1e300],
        [tiny, 0.0, 0.0],
        [big, big, big],
        [sub, 0.0, 0.0],
    ];
    let radii = [sub, 1e-300, 0.5, 1e300, big];

    let mut planes = Vec::new();
    let mut lines = Vec::new();
    for p in points {
        for d in directions {
            planes.push(plane(p, d));
            lines.push(line(p, d));
        }
    }
    let pairs = |sources: &[ElementGeom<'static>], targets: &[ElementGeom<'static>]| {
        let mut out = Vec::new();
        for s in sources {
            for t in targets {
                out.push([s.clone(), t.clone()]);
            }
        }
        out
    };
    let point_elems: Vec<_> = points.iter().map(|p| point(*p)).collect();
    let mut circles = Vec::new();
    for (k, p) in points.iter().enumerate() {
        for (j, d) in directions.iter().enumerate() {
            circles.push(circle(*p, *d, radii[(k + j) % radii.len()]));
        }
    }

    let met = sweep::<ProjectPointPlane>(&pairs(&point_elems, &planes));
    assert_eq!((met.undefined, met.ill_conditioned), (0, 0), "{met:?}");
    assert!(met.elements > 0 && met.numeric > 0 && met.refused_input > 0, "{met:?}");
    let met = sweep::<ProjectPointLine>(&pairs(&point_elems, &lines));
    assert_eq!((met.undefined, met.ill_conditioned), (0, 0), "{met:?}");
    assert!(met.elements > 0 && met.numeric > 0 && met.refused_input > 0, "{met:?}");
    let met = sweep::<ProjectLinePlane>(&pairs(&lines, &planes));
    assert_eq!(met.ill_conditioned, 0, "{met:?}");
    assert!(met.elements > 0 && met.undefined > 0 && met.numeric > 0 && met.refused_input > 0, "{met:?}");
    let met = sweep::<ProjectCirclePlane>(&pairs(&circles, &planes));
    assert!(
        met.elements > 0 && met.undefined > 0 && met.ill_conditioned > 0 && met.numeric > 0 && met.refused_input > 0,
        "{met:?}"
    );

    // A tilt of the smallest subnormal is not zero, yet the direction it leaves in the plane
    // is too short to normalise: refused by name under a zero threshold, never a wrong element.
    let zero = ConstructParams::new(0.0, 0.0).unwrap();
    let target = plane([0.0; 3], [1.0, 0.0, 0.0]);
    assert_eq!(
        run(&ProjectLinePlane::make(), &[line([0.0; 3], [1.0, sub, 0.0]), target.clone()], &zero).unwrap_err(),
        ConstructError::Undefined { reason: UndefinedReason::ProjectsToPoint }
    );
    assert_eq!(
        run(&ProjectCirclePlane::make(), &[circle([0.0; 3], [1.0, sub, 0.0], 1.0), target], &zero).unwrap_err(),
        ConstructError::Undefined { reason: UndefinedReason::ZeroLength }
    );
}

/// A projection's output is an input to the next construction: projecting a projected line's
/// point onto that line leaves it in place.
#[test]
fn outputs_feed_further_constructions() {
    let params = params();
    let g = [line([1.0, 2.0, 3.0], [1.0, 2.0, 2.0]), plane([0.0, 0.0, 1.0], [0.0, 0.0, 1.0])];
    let projected = run(&ProjectLinePlane::make(), &g, &params).unwrap();
    let FittedFeature::Line3 { p, d } = *projected.output().as_feature().unwrap() else { panic!("expected Line3") };
    assert_eq!(p, [1.0, 2.0, 1.0]);
    assert!(dist(&d, &[1.0 / 5.0_f64.sqrt(), 2.0 / 5.0_f64.sqrt(), 0.0]) <= 4.0 * f64::EPSILON);
    let (elem, diag) =
        diagnose::<ProjectPointLine>(&[point([3.0, 6.0, 1.0]), projected.output().to_geom()], &params).unwrap();
    assert!(dist(&flat(&elem).v, &[3.0, 6.0, 1.0]) <= 1e-14);
    assert!(diag.signed_distance_m <= 1e-14);
}
