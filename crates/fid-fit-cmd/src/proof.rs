//! Whether the answer of a fit is proven to be the best one, in words: the member `optimum` of a value and
//! of the result of a command. It follows from the other members of the value, and a value whose words are
//! others is refused. Values of before 2026-12-22 lack it.
//!
//! The rule is that of [`fid_fit::proof`], which the kernel uses too; here it reads the members of the value. One case is
//! of the commands alone: a curve whose place was given is measured there and nothing is sought: the words are [`GIVEN`].

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_fit::proof::{Claim, NOT_PROVEN, PROVEN, PROVEN_NEAR};

use crate::defs::strs;
use crate::{obj, text};

/// Of a zone about a curve that stays where it is.
pub const GIVEN: &str = "measured where the curve was given, nothing was sought";

type Members = BTreeMap<String, CValue>;

fn member<'v>(o: &'v Members, key: &str) -> Option<&'v Members> {
    match o.get(key) {
        Some(CValue::Obj(o)) => Some(o),
        _ => None,
    }
}

fn number(o: &Members, key: &str) -> Option<f64> {
    match o.get(key) {
        Some(CValue::Num(x)) => Some(*x),
        _ => None,
    }
}

fn given(value: &Members) -> bool {
    let curve = member(value, "params").and_then(|p| member(p, "curve"));
    curve.is_some_and(|c| matches!(c.get("placement"), Some(CValue::Str(s)) if s == "fixed"))
}

/// The words for a value; one that lacks a part is not proven.
pub(crate) fn words(value: &Members) -> CValue {
    if given(value) {
        return text(GIVEN);
    }
    text(claim(value).map_or(NOT_PROVEN, |c| fid_fit::proof::words(&c)))
}

/// The words for the value of a fit that is not proven to be the best one, for whatever is made from its feature; `None`
/// for any other.
pub fn not_proven(value: &Members) -> Option<&'static str> {
    (words(value) == text(NOT_PROVEN)).then_some(NOT_PROVEN)
}

/// What the rule looks at; `None` for a value that lacks a part.
fn claim(value: &Members) -> Option<Claim<'_>> {
    let Some(CValue::Str(algorithm)) = value.get("algorithm") else { return None };
    let (feature, method) = algorithm.strip_prefix("fit.")?.split_once('@')?.0.split_once('.')?;
    let stats = member(value, "stats")?;
    let spread = number(stats, "max")? - number(stats, "min")?;
    // A certificate without its gap proves nothing.
    let gap = member(value, "certificate").map(|c| number(c, "gap").unwrap_or(f64::NAN));
    let optimality = member(value, "tangent").and_then(|t| t.get("optimality"));
    let constraints = member(value, "params").and_then(|p| member(p, "constraints"));
    Some(Claim {
        feature,
        method,
        local_optimum_only: value.get("local_optimum_only") == Some(&CValue::Bool(true)),
        strict_local: method.starts_with("tan_") && !matches!(optimality, Some(CValue::Str(s)) if s != "strict_local"),
        gap,
        spread,
        width: number(value, "zone_width").unwrap_or(f64::INFINITY),
        held: constraints.is_some_and(|c| c.contains_key("direction")),
        near: constraints.is_some_and(|c| c.contains_key("near")),
    })
}

/// The schema of the member `optimum` of a result.
pub(crate) fn schema() -> (&'static str, CValue) {
    let d = "Whether a better answer is ruled out, everywhere or within the region that was searched: for an inscribed fit the trust region of `tr_fraction`, for a minimum-zone sphere one radius, for a minimum-zone cylinder with `near` 30 degrees about it, for a tangential cylinder of a given direction half a radius about the least-squares feature, and for a circumscribed cylinder the axes that still go through the feature and not across it. An answer that is not proven can still be the best one: pass these words on with it. A zone or an envelope counts as proven when what is left open (`gap`) is at most a ten-thousandth of the spread of the residuals, or 0.1 nm.";
    (
        "optimum",
        obj([
            ("type", text("string")),
            ("enum", strs(&[PROVEN, PROVEN_NEAR, NOT_PROVEN, GIVEN])),
            ("description", text(d)),
        ]),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::num;

    fn said(algorithm: &str, more: Vec<(&str, CValue)>) -> bool {
        let stats = obj([("max", num(1e-5)), ("min", num(-1e-5))]);
        let mut v: Members = more.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        v.insert("algorithm".to_string(), text(algorithm));
        v.insert("stats".to_string(), stats);
        let w = words(&v);
        w != text(NOT_PROVEN)
    }

    #[test]
    fn only_what_is_proven_is_called_so() {
        let gap = |g: f64| vec![("certificate", obj([("gap", num(g))]))];
        assert!(said("fit.plane.ls@1.0.0", vec![]));
        assert!(!said("fit.cylinder.ls@1.0.0", vec![("local_optimum_only", CValue::Bool(false))]));
        assert!(!said("fit.circle2.ls@1.0.0", vec![]));
        // One per cent of the form, 0.2 um, is not what a user takes for proven.
        assert!(!said("fit.sphere.mz@1.0.0", gap(2e-7)));
        assert!(said("fit.sphere.mz@1.0.0", gap(2e-9)));
        assert!(said("fit.line3.mz@1.0.0", vec![("certificate", CValue::Null)]));
        let mut flagged = gap(0.0);
        flagged.push(("local_optimum_only", CValue::Bool(true)));
        assert!(!said("fit.cylinder.mi@1.0.0", flagged));
        for (o, want) in [("global", true), ("closed_form", true), ("strict_local", false)] {
            assert_eq!(said("fit.plane.tan_l2@1.0.0", vec![("tangent", obj([("optimality", text(o))]))]), want);
        }
        assert!(words(&Members::new()) == text(NOT_PROVEN));
    }
}
