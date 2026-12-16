//! Acceptance tests of `KRN.CONS.ELEM.FITC` (`fid_construct::elem_fitc`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, run, ConstructError, ConstructParams, ConstructedElement, Construction, Declared, ElementGeom, ElementId,
    InputKind, Inputs, QuantityKind, Role, Scalar, MAX_INPUTS,
};
use fid_construct::elem_fitc::{
    command_row, has_centre, inner, FitCentres, FitCentresError, ALG_FIT_CENTRES, CMD_FIT_CENTRES, PARAM_PRIMITIVE,
    TARGETS,
};
use fid_fit::contract::{FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive};
use fid_fit::{ls_lin, ls_rnd};
use fid_kci::parse_card;

const HOLES: &str = include_str!("../../../fixtures/cons/fitc-boltcircle-v1/holes.tsv");
const EXPECTED: &str = include_str!("../../../fixtures/cons/fitc-boltcircle-v1/expected.tsv");
const CARD: &str = include_str!("../cards/construct.fit_centres.ls@1.0.0.toml");

/// One circle a line.
fn circles(text: &str) -> Vec<FittedFeature> {
    text.lines()
        .skip(1)
        .map(|line| {
            let x: Vec<f64> = line.split('\t').map(|v| v.parse().unwrap()).collect();
            FittedFeature::Circle3 { c: [x[0], x[1], x[2]], n: [x[3], x[4], x[5]], r: x[6] }
        })
        .collect()
}

fn ids(n: usize) -> Vec<ElementId> {
    (1..=n).map(|i| ElementId::parse(&format!("00000000-0000-7000-8000-{i:012x}")).unwrap()).collect()
}

fn params(target: Primitive) -> ConstructParams {
    let number = TARGETS.iter().find(|t| t.0 == target).unwrap().1;
    ConstructParams::new(0.0, 0.0).unwrap().with(PARAM_PRIMITIVE, QuantityKind::Count, number).unwrap()
}

fn geoms(features: &[FittedFeature]) -> Vec<ElementGeom<'static>> {
    features.iter().cloned().map(ElementGeom::Feature).collect()
}

/// The feature and the whole result of the fit.
fn fit(features: &[FittedFeature], target: Primitive) -> Result<(FittedFeature, FitResult), FitCentresError> {
    let c = FitCentres::new(&ids(features.len())).unwrap();
    let (params, geoms) = (params(target), geoms(features));
    let decl = c.declare(&params);
    let bound = Inputs::bind(&decl, &geoms).unwrap();
    let (element, result) = c.evaluate_with_fit(&bound, &params)?;
    let plain = run(&c, &geoms, &params).unwrap();
    assert_eq!(plain.output(), &element);
    Ok((element.as_feature().unwrap().clone(), result))
}

fn points(xyz: &[[f64; 3]]) -> Vec<FittedFeature> {
    xyz.iter().map(|c| FittedFeature::Point { c: *c }).collect()
}

fn close(a: [f64; 3], b: [f64; 3], tolerance: f64) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tolerance)
}

/// AC-1: the bolt circle. It is the one of an independent solver, and bit for bit that of the fit on the
/// eight centres.
#[test]
fn the_bolt_circle() {
    let holes = circles(HOLES);
    let (feature, result) = fit(&holes, Primitive::Circle3).unwrap();
    let FittedFeature::Circle3 { c, n, r } = feature else { panic!() };
    let FittedFeature::Circle3 { c: c0, n: n0, r: r0 } = circles(EXPECTED)[0] else { panic!() };
    assert!(close(c, c0, 2e-12) && close(n, n0, 4e-11) && (r - r0).abs() <= 2e-12, "{c:?} {n:?} {r}");

    let xyz: Vec<f64> =
        holes.iter().flat_map(|h| if let FittedFeature::Circle3 { c, .. } = h { *c } else { panic!() }).collect();
    let view = PointsView::new(&xyz, None).unwrap();
    let direct = fid_fit::contract::Fit::fit(&ls_rnd::Circle3Ls, &view, &ls_rnd::default_params(), None).unwrap();
    assert_eq!(result, direct);
    assert_eq!(feature, direct.feature);
    assert_eq!(result.algorithm.to_string(), "fit.circle3.ls@1.0.0");
    assert_eq!(result.residuals.len(), 8);
    assert!(result.stats.rms > 1e-7 && result.stats.rms < 1e-5);

    // The residuals by their definition, on the circle of the other solver: how far a centre is from the
    // circle in space, negative inside.
    for (residual, p) in result.residuals.iter().zip(xyz.chunks(3)) {
        let d = [p[0] - c0[0], p[1] - c0[1], p[2] - c0[2]];
        let height = d[0] * n0[0] + d[1] * n0[1] + d[2] * n0[2];
        let off = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2] - height * height).sqrt() - r0;
        assert!((residual - off.signum() * height.hypot(off)).abs() < 1e-11, "{residual}");
    }

    // The radii of the holes are of no matter, and neither is their tilt.
    let others: Vec<FittedFeature> = holes
        .iter()
        .map(|h| {
            let FittedFeature::Circle3 { c, .. } = *h else { panic!() };
            FittedFeature::Circle3 { c, n: [1.0, 0.0, 0.0], r: 1.0 }
        })
        .collect();
    assert_eq!(fit(&others, Primitive::Circle3).unwrap().0, feature);
}

/// REQ-001: the numbers are in the digest of the parameters, so they stay as they are, and no other
/// number names anything.
#[test]
fn the_numbers_of_the_targets() {
    let numbers =
        [(Primitive::Circle3, 0.0), (Primitive::Line3, 1.0), (Primitive::Plane, 2.0), (Primitive::Sphere, 3.0)];
    assert_eq!(TARGETS, numbers);
    let geoms = geoms(&circles(HOLES));
    let c = FitCentres::new(&ids(geoms.len())).unwrap();
    let with = |number| ConstructParams::new(0.0, 0.0).unwrap().with(PARAM_PRIMITIVE, QuantityKind::Count, number);
    let e = run(&c, &geoms, &with(4.0).unwrap()).unwrap_err();
    assert_eq!(e, ConstructError::InvalidParams { field: PARAM_PRIMITIVE });
    assert!(with(0.5).is_err() && with(-1.0).is_err());
}

/// REQ-002: in any direction, the feature has the bits of the fit.
#[test]
fn no_bit_is_lost() {
    for i in 0..60 {
        let (a, b) = (0.1 * f64::from(i), 0.07 * f64::from(i));
        let (u, v) = ([a.cos(), a.sin(), 0.0], [-a.sin() * b.cos(), a.cos() * b.cos(), b.sin()]);
        let xyz: Vec<[f64; 3]> = (0..5)
            .map(|k| {
                let (s, c) = (1.3 * f64::from(k)).sin_cos();
                [0, 1, 2].map(|m| 0.2 + 0.03 * (c * u[m] + s * v[m]) + 1e-6 * f64::from(k * k % 3))
            })
            .collect();
        let (flat, features) = (xyz.concat(), points(&xyz));
        for (target, _) in TARGETS {
            let (with, inner_params) = inner(target).unwrap();
            let Ok(direct) = with.fit(&PointsView::new(&flat, None).unwrap(), &inner_params, None) else { continue };
            let digest = |f: &FittedFeature| ConstructedElement::restored(f).unwrap().digest();
            assert_eq!(digest(&fit(&features, target).unwrap().0), digest(&direct.feature), "{i} {target:?}");
        }
    }
}

/// The other three, by hand.
#[test]
fn a_line_a_plane_and_a_sphere() {
    // Heights +1, -1, -1, +1 um at the corners of a square: the plane lies in the middle.
    let h = 1e-6;
    let square = points(&[[0.0, 0.0, h], [0.1, 0.0, -h], [0.0, 0.1, -h], [0.1, 0.1, h]]);
    let (feature, result) = fit(&square, Primitive::Plane).unwrap();
    let FittedFeature::Plane { p, n } = feature else { panic!() };
    assert!(close(p, [0.05, 0.05, 0.0], 1e-15) && close(n, [0.0, 0.0, 1.0], 1e-12), "{p:?} {n:?}");
    assert!(result.residuals.iter().zip([h, -h, -h, h]).all(|(a, b)| (a - b).abs() < 1e-15));
    assert_eq!(result.algorithm.to_string(), "fit.plane.ls@1.0.0");

    // Off by +1, -1, -1, +1 um at 0, 1, 2 and 3: neither the mean nor the slope moves.
    let row = points(&[[0.0, h, 0.0], [0.1, -h, 0.0], [0.2, -h, 0.0], [0.3, h, 0.0]]);
    let (feature, result) = fit(&row, Primitive::Line3).unwrap();
    let FittedFeature::Line3 { p, d } = feature else { panic!() };
    assert!(close(p, [0.15, 0.0, 0.0], 1e-15) && close(d, [1.0, 0.0, 0.0], 1e-12), "{p:?} {d:?}");
    assert_eq!(result.algorithm.to_string(), "fit.line3.ls@1.0.0");

    // Six points on the axes at 10 mm from (1, 2, 3) mm, the two on each axis off by the same.
    let (x, y, z, r) = (0.001, 0.002, 0.003, 0.01);
    let ball: Vec<[f64; 3]> =
        vec![[x + r, y, z], [x - r, y, z], [x, y + r, z], [x, y - r, z], [x, y, z + r], [x, y, z - r]];
    let (feature, result) = fit(&points(&ball), Primitive::Sphere).unwrap();
    let FittedFeature::Sphere { c, r: got } = feature else { panic!() };
    assert!(close(c, [x, y, z], 1e-15) && (got - r).abs() < 1e-15, "{c:?} {got}");
    assert_eq!(result.algorithm.to_string(), "fit.sphere.ls@1.0.0");
}

/// REQ-001: the point of each kind of feature.
#[test]
fn each_kind_gives_its_centre() {
    let (n, d, o) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0; 3]);
    let located = |c: [f64; 3]| {
        [
            FittedFeature::Point { c },
            FittedFeature::Circle3 { c, n, r: 1.0 },
            FittedFeature::Sphere { c, r: 1.0 },
            FittedFeature::Cone { apex: c, d, half_angle: 0.5 },
            FittedFeature::Torus { c, n, major_r: 2.0, minor_r: 1.0 },
            FittedFeature::Slot { c, n, d, length: 2.0, width: 1.0 },
            FittedFeature::Rectangle { c, n, d, length: 2.0, width: 1.0 },
            FittedFeature::Ellipse { c, n, d, a: 2.0, b: 1.0 },
            FittedFeature::Paraboloid { apex: c, d, focal: 1.0 },
        ]
    };
    for f in located([0.0, 0.2, 0.0]) {
        let kind = f.primitive();
        let features = [points(&[[0.0, 0.0, 0.0], [0.2, 0.0, 0.0]]), vec![f]].concat();
        let FittedFeature::Circle3 { c, r, .. } = fit(&features, Primitive::Circle3).unwrap().0 else { panic!() };
        assert!(close(c, [0.1, 0.1, 0.0], 1e-12) && (r - 0.02_f64.sqrt()).abs() < 1e-12, "{kind:?} {c:?}");
        assert!(has_centre(kind));
    }
    for f in [
        FittedFeature::Line3 { p: o, d },
        FittedFeature::Plane { p: o, n },
        FittedFeature::Cylinder { p: o, d, r: 1.0 },
        FittedFeature::Circle2 { c: [0.0; 2], r: 1.0 },
    ] {
        let got = InputKind::Feature(f.primitive());
        assert!(!has_centre(f.primitive()));
        // Named by its place, and before the count: two features are too few for a circle.
        let e = fit(&[points(&[o]), vec![f]].concat(), Primitive::Circle3).unwrap_err();
        let expected = InputKind::Feature(Primitive::Point);
        assert_eq!(e.error, ConstructError::WrongInputKind { index: 1, expected, got });
    }
    let c = FitCentres::new(&ids(2)).unwrap();
    let one = Scalar::new(1.0, QuantityKind::Length).unwrap();
    let geoms = [ElementGeom::Scalar(one), ElementGeom::Scalar(one)];
    assert_eq!(run(&c, &geoms, &params(Primitive::Line3)).unwrap_err().code(), "wrong_input_kind");
}

/// AC-2 and REQ-003: too few points, and what the fit itself refuses.
#[test]
fn no_fit_says_why() {
    for (target, need) in
        [(Primitive::Circle3, 3), (Primitive::Line3, 2), (Primitive::Plane, 3), (Primitive::Sphere, 4)]
    {
        let all = points(&[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0], [0.0, 0.0, 0.1]]);
        let e = fit(&all[..need - 1], target).unwrap_err();
        assert_eq!(e, ConstructError::InputCount { expected: need, got: need - 1 }.into());
        assert!(fit(&all[..need], target).is_ok(), "{target:?}");
    }
    let row = points(&[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.3, 0.0, 0.0]]);
    let e = fit(&row, Primitive::Plane).unwrap_err();
    assert_eq!(e.error, ConstructError::Fit { primitive: Primitive::Plane, code: "collinear" });
    assert!(matches!(e.fit.as_deref(), Some(FitError::Collinear { n: 3, .. })), "{e:?}");
    assert_eq!(e.error.code(), "fit");
    assert_eq!(e.error.to_string(), "construct: the fit of a plane gave no result (collinear)");
    // Four points in a plane have no sphere, the same four times the same point no line.
    let flat = points(&[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0], [0.1, 0.1, 0.0]]);
    assert_eq!(fit(&flat, Primitive::Sphere).unwrap_err().error.code(), "fit");
    assert_eq!(fit(&points(&[[0.1; 3]; 4]), Primitive::Line3).unwrap_err().error.code(), "fit");
}

#[test]
fn parameters_and_inputs_are_checked() {
    let features = points(&[[0.0; 3], [0.1, 0.0, 0.0]]);
    let c = FitCentres::new(&ids(2)).unwrap();
    let call = |p: &ConstructParams| run(&c, &geoms(&features), p).map(|_| ());
    let none = ConstructParams::new(0.0, 0.0).unwrap();
    assert_eq!(call(&none), Err(ConstructError::MissingParam { name: PARAM_PRIMITIVE }));
    let other = none.with(PARAM_PRIMITIVE, QuantityKind::Count, 4.0).unwrap();
    assert_eq!(call(&other), Err(ConstructError::InvalidParams { field: PARAM_PRIMITIVE }));
    let more = params(Primitive::Line3).with("weight", QuantityKind::Count, 1.0).unwrap();
    assert_eq!(call(&more), Err(ConstructError::InvalidParams { field: "values" }));
    assert_eq!(call(&params(Primitive::Line3)), Ok(()));

    let twice = [ids(2), ids(1)].concat();
    let bad = ConstructError::InvalidDecl { field: "inputs" };
    assert_eq!(FitCentres::new(&twice).unwrap_err(), bad);
    assert_eq!(FitCentres::new(&ids(MAX_INPUTS + 1)).unwrap_err(), bad);
    let most = FitCentres::new(&ids(MAX_INPUTS)).unwrap();
    assert_eq!(most.declare(&params(Primitive::Line3)).inputs().len(), MAX_INPUTS);
    // The order of the call, not that of the IDs.
    let mut turned = ids(3);
    turned.reverse();
    let algorithm = fid_construct::contract::ConstructAlgorithmId::parse(ALG_FIT_CENTRES).unwrap();
    let list = Declared::list(algorithm, Role::new("centre").unwrap(), &turned).unwrap();
    assert_eq!(list.inputs().iter().map(|r| r.id()).collect::<Vec<_>>(), turned);
}

/// The parameters of the inner fit: those that its own command takes.
#[test]
fn the_fit_is_the_one_of_the_fit_commands() {
    let linear = FitParams::new(Method::LeastSquares);
    for (target, name, defaults) in [
        (Primitive::Circle3, "fit.circle3.ls@1.0.0", ls_rnd::default_params()),
        (Primitive::Line3, "fit.line3.ls@1.0.0", linear.clone()),
        (Primitive::Plane, "fit.plane.ls@1.0.0", linear),
        (Primitive::Sphere, "fit.sphere.ls@1.0.0", ls_rnd::default_params()),
    ] {
        let (fit, params) = inner(target).unwrap();
        assert_eq!((fit.algorithm_id().to_string().as_str(), params), (name, defaults));
    }
    assert!(inner(Primitive::Cylinder).is_none() && inner(Primitive::Circle2).is_none());
    assert!(ls_lin::PRIMITIVES.contains(&Primitive::Line3));
}

/// AC-3: with the holes replaced, the result is that of a fresh construction. And what is declared.
#[test]
fn it_can_be_computed_again() {
    let holes = circles(HOLES);
    let moved: Vec<FittedFeature> = holes
        .iter()
        .map(|h| {
            let FittedFeature::Circle3 { c, n, r } = *h else { panic!() };
            FittedFeature::Circle3 { c: [c[0] + 1e-5, c[1], c[2]], n, r }
        })
        .collect();
    let params = params(Primitive::Circle3);
    let make = || FitCentres::new(&ids(8)).unwrap();
    let made = harness::check(make, &params, &geoms(&holes), &geoms(&moved)).unwrap().unwrap();
    assert_eq!(made.decl().algorithm().to_string(), ALG_FIT_CENTRES);
    assert!(made.decl().inputs().iter().all(|r| r.role().as_str() == "centre"));
    let restored = fid_construct::contract::ConstructedElement::restored(made.output().as_feature().unwrap());
    assert_eq!(&restored.unwrap().digest(), made.output_digest());

    let row = command_row().unwrap();
    assert_eq!(row.command().to_string(), CMD_FIT_CENTRES);
    assert_eq!(row.algorithms().iter().map(ToString::to_string).collect::<Vec<_>>(), [ALG_FIT_CENTRES]);
    let card = parse_card(CARD).unwrap();
    assert_eq!(card.id.to_string(), ALG_FIT_CENTRES);
}
