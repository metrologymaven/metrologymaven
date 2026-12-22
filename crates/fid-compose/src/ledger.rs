//! What the whole Record Journal of a project says, whatever the branch: the requests that agents
//! filed (`CORE.BUS.POL.PROJ`), the governance profile (`TRUST.PROFILE.SELECT`) with the signature
//! meanings it brings (`TRUST.ESIG.MEANING`), and the qualification records (`QUAL.VALPACK.RECORD`).
//!
//! These are facts of the journal and not of the document: a request filed on the branch of an
//! agent is there for the person on `main`, and an undo takes back neither a request nor a
//! profile. So they are folded from every entry in the order of the journal ([`Ledger::book`]),
//! again when the journal has grown, also by another process. The fold rules are those of the
//! crates; [`Ledger`] as a commit hook applies them to an entry before it is appended, so that
//! none that a later fold would refuse gets in.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Mutex};

use fid_bus::error::{BusError, ConflictReason, Detail, NotFoundReason, PolicyReason, ValidationReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::pipeline::{CommitHook, CommitRecord, StagedFold, Watch};
use fid_bus::policy::projection::{
    self, list_requests, params_commitment, EntryOrigin, RejectHandler, RequestBook, WithdrawHandler, FILE_REQUEST,
    LIST_REQUESTS, REJECT_REQUEST, REQUEST_APPROVED, REQUEST_FILED, REQUEST_REJECTED, REQUEST_WITHDRAWN,
    WITHDRAW_REQUEST,
};
use fid_bus::principal::{PrincipalId, PrincipalRef};
use fid_canon::CValue;
use fid_esig::meaning::{list_meanings, EsigCtx, ListMeaningsParams, MeaningCatalogue};
use fid_inbox::EntrySource;
use fid_journal::branch::EntryOrigin as JournalOrigin;
use fid_journal::{Entry, Field, HeaderBody, VerifiedEntry};
use fid_profile_cmd::{ProfileEntry, ProfileSource, ProfileState, RootFiles, TenantFiles, PROFILE_SET};
use fid_qual::record::{RecordJournal, ShowRecordCall};
use fid_qual::QualError;
use fid_types::{CommandId, Digest};

use crate::compose::{invariant, WORKING_BRANCH};
use crate::sources::ProjectParts;

const REQUEST_EVENTS: [&str; 4] = [REQUEST_FILED, REQUEST_APPROVED, REQUEST_WITHDRAWN, REQUEST_REJECTED];

/// The state after the entries up to one of them.
#[derive(Clone, Default)]
struct Book {
    requests: RequestBook,
    profile: ProfileState,
}

/// The hash of the newest entry, if there is one.
type Newest = Box<dyn Fn() -> Result<Option<String>, BusError> + Send + Sync>;
/// The newest entry when the journal was read, and the state then.
type Seen = Option<(Option<String>, Arc<Book>)>;

/// See the module documentation.
pub struct Ledger {
    entries: Arc<dyn EntrySource>,
    newest: Newest,
    seen: Mutex<Seen>,
}

impl fmt::Debug for Ledger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ledger").finish_non_exhaustive()
    }
}

/// That of no journal, to look at which commands are registered.
impl Default for Ledger {
    fn default() -> Ledger {
        struct Nothing;
        impl EntrySource for Nothing {
            fn visit(&self, _: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
                Ok(())
            }
        }
        Ledger::new(Arc::new(Nothing), Box::new(|| Ok(None)))
    }
}

/// The command entry behind `events`, as its verified header records it.
struct Origin {
    bus: EntryOrigin,
    journal: JournalOrigin,
}

fn origin(e: &VerifiedEntry) -> Result<Option<Origin>, BusError> {
    let HeaderBody::Command(c) = &e.header.body else { return Ok(None) };
    let bad = |what: &str| invariant(&format!("journal entry {}: {what}", e.header.seq));
    let value = |field| e.payload.values.get(&field);
    let Some(CValue::Str(identity)) = value(Field::Identity) else { return Err(bad("no identity")) };
    let id = PrincipalId::new(identity).map_err(|_| bad("malformed identity"))?;
    let command = CommandId::parse(&format!("{}@{}", c.id, c.major)).map_err(|_| bad("malformed command"))?;
    let args = params_commitment(value(Field::Args).ok_or_else(|| bad("no arguments"))?)?;
    let kind = e.header.principal.kind;
    Ok(Some(Origin {
        bus: EntryOrigin::new(PrincipalRef { kind, id }, command, args),
        journal: JournalOrigin::of_event(&e.header, 0).map_err(|e| bad(&e.to_string()))?,
    }))
}

impl Book {
    fn apply(&mut self, entry: &Origin, hash: Digest, events: &[Event]) -> Result<(), BusError> {
        self.requests.apply_entry(&entry.bus, events)?;
        // The header of an entry has no `promoted_from` yet; no promoted copies are written.
        let entry =
            ProfileEntry { origin: entry.bus.clone(), journal: entry.journal.clone(), promoted_from: None, hash };
        self.profile.apply_entry(&entry, events)
    }
}

fn is_watched(kind: &str) -> bool {
    REQUEST_EVENTS.contains(&kind) || kind == PROFILE_SET
}

/// The events of an entry; none when it has none of those that count here.
fn watched_events(e: &VerifiedEntry) -> Result<Vec<Event>, BusError> {
    let Some(CValue::Arr(events)) = e.payload.values.get(&Field::Events) else { return Ok(Vec::new()) };
    let watched = |v: &CValue| {
        let CValue::Obj(o) = v else { return false };
        matches!(o.get("type"), Some(CValue::Str(kind)) if is_watched(kind))
    };
    if !events.iter().any(watched) {
        return Ok(Vec::new());
    }
    events.iter().map(|v| Event::from_value(v.clone())).collect()
}

impl Ledger {
    pub(crate) fn new(entries: Arc<dyn EntrySource>, newest: Newest) -> Ledger {
        Ledger { entries, newest, seen: Mutex::new(None) }
    }

    fn poisoned() -> BusError {
        invariant("the lock of the journal's ledger is poisoned")
    }

    fn book(&self) -> Result<Arc<Book>, BusError> {
        let mut seen = self.seen.lock().map_err(|_| Self::poisoned())?;
        // Read first: what is written meanwhile makes the next call read again.
        let newest = (self.newest)()?;
        if let Some((at, book)) = seen.as_ref() {
            if *at == newest {
                return Ok(Arc::clone(book));
            }
        }
        let mut book = Book::default();
        self.entries.visit(&mut |e| {
            let events = watched_events(&e)?;
            if events.is_empty() {
                return Ok(());
            }
            let origin = origin(&e)?.ok_or_else(|| invariant("events outside a command entry"))?;
            book.apply(&origin, Digest::from_bytes(e.header.hash.0), &events)
        })?;
        let book = Arc::new(book);
        *seen = Some((newest, Arc::clone(&book)));
        Ok(book)
    }

    /// The qualification runs of the project, checked by `fid-qual`.
    fn records(&self) -> Result<RecordJournal, BusError> {
        let mut runs = Vec::new();
        self.entries.visit(&mut |e| {
            let run = |c: &str| c == fid_qual::record::RUN_IQ_COMMAND || c == fid_qual::record::RUN_OQ_COMMAND;
            if matches!(&e.header.body, HeaderBody::Command(c) if run(&c.id)) {
                runs.push(Entry { header: e.header, payload: e.payload });
            }
            Ok(())
        })?;
        RecordJournal::from_entries(&runs).map_err(|e| invariant(&e.to_string()))
    }
}

impl ProfileSource for Ledger {
    fn state(&self) -> Result<ProfileState, String> {
        self.book().map(|b| b.profile.clone()).map_err(|e| e.to_string())
    }

    /// An agent has its own branch; everybody else works on the one of the project.
    fn call_branch(&self, ctx: &HandlerCtx) -> Result<String, String> {
        Ok(ctx.review_branch().unwrap_or(WORKING_BRANCH).to_string())
    }
}

// ------------------------------------------------------------------ commit hook

/// The ledger as the guard of the commit stage.
pub(crate) struct Guard(pub Arc<Ledger>);

impl CommitHook for Guard {
    fn name(&self) -> &str {
        "fid-compose requests and profile"
    }

    fn watch(&self) -> Watch {
        Watch::Effects(REQUEST_EVENTS.into_iter().chain([PROFILE_SET]).map(str::to_string).collect::<BTreeSet<_>>())
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(Staged { book: self.0.book()?.as_ref().clone() }))
    }
}

struct Staged {
    book: Book,
}

impl StagedFold for Staged {
    fn precommit(&mut self, record: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        let (Some(bus), Some(journal)) = (record.origin(), record.journal()) else { return Ok(()) };
        let entry = Origin { bus: bus.clone(), journal: journal.clone() };
        // The handlers looked at the same rules before. What they accepted and the journal does
        // not, somebody else has changed in between.
        let ends = [WITHDRAW_REQUEST, REJECT_REQUEST].contains(&bus.command().name());
        let changed = |_| {
            BusError::Conflict(ConflictReason::HeadMoved, Detail::new("the request was changed meanwhile; look again"))
        };
        let hash = Digest::from_bytes(record.hash().0);
        let promoted_from = record.promoted_from().map(|d| Digest::from_bytes(d.0));
        let profile = ProfileEntry { origin: entry.bus.clone(), journal: entry.journal.clone(), promoted_from, hash };
        self.book.profile.precommit(&profile, events)?;
        let applied = self.book.apply(&entry, hash, events);
        if ends {
            applied.map_err(changed)
        } else {
            applied
        }
    }

    /// The next call sees that the journal has grown.
    fn install(self: Box<Self>) -> Result<(), BusError> {
        Ok(())
    }
}

// ------------------------------------------------------------------ handlers

type ReadFn = fn(&Ledger, &CValue, &HandlerCtx) -> Result<CValue, BusError>;

struct Read {
    ledger: Arc<Ledger>,
    read: ReadFn,
}

impl Handler for Read {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        Ok((Vec::new(), Some((self.read)(&self.ledger, params.value(), ctx)?)))
    }
}

/// A handler of `fid-bus` that looks for the request it is about in the view it gets.
struct OnRequest<H> {
    ledger: Arc<Ledger>,
    inner: H,
}

impl<H: Handler> Handler for OnRequest<H> {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let book = self.ledger.book()?;
        self.inner.run(&book.requests.view(view.head()), params, ctx)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        Ok((self.run(view, params, ctx)?, Some(CValue::Obj(Default::default()))))
    }
}

/// `request.file_request@1` is the name of the entry that the bus writes when it does not run what
/// an agent asked for. Nobody calls it.
struct WrittenByTheBus;

impl Handler for WrittenByTheBus {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let d = "a request is filed by calling the command that needs a person, not by this one; approving one is not \
                 possible in this program yet";
        Err(BusError::Policy(PolicyReason::ClassForbidden, Detail::new(d)).into())
    }
}

/// `fid-bus`: the requests of agents.
pub(crate) fn requests(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let ledger = || Arc::clone(&parts.ledger);
    for def in projection::command_defs().map_err(|e| invariant(&e.to_string()))? {
        let handler: Box<dyn Handler> = match def.id.as_str() {
            LIST_REQUESTS => Box::new(Read {
                ledger: ledger(),
                read: |ledger, params, ctx| list_requests(&ledger.book()?.requests, ctx.principal(), params),
            }),
            WITHDRAW_REQUEST => Box::new(OnRequest { ledger: ledger(), inner: WithdrawHandler }),
            REJECT_REQUEST => Box::new(OnRequest { ledger: ledger(), inner: RejectHandler }),
            FILE_REQUEST => Box::new(WrittenByTheBus),
            other => return Err(invariant(&format!("no handler for {other}"))),
        };
        set.register(def, handler)?;
    }
    Ok(())
}

/// `fid-profile-cmd`: the governance profile of the project.
pub(crate) fn profile(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let source: Arc<dyn ProfileSource> = parts.ledger.clone();
    let files: Arc<dyn TenantFiles> = Arc::new(RootFiles::new(parts.free.roots.as_ref().clone()));
    fid_profile_cmd::register(set, &source, &files)
}

fn meanings(ledger: &Ledger, _: &CValue, ctx: &HandlerCtx) -> Result<CValue, BusError> {
    let (profile, _) = ledger.book()?.profile.active()?;
    let catalogue = MeaningCatalogue::from_profile(profile.document()).map_err(|e| invariant(&e.to_string()))?;
    let ctx = EsigCtx { principal: ctx.principal(), catalogue: &catalogue };
    list_meanings(&ctx, ListMeaningsParams {}).map(|r| r.to_value()).map_err(|e| invariant(&e.to_string()))
}

/// `fid-esig`: the meanings of a signature under the profile of the project.
pub(crate) fn esig(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in fid_esig::command_defs().map_err(|e| invariant(&e.to_string()))? {
        set.register(def, Box::new(Read { ledger: Arc::clone(&parts.ledger), read: meanings }))?;
    }
    Ok(())
}

fn qualification(ledger: &Ledger, params: &CValue, _: &HandlerCtx) -> Result<CValue, BusError> {
    let refusal = |e: QualError| {
        let detail = Detail::new(&e.to_string());
        match e {
            QualError::RecordNotFound { .. } => BusError::NotFound(NotFoundReason::UnknownEntity, detail),
            QualError::BadParams { .. } => BusError::Validation(ValidationReason::Schema, detail),
            _ => invariant(&e.to_string()),
        }
    };
    let call = ShowRecordCall::from_value(params).map_err(refusal)?;
    let journal = ledger.records()?;
    match &call.id {
        Some(id) => journal.get_record(id).map(|e| e.record.to_value()).map_err(refusal),
        None => Ok(journal.status(env!("CARGO_PKG_VERSION")).to_value()),
    }
}

/// `fid-qual`: whether this version of the program was qualified, by the runs in this project.
pub(crate) fn qual(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let defs = fid_qual::record::command_defs().map_err(|e| invariant(&e.to_string()))?;
    let def = defs.into_iter().find(|d| d.id == "validate.show_record");
    let def = def.ok_or_else(|| invariant("no definition of validate.show_record"))?;
    set.register(def, Box::new(Read { ledger: Arc::clone(&parts.ledger), read: qualification }))
}
