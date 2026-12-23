//! What the value of a cylinder says of its diameter where the points hold it badly.
//!
//! | member | what it is |
//! |---|---|
//! | `diameter_range` | the least and the largest diameter that the points allow, if a real part can have a form of 20 um; about the same if only the axis is in doubt (`fid_fit::ls_cyl::CylinderFit::doubt`); only with a fit that is marked for it |
//! | `diameter_deviation` | the standard deviation of the diameter from the scatter of the points, by least squares; only if it is above [`PART`] of the diameter or [`LEAST`] |
//!
//! Both in metres. A form with a few lobes is no scatter: it moves the diameter by more than the deviation says.

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_fit::contract::{FitError, FitParams, FitResult, FittedFeature, PointsView};
use fid_fit::ls_cyl::radius_hold;
use fid_project::TreeError;

use crate::shape::{number, numbers, wrong};
use crate::{num, nums};

type Members = BTreeMap<String, CValue>;

pub(crate) const RANGE: &str = "diameter_range";
pub(crate) const DEVIATION: &str = "diameter_deviation";

const PART: f64 = 1e-3;
const LEAST: f64 = 10e-6;

/// The members for a fit of `pts`; none for another feature.
#[allow(clippy::result_large_err)]
pub(crate) fn members(
    pts: &PointsView<'_>,
    params: &FitParams,
    fit: &FitResult,
    flagged: bool,
) -> Result<Vec<(&'static str, CValue)>, FitError> {
    let FittedFeature::Cylinder { r, .. } = fit.feature else { return Ok(Vec::new()) };
    let hold = radius_hold(pts, params, fit, flagged)?;
    let mut out = Vec::new();
    if let Some(range) = hold.doubt {
        out.push((RANGE, nums(&range.map(|r| 2.0 * r))));
    }
    if let Some(by) = hold.deviation.map(|by| 2.0 * by).filter(|by| *by > LEAST || *by > PART * 2.0 * r) {
        out.push((DEVIATION, num(by)));
    }
    Ok(out)
}

/// Checks the members of a stored value that has them.
pub(crate) fn check(o: &Members) -> Result<(), TreeError> {
    if o.contains_key(RANGE) {
        match numbers(o, RANGE)?[..] {
            [least, most] if 0.0 < least && least <= most => {}
            _ => return Err(wrong("diameter_range is not a range")),
        }
    }
    if o.contains_key(DEVIATION) && number(o, DEVIATION)? <= 0.0 {
        return Err(wrong("diameter_deviation is not above 0"));
    }
    Ok(())
}

/// Millimetres to a tenth of a micrometre.
fn mm(x: f64) -> String {
    format!("{:.4}", 1000.0 * x)
}

/// The range in words, in place of the general warning of [`crate::proof`].
pub(crate) fn range(value: &Members) -> Option<String> {
    let [least, most] = numbers(value, RANGE).ok()?[..] else { return None };
    if most <= least * 1.03 {
        return Some(format!(
            "not proven: with the form that a real part can have, the points also lie on a cylinder of about the same diameter ({} to {} mm) whose axis is more than 5 degrees from this one; measure over a longer part of the axis before you decide on it",
            mm(least),
            mm(most)
        ));
    }
    Some(format!(
        "not proven: with the form that a real part can have, the points allow diameters from {} to {} mm; measure more of the circumference, or more points along the axis, before you decide on the diameter or the axis",
        mm(least),
        mm(most)
    ))
}

/// What is to be said beside it.
pub(crate) fn remarks(value: &Members) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(by) = number(value, DEVIATION) {
        out.push(format!(
            "the points scatter so much, or cover so little, that the diameter is known to {} mm only (one standard deviation)",
            mm(by)
        ));
    }
    let object = |o: &Members, key: &str| match o.get(key) {
        Some(CValue::Obj(o)) => Some(o.clone()),
        _ => None,
    };
    let known = object(value, "params").and_then(|p| object(&p, "constraints"));
    let near = known.is_some_and(|c| c.contains_key("near"));
    let least_squares = matches!(value.get("algorithm"), Some(CValue::Str(a)) if a.starts_with("fit.cylinder.ls@"));
    let n = object(value, "stats").and_then(|s| number(&s, "n").ok());
    if near && least_squares && n.is_some_and(|n| n <= 6.0) {
        out.push("so few points do not show it if one of them is wrong: measure at least one more".to_owned());
    }
    out
}
