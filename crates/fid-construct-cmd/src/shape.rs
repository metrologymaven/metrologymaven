//! What the value of a constructed feature has to look like (REQ-KRN.CONS.OPS.CMD-006). An event is
//! checked with it when a command makes it and again on each replay, so that no damaged or forged value
//! becomes a feature.
//!
//! The check knows the form of a value, not the support table: a later version of an algorithm, or a
//! table without it, must not make a project unreadable. It does not construct again.

use fid_canon::CValue;
use fid_construct::contract::ConstructAlgorithmId;
use fid_construct::ops_table::Op;
use fid_fit::contract::Primitive;
use fid_fit_cmd::shape::{digest, exactly, feature_of, number, text, wrong};
use fid_geo_cmd::valued::digest_of;
use fid_project::{TreeError, Uuid};

use crate::{is_vector, IN_SPACE};

/// The members of a value.
const KEYS: [&str; 9] = [
    "algorithm",
    "diagnostics",
    "feature",
    "inputs",
    "output_digest",
    "params",
    "params_digest",
    "reversed",
    "swapped",
];
/// What an algorithm can measure.
pub const DIAGNOSTICS: [&str; 5] = ["angle", "angle_to_normal", "signed_distance", "skew_distance", "tangency_margin"];
/// Most inputs of an operation.
pub const MAX_INPUTS: usize = 3;

/// Whether these are inputs as a value names them.
pub(crate) fn check_inputs(inputs: &[CValue]) -> Result<(), TreeError> {
    for i in inputs {
        let i = exactly(Some(i), "an input", &["digest", "element", "role"])?;
        digest(i, "digest")?;
        Uuid::parse(text(i, "element")?).map_err(|_| wrong("the element of an input is not a UUID"))?;
        if text(i, "role")?.is_empty() {
            return Err(wrong("an input has no role"));
        }
    }
    Ok(())
}

/// The kind of the feature in the value of an event of `op`, or what is wrong with the value.
pub fn check(op: Op, value: &CValue) -> Result<Primitive, TreeError> {
    let o = exactly(Some(value), "it", &KEYS)?;
    let algorithm = ConstructAlgorithmId::parse(text(o, "algorithm")?).map_err(|_| wrong("algorithm is not an ID"))?;
    if algorithm.op() != op.as_str() {
        return Err(wrong("the algorithm is of another operation"));
    }
    let feature = feature_of(o.get("feature"))?.primitive();
    if !IN_SPACE.contains(&feature) {
        return Err(wrong("the feature is not one in space"));
    }

    let Some(CValue::Arr(inputs)) = o.get("inputs") else { return Err(wrong("inputs is not a list")) };
    if inputs.is_empty() || inputs.len() > MAX_INPUTS {
        return Err(wrong("there are no inputs, or too many"));
    }
    check_inputs(inputs)?;
    for key in ["reversed", "swapped"] {
        if !matches!(o.get(key), Some(CValue::Bool(_))) {
            return Err(wrong(&format!("{key} is neither true nor false")));
        }
    }

    let Some(CValue::Obj(diagnostics)) = o.get("diagnostics") else {
        return Err(wrong("diagnostics is not an object"));
    };
    for key in diagnostics.keys() {
        if !DIAGNOSTICS.contains(&key.as_str()) {
            return Err(wrong("diagnostics has an unknown member"));
        }
        number(diagnostics, key)?;
    }

    digest(o, "output_digest")?;
    let stands = o.get("params");
    let params = exactly(stands, "params", &["angular_threshold", "distance_threshold", "toward", "values"])?;
    for key in ["angular_threshold", "distance_threshold"] {
        if number(params, key)? < 0.0 {
            return Err(wrong(&format!("{key} is negative")));
        }
    }
    if params.get("toward") == Some(&CValue::Null) {
        if o.get("reversed") != Some(&CValue::Bool(false)) {
            return Err(wrong("reversed is true without toward"));
        }
    } else if !params.get("toward").is_some_and(is_vector) {
        return Err(wrong("toward is not three numbers"));
    }
    let Some(CValue::Obj(values)) = params.get("values") else { return Err(wrong("values is not an object")) };
    if !values.values().all(|v| matches!(v, CValue::Num(_) | CValue::Str(_) | CValue::Bool(_))) {
        return Err(wrong("a named value is neither a number nor a choice"));
    }
    if digest(o, "params_digest")? != digest_of(stands.unwrap_or(&CValue::Null))? {
        return Err(wrong("params_digest is not the digest of params"));
    }
    Ok(feature)
}
