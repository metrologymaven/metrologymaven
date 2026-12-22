//! AUTO.MCP.MODES.BRIDGE and .SELECT with the real program and an app over a real project.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_compose::app::{control_handler, AppSessions};
use fid_compose::mcp::app_closed_action;
use fid_compose::{Composition, OpenedProject};
use fid_ctrl::{Config, MemoryLog, Server};
use fid_mcp::modes::select::AppClosedAction;
use fid_store::settings::{FileStore, Scope, Sources};
use fid_store::OpenMode;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// BRIDGE AC-2, SELECT AC-3: with no app, and with both flags, nothing is served.
#[test]
fn ac2_ac3_without_an_app_nothing_is_served() {
    let base = temp_dir("bridge-none");
    std::fs::create_dir_all(base.join("run")).unwrap();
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
        assert!(start.elapsed() < Duration::from_secs(6), "{args:?}");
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
