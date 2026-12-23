//! The handlers of `request.*` (`CORE.BUS.POL.PROJ`): what agents asked a person for.
//!
//! A request is filed on the branch of who asks, an agent's on its own, and decided on that of who decides.
//! So the requests are those of all branches, folded from the whole journal at each call. Undo does not
//! bring one back: it moves the head of a branch and changes no entry.
//!
//! `request.file_request@1` has no handler: the bus writes its entry itself.

use std::sync::Arc;

use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::policy::projection::{
    command_defs, list_requests, params_commitment, EntryOrigin, RejectHandler, RequestBook, WithdrawHandler,
    LIST_REQUESTS, REJECT_REQUEST, WITHDRAW_REQUEST,
};
use fid_bus::principal::{PrincipalId, PrincipalRef};
use fid_canon::CValue;
use fid_inbox::EntrySource;
use fid_journal::{Field, HeaderBody, VerifiedEntry};
use fid_types::CommandId;

use crate::sources::ProjectParts;

/// What the events of a request are called, all four.
const EVENTS: &str = "Request";

fn malformed(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("the entry of a request: {what}")))
}

/// Who committed the entry, for which command and with which parameters: what the journal says, not what the
/// event says.
fn origin(entry: &VerifiedEntry) -> Result<EntryOrigin, BusError> {
    let HeaderBody::Command(command) = &entry.header.body else { return Err(malformed("it is not of a command")) };
    let id = CommandId::parse(&format!("{}@{}", command.id, command.major)).map_err(|_| malformed("its command"))?;
    let Some(CValue::Str(who)) = entry.payload.values.get(&Field::Identity) else {
        return Err(malformed("it does not say whose it is"));
    };
    let who = PrincipalId::new(who).map_err(|_| malformed("whose it is"))?;
    let who = PrincipalRef { kind: entry.header.principal.kind, id: who };
    let args = entry.payload.values.get(&Field::Args).ok_or_else(|| malformed("it has no parameters"))?;
    Ok(EntryOrigin::new(who, id, params_commitment(args)?))
}

fn book(entries: &dyn EntrySource) -> Result<RequestBook, BusError> {
    let mut book = RequestBook::new();
    entries.visit(&mut |entry: VerifiedEntry| {
        let Some(CValue::Arr(events)) = entry.payload.values.get(&Field::Events) else { return Ok(()) };
        let mut of_requests = Vec::new();
        for event in events {
            let of_request = matches!(event, CValue::Obj(o)
                if matches!(o.get("type"), Some(CValue::Str(kind)) if kind.starts_with(EVENTS)));
            if of_request {
                of_requests.push(Event::from_value(event.clone())?);
            }
        }
        if of_requests.is_empty() {
            return Ok(());
        }
        book.apply_entry(&origin(&entry)?, &of_requests)
    })?;
    Ok(book)
}

struct Requests {
    entries: Arc<dyn EntrySource>,
    /// The handler that decides about one request; none for the list.
    decide: Option<Box<dyn Handler>>,
}

impl Handler for Requests {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let book = book(self.entries.as_ref())?;
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        match &self.decide {
            Some(handler) => handler.run(&book.view(view.head()), params, ctx).map(|events| (events, None)),
            None => Ok((Vec::new(), Some(list_requests(&book, ctx.principal(), params.value())?))),
        }
    }
}

pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| malformed(&e.to_string()))?;
    let decisions: [(&str, Option<Box<dyn Handler>>); 3] = [
        (LIST_REQUESTS, None),
        (WITHDRAW_REQUEST, Some(Box::new(WithdrawHandler))),
        (REJECT_REQUEST, Some(Box::new(RejectHandler))),
    ];
    for (name, decide) in decisions {
        let handler = Requests { entries: Arc::clone(&parts.entries), decide };
        set.register(crate::reads::definition(&defs, &format!("{name}@1"))?, Box::new(handler))?;
    }
    Ok(())
}
