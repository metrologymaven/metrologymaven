//! `journal.replay_exact@1` and `journal.replay_verify@1` on the bus (spec node `CORE.RPL.EXEC.REPORT`). It only reads: a replay
//! that differs from the recording is an answer, not an error.

use super::{invariant, schema};
use fid_bus::error::{BusError, ValidationReason};
use fid_bus::handler::{CancelToken, Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_journal::replay::{command_defs, REPLAY_EXACT, REPLAY_VERIFY};
use fid_types::Digest;
use std::fmt;
use std::sync::Arc;

/// What to replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayQuery {
    /// `None`: the working branch, for a caller who asks about the project and not about a branch.
    pub branch: Option<String>,
    pub from_seq: Option<u64>,
    pub to_seq: Option<u64>,
    /// The hash that the last entry must have, from somewhere else than the project.
    pub trusted_head: Option<Digest>,
    /// The kernel to replay with instead of the program's own (`journal.replay_verify@1` only).
    pub kernel: Option<Digest>,
}

impl ReplayQuery {
    /// The branch to replay.
    pub fn branch(&self) -> &str {
        self.branch.as_deref().unwrap_or(fid_journal::branch::MAIN)
    }
}

/// What replays a journal: the composition of a project, which has the handlers of its commands.
pub trait ReplaySource: Send + Sync {
    /// The report, as the `result_schema` of the command declares it.
    fn replay(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError>;

    /// The same from a process of its own.
    fn verify(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError>;
}

struct ReplayHandler {
    source: Option<Arc<dyn ReplaySource>>,
    verify: bool,
}

impl fmt::Debug for ReplayHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReplayHandler").field("verify", &self.verify).finish_non_exhaustive()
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
        None => None,
        Some(CValue::Str(s)) => Some(s.clone()),
        Some(_) => return Err(schema("branch is not a string")),
    };
    let digest = |key: &str| match o.get(key) {
        None => Ok(None),
        Some(CValue::Str(s)) => {
            Digest::parse(s).map(Some).map_err(|_| schema(&format!("{key} is not a sha256: digest")))
        }
        Some(_) => Err(schema(&format!("{key} is not a string"))),
    };
    Ok(ReplayQuery {
        branch,
        from_seq: seq("from_seq")?,
        to_seq: seq("to_seq")?,
        trusted_head: digest("trusted_head")?,
        kernel: digest("kernel")?,
    })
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
        let source = self.source.as_ref().ok_or_else(|| invariant("this bus cannot replay a journal"))?;
        let query = query(params.value())?;
        let run = if self.verify { source.verify(&query, ctx.cancel()) } else { source.replay(&query, ctx.cancel()) };
        Ok((Vec::new(), Some(run?)))
    }
}

/// Registers the handler. Without a `source` the command is refused; the bus that runs the replayed
/// commands has none.
pub fn register_replay(set: &mut HandlerSet, source: Option<&Arc<dyn ReplaySource>>) -> Result<(), BusError> {
    for def in command_defs().map_err(|e| invariant(&format!("{REPLAY_EXACT}: {e}")))? {
        let verify = def.id == REPLAY_VERIFY;
        set.register(def, Box::new(ReplayHandler { source: source.cloned(), verify }))?;
    }
    Ok(())
}
