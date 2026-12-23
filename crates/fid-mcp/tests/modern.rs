//! Revision 2026-07-28 of MCP (spec node AUTO.MCP.SESS AC-6 to AC-9, AUTO.MCP.DISC AC-9; D-070).
//! What needs a real project and other clients is in `crates/fid-compose/tests/mcp.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_mcp::modes::headless::{self, Folder, HeadlessHost, Opened};
use fid_mcp::modes::{stoppable, Access, EmbeddedSurface, ModeFailure, Options, StopHandle};
use fid_mcp::profiles::ResolvedProfile;
use fid_mcp::session::modern::MAX_SUBSCRIPTIONS;
use fid_mcp::session::{McpTransport, Session, SessionCatalog, SessionConfig};
use fid_surface::jobs::{
    uuid_v7, BusEvent, BusRequest, BusTransport, InstantClock, Purpose, SendError, State, SystemKeySource, Tracker,
};
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, PrincipalKind};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Cursor, Write};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path)).unwrap()
}

/// Answers within the send, as the bus of this process does. A `sim.run_program@1` takes `slow`.
struct Bus {
    ran: Arc<Mutex<Vec<String>>>,
    slow: Duration,
    events: VecDeque<BusEvent>,
}

impl BusTransport for Bus {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        assert_eq!(r.purpose, Purpose::Submit);
        let id = r.command.as_str();
        self.ran.lock().unwrap().push(id.to_string());
        assert_ne!(id, "align.run_bestfit@2", "this command panics");
        if ["program.save_draft@1", "sim.run_program@1"].contains(&id) {
            std::thread::sleep(self.slow);
        }
        let mut envelope = Envelope::bare(id, Outcome::Computed);
        if id == "program.save_draft@1" {
            envelope.outcome = Outcome::Committed;
            envelope.journal_entry_hash = Some(format!("sha256:{}", "ab".repeat(32)));
        }
        if matches!(&r.params, CValue::Obj(p) if p.contains_key("mute")) {
            envelope = Envelope::bare(id, Outcome::NoReply);
        }
        if ["rpt.release_report@1", "egress.send@1"].contains(&id) {
            envelope.outcome = Outcome::RequestFiled;
            envelope.request_id = Some("req-1".to_string());
        }
        let job = uuid_v7(1_700_000_000_000, 7);
        self.events.push_back(BusEvent::Accepted { key: r.key, job });
        if id == "sim.run_program@1" {
            for (fraction, stage) in [(0.25, "a"), (0.25, "again"), (0.75, "b")] {
                self.events.push_back(BusEvent::Progress { job, fraction, stage: stage.to_string() });
            }
        }
        self.events.push_back(BusEvent::Finished { key: r.key, job, envelope: Box::new(envelope) });
        Ok(())
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.events.pop_front()
    }
}

impl McpTransport for Bus {
    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Agent
    }
}

type Ran = Arc<Mutex<Vec<String>>>;

fn bus(slow: Duration) -> (Bus, Ran) {
    let ran = Ran::default();
    (Bus { ran: Arc::clone(&ran), slow, events: VecDeque::new() }, ran)
}

const PROFILE: &str = r#"
format = "fid.mcp-profile"
version = 1
name = "core"
title = "Fixture"
domains = ["tools", "align", "egress", "motion", "plugin", "probe", "program", "project", "rpt", "sim", "trust"]
commands = []
front_door = [
  "tools.search_tools@1", "tools.describe_tool@1", "tools.invoke_readonly@1", "tools.enable_tools@1",
  "tools.list_domains@1", "tools.get_workflow@1",
]
"#;

fn surface() -> EmbeddedSurface {
    EmbeddedSurface::with_profiles(&fixture("manifest/min-classes.json"), &[("core.toml", PROFILE)]).unwrap()
}

type Served = Session<Bus, InstantClock, SystemKeySource>;

fn session(catalog: SessionCatalog, profile: ResolvedProfile, config: SessionConfig) -> (Served, Ran) {
    let (bus, ran) = bus(Duration::ZERO);
    let config = SessionConfig { agent_name: "fixture-agent".into(), ..config };
    (Session::new(profile, catalog, bus, InstantClock::new(), SystemKeySource::new(), config).unwrap(), ran)
}

fn full() -> (Served, Ran) {
    let s = surface();
    session(s.catalog().clone(), s.profile(None).unwrap(), SessionConfig::default())
}

fn at<'a>(v: &'a CValue, path: &str) -> &'a CValue {
    path.split('.').fold(v, |v, k| match v {
        CValue::Obj(o) => o.get(k).unwrap_or_else(|| panic!("no {k} of {path} in {v:?}")),
        CValue::Arr(a) => &a[k.parse::<usize>().unwrap()],
        other => panic!("{path}: {other:?}"),
    })
}

fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}

/// A request of the new revision; `params` is a JSON object.
fn modern(id: u32, method: &str, params: &str) -> CValue {
    let CValue::Obj(mut params) = parse(params.as_bytes()).unwrap() else { panic!("params") };
    let mut meta = match params.remove("_meta") {
        Some(CValue::Obj(m)) => m,
        _ => BTreeMap::new(),
    };
    meta.insert(VERSION.into(), text("2026-07-28"));
    meta.insert(CAPABILITIES.into(), parse(br#"{"elicitation":{}}"#).unwrap());
    params.insert("_meta".into(), CValue::Obj(meta));
    CValue::Obj(BTreeMap::from([
        ("jsonrpc".into(), text("2.0")),
        ("id".into(), CValue::Num(f64::from(id))),
        ("method".into(), text(method)),
        ("params".into(), CValue::Obj(params)),
    ]))
}

fn call(id: u32, tool: &str, arguments: &str) -> CValue {
    modern(id, "tools/call", &format!(r#"{{"name":"{tool}","arguments":{arguments}}}"#))
}

/// Sends one message and gives the raw answers.
fn send(s: &mut Served, message: &CValue) -> Vec<String> {
    let mut out = Vec::new();
    s.handle_line(&to_canonical_bytes(message).unwrap(), &mut out).unwrap();
    String::from_utf8(out).unwrap().lines().map(str::to_string).collect()
}

fn one(s: &mut Served, message: &CValue) -> CValue {
    let lines = send(s, message);
    assert_eq!(lines.len(), 1, "{lines:?}");
    parse(lines[0].as_bytes()).unwrap()
}

fn handshake(s: &mut Served, version: &str) -> CValue {
    let init =
        format!(r#"{{"jsonrpc":"2.0","id":900,"method":"initialize","params":{{"protocolVersion":"{version}"}}}}"#);
    let answer = one(s, &parse(init.as_bytes()).unwrap());
    let done = parse(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
    assert!(send(s, &done).is_empty());
    answer
}

#[test]
fn ac6_the_transcript_of_a_new_client() {
    let manifest = fixture("manifest/min-classes.json");
    let projection = fid_surface::project(&manifest).unwrap();
    let catalog = SessionCatalog::from_projection_and_manifest(&projection, &parse(&manifest).unwrap()).unwrap();
    let served = ["align.set_datum@1", "project.list_features@1", "rpt.release_report@1"];
    let profile = ResolvedProfile {
        name: "core".into(),
        title: "Fixture".into(),
        served: served.iter().map(|c| CommandId::parse(c).unwrap()).collect(),
        elsewhere: Default::default(),
        front_door: vec![],
    };
    let (mut s, ran) = session(catalog, profile, SessionConfig::default());
    let id = s.id().to_string();
    let mut out = Vec::new();
    s.serve_stdio_sync(Cursor::new(fixture("mcp/modern.jsonl")), &mut out).unwrap();
    let got = String::from_utf8(out).unwrap().replace(&id, "<UUID>");
    let want = String::from_utf8(fixture("mcp/modern.expected.jsonl")).unwrap();
    for (got, want) in got.lines().zip(want.lines()) {
        assert_eq!(got, want);
    }
    assert_eq!(got.lines().count(), want.lines().count());
    assert_eq!(*ran.lock().unwrap(), ["project.list_features@1", "rpt.release_report@1"]);
}

#[test]
fn ac7_no_request_changes_the_list() {
    let (mut s, _) = full();
    let list = modern(1, "tools/list", "{}");
    let before = send(&mut s, &list);
    let names: Vec<CValue> = match at(&parse(before[0].as_bytes()).unwrap(), "result.tools") {
        CValue::Arr(tools) => tools.iter().map(|t| at(t, "name").clone()).collect(),
        other => panic!("{other:?}"),
    };
    // Everything the profile serves except enable_tools; nothing of class M1, S1 or A0.
    assert_eq!(names.len(), 10 + 5, "{names:?}");
    assert!(names.contains(&text("align_set_datum")) && !names.contains(&text("tools_enable_tools")));
    assert!(names.is_sorted_by(|a, b| format!("{a:?}") < format!("{b:?}")));

    handshake(&mut s, "2025-06-18");
    let enable = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"tools_enable_tools","arguments":{"commands":["align.set_datum@1"]}}}"#;
    let lines = send(&mut s, &parse(enable.as_bytes()).unwrap());
    assert!(lines[1].contains("notifications/tools/list_changed"), "{lines:?}");
    assert_eq!(send(&mut s, &list), before);
    // The handshake client has its own short list.
    let old = one(&mut s, &parse(br#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#).unwrap());
    assert!(matches!(at(&old, "result.tools"), CValue::Arr(t) if t.len() == 7));
    assert!(!format!("{old:?}").contains("resultType"));

    let surface = surface();
    let config = SessionConfig { list_front_door: true, ..SessionConfig::default() };
    let (mut s, _) = session(surface.catalog().clone(), surface.profile(None).unwrap(), config);
    let short = one(&mut s, &list);
    assert!(matches!(at(&short, "result.tools"), CValue::Arr(t) if t.len() == 5));
    // What is not listed can be called all the same.
    assert_eq!(at(&one(&mut s, &call(2, "align_set_datum", "{}")), "result.isError"), &CValue::Bool(false));
}

#[test]
fn disc_ac9_tools_are_called_by_name_and_never_enabled() {
    let (mut s, ran) = full();
    let refused = one(&mut s, &call(1, "tools_enable_tools", r#"{"commands":["align.set_datum@1"]}"#));
    assert_eq!(at(&refused, "result.structuredContent.error.code"), &text("no_mcp_session"));
    assert_eq!(s.enabled_beyond_front_door_count(), 0);
    assert_eq!(at(&one(&mut s, &call(2, "align_set_datum", "{}")), "result.resultType"), &text("complete"));
    assert_eq!(*ran.lock().unwrap(), ["align.set_datum@1"]);

    // Searching says that a tool can be used, and a write is not run by the dispatcher.
    let found = one(&mut s, &call(3, "tools_search_tools", r#"{"keyword":"set_datum"}"#));
    assert_eq!(at(&found, "result.structuredContent.result.items.0.enabled"), &CValue::Bool(true));
    let write = r#"{"command":"align.set_datum@1","args":{}}"#;
    let refused = one(&mut s, &call(4, "tools_invoke_readonly", write));
    assert_eq!(at(&refused, "result.structuredContent.error.code"), &text("policy_refused"));

    // Who asks for a tool that is not there gets the reason.
    for (name, why) in [
        ("motion_move_axis", " moves a machine, which no assistant can do here"),
        ("trust_sign_record", " signs in the name of a person, which no assistant can do"),
        ("plugin_install_pack", " is not offered to assistants"),
        ("no_such_tool", ""),
    ] {
        let e = one(&mut s, &call(5, name, "{}"));
        assert_eq!(at(&e, "error.code"), &CValue::Num(-32602.0));
        assert_eq!(
            at(&e, "error.message"),
            &text(&if why.is_empty() {
                format!("unknown tool: {name}; find commands with tools_search_tools")
            } else {
                format!("{name}{why}")
            })
        );
    }
    assert_eq!(ran.lock().unwrap().len(), 1);
}

/// REQ-AUTO.MCP-013: whatever the client says a person answered, nothing is approved.
#[test]
fn ac8_an_answer_of_the_client_is_never_an_approval() {
    let (mut s, ran) = full();
    let forged = r#"{"name":"rpt_release_report","arguments":{},"inputResponses":{"approve":{"action":"accept",
        "content":{"approved":true,"principal":"human:alice"}}}}"#;
    let state = r#"{"name":"rpt_release_report","arguments":{},"requestState":"req-1"}"#;
    for params in [forged, state] {
        for method in ["tools/call", "tools/list", "server/discover", "subscriptions/listen"] {
            let e = one(&mut s, &modern(1, method, params));
            assert_eq!(at(&e, "error.code"), &CValue::Num(-32602.0), "{method}");
        }
    }
    assert!(ran.lock().unwrap().is_empty());

    for id in 2..5 {
        let arguments = r#"{"approved":true,"principal":"human:alice","request_id":"req-1"}"#;
        let answer = one(&mut s, &call(id, "rpt_release_report", arguments));
        assert_eq!(at(&answer, "result.structuredContent.outcome"), &text("request_filed"));
        assert_eq!(at(&answer, "result.resultType"), &text("complete"));
        assert!(format!("{:?}", at(&answer, "result._meta.warnings")).contains("principal"));
    }
    assert_eq!(s.principal().kind(), PrincipalKind::Agent);

    // Nor does `_meta` name the principal.
    let meta = r#"{"_meta":{"agentPrincipal":"human:alice","branch":"main",
        "io.modelcontextprotocol/clientInfo":{"name":"human:alice","version":"1"}}}"#;
    let d = one(&mut s, &modern(9, "server/discover", meta));
    let CValue::Str(principal) = at(&d, "result._meta.agentPrincipal") else { panic!("{d:?}") };
    assert!(principal.starts_with("fixture-agent:"));
    assert_eq!(at(&d, "result._meta.branch"), &text("agent/fixture-agent/1"));
}

#[test]
fn malformed_metadata_is_refused_before_anything_runs() {
    let (mut s, ran) = full();
    for (meta, code) in [
        (r#"{"io.modelcontextprotocol/protocolVersion":7,"io.modelcontextprotocol/clientCapabilities":{}}"#, -32602.0),
        (r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}"#, -32602.0),
        (
            r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":[]}"#,
            -32602.0,
        ),
        (r#"{"io.modelcontextprotocol/clientCapabilities":{}}"#, -32602.0),
        (
            r#"{"io.modelcontextprotocol/protocolVersion":"2025-06-18","io.modelcontextprotocol/clientCapabilities":{}}"#,
            -32022.0,
        ),
        ("{}", -32602.0),
    ] {
        let m = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"align_set_datum","_meta":{meta}}}}}"#
        );
        let e = one(&mut s, &parse(m.as_bytes()).unwrap());
        assert_eq!(at(&e, "error.code"), &CValue::Num(code), "{meta}");
        assert_eq!(at(&e, "error.data.supported.0"), &text("2026-07-28"), "{meta}");
    }
    // A completed handshake does not make up for what such a request lacks.
    handshake(&mut s, "2025-06-18");
    let m = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#;
    assert_eq!(at(&one(&mut s, &parse(m.as_bytes()).unwrap()), "error.code"), &CValue::Num(-32602.0));
    assert!(ran.lock().unwrap().is_empty());
}

#[test]
fn the_handshake_agrees_on_a_version_it_knows() {
    for (asked, got) in [("2025-06-18", "2025-06-18"), ("2025-11-25", "2025-11-25"), ("2026-07-28", "2025-11-25")] {
        let (mut s, _) = full();
        assert_eq!(at(&handshake(&mut s, asked), "result.protocolVersion"), &text(got));
    }
}

#[test]
fn subscriptions_are_bounded_and_their_ids_are_taken() {
    let (mut s, _) = full();
    let listen = |id| modern(id, "subscriptions/listen", r#"{"notifications":{"toolsListChanged":true}}"#);
    let most = u32::try_from(MAX_SUBSCRIPTIONS).unwrap();
    for id in 0..most {
        assert_eq!(at(&one(&mut s, &listen(id)), "method"), &text("notifications/subscriptions/acknowledged"));
    }
    assert_eq!(at(&one(&mut s, &listen(most)), "error.code"), &CValue::Num(-32602.0));
    assert_eq!(at(&one(&mut s, &modern(0, "tools/list", "{}")), "error.code"), &CValue::Num(-32600.0));
    let cancel = parse(br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":0}}"#).unwrap();
    assert!(send(&mut s, &cancel).is_empty());
    assert_eq!(at(&one(&mut s, &listen(most)), "method"), &text("notifications/subscriptions/acknowledged"));
    assert_eq!(at(&one(&mut s, &modern(77, "subscriptions/listen", "{}")), "error.code"), &CValue::Num(-32602.0));
}

// ------------------------------------------------------------------ live, over the worker thread

struct Host(Bus);

impl HeadlessHost for Host {
    type Transport = Bus;

    fn open(self, _project: Option<&str>, _agent: &str) -> Result<Opened<Bus>, ModeFailure> {
        Ok(Opened {
            transport: self.0,
            access: Access::Bus,
            branch_index: 1,
            folders: vec![("scans".into(), Folder::Read), ("out".into(), Folder::Write)],
        })
    }
}

struct Client {
    input: Option<std::io::PipeWriter>,
    lines: Receiver<(Instant, CValue)>,
    server: std::thread::JoinHandle<Result<(), ModeFailure>>,
    stop: StopHandle,
    ran: Ran,
}

impl Client {
    fn start(slow: Duration) -> Client {
        let (bus, ran) = bus(slow);
        let (from_client, input) = std::io::pipe().unwrap();
        let (output, mut to_client) = std::io::pipe().unwrap();
        let (from_client, stop) = stoppable(from_client).unwrap();
        let server = std::thread::spawn(move || {
            let mut surface = surface();
            surface.mark_long_running(&CommandId::parse("sim.run_program@1").unwrap());
            let options = Options::parse(&[]).unwrap();
            headless::run(Host(bus), &surface, &options, "test", from_client, &mut to_client)
        });
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if tx.send((Instant::now(), parse(line.unwrap().as_bytes()).unwrap())).is_err() {
                    return;
                }
            }
        });
        Client { input: Some(input), lines, server, stop, ran }
    }

    fn send(&mut self, message: &CValue) {
        let mut line = to_canonical_bytes(message).unwrap();
        line.push(b'\n');
        self.input.as_mut().unwrap().write_all(&line).unwrap();
    }

    fn cancel(&mut self, id: u32) {
        let m = format!(r#"{{"jsonrpc":"2.0","method":"notifications/cancelled","params":{{"requestId":{id}}}}}"#);
        self.send(&parse(m.as_bytes()).unwrap());
    }

    fn next(&self) -> (Instant, CValue) {
        self.lines.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    /// Ends the input and gives what still comes.
    fn end(mut self) -> (Vec<CValue>, Vec<String>) {
        drop(self.input.take());
        let (rest, ran, ended) = self.over();
        ended.unwrap();
        (rest, ran)
    }

    fn over(self) -> (Vec<CValue>, Vec<String>, Result<(), ModeFailure>) {
        let ended = self.server.join().unwrap();
        let rest = self.lines.iter().map(|(_, m)| m).collect();
        let ran = self.ran.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        (rest, ran, ended)
    }
}

/// AC-9, and that the result of a long command answers its request, after rising progress.
#[test]
fn ac9_the_server_answers_while_a_command_runs() {
    let mut c = Client::start(Duration::from_secs(2));
    let begun = Instant::now();
    c.send(&modern(1, "tools/call", r#"{"name":"sim_run_program","_meta":{"progressToken":"p"}}"#));
    c.send(&call(2, "align_set_datum", "{}"));
    c.send(&call(3, "project_list_features", "{}"));
    c.cancel(2);
    let asked = Instant::now();
    c.send(&modern(4, "server/discover", "{}"));
    let (when, discovered) = c.next();
    assert_eq!(at(&discovered, "id"), &CValue::Num(4.0));
    assert!(when - asked < Duration::from_millis(200), "{:?}", when - asked);

    for fraction in [0.25, 0.75] {
        let (_, p) = c.next();
        assert_eq!(at(&p, "method"), &text("notifications/progress"));
        assert_eq!(at(&p, "params.progress"), &CValue::Num(fraction));
    }
    let (when, done) = c.next();
    assert_eq!(
        (at(&done, "id"), at(&done, "result.structuredContent.outcome")),
        (&CValue::Num(1.0), &text("computed"))
    );
    assert!(when - begun >= Duration::from_secs(2));
    assert_eq!(at(&c.next().1, "id"), &CValue::Num(3.0));
    let (rest, ran) = c.end();
    assert!(rest.is_empty(), "{rest:?}");
    assert_eq!(ran, ["sim.run_program@1", "project.list_features@1"], "a cancelled call that had not begun ran");
}

#[test]
fn a_running_command_that_is_cancelled_gets_no_answer() {
    let mut c = Client::start(Duration::from_millis(300));
    c.send(&modern(1, "tools/call", r#"{"name":"sim_run_program","_meta":{"progressToken":"p"}}"#));
    while c.ran.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(2));
    }
    c.cancel(1);
    c.send(&call(2, "project_list_features", "{}"));
    assert_eq!(at(&c.next().1, "id"), &CValue::Num(2.0));
    let (rest, ran) = c.end();
    assert!(rest.is_empty(), "{rest:?}");
    assert_eq!(ran.len(), 2);
}

/// A client that closes its input at once still gets the answers to what it asked.
#[test]
fn calls_under_way_are_answered_when_the_input_ends() {
    let mut c = Client::start(Duration::from_millis(200));
    c.send(&call(1, "sim_run_program", "{}"));
    c.send(&call(2, "align_set_datum", "{}"));
    let (rest, ran) = c.end();
    let ids: Vec<&CValue> = rest.iter().map(|m| at(m, "id")).collect();
    assert_eq!(ids, [&CValue::Num(1.0), &CValue::Num(2.0)]);
    assert_eq!(ran.len(), 2);
}

#[test]
fn too_many_calls_at_once_are_not_run() {
    let mut c = Client::start(Duration::from_millis(400));
    c.send(&call(0, "sim_run_program", "{}"));
    for id in 1..=70 {
        c.send(&call(id, "project_list_features", "{}"));
    }
    let (rest, ran) = c.end();
    let outcome = |m: &CValue| at(m, "result.structuredContent.outcome").clone();
    let refused = rest.iter().filter(|m| outcome(m) == text("not_run")).count();
    assert_eq!(rest.len(), 71);
    assert_eq!(refused, 71 - 64);
    assert_eq!(ran.len(), 64);
}

/// The operator's stop: what waits never begins, what runs is waited for, and every call is answered.
#[test]
fn a_stop_lets_nothing_more_begin() {
    let mut c = Client::start(Duration::from_millis(300));
    for id in 1..=4 {
        c.send(&call(id, "sim_run_program", "{}"));
    }
    c.send(&call(5, "align_set_datum", "{}"));
    c.send(&modern(6, "server/discover", "{}"));
    assert_eq!(at(&c.next().1, "id"), &CValue::Num(6.0));
    // The first one has to run already: a stop before that would let not even it begin.
    let start = Instant::now();
    while c.ran.lock().unwrap().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(c.stop.stop());
    let (rest, ran, ended) = c.over();
    ended.unwrap();
    assert_eq!(ran, ["sim.run_program@1"]);
    let mut outcomes: Vec<CValue> = rest.iter().map(|m| at(m, "result.structuredContent.outcome").clone()).collect();
    outcomes.sort_by_key(|o| format!("{o:?}"));
    assert_eq!(outcomes, ["cancelled", "cancelled", "cancelled", "cancelled", "computed"].map(text));
}

/// REQ-AUTO.MCP.SESS-016: a client that cancels and tries again commits twice, and is told so.
#[test]
fn a_retry_is_told_what_the_cancelled_call_did() {
    let mut c = Client::start(Duration::from_millis(60));
    c.send(&call(1, "program_save_draft", "{}"));
    while c.ran.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(2));
    }
    c.cancel(1);
    c.send(&call(2, "program_save_draft", "{}"));
    let answer = c.next().1;
    assert_eq!(at(&answer, "id"), &CValue::Num(2.0));
    let CValue::Arr(warnings) = at(&answer, "result._meta.warnings") else { panic!("{answer:?}") };
    let [CValue::Str(told)] = warnings.as_slice() else { panic!("{warnings:?}") };
    assert!(
        told.contains("program.save_draft@1") && told.contains("committed its change as entry sha256:ab"),
        "{told}"
    );
    assert!(format!("{:?}", at(&answer, "result.content")).contains("WARNING"), "a model reads the content");
    // Many are named up to a limit and then counted.
    for id in 10..29 {
        c.send(&call(id, "program_save_draft", "{}"));
        while c.ran.lock().unwrap().len() < usize::try_from(id).unwrap() - 7 {
            std::thread::sleep(Duration::from_millis(2));
        }
        c.cancel(id);
    }
    c.send(&call(30, "project_list_features", "{}"));
    let answer = c.next().1;
    let CValue::Arr(warnings) = at(&answer, "result._meta.warnings") else { panic!("{answer:?}") };
    assert_eq!(warnings.len(), 17);
    assert!(format!("{:?}", warnings[16]).contains("3 more calls"), "{warnings:?}");
    // Once is enough.
    c.send(&call(3, "project_list_features", "{}"));
    assert!(!format!("{:?}", c.next().1).contains("warnings"));
    let (_, ran) = c.end();
    assert_eq!(ran.len(), 23);
}

/// A cancelled call that ends without a reply may have been carried out, and the client hears that too.
#[test]
fn a_cancelled_call_without_a_reply_may_have_counted() {
    let mut c = Client::start(Duration::from_millis(60));
    c.send(&call(1, "program_save_draft", r#"{"mute":true}"#));
    while c.ran.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(2));
    }
    c.cancel(1);
    c.send(&call(2, "project_list_features", "{}"));
    let answer = c.next().1;
    let CValue::Arr(warnings) = at(&answer, "result._meta.warnings") else { panic!("{answer:?}") };
    let [CValue::Str(told)] = warnings.as_slice() else { panic!("{warnings:?}") };
    assert!(told.contains("program.save_draft@1") && told.contains("may have been carried out"), "{told}");
    let (_, ran) = c.end();
    assert_eq!(ran.len(), 2);
}

/// Whoever waits for a bus that ended in a panic hears of it at once, not when the call runs out.
#[test]
fn a_dead_bus_says_so_to_a_tracker() {
    let (bus, _) = bus(Duration::ZERO);
    let transport = fid_mcp::modes::worker::WorkerTransport::new(bus).unwrap();
    let mut t = Tracker::new(transport, InstantClock::new(), SystemKeySource::new());
    let command = CommandId::parse("align.run_bestfit@2").unwrap();
    let id = t.submit(command, CValue::Obj(BTreeMap::new()), Duration::from_secs(600)).unwrap();
    let start = std::time::Instant::now();
    while !matches!(t.state(id), Some(State::Finished(_)) | None) {
        t.pump(&mut ());
        assert!(start.elapsed() < Duration::from_secs(10), "it waits for a reply that cannot come");
    }
    assert_eq!(t.take(id).unwrap().envelope.outcome, Outcome::NoReply);
}

/// A command that panics ends the bus and the session. Every call that the server had taken is
/// answered, none as done, and the process says that it failed.
#[test]
fn a_bus_that_dies_leaves_no_call_unanswered() {
    for _ in 0..60 {
        let mut c = Client::start(Duration::from_millis(5));
        // The first keeps the bus busy, so that the others are taken before it dies.
        c.send(&call(1, "sim_run_program", "{}"));
        c.send(&call(2, "align_run_bestfit_v2", "{}"));
        c.send(&call(3, "align_set_datum", "{}"));
        let (answers, ran, ended) = c.over();
        assert_eq!(ended.unwrap_err().code, "io_error");
        assert_eq!(ran, ["sim.run_program@1", "align.run_bestfit@2"]);
        let outcome = |id: f64| {
            let own = answers.iter().find(|a| at(a, "id") == &CValue::Num(id));
            own.map(|a| at(a, "result.structuredContent.outcome").clone())
        };
        assert_eq!(outcome(1.0), Some(text("computed")));
        assert_eq!(outcome(2.0), Some(text("no_reply")));
        assert!([None, Some(text("no_reply")), Some(text("not_run"))].contains(&outcome(3.0)), "{answers:?}");
    }
}

/// A handshake client that calls a long command gets its result: a command that runs inside the bus
/// call is no job that somebody could ask about later.
#[test]
fn a_handshake_client_gets_the_result_of_a_long_command() {
    let mut c = Client::start(Duration::from_millis(700));
    let plain = |id: u32, method: &str, params: &str| {
        parse(format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#).as_bytes()).unwrap()
    };
    c.send(&plain(1, "initialize", r#"{"protocolVersion":"2025-06-18"}"#));
    c.send(&parse(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap());
    c.send(&plain(2, "tools/call", r#"{"name":"tools_enable_tools","arguments":{"commands":["sim.run_program@1"]}}"#));
    c.send(&plain(3, "tools/call", r#"{"name":"sim_run_program","arguments":{}}"#));
    let answer = loop {
        let (_, m) = c.next();
        if matches!(&m, CValue::Obj(o) if o.get("id") == Some(&CValue::Num(3.0))) {
            break m;
        }
    };
    assert_eq!(at(&answer, "result.structuredContent.outcome"), &text("computed"));
    assert!(c.end().0.is_empty());
}
