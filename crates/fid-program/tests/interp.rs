//! Acceptance criteria of spec nodes AUTO.PROG.INTERP.ENGINE, .CALL and .OPIN. Programs and the
//! expected invocation sequence come from `fixtures/program/interp/make_fixtures.py`, whose
//! trace is written by hand; no expected value here is taken from the interpreter.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::handler::{CancelSource, CancelToken};
use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_program::expr::eval::V;
use fid_program::interp::call::{self, ArgValue, RunScope, TrackedBus};
use fid_program::interp::engine::{RunEventKind, SharedCatalogue, Variable};
use fid_program::interp::{
    idempotency_key, HookDecision, Interpreter, Invocation, OperatorInputError, Ports, RunArgs, RunEnd, RunEvent,
    RunHandle, RunInput, RunJournal, RunState, StartError, StepBus, StepHook, StepInfo, StepKey, StepOutcome,
    StepReply, Stop,
};
use fid_program::{
    answer_from_json, binding_from_json, validate, Binding, Kind, OperatorDescriptor, Program, StepKind, Uuid7,
    ValidAnswer, Value,
};
use fid_registry::{Catalogue, CommandRef, Factor, KindInfo, Manifest, QuantityCatalogue};
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, ManualClock, SendError};
use fid_surface::{Envelope, Outcome};
use fid_types::Digest;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn bytes(rel: &str) -> Vec<u8> {
    std::fs::read(root().join(rel)).unwrap()
}

fn json(rel: &str) -> CValue {
    parse(&bytes(rel)).unwrap()
}

fn catalogue() -> Catalogue {
    Catalogue::from_json(&bytes("program/types/catalogue.json")).unwrap()
}

fn manifest() -> Manifest {
    Manifest::from_json(&bytes("manifest/prog-demo.json")).unwrap()
}

fn person(id: &str) -> PrincipalRef {
    PrincipalRef { kind: PrincipalKind::Human, id: PrincipalId::new(id).unwrap() }
}

fn scope() -> RunScope {
    let run_id = Uuid7::parse("0190d000-0000-7000-8000-0000000000aa").unwrap();
    RunScope { run_id, principal: person("uid:7"), branch: format!("run/{run_id}") }
}

fn sid(group: u32, n: u32) -> Uuid7 {
    Uuid7::parse(&format!("0190d000-0000-7000-8000-{group:04x}{n:08x}")).unwrap()
}

struct Setup {
    program: Vec<u8>,
    manifest: Manifest,
    catalogue: SharedCatalogue,
    binding: Binding,
    hooks: Vec<Box<dyn StepHook>>,
    cancel: CancelToken,
    recorded: Option<BTreeMap<StepKey, CValue>>,
}

fn setup(rel: &str) -> Setup {
    Setup {
        program: bytes(rel),
        manifest: manifest(),
        catalogue: Arc::new(catalogue()),
        binding: Binding::new(),
        hooks: Vec::new(),
        cancel: CancelToken::never(),
        recorded: None,
    }
}

impl Setup {
    fn start(self) -> Result<RunHandle, StartError> {
        Interpreter::start(RunArgs {
            program: &self.program,
            manifest: &self.manifest,
            manifest_digest: Digest::from_bytes([0; 32]),
            catalogue: self.catalogue,
            binding: &self.binding,
            scope: scope(),
            hooks: self.hooks,
            cancel: self.cancel,
            recorded_inputs: self.recorded,
        })
    }
}

/// Answers from a script, then `committed` with an empty result; logs every submission.
#[derive(Default)]
struct FakeBus {
    log: Vec<Invocation>,
    script: VecDeque<StepReply>,
    /// Called with the 1-based number of each submission while it "runs".
    during: Option<Box<dyn FnMut(usize)>>,
}

impl FakeBus {
    fn scripted(replies: impl IntoIterator<Item = StepReply>) -> FakeBus {
        FakeBus { script: replies.into_iter().collect(), ..FakeBus::default() }
    }

    fn sequence(&self) -> Vec<u8> {
        to_canonical_bytes(&CValue::Arr(self.log.iter().map(Invocation::to_value).collect())).unwrap()
    }
}

impl StepBus for FakeBus {
    fn submit(&mut self, inv: &Invocation) -> StepReply {
        self.log.push(inv.clone());
        if let Some(f) = &mut self.during {
            f(self.log.len());
        }
        self.script.pop_front().unwrap_or(done(CValue::Obj(BTreeMap::new())))
    }
}

fn done(result: CValue) -> StepReply {
    StepReply::Committed { entry: Some("sha256:e".into()), result, events: Vec::new() }
}

fn drive(run: &mut RunHandle, bus: &mut dyn StepBus, events: &mut Vec<RunEvent>) -> RunState {
    run.run(&mut Ports { bus, events: &mut |e| events.push(e.clone()) })
}

fn kinds(events: &[RunEvent]) -> Vec<&'static str> {
    events.iter().map(|e| e.kind.as_str()).collect()
}

fn loops() -> (Setup, FakeBus) {
    let mut s = setup("program/interp/loops-calls.json");
    s.binding = binding_from_json(&bytes("program/interp/default.json")).unwrap();
    let CValue::Arr(results) = json("program/interp/fake-results.json") else { panic!("results") };
    (s, FakeBus::scripted(results.into_iter().map(done)))
}

// ------------------------------------------------------------------ ENGINE

#[test]
fn engine_ac1_the_invocation_sequence_is_the_traced_one_twice() {
    let expected = bytes("program/interp/expected-invocations.json");
    for _ in 0..2 {
        let (s, mut bus) = loops();
        let mut run = s.start().unwrap();
        let mut events = Vec::new();
        assert_eq!(drive(&mut run, &mut bus, &mut events), RunState::Ended(RunEnd::Completed));
        assert_eq!(String::from_utf8(bus.sequence()).unwrap(), String::from_utf8(expected.clone()).unwrap());
        assert_eq!(events.last().unwrap().kind, RunEventKind::Ended);
        let started = kinds(&events).iter().filter(|k| **k == "started").count();
        let finished = kinds(&events).iter().filter(|k| **k == "finished").count();
        assert_eq!((started, finished), (run.executed().len(), run.executed().len()));
        // Every dynamic execution has its own key, so no two calls share an idempotency key.
        let keys: std::collections::BTreeSet<_> = bus.log.iter().map(|i| i.idem_key).collect();
        assert_eq!(keys.len(), bus.log.len());
    }
}

#[test]
fn engine_ac2_iteration_limit_after_exactly_three_bodies() {
    let mut run = setup("program/interp/endless.json").start().unwrap();
    let (mut bus, mut events) = (FakeBus::default(), Vec::new());
    let at = StepKey::top(sid(2, 1));
    let end = RunEnd::Stopped("iteration_limit".into(), at.clone());
    assert_eq!(drive(&mut run, &mut bus, &mut events), RunState::Ended(end));
    assert_eq!(bus.log.len(), 3);
    let last = events.last().unwrap();
    assert_eq!((last.kind.as_str(), last.step.as_ref()), ("stopped", Some(&at)));
    // An ended run stays ended and runs nothing.
    drive(&mut run, &mut bus, &mut events);
    assert_eq!(bus.log.len(), 3);
}

#[test]
fn engine_ac3_depth_limit_without_a_65th_call() {
    let mut run = setup("program/interp/recurse.json").start().unwrap();
    let (mut bus, mut events) = (FakeBus::default(), Vec::new());
    let RunState::Ended(RunEnd::Stopped(code, at)) = drive(&mut run, &mut bus, &mut events) else { panic!() };
    assert_eq!((code.as_str(), at.step_id), ("depth_limit", sid(3, 3)));
    // Each of the 64 frames ran its read; the 65th was never entered.
    assert_eq!(bus.log.len(), 64);
    assert_eq!(run.call_stack().len(), 65);
    assert_eq!(events.last().unwrap().kind.as_str(), "stopped");
}

type Seen = Rc<RefCell<Vec<String>>>;

/// Answers `at` with `decision` and logs what it is asked.
struct Gate {
    name: &'static str,
    at: Uuid7,
    decision: HookDecision,
    seen: Seen,
}

impl StepHook for Gate {
    fn before_step(&mut self, key: &StepKey, info: &StepInfo) -> HookDecision {
        let class = info.class.map_or("-", |c| c.as_str());
        let command = info.command.as_ref().map_or("-", |c| c.as_str());
        self.seen.borrow_mut().push(format!("{} before {command} {class}", self.name));
        if key.step_id == self.at {
            self.decision.clone()
        } else {
            HookDecision::Allow
        }
    }

    fn after_step(&mut self, _key: &StepKey, _result: &CValue) {
        self.seen.borrow_mut().push(format!("{} after", self.name));
    }
}

fn gate(name: &'static str, at: Uuid7, decision: HookDecision, seen: &Seen) -> Box<dyn StepHook> {
    Box::new(Gate { name, at, decision, seen: Rc::clone(seen) })
}

#[test]
fn engine_ac4_hold_then_release_and_stop() {
    let seen = Seen::default();
    let mut s = setup("program/interp/ten.json");
    s.hooks = vec![
        gate("a", sid(4, 2), HookDecision::Hold("wait".into()), &seen),
        gate("b", sid(4, 4), HookDecision::Stop(Stop::new("gate_x", "no")), &seen),
    ];
    let mut run = s.start().unwrap();
    let (mut bus, mut events) = (FakeBus::default(), Vec::new());
    assert!(!run.release(), "nothing is held yet");
    let held = RunState::Held { key: StepKey::top(sid(4, 2)), reason: "wait".into() };
    assert_eq!(drive(&mut run, &mut bus, &mut events), held);
    // Running on without a release does nothing, however long the host waits.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(drive(&mut run, &mut bus, &mut events), held);
    assert_eq!(bus.log.len(), 1);
    assert!(run.release());
    let end = RunEnd::Stopped("gate_x".into(), StepKey::top(sid(4, 4)));
    assert_eq!(drive(&mut run, &mut bus, &mut events), RunState::Ended(end));
    // Step 2 ran once after the release; step 4 never ran.
    let ran: Vec<_> = bus.log.iter().map(|i| i.step.step_id).collect();
    assert_eq!(ran, [sid(4, 1), sid(4, 2), sid(4, 3)]);
    let w = "demo.set_offset@2 W2";
    let step =
        |n: usize| [format!("a before {w}"), format!("b before {w}"), "a after".into(), "b after".into()][..n].to_vec();
    // Hook order, and the released hook is not asked again.
    assert_eq!(*seen.borrow(), [step(4), step(4), step(4), step(2)].concat());
    assert_eq!(kinds(&events).iter().filter(|k| **k == "held").count(), 1);
    assert_eq!(events.last().unwrap().kind.as_str(), "stopped");
}

#[test]
fn engine_ac5_a_program_that_fails_its_check_does_not_start() {
    let e = setup("program/interp/unknown.json").start().unwrap_err();
    assert_eq!(e.code(), "program_check_failed");
    let StartError::CheckFailed(r) = e else { panic!() };
    assert!(r.diagnostics.iter().any(|d| d.code == "unknown_command"));
    // A binding error refuses the start too.
    let (mut s, _) = loops();
    s.binding.remove("tol");
    assert_eq!(s.start().unwrap_err().code(), "binding_invalid");
}

#[test]
fn engine_ac6_cancellation_lets_the_current_step_finish() {
    let source = Rc::new(CancelSource::new());
    let mut s = setup("program/interp/ten.json");
    s.cancel = source.token();
    let mut run = s.start().unwrap();
    let cancel = Rc::clone(&source);
    let mut bus = FakeBus {
        during: Some(Box::new(move |n| {
            if n == 3 {
                cancel.cancel();
            }
        })),
        ..FakeBus::default()
    };
    let mut events = Vec::new();
    assert_eq!(drive(&mut run, &mut bus, &mut events), RunState::Ended(RunEnd::Cancelled));
    assert_eq!(bus.log.len(), 3);
    assert_eq!(run.executed().len(), 3);
    assert_eq!(events.last().unwrap().kind, RunEventKind::Ended);
}

#[test]
fn engine_cancels_a_held_run_and_a_waiting_run() {
    let source = CancelSource::new();
    let mut s = setup("program/interp/ten.json");
    s.cancel = source.token();
    s.hooks = vec![gate("a", sid(4, 1), HookDecision::Hold("wait".into()), &Seen::default())];
    let mut run = s.start().unwrap();
    let (mut bus, mut events) = (FakeBus::default(), Vec::new());
    assert!(matches!(drive(&mut run, &mut bus, &mut events), RunState::Held { .. }));
    source.cancel();
    assert_eq!(drive(&mut run, &mut bus, &mut events), RunState::Ended(RunEnd::Cancelled));
    assert!(bus.log.is_empty());
}

/// A program from steps written as JSON, with `variables`.
fn inline(main: &str, variables: &str) -> Setup {
    let text = format!(
        r#"{{"format":"fid-program","format_version":1,"main":{main},"meta":{{"title":"t"}},"params":[],"program_id":"{}","subroutines":[],"variables":{variables}}}"#,
        sid(9, 0)
    );
    let mut s = setup("program/interp/ten.json");
    s.program = to_canonical_bytes(&parse(text.as_bytes()).unwrap()).unwrap();
    s
}

fn assign(n: u32, var: &str, expr: &str) -> String {
    format!(r#"{{"kind":"assign","step_id":"{}","var":"{var}","expr":"{expr}"}}"#, sid(9, n))
}

fn text_of<'a>(run: &'a RunHandle, name: &str) -> &'a V {
    run.variable(name).and_then(Variable::value).unwrap().v()
}

/// Counted loops include their last value, run down for a negative step, and may be empty; an
/// inner loop starts afresh in every round of the outer one.
#[test]
fn engine_loop_rules() {
    let body = |inner: &str| format!("[{inner}]");
    let looped = |n: u32, var: &str, from: &str, to: &str, step: &str, inner: &str| {
        format!(
            r#"{{"kind":"loop","step_id":"{}","mode":"counted","var":"{var}","from":"{from}","to":"{to}","step":"{step}","max_iterations":9,"body":{}}}"#,
            sid(9, n),
            body(inner)
        )
    };
    let inner = looped(3, "j", "3", "1", "-1", &assign(4, "s", "s * 10 + j"));
    let main = format!(
        "[{},{},{}]",
        assign(1, "s", "0"),
        looped(2, "i", "1", "2", "1", &inner),
        looped(5, "k", "2", "1", "1", &assign(6, "s", "-1"))
    );
    let mut run = inline(&main, r#"[{"name":"s","type":"int"}]"#).start().unwrap();
    let mut events = Vec::new();
    assert_eq!(drive(&mut run, &mut FakeBus::default(), &mut events), RunState::Ended(RunEnd::Completed));
    assert_eq!(text_of(&run, "s"), &V::Int(321_321));

    let main = format!("[{}]", looped(1, "i", "1", "2", "0", &assign(2, "s", "1")));
    let mut run = inline(&main, r#"[{"name":"s","type":"int"}]"#).start().unwrap();
    let RunState::Ended(RunEnd::Failed(code, _)) = drive(&mut run, &mut FakeBus::default(), &mut events) else {
        panic!()
    };
    assert_eq!(code, "bad_loop_step");
}

#[test]
fn engine_reads_before_assignment_and_evaluation_errors_fail_the_run() {
    for (main, code) in [
        (format!("[{}]", assign(1, "s", "s + 1")), "unbound_variable"),
        (format!("[{},{}]", assign(1, "s", "0"), assign(2, "s", "floor(1 / s)")), "eval_error"),
    ] {
        let mut run = inline(&main, r#"[{"name":"s","type":"int"}]"#).start().unwrap();
        let mut events = Vec::new();
        let RunState::Ended(RunEnd::Failed(c, _)) = drive(&mut run, &mut FakeBus::default(), &mut events) else {
            panic!("{code}")
        };
        assert_eq!(c, code);
        assert_eq!(events.last().unwrap().kind.as_str(), "stopped");
    }
}

/// REQ-ENGINE-007: every value of the context is `not_of_record`.
#[test]
fn engine_values_are_not_of_record() {
    let (s, mut bus) = loops();
    let mut run = s.start().unwrap();
    let mut events = Vec::new();
    for _ in 0..3 {
        run.step(&mut Ports { bus: &mut bus, events: &mut |e| events.push(e.clone()) });
    }
    let vars = run.variables();
    assert_eq!(vars.len(), 5);
    assert!(vars.values().filter_map(|v| v.value()).all(Value::not_of_record));
    assert!(vars.values().all(|v| v.of_record().is_empty()));
}

// ------------------------------------------------------------------ CALL

fn offset_call(step: &StepKey) -> Invocation {
    let m = manifest();
    let def = &m.commands[&CommandRef { id: "demo.set_offset".into(), major: 1 }];
    let offset = Value::dec("0.250", Some("mm")).unwrap();
    let args = BTreeMap::from([("offset".to_string(), ArgValue::Computed(offset))]);
    call::prepare(&scope(), def, step, args, &catalogue()).unwrap()
}

#[test]
fn call_ac1_principal_branch_and_derived_key() {
    let step = StepKey { step_id: sid(9, 1), iteration_path: vec![2] };
    let mut bus = FakeBus::default();
    assert!(matches!(call::perform(&mut bus, &offset_call(&step)), StepOutcome::Done { .. }));
    let got = &bus.log[0];
    assert_eq!((&got.principal, got.branch.as_str()), (&person("uid:7"), scope().branch.as_str()));
    assert_eq!(to_canonical_bytes(&got.args).unwrap(), br#"{"offset":{"unit":"mm","value":"0.250"}}"#);
    // H(R, S, [2]) written out: the domain text, both IDs, one path number.
    let mut b = b"fid-prog-idem".to_vec();
    b.extend_from_slice(scope().run_id.as_bytes());
    b.extend_from_slice(step.step_id.as_bytes());
    b.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 2]);
    assert_eq!(got.idem_key, digest_bytes(&b).0);
    assert_eq!(offset_call(&step).idem_key, got.idem_key);
    let other = StepKey { step_id: step.step_id, iteration_path: vec![3] };
    assert_ne!(idempotency_key(scope().run_id, &other), got.idem_key);
}

#[test]
fn call_ac2_no_computed_value_for_a_value_of_record() {
    let m = manifest();
    let def = &m.commands[&CommandRef { id: "report.set_nominal".into(), major: 1 }];
    let nominal = ArgValue::Computed(Value::dec("12.7", Some("mm")).unwrap());
    let args = |a| {
        BTreeMap::from([("characteristic".into(), ArgValue::Literal(CValue::Str("c".into()))), ("nominal".into(), a)])
    };
    let e = call::prepare(&scope(), def, &StepKey::top(sid(9, 1)), args(nominal), &catalogue()).unwrap_err();
    assert_eq!(e.code, "expression_value_of_record");
    let authored = parse(br#"{"unit":"mm","value":"12.7"}"#).unwrap();
    assert!(
        call::prepare(&scope(), def, &StepKey::top(sid(9, 1)), args(ArgValue::Literal(authored)), &catalogue()).is_ok()
    );
}

#[test]
fn call_ac3_and_req5_a_filed_request_and_a_refusal_stop_the_run() {
    for (reply, code, failed) in [
        (StepReply::RequestFiled { request_id: "Q1".into() }, "request_filed", false),
        (StepReply::Failed { code: "policy_refused".into(), detail: CValue::Null }, "policy_refused", true),
    ] {
        let mut run = setup("program/interp/ten.json").start().unwrap();
        let (mut bus, mut events) = (FakeBus::scripted([reply]), Vec::new());
        let RunState::Ended(end) = drive(&mut run, &mut bus, &mut events) else { panic!() };
        assert_eq!(end.stop(), Some((code, &StepKey::top(sid(4, 1)))));
        assert_eq!(matches!(end, RunEnd::Failed(..)), failed);
        assert_eq!(bus.log.len(), 1);
        let RunEventKind::Stopped { detail, .. } = &events.last().unwrap().kind else { panic!() };
        if !failed {
            assert_eq!(to_canonical_bytes(detail).unwrap(), br#"{"request_id":"Q1"}"#);
        }
    }
}

#[test]
fn call_ac4_not_run_is_resent_once_and_no_reply_never() {
    let not_run = || StepReply::NotRun { reason: "not_sent".into() };
    let step = StepKey::top(sid(9, 1));
    let mut bus = FakeBus::scripted([not_run(), done(CValue::Null)]);
    assert!(matches!(call::perform(&mut bus, &offset_call(&step)), StepOutcome::Done { .. }));
    assert_eq!(bus.log.len(), 2);
    assert_eq!(bus.log[0], bus.log[1]);

    let stopped = |script: Vec<StepReply>| {
        let mut bus = FakeBus::scripted(script);
        let StepOutcome::Stop(s) = call::perform(&mut bus, &offset_call(&step)) else { panic!() };
        (s.code, to_canonical_bytes(&s.detail).unwrap(), bus.log.len())
    };
    let lost = StepReply::NoReply { job_id: Some("J1".into()) };
    assert_eq!(stopped(vec![lost.clone()]), ("no_reply".into(), br#"{"job_id":"J1"}"#.to_vec(), 1));
    assert_eq!(stopped(vec![not_run(), lost]).2, 2);
    assert_eq!(stopped(vec![not_run(), not_run()]).0, "not_run");
}

#[test]
fn call_ac5_only_marked_result_fields_are_of_record() {
    let mut s = setup("program/interp/ten.json");
    let key = CommandRef { id: "demo.measure".into(), major: 1 };
    let def = s.manifest.commands.get_mut(&key).unwrap();
    def.result_schema = parse(
        br#"{"type":"object","required":["name","value"],"properties":{"value":{"type":"number","x-quantity":"length","x-unit":"m","value_of_record":true},"name":{"type":"string"}}}"#,
    )
    .unwrap();
    let main = format!(
        r#"[{{"kind":"invoke","step_id":"{}","command":"demo.measure","major":1,"args":{{"feature":{{"literal":"f"}},"samples":{{"literal":1}}}},"bind":"m"}},{{"kind":"comment","step_id":"{}","text":"x"}}]"#,
        sid(9, 1),
        sid(9, 2)
    );
    s.program = inline(&main, "[]").program;
    let mut run = s.start().unwrap();
    let mut bus = FakeBus::scripted([done(parse(br#"{"name":"bore","value":0.0127}"#).unwrap())]);
    run.step(&mut Ports { bus: &mut bus, events: &mut |_| {} });
    let m = run.variable("m").unwrap();
    assert_eq!(m.of_record().iter().collect::<Vec<_>>(), ["value"]);
    let V::Record(f) = m.value().unwrap().v() else { panic!() };
    // A number in the canonical unit keeps its bits.
    assert_eq!(f["value"].v(), &V::Real(0.0127, Some(Kind::Named("length".into()))));
}

#[test]
fn a_result_that_is_not_of_its_schema_fails_the_run() {
    let (s, _) = loops();
    let mut run = s.start().unwrap();
    let mut bus = FakeBus::scripted([done(parse(br#"{"deviation":"big"}"#).unwrap())]);
    let RunState::Ended(RunEnd::Failed(code, _)) = drive(&mut run, &mut bus, &mut Vec::new()) else { panic!() };
    assert_eq!(code, "bad_value");
}

/// A surface transport: what it was sent, and one scripted behaviour per send.
struct Wire {
    sent: Rc<RefCell<Vec<BusRequest>>>,
    script: VecDeque<&'static str>,
    queue: VecDeque<BusEvent>,
}

impl BusTransport for Wire {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        self.sent.borrow_mut().push(r.clone());
        let job = fid_surface::jobs::uuid_v7(1, self.sent.borrow().len() as u128);
        match self.script.pop_front().unwrap() {
            "closed" => Err(SendError::NotSent),
            "refuse" => {
                let reason = "busy".to_string();
                self.queue.push_back(BusEvent::Refused { key: r.key, attempt: r.attempt, reason });
                Ok(())
            }
            "lose" => {
                self.queue.push_back(BusEvent::Accepted { key: r.key, job });
                Ok(())
            }
            _ => {
                self.queue.push_back(BusEvent::Accepted { key: r.key, job });
                let envelope = Box::new(Envelope {
                    journal_entry_hash: Some(format!("sha256:{}", "1".repeat(64))),
                    result: Some(CValue::Obj(BTreeMap::new())),
                    ..Envelope::bare(r.command.as_str(), Outcome::Committed)
                });
                self.queue.push_back(BusEvent::Finished { key: r.key, job, envelope });
                Ok(())
            }
        }
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.queue.pop_front()
    }
}

/// CALL AC-4 through the real tracker, which classifies from evidence.
#[test]
fn call_through_the_surface_tracker() {
    let inv = offset_call(&StepKey::top(sid(9, 1)));
    let go = |script: &[&'static str]| {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let wire = Wire { sent: Rc::clone(&sent), script: script.iter().copied().collect(), queue: VecDeque::new() };
        let clock = ManualClock::new();
        let tick = clock.clone();
        let idle = Box::new(move || tick.advance(Duration::from_secs(1)));
        let mut bus = TrackedBus::new(wire, clock, Duration::from_secs(3), idle);
        let out = call::perform(&mut bus, &inv);
        let keys: Vec<_> = sent.borrow().iter().map(|r| r.key).collect();
        (out, keys)
    };
    for first in ["closed", "refuse"] {
        let (out, keys) = go(&[first, "commit"]);
        let StepOutcome::Done { entry: Some(_), .. } = out else { panic!("{first}: {out:?}") };
        assert_eq!(keys, [call::wire_key(&inv.idem_key); 2]);
    }
    let (out, keys) = go(&["lose"]);
    let StepOutcome::Stop(s) = out else { panic!() };
    assert_eq!((s.code.as_str(), keys.len()), ("no_reply", 1));
    let CValue::Obj(d) = s.detail else { panic!() };
    assert!(matches!(&d["job_id"], CValue::Str(_)));
}

const OLD: &str = "0190aaaa-0000-7000-8000-000000000001";
const NEW: &str = "0190bbbb-0000-7000-8000-000000000001";
const NOMINAL: &str = "0190cccc-0000-7000-8000-000000000001";

/// `demo.measure` on `feature`, a JSON argument.
fn measure(n: u32, feature: &str) -> String {
    format!(
        r#"{{"kind":"invoke","step_id":"{}","command":"demo.measure","major":1,"args":{{"feature":{feature},"samples":{{"literal":1}}}}}}"#,
        sid(9, n)
    )
}

fn literal(id: &str) -> String {
    format!(r#"{{"literal":"{id}"}}"#)
}

/// A program whose step 1 makes what was `OLD`: the second of the two elements of its first event.
/// `NOMINAL` is shared.
fn linked(main: &[String], subroutines: &str) -> Setup {
    let link = format!(
        r#""meta":{{"recorded_elements":{{"{OLD}":{{"counts":[1,2],"event":"import.mesh@1","path":"/0/body/made/1","step":"{}"}}}},"shared_elements":["{NOMINAL}"],"#,
        sid(9, 1)
    );
    let mut s = inline(&format!("[{}]", main.join(",")), "[]");
    let text = String::from_utf8(s.program).unwrap().replace(r#""meta":{"#, &link);
    let text = text.replace(r#""subroutines":[]"#, &format!(r#""subroutines":{subroutines}"#));
    s.program = to_canonical_bytes(&parse(text.as_bytes()).unwrap()).unwrap();
    s.manifest.commands.get_mut(&CommandRef { id: "demo.calibrate".into(), major: 1 }).unwrap().params_schema =
        parse(br#"{"type":"object","additionalProperties":false,"properties":{"probe":{"type":"object"}}}"#).unwrap();
    s
}

fn imported(event: &str, made: &[&str]) -> StepReply {
    let made = made.iter().map(|m| CValue::Str((*m).into())).collect();
    let body = CValue::Obj(BTreeMap::from([("made".into(), CValue::Arr(made))]));
    let event = CValue::Obj(BTreeMap::from([("body".into(), body), ("type".into(), CValue::Str(event.into()))]));
    StepReply::Committed { entry: None, result: CValue::Obj(BTreeMap::new()), events: vec![event] }
}

/// D-080: a recorded element ID in a literal, however deep, is the element of this run at the same
/// place of the same step's events; a shared one stays.
#[test]
fn recorded_elements_are_relinked() {
    let nested = format!(
        r#"{{"kind":"invoke","step_id":"{}","command":"demo.calibrate","major":1,"args":{{"probe":{{"literal":{{"a":["{OLD}","{NOMINAL}"]}}}}}}}}"#,
        sid(9, 4)
    );
    let main = [measure(1, r#"{"literal":"f"}"#), measure(2, &literal(OLD)), measure(3, &literal(NOMINAL)), nested];
    let mut run = linked(&main, "[]").start().unwrap();
    let mut bus = FakeBus::scripted([imported("import.mesh@1", &["x", NEW])]);
    assert_eq!(drive(&mut run, &mut bus, &mut Vec::new()), RunState::Ended(RunEnd::Completed));
    let args: Vec<_> =
        bus.log.iter().map(|i| String::from_utf8(to_canonical_bytes(&i.args).unwrap()).unwrap()).collect();
    assert_eq!(
        args,
        [
            r#"{"feature":"f","samples":1}"#.to_owned(),
            format!(r#"{{"feature":"{NEW}","samples":1}}"#),
            format!(r#"{{"feature":"{NOMINAL}","samples":1}}"#),
            format!(r#"{{"probe":{{"a":["{NEW}","{NOMINAL}"]}}}}"#),
        ]
    );
}

/// A step that gives another number of elements, another event or no identity stops the run there.
#[test]
fn an_entry_of_another_shape_stops_the_run() {
    let other = "0190bbbb-0000-7000-8000-000000000002";
    for reply in [
        imported("import.mesh@1", &["x", NEW, other]),
        imported("import.mesh@1", &[NEW]),
        imported("import.cloud@1", &["x", NEW]),
        imported("import.mesh@1", &["x", "no identity"]),
        done(CValue::Obj(BTreeMap::new())),
    ] {
        let mut run = linked(&[measure(1, r#"{"literal":"f"}"#), measure(2, &literal(OLD))], "[]").start().unwrap();
        let mut bus = FakeBus::scripted([reply]);
        let end = drive(&mut run, &mut bus, &mut Vec::new());
        let RunState::Ended(RunEnd::Failed(code, key)) = &end else { panic!("{end:?}") };
        assert_eq!((code.as_str(), key.step_id, bus.log.len()), ("element_unresolved", sid(9, 1), 1));
    }
}

/// The steps and codes of the errors of a program that must not start.
fn refused(s: Setup) -> Vec<(Option<Uuid7>, &'static str)> {
    let Err(StartError::CheckFailed(r)) = s.start() else { panic!("the program passed the check") };
    r.diagnostics.iter().filter(|d| d.severity == fid_program::Severity::Error).map(|d| (d.step_id, d.code)).collect()
}

/// Deleting the step that makes an element, moving it after a use, or putting it where it may not
/// run is a check error at the use.
#[test]
fn an_element_must_be_made_on_every_path_to_its_use() {
    let make = measure(1, r#"{"literal":"f"}"#);
    let user = |n| measure(n, &literal(OLD));
    let branch = |n: u32, then: &str, other: &str| {
        format!(
            r#"{{"kind":"if","step_id":"{}","branches":[{{"cond":"true","body":[{then}]}}],"else_body":[{other}]}}"#,
            sid(9, n)
        )
    };
    let looped = |n: u32, body: &str| {
        format!(
            r#"{{"kind":"loop","step_id":"{}","mode":"counted","var":"i","from":"1","to":"2","step":"1","max_iterations":9,"body":[{body}]}}"#,
            sid(9, n)
        )
    };
    let call = |n: u32, name: &str| {
        format!(r#"{{"kind":"call","step_id":"{}","subroutine":"{name}","args":{{}}}}"#, sid(9, n))
    };
    let sub = |name: &str, body: &str| format!(r#"[{{"name":"{name}","params":[],"body":[{body}]}}]"#);
    let late = |n| vec![(Some(sid(9, n)), "element_not_ready")];

    for (what, main, subs, at) in [
        ("deleted", vec![user(2)], "[]".to_owned(), 2),
        ("moved after its use", vec![user(2), make.clone()], "[]".into(), 2),
        ("in one branch", vec![branch(3, &make, ""), user(2)], "[]".into(), 2),
        ("in a loop", vec![looped(3, &make), user(2)], "[]".into(), 2),
        ("later in the loop", vec![looped(3, &format!("{},{make}", user(2)))], "[]".into(), 2),
        ("used by a call before it", vec![call(3, "s"), make.clone(), call(4, "s")], sub("s", &user(2)), 2),
        ("made by a later call", vec![user(2), call(3, "s")], sub("s", &make), 2),
    ] {
        assert_eq!(refused(linked(&main, &subs)), late(at), "{what}");
    }
    for (what, main, subs) in [
        ("before a branch", vec![make.clone(), branch(3, &user(2), &user(4))], "[]".to_owned()),
        ("before it in the loop", vec![looped(3, &format!("{make},{}", user(2)))], "[]".into()),
        ("made by a call", vec![call(3, "s"), user(2)], sub("s", &make)),
        ("used by calls after it", vec![make.clone(), call(3, "s"), call(4, "s")], sub("s", &user(2))),
    ] {
        assert!(linked(&main, &subs).start().is_ok(), "{what}");
    }
}

/// An identity nobody declared is an error wherever it is, and so is a linked one in a place no
/// link can replace. Malformed declarations are refused too.
#[test]
fn an_undeclared_element_is_a_check_error() {
    let make = measure(1, r#"{"literal":"f"}"#);
    let stranger = "0190dddd-0000-7000-8000-000000000001";
    let foreign = (Some(sid(9, 2)), "foreign_element");
    let digest = format!("sha256:{}", "ab".repeat(32));
    for feature in [
        literal(stranger),
        literal(&stranger.replace('-', "")),
        literal(&stranger.to_uppercase()),
        literal(&digest),
        literal(&format!("scan-{stranger}")),
        literal(&format!("a-{stranger}-b")),
        literal(&format!("mesh-{}", stranger.replace('-', ""))),
        literal(&format!("sha256-{}", "ab".repeat(32))),
        literal(&format!("scan {OLD}")),
        format!(r#"{{"expr":"\"{OLD}\""}}"#),
        format!(r#"{{"expr":"\"{stranger}\""}}"#),
    ] {
        assert!(refused(linked(&[make.clone(), measure(2, &feature)], "[]")).contains(&foreign), "{feature}");
    }
    // The world frame of every project is no element.
    let world = "0".repeat(32);
    assert!(linked(&[make.clone(), measure(2, &literal(&world))], "[]").start().is_ok());

    let with_meta = |from: &str, to: &str| {
        let mut s = linked(&[make.clone(), measure(2, &literal(OLD))], "[]");
        let text = String::from_utf8(s.program).unwrap();
        assert!(text.contains(from));
        s.program = to_canonical_bytes(&parse(text.replace(from, to).as_bytes()).unwrap()).unwrap();
        s
    };
    for (from, to) in [
        (r#""counts":[1,2],"#, ""),
        (r#""counts":[1,2]"#, r#""counts":[1,-2]"#),
        (r#""path":"/0"#, r#""path":"0"#),
        (NOMINAL, OLD),
        (NOMINAL, ""),
        (r#""shared_elements":["#, r#""shared_elements":[1,"#),
    ] {
        assert_eq!(refused(with_meta(from, to)), [(None, "bad_links")], "{from} -> {to}");
    }
}

/// A layer may be found by its name. The name must be shared or given by a step that certainly ran
/// and makes a layer; one that makes something else gives no layer's name.
#[test]
fn a_name_must_be_given_by_the_program_or_shared() {
    let named = |n: u32, command: &str, arg: &str| {
        format!(
            r#"{{"kind":"invoke","step_id":"{}","command":"{command}","major":1,"args":{{"{arg}":{{"literal":"L"}}}}}}"#,
            sid(9, n)
        )
    };
    let program = |main: &[String]| {
        let mut s = linked(main, "[]");
        for (id, arg) in [("geo.create_layer", "name"), ("geo.create_group", "name"), ("geo.hide_layer", "layer")] {
            let mut def = s.manifest.commands[&CommandRef { id: "demo.measure".into(), major: 1 }].clone();
            def.id = id.into();
            let schema = format!(r#"{{"type":"object","properties":{{"{arg}":{{"type":"string"}}}}}}"#);
            def.params_schema = parse(schema.as_bytes()).unwrap();
            s.manifest.commands.insert(CommandRef { id: id.into(), major: 1 }, def);
        }
        s
    };
    let hide = named(2, "geo.hide_layer", "layer");
    let make = |command: &str| named(1, command, "name");
    assert_eq!(refused(program(std::slice::from_ref(&hide))), [(Some(sid(9, 2)), "foreign_element")]);
    assert_eq!(refused(program(&[make("geo.create_group"), hide.clone()])), [(Some(sid(9, 2)), "foreign_element")],);
    let late = [hide.clone(), make("geo.create_layer")];
    assert_eq!(refused(program(&late)), [(Some(sid(9, 2)), "element_not_ready")]);
    assert!(program(&[make("geo.create_layer"), hide.clone()]).start().is_ok());
    let mut s = program(&[hide]);
    s.program = String::from_utf8(s.program).unwrap().replace(NOMINAL, "L").into_bytes();
    assert!(s.start().is_ok());
}

/// The path analysis takes one round per kind of question, whatever the depth of the calls.
#[test]
fn a_long_chain_of_calls_is_checked() {
    let subs: Vec<String> = (0..3000)
        .map(|n| {
            let body = if n == 2999 {
                measure(3, &literal(OLD))
            } else {
                format!(r#"{{"kind":"call","step_id":"{}","subroutine":"s{:05}","args":{{}}}}"#, sid(8, n), n + 1)
            };
            format!(r#"{{"name":"s{n:05}","params":[],"body":[{body}]}}"#)
        })
        .collect();
    let call = format!(r#"{{"kind":"call","step_id":"{}","subroutine":"s00000","args":{{}}}}"#, sid(9, 2));
    let s = linked(&[measure(1, r#"{"literal":"f"}"#), call], &format!("[{}]", subs.join(",")));
    let r = fid_program::check::check_program(&s.program, &s.manifest, Digest::from_bytes([0; 32]), &catalogue());
    let codes: Vec<_> = r.diagnostics.iter().map(|d| d.code).collect();
    assert!(!codes.contains(&"element_not_ready") && !codes.contains(&"foreign_element"), "{codes:?}");
}

/// No run may manage programs, branches or the records of runs, so the check says so.
#[test]
fn a_command_no_run_may_issue_is_a_check_error() {
    for id in ["program.run", "script.run", "journal.undo", "project.finalise_run", "project.record_batch_run"] {
        let mut s = inline(&format!("[{}]", measure(1, r#"{"literal":"f"}"#).replace("demo.measure", id)), "[]");
        let mut def = s.manifest.commands[&CommandRef { id: "demo.measure".into(), major: 1 }].clone();
        def.id = id.into();
        s.manifest.commands.insert(CommandRef { id: id.into(), major: 1 }, def);
        assert_eq!(refused(s), [(Some(sid(9, 1)), "command_not_allowed")], "{id}");
    }
}

// ------------------------------------------------------------------ OPIN

/// The fixture catalogue with a temperature kind, which the real one does not have yet.
#[derive(Debug)]
struct WithTemperature(Catalogue, KindInfo);

impl QuantityCatalogue for WithTemperature {
    fn kind_names(&self) -> Vec<&str> {
        let mut v = self.0.kind_names();
        v.push("temperature");
        v.sort_unstable();
        v
    }
    fn kind(&self, name: &str) -> Option<&KindInfo> {
        if name == "temperature" {
            Some(&self.1)
        } else {
            self.0.kind(name)
        }
    }
    fn factor(&self, unit: &str) -> Option<Factor> {
        if unit == "°C" {
            self.0.factor("m")
        } else {
            self.0.factor(unit)
        }
    }
    fn digest(&self) -> Digest {
        self.0.digest()
    }
}

fn temp_check() -> Setup {
    let cat = catalogue();
    let mut unit = cat.kind("length").unwrap().units.iter().find(|u| u.symbol == "m").unwrap().clone();
    unit.symbol = "°C".into();
    let info = KindInfo { name: "temperature".into(), canonical: "°C".into(), units: vec![unit] };
    let mut s = setup("program/operator/temp-check-run.json");
    s.catalogue = Arc::new(WithTemperature(cat, info));
    s
}

#[derive(Default)]
struct FakeJournal {
    records: Vec<RunInput>,
    broken: bool,
}

impl RunJournal for FakeJournal {
    fn append_run_input(&mut self, input: &RunInput) -> Result<String, String> {
        if self.broken {
            return Err("disk full".into());
        }
        self.records.push(input.clone());
        Ok(format!("entry-{}", self.records.len()))
    }
}

fn descriptor(n: usize, cat: &dyn QuantityCatalogue) -> OperatorDescriptor {
    let p = Program::parse(&bytes("program/operator/temp-check-run.json")).unwrap();
    let StepKind::Operator { descriptor } = &p.main[n].kind else { panic!() };
    OperatorDescriptor::from_object(descriptor, cat).unwrap()
}

/// An answer that never saw the descriptor, as from a caller that skipped validation.
fn unchecked(json: &str) -> ValidAnswer {
    let cat = temp_check().catalogue;
    let mut d = descriptor(0, cat.as_ref());
    for f in &mut d.fields {
        (f.rules.min, f.rules.max) = (None, None);
    }
    validate(&d, &answer_from_json(json.as_bytes()).unwrap()).unwrap()
}

const T1: fn() -> StepKey = || StepKey::top(sid(7, 1));

#[test]
fn opin_ac1_to_ac4() {
    let mut run = temp_check().start().unwrap();
    let (mut bus, mut events, mut journal) = (FakeBus::default(), Vec::new(), FakeJournal::default());
    let good = unchecked(r#"{"temp":{"unit":"°C","value":"20.0"},"remark":"warm"}"#);
    // Before the run reaches the step nothing waits.
    let early = run.submit_operator_input(&T1(), &good, &person("op"), &mut journal);
    assert_eq!(early, Err(OperatorInputError::NotWaiting));
    // AC-1.
    for _ in 0..2 {
        assert_eq!(drive(&mut run, &mut bus, &mut events), RunState::Waiting { key: T1() });
    }
    let waits: Vec<_> = events.iter().filter(|e| e.kind.as_str() == "waiting_operator").collect();
    assert_eq!(waits.len(), 1);
    let RunEventKind::WaitingOperator { descriptor: CValue::Obj(d) } = &waits[0].kind else { panic!() };
    assert_eq!((&d["prompt"], waits[0].run_id), (&CValue::Str("Read the part temperature.".into()), scope().run_id));
    assert!(bus.log.is_empty());
    // AC-3 and AC-4: another step, an answer out of range, a journal that fails.
    let wrong = run.submit_operator_input(&StepKey::top(sid(7, 3)), &good, &person("op"), &mut journal);
    assert_eq!(wrong, Err(OperatorInputError::NotWaiting));
    let hot = unchecked(r#"{"temp":{"unit":"°C","value":"22.01"}}"#);
    let e = run.submit_operator_input(&T1(), &hot, &person("op"), &mut journal).unwrap_err();
    assert_eq!(e.code(), "answer_invalid");
    journal.broken = true;
    let e = run.submit_operator_input(&T1(), &good, &person("op"), &mut journal).unwrap_err();
    assert_eq!(e.code(), "journal_failed");
    assert!(run.variable("temp").unwrap().value().is_none(), "nothing is bound without a record");
    journal.broken = false;
    assert!(journal.records.is_empty());
    assert_eq!(run.state(), RunState::Waiting { key: T1() });
    // AC-2.
    let entry = run.submit_operator_input(&T1(), &good, &person("op"), &mut journal).unwrap();
    assert_eq!(entry, "entry-1");
    let record = to_canonical_bytes(&journal.records[0].to_value()).unwrap();
    let want = format!(
        r#"{{"answer":{{"remark":"warm","temp":{{"unit":"°C","value":"20.0"}}}},"iteration_path":[],"principal":{{"id":"op","kind":"human"}},"run_id":"{}","step_id":"{}"}}"#,
        scope().run_id,
        sid(7, 1)
    );
    assert_eq!(String::from_utf8(record).unwrap(), want);
    // AC-3: accepted already.
    let again = run.submit_operator_input(&T1(), &good, &person("op"), &mut journal);
    assert_eq!((again, journal.records.len()), (Err(OperatorInputError::NotWaiting), 1));
    assert!(run.variable("remark").unwrap().untrusted());
    assert!(!run.variable("temp").unwrap().untrusted());
    // The next step sees the values; the notice at the end waits for its acknowledgement.
    let last = StepKey::top(sid(7, 3));
    assert_eq!(drive(&mut run, &mut bus, &mut events), RunState::Waiting { key: last.clone() });
    let CValue::Obj(args) = &bus.log[0].args else { panic!() };
    assert_eq!(args["note"], CValue::Str("20.0 °C warm".into()));
    run.submit_operator_input(&last, &ValidAnswer::default(), &person("op"), &mut journal).unwrap();
    assert_eq!(drive(&mut run, &mut bus, &mut events), RunState::Ended(RunEnd::Completed));
}

#[test]
fn opin_ac5_replay_takes_the_recorded_answers() {
    let live = |recorded: Option<BTreeMap<StepKey, CValue>>| {
        let mut s = temp_check();
        s.recorded = recorded;
        let mut run = s.start().unwrap();
        let (mut bus, mut events, mut journal) = (FakeBus::default(), Vec::new(), FakeJournal::default());
        loop {
            match drive(&mut run, &mut bus, &mut events) {
                RunState::Waiting { key } => {
                    let a = if key == T1() {
                        unchecked(r#"{"temp":{"unit":"°C","value":"20.0"},"remark":"warm"}"#)
                    } else {
                        ValidAnswer::default()
                    };
                    run.submit_operator_input(&key, &a, &person("op"), &mut journal).unwrap();
                }
                RunState::Ended(e) => return (e, bus.sequence(), events, journal, run),
                other => panic!("{other:?}"),
            }
        }
    };
    let (end, sequence, _, journal, first) = live(None);
    assert_eq!(end, RunEnd::Completed);
    let recorded: BTreeMap<_, _> = journal.records.iter().map(|r| (r.step.clone(), r.answer.clone())).collect();
    let (end, again, events, journal, replayed) = live(Some(recorded.clone()));
    assert_eq!((end, again), (RunEnd::Completed, sequence));
    assert!(!kinds(&events).contains(&"waiting_operator"));
    assert!(journal.records.is_empty());
    assert_eq!(first.variables(), replayed.variables());
    // A record that is missing stops the replay instead of asking anyone.
    let short = BTreeMap::from([(T1(), recorded[&T1()].clone())]);
    let (end, ..) = live(Some(short));
    assert_eq!(end.stop().unwrap().0, "replay_input_missing");
}

#[test]
fn opin_a_variable_that_cannot_hold_the_answer_stops_before_asking() {
    let mut s = temp_check();
    let text = String::from_utf8(s.program)
        .unwrap()
        .replace("quantity<temperature>", "bool")
        .replace(r#"{"expr":"format(\"{} {}\", temp, remark)"}"#, r#"{"literal":"x"}"#);
    s.program = text.into_bytes();
    let mut run = s.start().unwrap();
    let mut events = Vec::new();
    let RunState::Ended(end) = drive(&mut run, &mut FakeBus::default(), &mut events) else { panic!() };
    assert_eq!(end.stop().unwrap().0, "operator_variable_type");
    assert!(!kinds(&events).contains(&"waiting_operator"));
}
