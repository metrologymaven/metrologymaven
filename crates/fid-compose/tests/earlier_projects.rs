//! Projects that earlier versions wrote stay usable (IO.REG.ENV.IMPORT). Each fixture holds one mesh,
//! imported by the program of the commit in its name: `f450c4d70` kept the mesh in the journal, named
//! it by its number and recorded neither the file nor the settings, `7bbd657d5` recorded the file. An STL of
//! that version has three vertices for each triangle.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::ProjectRef;
use fid_io_mesh::tmf;
use fid_io_reg::env::import::{register_import_events, ImportEnv, ImportEvent, ImportRun};
use fid_io_reg::roots::{RootAccess, RootId, RootSet};
use fid_journal::Field;
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, TreeEvent, ELEMENT_CREATED, ELEMENT_SLOT_SET};
use fid_replay::run::{Span, SpanSource, StoreSpanSource};
use fid_replay::ReplayOutcome;
use fid_store::{OpenMode, Store};
use fid_surface::{Envelope, Outcome};
use fid_types::CommandId;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A project of an earlier version, and what it imported.
struct Earlier {
    project: &'static str,
    namespace: &'static str,
    command: &'static str,
    file: &'static str,
    /// Another file of that format.
    other: &'static str,
    /// The parameters besides the file, and those with another unit.
    first: &'static [(&'static str, &'static str)],
    then: &'static [(&'static str, &'static str)],
}
const EARLIER: [Earlier; 3] = [
    Earlier { project: "import_f450c4d70.fid", namespace: "ccd44ae5-4bb0-42d4-b2a3-f6c741453888", ..CUBE },
    CUBE,
    Earlier {
        project: "import_stl_7bbd657d5.fid",
        namespace: "f3e527f9-b2b5-454b-9d74-d38e60e08cfd",
        command: "import.mesh_stl@1",
        file: "io/mesh/stl/cube_bin.stl",
        other: "io/mesh/stl/cube_ascii.stl",
        first: &[("unit", "mm")],
        then: &[("unit", "in")],
    },
];
const CUBE: Earlier = Earlier {
    project: "import_7bbd657d5.fid",
    namespace: "cf935da6-f748-4603-9d8e-7b7841a3eac0",
    command: tmf::IMPORT,
    file: "io/mesh/tmf/cube_mm.3mf",
    other: "io/mesh/tmf/cube_inch.3mf",
    first: &[],
    then: &[("unit", "in"), ("override_unit", "true")],
};

fn s(t: &str) -> V {
    V::Str(t.into())
}
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}
/// A copy of the project at `work/p`, and the file that it holds in `in`.
fn start(e: &Earlier) -> PathBuf {
    let base = temp_dir(&format!("earlier-{}", e.project));
    copy(&fixtures().join("projects").join(e.project), &base.join("p"));
    fs::create_dir_all(base.join("p/tmp")).unwrap();
    fs::create_dir_all(base.join("in")).unwrap();
    fs::copy(fixtures().join(e.file), base.join("in").join(name(e))).unwrap();
    base
}
fn name(e: &Earlier) -> &'static str {
    e.file.rsplit('/').next().unwrap()
}
fn call(base: &Path, command: &str, params: &[(&str, V)]) -> Envelope {
    let root = |dir: &Path, id, kind| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))]);
    let roots = V::Arr(vec![root(base, "work", "export"), root(&base.join("in"), "in", "import")]);
    let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&roots).unwrap());
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    send(&mut tracker(h.into_transport()), command, obj(params))
}
fn done(base: &Path, command: &str, params: &[(&str, V)], outcome: Outcome) -> V {
    let answer = call(base, command, params);
    assert_eq!(answer.outcome, outcome, "{command}: {answer:?}");
    answer.result.unwrap()
}
fn list<'a>(v: &'a V, key: &str) -> &'a [V] {
    let V::Obj(o) = v else { panic!("{v:?}") };
    let V::Arr(items) = &o[key] else { panic!("{key}: {v:?}") };
    items
}
/// The IDs of the meshes of the project.
fn meshes(base: &Path) -> Vec<String> {
    let found = done(base, "project.list_elements@1", &[], Outcome::Computed);
    let all = list(&found, "elements").iter();
    all.filter(|e| text_at(e, &["type"]).unwrap() == "geo.mesh").map(|e| text_at(e, &["id"]).unwrap()).collect()
}

/// The mesh is there and commands take it. The same file comes in beside it, once, and the answer says why.
#[test]
fn a_mesh_of_an_earlier_version_is_used_and_its_file_imported_again() {
    for e in &EARLIER {
        let (project, base) = (e.project, start(e));
        let there = meshes(&base);
        assert_eq!(there.len(), 1, "{project}");
        let inverted = |id: &str| {
            let V::Obj(mut result) = done(&base, "mesh.invert_normals@1", &[("mesh", s(id))], Outcome::Committed)
            else {
                panic!()
            };
            let Some(V::Arr(outputs)) = result.remove("outputs") else { panic!() };
            let digest = text_at(&outputs[0], &["digest"]).unwrap();
            (digest, result)
        };
        let was = inverted(&there[0]);
        for params in [e.first, e.then] {
            let value = |v: &str| if v == "true" { V::Bool(true) } else { s(v) };
            let mut all = vec![("source", s(&format!("root:in/{}", name(e))))];
            all.extend(params.iter().map(|(key, v)| (*key, value(v))));
            let again = done(&base, e.command, &all, Outcome::Committed);
            let said = format!("{:?}", list(&again, "warnings"));
            for part in ["imported_again", &there[0], "did not record the unit", "second one"] {
                assert!(said.contains(part), "{project}: {part}: {said}");
            }
            // A command gives the same mesh of what this version and what the earlier one imported.
            if params == e.first {
                let V::Str(new) = &list(&again, "elements")[0] else { panic!() };
                assert_eq!(inverted(new), was, "{project}");
            }
            let refused = call(&base, e.command, &all);
            assert_eq!(refused.outcome, Outcome::Failed, "{project}: {refused:?}");
            assert!(refused.error.unwrap().message.contains("already imported"));
        }
        assert_eq!(meshes(&base).len(), 3, "{project}");
        fs::remove_dir_all(base).unwrap();
    }
}

/// The file of an entry, read again, gives the entry, in the form in which that version wrote it. With
/// another mesh in the entry it does not. With another file it cannot be told.
#[test]
fn an_import_of_an_earlier_version_replays() {
    for e in &EARLIER {
        let (project, base) = (e.project, start(e));
        let count = journal_headers(&base.join("p")).len() as u64;
        let store = Store::open(&base.join("p"), OpenMode::Read).unwrap();
        let entries = StoreSpanSource::from_store(&store).entries(&Span::new("main", 1, count).unwrap()).unwrap();
        let found = entries.iter().find_map(|entry| {
            let V::Arr(events) = entry.payload.as_ref()?.values.get(&Field::Events)? else { return None };
            let event = events.iter().find(|event| text_at(event, &["type"]).as_deref() == Some(e.command))?;
            Some((entry.header.principal, event.clone()))
        });
        let (commit, V::Obj(event)) = found.unwrap() else { panic!() };
        let V::Obj(body) = &event["body"] else { panic!() };
        let record = ImportEvent::from_value(&body["record"]).unwrap();
        let V::Arr(tree) = &body["tree"] else { panic!() };
        let kinds = [ELEMENT_CREATED, ELEMENT_SLOT_SET].into_iter().cycle();
        let mut events: Vec<TreeEvent> =
            kinds.zip(tree).map(|(kind, body)| TreeEvent::new(kind, body.clone())).collect();
        events.push(TreeEvent::new(e.command, record.to_value()));

        let mut types = ElementTypeRegistry::new();
        types.register(ElementTypeDef::new("geo.mesh", obj(&[("type", s("object"))]), "mesh").unwrap()).unwrap();
        register_import_events(&mut types, &[&CommandId::parse(e.command).unwrap()]).unwrap();
        let namespace = fid_project::Uuid::parse(e.namespace).unwrap();
        let empty = Tree::new(namespace, Arc::new(types)).unwrap();
        let formats = fid_io_formats::registry().unwrap();
        let mut folders = RootSet::new();
        folders.insert(RootId::new("in").unwrap(), RootAccess::Import, base.join("in"));
        let env = ImportEnv::new(&formats, &folders, record.principal, commit, &empty, namespace);
        let command: Box<dyn ImportRun> = match e.command {
            tmf::IMPORT => Box::new(tmf::import_command().unwrap()),
            _ => Box::new(fid_io_mesh::stl::import_mesh_stl_command().unwrap()),
        };
        assert_eq!(command.replay(&env, &record, &events).unwrap(), ReplayOutcome::Identical, "{project}");

        let mut forged = events.clone();
        let V::Obj(slot) = &mut forged[1].body else { panic!() };
        slot.insert("digest".into(), s(&format!("sha256:{}", "0".repeat(64))));
        assert_eq!(command.replay(&env, &record, &forged).unwrap(), ReplayOutcome::Divergent, "{project}");
        fs::copy(fixtures().join(e.other), base.join("in").join(name(e))).unwrap();
        // Another file says nothing against the entry.
        let refused = command.replay(&env, &record, &events).unwrap_err();
        assert_eq!(refused.code(), "source_not_here", "{project}");
        fs::remove_dir_all(base).unwrap();
    }
}
