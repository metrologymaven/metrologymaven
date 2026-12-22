//! Acceptance tests for spec node `AUTO.CLI.TREE` over fixture manifests: AC-2 (help goldens),
//! AC-3 (`--major` dispatch), AC-4 (suggestions), AC-5 (source-scan lint) and the tree file. AC-1
//! runs the `fid` binary, which is built by `fid-compose` (AUTO.SURF.COMPOSE), so it lives in
//! `crates/fid-compose/tests/tree.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use fid_canon::CValue;
use fid_cli::{emit, invoke_with_tree, levenshtein, parse_tree, Bus, ExitCode, Output};
use fid_surface::{project, Envelope, ErrorCode, Outcome};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> Vec<u8> {
    fs::read(repo_root().join(rel)).unwrap()
}

struct RecordingBus {
    called: Vec<String>,
}

impl Bus for RecordingBus {
    fn resolve(&self, _domain: &str, _verb_object: &str) -> Option<String> {
        None
    }

    fn call(&mut self, command_id: &str, _out: &mut Output<'_>) -> Envelope {
        self.called.push(command_id.to_string());
        let mut r = BTreeMap::new();
        r.insert("invoked".to_string(), CValue::Str(command_id.to_string()));
        Envelope::computed(command_id, CValue::Obj(r))
    }
}

/// `fid <args>` over `min-classes.json`: exit code, stdout and stderr.
fn run_fid(args: &[&str]) -> (ExitCode, String, String) {
    let tree = parse_tree(&read("fixtures/cli/min-classes.tree.json")).unwrap();
    let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    let mut bus = RecordingBus { called: Vec::new() };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let exit = invoke_with_tree(&tree, "0.0.1", &args, &mut bus, &mut stdout, &mut stderr);
    assert!(bus.called.is_empty(), "{:?}", bus.called);
    (exit, String::from_utf8(stdout).unwrap(), String::from_utf8(stderr).unwrap())
}

/// AC-2: the help of a command equals its golden byte for byte, and names the manifest digest, the
/// class and dry-run support.
#[test]
fn ac2_command_help_matches_goldens() {
    for (verb, file, class) in
        [("run-bestfit", "align-run-bestfit.txt", "R1"), ("set-datum", "align-set-datum.txt", "W2")]
    {
        let (exit, stdout, stderr) = run_fid(&["align", verb, "--help"]);
        assert_eq!(exit, ExitCode::Success, "stderr: {stderr}");
        assert_eq!(stdout, String::from_utf8(read(&format!("fixtures/cli/help/{file}"))).unwrap());
        assert!(stdout.contains("Manifest: sha256:"));
        assert!(stdout.contains(&format!("Side-effect class: {class}")));
        assert!(stdout.contains(if class == "W2" { "Dry run: supported" } else { "Dry run: unsupported" }));
    }
}

/// AC-4 (error path): `fid align run-bestfitt` fails with exit code 2 (`usage_error`) and
/// suggests `run-bestfit`.
#[test]
fn ac4_typo_fails_with_usage_error_and_suggests_nearest_match() {
    let (exit, stdout, stderr) = run_fid(&["align", "run-bestfitt"]);
    assert_eq!((exit, stdout.as_str()), (ExitCode::Usage, ""));
    assert!(stderr.contains("run-bestfit`?"), "stderr must suggest run-bestfit: {stderr}");

    // Same under `--json`: exit 2, single failed envelope with UsageError naming `run-bestfit`.
    let (exit, stdout, _) = run_fid(&["align", "run-bestfitt", "--json"]);
    assert_eq!(exit, ExitCode::Usage);
    let env = Envelope::decode(stdout.trim_end().as_bytes()).unwrap();
    assert_eq!(env.outcome, Outcome::Failed);
    let err = env.error.unwrap();
    assert_eq!(err.code, ErrorCode::UsageError);
    assert!(err.message.contains("run-bestfit`?"), "{}", err.message);

    // Typo on domain also suggests nearest domain.
    let (exit, _, stderr) = run_fid(&["algin"]);
    assert_eq!(exit, ExitCode::Usage);
    assert!(stderr.contains("align"), "stderr must suggest align: {stderr}");
    assert_eq!(levenshtein("run-bestfitt", "run-bestfit"), 1);
}

/// AC-3: Given `fixtures/manifest/two-majors.json` (`demo.show_thing@1` and `@2`),
/// `fid demo show-thing` invokes major 2 and `fid demo show-thing --major 1` invokes major 1.
#[test]
fn ac3_two_majors_defaults_to_newest_and_honours_major_flag() {
    let proj = project(&read("fixtures/manifest/two-majors.json")).unwrap();
    let emitted = emit(&proj).unwrap();
    let tree = parse_tree(&emitted.bytes).unwrap();

    // Also verify the emitted tree matches fixtures/cli/two-majors.tree.json (modulo _header).
    let fixture_tree = parse_tree(&read("fixtures/cli/two-majors.tree.json")).unwrap();
    assert_eq!(tree, fixture_tree);

    let mut bus = RecordingBus { called: Vec::new() };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    // Plain path invokes newest major (2).
    let args_v2: Vec<String> = ["demo", "show-thing", "--json"].iter().map(|s| (*s).to_string()).collect();
    let rc2 = invoke_with_tree(&tree, "0.0.1", &args_v2, &mut bus, &mut stdout, &mut stderr);
    assert_eq!(rc2, ExitCode::Success, "stderr: {}", String::from_utf8_lossy(&stderr));
    let env2 = Envelope::decode(String::from_utf8_lossy(&stdout).trim_end().as_bytes()).unwrap();
    assert_eq!(env2.outcome, Outcome::Computed);
    assert_eq!(env2.command_id, "demo.show_thing@2");

    // Explicit `--major 1` invokes major 1.
    stdout.clear();
    stderr.clear();
    let args_v1: Vec<String> =
        ["demo", "show-thing", "--major", "1", "--json"].iter().map(|s| (*s).to_string()).collect();
    let rc1 = invoke_with_tree(&tree, "0.0.1", &args_v1, &mut bus, &mut stdout, &mut stderr);
    assert_eq!(rc1, ExitCode::Success, "stderr: {}", String::from_utf8_lossy(&stderr));
    let env1 = Envelope::decode(String::from_utf8_lossy(&stdout).trim_end().as_bytes()).unwrap();
    assert_eq!(env1.outcome, Outcome::Computed);
    assert_eq!(env1.command_id, "demo.show_thing@1");

    assert_eq!(bus.called, vec!["demo.show_thing@2", "demo.show_thing@1"]);

    // Non-existent `--major 9` fails with exit 2 (`usage_error`).
    stdout.clear();
    stderr.clear();
    let args_bad: Vec<String> =
        ["demo", "show-thing", "--major", "9", "--json"].iter().map(|s| (*s).to_string()).collect();
    let rc_bad = invoke_with_tree(&tree, "0.0.1", &args_bad, &mut bus, &mut stdout, &mut stderr);
    assert_eq!(rc_bad, ExitCode::Usage);
    let env_bad = Envelope::decode(String::from_utf8_lossy(&stdout).trim_end().as_bytes()).unwrap();
    assert_eq!(env_bad.error.unwrap().code, ErrorCode::UsageError);
}

/// AC-5: Source scan of `crates/fid-cli/src/` and of the `fid` main, which moved to
/// `crates/fid-compose/src/bin/fid.rs` (AUTO.SURF.COMPOSE), proves no string literal equals any
/// registry CLI command path or verb-object, of `min-classes.json` or of the program's own
/// manifest (REQ-AUTO.CLI.TREE-002).
#[test]
fn ac5_no_hardcoded_registry_cli_paths_in_fid_cli_src() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let workspace = fid_registry_build::build_workspace(&catalogue).unwrap().bytes;
    let fixture = read("fixtures/manifest/min-classes.json");
    let commands = [workspace, fixture].map(|bytes| project(&bytes).unwrap().commands);
    let mut forbidden: BTreeSet<String> = BTreeSet::new();
    for cmd in commands.iter().flatten() {
        forbidden.insert(cmd.cli_path.join(" "));
        forbidden.insert(cmd.cli_path[1..].join(" "));
        forbidden.insert(cmd.cli_path[2].clone());
        forbidden.insert(cmd.command_id.name().to_string());
    }

    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked = 0usize;
    let main = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fid-compose/src/bin/fid.rs");
    assert!(main.is_file(), "{}", main.display());
    let files = fs::read_dir(&src_dir).unwrap().map(|e| e.unwrap().path()).chain([main]);
    for path in files {
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        checked += 1;
        // Extract every double-quoted string literal in the source file.
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '"' {
                let mut lit = String::new();
                while let Some(ch) = chars.next() {
                    if ch == '\\' {
                        if let Some(esc) = chars.next() {
                            lit.push(esc);
                        }
                        continue;
                    }
                    if ch == '"' {
                        break;
                    }
                    lit.push(ch);
                }
                assert!(
                    !forbidden.contains(&lit),
                    "forbidden hardcoded registry CLI literal {lit:?} found in {}",
                    path.display()
                );
            }
        }
    }
    assert!(checked >= 5, "expected at least 4 Rust source files under crates/fid-cli/src, and the fid main");
}

/// The golden tree file is what `emit` writes for `min-classes.json`, and `parse_tree` rejects
/// malformed input.
#[test]
fn tree_file_roundtrip_and_malformed_refusal() {
    let proj = project(&read("fixtures/manifest/min-classes.json")).unwrap();
    let from_emit = parse_tree(&emit(&proj).unwrap().bytes).unwrap();
    assert_eq!(from_emit, parse_tree(&read("fixtures/cli/min-classes.tree.json")).unwrap());

    for bad in [&b"not json"[..], b"{}", b"{\"schema\":\"wrong\",\"manifest_digest\":\"sha256:00\",\"domains\":{}}"] {
        assert!(parse_tree(bad).is_err(), "expected error for {bad:?}");
    }
}

/// The help says what a parameter is and which values it takes, as the registry has it.
#[test]
fn the_help_describes_a_parameter_and_its_values() {
    let mut tree = parse_tree(&read("fixtures/cli/min-classes.tree.json")).unwrap();
    let command = tree.domains.values_mut().flatten().find(|c| !c.majors[0].params.is_empty()).unwrap().clone();
    let mut major = command.majors[0].clone();
    major.params.truncate(1);
    major.params[0].description = Some("What it is.".into());
    major.params[0].values = vec!["a".into(), "b".into()];
    let help = tree.render_command_help(&command, &major);
    assert!(help.contains(")\n        one of: a, b\n        What it is.\n"), "{help}");
}
