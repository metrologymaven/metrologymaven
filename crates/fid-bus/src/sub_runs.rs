//! Commands that a handler runs inside its own (decision D-111, `CORE.BUS.PIPE.STAGE` REQ-019).
//!
//! A command that computes elements again runs the recorded command of each one, on the state of the head
//! with the values computed so far laid over it. [`SubRuns`] is that ability. The bus gives it to the
//! commands of [`MAY_RUN_OTHERS`] in their [`ExecCaps`] and to no other.
//!
//! The inner command commits nothing: its events go to the outer handler, which decides what it records.
//! It runs as `system` on behalf of the caller, with the seed that it is given, after the checks that every
//! call gets. What it reads goes into the replay record of the outer entry, in the order of the runs, and
//! so do its decisions and its gaps. Its output values do not: they name an element that the outer entry
//! does not make.

use crate::error::{BusError, Detail, InternalReason, PolicyReason};
use crate::handler::{run_stage_extended, Event, ExecCaps, HandlerCtx, HandlerSet, StateView};
use crate::policy::egress::permits_network;
use crate::policy::fs::has_raw_path;
use crate::validate::CommandTable;
use fid_canon::CValue;
use fid_registry::{CommandDef, FieldPath, FsEffect, PredContext, PredError, Value};
use fid_types::{CommandId, SideEffect};

/// The commands that may run others.
pub const MAY_RUN_OTHERS: [&str; 1] = ["project.recompute_dependents@1"];

/// The commands that others may run, in ascending order. Each reads the project from the view alone: one
/// that reads the journal or the store would miss the values that lie over it, and nobody would notice.
/// `fid-compose` has a test for each that its result follows such a view (`tests/replay_record/overlay.rs`),
/// and a command joins the list only with it. Its optional `id`, if it has one, must be that of the new
/// element, because [`SubCall::params`] says that it is left out. `geo.apply_transform@1` belongs here once it has a handler.
pub const RUN_BY_OTHERS: &[&str] = &[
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
    "construct.fit_centres@1",
    "construct.intersect_elements@1",
    "construct.midpoint_elements@1",
    "construct.offset_element@1",
    "construct.project_element@1",
    "construct.relate_elements@1",
    "construct.symmetry_elements@1",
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
];

/// A command to run inside another.
#[derive(Debug, Clone, Copy)]
pub struct SubCall<'a> {
    /// Exactly this command and major.
    pub command: &'a CommandId,
    /// Its parameters, as an entry holds them ([`fid_journal::append::RecordedCall`]). An optional `id`,
    /// by which a caller chose the ID of the new element, is left out: that element is in the project,
    /// and what the inner command makes is not kept.
    pub params: &'a CValue,
    pub seed: u64,
}

/// What the inner command gave. Nothing of it is committed.
#[derive(Debug, Clone, PartialEq)]
pub struct SubOutcome {
    pub events: Vec<Event>,
    pub result: Option<CValue>,
}

/// Runs commands inside the one whose handler has it (module docs).
///
/// Use it on the thread of the handler: the order of the runs is the order of their readings in the entry.
/// A record holds [`fid_journal::entry::MAX_OBSERVATIONS`] readings, and a command that draws an ID makes two.
/// With more runs than that allows the entry has the gap `observations.limit` and no replay runs it.
pub trait SubRuns {
    /// Runs `call` against `view`. The cancel token of the caller is asked before it: `cancelled`. Any
    /// other error is that of the inner command.
    fn run(&self, call: &SubCall<'_>, view: &dyn StateView) -> Result<SubOutcome, BusError>;
}

/// The bus behind [`SubRuns`] for one call.
pub(crate) struct Runner<'a> {
    pub(crate) table: &'a CommandTable,
    pub(crate) handlers: &'a HandlerSet,
    /// The context of the outer call.
    pub(crate) ctx: &'a HandlerCtx,
}

impl<'a> Runner<'a> {
    /// The runner for the command `def`, if it may run others.
    pub(crate) fn of(
        def: &CommandDef,
        table: &'a CommandTable,
        handlers: &'a HandlerSet,
        ctx: &'a HandlerCtx,
    ) -> Option<Runner<'a>> {
        let id = format!("{}@{}", def.id, def.major);
        MAY_RUN_OTHERS.contains(&id.as_str()).then_some(Runner { table, handlers, ctx })
    }
}

fn refused(command: &CommandId, why: &str) -> BusError {
    BusError::Policy(PolicyReason::ClassForbidden, Detail::new(&format!("{command} {why}")))
}

/// Preconditions see the parameters only. What else one could name is of the head and not of the view.
struct ParamsOnly;

impl PredContext for ParamsOnly {
    fn get(&self, path: &FieldPath) -> Result<Value, PredError> {
        Err(PredError::MissingField { path: path.to_string() })
    }
}

/// `params` without the ID that the caller chose for the new element, if it is optional.
fn without_own_id(def: &CommandDef, params: &CValue) -> CValue {
    let required = match &def.params_schema {
        CValue::Obj(schema) => match schema.get("required") {
            Some(CValue::Arr(names)) => names.iter().any(|n| matches!(n, CValue::Str(n) if n == "id")),
            _ => false,
        },
        _ => false,
    };
    match params {
        CValue::Obj(all) if !required => {
            CValue::Obj(all.iter().filter(|(k, _)| *k != "id").map(|(k, v)| (k.clone(), v.clone())).collect())
        }
        other => other.clone(),
    }
}

impl SubRuns for Runner<'_> {
    fn run(&self, call: &SubCall<'_>, view: &dyn StateView) -> Result<SubOutcome, BusError> {
        let command = call.command;
        self.ctx.cancel().check("cancel requested before a command inside another")?;
        if RUN_BY_OTHERS.binary_search(&command.as_str()).is_err() {
            return Err(refused(command, "is not run inside another command"));
        }
        let ctx = self.ctx.for_sub_run(call.seed);
        let resolved = self.table.resolve_id(command, ctx.principal())?;
        let def = resolved.def();
        if !matches!(def.side_effect, SideEffect::W1 | SideEffect::W2)
            || def.fs_effect != FsEffect::None
            || permits_network(def.side_effect)
        {
            return Err(refused(command, "does more than change the project"));
        }
        if has_raw_path(def, call.params) {
            return Err(refused(command, "names a file of the computer, which the project does not keep"));
        }
        let validated = resolved.validate_value(&without_own_id(def, call.params), view).map_err(BusError::from)?;
        if self.handlers.kept_params(command.as_str(), validated.params()).is_some() {
            return Err(refused(command, "has arguments that the project does not keep"));
        }
        resolved.check_preconditions(validated.params(), &ParamsOnly)?;
        self.ctx.record().uses(validated.algorithms())?;
        let caps = ExecCaps::new(true, None, None);
        let ran = run_stage_extended(self.handlers, command.as_str(), view, validated.params(), &ctx, &caps);
        // Also of one that failed: a replay reads the same again.
        self.ctx.record().take_in(ctx.record())?;
        let ran = ran?;
        let acted = ran.committed().is_some() || ctx.has_acted_outside();
        let outcome = ran.check(&ctx)?;
        let prepared = !outcome.prepared.is_empty();
        outcome.prepared.into_iter().for_each(|file| file.discard());
        if acted || prepared {
            let why = format!("{command} did more inside another command than give its events");
            return Err(BusError::Internal(InternalReason::InvariantViolated, Detail::new(&why)));
        }
        if let Some(result) = &outcome.result {
            resolved.validate_result(result)?;
        }
        let (_, _, events) = outcome.checked.into_parts();
        Ok(SubOutcome { events, result: outcome.result })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_are_in_order_and_share_nothing() {
        assert!(RUN_BY_OTHERS.windows(2).all(|w| w[0] < w[1]));
        assert!(MAY_RUN_OTHERS.iter().all(|id| RUN_BY_OTHERS.binary_search(id).is_err()));
    }
}
