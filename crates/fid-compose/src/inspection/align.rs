//! The alignment commands on an open project.
//!
//! A call folds the alignment events of its branch into a workspace, resolves the elements it names and
//! runs. An alignment of [`fid_align::runs`] comes back from its event without solving again; its
//! residual report is computed again only when a read asks for it.
//!
//! An element is named by its ID or by its name, if only one element has it. The journaled parameters
//! always hold the ID, and the event the digest of what the element was at that time, so the history of
//! a project means the same in every stage.

use super::{elements::Elements, event, invalid, text, wire, Event, Inputs, V};
use crate::sources::ProjectParts;
use fid_align::{
    library::{RECALL_ALIGNMENT, SAVE_ALIGNMENT},
    rps_run::{Actor, Sources, ITERATIVE, VECTOR},
    runs,
    workspace::{EditError, Workspace},
    AlignmentStatus, PrincipalKind, GET_DIAGNOSTICS, GET_RESIDUALS,
};
use fid_bus::{
    error::{BusError, Detail, NotFoundReason, PreconditionReason, ValidationReason},
    handler::{EntityId, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
};
use fid_canon::{parse, to_canonical_bytes, Digest};
use fid_geo_cmd::document::frames::Aligned;
use fid_geo_cmd::geometry::bus::{GeometryHost, GeometryState};
use fid_geo_frame::{Rigid, Transform};
use fid_project::{uuid_v7, ObservationSource, Uuid};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// The entity kind an alignment has in the project view, as `x-ref` names it.
pub(crate) const KIND: &str = "alignment";
const CREATE_FRAME: &str = "align.create_frame@1";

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
    let next = match fid_align::words::words(&e.code) {
        _ if e.said => String::new(),
        Some(words) => format!(": {words}"),
        // A detail in words says it already.
        None if why.split_whitespace().count() > 5 => String::new(),
        None => ": the command cannot go on with this. Called with `--help` it says what each parameter takes".into(),
    };
    let detail = Detail::new(&format!("{}{why}{next}", e.code));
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

/// The kind of the caller as an alignment stores it (REQ-ALN.MODEL.ELEM-001). A script is no person and no agent, and
/// the record must not say that one of them did what a script did.
fn creator(ctx: &HandlerCtx) -> PrincipalKind {
    match ctx.principal().kind() {
        fid_types::PrincipalKind::Human => PrincipalKind::Human,
        fid_types::PrincipalKind::Agent => PrincipalKind::Agent,
        // An entry from when a script was named so ([`crate::observe::NamedActor`]).
        _ if crate::observe::named_actor().is_some_and(|a| a.agent) => PrincipalKind::Agent,
        _ => PrincipalKind::Script,
    }
}

impl Command {
    /// The alignments at the head of `view`.
    fn fold(&self, view: &dyn StateView, ctx: &HandlerCtx) -> Result<Workspace, HandlerError> {
        let mut ws = self.inputs.alignments.clone();
        for (_, e) in view.project_events() {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            // A result that was evaluated in an alignment depends on it (ALN.MODEL.HIER.DEL).
            for (result, on) in crate::scan::evaluated_in(e.body()) {
                ws.add_result(result, on).map_err(|e| refusal(&e))?;
            }
            // Measured again without an alignment, it depends on none any more.
            for result in crate::scan::evaluated_in_none(e.body()) {
                ws.release_result(result).map_err(|e| refusal(&e))?;
            }
            if e.type_id().as_str() == fid_project::ELEMENTS_DELETED {
                for result in fid_geo_cmd::document::deleted::Gone::of(e.body())?.scans {
                    ws.remove_result(result).map_err(|e| refusal(&e))?;
                }
                continue;
            }
            if text(e.body(), "inspection") != Some(KIND) {
                continue;
            }
            let data = super::field(e.body(), "data")?;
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

    /// The same for what is said about results: they stay what they are when another stage becomes the active one.
    fn outdated_results(&self, view: &dyn StateView, ws: &mut Workspace) -> Result<(), HandlerError> {
        let holds = |r: &fid_align::ElementRef| self.elements.holds(view, r, &self.inputs.measurements);
        Ok(ws.mark_changed(|r| !holds(r)).map_err(|e| refusal(&e))?)
    }

    fn execute(&self, view: &dyn StateView, params: &V, ctx: &HandlerCtx) -> Result<(Vec<Event>, V), HandlerError> {
        let command = self.id.as_str();
        if matches!(params, V::Obj(o) if o.get("dry_run") == Some(&V::Bool(true))) {
            // As a parameter it would keep nothing and still be reported as committed.
            let why = "dry_run_not_a_parameter: to try it without keeping anything, make the call itself a dry run \
                       (`--dry-run` on the command line) and leave `dry_run` out of the parameters";
            return Err(BusError::Validation(ValidationReason::Schema, Detail::new(why)).into());
        }
        let refused = |e: EditError| refusal(&e);
        if fid_align::WITH_UNIT.contains(&command) {
            fid_align::workspace::known_unit(params).map_err(refused)?;
        }
        let mut ws = self.fold(view, ctx)?;
        if command == fid_align::LIST_FRAMES {
            self.outdated(view, &mut ws)?;
            return Ok((Vec::new(), ws.list_frames(params).map_err(refused)?));
        }
        if matches!(command, fid_align::LIST_ALIGNMENTS | fid_align::GET_ALIGNMENT | GET_RESIDUALS | GET_DIAGNOSTICS) {
            self.outdated(view, &mut ws)?;
            if matches!(command, GET_RESIDUALS | GET_DIAGNOSTICS) {
                self.rehydrate(view, ctx, &mut ws, params)?;
            }
            return Ok((Vec::new(), ws.read(command, params).map_err(refused)?));
        }
        let mut sources = self.inputs.measurements.clone();
        sources.cancel = ctx.cancel().flag();
        let named = if command == "align.edit_group@1" { self.elements.members(view, &ws, params)? } else { None };
        let params = self.elements.resolve(view, ctx, named.as_ref().unwrap_or(params), &mut sources)?;
        if command == fid_align::COMPARE_ALIGNMENTS {
            self.outdated(view, &mut ws)?;
            return Ok((Vec::new(), ws.compare(&params, &sources).map_err(refused)?));
        }
        let draw = || -> Result<Uuid, BusError> {
            let (ms, bits) = crate::observe::ids().draw_v7().map_err(invalid)?;
            uuid_v7(ms, &bits).map_err(invalid)
        };
        let kind = creator(ctx);
        let session = (kind == PrincipalKind::Agent).then(|| {
            // The number is no observation of the entry, but it is in the event.
            crate::observe::named_actor().and_then(|a| a.session).unwrap_or(ctx.session_number())
        });
        let actor = Actor { principal: ctx.principal().id().as_str(), kind, session };
        let start = ws.journal().len();
        let result = if runs::is_run(command) {
            self.outdated(view, &mut ws)?;
            ws.run_solver(command, Some(draw()?), &params, &sources, actor).map_err(refused)?
        } else if matches!(command, ITERATIVE | VECTOR) {
            self.outdated(view, &mut ws)?;
            ws.run_rps(command, Some(draw()?), &params, &sources, actor).map_err(refused)?
        } else if command == SAVE_ALIGNMENT {
            ws.save_alignment(&params, &actor, &|id| self.elements.describe(view, id)).map_err(refused)?
        } else if command == RECALL_ALIGNMENT {
            self.outdated(view, &mut ws)?;
            let host = &self.inputs.measurements;
            let plan = ws.plan_recall(&params, &|s| self.elements.fitting(view, s, host)).map_err(refused)?;
            self.elements.resolve(view, ctx, &plan.params, &mut sources)?;
            ws.recall(&plan, Some(draw()?), &sources, actor).map_err(refused)?
        } else if command == "align.delete_alignment@1" {
            let mut now = ws.clone();
            self.outdated(view, &mut now)?;
            ws.execute_by(command, None, &params, Some(&actor), &now.outdated()).map_err(refused)?
        } else if command == fid_align::ADOPT_ALIGNMENT {
            let (ms, _) = crate::observe::ids().draw_v7().map_err(invalid)?;
            let at = fid_journal::checkpoint::format_time(ms / 1000).ok_or_else(|| invalid("time"))?;
            ws.adopt(&params, &actor, &at).map_err(refused)?
        } else {
            if command == fid_align::SET_ACTIVE {
                self.outdated(view, &mut ws)?;
                // Nothing could be compared in it. A person has to hear that now and not at the comparison.
                let named = text(&params, "alignment").and_then(|s| Uuid::parse(s).ok());
                let open = |s| matches!(s, AlignmentStatus::Ambiguous | AlignmentStatus::NotConverged);
                if let Some(id) = named.filter(|id| ws.model.get(id).is_some_and(|a| open(a.status()))) {
                    let why = ws.why_unusable(id).unwrap_or_default();
                    let why = format!("alignment_not_usable: {} cannot be the active alignment: {why}", ws.called(id));
                    return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&why)).into());
                }
            }
            if let Some(name) = text(&params, "name").filter(|_| command == "align.create_frame@1") {
                ws.free_for_a_frame(name).map_err(refused)?;
            }
            self.elements.clouds(view, ctx, &params, &mut ws)?;
            if let Some(name) = text(&params, "name").filter(|_| command == CREATE_FRAME) {
                self.elements.free_for_a_frame(view, name, ws.frames().map(|(id, f)| (*id, f.frame.name.clone())))?;
            }
            let creates = matches!(command, CREATE_FRAME | "align.create_group@1");
            let id = if creates { Some(draw()?) } else { None };
            let mut result = ws.execute_by(command, id, &params, Some(&actor), &Default::default()).map_err(refused)?;
            if let (Some(id), V::Obj(o), CREATE_FRAME) = (id, &mut result, command) {
                // The transform looks as good from an alignment that does not hold. The event cannot say it,
                // because that an input changed is known at the head only.
                let mut now = ws.clone();
                self.outdated(view, &mut now)?;
                o.extend(now.frame_marks(id));
            }
            result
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
    warnings: Vec<&'static str>,
}

/// An alignment or a group of them that holds an element.
pub(crate) struct Holder {
    pub id: Uuid,
    /// The name, if it is a group.
    pub group: Option<String>,
    pub element: Uuid,
}

/// The points are not among the data that the alignment was made from.
const NOT_AN_INPUT: &str = "actual_not_an_input";
/// A feature that the alignment was made from is in doubt: not proven to be the best one, made by an older method that
/// did not look at everything, or made from such a one. `project.show_value` of the feature says which.
pub(crate) const IN_DOUBT: &str = "input_in_doubt";
/// The alignment was made from numbers only, so nothing says which part it belongs to.
const NO_INPUTS: &str = "alignment_without_inputs";

/// The geometry of the project, with the frames of the alignments beside it.
struct Frames {
    geometry: Arc<dyn GeometryHost>,
    poses: Poses,
}

impl GeometryHost for Frames {
    fn snapshot(&self, view: &dyn StateView) -> Result<Arc<GeometryState>, BusError> {
        self.geometry.snapshot(view)
    }

    fn aligned(&self, view: &dyn StateView, ctx: &HandlerCtx) -> Result<Vec<Aligned>, HandlerError> {
        let of_a_frame = |e: &Event| {
            super::field(e.body(), "data").is_ok_and(|data| text(data, "command") == Some(CREATE_FRAME))
                && text(e.body(), "inspection") == Some(KIND)
        };
        if !view.project_events().iter().any(|(_, e)| of_a_frame(e)) {
            return Ok(Vec::new());
        }
        self.poses.frames(view, ctx)
    }

    fn replays(&self) -> bool {
        self.geometry.replays()
    }
}

pub(crate) fn frames(parts: &ProjectParts) -> Arc<dyn GeometryHost> {
    Arc::new(Frames { geometry: Arc::clone(&parts.geometry), poses: Poses::of(parts) })
}

fn in_doubt(view: &dyn StateView, r: &fid_align::ElementRef) -> bool {
    let entity = EntityId::new(r.digest.as_str()).ok().and_then(|id| view.entity(&id));
    entity
        .is_some_and(|e| e.kind == fid_fit_cmd::FEATURE_VALUE_KIND && fid_construct_cmd::shape::doubt(e.body).is_some())
}

impl Placed {
    /// What a result says about it; `chosen` tells how it came to apply.
    pub(crate) fn record(&self, chosen: &str) -> V {
        let mut out = match self.stamp.map(|s| s.to_value()) {
            Some(V::Obj(o)) => o,
            _ => BTreeMap::from([("frame".to_string(), V::Str(self.id.to_string()))]),
        };
        let warnings = self.warnings.iter().map(|w| V::Str((*w).into())).collect();
        out.insert("warnings".into(), V::Arr(warnings));
        out.insert("chosen".into(), V::Str(chosen.into()));
        V::Obj(out)
    }
}

/// The alignment or frame that a result was evaluated in, as a person knows it.
pub(crate) struct Behind {
    /// How it was made, or the name of the frame.
    pub kind: String,
    /// The saved method that it was made with.
    pub recalled: Option<String>,
    /// The elements that it was made from.
    pub from: Vec<Uuid>,
    /// Who made it and who changed it last, by name: a person, or an agent or a script.
    pub made_by: Option<(String, bool)>,
    pub changed_by: Option<(String, bool)>,
    /// Nothing behind the result has changed since.
    pub current: bool,
    /// The alignment or frame itself is not in the project any more.
    pub deleted: bool,
    /// A feature that it was made from is in doubt ([`IN_DOUBT`]), whether or not the result recorded that.
    pub in_doubt: bool,
    /// Its place comes from a 3-2-1 of a version that could put the origin elsewhere
    /// ([`fid_align::OLD_321_ORIGIN`]). What was recorded with a result of that version does not say so.
    pub old_origin: bool,
    /// What is good to know about it and no reason to act, in words with figures: that a fit left the place where it had
    /// settled first, how far and why, for example.
    pub notes: Vec<String>,
    /// What was found about its place, by code, with the figures and what to do.
    pub said: BTreeMap<&'static str, String>,
}

/// How a person says what `command` makes.
fn method_words(command: &str) -> &'static str {
    match command {
        "align.run_bestfit@1" => "Best fit",
        "align.run_bestfit_features@1" => "Best fit of features to their nominals",
        "align.run_321@1" => "3-2-1 alignment",
        ITERATIVE => "Iterative 3-2-1 alignment",
        "align.run_rps@1" | VECTOR => "Reference point alignment (RPS)",
        "align.run_point_pairs@1" => "Alignment by point pairs",
        "align.run_pick_pairs@1" => "Alignment by picked point pairs",
        "align.run_prealign@1" => "Automatic rough alignment",
        "align.run_elements@1" => "Alignment by elements",
        "align.set_matrix@1" => "Typed transformation",
        _ => "Alignment",
    }
}

fn unusable(why: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(why))
}

/// The alignment that a frame hangs on, itself or through the frames above it.
fn hangs_on(ws: &Workspace, id: &Uuid) -> Option<Uuid> {
    let mut seen = BTreeSet::new();
    let mut at = *id;
    while seen.insert(at) {
        let up = Uuid::from_bytes(ws.frame(at)?.frame.parent?.to_bytes());
        if ws.model.get(&up).is_some() {
            return Some(up);
        }
        at = up;
    }
    None
}

type Stands = (Transform, Option<fid_align::AlignmentStamp>, Vec<&'static str>);

/// Where the alignment or the frame `id` stands in the root frame, with what is doubtful about it; `None` when there
/// is no such thing. One that does not hold is refused.
fn stands(ws: &Workspace, id: Uuid) -> Result<Option<Stands>, BusError> {
    let usable = |status: AlignmentStatus, of: Option<Uuid>| {
        if status == AlignmentStatus::Ok {
            return Ok(());
        }
        // A frame can stand on several, and the first that is not usable says what to do.
        let behind = of.is_none().then(|| ws.behind_frame(id).into_iter().find_map(|k| ws.why_unusable(k)));
        let why = match behind {
            None => ws.why_unusable(id),
            Some(why) => why.map(|w| format!("of an alignment behind it: {w}")),
        };
        let why = why.unwrap_or_else(|| format!("an alignment behind it is {}", status.as_str()));
        Err(unusable(&format!("alignment_not_usable: {id}: {why}")))
    };
    if let Some(alignment) = ws.model.get(&id) {
        usable(alignment.status(), Some(id))?;
        let stamp = ws.stamp(id).map_err(|e| refusal(&e))?;
        let pose = fid_align::compose_to_root(&ws.model, id).map_err(|e| unusable(e.code()))?;
        return Ok(Some((pose, Some(stamp), stamp.warnings())));
    }
    let Some(named) = ws.frame(id) else { return Ok(None) };
    let doubt = ws.frame_doubt(id);
    usable(doubt.status.unwrap_or(AlignmentStatus::Ok), None)?;
    let tree = ws.tree().map_err(|e| refusal(&e))?;
    let pose = tree.resolve(named.frame.id, tree.world()).map_err(|_| unusable("the frame does not resolve"))?;
    let doubts = [
        (doubt.coarse, runs::COARSE_WARNING),
        (doubt.poor_fit, runs::POOR_FIT),
        (ws.fits_another_way(id), fid_align::FITS_ANOTHER_WAY),
        (doubt.old_origin, fid_align::OLD_321_ORIGIN),
    ];
    let carried = fid_align::doubts::CARRIED;
    let more = carried.into_iter().filter(|c| fid_align::doubts::goes_first(c) && ws.has_doubt(id, c));
    Ok(Some((pose, None, doubts.into_iter().filter(|(is, _)| *is).map(|(_, code)| code).chain(more).collect())))
}

impl Poses {
    pub(crate) fn of(parts: &ProjectParts) -> Self {
        Self(Command { id: String::new(), inputs: Arc::clone(&parts.free.inspection), elements: Elements::of(parts) })
    }

    /// The alignment or the frame `id` at the head of `view`, or without one the active alignment. `None`
    /// when there is no such thing. An alignment that is outdated, ambiguous or did not converge is
    /// refused, also behind a frame: the distances in it would look like good ones. `actual` is what will be
    /// placed; when the alignment was not made from it, the record says so.
    pub(crate) fn placed(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        id: Option<Uuid>,
        actual: Option<Uuid>,
    ) -> Result<Option<Placed>, HandlerError> {
        let mut ws = self.0.fold(view, ctx)?;
        let Some(id) = id.or(ws.active()) else { return Ok(None) };
        self.0.outdated(view, &mut ws)?;
        let Some((placed, stamp, mut warnings)) = stands(&ws, id)? else { return Ok(None) };
        let data = ws.data_behind(id);
        let from = |r: &fid_align::ElementRef| Some(r.id) == actual || self.0.elements.fitted_to(view, r) == actual;
        if data.is_empty() {
            warnings.push(NO_INPUTS);
        } else if actual.is_some() && !data.iter().any(from) {
            warnings.push(NOT_AN_INPUT);
        }
        if data.iter().any(|r| in_doubt(view, r)) {
            warnings.push(IN_DOUBT);
        }
        match placed {
            Transform::Rigid(pose) => Ok(Some(Placed { id, pose, stamp, warnings })),
            Transform::Similarity(_) => {
                Err(unusable("alignment_not_rigid: a scaled alignment changes the distances").into())
            }
        }
    }

    /// Every frame of the alignments, as it is now.
    fn frames(&self, view: &dyn StateView, ctx: &HandlerCtx) -> Result<Vec<Aligned>, HandlerError> {
        let mut ws = self.0.fold(view, ctx)?;
        self.0.outdated(view, &mut ws)?;
        let one = |(id, named): (&Uuid, &fid_align::workspace::NamedFrame)| Aligned {
            id: *id,
            name: named.frame.name.clone(),
            on: hangs_on(&ws, id),
            place: match stands(&ws, *id) {
                Ok(Some((at, _, warnings))) => Ok((at, warnings)),
                Ok(None) => Err(unusable("the frame is not among the alignments")),
                Err(why) => Err(why),
            },
        };
        Ok(ws.frames().map(one).collect())
    }

    /// The alignments of the project at the head of `view`, in the order in which they were made.
    pub(crate) fn fits(&self, view: &dyn StateView, ctx: &HandlerCtx) -> Result<Vec<crate::Fit>, HandlerError> {
        let is_one = |e: &Event| text(e.body(), "inspection") == Some(KIND);
        if !view.project_events().iter().any(|(_, e)| is_one(e)) {
            return Ok(Vec::new());
        }
        let mut ws = self.0.fold(view, ctx)?;
        self.0.outdated(view, &mut ws)?;
        let ids: Vec<Uuid> = ws.model.iter().map(|a| a.id()).collect();
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let params = V::Obj(BTreeMap::from([("id".to_string(), V::Str(id.to_string()))]));
            let whole = ws.read(fid_align::GET_ALIGNMENT, &params).map_err(|e| refusal(&e))?;
            out.extend(crate::Fit::read(&whole, fid_align::compose_to_root(&ws.model, id).ok()));
        }
        Ok(out)
    }

    /// What has become of the alignment behind `result` since it was evaluated: `current` or `outdated`.
    pub(crate) fn state_of(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        result: Uuid,
    ) -> Result<Option<&'static str>, HandlerError> {
        Ok(self.states(view, ctx)?.remove(&result))
    }

    /// Every element that an alignment was solved from or a group of them has.
    pub(crate) fn holders(&self, view: &dyn StateView, ctx: &HandlerCtx) -> Result<Vec<Holder>, HandlerError> {
        let ws = self.0.fold(view, ctx)?;
        let of = |id: Uuid, group: Option<&str>, element: Uuid| Holder { id, group: group.map(str::to_owned), element };
        let inputs = ws.model.iter().flat_map(|a| a.inputs().iter().map(move |i| of(a.id(), None, i.id)));
        let members = ws.groups().flat_map(|(id, g)| g.members.iter().map(move |m| of(*id, Some(&g.name), *m)));
        Ok(inputs.chain(members).collect())
    }

    /// What a report says of the alignment or frame behind every result that was evaluated in one.
    pub(crate) fn behind(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
    ) -> Result<BTreeMap<Uuid, Behind>, HandlerError> {
        let mut ws = self.0.fold(view, ctx)?;
        self.0.outdated_results(view, &mut ws)?;
        let made = entities(view.project_events());
        let mut out = BTreeMap::new();
        for (result, on) in view.project_events().iter().flat_map(|(_, e)| crate::scan::evaluated_in(e.body())) {
            let deleted = ws.model.get(&on).is_none() && ws.frame(on).is_none();
            // A result that was deleted together with its alignment has no state any more.
            let state = ws.states.get(&result);
            if state.is_none() && !deleted {
                continue;
            }
            let method = EntityId::new(&on.to_string()).ok().and_then(|id| made.get(&id));
            let kind = match (ws.frame(on), method.and_then(|data| text(data, "command"))) {
                (Some(named), _) => format!("Frame \"{}\"", named.frame.name),
                (None, command) => method_words(command.unwrap_or_default()).to_owned(),
            };
            let recalled = ws.recalled_from(on).and_then(|from| text(from, "name")).map(str::to_owned);
            let from = ws.model.get(&on).map(|a| a.inputs().iter().map(|r| r.id).collect()).unwrap_or_default();
            let named = |c: &fid_align::Change| (c.by.clone(), c.kind == PrincipalKind::Human);
            let (made_by, changed_by) = (ws.made_by(on).as_ref().map(named), ws.changed_by(on).map(named));
            let current = !deleted && ws.place_state(result) == Some("current");
            let old_origin = ws.had_old_origin(on);
            let notes = ws.notes(on);
            let codes = fid_align::doubts::CARRIED.into_iter().filter(|c| fid_align::doubts::goes_first(c));
            let said = codes.filter_map(|c| Some((c, ws.said(on, c)?))).collect();
            let in_doubt = ws.data_behind(on).iter().any(|r| in_doubt(view, r));
            let behind = Behind {
                kind,
                recalled,
                from,
                made_by,
                changed_by,
                current,
                deleted,
                in_doubt,
                old_origin,
                notes,
                said,
            };
            out.insert(result, behind);
        }
        Ok(out)
    }

    /// The same for every result that was evaluated in an alignment.
    pub(crate) fn states(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
    ) -> Result<BTreeMap<Uuid, &'static str>, HandlerError> {
        let mut ws = self.0.fold(view, ctx)?;
        self.0.outdated_results(view, &mut ws)?;
        Ok(ws.states.iter().filter_map(|(id, _)| Some((*id, ws.place_state(*id)?))).collect())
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
        // These take a unit for their plain numbers, so they have to know which values stated one of their own.
        let with_unit = fid_align::WITH_UNIT.contains(&self.id.as_str());
        let done = self.execute(view, if with_unit { params.entered() } else { params.value() }, ctx);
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A cylinder of eight points that an older version made: nobody looked for others through them.
    #[test]
    fn a_feature_in_doubt_is_one_for_the_alignment() {
        struct One(EntityId, V);
        impl StateView for One {
            fn entity(&self, id: &EntityId) -> Option<fid_bus::handler::EntityRef<'_>> {
                let kind = fid_fit_cmd::FEATURE_VALUE_KIND;
                (*id == self.0).then_some(fid_bus::handler::EntityRef { id: &self.0, kind, body: &self.1 })
            }
            fn head(&self) -> fid_canon::Digest {
                fid_canon::Digest([0; 32])
            }
            fn setting(&self, _: &fid_bus::handler::SettingKey) -> Option<V> {
                None
            }
        }
        let digest = fid_types::Digest::from_bytes([7; 32]);
        let of = |rules: &str| {
            let v = format!(
                r#"{{"algorithm":"fit.cylinder.ls@1.0.0","params":{{"constraints":{{}}}},"stats":{{"max":0,"min":0,"n":8}}{rules}}}"#
            );
            One(EntityId::new(digest.as_str()).unwrap(), fid_canon::parse(v.as_bytes()).unwrap())
        };
        let r = fid_align::ElementRef { id: Uuid::from_u128(1), digest };
        assert!(in_doubt(&of(""), &r));
        assert!(!in_doubt(&of(r#","rules":{"version":2}"#), &r));
        assert!(!in_doubt(&of(""), &fid_align::ElementRef { digest: fid_types::Digest::from_bytes([8; 32]), ..r }));
    }
}
