//! UNC.MODEL.CONTRIB.LIN: the weighted sum of a budget against `fixtures/unc/model/contrib/linear_cases.json`,
//! which `make_linear_cases.py` works out with rational numbers, and the operators as kernel algorithms.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kci::kci::json::Json;
use fid_kci::{parse_card, KernelAlgorithm, KernelError};
use fid_kunc::contrib::linear::{
    value, LinearError, LinearParams, LinearTangent, Term, ALGORITHM_ID, MAX_TERMS, REL_BOUND,
};
use fid_kunc::contrib::operators::{ports_fit, tangents, traits, Operator, OperatorAlgorithm, Traits};
use fid_kunc::dist::UnitCode;
use fid_kunc::model::{InPort, OperatorNode, OutPort};
use fid_kunc::prop::lpu::tan::OperatorTangent;
use fid_kunc::tangent_harness::check_provider;

const M: UnitCode = UnitCode::Metre;
const K: UnitCode = UnitCode::Kelvin;

fn bits(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

/// The strings after `"key": [` up to `]`, or the one after `"key": `.
fn strings(block: &str, key: &str) -> Vec<String> {
    let rest = block.split_once(&format!("\"{key}\": ")).unwrap().1;
    let end = if rest.starts_with('[') { rest.find(']').unwrap() } else { rest.find('\n').unwrap() };
    rest[..end].split('"').skip(1).step_by(2).map(str::to_owned).collect()
}

fn params(c: &[f64]) -> LinearParams {
    let terms = c.iter().enumerate().map(|(i, &factor)| Term { port: format!("x{i}"), unit: M, factor });
    LinearParams::new(terms.collect(), M).unwrap()
}

#[test]
fn the_reference_values() {
    let text = include_str!("../../../fixtures/unc/model/contrib/linear_cases.json");
    let cases = text.split_once("\"budgets\"").unwrap().0;
    let mut seen = 0;
    for block in cases.split("\"name\": ").skip(1) {
        let numbers = |key: &str| strings(block, key).iter().map(|s| bits(s)).collect::<Vec<f64>>();
        let (c, x, y, size) = (numbers("c"), numbers("x"), numbers("y")[0], numbers("size")[0]);
        let got = value(&params(&c), &x).unwrap();
        assert!((got - y).abs() <= REL_BOUND * size, "{}: {got} {y}", block.lines().next().unwrap());
        assert!(got != 0.0 || got.to_bits() == 0);
        seen += 1;
    }
    assert_eq!(seen, 68);
}

/// What is refused and with which word. Nothing that is missing counts as zero.
#[test]
fn refusals() {
    let term = |port: &str, unit, factor| Term { port: port.into(), unit, factor };
    let code = |terms: Vec<Term>| LinearParams::new(terms, M).unwrap_err().code();
    assert_eq!(code(vec![]), "term_count");
    assert_eq!(code((0..=MAX_TERMS).map(|i| term(&format!("x{i}"), M, 1.0)).collect()), "term_count");
    assert_eq!(code(vec![term("a", M, 1.0), term("b", M, 0.0)]), "factor_zero");
    assert_eq!(code(vec![term("a", M, f64::NAN)]), "factor_not_finite");
    assert_eq!(code(vec![term("a", M, 1.0), term("a", M, 1.0)]), "port_name");
    let p = params(&[1.0, 1.0]);
    assert_eq!(value(&p, &[1.0]).unwrap_err(), LinearError::InputCount);
    assert_eq!(value(&p, &[1.0, 2.0, 3.0]).unwrap_err(), LinearError::InputCount);
    assert_eq!(value(&p, &[1.0, f64::INFINITY]).unwrap_err(), LinearError::NotFinite);
    assert_eq!(value(&p, &[f64::MAX, f64::MAX]).unwrap_err().code(), "numeric");
    assert_eq!(value(&p, &[-0.0, -0.0]).unwrap().to_bits(), 0);

    let bytes = p.canonical_bytes().unwrap();
    assert_eq!(LinearParams::from_canonical(&bytes).unwrap(), p);
    let text = String::from_utf8(bytes).unwrap();
    for (from, to, why) in [
        ("si:m\"}],\"unit\":\"si:m", "si:m\"}],\"unit\":\"mm", "unit"),
        ("\"terms\"", "\"term\"", "unknown_key"),
        ("3ff0000000000000\",\"port\":\"x0", "3FF0000000000000\",\"port\":\"x0", "not_canonical_f64"),
        ("3ff0000000000000\",\"port\":\"x0", "0000000000000000\",\"port\":\"x0", "factor_zero"),
        (",\"unit\":\"si:m\"}],", "}],", "missing_key"),
        ("{\"terms\"", "[\"terms\"", "not_json"),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        let e = LinearParams::from_canonical(text.replace(from, to).as_bytes()).unwrap_err();
        assert_eq!(e.code(), why, "{to}");
    }
}

fn node(id: &str, params: Json, ins: &[(&str, UnitCode, u32)], out: (&str, UnitCode)) -> OperatorNode {
    let (algorithm_id, version) = id.split_once('@').unwrap();
    let port = |&(name, unit, arity): &(&str, UnitCode, u32)| InPort {
        name: name.into(),
        quantity_kind: "q".into(),
        unit,
        arity,
    };
    OperatorNode {
        id: "n".into(),
        algorithm_id: algorithm_id.into(),
        algorithm_version: version.into(),
        params,
        ports_in: ins.iter().map(port).collect(),
        ports_out: vec![OutPort { name: out.0.into(), quantity_kind: "q".into(), unit: out.1 }],
    }
}

/// The ports of a node have to be those of the terms, because values come without a name and a unit.
#[test]
fn a_node_with_other_ports_does_not_fit() {
    let term = |port: &str, unit| Term { port: port.into(), unit, factor: 2.0 };
    let p = LinearParams::new(vec![term("a", M), term("t", K)], M).unwrap();
    let fits = |ins: &[(&str, UnitCode, u32)], out| ports_fit(&node(ALGORITHM_ID, p.to_json(), ins, out));
    assert!(fits(&[("a", M, 1), ("t", K, 1)], ("y", M)));
    for (ins, out) in [
        (&[("t", K, 1), ("a", M, 1)][..], ("y", M)),
        (&[("a", M, 1), ("t", M, 1)], ("y", M)),
        (&[("a", M, 2), ("t", K, 1)], ("y", M)),
        (&[("a", M, 1)], ("y", M)),
        (&[("a", M, 1), ("t", K, 1), ("b", M, 1)], ("y", M)),
        (&[("a", M, 1), ("t", K, 1)], ("y", K)),
        (&[("a", M, 1), ("t", K, 1)], ("z", M)),
    ] {
        assert!(!fits(ins, out), "{ins:?} {out:?}");
    }
    assert!(!ports_fit(&node(ALGORITHM_ID, Json::Obj(vec![]), &[("a", M, 1)], ("y", M))));
    let per = UnitCode::PerKelvin;
    let thermal =
        |ins: &[(&str, UnitCode, u32)], out| ports_fit(&node("unc.contrib.thermal@1.0.0", Json::Obj(vec![]), ins, out));
    assert!(thermal(&[("alpha_part", per, 1), ("t_part", K, 1)], ("deviation", M)));
    assert!(!thermal(&[("t_part", K, 1), ("alpha_part", per, 1)], ("deviation", M)));
    assert!(!thermal(&[("alpha_part", per, 1), ("t_part", K, 1), ("alpha_scale", per, 1)], ("deviation", M)));
    // One that is not known here is not judged here.
    assert!(ports_fit(&node("unc.op.other@1.0.0", Json::Obj(vec![]), &[], ("y", M))));
}

/// The derivatives are the factors, and the table of the shipped operators has all of them.
#[test]
fn derivatives_and_table() {
    let tangent = LinearTangent::new().unwrap();
    for point in tangent.sample_points() {
        let p = LinearParams::from_canonical(&point.params).unwrap();
        let out = tangent.jacobian(&point.params, &point.inputs).unwrap();
        let factors: Vec<f64> = p.terms().iter().map(|t| t.factor).collect();
        assert_eq!((out.jac.row(0).unwrap(), out.kinks.len()), (&factors[..], 0));
        let mut wrong = point.inputs.clone();
        wrong[0].unit = K;
        assert_eq!(tangent.jacobian(&point.params, &wrong).unwrap_err().code, "unit");
        assert_eq!(tangent.jacobian(&point.params, &wrong[..1]).unwrap_err().code, "input_count");
    }
    // Against central differences of the operator itself.
    let eval = |params: &[u8], x: &[f64]| Ok(vec![value(&LinearParams::from_canonical(params).unwrap(), x).unwrap()]);
    check_provider(&tangent, &eval).unwrap();
    let ids: Vec<String> = tangents().unwrap().ids().iter().map(ToString::to_string).collect();
    assert_eq!(ids, Operator::ALL.map(|o| o.id().to_owned()));
}

/// D-089 rules 1 and 6: what is known about each operator, and an unknown one counts as the worst.
#[test]
fn what_is_known_about_the_operators() {
    let of = |holds_size, corrects_value| Traits { holds_size, corrects_value };
    assert_eq!(traits(ALGORITHM_ID), of(false, false));
    assert_eq!(traits("unc.contrib.stylus_radius@1.0.0"), of(false, false));
    assert_eq!(traits("unc.contrib.thermal@1.0.0"), of(true, true));
    for unknown in ["unc.contrib.thermal@2.0.0", "unc.op.linear@1.1.0", "fit.circle3.ls@1.0.0", ""] {
        assert_eq!(traits(unknown), of(true, true), "{unknown}");
    }
}

/// As algorithms of the kernel: the arity of the card, one double for each port, no seed, one spelling of the
/// parameters.
#[test]
fn as_kernel_algorithms() {
    let cards: Vec<_> = fid_kunc::cards::CARDS.iter().map(|t| parse_card(t).unwrap()).collect();
    for o in Operator::ALL {
        let a = OperatorAlgorithm::new(o).unwrap();
        let card = cards.iter().find(|c| c.id == a.id()).unwrap();
        assert_eq!((a.id().to_string().as_str(), a.input_arity()), (o.id(), card.input_arity));
    }
    let a = OperatorAlgorithm::new(Operator::Linear).unwrap();
    let p = params(&[1.0, -2.0]).canonical_bytes().unwrap();
    let blob = |x: f64| x.to_le_bytes().to_vec();
    let run = |params: &[u8], seed, blobs: &[Vec<u8>]| {
        let inputs: Vec<&[u8]> = blobs.iter().map(Vec::as_slice).collect();
        a.run(params, seed, &inputs).map_err(|e| (e.code(), e.reason().unwrap_or_default()))
    };
    assert_eq!(run(&p, None, &[blob(3.0), blob(0.5)]), Ok(blob(2.0)));
    assert_eq!(run(&p, None, &[blob(3.0)]), Err(("algorithm_failed", "input_count")));
    for wrong in [vec![], [blob(3.0), blob(4.0)].concat(), vec![0; 7]] {
        assert_eq!(run(&p, None, &[blob(3.0), wrong]), Err(("algorithm_failed", "input_count")));
    }
    assert_eq!(run(&p, Some(1), &[blob(3.0), blob(0.5)]), Err(("invalid_params", "seed_not_accepted")));
    let spaced = String::from_utf8(p.clone()).unwrap().replace("\"terms\":", "\"terms\": ");
    assert!(matches!(a.validate(spaced.as_bytes()), Err(KernelError::InvalidParams { .. })));
    let thermal = OperatorAlgorithm::new(Operator::Thermal).unwrap();
    let length = |x: f64| format!("{{\"length\":\"{:016x}\"}}", x.to_bits());
    assert!(thermal.validate(length(0.1).as_bytes()).is_ok());
    assert_eq!(thermal.validate(length(-0.1).as_bytes()).unwrap_err().reason(), Some("negative"));
    // Values that the operator cannot have fail the trial, with the reason.
    let e = thermal.run(length(0.1).as_bytes(), None, &[&blob(1e-5), &blob(-1.0)]).unwrap_err();
    assert_eq!((e.code(), e.reason()), ("algorithm_failed", Some("not_positive")));
}
