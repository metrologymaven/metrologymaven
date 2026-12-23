//! The job commands on the bus (spec node `CORE.JOB.CMD`), and the scheduler of the process that
//! they show.
//!
//! **Which jobs.** A [`JobPool`] belongs to a process and is shared by every session on its buses.
//! Jobs live in memory and end with the process. So a program that runs one command and leaves,
//! as `fid` does, has none to show in the next call; one that stays, such as the desktop app or a
//! server of an agent, shows the jobs of all its sessions to a person and its own ones to
//! everybody else.
//!
//! **Cancelling** is journaled first and takes effect after that ([`CancelHook`]), so no job stops
//! without an entry that says who wanted it. A job that has ended, or was asked to stop already, is
//! answered with its status and without an entry (REQ-CORE.JOB.CMD-007).

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fid_bus::error::{BusError, Detail, PolicyReason, PreconditionReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::pipeline::{CommitHook, CommitRecord, StagedFold, Watch};
use fid_bus::principal::Principal;
use fid_bus::PrincipalKind as Kind;
use fid_bus_api::BusCall;
use fid_canon::{digest_bytes, CValue};
use fid_jobs::commands::{
    self, Caller, JobParams, JobService, PrincipalId, WaitParams, CANCEL_JOB, SHOW_STATUS, WAIT_JOB,
};
use fid_jobs::{JobErrorCode, JobId, JobState, Jobs, JobsConfig, NullLifecycleSink, PrincipalKind, Progress};

use fid_registry::PredContext;

use crate::compose::invariant;
use crate::lifecycle::Open;
use crate::sources::{FreeParts, ProjectParts};

/// How often a waiting call looks whether it was cancelled itself.
const WAIT_SLICE: Duration = Duration::from_millis(50);

/// The jobs of a process. The scheduler starts with the first job or question.
#[derive(Clone, Default)]
pub struct JobPool {
    service: Arc<OnceLock<Service>>,
    /// The jobs whose cancellation is in the journal.
    cancelled: Arc<Mutex<BTreeSet<JobId>>>,
    /// Whether the program ends with the command, as `fid` does.
    pub(crate) one_command: bool,
}

#[derive(Clone)]
struct Service {
    jobs: Arc<Jobs<CValue>>,
    service: Arc<JobService<CValue>>,
}

impl std::fmt::Debug for JobPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobPool").field("started", &self.service.get().is_some()).finish()
    }
}

impl JobPool {
    fn started(&self) -> Result<&Service, BusError> {
        if let Some(service) = self.service.get() {
            return Ok(service);
        }
        let jobs = Jobs::new(JobsConfig::default(), Arc::new(NullLifecycleSink));
        let jobs = Arc::new(jobs.map_err(|e| invariant(&format!("the job scheduler did not start: {e}")))?);
        let service = Arc::new(JobService::new(Arc::clone(&jobs))?);
        // Another thread may have been first; its scheduler is the one that counts then.
        Ok(self.service.get_or_init(|| Service { jobs, service }))
    }

    /// The scheduler itself, for waiting on a job and taking its result.
    pub fn jobs(&self) -> Result<Arc<Jobs<CValue>>, BusError> {
        Ok(Arc::clone(&self.started()?.jobs))
    }

    /// The service to submit a job with, so that it has an owner.
    pub fn service(&self) -> Result<Arc<JobService<CValue>>, BusError> {
        Ok(Arc::clone(&self.started()?.service))
    }
}

/// The owner a job of this principal has: the agents of one person are told apart by the client that
/// authenticated, if any did. The ID is hashed: the service takes only lowercase
/// names, and a name of a person has no place in it.
pub fn job_owner(principal: &Principal) -> Result<Caller, BusError> {
    // The window of the app only claims a person, and has the rights of a script (D-072).
    let kind = match principal.rights() {
        Kind::Human => PrincipalKind::Human,
        Kind::Agent => PrincipalKind::Agent,
        Kind::Script => PrincipalKind::Script,
        other => {
            let d = format!("a {} principal has no jobs", other.as_str());
            return Err(BusError::Policy(PolicyReason::ClassForbidden, Detail::new(&d)));
        }
    };
    let mut id = principal.id().as_str().to_string();
    if let Some(client) = principal.client_id() {
        id.push('\0');
        id.push_str(client.as_str());
    }
    let id = digest_bytes(id.as_bytes()).to_string();
    let id = PrincipalId::parse(id.trim_start_matches("sha256:"))?;
    Ok(Caller::new(kind, id))
}

/// What the precondition of `job.cancel_job@1` reads (`fid_bus::port::CallParts::roots_of`).
pub(crate) fn roots_of(
    pool: &JobPool,
    principal: &Principal,
    call: &BusCall,
) -> Result<Option<Box<dyn PredContext>>, BusError> {
    if call.command.as_str() != CANCEL_JOB {
        return Ok(None);
    }
    // Parameters that cannot be read are refused by the bus before the precondition.
    let Ok(JobParams { job }) = JobParams::from_value(&call.params) else { return Ok(None) };
    let context = pool.service()?.cancel_context(&job_owner(principal)?, job);
    context.map(Some).map_err(|e| explained(pool, e))
}

/// A job that is not there, explained where none can be.
fn explained(pool: &JobPool, e: BusError) -> BusError {
    match e {
        BusError::NotFound(reason, detail) if pool.one_command => {
            BusError::NotFound(reason, Detail::new(&format!("{}; {NO_JOBS}", detail.as_untrusted_str())))
        }
        e => e,
    }
}

struct Command {
    id: String,
    pool: JobPool,
    /// Whether an entry can be committed.
    journaled: bool,
}

/// What a program that ends with its command says about jobs.
const NO_JOBS: &str = "this program keeps no jobs after it ends; a job runs within the command that started it";

impl Command {
    fn wait(
        &self,
        service: &JobService<CValue>,
        caller: &Caller,
        params: &CValue,
        ctx: &HandlerCtx,
    ) -> Result<CValue, HandlerError> {
        let WaitParams { job, timeout } = WaitParams::from_value(params)?;
        let never = Progress::with_system_clock().cancel_token();
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let slice = WaitParams { job, timeout: left.min(WAIT_SLICE) };
            let now = service.wait_job(caller, &slice, &never)?;
            if !now.timed_out || left <= WAIT_SLICE {
                return Ok(now.to_value());
            }
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
        }
    }

    /// [`Command::answer`]; a job that is not there is explained where none can be.
    fn answered(
        &self,
        params: &CValue,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        match self.answer(params, ctx, dry_run) {
            Err(HandlerError::Refused(e)) => Err(explained(&self.pool, e).into()),
            answer => answer,
        }
    }

    fn answer(
        &self,
        params: &CValue,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let service = self.pool.service()?;
        let caller = job_owner(ctx.principal())?;
        if self.id == WAIT_JOB {
            return Ok((Vec::new(), Some(self.wait(&service, &caller, params, ctx)?)));
        }
        let never = Progress::with_system_clock().cancel_token();
        if self.id == CANCEL_JOB {
            let job = JobParams::from_value(params)?;
            let status = service.show_status(&caller, &job)?;
            let asked = self.pool.cancelled.lock().map_err(|_| poisoned())?.contains(&job.job);
            if asked || status.state.is_terminal() {
                return Ok((Vec::new(), Some(status.to_value())));
            }
            if !self.journaled && !dry_run {
                let d = "cancelling a job is journaled; open a project for writing";
                return Err(BusError::Precondition(PreconditionReason::False, Detail::new(d)).into());
            }
            let body = [("job".to_string(), CValue::Str(job.job.to_string()))].into();
            let event = Event::new(EventType::new(CANCEL_JOB)?, CValue::Obj(body));
            return Ok((vec![event], Some(status.to_value())));
        }
        let mut done = service.invoke(&caller, &self.id, params, &never)?;
        if let CValue::Obj(o) = &mut done.result {
            if self.pool.one_command && matches!(o.get("jobs"), Some(CValue::Arr(jobs)) if jobs.is_empty()) {
                o.insert("note".to_string(), CValue::Str(NO_JOBS.to_string()));
            }
        }
        Ok((Vec::new(), Some(done.result)))
    }
}

impl Handler for Command {
    fn unchanged(&self, _: &CValue) -> bool {
        // Asked only when there is no event: the job was over, or stopping already.
        true
    }

    fn run(&self, _: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answered(params.value(), ctx, false).map(|(events, _)| events)
    }

    fn run_extended(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.answered(params.value(), ctx, caps.dry_run()).map(|(e, r)| HandlerOutcome::with_result(e, r))
    }
}

fn poisoned() -> BusError {
    invariant("the lock of the cancelled jobs is poisoned")
}

/// Stops a job once the entry that asks for it is in the journal.
pub(crate) struct CancelHook(pub JobPool);

struct StagedCancel<'a> {
    pool: &'a JobPool,
    jobs: Vec<JobId>,
}

impl CommitHook for CancelHook {
    fn name(&self) -> &str {
        "fid-compose cancelled jobs"
    }

    fn watch(&self) -> Watch {
        Watch::Effects([CANCEL_JOB.to_string()].into())
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(StagedCancel { pool: &self.0, jobs: Vec::new() }))
    }
}

impl StagedFold for StagedCancel<'_> {
    fn precommit(&mut self, _: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        for e in events.iter().filter(|e| e.type_id().as_str() == CANCEL_JOB) {
            let job = JobParams::from_value(e.body())?.job;
            // It may have ended since the handler looked: then there is nothing to journal.
            if self.pool.jobs()?.status(job).is_ok_and(|now| now.state.is_terminal()) {
                let d = Detail::new("the job ended just now; there is nothing to cancel any more");
                return Err(BusError::Precondition(PreconditionReason::False, d));
            }
            self.jobs.push(job);
        }
        Ok(())
    }

    fn install(self: Box<Self>) -> Result<(), BusError> {
        let mut cancelled = self.pool.cancelled.lock().map_err(|_| poisoned())?;
        let jobs = self.pool.jobs()?;
        cancelled.extend(self.jobs.iter().filter(|job| stopped(jobs.cancel(**job))));
        Ok(())
    }
}

/// Whether a job is stopped, or will stop, after this answer of the scheduler. It refuses only a job that
/// it has forgotten, and one of those runs no more. Should it ever refuse another one, that job is not
/// shown as cancelled and can be cancelled again. It is no error of the commit: that would refuse every
/// later write to the project until it is opened again, which is too much for one job.
fn stopped(answer: Result<JobState, JobErrorCode>) -> bool {
    matches!(answer, Ok(_) | Err(JobErrorCode::NotFound))
}

fn register(set: &mut HandlerSet, parts: &FreeParts, journaled: bool) -> Result<(), BusError> {
    for def in commands::command_defs().map_err(|e| invariant(&format!("{SHOW_STATUS}: {e}")))? {
        let id = format!("{}@{}", def.id, def.major);
        set.register(def, Box::new(Command { id, pool: parts.jobs.clone(), journaled }))?;
    }
    Ok(())
}

pub(crate) fn free(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    register(set, parts, false)
}

pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, &parts.free, matches!(parts.free.life.open, Some(Open::Writable { .. })))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_cancel_that_fails_ends_neither_the_commit_nor_the_chance_to_try_again() {
        // The scheduler has forgotten the job: that is no error, and it runs no more.
        let pool = JobPool::default();
        let job = JobId::from_uuid(fid_project::Uuid::from_u128(0x0190_a0b0_0000_7000_8000_0000_0000_0001));
        Box::new(StagedCancel { pool: &pool, jobs: vec![job] }).install().unwrap();
        assert!(pool.cancelled.lock().unwrap().contains(&job));
        // Any other refusal does not make a job look stopped.
        for e in [JobErrorCode::HandlerFailed, JobErrorCode::QueueFull, JobErrorCode::Timeout] {
            assert!(!stopped(Err(e)));
        }
        assert!(stopped(Ok(JobState::Running)) && stopped(Ok(JobState::Cancelled)));
    }
}
