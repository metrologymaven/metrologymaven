//! The shipped probe and stylus qualification contributor `uc:stylus-qual@1.0.0` and its
//! typed expansion (spec node `UNC.MODEL.CONTRIB.STYLUS`).
//!
//! The data file `contributors/uc_stylus_qual.json` (written and checked by the independent
//! script `fixtures/unc/model/contrib/make_stylus_cases.py`) is a `contributor/v1` document.
//! Its template is one input, one operator and one output:
//!
//! ```text
//! tip_radius_z (si:1, N(0, 1)) --z--> radius_op (unc.contrib.stylus_radius@1.0.0) --size--> size_deviation (si:m)
//! ```
//!
//! `tip_radius_z` is the standardised tip radius deviation from the qualification; the
//! operator returns `size = (s * u_r) * z` (see `fid_kunc::contrib::stylus`), so the
//! sub-graph's sensitivity to the tip radius deviation `u_r z` is the orientation's `s` and
//! the standard uncertainty of `size_deviation` is `|s| u_r`.
//!
//! # Parameters (REQ-UNC.MODEL.CONTRIB.STYLUS-002, -003)
//!
//! | name | unit | valid range | accepted sources |
//! |---|---|---|---|
//! | `coverage_factor` | `si:1` | 1 to 10 | `certificate`, `dcc` |
//! | `form_range` | `si:m` | 0 to 1e-4 | `qualification` |
//! | `orientation` | `si:1` | -2 to 2 | `declared` |
//! | `tip_radius_z` | `si:1` | 0 to 0 | `qualification` |
//! | `u_fit` | `si:m` | 0 to 1e-4 | `qualification` |
//! | `u_ref_expanded` | `si:m` | 1e-9 to 1e-4 | `certificate`, `dcc` |
//!
//! The ranges are project choices `[unverified]`. `u_ref_expanded`, `coverage_factor`,
//! `u_fit` and `form_range` are substituted into the operator parameters; `tip_radius_z`
//! carries the qualification record as the source of the input node (its value is the mean
//! of the standardised deviation, always 0). `orientation` is spelled as its sensitivity
//! (`+2`, `-2`, `+1`, `-1`) because `contributor/v1` parameters are numbers;
//! [`expand_stylus_qual`] takes an [`Orientation`], so it can only write one of the four.
//! A direct [`expand`] call with another value in range (`0.5`, say) yields a sub-graph
//! whose operator refuses its parameters (`invalid_input{orientation, not_an_orientation}`)
//! when evaluated or differentiated, because the contract has no enumerated parameters.
//!
//! The source references of the four qualification values are checked by [`expand`]
//! (`source_kind_not_accepted`, AC-3), but `contributor/v1` attaches sources only to input
//! nodes, so only the qualification record of `tip_radius_z` is carried into the sub-graph.

use std::collections::BTreeMap;

use fid_kci::manifest::KernelManifest;
use fid_kunc::contrib::stylus::{Orientation, StylusQual};
use fid_kunc::model::SourceRef;

use super::{expand, ContribError, ContributorModel, ParamInput, SubGraph};

/// ID of the shipped contributor.
pub const STYLUS_QUAL_ID: &str = "uc:stylus-qual@1.0.0";

/// The shipped `contributor/v1` document.
pub const STYLUS_QUAL_JSON: &[u8] = include_bytes!("../../contributors/uc_stylus_qual.json");

/// The parameter (and input node) that carries the qualification record into the sub-graph.
pub const TIP_RADIUS_Z: &str = "tip_radius_z";

/// The shipped contributor, parsed and its declared digest verified.
pub fn stylus_qual() -> Result<ContributorModel, ContribError> {
    let model = ContributorModel::parse(STYLUS_QUAL_JSON)?;
    if model.id() != STYLUS_QUAL_ID {
        return Err(ContribError::Internal { reason: "shipped stylus contributor has another id" });
    }
    Ok(model)
}

/// The expansion parameters for `qual` and `orientation`: the four qualification values,
/// the orientation's sensitivity and `tip_radius_z = 0`.
pub fn stylus_qual_params(qual: &StylusQual, orientation: Orientation) -> BTreeMap<String, ParamInput> {
    let mut params = BTreeMap::new();
    for (name, value) in [
        ("coverage_factor", qual.coverage_factor),
        ("form_range", qual.form_range),
        ("orientation", orientation.sensitivity()),
        (TIP_RADIUS_Z, 0.0),
        ("u_fit", qual.u_fit),
        ("u_ref_expanded", qual.u_ref_expanded),
    ] {
        params.insert(name.to_owned(), ParamInput::value(value));
    }
    params
}

/// Expands the shipped contributor for `instance_id` through [`expand`]: range checks
/// (`out_of_range`), source kinds (`source_kind_not_accepted`, `sources` keyed by parameter
/// name, `tip_radius_z` included), node ID prefixes and validation against `manifest`
/// (`contributor_invalid`).
pub fn expand_stylus_qual(
    instance_id: &str,
    qual: &StylusQual,
    orientation: Orientation,
    sources: &BTreeMap<String, SourceRef>,
    manifest: &KernelManifest,
) -> Result<SubGraph, ContribError> {
    let contributor = stylus_qual()?;
    expand(&contributor, instance_id, &stylus_qual_params(qual, orientation), sources, manifest)
}
