//! Two-phase long-running job hand-off seam (`CORE.BUS.PIPE.STAGE` REQ-004, REQ-005, AC-4,
//! AC-5) and RAII [`PreparedBatch`] orchestration (REQ-011, AC-11).
//!
//! Because `fid-jobs` depends on `fid-bus`, `fid-bus` defines the inverted [`JobScheduler`]
//! trait here and `fid-jobs::bus_adapter::BusJobScheduler` implements it over `fid_jobs::Jobs`.
//!
//! Splitting each submitted job into two closures — [`SubmittedJob::work`] (Stage 6 handler
//! running on a worker thread) and [`SubmittedJob::commit`] (Stage 7+8 running strictly after
//! `Jobs` atomically transitions the job to `Succeeded`) — eliminates cancel/timeout-during-commit
//! split-brain while ensuring any dropped [`JobWorkOutput`] automatically discards staged
//! [`PreparedFile`]s.

use super::egress::run_cloned_handler_with_permits;
use super::{
    check_agent_branch_with_sid, invariant, is_read, unset_time, BusHandle, CommandResult, IdempotencyKindOwned,
    Invocation, PendingAgentCreate, Router, Stage, TargetOwned,
};
use crate::error::{BusError, ConflictReason, Detail, PreconditionReason};
use crate::handler::{check_events_for, CancelToken, Event, HandlerCtx, PreparedFile, StateView};
use crate::policy::egress::EgressApproval;
use crate::policy::fs::no_full_paths;
use crate::principal::{Principal, PrincipalKind};
use crate::route::{IdempotencyDecision, RouteTarget, SessionHandle};
use crate::validate::Validated;
use fid_canon::{CValue, Digest};
use fid_journal::branch::{BranchName, EventSource, SessionId as JournalSessionId};
use fid_journal::stream::Locality;
use fid_journal::DraftBody;
use fid_registry::{CommandDef, FsEffect};
use fid_types::CommandId;
use fid_uuid::Uuid;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

/// Priority class of a long-running bus job (`CORE.JOB.SCHED`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BusJobClass {
    Interactive,
    Batch,
}

/// Optional per-call scheduling overrides carried in [`ExecuteExtras`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BusJobOpts {
    pub class: Option<BusJobClass>,
    pub timeout: Option<Duration>,
}

/// Metadata handed to [`JobScheduler::submit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobMeta {
    pub command: CommandId,
    pub principal_kind: PrincipalKind,
    pub class: BusJobClass,
    pub timeout: Option<Duration>,
}

/// Stage 6 output awaiting deferred Stage 7+8 strictly after the job ends `succeeded`.
///
/// Drop-safe: if a job is cancelled, times out, fails, or is dropped before commit, `Drop`
/// discards every staged [`PreparedFile`] automatically.
pub struct JobWorkOutput {
    pub(crate) events: Vec<Event>,
    pub(crate) result: Option<CValue>,
    pub(crate) prepared: Vec<Box<dyn PreparedFile>>,
}

impl fmt::Debug for JobWorkOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobWorkOutput")
            .field("events", &self.events.len())
            .field("has_result", &self.result.is_some())
            .field("prepared", &self.prepared.len())
            .finish()
    }
}

impl Drop for JobWorkOutput {
    fn drop(&mut self) {
        for file in self.prepared.drain(..) {
            file.discard();
        }
    }
}

/// Stage 6 worker closure executed by the job scheduler.
pub type JobWork = Box<dyn FnOnce(&CancelToken) -> Result<JobWorkOutput, BusError> + Send + 'static>;

/// Deferred Stage 7+8 closure executed strictly after the job atomically transitions to `succeeded`.
pub type JobCommit = Box<dyn FnOnce(JobWorkOutput) -> Result<CommandResult, BusError> + Send + 'static>;

/// Two-phase job submission produced by [`crate::pipeline::Bus::execute_with`].
pub struct SubmittedJob {
    pub meta: JobMeta,
    pub work: JobWork,
    pub commit: JobCommit,
}

impl fmt::Debug for SubmittedJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubmittedJob").field("meta", &self.meta).finish_non_exhaustive()
    }
}

/// Inverted job-scheduler seam implemented above `fid-bus` (e.g. `fid_jobs::BusJobScheduler`).
pub trait JobScheduler: Send + Sync {
    /// Submits `job` and returns its job ID immediately (REQ-004, AC-4 `< 10 ms`).
    fn submit(&self, job: SubmittedJob) -> Result<Uuid, BusError>;
}

/// Supplies an owned, thread-safe [`StateView`] snapshot for long-running background jobs when
/// [`ExecuteExtras::owned_view`] and [`StateView::snapshot`] are not supplied.
pub trait StateSnapshotProvider: Send + Sync {
    /// Returns a snapshot pinned to `branch` at `expected_head` (`snapshot.head()` must equal
    /// `expected_head`, else `conflict/head_moved`).
    fn snapshot(&self, branch: &str, expected_head: Digest) -> Result<Arc<dyn StateView + Send + Sync>, BusError>;
}

/// Optional per-call inputs that cannot live on `Clone` [`Invocation`] or borrowed
/// [`crate::pipeline::Call`].
#[derive(Default)]
pub struct ExecuteExtras {
    /// Single-use human egress approval (`CORE.BUS.POL.EGRESS`), consumed by value.
    pub egress_approval: Option<EgressApproval>,
    /// Owned state snapshot for a long-running background job (must match `call.view.head()`).
    pub owned_view: Option<Arc<dyn StateView + Send + Sync>>,
    /// Optional priority class and timeout overrides for a long-running job.
    pub job_opts: Option<BusJobOpts>,
}

impl fmt::Debug for ExecuteExtras {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecuteExtras")
            .field("has_egress_approval", &self.egress_approval.is_some())
            .field("has_owned_view", &self.owned_view.is_some())
            .field("job_opts", &self.job_opts)
            .finish()
    }
}

/// RAII batch of [`PreparedFile`] handles ensuring EVERY early-return `?`, error, cancel,
/// conflict, or panic path discards all unplaced temporary files (`REQ-011`, `AC-11`).
pub(crate) struct PreparedBatch {
    files: Vec<Box<dyn PreparedFile>>,
}

impl PreparedBatch {
    pub(crate) fn new(files: Vec<Box<dyn PreparedFile>>) -> Self {
        PreparedBatch { files }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Places every prepared file in order STRICTLY AFTER the journal commit succeeded.
    /// If file `k` fails to place, discards remaining unplaced files `k+1..` and returns the
    /// placement error without poisoning the bus.
    pub(crate) fn place_all(&mut self) -> Result<(), BusError> {
        let mut iter = self.files.drain(..);
        while let Some(file) = iter.next() {
            if let Err(e) = file.place() {
                for rem in iter {
                    rem.discard();
                }
                return Err(e);
            }
        }
        Ok(())
    }
}

impl Drop for PreparedBatch {
    fn drop(&mut self) {
        for file in self.files.drain(..) {
            file.discard();
        }
    }
}

/// Checks Stage 7 prepared-file invariants (`REQ-011`): prepared files are allowed ONLY for
/// live (non-dry-run), commit-class (`!read`) commands declaring `fs_effect: write_root`.
pub(crate) fn check_prepared_allowed(
    prepared: &PreparedBatch,
    def: &CommandDef,
    dry_run: bool,
    read: bool,
) -> Result<(), BusError> {
    if !prepared.is_empty() && (dry_run || read || def.fs_effect != FsEffect::WriteRoot) {
        return Err(invariant(&format!(
            "{}@{} returned prepared files illegally (fs_effect={}, dry_run={dry_run}, read={read})",
            def.id,
            def.major,
            def.fs_effect.as_str()
        )));
    }
    Ok(())
}

/// Thread-safe RAII guard for a tentative `agent/<client>/<n>` reservation moved across threads
/// into a long-running job's [`JobCommit`] closure.
pub(crate) struct OwnedReservationGuard {
    router: Arc<dyn Router>,
    session: SessionHandle,
    branch: Option<BranchName>,
}

impl OwnedReservationGuard {
    pub(crate) fn new(router: Arc<dyn Router>, session: SessionHandle, branch: Option<BranchName>) -> Self {
        OwnedReservationGuard { router, session, branch }
    }

    pub(crate) fn confirm(&mut self) {
        if let Some(branch) = self.branch.take() {
            self.router.confirm_agent_branch_by_handle(self.session, &branch);
        }
    }
}

impl Drop for OwnedReservationGuard {
    fn drop(&mut self) {
        if let Some(branch) = self.branch.take() {
            self.router.release_tentative_branch_by_handle(self.session, &branch);
        }
    }
}

/// Deferred commit state moved into [`JobCommit`] for a commit-class long-running job.
pub(crate) struct DeferredCommitState {
    pub(crate) route: RouteTarget,
    pub(crate) branch: String,
    pub(crate) head: Digest,
    pub(crate) coedited: bool,
    pub(crate) create_agent_branch: Option<PendingAgentCreate>,
    pub(crate) idempotency: Option<(String, Digest)>,
    pub(crate) idem_kind: IdempotencyKindOwned,
    pub(crate) reservation: OwnedReservationGuard,
    pub(crate) agent_sid: Option<JournalSessionId>,
    pub(crate) approval: Option<Event>,
}

/// Deferred read state moved into [`JobCommit`] for a read-class (`R0`/`R1`) long-running job.
pub(crate) struct DeferredReadState {
    pub(crate) branch: String,
    pub(crate) locality: Locality,
}

/// Either commit-class or read-class deferred completion state.
pub(crate) enum DeferredMode {
    Commit(Box<DeferredCommitState>),
    Read(DeferredReadState),
}

/// Builds the two-phase [`SubmittedJob`] for a long-running command whose Stages 1..=5 have
/// already passed synchronously.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_submitted_job(
    bus: BusHandle,
    inv: Invocation,
    principal: Principal,
    def: CommandDef,
    validated: Validated,
    seed: u64,
    base_ctx: HandlerCtx,
    owned_view: Arc<dyn StateView + Send + Sync>,
    mode: DeferredMode,
    job_opts: Option<BusJobOpts>,
) -> Result<SubmittedJob, BusError> {
    let (cmd_id, handler_def, handler) = bus.handlers.entry_cloned(inv.command.as_str())?;
    let default_class =
        if principal.kind() == PrincipalKind::Human { BusJobClass::Interactive } else { BusJobClass::Batch };
    let opts = job_opts.unwrap_or_default();
    let meta = JobMeta {
        command: inv.command.clone(),
        principal_kind: principal.kind(),
        class: opts.class.unwrap_or(default_class),
        timeout: opts.timeout,
    };

    let commit_ctx = base_ctx.clone();
    let bus_work = bus.clone();
    let def_work = def.clone();
    let params_work = validated.params().clone();
    let work: JobWork = Box::new(move |cancel: &CancelToken| {
        if cancel.is_cancelled() {
            return Err(BusError::Cancelled(
                crate::error::CancelledReason::Requested,
                Detail::new("cancel requested before handler"),
            ));
        }
        bus_work.probe.enter(Stage::Handler)?;
        let ctx = base_ctx.with_cancel(cancel.clone());
        let outcome = run_cloned_handler_with_permits(
            handler.as_ref(),
            &def_work,
            owned_view.as_ref(),
            &params_work,
            &ctx,
            bus_work.handshake_hosts.as_deref(),
            (&bus_work.table, &bus_work.handlers),
        )?;
        Ok(JobWorkOutput { events: outcome.events, result: outcome.result, prepared: outcome.prepared })
    });

    let commit: JobCommit = Box::new(move |mut output: JobWorkOutput| {
        let mut prepared = PreparedBatch::new(std::mem::take(&mut output.prepared));
        let raw_events = std::mem::take(&mut output.events);
        let result = output.result.take();
        let read = is_read(def.side_effect);

        match mode {
            DeferredMode::Read(rstate) => {
                bus.probe.enter(Stage::Effects)?;
                check_prepared_allowed(&prepared, &def, false, true)?;
                let checked = check_events_for(cmd_id, &handler_def, raw_events, &principal)?;
                let (_, _, events) = checked.into_parts();
                no_full_paths(&def, &inv.params, validated.entry_params(), &events, commit_ctx.record())?;
                if let Some(ref val) = result {
                    bus.table.validate_result_for_id(&inv.command, val)?;
                }
                let sources = vec![EventSource::Handler; events.len()];
                bus.hand_off_read_owned(
                    &rstate.branch,
                    rstate.locality,
                    &inv,
                    &principal,
                    &def,
                    &validated,
                    seed,
                    events,
                    &sources,
                    result,
                )
            }
            DeferredMode::Commit(cstate) => {
                let mut cstate = *cstate;
                // Re-acquire per-branch FIFO writer ticket (strict lock order: BranchTicket -> commit_lock).
                let ticket = bus.sync.branch_locks.acquire(&cstate.route.branch)?;
                bus.refuse_if_poisoned()?;
                // Re-verify co-editing / agent-branch authority across the async job window.
                check_agent_branch_with_sid(
                    &principal,
                    &cstate.route,
                    cstate.agent_sid.as_ref(),
                    bus.branches.as_deref(),
                    (inv.command.as_str(), bus.journal.as_ref()),
                )?;
                // Re-check idempotency in case an identical retry committed while the job ran.
                if let Some((ref key, req_args)) = cstate.idempotency {
                    match bus.check_idempotency(&cstate.branch, key, req_args, cstate.idem_kind.as_borrowed())? {
                        IdempotencyDecision::Replay { entry, result: rep_res, events: rep_events } => {
                            drop(prepared);
                            return Ok(CommandResult::Done {
                                result: rep_res,
                                events: rep_events,
                                entry: Some(entry),
                                activity: None,
                            });
                        }
                        IdempotencyDecision::Proceed => {}
                    }
                }
                // Re-check branch head before Stage 7+8 (REQ-005, AC-5).
                match &cstate.create_agent_branch {
                    Some(create) => {
                        if let Some(existing) = bus.journal.branch_head(&cstate.branch)? {
                            return Err(BusError::Conflict(
                                ConflictReason::HeadMoved,
                                Detail::new(&format!(
                                    "branch {} already has entry {existing} before lazy creation",
                                    cstate.branch
                                )),
                            ));
                        }
                        let fork_now = bus.fork_head(create.fork_from_branch.as_str())?;
                        if fork_now != create.fork_from {
                            return Err(BusError::Conflict(
                                ConflictReason::HeadMoved,
                                Detail::new(&format!(
                                    "fork source branch {} moved from {} to {fork_now}",
                                    create.fork_from_branch, create.fork_from
                                )),
                            ));
                        }
                    }
                    None => {
                        let current_head = bus.resolve_branch_head(&cstate.branch)?;
                        if current_head != cstate.head {
                            return Err(BusError::Conflict(
                                ConflictReason::HeadMoved,
                                Detail::new(&format!(
                                    "branch {} moved from {} to {current_head} while job ran",
                                    cstate.branch, cstate.head
                                )),
                            ));
                        }
                    }
                }

                // Stage 7: effects check + result_schema + prepared-file guard.
                bus.probe.enter(Stage::Effects)?;
                check_prepared_allowed(&prepared, &def, false, read)?;
                let checked = check_events_for(cmd_id, &handler_def, raw_events, &principal)?;
                let (_, _, mut events) = checked.into_parts();
                no_full_paths(&def, &inv.params, validated.entry_params(), &events, commit_ctx.record())?;
                if let Some(ref val) = result {
                    bus.table.validate_result_for_id(&inv.command, val)?;
                }
                let mut sources = vec![EventSource::Handler; events.len()];
                if let Some(a) = cstate.approval.take() {
                    events.push(a);
                    sources.push(EventSource::BusApproval);
                }
                if let Some(ref create) = cstate.create_agent_branch {
                    let created = bus.plan_lazy_branch_event(create)?;
                    events.insert(0, created);
                    sources.insert(0, EventSource::BusRoute);
                }

                // Stage 8: commit under commit_lock (carrying consumed_r1 and W3 release protection).
                bus.probe.enter(Stage::Commit)?;
                let mut draft = bus.command_draft(
                    &principal,
                    &def,
                    &validated,
                    &events,
                    &sources,
                    &cstate.branch,
                    &bus.stream,
                    seed,
                    inv.consumed_r1.clone(),
                    &inv,
                    unset_time(),
                )?;
                draft.agent_coedited = cstate.coedited;
                if let DraftBody::Command(c) = &mut draft.body {
                    c.replay = bus.replay_record(commit_ctx.record(), principal.channel())?;
                    commit_ctx.record().add_algorithms(&mut c.algorithms)?;
                }
                let mut target = TargetOwned {
                    route: cstate.route,
                    branch: cstate.branch,
                    head: cstate.head,
                    coedited: cstate.coedited,
                    create_agent_branch: cstate.create_agent_branch,
                    idempotency: cstate.idempotency,
                    reservation: cstate.reservation,
                    _ticket: ticket,
                };
                let hash = bus.commit_owned(
                    &mut target,
                    &commit_ctx,
                    cstate.agent_sid.as_ref(),
                    draft,
                    &mut events,
                    result.as_ref(),
                )?;
                // Strictly after commit succeeded: place prepared files (REQ-011, AC-11).
                prepared.place_all()?;
                Ok(CommandResult::Done { result, events, entry: Some(hash), activity: None })
            }
        }
    });

    Ok(SubmittedJob { meta, work, commit })
}

/// Validates that `scheduler` and an owned [`StateView`] snapshot matching `expected_head`
/// are available before spawning a background job (fail-closed, zero orphan jobs).
pub(crate) fn resolve_owned_view(
    extras_view: Option<Arc<dyn StateView + Send + Sync>>,
    call_view: &dyn StateView,
    provider: Option<&dyn StateSnapshotProvider>,
    branch: &str,
    expected_head: Digest,
) -> Result<Arc<dyn StateView + Send + Sync>, BusError> {
    let view = match extras_view.or_else(|| call_view.snapshot()) {
        Some(v) => v,
        None => match provider {
            Some(p) => p.snapshot(branch, expected_head)?,
            None => {
                return Err(BusError::Precondition(
                    PreconditionReason::CapabilityMissing,
                    Detail::new("long-running command requires an owned StateView snapshot"),
                ));
            }
        },
    };
    let snap_head = view.head();
    if snap_head != expected_head {
        return Err(BusError::Conflict(
            ConflictReason::HeadMoved,
            Detail::new(&format!(
                "owned state view snapshot is at {snap_head}, expected {expected_head} for branch {branch}"
            )),
        ));
    }
    Ok(view)
}
