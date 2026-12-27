//! Statistics are a projection of the active branch. Each call stages a
//! scratch session and only the bus publishes its successful W2 operation.

use crate::{
    interop::{bad, records},
    ProjectParts, TreeSnapshot,
};
use fid_bus::{
    error::{BusError, Detail, InternalReason, MAX_DETAIL_CHARS},
    handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
    principal::Principal,
};
use fid_canon::{parse, to_canonical_bytes, CValue as V};
use fid_geo_frame::units::Unit;
use fid_io_res::csv::map::Field;
use fid_project::{uuid_v7, Tree, Uuid};
use fid_project_cmd::SharedSource;
use fid_registry::SideEffect;
use fid_stats_cmd::{
    dataset::{Candidate, Column, Reading, Snapshot, DEFAULT_MAX_CANDIDATES},
    dispatch::{DispatchError, StatsSession, WriteContext},
};
use fid_types::Digest;
use std::sync::Arc;

/// A trusted host may supply run metadata, characteristic definitions,
/// results and the authenticated user's pinned saved-query snapshots.
/// The head in the returned project (if supplied) must match the view.
pub type StatsSource = dyn Fn(Uuid, Digest, &Principal) -> Result<Snapshot, BusError> + Send + Sync;

struct Adapter {
    command: String,
    write: bool,
    ids: SharedSource,
    project: Uuid,
    tree: Option<TreeSnapshot>,
    load: Option<Arc<StatsSource>>,
}

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in fid_stats_cmd::command_defs().map_err(bad)? {
        let adapter = Adapter {
            command: format!("{}@{}", def.id, def.major),
            write: def.side_effect == SideEffect::W2,
            ids: parts.ids.clone(),
            project: parts.namespace,
            tree: parts.tree.clone(),
            load: parts.free.inspection.stats.clone(),
        };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}

// The built-in project reader uses exactly the same immutable transcription
// records as results export. Transcriptions have no authoritative run start
// or part sequence. Leave these missing for automatic exclusion, never use
// the import timestamp, row position or a part name as a substitute.
fn imported(project: Uuid, view: &dyn StateView, tree: &Tree) -> Result<Snapshot, BusError> {
    let mut book = Snapshot::default();
    let mut rows = records::rows(tree, view)?;
    let project = project.to_string();
    for (position, stage) in tree.live_stages().into_iter().enumerate() {
        let metadata = tree.stage(&stage);
        let run = metadata.map_or(stage, |s| s.run()).to_string();
        book.stages.insert(stage.to_string());
        book.runs.insert(run.clone());
        for row in rows.remove(&stage).into_iter().flatten() {
            if book.project.records.len() >= DEFAULT_MAX_CANDIDATES {
                return Err(bad("stats.dataset_too_large"));
            }
            let id = row.get(Field::CharacteristicId).ok_or_else(|| bad("stats.dataset_invalid"))?;
            let unit = row.get(Field::Unit).unwrap_or_default();
            let value = row.get(Field::Actual).and_then(|s| s.parse::<f64>().ok());
            let kind = match Unit::from_symbol(unit) {
                Some(Unit::Length(_)) => "length",
                Some(Unit::Angle(_)) => "angle",
                None => "unknown",
            };
            book.project.columns.entry(id.into()).or_insert_with(|| Column::new(id, kind, unit));
            let reading = Reading::new(row.result_id(), &project, &run, value.unwrap_or_default(), kind, unit);
            let mut candidate = Candidate::new(id, reading);
            candidate.value = value;
            candidate.outcome = row.get(Field::Status).ok_or_else(|| bad("stats.dataset_invalid"))?.into();
            candidate.stage = Some(stage.to_string());
            candidate.stage_name = metadata.map(|s| s.label().as_untrusted_str().to_owned());
            candidate.stage_position = i64::try_from(position).ok();
            book.project.records.push(candidate);
        }
    }
    Ok(book)
}

impl Adapter {
    fn source(&self, view: &dyn StateView, ctx: &HandlerCtx) -> Result<Snapshot, BusError> {
        // Registry-only and deactivation commands do not need a live source.
        if matches!(
            self.command.as_str(),
            "stats.list_dataset@1" | "stats.unfreeze_limits@1" | "stats.save_dashboard@1" | "stats.list_dashboard@1"
        ) {
            return Ok(Snapshot::default());
        }
        let head = Digest::from_bytes(view.head().0);
        let mut book = if let Some(load) = &self.load {
            load(self.project, head, ctx.principal())?
        } else {
            let state = self.tree.as_ref().ok_or_else(|| bad("no project tree"))?(view)?;
            imported(self.project, view, state.tree())?
        };
        let old = book.project.heads.insert(self.project.to_string(), head);
        if old.is_some_and(|h| h != head) || book.project.heads.len() != 1 {
            return Err(bad("stats.source_head_mismatch"));
        }
        Ok(book)
    }

    fn allocate(&self, params: &V) -> Result<String, BusError> {
        let create = match self.command.as_str() {
            "stats.freeze_limits@1" => true,
            "stats.save_dataset@1" => !has_id(params, "def"),
            "stats.save_dashboard@1" => !has_id(params, "dashboard"),
            _ => false,
        };
        if !create {
            return Ok(String::new());
        }
        let unavailable =
            || BusError::Internal(InternalReason::HandlerFailed, Detail::new("statistics ID unavailable"));
        let (ms, bits) = self.ids.lock().map_err(|_| unavailable())?.draw_v7().map_err(|_| unavailable())?;
        uuid_v7(ms, &bits).map(|id| id.to_string()).map_err(|_| unavailable())
    }
}

fn has_id(params: &V, key: &str) -> bool {
    let V::Obj(p) = params else { return false };
    let Some(V::Obj(def)) = p.get(key) else { return false };
    matches!(def.get("id"), Some(V::Str(id)) if !id.is_empty())
}

// The surface shows this untrusted detail verbatim. Retain the command's
// diagnostic (including missing references and automatic exclusion reasons)
// without letting control or bidi characters change the displayed message.
fn dispatch_error(error: DispatchError) -> BusError {
    let mut message = error.code.to_owned();
    let detail = match error.detail.strip_prefix(error.code) {
        Some(rest) => rest,
        None => {
            message.push_str(": ");
            &error.detail
        }
    };
    for ch in detail.chars().take(MAX_DETAIL_CHARS + 1) {
        if fid_types::text::is_forbidden_char(ch) {
            message.extend(ch.escape_unicode());
        } else {
            message.push(ch);
        }
    }
    // Detail enforces the final character limit, including escape expansion.
    bad(message)
}

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let committed = view.project_events().iter().filter_map(|(_, e)| {
            (e.type_id().as_str() == "ProjectOperation" && matches!(e.body(), V::Obj(m) if m.contains_key("stats")))
                .then_some(e.body())
        });
        let mut session = StatsSession::from_project(committed).map_err(dispatch_error)?;
        let book = self.source(view, ctx)?;
        let id = self.allocate(params.value())?;
        let writer = self.write.then_some(WriteContext { principal: ctx.principal().id().as_str(), new_id: &id });
        let (result, operation) =
            session.dispatch_project(&book, &self.command, params.value(), writer).map_err(dispatch_error)?;
        let events = match operation {
            Some(body) => {
                // Large subgroup lists must fit on reopen. Reserve half the
                // verified payload budget for arguments and journal metadata.
                const MAX_BODY: u64 = fid_journal::verify::MAX_PAYLOAD_BYTES as u64 / 2;
                if fid_bus::handler::canonical_len(&body, MAX_BODY).map_err(bad)? > MAX_BODY {
                    return Err(bad("stats.dataset_too_large").into());
                }
                vec![Event::new(EventType::new("ProjectOperation")?, body)]
            }
            None => Vec::new(),
        };
        // The bus validates the JSON form of exact integer and IEEE bit strings.
        let result = parse(&to_canonical_bytes(&result).map_err(bad)?).map_err(bad)?;
        Ok((events, Some(result)))
    }
}
