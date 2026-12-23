//! `program.run@1` as a caller sees it: one call that runs a program to its end (spec node
//! `AUTO.RUN.EXEC.CMD`; decision D-081).
//!
//! The bus runs one command per call, and a run is many: so the port that takes the call runs the
//! program, on the caller's own channel. No other principal ever appears, and every step is judged
//! by the bus as if the caller had sent it.
//!
//! 1. A dry run of the call on the working branch: the bus authorises the command, the handler
//!    prepares the run (lifecycle, principal rules, binding, input files). A refusal is the answer,
//!    and the journal holds nothing of it (REQ-001).
//! 2. The branch `run/<run_id>` is created from the working branch's head, and a second bus is
//!    composed over the same journal whose state is that branch's. The port moves to it.
//! 3. `program.run@1` on the run's branch commits the Run entity, [`fid_run::execute_run`] issues
//!    the steps, `project.finalise_run@1` commits the outcome.
//! 4. The port moves back to the working branch, whatever happened.
//!
//! A batch (`AUTO.RUN.BATCH`, decision D-082) goes the same way: the batch command itself runs on the
//! working branch, then every entry is prepared, noted in the batch record and run as above.
//!
//! The call returns when the run has ended: a `fid` process has no job that outlives it. The run's
//! results stay on its branch. No motion gate is registered here, so a program that moves a machine
//! stops before that step (`motion_unavailable`). What a screen shows meanwhile comes through
//! [`RunHost::show`]. The session's [`RunDesk`] answers operator steps;
//! a `fid` process has none.

use crate::compose::{Composition, ForkedBus, OpenProject};
use crate::control::CallControl;
use crate::leftovers::{may_be_there, written};
use crate::pins::Pins;
use crate::programs::place as place_of;
use fid_bus::error::{
    BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason,
};
use fid_bus::handler::CancelToken;
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{LocalBus, LocalPort};
use fid_bus::principal::Principal;
use fid_bus::{CommandResult, Invocation};
use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, CancelFlag};
use fid_canon::{CValue, Digest as EntryHash};
use fid_journal::branch::BranchName;
use fid_journal::GENESIS_PREV;
use fid_program::check::run_may_issue;
use fid_program::interp::RunEvent;
use fid_program::output::writes_file;
use fid_program::stage::{is_known, NOT_STAGE_BOUND};
use fid_program::{Program, Uuid7};
use fid_program_rec::bus::{state_at, ProgramHost};
use fid_registry::CommandRef;
use fid_run::batch::{batch_with_runs, Batch, Entry, State, RECORD_BATCH_RUN, RESUME_BATCH, RUN_BATCH};
use fid_run::bus::{bytes_of, runs_at, version_of, RunProject, PROGRAM_RUN};
use fid_run::play::answer::OperatorStep;
use fid_run::play::control::RunControl;
use fid_run::play::going::whereabouts;
use fid_run::play::live::{noted, BatchNow, RowNow, RunInfo};
use fid_run::play::said::{refusal, said};
use fid_run::play::state::{warnings, INTERRUPTED};
use fid_run::record::OTHER_PART;
use fid_run::steps::SentStep;
use fid_run::{
    execute_run, open_run_target, run_branch, run_params, run_stage, BatchPlace, FinalOutcome, Live, Note, Outcome,
    Progress, RunBus, RunCtx, RunHost, RunOutcome, RunPlan, RunRecord, UnrecordedFile,
};
use fid_types::{CommandId, SideEffect};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

/// The project and the caller's port, while a program runs.
struct Session<'a> {
    composition: &'a Composition,
    open: &'a Arc<OpenProject>,
    working: &'a Arc<LocalBus>,
    port: RefCell<&'a mut LocalPort>,
    run: RefCell<Option<(String, ForkedBus)>>,
    /// The files the run recorded, before its steps read them.
    pins: Arc<Pins>,
    record: RunRecord,
    /// What the imports of the run warned of.
    imports: RefCell<Vec<Note>>,
    /// Of the caller. It stops the step that runs, and the run at the next one.
    cancel: Arc<dyn CancelFlag>,
}

impl Session<'_> {
    /// Where the caller works besides the run: `main`, or the branch of an agent.
    fn home(&self) -> Result<String, BusError> {
        home(self.open, &self.port.borrow())
    }

    /// Moves the port to the bus of `branch`; the run's bus is composed when it is first needed.
    fn attach(&self, branch: &str) -> Result<(), BusError> {
        let bus = if !of_run(branch) {
            Arc::clone(self.working)
        } else {
            let mut run = self.run.borrow_mut();
            if run.is_none() {
                *run = Some((branch.to_owned(), self.composition.forked_bus(self.open, branch, &self.pins)?));
            }
            match run.as_ref() {
                Some((name, forked)) if name == branch => Arc::clone(&forked.bus),
                _ => return Err(invariant("a run commits to its own branch only")),
            }
        };
        self.port.borrow_mut().attach(bus).map_err(|e| wire(&e))
    }

    /// Puts the port back where the caller works.
    fn leave(&self) -> Result<(), BusError> {
        self.port.borrow_mut().attach(Arc::clone(self.working)).map_err(|e| wire(&e))
    }
}

/// The branch that the caller of `port` works on: its own if it is an agent that has one, else `main`.
fn home(open: &OpenProject, port: &LocalPort) -> Result<String, BusError> {
    open.branch_of(port.caller().map_err(|e| wire(&e))?)
}

fn of_run(branch: &str) -> bool {
    BranchName::parse(branch).is_ok_and(|b| b.is_run())
}

impl Session<'_> {
    /// The names in the results of the run, and what they say against its serial.
    fn names(&self) -> Result<(Vec<String>, Option<String>), BusError> {
        let run = self.run.borrow();
        let (branch, forked) = run.as_ref().ok_or_else(|| invariant("the run has no branch"))?;
        let head = self.open.record.branch_head(branch)?.ok_or_else(|| invariant("the run has no entry"))?;
        let at = forked.revision(fid_types::Digest::from_bytes(head.0))?;
        let stage = run_stage(self.open.namespace(), self.record.run_id());
        let stage = fid_project::Uuid::parse(&stage).map_err(|_| invariant("the stage of a run"))?;
        let (tree, view) = (at.tree.tree(), at.view.as_ref());
        let named = crate::interop::records::named(tree, view, &stage)?;
        let against = crate::part_names::other_part(tree, view, &stage, &self.record)?;
        Ok((named.parts.into_iter().chain(named.pieces).collect(), against))
    }
}

/// An API error as the bus error it came from.
fn wire(e: &fid_bus_api::ApiError) -> BusError {
    BusError::from_wire(e.code(), e.reason(), e.detail()).unwrap_or_else(|| invariant(e.detail()))
}

impl RunBus for Session<'_> {
    fn working_branch(&self, _: &Principal) -> Result<String, BusError> {
        self.home()
    }

    fn branch_head(&self, branch: &str) -> Result<Option<EntryHash>, BusError> {
        self.open.record.branch_head(branch)
    }

    fn run_record(&self, branch: &str, run_id: Uuid7) -> Result<Option<RunRecord>, BusError> {
        let run = self.run.borrow();
        let Some((_, forked)) = run.as_ref().filter(|(name, _)| name == branch) else { return Ok(None) };
        let host = self.open.programs(self.composition.free_parts(), branch);
        runs_at(&host, forked.view()?.as_ref(), run_id)
    }

    fn sources(&self) -> Option<fid_types::Digest> {
        self.composition.free_parts().sources
    }

    fn unrecorded_files(&self) -> Vec<UnrecordedFile> {
        self.pins.unrecorded()
    }

    fn notes(&self) -> (Vec<Note>, Vec<String>) {
        // An outcome is written in any case. What cannot be read here fails where somebody asks for it.
        let (names, against) = self.names().unwrap_or_default();
        let against = against.map(|text| Note { code: OTHER_PART, text });
        (against.into_iter().chain(self.imports.borrow().iter().cloned()).collect(), names)
    }

    fn refused_file(&self) -> Option<(&'static str, String)> {
        self.pins.refused()
    }

    fn execute(&self, principal: &Principal, branch: &str, inv: &Invocation) -> Result<CommandResult, BusError> {
        let name = inv.command.name();
        if of_run(branch) && run_may_issue(name) && !is_known(inv.command.as_str()) {
            let what = format!("{NOT_STAGE_BOUND}: nobody has said whether {name} keeps to the run's stage");
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&what)));
        }
        self.attach(branch)?;
        let mut port = self.port.borrow_mut();
        let now = port.principal().map_err(|e| wire(&e))?;
        if now.reference() != principal.reference() {
            return Err(BusError::Policy(PolicyReason::NotJobOwner, Detail::new("the port is another principal's")));
        }
        // One process writes the project, on this port: nothing moves the head after this check.
        let head = self.open.record.branch_head(branch)?;
        if inv.expected_head.is_some_and(|want| want != head.unwrap_or(GENESIS_PREV)) {
            let what = format!("{branch} is not at the expected head");
            return Err(BusError::Conflict(ConflictReason::ExpectedHeadMismatch, Detail::new(&what)));
        }
        let call = BusCall { command: inv.command.clone(), params: inv.params.clone(), dry_run: false };
        let manifest = self.open.programs(self.composition.free_parts(), branch).parsed_manifest()?;
        let def = manifest.commands.get(&CommandRef { id: name.to_owned(), major: inv.command.major() });
        let writes = def.is_none_or(|d| !matches!(d.side_effect, SideEffect::R0 | SideEffect::R1));
        self.pins.on(inv.program_step.as_ref().map(|at| (at.step.clone(), writes)));
        // What the host does for the run itself. No step can send these commands.
        let own = matches!(name, "journal.create_branch" | "project.finalise_run" | "project.record_run_inputs");
        // Only a step is stopped: a run that is cancelled still has to write how it ended.
        let reply = match inv.program_step {
            Some(_) => port.call_cancellable(&call, Arc::clone(&self.cancel)),
            None if own => port.call_for_run(&call),
            None => port.call(&call),
        };
        self.pins.on(None);
        let done = match &reply {
            ApiReply::Committed { result, .. } => Some(result.as_ref()),
            ApiReply::Computed { result } => Some(result.as_ref()),
            _ => None,
        };
        if let (Some(def), CValue::Obj(params), Some(result)) = (def, &inv.params, done) {
            // A command that a program may send and that writes one file reports what it wrote as `sha256`.
            let report = match result {
                Some(CValue::Obj(o)) => o.get("sha256"),
                _ => None,
            };
            let report = match report {
                Some(CValue::Str(d)) => fid_types::Digest::parse(d).ok(),
                _ => None,
            };
            for (_, v) in params.iter().filter(|(name, _)| writes_file(def, name)) {
                if let CValue::Str(file) = v {
                    self.pins.wrote(file, report);
                }
            }
            // An export of a report names each of its files, in the folder that the call gave.
            for (file, digest) in receipts(result) {
                self.pins.wrote(&file, digest);
            }
        }
        if let Some(warned) = done.flatten().filter(|_| name.starts_with("import.")).and_then(imported) {
            self.imports.borrow_mut().push(warned);
        }
        match reply {
            ApiReply::Committed { entry, result } => {
                let hash = EntryHash(entry.to_bytes());
                // The first change of an agent makes its branch, so that is where this one is now.
                let on = if of_run(branch) { branch.to_owned() } else { home(self.open, &port)? };
                let events = self.open.entry_events(&on, &hash)?;
                Ok(CommandResult::Done { result, events, entry: Some(hash), activity: None })
            }
            ApiReply::Computed { result } => {
                Ok(CommandResult::Done { result, events: Vec::new(), entry: None, activity: None })
            }
            ApiReply::RequestFiled { request_id } => {
                let entry = head.unwrap_or(GENESIS_PREV);
                Ok(CommandResult::Pending { request_id: RequestId::parse(&request_id)?, entry })
            }
            ApiReply::DryRun { .. } => Err(invariant("a step was only tried out")),
            ApiReply::Failed(e) => Err(wire(&e)),
        }
    }

    fn known_identities(&self) -> Result<BTreeSet<String>, BusError> {
        self.open.programs(self.composition.free_parts(), &self.home()?).identities()
    }

    fn start_run(&self, principal: &Principal, branch: &str, record: &RunRecord) -> Result<CommandResult, BusError> {
        let id = CommandId::parse(PROGRAM_RUN).map_err(|_| invariant("command id"))?;
        let mut inv = Invocation::new(id, run_params(record));
        inv.expected_head = Some(GENESIS_PREV);
        self.execute(principal, branch, &inv)
    }
}

/// Who watches the programs a session runs, answers their operator steps and may pause or cancel
/// them: a kiosk screen, or nobody. Called on the thread that runs the program.
///
/// It gives no authority. An answer is a command of the session's own principal, which the bus
/// takes from a confirmed person only.
pub trait RunDesk: RunHost + Send {
    /// The handle that pauses and cancels the run or batch about to start; asked once per call.
    fn control(&mut self) -> RunControl;
}

/// Nobody: no one listens, and no one can answer a step.
pub(crate) struct Quiet;

impl RunHost for Quiet {
    fn event(&mut self, _: &RunEvent, _: Option<Progress>) {}
    fn wait(&mut self, _: &str) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl RunDesk for Quiet {
    fn control(&mut self) -> RunControl {
        RunControl::new()
    }
}

/// What an import warned of: its codes, each with the first of what it is about.
fn imported(result: &CValue) -> Option<Note> {
    let CValue::Obj(o) = result else { return None };
    let text = |k: &str| if let Some(CValue::Str(t)) = o.get(k) { Some(t.as_str()) } else { None };
    let mut found: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    for (list, code) in [("warnings", "code"), ("dropped", "reason")] {
        let Some(CValue::Arr(all)) = o.get(list) else { continue };
        for v in all {
            let CValue::Obj(v) = v else { continue };
            let Some(CValue::Str(code)) = v.get(code) else { continue };
            let detail = match v.get("detail") {
                Some(CValue::Obj(d)) => d.get("text"),
                other => other,
            };
            let detail = if let Some(CValue::Str(t)) = detail { t.as_str() } else { "" };
            found.entry(code).or_insert((0, detail)).0 += 1;
        }
    }
    if found.is_empty() {
        return None;
    }
    let one = |(code, (n, detail)): (&&str, &(usize, &str))| {
        let detail: String = detail.chars().take(60).collect();
        let more = n.saturating_sub(1);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        format!("{code} ({detail}{more})")
    };
    let all = found.iter().map(one).collect::<Vec<_>>().join(", ");
    Some(Note { code: "import_warning", text: format!("The import of {} says: {all}.", text("source")?) })
}

/// The files that the answer of a report export lists: `file` or `files`, each with root, name and digest.
fn receipts(result: Option<&CValue>) -> Vec<(String, Option<fid_types::Digest>)> {
    let Some(CValue::Obj(o)) = result else { return Vec::new() };
    let one = |v: &CValue| {
        let CValue::Obj(o) = v else { return None };
        let text = |key: &str| if let Some(CValue::Str(s)) = o.get(key) { Some(s.as_str()) } else { None };
        let root = text("root")?.strip_prefix("root://")?;
        let digest = text("sha256").and_then(|d| fid_types::Digest::parse(d).ok());
        Some((format!("root:{root}/{}", text("name")?), digest))
    };
    match (o.get("files"), o.get("file")) {
        (Some(CValue::Arr(files)), _) => files.iter().filter_map(one).collect(),
        (_, Some(file)) => one(file).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The desk of the session, and whoever asked for the program hears how far it is.
struct Telling<'a> {
    desk: &'a mut dyn RunDesk,
    asked: &'a CallControl,
    run: Option<Arc<RunInfo>>,
    /// The largest fraction so far: a loop goes back in the program, and a report does not.
    said: f64,
}

impl RunHost for Telling<'_> {
    fn event(&mut self, event: &RunEvent, progress: Option<Progress>) {
        self.desk.event(event, progress);
    }

    fn wait(&mut self, reason: &str) {
        self.desk.wait(reason);
    }

    fn operator(&mut self, step: &mut OperatorStep<'_>) -> bool {
        self.desk.operator(step)
    }

    fn sent(&mut self, steps: &[SentStep]) {
        self.desk.sent(steps);
    }

    fn show(&mut self, live: Live) {
        match &live {
            Live::Run(run) => self.run = Some(Arc::clone(run)),
            Live::Step(now) => {
                if let Some((fraction, stage)) = self.run.as_ref().map(|run| far(run, now.index)) {
                    self.said = self.said.max(fraction);
                    self.asked.report(self.said, &stage);
                }
            }
            Live::Batch(_) | Live::Done(_) | Live::Ended(_) => {}
        }
        self.desk.show(live);
    }
}

impl RunDesk for Telling<'_> {
    fn control(&mut self) -> RunControl {
        self.desk.control()
    }
}

/// How far a program is when its step `index` starts, in the whole batch if it is a row of one.
fn far(run: &RunInfo, index: usize) -> (f64, String) {
    let (steps, before) = (run.steps.len().max(1), index.saturating_sub(1));
    let title = run.steps.iter().find(|s| s.index == index).map_or("", |s| s.title.as_str());
    let part = before as f64 / steps as f64;
    let step = format!("step {index} of {steps}: {title}");
    match run.batch {
        Some(b) => {
            let fraction = (b.row.saturating_sub(1) as f64 + part) / b.count.max(1) as f64;
            (fraction, format!("part {} of {}, {step}", b.row, b.count))
        }
        None => (part, step),
    }
}

/// The record in the answer of a dry run of `program.run@1`.
fn planned(result: &CValue) -> Option<RunRecord> {
    let CValue::Obj(o) = result else { return None };
    let Some(CValue::Arr(events)) = o.get("events") else { return None };
    let record = |e: &CValue| match e {
        CValue::Obj(e) => match e.get("body") {
            Some(CValue::Obj(body)) => body.get("record").cloned(),
            _ => None,
        },
        _ => None,
    };
    RunRecord::from_value(&events.iter().find_map(record)?).ok()
}

/// Whether `call` is one that runs programs, so that [`run`] answers it.
pub(crate) fn is_run(call: &BusCall) -> bool {
    !call.dry_run && [PROGRAM_RUN, RUN_BATCH, RESUME_BATCH].contains(&call.command.as_str())
}

/// Answers a call of `program.run@1` or of a batch command on `port`, which is on `working`
/// (module docs).
pub(crate) fn run(
    composition: &Composition,
    open: &Arc<OpenProject>,
    working: &Arc<LocalBus>,
    port: &mut LocalPort,
    desk: &mut dyn RunDesk,
    (call, asked, cancel): (&BusCall, &CallControl, Arc<dyn CancelFlag>),
) -> Result<ApiReply, BusError> {
    let place = Place { composition, open, working, control: desk.control(), cancel };
    let desk = &mut Telling { desk, asked, run: None, said: 0.0 };
    if call.command.as_str() != PROGRAM_RUN {
        return batch(&place, port, desk, call);
    }
    let record = match prepare(port, call, Arc::clone(&place.cancel))? {
        Ok(record) => record,
        Err(refusal) => return Ok(refusal),
    };
    let (version, whereabouts) = (version_of(&record), whereabouts(&record));
    let (entry, branch, outcome) = one(&place, port, desk, record, None)??;
    let result = Some(answer((&branch, &whereabouts), run_stage(open.namespace(), outcome.run_id), version, &outcome));
    Ok(ApiReply::Committed { entry: fid_types::Digest::from_bytes(entry.0), result })
}

/// Where programs run.
struct Place<'a> {
    composition: &'a Composition,
    open: &'a Arc<OpenProject>,
    working: &'a Arc<LocalBus>,
    control: RunControl,
    cancel: Arc<dyn CancelFlag>,
}

/// For a call that is not to be stopped: a row that is only being looked at must not count as failed.
fn never() -> Arc<dyn CancelFlag> {
    Arc::new(std::sync::atomic::AtomicBool::new(false))
}

/// A dry run of `call`: the run it would start, or the answer that refuses it.
fn prepare(
    port: &mut LocalPort,
    call: &BusCall,
    cancel: Arc<dyn CancelFlag>,
) -> Result<Result<RunRecord, ApiReply>, BusError> {
    match port.call_cancellable(&BusCall { dry_run: true, ..call.clone() }, cancel) {
        ApiReply::DryRun { result } => planned(&result).map(Ok).ok_or_else(|| invariant("the dry run gave no run")),
        other => Ok(Err(other)),
    }
}

/// Runs a prepared run to its end, with the port back on the working branch after it.
/// `Err` inside says why there is no run: what its check allowed was refused at its start, because a file
/// was replaced or appeared in between.
fn one(
    place: &Place<'_>,
    port: &mut LocalPort,
    desk: &mut dyn RunDesk,
    record: RunRecord,
    batch: Option<BatchPlace>,
) -> Result<Result<Ran, BusError>, BusError> {
    let principal = port.principal().map_err(|e| wire(&e))?;
    let Place { composition, open, working, control, cancel } = place;
    let roots = Arc::clone(&composition.free_parts().roots);
    let pins = Arc::new(Pins::new(&record, &open.scratch(), move |handle| place_of(&roots, handle)));
    let session = Session {
        composition,
        open,
        working,
        port: RefCell::new(port),
        run: RefCell::new(None),
        pins,
        record: record.clone(),
        imports: RefCell::default(),
        cancel: Arc::clone(cancel),
    };
    let done = steps(&session, record, &principal, control, (desk, batch));
    let back = session.leave();
    let ran = done?;
    back?;
    Ok(ran)
}

/// Starts or resumes a batch and runs its entries in order. A run that fails is an entry that
/// failed; an error of the journal or the bus around the runs ends the call, and the batch can be
/// resumed.
fn batch(
    place: &Place<'_>,
    port: &mut LocalPort,
    desk: &mut dyn RunDesk,
    call: &BusCall,
) -> Result<ApiReply, BusError> {
    let (entry, started) = match port.call_cancellable(call, Arc::clone(&place.cancel)) {
        ApiReply::Committed { entry, result: Some(CValue::Obj(o)) } => (entry, o),
        other => return Ok(other),
    };
    let id = match started.get("batch_id") {
        Some(CValue::Str(s)) => Uuid7::parse(s),
        _ => None,
    };
    let id = id.ok_or_else(|| invariant("the batch has no ID"))?;
    // An agent has its own branch from here on, if the batch was its first change.
    let on = home(place.open, port)?;
    let host = place.open.programs(place.composition.free_parts(), &on);
    let read = || {
        let found = batch_with_runs(&host, place.open.view_of(&on)?.as_ref(), |b, _| b.id == id)?;
        found.ok_or_else(|| invariant("the batch is gone"))
    };
    let (batch, runs) = read()?;
    let entries = batch.entries(&runs);
    let mut now = BatchNow::new(&batch, &entries, &runs);
    now.resumed();
    desk.show(Live::Batch(now.clone()));
    if let Err(e) = rows(place, port, desk, (&batch, entries), &mut now) {
        // What the journal says of the row that ran, if it can still be read: its run may have ended.
        let ran = now.current;
        if let Ok((batch, runs)) = read() {
            now = BatchNow::new(&batch, &batch.entries(&runs), &runs);
        }
        // A run whose outcome could not be written has none, but it is this error that ended it.
        let cut = |r: &&RowNow| Some(r.row) == ran && r.why.as_ref().is_some_and(|w| w.code == INTERRUPTED);
        if let Some((row, run)) = now.rows.iter().find(cut).map(|r| (r.row, r.run_id)) {
            now.set(row, State::Failed, run, Some(refusal(&e)));
        }
        now.broke(refusal(&e));
        desk.show(Live::Batch(now));
        return Err(cut_short(id, e));
    }
    let (batch, runs) = read().map_err(|e| cut_short(id, e))?;
    Ok(ApiReply::Committed { entry, result: Some(batch.to_value(&runs, true)) })
}

/// `e`, which ended the batch `id` between its first and its last step. It speaks of the step that it refused, and who
/// reads it asked for the batch: what was done is saved, and the same call would begin another batch.
fn cut_short(id: Uuid7, e: BusError) -> BusError {
    let text = format!(
        "the batch {id} was cut short; what it did before is saved. When the cause is gone, go on with \
         `fid program resume-batch --batch {id}` and do not start it again. The step that failed: {}",
        e.detail().as_untrusted_str()
    );
    BusError::from_wire(e.code().as_str(), e.reason(), &text).unwrap_or(e)
}

/// Whether runs of row `e` were cut off or cancelled or could not write a file, and whether a file that one of them wrote may still be there
/// ([`crate::leftovers`]).
fn cut_before((place, on): (&Place<'_>, &str), e: &Entry) -> Result<(bool, bool), BusError> {
    let host = place.open.programs(place.composition.free_parts(), on);
    let runs = host.runs()?;
    let cut = e.attempts.iter().chain(&e.run_id).filter(|r| {
        let run = runs.get(r);
        run.is_some_and(|r| matches!(r.outcome(), Outcome::Pending | Outcome::Cancelled) || r.could_not_write())
    });
    let cut: Vec<&Uuid7> = cut.collect();
    if cut.is_empty() {
        return Ok((false, false));
    }
    let (manifest, metas) = (host.parsed_manifest()?, host.metas()?);
    let roots = &place.composition.free_parts().roots;
    for run in cut {
        // The history of a branch has what came before it too: only the entries on it are its own.
        let branch = run_branch(*run);
        let mut done = host.history(&branch)?;
        done.retain(|c| metas.get(&c.entry).is_some_and(|m| m.branch == branch));
        if written(&done, &manifest).iter().any(|file| may_be_there(roots, file)) {
            return Ok((true, true));
        }
    }
    Ok((true, false))
}

/// Runs the open `entries` of `batch` in order, and keeps `now` and the screen up to date.
fn rows(
    place: &Place<'_>,
    port: &mut LocalPort,
    desk: &mut dyn RunDesk,
    (batch, entries): (&Batch, Vec<Entry>),
    now: &mut BatchNow,
) -> Result<(), BusError> {
    let command = |name: &str| CommandId::parse(name).map_err(|_| invariant("command id"));
    let (id, count) = (batch.id, entries.len());
    let on = home(place.open, port)?;
    for e in entries.into_iter().filter(|e| !e.is_final()) {
        // The rows that are left stay open, so that the batch can be resumed.
        if place.cancel.is_cancelled() {
            break;
        }
        let row = e.index.saturating_add(1);
        let note = |port: &mut LocalPort, what: &str, value: CValue| {
            let note = BTreeMap::from([
                ("batch".to_owned(), CValue::Str(id.to_string())),
                ("index".to_owned(), CValue::Num(e.index as f64)),
                (what.to_owned(), value),
            ]);
            let noted = BusCall { command: command(RECORD_BATCH_RUN)?, params: CValue::Obj(note), dry_run: false };
            match port.call_for_run(&noted) {
                ApiReply::Committed { .. } => Ok(()),
                ApiReply::Failed(e) => Err(wire(&e)),
                _ => Err(invariant("the batch record took no note")),
            }
        };
        let note_down = |port: &mut LocalPort, what: &str, text: &str| {
            note(port, what, CValue::Str(text.chars().take(500).collect()))
        };
        let (cut, there) = cut_before((place, &on), &e)?;
        let try_out = |port: &mut LocalPort, other_names: bool| {
            let mut params = batch.run_params(e.index).ok_or_else(|| invariant("an entry has no binding"))?;
            if let CValue::Obj(o) = &mut params {
                o.extend(other_names.then(|| ("other_names".to_owned(), CValue::Bool(true))));
            }
            prepare(port, &BusCall { command: command(PROGRAM_RUN)?, params, dry_run: true }, never())
        };
        let mut prepared = try_out(port, there)?;
        // A file can be there without its entry: the run was cut off between the two.
        let taken = |e: &ApiError| e.detail().contains("output_unusable");
        if cut && !there && matches!(&prepared, Err(ApiReply::Failed(e)) if taken(e)) {
            prepared = try_out(port, true)?;
        }
        let changed = prepared.as_ref().ok().and_then(|record| batch.changed(e.index, record));
        // The run of the row, or why there is none.
        let ran = match prepared {
            Ok(_) if changed.is_some() => Err(changed.unwrap_or_default()),
            Ok(record) => {
                let run = record.run_id();
                note_down(port, "run", &run.to_string())?;
                now.set(row, State::Running, Some(run), None);
                desk.show(Live::Batch(now.clone()));
                let ran = one(place, port, desk, record, Some(BatchPlace { batch_id: id, row, count }))?;
                ran.map_err(|e| format!("{e}: {}", e.detail().as_untrusted_str()))
            }
            Err(ApiReply::Failed(e)) => {
                let why: String = e.detail().chars().take(120).collect();
                Err(format!("{}/{}: {why}", e.code(), e.reason()))
            }
            Err(_) => return Err(invariant("a dry run of a run was neither tried nor refused")),
        };
        let outcome = match ran {
            Ok((_, _, out)) => {
                let state = match out.outcome {
                    FinalOutcome::Succeeded => State::Succeeded,
                    FinalOutcome::Failed => State::Failed,
                    FinalOutcome::Cancelled => State::Cancelled,
                };
                let why = out.error.as_ref().map(|(code, detail)| said(code, detail));
                now.set(row, state, Some(out.run_id), why);
                now.remark(row, &out);
                out.outcome
            }
            Err(why) => {
                note_down(port, "error", &why)?;
                now.set(row, State::Failed, None, Some(noted(&why)));
                FinalOutcome::Failed
            }
        };
        let stop = outcome == FinalOutcome::Failed && batch.stop_on_failure;
        if stop {
            now.leave_out();
        }
        desk.show(Live::Batch(now.clone()));
        if outcome == FinalOutcome::Cancelled || stop {
            break;
        }
    }
    Ok(())
}

/// Whether `e` refuses what was asked; every other error is one of the project or the program.
fn refuses(e: &BusError) -> bool {
    matches!(e, BusError::Validation(..) | BusError::Policy(..) | BusError::Precondition(..) | BusError::NotFound(..))
}

type Ran = (EntryHash, String, RunOutcome);

fn steps(
    session: &Session<'_>,
    record: RunRecord,
    principal: &Principal,
    control: &RunControl,
    (desk, batch): (&mut dyn RunDesk, Option<BatchPlace>),
) -> Result<Result<Ran, BusError>, BusError> {
    let on = session.home()?;
    let host = session.open.programs(session.composition.free_parts(), &on);
    let program = {
        let state = state_at(&host, session.open.view_of(&on)?.as_ref())?;
        let (id, digest) = (record.program_id(), record.program_digest());
        let draft = state.draft(&id).filter(|p| p.digest().ok() == Some(digest)).and_then(|p| p.to_canonical().ok());
        let stored = || bytes_of(&state, id, &digest).map(<[u8]>::to_vec);
        draft.or_else(stored).ok_or_else(|| {
            BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("the program version is gone"))
        })?
    };
    let parsed = Program::parse(&program).map_err(|e| invariant(e.code()))?;
    let plan = RunPlan::for_record(record, &parsed).map_err(|e| invariant(&e.to_string()))?;
    let failed = |e: fid_run::ExecError| match e {
        fid_run::ExecError::Bus(e) => e,
        other => BusError::Internal(InternalReason::HandlerFailed, Detail::new(&other.to_string())),
    };
    let target = match open_run_target(session, &plan, principal) {
        Ok(target) => target,
        // The start looks at the files again. Whoever changed one in between is the reason, not the start.
        Err(e) => {
            return match (session.refused_file(), e) {
                (Some((code, what)), _) => {
                    let what = Detail::new(&format!("{code}: {what}"));
                    Ok(Err(BusError::Precondition(PreconditionReason::False, what)))
                }
                (None, fid_run::ExecError::RunSetupFailed { cause: fid_run::SetupCause::Bus(e), .. })
                    if refuses(&e) =>
                {
                    Ok(Err(e))
                }
                (None, e) => Err(failed(e)),
            };
        }
    };
    let record_id = plan.record.run_id();
    let manifest = host.parsed_manifest()?;
    let ctx = RunCtx {
        bus: session,
        program: &program,
        manifest: &manifest,
        manifest_digest: host.manifest().export().digest,
        catalogue: Arc::new(host.manifest().catalogue().clone()),
        gates: vec![control.gate()],
        cancel: CancelToken::either(control.token(), CancelToken::of(Arc::clone(&session.cancel))),
        stage: run_stage(host.namespace(), record_id),
        batch,
        host: desk,
    };
    let outcome = execute_run(&plan, &target, ctx).map_err(failed)?;
    let entry = session.branch_head(target.branch())?.unwrap_or(target.run_entry());
    Ok(Ok((entry, target.branch().to_owned(), outcome)))
}

/// The result document of a finished run.
fn answer(
    (branch, whereabouts): (&str, &str),
    stage: String,
    (digest, version): (CValue, CValue),
    o: &RunOutcome,
) -> CValue {
    let text = |s: &str| CValue::Str(s.to_owned());
    let obj = |pairs: Vec<(&str, CValue)>| {
        CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
    };
    let error = o.error.as_ref().map(|(code, detail)| {
        let why = said(code, detail);
        let advice = why.advice.as_deref().map_or(CValue::Null, text);
        obj(vec![("advice", advice), ("code", text(code)), ("detail", detail.clone()), ("text", text(&why.text))])
    });
    obj(vec![
        ("branch", text(branch)),
        ("error", error.unwrap_or(CValue::Null)),
        ("failed_step", o.failed_step.as_ref().map_or(CValue::Null, |s| s.to_value())),
        ("outcome", text(o.outcome.outcome().as_str())),
        ("program_digest", digest),
        ("program_version", version),
        ("run_id", text(&o.run_id.to_string())),
        ("stage", text(&stage)),
        ("steps_missing", o.steps_missing.as_deref().map_or(CValue::Null, text)),
        ("steps_run", CValue::Num(o.steps_run as f64)),
        ("unrecorded_files", CValue::Arr(o.unrecorded_files.iter().map(UnrecordedFile::to_value).collect())),
        ("warnings", warnings(o)),
        ("whereabouts", text(whereabouts)),
    ])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Who asked for a batch is not told to send it again, which would begin another one.
    #[test]
    fn a_batch_that_is_cut_short_says_how_to_go_on() {
        let id = Uuid7::parse("019a9a9b-0004-7001-8000-000000000001").unwrap();
        for e in [
            BusError::Internal(InternalReason::JournalUnavailable, Detail::new("no room")),
            // Also if a step was refused, such as after the clock was put back.
            BusError::Precondition(PreconditionReason::False, Detail::new("no room")),
            BusError::Conflict(ConflictReason::ExpectedHeadMismatch, Detail::new("no room")),
        ] {
            let said = cut_short(id, e.clone());
            assert_eq!((said.code().as_str(), said.reason()), (e.code().as_str(), e.reason()));
            let text = said.detail().as_untrusted_str();
            assert!(text.contains(&format!("resume-batch --batch {id}")) && text.ends_with("no room"), "{text}");
        }
    }
}
