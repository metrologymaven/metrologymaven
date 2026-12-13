//! Acceptance tests AC-1..AC-4 for `KRN.CONS.OPS.OFFS` (`fid_construct::ops_offs`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, run, ConstructError, ConstructParams, Construction, ElementGeom, ElementId, Inputs, QuantityKind,
    UndefinedReason,
};
use fid_construct::ops_offs::{
    OffsetCircleAxial, OffsetCircleRadial, OffsetLineDir, OffsetPlaneNormal, OffsetPointDir, PARAM_DISTANCE,
};
use fid_construct::ops_proj::ProjectPointPlane;
use fid_fit::contract::FittedFeature;

const PLANE_NORMAL_TSV: &str = include_str!("../../../fixtures/cons/offs-v1/plane_normal.tsv");
const POINT_DIR_TSV: &str = include_str!("../../../fixtures/cons/offs-v1/point_dir.tsv");
const LINE_DIR_TSV: &str = include_str!("../../../fixtures/cons/offs-v1/line_dir.tsv");
const CIRCLE_AXIAL_TSV: &str = include_str!("../../../fixtures/cons/offs-v1/circle_axial.tsv");
const CIRCLE_RADIAL_TSV: &str = include_str!("../../../fixtures/cons/offs-v1/circle_radial.tsv");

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

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn scale3(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1.0)
}

fn params_dist(d: f64) -> ConstructParams {
    ConstructParams::new(1e-8, 1e-8).unwrap().with(PARAM_DISTANCE, QuantityKind::Length, d).unwrap()
}

#[test]
fn ac1_all_five_variants_match_1000_seeded_closed_form_cases() {
    // 1. OffsetPlaneNormal
    let pn = OffsetPlaneNormal::new(id(1)).unwrap();
    let rows = parse_rows(PLANE_NORMAL_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) })];
        let ev = run(&pn, &g, &params_dist(r[6])).unwrap();
        let FittedFeature::Plane { p, n } = *ev.output().as_feature().unwrap() else { panic!() };
        let exp_p = v3(r, 7);
        let exp_n = v3(r, 10);
        // Check point lies on expected plane and normal matches.
        assert!(dist3(n, exp_n) <= 1e-12, "plane_normal n {i}");
        let plane_err = (dot3(p, exp_n) - dot3(exp_p, exp_n)).abs();
        assert!(plane_err <= 1e-12 * scale3(exp_p), "plane_normal offset {i}");
    }

    // 2. OffsetPointDir
    let pd = OffsetPointDir::new(id(1), id(2)).unwrap();
    let rows = parse_rows(POINT_DIR_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Point { c: v3(r, 0) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: v3(r, 3) }),
        ];
        let ev = run(&pd, &g, &params_dist(r[6])).unwrap();
        let FittedFeature::Point { c } = *ev.output().as_feature().unwrap() else { panic!() };
        let exp_c = v3(r, 7);
        assert!(dist3(c, exp_c) <= 1e-12 * scale3(exp_c), "point_dir {i}");
    }

    // 3. OffsetLineDir
    let ld = OffsetLineDir::new(id(1), id(2)).unwrap();
    let rows = parse_rows(LINE_DIR_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Plane { p: [0.0, 0.0, 0.0], n: v3(r, 6) }),
        ];
        let ev = run(&ld, &g, &params_dist(r[9])).unwrap();
        let FittedFeature::Line3 { p, d } = *ev.output().as_feature().unwrap() else { panic!() };
        let exp_p = v3(r, 10);
        let exp_d = v3(r, 13);
        assert!(dist3(d, exp_d) <= 1e-12, "line_dir d {i}");
        // Distance from p to expected line must be <= 1e-12 * scale.
        let diff = [p[0] - exp_p[0], p[1] - exp_p[1], p[2] - exp_p[2]];
        let along = dot3(diff, exp_d);
        let perp = [diff[0] - along * exp_d[0], diff[1] - along * exp_d[1], diff[2] - along * exp_d[2]];
        let err = (perp[0] * perp[0] + perp[1] * perp[1] + perp[2] * perp[2]).sqrt();
        assert!(err <= 1e-12 * scale3(exp_p), "line_dir p {i}");
    }

    // 4. OffsetCircleAxial
    let ca = OffsetCircleAxial::new(id(1)).unwrap();
    let rows = parse_rows(CIRCLE_AXIAL_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] })];
        let ev = run(&ca, &g, &params_dist(r[7])).unwrap();
        let FittedFeature::Circle3 { c, n, r: out_r } = *ev.output().as_feature().unwrap() else { panic!() };
        let exp_c = v3(r, 8);
        let exp_n = v3(r, 11);
        assert!(dist3(c, exp_c) <= 1e-12 * scale3(exp_c), "circle_axial c {i}");
        assert!(dist3(n, exp_n) <= 1e-12, "circle_axial n {i}");
        assert!((out_r - r[14]).abs() <= 1e-15, "circle_axial r {i}");
    }

    // 5. OffsetCircleRadial
    let cr = OffsetCircleRadial::new(id(1)).unwrap();
    let rows = parse_rows(CIRCLE_RADIAL_TSV);
    assert_eq!(rows.len(), 1000);
    for (i, r) in rows.iter().enumerate() {
        let g = [ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] })];
        let ev = run(&cr, &g, &params_dist(r[7])).unwrap();
        let FittedFeature::Circle3 { r: out_r, .. } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!((out_r - r[8]).abs() <= 1e-12 * r[8].max(1.0), "circle_radial r {i}");
    }
}

#[test]
fn ac2_ac3_negative_radius_zero_dir_and_digest_change_with_distance() {
    // AC-2: 5 mm circle with -6 mm radial offset returns Undefined (non_positive_radius / ZeroLength).
    let cr = OffsetCircleRadial::new(id(1)).unwrap();
    let g = [ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0], r: 0.005 })];
    let err = run(&cr, &g, &params_dist(-0.006)).unwrap_err();
    assert_eq!(err, ConstructError::Undefined { reason: UndefinedReason::ZeroLength });

    // REQ-003: a zero direction is refused when the inputs are bound, before the offset runs.
    let pd = OffsetPointDir::new(id(1), id(2)).unwrap();
    let g0 = [
        ElementGeom::Feature(FittedFeature::Point { c: [0.0; 3] }),
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0; 3], d: [0.0; 3] }),
    ];
    let zerr = run(&pd, &g0, &params_dist(0.001)).unwrap_err();
    assert!(matches!(zerr, ConstructError::InvalidFeature { index: Some(1), .. }), "{zerr:?}");
    // The distance threshold is a length and does not judge the direction's norm.
    let p2m = ConstructParams::new(1e-8, 2.0).unwrap().with(PARAM_DISTANCE, QuantityKind::Length, 0.001).unwrap();
    let g1 = [ElementGeom::Feature(FittedFeature::Plane { p: [0.0; 3], n: [0.0, 0.0, 1e-9] })];
    run(&OffsetPlaneNormal::new(id(1)).unwrap(), &g1, &p2m).unwrap();

    // AC-3: distances 1 mm and 2 mm produce different parameter digests.
    let pn = OffsetPlaneNormal::new(id(1)).unwrap();
    let d1 = pn.declare(&params_dist(0.001));
    let d2 = pn.declare(&params_dist(0.002));
    assert_ne!(d1.params_digest(), d2.params_digest());
    assert_ne!(d1.canonical_bytes(), d2.canonical_bytes());
}

/// Offsets follow the stored direction: they chain, and they agree with `ops_proj` distances.
#[test]
fn offsets_chain_and_agree_with_projected_distances() {
    let pn = OffsetPlaneNormal::new(id(1)).unwrap();
    let step = params_dist(0.005);
    for n in [[0.0, 0.0, -1.0], [0.0, 0.0, 1.0], [0.0, -3.0, 4.0], [-1.0, 2.0, 2.0]] {
        let start = ElementGeom::Feature(FittedFeature::Plane { p: [0.1, 0.2, 0.3], n });
        let once = run(&pn, std::slice::from_ref(&start), &step).unwrap();
        let twice = run(&pn, &[once.output().to_geom()], &step).unwrap();
        let FittedFeature::Plane { p, .. } = *twice.output().as_feature().unwrap() else { panic!() };
        let proj = ProjectPointPlane::new(id(1), id(2)).unwrap();
        let g = [ElementGeom::Feature(FittedFeature::Point { c: p }), start];
        let decl = proj.declare(&step);
        let (_, d) = proj.evaluate_with_diagnostics(&Inputs::bind(&decl, &g).unwrap(), &step).unwrap();
        assert!((d.signed_distance - 0.010).abs() <= 1e-15, "{n:?}: {}", d.signed_distance);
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
    type Geoms<'a> = &'a dyn Fn(&[f64]) -> (Vec<ElementGeom<'static>>, f64);
    let rows = |tsv: &str, geoms: Geoms<'_>| {
        parse_rows(tsv)
            .iter()
            .map(|r| {
                let (g, d) = geoms(r);
                (g, params_dist(d))
            })
            .collect::<Vec<_>>()
    };
    let circle =
        |r: &[f64]| (vec![ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] })], r[7]);
    let pins = [
        harness_over(
            || OffsetPlaneNormal::new(id(1)).unwrap(),
            &rows(PLANE_NORMAL_TSV, &|r| {
                (vec![ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) })], r[6])
            }),
        ),
        harness_over(
            || OffsetPointDir::new(id(1), id(2)).unwrap(),
            &rows(POINT_DIR_TSV, &|r| {
                let dir = ElementGeom::Feature(FittedFeature::Line3 { p: [0.0; 3], d: v3(r, 3) });
                (vec![ElementGeom::Feature(FittedFeature::Point { c: v3(r, 0) }), dir], r[6])
            }),
        ),
        harness_over(
            || OffsetLineDir::new(id(1), id(2)).unwrap(),
            &rows(LINE_DIR_TSV, &|r| {
                let dir = ElementGeom::Feature(FittedFeature::Plane { p: [0.0; 3], n: v3(r, 6) });
                (vec![ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }), dir], r[9])
            }),
        ),
        harness_over(|| OffsetCircleAxial::new(id(1)).unwrap(), &rows(CIRCLE_AXIAL_TSV, &circle)),
        harness_over(|| OffsetCircleRadial::new(id(1)).unwrap(), &rows(CIRCLE_RADIAL_TSV, &circle)),
    ];
    let got = fid_kci::kci::sha256_digest(pins.join("\n").as_bytes()).as_str().to_string();
    assert_eq!(
        got, "sha256:b52cefe1ac7e795cf129b9189e12bca56ec54acf5082df003a2a9676f633d975",
        "per variant: {pins:#?}"
    );
}
