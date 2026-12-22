//! `journal.replay_exact@1` on the bus (spec node `CORE.RPL.EXEC.REPORT`). It only reads: a replay
//! that differs from the recording is an answer, not an error.

use super::{invariant, schema};
use fid_bus::error::{BusError, ValidationReason};
use fid_bus::handler::{CancelToken, Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_journal::replay::{command_defs, REPLAY_EXACT};
use std::fmt;
use std::sync::Arc;

/// What to replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayQuery {
    pub branch: String,
    pub from_seq: Option<u64>,
    pub to_seq: Option<u64>,
}

/// What replays a journal: the composition of a project, which has the handlers of its commands.
pub trait ReplaySource: Send + Sync {
    /// The report, as the `result_schema` of the command declares it.
    fn replay(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError>;
}

struct ReplayHandler(Option<Arc<dyn ReplaySource>>);

impl fmt::Debug for ReplayHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ReplayHandler").finish()
    }
}

fn query(params: &CValue) -> Result<ReplayQuery, BusError> {
    let CValue::Obj(o) = params else { return Err(schema("parameters are not an object")) };
    let seq = |key: &str| match o.get(key) {
        None => Ok(None),
        Some(CValue::Str(s)) => s.parse().map(Some).map_err(|_| {
            BusError::Validation(ValidationReason::BadRange, fid_bus::error::Detail::new("a sequence is out of range"))
        }),
        Some(_) => Err(schema(&format!("{key} is not a string"))),
    };
    let branch = match o.get("branch") {
        None => fid_journal::branch::MAIN.to_string(),
        Some(CValue::Str(s)) => s.clone(),
        Some(_) => return Err(schema("branch is not a string")),
    };
    Ok(ReplayQuery { branch, from_seq: seq("from_seq")?, to_seq: seq("to_seq")? })
}

impl Handler for ReplayHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let source = self.0.as_ref().ok_or_else(|| invariant("this bus cannot replay a journal"))?;
        Ok((Vec::new(), Some(source.replay(&query(params.value())?, ctx.cancel())?)))
    }
}

/// Registers the handler. Without a `source` the command is refused; the bus that runs the replayed
/// commands has none.
pub fn register_replay(set: &mut HandlerSet, source: Option<&Arc<dyn ReplaySource>>) -> Result<(), BusError> {
    for def in command_defs().map_err(|e| invariant(&format!("{REPLAY_EXACT}: {e}")))? {
        set.register(def, Box::new(ReplayHandler(source.cloned())))?;
    }
    Ok(())
}
