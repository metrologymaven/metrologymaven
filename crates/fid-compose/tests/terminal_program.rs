//! `AUTO.CLI.OUT` REQ-008 to -016 with the real `fid` program at a terminal (`script` of util-linux makes one).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;

#[test]
fn a_person_reads_lines_and_tables_and_a_pipe_gets_json() {
    let pc = Computer::with_project("terminal");
    let at = |args: &[&str]| pc.at_a_terminal(args);
    let part = at(&["project", "create-part", "--label", "Housing"]);
    assert!(part.starts_with("Done.\nPart: ") && !part.contains('{'), "{part}");
    // What comes next can be typed as it stands, but for what only the person knows.
    let next = part.lines().last().unwrap();
    let id = part.lines().nth(1).unwrap().strip_prefix("Part: ").unwrap();
    assert_eq!(next, format!("Next: fid project create-revision --part {id} --label <label>"));

    // Nothing follows from a thing that is only named in the call.
    let revision = at(&["project", "create-revision", "--part", id, "--label", "A"]);
    assert!(!revision.contains(&format!("--part {id}")), "{revision}");
    // The project that was typed is typed again, or the next command runs elsewhere.
    let again = at(&["project", "create-part", "--label", "Lid", "--project", "root:work/p"]);
    assert!(again.contains("Next: fid project create-revision --project root:work/p --part "), "{again}");

    let points = ["geo", "create-point-set", "--name", "Top", "--unit", "mm", "--coordinates", "0 0 0; 25.4 0 0"];
    let element = text_at(&pc.run(&points), &["element"]).unwrap();
    let list = at(&["project", "list-elements"]);
    assert!(
        list.contains("Name  State    Type") && list.contains("Top   current") && !list.contains(&element),
        "{list}"
    );
    assert!(at(&["project", "list-elements", "--show-ids"]).contains(&element));
    let value = at(&["project", "show-value", "--id", &element]);
    assert!(value.contains("Points: [0, 0, 0] mm, [25.4, 0, 0] mm"), "{value}");
    assert!(at(&["project", "list-elements", "--json"]).starts_with(r#"{"command_id":"#));
    // As it was where no person reads it.
    let piped = pc.read(&["project", "list-elements"]);
    assert!(piped.contains(r#"result: {"elements":[{"id":"#), "{piped}");
}

/// REQ-009: what a list has inside is there, here the approved folders among the settings, and a dry run
/// is not said to be done (REQ-014).
#[test]
fn nothing_is_only_counted_and_a_dry_run_is_one() {
    let pc = Computer::with_project("terminal-inside");
    let said = pc.at_a_terminal(&["settings", "list-values"]);
    assert!(
        said.contains("Value of bus.fs_roots (") && said.contains("ID: work\n") && said.contains("Kind: export\n"),
        "{said}"
    );
    let said = pc.at_a_terminal(&["project", "create-group", "--name", "g", "--dry-run"]);
    assert!(said.starts_with("Dry run: nothing was written.\n") && !said.contains("Next: "), "{said}");
}

/// REQ-012: a refusal says what to do, with what this computer has.
#[test]
fn a_refusal_says_what_to_type() {
    let pc = Computer::with_project("terminal-refusal");
    let raw = ["import", "results-csv", "--source", "/home/ada/x.csv", "--map", "root:in/m.json"];
    let (_, said) = pc.no(&raw);
    for part in [
        "a call that no person has confirmed cannot use a path of the computer in \"source\". Say it as root:<folder>/<name>, for example root:import/scan.stl.",
        "Approved folders: root:in/ (for reading), root:work/ (for reading and writing).",
    ] {
        assert!(said.contains(part), "{said}");
    }
    let (_, said) = pc.no(&["import", "results-csv", "--source", "root:nix/x.csv", "--map", "root:in/m.json"]);
    assert!(said.contains("no approved folder has the name nix. Approved folders: root:in/ (for reading), "), "{said}");
    let (_, said) = pc.no(&["project", "create-group", "--name", "g", "--confirm-human"]);
    assert!(said.contains("cannot ask a person at the command line yet") && !said.contains("presence"), "{said}");
}
