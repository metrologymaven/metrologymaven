//! Acceptance criteria of spec node CORE.BUS.PIPE.STAGE (AC-1 to AC-3, AC-6 to AC-10, AC-12 and AC-13),
//! plus the commit-stage compare-and-swap, commit hooks, poisoning, the bus's agent-branch
//! check and the reason parameter, against `fixtures/core/bus/pipe/stage/probes/registry.json`
//! and `cases.json`, written by the independent reference
//! `fixtures/core/bus/pipe/stage/make_fixtures.py` (outcomes hand-labelled from the spec).
//! Commits go to a real `fid_journal::Journal`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{
    BusError, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason, ValidationReason,
};
use fid_bus::handler::{
    EntityId, EntityRef, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet,
};
use fid_bus::handler::{SettingKey, StateView, ValidParams};
use fid_bus::pipeline::{AppendFailure, AppendOutcome, DecisionState};
use fid_bus::pipeline::{
    Bus, BusEnv, BusParts, Call, CommandResult, CommitHook, CommitRecord, Invocation, OutputSource, RecordJournal,
    Router, SessionStart, Stage, StageProbe, StagedFold, SystemCall, Watch,
};
use fid_bus::policy::projection::{
    EntryOrigin, RequestBook, RequestId, RequestState, REQUEST_APPROVED, REQUEST_FILED, REQUEST_REJECTED,
    REQUEST_WITHDRAWN,
};
use fid_bus::principal::Principal;
use fid_bus::principal::{Channel, ChannelKind, Identity, OsUser, PrincipalId, PrincipalKind, PrincipalRef};
use fid_bus::principal::{SessionId, SessionKey, SessionTable};
use fid_bus::route::SessionRouter;
use fid_bus::validate::{CommandTable, NoRoots};
use fid_canon::{parse, CValue, Digest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{format_utc, ActivityLog, ActivityLogConfig, RecordingFlag, Streams, CURRENT_FILE};
use fid_journal::{
    AiAssistance, AppendRequest, CommandDraft, DraftBody, EntryDraft, EntryHash, EntryHeader, EntryPayload, EntryTime,
    Field, HeaderBody, Journal, Manifests, ObservedInput, OutputDigest, PrincipalDraft, ReplayRecord, TaggedDigest,
    R1_RESULT_TAG,
};
use fid_registry::{Catalogue, CommandDef, ContextTypes};
use fid_store::ProjectLocation;
use fid_types::{CommandId, Determinism, SideEffect};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

type Obj = BTreeMap<String, CValue>;

const MANIFEST: Digest = Digest([7; 32]);
const STREAM: &str = "record";
const MAIN: &str = "main";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_json(rel: &str) -> CValue {
    let bytes = std::fs::read(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
    parse(&bytes).unwrap()
}

fn obj(v: &CValue) -> &Obj {
    match v {
        CValue::Obj(o) => o,
        other => panic!("not an object: {other:?}"),
    }
}

fn arr<'a>(o: &'a Obj, k: &str) -> &'a [CValue] {
    match o.get(k) {
        Some(CValue::Arr(a)) => a,
        other => panic!("{k}: {other:?}"),
    }
}

fn st<'a>(o: &'a Obj, k: &str) -> &'a str {
    match o.get(k) {
        Some(CValue::Str(s)) => s,
        other => panic!("{k}: {other:?}"),
    }
}

fn strs(o: &Obj, k: &str) -> Vec<String> {
    arr(o, k)
        .iter()
        .map(|v| match v {
            CValue::Str(s) => s.clone(),
            other => panic!("{k}: {other:?}"),
        })
        .collect()
}

fn json(s: &str) -> CValue {
    parse(s.as_bytes()).unwrap()
}

fn cases() -> CValue {
    read_json("fixtures/core/bus/pipe/stage/probes/cases.json")
}

fn defs() -> Vec<CommandDef> {
    let r = read_json("fixtures/core/bus/pipe/stage/probes/registry.json");
    arr(obj(&r), "commands").iter().map(|c| CommandDef::from_value(with_a_length(c.clone())).unwrap()).collect()
}

/// `test.request@1` takes a length as well, so that a request can have a value with a unit.
fn with_a_length(mut command: CValue) -> CValue {
    let CValue::Obj(o) = &mut command else { panic!("{command:?}") };
    if o["id"] == CValue::Str("test.request".into()) {
        let Some(CValue::Obj(schema)) = o.get_mut("params_schema") else { panic!() };
        let Some(CValue::Obj(properties)) = schema.get_mut("properties") else { panic!() };
        properties.insert("length".into(), json(r#"{"type":"number","x-quantity":"length"}"#));
    }
    command
}

fn cid(s: &str) -> CommandId {
    CommandId::parse(s).unwrap()
}

fn manifests() -> Manifests {
    Manifests { registry: MANIFEST, kernel: Digest([2; 32]), kernel_state: None }
}

fn assert_err<T: std::fmt::Debug>(r: Result<T, BusError>, code: &str, reason: &str) -> BusError {
    let e = r.unwrap_err();
    assert_eq!((e.code().to_string().as_str(), e.reason()), (code, reason), "{e}");
    e
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("fid-stage-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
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

// ------------------------------------------------------------------ channels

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

fn channel(table: &mut SessionTable, wire: &str, subject: &str) -> TestChannel {
    let kind = ChannelKind::from_wire(wire).unwrap();
    let mut identity = Identity::new(PrincipalId::new(subject).unwrap());
    identity.os_user = Some(OsUser::new(subject).unwrap());
    if matches!(kind, ChannelKind::ServerSession | ChannelKind::Internal) {
        identity.acting_for =
            Some(PrincipalRef { kind: PrincipalKind::Human, id: PrincipalId::new("trigger").unwrap() });
    }
    let session = table.open_session(SessionId::new(&format!("{wire}-{subject}")).unwrap()).unwrap();
    TestChannel { kind, identity, session }
}

// ------------------------------------------------------------------ state, env, handler

struct View {
    head: Digest,
}

impl StateView for View {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> Digest {
        self.head
    }
    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

/// The host inputs. `mono` is a counter every `now` and `request_id` advances (`now` returns
/// the advanced value); with `stepped_back` set, the wall clock reads an hour early.
struct Env {
    mono: AtomicU64,
    stepped_back: AtomicBool,
}

impl BusEnv for Env {
    fn now(&self) -> EntryTime {
        let mut since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        if self.stepped_back.load(Ordering::SeqCst) {
            since -= std::time::Duration::from_secs(3600);
        }
        let mono_ns = self.mono.fetch_add(1, Ordering::SeqCst) + 1;
        EntryTime { utc: format_utc(since), mono_ns, sync: "ntp".into() }
    }
    fn seed(&self) -> u64 {
        42
    }
    fn request_id(&self) -> Result<RequestId, BusError> {
        let n = u128::from(self.mono.fetch_add(1, Ordering::SeqCst));
        // UUIDv7 layout: version nibble 7, variant bits 10.
        let v = (0x0190_0000_0000_7000_8000_0000_0000_0000u128) | (n & 0xffff_ffff);
        RequestId::from_uuid(Uuid::from_u128(v))
    }
}

/// The head of the state that a person decides on, where a test gives one.
const DECISION_HEAD: Digest = Digest([7; 32]);

struct OnMain;

impl DecisionState for OnMain {
    fn view(&self) -> Result<Box<dyn StateView>, BusError> {
        Ok(Box::new(View { head: DECISION_HEAD }))
    }
}

/// The probe handler: behaviour chosen by `target` (see the reference script).
struct ProbeHandler {
    calls: Arc<AtomicUsize>,
    emits: bool,
}

/// What the probe handler puts in its replay record for some targets.
fn probe_record(target: Option<&str>, ctx: &HandlerCtx) -> Result<(), BusError> {
    match target {
        // 13 MB of decisions, more than a payload holds.
        Some("large record") => (0..65_536).try_for_each(|_| ctx.record().decide(&"x".repeat(200))),
        Some("many decisions") => (0..65_537).try_for_each(|_| ctx.record().decide("CONFORMS")),
        // Not a valid decision.
        Some("bad record") => ctx.record().decide(&"x".repeat(300)),
        _ => Ok(()),
    }
}

fn event(t: &str, body: CValue) -> Event {
    Event::new(EventType::new(t).unwrap(), body)
}

impl Handler for ProbeHandler {
    /// A target that begins with `dry` stands for what may only be looked at.
    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let dry = matches!(obj(params.value()).get("target"), Some(CValue::Str(s)) if s.starts_with("dry"));
        if dry && !(caps.dry_run() && ctx.before_request()) {
            return Err(HandlerError::Refused(BusError::Validation(
                ValidationReason::Schema,
                Detail::new("this is no look before a request"),
            )));
        }
        let (events, result) = self.run_with_result(view, params, ctx)?;
        Ok(HandlerOutcome::with_result(events, result))
    }

    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.emits {
            return Ok(Vec::new());
        }
        let p = obj(params.value());
        let target = p.get("target").and_then(|v| if let CValue::Str(s) = v { Some(s.as_str()) } else { None });
        probe_record(target, ctx)?;
        let mut body = Obj::new();
        body.insert("target".into(), p.get("target").cloned().unwrap_or(CValue::Null));
        body.insert("count".into(), p.get("count").cloned().unwrap_or(CValue::Null));
        match target {
            Some("refuse") => Err(HandlerError::Refused(BusError::Precondition(
                PreconditionReason::False,
                Detail::new("probe handler refuses"),
            ))),
            Some("gone") => {
                Err(HandlerError::Refused(BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("nowhere"))))
            }
            Some("forbidden") => {
                Err(HandlerError::Refused(BusError::Policy(PolicyReason::HumanOnly, Detail::new("not for you"))))
            }
            Some("on-main") if view.head() != DECISION_HEAD => Err(HandlerError::Refused(BusError::NotFound(
                NotFoundReason::UnknownEntity,
                Detail::new("not on this branch"),
            ))),
            Some("cancelled") => Err(HandlerError::Cancelled),
            Some("undeclared") => Ok(vec![event("TestOther", CValue::Obj(body))]),
            _ => Ok(vec![event("TestWritten", CValue::Obj(body))]),
        }
    }
}

// ------------------------------------------------------------------ probes and hooks

#[derive(Default)]
struct Recorder {
    log: Mutex<Vec<Stage>>,
    fail_at: Mutex<Option<Stage>>,
}

impl Recorder {
    fn names(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().map(|s| s.as_str().to_string()).collect()
    }
    fn clear(&self) {
        self.log.lock().unwrap().clear();
    }
}

fn probe_error(stage: Stage) -> BusError {
    BusError::Precondition(PreconditionReason::CapabilityMissing, Detail::new(&format!("probe at {stage}")))
}

impl StageProbe for Recorder {
    fn enter(&self, stage: Stage) -> Result<(), BusError> {
        self.log.lock().unwrap().push(stage);
        if *self.fail_at.lock().unwrap() == Some(stage) {
            return Err(probe_error(stage));
        }
        Ok(())
    }
}

/// One entry a hook was called for.
#[derive(Clone)]
struct Seen {
    origin: Option<EntryOrigin>,
    header: EntryHeader,
    payload: EntryPayload,
    decided_at: Digest,
    events: Vec<Event>,
}

/// Records precommits and folds; can refuse either.
struct Counting {
    watch: Watch,
    refuse_precommit: AtomicBool,
    refuse_fold: AtomicBool,
    precommits: Mutex<Vec<Seen>>,
    folds: Mutex<Vec<Seen>>,
}

impl Counting {
    fn new(watch: Watch) -> Arc<Counting> {
        Arc::new(Counting {
            watch,
            refuse_precommit: AtomicBool::new(false),
            refuse_fold: AtomicBool::new(false),
            precommits: Mutex::new(Vec::new()),
            folds: Mutex::new(Vec::new()),
        })
    }
}

fn seen(r: &CommitRecord<'_>, events: &[Event]) -> Seen {
    Seen {
        origin: r.origin().cloned(),
        header: r.header().clone(),
        payload: r.payload().clone(),
        decided_at: r.decided_at(),
        events: events.to_vec(),
    }
}

fn stale() -> BusError {
    BusError::Conflict(fid_bus::error::ConflictReason::HeadMoved, Detail::new("hook: decided-against state moved"))
}

struct CountingStage<'a> {
    hook: &'a Counting,
    staged: Vec<Seen>,
}

impl CommitHook for Counting {
    fn name(&self) -> &str {
        "counting"
    }
    fn watch(&self) -> Watch {
        self.watch.clone()
    }
    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(CountingStage { hook: self, staged: Vec::new() }))
    }
}

impl StagedFold for CountingStage<'_> {
    fn precommit(&mut self, r: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        assert_eq!(r.hash(), r.header().hash);
        assert_eq!(r.promoted_from(), None);
        self.hook.precommits.lock().unwrap().push(seen(r, events));
        if self.hook.refuse_precommit.load(Ordering::SeqCst) {
            return Err(stale());
        }
        self.staged.push(seen(r, events));
        Ok(())
    }
    fn install(self: Box<Self>) -> Result<(), BusError> {
        self.hook.folds.lock().unwrap().extend(self.staged);
        if self.hook.refuse_fold.load(Ordering::SeqCst) {
            return Err(stale());
        }
        Ok(())
    }
}

/// The request book as an origin-bound commit hook: the staged state is a copy of the book.
struct BookHook {
    book: Mutex<RequestBook>,
}

struct BookStage<'a> {
    hook: &'a BookHook,
    copy: RequestBook,
}

impl CommitHook for BookHook {
    fn name(&self) -> &str {
        "requests"
    }
    fn watch(&self) -> Watch {
        Watch::Effects(
            [REQUEST_FILED, REQUEST_APPROVED, REQUEST_WITHDRAWN, REQUEST_REJECTED]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        )
    }
    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(BookStage { hook: self, copy: self.book.lock().unwrap().clone() }))
    }
}

impl StagedFold for BookStage<'_> {
    fn precommit(&mut self, r: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        self.copy.apply_entry(r.origin().unwrap(), events)
    }
    fn install(self: Box<Self>) -> Result<(), BusError> {
        *self.hook.book.lock().unwrap() = self.copy;
        Ok(())
    }
}

/// A hook whose install panics (a bug inside a hook, after the append).
struct Panicking;

struct PanickingStage;

impl CommitHook for Panicking {
    fn name(&self) -> &str {
        "panicking"
    }
    fn watch(&self) -> Watch {
        Watch::All
    }
    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(PanickingStage))
    }
}

impl StagedFold for PanickingStage {
    fn precommit(&mut self, _r: &CommitRecord<'_>, _events: &[Event]) -> Result<(), BusError> {
        Ok(())
    }
    fn install(self: Box<Self>) -> Result<(), BusError> {
        panic!("hook bug during install")
    }
}

// ------------------------------------------------------------------ routers

/// The harness router: commits as [`SessionRouter`] (agent commits refused); requests to the
/// open branch, except an agent's, which go to `agent/<id>` (the request's source branch).
struct Harnessed {
    open: SessionRouter,
}

impl Router for Harnessed {
    fn branch(&self, principal: &Principal, channel: &dyn Channel, def: &CommandDef) -> Result<String, BusError> {
        self.open.branch(principal, channel, def)
    }
    fn request_branch(&self, principal: &Principal, channel: &dyn Channel) -> Result<String, BusError> {
        if principal.kind() == PrincipalKind::Agent {
            return Ok(format!("agent/{}", principal.id().as_str()));
        }
        self.open.request_branch(principal, channel)
    }
}

/// A hostile router: routes everything, an agent's writes and requests included, to one
/// fixed name of its choosing.
struct Hostile(&'static str);

impl Router for Hostile {
    fn branch(&self, _p: &Principal, _c: &dyn Channel, _d: &CommandDef) -> Result<String, BusError> {
        Ok(self.0.into())
    }
    fn request_branch(&self, _p: &Principal, _c: &dyn Channel) -> Result<String, BusError> {
        Ok(self.0.into())
    }
}

// ------------------------------------------------------------------ journal

/// `TestJournal::fail_append` values.
const APPEND_OK: u8 = 0;
/// An append failure with an unknown outcome (`internal/journal_unavailable`).
const APPEND_UNKNOWN: u8 = 1;
/// An append refused with a known outcome (`conflict/head_moved`).
const APPEND_REFUSED: u8 = 2;

/// A real journal with an append fault switch. `tail` records the env's monotonic counter
/// when the commit stage reads the tail (under the commit lock).
struct TestJournal {
    inner: Arc<Journal>,
    fail_append: AtomicU8,
    env: Arc<Env>,
    mono_at_tail: AtomicU64,
}

impl RecordJournal for TestJournal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        self.mono_at_tail.store(self.env.mono.load(Ordering::SeqCst), Ordering::SeqCst);
        RecordJournal::tail(self.inner.as_ref())
    }
    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        RecordJournal::branch_head(self.inner.as_ref(), branch)
    }
    fn append(&self, req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        match self.fail_append.load(Ordering::SeqCst) {
            APPEND_UNKNOWN => Err(AppendFailure {
                error: BusError::Internal(
                    fid_bus::error::InternalReason::JournalUnavailable,
                    Detail::new("injected append failure"),
                ),
                outcome: AppendOutcome::Unknown,
            }),
            APPEND_REFUSED => Err(AppendFailure { error: stale(), outcome: AppendOutcome::NotAppended }),
            _ => RecordJournal::append(self.inner.as_ref(), req),
        }
    }
    fn branch_names(&self) -> Result<Vec<String>, BusError> {
        RecordJournal::branch_names(self.inner.as_ref())
    }
    fn lookup_idempotency(&self, branch: &str, key: &str) -> Result<Option<fid_journal::IdempotencyRecord>, BusError> {
        RecordJournal::lookup_idempotency(self.inner.as_ref(), branch, key)
    }
    fn append_idempotent(
        &self,
        req: AppendRequest,
        idem: fid_journal::IdempotencyWrite,
    ) -> Result<EntryHash, AppendFailure> {
        match self.fail_append.load(Ordering::SeqCst) {
            APPEND_UNKNOWN => Err(AppendFailure {
                error: BusError::Internal(
                    fid_bus::error::InternalReason::JournalUnavailable,
                    Detail::new("injected append failure"),
                ),
                outcome: AppendOutcome::Unknown,
            }),
            APPEND_REFUSED => Err(AppendFailure { error: stale(), outcome: AppendOutcome::NotAppended }),
            _ => RecordJournal::append_idempotent(self.inner.as_ref(), req, idem),
        }
    }
    fn read_entry_events(&self, hash: &Digest) -> Result<Option<Vec<CValue>>, BusError> {
        RecordJournal::read_entry_events(self.inner.as_ref(), hash)
    }
    fn read_entry_events_on_branch(&self, branch: &str, hash: &Digest) -> Result<Option<Vec<CValue>>, BusError> {
        RecordJournal::read_entry_events_on_branch(self.inner.as_ref(), branch, hash)
    }
    fn for_each_verified_entry(
        &self,
        visit: &mut dyn FnMut(fid_journal::VerifiedEntry) -> Result<(), BusError>,
    ) -> Result<(), BusError> {
        RecordJournal::for_each_verified_entry(self.inner.as_ref(), visit)
    }
}

// ------------------------------------------------------------------ the harness

struct Harness {
    _dir: TempDir,
    alog: PathBuf,
    journal: Arc<Journal>,
    tj: Arc<TestJournal>,
    recording: Arc<RecordingFlag>,
    calls: Arc<AtomicUsize>,
    probe: Arc<Recorder>,
    env: Arc<Env>,
    bus: Bus,
    sessions: SessionTable,
    gui: TestChannel,
    cli: TestChannel,
    mcp: TestChannel,
    internal: TestChannel,
}

fn table() -> Arc<CommandTable> {
    let catalogue =
        Catalogue::from_json(&std::fs::read(root().join("fixtures/core/bus/unit/catalogue.json")).unwrap()).unwrap();
    let mut all = defs();
    all.extend(fid_bus::policy::projection::command_defs().unwrap());
    let t = CommandTable::build(MANIFEST, all, catalogue, &ContextTypes::new()).unwrap();
    assert!(t.compile_errors().is_empty(), "{:?}", t.compile_errors());
    Arc::new(t)
}

fn router(working: &str) -> SessionRouter {
    SessionRouter::new(BranchName::parse(working).unwrap())
}

fn harness(tag: &str) -> Harness {
    harness_with(tag, Arc::new(Harnessed { open: router(MAIN) }))
}

fn harness_with(tag: &str, router: Arc<dyn Router>) -> Harness {
    let dir = TempDir::new(tag);
    let (loc, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let env = Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) });
    let tj = Arc::new(TestJournal {
        inner: Arc::clone(&journal),
        fail_append: AtomicU8::new(APPEND_OK),
        env: Arc::clone(&env),
        mono_at_tail: AtomicU64::new(0),
    });
    let alog = dir.p("alog");
    let recording = Arc::new(RecordingFlag::new());
    let activity = Arc::new(ActivityLog::new(&alog, ActivityLogConfig::default(), manifests()));
    let calls = Arc::new(AtomicUsize::new(0));
    let mut handlers = HandlerSet::new();
    for d in defs() {
        let emits = !matches!(d.side_effect, SideEffect::R0 | SideEffect::R1);
        handlers.register(d, Box::new(ProbeHandler { calls: Arc::clone(&calls), emits })).unwrap();
    }
    let probe = Arc::new(Recorder::default());
    let mut bus = Bus::new(BusParts {
        table: table(),
        handlers,
        router,
        journal: Arc::clone(&tj) as Arc<dyn RecordJournal>,
        streams: Streams::with_flag(activity, Arc::clone(&recording)),
        env: Arc::clone(&env) as Arc<dyn BusEnv>,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_probe(Arc::clone(&probe) as Arc<dyn StageProbe>);
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let cli = channel(&mut sessions, "cli", "bob");
    let mcp = channel(&mut sessions, "mcp", "claude");
    let internal = channel(&mut sessions, "internal", "replay");
    Harness { _dir: dir, alog, journal, tj, recording, calls, probe, env, bus, sessions, gui, cli, mcp, internal }
}

impl Harness {
    fn head(&self) -> Digest {
        RecordJournal::branch_head(self.journal.as_ref(), MAIN).unwrap().unwrap_or(fid_journal::GENESIS_PREV)
    }

    fn tail(&self) -> Option<(u64, Digest)> {
        RecordJournal::tail(self.journal.as_ref()).unwrap()
    }

    fn chan(&self, wire: &str) -> &TestChannel {
        match wire {
            "gui" => &self.gui,
            "cli" => &self.cli,
            "mcp" => &self.mcp,
            "internal" => &self.internal,
            other => panic!("channel {other}"),
        }
    }

    fn run_on(&self, wire: &str, view: &dyn StateView, inv: &Invocation) -> Result<CommandResult, BusError> {
        let call = Call { sessions: &self.sessions, channel: self.chan(wire), view, roots: &NoRoots };
        self.bus.execute(&call, inv)
    }

    fn run(&self, wire: &str, inv: &Invocation) -> Result<CommandResult, BusError> {
        let view = View { head: self.head() };
        self.run_on(wire, &view, inv)
    }
}

fn write(target: &str, count: i64) -> Invocation {
    Invocation::new(cid("test.write@1"), json(&format!(r#"{{"target":"{target}","count":{count}}}"#)))
}

/// `inv` as the request to somebody else to make that call: `request.file_request@1`.
fn asked(inv: &Invocation) -> Invocation {
    let mut params = Obj::new();
    params.insert("command".into(), CValue::Str(inv.command.as_str().into()));
    params.insert("params".into(), inv.params.clone());
    Invocation { command: cid("request.file_request@1"), params: CValue::Obj(params), ..inv.clone() }
}

fn done(r: CommandResult) -> (Vec<Event>, Option<EntryHash>) {
    match r {
        CommandResult::Done { events, entry, .. } => (events, entry),
        other => panic!("not done: {other:?}"),
    }
}

fn stage_of(name: &str) -> Stage {
    *Stage::ALL.iter().find(|s| s.as_str() == name).unwrap_or_else(|| panic!("stage {name}"))
}

// ------------------------------------------------------------------ AC-1

/// AC-1: a W2 call passes the eight stages in the fixture's order, each once, and commits one
/// entry whose hash is the result's.
#[test]
fn ac1_stage_order() {
    let h = harness("ac1");
    let c = cases();
    let (events, entry) = done(h.run("gui", &write("a", 1)).unwrap());
    assert_eq!(h.probe.names(), strs(obj(&c), "order"));
    assert_eq!(Stage::ALL.iter().map(|s| s.as_str().to_string()).collect::<Vec<_>>(), strs(obj(&c), "order"));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].type_id().as_str(), "TestWritten");
    let (seq, tail) = h.tail().unwrap();
    assert_eq!((seq, Some(tail)), (1, entry));
    assert_eq!(h.head(), tail);
    assert_eq!(h.calls.load(Ordering::SeqCst), 1);
}

// ------------------------------------------------------------------ AC-2

/// AC-2 (forced): a probe refusing at each stage in turn gives that error, no later stage
/// runs, and the journal is unchanged.
#[test]
fn ac2_forced_failure_at_each_stage() {
    let c = cases();
    for f in arr(obj(&c), "forced") {
        let f = obj(f);
        let stage = stage_of(st(f, "stage"));
        let h = harness("ac2f");
        // One committed entry first, so "unchanged" compares a real head.
        done(h.run("gui", &write("a", 1)).unwrap());
        let before = (h.tail(), h.head());
        h.probe.clear();
        *h.probe.fail_at.lock().unwrap() = Some(stage);
        let e = h.run("gui", &write("b", 1)).unwrap_err();
        assert_eq!(e, probe_error(stage), "{stage}");
        assert_eq!(h.probe.names(), strs(f, "ran"), "{stage}");
        assert_eq!((h.tail(), h.head()), before, "{stage}: the journal changed");
    }
}

/// AC-2 (real): one real failure per stage, with the hand-labelled code and reason; later
/// stages do not run and the journal is unchanged.
#[test]
fn ac2_real_failure_at_each_stage() {
    let c = cases();
    for case in arr(obj(&c), "real") {
        let case = obj(case);
        let stage = st(case, "stage");
        let mut h = harness("ac2r");
        done(h.run("gui", &write("a", 1)).unwrap());
        let before = (h.tail(), h.head());
        let mut inv = Invocation::new(cid(st(case, "command")), case.get("params").unwrap().clone());
        if case.contains_key("expected_head") {
            inv.expected_head = Some(Digest([9; 32]));
        }
        if case.contains_key("hook_refuses") {
            let hook = Counting::new(Watch::All);
            hook.refuse_precommit.store(true, Ordering::SeqCst);
            h.bus.register_hook(hook.clone());
        }
        h.probe.clear();
        let calls = h.calls.load(Ordering::SeqCst);
        assert_err(h.run(st(case, "channel"), &inv), st(case, "code"), st(case, "reason"));
        assert_eq!(h.probe.names(), strs(case, "ran"), "{stage}");
        assert_eq!((h.tail(), h.head()), before, "{stage}: the journal changed");
        let ran_handler = strs(case, "ran").iter().any(|s| s == "handler");
        assert_eq!(h.calls.load(Ordering::SeqCst), calls + usize::from(ran_handler), "{stage}");
    }
}

/// AC-2: an append refused with a known outcome commits nothing, the hooks install nothing,
/// and the bus stays usable.
#[test]
fn ac2_failed_append_commits_nothing() {
    let mut h = harness("ac2a");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    h.tj.fail_append.store(APPEND_REFUSED, Ordering::SeqCst);
    assert_err(h.run("gui", &write("a", 1)), "conflict", "head_moved");
    assert_eq!(h.tail(), None);
    assert_eq!(hook.precommits.lock().unwrap().len(), 1);
    assert!(hook.folds.lock().unwrap().is_empty());
    assert!(!h.bus.is_poisoned());
    h.tj.fail_append.store(APPEND_OK, Ordering::SeqCst);
    done(h.run("gui", &write("a", 1)).unwrap());
    assert_eq!(h.tail().unwrap().0, 1);
}

/// An append that fails with `internal/journal_unavailable` has an unknown outcome (the entry
/// may have landed unfolded): the bus is poisoned and refuses every later commit.
#[test]
fn an_unknown_append_outcome_poisons_the_bus() {
    let mut h = harness("unknown");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    h.tj.fail_append.store(APPEND_UNKNOWN, Ordering::SeqCst);
    assert_err(h.run("gui", &write("a", 1)), "internal", "journal_unavailable");
    assert!(h.bus.is_poisoned());
    assert!(hook.folds.lock().unwrap().is_empty());
    h.tj.fail_append.store(APPEND_OK, Ordering::SeqCst);
    assert_err(h.run("gui", &write("a", 1)), "internal", "invariant_violated");
    assert_eq!(h.tail(), None);
}

// ------------------------------------------------------------------ session header, replay record

/// The session of an opening that found the journal empty.
struct FromEmpty;

impl SessionStart for FromEmpty {
    fn pending(&self, tail: Digest) -> Result<Option<fid_journal::EntryDraft>, BusError> {
        let time = EntryTime { utc: String::new(), mono_ns: 0, sync: String::new() };
        let info =
            fid_journal::SessionInfo { session_id: "s-1".into(), app_version: "1.2.3".into(), profile_digest: None };
        let ai = AiAssistance::None;
        let principal =
            PrincipalDraft { kind: PrincipalKind::System, identity: CValue::Str("fid".into()), on_behalf_of: None };
        let draft = fid_journal::session_start(STREAM, MAIN, time, principal, ai, manifests(), info);
        Ok((tail == fid_journal::GENESIS_PREV).then_some(draft))
    }
}

/// D-077: the header of the session goes directly before its first entry and the hooks see both.
/// If the journal refuses the append, neither is there and the hooks hold neither.
#[test]
fn the_session_header_goes_before_the_first_entry_once() {
    let mut h = harness("session");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    h.bus.set_session_start(Arc::new(FromEmpty));
    let kinds = |seen: &[Seen]| seen.iter().map(|s| s.header.kind().as_str()).collect::<Vec<_>>();

    // Refused before anything is appended: a handler error, a hook, a dry run.
    let mut dry = write("a", 1);
    dry.dry_run = true;
    h.run("gui", &dry).unwrap();
    hook.refuse_precommit.store(true, Ordering::SeqCst);
    assert_err(h.run("gui", &write("a", 1)), "conflict", "head_moved");
    hook.refuse_precommit.store(false, Ordering::SeqCst);
    h.tj.fail_append.store(APPEND_REFUSED, Ordering::SeqCst);
    assert_err(h.run("gui", &write("a", 1)), "conflict", "head_moved");
    assert_eq!(h.tail(), None);
    assert!(hook.folds.lock().unwrap().is_empty());

    assert!(!h.bus.is_poisoned());
    h.tj.fail_append.store(APPEND_OK, Ordering::SeqCst);
    done(h.run("gui", &write("a", 1)).unwrap());
    done(h.run("gui", &write("b", 1)).unwrap());
    let folds = hook.folds.lock().unwrap();
    assert_eq!(kinds(&folds), ["session_header", "command", "command"]);
    let chain: Vec<_> = folds.iter().map(|s| (s.header.seq, s.header.prev, s.header.hash)).collect();
    assert_eq!(chain[1].1, chain[0].2);
    assert_eq!(folds[0].header.principal.kind, PrincipalKind::System);
    assert_eq!(folds[1].header.principal.kind, PrincipalKind::Human);
    assert_ne!(folds[0].header.principal.commit, folds[1].header.principal.commit, "salts of its own");
}

/// D-077: a header whose append has an unknown outcome poisons the bus, as any entry does.
#[test]
fn an_unknown_outcome_of_the_session_header_poisons_the_bus() {
    let mut h = harness("session-unknown");
    h.bus.set_session_start(Arc::new(FromEmpty));
    h.tj.fail_append.store(APPEND_UNKNOWN, Ordering::SeqCst);
    assert_err(h.run("gui", &write("a", 1)), "internal", "journal_unavailable");
    assert!(h.bus.is_poisoned());
}

/// D-076: a bus with a replay context records every entry it commits, also a filing with the ID
/// it drew; one without it claims nothing.
#[test]
fn entries_have_a_replay_record_only_with_a_replay_context() {
    let record = |h: &Harness| {
        let mut last = None;
        h.journal
            .for_each_verified_entry::<()>(|e| {
                last = Some((e.header().schema_version(), e.payload().values.get(&Field::Replay).cloned()));
                Ok(())
            })
            .unwrap()
            .unwrap();
        let (version, value) = last.unwrap();
        (version, value.map(|v| ReplayRecord::from_value(&v).unwrap()))
    };
    let file = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":2}"#)));

    let h = harness("record-none");
    // The request goes to a branch of the agent, which is empty like `main`.
    h.run("mcp", &file).unwrap();
    assert_eq!(record(&h), (1, None));
    done(h.run("gui", &write("a", 1)).unwrap());
    assert_eq!(record(&h), (1, None));

    let mut h = harness("record");
    let context = BTreeMap::from([("namespace".to_string(), "n".to_string())]);
    h.bus.set_replay_context(context.clone());
    let CommandResult::Pending { request_id, .. } = h.run("mcp", &file).unwrap() else { panic!() };
    let (_, Some(filed)) = record(&h) else { panic!() };
    let id = ObservedInput::Inline { kind: "request_id".into(), value: CValue::Str(request_id.to_string()) };
    assert!(filed.is_complete());
    assert_eq!((filed.observations, filed.context["channel"].as_str()), (vec![id], "mcp"));
    done(h.run("gui", &write("a", 1)).unwrap());
    // It also says on which channel the call came.
    let mut context = context;
    context.insert("channel".to_string(), "gui".to_string());
    let empty = ReplayRecord { context: context.clone(), ..Default::default() };
    assert_eq!(record(&h), (3, Some(empty)));

    // A record that does not fit or is not valid never stops the command: it becomes a gap.
    for (target, gap) in
        [("large record", "record.limit"), ("bad record", "record.limit"), ("many decisions", "results.limit")]
    {
        done(h.run("gui", &write(target, 1)).unwrap());
        let (_, Some(kept)) = record(&h) else { panic!() };
        assert_eq!((kept.gaps, &kept.context), ([gap.to_string()].into(), &context), "{target}");
        assert_eq!(kept.decisions.len(), if gap == "results.limit" { 65_536 } else { 0 });
    }
}

// ------------------------------------------------------------------ AC-3

/// AC-3: a request that an MCP caller files appends exactly one pending-request entry and never
/// calls the handler.
#[test]
fn ac3_a_filing_appends_one_request() {
    let mut h = harness("ac3");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    let c = cases();
    let r = obj(obj(&c).get("request").unwrap());
    let inv = Invocation::new(cid(st(r, "command")), r.get("params").unwrap().clone());
    let out = h.run(st(r, "channel"), &asked(&inv)).unwrap();
    let CommandResult::Pending { entry, .. } = out else { panic!("not pending: {out:?}") };
    assert_eq!(h.probe.names(), strs(r, "ran"));
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    let (seq, tail) = h.tail().unwrap();
    assert_eq!((seq, tail), (1, entry));
    let folds = hook.folds.lock().unwrap();
    assert_eq!(folds.len(), 1);
    let HeaderBody::Command(cmd) = &folds[0].header.body else { panic!("not a command entry") };
    assert_eq!((cmd.id.as_str(), cmd.major, cmd.class), ("request.file_request", 1, SideEffect::W1));
    let commitment = fid_types::Digest::parse(st(r, "params_commitment")).unwrap();
    assert!(cmd.inputs.contains(&TaggedDigest { tag: "param".into(), digest: Digest(commitment.to_bytes()) }));
    assert_eq!(folds[0].events.len(), 1);
    assert_eq!(folds[0].events[0].type_id().as_str(), REQUEST_FILED);
    assert_eq!(folds[0].header.principal.kind, PrincipalKind::Agent);
    assert_eq!(folds[0].header.ai_assistance, AiAssistance::Executed);
}

/// Only for a command that the program names, a dry run of the handler decides whether the parameters of a request rule
/// it out. Then it is refused with the reason of the handler, and nothing is written.
#[test]
fn a_request_that_cannot_work_is_not_filed() {
    let request = |target: &str| {
        asked(&Invocation::new(cid("test.request@1"), json(&format!(r#"{{"target":"{target}","count":1}}"#))))
    };
    let named = |name: &str| {
        let mut h = harness(name);
        h.bus.check_before_filing(cid("test.request@1")).unwrap();
        h
    };
    // Not named: filed without a look, as before.
    let h = harness("cannot");
    let filed = h.run("mcp", &request("gone")).unwrap();
    assert!(matches!(filed, CommandResult::Pending { .. }), "{filed:?}");
    assert_eq!((h.calls.load(Ordering::SeqCst), h.tail().unwrap().0), (0, 1));

    let mut h = named("cannot-named");
    let mut dry = request("gone");
    dry.dry_run = true;
    for refused in [request("gone"), dry, request("on-main")] {
        assert_err(h.run("mcp", &refused), "not_found", "unknown_entity");
    }
    assert_err(h.run("mcp", &request("cancelled")), "cancelled", "requested");
    assert_eq!(h.tail(), None);
    // What only the state of the working branch has can be asked for; what neither has cannot.
    h.bus.set_decision_state(Arc::new(OnMain));
    assert_err(h.run("mcp", &request("gone")), "not_found", "unknown_entity");
    assert_eq!(h.tail(), None);
    let filed = h.run("mcp", &request("on-main")).unwrap();
    assert!(matches!(filed, CommandResult::Pending { .. }), "{filed:?}");
    assert_eq!(h.tail().unwrap().0, 1);

    // One that can work; one that waits for something a person can do; one that only a person may make; and one whose
    // handler complains unless the bus only looks.
    for (i, target) in ["a", "refuse", "forbidden", "dry-run"].into_iter().enumerate() {
        let h = named(&format!("cannot-{i}"));
        let filed = h.run("mcp", &request(target)).unwrap();
        assert!(matches!(filed, CommandResult::Pending { .. }), "{target}: {filed:?}");
        assert_eq!((h.calls.load(Ordering::SeqCst), h.tail().unwrap().0), (1, 1), "{target}");
    }
    // The same words outside of a request.
    assert_err(harness("not-dry").run("gui", &write("dry-run", 1)), "validation", "schema");
    let unknown = named("cannot-unknown").bus.check_before_filing(cid("test.nothing@1")).unwrap_err();
    assert_eq!((unknown.code().as_str(), unknown.reason()), ("internal", "invariant_violated"));
}

/// REQ-003 with CORE.BUS.POL.PROJ: a person approves the filed request; the commit carries the
/// `RequestApproved` event and the request book (an origin-bound commit hook) folds it; a
/// second approval is refused, so an approval cannot be replayed.
#[test]
fn approval_commits_once_through_the_request_hook() {
    let mut h = harness("approve");
    let book = Arc::new(BookHook { book: Mutex::new(RequestBook::new()) });
    h.bus.register_hook(book.clone());
    let params = json(r#"{"target":"a","count":2}"#);
    let filed = h.run("mcp", &asked(&Invocation::new(cid("test.request@1"), params.clone()))).unwrap();
    let CommandResult::Pending { request_id, entry } = filed else { panic!("{filed:?}") };
    assert_eq!(book.book.lock().unwrap().get(&request_id).unwrap().state(), RequestState::Pending);
    // The agent's request is on its own branch; main has not moved.
    assert_eq!(RecordJournal::branch_head(h.journal.as_ref(), "agent/claude").unwrap(), Some(entry));
    assert_eq!(h.head(), fid_journal::GENESIS_PREV);

    let mut inv = Invocation::new(cid("test.request@1"), params.clone());
    inv.approval_of = Some(request_id);
    let result = {
        let b = book.book.lock().unwrap().clone();
        h.run_on("gui", &b.view(h.head()), &inv)
    };
    let (events, _) = done(result.unwrap());
    let types: Vec<&str> = events.iter().map(|e| e.type_id().as_str()).collect();
    assert_eq!(types, ["TestWritten", REQUEST_APPROVED]);
    assert_eq!(book.book.lock().unwrap().get(&request_id).unwrap().state(), RequestState::Approved);
    assert_eq!(h.tail().unwrap().0, 2);

    let again = {
        let b = book.book.lock().unwrap().clone();
        h.run_on("gui", &b.view(h.head()), &inv)
    };
    assert_err(again, "policy", "bad_approval");
    assert_eq!(h.tail().unwrap().0, 2);
}

/// A request is over the parameters as they were typed: an approval with the same length in the same unit is one,
/// and the same length written in another way is not what was asked for.
#[test]
fn an_approval_names_the_length_as_it_was_typed() {
    let mut h = harness("approve-units");
    let book = Arc::new(BookHook { book: Mutex::new(RequestBook::new()) });
    h.bus.register_hook(book.clone());
    let with = |length: &str| {
        let params = json(&format!(r#"{{"target":"a","count":2,"length":{length}}}"#));
        Invocation::new(cid("test.request@1"), params)
    };
    let typed = r#"{"unit":"mm","value":"25.4"}"#;
    let CommandResult::Pending { request_id, .. } = h.run("mcp", &asked(&with(typed))).unwrap() else { panic!() };
    let approve = |length: &str| {
        let mut inv = with(length);
        inv.approval_of = Some(request_id);
        let b = book.book.lock().unwrap().clone();
        h.run_on("gui", &b.view(h.head()), &inv)
    };
    assert_err(approve("0.0254"), "policy", "bad_approval");
    done(approve(typed).unwrap());
    assert_eq!(book.book.lock().unwrap().get(&request_id).unwrap().state(), RequestState::Approved);
}

// ------------------------------------------------------------------ AC-6

/// AC-6: an R0 call writes nothing without a recording session; with one, exactly one
/// Activity Log record and still nothing in the Record Journal.
#[test]
fn ac6_reads_go_to_the_activity_log_only() {
    let h = harness("ac6");
    let read = Invocation::new(cid("test.noop_read@1"), json("{}"));
    let out = h.run("gui", &read).unwrap();
    let CommandResult::Done { entry, activity, .. } = out else { panic!("{out:?}") };
    assert_eq!(entry, None);
    let activity = activity.unwrap();
    assert_eq!((activity.stream, activity.written), (None, None));
    assert!(!h.alog.exists(), "the Activity Log was touched without recording");
    assert_eq!(h.tail(), None);
    assert_eq!(
        h.probe.names(),
        ["resolve", "validate", "authorise", "precondition", "handler", "effects"],
        "a read skips route and commit"
    );

    h.recording.set_recording(true, Some("rec-1"));
    let out = h.run("gui", &read).unwrap();
    let CommandResult::Done { entry, activity, .. } = out else { panic!("{out:?}") };
    assert_eq!(entry, None);
    let activity = activity.unwrap();
    assert_eq!(activity.stream, Some(fid_journal::stream::StreamId::Activity));
    assert!(activity.written.is_some());
    let text = std::fs::read_to_string(h.alog.join(CURRENT_FILE)).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert_eq!(h.tail(), None, "a read reached the Record Journal");
}

/// REQ-006: an R1 read by an MCP agent is not refused by the open-branch router and writes
/// nothing to the Record Journal.
#[test]
fn r1_reads_never_reach_the_record_journal() {
    let h = harness("r1");
    h.recording.set_recording(true, None);
    let out = h.run("mcp", &Invocation::new(cid("test.read_r1@1"), json(r#"{"target":"a","count":1}"#))).unwrap();
    let CommandResult::Done { entry: None, activity: Some(a), .. } = out else { panic!("{out:?}") };
    assert!(a.written.is_some());
    assert_eq!(h.tail(), None);
}

// ------------------------------------------------------------------ AC-7

/// AC-7: `consumed_r1` digests land in the entry's input digests, tagged `r1_result`.
#[test]
fn ac7_consumed_r1_becomes_an_input() {
    let mut h = harness("ac7");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    let mut inv = write("a", 1);
    let r1 = Digest([0x5a; 32]);
    inv.consumed_r1 = vec![r1];
    done(h.run("gui", &inv).unwrap());
    let folds = hook.folds.lock().unwrap();
    let HeaderBody::Command(cmd) = &folds[0].header.body else { panic!() };
    assert!(cmd.inputs.contains(&TaggedDigest { tag: R1_RESULT_TAG.into(), digest: r1 }), "{:?}", cmd.inputs);
}

// ------------------------------------------------------------------ AC-12

/// Answers every question with the same outputs, and keeps what it was asked.
struct Fixed {
    answer: Mutex<Result<Vec<OutputDigest>, BusError>>,
    asked: Mutex<Vec<(String, Vec<String>)>>,
}

impl OutputSource for Fixed {
    fn outputs(&self, branch: &str, events: &[Event]) -> Result<Vec<OutputDigest>, BusError> {
        let types = events.iter().map(|e| e.type_id().as_str().to_string()).collect();
        self.asked.lock().unwrap().push((branch.to_string(), types));
        self.answer.lock().unwrap().clone()
    }
}

/// AC-12: an entry records the outputs that the bus's source names, and a list that cannot be
/// right commits nothing. A read and a dry run ask for none.
#[test]
fn ac12_the_entry_records_what_the_source_names() {
    let mut h = harness("ac12");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    let of = |entity: &str, byte: u8| OutputDigest { entity: Some(entity.into()), digest: Digest([byte; 32]) };
    let good = vec![of("a", 1), of("b", 2), OutputDigest::deleted("c")];
    let source = Arc::new(Fixed { answer: Mutex::new(Ok(good.clone())), asked: Mutex::new(Vec::new()) });
    h.bus.set_output_source(source.clone());

    let mut dry = write("a", 2);
    dry.dry_run = true;
    h.run("gui", &dry).unwrap();
    assert!(source.asked.lock().unwrap().is_empty());
    let (events, _) = done(h.run("gui", &write("a", 2)).unwrap());
    let types: Vec<String> = events.iter().map(|e| e.type_id().as_str().to_string()).collect();
    assert_eq!(*source.asked.lock().unwrap(), [(MAIN.to_string(), types)]);
    {
        let folds = hook.folds.lock().unwrap();
        let HeaderBody::Command(cmd) = &folds[0].header.body else { panic!() };
        assert_eq!(cmd.outputs, good);
    }

    let before = h.tail();
    let nameless = OutputDigest { entity: None, digest: Digest([3; 32]) };
    for wrong in [vec![of("b", 2), of("a", 1)], vec![of("a", 1), of("a", 2)], vec![nameless]] {
        *source.answer.lock().unwrap() = Ok(wrong);
        assert_err(h.run("gui", &write("a", 1)), "internal", "invariant_violated");
    }
    *source.answer.lock().unwrap() = Err(BusError::Precondition(PreconditionReason::False, Detail::new("no")));
    assert_err(h.run("gui", &write("a", 1)), "precondition", "false");
    assert_eq!(h.tail(), before);
    assert!(!h.bus.is_poisoned());
}

/// AC-13: a hook that watches `HeadMoved` gets the event of a `head_move` entry when the hooks are
/// rebuilt, and no other entry. What the stage makes of such an event is tested in its module,
/// and the commands that return one in `fid-compose`.
#[test]
fn ac13_a_moved_head_reaches_the_rebuilt_hooks() {
    let mut h = harness("ac13");
    h.run("gui", &write("a", 1)).unwrap();
    let to = h.head();
    h.run("gui", &write("a", 2)).unwrap();
    let from = h.head();
    let draft = EntryDraft {
        stream: STREAM.into(),
        branch: MAIN.into(),
        logical_parent: Some(to),
        time: h.env.now(),
        principal: PrincipalDraft {
            kind: fid_journal::PrincipalKind::Human,
            identity: CValue::Str("alice".into()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: manifests(),
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::HeadMove(fid_journal::HeadMove { from, to }),
    };
    let hash = h.journal.append(AppendRequest::new(draft)).unwrap();
    let hook = Counting::new(Watch::Effects(BTreeSet::from(["HeadMoved".to_string()])));
    h.bus.register_hook(hook.clone());
    assert_eq!(h.bus.rebuild_hooks().unwrap(), 3);
    let folds = hook.folds.lock().unwrap();
    assert_eq!(folds.len(), 1);
    assert_eq!((folds[0].header.hash, &folds[0].origin), (hash, &None));
    let [event] = folds[0].events.as_slice() else { panic!("{:?}", folds[0].events) };
    let body = json(&format!(r#"{{"branch":"main","from":"{from}","to":"{to}"}}"#));
    assert_eq!((event.type_id().as_str(), event.body()), ("HeadMoved", &body));
}

// ------------------------------------------------------------------ AC-8

/// AC-8: a dry run returns the events of a real run and leaves the journal unchanged.
#[test]
fn ac8_dry_run_returns_the_events_and_commits_nothing() {
    let h = harness("ac8");
    let mut inv = write("a", 3);
    inv.dry_run = true;
    let out = h.run("gui", &inv).unwrap();
    let CommandResult::DryRun { events: dry, .. } = out else { panic!("{out:?}") };
    assert_eq!(h.tail(), None);
    assert_eq!(h.probe.names(), ["resolve", "validate", "authorise", "precondition", "route", "handler", "effects"]);
    let (real, _) = done(h.run("gui", &write("a", 3)).unwrap());
    assert_eq!(dry, real);
    assert_eq!(h.tail().unwrap().0, 1);

    // A dry run of a call that would file a request files nothing. The agent's request goes
    // to its own agent branch, which is still empty.
    let agent_view = View { head: fid_journal::GENESIS_PREV };
    let mut req = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#)));
    req.dry_run = true;
    let out = h.run_on("mcp", &agent_view, &req).unwrap();
    assert_eq!(out, CommandResult::WouldFile { command: cid("test.request@1") });
    assert_eq!(h.tail().unwrap().0, 1);
}

/// REQ-008: a dry-run filing runs the route guards, so it reports the same refusal a real
/// filing would: a wrong `expected_head`, a stale view, an invalid idempotency key, or an
/// idempotency key reused with different arguments.
#[test]
fn a_dry_run_filing_reports_the_route_conflicts_of_a_real_one() {
    let h = harness("dryfile");
    let agent_view = View { head: fid_journal::GENESIS_PREV };
    let stale_view = View { head: Digest([3; 32]) };
    let base = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#)));
    let mut wrong_head = base.clone();
    wrong_head.expected_head = Some(Digest([9; 32]));
    let mut bad_key = base.clone();
    bad_key.idempotency_key = Some(String::new());
    let cases: [(&Invocation, &View, &str, &str); 3] = [
        (&wrong_head, &agent_view, "conflict", "expected_head_mismatch"),
        (&base, &stale_view, "conflict", "head_moved"),
        (&bad_key, &agent_view, "validation", "schema"),
    ];
    for (inv, view, code, reason) in cases {
        let mut dry = inv.clone();
        dry.dry_run = true;
        assert_err(h.run_on("mcp", view, &dry), code, reason);
        assert_err(h.run_on("mcp", view, inv), code, reason);
    }
    assert_eq!(h.tail(), None);

    // Commit one keyed filing, then verify a conflicting-args reuse fails identically on dry run and real run.
    let mut first = base.clone();
    first.idempotency_key = Some("k1".into());
    let filed = h.run_on("mcp", &agent_view, &first).unwrap();
    let CommandResult::Pending { request_id: id1, entry: e1 } = filed else { panic!("expected Pending") };
    // Exact replay returns the original request_id and entry hash.
    assert_eq!(h.run_on("mcp", &agent_view, &first).unwrap(), CommandResult::Pending { request_id: id1, entry: e1 });
    assert_eq!(h.tail().unwrap().0, 1);

    let mut conflict = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"b","count":2}"#)));
    conflict.idempotency_key = Some("k1".into());
    let mut conflict_dry = conflict.clone();
    conflict_dry.dry_run = true;
    let after_view = View { head: e1 };
    assert_err(h.run_on("mcp", &after_view, &conflict_dry), "idempotency_mismatch", "args_digest_differs");
    assert_err(h.run_on("mcp", &after_view, &conflict), "idempotency_mismatch", "args_digest_differs");

    // Reusing the filing's idempotency key with a whitespace-only key is validation/schema on both dry_run and real.
    let mut blank_key = base.clone();
    blank_key.idempotency_key = Some("   ".into());
    let mut blank_dry = blank_key.clone();
    blank_dry.dry_run = true;
    assert_err(h.run_on("mcp", &after_view, &blank_dry), "validation", "schema");
    assert_err(h.run_on("mcp", &after_view, &blank_key), "validation", "schema");
    assert_eq!(h.tail().unwrap().0, 1);
}

/// A read carrying an envelope field only a commit can honour is refused, not ignored.
#[test]
fn a_read_refuses_commit_only_envelope_fields() {
    let h = harness("readenv");
    let read = Invocation::new(cid("test.noop_read@1"), json("{}"));
    let mut with_head = read.clone();
    with_head.expected_head = Some(h.head());
    let mut keyed = read.clone();
    keyed.idempotency_key = Some("k1".into());
    let mut consumed = read.clone();
    consumed.consumed_r1 = vec![Digest([0x5a; 32])];
    for inv in [&with_head, &keyed, &consumed] {
        h.probe.clear();
        assert_err(h.run("gui", inv), "validation", "schema");
        assert_eq!(h.probe.names(), ["resolve", "validate"]);
    }
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    done(h.run("gui", &read).unwrap());
}

// ------------------------------------------------------------------ AC-9

/// AC-9: a script principal gets `policy/system_only`; the system principal gets the events a
/// real run would commit, and nothing is committed.
#[test]
fn ac9_run_handlers_as_system_is_system_only() {
    let h = harness("ac9");
    let calls = [SystemCall { command: cid("test.write@1"), params: json(r#"{"target":"a","count":1}"#) }];
    let view = View { head: h.head() };
    assert_err(h.bus.run_handlers_as_system(&h.sessions, &h.cli, &calls, &view, &NoRoots), "policy", "system_only");
    assert_err(h.bus.run_handlers_as_system(&h.sessions, &h.mcp, &calls, &view, &NoRoots), "policy", "system_only");
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    let out = h.bus.run_handlers_as_system(&h.sessions, &h.internal, &calls, &view, &NoRoots).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(h.tail(), None);
    let (real, _) = done(h.run("gui", &write("a", 1)).unwrap());
    assert_eq!(out[0].events(), real.as_slice());
    // A failing precondition in the list is returned.
    let bad = [SystemCall { command: cid("test.write@1"), params: json(r#"{"target":"a","count":0}"#) }];
    assert_err(h.bus.run_handlers_as_system(&h.sessions, &h.internal, &bad, &view, &NoRoots), "precondition", "false");
}

// ------------------------------------------------------------------ AC-10

/// AC-10 (bench_r0_overhead): the median time of 10,000 no-op R0 calls through the whole
/// pipeline is below 1 ms. CI runners are not the reference hardware, so this is a smoke
/// bound, not the measurement the spec asks for [unverified until measured].
#[test]
fn bench_r0_overhead() {
    let h = harness("bench");
    let read = Invocation::new(cid("test.noop_read@1"), json("{}"));
    let view = View { head: h.head() };
    let mut times = Vec::with_capacity(10_000);
    for _ in 0..10_000 {
        let t = Instant::now();
        h.run_on("gui", &view, &read).unwrap();
        times.push(t.elapsed());
    }
    times.sort();
    let median = times[times.len() / 2];
    println!("bench_r0_overhead: median {median:?} over 10,000 calls");
    assert!(median.as_micros() < 1000, "median {median:?}");
}

// ------------------------------------------------------------------ the compare-and-swap

/// Appends a W2 entry to `main` behind the bus's back (a concurrent committer).
struct Intruder {
    journal: Arc<Journal>,
    branch: String,
    fired: AtomicBool,
}

impl StageProbe for Intruder {
    fn enter(&self, stage: Stage) -> Result<(), BusError> {
        if stage == Stage::Commit && !self.fired.swap(true, Ordering::SeqCst) {
            let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let draft = EntryDraft {
                stream: STREAM.into(),
                branch: self.branch.clone(),
                logical_parent: None,
                time: EntryTime { utc: format_utc(since), mono_ns: 1, sync: "ntp".into() },
                principal: PrincipalDraft {
                    kind: PrincipalKind::Human,
                    identity: CValue::Str("carol".into()),
                    on_behalf_of: None,
                },
                ai_assistance: AiAssistance::None,
                manifests: manifests(),
                reason: None,
                human_assertion: None,
                agent_coedited: false,
                promoted: None,
                body: DraftBody::Command(CommandDraft {
                    id: "test.write".into(),
                    major: 1,
                    class: SideEffect::W2,
                    determinism: Determinism::D0,
                    seed: 0,
                    args: json(r#"{"target":"x","count":1}"#),
                    events: Vec::new(),
                    inputs: Vec::new(),
                    consumed_r1: Vec::new(),
                    outputs: Vec::new(),
                    algorithms: Vec::new(),
                    event_sources: Vec::new(),
                    replay: None,
                }),
            };
            self.journal.append(AppendRequest::new(draft)).unwrap();
        }
        Ok(())
    }
}

/// REQ-002, FOLD-008 (d): a commit on the same branch that lands between the route stage and
/// the commit makes the commit `conflict/head_moved`; nothing of the call is appended and no
/// hook folds it.
#[test]
fn a_concurrent_commit_on_the_branch_is_a_conflict() {
    let mut h = harness("cas");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    h.bus.set_probe(Arc::new(Intruder {
        journal: Arc::clone(&h.journal),
        branch: MAIN.into(),
        fired: AtomicBool::new(false),
    }));
    assert_err(h.run("gui", &write("a", 1)), "conflict", "head_moved");
    assert_eq!(h.tail().unwrap().0, 1, "only the intruder's entry");
    assert!(hook.precommits.lock().unwrap().is_empty());
    assert!(hook.folds.lock().unwrap().is_empty());
    // The retry against the new head commits.
    done(h.run("gui", &write("a", 1)).unwrap());
    assert_eq!(h.tail().unwrap().0, 2);
}

/// A commit on another branch moves the tail but not this branch's head: no conflict, and the
/// entry is appended on the new tail.
#[test]
fn a_commit_on_another_branch_is_not_a_conflict() {
    let mut h = harness("cas2");
    h.bus.set_probe(Arc::new(Intruder {
        journal: Arc::clone(&h.journal),
        branch: "side".into(),
        fired: AtomicBool::new(false),
    }));
    let (_, entry) = done(h.run("gui", &write("a", 1)).unwrap());
    let (seq, tail) = h.tail().unwrap();
    assert_eq!((seq, Some(tail)), (2, entry));
}

/// The route stage refuses a call whose view is not at the branch head.
#[test]
fn a_stale_view_is_refused_at_route() {
    let h = harness("stale");
    done(h.run("gui", &write("a", 1)).unwrap());
    let old = View { head: fid_journal::GENESIS_PREV };
    h.probe.clear();
    assert_err(h.run_on("gui", &old, &write("a", 1)), "conflict", "head_moved");
    assert_eq!(h.probe.names(), ["resolve", "validate", "authorise", "precondition", "route"]);
    assert_eq!(h.tail().unwrap().0, 1);
}

// ------------------------------------------------------------------ hooks

/// The hook sees the entry exactly as appended: same hash, the decided-against head, the
/// events; `Watch::Effects` filters entries; the logical parent is the previous head.
#[test]
fn hooks_see_the_entry_as_appended() {
    let mut h = harness("hooks");
    let all = Counting::new(Watch::All);
    let other = Counting::new(Watch::Effects(BTreeSet::from(["SomethingElse".to_string()])));
    h.bus.register_hook(all.clone());
    h.bus.register_hook(other.clone());
    let (events, first) = done(h.run("gui", &write("a", 1)).unwrap());
    let (_, second) = done(h.run("gui", &write("b", 2)).unwrap());
    let folds = all.folds.lock().unwrap();
    assert_eq!(folds.len(), 2);
    assert_eq!(Some(folds[0].header.hash), first);
    assert_eq!(Some(folds[1].header.hash), second);
    assert_eq!(folds[0].decided_at, fid_journal::GENESIS_PREV);
    assert_eq!(folds[0].header.logical_parent, None);
    assert_eq!(Some(folds[1].decided_at), first);
    assert_eq!(folds[1].header.logical_parent, first);
    assert_eq!(folds[0].events, events);
    let origin = folds[0].origin.clone().unwrap();
    assert_eq!(origin.command().as_str(), "test.write@1");
    assert_eq!(origin.principal().kind, PrincipalKind::Human);
    let HeaderBody::Command(cmd) = &folds[0].header.body else { panic!() };
    assert_eq!(cmd.seed, 42);
    assert_eq!(all.precommits.lock().unwrap().len(), 2);
    assert!(other.precommits.lock().unwrap().is_empty());
    assert!(other.folds.lock().unwrap().is_empty());
}

/// A fold that refuses after the append poisons the bus: the call is
/// `internal/invariant_violated` and every later commit is refused.
#[test]
fn a_fold_refusal_poisons_the_bus() {
    let mut h = harness("poison");
    let hook = Counting::new(Watch::All);
    hook.refuse_fold.store(true, Ordering::SeqCst);
    h.bus.register_hook(hook.clone());
    assert_err(h.run("gui", &write("a", 1)), "internal", "invariant_violated");
    assert!(h.bus.is_poisoned());
    assert_eq!(h.tail().unwrap().0, 1);
    hook.refuse_fold.store(false, Ordering::SeqCst);
    assert_err(h.run("gui", &write("a", 1)), "internal", "invariant_violated");
    assert_eq!(h.tail().unwrap().0, 1);
}

/// A panic inside a hook while the commit lock is held poisons the bus: the entry landed but
/// no hook state was installed, so every later commit is refused.
#[test]
fn a_panicking_hook_poisons_the_bus() {
    let mut h = harness("panic");
    h.bus.register_hook(Arc::new(Panicking));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.run("gui", &write("a", 1))));
    assert!(r.is_err(), "the hook's panic propagates");
    assert!(h.bus.is_poisoned());
    assert_eq!(h.tail().unwrap().0, 1, "the entry landed before the install");
    assert_err(h.run("gui", &write("a", 1)), "internal", "invariant_violated");
    assert_eq!(h.tail().unwrap().0, 1);
}

// ------------------------------------------------------------------ entry time

/// The entry time is taken after the commit lock is acquired: its monotonic stamp is later
/// than the counter when the commit stage read the tail under the lock (the old code took it
/// when the draft was built, before the commit stage, and fails this). Holds for a command
/// entry and for a filing.
#[test]
fn the_entry_time_is_taken_under_the_commit_lock() {
    let mut h = harness("time");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    done(h.run("gui", &write("a", 1)).unwrap());
    let first = hook.folds.lock().unwrap()[0].header.time.mono_ns;
    let at_tail = h.tj.mono_at_tail.load(Ordering::SeqCst);
    assert!(first > at_tail, "entry time {first} was taken before the tail read ({at_tail})");

    let filed = h.run_on(
        "mcp",
        &View { head: fid_journal::GENESIS_PREV },
        &asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#))),
    );
    assert!(matches!(filed.unwrap(), CommandResult::Pending { .. }));
    let second = hook.folds.lock().unwrap()[1].header.time.mono_ns;
    let at_tail = h.tj.mono_at_tail.load(Ordering::SeqCst);
    assert!(second > at_tail, "filing time {second} was taken before the tail read ({at_tail})");
}

/// A clock refusal has a known outcome: the host clock stepped back behind the chain tail,
/// the journal refuses the append (`precondition/false`, detail `clock: ...`), nothing is
/// appended, the bus is not poisoned, and the next commit with a sane clock succeeds.
#[test]
fn a_clock_step_back_refuses_one_commit_and_the_next_succeeds() {
    let mut h = harness("clock");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    done(h.run("gui", &write("a", 1)).unwrap());
    h.env.stepped_back.store(true, Ordering::SeqCst);
    let e = assert_err(h.run("gui", &write("b", 1)), "precondition", "false");
    assert!(e.detail().as_untrusted_str().starts_with("clock: time_regressed"), "{e}");
    assert!(!h.bus.is_poisoned());
    assert_eq!(h.tail().unwrap().0, 1);
    assert_eq!(hook.folds.lock().unwrap().len(), 1, "the refused entry was not installed");
    h.env.stepped_back.store(false, Ordering::SeqCst);
    done(h.run("gui", &write("b", 1)).unwrap());
    assert_eq!(h.tail().unwrap().0, 2);
}

/// A poisoned bus does not report what a commit would do: a commit-class dry run and a filing
/// (dry or real, before its request ID is drawn) are `internal/invariant_violated`; a read
/// still runs.
#[test]
fn a_poisoned_bus_refuses_dry_runs_and_filings() {
    let h = harness("poisondry");
    h.tj.fail_append.store(APPEND_UNKNOWN, Ordering::SeqCst);
    assert_err(h.run("gui", &write("a", 1)), "internal", "journal_unavailable");
    assert!(h.bus.is_poisoned());
    let mut dry = write("a", 1);
    dry.dry_run = true;
    assert_err(h.run("gui", &dry), "internal", "invariant_violated");
    let agent_view = View { head: fid_journal::GENESIS_PREV };
    let request = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#)));
    let mut dry_request = request.clone();
    dry_request.dry_run = true;
    let ids = h.env.mono.load(Ordering::SeqCst);
    assert_err(h.run_on("mcp", &agent_view, &dry_request), "internal", "invariant_violated");
    assert_err(h.run_on("mcp", &agent_view, &request), "internal", "invariant_violated");
    assert_eq!(h.env.mono.load(Ordering::SeqCst), ids, "a request ID was drawn on a poisoned bus");
    let read = Invocation::new(cid("test.noop_read@1"), json("{}"));
    done(h.run("gui", &read).unwrap());
}

// ------------------------------------------------------------------ reason

/// CORE.JRN.UNDO.SUPER's need: a registered reason parameter becomes the entry's reason
/// (committed in the header, opened in the payload).
#[test]
fn reason_parameter_is_recorded_as_the_entry_reason() {
    let mut h = harness("reason");
    let hook = Counting::new(Watch::All);
    h.bus.register_hook(hook.clone());
    h.bus.set_reason_param(&cid("test.release@1"), "reason").unwrap();
    let inv =
        Invocation::new(cid("test.release@1"), json(r#"{"target":"a","count":1,"reason":"wrong part revision"}"#));
    done(h.run("gui", &inv).unwrap());
    let folds = hook.folds.lock().unwrap();
    assert!(folds[0].header.reason_commit.is_some());
    assert_eq!(folds[0].payload.values.get(&Field::Reason), Some(&CValue::Str("wrong part revision".into())));
    // A command without a registered reason parameter has none.
    drop(folds);
    done(h.run("gui", &write("a", 1)).unwrap());
    assert!(hook.folds.lock().unwrap()[1].header.reason_commit.is_none());
}

// ------------------------------------------------------------------ fail-closed route checks

/// CORE.BUS.ROUTE Part 2 fail-closed invariants: an agent without an authenticated client name
/// is refused with `policy/agent_write_forbidden`, an invalid idempotency key is refused with
/// `validation/schema`, and reusing a committed idempotency key with different arguments is
/// refused with `idempotency_mismatch/args_digest_differs`.
#[test]
fn route_gaps_fail_closed() {
    let h = harness("gaps");
    // Agent without bound client_id fails closed.
    assert_err(h.run("mcp", &write("a", 1)), "policy", "agent_write_forbidden");
    // Empty and control-character idempotency keys fail closed.
    let mut bad = write("a", 1);
    bad.idempotency_key = Some(String::new());
    assert_err(h.run("gui", &bad), "validation", "schema");
    bad.idempotency_key = Some("bad\0key".into());
    assert_err(h.run("gui", &bad), "validation", "schema");
    assert_eq!(h.tail(), None);
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);

    // Valid idempotency key commits once, replays identically on retry, and rejects arg changes.
    let mut keyed = write("a", 1);
    keyed.idempotency_key = Some("k1".into());
    let first = h.run("gui", &keyed).unwrap();
    let replay = h.run("gui", &keyed).unwrap();
    assert_eq!(first, replay);
    assert_eq!(h.tail().unwrap().0, 1);
    assert_eq!(h.calls.load(Ordering::SeqCst), 1);

    let mut diff = write("b", 2);
    diff.idempotency_key = Some("k1".into());
    assert_err(h.run("gui", &diff), "idempotency_mismatch", "args_digest_differs");
    assert_eq!(h.tail().unwrap().0, 1);
    assert_eq!(h.calls.load(Ordering::SeqCst), 1);
}

/// The bus's own agent-branch check holds whatever the router says: a hostile router that
/// sends an agent's commit or request to `main` gets `policy/agent_write_forbidden` at the
/// route stage, the handler is not called and nothing is appended; a person's commit still
/// goes through. The shipped `SessionRouter` routes an agent's request to the open branch, and
/// the check refuses that too.
#[test]
fn an_agent_never_writes_outside_an_agent_branch_whatever_the_router() {
    let h = harness_with("hostile", Arc::new(Hostile(MAIN)));
    h.probe.clear();
    assert_err(h.run("mcp", &write("a", 1)), "policy", "agent_write_forbidden");
    assert_eq!(h.probe.names(), ["resolve", "validate", "authorise", "precondition", "route"]);
    let request = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#)));
    assert_err(h.run("mcp", &request), "policy", "agent_write_forbidden");
    let mut dry = request.clone();
    dry.dry_run = true;
    assert_err(h.run("mcp", &dry), "policy", "agent_write_forbidden");
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    assert_eq!(h.tail(), None);
    done(h.run("gui", &write("a", 1)).unwrap());
    assert_eq!(h.tail().unwrap().0, 1);

    let open = harness_with("open", Arc::new(router(MAIN)));
    assert_err(open.run("mcp", &request), "policy", "agent_write_forbidden");
    assert_eq!(open.tail(), None);

    // Names that only look like agent branches are not valid branch names at all.
    for name in ["agent/../main", "agent//main", "agent/Main"] {
        let h = harness_with("hostile2", Arc::new(Hostile(name)));
        assert_err(h.run("mcp", &write("a", 1)), "validation", "bad_branch_name");
        assert_err(
            h.run_on("mcp", &View { head: fid_journal::GENESIS_PREV }, &request),
            "validation",
            "bad_branch_name",
        );
        assert_eq!(h.tail(), None, "{name}");
    }
}

// ------------------------------------------------------------------ M13c: AC-11 prepared files

fn synthetic_def(
    id: &str,
    class: &str,
    fs_effect: &str,
    network: &str,
    effects: &[&str],
    params_schema: CValue,
    result_schema: CValue,
) -> CommandDef {
    let effs: Vec<CValue> = effects.iter().map(|s| CValue::Str((*s).to_string())).collect();
    let proj = match class {
        "W3" | "X1" => "request_only",
        "M1" | "S1" | "A0" => "never",
        _ => "exposed",
    };
    let undo = if class == "W2" { "head_move" } else { "not_undoable" };
    CommandDef::from_value(CValue::Obj(BTreeMap::from([
        ("id".into(), CValue::Str(id.into())),
        ("major".into(), CValue::Num(1.0)),
        ("title".into(), CValue::Str(format!("Test {id}"))),
        ("description".into(), CValue::Str("M13c test command.".into())),
        ("params_schema".into(), params_schema),
        ("result_schema".into(), result_schema),
        ("side_effect".into(), CValue::Str(class.into())),
        ("mcp_projection".into(), CValue::Str(proj.into())),
        ("determinism".into(), CValue::Str("D0".into())),
        ("idempotency".into(), CValue::Str("none".into())),
        ("fs_effect".into(), CValue::Str(fs_effect.into())),
        ("undo".into(), CValue::Str(undo.into())),
        ("preconditions".into(), CValue::Arr(Vec::new())),
        ("effects".into(), CValue::Arr(effs)),
        ("algorithms".into(), CValue::Arr(Vec::new())),
        ("exposure".into(), json(r#"["cli","gui","mcp"]"#)),
        ("lifecycle".into(), json(r#"{"state":"active","since":"2026-11-21"}"#)),
        ("human_only".into(), CValue::Bool(false)),
        ("network".into(), CValue::Str(network.into())),
        ("web".into(), CValue::Str("available".into())),
        ("cli_bare".into(), CValue::Bool(false)),
    ])))
    .unwrap()
}

fn dir_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    names.sort();
    names
}

struct ExportPreparedHandler {
    root: PathBuf,
    ignore_dry_run: bool,
    emits: Option<&'static str>,
    payload: Vec<u8>,
}

impl Handler for ExportPreparedHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        unreachable!("run_extended overrides run")
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        _ctx: &HandlerCtx,
        caps: &fid_bus::ExecCaps<'_, '_>,
    ) -> Result<fid_bus::HandlerOutcome, HandlerError> {
        let fname = match params.value() {
            CValue::Obj(o) => match o.get("file") {
                Some(CValue::Str(s)) => s.clone(),
                _ => "out.txt".to_string(),
            },
            _ => "out.txt".to_string(),
        };
        let mut prepared: Vec<Box<dyn fid_bus::PreparedFile>> = Vec::new();
        if !caps.dry_run() || self.ignore_dry_run {
            let staged =
                fid_bus::StagedTempFile::prepare(&self.root, &fname, &self.payload).map_err(HandlerError::Refused)?;
            prepared.push(Box::new(staged));
        }
        let events = match self.emits {
            Some(ev) => vec![event(ev, json(&format!(r#"{{"file":"{fname}"}}"#)))],
            None => Vec::new(),
        };
        Ok(fid_bus::HandlerOutcome { events, result: Some(json(r#"{"ok":true}"#)), prepared })
    }
}

/// Commit hook verifying that `target_path` does NOT exist before commit finishes (`precommit` and `install`).
struct TargetAbsentDuringCommitHook {
    target: PathBuf,
    checked_precommit: AtomicBool,
    checked_install: AtomicBool,
}

struct TargetAbsentStage<'a>(&'a TargetAbsentDuringCommitHook);

impl CommitHook for TargetAbsentDuringCommitHook {
    fn name(&self) -> &str {
        "target_absent_during_commit"
    }
    fn watch(&self) -> Watch {
        Watch::All
    }
    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(TargetAbsentStage(self)))
    }
}

impl StagedFold for TargetAbsentStage<'_> {
    fn precommit(&mut self, _r: &CommitRecord<'_>, _events: &[Event]) -> Result<(), BusError> {
        assert!(!self.0.target.exists(), "prepared target must NOT exist during precommit");
        self.0.checked_precommit.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn install(self: Box<Self>) -> Result<(), BusError> {
        assert!(!self.0.target.exists(), "prepared target must NOT exist before install finishes");
        self.0.checked_install.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// AC-11 (`REQ-011`): prepared-file protocol stages temp file, places atomically strictly AFTER
/// journal commit returns `Ok(hash)`, discards on every failure/refusal, leaves directory empty
/// on `dry_run`, refuses overwrites, and rejects illicit prepared files from non-`write_root`
/// or `dry_run` or read handlers.
#[test]
fn ac11_prepared_file_protocol_places_after_commit_and_discards_on_failure_and_dry_run() {
    let dir = TempDir::new("ac11");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let (loc, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let env = Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) });
    let tj = Arc::new(TestJournal {
        inner: Arc::clone(&journal),
        fail_append: AtomicU8::new(APPEND_OK),
        env: Arc::clone(&env),
        mono_at_tail: AtomicU64::new(0),
    });
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let p_schema = json(r#"{"type":"object","properties":{"file":{"type":"string"}},"required":["file"]}"#);
    let r_schema = json(r#"{"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"]}"#);
    let write_root_def =
        synthetic_def("test.export", "W2", "write_root", "none", &["Exported"], p_schema.clone(), r_schema.clone());
    let rogue_none_def =
        synthetic_def("test.rogue_none", "W2", "none", "none", &["Exported"], p_schema.clone(), r_schema.clone());
    let rogue_read_def =
        synthetic_def("test.rogue_read", "R0", "write_root", "none", &[], p_schema.clone(), r_schema.clone());
    let rogue_dry_def = synthetic_def("test.rogue_dry", "W2", "write_root", "none", &["Exported"], p_schema, r_schema);
    let table = Arc::new(
        CommandTable::build(
            MANIFEST,
            vec![write_root_def.clone(), rogue_none_def.clone(), rogue_read_def.clone(), rogue_dry_def.clone()],
            Catalogue::geo_frame().unwrap(),
            &ContextTypes::new(),
        )
        .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            write_root_def,
            Box::new(ExportPreparedHandler {
                root: export_dir.clone(),
                ignore_dry_run: false,
                emits: Some("Exported"),
                payload: b"hello-export".to_vec(),
            }),
        )
        .unwrap();
    handlers
        .register(
            rogue_none_def,
            Box::new(ExportPreparedHandler {
                root: export_dir.clone(),
                ignore_dry_run: false,
                emits: Some("Exported"),
                payload: b"rogue".to_vec(),
            }),
        )
        .unwrap();
    handlers
        .register(
            rogue_read_def,
            Box::new(ExportPreparedHandler {
                root: export_dir.clone(),
                ignore_dry_run: false,
                emits: None,
                payload: b"rogue".to_vec(),
            }),
        )
        .unwrap();
    handlers
        .register(
            rogue_dry_def,
            Box::new(ExportPreparedHandler {
                root: export_dir.clone(),
                ignore_dry_run: true,
                emits: Some("Exported"),
                payload: b"rogue".to_vec(),
            }),
        )
        .unwrap();

    let hook = Arc::new(TargetAbsentDuringCommitHook {
        target: export_dir.join("report.txt"),
        checked_precommit: AtomicBool::new(false),
        checked_install: AtomicBool::new(false),
    });
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
        journal: Arc::clone(&tj) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&hook) as Arc<dyn CommitHook>);

    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");

    // 1. Dry run returns DryRun { events } matching real run and leaves export_dir completely empty.
    let mut dry_inv = Invocation::new(cid("test.export@1"), json(r#"{"file":"report.txt"}"#));
    dry_inv.dry_run = true;
    let view0 = View { head: fid_journal::GENESIS_PREV };
    let CommandResult::DryRun { events: dry_ev, .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &dry_inv).unwrap()
    else {
        panic!("expected DryRun")
    };
    assert!(dir_names(&export_dir).is_empty(), "dry_run must write neither temp nor final files");

    // 2. Forced commit refusal (`APPEND_REFUSED`) discards staged temp file and leaves nothing behind.
    tj.fail_append.store(APPEND_REFUSED, Ordering::SeqCst);
    let live_inv = Invocation::new(cid("test.export@1"), json(r#"{"file":"report.txt"}"#));
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &live_inv),
        "conflict",
        "head_moved",
    );
    assert!(dir_names(&export_dir).is_empty(), "failed commit must leave zero temp or target files");
    tj.fail_append.store(APPEND_OK, Ordering::SeqCst);

    // AC-14: so does a cancellation after the handler has prepared the file.
    let source = Arc::new(fid_bus::CancelSource::new());
    bus.set_probe(Arc::new(StopAt(Stage::Commit, Arc::clone(&source))));
    let stopping = Stopping { channel: &gui, source };
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &stopping, view: &view0, roots: &NoRoots }, &live_inv),
        "cancelled",
        "requested",
    );
    assert!(dir_names(&export_dir).is_empty(), "a cancelled commit must leave zero temp or target files");
    assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap(), None);
    bus.set_probe(Arc::new(Recorder::default()));

    // 3. Illicit prepared files from `fs_effect: none`, `R0`, or `dry_run` handler are discarded and refused.
    assert_err(
        bus.execute(
            &Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots },
            &Invocation::new(cid("test.rogue_none@1"), json(r#"{"file":"bad1.txt"}"#)),
        ),
        "internal",
        "invariant_violated",
    );
    assert_err(
        bus.execute(
            &Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots },
            &Invocation::new(cid("test.rogue_read@1"), json(r#"{"file":"bad2.txt"}"#)),
        ),
        "internal",
        "invariant_violated",
    );
    let mut bad_dry = Invocation::new(cid("test.rogue_dry@1"), json(r#"{"file":"bad3.txt"}"#));
    bad_dry.dry_run = true;
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &bad_dry),
        "internal",
        "invariant_violated",
    );
    assert!(dir_names(&export_dir).is_empty(), "illicit prepared files must be discarded cleanly");

    // 4. Successful commit: hook verifies file did NOT exist before commit finished; after Ok(Done),
    //    exact bytes are at target path and zero `.tmp` files remain.
    let CommandResult::Done { events: live_ev, entry: Some(h1), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &live_inv).unwrap()
    else {
        panic!("expected Done")
    };
    assert_eq!(live_ev, dry_ev);
    assert!(hook.checked_precommit.load(Ordering::SeqCst));
    assert!(hook.checked_install.load(Ordering::SeqCst));
    assert_eq!(std::fs::read(export_dir.join("report.txt")).unwrap(), b"hello-export");
    assert_eq!(dir_names(&export_dir), vec!["report.txt"]);

    // 5. Attempting to overwrite existing target refuses with `policy/would_overwrite` and preserves bytes.
    let view1 = View { head: h1 };
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view1, roots: &NoRoots }, &live_inv),
        "policy",
        "would_overwrite",
    );
    assert_eq!(std::fs::read(export_dir.join("report.txt")).unwrap(), b"hello-export");
    assert_eq!(dir_names(&export_dir), vec!["report.txt"]);
}

// ------------------------------------------------------------------ M13c: Stage 7 result_schema

struct ResultReturnHandler {
    result: CValue,
    export_dir: PathBuf,
}

impl Handler for ResultReturnHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        unreachable!()
    }
    fn run_extended(
        &self,
        _view: &dyn StateView,
        _params: &ValidParams,
        _ctx: &HandlerCtx,
        _caps: &fid_bus::ExecCaps<'_, '_>,
    ) -> Result<fid_bus::HandlerOutcome, HandlerError> {
        let staged = fid_bus::StagedTempFile::prepare(&self.export_dir, "result_check.txt", b"data")
            .map_err(HandlerError::Refused)?;
        Ok(fid_bus::HandlerOutcome {
            events: vec![event("Created", json("{}"))],
            result: Some(self.result.clone()),
            prepared: vec![Box::new(staged)],
        })
    }
}

/// Stage 7 `result_schema` enforcement: valid results (including `x-ref` naming a newly created
/// entity not yet in pre-commit `StateView`) pass; invalid results or bad `x-ref` IDs fail closed
/// with `internal/invariant_violated` BEFORE commit and discard prepared files.
#[test]
fn stage7_result_schema_enforced_including_newly_created_xref_and_rejects_bad_results() {
    let dir = TempDir::new("res-schema");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let (loc, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let p_schema = json(r#"{"type":"object","additionalProperties":false,"properties":{}}"#);
    let strict_r_schema = json(
        r#"{"type":"object","additionalProperties":false,"required":["entity_id","count"],
            "properties":{"entity_id":{"type":"string","x-ref":"feature"},"count":{"type":"integer"}}}"#,
    );
    let uncompilable_r_schema = json(r#"{"type":"object","unknownKeyword":true}"#);

    let ok_def = synthetic_def(
        "test.res_ok",
        "W2",
        "write_root",
        "none",
        &["Created"],
        p_schema.clone(),
        strict_r_schema.clone(),
    );
    let bad_type_def = synthetic_def(
        "test.res_bad_type",
        "W2",
        "write_root",
        "none",
        &["Created"],
        p_schema.clone(),
        strict_r_schema.clone(),
    );
    let bad_ref_def =
        synthetic_def("test.res_bad_ref", "W2", "write_root", "none", &["Created"], p_schema.clone(), strict_r_schema);
    let broken_schema_def =
        synthetic_def("test.res_broken", "W2", "write_root", "none", &["Created"], p_schema, uncompilable_r_schema);

    let table = Arc::new(
        CommandTable::build(
            MANIFEST,
            vec![ok_def.clone(), bad_type_def.clone(), bad_ref_def.clone(), broken_schema_def.clone()],
            Catalogue::geo_frame().unwrap(),
            &ContextTypes::new(),
        )
        .unwrap(),
    );
    assert_eq!(table.compile_errors().len(), 1);
    assert!(table.compile_errors()[0].1.starts_with("result_schema "));

    let mut handlers = HandlerSet::new();
    // Newly created entity ID "plane-new-1" is NOT in View (View returns None for all entities),
    // yet must pass Stage 7 `evaluate_result`!
    handlers
        .register(
            ok_def,
            Box::new(ResultReturnHandler {
                result: json(r#"{"entity_id":"plane-new-1","count":3}"#),
                export_dir: export_dir.clone(),
            }),
        )
        .unwrap();
    handlers
        .register(
            bad_type_def,
            Box::new(ResultReturnHandler {
                result: json(r#"{"entity_id":"plane-new-1","count":"not-an-int"}"#),
                export_dir: export_dir.clone(),
            }),
        )
        .unwrap();
    handlers
        .register(
            bad_ref_def,
            Box::new(ResultReturnHandler {
                result: json(r#"{"entity_id":"","count":1}"#),
                export_dir: export_dir.clone(),
            }),
        )
        .unwrap();
    handlers
        .register(
            broken_schema_def,
            Box::new(ResultReturnHandler { result: json(r#"{}"#), export_dir: export_dir.clone() }),
        )
        .unwrap();

    let bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let view0 = View { head: fid_journal::GENESIS_PREV };
    let call0 = Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots };

    // Bad type, bad x-ref syntax, and uncompilable result_schema ALL fail closed with
    // `internal/invariant_violated`, commit NOTHING, and discard staged prepared files!
    for cmd_id in ["test.res_bad_type@1", "test.res_bad_ref@1", "test.res_broken@1"] {
        assert_err(bus.execute(&call0, &Invocation::new(cid(cmd_id), json("{}"))), "internal", "invariant_violated");
        assert_eq!(journal.tail().unwrap(), None, "{cmd_id} must not commit");
        assert!(dir_names(&export_dir).is_empty(), "{cmd_id} must discard prepared files");
    }

    // Valid result with newly created x-ref entity ID commits and places file cleanly!
    let CommandResult::Done { result: Some(res), entry: Some(_), .. } =
        bus.execute(&call0, &Invocation::new(cid("test.res_ok@1"), json("{}"))).unwrap()
    else {
        panic!("expected Done")
    };
    assert_eq!(res, json(r#"{"entity_id":"plane-new-1","count":3}"#));
    assert_eq!(dir_names(&export_dir), vec!["result_check.txt"]);
}

// ------------------------------------------------------------------ M13c: W3 release protection + rebuild_hooks

struct ProtectMainHandler {
    branches: Arc<fid_bus::BranchHook>,
}

impl Handler for ProtectMainHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        use fid_bus::BranchState;
        let table = self.branches.branches().map_err(HandlerError::Refused)?;
        let Some(ev) = fid_journal::branch::plan_protect(&table, fid_journal::branch::Actor::Human, MAIN)
            .map_err(|e| HandlerError::Failed(Detail::new(&e.detail())))?
        else {
            return Ok(Vec::new());
        };
        Ok(vec![Event::new(EventType::new(ev.type_id()).unwrap(), ev.body())])
    }
}

/// `CORE.JRN.BR.NAME` REQ-006 / AC-4: First W3 release on unprotected `main` emits
/// `BranchProtected { cause: Release }` in the same commit with `EventSource::BusRelease`
/// (and `dry_run` matches it); second W3 on `main` emits zero duplicates; W3 on another branch
/// does not protect `main`; `journal.protect_branch@1` emits exactly one `BranchProtected`.
#[test]
fn w3_release_on_main_protects_main_once_with_bus_release_and_matches_dry_run() {
    use fid_bus::BranchState;
    use fid_journal::branch::{Branches, EventSource, BRANCH_PROTECTED, PROTECT_BRANCH};
    use fid_types::Digest as TypesDigest;

    // 1. W3 on unprotected `main`: dry_run matches real commit; real commit appends BranchProtected
    //    with EventSource::BusRelease; second W3 emits no duplicate.
    {
        let dir = TempDir::new("w3-main");
        let (loc, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
        let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
        let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
        let branch_hook =
            Arc::new(fid_bus::BranchHook::new(Branches::genesis(TypesDigest::from_bytes(fid_journal::GENESIS_PREV.0))));
        let router = Arc::new(SessionRouter::with_branches(
            BranchName::parse(MAIN).unwrap(),
            Arc::clone(&branch_hook) as Arc<dyn BranchState>,
        ));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut handlers = HandlerSet::new();
        for d in defs() {
            let emits = !matches!(d.side_effect, SideEffect::R0 | SideEffect::R1);
            handlers.register(d, Box::new(ProbeHandler { calls: Arc::clone(&calls), emits })).unwrap();
        }
        let mut bus = Bus::new(BusParts {
            table: table(),
            handlers,
            router: Arc::clone(&router) as Arc<dyn Router>,
            journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
            streams: Streams::new(activity),
            env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
            stream: STREAM.to_string(),
            manifests: manifests(),
        });
        bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
        bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn BranchState>);

        let mut sessions = SessionTable::new();
        let gui = channel(&mut sessions, "gui", "alice");
        let rel_inv =
            Invocation::new(cid("test.release@1"), json(r#"{"target":"a","count":1,"reason":"first release"}"#));
        let mut dry_rel = rel_inv.clone();
        dry_rel.dry_run = true;
        let view0 = View { head: fid_journal::GENESIS_PREV };

        // Dry run predicts exact same events including BranchProtected without mutating state.
        let CommandResult::DryRun { events: dry_events, .. } =
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &dry_rel).unwrap()
        else {
            panic!()
        };
        assert_eq!(dry_events.len(), 2);
        assert_eq!(dry_events[1].type_id().as_str(), BRANCH_PROTECTED);
        assert!(!branch_hook.branches().unwrap().get(MAIN).unwrap().protected);

        // First real W3 commit on `main` protects `main` atomically with EventSource::BusRelease.
        let CommandResult::Done { events: ev1, entry: Some(h1), .. } =
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &rel_inv).unwrap()
        else {
            panic!()
        };
        assert_eq!(ev1, dry_events);
        assert!(branch_hook.branches().unwrap().get(MAIN).unwrap().protected);

        let mut verified_sources = Vec::new();
        journal
            .for_each_verified_entry::<()>(|ve| {
                verified_sources.push(ve.header().event_source(0).unwrap());
                verified_sources.push(ve.header().event_source(1).unwrap());
                Ok(())
            })
            .unwrap()
            .unwrap();
        assert_eq!(verified_sources, vec![EventSource::Handler, EventSource::BusRelease]);

        // Second W3 commit on already-protected `main` emits ZERO duplicate BranchProtected.
        let view1 = View { head: h1 };
        let CommandResult::Done { events: ev2, .. } =
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view1, roots: &NoRoots }, &rel_inv).unwrap()
        else {
            panic!()
        };
        assert_eq!(ev2.len(), 1);
        assert_eq!(ev2[0].type_id().as_str(), "TestWritten");

        // W3 on a non-main branch (`work/1`) does not emit release protection.
        router.open_branch(gui.session(), BranchName::parse("work/1").unwrap()).unwrap();
        let CommandResult::Done { events: ev_other, .. } =
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &rel_inv).unwrap()
        else {
            panic!()
        };
        assert_eq!(ev_other.len(), 1);
    }

    // 2. `journal.protect_branch@1` on unprotected `main` produces exactly ONE BranchProtected.
    {
        let dir = TempDir::new("w3-protect-cmd");
        let (loc, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
        let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
        let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
        let branch_hook =
            Arc::new(fid_bus::BranchHook::new(Branches::genesis(TypesDigest::from_bytes(fid_journal::GENESIS_PREV.0))));
        let prot_def =
            fid_journal::branch::command_defs().unwrap().into_iter().find(|d| d.id == PROTECT_BRANCH).unwrap();
        let table = Arc::new(
            CommandTable::build(
                MANIFEST,
                vec![prot_def.clone()],
                Catalogue::geo_frame().unwrap(),
                &ContextTypes::new(),
            )
            .unwrap(),
        );
        let mut handlers = HandlerSet::new();
        handlers.register(prot_def, Box::new(ProtectMainHandler { branches: Arc::clone(&branch_hook) })).unwrap();
        let mut bus = Bus::new(BusParts {
            table,
            handlers,
            router: Arc::new(SessionRouter::with_branches(
                BranchName::parse(MAIN).unwrap(),
                Arc::clone(&branch_hook) as Arc<dyn BranchState>,
            )),
            journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
            streams: Streams::new(activity),
            env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
            stream: STREAM.to_string(),
            manifests: manifests(),
        });
        bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
        bus.set_branch_state(Arc::clone(&branch_hook) as Arc<dyn BranchState>);

        let mut sessions = SessionTable::new();
        let gui = channel(&mut sessions, "gui", "alice");
        let view0 = View { head: fid_journal::GENESIS_PREV };
        let inv = Invocation::new(cid("journal.protect_branch@1"), json(r#"{"branch":"main"}"#));
        let CommandResult::Done { events, .. } =
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view0, roots: &NoRoots }, &inv).unwrap()
        else {
            panic!()
        };
        assert_eq!(events.len(), 1, "journal.protect_branch@1 must not duplicate BranchProtected");
        assert_eq!(events[0].type_id().as_str(), BRANCH_PROTECTED);
        assert!(branch_hook.branches().unwrap().get(MAIN).unwrap().protected);
    }
}

/// Atomic `Bus::rebuild_hooks`: reopens a populated journal on fresh hooks (`BranchHook`,
/// `BookHook`, `Counting`), rebuilds exact pre-reopen state; on a mid-rebuild hook refusal or
/// missing payload blob, rolls back atomically leaving live hook states untouched.
#[test]
fn rebuild_hooks_rebuilds_atomically_on_reopen_and_rolls_back_on_refusal() {
    use fid_bus::BranchState;
    use fid_journal::branch::Branches;
    use fid_types::Digest as TypesDigest;

    let dir = TempDir::new("rebuild");
    let proj_path = dir.p("project");
    let (loc, lock) = ProjectLocation::create(&proj_path).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));

    let live_branches =
        Arc::new(fid_bus::BranchHook::new(Branches::genesis(TypesDigest::from_bytes(fid_journal::GENESIS_PREV.0))));
    let live_book = Arc::new(BookHook { book: Mutex::new(RequestBook::new()) });
    let live_counting = Counting::new(Watch::All);

    let mut handlers = HandlerSet::new();
    let calls = Arc::new(AtomicUsize::new(0));
    for d in defs() {
        let emits = !matches!(d.side_effect, SideEffect::R0 | SideEffect::R1);
        handlers.register(d, Box::new(ProbeHandler { calls: Arc::clone(&calls), emits })).unwrap();
    }
    let mut bus = Bus::new(BusParts {
        table: table(),
        handlers,
        router: Arc::new(Harnessed { open: router(MAIN) }),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&live_branches) as Arc<dyn CommitHook>);
    bus.set_branch_state(Arc::clone(&live_branches) as Arc<dyn BranchState>);
    bus.register_hook(Arc::clone(&live_book) as Arc<dyn CommitHook>);
    bus.register_hook(Arc::clone(&live_counting) as Arc<dyn CommitHook>);

    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let mcp = channel(&mut sessions, "mcp", "claude");

    // 1. W2 commit on main.
    let v0 = View { head: fid_journal::GENESIS_PREV };
    let CommandResult::Done { entry: Some(h1), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots }, &write("a", 1)).unwrap()
    else {
        panic!()
    };
    // 2. Agent files a pending request on agent/claude.
    let req_inv = Invocation::new(cid("test.request@1"), json(r#"{"target":"b","count":2}"#));
    let CommandResult::Pending { request_id, .. } = bus
        .execute(&Call { sessions: &sessions, channel: &mcp, view: &v0, roots: &NoRoots }, &asked(&req_inv))
        .unwrap()
    else {
        panic!()
    };
    // 3. Human approves the pending request on main.
    let mut app_inv = req_inv;
    app_inv.approval_of = Some(request_id);
    let book_snap = live_book.book.lock().unwrap().clone();
    let bv1 = book_snap.view(h1);
    let CommandResult::Done { entry: Some(h3), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &bv1, roots: &NoRoots }, &app_inv).unwrap()
    else {
        panic!()
    };
    // 4. First W3 release on main (triggers BusRelease protection).
    let rel_inv = Invocation::new(cid("test.release@1"), json(r#"{"target":"c","count":3,"reason":"rel"}"#));
    let v3 = View { head: h3 };
    let CommandResult::Done { entry: Some(h4), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v3, roots: &NoRoots }, &rel_inv).unwrap()
    else {
        panic!()
    };

    let expected_branches = live_branches.branches().unwrap();
    let expected_req_state = live_book.book.lock().unwrap().get(&request_id).unwrap().state();
    let expected_hashes: Vec<Digest> = live_counting.folds.lock().unwrap().iter().map(|s| s.header.hash).collect();
    assert_eq!(expected_hashes.len(), 4);
    assert_eq!(expected_req_state, RequestState::Approved);
    assert!(expected_branches.get(MAIN).unwrap().protected);
    drop(bus);
    drop(journal);

    // Reopen on brand-new Bus with fresh empty hooks and run `rebuild_hooks()`.
    let (loc2, lock2) = ProjectLocation::open(&proj_path, fid_store::OpenMode::Write).unwrap();
    let journal2 = Arc::new(Journal::open(loc2, lock2.unwrap(), STREAM).unwrap());
    let activity2 = Arc::new(ActivityLog::new(dir.p("alog2"), ActivityLogConfig::default(), manifests()));
    let rebuilt_branches =
        Arc::new(fid_bus::BranchHook::new(Branches::genesis(TypesDigest::from_bytes(fid_journal::GENESIS_PREV.0))));
    let rebuilt_book = Arc::new(BookHook { book: Mutex::new(RequestBook::new()) });
    let rebuilt_counting = Counting::new(Watch::All);

    let mut bus2 = Bus::new(BusParts {
        table: table(),
        handlers: HandlerSet::new(),
        router: Arc::new(Harnessed { open: router(MAIN) }),
        journal: Arc::clone(&journal2) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity2),
        env: Arc::new(Env { mono: AtomicU64::new(100), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus2.register_hook(Arc::clone(&rebuilt_branches) as Arc<dyn CommitHook>);
    bus2.set_branch_state(Arc::clone(&rebuilt_branches) as Arc<dyn BranchState>);
    bus2.register_hook(Arc::clone(&rebuilt_book) as Arc<dyn CommitHook>);
    bus2.register_hook(Arc::clone(&rebuilt_counting) as Arc<dyn CommitHook>);

    let folded = bus2.rebuild_hooks().unwrap();
    assert_eq!(folded, 4);
    assert!(rebuilt_branches.branches().unwrap().get(MAIN).unwrap().protected);
    assert_eq!(rebuilt_branches.branches().unwrap().head(MAIN).unwrap().to_bytes(), h4.0);
    assert_eq!(rebuilt_book.book.lock().unwrap().get(&request_id).unwrap().state(), RequestState::Approved);
    let rebuilt_hashes: Vec<Digest> = rebuilt_counting.folds.lock().unwrap().iter().map(|s| s.header.hash).collect();
    assert_eq!(rebuilt_hashes, expected_hashes);

    // Mid-rebuild hook refusal MUST roll back atomically leaving every installed hook untouched!
    let fresh_branches =
        Arc::new(fid_bus::BranchHook::new(Branches::genesis(TypesDigest::from_bytes(fid_journal::GENESIS_PREV.0))));
    let refusing = Counting::new(Watch::All);
    refusing.refuse_precommit.store(true, Ordering::SeqCst);
    let activity3 = Arc::new(ActivityLog::new(dir.p("alog3"), ActivityLogConfig::default(), manifests()));
    let mut bus3 = Bus::new(BusParts {
        table: table(),
        handlers: HandlerSet::new(),
        router: Arc::new(Harnessed { open: router(MAIN) }),
        journal: Arc::clone(&journal2) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity3),
        env: Arc::new(Env { mono: AtomicU64::new(200), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus3.register_hook(Arc::clone(&fresh_branches) as Arc<dyn CommitHook>);
    bus3.register_hook(Arc::clone(&refusing) as Arc<dyn CommitHook>);
    assert_err(bus3.rebuild_hooks(), "conflict", "head_moved");
    assert!(
        !fresh_branches.branches().unwrap().get(MAIN).unwrap().protected,
        "failed rebuild must NOT install partial state into earlier hooks"
    );
    assert!(refusing.folds.lock().unwrap().is_empty());
}

// ------------------------------------------------------------------ M13c: Permits, Egress, System hardening & LocalPort

struct PermitObserverHandler {
    observed_net: Arc<AtomicBool>,
    observed_handshake: Arc<AtomicBool>,
    observed_dry_run: Arc<AtomicBool>,
    emits: Option<&'static str>,
}

impl Handler for PermitObserverHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        unreachable!()
    }
    fn run_extended(
        &self,
        _view: &dyn StateView,
        _params: &ValidParams,
        _ctx: &HandlerCtx,
        caps: &fid_bus::ExecCaps<'_, '_>,
    ) -> Result<fid_bus::HandlerOutcome, HandlerError> {
        self.observed_net.store(caps.net_permit().is_some(), Ordering::SeqCst);
        self.observed_handshake.store(caps.handshake_permit().is_some(), Ordering::SeqCst);
        self.observed_dry_run.store(caps.dry_run(), Ordering::SeqCst);
        let events = self.emits.into_iter().map(|e| event(e, json("{}"))).collect();
        Ok(fid_bus::HandlerOutcome::events_only(events))
    }
}

struct FixedHostsSource(Mutex<Vec<fid_bus::HostEndpoint>>);

impl fid_bus::HandshakeHostsSource for FixedHostsSource {
    fn load(&self) -> Result<Vec<fid_bus::HostEndpoint>, BusError> {
        Ok(self.0.lock().unwrap().clone())
    }
}

struct RotatingDestinations {
    calls: AtomicUsize,
    first: fid_bus::Destinations,
    second: fid_bus::Destinations,
}

impl fid_bus::DestinationsSource for RotatingDestinations {
    fn load(&self) -> Result<fid_bus::Destinations, fid_bus::DestinationsError> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(self.first.clone())
        } else {
            Ok(self.second.clone())
        }
    }
}

struct CountingTransport(Arc<AtomicUsize>);

impl fid_bus::Transport for CountingTransport {
    fn send(
        &self,
        permit: &fid_bus::NetPermit<'_>,
        _destination: &fid_bus::Destination,
        _artifact: &fid_types::Digest,
        _bytes: &[u8],
        _response_limit: fid_bus::ResponseLimit,
        _cancel: &fid_bus::CancelToken,
    ) -> fid_bus::SendOutcome {
        assert_eq!(permit.class(), SideEffect::X1);
        self.0.fetch_add(1, Ordering::SeqCst);
        fid_bus::SendOutcome::Sent { receipt: Some(fid_bus::Untrusted::new("ok".into())), response_body: None }
    }
}

struct CountingDialog {
    prompts: Arc<AtomicUsize>,
    os_user: OsUser,
}

impl fid_bus::ApprovalDialog for CountingDialog {
    fn confirm(&self, _prompt: &fid_bus::EgressPrompt, _deadline: std::time::Duration) -> fid_bus::PresenceOutcome {
        self.prompts.fetch_add(1, Ordering::SeqCst);
        fid_bus::PresenceOutcome::Confirmed { os_user: self.os_user.clone(), method: fid_bus::ConfirmMethod::GuiPrompt }
    }
}

fn network_root_dests(id: &str, path: &Path) -> fid_bus::Destinations {
    let mut item = Obj::new();
    item.insert("id".into(), CValue::Str(id.into()));
    item.insert("kind".into(), CValue::Str("network_root".into()));
    item.insert("path".into(), CValue::Str(path.to_string_lossy().into_owned()));
    fid_bus::Destinations::from_value(&CValue::Arr(vec![CValue::Obj(item)])).unwrap()
}

/// Verifies Stage 6 permit scoping (`I1`/`D1` `NetPermit`, `R0+device` `HandshakePermit`, zero
/// permits on `dry_run` and non-network classes), `egress.send@1` destination re-read & pre-prompt
/// gating & `mark_long_running` rejection, and `run_handlers_as_system` network/prepared hardening.
#[test]
fn network_permits_egress_invariants_and_system_hardening() {
    let dir = TempDir::new("permits-egress");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let net_root1 = dir.p("netroot1");
    let net_root2 = dir.p("netroot2");
    std::fs::create_dir_all(&net_root1).unwrap();
    std::fs::create_dir_all(&net_root2).unwrap();
    let store = Arc::new(fid_store::cas::BlobStore::open(&dir.p("cas")).unwrap());
    let art_digest = store.put(&b"payload-bytes"[..], fid_store::cas::PutOpts::default()).unwrap().digest();

    let (loc, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));

    let empty_p = json(r#"{"type":"object","additionalProperties":false,"properties":{}}"#);
    let empty_r = json(r#"{"type":"object"}"#);
    let i1_def = synthetic_def("test.io_i1", "I1", "none", "device", &["IoEvent"], empty_p.clone(), empty_r.clone());
    let r0_dev_def = synthetic_def("test.dev_probe", "R0", "none", "device", &[], empty_p.clone(), empty_r.clone());
    let w2_def =
        synthetic_def("test.plain_w2", "W2", "none", "none", &["PlainEvent"], empty_p.clone(), empty_r.clone());
    let rogue_x1_def =
        synthetic_def("test.rogue_x1", "X1", "none", "egress", &["RogueX1"], empty_p.clone(), empty_r.clone());
    let prep_w2_def = synthetic_def("test.prep_w2", "W2", "write_root", "none", &["Exported"], empty_p, empty_r);
    let mut all_defs = fid_bus::policy::egress::command_defs().unwrap();
    all_defs.extend([i1_def.clone(), r0_dev_def.clone(), w2_def.clone(), rogue_x1_def.clone(), prep_w2_def.clone()]);

    let table = Arc::new(
        CommandTable::build(MANIFEST, all_defs, Catalogue::geo_frame().unwrap(), &ContextTypes::new()).unwrap(),
    );

    let i1_net = Arc::new(AtomicBool::new(false));
    let i1_hs = Arc::new(AtomicBool::new(false));
    let i1_dry = Arc::new(AtomicBool::new(false));
    let r0_net = Arc::new(AtomicBool::new(false));
    let r0_hs = Arc::new(AtomicBool::new(false));
    let r0_dry = Arc::new(AtomicBool::new(false));
    let w2_net = Arc::new(AtomicBool::new(false));
    let w2_hs = Arc::new(AtomicBool::new(false));
    let w2_dry = Arc::new(AtomicBool::new(false));

    let mut handlers = HandlerSet::new();
    handlers
        .register(
            i1_def,
            Box::new(PermitObserverHandler {
                observed_net: Arc::clone(&i1_net),
                observed_handshake: Arc::clone(&i1_hs),
                observed_dry_run: Arc::clone(&i1_dry),
                emits: Some("IoEvent"),
            }),
        )
        .unwrap();
    handlers
        .register(
            r0_dev_def,
            Box::new(PermitObserverHandler {
                observed_net: Arc::clone(&r0_net),
                observed_handshake: Arc::clone(&r0_hs),
                observed_dry_run: Arc::clone(&r0_dry),
                emits: None,
            }),
        )
        .unwrap();
    handlers
        .register(
            w2_def,
            Box::new(PermitObserverHandler {
                observed_net: Arc::clone(&w2_net),
                observed_handshake: Arc::clone(&w2_hs),
                observed_dry_run: Arc::clone(&w2_dry),
                emits: Some("PlainEvent"),
            }),
        )
        .unwrap();
    handlers
        .register(
            prep_w2_def,
            Box::new(ExportPreparedHandler {
                root: export_dir.clone(),
                ignore_dry_run: true,
                emits: Some("Exported"),
                payload: b"sys".to_vec(),
            }),
        )
        .unwrap();

    let hosts_src = Arc::new(FixedHostsSource(Mutex::new(vec![fid_bus::HostEndpoint::new(
        fid_bus::HostIp::V4([127, 0, 0, 1]),
        9001,
    )
    .unwrap()])));
    let transport_calls = Arc::new(AtomicUsize::new(0));
    let dialog_prompts = Arc::new(AtomicUsize::new(0));

    let d1 = network_root_dests("share", &net_root1);
    let d2 = network_root_dests("share", &net_root2);

    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_handshake_hosts(Arc::clone(&hosts_src) as Arc<dyn fid_bus::HandshakeHostsSource>);
    bus.set_egress(fid_bus::EgressConfig {
        store: Arc::clone(&store),
        destinations: Arc::new(RotatingDestinations { calls: AtomicUsize::new(0), first: d1.clone(), second: d2 }),
        transports: fid_bus::OwnedTransports {
            network_root: Some(Arc::new(CountingTransport(Arc::clone(&transport_calls)))),
            https: None,
        },
        approval_dialog: Some(Arc::new(CountingDialog {
            prompts: Arc::clone(&dialog_prompts),
            os_user: OsUser::new("alice").unwrap(),
        })),
    });

    // Marking egress.send@1 or any X1 command as long-running MUST fail closed!
    assert_err(bus.mark_long_running(cid("egress.send@1")), "policy", "class_forbidden");
    assert_err(bus.mark_long_running(cid("test.rogue_x1@1")), "policy", "class_forbidden");

    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let internal = channel(&mut sessions, "internal", "replay");
    let v0 = View { head: fid_journal::GENESIS_PREV };

    // 1. I1 live gets NetPermit; dry_run gets None.
    let mut i1_dry_inv = Invocation::new(cid("test.io_i1@1"), json("{}"));
    i1_dry_inv.dry_run = true;
    bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots }, &i1_dry_inv).unwrap();
    assert_eq!(
        (i1_net.load(Ordering::SeqCst), i1_hs.load(Ordering::SeqCst), i1_dry.load(Ordering::SeqCst)),
        (false, false, true)
    );

    let CommandResult::Done { entry: Some(h1), .. } = bus
        .execute(
            &Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots },
            &Invocation::new(cid("test.io_i1@1"), json("{}")),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (i1_net.load(Ordering::SeqCst), i1_hs.load(Ordering::SeqCst), i1_dry.load(Ordering::SeqCst)),
        (true, false, false)
    );

    // 2. R0+device live gets HandshakePermit; dry_run and empty host list get None.
    bus.execute(
        &Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots },
        &Invocation::new(cid("test.dev_probe@1"), json("{}")),
    )
    .unwrap();
    assert_eq!((r0_net.load(Ordering::SeqCst), r0_hs.load(Ordering::SeqCst)), (false, true));
    let mut r0_dry_inv = Invocation::new(cid("test.dev_probe@1"), json("{}"));
    r0_dry_inv.dry_run = true;
    bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots }, &r0_dry_inv).unwrap();
    assert_eq!((r0_net.load(Ordering::SeqCst), r0_hs.load(Ordering::SeqCst)), (false, false));
    hosts_src.0.lock().unwrap().clear();
    bus.execute(
        &Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots },
        &Invocation::new(cid("test.dev_probe@1"), json("{}")),
    )
    .unwrap();
    assert_eq!((r0_net.load(Ordering::SeqCst), r0_hs.load(Ordering::SeqCst)), (false, false));

    // 3. Plain W2 gets zero permits.
    let v1 = View { head: h1 };
    let CommandResult::Done { entry: Some(h2), .. } = bus
        .execute(
            &Call { sessions: &sessions, channel: &gui, view: &v1, roots: &NoRoots },
            &Invocation::new(cid("test.plain_w2@1"), json("{}")),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!((w2_net.load(Ordering::SeqCst), w2_hs.load(Ordering::SeqCst)), (false, false));

    // 4. Non-egress X1 command fails closed with `policy/no_approval` without prompting dialog.
    let v2 = View { head: h2 };
    assert_err(
        bus.execute(
            &Call { sessions: &sessions, channel: &gui, view: &v2, roots: &NoRoots },
            &Invocation::new(cid("test.rogue_x1@1"), json("{}")),
        ),
        "policy",
        "no_approval",
    );
    assert_eq!(dialog_prompts.load(Ordering::SeqCst), 0);

    // 5. Rotating DestinationsSource mutating destination between authorise and send fails closed
    //    with `policy/no_approval` and invokes transport ZERO times!
    let send_inv = Invocation::new(
        cid("egress.send@1"),
        json(&format!(r#"{{"artifact":"{}","destination":"share"}}"#, art_digest.as_str())),
    );
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v2, roots: &NoRoots }, &send_inv),
        "policy",
        "no_approval",
    );
    assert_eq!(dialog_prompts.load(Ordering::SeqCst), 1);
    assert_eq!(transport_calls.load(Ordering::SeqCst), 0);

    // 6. Unconfigured destination fails BEFORE prompting dialog (`bad_destination`).
    let bad_dest = Invocation::new(
        cid("egress.send@1"),
        json(&format!(r#"{{"artifact":"{}","destination":"missing"}}"#, art_digest.as_str())),
    );
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v2, roots: &NoRoots }, &bad_dest),
        "policy",
        "bad_destination",
    );
    assert_eq!(dialog_prompts.load(Ordering::SeqCst), 1, "bad destination must refuse before prompting");

    // 6b. If the destinations cannot be read, the refusal gives the reason (D-101), for a send and for its
    //     preview, and still prompts nobody.
    struct RefusedDests;
    impl fid_bus::DestinationsSource for RefusedDests {
        fn load(&self) -> Result<fid_bus::Destinations, fid_bus::DestinationsError> {
            Err(fid_bus::Destinations::from_value(&json("7")).unwrap_err())
        }
    }
    let why = fid_bus::DestinationsSource::load(&RefusedDests).unwrap_err().to_string();
    let prompts = Arc::new(AtomicUsize::new(0));
    bus.set_egress(fid_bus::EgressConfig {
        store: Arc::clone(&store),
        destinations: Arc::new(RefusedDests),
        transports: fid_bus::OwnedTransports {
            network_root: Some(Arc::new(CountingTransport(Arc::clone(&transport_calls)))),
            https: None,
        },
        approval_dialog: Some(Arc::new(CountingDialog {
            prompts: Arc::clone(&prompts),
            os_user: OsUser::new("alice").unwrap(),
        })),
    });
    for dry_run in [false, true] {
        let mut send = send_inv.clone();
        send.dry_run = dry_run;
        let call = Call { sessions: &sessions, channel: &gui, view: &v2, roots: &NoRoots };
        let e = bus.execute(&call, &send).unwrap_err();
        assert_eq!((e.code().to_string().as_str(), e.reason()), ("policy", "bad_destination"));
        assert!(e.detail().as_untrusted_str().contains(&why), "{e:?}");
    }
    assert_eq!((prompts.load(Ordering::SeqCst), transport_calls.load(Ordering::SeqCst)), (0, 0));

    // 7. Pre-supplied EgressApproval via `execute_with_egress` works on dry_run (0 transport calls)
    //    and real send (1 transport call), and passing EgressApproval to a non-X1 command refuses.
    struct StaticDests(fid_bus::Destinations);
    impl fid_bus::DestinationsSource for StaticDests {
        fn load(&self) -> Result<fid_bus::Destinations, fid_bus::DestinationsError> {
            Ok(self.0.clone())
        }
    }
    bus.set_egress(fid_bus::EgressConfig {
        store: Arc::clone(&store),
        destinations: Arc::new(StaticDests(d1.clone())),
        transports: fid_bus::OwnedTransports {
            network_root: Some(Arc::new(CountingTransport(Arc::clone(&transport_calls)))),
            https: None,
        },
        approval_dialog: None,
    });
    struct OneClock;
    impl fid_bus::UpgradeClock for OneClock {
        fn now(&mut self) -> EntryTime {
            EntryTime { utc: "2026-11-21T00:00:00Z".into(), mono_ns: 1, sync: "ntp".into() }
        }
    }
    let ask_approval = || {
        let dlg = CountingDialog { prompts: Arc::new(AtomicUsize::new(0)), os_user: OsUser::new("alice").unwrap() };
        fid_bus::EgressApproval::ask(&sessions, &gui, &dlg, &mut OneClock, art_digest, d1.lookup("share").unwrap())
            .unwrap()
    };
    // Passing egress_approval to a non-X1 command refuses cleanly.
    assert_err(
        bus.execute_with_egress(
            &Call { sessions: &sessions, channel: &gui, view: &v2, roots: &NoRoots },
            &Invocation::new(cid("test.plain_w2@1"), json("{}")),
            Some(ask_approval()),
        ),
        "policy",
        "no_approval",
    );
    // Dry run with pre-supplied EgressApproval returns DryRun { events: [EgressSend] } and 0 sends.
    let mut dry_send = send_inv.clone();
    dry_send.dry_run = true;
    let CommandResult::DryRun { events: dry_ev, .. } = bus
        .execute_with_egress(
            &Call { sessions: &sessions, channel: &gui, view: &v2, roots: &NoRoots },
            &dry_send,
            Some(ask_approval()),
        )
        .unwrap()
    else {
        panic!("expected DryRun")
    };
    assert_eq!(dry_ev.len(), 1);
    assert_eq!(dry_ev[0].type_id().as_str(), "EgressSend");
    assert_eq!(transport_calls.load(Ordering::SeqCst), 0);

    // Real send with pre-supplied EgressApproval sends exactly once and commits.
    let CommandResult::Done { entry: Some(_), .. } = bus
        .execute_with_egress(
            &Call { sessions: &sessions, channel: &gui, view: &v2, roots: &NoRoots },
            &send_inv,
            Some(ask_approval()),
        )
        .unwrap()
    else {
        panic!("expected Done")
    };
    assert_eq!(transport_calls.load(Ordering::SeqCst), 1);

    // 8. `run_handlers_as_system` hardening: refuses I1/X1, passes dry_run=true + 0 permits,
    //    and discards/refuses any prepared files.
    assert_err(
        bus.run_handlers_as_system(
            &sessions,
            &internal,
            &[SystemCall { command: cid("test.io_i1@1"), params: json("{}") }],
            &v0,
            &NoRoots,
        ),
        "policy",
        "class_forbidden",
    );
    assert_err(
        bus.run_handlers_as_system(
            &sessions,
            &internal,
            &[SystemCall { command: cid("egress.send@1"), params: send_inv.params }],
            &v0,
            &NoRoots,
        ),
        "policy",
        "class_forbidden",
    );
    assert_err(
        bus.run_handlers_as_system(
            &sessions,
            &internal,
            &[SystemCall { command: cid("test.prep_w2@1"), params: json("{}") }],
            &v0,
            &NoRoots,
        ),
        "internal",
        "invariant_violated",
    );
    assert!(dir_names(&export_dir).is_empty(), "run_handlers_as_system must discard prepared files");
    bus.run_handlers_as_system(
        &sessions,
        &internal,
        &[SystemCall { command: cid("test.plain_w2@1"), params: json("{}") }],
        &v0,
        &NoRoots,
    )
    .unwrap();
    assert!(w2_dry.load(Ordering::SeqCst), "run_handlers_as_system must pass dry_run=true");
}

struct CountingScheduler(Arc<AtomicUsize>);

impl fid_bus::JobScheduler for CountingScheduler {
    fn submit(&self, _job: fid_bus::SubmittedJob) -> Result<Uuid, BusError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001))
    }
}

struct SimpleCallParts(Digest);

impl fid_bus::CallParts for SimpleCallParts {
    fn inputs(
        &self,
        _channel: &dyn Channel,
    ) -> Result<(Box<dyn StateView>, Box<dyn fid_registry::PredContext>), BusError> {
        Ok((Box::new(View { head: self.0 }), Box::new(NoRoots)))
    }
}

struct PortClock;

impl fid_bus::UpgradeClock for PortClock {
    fn now(&mut self) -> EntryTime {
        EntryTime { utc: "2026-11-21T00:00:00Z".into(), mono_ns: 1, sync: "ntp".into() }
    }
}

/// `LocalPort` (synchronous `BusPort`) fails closed BEFORE `JobScheduler::submit` for any live
/// long-running command (`precondition/capability_missing`, stage `route`, 0 jobs submitted),
/// while `dry_run: true` still runs synchronously.
#[test]
fn local_port_fails_closed_for_long_running_commands_without_spawning_jobs() {
    use fid_bus_api::{ApiReply, ApiStage, BusCall, BusPort, PortKind};

    let mut h = harness("local-port-async");
    let submits = Arc::new(AtomicUsize::new(0));
    h.bus.set_job_scheduler(Arc::new(CountingScheduler(Arc::clone(&submits))));
    h.bus.mark_long_running(cid("test.write@1")).unwrap();

    let host = Arc::new(fid_bus::SessionHost::new(OsUser::new("alice").unwrap(), None, Box::new(PortClock)).unwrap());
    let local_bus = Arc::new(fid_bus::LocalBus::new(h.bus, Arc::new(SimpleCallParts(fid_journal::GENESIS_PREV)), None));
    let mut port = host.open(PortKind::Cli, SessionId::new("cli-alice").unwrap(), local_bus).unwrap();

    // Live long-running call on synchronous LocalPort MUST fail closed before submit!
    let live_reply = port.call(&BusCall {
        command: cid("test.write@1"),
        params: json(r#"{"target":"a","count":1}"#),
        dry_run: false,
    });
    match live_reply {
        ApiReply::Failed(err) => {
            assert_eq!(err.code(), "precondition");
            assert_eq!(err.reason(), "capability_missing");
            assert_eq!(err.stage(), ApiStage::Route);
        }
        other => panic!("expected Failed(precondition/capability_missing at route), got {other:?}"),
    }
    assert_eq!(submits.load(Ordering::SeqCst), 0, "LocalPort must NEVER spawn a background job");

    // Dry run on the same long-running command still runs synchronously.
    let dry_reply = port.call(&BusCall {
        command: cid("test.write@1"),
        params: json(r#"{"target":"a","count":1}"#),
        dry_run: true,
    });
    assert!(matches!(dry_reply, ApiReply::DryRun { .. }), "got {dry_reply:?}");
    assert_eq!(submits.load(Ordering::SeqCst), 0);
}

struct FixedSnapshotProvider(Digest);

impl fid_bus::StateSnapshotProvider for FixedSnapshotProvider {
    fn snapshot(&self, _branch: &str, _expected_head: Digest) -> Result<Arc<dyn StateView + Send + Sync>, BusError> {
        Ok(Arc::new(View { head: self.0 }))
    }
}

/// Verifies fail-closed long-running preconditions (missing scheduler, missing owned snapshot,
/// mismatched snapshot head), `Bus::set_snapshot_provider`, and synchronous `dry_run` bypass.
#[test]
fn long_running_fail_closed_and_snapshot_provider() {
    let mut h = harness("lr-fail-closed");
    h.bus.mark_long_running(cid("test.write@1")).unwrap();
    let v0 = View { head: fid_journal::GENESIS_PREV };
    let call = Call { sessions: &h.sessions, channel: &h.gui, view: &v0, roots: &NoRoots };
    let inv = write("a", 1);

    // 1. Missing JobScheduler -> precondition/capability_missing.
    assert_err(h.bus.execute(&call, &inv), "precondition", "capability_missing");

    // 2. Dry run still runs synchronously even with no scheduler attached!
    let mut dry_inv = inv.clone();
    dry_inv.dry_run = true;
    assert!(matches!(h.bus.execute(&call, &dry_inv).unwrap(), CommandResult::DryRun { .. }));

    // 3. With scheduler but no owned snapshot / snapshot provider -> precondition/capability_missing.
    let submits = Arc::new(AtomicUsize::new(0));
    h.bus.set_job_scheduler(Arc::new(CountingScheduler(Arc::clone(&submits))));
    assert_err(h.bus.execute(&call, &inv), "precondition", "capability_missing");
    assert_eq!(submits.load(Ordering::SeqCst), 0);

    // 4. Snapshot head mismatch via ExecuteExtras::owned_view -> conflict/head_moved.
    let wrong_extras = fid_bus::ExecuteExtras {
        owned_view: Some(Arc::new(View { head: Digest([0xee; 32]) })),
        ..fid_bus::ExecuteExtras::default()
    };
    assert_err(h.bus.execute_with(&call, &inv, wrong_extras), "conflict", "head_moved");
    assert_eq!(submits.load(Ordering::SeqCst), 0);

    // 5. StateSnapshotProvider returning mismatched head -> conflict/head_moved.
    h.bus.set_snapshot_provider(Arc::new(FixedSnapshotProvider(Digest([0xdd; 32]))));
    assert_err(h.bus.execute(&call, &inv), "conflict", "head_moved");
    assert_eq!(submits.load(Ordering::SeqCst), 0);

    // 6. StateSnapshotProvider returning matching head -> submits cleanly and releases BranchTicket.
    h.bus.set_snapshot_provider(Arc::new(FixedSnapshotProvider(fid_journal::GENESIS_PREV)));
    assert!(matches!(h.bus.execute(&call, &inv).unwrap(), CommandResult::Job { .. }));
    assert_eq!(submits.load(Ordering::SeqCst), 1);
    assert_eq!(h.bus.branch_writers(MAIN), 0);
}

/// Hook that creates `race_target` during `install()` to simulate a concurrent external file
/// appearing AFTER the journal entry committed and BEFORE `PreparedFile::place()` executes.
struct RacingPlaceHook(PathBuf);

struct RacingPlaceStage<'a>(&'a Path);

impl CommitHook for RacingPlaceHook {
    fn name(&self) -> &str {
        "racing_place"
    }
    fn watch(&self) -> Watch {
        Watch::All
    }
    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(RacingPlaceStage(&self.0)))
    }
}

impl StagedFold for RacingPlaceStage<'_> {
    fn precommit(&mut self, _r: &CommitRecord<'_>, _events: &[Event]) -> Result<(), BusError> {
        Ok(())
    }
    fn install(self: Box<Self>) -> Result<(), BusError> {
        std::fs::write(self.0, b"external-race").unwrap();
        Ok(())
    }
}

/// Verifies `StagedTempFile::prepare` rejects traversal/malformed file names (`validation/schema`)
/// and that a post-commit `place()` `policy/would_overwrite` failure unlinks the temp file, keeps
/// the committed journal entry durable, and does NOT poison the bus.
#[test]
fn prepared_file_path_validation_and_post_commit_place_failure_keeps_bus_unpoisoned() {
    let dir = TempDir::new("ac11-edge");
    let export_dir = dir.p("export");
    std::fs::create_dir_all(&export_dir).unwrap();

    for bad in [
        "",
        ".",
        "..",
        "../escape.txt",
        "sub/file.txt",
        "sub\\file.txt",
        "bad\0name",
        "C:escape.txt",
        "C:",
        "out.txt:ads",
        "report.txt.",
        "report.txt ",
        "...",
        "CON",
        "NUL.txt",
        "bad\nname",
        "a*b.txt",
    ] {
        assert_err(fid_bus::StagedTempFile::prepare(&export_dir, bad, b"x"), "validation", "schema");
    }
    assert!(dir_names(&export_dir).is_empty());

    let (loc, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let p_schema = json(r#"{"type":"object","properties":{"file":{"type":"string"}},"required":["file"]}"#);
    let r_schema = json(r#"{"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"]}"#);
    let def = synthetic_def("test.export", "W2", "write_root", "none", &["Exported"], p_schema, r_schema);
    let table = Arc::new(
        CommandTable::build(MANIFEST, vec![def.clone()], Catalogue::geo_frame().unwrap(), &ContextTypes::new())
            .unwrap(),
    );
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            def,
            Box::new(ExportPreparedHandler {
                root: export_dir.clone(),
                ignore_dry_run: false,
                emits: Some("Exported"),
                payload: b"from-bus".to_vec(),
            }),
        )
        .unwrap();
    let mut bus = Bus::new(BusParts {
        table,
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::new(RacingPlaceHook(export_dir.join("raced.txt"))));

    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let v0 = View { head: fid_journal::GENESIS_PREV };
    let inv = Invocation::new(cid("test.export@1"), json(r#"{"file":"raced.txt"}"#));
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots }, &inv),
        "policy",
        "would_overwrite",
    );
    // Journal entry committed (append-only C2), temp file unlinked, external file untouched, bus NOT poisoned!
    assert_eq!(journal.tail().unwrap().unwrap().seq, 1);
    assert!(!bus.is_poisoned(), "post-commit place() failure must NOT poison the bus");
    assert_eq!(dir_names(&export_dir), vec!["raced.txt"]);
    assert_eq!(std::fs::read(export_dir.join("raced.txt")).unwrap(), b"external-race");
}

/// Verifies `Bus::rebuild_hooks` fails closed (`internal/journal_unavailable`) when a payload
/// blob is missing from CAS on reopen and leaves all installed hook states untouched.
#[test]
fn rebuild_hooks_missing_payload_blob_fails_closed_and_preserves_live_hooks() {
    let dir = TempDir::new("rebuild-missing-blob");
    let proj_path = dir.p("project");
    let (loc, lock) = ProjectLocation::create(&proj_path).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let mut handlers = HandlerSet::new();
    let calls = Arc::new(AtomicUsize::new(0));
    for d in defs() {
        let emits = !matches!(d.side_effect, SideEffect::R0 | SideEffect::R1);
        handlers.register(d, Box::new(ProbeHandler { calls: Arc::clone(&calls), emits })).unwrap();
    }
    let bus = Bus::new(BusParts {
        table: table(),
        handlers,
        router: Arc::new(Harnessed { open: router(MAIN) }),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let v0 = View { head: fid_journal::GENESIS_PREV };
    let CommandResult::Done { entry: Some(h1), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots }, &write("a", 1)).unwrap()
    else {
        panic!()
    };
    let v1 = View { head: h1 };
    let CommandResult::Done { entry: Some(_h2), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v1, roots: &NoRoots }, &write("b", 2)).unwrap()
    else {
        panic!()
    };
    drop(bus);
    drop(journal);

    // Delete every payload blob file under `<project>/blobs/sha256` to simulate missing CAS blob.
    let mut deleted = 0usize;
    let blobs_root = proj_path.join("blobs").join("sha256");
    for d1 in std::fs::read_dir(&blobs_root).unwrap() {
        let p1 = d1.unwrap().path();
        if !p1.is_dir() {
            continue;
        }
        for d2 in std::fs::read_dir(&p1).unwrap() {
            let p2 = d2.unwrap().path();
            if !p2.is_dir() {
                continue;
            }
            for f in std::fs::read_dir(&p2).unwrap() {
                std::fs::remove_file(f.unwrap().path()).unwrap();
                deleted += 1;
            }
        }
    }
    assert!(deleted >= 2);

    let (loc2, lock2) = ProjectLocation::open(&proj_path, fid_store::OpenMode::Write).unwrap();
    let journal2 = Arc::new(Journal::open(loc2, lock2.unwrap(), STREAM).unwrap());
    let activity2 = Arc::new(ActivityLog::new(dir.p("alog2"), ActivityLogConfig::default(), manifests()));
    let counting = Counting::new(Watch::All);
    let mut bus2 = Bus::new(BusParts {
        table: table(),
        handlers: HandlerSet::new(),
        router: Arc::new(Harnessed { open: router(MAIN) }),
        journal: Arc::clone(&journal2) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity2),
        env: Arc::new(Env { mono: AtomicU64::new(100), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus2.register_hook(Arc::clone(&counting) as Arc<dyn CommitHook>);
    assert_err(bus2.rebuild_hooks(), "internal", "journal_unavailable");
    assert!(counting.folds.lock().unwrap().is_empty(), "failed rebuild must not install partial folds");
}

/// Regression test for `BranchHook::precommit` parity on `Bus::rebuild_hooks()`:
/// - A legitimate `Agent` `SessionHeader` on `main` (`agent_coedited: false`, as written by
///   `open_project`) rebuilds cleanly with exact `BranchHook::branches() == journal.replay_branches()`.
/// - A forged `SessionHeader` carrying `agent_coedited: true` fails closed (`internal/invariant_violated`)
///   without modifying live hook state or poisoning the bus.
#[test]
fn rebuild_hooks_accepts_agent_session_header_on_main_and_rejects_forged_coedited() {
    use fid_bus::route::{BranchHook, BranchState};
    use fid_journal::branch::Branches;
    use fid_types::Digest as TypesDigest;

    let dir = TempDir::new("rebuild-agent-session");
    let proj_path = dir.p("project");
    let (loc, lock) = ProjectLocation::create(&proj_path).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let mut handlers = HandlerSet::new();
    let calls = Arc::new(AtomicUsize::new(0));
    for d in defs() {
        let emits = !matches!(d.side_effect, SideEffect::R0 | SideEffect::R1);
        handlers.register(d, Box::new(ProbeHandler { calls: Arc::clone(&calls), emits })).unwrap();
    }
    let env = Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) });
    let bus = Bus::new(BusParts {
        table: table(),
        handlers,
        router: Arc::new(Harnessed { open: router(MAIN) }),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::clone(&env) as Arc<dyn BusEnv>,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let v0 = View { head: fid_journal::GENESIS_PREV };
    let CommandResult::Done { entry: Some(h1), .. } =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots }, &write("a", 1)).unwrap()
    else {
        panic!()
    };

    // Append a legitimate Agent SessionHeader on `main` (`agent_coedited: false`), mirroring
    // `fid_project_cmd::lifecycle::open_project(&agent, ...)`.
    let agent_sess = fid_journal::session_start(
        STREAM,
        MAIN,
        env.now(),
        PrincipalDraft {
            kind: fid_journal::PrincipalKind::Agent,
            identity: CValue::Str("bot-1".into()),
            on_behalf_of: None,
        },
        AiAssistance::None,
        manifests(),
        fid_journal::SessionInfo {
            session_id: "sess-agent-1".into(),
            app_version: "0.1.0".into(),
            profile_digest: None,
        },
    );
    journal.append(AppendRequest::new(agent_sess)).unwrap();

    let branch_hook =
        Arc::new(BranchHook::new(Branches::genesis(TypesDigest::from_bytes(fid_journal::GENESIS_PREV.0))));
    let activity2 = Arc::new(ActivityLog::new(dir.p("alog2"), ActivityLogConfig::default(), manifests()));
    let mut bus2 = Bus::new(BusParts {
        table: table(),
        handlers: HandlerSet::new(),
        router: Arc::new(Harnessed { open: router(MAIN) }),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity2),
        env: Arc::clone(&env) as Arc<dyn BusEnv>,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus2.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    assert_eq!(bus2.rebuild_hooks().unwrap(), 2);
    let rebuilt = branch_hook.branches().unwrap();
    let replayed = journal.replay_branches().unwrap();
    assert_eq!(rebuilt, replayed, "BranchHook rebuild must match Journal::replay_branches() on Agent SessionHeader");
    // D-077: opening a session moves no work on, so the command is still the head of `main`.
    assert_eq!(rebuilt.head(MAIN).map(|d| d.to_bytes()), Some(h1.0));

    // Neither does the upgrade of a principal.
    let mut upgrade = fid_journal::session_start(
        STREAM,
        MAIN,
        env.now(),
        PrincipalDraft { kind: PrincipalKind::Human, identity: CValue::Str("alice".into()), on_behalf_of: None },
        AiAssistance::None,
        manifests(),
        fid_journal::SessionInfo { session_id: "sess-2".into(), app_version: "0.1.0".into(), profile_digest: None },
    );
    upgrade.body = fid_journal::DraftBody::PrincipalUpgrade(fid_journal::UpgradeDraft {
        session_id: "sess-2".into(),
        method: fid_journal::ConfirmMethod::OsPresence,
        identity: CValue::Str("alice".into()),
        confirmed_at: env.now().utc,
    });
    journal.append(AppendRequest::new(upgrade)).unwrap();
    assert_eq!(bus2.rebuild_hooks().unwrap(), 3);
    let rebuilt = branch_hook.branches().unwrap();
    assert_eq!(rebuilt, journal.replay_branches().unwrap());
    assert_eq!(rebuilt.head(MAIN).map(|d| d.to_bytes()), Some(h1.0));

    // Append a forged SessionHeader carrying `agent_coedited: true` and verify fail-closed rollback.
    let mut forged = fid_journal::session_start(
        STREAM,
        MAIN,
        env.now(),
        PrincipalDraft {
            kind: fid_journal::PrincipalKind::Agent,
            identity: CValue::Str("bot-forged".into()),
            on_behalf_of: None,
        },
        AiAssistance::None,
        manifests(),
        fid_journal::SessionInfo {
            session_id: "sess-forged".into(),
            app_version: "0.1.0".into(),
            profile_digest: None,
        },
    );
    forged.agent_coedited = true;
    journal.append(AppendRequest::new(forged)).unwrap();

    let live_before = branch_hook.branches().unwrap();
    assert_err(bus2.rebuild_hooks(), "internal", "invariant_violated");
    assert!(!bus2.is_poisoned(), "precommit refusal during rebuild_hooks must not poison the bus");
    assert_eq!(branch_hook.branches().unwrap(), live_before, "failed rebuild must leave live BranchHook untouched");
}

/// A channel whose user asks to stop when the commit stage begins.
struct StopsAtCommit<'a> {
    channel: &'a TestChannel,
    source: Arc<fid_bus::CancelSource>,
}

impl Channel for StopsAtCommit<'_> {
    fn kind(&self) -> ChannelKind {
        self.channel.kind()
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        self.channel.authenticated_identity()
    }
    fn session(&self) -> &SessionKey {
        self.channel.session()
    }
    fn cancel(&self) -> fid_bus::CancelToken {
        self.source.token()
    }
}

struct AtCommit(Arc<fid_bus::CancelSource>);

impl StageProbe for AtCommit {
    fn enter(&self, stage: Stage) -> Result<(), BusError> {
        if stage == Stage::Commit {
            self.0.cancel();
        }
        Ok(())
    }
}

/// A request to stop that comes after the handler still stops a project write. (What was already
/// sent is recorded all the same: `egress_send_cancelled_outcome_commits_as_done`.)
#[test]
fn a_cancel_after_the_handler_commits_nothing() {
    let mut h = harness("late-cancel");
    let source = Arc::new(fid_bus::CancelSource::new());
    h.bus.set_probe(Arc::new(AtCommit(Arc::clone(&source))));
    let channel = StopsAtCommit { channel: &h.gui, source };
    let view = View { head: h.head() };
    let call = Call { sessions: &h.sessions, channel: &channel, view: &view, roots: &NoRoots };
    assert_err(h.bus.execute(&call, &write("a", 1)), "cancelled", "requested");
    assert_eq!(h.calls.load(Ordering::SeqCst), 1, "the handler ran");
    assert_eq!(h.tail(), None);
}

/// The same for a request: one that is stopped before it is written is not filed.
#[test]
fn a_cancel_before_a_request_is_written_files_nothing() {
    let mut h = harness("late-cancel-request");
    let source = Arc::new(fid_bus::CancelSource::new());
    h.bus.set_probe(Arc::new(AtCommit(Arc::clone(&source))));
    let channel = StopsAtCommit { channel: &h.mcp, source };
    let view = View { head: h.head() };
    let call = Call { sessions: &h.sessions, channel: &channel, view: &view, roots: &NoRoots };
    let request = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#)));
    assert_err(h.bus.execute(&call, &request), "cancelled", "requested");
    assert_eq!(h.tail(), None);
}

struct CancellingTransport(Arc<AtomicUsize>);

impl fid_bus::Transport for CancellingTransport {
    fn send(
        &self,
        permit: &fid_bus::NetPermit<'_>,
        _destination: &fid_bus::Destination,
        _artifact: &fid_types::Digest,
        _bytes: &[u8],
        _response_limit: fid_bus::ResponseLimit,
        _cancel: &fid_bus::CancelToken,
    ) -> fid_bus::SendOutcome {
        assert_eq!(permit.class(), SideEffect::X1);
        self.0.fetch_add(1, Ordering::SeqCst);
        fid_bus::SendOutcome::Cancelled
    }
}

/// End-to-end `Bus::execute_with_egress` test verifying a transport returning `SendOutcome::Cancelled`
/// commits `EgressSend` (`outcome: "cancelled"`) as `CommandResult::Done` (`REQ-CORE.BUS.POL.EGRESS-006`).
#[test]
fn egress_send_cancelled_outcome_commits_as_done() {
    for at in [Stage::Effects, Stage::Commit] {
        sent_and_stopped(at);
    }
}

/// The stop comes when the bus enters the stage `at`.
fn sent_and_stopped(at: Stage) {
    struct StaticDests(fid_bus::Destinations);
    impl fid_bus::DestinationsSource for StaticDests {
        fn load(&self) -> Result<fid_bus::Destinations, fid_bus::DestinationsError> {
            Ok(self.0.clone())
        }
    }
    struct OneClock;
    impl fid_bus::UpgradeClock for OneClock {
        fn now(&mut self) -> EntryTime {
            EntryTime { utc: "2026-11-21T00:00:00Z".into(), mono_ns: 1, sync: "ntp".into() }
        }
    }

    let dir = TempDir::new(&format!("egress-cancelled-{at:?}"));
    let net_root = dir.p("netroot");
    std::fs::create_dir_all(&net_root).unwrap();
    let store = Arc::new(fid_store::cas::BlobStore::open(&dir.p("cas")).unwrap());
    let art_digest = store.put(&b"cancel-payload"[..], fid_store::cas::PutOpts::default()).unwrap().digest();
    let dests = network_root_dests("share", &net_root);

    let (loc, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let activity = Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()));
    let all_defs = fid_bus::policy::egress::command_defs().unwrap();
    let table = Arc::new(
        CommandTable::build(MANIFEST, all_defs, Catalogue::geo_frame().unwrap(), &ContextTypes::new()).unwrap(),
    );
    let transport_calls = Arc::new(AtomicUsize::new(0));
    let mut bus = Bus::new(BusParts {
        table,
        handlers: HandlerSet::new(),
        router: Arc::new(SessionRouter::new(BranchName::parse(MAIN).unwrap())),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_egress(fid_bus::EgressConfig {
        store: Arc::clone(&store),
        destinations: Arc::new(StaticDests(dests.clone())),
        transports: fid_bus::OwnedTransports {
            network_root: Some(Arc::new(CancellingTransport(Arc::clone(&transport_calls)))),
            https: None,
        },
        approval_dialog: None,
    });

    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let dlg = CountingDialog { prompts: Arc::new(AtomicUsize::new(0)), os_user: OsUser::new("alice").unwrap() };
    let approval =
        fid_bus::EgressApproval::ask(&sessions, &gui, &dlg, &mut OneClock, art_digest, dests.lookup("share").unwrap())
            .unwrap();

    // AC-14: whoever cancels after the data has been sent does not lose the record of it.
    let source = Arc::new(fid_bus::CancelSource::new());
    bus.set_probe(Arc::new(StopAt(at, Arc::clone(&source))));
    let gui = Stopping { channel: &gui, source: Arc::clone(&source) };
    let v0 = View { head: fid_journal::GENESIS_PREV };
    let send_inv = Invocation::new(
        cid("egress.send@1"),
        json(&format!(r#"{{"artifact":"{}","destination":"share"}}"#, art_digest.as_str())),
    );
    let CommandResult::Done { result: Some(res), events, entry: Some(hash), .. } = bus
        .execute_with_egress(
            &Call { sessions: &sessions, channel: &gui, view: &v0, roots: &NoRoots },
            &send_inv,
            Some(approval),
        )
        .unwrap()
    else {
        panic!("expected Done on SendOutcome::Cancelled")
    };
    assert!(source.is_cancelled());
    assert_eq!(transport_calls.load(Ordering::SeqCst), 1);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].type_id().as_str(), "EgressSend");
    assert_eq!(st(obj(events[0].body()), "outcome"), "cancelled");
    assert_eq!(st(obj(&res), "outcome"), "cancelled");
    let tail = journal.tail().unwrap().expect("journal entry committed");
    assert_eq!((tail.seq, tail.hash), (1, hash));
}

// ------------------------------------------------------------------ AC-14: cancellation (D-093)

/// A channel whose caller asks to stop when a stage begins.
struct Stopping<'a> {
    channel: &'a TestChannel,
    source: Arc<fid_bus::CancelSource>,
}

impl Channel for Stopping<'_> {
    fn kind(&self) -> ChannelKind {
        self.channel.kind()
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        self.channel.authenticated_identity()
    }
    fn session(&self) -> &SessionKey {
        self.channel.session()
    }
    fn cancel(&self) -> fid_bus::CancelToken {
        self.source.token()
    }
}

struct StopAt(Stage, Arc<fid_bus::CancelSource>);

impl StageProbe for StopAt {
    fn enter(&self, stage: Stage) -> Result<(), BusError> {
        if stage == self.0 {
            self.1.cancel();
        }
        Ok(())
    }
}

/// AC-14: a call and a filed request that are cancelled before the handler or before the commit
/// leave nothing.
#[test]
fn ac14_a_cancelled_call_or_request_commits_nothing() {
    let request = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#)));
    for (at, wire, inv, runs) in [
        (Stage::Handler, "gui", &write("a", 1), 0),
        (Stage::Commit, "gui", &write("a", 1), 1),
        (Stage::Commit, "mcp", &request, 0),
    ] {
        let mut h = harness("cancel");
        let source = Arc::new(fid_bus::CancelSource::new());
        h.bus.set_probe(Arc::new(StopAt(at, Arc::clone(&source))));
        let channel = Stopping { channel: h.chan(wire), source };
        let view = View { head: h.head() };
        let call = Call { sessions: &h.sessions, channel: &channel, view: &view, roots: &NoRoots };
        assert_err(h.bus.execute(&call, inv), "cancelled", "requested");
        assert_eq!(h.calls.load(Ordering::SeqCst), runs, "{at} {wire}");
        assert_eq!(h.tail(), None);
        assert!(!h.bus.is_poisoned());
        // Without the request to stop it goes through.
        h.bus.set_probe(Arc::new(Recorder::default()));
        assert!(!matches!(h.run(wire, inv).unwrap(), CommandResult::DryRun { .. }));
        assert_eq!(h.tail().unwrap().0, 1);
    }
}

// ------------------------------------------------------------------ commands with an entry of their own

/// Says that it appended an entry, unless the target is `silent`, and reports how often it ran.
struct OwnEntry(Arc<AtomicUsize>);

const OWN: Digest = Digest([9; 32]);

impl Handler for OwnEntry {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }
    fn run_extended(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        _ctx: &HandlerCtx,
        caps: &fid_bus::handler::ExecCaps<'_, '_>,
    ) -> Result<fid_bus::handler::HandlerOutcome, HandlerError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let p = obj(params.value());
        if !caps.dry_run() && st(p, "target") == "unknown" {
            caps.set_append_unknown();
            return Err(BusError::Internal(InternalReason::Storage, Detail::new("no answer")).into());
        }
        if !caps.dry_run() && st(p, "target") != "silent" {
            caps.set_committed(OWN);
        }
        let name = if st(p, "target") == "undeclared" { "TestOther" } else { "TestWritten" };
        Ok(fid_bus::handler::HandlerOutcome::events_only(vec![event(name, params.value().clone())]))
    }
}

/// CORE.PRJ.CONT.LIFE: only the two listed commands may answer with an entry that their handler
/// appended, they must, and every stage before the commit holds for them as for any other.
#[test]
fn only_the_listed_commands_append_their_own_entry() {
    let write_def = defs().into_iter().find(|d| d.id == "test.write" && d.major == 1).unwrap();
    let ids = ["project.create_project", "project.save_project_as", "test.write"];
    let defs: Vec<CommandDef> = ids
        .iter()
        .map(|id| {
            let mut d = write_def.clone();
            d.id = (*id).to_string();
            d
        })
        .collect();
    let bus_on = |tag: &str, working: &str| {
        let mut h = harness_with(tag, Arc::new(router(working)));
        let catalogue =
            Catalogue::from_json(&std::fs::read(root().join("fixtures/core/bus/unit/catalogue.json")).unwrap())
                .unwrap();
        let mut handlers = HandlerSet::new();
        for d in &defs {
            handlers.register(d.clone(), Box::new(OwnEntry(Arc::clone(&h.calls)))).unwrap();
        }
        let activity = Arc::new(ActivityLog::new(&h.alog, ActivityLogConfig::default(), manifests()));
        h.bus = Bus::new(BusParts {
            table: Arc::new(CommandTable::build(MANIFEST, defs.clone(), catalogue, &ContextTypes::new()).unwrap()),
            handlers,
            router: Arc::new(router(working)),
            journal: Arc::clone(&h.tj) as Arc<dyn RecordJournal>,
            streams: Streams::with_flag(activity, Arc::clone(&h.recording)),
            env: Arc::clone(&h.env) as Arc<dyn BusEnv>,
            stream: STREAM.to_string(),
            manifests: manifests(),
        });
        h
    };
    let inv = |id: &str, target: &str, count: i64| {
        Invocation::new(cid(&format!("{id}@1")), json(&format!(r#"{{"target":"{target}","count":{count}}}"#)))
    };
    let h = bus_on("own-entry", MAIN);
    for id in &ids[..2] {
        let (events, entry) = done(h.run("gui", &inv(id, "a", 1)).unwrap());
        assert_eq!((events.len(), entry), (1, Some(OWN)), "{id}");
        assert_err(h.run("gui", &inv(id, "silent", 1)), "internal", "invariant_violated");
        let mut dry = inv(id, "a", 1);
        dry.dry_run = true;
        assert!(matches!(h.run("gui", &dry).unwrap(), CommandResult::DryRun { .. }));
        assert!(h.run("gui", &inv(id, "undeclared", 1)).is_err());
    }
    assert_err(h.run("gui", &inv(ids[2], "a", 1)), "internal", "invariant_violated");
    assert_eq!(h.tail(), None, "the bus appended something");
    // The commit lock is free again.
    done(h.run("gui", &inv(ids[2], "silent", 1)).unwrap());
    assert_eq!(h.tail().map(|t| t.0), Some(1));

    // A save-as off `main` is refused before its handler runs; a new project has its own `main`.
    let h = bus_on("own-entry-branch", "trial/a");
    assert_err(h.run("gui", &inv(ids[1], "a", 1)), "policy", "bad_root");
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    assert_eq!(done(h.run("gui", &inv(ids[0], "a", 1)).unwrap()).1, Some(OWN));

    // An append whose outcome the handler does not know poisons the bus, as the bus's own would. No
    // other command can do that.
    let h = bus_on("own-entry-unknown", MAIN);
    assert_err(h.run("gui", &inv(ids[2], "unknown", 1)), "internal", "storage");
    assert!(!h.bus.is_poisoned());
    assert_err(h.run("gui", &inv(ids[1], "unknown", 1)), "internal", "storage");
    assert!(h.bus.is_poisoned());
    assert_err(h.run("gui", &inv(ids[2], "silent", 1)), "internal", "invariant_violated");
}

// ------------------------------------------------------------------ D-110: paths of a person

/// Puts what its parameter `says` in its event. It has read a file with the bytes in `file`.
struct Tells(Mutex<(String, Vec<u8>)>);

impl Tells {
    /// A parameter `note` stays out of the journal.
    fn without_note(params: &ValidParams) -> Option<CValue> {
        let mut kept = obj(params.value()).clone();
        kept.remove("note").map(|_| CValue::Obj(kept))
    }
}

impl Handler for Tells {
    fn run(&self, _: &dyn StateView, _: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let (says, file) = self.0.lock().unwrap().clone();
        ctx.record().content(file.into())?;
        if let Some(read) = says.strip_prefix("read ") {
            ctx.record().observe([("setting", CValue::Str(read.to_string()))])?;
            return Ok(vec![event("Imported", CValue::Obj(Default::default()))]);
        }
        if let Some(entity) = says.strip_prefix("value ") {
            ctx.record().output_value(entity, "length", 1.0)?;
            return Ok(vec![event("Imported", CValue::Obj(Default::default()))]);
        }
        if let Some(decided) = says.strip_prefix("decide ") {
            ctx.record().decide(decided)?;
            return Ok(vec![event("Imported", CValue::Obj(Default::default()))]);
        }
        let body = [("deep".to_string(), CValue::Arr(vec![CValue::Str(says)]))];
        Ok(vec![event("Imported", CValue::Obj(body.into()))])
    }
}

/// D-110: the entry holds the name of the file, and an event with the path, its folder or either after
/// links are resolved is refused, unless the file itself says so. A key cannot go with a path.
#[test]
fn a_path_of_a_person_stays_out_of_the_journal() {
    let dir = TempDir::new("kept-path");
    let folder = dir.p("real").join("jane");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.csv"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.p("real"), dir.p("link")).unwrap();
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir.p("link").join("jane")).unwrap();
    let given = dir.p("link").join("jane").join("a.csv");
    let path = given.to_str().unwrap();

    let schema = json(
        r#"{"type":"object","properties":{"ids":{"type":"array"},"note":{},"source":{"type":"string","path_like":true}},"required":["source"]}"#,
    );
    let def =
        synthetic_def("test.import", "W2", "read_root", "none", &["Imported"], schema, json(r#"{"type":"object"}"#));
    let table = CommandTable::build(MANIFEST, vec![def.clone()], Catalogue::geo_frame().unwrap(), &ContextTypes::new())
        .unwrap();
    let handler = Arc::new(Tells(Mutex::default()));
    struct Shared(Arc<Tells>);
    impl Handler for Shared {
        fn run(&self, v: &dyn StateView, p: &ValidParams, c: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
            self.0.run(v, p, c)
        }
        fn kept_params(&self, params: &ValidParams) -> Option<CValue> {
            Tells::without_note(params)
        }
    }
    let mut handlers = HandlerSet::new();
    handlers.register(def, Box::new(Shared(Arc::clone(&handler)))).unwrap();
    let (location, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
    let journal = Arc::new(Journal::open(location, lock, STREAM).unwrap());
    let mut bus = Bus::new(BusParts {
        table: Arc::new(table),
        handlers,
        router: Arc::new(router(MAIN)),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()))),
        env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_replay_context(Default::default());
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let note = Mutex::new(None::<String>);
    let run = |source: &str, key: Option<&str>| {
        let mut params: std::collections::BTreeMap<_, _> =
            [("source".to_string(), CValue::Str(source.to_string()))].into();
        params.extend(note.lock().unwrap().clone().map(|n| ("note".to_string(), CValue::Str(n))));
        let params = CValue::Obj(params);
        let mut inv = Invocation::new(cid("test.import@1"), params);
        inv.idempotency_key = key.map(str::to_string);
        let head = RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap().unwrap_or(fid_journal::GENESIS_PREV);
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &View { head }, roots: &NoRoots }, &inv)
    };
    let real = std::fs::canonicalize(&given).unwrap_or_else(|_| given.clone());
    for told in [given.as_path(), given.parent().unwrap(), real.as_path(), real.parent().unwrap()] {
        let told = format!("taken from {} today", told.to_str().unwrap());
        *handler.0.lock().unwrap() = (told.clone(), Vec::new());
        assert_err(run(path, None), "internal", "invariant_violated");
        assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap(), None);
    }
    // The file names its own path.
    *handler.0.lock().unwrap() = (path.to_string(), format!("<source>{path}</source>").into_bytes());
    done(run(path, None).unwrap());
    *handler.0.lock().unwrap() = ("a.csv".to_string(), Vec::new());
    assert_err(run(path, Some("k")), "validation", "schema");
    assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap().unwrap().0, 1);
    done(run(path, None).unwrap());
    done(run("root:src/a.csv", Some("k")).unwrap());
    assert_err(run("file:a.csv", None), "policy", "bad_handle");

    // What a handler leaves out of its arguments: no key, no path of it in an event, and a gap.
    *note.lock().unwrap() = Some(path.to_string());
    assert_err(run("root:src/a.csv", Some("other")), "validation", "schema");
    *handler.0.lock().unwrap() = (format!("in {}", given.parent().unwrap().to_str().unwrap()), Vec::new());
    assert_err(run("root:src/a.csv", None), "internal", "invariant_violated");
    *handler.0.lock().unwrap() = ("a.csv".to_string(), Vec::new());
    done(run("root:src/b.csv", None).unwrap());
    let mut last = None;
    journal
        .for_each_verified_entry::<()>(|e| {
            last = Some(e);
            Ok(())
        })
        .unwrap()
        .unwrap();
    let last = last.unwrap();
    assert!(!format!("{:?}", last.payload().values).contains("jane"));
    let record = fid_journal::ReplayRecord::from_value(&last.payload().values[&fid_journal::Field::Replay]).unwrap();
    assert!(record.gaps.contains("arguments.kept"), "{record:?}");

    for (left_out, told) in [
        ("/home/jane/acme", "/home/jane/acme"),
        ("~/jane/acme/s.csv", "~/jane/acme/s.csv"),
        ("../jane/acme/s.csv", "../jane/acme/s.csv"),
        ("file:///home/jane/acme/s.csv", "/home/jane/acme/s.csv"),
        ("/home/jane/acme:/srv/x/y", "/home/jane/acme"),
        (" /home/jane/acme/s.csv", "in /home/jane/acme"),
        ("C:\\Users\\jane\\acme", "C:\\Users\\jane\\acme"),
        ("/home/jane/acme", "read /home/jane/acme"),
        ("/home/jane/acme", "decide /home/jane/acme"),
        ("/home/jane/acme", "value /home/jane/acme"),
        ("/home/jane/acme, /srv/x/y", "/home/jane/acme"),
        ("\"/home/jane/acme\"", "/home/jane/acme"),
        ("file://localhost/home/jane/acme/s.csv", "/home/jane/acme/s.csv"),
        ("file://localhost/home/jane/acme/s.csv;file://localhost/srv/x/y.csv", "/home/jane/acme/s.csv"),
        ("root:lib/a.json;/home/jane/acme/s.csv", "/home/jane/acme/s.csv"),
        ("root:lib/a.json:/home/jane/acme/s.csv", "/home/jane/acme/s.csv"),
        ("[/home/jane/acme]", "/home/jane/acme"),
        ("/home/jane//acme/s.csv", "/home/jane/acme/s.csv"),
        ("/home/jane/acme/", "/home/jane/acme"),
        ("C:\\Users\\jane\\acme", "C:/Users/jane/acme"),
        ("C:/Users/jane/acme", "C:\\\\Users\\\\jane\\\\acme"),
    ] {
        *note.lock().unwrap() = Some(left_out.to_string());
        *handler.0.lock().unwrap() = (told.to_string(), Vec::new());
        assert_err(run("root:src/b.csv", None), "internal", "invariant_violated");
    }

    // A handler that leaves out more than can be looked for is refused.
    *handler.0.lock().unwrap() = ("a.csv".to_string(), Vec::new());
    let many = |n: usize| {
        let paths = (0..n).map(|i| CValue::Str(format!("/home/jane/{i}")));
        let params =
            [("note".to_string(), CValue::Arr(paths.collect())), ("source".into(), CValue::Str("root:s/a".into()))];
        let head = RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap().unwrap();
        let call = Call { sessions: &sessions, channel: &gui, view: &View { head }, roots: &NoRoots };
        let mut inv = Invocation::new(cid("test.import@1"), CValue::Obj(params.into()));
        inv.dry_run = true;
        bus.execute(&call, &inv)
    };
    assert!(many(256).is_ok());
    assert_err(many(257), "internal", "invariant_violated");
    // What a handle names may be told, also in a list and with a comma in its name.
    for (left_out, told) in
        [("root:lib/a.json;root:lib/b.json", "root:lib/b.json"), ("root:lib/x,y/b.json", "root:lib/x,y/b.json")]
    {
        *note.lock().unwrap() = Some(left_out.to_string());
        *handler.0.lock().unwrap() = (told.to_string(), Vec::new());
        done(run("root:src/b.csv", None).unwrap());
    }
    *handler.0.lock().unwrap() = ("a.csv".to_string(), Vec::new());
    // A list counts by its paths, however they are written, and what names none costs next to nothing.
    for path in ["/home/jane/", "C:\\Users\\jane\\", "file://localhost/home/jane/"] {
        let list = |n: usize| (0..n).map(|i| format!("{path}{i}")).collect::<Vec<_>>().join(";");
        *note.lock().unwrap() = Some(list(256));
        done(run("root:src/b.csv", None).unwrap());
        *note.lock().unwrap() = Some(list(257));
        assert_err(run("root:src/b.csv", None), "internal", "invariant_violated");
    }
    *note.lock().unwrap() = Some(format!("{}{}", "/home/jane/acme;".repeat(250), ";".repeat(4_000_000)));
    let start = std::time::Instant::now();
    done(run("root:src/b.csv", None).unwrap());
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    // Too many in a single text are refused as well.
    let list = (0..100_000).map(|i| format!("/home/jane/{i}")).collect::<Vec<_>>().join(";");
    *note.lock().unwrap() = Some(list);
    assert_err(run("root:src/b.csv", None), "internal", "invariant_violated");
    // Looking through many arguments that stay takes no longer for each of them the more there are.
    *note.lock().unwrap() = None;
    let ids = CValue::Arr((0..200_000).map(|i| CValue::Str(format!("{i:036}"))).collect());
    let params = CValue::Obj([("ids".to_string(), ids), ("source".into(), CValue::Str("root:s/a".into()))].into());
    let head = RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap().unwrap();
    let call = Call { sessions: &sessions, channel: &gui, view: &View { head }, roots: &NoRoots };
    let mut inv = Invocation::new(cid("test.import@1"), params);
    inv.dry_run = true;
    let start = std::time::Instant::now();
    bus.execute(&call, &inv).unwrap();
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());

    let mut kept = Vec::new();
    journal
        .for_each_verified_entry::<()>(|e| {
            kept.push(st(obj(&e.payload().values[&fid_journal::Field::Args]), "source").to_string());
            Ok(())
        })
        .unwrap()
        .unwrap();
    assert_eq!(kept[..3], ["file:a.csv", "file:a.csv", "root:src/a.csv"]);
    // One, two with handles, three with 256 paths and one with an almost empty list.
    assert_eq!(kept[3..], ["root:src/b.csv"; 7]);

    // The entry of a job has the gap as well.
    struct Now;
    impl fid_bus::JobScheduler for Now {
        fn submit(&self, job: fid_bus::SubmittedJob) -> Result<Uuid, BusError> {
            let out = (job.work)(&fid_bus::CancelToken::never())?;
            (job.commit)(out)?;
            Ok(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001))
        }
    }
    bus.set_job_scheduler(Arc::new(Now));
    bus.mark_long_running(cid("test.import@1")).unwrap();
    *handler.0.lock().unwrap() = ("a.csv".to_string(), Vec::new());
    let params = json(r#"{"source":"root:src/j.csv","note":"/home/jane/acme"}"#);
    let head = RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap().unwrap();
    let extras = fid_bus::ExecuteExtras { owned_view: Some(Arc::new(View { head })), ..Default::default() };
    let call = Call { sessions: &sessions, channel: &gui, view: &View { head }, roots: &NoRoots };
    let done = bus.execute_with(&call, &Invocation::new(cid("test.import@1"), params), extras).unwrap();
    assert!(matches!(done, CommandResult::Job { .. }));
    let mut last = None;
    journal
        .for_each_verified_entry::<()>(|e| {
            last = Some(e);
            Ok(())
        })
        .unwrap()
        .unwrap();
    let values = last.unwrap().payload().values.clone();
    assert_eq!(st(obj(&values[&fid_journal::Field::Args]), "source"), "root:src/j.csv");
    assert!(!format!("{values:?}").contains("jane"), "{values:?}");
    let record = fid_journal::ReplayRecord::from_value(&values[&fid_journal::Field::Replay]).unwrap();
    assert!(record.gaps.contains("arguments.kept"), "{record:?}");
}

// ------------------------------------------------------------------ commands inside others (D-111)

/// One step of [`Outer`].
#[derive(Clone)]
struct Inner {
    command: &'static str,
    params: CValue,
    seed: u64,
}

/// Stands for `project.recompute_dependents@1`: runs what it is told and names it in its event.
struct Outer {
    steps: Arc<Mutex<Vec<Inner>>>,
    cancel_after: Arc<Mutex<Option<(usize, fid_bus::handler::CancelSource)>>>,
}

impl Handler for Outer {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        panic!("the bus calls run_extended")
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        _: &ValidParams,
        ctx: &HandlerCtx,
        caps: &fid_bus::handler::ExecCaps<'_, '_>,
    ) -> Result<fid_bus::handler::HandlerOutcome, HandlerError> {
        ctx.record().observe([("outer", CValue::Str("before".into()))])?;
        let runs = caps.sub_runs().expect("this command may run others");
        let mut told = Vec::new();
        for (i, step) in self.steps.lock().unwrap().clone().into_iter().enumerate() {
            let command = cid(step.command);
            let call = fid_bus::sub_runs::SubCall { command: &command, params: &step.params, seed: step.seed };
            let out = match runs.run(&call, view) {
                // Goes on after what fails, as a recompute does.
                Err(e) if step.params == json(r#"{"do":"fail and go on"}"#) => {
                    assert_eq!((e.code().as_str(), e.reason()), ("conflict", "head_moved"));
                    continue;
                }
                out => out?,
            };
            assert_eq!(out.result, Some(json(r#"{"ok":true}"#)));
            told.extend(out.events.iter().map(|e| e.body().clone()));
            if let Some((_, source)) = self.cancel_after.lock().unwrap().as_ref().filter(|(n, _)| *n == i + 1) {
                source.cancel();
            }
        }
        ctx.record().observe([("outer", CValue::Str("after".into()))])?;
        let body = CValue::Obj([("told".to_string(), CValue::Arr(told))].into());
        Ok(fid_bus::handler::HandlerOutcome::events_only(vec![event("Told", body)]))
    }
}

/// An inner command. `do` in its parameters says what it does besides.
struct InnerHandler;

impl Handler for InnerHandler {
    fn kept_params(&self, params: &ValidParams) -> Option<CValue> {
        (st(obj(params.value()), "do") == "keeps").then(|| json("{}"))
    }

    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        panic!("the bus calls run_extended")
    }

    fn run_extended(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &fid_bus::handler::ExecCaps<'_, '_>,
    ) -> Result<fid_bus::handler::HandlerOutcome, HandlerError> {
        let what = st(obj(params.value()), "do").to_string();
        assert!(caps.sub_runs().is_none(), "a command inside another runs none itself");
        ctx.record().observe([("inner", CValue::Str(what.clone()))])?;
        ctx.record().decide(&format!("decided {what}"))?;
        ctx.record().output_value("an element that is not made", "length", 1.0)?;
        let mut result = json(r#"{"ok":true}"#);
        let mut kind = "Fitted";
        let mut prepared: Vec<Box<dyn fid_bus::handler::PreparedFile>> = Vec::new();
        match what.as_str() {
            "gap" => ctx.record().gap("inner.gap")?,
            "many" => {
                for _ in 0..fid_journal::entry::MAX_OBSERVATIONS {
                    ctx.record().observe([("inner", CValue::Null)])?;
                }
            }
            "fail" | "fail and go on" => {
                return Err(
                    BusError::Conflict(fid_bus::error::ConflictReason::HeadMoved, Detail::new("of the inner")).into()
                )
            }
            "result" => result = json(r#"{"ok":1}"#),
            "effect" => kind = "Told",
            "act" => ctx.acted_outside(),
            "principal" => drop(ctx.entry_principal()?),
            "file" => prepared.push(Box::new(NoFile)),
            _ => {}
        }
        let who = ctx.principal();
        let behalf = who.on_behalf_of().map(|p| format!("{} {}", p.kind.as_str(), p.id.as_str()));
        let body =
            format!("{what} {} {} for {} seed {}", who.kind().as_str(), who.id().as_str(), behalf.unwrap(), ctx.seed());
        let body = CValue::Obj([("body".to_string(), CValue::Str(body))].into());
        Ok(fid_bus::handler::HandlerOutcome { events: vec![event(kind, body)], result: Some(result), prepared })
    }
}

struct NoFile;

impl fid_bus::handler::PreparedFile for NoFile {
    fn place(self: Box<Self>) -> Result<(), BusError> {
        panic!("placed")
    }
    fn discard(self: Box<Self>) {}
}

/// REQ-019: a command of the fixed list runs others inside its own; what they read is in its entry, in
/// order, and nothing of them is committed by itself.
#[test]
fn a_listed_command_runs_others_inside_its_own() {
    let dir = TempDir::new("inside");
    let schema = || {
        json(
            r#"{"type":"object","properties":{"do":{"type":"string","maxLength":20},"far":{"type":"number","x-quantity":"length","x-unit":"m"},"file":{"type":"string","path_like":true}},"required":["do"]}"#,
        )
    };
    let result = || json(r#"{"type":"object","properties":{"ok":{"type":"boolean"}}}"#);
    let free = || json(r#"{"type":"object"}"#);
    let mut picky = synthetic_def("fit.ls_sphere", "W2", "none", "none", &["Fitted"], schema(), result());
    picky.preconditions = vec![fid_registry::Precondition {
        expr: "params.do == \"never\"".into(),
        message_key: "test.never".into(),
        bound: 64,
    }];
    let defs = vec![
        synthetic_def("project.recompute_dependents", "W2", "none", "none", &["Told"], free(), free()),
        synthetic_def("test.other", "W2", "none", "none", &["Told"], free(), free()),
        synthetic_def("fit.ls_plane", "W2", "none", "none", &["Fitted"], schema(), result()),
        synthetic_def("fit.ls_point", "W2", "write_root", "none", &["Fitted"], schema(), result()),
        synthetic_def("fit.ls_line3", "R0", "none", "none", &[], schema(), result()),
        synthetic_def("test.unlisted", "W2", "none", "none", &["Fitted"], schema(), result()),
        picky,
    ];
    let table =
        CommandTable::build(MANIFEST, defs.clone(), Catalogue::geo_frame().unwrap(), &ContextTypes::new()).unwrap();
    let steps = Arc::new(Mutex::new(Vec::new()));
    let cancel_after = Arc::new(Mutex::new(None));
    struct None_;
    impl Handler for None_ {
        fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
            panic!("the bus calls run_extended")
        }
        fn run_extended(
            &self,
            _: &dyn StateView,
            _: &ValidParams,
            _: &HandlerCtx,
            caps: &fid_bus::handler::ExecCaps<'_, '_>,
        ) -> Result<fid_bus::handler::HandlerOutcome, HandlerError> {
            assert!(caps.sub_runs().is_none());
            Ok(fid_bus::handler::HandlerOutcome::events_only(vec![event("Told", json("{}"))]))
        }
    }
    let mut handlers = HandlerSet::new();
    for def in defs {
        let handler: Box<dyn Handler> = match def.id.as_str() {
            "project.recompute_dependents" => {
                Box::new(Outer { steps: Arc::clone(&steps), cancel_after: Arc::clone(&cancel_after) })
            }
            "test.other" => Box::new(None_),
            _ => Box::new(InnerHandler),
        };
        handlers.register(def, handler).unwrap();
    }
    let (location, lock) = ProjectLocation::create(&dir.p("project")).unwrap();
    let journal = Arc::new(Journal::open(location, lock, STREAM).unwrap());
    let mut bus = Bus::new(BusParts {
        table: Arc::new(table),
        handlers,
        router: Arc::new(router(MAIN)),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(Arc::new(ActivityLog::new(dir.p("alog"), ActivityLogConfig::default(), manifests()))),
        env: Arc::new(Env { mono: AtomicU64::new(1), stepped_back: AtomicBool::new(false) }),
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.set_replay_context(Default::default());
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, "gui", "alice");
    let step = |command: &'static str, what: &str, seed: u64| Inner {
        command,
        params: CValue::Obj([("do".to_string(), CValue::Str(what.to_string()))].into()),
        seed,
    };
    let count = || RecordJournal::tail(journal.as_ref()).unwrap().map_or(0, |(seq, _)| seq);
    let run = |bus: &Bus, command: &str, dry_run: bool| {
        let head = RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap().unwrap_or(fid_journal::GENESIS_PREV);
        let mut inv = Invocation::new(cid(command), json("{}"));
        inv.dry_run = dry_run;
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &View { head }, roots: &NoRoots }, &inv)
    };
    let outer = "project.recompute_dependents@1";
    let last = || {
        let mut last = None;
        journal
            .for_each_verified_entry::<()>(|e| {
                last = Some(e);
                Ok(())
            })
            .unwrap()
            .unwrap();
        last.unwrap()
    };

    *steps.lock().unwrap() = vec![step("fit.ls_plane@1", "one", 7), step("fit.ls_plane@1", "gap", 9)];
    // The same events in a dry run, which commits nothing.
    let CommandResult::DryRun { events: dry, .. } = run(&bus, outer, true).unwrap() else { panic!() };
    assert_eq!(count(), 0);
    done(run(&bus, outer, false).unwrap());
    assert_eq!(count(), 1, "one entry for all of it");
    let entry = last();
    let CValue::Arr(events) = &entry.payload().values[&fid_journal::Field::Events] else { panic!() };
    assert_eq!(events.as_slice(), [dry[0].to_value()]);
    let CValue::Arr(told) = &obj(dry[0].body())["told"] else { panic!() };
    let told: Vec<_> = told.iter().map(|t| st(obj(t), "body").to_string()).collect();
    assert_eq!(told, ["one system fid for human alice seed 7", "gap system fid for human alice seed 9"]);
    let record = fid_journal::ReplayRecord::from_value(&entry.payload().values[&fid_journal::Field::Replay]).unwrap();
    let read: Vec<_> = record
        .observations
        .iter()
        .map(|o| match o {
            fid_journal::ObservedInput::Inline { kind, value: CValue::Str(v) } => format!("{kind} {v}"),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(read, ["outer before", "inner one", "inner gap", "outer after"]);
    assert_eq!(record.decisions, ["decided one", "decided gap"]);
    assert_eq!(record.gaps, ["inner.gap".to_string()].into());
    assert!(record.values.is_empty(), "the entry does not make that element");

    // One that fails has read and decided too, and the outer command may go on.
    *steps.lock().unwrap() = vec![step("fit.ls_plane@1", "fail and go on", 1), step("fit.ls_plane@1", "two", 2)];
    done(run(&bus, outer, false).unwrap());
    let record = fid_journal::ReplayRecord::from_value(&last().payload().values[&fid_journal::Field::Replay]).unwrap();
    assert_eq!((record.observations.len(), record.gaps.len()), (4, 0));
    assert_eq!(record.decisions, ["decided fail and go on", "decided two"]);
    // Readings over the limit are dropped, those of the outer command as well.
    *steps.lock().unwrap() = vec![step("fit.ls_plane@1", "many", 1), step("fit.ls_plane@1", "two", 2)];
    done(run(&bus, outer, false).unwrap());
    let record = fid_journal::ReplayRecord::from_value(&last().payload().values[&fid_journal::Field::Replay]).unwrap();
    assert!(record.observations.is_empty());
    assert_eq!(record.gaps, [fid_bus::observe::OBSERVATIONS_LIMIT.to_string()].into());

    // A length that somebody typed is normalised inside, and the entry names the algorithm.
    let algorithms = |e: &fid_journal::VerifiedEntry| match &e.header().body {
        fid_journal::HeaderBody::Command(c) => c.algorithms.iter().map(ToString::to_string).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert!(algorithms(&last()).is_empty());
    let mut typed = step("fit.ls_plane@1", "one", 1);
    typed.params = json(r#"{"do":"one","far":{"unit":"mm","value":"5"}}"#);
    *steps.lock().unwrap() = vec![typed.clone(), typed];
    done(run(&bus, outer, false).unwrap());
    assert_eq!(algorithms(&last()), ["core.unit.normalise@1.0.0"]);

    // Any other command has none of it.
    done(run(&bus, "test.other@1", false).unwrap());

    // What is refused, and what fails, leaves nothing.
    let mut file = step("fit.ls_plane@1", "x", 1);
    let CValue::Obj(params) = &mut file.params else { panic!() };
    params.insert("file".to_string(), CValue::Str("file:part.csv".to_string()));
    let mut extra = step("fit.ls_plane@1", "x", 1);
    extra.params = json("{}");
    for (inner, code, reason) in [
        (step("test.unlisted@1", "x", 1), "policy", "class_forbidden"),
        (step(outer, "x", 1), "policy", "class_forbidden"),
        (step("fit.ls_plane@2", "x", 1), "policy", "class_forbidden"),
        (step("fit.ls_point@1", "x", 1), "policy", "class_forbidden"),
        (step("fit.ls_line3@1", "x", 1), "policy", "class_forbidden"),
        (step("fit.ls_plane@1", "keeps", 1), "policy", "class_forbidden"),
        (file, "policy", "class_forbidden"),
        (extra, "validation", "schema"),
        (step("fit.ls_sphere@1", "x", 1), "precondition", "false"),
        (step("fit.ls_plane@1", "fail", 1), "conflict", "head_moved"),
        (step("fit.ls_plane@1", "result", 1), "internal", "invariant_violated"),
        // `undeclared_effect` for the outer handler, which may not pass on a code of the bus.
        (step("fit.ls_plane@1", "effect", 1), "internal", "handler_failed"),
        (step("fit.ls_plane@1", "act", 1), "internal", "invariant_violated"),
        (step("fit.ls_plane@1", "file", 1), "internal", "invariant_violated"),
        (step("fit.ls_plane@1", "principal", 1), "internal", "invariant_violated"),
    ] {
        let named = format!("{} {:?}", inner.command, inner.params);
        *steps.lock().unwrap() = vec![inner];
        let e = run(&bus, outer, false).expect_err(&named);
        assert_eq!((e.code().as_str(), e.reason()), (code, reason), "{named}: {e:?}");
        assert_eq!(count(), 5, "{named}");
    }

    // A cancel is seen before the next one runs. A job runs them as well.
    struct Now(fid_bus::CancelToken);
    impl fid_bus::JobScheduler for Now {
        fn submit(&self, job: fid_bus::SubmittedJob) -> Result<Uuid, BusError> {
            let out = (job.work)(&self.0)?;
            (job.commit)(out)?;
            Ok(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001))
        }
    }
    let source = fid_bus::handler::CancelSource::new();
    bus.set_job_scheduler(Arc::new(Now(source.token())));
    bus.mark_long_running(cid(outer)).unwrap();
    let job = |bus: &Bus| {
        let head = RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap().unwrap();
        let extras = fid_bus::ExecuteExtras { owned_view: Some(Arc::new(View { head })), ..Default::default() };
        let call = Call { sessions: &sessions, channel: &gui, view: &View { head }, roots: &NoRoots };
        bus.execute_with(&call, &Invocation::new(cid(outer), json("{}")), extras)
    };
    *steps.lock().unwrap() = vec![step("fit.ls_plane@1", "one", 7), step("fit.ls_plane@1", "two", 9)];
    job(&bus).unwrap();
    assert_eq!(count(), 6);
    assert!(format!("{:?}", last().payload().values).contains("two system fid for human alice seed 9"));
    *cancel_after.lock().unwrap() = Some((1, source));
    *steps.lock().unwrap() = vec![step("fit.ls_plane@1", "one", 7), step("fit.ls_plane@1", "fail", 9)];
    let e = job(&bus).unwrap_err();
    assert_eq!((e.code().as_str(), e.reason()), ("cancelled", "requested"), "the second one has not run: {e:?}");
    assert_eq!(count(), 6);
}
