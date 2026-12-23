//! AUTO.MCP.MODES.BRIDGE and .SELECT with the real program and an app over a real project.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_compose::app::{control_handler, AppSessions};
use fid_compose::mcp::app_closed_action;
use fid_compose::{Composition, OpenedProject};
use fid_ctrl::discovery::Discovery;
use fid_ctrl::{Config, ExecHost, ExecSession, MemoryLog, Server, Target};
use fid_mcp::modes::bridge::CONNECT_TIMEOUT;
use fid_mcp::modes::select::AppClosedAction;
use fid_store::settings::{FileStore, Scope, Sources};
use fid_store::OpenMode;
use fid_surface::jobs::{
    BusEvent, BusRequest, BusTransport, InstantClock, KeySource, Purpose, SendError, State, SystemKeySource, Tracker,
};
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::PrincipalKind;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn s(text: &str) -> fid_canon::CValue {
    fid_canon::CValue::Str(text.to_string())
}

fn fid(args: &[&str], app: Option<&Path>) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fid"));
    command.arg("mcp").args(args).env_remove("FID_CTRL_RUNTIME_DIR").env_remove("FID_CTRL_TOKEN_FILE");
    if let Some(root) = app {
        command.env("FID_CTRL_RUNTIME_DIR", root.join("run"));
        command.env("FID_CTRL_TOKEN_FILE", root.join("profile").join("ctrl.token"));
    }
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

/// BRIDGE AC-1 and SELECT AC-2: without a flag the program finds the app, the call is an entry on an
/// agent branch of the app's project, and the program itself has opened nothing.
#[test]
fn ac1_the_program_acts_in_the_running_app() {
    let base = temp_dir("bridge");
    let dir = new_project(&base);
    let (bus, guard) = Composition::workspace()
        .unwrap()
        .compose_project(OpenedProject::open(&dir, OpenMode::Write).unwrap())
        .unwrap()
        .into_parts();
    let handler = control_handler(AppSessions::new(confirming_host(), bus)).unwrap();
    let config = Config::new("127.0.0.1", &base.join("run"), &base.join("profile").join("ctrl.token"));
    let server = Server::start(config, Arc::new(handler), Arc::new(MemoryLog::default())).unwrap();

    for (args, reason) in [(&[][..], "app_reachable"), (&["--bridge"][..], "flag")] {
        let mut child = fid(args, Some(&base));
        let mut to = child.stdin.take().unwrap();
        let mut from = BufReader::new(child.stdout.take().unwrap());
        let mut ask = |line: &str| {
            writeln!(to, "{line}").unwrap();
            let mut answer = String::new();
            from.read_line(&mut answer).unwrap();
            answer
        };
        let hello = ask(r#"{"id":1,"jsonrpc":"2.0","method":"initialize","params":{}}"#);
        assert!(hello.contains(r#""mode":"bridge""#) && hello.contains(&format!(r#""reason":"{reason}""#)), "{hello}");
        // The answer to the first call comes before the notice that the list has changed.
        let enabled = ask(concat!(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"id":2,"jsonrpc":"2.0","method":"tools/call","params":{"name":"tools_enable_tools","#,
            r#""arguments":{"commands":["project.create_group@1"]}}}"#
        ));
        assert!(enabled.contains("project_create_group"), "{enabled}");
        let mut notice = String::new();
        from.read_line(&mut notice).unwrap();
        writeln!(
            to,
            r#"{{"id":3,"jsonrpc":"2.0","method":"tools/call","params":{{"name":"project_create_group","arguments":{{"name":"g"}}}}}}"#
        )
        .unwrap();
        let mut made = String::new();
        from.read_line(&mut made).unwrap();
        assert!(made.contains(r#""outcome":"committed""#), "{made}");
        drop(to);
        assert!(child.wait().unwrap().success());
    }
    server.stop().unwrap();
    drop(guard);
    let headers = journal_headers(&dir);
    let branches: Vec<_> = headers.iter().map(|h| text_at(h, &["branch"]).unwrap()).collect();
    assert_eq!(branches, ["agent/ctrl/1", "agent/ctrl/2"]);
    for header in &headers {
        // The app's own session host could confirm a person; no connection becomes one.
        assert_eq!(text_at(header, &["principal", "kind"]).unwrap(), "agent");
    }
}

/// An app whose commands never end by themselves. It tells of every command and of every cancellation. The test
/// that uses it is for Unix.
#[cfg_attr(not(unix), allow(dead_code))]
struct Endless(Sender<Purpose>);

#[cfg_attr(not(unix), allow(dead_code))]
struct EndlessSession {
    told: Sender<Purpose>,
    job: Option<(fid_surface::jobs::Uuid, fid_surface::jobs::Uuid)>,
    events: std::collections::VecDeque<BusEvent>,
}

impl ExecHost for Endless {
    fn open(&self) -> Result<Box<dyn ExecSession>, String> {
        Ok(Box::new(EndlessSession { told: self.0.clone(), job: None, events: Default::default() }))
    }
}

impl BusTransport for EndlessSession {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        match (request.purpose, self.job) {
            (Purpose::Submit, None) => {
                let job = SystemKeySource::new().next_key();
                self.job = Some((request.key, job));
                self.events.push_back(BusEvent::Accepted { key: request.key, job });
            }
            (Purpose::Cancel, Some((key, job))) => {
                let ended = Envelope {
                    job_id: Some(job.to_string()),
                    ..Envelope::bare("project.create_group@1", Outcome::Cancelled)
                };
                self.events.push_back(BusEvent::Finished { key, job, envelope: Box::new(ended) });
            }
            other => panic!("{other:?}"),
        }
        self.told.send(request.purpose).map_err(|_| SendError::NotSent)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.events.pop_front()
    }
}

impl ExecSession for EndlessSession {
    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Agent
    }
}

/// REQ-AUTO.MCP.SESS-018 with the real program: its client stops reading while the app runs a job that has
/// nothing to say. The program ends and has the job cancelled, although its input stays open.
#[cfg(unix)]
#[test]
fn a_job_ends_when_the_client_no_longer_reads() {
    let base = temp_dir("bridge-unread");
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap().bytes;
    let (tell, told) = std::sync::mpsc::channel();
    let handler = fid_ctrl::ExecHandler::new(Arc::new(Endless(tell)), fid_surface::project(&manifest).unwrap());
    let config = Config::new("127.0.0.1", &base.join("run"), &base.join("profile").join("ctrl.token"));
    let server = Server::start(config, Arc::new(handler), Arc::new(MemoryLog::default())).unwrap();

    let mut child = fid(&["--bridge"], Some(&base));
    let mut to = child.stdin.take().unwrap();
    let mut from = BufReader::new(child.stdout.take().unwrap());
    let meta = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
    writeln!(to, r#"{{"id":1,"jsonrpc":"2.0","method":"server/discover","params":{{{meta}}}}}"#).unwrap();
    let mut hello = String::new();
    from.read_line(&mut hello).unwrap();
    assert!(hello.contains(r#""mode":"bridge""#), "{hello}");
    let call = r#""name":"project_create_group","arguments":{"name":"g"}"#;
    writeln!(to, r#"{{"id":2,"jsonrpc":"2.0","method":"tools/call","params":{{{call},{meta}}}}}"#).unwrap();
    assert_eq!(told.recv_timeout(Duration::from_secs(60)).unwrap(), Purpose::Submit);

    drop(from);
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(20) {
            child.kill().unwrap();
            panic!("the program still runs 20 s after its client stopped reading");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(!status.success(), "a broken output is a failure");
    assert_eq!(told.recv_timeout(Duration::from_secs(10)).unwrap(), Purpose::Cancel);
    drop(to);
    server.stop().unwrap();
}

/// AUTO.CTRL.EXEC-004 and -005 on the real bus, which runs a command inside the send: every call is
/// accepted at once, before the one ahead of it has ended, and one that waits can be cancelled.
#[test]
fn calls_over_a_real_bus_are_accepted_at_once_and_a_waiting_one_is_cancelled() {
    let base = temp_dir("bridge-wait");
    let dir = new_project(&base);
    let (bus, guard) = Composition::workspace()
        .unwrap()
        .compose_project(OpenedProject::open(&dir, OpenMode::Write).unwrap())
        .unwrap()
        .into_parts();
    let sessions = AppSessions::new(confirming_host(), bus);
    let mut session = sessions.open().unwrap();
    let mut keys = SystemKeySource::new();
    let mut request = |purpose, command: &str, params| BusRequest {
        purpose,
        key: keys.next_key(),
        attempt: 0,
        command: fid_types::CommandId::parse(command).unwrap(),
        params,
        dry_run: false,
    };
    const CALLS: usize = 30;
    let mut last = None;
    for i in 0..CALLS {
        let call = request(Purpose::Submit, "project.create_group@1", obj(&[("name", s(&format!("g{i}")))]));
        session.send(&call).unwrap();
        last = Some(call.key);
    }
    let (mut accepted, mut ended) = (Vec::new(), Vec::new());
    let mut take = |event| match event {
        BusEvent::Accepted { key, job } => accepted.push((key, job)),
        BusEvent::Finished { key, envelope, .. } => ended.push((key, envelope.outcome)),
        other => panic!("{other:?}"),
    };
    while let Some(event) = session.recv() {
        take(event);
    }
    let job = accepted.iter().find(|(key, _)| Some(*key) == last).unwrap().1;
    session.send(&request(Purpose::Cancel, "job.cancel_job@1", obj(&[("job", s(&job.to_string()))]))).unwrap();
    let start = Instant::now();
    while ended.len() < CALLS {
        assert!(start.elapsed() < Duration::from_secs(60), "{} ended", ended.len());
        match session.recv() {
            Some(BusEvent::Finished { key, envelope, .. }) => ended.push((key, envelope.outcome)),
            Some(other) => panic!("{other:?}"),
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    assert_eq!(accepted.len(), CALLS);
    for (key, outcome) in ended {
        let want = if Some(key) == last { Outcome::Cancelled } else { Outcome::Committed };
        assert_eq!(outcome, want);
    }
    drop((session, sessions, guard));
    assert_eq!(journal_headers(&dir).len(), CALLS - 1);
}

/// The catalog of the user covers other projects. The sessions of the app are on the bus of its
/// project, which has the handlers, and are agents all the same: for them there are no such commands.
#[test]
fn the_catalog_is_closed_to_the_control_channel_too() {
    let base = temp_dir("bridge-catalog");
    let dir = new_project(&base);
    let (bus, guard) = Composition::workspace()
        .unwrap()
        .compose_project(OpenedProject::open(&dir, OpenMode::Write).unwrap())
        .unwrap()
        .into_parts();
    let sessions = AppSessions::new(confirming_host(), bus);
    let mut t = Tracker::new(Sent(sessions.open().unwrap()), InstantClock::new(), SystemKeySource::new());
    for (command, params) in [
        ("stats.query_results@1", obj(&[])),
        ("stats.reindex_catalog@1", obj(&[])),
        ("stats.save_query_catalog@1", obj(&[("name", s("Mine"))])),
        ("stats.register_catalog@1", obj(&[("project", s("root://projects/p"))])),
    ] {
        let command = fid_types::CommandId::parse(command).unwrap();
        let id = t.submit(command.clone(), params, Duration::from_secs(60)).unwrap();
        while !matches!(t.state(id), Some(State::Finished(_)) | None) {
            t.pump(&mut ());
        }
        let e = t.take(id).unwrap().envelope;
        assert_eq!((e.outcome, e.error.unwrap().code), (Outcome::Failed, ErrorCode::NotFound), "{command}");
    }
    drop((t, sessions, guard));
}

/// An agent whose branch is older than a program on main may ask a person to release it: the request is about main.
/// What neither branch has it cannot ask for.
#[test]
fn an_agent_asks_for_the_release_of_a_program_that_only_main_has() {
    let base = temp_dir("bridge-ask");
    let dir = new_project(&base);
    let (bus, guard) = Composition::workspace()
        .unwrap()
        .compose_project(OpenedProject::open(&dir, OpenMode::Write).unwrap())
        .unwrap()
        .into_parts();
    let host = confirming_host();
    let sessions = AppSessions::new(Arc::clone(&host), Arc::clone(&bus));
    let label = fid_bus::SessionId::new("window").unwrap();
    let window = host.open(fid_bus_api::PortKind::Cli, label, bus).unwrap();
    let window = fid_surface::inproc::InProcTransport::new(Box::new(window), Box::new(SystemKeySource::new()));
    let mut window = Tracker::new(window, InstantClock::new(), SystemKeySource::new());
    let mut agent = Tracker::new(Sent(sessions.open().unwrap()), InstantClock::new(), SystemKeySource::new());
    fn ask<T: BusTransport>(
        t: &mut Tracker<T, InstantClock, SystemKeySource>,
        command: &str,
        params: &[(&str, fid_canon::CValue)],
    ) -> Envelope {
        let command = fid_types::CommandId::parse(command).unwrap();
        let id = t.submit(command, obj(params), Duration::from_secs(60)).unwrap();
        while !matches!(t.state(id), Some(State::Finished(_)) | None) {
            t.pump(&mut ());
        }
        t.take(id).unwrap().envelope
    }

    let begun = ask(&mut agent, "project.create_group@1", &[("name", s("before"))]);
    assert_eq!(begun.outcome, Outcome::Committed, "{begun:?}");
    let mut made = |command: &str, params: &[(&str, fid_canon::CValue)]| {
        let e = ask(&mut window, command, params);
        assert_eq!(e.outcome, Outcome::Committed, "{command}: {e:?}");
        let result = e.result.unwrap();
        (e.journal_entry_hash.unwrap(), move |key: &str| s(&text_at(&result, &[key]).unwrap()))
    };
    let points = fid_canon::parse(b"[[0,0,0],[0.1,0,0],[0,0.1,0],[0.1,0.1,0.001]]").unwrap();
    let (first, set) = made("geo.create_point_set@1", &[("name", s("top")), ("points", points)]);
    let (last, _) = made("fit.ls_plane@1", &[("element", set("element")), ("name", s("A"))]);
    let (_, program) = made("program.from_journal@1", &[("from", s(&first)), ("to", s(&last))]);
    let (id, digest) = (program("program_id"), program("draft_digest"));
    let of = |id: &fid_canon::CValue| [("program", id.clone()), ("expected_digest", digest.clone())];

    let older = ask(&mut agent, "program.check@1", &[("program_id", id.clone())]);
    assert_eq!(older.outcome, Outcome::Failed, "the branch of the agent does not have it: {older:?}");
    let nobody = obj(&of(&s("01900000-0000-7000-8000-000000000001")));
    let nobody = ask(&mut agent, FILE_REQUEST, &[("command", s("program.release@1")), ("params", nobody)]);
    assert_eq!((nobody.outcome.clone(), nobody.request_id.clone()), (Outcome::Failed, None), "{nobody:?}");
    let release = [("command", s("program.release@1")), ("params", obj(&of(&id)))];
    let filed = ask(&mut agent, FILE_REQUEST, &release);
    assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
    drop((agent, window, sessions, guard));
}

struct Sent(Box<dyn fid_ctrl::ExecSession>);

impl BusTransport for Sent {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        self.0.send(r)
    }
    fn recv(&mut self) -> Option<BusEvent> {
        self.0.recv()
    }
}

/// How long a client waits at most to be told that there is no app: the 5 s of the search and a little.
const TOLD: Duration = Duration::from_secs(6);

/// BRIDGE AC-2, the search alone: no app known, none announced yet, and one that was there and is gone.
#[test]
fn ac2_the_search_for_an_app_ends_in_time() {
    let base = temp_dir("bridge-search");
    let place = |name: &str| Target {
        runtime_dir: base.join(name).join("run"),
        token_path: base.join(name).join("profile").join("ctrl.token"),
        instance_id: None,
        timeout: CONNECT_TIMEOUT,
    };
    // An app that ended without taking its announcement with it.
    let left = place("left");
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let gone = Discovery::new("127.0.0.1".parse().unwrap(), port, &"ab".repeat(16));
    fid_ctrl::discovery::write(&left.runtime_dir, &gone).unwrap();

    let surface = fid_compose::mcp::served_surface().unwrap();
    for (case, target) in
        [("no app is known", None), ("none was ever there", Some(place("never"))), ("it is gone", Some(left))]
    {
        let start = Instant::now();
        let refused = fid_mcp::modes::bridge::connect(target.as_ref(), &surface, CONNECT_TIMEOUT).unwrap_err();
        let took = start.elapsed();
        assert_eq!(refused.code, "app_unreachable", "{case}: {refused}");
        assert!(took < TOLD, "{case}: the search alone took {took:?}");
    }
}

/// BRIDGE AC-2, SELECT AC-3: with no app, and with both flags, nothing is served.
#[test]
fn ac2_ac3_without_an_app_nothing_is_served() {
    let base = temp_dir("bridge-none");
    std::fs::create_dir_all(base.join("run")).unwrap();
    // An unknown profile is reported when all is ready and nothing has been looked for yet, so this is how long the
    // program needs to start here and now. The search has a limit of its own above.
    let start = Instant::now();
    assert_eq!(fid(&["--server", "none-such"], None).wait_with_output().unwrap().status.code(), Some(2));
    let starting = start.elapsed();
    for (args, app, exit, code) in [
        (&["--bridge"][..], Some(base.as_path()), 6, "app_unreachable"),
        (&["--bridge"][..], None, 6, "app_unreachable"),
        (&[][..], Some(base.as_path()), 6, "app_unreachable"),
        (&["--bridge", "--headless"][..], Some(base.as_path()), 2, "mode_conflict"),
    ] {
        let start = Instant::now();
        let mut child = fid(args, app);
        // A client that asks at once gets no answer.
        let _ = writeln!(child.stdin.take().unwrap(), r#"{{"id":1,"jsonrpc":"2.0","method":"tools/list"}}"#);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(exit), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(String::from_utf8(out.stderr).unwrap().contains(code), "{args:?}");
        let took = start.elapsed();
        assert!(took < 2 * starting + TOLD, "{args:?}: {took:?}, of which a start takes {starting:?}");
    }
}

/// SELECT REQ-001 and AC-5: the setting refuses by default, is an admin setting, and an agent has no
/// command that sets one.
#[test]
fn ac5_only_an_admin_changes_what_happens_without_an_app() {
    let base = temp_dir("bridge-setting");
    let store = |scope, name: &str| FileStore::new(scope, base.join(name)).unwrap();
    let machine = store(Scope::Machine, "machine.json");
    let read = |value: Option<&str>| {
        if let Some(value) = value {
            let file = format!(r#"{{"format":"fid-settings/1","values":{{"mcp.app_closed_action":"{value}"}}}}"#);
            std::fs::write(base.join("user.json"), file).unwrap();
        }
        let user = store(Scope::User, "user.json");
        app_closed_action(&Sources { project: None, user: &user, machine: &machine })
    };
    assert_eq!(read(None), AppClosedAction::Refuse);
    assert_eq!(read(Some("headless")), AppClosedAction::Headless);
    assert_eq!(read(Some("always")), AppClosedAction::Refuse);

    let settings = fid_registry_build::workspace_settings(&fid_registry_build::workspace_catalogue().unwrap()).unwrap();
    let declared = settings.get("mcp.app_closed_action").unwrap();
    assert!(declared.admin() && declared.allows(Scope::User));
    assert!(!declared.allows(Scope::Project), "a project that somebody sends must not decide it");
    let surface = fid_compose::mcp::workspace_surface().unwrap();
    assert!(surface.catalog().names().all(|name| name != "settings_set_admin_value"));
}

/// CORE.JRN.BR.PROMO REQ-008: a session whose work another session adopts goes on, and that can be adopted too.
#[test]
fn a_session_whose_work_another_one_promoted_goes_on() {
    let base = temp_dir("bridge-promoted");
    let dir = new_project(&base);
    let project = OpenedProject::open(&dir, OpenMode::Write).unwrap();
    let (bus, _guard) = Composition::workspace().unwrap().compose_project(project).unwrap().into_parts();
    let sessions = AppSessions::new(confirming_host(), bus);
    let open = || Tracker::new(Sent(sessions.open().unwrap()), InstantClock::new(), SystemKeySource::new());
    let (mut worker, mut other) = (open(), open());
    let call = |t: &mut Tracker<_, _, _>, id: &str, params: CValue| {
        let id = t.submit(fid_types::CommandId::parse(id).unwrap(), params, Duration::from_secs(60)).unwrap();
        while !matches!(t.state(id), Some(State::Finished(_)) | None) {
            t.pump(&mut ());
        }
        t.take(id).unwrap().envelope
    };
    for n in 1..=2 {
        let made = call(&mut worker, "project.create_group@1", obj(&[("name", s(&format!("round {n}")))]));
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
        let (source, target) = (s(&format!("agent/ctrl/{n}")), s("main"));
        let ends = obj(&[("source", source.clone()), ("target", target.clone())]);
        let diff = call(&mut other, "journal.diff_branch@1", ends).result.unwrap();
        let head = |side: &str| text_at(&diff, &[side, "head"]).map_or(CValue::Null, |h| s(&h));
        let params = obj(&[
            ("source", source),
            ("target", target),
            ("source_head", head("source")),
            ("target_head", head("target")),
            ("diff", s(&fid_canon::digest(&diff).unwrap().to_string())),
        ]);
        let promoted = call(&mut other, "journal.promote_branch@1", params);
        assert_eq!(promoted.outcome, Outcome::Committed, "round {n}: {promoted:?}");
    }
}
