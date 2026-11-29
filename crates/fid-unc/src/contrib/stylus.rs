//! The shipped probe and stylus qualification contributor `uc:stylus-qual@1.0.0` and its
//! typed expansion (spec node `UNC.MODEL.CONTRIB.STYLUS`).
//!
//! The data file `contributors/uc_stylus_qual.json` (written and checked by the independent
//! script `fixtures/unc/model/contrib/make_stylus_cases.py`) is a `contributor/v1` document.
//! Its template is one input, one operator and one output:
//!
//! ```text
//! tip_radius (si:m, N(0, u_r)) --r--> radius_op (unc.contrib.stylus_radius@1.0.0) --size--> size_deviation (si:m)
//! ```
//!
//! `tip_radius` is the tip radius deviation `dr` found at qualification, normal with standard
//! deviation `u_r` (`fid_kunc::contrib::stylus::stylus_radius` of the node's parameters); the
//! operator returns `size = s * dr`, so the sub-graph's sensitivity to the tip radius is the
//! orientation's `s` exactly (`-2` for an internal diameter) and the standard uncertainty of
//! `size_deviation` is `|s| u_r`. Monte Carlo therefore samples `dr` as normal although the
//! form term of `u_r` is rectangular `[unverified]` (see the kernel module).
//!
//! # Parameters (REQ-UNC.MODEL.CONTRIB.STYLUS-002, -003)
//!
//! | name | unit | valid range | accepted sources |
//! |---|---|---|---|
//! | `coverage_factor` | `si:1` | 1 to 10 | `certificate`, `dcc` |
//! | `form_range` | `si:m` | 0 to 1e-4 | `qualification` |
//! | `orientation` | `si:1` | -2 to 2 | `declared` |
//! | `tip_radius` | `si:m` | 0 to 0 | `qualification` |
//! | `u_fit` | `si:m` | 0 to 1e-4 | `qualification` |
//! | `u_ref_expanded` | `si:m` | 1e-9 to 1e-4 | `certificate`, `dcc` |
//!
//! The ranges are project choices `[unverified]`. `u_ref_expanded`, `coverage_factor`,
//! `u_fit`, `form_range` and `orientation` are substituted into the operator parameters;
//! `tip_radius` is the input node, with mean 0 and the qualification record as its source.
//! `orientation` is spelled as its sensitivity (`+2`, `-2`, `+1`, `-1`) because
//! `contributor/v1` parameters are numbers.
//!
//! # Only the typed expansion builds a sub-graph
//!
//! [`expand_stylus_qual`] computes `u_r` with the kernel and sets the tip radius input to
//! `N(0, u_r)`. No caller can: [`expand`](super::expand) refuses a distribution override for
//! a fixed-value parameter such as `tip_radius` (`bad_params`), and its step 6
//! (`check_nodes`) refuses any stylus node whose parameters the operator cannot apply
//! (`out_of_range` naming the parameter, for example an orientation of `0.5`) or whose input
//! is not exactly `N(0, u_r)` in metres (`bad_params`; the template's placeholder spread fails
//! this). A direct `expand` of the shipped contributor is therefore refused unless it would
//! build the same sub-graph.
//!
//! # Sources (partial)
//!
//! `expand` checks the source kinds of all six parameters (`source_kind_not_accepted`,
//! AC-3), but `contributor/v1` attaches sources only to input nodes, so only the
//! qualification record of `tip_radius` is carried into the sub-graph; the sources of the
//! values substituted into the operator parameters are checked and then not recorded
//! (REQ-UNC.MODEL.CONTRIB.CONTRACT-002 is not met for them; a CONTRACT follow-up).

use std::collections::BTreeMap;

use fid_kci::kci::json::Json;
use fid_kci::manifest::KernelManifest;
use fid_kunc::contrib::stylus::{
    stylus_radius, InputReason, Orientation, StylusError, StylusParams, StylusQual, ALGORITHM_ID, INPUT_PORT,
    OUTPUT_PORT,
};
use fid_kunc::dist::{Distribution, Params as DistParams, Quantity, UnitCode};
use fid_kunc::model::{OperatorNode, SourceRef, UncertaintyModel};

use super::{expand_inner, ContribError, ContributorModel, ParamInput, SubGraph};

/// ID of the shipped contributor.
pub const STYLUS_QUAL_ID: &str = "uc:stylus-qual@1.0.0";

/// The shipped `contributor/v1` document.
pub const STYLUS_QUAL_JSON: &[u8] = include_bytes!("../../contributors/uc_stylus_qual.json");

/// The parameter (and input node) of the tip radius deviation.
pub const TIP_RADIUS: &str = "tip_radius";

/// The operator's algorithm ID without the version, and the one version this crate checks.
const STYLUS_ALGORITHM: &str = "unc.contrib.stylus_radius";
const STYLUS_VERSION: &str = "1.0.0";

/// The shipped contributor, parsed and its declared digest verified.
pub fn stylus_qual() -> Result<ContributorModel, ContribError> {
    let model = ContributorModel::parse(STYLUS_QUAL_JSON)?;
    if model.id() != STYLUS_QUAL_ID {
        return Err(ContribError::Internal { reason: "shipped stylus contributor has another id" });
    }
    Ok(model)
}

/// The plain expansion parameters for `qual` and `orientation`: the four qualification
/// values, the orientation's sensitivity and `tip_radius = 0`, without a distribution (so a
/// direct `expand` with them recentres the template's placeholder spread and is refused).
pub fn stylus_qual_params(qual: &StylusQual, orientation: Orientation) -> BTreeMap<String, ParamInput> {
    let mut params = BTreeMap::new();
    for (name, value) in [
        ("coverage_factor", qual.coverage_factor),
        ("form_range", qual.form_range),
        ("orientation", orientation.sensitivity()),
        (TIP_RADIUS, 0.0),
        ("u_fit", qual.u_fit),
        ("u_ref_expanded", qual.u_ref_expanded),
    ] {
        params.insert(name.to_owned(), ParamInput::value(value));
    }
    params
}

/// Expands the shipped contributor for `instance_id` with the tip radius input `N(0, u_r)`:
/// range checks (`out_of_range`), source kinds (`source_kind_not_accepted`, `sources` keyed
/// by parameter name, `tip_radius` included), node ID prefixes, validation against `manifest`
/// (`contributor_invalid`) and the stylus node check.
///
/// When the kernel cannot compute `u_r` (a value outside the operator's domain), the input is
/// left without a distribution, so `expand`'s own checks report the error in their order
/// (`out_of_range` first, then the node check); nothing is dropped.
pub fn expand_stylus_qual(
    instance_id: &str,
    qual: &StylusQual,
    orientation: Orientation,
    sources: &BTreeMap<String, SourceRef>,
    manifest: &KernelManifest,
) -> Result<SubGraph, ContribError> {
    let contributor = stylus_qual()?;
    let mut params = stylus_qual_params(qual, orientation);
    if let Ok(u_r) = stylus_radius(qual) {
        let dist = Distribution::normal(Quantity::new(0.0, UnitCode::Metre), Quantity::new(u_r, UnitCode::Metre))
            .map_err(|_| ContribError::Internal { reason: "tip radius distribution refused" })?;
        params.insert(TIP_RADIUS.to_owned(), ParamInput::with_distribution(0.0, dist));
    }
    expand_inner(&contributor, instance_id, &params, sources, manifest, Some(TIP_RADIUS))
}

fn schema(field: &str, detail: String) -> ContribError {
    ContribError::SchemaInvalid { field: field.to_owned(), detail }
}

/// Maps a kernel refusal of a node's parameters to the contributor parameter that supplied
/// the value: `out_of_range` naming that parameter and its declared range for a value the
/// operator cannot apply, `schema_invalid` when the template wrote the value itself (no
/// `$param:` slot) or the parameter set is malformed, `bad_params` when `u_r` is not
/// representable.
fn map_kernel_error(
    e: StylusError,
    template_op: &OperatorNode,
    contributor: &ContributorModel,
    params: &BTreeMap<String, ParamInput>,
) -> ContribError {
    let StylusError::InvalidInput { name, reason } = e else {
        return ContribError::bad("stylus tip radius uncertainty is not representable");
    };
    match reason {
        InputReason::NotFinite | InputReason::Negative | InputReason::NotPositive | InputReason::NotAnOrientation => {}
        InputReason::Underflow => return ContribError::bad("stylus tip radius uncertainty is not representable"),
        _ => return schema("template.operators.params", e.to_string()),
    }
    let slot = match &template_op.params {
        Json::Obj(members) => members.iter().find(|(k, _)| k == name).map(|(_, v)| v),
        _ => None,
    };
    let pname = match slot {
        Some(Json::Str(s)) => s.strip_prefix("$param:"),
        _ => None,
    };
    let spec = pname.and_then(|p| contributor.params().iter().find(|s| s.name == p));
    match (spec, pname.and_then(|p| params.get(p))) {
        (Some(spec), Some(input)) => {
            ContribError::OutOfRange { param: spec.name.clone(), value: input.value, min: spec.min, max: spec.max }
        }
        _ => schema("template.operators.params", e.to_string()),
    }
}

/// Step 6 of `expand` for `unc.contrib.stylus_radius` nodes of the expanded `model`: the
/// version must be `1.0.0`, the ports `r` and `size` in metres, the parameters ones the
/// operator applies (see [`map_kernel_error`]), and the one input feeding `r` an input node
/// whose distribution is exactly `N(0, u_r)` in metres (a `-0.0` mean counts as zero).
pub(crate) fn check_nodes(
    contributor: &ContributorModel,
    instance_id: &str,
    params: &BTreeMap<String, ParamInput>,
    model: &UncertaintyModel,
) -> Result<(), ContribError> {
    let prefix = format!("{instance_id}.");
    for op in model.operators().iter().filter(|op| op.algorithm_id == STYLUS_ALGORITHM) {
        if op.algorithm_version != STYLUS_VERSION {
            return Err(schema("template.operators", format!("unsupported {STYLUS_ALGORITHM} version")));
        }
        let template_op = op
            .id
            .strip_prefix(&prefix)
            .and_then(|id| contributor.template().operators().iter().find(|t| t.id == id))
            .ok_or(ContribError::Internal { reason: "expanded operator has no template node" })?;
        let port_in =
            matches!(op.ports_in.as_slice(), [p] if p.name == INPUT_PORT && p.unit == UnitCode::Metre && p.arity == 1);
        let port_out = matches!(op.ports_out.as_slice(), [p] if p.name == OUTPUT_PORT && p.unit == UnitCode::Metre);
        if !(port_in && port_out) {
            return Err(schema("template.operators.ports", format!("{ALGORITHM_ID} takes r and gives size, in si:m")));
        }
        let mapped = |e: StylusError| map_kernel_error(e, template_op, contributor, params);
        let node = StylusParams::from_json(&op.params).map_err(mapped)?;
        let u_r = stylus_radius(&node.qual).map_err(mapped)?;
        let mut feeding = model.edges().iter().filter(|e| e.to.node == op.id && e.to.port == INPUT_PORT);
        let input = match (feeding.next(), feeding.next()) {
            (Some(e), None) => model.inputs().iter().find(|i| i.id == e.from.node),
            _ => None,
        };
        let exact = input.is_some_and(|i| {
            i.unit == UnitCode::Metre
                && matches!(i.distribution.params(), DistParams::Normal { mu, sigma }
                    if mu == 0.0 && sigma.to_bits() == u_r.to_bits())
        });
        if !exact {
            return Err(ContribError::bad("stylus tip radius input must be N(0, u_r) in metres"));
        }
    }
    Ok(())
}
