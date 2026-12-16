//! Acceptance tests AC-1..AC-5 for `KRN.CONS.REL.MATH` (`fid_construct::rel`).
//! Uses `include_str!` so every test runs identically on x86-64, ARM64 and `wasm32-wasip1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{
    harness, ConstructError, ConstructParams, Construction, ElementGeom, ElementId, InputKind, Inputs, Measure,
    QuantityKind, UndefinedReason,
};
use fid_construct::rel::{
    table_digest, table_json, toward_params, Limit, Relate, Relation, RelationDiagnostics, RelationRow, Sign,
    MOST_TILT, RELATIONS, TOWARD,
};
use fid_fit::contract::{FittedFeature, Primitive};

type V3 = [f64; 3];
type Outcome = Result<(f64, RelationDiagnostics), ConstructError>;

macro_rules! fixtures {
    ($($name:literal)+) => {
        [$(($name, include_str!(concat!("../../../fixtures/cons/rel-v1/", $name, ".tsv")))),+]
    };
}

const FIXTURES: [(&str, &str); 14] = fixtures![
    "centre_centre" "deviation_along" "line_line_angle" "line_line_distance" "line_plane_angle"
    "line_plane_distance" "plane_plane_angle" "plane_plane_distance" "point_circle" "point_cylinder"
    "point_line" "point_plane" "point_point" "point_sphere"
];

macro_rules! cards {
    ($($name:literal)+) => {
        [$(include_str!(concat!("../cards/construct.relate.", $name, "@1.0.0.toml"))),+]
    };
}

const CARDS: [&str; 14] = cards![
    "centre_centre" "deviation_along" "line_line_angle" "line_line_distance" "line_plane_angle"
    "line_plane_distance" "plane_plane_angle" "plane_plane_distance" "point_circle" "point_cylinder"
    "point_line" "point_plane" "point_point" "point_sphere"
];

fn id(n: u8) -> ElementId {
    ElementId::parse(&format!("00000000-0000-7000-8000-0000000000{n:02}")).unwrap()
}

fn relate(variant: &str) -> Relate {
    Relate::new(RelationRow::find(variant).unwrap(), id(1), id(2)).unwrap()
}

fn plain() -> ConstructParams {
    ConstructParams::new(1e-6, 1e-9).unwrap()
}

/// The cases of parallel things lean by up to 1e-3 rad.
fn tilting() -> ConstructParams {
    ConstructParams::new(2e-3, 1e-9).unwrap()
}

fn eval(variant: &str, inputs: &[FittedFeature; 2], params: &ConstructParams) -> Outcome {
    let relate = relate(variant);
    let geometry = inputs.clone().map(ElementGeom::Feature);
    let decl = relate.declare(params);
    let (el, d) = relate.evaluate_with_diagnostics(&Inputs::bind(&decl, &geometry).unwrap(), params)?;
    let value = el.as_value().unwrap();
    assert_eq!(value.kind(), relate.row().output);
    Ok((value.value(), d))
}

fn point(c: V3) -> FittedFeature {
    FittedFeature::Point { c }
}

fn line(p: V3, d: V3) -> FittedFeature {
    FittedFeature::Line3 { p, d }
}

fn plane(p: V3, n: V3) -> FittedFeature {
    FittedFeature::Plane { p, n }
}

/// One case of a fixture: the inputs, the parameters, and the expected numbers.
fn case(variant: &str, row: &str) -> ([FittedFeature; 2], ConstructParams, Vec<f64>) {
    let r: Vec<f64> = row.split('\t').map(|t| t.parse().unwrap()).collect();
    let v = |i: usize| [r[i], r[i + 1], r[i + 2]];
    let toward = |i| toward_params(plain(), v(i)).unwrap();
    let (inputs, params, at) = match variant {
        "point_point" => ([point(v(0)), point(v(3))], plain(), 6),
        "centre_centre" => {
            let hole = FittedFeature::Circle3 { c: v(0), n: [0.0, 0.0, 1.0], r: 0.004 };
            ([hole, FittedFeature::Sphere { c: v(3), r: 0.01 }], plain(), 6)
        }
        "deviation_along" => ([point(v(0)), point(v(3))], toward(6), 9),
        "point_line" => ([point(v(0)), line(v(3), v(6))], plain(), 9),
        "point_plane" => ([point(v(0)), plane(v(3), v(6))], toward(9), 12),
        "point_circle" => ([point(v(0)), FittedFeature::Circle3 { c: v(3), n: v(6), r: r[9] }], plain(), 10),
        "point_cylinder" => ([point(v(0)), FittedFeature::Cylinder { p: v(3), d: v(6), r: r[9] }], plain(), 10),
        "point_sphere" => ([point(v(0)), FittedFeature::Sphere { c: v(3), r: r[6] }], plain(), 7),
        "line_line_angle" | "line_line_distance" => ([line(v(0), v(3)), line(v(6), v(9))], plain(), 12),
        "line_plane_angle" => ([line(v(0), v(3)), plane(v(6), v(9))], plain(), 12),
        "line_plane_distance" => ([line(v(0), v(3)), plane(v(6), v(9))], tilting(), 12),
        "plane_plane_angle" => ([plane(v(0), v(3)), plane(v(6), v(9))], plain(), 12),
        "plane_plane_distance" => ([plane(v(0), v(3)), plane(v(6), v(9))], tilting(), 12),
        other => panic!("{other}"),
    };
    (inputs, params, r[at..].to_vec())
}

fn cases(variant: &str, tsv: &str) -> Vec<([FittedFeature; 2], ConstructParams, Vec<f64>)> {
    let cases: Vec<_> = tsv.lines().filter(|l| !l.starts_with('#')).map(|l| case(variant, l)).collect();
    assert_eq!(cases.len(), 500);
    cases
}

/// AC-1: 500 cases for each row. The points of the features lie in a cube of 4 m, half of them 1.7 km
/// from the origin; a third of the directions are not of unit length.
#[test]
fn ac1_the_values_agree_with_the_references() {
    assert_eq!(FIXTURES.map(|f| f.0).to_vec(), RELATIONS.iter().map(|r| r.variant).collect::<Vec<_>>());
    for (variant, tsv) in FIXTURES {
        for (i, (inputs, params, expected)) in cases(variant, tsv).iter().enumerate() {
            let (value, d) = eval(variant, inputs, params).unwrap();
            let near = |got: f64, want: f64| assert!((got - want).abs() <= 1e-12, "{variant} {i}: {got} {want}");
            near(value, expected[0]);
            match variant {
                "point_circle" => {
                    near(d.radial.unwrap(), expected[1]);
                    near(d.axial.unwrap(), expected[2]);
                    assert_eq!((d.angle, d.at), (None, None));
                }
                "line_line_distance" => {
                    near(d.angle.unwrap(), expected[1]);
                    assert_eq!(d, RelationDiagnostics { angle: d.angle, ..Default::default() });
                }
                "line_plane_distance" | "plane_plane_distance" => {
                    near(d.angle.unwrap(), expected[1]);
                    let (FittedFeature::Line3 { p, .. } | FittedFeature::Plane { p, .. }) = &inputs[0] else {
                        panic!()
                    };
                    let at = RelationDiagnostics { angle: d.angle, at: Some(*p), ..Default::default() };
                    assert_eq!(d, at);
                }
                _ => assert_eq!(d, RelationDiagnostics::default(), "{variant}"),
            }
        }
    }
}

/// AC-2: the sign of a stored direction decides nothing. Turning round every direction that a feature
/// has leaves each value as it is; turning round the direction of the caller turns the sign.
#[test]
fn ac2_no_sign_comes_from_a_stored_direction() {
    let turned = |f: &FittedFeature| {
        let mut f = f.clone();
        match &mut f {
            FittedFeature::Line3 { d: x, .. }
            | FittedFeature::Plane { n: x, .. }
            | FittedFeature::Circle3 { n: x, .. }
            | FittedFeature::Cylinder { d: x, .. } => *x = x.map(|x| -x),
            _ => {}
        }
        f
    };
    for (variant, tsv) in FIXTURES {
        let row = RelationRow::find(variant).unwrap();
        for (inputs, params, _) in cases(variant, tsv).iter().take(50) {
            let (value, _) = eval(variant, inputs, params).unwrap();
            let other = [turned(&inputs[0]), turned(&inputs[1])];
            assert_eq!(eval(variant, &other, params).unwrap().0, value, "{variant}");
            if row.sign == Sign::Toward {
                let back = TOWARD.map(|n| -3.0 * params.get(n, QuantityKind::Dimensionless).unwrap());
                let (got, _) = eval(variant, inputs, &toward_params(plain(), back).unwrap()).unwrap();
                assert!((got + value).abs() < 1e-15, "{variant}");
            } else {
                assert!(value >= 0.0 || row.sign == Sign::Outside, "{variant}");
            }
        }
    }
    // Noise of 1e-9 turns the stored normal of a floor round; the point stays 3 mm above it.
    for noise in [1e-9, -1e-9] {
        let pair = [point([0.0, 0.0, 0.003]), plane([0.0; 3], [noise, 0.0, 1.0])];
        let up = toward_params(plain(), [0.0, 0.0, 1.0]).unwrap();
        assert!((eval("point_plane", &pair, &up).unwrap().0 - 0.003).abs() < 1e-12);
    }
}

/// AC-3: the values that can be checked by hand, with their signs.
#[test]
fn ac3_signs_and_special_places() {
    let z = [0.0, 0.0, 1.0];
    let circle = FittedFeature::Circle3 { c: [0.0; 3], n: z, r: 3.0 };
    let ring = |q: V3| {
        let (value, d) = eval("point_circle", &[point(q), circle.clone()], &plain()).unwrap();
        (value, d.radial.unwrap(), d.axial.unwrap())
    };
    // From the centre, every point of the circle is as far away as the next.
    assert_eq!(ring([0.0; 3]), (3.0, -3.0, 0.0));
    assert_eq!(ring([0.0, 0.0, -4.0]), (5.0, -3.0, 4.0));
    assert_eq!(ring([0.0, 7.0, 3.0]), (5.0, 4.0, 3.0));
    assert_eq!(ring([3.0, 0.0, 0.0]), (0.0, 0.0, 0.0));

    let cylinder = FittedFeature::Cylinder { p: [0.0; 3], d: z, r: 3.0 };
    let sphere = FittedFeature::Sphere { c: [0.0; 3], r: 3.0 };
    for (q, from_cylinder, from_sphere) in
        [([0.0; 3], -3.0, -3.0), ([0.0, 4.0, 3.0], 1.0, 2.0), ([0.0, 0.0, 9.0], -3.0, 6.0), ([3.0, 0.0, 0.0], 0.0, 0.0)]
    {
        assert_eq!(eval("point_cylinder", &[point(q), cylinder.clone()], &plain()).unwrap().0, from_cylinder);
        assert_eq!(eval("point_sphere", &[point(q), sphere.clone()], &plain()).unwrap().0, from_sphere);
    }

    // The first lies 2 further toward +y than the second, and the length of the direction is free.
    let along = |t: V3| {
        let pair = [point([1.0, 5.0, 0.0]), circle.clone()];
        eval("deviation_along", &pair, &toward_params(plain(), t).unwrap()).unwrap().0
    };
    assert_eq!((along([0.0, 1.0, 0.0]), along([0.0, -9.0, 0.0]), along([7.0, 0.0, 0.0])), (5.0, -5.0, 1.0));

    // Angles are acute, and exact where they are 0 or a quarter turn.
    let x = [1.0, 0.0, 0.0];
    let half_pi = core::f64::consts::FRAC_PI_2;
    for (a, b, between) in [(x, x, 0.0), (x, z, half_pi), ([-1.0, 0.0, 1e-9], x, 1e-9)] {
        let o = [0.0; 3];
        let of = |variant, pair: [FittedFeature; 2]| eval(variant, &pair, &plain()).unwrap().0;
        assert!((of("line_line_angle", [line(o, a), line(o, b)]) - between).abs() < 1e-24);
        assert!((of("plane_plane_angle", [plane(o, a), plane(o, b)]) - between).abs() < 1e-24);
        assert!((of("line_plane_angle", [line(o, a), plane(o, b)]) - (half_pi - between)).abs() < 1e-15);
    }
    // Crossing lines meet, and tiny lengths keep their digits.
    let (cross, d) = eval("line_line_distance", &[line([5.0, 0.0, 0.0], x), line([0.0; 3], z)], &plain()).unwrap();
    assert_eq!((cross, d.angle), (0.0, Some(half_pi)));
    let tiny = [point([3e-200, 0.0, 0.0]), point([0.0, 4e-200, 0.0])];
    assert!((eval("point_point", &tiny, &plain()).unwrap().0 / 5e-200 - 1.0).abs() < 1e-15);
}

/// AC-4: what has no length, or none that can be trusted.
#[test]
fn ac4_parallel_or_not() {
    let (x, z, o) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]);
    let tilted = |a: f64| [a.sin(), 0.0, a.cos()];
    let wide = ConstructParams::new(1e-3, 1e-9).unwrap();
    let strict = ConstructParams::new(0.0, 0.0).unwrap();
    let not_parallel = Err(ConstructError::Undefined { reason: UndefinedReason::NotParallel });

    // Planes 2 degrees apart have no distance; nor have planes 0.5 mrad apart, unless the caller says so.
    let planes = |a: f64| [plane([7.0, 0.0, 0.02], tilted(a)), plane(o, z)];
    assert_eq!(eval("plane_plane_distance", &planes(2f64.to_radians()), &plain()), not_parallel);
    assert_eq!(eval("plane_plane_distance", &planes(5e-4), &plain()), not_parallel);
    let (value, d) = eval("plane_plane_distance", &planes(5e-4), &wide).unwrap();
    assert_eq!((value, d.at), (0.02, Some([7.0, 0.0, 0.02])));
    assert!((d.angle.unwrap() - 5e-4).abs() < 1e-15);
    assert_eq!(eval("plane_plane_distance", &planes(0.0), &strict).unwrap().0, 0.02);

    let rail = |a: f64| [line([7.0, 0.0, 0.02], [a.cos(), 0.0, a.sin()]), plane(o, z)];
    assert_eq!(eval("line_plane_distance", &rail(5e-4), &plain()), not_parallel);
    let (value, d) = eval("line_plane_distance", &rail(-5e-4), &wide).unwrap();
    assert!(value == 0.02 && (d.angle.unwrap() - 5e-4).abs() < 1e-15);
    assert_eq!(eval("line_plane_distance", &[line(o, z), plane(o, z)], &wide), not_parallel);

    // Exactly parallel lines have one distance, also with the opposite direction. Nearly parallel ones
    // are refused with the angle between them, unless the caller allows that angle.
    let lines = |d: V3| [line([9.0, 0.03, 0.04], d), line(o, x)];
    for d in [x, [-1.0, 0.0, 0.0]] {
        assert_eq!(eval("line_line_distance", &lines(d), &plain()).unwrap().0, 0.05);
        assert_eq!(eval("line_line_distance", &lines(d), &strict).unwrap().0, 0.05);
    }
    let skew = lines([1.0, 5e-4, 0.0]);
    let Err(ConstructError::IllConditioned(c)) = eval("line_line_distance", &skew, &wide) else { panic!() };
    assert_eq!((c.measure(), c.threshold()), (Measure::Angle, 1e-3));
    assert!((c.value() - 5e-4).abs() < 1e-9);
    assert!((eval("line_line_distance", &skew, &plain()).unwrap().0 - 0.04).abs() < 1e-12);

    // Why: the axes of two bores 50 mm apart, 2e-5 rad from parallel. With the side to which the noise
    // tilts one of them, the shortest distance goes from 0 to 50 mm. Each number is right for its lines.
    for (side, at_a_limit_of_1e_6) in [(0.0, 0.0), (0.5, 0.025), (1.0, 0.05)] {
        let d = [2e-5 * (1.0f64 - side * side).sqrt(), 2e-5 * side, 1.0];
        let bores = [line(o, z), line([0.05, 0.0, 0.03], d)];
        let (value, _) = eval("line_line_distance", &bores, &plain()).unwrap();
        assert!((value - at_a_limit_of_1e_6).abs() < 1e-9, "{value}");
        assert!(matches!(eval("line_line_distance", &bores, &wide), Err(ConstructError::IllConditioned(_))));
    }
}

/// REQ-004, REQ-006: the angle at which the answer changes is the threshold itself, and no caller can
/// take perpendicular planes for parallel.
#[test]
fn the_limits() {
    let (z, o) = ([0.0, 0.0, 1.0], [0.0; 3]);
    let of = |limit: f64| ConstructParams::new(limit, 1e-9).unwrap();
    for limit in [1e-6, 1e-3, 0.05] {
        for (a, below) in [(0.99 * limit, true), (1.01 * limit, false)] {
            let t = [f64::sin(a), 0.0, f64::cos(a)];
            let flat = [f64::cos(a), 0.0, f64::sin(a)];
            let planes = eval("plane_plane_distance", &[plane([0.0, 0.0, 1.0], t), plane(o, z)], &of(limit));
            let rail = eval("line_plane_distance", &[line([0.0, 0.0, 1.0], flat), plane(o, z)], &of(limit));
            let lines = eval("line_line_distance", &[line([0.0, 1.0, 0.0], t), line(o, z)], &of(limit));
            assert_eq!((planes.is_ok(), rail.is_ok(), lines.is_ok()), (below, below, !below), "{limit} {a}");
        }
    }
    for r in RELATIONS {
        let (variant, cases) = (r.variant, FIXTURES.iter().find(|f| f.0 == r.variant).unwrap().1);
        let (inputs, ..) = case(variant, cases.lines().nth(1).unwrap());
        let params = |angle: f64| {
            let p = of(angle);
            if r.sign == Sign::Toward {
                toward_params(p, [0.3, 0.5, 0.8]).unwrap()
            } else {
                p
            }
        };
        eval(variant, &inputs, &params(MOST_TILT)).unwrap();
        let more = eval(variant, &inputs, &params(MOST_TILT * 1.001));
        if r.limit == Limit::Largest {
            assert_eq!(more, Err(ConstructError::InvalidParams { field: "angular_threshold" }), "{variant}");
        } else {
            more.unwrap();
        }
        // Where it is not read, it changes nothing.
        if r.limit == Limit::Unused {
            assert_eq!(eval(variant, &inputs, &params(0.0)), eval(variant, &inputs, &params(1.0)), "{variant}");
        }
    }
}

/// The distance of two planes that are not quite parallel is taken from the first, so the order counts.
#[test]
fn the_order_of_two_planes() {
    let a = plane([0.2, 0.0, 0.02], [0.0005f64.sin(), 0.0, 0.0005f64.cos()]);
    let b = plane([0.0; 3], [0.0, 0.0, 1.0]);
    let (one, _) = eval("plane_plane_distance", &[a.clone(), b.clone()], &tilting()).unwrap();
    let (other, d) = eval("plane_plane_distance", &[b, a], &tilting()).unwrap();
    assert!((one - 0.02).abs() < 1e-15 && (other - 0.0201).abs() < 1e-8, "{one} {other}");
    assert_eq!(d.at, Some([0.0; 3]));
}

/// AC-4: wrong kinds, parameters that are missing, and parameters that would do nothing.
#[test]
fn ac4_refusals() {
    let (z, o) = ([0.0, 0.0, 1.0], [0.0; 3]);
    let of = |p| InputKind::Feature(p);
    let pair = [point(o), plane(o, z)];
    let e = eval("line_plane_angle", &pair, &plain()).unwrap_err();
    assert_eq!(
        e,
        ConstructError::WrongInputKind { index: 0, expected: of(Primitive::Line3), got: of(Primitive::Point) }
    );
    let e = eval("centre_centre", &pair, &plain()).unwrap_err();
    assert_eq!(
        e,
        ConstructError::WrongInputKind { index: 1, expected: InputKind::AnyFeature, got: of(Primitive::Plane) }
    );
    // The order is that of the row.
    let back = [pair[1].clone(), pair[0].clone()];
    let e = eval("point_plane", &back, &plain()).unwrap_err();
    assert!(matches!(e, ConstructError::WrongInputKind { index: 0, .. }), "{e:?}");

    let up = |t| toward_params(plain(), t).unwrap();
    for variant in ["point_plane", "deviation_along"] {
        let pair = [point([0.0, 0.0, 2.0]), if variant == "point_plane" { plane(o, z) } else { point(o) }];
        assert_eq!(eval(variant, &pair, &up(z)).unwrap().0, 2.0);
        let missing = Err(ConstructError::MissingParam { name: "toward_x" });
        assert_eq!(eval(variant, &pair, &plain()), missing, "{variant}");
        // Each of the three has to be there, also one that would be 0.
        for left_out in TOWARD {
            let named = TOWARD.iter().zip([0.0, 0.0, 1.0]).filter(|(name, _)| **name != left_out);
            let two = named.fold(plain(), |p, (name, x)| p.with(name, QuantityKind::Dimensionless, x).unwrap());
            let missing = Err(ConstructError::MissingParam { name: left_out });
            assert_eq!(eval(variant, &pair, &two), missing, "{variant}");
        }
        assert_eq!(eval(variant, &pair, &up(o)), Err(ConstructError::InvalidParams { field: "toward" }), "{variant}");
        let more = up(z).with("distance", QuantityKind::Length, 1.0).unwrap();
        let unknown = Err(ConstructError::InvalidParams { field: "distance" });
        assert_eq!(eval(variant, &pair, &more), unknown, "{variant}");
    }
    // A direction in the plane names neither of its sides.
    assert_eq!(
        eval("point_plane", &[point(z), plane(o, z)], &up([1.0, 0.0, 0.05])),
        Err(ConstructError::InvalidParams { field: "toward" })
    );
    // It is refused where it would do nothing.
    assert_eq!(
        eval("point_point", &[point(z), point(o)], &up(z)),
        Err(ConstructError::InvalidParams { field: "toward_x" })
    );
}

/// What each kind of feature with a centre gives as its centre.
#[test]
fn every_centred_kind_has_its_centre() {
    use FittedFeature as F;
    let (c, n, d) = ([1.0, 2.0, 2.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let all = [
        F::Point { c },
        F::Circle3 { c, n, r: 1.0 },
        F::Sphere { c, r: 1.0 },
        F::Torus { c, n, major_r: 2.0, minor_r: 1.0 },
        F::Slot { c, n, d, length: 2.0, width: 1.0 },
        F::Rectangle { c, n, d, length: 2.0, width: 1.0 },
        F::Ellipse { c, n, d, a: 2.0, b: 1.0 },
    ];
    let row = RelationRow::find("centre_centre").unwrap();
    assert_eq!(all.iter().map(FittedFeature::primitive).collect::<Vec<_>>(), row.first);
    for f in all {
        assert_eq!(eval("centre_centre", &[f.clone(), point([0.0; 3])], &plain()).unwrap().0, 3.0);
        assert_eq!(eval("centre_centre", &[point([0.0; 3]), f], &plain()).unwrap().0, 3.0);
    }
}

/// AC-5: recomputing after a change gives what a fresh evaluation gives, and all the output digests
/// are the same on every platform the tests run on.
#[test]
fn ac5_harness_on_all_fixture_rows_and_cross_target_output_pin() {
    let mut pins = String::new();
    for (variant, tsv) in FIXTURES {
        let cases = cases(variant, tsv);
        let geometry = |i: usize| cases[i % cases.len()].0.clone().map(ElementGeom::Feature);
        let mut all = String::new();
        for (i, (_, params, _)) in cases.iter().enumerate() {
            let outcome = harness::check(|| relate(variant), params, &geometry(i), &geometry(i + 1)).unwrap();
            match outcome {
                Ok(ev) => all.push_str(ev.output_digest().as_str()),
                Err(e) => all.push_str(&format!("{e:?}")),
            }
            all.push('\n');
        }
        pins.push_str(&format!("{variant} {}\n", fid_kci::kci::sha256_digest(all.as_bytes()).as_str()));
    }
    assert_eq!(
        fid_kci::kci::sha256_digest(pins.as_bytes()).as_str(),
        "sha256:9741e41f6acbbf73a5ea8f0cc5c16b183a6711f846d88b195fae43e9e765601b",
        "{pins}"
    );
}

/// REQ-005: the table is sorted, says what the code does, and has a pinned digest.
#[test]
fn the_table_as_data() {
    let variants: Vec<&str> = RELATIONS.iter().map(|r| r.variant).collect();
    assert!(variants.windows(2).all(|w| w[0] < w[1]));
    let mut tags: Vec<Relation> = RELATIONS.iter().map(|r| r.relation).collect();
    tags.dedup();
    assert_eq!(tags.len(), 14);
    for (r, card) in RELATIONS.iter().zip(CARDS) {
        assert_eq!(r.algorithm, format!("construct.relate.{}@1.0.0", r.variant));
        assert_eq!(r.algorithm_id().unwrap().to_string(), r.algorithm);
        assert_eq!(r.output == QuantityKind::Angle, r.variant.ends_with("_angle"));
        assert!(card.contains(&format!("\nid = \"{}\"\n", r.algorithm)), "{}", r.variant);
    }
    assert!(RelationRow::find("plane_line_angle").is_none());
    let json = String::from_utf8(table_json()).unwrap();
    let row = r#"{"algorithm":"construct.relate.point_plane@1.0.0","angular_threshold":"unused","first":["point"],"output":"length","second":["plane"],"sign":"toward","unit":"m","variant":"point_plane"}"#;
    assert!(json.starts_with(r#"{"format":"construct.relations@1","rows":[{"algorithm":"#) && json.contains(row));
    assert_eq!(table_digest().as_str(), "sha256:77608ca9751d7b8e1032a41379014de66f38f5f1a2bccec764e98063a441b577");
}
