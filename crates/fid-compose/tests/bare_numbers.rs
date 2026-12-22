//! A length, an area or an angle on the command line has its unit, in every command of the program
//! (`AUTO.CLI.ARGS` REQ-002, REQ-008): the same script must mean the same for everyone, so a number
//! alone is taken neither as metres nor as the unit that the user has set.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::{prepare, Prepared};
use fid_cli::gate::PreSend;
use fid_cli::tree::CliTree;
use fid_compose::workspace_tree;
use fid_surface::roots::PrincipalKind;

struct NoFiles;

impl HandleReader for NoFiles {
    fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
        Err("no files here".to_string())
    }
}

/// What `fid` says to the arguments before anything is sent; `None`: it would send them.
fn said(tree: &CliTree, argv: &[&str]) -> Option<String> {
    let argv: Vec<String> = argv.iter().map(|a| (*a).to_string()).collect();
    let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    match prepare(tree, PrincipalKind::Script, &argv, &mut args, &PreSend) {
        Prepared::Send { .. } => None,
        Prepared::Refused { envelope, .. } => Some(envelope.error.unwrap().message),
        other => panic!("{argv:?}: {other:?}"),
    }
}

/// What to type instead of `value` alone.
fn advice(kind: &str, value: &str) -> Option<String> {
    Some(match kind {
        "length" => format!("Say the unit: {value}mm or {value}in"),
        "area" => format!("Say the unit: {value}m2"),
        "angle" => format!("Say the unit: {value}deg or {value}rad"),
        _ => return None,
    })
}

#[test]
fn no_command_guesses_the_unit_of_a_number() {
    let tree = workspace_tree().unwrap();
    let mut seen = 0;
    for command in tree.domains.values().flatten() {
        for major in &command.majors {
            for param in &major.params {
                let kind = param.items.as_ref().map_or(&param.quantity_kind, |i| &i.quantity_kind);
                let Some(kind) = kind.as_deref().filter(|k| advice(k, "").is_some()) else { continue };
                let (flag, number) = (format!("--{}", param.name.replace('_', "-")), major.major.to_string());
                let run = |raw: &str| {
                    let mut argv: Vec<&str> = command.path.iter().skip(1).map(String::as_str).collect();
                    let value = format!("{flag}={raw}");
                    argv.extend(["--major", &number, &value]);
                    said(&tree, &argv)
                };
                for raw in ["0.1", "-0.1", "1e-3"] {
                    let why = run(raw).unwrap_or_default();
                    assert!(why.contains(&advice(kind, raw).unwrap()), "{:?} {flag} {raw}: {why}", command.path);
                }
                // Nothing is nothing in every unit. What is still missing is another flag.
                for raw in ["0", "0.000", "-0"] {
                    let why = run(raw).unwrap_or_default();
                    assert!(why.is_empty() || why.contains("missing"), "{:?} {flag} {raw}: {why}", command.path);
                }
                seen += 1;
            }
        }
    }
    assert!(seen > 90, "{seen}");
}

/// The flags whose value is a text or several numbers.
#[test]
fn the_written_forms_need_the_unit_too() {
    let tree = workspace_tree().unwrap();
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let near = ["geo", "query-radius", id, "--points", "[0,0,0]", "--radius"];
    let frame = ["geo", "create-frame", "--name", "a", "--parent", "world", "--translation"];
    let bands = ["compare", "surface-bin", "--field", id, "--bands"];
    let onto = ["geo", "project-points", "--target", id, "--points", "[[0,0,0]]", "--max-distance"];
    for (start, wrong, right) in [
        (&near[..], "2", ["2mm", "0"]),
        (&frame[..], "0,2,0", ["0,2mm,0", "0,0,0"]),
        (&bands[..], "0mm,2", ["-0.3mm,0,0.3 mm", "0,1in"]),
        (&onto[..], "2", ["2 mm", "0"]),
    ] {
        let why = said(&tree, &[start, &[wrong]].concat()).unwrap_or_default();
        assert!(why.contains("Say the unit: 2mm or 2in"), "{start:?}: {why}");
        for raw in right {
            assert_eq!(said(&tree, &[start, &[raw]].concat()), None, "{start:?} {raw}");
        }
    }
    // A JSON document is in the units of the schema.
    let params = format!(r#"{{"bands":[0,0.0001],"field":"{id}"}}"#);
    let mut stdin = params.as_bytes();
    let mut args = Args { stdin: &mut stdin, handles: &mut NoFiles };
    let argv = ["compare", "surface-bin", "--params", "-"].map(String::from);
    let sent = prepare(&tree, PrincipalKind::Script, &argv, &mut args, &PreSend);
    assert!(matches!(sent, Prepared::Send { .. }), "{sent:?}");
}

/// The help says so where such a value is taken, and what a list is made of.
#[test]
fn the_help_says_that_the_unit_is_needed() {
    let tree = workspace_tree().unwrap();
    let help = |id: &str| {
        let command = tree.domains.values().flatten().find(|c| c.command_id == id).unwrap();
        tree.render_command_help(command, command.default_major().unwrap())
    };
    let bins = help("compare.surface_bin");
    assert!(bins.contains("--bands (array, quantity=length, required)"), "{bins}");
    assert!(bins.contains("0.1mm or 0.1in") && bins.contains("--params"), "{bins}");
    assert!(!help("project.create_part").contains("0.1mm"));
}
