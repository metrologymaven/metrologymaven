//! What the inputs of a bound model are for a result (D-089 rules 1 and 3 to 8), with the bore model of
//! `fixtures/unc/model/graph/bore_ls.json`. Its lengths are `probe_r`, `pts_noise` and `form`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use fid_kunc::dist::{Distribution, Quantity as Q, UnitCode};
use fid_kunc::model::{CorrelationGroup, UncertaintyModel};
use fid_kunc::{Mark, Uec0Reason, UncertaintyStatement};
use fid_num::kdec::Decimal;
use fid_unc::inputs::{inputs_for, Inputs, InputsError};
use fid_unc::model_bind::{Bound, Path};
use fid_unc::model_store::AuthorKind;
use fid_unc::results::{Basis, Characteristic, Quantity, ResultFacts, Results, ResultsError, Si};
use fid_unc::uec::Declarations;
use std::collections::BTreeMap;
use std::sync::Arc;

fn model() -> UncertaintyModel {
    UncertaintyModel::parse(include_bytes!("../../../fixtures/unc/model/graph/bore_ls.json")).unwrap()
}

fn stored(name: &str) -> UncertaintyStatement {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unc/stmt/valid").join(name);
    UncertaintyStatement::parse_canonical(std::fs::read(file).unwrap().trim_ascii_end()).unwrap()
}

/// DIM-1 has two results, `r1` and `r2`; the first has a declared and the second an evaluated uncertainty.
/// C-2 and C-3 have a value without one, C-5 has one as well and is from another file, C-6 is in several files, C-4 has one with it, A-1 is an angle and B-1 has no number.
struct Project;

impl Results for Project {
    fn characteristics(&self) -> Result<Vec<String>, ResultsError> {
        Ok(vec![])
    }

    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError> {
        Ok(Characteristic {
            id: id.to_owned(),
            quantity: None,
            dialect: None,
            results: vec![],
            part_unclear: id == "C-6",
            limits_differ: false,
        })
    }

    fn result_beside(&self, characteristic: &str, _: &ResultFacts) -> Result<ResultFacts, ResultsError> {
        self.result(characteristic)
    }

    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError> {
        let (characteristic, value, statement) = match id {
            "DIM-1" => return Err(ResultsError::ResultAmbiguous),
            "r1" => ("DIM-1", 0.0251, Some("uec1_declared.json")),
            "r2" => ("DIM-1", 0.0252, Some("uec2_lpu.json")),
            "C-2" => (id, 0.002, None),
            "C-3" => (id, 0.003, None),
            "C-5" | "C-6" | "C-7" => (id, 0.005, None),
            "C-4" => (id, 0.004, Some("uec1_declared.json")),
            "A-1" | "B-1" => (id, 0.1, None),
            _ => return Err(ResultsError::ResultNotFound),
        };
        let si = Si { decimal: Decimal::parse(&value.to_string()).unwrap(), nearest: value };
        Ok(ResultFacts {
            // The value of C-2 is a deviation from it.
            nominal: (id == "C-2").then(|| Si { decimal: Decimal::parse("0.025").unwrap(), nearest: 0.025 }),
            id: format!("result of {id}"),
            digest: fid_types::Digest::from_bytes([value.to_bits() as u8; 32]),
            known_as: vec![],
            measurement: String::new(),
            earlier: Vec::new(),
            uncertainty_reported: id == "C-7",
            part: if id == "C-5" { "file-2/" } else { "file-1/" }.into(),
            characteristic: self.characteristic(characteristic)?,
            value: if id == "B-1" { Err(ResultsError::NotANumber) } else { Ok(si) },
            quantity: Some(if id == "A-1" { Quantity::Angle } else { Quantity::Length }),
            limits: Ok((None, None)),
            statement: statement.map(stored),
            missing: Uec0Reason::UMissing,
            basis: Basis::Evaluated { judged_on: Vec::new() },
        })
    }
}

/// The bore model with the paths `own` for its inputs; all others stay as they are.
fn bound(model: &UncertaintyModel, own: &[(&str, &str)]) -> Bound {
    let path = |i: &str| own.iter().find(|(n, _)| *n == i).map_or(Path::Model, |(_, p)| Path::parse(p).unwrap());
    let map: BTreeMap<String, Path> = model.inputs().iter().map(|i| (i.id.clone(), path(&i.id))).collect();
    Bound { id: "binding-7".into(), model: model.model_ref(), map: Arc::new(map), author_kind: AuthorKind::Human }
}

fn get(result: &str, own: &[(&str, &str)]) -> Result<Inputs, InputsError> {
    let model = model();
    inputs_for(&model, &bound(&model, own), result, &Project, &Declarations::default())
}

/// The marks without the three that the bore model always gives: two for its operators, and one for its correlated
/// inputs, which are not normal (`operators_that_hold_a_size_or_correct`).
fn of_values(inputs: &Inputs) -> Vec<Mark> {
    let mut marks = inputs.marks();
    marks.retain(|m| ![Mark::CorrectionsUnknown, Mark::OperatorSizeFixed, Mark::ShapeNotChecked].contains(m));
    marks
}

/// Rule 8: for each mapped input the value, what the model declares, and where the value comes from.
#[test]
fn the_inputs_say_where_their_values_come_from() {
    let found = get("r1", &[("probe_r", "value"), ("form", "C-2.value")]).unwrap();
    assert_eq!((found.binding.as_str(), found.model), ("binding-7", model().digest()));
    assert_eq!((found.result.as_str(), found.characteristic.as_str()), ("result of r1", "DIM-1"));
    assert_eq!(found.inputs.len(), 6);
    let of = |id: &str| found.inputs.iter().find(|i| i.id == id).unwrap().clone();
    let probe = of("probe_r");
    assert_eq!((probe.mean, probe.u), (0.001, f64::from_bits(0x3e94_21f5_f40d_8376)));
    let own = probe.measured.unwrap();
    // The uncertainty of the evaluated result is the one that is replaced, so it is no obstacle and no gap.
    assert_eq!((own.value, own.own, own.uncertainty_unknown), (0.0251, true, false));
    assert_eq!(own.statement, stored("uec1_declared.json").digest());
    let other = of("form").measured.unwrap();
    assert_eq!((other.characteristic.as_str(), other.result.as_str()), ("C-2", "result of C-2"));
    assert_eq!((other.value, other.own, other.uncertainty_unknown), (0.002, false, true));
    assert_eq!(of("tilt").measured, None);
}

/// The evaluated characteristic by its own name is the result of the call, although it has several.
#[test]
fn the_own_characteristic_is_the_result_of_the_call() {
    for (result, value) in [("r1", 0.0251), ("r2", 0.0252)] {
        for path in ["value", "DIM-1.value"] {
            let found = get(result, &[("probe_r", path)]).unwrap();
            let probe = found.inputs.iter().find(|i| i.id == "probe_r").unwrap().measured.clone().unwrap();
            assert_eq!((probe.value, probe.own), (value, true), "{path}");
            assert!(of_values(&found).is_empty());
        }
    }
    let e = inputs_for(
        &model(),
        &bound(&model(), &[("probe_r", "DIM-1.value")]),
        "C-2",
        &Project,
        &Declarations::default(),
    );
    assert_eq!(e.unwrap_err().code(), "result_ambiguous");
}

/// Rules 3, 4 and 7, and what else makes every number wrong.
#[test]
fn what_is_refused_and_what_is_marked() {
    let code = |own: &[(&str, &str)]| get("r1", own).unwrap_err().code();
    assert_eq!(code(&[("form", "C-4.value")]), "value_uncertainty_unresolved");
    assert_eq!(code(&[("form", "C-7.value")]), "value_uncertainty_unresolved", "its file reports one");
    assert_eq!(code(&[("probe_r", "C-2.value"), ("form", "C-2.value")]), "value_used_twice");
    assert_eq!(code(&[("probe_r", "value"), ("form", "DIM-1.value")]), "value_used_twice");
    assert_eq!(code(&[("form", "A-1.value")]), "unit_differs");
    assert_eq!(code(&[("tilt", "C-2.value")]), "unit_differs");
    assert_eq!(code(&[("form", "B-1.value")]), "invalid_number");
    assert_eq!(code(&[("form", "X-9.value")]), "result_not_found");
    assert_eq!(get("DIM-1", &[]).unwrap_err().code(), "result_ambiguous");
    let model = model();
    let mut other = bound(&model, &[]);
    other.map = Arc::new(BTreeMap::new());
    let refused = |b: &Bound| inputs_for(&model, b, "r1", &Project, &Declarations::default()).unwrap_err().code();
    assert_eq!(refused(&other), "input_not_mapped");
    other.model.digest = fid_types::Digest::from_bytes([1; 32]);
    assert_eq!(refused(&other), "model_differs");

    assert!(of_values(&get("r1", &[]).unwrap()).is_empty());
    let marks = |own: &[(&str, &str)]| of_values(&get("r1", own).unwrap());
    assert_eq!(marks(&[("form", "C-2.value")]), [Mark::ValueUncertaintyUnknown]);
    let three = get("r1", &[("probe_r", "value"), ("form", "C-2.value"), ("pts_noise", "C-3.value")]).unwrap();
    assert_eq!(of_values(&three), [Mark::CorrelationNotDeclared, Mark::ValueUncertaintyUnknown]);
    // The model states the correlation of `form` and `pts_noise`, and none with `probe_r`.
    let pairs: Vec<_> = three.correlation_not_declared.iter().map(|(a, b)| [a.as_str(), b.as_str()]).collect();
    assert!(pairs.len() == 2 && pairs.iter().all(|p| p.contains(&"probe_r")), "{pairs:?}");
}

/// The evaluated value counts too: a budget for a part that takes the value of another part is wrong also
/// if it has only one other value.
#[test]
fn values_that_may_be_of_different_parts() {
    let unclear = |own: &[(&str, &str)]| get("r1", own).unwrap().part_unclear;
    assert!(!unclear(&[]) && !unclear(&[("probe_r", "value"), ("form", "C-2.value")]));
    assert!(unclear(&[("form", "C-5.value")]), "another file");
    assert!(unclear(&[("form", "C-6.value")]), "a characteristic of several files");
    assert!(get("r1", &[("form", "C-5.value")]).unwrap().marks().contains(&Mark::PartUnclear));
}

/// The bore model with other kinds or distributions of its lengths, and one mapped input.
fn changed(change: impl Fn(&mut fid_kunc::model::ModelParts), input: &str, path: &str) -> Result<Inputs, InputsError> {
    let mut parts = model().parts().clone();
    change(&mut parts);
    let model = UncertaintyModel::new(parts).unwrap();
    inputs_for(&model, &bound(&model, &[(input, path)]), "r1", &Project, &Declarations::default())
}

/// Rule 5: what ends at zero is not moved, and what reaches below zero says so. C-3 is 3 mm; the trapezoid of
/// `form` reaches 1 um to both sides, `probe_r` has u = 0.3 um.
#[test]
fn distributions_at_zero() {
    let rect = |a: f64, b: f64| {
        move |parts: &mut fid_kunc::model::ModelParts| {
            let q = |value| Q { value, unit: UnitCode::Metre };
            for i in parts.inputs.iter_mut().filter(|i| i.id == "form") {
                i.distribution = Distribution::rect(q(a), q(b)).unwrap();
                i.quantity_kind = "form".into();
            }
            for op in &mut parts.operators {
                op.ports_in.iter_mut().filter(|p| p.name == "form").for_each(|p| p.quantity_kind = "form".into());
            }
        }
    };
    for (a, b) in [(0.0, 1e-3), (-1e-3, 0.0)] {
        assert_eq!(changed(rect(a, b), "form", "C-3.value").unwrap_err().code(), "one_sided_distribution_mapped");
        // It is only refused if it gets a value.
        assert!(changed(rect(a, b), "probe_r", "value").is_ok());
    }
    let below = |a, b| changed(rect(a, b), "form", "C-3.value").unwrap().marks().contains(&Mark::ReachesBelowZero);
    assert!(!below(-2.9e-3, 2.9e-3) && below(-3.1e-3, 3.1e-3));
    // The lower end moves with the mean: from [1, 9] mm around 5 mm to [-1, 7] mm around 3 mm.
    assert!(below(1e-3, 9e-3) && !below(1e-3, 6.9e-3));
}

/// Rules 1 and 6: `fit.circle.ls` and `unc.op.scale` are operators this table does not know, so each counts as
/// holding a size and correcting the value. The shipped sum does neither.
#[test]
fn operators_that_hold_a_size_or_correct() {
    let found = get("r1", &[]).unwrap();
    assert_eq!(found.operators.len(), 2);
    assert!(found.operators.iter().all(|o| o.holds_size && o.corrects_value && o.size.is_none()));
    assert_eq!(found.marks(), [Mark::CorrectionsUnknown, Mark::OperatorSizeFixed, Mark::ShapeNotChecked]);
    assert!(!found.correlated_shapes.is_empty());
    for id in &found.correlated_shapes {
        let model = model();
        let input = model.inputs().iter().find(|i| i.id == *id).unwrap();
        assert!(!matches!(input.distribution.params(), fid_kunc::dist::Params::Normal { .. }), "{id}");
    }
}

/// Rule 6 again: `L alpha dT` with the length as an input that stays as the model has it is made for one size, whatever its
/// distribution is. A length that is measured is not, nor is a deviation around zero.
#[test]
fn a_length_of_the_model_inside_a_product_is_a_size() {
    use common::{budget, normal, PER_K};
    use fid_kunc::contrib::product::{Power, ProductParams, ALGORITHM_ID};
    let marks = |mean: f64, own: &[(&str, &str)]| {
        let mut parts = budget(&[
            ("l", "length", normal(mean, 1e-9, common::M)),
            ("alpha", "cte", normal(1e-5, 1e-6, PER_K)),
            ("dt", "temperature", normal(0.0, 0.1, common::K)),
        ]);
        let term = |port: &str, unit| Power { port: port.into(), unit, power: 1 };
        let params =
            ProductParams::new(1.0, vec![term("l", common::M), term("alpha", PER_K), term("dt", common::K)], common::M)
                .unwrap();
        let (id, version) = ALGORITHM_ID.split_once('@').unwrap();
        let op = &mut parts.operators[0];
        (op.algorithm_id, op.algorithm_version, op.params) = (id.into(), version.into(), params.to_json());
        let model = UncertaintyModel::new(parts).unwrap();
        let found = inputs_for(&model, &bound(&model, own), "r1", &Project, &Declarations::default()).unwrap();
        (found.marks(), found.operators.first().and_then(|o| o.size.clone()))
    };
    assert_eq!(marks(0.025, &[]), (vec![Mark::OperatorSizeFixed], Some(("l".into(), 0.025))));
    assert_eq!(marks(0.025, &[("l", "value")]), (vec![], None));
    assert_eq!(marks(0.0, &[]), (vec![], None));
}

/// The same with the length on its way through a sum or through a product of its own, where a node of its own stands
/// between the input and the product.
#[test]
fn a_length_that_goes_through_other_operators_is_still_a_size() {
    use common::{budget, normal, PER_K};
    use fid_kunc::contrib::linear::{LinearParams, Term};
    use fid_kunc::contrib::product::{Power, ProductParams};
    use fid_kunc::contrib::{linear, product};
    use fid_kunc::model::{Edge, Endpoint, InPort, OperatorNode, OutPort};
    let m = common::M;
    let marks = |through: &str, own: &[(&str, &str)], mean: f64| {
        let mut parts = budget(&[
            ("l", "length", normal(mean, 1e-9, m)),
            ("alpha", "cte", normal(1e-5, 1e-6, PER_K)),
            ("dt", "temperature", normal(0.0, 0.1, common::K)),
        ]);
        let term = |port: &str, unit| Power { port: port.into(), unit, power: 1 };
        let params = ProductParams::new(1.0, vec![term("l", m), term("alpha", PER_K), term("dt", common::K)], m);
        let (id, version) = product::ALGORITHM_ID.split_once('@').unwrap();
        let op = &mut parts.operators[0];
        (op.algorithm_id, op.algorithm_version, op.params) = (id.into(), version.into(), params.unwrap().to_json());
        let (algorithm, params) = match through {
            "sum" => {
                let terms = vec![Term { port: "x".into(), unit: m, factor: 1.0 }];
                (linear::ALGORITHM_ID, LinearParams::new(terms, m).unwrap().to_json())
            }
            _ => (product::ALGORITHM_ID, ProductParams::new(0.5, vec![term("x", m)], m).unwrap().to_json()),
        };
        let (id, version) = algorithm.split_once('@').unwrap();
        let last = parts.operators[0].id.clone();
        parts.operators.push(OperatorNode {
            id: "between".into(),
            algorithm_id: id.into(),
            algorithm_version: version.into(),
            params,
            ports_in: vec![InPort { name: "x".into(), quantity_kind: "length".into(), unit: m, arity: 1 }],
            ports_out: vec![OutPort { name: "y".into(), quantity_kind: "length".into(), unit: m }],
        });
        let at = |node: &str, port: &str| Endpoint { node: node.into(), port: port.into() };
        parts.edges.retain(|e| e.from.node != "l");
        parts.edges.push(Edge { from: at("l", "value"), to: at("between", "x") });
        parts.edges.push(Edge { from: at("between", "y"), to: at(&last, "l") });
        let model = UncertaintyModel::new(parts).unwrap();
        let found = inputs_for(&model, &bound(&model, own), "r1", &Project, &Declarations::default()).unwrap();
        (found.marks(), found.operators.iter().find(|o| o.id == last).and_then(|o| o.size.clone()))
    };
    for through in ["sum", "product"] {
        let fixed = (vec![Mark::OperatorSizeFixed], Some(("l".into(), 0.025)));
        assert_eq!(marks(through, &[], 0.025), fixed, "{through}");
        assert_eq!(marks(through, &[("l", "value")], 0.025), (vec![], None), "{through}");
        assert_eq!(marks(through, &[], 0.0), (vec![], None), "{through}");
    }
}

/// One model written in many ways: the same function has the same mark, however its operators are cut.
mod rewritten {
    use super::common::{at, budget, normal, K, M, PER_K};
    use super::{bound, inputs_for, Declarations, Inputs, Mark, Project, UncertaintyModel, UnitCode};
    use fid_kunc::contrib::linear::{self, LinearParams, Term};
    use fid_kunc::contrib::product::{self, Power, ProductParams};
    use fid_kunc::model::{Edge, InPort, ModelParts, OperatorNode, OutPort};

    #[derive(Clone, Debug)]
    enum E {
        Input(&'static str),
        Sum(Vec<(f64, E)>),
        Product(f64, Vec<E>),
        /// A number without a unit times a length: a sum of one term.
        Metres(f64, Box<E>),
    }
    use E::{Input, Metres, Product, Sum};

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
        fn shuffle<T>(&mut self, all: &mut [T]) {
            for i in (1..all.len()).rev() {
                all.swap(i, self.below(i + 1));
            }
        }
    }

    impl E {
        /// The powers of the metre and of the kelvin.
        fn dimension(&self) -> (i32, i32) {
            match self {
                Input("alpha") => (0, -1),
                Input("dt") => (0, 1),
                Input("count") => (0, 0),
                Metres(..) => (1, 0),
                Input(_) => (1, 0),
                Sum(all) => all[0].1.dimension(),
                Product(_, all) => all.iter().map(E::dimension).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1)),
            }
        }
        fn unit(&self) -> Option<UnitCode> {
            Some(match self.dimension() {
                (1, 0) => M,
                (0, 1) => K,
                (0, -1) => PER_K,
                (0, 0) => UnitCode::One,
                _ => return None,
            })
        }
        fn at(&self, x: &dyn Fn(&str) -> f64) -> f64 {
            match self {
                Input(id) => x(id),
                Sum(all) => all.iter().map(|(f, e)| f * e.at(x)).sum(),
                Metres(f, e) => f * e.at(x),
                Product(f, all) => f * all.iter().map(|e| e.at(x)).product::<f64>(),
            }
        }

        /// The same function, with one change at each node at most.
        fn changed(self, r: &mut Rng) -> E {
            let e = match self {
                Input(id) => Input(id),
                Metres(f, e) => Metres(f, Box::new(e.changed(r))),
                Sum(all) => Sum(all.into_iter().map(|(f, e)| (f, e.changed(r))).collect()),
                Product(f, all) => Product(f, all.into_iter().map(|e| e.changed(r)).collect()),
            };
            match (r.below(6), e) {
                (0, e) => Sum(vec![(1.0, e)]),
                (1, e) => Sum(vec![(4.0, Product(0.25, vec![e]))]),
                // a (b + c) = a b + a c
                (2 | 3, Product(f, mut all)) => {
                    let Some(i) = all.iter().position(|e| matches!(e, Sum(_))) else { return Product(f, all) };
                    let Sum(terms) = all.remove(i) else { unreachable!() };
                    let with = |e: E| Product(f, [&[e], &all[..]].concat());
                    Sum(terms.into_iter().map(|(g, e)| (g, with(e))).collect())
                }
                // Some of the terms in an operator of their own, in another order.
                (4 | 5, Sum(mut all)) if all.len() > 2 => {
                    r.shuffle(&mut all);
                    let rest = all.split_off(2);
                    Sum([vec![(1.0, Sum(all))], rest].concat())
                }
                (4 | 5, Product(f, mut all)) if all.len() > 2 => {
                    r.shuffle(&mut all);
                    let rest = all.split_off(2);
                    let inner = Product(2.0, all.clone());
                    if inner.unit().is_none() {
                        return Product(f, [all, rest].concat());
                    }
                    Product(f / 2.0, [vec![inner], rest].concat())
                }
                (_, e) => e,
            }
        }

        /// Adds its operators to the model and gives the node and port of its value.
        fn build(&self, parts: &mut ModelParts) -> (String, &'static str) {
            let (ins, algorithm, factor) = match self {
                Input(id) => return ((*id).to_owned(), "value"),
                Sum(all) => (all.iter().map(|(_, e)| e).collect::<Vec<_>>(), linear::ALGORITHM_ID, 1.0),
                Metres(f, e) => (vec![&**e], linear::ALGORITHM_ID, *f),
                Product(f, all) => (all.iter().collect(), product::ALGORITHM_ID, *f),
            };
            let from: Vec<_> = ins.iter().map(|e| e.build(parts)).collect();
            let id = format!("op{}", parts.operators.len());
            let unit = self.unit().unwrap();
            let port = |i: usize| (format!("p{i}"), ins[i].unit().unwrap());
            let ports: Vec<_> = (0..ins.len()).map(port).collect();
            let params = match self {
                Sum(all) => {
                    let term = |((port, unit), (factor, _)): (&(String, UnitCode), &(f64, E))| Term {
                        port: port.clone(),
                        unit: *unit,
                        factor: *factor,
                    };
                    LinearParams::new(ports.iter().zip(all).map(term).collect(), unit).unwrap().to_json()
                }
                Metres(..) => {
                    let (port, unit) = ports[0].clone();
                    LinearParams::new(vec![Term { port, unit, factor }], M).unwrap().to_json()
                }
                _ => {
                    let terms = ports.iter().map(|(port, unit)| Power { port: port.clone(), unit: *unit, power: 1 });
                    ProductParams::new(factor, terms.collect(), unit).unwrap().to_json()
                }
            };
            let (algorithm, version) = algorithm.split_once('@').unwrap();
            let kind = || "any".to_owned();
            for ((node, port), (to, _)) in from.iter().zip(&ports) {
                parts.edges.push(Edge { from: at(node, port), to: at(&id, to) });
            }
            parts.operators.push(OperatorNode {
                id: id.clone(),
                algorithm_id: algorithm.into(),
                algorithm_version: version.into(),
                params,
                ports_in: ports
                    .into_iter()
                    .map(|(name, unit)| InPort { name, quantity_kind: kind(), unit, arity: 1 })
                    .collect(),
                ports_out: vec![OutPort { name: "y".into(), quantity_kind: kind(), unit }],
            });
            (id, "y")
        }
    }

    /// A factor that turns kelvins or a strain into metres can have a size in it or not, so it is an advice and no mark.
    #[test]
    fn a_factor_into_metres_is_an_advice() {
        let e = |second| Sum(vec![(1.0, Input("d")), (1.0, second)]);
        let strain = Metres(0.025, Box::new(Product(1.0, vec![Input("alpha"), Input("dt")])));
        for (second, said) in [(Metres(2.9e-7, Box::new(Input("dt"))), true), (strain, true), (Input("l0"), false)] {
            let found = found(&e(second), 0.025, "value");
            let advice = found.advice();
            assert_eq!(advice.iter().filter(|a| a.contains("does not follow the part")).count(), usize::from(said));
            assert!(!found.marks().contains(&Mark::OperatorSizeFixed));
        }
    }

    /// `d alpha dT` with a deviation d instead of the whole length loses the size, and no mark can say so for sure.
    #[test]
    fn a_deviation_in_the_place_of_a_length_is_told() {
        let heat = |of: Vec<(f64, E)>| {
            Sum(vec![(1.0, Input("d")), (1.0, Product(1.0, vec![Sum(of), Input("alpha"), Input("dt")]))])
        };
        let (alone, with) = (heat(vec![(1.0, Input("d"))]), heat(vec![(1.0, Input("l0")), (1.0, Input("d"))]));
        for (e, d, said) in [(&alone, "C-2.value", true), (&alone, "value", false), (&with, "C-2.value", false)] {
            let advice = found(e, 0.025, d).advice();
            let told = advice.iter().filter(|a| a.contains("the value of C-2, which is a deviation")).count();
            assert_eq!(told, usize::from(said), "{advice:?}");
        }
    }

    /// Whether the size is marked as fixed, with this mean of the length `l0` and this value of `d`.
    fn marked(e: &E, l0: f64, d: &str) -> bool {
        found(e, l0, d).marks().contains(&Mark::OperatorSizeFixed)
    }

    fn found(e: &E, l0: f64, d: &str) -> Inputs {
        let mut parts = budget(&[
            ("d", "any", normal(0.0, 1e-7, M)),
            ("l0", "any", normal(l0, 1e-9, M)),
            // The same length in millimetres, as a number without a unit.
            ("count", "any", normal(l0 * 1e3, 1e-6, UnitCode::One)),
            ("alpha", "any", normal(1.15e-5, 1e-7, PER_K)),
            ("dt", "any", normal(0.0, 0.5, K)),
        ]);
        (parts.operators, parts.edges) = (vec![], vec![]);
        parts.outputs[0].quantity_kind = "any".into();
        let (node, port) = e.build(&mut parts);
        parts.edges.push(Edge { from: at(&node, port), to: at("out", "value") });
        // Only what is used, because a model has no loose ends.
        let used: Vec<_> = parts.edges.iter().map(|e| e.from.node.clone()).collect();
        parts.inputs.retain(|i| used.contains(&i.id));
        let model = UncertaintyModel::new(parts).unwrap();
        let own = if d == "model" { vec![] } else { vec![("d", d)] };
        inputs_for(&model, &bound(&model, &own), "r1", &Project, &Declarations::default()).unwrap()
    }

    #[test]
    fn a_size_stays_a_size_however_the_model_is_written() {
        let heat = |lengths: &[&'static str]| {
            let lengths = lengths.iter().map(|l| (1.0, Input(l))).collect();
            Product(1.0, vec![Sum(lengths), Input("alpha"), Input("dt")])
        };
        // The deviation from the nominal length is measured, and the nominal length is in the model.
        let nominal = Sum(vec![(1.0, Input("d")), (1.0, heat(&["l0", "d"]))]);
        let alone = Sum(vec![(1.0, Input("d")), (1.0, heat(&["l0"]))]);
        // The whole length is measured.
        let whole = Sum(vec![(1.0, Input("d")), (1.0, heat(&["d"]))]);
        // A length that is only added has no size in it.
        let offset = Sum(vec![(1.0, Input("d")), (1.0, Input("l0")), (1.0, heat(&["d"]))]);
        let number = || Metres(1e-3, Box::new(Input("count")));
        let of = |lengths: Vec<(f64, E)>| Product(1.0, vec![Sum(lengths), Input("alpha"), Input("dt")]);
        let counted = Sum(vec![(1.0, Input("d")), (1.0, of(vec![(1.0, number()), (1.0, Input("d"))]))]);
        let added = Sum(vec![(1.0, Input("d")), (1.0, number()), (1.0, heat(&["d"]))]);
        let mut r = Rng(1);
        for (name, model, l0, expected) in [
            ("nominal", &nominal, 0.025, true),
            ("alone", &alone, 0.025, true),
            ("whole", &whole, 0.025, false),
            ("offset", &offset, 0.025, false),
            ("deviation", &nominal, 0.0, false),
            ("counted", &counted, 0.025, true),
            ("counted deviation", &counted, 0.0, false),
            ("added", &added, 0.025, false),
        ] {
            for d in ["value", "C-2.value"] {
                assert_eq!(marked(model, l0, d), expected, "{name} {d}");
                for _ in 0..60 {
                    let mut e = model.clone();
                    for _ in 0..1 + r.below(4) {
                        e = e.changed(&mut r);
                    }
                    let x = |id: &str| match id {
                        "d" => 0.3,
                        "l0" => 0.7,
                        "count" => 700.0,
                        "alpha" => 1.1,
                        _ => 1.3,
                    };
                    assert!((e.at(&x) - model.at(&x)).abs() < 1e-12, "not the same function: {e:?}");
                    assert_eq!(marked(&e, l0, d), expected, "{name} {d} {e:?}");
                }
            }
        }
    }
}

/// Rule 7: a group states the correlation, also one with zeros.
#[test]
fn a_correlation_group_answers_the_question() {
    let mut parts = model().parts().clone();
    parts.correlations = vec![CorrelationGroup {
        inputs: vec!["form".into(), "probe_r".into()],
        matrix: vec![vec![1., 0.], vec![0., 1.]],
    }];
    let model = UncertaintyModel::new(parts).unwrap();
    let pairs = |own: &[(&str, &str)]| {
        let found = inputs_for(&model, &bound(&model, own), "r1", &Project, &Declarations::default()).unwrap();
        found.correlation_not_declared.len()
    };
    assert_eq!(pairs(&[("probe_r", "value"), ("form", "C-2.value")]), 0);
    assert_eq!(pairs(&[("probe_r", "value"), ("form", "C-2.value"), ("pts_noise", "C-3.value")]), 2);
}
