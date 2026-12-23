//! Where the handlers of a composed bus read the clock, random bits and external files, so that
//! each reading is in the entry of its command (REQ-AUTO.SURF.COMPOSE-027, D-076).
//!
//! [`watch`] puts every handler of a set in an [`Observed`], which opens a *call* on the current
//! thread for as long as the handler runs. [`source`], [`utc_now`], [`Files`] and the others read only
//! within a call: from the host while a command runs, adding each reading to the
//! [`CallRecord`] of its context, or from a recorded [`ReplayRecord`] within
//! [`with_recorded`]. Outside a call they fail, for example on a thread that a handler started,
//! because such a reading would be missing from the entry without anyone noticing.
//!
//! A handler must take none of these values anywhere else. An input that cannot be recorded is
//! declared with [`CallRecord::gap`]; [`HOST_INPUTS`] and the others here name those that the
//! handlers of this composition have.

pub use crate::audited::AUDITED;
use fid_bus::error::{BusError, ConflictReason, Detail, InternalReason};
use fid_bus::handler::{
    Event, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::observe::CallRecord;
use fid_canon::{digest_bytes, CValue, Digest};
use fid_io_reg::{PinnedFile, Principal, RootSet, RootWarning};
use fid_journal::{ObservedInput, RecordedSalts, ReplayRecord};
use fid_project::{Bits, IdError, Observation, ObservationSource, SystemSource, V7_RANDOM_BITS};
use fid_project_cmd::SharedSource;
use fid_store::cas::{BlobStore, PutOpts, CHUNK_SIZE};
use fid_store::layout::BLOBS_DIR;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Observation kind of a clock reading (`CORE.RPL.EXEC.SUBST`).
pub const CLOCK: &str = "clock";
/// Observation kind of random bits.
pub const RANDOM_BITS: &str = "random_bits";
/// Observation kind of the bytes of a file.
pub const EXTERNAL_FILE: &str = "external_file";
/// Observation kind of what a reader learns of a file besides its bytes: where it is behind the links
/// of its path, and how many hard links it has.
pub const FILE_FACTS: &str = "file_facts";
/// Observation kind of the number of the session, which some commands put in their events.
pub const SESSION: &str = "session";
/// Observation kind of the hash of the newest journal entry, for a command that reads the journal.
pub const JOURNAL_TAIL: &str = "journal_tail";

/// Observation kind of where a file handle leads, as numbers and never as a path (D-076, 4).
pub const FILE_PLACE: &str = "file_place";
/// Observation kind of the digest that a command takes of a file.
pub const FILE_DIGEST: &str = "file_digest";

/// Gap: inspection inputs that the host supplied when it opened the project.
pub const HOST_INPUTS: &str = "host.inspection";
/// Gap: imported geometry that the host supplied when it opened the project.
pub const HOST_GEOMETRY: &str = "host.geometry";
/// Gap: scan inputs that the host supplied when it opened the project.
pub const HOST_SCAN: &str = "host.scan";
/// Gap: other projects, read for the user's catalog.
pub const OTHER_PROJECTS: &str = "host.projects";
/// Gap: the export folder has the file under a name that is composed in another way, and the export took that name.
pub const EXPORT_SPELLING: &str = "export_folder.spelling";
/// Gap: a file too large to keep as one blob.
pub const FILE_SIZE: &str = "external_file.size";
/// Gap: viewports that the host supplied when it opened the project.
pub const HOST_VIEWPORTS: &str = "host.viewports";
/// Gap: a command whose handler nobody has audited for reads outside this module.
pub const UNAUDITED: &str = "reads.unaudited";
/// Gap of what is committed within [`with_recorded`]: its readings are in the first entry only.
pub const REPLAYED: &str = "replayed";

/// Why a run on recorded observations is not an exact replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    /// The handler asked for `asked` where the record holds `recorded`, or nothing.
    Kind { asked: &'static str, recorded: Option<String> },
    /// The recorded value is not one of its kind.
    Value(&'static str),
    /// The handler read a file with other bytes than recorded.
    File { read: Digest, recorded: Digest },
    /// The record says itself that it lacks an input, which the run would have taken from the host.
    Incomplete(String),
    /// The handler left this many observations unread.
    Unread(usize),
}

struct Recorded {
    next: VecDeque<ObservedInput>,
    salts: RecordedSalts,
    /// The record of the call that runs now, for what it decides.
    made: CallRecord,
    fault: Option<Mismatch>,
    outside: Option<Outside>,
}

/// What a replay has in place of the files and folders outside the project.
#[derive(Clone, Default)]
pub(crate) struct Outside {
    /// The recorded files, by digest.
    pub(crate) files: BTreeMap<[u8; 32], Arc<[u8]>>,
    /// An empty folder for each approved root that the command names.
    pub(crate) roots: BTreeMap<String, PathBuf>,
    /// The caller as the recorded events name it.
    pub(crate) actor: Option<NamedActor>,
    /// The version of the program that recorded the entry, if its session names one.
    pub(crate) version: Option<String>,
    /// What the recorded events of a scan command call the form of its reports.
    pub(crate) reports: Option<String>,
    /// Why the command could not use a result that this program computes in another way ([`cannot_read`]).
    pub(crate) unread: Arc<Mutex<Option<String>>>,
}

/// The caller in the events of an alignment or a form. Up to 2026-12-23 they named a script as an agent with a
/// session, and a replay of such an entry has to give the same. The header has the true kind, and is compared. An entry
/// that names the commands of this very program gets no such leave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NamedActor {
    pub(crate) agent: bool,
    pub(crate) session: Option<u64>,
}

impl NamedActor {
    /// The one that `event`, `{type, body}` as in an entry, names.
    pub(crate) fn of(event: &CValue) -> Option<NamedActor> {
        let member = |v: &CValue, key: &str| match v {
            CValue::Obj(o) => o.get(key).cloned(),
            _ => None,
        };
        let body = member(event, "body")?;
        let named = |actor: &CValue, kind: &str| {
            let session = match member(actor, "session") {
                Some(CValue::Str(n)) => n.parse().ok(),
                _ => None,
            };
            NamedActor { agent: kind == "agent", session }
        };
        if let Some(made) = member(&body, "snapshot").and_then(|s| member(&s, "provenance")) {
            return Some(named(&made, if member(&made, "agent").is_some() { "agent" } else { "" }));
        }
        let data = member(&body, "data")?;
        let actor = member(&data, "actor").unwrap_or(data);
        match member(&actor, "kind") {
            Some(CValue::Str(kind)) => Some(named(&actor, &kind)),
            _ => None,
        }
    }
}

/// The caller that the entry which is replayed now names. `None` outside of a replay.
pub(crate) fn named_actor() -> Option<NamedActor> {
    let Call::Recorded(r) = current()? else { return None };
    let r = r.lock().ok()?;
    r.outside.as_ref()?.actor.clone()
}

/// The version of the program that a text of the running command names: `own`, and in a replay the one that
/// recorded the entry. So another version alone is no difference; the report says that it is another
/// (`CORE.RPL.EXEC.REPORT` REQ-023).
pub(crate) fn program_version(own: &str) -> String {
    of_replay(|outside| outside.version.clone()).unwrap_or_else(|| own.to_string())
}

/// The form of the scan reports that the running command names: `own`, and in a replay the recorded one, for the
/// same reason.
pub(crate) fn scan_reports(own: &str) -> String {
    of_replay(|outside| outside.reports.clone()).unwrap_or_else(|| own.to_string())
}

/// The running command refuses, or leaves out, what depends on a result that this program computes in another way
/// than the project recorded. In a replay a difference then says nothing against its entry.
pub(crate) fn cannot_read(why: &str) {
    of_replay(|outside| {
        outside.unread.lock().ok()?.get_or_insert_with(|| why.to_string());
        Some(())
    });
}

/// What `read` finds in what the replay that runs now has in place of the outside.
fn of_replay<T>(read: impl FnOnce(&Outside) -> Option<T>) -> Option<T> {
    match current() {
        Some(Call::Recorded(call)) => read(call.lock().ok()?.outside.as_ref()?),
        _ => None,
    }
}

impl Recorded {
    fn fail<T>(&mut self, why: Mismatch) -> Option<T> {
        self.fault.get_or_insert(why);
        None
    }

    /// The next observation, if it is one of `kind`. After the first fault nothing is served.
    fn take(&mut self, kind: &'static str) -> Option<ObservedInput> {
        if self.fault.is_some() {
            return None;
        }
        match self.next.pop_front() {
            Some(o) if o.kind() == kind => Some(o),
            other => self.fail(Mismatch::Kind { asked: kind, recorded: other.map(|o| o.kind().to_string()) }),
        }
    }

    fn value(&mut self, kind: &'static str) -> Option<CValue> {
        match self.take(kind)? {
            ObservedInput::Inline { value, .. } => Some(value),
            ObservedInput::Blob { .. } => self.fail(Mismatch::Value(kind)),
        }
    }

    fn drawn(&mut self, kind: &'static str) -> Option<Observation> {
        let value = self.value(kind)?;
        Observation::from_cvalue(&value).ok().or_else(|| self.fail(Mismatch::Value(kind)))
    }
}

#[derive(Clone)]
enum Call {
    Live(CallRecord),
    Recorded(Arc<Mutex<Recorded>>),
}

thread_local! {
    static CALL: RefCell<Option<Call>> = const { RefCell::new(None) };
}

fn current() -> Option<Call> {
    CALL.with(|c| c.try_borrow().ok().and_then(|c| c.clone()))
}

/// Restores the call of before, also when the handler panics.
struct Scope(Option<Call>);

impl Scope {
    fn open(call: Call) -> Scope {
        Scope(CALL.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.replace(call))))
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        CALL.with(|c| {
            if let Ok(mut c) = c.try_borrow_mut() {
                *c = self.0.take();
            }
        });
    }
}

/// Runs `run`, which is one command, with every reading taken from `record` instead of the host,
/// and says whether the readings were exactly the recorded ones. `salts` are those of the
/// recorded entry's payload; some commands put a commitment of the entry in their events. This
/// is the substitution of an exact replay. What `run` returned means nothing after a
/// [`Mismatch`], and nothing it commits belongs in the project that was recorded.
pub fn with_recorded<T>(
    record: &ReplayRecord,
    salts: &RecordedSalts,
    run: impl FnOnce() -> T,
) -> (T, Result<(), Mismatch>) {
    replay(record, salts, None, run)
}

/// [`with_recorded`]; with `outside`, the command touches no file or folder but those.
pub(crate) fn replay<T>(
    record: &ReplayRecord,
    salts: &RecordedSalts,
    outside: Option<Outside>,
    run: impl FnOnce() -> T,
) -> (T, Result<(), Mismatch>) {
    let next = record.observations.iter().cloned().collect();
    let recorded = Arc::new(Mutex::new(Recorded {
        next,
        salts: salts.clone(),
        made: CallRecord::default(),
        // With a fault nothing is served, so the run fails instead of reading the host.
        fault: record.gaps.first().map(|gap| Mismatch::Incomplete(gap.clone())),
        outside,
    }));
    let out = {
        let _scope = Scope::open(Call::Recorded(Arc::clone(&recorded)));
        run()
    };
    let verdict = match recorded.lock() {
        Ok(r) => match (&r.fault, r.next.len()) {
            (Some(why), _) => Err(why.clone()),
            (None, 0) => Ok(()),
            (None, n) => Err(Mismatch::Unread(n)),
        },
        Err(_) => Err(Mismatch::Value("poisoned")),
    };
    (out, verdict)
}

/// A handler whose readings go to the record of its call.
struct Observed {
    handler: Arc<dyn Handler>,
    gaps: Arc<[&'static str]>,
    /// The command writes nothing.
    reads: bool,
}

impl Observed {
    /// `keeps`: the command can commit. Then the copies of its input files stay in the project if `commits` says so
    /// of what it gave.
    fn call<T>(
        &self,
        ctx: &HandlerCtx,
        keeps: bool,
        commits: impl FnOnce(&T) -> bool,
        run: impl FnOnce(&dyn Handler) -> Result<T, HandlerError>,
    ) -> Result<T, HandlerError> {
        // A replay has opened its call already.
        if let Some(Call::Recorded(r)) = current() {
            let (salts, outer) = {
                let mut r = r.lock().map_err(|_| not_replayed())?;
                let outer = std::mem::replace(&mut r.made, ctx.record().clone());
                (r.salts.clone(), outer)
            };
            ctx.replay_entry_salts(&salts)?;
            ctx.record().gap(REPLAYED)?;
            let done = run(self.handler.as_ref());
            // The call that ran this one inside it goes on.
            r.lock().map_err(|_| not_replayed())?.made = outer;
            return done;
        }
        for name in self.gaps.iter() {
            ctx.record().gap(name)?;
        }
        let _scope = Scope::open(Call::Live(ctx.record().clone()));
        let files = crate::program_files::Open::new(keeps);
        let done = run(self.handler.as_ref())?;
        if keeps && commits(&done) {
            files.keep()?;
        }
        Ok(done)
    }
}

impl Handler for Observed {
    fn unchanged(&self, result: &CValue) -> bool {
        self.handler.unchanged(result)
    }

    fn kept_params(&self, params: &ValidParams) -> Option<CValue> {
        self.handler.kept_params(params)
    }

    fn ahead(&self, params: &ValidParams, ctx: &HandlerCtx) -> Result<(), HandlerError> {
        self.handler.ahead(params, ctx)
    }

    fn answers_dry_run(&self) -> bool {
        self.handler.answers_dry_run()
    }

    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.call(ctx, false, |_| false, |h| h.run(view, params, ctx))
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.call(ctx, false, |_| false, |h| h.run_with_result(view, params, ctx))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let commits = |out: &HandlerOutcome| !out.result.as_ref().is_some_and(|result| self.handler.unchanged(result));
        self.call(ctx, !self.reads && !caps.dry_run(), commits, |h| h.run_extended(view, params, ctx, caps))
    }
}

/// Puts every handler of `set` in its own call. Every command has the `gaps`: inputs that are
/// part of the state that each handler sees.
///
/// A command that is not [audited](AUDITED) has the gap [`UNAUDITED`] as well: nobody has checked
/// that its handler reads nothing by itself.
///
/// `reads` says which commands only read. Such a one leaves nothing in the project, also no copy of a file that it
/// was given: it may run without the lock, and on a project that nobody can write to.
pub(crate) fn watch(set: &mut HandlerSet, gaps: &[&'static str], reads: &dyn Fn(&str) -> bool) {
    let audited: Arc<[&'static str]> = gaps.into();
    let unaudited: Arc<[&'static str]> = gaps.iter().copied().chain([UNAUDITED]).collect();
    set.wrap(&|id, handler| {
        let gaps = if AUDITED.binary_search(&id).is_ok() { &audited } else { &unaudited };
        Arc::new(Observed { handler, gaps: Arc::clone(gaps), reads: reads(id) })
    });
}

// ------------------------------------------------------------------ clock and random bits

/// The system clock and the CSPRNG of the operating system, within a call.
struct Observing;

fn unavailable(_: BusError) -> IdError {
    IdError::ObservationUnavailable
}

fn replayed<T>(r: &Mutex<Recorded>, read: impl FnOnce(&mut Recorded) -> Option<T>) -> Result<T, IdError> {
    let mut r = r.lock().map_err(|_| IdError::ObservationUnavailable)?;
    read(&mut r).ok_or(IdError::ReplayMismatch)
}

impl Recorded {
    fn now_ms(&mut self) -> Option<u64> {
        match self.drawn(CLOCK)? {
            Observation::NowMs(ms) => Some(ms),
            Observation::RandomBits(_) => self.fail(Mismatch::Value(CLOCK)),
        }
    }

    fn bits(&mut self, n: u32) -> Option<Bits> {
        match self.drawn(RANDOM_BITS)? {
            Observation::RandomBits(b) if b.width() == n => Some(b),
            _ => self.fail(Mismatch::Value(RANDOM_BITS)),
        }
    }
}

impl ObservationSource for Observing {
    fn now_ms(&mut self) -> Result<u64, IdError> {
        match current().ok_or(IdError::ObservationUnavailable)? {
            Call::Live(record) => {
                let ms = SystemSource.now_ms()?;
                record.observe([(CLOCK, Observation::NowMs(ms).to_cvalue())]).map_err(unavailable)?;
                Ok(ms)
            }
            Call::Recorded(r) => replayed(&r, Recorded::now_ms),
        }
    }

    fn random_bits(&mut self, n: u32) -> Result<Bits, IdError> {
        match current().ok_or(IdError::ObservationUnavailable)? {
            Call::Live(record) => {
                let bits = SystemSource.random_bits(n)?;
                record.observe([(RANDOM_BITS, Observation::RandomBits(bits).to_cvalue())]).map_err(unavailable)?;
                Ok(bits)
            }
            Call::Recorded(r) => replayed(&r, |r| r.bits(n)),
        }
    }

    /// Both readings of a UUIDv7, or none of them.
    fn draw_v7(&mut self) -> Result<(u64, Bits), IdError> {
        match current().ok_or(IdError::ObservationUnavailable)? {
            Call::Live(record) => {
                let (ms, bits) = SystemSource.draw_v7()?;
                let drawn = [
                    (CLOCK, Observation::NowMs(ms).to_cvalue()),
                    (RANDOM_BITS, Observation::RandomBits(bits).to_cvalue()),
                ];
                record.observe(drawn).map_err(unavailable)?;
                Ok((ms, bits))
            }
            Call::Recorded(r) => replayed(&r, |r| Some((r.now_ms()?, r.bits(V7_RANDOM_BITS)?))),
        }
    }
}

/// The source of new IDs for the handlers of a composed bus.
pub(crate) fn source() -> SharedSource {
    Arc::new(Mutex::new(Observing))
}

/// [`source`], for a handler that takes no shared one.
pub(crate) fn ids() -> impl ObservationSource {
    Observing
}

fn no_call() -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new("an input was read outside a command"))
}

fn not_replayed() -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new("the recorded observations do not fit"))
}

/// The UTC time that a handler puts in its events. The time of the entry is another one, which
/// the bus takes when it commits.
pub(crate) fn utc_now() -> Result<String, BusError> {
    const KIND: &str = "host_time";
    match current().ok_or_else(no_call)? {
        Call::Live(record) => {
            let utc = crate::host_time().utc;
            let pairs = [("kind", KIND), ("utc", utc.as_str())];
            let value = CValue::Obj(pairs.map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).into());
            record.observe([(CLOCK, value)])?;
            Ok(utc)
        }
        Call::Recorded(r) => {
            let mut r = r.lock().map_err(|_| not_replayed())?;
            match r.value(CLOCK) {
                Some(CValue::Obj(o)) if o.len() == 2 && o.get("kind") == Some(&CValue::Str(KIND.to_string())) => {
                    if let Some(CValue::Str(utc)) = o.get("utc") {
                        return Ok(utc.clone());
                    }
                }
                _ => {}
            }
            let _: Option<()> = r.fail(Mismatch::Value(CLOCK));
            Err(not_replayed())
        }
    }
}

/// Whether a command runs here.
pub(crate) fn in_call() -> bool {
    current().is_some()
}

/// The next recorded value of `kind` as `parse` reads it, in a replay; `None` when the host is asked.
pub(crate) fn recorded_value<T>(
    kind: &'static str,
    parse: impl FnOnce(&CValue) -> Option<T>,
) -> Option<Result<T, BusError>> {
    let Some(Call::Recorded(r)) = current() else { return None };
    let Ok(mut r) = r.lock() else { return Some(Err(not_replayed())) };
    let value = r.value(kind);
    let value = value.as_ref().and_then(parse).or_else(|| r.fail(Mismatch::Value(kind)));
    Some(value.ok_or_else(not_replayed))
}

/// Records what a running command learned; without a command nothing.
pub(crate) fn note_value(kind: &'static str, value: CValue) {
    if let Some(Call::Live(record)) = current() {
        if record.observe([(kind, value)]).is_err() {
            lacks(kind);
        }
    }
}

/// Notes the bytes of a file for a running command ([`CallRecord::content`]).
pub(crate) fn note_content(bytes: &Arc<[u8]>) -> Result<(), BusError> {
    match current() {
        Some(Call::Live(record)) => record.content(Arc::clone(bytes)),
        _ => Ok(()),
    }
}

/// Declares the gap `name` of a running command, if there is one.
pub(crate) fn lacks(name: &str) {
    if let Some(Call::Live(record)) = current() {
        // This fails only when the record cannot be read at all, and then the command cannot commit.
        let _ = record.gap(name);
    }
}

// ------------------------------------------------------------------ files

/// The folders that stand for the approved roots during a replay; `None` when the real ones count.
pub(crate) fn replay_roots() -> Option<BTreeMap<String, PathBuf>> {
    let Some(Call::Recorded(r)) = current() else { return None };
    let r = r.lock().ok()?;
    r.outside.as_ref().map(|o| o.roots.clone())
}

/// The bytes that a command reads next from a file, during a replay that has them; `None` when the
/// file itself is read. The caller hands them to [`record_file`] like bytes that it has read.
pub(crate) fn replay_file() -> Result<Option<Arc<[u8]>>, BusError> {
    let Some(Call::Recorded(r)) = current() else { return Ok(None) };
    let r = r.lock().map_err(|_| not_replayed())?;
    let Some(outside) = &r.outside else { return Ok(None) };
    let Some(ObservedInput::Blob { digest, .. }) = r.next.front() else { return Err(not_replayed()) };
    outside.files.get(&digest.0).cloned().map(Some).ok_or_else(not_replayed)
}

/// The files that one command reads from approved roots. Each is read once, here, and pinned in
/// the [`RootSet`]: a reader that opens the handle afterwards gets the recorded bytes, whatever
/// has become of the file (D-076, 10).
pub(crate) struct Files {
    store: Option<BlobStore>,
    read: Vec<(Digest, Arc<[u8]>)>,
    /// The files over the bound of a blob, which are a gap.
    large: Vec<String>,
}

impl Files {
    /// Reads and records the files with these `handles`, in this order. [`Files::keep`] puts the
    /// copies in `store`; without one (a dry run) nothing is written.
    pub(crate) fn observe(
        roots: &RootSet,
        principal: Principal,
        handles: &[&str],
        store: Option<BlobStore>,
    ) -> Result<Files, BusError> {
        let mut files = Files { store, read: Vec::new(), large: Vec::new() };
        for handle in handles {
            if let Some(bytes) = replay_file()? {
                let digest = digest_bytes(&bytes);
                observe_file(digest, files.store.is_some())?;
                let (path, warnings) = file_facts(PathBuf::new(), Vec::new())?;
                let root = fid_io_reg::RootHandle::parse(handle).ok().map(|h| h.root);
                roots.pin(handle, PinnedFile { root, path, warnings, bytes: Arc::clone(&bytes) });
                files.read.push((digest, bytes));
                continue;
            }
            let mut bytes = Vec::new();
            let mut opened = roots.resolve_import(principal, handle).ok();
            let read = opened.as_mut().and_then(|r| (&mut r.file).take(CHUNK_SIZE + 1).read_to_end(&mut bytes).ok());
            match read {
                // Its reader refuses it with its own error.
                None => {}
                Some(n) if n as u64 > CHUNK_SIZE => {
                    gap(FILE_SIZE)?;
                    files.large.push((*handle).to_string());
                }
                Some(_) => {
                    let (digest, bytes): (Digest, Arc<[u8]>) = (digest_bytes(&bytes), bytes.into());
                    if let Some(Call::Live(record)) = current() {
                        record.content(Arc::clone(&bytes))?;
                    }
                    observe_file(digest, files.store.is_some())?;
                    if let Some(opened) = opened {
                        // The path of a person's own file stays out of the record: it can hold a user name.
                        let path = match (&opened.root, opened.path.file_name()) {
                            (None, Some(name)) => PathBuf::from(name),
                            _ => opened.path,
                        };
                        let (path, warnings) = file_facts(path, opened.warnings)?;
                        let bytes = Arc::clone(&bytes);
                        roots.pin(handle, PinnedFile { root: opened.root, path, warnings, bytes });
                    }
                    files.read.push((digest, bytes));
                }
            }
        }
        Ok(files)
    }

    /// Keeps a copy of each file, for a command that has read them and accepts them. A command that
    /// refuses a file does not come here, so it leaves no copy. `roots` are those of
    /// [`Files::observe`]: a command that opened anything else through them is refused.
    pub(crate) fn keep(self, roots: &RootSet) -> Result<(), BusError> {
        if let Some(handle) = roots.unpinned().iter().find(|h| !self.large.contains(h)) {
            // One that could not be read before, or that nobody announced.
            let why = format!("{handle} was read and not recorded; run the command again");
            return Err(BusError::Conflict(ConflictReason::HeadMoved, Detail::new(&why)));
        }
        if let Some(store) = &self.store {
            for (digest, bytes) in &self.read {
                put_copy(bytes, *digest, store)?;
            }
        }
        Ok(())
    }
}

/// Records the facts of an opened file, or gives the recorded ones: the copy that a replay reads is
/// another file, and imports put the name of the file and a warning of its links in their events.
fn file_facts(path: PathBuf, warnings: Vec<RootWarning>) -> Result<(PathBuf, Vec<RootWarning>), BusError> {
    match current().ok_or_else(no_call)? {
        Call::Live(record) => {
            let Some(name) = path.to_str() else {
                // It cannot be written down as it is.
                record.gap(FILE_FACTS)?;
                return Ok((path, warnings));
            };
            let links = |w: &RootWarning| match w {
                RootWarning::HardLinked { links } => CValue::Str(links.to_string()),
            };
            let links = CValue::Arr(warnings.iter().map(links).collect());
            let facts = [("hard_links", links), ("path", CValue::Str(name.to_string()))];
            record.observe([(FILE_FACTS, CValue::Obj(facts.map(|(k, v)| (k.to_string(), v)).into()))])?;
            Ok((path, warnings))
        }
        Call::Recorded(r) => {
            let mut r = r.lock().map_err(|_| not_replayed())?;
            let facts = r.value(FILE_FACTS).as_ref().and_then(parse_facts);
            facts.ok_or_else(|| {
                let _: Option<()> = r.fail(Mismatch::Value(FILE_FACTS));
                not_replayed()
            })
        }
    }
}

fn parse_facts(value: &CValue) -> Option<(PathBuf, Vec<RootWarning>)> {
    let CValue::Obj(o) = value else { return None };
    let (Some(CValue::Str(path)), Some(CValue::Arr(links)), 2) = (o.get("path"), o.get("hard_links"), o.len()) else {
        return None;
    };
    let warning = |v: &CValue| match v {
        CValue::Str(n) => n.parse().ok().map(|links| RootWarning::HardLinked { links }),
        _ => None,
    };
    Some((PathBuf::from(path), links.iter().map(warning).collect::<Option<_>>()?))
}

/// The blob store of the project in `root`, for the copies of [`Files`].
pub(crate) fn blobs(root: Option<&Path>) -> Result<BlobStore, BusError> {
    let failed = |why: &str| BusError::Internal(InternalReason::Storage, Detail::new(why));
    let root = root.ok_or_else(|| failed("no project to keep an input file in"))?;
    BlobStore::open_existing(&root.join(BLOBS_DIR)).map_err(|e| failed(&format!("blob store: {e}")))
}

/// Puts the bytes of an input file in `store`, also during a replay: some commands name the copy
/// in their events.
pub(crate) fn put_copy(bytes: &[u8], digest: Digest, store: &BlobStore) -> Result<(), BusError> {
    let failed = |why: &str| BusError::Internal(InternalReason::Storage, Detail::new(why));
    let stored =
        store.put_bytes(bytes, PutOpts::default()).map_err(|e| failed(&format!("copy of an input file: {e}")))?;
    if stored.digest().to_bytes() != digest.0 {
        return Err(failed("the copy of an input file has another digest"));
    }
    Ok(())
}

/// Records the bytes of a file that a command read and keeps a copy in `store`. Without a store
/// the command is a dry run or a read; if it should commit all the same, its entry has a gap.
pub(crate) fn record_file(bytes: &[u8], store: Option<&BlobStore>) -> Result<Digest, BusError> {
    let digest = digest_bytes(bytes);
    if let Some(store) = store {
        put_copy(bytes, digest, store)?;
    }
    observe_file(digest, store.is_some())?;
    Ok(digest)
}

pub(crate) fn observe_file(digest: Digest, kept: bool) -> Result<(), BusError> {
    match current().ok_or_else(no_call)? {
        Call::Live(record) if kept => record.observe_blob(EXTERNAL_FILE, digest),
        Call::Live(record) => record.gap(EXTERNAL_FILE),
        Call::Recorded(r) => {
            let mut r = r.lock().map_err(|_| not_replayed())?;
            let _: Option<()> = match r.take(EXTERNAL_FILE) {
                Some(ObservedInput::Blob { digest: recorded, .. }) if recorded == digest => return Ok(()),
                Some(ObservedInput::Blob { digest: recorded, .. }) => r.fail(Mismatch::File { read: digest, recorded }),
                _ => r.fail(Mismatch::Value(EXTERNAL_FILE)),
            };
            Err(not_replayed())
        }
    }
}

// ------------------------------------------------------------------ the session and the journal

/// The number of the running session, for a handler that puts it in its events.
pub(crate) fn session_number(ctx: &HandlerCtx) -> Result<String, BusError> {
    match current().ok_or_else(no_call)? {
        Call::Live(record) => {
            let number = ctx.session_number().to_string();
            record.observe([(SESSION, CValue::Str(number.clone()))])?;
            Ok(number)
        }
        Call::Recorded(r) => {
            let mut r = r.lock().map_err(|_| not_replayed())?;
            match r.value(SESSION) {
                Some(CValue::Str(number)) => Ok(number),
                _ => {
                    let _: Option<()> = r.fail(Mismatch::Value(SESSION));
                    Err(not_replayed())
                }
            }
        }
    }
}

/// Records that the running command read the journal itself, whose newest command or head move is
/// `newest`: that is more than the state of its branch. A replay must have the same journal before
/// it. Reads outside a command, such as those of the bus, are not inputs of one.
pub(crate) fn journal_read(newest: impl FnOnce() -> Result<Option<String>, BusError>) -> Result<(), BusError> {
    let Some(call) = current() else { return Ok(()) };
    let value = newest()?.map_or(CValue::Null, CValue::Str);
    match call {
        Call::Live(record) => record.observe([(JOURNAL_TAIL, value)]),
        Call::Recorded(r) => {
            let mut r = r.lock().map_err(|_| not_replayed())?;
            match r.value(JOURNAL_TAIL) {
                Some(recorded) if recorded == value => Ok(()),
                _ => {
                    let _: Option<()> = r.fail(Mismatch::Value(JOURNAL_TAIL));
                    Err(not_replayed())
                }
            }
        }
    }
}

/// The journal grew while the running command read it.
pub(crate) fn journal_moved() -> Result<(), BusError> {
    match current() {
        Some(Call::Live(record)) => record.gap(JOURNAL_TAIL),
        _ => Ok(()),
    }
}

/// Records a decision that the running command stores with a result. A replay finds its own in the
/// [`CallRecord`] of its context, to compare them with the recorded ones.
pub(crate) fn decide(outcome: &str) -> Result<(), BusError> {
    match current().ok_or_else(no_call)? {
        Call::Live(record) => record.decide(outcome),
        Call::Recorded(r) => r.lock().map_err(|_| not_replayed())?.made.decide(outcome),
    }
}

/// Declares the gap `name` of the running command. A replay cannot supply it either, but there
/// the entry says so already.
pub(crate) fn gap(name: &str) -> Result<(), BusError> {
    match current().ok_or_else(no_call)? {
        Call::Live(record) => record.gap(name),
        Call::Recorded(_) => Ok(()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_caller_is_read_from_the_events_of_before() {
        let of = |text: &str| NamedActor::of(&fid_canon::parse(text.as_bytes()).unwrap());
        let agent = |n| Some(NamedActor { agent: true, session: Some(n) });
        let form = r#"{"body":{"command":"migrate.import_form@1","snapshot":{"provenance":{"agent":"uid:0","session":"7","state":"proposed"}}},"type":"ProjectOperation"}"#;
        assert_eq!(of(form), agent(7));
        let script = form.replace(r#""agent":"uid:0","session":"7""#, r#""script":"uid:0""#);
        assert_eq!(of(&script).map(|a| a.agent), Some(false));
        let run =
            r#"{"body":{"data":{"kind":"agent","principal":"uid:0","session":"3"},"inspection":"align"},"type":"x"}"#;
        assert_eq!(of(run), agent(3));
        let edit = r#"{"body":{"data":{"actor":{"kind":"agent","session":"4"}},"inspection":"align"},"type":"x"}"#;
        assert_eq!(of(edit), agent(4));
        assert_eq!(of(r#"{"body":{"name":"g"},"type":"x"}"#), None);
    }
    use fid_io_reg::{RootAccess, RootId};
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Records a file with the text `first`, does `between` to it, and returns what a reader then gets
    /// for the same handle, the record, and whether the command may commit.
    fn read_twice(
        first: Option<&str>,
        between: impl FnOnce(&Path),
    ) -> (Option<String>, ReplayRecord, Result<(), BusError>) {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fid-observe-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        if let Some(text) = first {
            fs::write(&file, text).unwrap();
        }
        let mut roots = RootSet::new();
        roots.insert(RootId::new("src").unwrap(), RootAccess::Import, &dir);
        let handle = "root://src/a.txt";
        let record = CallRecord::default();
        let _scope = Scope::open(Call::Live(record.clone()));
        let files = Files::observe(&roots, Principal::Script, &[handle], None).unwrap();
        between(&file);
        let mut got = String::new();
        let opened = roots.resolve_import(Principal::Script, handle);
        let got = opened.ok().map(|mut o| o.file.read_to_string(&mut got).map(|_| got).unwrap());
        let out = files.keep(&roots);
        fs::remove_dir_all(&dir).unwrap();
        (got, record.snapshot(&Default::default()).unwrap(), out)
    }

    #[test]
    fn a_reader_gets_the_recorded_bytes_whatever_becomes_of_the_file() {
        let (got, record, out) = read_twice(Some("one"), |_| {});
        assert_eq!((got.as_deref(), out), (Some("one"), Ok(())));
        assert_eq!(record.gaps, [EXTERNAL_FILE.to_string()].into(), "a dry run keeps no copy");
        let (got, _, out) = read_twice(Some("one"), |f| fs::write(f, "two").unwrap());
        assert_eq!((got.as_deref(), out), (Some("one"), Ok(())));
        let (got, _, out) = read_twice(Some("one"), |f| fs::remove_file(f).unwrap());
        assert_eq!((got.as_deref(), out), (Some("one"), Ok(())));
        // What was not recorded must not count. Without a reader there is nothing to refuse.
        let (got, _, out) = read_twice(None, |f| fs::write(f, "late").unwrap());
        assert_eq!(got.as_deref(), Some("late"));
        assert!(matches!(out, Err(BusError::Conflict(ConflictReason::HeadMoved, _))));
    }

    #[test]
    fn a_record_that_lacks_an_input_serves_nothing() {
        let clock = |ms| ObservedInput::Inline { kind: CLOCK.into(), value: Observation::NowMs(ms).to_cvalue() };
        let mut record = ReplayRecord { observations: vec![clock(5)], ..Default::default() };
        let salts = RecordedSalts::default();
        assert_eq!(with_recorded(&record, &salts, || ids().now_ms()), (Ok(5), Ok(())));
        record.gaps.insert(FILE_SIZE.to_string());
        let (read, verdict) = with_recorded(&record, &salts, || ids().now_ms());
        assert_eq!((read, verdict), (Err(IdError::ReplayMismatch), Err(Mismatch::Incomplete(FILE_SIZE.into()))));
    }

    /// An import with a column map reads two files. Neither may change between their recording and
    /// their reader.
    #[test]
    fn every_file_of_a_command_is_read_before_any_is_used() {
        let dir = std::env::temp_dir().join(format!("fid-observe-two-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in ["data.csv", "map.json"] {
            fs::write(dir.join(name), name).unwrap();
        }
        let mut roots = RootSet::new();
        roots.insert(RootId::new("src").unwrap(), RootAccess::Import, &dir);
        let handles = ["root://src/data.csv", "root://src/map.json"];
        let _scope = Scope::open(Call::Live(CallRecord::default()));
        let files = Files::observe(&roots, Principal::Script, &handles, None).unwrap();
        for (handle, name) in handles.iter().zip(["data.csv", "map.json"]) {
            fs::write(dir.join("map.json"), "another map").unwrap();
            let mut got = String::new();
            roots.resolve_import(Principal::Script, handle).unwrap().file.read_to_string(&mut got).unwrap();
            assert_eq!(got, name);
        }
        assert_eq!(files.keep(&roots), Ok(()));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// D-107: a replay for a person reads no path of this computer, not even to find that it is another
    /// file. Every reader gets the recorded bytes or nothing.
    #[test]
    fn a_replay_opens_no_file_that_is_not_recorded() {
        let dir = std::env::temp_dir().join(format!("fid-observe-sealed-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("here.txt").to_str().unwrap().to_string();
        fs::write(&file, "of this computer").unwrap();
        let none = fid_bus::policy::fs::Roots::default();
        let outside = Outside::default();
        let (roots, _) = replay(&ReplayRecord::default(), &RecordedSalts::default(), Some(outside), || {
            crate::interop::root_set(&none).unwrap()
        });
        assert!(roots.resolve_import(Principal::Human, &file).is_err());
        assert!(roots.resolve_export(Principal::Human, dir.join("new.txt").to_str().unwrap()).is_err());
        assert_eq!((roots.fs_calls(), roots.unpinned().len()), (0, 0));
        let pin = PinnedFile { root: None, path: "here.txt".into(), warnings: vec![], bytes: b"recorded"[..].into() };
        roots.pin(&file, pin);
        let mut got = String::new();
        roots.resolve_import(Principal::Human, &file).unwrap().file.read_to_string(&mut got).unwrap();
        assert_eq!((got.as_str(), roots.fs_calls()), ("recorded", 0));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_reading_outside_a_command_is_refused() {
        assert_eq!(ids().now_ms(), Err(IdError::ObservationUnavailable));
        assert!(utc_now().is_err());
        assert!(record_file(b"x", None).is_err());
        assert_eq!(journal_read(|| Err(no_call())), Ok(()), "the bus reads the journal too");
    }
}
