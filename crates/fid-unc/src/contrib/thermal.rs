//! The shipped thermal expansion contributors `uc:thermal@1.0.0` and
//! `uc:thermal-no-scale@1.0.0`. Spec node `UNC.MODEL.CONTRIB.THERM`.
//!
//! # Sub-graph
//!
//! ```text
//! alpha_part  (si:K-1) --> \
//! t_part      (si:K)   -->  \  expansion_op
//! alpha_scale (si:K-1) -->  /  unc.contrib.thermal@1.0.0  --> length_deviation (si:m)
//! t_scale     (si:K)   --> /   params: length
//! ```
//!
//! The operator (`fid_kunc::contrib::thermal`) returns the deviation from the length at
//! 20 °C, `L * (alpha_p * (t_p - T0) - alpha_s * (t_s - T0))`, positive when the instrument
//! reads too long. Whether the value is corrected for it is the evaluating domain's decision.
//!
//! # An instrument without a scale (REQ-UNC.MODEL.CONTRIB.THERM-003)
//!
//! The caller declares the scale absent ([`ThermalInputs::scale`] is `None`) and
//! [`expand_thermal`] uses `uc:thermal-no-scale@1.0.0`, whose sub-graph has the two part
//! inputs only. It is a data file of its own because the template of a `contributor/v1` file
//! is fixed: so every expanded sub-graph names the file, and the digest, it was built from.
//! A coefficient of zero beside an invented scale temperature is not needed.
//!
//! # Parameters
//!
//! | name | unit | valid range | accepted sources |
//! |---|---|---|---|
//! | `alpha_part`, `alpha_scale` | `si:K-1` | 0 to 30e-6 | `certificate`, `declared` |
//! | `length` | `si:m` | 0 to 10 | `certificate`, `dcc`, `declared`, `type_a_dataset` |
//! | `t_part`, `t_scale` | `si:K` | 283.15 to 303.15 | `certificate`, `dcc`, `type_a_dataset` |
//!
//! The ranges are project choices `[unverified]`. `length` is substituted into the operator's
//! parameters; its source kind is checked but `contributor/v1` attaches sources to input nodes
//! only, so the sub-graph does not record it (a CONTRACT follow-up, as for the stylus).
//!
//! # No spread is ever assumed
//!
//! A temperature or a coefficient without an uncertainty is a gap in the budget, so
//! [`expand`](super::expand) refuses a thermal sub-graph unless the caller gave every input
//! its own distribution, centred on the parameter's value (`bad_params`). The spreads in the two
//! data files are placeholders and never reach a sub-graph. That holds for any contributor
//! file with this operator: each of its ports must be fed by the input node, and filled by the
//! parameter, of the port's own name.
//!
//! The inputs are taken as independent. Part and scale temperatures read with one thermometer
//! share its error, which then cancels in part; treating them as independent overstates the
//! uncertainty when both coefficients are positive.
//!
//! Near 20 °C a linear propagation of this sub-graph gives too little; see the kernel module.

use std::collections::BTreeMap;

use fid_kci::kci::json::Json;
use fid_kci::manifest::KernelManifest;
use fid_kunc::contrib::thermal::{length_deviation, ThermalError, ThermalParams, INPUT_PORTS, OUTPUT_PORT, PART_PORTS};
use fid_kunc::dist::{Distribution, UnitCode};
use fid_kunc::model::{OperatorNode, SourceRef, UncertaintyModel};

use super::{expand, schema_err, ContribError, ContributorModel, ParamInput, SubGraph};

/// ID of the shipped contributor for a part read off a scale.
pub const THERMAL_ID: &str = "uc:thermal@1.0.0";

/// ID of the shipped contributor for an instrument without a scale.
pub const THERMAL_NO_SCALE_ID: &str = "uc:thermal-no-scale@1.0.0";

/// The shipped `contributor/v1` document of [`THERMAL_ID`].
pub const THERMAL_JSON: &[u8] = include_bytes!("../../contributors/uc_thermal.json");

/// The shipped `contributor/v1` document of [`THERMAL_NO_SCALE_ID`].
pub const THERMAL_NO_SCALE_JSON: &[u8] = include_bytes!("../../contributors/uc_thermal_no_scale.json");

/// The operator's algorithm ID without the version, and the one version this crate checks.
const THERMAL_ALGORITHM: &str = "unc.contrib.thermal";
const THERMAL_VERSION: &str = "1.0.0";

/// Largest relative distance between a parameter's value and its distribution's mean: room
/// for the rounding of a mean computed from two limits, nothing more.
const CENTRE_TOL: f64 = 1e-12;

const NO_SPREAD: &str = "every thermal input needs its own distribution";
const OFF_CENTRE: &str = "a thermal input's distribution must be centred on its value";

/// The expansion coefficient (`si:K-1`) and temperature (`si:K`) of the part or the scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UncertainBody {
    pub alpha: Distribution,
    pub t: Distribution,
}

/// What [`expand_thermal`] needs; a scale of `None` declares the instrument has none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalInputs {
    /// The length (m).
    pub length: f64,
    pub part: UncertainBody,
    pub scale: Option<UncertainBody>,
}

fn shipped(json: &[u8], id: &str) -> Result<ContributorModel, ContribError> {
    let model = ContributorModel::parse(json)?;
    if model.id() != id {
        return Err(ContribError::Internal { reason: "shipped thermal contributor has another id" });
    }
    Ok(model)
}

/// The shipped contributor with a scale, parsed and its declared digest verified.
pub fn thermal() -> Result<ContributorModel, ContribError> {
    shipped(THERMAL_JSON, THERMAL_ID)
}

/// The shipped contributor without a scale, parsed and its declared digest verified.
pub fn thermal_no_scale() -> Result<ContributorModel, ContribError> {
    shipped(THERMAL_NO_SCALE_JSON, THERMAL_NO_SCALE_ID)
}

/// Expands the contributor that fits `inputs` for `instance_id`. Each parameter's value is
/// its distribution's mean. `sources` is keyed by parameter name and names the parameters of
/// that contributor only: a source for an absent scale is refused (`bad_params`).
pub fn expand_thermal(
    instance_id: &str,
    inputs: &ThermalInputs,
    sources: &BTreeMap<String, SourceRef>,
    manifest: &KernelManifest,
) -> Result<SubGraph, ContribError> {
    let contributor = if inputs.scale.is_some() { thermal()? } else { thermal_no_scale()? };
    let mut params = BTreeMap::from([("length".to_owned(), ParamInput::value(inputs.length))]);
    let bodies = [Some(inputs.part), inputs.scale];
    let dists = bodies.into_iter().flatten().flat_map(|b| [b.alpha, b.t]);
    for ((name, _), dist) in INPUT_PORTS.into_iter().zip(dists) {
        let mean = dist.expectation().map_err(|_| ContribError::bad("a thermal input has no representable mean"))?;
        params.insert(name.to_owned(), ParamInput::with_distribution(mean, dist));
    }
    expand(&contributor, instance_id, &params, sources, manifest)
}

/// The parameter that supplied the operator's `length`, when the template has a slot for it.
fn length_param(template_op: &OperatorNode) -> Option<&str> {
    let Json::Obj(members) = &template_op.params else {
        return None;
    };
    members.iter().find_map(|(k, v)| match v {
        Json::Str(s) if k == "length" => s.strip_prefix("$param:"),
        _ => None,
    })
}

/// Step 6 of `expand` for `unc.contrib.thermal` nodes of the expanded `model`: the version
/// must be `1.0.0`, the ports those of the operator (with or without a scale), every port fed
/// by the input node of its own name, which stands for the parameter of that name, whose
/// distribution the caller gave, centred on its value, and the values ones the operator takes
/// (`out_of_range` naming the parameter).
pub(crate) fn check_nodes(
    contributor: &ContributorModel,
    instance_id: &str,
    params: &BTreeMap<String, ParamInput>,
    model: &UncertaintyModel,
) -> Result<(), ContribError> {
    let prefix = format!("{instance_id}.");
    for op in model.operators().iter().filter(|op| op.algorithm_id == THERMAL_ALGORITHM) {
        if op.algorithm_version != THERMAL_VERSION {
            return Err(schema_err("template.operators", format!("unsupported {THERMAL_ALGORITHM} version")));
        }
        let count = op.ports_in.len();
        let ports_in = (count == PART_PORTS || count == INPUT_PORTS.len())
            && op
                .ports_in
                .iter()
                .zip(INPUT_PORTS)
                .all(|(p, (name, unit))| p.name == name && p.unit == unit && p.arity == 1);
        let port_out = matches!(op.ports_out.as_slice(), [p] if p.name == OUTPUT_PORT && p.unit == UnitCode::Metre);
        if !(ports_in && port_out) {
            return Err(schema_err("template.operators.ports", format!("not the ports of {THERMAL_ALGORITHM}")));
        }
        let template_op = op
            .id
            .strip_prefix(&prefix)
            .and_then(|id| contributor.template().operators().iter().find(|t| t.id == id))
            .ok_or(ContribError::Internal { reason: "expanded operator has no template node" })?;

        let mut values = Vec::with_capacity(count);
        for port in &op.ports_in {
            // An operator could have a parameter's name too, and pass on something else.
            let source = model.edges().iter().find(|e| e.to.node == op.id && e.to.port == port.name);
            let node = source.and_then(|e| model.inputs().iter().find(|i| i.id == e.from.node));
            let own = node.is_some_and(|i| i.id.strip_prefix(&prefix) == Some(port.name.as_str()));
            let Some(input) = params.get(&port.name).filter(|_| own) else {
                return Err(schema_err("template.edges", format!("{}: not fed by its parameter", port.name)));
            };
            let dist = input.distribution.ok_or(ContribError::bad(NO_SPREAD))?;
            let mean = dist.expectation().map_err(|_| ContribError::bad(OFF_CENTRE))?;
            if (mean - input.value).abs() > CENTRE_TOL * input.value.abs() {
                return Err(ContribError::bad(OFF_CENTRE));
            }
            values.push(input.value);
        }

        let applied = ThermalParams::from_json(&op.params).and_then(|p| length_deviation(&p.with_inputs(&values)?));
        let Err(e) = applied else {
            continue;
        };
        let ThermalError::InvalidInput { name, .. } = e else {
            return Err(ContribError::bad("thermal deviation is not representable"));
        };
        let supplied = if name == "length" { length_param(template_op) } else { Some(name) };
        let spec = supplied.and_then(|p| contributor.params().iter().find(|s| s.name == p));
        return Err(match (spec, supplied.and_then(|p| params.get(p))) {
            (Some(spec), Some(input)) => {
                ContribError::OutOfRange { param: spec.name.clone(), value: input.value, min: spec.min, max: spec.max }
            }
            _ => schema_err("template.operators.params", e.to_string()),
        });
    }
    Ok(())
}
