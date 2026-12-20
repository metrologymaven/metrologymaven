//! Public numerical construction fixtures. Coordinates are in SI.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_construct::{
    auto_face::*,
    auto_pair::{ConflictRule, NominalPrimitive as N, NormalSense, PairParams},
    compound::{command_rows, Geometry},
    contract::*,
    deriv_sys::*,
    elem_set::*,
    formula::*,
};
use fid_fit::contract::{FittedFeature, PointsView, Primitive};
use fid_types::CommandId;
fn id(n: u128) -> ElementId {
    ElementId::from_bytes(n.to_be_bytes()).unwrap()
}
fn identical<C: Construction>(name: &str, c: &C, geoms: &[ElementGeom<'_>], params: &ConstructParams) -> Evaluation {
    let cmd = CommandId::parse(name).unwrap();
    let first = run(c, geoms, params).unwrap();
    let event = first.event(&cmd).unwrap();
    assert_eq!(*event.params_digest(), params.digest());
    let replay = run(c, geoms, params).unwrap();
    assert_eq!(event.payload_bytes(), replay.event(&cmd).unwrap().payload_bytes());
    first
}
#[test]
fn system_elements() {
    let make = || System::new(id(1)).unwrap();
    for token in include_str!("../../../fixtures/cons/sys-frames-v1/angles.txt").split_whitespace() {
        let a = token.parse().unwrap();
        let c = fid_num::f::cos(a).unwrap();
        let s = fid_num::f::sin(a).unwrap();
        let frame = Frame { origin: [1.0, -0.0, 0.125], columns: [[c, s, 0.], [-s, c, 0.], [0., 0., 1.]] };
        let input = [Geometry::Frame(frame).input()];
        for k in SystemKind::ALL {
            let p = System::params(k, 1e-9).unwrap();
            let res = identical("construct.create_system_element@1", &make(), &input, &p);
            let Some(Geometry::System(v)) = res.output().as_compound() else { panic!() };
            assert_eq!(v.origin.map(f64::to_bits), frame.origin.map(f64::to_bits));
            for (axis, i) in v.axes.iter().zip(k.axes()) {
                assert_eq!(axis.map(f64::to_bits), frame.columns[*i].map(f64::to_bits))
            }
            let other = Geometry::Frame(Frame { origin: [7.; 3], ..frame }).input();
            harness::check(make, &p, &input, &[other]).unwrap().unwrap();
        }
        let mut shear = frame;
        shear.columns[1][0] += 0.001;
        assert!(
            matches!(run(&make(),&[Geometry::Frame(shear).input()],&System::params(SystemKind::Csys,1e-9).unwrap()),Err(ConstructError::IllConditioned(x)) if x.measure()==Measure::Orthonormality)
        );
    }
}
#[test]
fn ordered_sets() {
    let mut ids: Vec<_> = include_str!("../../../fixtures/cons/set-v1/members.txt")
        .split_whitespace()
        .map(|v| id(v.parse().unwrap()))
        .collect();
    let policy = Policy::Homogeneous(Primitive::Circle3);
    let mut g = vec![ElementGeom::Feature(FittedFeature::Circle3 { c: [0.; 3], n: [0., 0., 1.], r: 1. }); 12];
    let a = Set::new(&ids, policy).unwrap();
    let p = a.params().unwrap();
    let first = identical("construct.make_set@1", &a, &g, &p);
    assert_eq!(first.output().as_compound(), Some(&Geometry::Members(ids.clone())));
    ids.swap(1, 4);
    let second = run(&Set::new(&ids, policy).unwrap(), &g, &p).unwrap();
    assert_ne!(first.output_digest(), second.output_digest());
    assert_ne!(first.decl().canonical_bytes(), second.decl().canonical_bytes());
    ids.push(ids[0]);
    assert!(matches!(Set::new(&ids, policy), Err(ConstructError::DuplicateMember { index: 12 })));
    g[6] = ElementGeom::Feature(FittedFeature::Plane { p: [0.; 3], n: [0., 0., 1.] });
    assert!(matches!(run(&a, &g, &p), Err(ConstructError::WrongInputKind { index: 6, .. })));
    assert!(Set::new(&[], policy).is_err());
    assert!(Set::new(&vec![id(3); 65536], policy).is_err());
}
fn slot(n: u128, dim: Dim) -> Slot {
    Slot { input: ElementRef::new(id(n), Role::new("result").unwrap()), dim }
}
fn binary(op: Op, dim: Dim) -> FormulaIr {
    FormulaIr {
        version: 1,
        slots: vec![slot(1, Dim::LENGTH), slot(2, Dim::LENGTH)],
        literals: vec![],
        nodes: vec![Node { op, args: vec![Arg::Slot(0), Arg::Slot(1)] }],
        result_dim: dim,
    }
}
fn length(x: f64) -> ElementGeom<'static> {
    ElementGeom::Scalar(Scalar::new(x, QuantityKind::Length).unwrap())
}
#[test]
fn formulas() {
    let area = Dim { exp: [2, 0, 0, 0, 0, 0, 0], angle: 0 };
    let mut all = vec![];
    for line in include_str!("../../../fixtures/expr/formula-cases-v1/cases.txt").lines() {
        let cols: Vec<_> = line.split_whitespace().collect();
        let ir = match cols[0] {
            "sum" => binary(Op::Add, Dim::LENGTH),
            "ratio" => binary(Op::Div, Dim::ONE),
            "hypot" => binary(Op::Hypot, Dim::LENGTH),
            "root" => {
                let mut q = binary(Op::Mul, Dim::LENGTH);
                q.nodes.push(Node { op: Op::Sqrt, args: vec![Arg::Node(0)] });
                q
            }
            "mean" => binary(Op::Mean, Dim::LENGTH),
            "product" => binary(Op::Mul, area),
            _ => panic!(),
        };
        let f = Formula::new(ir.clone()).unwrap();
        let inputs = [length(cols[1].parse().unwrap()), length(cols[2].parse().unwrap())];
        let ev = identical("expr.evaluate_formula@1", &f, &inputs, f.params());
        let output = ev.output();
        let value = if let Some(Geometry::Quantity(q)) = output.as_compound() {
            assert_eq!(q.dim, area);
            q.si
        } else {
            output.as_value().unwrap().value()
        };
        let expected = u64::from_str_radix(cols[3], 16).unwrap();
        assert!(value.to_bits().abs_diff(expected) <= 2);
        all.extend_from_slice(&ev.output_digest().to_bytes());
        if cols[0] == "ratio" {
            harness::check(|| Formula::new(ir.clone()).unwrap(), f.params(), &inputs, &[length(12.), length(34.)])
                .unwrap()
                .unwrap();
        }
    }
    assert_eq!(all.len(), 120 * 32);
    let digest = fid_kci::kci::sha256_digest(&all);
    assert_eq!(digest.as_str(), include_str!("../../../fixtures/expr/formula-cases-v1/digest.txt").trim());
}
#[test]
fn formula_checks() {
    let mut ir = binary(Op::Add, Dim::LENGTH);
    ir.slots[0].dim = Dim::ANGLE;
    assert_eq!(ir.validate(), Err(Error::UnitMismatch));
    let mut ir = binary(Op::Div, Dim::ONE);
    ir.nodes[0].args[0] = Arg::Node(1);
    assert_eq!(ir.validate(), Err(Error::IrInvalid));
    ir.nodes[0] = Node { op: Op::Powi(9), args: vec![Arg::Slot(1)] };
    assert_eq!(ir.validate(), Err(Error::IrInvalid));
    let f = Formula::new(binary(Op::Div, Dim::ONE)).unwrap();
    assert!(matches!(run(&f, &[length(1.), length(0.)], f.params()), Err(ConstructError::Formula(Error::DomainError))));
    let lit = Literal { decimal: "0.1".into(), unit: fid_geo_frame::Unit::from_symbol("in").unwrap() };
    let ir = FormulaIr {
        version: 1,
        slots: vec![],
        literals: vec![lit],
        nodes: vec![Node { op: Op::Abs, args: vec![Arg::Literal(0)] }],
        result_dim: Dim::LENGTH,
    };
    let f = Formula::new(ir).unwrap();
    assert_eq!(f.literals_si(), &[0.00254]);
    assert_eq!(f.eval(&[]).unwrap().si, 0.00254);
}
#[test]
fn bracket() {
    let gates = PairParams::new(1e-4, 0.01, 1, ConflictRule::Nearest).unwrap();
    let cmd = AutoFace::new(id(1), id(2), &["plane", "sphere", "cylinder"], 1e-6, gates).unwrap();
    let mut rows: Vec<_> = (0_u32..40)
        .map(|i| NominalFaceView {
            face_id: (u128::from(i) + 1).to_be_bytes(),
            area_m2: if i >= 36 { 1e-8 } else { 1.0 },
            merged_group: matches!(i, 34 | 35).then_some(9),
            recognition: match i {
                30..=33 => Recognition::NotRecognised,
                34 | 35 => Recognition::Recognised(N::Cylinder {
                    axis_point: [0., 0., 0.],
                    axis: [0., 0., 1.],
                    radius: 1.,
                    sense: NormalSense::Outward,
                }),
                _ => Recognition::Recognised(N::Plane { origin: [0., 0., f64::from(i)], normal: [0., 0., 1.] }),
            },
        })
        .collect();
    rows.reverse();
    let mut xyz = vec![];
    let mut seed = 17_u32;
    for i in 0..300_000 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let t = f64::from(seed) / f64::from(u32::MAX);
        xyz.extend(if i % 31 == 30 { [1., 0., 31.0 + t] } else { [5. + t, 0., f64::from(i % 31)] })
    }
    let xyz = PointsView::new(&xyz, None).unwrap();
    let inputs = [Geometry::Faces(rows.clone()).input(), ElementGeom::Points(xyz)];
    let result = identical("construct.auto_from_cad@1", &cmd, &inputs, cmd.params());
    let Some(Geometry::Report(report)) = result.output().as_compound() else { panic!() };
    assert_eq!(report.elements.len(), 31);
    assert_eq!(report.faces.len(), 40);
    for (ix, (_, why)) in report.faces.iter().enumerate() {
        assert_eq!(
            why,
            &match ix {
                0..=29 => Reason::Created(ix),
                30..=33 => Reason::NotRecognised,
                34 => Reason::Created(30),
                35 => Reason::MergedInto(35u128.to_be_bytes()),
                _ => Reason::BelowMinArea,
            }
        );
    }
    let counts: Vec<u32> = include_str!("../../../fixtures/cons/auto-face-bracket-v1/counts.txt")
        .split_whitespace()
        .map(|t| t.parse().unwrap())
        .collect();
    assert_eq!(report.pairing.as_ref().unwrap().per_element().iter().map(|p| p.count()).collect::<Vec<_>>(), counts);
    rows[0].area_m2 = f64::NAN;
    assert!(matches!(cmd.select(&rows, &xyz), Err(ConstructError::InvalidInput { .. })));
}
#[test]
fn all_rows_have_cards() {
    let rows = command_rows().unwrap();
    assert_eq!(rows.len(), 4);
    for (r, card) in rows.iter().zip([
        include_str!("../cards/construct.create_system_element.frame@1.0.0.toml"),
        include_str!("../cards/construct.make_set.ordered@1.0.0.toml"),
        include_str!("../cards/expr.evaluate_formula.ir@1.0.0.toml"),
        include_str!("../cards/construct.auto_from_cad.gated@1.0.0.toml"),
    ]) {
        assert!(card.contains(&r.algorithms()[0].to_string()));
        assert_eq!(r.side_effect().as_str(), "W2");
        assert_eq!(r.dry_run().as_str(), "R1");
    }
}
