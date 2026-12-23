//! `I18N.UNITS.EVERY.RESULT`: every result says what its numbers are.
//!
//! The registry refuses a number without a quantity. So what nobody can read is a place where a result
//! schema says only "an object" or "a list": what is in it is shown as it is, in SI and without a unit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use fid_canon::{parse, CValue};
use fid_compose::workspace_defs;
use std::collections::BTreeSet;

/// Places without a description, each with its reason: a command, or a domain with its point, and the path
/// in the result, where an empty one stands for all of them.
const OPEN: &[(&str, &str, &str)] = &[
    // The schemas of these belong to other nodes, which close them.
    ("align.", "", "ALN closes it"),
    ("check.", "", "GDT closes it"),
    ("cloud.", "", "SCAN closes it"),
    ("compare.", "", "SCAN closes it"),
    ("export.list_formats", "", "IO closes it: what a format is and which options it has"),
    ("gdt.", "", "GDT closes it"),
    ("import.list_formats", "", "IO closes it: what a format is and which options it has"),
    ("import.score_fidelity", "", "IO closes it: counts of entities"),
    ("mesh.", "", "SCAN closes it"),
    ("migrate.", "", "MIG closes it: forms of another program"),
    ("program.", "", "PROG closes it: steps and findings; no result is a length"),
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
    ("project.show_value", "", "a stored value; show_value.rs compares it with the command that made it"),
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
    let mut open = vec![(root, String::new(), Vec::<&str>::new())];
    let mut seen: BTreeSet<(usize, String)> = BTreeSet::new();
    while let Some((schema, path, inside)) = open.pop() {
        if !seen.insert((std::ptr::from_ref(schema) as usize, path.clone())) {
            continue;
        }
        if let Some(CValue::Str(at)) = member(schema, "$ref") {
            // A schema that holds itself has nothing new in its inner places.
            if !inside.contains(&at.as_str()) {
                let target = at.trim_start_matches(['#', '/']).split('/').filter(|s| !s.is_empty());
                let inside = [&inside[..], &[at.as_str()]].concat();
                open.push((target.fold(root, |v, key| member(v, key).unwrap()), path, inside));
            }
            continue;
        }
        let mut described = ["const", "enum", "x-untrusted"].iter().any(|k| member(schema, k).is_some());
        for key in ["anyOf", "oneOf", "allOf"] {
            let Some(CValue::Arr(branches)) = member(schema, key) else { continue };
            // A branch may only say what is required of the object around it.
            for branch in branches.iter().filter(|b| member(b, "required").is_none() || member(b, "type").is_some()) {
                described = true;
                open.push((branch, path.clone(), inside.clone()));
            }
        }
        if let Some(CValue::Obj(members)) = member(schema, "properties") {
            described |= !members.is_empty();
            // What else is in it, is not said.
            if !members.is_empty() && says(schema, "object") && member(schema, "additionalProperties").is_none() {
                found.insert(format!("{path}.?"));
            }
            open.extend(members.iter().map(|(k, v)| (v, format!("{path}.{k}"), inside.clone())));
        }
        for (key, step) in [("items", "[]"), ("additionalProperties", ".*"), ("prefixItems", "[]")] {
            match member(schema, key) {
                Some(CValue::Arr(all)) => {
                    described = true;
                    open.extend(all.iter().map(|v| (v, format!("{path}{step}"), inside.clone())));
                }
                Some(one @ CValue::Obj(_)) => {
                    described = true;
                    open.push((one, format!("{path}{step}"), inside.clone()));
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
        "z":{"type":"object","additionalProperties":false}},"additionalProperties":false}"##;
    assert_eq!(found(nested), [".a", ".b[]", ".c", ".d", ".e", ".o.*", ".t.?"]);
}

/// AC-3: the results of the constructions are what their schemas say, and nothing else is.
#[test]
fn ac3_the_results_of_constructions_are_closed() {
    use common::{conforms, new_project, obj, plain_host, roots, send, temp_dir, tracker};
    use fid_bus_api::PortKind;
    use fid_compose::{inspection::Inputs, Composition, InProcessHost, ProjectRef};
    use fid_construct::auto_face::PointsView;
    use fid_construct::contract::{ElementGeom, ElementId};
    use fid_store::OpenMode;
    let base = temp_dir("said-set");
    new_project(&base);
    let ids = [1, 2].map(|i| ElementId::from_bytes([i; 16]).unwrap());
    let mut inputs = Inputs::default();
    let points: &'static [f64] = &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for id in ids {
        inputs.geometry.elements.insert(id, ElementGeom::Points(PointsView::new(points, None).unwrap()));
    }
    let composition = Composition::workspace().unwrap().with_inspection(inputs);
    let mut host =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), composition).unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let members = CValue::Arr(ids.iter().map(|id| CValue::Str(id.to_text())).collect());
    let made = send(&mut tracker(host.into_transport()), "construct.make_set@1", obj(&[("inputs", members)]));
    let result = made.result.unwrap_or_else(|| panic!("{:?}", made.error));
    for def in workspace_defs().unwrap() {
        if !matches!(
            def.id.as_str(),
            "construct.make_set" | "construct.create_system_element" | "construct.auto_from_cad"
        ) {
            continue;
        }
        assert!(conforms(&def.result_schema, &result), "{}: {result:?}", def.id);
        let CValue::Obj(mut more) = result.clone() else { panic!() };
        let Some(CValue::Obj(inner)) = more.get_mut("result") else { panic!() };
        inner.insert("radius".to_string(), CValue::Num(0.01));
        assert!(!conforms(&def.result_schema, &CValue::Obj(more)), "{}", def.id);
    }
    std::fs::remove_dir_all(base).unwrap();
}

/// AC-4: the gap in the report on a body is a length for a person. That the command gives such a report,
/// is tested in `fid-geo-cmd` (`geometry_bus.rs`).
#[test]
fn ac4_a_gap_is_read_in_the_unit_of_the_user() {
    let defs = workspace_defs().unwrap();
    let schema = &defs.iter().find(|d| d.id == "geo.validate_body").unwrap().result_schema;
    let report = br##"{"defects":[{"gap_m":0.0254,"kind":"OpenLoop","loop":"#1"}],"tolerance_m":0.0000254,"truncated":0,"unchecked":[]}"##;
    let report = parse(report).unwrap();
    assert!(common::conforms(schema, &report));
    let inches = fid_cli::units::Units { length: fid_num::fmt::Unit::In, ..Default::default() };
    let read = fid_cli::units::readable(&report, Some(schema), inches);
    let want = br##"{"defects":[{"gap":"1 in","kind":"OpenLoop","loop":"#1"}],"tolerance":"0.001 in","truncated":0,"unchecked":[]}"##;
    assert_eq!(read, parse(want).unwrap());
}
