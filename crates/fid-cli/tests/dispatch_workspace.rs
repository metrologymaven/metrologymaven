//! AUTO.CLI.DISPATCH AC-6, second half: the flag tables of the workspace registry manifest
//! (REQ-AUTO.CLI.DISPATCH-003).
//!
//! Properties named `major`, `version`, `project`, `params` and `dry_run` would have the flags that
//! every command shares, so they are given through `--params` (REQ-AUTO.CLI.DISPATCH-015). That is
//! less handy than a flag, so this test pins exactly the known ones. New entries need an
//! explicit decision and coverage of the document form.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_cli::dispatch::{check_tree_flags, has_flag};
use fid_cli::tree::{emit, parse_tree};
use fid_registry_build::{build_workspace, workspace_catalogue};
use fid_surface::project;
use std::collections::BTreeMap;

/// The properties without a flag, as (command major, property).
const KNOWN: [(&str, &str); 43] = [
    ("accept.evaluate_gate@1", "app"),
    ("align.run_321_iterative@1", "dry_run"),
    ("align.run_rps_vector@1", "dry_run"),
    ("export.cad_step@1", "dry_run"),
    ("export.cloud_ascii@1", "dry_run"),
    ("export.cloud_e57@1", "dry_run"),
    ("export.cloud_las@1", "dry_run"),
    ("export.mesh_3mf@1", "dry_run"),
    ("export.mesh_obj@1", "dry_run"),
    ("export.mesh_ply@1", "dry_run"),
    ("export.mesh_stl@1", "dry_run"),
    ("export.qif_json@1", "dry_run"),
    ("export.results_aqdef@1", "dry_run"),
    ("export.results_piweb@1", "dry_run"),
    ("geo.evaluate_curve@1", "params"),
    ("geo.evaluate_surface@1", "params"),
    ("geo.extract_nominal@1", "dry_run"),
    ("import.cad_step@1", "dry_run"),
    ("import.cloud_ascii@1", "dry_run"),
    ("import.cloud_e57@1", "dry_run"),
    ("import.cloud_las@1", "dry_run"),
    ("import.cloud_ptx@1", "dry_run"),
    ("import.file@1", "dry_run"),
    ("import.mesh_3mf@1", "dry_run"),
    ("import.mesh_obj@1", "dry_run"),
    ("import.mesh_ply@1", "dry_run"),
    ("import.mesh_stl@1", "dry_run"),
    ("import.qif_json@1", "dry_run"),
    ("import.results_aqdef@1", "dry_run"),
    ("import.results_csv@1", "dry_run"),
    ("registry.describe_command@1", "major"),
    ("report.apply_template@1", "version"),
    ("report.create_report@1", "project"),
    ("report.set_block_style@1", "dry_run"),
    ("report.show_template@1", "version"),
    ("request.file_request@1", "params"),
    ("sign.set_profile@1", "params"),
    ("stats.register_catalog@1", "project"),
    ("stats.reindex_catalog@1", "project"),
    ("unc.bind_instrument_model@1", "dry_run"),
    ("unc.bind_instrument_model@1", "project"),
    ("unc.create_model@1", "dry_run"),
    ("unc.import_instrument_model@1", "dry_run"),
];

#[test]
fn workspace_manifest_has_no_collision_and_only_the_known_properties_without_a_flag() {
    let export = build_workspace(&workspace_catalogue().unwrap()).unwrap();
    let proj = project(&export.bytes).unwrap();
    assert!(proj.commands.len() >= 30, "expected the workspace's commands, found {}", proj.commands.len());
    let tree = parse_tree(&emit(&proj).unwrap().bytes).unwrap();
    assert_eq!(check_tree_flags(&tree), Ok(()));
    let majors = tree.domains.values().flatten().flat_map(|c| &c.majors);
    let mut got: Vec<(String, String)> = majors
        .flat_map(|m| m.params.iter().map(move |p| (m.command_id.as_str().to_string(), p.name.clone())))
        .filter(|(_, property)| !has_flag(property))
        .collect();
    got.sort();
    let want: Vec<(String, String)> = KNOWN.iter().map(|(m, p)| ((*m).to_string(), (*p).to_string())).collect();
    assert_eq!(got, want, "the properties without a flag changed; rename a new one or update KNOWN");
}

/// Whoever looks for the model commands finds out there what their numbers are good for.
#[test]
fn the_help_of_unc_says_what_a_version_that_is_not_released_does() {
    let export = build_workspace(&workspace_catalogue().unwrap()).unwrap();
    let tree = parse_tree(&emit(&project(&export.bytes).unwrap()).unwrap().bytes).unwrap();
    let help = tree.render_domain_help("unc").unwrap();
    let note = help.split("\nNOTE:\n").nth(1).unwrap();
    for part in [
        "create-model",
        "propagate-lpu",
        "propagate-mcm",
        "kernel_unreleased",
        "NOT_DECIDABLE",
        "reviewed reference data",
        "calculates it again",
        "bind-model",
    ] {
        assert!(note.contains(part), "{part}: {note}");
    }
    // It names commands that exist.
    for verb in ["create-model", "bind-model", "propagate-lpu", "propagate-mcm", "declare-uncertainty"] {
        assert!(note.contains(verb), "{verb}");
        assert!(tree.find("unc", verb).is_some(), "{verb}");
    }
    assert!(!tree.render_domain_help("rdl").unwrap().contains("NOTE:"));
}

/// A parameter that takes a file says so in the help, so nobody types a path of the computer or the text itself.
#[test]
fn the_help_shows_which_parameters_are_files() {
    let export = build_workspace(&workspace_catalogue().unwrap()).unwrap();
    let schemas: BTreeMap<String, CValue> = fid_registry_build::SOURCES
        .iter()
        .flat_map(|s| (s.defs)().unwrap())
        .map(|d| (format!("{}@{}", d.id, d.major), d.params_schema))
        .collect();
    let tree = parse_tree(&emit(&project(&export.bytes).unwrap()).unwrap().bytes).unwrap();
    for (verb, flag) in [
        ("create-model", "--file"),
        ("validate-model", "--file"),
        ("import-instrument-model", "--file"),
        ("derive-instrument-model", "--values"),
    ] {
        let command = tree.find("unc", verb).unwrap();
        let major = command.default_major().unwrap();
        let param = major.params.iter().find(|p| flag.trim_start_matches('-') == p.name).unwrap();
        assert!(param.path_like, "{verb}");
        let help = tree.render_command_help(command, major, Some(&schemas[major.command_id.as_str()]));
        // The line of use has the required ones only; the text of each says it as well.
        assert!(!param.required || help.contains(&format!("{flag} <root:folder/file>")), "{verb}: {help}");
        let text = help.split_once(&format!("    {flag} (string")).unwrap().1;
        assert!(text.lines().nth(1).unwrap().trim_start().starts_with("Import handle"), "{verb}: {help}");
    }
}
