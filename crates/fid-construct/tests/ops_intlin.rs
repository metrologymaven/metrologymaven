//! Acceptance tests AC-1..AC-4 for `KRN.CONS.OPS.INTLIN` (`fid_construct::ops_intlin`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, run, ConstructError, ConstructParams, Construction, ElementGeom, ElementId, Inputs, Measure, QuantityKind,
    UndefinedReason,
};
use fid_construct::ops_intlin::{
    IntersectLineLine, IntersectLinePlane, IntersectPlane3, IntersectPlanePlane, SkewRule, PARAM_RULE,
};
use fid_fit::contract::FittedFeature;

const LINE_LINE_TSV: &str = include_str!("../../../fixtures/cons/intlin-v1/line_line.tsv");
const LINE_LINE_NEAR_TSV: &str = include_str!("../../../fixtures/cons/intlin-v1/line_line_near.tsv");
const LINE_PLANE_TSV: &str = include_str!("../../../fixtures/cons/intlin-v1/line_plane.tsv");
const PLANE_PLANE_TSV: &str = include_str!("../../../fixtures/cons/intlin-v1/plane_plane.tsv");
const PLANE3_TSV: &str = include_str!("../../../fixtures/cons/intlin-v1/plane3.tsv");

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

#[test]
fn ac1_all_four_variants_match_1000_seeded_cases_including_1km_from_origin() {
    let params = ConstructParams::new(1e-8, 1e-8).unwrap();

    // 1. IntersectLineLine (1,000 cases)
    let ll = IntersectLineLine::new(id(1), id(2)).unwrap();
    let rows = parse_rows(LINE_LINE_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 6), d: v3(r, 9) }),
        ];
        let decl = ll.declare(&params);
        let inp = Inputs::bind(&decl, &g).unwrap();
        let (el, diag) = ll.evaluate_with_diagnostics(&inp, &params).unwrap();
        let FittedFeature::Point { c } = *el.as_feature().unwrap() else { panic!("expected Point") };
        let exp = v3(r, 12);
        let exp_skew = r[15];
        assert!(dist3(c, exp) <= 1e-12 * scale3(exp), "line_line case {i}: got {c:?} exp {exp:?}");
        assert!((diag.skew_distance - exp_skew).abs() <= 1e-12 * scale3(exp), "line_line skew {i}");
    }

    // 2D Line2 + Line2 check
    let g2 = [
        ElementGeom::Feature(FittedFeature::Line2 { p: [0.0, 0.0], d: [1.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Line2 { p: [3.0, -5.0], d: [0.0, 1.0] }),
    ];
    let ev2 = run(&ll, &g2, &params).unwrap();
    let FittedFeature::Point { c } = *ev2.output().as_feature().unwrap() else { panic!() };
    assert!(dist3(c, [3.0, 0.0, 0.0]) <= 1e-15);

    // 2. IntersectLinePlane (1,000 cases)
    let lp = IntersectLinePlane::new(id(1), id(2)).unwrap();
    let rows = parse_rows(LINE_PLANE_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 6), n: v3(r, 9) }),
        ];
        let ev = run(&lp, &g, &params).unwrap();
        let FittedFeature::Point { c } = *ev.output().as_feature().unwrap() else { panic!("expected Point") };
        let exp = v3(r, 12);
        assert!(dist3(c, exp) <= 1e-12 * scale3(exp), "line_plane case {i}: got {c:?} exp {exp:?}");
    }

    // 3. IntersectPlanePlane (1,000 cases)
    let pp = IntersectPlanePlane::new(id(1), id(2)).unwrap();
    let rows = parse_rows(PLANE_PLANE_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 6), n: v3(r, 9) }),
        ];
        let ev = run(&pp, &g, &params).unwrap();
        let FittedFeature::Line3 { p, d } = *ev.output().as_feature().unwrap() else { panic!("expected Line3") };
        let exp_p = v3(r, 12);
        let exp_d = v3(r, 15);
        assert!(dist3(p, exp_p) <= 1e-12 * scale3(exp_p), "plane_plane p {i}: got {p:?} exp {exp_p:?}");
        assert!(dist3(d, exp_d) <= 1e-12, "plane_plane d {i}: got {d:?} exp {exp_d:?}");
    }

    // 4. IntersectPlane3 (1,000 cases)
    let p3 = IntersectPlane3::new(id(1), id(2), id(3)).unwrap();
    let rows = parse_rows(PLANE3_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 6), n: v3(r, 9) }),
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 12), n: v3(r, 15) }),
        ];
        let ev = run(&p3, &g, &params).unwrap();
        let FittedFeature::Point { c } = *ev.output().as_feature().unwrap() else { panic!("expected Point") };
        let exp = v3(r, 18);
        assert!(dist3(c, exp) <= 1e-12 * scale3(exp), "plane3 case {i}: got {c:?} exp {exp:?}");
    }
}

#[test]
fn ac2_skew_lines_default_midpoint_and_strict_rule() {
    let ll = IntersectLineLine::new(id(1), id(2)).unwrap();
    // Two orthogonal skew lines separated by 0.3 mm along Z.
    let g = [
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [1.0, 0.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0003], d: [0.0, 1.0, 0.0] }),
    ];
    let p_default = ConstructParams::new(1e-8, 1e-6).unwrap();
    let decl = ll.declare(&p_default);
    let inp = Inputs::bind(&decl, &g).unwrap();
    let (el, diag) = ll.evaluate_with_diagnostics(&inp, &p_default).unwrap();
    let FittedFeature::Point { c } = *el.as_feature().unwrap() else { panic!() };
    assert!(dist3(c, [0.0, 0.0, 0.00015]) <= 1e-15);
    assert!((diag.skew_distance - 0.0003).abs() <= 1e-15);

    // Strict rule with 1 micrometre threshold returns Undefined{reason: skew}.
    let p_strict = ConstructParams::new(1e-8, 1e-6)
        .unwrap()
        .with(PARAM_RULE, QuantityKind::Count, SkewRule::Strict.as_param())
        .unwrap();
    let err = run(&ll, &g, &p_strict).unwrap_err();
    assert_eq!(err, ConstructError::Undefined { reason: UndefinedReason::Skew });
}

#[test]
fn ac3_near_parallel_planes_return_ill_conditioned_angle() {
    let pp = IntersectPlanePlane::new(id(1), id(2)).unwrap();
    let eps = 1e-10_f64;
    let g = [
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0] }),
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 1.0], n: [eps.sin(), 0.0, eps.cos()] }),
    ];
    let params = ConstructParams::new(1e-8, 1e-8).unwrap();
    let err = run(&pp, &g, &params).unwrap_err();
    match err {
        ConstructError::IllConditioned(cond) => {
            assert_eq!(cond.measure(), Measure::Angle);
            assert!((cond.value() - eps).abs() <= 1e-15);
            assert_eq!(cond.threshold(), 1e-8);
        }
        other => panic!("expected IllConditioned(Angle), got {other:?}"),
    }
}

fn line(p: [f64; 3], d: [f64; 3]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Line3 { p, d })
}

fn plane(p: [f64; 3], n: [f64; 3]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Plane { p, n })
}

/// The error on near-parallel lines stays within what one rounding of the input directions causes:
/// `eps * (distance / angle + skew / angle^2)` for the point, and a few `eps` times the distances for
/// the skew, which is not sensitive to the angle. Normal equations fail this by several hundred times.
#[test]
fn near_parallel_lines_are_as_accurate_as_their_inputs_allow() {
    let ll = IntersectLineLine::new(id(1), id(2)).unwrap();
    let params = ConstructParams::new(1e-8, 1e-8).unwrap();
    let rows = parse_rows(LINE_LINE_NEAR_TSV);
    assert_eq!(rows.len(), 400);
    for (i, r) in rows.iter().enumerate() {
        let g = [line(v3(r, 0), v3(r, 3)), line(v3(r, 6), v3(r, 9))];
        let decl = ll.declare(&params);
        let inp = Inputs::bind(&decl, &g).unwrap();
        let (el, diag) = ll.evaluate_with_diagnostics(&inp, &params).unwrap();
        let FittedFeature::Point { c } = *el.as_feature().unwrap() else { panic!() };
        let (skew, angle) = (r[15], r[16]);
        let tol = 4.0 * f64::EPSILON * (4.0 + 2.0 / angle + skew / (angle * angle));
        assert!(dist3(c, v3(r, 12)) <= tol, "case {i} at {angle:e} rad: {:e} > {tol:e}", dist3(c, v3(r, 12)));
        let skew_err = (diag.skew_distance - skew).abs();
        assert!(skew_err <= 8.0 * f64::EPSILON, "case {i} at {angle:e} rad: skew off by {skew_err:e}");
    }
}

/// Lines that meet at 2e-8 rad with anchors 1 km apart are not skew: the strict rule accepts them.
#[test]
fn strict_rule_is_not_fooled_by_distant_anchors() {
    let ll = IntersectLineLine::new(id(1), id(2)).unwrap();
    let p = ConstructParams::new(1e-8, 1e-9)
        .unwrap()
        .with(PARAM_RULE, QuantityKind::Count, SkewRule::Strict.as_param())
        .unwrap();
    for i in 0..300_u32 {
        let k = f64::from(i);
        // Both lines lie in the plane through the origin spanned by `a` and `b`.
        let a = [0.48, 0.6 + 0.0005 * k, 0.64];
        let b = [0.8, 0.0, -0.6];
        let at = |s: f64, t: f64| [s * a[0] + t * b[0], s * a[1] + t * b[1], s * a[2] + t * b[2]];
        let g = [line([0.0; 3], a), line(at(1000.0, 1e-3), at(1.0, 2e-8))];
        let decl = ll.declare(&p);
        let (_, diag) = ll.evaluate_with_diagnostics(&Inputs::bind(&decl, &g).unwrap(), &p).unwrap();
        // Rounding the second direction tilts the lines' common plane by about eps / angle, so the
        // stored lines really are skew by about 1e-3 m * eps / 2e-8.
        assert!(diag.skew_distance <= 2e-11, "{i}: {:e}", diag.skew_distance);
    }
}

#[test]
fn a_rule_of_the_wrong_kind_is_refused_not_defaulted() {
    let ll = IntersectLineLine::new(id(1), id(2)).unwrap();
    let g = [line([0.0; 3], [1.0, 0.0, 0.0]), line([0.0, 0.0, 0.0003], [0.0, 1.0, 0.0])];
    for (kind, value) in [(QuantityKind::Dimensionless, 1.0), (QuantityKind::Count, 2.0)] {
        let p = ConstructParams::new(1e-8, 1e-6).unwrap().with(PARAM_RULE, kind, value).unwrap();
        assert_eq!(run(&ll, &g, &p).unwrap_err(), ConstructError::InvalidParams { field: PARAM_RULE });
    }
}

#[test]
fn plane3_verdict_does_not_depend_on_input_order() {
    // Three planes whose normals are 2e-8 rad from coplanar, two of them only 0.01 rad apart.
    let p3 = IntersectPlane3::new(id(1), id(2), id(3)).unwrap();
    let a = plane([0.0; 3], [1.0, 0.0, 0.0]);
    let b = plane([0.0; 3], [0.01_f64.cos(), 0.01_f64.sin(), 0.0]);
    let c = plane([0.0; 3], [0.0, 1.0, 2e-8]);
    for tilt in [1.5e-8, 1e-6] {
        let p = ConstructParams::new(tilt, 1e-8).unwrap();
        let verdicts: Vec<bool> = [[&a, &b, &c], [&b, &c, &a], [&c, &a, &b], [&b, &a, &c]]
            .iter()
            .map(|o| run(&p3, &[o[0].clone(), o[1].clone(), o[2].clone()], &p).is_ok())
            .collect();
        assert!(verdicts.iter().all(|v| *v == verdicts[0]), "{verdicts:?}");
    }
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
    let params = ConstructParams::new(1e-8, 1e-8).unwrap();
    let rows = |tsv: &str, geoms: &dyn Fn(&[f64]) -> Vec<ElementGeom<'static>>| {
        parse_rows(tsv).iter().map(|r| (geoms(r), params.clone())).collect::<Vec<_>>()
    };
    let two_lines = |r: &[f64]| vec![line(v3(r, 0), v3(r, 3)), line(v3(r, 6), v3(r, 9))];
    let pins = [
        harness_over(|| IntersectLineLine::new(id(1), id(2)).unwrap(), &rows(LINE_LINE_TSV, &two_lines)),
        harness_over(|| IntersectLineLine::new(id(1), id(2)).unwrap(), &rows(LINE_LINE_NEAR_TSV, &two_lines)),
        harness_over(
            || IntersectLinePlane::new(id(1), id(2)).unwrap(),
            &rows(LINE_PLANE_TSV, &|r| vec![line(v3(r, 0), v3(r, 3)), plane(v3(r, 6), v3(r, 9))]),
        ),
        harness_over(
            || IntersectPlanePlane::new(id(1), id(2)).unwrap(),
            &rows(PLANE_PLANE_TSV, &|r| vec![plane(v3(r, 0), v3(r, 3)), plane(v3(r, 6), v3(r, 9))]),
        ),
        harness_over(
            || IntersectPlane3::new(id(1), id(2), id(3)).unwrap(),
            &rows(PLANE3_TSV, &|r| {
                vec![plane(v3(r, 0), v3(r, 3)), plane(v3(r, 6), v3(r, 9)), plane(v3(r, 12), v3(r, 15))]
            }),
        ),
    ];
    let got = fid_kci::kci::sha256_digest(pins.join("\n").as_bytes()).as_str().to_string();
    assert_eq!(
        got, "sha256:2277fa8fceebc5f55ae458506649467e88c167720c0e16e34b23bee48b004e09",
        "per variant: {pins:#?}"
    );
}
