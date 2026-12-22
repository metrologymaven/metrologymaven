//! The elements with a value in the stage of a program run (decision D-120), for
//! `program.show_results@1` and for a report that the run writes itself (D-121).

use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, StateView};
use fid_canon::CValue;
use fid_program::binding_to_value;
use fid_program::interp::links::identities;
use fid_project::{Element, Tree, Uuid};
use fid_run::play::results::{Made, Origin};
use fid_run::RunRecord;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The elements of `run` in its `stage` at the state `view`, whose element tree is `tree`.
pub(crate) fn elements(
    tree: &Tree,
    view: &dyn StateView,
    stage: &Uuid,
    run: &RunRecord,
) -> Result<Vec<Made>, BusError> {
    let mut given = BTreeSet::new();
    identities(&binding_to_value(run.binding()), &mut given);
    // The values that something has outside the run.
    let outside: BTreeSet<Digest> = tree
        .elements()
        .flat_map(|e| e.slots().iter().filter(|(s, _)| *s != stage).filter_map(|(_, slot)| slot.digest))
        .collect();
    // Which elements each one is made from.
    let mut inputs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let made = |e: &Element| {
        let slot = e.slots().get(stage)?;
        if matches!(e.type_id(), "results.transcribed_result" | "results.transcription_record") {
            return None;
        }
        // Every element of the project has a slot here; one without a value counts if a step left it so.
        if slot.digest.is_none() && !matches!(slot.state.as_str(), "failed" | "outdated") {
            return None;
        }
        // The stage opens with what the program shares and what the caller named.
        let kept =
            slot.digest.is_some() && e.slots().iter().any(|(s, other)| s != stage && other.digest == slot.digest);
        let origin = match (kept, given.contains(&e.id().to_string())) {
            (true, true) => Origin::Caller,
            (true, false) => Origin::Program,
            (false, _) => Origin::Run,
        };
        let found = slot.digest.and_then(|d| view.entity(&EntityId::new(d.as_str()).ok()?));
        if let Some(v) = &found {
            inputs.insert(e.id().to_string(), inputs_of(v.body));
        }
        let value = found.filter(|v| v.kind == fid_fit_cmd::FEATURE_VALUE_KIND).map(|v| without_residuals(v.body));
        Some(Made {
            element: e.id().to_string(),
            name: e.name().as_untrusted_str().to_owned(),
            kind: e.type_id().to_owned(),
            origin,
            same_outside: slot.digest.is_some_and(|d| outside.contains(&d)),
            current: slot.digest.is_some() && slot.state.as_str() == "current",
            value,
        })
    };
    let mut elements: Vec<Made> = tree.elements().filter_map(made).collect();
    let known = elements
        .iter()
        .filter(|e| e.origin == Origin::Program || (e.origin == Origin::Run && e.same_outside))
        .map(|e| e.element.clone())
        .collect();
    let written = follow(&inputs, known);
    for e in elements.iter_mut().filter(|e| e.origin == Origin::Run) {
        e.same_outside |= written.contains(&e.element);
    }
    Ok(elements)
}

/// `written` and every element that is made from such ones alone: it is no more of this part than they are.
fn follow(inputs: &BTreeMap<String, Vec<String>>, mut written: BTreeSet<String>) -> BTreeSet<String> {
    // Of each element, how many of its inputs are still open, and who is made from it.
    let mut open: BTreeMap<&str, usize> = BTreeMap::new();
    let mut users: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (element, of) in inputs.iter().filter(|(element, of)| !of.is_empty() && !written.contains(*element)) {
        let of: BTreeSet<&str> = of.iter().map(String::as_str).collect();
        open.insert(element, of.len());
        for input in of {
            users.entry(input).or_default().push(element);
        }
    }
    let mut next: Vec<String> = written.iter().cloned().collect();
    while let Some(done) = next.pop() {
        for user in users.get(done.as_str()).into_iter().flatten() {
            let Some(left) = open.get_mut(user) else { continue };
            *left = left.saturating_sub(1);
            if *left == 0 && written.insert((*user).to_owned()) {
                next.push((*user).to_owned());
            }
        }
    }
    written
}

/// The elements that a feature was fitted to or constructed from. None for a construction with numbers
/// of its own, such as the distance of an offset: they may be of this part.
fn inputs_of(value: &CValue) -> Vec<String> {
    let member = |v: &CValue, key: &str| if let CValue::Obj(o) = v { o.get(key).cloned() } else { None };
    let numbers = member(value, "params").and_then(|p| member(&p, "values"));
    if matches!(numbers, Some(CValue::Obj(numbers)) if !numbers.is_empty()) {
        return Vec::new();
    }
    let one = |v: &CValue| match member(v, "element") {
        Some(CValue::Str(id)) => Some(id),
        _ => None,
    };
    let many = match member(value, "inputs") {
        Some(CValue::Arr(list)) => list.iter().filter_map(one).collect(),
        _ => Vec::new(),
    };
    member(value, "input").as_ref().and_then(one).into_iter().chain(many).collect()
}

/// A feature without the residual of each point, of which there can be millions; its statistics stay.
fn without_residuals(value: &CValue) -> CValue {
    let CValue::Obj(o) = value else { return value.clone() };
    CValue::Obj(o.iter().filter(|(k, _)| *k != "residuals").map(|(k, v)| (k.clone(), v.clone())).collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// What follows from written values alone is written too, over a chain in any order, and one input of
    /// this part is enough for the other answer. A number of its own may be of this part.
    #[test]
    fn what_is_made_from_written_values_is_written() {
        let names = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let inputs = [("a", "b"), ("b", "c d c"), ("c", "n"), ("d", "n"), ("m", "n x"), ("x", ""), ("y", "m")];
        let inputs = inputs.into_iter().map(|(e, of)| (e.to_owned(), names(of))).collect();
        let written = follow(&inputs, BTreeSet::from(["n".to_owned()]));
        assert_eq!(written.into_iter().collect::<Vec<_>>(), names("a b c d n"));
        let of = |v: &str| inputs_of(&fid_canon::parse(v.as_bytes()).unwrap());
        assert_eq!(of(r#"{"inputs":[{"element":"p"},{"element":"q"}],"params":{"values":{}}}"#), ["p", "q"]);
        assert_eq!(of(r#"{"input":{"element":"p"},"params":{"rounds":3}}"#), ["p"]);
        assert!(of(r#"{"inputs":[{"element":"p"}],"params":{"values":{"distance":0.01}}}"#).is_empty());
    }
}
