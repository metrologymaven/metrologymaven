//! Spec node CORE.PRJ.TREE.VALUE on a real project: `project.show_value@1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::path::Path;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

/// Sends a command that commits: the text under `field` of its result.
fn made(t: &mut Track, command: &str, field: &str, params: &[(&str, CValue)]) -> String {
    let envelope = send(t, command, obj(params));
    assert_eq!(envelope.outcome, Outcome::Committed, "{command}: {envelope:?}");
    text_at(&envelope.result.unwrap(), &[field]).unwrap()
}

fn point_set(t: &mut Track, points: &[[f64; 3]]) -> String {
    let rows = points.iter().map(|p| CValue::Arr(p.iter().map(|c| CValue::Num(*c)).collect())).collect();
    made(t, "geo.create_point_set@1", "element", &[("name", s("p")), ("points", CValue::Arr(rows))])
}

fn show(t: &mut Track, id: &str, stage: Option<&str>) -> Envelope {
    let mut params = vec![("id", s(id))];
    params.extend(stage.map(|v| ("stage", s(v))));
    send(t, "project.show_value@1", obj(&params))
}

/// The points in a reply, after a check of the digest (AC-1).
fn points(envelope: &Envelope) -> Vec<[f64; 3]> {
    let Some(CValue::Obj(o)) = &envelope.result else { panic!("{envelope:?}") };
    let digest = digest_bytes(&to_canonical_bytes(&o["value"]).unwrap()).to_string();
    assert_eq!(o["digest"], s(&digest));
    assert_eq!((&o["type"], &o["state"]), (&s("element.point_set"), &s("current")));
    assert_eq!(o.keys().collect::<Vec<_>>(), ["digest", "id", "stage", "state", "type", "value"]);
    let CValue::Obj(value) = &o["value"] else { panic!() };
    let CValue::Arr(rows) = &value["points"] else { panic!() };
    let number = |v: &CValue| if let CValue::Num(x) = v { *x } else { panic!() };
    rows.iter().map(|r| if let CValue::Arr(r) = r { [0, 1, 2].map(|i| number(&r[i])) } else { panic!() }).collect()
}

fn refusal(envelope: &Envelope) -> ErrorCode {
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    envelope.error.clone().unwrap().code
}

/// AC-1, AC-3, AC-5.
#[test]
fn the_points_come_back_as_they_were_given() {
    let base = temp_dir("show-value");
    let dir = new_project(&base);
    let given = [[0.1, 0.0, -1.0 / 3.0], [1e-9, 0.0021, 2.0f64.powi(-60)]];
    let mut t = open(&base, OpenMode::Write);
    let group = made(&mut t, "project.create_group@1", "group", &[("name", s("g"))]);
    let id = point_set(&mut t, &given);
    drop(t);
    for mode in [OpenMode::Write, OpenMode::Read] {
        let mut t = open(&base, mode);
        assert_eq!(points(&show(&mut t, &id, None)), given, "{mode:?}");
        for (id, stage) in
            [(&group, None), (&"0190a0b0-0000-7000-8000-0000000000aa".to_string(), None), (&id, Some(&group))]
        {
            let stage: Option<&String> = stage;
            assert_eq!(refusal(&show(&mut t, id, stage.map(String::as_str))), ErrorCode::NotFound);
        }
    }
    assert_eq!(journal_headers(&dir).len(), 2);
}

/// AC-2.
#[test]
fn each_stage_has_its_own_value() {
    let base = temp_dir("show-stage");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let part = made(&mut t, "project.create_part@1", "part", &[("label", s("P"))]);
    let revision = made(&mut t, "project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = made(&mut t, "project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let run = made(&mut t, "project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    let mut stage =
        |label: &str| made(&mut t, "project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(label))]);
    let (one, two) = (stage("1"), stage("2"));
    let id = point_set(&mut t, &[[1.0, 2.0, 3.0]]);
    let shown = show(&mut t, &id, None);
    assert_eq!(text_at(shown.result.as_ref().unwrap(), &["stage"]), Some(one.clone()));
    let empty = show(&mut t, &id, Some(&two));
    assert_eq!(refusal(&empty), ErrorCode::PreconditionFailed);
    assert!(format!("{empty:?}").contains("no value in stage"), "{empty:?}");
    assert_eq!(send(&mut t, "project.set_active_stage@1", obj(&[("stage", s(&two))])).outcome, Outcome::Committed);
    assert_eq!(refusal(&show(&mut t, &id, None)), ErrorCode::PreconditionFailed);
    let shown = show(&mut t, &id, Some(&one));
    assert_eq!(points(&shown), [[1.0, 2.0, 3.0]]);
    let result = shown.result.unwrap();
    assert_eq!((text_at(&result, &["id"]), text_at(&result, &["stage"])), (Some(id.clone()), Some(one.clone())));
    // The element keeps the slot of a removed stage, but the stage is no longer one of the project.
    assert_eq!(send(&mut t, "project.remove_stage@1", obj(&[("stage", s(&one))])).outcome, Outcome::Committed);
    assert_eq!(refusal(&show(&mut t, &id, Some(&one))), ErrorCode::NotFound);
    assert_eq!(refusal(&show(&mut t, &id, Some(&two))), ErrorCode::PreconditionFailed);
}

/// AC-4: 10,000 points, each number as long as a number in canonical JSON can be.
#[test]
fn the_largest_set_is_shown_whole() {
    let base = temp_dir("show-large");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let long = |x: &f64| to_canonical_bytes(&CValue::Num(*x)).unwrap().len() == 25;
    let mut numbers = (1..).map(|i: u32| -1e-6 * (1.0 + f64::from(i) / 70_000.0)).filter(long);
    let given: Vec<[f64; 3]> = (0..10_000).map(|_| [0; 3].map(|_| numbers.next().unwrap())).collect();
    assert!(given.iter().flatten().all(|x| (-1e-5..=-1e-6).contains(x)));
    let id = point_set(&mut t, &given);
    let shown = show(&mut t, &id, None);
    assert_eq!(points(&shown), given);
    let size = to_canonical_bytes(&shown.result.unwrap()).unwrap().len();
    assert!((800_000..810_000).contains(&size), "{size}");
}

/// The members with a unit in `schema`, as `path quantity`.
fn units(schema: &CValue, path: &str, out: &mut std::collections::BTreeSet<String>) {
    let CValue::Obj(o) = schema else { return };
    if let (Some(CValue::Str(q)), Some(CValue::Str(u))) = (o.get("x-quantity"), o.get("x-unit")) {
        if u != "1" {
            out.insert(format!("{path} {q}"));
        }
    }
    if let Some(CValue::Obj(members)) = o.get("properties") {
        members.iter().for_each(|(k, v)| units(v, &format!("{path}.{k}"), out));
    }
    if let Some(items) = o.get("items") {
        units(items, &format!("{path}[]"), out);
    }
    if let Some(CValue::Arr(branches)) = o.get("anyOf") {
        branches.iter().for_each(|b| units(b, path, out));
    }
}

/// What a command that makes a value says about the units of its members, the schema of the shown value
/// says too. Without that a person would read metres beside millimetres.
#[test]
fn a_shown_value_has_the_units_of_the_command_that_made_it() {
    let results = fid_compose::workspace_tree().unwrap().results;
    let CValue::Obj(show) = &results["project.show_value@1"] else { panic!() };
    let CValue::Obj(show) = &show["properties"] else { panic!() };
    let mut known = Default::default();
    units(&show["value"], "", &mut known);
    let made = results.iter().filter(|(id, _)| id.starts_with("fit.") || id.starts_with("construct."));
    let mut wanted = std::collections::BTreeSet::new();
    made.for_each(|(_, schema)| units(schema, "", &mut wanted));
    assert!(wanted.len() > 20, "{wanted:?}");
    // What a call was given has other names in the value.
    for given in [
        "axis_bound.projected_zone[][] length",
        "constraints.plane.point[] length",
        "constraints.radius length",
        "outline.corner_radius length",
        "outline.width length",
        "thresholds.min_coverage angle",
        "trust_region.boundary_tol length",
    ] {
        wanted.insert(format!(".params.{given}"));
    }
    for (name, quantity) in given_numbers() {
        wanted.insert(format!(".params.values.{name} {quantity}"));
    }
    let missing: Vec<_> = wanted.difference(&known).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

/// The numbers with a unit that the construct commands take by name, besides the thresholds.
fn given_numbers() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for def in fid_construct_cmd::command_defs().unwrap() {
        let CValue::Obj(schema) = &def.params_schema else { panic!() };
        let CValue::Obj(params) = &schema["properties"] else { panic!() };
        for (name, param) in params.iter().filter(|(name, _)| !name.ends_with("_threshold")) {
            let quantity = text_at(param, &["x-quantity"]).filter(|q| q != "dimensionless");
            out.extend(quantity.map(|q| (name.clone(), q)));
        }
    }
    assert!(out.iter().any(|(name, _)| name == "half_angle"), "{out:?}");
    out
}
