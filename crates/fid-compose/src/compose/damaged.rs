//! A damaged project that is open for reading (D-134; `CORE.JRN.CHAIN.VERIFY` REQ-015).
//!
//! - *Only its history* ([`Composition::unreadable_project`]): what is damaged can be looked up, and every other
//!   command that needs the project is refused with it.
//! - *What is left of it* ([`Left`]), if the person asked for that: the state is what the sound entries give.
//!   Left out is an entry whose content is damaged or gone, one that names something which such an entry wrote,
//!   and one that does not apply without them. What was recorded from a file that is damaged now stands.

use super::{
    invariant, payloads_of, router_for, ActivityLog, ComposedProject, Composition, Held, LocalBus, NoProjectJournal,
    NoProjectParts, ProjectGuard, ProjectHold, RECORD_STREAM, WORKING_BRANCH,
};
use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason};
use fid_bus::handler::{
    Event, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::pipeline::{AppendFailure, AppendOutcome, RecordJournal};
use fid_canon::{CValue, Digest};
use fid_journal::append::{AppendRequest, EntryHash};
use fid_journal::undo::UndoTree;
use fid_journal::verify::{
    list_store, read_damaged_store, verify_whole_store, ListPage, ListQuery, ReadError, Reading, Standing,
    VerifyOptions, VerifyReport, Walked,
};
use fid_journal::{parse_digest, EntryHeader, GENESIS_PREV};
use fid_journal_cmd::{register_history, HistorySource};
use fid_project::lifecycle::{IdentityReader, JournalEntry, PROJECT_IDENTIFIED};
use fid_project::Uuid;
use fid_store::Store;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

/// The history of a project of which nothing else can be read.
struct OnlyHistory(Arc<Store>);

impl HistorySource for OnlyHistory {
    fn verify(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        verify_whole_store(&self.0, RECORD_STREAM, opts)
    }

    fn list(&self, query: &ListQuery) -> Result<ListPage, ReadError> {
        list_store(&self.0, RECORD_STREAM, query)
    }
}

/// Why the state of a project cannot be read. The journal is looked at when somebody is told.
struct Reason {
    store: Arc<Store>,
    error: BusError,
    /// Whether somebody could read what is left.
    rest: bool,
    told: OnceLock<BusError>,
}

/// The stub of every command that needs the state of the project.
struct Refused(Arc<Reason>);

impl Handler for Refused {
    fn run(
        &self,
        _: &dyn fid_bus::handler::StateView,
        _: &fid_bus::handler::ValidParams,
        _: &HandlerCtx,
    ) -> Result<Vec<Event>, HandlerError> {
        let Reason { store, error, rest, told } = &*self.0;
        Err(HandlerError::Refused(told.get_or_init(|| tell(store, error.clone(), *rest)).clone()))
    }
}

/// `e`, which came up when the project in `store` was read, with the damage of the journal if it has any: the
/// first entry, how many there are, and what a person can do. Anything else than damage stays as it is.
pub(crate) fn tell(store: &Store, e: BusError, rest: bool) -> BusError {
    if !matches!(e, BusError::Internal(..)) {
        return e;
    }
    let Ok(report) = verify_whole_store(store, RECORD_STREAM, &VerifyOptions::default()) else { return e };
    let Some(damage) = &report.damage else { return e };
    let what = match &report.failure {
        Some(first) => {
            let at = first.seq.map_or_else(|| "a row".to_string(), |seq| format!("entry {seq}"));
            format!("{at} ({}/{}). Damaged entries or rows: {}", first.kind, first.reason, damage.count)
        }
        None => {
            let first = damage.without_payload.first.first().copied().unwrap_or_default();
            format!("the content of entry {first} is not there. Such entries: {}", damage.without_payload.count)
        }
    };
    let text = format!(
        "the project is damaged and its content cannot be read: {what}; entries that depend on them: {}. \
         `fid journal verify-chain` names them. Nothing was changed. The way back is a sound copy of the project{}",
        damage.dependants.count,
        if rest { "; with --damaged, a reading command of fid shows what is left of this one" } else { "" }
    );
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&text))
}

impl Composition {
    /// The bus of what is left of the project in `store`, which is open for reading and is damaged,
    /// and what is damaged, in words.
    pub(crate) fn rest_of(&self, store: Arc<Store>) -> Result<(ComposedProject, String), BusError> {
        let composed = self.read_project(super::OpenedProject::of_store(store), None, true)?;
        let said = composed.open.left.as_ref().map(|left| left.said.clone()).unwrap_or_default();
        Ok((self.compose_as(composed)?, said))
    }

    /// The bus of a project that is open for reading and whose state could not be read because of `error`.
    /// `rest` says whether what is left of it could be read.
    pub(crate) fn unreadable_project(
        &self,
        store: Arc<Store>,
        error: BusError,
        rest: bool,
    ) -> Result<ComposedProject, BusError> {
        let mut set = self.free_sources()?;
        let history: Arc<dyn HistorySource> = Arc::new(OnlyHistory(Arc::clone(&store)));
        register_history(&mut set, &history)?;
        let reason = Arc::new(Reason { store: Arc::clone(&store), error, rest, told: OnceLock::new() });
        for (id, def) in &self.defs {
            if set.get(id).is_err() {
                set.register(def.clone(), Box::new(Refused(Arc::clone(&reason))))?;
            }
        }
        crate::observe::watch(&mut set, &[]);
        let router = router_for(WORKING_BRANCH, None)?;
        let activity = ActivityLog::nowhere(self.manifests);
        let bus = self.bus(set, Arc::new(NoProjectJournal), None, router, activity)?;
        let bus = Arc::new(LocalBus::new(bus, Arc::new(NoProjectParts), None));
        let uuid = Uuid::parse(store.location().uuid()).map_err(|e| invariant(&format!("layout uuid: {e:?}")))?;
        let guard = ProjectGuard {
            bus: Some(Arc::clone(&bus)),
            open: None,
            hold: Some(ProjectHold::ReadOnly(store)),
            opening: None,
            namespace: uuid,
        };
        Ok(ComposedProject { bus, guard })
    }
}

// ------------------------------------------------------------------ what is left

/// How many entries that do not apply without the damaged ones are looked for. Each takes another reading.
const MAX_UNUSABLE: usize = 16;

/// What the sound entries of a damaged project give.
pub(crate) struct Left {
    /// The entries whose events are not applied.
    out: BTreeSet<[u8; 32]>,
    /// The IDs and digests that they wrote, each with its entry.
    lost: BTreeMap<String, u64>,
    pub(super) tree: UndoTree,
    pub(super) heads: BTreeMap<String, Digest>,
    tail: Option<(u64, Digest)>,
    pub(super) namespace: Uuid,
    pub(super) project: Uuid,
    /// What is damaged, in words.
    pub(super) said: String,
}

impl Left {
    /// Without the entries that are left out.
    pub(super) fn of(&self, payloads: Vec<(String, String)>) -> Vec<(String, String)> {
        let out = |hash: &str| parse_digest(hash).is_some_and(|d| self.out.contains(&d.0));
        payloads.into_iter().filter(|(hash, _)| !out(hash)).collect()
    }

    pub(super) fn head(&self, branch: &str) -> Digest {
        self.heads.get(branch).copied().unwrap_or(GENESIS_PREV)
    }

    /// The first thing that `v` names and that is lost, with the entry that wrote it.
    fn names(&self, v: &CValue) -> Option<(String, u64)> {
        match v {
            CValue::Str(s) => {
                let mut words = s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
                words.find_map(|w| self.lost.get(w).map(|seq| (w.to_string(), *seq)))
            }
            CValue::Arr(items) => items.iter().find_map(|v| self.names(v)),
            CValue::Obj(members) => members.values().find_map(|v| self.names(v)),
            _ => None,
        }
    }
}

/// The heads of what is left. Nothing is written.
pub(super) struct LeftJournal(pub(super) Arc<Left>);

impl RecordJournal for LeftJournal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        Ok(self.0.tail)
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        Ok(self.0.heads.get(branch).copied())
    }

    fn append(&self, _: AppendRequest) -> Result<EntryHash, AppendFailure> {
        let error = BusError::Precondition(PreconditionReason::False, Detail::new(&self.0.said));
        Err(AppendFailure { error, outcome: AppendOutcome::NotAppended })
    }
}

/// One reading of the entries, for [`Composition::left`].
struct Walk {
    tree: UndoTree,
    out: BTreeSet<[u8; 32]>,
    heads: BTreeMap<String, Digest>,
    tail: Option<(u64, Digest)>,
    identity: Option<(Uuid, Uuid)>,
    /// Entries that follow from one without a header.
    adrift: u64,
    /// The first entry that has no place in the undo tree without the others.
    unusable: Option<u64>,
    seqs: BTreeMap<[u8; 32], u64>,
}

/// Whether the entry gives a project its identity, or may have given it one.
fn identifies(entry: &Walked<'_>) -> bool {
    if entry.payload.is_none() {
        let Some(CValue::Obj(command)) = entry.header.get("command") else { return false };
        let of = |id: &str| command.get("id") == Some(&CValue::Str(id.to_string()));
        return of("project.create_project") || of("project.save_project_as");
    }
    let Some(CValue::Arr(events)) = entry.payload.and_then(|p| p.get("events")) else { return false };
    events.iter().any(|e| matches!(e, CValue::Obj(e) if e.get("type") == Some(&CValue::Str(PROJECT_IDENTIFIED.into()))))
}

impl Composition {
    /// What is left of the project in `store`, which could not be read as a whole, with the state of its working
    /// branch.
    pub(super) fn left(
        &self,
        store: &Store,
        undoable: &BTreeSet<String>,
        held: &dyn Fn(Uuid, Vec<(String, String)>) -> Result<Held, BusError>,
    ) -> Result<(Left, Held), BusError> {
        let mut unusable = BTreeSet::new();
        while unusable.len() <= MAX_UNUSABLE {
            let mut identity = Some(IdentityReader::new(fid_project_cmd::lifecycle::StoreRecordBlobs(store.blobs())));
            let mut walk = Walk {
                tree: UndoTree::new(),
                out: BTreeSet::new(),
                heads: BTreeMap::new(),
                tail: None,
                identity: None,
                adrift: 0,
                unusable: None,
                seqs: BTreeMap::new(),
            };
            let mut each = |entry: Walked<'_>, standing: Standing| {
                let header = CValue::Obj(entry.header.clone());
                let made = identifies(&entry);
                let read = identity.as_mut().map(|reader| {
                    let promoted_from = match entry.header.get("promoted_from") {
                        Some(CValue::Str(s)) => parse_digest(s),
                        _ => None,
                    };
                    let payload = entry.payload.map(|p| CValue::Obj(p.clone()));
                    let read = reader.push(&JournalEntry { header: header.clone(), payload, promoted_from });
                    read.map(|()| reader.current().map(|g| (g.record.namespace, g.record.project)))
                });
                match read {
                    Some(Ok(found)) => walk.identity = found,
                    // Something before it is lost, so it cannot be proved; and it is not what it was before.
                    _ if made => (identity, walk.identity) = (None, None),
                    _ => identity = None,
                }
                let Ok(header) = EntryHeader::from_value(&header) else { return };
                if standing == Standing::Adrift {
                    walk.adrift += 1;
                    return;
                }
                if standing == Standing::Lost {
                    walk.out.insert(header.hash.0);
                }
                let known = walk.tree.apply_header(&header, |id, major| undoable.contains(&format!("{id}@{major}")));
                if known.is_err() {
                    walk.unusable.get_or_insert(entry.seq);
                    return;
                }
                walk.seqs.insert(header.hash.0, entry.seq);
                walk.heads.insert(entry.branch.to_string(), header.hash);
                walk.tail = Some((entry.seq, header.hash));
            };
            let mut reading = Reading { unusable: &unusable, each: &mut each, lost: BTreeMap::new(), unknown: 0 };
            let damage = read_damaged_store(store, RECORD_STREAM, &mut reading);
            let damage = damage.map_err(|e| invariant(&e.to_string()))?;
            let (lost, unknown) = (reading.lost, reading.unknown);
            if walk.unusable.is_some_and(|seq| unusable.insert(seq)) {
                continue;
            }
            let Some((namespace, project)) = walk.identity else {
                return Err(invariant("the entry that made the project is damaged, or one before it"));
            };
            let count = u64::try_from(walk.out.len()).unwrap_or(u64::MAX);
            let count = count.saturating_add(walk.adrift).saturating_add(unknown);
            let first = match (damage.first.first(), damage.without_payload.first.first()) {
                (Some(f), _) => match f.seq {
                    Some(seq) => format!("entry {seq} ({}/{})", f.kind, f.reason),
                    None => format!("{}/{}", f.kind, f.reason),
                },
                (None, Some(seq)) => format!("the content of entry {seq} is not there"),
                (None, None) => return Err(invariant("nothing in the journal is damaged, and it cannot be read")),
            };
            let said = format!(
                "The project is damaged, first {first}. What is shown is without {count} entries that are damaged or \
                 depend on a damaged one; `fid journal verify-chain` names them"
            );
            let left = Left {
                out: walk.out,
                lost,
                tree: walk.tree,
                heads: walk.heads,
                tail: walk.tail,
                namespace,
                project,
                said,
            };
            let path = match left.tree.head(WORKING_BRANCH) {
                Some(head) => left.tree.path(&head).map_err(|e| invariant(&e.detail()))?,
                None => Vec::new(),
            };
            let payloads = left.of(payloads_of(store, &path)?);
            let whole = held(namespace, payloads.clone());
            let Err(e) = whole else { return Ok((left, whole?)) };
            // The first entry that does not apply: everything before it does.
            let (mut good, mut bad) = (0, payloads.len());
            while bad - good > 1 {
                let middle = good + (bad - good) / 2;
                match held(namespace, payloads[..middle].to_vec()) {
                    Ok(_) => good = middle,
                    Err(_) => bad = middle,
                }
            }
            let seq = payloads.get(good).and_then(|(hash, _)| walk.seqs.get(&parse_digest(hash)?.0));
            if !seq.is_some_and(|seq| unusable.insert(*seq)) {
                return Err(e);
            }
        }
        Err(invariant("too many entries do not apply without the damaged ones"))
    }
}

/// The commands that make a document of the whole project, or a list or a copy of it that others use without
/// this program. None says yet that something is missing.
const OF_THE_WHOLE: [&str; 7] = [
    "export.qif_json@",
    "export.results_",
    "program.from_journal@",
    "project.save_project_as@",
    "report.",
    "sign.",
    "stats.",
];

/// A command on what is left of a project.
struct OnTheRest {
    handler: Arc<dyn Handler>,
    left: Arc<Left>,
    refused: bool,
}

impl OnTheRest {
    fn call<T>(
        &self,
        params: &ValidParams,
        run: impl FnOnce(&dyn Handler) -> Result<T, HandlerError>,
    ) -> Result<T, HandlerError> {
        let refuse = |text: &str| {
            let e = BusError::Precondition(PreconditionReason::False, Detail::new(text));
            Err(HandlerError::Refused(e))
        };
        if self.refused {
            return refuse(&format!("{}. This command would say nothing of what is missing", self.left.said));
        }
        if let Some((name, seq)) = self.left.names(params.value()) {
            return refuse(&format!("{name} was written by entry {seq}, which is left out. {}", self.left.said));
        }
        run(self.handler.as_ref()).map_err(|e| match e {
            HandlerError::Refused(BusError::Internal(reason, detail)) => {
                let text = format!("{}. {}", detail.as_untrusted_str(), self.left.said);
                HandlerError::Refused(BusError::Internal(reason, Detail::new(&text)))
            }
            e => e,
        })
    }
}

impl Handler for OnTheRest {
    fn unchanged(&self, result: &CValue) -> bool {
        self.handler.unchanged(result)
    }

    fn kept_params(&self, params: &ValidParams) -> Option<CValue> {
        self.handler.kept_params(params)
    }

    fn ahead(&self, params: &ValidParams, ctx: &HandlerCtx) -> Result<(), HandlerError> {
        self.call(params, |h| h.ahead(params, ctx))
    }

    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.call(params, |h| h.run(view, params, ctx))
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.call(params, |h| h.run_with_result(view, params, ctx))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.call(params, |h| h.run_extended(view, params, ctx, caps))
    }
}

/// Makes every command of `set` one on what is left of the project.
pub(super) fn on_the_rest(set: &mut HandlerSet, left: &Arc<Left>) {
    set.wrap(&|id, handler| {
        // The two that say what is damaged work on all of it.
        if id.starts_with("journal.verify_chain@") || id.starts_with("journal.list_entries@") {
            return handler;
        }
        let refused = OF_THE_WHOLE.iter().any(|of| id.starts_with(of));
        Arc::new(OnTheRest { handler, left: Arc::clone(left), refused })
    });
}
