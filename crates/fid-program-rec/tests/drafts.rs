//! Spec nodes AUTO.REC.CONV and AUTO.REC.LIFT.PASS on the library, and the fold of program state
//! against forged journals (REQ-CORE.RPL.RECON.FOLD-008). Expected values are written by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::handler::{Event, EventType};
use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_program::{Arg, Program, StepKind, Uuid7};
use fid_program_rec::conv::{convert, step_id, ConvError, Converted, RecordedCommand};
use fid_program_rec::draft::{DraftEvent, WrittenStep, FROM_JOURNAL, IMPORT_DRAFT};
use fid_program_rec::lift::{lift, LiftOutcome, LiftReplay, SameArguments};
use fid_program_rec::state::{EntryMeta, ProgramState};
use fid_registry::{CommandRef, FsEffect, Manifest};
use fid_types::{Digest, SideEffect};
use std::collections::BTreeMap;

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

/// The demo manifest, with `demo.read_file@1` (reads `source`), `demo.write_file@1` (writes
/// `target`) and `demo.make@1`, whose result names what it made.
fn manifest() -> Manifest {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/manifest/prog-demo.json");
    let mut m = Manifest::from_json(&std::fs::read(path).unwrap()).unwrap();
    let base = m.commands[&CommandRef { id: "demo.set_offset".into(), major: 1 }].clone();
    let mut add = |id: &str, effect: FsEffect, params: &str, result: &str| {
        let mut d = base.clone();
        (d.id, d.fs_effect) = (id.to_string(), effect);
        (d.params_schema, d.result_schema) = (json(params), json(result));
        m.commands.insert(CommandRef { id: id.into(), major: 1 }, d);
    };
    let file = |p: &str| format!(r#"{{"type":"object","properties":{{"{p}":{{"type":"string","path_like":true}}}}}}"#);
    let none = r#"{"type":"object","properties":{}}"#;
    add("demo.read_file", FsEffect::ReadRoot, &file("source"), none);
    add("demo.write_file", FsEffect::WriteRoot, &file("target"), none);
    add("demo.make", FsEffect::None, none, r#"{"type":"object","properties":{"element":{"type":"string"}}}"#);
    m
}

fn hash(n: u8) -> Digest {
    Digest::from_bytes([n; 32])
}

fn by(kind: PrincipalKind) -> PrincipalRef {
    PrincipalRef { kind, id: PrincipalId::new("p").unwrap() }
}

fn entry(n: u8, class: SideEffect, command: &str, args: &str) -> RecordedCommand {
    RecordedCommand {
        entry: hash(n),
        principal: by(PrincipalKind::Human),
        command: command.into(),
        major: 1,
        class,
        args: json(args),
        events: Vec::new(),
    }
}

const P: fn() -> Uuid7 = || Uuid7::parse("0190d000-0000-7000-8000-000000000001").unwrap();

fn path() -> Vec<RecordedCommand> {
    use SideEffect::{R1, W1, W2};
    let mut v = vec![
        entry(1, W2, "demo.make", r#"{"name":"a"}"#),
        entry(2, R1, "demo.measure", "{}"),
        entry(3, W2, "program.register", "{}"),
        entry(4, W2, "journal.create_branch", "{}"),
        entry(5, W1, "demo.make", r#"{"deep":[{"of":"made-1"}],"v":1.5}"#),
        entry(6, W2, "demo.make", r#"{"name":"c"}"#),
    ];
    v[0].events = vec![json(r#"{"id":"made-1"}"#), json("{}")];
    v[4].events = vec![json(r#"{"id":"made-5"}"#)];
    v[4].principal = by(PrincipalKind::Agent);
    v
}

fn made(from: u8, to: u8) -> Result<Converted, ConvError> {
    convert(&path(), &hash(from), &hash(to), Some("T"), P(), &manifest())
}

#[test]
fn conv_keeps_state_changing_commands_with_their_literals() {
    let c = made(1, 6).unwrap();
    let ids: Vec<_> = c.program.main.iter().map(|s| s.step_id).collect();
    assert_eq!(ids, [1, 5, 6].map(|n| step_id(P(), &hash(n))));
    let args: Vec<_> = c
        .program
        .main
        .iter()
        .map(|s| {
            let StepKind::Invoke { args, .. } = &s.kind else { panic!() };
            let doc = args.iter().map(|(k, a)| {
                let Arg::Literal(v) = a else { panic!() };
                (k.clone(), v.clone())
            });
            to_canonical_bytes(&CValue::Obj(doc.collect())).unwrap()
        })
        .collect();
    let want: Vec<_> = [0, 4, 5].iter().map(|i| to_canonical_bytes(&path()[*i as usize].args).unwrap()).collect();
    assert_eq!(args, want);
    let skipped: Vec<_> = c.skipped.iter().map(|s| (s.entry, s.reason)).collect();
    assert_eq!(skipped, [(hash(2), "class"), (hash(3), "program_command"), (hash(4), "branch_command")]);
    // REQ-003: the source entry and its principal, the agent's own.
    let kinds: Vec<_> = c.steps.iter().map(|w| w.source.as_ref().unwrap().principal.kind).collect();
    assert_eq!(kinds, [PrincipalKind::Human, PrincipalKind::Agent, PrincipalKind::Human]);
    // Only the element a later step names is linked.
    let first = step_id(P(), &hash(1));
    let meta = format!(r#"{{"recorded_elements":{{"{first}":{{"field":"element","id":"made-1"}}}},"title":"T"}}"#);
    assert_eq!(CValue::Obj(c.program.meta.clone()), json(&meta));
    // The same range gives the same draft; it parses back.
    assert_eq!(made(1, 6).unwrap(), c);
    assert_eq!(Program::parse(&c.program.to_canonical().unwrap()).unwrap(), c.program);
}

#[test]
fn conv_refuses_bad_ranges_and_missing_commands() {
    assert_eq!(made(9, 6).unwrap_err().code(), "bad_range");
    assert_eq!(made(6, 1).unwrap_err().code(), "bad_range");
    assert_eq!(made(2, 4).unwrap_err().code(), "range_empty");
    let mut p = path();
    p[5].major = 7;
    let e = convert(&p, &hash(1), &hash(6), None, P(), &manifest()).unwrap_err();
    assert_eq!(e, ConvError::CommandMissing { entry: hash(6), command: "demo.make@7".into() });
}

fn reader() -> Program {
    use SideEffect::W2;
    let v = [
        entry(1, W2, "demo.read_file", r#"{"source":"root:in/a.stl"}"#),
        entry(2, W2, "demo.read_file", r#"{"source":"root:in/b.stl"}"#),
        entry(3, W2, "demo.read_file", r#"{"source":"root:in/a.stl"}"#),
        entry(4, W2, "demo.write_file", r#"{"target":"root:out/r.csv"}"#),
    ];
    convert(&v, &hash(1), &hash(4), None, P(), &manifest()).unwrap().program
}

#[test]
fn lift_declares_one_parameter_per_file_read() {
    let program = reader();
    let id = |n| step_id(P(), &hash(n));
    let (lifted, written, report) = lift(&program, &manifest(), &SameArguments);
    let source = |i: usize| match &lifted.main[i].kind {
        StepKind::Invoke { args, .. } => args["source"].clone(),
        _ => panic!(),
    };
    assert_eq!([source(0), source(1), source(2)], ["input_1", "input_2", "input_1"].map(|n| Arg::Expr(n.into())));
    let params: Vec<_> = lifted.params.iter().map(|p| (p["name"].clone(), p["default"].clone())).collect();
    let row = |a: &str, b: &str| (CValue::Str(a.into()), CValue::Str(b.into()));
    assert_eq!(params, [row("input_1", "root:in/a.stl"), row("input_2", "root:in/b.stl")]);
    let mut want = vec![id(1), id(2), id(3)];
    want.sort_unstable();
    assert_eq!(written, want);
    assert_eq!(report.outcome, LiftOutcome::Lifted);
    assert_eq!(report.lifted[0].uses, [id(1), id(3)]);
    // The file a step writes is no input.
    assert_eq!(report.unlifted, [(id(4), "target".to_string())]);
    // Idempotent.
    let (again, written, _) = lift(&lifted, &manifest(), &SameArguments);
    assert_eq!((again.digest(), written), (lifted.digest(), vec![]));
    assert_eq!(SameArguments.first_divergent(&program, &lifted), None);
    let mut other = lifted.clone();
    other.params[1].insert("default".into(), CValue::Str("root:in/c.stl".into()));
    assert_eq!(SameArguments.first_divergent(&program, &other), Some(id(2)));
}

struct Diverges(Uuid7);

impl LiftReplay for Diverges {
    fn first_divergent(&self, _: &Program, _: &Program) -> Option<Uuid7> {
        Some(self.0)
    }
}

#[test]
fn lift_that_would_change_the_program_is_dropped() {
    let program = reader();
    let at = step_id(P(), &hash(2));
    let (kept, written, report) = lift(&program, &manifest(), &Diverges(at));
    assert_eq!((kept.digest(), written), (program.digest(), vec![]));
    assert_eq!((report.outcome, report.unlifted.len()), (LiftOutcome::NotIdentical(at), 4));
}

// ------------------------------------------------------------------ the fold

fn meta(n: u8, kind: PrincipalKind, command: &str) -> (Digest, EntryMeta) {
    let m = EntryMeta { seq: u64::from(n), hash: hash(n), kind, command: command.into(), branch: "main".into() };
    (hash(n), m)
}

fn event(kind: &str, body: CValue) -> Event {
    Event::new(EventType::new(kind).unwrap(), body)
}

/// A draft from [`path`] as entry 20, on a journal that holds its sources.
fn journal() -> (BTreeMap<Digest, EntryMeta>, DraftEvent) {
    let c = made(1, 6).unwrap();
    let mut metas: BTreeMap<_, _> = path()
        .iter()
        .enumerate()
        .map(|(i, r)| meta(i as u8 + 1, r.principal.kind, &format!("{}@1", r.command)))
        .collect();
    metas.extend([meta(20, PrincipalKind::Human, FROM_JOURNAL)]);
    (metas, DraftEvent::new(c.program, None, "p", c.steps).unwrap())
}

fn fold(metas: &BTreeMap<Digest, EntryMeta>, events: &[(u8, Event)]) -> Result<ProgramState, String> {
    ProgramState::fold(events.iter().map(|(n, e)| (hash(*n), e)), metas)
        .map_err(|e| e.detail().as_untrusted_str().to_string())
}

#[test]
fn the_fold_keeps_authors_and_refuses_forged_entries() {
    let (metas, draft) = journal();
    let good = event(FROM_JOURNAL, draft.to_value().unwrap());
    let state = fold(&metas, &[(20, good.clone())]).unwrap();
    let program = state.draft(&P()).unwrap();
    // REQ-AUTO.REC.CONV-003: exactly the agent's step waits for adoption.
    assert_eq!(state.provenance().unadopted_steps(program), [step_id(P(), &hash(5))]);

    // An entry by another command, or one that is not in the journal.
    let mut other = metas.clone();
    other.extend([meta(20, PrincipalKind::Human, "demo.make@1")]);
    assert!(fold(&other, &[(20, good.clone())]).unwrap_err().contains("another command"));
    assert!(fold(&metas, &[(21, good.clone())]).unwrap_err().contains("not in the verified journal"));
    // An agent's step passed off as a person's.
    let mut forged = draft.clone();
    forged.steps[1].source.as_mut().unwrap().principal = by(PrincipalKind::Human);
    let e = fold(&metas, &[(20, event(FROM_JOURNAL, forged.to_value().unwrap()))]).unwrap_err();
    assert!(e.contains("not by the principal named"), "{e}");
    // A second write that was not decided against the draft before it.
    let mut twice = metas.clone();
    twice.extend([meta(21, PrincipalKind::Human, IMPORT_DRAFT)]);
    let step = WrittenStep { step: step_id(P(), &hash(6)), source: None };
    let late = DraftEvent::new(program.clone(), None, "p", vec![step]).unwrap();
    let late = event(IMPORT_DRAFT, late.to_value().unwrap());
    assert!(fold(&twice, &[(20, good.clone()), (21, late)]).unwrap_err().contains("another state"));

    // A release that no registration came before, a script's release, and a person's on another
    // branch than the entry's.
    let release = |branch: &str| {
        let digest = draft.after.as_str();
        event(
            "program.release@1",
            json(&format!(
                r#"{{"artifact":"{}","branch":"{branch}","by":"p","command":"program.release@1","digest":"{digest}","state":"released","version":1}}"#,
                P()
            )),
        )
    };
    let by_kind = |kind| {
        let mut m = metas.clone();
        m.extend([meta(21, kind, "program.release@1")]);
        m
    };
    let run = |kind, branch| fold(&by_kind(kind), &[(20, good.clone()), (21, release(branch))]).unwrap_err();
    assert!(run(PrincipalKind::Human, "main").contains("illegal_transition"));
    assert!(run(PrincipalKind::Script, "main").contains("may not make this change"));
    assert!(run(PrincipalKind::Human, "other").contains("may not make this change"));
}

#[test]
fn a_draft_event_is_read_strictly() {
    let (_, draft) = journal();
    let CValue::Obj(body) = draft.to_value().unwrap() else { panic!() };
    assert_eq!(DraftEvent::from_value(&CValue::Obj(body.clone())).unwrap(), draft);
    for (key, value) in [("after", CValue::Str(hash(1).as_str().into())), ("extra", CValue::Null), ("by", CValue::Null)]
    {
        let mut b = body.clone();
        b.insert(key.into(), value);
        assert!(DraftEvent::from_value(&CValue::Obj(b)).is_err(), "{key}");
    }
}
