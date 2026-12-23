//! One run from its plan to its outcome (spec node `AUTO.RUN.EXEC.CMD`): [`execute_run`].
//!
//! The host prepares the plan ([`crate::prepare_run`]) and opens the run's branch
//! ([`crate::open_run_target`]). [`execute_run`] then starts the interpreter under the run's
//! principal, sends every step through [`RunTarget::commit`], asks the gates before each
//! `invoke` and operator step, and writes the run's outcome once with [`crate::finalise`].
//!
//! **Gates** (REQ-003 to -005, -010). [`RetargetGuard`] is always first, then the host's gates in
//! order; the first `Stop` or `Hold` decides. While a gate holds the run, the host's
//! [`RunHost::wait`] is called and the whole chain is asked again, until it allows the step, stops
//! the run or the run is cancelled. A step whose command moves a machine (class M1) runs only if
//! some gate says it handles motion ([`StepGate::handles_motion`]) and allows the step; with no
//! such gate the run stops with `motion_unavailable`. This crate holds none: the approval at the
//! station is `AUTO.RUN.EXEC.APPR`'s, and an approval is always a separate human act.
//!
//! **Elements** (decision D-080). A program is checked to name only elements it makes itself or
//! declares as shared, but an expression can still compute one. So every step's final arguments are
//! checked again: an identity must be shared, bound by the caller, given by the operator, at
//! the place a link of the program names, or new in what this run's own entries and reads returned. Any other stops the run with `foreign_element`:
//! it may be the part the program was recorded on.
//!
//! **Stage and files** (decision D-099). Every step's final arguments are checked and completed: a
//! command that does not keep to the active stage is not sent (`not_stage_bound`), the recorded
//! stage becomes the run's own, an import into another one is `stage_read_only`, and `{run}` and
//! `{serial}` are replaced in the files a command writes.
//!
//! **Operator steps.** [`RunHost::operator`] is asked for the answer, whoever runs the program (decision
//! D-072); a host without an operator stops the run with `operator_unavailable`.
//!
//! **Outcome** (REQ-007, REQ-008). `succeeded` when `main` ended and every gate's `before_end`
//! allows it, `cancelled` when the token was set, `failed` otherwise, with the step and the code.
//! If writing the outcome fails, the run keeps its committed steps and stays `pending`, and the
//! error says so.
//!
//! Every event of the run reaches the host with the run's ID, step ID and iteration path
//! (REQ-009), and each step start with the step's place in the program (REQ-006): the fraction is
//! `(index - 1) / count`, by document position, so it moves back when a loop starts again.

use super::branch::{finalise_with, ExecError, FinalOutcome, Known, RunBus, RunTarget, UnrecordedFile};
use super::retarget::{GateDecision, RetargetGuard, StepGate, StepInfo, StepKey, StepResult};
use crate::inputs::FromInput;
use crate::play::answer::OperatorStep;
use crate::play::live::{BatchPlace, Live, Route, RunClosed, RunInfo, StepDone, StepNow};
use crate::play::said::{refusal, said, Said};
use crate::prepare::RunPlan;
use crate::recalc::{told, Calculated, ALGORITHM_CHANGED};
use crate::record::{Note, Outcome, RunRecord, SameFile};
use crate::steps::{listable, SentStep};
use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{CancelToken, Event};
use fid_bus::{CommandResult, Invocation};
use fid_canon::CValue;
use fid_journal::stream::ProgramStepRef;
use fid_program::given::Inputs;
use fid_program::interp::call::{Invocation as StepInvocation, RunScope};
use fid_program::interp::engine::{RunEventKind, SharedCatalogue};
use fid_program::interp::links::{identities, is_identity, texts, Elements, Link};
use fid_program::interp::{
    HookDecision, Interpreter, Ports, RunArgs, RunEnd, RunEvent, RunState, StartError, StepBus, StepHook, StepReply,
    Stop,
};
use fid_program::output::{other_name, resolve, takes_placeholder};
use fid_program::refs::{asked_names, elsewhere, given_name, naming, Name, BAD_LINKS, FOREIGN_ELEMENT};
use fid_program::stage::{
    computed_stages, is_stage_arg, unbound, Given, RecordedStage, ACTIVE, NOT_STAGE_BOUND, STAGE_READ_ONLY,
};
use fid_program::{Program, Uuid7};
use fid_registry::{CommandDef, CommandRef, Manifest};
use fid_types::{CommandId, Digest, SideEffect};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

/// The stop code of an M1 step no gate handles (REQ-005).
pub const MOTION_UNAVAILABLE: &str = "motion_unavailable";
/// The stop code of an operator step on a host without an operator.
pub const OPERATOR_UNAVAILABLE: &str = "operator_unavailable";

/// Where a step is in the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// 1-based position of the step in document order.
    pub index: usize,
    pub count: usize,
    pub step: Uuid7,
}

impl Progress {
    /// `step <index>/<count> <step ID>`.
    pub fn stage(&self) -> String {
        format!("step {}/{} {}", self.index, self.count, self.step)
    }
}

/// What the process that runs a program does for it.
pub trait RunHost {
    /// An event of the run, with the step's place at a `started` event.
    fn event(&mut self, event: &RunEvent, progress: Option<Progress>);
    /// Called while a gate holds the run; the host sleeps or serves its other work here.
    fn wait(&mut self, reason: &str);
    /// Called while an operator step waits: the host submits an answer to `step`, or returns after
    /// a while without one to be called again. `false`: there is no operator.
    fn operator(&mut self, _step: &mut OperatorStep<'_>) -> bool {
        false
    }
    /// The steps the run sent, each with the entry it wrote. Called once, when its last step has ended.
    fn sent(&mut self, _steps: &[SentStep]) {}
    /// What a screen beside the run has to show ([`crate::play::live`]). It is the host's own: it may send
    /// it to another thread, and the run goes on when this returns.
    fn show(&mut self, _: Live) {}
}

/// What a run is executed with, besides its plan and target.
pub struct RunCtx<'a> {
    pub bus: &'a dyn RunBus,
    /// The canonical bytes of the program version the plan is for.
    pub program: &'a [u8],
    pub manifest: &'a Manifest,
    pub manifest_digest: Digest,
    pub catalogue: SharedCatalogue,
    /// The host's gates, after the re-target guard.
    pub gates: Vec<Box<dyn StepGate>>,
    pub cancel: CancelToken,
    /// The ID of the run's stage ([`crate::run_stage`]).
    pub stage: String,
    /// The row of a batch that the run is for.
    pub batch: Option<BatchPlace>,
    pub host: &'a mut dyn RunHost,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq)]
pub struct RunOutcome {
    pub run_id: Uuid7,
    pub outcome: FinalOutcome,
    /// The step a failed run stopped at; `None` when it stopped before its first step or at its
    /// end.
    pub failed_step: Option<StepKey>,
    /// The stop code and detail of a failed run.
    pub error: Option<(String, CValue)>,
    /// The steps that ran.
    pub steps_run: usize,
    /// What its steps read and its record does not name.
    pub unrecorded_files: Vec<UnrecordedFile>,
    /// The files of the run that were in the project before.
    pub same_files: Vec<SameFile>,
    /// What the steps left to say.
    pub notes: Vec<Note>,
    /// Why the outcome has no list of the steps, if it has none (decision D-109).
    pub steps_missing: Option<String>,
}

type Gates = Rc<RefCell<Vec<Box<dyn StepGate>>>>;

fn decide(gates: &Gates, key: &StepKey, info: &StepInfo) -> GateDecision {
    let gates = gates.borrow();
    for g in gates.iter() {
        match g.before_step(key, info) {
            GateDecision::Allow => {}
            other => return other,
        }
    }
    if info.class == Some(SideEffect::M1) && !gates.iter().any(|g| g.handles_motion()) {
        let text = "no motion approval gate is registered, so no step may move a machine";
        return GateDecision::Stop(MOTION_UNAVAILABLE, message(text));
    }
    GateDecision::Allow
}

fn message(text: &str) -> CValue {
    CValue::Obj(BTreeMap::from([("message".to_owned(), CValue::Str(text.to_owned()))]))
}

fn stop(code: &str, detail: CValue) -> Stop {
    Stop { code: code.to_owned(), detail }
}

/// The gate chain as the interpreter's one hook. It keeps the step it was last asked about, so
/// that [`execute_run`] can ask the chain again while it holds.
struct Chain {
    gates: Gates,
    asked: Rc<RefCell<Option<StepInfo>>>,
}

impl StepHook for Chain {
    fn before_step(&mut self, key: &StepKey, info: &StepInfo) -> HookDecision {
        *self.asked.borrow_mut() = Some(info.clone());
        match decide(&self.gates, key, info) {
            GateDecision::Allow => HookDecision::Allow,
            GateDecision::Stop(code, detail) => HookDecision::Stop(stop(code, detail)),
            GateDecision::Hold(reason) => HookDecision::Hold(reason),
        }
    }

    fn after_step(&mut self, key: &StepKey, result: &CValue) {
        let command = self.asked.borrow().as_ref().and_then(|i| i.command.clone());
        let result = StepResult { command, output: result.clone() };
        for g in self.gates.borrow_mut().iter_mut() {
            g.after_step(key, &result);
        }
    }
}

/// The run's target as the interpreter's bus.
struct TargetBus<'a> {
    bus: &'a dyn RunBus,
    target: &'a RunTarget,
    manifest: &'a Manifest,
    program: String,
    elements: Own,
    stage: OwnStage,
    /// The steps sent so far (decision D-109).
    sent: Vec<SentStep>,
    /// The inputs that reach each argument of each step.
    reaching: BTreeMap<Uuid7, BTreeMap<String, Inputs>>,
    /// The elements that came from one.
    from_inputs: BTreeSet<FromInput>,
    /// What the steps calculated with, and what is known of them from the runs before.
    calculated: Calculated,
    last: Option<&'a Calculated>,
    place: &'a BTreeMap<Uuid7, usize>,
    /// How many elements and which calculations the journal has; `None` before the first note.
    noted: Option<(usize, Calculated)>,
    /// The entry of the last of them, for who watches.
    wrote: Rc<RefCell<Option<(StepKey, Digest)>>>,
}

/// An input of the run has changed since it started.
pub const INPUT_CHANGED: &str = "input_changed";
/// A shared file has changed since the program was made, or since the run started.
pub const SHARED_FILE_CHANGED: &str = "shared_file_changed";

/// The stage of the run and what else stands for something of the run (decision D-099).
struct OwnStage {
    id: String,
    recorded: Option<RecordedStage>,
    run: String,
    serial: Option<String>,
    /// The names that the run gives its files instead of their own ([`RunRecord::other_names`]).
    other: Option<BTreeMap<String, String>>,
    /// The steps' arguments that an expression computes: only these can hold what the caller gave.
    computed: BTreeSet<(Uuid7, String)>,
}

impl OwnStage {
    /// The arguments with the run's stage for the recorded one, and the run and the serial in the
    /// files the command writes. `Err` holds the code and the message of a step no run sends.
    fn args(
        &self,
        step: Uuid7,
        command: &str,
        def: Option<&CommandDef>,
        args: &CValue,
        asked: &BTreeSet<String>,
    ) -> Result<CValue, (&'static str, String)> {
        let CValue::Obj(args) = args else { return Ok(args.clone()) };
        let given = |name: &str| args.get(name).map_or(Given::Missing, Given::Value);
        if let Some(why) = unbound(command, &given) {
            return Err((NOT_STAGE_BOUND, format!("{command}: {why}")));
        }
        let mut out = args.clone();
        for (name, v) in &mut out {
            let mine = matches!(v, CValue::Str(s) if *s == self.id);
            let elsewhere = elsewhere(command, name, v, self.recorded.as_ref()).filter(|_| !mine);
            let CValue::Str(s) = v else { continue };
            // A caller who names a stage means that one, and a run reads only what is shared.
            let computed = self.computed.contains(&(step, name.clone()));
            if is_stage_arg(name) && *s != ACTIVE && computed && asked.contains(s) {
                return Err((FOREIGN_ELEMENT, format!("{s:?} is a stage the program does not share")));
            }
            if let Some(code) = elsewhere {
                return Err((code, format!("{command} works in the run's own stage only")));
            }
            let recorded = is_stage_arg(name) && self.recorded.as_ref().is_some_and(|r| r.is(s));
            if recorded || (name == "stage" && *s == ACTIVE) {
                *s = self.id.clone();
            } else if let Some(def) = def.filter(|d| takes_placeholder(d, name)) {
                let other = self.other.as_ref().and_then(|_| other_name(def, name, s, &self.run));
                let file = resolve(other.as_deref().unwrap_or(s), &self.run, self.serial.as_deref());
                *s = file.ok_or(("serial_missing", format!("{name} names the serial, and the run has none")))?;
                // What an earlier step of this run wrote is under its other name too.
                let read = self.other.as_ref().filter(|_| other.is_none());
                if let Some(other) = read.and_then(|names| names.get(&crate::bus::plain(s))) {
                    s.clone_from(other);
                }
            }
        }
        Ok(CValue::Obj(out))
    }

    /// Whether an event says that it wrote into another stage.
    fn left(&self, events: &[CValue]) -> bool {
        let member = |v: &CValue, k: &str| if let CValue::Obj(o) = v { o.get(k).cloned() } else { None };
        events.iter().filter_map(|e| member(e, "body")).any(|body| {
            let stage = member(&body, "record").and_then(|r| member(&r, "stage")).or_else(|| member(&body, "stage"));
            matches!(stage, Some(CValue::Str(s)) if is_identity(&s) && s != self.id)
        })
    }
}

/// The elements a run may name (module docs), each as its digits alone: a frame and an element
/// write the same ID with and without dashes.
#[derive(Default)]
pub(crate) struct Own {
    allowed: BTreeSet<String>,
    before: BTreeSet<String>,
    links: BTreeMap<Uuid7, Vec<(String, Link)>>,
    shared: BTreeSet<String>,
    /// Names the program shares, or that the caller or the operator gave.
    given: BTreeSet<String>,
    /// The texts that the caller or the operator gave and the program does not share.
    asked: BTreeSet<String>,
    /// Names steps of this run gave.
    names: BTreeSet<Name>,
    /// What each input holds, by its name in [`FromInput::input`].
    inputs: BTreeMap<String, Digest>,
}

/// 32 digits as an ID is written.
fn dashes(digits: &str) -> String {
    let parts = [0..8, 8..12, 12..16, 16..20, 20..32].map(|r| digits.get(r).unwrap_or_default());
    parts.join("-")
}

/// The elements that an event lists as its outputs.
fn outputs_in(v: &CValue, out: &mut BTreeSet<String>) {
    let CValue::Obj(o) = v else { return };
    match o.get("project_outputs") {
        Some(CValue::Arr(rows)) => out.extend(rows.iter().filter_map(|row| match row {
            CValue::Obj(row) => match row.get("element") {
                Some(CValue::Str(id)) => Some(id.clone()),
                _ => None,
            },
            _ => None,
        })),
        _ => o.values().for_each(|v| outputs_in(v, out)),
    }
}

fn digits(id: &str) -> String {
    id.chars().filter(|c| *c != '-').collect()
}

fn named(v: &CValue) -> impl Iterator<Item = String> {
    let mut found = BTreeSet::new();
    identities(v, &mut found);
    found.into_iter()
}

impl Own {
    fn new(
        program: &Program,
        record: &RunRecord,
        stage: &String,
        before: &BTreeSet<String>,
    ) -> Result<Own, &'static str> {
        let elements = Elements::read(&program.meta)?;
        let mut own = Own {
            allowed: elements.shared.iter().chain([stage]).map(|i| digits(i)).collect(),
            before: before.iter().map(|i| digits(i)).collect(),
            links: elements.by_step(),
            shared: elements.shared.clone(),
            given: elements.shared,
            asked: BTreeSet::new(),
            names: BTreeSet::new(),
            inputs: BTreeMap::new(),
        };
        if let CValue::Obj(binding) = fid_program::binding_to_value(record.binding()) {
            let of = |name: &String, v: &CValue| match record.inputs().get(name) {
                Some(file) => Some(file.sha256),
                None => fid_canon::digest(v).ok().map(|d| Digest::from_bytes(d.0)),
            };
            own.inputs = binding.iter().filter_map(|(name, v)| Some((name.clone(), of(name, v)?))).collect();
        }
        // A variant gives values that were written with the program; only the files it leaves open are the run's.
        if record.variant().is_some() {
            own.inputs.retain(|name, _| record.inputs().contains_key(name));
        }
        if let CValue::Obj(r) = record.to_value() {
            r.get("binding").into_iter().for_each(|b| own.give(b));
        }
        Ok(own)
    }

    /// An operator entered `answer` at `step`.
    pub(crate) fn answered(&mut self, step: Uuid7, answer: &CValue) {
        self.give(answer);
        if let Ok(d) = fid_canon::digest(answer) {
            self.inputs.insert(format!("answer:{step}"), Digest::from_bytes(d.0));
        }
    }

    /// The elements that `events` made: what is named for the first time, and what the events of `step` name as made
    /// although it was there, since some commands name an element by what it is computed from. Asked before
    /// [`Own::entry`].
    fn fresh(&self, step: Uuid7, events: &[CValue]) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = events.iter().flat_map(named).collect();
        out.retain(|id| {
            let known = digits(id);
            !id.starts_with("sha256:") && !self.before.contains(&known) && !self.allowed.contains(&known)
        });
        out.extend(self.links.get(&step).into_iter().flatten().filter_map(|(_, l)| l.read(events)).map(str::to_owned));
        events.iter().for_each(|e| outputs_in(e, &mut out));
        // Some events write an ID without its dashes.
        let dashed = |id: String| fid_project::Uuid::parse(&dashes(&digits(&id))).map_or(id, |u| u.to_string());
        out.into_iter().map(dashed).collect()
    }

    /// A person or the caller named these.
    pub(crate) fn give(&mut self, v: &CValue) {
        self.allowed.extend(named(v).map(|i| digits(&i)));
        texts(v, &mut self.given);
        texts(v, &mut self.asked);
        self.asked.retain(|t| !self.shared.contains(t));
    }

    /// An entry of this run holds `v`, or a read returned it. An element that was there before is
    /// not made by naming it; the same content has the same digest, so an entry vouches for one.
    fn made(&mut self, v: &CValue, entry: bool) {
        for id in named(v) {
            if (entry && id.starts_with("sha256:")) || !self.before.contains(&digits(&id)) {
                self.allowed.insert(digits(&id));
            }
        }
    }

    /// The entry of `step` has these events. What a link finds there the step made, even if it is
    /// the same element again: some commands name an element by what it is computed from.
    fn entry(&mut self, step: Uuid7, events: &[CValue]) {
        let made = self.links.get(&step).into_iter().flatten().filter_map(|(_, l)| l.read(events));
        self.allowed.extend(made.map(digits));
        events.iter().for_each(|e| self.made(e, true));
    }

    fn foreign(&self, command: &str, args: &BTreeMap<String, CValue>, elements: &CValue) -> Option<String> {
        let unknown = |n: &Name| !self.given.contains(&n.1) && !self.names.contains(n);
        let name = args.iter().flat_map(|(k, v)| asked_names(command, k, v, None)).find(unknown);
        named(elements).find(|i| !self.allowed.contains(&digits(i))).or(name.map(|n| n.1))
    }
}

impl TargetBus<'_> {
    /// Whether the command only reads: such a call carries no idempotency key, and the bus refuses
    /// one that does.
    fn reads(&self, command: &CommandId) -> bool {
        let key = CommandRef { id: command.name().to_owned(), major: command.major() };
        self.manifest.commands.get(&key).is_some_and(|d| matches!(d.side_effect, SideEffect::R0 | SideEffect::R1))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl StepBus for TargetBus<'_> {
    fn submit(&mut self, step: &StepInvocation) -> StepReply {
        let mut entry = None;
        let reply = self.send(step, &mut entry);
        let result = match (&reply, entry) {
            (StepReply::Computed { result }, None) => fid_canon::digest(result).ok().map(|d| Digest::from_bytes(d.0)),
            _ => None,
        };
        *self.wrote.borrow_mut() = entry.map(|e| (step.step.clone(), e));
        self.sent.push(SentStep { key: step.step.clone(), entry, result });
        reply
    }
}

impl TargetBus<'_> {
    /// Before a step that makes a report the journal gets the elements that came from an input so far, as the report
    /// asks for them.
    fn note_inputs(&mut self, command: &str) -> Result<(), ExecError> {
        const REPORTS: [&str; 2] = ["report.apply_template", "report.generate_report"];
        let now = (self.from_inputs.len(), self.calculated.clone());
        if !REPORTS.contains(&command) || self.noted.as_ref() == Some(&now) {
            return Ok(());
        }
        self.target.record_inputs(self.bus, self.known())?;
        self.noted = Some(now);
        Ok(())
    }

    fn known(&self) -> Known {
        let rows: Vec<FromInput> = self.from_inputs.iter().cloned().collect();
        let changed = self.last.map(|last| crate::recalc::compare(last, &self.calculated, self.place));
        let note = changed.as_ref().and_then(told).map(|text| Note { code: ALGORITHM_CHANGED, text });
        Known { from_inputs: crate::inputs::member(&rows), calculated: Some(self.calculated.to_value()), note }
    }

    /// `step` wrote an entry with `events`: what it made came from the inputs that reached it.
    fn came(&mut self, step: &StepInvocation, events: &[CValue]) {
        let Some(args) = self.reaching.get(&step.step.step_id) else { return };
        let made = self.elements.fresh(step.step.step_id, events);
        for (parameter, inputs) in args {
            for (input, digest) in inputs.iter().filter_map(|i| Some((i, self.elements.inputs.get(i)?))) {
                self.from_inputs.extend(made.iter().map(|element| FromInput {
                    element: element.clone(),
                    step: step.step.step_id,
                    parameter: parameter.clone(),
                    input: input.clone(),
                    digest: *digest,
                }));
            }
        }
    }

    /// Sends a step; `wrote` is the entry it wrote, also when the reply is a failure.
    fn send(&mut self, step: &StepInvocation, wrote: &mut Option<Digest>) -> StepReply {
        let key = CommandRef { id: step.command.name().to_owned(), major: step.command.major() };
        let def = self.manifest.commands.get(&key);
        let sent = match self.stage.args(step.step.step_id, step.command.name(), def, &step.args, &self.elements.asked)
        {
            Ok(sent) => sent,
            Err((code, what)) => return StepReply::Failed { code: code.to_owned(), detail: message(&what) },
        };
        let empty = BTreeMap::new();
        let args = if let CValue::Obj(args) = &sent { args } else { &empty };
        let elements = def.map(|def| naming(def, args, None));
        let foreign = self.elements.foreign(step.command.name(), args, elements.as_ref().unwrap_or(&sent));
        if let Some(id) = foreign {
            let what = format!("{id} is neither made by this run nor shared, bound or answered");
            return StepReply::Failed { code: FOREIGN_ELEMENT.to_owned(), detail: message(&what) };
        }
        if let Err(e) = self.note_inputs(step.command.name()) {
            return StepReply::Failed { code: e.code().to_owned(), detail: message(&e.to_string()) };
        }
        let mut inv = Invocation::new(step.command.clone(), sent.clone());
        inv.idempotency_key = (!self.reads(&step.command)).then(|| hex(&step.idem_key));
        inv.program_step = Some(ProgramStepRef { program: self.program.clone(), step: step.step.step_id.to_string() });
        let done = self.target.commit(self.bus, &step.branch, &inv);
        if let Ok(CommandResult::Done { entry: Some(hash), .. }) = &done {
            *wrote = Some(Digest::from_bytes(hash.0));
        }
        // Whatever the command made of it, it did not get a file the run recorded.
        if let Some((code, what)) = self.bus.refused_file() {
            return StepReply::Failed { code: code.to_owned(), detail: message(&what) };
        }
        match done {
            Ok(CommandResult::Done { result, entry, events, .. }) => {
                let result = result.unwrap_or(CValue::Null);
                if entry.is_some() {
                    let name = |(k, v): (&String, &CValue)| given_name(step.command.name(), k, v);
                    self.elements.names.extend(args.iter().filter_map(name));
                }
                let event = |e: &Event| {
                    let kind = CValue::Str(e.type_id().as_str().to_owned());
                    CValue::Obj(BTreeMap::from([("body".to_owned(), e.body().clone()), ("type".to_owned(), kind)]))
                };
                let events: Vec<CValue> = events.iter().map(event).collect();
                if entry.is_some() {
                    self.came(step, &events);
                }
                if let Some(def) = def {
                    self.calculated.step(step.step.step_id, self.bus.sources(), def, &result, &events);
                }
                self.elements.made(&result, entry.is_some());
                self.elements.entry(step.step.step_id, &events);
                if self.stage.left(&events) {
                    let what = "the step wrote into a stage that is not the run's own";
                    return StepReply::Failed { code: STAGE_READ_ONLY.to_owned(), detail: message(what) };
                }
                match entry {
                    Some(hash) => StepReply::Committed { entry: Some(hash.to_string()), result, events },
                    None => StepReply::Computed { result },
                }
            }
            Ok(CommandResult::Pending { request_id, .. }) => {
                StepReply::RequestFiled { request_id: request_id.to_string() }
            }
            Ok(CommandResult::Job { job_id }) => StepReply::NoReply { job_id: Some(job_id.to_string()) },
            Ok(CommandResult::DryRun { .. } | CommandResult::WouldFile { .. }) => {
                StepReply::Failed { code: "internal".into(), detail: message("a step was only tried out") }
            }
            Err(ExecError::Bus(e)) => {
                let detail = with_advice(e.to_value(), advice(step.command.name(), args, &e));
                StepReply::Failed { code: bus_code(&e), detail }
            }
            Err(e) => StepReply::Failed { code: e.code().to_owned(), detail: message(&e.to_string()) },
        }
    }
}

/// What a person can do about a refusal whose code says little to them.
fn advice(command: &str, args: &BTreeMap<String, CValue>, e: &BusError) -> Option<String> {
    let said = e.detail().as_untrusted_str();
    let says = |code: &str| said.contains(code);
    if says("name_taken") || says("frame_name_exists") {
        // A run starts from the working branch, so what the recording made there is in the way.
        let name = args.iter().find_map(|(k, v)| given_name(command, k, v))?.1;
        return Some(format!(
            "the project already has a layer, group or frame named {name:?}: rename that one, or give the step another name"
        ));
    }
    if says("nonrectangular_stages") {
        return Some(
            "this run has no results of its own to export, or not the same characteristics for every part: \
             a step before the export has to measure or import the results of this part"
                .to_owned(),
        );
    }
    if says("scan.replay_mismatch") {
        return Some(
            "this version of fid calculates a scan result otherwise that the project has from another version. \
             Run the program with that version, or take it into a new project with program.import_draft"
                .to_owned(),
        );
    }
    says("duplicate_stage_result").then(|| {
        "two steps of this run brought a result for the same characteristic: \
         leave one of them out, or export after each in a program of its own"
            .to_owned()
    })
}

/// `detail` with the advice.
fn with_advice(detail: CValue, advice: Option<String>) -> CValue {
    match (detail, advice) {
        (CValue::Obj(mut o), Some(advice)) => {
            o.insert("advice".to_owned(), CValue::Str(advice));
            CValue::Obj(o)
        }
        (detail, _) => detail,
    }
}

/// `<code>/<reason>` of a bus error.
fn bus_code(e: &BusError) -> String {
    e.to_string()
}

/// Runs `plan` on `target` to its end and writes the outcome (module docs).
pub fn execute_run(plan: &RunPlan, target: &RunTarget, ctx: RunCtx<'_>) -> Result<RunOutcome, ExecError> {
    let RunCtx {
        bus,
        program,
        manifest,
        manifest_digest,
        catalogue,
        gates: extra,
        cancel,
        stage: stage_id,
        batch,
        host,
    } = ctx;
    let mut chain: Vec<Box<dyn StepGate>> = vec![Box::new(RetargetGuard::from_plan(plan))];
    chain.extend(extra);
    let gates: Gates = Rc::new(RefCell::new(chain));
    let asked = Rc::new(RefCell::new(None));
    let scope = RunScope {
        run_id: target.run_id(),
        principal: target.principal().reference(),
        branch: target.branch().to_owned(),
    };
    let place: BTreeMap<Uuid7, usize> =
        plan.steps_retargetable.iter().enumerate().map(|(i, (id, _))| (*id, i.saturating_add(1))).collect();
    let wrote = Rc::new(RefCell::new(None));
    let route = match Program::parse(program) {
        Ok(p) => {
            host.show(Live::Run(Arc::new(RunInfo::new(&plan.record, &stage_id, batch, &p, manifest))));
            Route::new(&p, &place)
        }
        Err(_) => Route::default(),
    };
    let mut desk = Desk { host, place: &place, route, last: None, wrote: Rc::clone(&wrote) };
    let recorded = Program::parse(program).ok().and_then(|p| RecordedStage::read(&p.meta).ok().flatten());
    let elements = match bus.known_identities() {
        Ok(before) => Program::parse(program).map_err(|e| (e.code().to_owned(), CValue::Null)).and_then(|p| {
            Own::new(&p, &plan.record, &stage_id, &before).map_err(|e| (BAD_LINKS.to_owned(), message(e)))
        }),
        Err(e) => Err((bus_code(&e), e.to_value())),
    };
    let not_started = |desk: Desk<'_>, error: (String, CValue)| {
        let why = said(&error.0, &error.1);
        if let Err(e) =
            finalise_with(bus, target, FinalOutcome::Failed, Some(Ok(&[])), Known::default(), Some((&why, None)))
        {
            return Err(desk.broke(target.run_id(), 0, e));
        }
        let out = RunOutcome {
            run_id: target.run_id(),
            outcome: FinalOutcome::Failed,
            failed_step: None,
            error: Some(error),
            steps_run: 0,
            unrecorded_files: Vec::new(),
            same_files: plan.record.same_files().to_vec(),
            notes: Vec::new(),
            steps_missing: None,
        };
        desk.ended(&out, Some(why));
        Ok(out)
    };
    let elements = match elements {
        Ok(own) => own,
        Err(error) => return not_started(desk, error),
    };
    let started = Interpreter::start(RunArgs {
        program,
        manifest,
        manifest_digest,
        catalogue,
        binding: plan.record.binding(),
        scope,
        hooks: vec![Box::new(Chain { gates: Rc::clone(&gates), asked: Rc::clone(&asked) })],
        cancel: cancel.clone(),
        recorded_inputs: None,
    });
    let stage = OwnStage {
        id: stage_id,
        recorded,
        run: target.run_id().to_string(),
        serial: plan.record.serial().map(str::to_owned),
        other: plan.record.other_names().cloned(),
        computed: Program::parse(program).map(|p| computed_stages(&p)).unwrap_or_default(),
    };
    let mut run = match started {
        Ok(run) => run,
        Err(e) => return not_started(desk, (e.code().to_owned(), start_detail(&e))),
    };
    let bound: BTreeSet<String> = elements.inputs.keys().cloned().collect();
    let reaching = Program::parse(program).map(|p| fid_program::given::reaching(&p, &bound)).unwrap_or_default();
    let mut port = TargetBus {
        bus,
        target,
        manifest,
        program: plan.record.program_id().to_string(),
        elements,
        stage,
        sent: Vec::new(),
        reaching,
        from_inputs: BTreeSet::new(),
        calculated: Calculated::default(),
        last: plan.record.last_calculated.as_ref(),
        place: &place,
        noted: None,
        wrote,
    };
    let end = loop {
        match run.run(&mut Ports { bus: &mut port, events: &mut |e| desk.tell(e) }) {
            RunState::Ended(end) => break end,
            RunState::Ready => {}
            RunState::Held { key, reason } => {
                let info = asked.borrow().clone().unwrap_or(StepInfo { command: None, class: None });
                match decide(&gates, &key, &info) {
                    GateDecision::Allow => {
                        run.release();
                    }
                    GateDecision::Stop(code, detail) => {
                        run.stop_waiting(stop(code, detail), &mut |e| desk.tell(e));
                    }
                    GateDecision::Hold(_) => desk.host.wait(&reason),
                }
            }
            RunState::Waiting { key } => {
                let elements = &mut port.elements;
                let mut step = OperatorStep { run: &mut run, key: &key, bus, target, elements, cancel: &cancel };
                if !desk.host.operator(&mut step) {
                    let text = message("this host has no operator to answer the step");
                    run.stop_waiting(stop(OPERATOR_UNAVAILABLE, text), &mut |e| desk.tell(e));
                }
            }
        }
    };
    let steps_run = run.executed().len();
    let (outcome, failed_step, error) = match end {
        RunEnd::Cancelled => (FinalOutcome::Cancelled, None, None),
        RunEnd::Completed => match at_end(&gates, &cancel, desk.host) {
            Ok(outcome) => (outcome, None, None),
            Err((code, detail)) => (FinalOutcome::Failed, None, Some((code.to_owned(), detail))),
        },
        // The step that ran was stopped with the run. It did nothing, so nothing failed, and a batch runs the row
        // again when it is resumed.
        RunEnd::Stopped(code, _) | RunEnd::Failed(code, _)
            if cancel.is_cancelled() && code.split('/').next() == Some("cancelled") =>
        {
            (FinalOutcome::Cancelled, None, None)
        }
        RunEnd::Stopped(code, key) | RunEnd::Failed(code, key) => {
            let error = desk.last.take().unwrap_or((code, CValue::Null));
            (FinalOutcome::Failed, Some(key), Some(error))
        }
    };
    desk.host.sent(&port.sent);
    let why = match (&error, outcome) {
        (Some((code, detail)), _) => Some(said(code, detail)),
        (None, FinalOutcome::Cancelled) => Some(said("cancelled", &CValue::Null)),
        (None, _) => None,
    };
    let failure = error.as_ref().and(why.as_ref()).map(|w| (w, failed_step.as_ref()));
    let known = port.known();
    // The outcome is written in any case. Without the list the run cannot be compared, and it says why.
    let listed = match listable(&port.sent) {
        Ok(steps) => finalise_with(bus, target, outcome, Some(Ok(steps)), known.clone(), failure),
        Err(why) => Err(ExecError::Bus(BusError::Precondition(PreconditionReason::False, Detail::new(&why)))),
    };
    let written = match listed {
        Err(ExecError::Bus(e @ (BusError::Precondition(..) | BusError::Validation(..)))) => {
            let why = e.detail().as_untrusted_str();
            finalise_with(bus, target, outcome, Some(Err(why)), known.clone(), failure).map(|_| Some(why.to_owned()))
        }
        listed => listed.map(|_| None),
    };
    let steps_missing = match written {
        Ok(missing) => missing,
        Err(e) => return Err(desk.broke(target.run_id(), steps_run, e)),
    };
    let out = RunOutcome {
        run_id: target.run_id(),
        outcome,
        failed_step,
        error,
        steps_run,
        unrecorded_files: bus.unrecorded_files(),
        same_files: plan.record.same_files().to_vec(),
        notes: known.note.into_iter().chain(bus.notes().0).collect(),
        steps_missing,
    };
    desk.ended(&out, why);
    Ok(out)
}

/// The host, and what the run tells it.
struct Desk<'a> {
    host: &'a mut dyn RunHost,
    place: &'a BTreeMap<Uuid7, usize>,
    route: Route,
    /// Why the run stopped.
    last: Option<(String, CValue)>,
    wrote: Rc<RefCell<Option<(StepKey, Digest)>>>,
}

impl Desk<'_> {
    /// Hands an event to the host, with the step's place when it starts, and keeps why the run stopped.
    fn tell(&mut self, e: &RunEvent) {
        let at = e.step.as_ref().and_then(|k| Some((k, *self.place.get(&k.step_id)?)));
        let started = at.filter(|_| matches!(e.kind, RunEventKind::Started));
        let progress = started.map(|(k, index)| Progress { index, count: self.place.len(), step: k.step_id });
        let failed = match &e.kind {
            RunEventKind::Stopped { code, detail } => {
                self.last = Some((code.clone(), detail.clone()));
                Some(said(code, detail))
            }
            _ => None,
        };
        self.host.event(e, progress);
        let Some((key, index)) = at else { return };
        let iteration = key.iteration_path.clone();
        if started.is_some() {
            self.host.show(Live::Step(StepNow { index, iteration, ahead: self.route.after(&key.step_id) }));
        } else if failed.is_some() || matches!(e.kind, RunEventKind::Finished) {
            let entry = self.wrote.borrow_mut().take().filter(|(k, _)| k == key).map(|(_, e)| e);
            self.host.show(Live::Done(StepDone { index, iteration, entry, failed }));
        }
    }

    /// The outcome could not be written: the run ends without one, and so does what the screen shows.
    fn broke(self, run_id: Uuid7, steps_run: usize, e: ExecError) -> ExecError {
        let why = match &e {
            ExecError::Bus(e) => refusal(e),
            e => said(e.code(), &message(&e.to_string())),
        };
        self.host.show(Live::Ended(RunClosed {
            run_id,
            outcome: Outcome::Pending,
            steps_run,
            failed_index: None,
            why: Some(why),
            steps_missing: None,
            unrecorded_files: 0,
            remarks: Vec::new(),
        }));
        e
    }

    fn ended(self, out: &RunOutcome, why: Option<Said>) {
        self.host.show(Live::Ended(RunClosed {
            run_id: out.run_id,
            outcome: out.outcome.outcome(),
            steps_run: out.steps_run,
            failed_index: out.failed_step.as_ref().and_then(|k| self.place.get(&k.step_id)).copied(),
            why,
            steps_missing: out.steps_missing.clone(),
            unrecorded_files: out.unrecorded_files.len(),
            remarks: crate::play::state::ended(out).into_iter().map(|(_, text)| text).collect(),
        }));
    }
}

/// Asks every gate whether the run may end as `succeeded` (REQ-010).
fn at_end(gates: &Gates, cancel: &CancelToken, host: &mut dyn RunHost) -> Result<FinalOutcome, (&'static str, CValue)> {
    loop {
        if cancel.is_cancelled() {
            return Ok(FinalOutcome::Cancelled);
        }
        let not_allowed = gates.borrow().iter().map(|g| g.before_end()).find(|d| *d != GateDecision::Allow);
        match not_allowed {
            None | Some(GateDecision::Allow) => return Ok(FinalOutcome::Succeeded),
            Some(GateDecision::Stop(code, detail)) => return Err((code, detail)),
            Some(GateDecision::Hold(reason)) => host.wait(&reason),
        }
    }
}

fn start_detail(e: &StartError) -> CValue {
    match e {
        StartError::CheckFailed(r) => r.to_value(),
        StartError::BindingInvalid(_) | StartError::Internal(_) => message(&e.to_string()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn value(text: &str) -> CValue {
        fid_canon::parse(text.as_bytes()).unwrap()
    }

    /// Some commands name an element by what it is computed from. Then it can be in the project already, and the step
    /// made it all the same.
    #[test]
    fn an_element_that_was_there_is_made_again() {
        let (known, new) = ("0190d000-0000-7000-8000-0000000000aa", "0190d000-0000-7000-8000-0000000000bb");
        let own = Own { before: BTreeSet::from([digits(known)]), ..Own::default() };
        let step = Uuid7::from_parts(1, [1; 10]);
        let event = |body: &str| value(&format!(r#"{{"body":{body},"type":"x"}}"#));
        let made = |body: String| own.fresh(step, &[event(&body)]).into_iter().collect::<Vec<_>>();
        assert_eq!(made(format!(r#"{{"cloud":"{known}","made":"{new}"}}"#)), [new]);
        let named = format!(r#"{{"cloud":"{known}","record":{{"project_outputs":[{{"element":"{known}"}}]}}}}"#);
        assert_eq!(made(named), [known]);
    }

    #[test]
    fn a_scan_result_of_another_version_has_advice() {
        let refused = BusError::Precondition(PreconditionReason::False, Detail::new("scan.replay_mismatch"));
        let said = advice("compare.surface_cad", &BTreeMap::new(), &refused).unwrap();
        assert!(said.contains("another version") && said.contains("program.import_draft"), "{said}");
        let other = BusError::Precondition(PreconditionReason::False, Detail::new("scan.no_overlap"));
        assert_eq!(advice("compare.surface_cad", &BTreeMap::new(), &other), None);
    }
}
