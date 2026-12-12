//! [`BusJobScheduler`]: implements [`fid_bus::pipeline::JobScheduler`] on top of [`Jobs`]
//! (`CORE.BUS.PIPE.STAGE` REQ-004, REQ-005, AC-4, AC-5).
//!
//! Runs Stage 6 ([`SubmittedJob::work`]) inside a [`Jobs`] worker thread with a zero-polling
//! [`fid_bus::CancelToken`] bridge, transferring [`JobWorkOutput`] through an adapter-owned slot
//! (immune to [`Jobs`] retention pruning), then runs Stage 7+8 ([`SubmittedJob::commit`]) on a
//! dedicated committer thread strictly AFTER [`Jobs`] atomically transitions the job to
//! [`JobState::Succeeded`].
//!
//! Cancellation, timeout, or handler failure drops both the [`JobWorkOutput`] and the pending
//! [`JobCommit`] closure without ever invoking Stage 7+8 — discarding any staged prepared files
//! and releasing any tentative `agent/<client>/<n>` branch reservation.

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
    work_out: Arc<Mutex<Option<JobWorkOutput>>>,
    work_err: Arc<Mutex<Option<BusError>>>,
}

#[derive(Default)]
struct AdapterState {
    pending: BTreeMap<JobId, PendingEntry>,
    committing: Option<JobId>,
    early_terminal: BTreeMap<JobId, (JobState, Option<JobErrorCode>)>,
    early_terminal_order: VecDeque<(JobId, u64)>,
    early_seq: u64,
    next_submit_token: u64,
    active_submits: BTreeMap<u64, u64>,
    outcomes: BTreeMap<JobId, Result<CommandResult, BusError>>,
    ended_order: VecDeque<JobId>,
}

struct AdapterShared {
    state: Mutex<AdapterState>,
    cv: Condvar,
    retain_ended: usize,
    early_terminal_cap: usize,
}

fn prune_early_terminal(st: &mut AdapterState, cap: usize) {
    let min_active = st.active_submits.values().copied().min();
    while st.early_terminal_order.len() > cap {
        let Some(&(old_id, old_seq)) = st.early_terminal_order.front() else {
            break;
        };
        if min_active.is_some_and(|m| old_seq >= m) {
            // Protected: emitted at or after an in-flight `BusJobScheduler::submit` started.
            break;
        }
        st.early_terminal_order.pop_front();
        st.early_terminal.remove(&old_id);
    }
}

struct SubmitGuard<'a> {
    shared: &'a AdapterShared,
    token: Option<u64>,
}

impl<'a> SubmitGuard<'a> {
    fn enter(shared: &'a AdapterShared) -> Self {
        let mut st = lock(&shared.state);
        let mut token = st.next_submit_token;
        while st.active_submits.contains_key(&token) {
            token = token.wrapping_add(1);
        }
        st.next_submit_token = token.wrapping_add(1);
        let watermark = st.early_seq;
        st.active_submits.insert(token, watermark);
        SubmitGuard { shared, token: Some(token) }
    }

    fn take_token(&mut self) -> Option<u64> {
        self.token.take()
    }
}

impl Drop for SubmitGuard<'_> {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            let mut st = lock(&self.shared.state);
            st.active_submits.remove(&token);
            prune_early_terminal(&mut st, self.shared.early_terminal_cap);
        }
    }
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

fn run_committer(shared: Arc<AdapterShared>, rx: Receiver<AdapterMsg>) {
    while let Ok(msg) = rx.recv() {
        let (id, state, error) = match msg {
            AdapterMsg::Shutdown => break,
            AdapterMsg::Terminal { id, state, error } => (id, state, error),
        };
        if !state.is_terminal() {
            continue;
        }
        let pending = {
            let mut st = lock(&shared.state);
            match st.pending.remove(&id) {
                Some(entry) => {
                    st.committing = Some(id);
                    entry
                }
                None => {
                    if !st.outcomes.contains_key(&id) && st.committing != Some(id) {
                        let seq = st.early_seq;
                        st.early_seq = st.early_seq.saturating_add(1);
                        if st.early_terminal.insert(id, (state, error)).is_some() {
                            st.early_terminal_order.retain(|(x, _)| *x != id);
                        }
                        st.early_terminal_order.push_back((id, seq));
                        prune_early_terminal(&mut st, shared.early_terminal_cap);
                    }
                    continue;
                }
            }
        };
        let PendingEntry { commit, work_out, work_err } = pending;
        let outcome = match state {
            JobState::Succeeded => match lock(&work_out).take() {
                Some(output) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| commit(output)))
                    .unwrap_or_else(|_| {
                        Err(BusError::Internal(
                            InternalReason::InvariantViolated,
                            Detail::new("deferred job commit panicked; bus may be poisoned"),
                        ))
                    }),
                None => {
                    drop(commit);
                    Err(BusError::Internal(
                        InternalReason::InvariantViolated,
                        Detail::new("succeeded job had no takeable work output"),
                    ))
                }
            },
            JobState::Cancelled => {
                drop(lock(&work_out).take());
                drop(commit);
                Err(BusError::Cancelled(CancelledReason::Requested, Detail::new("long-running job was cancelled")))
            }
            JobState::Failed => {
                drop(lock(&work_out).take());
                drop(commit);
                if error == Some(JobErrorCode::Timeout) {
                    Err(BusError::Cancelled(CancelledReason::Timeout, Detail::new("long-running job timed out")))
                } else if let Some(saved) = lock(&work_err).take() {
                    Err(saved)
                } else {
                    Err(BusError::Internal(InternalReason::HandlerFailed, Detail::new("long-running job failed")))
                }
            }
            JobState::Queued | JobState::Running => {
                drop(lock(&work_out).take());
                drop(commit);
                continue;
            }
        };
        let mut st = lock(&shared.state);
        st.committing = None;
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
    jobs: Arc<Jobs<()>>,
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
        let early_terminal_cap = config.max_running.saturating_add(config.queue_cap).max(retain_ended).max(64);
        let (tx, rx) = mpsc::channel();
        let forward = Arc::new(ForwardSink { downstream: sink, tx: Mutex::new(tx.clone()) });
        let jobs = Arc::new(Jobs::new(config, forward)?);
        let shared = Arc::new(AdapterShared {
            state: Mutex::new(AdapterState::default()),
            cv: Condvar::new(),
            retain_ended,
            early_terminal_cap,
        });
        let shared_bg = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("fid-jobs-bus-commit".to_string())
            .spawn(move || run_committer(shared_bg, rx))?;
        Ok(BusJobScheduler { jobs, shared, tx: Mutex::new(Some(tx)), committer: Mutex::new(Some(handle)) })
    }

    /// Underlying [`Jobs`] scheduler (for status queries, timeout checks, or `JobService`).
    pub fn jobs(&self) -> &Arc<Jobs<()>> {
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
        let jid = JobId::from_uuid(job_id);
        let mut st = lock(&self.shared.state);
        let out = st.outcomes.remove(&jid);
        if out.is_some() {
            st.ended_order.retain(|x| *x != jid);
        }
        out
    }

    /// Waits up to `timeout` for the deferred commit outcome of `job_id`.
    /// Returns `Ok(Some(outcome))` once finished, `Ok(None)` if still running when `timeout`
    /// elapses, or `Err(JobErrorCode::NotFound)` if `job_id` is unknown (or its outcome was
    /// already taken or evicted).
    pub fn wait_outcome(
        &self,
        job_id: Uuid,
        timeout: Duration,
    ) -> Result<Option<Result<CommandResult, BusError>>, JobErrorCode> {
        let jid = JobId::from_uuid(job_id);
        let deadline = Instant::now().checked_add(timeout);
        let mut st = lock(&self.shared.state);
        loop {
            if let Some(outcome) = st.outcomes.get(&jid) {
                return Ok(Some(outcome.clone()));
            }
            if !st.pending.contains_key(&jid) && st.committing != Some(jid) {
                return Err(JobErrorCode::NotFound);
            }
            let Some(dl) = deadline else {
                st = self.shared.cv.wait(st).unwrap_or_else(PoisonError::into_inner);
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
            st = guard;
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
        let work_out: Arc<Mutex<Option<JobWorkOutput>>> = Arc::new(Mutex::new(None));
        let work_err: Arc<Mutex<Option<BusError>>> = Arc::new(Mutex::new(None));
        let work_out_worker = Arc::clone(&work_out);
        let work_err_worker = Arc::clone(&work_err);
        let exec = Execution::new(meta.command, move |_sink, j_cancel| {
            let bus_cancel = j_cancel.to_bus_token();
            match work(&bus_cancel) {
                Ok(out) => {
                    if j_cancel.is_cancelled() {
                        drop(out);
                        return Err(HandlerError::Cancelled);
                    }
                    *lock(&work_out_worker) = Some(out);
                    if j_cancel.is_cancelled() {
                        drop(lock(&work_out_worker).take());
                        return Err(HandlerError::Cancelled);
                    }
                    Ok(())
                }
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
        let mut submit_guard = SubmitGuard::enter(&self.shared);
        let job_id = self.jobs.submit(exec, opts).map_err(map_submit_err)?;
        let early = {
            let mut st = lock(&self.shared.state);
            st.pending.insert(job_id, PendingEntry { commit, work_out, work_err });
            let early = st.early_terminal.remove(&job_id);
            if early.is_some() {
                st.early_terminal_order.retain(|(x, _)| *x != job_id);
            }
            if let Some(token) = submit_guard.take_token() {
                st.active_submits.remove(&token);
            }
            prune_early_terminal(&mut st, self.shared.early_terminal_cap);
            early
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
        // Deterministically drop any still-pending `JobCommit` closures and staged work outputs
        // so tentative agent-branch reservations and temp files are released promptly even if
        // another Arc<Jobs> or detached worker thread still exists.
        let pending = {
            let mut st = lock(&self.shared.state);
            st.committing = None;
            std::mem::take(&mut st.pending)
        };
        for entry in pending.into_values() {
            drop(lock(&entry.work_out).take());
            drop(entry.commit);
        }
        self.shared.cv.notify_all();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_types::CommandId;

    #[test]
    fn early_terminal_map_stays_bounded_under_direct_jobs_storm() {
        let cfg = JobsConfig { max_running: 4, queue_cap: 16, retain_ended: 4, ..JobsConfig::default() };
        let sched = BusJobScheduler::new(cfg).unwrap();
        let cap = sched.shared.early_terminal_cap;
        assert_eq!(cap, 64);

        let total = cap + 40;
        let mut last_id = None;
        for _ in 0..total {
            let id = loop {
                let exec = Execution::new(CommandId::parse("test.direct@1").unwrap(), |_sink, _cancel| Ok(()));
                match sched.jobs().submit(exec, JobOpts::default()) {
                    Ok(id) => break id,
                    Err(JobErrorCode::QueueFull) => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(e) => panic!("unexpected submit err: {e}"),
                }
            };
            let _ = sched.jobs().wait(id, Duration::from_secs(5));
            last_id = Some(id);
        }

        // Wait until the committer has processed the final direct job's terminal message.
        let last = last_id.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let st = lock(&sched.shared.state);
            assert!(
                st.early_terminal.len() <= cap,
                "early_terminal grew beyond cap: {} > {cap}",
                st.early_terminal.len()
            );
            assert_eq!(st.early_terminal.len(), st.early_terminal_order.len());
            if st.early_terminal.contains_key(&last) {
                assert_eq!(st.early_terminal.len(), cap);
                break;
            }
            drop(st);
            assert!(Instant::now() < deadline, "committer did not drain direct jobs within 5s");
            std::thread::sleep(Duration::from_millis(2));
        }

        assert_eq!(sched.wait_outcome(last.as_uuid(), Duration::from_secs(2)), Err(JobErrorCode::NotFound));
    }

    #[test]
    fn active_submit_watermark_protects_paused_submit_and_prunes_on_guard_drop() {
        use std::collections::BTreeSet;

        let cfg = JobsConfig { max_running: 4, queue_cap: 16, retain_ended: 1, ..JobsConfig::default() };
        let sched = BusJobScheduler::new(cfg).unwrap();
        let cap = sched.shared.early_terminal_cap;
        assert_eq!(cap, 64);

        let submit_direct = || -> JobId {
            let id = loop {
                let exec = Execution::new(CommandId::parse("test.direct@1").unwrap(), |_sink, _cancel| Ok(()));
                match sched.jobs().submit(exec, JobOpts::default()) {
                    Ok(id) => break id,
                    Err(JobErrorCode::QueueFull) => std::thread::sleep(Duration::from_millis(1)),
                    Err(e) => panic!("unexpected direct submit err: {e}"),
                }
            };
            let _ = sched.jobs().wait(id, Duration::from_secs(5));
            id
        };
        let wait_early = |target: JobId| {
            let dl = Instant::now() + Duration::from_secs(5);
            loop {
                if lock(&sched.shared.state).early_terminal.contains_key(&target) {
                    return;
                }
                assert!(Instant::now() < dl, "committer did not record early_terminal for {target}");
                std::thread::sleep(Duration::from_millis(2));
            }
        };

        // 1. Active guard1 (watermark 0) protects protected_id across > cap direct jobs.
        let guard1 = SubmitGuard::enter(&sched.shared);
        let protected_id = submit_direct();
        let mut last1 = protected_id;
        for _ in 0..(cap + 40) {
            last1 = submit_direct();
        }
        wait_early(last1);
        {
            let st = lock(&sched.shared.state);
            assert!(st.early_terminal.contains_key(&protected_id));
            assert_eq!(st.early_terminal.len(), cap + 41);
            assert_eq!(st.early_terminal.len(), st.early_terminal_order.len());
        }

        // 2. Overlapping guard2 (watermark = cap + 41) protects its own suffix while guard1 still lives.
        let guard2 = SubmitGuard::enter(&sched.shared);
        let guard2_protected_id = submit_direct();
        let mut last2 = guard2_protected_id;
        for _ in 1..(cap + 10) {
            last2 = submit_direct();
        }
        wait_early(last2);
        {
            let st = lock(&sched.shared.state);
            assert_eq!(st.early_terminal.len(), (cap + 41) + (cap + 10));
            assert_eq!(st.early_terminal.len(), st.early_terminal_order.len());
            assert!(st.early_terminal.contains_key(&guard2_protected_id));
        }

        // 3. Dropping guard1 without disarming (simulating Err(QueueFull) or panic unwind)
        //    immediately advances min_active to guard2's watermark -> zero overlapping starvation!
        drop(guard1);
        {
            let st = lock(&sched.shared.state);
            assert_eq!(st.active_submits.len(), 1);
            assert!(!st.early_terminal.contains_key(&protected_id));
            assert!(st.early_terminal.contains_key(&guard2_protected_id));
            assert_eq!(st.early_terminal.len(), cap + 10);
            assert_eq!(st.early_terminal.len(), st.early_terminal_order.len());
        }

        // 4. Dropping guard2 empties active_submits and prunes early_terminal to exact cap.
        drop(guard2);
        {
            let st = lock(&sched.shared.state);
            assert!(st.active_submits.is_empty());
            assert_eq!(st.early_terminal.len(), cap);
            assert_eq!(st.early_terminal_order.len(), cap);
        }

        // 5. Boundary checks: u64::MAX early_seq saturation, next_submit_token wrap + occupied-key
        //    skip, and duplicate JobId bijection.
        {
            let mut st = lock(&sched.shared.state);
            st.early_seq = u64::MAX - 1;
            st.next_submit_token = u64::MAX;
            st.active_submits.insert(0, u64::MAX - 1);
        }
        let g_wrap = SubmitGuard::enter(&sched.shared);
        assert_eq!(g_wrap.token, Some(u64::MAX));
        let g_skip = SubmitGuard::enter(&sched.shared);
        assert_eq!(g_skip.token, Some(1));

        let id_a = JobId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_a001));
        let id_b = JobId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_a002));
        let id_c = JobId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_a003));
        {
            let mut st = lock(&sched.shared.state);
            st.active_submits.remove(&0);
            let push_early = |st: &mut AdapterState, id: JobId| {
                let seq = st.early_seq;
                st.early_seq = st.early_seq.saturating_add(1);
                if st.early_terminal.insert(id, (JobState::Succeeded, None)).is_some() {
                    st.early_terminal_order.retain(|(x, _)| *x != id);
                }
                st.early_terminal_order.push_back((id, seq));
                prune_early_terminal(st, cap);
            };
            push_early(&mut st, id_a); // seq = u64::MAX - 1
            push_early(&mut st, id_b); // seq = u64::MAX
            push_early(&mut st, id_a); // duplicate JobId at saturated u64::MAX
            push_early(&mut st, id_c); // seq = u64::MAX
            for i in 0..cap {
                let extra = JobId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0001_0000 + i as u128));
                push_early(&mut st, extra);
            }
            assert_eq!(st.early_seq, u64::MAX);
            assert!(st.early_terminal.contains_key(&id_a));
            assert!(st.early_terminal.contains_key(&id_b));
            assert!(st.early_terminal.contains_key(&id_c));
            assert_eq!(st.early_terminal.len(), cap + 3);
            assert_eq!(st.early_terminal.len(), st.early_terminal_order.len());
            let unique_ids: BTreeSet<JobId> = st.early_terminal_order.iter().map(|(id, _)| *id).collect();
            assert_eq!(unique_ids.len(), st.early_terminal_order.len());
        }

        drop(g_wrap);
        drop(g_skip);
        {
            let st = lock(&sched.shared.state);
            assert!(st.active_submits.is_empty());
            assert_eq!(st.early_terminal.len(), cap);
            assert_eq!(st.early_terminal_order.len(), cap);
        }
    }

    #[test]
    fn mixed_direct_storm_and_bus_submits_keep_early_terminal_bounded_after_drain() {
        use fid_bus::pipeline::JobMeta;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct StopOnDrop(Arc<AtomicBool>);
        impl Drop for StopOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let cfg = JobsConfig { max_running: 4, queue_cap: 16, retain_ended: 1, ..JobsConfig::default() };
        let sched = Arc::new(BusJobScheduler::new(cfg).unwrap());
        let cap = sched.shared.early_terminal_cap;
        assert_eq!(cap, 64);

        let stop = Arc::new(AtomicBool::new(false));
        let mut submitted: Vec<(Uuid, Arc<AtomicBool>)> = Vec::with_capacity(320);

        std::thread::scope(|scope| {
            let _stop_guard = StopOnDrop(Arc::clone(&stop));

            let mut storm_handles = Vec::new();
            for _ in 0..8 {
                let sched_ref = Arc::clone(&sched);
                let stop_ref = Arc::clone(&stop);
                storm_handles.push(scope.spawn(move || {
                    let cmd = CommandId::parse("test.direct@1").unwrap();
                    while !stop_ref.load(Ordering::Acquire) {
                        let exec = Execution::new(cmd.clone(), |_sink, _cancel| Ok(()));
                        match sched_ref.jobs().submit(exec, JobOpts::default()) {
                            Ok(_) => {}
                            Err(JobErrorCode::QueueFull) => std::thread::yield_now(),
                            Err(e) => panic!("unexpected direct submit err: {e}"),
                        }
                    }
                }));
            }

            let mut contender_handles = Vec::new();
            for t in 0..4u128 {
                let sched_ref = Arc::clone(&sched);
                let stop_ref = Arc::clone(&stop);
                contender_handles.push(scope.spawn(move || {
                    let mut i = t.wrapping_mul(1_000_000);
                    while !stop_ref.load(Ordering::Acquire) {
                        let _ = sched_ref.outcome(Uuid::from_u128(i));
                        i = i.wrapping_add(1);
                    }
                }));
            }

            let mut bus_handles = Vec::new();
            for _ in 0..4 {
                let sched_ref = Arc::clone(&sched);
                let stop_ref = Arc::clone(&stop);
                bus_handles.push(scope.spawn(move || {
                    let cmd = CommandId::parse("test.bus_storm@1").unwrap();
                    let mut local = Vec::with_capacity(80);
                    for _ in 0..80 {
                        let retry_dl = Instant::now() + Duration::from_secs(20);
                        loop {
                            assert!(
                                !stop_ref.load(Ordering::Acquire),
                                "storm stopped unexpectedly during bus submitter run"
                            );
                            let dropped = Arc::new(AtomicBool::new(false));
                            let flag = DropFlag(Arc::clone(&dropped));
                            let job = SubmittedJob {
                                meta: JobMeta {
                                    command: cmd.clone(),
                                    principal_kind: BusPrincipalKind::Human,
                                    class: BusJobClass::Interactive,
                                    timeout: None,
                                },
                                work: Box::new(|_cancel| {
                                    Err(BusError::Internal(InternalReason::HandlerFailed, Detail::new("fast work err")))
                                }),
                                commit: Box::new(move |_out| {
                                    let _keep = flag;
                                    unreachable!("work returned Err so commit must drop without running")
                                }),
                            };
                            match sched_ref.submit(job) {
                                Ok(jid) => {
                                    local.push((jid, dropped));
                                    break;
                                }
                                Err(e) if (e.code().as_str(), e.reason()) == ("precondition", "false") => {
                                    assert!(Instant::now() < retry_dl, "bus submit timed out retrying QueueFull");
                                    std::thread::yield_now();
                                }
                                Err(e) => panic!("unexpected bus submit err: {e}"),
                            }
                        }
                    }
                    local
                }));
            }

            for h in bus_handles {
                submitted.extend(h.join().unwrap());
            }
            stop.store(true, Ordering::Release);
            for h in storm_handles {
                h.join().unwrap();
            }
            for h in contender_handles {
                h.join().unwrap();
            }
        });

        // Drain all Jobs workers to terminal state.
        let drain_dl = Instant::now() + Duration::from_secs(10);
        while sched.jobs().list().iter().any(|r| !r.state.is_terminal()) {
            assert!(Instant::now() < drain_dl, "Jobs workers did not drain within 10s");
            std::thread::sleep(Duration::from_millis(2));
        }

        // Post-storm FIFO sentinel Bus job guarantees run_committer has drained every prior message.
        let sentinel_dropped = Arc::new(AtomicBool::new(false));
        let sentinel_flag = DropFlag(Arc::clone(&sentinel_dropped));
        let sentinel_id = sched
            .submit(SubmittedJob {
                meta: JobMeta {
                    command: CommandId::parse("test.sentinel@1").unwrap(),
                    principal_kind: BusPrincipalKind::Human,
                    class: BusJobClass::Interactive,
                    timeout: None,
                },
                work: Box::new(|_cancel| {
                    Err(BusError::Internal(InternalReason::HandlerFailed, Detail::new("sentinel err")))
                }),
                commit: Box::new(move |_out| {
                    let _keep = sentinel_flag;
                    unreachable!("sentinel work returned Err")
                }),
            })
            .unwrap();
        let sentinel_out = sched.wait_outcome(sentinel_id, Duration::from_secs(10)).unwrap().expect("sentinel outcome");
        assert!(sentinel_out.is_err());
        assert!(sentinel_dropped.load(Ordering::Acquire));

        // White-box invariants strictly BEFORE drop(sched).
        {
            let st = lock(&sched.shared.state);
            assert!(st.active_submits.is_empty(), "active_submits leaked: {:?}", st.active_submits);
            assert!(st.pending.is_empty(), "Bus jobs permanently wedged in pending: {}", st.pending.len());
            assert!(st.committing.is_none());
            assert!(
                st.early_terminal.len() <= cap,
                "early_terminal remained above cap after drain: {} > {cap}",
                st.early_terminal.len()
            );
            assert_eq!(st.early_terminal.len(), st.early_terminal_order.len());
        }

        assert_eq!(submitted.len(), 320);
        for (jid, dropped) in &submitted {
            assert!(dropped.load(Ordering::Acquire), "Bus job {jid} commit closure never dropped");
            assert!(
                !matches!(sched.wait_outcome(*jid, Duration::from_millis(50)), Ok(None)),
                "Bus job {jid} permanently wedged in wait_outcome"
            );
        }
        drop(sched);
    }
}
