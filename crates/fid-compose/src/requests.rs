//! The requests of an open project (`CORE.BUS.POL.PROJ`): who asked a person for what, and what became of it.
//!
//! A command that needs a person files a request instead, also a step of a program run. The records are
//! folded from the verified journal of the whole project ([`Seen::requests`]), since a run files them on a
//! branch of its own. `fid-bus` has the rules: who sees which, and who may withdraw or reject one.

use crate::seen::Seen;
use crate::sources::{ProjectParts, NO_PROJECT_OPEN};
use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::policy::projection::{
    command_defs, list_requests, RejectHandler, WithdrawHandler, FILE_REQUEST, LIST_REQUESTS, REJECT_REQUEST,
};
use fid_canon::CValue;
use std::sync::Arc;

/// So that nobody waits: approving takes a proof that a person is there, which nothing here can give yet (D-072).
const NOTE: &str = "A pending request cannot be approved in this version yet, so do not wait for it. Its command \
                    needs a person whom this computer confirmed, and the command line cannot confirm anybody yet \
                    either. The requester can withdraw the request.";

/// The answer of the list, with [`NOTE`] if a request in it is pending.
fn noted(mut listed: CValue) -> CValue {
    let state = |r: &CValue| matches!(r, CValue::Obj(r) if r.get("state") == Some(&CValue::Str("pending".into())));
    if let CValue::Obj(o) = &mut listed {
        if matches!(o.get("requests"), Some(CValue::Arr(requests)) if requests.iter().any(state)) {
            o.insert("note".to_owned(), CValue::Str(NOTE.to_owned()));
        }
    }
    listed
}

struct Requests {
    seen: Option<Arc<Seen>>,
    /// What answers over the records; `None` lists them.
    change: Option<Box<dyn Handler>>,
}

impl Requests {
    fn book(&self) -> Result<Arc<fid_bus::policy::projection::RequestBook>, BusError> {
        let none = || BusError::Precondition(PreconditionReason::False, Detail::new(NO_PROJECT_OPEN));
        self.seen.as_ref().ok_or_else(none)?.requests()
    }
}

impl Handler for Requests {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        match &self.change {
            Some(change) => change.run(&self.book()?.view(view.head()), p, ctx),
            None => Ok(Vec::new()),
        }
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        match &self.change {
            Some(_) => self.run(view, p, ctx).map(|events| (events, Some(CValue::Obj(Default::default())))),
            None => Ok((Vec::new(), Some(noted(list_requests(self.book()?.as_ref(), ctx.principal(), p.value())?)))),
        }
    }
}

/// The commands that list, withdraw and reject. `request.file_request@1` is the bus's own.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let bad = |e: String| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e));
    for def in command_defs().map_err(|e| bad(e.to_string()))? {
        let change: Option<Box<dyn Handler>> = match def.id.as_str() {
            FILE_REQUEST => continue,
            LIST_REQUESTS => None,
            REJECT_REQUEST => Some(Box::new(RejectHandler)),
            _ => Some(Box::new(WithdrawHandler)),
        };
        set.register(def, Box::new(Requests { seen: parts.seen.clone(), change }))?;
    }
    Ok(())
}
