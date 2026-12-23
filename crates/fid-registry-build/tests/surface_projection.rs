//! The surface projection (AUTO.SURF.PROJ) over the full workspace manifest: it must succeed,
//! and for every command on MCP it must agree with the bus's own projection decision
//! (`fid_bus::policy::projection::mcp_projection`, CORE.BUS.POL.PROJ), which is the authority.
//! Asked for in the review of #348, which found `request.reject_request@1` (W1, `human_only`,
//! declared `never`) refused with `projection_mismatch`, so `cargo xtask gen-surfaces` over the
//! workspace emitted nothing. The expectations are the spec's rules, not a recorded run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::policy::projection::mcp_projection;
use fid_canon::{digest, to_canonical_bytes, CValue};
use fid_registry::{
    is_reserved_command, CommandDef, FsEffect, Network, Projection as Declared, SideEffect as C, Surface,
};
use fid_registry::{Does, Undo, RESERVED_COMMANDS};
use fid_registry_build::{build_workspace, test_support, workspace_catalogue};
use fid_surface::hints::{is_additive, ADDITIVE, LEAVES_A_TRACE, TAKES_BACK};
use fid_surface::roots::is_root_config;
use fid_surface::{project, McpProjection, SurfaceProjection};
use std::collections::BTreeMap;

/// The canonical manifest (CORE.REG.MAN shape) of `defs`: each definition with its
/// `definition_digest`, under the manifest envelope.
fn manifest_of(defs: &[CommandDef]) -> Vec<u8> {
    let commands = defs
        .iter()
        .map(|d| {
            let v = d.to_value();
            let CValue::Obj(mut o) = v.clone() else { panic!("definition must be an object") };
            o.insert("definition_digest".into(), CValue::Str(digest(&v).unwrap().to_string()));
            CValue::Obj(o)
        })
        .collect();
    let mut m = BTreeMap::new();
    m.insert("format".to_string(), CValue::Num(1.0));
    m.insert("quantity_catalogue_digest".to_string(), CValue::Str(format!("sha256:{}", "ab".repeat(32))));
    m.insert("commands".to_string(), CValue::Arr(commands));
    to_canonical_bytes(&CValue::Obj(m)).unwrap()
}

/// The surface projection accepts the whole workspace manifest.
#[test]
fn workspace_manifest_projects() {
    let export = build_workspace(&workspace_catalogue().unwrap()).unwrap();
    let p = project(&export.bytes).unwrap_or_else(|e| panic!("surface projection refused the workspace: {e}"));
    assert!(p.commands.len() >= 30, "expected the workspace's commands, found {}", p.commands.len());
    assert!(p.commands.iter().any(|c| c.mcp_projection != McpProjection::None), "no command reaches MCP");
    let find = |id: &str| p.commands.iter().find(|c| c.command_id.as_str() == id).unwrap();
    for (verb, class) in [
        ("export_csv", "W1"),
        ("export_spreadsheet", "W1"),
        ("set_chart_block", "W2"),
        ("set_view_block", "W2"),
        ("align_block_layout", "W2"),
        ("group_block_layout", "W2"),
        ("order_block_layout", "W2"),
        ("set_break_block_layout", "W2"),
    ] {
        let cmd = find(&format!("report.{verb}@1"));
        assert_eq!(cmd.cli_path.join(" "), format!("fid report {}", verb.replace('_', "-")));
        assert_eq!(cmd.mcp_name, format!("report_{verb}"));
        assert_eq!(cmd.mcp_projection, McpProjection::Named);
        assert_eq!(cmd.side_effect.as_str(), class);
        assert_eq!(cmd.determinism.as_str(), "D0");
    }
    // Requests are optional and anybody may file, reject or withdraw one (D-072).
    assert_eq!(find("request.reject_request@1").mcp_projection, McpProjection::Named);
    assert_eq!(find("request.file_request@1").mcp_projection, McpProjection::Named);
    assert_eq!(find("request.list_requests@1").mcp_projection, McpProjection::Exposed);
    assert_eq!(find("request.withdraw_request@1").mcp_projection, McpProjection::Named);
    let limits = find(fid_stats_cmd::COMPUTE_LIMITS);
    assert_eq!(limits.cli_path, ["fid", "stats", fid_stats_cmd::CLI_COMPUTE_LIMITS]);
    assert_eq!(limits.mcp_name, fid_stats_cmd::MCP_COMPUTE_LIMITS);
    for (verb, class) in [
        ("build_chart", "R1"),
        ("build_control_chart", "R1"),
        ("compare_parts", "R1"),
        ("compare_reference", "R1"),
        ("compute_capability", "R1"),
        ("compute_dataset", "R1"),
        ("compute_limits", "R1"),
        ("compute_summary", "R1"),
        ("exclude_dataset", "W2"),
        ("freeze_limits", "W2"),
        ("list_dashboard", "R0"),
        ("list_dataset", "R0"),
        ("open_dashboard", "R1"),
        ("reinclude_dataset", "W2"),
        ("save_dashboard", "W2"),
        ("save_dataset", "W2"),
        ("step_dataset", "R0"),
        ("unfreeze_limits", "W2"),
    ] {
        let cmd = find(&format!("stats.{verb}@1"));
        assert_eq!(cmd.cli_path.join(" "), format!("fid stats {}", verb.replace('_', "-")));
        assert_eq!(cmd.mcp_name, format!("stats_{verb}"));
        assert_eq!(cmd.mcp_projection, if class == "W2" { McpProjection::Named } else { McpProjection::Exposed });
        assert_eq!(cmd.side_effect.as_str(), class, "{verb}");
        assert_eq!(cmd.determinism.as_str(), "D0", "{verb}");
    }
}

/// For every declared command of the workspace (`test_support::all_defs`: `SOURCES` plus the
/// crates not in it yet) on the MCP surface, the surface projection's visibility equals
/// the bus's: `exposed` and `named` are the bus's `exposed`, `request_only` is
/// `request_only`, `none` is `never`. Commands without `mcp` in `exposure` are `never` on the
/// bus whatever they declare; the MCP emitter (AUTO.MCP.PROJ) applies that, so they are
/// checked only to project to something no looser than the bus's class ceiling.
#[test]
fn surface_projection_agrees_with_the_bus() {
    let all = test_support::all_defs().unwrap();
    let defs: Vec<CommandDef> = all.iter().map(|(_, d)| d.clone()).collect();
    let p = project(&manifest_of(&defs))
        .unwrap_or_else(|e| panic!("surface projection refused the declared commands: {e}"));
    let mut checked = 0;
    for (krate, d) in &all {
        let id = format!("{}@{}", d.id, d.major);
        let c = p.commands.iter().find(|c| c.command_id.as_str() == id).unwrap_or_else(|| panic!("{id} missing"));
        let surface = match c.mcp_projection {
            McpProjection::Exposed | McpProjection::Named => Declared::Exposed,
            McpProjection::RequestOnly => Declared::RequestOnly,
            McpProjection::None => Declared::Never,
        };
        if d.exposure.contains(&Surface::Mcp) {
            assert_eq!(surface, mcp_projection(d), "{id} ({krate})");
            checked += 1;
        } else {
            assert!(surface <= d.effective_projection(), "{id} projects looser than it declares");
        }
    }
    assert!(checked >= 20, "{checked}");
    for k in ["fid-bus (egress)", "fid-rdl", "fid-gdt", "fid-pkg", "fid-report (bind)", "fid-io-reg"] {
        assert!(all.iter().any(|(c, _)| c == k), "{k} is missing from the walk");
    }
    // The import commands (IO.REG.ENV.IMPORT) project: their domain `import` is a Python
    // keyword, escaped to module `fiducial.import_` (AUTO.SURF.PROJ REQ-004).
    for id in ["import.file@1", "import.fid_test_points@1"] {
        let c = p.commands.iter().find(|c| c.command_id.as_str() == id).unwrap_or_else(|| panic!("{id} missing"));
        assert_eq!(c.py_module, "fiducial.import_", "{id}");
        assert_eq!(c.cli_path[1], "import", "{id}");
    }
}

// ------------------------------------------------------------------ what a client is told (D-072)
//
// What a client is told that a command does is true, for every command of the workspace
// (REQ-AUTO.SURF.PROJ-010). A hint that understates an effect is the worst fault here, so the
// expected answer is worked out again from the registry definitions, not from the projection.

/// Every declared command with its surface projection.
fn all() -> Vec<(CommandDef, SurfaceProjection)> {
    let defs: Vec<CommandDef> = test_support::all_defs().unwrap().into_iter().map(|(_, d)| d).collect();
    let surface = project(&manifest_of(&defs)).unwrap();
    assert_eq!(defs.len(), surface.commands.len());
    assert!(defs.len() > 300, "only {} commands", defs.len());
    defs.into_iter()
        .map(|d| {
            let id = format!("{}@{}", d.id, d.major);
            let sp = surface.commands.iter().find(|c| c.command_id.as_str() == id).unwrap().clone();
            (d, sp)
        })
        .collect()
}

#[test]
fn no_hint_understates_what_a_command_does() {
    for (d, sp) in all() {
        let id = format!("{}@{}", d.id, d.major);
        let h = sp.hints;
        let trace = LEAVES_A_TRACE.contains(&id.as_str());
        let changes = !matches!(d.side_effect, C::R0 | C::R1)
            || !d.effects.is_empty()
            || d.all_it_does().contains(&Does::WriteFiles)
            || trace;
        assert_eq!(h.read_only, !changes, "{id}: read only");
        assert!(!(h.read_only && h.destructive), "{id}: both read only and destructive");
        let outside =
            d.all_it_does().contains(&Does::LeavesComputer) || matches!(d.side_effect, C::X1 | C::D1 | C::I1 | C::M1);
        assert_eq!(h.open_world, outside, "{id}: leaves the computer");
        // Only what the journal brings back, or what adds, takes nothing away: never a file, never a controlled record
        // or a setting, and nothing that left the computer.
        let kept = d.undo == Undo::HeadMove || is_additive(&id) || TAKES_BACK.contains(&id.as_str());
        let harmless =
            matches!(d.side_effect, C::W1 | C::W2) && !d.all_it_does().contains(&Does::WriteFiles) && !outside && kept;
        assert_eq!(h.destructive, changes && !harmless && !trace, "{id}: destructive");
    }
}

/// What a command declares in `does` counts, whatever its class and its lists say.
#[test]
fn what_a_command_declares_to_do_makes_its_hints_stronger() {
    let defs: Vec<CommandDef> = all().into_iter().map(|(d, _)| d).collect();
    let hints = |id: &str, does: &[Does]| {
        let mut d = defs.iter().find(|d| d.id == id).unwrap().clone();
        d.does = d.all_it_does().into_iter().chain(does.iter().copied()).collect();
        let h = project(&manifest_of(&[d])).unwrap().commands[0].hints;
        (h.read_only, h.destructive, h.open_world)
    };
    let (adds, reads) = ("project.create_group", "project.list_elements");
    assert_eq!((hints(adds, &[]), hints(reads, &[])), ((false, false, false), (true, false, false)));
    assert_eq!(hints(reads, &[Does::ReadFiles]), (true, false, false));
    assert_eq!(hints(adds, &[Does::WriteFiles]), (false, true, false));
    assert_eq!(hints(reads, &[Does::ReadFiles, Does::WriteFiles]), (false, true, false));
    assert_eq!(hints(reads, &[Does::LeavesComputer]), (true, false, true));
}

/// Undo and redo take back each other, so they are the only ones of the journal on their list.
#[test]
fn what_takes_back_exists_and_declares_no_undo_of_its_own() {
    let all = all();
    for id in TAKES_BACK {
        let (d, sp) = all.iter().find(|(_, sp)| sp.command_id.as_str() == *id).unwrap();
        assert_eq!((d.side_effect, d.undo), (C::W2, Undo::NotUndoable), "{id}");
        assert!(!sp.hints.destructive && !sp.hints.read_only, "{id}");
    }
}

/// The list of commands that only add something holds commands that exist, that change a working
/// document and no file, and that no word of their name says to take away or replace something.
#[test]
fn commands_that_only_add_are_of_the_kind_that_can() {
    let all = all();
    for id in LEAVES_A_TRACE {
        let found = all.iter().find(|(_, sp)| sp.command_id.as_str() == *id);
        let (d, _) = found.unwrap_or_else(|| panic!("{id} does not exist"));
        assert!(matches!(d.side_effect, C::R0 | C::R1), "{id} has a writing class now; take it off the list");
    }
    let sorted = ADDITIVE.windows(2).all(|w| w[0] < w[1]);
    assert!(sorted, "ADDITIVE is not in byte order, so the lookup would miss some");
    for id in ADDITIVE {
        let (d, sp) =
            all.iter().find(|(_, sp)| sp.command_id.as_str() == *id).unwrap_or_else(|| panic!("{id} does not exist"));
        assert!(matches!(d.side_effect, C::W1 | C::W2), "{id}");
        assert!(d.fs_effect != FsEffect::WriteRoot && d.network == Network::None, "{id}");
        assert!(!sp.hints.destructive && !sp.hints.read_only, "{id}");
        let taking = [
            "adopt",
            "apply",
            "assign",
            "cancel",
            "change",
            "delete",
            "deprecate",
            "edit",
            "exclude",
            "hide",
            "move",
            "promote",
            "reject",
            "release",
            "remove",
            "rename",
            "replace",
            "reset",
            "set",
            "supersede",
            "undo",
            "void",
            "withdraw",
        ];
        let verb = d.id.split(['.', '_']).nth(1).unwrap_or_default().to_string();
        assert!(!taking.contains(&verb.as_str()), "{id} says {verb}");
    }
}

/// D-072: no command is closed because of its class, `human_only` or a `request_only` declaration.
/// Closed are motion, signatures and what the administrator of the computer decides.
#[test]
fn only_motion_signatures_and_the_administrator_are_closed_to_an_agent() {
    let mut never = Vec::new();
    for (d, sp) in all() {
        let id = format!("{}@{}", d.id, d.major);
        let on_mcp = sp.exposure.iter().any(|s| s == "mcp");
        let seen = on_mcp && sp.mcp_projection != McpProjection::None;
        assert_eq!(seen, mcp_projection(&d) == Declared::Exposed, "{id}: surface and bus differ");
        assert_ne!(sp.mcp_projection, McpProjection::RequestOnly, "{id}");
        let closed = matches!(d.side_effect, C::M1 | C::S1) || is_reserved_command(&d.id, d.major);
        assert!(!(closed && seen), "{id} is open to an agent");
        // Neither the command line nor MCP offers what is reserved, and hides nothing else.
        assert_eq!(is_root_config(&sp), is_reserved_command(&d.id, d.major), "{id}");
        if d.mcp_projection == Declared::Never {
            never.push(id);
        }
    }
    // Every command that declares `never`, and so stays away from agents, with the reason. A new
    // one, or an administrator's command that is not in `RESERVED_COMMANDS`, needs a look here.
    let stays_closed: Vec<String> = RESERVED_COMMANDS.iter().map(|(id, major)| format!("{id}@{major}")).collect();
    let stays_closed: Vec<&str> = stays_closed.iter().map(String::as_str).collect();
    // They were reserved for a person, D-072 opens them, and the change of their handlers does it.
    let to_be_opened = ["sign.set_profile@1"];
    // Not for want of trust: the session holds one project, the bus or a run writes them itself, or
    // they work on a catalogue outside of any project.
    let no_use_on_mcp = [
        // A host attaches them itself, to the recording of a person.
        "capture.attach_segment@1",
        "capture.attach_track_segment@1",
        // Closed until a run can go on while the client asks for other things (AUTO.RUN).
        "program.resume_batch@1",
        "program.run@1",
        "program.run_batch@1",
        "project.close_project@1",
        "project.create_project@1",
        "project.finalise_run@1",
        "project.list_projects@1",
        "project.record_batch_run@1",
        "project.save_project_as@1",
        "stats.query_results@1",
        "stats.register_catalog@1",
        "stats.reindex_catalog@1",
        "stats.save_query_catalog@1",
        "stats.unregister_catalog@1",
    ];
    never.sort();
    let mut want = [&stays_closed[..], &to_be_opened[..], &no_use_on_mcp[..]].concat();
    want.sort_unstable();
    assert_eq!(never, want);
}
