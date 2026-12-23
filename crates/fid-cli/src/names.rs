//! Names in place of element IDs (spec node `AUTO.CLI.NAMES`): a person types `--element Top`, and the bus
//! gets the ID. Which parameters mean an element is what the schemas say (`x-ref`), and what the names are
//! is what the open project says at that moment. A name that no element has, or several, is refused with
//! the candidates; nothing is guessed. Values from a JSON document are not touched.

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::CValue;

use crate::args::escaped;
use crate::output::sanitize;
use crate::tree::nearest_match;

/// The command that lists the elements with their names.
pub(crate) const LIST: &str = "project.list_elements@1";
/// The kinds of `x-ref` that stand in the element tree.
const IN_THE_TREE: [&str; 3] = ["element", ANY, "feature"];
/// The kind of `x-ref` that every entity passes (D-123).
const ANY: &str = "entity";
/// Most candidates in a refusal.
const MOST: usize = 10;
/// Longest name in a message, in characters.
const NAME_CHARS: usize = 60;

/// For each command the parameters that mean an entity, with the kind of `x-ref`.
pub type Refs = BTreeMap<String, BTreeMap<String, String>>;

/// The parameters of a parameter schema that mean an entity, alone or in a list.
pub(crate) fn refs_of(schema: &CValue) -> BTreeMap<String, String> {
    let CValue::Obj(schema) = schema else { return BTreeMap::new() };
    let Some(CValue::Obj(properties)) = schema.get("properties") else { return BTreeMap::new() };
    let kind = |p: &CValue| {
        let CValue::Obj(p) = p else { return None };
        let of = |o: &BTreeMap<String, CValue>| match o.get("x-ref") {
            Some(CValue::Str(kind)) => Some(kind.clone()),
            _ => None,
        };
        let ways = match p.get("oneOf") {
            Some(CValue::Arr(ways)) => ways.as_slice(),
            _ => &[],
        };
        of(p)
            .or_else(|| match p.get("items") {
                Some(CValue::Obj(items)) => of(items),
                _ => None,
            })
            .or_else(|| ways.iter().find_map(|way| if let CValue::Obj(way) = way { of(way) } else { None }))
    };
    properties.iter().filter_map(|(name, p)| Some((name.clone(), kind(p)?))).collect()
}

/// One element of the open project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Element {
    id: String,
    name: String,
    kind: String,
}

/// The elements in one answer of [`LIST`], and the token of the next page.
pub(crate) fn elements(result: &CValue) -> Option<(Vec<Element>, Option<String>)> {
    let CValue::Obj(o) = result else { return None };
    let Some(CValue::Arr(rows)) = o.get("elements") else { return None };
    let text = |v: Option<&CValue>| match v {
        Some(CValue::Str(s)) => Some(s.clone()),
        Some(CValue::Obj(o)) => match o.get("text") {
            Some(CValue::Str(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    };
    let one = |row: &CValue| {
        let CValue::Obj(row) = row else { return None };
        Some(Element { id: text(row.get("id"))?, name: text(row.get("name"))?, kind: text(row.get("type"))? })
    };
    Some((rows.iter().map(one).collect::<Option<_>>()?, text(o.get("next"))))
}

/// The parameters of `params` that were `typed` with a name.
fn named<'r>(refs: Option<&'r BTreeMap<String, String>>, typed: &BTreeSet<String>) -> Vec<(&'r str, &'r str)> {
    let all = refs.into_iter().flatten().map(|(p, kind)| (p.as_str(), kind.as_str()));
    all.filter(|(p, kind)| IN_THE_TREE.contains(kind) && typed.contains(*p)).collect()
}

fn is_name(v: &CValue) -> bool {
    matches!(v, CValue::Str(s) if !crate::show::is_id(s))
}

/// Whether the call has a name that has to be looked up.
pub(crate) fn asks(refs: Option<&BTreeMap<String, String>>, typed: &BTreeSet<String>, params: &CValue) -> bool {
    let CValue::Obj(params) = params else { return false };
    named(refs, typed).iter().filter_map(|(p, _)| params.get(*p)).any(|v| match v {
        CValue::Arr(items) => items.iter().any(is_name),
        one => is_name(one),
    })
}

/// Puts the IDs in place of the names. Gives what to say of each, or why the call is refused.
pub(crate) fn resolve(
    refs: Option<&BTreeMap<String, String>>,
    typed: &BTreeSet<String>,
    params: &mut CValue,
    all: &[Element],
) -> Result<Vec<String>, String> {
    let CValue::Obj(params) = params else { return Ok(vec![]) };
    let mut said = Vec::new();
    for (param, wanted) in named(refs, typed) {
        let values: Vec<&mut CValue> = match params.get_mut(param) {
            Some(CValue::Arr(items)) => items.iter_mut().collect(),
            Some(one) => vec![one],
            None => continue,
        };
        for value in values.into_iter().filter(|v| is_name(v)) {
            let CValue::Str(name) = value else { continue };
            let found = find(name, wanted, all).map_err(|why| format!("parameter `{param}`: {why}"))?;
            said.push(format!("{param}: {}", described(found)));
            *name = found.id.clone();
        }
    }
    Ok(said)
}

/// Whether an element of kind `is` can stand where `wanted` is; the rule of the bus.
fn fits(is: &str, wanted: &str) -> bool {
    wanted == ANY || is == wanted || is.strip_prefix(wanted).is_some_and(|rest| rest.starts_with('.'))
}

fn described(e: &Element) -> String {
    // A quotation mark in a name is escaped, so what stands behind the last one is not from outside.
    format!("\"{}\" ({}, {})", escaped(&e.name, NAME_CHARS), sanitize(&e.kind), sanitize(&e.id))
}

fn find<'e>(name: &str, wanted: &str, all: &'e [Element]) -> Result<&'e Element, String> {
    let shown = escaped(name, NAME_CHARS);
    let same: Vec<&Element> = all.iter().filter(|e| e.name == name).collect();
    let fitting: Vec<&Element> = same.iter().copied().filter(|e| fits(&e.kind, wanted)).collect();
    let list = |of: &[&Element]| {
        let more = of.len().saturating_sub(MOST);
        let mut lines: Vec<String> = of.iter().take(MOST).map(|e| described(e)).collect();
        if more > 0 {
            lines.push(format!("and {more} more"));
        }
        lines.join("; ")
    };
    match (fitting.as_slice(), same.as_slice()) {
        ([one], _) => Ok(one),
        ([], []) => {
            let names: Vec<&str> = all
                .iter()
                .filter(|e| fits(&e.kind, wanted))
                .map(|e| e.name.as_str())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let near = names.iter().find(|n| n.to_lowercase() == name.to_lowercase()).map(|n| (*n).to_string());
            let near = near.or_else(|| nearest_match(name, &names));
            let near: Vec<&Element> =
                all.iter().filter(|e| Some(&e.name) == near.as_ref() && fits(&e.kind, wanted)).collect();
            let hint = if near.is_empty() {
                let list = "fid project list-elements shows the elements";
                // A group or a selection has no name here.
                if wanted == ANY {
                    format!("{list}; anything else is given by its ID")
                } else {
                    list.to_string()
                }
            } else {
                format!("did you mean {}?", list(&near))
            };
            Err(format!("no element of the project has the name \"{shown}\"; {hint}"))
        }
        ([], others) => Err(format!(
            "this needs a thing of the kind `{wanted}`, and of the name \"{shown}\" there is only {}",
            list(others)
        )),
        (several, _) => {
            Err(format!("{} elements have the name \"{shown}\"; give the ID of one: {}", several.len(), list(several)))
        }
    }
}
