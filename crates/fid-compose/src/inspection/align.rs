//! The alignment commands on an open project.
//!
//! A call folds the alignment events of its branch into a workspace, resolves the elements it names and
//! runs. An alignment of [`fid_align::runs`] comes back from its event without solving again; its
//! residual report is computed again only when a read asks for it.
//!
//! An element is named by its ID or by its name, if only one element has it. The journaled parameters
//! always hold the ID, and the event the digest of what the element was at that time, so the history of
//! a project means the same in every stage.

use super::{elements::Elements, event, history, invalid, text, wire, Event, Inputs, V};
use crate::sources::ProjectParts;
use fid_align::{
    library::{RECALL_ALIGNMENT, SAVE_ALIGNMENT},
    rps_run::{Actor, Sources, ITERATIVE, VECTOR},
    runs,
    workspace::{EditError, Workspace},
    PrincipalKind, GET_DIAGNOSTICS, GET_RESIDUALS,
};
use fid_bus::{
    error::{BusError, Detail, NotFoundReason, PreconditionReason, ValidationReason},
    handler::{EntityId, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
};
use fid_canon::{parse, to_canonical_bytes, Digest};
use fid_geo_frame::{Rigid, Transform};
use fid_project::{uuid_v7, ObservationSource, SystemSource, Uuid};
use std::{collections::BTreeMap, sync::Arc};

/// The entity kind an alignment has in the project view, as `x-ref` names it.
pub(crate) const KIND: &str = "alignment";

/// The alignments the events leave, by ID, with the data of the event that made each.
pub(crate) fn entities(events: &[(Digest, Arc<Event>)]) -> BTreeMap<EntityId, V> {
    let mut out = BTreeMap::new();
    for (_, e) in events {
        let V::Obj(body) = e.body() else { continue };
        let Some(data) = body.get("data").filter(|_| text(e.body(), "inspection") == Some(KIND)) else { continue };
        let command = text(data, "command").unwrap_or_default();
        if runs::is_run(command) || matches!(command, ITERATIVE | VECTOR) {
            if let Some(id) = text(data, "entity").and_then(|id| EntityId::new(id).ok()) {
                out.insert(id, data.clone());
            }
        } else if let Ok(V::Arr(deleted)) = super::field(data, "result").and_then(|r| super::field(r, "deleted")) {
            for id in deleted {
                if let V::Str(id) = id {
                    if let Ok(id) = EntityId::new(id) {
                        out.remove(&id);
                    }
                }
            }
        }
    }
    out
}

/// A refusal of the alignment engine as the bus says it: its stable code first.
pub(super) fn refusal(e: &EditError) -> BusError {
    let why = match &e.detail {
        V::Null => String::new(),
        V::Str(s) if s.starts_with(&e.code) => s.trim_start_matches(&e.code).to_string(),
        V::Str(s) => format!(": {s}"),
        v => to_canonical_bytes(v).map_or_else(|_| String::new(), |b| format!(": {}", String::from_utf8_lossy(&b))),
    };
    let detail = Detail::new(&format!("{}{why}", e.code));
    match e.code.as_str() {
        "not_found" | "element_not_found" | "element_missing" => {
            BusError::NotFound(NotFoundReason::UnknownEntity, detail)
        }
        "invalid_params" | "bad_params" | "convention_unspecified" | "unit_unknown" | "invalid_metric" => {
            BusError::Validation(ValidationReason::Schema, detail)
        }
        _ => BusError::Precondition(PreconditionReason::False, detail),
    }
}

struct Command {
    id: String,
    inputs: Arc<Inputs>,
    elements: Elements,
}

/// The kind of the caller as an alignment stores it. The element knows people and agents only
/// (REQ-ALN.MODEL.ELEM-001). A script is no person, so what it creates stays `proposed` until a person
/// adopts it; the journal entry has the exact kind of the caller.
fn creator(ctx: &HandlerCtx) -> PrincipalKind {
    match ctx.principal().kind() {
        fid_types::PrincipalKind::Human => PrincipalKind::Human,
        _ => PrincipalKind::Agent,
    }
}

impl Command {
    /// The alignments at the head of `view`.
    fn fold(&self, view: &dyn StateView, ctx: &HandlerCtx) -> Result<Workspace, HandlerError> {
        let mut ws = self.inputs.alignments.clone();
        for entry in history(view, KIND) {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            let data = entry?;
            let bytes = to_canonical_bytes(data).map_err(invalid)?;
            let command = text(data, "command").unwrap_or_default();
            if runs::is_run(command) {
                ws.restore_run(&bytes)
            } else if matches!(command, ITERATIVE | VECTOR) {
                let inputs = super::field(data, "result").and_then(|r| super::field(r, "inputs"))?;
                let sources = self.elements.recorded(view, ctx, inputs, &self.inputs.measurements)?;
                ws.replay_rps(&bytes, &sources).map(|_| ())
            } else {
                self.elements.clouds(view, ctx, super::field(data, "params")?, &mut ws)?;
                ws.replay(&bytes).map(|_| ())
            }
            .map_err(|e| refusal(&e))?;
        }
        Ok(ws)
    }

    fn outdated(&self, view: &dyn StateView, ws: &mut Workspace) -> Result<(), HandlerError> {
        Ok(ws.mark_outdated(|id| self.elements.digest(view, id, &self.inputs.measurements)).map_err(|e| refusal(&e))?)
    }

    fn execute(&self, view: &dyn StateView, params: &V, ctx: &HandlerCtx) -> Result<(Vec<Event>, V), HandlerError> {
        let mut ws = self.fold(view, ctx)?;
        let command = self.id.as_str();
        let refused = |e: EditError| refusal(&e);
        if matches!(command, fid_align::LIST_ALIGNMENTS | fid_align::GET_ALIGNMENT | GET_RESIDUALS | GET_DIAGNOSTICS) {
            self.outdated(view, &mut ws)?;
            if matches!(command, GET_RESIDUALS | GET_DIAGNOSTICS) {
                self.rehydrate(view, ctx, &mut ws, params)?;
            }
            return Ok((Vec::new(), ws.read(command, params).map_err(refused)?));
        }
        let mut sources = self.inputs.measurements.clone();
        sources.cancel = ctx.cancel().flag();
        let params = self.elements.resolve(view, ctx, params, &mut sources)?;
        if command == fid_align::COMPARE_ALIGNMENTS {
            self.outdated(view, &mut ws)?;
            return Ok((Vec::new(), ws.compare(&params, &sources).map_err(refused)?));
        }
        let draw = || -> Result<Uuid, BusError> {
            let (ms, bits) = SystemSource.draw_v7().map_err(invalid)?;
            uuid_v7(ms, &bits).map_err(invalid)
        };
        let actor = Actor { principal: ctx.principal().id().as_str(), kind: creator(ctx) };
        let start = ws.journal().len();
        let result = if runs::is_run(command) {
            self.outdated(view, &mut ws)?;
            ws.run_solver(command, Some(draw()?), &params, &sources, actor).map_err(refused)?
        } else if matches!(command, ITERATIVE | VECTOR) {
            self.outdated(view, &mut ws)?;
            ws.run_rps(command, Some(draw()?), &params, &sources, actor).map_err(refused)?
        } else if command == SAVE_ALIGNMENT {
            ws.save_alignment(&params, &|id| self.elements.describe(view, id)).map_err(refused)?
        } else if command == RECALL_ALIGNMENT {
            self.outdated(view, &mut ws)?;
            let host = &self.inputs.measurements;
            let plan = ws.plan_recall(&params, &|s| self.elements.fitting(view, s, host)).map_err(refused)?;
            self.elements.resolve(view, ctx, &plan.params, &mut sources)?;
            ws.recall(&plan, Some(draw()?), &sources, actor).map_err(refused)?
        } else {
            if command == fid_align::SET_ACTIVE {
                self.outdated(view, &mut ws)?;
            }
            self.elements.clouds(view, ctx, &params, &mut ws)?;
            let creates = matches!(command, "align.create_frame@1" | "align.create_group@1");
            let id = if creates { Some(draw()?) } else { None };
            ws.execute(command, id, &params).map_err(refused)?
        };
        let events = ws.journal()[start..]
            .iter()
            .map(|raw| event("ProjectOperation", KIND, parse(raw).map_err(invalid)?))
            .collect::<Result<_, _>>()?;
        Ok((events, result))
    }

    /// The report of the alignment that `params` names, from the inputs it was solved with.
    fn rehydrate(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        ws: &mut Workspace,
        params: &V,
    ) -> Result<(), HandlerError> {
        let Some(id) = text(params, "alignment").and_then(|s| Uuid::parse(s).ok()) else { return Ok(()) };
        let Some(alignment) = ws.model.get(&id) else { return Ok(()) };
        if ws.reports.get(&alignment.report().id).is_some() {
            return Ok(());
        }
        let inputs = V::Arr(alignment.inputs().iter().map(fid_align::ElementRef::to_value).collect());
        let sources: Sources = self.elements.recorded(view, ctx, &inputs, &self.inputs.measurements)?;
        Ok(ws.rehydrate(id, &sources).map_err(|e| refusal(&e))?)
    }
}

/// The alignments and frames of the project, read for the commands that evaluate points.
pub(crate) struct Poses(Command);

/// Where an alignment or a frame puts the points it is given, in the root frame.
pub(crate) struct Placed {
    pub id: Uuid,
    pub pose: Rigid,
    /// The stamp of the alignment (ALN.MODEL.ACTIVE); a frame has none.
    stamp: Option<fid_align::AlignmentStamp>,
    /// A frame that hangs on a rough alignment.
    coarse: bool,
}

impl Placed {
    /// What a result says about it; `chosen` tells how it came to apply.
    pub(crate) fn record(&self, chosen: &str) -> V {
        let mut out = match self.stamp.map(|s| s.to_value()) {
            Some(V::Obj(o)) => o,
            _ => {
                let warnings = if self.coarse { vec![V::Str(runs::COARSE_WARNING.into())] } else { Vec::new() };
                let id = V::Str(self.id.to_string());
                BTreeMap::from([("frame".to_string(), id), ("warnings".into(), V::Arr(warnings))])
            }
        };
        out.insert("chosen".into(), V::Str(chosen.into()));
        V::Obj(out)
    }
}

impl Poses {
    pub(crate) fn of(parts: &ProjectParts) -> Self {
        Self(Command { id: String::new(), inputs: Arc::clone(&parts.free.inspection), elements: Elements::of(parts) })
    }

    /// The alignment or the frame `id` at the head of `view`, or without one the active alignment. `None`
    /// when there is no such thing. An alignment that is outdated, ambiguous or did not converge is
    /// refused: the distances in it would look like good ones.
    pub(crate) fn placed(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        id: Option<Uuid>,
    ) -> Result<Option<Placed>, HandlerError> {
        let mut ws = self.0.fold(view, ctx)?;
        let Some(id) = id.or(ws.active()) else { return Ok(None) };
        self.0.outdated(view, &mut ws)?;
        let no = |why: &str| BusError::Precondition(PreconditionReason::False, Detail::new(why));
        let usable = |ws: &Workspace, id: Uuid| match ws.model.get(&id).map(fid_align::Alignment::status) {
            None | Some(fid_align::AlignmentStatus::Ok) => Ok(()),
            Some(status) => {
                let again = match (status, ws.typed_command(id)) {
                    (fid_align::AlignmentStatus::Ambiguous, _) => "; choose one of its candidates".to_string(),
                    (_, Some(command)) => format!("; run `{command}` again"),
                    _ => String::new(),
                };
                Err(no(&format!("alignment_not_usable: {id} is {}{again}", status.as_str())))
            }
        };
        let mut coarse = false;
        let (placed, stamp) = if ws.model.get(&id).is_some() {
            usable(&ws, id)?;
            let stamp = ws.stamp(id).map_err(|e| refusal(&e))?;
            (fid_align::compose_to_root(&ws.model, id).map_err(|e| no(e.code()))?, Some(stamp))
        } else if let Some(named) = ws.frame(id) {
            for above in ws.alignments_of_frame(id) {
                usable(&ws, above)?;
                coarse |= ws.is_coarse(above);
            }
            let tree = ws.tree().map_err(|e| refusal(&e))?;
            (tree.resolve(named.frame.id, tree.world()).map_err(|_| no("the frame does not resolve"))?, None)
        } else {
            return Ok(None);
        };
        match placed {
            Transform::Rigid(pose) => Ok(Some(Placed { id, pose, stamp, coarse })),
            Transform::Similarity(_) => Err(no("alignment_not_rigid: a scaled alignment changes the distances").into()),
        }
    }
}

impl Handler for Command {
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
        let done = self.execute(view, params.value(), ctx);
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let (events, result) = done?;
        Ok((events, Some(wire(&result)?)))
    }
}

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let mut defs = fid_align::command_defs().map_err(invalid)?;
    defs.extend(fid_align::workspace::command_defs().map_err(invalid)?);
    for def in defs {
        let id = format!("{}@{}", def.id, def.major);
        let handler = Command { id, inputs: Arc::clone(&parts.free.inspection), elements: Elements::of(parts) };
        set.register(def, Box::new(handler))?;
    }
    Ok(())
}
