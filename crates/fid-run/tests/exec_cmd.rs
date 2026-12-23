//! Spec node AUTO.RUN.EXEC.CMD on the library: `execute_run` over a fake bus, with the ten-step
//! program `fixtures/program/interp/ten.json` over the demo manifest. The same flow on a real
//! project is in `crates/fid-compose/tests/programs.rs`. Expected values are written by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{prepare, read, World};
use fid_bus::error::{BusError, Detail, InternalReason, PolicyReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{CancelSource, CancelToken, Event, EventType};
use fid_bus::principal::Principal;
use fid_bus::{CommandResult, Invocation};
use fid_canon::{CValue, Digest as EntryHash};
use fid_program::interp::RunEvent;
use fid_program::{Arg, Binding, Program, StepKind, Uuid7};
use fid_registry::{Catalogue, CommandRef, Manifest};
use fid_run::play::answer::OperatorStep;
use fid_run::{
    execute_run, open_run_target, BatchPlace, BindingSource, FinalOutcome, GateDecision, Live, Outcome, ProgramRef,
    Progress, RunBus, RunCtx, RunFlags, RunHost, RunOutcome, RunRecord, StepGate, StepInfo, StepKey, StepResult,
    MOTION_UNAVAILABLE, OPERATOR_UNAVAILABLE,
};
use fid_types::{Digest, SideEffect};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

/// Commits everything on the branch asked for; may refuse one step, or act during one.
#[derive(Default)]
struct Bus {
    heads: RefCell<BTreeMap<String, u8>>,
    steps: RefCell<Vec<Invocation>>,
    record: RefCell<Option<RunRecord>>,
    refuse: Option<usize>,
    /// Refuses an outcome that lists the steps, with this.
    refuse_list: Option<BusError>,
    /// The parameters of every try to write the outcome.
    outcomes: RefCell<Vec<CValue>>,
    during: Option<(usize, Rc<CancelSource>)>,
    known: BTreeSet<String>,
    /// What every step's result calls `made`.
    made: Option<String>,
    /// The stage every step's event says it wrote into.
    wrote: Option<String>,
}

fn hash(n: u8) -> EntryHash {
    EntryHash([n; 32])
}

impl RunBus for Bus {
    fn refused_file(&self) -> Option<(&'static str, String)> {
        None
    }
    fn working_branch(&self, _: &Principal) -> Result<String, BusError> {
        self.heads.borrow_mut().entry("main".into()).or_insert(1);
        Ok("main".into())
    }
    fn branch_head(&self, branch: &str) -> Result<Option<EntryHash>, BusError> {
        Ok(self.heads.borrow().get(branch).map(|n| hash(*n)))
    }
    fn run_record(&self, _: &str, _: Uuid7) -> Result<Option<RunRecord>, BusError> {
        Ok(self.record.borrow().clone())
    }
    fn known_identities(&self) -> Result<BTreeSet<String>, BusError> {
        Ok(self.known.clone())
    }
    fn execute(&self, _: &Principal, branch: &str, inv: &Invocation) -> Result<CommandResult, BusError> {
        let member = |k: &str| match &inv.params {
            CValue::Obj(o) => o.get(k).cloned(),
            _ => None,
        };
        match inv.command.name() {
            "project.create_run" => {
                *self.record.borrow_mut() = Some(RunRecord::from_value(&member("record").unwrap()).unwrap());
            }
            "project.finalise_run" => {
                self.outcomes.borrow_mut().push(inv.params.clone());
                if let Some(e) = self.refuse_list.clone().filter(|_| member("steps").is_some()) {
                    return Err(e);
                }
                let mut r = self.record.borrow_mut();
                let CValue::Obj(mut o) = r.as_ref().unwrap().to_value() else { panic!() };
                o.insert("outcome".into(), member("outcome").unwrap());
                *r = Some(RunRecord::from_value(&CValue::Obj(o)).unwrap());
            }
            name if name.starts_with("demo.") => {
                self.steps.borrow_mut().push(inv.clone());
                let n = self.steps.borrow().len();
                if let Some((_, source)) = self.during.as_ref().filter(|(at, _)| *at == n) {
                    source.cancel();
                }
                if self.refuse == Some(n) {
                    return Err(BusError::Policy(PolicyReason::ClassForbidden, Detail::new("no")));
                }
            }
            _ => {}
        }
        let mut heads = self.heads.borrow_mut();
        let next = heads.values().max().unwrap_or(&0) + 1;
        heads.insert(branch.into(), next);
        let made = self.made.iter().map(|m| ("made".to_owned(), CValue::Str(m.clone())));
        let result = Some(CValue::Obj(made.collect()));
        let wrote = self.wrote.iter().map(|stage| {
            let body = CValue::Obj(BTreeMap::from([("stage".into(), CValue::Str(stage.clone()))]));
            Event::new(EventType::new("PointSetCreated").unwrap(), body)
        });
        let events = wrote.filter(|_| inv.command.name().starts_with("demo.")).collect();
        Ok(CommandResult::Done { result, events, entry: Some(hash(next)), activity: None })
    }
}

#[derive(Default)]
struct Host {
    events: Vec<RunEvent>,
    stages: Vec<String>,
    shown: Vec<Live>,
    waits: usize,
    /// Released after this many waits.
    open_after: Option<(usize, Rc<Cell<bool>>)>,
    attended: bool,
}

impl RunHost for Host {
    fn event(&mut self, e: &RunEvent, p: Option<Progress>) {
        self.events.push(e.clone());
        self.stages.extend(p.map(|p| p.stage()));
    }
    fn show(&mut self, live: Live) {
        self.shown.push(live);
    }
    fn wait(&mut self, _: &str) {
        self.waits += 1;
        assert!(self.waits < 50, "the run waits for ever");
        if let Some((n, open)) = &self.open_after {
            open.set(self.waits >= *n);
        }
    }
    fn operator(&mut self, step: &mut OperatorStep<'_>) -> bool {
        if !self.attended {
            return false;
        }
        assert_eq!(step.descriptor().unwrap().prompt.as_str(), "Turn the part.");
        step.submit(&CValue::Obj(BTreeMap::new())).unwrap();
        true
    }
}

fn ten() -> Program {
    Program::parse(&read("fixtures/program/interp/ten.json")).unwrap()
}

fn id(n: usize) -> Uuid7 {
    ten().step_ids()[n - 1]
}

/// Runs `program` as a person's trial.
fn go(program: &Program, bus: &Bus, host: &mut Host, gates: Vec<Box<dyn StepGate>>, cancel: CancelToken) -> RunOutcome {
    let out = try_go(program, bus, host, gates, cancel).unwrap();
    assert_eq!(bus.record.borrow().as_ref().unwrap().outcome(), out.outcome.outcome(), "the outcome is recorded");
    out
}

fn try_go(
    program: &Program,
    bus: &Bus,
    host: &mut Host,
    gates: Vec<Box<dyn StepGate>>,
    cancel: CancelToken,
) -> Result<RunOutcome, fid_run::ExecError> {
    let w = World::new();
    let flags = RunFlags { trial: true, ..RunFlags::default() };
    let none = BindingSource::Binding(Binding::new());
    let plan = prepare(&w, ProgramRef::Draft(program), none, &w.alice, flags).unwrap();
    let target = open_run_target(bus, &plan, &w.alice).unwrap();
    let mut manifest = Manifest::from_json(&read("fixtures/manifest/prog-demo.json")).unwrap();
    let offset = manifest.commands.get_mut(&CommandRef { id: "demo.set_offset".into(), major: 2 }).unwrap();
    let text = |t: &str| fid_canon::parse(t.as_bytes()).unwrap();
    offset.result_schema = text(r#"{"type":"object","required":["made"],"properties":{"made":{"type":"string"}}}"#);
    offset.fs_effect = fid_registry::FsEffect::WriteRoot;
    let CValue::Obj(params) = &mut offset.params_schema else { panic!() };
    let Some(CValue::Obj(params)) = params.get_mut("properties") else { panic!() };
    params.insert("note".into(), text(r#"{"type":"string"}"#));
    params.insert("target".into(), text(r#"{"type":"string","path_like":true}"#));
    params.insert("layer".into(), text(r#"{"type":"string"}"#));
    let ctx = RunCtx {
        bus,
        program: &program.to_canonical().unwrap(),
        manifest: &manifest,
        manifest_digest: Digest::from_bytes([0; 32]),
        catalogue: Arc::new(Catalogue::from_json(&read("fixtures/program/types/catalogue.json")).unwrap()),
        gates,
        cancel,
        stage: "0190eeee-0000-5000-8000-000000000001".into(),
        batch: Some(BatchPlace { batch_id: id(1), row: 4, count: 12 }),
        host,
    };
    execute_run(&plan, &target, ctx)
}

fn sent(bus: &Bus) -> usize {
    bus.steps.borrow().len()
}

/// AC-2, REQ-009, REQ-010: every step start is published with its place, every step reaches the
/// gates, and steps go out as steps of the program with a key of their own.
#[test]
fn a_run_publishes_progress_and_succeeds() {
    let (bus, mut host) = (Bus::default(), Host::default());
    let log = Log::default();
    let gate = Box::new(Gate { log: Rc::clone(&log), ..Gate::default() });
    let out = go(&ten(), &bus, &mut host, vec![gate], CancelToken::never());
    assert_eq!((out.outcome, out.steps_run, &out.error), (FinalOutcome::Succeeded, 10, &None));
    let stages: Vec<_> = (1..=10).map(|n| format!("step {n}/10 {}", id(n))).collect();
    assert_eq!(host.stages, stages);
    assert_eq!(host.events.len(), 21);
    assert!(host.events.iter().all(|e| e.run_id == out.run_id));
    let mut want: Vec<_> = (0..10).flat_map(|_| ["before", "after"]).collect();
    want.push("end");
    assert_eq!(*log.borrow(), want);
    let steps = bus.steps.borrow();
    let keys: std::collections::BTreeSet<_> = steps.iter().map(|i| i.idempotency_key.clone().unwrap()).collect();
    assert_eq!(keys.len(), 10);
    let step = steps[3].program_step.as_ref().unwrap();
    assert_eq!((&step.program, &step.step), (&ten().program_id.to_string(), &id(4).to_string()));
}

/// [`ten`] with step 5 replaced.
fn with_step_5(kind: StepKind) -> Program {
    let mut p = ten();
    p.main[4].kind = kind;
    p
}

fn invoke(command: &str, args: &[(&str, &str)]) -> StepKind {
    let args = args.iter().map(|(k, v)| (k.to_string(), Arg::Literal(fid_canon::parse(v.as_bytes()).unwrap())));
    StepKind::Invoke { command: command.into(), major: 1, args: args.collect(), bind: None }
}

fn motion() -> Program {
    with_step_5(invoke("demo.move_axis", &[("axis", "\"z\""), ("distance", r#"{"unit":"mm","value":"1"}"#)]))
}

type Log = Rc<RefCell<Vec<&'static str>>>;

/// Holds step `at` until `open`, or stops it; stops or allows the end.
#[derive(Default)]
struct Gate {
    log: Log,
    at: Option<Uuid7>,
    open: Rc<Cell<bool>>,
    stop: bool,
    end: Option<&'static str>,
    motion: bool,
}

impl StepGate for Gate {
    fn before_step(&self, key: &StepKey, _: &StepInfo) -> GateDecision {
        self.log.borrow_mut().push("before");
        if Some(key.step_id) != self.at || self.open.get() {
            return GateDecision::Allow;
        }
        if self.stop {
            GateDecision::Stop("gate_x", CValue::Null)
        } else {
            GateDecision::Hold("closed".into())
        }
    }
    fn after_step(&mut self, _: &StepKey, r: &StepResult) {
        assert!(r.command.is_some());
        self.log.borrow_mut().push("after");
    }
    fn handles_motion(&self) -> bool {
        self.motion
    }
    fn before_end(&self) -> GateDecision {
        self.log.borrow_mut().push("end");
        self.end.map_or(GateDecision::Allow, |code| GateDecision::Stop(code, CValue::Null))
    }
}

fn failure(out: &RunOutcome) -> (&str, Option<Uuid7>) {
    assert_eq!(out.outcome, FinalOutcome::Failed);
    (out.error.as_ref().unwrap().0.as_str(), out.failed_step.as_ref().map(|s| s.step_id))
}

/// AC-4 and REQ-005: without a gate for motion, and with a gate that is not one, no M1 command
/// leaves the run. A gate that handles motion still has to allow the step.
#[test]
fn a_step_that_moves_a_machine_needs_a_motion_gate() {
    let other = || Box::new(Gate { open: Rc::new(Cell::new(true)), ..Gate::default() }) as Box<dyn StepGate>;
    for gates in [vec![], vec![other()]] {
        let bus = Bus::default();
        let out = go(&motion(), &bus, &mut Host::default(), gates, CancelToken::never());
        assert_eq!((failure(&out), sent(&bus)), ((MOTION_UNAVAILABLE, Some(id(5))), 4));
    }
    let approval = |stop, open| {
        let open = Rc::new(Cell::new(open));
        vec![Box::new(Gate { at: Some(id(5)), motion: true, stop, open, ..Gate::default() }) as Box<dyn StepGate>]
    };
    let bus = Bus::default();
    let out = go(&motion(), &bus, &mut Host::default(), approval(true, false), CancelToken::never());
    assert_eq!((failure(&out), sent(&bus)), (("gate_x", Some(id(5))), 4));
    let bus = Bus::default();
    let out = go(&motion(), &bus, &mut Host::default(), approval(false, true), CancelToken::never());
    assert_eq!((out.outcome, sent(&bus)), (FinalOutcome::Succeeded, 10));
    // The class comes from the manifest, never from the gate.
    let manifest = Manifest::from_json(&read("fixtures/manifest/prog-demo.json")).unwrap();
    assert!(manifest.commands.values().any(|d| d.id == "demo.move_axis" && d.side_effect == SideEffect::M1));
}

/// REQ-003, REQ-004: a held step runs once its gate opens; a cancelled hold never does.
#[test]
fn a_held_run_waits_for_its_gate_or_its_cancellation() {
    let open = Rc::new(Cell::new(false));
    let gate = |open: &Rc<Cell<bool>>| -> Vec<Box<dyn StepGate>> {
        vec![Box::new(Gate { at: Some(id(3)), open: Rc::clone(open), ..Gate::default() })]
    };
    let mut host = Host { open_after: Some((3, Rc::clone(&open))), ..Host::default() };
    let bus = Bus::default();
    let out = go(&ten(), &bus, &mut host, gate(&open), CancelToken::never());
    assert_eq!((out.outcome, host.waits, sent(&bus)), (FinalOutcome::Succeeded, 3, 10));

    let source = Rc::new(CancelSource::new());
    let token = source.token();
    let bus = Bus { during: Some((2, source)), ..Bus::default() };
    let out = go(&ten(), &bus, &mut Host::default(), gate(&Rc::default()), token);
    assert_eq!((out.outcome, sent(&bus)), (FinalOutcome::Cancelled, 2));
}

/// AC-5: steps 1 to 4 stay, no step 5 is sent, the outcome is `cancelled`.
#[test]
fn a_run_cancelled_while_step_4_runs() {
    let source = Rc::new(CancelSource::new());
    let token = source.token();
    let bus = Bus { during: Some((4, source)), ..Bus::default() };
    let out = go(&ten(), &bus, &mut Host::default(), Vec::new(), token);
    assert_eq!((out.outcome, sent(&bus), out.steps_run), (FinalOutcome::Cancelled, 4, 4));
    assert_eq!(bus.record.borrow().as_ref().unwrap().outcome(), Outcome::Cancelled);
}

/// REQ-008, REQ-010: a refused step and a gate that refuses the end both fail the run.
#[test]
fn a_refused_step_and_a_refused_end_fail_the_run() {
    let bus = Bus { refuse: Some(6), ..Bus::default() };
    let out = go(&ten(), &bus, &mut Host::default(), Vec::new(), CancelToken::never());
    assert_eq!((failure(&out), out.steps_run), (("policy/class_forbidden", Some(id(6))), 5));
    let gate = Box::new(Gate { end: Some("not_yet"), ..Gate::default() });
    let out = go(&ten(), &Bus::default(), &mut Host::default(), vec![gate], CancelToken::never());
    assert_eq!((failure(&out), out.steps_run), (("not_yet", None), 10));
}

/// An operator step stops a run nobody attends, and is answered by the host otherwise.
#[test]
fn an_operator_step_needs_an_operator() {
    let notice = fid_canon::parse(br#"{"format":"operator-v1","prompt":"Turn the part.","fields":[]}"#).unwrap();
    let CValue::Obj(descriptor) = notice else { panic!() };
    let p = with_step_5(StepKind::Operator { descriptor });
    let bus = Bus::default();
    let out = go(&p, &bus, &mut Host::default(), Vec::new(), CancelToken::never());
    assert_eq!((failure(&out), sent(&bus)), ((OPERATOR_UNAVAILABLE, Some(id(5))), 4));
    let mut host = Host { attended: true, ..Host::default() };
    let bus = Bus::default();
    let out = go(&p, &bus, &mut host, Vec::new(), CancelToken::never());
    assert_eq!((out.outcome, sent(&bus)), (FinalOutcome::Succeeded, 9));
}

/// D-080: the check cannot see what an expression names, so the run looks at what it sends. An
/// element that was there before the run stops it, unless the program shares it or an entry holds
/// the same content.
#[test]
fn a_step_never_gets_an_element_the_run_did_not_make() {
    let old = "0190aaaa-0000-7000-8000-000000000001".to_owned();
    let new = "0190bbbb-0000-7000-8000-000000000001".to_owned();
    let digest = format!("sha256:{}", "ab".repeat(32));
    let mut p = ten();
    let StepKind::Invoke { bind, .. } = &mut p.main[0].kind else { panic!() };
    *bind = Some("a".into());
    let StepKind::Invoke { args, .. } = &mut p.main[1].kind else { panic!() };
    args.insert("note".into(), Arg::Expr("a.made".into()));
    let run = |p: &Program, made: &str| {
        let known = [old.clone(), digest.clone()].into();
        let bus = Bus { known, made: Some(made.into()), ..Bus::default() };
        let out = go(p, &bus, &mut Host::default(), Vec::new(), CancelToken::never());
        (sent(&bus), out)
    };
    for made in [&new, &digest, "free text"] {
        let (sent, out) = run(&p, made);
        assert_eq!((out.outcome, sent), (FinalOutcome::Succeeded, 10), "{made}");
    }
    for made in [old.clone(), old.replace('-', ""), format!("scan-{old}")] {
        let (sent, out) = run(&p, &made);
        assert_eq!((failure(&out), sent), (("foreign_element", Some(id(2))), 1), "{made}");
    }
    // A layer may be named by its name, which must then be shared too.
    let StepKind::Invoke { args, .. } = &mut p.main[1].kind else { panic!() };
    args.insert("layer".into(), args["note"].clone());
    let (sent, out) = run(&p, "Old layer");
    assert_eq!((failure(&out), sent), (("foreign_element", Some(id(2))), 1));
    let shared = ["Old layer", old.as_str()].map(|t| CValue::Str(t.into())).to_vec();
    p.meta.insert("shared_elements".into(), CValue::Arr(shared));
    for made in ["Old layer", old.as_str()] {
        assert_eq!(run(&p, made).1.outcome, FinalOutcome::Succeeded);
    }
}

/// D-099: the run puts its ID into the file a step writes, and stops at a step that wrote into
/// another stage than its own.
#[test]
fn a_run_names_its_files_and_keeps_to_its_stage() {
    let mut p = ten();
    let StepKind::Invoke { args, .. } = &mut p.main[1].kind else { panic!() };
    args.insert("target".into(), Arg::Literal(CValue::Str("root:w/a-{run}.dfq".into())));
    args.insert("note".into(), Arg::Literal(CValue::Str("{run}".into())));
    let bus = Bus::default();
    let out = go(&p, &bus, &mut Host::default(), Vec::new(), CancelToken::never());
    assert_eq!(out.outcome, FinalOutcome::Succeeded);
    let CValue::Obj(sent) = bus.steps.borrow()[1].params.clone() else { panic!() };
    assert_eq!(sent["target"], CValue::Str(format!("root:w/a-{}.dfq", out.run_id)));
    assert_eq!(sent["note"], CValue::Str("{run}".into()), "only a written file");
    let StepKind::Invoke { args, .. } = &mut p.main[1].kind else { panic!() };
    args.insert("target".into(), Arg::Literal(CValue::Str("root:w/{serial}.dfq".into())));
    let bus = Bus::default();
    let out = go(&p, &bus, &mut Host::default(), Vec::new(), CancelToken::never());
    assert_eq!((failure(&out), steps_of(&bus)), (("serial_missing", Some(id(2))), 1));

    let bus = Bus { wrote: Some("0190aaaa-0000-7000-8000-000000000001".into()), ..Bus::default() };
    let out = go(&ten(), &bus, &mut Host::default(), Vec::new(), CancelToken::never());
    assert_eq!((failure(&out), steps_of(&bus)), (("stage_read_only", Some(id(1))), 1));
}

fn steps_of(bus: &Bus) -> usize {
    sent(bus)
}

/// D-109: whatever is wrong with the list of steps, the run gets its outcome, and says why there is none.
#[test]
fn an_outcome_is_written_without_its_list_if_need_be() {
    let member = |v: &CValue, k: &str| match v {
        CValue::Obj(o) => o.get(k).cloned(),
        _ => None,
    };
    for e in [
        BusError::Precondition(PreconditionReason::False, Detail::new("steps_mismatch: x")),
        BusError::Validation(ValidationReason::InputLimit, Detail::new("too large")),
    ] {
        let why = e.detail().as_untrusted_str().to_owned();
        let bus = Bus { refuse_list: Some(e), ..Bus::default() };
        let out = go(&ten(), &bus, &mut Host::default(), vec![], CancelToken::never());
        assert_eq!((out.outcome, out.steps_missing.as_deref()), (FinalOutcome::Succeeded, Some(why.as_str())));
        let tries = bus.outcomes.borrow();
        assert_eq!(tries.len(), 2);
        assert_eq!(member(&tries[1], "steps_missing"), Some(CValue::Str(why)));
        assert_eq!((member(&tries[1], "steps"), member(&tries[1], "outcome")), (None, member(&tries[0], "outcome")));
    }
    // With a good list there is one try, and nothing is missing.
    let bus = Bus::default();
    let out = go(&ten(), &bus, &mut Host::default(), vec![], CancelToken::never());
    assert_eq!((out.steps_missing, bus.outcomes.borrow().len()), (None, 1));
}

/// A step whose command wrote an entry and that failed after it has the entry in its row.
#[test]
fn a_step_that_failed_after_its_entry_names_it() {
    let bus = Bus { wrote: Some("0190eeee-0000-5000-8000-000000000002".into()), ..Bus::default() };
    let out = go(&ten(), &bus, &mut Host::default(), vec![], CancelToken::never());
    assert_eq!(failure(&out).0, "stage_read_only");
    let outcomes = bus.outcomes.borrow();
    let CValue::Obj(o) = &outcomes[0] else { panic!() };
    let CValue::Arr(rows) = &o["steps"] else { panic!() };
    let [CValue::Obj(row)] = rows.as_slice() else { panic!("{rows:?}") };
    assert!(matches!(&row["entry"], CValue::Str(s) if s.starts_with("sha256:")), "{row:?}");
    assert_eq!(row["result"], CValue::Null);
}

/// AUTO.RUN.PLAY.STATE: a screen is told the run with its plan, each step with what comes next and what
/// became of it, and the end; a run that did not succeed says why in words, also in its outcome.
#[test]
fn a_screen_beside_the_run_is_told_everything() {
    let (bus, mut host) = (Bus::default(), Host::default());
    let out = go(&ten(), &bus, &mut host, vec![], CancelToken::never());
    let [Live::Run(run), steps @ .., Live::Ended(end)] = host.shown.as_slice() else { panic!("{:?}", host.shown) };
    assert_eq!((run.run_id, run.trial, run.program_version, run.steps.len()), (out.run_id, true, None, 10));
    assert_eq!(run.batch.map(|b| (b.row, b.count)), Some((4, 12)));
    assert!(run.steps.iter().all(|s| !s.title.is_empty() && s.title != "Unknown command" && !s.moves));
    assert_eq!(steps.len(), 20);
    for (i, pair) in steps.chunks(2).enumerate() {
        let [Live::Step(now), Live::Done(done)] = pair else { panic!("{pair:?}") };
        assert_eq!((now.index, done.index), (i + 1, i + 1));
        assert_eq!(now.ahead.next.first().map(|n| n.index), (i < 9).then_some(i + 2));
        assert!(done.entry.is_some() && done.failed.is_none());
    }
    assert_eq!((end.outcome, end.steps_run, &end.why), (Outcome::Succeeded, 10, &None));
    let CValue::Obj(sent) = bus.outcomes.borrow()[0].clone() else { panic!() };
    assert!(!sent.contains_key("failure"));

    let (bus, mut host) = (Bus::default(), Host::default());
    go(&motion(), &bus, &mut host, vec![], CancelToken::never());
    let Some(Live::Run(run)) = host.shown.first() else { panic!() };
    assert!(run.steps[4].moves);
    let [.., Live::Done(done), Live::Ended(end)] = host.shown.as_slice() else { panic!() };
    assert_eq!((done.index, done.entry, end.failed_index), (5, None, Some(5)));
    assert_eq!(done.failed, end.why);
    let why = end.why.as_ref().unwrap();
    assert!(why.code == MOTION_UNAVAILABLE && why.text.starts_with("The step would move a machine"), "{why:?}");
    let CValue::Obj(sent) = bus.outcomes.borrow()[0].clone() else { panic!() };
    let CValue::Obj(failure) = &sent["failure"] else { panic!() };
    assert_eq!(failure["code"], CValue::Str(MOTION_UNAVAILABLE.into()));
    assert_eq!(failure["step"], CValue::Str(id(5).to_string()));
    assert_eq!(failure["text"], CValue::Str(why.text.clone()));

    let source = Rc::new(CancelSource::new());
    let token = source.token();
    let (bus, mut host) = (Bus { during: Some((4, source)), ..Bus::default() }, Host::default());
    go(&ten(), &bus, &mut host, vec![], token);
    let [.., Live::Done(done), Live::Ended(end)] = host.shown.as_slice() else { panic!() };
    assert_eq!((done.index, done.failed.is_none(), end.outcome), (4, true, Outcome::Cancelled));
    assert_eq!(end.why.as_ref().unwrap().code, "cancelled");
    let CValue::Obj(sent) = bus.outcomes.borrow()[0].clone() else { panic!() };
    assert!(!sent.contains_key("failure"), "a cancelled run did not fail");
}

/// A run that fails before its first step is told, too: the run, then its end.
#[test]
fn a_run_that_never_began_ends_on_the_screen() {
    let mut p = ten();
    p.meta.insert("shared_elements".into(), CValue::Str("no list".into()));
    let (bus, mut host) = (Bus::default(), Host::default());
    let out = go(&p, &bus, &mut host, vec![], CancelToken::never());
    assert_eq!((failure(&out).1, sent(&bus)), (None, 0));
    let [Live::Run(_), Live::Ended(end)] = host.shown.as_slice() else { panic!("{:?}", host.shown) };
    assert_eq!((end.outcome, end.failed_index), (Outcome::Failed, None));
    assert!(end.why.is_some());
}

/// The project cannot take the outcome: the caller gets the error, and the screen an end without one.
#[test]
fn a_run_whose_outcome_cannot_be_written_ends_on_the_screen() {
    let bus = Bus {
        refuse_list: Some(BusError::Internal(InternalReason::Storage, Detail::new("the disk is full"))),
        ..Bus::default()
    };
    let mut host = Host::default();
    let e = try_go(&ten(), &bus, &mut host, vec![], CancelToken::never()).unwrap_err();
    assert!(matches!(e, fid_run::ExecError::Bus(BusError::Internal(..))), "{e}");
    let Some(Live::Ended(end)) = host.shown.last() else { panic!("{:?}", host.shown.last()) };
    assert_eq!((end.outcome, end.steps_run), (Outcome::Pending, 10));
    assert!(end.why.as_ref().unwrap().text.contains("the disk is full"));
}
