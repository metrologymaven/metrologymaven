//! RPT.STATS commands. The R0 and R1 commands emit no Record Journal events.
//! Each W2 command can append its own versioned event on the principal's branch.

mod schema;
mod views;

use fid_canon::CValue;
use fid_registry::{CommandDef, DefError, SideEffect};
use schema::{closed, id, obj, record, source_id, strings, text};

fn command(
    name: &str,
    title: &str,
    description: &str,
    class: SideEffect,
    algorithms: &[&str],
    params: CValue,
    result: CValue,
) -> Result<CommandDef, DefError> {
    let write = class == SideEffect::W2;
    let effects = if write { strings(&[&format!("stats.{name}@1")]) } else { strings(&[]) };
    CommandDef::from_value(obj([
        ("id", text(&format!("stats.{name}"))),
        ("major", CValue::Num(1.0)),
        ("title", text(title)),
        ("description", text(description)),
        ("side_effect", text(class.as_str())),
        ("determinism", text("D0")),
        ("exposure", strings(&["cli", "mcp"])),
        ("mcp_projection", text("exposed")),
        ("cli_bare", CValue::Bool(false)),
        ("human_only", CValue::Bool(false)),
        ("idempotency", text("none")),
        ("undo", text(if write { "head_move" } else { "not_undoable" })),
        ("fs_effect", text("none")),
        ("network", text("none")),
        ("web", text("available")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", effects),
        ("algorithms", strings(algorithms)),
        ("lifecycle", obj([("since", text("2026-12-14")), ("state", text("active"))])),
        ("params_schema", params),
        ("result_schema", result),
    ]))
}

/// Declarations for statistics data sets, analyses, control limits, charts and dashboards.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    use SideEffect::{R0, R1, W2};
    let limits = CommandDef::from_json(include_bytes!("compute_limits.json"))?;
    let freeze = schema::freeze_params(&limits.params_schema)?;
    let diff = &[crate::compare::DIFF_ALGORITHM_ID];
    let mut defs = vec![
        limits,
        command(
            "save_dataset",
            "Save data set",
            "Save which results belong together and in which order. Give the parts one by one, or the whole definition.",
            W2,
            &[],
            schema::save_params(),
            schema::saved(),
        )?,
        command(
            "list_dataset",
            "List data sets",
            "List saved definitions by name and identifier.",
            R0,
            &[],
            record([]),
            schema::dataset_list(),
        )?,
        command(
            "exclude_dataset",
            "Exclude a record",
            "Exclude one record from a saved data set and record the reason.",
            W2,
            &[],
            record([("dataset", id()), ("record", id()), ("reason", schema::untrusted(500))]),
            schema::definition_ref(),
        )?,
        command(
            "reinclude_dataset",
            "Reinclude a record",
            "Remove a manual exclusion without overriding automatic exclusions.",
            W2,
            &[],
            record([("dataset", id()), ("record", id())]),
            schema::definition_ref(),
        )?,
        command(
            "compute_dataset",
            "Materialise a data set",
            "Read the ordered values and what is excluded, of a saved data set or of a definition that is not saved.",
            R1,
            &[],
            closed([("dataset", id()), ("def", schema::definition())], &["dataset", "def"]),
            schema::dataset(),
        )?,
        command(
            "compare_parts",
            "Compare two pieces",
            "Subtract piece B from piece A for each selected characteristic.",
            R1,
            diff,
            record([("dataset", id()), ("a", source_id()), ("b", source_id())]),
            schema::comparison(),
        )?,
        command(
            "compare_reference",
            "Compare a piece with a reference run",
            "Subtract the reference reading from the piece reading.",
            R1,
            diff,
            record([("dataset", id()), ("piece", source_id()), ("reference", source_id())]),
            schema::comparison(),
        )?,
        command(
            "step_dataset",
            "Step through a data set",
            "Read a piece by first, prev, next, last or piece:<id> without recalculation.",
            R0,
            &[],
            schema::step_params(),
            schema::step(),
        )?,
        command(
            "compute_summary",
            "Summarise a data set",
            "Compute count, mean, extrema, range and sample standard deviation per characteristic.",
            R1,
            &[fid_stats::SUMMARY_ALGORITHM_ID],
            record([("dataset", id())]),
            schema::summaries(),
        )?,
        command(
            "compute_capability",
            "Compute capability indices",
            "Compute Pp and Ppk and optionally Cp and Cpk from a within-subgroup estimator.",
            R1,
            &[crate::analysis::CAPABILITY_ALGORITHM_ID],
            schema::capability_params(),
            schema::indices(),
        )?,
        command(
            "freeze_limits",
            "Freeze control limits",
            "Store the computed limits, optionally checking the expected digest first.",
            W2,
            &[fid_stats::LIMITS_ALGORITHM_ID],
            freeze,
            record([("id", id()), ("limits_digest", schema::digest())]),
        )?,
        command(
            "unfreeze_limits",
            "Unfreeze control limits",
            "Deactivate the frozen limits for a characteristic and chart.",
            W2,
            &[],
            record([("char", source_id()), ("chart", schema::choice(&["imr", "xbar-r", "xbar-s"]))]),
            record([]),
        )?,
    ];
    defs.extend(views::definitions()?);
    fid_registry::explain(defs, include_bytes!("help.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_registry::{tool_name, validate_with, CommandDecl, Limits, QuantityKinds};

    // These commands need only the dimensionless kind from the workspace catalogue.
    struct Coefficients;

    impl QuantityKinds for Coefficients {
        fn has_kind(&self, kind: &str) -> bool {
            kind == "dimensionless"
        }
        fn accepts(&self, kind: &str, unit: &str) -> bool {
            self.has_kind(kind) && unit == "1"
        }
    }

    #[test]
    fn registry_agrees_with_kernel_and_surfaces() -> Result<(), Box<dyn std::error::Error>> {
        let defs = command_defs()?;
        let declarations: Vec<_> = defs.iter().map(CommandDecl::from_def).collect();
        let errors = validate_with(&declarations, &Limits::default(), &Coefficients);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(defs.len(), 18);
        for command in &defs {
            let event = format!("{}@{}", command.id, command.major);
            if command.side_effect == SideEffect::W2 {
                assert_eq!(command.effects, [event]);
                assert_eq!(command.undo, fid_registry::Undo::HeadMove);
            } else {
                assert!(command.effects.is_empty(), "{event}");
                assert_eq!(command.undo, fid_registry::Undo::NotUndoable);
            }
        }
        let def = defs.iter().find(|d| d.id == "stats.compute_limits").ok_or("missing limits command")?;
        assert_eq!(format!("{}@{}", def.id, def.major), crate::COMPUTE_LIMITS);
        assert_eq!(tool_name(&def.id, def.major), crate::MCP_COMPUTE_LIMITS);
        let [algorithm] = def.algorithms.as_slice() else { return Err("expected one limits algorithm".into()) };
        assert_eq!(algorithm.to_string(), fid_stats::LIMITS_ALGORITHM_ID);
        let CValue::Obj(params) = &def.params_schema else { return Err("no parameter schema".into()) };
        let CValue::Obj(props) = &params["properties"] else { return Err("no parameter properties".into()) };
        let CValue::Obj(minimum) = &props["min_subgroups"] else { return Err("no min_subgroups schema".into()) };
        assert_eq!(minimum["default"], CValue::Num(f64::from(fid_stats::DEFAULT_MIN_SUBGROUPS)));
        Ok(())
    }
}
