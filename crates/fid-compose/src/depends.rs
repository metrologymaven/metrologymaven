//! `project.show_dependencies@1` (`CORE.DEP.EDGE`) over the elements of the project state.
//!
//! No commit writes a `dep.edges_set@1` event yet. An edge is read from where it is recorded all the same:
//! the value of a fitted or constructed feature names the elements that it was computed from (`input`,
//! `inputs`). An element has the edges of its values in all stages. What a feature was computed from and
//! the element tree does not list, such as a CAD face, is in the answer as an element without inputs.
//! Undo, redo and a reopened project need no index of their own: it is built from the state of the call.

use std::collections::{BTreeMap, BTreeSet};

use fid_bus::error::{BusError, Detail, NotFoundReason, ValidationReason};
use fid_bus::handler::{EntityId, Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_dep::edge::{self, EdgeError, EdgeIndex, EdgesSet, ShowDependencies};
use fid_project::{tree_index_id, Uuid};

use crate::compose::invariant;
use crate::sources::ProjectParts;

struct Show {
    namespace: Uuid,
}

fn refusal(e: EdgeError) -> BusError {
    let detail = Detail::new(&e.to_string());
    match e {
        EdgeError::UnknownElement(_) => BusError::NotFound(NotFoundReason::UnknownEntity, detail),
        EdgeError::BadParams(_) => BusError::Validation(ValidationReason::Schema, detail),
        _ => invariant(&format!("dependencies: {e}")),
    }
}

fn member<'a>(value: &'a CValue, key: &str) -> Option<&'a CValue> {
    match value {
        CValue::Obj(o) => o.get(key),
        _ => None,
    }
}

fn id(value: &CValue) -> Result<Uuid, BusError> {
    match value {
        CValue::Str(s) => Uuid::parse(s).map_err(|_| invariant("the ID of an element is not a UUID")),
        _ => Err(invariant("the ID of an element is not a text")),
    }
}

/// The elements that `value`, the value of a feature, was computed from.
fn inputs(value: &CValue) -> Result<Vec<Uuid>, BusError> {
    let many = match member(value, "inputs") {
        Some(CValue::Arr(rows)) => rows.as_slice(),
        _ => &[],
    };
    many.iter().chain(member(value, "input")).filter_map(|row| member(row, "element")).map(id).collect()
}

/// The edges of every element in the tree index.
fn index(view: &dyn StateView, namespace: Uuid) -> Result<EdgeIndex, BusError> {
    let entity = |key: &str| Ok::<_, BusError>(view.entity(&EntityId::new(key)?).map(|e| e.body));
    let tree = tree_index_id(namespace).map_err(|e| invariant(&e.to_string()))?;
    let Some(CValue::Arr(order)) = entity(&tree.to_string())?.and_then(|body| member(body, "order")) else {
        return Err(invariant("the project state has no tree index"));
    };
    let mut edges: BTreeMap<Uuid, BTreeSet<Uuid>> = BTreeMap::new();
    for element in order {
        let element = id(element)?;
        let mut of = BTreeSet::new();
        let slots = entity(&element.to_string())?.and_then(|body| member(body, "slots"));
        if let Some(CValue::Obj(slots)) = slots {
            for slot in slots.values() {
                let Some(CValue::Str(digest)) = member(slot, "digest") else { continue };
                if let Some(value) = entity(digest)? {
                    of.extend(inputs(value)?);
                }
            }
        }
        for input in &of {
            edges.entry(*input).or_default();
        }
        edges.entry(element).or_default().extend(of);
    }
    // An edge needs both of its elements, so all come first without inputs.
    let sources = edges.keys().map(|e| EdgesSet::from_set(*e, &BTreeSet::new()));
    let computed = edges.iter().filter(|(_, of)| !of.is_empty()).map(|(e, of)| EdgesSet::from_set(*e, of));
    let sets = sources.chain(computed).collect::<Result<Vec<_>, _>>().map_err(refusal)?;
    EdgeIndex::rebuild(&sets).map_err(refusal)
}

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
        let params = ShowDependencies::from_value(params.value()).map_err(refusal)?;
        let index = index(view, self.namespace)?;
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let found = edge::show_dependencies(&index, &params).map_err(refusal)?;
        Ok((Vec::new(), Some(found.to_value())))
    }
}

pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let def = edge::command_def().map_err(|e| invariant(&e.to_string()))?;
    set.register(def, Box::new(Show { namespace: parts.namespace }))
}
