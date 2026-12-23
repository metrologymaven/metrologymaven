//! Named views in the project command bus. A call operates on the active
//! revision. Only the bus publishes an event, and only after validation.
pub(crate) mod interactive;
use crate::sources::ProjectParts;
use fid_bus::{
    error::{BusError, Detail, ValidationReason},
    handler::{EntityId, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
};
use fid_canon::CValue;
use fid_project::{uuid_v7, Uuid};
use fid_project_cmd::SharedSource;
use fid_types::Digest;
use fid_view::{
    named::{self, Store},
    state::{default_view_state, LegendLayoutRef, References},
};
use std::sync::Arc;

fn invalid(msg: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(msg))
}
fn domain(e: named::Error) -> BusError {
    invalid(&format!("{e:?}"))
}

struct Document<'a>(&'a dyn StateView);
impl Document<'_> {
    fn exists(&self, id: &str) -> bool {
        EntityId::new(id).ok().and_then(|key| self.0.entity(&key)).is_some()
    }
}
impl References for Document<'_> {
    fn has_entity(&self, id: &Uuid) -> bool {
        self.exists(&id.to_string())
    }
    fn has_label_set(&self, id: &Uuid) -> bool {
        self.has_entity(id)
    }
    fn has_colormap(&self, id: &Digest) -> bool {
        self.exists(id.as_str())
    }
    fn has_legend_layout(&self, id: &LegendLayoutRef) -> bool {
        self.exists(id.0.as_str())
    }
}

pub(crate) fn snapshot(view: &dyn StateView, initial: &Store) -> Result<Store, BusError> {
    let mut store = initial.clone();
    if store.viewports.is_empty() {
        store.viewports.insert("main".into(), default_view_state(1280, 720));
    }
    for (entry, event) in view.project_events() {
        let kind = event.type_id().as_str();
        if kind == fid_project::ELEMENTS_DELETED {
            // What comes back under its ID is not hidden for a reason that nobody remembers.
            let gone = fid_geo_cmd::document::deleted::Gone::of(event.body())?.all();
            for state in store.viewports.values_mut() {
                state.visibility.retain(|rule| !gone.contains(&rule.entity));
                state.transparency.retain(|entry| !gone.contains(&entry.entity));
            }
        } else if kind == "ViewportLayoutSet" {
            fid_view::interaction::fold_layout(&mut store, event)?;
        } else if kind == fid_view::edit::STATE_EVENT {
            fid_view::edit::fold_state(&mut store, event)?;
        } else if kind.starts_with("NamedView") {
            store.fold_operation(kind, event.body(), Digest::from_bytes(entry.0)).map_err(domain)?;
        }
    }
    Ok(store)
}

struct Adapter {
    tool: String,
    ids: SharedSource,
    initial: Arc<Store>,
}
impl Handler for Adapter {
    fn run(&self, state: &dyn StateView, p: &ValidParams, c: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(state, p, c).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        state: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if c.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let mut store = snapshot(state, &self.initial)?;
        let mut allocate = || {
            let (ms, bits) = fid_project_cmd::lock_source(&self.ids).draw_v7().map_err(|_| named::Error::InvalidId)?;
            uuid_v7(ms, &bits).map_err(|_| named::Error::InvalidId)
        };
        let mut ctx = named::Context { store: &mut store, refs: &Document(state), allocate: &mut allocate };
        let result = named::invoke_mcp(&mut ctx, &self.tool, p.value()).map_err(domain)?;
        let events = if self.tool == "view_list_views" {
            vec![]
        } else {
            let (kind, body) = store.operation().map_err(domain)?;
            vec![Event::new(EventType::new(kind)?, body)]
        };
        Ok((events, Some(result)))
    }
}

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    interactive::views(set, parts)?;
    for def in named::command_defs().map_err(|_| invalid("view declarations"))? {
        let tool = def.id.to_string().replace('.', "_");
        let adapter = Adapter { tool, ids: parts.ids.clone(), initial: parts.free.viewport.clone() };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}
