//! Command Programs on a real project through the shipped composition: a recorded session becomes
//! a draft, is checked, registered and released, and its journal alone rebuilds that state
//! (AUTO.REC.CONV, AUTO.REC.LIFE, AUTO.REC.ADOPT, AUTO.REC.LIFT.PASS, AUTO.PROG.CHECK).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::{parse, CValue};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::Path;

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

/// `(bus reason, message)` of a refusal.
fn refused(e: Envelope) -> (String, String) {
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    (detail(&e, "bus_reason").unwrap(), e.error.unwrap().message)
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap()
}

const POINTS: &str = "[[0,0,0],[0.1,0,0],[0,0.1,0],[0.1,0.1,0.001]]";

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

/// The commands that made or changed programs, in journal order.
fn program_entries(dir: &Path) -> Vec<String> {
    let id = |h: &CValue| text_at(h, &["command", "id"]).or_else(|| text_at(h, &["command_id"]));
    journal_headers(dir).iter().filter_map(id).filter(|c| c.starts_with("program.")).collect()
}

#[test]
fn a_recorded_session_is_checked_registered_and_released() {
    let base = temp_dir("programs");
    let dir = new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let CValue::Obj(o) = &made else { panic!() };
    assert_eq!((&o["step_count"], &o["skipped"]), (&CValue::Num(2.0), &CValue::Arr(vec![])));

    let checked = done(send(&mut t, "program.check@1", obj(&[("program_id", s(&id))])));
    let CValue::Obj(c) = &checked else { panic!() };
    assert_eq!(c["passed"], CValue::Bool(true), "{checked:?}");
    assert_eq!((text(&checked, "program_digest"), text(&checked, "program_class")), (digest.clone(), "W2".into()));

    // A digest the caller did not mean, and a release before registration.
    let (_, message) = refused(life(&mut t, "register", &id, &from));
    assert!(message.starts_with("conflict"), "{message}");
    assert!(refused(life(&mut t, "release", &id, &digest)).1.starts_with("illegal_transition"));
    let state = |v: CValue| (text(&v, "state"), text(&v, "digest"));
    assert_eq!(state(done(life(&mut t, "register", &id, &digest))), ("registered".into(), digest.clone()));
    // Reopened, so every state comes from the journal.
    drop(t);
    let mut t = open(&base, true);
    assert_eq!(state(done(life(&mut t, "release", &id, &digest))), ("released".into(), digest.clone()));
    assert!(refused(life(&mut t, "unregister", &id, &digest)).1.starts_with("illegal_transition"));
    let again = obj(&[("expected_digest", s(&digest)), ("program", s(&id))]);
    assert!(refused(send(&mut t, "program.lift_parameters@1", again)).1.starts_with("immutable"));
    drop(t);
    let mut t = open(&base, true);
    assert_eq!(state(done(life(&mut t, "open_draft", &id, &digest))).0, "draft");
    assert_eq!(state(done(life(&mut t, "deprecate", &id, &digest))).0, "deprecated");
    drop(t);
    let want = ["from_journal", "register", "release", "open_draft", "deprecate"].map(|v| format!("program.{v}"));
    assert_eq!(program_entries(&dir), want);
}

/// AUTO.REC.ADOPT: what a script recorded is nobody's work until a person adopts it.
#[test]
fn steps_a_script_recorded_need_a_person_before_release() {
    let base = temp_dir("programs-adopt");
    new_project(&base);
    let mut t = open(&base, false);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    // A script writes no lifecycle state on the working branch.
    assert!(refused(life(&mut t, "register", &id, &digest)).1.contains("not_agent_branch"));
    drop(t);
    let mut t = open(&base, true);
    done(life(&mut t, "register", &id, &digest));
    assert!(refused(life(&mut t, "release", &id, &digest)).1.starts_with("unadopted_steps"));
    done(life(&mut t, "unregister", &id, &digest));
    let all = |digest: &str| {
        let review = [("all_unadopted", CValue::Bool(true)), ("program", s(&id)), ("reviewed_digest", s(digest))];
        obj(&review)
    };
    assert!(refused(send(&mut t, "program.adopt_steps@1", all(&from))).1.starts_with("stale_review"));
    let CValue::Obj(adopted) = done(send(&mut t, "program.adopt_steps@1", all(&digest))) else { panic!() };
    assert!(matches!(&adopted["adopted"], CValue::Arr(a) if a.len() == 2));
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
}

#[test]
fn a_program_file_is_a_draft_and_an_undone_registration_is_gone() {
    let base = temp_dir("programs-import");
    new_project(&base);
    let mut t = open(&base, true);
    // Hand-written: not in canonical form, one step that no command answers to.
    let id = "0190d000-0000-7000-8000-000000000001";
    let step = |command: &str| {
        format!(
            r#"{{"format": "fid-program", "format_version": 1, "program_id": "{id}", "meta": {{"title": "Mine"}},
            "params": [], "variables": [], "subroutines": [], "main": [
              {{"kind": "invoke", "step_id": "0190d000-0000-7000-8000-000000000002", "command": "{command}", "major": 1,
                "args": {{"name": {{"literal": "g"}}}}}}]}}"#
        )
    };
    std::fs::write(base.join("in/mine.json"), step("project.create_grup")).unwrap();
    let import = |more: &[(&str, CValue)]| obj(&[&[("source", s("root:in/mine.json"))], more].concat());
    let made = done(send(&mut t, "program.import_draft@1", import(&[])));
    let wrong = text(&made, "draft_digest");
    // The release gate is the checker's.
    done(life(&mut t, "register", id, &wrong));
    let (_, message) = refused(life(&mut t, "release", id, &wrong));
    assert!(message.starts_with("check_failed") && message.contains("unknown_command"), "{message}");
    done(life(&mut t, "unregister", id, &wrong));

    std::fs::write(base.join("in/mine.json"), step("project.create_group")).unwrap();
    assert!(refused(send(&mut t, "program.import_draft@1", import(&[]))).1.starts_with("stale_program"));
    let made = done(send(&mut t, "program.import_draft@1", import(&[("expected_digest", s(&wrong))])));
    let right = text(&made, "draft_digest");
    done(life(&mut t, "register", id, &right));
    // Undo takes the registration back: the draft is open again.
    done(send(&mut t, "journal.undo@1", obj(&[])));
    let lift = obj(&[("expected_digest", s(&right)), ("program", s(id))]);
    done(send(&mut t, "program.lift_parameters@1", lift));
    done(life(&mut t, "register", id, &right));
    done(life(&mut t, "release", id, &right));
}
