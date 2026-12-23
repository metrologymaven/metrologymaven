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
const NEVER: [&str; 107] = [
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
    "correlate.declare_study",
    "decide.adopt_rule",
    "decide.bind_rule",
    "decide.change_rule",
    "decide.set_default_rule",
    "device.show_devices",
    "doctor.run_check",
    "doctor.show_report",
    "fit.select_points",
    "gdt.adopt_rules",
    "gdt.edit_characteristic",
    "gdt.list_characteristics",
    "gdt.list_results",
    "gdt.set_governing_spec",
    "gdt.set_plan_spec",
    "geo.create_selection",
    "geo.reevaluate_selection",
    "geo.resolve_selection",
    "geo.set_transform",
    "import.list_files",
    "job.cancel_job",
    "job.list_jobs",
    "job.show_status",
    "job.wait_job",
    "project.close_project",
    "project.create_project",
    "project.delete_element",
    "project.describe_element",
    "project.list_projects",
    "project.list_stages",
    "project.list_templates",
    "project.open_project",
    "project.save_project_as",
    "project.set_metadata",
    "project.set_recompute_mode",
    "project.show_dependencies",
    "project.show_uses",
    "rdl.freeze_release",
    "rdl.run_suite",
    "registry.diff_manifests",
    "report.exclude_result",
    "report.generate_ppap",
    "report.include_result",
    "request.approve_request",
    "request.file_request",
    "request.list_requests",
    "request.reject_request",
    "request.withdraw_request",
    "settings.add_folder",
    "settings.list_folders",
    "settings.list_values",
    "settings.remove_folder",
    "settings.reset_value",
    "settings.set_admin_value",
    "settings.set_telemetry_consent",
    "settings.set_value",
    "settings.show_privacy",
    "sign.export_package",
    "sign.list_meanings",
    "sign.set_profile",
    "sign.show_profile",
    "stats.query_results",
    "stats.register_catalog",
    "stats.reindex_catalog",
    "stats.save_query_catalog",
    "stats.unregister_catalog",
    "unc.adopt_model",
    "unc.create_model",
    "unc.derive_instrument_model",
    "unc.import_instrument_model",
    "unc.show_statement",
    "unc.validate_model",
    "validate.show_record",
    "view.add_label",
    "view.edit_label",
    "view.get_readout",
    "view.highlight",
    "view.layout_labels",
    "view.list_proposals",
    "view.list_views",
    "view.pick_point",
    "view.reject_proposal",
    "view.remove_label",
    "view.resolve_lasso",
    "view.set_clip",
    "view.set_transparency",
    "view.set_visibility",
    "view.show_proposal",
];

/// Commands that keep to the active stage in one form.
pub const CONDITIONAL: [&str; 31] = [
    "align.delete_alignment@1",
    "align.run_bestfit@1",
    "align.run_pick_pairs@1",
    "align.run_point_pairs@1",
    "align.run_prealign@1",
    "align.run_rps@1",
    "check.decide_result@1",
    "check.record_decision@1",
    "cloud.split_cloud@1",
    "compare.point_evaluate@1",
    "compare.surface_cad@1",
    "compare.thickness_create_points@1",
    "construct.infer_feature_type@1",
    "export.results_aqdef@1",
    "export.results_piweb@1",
    "gdt.get_result@1",
    "geo.query_selection@1",
    "mesh.fill_hole@1",
    "mesh.select_patch@1",
    "migrate.check_form_map@1",
    "migrate.fill_form@1",
    "project.list_elements@1",
    "report.apply_template@1",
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
pub const ALLOWED: [&str; 271] = [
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
    "check.eval_angle@1",
    "check.eval_angularity@1",
    "check.eval_caliper@1",
    "check.eval_cylindricity@1",
    "check.eval_deviation@1",
    "check.eval_diameter@1",
    "check.eval_distance@1",
    "check.eval_flatness@1",
    "check.eval_parallelism@1",
    "check.eval_perpendicularity@1",
    "check.eval_position@1",
    "check.eval_radius@1",
    "check.eval_roundness@1",
    "check.eval_scalar@1",
    "check.eval_straightness@1",
    "cloud.estimate_normals@1",
    "cloud.group_clouds@1",
    "cloud.merge_clouds@1",
    "cloud.orient_normals@1",
    "cloud.register_global@1",
    "cloud.register_pair@1",
    "cloud.remove_outliers@1",
    "cloud.subsample_count@1",
    "cloud.subsample_curvature@1",
    "cloud.subsample_grid@1",
    "cloud.subsample_random@1",
    "compare.edge_create_points@1",
    "compare.edge_trim@1",
    "compare.extreme_search@1",
    "compare.point_add_label@1",
    "compare.point_add_labels_extremes@1",
    "compare.point_create@1",
    "compare.section_compare@1",
    "compare.section_create@1",
    "compare.section_fit_slice@1",
    "compare.section_slice_cloud@1",
    "compare.surface_actual@1",
    "compare.surface_bin@1",
    "compare.surface_preview@1",
    "compare.thickness_material@1",
    "compare.thickness_stats@1",
    "compare.thickness_wall@1",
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
    "construct.extract_edge@1",
    "construct.fit_centres@1",
    "construct.intersect_elements@1",
    "construct.make_set@1",
    "construct.midpoint_elements@1",
    "construct.offset_element@1",
    "construct.project_element@1",
    "construct.relate_elements@1",
    "construct.sample_surface_points@1",
    "construct.symmetry_elements@1",
    "decide.evaluate_rule@1",
    "decide.explain_decision@1",
    "decide.list_rule@1",
    "export.cad_step@1",
    "export.cloud_ascii@1",
    "export.cloud_e57@1",
    "export.cloud_las@1",
    "export.list_formats@1",
    "export.mesh_3mf@1",
    "export.mesh_obj@1",
    "export.mesh_ply@1",
    "export.mesh_stl@1",
    "export.qif_json@1",
    "expr.evaluate_formula@1",
    "fit.ls_circle2@1",
    "fit.ls_circle3@1",
    "fit.ls_cone@1",
    "fit.ls_cylinder@1",
    "fit.ls_ellipse@1",
    "fit.ls_line2@1",
    "fit.ls_line3@1",
    "fit.ls_paraboloid@1",
    "fit.ls_plane@1",
    "fit.ls_point@1",
    "fit.ls_polyline@1",
    "fit.ls_rectangle@1",
    "fit.ls_slot@1",
    "fit.ls_sphere@1",
    "fit.ls_spline@1",
    "fit.ls_torus@1",
    "fit.mc_circle2@1",
    "fit.mc_cylinder@1",
    "fit.mc_sphere@1",
    "fit.mi_circle2@1",
    "fit.mi_cylinder@1",
    "fit.mi_sphere@1",
    "fit.mz_circle2@1",
    "fit.mz_cone@1",
    "fit.mz_curve2d@1",
    "fit.mz_cylinder@1",
    "fit.mz_ellipse@1",
    "fit.mz_line2@1",
    "fit.mz_line3@1",
    "fit.mz_plane@1",
    "fit.mz_rectangle@1",
    "fit.mz_slot@1",
    "fit.mz_sphere@1",
    "fit.reject_outliers@1",
    "fit.tan_cylinder@1",
    "fit.tan_line2@1",
    "fit.tan_plane@1",
    "gdt.build_drf@1",
    "gdt.create_characteristic@1",
    "gdt.define_datum@1",
    "gdt.get_dmt_row@1",
    "gdt.get_drf@1",
    "gdt.resolve_chain@1",
    "gdt.show_rules@1",
    "geo.apply_transform@1",
    "geo.assign_group@1",
    "geo.assign_layer@1",
    "geo.build_index@1",
    "geo.build_lod@1",
    "geo.combine_selection@1",
    "geo.convert_chunks@1",
    "geo.convert_units@1",
    "geo.create_frame@1",
    "geo.create_group@1",
    "geo.create_layer@1",
    "geo.create_point_set@1",
    "geo.delete_frame@1",
    "geo.delete_group@1",
    "geo.delete_layer@1",
    "geo.describe_body@1",
    "geo.describe_element@1",
    "geo.describe_selection@1",
    "geo.evaluate_curve@1",
    "geo.evaluate_surface@1",
    "geo.extract_nominal@1",
    "geo.grow_selection@1",
    "geo.hide_layer@1",
    "geo.invert_point@1",
    "geo.project_points@1",
    "geo.query_box@1",
    "geo.query_knn@1",
    "geo.query_radius@1",
    "geo.rename_group@1",
    "geo.rename_layer@1",
    "geo.resolve_transform@1",
    "geo.show_layer@1",
    "geo.validate_body@1",
    "geo.verify_chunks@1",
    "import.cad_step@1",
    "import.cloud_ascii@1",
    "import.cloud_e57@1",
    "import.cloud_las@1",
    "import.cloud_ptx@1",
    "import.file@1",
    "import.list_formats@1",
    "import.mesh_3mf@1",
    "import.mesh_obj@1",
    "import.mesh_ply@1",
    "import.mesh_stl@1",
    "import.qif_json@1",
    "import.results_aqdef@1",
    "import.results_csv@1",
    "import.score_fidelity@1",
    "mesh.check_defects@1",
    "mesh.clip_box@1",
    "mesh.clip_halfspace@1",
    "mesh.close@1",
    "mesh.cut_curve@1",
    "mesh.cut_plane@1",
    "mesh.cut_selection@1",
    "mesh.delete_selection@1",
    "mesh.fill_holes@1",
    "mesh.invert_normals@1",
    "mesh.isolate_selection@1",
    "mesh.merge_meshes@1",
    "mesh.polygonize_cloud@1",
    "mesh.polygonize_scans@1",
    "mesh.refine@1",
    "mesh.remove_noise@1",
    "mesh.remove_spikes@1",
    "mesh.repair@1",
    "mesh.select_curvature@1",
    "mesh.select_on_surface@1",
    "mesh.select_visible@1",
    "mesh.smooth@1",
    "mesh.thin@1",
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
    "report.apply_style@1",
    "report.create_ppap@1",
    "report.create_report@1",
    "report.list_template@1",
    "report.remove_block@1",
    "report.remove_page@1",
    "report.save_template@1",
    "report.set_header_ppap@1",
    "report.set_style@1",
    "report.show_report@1",
    "report.show_style@1",
    "unc.bind_instrument_model@1",
    "unc.bind_model@1",
    "unc.compare_methods@1",
    "unc.compute_stack@1",
    "unc.declare_uncertainty@1",
    "unc.derive_angle_model@1",
    "unc.derive_circle_model@1",
    "unc.derive_cmm_model@1",
    "unc.derive_distance_model@1",
    "unc.derive_place_model@1",
    "unc.explain_result@1",
    "unc.list_contributor@1",
    "unc.propagate_auto@1",
    "unc.propagate_commit@1",
    "unc.propagate_lpu@1",
    "unc.propagate_mcm@1",
    "unc.show_budget@1",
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

/// Whether a query of a selection has the numbers of points or triangles: `"ids": {"ids": [..]}`.
fn by_number(v: &CValue) -> bool {
    match v {
        CValue::Obj(o) => o.iter().any(|(k, v)| {
            k == "ids" && matches!(v, CValue::Arr(all) if all.iter().any(|n| !matches!(n, CValue::Str(_))))
                || by_number(v)
        }),
        CValue::Arr(items) => items.iter().any(by_number),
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
    let counted = |name: &str| matches!(arg(name), Given::Value(v) if by_index(v));
    let missing = |name: &str| matches!(arg(name), Given::Missing | Given::Value(CValue::Null));
    let set = |name: &str| matches!(arg(name), Given::Value(CValue::Bool(true)));
    match command {
        "check.decide_result" | "check.record_decision" | "gdt.get_result"
            if !is("stage", ACTIVE) && !missing("stage") =>
        {
            Some("stage must be active, or left out")
        }
        "export.results_aqdef" | "export.results_piweb" if range("stages") => Some("stages names one stage, no range"),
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
        "construct.infer_feature_type" if !missing("normals") => Some(COUNTS),
        "align.run_bestfit" if COUNTED.iter().any(|p| !missing(p)) => Some(COUNTS),
        "align.run_prealign" if !missing("roi") => Some(COUNTS),
        "align.run_prealign" if !missing("candidate_index") => {
            Some("candidate_index is the rank of a pose that was right for the recorded part")
        }
        "align.run_pick_pairs" | "align.run_point_pairs" if counted("pairs") => Some(COUNTS),
        "align.run_rps" if counted("points") => Some(COUNTS),
        "geo.query_selection" if matches!(arg("query"), Given::Value(v) if by_number(v)) => Some(COUNTS),
        "mesh.fill_hole" if !missing("loop_id") => Some("loop_id counts the holes of one part, and another has others"),
        "mesh.select_patch" if !missing("seed_triangle") => {
            Some("seed_triangle counts the triangles of one part, and another has others")
        }
        "cloud.split_cloud" if is("by", "grid") && !matches!(arg("by"), Given::Later) => {
            Some("the cells of another part are others, and a later step would take them by their place in the list")
        }
        "compare.thickness_create_points" if !missing("indices") => Some(COUNTS),
        "compare.point_evaluate" if !missing("excluded") => Some(COUNTS),
        "compare.point_evaluate" if !missing("actual") && missing("alignment") => Some("alignment must be given"),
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
            ("mesh.select_patch", "seed_triangle", "0"),
            ("cloud.split_cloud", "by", r#""grid""#),
            ("compare.thickness_create_points", "indices", "[0]"),
            ("compare.point_evaluate", "excluded", r#""A:0-3""#),
            ("compare.point_evaluate", "actual", r#""A""#),
            ("align.run_prealign", "candidate_index", "1"),
            ("construct.infer_feature_type", "normals", "[[0,0,1]]"),
            ("align.run_pick_pairs", "pairs", r#"[{"measured":{"element":"A","index":0},"reference":[0,0,0]}]"#),
            ("align.run_point_pairs", "pairs", r#"[{"measured":{"element":"A","set":[0]},"reference":[0,0,0]}]"#),
            ("align.run_rps", "points", r#"[{"measured":{"element":"A","index":0},"nominal":[0,0,0]}]"#),
            ("geo.query_selection", "query", r#"{"v":1,"domain":"points","where":{"not":{"ids":{"ids":[1,2]}}}}"#),
        ] {
            assert!(!bound(command, name, v), "{command} {name}");
        }
        for (command, name, v) in [
            ("align.run_bestfit", "reference_selection", "[1]"),
            ("align.run_prealign", "seed", "1"),
            ("geo.query_selection", "query", r#"{"where":{"face_ids":{"body":"B","ids":["f1"]}}}"#),
            ("cloud.split_cloud", "by", r#""scan""#),
            ("compare.thickness_create_points", "at", "[0,0,0]"),
            ("compare.point_evaluate", "points", r#"["P"]"#),
            ("construct.infer_feature_type", "form_limit", "1"),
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
