//! The requests of the open project (`CORE.BUS.POL.PROJ`): a call that somebody left for somebody else.
//!
//! The bus files a request itself. What the project adds is the book of them, folded from the entries of
//! every branch ([`Seen::requests`]), since a program run files them on a branch of its own. Nothing needs a request
//! (D-072), so nothing here is on the way of another command.

use crate::reporting::obj;
use crate::seen::Seen;
use crate::sources::NO_PROJECT_OPEN;
use crate::ProjectParts;
use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::pipeline::{CommitHook, CommitRecord, RequestSource, StagedFold, Watch};
use fid_bus::policy::projection::{
    command_defs, list_requests, RejectHandler, RequestBook, RequestId, WithdrawHandler, FILE_REQUEST, LIST_REQUESTS,
    REJECT_REQUEST, REQUEST_APPROVED, REQUEST_FILED, REQUEST_REJECTED, REQUEST_WITHDRAWN, WITHDRAW_REQUEST,
};
use fid_canon::CValue;
use fid_journal::{Field, HeaderBody, VerifiedEntry};
use fid_run::batch::{RESUME_BATCH, RUN_BATCH};
use fid_run::bus::PROGRAM_RUN;
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::sync::Arc;

const EVENTS: [&str; 4] = [REQUEST_FILED, REQUEST_APPROVED, REQUEST_WITHDRAWN, REQUEST_REJECTED];

fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

fn field<'a>(value: &'a CValue, key: &str) -> Option<&'a CValue> {
    match value {
        CValue::Obj(fields) => fields.get(key),
        _ => None,
    }
}

/// The first event about a request in `entry`.
pub(crate) fn about(entry: &VerifiedEntry) -> Option<&CValue> {
    let Some(CValue::Arr(events)) = entry.payload().values.get(&Field::Events) else { return None };
    events.iter().find(|e| matches!(field(e, "type"), Some(CValue::Str(kind)) if EVENTS.contains(&kind.as_str())))
}

/// The book of an open project.
fn of(seen: Option<&Arc<Seen>>) -> Result<Arc<Requests>, BusError> {
    let none = || BusError::Precondition(PreconditionReason::False, Detail::new(NO_PROJECT_OPEN));
    seen.ok_or_else(none)?.requests()
}

/// Every request of the project, and what each asks to be called with.
#[derive(Debug, Clone, Default)]
pub(crate) struct Requests {
    book: RequestBook,
    params: BTreeMap<String, CValue>,
}

impl Requests {
    /// Notes what `entry` says of requests. Any command can carry an approval, so the events are looked at.
    pub(crate) fn note(&mut self, entry: &VerifiedEntry) -> Result<(), BusError> {
        let values = &entry.payload().values;
        let Some(request) = about(entry) else { return Ok(()) };
        self.book.apply_verified(entry)?;
        if matches!(&entry.header().body, HeaderBody::Command(c) if c.id == FILE_REQUEST) {
            let id = field(request, "body").and_then(|b| field(b, "request"));
            let asked = values.get(&Field::Args).and_then(|a| field(a, "params"));
            if let (Some(CValue::Str(id)), Some(asked)) = (id, asked) {
                self.params.insert(id.clone(), asked.clone());
            }
        }
        Ok(())
    }

    /// The result of `request.list_requests@1`, each request with its parameters.
    fn list(&self, ctx: &HandlerCtx, params: &CValue) -> Result<CValue, BusError> {
        let CValue::Obj(mut listed) = list_requests(&self.book, ctx.principal(), params)? else {
            return Err(invariant("the list of requests is no object"));
        };
        if let Some(CValue::Arr(rows)) = listed.get_mut("requests") {
            for row in rows {
                let CValue::Obj(row) = row else { continue };
                let asked = match row.get("request") {
                    Some(CValue::Str(id)) => self.params.get(id),
                    _ => None,
                };
                if let Some(asked) = asked {
                    // Any text in it is the requester's, so it is marked as in a proposal (D-103).
                    row.insert("params".to_owned(), obj([("untrusted", asked.clone())]));
                }
            }
        }
        Ok(CValue::Obj(listed))
    }
}

struct Host {
    seen: Option<Arc<Seen>>,
    command: String,
}

impl Handler for Host {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let requests = of(self.seen.as_ref())?;
        let book = requests.book.view(view.head());
        let done = |events| (events, Some(obj([])));
        match self.command.as_str() {
            LIST_REQUESTS => Ok((Vec::new(), Some(requests.list(ctx, params.value())?))),
            WITHDRAW_REQUEST => WithdrawHandler.run(&book, params, ctx).map(done),
            REJECT_REQUEST => RejectHandler.run(&book, params, ctx).map(done),
            // The pipeline takes the command that a request names instead.
            _ => Err(invariant("a request is filed by the bus and not by a handler").into()),
        }
    }
}

/// `fid-bus`: the four request commands.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in command_defs().map_err(|e| invariant(&e.to_string()))? {
        let host = Host { seen: parts.seen.clone(), command: def.id.clone() };
        set.register(def, Box::new(host))?;
    }
    Ok(())
}

/// The requests, for the one who approves one by its ID.
pub(crate) struct Asked(pub(crate) Arc<Seen>);

impl RequestSource for Asked {
    fn book(&self) -> Result<RequestBook, BusError> {
        Ok(self.0.requests()?.book.clone())
    }

    fn asked(&self, request: &RequestId) -> Result<Option<CValue>, BusError> {
        Ok(self.0.requests()?.params.get(&request.to_string()).cloned())
    }

    /// A program runs on a branch of its own, in many entries, which no approval reaches yet.
    fn refused(&self, command: &CommandId) -> Option<String> {
        [PROGRAM_RUN, RUN_BATCH, RESUME_BATCH].contains(&command.as_str()).then(|| {
            format!("a request for {command} cannot be approved in one step yet: run the command, then withdraw it")
        })
    }
}

/// Refuses a commit that would answer a request twice. Two sessions may have looked at the same
/// moment, each on a branch of its own, and the second must not get into the journal.
pub(crate) struct Answers(pub(crate) Arc<Seen>);

struct Stage(RequestBook);

impl CommitHook for Answers {
    fn name(&self) -> &str {
        "fid-compose requests"
    }

    fn watch(&self) -> Watch {
        Watch::Effects(EVENTS.iter().map(|e| (*e).to_owned()).collect())
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(Stage(self.0.requests()?.book.clone())))
    }
}

impl StagedFold for Stage {
    fn precommit(&mut self, record: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        let origin = record.origin().ok_or_else(|| invariant("a request outside a command entry"))?;
        self.0.apply_entry(origin, events)
    }

    fn install(self: Box<Self>) -> Result<(), BusError> {
        Ok(())
    }
}
