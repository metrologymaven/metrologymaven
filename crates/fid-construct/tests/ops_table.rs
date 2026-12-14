//! Acceptance tests AC-1..AC-5 for `KRN.CONS.OPS.TABLE` (`fid_construct::ops_table`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use fid_construct::contract::{
    run, ConstructError, ConstructParams, Construction, ElementGeom, ElementId, Evaluation, InputKind, QuantityKind,
    Scalar,
};
use fid_construct::ops_intlin::*;
use fid_construct::ops_intquad::*;
use fid_construct::ops_mid::{
    BisectLines, BisectPlanes, MidpointPoints, SymmetryCircles, SymmetryLines, SymmetryPlanes,
};
use fid_construct::ops_offs::*;
use fid_construct::ops_proj::*;
use fid_construct::ops_table::{
    command_rows, construct, lookup, rows_for, table_digest, table_json, Op, OpsError, TableKind, SUPPORT,
};
use fid_fit::contract::{FittedFeature, Primitive};
use fid_kci::parse_card;
use fid_types::CommandId;

const TABLE: &str = include_str!("../../../fixtures/cons/ops-table-v1/table.json");
const TABLE_SHA: &str = include_str!("../../../fixtures/cons/ops-table-v1/table.sha256");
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
    ConstructParams::new(1e-6, 1e-6).unwrap()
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
    for row in &SUPPORT {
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

    let above = inputs("point 0 0 -0.005; plane 0 0 0 0 0 1");
    let d = construct(Op::Project, &above, None, &params()).unwrap().diagnostics;
    assert_eq!((d.signed_distance, d.angle), (Some(-0.005), None));

    let miss = inputs("line3 0 0 0.011 1 0 0; sphere 0 0 0 0.01");
    let error = construct(Op::Intersect, &miss, None, &first).unwrap_err();
    assert_eq!(error.undefined_reason(), Some("no_intersection"));
    let OpsError::Construct { gap: Some(gap), .. } = error else { panic!("{error}") };
    assert!((gap - 0.001).abs() < 1e-15);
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
    assert_eq!((implemented.len(), structs), (27, 27));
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
    let commands: Vec<&str> = rows.iter().map(|r| r.command().as_str()).collect();
    assert_eq!(commands, Op::ALL.map(Op::command));
    let listed: usize = rows.iter().map(|r| r.algorithms().len()).sum();
    assert_eq!(listed, 27);
    let own = |i: usize| -> Vec<(&str, &str, bool)> {
        rows[i].params()[3..].iter().map(|f| (f.name, f.ty.as_str(), f.required)).collect()
    };
    assert_eq!(own(0), [("branch", "string", true)]);
    assert_eq!(own(1), [("rule", "string", false), ("branch", "string", false)]);
    assert_eq!(own(2), []);
    assert_eq!(own(3), [("variant", "string", false), ("distance", "number", true)]);
    assert_eq!(own(4), []);
    assert_eq!(own(5), [("allow_intersecting", "boolean", false)]);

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
