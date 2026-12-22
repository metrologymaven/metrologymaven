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
const NEVER: [&str; 35] = [
    "accept.evaluate_gate",
    "accept.show_study",
    "decide.adopt_rule",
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
pub const CONDITIONAL: [&str; 10] = [
    "align.delete_alignment",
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

/// An argument as far as it is known.
#[derive(Debug, Clone, Copy)]
pub enum Given<'a> {
    Missing,
    /// An expression: the run looks at its value.
    Later,
    Value(&'a CValue),
}

/// Why `command` with these arguments does not keep to the active stage; `None` when it does, or
/// when an expression decides it.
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
    let missing = |name: &str| matches!(arg(name), Given::Missing | Given::Value(CValue::Null));
    match command {
        "export.results_aqdef" | "export.results_piweb" if range("stages") => Some("stages names one stage, no range"),
        "migrate.check_form_map" | "migrate.fill_form" if !is("run", ACTIVE) => Some("run must be active"),
        "project.list_elements" if !is("state", "current") => Some("state must be current"),
        "report.apply_template" | "report.show_template" if missing("version") => Some("version must be given"),
        "report.save_style" | "report.set_block_style" if missing("report") => Some("report must be given"),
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
}
