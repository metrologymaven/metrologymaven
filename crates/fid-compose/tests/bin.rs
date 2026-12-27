//! The `fid` binary keeps REQ-AUTO.CLI.OUT-001 on its own error paths: under `--json`,
//! usage and input errors are still exactly one envelope on stdout, with the table's
//! exit code (2 usage, 4 failed).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_surface::{Envelope, ErrorCode, Outcome};
use std::io::Write;
use std::process::{Command, Stdio};

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn fid(args: &[&str], stdin: &[u8]) -> Ran {
    fid_with(None, args, stdin)
}

/// Runs the program with `project` in `FID_PROJECT`.
fn fid_with(project: Option<&str>, args: &[&str], stdin: &[u8]) -> Ran {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fid"))
        .args(args)
        .env_remove("FID_PROJECT")
        .envs(project.map(|p| ("FID_PROJECT", p)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The child may exit before reading stdin (usage errors), so a broken pipe is fine.
    let _ = child.stdin.take().unwrap().write_all(stdin);
    let out = child.wait_with_output().unwrap();
    Ran {
        code: out.status.code().unwrap(),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

fn one_envelope(stdout: &str) -> Envelope {
    assert!(stdout.ends_with('\n') && stdout.matches('\n').count() == 1, "not one line: {stdout:?}");
    let env = Envelope::decode(stdout.trim_end_matches('\n').as_bytes()).unwrap();
    env.validate().unwrap();
    env
}

fn failed_with(r: &Ran, code: ErrorCode, exit: i32) {
    assert_eq!(r.code, exit, "stderr: {}", r.stderr);
    let env = one_envelope(&r.stdout);
    assert_eq!(env.outcome, Outcome::Failed);
    assert_eq!(env.error.unwrap().code, code);
}

#[test]
fn json_unknown_command_is_usage_envelope() {
    failed_with(&fid(&["nope", "--json"], b""), ErrorCode::UsageError, 2);
}

/// SELECT REQ-004 in the program itself: the variable names the project.
#[test]
fn the_variable_names_the_project() {
    let list = ["project", "list-elements", "--json"];
    failed_with(&fid(&list, b""), ErrorCode::UsageError, 2);
    failed_with(&fid_with(Some("no/handle"), &list, b""), ErrorCode::RawPathRefused, 3);
    failed_with(&fid_with(Some("root:no-such-root/p"), &list, b""), ErrorCode::PolicyRefused, 3);
}

#[test]
fn json_canon_usage_errors_are_envelopes() {
    failed_with(&fid(&["canon", "--bogus", "--json"], b"{}"), ErrorCode::UsageError, 2);
    failed_with(&fid(&["canon", "--json", "a.json", "b.json"], b""), ErrorCode::UsageError, 2);
    // `--json` after the bad option still counts.
    failed_with(&fid(&["canon", "--json", "--bogus"], b"{}"), ErrorCode::UsageError, 2);
}

#[test]
fn json_canon_missing_file_is_failed_envelope() {
    let missing = std::env::temp_dir().join("fid-cli-out-test-does-not-exist.json");
    failed_with(&fid(&["canon", missing.to_str().unwrap(), "--json"], b""), ErrorCode::NotFound, 4);
}

#[test]
fn json_canon_ok_and_invalid() {
    let r = fid(&["canon", "--json"], br#"{"b":1}"#);
    assert_eq!(r.code, 0);
    assert_eq!(one_envelope(&r.stdout).outcome, Outcome::Computed);
    failed_with(&fid(&["canon", "--json"], br#"{"a":1,"a":2}"#), ErrorCode::ValidationError, 4);
}

#[test]
fn plain_errors_keep_stdout_empty() {
    let r = fid(&["canon", "--bogus"], b"");
    assert_eq!(r.code, 2);
    assert_eq!(r.stdout, "");
    let r = fid(&["nope"], b"");
    assert_eq!(r.code, 2);
    assert_eq!(r.stdout, "");
}

/// What is built into the program is answered without a project.
#[test]
fn a_read_of_the_program_itself_needs_no_project() {
    let r = fid(&["registry", "list-commands", "--domain", "project", "--json"], b"");
    assert_eq!(r.code, 0, "stderr: {}", r.stderr);
    let env = one_envelope(&r.stdout);
    assert_eq!((env.command_id.as_str(), env.outcome), ("registry.list_commands@1", Outcome::Computed));
    assert!(r.stdout.contains("project.create_part"), "{}", r.stdout);
}

/// A registry command reaches the in-process host, which opens nothing it may not.
#[test]
fn a_command_needs_a_project_it_may_open() {
    let list = |more: &[&str]| fid(&[&["project", "list-elements", "--json"], more].concat(), b"");
    failed_with(&list(&[]), ErrorCode::UsageError, 2);
    failed_with(&list(&["--project", "part.fid"]), ErrorCode::RawPathRefused, 3);
    // No machine setting has a root of this name.
    failed_with(&list(&["--project", "root:no-such-root-here/p"]), ErrorCode::PolicyRefused, 3);
    // No way to confirm a person is listed yet.
    failed_with(&list(&["--project", "part.fid", "--confirm-human"]), ErrorCode::PolicyRefused, 3);
    failed_with(&list(&["--project", "root:a/p", "--app"]), ErrorCode::UsageError, 2);
}

#[test]
fn documented_scan_forms_reach_the_real_project_boundary() {
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    for args in [
        vec!["geo", "verify-chunks", id],
        vec!["cloud", "orient-normals", "--cloud", id, "--propagate", "--axis", "z"],
        vec!["compare", "surface-bin", "--field", id, "--bands", "-0.0003,-0.0001,0.0001,0.0003"],
        vec!["cloud", "subsample-grid", "--cloud", id, "--spacing", "0.002"],
        vec!["mesh", "fill-hole", "--mesh", id, "--loop", "1"],
        vec!["view", "set-colormap", "--field", id, "--spec", "cmap-5bin.json"],
        vec!["cloud", "register-global", "--scans", id, id, id],
    ] {
        let ran = fid(&[&args[..], &["--json"]].concat(), b"");
        let env = one_envelope(&ran.stdout);
        let err = env.error.unwrap();
        assert_eq!(err.code, ErrorCode::UsageError, "{args:?} {err:?}");
        assert!(err.message.starts_with("no_project_selected"), "{args:?} {err:?}");
    }
}

#[test]
fn disclosure_ac7_generated_cli_runs_against_the_workspace_profile() {
    let enable = fid(&["tools", "enable-tools", "--commands", "demo.set_offset@1", "--json"], b"");
    failed_with(&enable, ErrorCode::NoMcpSession, 4);
    let bad = fid(&["tools", "search-tools", "--cursor", "bad", "--json"], b"");
    failed_with(&bad, ErrorCode::BadCursor, 4);
    for (direct, command, args) in [
        (&enable, "tools.enable_tools@1", r#"{"commands":["demo.set_offset@1"]}"#),
        (&bad, "tools.search_tools@1", r#"{"cursor":"bad"}"#),
    ] {
        let delegated = fid(&["tools", "invoke-readonly", "--command", command, "--args", args, "--json"], b"");
        let outer = one_envelope(&delegated.stdout);
        assert_eq!(outer.outcome, Outcome::Computed, "{outer:?}");
        assert_eq!(outer.result, Some(one_envelope(&direct.stdout).to_value()));
    }
    let query = fid(&["tools", "search-tools", "--keyword", "offset", "--json"], b"");
    assert_eq!(query.code, 0, "{} {}", query.stderr, query.stdout);
    assert_eq!(one_envelope(&query.stdout).outcome, Outcome::Computed);

    let query = fid(&["tools", "search-tools", "--keyword", "list_elements", "--server", "core", "--json"], b"");
    assert_eq!(query.code, 0, "{} {}", query.stderr, query.stdout);
    assert!(query.stdout.contains("project.list_elements@1"), "{}", query.stdout);
    let describe =
        fid(&["tools", "describe-tool", "--command", "tools.search_tools@1", "--server", "core", "--json"], b"");
    assert_eq!(describe.code, 0, "{} {}", describe.stderr, describe.stdout);
    assert!(describe.stdout.contains("tools_search_tools"));
    assert!(!describe.stdout.contains("\"server\""), "MCP tools cannot switch active profiles");
    let delegated = fid(
        &[
            "tools",
            "invoke-readonly",
            "--command",
            "tools.search_tools@1",
            "--args",
            r#"{"keyword":"list_elements"}"#,
            "--json",
        ],
        b"",
    );
    assert_eq!(delegated.code, 0, "{} {}", delegated.stderr, delegated.stdout);
    assert_eq!(one_envelope(&delegated.stdout).result, Some(one_envelope(&query.stdout).to_value()));

    let unknown = fid(&["tools", "search-tools", "--server", "nosuch", "--json"], b"");
    failed_with(&unknown, ErrorCode::ValidationError, 4);
}

#[test]
fn disclosure_mcp_lists_and_enables_a_real_workspace_tool() {
    let wire = br#"{"id":1,"jsonrpc":"2.0","method":"initialize","params":{"capabilities":{},"protocolVersion":"2025-06-18"}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"id":2,"jsonrpc":"2.0","method":"tools/call","params":{"arguments":{"keyword":"list_elements"},"name":"tools_search_tools"}}
{"id":3,"jsonrpc":"2.0","method":"tools/call","params":{"arguments":{"commands":["project.list_elements@1"]},"name":"tools_enable_tools"}}
{"id":4,"jsonrpc":"2.0","method":"tools/list"}
{"id":5,"jsonrpc":"2.0","method":"tools/call","params":{"arguments":{"command":"project.create_part@1"},"name":"tools_invoke_readonly"}}
{"id":6,"jsonrpc":"2.0","method":"tools/call","params":{"arguments":{},"name":"project_list_elements"}}
{"id":7,"jsonrpc":"2.0","method":"tools/call","params":{"arguments":{"command":"project.list_elements@1"},"name":"tools_invoke_readonly"}}
"#;
    let answer = fid(&["mcp", "--server", "core"], wire);
    assert_eq!(answer.code, 0, "{} {}", answer.stderr, answer.stdout);
    let frames = answer.stdout.lines().collect::<Vec<_>>();
    assert_eq!(frames.len(), 8, "{frames:#?}");
    assert!(frames[1].contains("project.list_elements@1"));
    assert!(frames[2].contains("project_list_elements"));
    assert!(frames[3].contains("notifications/tools/list_changed"));
    assert!(frames[4].contains("project_list_elements"));
    assert!(frames[5].contains("policy_refused") && frames[5].contains("project_create_part"));
    // No project is open. Both routes reach the actual project's no-project
    // handler and return its refusal, with no simulated result or write.
    for frame in &frames[6..] {
        assert!(frame.contains("project.list_elements@1") && frame.contains("precondition_failed"), "{frame}");
    }
}
