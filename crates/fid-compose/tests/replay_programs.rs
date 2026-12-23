//! The commands that write and release programs replay from their entries alone (D-076, 9). What they read
//! besides the project is the journal, whose newest entry each one records.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::{parse, CValue};
use fid_compose::observe::AUDITED;
use fid_compose::ProjectRef;
use fid_journal::{Field, Journal, VerifiedEntry};
use fid_store::{OpenMode, Store};
use fid_surface::{Envelope, Outcome};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const POINTS: &str = "[[0,0,0],[0.1,0,0],[0,0.1,0],[0.1,0.1,0.001]]";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

/// `work` (export, holds the project) and `in` (import).
fn both_roots(base: &Path) -> Roots {
    let input = base.join("in");
    std::fs::create_dir_all(&input).unwrap();
    let row = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(&path.to_string_lossy()))])
    };
    Roots::from_value(&CValue::Arr(vec![row("work", "export", base), row("in", "import", &input)])).unwrap()
}

/// A session on the project: a person's when `human`, else a script's.
fn open(base: &Path, human: bool) -> Track {
    let session = if human { confirming_host() } else { plain_host() };
    let mut h = host(session, PortKind::Cli, both_roots(base));
    if human {
        h.confirm_human().unwrap();
    }
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn done(e: Envelope) -> CValue {
    assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{e:?}");
    e.result.unwrap()
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap()
}

/// A point set and the plane through it: the hashes of the two entries.
fn record(t: &mut Track) -> (String, String) {
    let points = parse(POINTS.as_bytes()).unwrap();
    let set = send(t, "geo.create_point_set@1", obj(&[("name", s("top")), ("points", points)]));
    let first = set.journal_entry_hash.clone().unwrap();
    let element = text(&done(set), "element");
    let fit = send(t, "fit.ls_plane@1", obj(&[("element", s(&element)), ("name", s("A"))]));
    let last = fit.journal_entry_hash.clone().unwrap();
    done(fit);
    (first, last)
}

fn life(t: &mut Track, verb: &str, id: &str, digest: &str) -> Envelope {
    send(t, &format!("program.{verb}@1"), obj(&[("expected_digest", s(digest)), ("program", s(id))]))
}

fn show(t: &mut Track, id: &str, view: &str) -> CValue {
    done(send(t, "program.show@1", obj(&[("program", s(id)), ("view", s(view))])))
}

fn items(shown: &CValue) -> Vec<CValue> {
    let CValue::Obj(o) = shown else { panic!() };
    let CValue::Arr(items) = &o["items"] else { panic!() };
    items.clone()
}

fn edit(t: &mut Track, verb: &str, id: &str, digest: &str, more: &[(&str, CValue)]) -> Envelope {
    let base = [("expected_digest", s(digest)), ("program", s(id))];
    send(t, &format!("program.edit_{verb}@1"), obj(&[&base[..], more].concat()))
}

fn note(text: &str) -> CValue {
    CValue::Arr(vec![obj(&[("kind", s("comment")), ("text", s(text))])])
}

/// The outcome of each command of the project, by its ID, from a replay of the whole branch.
fn replayed(base: &Path) -> BTreeMap<String, BTreeSet<String>> {
    let report = worker(&base.join("p"), &base.join("fid-replay-0"), &[]).unwrap();
    let CValue::Obj(o) = &report else { panic!() };
    let CValue::Arr(entries) = &o["entries"] else { panic!("{report:?}") };
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for e in entries {
        let why = text_at(e, &["reason"]).map(|r| format!(" ({r})")).unwrap_or_default();
        out.entry(text(e, "command")).or_default().insert(text(e, "outcome") + &why);
    }
    out
}

#[test]
fn a_program_is_written_and_released_again_from_the_entries() {
    let base = temp_dir("replay-programs");
    new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, mut digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let of = |t: &mut Track, id: &str| -> Vec<String> {
        items(&show(t, id, "command")).iter().map(|r| text(r, "step_id")).collect()
    };
    let steps = of(&mut t, &id);
    let some = |ids: &[String]| ("steps", CValue::Arr(ids.iter().map(|i| s(i)).collect()));
    let mut change = |t: &mut Track, verb: &str, more: &[(&str, CValue)]| -> CValue {
        let out = done(edit(t, verb, &id, &digest, more));
        digest = text(&out, "digest");
        out
    };
    change(&mut t, "insert_steps", &[("at", s("main:0")), ("steps", note("## Datum"))]);
    let comment = of(&mut t, &id)[0].clone();
    change(&mut t, "move_steps", &[some(std::slice::from_ref(&comment)), ("to", s("main:end"))]);
    change(&mut t, "delete_steps", &[some(&[comment])]);
    let patch = obj(&[("args", obj(&[("name", obj(&[("literal", s("B"))]))]))]);
    drop(t);
    // Another session, and not a person.
    let mut t = open(&base, false);
    change(&mut t, "update_step", &[("patch", patch), ("step", s(&steps[1]))]);
    drop(t);
    let mut t = open(&base, true);
    let out = change(&mut t, "extract_subroutine", &[("name", s("plane")), some(&steps)]);
    let CValue::Obj(o) = &out else { panic!() };
    let wrapper =
        [("from", "1"), ("kind", "loop"), ("mode", "counted"), ("to", "2"), ("var", "i")].map(|(k, v)| (k, s(v)));
    let wrapper = obj(&[&wrapper[..], &[("max_iterations", CValue::Num(2.0))]].concat());
    let looped = change(&mut t, "wrap_steps", &[("steps", o["new_ids"].clone()), ("wrapper", wrapper)]);
    let CValue::Obj(o) = &looped else { panic!() };
    let CValue::Arr(new) = &o["new_ids"] else { panic!() };
    change(&mut t, "rename_variable", &[("declaration_step", new[0].clone()), ("new", s("round")), ("old", s("i"))]);
    let adopt = [("reviewed_digest", s(&digest)), ("program", s(&id)), some(&steps[1..])];
    done(send(&mut t, "program.adopt_steps@1", obj(&adopt)));

    // A second program, for what lifts a value and for its whole life.
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let step = of(&mut t, &id)[1].clone();
    let lift = [
        ("arg", s("name")),
        ("expected_digest", s(&digest)),
        ("name", s("title")),
        ("program", s(&id)),
        ("step", s(&step)),
    ];
    let digest = text(&done(send(&mut t, "program.lift_value@1", obj(&lift))), "draft_digest");
    let all = [("expected_digest", s(&digest)), ("program", s(&id))];
    let digest = text(&done(send(&mut t, "program.lift_parameters@1", obj(&all))), "draft_digest");
    for verb in ["register", "unregister", "register", "release", "open_draft", "deprecate"] {
        done(life(&mut t, verb, &id, &digest));
    }

    // A recording.
    done(send(&mut t, "program.record_start@1", obj(&[("title", s("T"))])));
    record(&mut t);
    done(send(&mut t, "program.record_pause@1", obj(&[])));
    done(send(&mut t, "program.record_resume@1", obj(&[])));
    done(send(&mut t, "program.record_stop@1", obj(&[])));
    drop(t);

    let found = replayed(&base);
    let run: BTreeSet<&str> = found.keys().map(String::as_str).filter(|c| c.starts_with("program.")).collect();
    let mut wrong = Vec::new();
    for (command, outcomes) in &found {
        if AUDITED.contains(&command.as_str()) && outcomes.iter().ne(["IDENTICAL"]) {
            wrong.push((command, outcomes));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The others are run below, and the batches in `programs.rs`.
    let there = ["program.import_draft@1", "program.resume_batch@1", "program.run_batch@1"];
    let here = |c: &&str| c.starts_with("program.") && !there.contains(c);
    let audited: BTreeSet<&str> = AUDITED.iter().copied().filter(here).collect();
    let missing: Vec<_> = audited.difference(&run).collect();
    assert!(missing.is_empty(), "audited and not run here: {missing:?}");
    std::fs::remove_dir_all(&base).unwrap();
}

fn entries(dir: &Path) -> Vec<VerifiedEntry> {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    let mut out = Vec::new();
    let read = Journal::visit_verified_store(&store, "record", |e| {
        out.push(e);
        Ok::<(), ()>(())
    });
    read.unwrap().unwrap();
    out
}

/// The newest mesh of the project.
fn mesh_of(t: &mut Track, known: &[CValue]) -> CValue {
    let listed = done(send(t, "project.list_elements@1", obj(&[])));
    let CValue::Obj(tree) = &listed else { panic!() };
    let CValue::Arr(all) = &tree["elements"] else { panic!() };
    let mut meshes = all.iter().filter(|e| text(e, "type") == "geo.mesh").map(|e| s(&text(e, "id")));
    meshes.find(|m| !known.contains(m)).unwrap()
}

/// Whether the project has a copy of a file with these bytes.
fn kept(base: &Path, bytes: &str) -> bool {
    let store = Store::open(&base.join("p"), OpenMode::Read).unwrap();
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(bytes.as_bytes()).0);
    let path = store.blobs().path_of(&digest);
    path.exists()
}

fn written(id: &str, name: &str) -> String {
    format!(
        r#"{{"format": "fid-program", "format_version": 1, "program_id": "{id}", "meta": {{"title": "Mine"}},
        "params": [], "variables": [], "subroutines": [], "main": [
          {{"kind": "invoke", "step_id": "0190d000-0000-7000-8000-000000000002", "command": "project.create_group",
            "major": 1, "args": {{"name": {{"literal": "{name}"}}}}}}]}}"#
    )
}

/// What a program is made of can lead through files: what one step wrote is what a later one reads, under
/// another root and through a link, and a shared file is pinned by its digest. All of that is in the entry, so
/// the replay finds the same without any of the files, and no entry holds where they were.
#[test]
fn a_program_with_files_replays_without_them() {
    let base = temp_dir("replay-program-files");
    new_project(&base);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io");
    let input = base.join("in");
    std::fs::create_dir_all(&input).unwrap();
    std::fs::copy(fixtures.join("mesh/tmf/cube_mm.3mf"), input.join("part.3mf")).unwrap();
    std::fs::copy(fixtures.join("res/csv/in/user_map.json"), input.join("map.json")).unwrap();
    std::fs::write(input.join("part.csv"), "characteristic_id;actual;unit\nC01;0,0123;mm\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&input, base.join("linked")).unwrap();
    let between = if cfg!(unix) { "root:work/linked/tmp.3mf" } else { "root:work/in/tmp.3mf" };

    let mut t = open(&base, false);
    done(send(&mut t, "program.record_start@1", obj(&[("title", s("T"))])));
    let first = send(&mut t, "import.mesh_3mf@1", obj(&[("source", s("root:in/part.3mf"))]));
    let from = first.journal_entry_hash.clone().unwrap();
    done(first);
    let mesh = mesh_of(&mut t, &[]);
    done(send(&mut t, "export.mesh_3mf@1", obj(&[("meshes", mesh.clone()), ("target", s(between))])));
    // The same file under the other root.
    done(send(&mut t, "import.mesh_3mf@1", obj(&[("source", s("root:in/tmp.3mf"))])));
    let second = mesh_of(&mut t, &[mesh]);
    let last = obj(&[("meshes", second), ("target", s("root:work/final.3mf"))]);
    done(send(&mut t, "export.mesh_3mf@1", last));
    let values = send(
        &mut t,
        "import.results_csv@1",
        obj(&[
            ("create_missing", CValue::Bool(true)),
            ("map", s("root:in/map.json")),
            ("source", s("root:in/part.csv")),
            ("source_software", s("Caliper")),
        ]),
    );
    let to = values.journal_entry_hash.clone().unwrap();
    done(values);
    let shared = CValue::Arr(vec![s("root:in/map.json")]);
    let ends = [("from", s(&from)), ("to", s(&to)), ("shared", shared.clone())];
    done(send(&mut t, "program.from_journal@1", obj(&ends)));
    done(send(&mut t, "program.record_stop@1", obj(&[("shared", shared)])));
    // Both follow the file from one step to the next, and know the shared one.
    for entry in entries(&base.join("p")).iter().rev().take(2) {
        let events = format!("{:?}", entry.payload().values[&Field::Events]);
        assert!(events.contains("shared_files") && events.contains("recorded_files"), "{events}");
    }

    // A draft from a file, and a newer one. What is refused leaves no copy.
    let id = "0190d000-0000-7000-8000-000000000001";
    let import = |more: &[(&str, CValue)]| obj(&[&[("source", s("root:in/mine.json"))], more].concat());
    let (none, one, two) = ("no program".to_owned(), written(id, "a"), written(id, "b"));
    std::fs::write(input.join("mine.json"), &none).unwrap();
    assert_eq!(send(&mut t, "program.import_draft@1", import(&[])).outcome, Outcome::Failed);
    std::fs::write(input.join("mine.json"), &one).unwrap();
    let digest = text(&done(send(&mut t, "program.import_draft@1", import(&[]))), "draft_digest");
    std::fs::write(input.join("mine.json"), &two).unwrap();
    assert_eq!(send(&mut t, "program.import_draft@1", import(&[])).outcome, Outcome::Failed, "it is stale");
    assert_eq!([&none, &one, &two].map(|b| kept(&base, b)), [false, true, false]);
    done(send(&mut t, "program.import_draft@1", import(&[("expected_digest", s(&digest))])));
    assert!(kept(&base, &two));
    drop(t);

    let folder = base.file_name().unwrap().to_str().unwrap();
    for entry in entries(&base.join("p")) {
        assert!(!format!("{:?}", entry.payload().values).contains(folder), "{entry:?}");
    }
    // Nothing of it is there any more.
    std::fs::remove_dir_all(&input).unwrap();
    #[cfg(unix)]
    std::fs::remove_file(base.join("linked")).unwrap();
    let found = replayed(&base);
    for command in ["program.from_journal@1", "program.record_stop@1", "program.import_draft@1"] {
        assert_eq!(found[command], ["IDENTICAL".to_owned()].into(), "{found:#?}");
    }
    std::fs::remove_dir_all(&base).unwrap();
}

/// Every file of a folder with its size and its time.
fn files(dir: &Path, out: &mut BTreeMap<std::path::PathBuf, (u64, std::time::SystemTime)>) {
    for e in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
        let (path, of) = (e.path(), e.metadata().unwrap());
        if of.is_dir() {
            files(&path, out);
        } else {
            out.insert(path, (of.len(), of.modified().unwrap()));
        }
    }
}

/// `program.check` reads a file and writes nothing: neither in a project that is open for writing, nor for a
/// reader beside its writer, nor in one below a root for reading.
#[test]
fn a_check_of_a_file_leaves_no_copy() {
    let base = temp_dir("replay-check");
    new_project(&base);
    let mut t = open(&base, false);
    record(&mut t);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let id = "0190d000-0000-7000-8000-000000000001";
    let blobs = |of: &str| {
        let mut out = BTreeMap::new();
        files(&base.join(of).join("blobs"), &mut out);
        out
    };
    let check = |t: &mut Track, name: &str| {
        std::fs::write(base.join("in/mine.json"), written(id, name)).unwrap();
        let checked = send(t, "program.check@1", obj(&[("program", s("root:in/mine.json"))]));
        assert_eq!(checked.outcome, Outcome::Computed, "{checked:?}");
    };
    let before = blobs("p");
    check(&mut t, "a");
    assert_eq!(blobs("p"), before);
    let reader = |handle: &str| {
        let mut h = host(plain_host(), PortKind::Cli, both_roots(&base));
        h.open_project(ProjectRef::Handle(handle.to_owned()), OpenMode::Read).unwrap();
        tracker(h.into_transport())
    };
    check(&mut reader("root:work/p"), "b");
    assert_eq!(blobs("p"), before);
    done(send(&mut t, "project.close_project@1", obj(&[])));
    drop(t);
    std::fs::rename(base.join("p"), base.join("in/p")).unwrap();
    let mut all = BTreeMap::new();
    files(&base.join("in/p"), &mut all);
    check(&mut reader("root:in/p"), "c");
    let mut now = BTreeMap::new();
    files(&base.join("in/p"), &mut now);
    assert_eq!(now, all);
    std::fs::remove_dir_all(&base).unwrap();
}
