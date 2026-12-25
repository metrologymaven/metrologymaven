//! CORE.BUS handlers over a consistent snapshot of the committed journal.
use crate::{actions::reject, command_defs, field, journal_error, list, validation, EntrySource};
use fid_bus::error::BusError;
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_journal_cmd::BranchSource;
use std::sync::Arc;

struct InboxHandler {
    branches: Arc<dyn BranchSource>,
    entries: Arc<dyn EntrySource>,
    target: String,
    reject: bool,
    show: bool,
}

impl Handler for InboxHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let branches = self.branches.branches()?;
        let proposals = list::snapshot(&branches, self.entries.as_ref(), &self.target)?;
        // A mixed snapshot must never authorize a decision about a newer head.
        if self.branches.branches()? != branches {
            return Err(journal_error().into());
        }
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        if self.show {
            let id = crate::text(params.value(), "id").ok_or_else(|| validation("UnknownProposal"))?;
            let detail = crate::diff::show::show(&branches, self.entries.as_ref(), &proposals, id)?;
            if self.branches.branches()? != branches {
                return Err(journal_error().into());
            }
            return Ok((vec![], Some(detail.to_value())));
        }
        if self.reject {
            let (event, result) = reject::run(&proposals, params.value(), ctx)?;
            Ok((vec![event], Some(result)))
        } else {
            let closed = match field(params.value(), "include_closed") {
                None => false,
                Some(CValue::Bool(b)) => *b,
                _ => return Err(validation("include_closed").into()),
            };
            Ok((vec![], Some(list::list_proposals(&proposals, closed))))
        }
    }
}

/// Register the manifest's R0 queries and human-only W2 command. The bus routes
/// agent and script calls to its pending-request machinery before running the handler.
pub fn register(
    set: &mut HandlerSet,
    branches: Arc<dyn BranchSource>,
    entries: Arc<dyn EntrySource>,
    target: String,
) -> Result<(), BusError> {
    for def in command_defs().map_err(|_| journal_error())? {
        let show = def.id == "view.show_proposal";
        let reject = def.id == "view.reject_proposal";
        set.register(
            def,
            Box::new(InboxHandler {
                branches: Arc::clone(&branches),
                entries: Arc::clone(&entries),
                target: target.clone(),
                reject,
                show,
            }),
        )?;
    }
    Ok(())
}
