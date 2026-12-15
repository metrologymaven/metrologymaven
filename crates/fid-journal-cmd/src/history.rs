//! `journal.verify_chain@1` and `journal.list_entries@1` on the bus (spec node
//! `CORE.JRN.CHAIN.VERIFY`; the verifier, the listing and the registry definitions live in
//! `fid_journal::verify`, layer model). Both only read, and a journal that does not verify is an
//! answer (`ok: false`), not an error.

use super::{invariant, schema};
use fid_bus::error::{BusError, CancelledReason, Detail, InternalReason, NotFoundReason, ValidationReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_journal::diff::AGENT_MAX_ENTRIES;
use fid_journal::verify::{
    command_defs, ListPage, ListQuery, ReadError, VerifyOptions, VerifyReport, LIST_ENTRIES, VERIFY_CHAIN,
};
use fid_journal::PrincipalKind;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// Where the two handlers read the journal. The bus wiring implements it over the project's store:
/// `fid_journal::verify_store` and `fid_journal::list_store` over the Record Journal, with the
/// options and the query passed through unchanged.
pub trait HistorySource: Send + Sync {
    fn verify(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError>;
    fn list(&self, query: &ListQuery) -> Result<ListPage, ReadError>;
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
        ReadError::Corrupt(_) => BusError::Internal(InternalReason::InvariantViolated, d),
    }
}

/// The two commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOp {
    Verify,
    List,
}

impl HistoryOp {
    /// In the order of `fid_journal::verify::command_defs`.
    pub const ALL: [HistoryOp; 2] = [HistoryOp::Verify, HistoryOp::List];

    pub const fn command(self) -> &'static str {
        match self {
            HistoryOp::Verify => VERIFY_CHAIN,
            HistoryOp::List => LIST_ENTRIES,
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
            let mut opts = VerifyOptions {
                stream: p.text("stream")?,
                from_seq: p.seq("from_seq")?,
                cancel: Some(Arc::new(move || token.is_cancelled())),
                ..VerifyOptions::default()
            };
            // As for the diff: the walk keeps every other call waiting.
            if ctx.principal().kind() == PrincipalKind::Agent {
                opts.max_entries = AGENT_MAX_ENTRIES;
            }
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
    };
    result.map_err(|e| read_bus_error(&e))
}

/// The handler of one of the two commands (R0: no events).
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
        Ok((Vec::new(), Some(run_history(self.op, self.source.as_ref(), params.value(), ctx)?)))
    }
}

/// Registers both handlers with their definitions.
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
