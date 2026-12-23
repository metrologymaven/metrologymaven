//! AUTO.SURF.PROJ REQ-010 against what a call really does: a command that is said to only read leaves every
//! file of a project, and of the folder it is in, as it was. The declared class alone would not show it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{digest_bytes, CValue};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Every file below `dir` with its digest. The shared memory of the database is no file of the project: every
/// reader has its marks in it.
fn files(dir: &Path, out: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else if !path.to_string_lossy().ends_with("-shm") {
            out.insert(path.display().to_string(), digest_bytes(&std::fs::read(&path).unwrap()).to_string());
        }
    }
}

fn snapshot(base: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    files(base, &mut out);
    out
}

/// A call of `schema`: its first example, else no parameters at all.
fn example(schema: &CValue) -> CValue {
    match schema {
        CValue::Obj(o) => match o.get("examples") {
            Some(CValue::Arr(all)) if !all.is_empty() => all[0].clone(),
            _ => obj(&[]),
        },
        _ => obj(&[]),
    }
}

#[test]
fn a_command_that_is_said_to_only_read_changes_no_file() {
    let base = temp_dir("read-only");
    new_project(&base);
    let mut host = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    host.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(host.into_transport());
    for name in ["one", "two"] {
        let made = send(&mut t, "project.create_group@1", obj(&[("name", CValue::Str(name.to_string()))]));
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    }

    let export = fid_registry_build::build_workspace(&fid_registry_build::workspace_catalogue().unwrap()).unwrap();
    let projection = fid_surface::project(&export.bytes).unwrap();
    let defs: BTreeMap<_, _> = fid_registry_build::declarations(&fid_registry_build::SOURCES)
        .unwrap()
        .iter()
        .map(|d| fid_registry::CommandDef::from_value(d.0.clone()).unwrap())
        .map(|d| (format!("{}@{}", d.id, d.major), d))
        .collect();
    // The first call after a change, whichever it is, brings the journal's index of branch heads up to date.
    assert_eq!(send(&mut t, "registry.show_manifest@1", obj(&[])).outcome, Outcome::Computed);
    let mut before = snapshot(&base);
    let (mut answered, mut writes) = (0, BTreeSet::new());
    for command in projection.commands.iter().filter(|c| c.hints.read_only) {
        let id = command.command_id.as_str();
        let answer = send(&mut t, id, example(&defs[id].params_schema));
        answered += usize::from(answer.outcome == Outcome::Computed);
        let after = snapshot(&base);
        if after != before {
            let changed = after.iter().filter(|(file, digest)| before.get(*file) != Some(digest));
            writes.insert((id.to_string(), changed.map(|(file, _)| file.clone()).collect::<Vec<_>>()));
            before = after;
        }
    }
    println!("{answered} read-only commands answered");
    assert!(writes.is_empty(), "said to only read, but wrote: {writes:?}");
    assert!(answered >= 25, "only {answered} commands got as far as an answer");
}
