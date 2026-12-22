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
use fid_io_reg::{Principal, RootSet};
use fid_journal::{ObservedInput, RecordedSalts, ReplayRecord};
use fid_project::{Bits, IdError, Observation, ObservationSource, SystemSource, V7_RANDOM_BITS};
use fid_project_cmd::SharedSource;
use fid_store::cas::{BlobStore, PutOpts, CHUNK_SIZE};
use fid_store::layout::BLOBS_DIR;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Observation kind of a clock reading (`CORE.RPL.EXEC.SUBST`).
pub const CLOCK: &str = "clock";
/// Observation kind of random bits.
pub const RANDOM_BITS: &str = "random_bits";
/// Observation kind of the bytes of a file.
pub const EXTERNAL_FILE: &str = "external_file";
/// Observation kind of the number of the session, which some commands put in their events.
pub const SESSION: &str = "session";
/// Observation kind of the hash of the newest journal entry, for a command that reads the journal.
pub const JOURNAL_TAIL: &str = "journal_tail";

/// Gap: inspection inputs that the host supplied when it opened the project.
pub const HOST_INPUTS: &str = "host.inspection";
/// Gap: imported geometry that the host supplied when it opened the project.
pub const HOST_GEOMETRY: &str = "host.geometry";
/// Gap: scan inputs that the host supplied when it opened the project.
pub const HOST_SCAN: &str = "host.scan";
/// Gap: other projects, read for the user's catalog.
pub const OTHER_PROJECTS: &str = "host.projects";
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
    /// The handler left this many observations unread.
    Unread(usize),
}

struct Recorded {
    next: VecDeque<ObservedInput>,
    salts: RecordedSalts,
    /// The record of the call that runs now, for what it decides.
    made: CallRecord,
    fault: Option<Mismatch>,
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
    let next = record.observations.iter().cloned().collect();
    let recorded =
        Arc::new(Mutex::new(Recorded { next, salts: salts.clone(), made: CallRecord::default(), fault: None }));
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
}

impl Observed {
    fn call<T>(
        &self,
        ctx: &HandlerCtx,
        run: impl FnOnce(&dyn Handler) -> Result<T, HandlerError>,
    ) -> Result<T, HandlerError> {
        // A replay has opened its call already.
        if let Some(Call::Recorded(r)) = current() {
            let salts = {
                let mut r = r.lock().map_err(|_| not_replayed())?;
                r.made = ctx.record().clone();
                r.salts.clone()
            };
            ctx.replay_entry_salts(&salts)?;
            ctx.record().gap(REPLAYED)?;
            return run(self.handler.as_ref());
        }
        for name in self.gaps.iter() {
            ctx.record().gap(name)?;
        }
        let _scope = Scope::open(Call::Live(ctx.record().clone()));
        run(self.handler.as_ref())
    }
}

impl Handler for Observed {
    fn unchanged(&self, result: &CValue) -> bool {
        self.handler.unchanged(result)
    }

    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.call(ctx, |h| h.run(view, params, ctx))
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.call(ctx, |h| h.run_with_result(view, params, ctx))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.call(ctx, |h| h.run_extended(view, params, ctx, caps))
    }
}

/// Puts every handler of `set` in its own call. Every command has the `gaps`: inputs that are
/// part of the state that each handler sees.
///
/// A command that is not [audited](AUDITED) has the gap [`UNAUDITED`] as well: nobody has checked
/// that its handler reads nothing by itself.
pub(crate) fn watch(set: &mut HandlerSet, gaps: &[&'static str]) {
    let audited: Arc<[&'static str]> = gaps.into();
    let unaudited: Arc<[&'static str]> = gaps.iter().copied().chain([UNAUDITED]).collect();
    set.wrap(&|id, handler| {
        let gaps = if AUDITED.binary_search(&id).is_ok() { &audited } else { &unaudited };
        Arc::new(Observed { handler, gaps: Arc::clone(gaps) })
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

// ------------------------------------------------------------------ files

/// What [`Files::observe`] found at a handle.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seen {
    Bytes(Digest),
    /// More than one blob holds.
    TooLarge,
    /// The reader refuses it with its own error.
    Unreadable,
}

/// The files that one command reads from approved roots. The readers open them by handle and
/// do not return their bytes, so each is read here before the command does and once more after
/// it: a file that changed in between is refused, since nobody could say which bytes counted.
pub(crate) struct Files<'a> {
    roots: &'a RootSet,
    principal: Principal,
    store: Option<BlobStore>,
    seen: Vec<(String, Seen)>,
}

impl<'a> Files<'a> {
    /// Reads the files with these `handles`, in this order, and records each. [`Files::keep`]
    /// puts the copies in `store`; without one (a dry run) nothing is written.
    pub(crate) fn observe(
        roots: &'a RootSet,
        principal: Principal,
        handles: &[&str],
        store: Option<BlobStore>,
    ) -> Result<Files<'a>, BusError> {
        let mut files = Files { roots, principal, store, seen: Vec::new() };
        for handle in handles {
            let seen = files.read(handle).0;
            match seen {
                Seen::Bytes(digest) => observe_file(digest, files.store.is_some())?,
                Seen::TooLarge => gap(FILE_SIZE)?,
                Seen::Unreadable => {}
            }
            files.seen.push(((*handle).to_string(), seen));
        }
        Ok(files)
    }

    fn read(&self, handle: &str) -> (Seen, Vec<u8>) {
        let mut bytes = Vec::new();
        let read = self.roots.resolve_import(self.principal, handle).ok();
        match read.and_then(|r| r.file.take(CHUNK_SIZE + 1).read_to_end(&mut bytes).ok()) {
            None => (Seen::Unreadable, Vec::new()),
            Some(n) if n as u64 > CHUNK_SIZE => (Seen::TooLarge, Vec::new()),
            Some(_) => (Seen::Bytes(digest_bytes(&bytes)), bytes),
        }
    }

    /// For a command that has read its files and accepts them: checks that none has changed
    /// since it was recorded, and keeps a copy of each. A command that refuses a file does
    /// not come here, so it leaves no copy.
    pub(crate) fn keep(self) -> Result<(), BusError> {
        for (handle, before) in &self.seen {
            let (now, bytes) = self.read(handle);
            // The command has read what this could not read: the file was not always the same.
            if now != *before || now == Seen::Unreadable {
                let why = format!("{handle} changed while it was read; run the command again");
                return Err(BusError::Conflict(ConflictReason::HeadMoved, Detail::new(&why)));
            }
            if let (Seen::Bytes(digest), Some(store)) = (now, &self.store) {
                put_copy(&bytes, digest, store)?;
            }
        }
        Ok(())
    }
}

/// The blob store of the project in `root`, for the copies of [`Files`].
pub(crate) fn blobs(root: Option<&Path>) -> Result<BlobStore, BusError> {
    let failed = |why: &str| BusError::Internal(InternalReason::Storage, Detail::new(why));
    let root = root.ok_or_else(|| failed("no project to keep an input file in"))?;
    BlobStore::open_existing(&root.join(BLOBS_DIR)).map_err(|e| failed(&format!("blob store: {e}")))
}

/// Puts the bytes of an input file in `store`, also during a replay: some commands name the copy
/// in their events.
fn put_copy(bytes: &[u8], digest: Digest, store: &BlobStore) -> Result<(), BusError> {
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

fn observe_file(digest: Digest, kept: bool) -> Result<(), BusError> {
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

/// Records that the running command read the journal itself, whose newest entry is `newest`: that
/// is more than the state of its branch. A replay must have the same journal before it. Reads
/// outside a command, such as those of the bus, are not inputs of one.
pub(crate) fn journal_read(newest: Option<&str>) -> Result<(), BusError> {
    let value = newest.map_or(CValue::Null, |h| CValue::Str(h.to_string()));
    match current() {
        None => Ok(()),
        Some(Call::Live(record)) => record.observe([(JOURNAL_TAIL, value)]),
        Some(Call::Recorded(r)) => {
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
    use fid_io_reg::{RootAccess, RootId};
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Runs `between` after the file was recorded and before it is kept, and returns the
    /// gaps of the record with the outcome.
    fn keep(first: Option<&str>, between: impl FnOnce(&Path)) -> (ReplayRecord, Result<(), BusError>) {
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
        let record = CallRecord::default();
        let out = {
            let _scope = Scope::open(Call::Live(record.clone()));
            let files = Files::observe(&roots, Principal::Script, &["root://src/a.txt"], None).unwrap();
            between(&file);
            files.keep()
        };
        fs::remove_dir_all(&dir).unwrap();
        (record.snapshot(&Default::default()).unwrap(), out)
    }

    #[test]
    fn a_file_that_was_not_the_same_all_the_time_is_refused() {
        let (record, out) = keep(Some("one"), |_| {});
        assert_eq!(out, Ok(()));
        assert_eq!(record.gaps, [EXTERNAL_FILE.to_string()].into(), "a dry run keeps no copy");
        let refused = |r: Result<(), BusError>| matches!(r, Err(BusError::Conflict(ConflictReason::HeadMoved, _)));
        assert!(refused(keep(Some("one"), |f| fs::write(f, "two").unwrap()).1));
        assert!(refused(keep(Some("one"), |f| fs::remove_file(f).unwrap()).1));
        // The command has read it, but nothing says what.
        assert!(refused(keep(None, |f| fs::write(f, "late").unwrap()).1));
        assert!(refused(keep(None, |_| {}).1));
    }

    #[test]
    fn a_reading_outside_a_command_is_refused() {
        assert_eq!(ids().now_ms(), Err(IdError::ObservationUnavailable));
        assert!(utc_now().is_err());
        assert!(record_file(b"x", None).is_err());
        assert_eq!(journal_read(None), Ok(()), "the bus reads the journal too");
    }
}
