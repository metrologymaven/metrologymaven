//! `dry_run` among the parameters is the same as the flag: no command writes anything (CORE.BUS.PIPE.STAGE-016).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_canon::CValue::{self, Bool, Obj};
use fid_surface::Outcome;
use lab::*;

/// Every command of the program that can write, with its example if it has one.
fn writing() -> Vec<(String, Vec<(String, CValue)>)> {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_canon::parse(&fid_registry_build::build_workspace(&catalogue).unwrap().bytes).unwrap();
    let writes = |c: &&CValue| !["R0", "R1"].contains(&text_at(c, &["side_effect"]).unwrap().as_str());
    let example = |c: &CValue| match at(c, &["params_schema"]) {
        Obj(schema) => match schema.get("examples") {
            Some(CValue::Arr(all)) => match all.first() {
                Some(Obj(o)) => o.clone().into_iter().collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let id = |c: &CValue| format!("{}@{}", text_at(c, &["id"]).unwrap(), number(c, &["major"]));
    list(&manifest, &["commands"]).iter().filter(writes).map(|c| (id(c), example(c))).collect()
}

#[test]
fn no_command_writes_when_it_is_only_tried() {
    let lab = Lab::new("trials");
    std::fs::write(lab.0.join("in/t.csv"), "Feature;Actual [mm]\nBore;10.01\n").unwrap();
    std::fs::write(lab.0.join("in/t.dfq"), "K0100 1\nK1001 P\nK2001/1 A\nK2142/1 mm\nK0001/1/1 1\n").unwrap();
    let mesh = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/component.3mf");
    std::fs::copy(mesh, lab.0.join("in/t.3mf")).unwrap();
    lab.ok("project.create_part@1", &[("label", s("P"))]);
    let entries = lab.entries();
    let all = writing();
    assert!(all.len() > 200, "{}", all.len());
    let mut session = lab.session();
    for (id, example) in &all {
        let mut params: Vec<(&str, CValue)> = example.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        params.push(("dry_run", Bool(true)));
        let reply = send(&mut session, id, obj(&params));
        assert!(!matches!(reply.outcome, Outcome::Committed), "{id}: {reply:?}");
        assert_eq!(lab.entries(), entries, "{id}");
    }

    drop(session);
    // A table that nobody described is only shown, so it is tried with its reading.
    let table = [("source", s("root:src/t.csv")), ("source_software", s("S")), ("create_missing", Bool(true))];
    let shown = lab.ok("import.results_csv@1", &table);
    let reading = ("reading", at(&shown, &["metadata", "reading", "text"]).clone());

    // Those that succeed say what they would do, like the flag does.
    let source = |name: &str| ("source", s(&format!("root:src/{name}")));
    let more = [("source_software", s("S")), ("create_missing", Bool(true)), ("dry_run", Bool(true))];
    for (id, params) in [
        ("import.results_csv@1", [&[source("t.csv"), reading.clone()][..], &more].concat()),
        ("import.results_aqdef@1", [&[source("t.dfq")][..], &more].concat()),
        ("import.mesh_3mf@1", vec![source("t.3mf"), ("dry_run", Bool(true))]),
        ("project.create_part@1", vec![("label", s("Q")), ("dry_run", Bool(true))]),
        ("report.create_report@1", vec![("title", s("R")), ("dry_run", Bool(true))]),
    ] {
        let reply = lab.call(id, &params);
        assert_eq!(reply.outcome, Outcome::DryRun, "{id}: {reply:?}");
        assert_eq!(list(&reply.result.unwrap(), &["events"]).len(), 1, "{id}");
        assert_eq!(lab.entries(), entries, "{id}");
        let flag = lab.dry(id, &params);
        assert_eq!(flag.outcome, Outcome::DryRun, "{id} with both: {flag:?}");
    }
    let wrong = lab.refused("project.create_part@1", &[("label", s("Q")), ("dry_run", s("yes"))]);
    assert!(wrong.contains("dry_run"), "{wrong}");
    // `false` is no trial.
    lab.ok(
        "import.results_csv@1",
        &[&[source("t.csv"), reading][..], &more[..2], &[("dry_run", Bool(false))]].concat(),
    );
    assert_eq!(lab.entries(), entries + 1);
}
