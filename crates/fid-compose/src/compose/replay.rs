//! `journal.replay_exact@1`: runs the recorded changes of a project again (spec nodes
//! `CORE.RPL.EXEC.REPORT` and `CORE.RPL.EXEC.LOOP`).
//!
//! `fid_replay::replay_span` walks the branch and compares; this module is the bus it runs on. For
//! each entry it rebuilds the project as it was at the entry's logical parent, gives the recorded
//! parameters to the same handler as a dry run of a real bus, and works out the outputs as a commit
//! would. So every number is computed again, and events and outputs are compared bit by bit.
//!
//! # What a replay cannot draw again
//!
//! A handler that makes a new element draws an ID from the clock and from random bits. The journal
//! does not record those draws, but the ID itself is in the event. So the new IDs of the recorded
//! event are handed to the handler in the order in which they stand there, and the report says how
//! many ([`Taken`]). This cannot turn a different result into a match: only an ID is taken over, and
//! an event with any other difference still differs. If more than one ID was taken and the events
//! differ, the order may be what is wrong, so the entry is `NOT_REPLAYABLE` instead of `DIVERGENT`.
//!
//! # Who runs it
//!
//! Some events name the principal that made them. A recorded change of a script or an agent runs on a
//! port of that kind with the recorded identity. Nothing here can be a person: that takes a
//! confirmation. A change that a person recorded runs as a script of the same identity, and in the
//! event of a new container the kind is then put back as the entry has it ([`as_recorded`]).
//!
//! # What is not replayed
//!
//! Only commands of [`DOMAINS`], whose handlers depend on nothing but the project state, the
//! parameters, the principal and new IDs. The compound constructions also read geometry that the
//! program supplied and the journal does not hold, so they are left out. Every other change is `NOT_REPLAYABLE` with the reason. None of these
//! domains makes conformance decisions; a domain that does may only be added together with the
//! recorded decisions, which `StoreSpanSource` does not supply.

use super::*;
use fid_bus::error::{NotFoundReason, ValidationReason};
use fid_bus::handler::CancelToken;
use fid_bus::port::{LocalPort, SessionHost};
use fid_bus::principal::{ClientId, OsUser, SessionId};
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_journal::replay::REPORT_SCHEMA;
use fid_journal::{Field, HeaderBody};
use fid_journal_cmd::{ReplayQuery, ReplaySource as ReplayHost};
use fid_project::id::{Bits, IdError};
use fid_registry::lifecycle::LifecycleDecl;
use fid_replay::run::{
    replay_span, span_to_recorded_span, BusStepError, CancelCheck, DispatchOutput, RecordedOutput, ReplayBus,
    ReplayCatalog, ReplayConfig, ReplayDispatchContext, ReplayEntry, ReplayLimits, ReplayRun, Requester, RunError,
    ScratchSink, Span, SpanSource, StepError, StepRecord, StoreBlobSource, StoreSpanSource,
};
use fid_replay::{DocState, EventBody, FoldError, ObservationSource as Observations, ReplayOutcome};
use std::cell::RefCell;
use std::collections::VecDeque;

/// The domains whose changes can be replayed.
const DOMAINS: [&str; 4] = ["construct", "fit", "geo", "project"];
/// Most entries of one replay. The bus cannot interrupt a command yet, so its work is bounded here.
const MAX_ENTRIES: usize = 10_000;
/// Earlier states that are kept. They share what did not change.
const MAX_STATES: usize = 64;
/// Principals whose port is kept open.
const MAX_PORTS: usize = 64;

// ------------------------------------------------------------------ the IDs

/// Gives out the new IDs of a recorded entry, in order. It draws nothing itself.
#[derive(Default)]
struct Taken {
    ids: VecDeque<Uuid>,
    given: usize,
    /// Something was asked for that the recording does not hold.
    short: bool,
}

impl Taken {
    fn missing<T>(&mut self) -> Result<T, IdError> {
        self.short = true;
        Err(IdError::ObservationUnavailable)
    }
}

impl ObservationSource for Taken {
    fn now_ms(&mut self) -> Result<u64, IdError> {
        self.missing()
    }

    fn random_bits(&mut self, _n: u32) -> Result<Bits, IdError> {
        self.missing()
    }

    fn draw_v7(&mut self) -> Result<(u64, Bits), IdError> {
        let Some(id) = self.ids.pop_front() else { return self.missing() };
        self.given += 1;
        let n = id.as_u128();
        let random = (((n >> 64) & 0xfff) << 62) | (n & ((1 << 62) - 1));
        let ms = u64::try_from(n >> 80).map_err(|_| IdError::BadObservation)?;
        Ok((ms, Bits::new(fid_project::id::V7_RANDOM_BITS, random)?))
    }
}

/// The UUIDv7 texts in `value`, in the order of its canonical form, each once.
fn ids_in(value: &CValue, out: &mut Vec<Uuid>) {
    match value {
        CValue::Str(s) => {
            if let Ok(id) = Uuid::parse(s) {
                if (id.as_u128() >> 76) & 0xf == 7 && !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        CValue::Arr(items) => items.iter().for_each(|v| ids_in(v, out)),
        CValue::Obj(o) => o.values().for_each(|v| ids_in(v, out)),
        _ => {}
    }
}

// ------------------------------------------------------------------ the bus

/// The journal of the replay bus. Its head is the entry whose change is replayed; nothing is
/// appended to it.
struct Still(Mutex<Digest>);

impl Still {
    fn head(&self) -> Result<Option<Digest>, BusError> {
        let head = *self.0.lock().map_err(|_| poisoned())?;
        Ok(Some(head).filter(|h| *h != GENESIS_PREV))
    }
}

impl RecordJournal for Still {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        Ok(self.head()?.map(|h| (1, h)))
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        if branch == WORKING_BRANCH {
            self.head()
        } else {
            Ok(None)
        }
    }

    fn append(&self, _req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        Err(AppendFailure { error: invariant("a replay writes nothing"), outcome: AppendOutcome::NotAppended })
    }
}

/// The ports, and what the next entries start from, kept to save reading the journal from its start
/// each time.
#[derive(Default)]
struct Steps {
    /// By kind and identity of the principal.
    ports: BTreeMap<(&'static str, String, Option<String>), LocalPort>,
    /// The states after the last entries, by the hash of the entry.
    states: VecDeque<(Digest, Held)>,
    /// New IDs taken from the events, by sequence.
    taken: BTreeMap<u64, usize>,
}

struct Replay<'a> {
    past: &'a Past,
    bus: Arc<LocalBus>,
    /// The commands that read what the recording program supplied.
    supplied: BTreeSet<String>,
    entries: BTreeMap<u64, &'a ReplayEntry>,
    state: Arc<ProjectState>,
    journal: Arc<Still>,
    ids: Arc<Mutex<Taken>>,
    steps: RefCell<Steps>,
}

fn cannot(why: impl fmt::Display) -> BusStepError {
    BusStepError::new(BusStepError::NOT_REPLAYABLE, why.to_string())
}

/// The recorded events of an entry whose payload the loop has verified.
fn recorded_events(entry: &ReplayEntry) -> Result<Vec<Event>, BusStepError> {
    let events = entry.payload.as_ref().and_then(|p| p.values.get(&Field::Events));
    let Some(CValue::Arr(events)) = events else { return Err(cannot("the recorded events are not in the project")) };
    events.iter().map(|e| Event::from_value(e.clone())).collect::<Result<_, _>>().map_err(cannot)
}

/// The replayed `events` of a change that a person recorded and a script ran again: a new container
/// says who made it. Only the kind of exactly that principal is put back, so whatever else differs
/// still does.
fn as_recorded(events: &mut [CValue], identity: &str) {
    let principal = |kind: &str| object(vec![("id", text(identity)), ("kind", text(kind))]);
    for event in events {
        let CValue::Obj(event) = event else { continue };
        if event.get("type") != Some(&text(CONTAINER_CREATED)) {
            continue;
        }
        if let Some(CValue::Obj(body)) = event.get_mut("body") {
            if body.get("created_by") == Some(&principal("script")) {
                body.insert("created_by".to_string(), principal("human"));
            }
        }
    }
}

impl Replay<'_> {
    /// Runs one call as a dry run for the principal of `entry`; also whether a person recorded it,
    /// and the identity.
    fn call(
        &self,
        steps: &mut Steps,
        entry: &ReplayEntry,
        call: &BusCall,
    ) -> Result<(ApiReply, bool, String), BusStepError> {
        let identity = entry.payload.as_ref().and_then(|p| p.values.get(&Field::Identity));
        let Some(CValue::Str(identity)) = identity else {
            return Err(cannot("who recorded the entry is not in the project"));
        };
        let recorded = entry.header.principal.kind;
        let (name, kind) = match recorded {
            fid_types::PrincipalKind::Script | fid_types::PrincipalKind::Human => ("script", PortKind::Cli),
            fid_types::PrincipalKind::Agent => ("agent", PortKind::Mcp),
            other => return Err(cannot(format!("a change of a {other} principal is not replayed"))),
        };
        let person = recorded == fid_types::PrincipalKind::Human;
        // An agent works for an account. An entry from before D-072 has only the account.
        let account = match entry.payload.as_ref().and_then(|p| p.values.get(&Field::OnBehalfOf)) {
            Some(CValue::Obj(o)) => match o.get("id") {
                Some(CValue::Str(id)) => Some(id.clone()),
                _ => return Err(cannot("for whom the entry was recorded cannot be read")),
            },
            _ => None,
        };
        let key = (name, identity.clone(), account.clone());
        if !steps.ports.contains_key(&key) {
            if steps.ports.len() >= MAX_PORTS {
                steps.ports.clear();
            }
            steps.ports.insert(key.clone(), self.open(kind, identity, account.as_deref()).map_err(cannot)?);
        }
        let port = steps.ports.get_mut(&key).ok_or_else(|| cannot("the replay has no port"))?;
        Ok((port.call(call), person, identity.clone()))
    }

    fn open(&self, kind: PortKind, identity: &str, account: Option<&str>) -> Result<LocalPort, BusError> {
        let bad = |what: &str, why: String| invariant(&format!("{what}: {why}"));
        let user =
            OsUser::new(account.unwrap_or(identity)).map_err(|e| bad("the recorded identity", format!("{e:?}")))?;
        let host = Arc::new(SessionHost::new(user, None, Box::new(SystemUpgradeClock))?);
        let label = SessionId::new("fid-compose/replay").map_err(|e| bad("session label", format!("{e:?}")))?;
        let bus = Arc::clone(&self.bus);
        let port = if kind == PortKind::Mcp {
            let client = |name| ClientId::new(name).map_err(|e| bad("agent name", format!("{e:?}")));
            match account {
                Some(_) => host.open_agent(label, client(identity)?, bus),
                None => host.open_agent_as_account(label, client("replay")?, bus),
            }
        } else {
            // A script: nobody has confirmed anything.
            host.open(kind, label, bus)
        };
        port.map_err(|e| bad("the replay port", e.detail().to_string()))
    }

    fn before(&self, steps: &Steps, parent: Digest) -> Result<Held, BusStepError> {
        match steps.states.iter().find(|(at, _)| *at == parent) {
            Some((_, held)) => Ok(held.clone()),
            _ => self.past.at(&parent).map_err(|e| cannot(format!("the state before the entry: {e}"))),
        }
    }

    fn run(&self, ctx: &ReplayDispatchContext<'_, '_>) -> Result<DispatchOutput, BusStepError> {
        let command = &ctx.call.command;
        let domain = command.as_str().split('.').next().unwrap_or_default();
        if !DOMAINS.contains(&domain) {
            return Err(cannot(format!("commands of the domain {domain} are not replayed yet")));
        }
        if self.supplied.contains(command.as_str()) {
            return Err(cannot("the command reads geometry that the recording program supplied, not the project"));
        }
        let seq = ctx.observations.seq();
        let entry = self.entries.get(&seq).ok_or_else(|| cannot("the entry is not in the span"))?;
        let recorded = recorded_events(entry)?;
        let parent = entry.header.logical_parent.unwrap_or(GENESIS_PREV);
        let mut steps = self.steps.borrow_mut();
        let before = self.before(&steps, parent)?;
        // The next entry starts from what was recorded, whatever this replay gives.
        let mut after = before.clone();
        if after.apply(&recorded).and_then(|()| after.note_operations(entry.header.hash, &recorded)).is_ok() {
            if steps.states.len() >= MAX_STATES {
                steps.states.pop_front();
            }
            steps.states.push_back((entry.header.hash, after));
        }

        let mut known = Vec::new();
        ids_in(&ctx.call.args, &mut known);
        let mut ids = Vec::new();
        recorded.iter().for_each(|e| ids_in(e.body(), &mut ids));
        ids.retain(|id| !known.contains(id) && before.body(id).is_none());

        let locked = |_| cannot("a lock of the replay is poisoned");
        *self.ids.lock().map_err(|_| locked(()))? = Taken { ids: ids.into(), ..Taken::default() };
        *self.journal.0.lock().map_err(|_| locked(()))? = parent;
        {
            let mut cell = self.state.cell.lock().map_err(|_| locked(()))?;
            (cell.held, cell.at) = (before.clone(), parent);
        }
        let call = BusCall { command: command.clone(), params: ctx.call.args.clone(), dry_run: true };
        let (reply, person, identity) = self.call(&mut steps, entry, &call)?;
        let (given, short) = {
            let taken = self.ids.lock().map_err(|_| locked(()))?;
            (taken.given, taken.short)
        };
        steps.taken.insert(seq, given);
        if short {
            return Err(cannot("the command draws a value that the journal does not record"));
        }
        let mut events = match reply {
            ApiReply::DryRun { result: CValue::Obj(mut o) } => match o.remove("events") {
                Some(CValue::Arr(events)) => events,
                _ => return Err(cannot("the command would file a request instead of running")),
            },
            // An input that the state does not hold: it came from outside the journal.
            ApiReply::Failed(e) if e.code() == "not_found" => {
                return Err(cannot(format!("an input is missing: {}", e.detail())))
            }
            // The recorded call succeeded, so this is a difference.
            ApiReply::Failed(e) => return Err(BusStepError::new(e.code(), format!("{}: {}", e.reason(), e.detail()))),
            _ => return Err(cannot("a dry run of the command gives no events")),
        };
        // The bus opens the branch of an agent with its first change, in front of the command's events.
        // What that event has to say follows from the header; that of the dry run names the replay.
        let opens = |e: &CValue| matches!(e, CValue::Obj(o) if o.get("type") == Some(&text("BranchCreated")));
        events.retain(|e| !opens(e));
        if recorded.first().is_some_and(|e| e.type_id().as_str() == "BranchCreated") {
            let body = object(vec![("from", text(&parent.to_string())), ("name", text(&entry.header.branch))]);
            events.insert(0, object(vec![("body", body), ("type", text("BranchCreated"))]));
        }
        if person {
            as_recorded(&mut events, &identity);
        }
        if given > 1 && events != recorded.iter().map(Event::to_value).collect::<Vec<_>>() {
            return Err(cannot(format!(
                "the events differ, and the order in which the command drew its {given} IDs is not recorded"
            )));
        }

        let replayed: Vec<Event> =
            events.iter().map(|e| Event::from_value(e.clone())).collect::<Result<_, _>>().map_err(cannot)?;
        let mut now = before.clone();
        let failed = |e: BusError| BusStepError::new("replayed_events", e.to_string());
        now.apply(&replayed).map_err(failed)?;
        let outputs = outputs_between(&before, &now, &replayed).map_err(failed)?;
        let outputs = outputs
            .into_iter()
            .map(|o| {
                let kind = o.entity.unwrap_or_else(|| "output".to_string());
                RecordedOutput::new(kind, None, fid_types::Digest::from_bytes(o.digest.0))
            })
            .collect();
        Ok(DispatchOutput { events, outputs, ..DispatchOutput::default() })
    }
}

impl ReplayBus for Replay<'_> {
    fn execute(&self, ctx: ReplayDispatchContext<'_, '_>) -> Result<DispatchOutput, BusStepError> {
        self.run(&ctx)
    }
}

/// The state that the loop keeps for its caller. Here it is a digest of the events so far: the state
/// of the project is rebuilt for every entry.
#[derive(Clone)]
struct Trail(fid_types::Digest);

impl DocState for Trail {
    fn apply(&mut self, event: &EventBody) -> Result<(), FoldError> {
        let mut bytes = self.0.to_bytes().to_vec();
        bytes.extend(to_canonical_bytes(event).map_err(|e| FoldError::ApplyFailed { detail: e.to_string() })?);
        self.0 = fid_types::Digest::from_bytes(digest_bytes(&bytes).0);
        Ok(())
    }

    fn digest(&self) -> fid_types::Digest {
        self.0
    }

    fn encode(&self) -> Vec<u8> {
        self.0.to_bytes().to_vec()
    }

    fn decode(bytes: &[u8], _format: u32) -> Result<Self, FoldError> {
        let bytes = bytes.try_into().map_err(|_| FoldError::DecodeFailed { detail: "not a digest".to_string() })?;
        Ok(Trail(fid_types::Digest::from_bytes(bytes)))
    }

    fn format_version() -> u32 {
        1
    }
}

struct Cancelled<'a>(&'a CancelToken);

impl CancelCheck for Cancelled<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

// ------------------------------------------------------------------ the command

/// Replays the journal of one open project.
pub(super) struct Replayer {
    pub(super) composition: Composition,
    pub(super) past: Past,
    /// The parts of the project's own bus. What depends on its state is replaced.
    pub(super) parts: ProjectParts,
}

fn run_error(e: &RunError) -> BusError {
    match e {
        RunError::InvalidSpan(why) => BusError::Validation(ValidationReason::BadRange, Detail::new(why)),
        RunError::LimitExceeded(why) => BusError::Validation(ValidationReason::InputLimit, Detail::new(why)),
        e => invariant(&format!("replay: {e}")),
    }
}

impl Replayer {
    /// The bus that runs the replayed commands: the handlers of the project over a state that each
    /// step sets, a journal that refuses every append, and `ids` in place of clock and random bits.
    fn bus(
        &self,
        state: &Arc<ProjectState>,
        journal: &Arc<Still>,
        ids: &Arc<Mutex<Taken>>,
    ) -> Result<Arc<LocalBus>, BusError> {
        let tree_state = Arc::clone(state);
        let parts = ProjectParts {
            revisions: None,
            scan: self.parts.scan.clone(),
            geometry: Arc::clone(state) as Arc<dyn GeometryHost>,
            tree: Some(Arc::new(move |view| {
                let mut cell = tree_state.cell.lock().map_err(|_| poisoned())?;
                let held = tree_state.held_at(&mut cell, view.head())?;
                held.map(|h| Arc::clone(&h.tree)).ok_or_else(|| invariant("the replayed state is not that of the call"))
            })),
            namespace: self.parts.namespace,
            project: self.parts.project,
            ids: Arc::clone(ids) as fid_project_cmd::SharedSource,
            branch: WORKING_BRANCH.to_string(),
            branches: Arc::new(NoProjectJournal),
            diffs: Arc::new(NoProjectJournal),
            history: Arc::new(NoProjectJournal),
            entries: Arc::new(NoProjectJournal),
            seen: None,
            undo: Arc::new(NoProjectJournal),
            replay: None,
            free: self.parts.free.clone(),
        };
        let handlers = self.composition.project_handlers(&parts)?;
        let record: Arc<dyn RecordJournal> = Arc::clone(journal) as Arc<dyn RecordJournal>;
        let activity = ActivityLog::nowhere(self.composition.manifests);
        let bus = self.composition.bus(handlers, record, None, router_for(WORKING_BRANCH, None)?, activity)?;
        Ok(Arc::new(LocalBus::new(bus, Arc::clone(state) as Arc<dyn CallParts>, None)))
    }

    fn span(&self, query: &ReplayQuery) -> Result<Span, BusError> {
        let ends = self
            .past
            .store
            .read(|conn| {
                conn.query_row(
                    "SELECT min(seq), max(seq) FROM entries WHERE stream = ?1 AND branch = ?2",
                    [RECORD_STREAM, query.branch.as_str()],
                    |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)),
                )
            })
            .map_err(storage)?;
        let seq = |n: i64| u64::try_from(n).map_err(|_| invariant("a sequence is negative"));
        let (Some(first), Some(last)) = ends else {
            let table = replay_branches_store(&self.past.store, RECORD_STREAM).map_err(|e| journal_error(&e))?;
            if table.get(&query.branch).is_some() {
                let detail = format!("the branch {} has no entries of its own to replay", query.branch);
                return Err(BusError::Validation(ValidationReason::BadRange, Detail::new(&detail)));
            }
            let detail = format!("there is no entry on a branch {}", query.branch);
            return Err(BusError::NotFound(NotFoundReason::UnknownBranch, Detail::new(&detail)));
        };
        let (first, last) = (seq(first)?, seq(last)?);
        let (from, to) = (query.from_seq.unwrap_or(first), query.to_seq.unwrap_or(last));
        if from < first || to > last {
            let detail = format!("the branch {} has the entries {first} to {last}", query.branch);
            return Err(BusError::Validation(ValidationReason::BadRange, Detail::new(&detail)));
        }
        Span::new(query.branch.as_str(), from, to).map_err(|e| run_error(&e))
    }
}

impl ReplayHost for Replayer {
    fn replay(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError> {
        let span = self.span(query)?;
        let source = StoreSpanSource::from_store(&self.past.store);
        let entries = source.entries(&span).map_err(|e| run_error(&e))?;
        if entries.len() > MAX_ENTRIES {
            let detail =
                format!("one replay takes at most {MAX_ENTRIES} entries; name a part with from_seq and to_seq");
            return Err(BusError::Validation(ValidationReason::InputLimit, Detail::new(&detail)));
        }
        let recorded = span_to_recorded_span(&entries).map_err(|e| run_error(&e))?;
        let blobs = StoreBlobSource::new(self.past.store.blobs());
        let observations = Observations::new(&recorded, &blobs);

        let mut catalog = ReplayCatalog::new();
        for (id, def) in &self.composition.defs {
            let decl = LifecycleDecl::from_def(def).map_err(|e| invariant(&format!("{id}: {e}")))?;
            catalog.register_decl(&decl).map_err(|e| run_error(&e))?;
        }

        let journal = Arc::new(Still(Mutex::new(GENESIS_PREV)));
        let ids = Arc::new(Mutex::new(Taken::default()));
        let empty = self.past.at(&GENESIS_PREV).or_else(|_| self.past.now(WORKING_BRANCH))?;
        let state = Arc::new(ProjectState {
            cell: Mutex::new(Cell { held: empty, pending: 0, at: GENESIS_PREV, agents: BTreeMap::new() }),
            sessions: None,
            journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
            branch: WORKING_BRANCH.to_string(),
            unborn: GENESIS_PREV,
            past: None,
            reads_only: true,
        });
        let bus = Replay {
            past: &self.past,
            entries: entries.iter().map(|e| (e.header.seq, e)).collect(),
            bus: self.bus(&state, &journal, &ids)?,
            supplied: fid_construct_cmd::compound::command_defs()
                .map_err(|e| invariant(&format!("constructions: {e}")))?
                .iter()
                .map(|d| format!("{}@{}", d.id, d.major))
                .collect(),
            steps: RefCell::default(),
            state,
            journal,
            ids,
        };
        let mut sink = ScratchSink::default();
        let run = replay_span(
            span,
            &source,
            &observations,
            &catalog,
            &bus,
            Requester::new(fid_types::PrincipalKind::Script, "fid").map_err(|e| run_error(&e))?,
            Trail(fid_types::Digest::from_bytes(GENESIS_PREV.0)),
            &mut sink,
            &Cancelled(cancel),
            ReplayConfig {
                replay_kernel: fid_types::Digest::from_bytes(self.composition.manifests.kernel.0),
                // The journal does not say on which platform it was written, so nothing is excused.
                same_platform_class: true,
                limits: ReplayLimits::default(),
            },
        )
        .map_err(|e| run_error(&e))?;
        let taken = bus.steps.into_inner().taken;
        self.report(&run, &entries, &observations, &taken)
    }
}

// ------------------------------------------------------------------ the report

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// Why a step is not `IDENTICAL`.
fn reason(step: &StepRecord) -> String {
    match &step.error {
        Some(StepError::MissingItem(why)) => why.clone(),
        Some(e) => e.to_string(),
        None if step.events_differ => "the replayed events differ from the recorded ones".to_string(),
        None => "the replayed outputs differ from the recorded ones".to_string(),
    }
}

impl Replayer {
    fn report(
        &self,
        run: &ReplayRun,
        entries: &[ReplayEntry],
        observations: &Observations<'_>,
        taken: &BTreeMap<u64, usize>,
    ) -> Result<CValue, BusError> {
        let bad = |e: &dyn fmt::Display| invariant(&format!("replay: {e}"));
        // No quantity has a tolerance here: exact is exact.
        let exact: BTreeMap<String, fid_replay::Tolerance> = BTreeMap::new();
        let outcomes = run.classify_all(&exact, Some(observations)).map_err(|e| bad(&e))?;
        let aggregate = run.aggregate_outcome(&exact, Some(observations)).map_err(|e| bad(&e))?;
        let number = |n: u64| CValue::Str(n.to_string());
        let mut items = Vec::new();
        let mut first = None;
        for (step, result) in run.steps.iter().zip(&outcomes) {
            let mut item = vec![
                ("seq", number(step.seq)),
                ("entry", text(step.entry_hash.as_str())),
                ("command", text(step.recorded_command.as_str())),
                ("outcome", text(result.outcome.as_str())),
                ("events_compared", CValue::Bool(step.events_compared)),
                ("ids_from_events", number(taken.get(&step.seq).copied().unwrap_or(0) as u64)),
            ];
            if step.events_compared {
                item.push(("events_differ", CValue::Bool(step.events_differ)));
            }
            if result.outcome != ReplayOutcome::Identical {
                item.push(("reason", text(&reason(step))));
            }
            if result.outcome == ReplayOutcome::Divergent && first.is_none() {
                first = Some(step.seq);
            }
            items.push(object(item));
        }
        let replayed: BTreeSet<u64> = run.steps.iter().map(|s| s.seq).collect();
        let last = entries.iter().map(|e| e.header.seq).max().filter(|_| !run.cancelled);
        let reached = last.or_else(|| replayed.last().copied()).unwrap_or(0);
        let at = entries.iter().find(|e| e.header.seq == reached).map_or(GENESIS_PREV, |e| e.header.hash);
        let skipped = entries
            .iter()
            .filter(|e| !replayed.contains(&e.header.seq) && e.header.seq <= reached)
            .map(|e| {
                let kind = match &e.header.body {
                    HeaderBody::Command(c) => format!("{}@{}", c.id, c.major),
                    _ => e.header.kind().as_str().to_string(),
                };
                object(vec![("seq", number(e.header.seq)), ("kind", text(&kind))])
            })
            .collect();
        let recorded = |of: fn(&Manifests) -> Digest| {
            let all: BTreeSet<String> = entries.iter().map(|e| of(&e.header.manifests).to_string()).collect();
            CValue::Arr(all.iter().map(|d| text(d)).collect())
        };
        let used = &self.composition.manifests;
        let attested = !entries.is_empty()
            && entries.iter().all(|e| fid_journal::same_attested_kernel(&e.header.manifests.kernel, &used.kernel));
        let mut report = vec![
            ("schema", text(REPORT_SCHEMA)),
            ("mode", text("exact")),
            ("branch", text(&run.span.branch)),
            ("head", text(&at.to_string())),
            ("from_seq", number(run.span.from_seq)),
            ("to_seq", number(run.span.to_seq)),
            (
                "registry",
                object(vec![("recorded", recorded(|m| m.registry)), ("used", text(&used.registry.to_string()))]),
            ),
            (
                "kernel",
                object(vec![
                    ("recorded", recorded(|m| m.kernel)),
                    ("used", text(&used.kernel.to_string())),
                    ("attested", CValue::Bool(attested)),
                ]),
            ),
            // A replay shows that the results follow from what was recorded, not that the recording is
            // true. Nothing here checks a signature or knows a head that the reader trusts (D-076).
            ("signature", text("not_checked")),
            ("trusted_head", text("not_checked")),
            ("aggregate", text(aggregate.as_str())),
            ("cancelled", CValue::Bool(run.cancelled)),
            ("entries", CValue::Arr(items)),
            ("skipped", CValue::Arr(skipped)),
        ];
        if let Some(seq) = first {
            report.push(("first_divergence", number(seq)));
        }
        Ok(object(report))
    }
}
