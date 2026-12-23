//! The Uncertainty Model of a value that is a weighted sum of errors, which is what every model of this crate is.

use crate::{internal, schema};
use fid_bus::error::BusError;
use fid_canon::{to_canonical_bytes, CValue};
use fid_kunc::contrib::linear::{self, LinearParams, Term};
use fid_kunc::dist::{Distribution, Quantity, UnitCode};
use fid_kunc::model::{
    CorrelationGroup, Edge, Endpoint, InPort, InputNode, InputSourceKind, ModelParts, OperatorNode, OutPort,
    OutputNode, SourceRef, UncertaintyModel,
};

/// An error with a normal distribution about zero.
pub(crate) struct Part {
    pub(crate) id: &'static str,
    /// Its quantity kind.
    pub(crate) kind: &'static str,
    /// Its standard uncertainty.
    pub(crate) u: f64,
    pub(crate) unit: UnitCode,
    pub(crate) factor: f64,
}

/// What a model is called and who made it from what.
pub(crate) struct Named<'a> {
    pub(crate) name: &'a str,
    pub(crate) semver: &'a str,
    /// The kind of the caller.
    pub(crate) author: &'a str,
    /// The digest of this stands in the model as the source of its inputs.
    pub(crate) source: &'a CValue,
    /// The operator node.
    pub(crate) operator: &'static str,
}

/// The quantity kind of an error in this unit that has no other.
pub(crate) fn kind(unit: UnitCode) -> &'static str {
    if unit == UnitCode::Radian {
        "angle"
    } else {
        "length"
    }
}

/// The sum of the parts in `unit`, in which the first two have this correlation.
pub(crate) fn model(
    named: &Named<'_>,
    parts: &[Part],
    unit: UnitCode,
    correlation: f64,
) -> Result<UncertaintyModel, BusError> {
    let bytes = to_canonical_bytes(named.source).map_err(|e| internal(&e.to_string()))?;
    let digest = fid_project::value_digest(&bytes);
    let at = |node: &str, port: &str| Endpoint { node: node.into(), port: port.into() };
    let (mut inputs, mut edges, mut ports, mut factors) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for part in parts {
        let q = |value| Quantity { value, unit: part.unit };
        let distribution =
            Distribution::normal(q(0.0), q(part.u)).map_err(|_| schema("bad_uncertainty: out of range"))?;
        let source = Some(SourceRef { kind: InputSourceKind::Declared, digest, author: named.author.to_owned() });
        let (id, quantity_kind) = (part.id.to_owned(), part.kind.to_owned());
        edges.push(Edge { from: at(&id, "value"), to: at(named.operator, &id) });
        ports.push(InPort { name: id.clone(), quantity_kind: quantity_kind.clone(), unit: part.unit, arity: 1 });
        factors.push(Term { port: id.clone(), unit: part.unit, factor: part.factor });
        inputs.push(InputNode { id, quantity_kind, unit: part.unit, distribution, source });
    }
    edges.push(Edge { from: at(named.operator, linear::OUTPUT_PORT), to: at("result", "value") });
    let correlations = match parts {
        [a, b, ..] if correlation != 0.0 => vec![CorrelationGroup {
            inputs: vec![a.id.to_owned(), b.id.to_owned()],
            matrix: vec![vec![1.0, correlation], vec![correlation, 1.0]],
        }],
        _ => Vec::new(),
    };
    let params = LinearParams::new(factors, unit).map_err(|e| internal(e.code()))?;
    let (id, version) = linear::ALGORITHM_ID.split_once('@').unwrap_or_default();
    let out = || kind(unit).to_owned();
    let made = ModelParts {
        name: named.name.to_owned(),
        semver: named.semver.to_owned(),
        inputs,
        operators: vec![OperatorNode {
            id: named.operator.into(),
            algorithm_id: id.into(),
            algorithm_version: version.into(),
            params: params.to_json(),
            ports_in: ports,
            ports_out: vec![OutPort { name: linear::OUTPUT_PORT.into(), quantity_kind: out(), unit }],
        }],
        outputs: vec![OutputNode { id: "result".into(), quantity_kind: out(), unit, characteristic: None }],
        edges,
        correlations,
    };
    UncertaintyModel::new(made).map_err(|e| schema(&format!("the model: {e}")))
}
