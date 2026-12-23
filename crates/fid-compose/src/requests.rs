//! The requests of the open project (`CORE.BUS.POL.PROJ`): a call that somebody left for somebody else.
//!
//! The bus files a request itself. What the project adds is the book of them, folded from the entries of
//! every branch ([`Seen::requests`]), since a program run files them on a branch of its own. Nothing needs a request
//! (D-072), so nothing here is on the way of another command.

use crate::reads::Commands;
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

    /// The result of `request.list_requests@1`, each request with its parameters and what its plain numbers count.
    fn list(&self, ctx: &HandlerCtx, params: &CValue, commands: &Commands) -> Result<CValue, BusError> {
        let CValue::Obj(mut listed) = list_requests(&self.book, ctx.principal(), params)? else {
            return Err(invariant("the list of requests is no object"));
        };
        let manifest = commands.parsed()?;
        if let Some(CValue::Arr(rows)) = listed.get_mut("requests") {
            for row in rows {
                let CValue::Obj(row) = row else { continue };
                let asked = match row.get("request") {
                    Some(CValue::Str(id)) => self.params.get(id),
                    _ => None,
                };
                if let Some(asked) = asked {
                    let schema = match row.get("command") {
                        Some(CValue::Str(id)) => manifest
                            .commands
                            .values()
                            .find(|c| format!("{}@{}", c.id, c.major) == *id)
                            .map(|c| &c.params_schema),
                        _ => None,
                    };
                    let told = schema.map(|schema| quantities(schema, asked)).unwrap_or_default();
                    if !told.is_empty() {
                        row.insert("quantities".to_owned(), CValue::Arr(told.into_iter().map(CValue::Str).collect()));
                    }
                    // Any text in it is the requester's, so it is marked as in a proposal (D-103).
                    row.insert("params".to_owned(), obj([("untrusted", asked.clone())]));
                }
            }
        }
        Ok(CValue::Obj(listed))
    }
}

/// The most plain numbers of one request that are told with their unit.
const MAX_QUANTITIES: usize = 60;

/// The plain numbers in `asked` with the unit that the definition gives them, as `points[0][0] = 25.4 m`: whoever
/// approves a call has to see that 25.4 is metres. A length with its unit written beside it says so itself. The
/// words are those of the definition; no text of the requester gets in here.
fn quantities(schema: &CValue, asked: &CValue) -> Vec<String> {
    fn walk(schema: &CValue, value: &CValue, at: &str, out: &mut Vec<String>, more: &mut usize) {
        let number = match value {
            CValue::Num(n) => Some(n.to_string()),
            CValue::U64(n) => Some(n.to_string()),
            _ => None,
        };
        if let (Some(number), Some(CValue::Str(unit))) = (number, field(schema, "x-unit")) {
            match unit.as_str() {
                "1" => {}
                _ if out.len() == MAX_QUANTITIES => *more += 1,
                unit => out.push(format!("{at} = {number} {unit}")),
            }
        }
        for key in ["oneOf", "anyOf", "allOf"] {
            if let Some(CValue::Arr(choices)) = field(schema, key) {
                let before = out.len() + *more;
                for choice in choices {
                    // The same number under two choices is told once.
                    if out.len() + *more == before {
                        walk(choice, value, at, out, more);
                    }
                }
            }
        }
        match value {
            CValue::Obj(members) => {
                let Some(CValue::Obj(known)) = field(schema, "properties") else { return };
                for (name, inner) in known {
                    if let Some(value) = members.get(name) {
                        let at = if at.is_empty() { name.clone() } else { format!("{at}.{name}") };
                        walk(inner, value, &at, out, more);
                    }
                }
            }
            CValue::Arr(items) => {
                let Some(inner) = field(schema, "items") else { return };
                for (i, value) in items.iter().enumerate() {
                    walk(inner, value, &format!("{at}[{i}]"), out, more);
                }
            }
            _ => {}
        }
    }
    let (mut out, mut more) = (Vec::new(), 0);
    walk(schema, asked, "", &mut out, &mut more);
    if more > 0 {
        out.push(format!("and {more} more, in the same units"));
    }
    out
}

struct Host {
    seen: Option<Arc<Seen>>,
    commands: Arc<Commands>,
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
            LIST_REQUESTS => Ok((Vec::new(), Some(requests.list(ctx, params.value(), &self.commands)?))),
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
        let host =
            Host { seen: parts.seen.clone(), commands: Arc::clone(&parts.free.commands), command: def.id.clone() };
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
