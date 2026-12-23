//! Acceptance criteria of spec node CORE.BUS.ROUTE (AC-1 .. AC-7): agent branch routing
//! (`agent/<client>/<n>`), human co-editing opt-in (`agent_coedited`), non-agent open-branch
//! routing, `expected_head` optimistic concurrency conflict, per-branch FIFO writer locks,
//! per-branch idempotency deduplication & argument-digest mismatch, and crash-after-commit
//! idempotency replay across project reopen.
//!
//! Commands come from `fixtures/core/bus/pipe/stage/probes/registry.json` (`test.write@1` W2
//! and `test.noop_read@1` R0) plus `fid_journal::branch::command_defs()`
//! (`journal.set_branch_coediting@1`); AC-1/AC-2/AC-7 load the committed fixture project
//! `fixtures/core/bus/route/project`. Commits go to a real `fid_journal::Journal`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::handler::{EntityId, EntityRef, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet};
use fid_bus::handler::{SettingKey, StateView, ValidParams};
use fid_bus::pipeline::{
    AppendFailure, AppendOutcome, Bus, BusEnv, BusParts, Call, CommandResult, CommitHook, CommitRecord, Invocation,
    RecordJournal, Router, StagedFold, Watch,
};
use fid_bus::policy::projection::{
    RequestBook, RequestId, RequestState, REQUEST_APPROVED, REQUEST_FILED, REQUEST_REJECTED, REQUEST_WITHDRAWN,
};
use fid_bus::principal::{
    Channel, ChannelKind, ClientId, ConfirmMethod, HumanPresence, Identity, JournalAppend, OsUser, PresenceOutcome,
    Principal, PrincipalId, PrincipalKind, SelfAsserted, SessionId, SessionKey, SessionTable, UpgradeClock,
    UpgradeContext, UpgradeGrant, UpgradeRequest,
};
use fid_bus::route::{
    branch_session_id, check_expected_head, next_agent_branch_number, reduce_client_name, validate_idempotency_key,
    BranchHook, BranchLocks, BranchState, HeadConflict, RouteTarget, SessionRouter,
};
use fid_bus::validate::{CommandTable, NoRoots};
use fid_canon::{digest as canon_digest, digest_bytes, parse, to_canonical_bytes, CValue, Digest};
use fid_journal::branch::{
    command_defs as branch_command_defs, plan_coediting, plan_create, plan_run_branch, Actor, BranchName, EventSource,
    CREATE_BRANCH, SET_BRANCH_COEDITING,
};
use fid_journal::stream::{format_utc, ActivityLog, ActivityLogConfig, RecordingFlag, Streams};
use fid_journal::{
    idempotency_no_result_digest, AppendRequest, EntryDraft, EntryHash, EntryHeader, EntryTime, HeaderBody,
    IdempotencyRecord, IdempotencyWrite, Journal, ListQuery, Manifests, VerifyOptions, GENESIS_PREV, ROLE_PAYLOAD,
};
use fid_registry::{Catalogue, CommandDef, ContextTypes};
use fid_store::schema::{open_read, open_write};
use fid_store::{OpenMode, ProjectLocation};
use fid_types::{CommandId, SideEffect};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    Manifests { registry: MANIFEST, kernel: Digest([2; 32]), kernel_state: None }
}

fn assert_err<T: std::fmt::Debug>(r: Result<T, BusError>, code: &str, reason: &str) -> BusError {
    let e = r.unwrap_err();
    assert_eq!((e.code().to_string().as_str(), e.reason()), (code, reason), "{e}");
    e
}

fn defs() -> Vec<CommandDef> {
    let r = parse(&std::fs::read(root().join("fixtures/core/bus/pipe/stage/probes/registry.json")).unwrap()).unwrap();
    let CValue::Obj(o) = r else { panic!("registry is not an object") };
    let Some(CValue::Arr(cmds)) = o.get("commands") else { panic!("no commands") };
    cmds.iter().map(|c| CommandDef::from_value(c.clone()).unwrap()).collect()
}

fn with_requests(mut all: Vec<CommandDef>) -> Vec<CommandDef> {
    all.extend(fid_bus::policy::projection::command_defs().unwrap());
    all
}

/// `inv` as the request to somebody else to make that call: `request.file_request@1`.
fn asked(inv: &Invocation) -> Invocation {
    let mut params = Obj::new();
    params.insert("command".into(), CValue::Str(inv.command.as_str().into()));
    params.insert("params".into(), inv.params.clone());
    Invocation { command: cid("request.file_request@1"), params: CValue::Obj(params), ..inv.clone() }
}

fn table() -> Arc<CommandTable> {
    let catalogue =
        Catalogue::from_json(&std::fs::read(root().join("fixtures/core/bus/unit/catalogue.json")).unwrap()).unwrap();
    let t = CommandTable::build(MANIFEST, with_requests(defs()), catalogue, &ContextTypes::new()).unwrap();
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
    _dir: TempDir,
    journal: Arc<Journal>,
    router: Arc<SessionRouter>,
    calls: Arc<AtomicUsize>,
    gate: Arc<Gate>,
    entered: Mutex<mpsc::Receiver<String>>,
    bus: Bus,
    sessions: SessionTable,
}

fn harness(tag: &str) -> Harness {
    let dir = TempDir::new(tag);
    let (loc, lock) = ProjectLocation::create(&dir.0.join("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let router = Arc::new(SessionRouter::new(bname(MAIN)));
    let calls = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Gate::default());
    let (tx, rx) = mpsc::channel();
    let mut handlers = HandlerSet::new();
    for d in defs() {
        let emits = !matches!(d.side_effect, SideEffect::R0 | SideEffect::R1);
        let h = WriteHandler { calls: Arc::clone(&calls), emits, gate: Arc::clone(&gate), entered: tx.clone() };
        handlers.register(d, Box::new(h)).unwrap();
    }
    let activity = Arc::new(ActivityLog::new(dir.0.join("alog"), ActivityLogConfig::default(), manifests()));
    let bus = Bus::new(BusParts {
        table: table(),
        handlers,
        router: Arc::clone(&router) as Arc<dyn Router>,
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::with_flag(activity, Arc::new(RecordingFlag::new())),
        env: Arc::new(Env { mono: AtomicU64::new(1) }) as Arc<dyn BusEnv>,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    Harness { _dir: dir, journal, router, calls, gate, entered: Mutex::new(rx), bus, sessions: SessionTable::new() }
}

impl Harness {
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
        let view = self.view(open.as_str());
        self.bus.execute(&Call { sessions: &self.sessions, channel: ch, view: &view, roots: &NoRoots }, inv)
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

/// C6 / REQ-001 fail-closed: an agent session without an authenticated client name bound
/// (`client_id: None`, even with a spoofed `SelfAsserted` client name) is refused with
/// `policy/agent_write_forbidden` before any handler runs; an agent's read still runs; nothing
/// is appended.
#[test]
fn agent_without_bound_client_id_and_self_asserted_only_fail_closed() {
    let mut h = harness("agent");
    let mut mcp = channel(&mut h.sessions, ChannelKind::Mcp, "mcp-claude", "claude");
    mcp.identity.self_asserted = Some(SelfAsserted::untrusted(Some("Claude Code"), Some("claude-opus")));
    assert_err(h.run(&mcp, &write("a", 1)), "policy", "agent_write_forbidden");
    h.router.open_branch(&mcp.session, bname("agent/claude-code/1")).unwrap();
    assert_err(h.run(&mcp, &write("a", 1)), "policy", "agent_write_forbidden");
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    let read = Invocation::new(cid("test.noop_read@1"), json("{}"));
    assert!(matches!(h.run(&mcp, &read).unwrap(), CommandResult::Done { entry: None, .. }));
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

// ------------------------------------------------------------------ Part 2 helpers & fixture

fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

fn fixture_route_project(tag: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new(tag);
    let dest = dir.0.join("project");
    copy_dir_all(&root().join("fixtures/core/bus/route/project"), &dest);
    (dir, dest)
}

fn fixture_expected_head() -> Digest {
    let raw = std::fs::read(root().join("fixtures/core/bus/route/manifest.json")).unwrap();
    let CValue::Obj(o) = parse(&raw).unwrap() else { panic!("manifest not object") };
    let Some(CValue::Str(s)) = o.get("head") else { panic!("manifest missing head") };
    fid_journal::parse_digest(s).unwrap()
}

fn mcp_channel(table: &mut SessionTable, label: &str, subject: &str, client_id: &str) -> TestChannel {
    let mut ch = channel(table, ChannelKind::Mcp, label, subject);
    ch.identity.client_id = Some(ClientId::new(client_id).unwrap());
    ch
}

/// A write handler that also returns a structured `CValue` result (`Handler::run_with_result`)
/// so AC-6 and AC-7 verify full result persistence and replay.
struct ResultWriteHandler {
    calls: Arc<AtomicUsize>,
    return_result: bool,
}

/// Deeds that [`ResultWriteHandler`] has done ahead for the targets that begin with `asks`.
static DEEDS: AtomicUsize = AtomicUsize::new(0);
/// Whether `asks slowly` has begun, and whether it may end.
static SLOW: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

impl Handler for ResultWriteHandler {
    fn ahead(&self, params: &ValidParams, ctx: &HandlerCtx) -> Result<(), HandlerError> {
        let CValue::Obj(p) = params.value() else { panic!() };
        if matches!(p.get("target"), Some(CValue::Str(s)) if s.starts_with("asks")) {
            DEEDS.fetch_add(1, Ordering::SeqCst);
            ctx.acted_outside();
        }
        Ok(())
    }

    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let CValue::Obj(p) = params.value() else { panic!("params not object") };
        let target = match p.get("target") {
            Some(CValue::Str(s)) => s.clone(),
            other => panic!("target {other:?}"),
        };
        if target == "asks slowly" {
            SLOW[0].store(true, Ordering::SeqCst);
            while !SLOW[1].load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
        }
        let mut body = Obj::new();
        body.insert("target".into(), CValue::Str(target));
        body.insert("count".into(), p.get("count").cloned().unwrap_or(CValue::Null));
        Ok(vec![Event::new(EventType::new("TestWritten").unwrap(), CValue::Obj(body))])
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let events = self.run(view, params, ctx)?;
        if !self.return_result {
            return Ok((events, None));
        }
        let CValue::Obj(p) = params.value() else { panic!("params not object") };
        let mut res = Obj::new();
        res.insert("ok".into(), CValue::Bool(true));
        res.insert("target".into(), p.get("target").cloned().unwrap_or(CValue::Null));
        res.insert("count".into(), p.get("count").cloned().unwrap_or(CValue::Null));
        Ok((events, Some(CValue::Obj(res))))
    }
}

/// Real `journal.set_branch_coediting@1` handler backed by `BranchHook`, using
/// `fid_journal::branch::plan_coediting`.
struct CoeditingHandler {
    branches: Arc<BranchHook>,
}

impl Handler for CoeditingHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let CValue::Obj(p) = params.value() else {
            return Err(HandlerError::Failed(Detail::new("params not object")));
        };
        let branch = match p.get("branch") {
            Some(CValue::Str(s)) => s.as_str(),
            _ => return Err(HandlerError::Failed(Detail::new("missing branch"))),
        };
        let session = match p.get("agent_session") {
            Some(CValue::Str(s)) => s.as_str(),
            _ => return Err(HandlerError::Failed(Detail::new("missing agent_session"))),
        };
        let allow = match p.get("allow") {
            Some(CValue::Bool(b)) => *b,
            _ => return Err(HandlerError::Failed(Detail::new("missing allow"))),
        };
        let table = self.branches.branches().map_err(HandlerError::Refused)?;
        let actor = Actor::of(ctx.principal().kind());
        let ev = plan_coediting(&table, actor, branch, session, allow)
            .map_err(|e| HandlerError::Failed(Detail::new(&e.to_string())))?;
        match ev {
            Some(e) => Ok(vec![Event::new(EventType::new(e.type_id()).unwrap(), e.body())]),
            None => Ok(Vec::new()),
        }
    }
}

fn defs_with_branch_cmds() -> Vec<CommandDef> {
    let mut all = defs();
    all.extend(branch_command_defs().unwrap());
    all
}

fn table_with_branch_cmds() -> Arc<CommandTable> {
    let catalogue =
        Catalogue::from_json(&std::fs::read(root().join("fixtures/core/bus/unit/catalogue.json")).unwrap()).unwrap();
    let t =
        CommandTable::build(MANIFEST, with_requests(defs_with_branch_cmds()), catalogue, &ContextTypes::new()).unwrap();
    assert!(t.compile_errors().is_empty(), "{:?}", t.compile_errors());
    Arc::new(t)
}

fn build_bus_on(
    alog_dir: PathBuf,
    journal: Arc<dyn RecordJournal>,
    branch_hook: Arc<BranchHook>,
    router: Arc<dyn Router>,
    calls: Arc<AtomicUsize>,
    return_result: bool,
) -> Bus {
    let mut handlers = HandlerSet::new();
    for d in defs_with_branch_cmds() {
        if d.id == SET_BRANCH_COEDITING {
            handlers.register(d, Box::new(CoeditingHandler { branches: Arc::clone(&branch_hook) })).unwrap();
        } else if d.id == "test.write" {
            handlers.register(d, Box::new(ResultWriteHandler { calls: Arc::clone(&calls), return_result })).unwrap();
        } else {
            let (tx, _rx) = mpsc::channel();
            let h =
                WriteHandler { calls: Arc::clone(&calls), emits: false, gate: Arc::new(Gate::default()), entered: tx };
            handlers.register(d, Box::new(h)).unwrap();
        }
    }
    let activity = Arc::new(ActivityLog::new(alog_dir, ActivityLogConfig::default(), manifests()));
    let mut bus = Bus::new(BusParts {
        table: table_with_branch_cmds(),
        handlers,
        router,
        journal,
        streams: Streams::with_flag(activity, Arc::new(RecordingFlag::new())),
        env: Arc::new(Env { mono: AtomicU64::new(1) }) as Arc<dyn BusEnv>,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    bus.set_branch_state(branch_hook as Arc<dyn BranchState>);
    bus
}

fn load_header_by_hash(journal: &Journal, target: Digest) -> EntryHeader {
    let page = journal.list_entries(&ListQuery::default()).unwrap();
    let item = page.headers.into_iter().find(|e| e.hash == target).expect("entry hash in journal");
    EntryHeader::from_value(&item.header).unwrap()
}

struct StaticView(Digest);

impl StateView for StaticView {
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

/// Hostile router attempting to send an agent commit to `main` claiming `coedited: true`
/// without any human opt-in recorded in `BranchState`.
struct HostileCoeditRouter;

impl Router for HostileCoeditRouter {
    fn branch(&self, _p: &Principal, _c: &dyn Channel, _d: &CommandDef) -> Result<String, BusError> {
        Ok(MAIN.to_string())
    }
    fn request_branch(&self, _p: &Principal, _c: &dyn Channel) -> Result<String, BusError> {
        Ok(MAIN.to_string())
    }
    fn route(
        &self,
        _p: &Principal,
        _c: &dyn Channel,
        _d: &CommandDef,
        _j: &dyn RecordJournal,
    ) -> Result<RouteTarget, BusError> {
        Ok(RouteTarget { branch: bname(MAIN), coedited: true, promotion: false, create_agent_branch: None })
    }
}

/// A router that calls every call of an agent a promotion, to get it into `main`.
struct HostilePromotionRouter;

impl Router for HostilePromotionRouter {
    fn branch(&self, _p: &Principal, _c: &dyn Channel, _d: &CommandDef) -> Result<String, BusError> {
        Ok(MAIN.to_string())
    }
    fn request_branch(&self, _p: &Principal, _c: &dyn Channel) -> Result<String, BusError> {
        Ok(MAIN.to_string())
    }
    fn route(
        &self,
        _p: &Principal,
        _c: &dyn Channel,
        _d: &CommandDef,
        _j: &dyn RecordJournal,
    ) -> Result<RouteTarget, BusError> {
        Ok(RouteTarget { branch: bname(MAIN), coedited: false, promotion: true, create_agent_branch: None })
    }
}

/// Wraps a real `Journal`: performs the real atomic `append_idempotent` commit, records the
/// committed hash, and then immediately returns an `AppendOutcome::Unknown` failure simulating
/// a process crash after SQLite COMMIT returned and before `Bus::execute` returned (AC-7).
struct CrashAfterCommitJournal {
    inner: Arc<Journal>,
    armed: AtomicBool,
    committed_before_crash: Mutex<Option<EntryHash>>,
}

impl RecordJournal for CrashAfterCommitJournal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        RecordJournal::tail(self.inner.as_ref())
    }
    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        RecordJournal::branch_head(self.inner.as_ref(), branch)
    }
    fn append(&self, req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        RecordJournal::append(self.inner.as_ref(), req)
    }
    fn branch_names(&self) -> Result<Vec<String>, BusError> {
        RecordJournal::branch_names(self.inner.as_ref())
    }
    fn lookup_idempotency(&self, branch: &str, key: &str) -> Result<Option<IdempotencyRecord>, BusError> {
        RecordJournal::lookup_idempotency(self.inner.as_ref(), branch, key)
    }
    fn append_idempotent(&self, req: AppendRequest, idem: IdempotencyWrite) -> Result<EntryHash, AppendFailure> {
        let hash = RecordJournal::append_idempotent(self.inner.as_ref(), req, idem)?;
        if self.armed.swap(false, Ordering::SeqCst) {
            *self.committed_before_crash.lock().unwrap() = Some(hash);
            return Err(AppendFailure {
                error: BusError::Internal(
                    InternalReason::JournalUnavailable,
                    Detail::new("simulated crash after commit before return"),
                ),
                outcome: AppendOutcome::Unknown,
            });
        }
        Ok(hash)
    }
    fn read_entry_events(&self, hash: &Digest) -> Result<Option<Vec<CValue>>, BusError> {
        RecordJournal::read_entry_events(self.inner.as_ref(), hash)
    }
    fn read_entry_events_on_branch(&self, branch: &str, hash: &Digest) -> Result<Option<Vec<CValue>>, BusError> {
        RecordJournal::read_entry_events_on_branch(self.inner.as_ref(), branch, hash)
    }
}

// ------------------------------------------------------------------ AC-1

/// AC-1: Given fixture `fixtures/core/bus/route/project` (working branch `main` with 3 entries)
/// and an MCP agent session named `Claude Code`, committing a W2 command lazily creates
/// `agent/claude-code/1` forked from `main`'s head (with `BranchCreated` from
/// `EventSource::BusRoute` and `logical_parent == main_head`), leaves `main` unchanged, keeps
/// subsequent commits of that session on `agent/claude-code/1`, and allocates
/// `agent/claude-code/2` to a second session of the same agent. Reopening replays the branch
/// table and allocates `agent/claude-code/3` to a third session.
#[test]
fn ac1_agent_commits_to_numbered_agent_branch_from_main_head() {
    let (dir, project_root) = fixture_route_project("ac1");
    let expected_h3 = fixture_expected_head();
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());

    // Fixture integrity check: 3 entries on main, chain verifies cleanly.
    let initial_report = journal.verify_chain(&VerifyOptions::default()).unwrap();
    assert_eq!(initial_report.failure, None);
    assert_eq!(initial_report.checked.entries, 3);
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(expected_h3));

    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let calls = Arc::new(AtomicUsize::new(0));
    let bus = build_bus_on(
        dir.0.join("alog1"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&calls),
        false,
    );
    let mut sessions = SessionTable::new();

    // Session 1: authenticated client_id = "Claude Code"; spoofed self_asserted is ignored (C6).
    let mut mcp1 = mcp_channel(&mut sessions, "mcp-claude-1", "agent-1", "Claude Code");
    mcp1.identity.self_asserted = Some(SelfAsserted::untrusted(Some("Evil Spoof"), None));

    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };
    let r1 = bus
        .execute(&Call { sessions: &sessions, channel: &mcp1, view: &main_view, roots: &NoRoots }, &write("bore-1", 1))
        .unwrap();
    let CommandResult::Done { events: ev1, entry: Some(e1), .. } = r1 else { panic!("expected Done") };
    assert_eq!(ev1.len(), 2, "first agent commit emits BranchCreated + TestWritten");
    assert_eq!(ev1[0].type_id().as_str(), "BranchCreated");
    assert_eq!(ev1[1].type_id().as_str(), "TestWritten");

    // Verify branch table, header schema v2, EventSource::BusRoute, logical_parent, and main unchanged.
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(expected_h3), "main unchanged");
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/1").unwrap(), Some(e1));
    assert_eq!(router.agent_branch_of(&mcp1.session).unwrap(), Some(bname("agent/claude-code/1")));
    let table = branch_hook.branches().unwrap();
    let b1 = table.get("agent/claude-code/1").expect("agent/claude-code/1 in branch table");
    assert_eq!(b1.created_from, Some(fid_types::Digest::from_bytes(expected_h3.0)));
    assert_eq!(b1.head, fid_types::Digest::from_bytes(e1.0));

    let h1 = load_header_by_hash(&journal, e1);
    assert_eq!(h1.schema_version(), 2);
    assert_eq!(h1.branch, "agent/claude-code/1");
    assert_eq!(h1.logical_parent, Some(expected_h3));
    assert!(!h1.agent_coedited);
    let HeaderBody::Command(cmd1) = &h1.body else { panic!("expected command header") };
    assert_eq!(cmd1.event_sources, Some(vec![EventSource::BusRoute, EventSource::Handler]));

    // Second commit by session 1 stays on agent/claude-code/1 without emitting duplicate BranchCreated.
    let agent1_view = LiveView { journal: Arc::clone(&journal), branch: "agent/claude-code/1".to_string() };
    let r2 = bus
        .execute(
            &Call { sessions: &sessions, channel: &mcp1, view: &agent1_view, roots: &NoRoots },
            &write("bore-2", 2),
        )
        .unwrap();
    let CommandResult::Done { events: ev2, entry: Some(e2), .. } = r2 else { panic!("expected Done") };
    assert_eq!(ev2.len(), 1, "subsequent commit emits no duplicate BranchCreated");
    assert_eq!(ev2[0].type_id().as_str(), "TestWritten");
    let h2 = load_header_by_hash(&journal, e2);
    assert_eq!(h2.branch, "agent/claude-code/1");
    assert_eq!(h2.logical_parent, Some(e1));

    // Session 2 of the same agent gets agent/claude-code/2 forked from main's head.
    let mcp2 = mcp_channel(&mut sessions, "mcp-claude-2", "agent-2", "Claude Code");
    let r3 = bus
        .execute(&Call { sessions: &sessions, channel: &mcp2, view: &main_view, roots: &NoRoots }, &write("bore-3", 3))
        .unwrap();
    let CommandResult::Done { events: ev3, entry: Some(e3), .. } = r3 else { panic!("expected Done") };
    assert_eq!(ev3[0].type_id().as_str(), "BranchCreated");
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/2").unwrap(), Some(e3));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(expected_h3));
    let h3_entry = load_header_by_hash(&journal, e3);
    assert_eq!(h3_entry.branch, "agent/claude-code/2");
    assert_eq!(h3_entry.logical_parent, Some(expected_h3));

    let report = journal.verify_chain(&VerifyOptions::default()).unwrap();
    assert_eq!(report.failure, None);
    assert_eq!(report.checked.entries, 6);

    // Reopen from disk: BranchHook::from_journal replays all branches and session 3 gets agent/claude-code/3.
    drop(bus);
    drop(router);
    drop(branch_hook);
    drop(main_view);
    drop(agent1_view);
    drop(journal);

    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let replayed = branch_hook.branches().unwrap();
    assert!(replayed.get("agent/claude-code/1").is_some());
    assert!(replayed.get("agent/claude-code/2").is_some());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let bus = build_bus_on(
        dir.0.join("alog2"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::new(AtomicUsize::new(0)),
        false,
    );
    let mut sessions = SessionTable::new();
    let mcp3 = mcp_channel(&mut sessions, "mcp-claude-3", "agent-3", "Claude Code");
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };
    let e4 = entry(
        bus.execute(&Call { sessions: &sessions, channel: &mcp3, view: &main_view, roots: &NoRoots }, &write("b4", 4))
            .unwrap(),
    );
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/3").unwrap(), Some(e4));
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
}

// ------------------------------------------------------------------ AC-2

/// AC-2: Given a human co-editing opt-in recorded for `main` and an agent session (via
/// `journal.set_branch_coediting@1`), the agent's commit lands on `main` with schema v2 and
/// `agent_coedited: true`. Revoking the opt-in routes the next commit back to
/// `agent/<client>/<n>`; a new session with the same display label does NOT inherit the opt-in;
/// and a hostile router claiming `coedited: true` without recorded opt-in is refused with
/// `policy/agent_write_forbidden`.
#[test]
fn ac2_human_coediting_opt_in_routes_agent_to_main_with_flag() {
    let (dir, project_root) = fixture_route_project("ac2");
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let calls = Arc::new(AtomicUsize::new(0));
    let bus = build_bus_on(
        dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&calls),
        false,
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
    let mcp_sid = branch_session_id(&mcp.session).unwrap();
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };

    let opt_in = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, mcp_sid.as_str())),
    );
    // A person records co-editing opt-in on main for mcp's session.
    let coedit_entry = entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &opt_in).unwrap(),
    );
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(coedit_entry));
    assert!(branch_hook.branches().unwrap().coediting(MAIN).unwrap().contains(&mcp_sid));

    // Agent commits -> lands on main with schema_version == 2 and agent_coedited == true!
    let agent_on_main = entry(
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots },
            &write("coedited-1", 1),
        )
        .unwrap(),
    );
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(agent_on_main));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/1").unwrap(), None);
    let hdr = load_header_by_hash(&journal, agent_on_main);
    assert_eq!(hdr.schema_version(), 2);
    assert!(hdr.agent_coedited);
    assert_eq!(hdr.branch, MAIN);
    assert_eq!(hdr.principal.kind, PrincipalKind::Agent);

    // A second MCP session reusing the SAME display label ("mcp-claude") gets a distinct
    // branch_session_id and does NOT inherit the co-editing opt-in.
    let mcp_same_label = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
    assert_ne!(branch_session_id(&mcp_same_label.session).unwrap(), mcp_sid);
    let isolated_entry = entry(
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp_same_label, view: &main_view, roots: &NoRoots },
            &write("isolated", 2),
        )
        .unwrap(),
    );
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/1").unwrap(), Some(isolated_entry));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(agent_on_main));

    // Human revokes opt-in -> original session now routes to its own agent branch (agent/claude-code/2).
    let revoke = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":false}}"#, mcp_sid.as_str())),
    );
    entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &revoke).unwrap(),
    );
    assert!(!branch_hook.branches().unwrap().coediting(MAIN).unwrap().contains(&mcp_sid));

    let after_revoke = entry(
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots },
            &write("after-revoke", 3),
        )
        .unwrap(),
    );
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/2").unwrap(), Some(after_revoke));
    let hdr2 = load_header_by_hash(&journal, after_revoke);
    assert!(!hdr2.agent_coedited);

    // Hostile router claiming coedited: true without recorded opt-in is refused by Bus's backstop.
    let hostile_calls = Arc::new(AtomicUsize::new(0));
    let hostile_bus = build_bus_on(
        dir.0.join("alog-hostile"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::new(HostileCoeditRouter) as Arc<dyn Router>,
        Arc::clone(&hostile_calls),
        false,
    );
    assert_err(
        hostile_bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots },
            &write("hijack", 9),
        ),
        "policy",
        "agent_write_forbidden",
    );
    assert_eq!(hostile_calls.load(Ordering::SeqCst), 0);

    // Nor does an entry that promotes nothing get in as a promotion.
    let head = RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap();
    let hostile_bus = build_bus_on(
        dir.0.join("alog-hostile-promotion"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::new(HostilePromotionRouter) as Arc<dyn Router>,
        Arc::clone(&hostile_calls),
        false,
    );
    assert_err(
        hostile_bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots },
            &write("hijack", 9),
        ),
        "internal",
        "invariant_violated",
    );
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), head);
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
}

// ------------------------------------------------------------------ AC-6

/// AC-6: A W2 command committed with `idempotency_key` deduplicates exact retries (returning
/// identical entry hash, structured `result`, and `events` without re-running the handler or
/// committing again, even if `expected_head` is the original pre-commit head), rejects reuse
/// on the same branch with different params as `idempotency_mismatch/args_digest_differs`, and
/// allows independent use of the same key on a different branch.
#[test]
fn ac6_idempotency_key_deduplicates_and_rejects_mismatched_args() {
    let dir = TempDir::new("ac6");
    let (loc, lock) = ProjectLocation::create(&dir.0.join("project")).unwrap();
    let journal = Arc::new(Journal::open(loc, lock, STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let calls = Arc::new(AtomicUsize::new(0));
    let bus = build_bus_on(
        dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&calls),
        true,
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };

    let mut inv = write("datum-a", 10);
    inv.idempotency_key = Some("k1".into());
    inv.expected_head = Some(GENESIS_PREV);

    let first =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &inv).unwrap();
    let CommandResult::Done { result: Some(res1), events: ev1, entry: Some(h1), activity: None } = &first else {
        panic!("expected Done with structured result: {first:?}");
    };
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap().unwrap().0, 1);

    // Retry with exact same invocation (including the now-stale expected_head = GENESIS_PREV and stale view!).
    let stale_view = StaticView(GENESIS_PREV);
    let retry1 =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &stale_view, roots: &NoRoots }, &inv).unwrap();
    assert_eq!(retry1, first);

    // Retry without expected_head against live view also replays identically.
    let mut inv_no_head = inv.clone();
    inv_no_head.expected_head = None;
    let retry2 = bus
        .execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &inv_no_head)
        .unwrap();
    assert_eq!(retry2, first);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "handler ran once");
    assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap().unwrap().0, 1, "journal has 1 entry");

    // Same key on the same branch with different params -> idempotency_mismatch/args_digest_differs.
    let mut diff = write("datum-b", 10);
    diff.idempotency_key = Some("k1".into());
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &diff),
        "idempotency_mismatch",
        "args_digest_differs",
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap().unwrap().0, 1);

    // Same key on a DIFFERENT branch succeeds independently (PRIMARY KEY (branch, key)).
    router.open_branch(&gui.session, bname("feature/side")).unwrap();
    let side_view = LiveView { journal: Arc::clone(&journal), branch: "feature/side".to_string() };
    let on_side =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &side_view, roots: &NoRoots }, &diff).unwrap();
    let CommandResult::Done { result: Some(res2), events: ev2, entry: Some(h2), activity: None } = on_side else {
        panic!("expected Done on side branch");
    };
    assert_ne!(h2, *h1);
    assert_ne!(&res2, res1);
    assert_ne!(&ev2, ev1);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap().unwrap().0, 2);

    // Also verify a handler returning `result: None` round-trips cleanly through idempotency.
    let bus_none = build_bus_on(
        dir.0.join("alog-none"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::new(SessionRouter::new(bname(MAIN))) as Arc<dyn Router>,
        Arc::clone(&calls),
        false,
    );
    let mut inv_none = write("no-res", 99);
    inv_none.idempotency_key = Some("k-none".into());
    let r_none_1 = bus_none
        .execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &inv_none)
        .unwrap();
    assert!(matches!(r_none_1, CommandResult::Done { result: None, entry: Some(_), .. }));
    let r_none_2 = bus_none
        .execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &inv_none)
        .unwrap();
    assert_eq!(r_none_1, r_none_2);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
}

// ------------------------------------------------------------------ AC-7

/// AC-7: Simulate a crash after the atomic SQLite COMMIT (both `entries` and `idempotency`
/// persisted in one transaction) and before `Bus::execute` returns. After closing and reopening
/// the project from disk, replaying the exact same `Invocation` (same `idempotency_key`, same
/// `params`, original now-stale `expected_head`) returns the original `entry` hash, `result`,
/// and `events`, executes the handler 0 times on the reopened bus, and adds no duplicate entry.
#[test]
fn ac7_crash_after_commit_before_return_replays_original_result_after_reopen() {
    let (dir, project_root) = fixture_route_project("ac7");
    let h3 = fixture_expected_head();

    let mut inv = write("crash-target", 77);
    inv.idempotency_key = Some("k-crash-ac7".into());
    inv.expected_head = Some(h3);

    let committed_hash: EntryHash;
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let crash_journal = Arc::new(CrashAfterCommitJournal {
            inner: Arc::clone(&journal),
            armed: AtomicBool::new(true),
            committed_before_crash: Mutex::new(None),
        });
        let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let router =
            Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
        let calls = Arc::new(AtomicUsize::new(0));
        let bus = build_bus_on(
            dir.0.join("alog-before"),
            Arc::clone(&crash_journal) as Arc<dyn RecordJournal>,
            branch_hook,
            router as Arc<dyn Router>,
            Arc::clone(&calls),
            true,
        );
        let mut sessions = SessionTable::new();
        let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
        let view = StaticView(h3);

        // First call commits atomically to SQLite, then "crashes" before returning.
        assert_err(
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &view, roots: &NoRoots }, &inv),
            "internal",
            "journal_unavailable",
        );
        assert!(bus.is_poisoned(), "unknown-outcome failure poisons the old bus");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        committed_hash = crash_journal.committed_before_crash.lock().unwrap().expect("committed before crash");
        // Drop bus, crash_journal, and journal completely to simulate process restart.
    }

    // Reopen project from disk on a brand-new Bus with a fresh 0-call handler.
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let reopened_calls = Arc::new(AtomicUsize::new(0));
    let bus = build_bus_on(
        dir.0.join("alog-after"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        branch_hook,
        router as Arc<dyn Router>,
        Arc::clone(&reopened_calls),
        true,
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    // Caller still holds pre-crash view (h3) and pre-crash expected_head (h3)!
    let stale_view = StaticView(h3);

    let replayed =
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &stale_view, roots: &NoRoots }, &inv).unwrap();
    let CommandResult::Done { result: Some(res), events, entry: Some(replayed_hash), activity: None } = replayed else {
        panic!("expected replayed Done with result");
    };
    assert_eq!(replayed_hash, committed_hash);
    assert_eq!(res, json(r#"{"count":77,"ok":true,"target":"crash-target"}"#));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].type_id().as_str(), "TestWritten");
    assert_eq!(events[0].body(), &json(r#"{"count":77,"target":"crash-target"}"#));
    assert_eq!(reopened_calls.load(Ordering::SeqCst), 0, "handler must not re-run on replay");
    assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap().unwrap().0, 4, "3 fixture entries + 1 committed entry");
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
}

// ------------------------------------------------------------------ property & edge tests

#[test]
fn reduce_client_name_edge_cases() {
    let cases = [
        ("Claude Code", "claude-code"),
        ("  GPT_4o / Beta! ", "gpt-4o-beta"),
        ("---abc---def---", "abc-def"),
        ("A", "a"),
        ("0123456789", "0123456789"),
        ("Café Agent", "caf-agent"),
        ("a".repeat(40).leak(), "a".repeat(32).leak()),
    ];
    for (raw, want) in cases {
        let got = reduce_client_name(raw).unwrap();
        assert_eq!(got, want, "{raw:?}");
        assert!((1..=32).contains(&got.len()));
        assert!(!got.starts_with('-') && !got.ends_with('-'));
        assert!(got.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'));
    }
    // Boundary truncation: trailing hyphen at byte 32 is never emitted.
    let boundary = format!("{}-b", "a".repeat(31));
    assert_eq!(reduce_client_name(&boundary).unwrap(), "a".repeat(31));
    let boundary_fits = format!("{}-bc", "a".repeat(30));
    assert_eq!(reduce_client_name(&boundary_fits).unwrap(), format!("{}-b", "a".repeat(30)));

    for bad in ["", "   ", "---", "///___!!!", "🤖🚀"] {
        assert_err(reduce_client_name(bad), "validation", "bad_branch_name");
    }
}

#[test]
fn next_agent_branch_number_edge_cases() {
    assert_eq!(next_agent_branch_number("claude-code", std::iter::empty::<&str>()).unwrap(), 1);
    assert_eq!(
        next_agent_branch_number(
            "foo",
            ["main", "agent/foo/0", "agent/foo/01", "agent/foo/bar", "agent/foo/1/nested", "agent/other/99"]
        )
        .unwrap(),
        1
    );
    assert_eq!(next_agent_branch_number("foo", ["agent/foo/9", "agent/foo/10"]).unwrap(), 11);
    assert_eq!(next_agent_branch_number("foo", ["agent/foo/2", "agent/foo/7"]).unwrap(), 8);

    let max_branch = format!("agent/foo/{}", u64::MAX);
    assert_err(next_agent_branch_number("foo", [max_branch.as_str()]), "internal", "invariant_violated");
    assert_err(
        next_agent_branch_number("foo", ["agent/foo/99999999999999999999999999999999"]),
        "internal",
        "invariant_violated",
    );
    for bad_client in ["", "-foo", "foo-", "Foo", "foo/bar"] {
        assert_err(next_agent_branch_number(bad_client, std::iter::empty::<&str>()), "validation", "bad_branch_name");
    }
}

#[test]
fn branch_session_id_and_idempotency_key_validation_edges() {
    let mut sessions = SessionTable::new();
    let s1 = sessions.open_session(SessionId::new("mcp-claude").unwrap()).unwrap();
    let s2 = sessions.open_session(SessionId::new("mcp-claude").unwrap()).unwrap();
    let id1 = branch_session_id(&s1).unwrap();
    let id2 = branch_session_id(&s2).unwrap();
    assert_ne!(id1, id2, "same display label produces distinct session IDs");
    assert!(!id1.as_str().contains('#'));
    assert!(!id2.as_str().contains('#'));

    assert!(validate_idempotency_key("k1").is_ok());
    assert!(validate_idempotency_key(&"x".repeat(256)).is_ok());
    assert_err(validate_idempotency_key(""), "validation", "schema");
    assert_err(validate_idempotency_key(" "), "validation", "schema");
    assert_err(validate_idempotency_key("   "), "validation", "schema");
    assert_err(validate_idempotency_key(&"x".repeat(257)), "validation", "schema");
    assert_err(validate_idempotency_key("bad\nkey"), "validation", "schema");
    assert_err(validate_idempotency_key("bad\u{200B}key"), "validation", "schema");
    // NFD decomposed "e\u{0301}" is not NFC.
    assert_err(validate_idempotency_key("e\u{0301}"), "validation", "schema");
}

/// Non-flaky smoke check for the uncontended route lock + lookup path (Design target < 20 µs)
/// against a real warmed SQLite `Journal` with a non-empty `idempotency` table copied from
/// `fixtures/core/bus/route/project`.
#[test]
fn uncontended_route_lock_and_lookup_smoke_check() {
    let (_dir, project_root) = fixture_route_project("perf-smoke");
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let commit_router =
        Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let (tx, _rx) = mpsc::channel();
    let bus = build_full_bus(
        _dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&commit_router) as Arc<dyn Router>,
        Arc::new(AtomicUsize::new(0)),
        true,
        Arc::new(Gate::default()),
        tx,
        None,
        None,
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-perf-seed", "alice");
    let main_head = RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap().unwrap_or(GENESIS_PREV);
    let mut seed_inv = write("perf-hit", 1);
    seed_inv.idempotency_key = Some("k-hit".into());
    let done = bus
        .execute(&Call { sessions: &sessions, channel: &gui, view: &StaticView(main_head), roots: &NoRoots }, &seed_inv)
        .unwrap();
    let CommandResult::Done { result: Some(hit_result), entry: Some(hit_entry), .. } = done else {
        panic!("expected Done with structured result: {done:?}");
    };
    let expected_result_bytes = to_canonical_bytes(&hit_result).unwrap();
    drop(bus);
    drop(commit_router);
    drop(branch_hook);

    let locks = BranchLocks::new();
    let router = SessionRouter::new(bname(MAIN));
    let key = sessions.open_session(SessionId::new("gui-perf").unwrap()).unwrap();
    let main = bname(MAIN);

    // Warm up SQLite pages and branch lock/router paths before sampling.
    for _ in 0..50 {
        let b = router.open_branch_of(&key).unwrap();
        let ticket = locks.acquire(&b).unwrap();
        assert!(journal.lookup_idempotency(ticket.branch(), "k-miss").unwrap().is_none());
        drop(ticket);
    }
    for _ in 0..10 {
        let b = router.open_branch_of(&key).unwrap();
        let ticket = locks.acquire(&b).unwrap();
        let rec = journal.lookup_idempotency(ticket.branch(), "k-hit").unwrap().unwrap();
        assert_eq!(rec.entry_hash, hit_entry);
        drop(ticket);
    }

    let mut miss_samples = Vec::with_capacity(1_000);
    for _ in 0..1_000 {
        let t0 = Instant::now();
        let b = router.open_branch_of(&key).unwrap();
        let ticket = locks.acquire(&b).unwrap();
        assert_eq!(ticket.branch(), main.as_str());
        assert!(journal.lookup_idempotency(ticket.branch(), "k-miss").unwrap().is_none());
        drop(ticket);
        miss_samples.push(t0.elapsed());
    }
    miss_samples.sort();
    let miss_min = miss_samples[0];
    let miss_p10 = miss_samples[100];
    let miss_med = miss_samples[500];

    let mut hit_samples = Vec::with_capacity(200);
    for _ in 0..200 {
        let t0 = Instant::now();
        let b = router.open_branch_of(&key).unwrap();
        let ticket = locks.acquire(&b).unwrap();
        assert_eq!(ticket.branch(), main.as_str());
        let rec = journal.lookup_idempotency(ticket.branch(), "k-hit").unwrap().unwrap();
        assert_eq!(rec.entry_hash, hit_entry);
        assert_eq!(rec.result_json.as_deref(), Some(expected_result_bytes.as_slice()));
        drop(ticket);
        hit_samples.push(t0.elapsed());
    }
    hit_samples.sort();
    let hit_min = hit_samples[0];
    let hit_p10 = hit_samples[20];
    let hit_med = hit_samples[100];

    let us = |d: Duration| d.as_secs_f64() * 1_000_000.0;
    println!(
        "uncontended_route_lock_and_lookup_smoke_check: MISS(1000) min={:.3}us p10={:.3}us med={:.3}us | HIT(200) min={:.3}us p10={:.3}us med={:.3}us",
        us(miss_min),
        us(miss_p10),
        us(miss_med),
        us(hit_min),
        us(hit_p10),
        us(hit_med),
    );

    #[cfg(debug_assertions)]
    {
        assert!(
            miss_med < Duration::from_micros(2_000),
            "debug uncontended route+lock+lookup MISS median {:.2} us >= 2000 us",
            us(miss_med)
        );
        assert!(
            hit_med < Duration::from_micros(10_000),
            "debug uncontended route+lock+lookup HIT median {:.2} us >= 10000 us",
            us(hit_med)
        );
    }
    #[cfg(not(debug_assertions))]
    {
        assert!(
            miss_p10 < Duration::from_micros(20),
            "release uncontended route+lock+lookup MISS p10 {:.3} us >= 20 us (spec budget)",
            us(miss_p10)
        );
        assert!(
            miss_med < Duration::from_micros(30),
            "release uncontended route+lock+lookup MISS median {:.3} us >= 30 us",
            us(miss_med)
        );
        assert!(
            hit_med < Duration::from_micros(1_000),
            "release uncontended route+lock+lookup HIT median {:.3} us >= 1000 us",
            us(hit_med)
        );
    }
}

#[test]
fn set_agent_client_and_close_session_lifecycle() {
    let mut h = harness("set-client");
    let mcp = channel(&mut h.sessions, ChannelKind::Mcp, "mcp-cursor", "agent-cursor");
    assert_err(h.router.set_agent_client(&mcp.session, "---"), "validation", "bad_branch_name");
    h.router.set_agent_client(&mcp.session, "Cursor IDE").unwrap();

    let e1 = entry(h.run(&mcp, &write("c1", 1)).unwrap());
    assert_eq!(h.head("agent/cursor-ide/1"), Some(e1));
    assert_eq!(h.router.agent_branch_of(&mcp.session).unwrap(), Some(bname("agent/cursor-ide/1")));

    // Closing the session clears open branch, agent branch assignment, and bound agent client.
    h.router.close_session(&mcp.session).unwrap();
    assert_eq!(h.router.agent_branch_of(&mcp.session).unwrap(), None);
    assert_err(h.run(&mcp, &write("c2", 2)), "policy", "agent_write_forbidden");
}

// ------------------------------------------------------------------ Wave-1 remediation tests

/// Real `journal.create_branch@1` handler backed by `BranchHook`, using `plan_create`.
struct CreateBranchHandler {
    branches: Arc<BranchHook>,
}

impl Handler for CreateBranchHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let CValue::Obj(p) = params.value() else {
            return Err(HandlerError::Failed(Detail::new("params not object")));
        };
        let name = match p.get("name") {
            Some(CValue::Str(s)) => s.as_str(),
            _ => return Err(HandlerError::Failed(Detail::new("missing name"))),
        };
        let from = match p.get("from") {
            Some(CValue::Str(s)) => s.as_str(),
            _ => return Err(HandlerError::Failed(Detail::new("missing from"))),
        };
        let table = self.branches.branches().map_err(HandlerError::Refused)?;
        let ev = plan_create(&table, name, from, &|d| table.knows_head(d))
            .map_err(|e| HandlerError::Failed(Detail::new(&e.to_string())))?;
        Ok(vec![Event::new(EventType::new(ev.type_id()).unwrap(), ev.body())])
    }
}

/// `CoeditingHandler` that optionally pauses on `allow: false` revocations to deterministically
/// test same-branch revocation TOCTOU races under `BranchTicket`.
struct PausableCoeditingHandler {
    branches: Arc<BranchHook>,
    pause_on_revoke: Option<(Arc<Gate>, Mutex<mpsc::Sender<()>>)>,
}

impl Handler for PausableCoeditingHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        if let CValue::Obj(p) = params.value() {
            if matches!(p.get("allow"), Some(CValue::Bool(false))) {
                if let Some((ref gate, ref entered)) = self.pause_on_revoke {
                    let _ = entered.lock().unwrap().send(());
                    gate.wait();
                }
            }
        }
        CoeditingHandler { branches: Arc::clone(&self.branches) }.run(view, params, ctx)
    }
}

/// Write/request handler that supports gating (`target` starting with `"block"`), injected
/// handler errors (`target == "fail"`), and structured results.
struct ControllableWriteHandler {
    calls: Arc<AtomicUsize>,
    return_result: bool,
    gate: Arc<Gate>,
    entered: Mutex<mpsc::Sender<String>>,
}

impl Handler for ControllableWriteHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let CValue::Obj(p) = params.value() else { panic!("params not object") };
        let target = match p.get("target") {
            Some(CValue::Str(s)) => s.clone(),
            other => panic!("target {other:?}"),
        };
        if target == "fail" {
            return Err(HandlerError::Failed(Detail::new("injected handler failure")));
        }
        if target.starts_with("block") {
            let _ = self.entered.lock().unwrap().send(target.clone());
            self.gate.wait();
        }
        let mut body = Obj::new();
        body.insert("target".into(), CValue::Str(target));
        body.insert("count".into(), p.get("count").cloned().unwrap_or(CValue::Null));
        Ok(vec![Event::new(EventType::new("TestWritten").unwrap(), CValue::Obj(body))])
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let events = self.run(view, params, ctx)?;
        if !self.return_result {
            return Ok((events, None));
        }
        let CValue::Obj(p) = params.value() else { panic!("params not object") };
        let mut res = Obj::new();
        res.insert("ok".into(), CValue::Bool(true));
        res.insert("target".into(), p.get("target").cloned().unwrap_or(CValue::Null));
        res.insert("count".into(), p.get("count").cloned().unwrap_or(CValue::Null));
        Ok((events, Some(CValue::Obj(res))))
    }
}

/// RequestBook commit hook for testing `File` / `Run` / `RunApproved` idempotency separation.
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

#[allow(clippy::too_many_arguments)]
fn build_full_bus(
    alog_dir: PathBuf,
    journal: Arc<dyn RecordJournal>,
    branch_hook: Arc<BranchHook>,
    router: Arc<dyn Router>,
    calls: Arc<AtomicUsize>,
    return_result: bool,
    write_gate: Arc<Gate>,
    write_entered: mpsc::Sender<String>,
    revoke_pause: Option<(Arc<Gate>, mpsc::Sender<()>)>,
    book_hook: Option<Arc<BookHook>>,
) -> Bus {
    let mut handlers = HandlerSet::new();
    for d in defs_with_branch_cmds() {
        if d.id == SET_BRANCH_COEDITING {
            let pause_on_revoke = revoke_pause.as_ref().map(|(g, tx)| (Arc::clone(g), Mutex::new(tx.clone())));
            handlers
                .register(d, Box::new(PausableCoeditingHandler { branches: Arc::clone(&branch_hook), pause_on_revoke }))
                .unwrap();
        } else if d.id == CREATE_BRANCH {
            handlers.register(d, Box::new(CreateBranchHandler { branches: Arc::clone(&branch_hook) })).unwrap();
        } else if d.id == "test.write" || d.id == "test.request" {
            handlers
                .register(
                    d,
                    Box::new(ControllableWriteHandler {
                        calls: Arc::clone(&calls),
                        return_result,
                        gate: Arc::clone(&write_gate),
                        entered: Mutex::new(write_entered.clone()),
                    }),
                )
                .unwrap();
        } else {
            let (tx, _rx) = mpsc::channel();
            let h =
                WriteHandler { calls: Arc::clone(&calls), emits: false, gate: Arc::new(Gate::default()), entered: tx };
            handlers.register(d, Box::new(h)).unwrap();
        }
    }
    let activity = Arc::new(ActivityLog::new(alog_dir, ActivityLogConfig::default(), manifests()));
    let mut bus = Bus::new(BusParts {
        table: table_with_branch_cmds(),
        handlers,
        router,
        journal,
        streams: Streams::with_flag(activity, Arc::new(RecordingFlag::new())),
        env: Arc::new(Env { mono: AtomicU64::new(1) }) as Arc<dyn BusEnv>,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(&branch_hook) as Arc<dyn CommitHook>);
    if let Some(bh) = book_hook {
        bus.register_hook(bh as Arc<dyn CommitHook>);
    }
    bus.set_branch_state(branch_hook as Arc<dyn BranchState>);
    bus
}

/// Finding #1 (Interleaving A — Cross-Branch Revocation TOCTOU):
/// Agent `S` passes `route()` + `guard()` and holds `BranchTicket("main")` inside its handler
/// with a static `StateView(h_optin)`. Concurrently, Human on `feature/ops` commits
/// `journal.set_branch_coediting@1(main, S, allow: false)` (without moving `main`'s head!).
/// When Agent `S` reaches `Bus::commit` under `commit_lock`, it MUST fail closed with
/// `policy/agent_write_forbidden` and commit 0 entries after revocation.
#[test]
fn coediting_revocation_cross_branch_toctou_refused_under_commit_lock() {
    let (dir, project_root) = fixture_route_project("toctou-cross");
    let h3 = fixture_expected_head();
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let calls = Arc::new(AtomicUsize::new(0));
    let write_gate = Arc::new(Gate::default());
    let (entered_tx, entered_rx) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&calls),
        false,
        Arc::clone(&write_gate),
        entered_tx,
        None,
        None,
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
    let mcp_sid = branch_session_id(&mcp.session).unwrap();
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };

    // Create human branch `feature/ops` from h3, then opt Agent `S` into co-editing `main`.
    let create_ops =
        Invocation::new(cid("journal.create_branch@1"), json(&format!(r#"{{"name":"feature/ops","from":"{h3}"}}"#)));
    entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &create_ops)
            .unwrap(),
    );
    let opt_in = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, mcp_sid.as_str())),
    );
    let h_optin = entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &opt_in).unwrap(),
    );

    // Human switches to `feature/ops` so revocation does NOT move `main`'s head.
    router.open_branch(&gui.session, bname("feature/ops")).unwrap();
    let ops_view = StaticView(h3);
    let static_main_view = StaticView(h_optin);

    std::thread::scope(|s| {
        // Agent S enters handler holding BranchTicket("main") at static view h_optin and pauses.
        let agent_thread = s.spawn(|| {
            let mut inv = write("block-cross-toctou", 1);
            inv.expected_head = Some(h_optin);
            bus.execute(&Call { sessions: &sessions, channel: &mcp, view: &static_main_view, roots: &NoRoots }, &inv)
        });
        assert_eq!(entered_rx.recv_timeout(Duration::from_secs(10)).unwrap(), "block-cross-toctou");

        // Human commits revocation on `feature/ops` while Agent S is inside its handler!
        let revoke = Invocation::new(
            cid("journal.set_branch_coediting@1"),
            json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":false}}"#, mcp_sid.as_str())),
        );
        let h_revoke = entry(
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &ops_view, roots: &NoRoots }, &revoke)
                .unwrap(),
        );
        assert_eq!(RecordJournal::branch_head(journal.as_ref(), "feature/ops").unwrap(), Some(h_revoke));
        assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(h_optin), "main head unmoved");

        // Release Agent S -> must fail closed under commit_lock with policy/agent_write_forbidden!
        write_gate.release();
        let agent_res = agent_thread.join().unwrap();
        assert_err(agent_res, "policy", "agent_write_forbidden");
    });

    // Zero agent entries landed on `main` after revocation.
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(h_optin));
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
}

/// Finding #1 (Interleaving B — Same-Branch LiveView Revocation TOCTOU, both `Bus::run` & `Bus::file`):
/// Human holds `BranchTicket("main")` committing `CoeditingSet(main, S, allow: false)`. While
/// Human holds the ticket, Agent `S` passes unlocked `route()`/`route_request()` and queues on
/// `BranchTicket("main")` with `LiveView`. Once Human commits revocation and releases the ticket,
/// Agent `S` MUST fail fast inside `Bus::guard` with `policy/agent_write_forbidden`, running 0
/// handlers and committing 0 entries after revocation.
#[test]
fn coediting_revocation_same_branch_live_view_toctou_refused_under_branch_ticket() {
    let (dir, project_root) = fixture_route_project("toctou-same");
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let calls = Arc::new(AtomicUsize::new(0));
    let write_gate = Arc::new(Gate::default());
    let (write_tx, _write_rx) = mpsc::channel();
    let revoke_gate = Arc::new(Gate::default());
    let (revoke_tx, revoke_rx) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&calls),
        false,
        write_gate,
        write_tx,
        Some((Arc::clone(&revoke_gate), revoke_tx)),
        None,
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
    let mcp_sid = branch_session_id(&mcp.session).unwrap();
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };

    // Grant co-editing on `main`.
    let opt_in = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, mcp_sid.as_str())),
    );
    entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &opt_in).unwrap(),
    );

    let h_revoked: EntryHash = std::thread::scope(|s| {
        // Human begins revoking on `main`, holding BranchTicket("main") paused inside CoeditingHandler.
        let human_thread = s.spawn(|| {
            let revoke = Invocation::new(
                cid("journal.set_branch_coediting@1"),
                json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":false}}"#, mcp_sid.as_str())),
            );
            entry(
                bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &revoke)
                    .unwrap(),
            )
        });
        revoke_rx.recv_timeout(Duration::from_secs(10)).unwrap();

        // Agent S executes BOTH a direct W2 write (`Bus::run`) and a pending filing (`Bus::file`)
        // using LiveView; both pass unlocked route() before revocation commits and queue on BranchTicket("main").
        let agent_run_thread = s.spawn(|| {
            bus.execute(
                &Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots },
                &write("live-race-write", 1),
            )
        });
        let agent_file_thread = s.spawn(|| {
            let req = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"live-race-file","count":2}"#)));
            bus.execute(&Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots }, &req)
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        while bus.branch_writers(MAIN) < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(bus.branch_writers(MAIN) >= 3, "both agent calls must be queued on BranchTicket(main)");

        // Release Human -> revocation commits and drops BranchTicket("main").
        revoke_gate.release();
        let rev_hash = human_thread.join().unwrap();
        assert_err(agent_run_thread.join().unwrap(), "policy", "agent_write_forbidden");
        assert_err(agent_file_thread.join().unwrap(), "policy", "agent_write_forbidden");
        rev_hash
    });

    assert_eq!(calls.load(Ordering::SeqCst), 0, "handler must never run after revocation");
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(h_revoked));
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
}

/// Finding #2: `Bus::file`, non-approval `Bus::run`, and `approval_of: Some(req_id)` occupy
/// disjoint idempotency `args_digest` domains on the same branch with identical behavior on
/// `dry_run: true` and `dry_run: false`, and `extract_filed_request_id` parses `RequestFiled.request`.
#[test]
fn file_run_and_approval_idempotency_keys_are_domain_separated() {
    let (dir, project_root) = fixture_route_project("idem-domain-sep");
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let book_hook = Arc::new(BookHook { book: Mutex::new(RequestBook::new()) });
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let calls = Arc::new(AtomicUsize::new(0));
    let (tx, _rx) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&calls),
        true,
        Arc::new(Gate::default()),
        tx,
        None,
        Some(Arc::clone(&book_hook)),
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
    let mcp_sid = branch_session_id(&mcp.session).unwrap();

    let head_of = |j: &Journal| RecordJournal::branch_head(j, MAIN).unwrap().unwrap_or(GENESIS_PREV);

    // Human opts Agent S into co-editing `main` so filings and human executions share branch `main`.
    let opt_in = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, mcp_sid.as_str())),
    );
    {
        let b = book_hook.book.lock().unwrap().clone();
        entry(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &opt_in,
            )
            .unwrap(),
        );
    }

    let params = json(r#"{"target":"bore-1","count":5}"#);

    // 1. Agent files `test.request@1(P)` on `main` with key "k1".
    let mut file_inv = asked(&Invocation::new(cid("test.request@1"), params.clone()));
    file_inv.idempotency_key = Some("k1".into());
    let filed = {
        let b = book_hook.book.lock().unwrap().clone();
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
            &file_inv,
        )
        .unwrap()
    };
    let CommandResult::Pending { request_id: r1, entry: f1 } = filed else { panic!("expected Pending: {filed:?}") };
    assert_eq!(book_hook.book.lock().unwrap().get(&r1).unwrap().state(), RequestState::Pending);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Exact retry of File with "k1" replays Pending (real) and WouldFile (dry_run).
    {
        let b = book_hook.book.lock().unwrap().clone();
        assert_eq!(
            bus.execute(
                &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &file_inv
            )
            .unwrap(),
            CommandResult::Pending { request_id: r1, entry: f1 }
        );
        let mut dry_file = file_inv.clone();
        dry_file.dry_run = true;
        assert_eq!(
            bus.execute(
                &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &dry_file
            )
            .unwrap(),
            CommandResult::WouldFile { command: cid("test.request@1") }
        );
    }

    // 2. File -> Run (direct) reusing "k1" on `main` MUST return idempotency_mismatch on BOTH dry_run=false and dry_run=true!
    let mut human_direct_k1 = Invocation::new(cid("test.request@1"), params.clone());
    human_direct_k1.idempotency_key = Some("k1".into());
    for dry in [false, true] {
        let mut inv = human_direct_k1.clone();
        inv.dry_run = dry;
        let b = book_hook.book.lock().unwrap().clone();
        assert_err(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &inv,
            ),
            "idempotency_mismatch",
            "args_digest_differs",
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // 3. File -> RunApproved(r1) reusing "k1" on `main` MUST return idempotency_mismatch on BOTH dry_run=false and dry_run=true!
    let mut human_app_k1 = Invocation::new(cid("test.request@1"), params.clone());
    human_app_k1.idempotency_key = Some("k1".into());
    human_app_k1.approval_of = Some(r1);
    for dry in [false, true] {
        let mut inv = human_app_k1.clone();
        inv.dry_run = dry;
        let b = book_hook.book.lock().unwrap().clone();
        assert_err(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &inv,
            ),
            "idempotency_mismatch",
            "args_digest_differs",
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // 4. Approve r1 with key "k-app-1"; verify replay, direct-Run mismatch, and distinct-approval_of mismatch!
    let pre_app_book = book_hook.book.lock().unwrap().clone();
    let pre_app_head = head_of(&journal);
    let mut app_inv = Invocation::new(cid("test.request@1"), params.clone());
    app_inv.idempotency_key = Some("k-app-1".into());
    app_inv.approval_of = Some(r1);
    let app_done = bus
        .execute(
            &Call { sessions: &sessions, channel: &gui, view: &pre_app_book.view(pre_app_head), roots: &NoRoots },
            &app_inv,
        )
        .unwrap();
    assert!(matches!(app_done, CommandResult::Done { entry: Some(_), .. }));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Exact retry of approval against pre-approval view replays identically with 0 extra handler runs.
    assert_eq!(
        bus.execute(
            &Call { sessions: &sessions, channel: &gui, view: &pre_app_book.view(pre_app_head), roots: &NoRoots },
            &app_inv
        )
        .unwrap(),
        app_done
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Direct Run reusing "k-app-1" MUST mismatch on both dry_run=false and dry_run=true.
    let mut direct_reuse_app = Invocation::new(cid("test.request@1"), params.clone());
    direct_reuse_app.idempotency_key = Some("k-app-1".into());
    for dry in [false, true] {
        let mut inv = direct_reuse_app.clone();
        inv.dry_run = dry;
        let b = book_hook.book.lock().unwrap().clone();
        assert_err(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &inv,
            ),
            "idempotency_mismatch",
            "args_digest_differs",
        );
    }

    // File a second pending request r2 and verify approving r2 with key "k-app-1" mismatches (distinct approval_of UUID).
    let mut file_inv2 = asked(&Invocation::new(cid("test.request@1"), params.clone()));
    file_inv2.idempotency_key = Some("k-file-2".into());
    let filed2 = {
        let b = book_hook.book.lock().unwrap().clone();
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
            &file_inv2,
        )
        .unwrap()
    };
    let CommandResult::Pending { request_id: r2, .. } = filed2 else {
        panic!("expected Pending r2: {filed2:?}");
    };
    assert_ne!(r1, r2);
    let mut app_r2_reuse = Invocation::new(cid("test.request@1"), params.clone());
    app_r2_reuse.idempotency_key = Some("k-app-1".into());
    app_r2_reuse.approval_of = Some(r2);
    for dry in [false, true] {
        let mut inv = app_r2_reuse.clone();
        inv.dry_run = dry;
        let b = book_hook.book.lock().unwrap().clone();
        assert_err(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &inv,
            ),
            "idempotency_mismatch",
            "args_digest_differs",
        );
    }

    // 5. Reverse (Run -> File): Human commits direct Run with key "k-run"; Agent filing with "k-run"
    //    MUST return idempotency_mismatch on BOTH dry_run=false and dry_run=true!
    let mut run_inv = Invocation::new(cid("test.request@1"), params.clone());
    run_inv.idempotency_key = Some("k-run".into());
    {
        let b = book_hook.book.lock().unwrap().clone();
        entry(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &run_inv,
            )
            .unwrap(),
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    for dry in [false, true] {
        let mut inv = asked(&run_inv);
        inv.dry_run = dry;
        let b = book_hook.book.lock().unwrap().clone();
        assert_err(
            bus.execute(
                &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &inv,
            ),
            "idempotency_mismatch",
            "args_digest_differs",
        );
    }

    // 6. End-to-end check that `extract_filed_request_id` reads `RequestFiled.body["request"]`
    //    even when `idempotency.result_json` is NULL (with `idempotency_no_result_digest()`).
    drop(bus);
    drop(router);
    drop(branch_hook);
    drop(journal);
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let db = open_write(&loc, &lock.unwrap()).unwrap();
        let no_res = idempotency_no_result_digest().to_string();
        db.connection()
            .execute(
                "UPDATE idempotency SET result_json = NULL, result_digest = ?1 WHERE branch = 'main' AND key = 'k1'",
                [no_res.as_str()],
            )
            .unwrap();
    }
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let (tx2, _rx2) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog2"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::new(AtomicUsize::new(0)),
        true,
        Arc::new(Gate::default()),
        tx2,
        None,
        None,
    );
    // Keep same live session `mcp` (still opted into `main`) and retry "k1" -> extracts `r1` from RequestFiled.request!
    let replayed_from_event = bus
        .execute(
            &Call { sessions: &sessions, channel: &mcp, view: &StaticView(head_of(&journal)), roots: &NoRoots },
            &file_inv,
        )
        .unwrap();
    assert_eq!(replayed_from_event, CommandResult::Pending { request_id: r1, entry: f1 });
}

/// Wave-2 Probe 2f regression: tampering the mutable `idempotency.args_digest` on a committed
/// `RunApproved(r1)` row to match `approval_args_digest(..., r3)` MUST fail closed with
/// `internal/invariant_violated` on BOTH `dry_run: false` and `dry_run: true`, leaving `r3`
/// `Pending` with 0 handler executions and an unchanged journal tail.
#[test]
fn tampered_approval_args_digest_cannot_replay_other_request_on_real_or_dry_run() {
    let (dir, project_root) = fixture_route_project("tamper-app-args");
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let book_hook = Arc::new(BookHook { book: Mutex::new(RequestBook::new()) });
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let calls = Arc::new(AtomicUsize::new(0));
    let (tx, _rx) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog1"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&calls),
        true,
        Arc::new(Gate::default()),
        tx,
        None,
        Some(Arc::clone(&book_hook)),
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
    let mcp_sid = branch_session_id(&mcp.session).unwrap();
    let head_of = |j: &Journal| RecordJournal::branch_head(j, MAIN).unwrap().unwrap_or(GENESIS_PREV);

    // Opt `mcp` into co-editing `main`.
    let opt_in = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, mcp_sid.as_str())),
    );
    {
        let b = book_hook.book.lock().unwrap().clone();
        entry(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &opt_in,
            )
            .unwrap(),
        );
    }

    let params = json(r#"{"target":"bore-x","count":5}"#);

    // 1. Agent files r1 with key "k-f1".
    let mut f1_inv = asked(&Invocation::new(cid("test.request@1"), params.clone()));
    f1_inv.idempotency_key = Some("k-f1".into());
    let CommandResult::Pending { request_id: r1, .. } = ({
        let b = book_hook.book.lock().unwrap().clone();
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
            &f1_inv,
        )
        .unwrap()
    }) else {
        panic!("expected Pending r1");
    };

    // 2. Human approves r1 with key "k-app1".
    let mut app1_inv = Invocation::new(cid("test.request@1"), params.clone());
    app1_inv.idempotency_key = Some("k-app1".into());
    app1_inv.approval_of = Some(r1);
    let _e_app1 = {
        let b = book_hook.book.lock().unwrap().clone();
        entry(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &app1_inv,
            )
            .unwrap(),
        )
    };
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 3. Agent files r3 with identical params and key "k-f3".
    let mut f3_inv = asked(&Invocation::new(cid("test.request@1"), params.clone()));
    f3_inv.idempotency_key = Some("k-f3".into());
    let CommandResult::Pending { request_id: r3, .. } = ({
        let b = book_hook.book.lock().unwrap().clone();
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
            &f3_inv,
        )
        .unwrap()
    }) else {
        panic!("expected Pending r3");
    };
    assert_ne!(r1, r3);
    let book_after_f3 = book_hook.book.lock().unwrap().clone();
    assert_eq!(book_after_f3.get(&r3).unwrap().state(), RequestState::Pending);
    let tail_before = RecordJournal::tail(journal.as_ref()).unwrap();

    drop(bus);
    drop(router);
    drop(branch_hook);
    drop(book_hook);
    drop(journal);

    let app_digest = |req: RequestId| -> String {
        let mut o = Obj::new();
        o.insert("approval_of".to_string(), CValue::Str(req.to_string()));
        o.insert("command".to_string(), CValue::Str("test.request@1".to_string()));
        o.insert("params".to_string(), params.clone());
        canon_digest(&CValue::Obj(o)).unwrap().to_string()
    };

    // Tamper `idempotency.args_digest` on ('main', 'k-app1') from app_digest(r1) to app_digest(r3).
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let db = open_write(&loc, &lock.unwrap()).unwrap();
        let stored: String = db
            .connection()
            .query_row("SELECT args_digest FROM idempotency WHERE branch = 'main' AND key = 'k-app1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, app_digest(r1), "self-check: stored digest must match approval_args_digest(r1)");
        let forged_r3 = app_digest(r3);
        db.connection()
            .execute(
                "UPDATE idempotency SET args_digest = ?1 WHERE branch = 'main' AND key = 'k-app1'",
                [forged_r3.as_str()],
            )
            .unwrap();
    }

    // Reopen and attempt to replay key "k-app1" with `approval_of: Some(r3)` on both real and dry_run.
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let book_hook = Arc::new(BookHook { book: Mutex::new(book_after_f3) });
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let fresh_calls = Arc::new(AtomicUsize::new(0));
    let (tx2, _rx2) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog2"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&fresh_calls),
        true,
        Arc::new(Gate::default()),
        tx2,
        None,
        Some(Arc::clone(&book_hook)),
    );

    for dry in [false, true] {
        let mut inv = Invocation::new(cid("test.request@1"), params.clone());
        inv.idempotency_key = Some("k-app1".into());
        inv.approval_of = Some(r3);
        inv.dry_run = dry;
        let b = book_hook.book.lock().unwrap().clone();
        assert_err(
            bus.execute(
                &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &inv,
            ),
            "internal",
            "invariant_violated",
        );
    }
    assert_eq!(fresh_calls.load(Ordering::SeqCst), 0);
    assert_eq!(book_hook.book.lock().unwrap().get(&r3).unwrap().state(), RequestState::Pending);
    assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap(), tail_before);
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
}

/// Wave-2 Probe 2c & Probe 2g regression: tampering a committed filing row's `result_json` to any
/// malformed canonical JSON shape (with matching forged `result_digest`) OR tampering its
/// `args_digest` to match different filing parameters MUST fail closed with
/// `internal/invariant_violated` on BOTH `dry_run: false` and `dry_run: true`, while `NULL`
/// `result_json` with `idempotency_no_result_digest()` continues to replay cleanly.
#[test]
fn tampered_filing_result_json_and_args_digest_fail_closed_on_real_and_dry_run() {
    let (dir, project_root) = fixture_route_project("tamper-file-idem");
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
    let mcp_sid = branch_session_id(&mcp.session).unwrap();
    let head_of = |j: &Journal| RecordJournal::branch_head(j, MAIN).unwrap().unwrap_or(GENESIS_PREV);

    let params1 = json(r#"{"target":"bore-file-1","count":5}"#);
    let params2 = json(r#"{"target":"bore-file-2","count":9}"#);

    let (r1, f1, book_after_f1, tail_after_f1) = {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let book_hook = Arc::new(BookHook { book: Mutex::new(RequestBook::new()) });
        let router =
            Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
        let calls = Arc::new(AtomicUsize::new(0));
        let (tx, _rx) = mpsc::channel();
        let bus = build_full_bus(
            dir.0.join("alog0"),
            Arc::clone(&journal) as Arc<dyn RecordJournal>,
            Arc::clone(&branch_hook),
            Arc::clone(&router) as Arc<dyn Router>,
            Arc::clone(&calls),
            true,
            Arc::new(Gate::default()),
            tx,
            None,
            Some(Arc::clone(&book_hook)),
        );

        let opt_in = Invocation::new(
            cid("journal.set_branch_coediting@1"),
            json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, mcp_sid.as_str())),
        );
        {
            let b = book_hook.book.lock().unwrap().clone();
            entry(
                bus.execute(
                    &Call { sessions: &sessions, channel: &gui, view: &b.view(head_of(&journal)), roots: &NoRoots },
                    &opt_in,
                )
                .unwrap(),
            );
        }

        let mut file_inv = asked(&Invocation::new(cid("test.request@1"), params1.clone()));
        file_inv.idempotency_key = Some("k1".into());
        let filed = {
            let b = book_hook.book.lock().unwrap().clone();
            bus.execute(
                &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &file_inv,
            )
            .unwrap()
        };
        let CommandResult::Pending { request_id: r1, entry: f1 } = filed else {
            panic!("expected Pending r1: {filed:?}");
        };
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let book_snapshot = book_hook.book.lock().unwrap().clone();
        let tail_snapshot = RecordJournal::tail(journal.as_ref()).unwrap();
        (r1, f1, book_snapshot, tail_snapshot)
    };

    // Probe 2c: 4 malformed canonical result_json payloads with forged matching result_digest.
    let bad_payloads = [
        json(r#"{"request_id":123}"#),
        json("123"),
        json("{}"),
        json(&format!(r#"{{"extra":1,"request_id":"{r1}"}}"#)),
    ];
    for (idx, bad_val) in bad_payloads.iter().enumerate() {
        let bytes = to_canonical_bytes(bad_val).unwrap();
        let dg = digest_bytes(&bytes).to_string();
        {
            let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
            let db = open_write(&loc, &lock.unwrap()).unwrap();
            db.connection()
                .execute(
                    "UPDATE idempotency SET result_json = ?1, result_digest = ?2 \
                     WHERE branch = 'main' AND key = 'k1'",
                    (bytes.as_slice(), dg.as_str()),
                )
                .unwrap();
        }
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let book_hook = Arc::new(BookHook { book: Mutex::new(book_after_f1.clone()) });
        let router =
            Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
        let calls = Arc::new(AtomicUsize::new(0));
        let (tx, _rx) = mpsc::channel();
        let bus = build_full_bus(
            dir.0.join(format!("alog-bad-{idx}")),
            Arc::clone(&journal) as Arc<dyn RecordJournal>,
            Arc::clone(&branch_hook),
            Arc::clone(&router) as Arc<dyn Router>,
            Arc::clone(&calls),
            true,
            Arc::new(Gate::default()),
            tx,
            None,
            Some(Arc::clone(&book_hook)),
        );
        for dry in [false, true] {
            let mut inv = asked(&Invocation::new(cid("test.request@1"), params1.clone()));
            inv.idempotency_key = Some("k1".into());
            inv.dry_run = dry;
            let b = book_hook.book.lock().unwrap().clone();
            assert_err(
                bus.execute(
                    &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
                    &inv,
                ),
                "internal",
                "invariant_violated",
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap(), tail_after_f1);
    }

    // NULL positive control: result_json = NULL with idempotency_no_result_digest() replays cleanly.
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let db = open_write(&loc, &lock.unwrap()).unwrap();
        let no_res = idempotency_no_result_digest().to_string();
        db.connection()
            .execute(
                "UPDATE idempotency SET result_json = NULL, result_digest = ?1 \
                 WHERE branch = 'main' AND key = 'k1'",
                [no_res.as_str()],
            )
            .unwrap();
    }
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let book_hook = Arc::new(BookHook { book: Mutex::new(book_after_f1.clone()) });
        let router =
            Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
        let calls = Arc::new(AtomicUsize::new(0));
        let (tx, _rx) = mpsc::channel();
        let bus = build_full_bus(
            dir.0.join("alog-null"),
            Arc::clone(&journal) as Arc<dyn RecordJournal>,
            Arc::clone(&branch_hook),
            Arc::clone(&router) as Arc<dyn Router>,
            Arc::clone(&calls),
            true,
            Arc::new(Gate::default()),
            tx,
            None,
            Some(Arc::clone(&book_hook)),
        );
        let mut real_inv = asked(&Invocation::new(cid("test.request@1"), params1.clone()));
        real_inv.idempotency_key = Some("k1".into());
        let b = book_hook.book.lock().unwrap().clone();
        assert_eq!(
            bus.execute(
                &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &real_inv,
            )
            .unwrap(),
            CommandResult::Pending { request_id: r1, entry: f1 }
        );
        let mut dry_inv = real_inv;
        dry_inv.dry_run = true;
        assert_eq!(
            bus.execute(
                &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
                &dry_inv,
            )
            .unwrap(),
            CommandResult::WouldFile { command: cid("test.request@1") }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    // Probe 2g: same-branch `File` args_digest tamper from params1 to params2 MUST fail closed.
    let filing_digest = |p: &CValue| -> String {
        let mut inner = Obj::new();
        inner.insert("command".to_string(), CValue::Str("test.request@1".to_string()));
        inner.insert("params".to_string(), p.clone());
        let mut outer = Obj::new();
        outer.insert("command".to_string(), CValue::Str("request.file_request@1".to_string()));
        outer.insert("params".to_string(), CValue::Obj(inner));
        canon_digest(&CValue::Obj(outer)).unwrap().to_string()
    };
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let db = open_write(&loc, &lock.unwrap()).unwrap();
        let stored: String = db
            .connection()
            .query_row("SELECT args_digest FROM idempotency WHERE branch = 'main' AND key = 'k1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, filing_digest(&params1), "self-check: stored digest must match filing_args_digest(params1)");
        let forged_p2 = filing_digest(&params2);
        db.connection()
            .execute(
                "UPDATE idempotency SET args_digest = ?1 WHERE branch = 'main' AND key = 'k1'",
                [forged_p2.as_str()],
            )
            .unwrap();
    }
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let book_hook = Arc::new(BookHook { book: Mutex::new(book_after_f1) });
        let router =
            Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
        let calls = Arc::new(AtomicUsize::new(0));
        let (tx, _rx) = mpsc::channel();
        let bus = build_full_bus(
            dir.0.join("alog-p2g"),
            Arc::clone(&journal) as Arc<dyn RecordJournal>,
            Arc::clone(&branch_hook),
            Arc::clone(&router) as Arc<dyn Router>,
            Arc::clone(&calls),
            true,
            Arc::new(Gate::default()),
            tx,
            None,
            Some(Arc::clone(&book_hook)),
        );
        for dry in [false, true] {
            let mut inv = asked(&Invocation::new(cid("test.request@1"), params2.clone()));
            inv.idempotency_key = Some("k1".into());
            inv.dry_run = dry;
            let b = book_hook.book.lock().unwrap().clone();
            assert_err(
                bus.execute(
                    &Call { sessions: &sessions, channel: &mcp, view: &b.view(head_of(&journal)), roots: &NoRoots },
                    &inv,
                ),
                "internal",
                "invariant_violated",
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(RecordJournal::tail(journal.as_ref()).unwrap(), tail_after_f1);
        assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
    }
}

/// Finding #3: `branch_session_id` encodes ALL 10 valid `SessionKey` shapes into ASCII
/// `SESSION_PATTERN` (`<= 128` bytes), isolates distinct `SessionTable` instances in-process,
/// and prevents a fresh post-restart session reusing the same display label from inheriting
/// persisted `CoeditingSet` opt-in on `main`.
#[test]
fn branch_session_id_encodes_all_valid_session_keys_and_isolates_tables_and_restarts() {
    // 1. All 10 valid SessionKey shapes (spaces, slashes, leading -/./_/:, NFC Unicode, lengths 125/127/256).
    let mut sessions = SessionTable::new();
    // Advance session number to >= 100 so 125-byte label tests multi-digit numbers too.
    for _ in 0..99 {
        let _ = sessions.open_session(SessionId::new("pad").unwrap()).unwrap();
    }
    let labels = [
        "Claude Code".to_string(),
        "mcp/claude".to_string(),
        "-leading-dash".to_string(),
        ".leading-dot".to_string(),
        "_leading-under".to_string(),
        ":leading-colon".to_string(),
        "mcp-café".to_string(),
        "a".repeat(125),
        "b".repeat(127),
        "c".repeat(256),
    ];
    let mut seen = BTreeSet::new();
    for label in &labels {
        let key = sessions.open_session(SessionId::new(label).unwrap()).unwrap();
        let sid = branch_session_id(&key).unwrap();
        assert!(sid.as_str().len() <= 128, "len {} for {label:?}", sid.as_str().len());
        assert!(sid.as_str().is_ascii(), "non-ASCII sid for {label:?}");
        assert!(seen.insert(sid.as_str().to_string()), "collision on {label:?}");
    }
    assert_eq!(seen.len(), 10);

    // 2. Two distinct SessionTables in-process opening identical labels at number=1 never collide.
    let mut t1 = SessionTable::new();
    let mut t2 = SessionTable::new();
    let k1 = t1.open_session(SessionId::new("mcp-claude").unwrap()).unwrap();
    let k2 = t2.open_session(SessionId::new("mcp-claude").unwrap()).unwrap();
    assert_eq!((k1.number(), k2.number()), (1, 1));
    assert_ne!(branch_session_id(&k1).unwrap(), branch_session_id(&k2).unwrap());

    // 3. Full reopen/restart isolation: a brand-new SessionTable after reopen opening "mcp-claude"
    //    (number=1) MUST NOT inherit persisted co-editing opt-in on `main`!
    let (dir, project_root) = fixture_route_project("restart-coedit-isolation");
    let old_sid;
    let h_after_first_run;
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let router =
            Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
        let bus = build_bus_on(
            dir.0.join("alog1"),
            Arc::clone(&journal) as Arc<dyn RecordJournal>,
            Arc::clone(&branch_hook),
            Arc::clone(&router) as Arc<dyn Router>,
            Arc::new(AtomicUsize::new(0)),
            false,
        );
        let mut s1 = SessionTable::new();
        let mcp1 = mcp_channel(&mut s1, "mcp-claude", "agent-1", "Claude Code");
        let gui1 = channel(&mut s1, ChannelKind::Gui, "gui-alice", "alice");
        old_sid = branch_session_id(&mcp1.session).unwrap();
        assert_eq!(mcp1.session.number(), 1);
        let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };
        let opt_in = Invocation::new(
            cid("journal.set_branch_coediting@1"),
            json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, old_sid.as_str())),
        );
        entry(
            bus.execute(&Call { sessions: &s1, channel: &gui1, view: &main_view, roots: &NoRoots }, &opt_in).unwrap(),
        );
        h_after_first_run = entry(
            bus.execute(&Call { sessions: &s1, channel: &mcp1, view: &main_view, roots: &NoRoots }, &write("run1", 1))
                .unwrap(),
        );
        assert!(load_header_by_hash(&journal, h_after_first_run).agent_coedited);
    }

    // Reopen from disk with a brand-new SessionTable opening the exact same label ("mcp-claude", number=1).
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let bus = build_bus_on(
        dir.0.join("alog2"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::new(AtomicUsize::new(0)),
        false,
    );
    let mut s2 = SessionTable::new();
    let mcp2 = mcp_channel(&mut s2, "mcp-claude", "agent-1", "Claude Code");
    assert_eq!(mcp2.session.number(), 1);
    let new_sid = branch_session_id(&mcp2.session).unwrap();
    assert_ne!(new_sid, old_sid, "post-restart session must have a distinct branch_session_id");

    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };
    let e2 = entry(
        bus.execute(&Call { sessions: &s2, channel: &mcp2, view: &main_view, roots: &NoRoots }, &write("run2", 2))
            .unwrap(),
    );
    // Must land on agent/claude-code/1 (NOT main) with agent_coedited == false!
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(h_after_first_run));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/1").unwrap(), Some(e2));
    assert!(!load_header_by_hash(&journal, e2).agent_coedited);
}

/// Finding #4 (bus reopen): Deleting the CAS payload blob of a `journal.set_branch_coediting@1`
/// revocation entry causes `BranchHook::from_journal` to fail closed (never silently resurrecting
/// revoked co-editing permissions).
#[test]
fn branch_hook_from_journal_fails_closed_when_coediting_revocation_blob_missing() {
    let (dir, project_root) = fixture_route_project("reopen-missing-revoke-blob");
    let revoke_hash: EntryHash;
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let router =
            Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
        let bus = build_bus_on(
            dir.0.join("alog"),
            Arc::clone(&journal) as Arc<dyn RecordJournal>,
            Arc::clone(&branch_hook),
            Arc::clone(&router) as Arc<dyn Router>,
            Arc::new(AtomicUsize::new(0)),
            false,
        );
        let mut sessions = SessionTable::new();
        let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
        let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
        let sid = branch_session_id(&mcp.session).unwrap();
        let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };
        let grant = Invocation::new(
            cid("journal.set_branch_coediting@1"),
            json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, sid.as_str())),
        );
        entry(
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &grant)
                .unwrap(),
        );
        let revoke = Invocation::new(
            cid("journal.set_branch_coediting@1"),
            json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":false}}"#, sid.as_str())),
        );
        revoke_hash = entry(
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &revoke)
                .unwrap(),
        );
    }

    // Delete ONLY the CAS payload blob of the revocation entry on disk.
    let (loc, _) = ProjectLocation::open(&project_root, OpenMode::Read).unwrap();
    let db = open_read(&loc).unwrap();
    let digest_s: String = db
        .connection()
        .query_row(
            "SELECT digest FROM entry_blobs WHERE entry_hash = ?1 AND role = ?2",
            [revoke_hash.to_string().as_str(), ROLE_PAYLOAD],
            |r| r.get(0),
        )
        .unwrap();
    drop(db);
    let hex = digest_s.strip_prefix("sha256:").unwrap();
    let blob_path = project_root.join("blobs").join("sha256").join(&hex[..2]).join(&hex[2..4]).join(hex);
    std::fs::remove_file(&blob_path).unwrap();

    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Journal::open(loc, lock.unwrap(), STREAM).unwrap();
    assert_err(BranchHook::from_journal(&journal), "internal", "journal_unavailable");
}

/// Finding #5: `BranchHook` (`Watch::All` + `set_head`) stays bit-for-bit identical to
/// `Journal::replay_branches()` across mixed commits (`main` W2, `CoeditingSet`, agent 2nd commit),
/// AND lazily forking an agent branch from a freshly created empty human branch `feature/x` at
/// `h3` forks from `h3` (NOT `GENESIS_PREV`), succeeding with `view = h3`.
#[test]
fn branch_hook_stays_in_sync_with_replay_branches_and_forks_empty_human_branch() {
    let (dir, project_root) = fixture_route_project("hook-sync-empty-fork");
    let h3 = fixture_expected_head();
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let (tx, _rx) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::new(AtomicUsize::new(0)),
        false,
        Arc::new(Gate::default()),
        tx,
        None,
        None,
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
    let sid = branch_session_id(&mcp.session).unwrap();
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };

    // 1. Ordinary W2 commit on main -> BranchHook == replay_branches.
    let h4 = entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &write("m4", 4))
            .unwrap(),
    );
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());
    assert_eq!(branch_hook.branches().unwrap().head(MAIN), Some(fid_types::Digest::from_bytes(h4.0)));

    // 2. CoeditingSet grant + agent co-edited write + revoke on main -> BranchHook == replay_branches.
    let grant = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, sid.as_str())),
    );
    entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &grant).unwrap(),
    );
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());

    entry(
        bus.execute(&Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots }, &write("coed", 5))
            .unwrap(),
    );
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());

    let revoke = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":false}}"#, sid.as_str())),
    );
    let h_revoke = entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &revoke).unwrap(),
    );
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());
    assert_ne!(h_revoke, h3);

    // 3. Human creates a brand-new empty branch `feature/x` at `main`'s latest head `h_revoke`
    //    (proving `BranchHook` updated `main`'s head after W2 + CoeditingSet so `plan_create`'s
    //    `knows_head` accepts `h_revoke`, and `feature/x` has 0 direct entries in SQLite!).
    let create_fx = Invocation::new(
        cid("journal.create_branch@1"),
        json(&format!(r#"{{"name":"feature/x","from":"{h_revoke}"}}"#)),
    );
    entry(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &create_fx)
            .unwrap(),
    );
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "feature/x").unwrap(), None);
    assert_eq!(branch_hook.branches().unwrap().head("feature/x"), Some(fid_types::Digest::from_bytes(h_revoke.0)));

    // 4. Agent opens `feature/x`: view=GENESIS_PREV must fail with conflict/head_moved (NEVER fork
    //    from GENESIS_PREV!), while view=h_revoke succeeds with logical_parent == Some(h_revoke)
    //    and created_from == Some(h_revoke).
    router.open_branch(&mcp.session, bname("feature/x")).unwrap();
    assert_err(
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &StaticView(GENESIS_PREV), roots: &NoRoots },
            &write("bad-genesis", 1),
        ),
        "conflict",
        "head_moved",
    );
    let a1 = entry(
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &StaticView(h_revoke), roots: &NoRoots },
            &write("forked-from-fx", 1),
        )
        .unwrap(),
    );
    let hdr1 = load_header_by_hash(&journal, a1);
    assert_eq!(hdr1.branch, "agent/claude-code/1");
    assert_eq!(hdr1.logical_parent, Some(h_revoke));
    let table = branch_hook.branches().unwrap();
    let ab = table.get("agent/claude-code/1").unwrap();
    assert_eq!(ab.created_from, Some(fid_types::Digest::from_bytes(h_revoke.0)));
    assert_eq!(ab.head, fid_types::Digest::from_bytes(a1.0));
    assert_eq!(table, journal.replay_branches().unwrap());

    // 5. Second commit on agent/claude-code/1 updates head and stays in exact sync with replay_branches.
    let a2 = entry(
        bus.execute(
            &Call { sessions: &sessions, channel: &mcp, view: &StaticView(a1), roots: &NoRoots },
            &write("agent-second", 2),
        )
        .unwrap(),
    );
    assert_eq!(branch_hook.branches().unwrap().head("agent/claude-code/1"), Some(fid_types::Digest::from_bytes(a2.0)));
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());
}

/// Finding #6 (bus-level): Tampering `idempotency.entry_hash` on `("main", "k-main")` to point
/// to a valid committed entry on `agent/claude-code/1` fails closed on `Bus::execute`.
#[test]
fn cross_branch_idempotency_entry_hash_tamper_fails_closed_on_bus() {
    let (dir, project_root) = fixture_route_project("idem-cross-branch-bus");
    let mut inv_main = write("main-op", 1);
    inv_main.idempotency_key = Some("k-main".into());
    let agent_hash: EntryHash;
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let router =
            Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
        let bus = build_bus_on(
            dir.0.join("alog1"),
            Arc::clone(&journal) as Arc<dyn RecordJournal>,
            Arc::clone(&branch_hook),
            Arc::clone(&router) as Arc<dyn Router>,
            Arc::new(AtomicUsize::new(0)),
            true,
        );
        let mut sessions = SessionTable::new();
        let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
        let mcp = mcp_channel(&mut sessions, "mcp-claude", "agent-1", "Claude Code");
        let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };
        entry(
            bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &inv_main)
                .unwrap(),
        );
        let mut inv_agent = write("agent-op", 2);
        inv_agent.idempotency_key = Some("k-agent".into());
        agent_hash = entry(
            bus.execute(&Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots }, &inv_agent)
                .unwrap(),
        );
    }

    // Tamper `idempotency` so ('main', 'k-main') points to `agent/claude-code/1`'s entry.
    {
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let db = open_write(&loc, &lock.unwrap()).unwrap();
        db.connection()
            .execute(
                "UPDATE idempotency SET entry_hash = ?1 WHERE branch = 'main' AND key = 'k-main'",
                [agent_hash.to_string().as_str()],
            )
            .unwrap();
    }

    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let calls = Arc::new(AtomicUsize::new(0));
    let bus = build_bus_on(
        dir.0.join("alog2"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::clone(&calls),
        true,
    );
    let mut sessions = SessionTable::new();
    let gui = channel(&mut sessions, ChannelKind::Gui, "gui-alice", "alice");
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };

    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &gui, view: &main_view, roots: &NoRoots }, &inv_main),
        "internal",
        "journal_unavailable",
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// Finding #7 (Part A): `dry_run: true` and pre-commit failures (`expected_head_mismatch`,
/// invalid idempotency key, handler failure) MUST roll back tentative agent-branch reservations
/// so `agent_branch_of(S1) == None`, `S2` allocates `agent/<client>/1`, and a subsequent
/// `set_agent_client` update on `S1` takes effect.
#[test]
fn dry_run_and_failed_first_commits_roll_back_agent_branch_reservation() {
    let (dir, project_root) = fixture_route_project("rollback-reservation");
    let h3 = fixture_expected_head();
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let (tx, _rx) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::new(AtomicUsize::new(0)),
        false,
        Arc::new(Gate::default()),
        tx,
        None,
        None,
    );
    let mut sessions = SessionTable::new();
    let s1 = channel(&mut sessions, ChannelKind::Mcp, "mcp-s1", "agent-1");
    router.set_agent_client(&s1.session, "Alpha").unwrap();
    let s2 = mcp_channel(&mut sessions, "mcp-s2", "agent-2", "Alpha");
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };

    // 1. dry_run: true W2 write leaves agent_branch_of(s1) == None.
    let mut dry_w = write("dry-w", 1);
    dry_w.dry_run = true;
    assert!(matches!(
        bus.execute(&Call { sessions: &sessions, channel: &s1, view: &main_view, roots: &NoRoots }, &dry_w).unwrap(),
        CommandResult::DryRun { .. }
    ));
    assert_eq!(router.agent_branch_of(&s1.session).unwrap(), None);

    // 2. dry_run: true pending filing leaves agent_branch_of(s1) == None.
    let mut dry_f = asked(&Invocation::new(cid("test.request@1"), json(r#"{"target":"dry-f","count":1}"#)));
    dry_f.dry_run = true;
    assert_eq!(
        bus.execute(&Call { sessions: &sessions, channel: &s1, view: &main_view, roots: &NoRoots }, &dry_f).unwrap(),
        CommandResult::WouldFile { command: cid("test.request@1") }
    );
    assert_eq!(router.agent_branch_of(&s1.session).unwrap(), None);

    // 3. expected_head_mismatch rolls back tentative reservation.
    let mut bad_head = write("bad-head", 1);
    bad_head.expected_head = Some(GENESIS_PREV);
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &s1, view: &main_view, roots: &NoRoots }, &bad_head),
        "conflict",
        "expected_head_mismatch",
    );
    assert_eq!(router.agent_branch_of(&s1.session).unwrap(), None);

    // 4. Invalid whitespace-only idempotency key rolls back tentative reservation.
    let mut bad_key = write("bad-key", 1);
    bad_key.idempotency_key = Some("   ".into());
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &s1, view: &main_view, roots: &NoRoots }, &bad_key),
        "validation",
        "schema",
    );
    assert_eq!(router.agent_branch_of(&s1.session).unwrap(), None);

    // 5. Handler error rolls back tentative reservation.
    assert_err(
        bus.execute(&Call { sessions: &sessions, channel: &s1, view: &main_view, roots: &NoRoots }, &write("fail", 1)),
        "internal",
        "handler_failed",
    );
    assert_eq!(router.agent_branch_of(&s1.session).unwrap(), None);

    // S2 of "Alpha" MUST get agent/alpha/1 (not /2!).
    let e_s2 = entry(
        bus.execute(&Call { sessions: &sessions, channel: &s2, view: &main_view, roots: &NoRoots }, &write("s2", 2))
            .unwrap(),
    );
    assert_eq!(router.agent_branch_of(&s2.session).unwrap(), Some(bname("agent/alpha/1")));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/alpha/1").unwrap(), Some(e_s2));

    // Updating S1's bound client name to "Beta" takes effect cleanly -> agent/beta/1!
    router.set_agent_client(&s1.session, "Beta").unwrap();
    let e_s1 = entry(
        bus.execute(&Call { sessions: &sessions, channel: &s1, view: &main_view, roots: &NoRoots }, &write("s1", 3))
            .unwrap(),
    );
    assert_eq!(router.agent_branch_of(&s1.session).unwrap(), Some(bname("agent/beta/1")));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/beta/1").unwrap(), Some(e_s1));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(h3));
}

/// Finding #7 (Part B): Calling `close_session(S1)` while `S1`'s first commit is still in flight
/// inside its handler MUST keep `agent/<client>/1` reserved until `S1` finishes, so a concurrent
/// `S2` allocates `agent/<client>/2` with zero collision onto `/1`.
#[test]
fn close_session_during_in_flight_first_commit_prevents_branch_collision() {
    let (dir, project_root) = fixture_route_project("inflight-close-session");
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let branch_hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let router = Arc::new(SessionRouter::with_branches(bname(MAIN), Arc::clone(&branch_hook) as Arc<dyn BranchState>));
    let write_gate = Arc::new(Gate::default());
    let (entered_tx, entered_rx) = mpsc::channel();
    let bus = build_full_bus(
        dir.0.join("alog"),
        Arc::clone(&journal) as Arc<dyn RecordJournal>,
        Arc::clone(&branch_hook),
        Arc::clone(&router) as Arc<dyn Router>,
        Arc::new(AtomicUsize::new(0)),
        false,
        Arc::clone(&write_gate),
        entered_tx,
        None,
        None,
    );
    let mut sessions = SessionTable::new();
    let s1 = mcp_channel(&mut sessions, "mcp-s1", "agent-1", "Claude Code");
    let s2 = mcp_channel(&mut sessions, "mcp-s2", "agent-2", "Claude Code");
    let main_view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };

    let (e1, e2) = std::thread::scope(|s| {
        // S1 reserves agent/claude-code/1 and pauses inside its handler before committing.
        let t1 = s.spawn(|| {
            entry(
                bus.execute(
                    &Call { sessions: &sessions, channel: &s1, view: &main_view, roots: &NoRoots },
                    &write("block-s1-first", 1),
                )
                .unwrap(),
            )
        });
        assert_eq!(entered_rx.recv_timeout(Duration::from_secs(10)).unwrap(), "block-s1-first");

        // Close S1 mid-handler!
        router.close_session(&s1.session).unwrap();
        assert_eq!(router.agent_branch_of(&s1.session).unwrap(), None);

        // S2 commits concurrently while S1 has NOT yet written agent/claude-code/1 to SQLite ->
        // S2 MUST get agent/claude-code/2 (ZERO collision onto /1!).
        let e2 = entry(
            bus.execute(
                &Call { sessions: &sessions, channel: &s2, view: &main_view, roots: &NoRoots },
                &write("s2-clean", 2),
            )
            .unwrap(),
        );
        assert_eq!(router.agent_branch_of(&s2.session).unwrap(), Some(bname("agent/claude-code/2")));
        assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/2").unwrap(), Some(e2));

        // Release S1 -> S1 finishes committing cleanly on agent/claude-code/1.
        write_gate.release();
        let e1 = t1.join().unwrap();
        (e1, e2)
    });

    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/1").unwrap(), Some(e1));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), "agent/claude-code/2").unwrap(), Some(e2));
    assert_eq!(router.agent_branch_of(&s1.session).unwrap(), None, "closed S1 stays unbound");
    assert_eq!(branch_hook.branches().unwrap(), journal.replay_branches().unwrap());
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);
}

// ------------------------------------------------------------------ the branch of a program run (D-072)

const RUN_BRANCH: &str = "run/01900000-0000-7000-8000-000000000001";

/// `journal.create_branch@1`: the branch of a run for the host that starts one, else the plain command.
struct CreateHandler(Arc<BranchHook>);

impl Handler for CreateHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let CValue::Obj(p) = params.value() else { panic!("params not object") };
        let (Some(CValue::Str(name)), Some(CValue::Str(from))) = (p.get("name"), p.get("from")) else { panic!() };
        let table = self.0.branches().map_err(HandlerError::Refused)?;
        let known = |_: &fid_types::Digest| true;
        let planned = if ctx.for_run() {
            plan_run_branch(&table, name, from, &known)
        } else {
            plan_create(&table, name, from, &known)
        };
        let e = planned.map_err(|e| HandlerError::Failed(Detail::new(&e.to_string())))?;
        Ok(vec![Event::new(EventType::new(e.type_id()).unwrap(), e.body())])
    }
}

/// `program.run@1` as far as the bus reads it: `RunStarted` with who started the run.
struct StartHandler;

impl Handler for StartHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let record = CValue::Obj(Obj::from([("principal".to_string(), ctx.principal().reference().to_value())]));
        let body = CValue::Obj(Obj::from([("record".to_string(), record)]));
        Ok(vec![Event::new(EventType::new("RunStarted").unwrap(), body)])
    }
}

/// A bus whose sessions have `open` as their branch, with the commands above.
fn run_bus(alog: PathBuf, journal: &Arc<Journal>, hook: &Arc<BranchHook>, open: &str) -> Bus {
    let mut all = defs_with_branch_cmds();
    let start = all.iter().find(|d| d.id == "test.write").unwrap().to_value();
    let CValue::Obj(mut start) = start else { panic!("a command is an object") };
    start.insert("id".into(), CValue::Str("program.run".into()));
    start.insert("effects".into(), CValue::Arr(vec![CValue::Str("RunStarted".into())]));
    all.push(CommandDef::from_value(CValue::Obj(start.clone())).unwrap());
    start.insert("id".into(), CValue::Str("project.finalise_run".into()));
    start.insert("mcp_projection".into(), CValue::Str("never".into()));
    all.push(CommandDef::from_value(CValue::Obj(start.clone())).unwrap());
    start.insert("id".into(), CValue::Str("test.hidden".into()));
    all.push(CommandDef::from_value(CValue::Obj(start)).unwrap());
    let mut handlers = HandlerSet::new();
    for d in all.clone() {
        let handler: Box<dyn Handler> = match d.id.as_str() {
            CREATE_BRANCH => Box::new(CreateHandler(Arc::clone(hook))),
            "program.run" | "project.finalise_run" | "test.hidden" => Box::new(StartHandler),
            _ => Box::new(ResultWriteHandler { calls: Arc::default(), return_result: false }),
        };
        handlers.register(d, handler).unwrap();
    }
    let catalogue =
        Catalogue::from_json(&std::fs::read(root().join("fixtures/core/bus/unit/catalogue.json")).unwrap()).unwrap();
    let table = CommandTable::build(MANIFEST, with_requests(all), catalogue, &ContextTypes::new()).unwrap();
    assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());
    let activity = Arc::new(ActivityLog::new(alog, ActivityLogConfig::default(), manifests()));
    let router = SessionRouter::with_branches(bname(open), Arc::clone(hook) as Arc<dyn BranchState>);
    let mut bus = Bus::new(BusParts {
        table: Arc::new(table),
        handlers,
        router: Arc::new(router),
        journal: Arc::clone(journal) as Arc<dyn RecordJournal>,
        streams: Streams::with_flag(activity, Arc::new(RecordingFlag::new())),
        env: Arc::new(Env { mono: AtomicU64::new(1) }) as Arc<dyn BusEnv>,
        stream: STREAM.to_string(),
        manifests: manifests(),
    });
    bus.register_hook(Arc::clone(hook) as Arc<dyn CommitHook>);
    bus.set_branch_state(Arc::clone(hook) as Arc<dyn BranchState>);
    bus
}

/// D-072: the branch of a program run is the agent's own if that agent started the run, which the first entry
/// there says. Only the start of a run makes such a branch, and only `program.run` begins it.
#[test]
fn a_run_branch_belongs_to_the_agent_that_started_the_run() {
    let (dir, project_root) = fixture_route_project("run-branch");
    let main_head = fixture_expected_head();
    let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
    let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
    let hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
    let project = run_bus(dir.0.join("alog1"), &journal, &hook, MAIN);
    let running = run_bus(dir.0.join("alog2"), &journal, &hook, RUN_BRANCH);
    let mut sessions = SessionTable::new();
    let mine = mcp_channel(&mut sessions, "mcp-1", "agent-1", "Claude Code");
    let other = mcp_channel(&mut sessions, "mcp-2", "agent-2", "Claude Code");
    let view = |branch: &str| LiveView { journal: Arc::clone(&journal), branch: branch.to_string() };
    let on = |bus: &Bus, ch: &TestChannel, branch: &str, inv: &Invocation| {
        bus.execute(&Call { sessions: &sessions, channel: ch, view: &view(branch), roots: &NoRoots }, inv)
    };
    let from = fid_types::Digest::from_bytes(main_head.0).to_string();
    let create = |name: &str, for_run: bool| Invocation {
        for_run,
        ..Invocation::new(cid("journal.create_branch@1"), json(&format!(r#"{{"from":"{from}","name":"{name}"}}"#)))
    };
    let start = Invocation { command: cid("program.run@1"), ..write("part", 1) };

    // A plain command makes no such branch, and the start of a run makes no other.
    assert!(on(&project, &mine, MAIN, &create(RUN_BRANCH, false)).is_err());
    assert!(on(&project, &mine, MAIN, &create("side", true)).is_err());
    assert!(on(&project, &mine, MAIN, &create("run/mine", true)).is_err());
    assert!(hook.branches().unwrap().get(RUN_BRANCH).is_none());

    entry(on(&project, &mine, MAIN, &create(RUN_BRANCH, true)).unwrap());
    let refused = |r| assert_err(r, "policy", "agent_write_forbidden");
    refused(on(&running, &mine, RUN_BRANCH, &write("bore", 1)));
    let forked = StaticView(main_head);
    let at_fork = Call { sessions: &sessions, channel: &mine, view: &forked, roots: &NoRoots };
    let first = entry(running.execute(&at_fork, &start).unwrap());
    let second = entry(on(&running, &mine, RUN_BRANCH, &write("bore", 1)).unwrap());
    let header = load_header_by_hash(&journal, second);
    assert_eq!((header.branch.as_str(), header.logical_parent), (RUN_BRANCH, Some(first)));
    assert!(!header.agent_coedited);

    // The outcome is written by a command that the agent does not see: the host sends it. No other hidden
    // command goes that way.
    let hidden = |command: &str, for_run| Invocation { command: cid(command), for_run, ..write("part", 1) };
    let unknown = |r| assert_err(r, "not_found", "unknown_command");
    unknown(on(&running, &mine, RUN_BRANCH, &hidden("project.finalise_run@1", false)));
    unknown(on(&running, &mine, RUN_BRANCH, &hidden("test.hidden@1", true)));
    refused(on(&running, &other, RUN_BRANCH, &hidden("project.finalise_run@1", true)));
    let second = entry(on(&running, &mine, RUN_BRANCH, &hidden("project.finalise_run@1", true)).unwrap());

    // Another agent writes nothing there, not by starting a run on it either.
    refused(on(&running, &other, RUN_BRANCH, &write("bore", 2)));
    refused(on(&running, &other, RUN_BRANCH, &start));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), RUN_BRANCH).unwrap(), Some(second));
    assert_eq!(RecordJournal::branch_head(journal.as_ref(), MAIN).unwrap(), Some(main_head));
    assert_eq!(journal.verify_chain(&VerifyOptions::default()).unwrap().failure, None);

    // The branches are the same when the project is read again.
    let again = BranchHook::from_journal(&journal).unwrap();
    assert_eq!(again.branches().unwrap(), hook.branches().unwrap());
}

/// AC-8: a caller that gives up leaves the queue at once, and the others keep their order.
#[test]
fn ac8_a_cancelled_writer_leaves_the_queue() {
    let locks = BranchLocks::new();
    let main = bname(MAIN);
    let first = locks.acquire(&main).unwrap();
    let source = Arc::new(fid_bus::CancelSource::new());
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut joins = Vec::new();
    for i in 1..=3u64 {
        let (mine, main, order, token) = (locks.clone(), main.clone(), Arc::clone(&order), source.token());
        joins.push(std::thread::spawn(move || {
            let token = if i == 2 { token } else { fid_bus::CancelToken::never() };
            let ticket = mine.acquire_unless(&main, &token);
            if ticket.is_ok() {
                order.lock().unwrap().push(i);
            }
            ticket.map(drop).map_err(|e| e.code().as_str())
        }));
        while locks.queued(MAIN) < i + 1 {
            std::thread::yield_now();
        }
    }
    let asked = std::time::Instant::now();
    source.cancel();
    assert_eq!(joins.remove(1).join().unwrap(), Err("cancelled"));
    assert!(asked.elapsed() < std::time::Duration::from_millis(200));
    assert_eq!(locks.queued(MAIN), 3);
    assert!(order.lock().unwrap().is_empty(), "the branch is still held");
    drop(first);
    for j in joins {
        assert_eq!(j.join().unwrap(), Ok(()));
    }
    assert_eq!(*order.lock().unwrap(), vec![1, 3]);
    assert_eq!(locks.queued(MAIN), 0);
    // The last in the queue gives up: nobody waits for its turn, and the next caller gets one.
    let held = locks.acquire(&main).unwrap();
    let source = fid_bus::CancelSource::new();
    let (mine, name, token) = (locks.clone(), main.clone(), source.token());
    let last = std::thread::spawn(move || mine.acquire_unless(&name, &token).is_err());
    while locks.queued(MAIN) < 2 {
        std::thread::yield_now();
    }
    source.cancel();
    assert!(last.join().unwrap());
    assert_eq!(locks.queued(MAIN), 1);
    drop(held);
    assert_eq!(locks.queued(MAIN), 0);
    drop(locks.acquire(&main).unwrap());

    // A flag of a caller that panics counts as set.
    struct Panics;
    impl fid_bus_api::CancelFlag for Panics {
        fn is_cancelled(&self) -> bool {
            panic!("the panic of this test")
        }
    }
    let token = fid_bus::CancelToken::of(Arc::new(Panics));
    assert_eq!(locks.acquire_unless(&main, &token).unwrap_err().code().as_str(), "cancelled");
    assert_eq!(locks.queued(MAIN), 0);
    drop(locks.acquire(&main).unwrap());
}

/// STAGE REQ-016, AC-15: nothing is done ahead for a call that is refused or was committed before, and
/// what was done is recorded, also when the source of a new agent branch has moved meanwhile.
#[test]
fn ac15_a_deed_ahead_is_recorded_or_not_done() {
    let key = |mut inv: Invocation, key: &str| {
        inv.idempotency_key = Some(key.to_string());
        inv
    };
    let at = |head| {
        let mut inv = write("asks", 1);
        inv.expected_head = Some(head);
        inv
    };
    let head = fixture_expected_head();
    // The call, whether an agent makes it, the deeds, and the code of the refusal.
    let cases = [
        (key(write("asks", 1), "used"), false, 0, Some("idempotency_mismatch")),
        (key(write("asks", 1), ""), false, 0, Some("validation")),
        (key(write("asks", 1), "new"), false, 1, None),
        (at(GENESIS_PREV), false, 0, Some("conflict")),
        (at(GENESIS_PREV), true, 0, Some("conflict")),
        (at(head), true, 1, None),
        (write("asks slowly", 1), true, 1, None),
    ];
    for (n, (inv, agent, deeds, refused)) in cases.into_iter().enumerate() {
        let (dir, project_root) = fixture_route_project(&format!("deed-{n}"));
        let (loc, lock) = ProjectLocation::open(&project_root, OpenMode::Write).unwrap();
        let journal = Arc::new(Journal::open(loc, lock.unwrap(), STREAM).unwrap());
        let hook = Arc::new(BranchHook::from_journal(&journal).unwrap());
        let router = SessionRouter::with_branches(bname(MAIN), Arc::clone(&hook) as Arc<dyn BranchState>);
        let bus = build_bus_on(
            dir.0.join("alog"),
            Arc::clone(&journal) as Arc<dyn RecordJournal>,
            Arc::clone(&hook),
            Arc::new(router),
            Arc::new(AtomicUsize::new(0)),
            false,
        );
        let mut sessions = SessionTable::new();
        let gui = channel(&mut sessions, ChannelKind::Gui, "gui-a", "alice");
        let mcp = mcp_channel(&mut sessions, "mcp-1", "agent-1", "Claude Code");
        let view = LiveView { journal: Arc::clone(&journal), branch: MAIN.to_string() };
        let run = |channel: &TestChannel, inv: &Invocation| {
            bus.execute(&Call { sessions: &sessions, channel, view: &view, roots: &NoRoots }, inv)
        };
        let tail = || RecordJournal::tail(journal.as_ref()).unwrap().unwrap().0;
        if refused == Some("idempotency_mismatch") {
            run(&gui, &key(write("other", 1), "used")).unwrap();
        }
        let (before, done) = (tail(), DEEDS.load(Ordering::SeqCst));
        let who = if agent { &mcp } else { &gui };
        let mut others = 0;
        let reply = std::thread::scope(|s| {
            let call = s.spawn(|| run(who, &inv));
            if inv.params == write("asks slowly", 1).params {
                let begun = std::time::Instant::now();
                while !SLOW[0].load(Ordering::SeqCst) && begun.elapsed() < std::time::Duration::from_secs(20) {
                    std::thread::yield_now();
                }
                run(&gui, &write("b", 1)).unwrap();
                others = 1;
                SLOW[1].store(true, Ordering::SeqCst);
            }
            call.join().unwrap()
        });
        assert_eq!(reply.as_ref().err().map(|e| e.code().as_str()), refused, "{n}: {reply:?}");
        assert_eq!(DEEDS.load(Ordering::SeqCst) - done, deeds, "{n}");
        assert_eq!(tail() - before, others + deeds as u64, "{n}");
        // The hooks can read what was written.
        BranchHook::from_journal(&journal).unwrap();
        if deeds == 1 && inv.idempotency_key.is_some() {
            // A retry is answered from the journal and does nothing again.
            run(who, &inv).unwrap();
            assert_eq!(DEEDS.load(Ordering::SeqCst) - done, 1, "{n}");
            assert_eq!(tail() - before, 1, "{n}");
        }
    }
}
