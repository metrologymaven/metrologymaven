//! Acceptance criteria of spec node AUTO.CTRL.EXEC, over a real loopback server with the commands of
//! `fixtures/manifest/min-classes.json` and a fake bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_ctrl::client::{self, CtrlClient, Target};
use fid_ctrl::{Config, DisabledReason, ExecHandler, ExecHost, ExecSession, MemoryLog, Server};
use fid_surface::jobs::{
    uuid_v7, BusEvent, BusRequest, BusTransport, InstantClock, InvocationId, Purpose, Reason, SendError, State,
    SystemKeySource, Tracker,
};
use fid_surface::{project, Envelope, ErrorCode, Outcome};
use fid_types::{CommandId, PrincipalKind};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const T: Duration = Duration::from_secs(20);
/// After this the tracker would give a call up, if the worker let it.
const WAIT: Duration = Duration::from_millis(100);
/// How long the session holds the send of `align.run_bestfit@2`.
const HELD: Duration = Duration::from_millis(400);

/// What reached the bus: purpose, command, dry run.
type Sent = Arc<Mutex<Vec<(Purpose, String, bool)>>>;

/// A bus that decides as the real one does for an agent, and writes a journal of commits.
/// `sim.run_program@1` runs until it is cancelled.
struct FakeSession {
    sent: Sent,
    journal: Arc<Mutex<Vec<String>>>,
    jobs: Arc<AtomicU64>,
    kind: PrincipalKind,
    events: VecDeque<BusEvent>,
    running: BTreeMap<String, fid_uuid::Uuid>,
}

impl BusTransport for FakeSession {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        let id = r.command.as_str().to_string();
        self.sent.lock().unwrap().push((r.purpose, id.clone(), r.dry_run));
        if r.purpose == Purpose::Cancel {
            let CValue::Obj(p) = &r.params else { panic!() };
            let CValue::Str(job) = &p["job"] else { panic!() };
            let job = fid_uuid::Uuid::parse(job).unwrap();
            let envelope = Box::new(Envelope::bare("sim.run_program@1", Outcome::Cancelled));
            // The end is that of the call, not of the request to cancel it.
            let key = self.running.remove(&job.to_string()).unwrap();
            self.events.push_back(BusEvent::Finished { key, job, envelope });
            return Ok(());
        }
        let job = uuid_v7(1_700_000_000_000, u128::from(self.jobs.fetch_add(1, Ordering::SeqCst)));
        self.events.push_back(BusEvent::Accepted { key: r.key, job });
        let envelope = match id.as_str() {
            "sim.run_program@1" => {
                self.running.insert(job.to_string(), r.key);
                self.events.push_back(BusEvent::Progress { job, fraction: 0.5, stage: "half".into() });
                return Ok(());
            }
            // Not a session that keeps to the contract: it holds the send as long as the command runs.
            "align.run_bestfit@2" => {
                std::thread::sleep(HELD);
                self.journal.lock().unwrap().push(id.clone());
                Envelope::bare(&id, Outcome::Computed)
            }
            // Nor one that fails like this.
            "project.list_features@1" if r.dry_run => panic!("the session of the test fails"),
            _ if r.dry_run => Envelope { result: Some(CValue::Null), ..Envelope::bare(&id, Outcome::DryRun) },
            "egress.send@1" => {
                Envelope { request_id: Some("request-1".into()), ..Envelope::bare(&id, Outcome::RequestFiled) }
            }
            "align.set_datum@1" => {
                self.journal.lock().unwrap().push(id.clone());
                let hash = format!("sha256:{}", "ab".repeat(32));
                Envelope { journal_entry_hash: Some(hash), ..Envelope::bare(&id, Outcome::Committed) }
            }
            _ => Envelope::bare(&id, Outcome::Computed),
        };
        self.events.push_back(BusEvent::Finished { key: r.key, job, envelope: Box::new(envelope) });
        Ok(())
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.events.pop_front()
    }
}

impl ExecSession for FakeSession {
    fn principal_kind(&self) -> PrincipalKind {
        self.kind
    }

    fn blocked(&mut self, command: &CommandId) -> Option<DisabledReason> {
        (command.as_str() == "program.save_draft@1")
            .then(|| DisabledReason { code: "precondition_failed".into(), detail: "program.no_draft_open".into() })
    }
}

struct FakeHost {
    sent: Sent,
    journal: Arc<Mutex<Vec<String>>>,
    jobs: Arc<AtomicU64>,
    kind: PrincipalKind,
}

impl ExecHost for FakeHost {
    fn open(&self) -> Result<Box<dyn ExecSession>, String> {
        Ok(Box::new(FakeSession {
            sent: Arc::clone(&self.sent),
            journal: Arc::clone(&self.journal),
            jobs: Arc::clone(&self.jobs),
            kind: self.kind,
            events: VecDeque::new(),
            running: BTreeMap::new(),
        }))
    }
}

struct App {
    server: Server,
    target: Target,
    sent: Sent,
    journal: Arc<Mutex<Vec<String>>>,
    digest: String,
}

fn app_of(name: &str, manifest: &[u8], kind: PrincipalKind) -> App {
    app_with(name, manifest, kind, |_| ())
}

fn app_with(name: &str, manifest: &[u8], kind: PrincipalKind, change: impl FnOnce(&mut Config)) -> App {
    app_waiting(name, manifest, kind, change, |handler| handler)
}

fn app_waiting(
    name: &str,
    manifest: &[u8],
    kind: PrincipalKind,
    change: impl FnOnce(&mut Config),
    wait: impl FnOnce(ExecHandler) -> ExecHandler,
) -> App {
    let root = std::env::temp_dir().join(format!("fid-ctrl-exec-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (sent, journal) = (Sent::default(), Arc::default());
    let host = FakeHost { sent: Arc::clone(&sent), journal: Arc::clone(&journal), jobs: Arc::default(), kind };
    let projection = project(manifest).unwrap();
    let digest = projection.manifest_digest.as_str().to_string();
    let token_path = root.join("profile").join("ctrl.token");
    let handler = Arc::new(wait(ExecHandler::new(Arc::new(host), projection)));
    let mut config = Config::new("127.0.0.1", &root.join("run"), &token_path);
    change(&mut config);
    let server = Server::start(config, handler, Arc::new(MemoryLog::default())).unwrap();
    let target = Target { runtime_dir: root.join("run"), token_path, instance_id: None, timeout: T };
    App { server, target, sent, journal, digest }
}

fn manifest() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/manifest/min-classes.json");
    std::fs::read_to_string(path).unwrap()
}

fn app(name: &str) -> App {
    app_of(name, manifest().as_bytes(), PrincipalKind::Agent)
}

type Track = Tracker<CtrlClient, InstantClock, SystemKeySource>;

impl App {
    fn connect(&self) -> CtrlClient {
        client::connect(&self.target).unwrap()
    }

    fn track(&self) -> Track {
        Tracker::new(self.connect(), InstantClock::new(), SystemKeySource::new())
    }

    fn sent(&self) -> Vec<String> {
        self.sent.lock().unwrap().iter().map(|(p, c, d)| format!("{p:?} {c} {d}")).collect()
    }
}

fn cmd(id: &str) -> CommandId {
    CommandId::parse(id).unwrap()
}

fn obj(pairs: &[(&str, CValue)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

/// Pumps until `done` says so.
fn until(t: &mut Track, id: InvocationId, done: impl Fn(&State) -> bool) {
    let start = Instant::now();
    while !done(t.state(id).unwrap()) {
        assert!(start.elapsed() < T, "{:?}", t.state(id));
        t.pump(&mut ());
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn end(t: &mut Track, id: InvocationId) -> Envelope {
    until(t, id, |s| matches!(s, State::Finished(_)));
    let report = t.take(id).unwrap();
    assert_eq!(report.reason, Reason::Final, "{report:?}");
    report.envelope
}

fn run(t: &mut Track, command: &str, params: CValue) -> Envelope {
    let id = t.submit(cmd(command), params, T).unwrap();
    end(t, id)
}

fn code(e: &Envelope) -> ErrorCode {
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    e.error.as_ref().unwrap().code.clone()
}

#[test]
fn ac1_commands_list_says_what_is_enabled_and_why_not() {
    let app = app("ac1");
    let answer = app.connect().ask("commands.list", obj(&[]), T).unwrap();
    let CValue::Arr(rows) = &answer["commands"] else { panic!("{answer:?}") };
    let rows: BTreeMap<String, String> = rows
        .iter()
        .map(|row| {
            let CValue::Obj(o) = row else { panic!() };
            let CValue::Str(command) = &o["command"] else { panic!() };
            let reason = match &o["reason"] {
                CValue::Null => String::new(),
                CValue::Obj(r) => {
                    let (CValue::Str(code), CValue::Str(detail)) = (&r["code"], &r["detail"]) else { panic!() };
                    format!("{code} {detail}")
                }
                other => panic!("{other:?}"),
            };
            assert_eq!(o["enabled"], CValue::Bool(reason.is_empty()));
            (command.clone(), reason)
        })
        .collect();
    assert_eq!(rows.len(), 13, "every command of the manifest");
    assert_eq!(rows["motion.move_axis@1"], "class_not_allowed M1");
    assert_eq!(rows["trust.sign_record@1"], "class_not_allowed S1");
    assert_eq!(rows["plugin.install_pack@1"], "class_not_allowed A0");
    assert_eq!(rows["program.save_draft@1"], "precondition_failed program.no_draft_open");
    assert_eq!(rows["align.set_datum@1"], "");
    assert!(app.sent().is_empty(), "listing asks the bus for no call");
}

#[test]
fn ac2_motion_signing_and_admin_never_reach_the_bus() {
    let app = app("ac2");
    let mut t = app.track();
    for command in ["motion.move_axis@1", "trust.sign_record@1", "plugin.install_pack@1"] {
        // REQ-006: what the client claims to be is not read.
        let claims = obj(&[("principal", s("human:root")), ("approval", s("yes"))]);
        assert_eq!(code(&run(&mut t, command, claims)), ErrorCode::PolicyRefused, "{command}");
    }
    assert_eq!(code(&run(&mut t, "demo.nope@1", obj(&[]))), ErrorCode::NotFound);
    assert!(app.sent().is_empty() && app.journal.lock().unwrap().is_empty());
}

#[test]
fn ac3_egress_becomes_a_request() {
    let app = app("ac3");
    let e = run(&mut app.track(), "egress.send@1", obj(&[]));
    assert_eq!((e.outcome, e.request_id.as_deref()), (Outcome::RequestFiled, Some("request-1")));
}

#[test]
fn ac4_a_raw_path_is_refused_before_the_bus() {
    // The same manifest, whose align.set_datum takes a path.
    let CValue::Obj(mut m) = fid_canon::parse(manifest().as_bytes()).unwrap() else { panic!() };
    let Some(CValue::Arr(commands)) = m.get_mut("commands") else { panic!() };
    for command in commands {
        let CValue::Obj(o) = command else { panic!() };
        if o["id"] == s("align.set_datum") {
            let path = obj(&[("path_like", CValue::Bool(true)), ("type", s("string"))]);
            let schema = obj(&[("properties", obj(&[("source", path)])), ("type", s("object"))]);
            o.insert("params_schema".into(), schema);
            o.remove("definition_digest");
            let digest = fid_canon::digest(&CValue::Obj(o.clone())).unwrap();
            o.insert("definition_digest".into(), s(&digest.to_string()));
        }
    }
    let bytes = fid_canon::to_canonical_bytes(&CValue::Obj(m)).unwrap();
    let app = app_of("ac4", &bytes, PrincipalKind::Agent);
    let mut t = app.track();
    for path in [r"C:\x.stl", "/etc/passwd", "../x.stl"] {
        let e = run(&mut t, "align.set_datum@1", obj(&[("source", s(path))]));
        assert_eq!(code(&e), ErrorCode::RawPathRefused, "{path}");
    }
    assert!(app.sent().is_empty());
    let e = run(&mut t, "align.set_datum@1", obj(&[("source", s("root:in/x.stl"))]));
    assert_eq!(e.outcome, Outcome::Committed);
}

/// AC-5, and `jobs.list` and `job.cancel` of the own session.
#[test]
fn ac5_a_long_command_is_accepted_first_and_can_be_cancelled() {
    let app = app("ac5");
    let mut t = app.track();
    let id = t.submit(cmd("sim.run_program@1"), obj(&[]), T).unwrap();
    until(&mut t, id, |s| matches!(s, State::Accepted { .. }));
    let jobs = t.transport_mut().ask("jobs.list", obj(&[]), T).unwrap();
    let CValue::Arr(rows) = &jobs["jobs"] else { panic!() };
    let CValue::Obj(row) = &rows[0] else { panic!() };
    assert_eq!((rows.len(), &row["state"], &row["command"]), (1, &s("running"), &s("sim.run_program@1")));
    // Another command of the same connection does not wait for it.
    assert_eq!(run(&mut t, "project.list_features@1", obj(&[])).outcome, Outcome::Computed);
    t.request_cancel(id).unwrap();
    assert_eq!(end(&mut t, id).outcome, Outcome::Cancelled);
}

/// REQ-AUTO.CTRL.EXEC-009: a client that is gone cannot cancel, so the app does, and only once if the client had
/// asked for it with its last word.
#[test]
fn a_job_does_not_outlive_its_connection() {
    for asked in [false, true] {
        let app = app(if asked { "left-asked" } else { "left" });
        let mut t = app.track();
        let id = t.submit(cmd("sim.run_program@1"), obj(&[]), T).unwrap();
        until(&mut t, id, |s| matches!(s, State::Accepted { .. }));
        if asked {
            t.request_cancel(id).unwrap();
        }
        drop(t);
        let start = Instant::now();
        while app.sent().len() < 2 {
            assert!(start.elapsed() < T, "{:?}", app.sent());
            std::thread::sleep(Duration::from_millis(1));
        }
        app.server.stop().unwrap();
        assert_eq!(app.sent.lock().unwrap().iter().filter(|s| s.0 == Purpose::Cancel).count(), 1);
    }
}

/// REQ-AUTO.CTRL.EXEC-011: a job that takes longer than any wait still has its owner, who can cancel it, as does
/// the end of the connection.
#[test]
fn a_long_job_keeps_its_owner() {
    for asked in [true, false] {
        let name = if asked { "long-asked" } else { "long-left" };
        let app = app_waiting(name, manifest().as_bytes(), PrincipalKind::Agent, |_| (), |h| h.with_wait(WAIT));
        let mut t = app.track();
        let id = t.submit(cmd("sim.run_program@1"), obj(&[]), T).unwrap();
        until(&mut t, id, |s| matches!(s, State::Accepted { .. }));
        std::thread::sleep(8 * WAIT);
        t.pump(&mut ());
        assert!(matches!(t.state(id), Some(State::Accepted { .. })), "{:?}", t.state(id));
        if asked {
            t.request_cancel(id).unwrap();
            assert_eq!(end(&mut t, id).outcome, Outcome::Cancelled);
        }
        drop(t);
        let start = Instant::now();
        while app.sent().len() < 2 {
            assert!(start.elapsed() < T, "{:?}", app.sent());
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// A client that waits for a long command says nothing, and is no idle one.
#[test]
fn a_client_that_waits_for_its_job_is_not_idle() {
    const IDLE: Duration = Duration::from_millis(200);
    let short = |c: &mut Config| c.idle_timeout = IDLE;
    let app = app_with("waits", manifest().as_bytes(), PrincipalKind::Agent, short);
    let mut t = app.track();
    let id = t.submit(cmd("sim.run_program@1"), obj(&[]), T).unwrap();
    until(&mut t, id, |s| matches!(s, State::Accepted { .. }));
    std::thread::sleep(6 * IDLE);
    t.pump(&mut ());
    assert!(matches!(t.state(id), Some(State::Accepted { .. })), "{:?}", t.state(id));
    assert_eq!((app.server.active_connections(), app.sent().len()), (1, 1), "no cancellation");
    t.request_cancel(id).unwrap();
    assert_eq!(end(&mut t, id).outcome, Outcome::Cancelled);
    // With nothing left to wait for it is.
    let start = Instant::now();
    while app.server.active_connections() > 0 {
        assert!(start.elapsed() < T);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The first request of a connection is one, although its worker has only just begun, also while the
/// session holds the send for longer than the idle timeout.
#[test]
fn a_client_that_waits_for_a_held_send_is_not_idle() {
    let short = |c: &mut Config| c.idle_timeout = HELD / 2;
    let app = app_with("held", manifest().as_bytes(), PrincipalKind::Agent, short);
    // The worker may or may not have looked before the request comes, so one connection shows little.
    for _ in 0..30 {
        let mut t = app.track();
        let id = t.submit(cmd("align.run_bestfit@2"), obj(&[]), T).unwrap();
        assert_eq!(end(&mut t, id).outcome, Outcome::Computed);
    }
}

/// Nobody answers any more on a connection whose session failed, so it is not kept open for an answer.
#[test]
fn a_connection_whose_session_failed_ends_with_the_idle_timeout() {
    let short = |c: &mut Config| c.idle_timeout = Duration::from_secs(1);
    let app = app_with("failed", manifest().as_bytes(), PrincipalKind::Agent, short);
    let mut t = app.track();
    t.submit_dry_run(cmd("project.list_features@1"), obj(&[]), T).unwrap();
    let start = Instant::now();
    while app.server.active_connections() > 0 {
        assert!(start.elapsed() < T);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.sent(), ["Submit project.list_features@1 true"]);
}

#[test]
fn ac6_the_job_of_another_session_is_out_of_reach() {
    let app = app("ac6");
    let mut theirs = app.track();
    let id = theirs.submit(cmd("sim.run_program@1"), obj(&[]), T).unwrap();
    until(&mut theirs, id, |s| matches!(s, State::Accepted { .. }));
    let job = theirs.evidence(id).unwrap().job.unwrap();

    let mut mine = app.connect();
    let jobs = mine.ask("jobs.list", obj(&[]), T).unwrap();
    assert_eq!(jobs["jobs"], CValue::Arr(vec![]));
    let request = |key: u128| BusRequest {
        purpose: Purpose::Cancel,
        key: uuid_v7(1, key),
        attempt: 0,
        command: cmd("job.cancel_job@1"),
        params: obj(&[("job", s(&job.to_string()))]),
        dry_run: false,
    };
    mine.send(&request(1)).unwrap();
    let start = Instant::now();
    let answer = loop {
        match mine.recv() {
            Some(BusEvent::Finished { envelope, .. }) => break envelope,
            Some(other) => panic!("{other:?}"),
            None => assert!(start.elapsed() < T),
        }
    };
    assert_eq!(code(&answer), ErrorCode::PolicyRefused);
    theirs.pump(&mut ());
    assert!(matches!(theirs.state(id), Some(State::Accepted { .. })), "it still runs");
}

/// When the client goes or the server stops, no call that still waits is begun, and nothing of the
/// session runs any more once the server has stopped.
#[test]
fn a_session_that_ends_begins_nothing_more() {
    for stopped in [false, true] {
        let case = if stopped { "the server stopped, the client stayed" } else { "the client went" };
        let app = app(if stopped { "stopped" } else { "gone" });
        let mut t = app.track();
        for _ in 0..20 {
            t.submit(cmd("align.run_bestfit@2"), obj(&[]), T).unwrap();
        }
        let start = Instant::now();
        while app.sent().is_empty() {
            assert!(start.elapsed() < T, "{case}: no call begins");
            std::thread::sleep(Duration::from_millis(1));
        }
        let client = stopped.then_some(t);
        while !stopped && app.server.active_connections() > 0 {
            assert!(start.elapsed() < T, "{case}: the connection does not end");
            std::thread::sleep(Duration::from_millis(1));
        }
        let App { server, sent, journal, .. } = app;
        let (stop, before) = (Instant::now(), sent.lock().unwrap().len());
        server.stop().unwrap();
        let took = stop.elapsed();
        drop(client);
        let (begun, ended) = (sent.lock().unwrap().len(), journal.lock().unwrap().len());
        assert_eq!(begun, ended, "{case}: what had begun has ended");
        assert!(
            begun < 20,
            "{case}: all {begun} calls were begun, {before} of them before the stop, which took {took:?}"
        );
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(sent.lock().unwrap().len(), begun, "{case}: a call was begun after the stop");
    }
}

/// AC-7 and AC-8: a dry run commits nothing, and no request that carries its key ever does.
#[test]
fn ac7_ac8_a_dry_run_stays_one() {
    let app = app("ac8");
    let mut c = app.connect();
    let key = uuid_v7(1_700_000_000_000, 99);
    let request = |purpose, dry_run, command: &str, params: CValue| BusRequest {
        purpose,
        key,
        attempt: 0,
        command: cmd(command),
        params,
        dry_run,
    };
    let finish = |c: &mut CtrlClient| {
        let start = Instant::now();
        loop {
            match c.recv() {
                Some(BusEvent::Finished { envelope, .. }) => return envelope,
                Some(_) => {}
                None => assert!(start.elapsed() < T),
            }
        }
    };
    c.send(&request(Purpose::Submit, true, "align.set_datum@1", obj(&[]))).unwrap();
    assert_eq!(finish(&mut c).outcome, Outcome::DryRun);
    let job = obj(&[("job", s(&uuid_v7(1, 1).to_string())), ("timeout", CValue::Num(1.0))]);
    for (purpose, command, params) in [
        (Purpose::Submit, "align.set_datum@1", obj(&[])),
        (Purpose::Submit, "align.set_datum@1", job.clone()),
        (Purpose::Wait, "job.wait_job@1", job.clone()),
        (Purpose::Cancel, "job.cancel_job@1", job),
    ] {
        c.send(&request(purpose, false, command, params)).unwrap();
        assert_eq!(finish(&mut c).outcome, Outcome::DryRun, "{purpose:?}");
    }
    assert!(app.journal.lock().unwrap().is_empty());
    assert_eq!(app.sent(), ["Submit align.set_datum@1 true"]);
}

/// A request that comes again commits once.
#[test]
fn the_same_key_runs_once() {
    let app = app("again");
    let mut c = app.connect();
    for attempt in 0..3 {
        c.send(&BusRequest {
            purpose: Purpose::Submit,
            key: uuid_v7(1, 5),
            attempt,
            command: cmd("align.set_datum@1"),
            params: obj(&[]),
            dry_run: false,
        })
        .unwrap();
    }
    let (start, mut ends) = (Instant::now(), 0);
    while ends < 3 {
        assert!(start.elapsed() < T);
        if let Some(BusEvent::Finished { envelope, .. }) = c.recv() {
            assert_eq!(envelope.outcome, Outcome::Committed);
            ends += 1;
        }
    }
    assert_eq!(app.journal.lock().unwrap().len(), 1);
}

/// A session that would act as anybody but an agent serves nothing, and malformed requests are
/// refused in a way that tells the client that nothing ran.
#[test]
fn only_agents_and_only_well_formed_requests() {
    for kind in [PrincipalKind::Human, PrincipalKind::Script] {
        let app = app_of(&format!("kind-{kind}"), manifest().as_bytes(), kind);
        let answer = app.connect().ask("commands.list", obj(&[]), T).unwrap();
        assert_eq!(answer["code"], s("unknown_op"));
        assert!(app.sent().is_empty());
        drop(app.server);
    }
    let app = app("malformed");
    let mut c = app.connect();
    let key = s(&uuid_v7(1, 1).to_string());
    for (op, params) in [
        ("command.execute", obj(&[])),
        ("command.execute", obj(&[("key", s("1"))])),
        ("command.execute", obj(&[("key", key.clone()), ("command", s("x"))])),
        ("command.execute", obj(&[("key", key), ("command", s("align.set_datum@1")), ("params", s("x"))])),
    ] {
        assert_eq!(c.ask(op, params, T).unwrap()["code"], s("malformed_message"), "{op}");
    }
    assert_eq!(c.ask("ui.nope", obj(&[]), T).unwrap()["code"], s("unknown_op"));
    assert!(app.sent().is_empty());
}

/// The digest of the manifest is told to a client that has authenticated.
#[test]
fn the_manifest_digest_is_told() {
    let app = app("digest");
    assert_eq!(app.connect().manifest_digest(T).unwrap(), Some(app.digest.clone()));
}
