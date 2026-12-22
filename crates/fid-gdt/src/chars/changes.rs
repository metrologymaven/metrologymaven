//! What an edit changed, in words that a person can read (D-105).
//!
//! The state of a branch is the same for everybody who reads it, so a program can change a
//! tolerance that a person relies on. Whoever reads a characteristic, a datum or a result is
//! therefore told what was changed last, by whom, and whether a person has confirmed it. The caller
//! takes who and when from the journal; this module says what.

use super::model::{Characteristic, Wire};
use crate::decide;
use fid_canon::CValue;
use fid_io_reg::Principal;
use std::collections::{BTreeMap, BTreeSet};

/// One field that an edit changed. The values are as they were typed, such as `0.030 mm`; `None`
/// where there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    /// The path of the field, such as `dimension.limits.linear.max`.
    pub field: String,
    /// `tolerance`, `datum`, `modifier` or `other`.
    pub what: &'static str,
    /// The value before.
    pub old: Option<String>,
    /// The value after.
    pub new: Option<String>,
}

/// Every field that `new` has and `old` has not, or the other way round, or with another value.
pub fn differences(old: Option<&CValue>, new: &CValue) -> Vec<Difference> {
    let fields = |v: Option<&CValue>| {
        let mut out = BTreeMap::new();
        if let Some(v) = v {
            flatten(v, String::new(), &mut out);
        }
        out
    };
    let (old, new) = (fields(old), fields(Some(new)));
    let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    let changed = names.into_iter().filter(|k| old.get(*k) != new.get(*k));
    changed
        .map(|k| Difference { field: k.clone(), what: what(k), old: old.get(k).cloned(), new: new.get(k).cloned() })
        .collect()
}

fn flatten(v: &CValue, path: String, out: &mut BTreeMap<String, String>) {
    match v {
        CValue::Null => {}
        CValue::Obj(o) => {
            // A number with its unit is one value.
            if let (2, Some(CValue::Str(number)), Some(CValue::Str(unit))) = (o.len(), o.get("text"), o.get("unit")) {
                out.insert(path, format!("{number} {unit}"));
                return;
            }
            if o.is_empty() {
                out.insert(path.clone(), "set".to_owned());
            }
            for (k, v) in o {
                let path = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                flatten(v, path, out);
            }
        }
        CValue::Arr(a) => {
            for (i, v) in a.iter().enumerate() {
                flatten(v, format!("{path}[{}]", i + 1), out);
            }
        }
        CValue::Str(s) => {
            out.insert(path, s.clone());
        }
        other => {
            let shown = fid_canon::to_canonical_bytes(other).map(|b| String::from_utf8_lossy(&b).into_owned());
            out.insert(path, shown.unwrap_or_default());
        }
    }
}

fn what(field: &str) -> &'static str {
    let has = |part: &str| field.split(['.', '[']).any(|p| p == part);
    if field.starts_with("rules") {
        "rules"
    } else if has("datums") || has("feature") || has("faces") || has("targets") {
        "datum"
    } else if has("limits") || has("tolerance") || has("nominal") {
        "tolerance"
    } else if has("dimension") || has("fcf") || has("kind") {
        "modifier"
    } else {
        "other"
    }
}

/// Whether `new` lets pass what `old` does not: a limit further out or gone, or a tolerance that
/// grows with the size of the feature. An edit that cannot be compared counts, because a person has
/// to look at it.
pub fn is_wider(old: &Characteristic, new: &Characteristic) -> bool {
    let Ok(before) = decide::limits(old) else { return false };
    let Ok(after) = decide::limits(new) else { return true };
    let upper = match (&before.usl, &after.usl) {
        (Some(a), Some(b)) => b > a,
        (Some(_), None) => true,
        (None, _) => false,
    };
    let lower = match (&before.lsl, &after.lsl) {
        (Some(a), Some(b)) => b < a,
        (Some(_), None) => true,
        (None, _) => false,
    };
    let material = |c: &Characteristic| {
        let mut out = BTreeMap::new();
        flatten(&c.to_value(), String::new(), &mut out);
        out.into_iter()
            .filter(|(k, v)| k.starts_with("fcf.") && k.ends_with(".material") && v != "NONE")
            .collect::<Vec<_>>()
    };
    let conditions = material(new);
    before.unit != after.unit || upper || lower || (!conditions.is_empty() && conditions != material(old))
}

/// How a change is told. That of a program is not confirmed by anybody, unless it brings back what a
/// person gave (`back`).
pub fn note(by: Principal, created: bool, back: bool, wider: bool) -> String {
    let did = if created { "created" } else { "changed" };
    if by == Principal::Human {
        return format!("{did} by a person");
    }
    if back {
        return format!("{did} by a program, back to what a person gave");
    }
    let wider = if wider { "the tolerance is wider than before: " } else { "" };
    format!("{wider}{did} by a program, not confirmed by a person")
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj(items: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The schema of a list of changes.
pub fn schema() -> CValue {
    let of = |types: &[&str], d: &str| {
        let types = match types {
            [one] => text(one),
            _ => CValue::Arr(types.iter().map(|t| text(t)).collect()),
        };
        obj(vec![("description", text(d)), ("type", types)])
    };
    let members = vec![
        ("by", of(&["string"], "human, script or agent.")),
        ("confirmed", of(&["boolean"], "Whether a person gave the value.")),
        ("entry", of(&["string"], "The journal entry of the change.")),
        ("field", of(&["string"], "What was changed.")),
        ("new", of(&["string", "null"], "The value since.")),
        ("note", of(&["string"], "The change in words.")),
        ("old", of(&["string", "null"], "The value before.")),
        ("person", of(&["string", "null"], "The value that a person gave last.")),
        ("subject", of(&["string"], "The characteristic as <plan>/<ID>, or the datum as <plan>/datum <label>.")),
        ("what", of(&["string"], "tolerance, datum, modifier, rules or other.")),
        ("when", of(&["string", "null"], "The time of the entry, in UTC.")),
        ("wider", of(&["boolean"], "Whether more parts pass than with what a person gave.")),
    ];
    let names = members.iter().map(|(k, _)| text(k)).collect();
    let item = obj(vec![
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj(members)),
        ("required", CValue::Arr(names)),
        ("type", text("object")),
    ]);
    obj(vec![
        ("description", text("The last change of each field. Changes that no person has confirmed come first, a wider tolerance before all others.")),
        ("items", item),
        ("type", text("array")),
    ])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn char(body: &str) -> Characteristic {
        let mut v = fid_canon::parse(body.as_bytes()).unwrap();
        if let CValue::Obj(o) = &mut v {
            o.insert("id".to_owned(), text("c1"));
        }
        Characteristic::from_value(&v).unwrap()
    }

    fn bore(max: &str) -> Characteristic {
        char(&format!(
            r#"{{"definition":{{}},"dimension":{{"limits":{{"linear":{{"as_limits":false,"max":{{"text":"{max}","unit":"mm"}},"min":{{"text":"0","unit":"mm"}}}}}}}},"kind":{{"qif":"Diameter"}},"nominal":{{"target":{{"length":{{"text":"10","unit":"mm"}}}}}}}}"#
        ))
    }

    #[test]
    fn a_limit_is_one_value_with_its_unit() {
        let (old, new) = (bore("0.030"), bore("0.050"));
        let [d] = differences(Some(&old.to_value()), &new.to_value()).try_into().unwrap();
        assert_eq!(d.field, "dimension.limits.linear.max");
        assert_eq!((d.what, d.old.as_deref(), d.new.as_deref()), ("tolerance", Some("0.030 mm"), Some("0.050 mm")));
        assert!(differences(Some(&old.to_value()), &old.to_value()).is_empty());
        assert!(is_wider(&old, &new) && !is_wider(&new, &old) && !is_wider(&old, &old));
        // The same number written in another way is an edit and not a wider tolerance.
        assert!(!is_wider(&old, &bore("0.03")));
    }

    #[test]
    fn a_material_condition_makes_a_tolerance_wider() {
        let position = |material: &str| {
            char(&format!(
                r#"{{"definition":{{}},"fcf":{{"segments":[{{"material":"{material}","tolerance":{{"text":"0.08","unit":"mm"}},"zone_shape":{{"diametrical":{{}}}}}}],"symbol":"Position"}},"kind":{{"qif":"Position"}}}}"#
            ))
        };
        assert!(is_wider(&position("NONE"), &position("MAXIMUM")));
        assert!(!is_wider(&position("MAXIMUM"), &position("NONE")));
        assert!(!is_wider(&position("MAXIMUM"), &position("MAXIMUM")));
    }

    #[test]
    fn the_change_of_a_program_is_not_confirmed() {
        assert_eq!(note(Principal::Script, false, false, false), "changed by a program, not confirmed by a person");
        assert!(note(Principal::Agent, false, false, true).starts_with("the tolerance is wider"));
        assert_eq!(note(Principal::Human, true, false, false), "created by a person");
        assert!(note(Principal::Script, false, true, false).ends_with("back to what a person gave"));
    }
}
