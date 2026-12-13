//! Acceptance tests AC-1..AC-4 for `KRN.CONS.OPS.INTQUAD` (`fid_construct::ops_intquad`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, run, ConstructError, ConstructParams, Construction, ElementGeom, ElementId, Inputs, Measure, QuantityKind,
    UndefinedReason,
};
use fid_construct::ops_intquad::{
    Branch, IntersectCircleCircle, IntersectLineCone, IntersectLineCylinder, IntersectLineSphere, IntersectPlaneCone,
    IntersectPlaneCylinder, IntersectPlaneSphere, IntersectSphereSphere, PARAM_BRANCH,
};
use fid_fit::contract::FittedFeature;

const LINE_SPHERE_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/line_sphere.tsv");
const LINE_CYLINDER_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/line_cylinder.tsv");
const LINE_CONE_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/line_cone.tsv");
const LINE_CONE_EDGE_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/line_cone_edge.tsv");
const PLANE_SPHERE_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/plane_sphere.tsv");
const PLANE_CYLINDER_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/plane_cylinder.tsv");
const PLANE_CONE_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/plane_cone.tsv");
const PLANE_CONE_SMALL_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/plane_cone_small.tsv");
const CIRCLE_CIRCLE_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/circle_circle.tsv");
const SPHERE_SPHERE_TSV: &str = include_str!("../../../fixtures/cons/intquad-v1/sphere_sphere.tsv");

fn id(n: u8) -> ElementId {
    ElementId::parse(&format!("00000000-0000-7000-8000-0000000000{n:02}")).unwrap()
}

fn parse_rows(tsv: &str) -> Vec<Vec<f64>> {
    tsv.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').map(|t| t.parse::<f64>().unwrap()).collect())
        .collect()
}

fn v3(r: &[f64], i: usize) -> [f64; 3] {
    [r[i], r[i + 1], r[i + 2]]
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn scale3(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1.0)
}

fn params_br(b: Branch) -> ConstructParams {
    ConstructParams::new(1e-8, 1e-8).unwrap().with(PARAM_BRANCH, QuantityKind::Count, b.as_param()).unwrap()
}

#[test]
fn ac1_all_eight_variants_match_500_seeded_cases_within_1e_12() {
    let p_none = ConstructParams::new(1e-8, 1e-8).unwrap();
    let p1 = params_br(Branch::First);
    let p2 = params_br(Branch::Second);

    // 1. line_sphere
    let ls = IntersectLineSphere::new(id(1), id(2)).unwrap();
    let rows = parse_rows(LINE_SPHERE_TSV);
    assert_eq!(rows.len(), 500);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Sphere { c: v3(r, 6), r: r[9] }),
        ];
        let FittedFeature::Point { c: c1 } = *run(&ls, &g, &p1).unwrap().output().as_feature().unwrap() else {
            panic!()
        };
        let FittedFeature::Point { c: c2 } = *run(&ls, &g, &p2).unwrap().output().as_feature().unwrap() else {
            panic!()
        };
        assert!(dist3(c1, v3(r, 10)) <= 1e-12 * scale3(v3(r, 10)), "line_sphere b1 {i}");
        assert!(dist3(c2, v3(r, 13)) <= 1e-12 * scale3(v3(r, 13)), "line_sphere b2 {i}");
    }

    // 2. line_cylinder
    let lcyl = IntersectLineCylinder::new(id(1), id(2)).unwrap();
    let rows = parse_rows(LINE_CYLINDER_TSV);
    assert_eq!(rows.len(), 500);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Cylinder { p: v3(r, 6), d: v3(r, 9), r: r[12] }),
        ];
        let FittedFeature::Point { c: c1 } = *run(&lcyl, &g, &p1).unwrap().output().as_feature().unwrap() else {
            panic!()
        };
        let FittedFeature::Point { c: c2 } = *run(&lcyl, &g, &p2).unwrap().output().as_feature().unwrap() else {
            panic!()
        };
        assert!(dist3(c1, v3(r, 13)) <= 1e-12 * scale3(v3(r, 13)), "line_cyl b1 {i}");
        assert!(dist3(c2, v3(r, 16)) <= 1e-12 * scale3(v3(r, 16)), "line_cyl b2 {i}");
    }

    // 3. line_cone
    let lcon = IntersectLineCone::new(id(1), id(2)).unwrap();
    let rows = parse_rows(LINE_CONE_TSV);
    assert_eq!(rows.len(), 500);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Cone { apex: v3(r, 6), d: v3(r, 9), half_angle: r[12] }),
        ];
        let FittedFeature::Point { c: c1 } = *run(&lcon, &g, &p1).unwrap().output().as_feature().unwrap() else {
            panic!()
        };
        let FittedFeature::Point { c: c2 } = *run(&lcon, &g, &p2).unwrap().output().as_feature().unwrap() else {
            panic!()
        };
        assert!(dist3(c1, v3(r, 13)) <= 1e-12 * scale3(v3(r, 13)), "line_cone b1 {i}");
        assert!(dist3(c2, v3(r, 16)) <= 1e-12 * scale3(v3(r, 16)), "line_cone b2 {i}");
    }

    // 4. plane_sphere
    let ps = IntersectPlaneSphere::new(id(1), id(2)).unwrap();
    let rows = parse_rows(PLANE_SPHERE_TSV);
    assert_eq!(rows.len(), 500);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Sphere { c: v3(r, 6), r: r[9] }),
        ];
        let FittedFeature::Circle3 { c, n, r: cr } = *run(&ps, &g, &p_none).unwrap().output().as_feature().unwrap()
        else {
            panic!()
        };
        assert!(dist3(c, v3(r, 10)) <= 1e-12 * scale3(v3(r, 10)), "plane_sphere c {i}");
        assert!(dist3(n, v3(r, 13)) <= 1e-12, "plane_sphere n {i}");
        assert!((cr - r[16]).abs() <= 1e-12 * r[16].max(1.0), "plane_sphere r {i}");
    }

    // 5. plane_cylinder
    let pcyl = IntersectPlaneCylinder::new(id(1), id(2)).unwrap();
    let rows = parse_rows(PLANE_CYLINDER_TSV);
    assert_eq!(rows.len(), 500);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Cylinder { p: v3(r, 6), d: v3(r, 9), r: r[12] }),
        ];
        let FittedFeature::Ellipse { c, d, a, b, .. } =
            *run(&pcyl, &g, &p_none).unwrap().output().as_feature().unwrap()
        else {
            panic!()
        };
        assert!(dist3(c, v3(r, 13)) <= 1e-12 * scale3(v3(r, 13)), "plane_cyl c {i}");
        assert!(dist3(d, v3(r, 16)) <= 1e-12, "plane_cyl d {i}");
        assert!((a - r[19]).abs() <= 1e-12 * r[19].max(1.0), "plane_cyl a {i}");
        assert!((b - r[20]).abs() <= 1e-12 * r[20].max(1.0), "plane_cyl b {i}");
    }

    // 6. plane_cone
    let pcon = IntersectPlaneCone::new(id(1), id(2)).unwrap();
    let rows = parse_rows(PLANE_CONE_TSV);
    assert_eq!(rows.len(), 500);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Cone { apex: v3(r, 6), d: v3(r, 9), half_angle: r[12] }),
        ];
        let FittedFeature::Ellipse { c, d, a, b, .. } =
            *run(&pcon, &g, &p_none).unwrap().output().as_feature().unwrap()
        else {
            panic!()
        };
        assert!(dist3(c, v3(r, 13)) <= 1e-12 * scale3(v3(r, 13)), "plane_cone c {i}");
        assert!(dist3(d, v3(r, 16)) <= 1e-12, "plane_cone d {i}");
        assert!((a - r[19]).abs() <= 1e-12 * r[19].max(1.0), "plane_cone a {i}");
        assert!((b - r[20]).abs() <= 1e-12 * r[20].max(1.0), "plane_cone b {i}");
    }

    // 7. circle_circle
    let cc = IntersectCircleCircle::new(id(1), id(2)).unwrap();
    let rows = parse_rows(CIRCLE_CIRCLE_TSV);
    assert_eq!(rows.len(), 500);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] }),
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 7), n: v3(r, 3), r: r[10] }),
        ];
        let FittedFeature::Point { c: c1 } = *run(&cc, &g, &p1).unwrap().output().as_feature().unwrap() else {
            panic!()
        };
        let FittedFeature::Point { c: c2 } = *run(&cc, &g, &p2).unwrap().output().as_feature().unwrap() else {
            panic!()
        };
        assert!(dist3(c1, v3(r, 11)) <= 1e-12 * scale3(v3(r, 11)), "circle_circle b1 {i}");
        assert!(dist3(c2, v3(r, 14)) <= 1e-12 * scale3(v3(r, 14)), "circle_circle b2 {i}");
    }

    // 8. sphere_sphere
    let ss = IntersectSphereSphere::new(id(1), id(2)).unwrap();
    let rows = parse_rows(SPHERE_SPHERE_TSV);
    assert_eq!(rows.len(), 500);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Sphere { c: v3(r, 0), r: r[3] }),
            ElementGeom::Feature(FittedFeature::Sphere { c: v3(r, 4), r: r[7] }),
        ];
        let FittedFeature::Circle3 { c, n, r: cr } = *run(&ss, &g, &p_none).unwrap().output().as_feature().unwrap()
        else {
            panic!()
        };
        assert!(dist3(c, v3(r, 8)) <= 1e-12 * scale3(v3(r, 8)), "sphere_sphere c {i}");
        assert!(dist3(n, v3(r, 11)) <= 1e-12, "sphere_sphere n {i}");
        assert!((cr - r[14]).abs() <= 1e-12 * r[14].max(1.0), "sphere_sphere r {i}");
    }
}

#[test]
fn ac2_ac3_oblique_plane_cylinder_tangency_miss_and_conic_not_supported() {
    // AC-2: Plane at 30 deg to cylinder axis (normal at 60 deg to axis) -> ellipse a = r / cos(60 deg), b = r.
    let pcyl = IntersectPlaneCylinder::new(id(1), id(2)).unwrap();
    let phi = core::f64::consts::FRAC_PI_3;
    let r = 0.015_f64;
    let g_cyl = [
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, phi.sin(), phi.cos()] }),
        ElementGeom::Feature(FittedFeature::Cylinder { p: [0.0, 0.0, 0.0], d: [0.0, 0.0, 1.0], r }),
    ];
    let p_none = ConstructParams::new(1e-8, 1e-8).unwrap();
    let FittedFeature::Ellipse { a, b, .. } = *run(&pcyl, &g_cyl, &p_none).unwrap().output().as_feature().unwrap()
    else {
        panic!()
    };
    assert!((a - r / phi.cos()).abs() <= 1e-12 * a);
    assert!((b - r).abs() <= 1e-12 * b);

    // AC-3: Line 1e-12 m from tangent to sphere with 1e-9 m threshold -> IllConditioned(Distance).
    let ls = IntersectLineSphere::new(id(1), id(2)).unwrap();
    let p_tang = ConstructParams::new(1e-8, 1e-9)
        .unwrap()
        .with(PARAM_BRANCH, QuantityKind::Count, Branch::First.as_param())
        .unwrap();
    let g_tang = [
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 1.0 - 1e-12, 0.0], d: [1.0, 0.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Sphere { c: [0.0, 0.0, 0.0], r: 1.0 }),
    ];
    let err_t = run(&ls, &g_tang, &p_tang).unwrap_err();
    assert!(matches!(err_t, ConstructError::IllConditioned(cond) if cond.measure() == Measure::Distance));

    // AC-3: Line 1 mm outside sphere -> Undefined{NoIntersection} with gap 0.001 m.
    let g_miss = [
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 1.001, 0.0], d: [1.0, 0.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Sphere { c: [0.0, 0.0, 0.0], r: 1.0 }),
    ];
    let decl = ls.declare(&p_tang);
    let inp = Inputs::bind(&decl, &g_miss).unwrap();
    let err_m = ls.evaluate_with_diagnostics(&inp, &p_tang).unwrap_err();
    assert_eq!(err_m.error, ConstructError::Undefined { reason: UndefinedReason::NoIntersection });
    assert!((err_m.gap.unwrap() - 0.001).abs() <= 1e-15);

    // REQ-004: Hyperbolic plane-cone section -> Undefined{NotSupported}.
    let pcon = IntersectPlaneCone::new(id(1), id(2)).unwrap();
    let g_hyp = [
        ElementGeom::Feature(FittedFeature::Plane { p: [0.5, 0.0, 1.0], n: [1.0, 0.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Cone { apex: [0.0, 0.0, 0.0], d: [0.0, 0.0, 1.0], half_angle: 0.4 }),
    ];
    let err_h = run(&pcon, &g_hyp, &p_none).unwrap_err();
    assert_eq!(err_h, ConstructError::Undefined { reason: UndefinedReason::NotSupported });
}

fn line(p: [f64; 3], d: [f64; 3]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Line3 { p, d })
}

fn plane(p: [f64; 3], n: [f64; 3]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Plane { p, n })
}

fn cone(apex: [f64; 3], d: [f64; 3], half_angle: f64) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Cone { apex, d, half_angle })
}

fn cylinder(p: [f64; 3], d: [f64; 3], r: f64) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Cylinder { p, d, r })
}

fn circle(c: [f64; 3], n: [f64; 3], r: f64) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Circle3 { c, n, r })
}

fn sphere(c: [f64; 3], r: f64) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Sphere { c, r })
}

const NO_HIT: ConstructError = ConstructError::Undefined { reason: UndefinedReason::NoIntersection };

/// `Ok((point, margin))` or `Err((error, gap))` of a line-cone intersection.
type ConeResult = Result<([f64; 3], Option<f64>), (ConstructError, Option<f64>)>;

fn line_cone(g: &[ElementGeom<'static>; 2], params: &ConstructParams) -> ConeResult {
    let lc = IntersectLineCone::new(id(1), id(2)).unwrap();
    let decl = lc.declare(params);
    let inp = Inputs::bind(&decl, g).unwrap();
    match lc.evaluate_with_diagnostics(&inp, params) {
        Ok((el, out)) => {
            let FittedFeature::Point { c } = *el.as_feature().unwrap() else { panic!() };
            Ok((c, out.tangency_margin))
        }
        Err(e) => Err((e.error, e.gap)),
    }
}

/// Steep lines, the mirror nappe, misses and far anchors, against references found by bisection on
/// the signed distance to the single-nappe cone (not the quadratic the code solves).
#[test]
fn line_cone_edge_cases_hit_only_the_real_nappe_and_report_true_distances() {
    let rows = parse_rows(LINE_CONE_EDGE_TSV);
    assert_eq!(rows.len(), 600);
    let (p1, p2) = (params_br(Branch::First), params_br(Branch::Second));
    for (i, r) in rows.iter().enumerate() {
        let g = [line(v3(r, 0), v3(r, 3)), cone(v3(r, 6), v3(r, 9), r[12])];
        let (kind, value) = (r[13], r[14]);
        let (a, b) = (line_cone(&g, &p1), line_cone(&g, &p2));
        // What a few roundings of the inputs cause: the anchor's distance times epsilon, over the
        // angle between the line and the cone's generators.
        let (u, w) = (v3(r, 3), v3(r, 9));
        let cos = (u[0] * w[0] + u[1] * w[1] + u[2] * w[2]).abs();
        let tol = 4.0 * f64::EPSILON * (4.0 + dist3(v3(r, 0), v3(r, 6))) / (cos.min(1.0).acos() - r[12]).abs();
        if kind == 0.0 {
            for x in [a, b] {
                let (e, gap) = x.unwrap_err();
                assert_eq!(e, NO_HIT, "case {i}");
                assert!((gap.unwrap() - value).abs() <= tol, "case {i}: gap {gap:?} expected {value}");
            }
        } else if kind == 1.0 {
            let (c, margin) = a.unwrap();
            assert!(dist3(c, v3(r, 15)) <= tol, "case {i}: {}", dist3(c, v3(r, 15)));
            assert_eq!(margin, None);
            assert_eq!(b.unwrap_err(), (NO_HIT, None), "case {i}: a steep line has one intersection");
        } else {
            for (x, at) in [(a, 15), (b, 18)] {
                let (c, margin) = x.unwrap();
                assert!((margin.unwrap() - value).abs() <= tol, "case {i}: margin {margin:?} expected {value}");
                // Near tangency the points move by the depth error times half-chord / depth.
                let half = 0.5 * dist3(v3(r, 15), v3(r, 18));
                let tol = tol * (1.0 + 0.5 * half / value);
                assert!(dist3(c, v3(r, at)) <= tol, "case {i}: {} > {tol}", dist3(c, v3(r, at)));
            }
        }
    }
}

#[test]
fn line_cone_regressions_from_review() {
    let (p1, p2) = (params_br(Branch::First), params_br(Branch::Second));
    let o = [0.0; 3];
    let z = [0.0, 0.0, 1.0];
    let a45 = core::f64::consts::FRAC_PI_4;

    // A line along the axis direction meets the real nappe once, in either direction.
    for d in [z, [0.0, 0.0, -1.0]] {
        let g = [line([0.5, 0.0, 0.0], d), cone(o, z, a45)];
        assert!(dist3(line_cone(&g, &p1).unwrap().0, [0.5, 0.0, 0.5]) <= 1e-15);
        assert_eq!(line_cone(&g, &p2).unwrap_err(), (NO_HIT, None));
    }
    // A line through the mirror nappe only. The nearest point of the cone is its apex.
    let g = [line([0.0, 0.2, -1.0], [1.0, 0.0, 0.0]), cone(o, z, a45)];
    for p in [&p1, &p2] {
        let (e, gap) = line_cone(&g, p).unwrap_err();
        assert_eq!(e, NO_HIT);
        assert!((gap.unwrap() - 1.04_f64.sqrt()).abs() <= 1e-15);
    }
    // Through the apex, steep: the apex itself.
    let g = [line([0.1, 0.0, 1.0], [0.1, 0.0, 1.0]), cone(o, z, a45)];
    assert!(dist3(line_cone(&g, &p1).unwrap().0, o) <= 1e-15);
    // Tilted misses: the gap is the distance to the cone, not the value at the quadratic's vertex.
    let g = [line([0.0, 1.0, 0.2], [1.0, 0.0, 0.9]), cone(o, z, 0.7)];
    assert!((line_cone(&g, &p1).unwrap_err().1.unwrap() - 0.3700).abs() <= 1e-4);
    // 1e-12 m inside tangency with a 1e-9 m threshold (AC-3): the margin is the depth, as for a
    // sphere or cylinder, and not the half chord (1.4e-6 m here).
    let t = ConstructParams::new(1e-8, 1e-9)
        .unwrap()
        .with(PARAM_BRANCH, QuantityKind::Count, Branch::First.as_param())
        .unwrap();
    let g = [line([0.0, 1.0 - 1e-12, 1.0], [1.0, 0.0, 0.0]), cone(o, z, a45)];
    let (ConstructError::IllConditioned(c), _) = line_cone(&g, &t).unwrap_err() else { panic!() };
    assert_eq!(c.measure(), Measure::Distance);
    assert!((c.value() - 1e-12 * a45.cos()).abs() <= 1e-15);
    // Parallel to a generator within the angular threshold.
    let g = [line([0.5, 0.0, 0.0], [1.0, 0.0, 1.0 + 1e-9]), cone(o, z, a45)];
    let (ConstructError::IllConditioned(c), _) = line_cone(&g, &p1).unwrap_err() else { panic!() };
    assert_eq!(c.measure(), Measure::Angle);
}

#[test]
fn branch_order_does_not_jump_when_the_line_of_centres_crosses_an_axis() {
    let cc = IntersectCircleCircle::new(id(1), id(2)).unwrap();
    let p1 = params_br(Branch::First);
    let z = [0.0, 0.0, 1.0];
    let at = |dy: f64| {
        let g = [circle([0.0; 3], z, 1.0), circle([1.0, dy, 0.0], z, 1.0)];
        let FittedFeature::Point { c } = *run(&cc, &g, &p1).unwrap().output().as_feature().unwrap() else { panic!() };
        c
    };
    // `first` is on the side -(n x (c2 - c1)), here -y.
    assert!(dist3(at(1e-12), [0.5, -(0.75_f64.sqrt()), 0.0]) <= 2e-12);
    assert!(dist3(at(1e-12), at(-1e-12)) <= 4e-12);
}

/// Slender cones: the relative error stays within what one rounding of the directions causes,
/// `eps / (beta - alpha)` with `beta` the angle between the plane and the axis.
#[test]
fn plane_sections_of_slender_cones_keep_their_accuracy() {
    let pcon = IntersectPlaneCone::new(id(1), id(2)).unwrap();
    let p = ConstructParams::new(1e-8, 1e-8).unwrap();
    let rows = parse_rows(PLANE_CONE_SMALL_TSV);
    assert_eq!(rows.len(), 400);
    for (i, r) in rows.iter().enumerate() {
        let ev = run(&pcon, &[plane(v3(r, 0), v3(r, 3)), cone(v3(r, 6), v3(r, 9), r[12])], &p).unwrap();
        let FittedFeature::Ellipse { c, d, a, b, .. } = *ev.output().as_feature().unwrap() else { panic!() };
        let (n, u) = (v3(r, 3), v3(r, 9));
        let beta = (n[0] * u[0] + n[1] * u[1] + n[2] * u[2]).abs().asin();
        let tol = 16.0 * f64::EPSILON / (beta - r[12]);
        assert!((a / r[19] - 1.0).abs() <= tol, "a {i}, half-angle {:e}: {:e} > {tol:e}", r[12], a / r[19] - 1.0);
        assert!((b / r[20] - 1.0).abs() <= tol, "b {i}: {:e} > {tol:e}", b / r[20] - 1.0);
        assert!(dist3(c, v3(r, 13)) <= tol * r[19], "centre {i}");
        assert!(dist3(d, v3(r, 16)) <= 1e-12, "axis {i}");
    }
}

/// A line keeps its branches whichever sign its direction is given with.
#[test]
fn line_branches_follow_the_stored_direction() {
    let p1 = params_br(Branch::First);
    let d = [0.6, 0.0, 0.8];
    let back = [-0.6, 0.0, -0.8];
    let first = |c: &dyn Construction, other: ElementGeom<'static>, d: [f64; 3]| {
        let ev = run(c, &[line([0.1, 0.2, 2.0], d), other], &p1).unwrap();
        ev.output().digest()
    };
    let ls = IntersectLineSphere::new(id(1), id(2)).unwrap();
    let ball = sphere([0.1, 0.0, 2.0], 1.0);
    assert_eq!(first(&ls, ball.clone(), d), first(&ls, ball, back));
    let lcy = IntersectLineCylinder::new(id(1), id(2)).unwrap();
    let bar = cylinder([0.0; 3], [0.0, 0.0, 1.0], 1.0);
    assert_eq!(first(&lcy, bar.clone(), d), first(&lcy, bar, back));
    let lco = IntersectLineCone::new(id(1), id(2)).unwrap();
    let tip = cone([0.0; 3], [0.0, 0.0, 1.0], 1.0);
    assert_eq!(first(&lco, tip.clone(), d), first(&lco, tip, back));
}

#[test]
fn results_just_above_the_angular_threshold_are_valid_features() {
    // Rounding must not give an ellipse with b > a, which the output check refuses.
    let p = ConstructParams::new(1e-8, 1e-8).unwrap();
    let pcyl = IntersectPlaneCylinder::new(id(1), id(2)).unwrap();
    let pcon = IntersectPlaneCone::new(id(1), id(2)).unwrap();
    for i in 0..400_u32 {
        let k = f64::from(i);
        let base = [0.3 + 0.001 * k, 0.2 - 0.0007 * k, 0.9];
        let n = [base[0] + 1.2e-8, base[1], base[2]];
        let pl = plane([0.1, 0.2, 5.0], n);
        run(&pcyl, &[pl.clone(), cylinder([0.0; 3], base, 0.01)], &p).unwrap();
        run(&pcon, &[pl, cone([0.0; 3], base, 0.3)], &p).unwrap();
    }
}

#[test]
fn uncommon_outcomes_are_reported_as_documented() {
    let (p1, p2) = (params_br(Branch::First), params_br(Branch::Second));
    let p = ConstructParams::new(1e-8, 1e-8).unwrap();
    let (o, x, z) = ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);

    // plane_cylinder: perpendicular gives a circle, parallel two lines, `second` towards n x d.
    let pcyl = IntersectPlaneCylinder::new(id(1), id(2)).unwrap();
    let ev = run(&pcyl, &[plane([0.0, 0.0, 2.0], z), cylinder(o, z, 0.5)], &p).unwrap();
    let FittedFeature::Circle3 { c, r, .. } = *ev.output().as_feature().unwrap() else { panic!() };
    assert_eq!((c, r), ([0.0, 0.0, 2.0], 0.5));
    for (params, y) in [(&p1, 0.4), (&p2, -0.4)] {
        let ev = run(&pcyl, &[plane([0.3, 0.0, 0.0], x), cylinder(o, z, 0.5)], params).unwrap();
        let FittedFeature::Line3 { p: at, d } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(at, [0.3, y, 0.0]) <= 1e-15 && d == z, "{at:?}");
    }
    // plane_cone: perpendicular gives a circle.
    let pcon = IntersectPlaneCone::new(id(1), id(2)).unwrap();
    let ev = run(&pcon, &[plane([0.0, 0.0, 2.0], z), cone(o, z, 0.3)], &p).unwrap();
    let FittedFeature::Circle3 { r, .. } = *ev.output().as_feature().unwrap() else { panic!() };
    assert!((r - 2.0 * 0.3_f64.tan()).abs() <= 1e-15);

    // circle_circle: coincident, contained, out of plane, and a wrong second input.
    let cc = IntersectCircleCircle::new(id(1), id(2)).unwrap();
    let diag = |g: &[ElementGeom<'static>; 2]| {
        let decl = cc.declare(&p1);
        let inp = Inputs::bind(&decl, g).unwrap();
        let e = cc.evaluate_with_diagnostics(&inp, &p1).unwrap_err();
        (e.error, e.gap)
    };
    let c1 = circle(o, z, 1.0);
    assert_eq!(diag(&[c1.clone(), c1.clone()]).0, ConstructError::Undefined { reason: UndefinedReason::Coincident });
    let (e, gap) = diag(&[c1.clone(), circle([0.1, 0.0, 0.0], z, 0.5)]);
    assert!(e == NO_HIT && (gap.unwrap() - 0.4).abs() <= 1e-15);
    assert_eq!(diag(&[c1.clone(), circle([1.0, 0.0, 0.25], z, 1.0)]), (NO_HIT, Some(0.25)));
    assert!(matches!(diag(&[c1.clone(), circle([1.0, 0.0, 0.0], x, 1.0)]).0, ConstructError::IllConditioned(_)));
    let wrong = diag(&[c1, plane(o, z)]).0;
    assert!(matches!(wrong, ConstructError::WrongInputKind { index: 1, .. }), "{wrong:?}");

    // sphere_sphere: coincident, contained and apart; nearly concentric equal spheres stay exact.
    let ss = IntersectSphereSphere::new(id(1), id(2)).unwrap();
    let same = run(&ss, &[sphere(o, 1.0), sphere(o, 1.0)], &p).unwrap_err();
    assert_eq!(same, ConstructError::Undefined { reason: UndefinedReason::Coincident });
    assert_eq!(run(&ss, &[sphere(o, 1.0), sphere([0.1, 0.0, 0.0], 0.5)], &p).unwrap_err(), NO_HIT);
    assert_eq!(run(&ss, &[sphere(o, 1.0), sphere([3.0, 0.0, 0.0], 0.5)], &p).unwrap_err(), NO_HIT);
    let ev = run(&ss, &[sphere(o, 100.0), sphere([0.001, 0.0, 0.0], 100.0)], &p).unwrap();
    let FittedFeature::Circle3 { c, .. } = *ev.output().as_feature().unwrap() else { panic!() };
    assert_eq!(c, [0.0005, 0.0, 0.0]);
}

/// Runs the recompute-equivalence harness on every fixture row (the next row supplies the
/// replacements) and returns one digest over all the output digests, or errors, in row order.
fn harness_over<C: Construction>(
    make: impl Fn() -> C,
    rows: &[(Vec<ElementGeom<'static>>, ConstructParams)],
) -> String {
    let mut all = String::new();
    for (i, (inputs, params)) in rows.iter().enumerate() {
        let (replacements, _) = &rows[(i + 1) % rows.len()];
        match harness::check(&make, params, inputs, replacements).unwrap() {
            Ok(ev) => all.push_str(ev.output_digest().as_str()),
            Err(e) => all.push_str(&format!("{e:?}")),
        }
        all.push('\n');
    }
    fid_kci::kci::sha256_digest(all.as_bytes()).as_str().to_string()
}

/// AC-4: the harness on every fixture row of every variant, and one pinned digest over all the
/// outputs, which must come out the same on every platform the tests run on.
#[test]
fn ac4_harness_on_all_fixture_rows_and_cross_target_output_pin() {
    let none = ConstructParams::new(1e-8, 1e-8).unwrap();
    let br = [params_br(Branch::First), params_br(Branch::Second)];
    let rows = |tsv: &str, branches: bool, geoms: &dyn Fn(&[f64]) -> Vec<ElementGeom<'static>>| {
        parse_rows(tsv)
            .iter()
            .enumerate()
            .map(|(i, r)| (geoms(r), if branches { br[i % 2].clone() } else { none.clone() }))
            .collect::<Vec<_>>()
    };
    let pins = [
        harness_over(
            || IntersectLineSphere::new(id(1), id(2)).unwrap(),
            &rows(LINE_SPHERE_TSV, true, &|r| vec![line(v3(r, 0), v3(r, 3)), sphere(v3(r, 6), r[9])]),
        ),
        harness_over(
            || IntersectLineCylinder::new(id(1), id(2)).unwrap(),
            &rows(LINE_CYLINDER_TSV, true, &|r| vec![line(v3(r, 0), v3(r, 3)), cylinder(v3(r, 6), v3(r, 9), r[12])]),
        ),
        harness_over(
            || IntersectLineCone::new(id(1), id(2)).unwrap(),
            &rows(LINE_CONE_TSV, true, &|r| vec![line(v3(r, 0), v3(r, 3)), cone(v3(r, 6), v3(r, 9), r[12])]),
        ),
        harness_over(
            || IntersectLineCone::new(id(1), id(2)).unwrap(),
            &rows(LINE_CONE_EDGE_TSV, true, &|r| vec![line(v3(r, 0), v3(r, 3)), cone(v3(r, 6), v3(r, 9), r[12])]),
        ),
        harness_over(
            || IntersectPlaneSphere::new(id(1), id(2)).unwrap(),
            &rows(PLANE_SPHERE_TSV, false, &|r| vec![plane(v3(r, 0), v3(r, 3)), sphere(v3(r, 6), r[9])]),
        ),
        harness_over(
            || IntersectPlaneCylinder::new(id(1), id(2)).unwrap(),
            &rows(PLANE_CYLINDER_TSV, false, &|r| vec![plane(v3(r, 0), v3(r, 3)), cylinder(v3(r, 6), v3(r, 9), r[12])]),
        ),
        harness_over(
            || IntersectPlaneCone::new(id(1), id(2)).unwrap(),
            &rows(PLANE_CONE_TSV, false, &|r| vec![plane(v3(r, 0), v3(r, 3)), cone(v3(r, 6), v3(r, 9), r[12])]),
        ),
        harness_over(
            || IntersectPlaneCone::new(id(1), id(2)).unwrap(),
            &rows(PLANE_CONE_SMALL_TSV, false, &|r| vec![plane(v3(r, 0), v3(r, 3)), cone(v3(r, 6), v3(r, 9), r[12])]),
        ),
        harness_over(
            || IntersectCircleCircle::new(id(1), id(2)).unwrap(),
            &rows(CIRCLE_CIRCLE_TSV, true, &|r| {
                vec![circle(v3(r, 0), v3(r, 3), r[6]), circle(v3(r, 7), v3(r, 3), r[10])]
            }),
        ),
        harness_over(
            || IntersectSphereSphere::new(id(1), id(2)).unwrap(),
            &rows(SPHERE_SPHERE_TSV, false, &|r| vec![sphere(v3(r, 0), r[3]), sphere(v3(r, 4), r[7])]),
        ),
    ];
    let got = fid_kci::kci::sha256_digest(pins.join("\n").as_bytes()).as_str().to_string();
    assert_eq!(
        got, "sha256:8fa72564c566d51983e68b61b4f5ca540c840ab4b685804a3ad50efc362ac129",
        "per variant: {pins:#?}"
    );
}
