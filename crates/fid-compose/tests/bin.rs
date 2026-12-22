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

/// MIG.SRC.REG as typed with `--json`: the program answers with what the command gives for its
/// register, for the filter and the format that were typed. What the command gives for a register
/// with entries is tested in `fid-mig` (`tests/src_reg.rs`). This is not AC-6, which asks for the
/// page itself on stdout.
#[test]
fn the_migration_sources_as_typed() {
    use fid_mig::src::reg::{run_list_sources, EMBEDDED};
    let answer = |typed: &[&str], params: &str| {
        let r = fid(&[&["migrate", "list-sources"], typed, &["--json"]].concat(), b"");
        assert_eq!(r.code, 0, "stderr: {}", r.stderr);
        let env = one_envelope(&r.stdout);
        assert_eq!((env.command_id.as_str(), env.outcome), ("migrate.list_sources@1", Outcome::Computed));
        let want = run_list_sources(EMBEDDED, &fid_canon::parse(params.as_bytes()).unwrap()).unwrap();
        assert_eq!(env.result.unwrap(), want, "{typed:?}");
        r.stdout
    };
    answer(&["--status", "NOT_ADMITTED"], r#"{"status":"NOT_ADMITTED"}"#);
    let page = answer(&["--format", "md"], r#"{"format":"md"}"#);
    assert_eq!(answer(&["--format", "md"], r#"{"format":"md"}"#), page);
    // The filter is not dropped on the way: a wrong one is refused.
    failed_with(
        &fid(&["migrate", "list-sources", "--status", "nonsense", "--json"], b""),
        ErrorCode::ValidationError,
        4,
    );
}

/// Every start of the program prepares the settings of the catalog of results. They go beside the user's
/// settings file: a folder in its place would keep it from ever being written.
#[test]
#[cfg(target_os = "linux")]
fn the_settings_file_of_the_user_stays_free() {
    let home = std::env::temp_dir().join(format!("fid-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    for args in [&["registry", "list-commands", "--json"][..], &["stats", "query-results", "--json"]] {
        let mut fid = std::process::Command::new(env!("CARGO_BIN_EXE_fid"));
        fid.args(args).env_clear().env("HOME", &home).output().unwrap();
    }
    let config = home.join(".config/fiducial");
    assert!(!config.join("settings.json").exists());
    assert!(config.join("catalog-settings").is_dir());
    std::fs::remove_dir_all(&home).unwrap();
}

/// D-090: `fid kernel-call` answers the golden calls of the kernel as the kernel alone does, to the byte, and
/// says which kernel it is without a project.
#[test]
fn kernel_calls() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/man/asm/golden-v1.txt");
    let text = std::fs::read_to_string(path).unwrap();
    let mut n = 0;
    for row in text.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = row.split('\t').collect();
        let r = fid_with(Some("root:no-such-root/p"), &["kernel-call"], f[2].as_bytes());
        assert_eq!((r.code.to_string().as_str(), r.stdout.as_str(), r.stderr.as_str()), (f[3], f[4], ""), "{}", f[0]);
        n += 1;
    }
    assert!(n > 20, "{n}");
    let query = br#"{"algorithm":"kernel.manifest.core_digest@1.0.0","inputs":[],"params":""}"#;
    let r = fid(&["kernel-call"], query);
    assert_eq!((r.code, r.stdout.as_str()), (1, r#"{"error":"manifest_core_digest_unset"}"#));
    let r = fid(&["kernel-call"], b"nonsense");
    assert_eq!((r.code, r.stdout.as_str()), (2, r#"{"error":"malformed_call"}"#));

    let help = fid(&["kernel-call", "--help"], b"");
    assert!(help.code == 0 && help.stdout.contains("unreleased kernel, described by no manifest"), "{}", help.stdout);
    assert!(fid(&["--help"], b"").stdout.contains("RELEASE CHECKS:\n    kernel-call "));
    failed_with(&fid(&["kernel-call", "--bogus", "--json"], b""), ErrorCode::UsageError, 2);
    assert_eq!(fid(&["kernel-call", "a.json"], b"").code, 2);
}
