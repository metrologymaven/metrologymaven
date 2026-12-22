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
const NEVER: [&str; 39] = [
    "accept.evaluate_gate",
    "accept.show_study",
    "align.list_alignments",
    "align.recall_alignment",
    "align.save_alignment",
    "decide.adopt_rule",
    "decide.bind_rule",
    "decide.change_rule",
    "decide.evaluate_rule",
    "decide.explain_decision",
    "decide.set_default_rule",
    "project.close_project",
    "project.create_project",
    "project.describe_element",
    "project.list_projects",
    "project.list_stages",
    "project.list_templates",
    "project.open_project",
    "project.save_project_as",
    "rdl.freeze_release",
    "report.generate_ppap",
    "stats.query_results",
    "stats.register_catalog",
    "stats.reindex_catalog",
    "stats.save_query_catalog",
    "stats.unregister_catalog",
    "unc.adopt_model",
    "unc.create_model",
    "unc.derive_instrument_model",
    "unc.explain_result",
    "unc.import_instrument_model",
    "unc.show_statement",
    "unc.validate_model",
    "view.highlight",
    "view.list_proposals",
    "view.list_views",
    "view.pick_point",
    "view.resolve_lasso",
    "view.show_proposal",
];

/// Commands that keep to the active stage in one form.
pub const CONDITIONAL: [&str; 16] = [
    "align.delete_alignment",
    "align.run_bestfit",
    "align.run_pick_pairs",
    "align.run_point_pairs",
    "align.run_prealign",
    "align.run_rps",
    "compare.surface_cad",
    "export.results_aqdef",
    "export.results_piweb",
    "migrate.check_form_map",
    "migrate.fill_form",
    "project.list_elements",
    "report.apply_template",
    "report.save_style",
    "report.set_block_style",
    "report.show_template",
];

/// Commands that work in the active stage, or only on what their arguments name: somebody has read the
/// handler of each. A command in none of these lists is refused ([`is_known`]), so whoever wires one
/// says first where it belongs.
pub const ALLOWED: [&str; 161] = [
    "accept.check_fixes",
    "accept.import_timing",
    "align.compare_alignments",
    "align.create_frame",
    "align.create_group",
    "align.edit_group",
    "align.get_alignment",
    "align.get_diagnostics",
    "align.get_residuals",
    "align.run_321",
    "align.run_321_iterative",
    "align.run_bestfit_features",
    "align.run_elements",
    "align.run_rps_vector",
    "align.set_active",
    "align.set_matrix",
    "align.set_parent",
    "cloud.estimate_normals",
    "cloud.orient_normals",
    "cloud.register_global",
    "cloud.remove_outliers",
    "cloud.subsample_count",
    "cloud.subsample_curvature",
    "cloud.subsample_grid",
    "cloud.subsample_random",
    "compare.surface_actual",
    "compare.surface_bin",
    "compare.surface_preview",
    "construct.auto_from_cad",
    "construct.bisect_elements",
    "construct.build_circle",
    "construct.build_cone",
    "construct.build_cylinder",
    "construct.build_line",
    "construct.build_plane",
    "construct.build_point",
    "construct.build_rectangle",
    "construct.build_slot",
    "construct.build_sphere",
    "construct.create_system_element",
    "construct.fit_centres",
    "construct.intersect_elements",
    "construct.make_set",
    "construct.midpoint_elements",
    "construct.offset_element",
    "construct.project_element",
    "construct.relate_elements",
    "construct.symmetry_elements",
    "correlate.declare_study",
    "decide.list_rule",
    "export.cad_step",
    "export.mesh_3mf",
    "export.qif_json",
    "expr.evaluate_formula",
    "fit.ls_circle2",
    "fit.ls_circle3",
    "fit.ls_cone",
    "fit.ls_cylinder",
    "fit.ls_ellipse",
    "fit.ls_line2",
    "fit.ls_line3",
    "fit.ls_plane",
    "fit.ls_point",
    "fit.ls_rectangle",
    "fit.ls_slot",
    "fit.ls_sphere",
    "fit.mc_circle2",
    "fit.mc_cylinder",
    "fit.mc_sphere",
    "fit.mi_circle2",
    "fit.mi_cylinder",
    "fit.mi_sphere",
    "fit.mz_circle2",
    "fit.mz_cylinder",
    "fit.mz_line2",
    "fit.mz_line3",
    "fit.mz_plane",
    "fit.mz_sphere",
    "fit.reject_outliers",
    "fit.tan_line2",
    "fit.tan_plane",
    "geo.assign_group",
    "geo.assign_layer",
    "geo.build_lod",
    "geo.convert_chunks",
    "geo.create_group",
    "geo.create_layer",
    "geo.create_point_set",
    "geo.delete_group",
    "geo.delete_layer",
    "geo.describe_body",
    "geo.evaluate_curve",
    "geo.evaluate_surface",
    "geo.extract_nominal",
    "geo.hide_layer",
    "geo.invert_point",
    "geo.project_points",
    "geo.rename_group",
    "geo.rename_layer",
    "geo.show_layer",
    "geo.validate_body",
    "geo.verify_chunks",
    "import.mesh_3mf",
    "import.qif_json",
    "import.results_aqdef",
    "import.results_csv",
    "import.score_fidelity",
    "mesh.fill_hole",
    "mesh.fill_holes",
    "mesh.polygonize_cloud",
    "mesh.remove_noise",
    "mesh.remove_spikes",
    "mesh.smooth",
    "migrate.adopt_form_map",
    "migrate.check_source",
    "migrate.import_form",
    "migrate.list_sources",
    "project.create_group",
    "project.create_part",
    "project.create_plan",
    "project.create_revision",
    "project.move_element",
    "project.rename_element",
    "project.set_visibility",
    "project.show_value",
    "rdl.check_suite",
    "rdl.list_dataset",
    "rdl.list_suite",
    "rdl.run_selftest",
    "rdl.show_dataset",
    "rdl.show_release",
    "registry.describe_command",
    "registry.list_commands",
    "registry.show_manifest",
    "report.add_block",
    "report.add_page",
    "report.apply_style",
    "report.create_ppap",
    "report.create_report",
    "report.list_template",
    "report.remove_block",
    "report.remove_page",
    "report.save_template",
    "report.set_header_ppap",
    "report.set_style",
    "report.show_report",
    "report.show_style",
    "unc.bind_instrument_model",
    "unc.bind_model",
    "unc.declare_uncertainty",
    "unc.list_contributor",
    "unc.show_contributor",
    "unc.show_instrument_model",
    "unc.show_model",
    "view.delete_view",
    "view.reject_proposal",
    "view.rename_view",
    "view.restore_view",
    "view.save_view",
    "view.set_colormap",
    "view.set_viewports",
];

/// Whether somebody has looked at `command` and put it into one of the lists here. The check of a host
/// and the host of a run refuse any other command.
pub fn is_known(command: &str) -> bool {
    [&STAGE_COMMANDS[..], &NEVER, &CONDITIONAL, &ALLOWED].iter().any(|list| list.contains(&command))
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
    match command {
        "export.results_aqdef" | "export.results_piweb" if range("stages") => Some("stages names one stage, no range"),
        "migrate.check_form_map" | "migrate.fill_form" if !is("run", ACTIVE) => Some("run must be active"),
        "project.list_elements" if !is("state", "current") => Some("state must be current"),
        "report.apply_template" | "report.show_template" if missing("version") => Some("version must be given"),
        "report.save_style" | "report.set_block_style" if missing("report") => Some("report must be given"),
        "align.run_bestfit" if COUNTED.iter().any(|p| !missing(p)) => Some(COUNTS),
        "align.run_prealign" if !missing("roi") => Some(COUNTS),
        "align.run_prealign" if !missing("candidate_index") => {
            Some("candidate_index is the rank of a pose that was right for the recorded part")
        }
        "align.run_pick_pairs" | "align.run_point_pairs" if counted("pairs") => Some(COUNTS),
        "align.run_rps" if counted("points") => Some(COUNTS),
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
            ("align.delete_alignment", "mode", "reject", Some("cascade")),
            ("align.delete_alignment", "mode", "reject", Some("re_parent")),
        ] {
            assert!(is(command, name, Some(good)) && !is(command, name, bad), "{command} {bad:?}");
            assert!(unbound(command, &|_: &str| Given::Later).is_none(), "{command}: the run decides");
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
