//! `journal.replay_exact@1` on a real project (spec node CORE.RPL.EXEC.REPORT): every recorded
//! change is run again by its own handler and compared bit by bit, and nothing that could not be
//! compared is called a match.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{host_time, Composition, InProcessHost, ProjectRef};
use fid_journal::append::{AppendRequest, Journal};
use fid_journal::{CommandDraft, DraftBody, EntryDraft, Field, HeaderBody, Manifests, PrincipalDraft, ReplayRecord};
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

/// The report of the damaged project in `base` by the process that checks a journal from outside. A session that
/// reads it says the same or, if it needs what is damaged to open it, that it is damaged (D-134).
fn replay_damaged(base: &Path, params: &[(&str, CValue)]) -> CValue {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base)).reading_damaged();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Read).unwrap();
    let said = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(params));
    let report = worker(&base.join("p"), &base.join(format!("fid-replay-{}", params.len())), params).unwrap();
    let def = fid_journal::replay::command_defs().unwrap().remove(0);
    assert!(conforms(&def.result_schema, &report), "{report:?}");
    match said.error {
        Some(e) => assert!(e.message.contains("the project is damaged"), "{e:?}"),
        None => assert_eq!(at(&said.result.unwrap(), &["aggregate"]), at(&report, &["aggregate"])),
    }
    report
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
    // An unreleased kernel is never called attested.
    assert!(format!("{:?}", report).contains("\"attested\": Bool(false)"));

    // Twice the same, and a part of it.
    assert_eq!(replay(&mut t, &[]), report);
    let part = replay(&mut t, &[("from_seq", s("4")), ("to_seq", s("6"))]);
    assert_eq!(list(&part, "entries").len(), 3);
    assert_eq!(at(&part, &["aggregate"]), "IDENTICAL");
    drop(t);
    assert_eq!(journal_headers(&dir), before);
}

/// Undo moves the head; what follows is replayed from the state it really started from. The undo
/// is planned again as well.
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
    assert_eq!((outcomes(&report).len(), at(&report, &["aggregate"]).as_str()), (4, "IDENTICAL"));
    assert_eq!(outcomes(&report)[2].0, "journal.undo@1");
    assert!(list(&report, "skipped").is_empty());
    let [header] = list(&report, "no_change") else { panic!("{report:?}") };
    assert_eq!(at(header, &["kind"]), "session_header");
    // Back to a fork, and on to the newer of its two states.
    for command in ["journal.undo@1", "journal.redo@1"] {
        assert_eq!(send(&mut t, command, obj(&[])).outcome, Outcome::Committed);
    }
    let last = outcomes(&replay(&mut t, &[])).split_off(4);
    assert_eq!(last, ["undo", "redo"].map(|c| (format!("journal.{c}@1"), "IDENTICAL".to_string())));
}

/// A container says who made it. What a script and a person recorded is run again for each of
/// them, whoever asks for the replay.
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
    let kinds: Vec<String> = journal_headers(&dir).iter().map(|h| at(h, &["principal", "kind"])).collect();
    assert!(["script", "human"].iter().all(|k| kinds.iter().any(|x| x == k)), "{kinds:?}");

    let report = replay(&mut open(&base, OpenMode::Read), &[]);
    assert_eq!(outcomes(&report).len(), 2, "{report:?}");
    assert_eq!(at(&report, &["aggregate"]), "IDENTICAL", "{report:?}");
}

/// An entry of an agent from before D-072 names the account and not the agent, also in its event. It replays
/// as it was written, and one that names an agent only in the event is found.
#[test]
fn an_older_entry_of_an_agent_replays_as_the_account() {
    let base = temp_dir("replay-older");
    let dir = new_project(&base);
    let branch = "agent/claude/1";
    let roots = roots("work", "export", &base);
    let mut agent =
        InProcessHost::with_agent(plain_host(), "Claude", roots, Composition::workspace().unwrap()).unwrap();
    agent.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(agent.into_transport());
    // The first one makes the branch.
    for label in ["P", "Q"] {
        assert_eq!(send(&mut t, "project.create_part@1", obj(&[("label", s(label))])).outcome, Outcome::Committed);
    }
    drop(t);
    let store = Store::open(&dir, OpenMode::Read).unwrap();
    let span = Span { branch: branch.to_string(), from_seq: 1, to_seq: journal_all(&dir) };
    let mut like = StoreSpanSource::from_store(&store).entries(&span).unwrap().pop().unwrap();
    // Each copy follows the last entry.
    like.header.logical_parent = None;
    drop(store);
    let values = &like.payload.as_ref().unwrap().values;
    let made = {
        let CValue::Arr(events) = &values[&Field::Events] else { panic!() };
        let CValue::Obj(event) = &events[0] else { panic!() };
        text_at(&event["body"], &["id"]).unwrap()
    };
    let account = text_at(&values[&Field::OnBehalfOf], &["id"]).unwrap();
    let old = || PrincipalDraft { kind: PrincipalKind::Agent, identity: s(&account), on_behalf_of: None };
    let CValue::Str(name) = &values[&Field::Identity] else { panic!() };
    let (new, older) = (format!(r#""id":"{name}""#), format!(r#""id":"{account}""#));
    let registry = like.header.manifests.registry;
    // Of an element with an ID of its own, which the entry has drawn as well.
    let forge = |n: u8, change: &dyn Fn(&mut CValue)| {
        let id = format!("0190a3b2-0000-7000-8000-0000000000{n:02x}");
        let observed = |kind: &str, value: &[(&str, CValue)]| obj(&[("kind", s(kind)), ("value", obj(value))]);
        let drawn = vec![
            observed("clock", &[("kind", s("now_ms")), ("value", s(&0x0190_a3b2_0000_u64.to_string()))]),
            observed(
                "random_bits",
                &[("kind", s("random_bits")), ("value", s(&format!("{n:#x}"))), ("width", s("74"))],
            ),
        ];
        let mut record = values[&Field::Replay].clone();
        let CValue::Obj(fields) = &mut record else { panic!() };
        assert!(matches!(&fields["observations"], CValue::Arr(all) if all.len() == drawn.len()), "{fields:?}");
        fields.insert("observations".to_string(), CValue::Arr(drawn));
        append_as(&dir, branch, &like, Some(&record), old(), registry, |events| {
            edit(events, &made, &id);
            change(events);
        });
    };
    forge(1, &|events| edit(events, &new, &older));
    forge(2, &|_| {});
    let report = replay(&mut open(&base, OpenMode::Read), &[("branch", s(branch))]);
    // The copies carry the outputs of the second part, whose ID is not theirs, so only their events are looked at.
    let differ = |e: &CValue| {
        let CValue::Obj(e) = e else { panic!() };
        assert_eq!(e["events_compared"], CValue::Bool(true), "{e:?}");
        e["events_differ"] == CValue::Bool(true)
    };
    let differ: Vec<bool> = list(&report, "entries").iter().map(differ).collect();
    assert_eq!(differ, [false, false, false, true], "{report:?}");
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
    append(dir, "main", like, like.payload.as_ref().unwrap().values.get(&Field::Replay), change);
}

fn append(dir: &Path, branch: &str, like: &ReplayEntry, record: Option<&CValue>, change: impl FnOnce(&mut CValue)) {
    let registry = like.header.manifests.registry;
    append_as(dir, branch, like, record, by(PrincipalKind::Script, like), registry, change);
}

/// The identity of `like`, as a principal of `kind`.
fn by(kind: PrincipalKind, like: &ReplayEntry) -> PrincipalDraft {
    let identity = like.payload.as_ref().unwrap().values[&Field::Identity].clone();
    PrincipalDraft { kind, identity, on_behalf_of: None }
}

fn append_as(
    dir: &Path,
    branch: &str,
    like: &ReplayEntry,
    record: Option<&CValue>,
    principal: PrincipalDraft,
    registry: fid_canon::Digest,
    change: impl FnOnce(&mut CValue),
) {
    let HeaderBody::Command(c) = &like.header.body else { panic!() };
    let payload = like.payload.as_ref().unwrap();
    let mut events = payload.values[&Field::Events].clone();
    change(&mut events);
    let CValue::Arr(events) = events else { panic!() };
    let (location, lock) = ProjectLocation::open(dir, OpenMode::Write).unwrap();
    let journal = Journal::open(location, lock.unwrap(), "record").unwrap();
    // Without the confirmation of a person that came before it, the entry follows the last one here.
    let known = |parent: &fid_canon::Digest| all_headers(dir).iter().any(|h| at(h, &["hash"]) == parent.to_string());
    let tail = journal.tail().unwrap().map(|t| t.hash);
    let logical_parent = like.header.logical_parent.filter(known).or(tail);
    let body = DraftBody::Command(CommandDraft {
        id: c.id.clone(),
        major: c.major,
        class: SideEffect::W2,
        determinism: c.determinism,
        seed: c.seed,
        args: payload.values[&Field::Args].clone(),
        events,
        inputs: c.inputs.clone(),
        consumed_r1: vec![],
        outputs: c.outputs.clone(),
        algorithms: c.algorithms.clone(),
        event_sources: vec![],
        replay: record.map(|r| Box::new(ReplayRecord::from_value(r).unwrap())),
    });
    let draft = EntryDraft {
        stream: "record".into(),
        branch: branch.into(),
        logical_parent,
        time: host_time(),
        principal,
        ai_assistance: like.header.ai_assistance,
        manifests: Manifests { registry, ..like.header.manifests },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body,
    };
    let mut req = AppendRequest::new(draft);
    // Some commands put a commitment of their entry in an event.
    req.salts = Some(payload.recorded_salts());
    journal.append(req).unwrap();
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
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
    let ring = points(&mut open(&base, OpenMode::Write), "ring", &ring(0.0));
    let copies = ["same", "radius", "id"].map(|name| {
        std::fs::create_dir(base.join(name)).unwrap();
        let copy = base.join(name).join("p");
        copy_dir(&dir, &copy);
        copy
    });
    let fit = made(&mut open(&base, OpenMode::Write), "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("c"))]);
    let last = journal_headers(&dir).len() as u64 + 2;
    let like = entries(&dir, last).pop().unwrap();
    // An honest copy, one whose radius is 1 unit in the last place larger, and one with another ID than
    // its recorded draws give.
    forge(&copies[0], &like, |_| {});
    forge(&copies[1], &like, |events| {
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
    forge(&copies[2], &like, |events| edit(events, &fit, "0190a3b2-0000-7000-8000-000000000001"));
    for (name, outcome) in [("same", "IDENTICAL"), ("radius", "DIVERGENT"), ("id", "DIVERGENT")] {
        let mut t = open(&base.join(name), OpenMode::Write);
        made(&mut t, "fit.ls_plane@1", &[("element", s(&ring)), ("name", s("after"))]);
        let report = replay(&mut t, &[]);
        let got: Vec<String> = outcomes(&report).into_iter().map(|(_, o)| o).collect();
        assert_eq!(got, ["IDENTICAL", outcome, "IDENTICAL"], "{name}: {report:?}");
        assert_eq!(at(&report, &["aggregate"]), outcome);
        let item = format!("{:?}", list(&report, "entries")[1]);
        assert!(item.contains(&format!("\"events_differ\": Bool({})", outcome == "DIVERGENT")), "{item}");
    }
}

/// An entry of a program that recorded no inputs, a branch that does not exist and a span with nothing
/// in it are never a match.
#[test]
fn what_cannot_be_compared_is_not_a_match() {
    let base = temp_dir("replay-other");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let ring = points(&mut t, "ring", &ring(0.0));
    let older = base.join("older");
    std::fs::create_dir(&older).unwrap();
    copy_dir(&dir, &older.join("p"));
    made(&mut t, "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("c"))]);
    append(&older.join("p"), "main", &entries(&dir, 3).pop().unwrap(), None, |_| {});
    let mut o = open(&older, OpenMode::Write);
    made(&mut o, "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("d"))]);
    let report = replay(&mut o, &[]);
    assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{report:?}");
    let got: Vec<String> = outcomes(&report).into_iter().map(|(_, o)| o).collect();
    assert_eq!(got, ["IDENTICAL", "NOT_REPLAYABLE", "IDENTICAL"], "{report:?}");
    let item = &list(&report, "entries")[1];
    assert!(at(item, &["reason"]).contains("did not keep its inputs"), "{item:?}");
    assert!(format!("{item:?}").contains("\"events_compared\": Bool(false)"));

    let head = at(journal_headers_of(&mut t).last().unwrap(), &["hash"]);
    let e = send(&mut t, "journal.create_branch@1", obj(&[("name", s("trial")), ("from", s(&head))]));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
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

/// An entry of another branch between those of `main` is never passed over in silence. Whoever asks for
/// the project gets no match; whoever asks for `main` gets one for `main`, and the entry is listed.
#[test]
fn an_entry_of_another_branch_is_named() {
    let base = temp_dir("replay-elsewhere");
    let dir = new_project(&base);
    let ring = points(&mut open(&base, OpenMode::Write), "ring", &ring(0.0));
    let copy = base.join("other");
    std::fs::create_dir(&copy).unwrap();
    copy_dir(&dir, &copy.join("p"));
    made(&mut open(&base, OpenMode::Write), "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("c"))]);
    let like = entries(&dir, 4).pop().unwrap();
    append(&copy.join("p"), "other", &like, like.payload.as_ref().unwrap().values.get(&Field::Replay), |_| {});
    made(&mut open(&copy, OpenMode::Write), "fit.ls_plane@1", &[("element", s(&ring)), ("name", s("after"))]);

    let mut t = open(&copy, OpenMode::Read);
    for (params, aggregate) in [(vec![], "NOT_REPLAYABLE"), (vec![("branch", s("main"))], "IDENTICAL")] {
        let report = replay(&mut t, &params);
        assert_eq!(at(&report, &["aggregate"]), aggregate, "{report:?}");
        let [other] = list(&report, "other_branches") else { panic!("{report:?}") };
        assert_eq!((at(other, &["branch"]).as_str(), at(other, &["kind"]).as_str()), ("other", "command"));
        assert_eq!(at(&report, &["counts", "identical"]), "2");
        assert_eq!(at(&report, &["counts", "other_branches"]), "1");
    }
    let report = replay(&mut t, &[("branch", s("other"))]);
    assert_eq!(outcomes(&report)[0].1, "NOT_REPLAYABLE");
    assert!(at(&list(&report, "entries")[0], &["reason"]).contains("main and those of agents only"), "{report:?}");
}

/// More chunks than one entry can name: the entry names groups of them, and the replay has to bring
/// each chunk to its scratch project for the command that reads them.
#[test]
fn a_cloud_of_more_chunks_than_an_entry_names_replays() {
    let base = temp_dir("replay-groups");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let count = fid_journal::append::MAX_BLOBS + 5;
    let cloud: Vec<[f64; 3]> = (0..count).map(|i| [i as f64 * 1e-5, 0.0, 1e-6 * (i % 7) as f64]).collect();
    let cloud = points(&mut t, "cloud", &cloud);
    let to = |to: &str, element: &str| vec![("to", s(to)), ("element", s(element))];
    let mut p = to("chunked", &cloud);
    p.push(("max_chunk_points", CValue::Num(1.0)));
    let chunked = made(&mut t, "geo.convert_chunks@1", &p);
    made(&mut t, "geo.convert_chunks@1", &to("memory", &chunked));
    let report = replay(&mut t, &[]);
    assert_eq!(at(&report, &["aggregate"]), "IDENTICAL", "{report:?}");
}

/// D-107, 5: a replay runs a command as the kind of principal that its entry names. Until D-072 a script could not
/// have made this entry, and the replay called it a difference. Now a script may do what a person may, so it is
/// a match, whatever the rules were when it was made. No command that a replay runs is left that a script may
/// not call ([`an_entry_that_its_principal_cannot_have_made_is_found`] has those it does not run). What it
/// cannot judge is an entry of a principal that it cannot stand for.
#[test]
fn an_entry_is_replayed_as_the_principal_that_it_names() {
    let base = temp_dir("replay-rights");
    let dir = new_project(&base);
    points(&mut open(&base, OpenMode::Write), "ring", &ring(0.0));
    let copies = ["same", "script", "older", "matrix", "service"].map(|name| {
        std::fs::create_dir(base.join(name)).unwrap();
        let copy = base.join(name).join("p");
        copy_dir(&dir, &copy);
        copy
    });
    let mut person = host(confirming_host(), PortKind::Cli, roots("work", "export", &base));
    person.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    person.confirm_human().unwrap();
    let mut t = tracker(person.into_transport());
    let params = [("branch", s("main")), ("agent_session", s("a1")), ("allow", CValue::Bool(true))];
    let e = send(&mut t, "journal.set_branch_coediting@1", obj(&params));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    drop(t);
    let last = journal_all(&dir);
    let like = entries(&dir, last).pop().unwrap();
    let record = like.payload.as_ref().unwrap().values.get(&Field::Replay);
    let (now, other) = (like.header.manifests.registry, fid_canon::Digest([9; 32]));
    append_as(&copies[0], "main", &like, record, by(PrincipalKind::Human, &like), now, |_| {});
    append_as(&copies[1], "main", &like, record, by(PrincipalKind::Script, &like), now, |_| {});
    append_as(&copies[2], "main", &like, record, by(PrincipalKind::Script, &like), other, |_| {});
    let mut matrix = record.cloned().unwrap();
    let CValue::Obj(fields) = &mut matrix else { panic!() };
    let Some(CValue::Obj(context)) = fields.get_mut("context") else { panic!() };
    assert!(context.insert("policy".to_string(), s("other")).is_some());
    append_as(&copies[3], "main", &like, Some(&matrix), by(PrincipalKind::Script, &like), now, |_| {});
    append_as(&copies[4], "main", &like, record, by(PrincipalKind::Service, &like), now, |_| {});
    let same = ["same", "script", "older", "matrix"].map(|name| (name, "IDENTICAL"));
    let cases = same.into_iter().chain([("service", "NOT_REPLAYABLE")]);
    for (name, outcome) in cases {
        let report = replay(&mut open(&base.join(name), OpenMode::Read), &[]);
        let item = list(&report, "entries").last().unwrap();
        assert_eq!(at(item, &["outcome"]), outcome, "{name}: {report:?}");
        assert_eq!(at(&report, &["aggregate"]), outcome);
        if outcome != "IDENTICAL" {
            assert!(at(item, &["reason"]).contains("a change of a service principal is not replayed"), "{item:?}");
        }
    }
}

/// D-107, 5, after D-072: what stays closed to a script is motion, signatures and the two commands of the person or
/// the administrator of the computer. An entry that says a script made one of them is a difference under the rules
/// that it names. Of a person it is only not run again.
#[test]
fn an_entry_that_its_principal_cannot_have_made_is_found() {
    let base = temp_dir("replay-closed");
    let dir = new_project(&base);
    points(&mut open(&base, OpenMode::Write), "ring", &ring(0.0));
    let last = journal_all(&dir);
    let like = entries(&dir, last).pop().unwrap();
    let (now, other) = (like.header.manifests.registry, fid_canon::Digest([9; 32]));
    let cases = [
        ("script", "settings.set_admin_value", PrincipalKind::Script, now, "DIVERGENT", "cannot have made the entry"),
        (
            "consent",
            "settings.set_telemetry_consent",
            PrincipalKind::Script,
            now,
            "DIVERGENT",
            "cannot have made the entry",
        ),
        (
            "older",
            "settings.set_admin_value",
            PrincipalKind::Script,
            other,
            "NOT_REPLAYABLE",
            "by the rules of this program",
        ),
        ("person", "settings.set_admin_value", PrincipalKind::Human, now, "NOT_REPLAYABLE", "nobody has checked"),
    ];
    for (name, command, kind, registry, outcome, why) in cases {
        std::fs::create_dir(base.join(name)).unwrap();
        let copy = base.join(name).join("p");
        copy_dir(&dir, &copy);
        let mut like = like.clone();
        let HeaderBody::Command(c) = &mut like.header.body else { panic!() };
        c.id = command.to_string();
        let record = like.payload.as_ref().unwrap().values.get(&Field::Replay);
        // Neither command writes anything into a project.
        append_as(&copy, "main", &like, record, by(kind, &like), registry, |events| *events = CValue::Arr(vec![]));
        let report = replay(&mut open(&base.join(name), OpenMode::Read), &[]);
        let item = list(&report, "entries").last().unwrap();
        assert_eq!(at(item, &["outcome"]), outcome, "{name}: {report:?}");
        assert!(format!("{item:?}").contains(why), "{name}: {item:?}");
    }
}

/// Older versions kept no inputs. Where a command reads nothing but its new IDs, these are taken from the event and all
/// else is calculated again, so such an entry keeps its proof, and a changed one is still found.
#[test]
fn an_entry_without_inputs_replays_from_its_event() {
    let base = temp_dir("replay-no-inputs");
    let dir = new_project(&base);
    let empty = base.join("empty");
    std::fs::create_dir(&empty).unwrap();
    copy_dir(&dir, &empty.join("p"));
    let points = points(&mut open(&base, OpenMode::Write), "ring", &ring(0.0));
    let like = entries(&dir, journal_all(&dir)).pop().unwrap();
    let blobs = dir.join("blobs");
    let (now, other) = (like.header.manifests.registry, fid_canon::Digest([9; 32]));
    // A header that says something else, with every number right: another place in the project, or an approval.
    let forged = |name: &str, change: &dyn Fn(&mut ReplayEntry)| {
        let copy = base.join(name).join("p");
        std::fs::create_dir(base.join(name)).unwrap();
        copy_dir(&empty.join("p"), &copy);
        copy_dir(&blobs, &copy.join("blobs"));
        let mut like = like.clone();
        change(&mut like);
        append_as(&copy, "main", &like, None, by(PrincipalKind::Script, &like), other, |_| {});
        let report = replay(&mut open(&base.join(name), OpenMode::Read), &[]);
        let item = list(&report, "entries").last().unwrap();
        assert_eq!(at(item, &["outcome"]), "DIVERGENT", "{name}: {item:?}");
        assert!(at(item, &["reason"]).contains("the entry differs in"), "{name}: {item:?}");
    };
    forged("assistant", &|like| like.header.ai_assistance = fid_journal::AiAssistance::Executed);
    // One that stands behind an entry from before a change drops that change from the project, with no undo.
    {
        std::fs::create_dir(base.join("parent")).unwrap();
        let copy = base.join("parent").join("p");
        copy_dir(&empty.join("p"), &copy);
        let mut t = open(&base.join("parent"), OpenMode::Write);
        let made = send(&mut t, "project.create_group@1", obj(&[("name", s("G"))]));
        let id = text_at(made.result.as_ref().unwrap(), &["group"]).unwrap();
        let first = made.journal_entry_hash.unwrap().to_string();
        send(&mut t, "project.rename_element@1", obj(&[("id", s(&id)), ("name", s("H"))]));
        drop(t);
        copy_dir(&blobs, &copy.join("blobs"));
        let mut like = like.clone();
        like.header.logical_parent = Some(fid_canon::Digest(fid_types::Digest::parse(&first).unwrap().to_bytes()));
        append_as(&copy, "main", &like, None, by(PrincipalKind::Script, &like), other, |_| {});
        let mut t = open(&base.join("parent"), OpenMode::Read);
        let whole = send(&mut t, "journal.replay_exact@1", obj(&[]));
        assert_eq!(whole.outcome, Outcome::Failed);
        assert!(format!("{whole:?}").contains("does not link to prior branch state"), "{whole:?}");
        // Nor alone, where nothing before it is looked at.
        let alone = journal_all(&copy).to_string();
        let report = replay(&mut t, &[("from_seq", s(&alone))]);
        let item = list(&report, "entries").last().unwrap();
        assert_eq!(at(item, &["outcome"]), "DIVERGENT", "{item:?}");
        assert!(at(item, &["reason"]).contains("logical_parent"), "{item:?}");
    }
    let cases = [
        ("older", other, None, "IDENTICAL", ""),
        ("changed", other, Some(("ring", "disc")), "DIVERGENT", "differ"),
        // This program always writes what a command read, so an entry of it without that has lost something.
        ("own", now, None, "NOT_REPLAYABLE", "did not keep its inputs"),
    ];
    for (name, registry, change, outcome, why) in cases {
        let copy = base.join(name).join("p");
        std::fs::create_dir(base.join(name)).unwrap();
        copy_dir(&empty.join("p"), &copy);
        copy_dir(&blobs, &copy.join("blobs"));
        append_as(&copy, "main", &like, None, by(PrincipalKind::Script, &like), registry, |events| {
            if let Some((from, to)) = change {
                edit(events, from, to);
            }
        });
        let report = replay(&mut open(&base.join(name), OpenMode::Read), &[]);
        let item = list(&report, "entries").last().unwrap();
        assert_eq!(at(item, &["outcome"]), outcome, "{name}: {item:?}");
        let CValue::Obj(fields) = item else { panic!() };
        assert_eq!(fields.contains_key("ids_from_events"), name != "own", "{item:?}");
        assert!(format!("{item:?}").contains(why) && format!("{:?}", fields).contains(&at(item, &["command"])));
        assert_eq!(format!("{report:?}").contains("which were taken from the events"), name != "own", "{report:?}");
    }
    assert!(!points.is_empty());
}

/// An entry of another version of the program: a call that this one refuses says nothing about it, and a difference
/// names the version. Under the version of this program both are differences.
#[test]
fn an_entry_of_another_version_is_not_accused() {
    let base = temp_dir("replay-version");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let ring = points(&mut t, "ring", &ring(0.0));
    let e = send(&mut t, "project.rename_element@1", obj(&[("id", s(&ring)), ("name", s("first"))]));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    drop(t);
    let last = journal_all(&dir);
    let mut like = entries(&dir, last).pop().unwrap();
    // Each copy follows the last entry.
    like.header.logical_parent = None;
    let (now, other) = (like.header.manifests.registry, fid_canon::Digest([9; 32]));
    const VERSIONS: &str = "the difference may be one between the versions";
    let cases = [
        ("unknown-now", true, now, "DIVERGENT", "the command fails", false),
        ("unknown-then", true, other, "NOT_REPLAYABLE", "another version of the program recorded the call", false),
        ("event-now", false, now, "DIVERGENT", "", false),
        ("event-then", false, other, "DIVERGENT", VERSIONS, true),
    ];
    for (name, parameter, registry, outcome, why, versions) in cases {
        std::fs::create_dir(base.join(name)).unwrap();
        let copy = base.join(name).join("p");
        copy_dir(&dir, &copy);
        let mut like = like.clone();
        let payload = like.payload.as_mut().unwrap();
        let Some(CValue::Obj(args)) = payload.values.get_mut(&Field::Args) else { panic!() };
        args.insert("name".to_string(), s("second"));
        if parameter {
            args.insert("gone_since".to_string(), CValue::Bool(true));
        }
        let record = payload.values.get(&Field::Replay).cloned();
        append_as(&copy, "main", &like, record.as_ref(), by(PrincipalKind::Script, &like), registry, |events| {
            // It says another name than the call gave.
            edit(events, "first", "third");
        });
        let report = replay(&mut open(&base.join(name), OpenMode::Read), &[]);
        let item = list(&report, "entries").last().unwrap();
        assert_eq!(at(item, &["outcome"]), outcome, "{name}: {item:?}");
        let reason = at(item, &["reason"]);
        assert!(reason.contains(why) && reason.contains(VERSIONS) == versions, "{name}: {reason}");
    }
}

fn journal_all(dir: &Path) -> u64 {
    all_headers(dir).len() as u64
}

/// The same when nothing on `main` follows: asked for the project, the whole journal counts.
#[test]
fn work_that_ends_on_another_branch_is_named() {
    let base = temp_dir("replay-ends-elsewhere");
    let dir = new_project(&base);
    let ring = points(&mut open(&base, OpenMode::Write), "ring", &ring(0.0));
    let copy = base.join("other");
    std::fs::create_dir(&copy).unwrap();
    copy_dir(&dir, &copy.join("p"));
    made(&mut open(&base, OpenMode::Write), "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("c"))]);
    let like = entries(&dir, 4).pop().unwrap();
    append(&copy.join("p"), "other", &like, like.payload.as_ref().unwrap().values.get(&Field::Replay), |_| {});
    let mut t = open(&copy, OpenMode::Read);
    let report = replay(&mut t, &[]);
    assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{report:?}");
    assert_eq!(at(&report, &["counts", "other_branches"]), "1");
    // Who names the branch or an end asks for that part only.
    for params in [vec![("branch", s("main"))], vec![("to_seq", s("2"))]] {
        assert_eq!(at(&replay(&mut t, &params), &["aggregate"]), "IDENTICAL");
    }
}

/// REQ-009: a command that runs again writes the same blobs, so a match also needs those of the project.
/// Each blob that an entry names is lost once and changed once.
#[test]
fn a_blob_that_the_project_has_lost_is_no_match() {
    let base = temp_dir("replay-blobs");
    let dir = new_project(&base);
    {
        let mut t = open(&base, OpenMode::Write);
        let ring = points(&mut t, "ring", &ring(0.0));
        let p = [("to", s("chunked")), ("element", s(&ring)), ("max_chunk_points", CValue::Num(8.0))];
        made(&mut t, "geo.convert_chunks@1", &p);
    }
    let blobs: Vec<std::path::PathBuf> = {
        let store = fid_store::Store::open(&dir, OpenMode::Read).unwrap();
        let sql = "SELECT DISTINCT digest FROM entry_blobs WHERE role <> 'payload'";
        let digests: Vec<String> =
            store.read(|c| c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()).unwrap();
        digests.iter().map(|d| store.blobs().path_of(&fid_types::Digest::parse(d).unwrap())).collect()
    };
    assert!(blobs.len() > 3, "{blobs:?}");
    let aggregate = || at(&replay(&mut open(&base, OpenMode::Read), &[]), &["aggregate"]);
    assert_eq!(aggregate(), "IDENTICAL");
    for blob in blobs {
        let whole = std::fs::read(&blob).unwrap();
        std::fs::remove_file(&blob).unwrap();
        let report = replay(&mut open(&base, OpenMode::Read), &[]);
        assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{report:?}");
        let item = list(&report, "entries").last().unwrap();
        assert!(at(item, &["reason"]).contains("a blob that the entry names cannot be read"), "{item:?}");
        let mut other = whole.clone();
        *other.last_mut().unwrap() ^= 1;
        std::fs::write(&blob, other).unwrap();
        assert_eq!(aggregate(), "NOT_REPLAYABLE");
        std::fs::write(&blob, whole).unwrap();
    }
    assert_eq!(aggregate(), "IDENTICAL");
}

/// Changes the database of a project past the program. Its tables take no changes, so whoever does that
/// takes their triggers away and puts them back.
fn tamper(dir: &Path, sql: &str) {
    let (location, lock) = fid_store::ProjectLocation::open(dir, OpenMode::Write).unwrap();
    let db = fid_store::schema::open_write(&location, &lock.unwrap()).unwrap();
    let c = db.connection();
    let find = "SELECT name, sql FROM sqlite_master WHERE type = 'trigger'";
    let triggers: Vec<(String, String)> = c
        .prepare(find)
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (name, _) in &triggers {
        c.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    assert!(c.execute(sql, []).unwrap() > 0, "{sql}");
    for (_, create) in &triggers {
        c.execute_batch(create).unwrap();
    }
}

/// REQ-009: a last entry whose row names another stream is not left out silently, whatever was asked for.
#[test]
fn an_entry_in_another_stream_is_named() {
    let base = temp_dir("replay-stream");
    let dir = new_project(&base);
    points(&mut open(&base, OpenMode::Write), "a", &ring(0.0));
    points(&mut open(&base, OpenMode::Write), "b", &ring(0.1));
    tamper(&dir, "UPDATE entries SET stream = 'other' WHERE seq = (SELECT max(seq) FROM entries)");
    for params in [vec![], vec![("branch", s("main"))]] {
        let report = replay_damaged(&base, &params);
        assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{report:?}");
        let [hidden] = list(&report, "other_branches") else { panic!("{report:?}") };
        assert_eq!(at(hidden, &["kind"]), "command in the stream other: the row does not fit its entry");
    }
}

/// REQ-014: what is damaged is named whatever else was changed to hide it, and gives a report.
#[test]
fn damage_that_is_covered_up_is_named() {
    let base = temp_dir("replay-covered");
    let dir = new_project(&base);
    {
        let mut t = open(&base, OpenMode::Write);
        let ring = points(&mut t, "ring", &ring(0.0));
        let p = [("to", s("chunked")), ("element", s(&ring)), ("max_chunk_points", CValue::Num(8.0))];
        made(&mut t, "geo.convert_chunks@1", &p);
    }
    // A second session: its header is entry 4.
    points(&mut open(&base, OpenMode::Write), "last", &ring(0.1));
    let blobs = |role: &str, seq: u64| -> Vec<std::path::PathBuf> {
        let store = fid_store::Store::open(&dir, OpenMode::Read).unwrap();
        let sql = format!(
            "SELECT b.digest FROM entry_blobs b JOIN entries e ON e.hash = b.entry_hash \
             WHERE b.role = '{role}' AND e.seq = {seq}"
        );
        let digests: Vec<String> =
            store.read(|c| c.prepare(&sql)?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()).unwrap();
        digests.iter().map(|d| store.blobs().path_of(&fid_types::Digest::parse(d).unwrap())).collect()
    };
    let (chunks, header, first) = (blobs("ref", 3), blobs("payload", 4), blobs("payload", 1));
    assert!(!chunks.is_empty() && header.len() == 1 && first.len() == 1);
    let relative = |p: &std::path::PathBuf| p.strip_prefix(&dir).unwrap().to_path_buf();
    let rows = |role: &str, seq: u64| {
        format!(
            "DELETE FROM entry_blobs WHERE role = '{role}' \
             AND entry_hash = (SELECT hash FROM entries WHERE seq = {seq})"
        )
    };
    type Change<'a> = Box<dyn Fn(&Path) + 'a>;
    let remove = |copy: &Path, files: &[std::path::PathBuf]| {
        for file in files {
            std::fs::remove_file(copy.join(relative(file))).unwrap();
        }
    };
    let main = || vec![("branch", s("main"))];
    // A name, what is done, what is asked for, and what the report says.
    type Case<'a> = (&'a str, Change<'a>, Vec<(&'a str, CValue)>, &'a str);
    let cases: Vec<Case> = vec![
        ("rows", Box::new(|c| tamper(c, &rows("ref", 3))), vec![], "does not list a blob"),
        (
            "rows-and-files",
            Box::new(|c| {
                tamper(c, &rows("ref", 3));
                remove(c, &chunks);
            }),
            vec![],
            "does not list a blob",
        ),
        (
            "branch",
            Box::new(|c| tamper(c, "UPDATE entries SET branch = 'other' WHERE seq = 5")),
            main(),
            "the row does not fit its entry",
        ),
        ("header", Box::new(|c| remove(c, &header)), vec![("to_seq", s("4"))], "missing: the payload"),
        (
            "header-and-row",
            Box::new(|c| {
                tamper(c, &rows("payload", 4));
                remove(c, &header);
            }),
            vec![],
            "missing: the payload",
        ),
        (
            "changed",
            Box::new(|c| {
                let file = c.join(relative(&first[0]));
                let mut bytes = std::fs::read(&file).unwrap();
                *bytes.last_mut().unwrap() ^= 1;
                std::fs::write(&file, bytes).unwrap();
            }),
            vec![],
            "entry 1",
        ),
    ];
    for (name, change, params, says) in cases {
        let copy = base.join(name);
        std::fs::create_dir(&copy).unwrap();
        copy_dir(&dir, &copy.join("p"));
        let same = replay(&mut open(&copy, OpenMode::Read), &params);
        assert_eq!(at(&same, &["aggregate"]), "IDENTICAL", "{name}: {same:?}");
        change(&copy.join("p"));
        // What a session does not need to open the project does not close it.
        if name.starts_with("rows") {
            replay(&mut open(&copy, OpenMode::Read), &params);
        }
        let report = replay_damaged(&copy, &params);
        assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{name}: {report:?}");
        assert_eq!(at(&report, &["counts", "divergent"]), "0", "{name}: {report:?}");
        assert!(format!("{report:?}").contains(says), "{name}: {report:?}");
    }
}
