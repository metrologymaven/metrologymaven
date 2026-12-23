//! End-to-end integration tests for `CORE.BUS.PIPE.STAGE` AC-4, AC-5, timeout, cancellation,
//! zero-polling CancelToken bridge, lazy agent-branch reservation lifecycle, co-editing TOCTOU
//! revocation, and `write_root` prepared-file placement over `fid_jobs::BusJobScheduler`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::handler::{
    EntityId, EntityRef, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet,
    SettingKey, StagedTempFile, StateView, ValidParams,
};
use fid_bus::pipeline::{
    AppendFailure, AppendOutcome, Bus, BusEnv, BusJobOpts, BusParts, Call, CommandResult, CommitHook, ExecuteExtras,
    Invocation, JobScheduler, RecordJournal, Router, Stage, StageProbe,
};
use fid_bus::policy::projection::RequestId;
use fid_bus::principal::{
    Channel, ChannelKind, ClientId, Identity, OsUser, PrincipalId, SessionId, SessionKey, SessionTable,
};
use fid_bus::route::{branch_session_id, BranchHook, BranchState, SessionRouter};
use fid_bus::validate::{CommandTable, NoRoots};
use fid_canon::{parse, CValue, Digest};
use fid_jobs::{BusJobScheduler, JobErrorCode, JobId, JobState, JobsConfig, ManualClock, Progress};
use fid_journal::branch::{plan_coediting, Actor, BranchName, Branches, BRANCH_CREATED, SET_BRANCH_COEDITING};
use fid_journal::stream::{format_utc, ActivityLog, ActivityLogConfig, Streams};
use fid_journal::{
    build, AppendRequest, Entry, EntryHash, EntryTime, HeaderBody, Manifests, OsSalts, GENESIS_PREV, R1_RESULT_TAG,
};
use fid_registry::{Catalogue, CommandDef, ContextTypes};
use fid_types::{CommandId, Digest as TypesDigest};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MANIFEST: Digest = Digest([0x55; 32]);
const STREAM: &str = "record";
const MAIN: &str = "main";

/// In-memory `RecordJournal` building real hashed `fid_journal::Entry` records (`fid-jobs`
/// intentionally has no dependency on `fid-store`).
#[derive(Default)]
struct MemJournal {
    entries: Mutex<Vec<Entry>>,
}

impl MemJournal {
    fn entries(&self) -> Vec<Entry> {
        self.entries.lock().unwrap().clone()
    }
}

impl RecordJournal for MemJournal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        Ok(self.entries.lock().unwrap().last().map(|e| (e.header.seq, e.header.hash)))
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        Ok(self.entries.lock().unwrap().iter().rev().find(|e| e.header.branch == branch).map(|e| e.header.hash))
    }

    fn branch_names(&self) -> Result<Vec<String>, BusError> {
        let names: BTreeSet<String> = self.entries.lock().unwrap().iter().map(|e| e.header.branch.clone()).collect();
        Ok(names.into_iter().collect())
    }

    fn append(&self, mut req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        let mut list = self.entries.lock().unwrap();
        let (seq, prev) = list.last().map_or((1, GENESIS_PREV), |e| (e.header.seq + 1, e.header.hash));
        if let Some(exp) = req.expected_prev {
            if exp != prev {
                return Err(AppendFailure {
                    error: BusError::Conflict(
                        fid_bus::error::ConflictReason::HeadMoved,
                        fid_bus::Detail::new("expected_prev moved"),
                    ),
                    outcome: AppendOutcome::NotAppended,
                });
            }
        }
        let built = match req.salts.as_mut() {
            Some(s) => build(&req.draft, seq, prev, s),
            None => build(&req.draft, seq, prev, &mut OsSalts),
        }
        .map_err(|e| AppendFailure {
            error: BusError::Internal(
                fid_bus::error::InternalReason::InvariantViolated,
                fid_bus::Detail::new(&e.to_string()),
            ),
            outcome: AppendOutcome::NotAppended,
        })?;
        let hash = built.header.hash;
        list.push(built);
        Ok(hash)
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("fid-jobs-bus-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
        let p = std::path::absolute(std::env::temp_dir().join(name)).unwrap();
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn json(s: &str) -> CValue {
    parse(s.as_bytes()).unwrap()
}

fn cid(s: &str) -> CommandId {
    CommandId::parse(s).unwrap()
}

fn manifests() -> Manifests {
    Manifests { registry: MANIFEST, kernel: Digest([0x22; 32]), kernel_state: None }
}

fn make_def(id: &str, class: &str, fs_effect: &str, effects: &[&str]) -> CommandDef {
    let effs: Vec<CValue> = effects.iter().map(|s| CValue::Str((*s).to_string())).collect();
    let v = CValue::Obj(BTreeMap::from([
        ("id".into(), CValue::Str(id.into())),
        ("major".into(), CValue::Num(1.0)),
        ("title".into(), CValue::Str(format!("Test {id}"))),
        ("description".into(), CValue::Str("Long-running job test command.".into())),
        (
            "params_schema".into(),
            json(
                r#"{"type":"object","additionalProperties":false,"properties":{"label":{"type":"string"},"file":{"type":"string"}}}"#,
            ),
        ),
        ("result_schema".into(), json(r#"{"type":"object"}"#)),
        ("side_effect".into(), CValue::Str(class.into())),
        ("mcp_projection".into(), CValue::Str("exposed".into())),
        ("determinism".into(), CValue::Str("D0".into())),
        ("idempotency".into(), CValue::Str("none".into())),
        ("fs_effect".into(), CValue::Str(fs_effect.into())),
        ("undo".into(), CValue::Str("head_move".into())),
        ("preconditions".into(), CValue::Arr(Vec::new())),
        ("effects".into(), CValue::Arr(effs)),
        ("algorithms".into(), CValue::Arr(Vec::new())),
        ("exposure".into(), json(r#"["cli","gui","mcp"]"#)),
        ("lifecycle".into(), json(r#"{"state":"active","since":"2026-11-21"}"#)),
        ("human_only".into(), CValue::Bool(false)),
        ("network".into(), CValue::Str("none".into())),
        ("web".into(), CValue::Str("available".into())),
        ("cli_bare".into(), CValue::Bool(false)),
    ]));
    CommandDef::from_value(v).unwrap()
}

struct TestChannel {
    kind: ChannelKind,
    identity: Identity,
    session: SessionKey,
}

impl Channel for TestChannel {
    fn kind(&self) -> ChannelKind {
        self.kind
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.identity.clone())
    }
    fn session(&self) -> &SessionKey {
        &self.session
    }
}

struct TestEnv(AtomicU64);

impl BusEnv for TestEnv {
    fn now(&self) -> EntryTime {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let mono_ns = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        EntryTime { utc: format_utc(since), mono_ns, sync: "ntp".into() }
    }
    fn seed(&self) -> u64 {
        7
    }
    fn request_id(&self) -> Result<RequestId, BusError> {
        let n = u128::from(self.0.fetch_add(1, Ordering::SeqCst));
        RequestId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n))
    }
}

#[derive(Clone)]
struct SnapshotView {
    head: Digest,
}

impl StateView for SnapshotView {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> Digest {
        self.head
    }
    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
    fn snapshot(&self) -> Option<Arc<dyn StateView + Send + Sync>> {
        Some(Arc::new(self.clone()))
    }
}

#[derive(Default)]
struct StageLog(Mutex<Vec<Stage>>);

impl StageProbe for StageLog {
    fn enter(&self, stage: Stage) -> Result<(), BusError> {
        self.0.lock().unwrap().push(stage);
        Ok(())
    }
}

/// Unwind-safe one-shot latch for deterministic test synchronization.
#[derive(Default)]
struct Signal {
    done: Mutex<bool>,
    cv: Condvar,
}

impl Signal {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn set(&self) {
        let mut g = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        *g = true;
        self.cv.notify_all();
    }

    fn wait(&self, timeout: Duration, label: &str) {
        let deadline = Instant::now() + timeout;
        let mut g = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        while !*g {
            let now = Instant::now();
            assert!(now < deadline, "timed out waiting for signal `{label}` after {timeout:?}");
            let (next, _) = self
                .cv
                .wait_timeout(g, deadline.saturating_duration_since(now))
                .unwrap_or_else(PoisonError::into_inner);
            g = next;
        }
    }

    fn wait_until_set(&self) {
        let mut g = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        while !*g {
            g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Waits until either `self` is set or `cancel` is cancelled; returns `true` if cancelled.
    fn wait_or_cancel(&self, cancel: &fid_bus::CancelToken) -> bool {
        let mut g = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        while !*g {
            if cancel.is_cancelled() {
                return true;
            }
            let (next, _) = self.cv.wait_timeout(g, Duration::from_millis(2)).unwrap_or_else(PoisonError::into_inner);
            g = next;
        }
        cancel.is_cancelled()
    }
}

/// RAII guard that unconditionally signals a [`Signal`] on scope exit or panic unwind.
struct SignalOnDrop(Arc<Signal>);

impl SignalOnDrop {
    fn new(sig: &Arc<Signal>) -> Self {
        Self(Arc::clone(sig))
    }
}

impl Drop for SignalOnDrop {
    fn drop(&mut self) {
        self.0.set();
    }
}

struct FastWriteHandler;

impl Handler for FastWriteHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(vec![Event::new(EventType::new("FastWritten").unwrap(), params.value().clone())])
    }
}

struct SlowWriteHandler {
    sleep: Duration,
    gate_label: Option<String>,
    entered: Option<Arc<Signal>>,
    release: Option<Arc<Signal>>,
    release_respects_cancel: bool,
    export_dir: Option<PathBuf>,
    cancel_observed: Arc<AtomicBool>,
    runs: Arc<AtomicUsize>,
}

impl Handler for SlowWriteHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        unreachable!("run_extended overrides run")
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        let mut prepared: Vec<Box<dyn fid_bus::PreparedFile>> = Vec::new();
        let mut label = String::new();
        if let CValue::Obj(o) = params.value() {
            if let Some(CValue::Str(l)) = o.get("label") {
                label = l.clone();
            }
            if let Some(ref dir) = self.export_dir {
                if !caps.dry_run() {
                    if let Some(CValue::Str(fname)) = o.get("file") {
                        let staged = StagedTempFile::prepare(dir, fname, b"async-export-bytes")
                            .map_err(HandlerError::Refused)?;
                        prepared.push(Box::new(staged));
                    }
                }
            }
        }
        let should_gate = self.gate_label.as_deref().is_none_or(|l| l == label.as_str());
        if should_gate {
            if let Some(ref s) = self.entered {
                s.set();
            }
            if let Some(ref s) = self.release {
                if self.release_respects_cancel {
                    if s.wait_or_cancel(ctx.cancel()) {
                        self.cancel_observed.store(true, Ordering::SeqCst);
                        for f in prepared {
                            f.discard();
                        }
                        return Err(HandlerError::Cancelled);
                    }
                } else {
                    s.wait_until_set();
                }
            }
        }
        if !self.sleep.is_zero() {
            let start = Instant::now();
            while start.elapsed() < self.sleep {
                if ctx.cancel().is_cancelled() {
                    self.cancel_observed.store(true, Ordering::SeqCst);
                    for f in prepared {
                        f.discard();
                    }
                    return Err(HandlerError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if ctx.cancel().is_cancelled() {
            self.cancel_observed.store(true, Ordering::SeqCst);
            for f in prepared {
                f.discard();
            }
            return Err(HandlerError::Cancelled);
        }
        Ok(HandlerOutcome {
            events: vec![Event::new(EventType::new("SlowWritten").unwrap(), params.value().clone())],
            result: Some(CValue::Obj(BTreeMap::from([("done".into(), CValue::Bool(true))]))),
            prepared,
        })
    }
}

struct CoeditHandler {
    branches: Arc<BranchHook>,
}

impl Handler for CoeditHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let CValue::Obj(o) = params.value() else { panic!("params") };
        let CValue::Str(branch) = o.get("branch").unwrap() else { panic!() };
        let CValue::Str(sid) = o.get("agent_session").unwrap() else { panic!() };
        let CValue::Bool(allow) = o.get("allow").unwrap() else { panic!() };
        let table = self.branches.branches().map_err(HandlerError::Refused)?;
        let ev = plan_coediting(&table, Actor::Human, branch, sid, *allow)
            .map_err(|e| HandlerError::Failed(fid_bus::Detail::new(&e.detail())))?
            .expect("expected coediting event");
        Ok(vec![Event::new(EventType::new(ev.type_id()).unwrap(), ev.body())])
    }
}

fn dir_entries(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    out.sort();
    out
}

#[test]
fn cancel_token_bridge_is_instant_without_polling() {
    let progress = Progress::with_system_clock();
    let job_token = progress.cancel_token();
    let bus_token = job_token.to_bus_token();
    assert!(!job_token.is_cancelled());
    assert!(!bus_token.is_cancelled());
    progress.cancel();
    assert!(job_token.is_cancelled());
    assert!(bus_token.is_cancelled());
}

/// AC-4: 200 ms long-running handler returns Job ID within 10 ms; nothing is appended until
/// the job succeeds; on success, entry appears with `consumed_r1` and exact 8-stage probe order;
/// on cancel, handler observes cancellation immediately and nothing is appended.
#[test]
fn ac4_long_running_returns_within_10ms_commits_only_on_success_and_cancel_appends_nothing() {
    let dir = TempDir::new("ac4");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let journal = Arc::new(MemJournal::default());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let branch_hook = Arc::new(BranchHook::new(Branches::genesis(TypesDigest::from_bytes(GENESIS_PREV.0))));
    let router = Arc::new(SessionRouter::with_branches(
        BranchName::parse(MAIN).unwrap(),
        Arc::clone(&branch_hook) as Arc<dyn BranchState>,
    ));

    let slow_def = make_def("test.slow", "W2", "write_root", &["SlowWritten"]);
    let fast_def = make_def("test.fast", "W2", "none", &["FastWritten"]);
    let defs = vec![slow_def.clone(), fast_def.clone()];
    let table =
        Arc::new(CommandTable::build(MANIFEST, defs, Catalogue::geo_frame().unwrap(), &ContextTypes::new()).unwrap());

    let cancel_entered = Signal::new();
    let cancel_release = Signal::new();
    let _cancel_guard = SignalOnDrop::new(&cancel_release);
    let cancel_observed = Arc::new(AtomicBool::new(false));
    let runs = Arc::new(AtomicUsize::new(0));
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            slow_def,
            Box::new(SlowWriteHandler {
                sleep: Duration::from_millis(200),
                gate_label: Some("cancel".to_string()),
                entered: Some(Arc::clone(&cancel_entered)),
                release: Some(Arc::clone(&cancel_release)),
                release_respects_cancel: true,
                export_dir: Some(export_dir.clone()),
                cancel_observed: Arc::clone(&cancel_observed),
                runs: Arc::clone(&runs),
            }),
        )
        .unwrap();
    handlers.register(fast_def, Box::new(FastWriteHandler)).unwrap();

    let probe = Arc::new(StageLog::default());
    let sched = Arc::new(BusJobScheduler::new(JobsConfig::default()).unwrap());
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn BranchState>);
    bus.set_probe(Arc::clone(&probe) as Arc<dyn StageProbe>);
    bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
    bus.mark_long_running(cid("test.slow@1")).unwrap();

    let mut sessions = SessionTable::new();
    let mut id = Identity::new(PrincipalId::new("alice").unwrap());
    id.os_user = Some(OsUser::new("alice").unwrap());
    let ch = TestChannel {
        kind: ChannelKind::Gui,
        identity: id,
        session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
    };

    // 1. Happy path: 200 ms handler returns Job ID immediately (<< 200 ms; AC-4 < 10 ms median verified in Part 3).
    let r1_digest = Digest([0xab; 32]);
    let mut inv = Invocation::new(cid("test.slow@1"), json(r#"{"label":"ok","file":"out.txt"}"#));
    inv.consumed_r1 = vec![r1_digest];
    let view = SnapshotView { head: GENESIS_PREV };
    let call = Call { sessions: &sessions, channel: &ch, view: &view, roots: &NoRoots };

    let t0 = Instant::now();
    let res = bus.execute(&call, &inv).unwrap();
    let submit_elapsed = t0.elapsed();
    let pre_tail = journal.tail().unwrap();
    let pre_exists = export_dir.join("out.txt").exists();
    let CommandResult::Job { job_id } = res else { panic!("expected CommandResult::Job, got {res:?}") };
    assert!(
        submit_elapsed < Duration::from_millis(100),
        "long-running submit must return well before 200 ms handler finishes, took {submit_elapsed:?}"
    );
    // Immediately after submit (while 200 ms handler runs), journal & final file are still untouched!
    assert_eq!(pre_tail, None, "nothing may be appended before the job succeeds");
    assert!(!pre_exists, "prepared file must not be placed before commit");

    // Wait for completion and deferred commit.
    let outcome = sched.wait_outcome(job_id, Duration::from_secs(5)).unwrap().expect("job outcome");
    let CommandResult::Done { result, events, entry: Some(hash), .. } = outcome.unwrap() else {
        panic!("expected committed Done outcome");
    };
    assert_eq!(result, Some(json(r#"{"done":true}"#)));
    assert_eq!(events.len(), 1);
    assert_eq!(journal.tail().unwrap(), Some((1, hash)));
    assert_eq!(std::fs::read(export_dir.join("out.txt")).unwrap(), b"async-export-bytes");
    assert_eq!(dir_entries(&export_dir), vec!["out.txt"]);

    // Verify exact 8-stage order and consumed_r1 persisted in the committed entry.
    assert_eq!(*probe.0.lock().unwrap(), Stage::ALL);
    let committed = journal.entries();
    assert_eq!(committed.len(), 1);
    let HeaderBody::Command(cmd_hdr) = &committed[0].header.body else { panic!() };
    assert_eq!(cmd_hdr.inputs.len(), 1);
    assert_eq!((cmd_hdr.inputs[0].tag.as_str(), cmd_hdr.inputs[0].digest), (R1_RESULT_TAG, r1_digest));

    // 2. Cancellation path: cancel while running -> handler observes cancel, nothing appended, prepared file discarded.
    let inv2 = Invocation::new(cid("test.slow@1"), json(r#"{"label":"cancel","file":"cancelled.txt"}"#));
    let view2 = SnapshotView { head: hash };
    let call2 = Call { sessions: &sessions, channel: &ch, view: &view2, roots: &NoRoots };
    let CommandResult::Job { job_id: cancel_id } = bus.execute(&call2, &inv2).unwrap() else { panic!() };
    cancel_entered.wait(Duration::from_secs(5), "ac4_cancel_entered");
    sched.cancel(cancel_id).unwrap();
    let cancel_out = sched.wait_outcome(cancel_id, Duration::from_secs(5)).unwrap().expect("cancel outcome");
    let err = cancel_out.unwrap_err();
    assert_eq!((err.code().as_str(), err.reason()), ("cancelled", "requested"));
    assert!(cancel_observed.load(Ordering::SeqCst), "running handler must observe cancellation immediately");
    assert_eq!(sched.status(cancel_id).unwrap().state, JobState::Cancelled);
    assert_eq!(journal.tail().unwrap().unwrap().0, 1, "cancelled job must append nothing");
    assert_eq!(dir_entries(&export_dir), vec!["out.txt"], "cancelled job must leave no temp or final file");

    // 3. AC-4 strict < 10 ms return-latency bound: median across 5 sequential real worker-spawning
    //    submits (each cancelled and awaited via wait_outcome so occupied == 0 before the next submit).
    let mut submit_samples = Vec::with_capacity(5);
    for i in 0..5 {
        let lat_inv = Invocation::new(cid("test.slow@1"), json(&format!(r#"{{"label":"lat-{i}"}}"#)));
        let lat_t0 = Instant::now();
        let CommandResult::Job { job_id: lat_id } = bus.execute(&call2, &lat_inv).unwrap() else { panic!() };
        submit_samples.push(lat_t0.elapsed());
        sched.cancel(lat_id).unwrap();
        let lat_out = sched.wait_outcome(lat_id, Duration::from_secs(5)).unwrap().expect("lat cancel outcome");
        let lat_err = lat_out.unwrap_err();
        assert_eq!((lat_err.code().as_str(), lat_err.reason()), ("cancelled", "requested"));
    }
    submit_samples.sort();
    let median_submit = submit_samples[submit_samples.len() / 2];
    assert!(
        median_submit < Duration::from_millis(10),
        "AC-4 requires median job ID return within 10 ms, samples={submit_samples:?}, median={median_submit:?}"
    );
    assert_eq!(journal.tail().unwrap(), Some((1, hash)));
}

/// AC-5: While a long-running W2 job runs on `main`, a second W2 commit succeeds on `main`
/// (proving BranchTicket was released before submit); when the long-running job finishes,
/// deferred commit fails with `conflict/head_moved`, appends nothing, and discards prepared files.
#[test]
fn ac5_branch_head_moved_during_job_returns_conflict_and_discards_prepared_files() {
    let dir = TempDir::new("ac5");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let journal = Arc::new(MemJournal::default());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let branch_hook = Arc::new(BranchHook::new(Branches::genesis(TypesDigest::from_bytes(GENESIS_PREV.0))));
    let router = Arc::new(SessionRouter::with_branches(
        BranchName::parse(MAIN).unwrap(),
        Arc::clone(&branch_hook) as Arc<dyn BranchState>,
    ));

    let entered = Signal::new();
    let release = Signal::new();
    let slow_def = make_def("test.slow", "W2", "write_root", &["SlowWritten"]);
    let fast_def = make_def("test.fast", "W2", "none", &["FastWritten"]);
    let table = Arc::new(
        CommandTable::build(
            MANIFEST,
            vec![slow_def.clone(), fast_def.clone()],
            Catalogue::geo_frame().unwrap(),
            &ContextTypes::new(),
        )
        .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            slow_def,
            Box::new(SlowWriteHandler {
                sleep: Duration::ZERO,
                gate_label: None,
                entered: Some(Arc::clone(&entered)),
                release: Some(Arc::clone(&release)),
                release_respects_cancel: false,
                export_dir: Some(export_dir.clone()),
                cancel_observed: Arc::new(AtomicBool::new(false)),
                runs: Arc::new(AtomicUsize::new(0)),
            }),
        )
        .unwrap();
    handlers.register(fast_def, Box::new(FastWriteHandler)).unwrap();

    let sched = Arc::new(BusJobScheduler::new(JobsConfig::default()).unwrap());
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn BranchState>);
    bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
    bus.mark_long_running(cid("test.slow@1")).unwrap();

    let mut sessions = SessionTable::new();
    let mut id = Identity::new(PrincipalId::new("alice").unwrap());
    id.os_user = Some(OsUser::new("alice").unwrap());
    let ch = TestChannel {
        kind: ChannelKind::Gui,
        identity: id,
        session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
    };

    let view0 = SnapshotView { head: GENESIS_PREV };
    let call0 = Call { sessions: &sessions, channel: &ch, view: &view0, roots: &NoRoots };
    let slow_inv = Invocation::new(cid("test.slow@1"), json(r#"{"label":"slow","file":"conflict.txt"}"#));
    let _release_guard = SignalOnDrop::new(&release);
    let CommandResult::Job { job_id } = bus.execute(&call0, &slow_inv).unwrap() else { panic!() };
    // Wait until slow handler is mid-flight (and has staged its temp file).
    entered.wait(Duration::from_secs(5), "ac5_entered");
    assert_eq!(bus.branch_writers(MAIN), 0, "BranchTicket must be released while job executes");

    // Second W2 commit lands on `main` while the long-running job is in flight!
    let fast_inv = Invocation::new(cid("test.fast@1"), json(r#"{"label":"fast"}"#));
    let CommandResult::Done { entry: Some(fast_hash), .. } = bus.execute(&call0, &fast_inv).unwrap() else { panic!() };

    // Release slow handler so job ends Succeeded and deferred commit runs.
    release.set();
    let out = sched.wait_outcome(job_id, Duration::from_secs(5)).unwrap().expect("outcome");
    let err = out.unwrap_err();
    assert_eq!((err.code().as_str(), err.reason()), ("conflict", "head_moved"), "got {err}");
    assert_eq!(journal.tail().unwrap(), Some((1, fast_hash)));
    assert!(dir_entries(&export_dir).is_empty(), "prepared file must be discarded on conflict");
}

/// Timeout path: long-running job exceeding `BusJobOpts::timeout` ends `cancelled/timeout`,
/// appends nothing, and discards staged prepared files.
#[test]
fn long_running_timeout_appends_nothing_and_discards_prepared_files() {
    let dir = TempDir::new("timeout");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let journal = Arc::new(MemJournal::default());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let router = Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap()));

    let clock = Arc::new(ManualClock::new());
    let entered = Signal::new();
    let release = Signal::new();
    let cancel_observed = Arc::new(AtomicBool::new(false));
    let _release_guard = SignalOnDrop::new(&release);

    let slow_def = make_def("test.slow", "W2", "write_root", &["SlowWritten"]);
    let table = Arc::new(
        CommandTable::build(MANIFEST, vec![slow_def.clone()], Catalogue::geo_frame().unwrap(), &ContextTypes::new())
            .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            slow_def,
            Box::new(SlowWriteHandler {
                sleep: Duration::ZERO,
                gate_label: None,
                entered: Some(Arc::clone(&entered)),
                release: Some(Arc::clone(&release)),
                release_respects_cancel: true,
                export_dir: Some(export_dir.clone()),
                cancel_observed: Arc::clone(&cancel_observed),
                runs: Arc::new(AtomicUsize::new(0)),
            }),
        )
        .unwrap();

    let cfg = JobsConfig {
        clock: Arc::clone(&clock) as Arc<dyn fid_jobs::Clock>,
        timer_poll: Some(Duration::from_millis(5)),
        ..JobsConfig::default()
    };
    let sched = Arc::new(BusJobScheduler::new(cfg).unwrap());
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
    bus.mark_long_running(cid("test.slow@1")).unwrap();

    let mut sessions = SessionTable::new();
    let mut id = Identity::new(PrincipalId::new("alice").unwrap());
    id.os_user = Some(OsUser::new("alice").unwrap());
    let ch = TestChannel {
        kind: ChannelKind::Gui,
        identity: id,
        session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
    };

    let view = SnapshotView { head: GENESIS_PREV };
    let call = Call { sessions: &sessions, channel: &ch, view: &view, roots: &NoRoots };
    let inv = Invocation::new(cid("test.slow@1"), json(r#"{"label":"slow","file":"timeout.txt"}"#));
    let extras = ExecuteExtras {
        job_opts: Some(BusJobOpts { class: None, timeout: Some(Duration::from_millis(40)) }),
        ..ExecuteExtras::default()
    };
    let CommandResult::Job { job_id } = bus.execute_with(&call, &inv, extras).unwrap() else { panic!() };
    entered.wait(Duration::from_secs(5), "timeout_entered");
    assert!(!dir_entries(&export_dir).is_empty(), "prepared temp file must exist on disk before timeout fires");
    clock.advance(Duration::from_millis(50));

    let out = sched.wait_outcome(job_id, Duration::from_secs(5)).unwrap().expect("timeout outcome");
    let err = out.unwrap_err();
    assert_eq!((err.code().as_str(), err.reason()), ("cancelled", "timeout"), "got {err}");
    assert_eq!(journal.tail().unwrap(), None);
    assert!(!export_dir.join("timeout.txt").exists(), "target file must never be placed on timeout");
    // Jobs fires timeout immediately and sets CancelToken; wait for the worker thread to wake,
    // observe cancel, and discard its staged temp file.
    let deadline = Instant::now() + Duration::from_secs(5);
    while (!dir_entries(&export_dir).is_empty() || !cancel_observed.load(Ordering::SeqCst)) && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(cancel_observed.load(Ordering::SeqCst), "timed-out worker must observe cancellation");
    assert!(dir_entries(&export_dir).is_empty(), "prepared file must be discarded on timeout");
    assert_eq!(sched.wait_outcome(Uuid::from_u128(1), Duration::from_millis(1)).unwrap_err(), JobErrorCode::NotFound);
}

/// Lazy agent-branch tentative reservation (`SessionRouter`) across threads:
/// - cancelled first async job releases `agent/claude/1` (`agent_branch_of == None`),
/// - succeeding async job confirms `agent/claude/1` and commits `BranchCreated`.
#[test]
fn long_running_agent_lazy_branch_reservation_releases_on_cancel_and_confirms_on_commit() {
    let dir = TempDir::new("agent-lazy");
    let journal = Arc::new(MemJournal::default());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let branch_hook = Arc::new(BranchHook::new(Branches::genesis(TypesDigest::from_bytes(GENESIS_PREV.0))));
    let router = Arc::new(SessionRouter::with_branches(
        BranchName::parse(MAIN).unwrap(),
        Arc::clone(&branch_hook) as Arc<dyn BranchState>,
    ));

    let entered = Signal::new();
    let release = Signal::new();
    let cancel_observed = Arc::new(AtomicBool::new(false));
    let _release_guard = SignalOnDrop::new(&release);

    let slow_def = make_def("test.slow", "W2", "none", &["SlowWritten"]);
    let table = Arc::new(
        CommandTable::build(MANIFEST, vec![slow_def.clone()], Catalogue::geo_frame().unwrap(), &ContextTypes::new())
            .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            slow_def,
            Box::new(SlowWriteHandler {
                sleep: Duration::ZERO,
                gate_label: Some("first".to_string()),
                entered: Some(Arc::clone(&entered)),
                release: Some(Arc::clone(&release)),
                release_respects_cancel: true,
                export_dir: None,
                cancel_observed: Arc::clone(&cancel_observed),
                runs: Arc::new(AtomicUsize::new(0)),
            }),
        )
        .unwrap();

    let sched = Arc::new(BusJobScheduler::new(JobsConfig::default()).unwrap());
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::clone(&router) as Arc<dyn Router>,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn BranchState>);
    bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
    bus.mark_long_running(cid("test.slow@1")).unwrap();

    let mut sessions = SessionTable::new();
    let mut agent_id = Identity::new(PrincipalId::new("claude").unwrap());
    agent_id.client_id = Some(ClientId::new("claude").unwrap());
    let mcp = TestChannel {
        kind: ChannelKind::Mcp,
        identity: agent_id,
        session: sessions.open_session(SessionId::new("mcp-claude").unwrap()).unwrap(),
    };

    // 1. Cancel first lazy-branch job -> reservation must be released (agent_branch_of == None).
    let view = SnapshotView { head: GENESIS_PREV };
    let call = Call { sessions: &sessions, channel: &mcp, view: &view, roots: &NoRoots };
    let inv = Invocation::new(cid("test.slow@1"), json(r#"{"label":"first"}"#));
    let CommandResult::Job { job_id: j1 } = bus.execute(&call, &inv).unwrap() else { panic!() };
    entered.wait(Duration::from_secs(5), "agent_lazy_j1_entered");
    sched.cancel(j1).unwrap();
    let err = sched.wait_outcome(j1, Duration::from_secs(5)).unwrap().unwrap().unwrap_err();
    assert_eq!((err.code().as_str(), err.reason()), ("cancelled", "requested"));
    assert!(cancel_observed.load(Ordering::SeqCst), "running j1 handler must observe cancellation");
    assert_eq!(router.agent_branch_of(mcp.session()).unwrap(), None);
    assert_eq!(journal.tail().unwrap(), None);

    // 2. Second job succeeds -> reuses `agent/claude/1`, confirms binding, commits BranchCreated!
    let inv2 = Invocation::new(cid("test.slow@1"), json(r#"{"label":"second"}"#));
    let CommandResult::Job { job_id: j2 } = bus.execute(&call, &inv2).unwrap() else { panic!() };
    let CommandResult::Done { events, entry: Some(_), .. } =
        sched.wait_outcome(j2, Duration::from_secs(5)).unwrap().unwrap().unwrap()
    else {
        panic!("expected committed Done")
    };
    assert_eq!(events[0].type_id().as_str(), BRANCH_CREATED);
    assert_eq!(
        router.agent_branch_of(mcp.session()).unwrap().map(|b| b.as_str().to_string()),
        Some("agent/claude/1".to_string())
    );
    assert!(branch_hook.branches().unwrap().get("agent/claude/1").is_some());
}

/// Co-editing revocation TOCTOU across an async job window: human revokes co-editing on `main`
/// while an agent's long-running job is executing -> deferred commit fails closed, appending nothing.
#[test]
fn long_running_coediting_revocation_during_job_fails_closed() {
    let dir = TempDir::new("coedit-async");
    let journal = Arc::new(MemJournal::default());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let branch_hook = Arc::new(BranchHook::new(Branches::genesis(TypesDigest::from_bytes(GENESIS_PREV.0))));
    let router = Arc::new(SessionRouter::with_branches(
        BranchName::parse(MAIN).unwrap(),
        Arc::clone(&branch_hook) as Arc<dyn BranchState>,
    ));

    let entered = Signal::new();
    let release = Signal::new();
    let slow_def = make_def("test.slow", "W2", "none", &["SlowWritten"]);
    let coedit_def =
        fid_journal::branch::command_defs().unwrap().into_iter().find(|d| d.id == SET_BRANCH_COEDITING).unwrap();
    let table = Arc::new(
        CommandTable::build(
            MANIFEST,
            vec![slow_def.clone(), coedit_def.clone()],
            Catalogue::geo_frame().unwrap(),
            &ContextTypes::new(),
        )
        .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            slow_def,
            Box::new(SlowWriteHandler {
                sleep: Duration::ZERO,
                gate_label: None,
                entered: Some(Arc::clone(&entered)),
                release: Some(Arc::clone(&release)),
                release_respects_cancel: false,
                export_dir: None,
                cancel_observed: Arc::new(AtomicBool::new(false)),
                runs: Arc::new(AtomicUsize::new(0)),
            }),
        )
        .unwrap();
    handlers.register(coedit_def, Box::new(CoeditHandler { branches: Arc::clone(&branch_hook) })).unwrap();

    let sched = Arc::new(BusJobScheduler::new(JobsConfig::default()).unwrap());
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::clone(&router) as Arc<dyn Router>,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn BranchState>);
    bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
    bus.mark_long_running(cid("test.slow@1")).unwrap();

    let mut sessions = SessionTable::new();
    let mut human_id = Identity::new(PrincipalId::new("alice").unwrap());
    human_id.os_user = Some(OsUser::new("alice").unwrap());
    let gui = TestChannel {
        kind: ChannelKind::Gui,
        identity: human_id,
        session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
    };
    let mut agent_id = Identity::new(PrincipalId::new("claude").unwrap());
    agent_id.client_id = Some(ClientId::new("claude").unwrap());
    let mcp = TestChannel {
        kind: ChannelKind::Mcp,
        identity: agent_id,
        session: sessions.open_session(SessionId::new("mcp-claude").unwrap()).unwrap(),
    };
    let sid = branch_session_id(mcp.session()).unwrap();

    // 1. Human opts agent session into co-editing `main`.
    let grant_inv = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, sid.as_str())),
    );
    let view0 = SnapshotView { head: GENESIS_PREV };
    let CommandResult::Done { entry: Some(h1), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &grant_inv).unwrap()
    else {
        panic!()
    };

    // 2. Agent starts long-running job on co-edited `main`.
    let view1 = SnapshotView { head: h1 };
    let slow_inv = Invocation::new(cid("test.slow@1"), json(r#"{"label":"coedit"}"#));
    let _release_guard = SignalOnDrop::new(&release);
    let CommandResult::Job { job_id } =
        bus.execute(&Call { sessions: &sessions, channel: &mcp, view: &view1, roots: &NoRoots }, &slow_inv).unwrap()
    else {
        panic!()
    };
    entered.wait(Duration::from_secs(5), "coedit_entered");

    // 3. Human revokes co-editing on `main` while agent job is in flight!
    let revoke_inv = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":false}}"#, sid.as_str())),
    );
    let CommandResult::Done { entry: Some(h2), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view1, roots: &NoRoots }, &revoke_inv).unwrap()
    else {
        panic!()
    };

    // 4. Release agent job -> deferred commit MUST fail closed with `policy/agent_write_forbidden`!
    release.set();
    let err = sched.wait_outcome(job_id, Duration::from_secs(5)).unwrap().unwrap().unwrap_err();
    assert_eq!((err.code().as_str(), err.reason()), ("policy", "agent_write_forbidden"), "got {err}");
    assert_eq!(journal.tail().unwrap(), Some((2, h2)));
}

struct SlowReadHandler;

impl Handler for SlowReadHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        unreachable!("run_extended overrides run")
    }
    fn run_extended(
        &self,
        _view: &dyn StateView,
        _params: &ValidParams,
        _ctx: &HandlerCtx,
        _caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        std::thread::sleep(Duration::from_millis(20));
        Ok(HandlerOutcome::with_result(Vec::new(), Some(json(r#"{"read_ok":true}"#))))
    }
}

/// Long-running R0 read submits to `BusJobScheduler`, hands off to the Activity Log ONLY,
/// and never writes to the Record Journal (REQ-004 + REQ-006).
#[test]
fn long_running_r0_read_writes_activity_log_only_and_never_record_journal() {
    let dir = TempDir::new("lr-r0");
    let alog_dir = dir.p("alog");
    let journal = Arc::new(MemJournal::default());
    let activity = Arc::new(ActivityLog::new(alog_dir.clone(), ActivityLogConfig::default(), manifests()));
    let streams = Streams::new(activity);
    let recording = streams.recording();
    recording.set_recording(true, Some("rec-1"));

    let r0_def = make_def("test.slow_read", "R0", "none", &[]);
    let table = Arc::new(
        CommandTable::build(MANIFEST, vec![r0_def.clone()], Catalogue::geo_frame().unwrap(), &ContextTypes::new())
            .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers.register(r0_def, Box::new(SlowReadHandler)).unwrap();

    let sched = Arc::new(BusJobScheduler::new(JobsConfig::default()).unwrap());
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams,
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
    bus.mark_long_running(cid("test.slow_read@1")).unwrap();

    let mut sessions = SessionTable::new();
    let mut id = Identity::new(PrincipalId::new("alice").unwrap());
    id.os_user = Some(OsUser::new("alice").unwrap());
    let ch = TestChannel {
        kind: ChannelKind::Gui,
        identity: id,
        session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
    };
    let view = SnapshotView { head: GENESIS_PREV };
    let call = Call { sessions: &sessions, channel: &ch, view: &view, roots: &NoRoots };
    let inv = Invocation::new(cid("test.slow_read@1"), json("{}"));
    let CommandResult::Job { job_id } = bus.execute(&call, &inv).unwrap() else { panic!("expected Job") };
    let out = sched.wait_outcome(job_id, Duration::from_secs(5)).unwrap().expect("r0 outcome").unwrap();
    let CommandResult::Done { result: Some(res), entry: None, activity: Some(_), .. } = out else {
        panic!("expected R0 Done with activity and entry: None, got {out:?}");
    };
    assert_eq!(res, json(r#"{"read_ok":true}"#));
    assert_eq!(journal.tail().unwrap(), None, "R0 read must NEVER write to the Record Journal");
    let alog_file = alog_dir.join(fid_journal::stream::CURRENT_FILE);
    assert!(alog_file.exists(), "active recording session must write R0 call to Activity Log");
}

struct PanickingCommitHook;
struct PanickingStage;

impl CommitHook for PanickingCommitHook {
    fn name(&self) -> &str {
        "panicking_hook"
    }
    fn watch(&self) -> fid_bus::Watch {
        fid_bus::Watch::All
    }
    fn stage(&self) -> Result<Box<dyn fid_bus::StagedFold + '_>, BusError> {
        Ok(Box::new(PanickingStage))
    }
}

impl fid_bus::StagedFold for PanickingStage {
    fn precommit(&mut self, _r: &fid_bus::CommitRecord<'_>, _events: &[Event]) -> Result<(), BusError> {
        panic!("simulated commit hook panic")
    }
    fn install(self: Box<Self>) -> Result<(), BusError> {
        Ok(())
    }
}

/// Verifies `BusJobScheduler` isolates panics inside deferred `JobCommit` (waking `wait_outcome`
/// with `internal/invariant_violated`, poisoning the bus, and keeping the committer alive) AND
/// drops cleanly without deadlocking while a detached worker is still blocked.
#[test]
fn bus_job_scheduler_panicking_commit_hook_keeps_committer_alive_and_drop_does_not_deadlock() {
    // 1. Panicking CommitHook during deferred commit does not kill committer or hang wait_outcome.
    {
        let dir = TempDir::new("panic-commit");
        let journal = Arc::new(MemJournal::default());
        let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
        let slow_def = make_def("test.slow", "W2", "none", &["SlowWritten"]);
        let table = Arc::new(
            CommandTable::build(
                MANIFEST,
                vec![slow_def.clone()],
                Catalogue::geo_frame().unwrap(),
                &ContextTypes::new(),
            )
            .unwrap(),
        );
        let mut handlers = HandlerSet::new();
        handlers
            .register(
                slow_def,
                Box::new(SlowWriteHandler {
                    sleep: Duration::ZERO,
                    gate_label: None,
                    entered: None,
                    release: None,
                    release_respects_cancel: false,
                    export_dir: None,
                    cancel_observed: Arc::new(AtomicBool::new(false)),
                    runs: Arc::new(AtomicUsize::new(0)),
                }),
            )
            .unwrap();
        let sched = Arc::new(BusJobScheduler::new(JobsConfig::default()).unwrap());
        let mut bus = Bus::new(BusParts {
            table,
            handlers,
            router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
            journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
            streams: Streams::new(activity),
            env: Arc::new(TestEnv(AtomicU64::new(1))),
            stream: STREAM.to_string(),
            manifests: manifests(),
        });
        bus.register_hook(Arc::new(PanickingCommitHook));
        bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
        bus.mark_long_running(cid("test.slow@1")).unwrap();

        let mut sessions = SessionTable::new();
        let mut id = Identity::new(PrincipalId::new("alice").unwrap());
        id.os_user = Some(OsUser::new("alice").unwrap());
        let ch = TestChannel {
            kind: ChannelKind::Gui,
            identity: id,
            session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
        };
        let view = SnapshotView { head: GENESIS_PREV };
        let call = Call { sessions: &sessions, channel: &ch, view: &view, roots: &NoRoots };
        let inv = Invocation::new(cid("test.slow@1"), json(r#"{"label":"boom"}"#));
        let CommandResult::Job { job_id } = bus.execute(&call, &inv).unwrap() else { panic!() };
        let err = sched.wait_outcome(job_id, Duration::from_secs(5)).unwrap().expect("outcome").unwrap_err();
        assert_eq!((err.code().as_str(), err.reason()), ("internal", "invariant_violated"));
        assert!(bus.is_poisoned(), "panic while holding commit_lock must poison the bus");
        assert_eq!(journal.tail().unwrap(), None);
    }

    // 2. Dropping BusJobScheduler while a worker is blocked must return immediately (no deadlock).
    {
        let dir = TempDir::new("drop-safe");
        let journal = Arc::new(MemJournal::default());
        let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
        let entered = Signal::new();
        let release = Signal::new();
        // Declared strictly BEFORE `sched` and `bus` so explicit `drop(bus); drop(sched);` runs
        // while the detached worker stays blocked (release_respects_cancel: false), while any
        // unwind still unblocks the detached worker cleanly.
        let _release_guard = SignalOnDrop::new(&release);
        let slow_def = make_def("test.slow", "W2", "none", &["SlowWritten"]);
        let table = Arc::new(
            CommandTable::build(
                MANIFEST,
                vec![slow_def.clone()],
                Catalogue::geo_frame().unwrap(),
                &ContextTypes::new(),
            )
            .unwrap(),
        );
        let mut handlers = HandlerSet::new();
        handlers
            .register(
                slow_def,
                Box::new(SlowWriteHandler {
                    sleep: Duration::ZERO,
                    gate_label: None,
                    entered: Some(Arc::clone(&entered)),
                    release: Some(Arc::clone(&release)),
                    release_respects_cancel: false,
                    export_dir: None,
                    cancel_observed: Arc::new(AtomicBool::new(false)),
                    runs: Arc::new(AtomicUsize::new(0)),
                }),
            )
            .unwrap();
        let sched = Arc::new(BusJobScheduler::new(JobsConfig::default()).unwrap());
        let mut bus = Bus::new(BusParts {
            table,
            handlers,
            router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
            journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
            streams: Streams::new(activity),
            env: Arc::new(TestEnv(AtomicU64::new(1))),
            stream: STREAM.to_string(),
            manifests: manifests(),
        });
        bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
        bus.mark_long_running(cid("test.slow@1")).unwrap();

        let mut sessions = SessionTable::new();
        let mut id = Identity::new(PrincipalId::new("alice").unwrap());
        id.os_user = Some(OsUser::new("alice").unwrap());
        let ch = TestChannel {
            kind: ChannelKind::Gui,
            identity: id,
            session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
        };
        let view = SnapshotView { head: GENESIS_PREV };
        let call = Call { sessions: &sessions, channel: &ch, view: &view, roots: &NoRoots };
        let inv = Invocation::new(cid("test.slow@1"), json(r#"{"label":"drop"}"#));
        let CommandResult::Job { .. } = bus.execute(&call, &inv).unwrap() else { panic!() };
        entered.wait(Duration::from_secs(5), "drop_safe_entered");

        let t0 = Instant::now();
        drop(bus);
        drop(sched);
        assert!(t0.elapsed() < Duration::from_secs(1), "BusJobScheduler::drop must not deadlock on blocked worker");
        release.set();
    }
}

/// Sync W2 handler that holds `BranchTicket("main")` between two signals, then refuses cleanly
/// so `main` stays unmoved when released.
struct HoldTicketHandler {
    entered: Arc<Signal>,
    release: Arc<Signal>,
}

impl Handler for HoldTicketHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.entered.set();
        self.release.wait_until_set();
        Err(HandlerError::Refused(BusError::Precondition(
            fid_bus::error::PreconditionReason::False,
            fid_bus::Detail::new("intentional ticket release"),
        )))
    }
}

/// Long-running W2 handler that stages a file and optionally blocks on signals, intentionally
/// ignoring `ctx.cancel()` on exit to test adapter/scheduler cancel-at-exit-boundary cleanup.
struct GatedStageHandler {
    export_dir: PathBuf,
    gate_label: Option<String>,
    entered: Option<Arc<Signal>>,
    release: Option<Arc<Signal>>,
}

impl Handler for GatedStageHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        unreachable!("run_extended overrides run")
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        _ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let mut prepared: Vec<Box<dyn fid_bus::PreparedFile>> = Vec::new();
        let mut label = String::new();
        if let CValue::Obj(o) = params.value() {
            if let Some(CValue::Str(l)) = o.get("label") {
                label = l.clone();
            }
            if !caps.dry_run() {
                if let Some(CValue::Str(fname)) = o.get("file") {
                    let staged = StagedTempFile::prepare(&self.export_dir, fname, format!("bytes:{fname}").as_bytes())
                        .map_err(HandlerError::Refused)?;
                    prepared.push(Box::new(staged));
                }
            }
        }
        if self.gate_label.as_deref() == Some(label.as_str()) {
            if let Some(ref s) = self.entered {
                s.set();
            }
            if let Some(ref s) = self.release {
                s.wait_until_set();
            }
        }
        Ok(HandlerOutcome {
            events: vec![Event::new(EventType::new("SlowWritten").unwrap(), params.value().clone())],
            result: Some(CValue::Obj(BTreeMap::from([("done".into(), CValue::Bool(true))]))),
            prepared,
        })
    }
}

/// Regression test for Wave-1 Findings 1 & 2 (`Jobs::prune` vs `JobWorkOutput` & active-commit
/// `wait_outcome` false `NotFound`):
/// - Part A (zero-fake-hook burst): `retain_ended: 2`, `max_running: 4`; hold real
///   `BranchTicket("main")` via a sync W2 call while `j0` on `main` waits in `run_committer`,
///   and 3 conflict-free jobs `j1`/`j2`/`j3` on disjoint branches `b1`/`b2`/`b3` staging
///   `b1.txt`/`b2.txt`/`b3.txt` finish Stage 6 (pruning `j0` & `j1` from `Jobs`). Asserts
///   `wait_outcome(j0)` while actively committing returns `Ok(None)` (NOT `NotFound`), and once
///   unblocked ALL 4 jobs (`main`, `b1`, `b2`, `b3`) commit AND place `j0.txt`, `b1.txt`,
///   `b2.txt`, `b3.txt` with zero `.tmp` leftovers.
/// - Part B: `wait_outcome(j0, 5s)` invoked while `j0` is actively committing AFTER `Jobs::prune`
///   evicted `j0` blocks cleanly and returns `Ok(Some(Ok(Done { .. })))` once unblocked.
#[test]
fn bus_job_scheduler_prune_preserves_work_output_and_active_commit_wait_outcome() {
    // Part A: zero-fake-hook burst across main + b1/b2/b3 with retain_ended=2, max_running=4.
    {
        let dir = TempDir::new("prune-burst");
        let export_dir = dir.p("export");
        std::fs::create_dir_all(&export_dir).unwrap();
        let journal = Arc::new(MemJournal::default());
        let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
        let mut branches = Branches::genesis(TypesDigest::from_bytes(GENESIS_PREV.0));
        let origin = fid_journal::branch::EntryOrigin {
            kind: fid_journal::PrincipalKind::Human,
            command: fid_journal::branch::CREATE_BRANCH.into(),
            major: 1,
            class: fid_types::SideEffect::W2,
            branch: MAIN.into(),
            source: fid_journal::branch::EventSource::Handler,
            human_assertion: None,
        };
        for b in ["b1", "b2", "b3"] {
            let ev = fid_journal::branch::BranchEvent::Created {
                name: BranchName::parse(b).unwrap(),
                from: TypesDigest::from_bytes(GENESIS_PREV.0),
            };
            branches.apply(&origin, &ev).unwrap();
        }
        let branch_hook = Arc::new(BranchHook::new(branches));
        let router = Arc::new(SessionRouter::with_branches(
            BranchName::parse(MAIN).unwrap(),
            Arc::clone(&branch_hook) as Arc<dyn BranchState>,
        ));

        let mut sessions = SessionTable::new();
        let s_main = sessions.open_session(SessionId::new("s-main").unwrap()).unwrap();
        let s_b1 = sessions.open_session(SessionId::new("s-b1").unwrap()).unwrap();
        let s_b2 = sessions.open_session(SessionId::new("s-b2").unwrap()).unwrap();
        let s_b3 = sessions.open_session(SessionId::new("s-b3").unwrap()).unwrap();
        router.open_branch(&s_b1, BranchName::parse("b1").unwrap()).unwrap();
        router.open_branch(&s_b2, BranchName::parse("b2").unwrap()).unwrap();
        router.open_branch(&s_b3, BranchName::parse("b3").unwrap()).unwrap();

        let j0_entered = Signal::new();
        let j0_release = Signal::new();
        let hold_entered = Signal::new();
        let hold_release = Signal::new();

        let slow_def = make_def("test.slow", "W2", "write_root", &["SlowWritten"]);
        let hold_def = make_def("test.hold_main", "W2", "none", &["SlowWritten"]);
        let table = Arc::new(
            CommandTable::build(
                MANIFEST,
                vec![slow_def.clone(), hold_def.clone()],
                Catalogue::geo_frame().unwrap(),
                &ContextTypes::new(),
            )
            .unwrap(),
        );
        let mut handlers = HandlerSet::new();
        handlers
            .register(
                slow_def,
                Box::new(GatedStageHandler {
                    export_dir: export_dir.clone(),
                    gate_label: Some("j0".to_string()),
                    entered: Some(Arc::clone(&j0_entered)),
                    release: Some(Arc::clone(&j0_release)),
                }),
            )
            .unwrap();
        handlers
            .register(
                hold_def,
                Box::new(HoldTicketHandler { entered: Arc::clone(&hold_entered), release: Arc::clone(&hold_release) }),
            )
            .unwrap();

        let cfg = JobsConfig { max_running: 4, retain_ended: 2, ..JobsConfig::default() };
        let sched = Arc::new(BusJobScheduler::new(cfg).unwrap());
        let mut bus = Bus::new(BusParts {
            table,
            handlers,
            router: Arc::clone(&router) as Arc<dyn Router>,
            journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
            streams: Streams::new(activity),
            env: Arc::new(TestEnv(AtomicU64::new(1))),
            stream: STREAM.to_string(),
            manifests: manifests(),
        });
        bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
        bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn BranchState>);
        bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
        bus.mark_long_running(cid("test.slow@1")).unwrap();
        let bus = Arc::new(bus);

        let mut id = Identity::new(PrincipalId::new("alice").unwrap());
        id.os_user = Some(OsUser::new("alice").unwrap());
        let ch_main = TestChannel { kind: ChannelKind::Gui, identity: id.clone(), session: s_main };
        let ch_b1 = TestChannel { kind: ChannelKind::Gui, identity: id.clone(), session: s_b1 };
        let ch_b2 = TestChannel { kind: ChannelKind::Gui, identity: id.clone(), session: s_b2 };
        let ch_b3 = TestChannel { kind: ChannelKind::Gui, identity: id.clone(), session: s_b3 };

        let view0 = SnapshotView { head: GENESIS_PREV };
        let _j0_guard = SignalOnDrop::new(&j0_release);
        let CommandResult::Job { job_id: j0 } = bus
            .execute(
                &Call { sessions: &sessions, channel: &ch_main, view: &view0, roots: &NoRoots },
                &Invocation::new(cid("test.slow@1"), json(r#"{"label":"j0","file":"j0.txt"}"#)),
            )
            .unwrap()
        else {
            panic!()
        };
        j0_entered.wait(Duration::from_secs(5), "prune_part_a_j0_entered");

        // Hold real BranchTicket("main") on a background thread via sync W2 call.
        let s_hold = sessions.open_session(SessionId::new("s-hold").unwrap()).unwrap();
        let bus_hold = Arc::clone(&bus);
        let ch_hold = TestChannel { kind: ChannelKind::Gui, identity: id, session: s_hold };
        std::thread::scope(|scope| {
            let _hold_guard = SignalOnDrop::new(&hold_release);
            let _j0_scope_guard = SignalOnDrop::new(&j0_release);

            let h = scope.spawn(|| {
                let _entered_guard = SignalOnDrop::new(&hold_entered);
                let res = bus_hold.execute(
                    &Call { sessions: &sessions, channel: &ch_hold, view: &view0, roots: &NoRoots },
                    &Invocation::new(cid("test.hold_main@1"), json("{}")),
                );
                assert!(res.is_err());
            });
            hold_entered.wait(Duration::from_secs(5), "prune_part_a_hold_entered");

            // Release j0 so Stage 6 ends Succeeded and run_committer blocks on BranchTicket("main").
            j0_release.set();
            let deadline = Instant::now() + Duration::from_secs(5);
            while bus.branch_writers(MAIN) < 2 {
                assert!(Instant::now() < deadline, "j0 did not enter BranchTicket wait in run_committer");
                std::thread::sleep(Duration::from_millis(2));
            }

            // Submit 3 conflict-free jobs on b1, b2, b3 sequentially through Stage 6 while j0 stays
            // blocked on real BranchTicket("main"), making Stage-6 completion order [j0, j1, j2, j3],
            // Jobs::prune eviction of j0 & j1, and FIFO commit order [j0, j1, j2, j3] 100% deterministic.
            let CommandResult::Job { job_id: j1 } = bus
                .execute(
                    &Call { sessions: &sessions, channel: &ch_b1, view: &view0, roots: &NoRoots },
                    &Invocation::new(cid("test.slow@1"), json(r#"{"label":"j1","file":"b1.txt"}"#)),
                )
                .unwrap()
            else {
                panic!()
            };
            let r1 = sched.jobs().wait(JobId::from_uuid(j1), Duration::from_secs(5)).unwrap();
            assert_eq!(r1.state, JobState::Succeeded);

            let CommandResult::Job { job_id: j2 } = bus
                .execute(
                    &Call { sessions: &sessions, channel: &ch_b2, view: &view0, roots: &NoRoots },
                    &Invocation::new(cid("test.slow@1"), json(r#"{"label":"j2","file":"b2.txt"}"#)),
                )
                .unwrap()
            else {
                panic!()
            };
            let r2 = sched.jobs().wait(JobId::from_uuid(j2), Duration::from_secs(5)).unwrap();
            assert_eq!(r2.state, JobState::Succeeded);

            let CommandResult::Job { job_id: j3 } = bus
                .execute(
                    &Call { sessions: &sessions, channel: &ch_b3, view: &view0, roots: &NoRoots },
                    &Invocation::new(cid("test.slow@1"), json(r#"{"label":"j3","file":"b3.txt"}"#)),
                )
                .unwrap()
            else {
                panic!()
            };
            let r3 = sched.jobs().wait(JobId::from_uuid(j3), Duration::from_secs(5)).unwrap();
            assert_eq!(r3.state, JobState::Succeeded);

            assert_eq!(sched.status(j0).unwrap_err(), JobErrorCode::NotFound);
            assert_eq!(sched.status(j1).unwrap_err(), JobErrorCode::NotFound);
            assert_eq!(sched.status(j2).unwrap().state, JobState::Succeeded);
            assert_eq!(sched.status(j3).unwrap().state, JobState::Succeeded);

            // While j0 is actively committing AND j1 is still queued in st.pending AFTER Jobs::prune
            // evicted both, wait_outcome MUST return Ok(None), NOT Err(NotFound)!
            assert!(
                matches!(sched.wait_outcome(j0, Duration::from_millis(20)), Ok(None)),
                "wait_outcome on actively committing job must NOT return Err(NotFound) after Jobs::prune"
            );
            assert!(
                matches!(sched.wait_outcome(j1, Duration::from_millis(20)), Ok(None)),
                "wait_outcome on pending job must NOT return Err(NotFound) after Jobs::prune"
            );

            // Release BranchTicket("main") and wait for j2 & j3 (FIFO tail) to finish committing.
            hold_release.set();
            h.join().unwrap();

            let o2 = sched.wait_outcome(j2, Duration::from_secs(5)).unwrap().expect("j2 outcome");
            let o3 = sched.wait_outcome(j3, Duration::from_secs(5)).unwrap().expect("j3 outcome");
            assert!(matches!(o2, Ok(CommandResult::Done { entry: Some(_), .. })), "j2={o2:?}");
            assert!(matches!(o3, Ok(CommandResult::Done { entry: Some(_), .. })), "j3={o3:?}");
        });

        // Every single branch MUST have committed AND placed its staged file with zero .tmp leftovers!
        for b in [MAIN, "b1", "b2", "b3"] {
            assert!(journal.branch_head(b).unwrap().is_some(), "branch {b} lost its commit under Jobs::prune");
        }
        assert_eq!(dir_entries(&export_dir), vec!["b1.txt", "b2.txt", "b3.txt", "j0.txt"]);
        for fname in ["j0.txt", "b1.txt", "b2.txt", "b3.txt"] {
            assert_eq!(std::fs::read_to_string(export_dir.join(fname)).unwrap(), format!("bytes:{fname}"));
        }
    }

    // Part B: wait_outcome(j0, 5s) started while j0 is actively committing AFTER Jobs::prune
    // evicted j0 wakes up and returns Ok(Some(Ok(Done { .. }))) once unblocked.
    {
        let dir = TempDir::new("active-commit-wait");
        let export_dir = dir.p("export");
        std::fs::create_dir_all(&export_dir).unwrap();
        let journal = Arc::new(MemJournal::default());
        let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
        let j0_entered = Signal::new();
        let j0_release = Signal::new();
        let hold_entered = Signal::new();
        let hold_release = Signal::new();
        let wait_started = Signal::new();

        let slow_def = make_def("test.slow", "W2", "write_root", &["SlowWritten"]);
        let hold_def = make_def("test.hold_main", "W2", "none", &["SlowWritten"]);
        let table = Arc::new(
            CommandTable::build(
                MANIFEST,
                vec![slow_def.clone(), hold_def.clone()],
                Catalogue::geo_frame().unwrap(),
                &ContextTypes::new(),
            )
            .unwrap(),
        );
        let mut handlers = HandlerSet::new();
        handlers
            .register(
                slow_def,
                Box::new(GatedStageHandler {
                    export_dir: export_dir.clone(),
                    gate_label: Some("j0".to_string()),
                    entered: Some(Arc::clone(&j0_entered)),
                    release: Some(Arc::clone(&j0_release)),
                }),
            )
            .unwrap();
        handlers
            .register(
                hold_def,
                Box::new(HoldTicketHandler { entered: Arc::clone(&hold_entered), release: Arc::clone(&hold_release) }),
            )
            .unwrap();

        let cfg = JobsConfig { max_running: 4, retain_ended: 2, ..JobsConfig::default() };
        let sched = Arc::new(BusJobScheduler::new(cfg).unwrap());
        let mut bus = Bus::new(BusParts {
            table,
            handlers,
            router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
            journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
            streams: Streams::new(activity),
            env: Arc::new(TestEnv(AtomicU64::new(1))),
            stream: STREAM.to_string(),
            manifests: manifests(),
        });
        bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
        bus.mark_long_running(cid("test.slow@1")).unwrap();
        let bus = Arc::new(bus);

        let mut sessions = SessionTable::new();
        let mut id = Identity::new(PrincipalId::new("alice").unwrap());
        id.os_user = Some(OsUser::new("alice").unwrap());
        let ch = TestChannel {
            kind: ChannelKind::Gui,
            identity: id.clone(),
            session: sessions.open_session(SessionId::new("gui-1").unwrap()).unwrap(),
        };
        let ch_hold = TestChannel {
            kind: ChannelKind::Gui,
            identity: id,
            session: sessions.open_session(SessionId::new("gui-hold").unwrap()).unwrap(),
        };
        let view0 = SnapshotView { head: GENESIS_PREV };

        let _j0_guard = SignalOnDrop::new(&j0_release);
        let CommandResult::Job { job_id: j0 } = bus
            .execute(
                &Call { sessions: &sessions, channel: &ch, view: &view0, roots: &NoRoots },
                &Invocation::new(cid("test.slow@1"), json(r#"{"label":"j0","file":"active.txt"}"#)),
            )
            .unwrap()
        else {
            panic!()
        };
        j0_entered.wait(Duration::from_secs(5), "prune_part_b_j0_entered");

        std::thread::scope(|scope| {
            let _hold_guard = SignalOnDrop::new(&hold_release);
            let _j0_scope_guard = SignalOnDrop::new(&j0_release);

            let hold_h = scope.spawn(|| {
                let _entered_guard = SignalOnDrop::new(&hold_entered);
                let res = bus.execute(
                    &Call { sessions: &sessions, channel: &ch_hold, view: &view0, roots: &NoRoots },
                    &Invocation::new(cid("test.hold_main@1"), json("{}")),
                );
                assert!(res.is_err());
            });
            hold_entered.wait(Duration::from_secs(5), "prune_part_b_hold_entered");
            j0_release.set();
            let dl = Instant::now() + Duration::from_secs(5);
            while bus.branch_writers(MAIN) < 2 {
                assert!(Instant::now() < dl);
                std::thread::sleep(Duration::from_millis(2));
            }

            // Run 2 direct Jobs tasks to trigger Jobs::prune eviction of j0 while j0 is committing.
            for _ in 0..2 {
                let exec = fid_jobs::Execution::new(cid("test.nop@1"), |_s, _c| Ok(()));
                let did = sched.jobs().submit(exec, fid_jobs::JobOpts::default()).unwrap();
                let rec = sched.jobs().wait(did, Duration::from_secs(5)).unwrap();
                assert_eq!(rec.state, JobState::Succeeded);
            }
            assert_eq!(sched.status(j0).unwrap_err(), JobErrorCode::NotFound);

            // Start blocking wait_outcome(j0, 5s) while j0 is still committing, then unblock.
            let wait_h = scope.spawn(|| {
                wait_started.set();
                sched.wait_outcome(j0, Duration::from_secs(5))
            });
            wait_started.wait(Duration::from_secs(5), "prune_part_b_wait_started");
            std::thread::sleep(Duration::from_millis(15));
            hold_release.set();
            hold_h.join().unwrap();

            let out = wait_h.join().unwrap().unwrap().expect("j0 outcome");
            assert!(matches!(out, Ok(CommandResult::Done { entry: Some(_), .. })), "got {out:?}");
            assert_eq!(dir_entries(&export_dir), vec!["active.txt"]);
        });
    }
}

/// Regression tests for Wave-1 Finding 2 (`wait_outcome` after `take_outcome` must fail fast with
/// `NotFound` even on `Duration::MAX`, `take_outcome` must clean `ended_order` so `retain_ended`
/// capacity is preserved) AND cancel-at-exit-boundary prepared-file cleanup over the `work_out` slot.
#[test]
fn bus_job_scheduler_wait_outcome_after_take_outcome_ended_order_and_cancel_boundary() {
    let dir = TempDir::new("wait-take-cancel");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let journal = Arc::new(MemJournal::default());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let entered = Signal::new();
    let release = Signal::new();

    let slow_def = make_def("test.slow", "W2", "write_root", &["SlowWritten"]);
    let table = Arc::new(
        CommandTable::build(MANIFEST, vec![slow_def.clone()], Catalogue::geo_frame().unwrap(), &ContextTypes::new())
            .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            slow_def,
            Box::new(GatedStageHandler {
                export_dir: export_dir.clone(),
                gate_label: Some("boundary".to_string()),
                entered: Some(Arc::clone(&entered)),
                release: Some(Arc::clone(&release)),
            }),
        )
        .unwrap();

    let cfg = JobsConfig { max_running: 2, retain_ended: 2, ..JobsConfig::default() };
    let sched = Arc::new(BusJobScheduler::new(cfg).unwrap());
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
    bus.mark_long_running(cid("test.slow@1")).unwrap();

    let mut sessions = SessionTable::new();
    let mut id = Identity::new(PrincipalId::new("alice").unwrap());
    id.os_user = Some(OsUser::new("alice").unwrap());
    let ch = TestChannel {
        kind: ChannelKind::Gui,
        identity: id,
        session: sessions.open_session(SessionId::new("gui-alice").unwrap()).unwrap(),
    };

    // 1. Run j1 and j2 to completion with retain_ended = 2.
    let v0 = SnapshotView { head: GENESIS_PREV };
    let CommandResult::Job { job_id: j1 } = bus
        .execute(
            &Call { sessions: &sessions, channel: &ch, view: &v0, roots: &NoRoots },
            &Invocation::new(cid("test.slow@1"), json(r#"{"label":"j1","file":"f1.txt"}"#)),
        )
        .unwrap()
    else {
        panic!()
    };
    let CommandResult::Done { entry: Some(h1), .. } =
        sched.wait_outcome(j1, Duration::from_secs(5)).unwrap().unwrap().unwrap()
    else {
        panic!()
    };

    let v1 = SnapshotView { head: h1 };
    let CommandResult::Job { job_id: j2 } = bus
        .execute(
            &Call { sessions: &sessions, channel: &ch, view: &v1, roots: &NoRoots },
            &Invocation::new(cid("test.slow@1"), json(r#"{"label":"j2","file":"f2.txt"}"#)),
        )
        .unwrap()
    else {
        panic!()
    };
    let CommandResult::Done { entry: Some(h2), .. } =
        sched.wait_outcome(j2, Duration::from_secs(5)).unwrap().unwrap().unwrap()
    else {
        panic!()
    };

    // 2. Take j2 -> wait_outcome(j2, Duration::MAX) & wait_outcome(j2, 2s) MUST return NotFound in < 50 ms!
    assert!(sched.take_outcome(j2).is_some());
    let t0 = Instant::now();
    assert_eq!(sched.wait_outcome(j2, Duration::MAX), Err(JobErrorCode::NotFound));
    assert_eq!(sched.wait_outcome(j2, Duration::from_secs(2)), Err(JobErrorCode::NotFound));
    assert!(
        t0.elapsed() < Duration::from_millis(50),
        "wait_outcome after take_outcome must fail immediately, took {:?}",
        t0.elapsed()
    );

    // 3. Run j3 -> because take_outcome(j2) cleaned ended_order, retain_ended=2 MUST keep BOTH j1 and j3!
    let v2 = SnapshotView { head: h2 };
    let CommandResult::Job { job_id: j3 } = bus
        .execute(
            &Call { sessions: &sessions, channel: &ch, view: &v2, roots: &NoRoots },
            &Invocation::new(cid("test.slow@1"), json(r#"{"label":"j3","file":"f3.txt"}"#)),
        )
        .unwrap()
    else {
        panic!()
    };
    let CommandResult::Done { entry: Some(h3), .. } =
        sched.wait_outcome(j3, Duration::from_secs(5)).unwrap().unwrap().unwrap()
    else {
        panic!()
    };
    assert!(sched.outcome(j1).is_some(), "take_outcome(j2) must clean ended_order so j1 is not prematurely evicted");
    assert!(sched.outcome(j3).is_some());

    // 4. Cancel-at-exit-boundary: handler ignores CancelToken and returns Ok(prepared="boundary.txt")
    //    right after cancel -> adapter MUST drop JobWorkOutput, unlink temp file, and commit nothing.
    let v3 = SnapshotView { head: h3 };
    let _release_guard = SignalOnDrop::new(&release);
    let CommandResult::Job { job_id: jb } = bus
        .execute(
            &Call { sessions: &sessions, channel: &ch, view: &v3, roots: &NoRoots },
            &Invocation::new(cid("test.slow@1"), json(r#"{"label":"boundary","file":"boundary.txt"}"#)),
        )
        .unwrap()
    else {
        panic!()
    };
    entered.wait(Duration::from_secs(5), "cancel_boundary_entered");
    sched.cancel(jb).unwrap();
    release.set();
    let err = sched.wait_outcome(jb, Duration::from_secs(5)).unwrap().expect("cancel outcome").unwrap_err();
    assert_eq!((err.code().as_str(), err.reason()), ("cancelled", "requested"));
    assert_eq!(journal.tail().unwrap(), Some((3, h3)));
    assert_eq!(dir_entries(&export_dir), vec!["f1.txt", "f2.txt", "f3.txt"]);
}

struct FastReadHandler;

impl Handler for FastReadHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        unreachable!("run_extended overrides run")
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        _params: &ValidParams,
        _ctx: &HandlerCtx,
        _caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        Ok(HandlerOutcome::with_result(Vec::new(), Some(json(r#"{"ok":true}"#))))
    }
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Regression test for Bug #W2-1 (Active-Submit Watermark): under heavy concurrent direct
/// `sched.jobs().submit(...)` storm + `outcome()` contention with minimum `early_terminal_cap == 64`
/// (`max_running = 4, queue_cap = 16, retain_ended = 1`), zero real Bus W2 commits may be lost,
/// zero Bus jobs (W2 or R0) may wedge in `st.pending`, and zero `StagedTempFile`s may leak or
/// remain unplaced strictly BEFORE `BusJobScheduler::drop`.
#[test]
fn bus_job_scheduler_direct_jobs_storm_never_loses_w2_commits_or_leaks_prepared_files() {
    const N_BUS_THREADS: usize = 4;
    const W2_PER_THREAD: usize = 40;
    const R0_PER_THREAD: usize = 50;
    const TOTAL_W2: usize = N_BUS_THREADS * W2_PER_THREAD;
    const TOTAL_R0: usize = N_BUS_THREADS * R0_PER_THREAD;

    let dir = TempDir::new("direct-storm-w2");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let journal = Arc::new(MemJournal::default());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));

    let mut branches = Branches::genesis(TypesDigest::from_bytes(GENESIS_PREV.0));
    let origin = fid_journal::branch::EntryOrigin {
        kind: fid_journal::PrincipalKind::Human,
        command: fid_journal::branch::CREATE_BRANCH.into(),
        major: 1,
        class: fid_types::SideEffect::W2,
        branch: MAIN.into(),
        source: fid_journal::branch::EventSource::Handler,
        human_assertion: None,
    };
    for idx in 0..TOTAL_W2 {
        let ev = fid_journal::branch::BranchEvent::Created {
            name: BranchName::parse(&format!("w{idx}")).unwrap(),
            from: TypesDigest::from_bytes(GENESIS_PREV.0),
        };
        branches.apply(&origin, &ev).unwrap();
    }
    let sentinel_ev = fid_journal::branch::BranchEvent::Created {
        name: BranchName::parse("sentinel").unwrap(),
        from: TypesDigest::from_bytes(GENESIS_PREV.0),
    };
    branches.apply(&origin, &sentinel_ev).unwrap();

    let branch_hook = Arc::new(BranchHook::new(branches));
    let router = Arc::new(SessionRouter::with_branches(
        BranchName::parse(MAIN).unwrap(),
        Arc::clone(&branch_hook) as Arc<dyn BranchState>,
    ));

    let mut sessions = SessionTable::new();
    let mut id = Identity::new(PrincipalId::new("alice").unwrap());
    id.os_user = Some(OsUser::new("alice").unwrap());

    let mut w2_channels_by_thread: Vec<Vec<(usize, TestChannel)>> =
        (0..N_BUS_THREADS).map(|_| Vec::with_capacity(W2_PER_THREAD)).collect();
    for idx in 0..TOTAL_W2 {
        let s = sessions.open_session(SessionId::new(&format!("s-w{idx}")).unwrap()).unwrap();
        router.open_branch(&s, BranchName::parse(&format!("w{idx}")).unwrap()).unwrap();
        let ch = TestChannel { kind: ChannelKind::Gui, identity: id.clone(), session: s };
        w2_channels_by_thread[idx / W2_PER_THREAD].push((idx, ch));
    }
    let mut r0_channels: Vec<TestChannel> = Vec::with_capacity(N_BUS_THREADS);
    for t in 0..N_BUS_THREADS {
        let s = sessions.open_session(SessionId::new(&format!("s-r0-{t}")).unwrap()).unwrap();
        r0_channels.push(TestChannel { kind: ChannelKind::Gui, identity: id.clone(), session: s });
    }
    let s_sentinel = sessions.open_session(SessionId::new("s-sentinel").unwrap()).unwrap();
    router.open_branch(&s_sentinel, BranchName::parse("sentinel").unwrap()).unwrap();
    let ch_sentinel = TestChannel { kind: ChannelKind::Gui, identity: id, session: s_sentinel };

    let slow_def = make_def("test.slow", "W2", "write_root", &["SlowWritten"]);
    let r0_def = make_def("test.fast_r0", "R0", "none", &[]);
    let table = Arc::new(
        CommandTable::build(
            MANIFEST,
            vec![slow_def.clone(), r0_def.clone()],
            Catalogue::geo_frame().unwrap(),
            &ContextTypes::new(),
        )
        .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            slow_def,
            Box::new(GatedStageHandler {
                export_dir: export_dir.clone(),
                gate_label: None,
                entered: None,
                release: None,
            }),
        )
        .unwrap();
    handlers.register(r0_def, Box::new(FastReadHandler)).unwrap();

    let cfg = JobsConfig { max_running: 4, queue_cap: 16, retain_ended: 1, ..JobsConfig::default() };
    let sched = Arc::new(BusJobScheduler::new(cfg).unwrap());
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::clone(&router) as Arc<dyn Router>,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(TestEnv(AtomicU64::new(1))),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn BranchState>);
    bus.set_job_scheduler(Arc::clone(&sched) as Arc<dyn JobScheduler>);
    bus.mark_long_running(cid("test.slow@1")).unwrap();
    bus.mark_long_running(cid("test.fast_r0@1")).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let sample_captured = Arc::new(AtomicBool::new(false));
    let direct_sample_id: Arc<Mutex<Option<JobId>>> = Arc::new(Mutex::new(None));
    let view0 = SnapshotView { head: GENESIS_PREV };

    let mut w2_submitted: Vec<(usize, Uuid)> = Vec::with_capacity(TOTAL_W2);
    let mut r0_submitted: Vec<Uuid> = Vec::with_capacity(TOTAL_R0);

    std::thread::scope(|scope| {
        let _stop_guard = StopOnDrop(Arc::clone(&stop));

        // 8 direct-storm threads hammering sched.jobs().submit(...)
        let mut storm_handles = Vec::with_capacity(8);
        for _ in 0..8 {
            let sched_ref = Arc::clone(&sched);
            let stop_ref = Arc::clone(&stop);
            let captured_ref = Arc::clone(&sample_captured);
            let sample_ref = Arc::clone(&direct_sample_id);
            storm_handles.push(scope.spawn(move || {
                let cmd = cid("test.direct@1");
                while !stop_ref.load(Ordering::Acquire) {
                    let exec = fid_jobs::Execution::new(cmd.clone(), |_s, _c| Ok(()));
                    match sched_ref.jobs().submit(exec, fid_jobs::JobOpts::default()) {
                        Ok(did) => {
                            if !captured_ref.load(Ordering::Relaxed) && !captured_ref.swap(true, Ordering::AcqRel) {
                                *sample_ref.lock().unwrap_or_else(PoisonError::into_inner) = Some(did);
                            }
                        }
                        Err(JobErrorCode::QueueFull) => std::thread::yield_now(),
                        Err(e) => panic!("unexpected direct submit err: {e}"),
                    }
                }
            }));
        }

        // 4 outcome() contender threads amplifying AdapterShared::state lock contention
        let mut contender_handles = Vec::with_capacity(4);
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

        // 4 Bus submitter threads interleaving 40 real W2 StagedTempFile jobs + 50 fast R0 jobs each
        let bus_ref = &bus;
        let sessions_ref = &sessions;
        let view_ref = &view0;
        let mut bus_handles = Vec::with_capacity(N_BUS_THREADS);
        for (w2_chans, r0_ch) in w2_channels_by_thread.into_iter().zip(r0_channels) {
            let stop_ref = Arc::clone(&stop);
            bus_handles.push(scope.spawn(move || {
                let mut local_w2 = Vec::with_capacity(W2_PER_THREAD);
                let mut local_r0 = Vec::with_capacity(R0_PER_THREAD);
                let submit_retry = |ch: &TestChannel, inv: &Invocation| -> Uuid {
                    let retry_dl = Instant::now() + Duration::from_secs(20);
                    let call = Call { sessions: sessions_ref, channel: ch, view: view_ref, roots: &NoRoots };
                    loop {
                        assert!(!stop_ref.load(Ordering::Acquire), "storm stopped unexpectedly during Bus submit");
                        match bus_ref.execute(&call, inv) {
                            Ok(CommandResult::Job { job_id }) => return job_id,
                            Ok(other) => panic!("expected CommandResult::Job, got {other:?}"),
                            Err(e) if (e.code().as_str(), e.reason()) == ("precondition", "false") => {
                                assert!(Instant::now() < retry_dl, "Bus submit timed out retrying QueueFull");
                                std::thread::yield_now();
                            }
                            Err(e) => panic!("unexpected Bus execute err: {e}"),
                        }
                    }
                };

                let mut w2_iter = w2_chans.into_iter();
                for step in 0..R0_PER_THREAD {
                    let r0_inv = Invocation::new(cid("test.fast_r0@1"), json(&format!(r#"{{"label":"r0-{step}"}}"#)));
                    local_r0.push(submit_retry(&r0_ch, &r0_inv));
                    if let Some((idx, w2_ch)) = w2_iter.next() {
                        let w2_inv = Invocation::new(
                            cid("test.slow@1"),
                            json(&format!(r#"{{"label":"w{idx}","file":"w{idx}.txt"}}"#)),
                        );
                        let jid = submit_retry(&w2_ch, &w2_inv);
                        local_w2.push((idx, jid));
                    }
                }
                (local_w2, local_r0)
            }));
        }

        for h in bus_handles {
            let (lw2, lr0) = h.join().unwrap();
            w2_submitted.extend(lw2);
            r0_submitted.extend(lr0);
        }
        stop.store(true, Ordering::Release);
        for h in storm_handles {
            h.join().unwrap();
        }
        for h in contender_handles {
            h.join().unwrap();
        }
    });

    // Drain Jobs to 0 active (Queued or Running) workers.
    let drain_dl = Instant::now() + Duration::from_secs(10);
    while sched.jobs().list().iter().any(|r| !r.state.is_terminal()) {
        assert!(Instant::now() < drain_dl, "Jobs workers did not drain within 10s");
        std::thread::sleep(Duration::from_millis(2));
    }

    // Post-storm FIFO sentinel Bus W2 commit guarantees run_committer has drained every prior message.
    let sentinel_inv = Invocation::new(cid("test.slow@1"), json(r#"{"label":"sentinel","file":"sentinel.txt"}"#));
    let CommandResult::Job { job_id: sentinel_id } = bus
        .execute(&Call { sessions: &sessions, channel: &ch_sentinel, view: &view0, roots: &NoRoots }, &sentinel_inv)
        .unwrap()
    else {
        panic!("expected CommandResult::Job for sentinel")
    };
    let sentinel_out = sched.wait_outcome(sentinel_id, Duration::from_secs(10)).unwrap().expect("sentinel outcome");
    assert!(matches!(sentinel_out, Ok(CommandResult::Done { entry: Some(_), .. })), "sentinel={sentinel_out:?}");

    // Airtight assertions strictly BEFORE drop(bus); drop(sched);!
    assert_eq!(w2_submitted.len(), TOTAL_W2);
    assert_eq!(r0_submitted.len(), TOTAL_R0);
    for (idx, jid) in &w2_submitted {
        assert!(
            journal.branch_head(&format!("w{idx}")).unwrap().is_some(),
            "lost W2 commit on branch w{idx} (jid={jid})"
        );
        assert!(
            !matches!(sched.wait_outcome(*jid, Duration::from_millis(50)), Ok(None) | Ok(Some(Err(_)))),
            "W2 job w{idx} ({jid}) permanently wedged or failed"
        );
    }
    for jid in &r0_submitted {
        assert!(
            !matches!(sched.wait_outcome(*jid, Duration::from_millis(50)), Ok(None) | Ok(Some(Err(_)))),
            "R0 job {jid} permanently wedged or failed"
        );
    }

    let mut expected_files: Vec<String> = (0..TOTAL_W2).map(|idx| format!("w{idx}.txt")).collect();
    expected_files.push("sentinel.txt".to_string());
    expected_files.sort();
    assert_eq!(
        dir_entries(&export_dir),
        expected_files,
        "every W2 job and sentinel must place its file with 0 leaked .tmp files before Drop"
    );
    for fname in &expected_files {
        assert_eq!(std::fs::read_to_string(export_dir.join(fname)).unwrap(), format!("bytes:{fname}"));
    }

    let did = direct_sample_id
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .expect("direct storm must have submitted at least one direct job");
    assert_eq!(sched.wait_outcome(did.as_uuid(), Duration::from_millis(50)), Err(JobErrorCode::NotFound));

    drop(bus);
    drop(sched);
}
