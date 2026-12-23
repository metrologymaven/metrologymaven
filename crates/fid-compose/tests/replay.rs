//! `journal.replay_exact@1` on a real project (spec node CORE.RPL.EXEC.REPORT): every recorded
//! change is run again by its own handler and compared bit by bit, and nothing that could not be
//! compared is called a match.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{host_time, ProjectRef};
use fid_journal::append::{AppendRequest, Journal};
use fid_journal::{AiAssistance, CommandDraft, DraftBody, EntryDraft, Field, HeaderBody, Manifests, PrincipalDraft};
use fid_replay::run::{ReplayEntry, Span, SpanSource, StoreSpanSource};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::{ErrorCode, Outcome};
use fid_types::{PrincipalKind, SideEffect};
use std::path::Path;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn nums(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().map(|x| CValue::Num(*x)).collect())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

fn made(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> String {
    let e = send(t, command, obj(params));
    assert_eq!(e.outcome, Outcome::Committed, "{command}: {e:?}");
    text_at(&e.result.unwrap(), &["element"]).unwrap_or_default()
}

fn points(t: &mut Track, name: &str, points: &[[f64; 3]]) -> String {
    let rows = CValue::Arr(points.iter().map(|p| nums(p)).collect());
    made(t, "geo.create_point_set@1", &[("name", s(name)), ("points", rows)])
}

/// Points near a circle of radius 0.01 m about (x, 0, 0), not exactly on it.
fn ring(x: f64) -> Vec<[f64; 3]> {
    (0..24)
        .map(|i| {
            let a = f64::from(i) * 0.26;
            let r = 0.01 + 1e-6 * f64::from(i % 5);
            [x + r * a.cos(), r * a.sin(), 1e-7 * f64::from(i % 3)]
        })
        .collect()
}

/// Points near the line through the origin along (1, 1, 0).
fn edge() -> Vec<[f64; 3]> {
    (0..20).map(f64::from).map(|i| [0.001 * i, 0.001 * i + 1e-7 * (i % 3.0), 1e-7 * (i % 2.0)]).collect()
}

fn ball() -> Vec<[f64; 3]> {
    (0..40)
        .map(|i| {
            let (a, z) = (f64::from(i) * 0.7, f64::from(i) / 20.0 - 0.975);
            let r = 0.02 + 1e-6 * f64::from(i % 7);
            let h = (1.0 - z * z).sqrt();
            [r * h * a.cos(), r * h * a.sin(), r * z]
        })
        .collect()
}

fn replay(t: &mut Track, params: &[(&str, CValue)]) -> CValue {
    let e = send(t, "journal.replay_exact@1", obj(params));
    assert_eq!(e.outcome, Outcome::Computed, "{e:?}");
    let report = e.result.unwrap();
    let def = fid_journal::replay::command_defs().unwrap().remove(0);
    assert!(conforms(&def.result_schema, &report), "{report:?}");
    report
}

/// The entry headers as the open project lists them.
fn journal_headers_of(t: &mut Track) -> Vec<CValue> {
    let e = send(t, "journal.list_entries@1", obj(&[]));
    list(&e.result.unwrap(), "headers").to_vec()
}

fn at(v: &CValue, path: &[&str]) -> String {
    text_at(v, path).unwrap_or_else(|| panic!("no {path:?} in {v:?}"))
}

fn list<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    match v {
        CValue::Obj(o) => match &o[key] {
            CValue::Arr(a) => a,
            other => panic!("{key}: {other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// (command, outcome) of every entry.
fn outcomes(report: &CValue) -> Vec<(String, String)> {
    list(report, "entries").iter().map(|e| (at(e, &["command"]), at(e, &["outcome"]))).collect()
}

/// A project with every kind of change that a replay supports.
fn work(t: &mut Track) {
    let ring1 = points(t, "ring 1", &ring(0.0));
    let ring2 = points(t, "ring 2", &ring(0.1));
    let edge = points(t, "edge", &edge());
    let ball = points(t, "ball", &ball());
    let plane = [("plane_normal", nums(&[0.0, 0.0, 1.0])), ("plane_point", nums(&[0.0, 0.0, 0.0]))];
    for (kind, element, flat) in [
        ("point", &ball, false),
        ("line2", &edge, true),
        ("line3", &edge, false),
        ("plane", &ring1, false),
        ("circle2", &ring1, true),
        ("circle3", &ring2, false),
        ("sphere", &ball, false),
    ] {
        let mut params = vec![("element", s(element)), ("name", s(kind))];
        if flat {
            params.extend(plane.clone());
        }
        made(t, &format!("fit.ls_{kind}@1"), &params);
    }
    let a = made(t, "fit.ls_circle3@1", &[("element", s(&ring1)), ("name", s("a"))]);
    let b = made(t, "fit.ls_circle3@1", &[("element", s(&ring2)), ("name", s("b"))]);
    assert_eq!(send(t, "project.create_group@1", obj(&[("name", s("g"))])).outcome, Outcome::Committed);
    assert_eq!(
        send(t, "project.rename_element@1", obj(&[("id", s(&a)), ("name", s("hole a"))])).outcome,
        Outcome::Committed
    );
    let both = CValue::Arr(vec![s(&a), s(&b)]);
    made(t, "construct.midpoint_elements@1", &[("inputs", both), ("name", s("m"))]);
    for (command, key) in [("project.create_part@1", "label"), ("geo.create_layer@1", "name")] {
        let e = send(t, command, obj(&[(key, s("x"))]));
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    }
}

/// AC-5 of KRN.LSQ.LIN and its like: committed fits replay to the same bits, from a closed project
/// that was opened again, and nothing is written.
#[test]
fn committed_fits_replay_identically() {
    let base = temp_dir("replay-fits");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    work(&mut t);
    drop(t);

    let before = journal_headers(&dir);
    let mut t = open(&base, OpenMode::Read);
    let report = replay(&mut t, &[]);
    let outcomes = outcomes(&report);
    assert_eq!(outcomes.len(), before.len());
    for (item, (command, outcome)) in list(&report, "entries").iter().zip(&outcomes) {
        assert_eq!(outcome, "IDENTICAL", "{command}: {item:?}");
    }
    for kind in ["point", "line2", "line3", "plane", "circle2", "circle3", "sphere"] {
        assert!(outcomes.iter().any(|(c, _)| *c == format!("fit.ls_{kind}@1")), "{kind}");
    }
    assert_eq!(at(&report, &["aggregate"]), "IDENTICAL");
    for fact in ["signature", "trusted_head"] {
        assert_eq!(at(&report, &[fact]), "not_checked");
    }
    assert_eq!(at(&report, &["head"]), at(before.last().unwrap(), &["hash"]));
    // An unreleased kernel is never called attested, and the taken IDs are shown.
    assert!(format!("{:?}", report).contains("\"attested\": Bool(false)"));
    assert!(list(&report, "entries").iter().any(|e| at(e, &["ids_from_events"]) == "1"));

    // Twice the same, and a part of it.
    assert_eq!(replay(&mut t, &[]), report);
    let part = replay(&mut t, &[("from_seq", s("4")), ("to_seq", s("6"))]);
    assert_eq!(list(&part, "entries").len(), 3);
    assert_eq!(at(&part, &["aggregate"]), "IDENTICAL");
    drop(t);
    assert_eq!(journal_headers(&dir), before);
}

/// Undo moves the head; what follows is replayed from the state it really started from. There is no
/// command to run again in the undo itself, so it is listed as skipped.
#[test]
fn a_replay_follows_undo() {
    let base = temp_dir("replay-undo");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let ring = points(&mut t, "ring", &ring(0.0));
    made(&mut t, "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("gone"))]);
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    made(&mut t, "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("kept"))]);
    let report = replay(&mut t, &[]);
    assert!(outcomes(&report).iter().all(|(_, o)| o == "IDENTICAL"), "{report:?}");
    assert_eq!((outcomes(&report).len(), at(&report, &["aggregate"]).as_str()), (3, "IDENTICAL"));
    let [undo] = list(&report, "skipped") else { panic!("{report:?}") };
    assert_eq!((at(undo, &["seq"]).as_str(), at(undo, &["kind"]).as_str()), ("3", "head_move"));
}

/// A container says who made it. What an agent, a script and a person recorded is run again for each
/// of them, whoever asks for the replay.
#[test]
fn a_replay_acts_for_whoever_recorded_the_change() {
    let base = temp_dir("replay-who");
    let dir = new_project(&base);
    let part = |t: &mut Track| {
        let e = send(t, "project.create_part@1", obj(&[("label", s("P"))]));
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    };
    part(&mut open(&base, OpenMode::Write));
    let mut person = host(confirming_host(), PortKind::Cli, roots("work", "export", &base));
    person.confirm_human().unwrap();
    person.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    part(&mut tracker(person.into_transport()));
    let agent = |mode| {
        let composition = fid_compose::Composition::workspace().unwrap();
        let roots = roots("work", "export", &base);
        let mut h = fid_compose::InProcessHost::with_agent(plain_host(), "claude", roots, composition).unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
        tracker(h.into_transport())
    };
    part(&mut agent(OpenMode::Write));
    let kinds: Vec<String> = journal_headers(&dir).iter().map(|h| at(h, &["principal", "kind"])).collect();
    assert!(["script", "human", "agent"].iter().all(|k| kinds.iter().any(|x| x == k)), "{kinds:?}");

    for mut t in [open(&base, OpenMode::Read), agent(OpenMode::Read)] {
        for (branch, entries) in [("main", 2), ("agent/claude/1", 1)] {
            let report = replay(&mut t, &[("branch", s(branch))]);
            assert_eq!(outcomes(&report).len(), entries, "{report:?}");
            assert_eq!(at(&report, &["aggregate"]), "IDENTICAL", "{branch}: {report:?}");
        }
    }
}

/// An entry of an agent from before D-072 names the account and not the agent, also in its event. It replays
/// as it was written, and one that names an agent only in the event is found.
#[test]
fn an_older_entry_of_an_agent_replays_as_the_account() {
    let base = temp_dir("replay-older");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    assert_eq!(send(&mut t, "project.create_part@1", obj(&[("label", s("P"))])).outcome, Outcome::Committed);
    drop(t);
    let like = entries(&dir, 1).pop().unwrap();
    let made = {
        let CValue::Arr(events) = &like.payload.as_ref().unwrap().values[&Field::Events] else { panic!() };
        let CValue::Obj(event) = &events[0] else { panic!() };
        text_at(&event["body"], &["id"]).unwrap()
    };
    let account = text_at(&obj(&[("id", like.payload.as_ref().unwrap().values[&Field::Identity].clone())]), &["id"]);
    let account = account.unwrap();
    let old = || PrincipalDraft { kind: PrincipalKind::Agent, identity: s(&account), on_behalf_of: None };
    let agent = format!(r#"{{"id":"{account}","kind":"agent"}}"#);
    let script = format!(r#"{{"id":"{account}","kind":"script"}}"#);
    forge_as(&dir, &like, old(), |events| {
        edit(events, &made, "0190a3b2-0000-7000-8000-000000000001");
        edit(events, &script, &agent);
    });
    forge_as(&dir, &like, old(), |events| {
        edit(events, &made, "0190a3b2-0000-7000-8000-000000000002");
        edit(events, &script, r#"{"id":"claude","kind":"agent"}"#);
    });
    let report = replay(&mut open(&base, OpenMode::Read), &[]);
    // The copies carry the outputs of the first part, whose ID is not theirs, so only their events are looked at.
    let differ = |e: &CValue| {
        let CValue::Obj(e) = e else { panic!() };
        assert_eq!(e["events_compared"], CValue::Bool(true), "{e:?}");
        e["events_differ"] == CValue::Bool(true)
    };
    let differ: Vec<bool> = list(&report, "entries").iter().map(differ).collect();
    assert_eq!(differ, [false, false, true], "{report:?}");
}

/// A conversion names its output in the event only, and the next one reads that event. The result
/// does not depend on where the replay begins.
#[test]
fn conversions_replay_from_any_entry() {
    let base = temp_dir("replay-chunks");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let ring = points(&mut t, "ring", &ring(0.0));
    let sizes = |to: &str| vec![("to", s(to))];
    let chunked = {
        let mut p = sizes("chunked");
        p.extend([("element", s(&ring)), ("max_chunk_points", CValue::Num(8.0))]);
        made(&mut t, "geo.convert_chunks@1", &p)
    };
    let mut p = sizes("memory");
    p.push(("element", s(&chunked)));
    made(&mut t, "geo.convert_chunks@1", &p);
    for from in ["1", "2", "3"] {
        let report = replay(&mut t, &[("from_seq", s(from))]);
        assert_eq!(at(&report, &["aggregate"]), "IDENTICAL", "from {from}: {report:?}");
        assert!(list(&report, "skipped").is_empty());
    }
}

fn entries(dir: &Path, to: u64) -> Vec<ReplayEntry> {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    StoreSpanSource::from_store(&store).entries(&Span::new("main", 1, to).unwrap()).unwrap()
}

/// Appends a copy of `like` to the journal, past the bus, after `change` has had its events.
fn forge(dir: &Path, like: &ReplayEntry, change: impl FnOnce(&mut CValue)) {
    let script = PrincipalDraft { kind: PrincipalKind::Script, identity: s("test"), on_behalf_of: None };
    forge_as(dir, like, script, change);
}

fn forge_as(dir: &Path, like: &ReplayEntry, principal: PrincipalDraft, change: impl FnOnce(&mut CValue)) {
    let HeaderBody::Command(c) = &like.header.body else { panic!() };
    let payload = like.payload.as_ref().unwrap();
    let mut events = payload.values[&Field::Events].clone();
    change(&mut events);
    let CValue::Arr(events) = events else { panic!() };
    let (location, lock) = ProjectLocation::open(dir, OpenMode::Write).unwrap();
    let journal = Journal::open(location, lock.unwrap(), "record").unwrap();
    let logical_parent = journal.tail().unwrap().map(|t| t.hash);
    let body = DraftBody::Command(CommandDraft {
        id: c.id.clone(),
        major: c.major,
        class: SideEffect::W2,
        determinism: c.determinism,
        seed: c.seed,
        args: payload.values[&Field::Args].clone(),
        events,
        inputs: vec![],
        consumed_r1: vec![],
        outputs: c.outputs.clone(),
        algorithms: vec![],
        event_sources: vec![],
    });
    let draft = EntryDraft {
        stream: "record".into(),
        branch: "main".into(),
        logical_parent,
        time: host_time(),
        principal,
        ai_assistance: AiAssistance::None,
        manifests: Manifests { ..like.header.manifests },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        body,
    };
    journal.append(AppendRequest::new(draft)).unwrap();
}

fn edit(events: &mut CValue, from: &str, to: &str) {
    let text = String::from_utf8(fid_canon::to_canonical_bytes(events).unwrap()).unwrap();
    assert!(text.contains(from), "{from} is not in {text}");
    *events = fid_canon::parse(text.replace(from, to).as_bytes()).unwrap();
}

/// A recorded result that the kernel does not give is found, and the entries around it keep their
/// outcomes. The recorded value is in good form with a digest that fits it, so only the replay can
/// tell.
#[test]
fn a_changed_result_is_divergent() {
    let base = temp_dir("replay-forged");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let ring = points(&mut t, "ring", &ring(0.0));
    let fit = made(&mut t, "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("c"))]);
    drop(t);

    let like = entries(&dir, 2).pop().unwrap();
    let other = "0190a3b2-0000-7000-8000-000000000001";
    // First an honest copy: only the ID differs, which a replay takes from the event.
    forge(&dir, &like, |events| edit(events, &fit, other));
    // Then one whose radius is 1 unit in the last place larger.
    forge(&dir, &like, |events| {
        edit(events, &fit, "0190a3b2-0000-7000-8000-000000000002");
        let CValue::Arr(items) = events else { panic!() };
        let CValue::Obj(event) = &mut items[0] else { panic!() };
        let Some(CValue::Obj(body)) = event.get_mut("body") else { panic!() };
        let Some(CValue::Obj(value)) = body.get_mut("value") else { panic!("{body:?}") };
        let Some(CValue::Obj(feature)) = value.get_mut("feature") else { panic!("{value:?}") };
        let Some(CValue::Num(radius)) = feature.get_mut("r") else { panic!("{feature:?}") };
        *radius = f64::from_bits(radius.to_bits() + 1);
        let digest = fid_canon::digest(&CValue::Obj(value.clone())).unwrap().to_string();
        body.insert("digest".into(), s(&digest));
    });

    let mut t = open(&base, OpenMode::Write);
    made(&mut t, "fit.ls_plane@1", &[("element", s(&ring)), ("name", s("after"))]);
    let report = replay(&mut t, &[]);
    let got: Vec<String> = outcomes(&report).into_iter().map(|(_, o)| o).collect();
    // The copies carry the outputs of the first fit, whose ID is not theirs.
    assert_eq!((got[0].as_str(), got[1].as_str(), got[4].as_str()), ("IDENTICAL", "IDENTICAL", "IDENTICAL"));
    assert_eq!(got[3], "DIVERGENT", "{report:?}");
    assert_eq!(at(&report, &["aggregate"]), "DIVERGENT");
    let differs = |i: usize| format!("{:?}", list(&report, "entries")[i]).contains("\"events_differ\": Bool(true)");
    assert!(!differs(2) && differs(3), "{report:?}");
}

/// A change of a kind that is not replayed yet, a branch that does not exist and a span with nothing
/// in it are never a match.
#[test]
fn what_cannot_be_compared_is_not_a_match() {
    let base = temp_dir("replay-other");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let ring = points(&mut t, "ring", &ring(0.0));
    let head = at(journal_headers_of(&mut t).last().unwrap(), &["hash"]);
    let e = send(&mut t, "journal.create_branch@1", obj(&[("name", s("trial")), ("from", s(&head))]));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    made(&mut t, "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("c"))]);
    let report = replay(&mut t, &[]);
    assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{report:?}");
    let item = &list(&report, "entries")[1];
    assert!(at(item, &["reason"]).contains("not replayed yet"), "{item:?}");
    assert!(format!("{item:?}").contains("\"events_compared\": Bool(false)"));
    assert_eq!(at(list(&report, "entries").last().unwrap(), &["outcome"]), "IDENTICAL");

    for (params, code) in [
        (vec![("branch", s("nowhere"))], ErrorCode::NotFound),
        // It exists and has no entry.
        (vec![("branch", s("trial"))], ErrorCode::ValidationError),
        (vec![("from_seq", s("2")), ("to_seq", s("1"))], ErrorCode::ValidationError),
        (vec![("to_seq", s("99"))], ErrorCode::ValidationError),
        (vec![("to_seq", s("99999999999999999999"))], ErrorCode::ValidationError),
        (vec![("kernel", s("sha256:00"))], ErrorCode::ValidationError),
    ] {
        let e = send(&mut t, "journal.replay_exact@1", obj(&params));
        assert_eq!((&e.outcome, &e.error.as_ref().unwrap().code), (&Outcome::Failed, &code), "{params:?}: {e:?}");
    }
    drop(t);
    assert!(journal_headers(&dir).len() >= 2);
}
