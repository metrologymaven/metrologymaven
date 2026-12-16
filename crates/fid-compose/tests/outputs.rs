//! AC-14 of spec node AUTO.SURF.COMPOSE: the entities that the entries of a real project name as
//! their outputs, and the branch diff that reads them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_compose::ProjectRef;
use fid_project::{stage_list_id, tree_root_id, Uuid};
use fid_store::{OpenMode, Store};
use fid_surface::Outcome;
use std::path::Path;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

/// Sends a call that has to commit. The ID in its result at `field`, and the hash of its entry.
fn made(t: &mut Track, command: &str, field: &str, params: &[(&str, CValue)]) -> (String, String) {
    let envelope = send(t, command, obj(params));
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    (text_at(&envelope.result.unwrap(), &[field]).unwrap(), envelope.journal_entry_hash.unwrap().to_string())
}

/// `(entity, digest)` of the outputs of the newest entry.
fn outputs(dir: &Path) -> Vec<(String, String)> {
    let header = journal_headers(dir).pop().unwrap();
    let CValue::Obj(h) = header else { panic!() };
    let CValue::Obj(command) = &h["command"] else { panic!() };
    let CValue::Arr(list) = &command["outputs"] else { panic!() };
    list.iter().map(|o| (text_at(o, &["entity"]).unwrap(), text_at(o, &["digest"]).unwrap())).collect()
}

fn digest(json: &str) -> String {
    digest_bytes(&to_canonical_bytes(&parse(json.as_bytes()).unwrap()).unwrap()).to_string()
}

fn group(id: &str, name: &str, parent: &str) -> (String, String) {
    (id.to_string(), digest(&format!(r#"{{"id":"{id}","name":"{name}","parent":"{parent}"}}"#)))
}

/// Every entry names what it changed and nothing else, with the digest of the new body, written
/// out here by hand.
#[test]
fn ac14_an_entry_names_what_it_changed() {
    let base = temp_dir("outputs");
    let dir = new_project(&base);
    let namespace = Uuid::parse(Store::open(&dir, OpenMode::Read).unwrap().location().uuid()).unwrap();
    let root = tree_root_id(namespace).unwrap().to_string();
    let list = stage_list_id(namespace).unwrap().to_string();
    let mut t = open(&base, OpenMode::Write);

    let (part, _) = made(&mut t, "project.create_part@1", "part", &[("label", s("P"))]);
    let by = format!(r#"{{"id":"{}","kind":"script"}}"#, os_user().as_str());
    let body = format!(r#"{{"created_by":{by},"id":"{part}","kind":"project.part","label":"P","parent":null}}"#);
    assert_eq!(outputs(&dir), [(part.clone(), digest(&body))]);
    let (a, _) = made(&mut t, "project.create_group@1", "group", &[("name", s("a"))]);
    assert_eq!(outputs(&dir), [group(&a, "a", &root)]);
    let (b, _) = made(&mut t, "project.create_group@1", "group", &[("name", s("b"))]);
    made(&mut t, "project.rename_element@1", "id", &[("id", s(&a)), ("name", s("c"))]);
    assert_eq!(outputs(&dir), [group(&a, "c", &root)]);
    // The name it has already: the state stays as it is.
    made(&mut t, "project.rename_element@1", "id", &[("id", s(&a)), ("name", s("c"))]);
    assert_eq!(outputs(&dir), []);

    made(&mut t, "project.move_element@1", "to", &[("ids", CValue::Arr(vec![s(&b)])), ("to", s(&a))]);
    assert_eq!(outputs(&dir), [group(&b, "b", &a)]);

    // A stage is an entity, and so is the list that says which one is active.
    let (revision, _) = made(&mut t, "project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let (plan, _) = made(&mut t, "project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let of_run = [("plan", s(&plan)), ("revision", s(&revision))];
    let (run, _) = made(&mut t, "project.create_run@1", "run", &of_run);
    let mut stages = Vec::new();
    for label in ["1", "2"] {
        let (stage, _) = made(&mut t, "project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(label))]);
        let named: Vec<String> = outputs(&dir).into_iter().map(|o| o.0).collect();
        assert!(named.len() == 2 && named.contains(&list), "{named:?}");
        let body = format!(
            r#"{{"id":"{stage}","label":"{label}","metadata":{{}},"removed":false,"run":"{run}","serial":null}}"#
        );
        assert!(outputs(&dir).contains(&(stage.clone(), digest(&body))), "{stage}");
        stages.push(stage);
    }
    made(&mut t, "project.set_active_stage@1", "stage", &[("stage", s(&stages[1]))]);
    let body = format!(r#"{{"active_stage":"{1}","adoptable":null,"stages":["{0}","{1}"]}}"#, stages[0], stages[1]);
    assert_eq!(outputs(&dir), [(list, digest(&body))]);

    // Nothing of the project itself changes with a branch.
    let head = made(&mut t, "project.rename_element@1", "id", &[("id", s(&a)), ("name", s("e"))]).1;
    let params = obj(&[("name", s("trial/a")), ("from", s(&head))]);
    assert_eq!(send(&mut t, "journal.create_branch@1", params).outcome, Outcome::Committed);
    assert_eq!(outputs(&dir), []);
}

/// The IDs in `field` of the diff, each with its digest on the target and on the source.
fn rows(diff: &CValue, field: &str) -> Vec<(String, Option<String>, Option<String>)> {
    let CValue::Obj(o) = diff else { panic!() };
    let CValue::Arr(list) = &o[field] else { panic!() };
    let row = |r: &CValue| {
        let id = text_at(r, &["id"]).unwrap();
        (id, text_at(r, &["target_digest"]), text_at(r, &["source_digest"]))
    };
    list.iter().map(row).collect()
}

/// What has changed on `main` since a branch was made from it, in both directions, in this
/// session and in one that only reads.
#[test]
fn ac14_the_diff_of_a_branch_and_main() {
    let base = temp_dir("diff");
    let dir = new_project(&base);
    let namespace = Uuid::parse(Store::open(&dir, OpenMode::Read).unwrap().location().uuid()).unwrap();
    let root = tree_root_id(namespace).unwrap().to_string();
    let mut t = open(&base, OpenMode::Write);
    let (kept, _) = made(&mut t, "project.create_group@1", "group", &[("name", s("kept"))]);
    let (old, head) = made(&mut t, "project.create_group@1", "group", &[("name", s("old"))]);
    let params = obj(&[("name", s("trial/a")), ("from", s(&head))]);
    assert_eq!(send(&mut t, "journal.create_branch@1", params).outcome, Outcome::Committed);

    let diff = |t: &mut Track, source: &str, target: &str| {
        let envelope = send(t, "journal.diff_branch@1", obj(&[("source", s(source)), ("target", s(target))]));
        assert_eq!(envelope.outcome, Outcome::Computed, "{envelope:?}");
        envelope.result.unwrap()
    };
    for field in ["added", "removed", "changed"] {
        assert_eq!(rows(&diff(&mut t, "main", "trial/a"), field), [], "{field}");
    }
    made(&mut t, "project.rename_element@1", "id", &[("id", s(&old)), ("name", s("new"))]);
    let (added, _) = made(&mut t, "project.create_group@1", "group", &[("name", s("more"))]);

    let is = |id: &str, name: &str| Some(group(id, name, &root).1);
    let judge = |t: &mut Track| {
        let ahead = diff(t, "main", "trial/a");
        assert_eq!(rows(&ahead, "added"), [(added.clone(), None, is(&added, "more"))]);
        assert_eq!(rows(&ahead, "changed"), [(old.clone(), is(&old, "old"), is(&old, "new"))]);
        assert_eq!(rows(&ahead, "removed"), []);
        assert!(!format!("{ahead:?}").contains(&kept));
        // What only the target has counts as changed on it, not as removed.
        let mut both = vec![(old.clone(), is(&old, "new"), is(&old, "old")), (added.clone(), is(&added, "more"), None)];
        both.sort();
        let behind = diff(t, "trial/a", "main");
        assert_eq!(rows(&behind, "changed"), both);
        assert_eq!((rows(&behind, "added"), rows(&behind, "removed")), (vec![], vec![]));
    };
    judge(&mut t);
    drop(t);
    for mode in [OpenMode::Write, OpenMode::Read] {
        judge(&mut open(&base, mode));
    }
}
