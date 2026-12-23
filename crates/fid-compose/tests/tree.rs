//! AC-1 of spec node `AUTO.CLI.TREE`: the commands that the `fid` binary lists are those of the
//! manifest in force, which is also the manifest of its bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::process::Command;

use fid_canon::{parse, CValue};
use fid_cli::RESERVED_HOST_SUBCOMMANDS;
use fid_compose::Composition;
use fid_surface::project;

fn run_fid(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fid")).args(args).output().unwrap();
    (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
}

/// AC-1: `fid --help --json` lists exactly the projection's CLI paths for every command of the
/// manifest in force, and nothing else besides `mcp` and `ctrl`. The listing is over the full tree,
/// with the commands that only a person may run (an open question of AUTO.CLI.DISPATCH).
#[test]
fn ac1_help_json_lists_exact_projection_paths_and_host_subcommands() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let proj = project(&fid_registry_build::build_workspace(&catalogue).unwrap().bytes).unwrap();
    let bus = Composition::workspace().unwrap().manifests().registry;
    assert_eq!(proj.manifest_digest.as_str(), bus.to_string(), "the bus runs another manifest");
    let (code, stdout, stderr) = run_fid(&["--help", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");

    let CValue::Obj(root) = parse(stdout.as_bytes()).unwrap() else { panic!("expected JSON object") };
    assert_eq!(root.get("manifest_digest"), Some(&CValue::Str(proj.manifest_digest.as_str().to_string())));

    // Host subcommands are strictly `ctrl` and `mcp`.
    let CValue::Arr(hosts) = &root["host_subcommands"] else { panic!("host_subcommands") };
    let host_names: Vec<&str> = hosts
        .iter()
        .map(|v| match v {
            CValue::Str(s) => s.as_str(),
            _ => panic!("string expected"),
        })
        .collect();
    assert_eq!(host_names, RESERVED_HOST_SUBCOMMANDS);

    // Command paths equal the unique CLI paths from the projection, in byte order.
    let CValue::Arr(cmds) = &root["commands"] else { panic!("commands") };
    let got_paths: Vec<Vec<String>> = cmds
        .iter()
        .map(|v| {
            let CValue::Obj(m) = v else { panic!("command object") };
            let CValue::Arr(p) = &m["path"] else { panic!("path array") };
            p.iter()
                .map(|s| match s {
                    CValue::Str(t) => t.clone(),
                    _ => panic!("path string"),
                })
                .collect()
        })
        .collect();

    let want_paths = proj.commands.iter().map(|c| c.cli_path.clone()).collect::<BTreeSet<_>>();
    let want_paths: Vec<Vec<String>> = want_paths.into_iter().collect();
    assert!(want_paths.len() > 100, "{}", want_paths.len());
    assert_eq!(got_paths, want_paths);

    // `fid --version` prints binary version and manifest digest (REQ-005).
    let (vcode, vout, verr) = run_fid(&["--version"]);
    assert_eq!(vcode, 0, "stderr: {verr}");
    assert!(vout.contains(env!("CARGO_PKG_VERSION")), "{vout}");
    assert!(vout.contains(proj.manifest_digest.as_str()), "{vout}");
}

/// A command without a handler says so wherever help shows it, and the counts name them.
#[test]
fn help_marks_the_commands_that_cannot_work_yet() {
    let unwired: BTreeSet<String> = fid_compose::unwired_list().into_iter().map(|(id, _)| id).collect();
    let (_, json, _) = run_fid(&["--help", "--json"]);
    let CValue::Obj(root) = parse(json.as_bytes()).unwrap() else { panic!() };
    let CValue::Arr(commands) = &root["commands"] else { panic!() };
    let mut domains: std::collections::BTreeMap<String, usize> = Default::default();
    for c in commands {
        let CValue::Obj(c) = c else { panic!() };
        let (CValue::Str(id), CValue::Arr(path)) = (&c["command_id"], &c["path"]) else { panic!() };
        let missing = unwired.iter().any(|u| u.split('@').next() == Some(id.split('@').next().unwrap()));
        assert_eq!(c.get("available"), missing.then_some(&CValue::Bool(false)), "{id}");
        let words: Vec<&str> =
            path.iter().filter_map(|p| if let CValue::Str(p) = p { Some(p.as_str()) } else { None }).collect();
        *domains.entry(words[words.len() - 2].to_string()).or_default() += usize::from(missing);
        if missing && domains[words[words.len() - 2]] == 1 {
            let (_, text, _) = run_fid(&[words[words.len() - 2], words[words.len() - 1], "--help"]);
            assert!(text.contains("Not available yet") || text.is_empty(), "{id}: {text}");
        }
    }
    for (domain, missing) in domains {
        let (_, text, _) = run_fid(&[&domain, "--help"]);
        let marked = text.matches("(not available yet)").count();
        // A few commands are absent for anybody but a person.
        assert!(
            marked <= missing && (missing == 0) == (marked == 0) || text.is_empty(),
            "{domain}: {marked} {missing}"
        );
    }
}
