//! What an open project has read of its own Record Journal.
//!
//! Every program run asks the journal the same questions: which command wrote an entry, which runs
//! there are, which branches, what leads to a head. Reading it from the first entry each time makes
//! the two hundredth part of a batch wait for the hundred and ninety-nine before it. Here every
//! entry is read, verified and folded **once**, and a question reads on from there
//! ([`Journal::visit_verified_range`]): the last entry read must still be there and the next one must
//! link to it. If not, everything is read again from the first entry, and that read says what is wrong.
//! Damage to an entry before the last one read is not seen until the project is opened again or
//! `journal.verify_chain@1` looks for it.
//!
//! What the folds find is what the full reads find, which a test compares. A branch table or an undo
//! tree that does not fold is not kept: the full read then says what is wrong, as it did before.

use crate::compose::RECORD_STREAM;
use crate::programs::meta_of;
use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::handler::{Event, EventType};
use fid_bus::pipeline::journal_error;
use fid_bus::policy::projection::{
    params_commitment, EntryOrigin as Filed, RequestBook, REQUEST_APPROVED, REQUEST_FILED, REQUEST_REJECTED,
    REQUEST_WITHDRAWN,
};
use fid_bus::principal::{PrincipalId, PrincipalRef};
use fid_canon::{CValue, Digest as EntryDigest};
use fid_journal::branch::{
    BranchEvent, BranchName, Branches, EntryOrigin, BRANCH_CREATED, BRANCH_PROTECTED, COEDITING_SET,
};
use fid_journal::undo::{undo_store, UndoEntry, UndoTree, MAX_TREE_ENTRIES};
use fid_journal::{CommandHeader, Field, HeaderBody, Journal, JournalError, VerifiedEntry, GENESIS_PREV};
use fid_program::interp::links::identities;
use fid_program::Uuid7;
use fid_program_rec::state::EntryMeta;
use fid_run::bus::{fold_run, PROGRAM_RUN, RUN_EVENTS};
use fid_run::{RunRecord, FINALISE_RUN_COMMAND};
use fid_store::Store;
use fid_types::{CommandId, Digest};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

/// The event types of the branch table.
const BRANCH_EVENTS: [&str; 3] = [BRANCH_CREATED, BRANCH_PROTECTED, COEDITING_SET];

fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

/// The folds over the entries read so far.
struct Read {
    /// The last entry read.
    at: Option<(u64, EntryDigest)>,
    metas: Arc<BTreeMap<Digest, EntryMeta>>,
    runs: Arc<BTreeMap<Uuid7, RunRecord>>,
    /// What was asked of a person; the error of the first entry that does not follow from the others.
    requests: Result<Arc<RequestBook>, BusError>,
    branches: Option<Branches>,
    tree: Option<UndoTree>,
    /// The identities in each command that is not a run's own.
    named: BTreeMap<Digest, BTreeSet<String>>,
    /// The content of every file that a command outside of a run has imported.
    imported: Arc<BTreeSet<Digest>>,
    /// Those on the way to one head: a run asks for the same again, a few entries later.
    known: Option<(Digest, Arc<BTreeSet<String>>)>,
}

/// See the module docs. One for each open project, shared by its buses.
pub struct Seen {
    store: Arc<Store>,
    /// The commands (`name@major`) that an undo may cross.
    undoable: BTreeSet<String>,
    read: Mutex<Read>,
    /// Whether the project is open for writing here.
    writable: bool,
}

impl Seen {
    pub(crate) fn new(store: Arc<Store>, undoable: BTreeSet<String>, writable: bool) -> Seen {
        Seen { store, undoable, read: Mutex::new(Read::nothing()), writable }
    }

    pub(crate) fn is_writable(&self) -> bool {
        self.writable
    }

    /// Reads what is new and answers from all of it.
    fn with<T>(&self, answer: impl FnOnce(&mut Read) -> T) -> Result<T, BusError> {
        self.with_limit(None, answer)
    }

    /// [`Seen::with`], reading at most `limit` new entries.
    fn with_limit<T>(&self, limit: Option<i64>, answer: impl FnOnce(&mut Read) -> T) -> Result<T, BusError> {
        let mut read = self.read.lock().map_err(|_| invariant("the lock of the journal's folds is poisoned"))?;
        let read_on = |read: &mut Read| {
            let after = read.at;
            let last = after.map_or(0, |a| i64::try_from(a.0).unwrap_or(i64::MAX));
            let through = limit.map_or(i64::MAX, |n| last.saturating_add(n));
            Journal::visit_verified_range(&self.store, RECORD_STREAM, after, through, |e| {
                read.add(&e, &self.undoable)?;
                read.at = Some((e.header.seq, e.header.hash));
                Ok::<(), BusError>(())
            })
        };
        let mut folded = read_on(&mut read);
        if matches!(folded, Err(JournalError::ChainInvalid(_))) && read.at.is_some() {
            *read = Read::nothing();
            folded = read_on(&mut read);
        }
        folded.map_err(|e| journal_error(&e))??;
        Ok(answer(&mut read))
    }

    pub(crate) fn metas(&self) -> Result<Arc<BTreeMap<Digest, EntryMeta>>, BusError> {
        self.with(|r| Arc::clone(&r.metas))
    }

    pub(crate) fn runs(&self) -> Result<Arc<BTreeMap<Uuid7, RunRecord>>, BusError> {
        self.with(|r| Arc::clone(&r.runs))
    }

    /// The content of every file that was imported outside of a run.
    pub(crate) fn imported(&self) -> Result<Arc<BTreeSet<Digest>>, BusError> {
        self.with(|r| Arc::clone(&r.imported))
    }

    /// The requests of the project, on whichever branch they were filed.
    pub(crate) fn requests(&self) -> Result<Arc<RequestBook>, BusError> {
        self.with(|r| r.requests.clone())?
    }

    /// The branch table; `None` when only a full read can say what is wrong with it.
    pub(crate) fn branches(&self) -> Option<Branches> {
        self.with(|r| r.branches.clone()).ok().flatten()
    }

    /// The undo tree; `None` when only a full read can say what is wrong with it.
    pub(crate) fn tree(&self) -> Option<UndoTree> {
        self.with(|r| r.tree.clone()).ok().flatten()
    }

    /// The commands that lead to `entry`; `None` when only a full read can say what is wrong.
    pub(crate) fn path_to(&self, entry: Digest) -> Option<Vec<Digest>> {
        self.with(|r| r.tree.as_ref()?.entry_path(entry).ok()).ok().flatten()
    }

    /// Whether nothing but new branches lies between `from` and `head`, so that both have one state.
    pub(crate) fn only_branched(&self, from: Digest, head: Digest) -> bool {
        let answer = self.with(|r| {
            let path = r.tree.as_ref()?.entry_path(head).ok()?;
            let at = path.iter().rposition(|e| *e == from)?;
            let made_branch = |e: &Digest| r.metas.get(e).is_some_and(|m| m.command == "journal.create_branch@1");
            Some(path.get(at.saturating_add(1)..)?.iter().all(made_branch))
        });
        from == head || matches!(answer, Ok(Some(true)))
    }

    /// Every identity in the commands that lead to `head`; `None` when one of them is a run's own,
    /// which are not kept.
    pub(crate) fn identities(&self, head: Digest) -> Result<Option<Arc<BTreeSet<String>>>, BusError> {
        self.with(|r| r.identities(head))
    }
}

impl Read {
    fn nothing() -> Read {
        Read {
            at: None,
            metas: Arc::default(),
            runs: Arc::default(),
            requests: Ok(Arc::default()),
            branches: Some(Branches::genesis(Digest::from_bytes(GENESIS_PREV.0))),
            tree: Some(UndoTree::new()),
            named: BTreeMap::new(),
            imported: Arc::default(),
            known: None,
        }
    }

    /// See [`Seen::identities`].
    fn identities(&mut self, head: Digest) -> Option<Arc<BTreeSet<String>>> {
        let path = self.tree.as_ref()?.entry_path(head).ok()?;
        // A head that moved on since keeps what it had.
        let known = self.known.take().and_then(|(at, set)| {
            let place = path.iter().rposition(|e| *e == at)?;
            Some((place.saturating_add(1), set))
        });
        let (from, mut set) = known.unwrap_or_default();
        for entry in path.get(from..).unwrap_or_default() {
            let own = self.named.get(entry)?;
            if !own.is_subset(&set) {
                Arc::make_mut(&mut set).extend(own.iter().cloned());
            }
        }
        self.known = Some((head, Arc::clone(&set)));
        Some(set)
    }

    fn add(&mut self, e: &VerifiedEntry, undoable: &BTreeSet<String>) -> Result<(), BusError> {
        let hash = Digest::from_bytes(e.header.hash.0);
        // The runs first: nothing else may stand when an entry is refused, for it is read again.
        if let HeaderBody::Command(c) = &e.header.body {
            let meta = meta_of(&e.header, c);
            if [PROGRAM_RUN, FINALISE_RUN_COMMAND].contains(&meta.command.as_str()) {
                self.add_run(e, &meta)?;
            }
            if !e.header.branch.starts_with("run/") {
                let mut own = BTreeSet::new();
                for field in [Field::Args, Field::Events] {
                    e.payload.values.get(&field).into_iter().for_each(|v| identities(v, &mut own));
                }
                self.named.insert(hash, own);
                if c.id.starts_with("import.") {
                    Arc::make_mut(&mut self.imported).extend(e.payload.values.get(&Field::Events).and_then(source));
                }
            }
            Arc::make_mut(&mut self.metas).insert(hash, meta);
            if let Ok(book) = &mut self.requests {
                if let Err(e) = add_requests(book, c, e) {
                    self.requests = Err(e);
                }
            }
        }
        let tree = self.tree.take().filter(|_| e.header.seq <= MAX_TREE_ENTRIES);
        self.tree = tree.and_then(|mut tree| {
            let entry = UndoEntry::from_header(&e.header, |id, major| undoable.contains(&format!("{id}@{major}")));
            tree.apply(&entry).ok().map(|()| tree)
        });
        let branches = self.branches.take();
        self.branches = branches.and_then(|table| with_entry(table, e));
        Ok(())
    }

    fn add_run(&mut self, e: &VerifiedEntry, meta: &EntryMeta) -> Result<(), BusError> {
        let Some(CValue::Arr(events)) = e.payload.values.get(&Field::Events) else {
            return Err(invariant("a run entry has no readable events"));
        };
        let runs = Arc::make_mut(&mut self.runs);
        for event in events {
            let CValue::Obj(o) = event else { return Err(invariant("a run event is no object")) };
            if matches!(o.get("type"), Some(CValue::Str(t)) if RUN_EVENTS.contains(&t.as_str())) {
                fold_run(runs, meta, o.get("body").unwrap_or(&CValue::Null))?;
            }
        }
        Ok(())
    }
}

/// The digest of the file that an import has read, from its events.
fn source(events: &CValue) -> Option<Digest> {
    let CValue::Arr(events) = events else { return None };
    const PATH: [&str; 4] = ["body", "record", "provenance", "sha256"];
    let digest = |event: &CValue| {
        let mut at = event;
        for key in PATH {
            let CValue::Obj(o) = at else { return None };
            at = o.get(key)?;
        }
        if let CValue::Str(d) = at {
            Digest::parse(d).ok()
        } else {
            None
        }
    };
    events.iter().find_map(digest)
}

/// Notes what `e` says of requests. Any command can carry an approval, so the events are looked at.
fn add_requests(book: &mut Arc<RequestBook>, c: &CommandHeader, e: &VerifiedEntry) -> Result<(), BusError> {
    let values = &e.payload.values;
    let Some(CValue::Arr(events)) = values.get(&Field::Events) else { return Ok(()) };
    let found = request_events(events)?;
    if found.is_empty() {
        return Ok(());
    }
    let bad = |what: &str| invariant(&format!("a request entry: {what}"));
    let Some(CValue::Str(id)) = values.get(&Field::Identity) else { return Err(bad("its principal")) };
    let id = PrincipalId::new(id).map_err(|_| bad("its principal"))?;
    let principal = PrincipalRef { kind: e.header.principal.kind, id };
    let command = CommandId::parse(&format!("{}@{}", c.id, c.major)).map_err(|_| bad("its command"))?;
    let args = values.get(&Field::Args).ok_or_else(|| bad("its parameters cannot be read"))?;
    let origin = Filed::new(principal, command, params_commitment(args)?);
    Arc::make_mut(book).apply_entry(&origin, &found)
}

/// The events about requests among those of an entry.
fn request_events(events: &[CValue]) -> Result<Vec<Event>, BusError> {
    let mut found = Vec::new();
    for event in events {
        let CValue::Obj(o) = event else { continue };
        let Some(CValue::Str(kind)) = o.get("type") else { continue };
        if [REQUEST_FILED, REQUEST_APPROVED, REQUEST_WITHDRAWN, REQUEST_REJECTED].contains(&kind.as_str()) {
            found.push(Event::new(EventType::new(kind)?, o.get("body").cloned().unwrap_or(CValue::Null)));
        }
    }
    Ok(found)
}

/// `table` after `e`, by the rules of [`fid_journal::replay_branches_store`]; `None` when it breaks one.
fn with_entry(mut table: Branches, e: &VerifiedEntry) -> Option<Branches> {
    if let (HeaderBody::Command(_), Some(CValue::Arr(events))) = (&e.header.body, e.payload.values.get(&Field::Events))
    {
        for (i, event) in events.iter().enumerate() {
            let CValue::Obj(o) = event else { continue };
            let Some(CValue::Str(kind)) =
                o.get("type").filter(|t| matches!(t, CValue::Str(t) if BRANCH_EVENTS.contains(&t.as_str())))
            else {
                continue;
            };
            let body = o.get("body").filter(|_| o.len() == 2)?;
            let origin = EntryOrigin::of_event(&e.header, i).ok()?;
            table.apply(&origin, &BranchEvent::from_parts(kind, body).ok()?).ok()?;
        }
    }
    if let Ok(name) = BranchName::parse(&e.header.branch) {
        if table.get(name.as_str()).is_some() {
            table.set_head(&name, Digest::from_bytes(e.header.hash.0)).ok()?;
        }
    }
    Some(table)
}

/// Reads the journal of a project entry by entry, asking after each, and compares every answer with
/// that of a fold from the first entry on and of the journal's own full reads. `Err` says what
/// differs. For tests over projects that commands have written.
#[doc(hidden)]
pub fn compare_with_full_reads(store: Store) -> Result<usize, String> {
    let store = Arc::new(store);
    let text = |e: BusError| e.to_string();
    let undoable = BTreeSet::from(["project.create_group@1".to_owned()]);
    let steps = Seen::new(Arc::clone(&store), undoable.clone(), false);
    let mut count = 0usize;
    loop {
        let more = steps.with_limit(Some(1), |r| (r.at.map(|a| a.0), r.tree.clone())).map_err(text)?;
        let (Some(at), Some(tree)) = more else { return Err("no undo tree".into()) };
        if at <= count as u64 {
            break;
        }
        count = at as usize;
        let head = tree.head(crate::compose::WORKING_BRANCH);
        // The answer that builds on the one before.
        if let Some(head) = head {
            steps.with_limit(Some(0), |r| r.identities(head)).map_err(text)?;
        }
    }
    let whole = Seen::new(Arc::clone(&store), undoable.clone(), false);
    let table = fid_journal::replay_branches_store(&store, RECORD_STREAM).map_err(|e| e.to_string())?;
    let tree = undo_store(&store, RECORD_STREAM, |id, major| undoable.contains(&format!("{id}@{major}")));
    let tree = tree.map_err(|e| format!("{e:?}"))?;
    let head = tree.head(crate::compose::WORKING_BRANCH).ok_or("the working branch has no head")?;
    // The same by the plainest way, with nothing kept from entry to entry but what is asked for.
    let (mut metas, mut runs, mut named) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    Journal::visit_verified_store(&store, RECORD_STREAM, |e| {
        let HeaderBody::Command(c) = &e.header.body else { return Ok(()) };
        let (hash, meta) = (Digest::from_bytes(e.header.hash.0), meta_of(&e.header, c));
        if let Some(CValue::Arr(events)) = e.payload.values.get(&Field::Events) {
            for event in events.iter().filter_map(|e| if let CValue::Obj(o) = e { Some(o) } else { None }) {
                if RUN_EVENTS.iter().any(|t| event.get("type") == Some(&CValue::Str((*t).to_owned()))) {
                    fold_run(&mut runs, &meta, event.get("body").unwrap_or(&CValue::Null))?;
                }
            }
        }
        let mut own = BTreeSet::new();
        for field in [Field::Args, Field::Events] {
            e.payload.values.get(&field).into_iter().for_each(|v| identities(v, &mut own));
        }
        named.insert(hash, own);
        metas.insert(hash, meta);
        Ok::<(), BusError>(())
    })
    .map_err(|e| e.to_string())?
    .map_err(text)?;
    let path = tree.entry_path(head).map_err(|e| format!("{e:?}"))?;
    let on_path: BTreeSet<String> = path.iter().filter_map(|e| named.get(e)).flatten().cloned().collect();
    for (seen, how) in [(&steps, "step by step"), (&whole, "at once")] {
        let same = [
            (seen.branches().as_ref() == Some(&table), "branches"),
            (seen.tree().as_ref() == Some(&tree), "undo tree"),
            (*seen.metas().map_err(text)? == metas, "commands"),
            (*seen.runs().map_err(text)? == runs, "runs"),
            (seen.identities(head).map_err(text)?.as_deref() == Some(&on_path), "identities"),
        ];
        if let Some((_, what)) = same.iter().find(|(same, _)| !same) {
            return Err(format!("{what} read {how} differ"));
        }
    }
    Ok(count)
}
