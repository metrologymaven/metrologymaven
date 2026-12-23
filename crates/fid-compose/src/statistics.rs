//! The statistics commands (`fid-stats-cmd`) on the results of the open project.
//!
//! **State.** Definitions, frozen limits and dashboards are the committed events of the six write
//! commands at the head the call runs against, applied in order ([`fid_stats_cmd::stored`]). The
//! results are read by [`snapshot`]. Nothing is kept between two calls.
//!
//! **Names.** A characteristic goes by `<plan>/<id>`, as in [`crate::decisions`]. A call may give the
//! ID alone, a part by its label and a stage by its label where one thing only has that name. What is
//! stored and answered is always the whole name.

mod snapshot;

use fid_bus::error::BusError;
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_canon::CValue;
use fid_project::{uuid_v7, ObservationSource as _, SystemSource};
use fid_stats_cmd::definition::DataSetSource;
use fid_stats_cmd::dispatch::{DispatchError, StatsSession, WriteContext};
use fid_stats_cmd::stored::STORED;
use snapshot::Project;
pub(crate) use snapshot::{files_missing, mark_of, mark_of_change, FILES_LEFT_OUT, IMPORTS};
use std::collections::BTreeMap;

use crate::sources::{FreeParts, ProjectParts};
use crate::uncertainty::{differs, failed, invalid, not_now, unknown};
use crate::TreeSnapshot;

type Params = BTreeMap<String, CValue>;

struct Adapter {
    /// The command without domain and major.
    verb: String,
    writes: bool,
    tree: Option<TreeSnapshot>,
    project: String,
    /// The roots and the catalog of the user, for a data set that comes from a saved query.
    free: FreeParts,
}

fn refusal(e: &DispatchError) -> BusError {
    match e.code {
        "stats.dataset_not_found"
        | "stats.dashboard_not_found"
        | "stats.piece_not_found"
        | "stats.run_not_found"
        | "stats.record_not_in_dataset"
        | "stats.char_not_in_dataset" => unknown(e),
        "stats.limits_changed" => differs(e),
        "stats.not_excluded"
        | "stats.auto_excluded"
        | "stats.not_frozen"
        | "stats.insufficient_data"
        | "stats.bad_lines"
        | "stats.limits_differ"
        | "stats.units_differ"
        | "stats.values_unreadable"
        | "stats.limits_not_comparable"
        | "stats.times_missing"
        | "stats.times_not_comparable"
        | "stats.nominals_differ"
        | "stats.rows_unclear"
        | "stats.order_unknown"
        | "stats.limits_invalid"
        | "stats.frozen_subgroup_mismatch"
        | "stats.frozen_unit_mismatch"
        | "stats.dataset_too_large" => not_now(e),
        "stats.replay_mismatch" | "stats.divergent_replay" | "stats.write_context_required" => failed(e),
        _ => invalid(e),
    }
}

/// The definitions, limits and dashboards at this head.
fn stored(view: &dyn StateView, ctx: &HandlerCtx) -> Result<StatsSession, HandlerError> {
    let mut session = StatsSession::default();
    for (_, event) in view.project_events() {
        let kind = event.type_id().as_str();
        if STORED.contains(&kind) {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            session.restore(kind, event.body()).map_err(failed)?;
        }
    }
    session.check().map_err(failed)?;
    Ok(session)
}

/// The saved query that the data set of this call comes from, if it does.
fn query_of(session: &StatsSession, params: &CValue) -> Option<String> {
    let CValue::Obj(params) = params else { return None };
    let given = |def: Option<&CValue>| {
        let Some(CValue::Obj(def)) = def else { return None };
        let Some(CValue::Obj(source)) = def.get("source") else { return None };
        match source.get("query") {
            Some(CValue::Str(id)) => Some(id.clone()),
            _ => None,
        }
    };
    let saved = match (params.get("dataset"), params.get("dashboard")) {
        (Some(CValue::Str(id)), _) => id.as_str(),
        (_, Some(CValue::Str(id))) => session.dashboards.get(id).ok()?.dataset.as_str(),
        (_, Some(CValue::Obj(board))) => match board.get("dataset") {
            Some(CValue::Str(id)) => id,
            _ => return None,
        },
        (_, None) => {
            return match params.get("query") {
                Some(CValue::Str(id)) => Some(id.clone()),
                _ => given(params.get("def")),
            }
        }
        _ => return None,
    };
    match &session.definitions.get(saved).ok()?.source {
        DataSetSource::Catalog { query } => Some(query.clone()),
        DataSetSource::Project { .. } => None,
    }
}

/// The whole name of what is frozen as `id`: that name itself, or a plan or a query and that ID.
fn frozen(session: &StatsSession, id: &str) -> Result<Option<String>, BusError> {
    let names = session.frozen.names();
    let mut found = names.iter().filter(|n| **n == id || n.split_once('/').is_some_and(|(_, rest)| rest == id));
    let first = found.next().map(|n| (*n).to_owned());
    if found.next().is_some() && !names.contains(id) {
        return Err(invalid("limits are frozen for more than one characteristic of this name; give the whole one"));
    }
    Ok(if names.contains(id) { Some(id.to_owned()) } else { first })
}

/// The parameters with every short name replaced by the whole one. In a data set from the catalog a
/// characteristic has no plan, so its ID is whole.
fn whole_names(
    project: &Project,
    session: &StatsSession,
    params: &CValue,
    from_catalog: bool,
) -> Result<Params, BusError> {
    let CValue::Obj(given) = params else { return Err(invalid("parameters expected")) };
    let mut out = given.clone();
    for (key, value) in &mut out {
        match (key.as_str(), value) {
            ("char", CValue::Str(id)) => {
                // To unfreeze, no data set is named: what is frozen under this name is meant.
                let frozen = if given.contains_key("dataset") { None } else { frozen(session, id)? };
                if let Some(frozen) = frozen {
                    *id = frozen;
                } else if !from_catalog {
                    *id = project.characteristic(id)?;
                }
            }
            ("current" | "a" | "b" | "piece" | "reference", CValue::Str(id)) => *id = project.piece(id)?,
            ("move", CValue::Str(to)) => {
                if let Some((word, id)) = to.split_once(':') {
                    *to = format!("{word}:{}", project.piece(id)?);
                }
            }
            ("def", CValue::Obj(def)) => definition(project, def)?,
            // The options of `save_dataset` in place of `def`.
            ("chars", ids) if !from_catalog && !all(ids) => names(Some(ids), |id| project.characteristic(id))?,
            ("stages", ids) => names(Some(ids), |id| project.stage(id))?,
            ("dashboard", CValue::Obj(dashboard)) if !from_catalog => {
                if let Some(CValue::Arr(tiles)) = dashboard.get_mut("tiles") {
                    for tile in tiles {
                        if let CValue::Obj(tile) = tile {
                            names(tile.get_mut("chars"), |id| project.characteristic(id))?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn definition(project: &Project, def: &mut Params) -> Result<(), BusError> {
    if let Some(CValue::Obj(source)) = def.get_mut("source") {
        if source.contains_key("query") {
            return Ok(());
        }
        names(source.get_mut("stages"), |id| project.stage(id))?;
    }
    names(def.get_mut("chars"), |id| project.characteristic(id))
}

/// The one word that stands for all characteristics.
fn all(ids: &CValue) -> bool {
    matches!(ids, CValue::Arr(items) if matches!(items.as_slice(), [CValue::Str(only)] if only == "all"))
}

fn names(list: Option<&mut CValue>, whole: impl Fn(&str) -> Result<String, BusError>) -> Result<(), BusError> {
    if let Some(CValue::Arr(items)) = list {
        for item in items {
            if let CValue::Str(id) = item {
                *id = whole(id)?;
            }
        }
    }
    Ok(())
}

impl Adapter {
    fn answer(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, CValue), HandlerError> {
        let mut session = stored(view, ctx)?;
        let tree = self.tree.as_ref().ok_or_else(|| not_now("no project tree"))?(view)?;
        let mut project = if matches!(self.verb.as_str(), "list_dataset" | "list_dashboard") {
            // Neither says anything about the results.
            Project::default()
        } else {
            Project::read(tree.tree(), view, &self.project, &|| ctx.cancel().is_cancelled())?
        };
        let query = query_of(&session, params.value());
        if let Some(query) = &query {
            if let Some(selected) = crate::inspection::results::selected(&self.free, view, ctx, query)? {
                project.select(query, selected)?;
            }
        }
        let params = whole_names(&project, &session, params.value(), query.is_some())?;
        let who = format!("{}:{}", ctx.principal().kind().as_str(), ctx.principal().id().as_str());
        let new_id = if self.writes {
            let (ms, bits) = SystemSource.draw_v7().map_err(failed)?;
            uuid_v7(ms, &bits).map_err(failed)?.to_string()
        } else {
            String::new()
        };
        let writer = self.writes.then_some(WriteContext { principal: &who, new_id: &new_id });
        let mark = session.mark();
        let result = session.execute(&project.snapshot, &self.verb, &params, writer).map_err(|e| refusal(&e))?;
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let events = session.events_since(mark).into_iter();
        let events = events.map(|(kind, body)| Ok(Event::new(EventType::new(kind)?, body)));
        Ok((events.collect::<Result<_, BusError>>()?, wire(&result)?))
    }
}

/// The bus takes JSON values: integers and bit patterns in their canonical text.
fn wire(value: &CValue) -> Result<CValue, BusError> {
    let bytes = fid_canon::to_canonical_bytes(value).map_err(failed)?;
    fid_canon::parse_with_limits(&bytes, bytes.len(), 96).map_err(failed)
}

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.answer(view, params, ctx).map(|(events, result)| (events, Some(result)))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        _: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.answer(view, params, ctx)?;
        Ok(HandlerOutcome::with_result(events, Some(result)))
    }
}

/// `fid-stats-cmd`: the eighteen commands of the crate.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in fid_stats_cmd::command_defs().map_err(failed)? {
        let adapter = Adapter {
            verb: def.id.rsplit('.').next().unwrap_or_default().to_owned(),
            writes: !def.effects.is_empty(),
            tree: parts.tree.clone(),
            project: parts.namespace.to_string(),
            free: parts.free.clone(),
        };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}
