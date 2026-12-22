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
//! The call returns when the run has ended: a `fid` process has no job that outlives it. The run's
//! results stay on its branch. No motion gate is registered here, so a program that moves a machine
//! stops before that step (`motion_unavailable`), and there is no operator to answer a step.

use crate::compose::{Composition, ForkedBus, OpenProject, WORKING_BRANCH};
use fid_bus::error::{BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PolicyReason};
use fid_bus::handler::CancelToken;
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{LocalBus, LocalPort};
use fid_bus::principal::Principal;
use fid_bus::{CommandResult, Invocation};
use fid_bus_api::{ApiReply, BusCall, BusPort};
use fid_canon::{CValue, Digest as EntryHash};
use fid_journal::GENESIS_PREV;
use fid_program::interp::RunEvent;
use fid_program::{Program, Uuid7};
use fid_program_rec::bus::{state_at, ProgramHost};
use fid_registry::Manifest;
use fid_run::bus::{bytes_of, runs_at, PROGRAM_RUN};
use fid_run::{
    execute_run, open_run_target, run_params, Progress, RunBus, RunCtx, RunHost, RunOutcome, RunPlan, RunRecord,
};
use fid_types::CommandId;
use std::cell::RefCell;
use std::collections::BTreeMap;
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
}

impl Session<'_> {
    /// Moves the port to the bus of `branch`; the run's bus is composed when it is first needed.
    fn attach(&self, branch: &str) -> Result<(), BusError> {
        let bus = if branch == WORKING_BRANCH {
            Arc::clone(self.working)
        } else {
            let mut run = self.run.borrow_mut();
            if run.is_none() {
                *run = Some((branch.to_owned(), self.composition.forked_bus(self.open, branch)?));
            }
            match run.as_ref() {
                Some((name, forked)) if name == branch => Arc::clone(&forked.bus),
                _ => return Err(invariant("a run commits to its own branch only")),
            }
        };
        self.port.borrow_mut().attach(bus).map_err(|e| wire(&e))
    }
}

/// An API error as the bus error it came from.
fn wire(e: &fid_bus_api::ApiError) -> BusError {
    BusError::from_wire(e.code(), e.reason(), e.detail()).unwrap_or_else(|| invariant(e.detail()))
}

impl RunBus for Session<'_> {
    fn working_branch(&self, _: &Principal) -> Result<String, BusError> {
        Ok(WORKING_BRANCH.to_owned())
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

    fn execute(&self, principal: &Principal, branch: &str, inv: &Invocation) -> Result<CommandResult, BusError> {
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
        match port.call(&call) {
            ApiReply::Committed { entry, result } => {
                let entry = Some(EntryHash(entry.to_bytes()));
                Ok(CommandResult::Done { result, events: Vec::new(), entry, activity: None })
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

    fn start_run(&self, principal: &Principal, branch: &str, record: &RunRecord) -> Result<CommandResult, BusError> {
        let id = CommandId::parse(PROGRAM_RUN).map_err(|_| invariant("command id"))?;
        let mut inv = Invocation::new(id, run_params(record));
        inv.expected_head = Some(GENESIS_PREV);
        self.execute(principal, branch, &inv)
    }
}

/// The process as the run's host: nobody listens to its events yet, and nobody can answer a step.
struct Quiet;

impl RunHost for Quiet {
    fn event(&mut self, _: &RunEvent, _: Option<Progress>) {}
    fn wait(&mut self, _: &str) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The record in the answer of a dry run of `program.run@1`.
fn planned(result: &CValue) -> Option<RunRecord> {
    let CValue::Obj(o) = result else { return None };
    let Some(CValue::Arr(events)) = o.get("events") else { return None };
    let [CValue::Obj(event)] = events.as_slice() else { return None };
    let Some(CValue::Obj(body)) = event.get("body") else { return None };
    RunRecord::from_value(body.get("record")?).ok()
}

/// Answers a call of `program.run@1` on `port`, which is on `working` (module docs).
pub(crate) fn run(
    composition: &Composition,
    open: &Arc<OpenProject>,
    working: &Arc<LocalBus>,
    port: &mut LocalPort,
    call: &BusCall,
) -> Result<ApiReply, BusError> {
    let tried = port.call(&BusCall { dry_run: true, ..call.clone() });
    let record = match tried {
        ApiReply::DryRun { result } => planned(&result).ok_or_else(|| invariant("the dry run gave no run"))?,
        other => return Ok(other),
    };
    let principal = port.principal().map_err(|e| wire(&e))?;
    let session = Session { composition, open, working, port: RefCell::new(port), run: RefCell::new(None) };
    let done = steps(&session, record, &principal);
    let back = session.attach(WORKING_BRANCH);
    let (entry, branch, outcome) = done?;
    back?;
    let result = Some(answer(&branch, &outcome));
    Ok(ApiReply::Committed { entry: fid_types::Digest::from_bytes(entry.0), result })
}

type Ran = (EntryHash, String, RunOutcome);

fn steps(session: &Session<'_>, record: RunRecord, principal: &Principal) -> Result<Ran, BusError> {
    let host = session.open.programs(session.composition.free_parts(), WORKING_BRANCH);
    let program = {
        let state = state_at(&host, session.open.view()?.as_ref())?;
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
    let target = open_run_target(session, &plan, principal).map_err(failed)?;
    let export = host.manifest().export();
    let manifest = Manifest::from_json(&export.bytes).map_err(|e| invariant(&e.to_string()))?;
    let ctx = RunCtx {
        bus: session,
        program: &program,
        manifest: &manifest,
        manifest_digest: export.digest,
        catalogue: Arc::new(host.manifest().catalogue().clone()),
        gates: Vec::new(),
        cancel: CancelToken::never(),
        host: &mut Quiet,
    };
    let outcome = execute_run(&plan, &target, ctx).map_err(failed)?;
    let entry = session.branch_head(target.branch())?.unwrap_or(target.run_entry());
    Ok((entry, target.branch().to_owned(), outcome))
}

/// The result document of a finished run.
fn answer(branch: &str, o: &RunOutcome) -> CValue {
    let text = |s: &str| CValue::Str(s.to_owned());
    let obj = |pairs: Vec<(&str, CValue)>| {
        CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
    };
    let error = o.error.as_ref().map(|(code, detail)| obj(vec![("code", text(code)), ("detail", detail.clone())]));
    obj(vec![
        ("branch", text(branch)),
        ("error", error.unwrap_or(CValue::Null)),
        ("failed_step", o.failed_step.as_ref().map_or(CValue::Null, |s| s.to_value())),
        ("outcome", text(o.outcome.outcome().as_str())),
        ("run_id", text(&o.run_id.to_string())),
        ("steps_run", CValue::Num(o.steps_run as f64)),
    ])
}
