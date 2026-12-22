//! Whether the answer of a fit is proven to be the best one, in words: the member `optimum` of a value and
//! of the result of a command. It follows from the other members of the value, and a value whose words are
//! others is refused. Values of before 2026-12-22 lack it.
//!
//! 1. A fit marked `local_optimum_only` is not proven.
//! 2. The least-squares point, line and plane have a formula: proven. Every other least-squares fit is a
//!    search from a few starts, whose agreement is evidence and no proof: not proven.
//! 3. A tangential fit is as its `optimality` says; `strict_local` is not proven.
//! 4. A zone or an envelope without a certificate is exact or has a formula: proven. With one it is proven
//!    when its `gap` is at most [`REL`] of the spread of the residuals, or [`ABS`], whichever is larger.
//!    A minimum-zone cone, ellipse, slot, rectangle or curve lacks one only when it is perfect to rounding,
//!    so without one a zone wider than [`ABS`] is not proven.
//! 5. A curve whose place was given is measured there and nothing is sought: the words are [`GIVEN`].
//! 6. Some proofs are about a region and no more: an inscribed fit has its trust region, the minimum-zone
//!    sphere a cube of one radius, a tangential cylinder of a given direction half a radius, all about the
//!    least-squares feature. Farther away there can be a better answer: a keyhole has a larger circle in its
//!    other part. The words say so.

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
/// The same, among the answers near the least-squares feature.
pub const PROVEN_NEAR: &str = "proven to be the best one within the searched region";
pub const NOT_PROVEN: &str = "not proven to be the best one";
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

/// The zones without a formula: they lack a certificate only when there is no form.
const SEARCHED: [&str; 5] = ["fit.cone.mz", "fit.curve2d.mz", "fit.ellipse.mz", "fit.rectangle.mz", "fit.slot.mz"];

fn given(value: &Members) -> bool {
    let curve = member(value, "params").and_then(|p| member(p, "curve"));
    curve.is_some_and(|c| matches!(c.get("placement"), Some(CValue::Str(s)) if s == "fixed"))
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
        None => !SEARCHED.contains(&name) || number(value, "zone_width")? <= ABS,
        Some(c) => {
            let gap = number(c, "gap")?;
            gap <= ABS || gap <= REL * spread
        }
    })
}

/// Whether the proof is about a region only (rule 6).
fn near(value: &Members) -> bool {
    let Some(CValue::Str(a)) = value.get("algorithm") else { return true };
    let held = || {
        let given = member(value, "params").and_then(|p| member(p, "constraints"));
        given.is_some_and(|c| c.contains_key("direction"))
    };
    a.contains(".mi@") || a.starts_with("fit.sphere.mz@") || a.starts_with("fit.cylinder.tan_") && held()
}

/// The words for a value; one that lacks a part is not proven.
pub(crate) fn words(value: &Members) -> CValue {
    if given(value) {
        return text(GIVEN);
    }
    text(match (proven(value), near(value)) {
        (Some(true), false) => PROVEN,
        (Some(true), true) => PROVEN_NEAR,
        _ => NOT_PROVEN,
    })
}

/// The schema of the member `optimum` of a result.
pub(crate) fn schema() -> (&'static str, CValue) {
    let d = "Whether a better answer is ruled out, everywhere or within the region that was searched: for an inscribed fit the trust region of `tr_fraction`, for a minimum-zone sphere one radius and for a tangential cylinder of a given direction half a radius about the least-squares feature. An answer that is not proven can still be the best one: pass these words on with it. A zone or an envelope counts as proven when what is left open (`gap`) is at most a ten-thousandth of the spread of the residuals, or 0.1 nm.";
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
        assert_eq!(w == text(PROVEN_NEAR), w != text(NOT_PROVEN) && near(&v));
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
