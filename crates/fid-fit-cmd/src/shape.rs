//! What the value of a fitted feature has to look like (REQ-KRN.LSQ.CMD-008). An event is checked
//! with it when a command makes it and again on each replay, so that no damaged or forged value
//! becomes a feature.
//!
//! The check knows the form of a value and what follows from the value itself: the number of the
//! residuals, the largest and the smallest one, and the digest of the parameters. It does not fit
//! again: a later version of an algorithm must not make a project unreadable.

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_fit::contract::{AlgorithmId, Primitive};
use fid_geo_cmd::valued::digest_of;
use fid_project::{TreeError, Uuid};
use fid_types::Digest;

use crate::FITS;

type Members = BTreeMap<String, CValue>;

fn wrong(what: &str) -> TreeError {
    TreeError::Schema(format!("the value of the feature: {what}"))
}

/// The object `v` with the members `keys` and no other.
fn exactly<'v>(v: Option<&'v CValue>, name: &str, keys: &[&str]) -> Result<&'v Members, TreeError> {
    let Some(CValue::Obj(o)) = v else { return Err(wrong(&format!("{name} is not an object"))) };
    if o.len() != keys.len() || !keys.iter().all(|k| o.contains_key(*k)) {
        return Err(wrong(&format!("{name} must have exactly the keys {}", keys.join(", "))));
    }
    Ok(o)
}

fn text<'v>(o: &'v Members, key: &str) -> Result<&'v str, TreeError> {
    match o.get(key) {
        Some(CValue::Str(s)) => Ok(s),
        _ => Err(wrong(&format!("{key} is not a text"))),
    }
}

fn number(o: &Members, key: &str) -> Result<f64, TreeError> {
    match o.get(key) {
        Some(CValue::Num(x)) if x.is_finite() => Ok(*x),
        _ => Err(wrong(&format!("{key} is not a number"))),
    }
}

fn count(o: &Members, key: &str) -> Result<f64, TreeError> {
    let n = number(o, key)?;
    if n < 0.0 || n.fract() != 0.0 {
        return Err(wrong(&format!("{key} is not a count")));
    }
    Ok(n)
}

fn numbers(o: &Members, key: &str) -> Result<Vec<f64>, TreeError> {
    let bad = || wrong(&format!("{key} is not a list of numbers"));
    let Some(CValue::Arr(a)) = o.get(key) else { return Err(bad()) };
    a.iter()
        .map(|x| if let CValue::Num(x) = x { Some(*x).filter(|x| x.is_finite()) } else { None }.ok_or_else(bad))
        .collect()
}

fn vector(o: &Members, key: &str, len: usize) -> Result<(), TreeError> {
    if numbers(o, key)?.len() != len {
        return Err(wrong(&format!("{key} does not have {len} numbers")));
    }
    Ok(())
}

fn digest(o: &Members, key: &str) -> Result<Digest, TreeError> {
    Digest::parse(text(o, key)?).map_err(|_| wrong(&format!("{key} is not a digest")))
}

/// The vectors of a feature of kind `p` with the number of their coordinates, and whether it has a
/// radius.
fn parts(p: Primitive) -> Option<(&'static [(&'static str, usize)], bool)> {
    Some(match p {
        Primitive::Point => (&[("c", 3)], false),
        Primitive::Line2 => (&[("d", 2), ("p", 2)], false),
        Primitive::Line3 => (&[("d", 3), ("p", 3)], false),
        Primitive::Plane => (&[("n", 3), ("p", 3)], false),
        Primitive::Circle2 => (&[("c", 2)], true),
        Primitive::Circle3 => (&[("c", 3), ("n", 3)], true),
        Primitive::Sphere => (&[("c", 3)], true),
        _ => return None,
    })
}

/// The members of a feature of kind `p`.
pub(crate) fn feature_keys(p: Primitive) -> Vec<&'static str> {
    let (vectors, radius) = parts(p).unwrap_or((&[], false));
    let mut keys: Vec<&str> = vectors.iter().map(|(k, _)| *k).chain(["kind"]).collect();
    if radius {
        keys.push("r");
    }
    keys
}

/// The kind of the feature in `value`, or what is wrong with the value.
pub fn check(value: &CValue) -> Result<Primitive, TreeError> {
    let kind = match value {
        CValue::Obj(o) => match o.get("feature") {
            Some(CValue::Obj(f)) => text(f, "kind")?,
            _ => return Err(wrong("there is no feature")),
        },
        _ => return Err(wrong("it is not an object")),
    };
    let known = FITS.iter().find(|c| c.primitive.slug() == kind);
    let command = known.ok_or_else(|| wrong("the feature is of an unknown kind"))?;

    let mut keys = vec![
        "algorithm",
        "diagnostics",
        "feature",
        "input",
        "output_digest",
        "params",
        "params_digest",
        "residuals",
        "seed",
        "stats",
    ];
    if command.plane {
        keys.extend(["frame", "off_plane"]);
    }
    let o = exactly(Some(value), "it", &keys)?;
    let algorithm = AlgorithmId::parse(text(o, "algorithm")?).map_err(|_| wrong("algorithm is not an ID"))?;
    if (algorithm.module.as_str(), algorithm.feature.as_str()) != ("fit", kind) {
        return Err(wrong("the algorithm makes features of another kind"));
    }

    let feature = exactly(o.get("feature"), "feature", &feature_keys(command.primitive))?;
    let (vectors, radius) = parts(command.primitive).ok_or_else(|| wrong("the feature is of an unknown kind"))?;
    for (key, len) in vectors {
        vector(feature, key, *len)?;
    }
    if radius && number(feature, "r")? <= 0.0 {
        return Err(wrong("the radius is not positive"));
    }
    if command.plane {
        let frame = exactly(o.get("frame"), "frame", &["origin", "u", "v"])?;
        for key in ["origin", "u", "v"] {
            vector(frame, key, 3)?;
        }
        let off = exactly(o.get("off_plane"), "off_plane", &["max", "min"])?;
        if number(off, "min")? > number(off, "max")? {
            return Err(wrong("off_plane has its limits the wrong way round"));
        }
    }

    let input = exactly(o.get("input"), "input", &["digest", "element"])?;
    digest(input, "digest")?;
    Uuid::parse(text(input, "element")?).map_err(|_| wrong("the element of the input is not a UUID"))?;
    digest(o, "output_digest")?;
    let params = exactly(o.get("params"), "params", &["constraints", "method", "nlls", "thresholds", "weights"])?;
    let params = digest_of(&CValue::Obj(params.clone()))?;
    if digest(o, "params_digest")? != params {
        return Err(wrong("params_digest is not the digest of params"));
    }
    if o.get("seed") != Some(&CValue::Null) {
        return Err(wrong("seed is not null"));
    }

    let diagnostics =
        exactly(o.get("diagnostics"), "diagnostics", &["cond", "grad_norm", "iterations", "rank", "stop"])?;
    for key in ["cond", "grad_norm"] {
        if number(diagnostics, key)? < 0.0 {
            return Err(wrong(&format!("{key} is negative")));
        }
    }
    count(diagnostics, "iterations")?;
    count(diagnostics, "rank")?;
    text(diagnostics, "stop")?;

    let residuals = numbers(o, "residuals")?;
    let stats = exactly(o.get("stats"), "stats", &["max", "mean", "min", "n", "rms", "std_dev"])?;
    if count(stats, "n")? != residuals.len() as f64 {
        return Err(wrong("there is not one residual for each point"));
    }
    let widest = |start: f64, pick: fn(f64, f64) -> f64| residuals.iter().copied().fold(start, pick);
    if number(stats, "max")? != widest(f64::NEG_INFINITY, f64::max)
        || number(stats, "min")? != widest(f64::INFINITY, f64::min)
    {
        return Err(wrong("max and min are not those of the residuals"));
    }
    for key in ["mean", "rms", "std_dev"] {
        number(stats, key)?;
    }
    Ok(command.primitive)
}
