//! What the modes of `fid mcp` share, and headless mode over a fake bus (spec node
//! AUTO.MCP.MODES.HEADLESS). The criteria that need a real project are in
//! `crates/fid-compose/tests/mcp.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_mcp::modes::headless::{self, locked_by, Folder, HeadlessHost, Holder, Opened};
use fid_mcp::modes::{stoppable, Access, EmbeddedSurface, ModeFailure, Options};
use fid_mcp::session::McpTransport;
use fid_surface::jobs::{uuid_v7, BusEvent, BusRequest, BusTransport, Purpose, SendError};
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, PrincipalKind};
use std::collections::VecDeque;
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path)).unwrap()
}

fn options(args: &[&str]) -> Result<Options, ModeFailure> {
    Options::parse(&args.iter().map(|a| (*a).to_string()).collect::<Vec<_>>())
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
  "tools.list_domains@1", "tools.get_workflow@1", "align.set_datum@1", "align.run_bestfit@1",
  "project.list_features@1", "program.save_draft@1", "rpt.release_report@1", "egress.send@1",
]
"#;

fn surface() -> EmbeddedSurface {
    EmbeddedSurface::with_profiles(&fixture("manifest/min-classes.json"), &[("core.toml", PROFILE)]).unwrap()
}

/// What the fake bus saw, and whether it is still there.
#[derive(Default)]
struct Seen {
    sent: Mutex<Vec<(Purpose, String)>>,
    dropped: AtomicBool,
}

/// A bus that accepts every call as a job, finishes `sim.run_program@1` only when it is cancelled,
/// and everything else at once.
struct FakeBus {
    seen: Arc<Seen>,
    kind: PrincipalKind,
    events: VecDeque<BusEvent>,
    /// The key and command of the job that runs.
    running: Option<(fid_surface::jobs::Uuid, String)>,
}

impl BusTransport for FakeBus {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        let id = r.command.as_str().to_string();
        self.seen.sent.lock().unwrap().push((r.purpose, id.clone()));
        let job = uuid_v7(1_700_000_000_000, 7);
        let finished = |key, id: &str, outcome| {
            let envelope = Box::new(Envelope::bare(id, outcome));
            BusEvent::Finished { key, job, envelope }
        };
        match r.purpose {
            Purpose::Submit => {
                self.events.push_back(BusEvent::Accepted { key: r.key, job });
                if id == "sim.run_program@1" {
                    self.running = Some((r.key, id));
                } else {
                    self.events.push_back(finished(r.key, &id, Outcome::Computed));
                }
            }
            // The end is that of the call, not of the request to cancel it.
            Purpose::Cancel => {
                let ended = self.running.take().map(|(key, id)| finished(key, &id, Outcome::Cancelled));
                self.events.extend(ended);
            }
            Purpose::Wait => {}
        }
        Ok(())
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.events.pop_front()
    }
}

impl McpTransport for FakeBus {
    fn principal_kind(&self) -> PrincipalKind {
        self.kind
    }
}

impl Drop for FakeBus {
    fn drop(&mut self) {
        self.seen.dropped.store(true, Ordering::SeqCst);
    }
}

struct FakeHost {
    seen: Arc<Seen>,
    access: Access,
    kind: PrincipalKind,
}

impl HeadlessHost for FakeHost {
    type Transport = FakeBus;
    fn open(self, _: Option<&str>, _: &str) -> Result<Opened<FakeBus>, ModeFailure> {
        let transport = FakeBus { seen: self.seen, kind: self.kind, events: VecDeque::new(), running: None };
        Ok(Opened {
            transport,
            access: self.access,
            branch_index: 3,
            folders: vec![("scans".into(), Folder::Read), ("out".into(), Folder::Write)],
        })
    }
}

fn holder(pid: u32, host: &str) -> Holder {
    Holder { pid, host: host.to_string(), since: "2026-12-22T15:20:00Z".to_string() }
}

const HELLO: &str = r#"{"id":1,"jsonrpc":"2.0","method":"initialize","params":{}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;

/// The replies to `lines` after the handshake, in order.
fn session(access: Access, lines: &str) -> (Vec<CValue>, Arc<Seen>) {
    session_on(&surface(), access, lines)
}

fn session_on(surface: &EmbeddedSurface, access: Access, lines: &str) -> (Vec<CValue>, Arc<Seen>) {
    let seen = Arc::new(Seen::default());
    let host = FakeHost { seen: Arc::clone(&seen), access, kind: PrincipalKind::Agent };
    let mut out = Vec::new();
    let input = Cursor::new(format!("{HELLO}{lines}").into_bytes());
    headless::run(host, surface, &options(&[]).unwrap(), "flag", input, &mut out).unwrap();
    assert!(seen.dropped.load(Ordering::SeqCst), "the transport outlives the session");
    let lines = String::from_utf8(out).unwrap().lines().map(|l| parse(l.as_bytes()).unwrap()).collect();
    (lines, seen)
}

fn at<'a>(v: &'a CValue, path: &[&str]) -> &'a CValue {
    path.iter().fold(v, |v, k| match v {
        CValue::Obj(o) => o.get(*k).unwrap_or_else(|| panic!("no {k} in {v:?}")),
        other => panic!("{other:?}"),
    })
}

fn text<'a>(v: &'a CValue, path: &[&str]) -> &'a str {
    match at(v, path) {
        CValue::Str(s) => s,
        other => panic!("{other:?}"),
    }
}

fn call(id: u32, tool: &str, args: &str) -> String {
    format!(
        "{{\"id\":{id},\"jsonrpc\":\"2.0\",\"method\":\"tools/call\",\"params\":{{\"arguments\":{args},\"name\":\"{tool}\"}}}}\n"
    )
}

const LIST: &str = "{\"id\":2,\"jsonrpc\":\"2.0\",\"method\":\"tools/list\"}\n";

/// The tool list in headless mode, as bytes.
fn headless_list(access: Access) -> Vec<u8> {
    let (replies, _) = session(access, LIST);
    let mut bytes = to_canonical_bytes(at(&replies[1], &["result"])).unwrap();
    bytes.push(b'\n');
    bytes
}

/// AC-2: the list is the recorded one of bridge mode, whatever the project may be used for.
/// `FID_WRITE_FIXTURES=1` records it again after a change of the fixture manifest.
#[test]
fn ac2_the_list_equals_that_of_bridge_mode() {
    let list = headless_list(Access::Bus);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mcp/modes/bridge-list.json");
    if std::env::var_os("FID_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &list).unwrap();
    }
    assert!(list == std::fs::read(&path).unwrap(), "the tool list differs from fixtures/mcp/modes/bridge-list.json");
    assert!(list == headless_list(locked_by(Some(&holder(7, "host")))));
}

/// AC-5, REQ-007: no M1, S1 or A0 command in the list or in any page of the search, and none can be
/// described, enabled or called.
#[test]
fn ac5_forbidden_classes_do_not_exist() {
    let forbidden = ["motion.move_axis", "plugin.install_pack", "trust.sign_record"];
    let mut lines = LIST.to_string();
    lines += &call(3, "tools_search_tools", "{}");
    for (i, command) in forbidden.iter().enumerate() {
        let id = 10 * (i as u32 + 1);
        lines += &call(id, "tools_describe_tool", &format!(r#"{{"command":"{command}@1"}}"#));
        lines += &call(id + 1, "tools_enable_tools", &format!(r#"{{"commands":["{command}@1"]}}"#));
        lines += &call(id + 2, &command.replace('.', "_"), "{}");
    }
    let (replies, seen) = session(Access::Bus, &lines);
    for reply in &replies[1..3] {
        let bytes = String::from_utf8(to_canonical_bytes(reply).unwrap()).unwrap();
        for command in forbidden {
            assert!(!bytes.contains(command) && !bytes.contains(&command.replace('.', "_")), "{command}: {bytes}");
        }
    }
    // The one page there is: it has the commands an agent may use.
    let page = String::from_utf8(to_canonical_bytes(&replies[2]).unwrap()).unwrap();
    assert!(page.contains("align.set_datum") && !page.contains(r#"cursor":""#), "{page}");
    for group in replies[3..].chunks(3) {
        assert_eq!(text(&group[0], &["result", "structuredContent", "outcome"]), "failed");
        assert_eq!(text(&group[1], &["result", "structuredContent", "outcome"]), "failed");
        let why = text(&group[2], &["error", "message"]);
        assert!(["moves a machine", "is not offered", "signs in the name"].iter().any(|w| why.contains(w)), "{why}");
    }
    assert!(seen.sent.lock().unwrap().is_empty());
}

/// AC-4 and REQ-005: read-only, W1, W2 and W3 are refused with the holder and reach no bus, also
/// through the read-only invocation; reads pass.
#[test]
fn ac4_read_only_refuses_every_write_class() {
    let writes = ["program_save_draft", "align_set_datum", "rpt_release_report"];
    let mut lines = String::new();
    for (i, tool) in writes.iter().enumerate() {
        lines += &call(10 + i as u32, tool, "{}");
    }
    lines += &call(20, "tools_invoke_readonly", r#"{"command":"align.set_datum@1","args":{}}"#);
    lines += &call(21, "project_list_features", "{}");
    let (replies, seen) = session(locked_by(Some(&holder(4711, "bench\u{202e}\n2"))), &lines);
    for reply in &replies[1..4] {
        let error = at(reply, &["result", "structuredContent", "error"]);
        assert_eq!(text(error, &["code"]), "conflict");
        assert!(text(error, &["message"]).contains("process 4711 on bench\\u{202e}\\u{a}2 holds"), "{error:?}");
        assert!(text(error, &["message"]).contains("since 2026-12-22T15:20:00Z"), "{error:?}");
    }
    assert_eq!(text(&replies[4], &["result", "structuredContent", "outcome"]), "failed");
    assert_eq!(text(&replies[5], &["result", "structuredContent", "outcome"]), "computed");
    assert_eq!(*seen.sent.lock().unwrap(), [(Purpose::Submit, "project.list_features@1".to_string())]);
}

/// An output that can be read while the session still writes to it.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Vec<u8>>>);

impl Shown {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl Write for Shown {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// AC-6, the jobs: a running job is cancelled when the session is stopped, before the transport,
/// which holds the lock, is dropped.
#[test]
fn ac6_a_stop_cancels_running_jobs() {
    let seen = Arc::new(Seen::default());
    let host = FakeHost { seen: Arc::clone(&seen), access: Access::Bus, kind: PrincipalKind::Agent };
    let mut surface = surface();
    assert!(surface.mark_long_running(&CommandId::parse("sim.run_program@1").unwrap()));
    let (input, mut to) = std::io::pipe().unwrap();
    let (input, stop) = stoppable(input).unwrap();
    let enable = call(5, "tools_enable_tools", r#"{"commands":["sim.run_program@1"]}"#);
    write!(to, "{HELLO}{enable}{}", call(6, "sim_run_program", "{}")).unwrap();
    let shown = Shown::default();
    let mut out = shown.clone();
    let session =
        std::thread::spawn(move || headless::run(host, &surface, &options(&[]).unwrap(), "flag", input, &mut out));
    // A stop before the client is told of its job is answered with `cancelled` alone, which is another case.
    let start = Instant::now();
    while !shown.text().contains(r#""outcome":"accepted""#) {
        assert!(start.elapsed() < Duration::from_secs(20), "{}", shown.text());
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!seen.dropped.load(Ordering::SeqCst));
    assert!(stop.stop());
    session.join().unwrap().unwrap();
    let run = "sim.run_program@1".to_string();
    let sent = seen.sent.lock().unwrap();
    assert_eq!(sent.first(), Some(&(Purpose::Submit, run)));
    assert_eq!(sent.iter().filter(|(p, _)| *p == Purpose::Cancel).count(), 1, "{sent:?}");
    assert!(seen.dropped.load(Ordering::SeqCst));
}

/// REQ-AUTO.MCP.SESS-015: by revision 2026-07-28 too, cancelling a call cancels the job it became.
/// The call gets no answer, and the next one is served.
#[test]
fn a_modern_cancellation_reaches_the_job() {
    let seen = Arc::new(Seen::default());
    let host = FakeHost { seen: Arc::clone(&seen), access: Access::Bus, kind: PrincipalKind::Agent };
    let (input, mut to) = std::io::pipe().unwrap();
    let session = std::thread::spawn(move || {
        let mut out = Vec::new();
        headless::run(host, &surface(), &options(&[]).unwrap(), "flag", input, &mut out).map(|()| out)
    });
    let modern = |id: u32, tool: &str| {
        format!(
            r#"{{"id":{id},"jsonrpc":"2.0","method":"tools/call","params":{{"name":"{tool}","arguments":{{}},"_meta":{{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{{}}}}}}}}"#
        ) + "\n"
    };
    let reached = |purpose: Purpose| {
        let start = std::time::Instant::now();
        while !seen.sent.lock().unwrap().iter().any(|(p, _)| *p == purpose) {
            assert!(start.elapsed() < Duration::from_secs(10), "no {purpose:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    write!(to, "{}", modern(1, "sim_run_program")).unwrap();
    reached(Purpose::Submit);
    writeln!(to, r#"{{"jsonrpc":"2.0","method":"notifications/cancelled","params":{{"requestId":1}}}}"#).unwrap();
    reached(Purpose::Cancel);
    write!(to, "{}", modern(2, "project_list_features")).unwrap();
    drop(to);
    let out = String::from_utf8(session.join().unwrap().unwrap()).unwrap();
    let replies: Vec<CValue> = out.lines().map(|l| parse(l.as_bytes()).unwrap()).collect();
    assert_eq!(replies.len(), 1, "{out}");
    assert_eq!(at(&replies[0], &["id"]), &CValue::Num(2.0));
}

/// AUTO.MCP.SKILLS over MCP: a client finds the guides and reads their Skills. Neither
/// this nor the list of domains reaches the bus.
#[test]
fn workflows_and_domains_are_answered_by_the_server() {
    let profile = |served: &str| {
        let tools = &PROFILE[PROFILE.find("front_door").unwrap()..PROFILE.find("\"align.set_datum").unwrap()];
        format!(
            "format = \"fid.mcp-profile\"\nversion = 1\nname = \"{served}\"\ntitle = \"F\"\n\
             domains = [\"tools\", \"demo\", \"request\"]\ncommands = []\n{tools}]\n"
        )
    };
    let manifest = fixture("manifest/guides.json");
    let of = |name: &str| {
        EmbeddedSurface::with_profiles(&manifest, &[("a", &profile("core")), ("b", &profile(name))]).unwrap()
    };
    let lines = call(3, "tools_get_workflow", "{}")
        + &call(4, "tools_get_workflow", r#"{"name":"demo.align_scan"}"#)
        + &call(5, "tools_get_workflow", r#"{"name":"demo.nope"}"#)
        + &call(6, "tools_get_workflow", r#"{"name":7}"#)
        + &call(7, "tools_list_domains", "{}");
    let (replies, seen) = session_on(&of("other"), Access::Bus, &lines);
    let result = ["result", "structuredContent", "result"];
    let bytes = |v: &CValue| String::from_utf8(to_canonical_bytes(v).unwrap()).unwrap();
    assert!(bytes(at(&replies[1], &result)).contains("demo.align_scan"));
    assert!(bytes(at(&replies[2], &result)).contains("Call `demo_release_plan`"));
    for refused in &replies[3..5] {
        assert_eq!(text(refused, &["result", "structuredContent", "outcome"]), "failed");
    }
    assert!(bytes(at(&replies[5], &result)).contains("demo"));
    assert!(seen.sent.lock().unwrap().is_empty());

    // Another profile finds it too: it hides nothing.
    let seen = Arc::new(Seen::default());
    let host = FakeHost { seen, access: Access::Bus, kind: PrincipalKind::Agent };
    let mut out = Vec::new();
    let input = Cursor::new(format!("{HELLO}{lines}").into_bytes());
    let other = options(&["--server", "other"]).unwrap();
    headless::run(host, &of("other"), &other, "flag", input, &mut out).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("Call `demo_release_plan`"));
}

/// A transport that would act as a person is refused before anything is served.
#[test]
fn only_an_agent_gets_a_session() {
    for kind in [PrincipalKind::Human, PrincipalKind::Script, PrincipalKind::System] {
        let host = FakeHost { seen: Arc::default(), access: Access::Bus, kind };
        let mut out = Vec::new();
        let e = headless::run(host, &surface(), &options(&[]).unwrap(), "flag", Cursor::new(HELLO), &mut out);
        assert_eq!(e.unwrap_err().code, "non_agent_transport");
        assert!(out.is_empty());
    }
}

#[test]
fn the_command_line() {
    let o =
        options(&["--headless", "--project=root:a/b.fid", "--server", "inspect", "--agent-name", "Claude"]).unwrap();
    assert!(o.headless && !o.bridge);
    assert_eq!((o.project.as_deref(), o.server.as_deref()), (Some("root:a/b.fid"), Some("inspect")));
    assert_eq!(o.agent_name, "Claude");
    for (args, code, exit) in [
        (vec!["--bridge", "--headless"], "mode_conflict", 2),
        (vec!["--project", "/a/b.fid"], "raw_path_refused", 3),
        (vec!["--project", r"C:\a.fid"], "raw_path_refused", 3),
        (vec!["--project"], "usage_error", 2),
        (vec!["--project="], "usage_error", 2),
        (vec!["--server", "a", "--server", "b"], "usage_error", 2),
        (vec!["--bridge", "--project", "root:a/b.fid"], "usage_error", 2),
        (vec!["--agent-name", "human:x"], "invalid_agent_name", 2),
        (vec!["--confirm-human"], "usage_error", 2),
        (vec!["serve"], "usage_error", 2),
    ] {
        let e = options(&args).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit), (code, exit), "{args:?}: {e}");
    }
    // The path is not repeated: it may end up in a log.
    assert!(!options(&["--project", "/secret/b.fid"]).unwrap_err().to_string().contains("secret"));
    let e = surface().profile(Some("nosuch")).unwrap_err();
    assert_eq!((e.code.as_str(), e.exit), ("unknown_profile", 2));
}

#[test]
fn a_stoppable_input_gives_every_byte_and_then_ends() {
    let bytes: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
    let (mut input, stop) = stoppable(Cursor::new(bytes.clone())).unwrap();
    let mut read = Vec::new();
    input.read_to_end(&mut read).unwrap();
    assert!(read == bytes);
    assert!(stop.stop());
    assert!(!stop.stop());
    // A source that never ends: the stop ends it, and is told apart from the end of the source.
    let (never, _open) = std::io::pipe().unwrap();
    let (mut input, stop) = stoppable(never).unwrap();
    let reader = std::thread::spawn(move || input.read_to_end(&mut Vec::new()));
    stop.stop();
    assert_eq!(reader.join().unwrap().unwrap_err().kind(), fid_mcp::session::STOPPED);
}
