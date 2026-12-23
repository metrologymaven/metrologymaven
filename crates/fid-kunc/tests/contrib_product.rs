//! UNC.MODEL.CONTRIB.PROD: products and quotients against `fixtures/unc/model/contrib/product_cases.json`, which
//! `make_product_cases.py` works out with rational numbers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kci::KernelAlgorithm;
use fid_kunc::contrib::operators::{ports_fit, traits, Operator, OperatorAlgorithm};
use fid_kunc::contrib::product::{
    slopes, value, Power, ProductError, ProductParams, ProductTangent, ALGORITHM_ID, MAX_TERMS, REL_BOUND,
};
use fid_kunc::dist::UnitCode;
use fid_kunc::model::{InPort, OperatorNode, OutPort};
use fid_kunc::prop::lpu::tan::OperatorTangent;
use fid_kunc::tangent_harness::check_provider;

const M: UnitCode = UnitCode::Metre;
const ONE: UnitCode = UnitCode::One;

fn bits(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

/// The strings after `"key": [` up to `]`, or the one after `"key": `.
fn strings(block: &str, key: &str) -> Vec<String> {
    let rest = block.split_once(&format!("\"{key}\": ")).unwrap().1;
    let end = if rest.starts_with('[') { rest.find(']').unwrap() } else { rest.find('\n').unwrap() };
    rest[..end].split('"').skip(1).step_by(2).map(str::to_owned).collect()
}

fn params(factor: f64, powers: &[i8]) -> ProductParams {
    let terms = powers.iter().enumerate().map(|(i, &power)| Power { port: format!("x{i}"), unit: ONE, power });
    ProductParams::new(factor, terms.collect(), ONE).unwrap()
}

/// AC-1.
#[test]
fn the_reference_values() {
    let text = include_str!("../../../fixtures/unc/model/contrib/product_cases.json");
    let mut seen = 0;
    for block in text.split("\"name\": ").skip(1) {
        let numbers = |key: &str| strings(block, key).iter().map(|s| bits(s)).collect::<Vec<f64>>();
        let powers: Vec<i8> = strings(block, "p").iter().map(|p| p.parse().unwrap()).collect();
        let (p, x) = (params(numbers("f")[0], &powers), numbers("x"));
        let name = block.lines().next().unwrap();
        let operations: f64 = powers.iter().map(|p| f64::from(p.unsigned_abs())).sum();
        // The reference is rounded once itself.
        let close = |got: f64, want: f64, more: f64| {
            assert!((got - want).abs() <= REL_BOUND * (operations + more + 1.0) * want.abs(), "{name}: {got} {want}");
            assert!(got != 0.0 || got.to_bits() == 0, "{name}");
        };
        close(value(&p, &x).unwrap(), numbers("y")[0], 0.0);
        let (got, want) = (slopes(&p, &x).unwrap(), numbers("d"));
        assert_eq!(got.len(), want.len());
        got.iter().zip(want).for_each(|(g, w)| close(*g, w, 1.0));
        seen += 1;
    }
    assert_eq!(seen, 70);
}

/// AC-2: there is no number where it would have lost its digits.
#[test]
fn values_without_a_result() {
    let of = |powers: &[i8], x: &[f64]| value(&params(1.0, powers), x).map_err(|e| e.code());
    assert_eq!(of(&[1, -1], &[1.0, 0.0]), Err("division_by_zero"));
    assert_eq!(of(&[1, -1], &[0.0, 0.0]), Err("division_by_zero"));
    assert_eq!(of(&[2, 2], &[1e100, 1e100]), Err("numeric"));
    assert_eq!(of(&[2, 1], &[1e-200, 1e300]), Err("numeric"), "zero on the way");
    assert_eq!(of(&[2, 1], &[1e-155, 1e10]), Err("numeric"), "subnormal on the way");
    assert_eq!(of(&[-1], &[1e-310]), Err("numeric"));
    // The value exists, and on the way to a derivative a partial product does not.
    let p = params(1.0, &[2, -2]);
    assert!(value(&p, &[1e150, 1e149]).is_ok());
    assert_eq!(slopes(&p, &[1e150, 1e149]).unwrap_err().code(), "numeric");
    assert_eq!(of(&[1, 1], &[1.0]), Err("input_count"));
    assert_eq!(of(&[1], &[1.0, 2.0]), Err("input_count"));
    assert_eq!(of(&[1], &[f64::NAN]), Err("not_finite"));
    assert_eq!(of(&[1, 1], &[-0.0, 5.0]).map(f64::to_bits), Ok(0));
}

/// AC-3.
#[test]
fn refused_parameters() {
    let term = |port: &str, unit, power| Power { port: port.into(), unit, power };
    let code = |factor, terms: Vec<Power>, unit| ProductParams::new(factor, terms, unit).unwrap_err().code();
    let one = || vec![term("a", ONE, 1)];
    assert_eq!(code(0.0, one(), ONE), "factor_zero");
    assert_eq!(code(f64::INFINITY, one(), ONE), "factor_not_finite");
    assert_eq!(code(1.0, vec![], ONE), "term_count");
    assert_eq!(code(1.0, (0..=MAX_TERMS).map(|i| term(&format!("x{i}"), ONE, 1)).collect(), ONE), "term_count");
    assert_eq!(code(1.0, vec![term("a", ONE, 0)], ONE), "power");
    assert_eq!(code(1.0, vec![term("a", ONE, 5)], ONE), "power");
    assert_eq!(code(1.0, vec![term("a", ONE, -5)], ONE), "power");
    assert_eq!(code(1.0, vec![term("a", ONE, 1), term("a", ONE, 1)], ONE), "port_name");
    // An area is no length, and a length times an expansion needs a temperature.
    let (k, per) = (UnitCode::Kelvin, UnitCode::PerKelvin);
    assert_eq!(code(1.0, vec![term("a", M, 2)], M), "dimension");
    assert_eq!(code(1.0, vec![term("a", M, 1), term("alpha", per, 1)], M), "dimension");
    let expansion = vec![term("a", M, 1), term("alpha", per, 1), term("t", k, 1)];
    let p = ProductParams::new(1.0, expansion, M).unwrap();
    // A radius times an angle is a length.
    assert!(ProductParams::new(1.0, vec![term("r", M, 1), term("phi", UnitCode::Radian, 1)], M).is_ok());

    let bytes = p.canonical_bytes().unwrap();
    assert_eq!(ProductParams::from_canonical(&bytes).unwrap(), p);
    let text = String::from_utf8(bytes).unwrap();
    for (from, to, why) in [
        (r#""port":"a","power":"1""#, r#""port":"a","power":"1.5""#, "power"),
        (r#""port":"a","power":"1""#, r#""port":"a","power":"+1""#, "power"),
        (r#""port":"a","power":"1""#, r#""port":"a","power":"01""#, "power"),
        (r#""port":"a","power":"1","#, r#""port":"a","#, "missing_key"),
        (r#""factor":"3ff"#, r#""factor":"3FF"#, "not_canonical_f64"),
        (r#""factor""#, r#""faktor""#, "unknown_key"),
    ] {
        assert!(text.contains(from), "{from}");
        let e = ProductParams::from_canonical(text.replace(from, to).as_bytes()).unwrap_err();
        assert_eq!(e.code(), why, "{to}");
    }
    let wrong = text.replacen("\"unit\":\"si:m\"", "\"unit\":\"mm\"", 1);
    assert_eq!(ProductParams::from_canonical(wrong.as_bytes()).unwrap_err(), ProductError::Params("unit"));
}

/// AC-4, and the operator as an algorithm with its card.
#[test]
fn derivatives_ports_and_the_table() {
    let tangent = ProductTangent::new().unwrap();
    let points = tangent.sample_points();
    assert_eq!(points.len(), 2);
    let eval = |params: &[u8], x: &[f64]| Ok(vec![value(&ProductParams::from_canonical(params).unwrap(), x).unwrap()]);
    check_provider(&tangent, &eval).unwrap();
    let mut wrong = points[0].inputs.clone();
    wrong[0].unit = ONE;
    assert_eq!(tangent.jacobian(&points[0].params, &wrong).unwrap_err().code, "unit");

    assert!(!traits(ALGORITHM_ID).holds_size && !traits(ALGORITHM_ID).corrects_value);
    let (id, version) = ALGORITHM_ID.split_once('@').unwrap();
    let p = ProductParams::new(1.0, vec![Power { port: "a".into(), unit: M, power: 1 }], M).unwrap();
    let node = |port: &str, unit, arity, out| OperatorNode {
        id: "n".into(),
        algorithm_id: id.into(),
        algorithm_version: version.into(),
        params: p.to_json(),
        ports_in: vec![InPort { name: port.into(), quantity_kind: "q".into(), unit, arity }],
        ports_out: vec![OutPort { name: "y".into(), quantity_kind: "q".into(), unit: out }],
    };
    assert!(ports_fit(&node("a", M, 1, M)));
    for other in [node("b", M, 1, M), node("a", ONE, 1, M), node("a", M, 2, M), node("a", M, 1, ONE)] {
        assert!(!ports_fit(&other));
    }
    let a = OperatorAlgorithm::new(Operator::Product).unwrap();
    let bytes = params(2.0, &[1, -1]).canonical_bytes().unwrap();
    let blob = |x: f64| x.to_le_bytes();
    assert_eq!(a.run(&bytes, None, &[&blob(3.0), &blob(4.0)]).unwrap(), blob(1.5));
    let e = a.run(&bytes, None, &[&blob(3.0), &blob(0.0)]).unwrap_err();
    assert_eq!((e.code(), e.reason()), ("algorithm_failed", Some("division_by_zero")));
    assert!(a.run(&bytes, Some(1), &[&blob(3.0), &blob(4.0)]).is_err());
}
