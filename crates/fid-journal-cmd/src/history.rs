//! `journal.verify_chain@1`, `journal.list_entries@1` and `journal.accept_loss@1` on the bus (spec node
//! `CORE.JRN.CHAIN.VERIFY`; the verifier, the listing and the registry definitions live in
//! `fid_journal::verify`, layer model). The first two only read, and a journal that does not verify is an
//! answer (`ok: false`), not an error.

use super::{invariant, schema};
use fid_bus::error::{
    BusError, CancelledReason, Detail, InternalReason, NotFoundReason, PreconditionReason, ValidationReason,
};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_journal::verify::loss::{LostEnd, ACCEPT_LOSS, LOST_ENTRIES_ACCEPTED};
use fid_journal::verify::{
    command_defs, ListPage, ListQuery, ReadError, VerifyOptions, VerifyReport, LIST_ENTRIES, VERIFY_CHAIN,
};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// Where the two handlers read the journal. The bus wiring implements it over the project's store:
/// `fid_journal::verify_store` and `fid_journal::list_store` over the Record Journal, with the
/// options and the query passed through unchanged. A branch that the branch table has and that has no
/// entry yet is listed as empty.
pub trait HistorySource: Send + Sync {
    fn verify(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError>;
    fn list(&self, query: &ListQuery) -> Result<ListPage, ReadError>;
    /// The end that the journal has lost, for `journal.accept_loss@1` (`fid_journal::verify::loss::lost_end`).
    fn lost_end(&self) -> Result<Option<LostEnd>, ReadError>;
}

/// The bus error of a refused read: same code, same reason (catalogue v3).
pub fn read_bus_error(e: &ReadError) -> BusError {
    let d = Detail::new(&e.to_string());
    match e {
        ReadError::UnknownStream(_) => BusError::NotFound(NotFoundReason::UnknownStream, d),
        ReadError::UnknownBranch(_) => BusError::NotFound(NotFoundReason::UnknownBranch, d),
        ReadError::BadRange(_) => BusError::Validation(ValidationReason::BadRange, d),
        ReadError::BadParam(_) => BusError::Validation(ValidationReason::Schema, d),
        ReadError::BadToken => BusError::Validation(ValidationReason::BadToken, d),
        ReadError::StaleToken => BusError::Validation(ValidationReason::StaleToken, d),
        ReadError::InputLimit(_) => BusError::Validation(ValidationReason::InputLimit, d),
        ReadError::Cancelled => BusError::Cancelled(CancelledReason::Requested, d),
        ReadError::Storage(_) => BusError::Internal(InternalReason::Storage, d),
        ReadError::Corrupt(fail) if fail.newer().is_some() => BusError::Precondition(PreconditionReason::False, d),
        ReadError::Corrupt(_) => BusError::Internal(InternalReason::InvariantViolated, d),
    }
}

/// The three commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOp {
    Verify,
    List,
    AcceptLoss,
}

impl HistoryOp {
    /// In the order of `fid_journal::verify::command_defs`.
    pub const ALL: [HistoryOp; 3] = [HistoryOp::Verify, HistoryOp::List, HistoryOp::AcceptLoss];

    pub const fn command(self) -> &'static str {
        match self {
            HistoryOp::Verify => VERIFY_CHAIN,
            HistoryOp::List => LIST_ENTRIES,
            HistoryOp::AcceptLoss => ACCEPT_LOSS,
        }
    }
}

/// The text parameters of a call.
struct Texts<'a>(&'a BTreeMap<String, CValue>);

impl Texts<'_> {
    fn text(&self, key: &str) -> Result<Option<String>, BusError> {
        match self.0.get(key) {
            None => Ok(None),
            Some(CValue::Str(s)) => Ok(Some(s.clone())),
            Some(_) => Err(schema(&format!("{key} is not a string"))),
        }
    }

    /// A sequence number. One that is no 64-bit number lies past the end of every journal.
    fn seq(&self, key: &str) -> Result<Option<u64>, BusError> {
        let Some(text) = self.text(key)? else { return Ok(None) };
        let seq = text.parse().map_err(|_| read_bus_error(&ReadError::BadRange(format!("{key} is out of range"))))?;
        Ok(Some(seq))
    }
}

/// The result of one call.
pub fn run_history(
    op: HistoryOp,
    source: &dyn HistorySource,
    params: &CValue,
    ctx: &HandlerCtx,
) -> Result<CValue, BusError> {
    let CValue::Obj(o) = params else { return Err(schema("parameters are not an object")) };
    let p = Texts(o);
    let result = match op {
        HistoryOp::Verify => {
            let token = ctx.cancel().clone();
            let opts = VerifyOptions {
                stream: p.text("stream")?,
                from_seq: p.seq("from_seq")?,
                cancel: Some(Arc::new(move || token.is_cancelled())),
                ..VerifyOptions::for_caller(ctx.principal().kind())
            };
            source.verify(&opts).map(|r| r.to_value())
        }
        HistoryOp::List => {
            let query = ListQuery {
                stream: p.text("stream")?,
                branch: p.text("branch")?,
                from_seq: p.seq("from_seq")?,
                to_seq: p.seq("to_seq")?,
                command: p.text("command")?,
                principal_kind: p.text("principal_kind")?,
                page_token: p.text("page_token")?,
            };
            source.list(&query).map(|page| page.to_value())
        }
        HistoryOp::AcceptLoss => return Err(invariant("this command has an event")),
    };
    result.map_err(|e| read_bus_error(&e))
}

/// The event and the result of `journal.accept_loss@1`. The caller names the last entry that is there, so that
/// nobody accepts another loss than the one that the refusal told of.
fn accept_loss(source: &dyn HistorySource, params: &CValue) -> Result<(Vec<Event>, CValue), BusError> {
    let refused = |why: &str| BusError::Precondition(PreconditionReason::False, Detail::new(why));
    let CValue::Obj(o) = params else { return Err(schema("parameters are not an object")) };
    let named = Texts(o).seq("last_entry")?.ok_or_else(|| schema("last_entry is missing"))?;
    let lost = source.lost_end().map_err(|e| read_bus_error(&e))?;
    let lost = lost.ok_or_else(|| refused("nothing in the project names an entry that is lost at its end"))?;
    if named != lost.last.0 {
        return Err(refused(&format!("the last entry of the project is {}, not {named}", lost.last.0)));
    }
    let count = CValue::Str(lost.entries.len().to_string());
    let result = [("known_lost".to_string(), count), ("last_entry".to_string(), CValue::Str(named.to_string()))];
    let event = Event::new(EventType::new(LOST_ENTRIES_ACCEPTED)?, lost.to_value());
    Ok((vec![event], CValue::Obj(BTreeMap::from(result))))
}

/// The handler of one of the three commands.
pub struct HistoryHandler {
    op: HistoryOp,
    source: Arc<dyn HistorySource>,
}

impl HistoryHandler {
    pub fn new(op: HistoryOp, source: Arc<dyn HistorySource>) -> HistoryHandler {
        HistoryHandler { op, source }
    }
}

impl fmt::Debug for HistoryHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryHandler").field("op", &self.op).finish_non_exhaustive()
    }
}

impl Handler for HistoryHandler {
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
        if self.op == HistoryOp::AcceptLoss {
            let (events, result) = accept_loss(self.source.as_ref(), params.value())?;
            return Ok((events, Some(result)));
        }
        Ok((Vec::new(), Some(run_history(self.op, self.source.as_ref(), params.value(), ctx)?)))
    }
}

/// Registers the handlers with their definitions.
pub fn register_history(set: &mut HandlerSet, source: &Arc<dyn HistorySource>) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| invariant(&format!("history definitions: {e}")))?;
    if !defs.iter().map(|d| d.id.as_str()).eq(HistoryOp::ALL.map(HistoryOp::command)) {
        return Err(invariant("unexpected history definitions"));
    }
    for (def, op) in defs.into_iter().zip(HistoryOp::ALL) {
        set.register(def, Box::new(HistoryHandler::new(op, Arc::clone(source))))?;
    }
    Ok(())
}
