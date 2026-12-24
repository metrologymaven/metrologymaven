//! The elements with a value in the stage of a program run (decision D-120), for
//! `program.show_results@1` and for a report that the run writes itself (D-125).

use crate::run_stage::OwnRun;
use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, Event, StateView};
use fid_canon::CValue;
use fid_program::binding_to_value;
use fid_program::interp::links::identities;
use fid_project::{Element, Tree, Uuid};
use fid_run::play::results::{Made, Origin};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The elements of `run` in its stage at the state `view`, whose element tree is `tree`.
pub(crate) fn elements(tree: &Tree, view: &dyn StateView, run: &OwnRun) -> Result<Vec<Made>, BusError> {
    let stage = &run.stage;
    let mut given = BTreeSet::new();
    identities(&binding_to_value(run.record.binding()), &mut given);
    // The values that something has outside the run.
    let outside: BTreeSet<Digest> = tree
        .elements()
        .flat_map(|e| e.slots().iter().filter(|(s, _)| *s != stage).filter_map(|(_, slot)| slot.digest))
        .collect();
    // Two equal values do not say where they come from. The run does, unless an older build carried it out.
    let from_input: BTreeSet<&str> = run
        .record
        .from_inputs()
        .unwrap_or_default()
        .iter()
        .filter(|row| gives_values(&row.parameter))
        .map(|row| row.element.as_str())
        .collect();
    // Which elements each one is made from.
    let mut inputs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut with_number: BTreeSet<String> = BTreeSet::new();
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
            if has_number(v.body) {
                with_number.insert(e.id().to_string());
            }
        }
        let shown = [fid_fit_cmd::FEATURE_VALUE_KIND, fid_construct_cmd::relate::RELATION_VALUE_KIND];
        let value = found.filter(|v| shown.contains(&v.kind)).map(|v| without_residuals(v.body));
        Some(Made {
            element: e.id().to_string(),
            name: e.name().as_untrusted_str().to_owned(),
            kind: e.type_id().to_owned(),
            origin,
            same_outside: slot.digest.is_some_and(|d| outside.contains(&d))
                && !from_input.contains(e.id().to_string().as_str()),
            number_given: false,
            current: slot.digest.is_some() && slot.state.as_str() == "current",
            value,
        })
    };
    let mut elements: Vec<Made> = tree.elements().filter_map(made).collect();
    // Scans are not in the tree: what a step calculated follows from its scans, and one that is older than
    // the run is of another part, unless the caller named it.
    let (calculated, older) = scans(view.project_events(), run.before);
    inputs.extend(calculated);
    let mut known: BTreeSet<String> = elements
        .iter()
        .filter(|e| e.origin == Origin::Program || (e.origin == Origin::Run && e.same_outside))
        .map(|e| e.element.clone())
        .collect();
    known.extend(older.difference(&given).cloned());
    // Nothing measured is in what follows from written values, with or without a number given on the way.
    let unmeasured = follow(&inputs, known.iter().cloned().chain(only_numbers(&inputs, &with_number)).collect());
    inputs.retain(|element, _| !with_number.contains(element));
    let written = follow(&inputs, known);
    for e in elements.iter_mut().filter(|e| e.origin == Origin::Run) {
        e.same_outside |= written.contains(&e.element);
        e.number_given = !e.same_outside && unmeasured.contains(&e.element);
    }
    Ok(elements)
}

/// Whether an input for this argument of a command makes the element one of this part. What it is called and what it
/// should be do not.
fn gives_values(parameter: &str) -> bool {
    !["name", "label", "nominal", "upper_deviation", "lower_deviation", "tolerance", "unit"].contains(&parameter)
}

/// The scans that the events after the first `before` ones made, each with those it was made from, and the
/// scans that the events before made.
fn scans(
    events: &[(fid_canon::Digest, Arc<Event>)],
    before: usize,
) -> (BTreeMap<String, Vec<String>>, BTreeSet<String>) {
    let text = |ids: Vec<Uuid>| ids.iter().map(Uuid::to_string).collect::<Vec<_>>();
    let made = |e: &Arc<Event>| text(crate::scan::outputs(e.body()));
    let older = events.iter().take(before).flat_map(|(_, e)| made(e)).collect();
    let mut own = BTreeMap::new();
    for (_, e) in events.iter().skip(before) {
        let (of, made) = (text(crate::scan::worked_on(e.body())), made(e));
        // A step that makes one scan of each gives them in the order of its scans.
        let each = of.len() == made.len();
        let from = |i: usize| if each { of.get(i).into_iter().cloned().collect() } else { of.clone() };
        own.extend(made.into_iter().enumerate().map(|(i, id)| (id, from(i))));
    }
    (own, older)
}

/// The elements made from nothing but numbers, such as a point given by its coordinates.
fn only_numbers<'a>(
    inputs: &'a BTreeMap<String, Vec<String>>,
    with_number: &'a BTreeSet<String>,
) -> impl Iterator<Item = String> + 'a {
    with_number.iter().filter(|e| inputs.get(*e).is_some_and(Vec::is_empty)).cloned()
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

fn member<'v>(v: &'v CValue, key: &str) -> Option<&'v CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

/// Whether a construction got a number of its own, such as the distance of an offset. A choice among
/// solutions, such as `acute`, is no number.
fn has_number(value: &CValue) -> bool {
    let numbers = member(value, "params").and_then(|p| member(p, "values"));
    matches!(numbers, Some(CValue::Obj(o)) if o.values().any(|v| !matches!(v, CValue::Str(_) | CValue::Bool(_) | CValue::Null)))
}

/// The elements that a feature was fitted to or constructed from.
fn inputs_of(value: &CValue) -> Vec<String> {
    let one = |v: &CValue| match member(v, "element") {
        Some(CValue::Str(id)) => Some(id.clone()),
        _ => None,
    };
    let many = match member(value, "inputs") {
        Some(CValue::Arr(list)) => list.iter().filter_map(one).collect(),
        _ => Vec::new(),
    };
    // A point set that was selected from another one names it beside its points.
    let of = member(value, fid_geo_cmd::given::SELECTION).unwrap_or(value);
    member(of, "input").and_then(one).into_iter().chain(many).collect()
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

    /// What a step calculated from typed points or from an older scan is written too, and so is a feature
    /// fitted to it. No fit takes such a scan in this version; the first that does must not show it as measured.
    #[test]
    fn a_feature_of_an_unmeasured_scan_is_written() {
        let id = |n: u128| Uuid::from_u128(n).to_string();
        let event = |params: &str, made: &[u128]| {
            let made: Vec<String> = made.iter().map(|n| format!(r#"{{"element":"{}"}}"#, id(*n))).collect();
            let body = format!(
                r#"{{"domain":"{}","params":{params},"project_outputs":[{}]}}"#,
                crate::scan::DOMAIN,
                made.join(",")
            );
            let body = fid_canon::parse(body.as_bytes()).unwrap();
            let kind = fid_bus::handler::EventType::new("ProjectOperation").unwrap();
            (fid_canon::Digest([0; 32]), Arc::new(Event::new(kind, body)))
        };
        let events = [
            event("{}", &[1]),
            event(&format!(r#"{{"cloud":"{}"}}"#, id(1)), &[2]),
            event("{}", &[3]),
            event(&format!(r#"{{"scans":["{}","{}"]}}"#, id(3), id(2)), &[4, 5]),
        ];
        let (mut inputs, older) = scans(&events, 1);
        for (feature, scan) in [(12, 2), (14, 4), (15, 5)] {
            inputs.insert(id(feature), vec![id(scan)]);
        }
        let written = follow(&inputs, older);
        assert_eq!(written, [1, 2, 5, 12, 15].map(id).into_iter().collect());
    }

    /// What follows from written values alone is written too, over a chain in any order, and one input of
    /// this part is enough for the other answer. A choice among solutions is no number.
    #[test]
    fn what_is_made_from_written_values_is_written() {
        let names = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let inputs = [("a", "b"), ("b", "c d c"), ("c", "n"), ("d", "n"), ("m", "n x"), ("x", ""), ("y", "m")];
        let inputs = inputs.into_iter().map(|(e, of)| (e.to_owned(), names(of))).collect();
        let written = follow(&inputs, BTreeSet::from(["n".to_owned()]));
        assert_eq!(written.into_iter().collect::<Vec<_>>(), names("a b c d n"));
        // Two typed points, a line through them, an offset of a fit: only the fit has points of its own.
        let inputs = [("p", ""), ("q", ""), ("line", "p q"), ("fit", ""), ("off", "fit")];
        let inputs = inputs.into_iter().map(|(e, of)| (e.to_owned(), names(of))).collect();
        let numbers = names("off p q").into_iter().collect();
        let found = follow(&inputs, only_numbers(&inputs, &numbers).collect());
        assert_eq!(found.into_iter().collect::<Vec<_>>(), names("line p q"));
        let value = |v: &str| fid_canon::parse(v.as_bytes()).unwrap();
        let of = |v: &str| (inputs_of(&value(v)).join(" "), has_number(&value(v)));
        let two = |values: &str| {
            format!(r#"{{"inputs":[{{"element":"p"}},{{"element":"q"}}],"params":{{"values":{values}}}}}"#)
        };
        assert_eq!(of(&two("{}")), ("p q".to_owned(), false));
        assert_eq!(of(&two(r#"{"allow_intersecting":true,"branch":"acute"}"#)), ("p q".to_owned(), false));
        assert_eq!(of(&two(r#"{"distance":0.01}"#)), ("p q".to_owned(), true));
        assert_eq!(of(r#"{"input":{"element":"p"},"params":{"rounds":3}}"#), ("p".to_owned(), false));
    }
}
