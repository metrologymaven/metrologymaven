//! What the inputs of a bound model are for a result (D-089 rules 3, 4, 7 and 8), with the bore model of
//! `fixtures/unc/model/graph/bore_ls.json`. Its lengths are `probe_r`, `pts_noise` and `form`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kunc::model::{CorrelationGroup, UncertaintyModel};
use fid_kunc::{Uec0Reason, UncertaintyStatement};
use fid_num::kdec::Decimal;
use fid_unc::inputs::{inputs_for, Inputs, InputsError};
use fid_unc::model_bind::{Bound, Path};
use fid_unc::model_store::AuthorKind;
use fid_unc::results::{Basis, Characteristic, Quantity, ResultFacts, Results, ResultsError, Si};
use fid_unc::uec::Declarations;
use std::collections::BTreeMap;
use std::sync::Arc;

const INPUTS: [&str; 6] = ["probe_r", "pts_noise", "form", "thermal_strain", "scale_err", "tilt"];

fn model() -> UncertaintyModel {
    UncertaintyModel::parse(include_bytes!("../../../fixtures/unc/model/graph/bore_ls.json")).unwrap()
}

fn stored(name: &str) -> UncertaintyStatement {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unc/stmt/valid").join(name);
    UncertaintyStatement::parse_canonical(std::fs::read(file).unwrap().trim_ascii_end()).unwrap()
}

/// DIM-1 has two results, `r1` and `r2`; the first has a declared and the second an evaluated uncertainty.
/// C-2 and C-3 have a value without one, C-4 has one with it, A-1 is an angle and B-1 has no number.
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
            part_unclear: false,
            limits_differ: false,
        })
    }

    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError> {
        let (characteristic, value, statement) = match id {
            "DIM-1" => return Err(ResultsError::ResultAmbiguous),
            "r1" => ("DIM-1", 0.0251, Some("uec1_declared.json")),
            "r2" => ("DIM-1", 0.0252, Some("uec2_lpu.json")),
            "C-2" => (id, 0.002, None),
            "C-3" => (id, 0.003, None),
            "C-4" => (id, 0.004, Some("uec1_declared.json")),
            "A-1" | "B-1" => (id, 0.1, None),
            _ => return Err(ResultsError::ResultNotFound),
        };
        let si = Si { decimal: Decimal::parse(&value.to_string()).unwrap(), nearest: value };
        Ok(ResultFacts {
            id: format!("result of {id}"),
            characteristic: self.characteristic(characteristic)?,
            value: if id == "B-1" { Err(ResultsError::NotANumber) } else { Ok(si) },
            quantity: Some(if id == "A-1" { Quantity::Angle } else { Quantity::Length }),
            limits: Ok((None, None)),
            statement: statement.map(stored),
            missing: Uec0Reason::UMissing,
            basis: Basis::Evaluated,
        })
    }
}

/// The bore model with the paths `own` for its inputs; all others stay as they are.
fn bound(model: &UncertaintyModel, own: &[(&str, &str)]) -> Bound {
    let path = |i: &str| own.iter().find(|(n, _)| *n == i).map_or(Path::Model, |(_, p)| Path::parse(p).unwrap());
    let map: BTreeMap<String, Path> = INPUTS.iter().map(|i| ((*i).to_owned(), path(i))).collect();
    Bound { id: "binding-7".into(), model: model.model_ref(), map: Arc::new(map), author_kind: AuthorKind::Human }
}

fn get(result: &str, own: &[(&str, &str)]) -> Result<Inputs, InputsError> {
    let model = model();
    inputs_for(&model, &bound(&model, own), result, &Project, &Declarations::default())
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
            assert!(found.marks().is_empty());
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

    assert!(get("r1", &[]).unwrap().marks().is_empty());
    assert_eq!(get("r1", &[("form", "C-2.value")]).unwrap().marks(), ["value_uncertainty_unknown"]);
    let three = get("r1", &[("probe_r", "value"), ("form", "C-2.value"), ("pts_noise", "C-3.value")]).unwrap();
    assert_eq!(three.marks(), ["value_uncertainty_unknown", "correlation_not_declared"]);
    // The model states the correlation of `form` and `pts_noise`, and none with `probe_r`.
    let pairs: Vec<_> = three.correlation_not_declared.iter().map(|(a, b)| [a.as_str(), b.as_str()]).collect();
    assert!(pairs.len() == 2 && pairs.iter().all(|p| p.contains(&"probe_r")), "{pairs:?}");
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
