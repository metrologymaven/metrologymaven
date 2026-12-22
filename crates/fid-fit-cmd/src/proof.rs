//! Whether the answer of a fit is proven to be the best one, in words, for the result of a command.
//!
//! It follows from the stored value, which has the parts of it, so that no value has to change:
//!
//! 1. A fit marked `local_optimum_only` is not proven.
//! 2. The least-squares point, line and plane have a formula: proven. Every other least-squares fit is a
//!    search from a few starts, whose agreement is evidence and no proof: not proven.
//! 3. A tangential fit is as its `optimality` says; `strict_local` is not proven.
//! 4. A zone or an envelope without a certificate is exact or has a formula: proven. With one it is proven
//!    when its `gap` is at most [`REL`] of the spread of the residuals, or [`ABS`], whichever is larger.

use std::collections::BTreeMap;

use fid_canon::CValue;

use crate::defs::strs;
use crate::{obj, text};

/// Largest gap of a proven result, as a part of the spread of the residuals.
pub const REL: f64 = 1e-4;
/// The same in metres, for parts whose form is a matter of rounding.
pub const ABS: f64 = 1e-10;

/// Nothing is better by more than a user would see.
pub const PROVEN: &str = "proven to be the best one";
pub const NOT_PROVEN: &str = "not proven to be the best one";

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

fn proven(value: &Members) -> Option<bool> {
    if value.get("local_optimum_only") == Some(&CValue::Bool(true)) {
        return Some(false);
    }
    let Some(CValue::Str(algorithm)) = value.get("algorithm") else { return None };
    let (name, _) = algorithm.split_once('@')?;
    if name.ends_with(".ls") {
        return Some(matches!(name, "fit.point.ls" | "fit.line2.ls" | "fit.line3.ls" | "fit.plane.ls"));
    }
    if let Some(t) = member(value, "tangent") {
        return Some(!matches!(t.get("optimality"), Some(CValue::Str(s)) if s == "strict_local"));
    }
    let stats = member(value, "stats")?;
    let spread = number(stats, "max")? - number(stats, "min")?;
    Some(match member(value, "certificate") {
        None => true,
        Some(c) => {
            let gap = number(c, "gap")?;
            gap <= ABS || gap <= REL * spread
        }
    })
}

/// The words for a stored value; a value that lacks a part is not proven.
pub(crate) fn words(value: &Members) -> CValue {
    text(if proven(value) == Some(true) { PROVEN } else { NOT_PROVEN })
}

/// The schema of the member `optimum` of a result.
pub(crate) fn schema() -> (&'static str, CValue) {
    let d = "Whether a better answer is ruled out. An answer that is not proven can still be the best one: pass these words on with it. A zone or an envelope counts as proven when what is left open (`gap`) is at most a ten-thousandth of the spread of the residuals, or 0.1 nm.";
    ("optimum", obj([("type", text("string")), ("enum", strs(&[PROVEN, NOT_PROVEN])), ("description", text(d))]))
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
        words(&v) == text(PROVEN)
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
