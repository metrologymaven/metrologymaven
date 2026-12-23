//! Atomic durable append, sequence and immutability. Spec node `CORE.JRN.CHAIN.APPEND`.
//!
//! [`Journal::append`] is the single write path into a chained stream. It takes an
//! [`AppendRequest`] (an entry draft plus the blobs it references), assigns the next
//! sequence number and previous hash of the stream, builds and hashes the entry with
//! [`crate::entry::build`], and stores header, payload and blob references in one SQLite
//! transaction of the project database (`fid-store`). It returns the entry hash only after
//! the COMMIT has returned with `synchronous=FULL`. Every write goes through
//! [`fid_store::Txn`] (`CORE.STO.SQL.TXN`), the store's one commit path. There is no update or
//! delete API, and the database's `append_only` triggers refuse both (`CORE.STO.SQL.SCHEMA`).
//!
//! # Pinned rules
//!
//! - **Sequence and link (REQ-002).** One physical chain per stream over append order,
//!   whatever the branch: `seq` is the tail's plus one (1 for an empty chain) and `prev` the
//!   tail's hash ([`GENESIS_PREV`] for sequence 1). The tail is verified before every batch:
//!   its header hash, its `seq`, `stream`, `branch`, `kind` and `prev_hash` columns against
//!   the header, the genesis rule (zero `prev` exactly at sequence 1) and, above sequence 1,
//!   that its `prev` is the stored hash at sequence - 1 (no fork). A tail that fails is
//!   `chain_invalid` and nothing is appended.
//! - **Chain walk at open.** [`Journal::open`] walks the `prev_hash` and `hash` columns of
//!   the whole chain once, in sequence order, without re-hashing any header: sequence 1 must
//!   have the zero `prev_hash` and every later row the `hash` of the row below it. A fork at
//!   any depth is `chain_invalid`. The walk streams the rows (constant memory, one pass); the
//!   headers are hashed only at the tail.
//! - **One stream per database.** Schema v1 keys `entries` by `seq` alone, so a project
//!   database holds one chained stream, the one the [`Journal`] is opened for. A draft for
//!   another stream is `schema`; a database holding another stream is `chain_invalid`.
//! - **Time validity.** `time.utc` must be a real calendar instant (month 1-12, a day that
//!   exists in that month, hour 0-23, minute 0-59, second 0-59, second 60 only at 23:59:60);
//!   otherwise `schema`.
//! - **Time ahead.** An entry more than [`MAX_AHEAD_SECS`] after the injected [`Clock`]
//!   (strictly greater) is refused with `time_ahead`, so one far-future stamp cannot lock the
//!   chain against every later entry.
//! - **Time order.** An entry whose `time.utc` instant is earlier than the chain tail's is
//!   refused with `time_regressed`; an equal instant is accepted. Instants are compared as
//!   instants on the Unix time line ([`utc_order`]; 23:59:60 equals the next 00:00:00), not
//!   as text; `mono_ns` is not compared (it restarts with the host). The bus stamps a
//!   `principal_upgrade` at confirm time and commits it later, so the guard sits here, at
//!   the one place that knows the tail.
//! - **Concurrency.** Appends are serialised in arrival order. A request may carry
//!   `expected_prev`, the tail hash it was prepared against; if another append landed first
//!   it fails with `head_moved` (the bus catalogue's `conflict/head_moved`) and appends
//!   nothing. Without it the request is linked to whatever the tail is when its turn comes.
//! - **Group commit.** Requests that arrive while a commit is in flight are taken, up to
//!   [`MAX_BATCH`], in arrival order into the next transaction. Each request runs inside its
//!   own staging step and enters the transaction only once it is accepted, so one request's
//!   refusal does not affect the others. A transaction stops taking requests once its staged
//!   payloads and headers reach [`MAX_BATCH_BYTES`]; the rest of the batch goes into the next
//!   transaction, in the same order.
//! - **Atomicity and durability (REQ-003, REQ-004).** Each request checks its referenced
//!   blobs with [`fid_store::Txn::check_blob`] (`missing_blob`, naming the missing blob or
//!   chunk; a stored blob that does not hash to its address is `missing_blob` too) and stages
//!   its payload blob, its `entries` and `entry_blobs` rows and the `heads` row of its branch into the batch's
//!   [`fid_store::Txn`]. [`fid_store::Txn::commit`] then checks every referenced blob again,
//!   puts the payload blobs with `durable: true`, flushes the already-stored referenced blobs
//!   (file, fan-out directories and `sha256/`), and runs `BEGIN IMMEDIATE`, the inserts and
//!   `COMMIT`. The store opens the connection with WAL, `synchronous=FULL`, `fullfsync=ON`
//!   and `checkpoint_fullfsync=ON` and reads them back ([`Journal::durability`] reports
//!   them). Every failure before the COMMIT rolls back, so after a crash or error the chain is
//!   at the old head; at worst an unreferenced payload blob remains. Nothing after a
//!   successful COMMIT can fail the call.
//! - **Failed COMMIT: outcome unknown.** A COMMIT that reports an error may still have
//!   written its commit frame (the WAL fsync can fail after the write), so the batch may
//!   reappear after a restart. A commit error from SQLite (`TxnError::Sqlite`) is taken as
//!   such, whatever statement reported it. Every request of the batch gets `append_failed`,
//!   and the journal is poisoned: every later `append` and `tail` returns `append_failed` until the
//!   project is reopened, which re-reads the durable tail. `tail` checks the flag again after
//!   taking the store lock, so a `tail` that waited for a batch whose COMMIT failed does not
//!   report the unknown state. Callers resolve the outcome after
//!   the reopen with `tail()` or by retrying with `expected_prev`.
//! - **Payload.** Schema v1 has no `payloads` table; the payload (salts and committed
//!   values, RFC 8785) is a content-addressed blob referenced from `entry_blobs` with role
//!   [`ROLE_PAYLOAD`], so it can be detached later without touching the header
//!   (`CORE.JRN.ENTRY` REQ-010). Referenced blobs get role [`ROLE_REF`].
//! - **Bounds.** At most [`MAX_QUEUE`] waiting requests (later callers wait), [`MAX_BATCH`]
//!   per batch, [`MAX_BATCH_BYTES`] of staged payloads and headers per transaction (plus at
//!   most one request), [`MAX_BLOBS`] referenced blobs per entry, [`MAX_HEADER_BYTES`] of
//!   header and [`CHUNK_SIZE`] of payload (`input_limit` beyond). No panics: lock poisoning
//!   is recovered, every arithmetic step is checked.
//! - **Borrowed store (REQ-008).** [`Journal::on_store`] appends on a [`Store`] the caller
//!   lends (for example the copy [`Store::copy_to`] hands its `finish`), through the same
//!   engine ([`Core`]) as [`Journal`]: same checks, rows, commit and poison rules, after
//!   proving the store is writable and holds its write lock ([`Store::claim_append`]). See
//!   module `borrowed`.

use crate::branch::{
    BranchEvent, BranchName, Branches, EntryOrigin, BRANCH_CREATED, BRANCH_PROTECTED, COEDITING_SET, CREATE_BRANCH,
    PROTECT_BRANCH, SET_BRANCH_COEDITING,
};
use crate::checkpoint::{LedgerHead, MAX_BRANCHES};
use crate::entry::{
    build, parse_digest, verify_commitment, verify_header_value, CommandHeader, DraftBody, EntryDraft, EntryError,
    EntryHeader, EntryPayload, EventSource, Field, HeaderBody, OsSalts, RecordedSalts, Salt, FIRST_SEQ, GENESIS_PREV,
};
use crate::ledger::json::value_depth_within;
use crate::ledger::{
    build_ledger, validate_ledger_payload_value, verify_ledger_entry_value, LedgerAppendRequest, LedgerError,
    LedgerHeadProvider, ACCESS_LEDGER_KIND, ACCESS_LEDGER_STREAM,
};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue, Digest, MAX_DEPTH};
use fid_store::cas::{address_of, Address, BlobStore, CasError, CHUNK_SIZE};
use fid_store::{Locked, ProjectLocation, Store, StoreWarning, Txn, TxnError, Value};
use fid_types::Digest as StoreDigest;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod borrowed;
mod recorded_call;
pub use borrowed::JournalRef;
pub use recorded_call::RecordedCall;

/// The hash of an appended entry.
pub type EntryHash = Digest;

/// One cryptographically verified journal entry streamed by
/// [`Journal::for_each_verified_entry`] (used by `Bus::rebuild_hooks` on reopen).
///
/// Its fields are private: outside this crate one comes from a journal that was read, or from
/// [`VerifiedEntry::check`]. It says that the parts belong together and not that anybody did what it
/// says: whoever can write a journal can write such an entry.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedEntry {
    header: EntryHeader,
    payload: EntryPayload,
    decided_at: Digest,
}

impl VerifiedEntry {
    /// Makes the checks of a journal that is read: `header` fits the schema and has its canonical hash,
    /// `payload` opens every commitment in it and nothing else, and events and replay record have their
    /// form. Where the entry is in a journal is not checked.
    pub fn check(header: EntryHeader, payload: EntryPayload) -> Result<VerifiedEntry, JournalError> {
        let bad = |why: &dyn fmt::Display| JournalError::ChainInvalid(format!("entry {}: {why}", header.seq));
        crate::validate_header_value(&header.to_value()).map_err(|e| bad(&e))?;
        header.verify_hash().map_err(|e| bad(&e))?;
        for &field in Field::ALL {
            let (salt, value) = (payload.salts.get(&field), payload.values.get(&field));
            if header.commitment(field).is_some() || salt.is_some() || value.is_some() {
                verify_commitment(&header, field, salt, value).map_err(|e| bad(&format!("{field:?}: {e:?}")))?;
            }
        }
        check_values(&header, &payload.values)?;
        let decided_at = header.logical_parent.unwrap_or(GENESIS_PREV);
        Ok(VerifiedEntry { header, payload, decided_at })
    }

    /// The verified entry header (monotonic `seq`, linked `prev`, columns, and canonical hash).
    pub fn header(&self) -> &EntryHeader {
        &self.header
    }

    /// The verified payload openings reproducing every commitment in the header.
    pub fn payload(&self) -> &EntryPayload {
        &self.payload
    }

    /// The payload, for a caller that keeps parts of it.
    pub fn into_payload(self) -> EntryPayload {
        self.payload
    }

    /// The branch head this entry was decided against: its `logical_parent`, or [`GENESIS_PREV`].
    pub fn decided_at(&self) -> Digest {
        self.decided_at
    }

    /// The entry without its opening of `field`, as after a removal of the payload. What is left opens
    /// its commitments as before.
    ///
    /// For tests: this is an entry that [`VerifiedEntry::check`] refuses.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn without(mut self, field: Field) -> VerifiedEntry {
        self.payload.salts.remove(&field);
        self.payload.values.remove(&field);
        self
    }

    /// The header and the payload.
    pub fn into_parts(self) -> (EntryHeader, EntryPayload) {
        (self.header, self.payload)
    }
}

/// Most requests waiting for a commit; a caller beyond it waits for room.
pub const MAX_QUEUE: usize = 1024;
/// Most requests taken from the queue as one batch (group commit).
pub const MAX_BATCH: usize = 256;
/// Staged payload and header bytes after which a transaction takes no further request; the
/// rest of the batch goes into the next transaction.
pub const MAX_BATCH_BYTES: usize = 64 * 1024 * 1024;
/// Most referenced blobs of one entry.
pub const MAX_BLOBS: usize = 4096;
/// Largest canonical header, in bytes.
pub const MAX_HEADER_BYTES: usize = 1024 * 1024;
/// Longest idempotency key, in bytes (`CORE.BUS.ROUTE`).
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;
/// Largest stored canonical result JSON for an idempotency record, in bytes (`CORE.BUS.ROUTE`).
pub const MAX_IDEMPOTENCY_RESULT_BYTES: usize = 1024 * 1024;
/// `entry_blobs.role` of the payload blob.
pub const ROLE_PAYLOAD: &str = "payload";
/// `entry_blobs.role` of a blob the entry references.
pub const ROLE_REF: &str = "ref";
/// `entry_blobs` role of a file that a command read and that only a replay needs (D-076, 11).
pub const ROLE_SOURCE: &str = "source";
/// `PRAGMA synchronous` value for FULL.
pub const SYNCHRONOUS_FULL: i64 = 2;
/// Most seconds an entry's `time.utc` may lie after the host clock.
pub const MAX_AHEAD_SECS: u64 = 300;
/// Domain-separated sentinel hashed as `result_digest` when an idempotent command produced no
/// result value (`result_json` is `NULL`). Never collides with valid canonical JSON (`"null"` or
/// `null`), because this byte sequence is not valid JSON.
const NO_RESULT_SENTINEL: &[u8] = b"fid:no_result";

/// The `result_digest` recorded for an idempotent commit whose handler produced no result
/// value (`result_json: None`), distinguishable from `Some(CValue::Null)`.
pub fn idempotency_no_result_digest() -> Digest {
    digest_bytes(NO_RESULT_SENTINEL)
}

// ------------------------------------------------------------------ errors

/// Typed errors with stable codes ([`JournalError::code`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalError {
    /// A storage step failed (or a fault was injected). Whether the entry is there is not said.
    AppendFailed(String),
    /// The same, and it is known that nothing of the entry is there: it was refused before the COMMIT. The journal
    /// goes on. Its code is that of [`JournalError::AppendFailed`].
    NotSaved(String),
    /// A referenced blob (or a chunk of it) is not in the blob store.
    MissingBlob(Digest),
    /// The draft or the request is invalid (entry schema, wrong stream, duplicate blob).
    Schema(String),
    /// `expected_prev` is not the tail hash: another append landed first.
    HeadMoved { expected: Digest, found: Digest },
    /// The entry's `time.utc` is earlier than the chain tail's.
    TimeRegressed { head: String, entry: String },
    /// The entry's `time.utc` is more than [`MAX_AHEAD_SECS`] after the host clock.
    TimeAhead { entry: String, now_unix: u64 },
    /// The stored chain does not verify at its tail, or holds another stream.
    ChainInvalid(String),
    /// The header, payload or blob list is over its bound.
    InputLimit(String),
    /// A checkpoint was asked for a stream with no entries (`CORE.JRN.CHAIN.CKPT`).
    EmptyStream(String),
    /// [`Journal::on_store`]: the lent store is not opened for writing, or no longer holds
    /// its project write lock.
    ReadOnly(String),
    /// An entry was written by a newer version of the program, which the text says.
    Newer(String),
    /// The store of the project does not open; `code` is the store's.
    NotOpened { code: &'static str, detail: String },
}

impl JournalError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            JournalError::AppendFailed(_) | JournalError::NotSaved(_) => "append_failed",
            JournalError::MissingBlob(_) => "missing_blob",
            JournalError::Schema(_) => "schema",
            JournalError::HeadMoved { .. } => "head_moved",
            JournalError::TimeRegressed { .. } => "time_regressed",
            JournalError::TimeAhead { .. } => "time_ahead",
            JournalError::ChainInvalid(_) => "chain_invalid",
            JournalError::InputLimit(_) => "input_limit",
            JournalError::EmptyStream(_) => "empty_stream",
            JournalError::ReadOnly(_) => "read_only",
            JournalError::Newer(_) => "newer_version",
            JournalError::NotOpened { code, .. } => code,
        }
    }
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JournalError::AppendFailed(m) | JournalError::NotSaved(m) => write!(f, "append_failed: {m}"),
            JournalError::MissingBlob(d) => write!(f, "missing_blob: {d}"),
            JournalError::Schema(m) => write!(f, "schema: {m}"),
            JournalError::HeadMoved { expected, found } => {
                write!(f, "head_moved: expected prev {expected}, chain head is {found}")
            }
            JournalError::TimeRegressed { head, entry } => {
                write!(f, "time_regressed: entry time {entry} is earlier than chain head time {head}")
            }
            JournalError::TimeAhead { entry, now_unix } => write!(
                f,
                "time_ahead: entry time {entry} is more than {MAX_AHEAD_SECS} s after the host clock (Unix {now_unix})"
            ),
            JournalError::ChainInvalid(m) => write!(f, "chain_invalid: {m}"),
            JournalError::InputLimit(m) => write!(f, "input_limit: {m}"),
            JournalError::EmptyStream(s) => write!(f, "empty_stream: stream {s:?} has no entries"),
            JournalError::ReadOnly(m) => write!(f, "read_only: {m}"),
            JournalError::Newer(m) => f.write_str(m),
            JournalError::NotOpened { detail, .. } => f.write_str(detail),
        }
    }
}

impl std::error::Error for JournalError {}

impl From<EntryError> for JournalError {
    fn from(e: EntryError) -> Self {
        match e {
            EntryError::RngUnavailable => JournalError::AppendFailed(e.to_string()),
            other => JournalError::Schema(other.to_string()),
        }
    }
}

impl From<LedgerError> for JournalError {
    fn from(e: LedgerError) -> Self {
        match e {
            LedgerError::RngUnavailable => JournalError::AppendFailed(e.to_string()),
            other => JournalError::Schema(other.to_string()),
        }
    }
}

pub(crate) fn failed(what: &str, e: impl fmt::Display) -> JournalError {
    JournalError::AppendFailed(format!("{what}: {e}"))
}

/// What to do after the disk refused a write. The caller's text says before it what became of the step.
pub(crate) const MAKE_ROOM: &str = "If the disk is full, make room on it";

/// A write that failed with nothing of the step in the journal. The words of the storage come last, as
/// detail: nobody reads out of them what became of the step.
pub(crate) fn not_saved(what: &str, e: impl fmt::Display) -> JournalError {
    JournalError::NotSaved(format!(
        "this step was not saved; every step saved before it is still there. {MAKE_ROOM}, and the step can be made again ({what}: {e})"
    ))
}

/// A COMMIT that reported an error and may still have written the step.
fn not_certain(e: impl fmt::Display) -> JournalError {
    JournalError::AppendFailed(format!(
        "outcome unknown until the project is reopened: it is not certain whether this step was saved. {MAKE_ROOM}, \
         open the project again and look at its last entries before you repeat the step (commit: {e})"
    ))
}

// ------------------------------------------------------------------ requests and the trait

/// One append: the draft, the blobs it references and the optional concurrency guard.
#[derive(Debug, Clone, PartialEq)]
pub struct AppendRequest {
    pub draft: EntryDraft,
    /// Digests of blobs that the state is read from; each must already be in the blob store. The
    /// files that a replay record names are referenced as well, without being listed here.
    pub blobs: Vec<Digest>,
    /// If set, append only if the chain tail hash is this ([`GENESIS_PREV`] for an empty
    /// chain); otherwise `head_moved`.
    pub expected_prev: Option<Digest>,
    /// Recorded salts (replay); `None` draws fresh ones from the OS.
    pub salts: Option<RecordedSalts>,
    /// An entry to append directly before this one, in the same transaction: both are in the
    /// journal or neither is (D-077). With it, [`AppendRequest::expected_prev`] is compared to
    /// the hash of that entry. It cannot have such an entry itself.
    pub opening: Option<Box<AppendRequest>>,
}

impl AppendRequest {
    /// A request with no referenced blob, no guard and fresh salts.
    pub fn new(draft: EntryDraft) -> Self {
        AppendRequest { draft, blobs: Vec::new(), expected_prev: None, salts: None, opening: None }
    }
}

/// Idempotency record staged atomically in the same SQLite transaction as an entry
/// (`CORE.BUS.ROUTE` REQ-006..008).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyWrite {
    pub key: String,
    pub args_digest: Digest,
    pub result_digest: Digest,
    /// Canonical RFC 8785 JSON bytes of the handler's `Option<CValue>` result (`None` when the
    /// handler produced no result value, in which case `result_digest` must equal
    /// [`idempotency_no_result_digest`]).
    pub result_json: Option<Vec<u8>>,
}

/// An idempotency row read back from `project.db` (`CORE.BUS.ROUTE` REQ-006..008).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyRecord {
    pub branch: String,
    pub key: String,
    pub args_digest: Digest,
    pub entry_hash: EntryHash,
    pub result_digest: Digest,
    pub result_json: Option<Vec<u8>>,
}

/// The append seam the bus injects (`CORE.BUS.PRIN`, `CORE.BUS.PIPE`). `&self`, `Send` and
/// `Sync`, so one journal can serve concurrent callers behind an `Arc`. An error means
/// nothing was appended.
pub trait Append: Send + Sync {
    /// Appends one entry and returns its hash once it is durable.
    fn append(&self, req: AppendRequest) -> Result<EntryHash, JournalError>;

    /// The verified chain tail (`None` for an empty chain), from which a caller builds
    /// `expected_prev` ([`GENESIS_PREV`] for an empty chain).
    fn tail(&self) -> Result<Option<Tail>, JournalError>;
}

impl<T: Append + ?Sized> Append for Arc<T> {
    fn append(&self, req: AppendRequest) -> Result<EntryHash, JournalError> {
        (**self).append(req)
    }

    fn tail(&self) -> Result<Option<Tail>, JournalError> {
        (**self).tail()
    }
}

impl<T: Append + ?Sized> Append for &T {
    fn append(&self, req: AppendRequest) -> Result<EntryHash, JournalError> {
        (**self).append(req)
    }

    fn tail(&self) -> Result<Option<Tail>, JournalError> {
        (**self).tail()
    }
}

/// The host clock the time-ahead rule reads.
pub trait Clock: Send + Sync {
    /// Time since the Unix epoch.
    fn now(&self) -> Duration;
}

/// The system clock. A clock before the Unix epoch reads as the epoch, which refuses every
/// entry as `time_ahead` (fail closed).
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO)
    }
}

// ------------------------------------------------------------------ fault injection points

macro_rules! points {
    ($($variant:ident => $n:literal, $s:literal;)+) => {
        /// The numbered points inside an append, in the order a single successful append
        /// passes them (fixture `fixtures/core/jrn/chain/append/crash/points.json`). The COMMIT
        /// ([`CrashPoint::Committed`]) is the only point at which an entry becomes visible.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum CrashPoint {
            $($variant,)+
        }

        impl CrashPoint {
            /// Every point, in order.
            pub const ALL: &'static [CrashPoint] = &[$(CrashPoint::$variant),+];

            /// The point's number, 1-based.
            pub fn number(self) -> u32 {
                match self {
                    $(CrashPoint::$variant => $n,)+
                }
            }

            /// The point's name in the fixture.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(CrashPoint::$variant => $s,)+
                }
            }
        }
    };
}

points! {
    Prechecked => 1, "prechecked";
    BatchTaken => 2, "batch_taken";
    LockVerified => 3, "lock_verified";
    Begun => 4, "begun";
    TailRead => 5, "tail_read";
    HeadChecked => 6, "head_checked";
    Built => 7, "built";
    BlobsChecked => 8, "blobs_checked";
    PayloadEncoded => 9, "payload_encoded";
    PayloadPut => 10, "payload_put";
    SavepointOpened => 11, "savepoint_opened";
    EntryInserted => 12, "entry_inserted";
    PayloadRefInserted => 13, "payload_ref_inserted";
    BlobRefsInserted => 14, "blob_refs_inserted";
    SavepointReleased => 15, "savepoint_released";
    BatchBuilt => 16, "batch_built";
    BeforeCommit => 17, "before_commit";
    Committed => 18, "committed";
    ResultsPublished => 19, "results_published";
    Returning => 20, "returning";
}

impl CrashPoint {
    /// True for points before the COMMIT, where an injected fault makes the append fail.
    pub fn before_commit(self) -> bool {
        self < CrashPoint::Committed
    }
}

/// A test hook called at every [`CrashPoint`]: `true` continues, `false` injects a failure.
/// Before the COMMIT the append fails and rolls back. At [`CrashPoint::Committed`] it
/// simulates a COMMIT that reported an error after writing (outcome unknown: the journal is
/// poisoned). Later refusals are ignored. A crash harness exits the process from it.
#[cfg(feature = "test-hooks")]
pub type FaultHook = Arc<dyn Fn(CrashPoint) -> bool + Send + Sync>;

// ------------------------------------------------------------------ time order

/// Days from 1970-01-01 to the given proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `(Unix seconds, nanoseconds)` of a valid RFC 3339 UTC instant
/// `YYYY-MM-DDThh:mm:ss[.f]Z` with 1 to 9 fraction digits: month 1-12, a day that exists in
/// that month, hour 0-23, minute 0-59, second 0-59, and 60 only at 23:59:60 (a leap second,
/// which equals the next day's 00:00:00). `None` for anything else.
pub fn utc_instant(s: &str) -> Option<(i64, u32)> {
    let b = s.as_bytes();
    if b.len() < 20 || b.last() != Some(&b'Z') {
        return None;
    }
    let mut parts = [0i64; 6];
    let mut k = 0;
    for (i, c) in b"dddd-dd-ddTdd:dd:dd".iter().enumerate() {
        let got = *b.get(i)?;
        if *c != b'd' {
            if got != *c {
                return None;
            }
            k += 1;
        } else if got.is_ascii_digit() {
            let slot = parts.get_mut(k)?;
            *slot = *slot * 10 + i64::from(got - b'0');
        } else {
            return None;
        }
    }
    let [y, mo, d, h, mi, se] = parts;
    if !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y, mo) {
        return None;
    }
    if h > 23 || mi > 59 || se > 60 || (se == 60 && (h, mi) != (23, 59)) {
        return None;
    }
    let frac = b.get(19..b.len() - 1)?;
    let mut nanos: u32 = 0;
    if !frac.is_empty() {
        let digits = frac.get(1..)?;
        if frac.first() != Some(&b'.') || digits.is_empty() || digits.len() > 9 {
            return None;
        }
        for i in 0..9 {
            let dg = match digits.get(i) {
                Some(c) if c.is_ascii_digit() => u32::from(c - b'0'),
                Some(_) => return None,
                None => 0,
            };
            nanos = nanos * 10 + dg;
        }
    }
    let secs = days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se;
    Some((secs, nanos))
}

/// Orders two RFC 3339 UTC instants as instants (`...:00Z` equals `...:00.000Z` and is
/// earlier than `...:00.5Z`); `None` if either is not a valid instant ([`utc_instant`]).
pub fn utc_order(a: &str, b: &str) -> Option<Ordering> {
    Some(utc_instant(a)?.cmp(&utc_instant(b)?))
}

/// True if `entry` lies more than [`MAX_AHEAD_SECS`] after `now` (time since the epoch).
fn too_far_ahead(entry: (i64, u32), now: Duration) -> bool {
    let at = i128::from(entry.0) * 1_000_000_000 + i128::from(entry.1);
    let now = i128::try_from(now.as_nanos()).unwrap_or(i128::MAX);
    let limit = now.saturating_add(i128::from(MAX_AHEAD_SECS) * 1_000_000_000);
    at > limit
}

// ------------------------------------------------------------------ the journal

/// The chain tail of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tail {
    pub seq: u64,
    pub hash: Digest,
    /// `time.utc` of the tail entry.
    pub utc: String,
}

/// Durability settings of the journal's connection, as read back from SQLite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Durability {
    pub synchronous: i64,
    pub fullfsync: i64,
    pub checkpoint_fullfsync: i64,
}

pub(crate) enum PendingBody {
    Record { req: AppendRequest, idem: Option<IdempotencyWrite>, opening: Option<Box<PendingBody>> },
    Ledger(LedgerAppendRequest),
}

impl PendingBody {
    pub(crate) fn record(mut req: AppendRequest, idem: Option<IdempotencyWrite>) -> PendingBody {
        let opening = req.opening.take().map(|first| Box::new(PendingBody::record(*first, None)));
        PendingBody::Record { req, idem, opening }
    }

    fn opening(&self) -> Option<&PendingBody> {
        match self {
            PendingBody::Record { opening, .. } => opening.as_deref(),
            PendingBody::Ledger(_) => None,
        }
    }
}

struct Pending {
    ticket: u64,
    body: PendingBody,
}

type Outcome = Result<EntryHash, JournalError>;

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Pending>,
    done: BTreeMap<u64, Outcome>,
    leader: bool,
    next: u64,
}

/// The chained stream of one project database. `Send + Sync`: share it behind an `Arc`.
pub struct Journal {
    pub(crate) stream: String,
    pub(crate) clock: Arc<dyn Clock>,
    /// Set after a COMMIT whose outcome is unknown; cleared only by reopening.
    poisoned: AtomicBool,
    /// The open project (`fid-store`): connection, write lock and blob store.
    pub(crate) store: Store,
    /// The store lock: held by a batch from its tail read to its last COMMIT, by `tail`, and
    /// by the checkpoint and head-cache writers (module `checkpoint`).
    pub(crate) gate: Mutex<()>,
    queue: Mutex<Queue>,
    changed: Condvar,
    /// Optional attached Access Ledger provider queried when making Record Journal checkpoints
    /// (`CORE.JRN.STREAM.LEDGER` REQ-005).
    ledger: Mutex<Option<Arc<dyn LedgerHeadProvider>>>,
    #[cfg(feature = "test-hooks")]
    hook: Mutex<Option<FaultHook>>,
}

impl fmt::Debug for Journal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Journal").field("stream", &self.stream).field("root", &self.store.location().root()).finish()
    }
}

pub(crate) fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_ident(s: &str) -> bool {
    let mut b = s.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

fn to_store(d: &Digest) -> StoreDigest {
    StoreDigest::from_bytes(d.0)
}

fn from_store(d: &StoreDigest) -> Digest {
    Digest(d.to_bytes())
}

/// The append engine over one store, shared by [`Journal`] (owned store) and
/// [`JournalRef`] (borrowed store), so both paths run the same checks, staging, commit and
/// poison rules and write the same bytes.
pub(crate) struct Core<'a> {
    pub(crate) store: &'a Store,
    pub(crate) stream: &'a str,
    pub(crate) clock: &'a dyn Clock,
    pub(crate) poisoned: &'a AtomicBool,
    /// The store lock (see [`Journal`]'s `gate`).
    pub(crate) gate: &'a Mutex<()>,
    #[cfg(feature = "test-hooks")]
    pub(crate) hook: Option<&'a Mutex<Option<FaultHook>>>,
}

/// The table of [`Journal::replay_branches`], read from a store that nobody has to have opened for
/// writing: the same checks, and nothing is written.
pub fn replay_branches_store(store: &Store, stream: &str) -> Result<Branches, JournalError> {
    check_stream_name(stream)?;
    let (poisoned, gate) = (AtomicBool::new(false), Mutex::new(()));
    let core = Core {
        store,
        stream,
        clock: &SystemClock,
        poisoned: &poisoned,
        gate: &gate,
        #[cfg(feature = "test-hooks")]
        hook: None,
    };
    core.replay_branches()
}

/// One request's rows and payload, staged before they enter the batch transaction.
struct Staged {
    entry: Vec<(&'static str, Value)>,
    refs: Vec<(&'static str, String)>,
    hash: String,
}

impl Journal {
    /// Opens the chain of `stream` in a project opened for writing: opens the project through
    /// [`fid_store::Store`] (`project.db`, migrating a new project, with the durability
    /// pragmas set and read back), and checks the stored chain: sequences 1..n without gaps,
    /// one stream, every `prev_hash` linking to the `hash` below it, and a tail that verifies.
    /// The journal keeps the write lock for its lifetime.
    pub fn open(location: ProjectLocation, lock: Locked, stream: &str) -> Result<Journal, JournalError> {
        Journal::open_with_clock(location, lock, stream, Arc::new(SystemClock))
    }

    /// [`Journal::open`] with an injected host clock for the time-ahead rule.
    pub fn open_with_clock(
        location: ProjectLocation,
        lock: Locked,
        stream: &str,
        clock: Arc<dyn Clock>,
    ) -> Result<Journal, JournalError> {
        check_stream_name(stream)?;
        let store = Store::open_locked(location, lock)
            .map_err(|e| JournalError::NotOpened { code: e.code(), detail: e.to_string() })?;
        check_chain(&store, stream)?;
        Ok(Journal {
            stream: stream.to_string(),
            clock,
            poisoned: AtomicBool::new(false),
            store,
            gate: Mutex::new(()),
            queue: Mutex::new(Queue::default()),
            changed: Condvar::new(),
            ledger: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            hook: Mutex::new(None),
        })
    }

    /// The shared append engine over this journal's store.
    pub(crate) fn core(&self) -> Core<'_> {
        Core {
            store: &self.store,
            stream: &self.stream,
            clock: &*self.clock,
            poisoned: &self.poisoned,
            gate: &self.gate,
            #[cfg(feature = "test-hooks")]
            hook: Some(&self.hook),
        }
    }

    /// The stream this journal appends to.
    pub fn stream(&self) -> &str {
        &self.stream
    }

    /// The project.
    pub fn location(&self) -> &ProjectLocation {
        self.store.location()
    }

    /// What was found when the project was opened for writing.
    pub fn lock_warnings(&self) -> &[StoreWarning] {
        self.store.lock_warnings()
    }

    /// The project's blob store (callers put referenced blobs here before appending).
    pub fn blobs(&self) -> &BlobStore {
        self.store.blobs()
    }

    /// The current chain tail, verified; `None` for an empty chain.
    pub fn tail(&self) -> Result<Option<Tail>, JournalError> {
        self.core().tail()
    }

    /// The connection's durability pragmas as SQLite reports them.
    pub fn durability(&self) -> Result<Durability, JournalError> {
        self.store
            .read(|conn| {
                let read = |p: &str| conn.query_row(&format!("PRAGMA {p}"), [], |r| r.get::<_, i64>(0));
                Ok(Durability {
                    synchronous: read("synchronous")?,
                    fullfsync: read("fullfsync")?,
                    checkpoint_fullfsync: read("checkpoint_fullfsync")?,
                })
            })
            .map_err(|e| failed("durability pragmas", e))
    }

    /// Installs (or removes) the fault hook called at every [`CrashPoint`].
    #[cfg(feature = "test-hooks")]
    pub fn set_fault_hook(&self, hook: Option<FaultHook>) {
        *guard(&self.hook) = hook;
    }

    /// True once a COMMIT's outcome is unknown; only a reopen clears it.
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(AtomicOrdering::SeqCst)
    }

    pub(crate) fn check_poison(&self) -> Result<(), JournalError> {
        self.core().check_poison()
    }

    /// Appends one entry (see the module documentation for the pinned rules).
    pub fn append(&self, req: AppendRequest) -> Result<EntryHash, JournalError> {
        self.append_inner(PendingBody::record(req, None))
    }

    /// Appends one entry and inserts its idempotency row into `idempotency` in the exact same
    /// SQLite transaction (`CORE.BUS.ROUTE` REQ-006..008).
    pub fn append_idempotent(&self, req: AppendRequest, idem: IdempotencyWrite) -> Result<EntryHash, JournalError> {
        self.append_inner(PendingBody::record(req, Some(idem)))
    }

    /// Appends one Access Ledger entry through the shared chained append engine
    /// (`CORE.JRN.STREAM.LEDGER` REQ-004). Refuses with `schema` unless this journal is
    /// opened on [`ACCESS_LEDGER_STREAM`].
    pub fn append_ledger(&self, req: LedgerAppendRequest) -> Result<EntryHash, JournalError> {
        self.append_inner(PendingBody::Ledger(req))
    }

    /// Attaches (or detaches with `None`) an Access Ledger head provider so
    /// [`Journal::checkpoint`] automatically anchors the ledger's `(seq, head)` into Record
    /// Journal checkpoints (`CORE.JRN.STREAM.LEDGER` REQ-005).
    pub fn attach_ledger(&self, ledger: Option<Arc<dyn LedgerHeadProvider>>) {
        *guard(&self.ledger) = ledger;
    }

    pub(crate) fn attached_ledger_provider(&self) -> Option<Arc<dyn LedgerHeadProvider>> {
        guard(&self.ledger).clone()
    }

    /// Returns the verified Access Ledger `(seq, head)` if this journal is the Access Ledger
    /// itself or has an attached [`LedgerHeadProvider`], or `Ok(None)` when empty / unattached.
    /// Fails closed if this journal or the attached ledger is poisoned or corrupt.
    pub fn ledger_head(&self) -> Result<Option<LedgerHead>, JournalError> {
        self.check_poison()?;
        if self.stream == ACCESS_LEDGER_STREAM {
            return Ok(self.tail()?.map(|t| LedgerHead { seq: t.seq, head: t.hash }));
        }
        match self.attached_ledger_provider() {
            Some(provider) => provider.ledger_head(),
            None => Ok(None),
        }
    }

    /// Looks up a previously committed `(branch, key)` row in `idempotency` and checks its
    /// stored digests and `result_json` integrity (`CORE.BUS.ROUTE` REQ-006..008).
    pub fn lookup_idempotency(&self, branch: &str, key: &str) -> Result<Option<IdempotencyRecord>, JournalError> {
        self.core().lookup_idempotency(branch, key)
    }

    /// Reads and cryptographically verifies the committed `events` array of command entry
    /// `entry_hash` from its verified header and payload blob (`CORE.BUS.ROUTE` AC-6/AC-7).
    pub fn read_entry_events(&self, entry_hash: &Digest) -> Result<Option<Vec<CValue>>, JournalError> {
        self.core().read_entry_events(entry_hash)
    }

    /// Reads and cryptographically verifies the committed `events` array of command entry
    /// `entry_hash`, failing closed with `chain_invalid` if the verified header's branch differs
    /// from `branch` (`CORE.BUS.ROUTE` REQ-006..008).
    pub fn read_entry_events_on_branch(
        &self,
        branch: &str,
        entry_hash: &Digest,
    ) -> Result<Option<Vec<CValue>>, JournalError> {
        self.core().read_entry_events_for_branch(Some(branch), entry_hash)
    }

    /// The hash of the first entry on `branch`, `None` if it has none of its own.
    pub fn first_on_branch(&self, branch: &str) -> Result<Option<Digest>, JournalError> {
        self.core().first_on_branch(branch)
    }

    /// Every distinct branch name present in this stream's committed entries, in sorted order
    /// (`CORE.BUS.ROUTE` REQ-001).
    pub fn known_branch_names(&self) -> Result<Vec<String>, JournalError> {
        self.core().known_branch_names()
    }

    /// Rebuilds the authoritative [`Branches`] table by verifying and folding every committed
    /// branch event in append order (`CORE.JRN.BR.NAME`, `CORE.BUS.ROUTE`).
    pub fn replay_branches(&self) -> Result<Branches, JournalError> {
        self.core().replay_branches()
    }

    /// Streams every committed entry in append order, verifying monotonic `seq`, `prev` chain
    /// linkage, canonical header bytes, and every payload field commitment against its header
    /// (`CORE.BUS.PIPE.STAGE` hook rebuild on reopen). Fails closed on any missing or tampered
    /// payload blob.
    pub fn for_each_verified_entry<E>(
        &self,
        visit: impl FnMut(VerifiedEntry) -> Result<(), E>,
    ) -> Result<Result<(), E>, JournalError> {
        self.core().for_each_verified_entry(visit)
    }

    /// Verify a store's committed stream under one read snapshot without
    /// acquiring an append claim. Readers cannot append or rebuild caches.
    pub fn visit_verified_store<E>(
        store: &Store,
        stream: &str,
        visit: impl FnMut(VerifiedEntry) -> Result<(), E>,
    ) -> Result<Result<(), E>, JournalError> {
        Self::visit_verified_range(store, stream, None, i64::MAX, visit)
    }

    /// Verify only the suffix after a previously verified (sequence, hash)
    /// cursor. Reject gaps and broken links before handing entries to the caller, and
    /// a journal in which the cursor's own entry is gone or another one, also when
    /// nothing follows it. What lies before the cursor is not read again.
    /// An inclusive upper bound pins a reader to its original snapshot head.
    pub fn visit_verified_range<E>(
        store: &Store,
        stream: &str,
        after: Option<(u64, Digest)>,
        through: i64,
        mut visit: impl FnMut(VerifiedEntry) -> Result<(), E>,
    ) -> Result<Result<(), E>, JournalError> {
        check_stream_name(stream)?;
        let (lower, prev) = after.unwrap_or((FIRST_SEQ - 1, GENESIS_PREV));
        let lower_bound =
            i64::try_from(lower).map_err(|_| JournalError::ChainInvalid("sequence out of bounds".into()))?;
        let start = if after.is_some() { lower_bound.saturating_add(1) } else { i64::MIN };
        let max_hdr = i64::try_from(MAX_HEADER_BYTES).unwrap_or(i64::MAX);
        type GuardedRow = (i64, String, String, String, String, Option<String>, String, Option<Vec<u8>>);
        store
            .read(|conn| {
                if after.is_some() {
                    let mut st = conn.prepare("SELECT hash FROM entries WHERE seq = ?1")?;
                    let mut rows = st.query_map([lower_bound], |r| r.get::<_, String>(0))?;
                    if rows.next().transpose()?.as_deref() != Some(prev.to_string().as_str()) {
                        let what = format!("entry {lower}: it is not the one that was read before");
                        return Ok(Err(JournalError::ChainInvalid(what)));
                    }
                }
                let mut st = conn.prepare(
                    "SELECT seq, hash, stream, branch, kind, prev_hash, \
                            typeof(header), \
                            CASE WHEN typeof(header) = 'blob' AND octet_length(header) <= ?1 \
                                 THEN header ELSE NULL END \
                     FROM entries WHERE seq>=?2 AND seq<=?3 ORDER BY seq",
                )?;
                let mut ref_st = conn.prepare(
                    "SELECT digest FROM entry_blobs WHERE entry_hash = ?1 AND role = ?2 ORDER BY digest LIMIT 2",
                )?;
                let mut expected_seq: u64 = lower + 1;
                let mut expected_prev = prev;
                let mut iter = st.query_map([max_hdr, start, through], |r| -> Result<GuardedRow, _> {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
                })?;
                while let Some((seq, hash, row_stream, row_branch, row_kind, prev, hdr_type, maybe_hdr)) =
                    iter.next().transpose()?
                {
                    if hdr_type != "blob" {
                        return Ok(Err(JournalError::ChainInvalid(format!("entry {seq}: header is not a BLOB"))));
                    }
                    let Some(header_bytes) = maybe_hdr else {
                        return Ok(Err(JournalError::ChainInvalid(format!("entry {seq}: header over the size bound"))));
                    };
                    let row: TailRow = (seq, hash, row_stream, row_branch, row_kind, prev, header_bytes);
                    let header = match verify_stored_header(&row, stream) {
                        Ok(h) => h,
                        Err(e) => return Ok(Err(e)),
                    };
                    if header.seq != expected_seq {
                        return Ok(Err(JournalError::ChainInvalid(format!(
                            "entry {}: expected sequence {expected_seq}",
                            header.seq
                        ))));
                    }
                    if header.prev != expected_prev {
                        return Ok(Err(JournalError::ChainInvalid(format!(
                            "entry {}: prev does not link to expected hash",
                            header.seq
                        ))));
                    }
                    expected_prev = header.hash;
                    expected_seq = match expected_seq.checked_add(1) {
                        Some(n) => n,
                        None => return Ok(Err(JournalError::ChainInvalid("sequence numbers exhausted".into()))),
                    };
                    let payload_refs: Vec<String> = ref_st
                        .query_map([row.1.as_str(), ROLE_PAYLOAD], |r| r.get::<_, String>(0))?
                        .collect::<Result<_, _>>()?;
                    let payload = match load_verified_payload(store.blobs(), &header, &payload_refs) {
                        Ok(p) => p,
                        Err(e) => return Ok(Err(e)),
                    };
                    let decided_at = header.logical_parent.unwrap_or(GENESIS_PREV);
                    if let Err(err) = visit(VerifiedEntry { header, payload, decided_at }) {
                        return Ok(Ok(Err(err)));
                    }
                }
                Ok(Ok(Ok(())))
            })
            .map_err(|e| failed("read verified entries", e))?
    }

    fn append_inner(&self, body: PendingBody) -> Result<EntryHash, JournalError> {
        self.core().precheck(&body)?;
        self.core().at(CrashPoint::Prechecked)?;
        let mut q = guard(&self.queue);
        while q.waiting.len() >= MAX_QUEUE {
            q = self.changed.wait(q).unwrap_or_else(PoisonError::into_inner);
        }
        let ticket = q.next;
        q.next = q.next.wrapping_add(1);
        q.waiting.push_back(Pending { ticket, body });
        loop {
            if let Some(outcome) = q.done.remove(&ticket) {
                drop(q);
                if outcome.is_ok() {
                    let _ = self.core().at(CrashPoint::Returning);
                }
                return outcome;
            }
            if q.leader {
                q = self.changed.wait(q).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            q.leader = true;
            let n = q.waiting.len().min(MAX_BATCH);
            let batch: Vec<Pending> = q.waiting.drain(..n).collect();
            drop(q);
            // Room in the queue for callers waiting to enqueue.
            self.changed.notify_all();
            let outcomes = self.commit_batch(&batch);
            let any_ok = outcomes.iter().any(|(_, o)| o.is_ok());
            q = guard(&self.queue);
            q.done.extend(outcomes);
            q.leader = false;
            self.changed.notify_all();
            if any_ok {
                let _ = self.core().at(CrashPoint::ResultsPublished);
            }
        }
    }

    /// Runs one batch in as few transactions as [`MAX_BATCH_BYTES`] allows (one, unless the
    /// payloads are large); one outcome per request, in arrival order.
    fn commit_batch(&self, batch: &[Pending]) -> Vec<(u64, Outcome)> {
        let core = self.core();
        let _gate = guard(core.gate);
        let mut outcomes = Vec::with_capacity(batch.len());
        let mut rest = batch;
        while !rest.is_empty() {
            match core.transaction(rest) {
                Ok((done, used)) => {
                    outcomes.extend(done);
                    rest = rest.get(used..).unwrap_or_default();
                }
                Err(e) => {
                    outcomes.extend(rest.iter().map(|p| (p.ticket, Err(e.clone()))));
                    rest = &[];
                }
            }
        }
        outcomes
    }
}

impl Core<'_> {
    /// The current chain tail, verified; `None` for an empty chain (see [`Journal::tail`]).
    pub(crate) fn tail(&self) -> Result<Option<Tail>, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        // Again under the lock: a batch that held it may have poisoned the journal meanwhile,
        // and the tail it leaves is not known to be the durable one.
        self.check_poison()?;
        read_tail(self.store, self.stream)
    }

    /// `append_failed` while poisoned (a COMMIT's outcome is unknown).
    pub(crate) fn check_poison(&self) -> Result<(), JournalError> {
        if self.poisoned.load(AtomicOrdering::SeqCst) {
            return Err(JournalError::AppendFailed(format!(
                "journal poisoned: it is not certain whether an earlier step was saved, and nothing more is read or saved \
                 until the project is opened again. {MAKE_ROOM}, open the project again and look at its last entries"
            )));
        }
        Ok(())
    }

    /// Looks up `(branch, key)` in `idempotency` and verifies its stored digests, canonical
    /// `result_json`, and cross-branch binding against the referenced verified command entry.
    pub(crate) fn lookup_idempotency(
        &self,
        branch: &str,
        key: &str,
    ) -> Result<Option<IdempotencyRecord>, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        self.check_poison()?;
        let max_res = i64::try_from(MAX_IDEMPOTENCY_RESULT_BYTES).unwrap_or(i64::MAX);
        let max_hdr = i64::try_from(MAX_HEADER_BYTES).unwrap_or(i64::MAX);
        struct EntryHitRow {
            seq: i64,
            hash: String,
            stream: String,
            branch: String,
            kind: String,
            prev: Option<String>,
            header_type: String,
            header: Option<Vec<u8>>,
        }
        struct IdemHitRow {
            args_s: String,
            entry_s: String,
            result_s: String,
            result_json_type: String,
            result_json_len: Option<i64>,
            result_json: Option<Vec<u8>>,
            entry: Option<EntryHitRow>,
        }
        let row: Option<IdemHitRow> = self
            .store
            .read(|conn| {
                // Step A (hot MISS path): minimal 14-op PK probe with no JOIN/CASE/CAST so
                // uncontended lock+lookup stays well below < 20 us (`CORE.BUS.ROUTE`) despite
                // `fid-store` disabling rusqlite's statement cache. `Store::read` runs inside
                // `PRAGMA query_only=ON; BEGIN DEFERRED`, pinning one WAL MVCC snapshot across
                // Step A and Step B.
                {
                    let mut probe = conn.prepare("SELECT 1 FROM idempotency WHERE branch = ?1 AND key = ?2")?;
                    let mut probe_rows = probe.query([branch, key])?;
                    if probe_rows.next()?.is_none() {
                        return Ok(None);
                    }
                }
                // Step B1 (HIT only): bounded read using `octet_length` (exact UTF-8/BLOB byte
                // length without `CAST(... AS BLOB)` duplication) and `typeof` (fail closed on
                // tampered non-BLOB storage classes).
                let mut idem_st = conn.prepare(
                    "SELECT args_digest, entry_hash, result_digest, \
                            typeof(result_json), octet_length(result_json), \
                            CASE WHEN typeof(result_json) = 'blob' AND octet_length(result_json) <= ?3 \
                                 THEN result_json ELSE NULL END \
                     FROM idempotency WHERE branch = ?1 AND key = ?2",
                )?;
                let mut idem_rows = idem_st.query_map((branch, key, max_res), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, Option<Vec<u8>>>(5)?,
                    ))
                })?;
                let Some((args_s, entry_s, result_s, result_json_type, result_json_len, result_json)) =
                    idem_rows.next().transpose()?
                else {
                    return Ok(None);
                };
                let result_ok = match (result_json_type.as_str(), result_json_len, &result_json) {
                    ("null", None, None) => true,
                    ("blob", Some(n), Some(_)) if (0..=max_res).contains(&n) => true,
                    _ => false,
                };
                // Step B2 (HIT only, same WAL snapshot): indexed lookup of the referenced entry
                // with bounded `header` read, skipped if `result_json` already failed bounds/type.
                let entry = if result_ok {
                    let mut entry_st = conn.prepare(
                        "SELECT seq, hash, stream, branch, kind, prev_hash, \
                                typeof(header), \
                                CASE WHEN typeof(header) = 'blob' AND octet_length(header) <= ?2 \
                                     THEN header ELSE NULL END \
                         FROM entries WHERE hash = ?1",
                    )?;
                    let mut entry_rows = entry_st.query_map((entry_s.as_str(), max_hdr), |r| {
                        Ok(EntryHitRow {
                            seq: r.get(0)?,
                            hash: r.get(1)?,
                            stream: r.get(2)?,
                            branch: r.get(3)?,
                            kind: r.get(4)?,
                            prev: r.get(5)?,
                            header_type: r.get(6)?,
                            header: r.get(7)?,
                        })
                    })?;
                    entry_rows.next().transpose()?
                } else {
                    None
                };
                Ok(Some(IdemHitRow {
                    args_s,
                    entry_s,
                    result_s,
                    result_json_type,
                    result_json_len,
                    result_json,
                    entry,
                }))
            })
            .map_err(|e| failed("lookup idempotency", e))?;
        let Some(row) = row else { return Ok(None) };
        let bad = |why: &str| JournalError::ChainInvalid(format!("idempotency ({branch:?}, {key:?}): {why}"));
        let args_digest = parse_digest(&row.args_s).ok_or_else(|| bad("args_digest is not a sha256 digest"))?;
        let entry_hash = parse_digest(&row.entry_s).ok_or_else(|| bad("entry_hash is not a sha256 digest"))?;
        let result_digest = parse_digest(&row.result_s).ok_or_else(|| bad("result_digest is not a sha256 digest"))?;
        match (row.result_json_type.as_str(), row.result_json_len, &row.result_json) {
            ("blob", Some(len), Some(bytes)) => {
                if !(0..=max_res).contains(&len) || bytes.len() > MAX_IDEMPOTENCY_RESULT_BYTES {
                    return Err(bad("result_json exceeds size bound"));
                }
                if digest_bytes(bytes) != result_digest {
                    return Err(bad("result_json does not match result_digest"));
                }
                let parsed = parse_with_limits(bytes, MAX_IDEMPOTENCY_RESULT_BYTES, MAX_DEPTH)
                    .map_err(|_| bad("result_json is not valid JSON"))?;
                if to_canonical_bytes(&parsed).ok().as_deref() != Some(bytes.as_slice()) {
                    return Err(bad("result_json is not canonical RFC 8785"));
                }
            }
            ("null", None, None) => {
                if result_digest != idempotency_no_result_digest() {
                    return Err(bad("result_json is NULL for a non-empty result_digest"));
                }
            }
            (_, Some(len), _) if !(0..=max_res).contains(&len) => {
                return Err(bad("result_json exceeds size bound"));
            }
            ("blob", _, None) => {
                return Err(bad("result_json exceeds size bound"));
            }
            _ => {
                return Err(bad("result_json must be a BLOB or NULL"));
            }
        }
        let Some(entry) = row.entry else {
            return Err(bad("referenced entry is missing from entries"));
        };
        if entry.header_type != "blob" {
            return Err(bad("referenced entry header is not a BLOB"));
        }
        let Some(header_bytes) = entry.header else {
            return Err(bad("referenced entry header exceeds size bound"));
        };
        let entry_row: TailRow =
            (entry.seq, entry.hash, entry.stream, entry.branch, entry.kind, entry.prev, header_bytes);
        let header = verify_stored_header(&entry_row, self.stream)?;
        if header.hash != entry_hash {
            return Err(bad("referenced entry hash differs from idempotency.entry_hash"));
        }
        if header.branch != branch {
            return Err(bad("referenced entry belongs to another branch"));
        }
        if !matches!(header.body, HeaderBody::Command(_)) {
            return Err(bad("referenced entry is not a command entry"));
        }
        Ok(Some(IdempotencyRecord {
            branch: branch.to_string(),
            key: key.to_string(),
            args_digest,
            entry_hash,
            result_digest,
            result_json: row.result_json,
        }))
    }

    /// Reads and cryptographically verifies the committed `events` array of command entry
    /// `entry_hash` against its verified header and `events_commit`.
    pub(crate) fn read_entry_events(&self, entry_hash: &Digest) -> Result<Option<Vec<CValue>>, JournalError> {
        self.read_entry_events_for_branch(None, entry_hash)
    }

    /// Reads and cryptographically verifies the committed `events` array of command entry
    /// `entry_hash`; when `expected_branch` is `Some`, fails closed with `chain_invalid` if the
    /// verified header's branch does not match.
    pub(crate) fn read_entry_events_for_branch(
        &self,
        expected_branch: Option<&str>,
        entry_hash: &Digest,
    ) -> Result<Option<Vec<CValue>>, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        self.check_poison()?;
        let hash_s = entry_hash.to_string();
        let max_hdr = i64::try_from(MAX_HEADER_BYTES).unwrap_or(i64::MAX);
        type GuardedRow = (i64, String, String, String, String, Option<String>, Option<Vec<u8>>);
        let loaded = self
            .store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT seq, hash, stream, branch, kind, prev_hash, \
                            CASE WHEN length(CAST(header AS BLOB)) <= ?2 THEN CAST(header AS BLOB) ELSE NULL END \
                     FROM entries WHERE hash = ?1 LIMIT 1",
                )?;
                let mut rows = st.query_map((hash_s.as_str(), max_hdr), |r| -> Result<GuardedRow, _> {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                })?;
                let Some(entry_row) = rows.next().transpose()? else { return Ok(None) };
                let mut ref_st = conn.prepare(
                    "SELECT digest FROM entry_blobs WHERE entry_hash = ?1 AND role = ?2 ORDER BY digest LIMIT 2",
                )?;
                let payload_refs: Vec<String> = ref_st
                    .query_map([hash_s.as_str(), ROLE_PAYLOAD], |r| r.get::<_, String>(0))?
                    .collect::<Result<_, _>>()?;
                Ok(Some((entry_row, payload_refs)))
            })
            .map_err(|e| failed("read entry events", e))?;
        let Some(((seq, hash, stream, row_branch, kind, prev, maybe_hdr), payload_refs)) = loaded else {
            return Ok(None);
        };
        let Some(header_bytes) = maybe_hdr else {
            return Err(JournalError::ChainInvalid(format!("entry {seq}: header over the size bound")));
        };
        let row: TailRow = (seq, hash, stream, row_branch, kind, prev, header_bytes);
        let header = verify_stored_header(&row, self.stream)?;
        if header.hash != *entry_hash {
            return Err(JournalError::ChainInvalid("entry header hash differs from requested hash".into()));
        }
        if let Some(branch) = expected_branch {
            if header.branch != branch {
                return Err(JournalError::ChainInvalid(format!(
                    "entry {} is on branch {:?}, expected {:?}",
                    header.hash, header.branch, branch
                )));
            }
        }
        if !matches!(header.body, HeaderBody::Command(_)) {
            return Err(JournalError::ChainInvalid(format!(
                "entry {} is {}, not a command entry",
                header.hash,
                header.kind()
            )));
        }
        let events = load_verified_events(self.store.blobs(), &header, &payload_refs, false)?
            .ok_or_else(|| JournalError::ChainInvalid(format!("entry {} payload missing", header.hash)))?;
        Ok(Some(events))
    }

    /// See [`Journal::first_on_branch`].
    pub(crate) fn first_on_branch(&self, branch: &str) -> Result<Option<Digest>, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        self.check_poison()?;
        let first: Option<String> = self
            .store
            .read(|conn| {
                let mut st =
                    conn.prepare("SELECT hash FROM entries WHERE stream = ?1 AND branch = ?2 ORDER BY seq LIMIT 1")?;
                let mut rows = st.query_map([self.stream, branch], |r| r.get::<_, String>(0))?;
                rows.next().transpose()
            })
            .map_err(|e| failed("read the first entry of a branch", e))?;
        let bad = || JournalError::ChainInvalid(format!("the first entry on {branch:?} has no valid hash"));
        first.map(|hash| parse_digest(&hash).ok_or_else(bad)).transpose()
    }

    /// Every distinct branch name present in this stream's committed entries, in sorted order.
    pub(crate) fn known_branch_names(&self) -> Result<Vec<String>, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        self.check_poison()?;
        let limit = i64::try_from(MAX_BRANCHES).unwrap_or(i64::MAX).saturating_add(1);
        let names: Vec<String> = self
            .store
            .read(|conn| {
                let mut st =
                    conn.prepare("SELECT DISTINCT branch FROM entries WHERE stream = ?1 ORDER BY branch LIMIT ?2")?;
                let rows = st.query_map((self.stream, limit), |r| r.get::<_, String>(0))?;
                rows.collect()
            })
            .map_err(|e| failed("read branch names", e))?;
        if names.len() > MAX_BRANCHES {
            return Err(JournalError::InputLimit(format!("more than {MAX_BRANCHES} branches")));
        }
        Ok(names)
    }

    /// Rebuilds the authoritative [`Branches`] table from every committed entry in append order,
    /// streaming rows with bounded header reads, verifying monotonic `seq`/`prev` linkage, every
    /// header, and every payload `events_commit` before folding branch events. Fails closed if
    /// any branch-authority entry (`journal.{create_branch,protect_branch,set_branch_coediting}@1`
    /// or `EventSource::{BusRoute,BusRelease}`) is missing its CAS payload blob.
    pub(crate) fn replay_branches(&self) -> Result<Branches, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        self.check_poison()?;
        let max_hdr = i64::try_from(MAX_HEADER_BYTES).unwrap_or(i64::MAX);
        type GuardedRow = (i64, String, String, String, String, Option<String>, Option<Vec<u8>>);
        self.store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT seq, hash, stream, branch, kind, prev_hash, \
                            CASE WHEN length(CAST(header AS BLOB)) <= ?1 THEN CAST(header AS BLOB) ELSE NULL END \
                     FROM entries ORDER BY seq",
                )?;
                let mut ref_st = conn.prepare(
                    "SELECT digest FROM entry_blobs WHERE entry_hash = ?1 AND role = ?2 ORDER BY digest LIMIT 2",
                )?;
                let mut branches = Branches::genesis(to_store(&GENESIS_PREV));
                let mut expected_seq: u64 = FIRST_SEQ;
                let mut expected_prev = GENESIS_PREV;
                let mut iter = st.query_map([max_hdr], |r| -> Result<GuardedRow, _> {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                })?;
                while let Some((seq, hash, row_stream, row_branch, row_kind, prev, maybe_hdr)) =
                    iter.next().transpose()?
                {
                    let Some(header_bytes) = maybe_hdr else {
                        return Ok(Err(JournalError::ChainInvalid(format!("entry {seq}: header over the size bound"))));
                    };
                    let row: TailRow = (seq, hash, row_stream, row_branch, row_kind, prev, header_bytes);
                    let header = match verify_stored_header(&row, self.stream) {
                        Ok(h) => h,
                        Err(e) => return Ok(Err(e)),
                    };
                    if header.seq != expected_seq {
                        return Ok(Err(JournalError::ChainInvalid(format!(
                            "entry {}: expected sequence {expected_seq}",
                            header.seq
                        ))));
                    }
                    if header.prev != expected_prev {
                        return Ok(Err(JournalError::ChainInvalid(format!(
                            "entry {}: prev does not link to expected hash",
                            header.seq
                        ))));
                    }
                    expected_prev = header.hash;
                    expected_seq = match expected_seq.checked_add(1) {
                        Some(n) => n,
                        None => return Ok(Err(JournalError::ChainInvalid("sequence numbers exhausted".into()))),
                    };
                    if let HeaderBody::Command(ref cmd) = header.body {
                        let payload_refs: Vec<String> = ref_st
                            .query_map([row.1.as_str(), ROLE_PAYLOAD], |r| r.get::<_, String>(0))?
                            .collect::<Result<_, _>>()?;
                        let allow_detached = !command_requires_branch_payload(cmd);
                        let loaded =
                            match load_verified_events(self.store.blobs(), &header, &payload_refs, allow_detached) {
                                Ok(v) => v,
                                Err(e) => return Ok(Err(e)),
                            };
                        if let Some(events) = loaded {
                            for (i, ev_val) in events.iter().enumerate() {
                                let CValue::Obj(o) = ev_val else { continue };
                                let Some(CValue::Str(ty)) = o.get("type") else { continue };
                                if !matches!(ty.as_str(), BRANCH_CREATED | BRANCH_PROTECTED | COEDITING_SET) {
                                    continue;
                                }
                                let Some(body) = o.get("body") else {
                                    return Ok(Err(JournalError::ChainInvalid(format!(
                                        "entry {} event {i}: missing body",
                                        header.seq
                                    ))));
                                };
                                if o.len() != 2 {
                                    return Ok(Err(JournalError::ChainInvalid(format!(
                                        "entry {} event {i}: branch event envelope must have only \"body\" and \"type\"",
                                        header.seq
                                    ))));
                                }
                                let origin = match EntryOrigin::of_event(&header, i) {
                                    Ok(o) => o,
                                    Err(e) => {
                                        return Ok(Err(JournalError::ChainInvalid(format!(
                                            "entry {} event {i}: {e}",
                                            header.seq
                                        ))));
                                    }
                                };
                                let be = match BranchEvent::from_parts(ty, body) {
                                    Ok(b) => b,
                                    Err(e) => {
                                        return Ok(Err(JournalError::ChainInvalid(format!(
                                            "entry {} event {i}: {e}",
                                            header.seq
                                        ))));
                                    }
                                };
                                if let Err(e) = branches.apply(&origin, &be) {
                                    return Ok(Err(JournalError::ChainInvalid(format!(
                                        "entry {} event {i}: {e}",
                                        header.seq
                                    ))));
                                }
                            }
                        }
                    }
                    if let Ok(bname) = BranchName::parse(&header.branch) {
                        if !header.body.says_who_works() && branches.get(bname.as_str()).is_some() {
                            if let Err(e) = branches.set_head(&bname, to_store(&header.hash)) {
                                return Ok(Err(JournalError::ChainInvalid(format!("entry {}: {e}", header.seq))));
                            }
                        }
                    }
                }
                Ok(Ok(branches))
            })
            .map_err(|e| failed("replay branches", e))?
    }

    /// Streams every committed entry in append order in constant memory, checking monotonic
    /// `seq` from [`FIRST_SEQ`], `prev` chain linkage from [`GENESIS_PREV`], exact canonical
    /// header verification, and full payload commitment verification for every committed field.
    pub(crate) fn for_each_verified_entry<E>(
        &self,
        visit: impl FnMut(VerifiedEntry) -> Result<(), E>,
    ) -> Result<Result<(), E>, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        self.check_poison()?;
        Journal::visit_verified_store(self.store, self.stream, visit)
    }

    /// Calls the hook at `p`: `false` means the hook refused.
    fn hook_refuses(&self, p: CrashPoint) -> bool {
        #[cfg(feature = "test-hooks")]
        {
            let hook = self.hook.and_then(|h| guard(h).clone());
            if let Some(h) = hook {
                return !h(p);
            }
        }
        #[cfg(not(feature = "test-hooks"))]
        let _ = p;
        false
    }

    /// Calls the hook at `p`; a refusal before the COMMIT is an injected `append_failed`.
    fn at(&self, p: CrashPoint) -> Result<(), JournalError> {
        if self.hook_refuses(p) && p.before_commit() {
            return Err(JournalError::AppendFailed(format!("injected fault at {}", p.as_str())));
        }
        Ok(())
    }

    /// Checks done before queueing: stream, blob list, and optional idempotency record.
    pub(crate) fn precheck(&self, body: &PendingBody) -> Result<(), JournalError> {
        if let Some(first) = body.opening() {
            if first.opening().is_some() {
                return Err(JournalError::Schema("an opening entry cannot have an opening entry".into()));
            }
            self.precheck(first)?;
        }
        let (blobs, idem) = match body {
            PendingBody::Record { req, idem, .. } => {
                if self.stream == ACCESS_LEDGER_STREAM {
                    return Err(JournalError::Schema(
                        "stream \"access_ledger\" accepts Access Ledger entries only; use append_ledger".into(),
                    ));
                }
                if req.draft.stream != self.stream {
                    return Err(JournalError::Schema(format!(
                        "draft.stream {:?} is not this journal's stream {:?}",
                        req.draft.stream, self.stream
                    )));
                }
                if let Some(idem) = idem {
                    if !matches!(req.draft.body, DraftBody::Command(_)) {
                        return Err(JournalError::Schema(format!(
                            "append_idempotent accepts command entries only, not {}",
                            req.draft.kind()
                        )));
                    }
                    check_idempotency_write(idem)?;
                }
                (req.blobs.as_slice(), idem.as_ref())
            }
            PendingBody::Ledger(req) => {
                if self.stream != ACCESS_LEDGER_STREAM {
                    return Err(JournalError::Schema(format!(
                        "append_ledger requires stream {:?}, journal is opened on {:?}",
                        ACCESS_LEDGER_STREAM, self.stream
                    )));
                }
                (req.blobs.as_slice(), None)
            }
        };
        let _ = idem;
        let count = blobs.len().saturating_add(sources_of(body).len());
        if count > MAX_BLOBS {
            return Err(JournalError::InputLimit(format!("{count} referenced blobs, at most {MAX_BLOBS}")));
        }
        let mut seen = BTreeSet::new();
        for d in blobs {
            if !seen.insert(d.0) {
                return Err(JournalError::Schema(format!("blob {d} is listed twice")));
            }
        }
        Ok(())
    }

    /// One transaction over a prefix of `rest`: the outcomes of the requests it took and how
    /// many it took (at least one). `Err` fails every request of `rest`; nothing of them is
    /// visible unless the error says the outcome is unknown.
    fn transaction(&self, rest: &[Pending]) -> Result<(Vec<(u64, Outcome)>, usize), JournalError> {
        self.check_poison()?;
        self.at(CrashPoint::BatchTaken)?;
        // The write lock is verified by `Txn::commit`, under the store's commit mutex.
        self.at(CrashPoint::LockVerified)?;
        // An older program must not take the new entry for damage.
        self.store.raise_layout().map_err(|e| not_saved("raise the layout version", e))?;
        let mut txn = self.store.transaction();
        self.at(CrashPoint::Begun)?;
        let mut tail = read_tail(self.store, self.stream)?;
        self.at(CrashPoint::TailRead)?;
        let mut outcomes = Vec::with_capacity(rest.len());
        let mut staged_bytes: usize = 0;
        let mut batch_idem: BTreeSet<(String, String)> = BTreeSet::new();
        for p in rest {
            if staged_bytes >= MAX_BATCH_BYTES {
                break;
            }
            if let Some(first) = p.body.opening() {
                // Two entries that stand or fall together have a transaction of their own: what
                // the first one staged can only be taken back with the whole of it.
                if !outcomes.is_empty() {
                    break;
                }
                let done = match self.one(&mut txn, tail.as_ref(), first, &mut batch_idem)? {
                    Ok((opened, _)) => self.one(&mut txn, Some(&opened), &p.body, &mut batch_idem)?,
                    Err(e) => Err(e),
                };
                outcomes.push((p.ticket, done.map(|(next, _)| next.hash)));
                break;
            }
            match self.one(&mut txn, tail.as_ref(), &p.body, &mut batch_idem)? {
                Ok((next, bytes)) => {
                    outcomes.push((p.ticket, Ok(next.hash)));
                    tail = Some(next);
                    staged_bytes = staged_bytes.saturating_add(bytes);
                }
                Err(e) => outcomes.push((p.ticket, Err(e))),
            }
        }
        let used = outcomes.len();
        self.at(CrashPoint::BatchBuilt)?;
        if !outcomes.iter().any(|(_, o)| o.is_ok()) {
            txn.abort();
            return Ok((outcomes, used));
        }
        self.at(CrashPoint::BeforeCommit)?;
        let committed = txn.commit();
        // A refusal at `Committed` simulates a COMMIT that wrote its frame and then reported
        // an error (test hook).
        let injected = self.hook_refuses(CrashPoint::Committed);
        let why = match committed {
            Ok(_) if !injected => return Ok((outcomes, used)),
            Ok(_) => "injected fault at committed".to_string(),
            Err(TxnError::Sqlite(e)) => e.to_string(),
            Err(e) => return Err(commit_error(e)),
        };
        // Outcome unknown: the batch may be durable. Poison until a reopen.
        self.poisoned.store(true, AtomicOrdering::SeqCst);
        Err(not_certain(why))
    }

    /// One request: checks, builds and stages it into `txn`. Outer `Err`: abort the
    /// transaction. Inner `Err`: this request is refused and staged nothing. On success the
    /// new tail and the bytes staged for it (payload, header and optional idempotency result).
    fn one(
        &self,
        txn: &mut Txn<'_>,
        tail: Option<&Tail>,
        body: &PendingBody,
        batch_idem: &mut BTreeSet<(String, String)>,
    ) -> Result<Result<(Tail, usize), JournalError>, JournalError> {
        let (expected_prev, entry_utc, blobs, idem) = match body {
            PendingBody::Record { req, idem, .. } => {
                (req.expected_prev, req.draft.time.utc.as_str(), req.blobs.as_slice(), idem.as_ref())
            }
            PendingBody::Ledger(req) => (req.expected_prev, req.draft.time.utc.as_str(), req.blobs.as_slice(), None),
        };
        let (seq, prev) = match tail {
            None => (FIRST_SEQ, GENESIS_PREV),
            Some(t) => match t.seq.checked_add(1) {
                Some(s) if s <= i64::MAX as u64 => (s, t.hash),
                _ => return Ok(Err(JournalError::AppendFailed("sequence numbers exhausted".into()))),
            },
        };
        if let Some(expected) = expected_prev {
            if expected != prev {
                return Ok(Err(JournalError::HeadMoved { expected, found: prev }));
            }
        }
        let Some(at) = utc_instant(entry_utc) else {
            return Ok(Err(JournalError::Schema(format!(
                "draft.time.utc {:?} is not a valid RFC 3339 UTC instant",
                entry_utc
            ))));
        };
        let now = self.clock.now();
        if too_far_ahead(at, now) {
            return Ok(Err(JournalError::TimeAhead { entry: entry_utc.to_string(), now_unix: now.as_secs() }));
        }
        if let Some(t) = tail {
            match utc_order(entry_utc, &t.utc) {
                None => return Ok(Err(JournalError::ChainInvalid(format!("tail time {:?} is not valid", t.utc)))),
                Some(Ordering::Less) => {
                    return Ok(Err(JournalError::TimeRegressed { head: t.utc.clone(), entry: entry_utc.to_string() }))
                }
                Some(_) => {}
            }
        }
        if let Err(e) = self.at(CrashPoint::HeadChecked) {
            return Ok(Err(e));
        }
        let (hash, stream_name, branch_name, kind_name, header, payload_value) = match body {
            PendingBody::Record { req, .. } => {
                let built = match &req.salts {
                    Some(s) => build(&req.draft, seq, prev, &mut s.clone()),
                    None => build(&req.draft, seq, prev, &mut OsSalts),
                };
                let entry = match built {
                    Ok(e) => e,
                    Err(e) => return Ok(Err(e.into())),
                };
                let header = match to_canonical_bytes(&entry.header.to_value()) {
                    Ok(h) => h,
                    Err(e) => return Ok(Err(JournalError::Schema(e.to_string()))),
                };
                let kind = entry.header.kind().as_str();
                (entry.header.hash, entry.header.stream, entry.header.branch, kind, header, entry.payload.to_value())
            }
            PendingBody::Ledger(req) => {
                if let Err(e) = validate_ledger_payload_value("ledger.args", &req.draft.args) {
                    return Ok(Err(e.into()));
                }
                if let Err(e) = validate_ledger_payload_value("ledger.result", &req.draft.result) {
                    return Ok(Err(e.into()));
                }
                let built = match &req.salts {
                    Some(s) => build_ledger(&req.draft, seq, prev, &mut s.clone()),
                    None => build_ledger(&req.draft, seq, prev, &mut OsSalts),
                };
                let built = match built {
                    Ok(e) => e,
                    Err(e) => return Ok(Err(e.into())),
                };
                let header = match to_canonical_bytes(&built.entry.to_value()) {
                    Ok(h) => h,
                    Err(e) => return Ok(Err(JournalError::Schema(e.to_string()))),
                };
                let payload_val = built.payload.to_value();
                if !value_depth_within(&payload_val, MAX_DEPTH) {
                    return Ok(Err(JournalError::Schema(format!(
                        "ledger payload nesting depth exceeds limit of {MAX_DEPTH}"
                    ))));
                }
                (built.entry.hash, built.entry.stream, built.entry.branch, ACCESS_LEDGER_KIND, header, payload_val)
            }
        };
        if header.len() > MAX_HEADER_BYTES {
            return Ok(Err(JournalError::InputLimit(format!(
                "header of {} bytes, at most {MAX_HEADER_BYTES}",
                header.len()
            ))));
        }
        if let Err(e) = self.at(CrashPoint::Built) {
            return Ok(Err(e));
        }
        // Present and sound now; `Txn::commit` checks again and flushes them.
        let sources = sources_of(body);
        for d in blobs.iter().chain(&sources) {
            match txn.check_blob(&to_store(d)) {
                Ok(()) => {}
                Err(TxnError::DanglingBlob(m) | TxnError::CorruptBlob(m)) => {
                    return Ok(Err(JournalError::MissingBlob(from_store(&m))))
                }
                Err(e) => return Ok(Err(failed(&format!("check blob {d}"), e))),
            }
        }
        if let Err(e) = self.at(CrashPoint::BlobsChecked) {
            return Ok(Err(e));
        }
        if let Some(idem) = idem {
            let pair = (branch_name.clone(), idem.key.clone());
            if batch_idem.contains(&pair) {
                return Ok(Err(JournalError::Schema(format!(
                    "idempotency key {:?} already staged on branch {:?} in this batch",
                    idem.key, branch_name
                ))));
            }
            let exists: bool = self
                .store
                .read(|conn| {
                    conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM idempotency WHERE branch = ?1 AND key = ?2)",
                        [branch_name.as_str(), idem.key.as_str()],
                        |r| r.get::<_, i64>(0),
                    )
                    .map(|n| n != 0)
                })
                .map_err(|e| failed("check idempotency", e))?;
            if exists {
                return Ok(Err(JournalError::Schema(format!(
                    "idempotency key {:?} already exists on branch {:?}",
                    idem.key, branch_name
                ))));
            }
        }
        let payload = match to_canonical_bytes(&payload_value) {
            Ok(p) => p,
            Err(e) => return Ok(Err(JournalError::Schema(e.to_string()))),
        };
        if payload.len() as u64 > CHUNK_SIZE {
            return Ok(Err(JournalError::InputLimit(format!(
                "payload of {} bytes, at most {CHUNK_SIZE}",
                payload.len()
            ))));
        }
        if let Err(e) = self.at(CrashPoint::PayloadEncoded) {
            return Ok(Err(e));
        }
        let payload_digest = match address_of(&payload) {
            Ok(Address::Blob(b)) => b.digest,
            Ok(Address::Object(_)) => {
                return Ok(Err(JournalError::AppendFailed("payload would be stored as a chunked object".into())))
            }
            Err(e) => return Ok(Err(failed("address payload", e))),
        };
        if let Err(e) = self.at(CrashPoint::PayloadPut) {
            return Ok(Err(e));
        }
        let stage = || -> Result<Staged, JournalError> {
            self.at(CrashPoint::SavepointOpened)?;
            let seq_i = i64::try_from(seq).map_err(|_| JournalError::AppendFailed("sequence out of range".into()))?;
            let entry_row = vec![
                ("seq", Value::Integer(seq_i)),
                ("hash", Value::Text(hash.to_string())),
                ("stream", Value::Text(stream_name.clone())),
                ("branch", Value::Text(branch_name.clone())),
                ("kind", Value::from(kind_name)),
                ("prev_hash", Value::Text(prev.to_string())),
                ("header", Value::Blob(header.clone())),
            ];
            self.at(CrashPoint::EntryInserted)?;
            let mut refs = Vec::with_capacity(blobs.len().saturating_add(1));
            refs.push((ROLE_PAYLOAD, payload_digest.as_str().to_string()));
            self.at(CrashPoint::PayloadRefInserted)?;
            refs.extend(blobs.iter().map(|d| (ROLE_REF, d.to_string())));
            refs.extend(sources.iter().map(|d| (ROLE_SOURCE, d.to_string())));
            self.at(CrashPoint::BlobRefsInserted)?;
            Ok(Staged { entry: entry_row, refs, hash: hash.to_string() })
        };
        let staged = match stage() {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        let idem_bytes = idem.and_then(|i| i.result_json.as_ref()).map_or(0, Vec::len);
        let bytes = payload.len().saturating_add(header.len()).saturating_add(idem_bytes);
        // Into the transaction: from here on the rows belong to the batch, and a fault aborts it.
        let put = txn.put_blob(payload).map_err(|e| not_saved("stage payload", e))?;
        if put.digest() != payload_digest {
            return Err(JournalError::AppendFailed("payload address changed while staging".into()));
        }
        txn.insert("entries", &staged.entry);
        for (role, digest) in staged.refs {
            txn.insert(
                "entry_blobs",
                &[
                    ("entry_hash", Value::Text(staged.hash.clone())),
                    ("role", Value::from(role)),
                    ("digest", Value::Text(digest)),
                ],
            );
        }
        // The head cache follows in the same transaction, so that no later question has to repair it: whoever
        // only reads a project leaves it as it is.
        txn.upsert(
            "heads",
            &[("branch", Value::Text(branch_name.clone()))],
            &[("entry_hash", Value::Text(staged.hash.clone()))],
        );
        if let Some(idem) = idem {
            let result_val = match &idem.result_json {
                Some(b) => Value::Blob(b.clone()),
                None => Value::Null,
            };
            txn.insert(
                "idempotency",
                &[
                    ("branch", Value::Text(branch_name.clone())),
                    ("key", Value::Text(idem.key.clone())),
                    ("args_digest", Value::Text(idem.args_digest.to_string())),
                    ("entry_hash", Value::Text(staged.hash.clone())),
                    ("result_digest", Value::Text(idem.result_digest.to_string())),
                    ("result_json", result_val),
                ],
            );
            batch_idem.insert((branch_name, idem.key.clone()));
        }
        self.at(CrashPoint::SavepointReleased)?;
        Ok(Ok((Tail { seq, hash, utc: entry_utc.to_string() }, bytes)))
    }
}

/// The files that the replay record of an entry names. Each gets a row of the role
/// [`ROLE_SOURCE`], without which a replay would not find it.
fn sources_of(body: &PendingBody) -> Vec<Digest> {
    match body {
        PendingBody::Record { req, .. } => match &req.draft.body {
            DraftBody::Command(crate::CommandDraft { replay: Some(record), .. }) => {
                record.blobs().into_iter().map(Digest).collect()
            }
            _ => Vec::new(),
        },
        PendingBody::Ledger(_) => Vec::new(),
    }
}

fn check_idempotency_write(idem: &IdempotencyWrite) -> Result<(), JournalError> {
    if idem.key.is_empty() {
        return Err(JournalError::Schema("idempotency key is empty".into()));
    }
    if idem.key.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(JournalError::InputLimit(format!(
            "idempotency key of {} bytes, at most {MAX_IDEMPOTENCY_KEY_BYTES}",
            idem.key.len()
        )));
    }
    match &idem.result_json {
        Some(bytes) => {
            if bytes.len() > MAX_IDEMPOTENCY_RESULT_BYTES {
                return Err(JournalError::InputLimit(format!(
                    "idempotency result_json of {} bytes, at most {MAX_IDEMPOTENCY_RESULT_BYTES}",
                    bytes.len()
                )));
            }
            let parsed = parse_with_limits(bytes, MAX_IDEMPOTENCY_RESULT_BYTES, MAX_DEPTH)
                .map_err(|e| JournalError::Schema(format!("idempotency result_json is not valid JSON: {e}")))?;
            if to_canonical_bytes(&parsed).ok().as_deref() != Some(bytes.as_slice()) {
                return Err(JournalError::Schema("idempotency result_json is not canonical RFC 8785".into()));
            }
            if digest_bytes(bytes) != idem.result_digest {
                return Err(JournalError::Schema("idempotency result_json does not match result_digest".into()));
            }
        }
        None => {
            if idem.result_digest != idempotency_no_result_digest() {
                return Err(JournalError::Schema(
                    "idempotency result_digest must equal idempotency_no_result_digest when result_json is None".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Whether a verified `command` header may carry security-critical branch-table events
/// (`journal.{create_branch,protect_branch,set_branch_coediting}@1` or `EventSource::BusRoute`
/// / `EventSource::BusRelease`), so its CAS payload blob MUST be present during
/// [`Core::replay_branches`] (fail closed on missing blob rather than skipping).
fn command_requires_branch_payload(c: &CommandHeader) -> bool {
    let is_branch_cmd = c.major == 1 && matches!(c.id.as_str(), CREATE_BRANCH | PROTECT_BRANCH | SET_BRANCH_COEDITING);
    let has_bus_branch_source = c
        .event_sources
        .as_deref()
        .is_some_and(|srcs| srcs.iter().any(|s| matches!(s, EventSource::BusRoute | EventSource::BusRelease)));
    is_branch_cmd || has_bus_branch_source
}

/// Parses and verifies a stored `entries` row against its canonical header bytes and columns.
fn verify_stored_header(row: &TailRow, stream: &str) -> Result<EntryHeader, JournalError> {
    let (seq, hash, row_stream, row_branch, row_kind, prev, header) = row;
    let bad = |why: String| JournalError::ChainInvalid(format!("entry {seq}: {why}"));
    let seq_u = u64::try_from(*seq).map_err(|_| bad("negative sequence".into()))?;
    if row_stream != stream {
        return Err(bad(format!("stream {row_stream:?}, expected {stream:?}")));
    }
    if header.len() > MAX_HEADER_BYTES {
        return Err(bad("header over the size bound".into()));
    }
    let value = parse_with_limits(header, MAX_HEADER_BYTES, MAX_DEPTH).map_err(|e| bad(format!("header: {e}")))?;
    if to_canonical_bytes(&value).ok().as_deref() != Some(header.as_slice()) {
        return Err(bad("header bytes are not canonical RFC 8785".into()));
    }
    let parsed = EntryHeader::from_value(&value).map_err(|e| match e {
        EntryError::Newer(_) => JournalError::Newer(e.to_string()),
        e => bad(format!("header: {e}")),
    })?;
    let column_hash = parse_digest(hash).ok_or_else(|| bad("hash column is not a digest".into()))?;
    if parsed.hash != column_hash {
        return Err(bad("hash column differs from header.hash".into()));
    }
    if parsed.seq != seq_u {
        return Err(bad("header.seq differs from the row".into()));
    }
    if parsed.stream != stream {
        return Err(bad("header.stream differs from the row".into()));
    }
    if parsed.branch != *row_branch {
        return Err(bad("branch column differs from header.branch".into()));
    }
    if parsed.kind().as_str() != row_kind.as_str() {
        return Err(bad("kind column differs from header.kind".into()));
    }
    if prev.as_deref().and_then(parse_digest) != Some(parsed.prev) {
        return Err(bad("prev_hash column differs from header.prev".into()));
    }
    Ok(parsed)
}

/// Loads a command entry's payload blob from `blobs`, verifies canonical JSON and the
/// header's `events_commit` opening + `event_sources` count, and returns its committed events.
/// When `allow_detached` is true, a missing payload blob returns `Ok(None)`; otherwise
/// `Err(JournalError::MissingBlob)`.
fn load_verified_events(
    blobs: &BlobStore,
    header: &EntryHeader,
    payload_refs: &[String],
    allow_detached: bool,
) -> Result<Option<Vec<CValue>>, JournalError> {
    let bad = |why: &str| JournalError::ChainInvalid(format!("entry {} payload: {why}", header.seq));
    let [ref digest_s] = payload_refs else {
        return Err(bad("expected exactly one payload blob reference"));
    };
    let payload_digest = parse_digest(digest_s).ok_or_else(|| bad("payload reference is not a digest"))?;
    let bytes = match blobs.read_object(&to_store(&payload_digest), CHUNK_SIZE) {
        Ok(b) => b,
        Err(CasError::NotFound(_)) if allow_detached => return Ok(None),
        Err(CasError::NotFound(_)) => return Err(JournalError::MissingBlob(payload_digest)),
        Err(CasError::Integrity(_)) => return Err(bad("payload blob failed integrity check")),
        Err(e) => return Err(failed("read payload blob", e)),
    };
    let max_payload = usize::try_from(CHUNK_SIZE).unwrap_or(usize::MAX);
    let value = parse_with_limits(&bytes, max_payload, MAX_DEPTH).map_err(|_| bad("malformed payload JSON"))?;
    if to_canonical_bytes(&value).ok().as_deref() != Some(bytes.as_slice()) {
        return Err(bad("payload bytes are not canonical RFC 8785"));
    }
    let CValue::Obj(mut obj) = value else {
        return Err(bad("payload is not an object"));
    };
    let Some(CValue::Obj(salts)) = obj.get("salts") else {
        return Err(bad("payload.salts is not an object"));
    };
    let salt_hex = match salts.get(Field::Events.as_str()) {
        Some(CValue::Str(s)) => s,
        _ => return Err(bad("payload.salts.events is not a string")),
    };
    let salt = Salt::from_hex(salt_hex).map_err(|_| bad("payload.salts.events is not a valid salt"))?;
    let events_val = obj.remove(Field::Events.as_str()).ok_or_else(|| bad("payload.events is missing"))?;
    verify_commitment(header, Field::Events, Some(&salt), Some(&events_val))
        .map_err(|_| bad("payload.events does not match header.command.events_commit"))?;
    let CValue::Arr(events) = events_val else {
        return Err(bad("payload.events is not an array"));
    };
    header
        .event_sources(events.len())
        .map_err(|_| bad("header.command.event_sources count disagrees with payload.events"))?;
    Ok(Some(events))
}

/// Loads an entry's payload blob from `blobs`, verifies canonical RFC 8785 bytes, exact key
/// sets, and every detachable commitment declared in `header` (fail closed on missing blob or
/// any mismatch), returning the verified [`EntryPayload`].
fn load_verified_payload(
    blobs: &BlobStore,
    header: &EntryHeader,
    payload_refs: &[String],
) -> Result<EntryPayload, JournalError> {
    let bad = |why: &str| JournalError::ChainInvalid(format!("entry {} payload: {why}", header.seq));
    let [ref digest_s] = payload_refs else {
        return Err(bad("expected exactly one payload blob reference"));
    };
    let payload_digest = parse_digest(digest_s).ok_or_else(|| bad("payload reference is not a digest"))?;
    let bytes = match blobs.read_object(&to_store(&payload_digest), CHUNK_SIZE) {
        Ok(b) => b,
        Err(CasError::NotFound(_)) => return Err(JournalError::MissingBlob(payload_digest)),
        Err(CasError::Integrity(_)) => return Err(bad("payload blob failed integrity check")),
        Err(e) => return Err(failed("read payload blob", e)),
    };
    let max_payload = usize::try_from(CHUNK_SIZE).unwrap_or(usize::MAX);
    let value = parse_with_limits(&bytes, max_payload, MAX_DEPTH).map_err(|_| bad("malformed payload JSON"))?;
    if to_canonical_bytes(&value).ok().as_deref() != Some(bytes.as_slice()) {
        return Err(bad("payload bytes are not canonical RFC 8785"));
    }
    let CValue::Obj(mut obj) = value else {
        return Err(bad("payload is not an object"));
    };
    let Some(CValue::Obj(mut salts_obj)) = obj.remove("salts") else {
        return Err(bad("payload.salts is not an object"));
    };
    let expected: Vec<Field> = Field::ALL.iter().copied().filter(|&f| header.commitment(f).is_some()).collect();
    if obj.len() != expected.len() || salts_obj.len() != expected.len() {
        return Err(bad("payload fields differ from the header's committed fields"));
    }
    let mut salts = BTreeMap::new();
    let mut values = BTreeMap::new();
    for field in expected {
        let key = field.as_str();
        let salt_hex = match salts_obj.remove(key) {
            Some(CValue::Str(s)) => s,
            _ => return Err(bad("payload salt is missing or not a string")),
        };
        let salt = Salt::from_hex(&salt_hex).map_err(|_| bad("payload salt is not a valid 32-hex salt"))?;
        let val = obj.remove(key).ok_or_else(|| bad("payload committed field is missing"))?;
        verify_commitment(header, field, Some(&salt), Some(&val))
            .map_err(|_| bad("payload field does not reproduce its header commitment"))?;
        salts.insert(field, salt);
        values.insert(field, val);
    }
    if !obj.is_empty() || !salts_obj.is_empty() {
        return Err(bad("payload contains unexpected fields"));
    }
    check_values(header, &values)?;
    Ok(EntryPayload { salts, values })
}

/// The form of the committed values of an entry.
fn check_values(header: &EntryHeader, values: &BTreeMap<Field, CValue>) -> Result<(), JournalError> {
    let bad = |why: &str| JournalError::ChainInvalid(format!("entry {} payload: {why}", header.seq));
    if matches!(header.body, HeaderBody::Command(_)) {
        match values.get(&Field::Events) {
            Some(CValue::Arr(events)) => {
                header
                    .event_sources(events.len())
                    .map_err(|_| bad("header.command.event_sources count disagrees with payload.events"))?;
            }
            _ => return Err(bad("command payload.events is not an array")),
        }
    }
    if let Some(record) = values.get(&Field::Replay) {
        crate::ReplayRecord::from_value(record).map_err(|_| bad("payload.replay is not a replay record"))?;
    }
    Ok(())
}

/// Refuses a stream name that is not a lowercase identifier (`schema`).
pub(crate) fn check_stream_name(stream: &str) -> Result<(), JournalError> {
    if !is_ident(stream) {
        return Err(JournalError::Schema(format!("stream {stream:?} is not a lowercase identifier")));
    }
    Ok(())
}

/// The chain checks of [`Journal::open`] on an opened store: sequences 1..n without gaps,
/// one stream, every `prev_hash` linking to the `hash` below it, and a tail that verifies.
pub(crate) fn check_chain(store: &Store, stream: &str) -> Result<(), JournalError> {
    let (count, min, max, others) = store
        .read(|conn| {
            let (count, min, max): (i64, i64, i64) = conn.query_row(
                "SELECT count(*), coalesce(min(seq), 0), coalesce(max(seq), 0) FROM entries",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let others: i64 =
                conn.query_row("SELECT count(*) FROM entries WHERE stream <> ?1", [stream], |r| r.get(0))?;
            Ok((count, min, max, others))
        })
        .map_err(|e| failed("read chain", e))?;
    if count != max || (count > 0 && min != 1) {
        return Err(JournalError::ChainInvalid(format!(
            "sequences are not 1..{count} without gaps (min {min}, max {max})"
        )));
    }
    if others != 0 {
        return Err(JournalError::ChainInvalid(format!(
            "the database holds {others} entries of another stream than {stream:?}"
        )));
    }
    walk_chain(store)?;
    read_tail(store, stream)?;
    Ok(())
}

/// A commit error whose outcome is known: the transaction rolled back, nothing is visible.
fn commit_error(e: TxnError) -> JournalError {
    match e {
        // A referenced blob vanished or went bad between the request's check and the commit.
        TxnError::DanglingBlob(d) | TxnError::CorruptBlob(d) => JournalError::MissingBlob(from_store(&d)),
        TxnError::AppendOnly => JournalError::AppendFailed("commit: refused as append_only (row exists)".into()),
        other => not_saved("commit", other),
    }
}

impl Append for Journal {
    fn append(&self, req: AppendRequest) -> Result<EntryHash, JournalError> {
        Journal::append(self, req)
    }

    fn tail(&self) -> Result<Option<Tail>, JournalError> {
        Journal::tail(self)
    }
}

/// Walks the `prev_hash` and `hash` columns of the whole chain once, in sequence order,
/// without re-hashing: sequence 1 links to [`GENESIS_PREV`], every later row to the row
/// below it. A fork at any depth is `chain_invalid`. Streams the rows: constant memory.
fn walk_chain(store: &Store) -> Result<(), JournalError> {
    store
        .read(|conn| {
            let mut st = conn.prepare("SELECT seq, hash, prev_hash FROM entries ORDER BY seq")?;
            let mut rows = st.query([])?;
            let mut want_seq: i64 = 1;
            let mut below = GENESIS_PREV;
            while let Some(r) = rows.next()? {
                let seq: i64 = r.get(0)?;
                let hash: String = r.get(1)?;
                let prev: Option<String> = r.get(2)?;
                let bad = |why: String| Err(JournalError::ChainInvalid(format!("entry {seq}: {why}")));
                if seq != want_seq {
                    return Ok(bad(format!("expected sequence {want_seq}")));
                }
                let Some(prev) = prev.as_deref().and_then(parse_digest) else {
                    return Ok(bad("prev_hash column is not a digest".into()));
                };
                if prev != below {
                    return Ok(if seq == 1 {
                        bad("prev_hash is not the genesis prev".into())
                    } else {
                        bad(format!("prev_hash does not link to the hash of entry {}", seq - 1))
                    });
                }
                let Some(hash) = parse_digest(&hash) else {
                    return Ok(bad("hash column is not a digest".into()));
                };
                below = hash;
                want_seq = match want_seq.checked_add(1) {
                    Some(n) => n,
                    None => return Ok(bad("sequence numbers exhausted".into())),
                };
            }
            Ok(Ok(()))
        })
        .map_err(|e| failed("walk chain", e))?
}

/// The tail row: `seq, hash, stream, branch, kind, prev_hash, header`.
type TailRow = (i64, String, String, String, String, Option<String>, Vec<u8>);

/// Reads and verifies the chain tail: the row's columns against its header, the header's
/// hash, the genesis rule, the link to the entry below, and the stream.
pub(crate) fn read_tail(store: &Store, stream: &str) -> Result<Option<Tail>, JournalError> {
    let read = store
        .read(|conn| {
            let mut st = conn.prepare(
                "SELECT seq, hash, stream, branch, kind, prev_hash, header FROM entries ORDER BY seq DESC LIMIT 1",
            )?;
            let mut rows = st.query_map([], |r| -> Result<TailRow, _> {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
            })?;
            let Some(row) = rows.next().transpose()? else { return Ok(None) };
            // The stored entry just below the tail (one indexed lookup), for the fork check.
            let below: Option<String> = if row.0 > 1 {
                let mut below_st = conn.prepare("SELECT hash FROM entries WHERE seq = ?1")?;
                let mut found = below_st.query_map([row.0 - 1], |r| r.get::<_, String>(0))?;
                found.next().transpose()?
            } else {
                None
            };
            Ok(Some((row, below)))
        })
        .map_err(|e| failed("read tail", e))?;
    let Some(((seq, hash, row_stream, row_branch, row_kind, prev, header), below)) = read else { return Ok(None) };
    let bad = |why: String| JournalError::ChainInvalid(format!("tail entry {seq}: {why}"));
    let seq_u = u64::try_from(seq).map_err(|_| bad("negative sequence".into()))?;
    if row_stream != stream {
        return Err(bad(format!("stream {row_stream:?}, expected {stream:?}")));
    }
    if header.len() > MAX_HEADER_BYTES {
        return Err(bad("header over the size bound".into()));
    }
    let value = parse_with_limits(&header, MAX_HEADER_BYTES, MAX_DEPTH).map_err(|e| bad(format!("header: {e}")))?;
    let recomputed = if stream == ACCESS_LEDGER_STREAM {
        verify_ledger_entry_value(&value).map_err(|e| bad(format!("header: {e}")))?
    } else {
        verify_header_value(&value).map_err(|e| match e {
            EntryError::Newer(_) => JournalError::Newer(e.to_string()),
            e => bad(format!("header: {e}")),
        })?
    };
    let column_hash = parse_digest(&hash).ok_or_else(|| bad("hash column is not a digest".into()))?;
    if recomputed != column_hash {
        return Err(bad("hash column differs from the header hash".into()));
    }
    let CValue::Obj(o) = &value else { return Err(bad("header is not an object".into())) };
    let text = |k: &str| match o.get(k) {
        Some(CValue::Str(s)) => Ok(s.clone()),
        _ => Err(bad(format!("header.{k} is not a string"))),
    };
    if text("seq")? != seq_u.to_string() {
        return Err(bad("header.seq differs from the row".into()));
    }
    if text("stream")? != stream {
        return Err(bad("header.stream differs from the row".into()));
    }
    if text("branch")? != row_branch {
        return Err(bad("branch column differs from header.branch".into()));
    }
    if text("kind")? != row_kind {
        return Err(bad("kind column differs from header.kind".into()));
    }
    let header_prev = parse_digest(&text("prev")?).ok_or_else(|| bad("header.prev is not a digest".into()))?;
    if prev.as_deref().and_then(parse_digest) != Some(header_prev) {
        return Err(bad("prev_hash column differs from header.prev".into()));
    }
    if (seq_u == FIRST_SEQ) != (header_prev == GENESIS_PREV) {
        return Err(bad("a zero prev must be exactly at sequence 1".into()));
    }
    if seq_u > FIRST_SEQ && below.as_deref().and_then(parse_digest) != Some(header_prev) {
        return Err(bad(format!("prev does not link to the stored entry {}", seq - 1)));
    }
    let utc = match o.get("time") {
        Some(CValue::Obj(t)) => match t.get("utc") {
            Some(CValue::Str(s)) => s.clone(),
            _ => return Err(bad("header.time.utc is not a string".into())),
        },
        _ => return Err(bad("header.time is not an object".into())),
    };
    Ok(Some(Tail { seq: seq_u, hash: column_hash, utc }))
}
