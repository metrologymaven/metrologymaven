//! Acceptance tests AC-1..AC-5 for `KRN.CONS.OPS.TABLE` (`fid_construct::ops_table`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use fid_construct::contract::{
    run, ConstructError, ConstructParams, Construction, ElementGeom, ElementId, Evaluation, InputKind, Inputs,
    QuantityKind, Scalar,
};
use fid_construct::ops_intlin::*;
use fid_construct::ops_intquad::*;
use fid_construct::ops_mid::{
    BisectLines, BisectPlanes, MidDiagnostics, MidpointPoints, SymmetryCircles, SymmetryLines, SymmetryPlanes,
};
use fid_construct::ops_offs::*;
use fid_construct::ops_proj::*;
use fid_construct::ops_table::{
    command_rows, construct, construct_toward, lookup, rows_for, table_digest, table_json, Diagnostics, Op, OpsError,
    TableKind, SUPPORT,
};
use fid_fit::contract::{FittedFeature, Primitive};
use fid_kci::parse_card;
use fid_types::CommandId;

const TABLE: &str = include_str!("../../../fixtures/cons/ops-table-v1/table.json");
const TABLE_SHA: &str = include_str!("../../../fixtures/cons/ops-table-v1/table.sha256");
const COMMANDS: &str = include_str!("../../../fixtures/cons/ops-table-v1/commands.jsonl");
const CASES: &str = include_str!("../../../fixtures/cons/ops-table-v1/cases.tsv");

/// The sources that implement the operations.
const SOURCES: [&str; 5] = [
    include_str!("../src/ops_intlin.rs"),
    include_str!("../src/ops_intquad.rs"),
    include_str!("../src/ops_proj.rs"),
    include_str!("../src/ops_offs.rs"),
    include_str!("../src/ops_mid.rs"),
];

const CARDS: [&str; 27] = [
    include_str!("../cards/construct.bisect.lines@1.0.0.toml"),
    include_str!("../cards/construct.bisect.planes@1.0.0.toml"),
    include_str!("../cards/construct.intersect.circle_circle@1.0.0.toml"),
    include_str!("../cards/construct.intersect.line_cone@1.0.0.toml"),
    include_str!("../cards/construct.intersect.line_cylinder@1.0.0.toml"),
    include_str!("../cards/construct.intersect.line_line@1.0.0.toml"),
    include_str!("../cards/construct.intersect.line_plane@1.0.0.toml"),
    include_str!("../cards/construct.intersect.line_sphere@1.0.0.toml"),
    include_str!("../cards/construct.intersect.plane3@1.0.0.toml"),
    include_str!("../cards/construct.intersect.plane_cone@1.0.0.toml"),
    include_str!("../cards/construct.intersect.plane_cylinder@1.0.0.toml"),
    include_str!("../cards/construct.intersect.plane_plane@1.0.0.toml"),
    include_str!("../cards/construct.intersect.plane_sphere@1.0.0.toml"),
    include_str!("../cards/construct.intersect.sphere_sphere@1.0.0.toml"),
    include_str!("../cards/construct.midpoint.points@1.0.0.toml"),
    include_str!("../cards/construct.offset.circle_axial@1.0.0.toml"),
    include_str!("../cards/construct.offset.circle_radial@1.0.0.toml"),
    include_str!("../cards/construct.offset.line_dir@1.0.0.toml"),
    include_str!("../cards/construct.offset.plane_normal@1.0.0.toml"),
    include_str!("../cards/construct.offset.point_dir@1.0.0.toml"),
    include_str!("../cards/construct.project.circle_plane@1.0.0.toml"),
    include_str!("../cards/construct.project.line_plane@1.0.0.toml"),
    include_str!("../cards/construct.project.point_line@1.0.0.toml"),
    include_str!("../cards/construct.project.point_plane@1.0.0.toml"),
    include_str!("../cards/construct.symmetry.circles@1.0.0.toml"),
    include_str!("../cards/construct.symmetry.lines@1.0.0.toml"),
    include_str!("../cards/construct.symmetry.planes@1.0.0.toml"),
];

type Input = (ElementId, ElementGeom<'static>);

fn id(n: usize) -> ElementId {
    ElementId::parse(&format!("00000000-0000-7000-8000-{n:012}")).unwrap()
}

fn params() -> ConstructParams {
    ConstructParams::new(1e-6, 1e-7).unwrap()
}

fn feature(text: &str) -> FittedFeature {
    let mut words = text.split_whitespace();
    let kind = Primitive::parse(words.next().unwrap()).unwrap();
    let x: Vec<f64> = words.map(|w| w.parse().unwrap()).collect();
    let v = |i: usize| [x[i], x[i + 1], x[i + 2]];
    match kind {
        Primitive::Point => FittedFeature::Point { c: v(0) },
        Primitive::Line2 => FittedFeature::Line2 { p: [x[0], x[1]], d: [x[2], x[3]] },
        Primitive::Line3 => FittedFeature::Line3 { p: v(0), d: v(3) },
        Primitive::Plane => FittedFeature::Plane { p: v(0), n: v(3) },
        Primitive::Circle2 => FittedFeature::Circle2 { c: [x[0], x[1]], r: x[2] },
        Primitive::Circle3 => FittedFeature::Circle3 { c: v(0), n: v(3), r: x[6] },
        Primitive::Sphere => FittedFeature::Sphere { c: v(0), r: x[3] },
        Primitive::Cylinder => FittedFeature::Cylinder { p: v(0), d: v(3), r: x[6] },
        Primitive::Cone => FittedFeature::Cone { apex: v(0), d: v(3), half_angle: x[6] },
        other => panic!("{}", other.slug()),
    }
}

fn inputs(text: &str) -> Vec<Input> {
    text.split("; ").enumerate().map(|(i, t)| (id(i + 1), ElementGeom::Feature(feature(t)))).collect()
}

/// One call of the fixture.
struct Case {
    op: Op,
    variant: Option<&'static str>,
    inputs: Vec<Input>,
    params: ConstructParams,
    algorithm: &'static str,
    swapped: bool,
}

fn cases() -> Vec<Case> {
    let parse = |line: &'static str| {
        let f: Vec<&'static str> = line.split('\t').collect();
        let op = Op::ALL.into_iter().find(|o| o.as_str() == f[0]).unwrap();
        let params = match f[3].split_once('=') {
            None => params(),
            Some((name, value)) => {
                let spec = SUPPORT.iter().flat_map(|r| r.params).find(|p| p.name == name).unwrap();
                params().with(spec.name, spec.kind, value.parse().unwrap()).unwrap()
            }
        };
        let variant = Some(f[1]).filter(|v| *v != "-");
        Case { op, variant, inputs: inputs(f[2]), params, algorithm: f[4], swapped: f[5] == "yes" }
    };
    CASES.lines().filter(|l| !l.starts_with('#')).map(parse).collect()
}

/// Calls the algorithm itself, with the inputs in its order.
fn direct(algorithm: &str, inputs: &[Input], params: &ConstructParams) -> Result<Evaluation, ConstructError> {
    let ids: Vec<ElementId> = inputs.iter().map(|i| i.0).collect();
    let geoms: Vec<ElementGeom<'_>> = inputs.iter().map(|i| i.1.clone()).collect();
    macro_rules! two {
        ($t:path) => {
            Box::new(<$t>::new(ids[0], ids[1]).unwrap())
        };
    }
    let c: Box<dyn Construction> = match algorithm.strip_prefix("construct.").unwrap().strip_suffix("@1.0.0").unwrap() {
        "bisect.lines" => two!(BisectLines),
        "bisect.planes" => two!(BisectPlanes),
        "intersect.circle_circle" => two!(IntersectCircleCircle),
        "intersect.line_cone" => two!(IntersectLineCone),
        "intersect.line_cylinder" => two!(IntersectLineCylinder),
        "intersect.line_line" => two!(IntersectLineLine),
        "intersect.line_plane" => two!(IntersectLinePlane),
        "intersect.line_sphere" => two!(IntersectLineSphere),
        "intersect.plane3" => Box::new(IntersectPlane3::new(ids[0], ids[1], ids[2]).unwrap()),
        "intersect.plane_cone" => two!(IntersectPlaneCone),
        "intersect.plane_cylinder" => two!(IntersectPlaneCylinder),
        "intersect.plane_plane" => two!(IntersectPlanePlane),
        "intersect.plane_sphere" => two!(IntersectPlaneSphere),
        "intersect.sphere_sphere" => two!(IntersectSphereSphere),
        "midpoint.points" => two!(MidpointPoints),
        "offset.circle_axial" => Box::new(OffsetCircleAxial::new(ids[0]).unwrap()),
        "offset.circle_radial" => Box::new(OffsetCircleRadial::new(ids[0]).unwrap()),
        "offset.line_dir" => two!(OffsetLineDir),
        "offset.plane_normal" => Box::new(OffsetPlaneNormal::new(ids[0]).unwrap()),
        "offset.point_dir" => two!(OffsetPointDir),
        "project.circle_plane" => two!(ProjectCirclePlane),
        "project.line_plane" => two!(ProjectLinePlane),
        "project.point_line" => two!(ProjectPointLine),
        "project.point_plane" => two!(ProjectPointPlane),
        "symmetry.circles" => two!(SymmetryCircles),
        "symmetry.lines" => two!(SymmetryLines),
        "symmetry.planes" => two!(SymmetryPlanes),
        other => panic!("{other}"),
    };
    run(c.as_ref(), &geoms, params)
}

/// What the algorithm itself reports: its diagnostics, or the gap of its error.
fn measured(algorithm: &str, inputs: &[Input], params: &ConstructParams) -> Result<Diagnostics, Option<f64>> {
    let ids: Vec<ElementId> = inputs.iter().map(|i| i.0).collect();
    let geoms: Vec<ElementGeom<'_>> = inputs.iter().map(|i| i.1.clone()).collect();
    let none = Diagnostics::default();
    macro_rules! ask {
        ($t:path, [$($i:literal),+], $seen:expr, $gap:expr) => {{
            let c = <$t>::new($(ids[$i]),+).unwrap();
            let decl = c.declare(params);
            let bound = Inputs::bind(&decl, &geoms).unwrap();
            c.evaluate_with_diagnostics(&bound, params).map(|(_, d)| $seen(d)).map_err($gap)
        }};
    }
    macro_rules! angle {
        ($t:path, $i:tt) => {
            ask!($t, $i, |d: AngleDiagnostics| Diagnostics { angle: Some(d.angle), ..none }, |_| None)
        };
    }
    macro_rules! between {
        ($t:path) => {{
            let seen = |d: MidDiagnostics| Diagnostics {
                angle: Some(d.angle),
                skew_distance: d.skew_distance,
                axis_distance: d.axis_distance,
                ..none
            };
            ask!($t, [0, 1], seen, |_| None)
        }};
    }
    macro_rules! margin {
        ($t:path) => {
            ask!(
                $t,
                [0, 1],
                |d: IntQuadOutcome| Diagnostics {
                    tangency_margin: d.tangency_margin,
                    angle_to_normal: d.angle_to_normal,
                    ..none
                },
                |e| e.gap
            )
        };
    }
    macro_rules! distance {
        ($t:path) => {{
            let seen = |d: ProjectionDiagnostics| Diagnostics {
                signed_distance: Some(d.signed_distance),
                angle_to_normal: d.angle,
                ..none
            };
            ask!($t, [0, 1], seen, |_| None)
        }};
    }
    match algorithm.strip_prefix("construct.").unwrap().strip_suffix("@1.0.0").unwrap() {
        "intersect.line_line" => {
            let seen = |d: LineLineDiagnostics| Diagnostics {
                skew_distance: Some(d.skew_distance),
                angle: Some(d.angle),
                ..none
            };
            ask!(IntersectLineLine, [0, 1], seen, |_| None)
        }
        "intersect.line_plane" => angle!(IntersectLinePlane, [0, 1]),
        "intersect.plane_plane" => angle!(IntersectPlanePlane, [0, 1]),
        "intersect.plane3" => angle!(IntersectPlane3, [0, 1, 2]),
        "intersect.circle_circle" => margin!(IntersectCircleCircle),
        "intersect.line_cone" => margin!(IntersectLineCone),
        "intersect.line_cylinder" => margin!(IntersectLineCylinder),
        "intersect.line_sphere" => margin!(IntersectLineSphere),
        "intersect.plane_cone" => margin!(IntersectPlaneCone),
        "intersect.plane_cylinder" => margin!(IntersectPlaneCylinder),
        "intersect.plane_sphere" => margin!(IntersectPlaneSphere),
        "intersect.sphere_sphere" => margin!(IntersectSphereSphere),
        "project.circle_plane" => distance!(ProjectCirclePlane),
        "project.line_plane" => distance!(ProjectLinePlane),
        "project.point_line" => distance!(ProjectPointLine),
        "project.point_plane" => distance!(ProjectPointPlane),
        "bisect.lines" => between!(BisectLines),
        "bisect.planes" => between!(BisectPlanes),
        "symmetry.circles" => between!(SymmetryCircles),
        "symmetry.lines" => between!(SymmetryLines),
        "symmetry.planes" => between!(SymmetryPlanes),
        _ => Ok(none),
    }
}

/// A valid feature of each primitive, one of them not of use to any operation.
fn one_of_each() -> Vec<FittedFeature> {
    let (c, n, d) = ([0.001, 0.002, 0.003], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let all = vec![
        FittedFeature::Point { c },
        FittedFeature::Line2 { p: [0.0, 0.0], d: [1.0, 0.0] },
        FittedFeature::Line3 { p: c, d },
        FittedFeature::Plane { p: c, n },
        FittedFeature::Circle2 { c: [0.0, 0.0], r: 0.01 },
        FittedFeature::Circle3 { c, n, r: 0.01 },
        FittedFeature::Sphere { c, r: 0.01 },
        FittedFeature::Cylinder { p: c, d, r: 0.01 },
        FittedFeature::Cone { apex: c, d, half_angle: 0.4 },
        FittedFeature::Torus { c, n, major_r: 0.02, minor_r: 0.01 },
        FittedFeature::Slot { c, n, d, length: 0.02, width: 0.01 },
        FittedFeature::Rectangle { c, n, d, length: 0.02, width: 0.01 },
        FittedFeature::Ellipse { c, n, d, a: 0.02, b: 0.01 },
        FittedFeature::Paraboloid { apex: c, d, focal: 0.01 },
        FittedFeature::Polyline { vertices: vec![[0.0; 3], d] },
        FittedFeature::Spline { degree: 1, knots: vec![0.0, 0.0, 1.0, 1.0], control: vec![[0.0; 3], d] },
    ];
    assert_eq!(all.iter().map(|f| f.primitive()).collect::<Vec<_>>(), Primitive::ALL);
    all
}

/// REQ-001: the table is the one of the specs, byte for byte, and strictly ascending.
#[test]
fn the_table_is_the_one_of_the_specs() {
    assert_eq!(String::from_utf8(table_json()).unwrap(), TABLE);
    assert_eq!(table_digest().as_str(), TABLE_SHA.trim());
    assert!(SUPPORT.windows(2).all(|w| (w[0].op, w[0].kinds, w[0].algorithm) < (w[1].op, w[1].kinds, w[1].algorithm)));
    for row in SUPPORT {
        let two_kinds = row.kinds.len() == 2 && row.kinds[0] != row.kinds[1];
        assert_eq!(row.symmetric, row.op == Op::Intersect && two_kinds, "{}", row.algorithm);
        for p in row.params {
            assert_eq!(p.choice("no such choice"), None);
            assert!(p.choices.iter().all(|(n, v)| p.choice(n) == Some(*v)));
        }
    }
}

/// AC-1 and AC-2: every row runs its algorithm and gives what a direct call gives, bit for bit.
#[test]
fn each_row_runs_its_algorithm() {
    let cases = cases();
    let mut seen = BTreeSet::new();
    for case in &cases {
        let got = construct(case.op, &case.inputs, case.variant, &case.params).unwrap();
        assert_eq!(got.swapped, case.swapped, "{}", case.algorithm);
        let mut ordered = case.inputs.clone();
        if case.swapped {
            ordered.reverse();
        }
        let want = direct(case.algorithm, &ordered, &case.params).unwrap();
        assert_eq!(got.evaluation.decl().algorithm().to_string(), case.algorithm);
        assert_eq!(got.evaluation.decl().canonical_bytes(), want.decl().canonical_bytes(), "{}", case.algorithm);
        assert_eq!(got.evaluation.output().canonical_bytes(), want.output().canonical_bytes(), "{}", case.algorithm);
        assert_eq!(Ok(got.diagnostics), measured(case.algorithm, &ordered, &case.params), "{}", case.algorithm);
        let silent = ["midpoint", "offset"].contains(&case.op.as_str());
        assert_eq!(got.diagnostics == Diagnostics::default(), silent, "{}", case.algorithm);

        // The event names the algorithm, and holds the inputs in the order it got them.
        let command = CommandId::parse(case.op.command()).unwrap();
        let event = got.evaluation.event(&command).unwrap();
        assert_eq!(event.event_type(), case.op.command());
        assert_eq!(event.algorithm().to_string(), case.algorithm);
        let ids: Vec<ElementId> = ordered.iter().map(|i| i.0).collect();
        assert_eq!(event.inputs().iter().map(|r| r.id()).collect::<Vec<_>>(), ids);

        // AC-5: the same call gives the same event.
        let again = construct(case.op, &case.inputs, case.variant, &case.params).unwrap();
        assert_eq!(again.evaluation.event(&command).unwrap().payload_bytes(), event.payload_bytes());

        let kinds: Vec<InputKind> = case.inputs.iter().map(|i| i.1.kind()).collect();
        let (row, _) = lookup(case.op, &kinds, case.variant).unwrap();
        seen.insert((row.op, row.kinds, row.algorithm));
    }
    assert_eq!(seen.len(), SUPPORT.len());
}

/// The stored direction of a feature that has one.
fn direction(g: &ElementGeom<'_>) -> [f64; 3] {
    match g {
        ElementGeom::Feature(FittedFeature::Line3 { d, .. }) => *d,
        ElementGeom::Feature(FittedFeature::Plane { n, .. } | FittedFeature::Circle3 { n, .. }) => *n,
        _ => panic!("no direction"),
    }
}

/// `params` with the opposite distance or the other branch.
fn opposite(params: &ConstructParams) -> ConstructParams {
    let mut out = ConstructParams::new(params.angular_threshold(), params.distance_threshold()).unwrap();
    for (name, kind, value) in params.values() {
        let value = if name == "distance" { -value } else { 1.0 - value };
        out = out.with(name, kind, value).unwrap();
    }
    out
}

/// REQ-008: for each row, the caller's direction decides where a stored direction would, and is
/// refused where none does.
#[test]
fn a_caller_can_name_the_side() {
    let invalid = |e: OpsError| e == ConstructError::InvalidParams { field: "toward" }.into();
    let mut decided = BTreeSet::new();
    for case in cases() {
        let name = case.algorithm;
        let call = |params: &ConstructParams, toward: Option<[f64; 3]>| {
            construct_toward(case.op, &case.inputs, case.variant, params, toward)
        };
        let plain = construct(case.op, &case.inputs, case.variant, &case.params).unwrap();
        let kinds: Vec<InputKind> = case.inputs.iter().map(|i| i.1.kind()).collect();
        let (row, _) = lookup(case.op, &kinds, case.variant).unwrap();
        let Some(at) = row.direction_input() else {
            if case.op == Op::Bisect {
                // The case names the branch, and a direction beside it would be a second answer.
                let both = ConstructError::InvalidParams { field: "branch" };
                assert_eq!(call(&case.params, Some([0.0, 0.0, 1.0])), Err(both.into()), "{name}");
                assert_eq!(call(&case.params, None), Ok((plain, false)), "{name}");
                continue;
            }
            assert!(invalid(call(&case.params, Some([0.0, 0.0, 1.0])).unwrap_err()), "{name}");
            let mut expected = plain;
            if case.op == Op::Project {
                // Onto a line: there is no side, and so never a sign.
                expected.diagnostics.distance = expected.diagnostics.signed_distance.take();
            }
            assert_eq!(call(&case.params, None), Ok((expected, false)), "{name}");
            continue;
        };
        decided.insert(name);
        let d = direction(&case.inputs[if case.swapped { 1 - at } else { at }].1);
        // The fixture has directions whose first component is positive or 0, as they are stored.
        assert!(d[0] > 0.0 || (d[0] == 0.0 && d[2] > 0.0), "{name}");
        assert_eq!(call(&case.params, Some(d.map(|x| x * 3.0))), Ok((plain.clone(), false)), "{name}");
        let back = Some(d.map(|x| -x));
        let Ok((turned, true)) = call(&case.params, back) else { panic!("{name}") };
        if case.op == Op::Project {
            // Without a direction there is a distance, and no sign that noise could have chosen.
            let (unnamed, reversed) = call(&case.params, None).unwrap();
            let mut expected = plain.clone();
            expected.diagnostics.distance = plain.diagnostics.signed_distance.map(f64::abs);
            expected.diagnostics.signed_distance = None;
            assert_eq!((unnamed, reversed), (expected, false), "{name}");
            assert_eq!(turned.evaluation, plain.evaluation, "{name}");
            let distance = |c: &fid_construct::ops_table::Constructed| c.diagnostics.signed_distance.unwrap();
            assert!(distance(&turned) == -distance(&plain) && distance(&plain) != 0.0, "{name}");
            assert_eq!(turned.diagnostics.angle_to_normal, plain.diagnostics.angle_to_normal, "{name}");
        } else {
            let missing = ConstructError::MissingParam { name: "toward" };
            assert_eq!(call(&case.params, None), Err(missing.into()), "{name}");
            let other = construct(case.op, &case.inputs, case.variant, &opposite(&case.params)).unwrap();
            assert_eq!(turned, other, "{name}");
            assert_ne!(turned.evaluation.output(), plain.evaluation.output(), "{name}");
        }
        for bad in [[0.0; 3], [f64::NAN, 0.0, 1.0], [f64::INFINITY, 0.0, 0.0]] {
            assert!(invalid(call(&case.params, Some(bad)).unwrap_err()), "{name}");
        }
    }
    let of = |names: &[&str]| names.iter().map(|n| format!("construct.{n}@1.0.0")).collect::<BTreeSet<_>>();
    assert_eq!(
        decided.iter().map(ToString::to_string).collect::<BTreeSet<_>>(),
        of(&[
            "intersect.circle_circle",
            "intersect.line_cylinder",
            "intersect.line_sphere",
            "offset.circle_axial",
            "offset.line_dir",
            "offset.plane_normal",
            "offset.point_dir",
            "project.circle_plane",
            "project.line_plane",
            "project.point_plane",
        ])
    );
}

/// REQ-008: what the option is for. The same slope measured twice, with noise of 1e-9 in its normal,
/// is stored with opposite normals where the sign rule turns over: at 0.4375 in z (D-098). "5 mm up" is 5 mm
/// up for both.
#[test]
fn noise_does_not_choose_the_side() {
    let up = Some([0.0, 0.0, 1.0]);
    let slope = [-(1.0 - 0.4375 * 0.4375_f64).sqrt(), 0.0, 0.4375];
    let offset = ConstructParams::new(1e-6, 1e-9).unwrap().with("distance", QuantityKind::Length, 0.005).unwrap();
    let ramp = |noise: f64| format!("plane 0 0 0 {} 0 {}", slope[0], slope[2] + noise);
    let floor = |noise: f64| inputs(&format!("plane 0 0 0 {noise} 0 1"));
    let height = |c: &Evaluation| match c.output().as_feature().unwrap() {
        FittedFeature::Plane { p, .. } => p[0] * slope[0] + p[2] * slope[2],
        _ => panic!(),
    };
    for (noise, away) in [(1e-9, false), (-1e-9, true)] {
        let (made, reversed) = construct_toward(Op::Offset, &inputs(&ramp(noise)), None, &offset, up).unwrap();
        assert!(reversed == away && (height(&made.evaluation) - 0.005).abs() < 1e-12, "{noise}");
        let plain = construct(Op::Offset, &inputs(&ramp(noise)), None, &offset).unwrap();
        assert_eq!(height(&plain.evaluation) < 0.0, away, "{noise}");
        // A point 3 mm above it.
        let mut pair = inputs(&format!("point {} 0 {}; {}", 0.003 * slope[0], 0.003 * slope[2], ramp(noise)));
        let none = ConstructParams::new(1e-6, 1e-9).unwrap();
        let (made, _) = construct_toward(Op::Project, &pair, None, &none, up).unwrap();
        assert!((made.diagnostics.signed_distance.unwrap() - 0.003).abs() < 1e-12, "{noise}");
        pair.reverse();
        assert!(construct_toward(Op::Project, &pair, None, &none, up).is_err());
    }
    // Nearly square to the normal, a direction does not name a side.
    for (tilt, good) in [(0.099_f64, false), (0.101, true), (-0.099, false), (-0.101, true)] {
        let got = construct_toward(Op::Offset, &floor(0.0), None, &offset, Some([1.0, 0.0, tilt.tan()]));
        assert_eq!(got.is_ok(), good, "{tilt}");
        assert!(got.is_err() || got.unwrap().1 == (tilt < 0.0));
    }
}

fn at(c: &Evaluation) -> ([f64; 3], [f64; 3]) {
    match c.output().as_feature().unwrap() {
        FittedFeature::Plane { p, n } => (*p, *n),
        FittedFeature::Line3 { p, d } => (*p, *d),
        FittedFeature::Point { c } => (*c, [0.0; 3]),
        other => panic!("{other:?}"),
    }
}

/// Whether two directions are the same up to their sign, to 1e-3.
fn along(a: [f64; 3], b: [f64; 3]) -> bool {
    let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    (dot(a, b).abs() / (dot(a, a) * dot(b, b)).sqrt() - 1.0).abs() < 1e-6
}

/// REQ-009, REQ-010: the two planes that halve the angles of a square corner. Which one is `acute`
/// is noise, so the caller names the one that he means by a direction that runs in it.
#[test]
fn a_square_corner_needs_a_direction() {
    let branch = |x: f64| params().with("branch", QuantityKind::Count, x).unwrap();
    for noise in [1e-4, -1e-4, 0.0] {
        for (kind, rest) in [("plane", "0 0 0"), ("line3", "0 0 0")] {
            let corner = inputs(&format!("{kind} {rest} 0 0 1; {kind} {rest} 1 0 {noise}"));
            for b in [0.0, 1.0] {
                let error = construct_toward(Op::Bisect, &corner, None, &branch(b), None).unwrap_err();
                assert_eq!(error, ConstructError::MissingParam { name: "toward" }.into(), "{kind} {noise}");
            }
            for toward in [[1.0, 0.0, 1.0], [1.0, 0.0, -1.0], [-2.0, 0.0, -2.5], [1.0, 0.0, 0.08]] {
                let made = construct_toward(Op::Bisect, &corner, None, &params(), Some(toward)).unwrap();
                assert!(!made.1);
                let same_side = toward[0] * toward[2] > 0.0;
                let runs = if same_side { [1.0, 0.0, 1.0] } else { [1.0, 0.0, -1.0] };
                let square_to_it = if same_side { [1.0, 0.0, -1.0] } else { [1.0, 0.0, 1.0] };
                let expected = if kind == "plane" { square_to_it } else { runs };
                assert!(along(at(&made.0.evaluation).1, expected), "{kind} {noise} {toward:?}");
                let angle = made.0.diagnostics.angle.unwrap();
                assert!((angle - core::f64::consts::FRAC_PI_2).abs() < 1.1e-4, "{angle}");
            }
            // Along the edge, along one of the two, or no direction at all.
            for bad in [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.06], [0.0; 3]] {
                let error = construct_toward(Op::Bisect, &corner, None, &params(), Some(bad)).unwrap_err();
                assert_eq!(error, ConstructError::InvalidParams { field: "toward" }.into(), "{kind} {bad:?}");
            }
        }
        // The symmetry plane of features that cross is the acute one. It has no direction to ask for.
        let corner = inputs(&format!("plane 0 0 0 0 0 1; plane 0 0 0 1 0 {noise}"));
        let allowed = params().with("allow_intersecting", QuantityKind::Count, 1.0).unwrap();
        let error = construct_toward(Op::Symmetry, &corner, None, &allowed, None).unwrap_err();
        assert_eq!(error, ConstructError::InvalidParams { field: "allow_intersecting" }.into());
        // Without the permission, crossing is what is wrong and not the permission.
        let error = construct_toward(Op::Symmetry, &corner, None, &params(), None).unwrap_err();
        assert_eq!(error.code(), "ill_conditioned", "{error}");
    }
    // 0.01 rad from square is where the names begin to mean something.
    for (off, good) in [(0.0099_f64, false), (0.0101, true), (-0.0099, false), (-0.0101, true)] {
        let corner = inputs(&format!("plane 0 0 0 0 0 1; plane 0 0 0 1 0 {}", off.tan()));
        let got = construct_toward(Op::Bisect, &corner, None, &branch(0.0), None);
        assert_eq!(got.is_ok(), good, "{off}");
    }
    // Without a name or a direction, and for parallel planes.
    let corner = inputs("plane 0 0 0 0 0 1; plane 0 0 0 0.8 0 0.6");
    let error = construct_toward(Op::Bisect, &corner, None, &params(), None).unwrap_err();
    assert_eq!(error, ConstructError::MissingParam { name: "branch" }.into());
    let parallel = inputs("plane 0 0 0 0 0 1; plane 0 0 0.01 0 0 1");
    let error = construct_toward(Op::Bisect, &parallel, None, &params(), Some([1.0, 0.0, 1.0])).unwrap_err();
    assert_eq!(error.undefined_reason(), Some("parallel"));
}

/// The bisector by its angle: planes 53.13 degrees apart, worked out by hand.
#[test]
fn acute_and_obtuse_are_what_they_are_called() {
    let ramp = inputs("plane 0 0 0 0 0 1; plane 0.02 0 0 0.8 0 0.6");
    // The normals (0, 0, 1) and (0.8, 0, 0.6) add up to (1, 0, 2) times 0.8, and differ by (2, 0, -1) times 0.4.
    for (branch, normal, toward) in [(0.0, [1.0, 0.0, 2.0], [2.0, 0.0, -1.0]), (1.0, [2.0, 0.0, -1.0], [1.0, 0.0, 2.0])]
    {
        let named = params().with("branch", QuantityKind::Count, branch).unwrap();
        let (by_name, _) = construct_toward(Op::Bisect, &ramp, None, &named, None).unwrap();
        let (p, n) = at(&by_name.evaluation);
        assert!(along(n, normal), "{n:?}");
        // The edge of the two runs through (0.02, y, 0), and so does the bisector.
        assert!(((p[0] - 0.02) * n[0] + p[2] * n[2]).abs() < 1e-15, "{p:?}");
        assert!((by_name.diagnostics.angle.unwrap() - 0.8_f64.asin()).abs() < 1e-15);
        let (by_direction, _) = construct_toward(Op::Bisect, &ramp, None, &params(), Some(toward)).unwrap();
        assert_eq!(by_direction.evaluation.output(), by_name.evaluation.output());
    }
}

/// What the accepted deviations were: a caller who widens a threshold finds them beside the result.
#[test]
fn a_symmetry_says_how_far_apart_its_features_are() {
    let wide = ConstructParams::new(0.1, 0.001).unwrap();
    let tilted = format!("{} 0 {}", 0.05_f64.sin(), 0.05_f64.cos());
    let near = |got: Option<f64>, want: f64| assert!((got.unwrap() - want).abs() < 1e-12, "{got:?} {want}");
    let planes = inputs(&format!("plane 0 0 0 0 0 1; plane 0 0 0.01 {tilted}"));
    let d = construct(Op::Symmetry, &planes, None, &wide).unwrap().diagnostics;
    near(d.angle, 0.05);
    assert_eq!((d.skew_distance, d.axis_distance), (None, None));
    // The axes are parallel, 0.3 mm and 0.4 mm apart in x and y.
    let d = inputs("circle3 0 0 0 0 0 1 0.02; circle3 0.0003 0.0004 0.01 0 0 1 0.03");
    let d = construct(Op::Symmetry, &d, None, &wide).unwrap().diagnostics;
    near(d.angle, 0.0);
    near(d.axis_distance, 0.0005);
    // Lines that cross at a distance of 2 mm.
    let skew = inputs("line3 0 0 0 1 0 0; line3 0 0 0.002 0.6 0.8 0");
    let branch = params().with("branch", QuantityKind::Count, 0.0).unwrap();
    near(construct(Op::Bisect, &skew, None, &branch).unwrap().diagnostics.skew_distance, 0.002);
    let allowed = params().with("allow_intersecting", QuantityKind::Count, 1.0).unwrap();
    near(construct(Op::Symmetry, &skew, None, &allowed).unwrap().diagnostics.skew_distance, 0.002);
    // The distance is the shortest one, wherever the stored points are on their lines.
    let slid = inputs("line3 0.5 0 0 1 0 0; line3 -0.6 -0.8 0.002 0.6 0.8 0");
    near(construct(Op::Bisect, &slid, None, &branch).unwrap().diagnostics.skew_distance, 0.002);
    near(construct(Op::Symmetry, &slid, None, &allowed).unwrap().diagnostics.skew_distance, 0.002);
}

/// Moved along itself, a line would stay where it is.
#[test]
fn a_line_does_not_move_along_itself() {
    let offset = ConstructParams::new(1e-3, 1e-9).unwrap().with("distance", QuantityKind::Length, 0.005).unwrap();
    let up = |text: &str| construct_toward(Op::Offset, &inputs(text), None, &offset, Some([0.0, 0.0, 1.0]));
    let line = "line3 0 0 0 0 0 1";
    assert_eq!(up(&format!("{line}; line3 1 0 0 0 0 1")).unwrap_err().undefined_reason(), Some("parallel"));
    assert_eq!(up(&format!("{line}; plane 1 0 0 0.0009 0 1")).unwrap_err().code(), "ill_conditioned");
    assert!(up(&format!("{line}; plane 1 0 0 0.0011 0 1")).is_ok());
    // Along a slope it moves by the distance along the slope, and so by less across.
    let made = up("line3 0 0 0 1 0 0; line3 0 0 0 0.6 0 0.8").unwrap().0;
    assert!((at(&made.evaluation).0[2] - 0.004).abs() < 1e-15);
}

/// REQ-008: two circles in one plane, measured with noise that stores their normals with opposite
/// signs. The first of them decides on which side the points lie, and either order of the branches.
#[test]
fn the_first_of_two_circles_gives_the_side() {
    let wide = ConstructParams::new(1e-3, 1e-6).unwrap();
    // The plane contains x; its normal is where the sign rule turns over (D-098).
    let n = [0.0, -(1.0 - 0.4375 * 0.4375_f64).sqrt(), 0.4375];
    let circle = |x: f64, noise: f64| format!("circle3 {x} 0 0 0 {} {} 0.005", n[1], n[2] + noise);
    let circles = format!("{}; {}", circle(0.0, 1e-7), circle(0.006, -1e-7));
    let turned = format!("{}; {}", circle(0.0, -1e-7), circle(0.006, 1e-7));
    // To the left of x when seen from the side that n names.
    let left = [0.0, -n[2], n[1]];
    let y = |c: &Evaluation| at(c).0[1] * left[1] + at(c).0[2] * left[2];
    for (text, away) in [(&circles, false), (&turned, true)] {
        // From above, the second point lies to the left of the way from the first centre: y = 4 mm.
        for (branch, want) in [(BRANCH_FIRST, 0.004), (BRANCH_SECOND, -0.004)] {
            let named = wide.clone().with("branch", QuantityKind::Count, branch).unwrap();
            let call = |z| construct_toward(Op::Intersect, &inputs(text), None, &named, Some([0.0, 0.0, z])).unwrap();
            let (made, reversed) = call(1.0);
            assert!(reversed == away && (y(&made.evaluation) - want).abs() < 1e-8, "{text} {branch}");
            let (made, reversed) = call(-1.0);
            assert!(reversed != away && (y(&made.evaluation) + want).abs() < 1e-8, "{text} {branch}");
        }
    }
}

/// REQ-002 and AC-3: every combination of primitives that no row lists is unsupported, in every
/// operation, and what a row lists does not fail for its kinds.
#[test]
fn only_what_the_table_lists_is_supported() {
    let all = one_of_each();
    let geom = |f: &FittedFeature, n: usize| (id(n), ElementGeom::Feature(f.clone()));
    let mut calls: Vec<Vec<Input>> = all.iter().map(|f| vec![geom(f, 1)]).collect();
    for a in &all {
        for b in &all {
            calls.push(vec![geom(a, 1), geom(b, 2)]);
            calls.push(vec![geom(a, 1), geom(b, 2), geom(&all[3], 3)]);
        }
    }
    let mut supported = 0;
    for op in Op::ALL {
        for call in &calls {
            let kinds: Vec<InputKind> = call.iter().map(|i| i.1.kind()).collect();
            let listed = SUPPORT.iter().filter(|r| r.op == op).any(|r| {
                let fits = |order: &[InputKind]| {
                    order.len() == r.kinds.len()
                        && r.kinds.iter().zip(order).all(|(k, i)| matches!(i, InputKind::Feature(p) if k.accepts(*p)))
                };
                let mut turned = kinds.clone();
                turned.reverse();
                fits(&kinds) || (r.symmetric && fits(&turned))
            });
            let result = construct(op, call, None, &params());
            let refused =
                matches!(&result, Err(OpsError::UnsupportedPair { op: o, kinds: k }) if *o == op && *k == kinds);
            let count = matches!(&result, Err(OpsError::Construct { error: ConstructError::InputCount { .. }, .. }));
            assert_eq!(listed, !refused && !count, "{op:?} {kinds:?} {result:?}");
            supported += usize::from(listed);
            if listed {
                // The algorithm agrees with the table on the kinds.
                let (row, swapped) =
                    lookup(op, &kinds, None).or_else(|_| lookup(op, &kinds, Some("circle_axial"))).unwrap();
                let mut ordered = call.clone();
                if swapped {
                    ordered.reverse();
                }
                let mut given = params();
                for p in row.params {
                    given = given.with(p.name, p.kind, 0.0).unwrap();
                }
                let direct = direct(row.algorithm, &ordered, &given);
                assert!(!matches!(direct, Err(ConstructError::WrongInputKind { .. })), "{op:?} {kinds:?} {direct:?}");
            }
        }
    }
    // 2 bisect; 13 intersect of two (7 of them both ways) and 1 of three; 81 midpoints; 3 offsets of
    // one (2 rows are one circle) and 4 with a direction; 4 projections; 3 symmetry.
    assert_eq!(supported, 2 + 13 + 7 + 1 + 81 + 3 + 4 + 4 + 3);

    let point_and_sphere = inputs("point 0 0 0; sphere 1 0 0 0.5");
    let error = construct(Op::Bisect, &point_and_sphere, None, &params()).unwrap_err();
    assert_eq!((error.code(), error.undefined_reason()), ("undefined", Some("unsupported_pair")));
    assert_eq!(error.to_string(), "construct: undefined (unsupported_pair): bisect of feature point, feature sphere");
}

/// The midpoint takes what has one location, and no row leaves out a primitive that its algorithm takes.
#[test]
fn the_algorithms_take_no_other_kinds_than_the_table_says() {
    let all = one_of_each();
    let mut given = params();
    for (name, kind) in [("branch", QuantityKind::Count), ("distance", QuantityKind::Length)] {
        given = given.with(name, kind, 0.0).unwrap();
    }
    for algorithm in SUPPORT.iter().map(|r| r.algorithm).collect::<BTreeSet<_>>() {
        let rows: Vec<_> = SUPPORT.iter().filter(|r| r.algorithm == algorithm).collect();
        let count = rows[0].kinds.len();
        for a in &all {
            for b in &all {
                let mut call = vec![(id(1), ElementGeom::Feature(a.clone())), (id(2), ElementGeom::Feature(b.clone()))];
                call.resize(count, (id(3), ElementGeom::Feature(all[3].clone())));
                let takes = !matches!(direct(algorithm, &call, &given), Err(ConstructError::WrongInputKind { .. }));
                let kinds = [a.primitive(), b.primitive(), Primitive::Plane];
                let listed = rows.iter().any(|r| r.kinds.iter().zip(kinds).all(|(k, p)| k.accepts(p)));
                assert_eq!(takes, listed, "{algorithm} {kinds:?}");
            }
        }
    }
}

/// The order, the count, the variant and the parameters of a call.
#[test]
fn a_call_that_does_not_fit_is_refused() {
    let code = |op, text: &str, variant, p: &ConstructParams| construct(op, &inputs(text), variant, p).unwrap_err();
    let bare = params();
    let circle = "circle3 0 0 0 0 0 1 0.01";
    let distance = bare.clone().with(PARAM_DISTANCE, QuantityKind::Length, 0.002).unwrap();
    let first = bare.clone().with(PARAM_BRANCH, QuantityKind::Count, BRANCH_FIRST).unwrap();

    // Only an intersection may be asked for the other way round.
    let turned = code(Op::Project, "plane 0 0 0 0 0 1; point 0 0 1", None, &bare);
    assert_eq!(turned.undefined_reason(), Some("unsupported_pair"));
    let turned = code(Op::Offset, "plane 0 0 0 0 0 1; point 0 0 1", None, &distance);
    assert_eq!(turned.undefined_reason(), Some("unsupported_pair"));

    // A circle moves along its axis or grows: the caller says which.
    let missing = ConstructError::MissingParam { name: "variant" };
    assert_eq!(code(Op::Offset, circle, None, &distance), missing.into());
    for (variant, z, r) in [("circle_axial", 0.002, 0.01), ("circle_radial", 0.0, 0.012)] {
        let got = construct(Op::Offset, &inputs(circle), Some(variant), &distance).unwrap();
        let Some(FittedFeature::Circle3 { c, r: got_r, .. }) = got.evaluation.output().as_feature() else { panic!() };
        assert_eq!((c[2], *got_r), (z, r));
    }
    let wrong = ConstructError::InvalidParams { field: "variant" };
    assert_eq!(code(Op::Offset, circle, Some("plane_normal"), &distance), wrong.into());
    assert_eq!(code(Op::Offset, "circle2 0 0 0.01", Some("circle_axial"), &distance), wrong.into());
    assert_eq!(code(Op::Offset, circle, Some("circle_r"), &distance), wrong.into());
    let plane = "plane 0 0 0 0 0 1";
    assert!(construct(Op::Offset, &inputs(plane), Some("plane_normal"), &distance).is_ok());

    // A value that is needed, one that is not read, and one of another kind.
    let sphere = "line3 0 0 0 1 0 0; sphere 0 0 0 0.01";
    assert_eq!(code(Op::Intersect, sphere, None, &bare), ConstructError::MissingParam { name: "branch" }.into());
    let planes = "plane 0 0 0 0 0 1; plane 0 0 0 1 0 0";
    assert_eq!(code(Op::Intersect, planes, None, &first), ConstructError::InvalidParams { field: "branch" }.into());
    let angle = bare.clone().with(PARAM_BRANCH, QuantityKind::Angle, 0.0).unwrap();
    assert_eq!(code(Op::Intersect, sphere, None, &angle), ConstructError::InvalidParams { field: "branch" }.into());
    let third = bare.clone().with(PARAM_BRANCH, QuantityKind::Count, 2.0).unwrap();
    assert_eq!(code(Op::Intersect, sphere, None, &third), ConstructError::InvalidParams { field: "branch" }.into());

    // The branch of an oblique plane and a cylinder has no effect, but is one of its choices all the same.
    let oblique = "plane 0 0 0 0 0.6 0.8; cylinder 0 0 0 0 0 1 0.01";
    let free = construct(Op::Intersect, &inputs(oblique), None, &bare).unwrap();
    let held = construct(Op::Intersect, &inputs(oblique), None, &first).unwrap();
    assert_eq!(free.evaluation.output_digest(), held.evaluation.output_digest());
    assert_eq!(code(Op::Intersect, oblique, None, &third), ConstructError::InvalidParams { field: "branch" }.into());
    let parallel = "plane 0 0 0 0 1 0; cylinder 0 0 0 0 0 1 0.01";
    assert_eq!(code(Op::Intersect, parallel, None, &bare), ConstructError::MissingParam { name: "branch" }.into());

    // An error names the input as the caller counts, whichever way round the inputs go in.
    for (text, index) in [("sphere 0 0 0 -1; line3 0 0 0 1 0 0", 0), ("line3 0 0 0 1 0 0; sphere 0 0 0 -1", 1)] {
        let error = code(Op::Intersect, text, None, &first);
        let OpsError::Construct { error: ConstructError::InvalidFeature { index: Some(got), .. }, .. } = error else {
            panic!("{error}")
        };
        assert_eq!(got, index, "{text}");
    }

    // Too few, too many, and something that is no feature.
    let count = |expected, got| OpsError::from(ConstructError::InputCount { expected, got });
    assert_eq!(construct(Op::Intersect, &[], None, &bare).unwrap_err(), count(2, 0));
    assert_eq!(code(Op::Intersect, "plane 0 0 0 0 0 1", None, &bare), count(2, 1));
    assert_eq!(code(Op::Project, &format!("point 0 0 0; {planes}"), None, &bare), count(2, 3));
    assert_eq!(code(Op::Offset, &format!("point 0 0 0; {planes}"), None, &distance), count(2, 3));
    let scalar = Scalar::new(1.0, QuantityKind::Length).unwrap();
    let call = [(id(1), ElementGeom::Scalar(scalar)), (id(2), ElementGeom::Scalar(scalar))];
    let error = construct(Op::Midpoint, &call, None, &bare).unwrap_err();
    assert_eq!(error.undefined_reason(), Some("unsupported_pair"));
}

/// The measured values reach the caller, and so does the gap of inputs that do not meet.
#[test]
fn the_diagnostics_reach_the_caller() {
    let first = params().with(PARAM_BRANCH, QuantityKind::Count, BRANCH_FIRST).unwrap();
    let skew = inputs("line3 0 0 0 1 0 0; line3 0 0 0.0003 0 1 0");
    let d = construct(Op::Intersect, &skew, None, &params()).unwrap().diagnostics;
    assert!((d.skew_distance.unwrap() - 0.0003).abs() < 1e-15);
    assert!((d.angle.unwrap() - core::f64::consts::FRAC_PI_2).abs() < 1e-15);
    assert_eq!((d.tangency_margin, d.signed_distance), (None, None));

    let cut = inputs("sphere 0 0 0.008 0.01; line3 0 0 0 1 0 0");
    let d = construct(Op::Intersect, &cut, None, &first).unwrap().diagnostics;
    assert!((d.tangency_margin.unwrap() - 0.002).abs() < 1e-15);
    assert_eq!((d.angle, d.skew_distance, d.signed_distance), (None, None, None));

    // A plane 30 degrees from square to a cylinder, and one along it.
    let tilted = inputs(&format!("plane 0 0 0 0.5 0 {}; cylinder 0 0 0 0 0 1 0.01", 0.75_f64.sqrt()));
    let d = construct(Op::Intersect, &tilted, None, &params()).unwrap().diagnostics;
    assert!((d.angle_to_normal.unwrap() - core::f64::consts::FRAC_PI_6).abs() < 1e-15, "{d:?}");
    let along = inputs("plane 0.004 0 0 1 0 0; cylinder 0 0 0 0 0 1 0.01");
    let d = construct(Op::Intersect, &along, None, &first).unwrap().diagnostics;
    assert_eq!(d.angle_to_normal, Some(core::f64::consts::FRAC_PI_2));
    assert!((d.tangency_margin.unwrap() - 0.006).abs() < 1e-15, "{d:?}");

    let above = inputs("point 0 0 -0.005; plane 0 0 0 0 0 1");
    let d = construct(Op::Project, &above, None, &params()).unwrap().diagnostics;
    assert_eq!((d.signed_distance, d.angle_to_normal), (Some(-0.005), None));

    // A line at 30 degrees to the plane: that angle for the intersection, 60 to the normal for the projection.
    let slope = inputs("line3 0 0 0.004 0.8660254037844386 0 0.5; plane 0 0 0 0 0 1");
    let d = construct(Op::Intersect, &slope, None, &params()).unwrap().diagnostics;
    assert!((d.angle.unwrap().to_degrees() - 30.0).abs() < 1e-12 && d.angle_to_normal.is_none());
    let d = construct(Op::Project, &slope, None, &params()).unwrap().diagnostics;
    assert!((d.angle_to_normal.unwrap().to_degrees() - 60.0).abs() < 1e-12 && d.angle.is_none());
    assert_eq!(d.signed_distance, Some(0.004));

    // Each pair 1 mm apart.
    for (algorithm, text) in [
        ("line_sphere", "line3 0 0 0.011 1 0 0; sphere 0 0 0 0.01"),
        ("line_cylinder", "line3 0 0 0.011 1 0 0; cylinder 0 0 0 0 1 0 0.01"),
        ("line_cone", "line3 -0.001 0 0 0 1 0; cone 0 0 0 1 0 0 0.5"),
        ("plane_sphere", "plane 0 0 0.011 0 0 1; sphere 0 0 0 0.01"),
        ("plane_cylinder", "plane 0 0 0.011 0 0 1; cylinder 0 0 0 0 1 0 0.01"),
        ("plane_cone", "plane 0 0 -0.001 0 0 1; cone 0 0 0 0 0 1 0.5"),
        ("circle_circle", "circle2 0 0 0.01; circle2 0.021 0 0.01"),
        ("circle_circle", "circle3 0 0 0 0 0 1 0.01; circle3 0.021 0 0 0 0 1 0.01"),
        ("sphere_sphere", "sphere 0 0 0 0.01; sphere 0.021 0 0 0.01"),
    ] {
        let algorithm = format!("construct.intersect.{algorithm}@1.0.0");
        let row = SUPPORT.iter().find(|r| r.algorithm == algorithm).unwrap();
        let given = if row.params.is_empty() { params() } else { first.clone() };
        let error = construct(Op::Intersect, &inputs(text), None, &given).unwrap_err();
        assert_eq!(error.undefined_reason(), Some("no_intersection"), "{algorithm}");
        let OpsError::Construct { gap: Some(gap), .. } = error else { panic!("{algorithm} {error}") };
        assert!((gap - 0.001).abs() < 1e-15, "{algorithm} {gap}");
        assert_eq!(measured(&algorithm, &inputs(text), &given), Err(Some(gap)));
        assert!(error.to_string().contains(", gap "));
    }
}

/// Results worked out by hand for kinds that the fixtures of the operations do not hold.
#[test]
fn two_dimensional_circles_and_the_special_sections_of_a_cylinder() {
    let of = |op, text: &str, name: &'static str, kind, value| {
        let given = params().with(name, kind, value).unwrap();
        construct(op, &inputs(text), None, &given).unwrap().evaluation.output().as_feature().unwrap().clone()
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-15;
    // The triangle 3, 4, 5. `second` is to the left when looking from the first centre to the second.
    for (branch, y) in [(BRANCH_FIRST, -0.04), (BRANCH_SECOND, 0.04)] {
        let text = "circle2 0 0 0.05; circle2 0.06 0 0.05";
        let got = of(Op::Intersect, text, PARAM_BRANCH, QuantityKind::Count, branch);
        let FittedFeature::Point { c } = got else { panic!("{got:?}") };
        assert!(near(c[0], 0.03) && near(c[1], y) && c[2] == 0.0, "{c:?}");

        // A plane parallel to the axis, 3 from it: lines 4 to each side; n x d = y x z = x.
        let text = "plane 0 0.03 0 0 1 0; cylinder 0 0 0 0 0 1 0.05";
        let got = of(Op::Intersect, text, PARAM_BRANCH, QuantityKind::Count, branch);
        let FittedFeature::Line3 { p, d } = got else { panic!("{got:?}") };
        assert!(near(p[0], y) && near(p[1], 0.03) && d == [0.0, 0.0, 1.0], "{p:?} {d:?}");
    }
    let got = of(Op::Offset, "circle2 0.01 0.02 0.05", PARAM_DISTANCE, QuantityKind::Length, -0.02);
    let FittedFeature::Circle2 { c, r } = got else { panic!("{got:?}") };
    assert!(c == [0.01, 0.02] && near(r, 0.03));

    // A plane perpendicular to the axis.
    let cut =
        construct(Op::Intersect, &inputs("plane 1 2 0.07 0 0 1; cylinder 0.01 0.02 0 0 0 1 0.05"), None, &params());
    let cut = cut.unwrap();
    let Some(&FittedFeature::Circle3 { c, n, r }) = cut.evaluation.output().as_feature() else { panic!("{cut:?}") };
    assert!(near(c[0], 0.01) && near(c[1], 0.02) && near(c[2], 0.07) && n == [0.0, 0.0, 1.0] && r == 0.05);
}

/// AC-4: each row has an implementation and a card, and each implementation has a row and a card.
#[test]
fn rows_cards_and_implementations_are_the_same_set() {
    let rows: BTreeSet<String> = SUPPORT.iter().map(|r| r.algorithm.to_string()).collect();
    let pinned = |source: &str| -> Vec<String> {
        let lines = source.lines().filter(|l| l.starts_with("pub const ALG_"));
        lines.map(|l| l.split('"').nth(1).unwrap().to_string()).collect()
    };
    let implemented: Vec<String> = SOURCES.iter().flat_map(|s| pinned(s)).collect();
    let structs: usize = SOURCES.iter().map(|s| s.matches("\nimpl Construction for ").count()).sum();
    assert_eq!((implemented.len(), structs), (CARDS.len(), CARDS.len()));
    // A new module of operations has to be added above.
    #[cfg(not(target_family = "wasm"))]
    {
        let folder = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap();
        let names = folder.map(|f| f.unwrap().file_name().into_string().unwrap());
        let modules: BTreeSet<String> = names.filter(|n| n.starts_with("ops_") && n != "ops_table.rs").collect();
        assert_eq!(modules.len(), SOURCES.len(), "{modules:?}");
    }
    assert_eq!(implemented.into_iter().collect::<BTreeSet<_>>(), rows);

    let mut cards = BTreeSet::new();
    for text in CARDS {
        let card = parse_card(text).unwrap();
        let name = card.id.to_string();
        let row = SUPPORT.iter().find(|r| r.algorithm == name).unwrap();
        assert!(text.contains(&format!("input_arity = \"{}\"", row.kinds.len())), "{name}");
        cards.insert(name);
    }
    assert_eq!(cards, rows);
}

/// The commands list the algorithms of the table and the parameters of its rows.
#[test]
fn the_six_command_rows_follow_the_table() {
    let rows = command_rows().unwrap();
    let text: Vec<String> = rows.iter().map(|r| String::from_utf8(r.to_json()).unwrap()).collect();
    assert_eq!(text, COMMANDS.lines().collect::<Vec<_>>());
    let commands: Vec<&str> = rows.iter().map(|r| r.command().as_str()).collect();
    assert_eq!(commands, Op::ALL.map(Op::command));
    let listed: usize = rows.iter().map(|r| r.algorithms().len()).sum();
    assert_eq!(listed, 27);

    // Every member of every result is a field of its command.
    for case in cases() {
        let got = construct(case.op, &case.inputs, case.variant, &case.params).unwrap();
        let text = String::from_utf8(got.evaluation.output().canonical_bytes()).unwrap();
        let inner = text.split_once("{\"feature\":{").unwrap().1.split('}').next().unwrap().to_string();
        let row = rows.iter().find(|r| r.command().as_str() == case.op.command()).unwrap();
        for member in inner.split('"').collect::<Vec<_>>().windows(2).filter(|w| w[1].starts_with(':')) {
            let name = format!("element.{}", member[0]);
            assert!(row.result().iter().any(|f| f.name == name), "{} {name}", case.algorithm);
        }
    }
}

/// `rows_for` gives the variants of one combination and nothing else.
#[test]
fn rows_for_gives_the_variants() {
    let names = |op, kinds: &[Primitive]| rows_for(op, kinds).iter().map(|r| r.algorithm).collect::<Vec<_>>();
    assert_eq!(names(Op::Offset, &[Primitive::Circle3]), [ALG_OFFSET_CIRCLE_AXIAL, ALG_OFFSET_CIRCLE_RADIAL]);
    assert_eq!(names(Op::Intersect, &[Primitive::Plane; 2]), [ALG_INTERSECT_PLANE_PLANE]);
    assert_eq!(names(Op::Intersect, &[Primitive::Plane; 3]), [ALG_INTERSECT_PLANE3]);
    assert_eq!(names(Op::Intersect, &[Primitive::Sphere, Primitive::Line3]), [""; 0]);
    assert_eq!(TableKind::Located.as_str(), "located");
}
