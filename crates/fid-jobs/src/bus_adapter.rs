//! [`BusJobScheduler`]: implements [`fid_bus::pipeline::JobScheduler`] on top of [`Jobs`]
//! (`CORE.BUS.PIPE.STAGE` REQ-004, REQ-005, AC-4, AC-5).
//!
//! Runs Stage 6 ([`SubmittedJob::work`]) inside a [`Jobs`] worker thread with a zero-polling
//! [`fid_bus::CancelToken`] bridge, then runs Stage 7+8 ([`SubmittedJob::commit`]) on a
//! dedicated committer thread strictly AFTER [`Jobs`] atomically transitions the job to
//! [`JobState::Succeeded`] and [`Jobs::take_result`] returns `Some(JobWorkOutput)`.
//!
//! Cancellation, timeout, or handler failure drops both the [`JobWorkOutput`] (inside [`Jobs`])
//! and the pending [`JobCommit`] closure without ever invoking Stage 7+8 — discarding any
//! staged prepared files and releasing any tentative `agent/<client>/<n>` branch reservation.

use crate::sched::{
    Execution, HandlerError, JobClass, JobErrorCode, JobId, JobOpts, JobRecord, JobState, Jobs, JobsConfig,
    LifecycleEvent, LifecycleSink, NullLifecycleSink, PrincipalKind,
};
use fid_bus::error::{BusError, CancelledReason, Detail, InternalReason, PreconditionReason};
use fid_bus::pipeline::{BusJobClass, CommandResult, JobCommit, JobScheduler, JobWorkOutput, SubmittedJob};
use fid_bus::principal::PrincipalKind as BusPrincipalKind;
use fid_uuid::Uuid;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

enum AdapterMsg {
    Terminal { id: JobId, state: JobState, error: Option<JobErrorCode> },
    Shutdown,
}

struct PendingEntry {
    commit: JobCommit,
    work_err: Arc<Mutex<Option<BusError>>>,
}

#[derive(Default)]
struct AdapterState {
    pending: BTreeMap<JobId, PendingEntry>,
    early_terminal: BTreeMap<JobId, (JobState, Option<JobErrorCode>)>,
    outcomes: BTreeMap<JobId, Result<CommandResult, BusError>>,
    ended_order: VecDeque<JobId>,
}

struct AdapterShared {
    state: Mutex<AdapterState>,
    cv: Condvar,
    retain_ended: usize,
}

struct ForwardSink {
    downstream: Arc<dyn LifecycleSink>,
    tx: Mutex<Sender<AdapterMsg>>,
}

impl LifecycleSink for ForwardSink {
    fn emit(&self, event: &LifecycleEvent) {
        self.downstream.emit(event);
        if event.to.is_terminal() {
            let _ = lock(&self.tx).send(AdapterMsg::Terminal { id: event.job, state: event.to, error: event.error });
        }
    }
}

fn map_principal(kind: BusPrincipalKind) -> PrincipalKind {
    match kind {
        BusPrincipalKind::Human => PrincipalKind::Human,
        BusPrincipalKind::Agent => PrincipalKind::Agent,
        BusPrincipalKind::Script | BusPrincipalKind::Service | BusPrincipalKind::Device | BusPrincipalKind::System => {
            PrincipalKind::Script
        }
    }
}

fn map_class(class: BusJobClass) -> JobClass {
    match class {
        BusJobClass::Interactive => JobClass::Interactive,
        BusJobClass::Batch => JobClass::Batch,
    }
}

fn map_submit_err(err: JobErrorCode) -> BusError {
    match err {
        JobErrorCode::QueueFull => BusError::Precondition(PreconditionReason::False, Detail::new("job queue is full")),
        other => BusError::Internal(
            InternalReason::HandlerFailed,
            Detail::new(&format!("job scheduler refused submission: {other}")),
        ),
    }
}

fn run_committer(jobs: Arc<Jobs<JobWorkOutput>>, shared: Arc<AdapterShared>, rx: Receiver<AdapterMsg>) {
    while let Ok(msg) = rx.recv() {
        let (id, state, error) = match msg {
            AdapterMsg::Shutdown => break,
            AdapterMsg::Terminal { id, state, error } => (id, state, error),
        };
        let pending = {
            let mut st = lock(&shared.state);
            match st.pending.remove(&id) {
                Some(entry) => entry,
                None => {
                    if !st.outcomes.contains_key(&id) {
                        st.early_terminal.insert(id, (state, error));
                    }
                    continue;
                }
            }
        };
        let outcome = match state {
            JobState::Succeeded => match jobs.take_result(id) {
                Some(output) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (pending.commit)(output)))
                    .unwrap_or_else(|_| {
                        Err(BusError::Internal(
                            InternalReason::InvariantViolated,
                            Detail::new("deferred job commit panicked; bus may be poisoned"),
                        ))
                    }),
                None => Err(BusError::Internal(
                    InternalReason::InvariantViolated,
                    Detail::new("succeeded job had no takeable work output"),
                )),
            },
            JobState::Cancelled => {
                drop(pending.commit);
                Err(BusError::Cancelled(CancelledReason::Requested, Detail::new("long-running job was cancelled")))
            }
            JobState::Failed => {
                drop(pending.commit);
                if error == Some(JobErrorCode::Timeout) {
                    Err(BusError::Cancelled(CancelledReason::Timeout, Detail::new("long-running job timed out")))
                } else if let Some(saved) = lock(&pending.work_err).take() {
                    Err(saved)
                } else {
                    Err(BusError::Internal(InternalReason::HandlerFailed, Detail::new("long-running job failed")))
                }
            }
            JobState::Queued | JobState::Running => continue,
        };
        let mut st = lock(&shared.state);
        st.outcomes.insert(id, outcome);
        st.ended_order.push_back(id);
        while st.ended_order.len() > shared.retain_ended {
            if let Some(old) = st.ended_order.pop_front() {
                st.outcomes.remove(&old);
            }
        }
        drop(st);
        shared.cv.notify_all();
    }
}

/// Bridges [`fid_bus::pipeline::JobScheduler`] to [`Jobs`] (`CORE.BUS.PIPE.STAGE` REQ-004,
/// REQ-005).
pub struct BusJobScheduler {
    jobs: Arc<Jobs<JobWorkOutput>>,
    shared: Arc<AdapterShared>,
    tx: Mutex<Option<Sender<AdapterMsg>>>,
    committer: Mutex<Option<JoinHandle<()>>>,
}

impl fmt::Debug for BusJobScheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BusJobScheduler").finish_non_exhaustive()
    }
}

impl BusJobScheduler {
    /// Creates a scheduler adapter with [`NullLifecycleSink`].
    pub fn new(config: JobsConfig) -> std::io::Result<Self> {
        Self::with_sink(config, Arc::new(NullLifecycleSink))
    }

    /// Creates a scheduler adapter forwarding all lifecycle events to `sink` before running
    /// deferred commits on terminal transitions.
    pub fn with_sink(config: JobsConfig, sink: Arc<dyn LifecycleSink>) -> std::io::Result<Self> {
        let retain_ended = config.retain_ended.max(1);
        let (tx, rx) = mpsc::channel();
        let forward = Arc::new(ForwardSink { downstream: sink, tx: Mutex::new(tx.clone()) });
        let jobs = Arc::new(Jobs::new(config, forward)?);
        let shared =
            Arc::new(AdapterShared { state: Mutex::new(AdapterState::default()), cv: Condvar::new(), retain_ended });
        let jobs_bg = Arc::clone(&jobs);
        let shared_bg = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("fid-jobs-bus-commit".to_string())
            .spawn(move || run_committer(jobs_bg, shared_bg, rx))?;
        Ok(BusJobScheduler { jobs, shared, tx: Mutex::new(Some(tx)), committer: Mutex::new(Some(handle)) })
    }

    /// Underlying [`Jobs`] scheduler (for status queries, timeout checks, or `JobService`).
    pub fn jobs(&self) -> &Arc<Jobs<JobWorkOutput>> {
        &self.jobs
    }

    /// Current status of `job_id`.
    pub fn status(&self, job_id: Uuid) -> Result<JobRecord, JobErrorCode> {
        self.jobs.status(JobId::from_uuid(job_id))
    }

    /// Requests cancellation of `job_id`.
    pub fn cancel(&self, job_id: Uuid) -> Result<JobState, JobErrorCode> {
        self.jobs.cancel(JobId::from_uuid(job_id))
    }

    /// Returns a clone of the finished commit outcome if available without removing it.
    pub fn outcome(&self, job_id: Uuid) -> Option<Result<CommandResult, BusError>> {
        lock(&self.shared.state).outcomes.get(&JobId::from_uuid(job_id)).cloned()
    }

    /// Takes and removes the finished commit outcome for `job_id`, if available.
    pub fn take_outcome(&self, job_id: Uuid) -> Option<Result<CommandResult, BusError>> {
        lock(&self.shared.state).outcomes.remove(&JobId::from_uuid(job_id))
    }

    /// Waits up to `timeout` for the deferred commit outcome of `job_id`.
    /// Returns `Ok(Some(outcome))` once finished, `Ok(None)` if still running when `timeout`
    /// elapses, or `Err(JobErrorCode::NotFound)` if `job_id` is unknown.
    pub fn wait_outcome(
        &self,
        job_id: Uuid,
        timeout: Duration,
    ) -> Result<Option<Result<CommandResult, BusError>>, JobErrorCode> {
        let jid = JobId::from_uuid(job_id);
        let deadline = Instant::now().checked_add(timeout);
        loop {
            let mut st = lock(&self.shared.state);
            if let Some(outcome) = st.outcomes.get(&jid) {
                return Ok(Some(outcome.clone()));
            }
            let is_pending = st.pending.contains_key(&jid);
            if !is_pending {
                drop(st);
                let _ = self.jobs.status(jid)?;
                st = lock(&self.shared.state);
                if let Some(outcome) = st.outcomes.get(&jid) {
                    return Ok(Some(outcome.clone()));
                }
            }
            let Some(dl) = deadline else {
                drop(self.shared.cv.wait(st).unwrap_or_else(PoisonError::into_inner));
                continue;
            };
            let now = Instant::now();
            if now >= dl {
                return Ok(None);
            }
            let (guard, _) = self
                .shared
                .cv
                .wait_timeout(st, dl.saturating_duration_since(now))
                .unwrap_or_else(PoisonError::into_inner);
            drop(guard);
        }
    }
}

impl JobScheduler for BusJobScheduler {
    fn submit(&self, job: SubmittedJob) -> Result<Uuid, BusError> {
        let SubmittedJob { meta, work, commit } = job;
        let opts = JobOpts {
            class: map_class(meta.class),
            timeout: meta.timeout,
            principal: map_principal(meta.principal_kind),
        };
        let work_err: Arc<Mutex<Option<BusError>>> = Arc::new(Mutex::new(None));
        let work_err_worker = Arc::clone(&work_err);
        let exec = Execution::new(meta.command, move |_sink, j_cancel| {
            let bus_cancel = j_cancel.to_bus_token();
            match work(&bus_cancel) {
                Ok(out) => Ok(out),
                Err(e) => {
                    let detail = e.to_string();
                    *lock(&work_err_worker) = Some(e);
                    if j_cancel.is_cancelled() {
                        Err(HandlerError::Cancelled)
                    } else {
                        Err(HandlerError::Failed(detail))
                    }
                }
            }
        });
        let job_id = self.jobs.submit(exec, opts).map_err(map_submit_err)?;
        let early = {
            let mut st = lock(&self.shared.state);
            st.pending.insert(job_id, PendingEntry { commit, work_err });
            st.early_terminal.remove(&job_id)
        };
        if let Some((state, error)) = early {
            if let Some(ref tx) = *lock(&self.tx) {
                let _ = tx.send(AdapterMsg::Terminal { id: job_id, state, error });
            }
        }
        Ok(job_id.as_uuid())
    }
}

impl Drop for BusJobScheduler {
    fn drop(&mut self) {
        if let Some(tx) = lock(&self.tx).take() {
            let _ = tx.send(AdapterMsg::Shutdown);
        }
        if let Some(handle) = lock(&self.committer).take() {
            let _ = handle.join();
        }
        // Deterministically drop any still-pending `JobCommit` closures so tentative
        // agent-branch reservations are released promptly even if another Arc<Jobs> exists.
        lock(&self.shared.state).pending.clear();
    }
}
