//! Runs the recorded changes of a project again and compares them (spec nodes
//! `CORE.RPL.EXEC.REPORT` and `CORE.RPL.EXEC.LOOP`).
//!
//! `fid_replay::replay_span` walks the branch and compares; this module is the bus it runs on. Every
//! change goes the whole way of a command, through its handler to the commit, as whoever recorded it
//! and with the clock, random bits, files and salts that its entry holds. The journal at the end takes
//! the finished entry and appends nothing. So events, outputs and decisions are computed again, and
//! compared bit by bit.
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
//! With the kind of principal that the entry names, on a [`RecordedRun`], which can commit nothing
//! (D-107). That checks the calculation, not who made the entry. Changes of agents are not replayed yet:
//! this composition has no agent sessions.
//!
//! # What is not replayed
//!
//! A command that is not [audited](crate::observe::AUDITED) in this program, whatever its entry says
//! of itself, and one whose entry lacks an input. Each is `NOT_REPLAYABLE` with the reason. Versions from before
//! there were replay records kept no input. Where the only ones are new IDs, those stand in the event
//! ([`found_in_events`]).

use super::proof::{copied_at, makes_a_project, not_as_written, refused_parameters, Proof};
use super::*;
use crate::observe::Outside;
use fid_bus::error::{NotFoundReason, ValidationReason};
use fid_bus::handler::CancelToken;
use fid_bus::recorded_run::{NotRun, RecordedRun, RecordedRunParts, RecordedState};
use fid_bus::route::BranchState;
use fid_journal::replay::REPORT_SCHEMA;
use fid_journal::{EntryDraft, EntryHeader, EntryKind, EntryPayload, Field, HeaderBody, ReplayRecord, VerifiedEntry};
use fid_journal_cmd::{ReplayQuery, ReplaySource as ReplayHost};
use fid_project::id::{Bits, Observation, V7_RANDOM_BITS};
use fid_registry::lifecycle::LifecycleDecl;
use fid_replay::run::{
    replay_span, span_to_recorded_span_but, BusStepError, CancelCheck, DispatchOutput, RecordedOutput, ReplayBus,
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

mod excuses;
// Its callers come with the interface of `fid_journal::promote` (D-126), and until then only its tests are some.
#[cfg_attr(not(test), allow(dead_code))]
mod rebase;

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
/// Entries that are read again, over the whole replay, for the table of branches.
pub(super) const MAX_REREAD: u64 = 1_000_000;

/// What the bus of a replay has in place of that of an open project ([`Composition::compose`]).
pub(super) struct Again {
    pub(super) namespace: Uuid,
    pub(super) project: Uuid,
    pub(super) identified: bool,
    pub(super) tree: Arc<Mutex<UndoTree>>,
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
    let name = format!("{}{}-", super::worker::SCRATCH, std::process::id());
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

/// The scratch project as a command finds it.
struct Then {
    store: Arc<Store>,
    state: Arc<ProjectState>,
    /// The agent branch that the command works on, once it has an entry.
    agent: Mutex<Option<String>>,
}

impl RecordedState for Then {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        ReadOnlyJournal(Arc::clone(&self.store)).tail()
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        ReadOnlyJournal(Arc::clone(&self.store)).branch_head(branch)
    }

    fn inputs(&self) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        let agent = self.agent.lock().map_err(|_| poisoned())?.clone();
        match agent {
            Some(branch) => Ok((self.state.agent_view(branch)?, Box::new(crate::programs::CallRoots))),
            None => self.state.view_of_head(),
        }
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
    /// The states after the last entries, by the hash of the entry.
    states: VecDeque<(Digest, Held)>,
    /// The commands whose whole entry came out with the recorded hash.
    whole: BTreeSet<u64>,
    /// The entries without a replay record that ran again, with the number of new IDs taken from their events.
    from_events: BTreeMap<u64, usize>,
    /// The entry that the replay was at when it was cancelled.
    stopped: Option<u64>,
    /// The entries since the branch table was read may have changed it.
    branched: bool,
    /// Commands folded again ([`MAX_REFOLDED`]).
    refolded: u64,
    /// Entries read again for the table of branches ([`MAX_REREAD`]), once it has been read.
    reread: Option<u64>,
    moved: Vec<Moved>,
}

impl Steps {
    /// Why the scratch project is not what the commands have written, if the disk has failed.
    fn no_room(&self) -> Option<String> {
        let why = self.scratch.store.blobs().disk_error()?;
        Some(format!("resource: the copy of the project could not be written or read: {why}. {OF_THE_REPLAY}"))
    }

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
    max_reread: u64,
    branch: String,
    /// The span; head moves before it are not replayed.
    from: u64,
    entries: RefCell<BTreeMap<u64, ReplayEntry>>,
    steps: RefCell<Steps>,
    run: RecordedRun,
    then: Arc<Then>,
    table: Arc<BranchHook>,
    /// Of the entries in the scratch project.
    tree: Arc<Mutex<UndoTree>>,
    sessions: BTreeMap<u64, Session>,
    /// The first entry of this project itself ([`Proof::own_from`]).
    own_from: u64,
}

/// The commands of these domains read nothing outside their project but the clock and random bits of the new IDs that
/// they make, and each of those IDs is in the event.
const ONLY_IDS: [&str; 4] = ["construct", "fit", "geo", "project"];

/// Whether `entry` is of a version of the program that kept no inputs, and of a command whose inputs can be found in
/// its event. An entry of this very program without a replay record is none: it always writes one.
fn found_in_events(entry: &ReplayEntry, own: &Manifests) -> bool {
    let HeaderBody::Command(c) = &entry.header.body else { return false };
    let command = format!("{}@{}", c.id, c.major);
    entry.payload.as_ref().is_some_and(|p| !p.values.contains_key(&Field::Replay))
        && entry.header.manifests.registry != own.registry
        && c.id.split('.').next().is_some_and(|domain| ONLY_IDS.contains(&domain))
        && !makes_a_project(&command)
        && crate::observe::AUDITED.binary_search(&command.as_str()).is_ok()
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

/// The replay record that the command of an older entry would have: the clock and the random bits of the IDs in its
/// events that neither its parameters nor the project before it have, and how many IDs these are.
///
/// This makes no match out of another result. Only an ID is taken over; every number is calculated again, and an event
/// with any other difference still differs.
fn drawn(args: &CValue, events: &[Event], before: &Held) -> Result<(ReplayRecord, usize), BusStepError> {
    let (mut known, mut ids) = (Vec::new(), Vec::new());
    ids_in(args, &mut known);
    events.iter().for_each(|e| ids_in(e.body(), &mut ids));
    ids.retain(|id| !known.contains(id) && before.body(id).is_none());
    let mut record = ReplayRecord::default();
    for id in &ids {
        let n = id.as_u128();
        let random = (((n >> 64) & 0xfff) << 62) | (n & ((1 << 62) - 1));
        let ms = u64::try_from(n >> 80).map_err(cannot)?;
        let bits = Bits::new(V7_RANDOM_BITS, random).map_err(cannot)?;
        for (kind, value) in [
            (crate::observe::CLOCK, Observation::NowMs(ms).to_cvalue()),
            (crate::observe::RANDOM_BITS, Observation::RandomBits(bits).to_cvalue()),
        ] {
            record.observations.push(fid_journal::ObservedInput::Inline { kind: kind.to_string(), value });
        }
    }
    Ok((record, ids.len()))
}

const NOT_KEPT: &str = "the program that recorded the entry did not keep its inputs";

/// What a session header says that a replay needs of it.
#[derive(Clone, Default)]
struct Session {
    profile: Option<String>,
    version: Option<String>,
}

/// The last session header at or before `seq`, on whatever branch.
fn session_of(sessions: &BTreeMap<u64, Session>, seq: u64) -> Option<&Session> {
    sessions.range(..=seq).next_back().map(|(_, session)| session)
}

/// The branch of the agent whose work the entry brings to another branch, if an agent promoted it. The entry
/// stands on the target, and no entry names the branch of the session that promoted. Any branch of an agent
/// gives the same entry: a promotion reads the journal and writes to its target.
fn promoted_by_agent(entry: &VerifiedEntry) -> Option<BranchName> {
    let header = entry.header();
    let promotes = matches!(&header.body, HeaderBody::Command(c) if fid_bus::route::is_promotion(&c.id));
    if !promotes || header.agent_coedited || header.principal.kind != fid_types::PrincipalKind::Agent {
        return None;
    }
    let Some(CValue::Obj(args)) = entry.payload().values.get(&Field::Args) else { return None };
    let Some(CValue::Str(source)) = args.get("source") else { return None };
    BranchName::parse(source).ok().filter(|b| b.owner() == fid_journal::branch::Owner::Agent)
}

/// The command writes a file and changes nothing in the project.
pub(super) fn only_exports(def: &CommandDef) -> bool {
    def.side_effect == fid_types::SideEffect::W1 && def.fs_effect == FsEffect::WriteRoot
}

const NOT_ALLOWED: &str = "not_allowed";
const MISMATCH: &str = "observation_mismatch";
/// How the text of a mismatch begins if the command ran to its end.
const OTHER_INPUTS: &str = "the command reads other inputs";

/// What the scan command `command` called the form of its reports in `event`, if that is another one than here. A text
/// that is no such name stays a difference, and none of it gets into the report.
fn other_scan_reports(event: &Event, command: &str) -> Option<String> {
    let CValue::Obj(body) = event.body() else { return None };
    let is = |key: &str, value: &str| matches!(body.get(key), Some(CValue::Str(s)) if s == value);
    let of_a_scan = event.type_id().as_str() == crate::scan::OPERATION
        && is("domain", crate::scan::DOMAIN)
        && is("command", command);
    match body.get("reports") {
        Some(CValue::Str(form)) if of_a_scan && form != crate::scan::REPORTS && names_a_form(form) => {
            Some(form.clone())
        }
        _ => None,
    }
}

/// Whether `form` is a date and a number, as `2026-12-22.7`.
fn names_a_form(form: &str) -> bool {
    let digits = |s: &str, most: usize| (1..=most).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let Some((date, number)) = form.split_once('.') else { return false };
    date.len() == 10 && date.split('-').count() == 3 && date.split('-').all(|part| digits(part, 4)) && digits(number, 4)
}

const CANCELLED: &str = "the replay was cancelled";

fn cannot(why: impl fmt::Display) -> BusStepError {
    BusStepError::new(BusStepError::NOT_REPLAYABLE, why.to_string())
}

/// What a difference says besides, if another version of the program recorded the entry.
const OTHER_PROGRAM: &str =
    ". Another version of the program recorded the entry: the difference may be one between the \
versions";
const OF_THE_REPLAY: &str = "This is a limit of the replay, not damage in the project";

/// A bound of this module that stops the replay of an entry. It says nothing against the project.
fn limit(why: &str) -> BusStepError {
    cannot(format!("resource: {why} for one replay. {OF_THE_REPLAY}"))
}

fn differs(what: &str, why: impl fmt::Display) -> BusStepError {
    BusStepError::new(what, why.to_string())
}

/// The members of the header that differ between `entry` and `draft` in its place, or why that entry
/// cannot be built.
pub(super) fn fields_that_differ(draft: EntryDraft, entry: &VerifiedEntry) -> Result<Vec<String>, String> {
    fid_bus::recorded_run::differs(draft, entry).map_err(|e| match e {
        NotRun::Never(why) | NotRun::Refused(why) | NotRun::NotAllowed(why) => why,
        NotRun::Failed(e) => e.to_string(),
        NotRun::Cancelled | NotRun::NoEntry => "the entry cannot be built again".to_string(),
    })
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
        max_reread: u64,
        span: &Span,
        parent: Option<&Path>,
    ) -> Result<Replay<'a>, BusError> {
        let scratch = Scratch::new(parent)?;
        let tree = Arc::new(Mutex::new(UndoTree::new()));
        let table = Arc::new(BranchHook::new(Branches::default()));
        let again = Again {
            namespace: past.namespace,
            project: past.project,
            identified: past.identified,
            tree: Arc::clone(&tree),
        };
        let project =
            OpenedProject { inner: Inner::ReadOnly { store: Arc::clone(&scratch.store) }, lock_warnings: Vec::new() };
        let Composed { open, held, at, .. } = composition.open_with(project, Some(again))?;
        let router = router_for(WORKING_BRANCH, None)?;
        let (handlers, state) = composition.branch_parts(&open, WORKING_BRANCH, held, at, None, router)?;
        let then =
            Arc::new(Then { store: Arc::clone(&scratch.store), state: Arc::clone(&state), agent: Mutex::default() });
        let activity = scratch.roots.join("activity");
        let run = RecordedRun::new(RecordedRunParts {
            table: Arc::clone(&composition.table),
            handlers,
            state: Arc::clone(&then) as Arc<dyn RecordedState>,
            outputs: state as Arc<dyn OutputSource>,
            branches: Arc::clone(&table) as Arc<dyn BranchState>,
            streams: Streams::new(Arc::new(ActivityLog::new(
                activity,
                ActivityLogConfig::default(),
                composition.manifests,
            ))),
            stream: RECORD_STREAM.to_string(),
            branch: BranchName::parse(WORKING_BRANCH).map_err(|e| invariant(&format!("working branch: {e:?}")))?,
            manifests: composition.manifests,
        })?;
        Ok(Replay {
            composition,
            past,
            cancel,
            max_reread,
            branch: span.branch.clone(),
            from: span.from_seq,
            entries: RefCell::default(),
            steps: RefCell::new(Steps {
                scratch,
                broken: None,
                states: VecDeque::new(),
                whole: BTreeSet::new(),
                from_events: BTreeMap::new(),
                stopped: None,
                branched: true,
                refolded: 0,
                reread: None,
                moved: Vec::new(),
            }),
            run,
            then,
            table,
            tree,
            sessions: BTreeMap::new(),
            own_from: 0,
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
                let seq = u64::try_from(row.seq).map_err(|_| invariant("a sequence is negative"))?;
                if self.cancel.is_cancelled() {
                    steps.stopped = Some(seq);
                    return Err(invariant(CANCELLED));
                }
                // The header of a session is written with its first entry, after the command of that
                // has run (D-077).
                if row.kind == EntryKind::SessionHeader.as_str() && seq + 1 == end {
                    break;
                }
                if row.kind == EntryKind::HeadMove.as_str() && row.branch == self.branch && seq >= self.from {
                    let moved = self.head_move(steps, seq);
                    if steps.stopped.is_some() {
                        return Err(invariant(CANCELLED));
                    }
                    steps.moved.push(moved);
                }
                self.follow(steps, &row)?;
                steps.scratch.add(&self.past.store, row)?;
            }
            Ok(())
        };
        go(steps).map_err(|e| {
            let why = steps.no_room().unwrap_or_else(|| format!("{e}: {}", e.detail().as_untrusted_str()));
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
            HeaderBody::SessionHeader(_) | HeaderBody::PrincipalUpgrade(_) => self.then.branch_head(&row.branch)?,
        };
        let held = same_as.and_then(|h| steps.states.iter().find(|(at, _)| *at == h)).map(|(_, held)| held.clone());
        if let Some(held) = held {
            steps.keep(header.hash, held);
        }
        let defs = &self.composition.defs;
        // As in an open project: no state comes before the entry that made it.
        let undoable = |id: &str, major: u32| {
            id != fid_project::lifecycle::CREATE_PROJECT
                && defs.get(&format!("{id}@{major}")).is_some_and(|d| d.undo == Undo::HeadMove)
        };
        self.tree.lock().map_err(|_| poisoned())?.apply_header(&header, undoable).map_err(|e| undo_bus_error(&e))?;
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
            return Err(limit("the entries jump between too many distant states"));
        }
        let held = self.past.along(&path).map_err(|e| cannot(format!("the state before the entry: {e}")))?;
        steps.keep(head, held.clone());
        Ok(held)
    }

    /// Runs what `entry` records with `run`. The scratch project is where it was then. `writes`: the
    /// command writes a file.
    fn again<T>(
        &self,
        steps: &mut Steps,
        entry: &VerifiedEntry,
        record: &ReplayRecord,
        outside: Outside,
        writes: bool,
        run: impl FnOnce() -> Result<T, NotRun>,
    ) -> Result<T, BusStepError> {
        let head = self.then.branch_head(WORKING_BRANCH).map_err(cannot)?.unwrap_or(GENESIS_PREV);
        let held = self.state_at(steps, head)?;
        // An agent works on its own branch, which begins as the working branch is then.
        let branch = &entry.header().branch;
        let own = if branch == WORKING_BRANCH { None } else { self.then.branch_head(branch).map_err(cannot)? };
        let own = own.map(|head| self.state_at(steps, head)).transpose()?.map(|held| (branch.clone(), held));
        // A copy of what an agent did is on the target, and the agent finds there what the target has.
        let own = match self.made_on(entry.header())? {
            Some(on) => Some((on.as_str().to_string(), held.clone())),
            None => own,
        };
        self.place(steps, (held, head), own)?;
        let (given, read) = crate::observe::replay(record, &entry.payload().recorded_salts(), Some(outside), run);
        self.said(steps, entry, record, writes, given, read)
    }

    /// The branch of the agent whose command the entry with `header` is a promoted copy of, if it is one of an
    /// agent. A copy can be a copy of a copy.
    fn made_on(&self, header: &EntryHeader) -> Result<Option<BranchName>, BusStepError> {
        if header.promoted.is_none() || header.principal.kind != fid_types::PrincipalKind::Agent {
            return Ok(None);
        }
        let mut at = header.promoted;
        // Each is older than the one before, so this ends.
        while let Some(promoted) = at {
            let sql = "SELECT header FROM entries WHERE hash = ?1 AND stream = ?2";
            let key = (promoted.entry.to_string(), RECORD_STREAM);
            let bytes: Vec<u8> = self
                .past
                .store
                .read(|conn| conn.query_row(sql, key, |r| r.get(0)))
                .map_err(|e| cannot(format!("the entry that this one is a copy of: {e}")))?;
            let value = parse_with_limits(&bytes, fid_journal::MAX_HEADER_BYTES, MAX_DEPTH).map_err(cannot)?;
            let from = EntryHeader::from_value(&value).map_err(cannot)?;
            if from.hash != promoted.entry {
                return Err(cannot("damaged: the entry that this one is a copy of is another one"));
            }
            at = from.promoted;
            if at.is_none() {
                return BranchName::parse(&from.branch).map(Some).map_err(|e| cannot(format!("{e:?}")));
            }
        }
        Ok(None)
    }

    /// Puts the scratch project into the state `main` at the entry beside it, and the branch of an agent into
    /// its own.
    fn place(&self, steps: &mut Steps, main: (Held, Digest), own: Option<(String, Held)>) -> Result<(), BusStepError> {
        {
            let mut cell = self.then.state.cell.lock().map_err(|_| cannot("a lock of the replay is poisoned"))?;
            (cell.held, cell.at, cell.pending) = (main.0, main.1, 0);
            let agent = own.as_ref().map(|(branch, _)| branch.clone());
            cell.agents = own.into_iter().collect();
            *self.then.agent.lock().map_err(|_| cannot("a lock of the replay is poisoned"))? = agent;
        }
        if steps.branched {
            // It is read from the start of the journal, which work on many branches asks for again and again.
            let reread = steps.reread.map_or(0, |n| n.saturating_add(steps.scratch.last));
            steps.reread = Some(reread);
            if reread > self.max_reread {
                return Err(limit("there are too many changes of branches and entries on other branches"));
            }
            let table = replay_branches_store(&steps.scratch.store, RECORD_STREAM).map_err(cannot)?;
            self.table.replace(table).map_err(cannot)?;
            steps.branched = false;
        }
        Ok(())
    }

    /// What the run of a command says of its `entry`.
    fn said<T>(
        &self,
        steps: &mut Steps,
        entry: &VerifiedEntry,
        record: &ReplayRecord,
        writes: bool,
        given: Result<T, NotRun>,
        read: Result<(), crate::observe::Mismatch>,
    ) -> Result<T, BusStepError> {
        let failed = |e: &BusError| format!("the command fails: {e}");
        // A handler may have made something else of it, or nothing.
        if let Some(why) = steps.no_room() {
            steps.broken = Some(why.clone());
            return Err(cannot(why));
        }
        match (given, read) {
            (Err(NotRun::Failed(e @ BusError::Internal(..))), _) => {
                Err(cannot(format!("the program fails, which says nothing about the entry: {e}")))
            }
            (Err(NotRun::Failed(e)), _) if writes => {
                Err(cannot(format!("the command writes a file and fails; whether for the disk is not known: {e}")))
            }
            // These come before the command reads anything.
            (Err(NotRun::Never(why)), _) => Err(cannot(why)),
            (Err(NotRun::Refused(why)), _) => Err(cannot(format!("this program refuses the command: {why}"))),
            (Err(NotRun::Cancelled), _) => {
                steps.stopped = Some(entry.header().seq);
                Err(cannot(CANCELLED))
            }
            (Err(NotRun::NotAllowed(why)), _) => Err(self.not_allowed(entry.header(), record, &why)),
            // Another version of the program took this call. That this one refuses it says nothing about the entry.
            (Err(NotRun::Failed(e)), _) if self.other_program(entry.header()) => {
                Err(cannot(format!("another version of the program recorded the call, and this one refuses it: {e}")))
            }
            // What the command gave means nothing if it did not read what was recorded.
            (Err(NotRun::Failed(e)), Err(_)) => Err(differs(MISMATCH, failed(&e))),
            (_, Err(e)) => Err(differs(MISMATCH, format!("{OTHER_INPUTS}: {e:?}"))),
            // The recorded call succeeded, so this is a difference.
            (Err(NotRun::Failed(e)), Ok(())) => Err(differs(e.code().as_str(), failed(&e))),
            (Err(NotRun::NoEntry), Ok(())) => Err(differs("no_entry", "the command commits nothing")),
            (Ok(given), Ok(())) => Ok(given),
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
        if def.fs_effect != FsEffect::WriteRoot {
            return Ok(out);
        }
        for key in fid_bus::policy::fs::path_like_params(def) {
            let Some(CValue::Str(target)) = params.get(&key) else { continue };
            // A root alone: another parameter names the file in it.
            let alone = target.strip_prefix("root:").map(|t| t.strip_prefix("//").unwrap_or(t));
            if let Some(id) = alone.and_then(fid_io_reg::RootId::new) {
                let root = steps.scratch.roots.join(id.as_str());
                std::fs::create_dir_all(&root).map_err(|e| cannot(format!("a scratch folder: {e}")))?;
                out.insert(id.as_str().to_string(), root);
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

    /// The principal that `header` names cannot have made its entry. That is a difference under the rules that the
    /// entry names. Under other rules it may have been allowed.
    fn not_allowed(&self, header: &EntryHeader, record: &ReplayRecord, why: &str) -> BusStepError {
        let why = format!("a {} principal cannot have made the entry: {why}", header.principal.kind);
        let same = header.manifests.registry == self.composition.manifests.registry
            && record.context.get(POLICY) == Some(&policy_rules());
        if same {
            differs(NOT_ALLOWED, why)
        } else {
            cannot(format!("{why}, by the rules of this program"))
        }
    }

    /// Whether the entry names other commands than this program has.
    fn other_program(&self, header: &EntryHeader) -> bool {
        header.manifests.registry != self.composition.manifests.registry
    }

    /// Runs the recorded command of `ctx` and compares all of its entry that the loop does not.
    fn step(&self, ctx: ReplayDispatchContext<'_, '_>) -> Result<DispatchOutput, BusStepError> {
        let command = &ctx.call.command;
        let seq = ctx.observations.seq();
        let entries = self.entries.borrow();
        let entry = entries.get(&seq).ok_or_else(|| cannot("the entry is not in the span"))?;
        let payload = entry.payload.as_ref().ok_or_else(|| cannot("the payload is not in the project"))?;
        let HeaderBody::Command(recorded) = &entry.header.body else { return Err(cannot("not a command")) };
        let older = found_in_events(entry, &self.composition.manifests);
        let mut record = match payload.values.get(&Field::Replay) {
            Some(record) => ReplayRecord::from_value(record).map_err(cannot)?,
            // Its inputs are looked for below, once it is known what the project was before it.
            None if older => ReplayRecord::default(),
            None => return Err(cannot("the entry has no replay record")),
        };
        // First: an observation that nobody has asked for counts as a difference.
        let mut files = BTreeMap::new();
        for o in &record.observations {
            let kind = ObservationKind::parse(o.kind()).map_err(cannot)?;
            let served = ctx.observations.observe(&kind).map_err(|e| differs(MISMATCH, e.to_string()))?;
            if matches!(o, fid_journal::ObservedInput::Blob { .. }) {
                files.insert(served.digest.to_bytes(), Arc::from(served.bytes));
            }
        }
        self.replays_branch()?;
        if ctx.call.command != ctx.call.recorded_command {
            return Err(cannot("the command was changed since, and no change of old arguments is known here"));
        }
        // Before what this program does not run: what is closed to a principal is among that.
        if let Err(NotRun::NotAllowed(why)) = self.run.may(&verified(entry, payload)?, command) {
            return Err(self.not_allowed(&entry.header, &record, &why));
        }
        // The loop has asked for a complete record. The program has to know the command as one whose
        // record can be complete.
        if crate::observe::AUDITED.binary_search(&command.as_str()).is_err() {
            return Err(cannot("nobody has checked that the command reads nothing outside its entry"));
        }
        if let Some(gap) = self.composition.host_gaps().first() {
            return Err(cannot(format!("this program was started with inputs of its own ({gap})")));
        }
        // An older entry does not name it. If it was copied from another project, a difference shows nothing (below).
        if !older && record.context.get("namespace") != Some(&self.past.namespace.to_string()) {
            return Err(cannot("the project had another namespace when the command ran"));
        }

        let mut steps = self.steps.borrow_mut();
        let steps = &mut *steps;
        self.advance(steps, seq)?;
        let parent = entry.header.logical_parent.unwrap_or(GENESIS_PREV);
        let before = self.state_at(steps, parent)?;
        let events = events_of(payload.values.get(&Field::Events))?;
        let mut taken = 0;
        if older {
            (record, taken) = drawn(&ctx.call.args, &events, &before)?;
        }
        // The next entry starts from what was recorded, whatever this replay gives.
        let mut after = before.clone();
        after
            .apply(&events)
            .and_then(|()| after.note_operations(entry.header.hash, &origin(&entry.header), &events))
            .map_err(|e| cannot(format!("the recorded events do not fit the project: {}", e)))?;
        steps.keep(entry.header.hash, after);

        let entry = verified(entry, payload)?;
        let def = self.composition.defs.get(command.as_str());
        let def = def.ok_or_else(|| cannot("this program does not have the command"))?;
        if let CValue::Obj(args) = &ctx.call.args {
            let whole = |name: &String| match args.get(name) {
                Some(CValue::Str(path)) => fid_types::kept_path(path) != *path,
                _ => false,
            };
            if fid_bus::policy::fs::path_like_params(def).iter().any(whole) {
                return Err(cannot("the entry holds a whole path; the program that recorded it did not shorten it"));
            }
        }
        let actor = match entry.payload().values.get(&Field::Events) {
            Some(CValue::Arr(events)) => events.iter().find_map(crate::observe::NamedActor::of),
            _ => None,
        };
        // Only other versions of the program named a script as an agent. This one does not, so such an entry of its
        // own is a difference.
        let is_agent = entry.header().principal.kind == fid_types::PrincipalKind::Agent;
        let actor = actor.filter(|a| a.agent == is_agent || self.other_program(entry.header()));
        let version = session_of(&self.sessions, seq).and_then(|session| session.version.clone());
        // An entry that names the registry of this program has the form of this program.
        let elsewhere = entry.header().manifests.registry != self.composition.manifests.registry;
        let of_a_scan = def.effects.iter().any(|effect| effect == crate::scan::OPERATION);
        let reports = match events.as_slice() {
            [event] if elsewhere && of_a_scan => other_scan_reports(event, command.as_str()),
            _ => None,
        };
        let roots = self.roots(steps, def, &ctx.call.args)?;
        let outside = Outside { files, roots, actor, version, reports, ..Outside::default() };
        // Where the program and the entry cannot be compared, a difference is no finding.
        let unread = Arc::clone(&outside.unread);
        let other = outside.reports.clone();
        let excuse = || match &other {
            Some(form) => Some(format!(
                "the entry names another registry of commands and another form of the scan reports ({form}), so a \
                 difference says nothing about it"
            )),
            None => unread.lock().ok()?.clone(),
        };
        // The form of the reports does not explain that a command which ran to its end read something else.
        let of_the_form = other.is_some();
        // Who may give a command does not depend on either.
        let excused = |e: BusStepError| match excuse() {
            _ if of_the_form && e.code == MISMATCH && e.message.starts_with(OTHER_INPUTS) => e,
            // Nothing came out that its own parameters could be compared with.
            Some(why) if of_the_form && e.code != BusStepError::NOT_REPLAYABLE && e.code != NOT_ALLOWED => {
                cannot(format!("{why}: {}. Its parameters could not be checked", e.message))
            }
            Some(why) if e.code != BusStepError::NOT_REPLAYABLE && e.code != NOT_ALLOWED => {
                cannot(format!("{why}: {}", e.message))
            }
            _ => e,
        };
        let writes = def.fs_effect == fid_registry::FsEffect::WriteRoot;
        let on = self.made_on(entry.header())?.or_else(|| promoted_by_agent(&entry));
        let run = || self.run.command(&entry, on.as_ref(), self.cancel);
        let made = match self.again(steps, &entry, &record, outside, writes, run) {
            // With inputs that nobody has recorded, a command that fails or asks for others shows nothing.
            Err(e) if older && e.code != BusStepError::NOT_REPLAYABLE => {
                return Err(cannot(format!("{NOT_KEPT}, and with what its event shows: {}", e.message)))
            }
            made => made.map_err(excused)?,
        };
        let same = made.outputs == recorded.outputs
            && made.decisions == record.decisions
            && entry.payload().values.get(&Field::Events) == Some(&CValue::Arr(made.events.clone()));
        // With other events, outputs or decisions the loop has the finding. All of them are in the member
        // `command` of the header or in none, so any other member is a finding of its own.
        if older {
            if !same && seq < self.own_from {
                return Err(cannot("the events differ, and the project had another namespace when the command ran"));
            }
            if !same && taken > 1 {
                return Err(cannot(format!(
                    "{NOT_KEPT}. The events differ, and in which order the command drew its {taken} new IDs is not known"
                )));
            }
            steps.from_events.insert(seq, taken);
        }
        if !made.differs.is_empty() && (same || made.differs.iter().any(|name| name != "command")) {
            return Err(header_differs(&made.differs));
        }
        if !same {
            let events = entry.payload().values.get(&Field::Events);
            let decided = made.decisions == record.decisions;
            // The form of the reports explains other results, and nothing else that differs.
            let results =
                || decided && excuses::only_the_results((events, &recorded.outputs), (&made.events, &made.outputs));
            if let Some(why) = excuse().filter(|_| other.is_none() || results()) {
                return Err(cannot(format!("{why}: the events, outputs or decisions are not the same")));
            }
            let layout = || elsewhere.then(|| excuses::other_layout(command.as_str(), events, &made.events)).flatten();
            let export = || excuses::respelled(command.as_str(), events, &made.events).or_else(layout);
            if let Some(why) = (decided && made.outputs == recorded.outputs).then(export).flatten() {
                return Err(cannot(why));
            }
        }
        if made.differs.is_empty() {
            steps.whole.insert(seq);
        }
        let output = |o: &OutputDigest| {
            let kind = o.entity.clone().unwrap_or_else(|| "output".to_string());
            RecordedOutput::new(kind, None, fid_types::Digest::from_bytes(o.digest.0))
        };
        let outputs = made.outputs.iter().map(output).collect();
        Ok(DispatchOutput { events: made.events, outputs, decisions: made.decisions, ..DispatchOutput::default() })
    }

    /// A bus of this composition commits to the working branch, and for an agent to its own. A run of a
    /// program has a bus of its own, which a replay does not make.
    fn replays_branch(&self) -> Result<(), BusStepError> {
        let agent = BranchName::parse(&self.branch).is_ok_and(|b| b.owner() == fid_journal::branch::Owner::Agent);
        if agent || self.branch == WORKING_BRANCH {
            return Ok(());
        }
        Err(cannot(format!("this program replays the branch {WORKING_BRANCH} and those of agents only")))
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
        self.replays_branch()?;
        let payload = entry.payload.as_ref().ok_or_else(|| cannot("the payload is not in the project"))?;
        let tree = self.tree.lock().map_err(|_| cannot("a lock of the replay is poisoned"))?.clone();
        // Undo and redo go over what only wrote a file, without counting it.
        let tree = tree.pass_over(|command| self.composition.defs.get(command).is_some_and(only_exports));
        let counts = |d: &fid_types::Digest| !tree.node(d).is_some_and(|n| n.passed_over);
        let state = |d: &Digest| fid_types::Digest::from_bytes(d.0);
        let (from, to) = (state(&moved.from), state(&moved.to));
        // An undo of a promotion goes to the head that the branch had before it.
        let path = |d| tree.way_back(d).map_err(|e| cannot(e.detail()));
        let (back, forth) = (path(&from)?, path(&to)?);
        let mut params = vec![("branch", text(&entry.header.branch))];
        // An undo goes back along the way to where it starts; a redo is the other way round.
        let distance = if let Some(at) = back.iter().position(|d| *d == to) {
            *name = "journal.undo@1".to_string();
            back.iter().skip(at + 1).filter(|d| counts(d)).count()
        } else if let Some(at) = back
            .iter()
            .rposition(|d| forth.contains(d))
            .filter(|at| !back.iter().skip(at + 1).any(counts))
            .and_then(|at| forth.iter().position(|d| back.get(at) == Some(d)))
        {
            *name = "journal.redo@1".to_string();
            if let Some(child) = forth.get(at + 1) {
                if !tree.is_of(child, &entry.header.branch) {
                    return Err(cannot(OTHER_RULES));
                }
                params.push(("child", text(child.as_str())));
            }
            // The first one is named, and so it counts whatever it is.
            1 + forth.iter().skip(at + 2).filter(|d| counts(d)).count()
        } else if tree.path(&from).is_ok_and(|p| p.contains(&to)) || tree.path(&to).is_ok_and(|p| p.contains(&from)) {
            return Err(cannot(OTHER_RULES));
        } else {
            return Err(differs("head_move", "the head moved to a state that no undo or redo leads to"));
        };
        // A redo over more than that names an export first, which only counts when it is named.
        if distance > fid_journal::undo::MAX_STEPS as usize {
            return Err(cannot("the head moved by more steps than one call can name"));
        }
        params.push(("steps", CValue::Num(distance as f64)));
        let command = fid_types::CommandId::parse(name).map_err(cannot)?;
        let entry = verified(entry, payload)?;
        let run = || self.run.head_move(&entry, &command, object(params), self.cancel);
        let differing = self.again(steps, &entry, &ReplayRecord::default(), Outside::default(), false, run)?;
        if differing.is_empty() {
            return Ok(());
        }
        Err(header_differs(&differing))
    }
}

const OTHER_RULES: &str = "an earlier version of the program moved the head by other rules for promotions";

/// The entry with its checks, which the loop has made of the same parts.
fn verified(entry: &ReplayEntry, payload: &EntryPayload) -> Result<VerifiedEntry, BusStepError> {
    VerifiedEntry::check(entry.header.clone(), payload.clone())
        .map_err(|e| cannot(format!("damaged: the payload does not fit the commitments of its header: {e:?}")))
}

fn header_differs(names: &[String]) -> BusStepError {
    differs("header", format!("events and outputs are the same, but the entry differs in: {}", names.join(", ")))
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
    /// [`MAX_REREAD`], but for a test.
    pub(super) max_reread: u64,
    /// Why the state of the project could not be read, which leaves nothing to replay.
    pub(super) unread: Option<String>,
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
    /// See [`Steps::from_events`].
    from_events: BTreeMap<u64, usize>,
    /// The entries that another version of the program recorded.
    of_others: BTreeSet<u64>,
    /// By sequence: the outcome and the item of the report.
    items: BTreeMap<u64, (ReplayOutcome, CValue)>,
    /// Entries that hold no change: they say who wrote and since when.
    no_change: Vec<CValue>,
    /// Entries that made a project, which are compared and not run.
    checked: BTreeMap<u64, CValue>,
    /// Any other entry that nothing replays.
    skipped: Vec<CValue>,
    /// How many of them have a change. The others only say where something was lost.
    left_out: u64,
    registries: BTreeSet<String>,
    kernels: BTreeSet<String>,
    /// Those of them that were in development.
    unreleased: BTreeSet<String>,
    /// The session headers of the journal, by sequence.
    sessions: BTreeMap<u64, Session>,
    /// The versions of the program that recorded the entries.
    versions: BTreeSet<String>,
    /// The profiles of the sessions in which the entries were recorded.
    profiles: BTreeSet<String>,
    attested: bool,
    any: bool,
    /// The kinds of principal that the entries with a change name.
    kinds: BTreeSet<&'static str>,
    /// The check of the whole journal, which came first.
    proof: Proof,
    /// The entry from which on the project could not be read.
    unreadable: Option<u64>,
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

/// Why an entry that comes out different is no difference.
fn after_damage(from: u64, own: &str) -> String {
    match from {
        0 => format!("the journal could not be checked, so its inputs may be damaged; {own}"),
        n => format!("the journal is damaged at entry {n}, so its inputs may be too; {own}"),
    }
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

/// What a row of `entries` says beside its header. Nothing protects it but the comparison with that.
struct Columns {
    seq: i64,
    branch: String,
    kind: String,
    stream: String,
    hash: String,
}

impl Columns {
    fn fits(&self, header: &[u8]) -> bool {
        let read = parse_with_limits(header, fid_journal::MAX_HEADER_BYTES, MAX_DEPTH).ok();
        let Some(header) = read.and_then(|v| EntryHeader::from_value(&v).ok()) else { return false };
        i64::try_from(header.seq) == Ok(self.seq)
            && header.branch == self.branch
            && header.stream == self.stream
            && header.kind().as_str() == self.kind
            && header.hash.to_string() == self.hash
            && header.compute_hash().is_ok_and(|h| h == header.hash)
    }
}

/// The blobs that `entry` names in its payload: the content of its events and the files that it has read.
fn named(entry: &ReplayEntry) -> Result<BTreeSet<fid_types::Digest>, String> {
    let payload = entry.payload.as_ref().ok_or("the payload is not in the project")?;
    let mut out = BTreeSet::new();
    if let Some(events) = payload.values.get(&Field::Events) {
        let events = events_of(Some(events)).map_err(|e| e.message)?;
        let refs = fid_bus::pipeline::project_blob_refs(&events).map_err(|e| e.to_string())?;
        out.extend(refs.iter().map(|d| fid_types::Digest::from_bytes(d.0)));
    }
    if let Some(record) = payload.values.get(&Field::Replay) {
        let record = ReplayRecord::from_value(record).map_err(|e| e.to_string())?;
        out.extend(record.observations.iter().filter_map(|o| match o {
            fid_journal::ObservedInput::Blob { digest, .. } => Some(fid_types::Digest::from_bytes(digest.0)),
            fid_journal::ObservedInput::Inline { .. } => None,
        }));
    }
    Ok(out)
}

/// What the replay record of `entry` lacks, if it is not complete.
fn incomplete(entry: &ReplayEntry) -> Option<String> {
    let HeaderBody::Command(_) = &entry.header.body else { return None };
    let payload = entry.payload.as_ref()?;
    let Some(record) = payload.values.get(&Field::Replay) else {
        return Some(NOT_KEPT.to_string());
    };
    let gaps = ReplayRecord::from_value(record).ok()?.gaps;
    let names: Vec<&str> = gaps.iter().map(String::as_str).collect();
    (!names.is_empty()).then(|| format!("the entry says that it lacks an input: {}", names.join(", ")))
}

impl Findings {
    /// The entries of a window before they are replayed.
    fn note(&mut self, entries: &[ReplayEntry], own: &Manifests) {
        for e in entries {
            let m = &e.header.manifests;
            self.registries.insert(m.registry.to_string());
            self.kernels.insert(m.kernel.to_string());
            if m.kernel_state.is_some() {
                self.unreleased.insert(m.kernel.to_string());
            }
            self.attested &= fid_journal::same_attested_kernel(m, own);
            if m.registry != own.registry {
                self.of_others.insert(e.header.seq);
            }
            self.any = true;
            if let Some(session) = session_of(&self.sessions, e.header.seq) {
                self.profiles.extend(session.profile.clone());
                self.versions.extend(session.version.clone());
            }
            if matches!(e.header.body, HeaderBody::Command(_) | HeaderBody::HeadMove(_)) {
                self.kinds.insert(e.header.principal.kind.as_str());
            }
        }
    }

    fn step(&mut self, step: &StepRecord, outcome: ReplayOutcome, why: Option<String>) {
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
        if let Some(ids) = self.from_events.get(&step.seq) {
            item.push(("ids_from_events", number(*ids as u64)));
        }
        if outcome != ReplayOutcome::Identical {
            let mut why = why.unwrap_or_else(|| reason(step));
            if outcome == ReplayOutcome::Divergent && self.of_others.contains(&step.seq) {
                // It may compute otherwise since, with nobody at fault.
                why.push_str(OTHER_PROGRAM);
            }
            item.push(("reason", text(&why)));
        }
        self.items.insert(step.seq, (outcome, object(item)));
    }

    /// Notes that the project could not be read on from the entry `seq`.
    fn unreadable(&mut self, seq: u64, why: &str) {
        if let Some((outcome, CValue::Obj(item))) = self.items.get_mut(&seq) {
            if *outcome == ReplayOutcome::Identical {
                *outcome = ReplayOutcome::NotReplayable;
                item.insert("outcome".to_string(), text(outcome.as_str()));
                item.insert("reason".to_string(), text(why));
            }
            return;
        }
        // Each window comes here again.
        if self.unreadable.replace(seq) != Some(seq) {
            let kind = format!("unreadable: {why}");
            self.skipped.push(object(vec![("seq", number(seq)), ("kind", text(&kind))]));
        }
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
            let other = moved.outcome == ReplayOutcome::Divergent && self.of_others.contains(&moved.seq);
            item.push(("reason", text(&format!("{why}{}", if other { OTHER_PROGRAM } else { "" }))));
        }
        self.items.insert(moved.seq, (moved.outcome, object(item)));
    }

    /// The entries of a window after it, up to where the replay came.
    /// `damaged` says what an entry has lost.
    fn rest(&mut self, headers: &[Heading], reached: u64, damaged: &BTreeMap<u64, String>) {
        for (seq, hash, kind, change) in headers.iter().filter(|h| h.0 <= reached) {
            self.head = Some((*seq, *hash));
            if self.items.contains_key(seq) || self.checked.contains_key(seq) || self.unreadable == Some(*seq) {
                continue;
            }
            let lost = damaged.get(seq);
            let kind = lost.map_or(kind.clone(), |why| format!("{kind}: {why}"));
            let item = object(vec![("seq", number(*seq)), ("kind", text(&kind))]);
            self.left_out += u64::from(*change);
            if *change || lost.is_some() {
                self.skipped.push(item);
            } else {
                self.no_change.push(item);
            }
        }
    }

    /// A change was carried out again (7).
    fn any_change(&self) -> bool {
        !self.items.is_empty()
    }

    /// `IDENTICAL` needs every point of the list "What is proven" of the spec node. The outcome of an entry
    /// says that it ran to its end and came out the same (4).
    fn aggregate(&self) -> ReplayOutcome {
        let visited = [self.items.len(), self.no_change.len(), self.checked.len()].iter().sum::<usize>() as u64;
        let proven = self.proof.holds()                              // 1 and 2
            && visited == self.proof.entries                         // 3
            && self.skipped.is_empty()
            && self.unreadable.is_none()
            && self.any_change()
            && (self.one_branch || self.elsewhere.is_empty())        // 5
            && !self.cancelled; // 6
        let least = if proven { ReplayOutcome::Identical } else { ReplayOutcome::NotReplayable };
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
            // A payload that is not there takes no memory; its entry says that it is missing.
            let Ok(digest) = fid_types::Digest::parse(&digest) else { continue };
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
    /// for a project and not for a branch, it is then no match. A row that names another stream than the
    /// record belongs to no journal that this program writes, and one whose columns say other things than
    /// its header is forged. The check of the journal finds both; here they are named.
    ///
    /// Where the query names no end of the span, the whole journal counts, and not only what lies between
    /// the first and the last entry of the branch.
    fn elsewhere(&self, span: &Span, query: &ReplayQuery, found: &mut Findings) -> Result<(), BusError> {
        let bound = |n: u64| i64::try_from(n).map_err(|_| invariant("a sequence is out of range"));
        let first = query.from_seq.map_or(Ok(0), bound)?;
        let last = query.to_seq.map_or(Ok(i64::MAX), bound)?;
        let ends = (first, last, span.branch.as_str(), RECORD_STREAM);
        // Beside a row that does not fit its entry, why.
        let rows: Vec<(Columns, Option<Option<String>>)> = self
            .past
            .store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT seq, branch, kind, stream, hash, header FROM entries \
                     WHERE seq >= ?1 AND seq <= ?2 AND (branch <> ?3 OR stream <> ?4) ORDER BY seq",
                )?;
                let rows = st.query_map(ends, |r| {
                    let header: Vec<u8> = r.get(5)?;
                    let row = Columns {
                        seq: r.get(0)?,
                        branch: r.get(1)?,
                        kind: r.get(2)?,
                        stream: r.get(3)?,
                        hash: r.get(4)?,
                    };
                    let fits = if row.fits(&header) { None } else { Some(crate::newer::of_header(&header)) };
                    Ok((row, fits))
                })?;
                rows.collect()
            })
            .map_err(storage)?;
        found.one_branch = query.branch.is_some();
        found.elsewhere = rows
            .into_iter()
            .map(|(Columns { seq, branch, kind, stream, .. }, fits)| {
                let kind = if stream == RECORD_STREAM { kind } else { format!("{kind} in the stream {stream}") };
                let kind = match fits {
                    None => kind,
                    Some(Some(newer)) => format!("{kind}: {newer}"),
                    Some(None) => format!("{kind}: the row does not fit its entry"),
                };
                object(vec![("seq", text(&seq.to_string())), ("branch", text(&branch)), ("kind", text(&kind))])
            })
            .collect();
        Ok(())
    }

    /// Compares an entry that made a project or a copy of it. The check of the journal has compared what it
    /// names with the project; `damaged` says if that does not agree.
    fn agrees(
        &self,
        run: &RecordedRun,
        entry: Option<&ReplayEntry>,
        damaged: Option<&String>,
    ) -> Result<(), (ReplayOutcome, String)> {
        let not = |why: String| (ReplayOutcome::NotReplayable, why);
        if let Some(why) = damaged {
            return Err(not(why.clone()));
        }
        let entry = entry.ok_or_else(|| not("the entry is not in the span".to_string()))?;
        let payload = entry.payload.as_ref().ok_or_else(|| not("the payload is not in the project".to_string()))?;
        let seq = entry.header.seq;
        let entry = verified(entry, payload).map_err(|e| not(e.message))?;
        let before = match copied_at(&entry) {
            Some(head) => self.main_at(&head),
            None => self.before(seq),
        };
        let before = before.map_err(|e| not(e.to_string()))?;
        if let Some(why) = refused_parameters(&entry) {
            return Err(not(why));
        }
        let HeaderBody::Command(c) = &entry.header().body else { return Err(not("not a command".to_string())) };
        let id = fid_types::CommandId::parse(&format!("{}@{}", c.id, c.major)).map_err(|e| not(e.to_string()))?;
        // The entry does not say by which rules it was made, so this is no difference.
        run.may(&entry, &id).map_err(|e| {
            let kind = entry.header().principal.kind;
            not(match e {
                NotRun::NotAllowed(why) => {
                    format!("a {kind} principal cannot have made the entry: {why}, by the rules of this program")
                }
                NotRun::Never(why) | NotRun::Refused(why) => why,
                NotRun::Failed(e) => e.to_string(),
                NotRun::Cancelled | NotRun::NoEntry => "the rights were not looked at".to_string(),
            })
        })?;
        match not_as_written(&entry, before) {
            Ok(names) if names.is_empty() => Ok(()),
            Ok(names) => Err((ReplayOutcome::Divergent, header_differs(&names).message)),
            Err(why) => Err(not(why)),
        }
    }

    /// The last entry of the working branch before `seq`.
    fn before(&self, seq: u64) -> Result<Digest, BusError> {
        let seq = i64::try_from(seq).map_err(|_| invariant("a sequence is out of range"))?;
        let read = self.past.store.read(|conn| {
            let sql = "SELECT hash FROM entries WHERE branch = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT 1";
            let mut st = conn.prepare(sql)?;
            let mut rows = st.query_map((WORKING_BRANCH, seq), |r| r.get::<_, String>(0))?;
            rows.next().transpose()
        });
        let hash = read.map_err(storage)?;
        Ok(hash.and_then(|h| parse_digest(&h)).unwrap_or(GENESIS_PREV))
    }

    /// The last entry of the working branch up to `head`, which can be on another one.
    fn main_at(&self, head: &Digest) -> Result<Digest, BusError> {
        let sql = "SELECT seq FROM entries WHERE hash = ?1";
        let seq: i64 =
            self.past.store.read(|conn| conn.query_row(sql, [head.to_string()], |r| r.get(0))).map_err(storage)?;
        self.before(u64::try_from(seq).map_err(|_| invariant("a sequence is out of range"))?.saturating_add(1))
    }

    /// Reads every blob that the entries of `part` name from the project itself and says which entries have
    /// lost something. The scratch project cannot show it: a command that runs again writes the same blobs
    /// there. What an entry names is in its payload; the rows of `entry_blobs` have to say the same.
    /// `sound` holds what was read before.
    fn damaged(
        &self,
        part: &Span,
        entries: &[ReplayEntry],
        cancel: &CancelToken,
        sound: &mut BTreeSet<fid_types::Digest>,
    ) -> Result<BTreeMap<u64, String>, BusError> {
        let bound = |n: u64| i64::try_from(n).map_err(|_| invariant("a sequence is out of range"));
        let ends = [bound(part.from_seq)?, bound(part.to_seq)?];
        let rows: Vec<(i64, String)> = self
            .past
            .store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT e.seq, b.digest FROM entries e JOIN entry_blobs b ON b.entry_hash = e.hash \
                     WHERE e.seq >= ?1 AND e.seq <= ?2 AND b.role <> 'payload' ORDER BY e.seq",
                )?;
                let rows = st.query_map(ends, |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect()
            })
            .map_err(storage)?;
        let mut listed: BTreeMap<u64, BTreeSet<fid_types::Digest>> = BTreeMap::new();
        let mut malformed = BTreeSet::new();
        for (seq, digest) in rows {
            let seq = u64::try_from(seq).map_err(|_| invariant("a sequence is negative"))?;
            let Ok(digest) = fid_types::Digest::parse(&digest) else {
                malformed.insert(seq);
                continue;
            };
            listed.entry(seq).or_default().insert(digest);
        }
        let mut out = BTreeMap::new();
        for entry in entries {
            let seq = entry.header.seq;
            let listed = listed.remove(&seq).unwrap_or_default();
            let lost = match named(entry) {
                _ if malformed.contains(&seq) => {
                    Some("the project lists something for the entry that is no digest".to_string())
                }
                Err(why) => Some(why),
                Ok(named) if !named.is_subset(&listed) => {
                    Some("the project does not list a blob that the entry names".to_string())
                }
                Ok(_) => self.unsound(&listed, cancel, sound),
            };
            if cancel.is_cancelled() {
                break;
            }
            if let Some(why) = lost {
                out.insert(seq, format!("missing: {why}"));
            }
        }
        Ok(out)
    }

    /// Why one of `blobs` cannot be read from the project, if there is one.
    fn unsound(
        &self,
        blobs: &BTreeSet<fid_types::Digest>,
        cancel: &CancelToken,
        sound: &mut BTreeSet<fid_types::Digest>,
    ) -> Option<String> {
        for blob in blobs {
            if sound.contains(blob) {
                continue;
            }
            if let Err(e) = self.past.store.blobs().check_object(blob, &|| cancel.is_cancelled()) {
                return Some(format!("a blob that the entry names cannot be read: {e}"));
            }
            sound.insert(*blob);
        }
        None
    }

    /// Notes that the entries of `span` cannot be read because of `why`. Only their rows are looked at.
    fn unread(&self, span: &Span, why: &str, found: &mut Findings) -> Result<(), BusError> {
        let bound = |n: u64| i64::try_from(n).map_err(|_| invariant("a sequence is out of range"));
        let ends = (bound(span.from_seq)?, bound(span.to_seq)?, span.branch.as_str());
        let rows: Vec<(i64, String, String)> = self
            .past
            .store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT seq, hash, kind FROM entries WHERE seq >= ?1 AND seq <= ?2 AND branch = ?3 ORDER BY seq",
                )?;
                let rows = st.query_map(ends, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                rows.collect()
            })
            .map_err(storage)?;
        let kinds = [EntryKind::Command.as_str(), EntryKind::HeadMove.as_str()];
        for (seq, entry, command) in rows {
            let seq = u64::try_from(seq).map_err(|_| invariant("a sequence is negative"))?;
            if kinds.contains(&command.as_str()) {
                let (outcome, reason) = (ReplayOutcome::NotReplayable, Some(why.to_string()));
                found.head_move(Moved { seq, entry, command, outcome, reason });
            }
        }
        // It may be an entry without a change that cannot be read.
        found.unreadable(span.from_seq, why);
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
        let mut bus = Replay::new(&composition, &self.past, cancel, self.max_reread, span, self.scratch.as_deref())?;
        bus.sessions.clone_from(&found.sessions);
        bus.own_from = found.proof.own_from();
        // No quantity has a tolerance here: exact is exact.
        let exact: BTreeMap<String, Tolerance> = BTreeMap::new();
        let mut sound: BTreeSet<fid_types::Digest> = BTreeSet::new();
        let below = found.proof.sound_below();
        for part in self.windows(span)? {
            let (from, to) = (part.from_seq, part.to_seq);
            let entries = match StoreSpanSource::from_store(&self.past.store).entries(&part) {
                Ok(entries) => entries,
                Err(e) => {
                    // From here on nothing can be compared.
                    return self.unread(&Span { from_seq: from, ..span.clone() }, &format!("{e}"), found);
                }
            };
            // A sound journal has read them already.
            let mut damaged =
                if found.proof.holds() { BTreeMap::new() } else { self.damaged(&part, &entries, cancel, &mut sound)? };
            for (seq, why) in found.proof.lost.range(from..=to) {
                damaged.entry(*seq).or_insert_with(|| why.clone());
            }
            found.note(&entries, &composition.manifests);
            let headers = headers(&entries);
            let older = |e: &ReplayEntry| found_in_events(e, &composition.manifests);
            let lacking: BTreeMap<u64, String> =
                entries.iter().filter(|e| !older(e)).filter_map(|e| Some((e.header.seq, incomplete(e)?))).collect();
            let recorded = span_to_recorded_span_but(&entries, &older).map_err(|e| run_error(&e))?;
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
                    replay_kernel: fid_types::Digest::from_bytes(composition.manifests.attested_or_none().0),
                    // The journal does not say on which platform it was written, so nothing is excused.
                    same_platform_class: true,
                    limits: ReplayLimits::default(),
                },
            )
            .map_err(|e| run_error(&e))?;
            let outcomes =
                run.classify_all(&exact, Some(&observations)).map_err(|e| invariant(&format!("replay: {e}")))?;
            let whole = std::mem::take(&mut bus.steps.borrow_mut().whole);
            found.from_events.append(&mut bus.steps.borrow_mut().from_events);
            // A command that was stopped is no finding, and nor is one after it.
            let stopped = bus.steps.borrow().stopped.unwrap_or(u64::MAX);
            for (step, result) in run.steps.iter().zip(&outcomes).filter(|(s, _)| s.seq < stopped) {
                // The loop compares events, outputs and decisions. A match needs the whole entry.
                let (mut outcome, mut why) = (result.outcome, lacking.get(&step.seq).cloned());
                if makes_a_project(step.recorded_command.as_str()) {
                    match self.agrees(&bus.run, bus.entries.borrow().get(&step.seq), damaged.get(&step.seq)) {
                        Ok(()) => {
                            let kind = text(step.recorded_command.as_str());
                            let item = object(vec![("seq", number(step.seq)), ("kind", kind)]);
                            found.checked.insert(step.seq, item);
                        }
                        Err((ReplayOutcome::Divergent, own)) if step.seq >= below => {
                            found.step(step, ReplayOutcome::NotReplayable, Some(after_damage(below, &own)));
                        }
                        Err((outcome, why)) => found.step(step, outcome, Some(why)),
                    }
                    continue;
                }
                if outcome == ReplayOutcome::Identical && !whole.contains(&step.seq) {
                    outcome = ReplayOutcome::Divergent;
                    why = Some("the entry does not come out with its hash".to_string());
                }
                if let Some(StepError::PayloadCommitmentMismatch(own)) = &step.error {
                    outcome = ReplayOutcome::NotReplayable;
                    why = Some(format!("damaged: the payload does not fit the commitments of its header: {own}"));
                }
                if let (true, Some(lost)) = (outcome == ReplayOutcome::Identical, damaged.get(&step.seq)) {
                    outcome = ReplayOutcome::NotReplayable;
                    why = Some(lost.clone());
                }
                if outcome == ReplayOutcome::Divergent && step.seq >= below {
                    outcome = ReplayOutcome::NotReplayable;
                    let own = why.unwrap_or_else(|| reason(step));
                    why = Some(match damaged.get(&step.seq) {
                        Some(lost) => format!("{lost}; {own}"),
                        None => after_damage(below, &own),
                    });
                }
                found.step(step, outcome, why);
            }
            let mut reached = run.steps.last().map_or(from.saturating_sub(1), |s| s.seq);
            if !run.cancelled && !cancel.is_cancelled() {
                // The head moves after the last command.
                let mut steps = bus.steps.borrow_mut();
                // An entry that is left counts as skipped.
                if let Err(e) = bus.advance(&mut steps, to.saturating_add(1)) {
                    if steps.stopped.is_none() {
                        found.unreadable(steps.scratch.last.saturating_add(1), &e.message);
                    }
                }
                reached = to;
            }
            if let Some(stopped) = bus.steps.borrow().stopped {
                reached = stopped.saturating_sub(1);
            }
            for moved in bus.steps.borrow_mut().moved.drain(..) {
                found.head_move(match damaged.get(&moved.seq) {
                    Some(lost) if moved.outcome == ReplayOutcome::Identical => {
                        Moved { outcome: ReplayOutcome::NotReplayable, reason: Some(lost.clone()), ..moved }
                    }
                    Some(lost) if moved.outcome == ReplayOutcome::Divergent && moved.seq >= below => {
                        Moved { outcome: ReplayOutcome::NotReplayable, reason: Some(lost.clone()), ..moved }
                    }
                    None if moved.outcome == ReplayOutcome::Divergent && moved.seq >= below => {
                        let reason = Some(after_damage(below, moved.reason.as_deref().unwrap_or_default()));
                        Moved { outcome: ReplayOutcome::NotReplayable, reason, ..moved }
                    }
                    _ => moved,
                });
            }
            found.cancelled = run.cancelled || cancel.is_cancelled();
            found.rest(&headers, reached, &damaged);
            if found.cancelled {
                break;
            }
        }
        Ok(())
    }

    /// The replayer of the project in `store`, for a program that does not open it as a session.
    pub(super) fn of(composition: Composition, store: Arc<Store>) -> Replayer {
        // Only whether the project has an identity counts here: the state is folded as it is replayed.
        let read = || {
            let identified = fold(&store, head_payloads(&store, WORKING_BRANCH)?)?.identified;
            Ok::<_, BusError>((identified, identity_of(&store, identified)?))
        };
        let read = || read().map_err(|e| crate::newer::or(&store, e));
        // The report still says what is damaged.
        let (identified, (namespace, project), unread) = match read() {
            Ok((identified, ids)) => (identified, ids, None),
            Err(e) => {
                (false, (Uuid::from_u128(0), Uuid::from_u128(0)), Some(format!("the project cannot be read: {e}")))
            }
        };
        let base = Arc::new(GeometryState::new(namespace));
        Replayer {
            composition,
            past: Past { base, store, namespace, project, identified, left: None },
            scratch: None,
            max_reread: MAX_REREAD,
            unread,
        }
    }

    /// The report of a replay that runs no command, because of `why`.
    pub(super) fn refuse(
        &self,
        mode: Mode,
        span: &Span,
        query: &ReplayQuery,
        why: &str,
        cancelled: bool,
        proof: Proof,
    ) -> Result<CValue, BusError> {
        let mut found =
            Findings { attested: true, cancelled, proof, sessions: self.sessions()?, ..Findings::default() };
        self.elsewhere(span, query, &mut found)?;
        for part in self.windows(span)? {
            let entries = match StoreSpanSource::from_store(&self.past.store).entries(&part) {
                Ok(entries) => entries,
                Err(e) => {
                    let rest = Span { from_seq: part.from_seq, ..span.clone() };
                    self.unread(&rest, &format!("{why}; {e}"), &mut found)?;
                    break;
                }
            };
            found.note(&entries, &self.composition.manifests);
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
            found.rest(&headers, part.to_seq, &BTreeMap::new());
        }
        Ok(self.report(mode, span, query, found))
    }

    pub(super) fn replay_in(&self, mode: Mode, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError> {
        let span = match self.span(query) {
            Ok(span) => span,
            // Its rows cannot be read. A wrong question is an error of the caller.
            Err(e @ BusError::Internal(..)) => {
                let from = query.from_seq.unwrap_or(1);
                let to = query.to_seq.unwrap_or(from);
                let span = Span::new(query.branch(), from, to).map_err(|e| run_error(&e))?;
                let proof = Proof::of(&self.past.store, &span, cancel);
                return self.unreadable(mode, &span, query, proof, e);
            }
            Err(e) => return Err(e),
        };
        let used = fid_types::Digest::from_bytes(self.composition.manifests.kernel.0);
        if let Some(kernel) = query.kernel.filter(|k| *k != used) {
            let why = format!("kernel {kernel}: this program does not have it");
            return self.refuse(mode, &span, query, &why, false, Proof::none(&why));
        }
        let proof = Proof::of(&self.past.store, &span, cancel);
        let done = match proof.newer.as_ref().or(self.unread.as_ref()) {
            Some(why) => self.refuse(mode, &span, query, why, cancel.is_cancelled(), proof.clone()),
            None => {
                let sessions = self.sessions()?;
                let mut found = Findings { attested: true, proof: proof.clone(), sessions, ..Findings::default() };
                self.elsewhere(&span, query, &mut found)
                    .and_then(|()| self.walk(&span, cancel, &mut found))
                    .map(|()| self.report(mode, &span, query, found))
            }
        };
        match done {
            Err(e @ BusError::Internal(..)) if proof.damaged() => self.unreadable(mode, &span, query, proof, e),
            done => done,
        }
    }

    /// What each session header of the journal says. A header that does not read is for the check of the
    /// journal to name; here it ends the session before it.
    fn sessions(&self) -> Result<BTreeMap<u64, Session>, BusError> {
        let said = |header: &[u8]| {
            let value = parse_with_limits(header, fid_journal::MAX_HEADER_BYTES, MAX_DEPTH).ok()?;
            match EntryHeader::from_value(&value).ok()?.body {
                HeaderBody::SessionHeader(session) => Some(Session {
                    profile: session.profile_digest.map(|d| d.to_string()),
                    version: Some(session.app_version),
                }),
                _ => None,
            }
        };
        let kind = EntryKind::SessionHeader.as_str();
        let rows: Vec<(i64, Session)> = self
            .past
            .store
            .read(|conn| {
                let mut st =
                    conn.prepare("SELECT seq, header FROM entries WHERE kind = ?1 AND stream = ?2 ORDER BY seq")?;
                let rows = st.query_map((kind, RECORD_STREAM), |r| {
                    Ok((r.get(0)?, r.get::<_, Vec<u8>>(1).ok().and_then(|h| said(&h)).unwrap_or_default()))
                })?;
                rows.collect()
            })
            .map_err(storage)?;
        Ok(rows.into_iter().filter_map(|(seq, p)| Some((u64::try_from(seq).ok()?, p))).collect())
    }

    /// The report of a journal that is too damaged to look at its entries one by one.
    fn unreadable(
        &self,
        mode: Mode,
        span: &Span,
        query: &ReplayQuery,
        proof: Proof,
        why: BusError,
    ) -> Result<CValue, BusError> {
        if !proof.damaged() {
            return Err(why);
        }
        let mut found = Findings { proof, ..Findings::default() };
        let at = found.proof.sound_below().clamp(span.from_seq, span.to_seq.max(span.from_seq));
        found.unreadable(at, &format!("{why}: {}", why.detail().as_untrusted_str()));
        Ok(self.report(mode, span, query, found))
    }

    fn report(&self, mode: Mode, span: &Span, query: &ReplayQuery, mut found: Findings) -> CValue {
        let aggregate = found.aggregate();
        let nothing = !found.any_change() && found.skipped.is_empty() && !found.cancelled;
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
            ("checked", number(found.checked.len() as u64)),
            ("skipped", number(found.skipped.len() as u64)),
            ("other_branches", number(found.elsewhere.len() as u64)),
        ]);
        let mut recorded_by = vec![("kinds", CValue::Arr(found.kinds.iter().map(|k| text(k)).collect()))];
        if found.kinds.contains("human") {
            recorded_by.push(("note", text(fid_journal::replay::NOT_CHECKED)));
        }
        let recorded_by = object(recorded_by);
        let mut kernel = vec![
            ("recorded", all(&found.kernels)),
            ("used", text(&used.kernel.to_string())),
            ("attested", CValue::Bool(found.any && found.attested)),
        ];
        // Whoever shows such a kernel says what it is (CORE.JRN.ENTRY REQ-027).
        let own = used.kernel_state.is_some().then(|| used.kernel.to_string());
        found.unreleased.extend(own);
        if !found.unreleased.is_empty() {
            kernel.push(("development", all(&found.unreleased)));
            kernel.push(("note", text(fid_journal::replay::UNRELEASED_KERNEL)));
        }
        let how_many = |outcome| found.items.values().filter(|(o, _)| *o == outcome).count() as u64;
        let summary = fid_journal::replay::summary(&fid_journal::replay::Outcomes {
            whole: aggregate == ReplayOutcome::Identical,
            identical: how_many(ReplayOutcome::Identical),
            divergent: how_many(ReplayOutcome::Divergent),
            not_replayable: how_many(ReplayOutcome::NotReplayable),
            made_a_project: found.checked.len() as u64,
            skipped: found.left_out,
            other_branches: if found.one_branch { 0 } else { found.elsewhere.len() as u64 },
            part: query.from_seq.is_some() || query.to_seq.is_some(),
            checked: found.proof.holds(),
            damaged: found.proof.damaged(),
            cancelled: found.cancelled,
            other_head: trusted == "other",
        });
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
            ("kernel", object(kernel)),
            ("program", program(all(&found.versions), &self.composition.free.version)),
            ("profile", profile(all(&found.profiles), self.composition.profile)),
            // A replay shows that the results follow from what was recorded, not that the recording is
            // true. Nothing here checks a signature (D-076).
            ("signature", text("not_checked")),
            ("trusted_head", text(trusted)),
            ("journal", found.proof.to_value()),
            ("does_not_show", found.proof.limits(query, (trusted == "same").then_some(seq), found.from_events.len())),
            ("recorded_by", recorded_by),
            ("aggregate", text(aggregate.as_str())),
            ("summary", text(&summary)),
            ("cancelled", CValue::Bool(found.cancelled)),
            ("counts", counts),
            ("entries", CValue::Arr(found.items.into_values().map(|(_, item)| item).collect())),
            ("skipped", CValue::Arr(found.skipped)),
            ("no_change", CValue::Arr(found.no_change)),
            ("checked", CValue::Arr(found.checked.into_values().collect())),
            ("projects", found.proof.projects()),
            ("other_branches", CValue::Arr(found.elsewhere)),
        ];
        if aggregate != ReplayOutcome::Identical && nothing {
            report.push(("reason", text("no entry of the span is a change that could be carried out again")));
        }
        if let Some(seq) = first {
            report.push(("first_divergence", number(seq)));
        }
        if let Mode::Verify { no_network } = mode {
            report.push(("os_network_denial", CValue::Bool(no_network)));
        }
        object(report)
    }
}

/// Which versions of the program recorded the entries, and which one this is.
pub(super) fn program(recorded: CValue, used: &str) -> CValue {
    let mut o = vec![];
    if matches!(&recorded, CValue::Arr(all) if all.iter().any(|v| *v != text(used))) {
        o.push(("note", text(fid_journal::replay::OTHER_PROGRAM)));
    }
    o.extend([("recorded", recorded), ("used", text(used))]);
    object(o)
}

/// What session headers say of the profile, and what this program runs under if it knows. No command reads
/// the profile, so another one changes no outcome.
pub(super) fn profile(recorded: CValue, used: Option<Digest>) -> CValue {
    let mut o = vec![("recorded", recorded)];
    if let Some(used) = used {
        let used = text(&used.to_string());
        if matches!(&o[..], [(_, CValue::Arr(all))] if all.iter().any(|d| *d != used)) {
            o.push(("note", text(fid_journal::replay::OTHER_PROFILE)));
        }
        o.push(("used", used));
    }
    object(o)
}

impl ReplayHost for Replayer {
    fn replay(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError> {
        self.replay_in(Mode::Exact, query, cancel)
    }

    fn verify(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError> {
        Replayer::verify(self, query, cancel)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::{HostPort, InProcessHost, ProjectRef, SystemUpgradeClock};
    use fid_bus::port::SessionHost;
    use fid_bus_api::{ApiReply, BusCall, BusPort, CancelFlag, PortKind};
    use fid_store::OpenMode;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Is set once it has been read a number of times.
    struct After(AtomicU64, u64);

    impl CancelFlag for After {
        fn is_cancelled(&self) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst) >= self.1
        }
    }

    fn port(base: &Path) -> HostPort {
        let root = vec![("id", text("home")), ("kind", text("export")), ("path", text(base.to_str().unwrap()))];
        let roots = fid_bus::policy::fs::Roots::from_value(&CValue::Arr(vec![object(root)])).unwrap();
        let user = crate::process_os_user().unwrap();
        let sessions = SessionHost::new(user, None, Box::new(SystemUpgradeClock)).unwrap();
        let mut host =
            InProcessHost::with_host(Arc::new(sessions), PortKind::Cli, roots, Composition::workspace().unwrap())
                .unwrap();
        host.open_project(ProjectRef::Handle("root:home/p".to_string()), OpenMode::Write).unwrap();
        host.into_port()
    }

    /// D-093, 7: whenever a replay is cancelled, also inside a command that it runs, the command that
    /// was stopped is no finding, and what came before it is unchanged.
    #[test]
    fn a_cancelled_replay_accuses_no_entry() {
        let base = std::env::temp_dir().join(format!("fid-cancelled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = std::fs::canonicalize(base).unwrap();
        drop(Store::create(&base.join("p")).unwrap());
        let mut port = port(&base);
        let mut run = |command: &str, params: Vec<(&str, CValue)>| {
            let command = fid_types::CommandId::parse(command).unwrap();
            let reply = port.call(&BusCall { command, params: object(params), dry_run: false });
            assert!(matches!(reply, ApiReply::Committed { .. }), "{reply:?}");
        };
        let nums = |p: [f64; 3]| CValue::Arr(p.map(CValue::Num).to_vec());
        let points = CValue::Arr(vec![nums([0.0; 3]), nums([0.1, 0.0, 0.0]), nums([0.0, 0.1, 0.0])]);
        run("geo.create_point_set@1", vec![("name", text("a")), ("points", points.clone())]);
        run("geo.create_point_set@1", vec![("name", text("b")), ("points", points)]);
        run("journal.undo@1", vec![]);
        run("journal.redo@1", vec![]);
        run("journal.undo@1", vec![]);
        drop(port);

        let store = Arc::new(Store::open(&base.join("p"), OpenMode::Read).unwrap());
        let replayer = Replayer::of(Composition::workspace().unwrap(), store);
        let query = ReplayQuery { branch: None, from_seq: None, to_seq: None, trusted_head: None, kernel: None };
        let mut found = BTreeSet::new();
        for limit in 0.. {
            let cancel = CancelToken::of(Arc::new(After(AtomicU64::new(0), limit)));
            let report = replayer.replay_in(Mode::Exact, &query, &cancel).unwrap();
            let CValue::Obj(fields) = &report else { panic!() };
            let CValue::Arr(entries) = &fields["entries"] else { panic!() };
            for entry in entries {
                let CValue::Obj(entry) = entry else { panic!() };
                assert_eq!(entry["outcome"], text("IDENTICAL"), "at {limit}: {report:?}");
            }
            assert_eq!(fields["skipped"], CValue::Arr(Vec::new()), "at {limit}: {report:?}");
            found.insert(entries.len());
            if fields["cancelled"] == CValue::Bool(false) {
                assert_eq!(fields["aggregate"], text("IDENTICAL"), "at {limit}: {report:?}");
                break;
            }
            assert_eq!(fields["aggregate"], text("NOT_REPLAYABLE"), "at {limit}: {report:?}");
        }
        // It stopped at each of the entries.
        assert_eq!(found, (0..=5).collect());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// At one look the scratch project loses the folder that new blobs go through, as if the disk were full.
    struct Full(AtomicU64, u64, PathBuf);

    impl CancelFlag for Full {
        fn is_cancelled(&self) -> bool {
            if self.0.fetch_add(1, Ordering::SeqCst) == self.1 {
                for scratch in std::fs::read_dir(&self.2).unwrap() {
                    let tmp = scratch.unwrap().path().join("project/blobs/tmp");
                    std::fs::remove_dir_all(&tmp).unwrap();
                    std::fs::write(&tmp, "").unwrap();
                }
            }
            false
        }
    }

    /// AC-12: a copy that cannot be written is no difference, whatever a command makes of the error.
    #[test]
    fn a_full_disk_accuses_no_entry() {
        let base = std::env::temp_dir().join(format!("fid-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("scratch")).unwrap();
        let base = std::fs::canonicalize(base).unwrap();
        drop(Store::create(&base.join("p")).unwrap());
        let mut port = port(&base);
        let mut run = |command: &str, params: Vec<(&str, CValue)>| {
            let command = fid_types::CommandId::parse(command).unwrap();
            let reply = port.call(&BusCall { command, params: object(params), dry_run: false });
            let ApiReply::Committed { result: Some(CValue::Obj(result)), .. } = reply else { panic!("{reply:?}") };
            result
        };
        let nums = |p: [f64; 3]| CValue::Arr(p.map(CValue::Num).to_vec());
        let points = CValue::Arr(vec![nums([0.0; 3]), nums([0.1, 0.0, 0.0]), nums([0.0, 0.1, 0.0])]);
        let made = run("geo.create_point_set@1", vec![("name", text("a")), ("points", points)]);
        run("geo.convert_chunks@1", vec![("to", text("chunked")), ("element", made["element"].clone())]);
        drop(port);

        let store = Arc::new(Store::open(&base.join("p"), OpenMode::Read).unwrap());
        let mut replayer = Replayer::of(Composition::workspace().unwrap(), store);
        replayer.scratch = Some(base.join("scratch"));
        let query = ReplayQuery { branch: None, from_seq: None, to_seq: None, trusted_head: None, kernel: None };
        let mut said = 0;
        for look in 0.. {
            let flag = Arc::new(Full(AtomicU64::new(0), look, base.join("scratch")));
            let cancel = CancelToken::of(Arc::clone(&flag) as Arc<dyn CancelFlag>);
            let report = replayer.replay_in(Mode::Exact, &query, &cancel).unwrap();
            let CValue::Obj(fields) = &report else { panic!() };
            let all = format!("{report:?}");
            assert_ne!(fields["aggregate"], text("DIVERGENT"), "at {look}: {all}");
            if fields["aggregate"] == text("NOT_REPLAYABLE") {
                assert!(all.contains("resource: the copy of the project could not be written"), "at {look}: {all}");
                said += 1;
            }
            if flag.0.load(Ordering::SeqCst) <= look {
                assert_eq!(fields["aggregate"], text("IDENTICAL"), "at {look}: {all}");
                break;
            }
        }
        assert!(said > 1, "{said}");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Panics at one look and is not set at any other.
    struct Panics(AtomicU64, u64);

    impl CancelFlag for Panics {
        fn is_cancelled(&self) -> bool {
            assert!(self.0.fetch_add(1, Ordering::SeqCst) != self.1, "the panic of this test");
            false
        }
    }

    /// A flag that panicked once stays set, so the replay is cancelled and neither misses what is damaged
    /// nor accuses an entry. The bound on reading the table of branches is for journals that need it.
    #[test]
    fn a_flag_that_panics_and_a_bound_say_nothing_false() {
        let base = std::env::temp_dir().join(format!("fid-panics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = std::fs::canonicalize(base).unwrap();
        drop(Store::create(&base.join("p")).unwrap());
        let mut port = port(&base);
        let mut run = |command: &str, params: Vec<(&str, CValue)>| {
            let command = fid_types::CommandId::parse(command).unwrap();
            let reply = port.call(&BusCall { command, params: object(params), dry_run: false });
            let ApiReply::Committed { result: Some(result), entry } = reply else { panic!("{reply:?}") };
            (result, text(entry.as_str()))
        };
        let nums = |p: [f64; 3]| CValue::Arr(p.map(CValue::Num).to_vec());
        let points = CValue::Arr(vec![nums([0.0; 3]), nums([0.1, 0.0, 0.0]), nums([0.0, 0.1, 0.0])]);
        let (made, _) = run("geo.create_point_set@1", vec![("name", text("a")), ("points", points)]);
        let CValue::Obj(made) = made else { panic!() };
        let element = ("element", made["element"].clone());
        let (_, head) = run("geo.convert_chunks@1", vec![("to", text("chunked")), element]);
        run("journal.create_branch@1", vec![("name", text("side")), ("from", head.clone())]);
        run("journal.create_branch@1", vec![("name", text("other")), ("from", head)]);
        drop(port);

        let store = Arc::new(Store::open(&base.join("p"), OpenMode::Read).unwrap());
        let mut replayer = Replayer::of(Composition::workspace().unwrap(), Arc::clone(&store));
        let query = ReplayQuery { branch: None, from_seq: None, to_seq: None, trusted_head: None, kernel: None };
        let aggregate = |replayer: &Replayer, query: &ReplayQuery| {
            let report = replayer.replay_in(Mode::Exact, query, &CancelToken::never()).unwrap();
            let CValue::Obj(fields) = &report else { panic!() };
            (fields["aggregate"].clone(), format!("{report:?}"))
        };
        assert_eq!(aggregate(&replayer, &query).0, text("IDENTICAL"));
        // The first time is free, also far from the start; each further time counts.
        replayer.max_reread = 0;
        let first = ReplayQuery { from_seq: Some(4), to_seq: Some(4), ..query.clone() };
        assert_eq!(aggregate(&replayer, &first).0, text("IDENTICAL"));
        let (outcome, report) = aggregate(&replayer, &query);
        assert_eq!(outcome, text("NOT_REPLAYABLE"), "{report}");
        assert!(report.contains("resource: ") && report.contains("not damage in the project"), "{report}");
        replayer.max_reread = MAX_REREAD;

        let sql = "SELECT digest FROM entry_blobs WHERE role = 'ref' LIMIT 1";
        let blob: String = store.read(|c| c.query_row(sql, [], |r| r.get(0))).unwrap();
        std::fs::remove_file(store.blobs().path_of(&fid_types::Digest::parse(&blob).unwrap())).unwrap();
        for look in 0.. {
            let cancel = CancelToken::of(Arc::new(Panics(AtomicU64::new(0), look)));
            let report = replayer.replay_in(Mode::Exact, &query, &cancel).unwrap();
            let CValue::Obj(fields) = &report else { panic!() };
            assert_eq!(fields["aggregate"], text("NOT_REPLAYABLE"), "at {look}: {report:?}");
            assert!(!format!("{report:?}").contains("DIVERGENT"), "at {look}: {report:?}");
            if fields["cancelled"] == CValue::Bool(false) {
                assert!(look > 5, "{look}");
                break;
            }
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
