//! Acceptance tests AC-1..AC-4 for `KRN.CONS.OPS.MID` (`fid_construct::ops_mid`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, run, ConstructError, ConstructParams, ElementGeom, ElementId, Measure, QuantityKind, UndefinedReason,
};
use fid_construct::ops_mid::{
    BisectBranch, BisectLines, BisectPlanes, MidpointPoints, SymmetryCircles, SymmetryLines, SymmetryPlanes,
    PARAM_ALLOW_INTERSECTING, PARAM_BRANCH,
};
use fid_fit::contract::FittedFeature;

const MIDPOINT_TSV: &str = include_str!("../../../fixtures/cons/mid-v1/midpoint_points.tsv");
const SYM_PLANES_TSV: &str = include_str!("../../../fixtures/cons/mid-v1/symmetry_planes.tsv");
const SYM_LINES_TSV: &str = include_str!("../../../fixtures/cons/mid-v1/symmetry_lines.tsv");
const SYM_CIRCLES_TSV: &str = include_str!("../../../fixtures/cons/mid-v1/symmetry_circles.tsv");
const BISECT_LINES_TSV: &str = include_str!("../../../fixtures/cons/mid-v1/bisect_lines.tsv");
const BISECT_PLANES_TSV: &str = include_str!("../../../fixtures/cons/mid-v1/bisect_planes.tsv");
const BISECT_NEAR_TSV: &str = include_str!("../../../fixtures/cons/mid-v1/bisect_near.tsv");

fn id1() -> ElementId {
    ElementId::parse("00000000-0000-7000-8000-000000000001").unwrap()
}

fn id2() -> ElementId {
    ElementId::parse("00000000-0000-7000-8000-000000000002").unwrap()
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

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[test]
fn ac1_all_six_variants_match_1000_seeded_closed_form_cases_within_1e_12() {
    let params = ConstructParams::new(1e-6, 1e-6).unwrap();

    // 1. MidpointPoints (1,000 cases)
    let mp = MidpointPoints::new(id1(), id2()).unwrap();
    let rows = parse_rows(MIDPOINT_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Point { c: v3(r, 0) }),
            ElementGeom::Feature(FittedFeature::Point { c: v3(r, 3) }),
        ];
        let ev = run(&mp, &g, &params).unwrap();
        let FittedFeature::Point { c } = *ev.output().as_feature().unwrap() else { panic!("expected Point") };
        let exp = v3(r, 6);
        assert!(dist3(c, exp) <= 1e-12 * scale3(exp), "midpoint case {i}");
    }

    // 2. SymmetryPlanes (1,000 cases)
    let sp = SymmetryPlanes::new(id1(), id2()).unwrap();
    let rows = parse_rows(SYM_PLANES_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 6), n: v3(r, 9) }),
        ];
        let ev = run(&sp, &g, &params).unwrap();
        let FittedFeature::Plane { p, n } = *ev.output().as_feature().unwrap() else { panic!("expected Plane") };
        let exp_p = v3(r, 12);
        let exp_n = v3(r, 15);
        assert!(dist3(n, exp_n) <= 1e-12, "sym_planes normal case {i}");
        // Plane point agreement: perpendicular distance from exp_p to output plane <= 1e-12 * scale.
        let perp = dot3(sub3(p, exp_p), exp_n).abs();
        assert!(perp <= 1e-12 * scale3(exp_p), "sym_planes plane offset case {i}: {perp}");
    }

    // 3. SymmetryLines (1,000 cases)
    let sl = SymmetryLines::new(id1(), id2()).unwrap();
    let rows = parse_rows(SYM_LINES_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 6), d: v3(r, 9) }),
        ];
        let ev = run(&sl, &g, &params).unwrap();
        let FittedFeature::Line3 { p, d } = *ev.output().as_feature().unwrap() else { panic!("expected Line3") };
        let exp_p = v3(r, 12);
        let exp_d = v3(r, 15);
        assert!(dist3(d, exp_d) <= 1e-12, "sym_lines dir case {i}");
        assert!(dist3(p, exp_p) <= 1e-12 * scale3(exp_p), "sym_lines point case {i}");
    }

    // 4. SymmetryCircles (1,000 cases)
    let sc = SymmetryCircles::new(id1(), id2()).unwrap();
    let rows = parse_rows(SYM_CIRCLES_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] }),
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 7), n: v3(r, 10), r: r[13] }),
        ];
        let ev = run(&sc, &g, &params).unwrap();
        let FittedFeature::Circle3 { c, n, r: rm } = *ev.output().as_feature().unwrap() else {
            panic!("expected Circle3")
        };
        let exp_c = v3(r, 14);
        let exp_n = v3(r, 17);
        let exp_r = r[20];
        assert!(dist3(c, exp_c) <= 1e-12 * scale3(exp_c), "sym_circles c case {i}");
        assert!(dist3(n, exp_n) <= 1e-12, "sym_circles n case {i}");
        assert!((rm - exp_r).abs() <= 1e-12 * exp_r.max(1.0), "sym_circles r case {i}");
    }

    // 5. BisectLines (1,000 cases)
    let bl = BisectLines::new(id1(), id2()).unwrap();
    let rows = parse_rows(BISECT_LINES_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let p_branch = ConstructParams::new(1e-6, 1e-6).unwrap().with(PARAM_BRANCH, QuantityKind::Count, r[0]).unwrap();
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 1), d: v3(r, 4) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 7), d: v3(r, 10) }),
        ];
        let ev = run(&bl, &g, &p_branch).unwrap();
        let FittedFeature::Line3 { p, d } = *ev.output().as_feature().unwrap() else { panic!("expected Line3") };
        let exp_p = v3(r, 13);
        let exp_d = v3(r, 16);
        assert!(dist3(d, exp_d) <= 1e-12, "bisect_lines dir case {i}");
        assert!(dist3(p, exp_p) <= 1e-12 * scale3(exp_p), "bisect_lines pt case {i}");
    }

    // 6. BisectPlanes (1,000 cases)
    let bp = BisectPlanes::new(id1(), id2()).unwrap();
    let rows = parse_rows(BISECT_PLANES_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let p_branch = ConstructParams::new(1e-6, 1e-6).unwrap().with(PARAM_BRANCH, QuantityKind::Count, r[0]).unwrap();
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 1), n: v3(r, 4) }),
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 7), n: v3(r, 10) }),
        ];
        let ev = run(&bp, &g, &p_branch).unwrap();
        let FittedFeature::Plane { p, n } = *ev.output().as_feature().unwrap() else { panic!("expected Plane") };
        let exp_p = v3(r, 13);
        let exp_n = v3(r, 16);
        assert!(dist3(n, exp_n) <= 1e-12, "bisect_planes normal case {i}");
        // Plane passes through the intersection line point exp_p: |(p - exp_p) . exp_n| <= 1e-12 * scale.
        let perp = dot3(sub3(p, exp_p), exp_n).abs();
        assert!(perp <= 1e-12 * scale3(exp_p), "bisect_planes plane offset case {i}: {perp}");
    }
}

#[test]
fn ac2_opposite_normal_parallel_planes_10mm_apart_are_bit_identical_under_sign_swap() {
    let sp = SymmetryPlanes::new(id1(), id2()).unwrap();
    let params = ConstructParams::new(1e-6, 1e-6).unwrap();

    let g_opp = [
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0] }),
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.010], n: [0.0, 0.0, -1.0] }),
    ];
    let g_same = [
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0] }),
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.010], n: [0.0, 0.0, 1.0] }),
    ];
    let g_both_neg = [
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, -1.0] }),
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.010], n: [0.0, 0.0, -1.0] }),
    ];

    let ev_opp = run(&sp, &g_opp, &params).unwrap();
    let ev_same = run(&sp, &g_same, &params).unwrap();
    let ev_neg = run(&sp, &g_both_neg, &params).unwrap();

    // Lies 5 mm from each plane.
    let FittedFeature::Plane { p, n } = *ev_opp.output().as_feature().unwrap() else { panic!("expected Plane") };
    assert!((p[2] - 0.005).abs() <= 1e-15);
    assert_eq!(n, [0.0, 0.0, 1.0]);

    // Swapping either normal's sign gives bit-identical output bytes and digest.
    assert_eq!(ev_opp.output().canonical_bytes(), ev_same.output().canonical_bytes());
    assert_eq!(ev_opp.output().canonical_bytes(), ev_neg.output().canonical_bytes());
    assert_eq!(ev_opp.output_digest(), ev_same.output_digest());
}

#[test]
fn ac3_error_paths_5deg_planes_and_parallel_lines_and_required_branch() {
    let params = ConstructParams::new(1e-4, 1e-6).unwrap();

    // 1. Two planes 5 degrees apart without allow_intersecting -> IllConditioned(Measure::Angle).
    let deg5 = 5.0_f64.to_radians();
    let sp = SymmetryPlanes::new(id1(), id2()).unwrap();
    let g_5deg = [
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0] }),
        ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [deg5.sin(), 0.0, deg5.cos()] }),
    ];
    let err = run(&sp, &g_5deg, &params).expect_err("5 deg planes without allow_intersecting must fail");
    match err {
        ConstructError::IllConditioned(cond) => assert_eq!(cond.measure(), Measure::Angle),
        other => panic!("expected IllConditioned(Angle), got {other:?}"),
    }

    // With allow_intersecting = 1 -> succeeds and returns the acute bisector plane.
    let params_allow = params.clone().with(PARAM_ALLOW_INTERSECTING, QuantityKind::Count, 1.0).unwrap();
    let ev = run(&sp, &g_5deg, &params_allow).expect("allow_intersecting=1 must return bisector");
    let FittedFeature::Plane { n, .. } = *ev.output().as_feature().unwrap() else { panic!("expected Plane") };
    let half = 2.5_f64.to_radians();
    assert!(dist3(n, [half.sin(), 0.0, half.cos()]) <= 1e-12);

    // 2. Two parallel lines -> bisect.lines returns Undefined { reason: Parallel }.
    let bl = BisectLines::new(id1(), id2()).unwrap();
    let p_acute = params.clone().with(PARAM_BRANCH, QuantityKind::Count, BisectBranch::Acute.as_param()).unwrap();
    let g_par = [
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [1.0, 0.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 1.0, 0.0], d: [-1.0, 0.0, 0.0] }),
    ];
    let err_par = run(&bl, &g_par, &p_acute).expect_err("parallel lines must be Undefined(Parallel)");
    assert_eq!(err_par, ConstructError::Undefined { reason: UndefinedReason::Parallel });

    // 3. Omitting required `branch` parameter -> MissingParam { name: "branch" }.
    let g_cross = [
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [1.0, 0.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [0.0, 1.0, 0.0] }),
    ];
    let err_missing = run(&bl, &g_cross, &params).expect_err("missing branch must fail");
    assert_eq!(err_missing, ConstructError::MissingParam { name: PARAM_BRANCH });
}

#[test]
fn ac4_recompute_equivalence_harness_passes_for_every_variant() {
    let params = ConstructParams::new(1e-6, 1e-6).unwrap();
    let p_acute = params.clone().with(PARAM_BRANCH, QuantityKind::Count, BisectBranch::Acute.as_param()).unwrap();

    // MidpointPoints (also test feature centres: Sphere + Circle3!)
    let res = harness::check(
        || MidpointPoints::new(id1(), id2()).unwrap(),
        &params,
        &[
            ElementGeom::Feature(FittedFeature::Sphere { c: [1.0, 2.0, 3.0], r: 0.5 }),
            ElementGeom::Feature(FittedFeature::Circle3 { c: [3.0, 4.0, 5.0], n: [0.0, 0.0, 1.0], r: 0.2 }),
        ],
        &[
            ElementGeom::Feature(FittedFeature::Point { c: [-1.0, 0.0, 1.0] }),
            ElementGeom::Feature(FittedFeature::Point { c: [5.0, 6.0, 7.0] }),
        ],
    )
    .expect("MidpointPoints harness");
    assert!(res.is_ok());

    // SymmetryPlanes
    let res = harness::check(
        || SymmetryPlanes::new(id1(), id2()).unwrap(),
        &params,
        &[
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0] }),
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.02], n: [0.0, 0.0, -1.0] }),
        ],
        &[
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, -0.01], n: [0.0, 0.0, 1.0] }),
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.04], n: [0.0, 0.0, 1.0] }),
        ],
    )
    .expect("SymmetryPlanes harness");
    assert!(res.is_ok());

    // SymmetryLines
    let res = harness::check(
        || SymmetryLines::new(id1(), id2()).unwrap(),
        &params,
        &[
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [1.0, 0.0, 0.0] }),
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 2.0, 0.0], d: [-1.0, 0.0, 0.0] }),
        ],
        &[
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, -1.0, 0.0], d: [1.0, 0.0, 0.0] }),
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 4.0, 0.0], d: [1.0, 0.0, 0.0] }),
        ],
    )
    .expect("SymmetryLines harness");
    assert!(res.is_ok());

    // SymmetryCircles
    let res = harness::check(
        || SymmetryCircles::new(id1(), id2()).unwrap(),
        &params,
        &[
            ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0], r: 0.1 }),
            ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.2], n: [0.0, 0.0, -1.0], r: 0.3 }),
        ],
        &[
            ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, -0.1], n: [0.0, 0.0, 1.0], r: 0.2 }),
            ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.5], n: [0.0, 0.0, 1.0], r: 0.4 }),
        ],
    )
    .expect("SymmetryCircles harness");
    assert!(res.is_ok());

    // BisectLines
    let res = harness::check(
        || BisectLines::new(id1(), id2()).unwrap(),
        &p_acute,
        &[
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [1.0, 0.0, 0.0] }),
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [0.0, 1.0, 0.0] }),
        ],
        &[
            ElementGeom::Feature(FittedFeature::Line3 { p: [1.0, 0.0, 0.0], d: [1.0, 0.1, 0.0] }),
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 1.0, 0.0], d: [0.1, 1.0, 0.0] }),
        ],
    )
    .expect("BisectLines harness");
    assert!(res.is_ok());

    // BisectPlanes
    let res = harness::check(
        || BisectPlanes::new(id1(), id2()).unwrap(),
        &p_acute,
        &[
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [1.0, 0.0, 0.0] }),
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: [0.0, 1.0, 0.0] }),
        ],
        &[
            ElementGeom::Feature(FittedFeature::Plane { p: [1.0, 0.0, 0.0], n: [1.0, 0.2, 0.0] }),
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 1.0, 0.0], n: [0.2, 1.0, 0.0] }),
        ],
    )
    .expect("BisectPlanes harness");
    assert!(res.is_ok());
}

/// Bisectors of nearly parallel lines and planes are as accurate as one rounding of the input
/// directions allows: `eps * (reach / angle + skew / angle^2)` for the point, with `reach` the
/// distance from the inputs' points to the result, and `eps / angle` for the obtuse direction.
/// Across the acute bisector the point is good to `eps * reach`. Solving with the determinant
/// `1 - (u1.u2)^2` fails this.
#[test]
fn near_parallel_bisectors_are_as_accurate_as_their_inputs_allow() {
    let rows = parse_rows(BISECT_NEAR_TSV);
    assert_eq!(rows.len(), 400);
    let gap = |a: [f64; 3], b: [f64; 3]| dist3(a, b).min(dist3(a, [-b[0], -b[1], -b[2]]));
    for (i, r) in rows.iter().enumerate() {
        let (p1, u1, p2, u2) = (v3(r, 0), v3(r, 3), v3(r, 6), v3(r, 9));
        let (angle, skew) = (r[24], r[25]);
        let eps = 4.0 * f64::EPSILON;
        for (branch, dir, dir_tol) in [(0.0, v3(r, 18), eps), (1.0, v3(r, 21), eps / angle)] {
            let params =
                ConstructParams::new(1e-8, 1e-8).unwrap().with(PARAM_BRANCH, QuantityKind::Count, branch).unwrap();
            let g = [
                ElementGeom::Feature(FittedFeature::Line3 { p: p1, d: u1 }),
                ElementGeom::Feature(FittedFeature::Line3 { p: p2, d: u2 }),
            ];
            let ev = run(&BisectLines::new(id1(), id2()).unwrap(), &g, &params).unwrap();
            let FittedFeature::Line3 { p, d } = *ev.output().as_feature().unwrap() else { panic!() };
            let reach = dist3(p1, v3(r, 12));
            let tol = eps * (4.0 + (1.0 + reach) / angle + skew / (angle * angle));
            let err = dist3(p, v3(r, 12));
            assert!(err <= tol, "lines {i}, branch {branch}, {angle:e} rad: {err:e} > {tol:e}");
            assert!(gap(d, dir) <= dir_tol, "lines {i}: direction {:e}", gap(d, dir));
            let (e, acute) = (sub3(p, v3(r, 12)), v3(r, 18));
            let along = dot3(e, acute);
            let side = dist3(e, [along * acute[0], along * acute[1], along * acute[2]]);
            assert!(side <= eps * (4.0 + reach), "lines {i}: {side:e} off the bisector");
            if branch == 0.0 {
                let p_sym = ConstructParams::new(1e-8, 1e-8)
                    .unwrap()
                    .with(PARAM_ALLOW_INTERSECTING, QuantityKind::Count, 1.0)
                    .unwrap();
                let sym = run(&SymmetryLines::new(id1(), id2()).unwrap(), &g, &p_sym).unwrap();
                assert_eq!(sym.output().as_feature().unwrap(), ev.output().as_feature().unwrap());
            }

            let g = [
                ElementGeom::Feature(FittedFeature::Plane { p: p1, n: u1 }),
                ElementGeom::Feature(FittedFeature::Plane { p: p2, n: u2 }),
            ];
            let ev = run(&BisectPlanes::new(id1(), id2()).unwrap(), &g, &params).unwrap();
            let FittedFeature::Plane { p, n } = *ev.output().as_feature().unwrap() else { panic!() };
            let tol = eps * (4.0 + (1.0 + dist3(p1, v3(r, 15))) / angle);
            let err = dist3(p, v3(r, 15));
            assert!(err <= tol, "planes {i}, branch {branch}, {angle:e} rad: {err:e} > {tol:e}");
            assert!(gap(n, dir) <= dir_tol, "planes {i}: normal {:e}", gap(n, dir));
            if branch == 0.0 {
                let p_sym = ConstructParams::new(1e-8, 1e-8)
                    .unwrap()
                    .with(PARAM_ALLOW_INTERSECTING, QuantityKind::Count, 1.0)
                    .unwrap();
                let sym = run(&SymmetryPlanes::new(id1(), id2()).unwrap(), &g, &p_sym).unwrap();
                assert_eq!(sym.output().as_feature().unwrap(), ev.output().as_feature().unwrap());
            }
        }
    }
}

/// With a threshold of 0, parallel inputs whose directions normalise one rounding apart still give
/// the middle, not a bisector through a far-off crossing.
#[test]
fn parallel_within_rounding_is_parallel_at_threshold_zero() {
    let params = ConstructParams::new(0.0, 1e-6).unwrap();
    let (a, b) = ([1.0, 1.0, 3.0], [7.0, 7.0, 21.0]);
    let (p1, p2) = ([0.0; 3], [0.1, 0.2, -0.3]);
    let g = [
        ElementGeom::Feature(FittedFeature::Plane { p: p1, n: a }),
        ElementGeom::Feature(FittedFeature::Plane { p: p2, n: b }),
    ];
    let ev = run(&SymmetryPlanes::new(id1(), id2()).unwrap(), &g, &params).unwrap();
    let FittedFeature::Plane { p, n } = *ev.output().as_feature().unwrap() else { panic!() };
    assert!((dot3(p, n) + 0.3 / 11.0_f64.sqrt()).abs() < 1e-15, "{:e}", dot3(p, n));
    let g = [
        ElementGeom::Feature(FittedFeature::Line3 { p: p1, d: a }),
        ElementGeom::Feature(FittedFeature::Line3 { p: p2, d: b }),
    ];
    let ev = run(&SymmetryLines::new(id1(), id2()).unwrap(), &g, &params).unwrap();
    let FittedFeature::Line3 { p, .. } = *ev.output().as_feature().unwrap() else { panic!() };
    assert!(dist3(p, [0.0; 3]) < 0.4, "{p:?}");
}

/// Angles whose cross product underflows are parallel, not a wrong point or a numeric error.
#[test]
fn underflowing_angles_are_parallel() {
    let params = ConstructParams::new(0.0, 1e-6).unwrap().with(PARAM_BRANCH, QuantityKind::Count, 0.0).unwrap();
    for t in [1e-155, 1e-160, 3e-162] {
        let (u1, u2, p2) = ([1.0, 0.0, 0.0], [1.0, t, 0.0], [0.0, 3.0 * t, 0.0]);
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0; 3], d: u1 }),
            ElementGeom::Feature(FittedFeature::Line3 { p: p2, d: u2 }),
        ];
        let e = run(&BisectLines::new(id1(), id2()).unwrap(), &g, &params).unwrap_err();
        assert_eq!(e, ConstructError::Undefined { reason: UndefinedReason::Parallel }, "lines {t:e}");
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0; 3], n: u1 }),
            ElementGeom::Feature(FittedFeature::Plane { p: p2, n: u2 }),
        ];
        let e = run(&BisectPlanes::new(id1(), id2()).unwrap(), &g, &params).unwrap_err();
        assert_eq!(e, ConstructError::Undefined { reason: UndefinedReason::Parallel }, "planes {t:e}");
    }
}
