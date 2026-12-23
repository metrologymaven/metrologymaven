//! Spec nodes AUTO.REC.CONV and AUTO.REC.LIFT.PASS on the library, and the fold of program state
//! against forged journals (REQ-CORE.RPL.RECON.FOLD-008). Expected values are written by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::handler::{Event, EventType};
use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_program::stage::RecordedStage;
use fid_program::{Arg, Program, StepKind, Uuid7};
use fid_program_rec::conv::{convert, step_id, ConvError, Converted, Project, RecordedCommand};
use fid_program_rec::draft::{DraftEvent, WrittenStep, FROM_JOURNAL, IMPORT_DRAFT};
use fid_program_rec::lift::{lift, LiftOutcome, LiftReplay, SameArguments};
use fid_program_rec::record::{recorded, MarkError, Recording, RECORD_PAUSE, RECORD_RESUME, RECORD_START, RECORD_STOP};
use fid_program_rec::state::{EntryMeta, ProgramState};
use fid_program_rec::values::{lift_value, Choice};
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
    let file = |p: &str| {
        format!(
            r#"{{"type":"object","properties":{{"{p}":{{"type":"string","path_like":true,"x-extensions":["csv"]}}}}}}"#
        )
    };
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

fn default_stage() -> RecordedStage {
    RecordedStage { id: id(0xd0), label: "Default".into() }
}

fn source<'a>(manifest: &'a Manifest, default_stage: &'a RecordedStage) -> Project<'a> {
    Project { manifest, default_stage, place: &|_| None, digest: &|_, _, _| Some(hash(9)) }
}

const P: fn() -> Uuid7 = || Uuid7::parse("0190d000-0000-7000-8000-000000000001").unwrap();

/// What entry `n` makes.
fn id(n: u8) -> String {
    format!("0190aaaa-0000-7000-8000-0000000000{n:02x}")
}

fn doc(kind: &str, body: &str) -> CValue {
    json(&format!(r#"{{"body":{body},"type":"{kind}"}}"#))
}

fn path() -> Vec<RecordedCommand> {
    use SideEffect::{R1, W1, W2};
    let mut v = vec![
        entry(1, W2, "demo.make", r#"{"name":"a"}"#),
        entry(2, R1, "demo.measure", "{}"),
        entry(3, W2, "program.register", "{}"),
        entry(4, W2, "journal.create_branch", "{}"),
        entry(5, W1, "demo.make", &format!(r#"{{"deep":[{{"of":"{}"}}],"v":1.5}}"#, id(1))),
        entry(6, W2, "demo.make", r#"{"name":"c"}"#),
    ];
    v[0].events = vec![doc("Noted", "{}"), doc("Made", &format!(r#"{{"tree":["x","{}"]}}"#, id(1)))];
    v[4].events = vec![doc("Made", &format!(r#"{{"id":"{}"}}"#, id(5)))];
    v[4].principal = by(PrincipalKind::Agent);
    v
}

fn made(from: u8, to: u8) -> Result<Converted, ConvError> {
    convert(&path(), (&hash(from), &hash(to)), Some("T"), &[], P(), &source(&manifest(), &default_stage()))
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
    let link = format!(r#"{{"counts":[2,2],"event":"Made","path":"/1/body/tree/1","step":"{first}"}}"#);
    let meta = format!(r#"{{"recorded_elements":{{"{}":{link}}},"title":"T"}}"#, id(1));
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
    let e = convert(&p, (&hash(1), &hash(6)), None, &[], P(), &source(&manifest(), &default_stage())).unwrap_err();
    assert_eq!(e, ConvError::CommandMissing { entry: hash(6), command: "demo.make@7".into() });
}

/// D-080: an element the kept steps do not make refuses the conversion unless it is listed.
#[test]
fn conv_refuses_an_element_from_elsewhere() {
    use SideEffect::{R1, W2};
    let uses = |n: u8, what: &str| entry(n, W2, "demo.make", &format!(r#"{{"of":"{what}"}}"#));
    let makes = |n: u8, class, command: &str| {
        let mut e = entry(n, class, command, "{}");
        e.events = vec![doc("Made", &format!(r#"{{"id":"{}"}}"#, id(n)))];
        e
    };
    let shared = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let run = |path: &[RecordedCommand], from: u8, list: &[&str]| {
        let to = path.last().unwrap().entry;
        convert(path, (&hash(from), &to), None, &shared(list), P(), &source(&manifest(), &default_stage()))
    };
    let foreign = |id: String| Err(ConvError::Foreign([id].into()));
    let before = [makes(1, W2, "demo.make"), makes(2, W2, "demo.make"), uses(3, &id(1))];
    // Made before the range, by a skipped command, or by nobody.
    assert_eq!(run(&before, 2, &[]), foreign(id(1)));
    assert_eq!(run(&[makes(1, W2, "journal.redo"), uses(2, &id(1))], 1, &[]), foreign(id(1)));
    assert_eq!(run(&[makes(1, R1, "demo.measure"), uses(2, &id(1))], 1, &[]), foreign(id(1)));
    assert_eq!(run(&[makes(1, W2, "demo.make"), uses(2, &id(9))], 1, &[]), foreign(id(9)));
    // The first command to show it had been given it.
    let mut given = uses(2, &id(9));
    given.events = vec![doc("Made", &format!(r#"{{"from":"{}"}}"#, id(9)))];
    assert_eq!(run(&[makes(1, W2, "demo.make"), given, uses(3, &id(9))], 1, &[]), foreign(id(9)));
    // Not a whole string, so no link can replace it.
    assert_eq!(run(&[makes(1, W2, "demo.make"), uses(2, &format!("of {}", id(1)))], 1, &[]), foreign(id(1)));

    let c = run(&before, 2, &[&id(1)]).unwrap();
    let meta = format!(r#"{{"shared_elements":["{}"],"title":"Recorded program (2 steps)"}}"#, id(1));
    assert_eq!(CValue::Obj(c.program.meta), json(&meta));
    assert_eq!(run(&before, 1, &["nominal"]), Err(ConvError::BadShared("nominal".into())));
    // An entry that shows very many elements, and a step that uses all of them.
    let many: Vec<String> = (0..20_000).map(|n| format!(r#""0190aaaa-0000-7000-8000-{n:012x}""#)).collect();
    let mut big = entry(1, W2, "demo.make", "{}");
    big.events = vec![doc("Made", &format!(r#"{{"all":[{}]}}"#, many.join(",")))];
    let all = entry(2, W2, "demo.make", &format!(r#"{{"of":[{}]}}"#, many[..9_000].join(",")));
    assert_eq!(run(&[big, all], 1, &[]).unwrap().steps.len(), 2);
    // A file's name may look like anything.
    let read = entry(1, W2, "demo.read_file", &format!(r#"{{"source":"root:in/{}.stl"}}"#, id(7)));
    assert!(run(&[read], 1, &[]).is_ok());
}

/// D-099: the stage the steps name is written down; steps of two stages are no program.
#[test]
fn conv_records_one_stage() {
    use SideEffect::W2;
    let import = |n: u8, stage: &str| entry(n, W2, "demo.make", &format!(r#"{{"stage":"{stage}"}}"#));
    let mut add = entry(2, W2, "project.add_stage", "{}");
    add.events = vec![doc("StageAdded", &format!(r#"{{"adopts":null,"id":"{}","label":"B"}}"#, id(0xb0)))];
    let mut switch = entry(3, W2, "project.set_active_stage", "{}");
    switch.events = vec![doc("ActiveStageSet", &format!(r#"{{"stage":"{}"}}"#, id(0xb0)))];
    let run = |path: &[RecordedCommand], from: u8| {
        let to = path.last().unwrap().entry;
        convert(path, (&hash(from), &to), None, &[], P(), &source(&manifest(), &default_stage()))
    };
    let stage = |c: Converted| c.program.meta.get("recorded_stage").cloned();
    let first = import(1, "Default");
    let named = format!(r#"{{"id":"{}","label":"Default"}}"#, id(0xd0));
    assert_eq!(stage(run(std::slice::from_ref(&first), 1).unwrap()), Some(json(&named)));
    assert_eq!(stage(run(&[import(1, &id(0xd0))], 1).unwrap()), Some(json(&named)));
    assert_eq!(stage(run(&[entry(1, W2, "demo.make", "{}")], 1).unwrap()), None);
    // Another stage by name is somebody else's; after the switch it is the one in use.
    assert_eq!(
        run(&[first.clone(), add.clone(), import(4, "B")], 1).unwrap_err(),
        ConvError::Foreign(["B".into()].into())
    );
    let path = [first, add, switch, import(4, "B"), import(5, &id(0xb0))];
    assert_eq!(run(&path, 1).unwrap_err(), ConvError::SeveralStages);
    let c = run(&path, 2).unwrap();
    assert_eq!(c.skipped.iter().map(|s| s.reason).collect::<Vec<_>>(), ["stage_command", "stage_command"]);
    assert_eq!(stage(c), Some(json(&format!(r#"{{"id":"{}","label":"B"}}"#, id(0xb0)))));
    // The first stage of a project only takes the place of the empty default one.
    let mut adopt = entry(2, W2, "project.add_stage", "{}");
    let body = format!(r#"{{"adopts":"{}","id":"{}","label":"A"}}"#, id(0xd0), id(0xa0));
    adopt.events = vec![doc("StageAdded", &body)];
    let c = run(&[entry(1, W2, "demo.make", "{}"), adopt, import(3, "A")], 1).unwrap();
    assert_eq!(stage(c), Some(json(&format!(r#"{{"id":"{}","label":"A"}}"#, id(0xa0)))));
}

fn reader() -> Program {
    use SideEffect::W2;
    let v = [
        entry(1, W2, "demo.read_file", r#"{"source":"root:in/a.stl"}"#),
        entry(2, W2, "demo.read_file", r#"{"source":"root:in/b.stl"}"#),
        entry(3, W2, "demo.read_file", r#"{"source":"root:in/a.stl"}"#),
        entry(4, W2, "demo.write_file", r#"{"target":"root:out/r.csv"}"#),
    ];
    convert(&v, (&hash(1), &hash(4)), None, &[], P(), &source(&manifest(), &default_stage())).unwrap().program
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
    let mut want = vec![id(1), id(2), id(3), id(4)];
    want.sort_unstable();
    assert_eq!(written, want);
    assert_eq!(report.outcome, LiftOutcome::Lifted);
    assert_eq!(report.lifted[0].uses, [id(1), id(3)]);
    // The file a step writes is no input; it gets the run into its name.
    let named = "root:out/r-{run}.csv".to_string();
    assert_eq!((report.unlifted, report.outputs), (vec![], vec![(id(4), "target".to_string(), named)]));
    // Idempotent.
    let (again, written, _) = lift(&lifted, &manifest(), &SameArguments);
    assert_eq!((again.digest(), written), (lifted.digest(), vec![]));
    // Nothing but the written file differs.
    assert_eq!(SameArguments.first_divergent(&program, &lifted), Some(id(4)));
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
    // REQ-AUTO.REC.CONV-003: the agent's step waits for adoption, and so does the header, which this
    // event does not say the caller wrote.
    assert_eq!(state.provenance().unadopted_steps(program), [P(), step_id(P(), &hash(5))]);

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

    // A release that no registration came before, a service's release, and a person's on another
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
    assert!(run(PrincipalKind::Service, "main").contains("may not make this change"));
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

// ------------------------------------------------------------------ AUTO.REC.LIFT.VALUES

fn typed() -> Program {
    use SideEffect::W2;
    let element = "0190d000-0000-7000-8000-0000000000e1";
    let offset = |note: &str| format!(r#"{{"axis":"x","note":"{note}","offset":{{"unit":"mm","value":"12.700"}}}}"#);
    let mut two = [entry(1, W2, "demo.set_offset", &offset("a")), entry(2, W2, "demo.set_offset", &offset("b"))];
    two.iter_mut().for_each(|e| e.major = 2);
    let [a, b] = two;
    let fit = format!(r#"{{"max_iter":5,"points":"{element}","tol":0.01}}"#);
    let v = [
        a,
        b,
        entry(3, W2, "demo.set_offset", r#"{"offset":{"unit":"mm","value":"12.70"}}"#),
        entry(4, W2, "feature.fit_cylinder", &fit),
        entry(5, W2, "report.set_nominal", r#"{"characteristic":"c","nominal":{"unit":"mm","value":"12.700"}}"#),
    ];
    convert(&v, (&hash(1), &hash(5)), None, &[element.to_owned()], P(), &source(&manifest(), &default_stage()))
        .unwrap()
        .program
}

fn choice(n: u8, arg: &str, name: &str, all_equal: bool) -> Choice {
    Choice { step: step_id(P(), &hash(n)), arg: arg.into(), name: name.into(), description: None, all_equal }
}

/// AC-1, AC-4 and REQ-003: the default is the literal as written, and equal ones follow.
#[test]
fn a_chosen_literal_becomes_a_parameter() {
    let (p, m) = (typed(), manifest());
    let at = |n: u8| step_id(P(), &hash(n));
    let (one, steps) = lift_value(&p, &m, &choice(1, "offset", "hole_dia", false)).unwrap();
    assert_eq!(steps, [at(1)]);
    let param = r#"{"default":{"unit":"mm","value":"12.700"},"name":"hole_dia","quantity_kind":"length","required":true,"type":"quantity"}"#;
    assert_eq!(CValue::Obj(one.params[0].clone()), json(param));
    let arg = |p: &Program, i: usize, name: &str| match &p.main[i].kind {
        StepKind::Invoke { args, .. } => args[name].clone(),
        _ => panic!(),
    };
    assert_eq!(arg(&one, 0, "offset"), Arg::Expr("hole_dia".into()));
    assert_eq!(arg(&one, 1, "offset"), arg(&p, 1, "offset"));
    // `12.70` is another text, and a nominal has the same text but is a value of record.
    let (all, steps) = lift_value(&p, &m, &choice(1, "offset", "hole_dia", true)).unwrap();
    assert_eq!(steps, [at(1), at(2)]);
    assert_eq!((arg(&all, 2, "offset"), arg(&all, 4, "nominal")), (arg(&p, 2, "offset"), arg(&p, 4, "nominal")));
    let (with, _) = lift_value(&all, &m, &choice(4, "points", "cloud", false)).unwrap();
    let param =
        r#"{"default":"0190d000-0000-7000-8000-0000000000e1","name":"cloud","required":true,"type":"ref:element"}"#;
    assert_eq!(CValue::Obj(with.params[1].clone()), json(param));
    let (with, _) = lift_value(&with, &m, &choice(4, "max_iter", "rounds", false)).unwrap();
    assert_eq!(with.params[2]["type"], CValue::Str("integer".into()));
}

/// AC-3, and what no parameter can hold.
#[test]
fn a_literal_that_cannot_be_a_parameter_stays() {
    let (p, m) = (typed(), manifest());
    let code = |p: &Program, c: Choice| lift_value(p, &m, &c).unwrap_err().code();
    let (once, _) = lift_value(&p, &m, &choice(1, "offset", "d", false)).unwrap();
    assert_eq!(code(&once, choice(1, "offset", "e", false)), "not_a_literal");
    assert_eq!(code(&once, choice(2, "offset", "d", false)), "name_conflict");
    assert_eq!(code(&p, choice(1, "nothing", "e", false)), "not_a_literal");
    assert_eq!(code(&p, choice(99, "offset", "e", false)), "unknown_step");
    // The program's own element: nobody can name it before the run.
    use SideEffect::W2;
    let mut make = entry(1, W2, "demo.make", "{}");
    make.events = vec![doc("Made", &format!(r#"{{"id":"{}"}}"#, id(1)))];
    let fit = format!(r#"{{"max_iter":5,"points":"{}","tol":0.01}}"#, id(1));
    let own = [make, entry(2, W2, "feature.fit_cylinder", &fit)];
    let own =
        convert(&own, (&hash(1), &hash(2)), None, &[], P(), &source(&manifest(), &default_stage())).unwrap().program;
    assert_eq!(code(&own, choice(2, "points", "e", false)), "not_liftable");
    // A value of record (C1), a choice, and a quantity written as a bare number.
    for (n, arg) in [(5, "nominal"), (1, "axis"), (4, "tol")] {
        assert_eq!(code(&p, choice(n, arg, "e", false)), "not_liftable", "{arg}");
    }
}

// ------------------------------------------------------------------ AUTO.REC.MACRO

#[test]
fn a_recording_is_one_state_with_one_rule() {
    let step = |now: Option<&Recording>, c: &str| Recording::step(now, c, hash(1), Some("T".into()));
    for c in [RECORD_PAUSE, RECORD_RESUME, RECORD_STOP] {
        assert_eq!(step(None, c), Err(MarkError::NotRecording));
    }
    let on = step(None, RECORD_START).unwrap().unwrap();
    assert_eq!((on.start, on.title.as_deref(), on.paused), (hash(1), Some("T"), false));
    assert_eq!(step(Some(&on), RECORD_START), Err(MarkError::AlreadyRecording));
    assert_eq!(step(Some(&on), RECORD_RESUME), Err(MarkError::NoChange));
    let paused = step(Some(&on), RECORD_PAUSE).unwrap().unwrap();
    assert_eq!(step(Some(&paused), RECORD_PAUSE), Err(MarkError::NoChange));
    assert_eq!(step(Some(&paused), RECORD_RESUME), Ok(Some(on.clone())));
    assert_eq!((step(Some(&on), RECORD_STOP), step(Some(&paused), RECORD_STOP)), (Ok(None), Ok(None)));
}

#[test]
fn paused_spans_are_left_out() {
    use SideEffect::{W1, W2};
    let mark = |n, c: &str| entry(n, W1, c.split('@').next().unwrap(), r#"{"title":null}"#);
    let work = |n| entry(n, W2, "demo.make", "{}");
    let path = vec![
        work(1),
        mark(2, RECORD_START),
        work(3),
        mark(4, RECORD_PAUSE),
        work(5),
        mark(6, RECORD_RESUME),
        work(7),
        mark(8, RECORD_PAUSE),
        work(9),
    ];
    let kept: Vec<_> = path.iter().zip(recorded(&path, &hash(2))).filter(|(_, on)| *on).map(|(c, _)| c.entry).collect();
    assert_eq!(kept, [hash(3), hash(7)]);
    assert!(!recorded(&path, &hash(50)).contains(&true));
}
