//! What the value of a constructed feature has to look like (REQ-KRN.CONS.OPS.CMD-006). An event is
//! checked with it when a command makes it and again on each replay, so that no damaged or forged value
//! becomes a feature.
//!
//! The check knows the form of a value, not the support table: a later version of an algorithm, or a
//! table without it, must not make a project unreadable. It does not construct again.

use std::f64::consts::FRAC_PI_2;

use fid_canon::CValue;
use fid_construct::contract::{ConstructAlgorithmId, ConstructedElement};
use fid_construct::ops_table::Op;
use fid_fit::contract::Primitive;
use fid_fit::proof::NOT_PROVEN;
use fid_fit_cmd::rules::{self, OFF_PLANE, OLDER};
use fid_fit_cmd::shape::{digest, exactly, feature_of, number, text, wrong, Members};
use fid_geo_cmd::valued::digest_of;
use fid_project::{TreeError, Uuid};

use crate::{is_vector, MADE};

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
pub const DIAGNOSTICS: [&str; 7] =
    ["angle", "angle_to_normal", "axis_distance", "distance", "signed_distance", "skew_distance", "tangency_margin"];
/// Most inputs of an operation.
pub const MAX_INPUTS: usize = 3;

/// What an input says that is itself made from a feature without a proof.
pub(crate) const FROM_NOT_PROVEN: &str = "made from a feature that is not proven to be the best one";

/// Says in the member `warnings` of a result which of its inputs are not proven to be the best ones.
pub(crate) fn warn(out: &mut Members) {
    let Some(CValue::Arr(inputs)) = out.get("inputs") else { return };
    let mut warnings = Vec::new();
    for i in inputs {
        let CValue::Obj(i) = i else { continue };
        if let (Some(CValue::Str(says)), Some(CValue::Str(element))) = (i.get(OPTIMUM), i.get("element")) {
            warnings
                .push(CValue::Str(format!("the input {element} is {says}; this result would move with a better one")));
        }
    }
    if !warnings.is_empty() {
        out.insert("warnings".to_string(), CValue::Arr(warnings));
    }
}

/// The words that go on with a feature of the value `value`, when it is a fit that is not proven to be the best one,
/// that an older method made without a look at what is looked at now ([`rules`]), whose plane does not suit its points, or
/// was made from such a feature; `None` for any other.
pub fn doubt(value: &CValue) -> Option<&'static str> {
    let CValue::Obj(o) = value else { return None };
    if o.get("algorithm").is_some_and(|a| matches!(a, CValue::Str(a) if a.starts_with("fit."))) {
        return fid_fit_cmd::proof::not_proven(o).or_else(|| rules::mark(o));
    }
    let Some(CValue::Arr(inputs)) = o.get("inputs") else { return None };
    let marked = |i: &CValue| matches!(i, CValue::Obj(i) if i.contains_key(OPTIMUM));
    inputs.iter().any(marked).then_some(FROM_NOT_PROVEN)
}

/// What must not be missed of the value of a feature, for whoever shows it: the warnings of a fit, and of a construction
/// that it was made from a feature in doubt.
pub fn remarks(_: &str, value: &CValue) -> Vec<String> {
    match value {
        CValue::Obj(o) if matches!(o.get("algorithm"), Some(CValue::Str(a)) if a.starts_with("fit.")) => {
            fid_fit_cmd::warnings(o)
        }
        _ => doubt(value).map(str::to_string).into_iter().collect(),
    }
}

/// The member of an input that says so. An input without a doubt does not have it.
pub(crate) const OPTIMUM: &str = "optimum";

/// The members of one input of a value.
pub(crate) fn one_input(i: &CValue) -> Result<&Members, TreeError> {
    let CValue::Obj(all) = i else { return Err(wrong("an input is not an object")) };
    if let Some(says) = all.get(OPTIMUM) {
        if !matches!(says, CValue::Str(s) if [NOT_PROVEN, FROM_NOT_PROVEN, OLDER, OFF_PLANE].contains(&s.as_str())) {
            return Err(wrong("an input says something unknown of its optimum"));
        }
        return exactly(Some(i), "an input", &["digest", "element", OPTIMUM, "role"]);
    }
    exactly(Some(i), "an input", &["digest", "element", "role"])
}

/// Whether these are inputs as a value names them.
pub(crate) fn check_inputs(inputs: &[CValue]) -> Result<(), TreeError> {
    for i in inputs {
        let i = one_input(i)?;
        digest(i, "digest")?;
        Uuid::parse(text(i, "element")?).map_err(|_| wrong("the element of an input is not a UUID"))?;
        if text(i, "role")?.is_empty() {
            return Err(wrong("an input has no role"));
        }
    }
    Ok(())
}

/// The kind of the feature of a value, which is one of `kinds` and has the numbers of `output_digest`.
pub(crate) fn exact_feature(o: &Members, kinds: &[Primitive]) -> Result<Primitive, TreeError> {
    let exact = feature_of(o.get("feature"))?;
    if !kinds.contains(&exact.primitive()) {
        return Err(wrong("the feature is not of a kind that this command makes"));
    }
    // The kernel gives features with unit directions and their sign, and the long axis of an ellipse
    // first. Its digest is over every bit of those numbers, so it can be made again from them.
    let element = ConstructedElement::restored(&exact).map_err(|e| wrong(&format!("the feature: {e}")))?;
    if digest(o, "output_digest")? != element.digest() {
        return Err(wrong("output_digest is not the digest of the feature"));
    }
    Ok(exact.primitive())
}

/// The kind of the feature in the value of an event of `op`, or what is wrong with the value.
pub fn check(op: Op, value: &CValue) -> Result<Primitive, TreeError> {
    let o = exactly(Some(value), "it", &KEYS)?;
    let algorithm = ConstructAlgorithmId::parse(text(o, "algorithm")?).map_err(|_| wrong("algorithm is not an ID"))?;
    if algorithm.op() != op.as_str() {
        return Err(wrong("the algorithm is of another operation"));
    }
    let feature = exact_feature(o, &MADE)?;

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
        let x = number(diagnostics, key)?;
        let possible = match key.as_str() {
            "angle" | "angle_to_normal" => (0.0..=FRAC_PI_2).contains(&x),
            "signed_distance" => true,
            _ => x >= 0.0,
        };
        if !possible {
            return Err(wrong(&format!("{key} is out of range")));
        }
    }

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
