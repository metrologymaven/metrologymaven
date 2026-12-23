//! `fid mcp` on real projects (spec node AUTO.MCP.MODES.HEADLESS), and the test that
//! REQ-AUTO.SURF.COMPOSE-018 left to whoever lets an agent commit: its commits go to its own branch
//! and it works on the project with them, while nobody else sees them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::{parse, CValue};
use fid_compose::mcp::{served_surface, workspace_surface, AgentHost};
use fid_compose::{Composition, InProcessHost, OpenedProject, ProjectRef};
use fid_mcp::modes::{headless, stoppable, ModeFailure, Options, StopHandle};
use fid_mcp::profiles::check_all_served;
use fid_store::{OpenMode, Store};
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
#[cfg(unix)]
use std::time::{Duration, Instant};

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn options(args: &[&str]) -> Options {
    Options::parse(&args.iter().map(|a| (*a).to_string()).collect::<Vec<_>>()).unwrap()
}

fn agent(base: &Path, client: &str) -> InProcessHost {
    let root = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(&path.to_string_lossy()))])
    };
    let mut all = vec![root("projects", "export", base)];
    all.extend(Some(base.join("in")).filter(|p| p.is_dir()).map(|p| root("in", "import", &p)));
    let roots = Roots::from_value(&CValue::Arr(all)).unwrap();
    InProcessHost::with_agent(plain_host(), client, roots, Composition::workspace().unwrap()).unwrap()
}

// ------------------------------------------------------------------ an MCP client

/// One client and the session that serves it, over pipes.
struct Client {
    to: Option<PipeWriter>,
    from: BufReader<PipeReader>,
    session: Option<JoinHandle<Result<(), ModeFailure>>>,
    stop: StopHandle,
    init: CValue,
    next: u32,
}

impl Client {
    fn start(base: &Path, args: &[&str]) -> Client {
        Client::with(agent(base, &options(args).agent_name), args)
    }

    fn with(host: InProcessHost, args: &[&str]) -> Client {
        let mut client = Client::served(host, args);
        client.init = client.ask("initialize", r#"{"clientInfo":{"name":"human:root","version":"1"}}"#);
        client.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        client
    }

    fn without_handshake(base: &Path, args: &[&str]) -> Client {
        Client::served(agent(base, &options(args).agent_name), args)
    }

    fn served(host: InProcessHost, args: &[&str]) -> Client {
        let options = options(args);
        Client::over(host, options)
    }

    fn over(host: InProcessHost, options: Options) -> Client {
        let (input, to) = std::io::pipe().unwrap();
        let (from, mut output) = std::io::pipe().unwrap();
        let (input, stop) = stoppable(input).unwrap();
        let session = std::thread::spawn(move || {
            let surface = served_surface()?;
            headless::run(AgentHost::new(host), &surface, &options, "flag", input, &mut output)
        });
        let from = BufReader::new(from);
        Client { to: Some(to), from, session: Some(session), stop, init: CValue::Null, next: 1 }
    }

    fn write(&mut self, line: &str) {
        writeln!(self.to.as_mut().unwrap(), "{line}").unwrap();
    }

    fn read(&mut self) -> CValue {
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        parse(line.trim_end().as_bytes()).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    }

    fn ask(&mut self, method: &str, params: &str) -> CValue {
        let mut reply = self.reply(method, params);
        reply.remove("result").unwrap_or_else(|| panic!("{reply:?}"))
    }

    fn reply(&mut self, method: &str, params: &str) -> BTreeMap<String, CValue> {
        let id = self.next;
        self.next += 1;
        self.write(&format!(r#"{{"id":{id},"jsonrpc":"2.0","method":"{method}","params":{params}}}"#));
        loop {
            // Notifications come in between.
            if let CValue::Obj(reply) = self.read() {
                if reply.contains_key("id") {
                    return reply;
                }
            }
        }
    }

    fn call(&mut self, tool: &str, args: &str) -> Envelope {
        let reply = self.ask("tools/call", &format!(r#"{{"name":"{tool}","arguments":{args}}}"#));
        let CValue::Obj(mut reply) = reply else { panic!() };
        let envelope = fid_canon::to_canonical_bytes(&reply.remove("structuredContent").unwrap()).unwrap();
        let envelope = Envelope::decode(&envelope).unwrap();
        envelope.validate().unwrap();
        envelope
    }

    /// Makes the tool of `command` callable and calls it.
    fn run(&mut self, command: &str, args: &str) -> Envelope {
        let enabled = self.call("tools_enable_tools", &format!(r#"{{"commands":["{command}"]}}"#));
        assert_eq!(enabled.outcome, Outcome::Computed, "{enabled:?}");
        self.call(&command.replace('.', "_").replace("@1", ""), args)
    }

    fn end(mut self) -> Result<(), ModeFailure> {
        drop(self.to.take());
        self.session.take().unwrap().join().unwrap()
    }
}

fn message(e: &Envelope) -> String {
    e.error.as_ref().map(|e| e.message.clone()).unwrap_or_default()
}

fn min_project(base: &Path) -> PathBuf {
    // File by file: opening the fixture itself would leave database files next to it.
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let to = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &to);
            } else {
                std::fs::write(to, std::fs::read(entry.path()).unwrap()).unwrap();
            }
        }
    }
    let to = base.join("min.fid");
    copy(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/projects/min.fid"), &to);
    to
}

fn listed(e: &Envelope, key: &str) -> usize {
    match e.result.as_ref().unwrap() {
        CValue::Obj(o) => match &o[key] {
            CValue::Arr(a) => a.len(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

// ------------------------------------------------------------------ HEADLESS

/// AC-1: a write tool commits to the agent's branch, and the lock is free once the client is gone.
/// What a client says of itself, or puts into its arguments, changes neither.
#[test]
fn ac1_a_write_goes_to_the_agent_branch_and_the_lock_is_released() {
    let base = temp_dir("mcp-write");
    let dir = min_project(&base);
    let before = journal_headers(&dir).len();
    let mut c = Client::start(&base, &["--headless", "--project", "root:projects/min.fid", "--agent-name", "Claude X"]);
    let meta = |key: &str| text_at(&c.init, &["_meta", key]).unwrap();
    assert_eq!(meta("mode"), "headless");
    assert_eq!(meta("reason"), "flag");
    assert_eq!(meta("branch"), "agent/claude-x/1");
    assert!(meta("agentPrincipal").starts_with("Claude X:"));
    assert!(!lock_record(&dir).is_empty());

    let made = c.run("project.create_group@1", r#"{"name":"mine","branch":"main","principal":"human:root"}"#);
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    c.end().unwrap();
    assert_eq!(lock_record(&dir), "");

    let headers = journal_headers(&dir);
    assert_eq!(headers.len(), before + 1);
    let entry = headers.last().unwrap();
    assert_eq!(text_at(entry, &["branch"]).unwrap(), "agent/claude-x/1");
    assert_eq!(text_at(entry, &["principal", "kind"]).unwrap(), "agent");
}

/// The first alignment of a project is one by reference points, whose points nothing has used yet.
#[test]
fn an_agent_aligns_by_reference_points_first() {
    let base = temp_dir("mcp-rps");
    min_project(&base);
    let mut c = Client::start(
        &base,
        &["--headless", "--project", "root:projects/min.fid", "--agent-name", "Claude X", "--server", "inspect"],
    );
    let rows = [
        ([0.0, 0.0, 0.0], [0, 0, 1]),
        ([0.1, 0.0, 0.0], [0, 0, 1]),
        ([0.0, 0.08, 0.0], [0, 0, 1]),
        ([0.0, 0.0, -0.02], [0, 1, 0]),
        ([0.1, 0.0, -0.02], [0, 1, 0]),
        ([0.0, 0.04, -0.02], [1, 0, 0]),
    ];
    let mut points = Vec::new();
    for (i, (at, up)) in rows.iter().enumerate() {
        let made = c.run("geo.create_point_set@1", &format!(r#"{{"name":"p{i}","points":[{at:?}]}}"#));
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
        let id = text_at(made.result.as_ref().unwrap(), &["element"]).unwrap();
        let source = format!(r#"{{"Hit":{{"element":"{id}"}}}}"#);
        points.push(format!(r#"{{"name":"n{i}","nominal":{at:?},"vector":{up:?},"locked":true,"source":{source}}}"#));
    }
    let made = c.run("align.run_rps_vector@1", &format!(r#"{{"points":[{}]}}"#, points.join(",")));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    c.end().unwrap();
    std::fs::remove_dir_all(base).unwrap();
}

/// AC-3: a raw path is refused before the handshake, with exit 3 and nothing on standard output.
#[test]
fn ac3_a_raw_path_is_refused_before_the_handshake() {
    for (project, exit, code) in [
        (r"C:\data\min.fid", 3, "raw_path_refused"),
        ("/data/min.fid", 3, "raw_path_refused"),
        ("../min.fid", 3, "raw_path_refused"),
        ("root:", 2, "bad_handle"),
        ("root:projects/../min.fid", 3, "outside_root"),
        ("root:no-such-root/min.fid", 3, ""),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_fid"))
            .args(["mcp", "--headless", "--project", project])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(exit), "{project}: {stderr}");
        assert!(out.stdout.is_empty(), "{project}");
        assert!(stderr.contains(code), "{project}: {stderr}");
    }
}

/// AC-4: with the lock held by another, reads work, and a write names the holder and runs nothing.
#[test]
fn ac4_a_locked_project_is_read_only() {
    let base = temp_dir("mcp-locked");
    let dir = min_project(&base);
    let app = OpenedProject::open(&dir, OpenMode::Write).unwrap();
    let before = journal_headers(&dir).len();
    let mut c = Client::start(&base, &["--headless", "--project", "root:projects/min.fid"]);
    let shown = c.run("project.list_elements@1", "{}");
    assert_eq!(shown.outcome, Outcome::Computed, "{shown:?}");
    // Refused before a request is filed, too.
    const PROMOTE: &str = "journal.promote_branch@1";
    let zero = format!("sha256:{}", "0".repeat(64));
    let sides = format!(
        r#"{{"source":"agent/x/1","target":"main","source_head":"{zero}","target_head":"{zero}","diff":"{zero}"}}"#
    );
    let sides = sides.as_str();
    for (command, args) in [("project.create_group@1", r#"{"name":"mine"}"#), (PROMOTE, sides)] {
        let refused = c.run(command, args);
        assert_eq!(refused.outcome, Outcome::Failed, "{command}");
        assert_eq!(refused.error.as_ref().unwrap().code, fid_surface::ErrorCode::Conflict, "{command}: {refused:?}");
        assert!(message(&refused).contains(&format!("process {}", std::process::id())), "{}", message(&refused));
    }
    c.end().unwrap();
    // The holder still holds it.
    assert!(!lock_record(&dir).is_empty());
    assert_eq!(journal_headers(&dir).len(), before);
    drop(app);
}

/// D-134: an agent can find out what is damaged in a project that nobody can read any more. Everything else
/// says so, and nothing is written.
#[test]
fn a_damaged_project_can_be_checked_by_an_agent() {
    let base = temp_dir("mcp-damaged");
    let dir = min_project(&base);
    let store = Store::open(&dir, OpenMode::Read).unwrap();
    let digest: String = store
        .read(|c| {
            let sql = "SELECT digest FROM entry_blobs b JOIN entries e ON e.hash = b.entry_hash \
                       WHERE e.seq = 2 AND role = 'payload'";
            c.query_row(sql, [], |r| r.get(0))
        })
        .unwrap();
    drop(store);
    let hex = digest.strip_prefix("sha256:").unwrap();
    std::fs::write(dir.join("blobs/sha256").join(&hex[..2]).join(&hex[2..4]).join(hex), b"{").unwrap();
    let before = journal_headers(&dir).len();
    let mut c = Client::start(&base, &["--headless", "--project", "root:projects/min.fid"]);
    // It is told so before its first call: a list of the history does not say that it lacks something.
    let told = text_at(&c.init, &["instructions"]).unwrap();
    assert!(told.contains("is damaged") && told.contains("journal.verify_chain@1"), "{told}");
    let checked = c.run("journal.verify_chain@1", "{}");
    assert_eq!(checked.outcome, Outcome::Computed, "{checked:?}");
    let result = checked.result.unwrap();
    assert_eq!(text_at(&result, &["failure", "seq", "text"]).as_deref(), Some("2"), "{result:?}");
    assert_eq!(text_at(&result, &["damage", "count", "text"]).as_deref(), Some("1"));
    let read = c.run("project.list_elements@1", "{}");
    assert!(message(&read).contains("entry 2 (blob/corrupt)"), "{read:?}");
    let write = c.run("project.create_group@1", r#"{"name":"mine"}"#);
    assert_eq!(write.outcome, Outcome::Failed);
    assert!(message(&write).contains("damaged"), "{write:?}");
    c.end().unwrap();
    assert_eq!(journal_headers(&dir).len(), before);
}

/// REQ-AUTO.MCP.SESS-019: the same for a copy below a root for reading, whose history can be listed although its end
/// is lost. The list says it as well.
#[test]
fn an_agent_is_told_of_a_damaged_copy_for_reading() {
    let base = temp_dir("mcp-damaged-copy");
    let dir = min_project(&base);
    let (location, lock) = fid_store::ProjectLocation::open(&dir, OpenMode::Write).unwrap();
    let db = fid_store::schema::open_write(&location, &lock.unwrap()).unwrap();
    db.connection()
        .execute_batch(
            "PRAGMA foreign_keys = OFF; DROP TRIGGER entries_no_delete; \
             DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries); \
             CREATE TRIGGER entries_no_delete BEFORE DELETE ON entries BEGIN SELECT RAISE(ABORT, 'append_only'); END;",
        )
        .unwrap();
    drop(db);
    let root =
        CValue::Arr(vec![obj(&[("id", s("copies")), ("kind", s("import")), ("path", s(base.to_str().unwrap()))])]);
    let roots = fid_bus::policy::fs::Roots::from_value(&root).unwrap();
    let mut c = Client::with(
        InProcessHost::with_agent(plain_host(), "claude", roots, Composition::workspace().unwrap()).unwrap(),
        &["--headless", "--project", "root:copies/min.fid"],
    );
    let told = text_at(&c.init, &["instructions"]).unwrap();
    assert!(told.contains("The project of this session is damaged"), "{told}");
    let listed = c.run("journal.list_entries@1", "{}");
    assert_eq!(listed.outcome, Outcome::Computed, "{listed:?}");
    let CValue::Obj(result) = listed.result.unwrap() else { panic!() };
    assert!(result.contains_key("incomplete"), "{result:?}");
    c.end().unwrap();
}

/// REQ-AUTO.MCP.SESS-019: an agent is told that the last changes of its project are lost, and of a sound project
/// nothing of the kind.
#[test]
fn an_agent_is_told_of_a_lost_log() {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
            let at = to.join(e.file_name());
            if e.path().is_dir() {
                copy(&e.path(), &at);
            } else if !["lock", "project.db-wal"].iter().any(|n| e.file_name() == *n) {
                std::fs::copy(e.path(), at).unwrap();
            }
        }
    }
    let base = temp_dir("mcp-log");
    let dir = min_project(&base);
    let mut h = agent(&base, "claude");
    h.open_project(ProjectRef::Handle("root:projects/min.fid".to_string()), OpenMode::Write).unwrap();
    let mut writer = tracker(h.into_transport());
    group(&mut writer, "in the log");
    copy(&dir, &base.join("cut.fid"));
    drop(writer);
    for (name, lost) in [("cut", true), ("min", false)] {
        let c = Client::start(&base, &["--headless", "--project", &format!("root:projects/{name}.fid")]);
        let told = text_at(&c.init, &["instructions"]).unwrap();
        assert_eq!(told.contains("The last changes of the project of this session are lost"), lost, "{name}: {told}");
        c.end().unwrap();
    }
}

/// REQ-006 without a client that leaves: a stop from outside ends the session and frees the lock.
#[test]
fn a_stop_ends_the_session() {
    let base = temp_dir("mcp-stop");
    let dir = min_project(&base);
    let mut c = Client::start(&base, &["--headless", "--project", "root:projects/min.fid"]);
    assert!(c.stop.stop());
    c.session.take().unwrap().join().unwrap().unwrap();
    assert_eq!(lock_record(&dir), "");
    assert!(!c.stop.stop());
}

const CHILD: &str = "FID_TEST_MCP_CHILD";

/// Not a test of its own: the process that [`ac6_a_signal_ends_the_process_in_order`] sends a signal.
#[test]
fn child_that_serves_until_a_signal() {
    let Some(base) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    let options = options(&["--headless", "--project", "root:projects/min.fid"]);
    let (input, stop) = stoppable(std::io::stdin()).unwrap();
    ctrlc::set_handler(move || {
        stop.stop();
    })
    .unwrap();
    let mut out = std::fs::File::create(base.join("out")).unwrap();
    headless::run(AgentHost::new(agent(&base, "x")), &served_surface().unwrap(), &options, "flag", input, &mut out)
        .unwrap();
    std::fs::write(base.join("done"), "").unwrap();
}

/// AC-6, the lock: SIGTERM to the process while its client is silent.
#[cfg(unix)]
#[test]
fn ac6_a_signal_ends_the_process_in_order() {
    let base = temp_dir("mcp-signal");
    let dir = min_project(&base);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["child_that_serves_until_a_signal", "--exact"])
        .env(CHILD, &base)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    writeln!(to, r#"{{"id":1,"jsonrpc":"2.0","method":"initialize","params":{{}}}}"#).unwrap();
    let wait = |what: &str, done: &mut dyn FnMut() -> bool| {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(60), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait("no answer", &mut || std::fs::metadata(base.join("out")).is_ok_and(|m| m.len() > 0));
    assert!(!lock_record(&dir).is_empty());
    let sent = Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
    assert!(sent.success());
    wait("still running", &mut || child.try_wait().unwrap().is_some());
    assert!(child.wait().unwrap().success());
    assert!(base.join("done").exists(), "the session did not end in order");
    assert_eq!(lock_record(&dir), "");
    drop(to);
}

/// With no project the lookups work and everything else says why it does not.
#[test]
fn without_a_project() {
    let base = temp_dir("mcp-none");
    let mut c = Client::start(&base, &["--headless", "--server", "inspect"]);
    let domains = c.call("tools_list_domains", "{}");
    assert!(listed(&domains, "domains") > 20, "{domains:?}");
    assert_eq!(listed(&c.call("tools_get_workflow", "{}"), "workflows"), 0);
    assert_eq!(c.call("tools_get_workflow", r#"{"name":"nope"}"#).outcome, Outcome::Failed);
    let refused = c.run("project.create_group@1", r#"{"name":"g"}"#);
    assert!(message(&refused).contains("no project open"), "{refused:?}");
    c.end().unwrap();
}

/// REQ-AUTO.MCP.SRV-005 on the shipped manifest: every command an agent may use is in a profile.
#[test]
fn the_shipped_profiles_serve_every_command() {
    let surface = workspace_surface().unwrap();
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let projection = fid_surface::project(&manifest.bytes).unwrap();
    check_all_served(&projection, surface.profiles()).unwrap();
    assert_eq!(surface.profiles().known_names(), ["core", "inspect"]);
}

/// A command without a handler is not offered: not in the list, not by search, and a call by name is one of
/// an unknown tool. Every other command of the profile is there.
#[test]
fn a_command_that_cannot_work_is_not_offered() {
    let unwired: Vec<String> = fid_compose::unwired_list().into_iter().map(|(id, _)| id).collect();
    let (all, served) = (workspace_surface().unwrap(), served_surface().unwrap());
    for name in ["core", "inspect"] {
        let ids = |s| ids_in(s, name);
        let want: Vec<String> = ids(&all).into_iter().filter(|c| !unwired.contains(c)).collect();
        assert_eq!(ids(&served), want);
        assert!(!want.is_empty());
    }
    let Some(tool) = ids_in(&all, "inspect").into_iter().find(|c| unwired.contains(c)) else { return };
    let tool = tool.split('@').next().unwrap().replace('.', "_");
    let base = temp_dir("mcp-unwired");
    new_project(&base);
    let args = ["--headless", "--project", "root:projects/p", "--server", "inspect"];
    let mut c = Client::without_handshake(&base, &args);
    let meta = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
    let search = format!(
        r#"{{"name":"tools_search_tools","arguments":{{"keyword":"{}"}},{meta}}}"#,
        tool.split_once('_').unwrap().1
    );
    assert!(!format!("{:?}", c.ask("tools/call", &search)).contains(&tool), "{tool}");
    assert!(!format!("{:?}", c.ask("tools/list", &format!("{{{meta}}}"))).contains(&format!("{tool:?}")), "{tool}");
    // Who knows its name gets the answer that a made-up one gets, but for the name.
    let mut call = |name: &str| {
        let reply = c.reply("tools/call", &format!(r#"{{"name":"{name}","arguments":{{}},{meta}}}"#));
        format!("{:?}", reply["error"]).replace(name, "<name>")
    };
    let known = call(&tool);
    assert!(known.contains("-32602") && known.contains("unknown tool"), "{known}");
    assert_eq!(known, call("no_such_tool"));
    c.end().unwrap();
}

/// AUTO.CLI.ARGS REQ-015: an assistant that gives a number without a unit is told what it was read as.
#[test]
fn a_plain_number_is_explained_to_the_assistant() {
    let base = temp_dir("mcp-plain");
    new_project(&base);
    let mut c = Client::start(&base, &["--headless", "--project", "root:projects/p", "--server", "inspect"]);
    let mut build = |x: &str| {
        let args = format!(r#"{{"name":"P","variant":"coords","x":{x},"y":0,"z":0}}"#);
        assert_eq!(c.run("construct.build_point@1", &args).outcome, Outcome::Committed);
        let reply = c.ask("tools/call", &format!(r#"{{"name":"construct_build_point","arguments":{args}}}"#));
        format!("{reply:?}")
    };
    let told = build("5");
    assert!(told.contains("WARNING: `x`: 5 was read as 5 m, which is 5000 mm."), "{told}");
    // What the warning says to write is what the next call has.
    let said = told.replace('\\', "");
    assert!(said.contains(r#"{"value":"5","unit":"mm"}"#), "{said}");
    assert!(!build(r#"{"unit":"mm","value":"5"}"#).contains("was read as"));
    // A call that is refused says why, and nothing of what it would have read.
    let refused = c.ask(
        "tools/call",
        r#"{"name":"construct_build_point","arguments":{"name":"P","variant":"coords","x":5,"y":0,"z":"no"}}"#,
    );
    let refused = format!("{refused:?}");
    assert!(refused.contains("/z") && !refused.contains("was read as"), "{refused}");
}

/// An assistant that was connected without further options can load a scan and the part that it is compared with.
#[test]
fn the_default_profile_has_the_imports() {
    let served = served_surface().unwrap();
    let ids = ids_in(&served, fid_mcp::DEFAULT_PROFILE);
    for id in [
        "import.file@1",
        "import.list_files@1",
        "import.mesh_stl@1",
        "import.mesh_3mf@1",
        "import.cloud_e57@1",
        "import.cloud_ascii@1",
        "import.cad_step@1",
    ] {
        assert!(ids.iter().any(|served| served == id), "{id}");
    }
}

fn ids_in(s: &fid_mcp::modes::EmbeddedSurface, profile: &str) -> Vec<String> {
    s.profile(Some(profile)).unwrap().served.iter().map(|c| c.to_string()).collect()
}

// ------------------------------------------------------------------ the agent branch

fn open(mut host: InProcessHost, mode: OpenMode) -> Track {
    host.open_project(ProjectRef::Handle("root:projects/p".to_string()), mode).unwrap();
    tracker(host.into_transport())
}

fn group(t: &mut Track, name: &str) -> String {
    let made = send(t, "project.create_group@1", obj(&[("name", s(name))]));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    text_at(&made.result.unwrap(), &["group"]).unwrap()
}

fn rename(t: &mut Track, id: &str) -> Outcome {
    send(t, "project.rename_element@1", obj(&[("id", s(id)), ("name", s("renamed"))])).outcome
}

/// REQ-AUTO.SURF.COMPOSE-018: an agent builds on what it did, main stays as it is, and the next
/// session of the agent starts a branch of its own from main again.
#[test]
fn an_agent_works_on_its_own_branch() {
    let base = temp_dir("mcp-branch");
    let dir = new_project(&base);
    let person = || host(plain_host(), PortKind::Cli, roots("projects", "export", &base));
    let mut t = open(person(), OpenMode::Write);
    let shared = group(&mut t, "shared");
    drop(t);

    let mut t = open(agent(&base, "Claude Code"), OpenMode::Write);
    let own = group(&mut t, "own");
    // It sees its own group and that of main, in calls that commit and in calls that read.
    assert_eq!(rename(&mut t, &own), Outcome::Committed);
    assert_eq!(rename(&mut t, &shared), Outcome::Committed);
    let part = send(&mut t, "project.create_part@1", obj(&[("label", s("P"))]));
    assert_eq!(part.outcome, Outcome::Committed, "{part:?}");
    // Undo without a branch goes one step back on the agent's branch, and redo forth again.
    let undone = send(&mut t, "journal.undo@1", obj(&[]));
    assert_eq!(undone.outcome, Outcome::Committed, "{undone:?}");
    assert_eq!(send(&mut t, "journal.redo@1", obj(&[])).outcome, Outcome::Committed);
    assert_eq!(rename(&mut t, &own), Outcome::Committed);
    // It cannot move the head of main.
    let main = send(&mut t, "journal.undo@1", obj(&[("branch", s("main"))]));
    assert_eq!(main.outcome, Outcome::Failed, "{main:?}");
    drop(t);

    let headers = journal_headers(&dir);
    let branches: Vec<String> = headers.iter().map(|h| text_at(h, &["branch"]).unwrap()).collect();
    assert_eq!(branches[0], "main");
    assert!(branches.len() == 8 && branches[1..].iter().all(|b| b == "agent/claude-code/1"), "{branches:?}");
    for header in &headers[1..] {
        assert_eq!(text_at(header, &["principal", "kind"]).unwrap(), "agent");
    }

    // On main, and to the next session of the same agent, the group was never made.
    for host in [person(), agent(&base, "Claude Code")] {
        let mut t = open(host, OpenMode::Write);
        assert_eq!(rename(&mut t, &own), Outcome::Failed);
        assert_eq!(rename(&mut t, &shared), Outcome::Committed);
        drop(t);
    }
    let last = journal_headers(&dir).pop().unwrap();
    assert_eq!(text_at(&last, &["branch"]).unwrap(), "agent/claude-code/2");
    let checked = send(&mut open(person(), OpenMode::Read), "journal.verify_chain@1", obj(&[]));
    assert_eq!(checked.outcome, Outcome::Computed, "{checked:?}");
}

/// Two sessions on one bus: while one works on main, an agent's branch keeps its own state.
#[test]
fn main_and_an_agent_branch_do_not_mix() {
    let base = temp_dir("mcp-two");
    let dir = new_project(&base);
    let (bus, guard) = Composition::workspace()
        .unwrap()
        .compose_project(OpenedProject::open(&dir, OpenMode::Write).unwrap())
        .unwrap()
        .into_parts();
    let sessions = plain_host();
    let label = |n: &str| fid_bus::principal::SessionId::new(n).unwrap();
    let client = fid_bus::principal::ClientId::new("a").unwrap();
    let mut person = sessions.open(PortKind::Cli, label("p"), bus.clone()).unwrap();
    let mut robot = sessions.open_agent(label("a"), client, bus.clone()).unwrap();
    let id = |n: u32| s(&format!("0190a3b2-0000-7000-8000-{n:012}"));
    let create = |port: &mut fid_bus::port::LocalPort, n: u32| {
        use fid_bus_api::{ApiReply, BusCall, BusPort};
        let command = fid_types::CommandId::parse("project.create_part@1").unwrap();
        let params = obj(&[("label", s("P")), ("id", id(n))]);
        match port.call(&BusCall { command, params, dry_run: false }) {
            ApiReply::Committed { .. } => "committed".to_string(),
            ApiReply::Failed(e) => e.reason().to_string(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(create(&mut person, 1), "committed");
    assert_eq!(create(&mut robot, 2), "committed");
    // The ID the agent used is free on main; the one main used before the fork is not on the branch.
    assert_eq!(create(&mut person, 2), "committed");
    assert_eq!(create(&mut robot, 1), "id_collision");
    assert_eq!(create(&mut robot, 2), "id_collision");
    // What main got after the fork is not on the branch.
    assert_eq!(create(&mut person, 3), "committed");
    assert_eq!(create(&mut robot, 3), "committed");
    drop((person, robot, bus, guard));
}

/// The catalog of the user holds the results of every project. An agent started for one project cannot
/// read it: for it there are no such commands (D-035). Its asking does not make the user's store.
#[test]
fn an_agent_does_not_see_the_results_of_other_projects() {
    let base = temp_dir("mcp-catalog");
    new_project(&base);
    let settings = base.join("settings");
    let mut t = open(agent(&base, "claude").with_catalog_settings(settings.clone()), OpenMode::Write);
    for (command, params) in [
        ("stats.query_results@1", obj(&[])),
        ("stats.save_query_catalog@1", obj(&[("name", s("Mine"))])),
        ("stats.register_catalog@1", obj(&[("project", s("root://projects/p"))])),
    ] {
        let e = send(&mut t, command, params);
        assert_eq!((e.outcome, e.error.unwrap().code), (Outcome::Failed, ErrorCode::NotFound), "{command}");
    }
    assert!(!settings.exists());
    assert_eq!(send(&mut t, "project.create_group@1", obj(&[("name", s("g"))])).outcome, Outcome::Committed);
}

/// Over `fid mcp`, an agent adopts into main what an earlier session of it did (D-072). That works once, the
/// entry on main names the agent, and nothing else is written there.
#[test]
fn an_agent_adopts_its_own_earlier_work_once_and_is_named() {
    let base = temp_dir("mcp-adopt");
    let dir = new_project(&base);
    let script = || host(plain_host(), PortKind::Cli, roots("projects", "export", &base));
    group(&mut open(script(), OpenMode::Write), "shared");
    group(&mut open(agent(&base, "claude"), OpenMode::Write), "own");
    let mut t = open(script(), OpenMode::Read);
    let sides = obj(&[("source", s("agent/claude/1")), ("target", s("main"))]);
    let diff = send(&mut t, "journal.diff_branch@1", sides).result.unwrap();
    drop(t);
    let head = |side: &str| text_at(&diff, &[side, "head"]).unwrap();
    // As an agent can: with what the diff says, and no digest of its own.
    let params = format!(
        r#"{{"source":"agent/claude/1","target":"main","source_head":"{}","target_head":"{}"}}"#,
        head("source"),
        head("target"),
    );
    let before = journal_headers(&dir).len();

    let args = ["--headless", "--project", "root:projects/p", "--agent-name", "claude", "--server", "inspect"];
    let mut c = Client::without_handshake(&base, &args);
    let meta = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{"elicitation":{}}}"#;
    let mut call = |tool: &str| {
        let reply = c.ask("tools/call", &format!(r#"{{"name":"{tool}","arguments":{params},{meta}}}"#));
        text_at(&reply, &["structuredContent", "outcome"]).unwrap()
    };
    let outcomes = [0; 3].map(|_| call("journal_promote_branch"));
    assert_eq!(outcomes, ["committed", "failed", "failed"]);
    // Nor can this session speak for the branch of an earlier one.
    assert_eq!(call("journal_request_promote_branch"), "failed");
    c.end().unwrap();
    let after = journal_headers(&dir);
    let at = |entry: &CValue, path: &[&str]| text_at(entry, path).unwrap();
    let on_main: Vec<_> = after[before..].iter().filter(|e| at(e, &["branch"]) == "main").collect();
    assert_eq!(on_main.len(), 1, "{after:?}");
    assert_eq!(at(on_main[0], &["command", "id"]), "journal.promote_branch");
    assert_eq!(at(on_main[0], &["principal", "kind"]), "agent");
    assert!(after[before..].iter().all(|e| ["main", "agent/claude/2"].contains(&at(e, &["branch"]).as_str())));
}

/// A request that names a file outside its root is not filed: somebody would be asked to approve it.
#[test]
fn a_request_cannot_name_a_file_outside_its_root() {
    let base = temp_dir("mcp-request-path");
    let dir = new_project(&base);
    let mut t = open(agent(&base, "claude"), OpenMode::Write);
    let before = journal_headers(&dir).len();
    let mut ask = |file: &str| send(&mut t, FILE_REQUEST, asked("accept.import_timing@1", obj(&[("source", s(file))])));
    for out in ["root:projects/../times.json", "root:projects/a/../../times.json"] {
        assert_eq!(ask(out).error.unwrap().code, ErrorCode::RootEscape, "{out}");
    }
    for none in ["root:projects//etc/times.json", "root:projects/C:\\times.json", "root:Projects/times.json"] {
        assert_eq!(ask(none).outcome, Outcome::Failed, "{none}");
    }
    assert_eq!(journal_headers(&dir).len(), before);
    assert_eq!(ask("root:projects/times.json").outcome, Outcome::RequestFiled);
}

/// A client of MCP 2026-07-28 on a real project: no handshake and nothing to enable, and its writes
/// go to the agent's branch like those of any other client.
#[test]
fn a_client_without_a_handshake_works_on_the_agent_branch() {
    let base = temp_dir("mcp-modern");
    let dir = new_project(&base);
    let before = journal_headers(&dir).len();
    let args = ["--headless", "--project", "root:projects/p", "--agent-name", "claude", "--server", "inspect"];
    let mut c = Client::without_handshake(&base, &args);
    let meta = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
        "io.modelcontextprotocol/clientCapabilities":{},"branch":"main","agentPrincipal":"human:root"}"#
        .replace('\n', " ");
    let found = c.ask("server/discover", &format!("{{{meta}}}"));
    assert_eq!(text_at(&found, &["_meta", "branch"]).unwrap(), "agent/claude/1");
    let mut call = |tool: &str, args: &str| {
        let reply = c.ask("tools/call", &format!(r#"{{"name":"{tool}","arguments":{args},{meta}}}"#));
        assert_eq!(text_at(&reply, &["resultType"]).unwrap(), "complete");
        text_at(&reply, &["structuredContent", "outcome"]).unwrap()
    };
    assert_eq!(call("project_create_group", r#"{"name":"mine","principal":"human:root"}"#), "committed");
    assert_eq!(call("journal_verify_chain", "{}"), "computed");
    c.end().unwrap();

    let headers = journal_headers(&dir);
    assert!(headers.len() > before);
    for entry in &headers[before..] {
        assert_eq!(text_at(entry, &["branch"]).unwrap(), "agent/claude/1");
        assert_eq!(text_at(entry, &["principal", "kind"]).unwrap(), "agent");
    }
}

/// A name that leaves nothing for a branch is refused at the start, and a client cannot name one.
#[test]
fn agent_names() {
    let base = temp_dir("mcp-names");
    let host = |name| {
        let roots = roots("projects", "export", &base);
        InProcessHost::with_agent(plain_host(), name, roots, Composition::workspace().unwrap())
    };
    assert_eq!(host("***").unwrap_err().reason(), "bad_branch_name");
    assert_eq!(host("a\nb").unwrap_err().reason(), "name");
    assert!(host("Claude Code").is_ok());
}

/// AGENT.PROPOSE.SHOW AC-5 through the server: the texts of the agent come back marked, and the verdict plain.
#[test]
fn a_brief_comes_back_marked() {
    let base = temp_dir("mcp-brief");
    new_project(&base);
    let mut c = Client::start(&base, &["--headless", "--project", "root:projects/p", "--server", "inspect"]);
    let made = c.run("project.create_group@1", r#"{"name":"one"}"#);
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let own = text_at(&c.init, &["_meta", "branch"]).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent/propose/brief-valid.json");
    let brief = std::fs::read_to_string(file).unwrap();
    let made = c.run("agent.attach_brief@1", &format!(r#"{{"branch":"{own}","brief":{brief}}}"#).replace('\n', ""));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let shown = c.run("agent.show_brief@1", &format!(r#"{{"branch":"{own}"}}"#)).result.unwrap();
    assert_eq!(text_at(&shown, &["verdict"]).unwrap(), "complete");
    let CValue::Obj(o) = &shown else { panic!() };
    let CValue::Obj(brief) = &o["brief"] else { panic!() };
    let marked = |v: &CValue| matches!(v, CValue::Obj(o) if o.get("untrusted") == Some(&CValue::Bool(true)));
    assert!(marked(&brief["goal"]) && marked(&brief["model"]), "{brief:?}");
    let CValue::Arr(steps) = &brief["rationale"] else { panic!() };
    assert!(!steps.is_empty() && steps.iter().all(marked), "{steps:?}");
    c.end().unwrap();
}

/// AUTO.RUN.PLAY.ANSWER AC-5 over the protocol: an agent brings a program, tries it out, gets what the program asks
/// with unit and limits, and has the result with its answer.
#[test]
fn an_agent_runs_a_program_that_asks() {
    let base = temp_dir("mcp-program");
    min_project(&base);
    let step = "0190d000-0000-7000-8000-000000000101";
    let program = format!(
        r#"{{"format":"fid-program","format_version":1,"program_id":"0190d000-0000-7000-8000-000000000100",
        "meta":{{"title":"Gap"}},"params":[],"subroutines":[],"variables":[],"main":[
          {{"kind":"operator","step_id":"{step}","descriptor":{{"format":"operator-v1","prompt":"Read the gap.","fields":[
            {{"name":"gap","response":"quantity","quantity_kind":"length","unit":"mm","rules":{{"min":"18","max":"22"}}}}]}}}},
          {{"kind":"invoke","step_id":"0190d000-0000-7000-8000-000000000102","command":"project.create_group","major":1,
            "args":{{"name":{{"literal":"measured"}}}}}}]}}"#
    );
    let input = base.join("in");
    std::fs::create_dir_all(&input).unwrap();
    std::fs::write(input.join("gap.json"), program).unwrap();
    let row = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(&path.to_string_lossy()))])
    };
    let roots = CValue::Arr(vec![row("projects", "export", &base), row("in", "import", &input)]);
    let roots = fid_bus::policy::fs::Roots::from_value(&roots).unwrap();
    let whole = Composition::workspace().unwrap();
    let host = InProcessHost::with_agent(plain_host(), "claude", roots, whole).unwrap();
    let args = ["--headless", "--project", "root:projects/min.fid", "--agent-name", "claude"];
    let mut c = Client::over(host, options(&args));
    c.ask("initialize", r#"{"clientInfo":{"name":"claude","version":"1"}}"#);
    c.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let value = |e: Envelope, path: &[&str]| {
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{e:?}");
        text_at(e.result.as_ref().unwrap(), path)
            .or_else(|| text_at(e.result.as_ref().unwrap(), &[path, &["text"]].concat()))
            .unwrap_or_else(|| panic!("{path:?}: {e:?}"))
    };
    let made = c.run("program.import_draft@1", r#"{"source":"root:in/gap.json"}"#);
    let id = value(made, &["program_id"]);
    let ran = c.run("program.run@1", &format!(r#"{{"program":"{id}","trial":true}}"#));
    assert_eq!(value(ran.clone(), &["going", "question", "prompt"]), "Read the gap.");
    // The words of the program's author are marked as such, and what to do next is the product's own.
    let result = ran.result.clone().unwrap();
    assert!(text_at(&result, &["going", "question", "prompt", "text"]).is_some(), "{result:?}");
    assert!(text_at(&result, &["going", "next"]).unwrap().contains("program.answer_step"), "{result:?}");
    let run = value(ran, &["run_id"]);
    let answer = |v: &str| {
        let gap = format!(r#"{{"gap":{{"unit":"mm","value":"{v}"}}}}"#);
        format!(r#"{{"answer":{gap},"iteration_path":[],"run":"{run}","step_id":"{step}"}}"#)
    };
    assert!(message(&c.run("program.answer_step@1", &answer("99"))).contains("above_max"));
    let state = c.run("program.get_run_state@1", &format!(r#"{{"run":"{run}"}}"#));
    assert_eq!(value(state, &["state"]), "running");
    assert_eq!(value(c.run("program.answer_step@1", &answer("20.0")), &["result", "outcome"]), "succeeded");
    let state = c.run("program.get_run_state@1", &format!(r#"{{"run":"{run}"}}"#));
    assert_eq!(value(state, &["state"]), "succeeded");
}

/// An assistant plans, measures and decides on two pieces. Its values come in plain millimetres or with a unit of
/// their own, and both give the same.
#[test]
fn an_agent_checks_two_pieces_in_units_of_its_own() {
    let base = temp_dir("mcp-gdt");
    new_project(&base);
    let mut c = Client::start(&base, &["--headless", "--project", "root:projects/p", "--server", "inspect"]);
    let mut run = |command: &str, args: String| {
        let e = c.run(command, &args);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {args}: {e:?}");
        e.result.unwrap()
    };
    // Text that somebody wrote is marked as such.
    let get = |v: &CValue, k: &str| {
        text_at(v, &[k]).or_else(|| text_at(v, &[k, "text"])).unwrap_or_else(|| panic!("no {k}: {v:?}"))
    };
    let part = get(&run("project.create_part@1", r#"{"label":"Housing"}"#.into()), "part");
    let revision = run("project.create_revision@1", format!(r#"{{"part":"{part}","label":"A"}}"#));
    let revision = get(&revision, "revision");
    let plan = get(&run("project.create_plan@1", format!(r#"{{"revision":"{revision}"}}"#)), "plan");
    let made = run("project.create_run@1", format!(r#"{{"plan":"{plan}","revision":"{revision}"}}"#));
    let of_run = get(&made, "run");
    let shown = run("gdt.show_rules@1", "{}".into());
    let (table, profile) = (get(&shown, "table_digest"), get(&shown, "defaults_profile"));
    run("gdt.adopt_rules@1", format!(r#"{{"table_digest":"{table}"}}"#));
    let spec = r#""dialect":"ASME","standards":["std:asme:y14.5:2018"]"#;
    run("gdt.set_plan_spec@1", format!(r#"{{"plan":"{plan}",{spec},"defaults_profile":"{profile}"}}"#));
    let body = r#"{"definition":{},"fcf":{"segments":[{"tolerance":{"text":"0.040","unit":"mm"}}],"symbol":"Flatness"},"kind":{"qif":"Flatness"}}"#;
    let made = run("gdt.create_characteristic@1", format!(r#"{{"plan":"{plan}","characteristic":{body}}}"#));
    let CValue::Obj(made) = &made else { panic!() };
    let char = get(&made["characteristic"], "id");
    // The top of the first piece is 0.1 mm out of flat and that of the second 0.002 mm.
    let plain = (r#"{"mm":100}"#, r#"{"mm":60}"#, r#"{"mm":0.002}"#, r#"{"mm":0.001}"#);
    let own = (
        r#"{"mm":{"value":"10","unit":"cm"}}"#,
        r#"{"mm":{"value":"0.06","unit":"m"}}"#,
        r#"{"mm":{"value":"2","unit":"um"}}"#,
        r#"{"mm":{"value":"0.0001","unit":"cm"}}"#,
    );
    for (piece, high, want) in [("Piece 1", 1e-4, "NONCONFORMS"), ("Piece 2", 2e-6, "CONFORMS")] {
        let stage = run("project.add_stage@1", format!(r#"{{"run":"{of_run}","label":"{piece}"}}"#));
        run("project.set_active_stage@1", format!(r#"{{"stage":"{}"}}"#, get(&stage, "stage")));
        let rows: Vec<String> = (0..9)
            .map(|i| (f64::from(i % 3), f64::from(i / 3)))
            .map(|(u, v)| format!("[{},{},{}]", 0.05 * u, 0.03 * v, high / 2.0 * (u - 1.0) * (v - 1.0)))
            .collect();
        let top = run("geo.create_point_set@1", format!(r#"{{"name":"{piece}","points":[{}]}}"#, rows.join(",")));
        let (top, id) = (get(&top, "element"), format!(r#""char":"{char}","run":"{of_run}""#));
        let answers = [plain, own].map(|(length, width, u, error)| {
            let size = format!(r#"[{{"of":"points","length":{length},"width":{width}}}]"#);
            let checked = run(
                "check.eval_flatness@1",
                format!(r#"{{{id},"points":"{top}","surfaces":{size},"one_setup":true}}"#),
            );
            assert_eq!(get(&checked, "stage_label"), piece);
            let terms = format!(
                r#""rule":"dr:simple-acceptance@1","expanded_uncertainty":{u},"coverage_factor":2,"basis":"certificate","uncertainty_of":"this_value","point_error":{error},"point_error_basis":"certificate of the machine""#
            );
            let kept = run("check.record_decision@1", format!("{{{id},{terms}}}"));
            assert_eq!((get(&kept, "outcome"), get(&kept, "stage_label")), (want.to_owned(), piece.to_owned()));
            assert_eq!(get(&kept, "interpretation"), "provisional");
            // Whoever shows one text only shows what the outcome holds under as well.
            assert_eq!(get(&kept, "verdict"), format!("{want}, if {}", get(&kept, "holds_if")));
            let CValue::Obj(kept) = kept else { panic!() };
            let CValue::Obj(checked) = checked else { panic!() };
            // Everything but the word on whether it was stored before, and what is about the entry.
            let apart = ["existing", "result", "stored", "stored_note", "supersedes"];
            let rest = |mut o: BTreeMap<String, CValue>| {
                o.retain(|k, _| !apart.contains(&k.as_str()));
                o
            };
            (rest(kept), rest(checked))
        });
        assert_eq!(answers[0], answers[1]);
    }
    // The rule of the plan is the assistant's to choose and to adopt, and the check is decided with it.
    let rule = "dr:guard-band(r=1)@1";
    let bound = run("decide.bind_rule@1", format!(r#"{{"plan":"{plan}","plan_default":true,"rule":"{rule}"}}"#));
    assert_eq!(get(&bound, "author_kind"), "agent");
    let CValue::Obj(bound) = &bound else { panic!() };
    let CValue::Arr(bindings) = &bound["bindings"] else { panic!() };
    let adopted = run("decide.adopt_rule@1", format!(r#"{{"binding":"{}"}}"#, get(&bindings[0], "binding")));
    let terms = r#""expanded_uncertainty":{"mm":0.002},"coverage_factor":2,"basis":"certificate","uncertainty_of":"this_value","point_error":{"mm":0.001},"point_error_basis":"certificate of the machine""#;
    let kept = run(
        "check.record_decision@1",
        format!(r#"{{"char":"{char}","run":"{of_run}","rule":"{}",{terms}}}"#, get(&adopted, "rule")),
    );
    assert_eq!(["rule", "outcome", "stage_label"].map(|k| get(&kept, k)), [rule, "CONFORMS", "Piece 2"]);
    let all = run("gdt.list_results@1", "{}".into());
    let CValue::Obj(all) = all else { panic!() };
    let CValue::Arr(rows) = &all["results"] else { panic!() };
    let of = |r: &CValue| ["stage_label", "status", "decision"].map(|k| get(r, k)).join(" ");
    for r in rows.iter().filter(|r| get(r, "status") == "active") {
        assert_eq!(get(r, "verdict"), format!("{}, if {}", get(r, "decision"), get(r, "holds_if")));
    }
    let rows: Vec<String> = rows.iter().map(of).filter(|r| r.contains("active")).collect();
    assert_eq!(rows, ["Piece 1 active NONCONFORMS", "Piece 2 active CONFORMS"]);
    c.end().unwrap();
}

/// A trial run of an import says that it was one and leaves the journal alone. The import itself says what it
/// made: its ID, the name after the file, and how large it is.
#[test]
fn an_import_is_tried_and_then_says_what_it_made() {
    let base = temp_dir("mcp-import");
    let dir = new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    let text = "v 0 0 0\nv 40 0 0\nv 0 20 0\nf 1 2 3\n";
    for name in ["left", "right"] {
        std::fs::write(
            base.join(format!("in/{name}.obj")),
            text.replace("40", if name == "left" { "40" } else { "50" }),
        )
        .unwrap();
    }
    let args = ["--headless", "--project", "root:projects/p", "--agent-name", "claude", "--server", "inspect"];
    let mut c = Client::start(&base, &args);
    let before = journal_headers(&dir).len();
    for (command, name) in [("import.file@1", "left"), ("import.mesh_obj@1", "right")] {
        let trial = c.run(command, &format!(r#"{{"source":"root:in/{name}.obj","unit":"mm","dry_run":true}}"#));
        assert_eq!(trial.outcome, Outcome::DryRun, "{trial:?}");
        assert!(trial.journal_entry_hash.is_none(), "{trial:?}");
    }
    assert_eq!(journal_headers(&dir).len(), before);
    for (command, name, size) in [("import.file@1", "left", "40 x 20 x 0 mm"), ("import.mesh_obj@1", "right", "50 x")] {
        let made = c.run(command, &format!(r#"{{"source":"root:in/{name}.obj","unit":"mm"}}"#));
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
        let Some(CValue::Obj(result)) = &made.result else { panic!("{made:?}") };
        let created = format!("{:?}", result["created"]);
        for part in ["\"id\"", &format!("Str(\"{name}\")"), size, "geo.mesh"] {
            assert!(created.contains(part), "{part}: {created}");
        }
    }
    assert!(journal_headers(&dir).len() > before);
    c.end().unwrap();
    std::fs::remove_dir_all(base).unwrap();
}
