//! Spec nodes AUTO.MCP.MODES.SELECT (the decision table, with fakes) and AUTO.MCP.MODES.BRIDGE
//! (against a server of the control channel over a fake bus). What needs a real project or the real
//! program is in `crates/fid-compose/tests/bridge.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_ctrl::client::Target;
use fid_ctrl::{Config, ExecHandler, ExecHost, ExecSession, MemoryLog, Server};
use fid_mcp::modes::bridge;
use fid_mcp::modes::select::{resolve_mode, AppClosedAction, AppLauncher, Limits, ModeChoice, Probe};
use fid_mcp::modes::{EmbeddedSurface, ModeFailure, Options};
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, SendError};
use fid_surface::{project, Envelope, Outcome};
use fid_types::PrincipalKind;
use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path)).unwrap()
}

// ------------------------------------------------------------------ SELECT

fn failure(code: &str) -> ModeFailure {
    ModeFailure::new(code, 6, "fake")
}

/// An app that is there, is not, or runs another manifest; starting it makes it be there after
/// `after` more probes.
struct FakeApp {
    state: &'static str,
    launched: Cell<Option<Instant>>,
    after: Duration,
}

struct FakeProbe<'a>(&'a FakeApp);

impl Probe for FakeProbe<'_> {
    type App = ();
    fn probe(&mut self, _: Duration) -> Result<(), ModeFailure> {
        let up = self.0.launched.get().is_some_and(|at| at.elapsed() >= self.0.after);
        match self.0.state {
            "reachable" => Ok(()),
            "mismatch" => Err(failure("manifest_mismatch")),
            _ if up => Ok(()),
            _ => Err(failure("app_unreachable")),
        }
    }
}

impl AppLauncher for FakeApp {
    // The trait has no parameter through which anything of an agent could reach the app (AC-4).
    fn launch(&self) -> Result<(), String> {
        self.launched.set(Some(Instant::now()));
        Ok(())
    }
}

const FAST: Limits = Limits {
    bridge: Duration::from_millis(1),
    probe: Duration::from_millis(1),
    launch: Duration::from_secs(1),
    every: Duration::from_millis(10),
};

fn resolve(flags: &[String], app: &FakeApp, setting: &str) -> String {
    let choice = Options::parse(flags)
        .and_then(|o| resolve_mode(&o, &mut FakeProbe(app), || AppClosedAction::parse(setting), app, FAST));
    match choice {
        Ok(choice) => format!("{} {}", choice.describe().0, choice.describe().1),
        Err(e) => format!("error {}", e.code),
    }
}

fn app(state: &'static str, after: Duration) -> FakeApp {
    FakeApp { state, launched: Cell::new(None), after }
}

#[test]
fn select_ac1_the_decision_table() {
    let CValue::Obj(doc) = parse(&fixture("mcp/modes/select-cases.json")).unwrap() else { panic!() };
    let CValue::Arr(cases) = &doc["cases"] else { panic!() };
    assert_eq!(cases.len(), 45);
    for case in cases {
        let CValue::Obj(c) = case else { panic!() };
        let text = |key: &str| match &c[key] {
            CValue::Str(s) => s.as_str(),
            other => panic!("{other:?}"),
        };
        let CValue::Arr(flags) = &c["flags"] else { panic!() };
        let flags: Vec<String> = flags
            .iter()
            .map(|f| match f {
                CValue::Str(s) => s.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        let state = ["reachable", "unreachable", "mismatch"].into_iter().find(|s| *s == text("app")).unwrap();
        let app = app(state, Duration::ZERO);
        assert_eq!(resolve(&flags, &app, text("setting")), text("expect"), "{case:?}");
        let launches = state == "unreachable" && flags.is_empty() && text("setting") == "launch";
        assert_eq!(app.launched.get().is_some(), launches, "{case:?}");
    }
}

/// AC-4: an app that needs a while is waited for, and one that never answers is not waited for longer.
#[test]
fn select_ac4_launch_and_wait() {
    assert_eq!(resolve(&[], &app("unreachable", Duration::from_millis(200)), "launch"), "bridge setting");
    let start = Instant::now();
    assert_eq!(resolve(&[], &app("unreachable", Duration::from_secs(600)), "launch"), "error app_launch_timeout");
    assert!((1..5).contains(&start.elapsed().as_secs()));
    struct Broken;
    impl AppLauncher for Broken {
        fn launch(&self) -> Result<(), String> {
            Err("no such file".into())
        }
    }
    let gone = app("unreachable", Duration::ZERO);
    let options = Options::parse(&[]).unwrap();
    let e = resolve_mode(&options, &mut FakeProbe(&gone), || AppClosedAction::Launch, &Broken, FAST).unwrap_err();
    assert_eq!(e.code, "app_launch_failed");
    // A value that is none of the three refuses.
    assert_eq!(resolve(&[], &gone, "please"), "error app_unreachable");
}

// ------------------------------------------------------------------ BRIDGE

const PROFILE: &str = r#"
format = "fid.mcp-profile"
version = 1
name = "core"
title = "Fixture"
domains = ["tools", "align", "egress", "motion", "plugin", "probe", "program", "project", "rpt", "sim", "trust"]
commands = []
front_door = [
  "tools.search_tools@1", "tools.describe_tool@1", "tools.invoke_readonly@1", "tools.enable_tools@1",
  "tools.list_domains@1", "tools.get_workflow@1", "align.set_datum@1", "align.run_bestfit@1",
  "project.list_features@1", "program.save_draft@1", "rpt.release_report@1", "egress.send@1",
]
"#;

fn surface() -> EmbeddedSurface {
    EmbeddedSurface::with_profiles(&fixture("manifest/min-classes.json"), &[("core.toml", PROFILE)]).unwrap()
}

/// The bus of the fake app. `align.run_bestfit@1` is accepted and never ends.
struct FakeSession {
    ran: Arc<Mutex<Vec<String>>>,
    events: VecDeque<BusEvent>,
}

impl BusTransport for FakeSession {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        let id = r.command.as_str().to_string();
        self.ran.lock().unwrap().push(id.clone());
        let job = fid_surface::jobs::uuid_v7(1, 1);
        self.events.push_back(BusEvent::Accepted { key: r.key, job });
        if id != "align.run_bestfit@1" {
            let hash = (id == "align.set_datum@1").then(|| format!("sha256:{}", "ab".repeat(32)));
            let outcome = if hash.is_some() { Outcome::Committed } else { Outcome::Computed };
            let envelope = Envelope { journal_entry_hash: hash, ..Envelope::bare(&id, outcome) };
            self.events.push_back(BusEvent::Finished { key: r.key, job, envelope: Box::new(envelope) });
        }
        Ok(())
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.events.pop_front()
    }
}

impl ExecSession for FakeSession {
    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Agent
    }
}

#[derive(Default)]
struct FakeHost(Arc<Mutex<Vec<String>>>);

impl ExecHost for FakeHost {
    fn open(&self) -> Result<Box<dyn ExecSession>, String> {
        Ok(Box::new(FakeSession { ran: Arc::clone(&self.0), events: VecDeque::new() }))
    }
}

type Ran = Arc<Mutex<Vec<String>>>;

fn server(name: &str, manifest: &[u8]) -> (Server, Target, Ran) {
    let root = std::env::temp_dir().join(format!("fid-mcp-bridge-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let host = FakeHost::default();
    let ran = Arc::clone(&host.0);
    let token_path = root.join("profile").join("ctrl.token");
    let handler = Arc::new(ExecHandler::new(Arc::new(host), project(manifest).unwrap()));
    let config = Config::new("127.0.0.1", &root.join("run"), &token_path);
    let server = Server::start(config, handler, Arc::new(MemoryLog::default())).unwrap();
    let target = Target { runtime_dir: root.join("run"), token_path, instance_id: None, timeout: Duration::ZERO };
    (server, target, ran)
}

struct Client {
    to: PipeWriter,
    from: BufReader<PipeReader>,
    session: std::thread::JoinHandle<Result<(), ModeFailure>>,
}

impl Client {
    fn start(target: &Target) -> Client {
        let app = bridge::connect(Some(target), &surface(), Duration::from_secs(20)).unwrap();
        let (input, mut to) = std::io::pipe().unwrap();
        let (from, mut output) = std::io::pipe().unwrap();
        let session = std::thread::spawn(move || {
            let options = Options::parse(&["--bridge".to_string()]).unwrap();
            bridge::run(app, &surface(), &options, "flag", input, &mut output)
        });
        writeln!(to, r#"{{"id":0,"jsonrpc":"2.0","method":"initialize","params":{{}}}}"#).unwrap();
        writeln!(to, r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#).unwrap();
        Client { to, from: BufReader::new(from), session }
    }

    fn read(&mut self) -> String {
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        line
    }

    fn call(&mut self, tool: &str) {
        writeln!(
            self.to,
            r#"{{"id":1,"jsonrpc":"2.0","method":"tools/call","params":{{"arguments":{{}},"name":"{tool}"}}}}"#
        )
        .unwrap();
    }
}

/// AC-5, and the metadata of SELECT REQ-007: the list is that of headless mode.
#[test]
fn bridge_ac5_the_tool_list_is_the_recorded_one() {
    let (_server, target, ran) = server("list", &fixture("manifest/min-classes.json"));
    let mut c = Client::start(&target);
    let hello = c.read();
    assert!(hello.contains(r#""mode":"bridge""#) && hello.contains(r#""reason":"flag""#), "{hello}");
    assert!(!hello.contains(r#""branch""#), "the app names the branch: {hello}");
    writeln!(c.to, r#"{{"id":2,"jsonrpc":"2.0","method":"tools/list"}}"#).unwrap();
    let list = c.read();
    let recorded = String::from_utf8(fixture("mcp/modes/bridge-list.json")).unwrap();
    assert!(list.contains(recorded.trim_end()), "the tool list differs from fixtures/mcp/modes/bridge-list.json");
    assert!(ran.lock().unwrap().is_empty());
}

/// AC-1, the calls: they run in the app, and nothing it forbids an agent does.
#[test]
fn bridge_calls_run_in_the_app() {
    let (_server, target, ran) = server("calls", &fixture("manifest/min-classes.json"));
    let mut c = Client::start(&target);
    c.read();
    c.call("align_set_datum");
    let done = c.read();
    assert!(done.contains(r#""outcome":"committed""#), "{done}");
    assert_eq!(*ran.lock().unwrap(), ["align.set_datum@1"]);
    c.call("motion_move_axis");
    assert!(c.read().contains("moves a machine"));
    drop(c.to);
    c.session.join().unwrap().unwrap();
    assert_eq!(ran.lock().unwrap().len(), 1);
}

/// AC-2 and AC-3: no app, a wrong token, and an app with another manifest, all before the client is
/// answered anything.
#[test]
fn bridge_ac2_ac3_what_is_no_match_is_refused() {
    let start = Instant::now();
    let e = bridge::connect(None, &surface(), Duration::from_secs(5)).unwrap_err();
    assert_eq!((e.code.as_str(), e.exit), ("app_unreachable", 6));
    let (running, target, _) = server("gone", &fixture("manifest/min-classes.json"));
    let wrong = target.token_path.with_file_name("other.token");
    fid_ctrl::TokenFile::ensure(&wrong).unwrap();
    let thief = Target { token_path: wrong, ..target.clone() };
    let e = bridge::connect(Some(&thief), &surface(), Duration::from_secs(5)).unwrap_err();
    assert_eq!(e.code, "app_unreachable", "{e}");
    running.stop().unwrap();
    let e = bridge::connect(Some(&target), &surface(), Duration::from_secs(5)).unwrap_err();
    assert_eq!(e.code, "app_unreachable");
    assert!(start.elapsed() < Duration::from_secs(6));

    let other = fixture("manifest/human-only.json");
    let (_server, target, _) = server("other", &other);
    let e = bridge::connect(Some(&target), &surface(), Duration::from_secs(20)).unwrap_err();
    assert_eq!(e.code, "manifest_mismatch");
    assert!(e.detail.contains(surface().manifest_digest()), "{e}");
    assert!(e.detail.contains(&fid_canon::digest_bytes(&other).to_string()), "{e}");
}

/// AC-4: the connection drops while a call that the app accepted is under way, and then before one is
/// sent.
#[test]
fn bridge_ac4_a_drop_is_reported_honestly_and_ends_the_session() {
    let (app, target, ran) = server("drop", &fixture("manifest/min-classes.json"));
    let mut c = Client::start(&target);
    c.read();
    c.call("align_run_bestfit");
    while ran.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(1));
    }
    // The acceptance is on its way; give it the time to arrive.
    std::thread::sleep(Duration::from_millis(200));
    app.stop().unwrap();
    let lost = c.read();
    assert!(lost.contains(r#""outcome":"no_reply""#) && lost.contains(r#""job_id":""#), "{lost}");
    c.session.join().unwrap().unwrap();

    // With a silent client the session ends by itself.
    let (app, target, _) = server("drop-idle", &fixture("manifest/min-classes.json"));
    let mut c = Client::start(&target);
    c.read();
    app.stop().unwrap();
    let start = Instant::now();
    c.session.join().unwrap().unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
}

/// A choice carries the connection it was made with, so that nothing connects twice.
#[test]
fn the_choice_holds_the_app() {
    let there = app("reachable", Duration::ZERO);
    let options = Options::parse(&[]).unwrap();
    let choice = resolve_mode(&options, &mut FakeProbe(&there), || panic!("not asked"), &there, FAST).unwrap();
    assert_eq!(choice, ModeChoice::Bridge { app: (), reason: "app_reachable" });
}
