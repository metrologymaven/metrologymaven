//! Runs the recorded changes of a project again and compares them (spec nodes
//! `CORE.RPL.EXEC.REPORT` and `CORE.RPL.EXEC.LOOP`).
//!
//! `fid_replay::replay_span` walks the branch and compares; this module is the bus it runs on. Every
//! change goes the whole way of a command, through its handler to the commit, as whoever recorded it
//! and with the clock, random bits, files and salts that its entry holds. The journal at the end
//! ([`Capture`]) takes the finished entry and appends nothing. So events, outputs and decisions are
//! computed again, and compared bit by bit.
//!
//! # Where it runs
//!
//! Some commands read the journal or the blob store of their project. They get a [`Scratch`]
//! project in a temporary folder, which holds what the recorded project held when the command ran.
//! It grows entry by entry, always by the recorded entry and never by the replayed one. The
//! recorded project is only read. An approved root that a command names is an empty folder in there
//! too, and an input file is the recorded copy, so nothing else of the computer is reached.
//!
//! # As whom
//!
//! A change of a script runs as a script of the recorded identity. Nothing here can be a person: that
//! takes a confirmation, and no program gives itself one. A change that a person recorded runs as a
//! script of the same identity too. In the event of a new container the kind is then put back as the
//! entry has it ([`as_recorded`]). If anything else differs, or the command refuses a script, nobody can
//! tell whether that is why, and the entry is `NOT_REPLAYABLE`. Changes of agents are not replayed yet:
//! this composition has no agent sessions.
//!
//! # What is not replayed
//!
//! A command that is not [audited](crate::observe::AUDITED) in this program, whatever its entry says
//! of itself, and one whose entry lacks an input. Each is `NOT_REPLAYABLE` with the reason.

use super::*;
use fid_bus::error::{NotFoundReason, ValidationReason};
use fid_bus::handler::CancelToken;
use fid_bus::port::{LocalPort, SessionHost};
use fid_bus::principal::{OsUser, SessionId};
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_journal::replay::REPORT_SCHEMA;
use fid_journal::{
    build, DraftBody, EntryDraft, EntryHeader, EntryKind, EntryPayload, Field, HeadMove, HeaderBody, RecordedSalts,
    ReplayRecord,
};
use fid_journal_cmd::{ReplayQuery, ReplaySource as ReplayHost};
use fid_registry::lifecycle::LifecycleDecl;
use fid_replay::run::{
    replay_span, span_to_recorded_span, BusStepError, CancelCheck, DispatchOutput, RecordedOutput, ReplayBus,
    ReplayCatalog, ReplayConfig, ReplayDispatchContext, ReplayEntry, ReplayLimits, Requester, RunError, ScratchSink,
    Span, SpanSource, StepError, StepRecord, StoreBlobSource, StoreSpanSource,
};
use fid_replay::{
    DocState, EventBody, FoldError, ObservationKind, ObservationSource as Observations, ReplayOutcome, Tolerance,
};
use fid_store::cas::CasError;
use fid_store::Value;
use std::cell::RefCell;
use std::collections::VecDeque;

/// Most entries of one replay. A longer branch is replayed in parts, with `from_seq` and `to_seq`.
const MAX_ENTRIES: u64 = 10_000;
/// How many sequence numbers are read at a time: their entries are held in memory.
const WINDOW: u64 = 64;
/// Earlier states that are kept, for a change after an undo. They share what did not change.
const MAX_STATES: usize = 64;
/// Bytes of payloads that are read at a time, unless one entry has more.
const WINDOW_BYTES: u64 = 16 << 20;
/// Commands that are folded again, over the whole replay, for states that are not kept any more.
const MAX_REFOLDED: u64 = 1_000_000;
/// Principals whose port is kept open.
const MAX_PORTS: usize = 64;

/// What the bus of a replay has in place of that of an open project ([`Composition::compose`]).
pub(super) struct Again {
    pub(super) namespace: Uuid,
    pub(super) identified: bool,
    pub(super) journal: Arc<dyn RecordJournal>,
    pub(super) table: Arc<BranchHook>,
    pub(super) tree: Arc<Mutex<UndoTree>>,
    pub(super) env: Arc<dyn BusEnv>,
}

// ------------------------------------------------------------------ the scratch project

/// The recorded project as it was at some entry, in a temporary folder.
struct Scratch {
    store: Arc<Store>,
    /// Where the approved roots of the commands are.
    roots: PathBuf,
    /// The last sequence that is in it.
    last: u64,
    /// Goes last: the store has files in it.
    _dir: tempfile::TempDir,
}

/// A new folder for a replay, removed when it is dropped. Its name holds the process that made it.
pub(super) fn scratch_dir(parent: Option<&Path>) -> std::io::Result<tempfile::TempDir> {
    let name = format!("fid-replay-{}-", std::process::id());
    let mut builder = tempfile::Builder::new();
    builder.prefix(&name);
    match parent {
        Some(parent) => builder.tempdir_in(parent),
        None => builder.tempdir(),
    }
}

/// A row of `entries`.
struct Row {
    seq: i64,
    hash: String,
    stream: String,
    branch: String,
    kind: String,
    prev: Option<String>,
    header: Vec<u8>,
}

impl Scratch {
    /// In `parent`, or in the folder for temporary files.
    fn new(parent: Option<&Path>) -> Result<Scratch, BusError> {
        let failed = |e: &dyn fmt::Display| {
            BusError::Internal(InternalReason::Storage, Detail::new(&format!("the scratch project: {e}")))
        };
        let dir = scratch_dir(parent).map_err(|e| failed(&e))?;
        let store = Store::create(&dir.path().join("project")).map_err(|e| failed(&e))?;
        let roots = dir.path().join("roots");
        std::fs::create_dir(&roots).map_err(|e| failed(&e))?;
        Ok(Scratch { store: Arc::new(store), roots, last: 0, _dir: dir })
    }

    /// The first entry of `from` that is not in here yet, if its sequence is below `end`.
    fn next(&self, from: &Store, end: u64) -> Result<Option<Row>, BusError> {
        let bound = |n: u64| i64::try_from(n).map_err(|_| invariant("a sequence is out of range"));
        let (after, end) = (bound(self.last)?, bound(end)?);
        from.read(|conn| {
            let mut st = conn.prepare(
                "SELECT seq, hash, stream, branch, kind, prev_hash, header FROM entries \
                 WHERE seq > ?1 AND seq < ?2 ORDER BY seq LIMIT 1",
            )?;
            let mut rows = st.query_map([after, end], |r| {
                Ok(Row {
                    seq: r.get(0)?,
                    hash: r.get(1)?,
                    stream: r.get(2)?,
                    branch: r.get(3)?,
                    kind: r.get(4)?,
                    prev: r.get(5)?,
                    header: r.get(6)?,
                })
            })?;
            rows.next().transpose()
        })
        .map_err(storage)
    }

    /// Copies the entry in `row` with its blobs. A source file that the project has lost is left out:
    /// only its own entry needs it, and that is where it is reported.
    fn add(&mut self, from: &Store, row: Row) -> Result<(), BusError> {
        let blobs: Vec<(String, String)> = from
            .read(|conn| {
                let mut st = conn.prepare("SELECT role, digest FROM entry_blobs WHERE entry_hash = ?1")?;
                let rows = st.query_map([&row.hash], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect()
            })
            .map_err(storage)?;
        let failed = |e: &dyn fmt::Display| {
            let why = format!("entry {} cannot be read from the project: {e}", row.seq);
            BusError::Internal(InternalReason::Storage, Detail::new(&why))
        };
        let mut txn = self.store.transaction();
        let text = |s: &str| Value::Text(s.to_string());
        txn.insert(
            "entries",
            &[
                ("seq", Value::Integer(row.seq)),
                ("hash", text(&row.hash)),
                ("stream", text(&row.stream)),
                ("branch", text(&row.branch)),
                ("kind", text(&row.kind)),
                ("prev_hash", row.prev.as_deref().map_or(Value::Null, text)),
                ("header", Value::Blob(row.header)),
            ],
        );
        for (role, digest) in &blobs {
            let address = fid_types::Digest::parse(digest).map_err(|e| failed(&e))?;
            match self.store.blobs().carry(from.blobs(), &address) {
                Err(CasError::NotFound(_)) if role == fid_journal::append::ROLE_SOURCE => continue,
                other => other.map_err(|e| failed(&e))?,
            }
            txn.insert(
                "entry_blobs",
                &[("entry_hash", text(&row.hash)), ("role", text(role)), ("digest", text(digest))],
            );
        }
        txn.commit().map_err(|e| failed(&e))?;
        self.last = u64::try_from(row.seq).map_err(|_| invariant("a sequence is negative"))?;
        Ok(())
    }
}

/// The journal of the replay bus: that of the scratch project, except that it keeps the entry that a
/// command would have appended and appends nothing.
struct Capture {
    store: Arc<Store>,
    taken: Mutex<Option<EntryDraft>>,
}

impl RecordJournal for Capture {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        ReadOnlyJournal(Arc::clone(&self.store)).tail()
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        ReadOnlyJournal(Arc::clone(&self.store)).branch_head(branch)
    }

    fn append(&self, req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        let error = match self.taken.lock() {
            Ok(mut taken) => {
                *taken = Some(req.draft);
                invariant("a replay appends nothing")
            }
            Err(_) => poisoned(),
        };
        Err(AppendFailure { error, outcome: AppendOutcome::NotAppended })
    }
}

/// The time and the seed of a replayed call. The seed is the recorded one. The time goes into nothing
/// that is compared: what a handler puts in an event comes from its observations.
#[derive(Default)]
struct Env(AtomicU64);

impl BusEnv for Env {
    fn now(&self) -> fid_journal::EntryTime {
        SystemEnv.now()
    }

    fn seed(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    fn request_id(&self) -> Result<RequestId, BusError> {
        Err(invariant("a replay files no request"))
    }
}

// ------------------------------------------------------------------ the bus

/// What the replay of a head move gave.
struct Moved {
    seq: u64,
    entry: String,
    command: String,
    outcome: ReplayOutcome,
    reason: Option<String>,
}

struct Steps {
    scratch: Scratch,
    /// Why the scratch project ends here, once it could not be continued.
    broken: Option<String>,
    /// By identity of the principal.
    ports: BTreeMap<String, LocalPort>,
    /// The states after the last entries, by the hash of the entry.
    states: VecDeque<(Digest, Held)>,
    /// The entries since the branch table was read may have changed it.
    branched: bool,
    /// Commands folded again ([`MAX_REFOLDED`]).
    refolded: u64,
    moved: Vec<Moved>,
}

impl Steps {
    fn keep(&mut self, entry: Digest, state: Held) {
        if self.states.len() >= MAX_STATES {
            self.states.pop_front();
        }
        self.states.push_back((entry, state));
    }
}

struct Replay<'a> {
    composition: &'a Composition,
    past: &'a Past,
    cancel: &'a CancelToken,
    branch: String,
    /// The span; head moves before it are not replayed.
    from: u64,
    entries: RefCell<BTreeMap<u64, ReplayEntry>>,
    steps: RefCell<Steps>,
    /// After `steps`: a port keeps its bus, and the scratch project goes with both.
    bus: Arc<LocalBus>,
    state: Arc<ProjectState>,
    journal: Arc<Capture>,
    table: Arc<BranchHook>,
    /// Of the entries in the scratch project.
    tree: Arc<Mutex<UndoTree>>,
    env: Arc<Env>,
}

/// The events of a change that a person recorded and a script ran again: a new container says who made
/// it. Only the kind of exactly that principal is put back, so whatever else differs still does.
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

/// `error` for a change that a person recorded: it ran as a script, which may be the reason.
fn for_a_person(error: BusStepError) -> BusStepError {
    if error.code == BusStepError::NOT_REPLAYABLE {
        return error;
    }
    cannot(format!("a person recorded the change, and a replay runs it as a script: {}", error.message))
}

/// One recorded call.
struct Recalled<'a> {
    header: &'a EntryHeader,
    payload: &'a EntryPayload,
    call: BusCall,
    record: ReplayRecord,
    files: BTreeMap<[u8; 32], Arc<[u8]>>,
}

fn cannot(why: impl fmt::Display) -> BusStepError {
    BusStepError::new(BusStepError::NOT_REPLAYABLE, why.to_string())
}

fn differs(what: &str, why: impl fmt::Display) -> BusStepError {
    BusStepError::new(what, why.to_string())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn events_of(value: Option<&CValue>) -> Result<Vec<Event>, BusStepError> {
    let Some(CValue::Arr(events)) = value else { return Err(cannot("the recorded events are not in the project")) };
    events.iter().map(|e| Event::from_value(e.clone())).collect::<Result<_, _>>().map_err(cannot)
}

fn origin(header: &EntryHeader) -> EventOrigin {
    EventOrigin { principal: header.principal.kind, branch: header.branch.clone() }
}

impl<'a> Replay<'a> {
    fn new(
        composition: &'a Composition,
        past: &'a Past,
        cancel: &'a CancelToken,
        span: &Span,
        parent: Option<&Path>,
    ) -> Result<Replay<'a>, BusError> {
        let scratch = Scratch::new(parent)?;
        let tree = Arc::new(Mutex::new(UndoTree::new()));
        let journal = Arc::new(Capture { store: Arc::clone(&scratch.store), taken: Mutex::default() });
        let table = Arc::new(BranchHook::new(Branches::default()));
        let env = Arc::new(Env::default());
        let again = Again {
            namespace: past.namespace,
            identified: past.identified,
            journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
            table: Arc::clone(&table),
            tree: Arc::clone(&tree),
            env: Arc::clone(&env) as Arc<dyn BusEnv>,
        };
        let project = OpenedProject { inner: Inner::ReadOnly { store: Arc::clone(&scratch.store) } };
        let (composed, state) = composition.compose(project, Some(again))?;
        Ok(Replay {
            composition,
            past,
            cancel,
            branch: span.branch.clone(),
            from: span.from_seq,
            entries: RefCell::default(),
            steps: RefCell::new(Steps {
                scratch,
                broken: None,
                ports: BTreeMap::new(),
                states: VecDeque::new(),
                branched: true,
                refolded: 0,
                moved: Vec::new(),
            }),
            bus: Arc::clone(composed.bus()),
            state,
            journal,
            table,
            tree,
            env,
        })
    }

    /// Brings the scratch project to where it was when the command of entry `end` ran. The head moves
    /// on the way are replayed.
    fn advance(&self, steps: &mut Steps, end: u64) -> Result<(), BusStepError> {
        if let Some(why) = &steps.broken {
            return Err(cannot(why));
        }
        let go = |steps: &mut Steps| -> Result<(), BusError> {
            while let Some(row) = steps.scratch.next(&self.past.store, end)? {
                if self.cancel.is_cancelled() {
                    return Err(invariant("the replay was cancelled"));
                }
                let seq = u64::try_from(row.seq).map_err(|_| invariant("a sequence is negative"))?;
                // The header of a session is written with its first entry, after the command of that
                // has run (D-077).
                if row.kind == EntryKind::SessionHeader.as_str() && seq + 1 == end {
                    break;
                }
                if row.kind == EntryKind::HeadMove.as_str() && row.branch == self.branch && seq >= self.from {
                    let moved = self.head_move(steps, seq);
                    steps.moved.push(moved);
                }
                self.follow(steps, &row)?;
                steps.scratch.add(&self.past.store, row)?;
            }
            Ok(())
        };
        go(steps).map_err(|e| {
            let why = e.to_string();
            steps.broken = Some(why.clone());
            cannot(why)
        })
    }

    /// Notes what the entry in `row`, which comes next, does to the head and to the branches, so that
    /// neither has to be read from the start of the journal again.
    fn follow(&self, steps: &mut Steps, row: &Row) -> Result<(), BusError> {
        let bad = |e: &dyn fmt::Display| invariant(&format!("header of entry {}: {e}", row.seq));
        let value = parse_with_limits(&row.header, fid_journal::MAX_HEADER_BYTES, MAX_DEPTH).map_err(|e| bad(&e))?;
        let header = EntryHeader::from_value(&value).map_err(|e| bad(&e))?;
        // Where the state after the entry is that after another one.
        let same_as = match &header.body {
            HeaderBody::Command(c) => {
                steps.branched |= c.event_sources.is_some()
                    || c.class == fid_types::SideEffect::W3
                    || c.id.starts_with("journal.")
                    || row.branch != WORKING_BRANCH;
                None
            }
            HeaderBody::HeadMove(moved) => Some(moved.to),
            HeaderBody::SessionHeader(_) | HeaderBody::PrincipalUpgrade(_) => self.journal.branch_head(&row.branch)?,
        };
        let held = same_as.and_then(|h| steps.states.iter().find(|(at, _)| *at == h)).map(|(_, held)| held.clone());
        if let Some(held) = held {
            steps.keep(header.hash, held);
        }
        let defs = &self.composition.defs;
        let undoable =
            |id: &str, major: u32| defs.get(&format!("{id}@{major}")).is_some_and(|d| d.undo == Undo::HeadMove);
        let entry = fid_journal::undo::UndoEntry::from_header(&header, undoable);
        self.tree.lock().map_err(|_| poisoned())?.apply(&entry).map_err(|e| undo_bus_error(&e))?;
        Ok(())
    }

    /// The state after the entry `head`.
    fn state_at(&self, steps: &mut Steps, head: Digest) -> Result<Held, BusStepError> {
        if let Some((_, held)) = steps.states.iter().find(|(at, _)| *at == head) {
            return Ok(held.clone());
        }
        let path = if head == GENESIS_PREV {
            Vec::new()
        } else {
            let tree = self.tree.lock().map_err(|_| cannot("a lock of the replay is poisoned"))?;
            tree.entry_path(fid_types::Digest::from_bytes(head.0)).map_err(|e| cannot(e.detail()))?
        };
        steps.refolded = steps.refolded.saturating_add(path.len() as u64);
        if steps.refolded > MAX_REFOLDED {
            return Err(cannot("resource: the entries jump between too many distant states"));
        }
        let held = self.past.along(&path).map_err(|e| cannot(format!("the state before the entry: {e}")))?;
        steps.keep(head, held.clone());
        Ok(held)
    }

    /// The port for whoever recorded `header`.
    fn port<'p>(
        &self,
        ports: &'p mut BTreeMap<String, LocalPort>,
        header: &EntryHeader,
        payload: &EntryPayload,
    ) -> Result<&'p mut LocalPort, BusStepError> {
        let Some(CValue::Str(identity)) = payload.values.get(&Field::Identity) else {
            return Err(cannot("who recorded the entry is not in the project"));
        };
        match header.principal.kind {
            fid_types::PrincipalKind::Script | fid_types::PrincipalKind::Human => {}
            other => return Err(cannot(format!("a change of a {other} principal is not replayed yet"))),
        }
        if !ports.contains_key(identity) {
            if ports.len() >= MAX_PORTS {
                ports.clear();
            }
            let port = self.open(identity).map_err(|e| cannot(format!("the replay port: {e}")))?;
            ports.insert(identity.clone(), port);
        }
        ports.get_mut(identity).ok_or_else(|| cannot("the replay has no port"))
    }

    fn open(&self, identity: &str) -> Result<LocalPort, String> {
        let user = OsUser::new(identity).map_err(|e| e.to_string())?;
        let host = SessionHost::new(user, None, Box::new(SystemUpgradeClock)).map_err(|e| e.to_string())?;
        let label = SessionId::new("fid-compose/replay").map_err(|e| e.to_string())?;
        // A script: nobody has confirmed anything.
        Arc::new(host).open(PortKind::Cli, label, Arc::clone(&self.bus)).map_err(|e| e.detail().to_string())
    }

    /// Runs one recorded call and returns the entry that it would append. The scratch project is where
    /// it was then.
    fn run(&self, steps: &mut Steps, again: &Recalled<'_>) -> Result<EntryDraft, BusStepError> {
        let def = self
            .composition
            .defs
            .get(again.call.command.as_str())
            .ok_or_else(|| cannot("this program does not have the command"))?;
        let outside =
            crate::observe::Outside { files: again.files.clone(), roots: self.roots(steps, def, &again.call.params)? };
        let head = self.journal.branch_head(WORKING_BRANCH).map_err(cannot)?.unwrap_or(GENESIS_PREV);
        let held = self.state_at(steps, head)?;
        let locked = || cannot("a lock of the replay is poisoned");
        {
            let mut cell = self.state.cell.lock().map_err(|_| locked())?;
            (cell.held, cell.at, cell.pending) = (held, head, 0);
        }
        if steps.branched {
            let table = replay_branches_store(&steps.scratch.store, RECORD_STREAM).map_err(cannot)?;
            self.table.replace(table).map_err(cannot)?;
            steps.branched = false;
        }
        if let HeaderBody::Command(c) = &again.header.body {
            self.env.0.store(c.seed, Ordering::SeqCst);
        }
        *self.journal.taken.lock().map_err(|_| locked())? = None;

        let port = self.port(&mut steps.ports, again.header, again.payload)?;
        let salts = again.payload.recorded_salts();
        let (reply, read) = crate::observe::replay(&again.record, &salts, Some(outside), || port.call(&again.call));
        let taken = self.journal.taken.lock().map_err(|_| locked())?.take();
        // What the command gave means nothing if it did not read what was recorded.
        if let Err(e) = read {
            let why = match (&taken, &reply) {
                (None, ApiReply::Failed(e)) => format!("the command fails: {}: {}", e.reason(), e.detail()),
                _ => format!("the command reads other inputs: {e:?}"),
            };
            return Err(differs("observation_mismatch", why));
        }
        match (taken, reply) {
            (Some(draft), _) => Ok(draft),
            // The recorded call succeeded, so this is a difference.
            (None, ApiReply::Failed(e)) => Err(differs(e.code(), format!("{}: {}", e.reason(), e.detail()))),
            (None, _) => Err(differs("no_entry", "the command commits nothing")),
        }
    }

    /// An empty folder for each approved root that the parameters name, with the folders of the file
    /// in it. A command that writes to another place is not run.
    fn roots(
        &self,
        steps: &Steps,
        def: &CommandDef,
        params: &CValue,
    ) -> Result<BTreeMap<String, PathBuf>, BusStepError> {
        let CValue::Obj(params) = params else { return Ok(BTreeMap::new()) };
        let mut out = BTreeMap::new();
        for key in ["target", "target_dir"] {
            let Some(CValue::Str(target)) = params.get(key) else { continue };
            if def.fs_effect != fid_registry::FsEffect::WriteRoot {
                continue;
            }
            let handle = target.replacen("root://", "root:", 1).replacen("root:", "root://", 1);
            let handle = fid_io_reg::RootHandle::parse(&handle)
                .map_err(|_| cannot("the command writes to a path of the computer that recorded it"))?;
            let root = steps.scratch.roots.join(handle.root.as_str());
            let mut folder = root.clone();
            let names = handle.rel.components();
            let folders = if key == "target" { names.len().saturating_sub(1) } else { names.len() };
            folder.extend(names.iter().take(folders));
            std::fs::create_dir_all(&folder).map_err(|e| cannot(format!("a scratch folder: {e}")))?;
            out.insert(handle.root.as_str().to_string(), root);
        }
        Ok(out)
    }

    /// Runs the recorded command of `ctx` and compares all of its entry that the loop does not.
    fn step(&self, ctx: ReplayDispatchContext<'_, '_>) -> Result<DispatchOutput, BusStepError> {
        let command = &ctx.call.command;
        let seq = ctx.observations.seq();
        let entries = self.entries.borrow();
        let entry = entries.get(&seq).ok_or_else(|| cannot("the entry is not in the span"))?;
        let payload = entry.payload.as_ref().ok_or_else(|| cannot("the payload is not in the project"))?;
        let HeaderBody::Command(recorded) = &entry.header.body else { return Err(cannot("not a command")) };
        let record = payload.values.get(&Field::Replay).ok_or_else(|| cannot("the entry has no replay record"))?;
        let record = ReplayRecord::from_value(record).map_err(cannot)?;
        // First: an observation that nobody has asked for counts as a difference.
        let mut files = BTreeMap::new();
        for o in &record.observations {
            let kind = ObservationKind::parse(o.kind()).map_err(cannot)?;
            let served = ctx.observations.observe(&kind).map_err(|e| differs("observation_mismatch", e.to_string()))?;
            if matches!(o, fid_journal::ObservedInput::Blob { .. }) {
                files.insert(served.digest.to_bytes(), Arc::from(served.bytes));
            }
        }
        self.on_main()?;
        // The loop has asked for a complete record. The program has to know the command as one whose
        // record can be complete.
        if crate::observe::AUDITED.binary_search(&command.as_str()).is_err() {
            return Err(cannot("nobody has checked that the command reads nothing outside its entry"));
        }
        if let Some(gap) = self.composition.host_gaps().first() {
            return Err(cannot(format!("this program was started with inputs of its own ({gap})")));
        }
        if record.context.get("namespace") != Some(&self.past.namespace.to_string()) {
            return Err(cannot("the project had another namespace when the command ran"));
        }

        let mut steps = self.steps.borrow_mut();
        let steps = &mut *steps;
        self.advance(steps, seq)?;
        let parent = entry.header.logical_parent.unwrap_or(GENESIS_PREV);
        let before = self.state_at(steps, parent)?;
        let events = events_of(payload.values.get(&Field::Events))?;
        // The next entry starts from what was recorded, whatever this replay gives.
        let mut after = before.clone();
        after
            .apply(&events)
            .and_then(|()| after.note_operations(entry.header.hash, &origin(&entry.header), &events))
            .map_err(|e| cannot(format!("the recorded events do not fit the project: {}", e)))?;
        steps.keep(entry.header.hash, after);

        let call = BusCall { command: command.clone(), params: ctx.call.args.clone(), dry_run: false };
        let again = Recalled { header: &entry.header, payload, call, record: record.clone(), files };
        let person = entry.header.principal.kind == fid_types::PrincipalKind::Human;
        let mut draft = self.run(steps, &again).map_err(|e| if person { for_a_person(e) } else { e })?;
        let DraftBody::Command(made) = &mut draft.body else {
            return Err(differs("entry_kind", "the command gives an entry of another kind"));
        };
        if person {
            let Some(CValue::Str(identity)) = payload.values.get(&Field::Identity) else {
                return Err(cannot("who recorded the entry is not in the project"));
            };
            as_recorded(&mut made.events, identity);
            if payload.values.get(&Field::Events) != Some(&CValue::Arr(made.events.clone())) {
                return Err(for_a_person(differs("events", "the events differ")));
            }
            // The body of a container is an output, with the kind in it.
            let mut now = before.clone();
            now.apply(&events).map_err(cannot)?;
            made.outputs = outputs_between(&before, &now, &events).map_err(cannot)?;
            draft.principal.kind = entry.header.principal.kind;
            draft.ai_assistance = entry.header.ai_assistance;
        }
        let outputs = made
            .outputs
            .iter()
            .map(|o| {
                let kind = o.entity.clone().unwrap_or_else(|| "output".to_string());
                RecordedOutput::new(kind, None, fid_types::Digest::from_bytes(o.digest.0))
            })
            .collect();
        let decisions = made.replay.as_ref().map(|r| r.decisions.clone()).unwrap_or_default();
        let same = made.outputs == recorded.outputs
            && payload.values.get(&Field::Events) == Some(&CValue::Arr(made.events.clone()));
        let out = DispatchOutput { events: made.events.clone(), outputs, decisions, ..DispatchOutput::default() };
        // With other events or outputs the loop has the finding. Otherwise the whole entry is compared,
        // with the time, the program and the record of the recording.
        if same {
            made.replay = Some(Box::new(record));
            draft.time = entry.header.time.clone();
            draft.manifests = entry.header.manifests;
            self.same_entry(&draft, &entry.header, payload)?;
        }
        Ok(out)
    }

    /// Whether `draft` in the place of the recorded entry gives that entry, hash and all.
    fn same_entry(&self, draft: &EntryDraft, header: &EntryHeader, payload: &EntryPayload) -> Result<(), BusStepError> {
        let mut salts: RecordedSalts = payload.recorded_salts();
        let built = build(draft, header.seq, header.prev, &mut salts)
            .map_err(|e| differs("header", format!("the replayed entry cannot be built: {e}")))?;
        if built.header.hash == header.hash {
            return Ok(());
        }
        let (CValue::Obj(new), CValue::Obj(old)) = (built.header.to_value(), header.to_value()) else {
            return Err(differs("header", "the replayed entry has another header"));
        };
        let keys: BTreeSet<&String> = new.keys().chain(old.keys()).filter(|k| *k != "hash").collect();
        let names: Vec<&str> = keys.into_iter().filter(|k| new.get(*k) != old.get(*k)).map(String::as_str).collect();
        Err(differs(
            "header",
            format!("events and outputs are the same, but the entry differs in: {}", names.join(", ")),
        ))
    }

    /// The bus of this composition commits to the working branch, so it cannot make an entry of another.
    fn on_main(&self) -> Result<(), BusStepError> {
        if self.branch == WORKING_BRANCH {
            return Ok(());
        }
        Err(cannot(format!("this program replays the branch {WORKING_BRANCH} only")))
    }

    // ------------------------------------------------------------------ undo and redo

    /// Plans the recorded undo or redo `seq` again.
    fn head_move(&self, steps: &mut Steps, seq: u64) -> Moved {
        let entries = self.entries.borrow();
        let Some(entry) = entries.get(&seq) else {
            return Moved {
                seq,
                entry: String::new(),
                command: EntryKind::HeadMove.as_str().to_string(),
                outcome: ReplayOutcome::NotReplayable,
                reason: Some("the entry is not in the span".to_string()),
            };
        };
        let mut command = EntryKind::HeadMove.as_str().to_string();
        let result = self.plan_move(steps, entry, &mut command);
        let (outcome, reason) = match result {
            Ok(()) => (ReplayOutcome::Identical, None),
            Err(e) if e.code == BusStepError::NOT_REPLAYABLE => (ReplayOutcome::NotReplayable, Some(e.message)),
            Err(e) => (ReplayOutcome::Divergent, Some(e.message)),
        };
        Moved { seq, entry: entry.header.hash.to_string(), command, outcome, reason }
    }

    fn plan_move(&self, steps: &mut Steps, entry: &ReplayEntry, name: &mut String) -> Result<(), BusStepError> {
        let HeaderBody::HeadMove(moved) = &entry.header.body else { return Err(cannot("not a head move")) };
        self.on_main()?;
        let payload = entry.payload.as_ref().ok_or_else(|| cannot("the payload is not in the project"))?;
        let tree = self.tree.lock().map_err(|_| cannot("a lock of the replay is poisoned"))?.clone();
        let state = |d: &Digest| fid_types::Digest::from_bytes(d.0);
        let (from, to) = (state(&moved.from), state(&moved.to));
        let path = |d| tree.path(d).map_err(|e| cannot(e.detail()));
        let (back, forth) = (path(&from)?, path(&to)?);
        let mut params = vec![("branch", text(&entry.header.branch))];
        // An undo goes back along the way to where it starts; a redo is the other way round.
        let distance = if let Some(at) = back.iter().position(|d| *d == to) {
            *name = "journal.undo@1".to_string();
            back.len() - 1 - at
        } else if let Some(at) = forth.iter().position(|d| *d == from) {
            *name = "journal.redo@1".to_string();
            if let Some(child) = forth.get(at + 1) {
                params.push(("child", text(child.as_str())));
            }
            forth.len() - 1 - at
        } else {
            return Err(differs("head_move", "the head moved to a state that no undo or redo leads to"));
        };
        params.push(("steps", CValue::Num(distance as f64)));
        let command = fid_types::CommandId::parse(name).map_err(cannot)?;
        let call = BusCall { command, params: object(params), dry_run: false };
        let again =
            Recalled { header: &entry.header, payload, call, record: ReplayRecord::default(), files: BTreeMap::new() };
        let mut draft = self.run(steps, &again)?;
        match &draft.body {
            DraftBody::HeadMove(HeadMove { from, to }) if (from, to) == (&moved.from, &moved.to) => {}
            _ => return Err(differs("head_move", "the command moves the head to another state")),
        }
        draft.time = entry.header.time.clone();
        draft.manifests = entry.header.manifests;
        // An undo is the same whoever does it.
        draft.principal.kind = entry.header.principal.kind;
        draft.ai_assistance = entry.header.ai_assistance;
        self.same_entry(&draft, &entry.header, payload)
    }
}

impl ReplayBus for Replay<'_> {
    fn execute(&self, ctx: ReplayDispatchContext<'_, '_>) -> Result<DispatchOutput, BusStepError> {
        self.step(ctx)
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

/// Hands out entries that a [`StoreSpanSource`] has verified, once.
struct Loaded(RefCell<Option<Vec<ReplayEntry>>>);

impl SpanSource for Loaded {
    fn entries(&self, _: &Span) -> Result<Vec<ReplayEntry>, RunError> {
        self.0.borrow_mut().take().ok_or_else(|| RunError::SpanInvalid("the entries were read twice".to_string()))
    }
}

/// Replays the journal of one open project.
pub(super) struct Replayer {
    pub(super) composition: Composition,
    pub(super) past: Past,
    /// Where the scratch project goes, if not in the folder for temporary files.
    pub(super) scratch: Option<PathBuf>,
}

/// Where a replay runs, which its report says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// In the process of the caller.
    Exact,
    /// In a worker process.
    Verify {
        /// The process has no network.
        no_network: bool,
    },
}

fn run_error(e: &RunError) -> BusError {
    match e {
        RunError::InvalidSpan(why) => BusError::Validation(ValidationReason::BadRange, Detail::new(why)),
        RunError::LimitExceeded(why) => BusError::Validation(ValidationReason::InputLimit, Detail::new(why)),
        e => invariant(&format!("replay: {e}")),
    }
}

/// What the entries of a span gave, in the order of their sequence.
#[derive(Default)]
struct Findings {
    /// By sequence: the outcome and the item of the report.
    items: BTreeMap<u64, (ReplayOutcome, CValue)>,
    /// Entries that hold no change: they say who wrote and since when.
    no_change: Vec<CValue>,
    /// Any other entry that nothing replays.
    skipped: Vec<CValue>,
    registries: BTreeSet<String>,
    kernels: BTreeSet<String>,
    attested: bool,
    any: bool,
    /// Entries of the span on other branches, and whether the replay was asked for one branch only.
    elsewhere: Vec<CValue>,
    one_branch: bool,
    /// The last entry that was reached.
    head: Option<(u64, Digest)>,
    cancelled: bool,
}

/// Sequence, hash and kind or command of an entry, and whether it holds a change.
type Heading = (u64, Digest, String, bool);

fn headers(entries: &[ReplayEntry]) -> Vec<Heading> {
    let heading = |e: &ReplayEntry| {
        let kind = e.header.kind().as_str().to_string();
        let (kind, change) = match &e.header.body {
            HeaderBody::Command(c) => (format!("{}@{}", c.id, c.major), true),
            HeaderBody::HeadMove(_) => (kind, true),
            HeaderBody::SessionHeader(_) | HeaderBody::PrincipalUpgrade(_) => (kind, false),
        };
        (e.header.seq, e.header.hash, kind, change)
    };
    entries.iter().map(heading).collect()
}

fn number(n: u64) -> CValue {
    CValue::Str(n.to_string())
}

/// Why a step is not `IDENTICAL`.
fn reason(step: &StepRecord) -> String {
    match &step.error {
        Some(StepError::MissingItem(why)) => why.clone(),
        Some(e) => e.to_string(),
        None if step.comparison.missing.is_some() => {
            format!("missing: {}", step.comparison.missing.as_deref().unwrap_or_default())
        }
        None if step.events_differ => "the replayed events differ from the recorded ones".to_string(),
        None => "the replayed outputs or decisions differ from the recorded ones".to_string(),
    }
}

/// What the replay record of `entry` lacks, if it is not complete.
fn incomplete(entry: &ReplayEntry) -> Option<String> {
    let HeaderBody::Command(_) = &entry.header.body else { return None };
    let payload = entry.payload.as_ref()?;
    let Some(record) = payload.values.get(&Field::Replay) else {
        return Some("the program that recorded the entry did not keep its inputs".to_string());
    };
    let gaps = ReplayRecord::from_value(record).ok()?.gaps;
    let names: Vec<&str> = gaps.iter().map(String::as_str).collect();
    (!names.is_empty()).then(|| format!("the entry says that it lacks an input: {}", names.join(", ")))
}

impl Findings {
    /// The entries of a window before they are replayed.
    fn note(&mut self, entries: &[ReplayEntry], kernel: &Digest) {
        for e in entries {
            let m = &e.header.manifests;
            self.registries.insert(m.registry.to_string());
            self.kernels.insert(m.kernel.to_string());
            self.attested &= fid_journal::same_attested_kernel(&m.kernel, kernel);
            self.any = true;
        }
    }

    fn step(&mut self, step: &StepRecord, outcome: ReplayOutcome, incomplete: Option<&String>) {
        let mut item = vec![
            ("seq", number(step.seq)),
            ("entry", text(step.entry_hash.as_str())),
            ("command", text(step.recorded_command.as_str())),
            ("outcome", text(outcome.as_str())),
            ("events_compared", CValue::Bool(step.events_compared)),
        ];
        if step.events_compared {
            item.push(("events_differ", CValue::Bool(step.events_differ)));
        }
        if outcome != ReplayOutcome::Identical {
            item.push(("reason", text(&incomplete.cloned().unwrap_or_else(|| reason(step)))));
        }
        self.items.insert(step.seq, (outcome, object(item)));
    }

    fn head_move(&mut self, moved: Moved) {
        let mut item = vec![
            ("seq", number(moved.seq)),
            ("entry", text(&moved.entry)),
            ("command", text(&moved.command)),
            ("outcome", text(moved.outcome.as_str())),
            ("events_compared", CValue::Bool(false)),
        ];
        if let Some(why) = &moved.reason {
            item.push(("reason", text(why)));
        }
        self.items.insert(moved.seq, (moved.outcome, object(item)));
    }

    /// The entries of a window after it, up to where the replay came.
    fn rest(&mut self, headers: &[Heading], reached: u64) {
        for (seq, hash, kind, change) in headers.iter().filter(|h| h.0 <= reached) {
            self.head = Some((*seq, *hash));
            if self.items.contains_key(seq) {
                continue;
            }
            let item = object(vec![("seq", number(*seq)), ("kind", text(kind))]);
            if *change {
                self.skipped.push(item);
            } else {
                self.no_change.push(item);
            }
        }
    }

    fn aggregate(&self) -> ReplayOutcome {
        let here = self.one_branch || self.elsewhere.is_empty();
        let whole = !self.cancelled && here && self.skipped.is_empty() && !self.items.is_empty();
        let least = if whole { ReplayOutcome::Identical } else { ReplayOutcome::NotReplayable };
        self.items.values().map(|(o, _)| *o).fold(least, ReplayOutcome::max)
    }
}

impl Replayer {
    pub(super) fn span(&self, query: &ReplayQuery) -> Result<Span, BusError> {
        let ends = self
            .past
            .store
            .read(|conn| {
                conn.query_row(
                    "SELECT min(seq), max(seq) FROM entries WHERE stream = ?1 AND branch = ?2",
                    [RECORD_STREAM, query.branch()],
                    |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)),
                )
            })
            .map_err(storage)?;
        let seq = |n: i64| u64::try_from(n).map_err(|_| invariant("a sequence is negative"));
        let (Some(first), Some(last)) = ends else {
            let table = replay_branches_store(&self.past.store, RECORD_STREAM).map_err(|e| journal_error(&e))?;
            if table.get(query.branch()).is_some() {
                let detail = format!("the branch {} has no entries of its own to replay", query.branch());
                return Err(BusError::Validation(ValidationReason::BadRange, Detail::new(&detail)));
            }
            let detail = format!("there is no entry on a branch {}", query.branch());
            return Err(BusError::NotFound(NotFoundReason::UnknownBranch, Detail::new(&detail)));
        };
        let (first, last) = (seq(first)?, seq(last)?);
        let (from, to) = (query.from_seq.unwrap_or(first), query.to_seq.unwrap_or(last));
        if from < first || to > last {
            let detail = format!("the branch {} has the entries {first} to {last}", query.branch());
            return Err(BusError::Validation(ValidationReason::BadRange, Detail::new(&detail)));
        }
        if to >= from && to - from >= MAX_ENTRIES {
            let detail =
                format!("one replay takes at most {MAX_ENTRIES} entries; name a part with from_seq and to_seq");
            return Err(BusError::Validation(ValidationReason::InputLimit, Detail::new(&detail)));
        }
        Span::new(query.branch(), from, to).map_err(|e| run_error(&e))
    }

    /// `span` in parts of at most [`WINDOW`] sequence numbers and [`WINDOW_BYTES`] of payloads.
    fn windows(&self, span: &Span) -> Result<Vec<Span>, BusError> {
        let bound = |n: u64| i64::try_from(n).map_err(|_| invariant("a sequence is out of range"));
        let (first, last) = (bound(span.from_seq)?, bound(span.to_seq)?);
        let payloads: Vec<(i64, String)> = self
            .past
            .store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT e.seq, b.digest FROM entries e JOIN entry_blobs b ON b.entry_hash = e.hash \
                     WHERE e.seq >= ?1 AND e.seq <= ?2 AND b.role = 'payload' ORDER BY e.seq",
                )?;
                let rows = st.query_map([first, last], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect()
            })
            .map_err(storage)?;
        let mut sizes: BTreeMap<u64, u64> = BTreeMap::new();
        for (seq, digest) in payloads {
            let digest = fid_types::Digest::parse(&digest).map_err(|_| invariant("malformed payload digest"))?;
            // A payload that is not there takes no memory; its entry says that it is missing.
            let size = std::fs::metadata(self.past.store.blobs().path_of(&digest)).map_or(0, |m| m.len());
            let sum = sizes.entry(u64::try_from(seq).map_err(|_| invariant("a sequence is negative"))?).or_default();
            *sum = sum.saturating_add(size);
        }
        let mut out = Vec::new();
        let (mut from, mut bytes) = (span.from_seq, 0_u64);
        let part = |from, to| Span::new(span.branch.as_str(), from, to).map_err(|e| run_error(&e));
        for seq in span.from_seq..=span.to_seq {
            let size = sizes.get(&seq).copied().unwrap_or(0);
            if seq > from && (seq - from >= WINDOW || bytes.saturating_add(size) > WINDOW_BYTES) {
                out.push(part(from, seq - 1)?);
                (from, bytes) = (seq, 0);
            }
            bytes = bytes.saturating_add(size);
        }
        out.push(part(from, span.to_seq)?);
        Ok(out)
    }

    /// Notes the entries of the span that are on other branches, which this replay does not visit. Asked
    /// for a project and not for a branch, it is then no match.
    fn elsewhere(&self, span: &Span, query: &ReplayQuery, found: &mut Findings) -> Result<(), BusError> {
        let bound = |n: u64| i64::try_from(n).map_err(|_| invariant("a sequence is out of range"));
        let ends = (bound(span.from_seq)?, bound(span.to_seq)?, span.branch.as_str());
        let rows: Vec<(i64, String, String)> = self
            .past
            .store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT seq, branch, kind FROM entries WHERE seq >= ?1 AND seq <= ?2 AND branch <> ?3 ORDER BY seq",
                )?;
                let rows = st.query_map(ends, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                rows.collect()
            })
            .map_err(storage)?;
        found.one_branch = query.branch.is_some();
        found.elsewhere = rows
            .into_iter()
            .map(|(seq, branch, kind)| {
                object(vec![("seq", text(&seq.to_string())), ("branch", text(&branch)), ("kind", text(&kind))])
            })
            .collect();
        Ok(())
    }

    /// Replays `span` window by window. Every entry goes into `found`, or stops it.
    fn walk(&self, span: &Span, cancel: &CancelToken, found: &mut Findings) -> Result<(), BusError> {
        let mut catalog = ReplayCatalog::new();
        for (id, def) in &self.composition.defs {
            let decl = LifecycleDecl::from_def(def).map_err(|e| invariant(&format!("{id}: {e}")))?;
            catalog.register_decl(&decl).map_err(|e| run_error(&e))?;
        }
        // A replay leaves the windows of the running program alone, and no command that is replayed
        // may know of its other projects.
        let mut composition = self.composition.clone();
        composition.free.displays = Default::default();
        composition.free.catalog_path = None;
        let bus = Replay::new(&composition, &self.past, cancel, span, self.scratch.as_deref())?;
        // No quantity has a tolerance here: exact is exact.
        let exact: BTreeMap<String, Tolerance> = BTreeMap::new();
        for part in self.windows(span)? {
            let (from, to) = (part.from_seq, part.to_seq);
            let entries = StoreSpanSource::from_store(&self.past.store).entries(&part).map_err(|e| run_error(&e))?;
            found.note(&entries, &composition.manifests.kernel);
            let headers = headers(&entries);
            let lacking: BTreeMap<u64, String> =
                entries.iter().filter_map(|e| Some((e.header.seq, incomplete(e)?))).collect();
            let recorded = span_to_recorded_span(&entries).map_err(|e| run_error(&e))?;
            let blobs = StoreBlobSource::new(self.past.store.blobs());
            let observations = Observations::new(&recorded, &blobs);
            *bus.entries.borrow_mut() = entries.iter().map(|e| (e.header.seq, e.clone())).collect();
            let run = replay_span(
                part,
                &Loaded(RefCell::new(Some(entries))),
                &observations,
                &catalog,
                &bus,
                Requester::new(fid_types::PrincipalKind::Script, "fid").map_err(|e| run_error(&e))?,
                Trail(fid_types::Digest::from_bytes(GENESIS_PREV.0)),
                &mut ScratchSink::default(),
                &Cancelled(cancel),
                ReplayConfig {
                    replay_kernel: fid_types::Digest::from_bytes(composition.manifests.kernel.0),
                    // The journal does not say on which platform it was written, so nothing is excused.
                    same_platform_class: true,
                    limits: ReplayLimits::default(),
                },
            )
            .map_err(|e| run_error(&e))?;
            let outcomes =
                run.classify_all(&exact, Some(&observations)).map_err(|e| invariant(&format!("replay: {e}")))?;
            for (step, result) in run.steps.iter().zip(&outcomes) {
                found.step(step, result.outcome, lacking.get(&step.seq));
            }
            let mut reached = run.steps.last().map_or(from.saturating_sub(1), |s| s.seq);
            if !run.cancelled && !cancel.is_cancelled() {
                // The head moves after the last command.
                let mut steps = bus.steps.borrow_mut();
                // If the project cannot be read to here, its next command says so, and an entry that is
                // left counts as skipped.
                let _ = bus.advance(&mut steps, to.saturating_add(1));
                reached = to;
            }
            for moved in bus.steps.borrow_mut().moved.drain(..) {
                found.head_move(moved);
            }
            found.cancelled = run.cancelled || cancel.is_cancelled();
            found.rest(&headers, reached);
            if found.cancelled {
                break;
            }
        }
        Ok(())
    }

    /// The replayer of the project in `store`, for a program that does not open it as a session.
    pub(super) fn of(composition: Composition, store: Arc<Store>) -> Result<Replayer, BusError> {
        // Only whether the project has an identity counts here: the state is folded as it is replayed.
        let identified = fold(&store, head_payloads(&store, WORKING_BRANCH)?)?.identified;
        let namespace = namespace_of(&store, identified)?;
        let base = Arc::new(GeometryState::new(namespace));
        Ok(Replayer { composition, past: Past { base, store, namespace, identified }, scratch: None })
    }

    /// The report of a replay that runs no command, because of `why`.
    pub(super) fn refuse(
        &self,
        mode: Mode,
        span: &Span,
        query: &ReplayQuery,
        why: &str,
        cancelled: bool,
    ) -> Result<CValue, BusError> {
        let mut found = Findings { attested: true, cancelled, ..Findings::default() };
        self.elsewhere(span, query, &mut found)?;
        for part in self.windows(span)? {
            let entries = StoreSpanSource::from_store(&self.past.store).entries(&part).map_err(|e| run_error(&e))?;
            found.note(&entries, &self.composition.manifests.kernel);
            let headers = headers(&entries);
            for (seq, entry, command, change) in &headers {
                if *change {
                    found.head_move(Moved {
                        seq: *seq,
                        entry: entry.to_string(),
                        command: command.clone(),
                        outcome: ReplayOutcome::NotReplayable,
                        reason: Some(why.to_string()),
                    });
                }
            }
            found.rest(&headers, part.to_seq);
        }
        Ok(self.report(mode, span, query, found))
    }

    pub(super) fn replay_in(&self, mode: Mode, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError> {
        let span = self.span(query)?;
        let used = fid_types::Digest::from_bytes(self.composition.manifests.kernel.0);
        if let Some(kernel) = query.kernel.filter(|k| *k != used) {
            return self.refuse(mode, &span, query, &format!("kernel {kernel}: this program does not have it"), false);
        }
        let mut found = Findings { attested: true, ..Findings::default() };
        self.elsewhere(&span, query, &mut found)?;
        self.walk(&span, cancel, &mut found)?;
        Ok(self.report(mode, &span, query, found))
    }

    fn report(&self, mode: Mode, span: &Span, query: &ReplayQuery, found: Findings) -> CValue {
        let aggregate = found.aggregate();
        let (seq, head) = found.head.unwrap_or((0, GENESIS_PREV));
        let all = |set: &BTreeSet<String>| CValue::Arr(set.iter().map(|d| text(d)).collect());
        let used = &self.composition.manifests;
        let trusted = match query.trusted_head {
            None => "not_checked",
            Some(d) if d.to_bytes() == head.0 && seq > 0 => "same",
            Some(_) => "other",
        };
        let of = |outcome| number(found.items.values().filter(|(o, _)| *o == outcome).count() as u64);
        let counts = object(vec![
            ("identical", of(ReplayOutcome::Identical)),
            ("divergent", of(ReplayOutcome::Divergent)),
            ("not_replayable", of(ReplayOutcome::NotReplayable)),
            ("skipped", number(found.skipped.len() as u64)),
            ("other_branches", number(found.elsewhere.len() as u64)),
        ]);
        let first = found.items.iter().find(|(_, (o, _))| *o == ReplayOutcome::Divergent).map(|(seq, _)| *seq);
        let mut report = vec![
            ("schema", text(REPORT_SCHEMA)),
            ("mode", text(if mode == Mode::Exact { "exact" } else { "verify" })),
            ("branch", text(&span.branch)),
            ("head", text(&head.to_string())),
            ("from_seq", number(span.from_seq)),
            ("to_seq", number(span.to_seq)),
            (
                "registry",
                object(vec![("recorded", all(&found.registries)), ("used", text(&used.registry.to_string()))]),
            ),
            (
                "kernel",
                object(vec![
                    ("recorded", all(&found.kernels)),
                    ("used", text(&used.kernel.to_string())),
                    ("attested", CValue::Bool(found.any && found.attested)),
                ]),
            ),
            // A replay shows that the results follow from what was recorded, not that the recording is
            // true. Nothing here checks a signature (D-076).
            ("signature", text("not_checked")),
            ("trusted_head", text(trusted)),
            ("aggregate", text(aggregate.as_str())),
            ("cancelled", CValue::Bool(found.cancelled)),
            ("counts", counts),
            ("entries", CValue::Arr(found.items.into_values().map(|(_, item)| item).collect())),
            ("skipped", CValue::Arr(found.skipped)),
            ("no_change", CValue::Arr(found.no_change)),
            ("other_branches", CValue::Arr(found.elsewhere)),
        ];
        if let Some(seq) = first {
            report.push(("first_divergence", number(seq)));
        }
        if let Mode::Verify { no_network } = mode {
            report.push(("os_network_denial", CValue::Bool(no_network)));
        }
        object(report)
    }
}

impl ReplayHost for Replayer {
    fn replay(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError> {
        self.replay_in(Mode::Exact, query, cancel)
    }

    fn verify(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError> {
        Replayer::verify(self, query, cancel)
    }
}
