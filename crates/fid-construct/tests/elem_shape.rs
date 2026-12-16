//! Acceptance tests AC-1..AC-5 for `KRN.CONS.ELEM.SHAPE` (`fid_construct::elem_shape`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, run, Agreement, ConstructError, ConstructParams, Construction, ElementGeom, ElementId, Inputs, Measure,
    QuantityKind,
};
use fid_construct::elem_shape::{
    command_rows, ConeAxisApexAngle, ConeTwoCircles, CylinderAxisRadius, CylinderCircleLength, CylinderTwoCircles,
    RectangleCentreDirSizes, RectangleTwoLinePairs, ShapeDiagnostics, SlotCentreLineSizes, SlotTwoCircles,
    CMD_BUILD_CONE, CMD_BUILD_CYLINDER, CMD_BUILD_RECTANGLE, CMD_BUILD_SLOT, PARAM_FLIP, PARAM_HALF_ANGLE,
    PARAM_LENGTH, PARAM_RADIUS, PARAM_WIDTH,
};
use fid_fit::contract::FittedFeature;
use fid_kci::parse_card;
use fid_types::CommandId;

const T_CYL_AR: &str = include_str!("../../../fixtures/cons/shape-defs-v1/cylinder_axis_radius.tsv");
const T_CYL_CL: &str = include_str!("../../../fixtures/cons/shape-defs-v1/cylinder_circle_length.tsv");
const T_CYL_2C: &str = include_str!("../../../fixtures/cons/shape-defs-v1/cylinder_two_circles.tsv");
const T_CONE_2C: &str = include_str!("../../../fixtures/cons/shape-defs-v1/cone_two_circles.tsv");
const T_CONE_AAA: &str = include_str!("../../../fixtures/cons/shape-defs-v1/cone_axis_apex_angle.tsv");
const T_SLOT_2C: &str = include_str!("../../../fixtures/cons/shape-defs-v1/slot_two_circles.tsv");
const T_SLOT_CLS: &str = include_str!("../../../fixtures/cons/shape-defs-v1/slot_centre_line_sizes.tsv");
const T_RECT_2LP: &str = include_str!("../../../fixtures/cons/shape-defs-v1/rectangle_two_line_pairs.tsv");
const T_RECT_CDS: &str = include_str!("../../../fixtures/cons/shape-defs-v1/rectangle_centre_dir_sizes.tsv");

const CARDS: [&str; 9] = [
    include_str!("../cards/construct.build_cylinder.axis_radius@1.0.0.toml"),
    include_str!("../cards/construct.build_cylinder.circle_length@1.0.0.toml"),
    include_str!("../cards/construct.build_cylinder.two_circles@1.0.0.toml"),
    include_str!("../cards/construct.build_cone.two_circles@1.0.0.toml"),
    include_str!("../cards/construct.build_cone.axis_apex_angle@1.0.0.toml"),
    include_str!("../cards/construct.build_slot.two_circles@1.0.0.toml"),
    include_str!("../cards/construct.build_slot.centre_line_sizes@1.0.0.toml"),
    include_str!("../cards/construct.build_rectangle.two_line_pairs@1.0.0.toml"),
    include_str!("../cards/construct.build_rectangle.centre_dir_sizes@1.0.0.toml"),
];

fn id(n: u8) -> ElementId {
    ElementId::parse(&format!("00000000-0000-7000-8000-0000000000{n:02x}")).unwrap()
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
fn ac1_all_nine_variants_match_300_seeded_cases_within_1e_12() {
    let params = ConstructParams::new(1e-6, 1e-6).unwrap();

    // 1. CylinderAxisRadius
    let c_ar = CylinderAxisRadius::new(id(1)).unwrap();
    for (i, r) in parse_rows(T_CYL_AR).iter().enumerate() {
        let g = [ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) })];
        let p = params.clone().with(PARAM_RADIUS, QuantityKind::Length, r[6]).unwrap();
        let ev = run(&c_ar, &g, &p).unwrap();
        let FittedFeature::Cylinder { p: gp, d: gd, r: gr } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(gp, v3(r, 7)) <= 1e-12 * scale3(v3(r, 7)), "cyl.ar p {i}");
        assert!(dist3(gd, v3(r, 10)) <= 1e-12, "cyl.ar d {i}");
        assert!((gr - r[13]).abs() <= 1e-12 * r[13].max(1.0));
    }

    // 2. CylinderCircleLength
    let c_cl = CylinderCircleLength::new(id(1)).unwrap();
    for (i, r) in parse_rows(T_CYL_CL).iter().enumerate() {
        let g = [ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] })];
        let p = params.clone().with(PARAM_LENGTH, QuantityKind::Length, r[7]).unwrap();
        let ev = run(&c_cl, &g, &p).unwrap();
        let FittedFeature::Cylinder { p: gp, d: gd, r: gr } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(gp, v3(r, 8)) <= 1e-12 * scale3(v3(r, 8)), "cyl.cl p {i}");
        assert!(dist3(gd, v3(r, 11)) <= 1e-12, "cyl.cl d {i}");
        assert!((gr - r[14]).abs() <= 1e-12 * r[14].max(1.0));
    }

    // 3. CylinderTwoCircles + diagnostics
    let c_2c = CylinderTwoCircles::new(id(1), id(2)).unwrap();
    for (i, r) in parse_rows(T_CYL_2C).iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] }),
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 7), n: v3(r, 10), r: r[13] }),
        ];
        let ev = run(&c_2c, &g, &params).unwrap();
        let FittedFeature::Cylinder { p: gp, d: gd, r: gr } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(gp, v3(r, 14)) <= 1e-12 * scale3(v3(r, 14)), "cyl.2c p {i}");
        assert!(dist3(gd, v3(r, 17)) <= 1e-12, "cyl.2c d {i}");
        assert!((gr - r[20]).abs() <= 1e-12 * r[20].max(1.0));
        if i == 0 {
            let decl = c_2c.declare(&params);
            let bound = Inputs::bind(&decl, &g).unwrap();
            let (_, diag) = c_2c.evaluate_with_diagnostics(&bound, &params).unwrap();
            assert!((diag.radius_diff_m - (r[6] - r[13]).abs()).abs() <= 1e-15);
        }
    }

    // 4. ConeTwoCircles
    let co_2c = ConeTwoCircles::new(id(1), id(2)).unwrap();
    for (i, r) in parse_rows(T_CONE_2C).iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] }),
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 7), n: v3(r, 10), r: r[13] }),
        ];
        let ev = run(&co_2c, &g, &params).unwrap();
        let FittedFeature::Cone { apex, d, half_angle } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(apex, v3(r, 14)) <= 1e-12 * scale3(v3(r, 14)), "cone.2c apex {i}");
        assert!(dist3(d, v3(r, 17)) <= 1e-12, "cone.2c d {i}");
        assert!((half_angle - r[20]).abs() <= 1e-12);
    }

    // 5. ConeAxisApexAngle
    let co_aaa = ConeAxisApexAngle::new(id(1), id(2)).unwrap();
    for (i, r) in parse_rows(T_CONE_AAA).iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Point { c: v3(r, 6) }),
        ];
        let p = params
            .clone()
            .with(PARAM_HALF_ANGLE, QuantityKind::Angle, r[9])
            .unwrap()
            .with(PARAM_FLIP, QuantityKind::Count, r[10])
            .unwrap();
        let ev = run(&co_aaa, &g, &p).unwrap();
        let FittedFeature::Cone { apex, d, half_angle } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(apex, v3(r, 11)) <= 1e-12 * scale3(v3(r, 11)), "cone.aaa apex {i}");
        assert!(dist3(d, v3(r, 14)) <= 1e-12, "cone.aaa d {i}");
        assert!((half_angle - r[17]).abs() <= 1e-12);
    }

    // 6. SlotTwoCircles
    let sl_2c = SlotTwoCircles::new(id(1), id(2)).unwrap();
    for (i, r) in parse_rows(T_SLOT_2C).iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 0), n: v3(r, 3), r: r[6] }),
            ElementGeom::Feature(FittedFeature::Circle3 { c: v3(r, 7), n: v3(r, 10), r: r[13] }),
        ];
        let ev = run(&sl_2c, &g, &params).unwrap();
        let FittedFeature::Slot { c, n, d, length, width } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(c, v3(r, 14)) <= 1e-12 * scale3(v3(r, 14)), "slot.2c c {i}");
        assert!(dist3(n, v3(r, 17)) <= 1e-12, "slot.2c n {i}");
        assert!(dist3(d, v3(r, 20)) <= 1e-12, "slot.2c d {i}");
        assert!((length - r[23]).abs() <= 1e-12 * r[23].max(1.0));
        assert!((width - r[24]).abs() <= 1e-12 * r[24].max(1.0));
    }

    // 7. SlotCentreLineSizes
    let sl_cls = SlotCentreLineSizes::new(id(1), id(2)).unwrap();
    for (i, r) in parse_rows(T_SLOT_CLS).iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 0), n: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 6), d: v3(r, 9) }),
        ];
        let p = params
            .clone()
            .with(PARAM_LENGTH, QuantityKind::Length, r[12])
            .unwrap()
            .with(PARAM_WIDTH, QuantityKind::Length, r[13])
            .unwrap();
        let ev = run(&sl_cls, &g, &p).unwrap();
        let FittedFeature::Slot { c, n, d, length, width } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(c, v3(r, 14)) <= 1e-12 * scale3(v3(r, 14)), "slot.cls c {i}");
        assert!(dist3(n, v3(r, 17)) <= 1e-12, "slot.cls n {i}");
        assert!(dist3(d, v3(r, 20)) <= 1e-12, "slot.cls d {i}");
        assert!((length - r[23]).abs() <= 1e-12 * r[23].max(1.0));
        assert!((width - r[24]).abs() <= 1e-12 * r[24].max(1.0));
    }

    // 8. RectangleTwoLinePairs
    let rc_2lp = RectangleTwoLinePairs::new(id(1), id(2), id(3), id(4)).unwrap();
    for (i, r) in parse_rows(T_RECT_2LP).iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 0), d: v3(r, 3) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 6), d: v3(r, 9) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 12), d: v3(r, 15) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 18), d: v3(r, 21) }),
        ];
        let ev = run(&rc_2lp, &g, &params).unwrap();
        let FittedFeature::Rectangle { c, n, d, length, width } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(c, v3(r, 24)) <= 1e-12 * scale3(v3(r, 24)), "rect.2lp c {i}");
        assert!(dist3(n, v3(r, 27)) <= 1e-12, "rect.2lp n {i}");
        assert!(dist3(d, v3(r, 30)) <= 1e-12, "rect.2lp d {i}");
        assert!((length - r[33]).abs() <= 1e-12 * r[33].max(1.0));
        assert!((width - r[34]).abs() <= 1e-12 * r[34].max(1.0));
    }

    // 9. RectangleCentreDirSizes
    let rc_cds = RectangleCentreDirSizes::new(id(1), id(2), id(3)).unwrap();
    for (i, r) in parse_rows(T_RECT_CDS).iter().enumerate() {
        let g = [
            ElementGeom::Feature(FittedFeature::Point { c: v3(r, 0) }),
            ElementGeom::Feature(FittedFeature::Plane { p: v3(r, 3), n: v3(r, 6) }),
            ElementGeom::Feature(FittedFeature::Line3 { p: v3(r, 9), d: v3(r, 12) }),
        ];
        let p = params
            .clone()
            .with(PARAM_LENGTH, QuantityKind::Length, r[15])
            .unwrap()
            .with(PARAM_WIDTH, QuantityKind::Length, r[16])
            .unwrap();
        let ev = run(&rc_cds, &g, &p).unwrap();
        let FittedFeature::Rectangle { c, n, d, length, width } = *ev.output().as_feature().unwrap() else { panic!() };
        assert!(dist3(c, v3(r, 17)) <= 1e-12 * scale3(v3(r, 17)), "rect.cds c {i}");
        assert!(dist3(n, v3(r, 20)) <= 1e-12, "rect.cds n {i}");
        assert!(dist3(d, v3(r, 23)) <= 1e-12, "rect.cds d {i}");
        assert!((length - r[26]).abs() <= 1e-12 * r[26].max(1.0));
        assert!((width - r[27]).abs() <= 1e-12 * r[27].max(1.0));
    }
}

#[test]
fn ac2_ac3_and_error_paths() {
    let params = ConstructParams::new(1e-6, 1e-6).unwrap();

    // AC-2: two circles whose axes differ by 1e-3 rad with angular threshold 1e-6 rad.
    let cyl = CylinderTwoCircles::new(id(1), id(2)).unwrap();
    let tilt = 1e-3_f64;
    let misaligned = [
        ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0], r: 0.05 }),
        ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.1], n: [tilt.sin(), 0.0, tilt.cos()], r: 0.05 }),
    ];
    differs(&cyl, &misaligned, &params, Agreement::Parallel, 1e-3, 1e-6);

    // AC-3: cone two_circles with equal radii -> IllConditioned(Distance).
    let cone = ConeTwoCircles::new(id(1), id(2)).unwrap();
    let equal_r = [
        ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0], r: 0.05 }),
        ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.1], n: [0.0, 0.0, 1.0], r: 0.05 }),
    ];
    match run(&cone, &equal_r, &params).unwrap_err() {
        ConstructError::IllConditioned(cond) => {
            assert_eq!(cond.measure(), Measure::Distance);
            assert_eq!(cond.value(), 0.0);
        }
        other => panic!("expected IllConditioned(Distance), got {other:?}"),
    }

    // InputCount on rectangle two_line_pairs with 3 inputs.
    let rect = RectangleTwoLinePairs::new(id(1), id(2), id(3), id(4)).unwrap();
    let three_lines = [
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [1.0, 0.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 1.0, 0.0], d: [1.0, 0.0, 0.0] }),
        ElementGeom::Feature(FittedFeature::Line3 { p: [0.0, 0.0, 0.0], d: [0.0, 1.0, 0.0] }),
    ];
    assert_eq!(run(&rect, &three_lines, &params).unwrap_err(), ConstructError::InputCount { expected: 4, got: 3 });
}

/// The refusal names what differs, by how much, and what is allowed, each as it is.
#[track_caller]
fn differs(
    c: &dyn Construction,
    g: &[ElementGeom<'_>],
    params: &ConstructParams,
    what: Agreement,
    by: f64,
    allowed: f64,
) {
    match run(c, g, params).unwrap_err() {
        ConstructError::Mismatch(m) => {
            assert_eq!((m.what(), m.threshold()), (what, allowed));
            assert!((m.value() - by).abs() <= 1e-9 * by, "{} instead of {by}", m.value());
        }
        other => panic!("expected a mismatch, got {other:?}"),
    }
}

fn circle(c: [f64; 3], n: [f64; 3], r: f64) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Circle3 { c, n, r })
}

fn line(p: [f64; 3], d: [f64; 3]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Line3 { p, d })
}

fn plane(p: [f64; 3]) -> ElementGeom<'static> {
    ElementGeom::Feature(FittedFeature::Plane { p, n: [0.0, 0.0, 1.0] })
}

/// REQ-002: each way in which inputs can differ, with its true size, at a threshold of 0 too.
#[test]
fn a_mismatch_is_named_with_its_size() {
    const UP: [f64; 3] = [0.0, 0.0, 1.0];
    let (two, cone) = (CylinderTwoCircles::new(id(1), id(2)).unwrap(), ConeTwoCircles::new(id(1), id(2)).unwrap());
    let slot = SlotTwoCircles::new(id(1), id(2)).unwrap();
    for (angle, distance) in [(1e-2, 1e-5), (0.0, 0.0)] {
        let params = ConstructParams::new(angle, distance).unwrap();
        // Circles 0.1 m apart along z: the radii differ by 50 um, or the centres lie 20 um beside.
        let radii = [circle([0.0; 3], UP, 0.05), circle([0.0, 0.0, 0.1], UP, 0.05005)];
        differs(&two, &radii, &params, Agreement::Radius, 5e-5, distance);
        let beside = [circle([0.0; 3], UP, 0.05), circle([2e-5, 0.0, 0.1], UP, 0.04)];
        let (what, by) = if angle > 0.0 { (Agreement::Offset, 2e-5) } else { (Agreement::Parallel, 2e-4_f64.atan()) };
        let allowed = if angle > 0.0 { distance } else { angle };
        differs(&two, &beside, &params, what, by, allowed);
        differs(&cone, &beside, &params, what, by, allowed);
        // Holes in one plate: one 30 um higher, one of another size, one that leans.
        let step = [circle([0.0; 3], UP, 0.005), circle([0.04, 0.0, 3e-5], UP, 0.005)];
        differs(&slot, &step, &params, Agreement::Offset, 3e-5, distance);
        let sizes = [circle([0.0; 3], UP, 0.005), circle([0.04, 0.0, 0.0], UP, 0.0049)];
        differs(&slot, &sizes, &params, Agreement::Radius, 1e-4, distance);
        let lean = 0.02_f64;
        let leans = [circle([0.0; 3], UP, 0.005), circle([0.04, 0.0, 0.0], [0.0, lean.sin(), lean.cos()], 0.005)];
        differs(&slot, &leans, &params, Agreement::Parallel, lean, angle);
        differs(&two, &leans, &params, Agreement::Parallel, lean, angle);

        // An apex 0.1 mm beside the axis.
        let of_axis = ConeAxisApexAngle::new(id(1), id(2)).unwrap();
        let half = params.clone().with(PARAM_HALF_ANGLE, QuantityKind::Angle, 0.3).unwrap();
        let apex = [line([0.0; 3], UP), ElementGeom::Feature(FittedFeature::Point { c: [1e-4, 0.0, 7.0] })];
        differs(&of_axis, &apex, &half, Agreement::Offset, 1e-4, distance);

        // A centre 0.2 mm over the plane, and a direction that leans out of it.
        let sizes = params.clone().with(PARAM_LENGTH, QuantityKind::Length, 0.02).unwrap();
        let sizes = sizes.with(PARAM_WIDTH, QuantityKind::Length, 0.01).unwrap();
        let of_centre = RectangleCentreDirSizes::new(id(1), id(2), id(3)).unwrap();
        let centre = |z: f64| ElementGeom::Feature(FittedFeature::Point { c: [1.0, 2.0, z] });
        let high = [centre(-2e-4), plane([0.0; 3]), line([0.0; 3], [1.0, 0.0, 0.0])];
        differs(&of_centre, &high, &sizes, Agreement::Offset, 2e-4, distance);
        let out = [lean.cos(), 0.0, lean.sin()];
        let leans = [centre(0.0), plane([0.0; 3]), line([0.0; 3], out)];
        differs(&of_centre, &leans, &sizes, Agreement::Parallel, lean, angle);
        let of_line = SlotCentreLineSizes::new(id(1), id(2)).unwrap();
        differs(&of_line, &[plane([0.0; 3]), line([0.0; 3], out)], &sizes, Agreement::Parallel, lean, angle);
        let high = [plane([0.0; 3]), line([0.0, 0.0, 2e-4], [1.0, 0.0, 0.0])];
        differs(&of_line, &high, &sizes, Agreement::Offset, 2e-4, distance);
    }
}

/// Beyond 0.1 rad the mean of two directions says nothing. No variant takes such a threshold.
#[test]
fn a_threshold_for_an_angle_has_a_limit() {
    let circles = [circle([0.0; 3], [0.0, 0.0, 1.0], 0.05), circle([0.0, 0.0, 0.1], [0.0, 0.0, 1.0], 0.04)];
    let cone = ConeTwoCircles::new(id(1), id(2)).unwrap();
    run(&cone, &circles, &ConstructParams::new(0.1, 1e-5).unwrap()).unwrap();
    let wide = ConstructParams::new(0.11, 1e-5).unwrap();
    let refused = Err(ConstructError::InvalidParams { field: "angular_threshold" });
    assert_eq!(run(&cone, &circles, &wide).map(|_| ()), refused);
    let holes = [circle([0.0; 3], [0.0, 0.0, 1.0], 0.005), circle([0.04, 0.0, 0.0], [0.0, 0.0, 1.0], 0.005)];
    assert_eq!(run(&SlotTwoCircles::new(id(1), id(2)).unwrap(), &holes, &wide).map(|_| ()), refused);
    let lines = RectangleTwoLinePairs::new(id(1), id(2), id(3), id(4)).unwrap();
    assert_eq!(run(&lines, &frame([0.0; 4], [0.0; 4]), &wide).map(|_| ()), refused);
}

/// Four lines around a rectangle of 40 mm by 20 mm whose centre is (0.1, 0.2, 0.3), each turned in its
/// plane by `turn` about the middle of its side, with its stored point moved along it by `along`.
fn frame(turn: [f64; 4], along: [f64; 4]) -> [ElementGeom<'static>; 4] {
    let sides = [([0.0, -0.01], 0.0), ([0.0, 0.01], 0.0), ([-0.02, 0.0], 1.0), ([0.02, 0.0], 1.0)];
    let mut k = 0;
    sides.map(|([x, y], quarter)| {
        let (s, c) = turn[k].sin_cos();
        let d = if quarter == 0.0 { [c, s, 0.0] } else { [-s, c, 0.0] };
        let p = [0.1 + x + along[k] * d[0], 0.2 + y + along[k] * d[1], 0.3];
        k += 1;
        line(p, d)
    })
}

fn rectangle(g: &[ElementGeom<'_>; 4], params: &ConstructParams) -> ([f64; 3], [f64; 3], f64, f64, ShapeDiagnostics) {
    let of = RectangleTwoLinePairs::new(id(1), id(2), id(3), id(4)).unwrap();
    let decl = of.declare(params);
    let (made, beside) = of.evaluate_with_diagnostics(&Inputs::bind(&decl, g).unwrap(), params).unwrap();
    let FittedFeature::Rectangle { c, n, d, length, width } = *made.as_feature().unwrap() else { panic!() };
    assert!(dist3(n, [0.0, 0.0, 1.0]) < 1e-12);
    (c, d, length, width, beside)
}

/// REQ-001, REQ-004: lines that are not quite parallel. The stored points of the lines change nothing,
/// and neither does the pair that is named first.
#[test]
fn a_rectangle_is_measured_at_its_corners() {
    let params = ConstructParams::new(0.02, 1e-5).unwrap();
    // The sides of a pair lean toward each other by 2 mrad each: the sizes at the middle stay, up to
    // the square of the angle.
    let wedge = [0.002, -0.002, 0.0, 0.0];
    let (c, d, length, width, beside) = rectangle(&frame(wedge, [0.0; 4]), &params);
    assert!((length - 0.04).abs() < 1e-12 && (width - 0.02).abs() < 1e-12, "{length} {width}");
    assert!(dist3(c, [0.1, 0.2, 0.3]) < 1e-12 && dist3(d, [1.0, 0.0, 0.0]) < 1e-12, "{c:?} {d:?}");
    assert!((beside.axis_angle_rad - 0.004).abs() < 1e-12 && beside.offset_m < 1e-12, "{beside:?}");

    // The other pair as a wedge: one long side is 80 um longer than the other.
    let (_, _, length, width, _) = rectangle(&frame([0.0, 0.0, 0.002, -0.002], [0.0; 4]), &params);
    assert!((length - 0.04).abs() < 1e-12 && (width - 0.02).abs() < 1e-12, "{length} {width}");

    // The same lines, stored at points that lie metres away. At those the pair is 8 mm closer.
    let far = rectangle(&frame(wedge, [2.0, 2.0, -3.0, 1.0]), &params);
    assert!((far.2 - length).abs() < 1e-11 && (far.3 - width).abs() < 1e-11, "{far:?}");
    assert!(dist3(far.0, c) < 1e-11 && dist3(far.1, d) < 1e-11, "{far:?}");

    // One pair is turned by 10 mrad against the other: the rectangle takes half of it.
    let turned = frame([0.01, 0.01, 0.0, 0.0], [0.0, 1.0, 0.0, -1.0]);
    let (c, d, length, width, beside) = rectangle(&turned, &params);
    assert!(dist3(d, [0.005_f64.cos(), 0.005_f64.sin(), 0.0]) < 1e-11, "{d:?}");
    assert!((beside.axis_angle_rad - 0.01).abs() < 1e-11 && dist3(c, [0.1, 0.2, 0.3]) < 1e-11);
    // A rhomboid with sides of 40 mm / cos(10 mrad) and 20 mm, each 5 mrad from a side of the rectangle.
    let cos = 0.005_f64.cos();
    assert!((length - 0.04 / 0.01_f64.cos() * cos).abs() < 1e-11 && (width - 0.02 * cos).abs() < 1e-11);
    let [a1, a2, b1, b2] = turned.clone();
    let swapped = rectangle(&[b1, b2, a1, a2], &params);
    assert!(dist3(swapped.0, c) < 1e-12 && dist3(swapped.1, d) < 1e-12, "{swapped:?}");
    assert!((swapped.2 - length).abs() < 1e-12 && (swapped.3 - width).abs() < 1e-12);

    let of = RectangleTwoLinePairs::new(id(1), id(2), id(3), id(4)).unwrap();
    let tight = ConstructParams::new(5e-3, 1e-5).unwrap();
    differs(&of, &turned, &tight, Agreement::Square, 0.01, 5e-3);
    let one = frame([0.0, 0.0, 0.0, 0.007], [0.0; 4]);
    differs(&of, &one, &tight, Agreement::Parallel, 0.007, 5e-3);
    let two = frame([0.0, 0.007, 0.0, 0.0], [0.0; 4]);
    differs(&of, &two, &tight, Agreement::Parallel, 0.007, 5e-3);

    // One line 80 um over the plane of the others. Two of the eight heights at the corners are 80 um, so
    // the mean is 20 um, and the line lies 60 um over that.
    let mut step = frame([0.0; 4], [0.0, 3.0, 0.0, 0.0]);
    let ElementGeom::Feature(FittedFeature::Line3 { p, d }) = step[1].clone() else { panic!() };
    step[1] = line([p[0], p[1], p[2] + 8e-5], d);
    differs(&of, &step, &params, Agreement::Offset, 6e-5, 1e-5);
    let (c, _, _, _, beside) = rectangle(&step, &ConstructParams::new(0.02, 1e-4).unwrap());
    assert!((beside.offset_m - 6e-5).abs() < 1e-12 && dist3(c, [0.1, 0.2, 0.30002]) < 1e-11, "{c:?}");
}

/// A line that leans out of the plane of the others is higher at one corner than at the other, wherever
/// its stored point is.
#[test]
fn a_line_may_lean_out_of_the_plane() {
    let params = ConstructParams::new(0.02, 1e-4).unwrap();
    // Along the side at y = 10 mm, with 1 mrad of slope. The plane of the mean directions takes half of
    // it, so 10 um are left at each end.
    let leaning = |along: f64| {
        let mut g = frame([0.0; 4], [0.0, 0.0, 1.0, -2.0]);
        let d = [0.001_f64.cos(), 0.0, 0.001_f64.sin()];
        g[1] = line([0.1 + along * d[0], 0.21, 0.3 + along * d[2]], d);
        g
    };
    let near = RectangleTwoLinePairs::new(id(1), id(2), id(3), id(4)).unwrap();
    for along in [0.0, 1.5, -4.0] {
        let g = leaning(along);
        let decl = near.declare(&params);
        let (made, beside) = near.evaluate_with_diagnostics(&Inputs::bind(&decl, &g).unwrap(), &params).unwrap();
        let FittedFeature::Rectangle { c, length, width, .. } = *made.as_feature().unwrap() else { panic!() };
        assert!(dist3(c, [0.1, 0.2, 0.3]) < 1e-11, "{along}: {c:?}");
        assert!((length - 0.04).abs() < 1e-8 && (width - 0.02).abs() < 1e-8, "{along}: {length} {width}");
        assert!((beside.offset_m - 1e-5).abs() < 1e-10, "{along}: {beside:?}");
        assert!((beside.axis_angle_rad - 0.001).abs() < 1e-9, "{along}: {beside:?}");
    }
}

/// The same for a line of the second pair: the corners lie 10 mm from the middle of it, so it is 5 um too
/// high or too low there.
#[test]
fn a_line_of_the_second_pair_may_lean_out_too() {
    let params = ConstructParams::new(0.02, 1e-4).unwrap();
    for along in [0.0, 1.5, -4.0] {
        let mut g = frame([0.0; 4], [0.5, 0.0, 0.0, -2.0]);
        let d = [0.0, 0.001_f64.cos(), 0.001_f64.sin()];
        g[2] = line([0.08, 0.2 + along * d[1], 0.3 + along * d[2]], d);
        let (_, beside) = {
            let of = RectangleTwoLinePairs::new(id(1), id(2), id(3), id(4)).unwrap();
            let decl = of.declare(&params);
            of.evaluate_with_diagnostics(&Inputs::bind(&decl, &g).unwrap(), &params).unwrap()
        };
        assert!((beside.offset_m - 5e-6).abs() < 1e-10, "{along}: {beside:?}");
    }
}

/// REQ-004: what is measured beside each shape.
#[test]
fn each_shape_says_how_far_its_inputs_differ() {
    const UP: [f64; 3] = [0.0, 0.0, 1.0];
    let params = ConstructParams::new(1e-2, 1e-3).unwrap();
    let near = |got: ShapeDiagnostics, radius: f64, angle: f64, offset: f64| {
        assert!((got.radius_diff_m - radius).abs() < 1e-12, "{got:?}");
        assert!((got.axis_angle_rad - angle).abs() < 1e-9, "{got:?}");
        assert!((got.offset_m - offset).abs() < 1e-12, "{got:?}");
    };
    let coaxial = [circle([0.0; 3], UP, 0.05), circle([2e-5, 0.0, 0.1], UP, 0.04)];
    let cone = ConeTwoCircles::new(id(1), id(2)).unwrap();
    let decl = cone.declare(&params);
    // The difference of the radii is no fault here.
    near(cone.evaluate_with_diagnostics(&Inputs::bind(&decl, &coaxial).unwrap(), &params).unwrap().1, 0.0, 2e-4, 2e-5);

    let alike = [circle([0.0; 3], UP, 0.05), circle([2e-5, 0.0, 0.1], UP, 0.0503)];
    let cylinder = CylinderTwoCircles::new(id(1), id(2)).unwrap();
    let decl = cylinder.declare(&params);
    let got = cylinder.evaluate_with_diagnostics(&Inputs::bind(&decl, &alike).unwrap(), &params).unwrap().1;
    near(got, 3e-4, 2e-4, 2e-5);

    // Both normals lean by 1 mrad, against each other, so that their mean is upright.
    let lean = |by: f64| [0.0, by.sin(), by.cos()];
    let holes = [circle([0.0; 3], lean(1e-3), 0.005), circle([0.04, 0.0, 3e-5], lean(-1e-3), 0.0051)];
    let slot = SlotTwoCircles::new(id(1), id(2)).unwrap();
    let decl = slot.declare(&params);
    near(slot.evaluate_with_diagnostics(&Inputs::bind(&decl, &holes).unwrap(), &params).unwrap().1, 1e-4, 2e-3, 3e-5);

    let half = params.clone().with(PARAM_HALF_ANGLE, QuantityKind::Angle, 0.3).unwrap();
    let apex = [line([0.0; 3], UP), ElementGeom::Feature(FittedFeature::Point { c: [1e-4, 0.0, 7.0] })];
    let of_axis = ConeAxisApexAngle::new(id(1), id(2)).unwrap();
    let decl = of_axis.declare(&half);
    near(of_axis.evaluate_with_diagnostics(&Inputs::bind(&decl, &apex).unwrap(), &half).unwrap().1, 0.0, 0.0, 1e-4);

    let sizes = params.clone().with(PARAM_LENGTH, QuantityKind::Length, 0.02).unwrap();
    let sizes = sizes.with(PARAM_WIDTH, QuantityKind::Length, 0.01).unwrap();
    let centre = ElementGeom::Feature(FittedFeature::Point { c: [1.0, 2.0, -2e-4] });
    let g = [centre, plane([0.0; 3]), line([0.0; 3], [3e-3_f64.cos(), 0.0, 3e-3_f64.sin()])];
    let of_centre = RectangleCentreDirSizes::new(id(1), id(2), id(3)).unwrap();
    let decl = of_centre.declare(&sizes);
    near(of_centre.evaluate_with_diagnostics(&Inputs::bind(&decl, &g).unwrap(), &sizes).unwrap().1, 0.0, 3e-3, 2e-4);
}

#[test]
fn ac4_ac5_harness_replay_command_rows_and_spec_cards() {
    let params = ConstructParams::new(1e-6, 1e-6).unwrap();

    // Harness check on cylinder.two_circles, cone.two_circles, slot.two_circles, rectangle.two_line_pairs.
    let c1 = ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0], r: 0.05 });
    let c2 = ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.2], n: [0.0, 0.0, 1.0], r: 0.05 });
    let c1_alt = ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.01], n: [0.0, 0.0, 1.0], r: 0.05 });
    let c2_alt = ElementGeom::Feature(FittedFeature::Circle3 { c: [0.0, 0.0, 0.25], n: [0.0, 0.0, 1.0], r: 0.05 });

    let ev_cyl = harness::check(
        || CylinderTwoCircles::new(id(1), id(2)).unwrap(),
        &params,
        &[c1.clone(), c2.clone()],
        &[c1_alt, c2_alt],
    )
    .unwrap()
    .unwrap();

    // AC-5: exact journal event replay.
    let cmd_cyl = CommandId::parse(CMD_BUILD_CYLINDER).unwrap();
    let e1 = ev_cyl.event(&cmd_cyl).unwrap();
    let e2 = run(&CylinderTwoCircles::new(id(1), id(2)).unwrap(), &[c1, c2], &params).unwrap().event(&cmd_cyl).unwrap();
    assert_eq!(e1.payload_bytes(), e2.payload_bytes());

    // All 4 command rows and all 9 spec cards agree.
    let rows = command_rows().unwrap();
    assert_eq!(rows.len(), 4);
    let cmds: Vec<&str> = rows.iter().map(|r| r.command().as_str()).collect();
    assert_eq!(cmds, vec![CMD_BUILD_CYLINDER, CMD_BUILD_CONE, CMD_BUILD_SLOT, CMD_BUILD_RECTANGLE]);
    let mut row_algs: Vec<String> = rows.iter().flat_map(|r| r.algorithms().iter().map(|a| a.to_string())).collect();
    row_algs.sort();
    assert_eq!(row_algs.len(), 9);
    let mut card_ids: Vec<String> = CARDS.iter().map(|c| parse_card(c).unwrap().id.to_string()).collect();
    card_ids.sort();
    assert_eq!(card_ids, row_algs);
}
