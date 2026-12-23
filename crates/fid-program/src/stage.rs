//! The stage of a run (decision D-099): which commands keep to it, and what a program says about
//! the stage it was recorded in.
//!
//! A run has a stage of its own, which is the active one. A command that reads or changes other
//! stages, or collects over the whole project, would bring in what the recorded part left there. So
//! a program may not hold it, or only in the form that keeps to the active stage ([`unbound`]).

use crate::fmt::{Arg, Opaque, Program, StepKind, Uuid7};
use fid_canon::CValue;
use std::collections::BTreeSet;

/// See [`unbound`]: the code of `program.check@1` and of a run that would send such a command.
pub const NOT_STAGE_BOUND: &str = "not_stage_bound";
/// A step writes into a stage that is not the run's own.
pub const STAGE_READ_ONLY: &str = "stage_read_only";
/// The `meta` key of the stage the steps were recorded in.
pub const RECORDED_STAGE: &str = "recorded_stage";
/// What a command calls the stage in use.
pub const ACTIVE: &str = "active";

/// The commands that change which stages there are or which one is active.
pub const STAGE_COMMANDS: [&str; 4] =
    ["project.add_stage", "project.remove_stage", "project.reorder_stages", "project.set_active_stage"];

/// Commands that have no form that keeps to the active stage.
const NEVER: [&str; 152] = [
    "accept.evaluate_gate",
    "accept.show_study",
    "agent.attach_brief",
    "agent.compute_impact",
    "agent.show_brief",
    "align.adopt_alignment",
    "align.list_alignments",
    "align.list_frames",
    "align.recall_alignment",
    "align.save_alignment",
    "capture.attach_segment",
    "capture.attach_track_segment",
    "capture.export_media",
    "capture.get_recording_status",
    "capture.render_animation",
    "capture.start_recording",
    "capture.stop_recording",
    "capture.take_screenshot",
    "capture.verify_media",
    "cloud.group_clouds",
    "cloud.merge_clouds",
    "cloud.register_pair",
    "cloud.split_cloud",
    "compare.edge_trim",
    "compare.extreme_search",
    "compare.point_add_label",
    "compare.point_add_labels_extremes",
    "compare.section_compare",
    "compare.section_create",
    "compare.section_fit_slice",
    "compare.section_slice_cloud",
    "compare.thickness_material",
    "compare.thickness_stats",
    "compare.thickness_wall",
    "correlate.declare_study",
    "decide.adopt_rule",
    "decide.bind_rule",
    "decide.change_rule",
    "decide.evaluate_rule",
    "decide.explain_decision",
    "decide.set_default_rule",
    "doctor.run_check",
    "doctor.show_report",
    "mesh.check_defects",
    "mesh.clip_box",
    "mesh.clip_halfspace",
    "mesh.close",
    "mesh.cut_curve",
    "mesh.cut_plane",
    "mesh.cut_selection",
    "mesh.delete_selection",
    "mesh.invert_normals",
    "mesh.isolate_selection",
    "mesh.merge_meshes",
    "mesh.polygonize_scans",
    "mesh.refine",
    "mesh.repair",
    "mesh.select_curvature",
    "mesh.select_on_surface",
    "mesh.select_patch",
    "mesh.select_visible",
    "mesh.thin",
    "migrate.generate_coverage",
    "project.close_project",
    "project.create_project",
    "project.describe_element",
    "project.list_projects",
    "project.list_stages",
    "project.list_templates",
    "project.open_project",
    "project.save_project_as",
    "rdl.freeze_release",
    "rdl.run_suite",
    "registry.diff_manifests",
    "report.add_balloon",
    "report.add_char_balloon",
    "report.add_drawing_balloon",
    "report.carry_drawing_balloon",
    "report.check_gauge",
    "report.enter_reading",
    "report.enter_series_reading",
    "report.exclude_result",
    "report.export_balloon_pack",
    "report.generate_ppap",
    "report.include_result",
    "report.list_balloon",
    "report.list_drawing_balloon",
    "report.list_excluded_results",
    "report.list_reading",
    "report.move_balloon",
    "report.propose_balloons",
    "report.relink_balloon",
    "report.remove_balloon",
    "report.renumber_balloon",
    "report.set_chart_block",
    "report.set_drawing_balloon",
    "report.set_size_drawing_balloon",
    "report.set_view_block",
    "report.void_reading",
    "request.list_requests",
    "request.reject_request",
    "request.withdraw_request",
    "stats.build_chart",
    "stats.build_control_chart",
    "stats.compare_parts",
    "stats.compare_reference",
    "stats.compute_capability",
    "stats.compute_dataset",
    "stats.compute_limits",
    "stats.compute_summary",
    "stats.exclude_dataset",
    "stats.freeze_limits",
    "stats.import_history",
    "stats.list_dashboard",
    "stats.list_dataset",
    "stats.open_dashboard",
    "stats.query_results",
    "stats.register_catalog",
    "stats.reinclude_dataset",
    "stats.reindex_catalog",
    "stats.save_dashboard",
    "stats.save_dataset",
    "stats.save_query_catalog",
    "stats.step_dataset",
    "stats.unfreeze_limits",
    "stats.unregister_catalog",
    "unc.add_instrument",
    "unc.adopt_model",
    "unc.compare_methods",
    "unc.create_model",
    "unc.derive_instrument_model",
    "unc.explain_result",
    "unc.import_instrument",
    "unc.import_instrument_model",
    "unc.list_instrument",
    "unc.propagate_auto",
    "unc.propagate_commit",
    "unc.retire_instrument",
    "unc.show_instrument",
    "unc.show_statement",
    "unc.update_instrument",
    "unc.validate_model",
    "view.highlight",
    "view.list_proposals",
    "view.list_views",
    "view.pick_point",
    "view.reject_proposal",
    "view.resolve_lasso",
    "view.set_clip",
    "view.set_transparency",
    "view.set_visibility",
    "view.show_proposal",
];

/// Commands that keep to the active stage in one form.
pub const CONDITIONAL: [&str; 24] = [
    "align.delete_alignment@1",
    "align.run_bestfit@1",
    "align.run_pick_pairs@1",
    "align.run_point_pairs@1",
    "align.run_prealign@1",
    "align.run_rps@1",
    "compare.surface_cad@1",
    "export.results_aqdef@1",
    "export.results_piweb@1",
    "import.results_csv@1",
    "mesh.fill_hole@1",
    "migrate.check_form_map@1",
    "migrate.fill_form@1",
    "project.list_elements@1",
    "report.apply_template@1",
    "report.create_report@1",
    "report.export_csv@1",
    "report.export_html@1",
    "report.export_pdf@1",
    "report.export_spreadsheet@1",
    "report.generate_report@1",
    "report.save_style@1",
    "report.set_block_style@1",
    "report.show_template@1",
];

/// Commands that work in the active stage, or only on what their arguments name: somebody has read the
/// handler of each. A command in none of these lists is refused ([`is_known`]), so whoever wires one
/// says first where it belongs.
pub const ALLOWED: [&str; 168] = [
    "accept.check_fixes@1",
    "accept.import_timing@1",
    "align.compare_alignments@1",
    "align.create_frame@1",
    "align.create_group@1",
    "align.edit_group@1",
    "align.get_alignment@1",
    "align.get_diagnostics@1",
    "align.get_residuals@1",
    "align.run_321@1",
    "align.run_321_iterative@1",
    "align.run_bestfit_features@1",
    "align.run_elements@1",
    "align.run_rps_vector@1",
    "align.set_active@1",
    "align.set_matrix@1",
    "align.set_parent@1",
    "cloud.estimate_normals@1",
    "cloud.orient_normals@1",
    "cloud.register_global@1",
    "cloud.remove_outliers@1",
    "cloud.subsample_count@1",
    "cloud.subsample_curvature@1",
    "cloud.subsample_grid@1",
    "cloud.subsample_random@1",
    "compare.surface_actual@1",
    "compare.surface_bin@1",
    "compare.surface_preview@1",
    "construct.auto_from_cad@1",
    "construct.bisect_elements@1",
    "construct.build_circle@1",
    "construct.build_cone@1",
    "construct.build_cylinder@1",
    "construct.build_line@1",
    "construct.build_plane@1",
    "construct.build_point@1",
    "construct.build_rectangle@1",
    "construct.build_slot@1",
    "construct.build_sphere@1",
    "construct.create_system_element@1",
    "construct.fit_centres@1",
    "construct.intersect_elements@1",
    "construct.make_set@1",
    "construct.midpoint_elements@1",
    "construct.offset_element@1",
    "construct.project_element@1",
    "construct.relate_elements@1",
    "construct.symmetry_elements@1",
    "decide.list_rule@1",
    "export.cad_step@1",
    "export.mesh_3mf@1",
    "export.qif_json@1",
    "expr.evaluate_formula@1",
    "fit.ls_circle2@1",
    "fit.ls_circle3@1",
    "fit.ls_cone@1",
    "fit.ls_cylinder@1",
    "fit.ls_ellipse@1",
    "fit.ls_line2@1",
    "fit.ls_line3@1",
    "fit.ls_plane@1",
    "fit.ls_point@1",
    "fit.ls_rectangle@1",
    "fit.ls_slot@1",
    "fit.ls_sphere@1",
    "fit.mc_circle2@1",
    "fit.mc_cylinder@1",
    "fit.mc_sphere@1",
    "fit.mi_circle2@1",
    "fit.mi_cylinder@1",
    "fit.mi_sphere@1",
    "fit.mz_circle2@1",
    "fit.mz_cylinder@1",
    "fit.mz_line2@1",
    "fit.mz_line3@1",
    "fit.mz_plane@1",
    "fit.mz_sphere@1",
    "fit.reject_outliers@1",
    "fit.tan_cylinder@1",
    "fit.tan_line2@1",
    "fit.tan_plane@1",
    "geo.assign_group@1",
    "geo.assign_layer@1",
    "geo.build_lod@1",
    "geo.convert_chunks@1",
    "geo.create_group@1",
    "geo.create_layer@1",
    "geo.create_point_set@1",
    "geo.delete_group@1",
    "geo.delete_layer@1",
    "geo.describe_body@1",
    "geo.evaluate_curve@1",
    "geo.evaluate_surface@1",
    "geo.extract_nominal@1",
    "geo.hide_layer@1",
    "geo.invert_point@1",
    "geo.project_points@1",
    "geo.rename_group@1",
    "geo.rename_layer@1",
    "geo.show_layer@1",
    "geo.validate_body@1",
    "geo.verify_chunks@1",
    "import.mesh_3mf@1",
    "import.qif_json@1",
    "import.results_aqdef@1",
    "import.results_dmis@1",
    "import.score_fidelity@1",
    "mesh.fill_holes@1",
    "mesh.polygonize_cloud@1",
    "mesh.remove_noise@1",
    "mesh.remove_spikes@1",
    "mesh.smooth@1",
    "migrate.adopt_form_map@1",
    "migrate.check_source@1",
    "migrate.import_form@1",
    "migrate.list_sources@1",
    "project.create_group@1",
    "project.create_part@1",
    "project.create_plan@1",
    "project.create_revision@1",
    "project.move_element@1",
    "project.rename_element@1",
    "project.set_visibility@1",
    "project.show_value@1",
    "rdl.check_suite@1",
    "rdl.list_dataset@1",
    "rdl.list_suite@1",
    "rdl.run_selftest@1",
    "rdl.show_dataset@1",
    "rdl.show_release@1",
    "registry.describe_command@1",
    "registry.list_commands@1",
    "registry.show_manifest@1",
    "report.add_block@1",
    "report.add_page@1",
    "report.align_block_layout@1",
    "report.apply_style@1",
    "report.create_ppap@1",
    "report.group_block_layout@1",
    "report.list_template@1",
    "report.move_block_layout@1",
    "report.order_block_layout@1",
    "report.remove_block@1",
    "report.remove_page@1",
    "report.save_template@1",
    "report.set_break_block_layout@1",
    "report.set_header_ppap@1",
    "report.set_page_layout@1",
    "report.set_style@1",
    "report.show_page_layout@1",
    "report.show_report@1",
    "report.show_style@1",
    "unc.bind_instrument_model@1",
    "unc.bind_model@1",
    "unc.declare_uncertainty@1",
    "unc.derive_circle_model@1",
    "unc.list_contributor@1",
    "unc.propagate_lpu@1",
    "unc.propagate_mcm@1",
    "unc.show_contributor@1",
    "unc.show_instrument_model@1",
    "unc.show_model@1",
    "view.delete_view@1",
    "view.rename_view@1",
    "view.restore_view@1",
    "view.save_view@1",
    "view.set_colormap@1",
    "view.set_viewports@1",
];

/// Whether somebody has looked at `command` and put it into one of the lists here. The check of a host
/// and the host of a run refuse any other command.
///
/// `command` is `<name>@<major>`: another major is another handler, which has to be read again. What no
/// program holds is so in every major.
pub fn is_known(command: &str) -> bool {
    let name = command.split('@').next().unwrap_or_default();
    [&STAGE_COMMANDS[..], &NEVER].iter().any(|list| list.contains(&name))
        || [&CONDITIONAL[..], &ALLOWED].iter().any(|list| list.contains(&command))
}

/// An argument as far as it is known.
#[derive(Debug, Clone, Copy)]
pub enum Given<'a> {
    Missing,
    /// An expression: the run looks at its value.
    Later,
    Value(&'a CValue),
}

/// The parameters of `align.run_bestfit` that count the measured points.
const COUNTED: [&str; 2] = ["measured_selection", "weights"];
const COUNTS: &str = "it counts the points of one part, and another part has others in these places";

/// Whether something measured is named by its place in an element: `"measured": {"index": ..}`, or `set`.
fn by_index(v: &CValue) -> bool {
    match v {
        CValue::Obj(o) => o.iter().any(|(k, v)| {
            k == "measured"
                && matches!(v, CValue::Obj(point) if ["index", "set"].iter().any(|k| point.contains_key(*k)))
                || by_index(v)
        }),
        CValue::Arr(items) => items.iter().any(by_index),
        _ => false,
    }
}

/// Whether no program may run the command `id`, given without its major version.
pub fn is_never(id: &str) -> bool {
    NEVER.contains(&id)
}

/// Commands that change only what a window shows. A person clicks them while recording; they are no step.
pub const VIEW_ONLY: [&str; 3] = ["view.set_clip", "view.set_transparency", "view.set_visibility"];

/// Why `command` with these arguments does not keep to the active stage; `None` when it does, or
/// when an expression decides it. Of a command that nobody has looked at it knows nothing
/// ([`is_known`]).
pub fn unbound<'a>(command: &str, arg: &dyn Fn(&str) -> Given<'a>) -> Option<&'static str> {
    if STAGE_COMMANDS.contains(&command) {
        return Some("a run does not change the stages");
    }
    if NEVER.contains(&command) {
        return Some("it works on the whole project or outside it, or may answer for another part");
    }
    let is = |name: &str, want: &str| match arg(name) {
        Given::Missing => false,
        Given::Later => true,
        Given::Value(v) => matches!(v, CValue::Str(s) if s == want),
    };
    let range = |name: &str| matches!(arg(name), Given::Value(CValue::Str(s)) if s.contains(".."));
    let for_one_file = |name: &str| matches!(arg(name), Given::Value(CValue::Str(s)) if s.split(',').any(|pair| pair.trim().starts_with("file=")));
    let counted = |name: &str| matches!(arg(name), Given::Value(v) if by_index(v));
    let missing = |name: &str| matches!(arg(name), Given::Missing | Given::Value(CValue::Null));
    let set = |name: &str| matches!(arg(name), Given::Value(CValue::Bool(true)));
    match command {
        "export.results_aqdef" | "export.results_piweb" if range("stages") => Some("stages names one stage, no range"),
        // It would store nothing and still succeed.
        "import.results_csv" if ["map", "builtin_map", "reading"].iter().all(|p| missing(p)) => {
            Some("without a map or a reading it only shows how it reads the table")
        }
        "import.results_csv" if for_one_file("reading") => {
            Some("the reading is for the file of one part; take file= out of it")
        }
        "report.create_report" if !missing("template") => Some("use report.apply_template with a version"),
        "migrate.check_form_map" | "migrate.fill_form" if !is("run", ACTIVE) => Some("run must be active"),
        "project.list_elements" if !is("state", "current") => Some("state must be current"),
        "report.apply_template" | "report.show_template" if missing("version") => Some("version must be given"),
        "report.export_csv" | "report.export_html" | "report.export_pdf" | "report.export_spreadsheet" => {
            let digest = |v: &CValue| matches!(v, CValue::Str(s) if s.starts_with("sha256:"));
            if matches!(arg("resolved"), Given::Value(v) if digest(v)) {
                Some("resolved must be the ID of a report: a digest is the report of one part")
            } else if set("overwrite") {
                Some("a run never replaces a file, so overwrite must not be set")
            } else if set("preview") {
                Some("preview writes no file, so the run would end without the report")
            } else {
                None
            }
        }
        "report.generate_report" if ["head", "runs", "stages"].iter().any(|p| !missing(p)) => {
            Some("a report in a run shows the part of the run, so head, runs and stages must not be given")
        }
        "report.save_style" | "report.set_block_style" if missing("report") => Some("report must be given"),
        "align.run_bestfit" if COUNTED.iter().any(|p| !missing(p)) => Some(COUNTS),
        "align.run_prealign" if !missing("roi") => Some(COUNTS),
        "align.run_prealign" if !missing("candidate_index") => {
            Some("candidate_index is the rank of a pose that was right for the recorded part")
        }
        "align.run_pick_pairs" | "align.run_point_pairs" if counted("pairs") => Some(COUNTS),
        "align.run_rps" if counted("points") => Some(COUNTS),
        "mesh.fill_hole" if !missing("loop_id") => Some("loop_id counts the holes of one part, and another has others"),
        // Without it, the active alignment places the part, and that may be the recorded part's.
        "compare.surface_cad" if missing("alignment") => Some("alignment must be given"),
        "align.delete_alignment" if !is("mode", "reject") && !missing("mode") => Some("mode must be reject"),
        _ => None,
    }
}

/// The stage a program's steps were recorded in. Where a step names it, a run sends its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedStage {
    pub id: String,
    pub label: String,
}

impl RecordedStage {
    /// Reads `meta.recorded_stage` strictly.
    pub fn read(meta: &Opaque) -> Result<Option<RecordedStage>, &'static str> {
        const BAD: &str = "meta.recorded_stage is malformed";
        let Some(v) = meta.get(RECORDED_STAGE) else { return Ok(None) };
        let CValue::Obj(o) = v else { return Err(BAD) };
        match (o.len(), o.get("id"), o.get("label")) {
            (2, Some(CValue::Str(id)), Some(CValue::Str(label)))
                if crate::interp::links::is_identity(id) && !label.is_empty() =>
            {
                Ok(Some(RecordedStage { id: id.clone(), label: label.clone() }))
            }
            _ => Err(BAD),
        }
    }

    pub fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        crate::interp::call::obj([("id", text(&self.id)), ("label", text(&self.label))])
    }

    /// Whether `text` names this stage.
    pub fn is(&self, text: &str) -> bool {
        text == self.id || text == self.label
    }
}

/// Whether argument `name` names a stage.
pub fn is_stage_arg(name: &str) -> bool {
    ["stage", "stages"].contains(&name)
}

/// The stage arguments that an expression computes, by step. Only there can a run send a stage that
/// its caller named.
pub fn computed_stages(program: &Program) -> BTreeSet<(Uuid7, String)> {
    let mut out = BTreeSet::new();
    crate::check::each_step(program, &mut |s| {
        if let StepKind::Invoke { args, .. } = &s.kind {
            let computed = args.iter().filter(|(name, a)| is_stage_arg(name) && matches!(a, Arg::Expr(_)));
            out.extend(computed.map(|(name, _)| (s.step_id, name.clone())));
        }
    });
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_command_keeps_to_the_active_stage_or_is_refused() {
        let text = |s: &str| CValue::Str(s.to_owned());
        let is = |command: &str, name: &str, v: Option<&str>| {
            let v = v.map(text);
            let arg = |n: &str| match &v {
                Some(v) if n == name => Given::Value(v),
                _ => Given::Missing,
            };
            unbound(command, &arg).is_none()
        };
        for command in STAGE_COMMANDS.iter().chain(&NEVER) {
            assert!(!is(command, "stage", Some(ACTIVE)), "{command}");
        }
        for (command, name, good, bad) in [
            ("export.results_aqdef", "stages", "active", Some("a..b")),
            ("export.results_piweb", "stages", "active", Some("a..b")),
            ("migrate.fill_form", "run", "active", Some("0190aaaa-0000-7000-8000-000000000001")),
            ("migrate.check_form_map", "run", "active", None),
            ("project.list_elements", "state", "current", Some("outdated")),
            ("project.list_elements", "state", "current", None),
            ("compare.surface_cad", "alignment", "none", None),
            ("report.save_style", "report", "r", None),
            ("report.apply_template", "version", "2", None),
            ("report.show_template", "version", "2", None),
            ("report.set_block_style", "report", "r", None),
            ("report.export_pdf", "resolved", "r", Some("sha256:00")),
            ("report.export_csv", "resolved", "r", Some("sha256:00")),
            ("align.delete_alignment", "mode", "reject", Some("cascade")),
            ("align.delete_alignment", "mode", "reject", Some("re_parent")),
        ] {
            assert!(is(command, name, Some(good)) && !is(command, name, bad), "{command} {bad:?}");
            assert!(unbound(command, &|_: &str| Given::Later).is_none(), "{command}: the run decides");
        }
        // A report shows the part of the run, and no run replaces the report of an earlier one.
        for (command, name) in [
            ("report.export_html", "overwrite"),
            ("report.export_spreadsheet", "preview"),
            ("report.generate_report", "stages"),
            ("report.generate_report", "head"),
        ] {
            let yes = CValue::Bool(true);
            let is = |v: Option<&'static str>| {
                unbound(command, &|n: &str| if v == Some(n) { Given::Value(&yes) } else { Given::Missing })
            };
            assert!(is(Some(name)).is_some() && is(None).is_none(), "{command} {name}");
        }
        assert!(is("align.delete_alignment", "mode", None) && is("fit.ls_plane", "element", None));
    }

    /// An alignment that counts the points of the recorded part, or takes the pose that was right for it,
    /// may be wrong for the next one and look right.
    #[test]
    fn an_alignment_does_not_count_the_points_of_one_part() {
        let bound = |command: &str, name: &str, v: &str| {
            let v = fid_canon::parse(v.as_bytes()).unwrap();
            unbound(command, &|n| if n == name { Given::Value(&v) } else { Given::Missing }).is_none()
        };
        for (command, name, v) in [
            ("align.run_bestfit", "measured_selection", "[1,2]"),
            ("align.run_bestfit", "weights", "[1,2]"),
            ("align.run_prealign", "roi", "[1]"),
            ("mesh.fill_hole", "loop_id", "0"),
            ("align.run_prealign", "candidate_index", "1"),
            ("align.run_pick_pairs", "pairs", r#"[{"measured":{"element":"A","index":0},"reference":[0,0,0]}]"#),
            ("align.run_point_pairs", "pairs", r#"[{"measured":{"element":"A","set":[0]},"reference":[0,0,0]}]"#),
            ("align.run_rps", "points", r#"[{"measured":{"element":"A","index":0},"nominal":[0,0,0]}]"#),
        ] {
            assert!(!bound(command, name, v), "{command} {name}");
        }
        for (command, name, v) in [
            ("align.run_bestfit", "reference_selection", "[1]"),
            ("align.run_prealign", "seed", "1"),
            (
                "align.run_point_pairs",
                "pairs",
                r#"[{"measured":{"element":"A"},"reference":{"element":"N","index":0}}]"#,
            ),
        ] {
            assert!(bound(command, name, v), "{command} {name}");
        }
    }
}

#[cfg(test)]
mod results_tables {
    use super::*;

    #[test]
    fn a_table_that_nobody_described_is_no_step_of_a_program() {
        let of = |args: &[(&str, &str)]| {
            let args: Vec<(String, CValue)> =
                args.iter().map(|(k, v)| ((*k).to_owned(), CValue::Str((*v).to_owned()))).collect();
            let why = |name: &str| match args.iter().find(|(k, _)| k == name) {
                Some((_, v)) => Given::Value(v),
                None => Given::Missing,
            };
            unbound("import.results_csv", &why).is_some()
        };
        assert!(of(&[("source", "root:in/a.csv")]));
        assert!(of(&[("reading", "file=0123456789abcdef,headings=0123456789abcdef,actual=1")]));
        assert!(!of(&[("reading", "headings=0123456789abcdef,separator=comma,actual=1,id=2")]));
        assert!(!of(&[("map", "root:in/map.json")]) && !of(&[("builtin_map", "fid.results.long@1")]));
        assert!(unbound("import.results_csv", &|_| Given::Later).is_none());
    }
}
