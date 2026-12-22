//! Where the handlers of a composed bus read the clock, random bits and external files, so that
//! each reading is in the entry of its command (REQ-AUTO.SURF.COMPOSE-027, D-076).
//!
//! [`watch`] puts every handler of a set in an [`Observed`], which opens a *call* on the current
//! thread for as long as the handler runs. [`source`], [`utc_now`] and [`Files`] read only
//! within a call: from the host while a command runs, adding each reading to the
//! [`CallRecord`] of its context, or from a recorded [`ReplayRecord`] within
//! [`with_recorded`]. Outside a call they fail, for example on a thread that a handler started,
//! because such a reading would be missing from the entry without anyone noticing.
//!
//! A handler must take none of these values anywhere else. An input that cannot be recorded is
//! declared with [`CallRecord::gap`]; [`HOST_INPUTS`] and the others here name those that the
//! handlers of this composition have.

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
pub(crate) fn watch(set: &mut HandlerSet, gaps: &[&'static str]) {
    let gaps: Arc<[&'static str]> = gaps.into();
    set.wrap(&|handler| Arc::new(Observed { handler, gaps: Arc::clone(&gaps) }));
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

/// The files that one command reads from approved roots. The readers open them by handle and
/// do not return their bytes, so each is read here before the command does and once more after
/// it: a file that changed in between is refused, since nobody could say which bytes counted.
pub(crate) struct Files<'a> {
    roots: &'a RootSet,
    principal: Principal,
    seen: Vec<(String, Option<Digest>)>,
}

impl<'a> Files<'a> {
    /// Reads the files with these `handles`, in this order, and records each. `store` gets a
    /// copy of each file; without one (a dry run) nothing is written.
    pub(crate) fn observe(
        roots: &'a RootSet,
        principal: Principal,
        handles: &[&str],
        store: Option<&BlobStore>,
    ) -> Result<Files<'a>, BusError> {
        let mut files = Files { roots, principal, seen: Vec::new() };
        for handle in handles {
            // A file that cannot be read is the reader's to refuse, with its own error.
            let Some(bytes) = files.read(handle) else { continue };
            let digest = match bytes {
                Some(bytes) => Some(record_file(&bytes, store)?),
                None => {
                    if let Call::Live(record) = current().ok_or_else(no_call)? {
                        record.gap(FILE_SIZE)?;
                    }
                    None
                }
            };
            files.seen.push(((*handle).to_string(), digest));
        }
        Ok(files)
    }

    /// The bytes of a file, `Some(None)` for one over the bound of a blob.
    fn read(&self, handle: &str) -> Option<Option<Vec<u8>>> {
        let file = self.roots.resolve_import(self.principal, handle).ok()?.file;
        let mut bytes = Vec::new();
        file.take(CHUNK_SIZE + 1).read_to_end(&mut bytes).ok()?;
        Some((bytes.len() as u64 <= CHUNK_SIZE).then_some(bytes))
    }

    /// Checks that no file has changed since it was recorded.
    pub(crate) fn unchanged(self) -> Result<(), BusError> {
        for (handle, before) in &self.seen {
            let Some(before) = before else { continue };
            let now = self.read(handle).flatten().map(|b| digest_bytes(&b));
            if now != Some(*before) {
                let why = format!("{handle} changed while it was read; run the command again");
                return Err(BusError::Conflict(ConflictReason::HeadMoved, Detail::new(&why)));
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

/// Records the bytes of a file that a command read and keeps a copy in `store`. Without a store
/// the command is a dry run or a read; if it should commit all the same, its entry has a gap.
pub(crate) fn record_file(bytes: &[u8], store: Option<&BlobStore>) -> Result<Digest, BusError> {
    let digest = digest_bytes(bytes);
    match current().ok_or_else(no_call)? {
        Call::Live(record) => {
            if let Some(store) = store {
                let stored = store.put_bytes(bytes, PutOpts::default()).map_err(|e| {
                    BusError::Internal(InternalReason::Storage, Detail::new(&format!("copy of an input file: {e}")))
                })?;
                if stored.digest().to_bytes() != digest.0 {
                    return Err(BusError::Internal(
                        InternalReason::Storage,
                        Detail::new("the copy of an input file has another digest"),
                    ));
                }
                record.observe_blob(EXTERNAL_FILE, digest)?;
            } else {
                record.gap(EXTERNAL_FILE)?;
            }
        }
        Call::Recorded(r) => {
            let mut r = r.lock().map_err(|_| not_replayed())?;
            match r.take(EXTERNAL_FILE) {
                Some(ObservedInput::Blob { digest: recorded, .. }) if recorded == digest => {}
                Some(ObservedInput::Blob { digest: recorded, .. }) => {
                    let _: Option<()> = r.fail(Mismatch::File { read: digest, recorded });
                    return Err(not_replayed());
                }
                _ => {
                    let _: Option<()> = r.fail(Mismatch::Value(EXTERNAL_FILE));
                    return Err(not_replayed());
                }
            }
        }
    }
    Ok(digest)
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
