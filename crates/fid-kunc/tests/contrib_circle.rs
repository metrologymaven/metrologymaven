//! UNC.MODEL.CONTRIB.CIRC: the fitted circle against `fixtures/unc/model/contrib/circle_cases.json`, which
//! `make_circle_cases.py` works out with rational numbers and by trying every vertex.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::f64::consts::TAU;

use fid_kci::KernelAlgorithm;
use fid_kunc::contrib::circle::{
    ls_diameter_spread, port, slopes, value, CircleError, CircleParams, CircleTangent, FitMethod, Output, ALGORITHM_ID,
    MAX_POINTS,
};
use fid_kunc::contrib::operators::{ports_fit, traits, Operator, OperatorAlgorithm};
use fid_kunc::dist::UnitCode;
use fid_kunc::model::{InPort, OperatorNode, OutPort};
use fid_kunc::prop::lpu::tan::{OperatorTangent, ScalarView};
use fid_kunc::tangent_harness::check_provider;
use FitMethod::{Circumscribed, Inscribed, LeastSquares, MinimumZone};
use Output::{Diameter, Roundness};

const METHODS: [FitMethod; 4] = [LeastSquares, MinimumZone, Circumscribed, Inscribed];

fn numbers(block: &str, key: &str) -> Vec<f64> {
    let rest = block.split_once(&format!("\"{key}\": ")).unwrap().1;
    let end = if rest.starts_with('[') { rest.find(']').unwrap() } else { rest.find('\n').unwrap() };
    let bits = |s: &str| f64::from_bits(u64::from_str_radix(s, 16).unwrap());
    rest[..end].split('"').skip(1).step_by(2).map(bits).collect()
}

fn even(n: usize) -> Vec<[f64; 2]> {
    (0..n).map(|i| (TAU * i as f64 / n as f64).sin_cos()).map(|(y, x)| [x, y]).collect()
}

fn at(degrees: &[f64]) -> Vec<[f64; 2]> {
    degrees.iter().map(|a| a.to_radians().sin_cos()).map(|(y, x)| [x, y]).collect()
}

fn largest(d: &[f64]) -> f64 {
    d.iter().fold(0.0, |m, d| d.abs().max(m))
}

/// AC-1.
#[test]
fn the_reference_values() {
    let text = include_str!("../../../fixtures/unc/model/contrib/circle_cases.json");
    let mut seen = [0; 4];
    for block in text.split("\"name\": ").skip(1) {
        let name = block.lines().next().unwrap();
        let k = ["ls", "mz", "mc", "mi"].iter().position(|m| block.contains(&format!("\"method\": \"{m}\""))).unwrap();
        let directions: Vec<[f64; 2]> = numbers(block, "directions").chunks(2).map(|c| [c[0], c[1]]).collect();
        let d = numbers(block, "d");
        for (output, key) in [(Diameter, "diameter"), (Roundness, "roundness")] {
            let p = CircleParams::new(directions.clone(), METHODS[k], output);
            if output == Roundness && k > 1 {
                assert!(block.contains("\"roundness\": null"));
                assert_eq!(p, Err(CircleError::Params("no_roundness")));
                continue;
            }
            let p = p.unwrap();
            let (got, want) = (value(&p, &d).unwrap(), numbers(block, key)[0]);
            assert!((got - want).abs() <= 1e-12 * largest(&d), "{name} {k} {key}: {got:e} {want:e}");
            // The parameters survive the way through a model.
            assert_eq!(CircleParams::from_canonical(&p.canonical_bytes().unwrap()).unwrap(), p);
        }
        seen[k] += 1;
    }
    assert!(seen.iter().sum::<i32>() == 54 && seen.iter().all(|n| *n >= 13), "{seen:?}");
}

/// AC-2 and the uneven arrangement: with points at 0, 90 and 180 degrees the circle is fixed by the three. The centre
/// is at `x = (d0 - d2) / 2`, the radius `(d0 + d2) / 2`, so the diameter is `d0 + d2` and the point at 90 degrees
/// moves the centre only.
#[test]
fn the_derivatives_of_the_least_squares_diameter() {
    for n in [3, 4, 5, 8, 25, 64] {
        let p = CircleParams::new(even(n), LeastSquares, Diameter).unwrap();
        assert!(slopes(&p).unwrap().iter().all(|s| (s - 2.0 / n as f64).abs() < 1e-15), "{n}");
        assert!((ls_diameter_spread(&even(n)).unwrap() - 2.0 / (n as f64).sqrt()).abs() < 1e-15, "{n}");
    }
    // The spread has no limit of 64 points.
    assert!((ls_diameter_spread(&even(10_000)).unwrap() - 0.02).abs() < 1e-12);
    let half = at(&[0.0, 90.0, 180.0]);
    let p = CircleParams::new(half.clone(), LeastSquares, Diameter).unwrap();
    let got = slopes(&p).unwrap();
    assert!(got.iter().zip([1.0, 0.0, 1.0]).all(|(g, w)| (g - w).abs() < 1e-15), "{got:?}");
    assert!((ls_diameter_spread(&half).unwrap() - 2f64.sqrt()).abs() < 1e-15);
    // A short arc: at -a, 0 and a the radius is (d1 cos a - (d0 + d2) / 2) / (cos a - 1).
    let c = 10f64.to_radians().cos();
    let want = 2.0 * (c * c + 0.5).sqrt() / (1.0 - c);
    let got = ls_diameter_spread(&at(&[-10.0, 0.0, 10.0])).unwrap();
    assert!((got / want - 1.0).abs() < 1e-11 && got > 150.0, "{got} {want}");
    let of = |d: Vec<[f64; 2]>| ls_diameter_spread(&d).unwrap_err().code();
    assert_eq!(
        (of(even(2)), of(vec![[1.0, 0.0]; 5]), of(vec![[2.0, 0.0]; 3])),
        ("point_count", "undetermined", "direction")
    );

    let tangent = CircleTangent::new().unwrap();
    let points = tangent.sample_points();
    assert_eq!(points.len(), 2);
    let eval = |params: &[u8], d: &[f64]| Ok(vec![value(&CircleParams::from_canonical(params).unwrap(), d).unwrap()]);
    check_provider(&tangent, &eval).unwrap();
    let mut wrong = points[0].inputs.clone();
    wrong[0].unit = UnitCode::One;
    assert_eq!(tangent.jacobian(&points[0].params, &wrong).unwrap_err().code, "unit");
    // Every other output has none.
    for method in METHODS {
        for output in [Diameter, Roundness] {
            let Ok(p) = CircleParams::new(even(4), method, output) else {
                assert!(output == Roundness && matches!(method, Circumscribed | Inscribed));
                continue;
            };
            let inputs = vec![ScalarView { value: 1e-6, unit: UnitCode::Metre }; 4];
            let got = tangent.jacobian(&p.canonical_bytes().unwrap(), &inputs);
            match (method, output) {
                (LeastSquares, Diameter) => assert!(got.is_ok()),
                _ => assert_eq!(got.unwrap_err().code, "no_derivative"),
            }
        }
    }
}

/// AC-3, and a moved circle changes neither.
#[test]
fn the_same_deviation_everywhere_changes_the_size_only() {
    let uneven = at(&[3.0, 10.0, 100.0, 170.0, 171.0, 280.0]);
    for directions in [even(8), uneven] {
        for method in METHODS {
            let diameter = CircleParams::new(directions.clone(), method, Diameter).unwrap();
            // Where there is none, the least-squares one is looked at again.
            let of = if matches!(method, Circumscribed | Inscribed) { LeastSquares } else { method };
            let roundness = CircleParams::new(directions.clone(), of, Roundness).unwrap();
            let same = vec![3e-6; directions.len()];
            assert!((value(&diameter, &same).unwrap() - 6e-6).abs() < 1e-18, "{method:?}");
            assert!(value(&roundness, &same).unwrap().abs() < 1e-18, "{method:?}");
            let moved: Vec<f64> = directions.iter().map(|[x, y]| 2e-6 * x - 5e-6 * y).collect();
            assert!(value(&diameter, &moved).unwrap().abs() < 1e-17, "{method:?}");
            assert!(value(&roundness, &moved).unwrap().abs() < 1e-17, "{method:?}");
            let none = vec![0.0; directions.len()];
            assert_eq!((value(&diameter, &none), value(&roundness, &none)), (Ok(0.0), Ok(0.0)));
        }
    }
}

/// Many arrangements: the properties that define each circle hold, also with points at the same place, equal
/// deviations and neighbours close together.
#[test]
fn every_circle_is_what_its_name_says() {
    let mut state = 12345u64;
    let mut random = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    let (mut seen, mut zones) = (0, 0);
    for round in 0..3000 {
        let n = 4 + (random() * 61.0) as usize;
        let mut angles: Vec<f64> = (0..n).map(|_| random() * 360.0).collect();
        let mut d: Vec<f64> = (0..n).map(|_| (random() - 0.5) * 1e-5).collect();
        match round % 4 {
            0 => (0..n / 2).for_each(|i| angles[i] = angles[n - 1 - i]),
            1 => d.iter_mut().for_each(|d| *d = (*d * 2e5).round() * 1e-6),
            2 => (0..n / 2).for_each(|i| angles[i] = angles[n - 1 - i] + 1e-6),
            _ => {}
        }
        let directions = at(&angles);
        let of = |method, output, d: &[f64]| {
            CircleParams::new(directions.clone(), method, output).map(|p| value(&p, d).unwrap())
        };
        // Only a gap is a reason to refuse one of these.
        let (Ok(mc), Ok(mi)) = (of(Circumscribed, Diameter, &d), of(Inscribed, Diameter, &d)) else {
            assert_eq!(of(Circumscribed, Diameter, &d), Err(CircleError::Params("gap")));
            continue;
        };
        let slack = 1e-12 * largest(&d);
        // No other centre has a smaller circle around the points or a larger one inside them.
        for _ in 0..20 {
            let (a, b) = ((random() - 0.5) * 1e-5, (random() - 0.5) * 1e-5);
            let left = || directions.iter().zip(&d).map(|([x, y], d)| 2.0 * (d - a * x - b * y));
            assert!(left().fold(f64::MIN, f64::max) >= mc - slack && left().fold(f64::MAX, f64::min) <= mi + slack);
        }
        let turned: Vec<f64> = d.iter().map(|d| -d).collect();
        assert!((of(Circumscribed, Diameter, &turned).unwrap() + mi).abs() <= slack);
        let ls = of(LeastSquares, Roundness, &d).unwrap();
        match of(MinimumZone, Roundness, &d) {
            Ok(mz) => {
                assert!(mz <= ls + slack && (of(MinimumZone, Roundness, &turned).unwrap() - mz).abs() <= slack);
                zones += 1;
            }
            Err(e) => assert_eq!(e, CircleError::Params("too_close")),
        }
        seen += 1;
    }
    assert!(seen > 2000 && zones > 300, "{seen} {zones}");
}

/// AC-6: the order of the points changes nothing, also where two opposite points or four in a cross carry the circle.
/// With deviations of 0, 1 and 2 um on evenly spread points that is most of the time.
#[test]
fn the_order_of_the_points_does_not_matter() {
    let mut state = 99u64;
    let mut below = |n: usize| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((state >> 33) % n as u64) as usize
    };
    for round in 0..600 {
        let n = 4 + round % 9;
        let mut points: Vec<([f64; 2], f64)> = even(n).into_iter().map(|p| (p, below(3) as f64 * 1e-6)).collect();
        let mut first = Vec::new();
        for turn in 0..4 {
            let (directions, d): (Vec<[f64; 2]>, Vec<f64>) = points.iter().copied().unzip();
            let cases = [
                (LeastSquares, Diameter),
                (LeastSquares, Roundness),
                (MinimumZone, Diameter),
                (MinimumZone, Roundness),
                (Circumscribed, Diameter),
                (Inscribed, Diameter),
            ];
            let of =
                |(method, output)| value(&CircleParams::new(directions.clone(), method, output).unwrap(), &d).unwrap();
            let got = cases.map(of);
            if turn == 0 {
                first = got.to_vec();
            }
            assert!(got.iter().zip(&first).all(|(a, b)| (a - b).abs() <= 2e-18), "{round}: {got:?} {first:?}");
            (1..n).for_each(|i| points.swap(i, below(i + 1)));
        }
    }
    for method in [Circumscribed, Inscribed] {
        assert_eq!(CircleParams::new(even(4), method, Roundness), Err(CircleError::Params("no_roundness")));
    }
    // Neighbours half a degree apart, and a second reading at the same place.
    let of = |more: f64| CircleParams::new([even(4), at(&[more])].concat(), MinimumZone, Diameter).map(|_| ());
    assert_eq!(
        (of(0.5), of(90.0), of(0.6)),
        (Err(CircleError::Params("too_close")), Err(CircleError::Params("too_close")), Ok(()))
    );
}

/// AC-4.
#[test]
fn what_is_no_circle_is_refused() {
    let new = |d: &[[f64; 2]], m| CircleParams::new(d.to_vec(), m, Diameter).map(|_| ());
    let refused = |reason| Err(CircleError::Params(reason));
    let short = at(&[0.0, 60.0, 120.0, 170.0]);
    for method in METHODS {
        assert_eq!(new(&even(2), method), refused("point_count"));
        assert_eq!(new(&even(MAX_POINTS + 1), method), refused("point_count"));
        assert_eq!(new(&even(MAX_POINTS), method), Ok(()));
        for bad in [[1.0, 1e-4], [0.0, 0.0], [f64::NAN, 0.0], [f64::INFINITY, 0.0], [f64::MAX, 0.0]] {
            assert_eq!(new(&[even(4), vec![bad]].concat(), method), refused("direction"));
        }
        let gap = matches!(method, Circumscribed | Inscribed);
        assert_eq!(new(&short, method), if gap { refused("gap") } else { Ok(()) });
        // A minimum zone needs its points apart in any case.
        let open = if method == MinimumZone { "too_close" } else { "undetermined" };
        // Exactly half a circle is a gap too: the circle could move out that way without end or with a tie.
        assert_eq!(new(&at(&[0.0, 45.0, 90.0, 180.0]), method), if gap { refused("gap") } else { Ok(()) });
        assert_eq!(new(&at(&[20.0, 20.0, 200.0, 200.0]), method), refused(if gap { "gap" } else { open }));
        assert_eq!(new(&[[1.0, 0.0]; 6], method), refused(open));
        // Neighbours a rounding apart, in either order, are no gap.
        let c = 0.5f64.sqrt();
        let twice = |a: f64, b: f64| [even(4), vec![[a, b], [b, a], [a, a], [b, b]]].concat();
        let want = if method == MinimumZone { refused("too_close") } else { Ok(()) };
        assert_eq!((new(&twice(c, c.next_up()), method), new(&twice(c.next_up(), c), method)), (want, want));
        let p = CircleParams::new(even(5), method, Diameter).unwrap();
        assert_eq!(
            (value(&p, &[1.0; 4]), value(&p, &[1.0; 6])),
            (Err(CircleError::InputCount), Err(CircleError::InputCount))
        );
        for bad in [f64::NAN, f64::INFINITY] {
            assert_eq!(value(&p, &[0.0, 0.0, bad, 0.0, 0.0]), Err(CircleError::NotFinite));
        }
        // Of numbers near the largest one there is a finite result or none.
        let far = value(&p, &[f64::MAX, f64::MAX, -f64::MAX, 0.0, f64::MAX]);
        assert!(far.is_err() || far.is_ok_and(f64::is_finite), "{method:?}");
    }
    assert_eq!(new(&even(3), MinimumZone), refused("point_count"));
    assert_eq!(new(&at(&[0.0, 90.0, 180.0]), LeastSquares), Ok(()));

    let good =
        String::from_utf8(CircleParams::new(even(4), LeastSquares, Diameter).unwrap().canonical_bytes().unwrap())
            .unwrap();
    let read = |s: String| CircleParams::from_canonical(s.as_bytes()).unwrap_err().code();
    let one = "[\"3ff0000000000000\",\"0000000000000000\"]";
    assert!(good.contains(one));
    for (from, to, code) in [
        ("\"ls\"", "\"lsq\"", "method"),
        ("\"ls\"", "[]", "method"),
        ("\"diameter\"", "\"radius\"", "output"),
        ("\"output\"", "\"outputs\"", "unknown_key"),
        (",\"output\":\"diameter\"", "", "missing_key"),
        (one, "[\"3ff0000000000000\"]", "direction"),
        (one, "\"x\"", "direction"),
        ("3ff0000000000000", "3FF0000000000000", "not_canonical_f64"),
        ("3ff0000000000000", "1", "not_canonical_f64"),
    ] {
        assert_eq!(read(good.replacen(from, to, 1)), code, "{from} {to}");
    }
    assert_eq!((read("[]".into()), read("{".into())), ("not_object", "not_json"));
}

/// The entry in the table of operators.
#[test]
fn the_entry_in_the_table() {
    assert!(!traits(ALGORITHM_ID).holds_size && !traits(ALGORITHM_ID).corrects_value);
    let (id, version) = ALGORITHM_ID.split_once('@').unwrap();
    let p = CircleParams::new(even(4), MinimumZone, Roundness).unwrap();
    let node = |first: &str, unit, arity, n: usize, out| OperatorNode {
        id: "n".into(),
        algorithm_id: id.into(),
        algorithm_version: version.into(),
        params: p.to_json(),
        ports_in: (0..n)
            .map(|i| InPort {
                name: if i == 0 { first.into() } else { port(i) },
                quantity_kind: "q".into(),
                unit,
                arity,
            })
            .collect(),
        ports_out: vec![OutPort { name: "y".into(), quantity_kind: "q".into(), unit: out }],
    };
    let (m, one) = (UnitCode::Metre, UnitCode::One);
    assert!(ports_fit(&node("d0", m, 1, 4, m)));
    let others =
        [("e0", m, 1, 4, m), ("d0", one, 1, 4, m), ("d0", m, 2, 4, m), ("d0", m, 1, 3, m), ("d0", m, 1, 4, one)];
    for (first, unit, arity, n, out) in others {
        assert!(!ports_fit(&node(first, unit, arity, n, out)));
    }
    let a = OperatorAlgorithm::new(Operator::FitCircle).unwrap();
    let bytes = p.canonical_bytes().unwrap();
    let blobs = [1e-6f64, -1e-6, 1e-6, -1e-6].map(f64::to_le_bytes);
    let inputs: Vec<&[u8]> = blobs.iter().map(|b| b.as_slice()).collect();
    let y = f64::from_le_bytes(a.run(&bytes, None, &inputs).unwrap().try_into().unwrap());
    assert!((y - 2e-6).abs() < 1e-18);
    let e = a.run(&bytes, None, &inputs[..3]).unwrap_err();
    assert_eq!((e.code(), e.reason()), ("algorithm_failed", Some("input_count")));
    assert!(a.run(&bytes, Some(1), &inputs).is_err());
}
