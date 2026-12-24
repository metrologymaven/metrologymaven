//! What an element is made from, and the recompute mode (spec nodes `CORE.DEP.EDGE` and
//! `CORE.DEP.PROP`).
//!
//! The project keeps no list of edges of its own: every event that makes an element says what it
//! was made from, and the fold takes the edges from there ([`made_from`]), in the order of the
//! commits. So an undo and a reopened project have the same edges. The scan commands keep their
//! elements themselves; [`scanned`] adds theirs when somebody asks. Those are not marked as outdated
//! when a frame moves: a scan command reads its inputs again by their digest when the project opens.

use std::collections::BTreeSet;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, NotFoundReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{
    EntityId, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams,
};
use fid_canon::CValue;
use fid_dep::edge::{self, show_dependencies, EdgeIndex, EdgesSet, ShowDependencies};
use fid_dep::prop::{self, RecomputeMode, RECOMPUTE_MODE_SET_EVENT};
use fid_fit_cmd::{select::SELECT, FEATURE_FITTED};
use fid_geo_cmd::document::deleted::Gone;
use fid_geo_cmd::geometry::bus::{GeometryHost, GeometryState};
use fid_geo_cmd::given::SELECTION;
use fid_project::{Uuid, ELEMENTS_DELETED};

use crate::compose::invariant;
use crate::sources::ProjectParts;

fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(o) => o.get(key),
        _ => None,
    }
}

fn id(v: Option<&CValue>) -> Option<Uuid> {
    match v {
        Some(CValue::Str(s)) => Uuid::parse(s).ok(),
        _ => None,
    }
}

/// The element that a fit or a construction made, and its inputs. The element tree checks the
/// event itself; one that cannot be read has no edges here and is refused there.
pub(crate) fn made_from(kind: &str, body: &CValue) -> Option<(Uuid, Vec<Uuid>)> {
    if ![FEATURE_FITTED, SELECT].contains(&kind) && !fid_construct_cmd::EVENTS.contains(&kind) {
        return None;
    }
    let value = member(body, "value")?;
    // A point set that was selected from another one names it beside its points.
    let one = member(member(value, SELECTION).unwrap_or(value), "input").into_iter();
    let many = match member(value, "inputs") {
        Some(CValue::Arr(inputs)) => inputs.as_slice(),
        _ => &[],
    };
    Some((id(member(body, "id"))?, one.chain(many).filter_map(|i| id(member(i, "element"))).collect()))
}

/// The parameters of the scan commands that say where something is, and are no input.
const PLACES: [&str; 3] = ["alignment", "frame", "frames"];

/// Every ID in the parameters of a scan command. A new command has new names for its inputs, so none is
/// looked for by its name.
fn named_in(params: &CValue, out: &mut BTreeSet<Uuid>) {
    match params {
        CValue::Str(s) => out.extend(Uuid::parse(s)),
        CValue::Arr(all) => all.iter().for_each(|v| named_in(v, out)),
        CValue::Obj(o) => o.iter().filter(|(k, _)| !PLACES.contains(&k.as_str())).for_each(|(_, v)| named_in(v, out)),
        _ => {}
    }
}

/// Adds what the scan commands made.
fn scanned(index: &mut EdgeIndex, view: &dyn StateView) -> Result<(), BusError> {
    let broken = |e: fid_dep::EdgeError| invariant(&format!("dependencies: {e}"));
    for (_, event) in view.project_events() {
        let body = event.body();
        if event.type_id().as_str() == ELEMENTS_DELETED {
            // The fold of the geometry has taken the others out, or somebody made them again.
            index.remove_all(&Gone::of(body)?.scans).map_err(broken)?;
            continue;
        }
        // Those that went with their alignment.
        index.remove_all(&crate::scan::deleted_with(body).into_iter().collect()).map_err(broken)?;
        let Some(CValue::Arr(outputs)) = member(body, "project_outputs") else { continue };
        let Some(params) = member(body, "params") else { continue };
        let mut inputs = BTreeSet::new();
        named_in(params, &mut inputs);
        for output in outputs.iter().filter_map(|o| id(member(o, "element"))) {
            inputs.remove(&output);
        }
        let mut sets = Vec::new();
        for input in inputs.iter().filter(|i| !index.contains(i)) {
            sets.push(EdgesSet::new(*input, Vec::new()).map_err(broken)?);
        }
        index.apply(&sets).map_err(broken)?;
        for output in outputs.iter().filter_map(|o| id(member(o, "element"))) {
            index.apply(&[EdgesSet::from_set(output, &inputs).map_err(broken)?]).map_err(broken)?;
        }
    }
    Ok(())
}

/// What was made from what at the head of `view`.
pub(crate) fn edges(geometry: &GeometryState, view: &dyn StateView) -> Result<EdgeIndex, BusError> {
    let mut index = geometry.edges.clone();
    scanned(&mut index, view)?;
    Ok(index)
}

struct Show(Arc<dyn GeometryHost>);

impl Handler for Show {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let wrong = |e: fid_dep::EdgeError| BusError::Validation(ValidationReason::Schema, Detail::new(&e.to_string()));
        let asked = ShowDependencies::from_value(params.value()).map_err(wrong)?;
        let geometry = self.0.snapshot(view)?;
        let mut index = edges(&geometry, view)?;
        let element = asked.element;
        // The world frame is an input of what is placed, but it is not in the project and never moves.
        let world = Uuid::NIL;
        if element == world || !index.contains(&element) {
            // Something of the project that was made from nothing and that nothing is made from.
            if view.entity(&EntityId::new(&element.to_string())?).is_none() && !geometry.tree.contains_key(&element) {
                let d = Detail::new(&format!("{element} is not in this project"));
                return Err(BusError::NotFound(NotFoundReason::UnknownEntity, d).into());
            }
            let alone = EdgesSet::new(element, Vec::new()).and_then(|set| index.apply(&[set]));
            alone.map_err(|e| invariant(&format!("dependencies: {e}")))?;
        }
        let mut found = show_dependencies(&index, &asked).map_err(|e| invariant(&format!("dependencies: {e}")))?;
        found.dependencies.retain(|id| *id != world);
        Ok((Vec::new(), Some(found.to_value())))
    }
}

/// Nothing in this program recomputes by itself: what became outdated is marked, and that is all.
/// So `manual` is what it does, and `auto` is refused instead of being noted and not done.
struct SetMode;

impl Handler for SetMode {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let set = prop::set_recompute_mode(params.value())
            .map_err(|e| BusError::Validation(ValidationReason::Schema, Detail::new(&e.to_string())))?;
        if set.mode == RecomputeMode::Auto {
            let d = "this program does not recompute by itself yet: it marks what became outdated and leaves it \
                     to you, which is the mode manual";
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(d)).into());
        }
        let event = Event::new(EventType::new(RECOMPUTE_MODE_SET_EVENT)?, set.to_value());
        Ok((vec![event], Some(set.mode.result_value())))
    }
}

/// `fid-dep`.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let bad = |e: fid_registry::DefError| invariant(&e.to_string());
    set.register(edge::command_def().map_err(bad)?, Box::new(Show(Arc::clone(&parts.geometry))))?;
    set.register(prop::set_command_def().map_err(bad)?, Box::new(SetMode))
}
