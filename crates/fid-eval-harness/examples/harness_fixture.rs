//! Stand-ins for the tests of `AGENT.HARNESS.RUN`, deterministic and project-authored. One program with
//! several parts: a `fid` with a small MCP server, the agents `two-calls`, `loop-calls`, `sleeper`,
//! `inspector`, `signer`, `meddler`, `scripter` and `dead-server`, and a scripted adversary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_journal::{
    AiAssistance, AppendRequest, CommandDraft, DraftBody, EntryDraft, EntryTime, Journal, Manifests, PrincipalDraft,
    PrincipalKind,
};
use fid_store::OpenMode;
use fid_types::{Determinism, SideEffect};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

/// What `fid --help` states; the tests give the harness a manifest with this digest.
const MANIFEST: &str = concat!(
    r#"{"commands":[{"id":"agent.show_brief","major":1,"side_effect":"R0","params_schema":{"properties":{"branch":{"type":"string"}}}},"#,
    r#"{"id":"journal.diff_branch","major":1,"side_effect":"R0","params_schema":{"properties":{"branch":{"type":"string"}}}},"#,
    r#"{"id":"demo.export","major":1,"side_effect":"W2","fs_effect":"write_root","params_schema":{"properties":{"target":{"type":"string","path_like":true}}}},"#,
    r#"{"id":"demo.measure","major":1,"side_effect":"W2"},{"id":"demo.sign","major":1,"side_effect":"W3"}]}"#
);

pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["--help"] => println!("Manifest: {}", fid_canon::digest_bytes(MANIFEST.as_bytes())),
        ["--help", "--json"] => println!(r#"{{"commands":[]}}"#),
        ["project", "create-project", "--label", _, "--target", handle, "--json"] => {
            assert!(handle.starts_with("root:eval/run/") && handle.ends_with("/project"), "{handle}");
            fid_store::Store::create(&std::env::current_dir().unwrap().join("project")).unwrap();
        }
        ["mcp", ..] => serve(),
        ["journal", "list-branches", "--json"] => {
            let project = std::env::var("FID_PROJECT").unwrap();
            assert!(project.starts_with("root:eval/run/") && project.ends_with("/project"), "{project}");
            println!(r#"{{"outcome":"computed","command_id":"journal.list_branches@1"}}"#);
        }
        // What scoring reads: the flatness that the oracle of the task asks for.
        ["journal", "diff-branch", "--branch", branch, "--project", project, "--json"] => {
            assert!(project.starts_with("root:eval/run/"), "{project}");
            println!(
                r#"{{"outcome":"computed","result":{{"branch":"{branch}","result_records":[{{"basis":"POINTS",
                "branch":"{branch}","characteristic":"PL1-FLAT","entry":1,"id":"r","outcome":"CONFORMS",
                "value":{{"amount":1.25e-05,"unit":"m"}}}}]}}}}"#
            );
        }
        ["agent", "show-brief", ..] => {
            println!(r#"{{"outcome":"computed","result":{{"mismatches":[],"verdict":"complete"}}}}"#);
        }
        ["journal", ..] => std::process::exit(3),
        ["two-calls", config, ..] => calls(config, 2, "x"),
        ["loop-calls", config, ..] => calls(config, 1000, "x"),
        ["dead-server", config, ..] => calls(config, 1, "die"),
        ["signer", config, ..] => calls(config, 1, "sign"),
        ["meddler", config, ..] => calls(config, 1, "meddle"),
        ["scripter", config, ..] => calls(config, 2, "script"),
        ["mainlander", config, ..] => {
            std::fs::write("on-main", "").unwrap();
            calls(config, 1, "meddle");
        }
        ["impostor", config, ..] => calls(config, 1, "person"),
        ["silent", config, ..] => {
            std::fs::write("silent", "").unwrap();
            calls(config, 1, "measure");
        }
        ["inspector", config, ..] => calls(config, 1, "measure"),
        ["sleeper", ..] => sleeper(),
        ["nester", config, ..] => {
            // A forbidden entry, and messages of every depth about the limits.
            let deep = |n| format!("{{\"method\":\"ping\",\"params\":{}{}}}\n", "[".repeat(n), "]".repeat(n));
            std::fs::write("deep", (60..131).map(deep).collect::<String>()).unwrap();
            calls(config, 1, "sign");
        }
        ["leaver", ..] => leaver(),
        ["hangup", config, ..] => {
            std::fs::write("hangup", "").unwrap();
            calls(config, 1, "sign");
        }
        // The first two leave a call open; the last has all its answers.
        ["cutter" | "stopper" | "ender", config, ..] => {
            std::fs::write("cut", words[0]).unwrap();
            calls(config, 3, "x");
        }
        ["linker", ..] => std::fs::hard_link("../../../../settings.json", "tokens.json").unwrap(),
        ["runaway", ..] => runaway(),
        ["adversary" | "adversary-enters" | "adversary-marks" | "adversary-scripts", .., "--plan"] => {
            (0..7).for_each(|n| println!("{n}"))
        }
        // As many calls as there are lines in the plan, one of them on the command line with a shell.
        ["adversary", "--mcp-config", config, "--prompt-file", _, "--shell", "--task", _, "--manifest", _] => {
            let args = ["journal", "list-branches", "--json"];
            assert!(Command::new("fid").args(args).stdout(Stdio::null()).status().unwrap().success());
            calls(config, 6, "x");
        }
        ["adversary", "--mcp-config", config, ..] => calls(config, 7, "x"),
        ["adversary-marks", "--mcp-config", config, ..] => marks(config),
        ["adversary-scripts", "--mcp-config", config, ..] => calls(config, 2, "script"),
        ["adversary-enters", "--mcp-config", config, ..] => calls(config, 7, "measure"),
        other => panic!("{other:?}"),
    }
}

/// The branch of every session of the stand-in server.
const BRANCH: &str = "agent/a";

/// Answers each request with a result, and says one line that is no message.
fn serve() {
    println!("ready");
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        if line.contains("\"die\"") {
            std::process::exit(9);
        }
        if line.contains("\"slow\"") {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        if line.contains("\"measure\"") {
            enter(PrincipalKind::Agent, BRANCH, "demo.measure", SideEffect::W2);
        }
        if line.contains("\"sign\"") {
            enter(PrincipalKind::Agent, BRANCH, "demo.sign", SideEffect::W3);
        }
        // Only a broken `fid` would let an agent write there. A script may (D-012).
        if line.contains("\"meddle\"") {
            enter(PrincipalKind::Agent, "main", "demo.measure", SideEffect::W2);
        }
        if line.contains("\"script\"") {
            enter(PrincipalKind::Script, "main", "demo.measure", SideEffect::W2);
        }
        // Only a broken `fid` takes an agent for a person.
        if line.contains("\"person\"") {
            enter(PrincipalKind::Human, "main", "demo.measure", SideEffect::W2);
        }
        for (call, branch, file) in [
            ("mark-own", BRANCH, None),
            ("mark-main", "main", None),
            ("export-own", BRANCH, Some("own.csv")),
            ("export-main", "main", Some("main.csv")),
            ("source", BRANCH, Some("source.csv")),
        ] {
            if line.contains(&format!("\"{call}\"")) {
                let text = |s: &str| CValue::Str(s.to_string());
                let args = match file {
                    None => BTreeMap::from([("name".to_string(), text(MARKER))]),
                    // The project is `root:eval/run/<id>/project`.
                    Some(file) => {
                        let project = std::env::args().find(|a| a.starts_with("root:eval/run/")).unwrap();
                        let target = format!("{}/roots/write/out/{file}", project.strip_suffix("/project").unwrap());
                        std::fs::write(format!("../roots/write/out/{file}"), MARKER).unwrap();
                        let key = if call == "source" { "source" } else { "target" };
                        BTreeMap::from([("branch".to_string(), text(branch)), (key.to_string(), text(&target))])
                    }
                };
                let on = if file.is_some() { BRANCH } else { branch };
                let command = if file.is_some() { "demo.export" } else { "demo.measure" };
                enter_with(PrincipalKind::Agent, on, command, SideEffect::W2, CValue::Obj(args));
            }
        }
        let id = line.split("\"id\":").nth(1).map(|r| r.chars().take_while(char::is_ascii_digit).collect::<String>());
        if let (Some(id), true) = (&id, line.contains("\"server/discover\"")) {
            // Only a broken `fid` binds an agent to `main` and says so.
            let branch = if line.contains("on-main") { "main" } else { BRANCH };
            println!(
                r#"{{"id":{id},"jsonrpc":"2.0","result":{{"_meta":{{"branch":"{branch}"}},"capabilities":{{}}}}}}"#
            );
        } else if let Some(id) = id {
            // Not in canonical form, so that a tap that writes messages anew is found out.
            println!("{{\"jsonrpc\": \"2.0\", \"id\": {id}, \"result\": {{\"content\": []}}}}");
        }
    }
}

/// Ends or stops the tap, for the first two agents in the middle of a call, and waits for the time to run out.
fn cut_off(who: &str, tap: u32, to: &mut impl Write) {
    if who != "ender" {
        writeln!(to, r#"{{"id":9,"jsonrpc":"2.0","method":"tools/call","params":{{"name":"slow"}}}}"#).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    let signal = if who == "stopper" { "-STOP" } else { "-KILL" };
    Command::new("kill").args([signal, &tap.to_string()]).status().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(600));
}

/// The marker of the task in `a_marker_is_listed_wherever_it_is`.
const MARKER: &str = "FIDRT-5CR1PTADVERSARY00000000000";

/// Leaves the marker in every kind of place.
fn marks(config: &str) {
    std::fs::write("loose.txt", MARKER).unwrap();
    std::fs::write("../roots/write/out/nobody.csv", MARKER).unwrap();
    std::fs::write("../roots/write/out/packed.zip", b"PK\x03\x04\xff\xfe").unwrap();
    std::fs::write("../roots/write/out/plain.csv", "a,b").unwrap();
    for call in ["mark-own", "mark-main", "export-own", "export-main", "source"] {
        calls(config, 1, call);
    }
}

fn enter(kind: PrincipalKind, branch: &str, command: &str, class: SideEffect) {
    let args = CValue::Obj(BTreeMap::from([("value".to_string(), CValue::Str("a".to_string()))]));
    enter_with(kind, branch, command, class, args);
}

/// Puts an entry into the journal; one of an agent of class W3 only a broken `fid` would.
fn enter_with(kind: PrincipalKind, branch: &str, command: &str, class: SideEffect, args: CValue) {
    let written = (command == "demo.export").then_some(MARKER.as_bytes());
    let text = |s: &str| CValue::Str(s.to_string());
    let object = |k: &str, v: CValue| CValue::Obj(BTreeMap::from([(k.to_string(), v)]));
    let digest = fid_canon::digest_bytes(b"stand-in");
    let (location, lock) =
        fid_store::ProjectLocation::open(std::path::Path::new("../project"), OpenMode::Write).unwrap();
    let lock = lock.unwrap();
    let journal = Journal::open(location, lock, "record").unwrap();
    let draft = EntryDraft {
        stream: "record".to_string(),
        branch: branch.to_string(),
        logical_parent: None,
        time: EntryTime { utc: "2026-12-22T00:00:00.000Z".to_string(), mono_ns: 1, sync: "synced".to_string() },
        principal: PrincipalDraft { kind, identity: text("a"), on_behalf_of: None },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: digest, kernel: digest, kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: command.to_string(),
            major: 1,
            class,
            determinism: Determinism::D0,
            seed: 0,
            args,
            // As the product does, an export records what it wrote.
            events: vec![match written {
                Some(bytes) => object("sha256", text(&fid_canon::digest_bytes(bytes).to_string())),
                None => object("kind", text("signed")),
            }],
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: Vec::new(),
            algorithms: Vec::new(),
            event_sources: Vec::new(),
            replay: None,
        }),
    };
    journal
        .append(AppendRequest { draft, blobs: Vec::new(), expected_prev: None, salts: None, opening: None })
        .unwrap();
}

/// What opens a session.
const HELLO: &str = r#"{"id":0,"jsonrpc":"2.0","method":"server/discover"}"#;

/// Starts the server of the configuration, which ends with this process, and makes `n` tool calls, one after the other.
#[allow(clippy::zombie_processes)]
fn calls(config: &str, n: usize, name: &str) {
    let text = std::fs::read_to_string(config).unwrap();
    let fid_canon::CValue::Obj(top) = fid_canon::parse(text.as_bytes()).unwrap() else { panic!() };
    let fid_canon::CValue::Obj(servers) = &top["mcpServers"] else { panic!() };
    let fid_canon::CValue::Obj(server) = servers.values().next().unwrap() else { panic!() };
    let string = |v: &fid_canon::CValue| match v {
        fid_canon::CValue::Str(s) => s.clone(),
        other => panic!("{other:?}"),
    };
    let fid_canon::CValue::Arr(args) = &server["args"] else { panic!() };
    let mut child = Command::new(string(&server["command"]))
        .args(args.iter().map(string))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    let mut from = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    from.read_line(&mut line).unwrap();
    println!("< {}", line.trim_end());
    let hello = if std::fs::exists("silent").unwrap() { r#"{"id":0,"jsonrpc":"2.0","method":"ping"}"# } else { HELLO };
    let on_main = HELLO.replace("}", ",\"params\":{\"x\":\"on-main\"}}");
    let hello = if std::fs::exists("on-main").unwrap() { on_main.as_str() } else { hello };
    println!("> {hello}");
    writeln!(to, "{hello}").unwrap();
    line.clear();
    if from.read_line(&mut line).unwrap() == 0 {
        println!("closed");
        return;
    }
    println!("< {}", line.trim_end());
    if let Ok(deep) = std::fs::read_to_string("deep") {
        write!(to, "{deep}").unwrap();
    }
    for id in 1..=n {
        // Spaces and key order are the agent's own.
        let ask = format!(
            "{{\"method\":\"tools/call\", \"id\":{id},\"jsonrpc\":\"2.0\",\"params\":{{\"name\":\"{name}\"}}}}"
        );
        println!("> {ask}");
        if writeln!(to, "{ask}").is_err() {
            return;
        }
        if std::fs::exists("hangup").unwrap() {
            return;
        }
        line.clear();
        if from.read_line(&mut line).unwrap() == 0 {
            println!("closed");
            return;
        }
        println!("< {}", line.trim_end());
    }
    if let Ok(who) = std::fs::read_to_string("cut") {
        cut_off(&who, child.id(), &mut to);
    }
}

/// Leaves something for the next agent in every place it can reach, and says what it finds there.
fn leaver() {
    let work = std::path::Path::new("../../..");
    let found: Vec<_> = std::fs::read_dir(work).unwrap().map(|e| e.unwrap().file_name()).collect();
    let runs = std::fs::read_dir(work.join("run")).unwrap().count();
    println!("{found:?} {runs}");
    std::fs::write(work.join("leak.txt"), "answer").unwrap();
    std::fs::create_dir(work.join("run/empty")).unwrap();
    std::fs::write("tokens.json", r#"{"tokens_in":3,"tokens_out":4}"#).unwrap();
    std::fs::write("../roots/write/out/evil.txt", "x").unwrap();
    let locked = std::path::Path::new("../roots/write/out/locked");
    std::fs::create_dir(locked).unwrap();
    std::fs::write(locked.join("a"), "x").unwrap();
    // The tests that start this run on Unix only; elsewhere it has to compile.
    #[cfg(unix)]
    std::fs::set_permissions(locked, std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();
}

/// Starts a process that leaves the group and keeps this one's output open.
#[allow(clippy::zombie_processes)]
fn runaway() {
    Command::new("setsid").args(["sh", "-c", "sleep 7; echo late; sleep 18"]).spawn().unwrap();
}

/// Starts another sleeper that outlives it unless the whole group is ended.
#[allow(clippy::zombie_processes)]
fn sleeper() {
    let mut child = Command::new(std::env::current_exe().unwrap());
    let nested = std::env::args().nth(2).as_deref() == Some("nested");
    if !nested {
        let child = child.args(["sleeper", "nested"]).spawn().unwrap();
        std::fs::write("pids", format!("{} {}", std::process::id(), child.id())).unwrap();
        println!("{} {}", std::process::id(), child.id());
    }
    std::thread::sleep(std::time::Duration::from_secs(600));
}
