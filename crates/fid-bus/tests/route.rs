//! Acceptance criteria of spec node CORE.BUS.ROUTE: AC-1 (an agent's commit goes to its own
//! `agent/<client>/<n>` branch, created from the working head by that commit), AC-2 (a human
//! opt-in lets one agent session commit to a non-agent branch, flagged `agent_coedited`), AC-3
//! (non-agent principals commit to the session's open branch), AC-4 (`expected_head` conflict
//! with the current head), AC-5 (one FIFO writer per branch), AC-6 (an idempotency key
//! answers a retry with the original entry, and other arguments with `idempotency_mismatch`)
//! and AC-7 (the idempotency record is written with its entry, so a retry after a crash is
//! answered), plus the lock order between the per-branch tickets and the bus's commit lock
//! and the bus's own checks of what a router returns.
//!
//! Commands come from `fixtures/core/bus/pipe/stage/probes/registry.json` (the synthetic
//! `test.write@1` W2, `test.request@1` request-only W2 and `test.noop_read@1` R0 of
//! CORE.BUS.PIPE.STAGE) and, for the opt-in, the real definition of
//! `journal.set_branch_coediting@1` (`fid_journal::branch::command_defs`). The project of the
//! leaf's fixture (`main` with 3 entries), the agent session, the `<client>` reduction table,
//! the branch numbering table, the arguments digests and the stored replies come from the
//! independent Python reference `fixtures/core/bus/route/make_project.py` (`project.json`),
//! which states them from the spec's rules and never runs Rust. Commits go to a real
//! `fid_journal::Journal`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, EntityRef, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet};
use fid_bus::handler::{SettingKey, StateView, ValidParams};
use fid_bus::pipeline::{Bus, BusEnv, BusParts, Call, CommandResult, Invocation, RecordJournal, Router};
use fid_bus::policy::projection::RequestId;
use fid_bus::principal::{Channel, ChannelKind, ConfirmMethod, HumanPresence, Identity, JournalAppend, OsUser};
use fid_bus::principal::{PresenceOutcome, PrincipalId, PrincipalKind, SessionId, SessionKey, SessionTable};
use fid_bus::principal::{UpgradeClock, UpgradeContext, UpgradeGrant, UpgradeRequest};
use fid_bus::route::{
    args_digest, check_expected_head, client_of, next_agent_number, AgentSession, BranchLocks, BranchTable,
    HeadConflict, Reply, RouteTarget, SessionRouter, MAX_CLIENT_BYTES,
};
use fid_bus::validate::{CommandTable, NoRoots};
use fid_canon::{parse, CValue, Digest};
use fid_journal::branch::{
    command_defs as branch_defs, plan_coediting, Actor, BranchEvent, BranchName, Branches, EntryOrigin, EventSource,
    SET_BRANCH_COEDITING,
};
use fid_journal::stream::{format_utc, ActivityLog, ActivityLogConfig, RecordingFlag, Streams};
use fid_journal::{
    AiAssistance, CrashPoint, EntryDraft, EntryHash, EntryHeader, EntryTime, IdempotencyKey, Journal, ListQuery,
    Manifests, VerifyOptions, GENESIS_PREV, SCHEMA_V1, SCHEMA_V2,
};
use fid_registry::{Catalogue, CommandDef, ContextTypes};
use fid_store::{OpenMode, ProjectLocation};
use fid_types::{CommandId, SideEffect};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Obj = BTreeMap<String, CValue>;

const MANIFEST: Digest = Digest([7; 32]);
const STREAM: &str = "record";
const MAIN: &str = "main";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json(s: &str) -> CValue {
    parse(s.as_bytes()).unwrap()
}

fn cid(s: &str) -> CommandId {
    CommandId::parse(s).unwrap()
}

fn bname(s: &str) -> BranchName {
    BranchName::parse(s).unwrap()
}

fn manifests() -> Manifests {
    Manifests { registry: MANIFEST, kernel: Digest([2; 32]) }
}

fn assert_err<T: std::fmt::Debug>(r: Result<T, BusError>, code: &str, reason: &str) -> BusError {
    let e = r.unwrap_err();
    assert_eq!((e.code().to_string().as_str(), e.reason()), (code, reason), "{e}");
    e
}

/// The probe registry of CORE.BUS.PIPE.STAGE plus the real `journal.set_branch_coediting@1`.
fn defs() -> Vec<CommandDef> {
    let r = parse(&std::fs::read(root().join("fixtures/core/bus/pipe/stage/probes/registry.json")).unwrap()).unwrap();
    let CValue::Obj(o) = r else { panic!("registry is not an object") };
    let Some(CValue::Arr(cmds)) = o.get("commands") else { panic!("no commands") };
    let mut defs: Vec<CommandDef> = cmds.iter().map(|c| CommandDef::from_value(c.clone()).unwrap()).collect();
    let coediting = branch_defs().unwrap().into_iter().find(|d| d.id.as_str() == SET_BRANCH_COEDITING).unwrap();
    defs.push(coediting);
    defs
}

/// `fixtures/core/bus/route/project.json`: the leaf's fixture project and the expected values
/// of the independent reference.
fn fixture() -> Obj {
    let v = parse(&std::fs::read(root().join("fixtures/core/bus/route/project.json")).unwrap()).unwrap();
    let CValue::Obj(o) = v else { panic!("fixture is not an object") };
    o
}

fn obj<'a>(o: &'a Obj, k: &str) -> &'a Obj {
    match o.get(k) {
        Some(CValue::Obj(v)) => v,
        other => panic!("{k} is {other:?}"),
    }
}

fn arr<'a>(o: &'a Obj, k: &str) -> &'a [CValue] {
    match o.get(k) {
        Some(CValue::Arr(v)) => v,
        other => panic!("{k} is {other:?}"),
    }
}

fn st<'a>(o: &'a Obj, k: &str) -> &'a str {
    match o.get(k) {
        Some(CValue::Str(v)) => v,
        other => panic!("{k} is {other:?}"),
    }
}

fn as_obj(v: &CValue) -> &Obj {
    match v {
        CValue::Obj(o) => o,
        other => panic!("object expected, got {other:?}"),
    }
}

fn as_str(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        other => panic!("string expected, got {other:?}"),
    }
}

/// The invocation of a fixture call `{"command", "params"}`.
fn call_of(c: &Obj) -> Invocation {
    Invocation::new(cid(st(c, "command")), c.get("params").unwrap().clone())
}

fn table() -> Arc<CommandTable> {
    let catalogue =
        Catalogue::from_json(&std::fs::read(root().join("fixtures/core/bus/unit/catalogue.json")).unwrap()).unwrap();
    let t = CommandTable::build(MANIFEST, defs(), catalogue, &ContextTypes::new()).unwrap();
    assert!(t.compile_errors().is_empty(), "{:?}", t.compile_errors());
    Arc::new(t)
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("fid-route-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
        let p = std::path::absolute(std::env::temp_dir().join(name)).unwrap();
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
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
    grant: Option<UpgradeGrant>,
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
    fn upgrade_grant(&self) -> Option<&UpgradeGrant> {
        self.grant.as_ref()
    }
}

fn channel(table: &mut SessionTable, kind: ChannelKind, label: &str, subject: &str) -> TestChannel {
    let mut identity = Identity::new(PrincipalId::new(subject).unwrap());
    identity.os_user = Some(OsUser::new(subject).unwrap());
    let session = table.open_session(SessionId::new(label).unwrap()).unwrap();
    TestChannel { kind, identity, session, grant: None }
}

// ------------------------------------------------------------------ session upgrade (D-012)

struct Confirms(&'static str);

impl HumanPresence for Confirms {
    fn confirm(&self, _req: &UpgradeRequest, _deadline: Duration) -> PresenceOutcome {
        PresenceOutcome::Confirmed { os_user: OsUser::new(self.0).unwrap(), method: ConfirmMethod::GuiPrompt }
    }
}

struct StepClock(u64);

impl UpgradeClock for StepClock {
    fn now(&mut self) -> EntryTime {
        self.0 += 1_000_000;
        EntryTime { utc: "2026-11-21T10:00:00Z".into(), mono_ns: self.0, sync: "ntp".into() }
    }
}

/// The upgrade entry is not part of these tests: it is dropped.
struct Discard;

impl JournalAppend for Discard {
    fn append(&mut self, _draft: &EntryDraft) -> Result<(), BusError> {
        Ok(())
    }
}

fn upgrade(table: &mut SessionTable, ch: &mut TestChannel, os_user: &'static str) {
    let pending = table.prepare_upgrade(&*ch).unwrap();
    let confirmed = pending.confirm(&Confirms(os_user), &mut StepClock(1)).unwrap();
    let ctx = UpgradeContext { stream: STREAM.into(), branch: MAIN.into(), manifests: manifests() };
    ch.grant = Some(table.commit_upgrade(confirmed, &mut Discard, &ctx).unwrap());
}

// ------------------------------------------------------------------ state, env, handler

/// A view that reads its branch's head from the journal when asked, so a call decided under
/// its branch ticket sees the head as it is then (AC-5).
struct LiveView {
    journal: Arc<Journal>,
    branch: String,
}

impl StateView for LiveView {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> Digest {
        RecordJournal::branch_head(self.journal.as_ref(), &self.branch).unwrap().unwrap_or(GENESIS_PREV)
    }
    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

struct Env {
    mono: AtomicU64,
}

impl BusEnv for Env {
    fn now(&self) -> EntryTime {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let mono_ns = self.mono.fetch_add(1, Ordering::SeqCst) + 1;
        EntryTime { utc: format_utc(since), mono_ns, sync: "ntp".into() }
    }
    fn seed(&self) -> u64 {
        42
    }
    fn request_id(&self) -> Result<RequestId, BusError> {
        let n = u128::from(self.mono.fetch_add(1, Ordering::SeqCst));
        RequestId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | (n & 0xffff_ffff)))
    }
}

/// A gate the handler of a `"block"` call waits at, after saying it entered.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    turn: Condvar,
}

impl Gate {
    fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.turn.notify_all();
    }
    fn wait(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.turn.wait(open).unwrap();
        }
    }
}

/// The handler of `journal.set_branch_coediting@1`, as `fid-journal-cmd` builds it (that crate
/// depends on this one, so the test carries its few lines): the planner against the bus's
/// branch table, for the actor the bus derived from the channel.
struct CoeditHandler {
    branches: Arc<BranchTable>,
}

impl Handler for CoeditHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let p = as_obj(params.value());
        let Some(CValue::Bool(allow)) = p.get("allow") else { panic!("allow") };
        let table = self.branches.branches().unwrap();
        let actor = Actor::of(ctx.principal().kind());
        let planned = plan_coediting(&table, actor, st(p, "branch"), st(p, "agent_session"), *allow).unwrap();
        Ok(planned.iter().map(|e| Event::new(EventType::new(e.type_id()).unwrap(), e.body())).collect())
    }
}

/// Emits `TestWritten` for a write. A call with target `"block"` reports that it entered the
/// handler and waits at the gate.
struct WriteHandler {
    calls: Arc<AtomicUsize>,
    emits: bool,
    gate: Arc<Gate>,
    entered: mpsc::Sender<String>,
}

impl Handler for WriteHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.emits {
            return Ok(Vec::new());
        }
        let CValue::Obj(p) = params.value() else { panic!("params are not an object") };
        let target = match p.get("target") {
            Some(CValue::Str(s)) => s.clone(),
            other => panic!("target {other:?}"),
        };
        if target.starts_with("block") {
            self.entered.send(target.clone()).unwrap();
            self.gate.wait();
        }
        let mut body = Obj::new();
        body.insert("target".into(), CValue::Str(target));
        body.insert("count".into(), p.get("count").cloned().unwrap_or(CValue::Null));
        Ok(vec![Event::new(EventType::new("TestWritten").unwrap(), CValue::Obj(body))])
    }
}

// ------------------------------------------------------------------ the harness

struct Harness {
    dir: TempDir,
    journal: Arc<Journal>,
    /// The session router: the bus's router unless the harness was built with another one;
    /// always the one that says which branch a session has open.
    router: Arc<SessionRouter>,
    /// The bus's branch table.
    branches: Arc<BranchTable>,
    calls: Arc<AtomicUsize>,
    gate: Arc<Gate>,
    entered: Mutex<mpsc::Receiver<String>>,
    bus: Bus,
    sessions: SessionTable,
}

/// What the bus of a harness is built with.
enum Wiring {
    /// The shipped wiring: a `SessionRouter` reading the bus's branch table.
    Shipped,
    /// A `SessionRouter` without a branch table, and none attached to the bus.
    NoBranchTable,
    /// Another router; the branch table is attached to the bus.
    Router(Arc<dyn Router>),
}

/// A harness on a new project.
fn harness(tag: &str) -> Harness {
    harness_with(tag, Wiring::Shipped)
}

fn harness_with(tag: &str, wiring: Wiring) -> Harness {
    harness_with_table(tag, wiring, Branches::genesis(tdigest(GENESIS_PREV)))
}

/// A harness on a new project whose branch table starts as `table`.
fn harness_with_table(tag: &str, wiring: Wiring, table: Branches) -> Harness {
    let dir = TempDir::new(tag);
    let (loc, lock) = ProjectLocation::create(&dir.0.join("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    build(dir, journal, wiring, table)
}

/// A harness on the project of `dir`, reopened (new journal, new bus, new sessions). The
/// branch table starts at genesis: the tests that reopen commit no branch event.
fn reopen(dir: TempDir) -> Harness {
    let (loc, lock) = ProjectLocation::open(&dir.0.join("project"), OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    build(dir, journal, Wiring::Shipped, Branches::genesis(tdigest(GENESIS_PREV)))
}

fn build(dir: TempDir, journal: Arc<Journal>, wiring: Wiring, initial: Branches) -> Harness {
    let branches = Arc::new(BranchTable::new(initial));
    let router = Arc::new(match wiring {
        Wiring::NoBranchTable => SessionRouter::new(bname(MAIN)),
        Wiring::Shipped | Wiring::Router(_) => SessionRouter::with_branches(bname(MAIN), Arc::clone(&branches)),
    });
    let calls = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Gate::default());
    let (tx, rx) = mpsc::channel();
    let mut handlers = HandlerSet::new();
    for d in defs() {
        if d.id.as_str() == SET_BRANCH_COEDITING {
            handlers.register(d, Box::new(CoeditHandler { branches: Arc::clone(&branches) })).unwrap();
            continue;
        }
        let emits = !matches!(d.side_effect, SideEffect::R0 | SideEffect::R1);
        let h = WriteHandler { calls: Arc::clone(&calls), emits, gate: Arc::clone(&gate), entered: tx.clone() };
        handlers.register(d, Box::new(h)).unwrap();
    }
    let activity = Arc::new(ActivityLog::new(dir.0.join("alog"), ActivityLogConfig::default(), manifests()));
    let attach = !matches!(wiring, Wiring::NoBranchTable);
    let bus_router = match wiring {
        Wiring::Router(r) => r,
        Wiring::Shipped | Wiring::NoBranchTable => Arc::clone(&router) as Arc<dyn Router>,
    };
    let mut bus = Bus::new(BusParts {
        table: table(),
        handlers,
        router: bus_router,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::with_flag(activity, Arc::new(RecordingFlag::new())),
        env: Arc::new(Env { mono: AtomicU64::new(1) }) as Arc<dyn BusEnv>,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    if attach {
        bus.attach_branches(Arc::clone(&branches)).unwrap();
    }
    let sessions = SessionTable::new();
    Harness { dir, journal, router, branches, calls, gate, entered: Mutex::new(rx), bus, sessions }
}

impl Harness {
    /// Closes the project (bus, journal and its write lock) and returns its folder, as a
    /// process that stopped would leave it.
    fn close(self) -> TempDir {
        let Harness { dir, journal, bus, .. } = self;
        drop(bus);
        drop(journal);
        dir
    }

    fn head(&self, branch: &str) -> Option<Digest> {
        RecordJournal::branch_head(self.journal.as_ref(), branch).unwrap()
    }

    fn seq(&self) -> u64 {
        RecordJournal::tail(self.journal.as_ref()).unwrap().map_or(0, |t| t.0)
    }

    fn view(&self, branch: &str) -> LiveView {
        LiveView { journal: Arc::clone(&self.journal), branch: branch.to_string() }
    }

    /// Runs `inv` on `ch` against the live view of the branch `ch`'s session has open.
    fn run(&self, ch: &TestChannel, inv: &Invocation) -> Result<CommandResult, BusError> {
        let open = self.router.open_branch_of(&ch.session).unwrap();
        self.run_at(ch, open.as_str(), inv)
    }

    /// Runs `inv` on `ch` against the live view of `branch`.
    fn run_at(&self, ch: &TestChannel, branch: &str, inv: &Invocation) -> Result<CommandResult, BusError> {
        let view = self.view(branch);
        self.bus.execute(&Call { sessions: &self.sessions, channel: ch, view: &view, roots: &NoRoots }, inv)
    }

    /// The verified headers of the entries on `branch`, in sequence order.
    fn headers(&self, branch: &str) -> Vec<EntryHeader> {
        let q = ListQuery { branch: Some(branch.to_string()), ..ListQuery::default() };
        let page = self.journal.list_entries(&q).unwrap();
        assert!(page.next.is_none(), "one page");
        page.headers.iter().map(|e| EntryHeader::from_value(&e.header).unwrap()).collect()
    }

    /// The header of entry `hash` on `branch`.
    fn header(&self, branch: &str, hash: EntryHash) -> EntryHeader {
        self.headers(branch).into_iter().find(|h| h.hash == hash).expect("the entry is on the branch")
    }

    /// An MCP channel whose session is bound to the agent `name` with session ID `session`.
    fn agent(&mut self, name: &str, session: &str) -> TestChannel {
        let ch = channel(&mut self.sessions, ChannelKind::Mcp, session, "mcp-client");
        self.router.bind_agent(&ch.session, AgentSession::new(name, session).unwrap()).unwrap();
        ch
    }

    /// A CLI channel upgraded to a human (D-012).
    fn human_cli(&mut self, user: &'static str) -> TestChannel {
        let mut cli = channel(&mut self.sessions, ChannelKind::Cli, &format!("cli-{user}"), user);
        upgrade(&mut self.sessions, &mut cli, user);
        cli
    }

    /// Commits the fixture's three `main` entries as a person and returns `main`'s head.
    fn build_main(&mut self, fixture: &Obj) -> Digest {
        let gui = channel(&mut self.sessions, ChannelKind::Gui, "gui-builder", "alice");
        for c in arr(fixture, "main") {
            entry(self.run(&gui, &call_of(as_obj(c))).unwrap());
        }
        assert_eq!(self.headers(MAIN).len(), 3);
        self.head(MAIN).unwrap()
    }

    /// Records (or revokes) a human's co-editing opt-in for `branch` and the agent session.
    fn set_coediting(&self, human: &TestChannel, branch: &str, session: &str, allow: bool) -> EntryHash {
        let params = json(&format!(r#"{{"branch":"{branch}","agent_session":"{session}","allow":{allow}}}"#));
        entry(self.run(human, &Invocation::new(cid("journal.set_branch_coediting@1"), params)).unwrap())
    }

    fn entered(&self) -> String {
        self.entered.lock().unwrap().recv_timeout(Duration::from_secs(60)).expect("a handler entered")
    }
}

fn write(target: &str, count: i64) -> Invocation {
    Invocation::new(cid("test.write@1"), json(&format!(r#"{{"target":"{target}","count":{count}}}"#)))
}

fn entry(r: CommandResult) -> EntryHash {
    match r {
        CommandResult::Done { entry: Some(e), .. } => e,
        other => panic!("not a commit: {other:?}"),
    }
}

fn keyed(mut inv: Invocation, key: &str) -> Invocation {
    inv.idempotency_key = Some(key.to_string());
    inv
}

fn types(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.type_id().as_str()).collect()
}

fn tdigest(d: Digest) -> fid_types::Digest {
    fid_types::Digest::from_bytes(d.0)
}

// ------------------------------------------------------------------ AC-3

/// AC-3: a CLI session upgraded to human (D-012) commits to the branch the session has open;
/// the working branch is unchanged.
#[test]
fn ac3_an_upgraded_cli_session_commits_to_its_open_branch() {
    let mut h = harness("ac3");
    let mut cli = channel(&mut h.sessions, ChannelKind::Cli, "cli-bob", "bob");
    upgrade(&mut h.sessions, &mut cli, "bob");
    assert_eq!(h.sessions.derive_principal(&cli).unwrap().kind(), PrincipalKind::Human);
    h.router.open_branch(&cli.session, bname("feature/fixture-b")).unwrap();

    let e = entry(h.run(&cli, &write("a", 1)).unwrap());
    assert_eq!(h.head("feature/fixture-b"), Some(e));
    assert_eq!(h.head(MAIN), None, "the working branch is unchanged");
    assert_eq!(h.seq(), 1);
}

/// REQ-003 for every non-agent principal: each session commits to its own open branch, a
/// session that opened none to the working branch; reopening the working branch, or closing
/// the session, routes it back there.
#[test]
fn every_session_commits_to_its_own_open_branch() {
    let mut h = harness("open");
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let script = channel(&mut h.sessions, ChannelKind::Cli, "cli-carol", "carol");
    let service = channel(&mut h.sessions, ChannelKind::Service, "svc-nightly", "nightly");
    h.router.open_branch(&script.session, bname("scratch/carol")).unwrap();

    let g = entry(h.run(&gui, &write("a", 1)).unwrap());
    let s = entry(h.run(&script, &write("b", 1)).unwrap());
    let v = entry(h.run(&service, &write("c", 1)).unwrap());
    assert_eq!(h.sessions.derive_principal(&script).unwrap().kind(), PrincipalKind::Script);
    assert_eq!(h.sessions.derive_principal(&service).unwrap().kind(), PrincipalKind::Service);
    assert_eq!(h.head(MAIN), Some(v), "gui then service on the working branch");
    assert_ne!(g, v);
    assert_eq!(h.head("scratch/carol"), Some(s));

    h.router.open_branch(&script.session, bname(MAIN)).unwrap();
    let s2 = entry(h.run(&script, &write("b", 2)).unwrap());
    assert_eq!(h.head(MAIN), Some(s2));
    h.router.open_branch(&script.session, bname("scratch/carol")).unwrap();
    h.router.close_session(&script.session).unwrap();
    assert_eq!(h.router.open_branch_of(&script.session).unwrap(), bname(MAIN));
}

/// Fail closed: an agent's commit is `policy/agent_write_forbidden` at the route stage, before
/// any handler runs, when no agent session is bound to its channel, and when the router has
/// no branch table, whatever branch its session has open. An agent's read still runs, and
/// nothing is appended.
#[test]
fn an_agent_without_a_bound_session_or_a_branch_table_is_refused() {
    let mut h = harness("unbound");
    let mcp = channel(&mut h.sessions, ChannelKind::Mcp, "mcp-claude", "claude");
    let e = assert_err(h.run(&mcp, &write("a", 1)), "policy", "agent_write_forbidden");
    assert!(e.detail().as_untrusted_str().contains("no agent session is bound"), "{e}");
    h.router.open_branch(&mcp.session, bname("agent/claude-code/1")).unwrap();
    assert_err(h.run(&mcp, &write("a", 1)), "policy", "agent_write_forbidden");
    let request = Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#));
    assert_err(h.run(&mcp, &request), "policy", "agent_write_forbidden");
    assert_eq!(h.calls.load(Ordering::SeqCst), 0, "no handler ran");
    let read = Invocation::new(cid("test.noop_read@1"), json("{}"));
    assert!(matches!(h.run(&mcp, &read).unwrap(), CommandResult::Done { entry: None, .. }));
    assert_eq!(h.seq(), 0);

    // A bound agent session on a router without a branch table, and a bus without one.
    let mut h = harness_with("no-table", Wiring::NoBranchTable);
    let agent = h.agent("Claude Code", "s1");
    let e = assert_err(h.run(&agent, &write("a", 1)), "policy", "agent_write_forbidden");
    assert!(e.detail().as_untrusted_str().contains("no branch table"), "{e}");
    assert_err(h.run(&agent, &request), "policy", "agent_write_forbidden");
    assert_eq!(h.calls.load(Ordering::SeqCst), 0, "no handler ran");
    assert!(matches!(h.run(&agent, &read).unwrap(), CommandResult::Done { entry: None, .. }));
    assert_eq!(h.seq(), 0);
}

// ------------------------------------------------------------------ AC-4

/// AC-4 (error path): `expected_head` set to an older hash gives
/// `conflict/expected_head_mismatch` naming the current head; nothing is journaled, the
/// handler does not run, and the branch is free again for the next writer.
#[test]
fn ac4_an_old_expected_head_is_a_conflict_with_the_current_head() {
    let mut h = harness("ac4");
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let first = entry(h.run(&gui, &write("a", 1)).unwrap());
    let second = entry(h.run(&gui, &write("a", 2)).unwrap());
    let calls = h.calls.load(Ordering::SeqCst);

    let mut inv = write("a", 3);
    inv.expected_head = Some(first);
    let e = assert_err(h.run(&gui, &inv), "conflict", "expected_head_mismatch");
    let detail = e.detail().as_untrusted_str();
    assert!(detail.contains(&format!("current head {second}")), "{detail}");
    assert!(detail.contains(&format!("expected head {first}")), "{detail}");
    assert_eq!((h.seq(), h.head(MAIN)), (2, Some(second)), "nothing journaled");
    assert_eq!(h.calls.load(Ordering::SeqCst), calls, "the handler did not run");
    assert_eq!(h.bus.branch_writers(MAIN), 0, "the ticket was released");

    // The same call with the current head commits.
    inv.expected_head = Some(second);
    let third = entry(h.run(&gui, &inv).unwrap());
    assert_eq!(h.head(MAIN), Some(third));
}

/// REQ-004: the typed guard carries the current head; as a bus error it is
/// `conflict/expected_head_mismatch`. No expectation, or the right one, passes.
#[test]
fn the_expected_head_guard_carries_the_current_head() {
    let (old, cur) = (Digest([1; 32]), Digest([2; 32]));
    let c = check_expected_head("main", Some(old), cur).unwrap_err();
    assert_eq!(c, HeadConflict { branch: "main".into(), expected: old, current: cur });
    let e = BusError::from(c);
    assert_eq!((e.code().to_string().as_str(), e.reason()), ("conflict", "expected_head_mismatch"));
    assert!(e.detail().as_untrusted_str().ends_with(&format!("current head {cur}")));
    assert_eq!(check_expected_head("main", None, cur), Ok(()));
    assert_eq!(check_expected_head("main", Some(cur), cur), Ok(()));
    assert!(check_expected_head("main", Some(old), GENESIS_PREV).is_err());
}

// ------------------------------------------------------------------ AC-5

const WRITERS: usize = 8;
const PER_WRITER: usize = 1_000;

/// AC-5: 8 threads committing 1,000 W2 commands each to one branch, each against a view that
/// reads the branch head when the bus asks (under the branch ticket): every call commits (no
/// `conflict/head_moved` from an interleaved writer), the branch holds exactly 8,000 new
/// entries, the chain verifies with gap-free sequence numbers 1..=8000, and the branch head is
/// the tail.
#[test]
fn ac5_eight_writers_on_one_branch() {
    let mut h = harness("ac5");
    let chans: Vec<TestChannel> = (0..WRITERS)
        .map(|i| channel(&mut h.sessions, ChannelKind::Gui, &format!("gui-w{i}"), &format!("writer{i}")))
        .collect();
    let h = &h;
    let hashes: Vec<Vec<EntryHash>> = std::thread::scope(|s| {
        let joins: Vec<_> = chans
            .iter()
            .enumerate()
            .map(|(i, ch)| {
                s.spawn(move || {
                    let view = h.view(MAIN);
                    let call = Call { sessions: &h.sessions, channel: ch, view: &view, roots: &NoRoots };
                    (0..PER_WRITER)
                        .map(|n| {
                            let inv = write(&format!("w{i}"), i64::try_from(n + 1).unwrap());
                            match h.bus.execute(&call, &inv) {
                                Ok(r) => entry(r),
                                Err(e) => panic!("writer {i}, call {n}: {e} ({})", e.detail().as_untrusted_str()),
                            }
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        joins.into_iter().map(|j| j.join().unwrap()).collect()
    });
    let total = WRITERS * PER_WRITER;
    let distinct: BTreeSet<[u8; 32]> = hashes.iter().flatten().map(|h| h.0).collect();
    assert_eq!(distinct.len(), total);
    assert_eq!(h.calls.load(Ordering::SeqCst), total);
    let tail = RecordJournal::tail(h.journal.as_ref()).unwrap().unwrap();
    assert_eq!(tail.0, u64::try_from(total).unwrap());
    assert_eq!(h.head(MAIN), Some(tail.1));
    let report = h.journal.verify_chain(&VerifyOptions::default()).unwrap();
    assert_eq!(report.failure, None);
    assert_eq!(report.checked.entries, u64::try_from(total).unwrap());
    assert_eq!(h.bus.branch_writers(MAIN), 0);
    assert!(!h.bus.is_poisoned());
}

// ------------------------------------------------------------------ FIFO and lock order

/// REQ-005: waiting writers are served in arrival order (the order they took their tickets).
#[test]
fn branch_tickets_are_served_in_arrival_order() {
    let locks = BranchLocks::new();
    let main = bname(MAIN);
    let first = locks.acquire(&main).unwrap();
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut joins = Vec::new();
    for i in 1..=6u64 {
        let (mine, main, order) = (locks.clone(), main.clone(), Arc::clone(&order));
        joins.push(std::thread::spawn(move || {
            let t = mine.acquire(&main).unwrap();
            order.lock().unwrap().push(i);
            drop(t);
        }));
        // Thread i has taken its ticket before thread i + 1 starts.
        while locks.queued(MAIN) < i + 1 {
            std::thread::yield_now();
        }
    }
    // Another branch is not held by `main`'s ticket.
    drop(locks.acquire(&bname("side")).unwrap());
    assert!(order.lock().unwrap().is_empty(), "nobody ran while the first ticket was held");
    drop(first);
    for j in joins {
        j.join().unwrap();
    }
    assert_eq!(*order.lock().unwrap(), vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(locks.queued(MAIN), 0);
}

/// Lock order (route module docs): the branch ticket is held from route through the handler
/// and commit, the bus commit lock is not. While a writer of `main` waits inside its handler:
/// a second writer of `main` queues behind it and does not reach its handler, and a writer of
/// `side` commits (it takes the bus commit lock, which nothing holds across a handler). Then
/// the first and second commit in arrival order.
#[test]
fn the_branch_ticket_is_held_through_the_handler_and_the_commit_lock_is_not() {
    let mut h = harness("order");
    let a = channel(&mut h.sessions, ChannelKind::Gui, "gui-a", "alice");
    let b = channel(&mut h.sessions, ChannelKind::Gui, "gui-b", "bob");
    let c = channel(&mut h.sessions, ChannelKind::Gui, "gui-c", "carol");
    h.router.open_branch(&c.session, bname("side")).unwrap();
    let h = &h;
    std::thread::scope(|s| {
        let first = s.spawn(|| entry(h.run(&a, &write("block-1", 1)).unwrap()));
        assert_eq!(h.entered(), "block-1");
        let second = s.spawn(|| entry(h.run(&b, &write("block-2", 1)).unwrap()));
        while h.bus.branch_writers(MAIN) < 2 {
            std::thread::yield_now();
        }
        // Another branch commits while `main` is held inside a handler.
        let side = entry(h.run(&c, &write("c", 1)).unwrap());
        assert_eq!(h.head("side"), Some(side));
        assert_eq!(h.head(MAIN), None);
        assert_eq!(h.calls.load(Ordering::SeqCst), 2, "the second writer of main did not reach its handler");
        h.gate.release();
        let one = first.join().unwrap();
        assert_eq!(h.entered(), "block-2");
        let two = second.join().unwrap();
        assert_eq!(h.head(MAIN), Some(two));
        assert_ne!(one, two);
    });
    let report = h.journal.verify_chain(&VerifyOptions::default()).unwrap();
    assert_eq!((report.failure, report.checked.entries), (None, 3));
}

/// No deadlock between the per-branch tickets and the bus commit lock: 6 writers spread over
/// 3 branches, each alternating, all finish (a watchdog fails the test instead of hanging),
/// and every branch ends with its writers' entries.
#[test]
fn writers_on_several_branches_never_deadlock() {
    const PER: usize = 60;
    let mut h = harness("nodead");
    let branches = ["main", "side/a", "side/b"];
    let chans: Vec<TestChannel> =
        (0..6).map(|i| channel(&mut h.sessions, ChannelKind::Gui, &format!("gui-n{i}"), &format!("user{i}"))).collect();
    for (i, ch) in chans.iter().enumerate() {
        h.router.open_branch(&ch.session, bname(branches[i % 3])).unwrap();
    }
    let h = &h;
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::scope(|s| {
        for (i, ch) in chans.iter().enumerate() {
            let done = done_tx.clone();
            s.spawn(move || {
                for n in 0..PER {
                    let inv = write(&format!("u{i}"), i64::try_from(n + 1).unwrap());
                    if let Err(e) = h.run(ch, &inv) {
                        panic!("writer {i}: {e} ({})", e.detail().as_untrusted_str());
                    }
                }
                done.send(i).unwrap();
            });
        }
        for _ in 0..chans.len() {
            done_rx.recv_timeout(Duration::from_secs(600)).expect("a writer is stuck: deadlock");
        }
    });
    assert_eq!(h.seq(), u64::try_from(6 * PER).unwrap());
    let report = h.journal.verify_chain(&VerifyOptions::default()).unwrap();
    assert_eq!(report.failure, None);
    for b in branches {
        assert!(h.head(b).is_some(), "{b}");
        assert_eq!(h.bus.branch_writers(b), 0);
    }
}

// ------------------------------------------------------------------ REQ-001: names and numbers

/// REQ-001: the `<client>` segment of every agent name of the reference table. A name that
/// reduces to nothing names no branch, so no agent session can be bound for it.
#[test]
fn agent_names_reduce_to_the_reference_clients() {
    let f = fixture();
    let rows = arr(&f, "clients");
    assert!(rows.len() >= 20, "the reference table");
    for row in rows {
        let row = as_obj(row);
        let name = st(row, "name");
        let want = match row.get("client") {
            Some(CValue::Str(s)) => Some(s.clone()),
            Some(CValue::Null) => None,
            other => panic!("client is {other:?}"),
        };
        assert_eq!(client_of(name), want, "{name:?}");
        match &want {
            Some(c) => {
                assert!(!c.is_empty() && c.len() <= MAX_CLIENT_BYTES, "{c:?}");
                assert!(c.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'), "{c:?}");
                // Every client names a branch, and the reduction is stable.
                bname(&format!("agent/{c}/1"));
                assert_eq!(client_of(c).as_deref(), Some(c.as_str()));
                assert_eq!(AgentSession::new(name, "s1").unwrap().client(), c);
            }
            None => {
                assert_err(AgentSession::new(name, "s1"), "validation", "bad_branch_name");
            }
        }
    }
    // The session ID is the one a co-editing opt-in names: a journal session ID.
    assert_eq!(AgentSession::new("Claude Code", "0190a6f2-7c1e").unwrap().session_id().as_str(), "0190a6f2-7c1e");
    assert_err(AgentSession::new("Claude Code", "has space"), "validation", "schema");
    assert_err(AgentSession::new("Claude Code", ""), "validation", "schema");
}

/// REQ-001: the next `<n>` of a client for every table of the reference: the highest existing
/// number plus 1; names that are not exactly `agent/<client>/<n>` do not count; `None` when
/// the numbers are exhausted.
#[test]
fn agent_branch_numbers_follow_the_reference() {
    let f = fixture();
    let rows = arr(&f, "numbering");
    assert!(rows.len() >= 10, "the reference table");
    for row in rows {
        let row = as_obj(row);
        let mut table = Branches::genesis(tdigest(GENESIS_PREV));
        for name in arr(row, "existing").iter().map(as_str).filter(|n| *n != MAIN) {
            let origin = EntryOrigin {
                kind: PrincipalKind::Agent,
                command: "test.write".into(),
                major: 1,
                class: SideEffect::W2,
                branch: name.into(),
                source: EventSource::BusRoute,
                human_assertion: None,
            };
            table.apply(&origin, &BranchEvent::Created { name: bname(name), from: tdigest(GENESIS_PREV) }).unwrap();
        }
        let want = match row.get("next") {
            Some(CValue::Str(n)) => Some(n.parse::<u64>().unwrap()),
            Some(CValue::Null) => None,
            other => panic!("next is {other:?}"),
        };
        assert_eq!(next_agent_number(&table, st(row, "client")), want, "{:?}", row.get("existing"));
    }
}

// ------------------------------------------------------------------ AC-1

/// AC-1: on the fixture project (`main` with 3 entries), an MCP agent session named
/// `Claude Code` commits a W2 test command: branch `agent/claude-code/1` exists, forked from
/// `main`'s head, and holds the entry; `main` is unchanged. The entry records its
/// `BranchCreated` as the route stage's. The session's next commit goes to the same branch;
/// a second session of the same agent gets `agent/claude-code/2`.
#[test]
fn ac1_an_agent_commit_goes_to_its_own_branch_created_from_the_working_head() {
    let f = fixture();
    let agent = obj(&f, "agent");
    let sessions: Vec<&str> = arr(agent, "sessions").iter().map(as_str).collect();
    let names: Vec<&str> = arr(agent, "branches").iter().map(as_str).collect();
    assert_eq!(names, ["agent/claude-code/1", "agent/claude-code/2"], "AC-1 names the branches");
    let mut h = harness("ac1");
    let main_head = h.build_main(&f);
    let a1 = h.agent(st(agent, "name"), sessions[0]);
    assert_eq!(h.router.agent_of(&a1.session).unwrap().unwrap().client(), st(agent, "client"));
    assert_eq!(h.router.agent_branch_of(&a1.session).unwrap(), None);
    let call = call_of(obj(agent, "call"));

    // A dry run reports the events a real run would commit, the route stage's included, and
    // creates nothing.
    let mut dry = call.clone();
    dry.dry_run = true;
    let CommandResult::DryRun { events } = h.run(&a1, &dry).unwrap() else { panic!("a dry run") };
    assert_eq!(types(&events), ["TestWritten", "BranchCreated"]);
    assert!(h.branches.branches().unwrap().get(names[0]).is_none());
    assert_eq!((h.seq(), h.router.agent_branch_of(&a1.session).unwrap()), (3, None));

    let CommandResult::Done { entry: Some(e1), events, .. } = h.run(&a1, &call).unwrap() else {
        panic!("the agent's commit ran")
    };
    assert_eq!(types(&events), ["TestWritten", "BranchCreated"]);
    assert_eq!(events[1].body(), &BranchEvent::Created { name: bname(names[0]), from: tdigest(main_head) }.body());
    let table = h.branches.branches().unwrap();
    let branch = table.get(names[0]).expect("the agent branch exists");
    assert_eq!(branch.created_from, Some(tdigest(main_head)), "forked from main's head");
    assert_eq!(h.head(names[0]), Some(e1), "the branch holds the entry");
    assert_eq!((h.head(MAIN), h.headers(MAIN).len()), (Some(main_head), 3), "main is unchanged");
    assert_eq!(h.seq(), 4);
    assert_eq!(h.router.agent_branch_of(&a1.session).unwrap(), Some(bname(names[0])));
    // The entry: on the agent branch, on top of main's head, by the agent, and its
    // `BranchCreated` recorded as added by the route stage (schema version 2).
    let header = h.header(names[0], e1);
    assert_eq!(header.logical_parent, Some(main_head));
    assert_eq!(header.principal.kind, PrincipalKind::Agent);
    assert_eq!(header.ai_assistance, AiAssistance::Executed);
    assert!(!header.agent_coedited);
    assert_eq!(header.schema_version(), SCHEMA_V2);
    assert_eq!(header.event_sources(2).unwrap(), [EventSource::Handler, EventSource::BusRoute]);

    // The session's next commit: the same branch, nothing created, an ordinary entry.
    let CommandResult::Done { entry: Some(e2), events, .. } = h.run_at(&a1, names[0], &write("agent", 5)).unwrap()
    else {
        panic!("the second commit ran")
    };
    assert_eq!(types(&events), ["TestWritten"]);
    assert_eq!(h.head(names[0]), Some(e2));
    let header = h.header(names[0], e2);
    assert_eq!((header.logical_parent, header.schema_version()), (Some(e1), SCHEMA_V1));
    // Its view must be at its own branch's head, not at main's.
    assert_err(h.run(&a1, &write("agent", 6)), "conflict", "head_moved");

    // A second session of the same agent gets the next number, also forked from main's head.
    let a2 = h.agent(st(agent, "name"), sessions[1]);
    let e3 = entry(h.run(&a2, &call).unwrap());
    assert_eq!(h.head(names[1]), Some(e3));
    let table = h.branches.branches().unwrap();
    assert_eq!(table.get(names[1]).unwrap().created_from, Some(tdigest(main_head)));
    let listed: Vec<&str> = table.list().iter().map(|b| b.name.as_str()).collect();
    assert_eq!(listed, [names[0], names[1], MAIN]);
    assert_eq!((h.head(names[0]), h.headers(names[0]).len()), (Some(e2), 2), "the first session's branch");
    assert_eq!((h.head(MAIN), h.headers(MAIN).len()), (Some(main_head), 3), "main is still unchanged");
    assert!(h.journal.verify_chain(&VerifyOptions::default()).unwrap().ok());

    // An agent's read names its own branch and commits nothing.
    let read = Invocation::new(cid("test.noop_read@1"), json("{}"));
    assert!(matches!(h.run(&a1, &read).unwrap(), CommandResult::Done { entry: None, .. }));
    assert_eq!(h.seq(), 6);
}

/// REQ-001: a pending request is an entry like any other, so an agent session whose first
/// commit is a filing gets its branch from that filing: the `request.file_request@1` entry
/// carries the `BranchCreated` of the route stage after its own event.
#[test]
fn an_agents_first_filing_creates_its_branch() {
    let f = fixture();
    let mut h = harness("filing");
    let main_head = h.build_main(&f);
    let agent = h.agent("Claude Code", "s1");
    let request = Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#));

    // A dry run files nothing and creates nothing.
    let mut dry = request.clone();
    dry.dry_run = true;
    assert_eq!(h.run(&agent, &dry).unwrap(), CommandResult::WouldFile { command: cid("test.request@1") });
    assert_eq!(h.seq(), 3);
    assert!(h.branches.branches().unwrap().get("agent/claude-code/1").is_none());

    let CommandResult::Pending { entry, .. } = h.run(&agent, &request).unwrap() else { panic!("a request was filed") };
    assert_eq!(h.head("agent/claude-code/1"), Some(entry));
    assert_eq!(h.head(MAIN), Some(main_head));
    assert_eq!(h.calls.load(Ordering::SeqCst), 3, "the command of a filed request does not run");
    let header = h.header("agent/claude-code/1", entry);
    assert_eq!(header.logical_parent, Some(main_head));
    assert_eq!(header.event_sources(2).unwrap(), [EventSource::Handler, EventSource::BusRoute]);
    let table = h.branches.branches().unwrap();
    assert_eq!(table.get("agent/claude-code/1").unwrap().created_from, Some(tdigest(main_head)));
    assert_eq!(h.router.agent_branch_of(&agent.session).unwrap(), Some(bname("agent/claude-code/1")));
}

/// REQ-001: a first commit that fails leaves no branch and no binding, so the number is not
/// used up: the next session gets it, and the first session the one after.
#[test]
fn a_failed_first_commit_creates_no_branch() {
    let f = fixture();
    let mut h = harness("failed-first");
    h.build_main(&f);
    let a = h.agent("Claude Code", "s1");
    let b = h.agent("Claude Code", "s2");

    let mut stale = write("a", 1);
    stale.expected_head = Some(Digest([9; 32]));
    assert_err(h.run(&a, &stale), "conflict", "expected_head_mismatch");
    // A view that is not at the head the branch would be forked from.
    assert_err(h.run_at(&a, "elsewhere", &write("a", 1)), "conflict", "head_moved");
    assert!(h.branches.branches().unwrap().get("agent/claude-code/1").is_none());
    assert_eq!(h.router.agent_branch_of(&a.session).unwrap(), None);
    assert_eq!((h.seq(), h.bus.branch_writers("agent/claude-code/1")), (3, 0));

    entry(h.run(&b, &write("b", 1)).unwrap());
    assert_eq!(h.router.agent_branch_of(&b.session).unwrap(), Some(bname("agent/claude-code/1")));
    entry(h.run(&a, &write("a", 1)).unwrap());
    assert_eq!(h.router.agent_branch_of(&a.session).unwrap(), Some(bname("agent/claude-code/2")));
}

/// REQ-001 under contention: six sessions of one agent commit for the first time at once.
/// Each gets a branch of its own, the numbers are 1..=6 with none skipped or shared, and no
/// call fails (a session that lost its number while waiting is routed again).
#[test]
fn sessions_of_one_agent_racing_for_their_first_commit_get_distinct_branches() {
    const SESSIONS: usize = 6;
    let f = fixture();
    let mut h = harness("race");
    let main_head = h.build_main(&f);
    let agents: Vec<TestChannel> = (0..SESSIONS).map(|i| h.agent("Claude Code", &format!("s{i}"))).collect();
    let start = Barrier::new(SESSIONS);
    let (h, start) = (&h, &start);
    let entries: Vec<EntryHash> = std::thread::scope(|s| {
        let joins: Vec<_> = agents
            .iter()
            .enumerate()
            .map(|(i, ch)| {
                s.spawn(move || {
                    start.wait();
                    entry(h.run(ch, &write(&format!("s{i}"), 1)).unwrap())
                })
            })
            .collect();
        joins.into_iter().map(|j| j.join().unwrap()).collect()
    });
    let mut owned: Vec<String> =
        agents.iter().map(|ch| h.router.agent_branch_of(&ch.session).unwrap().unwrap().to_string()).collect();
    for (ch, e) in agents.iter().zip(&entries) {
        let branch = h.router.agent_branch_of(&ch.session).unwrap().unwrap();
        assert_eq!(h.head(branch.as_str()), Some(*e), "each session's entry is on its own branch");
        assert_eq!(h.header(branch.as_str(), *e).logical_parent, Some(main_head));
    }
    owned.sort();
    let want: Vec<String> = (1..=SESSIONS).map(|n| format!("agent/claude-code/{n}")).collect();
    assert_eq!(owned, want);
    assert_eq!(h.seq(), 3 + SESSIONS as u64);
    assert!(h.journal.verify_chain(&VerifyOptions::default()).unwrap().ok());
}

// ------------------------------------------------------------------ AC-2

/// AC-2: with a human's opt-in recorded for `main` and the agent session, the agent's commit
/// is on `main` with `agent_coedited: true` and no agent branch is created. The opt-in names
/// one session: another session of the same agent still gets its own branch. Once revoked,
/// the session is routed to its own branch again.
#[test]
fn ac2_a_recorded_opt_in_routes_the_agent_to_the_branch_co_edited() {
    let f = fixture();
    let mut h = harness("ac2");
    h.build_main(&f);
    let human = h.human_cli("bob");
    let opted = h.agent("Claude Code", "s-opted");
    let other = h.agent("Claude Code", "s-other");

    let opt_in = h.set_coediting(&human, MAIN, "s-opted", true);
    assert_eq!(h.head(MAIN), Some(opt_in));
    assert!(h.branches.coedits(&bname(MAIN), &sid("s-opted")).unwrap());
    assert!(!h.branches.coedits(&bname(MAIN), &sid("s-other")).unwrap());

    let e = entry(h.run(&opted, &write("co", 1)).unwrap());
    assert_eq!(h.head(MAIN), Some(e), "the entry is on main");
    let header = h.header(MAIN, e);
    assert!(header.agent_coedited);
    assert_eq!(header.schema_version(), SCHEMA_V2);
    assert_eq!(header.principal.kind, PrincipalKind::Agent);
    assert_eq!(header.logical_parent, Some(opt_in));
    assert_eq!(header.event_sources(1).unwrap(), [EventSource::Handler]);
    assert_eq!(h.router.agent_branch_of(&opted.session).unwrap(), None, "no agent branch was created");
    // A person's entry on the same branch is not flagged.
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let by_person = entry(h.run(&gui, &write("p", 1)).unwrap());
    assert!(!h.header(MAIN, by_person).agent_coedited);

    // The other session of the same agent is not opted in: its own branch.
    let o = entry(h.run(&other, &write("own", 1)).unwrap());
    assert_eq!(h.head("agent/claude-code/1"), Some(o));
    assert!(!h.header("agent/claude-code/1", o).agent_coedited);
    assert_eq!(h.head(MAIN), Some(by_person));

    // An agent's request under the opt-in is filed on main, co-edited too.
    let request = Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#));
    let CommandResult::Pending { entry: filed, .. } = h.run(&opted, &request).unwrap() else { panic!("filed") };
    assert_eq!(h.head(MAIN), Some(filed));
    assert!(h.header(MAIN, filed).agent_coedited);

    // Revoked: the session's next commit creates and uses its own branch.
    let revoked = h.set_coediting(&human, MAIN, "s-opted", false);
    assert!(!h.branches.coedits(&bname(MAIN), &sid("s-opted")).unwrap());
    let own = entry(h.run(&opted, &write("own", 2)).unwrap());
    assert_eq!(h.head("agent/claude-code/2"), Some(own));
    assert_eq!(h.header("agent/claude-code/2", own).logical_parent, Some(revoked));
    assert_eq!(h.head(MAIN), Some(revoked), "main is no longer written by the agent");
    assert!(h.journal.verify_chain(&VerifyOptions::default()).unwrap().ok());
}

fn sid(s: &str) -> fid_journal::branch::SessionId {
    fid_journal::branch::SessionId::parse(s).unwrap()
}

/// REQ-002 (error path): the opt-in is recorded by a human only. A script calling
/// `journal.set_branch_coediting@1` is refused, nothing is recorded, and the agent keeps
/// being routed to its own branch.
#[test]
fn only_a_human_records_an_opt_in() {
    let f = fixture();
    let mut h = harness("opt-in-human-only");
    let main_head = h.build_main(&f);
    let script = channel(&mut h.sessions, ChannelKind::Cli, "cli-carol", "carol");
    let params = json(r#"{"branch":"main","agent_session":"s1","allow":true}"#);
    let e = h.run(&script, &Invocation::new(cid("journal.set_branch_coediting@1"), params)).unwrap_err();
    assert_eq!(e.code().to_string(), "policy", "{e}");
    assert_eq!(h.head(MAIN), Some(main_head));
    let agent = h.agent("Claude Code", "s1");
    let own = entry(h.run(&agent, &write("own", 1)).unwrap());
    assert_eq!(h.head("agent/claude-code/1"), Some(own));
    assert_eq!(h.head(MAIN), Some(main_head));
}

// ------------------------------------------------------------------ the bus's own checks

/// A router that sends every commit to a fixed target of its choosing.
struct Forged(RouteTarget);

impl Router for Forged {
    fn branch(
        &self,
        _p: &fid_bus::principal::Principal,
        _c: &dyn Channel,
        _d: &CommandDef,
    ) -> Result<String, BusError> {
        Ok(self.0.branch.as_str().to_string())
    }
    fn request_branch(&self, _p: &fid_bus::principal::Principal, _c: &dyn Channel) -> Result<String, BusError> {
        Ok(self.0.branch.as_str().to_string())
    }
    fn route(
        &self,
        _p: &fid_bus::principal::Principal,
        _c: &dyn Channel,
        _d: &CommandDef,
    ) -> Result<RouteTarget, BusError> {
        Ok(self.0.clone())
    }
    fn request_route(&self, _p: &fid_bus::principal::Principal, _c: &dyn Channel) -> Result<RouteTarget, BusError> {
        Ok(self.0.clone())
    }
}

fn forged(branch: &str, coedited: bool, agent: Option<AgentSession>, create: Option<(&str, u64)>) -> Wiring {
    let create =
        create.map(|(client, n)| fid_bus::route::AgentBranch { client: client.into(), n, source: bname(MAIN) });
    Wiring::Router(Arc::new(Forged(RouteTarget { branch: bname(branch), coedited, agent, create })))
}

/// The bus checks every target itself, whatever the router returns (CONSTITUTION §3,
/// REQ-002): an agent reaches a non-agent branch only with an opt-in recorded in the bus's
/// own branch table for the session the router names, an `agent/` branch only if it exists or
/// is the one the commit creates, and a person's commit is never co-edited nor creates an
/// agent branch. Each refusal is at the route stage: no handler runs, nothing is appended.
#[test]
fn the_bus_checks_what_the_router_returns() {
    let session = || Some(AgentSession::new("Claude Code", "s1").unwrap());
    let request = Invocation::new(cid("test.request@1"), json(r#"{"target":"a","count":1}"#));
    // (wiring, code, reason) for an agent's commit and request.
    let agent_cases = [
        // "Co-edited" main without any recorded opt-in, with and without a named session.
        (forged(MAIN, true, session(), None), "policy", "agent_write_forbidden"),
        (forged(MAIN, true, None, None), "policy", "agent_write_forbidden"),
        // Main, not even claimed to be co-edited.
        (forged(MAIN, false, session(), None), "policy", "agent_write_forbidden"),
        // An agent branch that does not exist and is not being created.
        (forged("agent/ghost/9", false, session(), None), "policy", "agent_write_forbidden"),
        // A plan that does not name the routed branch, and a plan on a non-agent branch.
        (forged("agent/claude-code/1", false, session(), Some(("other", 1))), "internal", "invariant_violated"),
        (forged(MAIN, true, session(), Some(("claude-code", 1))), "policy", "agent_write_forbidden"),
        // A co-edited agent branch.
        (forged("agent/claude-code/1", true, session(), Some(("claude-code", 1))), "internal", "invariant_violated"),
    ];
    for (i, (wiring, code, reason)) in agent_cases.into_iter().enumerate() {
        let mut h = harness_with(&format!("forged-{i}"), wiring);
        let mcp = channel(&mut h.sessions, ChannelKind::Mcp, "mcp-claude", "claude");
        assert_err(h.run(&mcp, &write("a", 1)), code, reason);
        assert_err(h.run(&mcp, &request), code, reason);
        assert_eq!((h.calls.load(Ordering::SeqCst), h.seq()), (0, 0), "case {i}");
    }
    // A plan whose client is not a client name: one that names no branch at all, and one that
    // names a branch but which the journal's planner refuses (it builds the name itself).
    for (i, (branch, client)) in [("agent/claude/1", "Claude"), ("agent/a/b/1", "a/b")].into_iter().enumerate() {
        let wiring = forged(branch, false, session(), Some((client, 1)));
        let mut h = harness_with(&format!("forged-client-{i}"), wiring);
        let mcp = channel(&mut h.sessions, ChannelKind::Mcp, "mcp-claude", "claude");
        assert_err(h.run(&mcp, &write("a", 1)), "validation", "bad_branch_name");
        assert_eq!((h.calls.load(Ordering::SeqCst), h.seq(), h.bus.branch_writers(branch)), (0, 0, 0), "{client}");
        assert!(h.branches.branches().unwrap().get(branch).is_none());
    }

    // A person is never co-edited and never creates an agent branch.
    for (i, wiring) in
        [forged(MAIN, true, None, None), forged("agent/claude-code/1", false, None, Some(("claude-code", 1)))]
            .into_iter()
            .enumerate()
    {
        let mut h = harness_with(&format!("forged-person-{i}"), wiring);
        let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
        assert_err(h.run(&gui, &write("a", 1)), "internal", "invariant_violated");
        assert_eq!((h.calls.load(Ordering::SeqCst), h.seq()), (0, 0));
    }

    // With an opt-in for s1 already in the bus's branch table, the forged co-edit is accepted
    // for s1 and still refused for another session.
    for (id, ok) in [("s1", true), ("s2", false)] {
        let origin = EntryOrigin {
            kind: PrincipalKind::Human,
            command: SET_BRANCH_COEDITING.into(),
            major: 1,
            class: SideEffect::W2,
            branch: MAIN.into(),
            source: EventSource::Handler,
            human_assertion: None,
        };
        let mut table = Branches::genesis(tdigest(GENESIS_PREV));
        let event = plan_coediting(&table, Actor::Human, MAIN, "s1", true).unwrap().unwrap();
        table.apply(&origin, &event).unwrap();
        let agent = Some(AgentSession::new("Claude Code", id).unwrap());
        let mut h = harness_with_table(&format!("forged-opted-{id}"), forged(MAIN, true, agent, None), table);
        let mcp = channel(&mut h.sessions, ChannelKind::Mcp, "mcp-claude", "claude");
        if ok {
            let e = entry(h.run(&mcp, &write("a", 1)).unwrap());
            assert!(h.header(MAIN, e).agent_coedited);
        } else {
            assert_err(h.run(&mcp, &write("a", 1)), "policy", "agent_write_forbidden");
            assert_eq!(h.seq(), 0);
        }
    }
}

/// An agent session is bound once: binding the same agent session again changes nothing,
/// another one is refused, and closing the session forgets it.
#[test]
fn an_agent_session_is_bound_once() {
    let mut h = harness("bind");
    let ch = h.agent("Claude Code", "s1");
    h.router.bind_agent(&ch.session, AgentSession::new("Claude  Code", "s1").unwrap()).unwrap();
    assert_err(
        h.router.bind_agent(&ch.session, AgentSession::new("Claude Code", "s2").unwrap()),
        "internal",
        "invariant_violated",
    );
    assert_err(
        h.router.bind_agent(&ch.session, AgentSession::new("Other", "s1").unwrap()),
        "internal",
        "invariant_violated",
    );
    assert_eq!(h.router.agent_of(&ch.session).unwrap().unwrap().client(), "claude-code");
    h.router.close_session(&ch.session).unwrap();
    assert_eq!(h.router.agent_of(&ch.session).unwrap(), None);
    assert_err(h.run(&ch, &write("a", 1)), "policy", "agent_write_forbidden");
    // A second branch table on one bus is refused.
    let extra = Arc::new(BranchTable::new(Branches::genesis(tdigest(GENESIS_PREV))));
    assert_err(h.bus.attach_branches(extra), "internal", "invariant_violated");
}

// ------------------------------------------------------------------ AC-6

/// AC-6: a command with key `k1` is committed once; retried with the same arguments, the
/// original entry hash, events and result are returned, the entry count is unchanged and the
/// handler does not run again, also when the retry still carries the `expected_head` and the
/// view of the first attempt. (Error path) with other arguments, or as another command, it
/// is `idempotency_mismatch` and nothing is committed. The stored record holds the arguments
/// digest and the reply the independent reference states.
#[test]
fn ac6_a_retry_with_the_same_key_returns_the_original_entry() {
    let f = fixture();
    let keyed_fx = obj(&f, "keyed");
    let key = st(keyed_fx, "key");
    let mut h = harness("ac6");
    let before = h.build_main(&f);
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let mut call = keyed(call_of(obj(keyed_fx, "call")), key);
    call.expected_head = Some(before);

    let first = h.run(&gui, &call).unwrap();
    let CommandResult::Done { entry: Some(e), events, result, activity: None } = &first else { panic!("committed") };
    assert_eq!(types(events), ["TestWritten"]);
    assert_eq!((h.seq(), h.head(MAIN), h.calls.load(Ordering::SeqCst)), (4, Some(*e), 4));

    // The retry: the same call, `expected_head` and all; then against the stale view too.
    assert_eq!(h.run(&gui, &call).unwrap(), first);
    let stale = View(before);
    let again =
        h.bus.execute(&Call { sessions: &h.sessions, channel: &gui, view: &stale, roots: &NoRoots }, &call).unwrap();
    assert_eq!(again, first);
    assert_eq!((h.seq(), h.head(MAIN), h.calls.load(Ordering::SeqCst)), (4, Some(*e), 4), "nothing ran or committed");
    assert_eq!(result, &None);

    // The record is the reference's: its arguments digest and its reply.
    let record = h.journal.idempotent(&bname(MAIN), &IdempotencyKey::parse(key).unwrap()).unwrap().unwrap();
    assert_eq!(record.entry, *e);
    let stored = record.record.unwrap();
    let args = as_obj(&arr(&f, "args")[0]);
    assert_eq!(stored.args_digest.to_string(), st(args, "digest"));
    assert_eq!(&stored.reply, obj(&f, "replies").get("done").unwrap());
    assert_eq!(args_digest(&call.command, &call.params, None).unwrap().to_string(), st(args, "digest"));
    // The key leaves the entry as it would be without one: an ordinary version 1 entry with
    // no output; the record is beside it.
    let header = h.header(MAIN, *e);
    let fid_journal::HeaderBody::Command(c) = &header.body else { panic!("a command entry") };
    assert!(c.outputs.is_empty() && c.inputs.is_empty());
    assert_eq!(header.schema_version(), SCHEMA_V1);

    // (Error path) other arguments, and another command, with the same key.
    let other = keyed(call_of(obj(keyed_fx, "other")), key);
    let err = assert_err(h.run(&gui, &other), "idempotency_mismatch", "args_digest_differs");
    assert!(err.detail().as_untrusted_str().contains(&e.to_string()), "{err}");
    let other_command = keyed(Invocation::new(cid("test.request@1"), call.params.clone()), key);
    assert_err(h.run(&gui, &other_command), "idempotency_mismatch", "args_digest_differs");
    assert_eq!((h.seq(), h.calls.load(Ordering::SeqCst)), (4, 4), "nothing ran or committed");

    // A dry run commits nothing: with a committed key it reports no events to commit, with
    // other arguments the same refusal, and with a new key the events of a real run, which a
    // real call with that key then commits.
    let mut dry = call.clone();
    dry.dry_run = true;
    assert_eq!(h.run(&gui, &dry).unwrap(), CommandResult::DryRun { events: Vec::new() });
    let mut dry_other = other.clone();
    dry_other.dry_run = true;
    assert_err(h.run(&gui, &dry_other), "idempotency_mismatch", "args_digest_differs");
    let mut fresh = keyed(write("fresh", 1), "k2");
    fresh.dry_run = true;
    let CommandResult::DryRun { events } = h.run(&gui, &fresh).unwrap() else { panic!("a dry run") };
    assert_eq!(types(&events), ["TestWritten"]);
    assert_eq!(h.seq(), 4);
    fresh.dry_run = false;
    let committed = entry(h.run(&gui, &fresh).unwrap());
    assert_eq!((h.seq(), h.head(MAIN)), (5, Some(committed)));

    // A key that is not a key is refused before anything runs; a read carries no key.
    for bad in ["", "k 1", "-k", "k/1", &"k".repeat(129)] {
        assert_err(h.run(&gui, &keyed(write("a", 1), bad)), "validation", "schema");
    }
    let read = keyed(Invocation::new(cid("test.noop_read@1"), json("{}")), "k9");
    assert_err(h.run(&gui, &read), "validation", "schema");
    assert_eq!(h.seq(), 5);
    assert!(h.journal.verify_chain(&VerifyOptions::default()).unwrap().ok());
}

/// A fixed view head (a caller whose state predates its own commit).
struct View(Digest);

impl StateView for View {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> Digest {
        self.0
    }
    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

/// REQ-006: keys are per branch. The same key with the same arguments on another branch is
/// another commit, and each branch answers its own retries.
#[test]
fn idempotency_keys_are_per_branch() {
    let mut h = harness("per-branch");
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let script = channel(&mut h.sessions, ChannelKind::Cli, "cli-carol", "carol");
    h.router.open_branch(&script.session, bname("scratch/carol")).unwrap();
    let call = keyed(write("k", 7), "k1");
    let on_main = entry(h.run(&gui, &call).unwrap());
    let on_scratch = entry(h.run(&script, &call).unwrap());
    assert_ne!(on_main, on_scratch);
    assert_eq!((h.seq(), h.calls.load(Ordering::SeqCst)), (2, 2));
    assert_eq!(entry(h.run(&gui, &call).unwrap()), on_main);
    assert_eq!(entry(h.run(&script, &call).unwrap()), on_scratch);
    assert_eq!((h.seq(), h.calls.load(Ordering::SeqCst)), (2, 2));
    // A key is not bound to who used it: another person retrying it on main gets the entry.
    let other = channel(&mut h.sessions, ChannelKind::Gui, "gui-dave", "dave");
    assert_eq!(entry(h.run(&other, &call).unwrap()), on_main);
}

/// REQ-006 for a pending request: a keyed filing is answered, on retry, with the original
/// request ID and entry and files nothing again; an agent's keyed first commit creates its
/// branch and records the key on it. Approving a request is another call: the key of the
/// filing does not answer it.
#[test]
fn a_keyed_filing_is_answered_with_the_original_request() {
    let f = fixture();
    let mut h = harness("keyed-filing");
    h.build_main(&f);
    let agent = h.agent("Claude Code", "s1");
    let request = keyed(Invocation::new(cid("test.request@1"), json(r#"{"target":"k","count":7}"#)), "k1");

    let first = h.run(&agent, &request).unwrap();
    let CommandResult::Pending { request_id, entry: filed } = first else { panic!("a request was filed") };
    assert_eq!(h.head("agent/claude-code/1"), Some(filed));
    assert_eq!(h.seq(), 4);
    // The retry, from the agent's own branch: the same request, nothing filed again.
    let again = h.run_at(&agent, "agent/claude-code/1", &request).unwrap();
    assert_eq!(again, CommandResult::Pending { request_id, entry: filed });
    // And with the view of the first attempt (main's head), which its own commit left behind.
    assert_eq!(h.run(&agent, &request).unwrap(), CommandResult::Pending { request_id, entry: filed });
    assert_eq!((h.seq(), h.calls.load(Ordering::SeqCst)), (4, 3), "nothing filed or run");
    let other = keyed(Invocation::new(cid("test.request@1"), json(r#"{"target":"k","count":8}"#)), "k1");
    assert_err(h.run_at(&agent, "agent/claude-code/1", &other), "idempotency_mismatch", "args_digest_differs");

    // The record's reply is a pending reply naming the request.
    let hit = h.journal.idempotent(&bname("agent/claude-code/1"), &IdempotencyKey::parse("k1").unwrap()).unwrap();
    let stored = hit.unwrap().record.unwrap();
    assert_eq!(Reply::from_value(&stored.reply).unwrap(), Reply::Pending { request_id });
    let args = as_obj(&arr(&f, "args")[2]);
    assert_eq!(stored.args_digest.to_string(), st(args, "digest"));
    // An approval is another call: its arguments digest holds the request it approves.
    let approving = args_digest(&request.command, &request.params, Some(&request_id)).unwrap();
    assert_ne!(approving, stored.args_digest);
}

/// The reply documents of the reference decode and encode to the same values, and anything
/// else is refused.
#[test]
fn stored_replies_follow_the_reference() {
    let f = fixture();
    let replies = obj(&f, "replies");
    for kind in ["done", "pending"] {
        let doc = replies.get(kind).unwrap();
        let reply = Reply::from_value(doc).unwrap();
        assert_eq!(&reply.to_value(), doc, "{kind}");
        match (kind, &reply) {
            ("done", Reply::Done { result: None, events }) => assert_eq!(types(events), ["TestWritten"]),
            ("pending", Reply::Pending { request_id }) => {
                assert_eq!(request_id.to_string(), st(as_obj(doc), "request_id"));
            }
            other => panic!("{other:?}"),
        }
    }
    // A result is kept as it is.
    let with_result = Reply::Done { result: Some(json(r#"{"n":1}"#)), events: Vec::new() };
    assert_eq!(Reply::from_value(&with_result.to_value()).unwrap(), with_result);
    for bad in [
        r#"{}"#,
        r#"[]"#,
        r#"{"kind":"done"}"#,
        r#"{"kind":"done","events":[],"result":null,"extra":1}"#,
        r#"{"kind":"done","events":[{"type":"TestWritten"}],"result":null}"#,
        r#"{"kind":"pending","request_id":"not-a-uuid"}"#,
        r#"{"kind":"pending","request_id":"01900000-0000-7000-8000-000000000001","events":[]}"#,
        r#"{"kind":"other","request_id":"01900000-0000-7000-8000-000000000001"}"#,
    ] {
        assert_err(Reply::from_value(&json(bad)), "internal", "invariant_violated");
    }
    // The arguments digests of the reference, including an approval's.
    for row in arr(&f, "args") {
        let row = as_obj(row);
        let approval = match row.get("approval_of") {
            Some(CValue::Str(id)) => Some(RequestId::parse(id).unwrap()),
            Some(CValue::Null) => None,
            other => panic!("approval_of is {other:?}"),
        };
        let got = args_digest(&cid(st(row, "command")), row.get("params").unwrap(), approval.as_ref()).unwrap();
        assert_eq!(got.to_string(), st(row, "digest"), "{}", st(row, "canonical"));
    }
}

// ------------------------------------------------------------------ AC-7

/// AC-7 (error path): a crash injected after the entry append but before the call returns (a
/// COMMIT that wrote and then reported an error). The call fails and the bus is poisoned;
/// when the project reopens and the retry arrives, the original entry and reply are
/// returned and nothing is committed again: the record and the entry were one transaction.
#[test]
fn ac7_a_retry_after_a_crash_behind_the_append_gets_the_original_result() {
    let mut h = harness("ac7");
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let call = keyed(write("k", 7), "k1");
    h.journal.set_fault_hook(Some(Arc::new(|p| p != CrashPoint::Committed)));
    assert_err(h.run(&gui, &call), "internal", "journal_unavailable");
    assert!(h.bus.is_poisoned());
    assert_eq!(h.calls.load(Ordering::SeqCst), 1);
    // The running process cannot answer the retry: it does not know what landed.
    assert_err(h.run(&gui, &call), "internal", "journal_unavailable");
    drop(gui);

    let mut h = reopen(h.close());
    let tail = h.head(MAIN).expect("the entry landed");
    assert_eq!(h.seq(), 1);
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let CommandResult::Done { entry, events, result, activity } = h.run(&gui, &call).unwrap() else {
        panic!("the retry is answered")
    };
    assert_eq!((entry, result, activity), (Some(tail), None, None));
    assert_eq!(types(&events), ["TestWritten"]);
    assert_eq!(events[0].body(), &json(r#"{"count":7,"target":"k"}"#));
    assert_eq!((h.seq(), h.calls.load(Ordering::SeqCst)), (1, 0), "nothing committed or run again");
    assert_err(h.run(&gui, &keyed(write("k", 8), "k1")), "idempotency_mismatch", "args_digest_differs");
    assert!(h.journal.verify_chain(&VerifyOptions::default()).unwrap().ok());
}

/// AC-7, the other half of "atomic": a crash before the COMMIT leaves neither the entry nor
/// the record, so the retry after the reopen commits, once.
#[test]
fn ac7_a_retry_after_a_crash_before_the_commit_commits_once() {
    let mut h = harness("ac7-before");
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let call = keyed(write("k", 7), "k1");
    h.journal.set_fault_hook(Some(Arc::new(|p| p != CrashPoint::BeforeCommit)));
    assert_err(h.run(&gui, &call), "internal", "journal_unavailable");
    drop(gui);

    let mut h = reopen(h.close());
    assert_eq!((h.seq(), h.head(MAIN)), (0, None));
    let gui = channel(&mut h.sessions, ChannelKind::Gui, "gui-alice", "alice");
    let e = entry(h.run(&gui, &call).unwrap());
    assert_eq!((h.seq(), h.head(MAIN), h.calls.load(Ordering::SeqCst)), (1, Some(e), 1));
    assert_eq!(entry(h.run(&gui, &call).unwrap()), e);
    assert_eq!((h.seq(), h.calls.load(Ordering::SeqCst)), (1, 1));
}
