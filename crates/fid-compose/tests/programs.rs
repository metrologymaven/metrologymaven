//! Command Programs on a real project through the shipped composition: a recorded session becomes
//! a draft, is checked, registered and released, and its journal alone rebuilds that state
//! (AUTO.REC.CONV, AUTO.REC.LIFE, AUTO.REC.ADOPT, AUTO.REC.LIFT.PASS, AUTO.PROG.CHECK).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::{parse, CValue};
use fid_compose::{Composition, InProcessHost, ProjectRef, RunDesk};
use fid_kiosk::host::{End, Kiosk, Screen, Touch};
use fid_kiosk::progpick::{choices, select, serial};
use fid_program::interp::{OperatorInputError, RunEvent};
use fid_run::play::answer::{field_errors, OperatorStep};
use fid_run::play::control::RunControl;
use fid_run::{Live, Progress, RunHost};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::Path;
use std::sync::{Arc, Mutex};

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
    let mut all = vec![row("work", "export", base), row("in", "import", &input)];
    // A disk of its own, in the tests that have one.
    let small = base.join("small");
    if small.is_dir() {
        all.push(row("small", "export", &small));
    }
    Roots::from_value(&CValue::Arr(all)).unwrap()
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

/// An agent works on a branch of its own, so that is where its recordings, drafts and versions are, also
/// when its first command of all makes the branch. A run of it starts from there and leaves main as it was.
#[test]
fn an_agent_records_registers_and_runs_on_branches_of_its_own() {
    let base = temp_dir("programs-agent");
    let dir = new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (released, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    done(life(&mut t, "register", &released, &digest));
    done(life(&mut t, "release", &released, &digest));
    drop(t);
    let on_main = || {
        let main = |h: &&CValue| text_at(h, &["branch"]).as_deref() == Some("main");
        journal_headers(&dir).iter().filter(main).count()
    };
    let before = on_main();

    let agent = || {
        let roots = both_roots(&base);
        let composition = Composition::workspace().unwrap();
        let mut host = InProcessHost::with_agent(plain_host(), "robot", roots, composition).unwrap();
        host.open_project(ProjectRef::Handle("root:work/p".to_owned()), OpenMode::Write).unwrap();
        tracker(host.into_transport())
    };
    // From what main has, as the first command of the session.
    let mut t = agent();
    done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    drop(t);

    let mut t = agent();
    done(send(&mut t, "program.record_start@1", obj(&[("title", s("T"))])));
    record(&mut t);
    let made = done(send(&mut t, "program.record_stop@1", obj(&[])));
    assert_eq!(field(&made, "step_count"), Some(CValue::Num(2.0)), "{made:?}");
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    assert_eq!(text(&done(life(&mut t, "register", &id, &digest)), "state"), "registered");

    // The run starts from the agent's branch and is the agent's own; so is each run of a batch.
    let ran = done(send(&mut t, "program.run@1", obj(&[("program", s(&released))])));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let rows = CValue::Arr(vec![obj(&[]), obj(&[])]);
    let all = done(send(&mut t, "program.run_batch@1", obj(&[("program", s(&released)), ("bindings", rows)])));
    assert_eq!(states(&all), ["succeeded", "succeeded"], "{all:?}");
    // Nobody but the host writes an outcome.
    let forged = obj(&[("outcome", s("failed")), ("run", s(&text(&ran, "run_id")))]);
    let (reason, _) = refused(send(&mut t, "project.finalise_run@1", forged));
    assert_eq!(reason, "unknown_command");
    drop(t);
    let on_run = |h: &&CValue| text_at(h, &["branch"]) == Some(text(&ran, "branch"));
    let headers = journal_headers(&dir);
    let kinds: Vec<_> = headers.iter().filter(on_run).filter_map(|h| text_at(h, &["principal", "kind"])).collect();
    assert_eq!(kinds, ["agent"; 4], "{headers:?}");
    assert_eq!(on_main(), before);
}

/// AUTO.REC.ADOPT: what a script recorded is not released before somebody adopts it, which the script may do.
#[test]
fn steps_a_script_recorded_need_an_adoption_before_release() {
    let base = temp_dir("programs-adopt");
    new_project(&base);
    let mut t = open(&base, false);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    done(life(&mut t, "register", &id, &digest));
    assert!(refused(life(&mut t, "release", &id, &digest)).1.starts_with("unadopted_steps"));
    done(life(&mut t, "unregister", &id, &digest));
    assert_eq!(text_at(&show(&mut t, &id, "command"), &["provenance", "kind"]).as_deref(), Some("script"));
    let all = |digest: &str| {
        let review = [("all_unadopted", CValue::Bool(true)), ("program", s(&id)), ("reviewed_digest", s(digest))];
        obj(&review)
    };
    assert!(refused(send(&mut t, "program.adopt_steps@1", all(&from))).1.starts_with("stale_review"));
    let CValue::Obj(adopted) = done(send(&mut t, "program.adopt_steps@1", all(&digest))) else { panic!() };
    assert!(matches!(&adopted["adopted"], CValue::Arr(a) if a.len() == 3 && a[0] == s(&id)));
    let CValue::Obj(shown) = show(&mut t, &id, "command") else { panic!() };
    assert_eq!(shown["provenance"], CValue::Null);
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
}

// ------------------------------------------------------------------ D-080: which part a run works on

/// An agent may ask for the release of its own program before a person has adopted the steps, because the adoption does
/// not change the request. It may not ask for the release of what nobody has, or with another digest.
#[test]
fn an_agent_asks_for_the_release_of_its_program() {
    let base = temp_dir("programs-ask");
    new_project(&base);
    let agent = |client: &str| {
        let whole = fid_compose::Composition::workspace().unwrap();
        fid_compose::InProcessHost::with_agent(plain_host(), client, both_roots(&base), whole).unwrap()
    };
    let mut h = agent("claude");
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    done(life(&mut t, "register", &id, &digest));
    let nobody = "01900000-0000-7000-8000-000000000001";
    let other = format!("sha256:{}", "ab".repeat(32));
    let mut ask = |id: &str, digest: &str| {
        let release = obj(&[("expected_digest", s(digest)), ("program", s(id))]);
        send(&mut t, FILE_REQUEST, asked("program.release@1", release))
    };
    for (id, digest) in [(nobody, &digest), (id.as_str(), &other)] {
        let refused = ask(id, digest);
        assert_eq!((refused.outcome.clone(), refused.request_id.clone()), (Outcome::Failed, None), "{refused:?}");
    }
    let filed = ask(&id, &digest);
    assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
}

/// Imports `source` and exports every mesh of it to `out.3mf`: the entry hashes.
fn record_meshes(t: &mut Track, source: &str) -> (String, String) {
    let import = send(t, "import.mesh_3mf@1", obj(&[("source", s(&format!("root:in/{source}")))]));
    let first = import.journal_entry_hash.clone().unwrap();
    done(import);
    let found = meshes(t);
    assert!(!found.is_empty());
    let mut last = String::new();
    for (i, mesh) in found.iter().enumerate() {
        let target = s(&format!("root:work/out{i}.3mf"));
        let export = [("meshes", s(mesh)), ("target", target)];
        let export = send(t, "export.mesh_3mf@1", obj(&export));
        last = export.journal_entry_hash.clone().unwrap();
        done(export);
    }
    (first, last)
}

fn uuids(v: &CValue, out: &mut Vec<String>) {
    match v {
        CValue::Str(t) if t.len() == 36 && t.matches('-').count() == 4 => out.push(t.clone()),
        CValue::Arr(xs) => xs.iter().for_each(|x| uuids(x, out)),
        CValue::Obj(o) => o.values().for_each(|x| uuids(x, out)),
        _ => {}
    }
}

/// The IDs of the mesh elements of the project, in order.
fn meshes(t: &mut Track) -> Vec<String> {
    of_type(t, "geo.mesh")
}

fn of_type(t: &mut Track, kind: &str) -> Vec<String> {
    let CValue::Obj(tree) = done(send(t, "project.list_elements@1", obj(&[]))) else { panic!() };
    let CValue::Arr(all) = &tree["elements"] else { panic!() };
    all.iter().filter(|e| text(e, "type") == kind).map(|e| text(e, "id")).collect()
}

/// The review's case: the recording imports a mesh, works on it and exports it. A run on a second
/// part must export the second part, and one on a file with two meshes must say it cannot tell
/// which one is meant.
#[test]
fn a_run_exports_the_part_it_was_given_and_not_the_recorded_one() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf");
    let files = |base: &Path| {
        std::fs::create_dir_all(base.join("in")).unwrap();
        for (from, to) in [("cube_mm", "part1"), ("cube_inch", "part2"), ("two_items_transformed", "two")] {
            std::fs::copy(fixtures.join(format!("{from}.3mf")), base.join(format!("in/{to}.3mf"))).unwrap();
        }
    };
    // What the second part gives when a person does the same by hand.
    let other = temp_dir("programs-mesh-hand");
    new_project(&other);
    files(&other);
    record_meshes(&mut open(&other, true), "part2.3mf");
    let by_hand = std::fs::read(other.join("out0.3mf")).unwrap();

    let base = temp_dir("programs-mesh");
    let dir = new_project(&base);
    files(&base);
    let mut t = open(&base, true);
    let (from, to) = record_meshes(&mut t, "part1.3mf");
    let recorded = std::fs::read(base.join("out0.3mf")).unwrap();
    assert_ne!(recorded, by_hand);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let id = text(&made, "program_id");
    let lift = obj(&[("expected_digest", s(&text(&made, "draft_digest"))), ("program", s(&id))]);
    let digest = text(&done(send(&mut t, "program.lift_parameters@1", lift)), "draft_digest");
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
    drop(t);

    let mut t = open(&base, false);
    let ask = |file: &str| {
        let inputs = obj(&[("input_1", s(&format!("root:in/{file}")))]);
        obj(&[("inputs", inputs), ("program", s(&id))])
    };
    let ran = done(send(&mut t, "program.run@1", ask("part2.3mf")));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    assert_eq!(text(&ran, "program_digest"), digest);
    // Each run writes its own file, and the recorded one stays.
    let written = |ran: &CValue| std::fs::read(base.join(format!("out0-{}.3mf", text(ran, "run_id"))));
    assert!(written(&ran).unwrap() == by_hand, "the second part is exported");
    assert!(std::fs::read(base.join("out0.3mf")).unwrap() == recorded);
    // No step of the run names anything of the recording.
    let all = entries(&dir);
    let args = |branch: &str| {
        let mut found = Vec::new();
        all.iter().filter(|e| e.0 == branch && !e.1.starts_with("program.")).for_each(|e| uuids(&e.2, &mut found));
        found
    };
    let (main, run) = (args("main"), args(&text(&ran, "branch")));
    assert!(!main.is_empty() && !run.is_empty() && !run.iter().any(|id| main.contains(id)), "{main:?} {run:?}");

    // The same file again, on a branch of its own: an import gives it the same IDs there.
    let again = done(send(&mut t, "program.run@1", ask("part2.3mf")));
    assert_eq!(text(&again, "outcome"), "succeeded", "{again:?}");
    assert!(written(&again).unwrap() == by_hand);

    let two = done(send(&mut t, "program.run@1", ask("two.3mf")));
    assert_eq!(text(&two, "outcome"), "failed", "{two:?}");
    assert_eq!(text_at(&two, &["error", "code"]).unwrap(), "element_unresolved");
    assert_eq!(on(&entries(&dir), &text(&two, "branch")), ["program.run", "import.mesh_3mf", "project.finalise_run"]);
    assert!(written(&two).is_err(), "nothing was exported");
}

/// Commands that answer with `outputs`: a sample of a cloud, and a sample of the sample. A recorded
/// cloud is followed into each run, and one that every run shares gives every run the same samples.
#[test]
fn the_outputs_of_a_step_are_followed_into_the_run() {
    let base = temp_dir("programs-outputs");
    let dir = new_project(&base);
    let mut t = open(&base, true);
    let sample = |t: &mut Track, cloud: &str, n: f64| {
        let e = send(t, "cloud.subsample_count@1", obj(&[("cloud", s(cloud)), ("target", CValue::Num(n))]));
        let entry = e.journal_entry_hash.clone().unwrap();
        let CValue::Obj(o) = done(e) else { panic!() };
        let CValue::Arr(outputs) = &o["outputs"] else { panic!() };
        (entry, text(&outputs[0], "element"))
    };
    let grid: Vec<String> = (0..64).map(|n| format!("{} {} 0", n % 8, n / 8)).collect();
    let set = obj(&[("coordinates", s(&grid.join(";"))), ("name", s("grid")), ("unit", s("mm"))]);
    let set = send(&mut t, "geo.create_point_set@1", set);
    let made = set.journal_entry_hash.clone().unwrap();
    let cloud = text(&done(set), "element");
    let (first, half) = sample(&mut t, &cloud, 32.0);
    let (last, _) = sample(&mut t, &half, 16.0);
    let mut clouds = |from: &str, shared: &[&str]| {
        let shared = CValue::Arr(shared.iter().map(|i| s(i)).collect());
        let range = obj(&[("from", s(from)), ("shared", shared), ("to", s(&last))]);
        let made = done(send(&mut t, "program.from_journal@1", range));
        let (id, digest) = (s(&text(&made, "program_id")), s(&text(&made, "draft_digest")));
        let ask = obj(&[("program", id), ("program_digest", digest), ("trial", CValue::Bool(true))]);
        let ran = done(send(&mut t, "program.run@1", ask));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        let all = entries(&dir);
        let own = all.iter().filter(|e| e.0 == text(&ran, "branch") && e.1 == "cloud.subsample_count");
        own.map(|e| text(&e.2, "cloud")).collect::<Vec<_>>()
    };
    let own = clouds(&made, &[]);
    assert!(own.len() == 2 && own[0] != cloud && own[1] != half, "{own:?}");
    assert_eq!(clouds(&first, &[&cloud]), [cloud.clone(), half.clone()]);
}

/// D-099: the program imports a part's results and exports those of the stage in use.
fn exporting(base: &Path, stages: &str) -> (String, String) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let mut t = open(base, true);
    std::fs::copy(fixtures.join("io/res/csv/in/user_map.json"), base.join("in/map.json")).unwrap();
    for (part, value) in [("part1", "0,0123"), ("part2", "0,0345")] {
        let rows = format!("characteristic_id;actual;unit\nC01;{value};mm\n");
        std::fs::write(base.join(format!("in/{part}.csv")), rows).unwrap();
    }
    let mut step = |command: &str, args: &[(&str, CValue)]| {
        let e = send(&mut t, command, obj(args));
        let entry = e.journal_entry_hash.clone().unwrap_or_else(|| panic!("{e:?}"));
        done(e);
        entry
    };
    let from = step(
        "import.results_csv@1",
        &[
            ("create_missing", CValue::Bool(true)),
            ("map", s("root:in/map.json")),
            ("source", s("root:in/part1.csv")),
            ("source_software", s("Caliper")),
        ],
    );
    let to = step("export.results_aqdef@1", &[("stages", s(stages)), ("target", s("root:work/out.dfq"))]);
    // The column map is every part's: it needs no name in a run.
    let range = [("from", s(&from)), ("shared", CValue::Arr(vec![s("root:in/map.json")])), ("to", s(&to))];
    let made = done(send(&mut t, "program.from_journal@1", obj(&range)));
    let id = text(&made, "program_id");
    let lift = obj(&[("expected_digest", s(&text(&made, "draft_digest"))), ("program", s(&id))]);
    let lifted = done(send(&mut t, "program.lift_parameters@1", lift));
    let CValue::Obj(o) = &lifted else { panic!() };
    assert_eq!(text_in(&o["report"], "outputs", "file"), ["root:work/out-{run}.dfq"]);
    (id, text(&lifted, "draft_digest"))
}

/// AUTO.RUN.EXEC.BRANCH AC-6 and AC-7: a second part, the same part again and the recorded part all
/// run, nobody moves a file, and each file holds the results of its own part alone.
#[test]
fn every_run_has_its_own_stage_and_its_own_files() {
    let base = temp_dir("programs-stage");
    let dir = new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let (id, digest) = exporting(&base, "active");
    let mut t = open(&base, true);
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
    drop(t);
    let mut t = open(&base, false);
    let mut stages = std::collections::BTreeSet::new();
    let mut made = std::collections::BTreeSet::new();
    for (part, own, other) in
        [("part2", "0.0345", "0.0123"), ("part2", "0.0345", "0.0123"), ("part1", "0.0123", "0.0345")]
    {
        let inputs = obj(&[("input_1", s(&format!("root:in/{part}.csv")))]);
        let ran = done(send(&mut t, "program.run@1", obj(&[("inputs", inputs), ("program", s(&id))])));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{part}: {ran:?}");
        assert!(stages.insert(text(&ran, "stage")));
        let opened = stage_opened(&dir, &text(&ran, "branch"));
        assert_eq!((text(&opened, "id"), text(&opened, "label")), (text(&ran, "stage"), text(&ran, "branch")));
        for id in made_on(&dir, &text(&ran, "branch")) {
            assert!(made.insert(id), "an entity has the ID of another run's");
        }
        let file = std::fs::read(base.join(format!("out-{}.dfq", text(&ran, "run_id")))).unwrap();
        let file = String::from_utf8_lossy(&file);
        assert!(file.contains(own) && !file.contains(other), "{part}: {file}");
    }
}

/// The body of the event that opened the stage, in the first entry of a run's branch.
fn stage_opened(dir: &Path, branch: &str) -> CValue {
    let store = fid_store::Store::open(dir, OpenMode::Read).unwrap();
    let mut first = None;
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        if e.header().branch == branch && first.is_none() {
            first = Some(e.payload().values[&fid_journal::Field::Events].clone());
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    let Some(CValue::Arr(events)) = first else { panic!("no entry on {branch}") };
    let kinds: Vec<String> = events.iter().map(|e| text(e, "type")).collect();
    assert_eq!(kinds, ["RunStarted", "RunStageOpened"]);
    field(&events[1], "body").unwrap()
}

/// The entities that the imports on a branch made.
fn made_on(dir: &Path, branch: &str) -> Vec<String> {
    let store = fid_store::Store::open(dir, OpenMode::Read).unwrap();
    let mut out = Vec::new();
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        if e.header().branch == branch {
            if let Some(CValue::Arr(events)) = e.payload().values.get(&fid_journal::Field::Events) {
                let record = |v| field(&field(v, "body")?, "record").and_then(|r| field(&r, "entities"));
                events.iter().filter_map(record).for_each(|ids| uuids(&ids, &mut out));
            }
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    assert!(!out.is_empty());
    out
}

/// AC-8: the stage of a failed run stays, with what the run wrote into it. AC-6 without a
/// placeholder: the second run stops, and the first run's file is untouched.
#[test]
fn a_failed_run_keeps_its_stage() {
    let base = temp_dir("programs-stage-failed");
    let dir = new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let (id, digest) = exporting(&base, "active");
    let mut t = open(&base, true);
    let step = text(&items(&show(&mut t, &id, "command"))[1], "step_id");
    let target = |file: &str| {
        let args = [("stages", obj(&[("literal", s("active"))])), ("target", obj(&[("literal", s(file))]))];
        let patch = obj(&[("args", obj(&args))]);
        [("patch", patch), ("step", s(&step))]
    };
    let fixed = done(edit(&mut t, "update_step", &id, &digest, &target("root:work/out.dfq")));
    assert_eq!(text_in(&fixed, "diagnostics", "code"), ["fixed_output"]);
    let before = std::fs::read(base.join("out.dfq")).unwrap();
    let ask = |more: &[(&str, CValue)]| {
        let own = [("program", s(&id)), ("trial", CValue::Bool(true)), RECORDED];
        obj(&[&own[..], more].concat())
    };
    // Known before the first step, so nothing is journaled.
    let count = entries(&dir).len();
    let (_, why) = refused(send(&mut t, "program.run@1", ask(&[])));
    assert!(why.starts_with("output_unusable") && why.contains("out.dfq"), "{why}");
    assert_eq!(entries(&dir).len(), count);
    // What the caller binds shows only at the step: the import before it stays.
    let fixed = done(edit(&mut t, "update_step", &id, &text(&fixed, "digest"), &target("root:work/x-{run}.dfq")));
    let value = [
        ("arg", s("stages")),
        ("expected_digest", s(&text(&fixed, "digest"))),
        ("name", s("st")),
        ("program", s(&id)),
        ("step", s(&step)),
    ];
    let bound = text(&go(&mut t, "program.lift_value@1", &value).1, "draft_digest");
    let ran = done(send(&mut t, "program.run@1", ask(&[("binding", obj(&[("st", s("x..y"))]))])));
    assert_eq!(failure(&ran), "not_stage_bound");
    let fixed = obj(&[("digest", s(&bound))]);
    assert_eq!(std::fs::read(base.join("out.dfq")).unwrap(), before);
    let kept = ["program.run", "import.results_csv", "project.finalise_run"];
    assert_eq!(on(&entries(&dir), &text(&ran, "branch")), kept);
    assert_eq!(text(&stage_opened(&dir, &text(&ran, "branch")), "id"), text(&ran, "stage"));
    made_on(&dir, &text(&ran, "branch"));

    // The serial of the part in the name: asked for before anything runs, and then used.
    let named = done(edit(&mut t, "update_step", &id, &text(&fixed, "digest"), &target("root:work/{serial}.dfq")));
    assert_eq!(text_in(&named, "diagnostics", "code"), Vec::<String>::new());
    let count = entries(&dir).len();
    assert!(refused(send(&mut t, "program.run@1", ask(&[]))).1.starts_with("serial_missing"));
    assert_eq!(send(&mut t, "program.run@1", ask(&[("serial", s("../x"))])).outcome, Outcome::Failed);
    assert_eq!(entries(&dir).len(), count);
    let ran = done(send(&mut t, "program.run@1", ask(&[("serial", s("SN-7"))])));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    assert!(base.join("SN-7.dfq").exists());
}

/// Decision D-099, 6 to 8: the stage of the recording becomes the run's; another must be shared.
#[test]
fn a_named_stage_is_the_runs_own_or_shared() {
    let base = temp_dir("programs-stage-named");
    new_project(&base);
    let mut t = open(&base, true);
    done(send(&mut t, "project.create_group@1", obj(&[("name", s("G"))])));
    record(&mut t);
    let CValue::Obj(all) = done(send(&mut t, "project.list_elements@1", obj(&[]))) else { panic!() };
    let CValue::Arr(all) = &all["elements"] else { panic!() };
    let stage = text(&all[0], "stage");
    drop(t);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let (id, digest) = exporting(&base, &stage);
    let mut t = open(&base, true);
    let ask = |digest: &str| {
        obj(&[("program", s(&id)), ("program_digest", s(digest)), ("trial", CValue::Bool(true)), RECORDED])
    };
    let ran = done(send(&mut t, "program.run@1", ask(&digest)));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let file = std::fs::read(base.join(format!("out-{}.dfq", text(&ran, "run_id")))).unwrap();
    assert!(String::from_utf8_lossy(&file).matches("0.0123").count() >= 1);

    // An import into another stage, and one that does not keep to a stage at all.
    let import = text(&items(&show(&mut t, &id, "command"))[0], "step_id");
    let other = "0190cccc-0000-7000-8000-000000000001";
    let patch = obj(&[("args", obj(&[("stage", obj(&[("literal", s(other))]))]))]);
    let away = done(edit(&mut t, "update_step", &id, &digest, &[("patch", patch), ("step", s(&import))]));
    let codes = text_in(&away, "diagnostics", "code");
    assert!(codes.contains(&"stage_read_only".into()) && codes.contains(&"foreign_element".into()), "{codes:?}");
    done(send(&mut t, "journal.undo@1", obj(&[])));
    let step = obj(&[
        ("args", obj(&[("label", obj(&[("literal", s("x"))])), ("run", obj(&[("literal", s(other))]))])),
        ("command", s("project.add_stage")),
        ("kind", s("invoke")),
        ("major", CValue::Num(1.0)),
    ]);
    let staged =
        done(edit(&mut t, "insert_steps", &id, &digest, &[("at", s("main:0")), ("steps", CValue::Arr(vec![step]))]));
    assert!(text_in(&staged, "diagnostics", "code").contains(&"not_stage_bound".into()), "{staged:?}");
}

/// Sends a command: its entry and its result.
fn go(t: &mut Track, command: &str, args: &[(&str, CValue)]) -> (String, CValue) {
    let e = send(t, command, obj(args));
    (e.journal_entry_hash.clone().unwrap_or_default(), done(e))
}

/// The program of the entries `from` to `to`: its ID and its digest.
fn program_of(t: &mut Track, from: &str, to: &str, more: &[(&str, CValue)]) -> (String, String) {
    let made = go(t, "program.from_journal@1", &[&[("from", s(from)), ("to", s(to))][..], more].concat()).1;
    (text(&made, "program_id"), text(&made, "draft_digest"))
}

fn lifted(t: &mut Track, id: &str, digest: &str) -> String {
    let args = [("expected_digest", s(digest)), ("program", s(id))];
    text(&go(t, "program.lift_parameters@1", &args).1, "draft_digest")
}

fn trial(t: &mut Track, id: &str, digest: &str, more: &[(&str, CValue)]) -> CValue {
    let ask = [("program", s(id)), ("program_digest", s(digest)), ("trial", CValue::Bool(true))];
    go(t, "program.run@1", &[&ask[..], more].concat()).1
}

/// The run may read the part of the recording.
const RECORDED: (&str, CValue) = ("use_recorded_inputs", CValue::Bool(true));

fn failure(ran: &CValue) -> String {
    assert_eq!(text(ran, "outcome"), "failed", "{ran:?}");
    text_at(ran, &["error", "code"]).unwrap()
}

/// Third review: a file that goes from one step to the next through two roots. Lifting must not
/// make the recorded part's file an input of its own.
#[test]
fn a_file_between_two_steps_is_the_runs_own() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf");
    let base = temp_dir("programs-chain");
    new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    for (from, to) in [("cube_mm", "part1"), ("cube_inch", "part2")] {
        std::fs::copy(fixtures.join(format!("{from}.3mf")), base.join(format!("in/{to}.3mf"))).unwrap();
    }
    let mut t = open(&base, true);
    let source = |file: &str| [("source", s(file))];
    let export = |mesh: &str, file: &str| [("meshes", s(mesh)), ("target", s(file))];
    let (from, _) = go(&mut t, "import.mesh_3mf@1", &source("root:in/part1.3mf"));
    let first = meshes(&mut t);
    go(&mut t, "export.mesh_3mf@1", &export(&first[0], "root:work/in/tmp.3mf"));
    go(&mut t, "import.mesh_3mf@1", &source("root:in/tmp.3mf"));
    let second = meshes(&mut t).into_iter().find(|m| !first.contains(m)).unwrap();
    let (to, _) = go(&mut t, "export.mesh_3mf@1", &export(&second, "root:work/final.3mf"));
    let (id, digest) = program_of(&mut t, &from, &to, &[]);
    let steps: Vec<String> = items(&show(&mut t, &id, "command")).iter().map(|r| text(r, "step_id")).collect();
    let value = [
        ("arg", s("source")),
        ("expected_digest", s(&digest)),
        ("name", s("tmp")),
        ("program", s(&id)),
        ("step", s(&steps[2])),
    ];
    assert!(refused(send(&mut t, "program.lift_value@1", obj(&value))).1.starts_with("not_liftable"));
    let digest = lifted(&mut t, &id, &digest);
    assert_eq!(lifted(&mut t, &id, &digest), digest, "idempotent");
    let ran = trial(&mut t, &id, &digest, &[("inputs", obj(&[("input_1", s("root:in/part2.3mf"))]))]);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let run = text(&ran, "run_id");
    let read = |file: &str| std::fs::read(base.join(file)).unwrap();
    assert!(read(&format!("final-{run}.3mf")) != read("final.3mf"), "the recorded part came out");
    assert!(read(&format!("in/tmp-{run}.3mf")) != read("in/tmp.3mf"));
    // Another target by hand, and the read would find the recorded file or none.
    let literal = |v: &str| obj(&[("literal", s(v))]);
    let args = obj(&[("meshes", literal(&first[0])), ("target", literal("root:work/in/x-{run}.3mf"))]);
    let patch = [("patch", obj(&[("args", args)])), ("step", s(&steps[1]))];
    let edited = done(edit(&mut t, "update_step", &id, &digest, &patch));
    assert_eq!(text_in(&edited, "diagnostics", "code"), ["stale_file"]);
}

/// Third review: a PiWeb export writes into a folder and names the file itself.
#[test]
fn an_export_into_a_folder_runs_twice() {
    let base = temp_dir("programs-piweb");
    new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    std::fs::create_dir_all(base.join("pw")).unwrap();
    let map = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/res/csv/in/user_map.json");
    let part = r#""columns": [{"field":"part_id","header":"part","required":true},"#;
    let map = std::fs::read_to_string(map).unwrap().replace(r#""columns": ["#, part);
    std::fs::write(base.join("in/map.json"), map).unwrap();
    std::fs::write(base.join("in/part1.csv"), "characteristic_id;actual;unit;part\nC01;0,0123;mm;P1\n").unwrap();
    let mut t = open(&base, true);
    // An explicit stage, so that every run is in one Run container.
    let id_of = |v: (String, CValue), key: &str| text(&v.1, key);
    let part = id_of(go(&mut t, "project.create_part@1", &[("label", s("P"))]), "part");
    let revision = [("label", s("A")), ("part", s(&part))];
    let revision = id_of(go(&mut t, "project.create_revision@1", &revision), "revision");
    let plan = id_of(go(&mut t, "project.create_plan@1", &[("revision", s(&revision))]), "plan");
    let run = [("plan", s(&plan)), ("revision", s(&revision))];
    let run = id_of(go(&mut t, "project.create_run@1", &run), "run");
    let (setup, _) = go(&mut t, "project.add_stage@1", &[("label", s("A")), ("run", s(&run))]);
    let import = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("Caliper")),
    ];
    go(&mut t, "import.results_csv@1", &import);
    let export = [("stages", s("active")), ("target_dir", s("root:work/pw"))];
    let (to, _) = go(&mut t, "export.results_piweb@1", &export);
    // The stage command in the range is skipped, and the answer says so.
    let made = go(
        &mut t,
        "program.from_journal@1",
        &[("from", s(&setup)), ("shared", CValue::Arr(vec![s("root:in/map.json")])), ("to", s(&to))],
    )
    .1;
    assert_eq!(text_in(&made, "skipped", "reason"), ["stage_command"]);
    let id = text(&made, "program_id");
    let digest = lifted(&mut t, &id, &text(&made, "draft_digest"));
    for count in [2, 3] {
        let ran = trial(&mut t, &id, &digest, &[RECORDED]);
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        assert_eq!(std::fs::read_dir(base.join("pw")).unwrap().count(), count);
    }
}

/// Third review: what the caller gives has its value in the run's stage; a stage the caller names
/// must be shared; and `active` is the run's stage for an import too.
#[test]
fn a_caller_gives_elements_and_no_stages() {
    let base = temp_dir("programs-caller");
    new_project(&base);
    let mut t = open(&base, true);
    let mut set = |name: &str| {
        let points = parse(POINTS.as_bytes()).unwrap();
        text(&go(&mut t, "geo.create_point_set@1", &[("name", s(name)), ("points", points)]).1, "element")
    };
    let (a, b) = (set("a"), set("b"));
    let (fit, _) = go(&mut t, "fit.ls_plane@1", &[("element", s(&a)), ("name", s("P"))]);
    let (id, digest) = program_of(&mut t, &fit, &fit, &[("shared", CValue::Arr(vec![s(&a)]))]);
    let step = text(&items(&show(&mut t, &id, "command"))[0], "step_id");
    let lift = |t: &mut Track, id: &str, digest: &str, step: &str, arg: &str| {
        let args =
            [("arg", s(arg)), ("expected_digest", s(digest)), ("name", s("p")), ("program", s(id)), ("step", s(step))];
        text(&go(t, "program.lift_value@1", &args).1, "draft_digest")
    };
    let digest = lift(&mut t, &id, &digest, &step, "element");
    let bound = |v: &str| [("binding", obj(&[("p", s(v))])), RECORDED];
    assert_eq!(text(&trial(&mut t, &id, &digest, &[]), "outcome"), "succeeded");
    let ran = trial(&mut t, &id, &digest, &bound(&b));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    drop(t);

    let base = temp_dir("programs-caller-stage");
    new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let (id, digest) = exporting(&base, "active");
    let mut t = open(&base, true);
    let steps: Vec<String> = items(&show(&mut t, &id, "command")).iter().map(|r| text(r, "step_id")).collect();
    let digest = lift(&mut t, &id, &digest, &steps[1], "stages");
    assert_eq!(text(&trial(&mut t, &id, &digest, &bound("active")), "outcome"), "succeeded");
    let CValue::Obj(all) = go(&mut t, "project.list_elements@1", &[]).1 else { panic!() };
    let CValue::Arr(all) = &all["elements"] else { panic!() };
    let recorded = text(&all[0], "stage");
    assert_eq!(failure(&trial(&mut t, &id, &digest, &bound(&recorded))), "foreign_element");
    assert_eq!(failure(&trial(&mut t, &id, &digest, &bound("x..y"))), "not_stage_bound");
    let literal = |v: CValue| obj(&[("literal", v)]);
    let args = obj(&[
        ("create_missing", literal(CValue::Bool(true))),
        ("map", literal(s("root:in/map.json"))),
        ("source", literal(s("root:in/part2.csv"))),
        ("source_software", literal(s("C"))),
        ("stage", literal(s("active"))),
    ]);
    let patch = [("patch", obj(&[("args", args)])), ("step", s(&steps[0]))];
    let digest = text(&done(edit(&mut t, "update_step", &id, &digest, &patch)), "digest");
    let ran = trial(&mut t, &id, &digest, &bound("active"));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
}

/// The main point of D-099: part 1 is measured, and a program for part 2 only exports. It has nothing
/// of its own to export, so it must not succeed with the value of part 1, however it is told.
#[test]
fn a_program_that_only_exports_has_nothing_to_export() {
    let base = temp_dir("programs-export-only");
    let dir = new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    exporting(&base, "active");
    let mut t = open(&base, true);
    let export = [("stages", s("active")), ("target", s("root:work/again.dfq"))];
    let (only, _) = go(&mut t, "export.results_aqdef@1", &export);
    let files = || std::fs::read_dir(&base).unwrap().count();
    let (id, digest) = program_of(&mut t, &only, &only, &[]);
    let digest = lifted(&mut t, &id, &digest);
    let before = files();
    let ran = trial(&mut t, &id, &digest, &[]);
    assert_eq!((text(&ran, "outcome"), files()), ("failed".into(), before), "{ran:?}");
    let advice = text_at(&ran, &["error", "detail", "advice"]).unwrap();
    assert!(advice.contains("no results of its own"), "{advice}");
    // Sharing the recorded result does not make it a result of this part.
    let CValue::Obj(all) = go(&mut t, "project.list_elements@1", &[]).1 else { panic!() };
    let CValue::Arr(all) = &all["elements"] else { panic!() };
    let result = all.iter().find(|e| text(e, "type") == "results.transcribed_result").unwrap();
    let rename = [("id", s(&text(result, "id"))), ("name", s("R"))];
    let renamed = send(&mut t, "project.rename_element@1", obj(&rename));
    let from = renamed.journal_entry_hash.clone().unwrap_or_else(|| panic!("{renamed:?}"));
    let (to, _) = go(&mut t, "export.results_aqdef@1", &[("stages", s("active")), ("target", s("root:work/b.dfq"))]);
    let shared = [("shared", CValue::Arr(vec![s(&text(result, "id"))]))];
    let (id, digest) = program_of(&mut t, &from, &to, &shared);
    let digest = lifted(&mut t, &id, &digest);
    let count = entries(&dir).len();
    let ask = obj(&[("program", s(&id)), ("program_digest", s(&digest)), ("trial", CValue::Bool(true))]);
    let (_, why) = refused(send(&mut t, "program.run@1", ask));
    assert!(why.starts_with("not_shareable"), "{why}");
    assert_eq!(entries(&dir).len(), count);
}

/// D-099, 14: a run that does not name its part is refused, whether the recorded file is a default
/// or still stands in the step, and it says which name is missing.
#[test]
fn a_run_names_its_part() {
    let base = temp_dir("programs-inputs");
    let dir = new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let (id, digest) = exporting(&base, "active");
    let mut t = open(&base, true);
    let count = entries(&dir).len();
    let ask = |more: &[(&str, CValue)]| {
        let own = [("program", s(&id)), ("program_digest", s(&digest)), ("trial", CValue::Bool(true))];
        obj(&[&own[..], more].concat())
    };
    let (_, why) = refused(send(&mut t, "program.run@1", ask(&[])));
    assert!(why.starts_with("recorded_input") && why.contains("input_1 (root:in/part1.csv)"), "{why}");
    assert!(!why.contains("map.json"), "a shared file needs no name: {why}");
    // A person may mean the recorded part, and says so by its name or by the flag.
    let named = [("inputs", obj(&[("input_1", s("root:in/part1.csv"))]))];
    for more in [&named[..], &[RECORDED]] {
        let ran = done(send(&mut t, "program.run@1", ask(more)));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    }
    assert!(entries(&dir).len() > count);
    // Not lifted: the file is a literal in the step.
    let first = entries_of(&dir, "import.results_csv");
    let (id, digest) = program_of(&mut t, &first, &first, &[("shared", CValue::Arr(vec![s("root:in/map.json")]))]);
    let ask = obj(&[("program", s(&id)), ("program_digest", s(&digest)), ("trial", CValue::Bool(true))]);
    let (_, why) = refused(send(&mut t, "program.run@1", ask));
    assert!(why.starts_with("recorded_input") && why.contains("lift it first"), "{why}");
}

/// The hash of the first entry of a command on the working branch.
fn entries_of(dir: &Path, command: &str) -> String {
    let store = fid_store::Store::open(dir, OpenMode::Read).unwrap();
    let mut out = None;
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        if let fid_journal::HeaderBody::Command(c) = &e.header().body {
            if c.id == command && e.header().branch == "main" {
                out.get_or_insert(e.header().hash.to_string());
            }
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    out.unwrap()
}

/// What a script changed is listed, so that a person need not search: a default, the order, a step.
#[test]
fn show_lists_what_nobody_has_adopted() {
    let base = temp_dir("programs-review");
    new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let (id, digest) = program_of(&mut t, &from, &to, &[]);
    let steps: Vec<String> = items(&show(&mut t, &id, "command")).iter().map(|r| text(r, "step_id")).collect();
    let value = [
        ("arg", s("name")),
        ("expected_digest", s(&digest)),
        ("name", s("title")),
        ("program", s(&id)),
        ("step", s(&steps[1])),
    ];
    let digest = text(&go(&mut t, "program.lift_value@1", &value).1, "draft_digest");
    let review = |t: &mut Track| field(&show(t, &id, "command"), "unadopted").unwrap();
    assert_eq!(text_in(&review(&mut t), "changes", "name"), Vec::<String>::new());
    drop(t);

    let mut t = open(&base, false);
    let more = [("at", s("main:0")), ("steps", note("new"))];
    let added = done(edit(&mut t, "insert_steps", &id, &digest, &more));
    let CValue::Obj(o) = &added else { panic!() };
    let CValue::Arr(new) = &o["new_ids"] else { panic!() };
    let moved = [("steps", CValue::Arr(vec![s(&steps[0])])), ("to", s("main:end"))];
    done(edit(&mut t, "move_steps", &id, &text(&added, "digest"), &moved));
    let shown = review(&mut t);
    let rows: Vec<(String, String)> =
        text_in(&shown, "changes", "name").into_iter().zip(text_in(&shown, "changes", "change")).collect();
    assert_eq!(rows.len(), 2, "{shown:?}");
    assert_eq!(CValue::Str(rows[0].0.clone()), new[0]);
    assert_eq!((rows[0].1.as_str(), rows[1].1.as_str()), ("added", "moved"));
    assert!(steps.contains(&rows[1].0));
    assert_eq!(field(&shown, "steps"), Some(CValue::Arr(new.clone())));
}

/// Making the meshes outside the range, or deleting the step that makes them, cannot end in a run on
/// the recorded part: the conversion, the check and the release each refuse it.
#[test]
fn an_element_without_its_step_is_refused_on_every_way() {
    let base = temp_dir("programs-foreign");
    new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let fit = obj(&[("from", s(&to)), ("to", s(&to))]);
    let (_, why) = refused(send(&mut t, "program.from_journal@1", fit));
    assert!(why.starts_with("foreign_element"), "{why}");
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let steps: Vec<String> = items(&show(&mut t, &id, "command")).iter().map(|r| text(r, "step_id")).collect();
    let gone = [("steps", CValue::Arr(vec![s(&steps[0])]))];
    let edited = done(edit(&mut t, "delete_steps", &id, &digest, &gone));
    assert_eq!(text_in(&edited, "diagnostics", "code"), ["element_not_ready"]);
    let digest = text(&edited, "digest");
    done(life(&mut t, "register", &id, &digest));
    assert!(refused(life(&mut t, "release", &id, &digest)).1.starts_with("check_failed"));
    let ask = obj(&[("program", s(&id)), ("program_digest", s(&digest)), ("trial", CValue::Bool(true))]);
    let ran = done(send(&mut t, "program.run@1", ask));
    assert_eq!(
        (text(&ran, "outcome"), text_at(&ran, &["error", "code"]).unwrap()),
        ("failed".into(), "program_check_failed".into())
    );
}

/// The texts at `key` of every item of `list`.
fn text_in(v: &CValue, list: &str, key: &str) -> Vec<String> {
    let CValue::Obj(o) = v else { panic!() };
    let CValue::Arr(items) = &o[list] else { panic!() };
    items.iter().map(|i| text(i, key)).collect()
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
/// Finding of the second review: a person's move, also one that moves nothing, and a person's
/// rewrite of every step that uses a value, adopt nothing a script recorded.
#[test]
fn an_edit_along_the_way_adopts_nothing() {
    let base = temp_dir("programs-along");
    new_project(&base);
    let mut t = open(&base, false);
    let (from, to) = record(&mut t);
    drop(t);
    let mut t = open(&base, true);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, first) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let steps: Vec<String> = items(&show(&mut t, &id, "command")).iter().map(|r| text(r, "step_id")).collect();
    let same = [("steps", CValue::Arr(vec![s(&steps[0])])), ("to", s("main:0"))];
    let moved = text(&done(edit(&mut t, "move_steps", &id, &first, &same)), "digest");
    assert_eq!(moved, first);
    let lift = [
        ("arg", s("name")),
        ("expected_digest", s(&moved)),
        ("name", s("title")),
        ("program", s(&id)),
        ("step", s(&steps[1])),
    ];
    let lifted = text(&done(send(&mut t, "program.lift_value@1", obj(&lift))), "draft_digest");
    let tags: Vec<_> = rows(&mut t, &id).into_iter().map(|r| r.1).collect();
    assert_eq!(tags, [Some("script".to_string()), Some("script".to_string())]);
    done(life(&mut t, "register", &id, &lifted));
    let (_, why) = refused(life(&mut t, "release", &id, &lifted));
    assert!(why.starts_with("unadopted_steps") && steps.iter().all(|i| why.contains(i.as_str())), "{why}");
    done(life(&mut t, "unregister", &id, &lifted));
    // What the person writes into a step is theirs.
    let patch = obj(&[("args", obj(&[("name", obj(&[("literal", s("B"))]))]))]);
    let update = [("patch", patch), ("step", s(&steps[1]))];
    done(edit(&mut t, "update_step", &id, &lifted, &update));
    let tags: Vec<_> = rows(&mut t, &id).into_iter().map(|r| r.1).collect();
    assert_eq!(tags, [Some("script".to_string()), None]);
}

/// Second review: a layer that existed before the recording, named and not identified.
#[test]
fn a_thing_named_by_its_name_is_made_by_the_program_or_shared() {
    let base = temp_dir("programs-names");
    new_project(&base);
    let mut t = open(&base, true);
    let mut step = |command: &str, key: &str| {
        let e = send(&mut t, command, obj(&[(key, s("L"))]));
        let entry = e.journal_entry_hash.clone().unwrap();
        done(e);
        entry
    };
    let (made, hidden) = (step("geo.create_layer@1", "name"), step("geo.hide_layer@1", "layer"));
    let range = |from: &str, shared: &[&str]| {
        let shared = CValue::Arr(shared.iter().map(|i| s(i)).collect());
        obj(&[("from", s(from)), ("shared", shared), ("to", s(&hidden))])
    };
    let (_, why) = refused(send(&mut t, "program.from_journal@1", range(&hidden, &[])));
    assert!(why.starts_with("foreign_element") && why.contains('L'), "{why}");
    let (_, why) = refused(send(&mut t, "program.from_journal@1", range(&hidden, &["L", "M"])));
    assert!(why.starts_with("bad_shared"), "{why}");
    let own = done(send(&mut t, "program.from_journal@1", range(&made, &[])));
    // The recorded layer is in the project already: the run says which one and what to do.
    let (id, digest) = (s(&text(&own, "program_id")), s(&text(&own, "draft_digest")));
    let ask = obj(&[("program", id), ("program_digest", digest), ("trial", CValue::Bool(true))]);
    let ran = done(send(&mut t, "program.run@1", ask));
    assert_eq!(text(&ran, "outcome"), "failed");
    let advice = text_at(&ran, &["error", "detail", "advice"]).unwrap_or_else(|| panic!("{ran:?}"));
    assert!(advice.contains("\"L\"") && advice.contains("another name"), "{advice}");
    let shared = done(send(&mut t, "program.from_journal@1", range(&hidden, &["L"])));
    let (id, digest) = (s(&text(&shared, "program_id")), s(&text(&shared, "draft_digest")));
    let ask = obj(&[("program", id), ("program_digest", digest), ("trial", CValue::Bool(true))]);
    let ran = done(send(&mut t, "program.run@1", ask));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
}

fn entries(dir: &Path) -> Vec<(String, String, CValue)> {
    let store = fid_store::Store::open(dir, OpenMode::Read).unwrap();
    let mut out = Vec::new();
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        if let fid_journal::HeaderBody::Command(c) = &e.header().body {
            let args = e.payload().values[&fid_journal::Field::Args].clone();
            out.push((e.header().branch.clone(), c.id.clone(), args));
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
    let range = [("from", s(&from)), ("shared", CValue::Arr(vec![s("root:in/map.json")])), ("to", s(&to))];
    let made = done(send(&mut t, "program.from_journal@1", obj(&range)));
    let id = text(&made, "program_id");
    let lift = obj(&[("expected_digest", s(&text(&made, "draft_digest"))), ("program", s(&id))]);
    let lifted = done(send(&mut t, "program.lift_parameters@1", lift));
    let digest = text(&lifted, "draft_digest");
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
    id
}

fn run(t: &mut Track, id: &str, file: &str) -> Envelope {
    let inputs = obj(&[("input_1", s(&format!("root:in/{file}")))]);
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
    assert!(!text(&result, "stage").is_empty());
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
    // The plane is fitted to the point set this run made. Its coordinates are written into the step,
    // so they are the same in every run; the check warns of that (`recorded_data`).
    let element = |b: &str| text(&args(b, "fit.ls_plane"), "element");
    assert_ne!(element("main"), element(&branch));

    // A second run has its own branch; the project still opens and the program is still released.
    let mut t = open(&base, false);
    // Runs do not see each other: the same part imports again on another branch.
    let again = done(run(&mut t, &id, "part2.csv"));
    assert_eq!(text(&again, "outcome"), "succeeded", "{again:?}");
    assert_ne!(text(&again, "branch"), branch);
    // The recorded part is on the working branch already, and its stage is not this run's.
    let own = done(run(&mut t, &id, "part1.csv"));
    assert_eq!(text(&own, "outcome"), "succeeded", "{own:?}");
}

#[test]
fn a_refused_run_journals_nothing_and_a_failed_step_ends_the_run() {
    let base = temp_dir("programs-refused");
    let dir = new_project(&base);
    let id = released(&base);
    let before = entries(&dir).len();
    let mut t = open(&base, false);
    // No such file, no such program parameter, and an unknown program.
    let (_, why) = refused(run(&mut t, &id, "none.csv"));
    assert!(why.starts_with("input_unreadable") && why.contains("none.csv: the file"), "{why}");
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
    let inputs = obj(&[("input_1", s("root:in/part2.csv"))]);
    let mut asked =
        vec![("inputs", inputs), ("program", s(&id)), ("program_digest", s(&text(&draft, "program_digest")))];
    let refusal = refused(send(&mut t, "program.run@1", obj(&asked)));
    assert!(refusal.1.starts_with("deprecated"), "{refusal:?}");
    asked.push(("override_deprecated", CValue::Bool(true)));
    assert_eq!(text(&done(send(&mut t, "program.run@1", obj(&asked))), "outcome"), "succeeded");
}

/// A draft runs only as a person's trial, and a session on a project open for reading runs nothing.
#[test]
fn a_draft_runs_only_as_a_trial() {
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
    // A script tries it out as well (D-072).
    let mut t = open(&base, false);
    assert!(refused(send(&mut t, "program.run@1", ask(false))).1.starts_with("not_released"));
    assert_eq!(text(&done(send(&mut t, "program.run@1", ask(true))), "outcome"), "succeeded");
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

/// A session on the project in the window of the app.
fn window(base: &Path) -> Track {
    let mut h = host(plain_host(), PortKind::Gui, both_roots(base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// Whoever edits one step in the window of the app wrote that step and not what a script wrote around it. What they
/// adopt, release and run is recorded as a person's, and what they did is the same when it is done again.
#[test]
fn the_window_adopts_releases_and_runs_and_claims_only_its_own_step() {
    let base = temp_dir("programs-window");
    let dir = new_project(&base);
    let mut t = open(&base, false);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, first) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let steps: Vec<String> = items(&show(&mut t, &id, "command")).iter().map(|r| text(r, "step_id")).collect();
    drop(t);

    let mut t = window(&base);
    let before = journal_headers(&dir).len();
    let patch = {
        let args = [("name", s("edge")), ("points", parse(POINTS.as_bytes()).unwrap())];
        obj(&[("args", obj(&args.map(|(k, v)| (k, obj(&[("literal", v)])))))])
    };
    let changed = edit(&mut t, "update_step", &id, &first, &[("patch", patch), ("step", s(&steps[0]))]);
    let digest = text(&done(changed), "digest");
    let script = || Some("script".to_string());
    assert_eq!(rows(&mut t, &id), [("invoke".into(), None), ("invoke".into(), script())]);
    assert_eq!(text_at(&show(&mut t, &id, "command"), &["provenance", "kind"]), script());

    let all = [("all_unadopted", CValue::Bool(true)), ("program", s(&id)), ("reviewed_digest", s(&digest))];
    done(send(&mut t, "program.adopt_steps@1", obj(&all)));
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
    let ran = done(send(&mut t, "program.run@1", obj(&[("program", s(&id))])));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    drop(t);

    let headers = journal_headers(&dir);
    let commands = headers[before..].iter().filter(|h| text_at(h, &["kind"]).as_deref() == Some("command"));
    let kinds: Vec<_> = commands.filter_map(|h| text_at(h, &["principal", "kind"])).collect();
    assert!(kinds.len() >= 8 && kinds.iter().all(|k| k == "human"), "{kinds:?}");
    let mut t = open(&base, false);
    let replayed = done(send(&mut t, "journal.replay_exact@1", obj(&[("branch", s("main"))])));
    assert_eq!(text_at(&replayed, &["counts", "divergent"]).as_deref(), Some("0"), "{replayed:?}");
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
    // The move is a change of the program's order, not of the step it moves.
    let script = || Some("script".to_string());
    assert_eq!(rows(&mut t, &id), [("invoke".into(), script()), ("invoke".into(), None)]);
    assert_eq!(text_at(&show(&mut t, &id, "command"), &["provenance", "kind"]), script());
    drop(t);
    let mut t = open(&base, true);
    let one = [("reviewed_digest", s(&fourth)), ("program", s(&id)), ("steps", CValue::Arr(vec![s(&steps[1])]))];
    done(send(&mut t, "program.adopt_steps@1", obj(&one)));
    assert_eq!(rows(&mut t, &id), [("invoke".into(), None), ("invoke".into(), None)]);
    assert_eq!(text_at(&show(&mut t, &id, "command"), &["provenance", "kind"]), script());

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
    // Its points are written into the step, which the check says and nothing else.
    assert_eq!(text_in(&looped, "diagnostics", "code"), ["recorded_data"]);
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
    let table = format!("input_1\r\nroot:in/part2.csv\r\nroot:in/{second}\r\nroot:in/part3.csv\r\n");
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
        assert_eq!(text_at(&start.2, &["binding", "input_1"]).unwrap(), format!("root:in/{part}"));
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
    assert!(refused(send(&mut t, "program.resume_batch@1", obj(&[]))).1.starts_with("batch_complete"));
}

/// The screen beside a batch says why a row failed and which are left out, also after a resume; and a batch
/// whose program is withdrawn is not offered for one.
#[test]
fn a_screen_shows_why_a_row_failed_and_what_is_left_out() {
    let base = temp_dir("programs-batch-shown");
    new_project(&base);
    let id = three_parts(&base, "bad.csv");
    let (mut t, desk) = open_desk(&base, false, Script::default());
    assert_eq!(states(&done(run_batch(&mut t, &id, true))), ["succeeded", "failed", "not_run"]);
    assert_eq!(batches_shown(&desk).last().unwrap(), "- succeeded failed not_run");
    let why = |desk: &Arc<Mutex<Script>>, first: bool| {
        let desk = desk.lock().unwrap();
        let mut all = desk.shown.iter().filter_map(|l| if let Live::Batch(b) = l { Some(b) } else { None });
        let b = if first { all.next() } else { all.next_back() };
        b.unwrap().rows[1].why.clone().unwrap()
    };
    let said = why(&desk, false);
    assert!(!said.text.is_empty() && !said.text.contains("without a reason"), "{said:?}");
    drop(t);
    let (mut t, desk) = open_desk(&base, false, Script::default());
    done(send(&mut t, "program.resume_batch@1", obj(&[])));
    let shown = batches_shown(&desk);
    assert_eq!((shown[0].as_str(), shown.len()), ("- succeeded failed pending", 3));
    assert_eq!(shown[2], "- succeeded failed succeeded");
    // The reason is the one the journal kept from the first call.
    assert_eq!((why(&desk, true).text, why(&desk, true).code), (said.text, said.code));
    drop(t);

    let (mut t, _) = open_desk(&base, true, Script { cancel_at: Some(2), ..Script::default() });
    let cut = done(run_batch(&mut t, &id, false));
    let resumable = |t: &mut Track| {
        let runs = done(send(t, "program.list_runs@1", obj(&[("batch", s(&text(&cut, "batch_id")))])));
        let Some(CValue::Arr(runs)) = field(&runs, "runs") else { panic!() };
        field(&runs[0], "can_resume").unwrap()
    };
    assert_eq!(resumable(&mut t), CValue::Bool(true));
    let list = done(send(&mut t, "program.list_operator_programs@1", obj(&[])));
    let digest = choices(&list).unwrap()[0].digest.clone();
    done(life(&mut t, "deprecate", &id, &digest));
    assert_eq!(resumable(&mut t), CValue::Bool(false));
    assert!(refused(send(&mut t, "program.resume_batch@1", obj(&[]))).1.starts_with("program_changed"));
}

/// Decision D-082, points 5 and 6: every row names its part, the files carry the serials, and a resumed
/// batch still knows them.
#[test]
fn a_batch_names_the_files_of_twenty_parts_by_serial() {
    let base = temp_dir("programs-serials");
    let dir = new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let (id, digest) = exporting(&base, "active");
    let mut t = open(&base, true);
    let step = text(&items(&show(&mut t, &id, "command"))[1], "step_id");
    let literal = |v: &str| obj(&[("literal", s(v))]);
    let args = obj(&[("stages", literal("active")), ("target", literal("root:work/{serial}.dfq"))]);
    let patch = [("patch", obj(&[("args", args)])), ("step", s(&step))];
    let digest = text(&done(edit(&mut t, "update_step", &id, &digest, &patch)), "digest");
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
    drop(t);

    let table = |rows: &[(&str, &str)]| {
        let rows: String = rows.iter().map(|(serial, file)| format!("{serial},root:in/{file}\n")).collect();
        std::fs::write(base.join("in/batch.csv"), format!("{{serial}},input_1\n{rows}")).unwrap();
    };
    let count = entries(&dir).len();
    let mut t = open(&base, false);
    for (rows, why) in [
        ([("A", "part1.csv"), ("", "part2.csv")], "binding_invalid: row 2: serial_missing"),
        ([("A", "part1.csv"), ("../b", "part2.csv")], "binding_invalid: row 2, {serial}: bad_serial"),
        ([("A", "part1.csv"), ("A", "part2.csv")], "binding_invalid: row 2: output_unusable: root:work/A.dfq"),
    ] {
        table(&rows);
        let (_, message) = refused(run_batch(&mut t, &id, false));
        assert!(message.starts_with(why), "{message}");
    }
    assert_eq!(entries(&dir).len(), count, "a refused batch journals nothing");
    drop(t);

    let part = |i: usize| if i % 3 == 0 { ("part1.csv", "0.0123") } else { ("part2.csv", "0.0345") };
    let serials: Vec<String> = (1..=20).map(|i| format!("SN-{i:02}")).collect();
    let rows: Vec<(&str, &str)> = serials.iter().enumerate().map(|(i, n)| (n.as_str(), part(i).0)).collect();
    table(&rows);
    // Cancelled in the first part's import; the rest is run in another process.
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(1), ..Script::default() });
    let first = done(run_batch(&mut t, &id, false));
    assert_eq!(states(&first)[..2], ["cancelled", "pending"]);
    drop(t);
    std::fs::remove_file(base.join("in/batch.csv")).unwrap();
    let mut t = open(&base, false);
    let result = done(send(&mut t, "program.resume_batch@1", obj(&[])));
    assert_eq!(states(&result), vec!["succeeded"; 20], "{result:?}");
    assert_eq!(text_in(&result, "runs", "serial"), serials);
    let CValue::Obj(o) = &result else { panic!() };
    let CValue::Obj(results) = &o["results_table"] else { panic!() };
    assert_eq!(results["header"], CValue::Arr(["run_id", "row", "outcome", "serial"].map(s).to_vec()));
    let CValue::Arr(lines) = &results["rows"] else { panic!() };
    for (i, (serial, row)) in serials.iter().zip(batch_rows(&result)).enumerate() {
        let run = row.1.unwrap();
        let line = [run.as_str(), &(i + 1).to_string(), "succeeded", serial].map(s).to_vec();
        assert_eq!(lines[i], CValue::Arr(line));
        assert_eq!(text(&stage_opened(&dir, &format!("run/{run}")), "serial"), *serial);
        let file = std::fs::read(base.join(format!("{serial}.dfq"))).unwrap();
        assert!(String::from_utf8_lossy(&file).contains(part(i).1), "{serial} holds another part's results");
    }

    // Two rows for one file on some disks, and a line that may be a row without a serial.
    table(&[("SN-22", "part1.csv"), ("sn-22", "part2.csv")]);
    assert!(refused(run_batch(&mut t, &id, false)).1.contains("differs only in capitals"));
    std::fs::write(base.join("in/batch.csv"), "{serial},input_1\nSN-22,root:in/part1.csv\n\nSN-23,root:in/part1.csv\n")
        .unwrap();
    assert!(refused(run_batch(&mut t, &id, false)).1.contains("line 3 is empty"));

    // The same with listed bindings.
    let listed = |serial: &str| {
        let inputs = obj(&[("input_1", s("root:in/part2.csv"))]);
        let row = CValue::Arr(vec![obj(&[("inputs", inputs), ("serial", s(serial))])]);
        obj(&[("bindings", row), ("program", s(&id))])
    };
    let ran = done(send(&mut t, "program.run_batch@1", listed("SN-21")));
    assert_eq!(states(&ran), ["succeeded"]);
    assert!(base.join("SN-21.dfq").exists());
    // The file is there: the same serial again is refused before it starts.
    assert!(refused(send(&mut t, "program.run_batch@1", listed("SN-21"))).1.contains("output_unusable"));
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
    std::fs::write(base.join("in/batch.csv"), "input_1,colour\nroot:in/part2.csv,red\n").unwrap();
    let (_, message) = refused(run_batch(&mut t, &id, false));
    assert!(message.starts_with("binding_invalid: row 0, colour: unknown_column"), "{message}");
    // Listed bindings: the unit of the list is one run's parameters.
    let part = |file: &str| obj(&[("inputs", obj(&[("input_1", s(&format!("root:in/{file}")))]))]);
    let listed = |parts: Vec<CValue>| obj(&[("bindings", CValue::Arr(parts)), ("program", s(&id))]);
    let (_, message) = refused(send(&mut t, "program.run_batch@1", listed(vec![part("part2.csv"), part("gone.csv")])));
    assert!(message.starts_with("binding_invalid: row 2"), "{message}");
    let other = obj(&[("program", s("0190d000-0000-7000-8000-000000000009")), ("table", s("root:in/batch.csv"))]);
    assert!(refused(send(&mut t, "program.run_batch@1", other)).1.starts_with("program_not_found"));
    assert_eq!(entries(&dir).len(), before);
    let ran = done(send(&mut t, "program.run_batch@1", listed(vec![part("part2.csv"), part("part3.csv")])));
    assert_eq!(states(&ran), ["succeeded", "succeeded"]);
}

// ------------------------------------------------------------------ AUTO.RUN.PLAY

/// What the desk saw and does, shared with the test.
#[derive(Default)]
struct Script {
    /// Answers for the operator steps, in order; at its end the operator is away.
    answers: Vec<CValue>,
    /// What each answer came to.
    results: Vec<String>,
    stages: Vec<String>,
    /// How often the run was held, and at which hold the desk resumes it.
    holds: usize,
    /// Pause at the start of this step (from 1), cancel at the start of this one.
    pause_at: Option<usize>,
    cancel_at: Option<usize>,
    /// When each run came to its first step.
    first_steps: Vec<std::time::Instant>,
    /// At the start of this step, write this into the file.
    change_at: Option<(usize, std::path::PathBuf, String)>,
    /// At the start of this step, write something else into every `t-` file of the folder.
    replace_at: Option<(usize, std::path::PathBuf)>,
    /// At the start of this step, delete the file.
    gone_at: Option<(usize, std::path::PathBuf)>,
    /// The process dies at the start of this step.
    die_at: Option<usize>,
    /// It dies when this step has written its entry and its file, before anything else is written.
    die_after: Option<usize>,
    /// Cancel instead of answering.
    cancel_at_operator: bool,
    /// What a screen beside the runs was told.
    shown: Vec<Live>,
}

struct Desk(Arc<Mutex<Script>>, RunControl);

impl RunHost for Desk {
    fn event(&mut self, _: &RunEvent, progress: Option<Progress>) {
        let mut s = self.0.lock().unwrap();
        let Some(p) = progress else { return };
        s.stages.push(p.stage());
        if p.index == 1 && s.stages.iter().rev().nth(1).is_none_or(|before| *before != p.stage()) {
            s.first_steps.push(std::time::Instant::now());
        }
        if let Some((_, file, content)) = s.change_at.as_ref().filter(|c| c.0 == p.index) {
            std::fs::write(file, content).unwrap();
        }
        if let Some((_, folder)) = s.replace_at.as_ref().filter(|c| c.0 == p.index) {
            for file in std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()) {
                if file.file_name().unwrap().to_string_lossy().starts_with("t-") {
                    std::fs::copy(folder.join("cube.3mf"), &file).unwrap();
                    std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(1).unwrap();
                }
            }
        }
        if let Some((_, file)) = s.gone_at.as_ref().filter(|c| c.0 == p.index) {
            std::fs::remove_file(file).unwrap();
        }
        if s.die_at == Some(p.index) {
            drop(s);
            panic!("the process died");
        }
        if s.pause_at == Some(p.index) {
            assert!(self.1.pause());
        }
        if s.cancel_at == Some(p.index) {
            self.1.cancel();
        }
    }
    fn show(&mut self, live: Live) {
        let mut s = self.0.lock().unwrap();
        let dies = matches!(&live, Live::Done(done) if s.die_after == Some(done.index));
        s.shown.push(live);
        drop(s);
        assert!(!dies, "the process died");
    }
    fn wait(&mut self, reason: &str) {
        assert_eq!(reason, "paused");
        let mut s = self.0.lock().unwrap();
        s.holds += 1;
        if s.holds == 3 {
            assert!(self.1.resume());
        }
    }
    fn operator(&mut self, step: &mut OperatorStep<'_>) -> bool {
        let mut s = self.0.lock().unwrap();
        if s.cancel_at_operator {
            assert!(!step.is_cancelled());
            self.1.cancel();
            assert!(step.is_cancelled());
            return true;
        }
        if s.answers.is_empty() {
            return false;
        }
        let answer = s.answers.remove(0);
        s.results.push(match step.submit(&answer) {
            Ok(()) => "ok".to_string(),
            Err(OperatorInputError::AnswerInvalid(e)) => field_errors(&e),
            Err(e) => e.to_string(),
        });
        true
    }
}

impl RunDesk for Desk {
    fn control(&mut self) -> RunControl {
        self.1 = RunControl::new();
        self.1.clone()
    }
}

/// [`open`], with a desk.
fn open_desk(base: &Path, human: bool, script: Script) -> (Track, Arc<Mutex<Script>>) {
    let session = if human { confirming_host() } else { plain_host() };
    let shared = Arc::new(Mutex::new(script));
    let desk = Desk(Arc::clone(&shared), RunControl::new());
    let mut h = host(session, PortKind::Cli, both_roots(base)).with_run_desk(Box::new(desk));
    if human {
        h.confirm_human().unwrap();
    }
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    (tracker(h.into_transport()), shared)
}

const READING: &str = "0190d000-0000-7000-8000-000000000100";

/// Releases a program: read a gap, make a group named after the remark, acknowledge.
fn reading(base: &Path, id: &str, title: &str, stations: &str) -> String {
    let program = format!(
        r#"{{"format":"fid-program","format_version":1,"program_id":"{id}","meta":{{"title":"{title}","stations":{stations}}},
        "params":[],"subroutines":[],"variables":[{{"name":"remark","type":"string"}}],"main":[
          {{"kind":"operator","step_id":"0190d000-0000-7000-8000-000000000101","descriptor":{{"format":"operator-v1",
            "prompt":"Read the gap.","fields":[
              {{"name":"gap","label":"Gap","response":"quantity","quantity_kind":"length","unit":"mm","rules":{{"min":"18","max":"22"}}}},
              {{"name":"remark","label":"Remark","response":"text"}}]}}}},
          {{"kind":"invoke","step_id":"0190d000-0000-7000-8000-000000000102","command":"project.create_group","major":1,"args":{{"name":{{"expr":"remark"}}}}}},
          {{"kind":"operator","step_id":"0190d000-0000-7000-8000-000000000103","descriptor":{{"format":"operator-v1","prompt":"Unclamp the part.","fields":[]}}}}]}}"#
    );
    std::fs::create_dir_all(base.join("in")).unwrap();
    std::fs::write(base.join("in/reading.json"), program).unwrap();
    let mut t = open(base, true);
    let made = done(send(&mut t, "program.import_draft@1", obj(&[("source", s("root:in/reading.json"))])));
    let digest = text(&made, "draft_digest");
    done(life(&mut t, "register", id, &digest));
    done(life(&mut t, "release", id, &digest));
    digest
}

fn gap(value: &str, remark: &str) -> CValue {
    obj(&[("remark", s(remark)), ("gap", obj(&[("unit", s("mm")), ("value", s(value))]))])
}

fn run_it(t: &mut Track, id: &str) -> CValue {
    done(send(t, "program.run@1", obj(&[("program", s(id))])))
}

/// AUTO.RUN.PLAY.ANSWER AC-1, AC-2, AC-4 and AC-5 on a real project.
#[test]
fn an_operator_answers_and_every_answer_is_an_entry() {
    let base = temp_dir("programs-operator");
    let dir = new_project(&base);
    reading(&base, READING, "Reading", "[]");
    let answers = vec![gap("22.01", "left"), gap("20.0", "left"), obj(&[])];
    let (mut t, desk) = open_desk(&base, true, Script { answers, ..Script::default() });
    let ran = run_it(&mut t, READING);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    assert_eq!(desk.lock().unwrap().results, ["\"gap\" above_max", "ok", "ok"]);
    assert_eq!(desk.lock().unwrap().stages.len(), 3);
    let (all, branch) = (entries(&dir), text(&ran, "branch"));
    let answer = "program.answer_step";
    assert_eq!(on(&all, &branch), ["program.run", answer, "project.create_group", answer, "project.finalise_run"]);
    let args = |c: &str| all.iter().find(|e| e.0 == branch && e.1 == c).unwrap().2.clone();
    // The number is the operator's text, not a parsed one.
    let given = args(answer);
    assert_eq!(text_at(&given, &["answer", "gap", "value"]).unwrap(), "20.0");
    assert_eq!(text_at(&given, &["answer", "gap", "unit"]).unwrap(), "mm");
    assert_eq!(text(&args("project.create_group"), "name"), "left");

    // Outside the run there is nothing to answer, for a person or a script.
    let count = all.len();
    assert!(refused(send(&mut t, "program.answer_step@1", given.clone())).1.starts_with("not_waiting"));
    drop(t);
    // An operator who is away stops the run at the step.
    let (mut t, _) = open_desk(&base, true, Script::default());
    let away = run_it(&mut t, READING);
    assert_eq!(text_at(&away, &["error", "code"]).unwrap(), "operator_unavailable");
    assert!(text_at(&away, &["error", "text"]).unwrap().starts_with("The step asks a person"));
    drop(t);
    // A script's run asks in the same way (D-072).
    let answers = vec![gap("20.0", "right"), obj(&[])];
    let (mut t, _) = open_desk(&base, false, Script { answers, ..Script::default() });
    assert!(refused(send(&mut t, "program.answer_step@1", given)).1.starts_with("not_waiting"));
    let ran = run_it(&mut t, READING);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    // Two runs: a branch entry, a start and an outcome each, and the three steps of the second.
    assert_eq!(entries(&dir).len(), count + 9);
    every_run_lists_its_steps(&base.join("p"));
}

/// A session of the agent `name` on the project.
fn agent_session(base: &Path, name: &str) -> Track {
    let composition = Composition::workspace().unwrap();
    let mut h = InProcessHost::with_agent(plain_host(), name, both_roots(base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_owned()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// D-072: a program that an agent runs asks the agent, with unit and limits, and the entry says who answered. The
/// session answers meanwhile, and a call never waits for the end of the run.
#[test]
fn an_agent_follows_its_run_and_answers_it() {
    let base = temp_dir("programs-agent-asked");
    let dir = new_project(&base);
    reading(&base, READING, "Reading", "[]");
    let agent = || agent_session(&base, "robot");
    let mut t = agent();
    let ran = run_it(&mut t, READING);
    let (run, question) = (text(&ran, "run_id"), text_at(&ran, &["going", "question", "prompt"]));
    assert_eq!((question.as_deref(), field(&ran, "outcome")), (Some("Read the gap."), None), "{ran:?}");
    let shown = format!("{ran:?}");
    for part in [r#""unit": Str("mm")"#, r#""min": Str("18")"#, r#""max": Str("22")"#, "enter"] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    let of_run = |step: &str, answer: CValue| {
        let step = format!("0190d000-0000-7000-8000-000000000{step}");
        obj(&[("run", s(&run)), ("step_id", s(&step)), ("iteration_path", CValue::Arr(vec![])), ("answer", answer)])
    };
    let answer = |t: &mut Track, step: &str, a: CValue| send(t, "program.answer_step@1", of_run(step, a));
    let state = |t: &mut Track| done(send(t, "program.get_run_state@1", obj(&[("run", s(&run))])));
    assert_eq!(text_at(&state(&mut t), &["going", "question", "prompt"]), question);
    // Nothing else is done in the project meanwhile.
    let (_, busy) = refused(send(&mut t, "project.create_group@1", obj(&[("name", s("x"))])));
    assert!(busy.starts_with("run_going"), "{busy}");
    let too_large = refused(answer(&mut t, "101", gap("22.01", "left"))).1;
    assert!(too_large.contains("above_max"), "{too_large}");
    assert!(refused(answer(&mut t, "103", obj(&[]))).1.starts_with("not_waiting"));
    let next = done(answer(&mut t, "101", gap("20.0", "left")));
    assert_eq!(text_at(&next, &["going", "question", "prompt"]).as_deref(), Some("Unclamp the part."), "{next:?}");
    let last = done(answer(&mut t, "103", obj(&[])));
    let end = field(&last, "result").unwrap();
    assert_eq!((text(&end, "outcome"), text(&end, "run_id")), ("succeeded".into(), run.clone()), "{last:?}");
    let branch = text(&end, "branch");
    assert!(text(&end, "whereabouts").contains(&branch), "{end:?}");
    let ended = state(&mut t);
    assert_eq!((text(&ended, "state"), field(&ended, "going")), ("succeeded".into(), None), "{ended:?}");
    let headers = journal_headers(&dir);
    let answers = headers.iter().filter(|h| text_at(h, &["branch"]).as_deref() == Some(&branch));
    let kinds: Vec<_> = answers.filter_map(|h| text_at(h, &["principal", "kind"])).collect();
    assert_eq!(kinds, ["agent"; 5]);

    // Cancelled while it asks; the outcome is written, and the session goes on.
    let ran = run_it(&mut t, READING);
    let run = text(&ran, "run_id");
    let cut = done(send(&mut t, "program.cancel_run@1", obj(&[("run", s(&run))])));
    assert_eq!(text_at(&cut, &["result", "outcome"]).as_deref(), Some("cancelled"), "{cut:?}");
    let (_, none) = refused(send(&mut t, "program.cancel_run@1", obj(&[("run", s(&run))])));
    assert!(none.starts_with("not_running"), "{none}");
    done(send(&mut t, "project.create_group@1", obj(&[("name", s("x"))])));
    // The session ends while a run asks: its outcome is written before the project is closed.
    let last = text(&run_it(&mut t, READING), "run_id");
    drop(t);
    let cut = done(send(&mut agent(), "program.get_run_state@1", obj(&[("run", s(&last))])));
    assert_eq!(text(&cut, "state"), "cancelled", "{cut:?}");
}

/// D-072: the client of an agent hears how far a run is, and may stop it as long as it waits for the call. A late
/// wish to stop an answered call touches no run that goes on.
#[test]
fn the_client_of_an_agent_hears_of_a_run_and_stops_it() {
    use fid_mcp::modes::worker::RunningCall;
    let base = temp_dir("programs-agent-stop");
    let dir = new_project(&base);
    let id = released(&base);
    reading(&base, READING, "Reading", "[]");
    let composition = Composition::workspace().unwrap();
    let mut h = InProcessHost::with_agent(plain_host(), "robot", both_roots(&base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_owned()), OpenMode::Write).unwrap();
    let transport = h.into_transport();
    let control = transport.control();
    let mut t = tracker(transport);
    let said = Arc::new(Mutex::new(Vec::new()));
    let (to, stop) = (Arc::clone(&said), control.clone());
    control.set_report(Box::new(move |fraction, stage| {
        to.lock().unwrap().push((fraction, stage.to_owned()));
        if stage.starts_with("step 2 of") {
            stop.cancel();
        }
    }));
    let whole = |t: &mut Track, command: &str, params: CValue| {
        control.begin();
        let answer = send(t, command, params);
        control.end();
        done(answer)
    };
    let ask = obj(&[("inputs", obj(&[("input_1", s("root:in/part2.csv"))])), ("program", s(&id))]);
    let cut = whole(&mut t, "program.run@1", ask);
    assert_eq!(text(&cut, "outcome"), "cancelled", "{cut:?}");
    let told = std::mem::take(&mut *said.lock().unwrap());
    assert!(told[0].0 == 0.0 && told[0].1.starts_with("step 1 of ") && told.len() == 2, "{told:?}");
    assert!(told[1].0 > 0.0 && told[1].0 < 1.0, "{told:?}");
    let last = entries(&dir).pop().unwrap();
    assert_eq!((last.0, last.1.as_str()), (text(&cut, "branch"), "project.finalise_run"));

    let ran = whole(&mut t, "program.run@1", obj(&[("program", s(READING))]));
    assert!(!control.cancel(), "that call was answered");
    let state = obj(&[("run", s(&text(&ran, "run_id")))]);
    let state = whole(&mut t, "program.get_run_state@1", state);
    assert_eq!(text(&state, "state"), "running", "{state:?}");
    let end = whole(&mut t, "program.cancel_run@1", obj(&[("run", s(&text(&ran, "run_id")))]));
    assert_eq!(text_at(&end, &["result", "outcome"]).as_deref(), Some("cancelled"), "{end:?}");
    whole(&mut t, "project.create_group@1", obj(&[("name", s("x"))]));
}

/// The parameters of a promotion of `source` into main.
fn promotion(t: &mut Track, source: &str) -> CValue {
    let diff = done(send(t, "journal.diff_branch@1", obj(&[("source", s(source)), ("target", s("main"))])));
    let head = |side: &str| s(&text_at(&diff, &[side, "head"]).unwrap());
    obj(&[
        ("diff", s(&fid_canon::digest(&diff).unwrap().to_string())),
        ("source", s(source)),
        ("source_head", head("source")),
        ("target", s("main")),
        ("target_head", head("target")),
    ])
}

/// D-072: an agent takes a run of its own into main, as `whereabouts` says, and a batch with its branch. Programs
/// run on from there.
#[test]
fn an_agent_takes_its_runs_into_main() {
    let base = temp_dir("programs-agent-promote");
    let dir = new_project(&base);
    let id = released(&base);
    let inputs = || obj(&[("input_1", s("root:in/part2.csv"))]);
    let elements = |t: &mut Track| done(send(t, "project.list_elements@1", obj(&[])));
    let before = elements(&mut open(&base, false));

    let mut t = agent_session(&base, "robot");
    let ran = done(send(&mut t, "program.run@1", obj(&[("inputs", inputs()), ("program", s(&id))])));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let branch = text(&ran, "branch");
    assert!(text(&ran, "whereabouts").contains("journal.promote_protected_branch"), "{ran:?}");
    let ask = promotion(&mut t, &branch);
    done(send(&mut t, "journal.promote_protected_branch@1", ask));
    drop(t);
    let mut t = open(&base, false);
    assert_ne!(elements(&mut t), before, "main has what the run made");
    let again = done(run(&mut t, &id, "part2.csv"));
    assert_eq!(text(&again, "outcome"), "succeeded", "a run starts from there: {again:?}");
    drop(t);

    let mut t = agent_session(&base, "robot");
    let rows = CValue::Arr(vec![obj(&[input("part2")]), obj(&[input("part2")])]);
    let all = done(send(&mut t, "program.run_batch@1", obj(&[("bindings", rows), ("program", s(&id))])));
    assert_eq!(states(&all), ["succeeded", "succeeded"], "{all:?}");
    let own =
        journal_headers(&dir).iter().rev().filter_map(|h| text_at(h, &["branch"])).find(|b| b.starts_with("agent/"));
    let ask = promotion(&mut t, &own.unwrap());
    done(send(&mut t, "journal.promote_protected_branch@1", ask));
    drop(t);
    let mut t = open(&base, false);
    let shown = |t: &mut Track| send(t, "program.show_batch@1", obj(&[("batch", s(&text(&all, "batch_id")))]));
    assert_eq!(states(&done(shown(&mut t))), ["succeeded", "succeeded"]);
    // After a release main is protected, and nothing goes back over a promotion into it.
    assert_eq!(refused(send(&mut t, "journal.undo@1", obj(&[]))).0, "released_record");
    let last = done(run(&mut t, &id, "part2.csv"));
    assert_eq!(text(&last, "outcome"), "succeeded", "{last:?}");
}

/// Every state of the batch that a screen was told: the row that runs, and the state of each.
fn batches_shown(desk: &Arc<Mutex<Script>>) -> Vec<String> {
    let desk = desk.lock().unwrap();
    let one = |l: &Live| {
        let Live::Batch(b) = l else { return None };
        let rows: Vec<_> = b.rows.iter().map(|r| r.state.as_str()).collect();
        Some(format!("{} {}", b.current.map_or("-".to_owned(), |n| n.to_string()), rows.join(" ")))
    };
    desk.shown.iter().filter_map(one).collect()
}

/// AUTO.RUN.PLAY.STATE AC-2 and AC-5 for the pause, and REQ-AUTO.RUN.BATCH-007 for the cancellation.
#[test]
fn a_desk_pauses_and_cancels() {
    let base = temp_dir("programs-pause");
    let dir = new_project(&base);
    let id = three_parts(&base, "part2.csv");
    let (mut t, desk) = open_desk(&base, false, Script { pause_at: Some(2), ..Script::default() });
    let ran = done(run(&mut t, &id, "part2.csv"));
    assert_eq!((text(&ran, "outcome"), desk.lock().unwrap().holds), ("succeeded".into(), 3));
    drop(t);
    // Cancelled while step 2 runs: steps 1 and 2 stay, and no third is sent.
    let (mut t, desk) = open_desk(&base, false, Script { cancel_at: Some(2), ..Script::default() });
    let first = done(run_batch(&mut t, &id, false));
    assert_eq!(states(&first), ["cancelled", "pending", "pending"]);
    assert_eq!(
        batches_shown(&desk),
        ["- pending pending pending", "1 running pending pending", "- cancelled pending pending"]
    );
    let cut = done(send(&mut t, "program.list_runs@1", obj(&[("batch", s(&text(&first, "batch_id")))])));
    let Some(CValue::Arr(cut)) = field(&cut, "runs") else { panic!() };
    assert_eq!((text(&cut[0], "reason"), field(&cut[0], "can_resume")), ("cancelled".into(), Some(CValue::Bool(true))));
    assert!(text(&cut[0], "why").starts_with("The run was cancelled."), "{cut:?}");
    assert!(text(&cut[0], "advice").starts_with("Resume the batch"), "{cut:?}");
    let branch = format!("run/{}", batch_rows(&first)[0].1.clone().unwrap());
    let want = ["program.run", "import.results_csv", "geo.create_point_set", "project.finalise_run"];
    assert_eq!(on(&entries(&dir), &branch), want);
    drop(t);
    let (mut t, desk) = open_desk(&base, false, Script::default());
    let resumed = done(send(&mut t, "program.resume_batch@1", obj(&[])));
    assert_eq!(states(&resumed), ["succeeded"; 3]);
    let shown = batches_shown(&desk);
    assert_eq!((shown.len(), shown[0].as_str()), (7, "- cancelled pending pending"));
    assert_eq!(
        (shown[3].as_str(), shown[6].as_str()),
        ("2 succeeded running pending", "- succeeded succeeded succeeded")
    );
    // Each run says which row it is, and each of its steps what it wrote.
    let desk = desk.lock().unwrap();
    let runs: Vec<_> = desk.shown.iter().filter_map(|l| if let Live::Run(r) = l { r.batch } else { None }).collect();
    assert_eq!(runs.iter().map(|b| (b.row, b.count)).collect::<Vec<_>>(), [(1, 3), (2, 3), (3, 3)]);
    let wrote = desk.shown.iter().filter(|l| matches!(l, Live::Done(d) if d.entry.is_some())).count();
    assert!(wrote >= 6, "{wrote}");
    let again = done(send(&mut t, "program.list_runs@1", obj(&[])));
    let Some(CValue::Arr(all)) = field(&again, "runs") else { panic!() };
    assert!(all.iter().all(|r| field(r, "can_resume") == Some(CValue::Bool(false))), "{all:?}");
    assert_eq!(batch_rows(&resumed)[0].2, 1);
    drop(t);
    // Cancelled while an operator step waits.
    reading(&base, READING, "Reading", "[]");
    let (mut t, _) = open_desk(&base, true, Script { cancel_at_operator: true, ..Script::default() });
    assert_eq!(text(&run_it(&mut t, READING), "outcome"), "cancelled");
}

/// AUTO.RUN.PLAY.SELECT.
#[test]
fn an_operator_sees_released_programs_only() {
    let base = temp_dir("programs-list");
    new_project(&base);
    let id = |n: u32| format!("0190d000-0000-7000-8000-0000000002{n:02}");
    // Untitled order is by title, so `plate` comes last although it was made first.
    reading(&base, &id(1), "plate", r#"["S1"]"#);
    reading(&base, &id(2), "bracket", "[]");
    let old = reading(&base, &id(3), "hinge", "[]");
    let mut t = open(&base, true);
    done(life(&mut t, "deprecate", &id(3), &old));
    let (from, to) = record(&mut t);
    let draft = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (draft, digest) = (text(&draft, "program_id"), text(&draft, "draft_digest"));
    drop(t);
    let list = |t: &mut Track, params: CValue| {
        let CValue::Obj(o) = done(send(t, "program.list_operator_programs@1", params)) else { panic!() };
        let CValue::Arr(programs) = &o["programs"] else { panic!() };
        programs.clone()
    };
    let titles = |v: &[CValue]| v.iter().map(|p| text_at(p, &["title", "text"]).unwrap()).collect::<Vec<_>>();
    let waiting = |t: &mut Track| {
        let shown = done(send(t, "program.list_operator_programs@1", obj(&[])));
        let Some(CValue::Arr(v)) = field(&shown, "not_released") else { panic!() };
        v.iter().map(|p| text(p, "program_id")).collect::<std::collections::BTreeSet<_>>()
    };
    let mut t = open(&base, false);
    let all = list(&mut t, obj(&[]));
    assert!(all.iter().all(|p| field(p, "blocked") == Some(CValue::Null)), "{all:?}");
    assert!(all.iter().all(|p| field(p, "asks_person") == Some(CValue::Bool(true))));
    // A draft and a program whose only version is withdrawn are there, apart.
    assert_eq!(waiting(&mut t), [draft.clone(), id(3)].into());
    assert_eq!(titles(&all), ["bracket", "plate"]);
    assert_eq!(list(&mut t, obj(&[])), all);
    assert_eq!(titles(&list(&mut t, obj(&[("station", s("S1"))]))), ["plate"]);
    assert!(list(&mut t, obj(&[("station", s("S2"))])).is_empty());
    drop(t);
    let mut t = open(&base, true);
    done(life(&mut t, "register", &draft, &digest));
    assert_eq!(list(&mut t, obj(&[])), all);
    assert_eq!(waiting(&mut t), [draft, id(3)].into());
}

// ------------------------------------------------------------------ VIZ.KIOSK

/// A kiosk's host without a window: it draws nothing, notes every screen, and touches only what
/// the kiosk admits.
struct Station {
    kiosk: Arc<Mutex<Kiosk>>,
    screens: Arc<Mutex<Vec<String>>>,
    /// What the operator types into the gap, per try.
    typed: Vec<&'static str>,
    control: RunControl,
}

impl Station {
    fn note(&self) {
        let name = match self.kiosk.lock().unwrap().screen() {
            Screen::Step(k) => format!("step {}", &k.step_id.to_string()[34..]),
            other => format!("{other:?}"),
        };
        let mut screens = self.screens.lock().unwrap();
        if screens.last() != Some(&name) {
            screens.push(name);
        }
    }
}

impl RunHost for Station {
    fn event(&mut self, _: &RunEvent, _: Option<Progress>) {
        self.note();
    }
    fn wait(&mut self, _: &str) {}
    fn operator(&mut self, step: &mut OperatorStep<'_>) -> bool {
        let (key, descriptor) = (step.key().clone(), step.descriptor().unwrap().clone());
        self.kiosk.lock().unwrap().asked(&key, &descriptor);
        self.note();
        let answer = {
            let mut kiosk = self.kiosk.lock().unwrap();
            let form = kiosk.form().unwrap();
            if !form.fields.is_empty() {
                let gap = self.typed.remove(0);
                form.enter("gap", None);
                gap.chars().for_each(|c| assert!(form.key("gap", c)));
                form.enter("remark", Some("left"));
            }
            let Some(answer) = form.submit() else {
                assert_eq!(form.fields[0].error, Some("above_max"));
                return true;
            };
            kiosk.admit(&Touch::Answer(key)).unwrap();
            answer
        };
        step.submit(&answer).unwrap();
        self.kiosk.lock().unwrap().accepted();
        self.note();
        true
    }
}

impl RunDesk for Station {
    fn control(&mut self) -> RunControl {
        self.kiosk.lock().unwrap().started();
        self.control.clone()
    }
}

/// A cycle at a station: choose, answer the steps, next part.
#[test]
fn a_program_runs_through_the_kiosk() {
    let base = temp_dir("programs-kiosk");
    let dir = new_project(&base);
    reading(&base, READING, "Reading", r#"["S1"],"serial_pattern":"P[0-9]{3}""#);
    let (kiosk, screens) = (Arc::new(Mutex::new(Kiosk::new())), Arc::new(Mutex::new(Vec::new())));
    let desk = Station {
        kiosk: Arc::clone(&kiosk),
        screens: Arc::clone(&screens),
        typed: vec!["22.5", "19.50"],
        control: RunControl::new(),
    };
    let mut h = host(confirming_host(), PortKind::Cli, both_roots(&base)).with_run_desk(Box::new(desk));
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());

    let list = done(send(&mut t, "program.list_operator_programs@1", obj(&[("station", s("S1"))])));
    let shown = choices(&list).unwrap();
    let chosen = select(&shown[0], &shown).unwrap();
    assert_eq!(serial("P123", chosen.serial_pattern.as_deref()).unwrap(), "P123");
    assert!(serial("P12", chosen.serial_pattern.as_deref()).is_err());
    kiosk.lock().unwrap().admit(&Touch::Start).unwrap();
    let ran = run_it(&mut t, &chosen.program.to_string());
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    kiosk.lock().unwrap().ended(End::Succeeded, None);
    // The step stays on the screen after the refused gap, and the program works between the steps.
    assert_eq!(*screens.lock().unwrap(), ["Working", "step 01", "Working", "step 03", "Working"]);
    assert!(kiosk.lock().unwrap().next_part());
    let all = entries(&dir);
    let answers: Vec<_> = all.iter().filter(|e| e.1 == "program.answer_step").collect();
    assert_eq!(text_at(&answers[0].2, &["answer", "gap", "value"]).unwrap(), "19.50");
    assert_eq!(answers.len(), 2);
}

// ------------------------------------------------------------------ AUTO.REC.MACRO

fn group(t: &mut Track, name: &str) {
    done(send(t, "project.create_group@1", obj(&[("name", s(name))])));
}

/// The names of the groups a program makes: its literals, or the expression.
fn made_names(t: &mut Track, id: &str) -> Vec<String> {
    let first = |r: &CValue| {
        let CValue::Obj(r) = r else { panic!() };
        let CValue::Arr(args) = &r["args"] else { panic!() };
        text_at(&args[0], &["literal"]).or_else(|| text_at(&args[0], &["expr"])).unwrap()
    };
    items(&show(t, id, "command")).iter().map(first).collect()
}

/// AC-1 to AC-3, and AUTO.REC.LIFT.VALUES on a project: record, change a value, run with another.
#[test]
fn a_recording_survives_a_restart_and_its_values_can_be_bound() {
    let base = temp_dir("programs-record");
    let dir = new_project(&base);
    let mut t = open(&base, true);
    let none = || obj(&[]);
    assert!(refused(send(&mut t, "program.record_stop@1", none())).1.starts_with("not_recording"));
    group(&mut t, "before");
    let on = done(send(&mut t, "program.record_start@1", obj(&[("title", s("My macro"))])));
    assert_eq!(text(&on, "recording"), "active");
    assert!(refused(send(&mut t, "program.record_stop@1", none())).1.starts_with("range_empty"));
    assert!(refused(send(&mut t, "program.record_start@1", none())).1.starts_with("already_recording"));
    group(&mut t, "one");
    group(&mut t, "one");
    // The process ends here; the marks are in the journal.
    drop(t);
    let mut t = open(&base, true);
    group(&mut t, "undone");
    done(send(&mut t, "journal.undo@1", none()));
    done(send(&mut t, "program.record_pause@1", none()));
    group(&mut t, "paused");
    assert!(refused(send(&mut t, "program.record_pause@1", none())).1.starts_with("not_recording"));
    done(send(&mut t, "program.record_resume@1", none()));
    group(&mut t, "two");
    let made = done(send(&mut t, "program.record_stop@1", none()));
    assert!(refused(send(&mut t, "program.record_stop@1", none())).1.starts_with("not_recording"));
    group(&mut t, "after");
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    assert_eq!(made_names(&mut t, &id), ["one", "one", "two"]);

    let step = text(&items(&show(&mut t, &id, "command"))[0], "step_id");
    let lift = |digest: &str, name: &str| {
        obj(&[
            ("all_equal", CValue::Bool(true)),
            ("arg", s("name")),
            ("expected_digest", s(digest)),
            ("name", s(name)),
            ("program", s(&id)),
            ("step", s(&step)),
        ])
    };
    let lifted = done(send(&mut t, "program.lift_value@1", lift(&digest, "label")));
    let CValue::Obj(o) = &lifted else { panic!() };
    assert!(matches!(&o["rewritten"], CValue::Arr(a) if a.len() == 2));
    let digest = text(&lifted, "draft_digest");
    assert!(refused(send(&mut t, "program.lift_value@1", lift(&digest, "again"))).1.starts_with("not_a_literal"));
    assert_eq!(made_names(&mut t, &id), ["label", "label", "two"]);
    done(life(&mut t, "register", &id, &digest));
    assert!(refused(send(&mut t, "program.lift_value@1", lift(&digest, "again"))).1.starts_with("immutable"));
    done(life(&mut t, "release", &id, &digest));
    drop(t);

    let mut t = open(&base, false);
    let ran = |t: &mut Track, binding: CValue| {
        let ran = done(send(t, "program.run@1", obj(&[("binding", binding), ("program", s(&id))])));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        let (all, branch) = (entries(&dir), text(&ran, "branch"));
        let made = |e: &&(String, String, CValue)| e.0 == branch && e.1 == "project.create_group";
        all.iter().filter(made).map(|e| text(&e.2, "name")).collect::<Vec<_>>()
    };
    assert_eq!(ran(&mut t, obj(&[])), ["one", "one", "two"]);
    assert_eq!(ran(&mut t, obj(&[("label", s("part 2"))])), ["part 2", "part 2", "two"]);
}

/// D-080 for every command there is: whatever a command returns and wherever its events say it, a
/// later use of it is linked, and a use of anything else is refused by the conversion and, if the
/// links are cut afterwards, by the check. A command added to the registry is covered as it comes.
#[test]
fn no_registered_command_can_name_a_recorded_element_unnoticed() {
    use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
    use fid_program_rec::conv::{convert, Project, RecordedCommand};
    use fid_types::{Digest, SideEffect};
    let force = fid_registry_build::manifest_in_force(fid_registry_build::workspace_catalogue().unwrap()).unwrap();
    let manifest = fid_registry::Manifest::from_json(&force.export().bytes).unwrap();
    let writes = |d: &&fid_registry::CommandDef| matches!(d.side_effect, SideEffect::W1 | SideEffect::W2);
    let steps: Vec<_> =
        // No program holds the stage commands at all (D-099); `stage::unbound` refuses them. An answer to a
        // request and what only a window shows are no steps either, so nothing can follow from one.
        manifest.commands.values().filter(writes).filter(|d| {
            fid_program::check::run_may_issue(&d.id) && !fid_program::stage::STAGE_COMMANDS.contains(&d.id.as_str())
                && !fid_program::stage::VIEW_ONLY.contains(&d.id.as_str())
                && !d.id.starts_with("request.")
        }).collect();
    assert!(steps.len() > 100, "{}", steps.len());
    let made = "0190aaaa-0000-7000-8000-000000000001";
    let entry = |n: u8, d: &fid_registry::CommandDef, args: CValue, events: &str| {
        let CValue::Arr(events) = parse(events.as_bytes()).unwrap() else { panic!() };
        RecordedCommand {
            entry: Digest::from_bytes([n; 32]),
            principal: PrincipalRef { kind: PrincipalKind::Human, id: PrincipalId::new("p").unwrap() },
            command: d.id.clone(),
            major: d.major,
            class: d.side_effect,
            args,
            events,
        }
    };
    let program = fid_program::Uuid7::parse("0190d000-0000-7000-8000-000000000001").unwrap();
    let hash = |n: u8| Digest::from_bytes([n; 32]);
    // The check copies the manifest it is given, so each pair gets one with its two commands.
    let mut none = manifest.clone();
    none.commands.clear();
    let stage = fid_program::stage::RecordedStage { id: made.replace("aaaa", "dddd"), label: "Default".into() };
    let mut uses = 0;
    for (i, d) in steps.iter().enumerate() {
        // The events of one command, an argument of another; each command has both parts once.
        let maker = steps[(i + 1) % steps.len()];
        let mut pair = none.clone();
        for d in [*d, maker] {
            pair.commands.insert(fid_registry::CommandRef { id: d.id.clone(), major: d.major }, d.clone());
        }
        let events = format!(r#"[{{"body":{{"deep":[{{"x":1}},{{"outputs":["{made}"]}}]}},"type":"Made"}}]"#);
        let Some(CValue::Obj(params)) = field(&d.params_schema, "properties") else { continue };
        for name in params.keys() {
            // A file, or the name of one that the command writes: neither names an element.
            if fid_program::output::takes_placeholder(d, name) {
                continue;
            }
            let attach = d.id == "unc.propagate_commit";
            // The digest of the recorded part is not taken over: a step before it calculates that of the next one.
            if attach && name == "statement" {
                continue;
            }
            uses += 1;
            for value in [s(made), CValue::Arr(vec![obj(&[("of", s(made))])])] {
                let what = format!("{} makes, {}.{name} uses", maker.id, d.id);
                let used = entry(2, d, obj(&[(name.as_str(), value)]), "[]");
                let path = [entry(1, maker, obj(&[]), &events), used.clone()];
                let project =
                    Project { manifest: &pair, default_stage: &stage, place: &|_| None, digest: &|_, _, _| None };
                let run = |path: &[RecordedCommand], from| {
                    convert(path, (&hash(from), &hash(2)), None, &[], program, &project)
                };
                assert_eq!(run(&path, 2).unwrap_err().code(), "foreign_element", "{what}");
                assert_eq!(run(&[used], 2).unwrap_err().code(), "foreign_element", "{what}");
                let mut p = run(&path, 1).unwrap_or_else(|e| panic!("{what}: {e:?}")).program;
                let codes = |p: &fid_program::Program| -> Vec<&str> {
                    let bytes = p.to_canonical().unwrap();
                    let r = fid_program::check::check_program(&bytes, &pair, hash(0), force.catalogue());
                    let own = ["bad_links", "foreign_element", "element_not_ready"];
                    r.diagnostics.iter().map(|d| d.code).filter(|c| own.contains(c)).collect()
                };
                assert_eq!(codes(&p), Vec::<&str>::new(), "{what}");
                let links = p.meta.remove("recorded_elements").unwrap();
                assert!(field(&links, made).is_some(), "{what}");
                // That step names the same result.
                let named = if attach && ["result", "seed"].contains(&name.as_str()) { 2 } else { 1 };
                assert_eq!(codes(&p), vec!["foreign_element"; named], "{what}");
            }
        }
    }
    assert!(uses > 200, "{uses}");
}

/// A free text of a step command either is a name that `refs::NAMED` covers or is listed here as
/// one that finds no part's data by name: an ID its handler parses, an element of the alignment commands,
/// whose name means one with a value in the run's stage (`a_name_never_means_the_element_of_another_part`), a definition every run shares
/// (a characteristic, a plan, a template, a gauge), or plain content. A new parameter fails
/// until somebody looked at its handler.
#[test]
fn every_free_text_parameter_is_known() {
    const PLAIN: &str = "U a add alignment allowed_axes anchor angle_unit at b base basis binding bindings block body branch caption char characteristic chars chart_type clear clouds colour command coordinates coverage_p crop cursor dashboard dataset datums decision_outcome decision_rule def default_unit definition degenerate_area device dh dialect dof_locks drawing_number drawing_rev dw dx dy edge edges element entry_status evaluation_basis excluded exclusion_reason expect expected_digest face faces feature field file footer form format from gauge h head header height id inline inputs ir k key kind kinds label layout length_unit lower_deviation map margins matrix max measured members merge_angle merge_tolerance meshes method metric min min_area mode model mpe_table name nominal nominals note number orientation pairs parent_alignment part part_rev parts payload plan plane point_error_basis points ppap primary project project_id property qpid query radius reason record record_status reference reference_direction regions release remove rename repeat_header_rows report result revision revision_label role rule scale scale_factor scans secondary sections selection serial series set_alignment sheet size snapshot sort source source_software source_version statement subgroup suites surfaces symbol symmetry sync tag targets template tertiary title to tolerance translation unit until upper_deviation value values variant version vertices view_id viewport w width x x_label y y_label zone zone_grid";
    let force = fid_registry_build::manifest_in_force(fid_registry_build::workspace_catalogue().unwrap()).unwrap();
    let manifest = fid_registry::Manifest::from_json(&force.export().bytes).unwrap();
    let known: std::collections::BTreeSet<&str> =
        PLAIN.split_whitespace().chain(fid_program::refs::NAMED.iter().map(|n| n.0)).collect();
    let mut unknown = std::collections::BTreeSet::new();
    let held = |d: &&fid_registry::CommandDef| {
        fid_program::check::run_may_issue(&d.id) && !fid_program::stage::is_never(&d.id)
    };
    for d in manifest.commands.values().filter(held) {
        if !matches!(d.side_effect, fid_types::SideEffect::W1 | fid_types::SideEffect::W2) {
            continue;
        }
        let Some(CValue::Obj(params)) = field(&d.params_schema, "properties") else { continue };
        for (name, p) in params {
            let shown = String::from_utf8(fid_canon::to_canonical_bytes(&p).unwrap()).unwrap();
            let is_text = shown.contains("\"string\"") || !shown.contains("\"type\"");
            let closed = ["enum", "path_like", "x-ref"].iter().any(|k| field(&p, k).is_some())
                || shown.contains("[0-9a-f]{12}$");
            if is_text
                && !closed
                && !known.contains(name.as_str())
                && !known.contains(format!("{}.{name}", d.id).as_str())
            {
                unknown.insert(name);
            }
        }
    }
    let unknown: Vec<_> = unknown.into_iter().collect();
    assert!(unknown.is_empty(), "look at the handlers of {}", unknown.join(" "));
}

/// D-099: whoever wires a command says whether it keeps to the active stage. It is in one of the lists of
/// `fid_program::stage`, because somebody read its handler; the host refuses any other.
#[test]
fn every_wired_command_is_known_to_keep_to_the_stage() {
    let wired = fid_compose::Composition::workspace().unwrap().wired().unwrap();
    let issued = |c: &&str| fid_program::check::run_may_issue(c.split('@').next().unwrap());
    let unknown = |c: &&str| !fid_program::stage::is_known(c);
    let unknown: Vec<&str> = wired.iter().map(String::as_str).filter(issued).filter(unknown).collect();
    assert!(unknown.is_empty(), "read the handlers of {}", unknown.join(" "));
    // Another major is another handler.
    assert!(!fid_program::stage::is_known("geo.create_group@2") && !fid_program::stage::is_known("geo.create_group"));
}

fn field(v: &CValue, key: &str) -> Option<CValue> {
    if let CValue::Obj(o) = v {
        o.get(key).cloned()
    } else {
        None
    }
}

/// A command that this build only declares cannot run, so the check says so; and nor can one that
/// manages programs.
#[test]
fn a_step_this_build_cannot_run_is_a_check_error() {
    let base = temp_dir("programs-unwired");
    new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    for (command, code) in [("stats.compute_summary", "command_unavailable"), ("program.run", "command_not_allowed")] {
        let step = [("args", obj(&[])), ("command", s(command)), ("kind", s("invoke")), ("major", CValue::Num(1.0))];
        let more = [("at", s("main:0")), ("steps", CValue::Arr(vec![obj(&step)]))];
        let edited = done(edit(&mut t, "insert_steps", &id, &digest, &more));
        assert!(text_in(&edited, "diagnostics", "code").contains(&code.to_owned()), "{edited:?}");
        done(send(&mut t, "journal.undo@1", obj(&[])));
    }
}

/// With a released version and a changed open draft, a trial runs the draft, another run the
/// released version, and each answer says which.
#[test]
fn a_trial_runs_the_open_draft_and_says_so() {
    let base = temp_dir("programs-which");
    new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, first) = (text(&made, "program_id"), text(&made, "draft_digest"));
    done(life(&mut t, "register", &id, &first));
    done(life(&mut t, "release", &id, &first));
    done(life(&mut t, "open_draft", &id, &first));
    let changed = [("at", s("main:0")), ("steps", note("new"))];
    let draft = text(&done(edit(&mut t, "insert_steps", &id, &first, &changed)), "digest");
    for (trial, digest, version) in [(true, &draft, CValue::Null), (false, &first, CValue::Num(1.0))] {
        let ran = done(send(&mut t, "program.run@1", obj(&[("program", s(&id)), ("trial", CValue::Bool(trial))])));
        assert_eq!((text(&ran, "outcome"), &text(&ran, "program_digest")), ("succeeded".into(), digest));
        assert_eq!(field(&ran, "program_version"), Some(version));
    }
}

// ------------------------------------------------------------------ files of a recording (D-099, 13 and 14)

const WRITTEN: &str = "0190d000-0000-7000-8000-0000000000aa";
const MAPPED: &str = r#""meta":{"shared_elements":["root:in/map.json"],"title":"T"}"#;

/// A project with a results file of part 1 (0.0123) and one of part 2 (0.0345).
fn two_parts(name: &str) -> std::path::PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let map = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/res/csv/in/user_map.json");
    std::fs::copy(map, base.join("in/map.json")).unwrap();
    for (part, value) in [("part1", "0,0123"), ("part2", "0,0345")] {
        let rows = format!("characteristic_id;actual;unit\nC01;{value};mm\n");
        std::fs::write(base.join(format!("in/{part}.csv")), rows).unwrap();
    }
    base
}

/// The digest of a file.
fn held(base: &Path, file: &str) -> String {
    let bytes = std::fs::read(base.join(file)).unwrap();
    fid_types::Digest::from_bytes(fid_canon::digest_bytes(&bytes).0).as_str().to_owned()
}

fn written_step(n: u32) -> String {
    format!("0190d000-0000-7000-8000-{n:012}")
}

/// An import of `source`, an argument in its stored form.
fn importing(n: u32, source: &str) -> String {
    let id = written_step(n);
    let rest =
        r#""create_missing":{"literal":true},"map":{"literal":"root:in/map.json"},"source_software":{"literal":"C"}"#;
    format!(
        r#"{{"args":{{{rest},"source":{source}}},"command":"import.results_csv","kind":"invoke","major":1,"step_id":"{id}"}}"#
    )
}

fn exporting_to(n: u32, target: &str) -> String {
    let id = written_step(n);
    let args = format!(r#"{{"stages":{{"literal":"active"}},"target":{{"literal":"{target}"}}}}"#);
    format!(r#"{{"args":{args},"command":"export.results_aqdef","kind":"invoke","major":1,"step_id":"{id}"}}"#)
}

/// Imports a written program file, whose members after the ID are `doc`; the draft's digest.
/// The column map is shared, so the program says what it holds.
fn written(t: &mut Track, base: &Path, doc: &str) -> String {
    let shared = r#""shared_elements":["root:in/map.json"]"#;
    let pinned = || format!(r#"{shared},"shared_files":{{"root:in/map.json":"{}"}}"#, held(base, "in/map.json"));
    let doc = if doc.contains(shared) && !doc.contains("shared_files") {
        doc.replace(shared, &pinned())
    } else {
        doc.to_owned()
    };
    let file = format!(r#"{{"format":"fid-program","format_version":1,"program_id":"{WRITTEN}",{doc}}}"#);
    std::fs::write(base.join("in/prog.json"), file).unwrap();
    text(&go(t, "program.import_draft@1", &[("source", s("root:in/prog.json"))]).1, "draft_digest")
}

fn findings(t: &mut Track) -> Vec<String> {
    let checked = done(send(t, "program.check@1", obj(&[("program_id", s(WRITTEN))])));
    text_in(&checked, "diagnostics", "code")
}

fn try_out(t: &mut Track, digest: &str, more: &[(&str, CValue)]) -> Envelope {
    let own = [("program", s(WRITTEN)), ("program_digest", s(digest)), ("trial", CValue::Bool(true))];
    send(t, "program.run@1", obj(&[&own[..], more].concat()))
}

/// The one value in the file `o-<run>.dfq` of a run that succeeded.
fn measured(base: &Path, ran: Envelope) -> &'static str {
    let ran = done(ran);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let file = std::fs::read(base.join(format!("o-{}.dfq", text(&ran, "run_id")))).unwrap();
    let file = String::from_utf8_lossy(&file);
    match (file.contains("0.0123"), file.contains("0.0345")) {
        (true, false) => "part1",
        (false, true) => "part2",
        both => panic!("{both:?}: {file}"),
    }
}

fn input(file: &str) -> (&'static str, CValue) {
    ("inputs", obj(&[("input_1", s(&format!("root:in/{file}.csv")))]))
}

const OUT: &str = "root:work/o-{run}.dfq";
const INPUT_1: &str = r#"{"expr":"input_1"}"#;

fn file_param(name: &str, default: &str) -> String {
    format!(r#"{{"default":"root:in/{default}.csv","name":"{name}","required":true,"type":"data_handle"}}"#)
}

/// Fourth review, F1: the recorded file reached the subroutine and nothing asked for this part's.
#[test]
fn a_file_written_into_a_call_is_refused() {
    let base = two_parts("programs-call-file");
    let mut t = open(&base, true);
    let doc = |params: &str, arg: &str| {
        let sub = format!(
            r#"{{"body":[{}],"name":"sb","params":[{{"name":"f","type":"element<data_handle>"}}]}}"#,
            importing(1, r#"{"expr":"f"}"#)
        );
        let call =
            format!(r#"{{"args":{{"f":{arg}}},"kind":"call","step_id":"{}","subroutine":"sb"}}"#, written_step(2));
        let main = format!("{call},{}", exporting_to(3, OUT));
        format!(r#"{MAPPED},"params":[{params}],"variables":[],"subroutines":[{sub}],"main":[{main}]"#)
    };
    let digest = written(&mut t, &base, &doc("", r#"{"literal":"root:in/part1.csv"}"#));
    assert_eq!(findings(&mut t), ["file_in_call"]);
    for more in [&[][..], &[RECORDED]] {
        let (_, why) = refused(try_out(&mut t, &digest, more));
        assert!(why.starts_with("file_in_call") && why.contains("f of step"), "{why}");
    }
    drop(t);
    // As a parameter of the program it is asked for, and followed into the subroutine.
    let base = two_parts("programs-call-param");
    let mut t = open(&base, true);
    let digest = written(&mut t, &base, &doc(&file_param("input_1", "part1"), INPUT_1));
    assert_eq!(findings(&mut t), Vec::<String>::new());
    assert!(refused(try_out(&mut t, &digest, &[])).1.starts_with("recorded_input"));
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[input("part2")])), "part2");
}

/// F3: a link in the program is a claim. Another file name shows in the check, another folder when
/// the run is prepared.
#[test]
fn a_link_between_other_files_does_not_hide_a_recorded_file() {
    for (written_to, read, found) in
        [("root:work/z-{run}.dfq", "part1.csv", &["stale_file"][..]), ("root:work/part1.csv", "part1.csv", &[])]
    {
        let base = two_parts("programs-forged-link");
        let mut t = open(&base, true);
        let link = format!(
            r#""recorded_files":{{"root:in/{read}":{{"param":"target","step":"{}","target":"{written_to}"}}}}"#,
            written_step(3)
        );
        let doc = |target: &str| {
            let main = [
                importing(2, INPUT_1),
                exporting_to(3, target),
                importing(1, &format!(r#"{{"literal":"root:in/{read}"}}"#)),
                exporting_to(4, OUT),
            ];
            let meta = format!(r#""meta":{{{link},"shared_elements":["root:in/map.json"],"title":"T"}}"#);
            let param = file_param("input_1", "part2");
            format!(r#"{meta},"params":[{param}],"variables":[],"subroutines":[],"main":[{}]"#, main.join(","))
        };
        let digest = written(&mut t, &base, &doc(written_to));
        assert!(found.iter().all(|f| findings(&mut t).contains(&(*f).to_owned())));
        let (_, why) = refused(try_out(&mut t, &digest, &[input("part2")]));
        assert!(why.starts_with("recorded_input") && why.contains("part1.csv"), "{why}");
    }
}

/// F4: a variant says which part of the family it is, and the caller which file. In a batch too.
#[test]
fn a_variant_runs_on_the_file_of_a_part() {
    let base = two_parts("programs-variant-file");
    let mut t = open(&base, true);
    let lab = r#"{"default":"a","name":"lab","required":true,"type":"string"}"#;
    let own = r#"{"binding":{"input_1":"root:in/part2.csv","lab":"c"},"name":"W"}"#;
    let doc = format!(
        r#"{MAPPED},"params":[{},{lab}],"variants":[{{"binding":{{"lab":"b"}},"name":"V"}},{own}],"variables":[],"subroutines":[],"main":[{},{}]"#,
        file_param("input_1", "part1"),
        importing(1, INPUT_1),
        exporting_to(3, OUT)
    );
    let digest = written(&mut t, &base, &doc);
    let v = ("variant", s("V"));
    assert!(refused(try_out(&mut t, &digest, std::slice::from_ref(&v))).1.starts_with("recorded_input"));
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[v.clone(), input("part2")])), "part2");
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[v.clone(), input("part2"), RECORDED])), "part2");
    let bound = ("binding", obj(&[("input_1", s("root:in/part2.csv"))]));
    let (_, why) = refused(try_out(&mut t, &digest, &[v.clone(), bound]));
    assert!(why.contains("a variant or a binding"), "a binding is the whole binding: {why}");
    // What the variant names itself stays.
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[("variant", s("W"))])), "part2");
    let (_, why) = refused(try_out(&mut t, &digest, &[("variant", s("W")), input("part1")]));
    assert!(why.contains("is not the file"), "{why}");
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let row = |v: &str, more: &[(&str, CValue)]| obj(&[&[("variant", s(v))][..], more].concat());
    let rows = CValue::Arr(vec![row("V", &[input("part2")]), row("W", &[])]);
    let ran = done(send(&mut t, "program.run_batch@1", obj(&[("bindings", rows), ("program", s(WRITTEN))])));
    assert_eq!(states(&ran), ["succeeded"; 2], "{ran:?}");
    for (_, run, _) in batch_rows(&ran) {
        let file = std::fs::read(base.join(format!("o-{}.dfq", run.unwrap()))).unwrap();
        assert!(String::from_utf8_lossy(&file).contains("0.0345"));
    }
}

/// F5: the later step reads through a link to the folder, and it is still the file of the run.
#[cfg(unix)]
#[test]
fn a_file_is_followed_through_a_link_to_its_folder() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf");
    let base = temp_dir("programs-linked-folder");
    new_project(&base);
    std::fs::create_dir_all(base.join("in/real")).unwrap();
    std::os::unix::fs::symlink(base.join("in/real"), base.join("in/link")).unwrap();
    for (from, to) in [("cube_mm", "part1"), ("cube_inch", "part2")] {
        std::fs::copy(fixtures.join(format!("{from}.3mf")), base.join(format!("in/{to}.3mf"))).unwrap();
    }
    let mut t = open(&base, true);
    let export = |mesh: &str, file: &str| [("meshes", s(mesh)), ("target", s(file))];
    let (from, _) = go(&mut t, "import.mesh_3mf@1", &[("source", s("root:in/part1.3mf"))]);
    let first = meshes(&mut t);
    go(&mut t, "export.mesh_3mf@1", &export(&first[0], "root:work/in/real/tmp.3mf"));
    go(&mut t, "import.mesh_3mf@1", &[("source", s("root:in/link/tmp.3mf"))]);
    let second = meshes(&mut t).into_iter().find(|m| !first.contains(m)).unwrap();
    let (to, _) = go(&mut t, "export.mesh_3mf@1", &export(&second, "root:work/final.3mf"));
    let (id, digest) = program_of(&mut t, &from, &to, &[]);
    let digest = lifted(&mut t, &id, &digest);
    let ran = trial(&mut t, &id, &digest, &[("inputs", obj(&[("input_1", s("root:in/part2.3mf"))]))]);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let made = std::fs::read(base.join(format!("final-{}.3mf", text(&ran, "run_id")))).unwrap();
    assert!(made != std::fs::read(base.join("final.3mf")).unwrap(), "the recorded part came out");
}

/// F2: a file beside a folder export may be the part's own, so nobody is told to share it. A file
/// deeper down is none of the export's.
#[test]
fn a_file_in_a_folder_a_step_writes_into_is_refused_in_plain_words() {
    let base = two_parts("programs-folder-beside");
    let mapped = std::fs::read_to_string(base.join("in/map.json")).unwrap();
    let part = r#""columns": [{"field":"part_id","header":"part","required":true},"#;
    std::fs::write(base.join("in/map.json"), mapped.replace(r#""columns": ["#, part)).unwrap();
    std::fs::create_dir_all(base.join("in/deep")).unwrap();
    for (file, id) in [("part1", "C01"), ("second", "C02"), ("deep/third", "C03")] {
        let rows = format!("characteristic_id;actual;unit;part\n{id};0,0123;mm;P1\n");
        std::fs::write(base.join(format!("in/{file}.csv")), rows).unwrap();
    }
    let mut t = open(&base, true);
    let import = |file: &str| {
        let file = s(&format!("root:in/{file}.csv"));
        let map = ("map", s("root:in/map.json"));
        [("create_missing", CValue::Bool(true)), map, ("source", file), ("source_software", s("C"))]
    };
    let (from, _) = go(&mut t, "import.results_csv@1", &import("part1"));
    go(&mut t, "export.results_piweb@1", &[("stages", s("active")), ("target_dir", s("root:work/in"))]);
    let (deeper, _) = go(&mut t, "import.results_csv@1", &import("deep/third"));
    let (beside, _) = go(&mut t, "import.results_csv@1", &import("second"));
    let convert = |to: &str| {
        let shared = CValue::Arr(vec![s("root:in/map.json")]);
        obj(&[("from", s(&from)), ("shared", shared), ("to", s(to))])
    };
    let (_, why) = refused(send(&mut t, "program.from_journal@1", convert(&beside)));
    assert!(why.starts_with("foreign_element: a step writes into the folder of root:in/second.csv"), "{why}");
    done(send(&mut t, "program.from_journal@1", convert(&deeper)));
}

/// F7 and F9: a name with the serial is not lifted, a default nobody reads is not asked for, and a
/// text that happens to be the stage's label is only a text.
#[test]
fn what_is_no_recorded_file_stops_no_run() {
    let base = two_parts("programs-serial-input");
    std::fs::copy(base.join("in/part2.csv"), base.join("in/SN2.csv")).unwrap();
    let mut t = open(&base, true);
    let source = r#"{"literal":"root:in/{serial}.csv"}"#;
    let main = format!("{},{}", importing(1, source), exporting_to(3, OUT));
    let doc = format!(r#"{MAPPED},"params":[],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let digest = lifted(&mut t, WRITTEN, &digest);
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[("serial", s("SN2"))])), "part2");
    assert!(refused(try_out(&mut t, &digest, &[])).1.starts_with("serial_missing"));
    drop(t);

    let base = two_parts("programs-unused-default");
    let mut t = open(&base, true);
    let lab = r#"{"default":"a","name":"lab","required":true,"type":"string"}"#;
    let params = format!("{},{},{lab}", file_param("old", "part1"), file_param("input_1", "part1"));
    let stage = format!(r#""recorded_stage":{{"id":"{}","label":"P1"}}"#, written_step(77));
    let meta = format!(r#""meta":{{{stage},"shared_elements":["root:in/map.json"],"title":"T"}}"#);
    let export = exporting_to(3, OUT).replace("\"active\"", "\"P1\"");
    let main = format!("{},{export}", importing(1, INPUT_1));
    let doc = format!(r#"{meta},"params":[{params}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let binding = ("binding", obj(&[("input_1", s("root:in/part2.csv")), ("lab", s("P1"))]));
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[binding])), "part2");
}

/// F6: coordinates in a step are every run's. Nobody but a person knows whether they are nominal.
#[test]
fn coordinates_written_into_a_step_are_pointed_out() {
    let base = temp_dir("programs-typed-points");
    new_project(&base);
    let mut t = open(&base, true);
    let points = [("name", s("P")), ("coordinates", s("0 0 0; 1 0 0; 0 1 0")), ("unit", s("mm"))];
    let (from, _) = go(&mut t, "geo.create_point_set@1", &points);
    let (id, _) = program_of(&mut t, &from, &from, &[]);
    let checked = done(send(&mut t, "program.check@1", obj(&[("program_id", s(&id))])));
    assert_eq!(field(&checked, "passed"), Some(CValue::Bool(true)));
    assert_eq!(text_in(&checked, "diagnostics", "code"), ["recorded_data"]);
}

/// F8: a script that only reorders the parameters changed the header, and the answer says how.
#[test]
fn a_new_order_of_the_parameters_is_shown() {
    let base = temp_dir("programs-order");
    new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let mut t = open(&base, true);
    let param = |n: &str| format!(r#"{{"default":"x","name":"{n}","required":true,"type":"string"}}"#);
    let doc = |a: &str, b: &str| {
        let main = exporting_to(3, OUT);
        let params = format!("{},{}", param(a), param(b));
        format!(r#""meta":{{"title":"T"}},"params":[{params}],"variables":[],"subroutines":[],"main":[{main}]"#)
    };
    let digest = written(&mut t, &base, &doc("a", "b"));
    drop(t);
    let mut t = open(&base, false);
    let file = format!(r#"{{"format":"fid-program","format_version":1,"program_id":"{WRITTEN}",{}}}"#, doc("b", "a"));
    std::fs::write(base.join("in/prog.json"), file).unwrap();
    go(&mut t, "program.import_draft@1", &[("expected_digest", s(&digest)), ("source", s("root:in/prog.json"))]);
    let shown = field(&show(&mut t, WRITTEN, "command"), "unadopted").unwrap();
    assert_eq!(
        (text_in(&shown, "changes", "change"), text_in(&shown, "changes", "what")),
        (vec!["order".into()], vec!["parameter".into()])
    );
}

/// F11: a step that reads or writes files names each in a `path_like` parameter, or no run can tell
/// the recorded part's file from its own. Those here are known not to; a new one fails.
#[test]
fn every_file_parameter_is_declared() {
    // It is not lifted, listed as `recorded_input` or followed. `fill_form` takes only the form that
    // was imported, by its digest.
    const KNOWN: [&str; 1] = ["migrate.fill_form.form"];
    let later = |_: &str| fid_program::stage::Given::Later;
    let force = fid_registry_build::manifest_in_force(fid_registry_build::workspace_catalogue().unwrap()).unwrap();
    let manifest = fid_registry::Manifest::from_json(&force.export().bytes).unwrap();
    let (mut found, mut nameless) = (Vec::new(), Vec::new());
    for d in manifest.commands.values().filter(|d| fid_program::check::run_may_issue(&d.id)) {
        let Some(CValue::Obj(params)) = field(&d.params_schema, "properties") else { continue };
        if fid_program::stage::unbound(&d.id, &later).is_some() {
            continue; // no program holds it
        }
        // Whoever says that a command works on files says which parameter has them.
        if d.fs_effect != fid_registry::FsEffect::None && !params.values().any(|p| field(p, "path_like").is_some()) {
            nameless.push(d.id.clone());
        }
        for (name, p) in params {
            let described = field(&p, "description").map(|d| format!("{d:?}")).unwrap_or_default();
            let like = ["file", "form"].contains(&name.as_str()) || described.contains("root:");
            let is_text = field(&p, "type") == Some(s("string"));
            if like && is_text && field(&p, "path_like").is_none() && field(&p, "enum").is_none() {
                found.push(format!("{}.{name}", d.id));
            }
        }
    }
    assert_eq!(found, KNOWN);
    assert!(nameless.iter().all(|c| KNOWN.iter().any(|k| k.starts_with(&format!("{c}.")))), "{nameless:?}");
}

/// D-099, 14: only a file that says how to read others is shared, with what it holds, and whoever
/// checks, releases or reads a run sees which it is.
#[test]
fn a_shared_file_is_fixed_and_never_the_file_of_a_part() {
    let base = two_parts("programs-shared-file");
    let dir = base.join("p");
    let mut t = open(&base, true);
    let import = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("C")),
    ];
    let (from, _) = go(&mut t, "import.results_csv@1", &import);
    let (to, _) = go(&mut t, "export.results_aqdef@1", &[("stages", s("active")), ("target", s("root:work/o.dfq"))]);
    let convert = |shared: &[&str]| {
        let shared = CValue::Arr(shared.iter().map(|f| s(f)).collect());
        obj(&[("from", s(&from)), ("shared", shared), ("to", s(&to))])
    };
    let part = convert(&["root:in/map.json", "root:in/part1.csv"]);
    let (_, why) = refused(send(&mut t, "program.from_journal@1", part));
    assert!(why.starts_with("not_shareable: root:in/part1.csv"), "{why}");
    let made = done(send(&mut t, "program.from_journal@1", convert(&["root:in/map.json"])));
    let id = text(&made, "program_id");
    let digest = lifted(&mut t, &id, &text(&made, "draft_digest"));
    let map = held(&base, "in/map.json");
    let shares = obj(&[("root:in/map.json", s(&map))]);
    let checked = done(send(&mut t, "program.check@1", obj(&[("program_id", s(&id))])));
    assert_eq!(field(&checked, "shared_files"), Some(shares.clone()));
    done(life(&mut t, "register", &id, &digest));
    let out = done(life(&mut t, "release", &id, &digest));
    assert_eq!(field(&out, "shared_files"), Some(CValue::Arr(vec![s(&format!("root:in/map.json {map}"))])));
    drop(t);
    let mut t = open(&base, false);
    let ask = obj(&[input("part2"), ("program", s(&id))]);
    let ran = done(send(&mut t, "program.run@1", ask.clone()));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    assert_eq!(field(&started(&dir, &text(&ran, "branch")), "shared_files"), Some(shares));
    // Another column map would read other columns, so nothing starts.
    let changed = std::fs::read_to_string(base.join("in/map.json")).unwrap() + "\n";
    std::fs::write(base.join("in/map.json"), changed).unwrap();
    let count = entries(&dir).len();
    let (_, why) = refused(send(&mut t, "program.run@1", ask));
    assert!(why.starts_with("shared_file_changed: root:in/map.json"), "{why}");
    let row = CValue::Arr(vec![obj(&[input("part2")])]);
    let batch = obj(&[("bindings", row), ("program", s(&id))]);
    assert!(refused(send(&mut t, "program.run_batch@1", batch)).1.contains("shared_file_changed"));
    // The operator is told before the part is clamped.
    let list = done(send(&mut t, "program.list_operator_programs@1", obj(&[])));
    let Some(CValue::Arr(listed)) = field(&list, "programs") else { panic!() };
    assert_eq!(text_at(&listed[0], &["blocked", "code"]).unwrap(), "precondition/false: shared_file_changed");
    assert!(text_at(&listed[0], &["blocked", "text"]).unwrap().contains("root:in/map.json"));
    let shown = choices(&list).unwrap();
    assert!(matches!(select(&shown[0], &shown), Err(fid_kiosk::progpick::PickError::Blocked(_))));
    assert_eq!(entries(&dir).len(), count);
    // One that is gone is named too, and the list is there all the same.
    std::fs::remove_file(base.join("in/map.json")).unwrap();
    let list = done(send(&mut t, "program.list_operator_programs@1", obj(&[])));
    let Some(CValue::Arr(listed)) = field(&list, "programs") else { panic!() };
    assert_eq!(text_at(&listed[0], &["blocked", "code"]).unwrap(), "precondition/false: input_unreadable");
    assert!(text_at(&listed[0], &["blocked", "text"]).unwrap().contains("root:in/map.json"), "{listed:?}");
}

/// The run record in the first entry of a run's branch.
fn started(dir: &Path, branch: &str) -> CValue {
    let store = fid_store::Store::open(dir, OpenMode::Read).unwrap();
    let mut first = None;
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        if e.header().branch == branch && first.is_none() {
            first = Some(e.payload().values[&fid_journal::Field::Events].clone());
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    let Some(CValue::Arr(events)) = first else { panic!("no entry on {branch}") };
    field(&events[0], "body").and_then(|b| field(&b, "record")).unwrap()
}

/// The same for a program somebody wrote: the check says it, and a run without a check too.
#[test]
fn a_written_program_shares_no_file_of_a_part_and_none_without_its_digest() {
    let main = format!("{},{}", importing(1, r#"{"literal":"root:in/part1.csv"}"#), exporting_to(3, OUT));
    for (shared, pins, code) in [
        (r#""root:in/map.json","root:in/part1.csv""#, &["map.json", "part1.csv"][..], "not_shareable"),
        (r#""root:in/map.json""#, &[], "unpinned_file"),
    ] {
        let base = two_parts("programs-shared-written");
        let mut t = open(&base, true);
        let pins: Vec<String> =
            pins.iter().map(|f| format!(r#""root:in/{f}":"{}""#, held(&base, &format!("in/{f}")))).collect();
        let meta =
            format!(r#""meta":{{"shared_elements":[{shared}],"shared_files":{{{}}},"title":"T"}}"#, pins.join(","));
        let doc = format!(r#"{meta},"params":[],"variables":[],"subroutines":[],"main":[{main}]"#);
        let digest = written(&mut t, &base, &doc);
        assert_eq!(findings(&mut t), [code]);
        let (_, why) = refused(try_out(&mut t, &digest, &[RECORDED]));
        assert!(why.starts_with(code), "{why}");
    }
    // A shared file as the default of a parameter is still one part's.
    let base = two_parts("programs-shared-default");
    let mut t = open(&base, true);
    let doc = format!(
        r#""meta":{{"shared_elements":["root:in/map.json","root:in/part1.csv"],"shared_files":{{"root:in/map.json":"{}"}},"title":"T"}},"params":[{}],"variables":[],"subroutines":[],"main":[{},{}]"#,
        held(&base, "in/map.json"),
        file_param("input_1", "part1"),
        importing(1, INPUT_1),
        exporting_to(3, OUT)
    );
    let digest = written(&mut t, &base, &doc);
    assert!(refused(try_out(&mut t, &digest, &[])).1.starts_with("recorded_input"));
}

/// D-099, 14: a variant that names the recorded file does not make it this part's.
#[test]
fn a_recorded_file_in_a_variant_is_asked_for() {
    let base = two_parts("programs-variant-recorded");
    let mut t = open(&base, true);
    let own = r#"{"binding":{"input_1":"root:in/part1.csv"},"name":"V"}"#;
    let doc = format!(
        r#"{MAPPED},"params":[{}],"variants":[{own}],"variables":[],"subroutines":[],"main":[{},{}]"#,
        file_param("input_1", "part1"),
        importing(1, INPUT_1),
        exporting_to(3, OUT)
    );
    let digest = written(&mut t, &base, &doc);
    let v = ("variant", s("V"));
    let (_, why) = refused(try_out(&mut t, &digest, std::slice::from_ref(&v)));
    assert!(why.starts_with("recorded_input") && why.contains("from the variant"), "{why}");
    // Named by the caller, or allowed.
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[v.clone(), input("part1")])), "part1");
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[v, RECORDED])), "part1");
}

/// D-099, 4 and 8: neither the caller nor the operator brings another part's stage or result in.
#[test]
fn an_operator_names_no_other_stage_and_a_caller_no_recorded_result() {
    let base = two_parts("programs-operator-stage");
    let mut t = open(&base, true);
    let import = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("C")),
    ];
    go(&mut t, "import.results_csv@1", &import);
    let CValue::Obj(all) = done(send(&mut t, "project.list_elements@1", obj(&[]))) else { panic!() };
    let CValue::Arr(all) = &all["elements"] else { panic!() };
    let result = all.iter().find(|e| text(e, "type") == "results.transcribed_result").unwrap();
    let (element, stage) = (text(result, "id"), text(result, "stage"));

    let step = |n: u32, command: &str, args: &str| {
        let id = written_step(n);
        format!(r#"{{"args":{{{args}}},"command":"{command}","kind":"invoke","major":1,"step_id":"{id}"}}"#)
    };
    let rename = step(1, "project.rename_element", r#""id":{"expr":"el"},"name":{"literal":"R"}"#);
    let el = r#"{"name":"el","required":true,"type":"string"}"#;
    let main = format!("{rename},{}", exporting_to(3, OUT));
    let doc = format!(r#""meta":{{"title":"T"}},"params":[{el}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let binding = ("binding", obj(&[("el", s(&element))]));
    let (_, why) = refused(try_out(&mut t, &digest, &[binding]));
    assert!(why.starts_with("not_shareable"), "{why}");
    done(send(&mut t, "journal.undo@1", obj(&[])));

    let field_of = |n: &str| format!(r#"{{"label":"{n}","name":"{n}","response":"text"}}"#);
    let ask = format!(
        r#"{{"descriptor":{{"fields":[{},{}],"format":"operator-v1","prompt":"Which?"}},"kind":"operator","step_id":"{}"}}"#,
        field_of("which"),
        field_of("place"),
        written_step(1)
    );
    let look = step(2, "project.show_value", r#""id":{"expr":"which"},"stage":{"expr":"place"}"#);
    let variables = r#"{"name":"which","type":"string"},{"name":"place","type":"string"}"#;
    let doc = format!(
        r#""meta":{{"title":"T"}},"params":[],"variables":[{variables}],"subroutines":[],"main":[{ask},{look}]"#
    );
    let digest = written(&mut t, &base, &doc);
    drop(t);
    let answers = vec![obj(&[("place", s(&stage)), ("which", s(&element))])];
    let (mut t, _) = open_desk(&base, true, Script { answers, ..Script::default() });
    let ran = done(try_out(&mut t, &digest, &[]));
    assert_eq!(failure(&ran), "foreign_element", "{ran:?}");
    assert!(format!("{ran:?}").contains("is a stage the program does not share"), "{ran:?}");
}

/// Decision D-125, 11: an entry was cut off after it wrote its file, and somebody has edited that since. The file
/// stays as it is, and the part is measured again beside it.
#[test]
fn a_file_that_somebody_edited_stops_no_entry() {
    let base = two_parts("programs-batch-in-the-way");
    let mut t = open(&base, true);
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, "root:work/{serial}.dfq"));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    drop(t);
    let row = |serial: &str| obj(&[input("part2"), ("serial", s(serial))]);
    let rows = CValue::Arr(["A", "B", "C"].map(row).to_vec());
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(2), ..Script::default() });
    let first = done(send(&mut t, "program.run_batch@1", obj(&[("bindings", rows), ("program", s(WRITTEN))])));
    assert_eq!(states(&first), ["cancelled", "pending", "pending"]);
    assert!(base.join("A.dfq").exists());
    drop(t);
    std::fs::write(base.join("A.dfq"), "edited by somebody").unwrap();
    let mut t = open(&base, false);
    let second = done(send(&mut t, "program.resume_batch@1", obj(&[])));
    assert_eq!(states(&second), ["succeeded"; 3]);
    assert_eq!(std::fs::read(base.join("A.dfq")).unwrap(), b"edited by somebody");
    let files = std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
    assert_eq!(files.filter(|f| f.starts_with("A-resumed-")).count(), 1);
    assert!(refused(send(&mut t, "program.resume_batch@1", obj(&[]))).1.starts_with("batch_complete"));
}

/// A default nobody reads is no input, even when its file is gone; and a parameter has no
/// placeholder, or the run would record another file than it reads.
#[test]
fn a_run_opens_and_records_only_what_it_reads() {
    let base = two_parts("programs-only-inputs");
    let mut t = open(&base, true);
    let doc = |params: &str| {
        let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, OUT));
        format!(r#"{MAPPED},"params":[{params}],"variables":[],"subroutines":[],"main":[{main}]"#)
    };
    let params = format!("{},{}", file_param("old", "part1"), file_param("input_1", "part1"));
    let digest = written(&mut t, &base, &doc(&params));
    std::fs::remove_file(base.join("in/part1.csv")).unwrap();
    let ran = done(try_out(&mut t, &digest, &[input("part2")]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let CValue::Obj(inputs) = field(&started(&base.join("p"), &text(&ran, "branch")), "inputs").unwrap() else {
        panic!()
    };
    assert_eq!(inputs.keys().collect::<Vec<_>>(), ["input_1"]);
    drop(t);

    let base = two_parts("programs-placeholder-input");
    std::fs::copy(base.join("in/part1.csv"), base.join("in/{serial}.csv")).unwrap();
    let mut t = open(&base, true);
    let digest = written(&mut t, &base, &doc(&file_param("input_1", "{serial}")));
    let serial = ("serial", s("part2"));
    for more in [&[serial.clone()][..], &[serial.clone(), input("{serial}")], &[serial, RECORDED]] {
        assert!(refused(try_out(&mut t, &digest, more)).1.starts_with("placeholder_input: input_1"));
    }
}

/// The review's case: a parameter whose default is also what an earlier step writes.
#[test]
fn a_default_is_asked_for_even_if_a_link_names_it() {
    let base = two_parts("programs-linked-default");
    let mut t = open(&base, true);
    let link = format!(
        r#""recorded_files":{{"root:in/part1.csv":{{"param":"target","step":"{}","target":"root:work/part1.csv"}}}}"#,
        written_step(3)
    );
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, OUT));
    let doc = format!(
        r#""meta":{{{link},"shared_elements":["root:in/map.json"],"title":"T"}},"params":[{}],"variables":[],"subroutines":[],"main":[{main}]"#,
        file_param("input_1", "part1")
    );
    let digest = written(&mut t, &base, &doc);
    assert!(findings(&mut t).contains(&"stale_file".to_owned()));
    assert!(refused(try_out(&mut t, &digest, &[])).1.starts_with("recorded_input"));
}

/// The operator's list says which files a part needs, and what the kiosk hands on starts the run.
#[test]
fn an_operator_runs_a_part_with_its_file_and_serial() {
    let base = two_parts("programs-kiosk-part");
    let mut t = open(&base, true);
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, OUT));
    let params = format!("{},{}", file_param("old", "part1"), file_param("input_1", "part1"));
    let doc = format!(r#"{MAPPED},"params":[{params}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let shown = choices(&done(send(&mut t, "program.list_operator_programs@1", obj(&[])))).unwrap();
    assert_eq!(shown[0].files, ["input_1"]);
    let files = [("input_1".to_string(), "root:in/part2.csv".to_string())].into();
    let ask = shown[0].run_params(None, Some("SN-7"), &files, &Default::default()).unwrap();
    let ran = send(&mut t, "program.run@1", ask);
    assert_eq!(text(&started(&base.join("p"), &text(&done(ran.clone()), "branch")), "serial"), "SN-7");
    assert_eq!(measured(&base, ran), "part2");
}

/// Fifth review: what the run recorded at its start is what the steps read, or it stops. An operator
/// step in between can take hours.
#[test]
fn a_file_that_changes_during_the_run_stops_it() {
    let group = |n: u32| {
        let id = written_step(n);
        let args = r#"{"name":{"literal":"G"}}"#;
        format!(r#"{{"args":{args},"command":"project.create_group","kind":"invoke","major":1,"step_id":"{id}"}}"#)
    };
    for (file, code) in [("in/map.json", "shared_file_changed"), ("in/part2.csv", "input_changed")] {
        let base = two_parts("programs-changed-file");
        let mut t = open(&base, true);
        let main = [group(5), importing(1, INPUT_1), exporting_to(3, OUT)].join(",");
        let param = file_param("input_1", "part1");
        let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
        let digest = written(&mut t, &base, &doc);
        drop(t);
        let was = std::fs::read_to_string(base.join(file)).unwrap();
        let other = was.clone() + "\n";
        let change_at = Some((1, base.join(file), other));
        let (mut t, _) = open_desk(&base, true, Script { change_at, ..Script::default() });
        let ran = done(try_out(&mut t, &digest, &[input("part2")]));
        assert_eq!(failure(&ran), code, "{ran:?}");
        let kept = ["program.run", "project.create_group", "project.finalise_run"];
        assert_eq!(on(&entries(&base.join("p")), &text(&ran, "branch")), kept);
        drop(t);

        // A file that is gone has changed too, and the answer says which one it is.
        std::fs::write(base.join(file), was).unwrap();
        let gone_at = Some((1, base.join(file)));
        let (mut t, _) = open_desk(&base, true, Script { gone_at, ..Script::default() });
        let ran = done(try_out(&mut t, &digest, &[input("part2")]));
        assert_eq!(failure(&ran), code, "{ran:?}");
        assert!(format!("{ran:?}").contains(&format!("root:{file} cannot be read any more")), "{ran:?}");
    }
}

/// A file that a step names as it is, run with `use_recorded_inputs`, is a file of the run like any other:
/// it is in the record, and one that changes during the run stops it.
#[test]
fn a_file_written_into_a_step_is_recorded_and_held() {
    let base = two_parts("programs-literal-file");
    let mut t = open(&base, true);
    let group = format!(
        r#"{{"args":{{"name":{{"literal":"G"}}}},"command":"project.create_group","kind":"invoke","major":1,"step_id":"{}"}}"#,
        written_step(5)
    );
    let main = [group, importing(1, r#"{"literal":"root:in/part1.csv"}"#), exporting_to(3, OUT)].join(",");
    let doc = format!(r#"{MAPPED},"params":[],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let was = held(&base, "in/part1.csv");
    let ran = done(try_out(&mut t, &digest, &[RECORDED]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let files = |ran: &CValue| {
        let started = started(&base.join("p"), &text(ran, "branch"));
        text_at(&started, &["step_files", "root:in/part1.csv"])
    };
    assert_eq!(files(&ran), Some(was.clone()));
    drop(t);

    let other = std::fs::read_to_string(base.join("in/part2.csv")).unwrap();
    let change_at = Some((1, base.join("in/part1.csv"), other));
    let (mut t, _) = open_desk(&base, true, Script { change_at, ..Script::default() });
    let ran = done(try_out(&mut t, &digest, &[RECORDED]));
    assert_eq!(failure(&ran), "input_changed", "{ran:?}");
    assert_eq!(files(&ran), Some(was));
}

/// A list of files names files that the program does not. The outcome of the run says which they were and
/// what they held.
#[test]
fn a_run_says_which_files_a_list_made_it_read() {
    let base = two_parts("programs-listed-files");
    for name in ["stl.toml", "cube_ascii.stl", "cube_binary.stl", "short.stl"] {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/corp/score").join(name);
        std::fs::copy(from, base.join("in").join(name)).unwrap();
    }
    let mut t = open(&base, true);
    let step = format!(
        r#"{{"args":{{"manifest":{{"literal":"root:in/stl.toml"}}}},"command":"import.score_fidelity","kind":"invoke","major":1,"step_id":"{}"}}"#,
        written_step(1)
    );
    let doc = format!(r#""meta":{{"title":"T"}},"params":[],"variables":[],"subroutines":[],"main":[{step}]"#);
    let digest = written(&mut t, &base, &doc);
    let ran = done(try_out(&mut t, &digest, &[RECORDED]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let listed = field(&ran, "unrecorded_files").unwrap();
    assert_eq!(text_in(&ran, "warnings", "code"), ["unrecorded_files"], "{ran:?}");
    let CValue::Arr(files) = &listed else { panic!() };
    let found: Vec<_> = files.iter().map(|f| (text(f, "handle"), text(f, "digest"), text(f, "step"))).collect();
    let own = |name: &str| (format!("root:in/{name}"), held(&base, &format!("in/{name}")), written_step(1));
    assert_eq!(found, ["cube_ascii.stl", "cube_binary.stl", "short.stl"].map(own));
    // The journal has the same, in the outcome.
    let all = entries(&base.join("p"));
    let last = all.iter().rfind(|e| e.1 == "project.finalise_run").unwrap();
    assert_eq!(field(&last.2, "unrecorded_files"), Some(listed));
    // The list itself is a file of the run.
    let record = started(&base.join("p"), &text(&ran, "branch"));
    assert_eq!(text_at(&record, &["step_files", "root:in/stl.toml"]), Some(held(&base, "in/stl.toml")));
    // A batch says it for each row.
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let rows = CValue::Arr(vec![obj(&[("serial", s("A"))])]);
    let ask = [("bindings", rows), ("program", s(WRITTEN)), RECORDED];
    let ran = done(send(&mut t, "program.run_batch@1", obj(&ask)));
    assert_eq!(text_in(&ran, "warnings", "code"), ["unrecorded_files"], "{ran:?}");
    assert!(text_in(&ran, "warnings", "message")[0].starts_with("row 1 read 3 files that the program does not name"));
}

/// An element named by its name is one with a value in the run's stage. The recorded part's element of that
/// name is never taken, and the run's own one is found beside it.
#[test]
fn a_name_never_means_the_element_of_another_part() {
    let base = two_parts("programs-element-names");
    let mut t = open(&base, true);
    let points = |x: f64| format!("{x} 0 0; 1 0 0; 0 1 0; 1 1 0");
    let set = [("coordinates", s(&points(0.0))), ("name", s("top")), ("unit", s("mm"))];
    let recorded = text(&go(&mut t, "geo.create_point_set@1", &set).1, "element");
    let make = format!(
        r#"{{"args":{{"coordinates":{{"literal":"{}"}},"name":{{"literal":"top"}},"unit":{{"literal":"mm"}}}},"command":"geo.create_point_set","kind":"invoke","major":1,"step_id":"{}"}}"#,
        points(0.5),
        written_step(1)
    );
    let group = format!(
        r#"{{"args":{{"members":{{"literal":["top"]}},"name":{{"literal":"G"}}}},"command":"align.create_group","kind":"invoke","major":1,"step_id":"{}"}}"#,
        written_step(2)
    );
    let doc =
        |main: &str| format!(r#""meta":{{"title":"T"}},"params":[],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc(&group));
    let ran = done(try_out(&mut t, &digest, &[]));
    assert_eq!(text(&ran, "outcome"), "failed", "{ran:?}");
    assert!(format!("{ran:?}").contains("element_not_current"), "{ran:?}");

    let file = doc(&format!("{make},{group}"));
    let file = format!(r#"{{"format":"fid-program","format_version":1,"program_id":"{WRITTEN}",{file}}}"#);
    std::fs::write(base.join("in/prog.json"), file).unwrap();
    let again = [("expected_digest", s(&digest)), ("source", s("root:in/prog.json"))];
    let digest = text(&go(&mut t, "program.import_draft@1", &again).1, "draft_digest");
    let ran = done(try_out(&mut t, &digest, &[]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let all = entries(&base.join("p"));
    let made = all.iter().rfind(|e| e.0 == text(&ran, "branch") && e.1 == "align.create_group").unwrap();
    assert!(!format!("{:?}", made.2).contains(&recorded), "{made:?}");
}

/// A member that has no value in the active stage any more can still be taken out by its name.
#[test]
fn an_outdated_member_leaves_its_group_by_name() {
    let base = two_parts("programs-old-member");
    let mut t = open(&base, true);
    let make = |t: &mut Track, name: &str| {
        let set = [("coordinates", s("0 0 0; 1 0 0; 0 1 0; 1 1 0")), ("name", s(name)), ("unit", s("mm"))];
        text(&go(t, "geo.create_point_set@1", &set).1, "element")
    };
    let (old, _) = (make(&mut t, "old"), make(&mut t, "kept"));
    let names = |v: &[&str]| CValue::Arr(v.iter().map(|n| s(n)).collect());
    let made = go(&mut t, "align.create_group@1", &[("members", names(&["old", "kept"])), ("name", s("G"))]).1;
    let group = text(&made, "id");
    let stage = stages(&mut t).pop().unwrap().1;
    go(&mut t, "project.set_active_stage@1", &[("stage", s(&stage))]);
    let newer = make(&mut t, "old");
    let edit = |t: &mut Track, key: &str, name: &str| {
        send(t, "align.edit_group@1", obj(&[("group", s(&group)), (key, names(&[name]))]))
    };
    // To add it needs a value here; there is no other group member of a name nobody has.
    assert!(refused(edit(&mut t, "add", "kept")).1.contains("element_not_current"));
    assert!(refused(edit(&mut t, "remove", "gone")).1.contains("no member"));
    let left = format!("{:?}", done(edit(&mut t, "remove", "old")));
    assert!(!left.contains(&old), "{left}");
    assert!(refused(edit(&mut t, "remove", "old")).1.contains("no member"));
    // Undone, the member is there again, and is found by its name as before.
    done(send(&mut t, "journal.undo@1", obj(&[])));
    let left = format!("{:?}", done(edit(&mut t, "remove", "old")));
    assert!(!left.contains(&old), "{left}");
    done(send(&mut t, "journal.undo@1", obj(&[])));
    // With a second one of that name, which has a value here, only an ID says which is meant.
    let both = format!("{:?}", done(edit(&mut t, "add", &newer)));
    assert!(both.contains(&old) && both.contains(&newer), "{both}");
    assert!(refused(edit(&mut t, "remove", "old")).1.contains("ambiguous_name"));
    let left = format!("{:?}", done(edit(&mut t, "remove", &old)));
    assert!(!left.contains(&old) && left.contains(&newer), "{left}");
}

/// A file that the run wrote is held until the run reads it: another one in its place stops the run.
#[test]
fn a_file_the_run_wrote_is_held_too() {
    let base = temp_dir("programs-held-output");
    new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let mesh = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
    std::fs::copy(mesh, base.join("in/cube.3mf")).unwrap();
    let mut t = open(&base, true);
    done(send(&mut t, "import.mesh_3mf@1", obj(&[("source", s("root:in/cube.3mf"))])));
    let shared = meshes(&mut t).remove(0);
    let step = |n: u32, command: &str, args: &str| {
        let id = written_step(n);
        format!(r#"{{"args":{{{args}}},"command":"{command}","kind":"invoke","major":1,"step_id":"{id}"}}"#)
    };
    // `work` holds the folder `in`, which is a root of its own.
    let target = format!(r#""meshes":{{"literal":"{shared}"}},"target":{{"literal":"root:work/in/t-{{run}}.3mf"}}"#);
    let main = [
        step(1, "export.mesh_3mf", &target),
        step(2, "project.create_group", r#""name":{"literal":"G"}"#),
        step(3, "import.mesh_3mf", r#""source":{"literal":"root:in/t-{run}.3mf"}"#),
    ];
    let doc = format!(
        r#""meta":{{"shared_elements":["{shared}"],"title":"T"}},"params":[],"variables":[],"subroutines":[],"main":[{}]"#,
        main.join(",")
    );
    let digest = written(&mut t, &base, &doc);
    let ran = done(try_out(&mut t, &digest, &[]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    drop(t);
    let replace_at = Some((2, base.join("in")));
    let (mut t, _) = open_desk(&base, true, Script { replace_at, ..Script::default() });
    let ran = done(try_out(&mut t, &digest, &[]));
    assert_eq!(failure(&ran), "input_changed", "{ran:?}");
    assert!(format!("{ran:?}").contains("an earlier step of the run wrote"), "{ran:?}");
}

/// A file that a step names may have any size, and a refusal that says nothing about the file keeps its
/// own reason.
#[test]
fn a_large_file_is_recorded_and_a_wrong_extension_is_no_change() {
    let base = two_parts("programs-large-file");
    let large = std::fs::File::create(base.join("in/large.3mf")).unwrap();
    large.set_len(65 * 1024 * 1024).unwrap();
    let mut t = open(&base, true);
    let step = |source: &str| {
        let id = written_step(1);
        format!(
            r#"{{"args":{{"source":{source}}},"command":"import.mesh_3mf","kind":"invoke","major":1,"step_id":"{id}"}}"#
        )
    };
    let doc = |main: &str, params: &str| {
        format!(r#""meta":{{"title":"T"}},"params":[{params}],"variables":[],"subroutines":[],"main":[{main}]"#)
    };
    let digest = written(&mut t, &base, &doc(&step(r#"{"literal":"root:in/large.3mf"}"#), ""));
    let ran = done(try_out(&mut t, &digest, &[RECORDED]));
    let record = started(&base.join("p"), &text(&ran, "branch"));
    assert!(text_at(&record, &["step_files", "root:in/large.3mf"]).is_some(), "{record:?}");

    let file = doc(&step(INPUT_1), &file_param("input_1", "part1"));
    let file = format!(r#"{{"format":"fid-program","format_version":1,"program_id":"{WRITTEN}",{file}}}"#);
    std::fs::write(base.join("in/prog.json"), file).unwrap();
    let again = [("expected_digest", s(&digest)), ("source", s("root:in/prog.json"))];
    let digest = text(&go(&mut t, "program.import_draft@1", &again).1, "draft_digest");
    let ran = done(try_out(&mut t, &digest, &[input("part2")]));
    assert_eq!(failure(&ran), "policy/extension_refused", "{ran:?}");
}

/// Every run of the project that ended has a list of steps, which the handler has compared.
fn every_run_lists_its_steps(dir: &Path) {
    let ended = entries(dir).into_iter().filter(|e| e.1 == "project.finalise_run");
    let without: Vec<_> = ended.filter(|e| field(&e.2, "steps").is_none()).map(|e| e.2).collect();
    assert!(without.is_empty(), "{without:?}");
}

/// D-109: the outcome of a run lists the steps it sent, with their turn in a loop and the entry each wrote.
/// An operator's answer is an entry of the branch and of no row.
#[test]
fn the_outcome_of_a_run_lists_its_steps() {
    let base = two_parts("programs-step-list");
    let mut t = open(&base, true);
    let invoke = |n: u32, command: &str, args: &str| {
        let id = written_step(n);
        format!(r#"{{"args":{{{args}}},"command":"{command}","kind":"invoke","major":1,"step_id":"{id}"}}"#)
    };
    let made = invoke(3, "project.create_group", r#""name":{"literal":"G"}"#);
    let turns = format!(
        r#"{{"body":[{made}],"from":"1","kind":"loop","max_iterations":3,"mode":"counted","step":"1","step_id":"{}","to":"3","var":"i"}}"#,
        written_step(2)
    );
    let read = invoke(4, "project.list_elements", r#""state":{"literal":"current"}"#);
    // The last step fails: the run has no results to export.
    let main = [turns, read, exporting_to(5, OUT)].join(",");
    let doc = format!(r#""meta":{{"title":"T"}},"params":[],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let ran = done(try_out(&mut t, &digest, &[]));
    assert_eq!(text(&ran, "outcome"), "failed", "{ran:?}");

    let store = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap();
    let mut groups = Vec::new();
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        if let fid_journal::HeaderBody::Command(c) = &e.header().body {
            if e.header().branch == text(&ran, "branch") && c.id == "project.create_group" {
                groups.push(e.header().hash.to_string());
            }
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    let all = entries(&base.join("p"));
    let outcome = &all.iter().rfind(|e| e.1 == "project.finalise_run").unwrap().2;
    assert_eq!(field(outcome, "steps_missing"), None);
    let Some(CValue::Arr(rows)) = field(outcome, "steps") else { panic!("{outcome:?}") };
    let row = |r: &CValue| (text(r, "step"), field(r, "iteration_path").unwrap(), text_at(r, &["entry"]));
    let turn = |n: &[f64]| CValue::Arr(n.iter().map(|n| CValue::Num(*n)).collect());
    let rows: Vec<_> = rows.iter().map(|r| (row(r), text_at(r, &["result"]).is_some())).collect();
    assert_eq!(groups.len(), 3);
    let mut expected: Vec<_> = (0..3)
        .map(|i| ((written_step(3), turn(&[f64::from(i) + 1.0]), Some(groups[i as usize].clone())), false))
        .collect();
    expected.push(((written_step(4), turn(&[]), None), true));
    expected.push(((written_step(5), turn(&[]), None), false));
    assert_eq!(rows, expected);
}

/// A desk that copies the project at the start of step 3, as if the process ended there.
struct CutOff {
    from: std::path::PathBuf,
    to: std::path::PathBuf,
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().map(|e| e.unwrap()) {
        if e.file_type().unwrap().is_dir() {
            copy_folder(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

impl RunHost for CutOff {
    fn event(&mut self, _: &RunEvent, p: Option<Progress>) {
        if p.is_some_and(|p| p.index == 3) {
            copy_folder(&self.from, &self.to);
        }
    }
    fn wait(&mut self, _: &str) {}
}

impl RunDesk for CutOff {
    fn control(&mut self) -> RunControl {
        RunControl::new()
    }
}

/// AUTO.RUN.PLAY.STATE, REQ-006, and the lists of runs and batches: what the journal says of them after
/// the end, after the process was cut off, and to another process.
#[test]
fn runs_and_batches_can_be_looked_up() {
    let base = two_parts("programs-look-up");
    let mut t = open(&base, true);
    let group = format!(
        r#"{{"args":{{"name":{{"literal":"G"}}}},"command":"project.create_group","kind":"invoke","major":1,"step_id":"{}"}}"#,
        written_step(2)
    );
    let main = [importing(1, INPUT_1), group, exporting_to(3, OUT)].join(",");
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let list = |t: &mut Track, args: &[(&str, CValue)]| done(send(t, "program.list_runs@1", obj(args)));
    let show = |t: &mut Track, args: &[(&str, CValue)]| send(t, "program.show_batch@1", obj(args));
    let state = |t: &mut Track, run: &str| send(t, "program.get_run_state@1", obj(&[("run", s(run))]));
    assert_eq!(field(&list(&mut t, &[]), "total"), Some(CValue::Num(0.0)));
    assert!(refused(show(&mut t, &[])).1.contains("batch_not_found"));
    assert!(refused(state(&mut t, WRITTEN)).1.contains("run_not_found"));

    let single = done(send(&mut t, "program.run@1", obj(&[("program", s(WRITTEN)), input("part1")])));
    let row = |file: &str, serial: &str| obj(&[input(file), ("serial", s(serial))]);
    std::fs::write(base.join("in/bad.csv"), "nonsense\n").unwrap();
    let rows = CValue::Arr(vec![row("part1", "A"), row("bad", "B")]);
    let ran = done(send(&mut t, "program.run_batch@1", obj(&[("bindings", rows), ("program", s(WRITTEN))])));
    assert_eq!(states(&ran), ["succeeded", "failed"]);
    assert_eq!(done(show(&mut t, &[])), ran);
    let batch = [("batch", s(&text(&ran, "batch_id")))];
    assert_eq!(done(show(&mut t, &batch)), ran);

    // Newest first, with the row of the batch.
    let shown = list(&mut t, &[]);
    let line =
        |r: &CValue| (text(r, "state"), text_at(r, &["serial"]), field(r, "batch").and_then(|b| field(&b, "row")));
    let lines = |v: &CValue| {
        let Some(CValue::Arr(runs)) = field(v, "runs") else { panic!() };
        runs.iter().map(line).collect::<Vec<_>>()
    };
    let (a, b) = (
        ("succeeded".to_string(), Some("A".into()), Some(CValue::Num(1.0))),
        ("failed".to_string(), Some("B".into()), Some(CValue::Num(2.0))),
    );
    let all = lines(&shown);
    assert_eq!((&all[0], &all[1], all[2].0.as_str(), all.len()), (&b, &a, "succeeded", 3));
    assert_eq!(lines(&list(&mut t, &batch)), [b, a]);
    let limited = list(&mut t, &[("limit", CValue::Num(1.0))]);
    assert_eq!((lines(&limited).len(), field(&limited, "total")), (1, Some(CValue::Num(3.0))));
    assert!(lines(&list(&mut t, &[("program", s(READING))])).is_empty());

    // The failed run says why and where, long after its process has ended.
    let Some(CValue::Arr(newest)) = field(&shown, "runs") else { panic!() };
    assert_eq!(text(&newest[0], "failed_step"), written_step(1));
    assert!(!text(&newest[0], "why").is_empty() && !text(&newest[0], "reason").is_empty());
    assert_eq!(field(&newest[0], "can_resume"), Some(CValue::Bool(false)));
    assert_eq!((text_at(&newest[1], &["why"]), text_at(&newest[1], &["advice"])), (None, None));

    // The last entry of an ended run is that of its export, with the step.
    let ended = done(state(&mut t, &text(&single, "run_id")));
    assert_eq!((text(&ended, "state"), text(&ended, "stage")), ("succeeded".into(), text(&single, "stage")));
    assert_eq!(text_at(&ended, &["last_committed", "command"]).unwrap(), "export.results_aqdef@1");
    assert_eq!(text_at(&ended, &["last_committed", "step"]), Some(written_step(3)));
    drop(t);

    let desk = CutOff { from: base.join("p"), to: base.join("cut/p") };
    let mut h = host(confirming_host(), PortKind::Cli, both_roots(&base)).with_run_desk(Box::new(desk));
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let ran =
        done(send(&mut tracker(h.into_transport()), "program.run@1", obj(&[("program", s(WRITTEN)), input("part2")])));
    for (mode, expected) in
        [(OpenMode::Read, ("running", "no_outcome_yet")), (OpenMode::Write, ("failed", "interrupted"))]
    {
        let mut h = host(plain_host(), PortKind::Cli, both_roots(&base));
        h.open_project(ProjectRef::Handle("root:work/cut/p".to_string()), mode).unwrap();
        let mut t = tracker(h.into_transport());
        let cut = done(state(&mut t, &text(&ran, "run_id")));
        assert_eq!((text(&cut, "state").as_str(), text(&cut, "reason").as_str()), expected);
        assert!(text(&cut, "why").ends_with('.'));
        assert_eq!(text_at(&cut, &["advice"]).is_some(), mode == OpenMode::Write);
        // It got as far as the group. Which step wrote it, only an outcome says.
        assert_eq!(text_at(&cut, &["last_committed", "command"]).unwrap(), "project.create_group@1");
        assert_eq!(text_at(&cut, &["last_committed", "step"]), None);
    }
}

/// D-120: what a run measured can be read after it, of each run its own, and nothing of the recorded part.
#[test]
fn the_results_of_a_run_can_be_read_after_it() {
    let base = two_parts("programs-results");
    let mut t = open(&base, true);
    let make = |t: &mut Track, name: &str, points: &str| {
        let set = [("coordinates", s(points)), ("name", s(name)), ("unit", s("mm"))];
        go(t, "geo.create_point_set@1", &set)
    };
    let nominal = text(&make(&mut t, "nominal", "0 0 0; 9 0 0; 0 9 0; 9 9 0").1, "element");
    let part = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("Caliper")),
    ];
    let (from, _) = go(&mut t, "import.results_csv@1", &part);
    let top = text(&make(&mut t, "top", "0 0 0; 1 0 0; 0 1 0; 1 1 0").1, "element");
    go(&mut t, "fit.ls_plane@1", &[("element", s(&top)), ("name", s("face"))]);
    let (to, _) = go(&mut t, "fit.ls_plane@1", &[("element", s(&nominal)), ("name", s("nominal face"))]);
    let shared = CValue::Arr(vec![s("root:in/map.json"), s(&nominal)]);
    let made = go(&mut t, "program.from_journal@1", &[("from", s(&from)), ("shared", shared), ("to", s(&to))]).1;
    let program = text(&made, "program_id");
    lifted(&mut t, &program, &text(&made, "draft_digest"));
    let try_out = |t: &mut Track, more: &[(&str, CValue)]| {
        let mut ask = vec![("program", s(&program)), ("trial", CValue::Bool(true))];
        ask.extend_from_slice(more);
        send(t, "program.run@1", obj(&ask))
    };
    let ran = done(try_out(&mut t, &[input("part2")]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let first = done(try_out(&mut t, &[input("part1")]));
    drop(t);
    let mut t = open(&base, false);
    let show =
        |t: &mut Track, run: &CValue| done(send(t, "program.show_results@1", obj(&[("run", s(&text(run, "run_id")))])));
    let list = |v: &CValue, key: &str| {
        let Some(CValue::Arr(rows)) = field(v, key) else { panic!("{v:?}") };
        rows
    };
    let shown = show(&mut t, &ran);
    let rows = list(&shown, "results");
    assert_eq!((rows.len(), field(&shown, "results_total")), (1, Some(CValue::Num(1.0))));
    assert_eq!(text_at(&rows[0], &["characteristic", "text"]).unwrap(), "C01");
    assert_eq!((text(&rows[0], "value"), text(&rows[0], "unit")), ("0.0345".into(), "mm".into()));
    assert_eq!(text_at(&list(&show(&mut t, &first), "results")[0], &["value"]).unwrap(), "0.0123");
    assert_eq!((text(&shown, "state"), field(&shown, "trial")), ("succeeded".into(), Some(CValue::Bool(true))));
    let elements = list(&shown, "elements");
    let of = |name: &str| elements.iter().find(|e| text_at(e, &["name", "text"]).as_deref() == Some(name)).unwrap();
    let origin = |name: &str| (text(of(name), "origin"), field(of(name), "same_outside") == Some(CValue::Bool(true)));
    assert_eq!(origin("nominal"), ("program".into(), true));
    // The coordinates are written into the program: whatever comes from them was not measured on this part.
    for name in ["top", "face", "nominal face"] {
        assert_eq!(origin(name), ("run".into(), true), "{name}");
    }
    // A plane has its value; a set of points is named, and not shown as if it had none.
    assert!(matches!(field(of("face"), "value"), Some(CValue::Obj(_))), "{elements:?}");
    assert_eq!((field(of("top"), "value"), elements.len()), (Some(CValue::Null), 4));
    let none = send(&mut t, "program.show_results@1", obj(&[("run", s(WRITTEN))]));
    assert!(refused(none).1.contains("run_not_found"));
}

/// D-125, 14: a run on exactly the values that were there before still says which of them it was given. The report
/// that a step makes says so too, though the run has no outcome then.
#[test]
fn a_run_on_the_recorded_values_says_what_it_was_given() {
    let base = two_parts("programs-from-input");
    let mut t = open(&base, true);
    let typed = "0 0 0; 1 0 0; 0 1 0; 1 1 0";
    for (name, points) in [("typed", typed), ("fixed", "0 0 5; 1 0 5; 0 1 5; 1 1 5")] {
        let set = [("coordinates", s(points)), ("name", s(name)), ("unit", s("mm"))];
        let made = text(&go(&mut t, "geo.create_point_set@1", &set).1, "element");
        go(&mut t, "fit.ls_plane@1", &[("element", s(&made)), ("name", s(&format!("{name} face")))]);
    }
    let step = |n: u32, command: &str, args: &str| {
        let id = written_step(n);
        format!(
            r#"{{"args":{{{args}}},"bind":"b{n}","command":"{command}","kind":"invoke","major":1,"step_id":"{id}"}}"#
        )
    };
    let points = |n: u32, name: &str, from: &str| {
        let args = format!(r#""coordinates":{from},"name":{name},"unit":{{"literal":"mm"}}"#);
        step(n, "geo.create_point_set", &args)
    };
    let fit = |n: u32, of: u32, name: &str| {
        step(n, "fit.ls_plane", &format!(r#""element":{{"expr":"b{of}.element"}},"name":{{"literal":"{name}"}}"#))
    };
    let main = [
        points(1, r#"{"literal":"run typed"}"#, r#"{"expr":"typed"}"#),
        points(2, r#"{"expr":"called"}"#, r#"{"literal":"0 0 5; 1 0 5; 0 1 5; 1 1 5"}"#),
        fit(3, 1, "run typed face"),
        fit(4, 2, "run fixed face"),
        step(
            5,
            "report.apply_template",
            r#""template":{"literal":"tmpl:char-table"},"title":{"literal":"T"},"version":{"literal":"1"}"#,
        ),
        step(
            6,
            "report.export_html",
            r#""name":{"literal":"r-{run}.html"},"resolved":{"expr":"b5.report_id"},"root":{"literal":"root:work"}"#,
        ),
    ];
    let params = ["typed", "called"].map(|n| format!(r#"{{"name":"{n}","required":true,"type":"string"}}"#));
    let (params, main) = (params.join(","), main.join(","));
    let doc = format!(r#""meta":{{}},"params":[{params}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let binding = ("binding", obj(&[("called", s("run fixed")), ("typed", s(typed))]));
    let ran = done(try_out(&mut t, &digest, &[binding]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let shown = done(send(&mut t, "program.show_results@1", obj(&[("run", s(&text(&ran, "run_id")))])));
    let Some(CValue::Arr(elements)) = field(&shown, "elements") else { panic!() };
    let outside = |name: &str| {
        let of = elements.iter().find(|e| text_at(e, &["name", "text"]).as_deref() == Some(name));
        field(of.unwrap_or_else(|| panic!("{name}: {elements:?}")), "same_outside")
    };
    let found = ["run typed", "run typed face", "run fixed", "run fixed face"].map(outside);
    assert_eq!(found, [false, false, true, true].map(|b| Some(CValue::Bool(b))));
    let shown = words_of(&std::fs::read(base.join(format!("r-{}.html", text(&ran, "run_id")))).unwrap());
    let said =
        "Follows from values that are also outside this run: written into the program, or given to the run as an \
                input.";
    let (typed, fixed) = (shown.find("run typed face").unwrap(), shown.find("run fixed face").unwrap());
    assert_eq!(shown.matches(said).count(), 1, "{shown}");
    assert!((shown.find(said).unwrap() > fixed) && (fixed > typed || shown.find(said).unwrap() < typed), "{shown}");
}

/// Two pieces in one run with one characteristic, from two files or from one: the good value of the second hides
/// nothing of the first. The results have both, the report begins with the one outside its limits, and whoever asks
/// for a decision on the characteristic is told that there are two. Two rows of a batch keep each their own.
#[test]
fn a_piece_outside_its_limits_is_not_hidden_by_the_next() {
    let base = two_parts("programs-two-pieces");
    let mut t = open(&base, true);
    for (name, values) in [("bad", vec!["10,500"]), ("good", vec!["10,000"]), ("both", vec!["10,500", "10,000"])] {
        let value = |(i, v): (usize, &&str)| format!("K0001/1/{0} {v}\nK0014/1/{0} P{0}\n", i + 1);
        let values: String = values.iter().enumerate().map(value).collect();
        let limits = "K2001/1 D1\nK2110/1 9,900\nK2111/1 10,100\nK2142/1 mm\n";
        let rows = format!("K0100 1\nK1900 source_software=C 1\n{limits}{values}");
        std::fs::write(base.join(format!("in/{name}.dfq")), rows).unwrap();
    }
    let step = |n: u32, command: &str, args: &str| {
        let id = written_step(n);
        format!(
            r#"{{"args":{{{args}}},"bind":"b{n}","command":"{command}","kind":"invoke","major":1,"step_id":"{id}"}}"#
        )
    };
    let import = |n: u32, from: &str| {
        let args = format!(r#""create_missing":{{"literal":true}},"source":{{"expr":"{from}"}}"#);
        step(n, "import.results_aqdef", &args)
    };
    let table = r#""template":{"literal":"tmpl:char-table"},"title":{"literal":"T"},"version":{"literal":"1"}"#;
    let page = r#""name":{"literal":"r-{run}.html"},"resolved":{"expr":"b5.report_id"},"root":{"literal":"root:work"}"#;
    let report = [step(5, "report.apply_template", table), step(6, "report.export_html", page)].join(",");
    let decide = step(7, "decide.evaluate_rule", r#""result":{"literal":"D1"}"#);
    let param = |n: &str| format!(r#"{{"name":"{n}","required":true,"type":"data_handle"}}"#);
    let handle = |file: &str| s(&format!("root:in/{file}.dfq"));
    let mut before = None;
    let mut draft = |t: &mut Track, params: &[&str], main: String| {
        let params = params.iter().map(|p| param(p)).collect::<Vec<_>>().join(",");
        let doc = format!(r#""meta":{{}},"params":[{params}],"variables":[],"subroutines":[],"main":[{main}]"#);
        let file = format!(r#"{{"format":"fid-program","format_version":1,"program_id":"{WRITTEN}",{doc}}}"#);
        std::fs::write(base.join("in/prog.json"), file).unwrap();
        let known = before.take().map(|d: String| ("expected_digest", s(&d)));
        let ask: Vec<_> = known.into_iter().chain([("source", s("root:in/prog.json"))]).collect();
        let digest = text(&go(t, "program.import_draft@1", &ask).1, "draft_digest");
        before = Some(digest.clone());
        digest
    };
    let values = |t: &mut Track, run: &str| {
        let shown = done(send(t, "program.show_results@1", obj(&[("run", s(run))])));
        let Some(CValue::Arr(rows)) = field(&shown, "results") else { panic!("{shown:?}") };
        rows.iter().map(|r| text(r, "value")).collect::<Vec<_>>()
    };
    let two = (vec!["a", "b"], format!("{},{}", import(1, "a"), import(2, "b")), vec![("a", "bad"), ("b", "good")]);
    let one = (vec!["a"], import(1, "a"), vec![("a", "both")]);
    for (params, imports, files) in [two, one] {
        let inputs: Vec<_> = files.iter().map(|(p, f)| (*p, handle(f))).collect();
        let inputs = [("inputs", obj(&inputs))];
        let digest = draft(&mut t, &params, format!("{imports},{report}"));
        let ran = done(try_out(&mut t, &digest, &inputs));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        let run = text(&ran, "run_id");
        assert_eq!(values(&mut t, &run), ["10.500", "10.000"], "{files:?}");
        let shown = words_of(&std::fs::read(base.join(format!("r-{run}.html"))).unwrap());
        let first = shown.find("1 of 2 values is outside its limits").unwrap_or_else(|| panic!("{shown}"));
        assert!(first < shown.find("10.000 mm").unwrap() && shown.contains("10.500 mm"), "{shown}");
        let digest = draft(&mut t, &params, format!("{imports},{decide}"));
        let ran = done(try_out(&mut t, &digest, &inputs));
        assert_eq!(text(&ran, "outcome"), "failed", "one of two is no answer: {ran:?}");
        assert!(text_at(&ran, &["error", "text"]).unwrap().starts_with("result_ambiguous"), "{ran:?}");
    }
    let digest = draft(&mut t, &["a"], format!("{},{report}", import(1, "a")));
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let rows = ["bad", "good"].map(|f| obj(&[("inputs", obj(&[("a", handle(f))]))]));
    let ask = obj(&[("bindings", CValue::Arr(rows.to_vec())), ("program", s(WRITTEN))]);
    let ran = done(send(&mut t, "program.run_batch@1", ask));
    let runs = text_in(&ran, "runs", "run_id");
    assert_eq!([values(&mut t, &runs[0]), values(&mut t, &runs[1])], [["10.500"], ["10.000"]]);
}

/// A batch whose process ended in its first row: every command says the same of that row, with the reason.
#[test]
fn a_row_that_was_cut_off_is_shown_alike_everywhere() {
    let base = temp_dir("programs-cut-row");
    new_project(&base);
    let id = three_parts(&base, "part2.csv");
    let desk = CutOff { from: base.join("p"), to: base.join("cut/p") };
    let mut h = host(plain_host(), PortKind::Cli, both_roots(&base)).with_run_desk(Box::new(desk));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    done(run_batch(&mut t, &id, false));
    drop(t);
    for (mode, expected) in [(OpenMode::Write, "failed"), (OpenMode::Read, "running")] {
        let mut h = host(plain_host(), PortKind::Cli, both_roots(&base));
        h.open_project(ProjectRef::Handle("root:work/cut/p".to_string()), mode).unwrap();
        let mut t = tracker(h.into_transport());
        let batch = done(send(&mut t, "program.show_batch@1", obj(&[])));
        let at = states(&batch).iter().position(|s| s == expected).unwrap_or_else(|| panic!("{batch:?}"));
        let run = batch_rows(&batch)[at].1.clone().unwrap();
        let state = done(send(&mut t, "program.get_run_state@1", obj(&[("run", s(&run))])));
        let shown = done(send(&mut t, "program.show_results@1", obj(&[("run", s(&run))])));
        assert_eq!((text(&state, "state").as_str(), text(&shown, "state").as_str()), (expected, expected));
        let Some(CValue::Arr(rows)) = field(&batch, "runs") else { panic!() };
        let why = text(&state, "why");
        assert_eq!(text(&shown, "why"), why);
        let error = text_at(&rows[at], &["error"]);
        assert_eq!(error, (mode == OpenMode::Write).then(|| format!("interrupted: {why}")));
        let Some(CValue::Arr(table)) = field(&batch, "results_table").and_then(|t| field(&t, "rows")) else { panic!() };
        assert!(format!("{:?}", table[at]).contains(expected), "{table:?}");
    }
}

/// The requests about a program over sessions (D-072): an agent leaves the release to somebody else, everybody
/// sees that, and whoever answers it does so once. To release needs no request.
#[test]
fn the_requests_of_a_project_are_listed_withdrawn_and_rejected() {
    let base = temp_dir("programs-requests");
    new_project(&base);
    let mut t = open(&base, true);
    let (from, to) = record(&mut t);
    let made = done(send(&mut t, "program.from_journal@1", obj(&[("from", s(&from)), ("to", s(&to))])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    done(life(&mut t, "register", &id, &digest));
    drop(t);
    let agent = |name: &str| {
        let composition = Composition::workspace().unwrap();
        let mut host = InProcessHost::with_agent(plain_host(), name, both_roots(&base), composition).unwrap();
        host.open_project(ProjectRef::Handle("root:work/p".to_owned()), OpenMode::Write).unwrap();
        tracker(host.into_transport())
    };
    let list = |t: &mut Track| -> Vec<String> {
        let CValue::Obj(o) = done(send(t, "request.list_requests@1", obj(&[]))) else { panic!() };
        assert_eq!(o.keys().collect::<Vec<_>>(), ["requests"], "nothing is said to be hidden");
        let CValue::Arr(rows) = &o["requests"] else { panic!() };
        rows.iter().map(|r| text(r, "state")).collect()
    };
    let release = obj(&[("expected_digest", s(&digest)), ("program", s(&id))]);
    let mut t = agent("robot");
    let mut filed = Vec::new();
    for _ in 0..2 {
        let e = send(&mut t, FILE_REQUEST, asked("program.release@1", release.clone()));
        assert_eq!(e.outcome, Outcome::RequestFiled, "{e:?}");
        filed.push(e.request_id.unwrap());
    }
    assert_eq!(list(&mut t), ["pending", "pending"]);
    drop(t);
    let withdraw = |t: &mut Track, id: &str| send(t, "request.withdraw_request@1", obj(&[("request", s(id))]));
    let reject = |t: &mut Track, id: &str| {
        send(t, "request.reject_request@1", obj(&[("reason", s("not yet")), ("request", s(id))]))
    };
    let mut t = open(&base, false);
    assert_eq!(list(&mut t), ["pending", "pending"], "a script sees them as well");
    done(reject(&mut t, &filed[0]));
    assert_eq!(refused(withdraw(&mut t, &filed[0])).0, "invalid_transition");
    drop(t);
    let mut t = agent("another");
    done(withdraw(&mut t, &filed[1]));
    assert_eq!(refused(reject(&mut t, &filed[1])).0, "invalid_transition");
    assert_eq!(list(&mut t), ["rejected", "withdrawn"]);
    drop(t);
    let mut t = open(&base, true);
    assert_eq!(list(&mut t), ["rejected", "withdrawn"]);
    done(life(&mut t, "release", &id, &digest));
}

/// A desk that keeps the summary of a cycle, as the kiosk does.
struct Tally(Arc<Mutex<fid_kiosk::cycle::Summary>>);

impl RunHost for Tally {
    fn event(&mut self, e: &RunEvent, _: Option<Progress>) {
        self.0.lock().unwrap().event(e);
    }
    fn wait(&mut self, _: &str) {}
    fn sent(&mut self, steps: &[fid_run::steps::SentStep]) {
        let entry = |k: &_| steps.iter().find(|s| s.key == *k)?.entry.map(|d| d.as_str().to_owned());
        self.0.lock().unwrap().sent(entry);
    }
}

impl RunDesk for Tally {
    fn control(&mut self) -> RunControl {
        RunControl::new()
    }
}

/// VIZ.KIOSK.CYCLE.SUMMARY AC-2: the summary names the export with its outcome and the entry that
/// journaled it.
#[test]
fn the_summary_of_a_cycle_names_the_entry_of_an_export() {
    let base = two_parts("programs-summary");
    let mut t = open(&base, true);
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, OUT));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    drop(t);
    let program = fid_program::Program::parse(&{
        let file = std::fs::read(base.join("in/prog.json")).unwrap();
        fid_canon::to_canonical_bytes(&parse(&file).unwrap()).unwrap()
    });
    let summary = Arc::new(Mutex::new(fid_kiosk::cycle::Summary::new(&program.unwrap())));
    let desk = Tally(Arc::clone(&summary));
    let mut h = host(confirming_host(), PortKind::Cli, both_roots(&base)).with_run_desk(Box::new(desk));
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let ran = done(try_out(&mut t, &digest, &[input("part2")]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");

    let store = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap();
    let mut export = None;
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        if matches!(&e.header().body, fid_journal::HeaderBody::Command(c) if c.id == "export.results_aqdef") {
            export = Some(e.header().hash.to_string());
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    assert!(export.is_some());
    let actions = &summary.lock().unwrap().actions;
    let shown: Vec<_> = actions.iter().map(|a| (a.command.as_str(), a.succeeded, a.entry.clone())).collect();
    assert_eq!(shown, [("export.results_aqdef@1", true, export)]);
}

/// The rows of a batch that all read one file, because the program names it in a step, are pointed out.
#[test]
fn a_batch_says_that_its_rows_read_one_file() {
    let base = two_parts("programs-batch-literal");
    let mut t = open(&base, true);
    let import = importing(1, r#"{"literal":"root:in/part1.csv"}"#);
    let main = format!("{import},{}", exporting_to(3, "root:work/{serial}.dfq"));
    let doc = format!(r#"{MAPPED},"params":[],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let rows = ["A", "B"].map(|n| obj(&[("serial", s(n))])).to_vec();
    let ask = [("bindings", CValue::Arr(rows)), ("program", s(WRITTEN)), RECORDED];
    let ran = done(send(&mut t, "program.run_batch@1", obj(&ask)));
    assert_eq!(states(&ran), ["succeeded"; 2]);
    let Some(CValue::Arr(warned)) = field(&ran, "warnings") else { panic!("{ran:?}") };
    assert_eq!(warned.len(), 1, "{ran:?}");
    assert_eq!(text(&warned[0], "code"), "same_file");
    assert!(text(&warned[0], "message").contains("rows 1 and 2 read the same file root:in/part1.csv"), "{warned:?}");
}

/// Another program writes over a file of the batch all the time, in place or with a new file under the old
/// name, or deletes it. Whenever that hits a row, also between its check and its start, that row fails with
/// the reason and the others run.
#[test]
fn a_file_replaced_while_a_batch_runs_fails_its_rows_only() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for how in ["in place", "renamed", "deleted"] {
        let base = two_parts("programs-batch-race");
        let mut t = open(&base, true);
        let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, "root:work/{serial}.dfq"));
        let param = file_param("input_1", "part1");
        let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
        let digest = written(&mut t, &base, &doc);
        done(life(&mut t, "register", WRITTEN, &digest));
        done(life(&mut t, "release", WRITTEN, &digest));
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (stop, base) = (Arc::clone(&stop), base.clone());
            std::thread::spawn(move || {
                // Windows refuses a change while the program has the file open; then once more.
                let change = |act: &dyn Fn() -> std::io::Result<()>| loop {
                    match act() {
                        Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied => {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        }
                        other => return other.unwrap(),
                    }
                };
                let file = base.join("in/part2.csv");
                let mut content = std::fs::read(&file).unwrap();
                // The first row is done, so the batch has the digests it started with.
                while !base.join("S0.dfq").exists() && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                while !stop.load(Ordering::Relaxed) {
                    content.push(b'\n');
                    if how == "renamed" {
                        std::fs::write(base.join("in/new.tmp"), &content).unwrap();
                        change(&|| std::fs::rename(base.join("in/new.tmp"), &file));
                    } else {
                        change(&|| std::fs::write(&file, &content));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    if how == "deleted" {
                        change(&|| std::fs::remove_file(&file));
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                }
            })
        };
        let file = |i: usize| input(if i % 3 == 0 { "part1" } else { "part2" });
        let row = |i: usize| obj(&[file(i), ("serial", s(&format!("S{i}")))]);
        let ask = obj(&[("bindings", CValue::Arr((0..12).map(row).collect())), ("program", s(WRITTEN))]);
        let ran = send(&mut t, "program.run_batch@1", ask);
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        let ran = done(ran);
        let Some(CValue::Arr(rows)) = field(&ran, "runs") else { panic!() };
        for (i, row) in rows.iter().enumerate() {
            let state = text(row, "state");
            // The second may be done before the writer has begun; the last is not.
            assert!(state == if i % 3 == 0 { "succeeded" } else { "failed" } || i < 3, "{how} {i}: {row:?}");
            if let Some(why) = text_at(row, &["error"]) {
                let named =
                    why.contains("input_changed: root:in/part2.csv") || why.contains("input_unreadable: input_1");
                assert!(named, "{how}: {why}");
            }
        }
    }
}

/// The file goes between the check of a row and its start: right after the batch has noted the run. That row
/// fails and names the file, the others run, and a resume runs it once the file is back.
#[test]
fn a_file_that_goes_before_a_run_starts_fails_its_row_only() {
    for how in ["deleted", "renamed", "in place"] {
        let base = two_parts("programs-batch-start");
        let mut t = open(&base, true);
        let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, "root:work/{serial}.dfq"));
        let param = file_param("input_1", "part1");
        let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
        let digest = written(&mut t, &base, &doc);
        done(life(&mut t, "register", WRITTEN, &digest));
        done(life(&mut t, "release", WRITTEN, &digest));
        let file = base.join("in/part2.csv");
        let was = std::fs::read(&file).unwrap();
        let writer = {
            let (base, file, other) = (base.clone(), file.clone(), [&was[..], b"\n"].concat());
            std::fs::write(base.join("in/new.tmp"), &other).unwrap();
            std::thread::spawn(move || {
                let store = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap();
                let noted =
                    "SELECT count(*) FROM entries WHERE instr(CAST(header AS TEXT), 'project.record_batch_run')";
                let end = std::time::Instant::now() + std::time::Duration::from_secs(120);
                while store.read(|c| c.query_row(noted, [], |r| r.get::<_, i64>(0))).unwrap() < 2 {
                    assert!(std::time::Instant::now() < end, "the batch did not come to its second row");
                }
                match how {
                    "deleted" => std::fs::remove_file(&file).unwrap(),
                    "renamed" => std::fs::rename(base.join("in/new.tmp"), &file).unwrap(),
                    _ => std::fs::write(&file, &other).unwrap(),
                }
            })
        };
        let row = |(file, serial): (&str, &str)| obj(&[input(file), ("serial", s(serial))]);
        let rows = [("part1", "A"), ("part2", "B"), ("part1", "C")].map(row).to_vec();
        let ran = send(&mut t, "program.run_batch@1", obj(&[("bindings", CValue::Arr(rows)), ("program", s(WRITTEN))]));
        writer.join().unwrap();
        let ran = done(ran);
        assert_eq!(states(&ran), ["succeeded", "failed", "succeeded"], "{how}: {ran:?}");
        // Refused at its start, the row has the reason. Refused in its first step, the run has it.
        let Some(CValue::Arr(rows)) = field(&ran, "runs") else { panic!() };
        if let Some(why) = text_at(&rows[1], &["error"]) {
            assert!(why.contains("input_changed: root:in/part2.csv"), "{how}: {why}");
        }
        assert!(!base.join("B.dfq").exists());
        std::fs::write(&file, &was).unwrap();
        if text_at(&rows[1], &["error"]).is_some() {
            let again = done(send(&mut t, "program.resume_batch@1", obj(&[])));
            assert_eq!(states(&again), vec!["succeeded"; 3], "{how}");
        }
    }
}

/// A file a step names with the serial is recorded under the name it has in the run, and it is never
/// a shared one: the digest in the program would be another file's.
#[test]
fn a_file_named_by_the_serial_is_recorded() {
    let base = two_parts("programs-step-file");
    let mut t = open(&base, true);
    let main = format!("{},{}", importing(1, r#"{"literal":"root:in/{serial}.csv"}"#), exporting_to(3, OUT));
    let doc = format!(r#"{MAPPED},"params":[],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let ran = done(try_out(&mut t, &digest, &[("serial", s("part2"))]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let record = started(&base.join("p"), &text(&ran, "branch"));
    let want = obj(&[("root:in/part2.csv", s(&held(&base, "in/part2.csv")))]);
    assert_eq!(field(&record, "step_files"), Some(want));
    assert!(refused(try_out(&mut t, &digest, &[("serial", s("part9"))])).1.starts_with("input_unreadable"));
    drop(t);

    let base = two_parts("programs-shared-serial");
    std::fs::copy(base.join("in/map.json"), base.join("in/m-{serial}.json")).unwrap();
    let mut t = open(&base, true);
    let name = "root:in/m-{serial}.json";
    let meta = format!(
        r#""meta":{{"shared_elements":["{name}"],"shared_files":{{"{name}":"{}"}},"title":"T"}}"#,
        held(&base, "in/m-{serial}.json")
    );
    let main = format!("{},{}", importing(1, INPUT_1).replace("root:in/map.json", name), exporting_to(3, OUT));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{meta},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    assert_eq!(findings(&mut t), ["unpinned_file"]);
    assert!(refused(try_out(&mut t, &digest, &[input("part2"), ("serial", s("A"))])).1.starts_with("unpinned_file"));
}

/// A recorded file in a variant is the recorded one under any name, and what no step reads is
/// nobody's concern.
#[cfg(unix)]
#[test]
fn a_variant_hides_no_recorded_file_behind_a_link() {
    let base = two_parts("programs-variant-link");
    std::os::unix::fs::symlink(base.join("in"), base.join("in/l")).unwrap();
    let mut t = open(&base, true);
    let variants = r#"{"binding":{"input_1":"root:in/l/part1.csv"},"name":"L"},{"binding":{"input_1":"root:in/part2.csv","old":"root:in/part1.csv"},"name":"U"}"#;
    let doc = format!(
        r#"{MAPPED},"params":[{},{}],"variants":[{variants}],"variables":[],"subroutines":[],"main":[{},{}]"#,
        file_param("old", "part1"),
        file_param("input_1", "part1"),
        importing(1, INPUT_1),
        exporting_to(3, OUT)
    );
    let digest = written(&mut t, &base, &doc);
    let (_, why) = refused(try_out(&mut t, &digest, &[("variant", s("L"))]));
    assert!(why.starts_with("recorded_input") && why.contains("from the variant"), "{why}");
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[("variant", s("U"))])), "part2");
    let both = obj(&[("input_1", s("root:in/part2.csv")), ("old", s("root:in/part1.csv"))]);
    assert_eq!(measured(&base, try_out(&mut t, &digest, &[("inputs", both), RECORDED])), "part2");
}

/// Two exports to one file, one after the other, are known to fail before the first step.
#[test]
fn a_run_writes_no_file_twice() {
    let base = two_parts("programs-same-file");
    let mut t = open(&base, true);
    let main = [importing(1, INPUT_1), exporting_to(3, OUT), exporting_to(4, OUT)].join(",");
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let (_, why) = refused(try_out(&mut t, &digest, &[input("part2")]));
    assert!(why.starts_with("output_unusable") && why.contains("two steps write it"), "{why}");
}

/// A batch whose process died, or was cancelled, after a run had written its first file goes on: the run that
/// measures the part again gives its files other names, and the batch says which ones count. A row that was not cut
/// off is refused if its name is taken, and the refusal says what to do.
#[test]
fn what_an_interrupted_run_wrote_does_not_stop_the_resume() {
    for killed in [true, false] {
        let base = two_parts("programs-interrupted");
        let mut t = open(&base, true);
        let main = [
            importing(1, INPUT_1),
            exporting_to(2, "root:work/{serial}.dfq"),
            exporting_to(3, "root:work/{serial}-again.dfq"),
        ];
        let param = file_param("input_1", "part1");
        let main = main.join(",");
        let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
        let digest = written(&mut t, &base, &doc);
        done(life(&mut t, "register", WRITTEN, &digest));
        done(life(&mut t, "release", WRITTEN, &digest));
        drop(t);
        // The step that is told of has begun when a cancellation comes.
        let (die_at, cancel_at) = (killed.then_some(3), (!killed).then_some(2));
        let (mut t, _) = open_desk(&base, false, Script { die_at, cancel_at, ..Script::default() });
        let row = |n: &str| obj(&[input("part2"), ("serial", s(n))]);
        let ask = obj(&[("bindings", CValue::Arr(vec![row("A"), row("B")])), ("program", s(WRITTEN))]);
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let answer = send(&mut t, "program.run_batch@1", ask);
            drop(t);
            answer
        }));
        assert_eq!(ran.is_err(), killed);
        let first = std::fs::read(base.join("A.dfq")).unwrap();
        assert!(!base.join("A-again.dfq").exists());
        std::fs::write(base.join("B.dfq"), "somebody's").unwrap();

        let mut t = open(&base, false);
        let resumed = done(send(&mut t, "program.resume_batch@1", obj(&[])));
        assert_eq!(states(&resumed), ["succeeded", "failed"], "{resumed:?}");
        let codes = text_in(&resumed, "warnings", "code");
        assert!(codes.contains(&"other_names".to_owned()), "{resumed:?}");
        assert_eq!(std::fs::read(base.join("A.dfq")).unwrap(), first);
        let Some(CValue::Arr(rows)) = field(&resumed, "runs") else { panic!() };
        let end = text(&rows[0], "run_id").rsplit('-').next().unwrap().to_owned();
        assert!(!base.join("A-again.dfq").exists(), "all files of a run have the same ending");
        let told = text_in(&resumed, "warnings", "message").concat();
        for name in ["A", "A-again"].map(|n| format!("{n}-resumed-{end}.dfq")) {
            assert!(base.join(&name).exists() && told.contains(&name), "{name}: {told}");
        }
        assert!(
            told.contains("row 1 was measured again") && told.contains("still under root:work/A-again.dfq"),
            "{told}"
        );
        assert_eq!(std::fs::read(base.join("B.dfq")).unwrap(), b"somebody's");
        let Some(CValue::Arr(runs)) = field(&resumed, "runs") else { panic!() };
        let error = text(&runs[1], "error");
        assert!(error.contains("B.dfq"), "{error}");
        std::fs::remove_file(base.join("B.dfq")).unwrap();
        let last = done(send(&mut t, "program.resume_batch@1", obj(&[])));
        assert_eq!(states(&last), ["succeeded", "succeeded"]);
        // Whoever looks later is told the same.
        drop(t);
        let shown = done(send(&mut open(&base, false), "program.show_batch@1", obj(&[])));
        assert_eq!(field(&shown, "warnings"), field(&last, "warnings"));
    }
}

/// D-125, 11: what a person exported by hand before the batch is no file of its interrupted run, though the branch
/// of the run has that entry in its history.
#[test]
fn a_file_exported_by_hand_survives_a_resume() {
    let base = two_parts("programs-by-hand");
    let mut t = open(&base, true);
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(2, "root:work/{serial}.dfq"));
    let main = format!("{main},{}", exporting_to(3, "root:work/{serial}-again.dfq"));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let part = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("Caliper")),
    ];
    go(&mut t, "import.results_csv@1", &part);
    go(&mut t, "export.results_aqdef@1", &[("stages", s("active")), ("target", s("root:work/hand.dfq"))]);
    drop(t);
    let was = std::fs::read(base.join("hand.dfq")).unwrap();
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(2), ..Script::default() });
    let row = obj(&[input("part2"), ("serial", s("A"))]);
    let ask = obj(&[("bindings", CValue::Arr(vec![row])), ("program", s(WRITTEN))]);
    assert_eq!(states(&done(send(&mut t, "program.run_batch@1", ask))), ["cancelled"]);
    drop(t);
    let resumed = done(send(&mut open(&base, false), "program.resume_batch@1", obj(&[])));
    assert_eq!(states(&resumed), ["succeeded"], "{resumed:?}");
    assert_eq!(std::fs::read(base.join("hand.dfq")).unwrap(), was);
    let told = text_in(&resumed, "warnings", "message").concat();
    assert!(told.contains("A.dfq") && !told.contains("hand"), "{told}");
}

/// Registers and releases the program [`WRITTEN`].
fn release(t: &mut Track, digest: &str) {
    done(life(t, "register", WRITTEN, digest));
    done(life(t, "release", WRITTEN, digest));
}

fn batch_of(serials: &[&str]) -> CValue {
    let row = |n: &&str| obj(&[input("part2"), ("serial", s(n))]);
    obj(&[("bindings", CValue::Arr(serials.iter().map(row).collect())), ("program", s(WRITTEN))])
}

fn resume(base: &Path) -> CValue {
    done(send(&mut open(base, false), "program.resume_batch@1", obj(&[])))
}

/// D-125, 11: the last file of a part is written, and the process dies before it writes how the run ended. The part is
/// measured again, its first file stays as it is, and the batch says which one counts.
#[test]
fn a_run_that_died_between_its_last_file_and_its_end_is_resumed() {
    let base = two_parts("programs-died-at-the-end");
    let mut t = open(&base, true);
    let html = ("report.export_html", r#""name":{"literal":"{serial}.html"}"#);
    let digest = reporting(&mut t, &base, &[html]);
    release(&mut t, &digest);
    drop(t);
    let (mut t, _) = open_desk(&base, false, Script { die_after: Some(2), ..Script::default() });
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        send(&mut t, "program.run_batch@1", batch_of(&["A", "B"]))
    }));
    assert!(ran.is_err());
    let first = std::fs::read(base.join("A.html")).unwrap();
    let resumed = resume(&base);
    assert_eq!(states(&resumed), ["succeeded", "succeeded"], "{resumed:?}");
    assert_eq!(std::fs::read(base.join("A.html")).unwrap(), first);
    let Some(CValue::Arr(runs)) = field(&resumed, "runs") else { panic!() };
    let end = text(&runs[0], "run_id").rsplit('-').next().unwrap().to_owned();
    let own = format!("A-resumed-{end}.html");
    assert!(base.join(&own).exists() && base.join("B.html").exists());
    let told = text_in(&resumed, "warnings", "message").concat();
    assert!(told.contains(&own) && told.contains("still under root:work/A.html"), "{told}");
    // One for each part, and the one that was cut off.
    let pages = all_files(&base).into_keys().filter(|p| p.extension().is_some_and(|e| e == "html")).count();
    assert_eq!(pages, 3);
}

/// D-125, 11: a run that was cut off before it wrote anything leaves no name that is taken, so its part gets the
/// names of the program. What the project exported before the run under other names does not count as the run's.
#[test]
fn a_run_that_wrote_nothing_needs_no_other_names() {
    let base = two_parts("programs-wrote-nothing");
    let mut t = open(&base, true);
    let param = file_param("input_1", "part1");
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(2, "root:work/{serial}.dfq"));
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    release(&mut t, &digest);
    let part = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("Caliper")),
    ];
    go(&mut t, "import.results_csv@1", &part);
    go(&mut t, "export.results_aqdef@1", &[("stages", s("active")), ("target", s("root:work/hand.dfq"))]);
    drop(t);
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(1), ..Script::default() });
    assert_eq!(states(&done(send(&mut t, "program.run_batch@1", batch_of(&["A"])))), ["cancelled"]);
    drop(t);
    let resumed = resume(&base);
    assert_eq!(states(&resumed), ["succeeded"], "{resumed:?}");
    assert!(base.join("A.dfq").exists() && text_in(&resumed, "warnings", "code").is_empty(), "{resumed:?}");
}

/// D-125, 11: the run was cut off before it wrote, and somebody else took the name since. The part is measured all
/// the same, and that file stays.
#[test]
fn a_name_that_somebody_took_does_not_stop_a_part_that_was_cut_off() {
    let base = two_parts("programs-name-taken");
    let mut t = open(&base, true);
    let param = file_param("input_1", "part1");
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(2, "root:work/{serial}.dfq"));
    let main = format!("{main},{}", exporting_to(3, "root:work/{serial}-{run}.dfq"));
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    release(&mut t, &digest);
    drop(t);
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(1), ..Script::default() });
    assert_eq!(states(&done(send(&mut t, "program.run_batch@1", batch_of(&["A"])))), ["cancelled"]);
    drop(t);
    std::fs::write(base.join("A.dfq"), "somebody's").unwrap();
    let resumed = resume(&base);
    assert_eq!(states(&resumed), ["succeeded"], "{resumed:?}");
    assert_eq!(std::fs::read(base.join("A.dfq")).unwrap(), b"somebody's");
    assert_eq!(text_in(&resumed, "warnings", "code"), ["other_names"]);
    // No other run has a name with the ID of this one, so it needs no ending.
    let Some(CValue::Arr(runs)) = field(&resumed, "runs") else { panic!() };
    let own = format!("A-{}.dfq", text(&runs[0], "run_id"));
    assert!(base.join(&own).exists() && !format!("{:?}", field(&resumed, "warnings")).contains(&own), "{resumed:?}");
}

/// D-125, 15: a file that appears while the part is measured stops its export. That is no fault of the part, so a
/// resume measures it again. A part whose own file is bad is left as it is.
#[test]
fn a_part_whose_file_could_not_be_written_is_measured_again() {
    let base = two_parts("programs-not-written");
    let mut t = open(&base, true);
    let param = file_param("input_1", "part1");
    let main =
        [importing(1, INPUT_1), exporting_to(2, "root:work/{serial}.dfq"), exporting_to(3, "root:work/{serial}-b.dfq")];
    let main = main.join(",");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    release(&mut t, &digest);
    drop(t);
    std::fs::write(base.join("in/bad.csv"), "nonsense\n").unwrap();
    let change_at = Some((3, base.join("A-b.dfq"), "somebody's".to_owned()));
    let (mut t, _) = open_desk(&base, false, Script { change_at, ..Script::default() });
    let rows = [("part2", "A"), ("bad", "B")].map(|(file, n)| obj(&[input(file), ("serial", s(n))]));
    let ask = obj(&[("bindings", CValue::Arr(rows.into())), ("program", s(WRITTEN))]);
    let ran = done(send(&mut t, "program.run_batch@1", ask));
    assert_eq!(states(&ran), ["failed", "failed"], "{ran:?}");
    let Some(CValue::Arr(runs)) = field(&ran, "runs") else { panic!() };
    assert!(text(&runs[0], "error").contains("no run replaces a file"), "{ran:?}");
    let first = text(&runs[0], "run_id");
    drop(t);
    let shown = done(send(&mut open(&base, false), "program.get_run_state@1", obj(&[("run", s(&first))])));
    assert_eq!((text(&shown, "state"), field(&shown, "can_resume")), ("failed".into(), Some(CValue::Bool(true))));
    let was = std::fs::read(base.join("A.dfq")).unwrap();
    let resumed = resume(&base);
    assert_eq!(states(&resumed), ["succeeded", "failed"], "{resumed:?}");
    assert_eq!(text_in(&resumed, "warnings", "code"), ["other_names"]);
    let Some(CValue::Arr(again)) = field(&resumed, "runs") else { panic!() };
    assert_eq!(field(&again[0], "attempts"), Some(CValue::Arr(vec![s(&first)])));
    assert_eq!(field(&again[1], "run_id"), field(&runs[1], "run_id"), "the bad file is not read again");
    assert_eq!(std::fs::read(base.join("A.dfq")).unwrap(), was);
    assert_eq!(std::fs::read(base.join("A-b.dfq")).unwrap(), b"somebody's");
    let again = refused(send(&mut open(&base, false), "program.resume_batch@1", obj(&[]))).1;
    assert!(again.starts_with("batch_complete"), "{again}");
}

/// D-125, 11 and 15: the names of the files are known before a run also where a parameter gives them, so the rules
/// of a resume hold for them too.
#[test]
fn a_name_that_a_parameter_gives_follows_the_rules_of_a_resume() {
    let base = two_parts("programs-name-of-a-parameter");
    let mut t = open(&base, true);
    let html = ("report.export_html", r#""name":{"literal":"{serial}.html"}"#);
    let csv = ("report.export_csv", r#""base":{"literal":"{serial}"}"#);
    let mut digest = reporting(&mut t, &base, &[html, csv]);
    for (n, arg, name) in [(2, "name", "page"), (3, "base", "tables")] {
        let ask = [
            ("arg", s(arg)),
            ("expected_digest", s(&digest)),
            ("name", s(name)),
            ("program", s(WRITTEN)),
            ("step", s(&written_step(n))),
        ];
        digest = text(&go(&mut t, "program.lift_value@1", &ask).1, "draft_digest");
    }
    // Without a serial there is no name.
    assert!(refused(try_out(&mut t, &digest, &[input("part2")])).1.starts_with("serial_missing"));
    release(&mut t, &digest);
    drop(t);
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(3), ..Script::default() });
    let cut = done(send(&mut t, "program.run_batch@1", batch_of(&["A", "B"])));
    assert_eq!(states(&cut), ["cancelled", "pending"], "{cut:?}");
    drop(t);
    std::fs::write(base.join("B.html"), "somebody's").unwrap();
    let resumed = resume(&base);
    assert_eq!(states(&resumed), ["succeeded", "failed"], "{resumed:?}");
    let told = text_in(&resumed, "warnings", "message").concat();
    let Some(CValue::Arr(runs)) = field(&resumed, "runs") else { panic!() };
    let end = text(&runs[0], "run_id").rsplit('-').next().unwrap().to_owned();
    for name in ["A.html".to_owned(), format!("A-resumed-{end}.html"), format!("A-resumed-{end}-01.csv")] {
        assert!(told.contains(&name) && base.join(&name).exists(), "{name}: {told}");
    }
    let error = text(&runs[1], "error");
    assert!(error.contains("output_unusable") && error.contains("B.html"), "{error}");
    std::fs::rename(base.join("B.html"), base.join("B-of-somebody.html")).unwrap();
    assert_eq!(states(&resume(&base)), ["succeeded", "succeeded"]);
    assert!(words_of(&std::fs::read(base.join("B.html")).unwrap()).contains("0.0345"));
}

/// A small disk, for as long as it is held.
#[cfg(target_os = "linux")]
struct SmallDisk(std::path::PathBuf);

#[cfg(target_os = "linux")]
impl SmallDisk {
    fn sudo(args: &[&str]) -> bool {
        let run = |c: &mut std::process::Command| c.output().is_ok_and(|o| o.status.success());
        run(std::process::Command::new(args[0]).args(&args[1..]))
            || run(std::process::Command::new("sudo").arg("-n").args(args))
    }

    /// `None` after it has said so.
    fn at(at: std::path::PathBuf, kib: usize) -> Option<SmallDisk> {
        std::fs::create_dir_all(&at).unwrap();
        let (place, size) = (at.to_str().unwrap(), format!("size={kib}k,mode=777"));
        if SmallDisk::sudo(&["mount", "-t", "tmpfs", "-o", &size, "tmpfs", place]) {
            return Some(SmallDisk(at));
        }
        assert!(std::env::var_os("FID_NEEDS_SMALL_DISK").is_none(), "this user may not mount a disk");
        eprintln!("skipped: no right to mount a small disk");
        None
    }
}

#[cfg(target_os = "linux")]
impl Drop for SmallDisk {
    fn drop(&mut self) {
        SmallDisk::sudo(&["umount", self.0.to_str().unwrap()]);
    }
}

/// D-125, 15: every export that a program can have says `internal/storage` on a full disk, by which a batch that is
/// resumed measures the part again, and leaves nothing behind. With space it writes.
#[cfg(target_os = "linux")]
#[test]
fn every_export_says_that_the_disk_is_full() {
    let base = two_parts("programs-small-disk");
    let Some(small) = SmallDisk::at(base.join("small"), 64) else { return };
    let mesh = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
    std::fs::copy(mesh, base.join("in/cube.3mf")).unwrap();
    let mut t = open(&base, true);
    let project = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap().location().uuid().to_owned();
    let things = shared_things(&mut t, &[("$PROJ".to_string(), project)]);
    std::fs::write(
        base.join("in/k.dfq"),
        "K0100 1\nK1001 BRACKET\nK1900 source_software=C 1\nK2001/1 A\nK2142/1 mm\nK0001/1/1 1,5\n",
    )
    .unwrap();
    let part = [("create_missing", CValue::Bool(true)), ("source", s("root:in/k.dfq"))];
    go(&mut t, "import.results_aqdef@1", &part);
    let qif = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif/json/cmd/ok.json");
    std::fs::copy(qif, base.join("in/qif.json")).unwrap();
    go(&mut t, "import.qif_json@1", &[("source", s("root:in/qif.json"))]);
    let document = of_type(&mut t, "qif.document").remove(0);
    // A cloud is exported, and a point set that was typed in is not.
    let typed = of_type(&mut t, "geo.point_set");
    std::fs::write(base.join("in/points.csv"), "x,y,z\n0,0,0\n10,0,0\n10,5,0\n0,5,1\n").unwrap();
    let args = ARGUMENTS.iter().find(|(c, _)| *c == "import.cloud_ascii").unwrap().1;
    done(send(&mut t, "import.cloud_ascii@1", given(args, &things)));
    let cloud = of_type(&mut t, "geo.point_set").into_iter().find(|id| !typed.contains(id)).unwrap();
    let files = || all_files(&small.0).len();
    let exports = ARGUMENTS.iter().filter(|(c, _)| c.starts_with("export.") || c.starts_with("report.export_"));
    let mut tried = 0;
    for (name, args) in exports {
        // The full disk is a root of its own, whose names have no placeholder outside of a run.
        let args = args.replace("root:work", "root:small").replace("{run}", "x");
        let args = match *name {
            "export.qif_json" => args.replace("$E", &document),
            name if name.starts_with("export.cloud_") => args.replace("$E", &cloud),
            _ => args,
        };
        let ask = given(&args, &things);
        // This one writes into a folder that has to be there.
        if *name == "export.results_piweb" {
            std::fs::create_dir(small.0.join("x")).unwrap();
        }
        std::fs::write(small.0.join("fill"), vec![1; 64 << 10]).unwrap();
        let e = send(&mut t, &format!("{name}@1"), ask.clone());
        let why = (detail(&e, "bus_code"), detail(&e, "bus_reason"));
        assert_eq!(why, (Some("internal".into()), Some("storage".into())), "{name}: {e:?}");
        assert_eq!(files(), 1, "{name}");
        std::fs::remove_file(small.0.join("fill")).unwrap();
        done(send(&mut t, &format!("{name}@1"), ask));
        assert!(files() > 0, "{name}");
        for file in std::fs::read_dir(&small.0).unwrap().map(|e| e.unwrap().path()) {
            if file.is_dir() {
                std::fs::remove_dir_all(file).unwrap()
            } else {
                std::fs::remove_file(file).unwrap()
            }
        }
        tried += 1;
    }
    assert!(tried >= 9, "{tried}");
}

/// D-125, 15: the disk of the project has no room for the files of a part. The rows stay open, whichever copy failed.
#[cfg(target_os = "linux")]
#[test]
fn a_part_whose_file_has_no_room_in_the_project_is_measured_again() {
    let base = two_parts("programs-project-disk");
    let mut t = open(&base, true);
    let param = file_param("input_1", "part1");
    let main = importing(1, INPUT_1);
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    release(&mut t, &digest);
    drop(t);
    // The files have a column that nobody asks for, so that they need room.
    let mut any = 0x9e37_79b9_7f4a_7c15_u64;
    let mut part = || {
        // Numbers that no compression makes short (xorshift64).
        let mut long = || {
            let mut out = String::new();
            while out.len() < 60 << 10 {
                any ^= any << 13;
                any ^= any >> 7;
                any ^= any << 17;
                out += &any.to_string();
            }
            out
        };
        let rows: String = (0..32).map(|i| format!("N{i:02};0,0345;mm;{}\n", long())).collect();
        let file = format!("characteristic_id;actual;unit;note\n{rows}");
        std::fs::write(base.join("in/part2.csv"), &file).unwrap();
        file.len()
    };
    std::fs::rename(base.join("p"), base.join("moved")).unwrap();
    let Some(disk) = SmallDisk::at(base.join("p"), 48 << 10) else { return };
    let copied = std::process::Command::new("cp").arg("-a").arg(base.join("moved/.")).arg(&disk.0).status();
    assert!(copied.unwrap().success());
    // Whichever write finds the disk full, no part is lost.
    let mut kinds = std::collections::BTreeSet::new();
    for (step, more) in [0, 16, 48, 96, 144, 250, 500, 800, 1300].into_iter().enumerate() {
        // Each part is another file, since the project keeps one content once.
        let left = part() + (more << 10);
        let fill = |bytes: usize| std::fs::write(disk.0.join("fill"), vec![1; bytes]);
        let mut size = 48 << 20;
        while fill(size).is_err() {
            size -= 64 << 10;
        }
        fill(size - left).unwrap();
        let ask = batch_of(&[&format!("S{step}")]);
        let ran = send(&mut open(&base, false), "program.run_batch@1", ask);
        std::fs::remove_file(disk.0.join("fill")).unwrap();
        let Some(ran) = ran.result else {
            kinds.insert("the call".to_owned());
            assert_eq!(states(&resume(&base)), ["succeeded"]);
            continue;
        };
        if states(&ran) == ["failed"] {
            let Some(CValue::Arr(runs)) = field(&ran, "runs") else { panic!() };
            kinds.insert(text(&runs[0], "error").chars().take(40).collect());
            assert_eq!(states(&resume(&base)), ["succeeded"], "{ran:?}");
        }
    }
    assert!(kinds.len() >= 2, "{kinds:?}");
}

/// Without an ID, a resume takes the batch that was cut off before one whose part could not write its file.
#[test]
fn a_batch_that_was_cut_off_comes_before_one_that_could_not_write() {
    let base = two_parts("programs-cut-first");
    let mut t = open(&base, true);
    let param = file_param("input_1", "part1");
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(2, "root:work/{serial}.dfq"));
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    release(&mut t, &digest);
    drop(t);
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(1), ..Script::default() });
    let cut = done(send(&mut t, "program.run_batch@1", batch_of(&["A"])));
    assert_eq!(states(&cut), ["cancelled"]);
    drop(t);
    let change_at = Some((2, base.join("B.dfq"), "somebody's".to_owned()));
    let (mut t, _) = open_desk(&base, false, Script { change_at, ..Script::default() });
    let other = done(send(&mut t, "program.run_batch@1", batch_of(&["B"])));
    assert_eq!(states(&other), ["failed"]);
    drop(t);
    for batch in [cut, other] {
        assert_eq!(text(&resume(&base), "batch_id"), text(&batch, "batch_id"));
    }
}

/// D-125, 13: a run that goes past a step says nothing of it, so the step is still compared with the run that carried
/// it out. An import and an export can give other numbers with another `fid` too.
#[test]
fn a_run_that_goes_past_a_step_does_not_hide_that_it_may_have_changed() {
    let base = two_parts("programs-past-a-step");
    let mut t = open(&base, true);
    let params = format!(r#"{},{{"name":"write","required":true,"type":"boolean"}}"#, file_param("input_1", "part1"));
    let choice = format!(
        r#"{{"branches":[{{"body":[{}],"cond":"write"}}],"else_body":[],"kind":"if","step_id":"{}"}}"#,
        exporting_to(3, OUT),
        written_step(2)
    );
    let main = format!("{},{choice}", importing(1, INPUT_1));
    let doc = format!(r#"{MAPPED},"params":[{params}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    release(&mut t, &digest);
    drop(t);
    let run = |t: &mut Track, write: bool| {
        let binding = [("input_1", s("root:in/part2.csv")), ("write", CValue::Bool(write))];
        let ran = done(send(
            t,
            "program.run@1",
            obj(&[("binding", obj(&binding)), ("program", s(WRITTEN)), ("serial", s("S"))]),
        ));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        text_in(&ran, "warnings", "message").concat()
    };
    let mut t = open_older(&base, Script::default());
    assert_eq!(run(&mut t, true), "");
    drop(t);
    let mut t = open(&base, false);
    assert!(run(&mut t, false).contains("whether step 1 still calculates as then"));
    assert_eq!(run(&mut t, false), "");
    assert!(run(&mut t, true).contains("whether step 3 still calculates as then"));
    assert_eq!(run(&mut t, true), "");
}

/// D-125, 13: a new version of the program has the same steps under new IDs, and another `fid` runs it.
#[test]
fn a_new_version_of_a_program_does_not_hide_that_a_step_may_have_changed() {
    let base = two_parts("programs-new-ids");
    let param = file_param("input_1", "part1");
    let version = |first: u32| {
        let main = format!("{},{}", importing(first, INPUT_1), exporting_to(first + 1, OUT));
        format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#)
    };
    let run = |t: &mut Track| {
        let ran = done(send(t, "program.run@1", obj(&[input("part2"), ("program", s(WRITTEN)), ("serial", s("S"))])));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        text_in(&ran, "warnings", "message").concat()
    };
    let mut t = open(&base, true);
    let digest = written(&mut t, &base, &version(1));
    release(&mut t, &digest);
    drop(t);
    assert_eq!(run(&mut open_older(&base, Script::default())), "");
    let mut t = open(&base, true);
    done(life(&mut t, "open_draft", WRITTEN, &digest));
    let shared = format!(r#""shared_files":{{"root:in/map.json":"{}"}}"#, held(&base, "in/map.json"));
    let next = version(11).replacen(r#""title":"T""#, &format!(r#"{shared},"title":"T""#), 1);
    let file = format!(r#"{{"format":"fid-program","format_version":1,"program_id":"{WRITTEN}",{next}}}"#);
    std::fs::write(base.join("in/prog.json"), file).unwrap();
    let import = [("expected_digest", s(&digest)), ("source", s("root:in/prog.json"))];
    let digest = text(&go(&mut t, "program.import_draft@1", &import).1, "draft_digest");
    release(&mut t, &digest);
    assert!(run(&mut t).contains("whether steps 1, 2 still calculate as then"));
    assert_eq!(run(&mut t), "");
}

/// D-125, 14: what an operator entered and what the caller gave are inputs of this part. A value of a variant was
/// written with the program and is none.
#[test]
fn a_run_says_what_came_from_an_answer_or_a_value_and_not_from_a_variant() {
    let base = two_parts("programs-came-from");
    let mut t = open(&base, true);
    let ask = format!(
        r#"{{"descriptor":{{"fields":[{{"label":"Points","name":"read","response":"text"}}],"format":"operator-v1","prompt":"Read."}},"kind":"operator","step_id":"{}"}}"#,
        written_step(1)
    );
    let set = |n: u32, name: &str, of: &str| {
        format!(
            r#"{{"args":{{"coordinates":{{"expr":"{of}"}},"name":{{"literal":"{name}"}},"unit":{{"literal":"mm"}}}},"command":"geo.create_point_set","kind":"invoke","major":1,"step_id":"{}"}}"#,
            written_step(n)
        )
    };
    let main = [ask, set(2, "a", "read"), set(3, "b", "given")].join(",");
    let params = r#"{"name":"given","required":true,"type":"string"}"#;
    let variants = r#"{"binding":{"given":"0 0 0; 1 0 0"},"name":"V"}"#;
    let read = r#"{"name":"read","type":"string"}"#;
    let doc = format!(
        r#""meta":{{"title":"T"}},"params":[{params}],"variants":[{variants}],"variables":[{read}],"subroutines":[],"main":[{main}]"#
    );
    let digest = written(&mut t, &base, &doc);
    drop(t);
    let rows = |more: (&str, CValue)| {
        let answers = vec![obj(&[("read", s("0 0 0; 0 2 0"))])];
        let (mut t, _) = open_desk(&base, true, Script { answers, ..Script::default() });
        let ran = done(try_out(&mut t, &digest, &[more]));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        drop(t);
        let all = entries(&base.join("p"));
        let branch = text(&ran, "branch");
        let end = all.iter().find(|e| e.0 == branch && e.1 == "project.finalise_run").unwrap();
        let Some(CValue::Arr(rows)) = field(&end.2, "from_inputs") else { panic!("{end:?}") };
        let mut got: Vec<_> = rows.iter().map(|r| [text(r, "step"), text(r, "parameter"), text(r, "input")]).collect();
        got.sort();
        got.dedup();
        got
    };
    let row = |n: u32, input: &str| [written_step(n), "coordinates".to_owned(), input.to_owned()];
    let answered = row(2, &format!("answer:{}", written_step(1)));
    let given = obj(&[("given", s("0 0 0; 1 0 0"))]);
    assert_eq!(rows(("binding", given)), [answered.clone(), row(3, "given")]);
    assert_eq!(rows(("variant", s("V"))), [answered]);
}

/// D-125, 13: the commands that need no word about their calculation are commands of a program whose registry row
/// has none. Every other command without one counts as one of which nobody can tell.
#[test]
fn a_command_that_calculates_nothing_names_nothing() {
    use std::collections::BTreeSet;
    let defs = fid_compose::workspace_defs().unwrap();
    for id in fid_run::recalc::NO_CALCULATION {
        let def = defs.iter().find(|d| d.id == *id).unwrap_or_else(|| panic!("{id}"));
        assert!(def.algorithms.is_empty(), "{id}");
    }
    let harmless = |id: &str| fid_run::recalc::NO_CALCULATION.contains(&id);
    let stages = fid_program::stage::ALLOWED.iter().chain(&fid_program::stage::CONDITIONAL);
    let allowed: BTreeSet<&str> = stages.filter_map(|c| c.split('@').next()).collect();
    let nameless = defs.iter().filter(|d| allowed.contains(d.id.as_str()) && d.algorithms.is_empty());
    let nameless: BTreeSet<&str> = nameless.map(|d| d.id.as_str()).filter(|id| !harmless(id)).collect();
    // This list only becomes shorter: a new command that calculates names its calculations in the registry.
    let known = "accept.check_fixes accept.import_timing align.create_frame align.set_parent \
        check.decide_result check.eval_diameter check.eval_radius check.record_decision cloud.estimate_normals \
        cloud.merge_clouds cloud.orient_normals cloud.register_global cloud.register_pair \
        cloud.remove_outliers cloud.split_cloud cloud.subsample_count cloud.subsample_curvature \
        cloud.subsample_grid cloud.subsample_random compare.edge_create_points compare.edge_trim \
        compare.extreme_search compare.point_add_label compare.point_add_labels_extremes compare.point_create \
        compare.point_evaluate compare.section_compare compare.section_create compare.section_fit_slice \
        compare.section_slice_cloud compare.surface_actual compare.surface_bin compare.surface_cad \
        compare.surface_preview compare.thickness_create_points compare.thickness_material \
        compare.thickness_stats compare.thickness_wall export.cad_step export.cloud_ascii export.cloud_e57 \
        export.cloud_las export.list_formats export.mesh_3mf export.mesh_obj export.mesh_ply export.mesh_stl \
        export.qif_json export.results_aqdef export.results_piweb gdt.build_drf gdt.create_characteristic \
        gdt.define_datum gdt.get_dmt_row gdt.get_drf gdt.get_result gdt.resolve_chain gdt.show_rules \
        geo.apply_transform geo.build_index geo.build_lod geo.combine_selection geo.convert_chunks \
        geo.convert_units geo.create_frame geo.create_point_set geo.delete_frame geo.describe_body \
        geo.describe_element geo.describe_selection geo.evaluate_curve geo.evaluate_surface \
        geo.extract_nominal geo.grow_selection geo.invert_point geo.project_points geo.query_box geo.query_knn \
        geo.query_radius geo.query_selection geo.resolve_transform geo.validate_body import.cad_step \
        import.cloud_ascii import.cloud_e57 import.cloud_las import.cloud_ptx import.file import.list_formats \
        import.mesh_3mf import.mesh_obj import.mesh_ply import.mesh_stl import.qif_json import.results_aqdef \
        import.results_csv import.score_fidelity mesh.check_defects mesh.clip_box mesh.clip_halfspace \
        mesh.close mesh.cut_curve mesh.cut_plane mesh.cut_selection mesh.delete_selection mesh.fill_hole \
        mesh.fill_holes mesh.invert_normals mesh.isolate_selection mesh.merge_meshes mesh.polygonize_cloud \
        mesh.polygonize_scans mesh.refine mesh.remove_noise mesh.remove_spikes mesh.repair \
        mesh.select_curvature mesh.select_on_surface mesh.select_patch mesh.select_visible mesh.smooth \
        mesh.thin migrate.fill_form migrate.import_form rdl.check_suite rdl.run_selftest \
        unc.bind_instrument_model unc.bind_model unc.compute_stack unc.declare_uncertainty \
        unc.derive_angle_model unc.derive_circle_model unc.derive_cmm_model unc.derive_distance_model \
        unc.derive_place_model";
    assert_eq!(nameless, known.split_whitespace().collect::<BTreeSet<_>>());
}

/// D-125, 16 and 17: two rows with one serial and different files are told, and whoever looks for a batch in the
/// wrong place hears where it is.
#[test]
fn a_batch_tells_of_one_serial_twice_and_an_agent_of_the_other_branch() {
    let base = two_parts("programs-one-serial");
    let mut t = open(&base, true);
    let param = file_param("input_1", "part1");
    let main = importing(1, INPUT_1);
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    release(&mut t, &digest);
    let nothing = refused(send(&mut t, "program.resume_batch@1", obj(&[]))).1;
    assert_eq!(nothing, "batch_not_found: main has no such batch");
    let rows = [("part1", "A"), ("part2", "B"), ("part2", "A")].map(|(f, n)| obj(&[input(f), ("serial", s(n))]));
    let ask = obj(&[("bindings", CValue::Arr(rows.into())), ("program", s(WRITTEN))]);
    let ran = done(send(&mut t, "program.run_batch@1", ask.clone()));
    let told = text_in(&ran, "warnings", "message").concat();
    assert!(told.contains("rows 1, 3 have the serial A and different files"), "{told}");
    assert!(!told.contains("the serial B"), "{told}");
    drop(t);
    done(send(&mut agent_session(&base, "robot"), "program.run_batch@1", ask));
    for agent in [true, false] {
        let mut t = if agent { agent_session(&base, "robot") } else { open(&base, false) };
        let why = refused(send(&mut t, "program.resume_batch@1", obj(&[]))).1;
        assert!(why.starts_with("batch_complete") && why.contains("started on agent/robot/1"), "{why}");
    }
}

/// Every file below `at`, but for the project, with what it holds. Links are not followed.
fn all_files(at: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for e in std::fs::read_dir(at).unwrap().map(|e| e.unwrap()) {
        let (path, kind) = (e.path(), e.file_type().unwrap());
        if kind.is_dir() && !["p", "in"].contains(&e.file_name().to_str().unwrap()) {
            out.extend(all_files(&path));
        } else if kind.is_file() {
            out.insert(path.clone(), std::fs::read(path).unwrap());
        }
    }
    out
}

/// D-125, 11: whatever became of the folders and links between the runs, a run and a resume leave every file that is
/// there as it is, and every part that was cut off can be measured again.
#[cfg(unix)]
#[test]
fn no_run_and_no_resume_touches_a_file_that_is_there() {
    // The same numbers in every run (xorshift64).
    fn below(any: &mut u64, n: u64) -> u64 {
        *any ^= *any << 13;
        *any ^= *any >> 7;
        *any ^= *any << 17;
        *any % n
    }
    // More of them: `MOVED_SEEDS="5 104" cargo test -p fid-compose --test programs no_run_and_no_resume`.
    let seeds = std::env::var("MOVED_SEEDS").unwrap_or_else(|_| "1 4".into());
    let seeds: Vec<u64> = seeds.split_whitespace().map(|n| n.parse().unwrap()).collect();
    let mut resumed = 0;
    for seed in seeds[0]..=seeds[1] {
        let base = two_parts(&format!("programs-moved-{seed}"));
        let folders = ["out", "out2", "out/in-it"].map(|f| base.join(f));
        folders.iter().for_each(|f| std::fs::create_dir_all(f).unwrap());
        let cur = base.join("cur");
        std::os::unix::fs::symlink(&folders[0], &cur).unwrap();
        let mut t = open(&base, true);
        let main = [
            importing(1, INPUT_1),
            exporting_to(2, "root:work/cur/{serial}.dfq"),
            exporting_to(3, "root:work/out/{serial}-b.dfq"),
        ];
        let (param, main) = (file_param("input_1", "part1"), main.join(","));
        let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
        let digest = written(&mut t, &base, &doc);
        done(life(&mut t, "register", WRITTEN, &digest));
        done(life(&mut t, "release", WRITTEN, &digest));
        drop(t);
        let mut any = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut log = vec![format!("seed {seed}")];
        for step in 0..14 {
            let what = if step == 13 { 6 } else { below(&mut any, 7) };
            let serial = ["A", "a", "B"][below(&mut any, 3) as usize];
            let before = all_files(&base);
            let mut moved = false;
            let say = match what {
                0 | 1 => {
                    let (mut t, _) = open_desk(
                        &base,
                        false,
                        Script { cancel_at: Some(2 + (below(&mut any, 2) as usize)), ..Script::default() },
                    );
                    let rows = CValue::Arr(vec![obj(&[input("part2"), ("serial", s(serial))])]);
                    let e = send(&mut t, "program.run_batch@1", obj(&[("bindings", rows), ("program", s(WRITTEN))]));
                    format!("batch of {serial}: {:?}", e.result.map(|v| states(&v)))
                }
                2 => {
                    let ask = [input("part2"), ("program", s(WRITTEN)), ("serial", s(serial))];
                    let e = send(&mut open(&base, false), "program.run@1", obj(&ask));
                    format!("run of {serial}: {:?}", e.outcome)
                }
                3 => {
                    let to = &folders[below(&mut any, 3) as usize];
                    std::fs::remove_file(&cur).unwrap();
                    std::os::unix::fs::symlink(to, &cur).unwrap();
                    format!("cur leads to {to:?}")
                }
                4 => {
                    moved = true;
                    std::fs::rename(&folders[0], base.join(format!("old-{step}"))).unwrap();
                    std::fs::create_dir_all(&folders[2]).unwrap();
                    "out moved away".to_owned()
                }
                5 => {
                    moved = true;
                    std::fs::rename(&folders[0], base.join("x")).unwrap();
                    std::fs::rename(&folders[1], &folders[0]).unwrap();
                    std::fs::rename(base.join("x"), &folders[1]).unwrap();
                    std::fs::create_dir_all(&folders[2]).unwrap();
                    "out and out2 exchanged".to_owned()
                }
                _ => {
                    let mut said = Vec::new();
                    loop {
                        let e = send(&mut open(&base, false), "program.resume_batch@1", obj(&[]));
                        let Some(ended) = e.result else { break };
                        let (now, run) = (all_files(&base), states(&ended));
                        // A row that never ran is refused if its name is taken; one that was cut off is not.
                        let CValue::Obj(o) = &ended else { panic!() };
                        let CValue::Arr(rows) = &o["runs"] else { panic!() };
                        let tried = format!("{:?}", field(&rows[0], "attempts")) != "Some(Arr([]))";
                        assert!(run == ["succeeded"] || !tried, "{ended:?}\n{log:#?}");
                        resumed += usize::from(run == ["succeeded"]);
                        said.push(format!("{run:?}, {} files", now.len()));
                        if run != ["succeeded"] {
                            break;
                        }
                    }
                    format!("resumed: {said:?}")
                }
            };
            log.push(say);
            let after = all_files(&base);
            if moved {
                let content = |all: &std::collections::BTreeMap<_, Vec<u8>>| all.len();
                assert_eq!(content(&before), content(&after));
            } else {
                for (file, held) in &before {
                    assert_eq!(after.get(file), Some(held), "{file:?}\n{log:#?}");
                }
            }
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
    assert!(resumed > 0);
}

/// The run that measures a part again also finds under its other name what an earlier step of it wrote.
#[test]
fn a_run_with_other_names_reads_its_own_files() {
    let base = two_parts("programs-own-other");
    // Files are read from an approved folder for reading only, so the folder is approved for both.
    let row = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(&path.to_string_lossy()))])
    };
    let rows = [row("work", "export", &base), row("in", "import", &base.join("in")), row("back", "import", &base)];
    let mut h = host(confirming_host(), PortKind::Cli, Roots::from_value(&CValue::Arr(rows.to_vec())).unwrap());
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let back = format!(
        r#"{{"args":{{"create_missing":{{"literal":true}},"source":{{"literal":"root:back/{{serial}}.dfq"}}}},"command":"import.results_aqdef","kind":"invoke","major":1,"step_id":"{}"}}"#,
        written_step(3)
    );
    let main = format!("{},{},{back}", importing(1, INPUT_1), exporting_to(2, "root:work/{serial}.dfq"));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    std::fs::write(base.join("A.dfq"), "no result at all").unwrap();
    let ask = [input("part2"), ("serial", s("A"))];
    assert!(refused(try_out(&mut t, &digest, &ask)).1.starts_with("output_unusable"));
    let ran = done(try_out(&mut t, &digest, &[&ask[..], &[("other_names", CValue::Bool(true))]].concat()));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    assert_eq!(std::fs::read(base.join("A.dfq")).unwrap(), b"no result at all");
}

/// One file under two serials, the file of the recorded part, and a file that names another part than the serial:
/// the answer, the list of runs and the report say so, and what the import warned of.
#[test]
fn a_run_says_what_speaks_against_its_file() {
    let base = two_parts("programs-same-file");
    let mut t = open(&base, true);
    let part = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("C")),
    ];
    go(&mut t, "import.results_csv@1", &part);
    let param = file_param("input_1", "part1");
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(2, OUT));
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    std::fs::copy(base.join("in/part2.csv"), base.join("in/copy.csv")).unwrap();
    for (file, serial, said) in [
        ("part1", "SN-7", Some("was imported into the project without a run before")),
        ("part2", "SN-8", None),
        ("part2", "SN-8", None),
        ("copy", "SN-9", Some("root:in/copy.csv was read before for serial SN-8")),
    ] {
        let ran = done(try_out(&mut t, &digest, &[input(file), ("serial", s(serial))]));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        let told = text_in(&ran, "warnings", "message");
        assert_eq!(told.len(), usize::from(said.is_some()), "{serial}: {told:?}");
        assert!(told.iter().all(|t| t.contains(said.unwrap())), "{told:?}");
        let state = go(&mut t, "program.get_run_state@1", &[("run", s(&text(&ran, "run_id")))]).1;
        assert_eq!(field(&state, "warnings"), field(&ran, "warnings"));
    }

    // A file that says itself which part it is of, with a field that the import does not know.
    let rows = "K0100 1\nK1001 SN-3\nK1900 source_software=C 1\nK2001/1 A\nK2142/1 mm\nK0001/1/1 1,010\nK0014/1/1 X7\n";
    std::fs::write(base.join("in/k.dfq"), rows).unwrap();
    let step = |n: u32, command: &str, args: &str| {
        let id = written_step(n);
        format!(
            r#"{{"args":{{{args}}},"bind":"b{n}","command":"{command}","kind":"invoke","major":1,"step_id":"{id}"}}"#
        )
    };
    let main = [
        step(1, "import.results_aqdef", r#""create_missing":{"literal":true},"source":{"expr":"input_1"}"#),
        step(
            2,
            "report.apply_template",
            r#""template":{"literal":"tmpl:char-table"},"title":{"literal":"T"},"version":{"literal":"1"}"#,
        ),
        step(
            3,
            "report.export_html",
            r#""name":{"literal":"r-{run}.html"},"resolved":{"expr":"b2.report_id"},"root":{"literal":"root:work"}"#,
        ),
    ];
    let param = r#"{"name":"input_1","required":true,"type":"data_handle"}"#;
    let main = main.join(",");
    let doc = format!(r#""meta":{{}},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let file = format!(r#"{{"format":"fid-program","format_version":1,"program_id":"{WRITTEN}",{doc}}}"#);
    std::fs::write(base.join("in/prog.json"), file).unwrap();
    let again = [("expected_digest", s(&digest)), ("source", s("root:in/prog.json"))];
    let digest = text(&go(&mut t, "program.import_draft@1", &again).1, "draft_digest");
    let own = ("inputs", obj(&[("input_1", s("root:in/k.dfq"))]));
    let ran = done(try_out(&mut t, &digest, &[own, ("serial", s("SN-2"))]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    assert_eq!(text_in(&ran, "warnings", "code"), ["other_part", "import_warning"], "{ran:?}");
    let told = text_in(&ran, "warnings", "message");
    // The piece is another one; the kind of part says nothing, since no other is known here.
    assert!(told[0].contains("names the piece X7") && !told[0].contains("SN-3"), "{told:?}");
    assert!(told[1].contains("kfield_unmapped (K0014/1/1 X7"), "{told:?}");
    let shown = words_of(&std::fs::read(base.join(format!("r-{}.html", text(&ran, "run_id")))).unwrap());
    let warned = shown.find("names the piece X7").unwrap_or_else(|| panic!("{shown}"));
    assert!(warned < shown.find("1 value").or(shown.find("The only value")).unwrap(), "{shown}");

    // The name of the part alone: the kind of part, until a run has had its serial there.
    let mut run = |name: &str, value: &str, serial: &str| {
        let rows =
            format!("K0100 1\nK1001 {name}\nK1900 source_software=C 1\nK2001/1 C01\nK2142/1 mm\nK0001/1/1 {value}\n");
        std::fs::write(base.join("in/k.dfq"), rows).unwrap();
        let own = ("inputs", obj(&[("input_1", s("root:in/k.dfq"))]));
        let ran = done(try_out(&mut t, &digest, &[own, ("serial", s(serial))]));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        text_in(&ran, "warnings", "message").concat()
    };
    assert_eq!(run("Bracket", "1,011", "SN-20"), "");
    assert_eq!(run("Bracket", "1,012", "SN-21"), "");
    assert_eq!(run("SN-22", "1,013", "SN-22"), "");
    assert!(run("SN-22", "1,014", "SN-23").contains("names the part SN-22, and the run was started for serial SN-23"));
    assert!(run("sn-24", "1,015", "SN-24").contains("as sn-24 and the run as SN-24"));
    // The kind of part of the earlier runs is still no serial.
    assert_eq!(run("Bracket", "1,016", "SN-25"), "");
}

/// D-125, 12: the runs of a program had one kind of part, so a file of another kind speaks against it each time, also
/// without a serial, and one stray file does not make a serial of the kind. A file without any characteristic that
/// the project knows is told too.
#[test]
fn a_run_says_that_its_file_is_of_another_kind_of_part() {
    let base = two_parts("programs-other-kind");
    let mut t = open(&base, true);
    let main = format!(
        r#"{{"args":{{"create_missing":{{"literal":true}},"source":{{"expr":"input_1"}}}},"command":"import.results_aqdef","kind":"invoke","major":1,"step_id":"{}"}}"#,
        written_step(1)
    );
    let param = r#"{"name":"input_1","required":true,"type":"data_handle"}"#;
    let doc = format!(r#""meta":{{}},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    let mut value = 0;
    let mut run = |t: &mut Track, name: &str, characteristic: &str, serial: Option<&str>| {
        value += 1;
        let name = if name.is_empty() { String::new() } else { format!("K1001 {name}\n") };
        let rows = format!(
            "K0100 1\n{name}K1900 source_software=C 1\nK2001/1 {characteristic}\nK2142/1 mm\nK0001/1/1 1,{value:03}\n"
        );
        std::fs::write(base.join("in/k.dfq"), rows).unwrap();
        let own = ("inputs", obj(&[("input_1", s("root:in/k.dfq"))]));
        let serial = serial.map(|n| ("serial", s(n)));
        let ran = done(try_out(t, &digest, &[own].into_iter().chain(serial).collect::<Vec<_>>()));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        text_in(&ran, "warnings", "message").concat()
    };
    // The first file has the serial in place of the kind.
    assert_eq!(run(&mut t, "S-1", "A", Some("S-1")), "");
    assert!(run(&mut t, "BRACKET", "A", Some("S-2")).contains("names the part BRACKET, and the run was started for"));
    assert_eq!(run(&mut t, "BRACKET", "A", Some("S-3")), "");
    assert_eq!(run(&mut t, "BRACKET", "A", None), "");
    for serial in [Some("S-4"), Some("S-5"), None] {
        let told = run(&mut t, "HOUSING", "A", serial);
        assert!(told.contains("the part HOUSING"), "{serial:?}: {told}");
    }
    assert_eq!(run(&mut t, "BRACKET ", "A", Some("S-6")), "");
    // The project itself has a value of A, and the file has only B.
    let part = [("create_missing", CValue::Bool(true)), ("source", s("root:in/k.dfq"))];
    go(&mut t, "import.results_aqdef@1", &part);
    let told = run(&mut t, "BRACKET", "B", Some("S-7"));
    let strange = "has the characteristic B, and none that the project knows, such as A";
    assert!(told.contains(strange), "{told}");
    // True of every row of a batch, it is told once.
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let row = |n: u32| {
        let rows =
            format!("K0100 1\nK1001 BRACKET\nK1900 source_software=C 1\nK2001/1 B\nK2142/1 mm\nK0001/1/1 2,00{n}\n");
        std::fs::write(base.join(format!("in/k{n}.dfq")), rows).unwrap();
        obj(&[("inputs", obj(&[("input_1", s(&format!("root:in/k{n}.dfq")))])), ("serial", s(&format!("T-{n}")))])
    };
    let ask = obj(&[("bindings", CValue::Arr((1..4).map(row).collect())), ("program", s(WRITTEN))]);
    let ran = done(send(&mut t, "program.run_batch@1", ask));
    let told: Vec<String> = text_in(&ran, "warnings", "message").into_iter().filter(|m| m.contains(strange)).collect();
    assert!(told.len() == 1 && told[0].starts_with("rows 1, 2, 3: "), "{told:?}");
}

/// A host of an older `fid`, made of other sources.
fn open_older(base: &Path, script: Script) -> Track {
    let older = Composition::workspace().unwrap().with_sources(fid_types::Digest::from_bytes([9; 32]));
    let desk = Desk(Arc::new(Mutex::new(script)), RunControl::new());
    let host = fid_compose::InProcessHost::with_host(plain_host(), PortKind::Cli, both_roots(base), older);
    let mut h = host.unwrap().with_run_desk(Box::new(desk));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// D-125, 13: the rest of a batch that another version of `fid` started says of which step nobody can tell whether it
/// calculates as then. The next run is like the last one and says nothing. A fit names its calculation, which is the
/// same in both, so nothing is said of it.
#[test]
fn a_run_says_that_a_step_may_calculate_otherwise_than_before() {
    let base = two_parts("programs-recalculated");
    let mesh = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
    std::fs::copy(mesh, base.join("in/cube.3mf")).unwrap();
    let mut t = open(&base, true);
    go(&mut t, "import.mesh_3mf@1", &[("source", s("root:in/cube.3mf"))]);
    let cube = meshes(&mut t).remove(0);
    let from = record(&mut t).0;
    go(&mut t, "mesh.smooth@1", &[("max_displacement", CValue::Num(0.001)), ("mesh", s(&cube))]);
    let table = [("template", s("tmpl:char-table")), ("title", s("Plane"))];
    let report = text(&go(&mut t, "report.apply_template@1", &table).1, "report_id");
    let page = [("name", s("page.html")), ("resolved", s(&report)), ("root", s("root:work"))];
    let to = go(&mut t, "report.export_html@1", &page).0;
    let mut make = || {
        let range = [("from", s(&from)), ("shared", CValue::Arr(vec![s(&cube)])), ("to", s(&to))];
        let made = go(&mut t, "program.from_journal@1", &range).1;
        let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
        let lifted = [("expected_digest", s(&digest)), ("program", s(&id))];
        let digest = text(&go(&mut t, "program.lift_parameters@1", &lifted).1, "draft_digest");
        (id, digest)
    };
    let (id, digest) = make();
    let (other, other_digest) = make();
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
    drop(t);
    let mut t = open_older(&base, Script::default());
    let first = done(send(&mut t, "program.run@1", obj(&[("program", s(&id)), ("serial", s("A"))])));
    assert_eq!(text(&first, "outcome"), "succeeded", "{first:?}");
    drop(t);
    let mut t = open_older(&base, Script { cancel_at: Some(1), ..Script::default() });
    let rows = CValue::Arr(["B", "C"].map(|n| obj(&[("serial", s(n))])).into());
    let cut = done(send(&mut t, "program.run_batch@1", obj(&[("bindings", rows), ("program", s(&id))])));
    assert_eq!(states(&cut), ["cancelled", "pending"], "{cut:?}");
    drop(t);

    let trial = |id: &str, digest: &str| {
        obj(&[("program", s(id)), ("program_digest", s(digest)), ("trial", CValue::Bool(true))])
    };
    let told = |v: &CValue| text_in(v, "warnings", "message").concat();
    let changed = "nobody can tell whether steps 1, 3 still calculate as then";
    // Neither a run that did not succeed nor one of another program is the last run.
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(4), ..Script::default() });
    let stopped = done(send(&mut t, "program.run@1", trial(&id, &digest)));
    assert_eq!((text(&stopped, "outcome").as_str(), told(&stopped).contains(changed)), ("cancelled", true));
    drop(t);
    let mut t = open(&base, false);
    assert_eq!(told(&done(send(&mut t, "program.run@1", trial(&other, &other_digest)))), "");
    let tried = done(send(&mut t, "program.run@1", trial(&id, &digest)));
    assert!(told(&tried).contains(changed), "{tried:?}");
    let ended = done(send(&mut t, "program.resume_batch@1", obj(&[])));
    assert_eq!(states(&ended), vec!["succeeded"; 2], "{ended:?}");
    let shown = done(send(&mut t, "program.show_batch@1", obj(&[("batch", s(&text(&cut, "batch_id")))])));
    for answer in [&ended, &shown] {
        let all = String::from_utf8(fid_canon::to_canonical_bytes(answer).unwrap()).unwrap();
        assert_eq!(all.matches(changed).count(), 1, "{all}");
        assert!(all.contains("algorithm_changed"), "{all}");
    }
    let next = done(send(&mut t, "program.run@1", obj(&[("program", s(&id))])));
    assert_eq!((text(&next, "outcome"), told(&next)), ("succeeded".into(), String::new()));
    // The pages of the trial and of the first part after the change have it at their top.
    let pages = std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().path());
    let pages = pages.filter(|p| p.extension().is_some_and(|x| x == "html"));
    let told = pages.filter(|p| words_of(&std::fs::read(p).unwrap()).contains(changed)).count();
    assert_eq!(told, 2);
}

/// Without an ID, a resume takes the batch that was cut off, not a later one that ended with a
/// refused entry.
#[test]
fn a_resume_finds_the_batch_that_was_cut_off() {
    let base = two_parts("programs-which-batch");
    let mut t = open(&base, true);
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, "root:work/{serial}.dfq"));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    drop(t);
    let batch = |serials: &[&str]| {
        let row = |n: &&str| obj(&[input("part2"), ("serial", s(n))]);
        obj(&[("bindings", CValue::Arr(serials.iter().map(row).collect())), ("program", s(WRITTEN))])
    };
    let cancelled = || Script { cancel_at: Some(1), ..Script::default() };
    let (mut t, _) = open_desk(&base, false, cancelled());
    let cut = done(send(&mut t, "program.run_batch@1", batch(&["A", "B"])));
    assert_eq!(states(&cut), ["cancelled", "pending"]);
    drop(t);
    // The second is cut off too, and a file gets in the way of its other row: its resume ends with that.
    let (mut t, _) = open_desk(&base, false, cancelled());
    let later = done(send(&mut t, "program.run_batch@1", batch(&["C", "D"])));
    drop(t);
    std::fs::write(base.join("D.dfq"), "in the way").unwrap();
    let mut t = open(&base, false);
    let resume = |t: &mut Track| done(send(t, "program.resume_batch@1", obj(&[])));
    let ended = resume(&mut t);
    assert_eq!(
        (text(&ended, "batch_id"), states(&ended)),
        (text(&later, "batch_id"), vec!["succeeded".into(), "failed".into()])
    );
    let first = resume(&mut t);
    assert_eq!((text(&first, "batch_id"), states(&first)), (text(&cut, "batch_id"), vec!["succeeded".into(); 2]));
    std::fs::remove_file(base.join("D.dfq")).unwrap();
    let last = resume(&mut t);
    assert_eq!((text(&last, "batch_id"), states(&last)), (text(&later, "batch_id"), vec!["succeeded".into(); 2]));
}

/// D-072: what an agent took into main can be undone in one step, and is still on its branch. If a release or a
/// batch came with it, undo says so and changes nothing: runs and files refer to them.
#[test]
fn undo_takes_the_work_of_an_agent_out_of_main() {
    let base = temp_dir("programs-agent-undo");
    let dir = new_project(&base);
    record(&mut open(&base, false));
    let state = |t: &mut Track| done(send(t, "project.list_elements@1", obj(&[])));
    let known = |t: &mut Track, id: &str| send(t, "program.check@1", obj(&[("program_id", s(id))])).outcome;
    let before = state(&mut open(&base, false));
    let mut t = agent_session(&base, "robot");
    done(send(&mut t, "program.record_start@1", obj(&[("title", s("T"))])));
    let points = parse(POINTS.as_bytes()).unwrap();
    done(send(&mut t, "geo.create_point_set@1", obj(&[("name", s("own")), ("points", points)])));
    let made = done(send(&mut t, "program.record_stop@1", obj(&[])));
    let (id, digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let review = [("all_unadopted", CValue::Bool(true)), ("program", s(&id)), ("reviewed_digest", s(&digest))];
    done(send(&mut t, "program.adopt_steps@1", obj(&review)));
    done(life(&mut t, "register", &id, &digest));
    let branches = || journal_headers(&dir).into_iter().filter_map(|h| text_at(&h, &["branch"]));
    let own = branches().rfind(|b| b.starts_with("agent/")).unwrap();
    let ask = promotion(&mut t, &own);
    done(send(&mut t, "journal.promote_branch@1", ask));
    drop(t);
    let mut t = open(&base, false);
    let with = state(&mut t);
    assert_ne!(with, before);
    assert_eq!(known(&mut t, &id), Outcome::Computed);
    done(send(&mut t, "journal.undo@1", obj(&[])));
    assert_eq!((state(&mut t), known(&mut t, &id)), (before, Outcome::Failed));
    done(send(&mut t, "journal.redo@1", obj(&[])));
    assert_eq!((state(&mut t), known(&mut t, &id)), (with, Outcome::Computed));
    drop(t);

    let mut t = agent_session(&base, "another");
    done(life(&mut t, "release", &id, &digest));
    let rows = CValue::Arr(vec![obj(&[]), obj(&[])]);
    let all = done(send(&mut t, "program.run_batch@1", obj(&[("bindings", rows), ("program", s(&id))])));
    assert_eq!(states(&all), ["succeeded", "succeeded"], "{all:?}");
    let own = branches().rfind(|b| b.starts_with("agent/")).unwrap();
    let ask = promotion(&mut t, &own);
    done(send(&mut t, "journal.promote_branch@1", ask));
    drop(t);
    let mut t = open(&base, false);
    let (reason, _) = refused(send(&mut t, "journal.undo@1", obj(&[])));
    assert!(["not_undoable", "released_record"].contains(&reason.as_str()), "{reason}");
    let shown = done(send(&mut t, "program.show_batch@1", obj(&[("batch", s(&text(&all, "batch_id")))])));
    assert_eq!(states(&shown), ["succeeded", "succeeded"]);
    // Every branch replays: main with the moves over the promotions, those of the agents, and those of the runs.
    let all: std::collections::BTreeSet<String> = branches().collect();
    assert_eq!(all.iter().filter(|b| b.starts_with("run/")).count(), 2, "{all:?}");
    for branch in &all {
        let report = done(send(&mut t, "journal.replay_exact@1", obj(&[("branch", s(branch))])));
        let said = text_in(&report, "entries", "outcome");
        // The branch of a run is not replayed yet, and says so.
        assert_eq!(said.contains(&"IDENTICAL".to_owned()), !branch.starts_with("run/"), "{branch}: {report:?}");
        assert!(said.iter().all(|o| ["IDENTICAL", "NOT_REPLAYABLE"].contains(&o.as_str())), "{branch}: {report:?}");
    }
}

/// The folds of `fid-compose` module `seen` against the journal's own full reads, over a project with
/// runs, a batch, moves of the head and commands after them.
#[test]
fn what_was_read_once_is_what_a_full_read_finds() {
    let base = two_parts("programs-seen");
    let mut t = open(&base, true);
    let import = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("C")),
    ];
    go(&mut t, "import.results_csv@1", &import);
    group(&mut t, "A");
    group(&mut t, "B");
    done(send(&mut t, "journal.undo@1", obj(&[])));
    group(&mut t, "C");
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, OUT));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    let rows = CValue::Arr(vec![obj(&[input("part2")]), obj(&[input("part2")])]);
    let ran = done(send(&mut t, "program.run_batch@1", obj(&[("bindings", rows), ("program", s(WRITTEN))])));
    assert_eq!(states(&ran), ["succeeded"; 2]);
    group(&mut t, "D");
    done(send(&mut t, "journal.undo@1", obj(&[])));
    done(send(&mut t, "journal.redo@1", obj(&[])));
    drop(t);
    let store = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap();
    let count = fid_compose::compare_with_full_reads(store).unwrap();
    // The header of the session and 25 entries.
    assert_eq!(count, 26);
}

/// A project that is open for reading notices that entries it has read are gone, and answers from what is
/// there now.
#[test]
fn a_journal_that_was_cut_while_it_was_open_gives_no_old_answer() {
    let base = two_parts("programs-cut-journal");
    let mut t = open(&base, true);
    group(&mut t, "A");
    drop(t);
    let count = entries(&base.join("p")).len();
    let mut t = open(&base, true);
    let from = send(&mut t, "project.create_group@1", obj(&[("name", s("C"))])).journal_entry_hash.unwrap();
    go(&mut t, "journal.create_branch@1", &[("from", s(&from)), ("name", s("feature/x"))]);
    drop(t);

    let mut h = host(plain_host(), PortKind::Cli, both_roots(&base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Read).unwrap();
    let mut t = tracker(h.into_transport());
    let branches = |t: &mut Track| format!("{:?}", done(send(t, "journal.list_branches@1", obj(&[]))));
    assert!(branches(&mut t).contains("feature/x"));
    let (location, lock) = fid_store::ProjectLocation::open(&base.join("p"), OpenMode::Write).unwrap();
    let db = fid_store::schema::open_write(&location, lock.as_ref().unwrap()).unwrap();
    let cut =
        format!("PRAGMA foreign_keys=OFF; DROP TRIGGER entries_no_delete; DELETE FROM entries WHERE seq > {count}");
    db.connection().execute_batch(&cut).unwrap();
    drop(db);
    let after = branches(&mut t);
    assert!(!after.contains("feature/x") && after.contains("main"), "{after}");
}

/// The time per row of a batch, over fresh projects of 10, 50 and 200 parts. Run it in a release
/// build: `cargo test --release -p fid-compose --test programs batch_speed -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn batch_speed() {
    let sizes = std::env::var("BATCH_ROWS").unwrap_or_else(|_| "10 50 200".into());
    for rows in sizes.split_whitespace().map(|n| n.parse::<usize>().unwrap()) {
        let base = two_parts("programs-batch-speed");
        let mut t = open(&base, true);
        let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, "root:work/{serial}.dfq"));
        let param = file_param("input_1", "part1");
        let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
        let digest = written(&mut t, &base, &doc);
        done(life(&mut t, "register", WRITTEN, &digest));
        done(life(&mut t, "release", WRITTEN, &digest));
        drop(t);
        let row = |i: usize| obj(&[input("part2"), ("serial", s(&format!("SN-{i}")))]);
        let bindings = CValue::Arr((0..rows).map(row).collect());
        let (mut t, desk) = open_desk(&base, false, Script::default());
        let start = std::time::Instant::now();
        let ran = done(send(&mut t, "program.run_batch@1", obj(&[("bindings", bindings), ("program", s(WRITTEN))])));
        let total = start.elapsed();
        assert!(states(&ran).iter().all(|s| s == "succeeded"));
        let at = desk.lock().unwrap().first_steps.clone();
        assert_eq!(at.len(), rows);
        let part = |from: usize, to: usize| (at[to] - at[from]).as_secs_f64() * 1e3 / (to - from) as f64;
        println!(
            "{rows} rows: {:.1} s, before the first step {:.0} ms, per row {:.0} ms at the start and {:.0} ms at the end",
            total.as_secs_f64(),
            (at[0] - start).as_secs_f64() * 1e3,
            part(0, 5),
            part(rows - 6, rows - 1)
        );
    }
}

// ------------------------------------------------------------------ every command inside a run

/// A value for `param` by its schema, or a known one of this project.
fn sample(command: &str, param: &str, schema: &CValue, known: &std::collections::BTreeMap<String, CValue>) -> CValue {
    if let Some(v) = known.get(&format!("{command}.{param}")).or_else(|| known.get(param)) {
        return v.clone();
    }
    if let Some(CValue::Arr(all)) = field(schema, "enum") {
        return all[0].clone();
    }
    let number = |k: &str| match field(schema, k) {
        Some(CValue::Num(n)) => Some(n),
        _ => None,
    };
    let kind = match field(schema, "type") {
        Some(CValue::Arr(kinds)) => text(&obj(&[("k", kinds[0].clone())]), "k"),
        Some(CValue::Str(kind)) => kind,
        _ => String::new(),
    };
    match kind.as_str() {
        "boolean" => CValue::Bool(false),
        "integer" | "number" => CValue::Num(number("minimum").unwrap_or(1.0).max(1.0)),
        "array" => {
            let item = field(schema, "items").map(|i| sample(command, "item", &i, known));
            CValue::Arr(item.into_iter().collect())
        }
        "object" => {
            let props = field(schema, "properties");
            let Some(CValue::Arr(required)) = field(schema, "required") else { return obj(&[]) };
            let of = |name: &CValue| {
                let CValue::Str(name) = name else { panic!() };
                let own = props.as_ref().and_then(|p| field(p, name)).unwrap_or(CValue::Null);
                (name.clone(), sample(command, name, &own, known))
            };
            CValue::Obj(required.iter().map(of).collect())
        }
        _ => {
            let pattern = text_at(schema, &["pattern"]).unwrap_or_default();
            if pattern.contains("sha256:") {
                s(&format!("sha256:{}", "a".repeat(64)))
            } else if pattern.contains("[0-9a-f]{12}") {
                known["element"].clone()
            } else {
                s("x")
            }
        }
    }
}

/// Arguments for the commands whose schema alone does not say what they accept. `$X` stands for a
/// thing of [`shared_things`].
const ARGUMENTS: [(&str, &str); 194] = [
    ("decide.evaluate_rule", r#"{"result":"C01"}"#),
    ("decide.explain_decision", r#"{"result":"C01"}"#),
    ("unc.explain_result", r#"{"result":"C01"}"#),
    ("unc.compare_methods", r#"{"result":"C01","seed":1}"#),
    ("unc.propagate_auto", r#"{"result":"C01","seed":1}"#),
    (
        "unc.propagate_commit",
        r#"{"result":"C01","seed":1,"statement":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
    ),
    ("cloud.group_clouds", r#"{"clouds":["$E","$E2"],"name":"N"}"#),
    ("cloud.merge_clouds", r#"{"clouds":["$E","$E2"]}"#),
    ("cloud.register_pair", r#"{"fixed":"$E","moving":"$E2"}"#),
    ("cloud.split_cloud", r#"{"by":"scan","cloud":"$E"}"#),
    ("compare.section_create", r#"{"actual":"$M","definition":"single:z=5mm"}"#),
    ("compare.section_slice_cloud", r#"{"cloud":"$E","definition":"single:z=0","thickness":0.001}"#),
    ("compare.thickness_wall", r#"{"max_thickness":0.02,"source":"$M"}"#),
    ("mesh.check_defects", r#"{"mesh":"$M"}"#),
    ("mesh.clip_box", r#"{"max":[0.005,1,1],"mesh":"$M","min":[-1,-1,-1]}"#),
    ("mesh.clip_halfspace", r#"{"mesh":"$M","normal":[1,0,0],"point":[0.005,0,0]}"#),
    ("mesh.close", r#"{"mesh":"$M"}"#),
    ("mesh.cut_plane", r#"{"mesh":"$M","normal":[1,0,0],"point":[0.005,0,0],"side":"both"}"#),
    ("mesh.invert_normals", r#"{"mesh":"$M"}"#),
    ("mesh.merge_meshes", r#"{"meshes":["$M"]}"#),
    ("mesh.refine", r#"{"max_edge":0.005,"mesh":"$M"}"#),
    ("mesh.repair", r#"{"mesh":"$M"}"#),
    ("mesh.select_curvature", r#"{"max":"1","mesh":"$M","min":"-1"}"#),
    ("mesh.select_on_surface", r#"{"distance":0.001,"mesh":"$M","reference":"$M"}"#),
    ("mesh.thin", r#"{"mesh":"$M","target_triangles":4}"#),
    (
        "align.run_rps_vector",
        r#"{"points":[{"locked":true,"name":"A","nominal":[0,0,0],"source":{"Hit":{"element":"$E"}},"vector":[0,0,1]}]}"#,
    ),
    (
        "check.decide_result",
        r#"{"char":"$E","run":"active","basis":"certificate","coverage_factor":2,"expanded_uncertainty":{"mm":0.001},"rule":"dr:simple-acceptance@1"}"#,
    ),
    ("check.eval_angle", r#"{"a":"$PL","b":"$PM","char":"$E","run":"active"}"#),
    ("check.eval_angularity", r#"{"basic_angle":{"deg":30},"char":"$E","run":"active","points":"$E"}"#),
    ("check.eval_caliper", r#"{"char":"$E","run":"active","direction":[0,0,1],"points":"$E"}"#),
    ("check.eval_cylindricity", r#"{"char":"$E","run":"active","points":"$E"}"#),
    ("check.eval_deviation", r#"{"char":"$E","run":"active","feature":"$PL","frame":"world","nominal":"$PM"}"#),
    ("check.eval_diameter", r#"{"char":"$E","run":"active","feature":"$C1"}"#),
    ("check.eval_distance", r#"{"a":"$P1","b":"$P2","char":"$E","measurand":{"kind":"3d"},"run":"active"}"#),
    (
        "check.eval_flatness",
        r#"{"char":"$E","run":"active","points":"$E","surfaces":[{"length":{"mm":20},"of":"points","width":{"mm":20}}]}"#,
    ),
    ("check.eval_parallelism", r#"{"char":"$E","run":"active","points":"$E"}"#),
    ("check.eval_perpendicularity", r#"{"char":"$E","run":"active","points":"$E"}"#),
    ("check.eval_position", r#"{"char":"$E","run":"active","points":"$E","true_position":{"mm":[0,0,0]}}"#),
    ("check.eval_radius", r#"{"char":"$E","run":"active","feature":"$C1"}"#),
    ("check.eval_roundness", r#"{"char":"$E","run":"active","points":"$E"}"#),
    ("check.eval_scalar", r#"{"authored_unit":"mm","char":"$E","run":"active","element":"$PL","property":"length"}"#),
    ("check.eval_straightness", r#"{"char":"$E","run":"active","points":"$E"}"#),
    (
        "check.record_decision",
        r#"{"char":"$E","run":"active","basis":"certificate","coverage_factor":2,"expanded_uncertainty":{"mm":0.001},"rule":"dr:simple-acceptance@1"}"#,
    ),
    ("gdt.build_drf", r#"{"char":"$E","datums":["A"]}"#),
    (
        "gdt.create_characteristic",
        r#"{"characteristic":{"definition":{},"fcf":{"segments":[{"tolerance":{"text":"0.04","unit":"mm"}}],"symbol":"Flatness"},"kind":{"qif":"Flatness"}},"plan":"$E"}"#,
    ),
    ("gdt.define_datum", r#"{"direction":[0,0,1],"feature":"$E","feature_type":"plane","label":"A"}"#),
    ("gdt.get_drf", r#"{"id":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#),
    ("gdt.get_result", r#"{"char":"$E","run":"active"}"#),
    ("accept.import_timing", r#"{"source":"root:in/timing.json"}"#),
    ("import.qif_json", r#"{"source":"root:in/plan.json","unit":"mm"}"#),
    ("import.cad_step", r#"{"source":"root:in/cube.stp"}"#),
    (
        "import.cloud_ascii",
        r#"{"options":{"map":"x=x,y=y,z=z","role":"actual"},"source":"root:in/points.csv","unit":"mm"}"#,
    ),
    ("import.cloud_e57", r#"{"source":"root:in/points.e57"}"#),
    ("import.cloud_las", r#"{"source":"root:in/points.las"}"#),
    ("import.cloud_ptx", r#"{"source":"root:in/points.ptx","unit":"m"}"#),
    ("import.file", r#"{"source":"root:in/cube.stl","unit":"mm"}"#),
    ("import.mesh_obj", r#"{"source":"root:in/cube.obj","unit":"mm"}"#),
    ("import.mesh_ply", r#"{"source":"root:in/cube.ply","unit":"mm"}"#),
    ("import.mesh_stl", r#"{"source":"root:in/cube.stl","unit":"mm"}"#),
    ("export.cloud_ascii", r#"{"options":{"unit":"mm"},"source":"$E","target":"root:work/{run}.csv"}"#),
    ("export.cloud_e57", r#"{"source":["$E"],"target":"root:work/{run}.e57"}"#),
    ("export.cloud_las", r#"{"source":"$E","target":"root:work/{run}.las"}"#),
    ("export.mesh_obj", r#"{"options":{"unit":"mm"},"source":"$M","target":"root:work/{run}.obj"}"#),
    ("export.mesh_ply", r#"{"options":{"unit":"mm"},"source":"$M","target":"root:work/{run}.ply"}"#),
    ("export.mesh_stl", r#"{"options":{"unit":"mm"},"source":"$M","target":"root:work/{run}.stl"}"#),
    ("import.results_aqdef", r#"{"create_missing":true,"source":"root:in/r.dfq"}"#),
    ("migrate.import_form", r#"{"form":"root:in/form.xlsx","name":"N"}"#),
    ("align.compare_alignments", r#"{"a":"$AL","b":"$AL"}"#),
    ("align.create_frame", r#"{"mode":"nested","name":"F"}"#),
    ("align.get_alignment", r#"{"id":"$AL"}"#),
    ("align.get_diagnostics", r#"{"alignment":"$AL"}"#),
    ("align.get_residuals", r#"{"alignment":"$AL"}"#),
    ("align.run_321", r#"{"mode":"three_points","points":[[0,0,0],[1,0,0],[0,1,0]]}"#),
    ("align.run_bestfit", r#"{"measured":"$E","metric":"point_to_plane","reference":"$M"}"#),
    (
        "align.run_bestfit_features",
        r#"{"pairs":[{"measured":"$PL","nominal":"$PL","length_scale":1},{"measured":"$PM","nominal":"$PM","length_scale":1},{"measured":"$P1","nominal":"$P1"}]}"#,
    ),
    ("align.run_elements", r#"{"pairs":[{"measured":"$PL","nominal":"$PL","length_scale":1,"priority":1}]}"#),
    (
        "align.run_pick_pairs",
        r#"{"pairs":[{"measured":[0,0,0],"reference":[0,0,0]},{"measured":[1,0,0],"reference":[1,0,0]},{"measured":[0,1,0],"reference":[0,1,0]}]}"#,
    ),
    (
        "align.run_point_pairs",
        r#"{"pairs":[{"measured":[0,0,0],"reference":[0,0,0]},{"measured":[1,0,0],"reference":[1,0,0]},{"measured":[0,1,0],"reference":[0,1,0]}]}"#,
    ),
    ("align.run_prealign", r#"{"measured":"$E","reference":"$M"}"#),
    (
        "align.run_rps",
        r#"{"points":[{"locks":["X","Y","Z"],"measured":[0,0,0],"name":"A","nominal":[0,0,0]},{"locks":["Y","Z"],"measured":[1,0,0],"name":"B","nominal":[1,0,0]},{"locks":["Z"],"measured":[0,1,0],"name":"C","nominal":[0,1,0]}]}"#,
    ),
    ("align.set_active", r#"{"alignment":"$AL"}"#),
    (
        "align.set_matrix",
        r#"{"direction":"data_to_reference","form":"trs","translation":["0","0","1"],"rotation":{"kind":"quaternion","w":1,"x":0,"y":0,"z":0},"length_unit":"mm"}"#,
    ),
    ("align.set_parent", r#"{"alignment":"$AL","parent":"root"}"#),
    (
        "compare.surface_cad",
        r#"{"actual":"$E","alignment":"$AL","max_angle":1,"max_distance":1,"method":"shortest","nominal":"$M"}"#,
    ),
    (
        "fit.reject_outliers",
        r#"{"element":"$E","fit":"fit.plane.ls","k":3,"name":"N","max_iterations":5,"policy":"nsigma"}"#,
    ),
    ("align.create_group", r#"{"members":["$E"],"name":"AG"}"#),
    ("align.edit_group", r#"{"add":["$E2"],"group":"$AG"}"#),
    ("cloud.estimate_normals", r#"{"cloud":"$E","k":4}"#),
    ("cloud.register_global", r#"{"scans":["$E","$E2"]}"#),
    ("cloud.remove_outliers", r#"{"cloud":"$E","k":3,"method":"statistical","multiplier":3}"#),
    ("cloud.subsample_random", r#"{"cloud":"$E","seed":1,"target":3}"#),
    ("construct.bisect_elements", r#"{"inputs":["$PL","$PM"],"branch":"acute","name":"N"}"#),
    ("construct.build_circle", r#"{"inputs":["$P1","$P2","$P3"],"name":"N","variant":"three_points"}"#),
    (
        "construct.build_cone",
        r#"{"half_angle":0.5,"inputs":["$L1","$P1"],"name":"N","toward":[1,0,0],"variant":"axis_apex_angle"}"#,
    ),
    ("construct.build_cylinder", r#"{"inputs":["$L1"],"name":"N","radius":0.01,"variant":"axis_radius"}"#),
    ("construct.build_line", r#"{"inputs":["$P1","$P2"],"name":"N","variant":"two_points"}"#),
    ("construct.build_plane", r#"{"inputs":["$P1","$P2","$P3"],"name":"N","variant":"three_points"}"#),
    ("construct.build_point", r#"{"name":"N","variant":"coords","x":1,"y":2,"z":3}"#),
    (
        "construct.build_rectangle",
        r#"{"inputs":["$P1","$PL","$L1"],"length":0.02,"name":"N","variant":"centre_dir_sizes","width":0.01}"#,
    ),
    ("construct.build_slot", r#"{"inputs":["$C1","$C2"],"name":"N","variant":"two_circles"}"#),
    ("construct.build_sphere", r#"{"inputs":["$P1"],"name":"N","radius":0.01,"variant":"centre_radius"}"#),
    ("construct.fit_centres", r#"{"inputs":["$P1","$P2","$P3"],"name":"N","primitive":"plane"}"#),
    ("construct.intersect_elements", r#"{"inputs":["$PL","$PM"],"name":"N"}"#),
    ("construct.midpoint_elements", r#"{"inputs":["$P1","$P2"],"name":"N"}"#),
    ("construct.offset_element", r#"{"distance":0.01,"inputs":["$PL"],"name":"N","toward":[0,0,1]}"#),
    ("construct.project_element", r#"{"inputs":["$P4","$PL"],"name":"N"}"#),
    ("construct.relate_elements", r#"{"inputs":["$P1","$P2"],"name":"N","variant":"point_point"}"#),
    ("construct.symmetry_elements", r#"{"allow_intersecting":true,"inputs":["$PL","$PM"],"name":"N"}"#),
    ("export.cad_step", r#"{"elements":["$P1"],"target":"root:work/{run}.step","unit":"mm"}"#),
    ("export.mesh_3mf", r#"{"meshes":"$M","target":"root:work/{run}.3mf"}"#),
    ("export.qif_json", r#"{"source":"$E","target":"root:work/{run}.json"}"#),
    ("export.results_aqdef", r#"{"stages":"active","target":"root:work/{run}.dfq"}"#),
    ("export.results_piweb", r#"{"stages":"active","target_dir":"root:work/{run}"}"#),
    ("fit.ls_circle2", r#"{"element":"$E","name":"N","plane_normal":[0,0,1]}"#),
    ("fit.ls_line2", r#"{"element":"$E","name":"N","plane_normal":[0,0,1]}"#),
    ("geo.apply_transform", r#"{"element":"$E","to":"$F"}"#),
    ("geo.build_index", r#"{"element":"$E","kind":"point"}"#),
    ("geo.combine_selection", r#"{"a":"$SEL","b":"$SEL","op":"union"}"#),
    ("geo.convert_units", r#"{"text":"1","unit":"in","to_unit":"mm"}"#),
    (
        "geo.create_frame",
        r#"{"name":"N","parent":"$F","translation":[{"text":"1","unit":"mm"},{"text":"0","unit":"mm"},{"text":"0","unit":"mm"}]}"#,
    ),
    ("geo.delete_frame", r#"{"frame":"$F"}"#),
    ("geo.describe_element", r#"{"element":"$E"}"#),
    ("geo.describe_selection", r#"{"selection":"$SEL"}"#),
    ("geo.grow_selection", r#"{"radius":{"text":"1","unit":"m"},"selection":"$SEL"}"#),
    ("geo.query_box", r#"{"element":"$E","max":[1,1,1],"min":[0,0,0]}"#),
    ("geo.query_knn", r#"{"element":"$E","k":1,"points":[[0,0,0]]}"#),
    ("geo.query_radius", r#"{"element":"$E","points":[[0,0,0]],"radius":"1m"}"#),
    ("geo.query_selection", r#"{"query":{"domain":"points","v":1,"where":{"all":{}}},"target":"$E"}"#),
    ("geo.resolve_transform", r#"{"from":"$F","to":"world"}"#),
    ("geo.assign_group", r#"{"group":"$G"}"#),
    ("geo.assign_layer", r#"{"layer":"$LY"}"#),
    ("geo.build_lod", r#"{"element":"$M"}"#),
    ("geo.create_point_set", r#"{"coordinates":"0 0 0; 1 0 0","name":"N","unit":"mm"}"#),
    ("geo.delete_group", r#"{"group":"$G"}"#),
    ("geo.delete_layer", r#"{"layer":"$LY"}"#),
    ("geo.describe_body", r#"{"body":"$M"}"#),
    ("geo.evaluate_curve", r#"{"def":{"params":{"radius":1},"type":"circle"},"order":0,"params":[0]}"#),
    ("geo.evaluate_surface", r#"{"def":{"params":{},"type":"plane"},"order":0,"params":[[0,0]]}"#),
    ("geo.extract_nominal", r#"{"body":"$M"}"#),
    ("geo.hide_layer", r#"{"layer":"$LY"}"#),
    ("geo.invert_point", r#"{"def":{"params":{},"type":"plane"},"points":[[0,0,0]]}"#),
    ("geo.project_points", r#"{"points":[[0,0,0]],"target":"$M"}"#),
    ("geo.rename_group", r#"{"group":"$G","name":"N"}"#),
    ("geo.rename_layer", r#"{"layer":"$LY","name":"N"}"#),
    ("geo.show_layer", r#"{"layer":"$LY"}"#),
    ("geo.validate_body", r#"{"body":"$M"}"#),
    ("geo.verify_chunks", r#"{"element":"$M"}"#),
    ("import.mesh_3mf", r#"{"source":"root:in/cube.3mf"}"#),
    (
        "import.results_csv",
        r#"{"create_missing":true,"map":"root:in/map.json","source":"root:in/part1.csv","source_software":"C"}"#,
    ),
    ("mesh.fill_hole", r#"{"loop_id":0,"mesh":"$M"}"#),
    ("mesh.fill_holes", r#"{"max_perimeter":1,"mesh":"$M"}"#),
    ("mesh.polygonize_cloud", r#"{"cloud":"$E","max_gap":0.001,"resolution":0.0005}"#),
    ("mesh.remove_noise", r#"{"mesh":"$M","min_triangles":2}"#),
    ("mesh.remove_spikes", r#"{"mesh":"$M","threshold":1}"#),
    ("mesh.smooth", r#"{"max_displacement":0.001,"mesh":"$M"}"#),
    ("migrate.check_form_map", r#"{"run":"active","template":"x"}"#),
    (
        "migrate.fill_form",
        r#"{"form":"root://in/x.xlsx","run":"active","target":"root:work/{run}.xlsx","template":"x"}"#,
    ),
    ("project.create_plan", r#"{"revision":"$REV"}"#),
    ("project.create_revision", r#"{"label":"N","part":"$PART"}"#),
    ("project.list_elements", r#"{"state":"current"}"#),
    ("registry.describe_command", r#"{"id":"geo.create_point_set"}"#),
    ("report.add_block", r#"{"kind":"text","page":"$PAGE","payload":{"text":"T"},"report":"$REP"}"#),
    ("report.add_page", r#"{"report":"$REP"}"#),
    ("report.create_report", r#"{"project":"$PROJ","title":"T"}"#),
    ("report.export_csv", r#"{"base":"all-{run}","resolved":"$REP","root":"root:work"}"#),
    ("report.export_html", r#"{"name":"all-{run}.html","resolved":"$REP","root":"root:work"}"#),
    ("report.export_pdf", r#"{"name":"all-{run}.pdf","resolved":"$REP","root":"root:work"}"#),
    ("report.export_spreadsheet", r#"{"name":"all-{run}.xlsx","resolved":"$REP","root":"root:work"}"#),
    ("report.generate_report", r#"{"report":"$REP"}"#),
    ("report.remove_page", r#"{"page":"$PAGE","report":"$REP"}"#),
    ("report.save_template", r#"{"from_report":"$REP","template":"$E"}"#),
    ("report.set_block_style", r#"{"block":"$E","report":"$REP"}"#),
    ("report.show_template", r#"{"template":"$E","version":"1"}"#),
    ("report.save_style", r#"{"report":"$REP","template":"$TPL"}"#),
    ("report.show_report", r#"{"report":"$REP"}"#),
    ("report.show_style", r#"{"report":"$REP"}"#),
    ("unc.bind_instrument_model", r#"{"model":"im:x@1.0.0","project":true}"#),
    ("unc.bind_model", r#"{"chars":["C01"],"map":["a:model"],"model":"um:x@1.0.0"}"#),
    ("unc.declare_uncertainty", r#"{"U":"0.001","char":"C01","source":"S","unit":"mm"}"#),
    ("unc.compute_stack", r#"{"chain":"+ a 50 +-0.1; - b 20 +-0.1","unit":"mm"}"#),
    (
        "unc.derive_angle_model",
        r#"{"correlation":0,"first":"$PL","name":"m","second":"$PM","tilt_first":0.00001,"tilt_second":0.00001}"#,
    ),
    ("unc.derive_circle_model", r#"{"element":"$C1","name":"m","u_point":0.000001}"#),
    ("unc.derive_cmm_model", r#"{"e0":"1.5 + L/333 um","name":"m","task":"length","u_repeat":0.0000002}"#),
    (
        "unc.derive_distance_model",
        r#"{"correlation":0,"first":"$P1","name":"m","second":"$P2","u_first":0.000001,"u_second":0.000001}"#,
    ),
    (
        "unc.derive_place_model",
        r#"{"alignment":"a","centre":[0,0,0],"name":"m","normal":[0,0,1],"place":[0.2,0,0],"registration":"none","scan":"s","shift":[0.000005,0.000005,0.000005],"turn":[0.00005,0.00005,0.00005],"u_noise":0.00001}"#,
    ),
    ("unc.propagate_lpu", r#"{"result":"C01"}"#),
    ("unc.propagate_mcm", r#"{"result":"C01","seed":1}"#),
    ("unc.show_budget", r#"{"result":"C01"}"#),
    ("unc.show_contributor", r#"{"id":"$UC"}"#),
    ("unc.show_instrument_model", r#"{"id":"im:x@1.0.0"}"#),
    ("unc.show_model", r#"{"ref":"um:x@1.0.0"}"#),
    ("view.restore_view", r#"{"view_id":"x"}"#),
    ("view.set_viewports", r#"{"layout":"single"}"#),
    ("geo.create_group", r#"{"name":"N"}"#),
];

/// The things of a project that programs may name, each by its `$` name.
fn shared_things(t: &mut Track, revision: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = revision.to_vec();
    let mut make = |out: &mut Vec<(String, String)>, name: &str, command: &str, args: &str| {
        let made = send(t, command, given(args, out));
        let made = done(made);
        let id = ["selection", "element", "id", "alignment", "group", "page_id", "report_id"]
            .iter()
            .find_map(|k| text_at(&made, &[k]));
        out.push((format!("${name}"), id.unwrap_or_else(|| panic!("{name}: {made:?}"))));
    };
    let points = r#"{"coordinates":"0 0 0; 1 0 0; 0 1 0; 1 1 0; 2 1 0; 0 0 1","name":"A","unit":"mm"}"#;
    make(&mut out, "E", "geo.create_point_set@1", points);
    make(&mut out, "E2", "geo.create_point_set@1", &points.replace("\"A\"", "\"B\""));
    for (name, x, y, z) in [("P1", 0, 0, 0), ("P2", 1, 0, 0), ("P3", 0, 1, 0), ("P4", 0, 0, 1)] {
        let at = format!(r#"{{"name":"{name}","variant":"coords","x":{x},"y":{y},"z":{z}}}"#);
        make(&mut out, name, "construct.build_point@1", &at);
    }
    for (name, command, inputs, variant) in [
        ("L1", "construct.build_line@1", r#""$P1","$P2""#, r#""variant":"two_points""#),
        ("L4", "construct.build_line@1", r#""$P1","$P4""#, r#""variant":"two_points""#),
        ("PL", "construct.build_plane@1", r#""$P1","$P2","$P3""#, r#""variant":"three_points""#),
        ("PM", "construct.build_plane@1", r#""$P1","$P2","$P4""#, r#""variant":"three_points""#),
        ("C1", "construct.build_circle@1", r#""$P1","$L4""#, r#""radius":0.1,"variant":"centre_axis_radius""#),
        ("C2", "construct.build_circle@1", r#""$P2","$L4""#, r#""radius":0.1,"variant":"centre_axis_radius""#),
    ] {
        make(&mut out, name, command, &format!(r#"{{"inputs":[{inputs}],"name":"{name}",{variant}}}"#));
    }
    let matrix = ARGUMENTS.iter().find(|(c, _)| *c == "align.set_matrix").unwrap().1;
    make(&mut out, "AL", "align.set_matrix@1", matrix);
    make(&mut out, "AG", "align.create_group@1", r#"{"members":["$E"],"name":"Shared"}"#);
    make(&mut out, "G", "geo.create_group@1", r#"{"name":"Shared"}"#);
    let whole = r#"{"query":{"domain":"points","v":1,"where":{"all":{}}},"target":"$E"}"#;
    make(&mut out, "SEL", "geo.query_selection@1", whole);
    let mm = r#"{"text":"1","unit":"mm"}"#;
    let frame = format!(r#"{{"name":"Shared frame","parent":"world","translation":[{mm},{mm},{mm}]}}"#);
    make(&mut out, "F", "geo.create_frame@1", &frame);
    make(&mut out, "LY", "geo.create_layer@1", r#"{"name":"Layer"}"#);
    make(&mut out, "REP", "report.create_report@1", r#"{"project":"$PROJ","title":"T"}"#);
    make(&mut out, "PAGE", "report.add_page@1", r#"{"report":"$REP"}"#);
    done(send(t, "import.mesh_3mf@1", given(r#"{"source":"root:in/cube.3mf"}"#, &out)));
    out.push(("$M".into(), meshes(t)[0].clone()));
    out
}

/// `args` with every `$` name replaced.
fn given(args: &str, things: &[(String, String)]) -> CValue {
    let mut args = args.to_owned();
    for (name, value) in things {
        args = args.replace(&format!("\"{name}\""), &format!("\"{value}\""));
    }
    fid_canon::parse(args.as_bytes()).unwrap()
}

/// What a check says to `run: active` in a project where nobody has made a stage.
const NO_ACTIVE_RUN: &str = "run_not_found: no stage of a run is active";

/// Those the check refuses with the arguments they get here, so that they never reach a run, and with what:
/// they name a file or a thing that this project does not have.
const NOT_SENT: [(&str, &str); 4] = [
    ("gdt.get_drf", "foreign_element"),
    ("migrate.check_source", "bad_arguments"),
    ("report.apply_template", "not_stage_bound"),
    // The digest of a statement is that of one measurement: a program takes it from the step that calculates it
    // (`a_recorded_uncertainty_is_attached_to_the_next_part`).
    ("unc.propagate_commit", "foreign_element"),
];

/// What the commands about results, uncertainties and decisions say in the run. It cannot be compared with
/// the working branch, which has other results.
const REFUSED_WITH_RESULTS: [(&str, &str); 11] = [
    ("export.results_piweb", "part_required"),
    ("unc.bind_instrument_model", "model_not_found: im:x@1.0.0"),
    ("unc.bind_model", "model_not_valid: model_not_found: um:x@1.0.0"),
    // The result of the run is found, and no model is bound to its characteristic.
    ("unc.compare_methods", "model_missing: no model is bound to C01; bind one with unc.bind_model@1"),
    (
        "unc.derive_circle_model",
        "not_least_squares: the circle comes from construct.build_circle.centre_axis_radius@1.0.0; only the diameter of a least-squares circle follows from its points in a straight line",
    ),
    ("unc.propagate_lpu", "model_missing: no model is bound to C01; bind one with unc.bind_model@1"),
    ("unc.propagate_mcm", "model_missing: no model is bound to C01; bind one with unc.bind_model@1"),
    ("unc.show_budget", "model_missing: no model is bound to C01; bind one with unc.bind_model@1"),
    ("unc.show_contributor", "no such contributor"),
    ("unc.show_instrument_model", "model_not_found: im:x@1.0.0"),
    ("unc.show_model", "model_not_found: um:x@1.0.0"),
];

/// Every command a program may hold is sent once inside a run, here in a project that has only its first
/// stage. It may refuse what it is given here, but it never breaks: a
/// handler that does not know the stage or the branch of a run says `internal`. And what the run
/// refuses, the working branch refuses too, for the same reason.
#[test]
fn no_allowed_command_breaks_inside_a_run() {
    every_command_inside_a_run(false);
}

/// [`no_allowed_command_breaks_inside_a_run`] in a project whose stages are explicit.
#[test]
fn no_allowed_command_breaks_inside_a_run_of_a_staged_project() {
    every_command_inside_a_run(true);
}

fn every_command_inside_a_run(explicit: bool) {
    let force = fid_registry_build::manifest_in_force(fid_registry_build::workspace_catalogue().unwrap()).unwrap();
    let manifest = fid_registry::Manifest::from_json(&force.export().bytes).unwrap();
    let wired = fid_compose::Composition::workspace().unwrap().wired().unwrap();
    let later = |_: &str| fid_program::stage::Given::Later;
    let base = two_parts(if explicit { "programs-all-staged" } else { "programs-all-plain" });
    let mesh = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
    std::fs::copy(mesh, base.join("in/cube.3mf")).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    std::fs::copy(fixtures.join("io/res/aqdef/out/r.golden.dfq"), base.join("in/r.dfq")).unwrap();
    std::fs::copy(fixtures.join("mig/templ/map/acme-form.xlsx"), base.join("in/form.xlsx")).unwrap();
    std::fs::write(base.join("in/timing.json"), "{}").unwrap();
    for (from, to) in [
        ("cad/step/brep/cube_ap242.stp", "cube.stp"),
        ("cloud/e57/read/two_scans.e57", "points.e57"),
        ("cloud/las/cmd/small_mm.las", "points.las"),
        ("cloud/ptx/two_scans.ptx", "points.ptx"),
        ("mesh/obj/cube_quads.obj", "cube.obj"),
        ("mesh/ply/cube_ascii.ply", "cube.ply"),
        ("mesh/stl/cube_ascii.stl", "cube.stl"),
    ] {
        std::fs::copy(fixtures.join("io").join(from), base.join("in").join(to)).unwrap();
    }
    std::fs::write(base.join("in/points.csv"), "x,y,z\n0,0,0\n10,0,0\n10,5,0\n0,5,1\n").unwrap();
    std::fs::write(base.join("in/plan.json"), r#"{"$form":"qif-json/lossless@1"}"#).unwrap();
    let mut t = open(&base, true);
    let first = if explicit { stages(&mut t) } else { Vec::new() };
    let project = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap().location().uuid().to_owned();
    let first = [first, vec![("$PROJ".to_string(), project)]].concat();
    let things = shared_things(&mut t, &first);
    let element = &things.iter().find(|(name, _)| name == "$E").unwrap().1;
    let up = || CValue::Arr([0.0, 0.0, 1.0].map(CValue::Num).to_vec());
    let known = [("element", s(element)), ("plane_normal", up()), ("outward", up())];
    let known = known.map(|(k, v)| (k.to_string(), v)).into();
    let shared: Vec<String> = things.iter().map(|(_, id)| format!("\"{id}\"")).collect();
    let (mut fine, mut broken) = (0, Vec::new());
    let (mut not_sent, mut with_results) = (Vec::new(), Vec::new());
    for command in &wired {
        let (name, major) = command.split_once('@').unwrap();
        if !fid_program::check::run_may_issue(name) || fid_program::stage::unbound(name, &later).is_some() {
            continue;
        }
        let key = fid_registry::CommandRef { id: name.to_string(), major: major.parse().unwrap() };
        let args = match ARGUMENTS.iter().find(|(c, _)| *c == name) {
            Some((_, args)) => given(args, &things),
            None => sample(name, "", &manifest.commands[&key].params_schema, &known),
        };
        let CValue::Obj(args) = args else { panic!("{name}") };
        let same = CValue::Obj(args.clone());
        let literal: Vec<String> = args
            .iter()
            .map(|(k, v)| {
                let v = String::from_utf8(fid_canon::to_canonical_bytes(v).unwrap()).unwrap();
                format!(r#""{k}":{{"literal":{v}}}"#)
            })
            .collect();
        let step = format!(
            r#"{{"args":{{{}}},"command":"{name}","kind":"invoke","major":{major},"step_id":"{}"}}"#,
            literal.join(","),
            written_step(9)
        );
        // What decides or states an uncertainty needs a result, and the run has its own.
        let before = importing(1, r#"{"literal":"root:in/part1.csv"}"#);
        let own = ["decide.", "export.results", "unc."].iter().any(|d| name.starts_with(d));
        let step = if own { format!("{before},{step}") } else { step };
        let files = format!(r#""shared_files":{{"root:in/map.json":"{}"}}"#, held(&base, "in/map.json"));
        let doc = format!(
            r#""meta":{{"shared_elements":["root:in/map.json",{}],{files},"title":"T"}},"params":[],"variables":[],"subroutines":[],"main":[{step}]"#,
            shared.join(",")
        );
        let file = format!(r#"{{"format":"fid-program","format_version":1,"program_id":"{WRITTEN}",{doc}}}"#);
        std::fs::write(base.join("in/prog.json"), file).unwrap();
        let shown = send(&mut t, "program.show@1", obj(&[("program", s(WRITTEN)), ("view", s("summary"))]));
        let mut ask = vec![("source", s("root:in/prog.json"))];
        if shown.outcome != Outcome::Failed {
            ask.push(("expected_digest", s(&text(&done(shown), "program_digest"))));
        }
        let digest = text(&go(&mut t, "program.import_draft@1", &ask).1, "draft_digest");
        let ran = try_out(&mut t, &digest, &[RECORDED]);
        if ran.outcome == Outcome::Failed {
            broken.push(format!("{name}: {}", refused(ran).1));
            continue;
        }
        let ran = done(ran);
        if text(&ran, "outcome") == "succeeded" {
            fine += 1;
            continue;
        }
        let why = text_at(&ran, &["error", "detail", "detail"]);
        match failure(&ran) {
            code if code == "program_check_failed" => {
                let found = field(&ran, "error").and_then(|e| field(&e, "detail")).unwrap();
                not_sent.push((name, text_in(&found, "diagnostics", "code").remove(0)));
            }
            _ if own => {
                // A characteristic is named with its plan, which is another in every project.
                let why = why.unwrap_or_default();
                let words = why.split_whitespace().map(|w| w.rsplit('/').next().unwrap_or(w));
                with_results.push((name, words.collect::<Vec<_>>().join(" ")));
            }
            _ => {
                let direct = send(&mut t, command, same);
                let direct = (direct.outcome == Outcome::Failed).then(|| refused(direct).1);
                // Without stages there is no active run outside a program.
                let no_run = !explicit && direct.as_deref().is_some_and(|w| w.starts_with(NO_ACTIVE_RUN));
                if direct != why && !no_run {
                    broken.push(format!("{name}: {why:?} in the run, {direct:?} without one"));
                }
            }
        }
    }
    assert!(broken.is_empty(), "explicit {explicit}: {broken:#?}");
    every_run_lists_its_steps(&base.join("p"));
    let pairs = |all: &[(&'static str, &str)]| all.iter().map(|(c, w)| (*c, (*w).to_owned())).collect::<Vec<_>>();
    let mut expected = pairs(&NOT_SENT);
    if !explicit {
        expected.extend(["project.create_plan", "project.create_revision"].map(|c| (c, "bad_arguments".to_owned())));
    }
    expected.sort_unstable();
    assert_eq!(not_sent, expected, "explicit {explicit}");
    assert_eq!(with_results, pairs(&REFUSED_WITH_RESULTS), "explicit {explicit}");
    // Of the others, most do their work and are not only refused for what they were given.
    assert!(fine >= 80, "explicit {explicit}: {fine}");
    println!("explicit {explicit}: {fine} succeeded");
}

/// A file read by a command is the file of a part unless it is listed as one that only says how to read
/// others: also a new parameter of a new command.
#[test]
fn every_file_a_command_reads_is_a_parts_unless_listed() {
    use fid_program::output::{is_part_file, AUXILIARY_FILES};
    const PARTS: [&str; 16] = [
        "accept.import_timing.source",
        "import.cad_step.source",
        "import.cloud_ascii.source",
        "import.cloud_e57.source",
        "import.cloud_las.source",
        "import.cloud_ptx.source",
        "import.file.source",
        "import.mesh_3mf.source",
        "import.mesh_obj.source",
        "import.mesh_ply.source",
        "import.mesh_stl.source",
        "import.qif_json.source",
        "import.results_aqdef.source",
        "import.results_csv.source",
        "import.score_fidelity.source",
        "migrate.check_source.file",
    ];
    let force = fid_registry_build::manifest_in_force(fid_registry_build::workspace_catalogue().unwrap()).unwrap();
    let manifest = fid_registry::Manifest::from_json(&force.export().bytes).unwrap();
    let wired = fid_compose::Composition::workspace().unwrap().wired().unwrap();
    let later = |_: &str| fid_program::stage::Given::Later;
    let (mut parts, mut listed) = (Vec::new(), Vec::new());
    for d in manifest.commands.values().filter(|d| fid_program::check::run_may_issue(&d.id)) {
        if fid_program::stage::unbound(&d.id, &later).is_some() {
            continue; // no program holds it
        }
        let Some(CValue::Obj(params)) = field(&d.params_schema, "properties") else { continue };
        for (name, p) in params.iter().filter(|(_, p)| field(p, "path_like") == Some(CValue::Bool(true))) {
            if AUXILIARY_FILES.contains(&(d.id.as_str(), name.as_str())) {
                listed.push((d.id.clone(), name.clone()));
            } else {
                assert!(is_part_file(&d.id, name), "{p:?}");
                let writes = d.fs_effect == fid_registry::FsEffect::WriteRoot;
                let reads = !writes && !["target", "target_dir", "output", "out"].contains(&name.as_str());
                if reads && wired.contains(&format!("{}@{}", d.id, d.major)) {
                    parts.push(format!("{}.{name}", d.id));
                }
            }
        }
    }
    assert_eq!(parts, PARTS);
    let listed: Vec<(&str, &str)> = listed.iter().map(|(c, p)| (c.as_str(), p.as_str())).collect();
    assert_eq!(listed, AUXILIARY_FILES, "a listed file is one that a command reads");
    assert!(is_part_file("import.anything_new", "scan"));
}

/// A row of a batch is a part with its files as they were when the batch started, and two rows that
/// measure one file are pointed out.
#[test]
fn a_batch_keeps_to_the_files_it_started_with() {
    let base = two_parts("programs-batch-files");
    std::fs::copy(base.join("in/part2.csv"), base.join("in/copy.csv")).unwrap();
    let mut t = open(&base, true);
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, "root:work/{serial}.dfq"));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    drop(t);
    let row = |(file, serial): (&str, &str)| obj(&[input(file), ("serial", s(serial))]);
    let rows = [("part1", "A"), ("part2", "B"), ("part2", "C"), ("copy", "D")].map(row);
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(1), ..Script::default() });
    let ask = obj(&[("bindings", CValue::Arr(rows.to_vec())), ("program", s(WRITTEN))]);
    let cut = done(send(&mut t, "program.run_batch@1", ask));
    assert_eq!(states(&cut), ["cancelled", "pending", "pending", "pending"]);
    let Some(CValue::Arr(warned)) = field(&cut, "warnings") else { panic!("{cut:?}") };
    let warned = String::from_utf8(fid_canon::to_canonical_bytes(&CValue::Arr(warned)).unwrap()).unwrap();
    let expected = r#"[{"code":"same_content","files":["root:in/copy.csv","root:in/part2.csv"],"message":"rows 2, 3 and 4 read files with the same content, root:in/copy.csv and root:in/part2.csv: is it one part under several serials?","rows":[2,3,4]}]"#;
    assert_eq!(warned, expected);
    drop(t);

    // Somebody measures another part into the file before the batch goes on.
    let was = std::fs::read(base.join("in/part2.csv")).unwrap();
    std::fs::write(base.join("in/part2.csv"), "characteristic_id;actual;unit\nC01;0,0999;mm\n").unwrap();
    let mut t = open(&base, false);
    let resume = |t: &mut Track| done(send(t, "program.resume_batch@1", obj(&[])));
    let ended = resume(&mut t);
    assert_eq!(states(&ended), ["succeeded", "failed", "failed", "succeeded"]);
    let Some(CValue::Arr(runs)) = field(&ended, "runs") else { panic!() };
    let why = text(&runs[1], "error");
    assert!(why.starts_with("input_changed: root:in/part2.csv"), "{why}");
    assert!(!base.join("B.dfq").exists(), "nothing was measured under the serial of the other part");
    // With the file of the part back, the rows run.
    std::fs::write(base.join("in/part2.csv"), was).unwrap();
    assert_eq!(states(&resume(&mut t)), vec!["succeeded"; 4]);
    let file = String::from_utf8_lossy(&std::fs::read(base.join("B.dfq")).unwrap()).into_owned();
    assert!(file.contains("0.0345"), "{file}");
}

/// A part, a revision, a plan, a run and its stage.
fn stages(t: &mut Track) -> Vec<(String, String)> {
    let part = text(&go(t, "project.create_part@1", &[("label", s("P"))]).1, "part");
    let revision = [("label", s("A")), ("part", s(&part))];
    let revision = text(&go(t, "project.create_revision@1", &revision).1, "revision");
    let plan = text(&go(t, "project.create_plan@1", &[("revision", s(&revision))]).1, "plan");
    let run = [("plan", s(&plan)), ("revision", s(&revision))];
    let run = text(&go(t, "project.create_run@1", &run).1, "run");
    let stage = text(&go(t, "project.add_stage@1", &[("label", s("S")), ("run", s(&run))]).1, "stage");
    vec![("$PART".into(), part), ("$REV".into(), revision), ("$STAGE".into(), stage)]
}

/// The words of an HTML report, one text after the other.
fn words_of(html: &[u8]) -> String {
    let html = String::from_utf8(html.to_vec()).unwrap();
    // A span keeps some letters of one text together.
    let body = html.split_once("<body>").unwrap().1.replace("</span>", "");
    let body: String =
        body.split("<span").enumerate().map(|(i, s)| if i == 0 { s } else { &s[s.find('>').unwrap() + 1..] }).collect();
    body.split('<').filter_map(|part| part.split_once('>')).map(|(_, text)| text).collect::<Vec<_>>().join("|")
}

/// D-125: the last step of a program writes the report, and it shows the part of the run: its values, its
/// comparison and its features. What the recorded part left in the project is not in it.
#[test]
fn the_last_step_of_a_program_writes_the_report_of_its_own_part() {
    let base = two_parts("programs-report");
    let mesh = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf");
    for (from, to) in [("cube_mm", "part1"), ("cube_inch", "part2")] {
        std::fs::copy(mesh.join(format!("{from}.3mf")), base.join(format!("in/{to}.3mf"))).unwrap();
    }
    let mut t = open(&base, true);
    let part = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("Caliper")),
    ];
    let (from, _) = go(&mut t, "import.results_csv@1", &part);
    go(&mut t, "import.mesh_3mf@1", &[("source", s("root:in/part1.3mf"))]);
    let cube = meshes(&mut t).remove(0);
    let points = [("coordinates", s("0 0 0; 1 0 0; 0 1 0; 1 1 0")), ("name", s("top")), ("unit", s("mm"))];
    let top = text(&go(&mut t, "geo.create_point_set@1", &points).1, "element");
    let face = text(&go(&mut t, "fit.ls_plane@1", &[("element", s(&top)), ("name", s("face"))]).1, "element");
    let points = [("coordinates", s("0 0 0; 1 0 1; 0 1 0; 1 1 1")), ("name", s("slope")), ("unit", s("mm"))];
    let slope = text(&go(&mut t, "geo.create_point_set@1", &points).1, "element");
    let ramp = text(&go(&mut t, "fit.ls_plane@1", &[("element", s(&slope)), ("name", s("ramp"))]).1, "element");
    let both = || CValue::Arr(vec![s(&face), s(&ramp)]);
    let corner = [("name", s("corner")), ("variant", s("coords")), ("x", CValue::Num(0.007))];
    let corner = [&corner[..], &[("y", CValue::Num(0.0)), ("z", CValue::Num(0.0))]].concat();
    go(&mut t, "construct.build_point@1", &corner);
    let half = [("branch", s("acute")), ("inputs", both()), ("name", s("half"))];
    go(&mut t, "construct.bisect_elements@1", &half);
    let up = CValue::Arr([0.0, 0.0, 1.0].map(CValue::Num).to_vec());
    let one = CValue::Arr(vec![s(&face)]);
    let above = [("distance", CValue::Num(0.002)), ("inputs", one), ("name", s("above")), ("toward", up)];
    go(&mut t, "construct.offset_element@1", &above);
    let tilt = [("inputs", both()), ("name", s("tilt")), ("nominal", s("44 deg")), ("variant", s("plane_plane_angle"))];
    go(&mut t, "construct.relate_elements@1", &tilt);
    let compare =
        [("actual", s(&top)), ("max_distance", CValue::Num(0.2)), ("method", s("normal")), ("reference", s(&cube))];
    go(&mut t, "compare.surface_actual@1", &compare);
    let thin = go(&mut t, "cloud.subsample_grid@1", &[("cloud", s(&top)), ("spacing", CValue::Num(0.0001))]).1;
    let mut thinned = Vec::new();
    uuids(&thin, &mut thinned);
    let compare = [
        ("actual", s(thinned.iter().find(|id| **id != top).unwrap())),
        compare[1].clone(),
        compare[2].clone(),
        compare[3].clone(),
    ];
    go(&mut t, "compare.surface_actual@1", &compare);
    // Without a version, as the guide has it: the program keeps the one that was taken.
    let template = [("template", s("tmpl:char-table")), ("title", s("Bracket"))];
    let report = text(&go(&mut t, "report.apply_template@1", &template).1, "report_id");
    let export = |t: &mut Track, command: &str, name: (&str, &str), more: &[(&str, CValue)]| {
        let args = [("resolved", s(&report)), ("root", s("root:work")), (name.0, s(name.1))];
        go(t, command, &[&args[..], more].concat()).0
    };
    let html = export(&mut t, "report.export_html@1", ("name", "report.html"), &[]);
    std::fs::rename(base.join("report.html"), base.join("first.html")).unwrap();
    export(&mut t, "report.export_csv@1", ("base", "tables"), &[("overwrite", CValue::Bool(true))]);
    let to = export(&mut t, "report.export_pdf@1", ("name", "report.pdf"), &[]);
    assert_ne!(html, to);
    let shared = CValue::Arr(vec![s("root:in/map.json")]);
    let (id, digest) = program_of(&mut t, &from, &to, &[("shared", shared)]);
    let check = |t: &mut Track| done(send(t, "program.check@1", obj(&[("program_id", s(&id))])));
    let codes = |v: &CValue| text_in(v, "diagnostics", "code");
    let before = check(&mut t);
    assert_eq!(codes(&before).iter().filter(|c| *c == "fixed_output").count(), 3, "{before:?}");
    assert!(codes(&before).contains(&"not_stage_bound".to_owned()), "a run replaces no file: {before:?}");
    let digest = lifted(&mut t, &id, &digest);
    let after = check(&mut t);
    assert_eq!(codes(&after), ["recorded_data"; 3], "{after:?}");

    let CValue::Obj(shown) = done(send(&mut t, "program.check@1", obj(&[("program_id", s(&id))]))) else { panic!() };
    assert_eq!(shown["passed"], CValue::Bool(true));
    let inputs = |part: &str| {
        obj(&[("input_1", s(&format!("root:in/{part}.csv"))), ("input_2", s(&format!("root:in/{part}.3mf")))])
    };
    let mut runs = Vec::new();
    for (part, serial) in [("part2", "SN-2"), ("part2", "SN-3"), ("part1", "SN-1")] {
        let ran = trial(&mut t, &id, &digest, &[("inputs", inputs(part)), ("serial", s(serial))]);
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        runs.push((text(&ran, "run_id"), serial));
    }
    let read = |name: &str| std::fs::read(base.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let recorded = words_of(&read("first.html"));
    assert!(recorded.contains("0.0123") && recorded.contains("Scan comparison 1 of 2"), "{recorded}");
    for (at, (run, serial)) in runs.iter().enumerate() {
        let shown = words_of(&read(&format!("report-{run}.html")));
        let (own, other) = if at < 2 { ("0.0345", "0.0123") } else { ("0.0123", "0.0345") };
        assert!(shown.contains(own) && !shown.contains(other), "{shown}");
        assert!(shown.contains("Scan comparison 1 of 2"), "{shown}");
        for expected in [
            "This is a trial",
            "Features, distances and angles|",
            "|face||plane|",
            // The run was given files, and one of them could hold just these values.
            "written into the program, or given to the run as an input.",
            run,
            "Bracket",
        ] {
            assert!(shown.contains(expected), "{expected}: {shown}");
        }
        assert!(shown.contains(&format!("Serial: {serial}")), "{shown}");
        // What is made from typed values alone was not measured, also after a choice, and so is the scan.
        for (name, remark) in [
            ("half||plane", "Follows from values that are also outside this run: written into the program"),
            ("tilt||angle||45.0000 deg||Asked for: nominal 44 deg. Not compared.", "Follows from values"),
            ("above||plane", "No point of this part is in it."),
            ("corner||point", "Follows from values that are also outside this run: written into the program"),
            ("Remark on the scan||Follows", " from values"),
            ("Remark on the scan||Calculated from a scan of which this holds:", "also outside this run"),
        ] {
            let row = shown.split_once(name).unwrap_or_else(|| panic!("{name}: {shown}")).1;
            assert!(row.chars().take(200).collect::<String>().contains(remark), "{name}: {row}");
        }
        assert!(!shown.contains("files of the recorded part"), "{shown}");
        assert!(read(&format!("report-{run}.pdf")).starts_with(b"%PDF"));
        read(&format!("tables-{run}-meta.json"));
    }
    let ran = trial(&mut t, &id, &digest, &[RECORDED, ("serial", s("SN-4"))]);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let shown = words_of(&read(&format!("report-{}.html", text(&ran, "run_id"))));
    assert!(shown.contains("allowed to read the files of the recorded part"), "{shown}");
}

/// D-125: a program gives the ID of a report and no digest, and replaces no file. A report that every run shares
/// shows nothing of the project outside the run.
#[test]
fn a_shared_report_shows_nothing_of_the_recorded_part() {
    let stored = format!(r#""resolved":{{"literal":"sha256:{}"}}"#, "0".repeat(64));
    for (args, code) in [
        (stored.as_str(), Some("not_stage_bound")),
        (r#""overwrite":{"literal":true},"resolved":{"literal":"REPORT"}"#, Some("not_stage_bound")),
        (r#""resolved":{"literal":"REPORT"}"#, None),
    ] {
        let base = two_parts("programs-shared-report");
        let mut t = open(&base, true);
        let part = [
            ("create_missing", CValue::Bool(true)),
            ("map", s("root:in/map.json")),
            ("source", s("root:in/part1.csv")),
            ("source_software", s("Caliper")),
        ];
        go(&mut t, "import.results_csv@1", &part);
        let report = text(&go(&mut t, "report.create_report@1", &[("title", s("Bracket"))]).1, "report_id");
        go(&mut t, "report.add_page@1", &[("report", s(&report))]);
        let (id, args) = (written_step(1), args.replace("REPORT", &report));
        let step = format!(
            r#"{{"args":{{"name":{{"literal":"r-{{run}}.html"}},{args},"root":{{"literal":"root:work"}}}},"command":"report.export_html","kind":"invoke","major":1,"step_id":"{id}"}}"#
        );
        let rest = r#""params":[],"subroutines":[],"variables":[]"#;
        let doc = format!(r#""main":[{step}],"meta":{{"shared_elements":["{report}"]}},{rest}"#);
        let digest = written(&mut t, &base, &doc);
        assert_eq!(findings(&mut t).first().map(String::as_str), code, "{args}");
        let ran = try_out(&mut t, &digest, &[]);
        if code.is_some() {
            assert!(format!("{ran:?}").contains("not_stage_bound"), "{ran:?}");
            continue;
        }
        let ran = done(ran);
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        let shown = words_of(&std::fs::read(base.join(format!("r-{}.html", text(&ran, "run_id")))).unwrap());
        assert!(shown.contains("This run has no results so far.") && !shown.contains("0.0123"), "{shown}");
    }
}

/// D-125 with a program that measures: a plane is fitted to the points of each part, and its distance to a nominal
/// plane is compared with limits. The report of a run has its own height, says what of the run it leaves out, and
/// names nothing of the other parts, neither of those of other runs nor of the one that a person measured by hand.
#[test]
fn every_part_that_a_program_measures_has_its_own_values_in_its_report() {
    let base = two_parts("programs-report-measured");
    let mut t = open(&base, true);
    // By hand: another part, with a distance that has changed since and one that is in the limits.
    let points = |z: &str| format!("0 0 {z}; 50 0 {z}; 0 30 {z}; 50 30 {z}");
    let floor = "0 0 0; 50 0 0; 0 30 0; 50 30 0";
    let plane = |t: &mut Track, name: &str, xyz: &str| {
        let args = [("coordinates", s(xyz)), ("name", s(&format!("{name} dots"))), ("unit", s("mm"))];
        let (entry, dots) = go(t, "geo.create_point_set@1", &args);
        let fit = [("element", s(&text(&dots, "element"))), ("name", s(name))];
        (entry, text(&go(t, "fit.ls_plane@1", &fit).1, "element"))
    };
    let height = |t: &mut Track, name: &str, top: &str, floor: &str| {
        let args = [
            ("angular_threshold", CValue::Num(0.002)),
            ("inputs", CValue::Arr(vec![s(top), s(floor)])),
            ("lower_deviation", s("-0.05 mm")),
            ("name", s(name)),
            ("nominal", s("20 mm")),
            ("upper_deviation", s("0.05 mm")),
            ("variant", s("plane_plane_distance")),
        ];
        go(t, "construct.relate_elements@1", &args);
    };
    let hand = [plane(&mut t, "Hand top", &points("20.031")), plane(&mut t, "Hand floor", floor)];
    height(&mut t, "Hand height", &hand[0].1, &hand[1].1);
    // The part that the program is recorded from.
    let (from, top) = plane(&mut t, "Top", &points("20.084"));
    let below = plane(&mut t, "Floor", floor).1;
    height(&mut t, "Height", &top, &below);
    let template = [("template", s("tmpl:char-table")), ("title", s("Block"))];
    let report = text(&go(&mut t, "report.apply_template@1", &template).1, "report_id");
    let mut to = String::new();
    for (command, name, file) in [
        ("report.export_html@1", "name", "block.html"),
        ("report.export_pdf@1", "name", "block.pdf"),
        ("report.export_csv@1", "base", "block"),
    ] {
        to = go(&mut t, command, &[("resolved", s(&report)), ("root", s("root:work")), (name, s(file))]).0;
    }
    let (id, digest) = program_of(&mut t, &from, &to, &[]);
    let mut digest = lifted(&mut t, &id, &digest);
    let steps: Vec<String> = items(&show(&mut t, &id, "command")).iter().map(|r| text(r, "step_id")).collect();
    for (step, name) in [(&steps[0], "measured"), (&steps[2], "floor")] {
        let value = [
            ("arg", s("coordinates")),
            ("expected_digest", s(&digest)),
            ("name", s(name)),
            ("program", s(&id)),
            ("step", s(step)),
        ];
        digest = text(&go(&mut t, "program.lift_value@1", &value).1, "draft_digest");
    }
    let mut runs = Vec::new();
    // The last two have the coordinates of the part that was measured by hand and of the recorded one.
    for (serial, z) in [("SN-1", "20.012"), ("SN-2", "20.074"), ("SN-3", "20.031"), ("SN-4", "20.084")] {
        let binding = obj(&[("floor", s(floor)), ("measured", s(&points(z)))]);
        let ran = trial(&mut t, &id, &digest, &[("binding", binding), ("serial", s(serial))]);
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        runs.push(text(&ran, "run_id"));
    }
    let read = |name: &str| std::fs::read(base.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    // The run says which of its values came from its own input, so a part with the coordinates of another one has its
    // values too (D-125, 14).
    for (run, (serial, own, off, other)) in runs.iter().zip([
        ("SN-1", "20.012", "0.012", ["SN-2", "20.074"]),
        ("SN-2", "20.074", "0.074", ["SN-1", "20.012"]),
        ("SN-3", "20.031", "0.031", ["SN-4", "20.084"]),
        ("SN-4", "20.084", "0.084", ["SN-3", "20.031"]),
    ]) {
        let shown = words_of(&read(&format!("block-{run}.html")));
        let not_here = shown.split_once("Not in this report").unwrap_or_else(|| panic!("{shown}")).1;
        assert!(not_here.contains("2 point sets are not in this report: Top dots, Floor dots."), "{not_here}");
        for expected in
            [own, off, "19.95", "20.05", "Measured in this run", "measured in this run (distance", "|Top||plane|"]
        {
            assert!(shown.contains(expected), "{expected}: {shown}");
        }
        assert_eq!(shown.contains("is outside its limits"), ["SN-2", "SN-4"].contains(&serial), "{shown}");
        // The height is among the values, with its limits, so it is not listed a second time as not compared.
        assert!(!shown.contains("Not compared.") && !shown.contains("in this project"), "{shown}");
        assert!(!shown.contains("not among the values"), "{shown}");
        assert!(
            shown.contains(&format!("Serial: {serial}")) || shown.contains(&format!("Serial: |{serial}")),
            "{shown}"
        );
        assert!(read(&format!("block-{run}.pdf")).starts_with(b"%PDF"));
        let tables: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .filter_map(|e| Some(e.unwrap().file_name().into_string().unwrap()).filter(|n| n.contains(run)))
            .filter(|n| n.ends_with(".csv"))
            .collect();
        let tables: String = tables.iter().map(|n| String::from_utf8(read(n)).unwrap()).collect();
        assert!(tables.contains(own), "{tables}");
        let others = ["20.012", "20.031", "20.074", "20.084"].into_iter().filter(|z| *z != own);
        for strange in ["Hand", other[0], other[1]].into_iter().chain(others) {
            assert!(!shown.contains(strange) && !tables.contains(strange), "{strange}: {shown}\n{tables}");
        }
    }
}

/// D-125, 10: a step after the report could fail, and the file would look finished.
#[test]
fn a_program_with_a_step_after_its_report_is_refused() {
    let base = two_parts("programs-report-last");
    let mut t = open(&base, true);
    let report = text(&go(&mut t, "report.create_report@1", &[("title", s("Bracket"))]).1, "report_id");
    go(&mut t, "report.add_page@1", &[("report", s(&report))]);
    let args = r#""name":{"literal":"r-{run}.html"},"resolved":{"literal":"REPORT"},"root":{"literal":"root:work"}"#;
    let id = written_step(1);
    let export = format!(
        r#"{{"args":{{{}}},"command":"report.export_html","kind":"invoke","major":1,"step_id":"{id}"}}"#,
        args.replace("REPORT", &report)
    );
    let after = importing(2, r#"{"literal":"root:in/part1.csv"}"#);
    let rest = r#""params":[],"subroutines":[],"variables":[]"#;
    let shared = format!(r#""shared_elements":["root:in/map.json","{report}"]"#);
    let pinned = format!(r#"{shared},"shared_files":{{"root:in/map.json":"{}"}}"#, held(&base, "in/map.json"));
    let digest = written(&mut t, &base, &format!(r#""main":[{export},{after}],"meta":{{{pinned}}},{rest}"#));
    assert_eq!(findings(&mut t), ["report_not_last"]);
    let ran = done(try_out(&mut t, &digest, &[RECORDED]));
    assert_eq!(failure(&ran), "program_check_failed");
    let written = |e: std::io::Result<std::fs::DirEntry>| e.unwrap().file_name().to_string_lossy().ends_with(".html");
    assert!(!std::fs::read_dir(&base).unwrap().any(written), "no report is left");
}

/// D-125, 6: the folder and the name of a report are two parameters. The name takes the placeholders, and what
/// cannot be written is refused before the first entry.
#[test]
fn a_report_has_the_serial_in_its_name_and_is_refused_before_the_start() {
    let base = two_parts("programs-report-names");
    let mut t = open(&base, true);
    let report = text(&go(&mut t, "report.create_report@1", &[("title", s("Bracket"))]).1, "report_id");
    go(&mut t, "report.add_page@1", &[("report", s(&report))]);
    let program = |n: u32, files: &[(&str, &str)]| {
        let step = |(i, (root, name)): (usize, &(&str, &str))| {
            let id = written_step(u32::try_from(i).unwrap() + 1);
            format!(
                r#"{{"args":{{"name":{{"literal":"{name}"}},"resolved":{{"literal":"{report}"}},"root":{{"literal":"{root}"}}}},"command":"report.export_html","kind":"invoke","major":1,"step_id":"{id}"}}"#
            )
        };
        let steps: Vec<String> = files.iter().enumerate().map(step).collect();
        let id = format!("0190d000-0000-7000-8000-{:012}", 900 + n);
        let rest = r#""params":[],"subroutines":[],"variables":[]"#;
        let main = steps.join(",");
        let meta = format!(r#"{{"shared_elements":["{report}"]}}"#);
        (
            id.clone(),
            format!(
                r#"{{"format":"fid-program","format_version":1,"main":[{main}],"meta":{meta},"program_id":"{id}",{rest}}}"#
            ),
        )
    };
    let mut attempt = |n: u32, files: &[(&str, &str)], serial: Option<&str>| {
        let (id, doc) = program(n, files);
        std::fs::write(base.join("in/prog.json"), doc).unwrap();
        let made = go(&mut t, "program.import_draft@1", &[("source", s("root:in/prog.json"))]).1;
        let checked = done(send(&mut t, "program.check@1", obj(&[("program_id", s(&id))])));
        assert_eq!(text_in(&checked, "diagnostics", "code"), Vec::<String>::new(), "{files:?}");
        let mut ask = vec![("program", s(&id)), ("program_digest", s(&text(&made, "draft_digest")))];
        ask.push(("trial", CValue::Bool(true)));
        ask.extend(serial.map(|serial| ("serial", s(serial))));
        send(&mut t, "program.run@1", obj(&ask))
    };
    let named = [("root://work", "{serial}.html"), ("root:work", "x-{serial}.html")];
    let ran = done(attempt(1, &named, Some("SN-7")));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    assert!(base.join("SN-7.html").exists() && base.join("x-SN-7.html").exists());
    assert!(refused(attempt(2, &named, None)).1.contains("serial_missing"));
    assert!(refused(attempt(3, &named, Some("SN-7"))).1.contains("output_unusable: root:work/SN-7.html"));
    let twice = [("root://work", "{serial}.html"), ("root:work", "{serial}.html")];
    assert!(refused(attempt(4, &twice, Some("SN-8"))).1.contains("two steps write it"));
    let long = format!("{}-{{serial}}.html", "a".repeat(100));
    let refusal = refused(attempt(5, &[("root:work", &long)], Some(&"9".repeat(40)))).1;
    assert!(refusal.contains("more than 128 bytes"), "{refusal}");
}

/// D-125 in a batch: every part gets its report, with its own value, serial and name. The part whose file cannot
/// be read gets none, and a serial that has a report is refused before anything starts.
#[test]
fn a_batch_writes_a_report_for_every_part_that_was_measured() {
    let base = two_parts("programs-batch-reports");
    let dir = base.join("p");
    std::fs::write(base.join("in/bad.csv"), "nonsense\n").unwrap();
    let mut t = open(&base, true);
    let report = text(&go(&mut t, "report.create_report@1", &[("title", s("Bracket"))]).1, "report_id");
    go(&mut t, "report.add_page@1", &[("report", s(&report))]);
    let export = format!(
        r#"{{"args":{{"name":{{"literal":"{{serial}}.html"}},"resolved":{{"literal":"{report}"}},"root":{{"literal":"root:work"}}}},"command":"report.export_html","kind":"invoke","major":1,"step_id":"{}"}}"#,
        written_step(2)
    );
    let meta = format!(
        r#"{{"shared_elements":["root:in/map.json","{report}"],"shared_files":{{"root:in/map.json":"{}"}}}}"#,
        held(&base, "in/map.json")
    );
    let doc = format!(
        r#""main":[{},{export}],"meta":{meta},"params":[{}],"subroutines":[],"variables":[]"#,
        importing(1, INPUT_1),
        file_param("input_1", "part1")
    );
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    drop(t);

    let table = "{serial},input_1\nSN-1,root:in/part1.csv\nSN-2,root:in/bad.csv\nSN-3,root:in/part2.csv\n";
    std::fs::write(base.join("in/batch.csv"), table).unwrap();
    let mut t = open(&base, false);
    let ran = done(run_batch(&mut t, WRITTEN, false));
    assert_eq!(states(&ran), ["succeeded", "failed", "succeeded"], "{ran:?}");
    let read = |serial: &str| std::fs::read(base.join(format!("{serial}.html")));
    for (serial, own, other) in [("SN-1", "0.0123", "0.0345"), ("SN-3", "0.0345", "0.0123")] {
        let shown = words_of(&read(serial).unwrap());
        assert!(shown.contains(own) && !shown.contains(other), "{serial}: {shown}");
        assert!(shown.contains(&format!("Serial: {serial}")) && !shown.contains("This is a trial"), "{shown}");
    }
    assert!(read("SN-2").is_err(), "a part that could not be measured has no report");
    let before = entries(&dir).len();
    let again = "{serial},input_1\nSN-4,root:in/part1.csv\nSN-1,root:in/part2.csv\n";
    std::fs::write(base.join("in/batch.csv"), again).unwrap();
    let why = refused(run_batch(&mut t, WRITTEN, false)).1;
    assert!(why.contains("row 2") && why.contains("output_unusable: root:work/SN-1.html"), "{why}");
    assert!(read("SN-4").is_err() && entries(&dir).len() == before, "nothing started");
    assert!(words_of(&read("SN-1").unwrap()).contains("0.0123"), "the first report is untouched");
}

/// D-125 with an alignment: the comparison of the run names the alignment that the run made, with every doubt
/// about it, and is counted among the comparisons of the run alone.
#[test]
fn a_report_of_a_run_says_what_is_open_about_its_alignment() {
    let base = two_parts("programs-report-alignment");
    let mesh = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
    std::fs::copy(mesh, base.join("in/cube.3mf")).unwrap();
    let mut t = open(&base, true);
    go(&mut t, "import.mesh_3mf@1", &[("source", s("root:in/cube.3mf"))]);
    let cube = meshes(&mut t).remove(0);
    let report = text(&go(&mut t, "report.create_report@1", &[("title", s("Cube"))]).1, "report_id");
    go(&mut t, "report.add_page@1", &[("report", s(&report))]);
    let points = [("coordinates", s("0 0 0; 1 0 0; 0 1 0; 1 1 0")), ("name", s("scan")), ("unit", s("mm"))];
    let (from, made) = go(&mut t, "geo.create_point_set@1", &points);
    let scan = text(&made, "element");
    let matrix = ARGUMENTS.iter().find(|(c, _)| *c == "align.set_matrix").unwrap().1;
    let CValue::Obj(matrix) = parse(matrix.as_bytes()).unwrap() else { panic!() };
    let placed = done(send(&mut t, "align.set_matrix@1", CValue::Obj(matrix)));
    let alignment = text(&placed, "alignment");
    let compare = |t: &mut Track, alignment: &str| {
        let args = [
            ("actual", s(&scan)),
            ("alignment", s(alignment)),
            ("max_angle", CValue::Num(3.0)),
            ("max_distance", CValue::Num(0.2)),
            ("method", s("shortest")),
            ("nominal", s(&cube)),
        ];
        go(t, "compare.surface_cad@1", &args)
    };
    compare(&mut t, "none");
    compare(&mut t, &alignment);
    let export = [("name", s("cube.html")), ("resolved", s(&report)), ("root", s("root:work"))];
    let (to, _) = go(&mut t, "report.export_html@1", &export);
    let shared = CValue::Arr(vec![s(&cube), s(&report)]);
    let (id, digest) = program_of(&mut t, &from, &to, &[("shared", shared)]);
    let digest = lifted(&mut t, &id, &digest);
    let ran = trial(&mut t, &id, &digest, &[]);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let file = format!("cube-{}.html", text(&ran, "run_id"));
    let shown = words_of(&std::fs::read(base.join(file)).unwrap());
    assert!(shown.contains("Scan comparison 2 of 2") && !shown.contains("of 4"), "{shown}");
    for expected in ["made from numbers only", "None. The scan was compared in the coordinates", "Remark on the scan"] {
        assert!(shown.contains(expected), "{expected}: {shown}");
    }
    assert!(!shown.contains(&alignment), "the alignment of the recorded part: {shown}");
}

/// A program that somebody writes by hand: each step takes the ID that an earlier one answered. An ID of another
/// kind passes the check, and the command refuses it.
#[test]
fn a_written_program_hands_ids_from_step_to_step() {
    let step = |n: u32, command: &str, args: &str, bind: &str| {
        let id = written_step(n);
        format!(
            r#"{{"args":{{{args}}},"bind":"{bind}","command":"{command}","kind":"invoke","major":1,"step_id":"{id}"}}"#
        )
    };
    let points =
        r#""coordinates":{"literal":"0 0 0; 1 0 0; 0 1 0; 1 1 0"},"name":{"literal":"top"},"unit":{"literal":"mm"}"#;
    let fit = r#""element":{"expr":"points.element"},"name":{"literal":"face"}"#;
    let rename = r#""id":{"expr":"face.element"},"name":{"literal":"renamed"}"#;
    // The plane is no set of points.
    let wrong = r#""element":{"expr":"face.element"},"name":{"literal":"again"}"#;
    for (last, outcome, steps) in [
        (step(3, "project.rename_element", rename, "last"), "succeeded", 3.0),
        (step(3, "fit.ls_plane", wrong, "last"), "failed", 2.0),
    ] {
        let base = two_parts("programs-written-ids");
        let mut t = open(&base, true);
        let main = [step(1, "geo.create_point_set", points, "points"), step(2, "fit.ls_plane", fit, "face"), last];
        let rest = r#""meta":{},"params":[],"subroutines":[],"variables":[]"#;
        let digest = written(&mut t, &base, &format!(r#""main":[{}],{rest}"#, main.join(",")));
        assert_eq!(findings(&mut t), ["recorded_data"]);
        let ran = done(try_out(&mut t, &digest, &[]));
        assert_eq!(text(&ran, "outcome"), outcome, "{ran:?}");
        assert_eq!(field(&ran, "steps_run"), Some(CValue::Num(steps)), "{ran:?}");
    }
}

/// A program that imports the file of a part and exports its report with `exports`, each a command with its
/// arguments but the report, in a project where the part `part1` was imported by hand. Gives the digest.
fn reporting(t: &mut Track, base: &Path, exports: &[(&str, &str)]) -> String {
    let part = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("Caliper")),
    ];
    go(t, "import.results_csv@1", &part);
    let report = text(&go(t, "report.create_report@1", &[("title", s("Bracket"))]).1, "report_id");
    go(t, "report.add_page@1", &[("report", s(&report))]);
    let mut steps = vec![importing(1, INPUT_1)];
    for (n, (command, args)) in exports.iter().enumerate() {
        let id = written_step(u32::try_from(n).unwrap() + 2);
        steps.push(format!(
            r#"{{"args":{{"resolved":{{"literal":"{report}"}},"root":{{"literal":"root:work"}},{args}}},"command":"{command}","kind":"invoke","major":1,"step_id":"{id}"}}"#
        ));
    }
    let map = held(base, "in/map.json");
    let meta = format!(
        r#"{{"shared_elements":["root:in/map.json","{report}"],"shared_files":{{"root:in/map.json":"{map}"}}}}"#
    );
    let param = file_param("input_1", "part1");
    let rest = format!(r#""meta":{meta},"params":[{param}],"subroutines":[],"variables":[]"#);
    written(t, base, &format!(r#""main":[{}],{rest}"#, steps.join(",")))
}

/// D-125: what the second part does not have is said, and not left out.
#[test]
fn a_report_says_what_the_second_part_lacks() {
    let base = two_parts("programs-report-lacks");
    let row = |name: &str, value: &str| format!("{name};{value};mm\n");
    let file = |name: &str, rows: &[String]| {
        std::fs::write(
            base.join(format!("in/{name}.csv")),
            format!("characteristic_id;actual;unit\n{}", rows.concat()),
        )
        .unwrap();
    };
    file("part1", &[row("C01", "0,0123"), row("C02", "0,5"), row("C03", "0,7")]);
    file("part2", &[row("C01", "0,0345")]);
    file("empty", &[row("C01", "0,0345"), row("C03", "")]);
    file("whole", &[row("C01", "0,0345"), row("C02", "0,6"), row("C03", "0,8")]);
    let mut t = open(&base, true);
    let digest = reporting(&mut t, &base, &[("report.export_html", r#""name":{"literal":"{serial}.html"}"#)]);
    let mut run = |part: &str, serial: &str| {
        let ran = done(try_out(&mut t, &digest, &[input(part), ("serial", s(serial))]));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        words_of(&std::fs::read(base.join(format!("{serial}.html"))).unwrap())
    };
    let shown = run("part2", "SN-2");
    assert!(
        shown.contains(
            "2 characteristics have a value for another part in this project, but none in this run: C02, C03."
        ),
        "{shown}"
    );
    assert!(!run("whole", "SN-3").contains("none in this run"));
    // A row without its value stops the run, and there is no report.
    let ran = done(try_out(&mut t, &digest, &[input("empty"), ("serial", s("SN-4"))]));
    assert_eq!((text(&ran, "outcome").as_str(), base.join("SN-4.html").exists()), ("failed", false), "{ran:?}");
}

/// D-072: what somebody entered while the program ran stands in the report under the name of who entered it, and
/// as what it is: no measurement of the program.
#[test]
fn a_report_says_who_entered_a_value() {
    let base = two_parts("programs-report-entered");
    let mut t = open(&base, true);
    let digest = reporting(&mut t, &base, &[("report.export_html", r#""name":{"literal":"{serial}.html"}"#)]);
    let gauge = format!(
        r#""main":[{{"descriptor":{{"fields":[{{"name":"gap","quantity_kind":"length","response":"quantity","unit":"mm"}}],"format":"operator-v1","prompt":"Read the gap."}},"kind":"operator","step_id":"{}"}},"#,
        written_step(8)
    );
    let file = base.join("in/prog.json");
    let asking = std::fs::read_to_string(&file).unwrap().replace(r#""main":["#, &gauge);
    std::fs::write(&file, asking).unwrap();
    let import = [("source", s("root:in/prog.json")), ("expected_digest", s(&digest))];
    let digest = text(&go(&mut t, "program.import_draft@1", &import).1, "draft_digest");
    drop(t);
    let mut t = agent_session(&base, "robot");
    let ran = done(try_out(&mut t, &digest, &[input("part2"), ("serial", s("SN-2"))]));
    let answer = [
        ("answer", obj(&[("gap", obj(&[("unit", s("mm")), ("value", s("20.10"))]))])),
        ("iteration_path", CValue::Arr(vec![])),
        ("run", s(&text(&ran, "run_id"))),
        ("step_id", s(&written_step(8))),
    ];
    let end = done(send(&mut t, "program.answer_step@1", obj(&answer)));
    assert_eq!(text_at(&end, &["result", "outcome"]).as_deref(), Some("succeeded"), "{end:?}");
    let shown = words_of(&std::fs::read(base.join("SN-2.html")).unwrap());
    let line = "Entered: gap|";
    let (_, after) = shown.split_once(line).unwrap_or_else(|| panic!("{shown}"));
    assert!(after.contains("20.10 mm. Entered by the assistant robot"), "{shown}");
}

/// D-125, 6: the tables of an earlier export are in the way before anything is measured, and an export that
/// fails after another one leaves the finished one and a failed run.
#[test]
fn an_export_that_cannot_be_written_is_found_early_and_one_that_fails_is_told() {
    let base = two_parts("programs-report-fails");
    let mut t = open(&base, true);
    let html = ("report.export_html", r#""name":{"literal":"{serial}.html"}"#);
    let csv = ("report.export_csv", r#""base":{"literal":"{serial}"}"#);
    // The report is not in SI units, so this one is refused when it is its turn.
    let si = ("report.export_spreadsheet", r#""name":{"literal":"{serial}.xlsx"},"units":{"literal":"si"}"#);
    let digest = reporting(&mut t, &base, &[html, csv, si]);
    let ask = |serial: &str| [input("part2"), ("serial", s(serial))];
    let before = entries(&base.join("p")).len();
    std::fs::write(base.join("SN-1-02.csv"), "of an earlier run").unwrap();
    let why = refused(try_out(&mut t, &digest, &ask("SN-1"))).1;
    assert!(why.contains("output_unusable: root:work/SN-1-02.csv"), "{why}");
    assert_eq!(entries(&base.join("p")).len(), before, "nothing was measured");
    let ran = done(try_out(&mut t, &digest, &ask("SN-2")));
    assert_eq!((text(&ran, "outcome"), failure(&ran).is_empty()), ("failed".into(), false), "{ran:?}");
    assert_eq!(text_at(&ran, &["failed_step", "step_id"]).unwrap(), written_step(4));
    assert!(words_of(&std::fs::read(base.join("SN-2.html")).unwrap()).contains("0.0345"));
    assert!(base.join("SN-2-meta.json").exists() && !base.join("SN-2.xlsx").exists());
    let shown = done(send(&mut t, "program.get_run_state@1", obj(&[("run", s(&text(&ran, "run_id")))])));
    assert_eq!(text(&shown, "state"), "failed", "{shown:?}");
    // What goes into a file name is a name on every system.
    for serial in ["..", "a/b", r"a\b", "CON", "a.", ".a", "\u{e9}", "a:b", "a b", "", "a..b", "nul.txt", "{run}"] {
        let e = try_out(&mut t, &digest, &ask(serial));
        assert_eq!(e.outcome, Outcome::Failed, "{serial:?}");
    }
    assert!(!base.join("CON.html").exists() && !base.join("a.html").exists());
}

/// Runs of good and bad parts one after the other, and one that is cancelled, leave nothing in each other nor
/// in the project: a report on the working branch shows the recorded part alone.
#[test]
fn runs_leave_nothing_in_each_other_or_in_the_project() {
    let base = two_parts("programs-report-between");
    std::fs::write(base.join("in/bad.csv"), "nonsense\n").unwrap();
    std::fs::write(base.join("in/header.csv"), "name;actual;unit\nC01;0,0999;mm\n").unwrap();
    let mut t = open(&base, true);
    let digest = reporting(&mut t, &base, &[("report.export_html", r#""name":{"literal":"{serial}.html"}"#)]);
    for (part, serial, value) in [
        ("part2", "SN-1", Some("0.0345")),
        ("bad", "SN-2", None),
        ("header", "SN-3", None),
        ("part1", "SN-4", Some("0.0123")),
    ] {
        let ran = done(try_out(&mut t, &digest, &[input(part), ("serial", s(serial))]));
        assert_eq!(text(&ran, "outcome") == "succeeded", value.is_some(), "{part}: {ran:?}");
        let file = std::fs::read(base.join(format!("{serial}.html")));
        assert_eq!(file.is_ok(), value.is_some(), "{part}");
        if let (Ok(file), Some(value)) = (file, value) {
            let shown = words_of(&file);
            let other = if value == "0.0345" { "0.0123" } else { "0.0345" };
            assert!(shown.contains(value) && !shown.contains(other) && !shown.contains("0.0999"), "{shown}");
        }
    }
    drop(t);
    let (mut t, _) = open_desk(&base, true, Script { cancel_at: Some(1), ..Script::default() });
    let ran = done(try_out(&mut t, &digest, &[input("part2"), ("serial", s("SN-5"))]));
    assert_eq!(text(&ran, "outcome"), "cancelled", "{ran:?}");
    assert!(!base.join("SN-5.html").exists());
    drop(t);
    let mut t = open(&base, true);
    let report = text(&go(&mut t, "report.create_report@1", &[("title", s("By hand"))]).1, "report_id");
    go(&mut t, "report.add_page@1", &[("report", s(&report))]);
    let args = [("name", s("main.html")), ("resolved", s(&report)), ("root", s("root:work"))];
    go(&mut t, "report.export_html@1", &args);
    let shown = words_of(&std::fs::read(base.join("main.html")).unwrap());
    assert!(shown.contains("0.0123") && !shown.contains("0.0345") && !shown.contains("Program run"), "{shown}");
}

/// D-125, 8: the ID of a result that only the recorded part has is found by no command of a run, also when the
/// caller gives it, which the program itself may not.
#[test]
fn a_result_of_the_recorded_part_is_not_found_in_a_run() {
    let base = two_parts("programs-recorded-result");
    let mut t = open(&base, true);
    let part = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/part1.csv")),
        ("source_software", s("Caliper")),
    ];
    go(&mut t, "import.results_csv@1", &part);
    let known = done(send(&mut t, "decide.evaluate_rule@1", obj(&[("result", s("C01"))])));
    let recorded = text(&known, "result");
    assert_ne!(recorded, "C01");
    let ask = |t: &mut Track, id: &str| refused(send(t, "unc.propagate_lpu@1", obj(&[("result", s(id))]))).1;
    let there = ask(&mut t, &recorded);
    assert!(there.contains("model_missing"), "on the working branch it is found: {there}");
    let id = written_step(2);
    let step = |arg: &str| {
        format!(
            r#"{{"args":{{"result":{arg}}},"command":"unc.propagate_lpu","kind":"invoke","major":1,"step_id":"{id}"}}"#
        )
    };
    let param = r#"{"name":"which","required":true,"type":"string"}"#;
    let shared = r#""meta":{"shared_elements":["root:in/map.json"]},"subroutines":[],"variables":[]"#;
    let import = importing(1, r#"{"literal":"root:in/part2.csv"}"#);
    let doc = |arg: &str, params: &str| format!(r#""main":[{import},{}],"params":[{params}],{shared}"#, step(arg));
    let digest = written(&mut t, &base, &doc(r#"{"expr":"which"}"#, param));
    let bound = ("binding", obj(&[("which", s(&recorded))]));
    let ran = done(try_out(&mut t, &digest, &[RECORDED, bound]));
    assert!(text(&ran, "outcome") == "failed" && format!("{ran:?}").contains("result_not_found"), "{ran:?}");
}

// ------------------------------------------------------------------ cancelling a batch

/// How a call is asked to stop: after the wait, once or again and again until it has answered.
#[derive(Clone, Copy, Debug)]
struct Stop {
    after: std::time::Duration,
    again: Option<std::time::Duration>,
}

/// What a surface does with a batch: runs a command to its end, asked to stop as `Stop` says.
trait Surface {
    /// The result of a call that was carried out, `None` for one that was cancelled before it did anything.
    fn call(&mut self, command: &str, params: CValue, stop: Option<Stop>) -> Option<CValue>;
}

/// As `fid mcp` has it: the bus on a thread, the wish to stop as a message.
struct OverWorker(
    fid_surface::jobs::Tracker<
        fid_mcp::modes::worker::WorkerTransport,
        fid_surface::jobs::InstantClock,
        fid_surface::jobs::SystemKeySource,
    >,
);

impl Surface for OverWorker {
    fn call(&mut self, command: &str, params: CValue, stop: Option<Stop>) -> Option<CValue> {
        use fid_surface::jobs::State;
        let t = &mut self.0;
        let id = t.submit(command.parse().unwrap(), params, std::time::Duration::from_secs(120)).unwrap();
        let begun = std::time::Instant::now();
        let mut next = stop.map(|s| s.after);
        while !matches!(t.state(id), Some(State::Finished(_)) | None) {
            t.pump(&mut ());
            if next.is_some_and(|at| begun.elapsed() >= at) {
                let _ = t.request_cancel(id);
                next = stop.and_then(|s| s.again).map(|every| begun.elapsed() + every);
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        let e = t.take(id).unwrap().envelope;
        match e.outcome {
            Outcome::Cancelled => None,
            Outcome::Committed | Outcome::Computed => e.result,
            Outcome::Failed if detail(&e, "bus_code").as_deref() == Some("cancelled") => None,
            _ => panic!("{command} {stop:?}: {e:?}"),
        }
    }
}

/// As the desktop has it: the port on a thread, and a canceller of the port.
struct OverPort(fid_compose::HostPort);

impl Surface for OverPort {
    fn call(&mut self, command: &str, params: CValue, stop: Option<Stop>) -> Option<CValue> {
        use fid_bus_api::{ApiReply, BusCall, BusPort};
        use std::sync::atomic::{AtomicBool, Ordering};
        let (canceller, over) = (self.0.canceller(), AtomicBool::new(false));
        let call = BusCall { command: command.parse().unwrap(), params, dry_run: false };
        let reply = std::thread::scope(|threads| {
            threads.spawn(|| {
                let Some(stop) = stop else { return };
                std::thread::sleep(stop.after);
                while !over.load(Ordering::SeqCst) {
                    canceller.cancel();
                    let Some(every) = stop.again else { return };
                    std::thread::sleep(every);
                }
            });
            let reply = self.0.call(&call);
            over.store(true, Ordering::SeqCst);
            reply
        });
        match reply {
            ApiReply::Committed { result, .. } | ApiReply::Computed { result } => result,
            ApiReply::Failed(e) if e.code() == "cancelled" => None,
            other => panic!("{command} {stop:?}: {other:?}"),
        }
    }
}

/// Cancels a batch of three good parts at moments spread over its whole time. Whenever it comes, no part is
/// recorded as failed, for none did; what was left out runs when the batch is resumed; and the journal is whole.
fn cancelled_at_any_moment(t: &mut dyn Surface, id: &str) {
    let ms = |n: f64| std::time::Duration::from_secs_f64(n / 1000.0);
    let start = || {
        let stop = ("stop_on_failure", CValue::Bool(false));
        obj(&[("program", s(id)), stop, ("table", s("root:in/batch.csv"))])
    };
    let begun = std::time::Instant::now();
    let whole = t.call("program.run_batch@1", start(), None).unwrap();
    assert_eq!(states(&whole), ["succeeded"; 3]);
    let whole = begun.elapsed().as_secs_f64() * 1000.0;
    let (mut stopped, mut refused) = (0, 0);
    for n in 0..36 {
        let after = ms(whole * f64::from(n / 3) / 11.0);
        let again = [None, Some(ms(3.0)), Some(ms(16.0))][n as usize % 3];
        let stop = Stop { after, again };
        let Some(cut) = t.call("program.run_batch@1", start(), Some(stop)) else {
            refused += 1;
            continue;
        };
        let was = states(&cut);
        assert!(was.iter().all(|s| ["succeeded", "cancelled", "pending"].contains(&s.as_str())), "{stop:?}: {was:?}");
        assert!(was.iter().filter(|s| *s == "cancelled").count() <= 1, "{stop:?}: {was:?}");
        if was.iter().any(|s| s != "succeeded") {
            stopped += 1;
            let batch = obj(&[("batch", s(&text(&cut, "batch_id")))]);
            // The resume is cut off as well, and then left alone.
            let mut now = t.call("program.resume_batch@1", batch.clone(), Some(stop)).unwrap_or(cut);
            assert!(!states(&now).contains(&"failed".to_string()), "{stop:?}: {:?}", states(&now));
            if states(&now).iter().any(|s| s != "succeeded") {
                now = t.call("program.resume_batch@1", batch, None).unwrap();
            }
            assert_eq!(states(&now), ["succeeded"; 3], "{stop:?} after {was:?}");
        }
        t.call("journal.verify_chain@1", obj(&[]), None).unwrap();
    }
    println!("a whole batch {whole:.0} ms; {stopped} of 36 stopped on the way, {refused} before they began");
    assert!(stopped >= 12, "only {stopped} cancels came while the batch ran");
}

fn for_cancelling(name: &str) -> (std::path::PathBuf, String) {
    let base = temp_dir(name);
    new_project(&base);
    let id = three_parts(&base, "part2.csv");
    (base, id)
}

fn script_host(base: &Path) -> InProcessHost {
    let mut h = host(plain_host(), PortKind::Cli, both_roots(base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    h
}

#[test]
fn a_batch_that_a_client_cancels_records_nothing_false() {
    use fid_mcp::modes::worker::WorkerTransport;
    use fid_surface::jobs::{InstantClock, SystemKeySource, Tracker};
    let (base, id) = for_cancelling("programs-cancel-worker");
    let bus = WorkerTransport::new(script_host(&base).into_transport()).unwrap();
    cancelled_at_any_moment(&mut OverWorker(Tracker::new(bus, InstantClock::new(), SystemKeySource::new())), &id);
}

#[test]
fn a_batch_that_the_app_cancels_records_nothing_false() {
    let (base, id) = for_cancelling("programs-cancel-port");
    cancelled_at_any_moment(&mut OverPort(script_host(&base).into_port()), &id);
}

/// A program that somebody wrote with a negative zero runs, and every step reads what the steps before it made. The
/// canonical form of a program has no sign of a zero, so no step ever saw one as a number; the text `-0` it does.
#[test]
fn a_negative_zero_in_a_program_file_is_a_zero() {
    let base = two_parts("programs-zero");
    let mut t = open(&base, true);
    let step = |n: u32, name: &str, more: &str| {
        let args = format!(r#"{{"mode":{{"literal":"nested"}},"name":{{"literal":"{name}"}},{more}}}"#);
        let id = written_step(n);
        format!(r#"{{"args":{args},"command":"align.create_frame","kind":"invoke","major":1,"step_id":"{id}"}}"#)
    };
    let steps = [
        step(1, "T", r#""translate":{"literal":[-0.0,0,0.01]}"#),
        step(2, "R", r#""rotation":{"literal":[[0,-1,-0.0],[1,0,-0.0],[0,0,1]]}"#),
        step(3, "Q", r#""translate":{"literal":[{"unit":"mm","value":"-0"},{"unit":"mm","value":"1"},0]}"#),
        step(4, "L", r#""translate":{"literal":[0,0,0.01]}"#),
    ];
    let doc = format!(r#""main":[{}],{MAPPED},"params":[],"subroutines":[],"variables":[]"#, steps.join(","));
    let digest = written(&mut t, &base, &doc);
    let ran = done(try_out(&mut t, &digest, &[]));
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
}

/// A flat scan of the design in its middle, `up` mm above it.
fn flat_scan(up: f64) -> String {
    let at = |x: u32, y: u32| format!("vertex {} {} {up}\n", 5 * x, 5 * y);
    let facet = |of: [String; 3]| format!("facet normal 0 0 1\nouter loop\n{}endloop\nendfacet\n", of.concat());
    let cells = (1..7).flat_map(|x| (1..5).map(move |y| (x, y)));
    let one =
        |(x, y)| facet([at(x, y), at(x + 1, y), at(x + 1, y + 1)]) + &facet([at(x, y), at(x + 1, y + 1), at(x, y + 1)]);
    format!("solid scan\n{}endsolid scan\n", cells.map(one).collect::<String>())
}

/// Two steps that every inspection of a scan has: read the file in its unit, and compare it with the design,
/// which every part shares. The third writes what was read. A run takes its own file, also when a file has the
/// name of the last part's and other content.
#[test]
fn a_program_compares_the_scan_file_of_each_part_with_one_design() {
    let base = temp_dir("programs-scan-file");
    let dir = new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    // A block of 100 x 60 x 40 mm, whose top the scans see.
    let design = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/cad/step/cmd/block.stp");
    std::fs::copy(design, base.join("in/design.stp")).unwrap();
    std::fs::write(base.join("in/part1.stl"), flat_scan(40.1)).unwrap();
    std::fs::write(base.join("in/scan.stl"), flat_scan(40.25)).unwrap();
    let mut t = open(&base, true);
    let nominal = send(&mut t, "import.cad_step@1", obj(&[("source", s("root:in/design.stp"))]));
    let first = |made: &CValue| {
        let Some(CValue::Arr(ids)) = field(made, "elements") else { panic!("{made:?}") };
        ids.first().and_then(|id| if let CValue::Str(id) = id { Some(id.clone()) } else { None }).unwrap()
    };
    let nominal = first(&done(nominal));
    let ask = [("role", s("actual")), ("source", s("root:in/part1.stl")), ("unit", s("mm"))];
    let e = send(&mut t, "import.mesh_stl@1", obj(&ask));
    let from = e.journal_entry_hash.clone().unwrap_or_else(|| panic!("{e:?}"));
    let scan = first(&done(e));
    let compare = |t: &mut Track, scan: &str| {
        let mut ask = vec![("actual", s(scan)), ("nominal", s(&nominal)), ("alignment", s("none"))];
        ask.extend([("max_angle", CValue::Num(1.0)), ("max_distance", CValue::Num(0.001)), ("method", s("shortest"))]);
        done(send(t, "compare.surface_cad@1", obj(&ask)))
    };
    compare(&mut t, &scan);
    let target = ("target", s("root:work/read.stl"));
    let export = send(&mut t, "export.mesh_stl@1", obj(&[("source", s(&scan)), target]));
    let to = export.journal_entry_hash.clone().unwrap_or_else(|| panic!("{export:?}"));
    done(export);
    let shared = CValue::Arr(vec![s(&nominal)]);
    let range = obj(&[("from", s(&from)), ("shared", shared), ("to", s(&to))]);
    let made = done(send(&mut t, "program.from_journal@1", range));
    let id = text(&made, "program_id");
    let lift = obj(&[("expected_digest", s(&text(&made, "draft_digest"))), ("program", s(&id))]);
    let digest = text(&done(send(&mut t, "program.lift_parameters@1", lift)), "draft_digest");
    done(life(&mut t, "register", &id, &digest));
    done(life(&mut t, "release", &id, &digest));
    drop(t);

    let mut t = open(&base, false);
    let mut run = || {
        let inputs = obj(&[("input_1", s("root:in/scan.stl"))]);
        let ran = done(send(&mut t, "program.run@1", obj(&[("inputs", inputs), ("program", s(&id))])));
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        let all = entries(&dir);
        let own: Vec<_> = all.into_iter().filter(|e| e.0 == text(&ran, "branch")).collect();
        let compared = own.iter().find(|e| e.1 == "compare.surface_cad").unwrap();
        assert_eq!(text(&compared.2, "nominal"), nominal);
        assert_ne!(text(&compared.2, "actual"), scan);
        std::fs::read(base.join(format!("read-{}.stl", text(&ran, "run_id")))).unwrap()
    };
    // The heights in the binary file that each run wrote, in millimetres: an export without a unit writes them.
    let height = |stl: Vec<u8>| f32::from_le_bytes(stl[84 + 12 + 8..84 + 12 + 12].try_into().unwrap());
    assert!((height(run()) - 40.25).abs() < 1e-5);
    // The next part: the scanner writes to the same name.
    std::fs::write(base.join("in/scan.stl"), flat_scan(39.6)).unwrap();
    assert!((height(run()) - 39.6).abs() < 1e-5);
}

/// D-076, 9: the entries of a batch on the working branch replay without its table and its parts, and also after
/// it was cut off and resumed. Its runs are on branches of their own. `replay_record.rs` relies on this.
#[test]
fn a_batch_replays_from_its_entries() {
    let base = two_parts("programs-batch-replay");
    let mut t = open(&base, true);
    let main = format!("{},{}", importing(1, INPUT_1), exporting_to(3, "root:work/{serial}.dfq"));
    let param = file_param("input_1", "part1");
    let doc = format!(r#"{MAPPED},"params":[{param}],"variables":[],"subroutines":[],"main":[{main}]"#);
    let digest = written(&mut t, &base, &doc);
    done(life(&mut t, "register", WRITTEN, &digest));
    done(life(&mut t, "release", WRITTEN, &digest));
    drop(t);
    let table = "input_1,{serial}\nroot:in/part2.csv,A\nroot:in/part1.csv,B\nroot:in/part2.csv,C\n";
    std::fs::write(base.join("in/batch.csv"), table).unwrap();
    let (mut t, _) = open_desk(&base, false, Script { cancel_at: Some(1), ..Script::default() });
    let batch = obj(&[("program", s(WRITTEN)), ("table", s("root:in/batch.csv"))]);
    let cut = done(send(&mut t, "program.run_batch@1", batch));
    assert_eq!(states(&cut), ["cancelled", "pending", "pending"]);
    drop(t);
    let mut t = open(&base, false);
    assert_eq!(states(&done(send(&mut t, "program.resume_batch@1", obj(&[])))), ["succeeded"; 3]);
    drop(t);
    std::fs::remove_dir_all(base.join("in")).unwrap();
    for serial in ["A", "B", "C"] {
        std::fs::write(base.join(format!("{serial}.dfq")), "of somebody else").unwrap();
    }
    let report = worker(&base.join("p"), &base.join("fid-replay-0"), &[]).unwrap();
    let mut found = std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for (command, outcome) in
        text_in(&report, "entries", "command").into_iter().zip(text_in(&report, "entries", "outcome"))
    {
        found.entry(command).or_default().insert(outcome);
    }
    for command in ["program.run_batch@1", "project.record_batch_run@1", "program.resume_batch@1"] {
        assert_eq!(found[command], ["IDENTICAL".to_owned()].into(), "{report:?}");
    }
}

// ------------------------------------------------------------------ checks and decisions of this program (D-099)

/// A recorded check with its decision runs on the next part. The points are bound by the caller, the datum is
/// measured anew, and the decision is about the part of the run and never about the recorded one.
#[test]
fn a_recorded_check_decides_on_the_part_of_the_run() {
    let base = temp_dir("programs-gdt");
    new_project(&base);
    let mut t = open(&base, true);
    let json = |t: &str| parse(t.as_bytes()).unwrap();
    let mut ok = |command: &str, args: &str| go(&mut t, &format!("{command}@1"), &pairs(json(args)));
    let part = text(&ok("project.create_part", r#"{"label":"Housing"}"#).1, "part");
    let revision = ok("project.create_revision", &format!(r#"{{"part":"{part}","label":"A"}}"#));
    let revision = text(&revision.1, "revision");
    let plan = text(&ok("project.create_plan", &format!(r#"{{"revision":"{revision}"}}"#)).1, "plan");
    let run = ok("project.create_run", &format!(r#"{{"plan":"{plan}","revision":"{revision}"}}"#));
    let run = text(&run.1, "run");
    let shown = ok("gdt.show_rules", "{}").1;
    ok("gdt.adopt_rules", &format!(r#"{{"table_digest":"{}"}}"#, text(&shown, "table_digest")));
    let spec = r#""dialect":"ASME","standards":["std:asme:y14.5:2018"]"#;
    let profile = text(&shown, "defaults_profile");
    ok("gdt.set_plan_spec", &format!(r#"{{"plan":"{plan}",{spec},"defaults_profile":"{profile}"}}"#));
    let datum =
        r#"{"datum":{"datum":{"component":"ACTUAL","label":"A","material":"NONE"}},"precedence":{"known":"PRIMARY"}}"#;
    let zone = r#""material":"NONE","tolerance":{"text":"0.040","unit":"mm"},"zone_shape":{"planar":{}}"#;
    let body = format!(
        r#"{{"definition":{{}},"fcf":{{"segments":[{{"datums":[{datum}],{zone}}}],"symbol":"Parallelism"}},"kind":{{"qif":"Parallelism"}}}}"#
    );
    let made = ok("gdt.create_characteristic", &format!(r#"{{"plan":"{plan}","characteristic":{body}}}"#));
    let char = text_at(&made.1, &["characteristic", "id"]).unwrap();
    // A face of 100 x 60 mm at `z` that leans by `lean`, in millimetres, as text: a program can ask for that.
    let face = |z: f64, lean: f64| {
        let at = |i: i32| (f64::from(i % 3), f64::from(i / 3));
        let row = |(u, v): (f64, f64)| format!("{} {} {}", 50.0 * u, 30.0 * v, z + lean / 2.0 * u);
        (0..9).map(at).map(row).collect::<Vec<_>>().join("; ")
    };
    let stage = text(&ok("project.add_stage", &format!(r#"{{"run":"{run}","label":"Piece 1"}}"#)).1, "stage");
    ok("project.set_active_stage", &format!(r#"{{"stage":"{stage}"}}"#));
    // The recorded piece is good: its top leans by 0.002 mm.
    let set = |name: &str, points: String| format!(r#"{{"name":"{name}","coordinates":"{points}","unit":"mm"}}"#);
    let (from, low) = ok("geo.create_point_set", &set("low", face(0.0, 0.0)));
    let top = ok("geo.create_point_set", &set("top", face(20.0, 2e-3))).1;
    let (low, top) = (text(&low, "element"), text(&top, "element"));
    let datum = r#""label":"A","feature_type":"plane","direction":[0,0,-1]"#;
    ok("gdt.define_datum", &format!(r#"{{{datum},"feature":"{low}"}}"#));
    let size =
        |of: &str| format!(r#"{{"of":"{of}","length":{{"mm":100}},"width":{{"mm":{{"value":"6","unit":"cm"}}}}}}"#);
    let id = format!(r#""char":"{char}","run":"{run}""#);
    ok(
        "check.eval_parallelism",
        &format!(r#"{{{id},"points":"{top}","surfaces":[{},{}],"one_setup":true}}"#, size("points"), size("A")),
    );
    let terms = r#""rule":"dr:simple-acceptance@1","expanded_uncertainty":{"mm":{"value":"2","unit":"um"}},"coverage_factor":2,"basis":"certificate","uncertainty_of":"this_value","point_error":{"mm":0.001},"point_error_basis":"certificate""#;
    let (to, kept) = ok("check.record_decision", &format!("{{{id},{terms}}}"));
    assert_eq!(text(&kept, "outcome"), "CONFORMS");

    // The characteristic and the run it is measured in are the same for every part.
    let plan_items = [("shared", CValue::Arr(vec![s(&char), s(&run)]))];
    let (program, digest) = program_of(&mut t, &from, &to, &plan_items);
    let steps = items(&show(&mut t, &program, "command"));
    let lift = [
        ("arg", s("coordinates")),
        ("expected_digest", s(&digest)),
        ("name", s("top")),
        ("program", s(&program)),
        ("step", s(&text(&steps[1], "step_id"))),
    ];
    let digest = text(&go(&mut t, "program.lift_value@1", &lift).1, "draft_digest");
    for (lean, want) in [(0.1, "NONCONFORMS"), (3e-3, "CONFORMS")] {
        let bind = [("binding", obj(&[("top", s(&face(20.0, lean)))]))];
        let ran = trial(&mut t, &program, &digest, &bind);
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        // Whoever started the run sees the verdict on this part, and what it holds under.
        let shown = done(send(&mut t, "program.show_results@1", obj(&[("run", s(&text(&ran, "run_id")))])));
        assert_eq!(text_in(&shown, "checks", "decision"), [want], "{shown:?}");
        assert!(text_in(&shown, "checks", "verdict")[0].starts_with(&format!("{want}, if ")), "{shown:?}");
        // What the run did stays on its branch.
        let seen = done(send(&mut t, "gdt.list_results@1", obj(&[])));
        assert_eq!(text_in(&seen, "results", "decision"), ["CONFORMS"]);
    }
    // Two pieces come into one run, a bad one first. It has one stage and cannot open another, so it stops at the
    // second, and the verdict on the first stays.
    let again = |points: &str| {
        format!(r#"{{{id},"points":"{points}","surfaces":[{},{}],"one_setup":true}}"#, size("points"), size("A"))
    };
    let mut ok = |command: &str, args: &str| go(&mut t, &format!("{command}@1"), &pairs(json(args)));
    let stage = text(&ok("project.add_stage", &format!(r#"{{"run":"{run}","label":"Piece 2"}}"#)).1, "stage");
    ok("project.set_active_stage", &format!(r#"{{"stage":"{stage}"}}"#));
    let (from, low) = ok("geo.create_point_set", &set("low 2", face(0.0, 0.0)));
    ok("gdt.define_datum", &format!(r#"{{{datum},"feature":"{}"}}"#, text(&low, "element")));
    let mut to = String::new();
    for (name, lean, want) in [("bad", 0.1, "NONCONFORMS"), ("good", 3e-3, "CONFORMS")] {
        let top = text(&ok("geo.create_point_set", &set(name, face(20.0, lean))).1, "element");
        ok("check.eval_parallelism", &again(&top));
        let (entry, kept) = ok("check.record_decision", &format!("{{{id},{terms}}}"));
        assert_eq!(text(&kept, "outcome"), want);
        to = entry;
    }
    let (two, both) = program_of(&mut t, &from, &to, &plan_items);
    let ran = trial(&mut t, &two, &both, &[]);
    assert_eq!(text(&ran, "outcome"), "failed", "{ran:?}");
    let said = format!("{ran:?}");
    assert!(said.contains("second_measurement_in_run"), "{said}");
    let shown = done(send(&mut t, "program.show_results@1", obj(&[("run", s(&text(&ran, "run_id")))])));
    assert_eq!(text_in(&shown, "checks", "decision"), ["NONCONFORMS"], "{shown:?}");
    // A decision on another piece is not one of this run.
    let patch = obj(&[("args", obj(&[("stage", obj(&[("literal", s("Piece 1"))]))]))]);
    let last = text(steps.last().unwrap(), "step_id");
    let edited = done(edit(&mut t, "update_step", &program, &digest, &[("patch", patch), ("step", s(&last))]));
    assert!(text_in(&edited, "diagnostics", "code").contains(&"not_stage_bound".into()), "{edited:?}");
}

fn pairs(v: CValue) -> Vec<(&'static str, CValue)> {
    let CValue::Obj(o) = v else { panic!() };
    o.into_iter().map(|(k, v)| (&*k.leak(), v)).collect()
}
