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
    AppendFailure, AppendOutcome, Bus, BusEnv, BusParts, Call, CommandResult, CommitHook, Invocation, RecordJournal,
    Router,
};
use fid_bus::policy::projection::RequestId;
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
use fid_canon::{parse, CValue, Digest};
use fid_journal::branch::{
    command_defs as branch_command_defs, plan_coediting, Actor, BranchName, EventSource, SET_BRANCH_COEDITING,
};
use fid_journal::stream::{format_utc, ActivityLog, ActivityLogConfig, RecordingFlag, Streams};
use fid_journal::{
    AppendRequest, EntryDraft, EntryHash, EntryHeader, EntryTime, HeaderBody, IdempotencyRecord, IdempotencyWrite,
    Journal, ListQuery, Manifests, VerifyOptions, GENESIS_PREV,
};
use fid_registry::{Catalogue, CommandDef, ContextTypes};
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
    Manifests { registry: MANIFEST, kernel: Digest([2; 32]) }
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

impl Handler for ResultWriteHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let CValue::Obj(p) = params.value() else { panic!("params not object") };
        let target = match p.get("target") {
            Some(CValue::Str(s)) => s.clone(),
            other => panic!("target {other:?}"),
        };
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
    let t = CommandTable::build(MANIFEST, defs_with_branch_cmds(), catalogue, &ContextTypes::new()).unwrap();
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
        Ok(RouteTarget { branch: bname(MAIN), coedited: true, create_agent_branch: None })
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

    // An agent cannot opt itself into co-editing (human_only / not_on_mcp).
    let opt_in = Invocation::new(
        cid("journal.set_branch_coediting@1"),
        json(&format!(r#"{{"branch":"main","agent_session":"{}","allow":true}}"#, mcp_sid.as_str())),
    );
    assert!(bus
        .execute(&Call { sessions: &sessions, channel: &mcp, view: &main_view, roots: &NoRoots }, &opt_in)
        .is_err());

    // Human records co-editing opt-in on main for mcp's session.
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
    assert_err(validate_idempotency_key(&"x".repeat(257)), "validation", "schema");
    assert_err(validate_idempotency_key("bad\nkey"), "validation", "schema");
    assert_err(validate_idempotency_key("bad\u{200B}key"), "validation", "schema");
    // NFD decomposed "e\u{0301}" is not NFC.
    assert_err(validate_idempotency_key("e\u{0301}"), "validation", "schema");
}

/// Non-flaky smoke check for the uncontended route lock + lookup path (Design target < 20 µs).
#[test]
fn uncontended_route_lock_and_lookup_smoke_check() {
    let locks = BranchLocks::new();
    let router = SessionRouter::new(bname(MAIN));
    let mut sessions = SessionTable::new();
    let key = sessions.open_session(SessionId::new("gui-perf").unwrap()).unwrap();
    let main = bname(MAIN);

    let start = Instant::now();
    for _ in 0..1_000 {
        let b = router.open_branch_of(&key).unwrap();
        let ticket = locks.acquire(&b).unwrap();
        assert_eq!(ticket.branch(), main.as_str());
    }
    let avg_us = start.elapsed().as_secs_f64() * 1_000_000.0 / 1_000.0;
    assert!(avg_us < 500.0, "uncontended route lookup + lock averaged {avg_us:.2} us");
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
