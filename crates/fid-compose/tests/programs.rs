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

// ------------------------------------------------------------------ AUTO.RUN.EXEC

/// `(branch, command, args)` of every command entry, from the verified journal.
fn entries(dir: &Path) -> Vec<(String, String, CValue)> {
    let store = fid_store::Store::open(dir, OpenMode::Read).unwrap();
    let mut out = Vec::new();
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        if let fid_journal::HeaderBody::Command(c) = &e.header.body {
            let args = e.payload.values[&fid_journal::Field::Args].clone();
            out.push((e.header.branch.clone(), c.id.clone(), args));
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    out
}

fn on(all: &[(String, String, CValue)], branch: &str) -> Vec<String> {
    all.iter().filter(|e| e.0 == branch).map(|e| e.1.clone()).collect()
}

/// A released program that imports a part's results, makes a point set and fits a plane to it: its
/// ID, and the parameter that names the part's results.
fn released(base: &Path) -> String {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let mut t = open(base, true);
    std::fs::copy(fixtures.join("io/res/csv/in/user_map.json"), base.join("in/map.json")).unwrap();
    std::fs::write(base.join("in/part1.csv"), "characteristic_id;actual;unit\nC01;0,0100;mm\n").unwrap();
    std::fs::write(base.join("in/part2.csv"), "characteristic_id;actual;unit\nC01;0,0300;mm\n").unwrap();
    let import = send(
        &mut t,
        "import.results_csv@1",
        obj(&[
            ("create_missing", CValue::Bool(true)),
            ("map", s("root:in/map.json")),
            ("source", s("root:in/part1.csv")),
            ("source_software", s("Caliper")),
        ]),
    );
    let from = import.journal_entry_hash.clone().unwrap();
    done(import);
    let (_, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let id = text(&made, "program_id");
    let lift = obj(&[("expected_digest", s(&text(&made, "draft_digest"))), ("program", s(&id))]);
    let lifted = done(send(&mut t, "program.lift_parameters@1", lift));
    let digest = text(&lifted, "draft_digest");
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
    id
}

fn run(t: &mut Track, id: &str, file: &str) -> Envelope {
    let inputs = obj(&[("input_2", s(&format!("root:in/{file}")))]);
    send(t, "program.run@1", obj(&[("inputs", inputs), ("program", s(id))]))
}

/// The point of it all: a person records and releases on one part, a script runs on the next.
#[test]
fn a_released_program_runs_on_a_second_part() {
    let base = temp_dir("programs-run");
    let dir = new_project(&base);
    let id = released(&base);
    let before = entries(&dir);
    let mut t = open(&base, false);
    let result = done(run(&mut t, &id, "part2.csv"));
    let CValue::Obj(r) = &result else { panic!() };
    assert_eq!((text(&result, "outcome"), &r["steps_run"]), ("succeeded".into(), &CValue::Num(3.0)), "{result:?}");
    let branch = text(&result, "branch");
    assert_eq!(branch, format!("run/{}", text(&result, "run_id")));
    // The session is back on the working branch, whose content the run left alone.
    done(send(&mut t, "project.create_group@1", obj(&[("name", s("after"))])));
    drop(t);

    let all = entries(&dir);
    let steps = ["program.run", "import.results_csv", "geo.create_point_set", "fit.ls_plane", "project.finalise_run"];
    assert_eq!(on(&all, &branch), steps);
    let mut main = on(&before, "main");
    main.extend(["journal.create_branch".to_string(), "project.create_group".to_string()]);
    assert_eq!(on(&all, "main"), main);
    let args = |branch: &str, command: &str| all.iter().find(|e| e.0 == branch && e.1 == command).unwrap().2.clone();
    let source = |b: &str| text(&args(b, "import.results_csv"), "source");
    assert_eq!((source("main"), source(&branch)), ("root:in/part1.csv".into(), "root:in/part2.csv".into()));
    // The plane is fitted to the point set of this run, not to the recorded one.
    let element = |b: &str| text(&args(b, "fit.ls_plane"), "element");
    assert_ne!(element("main"), element(&branch));

    // A second run has its own branch; the project still opens and the program is still released.
    let mut t = open(&base, false);
    // Runs do not see each other: the same part imports again on another branch.
    let again = done(run(&mut t, &id, "part2.csv"));
    assert_eq!(text(&again, "outcome"), "succeeded", "{again:?}");
    assert_ne!(text(&again, "branch"), branch);
    // The recorded part is on the working branch already, and a file is imported once.
    let own = done(run(&mut t, &id, "part1.csv"));
    let why = text_at(&own, &["error", "detail", "detail"]).unwrap();
    assert!(text(&own, "outcome") == "failed" && why.starts_with("id_collision"), "{own:?}");
}

#[test]
fn a_refused_run_journals_nothing_and_a_failed_step_ends_the_run() {
    let base = temp_dir("programs-refused");
    let dir = new_project(&base);
    let id = released(&base);
    let before = entries(&dir).len();
    let mut t = open(&base, false);
    // No such file, no such program parameter, and an unknown program.
    assert!(refused(run(&mut t, &id, "none.csv")).1.starts_with("input_unreadable"));
    let odd = obj(&[("binding", obj(&[("speed", CValue::Num(1.0))])), ("program", s(&id))]);
    assert!(refused(send(&mut t, "program.run@1", odd)).1.starts_with("binding_invalid"));
    let other = obj(&[("program", s("0190d000-0000-7000-8000-000000000009"))]);
    assert!(refused(send(&mut t, "program.run@1", other)).1.starts_with("program_not_found"));
    // Outside a run nobody writes an outcome.
    let outcome = obj(&[("outcome", s("succeeded")), ("run", s("0190d000-0000-7000-8000-000000000009"))]);
    refused(send(&mut t, "project.finalise_run@1", outcome));
    assert_eq!(entries(&dir).len(), before);

    // A file that opens but is no result table: the first step fails and no later one runs.
    std::fs::write(base.join("in/bad.csv"), "nonsense\n").unwrap();
    let result = done(run(&mut t, &id, "bad.csv"));
    assert_eq!(text(&result, "outcome"), "failed", "{result:?}");
    let CValue::Obj(r) = &result else { panic!() };
    assert_eq!(r["steps_run"], CValue::Num(0.0));
    assert!(text_at(&result, &["failed_step", "step_id"]).is_some() && text_at(&result, &["error", "code"]).is_some());
    assert_eq!(on(&entries(&dir), &text(&result, "branch")), ["program.run", "project.finalise_run"]);

    // Deprecated: only a person may override.
    drop(t);
    let mut t = open(&base, true);
    let draft = done(send(&mut t, "program.check@1", obj(&[("program_id", s(&id))])));
    done(life(&mut t, "deprecate", &id, &text(&draft, "program_digest")));
    let inputs = obj(&[("input_2", s("root:in/part2.csv"))]);
    let mut asked =
        vec![("inputs", inputs), ("program", s(&id)), ("program_digest", s(&text(&draft, "program_digest")))];
    let refusal = refused(send(&mut t, "program.run@1", obj(&asked)));
    assert!(refusal.1.starts_with("deprecated"), "{refusal:?}");
    asked.push(("override_deprecated", CValue::Bool(true)));
    assert_eq!(text(&done(send(&mut t, "program.run@1", obj(&asked))), "outcome"), "succeeded");
}

/// A draft runs only as a person's trial, and a session on a project open for reading runs nothing.
#[test]
fn a_draft_runs_only_as_a_persons_trial() {
    let base = temp_dir("programs-trial");
    let dir = new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let ask = |trial| obj(&[("program", s(&id)), ("program_digest", s(&digest)), ("trial", CValue::Bool(trial))]);
    assert!(refused(send(&mut t, "program.run@1", ask(false))).1.starts_with("not_released"));
    let ran = done(send(&mut t, "program.run@1", ask(true)));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    drop(t);
    let mut t = open(&base, false);
    assert!(refused(send(&mut t, "program.run@1", ask(true))).1.starts_with("not_released"));
    drop(t);
    let count = entries(&dir).len();
    let mut h = host(plain_host(), PortKind::Cli, both_roots(&base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Read).unwrap();
    refused(send(&mut tracker(h.into_transport()), "program.run@1", ask(true)));
    assert_eq!(entries(&dir).len(), count);
}

// ------------------------------------------------------------------ AUTO.PROG.EDIT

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

/// The rows' kinds and the kind of who wrote them, if nobody adopted them.
fn rows(t: &mut Track, id: &str) -> Vec<(String, Option<String>)> {
    let tag = |r: &CValue| text_at(r, &["provenance", "kind"]);
    items(&show(t, id, "command")).iter().map(|r| (text(r, "kind"), tag(r))).collect()
}

/// AUTO.PROG.EDIT.OPS AC-1, AC-3, AC-4 (a script's edit), AC-7; AUTO.PROG.EDIT.VIEWS AC-3.
#[test]
fn a_draft_is_edited_shown_and_adopted_and_a_registered_program_is_not_edited() {
    let base = temp_dir("programs-edit");
    let dir = new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, first) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let shown = show(&mut t, &id, "command");
    assert_eq!((text(&shown, "state"), text(&shown, "program_digest")), ("draft".into(), first.clone()));
    let steps: Vec<String> = items(&shown).iter().map(|r| text(r, "step_id")).collect();
    assert_eq!(items(&shown).iter().map(|r| text(r, "at")).collect::<Vec<_>>(), ["main:0", "main:1"]);

    let at = ("at", s("main:0"));
    let new = done(edit(&mut t, "insert_steps", &id, &first, &[at.clone(), ("steps", note("## Datum"))]));
    let second = text(&new, "digest");
    let blocks = items(&show(&mut t, &id, "summary"));
    assert_eq!(text_at(&blocks[0], &["title", "text"]).unwrap(), "Datum");
    assert_eq!(rows(&mut t, &id), [("comment".into(), None), ("invoke".into(), None), ("invoke".into(), None)]);

    // Refusals write nothing.
    let count = entries(&dir).len();
    let stale = edit(&mut t, "delete_steps", &id, &first, &[("steps", CValue::Arr(vec![s(&steps[0])]))]);
    assert!(refused(stale).1.starts_with("stale_program"));
    let nowhere = edit(&mut t, "insert_steps", &id, &second, &[("at", s("main:9")), ("steps", note("x"))]);
    assert!(refused(nowhere).1.starts_with("bad_position"));
    assert_eq!(entries(&dir).len(), count);

    // Undo gives the first draft back, byte for byte.
    done(send(&mut t, "journal.undo@1", obj(&[])));
    assert_eq!(text(&show(&mut t, &id, "command"), "program_digest"), first);
    drop(t);

    // A script's edit needs a person, also where it only moves a step.
    let mut t = open(&base, false);
    let patch = obj(&[("args", obj(&[("name", obj(&[("literal", s("B"))]))]))]);
    let changed = edit(&mut t, "update_step", &id, &first, &[("patch", patch), ("step", s(&steps[1]))]);
    let CValue::Obj(changed) = done(changed) else { panic!() };
    // REQ-006: the draft no longer names the element to fit, and the edit says so.
    assert!(matches!(&changed["diagnostics"], CValue::Arr(d) if !d.is_empty()), "{changed:?}");
    let third = text(&CValue::Obj(changed), "digest");
    let moved = [("steps", CValue::Arr(vec![s(&steps[0])])), ("to", s("main:end"))];
    let fourth = text(&done(edit(&mut t, "move_steps", &id, &third, &moved)), "digest");
    let script = || Some("script".to_string());
    assert_eq!(rows(&mut t, &id), [("invoke".into(), script()), ("invoke".into(), script())]);
    drop(t);
    let mut t = open(&base, true);
    let one = [("reviewed_digest", s(&fourth)), ("program", s(&id)), ("steps", CValue::Arr(vec![s(&steps[1])]))];
    done(send(&mut t, "program.adopt_steps@1", obj(&one)));
    assert_eq!(rows(&mut t, &id), [("invoke".into(), None), ("invoke".into(), script())]);

    done(life(&mut t, "register", &id, &fourth));
    let late = edit(&mut t, "insert_steps", &id, &fourth, &[at, ("steps", note("late"))]);
    assert!(refused(late).1.starts_with("immutable"));
    assert_eq!(text(&show(&mut t, &id, "command"), "state"), "registered");
    let bad = obj(&[("program", s(&id)), ("cursor", s("command-0.500"))]);
    assert!(refused(send(&mut t, "program.show@1", bad)).1.starts_with("bad_cursor"));
    // Reopened, the journal alone gives the same program.
    drop(t);
    let mut t = open(&base, false);
    assert_eq!(text(&show(&mut t, &id, "command"), "program_digest"), fourth);
}

/// AUTO.PROG.EDIT.REFACT: a recording becomes a subroutine in a loop, and runs.
#[test]
fn a_recording_is_restructured_and_still_runs() {
    let base = temp_dir("programs-refactor");
    let dir = new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, first) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let steps: Vec<CValue> = items(&show(&mut t, &id, "command")).iter().map(|r| s(&text(r, "step_id"))).collect();
    let run = ("steps", CValue::Arr(steps));
    let out = done(edit(&mut t, "extract_subroutine", &id, &first, &[("name", s("plane")), run]));
    let CValue::Obj(o) = &out else { panic!() };
    let wrapper = obj(&[
        ("from", s("1")),
        ("kind", s("loop")),
        ("max_iterations", CValue::Num(2.0)),
        ("mode", s("counted")),
        ("to", s("2")),
        ("var", s("i")),
    ]);
    let around = [("steps", o["new_ids"].clone()), ("wrapper", wrapper)];
    let looped = done(edit(&mut t, "wrap_steps", &id, &text(&out, "digest"), &around));
    let CValue::Obj(o) = &looped else { panic!() };
    assert_eq!(o["diagnostics"], CValue::Arr(vec![]));
    let CValue::Arr(new) = &o["new_ids"] else { panic!() };
    let name = [("declaration_step", new[0].clone()), ("new", s("round")), ("old", s("i"))];
    let last = text(&done(edit(&mut t, "rename_variable", &id, &text(&looped, "digest"), &name)), "digest");
    let ask = obj(&[("program", s(&id)), ("program_digest", s(&last)), ("trial", CValue::Bool(true))]);
    let ran = done(send(&mut t, "program.run@1", ask));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let two = ["geo.create_point_set", "fit.ls_plane"];
    let want = [&["program.run"][..], &two, &two, &["project.finalise_run"]].concat();
    assert_eq!(on(&entries(&dir), &text(&ran, "branch")), want);
}

// ------------------------------------------------------------------ AUTO.RUN.BATCH

/// `(state, run ID, earlier runs)` of every entry in a batch's result.
fn batch_rows(v: &CValue) -> Vec<(String, Option<String>, usize)> {
    let CValue::Obj(o) = v else { panic!() };
    let CValue::Arr(runs) = &o["runs"] else { panic!() };
    let one = |r: &CValue| {
        let CValue::Obj(e) = r else { panic!() };
        let CValue::Arr(attempts) = &e["attempts"] else { panic!() };
        (text(r, "state"), text_at(r, &["run_id"]), attempts.len())
    };
    runs.iter().map(one).collect()
}

fn states(v: &CValue) -> Vec<String> {
    batch_rows(v).into_iter().map(|r| r.0).collect()
}

/// A released program and a table of three parts, of which `second` is the second.
fn three_parts(base: &Path, second: &str) -> String {
    let id = released(base);
    std::fs::write(base.join("in/bad.csv"), "nonsense\n").unwrap();
    std::fs::copy(base.join("in/part2.csv"), base.join("in/part3.csv")).unwrap();
    let table = format!("input_2\r\nroot:in/part2.csv\r\nroot:in/{second}\r\nroot:in/part3.csv\r\n");
    std::fs::write(base.join("in/batch.csv"), table).unwrap();
    id
}

fn run_batch(t: &mut Track, id: &str, stop: bool) -> Envelope {
    let stop = ("stop_on_failure", CValue::Bool(stop));
    send(t, "program.run_batch@1", obj(&[("program", s(id)), stop, ("table", s("root:in/batch.csv"))]))
}

/// AC-1 and AC-2: one run per row, in row order, each on its own branch; a failure stays its own.
#[test]
fn a_batch_runs_one_program_over_the_rows_of_a_table() {
    let base = temp_dir("programs-batch");
    let dir = new_project(&base);
    let id = three_parts(&base, "bad.csv");
    let mut t = open(&base, false);
    let result = done(run_batch(&mut t, &id, false));
    let rows = batch_rows(&result);
    assert_eq!(states(&result), ["succeeded", "failed", "succeeded"], "{result:?}");
    let all = entries(&dir);
    for ((state, run, _), part) in rows.iter().zip(["part2.csv", "bad.csv", "part3.csv"]) {
        let branch = format!("run/{}", run.as_ref().unwrap());
        assert_eq!(on(&all, &branch).len(), if state == "failed" { 2 } else { 5 });
        let start = all.iter().find(|e| e.0 == branch).unwrap();
        assert_eq!(text_at(&start.2, &["binding", "input_2"]).unwrap(), format!("root:in/{part}"));
    }
    let CValue::Obj(o) = &result else { panic!() };
    let CValue::Obj(table) = &o["results_table"] else { panic!() };
    let CValue::Arr(lines) = &table["rows"] else { panic!() };
    let line = |i: usize| CValue::Arr(vec![s(rows[i].1.as_ref().unwrap()), s(&(i + 1).to_string()), s(&rows[i].0)]);
    assert_eq!(*lines, [line(0), line(1), line(2)]);
    assert_eq!(table["header"], CValue::Arr(["run_id", "row", "outcome"].map(s).to_vec()));
    // REQ-010: only program.run@1 starts runs; the batch is told by its own entries.
    let main = on(&all, "main");
    let count = |c: &str| main.iter().filter(|x| *x == c).count();
    let own = ["program.run_batch", "project.record_batch_run", "journal.create_branch", "program.run"];
    assert_eq!(own.map(count), [1, 3, 3, 0]);
    let nothing = send(&mut t, "program.resume_batch@1", obj(&[("batch", s(&text(&result, "batch_id")))]));
    assert!(refused(nothing).1.starts_with("batch_complete"));
    assert!(refused(send(&mut t, "program.resume_batch@1", obj(&[]))).1.starts_with("batch_not_found"));
}

/// AC-2 (stop), AC-3 and AC-5: what a stopped or cut-off batch left out runs when it is resumed.
#[test]
fn a_stopped_batch_is_resumed_and_a_deprecated_program_is_not() {
    let base = temp_dir("programs-resume");
    new_project(&base);
    let id = three_parts(&base, "bad.csv");
    let mut t = open(&base, false);
    let first = done(run_batch(&mut t, &id, true));
    assert_eq!(states(&first), ["succeeded", "failed", "not_run"]);
    let batch = text(&first, "batch_id");
    // The process noted a run for the third entry and ended before it started the run.
    let lost = "0190d000-0000-7000-8000-0000000000aa";
    let note = |index: f64, run: &str| obj(&[("batch", s(&batch)), ("index", CValue::Num(index)), ("run", s(run))]);
    done(send(&mut t, "project.record_batch_run@1", note(2.0, lost)));
    // An ended entry takes no run, and no entry takes a run that is there already.
    refused(send(&mut t, "project.record_batch_run@1", note(0.0, lost)));
    refused(send(&mut t, "project.record_batch_run@1", note(2.0, &batch_rows(&first)[0].1.clone().unwrap())));
    drop(t);

    let mut t = open(&base, false);
    let resumed = done(send(&mut t, "program.resume_batch@1", obj(&[])));
    assert_eq!(text(&resumed, "batch_id"), batch);
    let (was, now) = (batch_rows(&first), batch_rows(&resumed));
    assert_eq!(now[..2], was[..2]);
    assert_eq!((now[2].0.as_str(), now[2].2), ("succeeded", 1));
    assert_ne!(now[2].1.as_deref(), Some(lost));

    let again = done(run_batch(&mut t, &id, true));
    assert_eq!(states(&again), ["succeeded", "failed", "not_run"]);
    drop(t);
    let mut t = open(&base, true);
    let digest = text(&show(&mut t, &id, "command"), "program_digest");
    done(life(&mut t, "deprecate", &id, &digest));
    assert!(refused(send(&mut t, "program.resume_batch@1", obj(&[]))).1.starts_with("program_changed"));
}

/// AC-4: one bad row refuses the batch before anything runs.
#[test]
fn a_batch_with_a_bad_row_starts_nothing() {
    let base = temp_dir("programs-badrow");
    let dir = new_project(&base);
    let id = three_parts(&base, "none.csv");
    let before = entries(&dir).len();
    let mut t = open(&base, false);
    let (_, message) = refused(run_batch(&mut t, &id, false));
    assert!(message.starts_with("binding_invalid: row 2: input_unreadable"), "{message}");
    std::fs::write(base.join("in/batch.csv"), "input_2,colour\nroot:in/part2.csv,red\n").unwrap();
    let (_, message) = refused(run_batch(&mut t, &id, false));
    assert!(message.starts_with("binding_invalid: row 0, colour: unknown_column"), "{message}");
    // Listed bindings: the unit of the list is one run's parameters.
    let part = |file: &str| obj(&[("inputs", obj(&[("input_2", s(&format!("root:in/{file}")))]))]);
    let listed = |parts: Vec<CValue>| obj(&[("bindings", CValue::Arr(parts)), ("program", s(&id))]);
    let (_, message) = refused(send(&mut t, "program.run_batch@1", listed(vec![part("part2.csv"), part("gone.csv")])));
    assert!(message.starts_with("binding_invalid: row 2"), "{message}");
    let other = obj(&[("program", s("0190d000-0000-7000-8000-000000000009")), ("table", s("root:in/batch.csv"))]);
    assert!(refused(send(&mut t, "program.run_batch@1", other)).1.starts_with("program_not_found"));
    assert_eq!(entries(&dir).len(), before);
    let ran = done(send(&mut t, "program.run_batch@1", listed(vec![part("part2.csv"), part("part3.csv")])));
    assert_eq!(states(&ran), ["succeeded", "succeeded"]);
}
