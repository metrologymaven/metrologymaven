//! The handlers of `job.*` (`CORE.JOB.CMD`).
//!
//! Jobs live in the process that runs them, and so does what these commands know. No command of this build
//! starts a job through this scheduler yet: `fid` runs each command to its end, and the chunk jobs of a
//! scan have a scheduler of their own ([`crate::scan`]) which belongs to the program that embeds it. So the
//! list is empty and every job ID is unknown until a command submits one with [`JobHost::service`], and each
//! command here says so ([`NO_JOBS`]). For the same reason there is no log of jobs: the sink of the scheduler
//! takes nothing down.

use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use fid_bus::error::{BusError, Detail, InternalReason, PolicyReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::principal::Principal;
use fid_canon::{digest_bytes, CValue};
use fid_jobs::{
    command_defs, Caller, CancelToken, JobService, Jobs, JobsConfig, NullLifecycleSink, PrincipalId, PrincipalKind,
    Progress, SystemClock, WaitParams, WaitResult, LIST_JOBS, SHOW_STATUS, WAIT_JOB,
};

use crate::lifecycle::Warnings;
use crate::sources::{FreeParts, ProjectParts};

/// Why there are none, for the user. To be shown only while no job was started, once a command starts one.
const NO_JOBS: &str = "no command of this version runs in the background yet, so there are no jobs";

/// How often a command that waits looks whether its call is cancelled (D-093).
const LOOK: Duration = Duration::from_millis(100);

/// The scheduler of this process, started by the first command that asks for it.
#[derive(Default)]
pub(crate) struct JobHost(OnceLock<Result<JobService<()>, String>>);

impl fmt::Debug for JobHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobHost").field("started", &self.0.get().is_some()).finish()
    }
}

impl JobHost {
    pub(crate) fn service(&self) -> Result<&JobService<()>, BusError> {
        let started = self.0.get_or_init(|| {
            let jobs = Jobs::new(JobsConfig::default(), Arc::new(NullLifecycleSink)).map_err(|e| e.to_string())?;
            JobService::new(jobs).map_err(|e| e.to_string())
        });
        started.as_ref().map_err(|e| BusError::Internal(InternalReason::HandlerFailed, Detail::new(e)))
    }
}

/// The caller as the owner of jobs. The name of a user may have capitals, which an owner's may not, and
/// folding them could make two users one: the digest of the name stands for it.
fn caller(principal: &Principal) -> Result<Caller, BusError> {
    let kind = match principal.kind() {
        fid_types::PrincipalKind::Human => PrincipalKind::Human,
        fid_types::PrincipalKind::Agent => PrincipalKind::Agent,
        fid_types::PrincipalKind::Script => PrincipalKind::Script,
        _ => return Err(BusError::Policy(PolicyReason::ClassForbidden, Detail::new("no jobs for this principal"))),
    };
    let id = digest_bytes(principal.id().as_str().as_bytes()).to_string();
    Ok(Caller::new(kind, PrincipalId::parse(&id)?))
}

/// Waits for the job, in steps so short that a call which is cancelled ends at once for a person.
fn wait(
    jobs: &JobService<()>,
    caller: &Caller,
    params: &WaitParams,
    never: &CancelToken,
    ctx: &HandlerCtx,
) -> Result<WaitResult, HandlerError> {
    let start = Instant::now();
    loop {
        let left = params.timeout.saturating_sub(start.elapsed());
        let step = WaitParams { timeout: left.min(LOOK), ..*params };
        let found = jobs.wait_job(caller, &step, never)?;
        if !found.timed_out || left <= LOOK {
            return Ok(found);
        }
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
    }
}

struct JobCommand {
    id: &'static str,
    host: Arc<JobHost>,
    warnings: Warnings,
}

impl JobCommand {
    fn answer(&self, params: &CValue, ctx: &HandlerCtx) -> Result<CValue, HandlerError> {
        let (jobs, caller) = (self.host.service()?, caller(ctx.principal())?);
        self.warnings.say(NO_JOBS.to_owned());
        // The token of the scheduler is one of its own, which nobody sets for a call: [`wait`] asks that of the bus.
        let never = Progress::new(Arc::new(SystemClock::new())).cancel_token();
        if self.id == WAIT_JOB {
            return Ok(wait(jobs, &caller, &WaitParams::from_value(params)?, &never, ctx)?.to_value());
        }
        Ok(jobs.invoke(&caller, self.id, params, &never)?.result)
    }
}

impl Handler for JobCommand {
    fn run(&self, _: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(params.value(), ctx).map(|_| Vec::new())
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.answer(params.value(), ctx).map(|found| (Vec::new(), Some(found)))
    }
}

fn register(set: &mut HandlerSet, ids: &[&'static str], parts: &FreeParts) -> Result<(), BusError> {
    let defs = command_defs()
        .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())))?;
    for id in ids {
        let command = JobCommand { id, host: Arc::clone(&parts.jobs), warnings: parts.life.warnings.clone() };
        set.register(crate::reads::definition(&defs, id)?, Box::new(command))?;
    }
    Ok(())
}

/// The three reads, which need no project.
pub(crate) fn free(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    register(set, &[LIST_JOBS, SHOW_STATUS, WAIT_JOB], parts)
}

/// The same reads with a project. `job.cancel_job@1` is not wired: its precondition asks who owns the job,
/// which the bus is not told here, and there is no job to cancel.
pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, &[LIST_JOBS, SHOW_STATUS, WAIT_JOB], &parts.free)
}
