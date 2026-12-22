//! `I18N.UNITS.EVERY.RESULT`: every result says what its numbers are.
//!
//! The registry refuses a number without a quantity. So what nobody can read is a place where a result
//! schema says only "an object" or "a list": what is in it is shown as it is, in SI and without a unit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_compose::workspace_defs;
use std::collections::BTreeSet;

/// Places without a description, each with its reason: a command, or a domain with its point, and the path
/// in the result, where an empty one stands for all of them.
const OPEN: &[(&str, &str, &str)] = &[
    // The schemas of these belong to other nodes, which close them.
    ("align.", "", "ALN closes it"),
    ("cloud.", "", "SCAN closes it"),
    ("compare.", "", "SCAN closes it"),
    ("import.score_fidelity", "", "IO closes it: counts of entities"),
    ("mesh.", "", "SCAN closes it"),
    ("migrate.", "", "MIG closes it: forms of another program"),
    ("rdl.", "", "TRUST closes it: test data and their verdicts"),
    ("report.", "", "RPT closes it"),
    ("request.", "", "AGENT closes it: answers without numbers"),
    ("sign.", "", "TRUST closes it: a profile has no quantity"),
    ("stats.", "", "STAT closes it"),
    ("unc.", "", "UNC closes it"),
    // No quantity of the shop floor in them.
    ("accept.", "", "counts and texts of a study"),
    ("doctor.", "", "facts about the computer"),
    ("registry.describe_command", ".definition", "the definition of a command, a document of its own"),
    // What somebody wrote, in the units that they meant.
    ("project.describe_element", ".metadata.value", "what a user wrote"),
    ("project.list_stages", ".stages[].metadata", "what a user wrote"),
    ("geo.describe_selection", ".query", "the query as it was given, with its units"),
    ("view.show_proposal", "", "what an agent wrote, marked as such"),
    ("project.show_value", ".value", "a kind of value that has no branch of its own yet"),
    ("settings.", "", "the value of a setting, which its declaration describes"),
];

fn member<'v>(v: &'v CValue, key: &str) -> Option<&'v CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

fn says(schema: &CValue, ty: &str) -> bool {
    match member(schema, "type") {
        Some(CValue::Str(t)) => t == ty,
        Some(CValue::Arr(all)) => all.contains(&CValue::Str(ty.to_string())),
        _ => false,
    }
}

/// The paths in `root` at which a schema accepts any object, any list or anything.
fn unsaid(root: &CValue) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut open = vec![(root, String::new())];
    let mut seen: BTreeSet<(usize, String)> = BTreeSet::new();
    let mut followed: BTreeSet<(String, String)> = BTreeSet::new();
    while let Some((schema, path)) = open.pop() {
        if !seen.insert((std::ptr::from_ref(schema) as usize, path.clone())) {
            continue;
        }
        if let Some(CValue::Str(at)) = member(schema, "$ref") {
            // A schema that holds itself is walked once in a place, at any depth.
            let short = path.split('.').next_back().unwrap_or_default().to_string();
            if followed.insert((at.clone(), short)) {
                let target = at.trim_start_matches(['#', '/']).split('/').filter(|s| !s.is_empty());
                open.push((target.fold(root, |v, key| member(v, key).unwrap()), path));
            }
            continue;
        }
        let mut described = ["const", "enum", "x-untrusted"].iter().any(|k| member(schema, k).is_some());
        for key in ["anyOf", "oneOf", "allOf"] {
            let Some(CValue::Arr(branches)) = member(schema, key) else { continue };
            // A branch may only say what is required of the object around it.
            for branch in branches.iter().filter(|b| member(b, "required").is_none() || member(b, "type").is_some()) {
                described = true;
                open.push((branch, path.clone()));
            }
        }
        if let Some(CValue::Obj(members)) = member(schema, "properties") {
            described |= !members.is_empty();
            open.extend(members.iter().map(|(k, v)| (v, format!("{path}.{k}"))));
        }
        for (key, step) in [("items", "[]"), ("additionalProperties", ".*"), ("prefixItems", "[]")] {
            match member(schema, key) {
                Some(CValue::Arr(all)) => {
                    described = true;
                    open.extend(all.iter().map(|v| (v, format!("{path}{step}"))));
                }
                Some(one @ CValue::Obj(_)) => {
                    described = true;
                    open.push((one, format!("{path}{step}")));
                }
                // An object that may have no member at all says so.
                Some(CValue::Bool(false)) => described = true,
                _ => {}
            }
        }
        let holds = says(schema, "object") || says(schema, "array") || member(schema, "type").is_none();
        if holds && !described {
            found.insert(path);
        }
    }
    found
}

fn listed(command: &str, path: &str) -> bool {
    OPEN.iter().any(|(who, at, _)| {
        let same = if who.ends_with('.') { command.starts_with(who) } else { command == *who };
        same && (at.is_empty() || at == &path)
    })
}

#[test]
fn ac1_every_result_says_what_is_in_it() {
    let mut missing = vec![];
    for def in workspace_defs().unwrap() {
        for path in unsaid(&def.result_schema) {
            if !listed(&def.id, &path) {
                missing.push(format!("{} {path:?}", def.id));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "say in the result schema what is in these places, with x-quantity on each length, area and \
         angle, or give the reason in OPEN:\n{}",
        missing.join("\n")
    );
    // The domains that are done stand in the list with nothing that could be a length.
    let own = OPEN.iter().filter(|(who, ..)| ["geo.", "construct.", "expr."].iter().any(|d| who.starts_with(d)));
    assert_eq!(own.count(), 1);
    assert!(OPEN.iter().all(|(_, _, why)| !why.is_empty()));
}

/// The walk finds what the test is for, wherever it stands.
#[test]
fn ac1_a_place_without_a_description_is_found() {
    let found = |text: &str| unsaid(&parse(text.as_bytes()).unwrap()).into_iter().collect::<Vec<_>>();
    assert_eq!(found(r#"{"type":"object"}"#), [""]);
    let nested = r##"{"$defs":{"d":{"type":["null","object"]},"t":{"type":"object","properties":{"in":{"$ref":"#/$defs/t"}}}},
        "type":"object","properties":{"a":{"type":"array"},"b":{"type":"array","items":{"type":"object"}},
        "c":{"anyOf":[{"type":"null"},{"type":"object"}]},"d":{"$ref":"#/$defs/d"},"e":{},"t":{"$ref":"#/$defs/t"},
        "n":{"type":"number"},"m":{"type":"object","additionalProperties":{"type":"integer"}},
        "o":{"type":"object","additionalProperties":{"type":"object"}},"u":{"type":"object","x-untrusted":true},
        "z":{"type":"object","additionalProperties":false}}}"##;
    assert_eq!(found(nested), [".a", ".b[]", ".c", ".d", ".e", ".o.*"]);
}
