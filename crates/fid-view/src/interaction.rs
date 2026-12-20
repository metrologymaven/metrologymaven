//! Shared CLI/MCP bus adapter. A session is scoped to one project branch.
//! Layouts install only after the document append succeeds. Highlights are
//! transient and never become project events.
use crate::{
    camera::PrincipalKind,
    draw::Scene,
    hilite::{Context, Highlights},
    multi::{self, Branches},
    named::{Event as ViewEvent, Store},
};
use fid_bus::{
    error::{BusError, Detail, ValidationReason},
    handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
    pipeline::{CommitHook, CommitRecord, StagedFold, Watch},
};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue as V};
pub use fid_view_defs::interaction::command_defs;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Session {
    pub store: Store,
    pub highlights: Highlights,
    pub heads: Branches,
    pub working: Scene,
    pub branches: BTreeMap<String, Scene>,
    /// Authenticated principal ID -> active review branch.
    pub active_branches: BTreeMap<String, String>,
}
fn invalid(msg: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(msg))
}
impl Session {
    pub fn invoke_mcp(
        &mut self,
        tool: &str,
        args: &V,
        principal: PrincipalKind,
        client: &str,
        now: Duration,
    ) -> Result<V, BusError> {
        match tool {
            "view_highlight" => {
                let context = Context {
                    principal,
                    client,
                    now,
                    store: &self.store,
                    working: &self.working,
                    branches: &self.branches,
                    branch: self.active_branches.get(client).map(String::as_str),
                };
                self.highlights.highlight(&context, args).map_err(|e| invalid(&format!("{e:?}")))
            }
            "view_set_viewports" => {
                multi::set_viewports(&mut self.store, args, &self.heads).map_err(|e| invalid(&format!("{e:?}")))
            }
            _ => Err(invalid("UnknownCommand")),
        }
    }
}
pub type Shared = Arc<Mutex<Session>>;
pub fn register(set: &mut HandlerSet, state: Shared) -> Result<ViewportHook, BusError> {
    let start = Instant::now();
    for def in command_defs().map_err(|_| invalid("ViewportSchema"))? {
        let layout = def.id == "view.set_viewports";
        set.register(def, Box::new(Adapter { layout, state: state.clone(), start }))?;
    }
    Ok(ViewportHook(state))
}
struct Adapter {
    layout: bool,
    state: Shared,
    start: Instant,
}
impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let mut session = self.state.lock().map_err(|_| invalid("ViewportUnavailable"))?;
        if self.layout {
            let mut next = session.store.clone();
            let result = multi::set_viewports(&mut next, params.value(), &session.heads)
                .map_err(|e| invalid(&format!("{e:?}")))?;
            return Ok((vec![layout_event(&next)?], Some(result)));
        }
        let actor = ctx.principal();
        let principal = PrincipalKind::parse(actor.kind().as_str()).ok_or_else(|| invalid("UnknownPrincipal"))?;
        let result = session.invoke_mcp(
            "view_highlight",
            params.value(),
            principal,
            actor.id().as_str(),
            self.start.elapsed(),
        )?;
        Ok((vec![], Some(result)))
    }
}
pub fn layout_event(next: &Store) -> Result<Event, BusError> {
    let Some(ViewEvent::Layout { bytes, digest }) = next.journal().last() else {
        return Err(invalid("InvalidLayout").into());
    };
    let body = V::Obj(BTreeMap::from([
        ("digest".into(), V::Str(digest.as_str().into())),
        (
            "state".into(),
            parse_with_limits(bytes, crate::named::export::MAX_BYTES, 24).map_err(|_| invalid("InvalidLayout"))?,
        ),
    ]));
    Ok(Event::new(EventType::new("ViewportLayoutSet")?, body))
}
pub struct ViewportHook(Shared);
struct Staged {
    target: Shared,
    store: Store,
}
impl CommitHook for ViewportHook {
    fn name(&self) -> &str {
        "viz.viewport.layout"
    }
    fn watch(&self) -> Watch {
        Watch::Effects(["ViewportLayoutSet".into()].into_iter().collect())
    }
    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(Staged {
            target: self.0.clone(),
            store: self.0.lock().map_err(|_| invalid("ViewportUnavailable"))?.store.clone(),
        }))
    }
}
impl StagedFold for Staged {
    fn precommit(&mut self, _: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        for event in events.iter().filter(|e| e.type_id().as_str() == "ViewportLayoutSet") {
            fold_layout(&mut self.store, event)?;
        }
        Ok(())
    }
    fn install(self: Box<Self>) -> Result<(), BusError> {
        let mut session = self.target.lock().map_err(|_| invalid("ViewportUnavailable"))?;
        let removed: Vec<_> =
            session.store.viewports.keys().filter(|id| !self.store.viewports.contains_key(*id)).cloned().collect();
        for id in removed {
            session.highlights.close(&id);
        }
        session.store = self.store;
        Ok(())
    }
}

pub fn fold_layout(store: &mut Store, event: &Event) -> Result<(), BusError> {
    let V::Obj(body) = event.body() else { return Err(invalid("InvalidLayout")) };
    let bytes = to_canonical_bytes(body.get("state").ok_or_else(|| invalid("InvalidLayout"))?)
        .map_err(|_| invalid("InvalidLayout"))?;
    let result = multi::replay(store, &bytes).map_err(|_| invalid("InvalidLayout"))?;
    let V::Obj(result) = result else { return Err(invalid("InvalidLayout")) };
    if body.get("digest") != result.get("layout_digest") {
        return Err(invalid("DigestMismatch"));
    }
    Ok(())
}
