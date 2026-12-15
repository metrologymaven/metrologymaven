//! Durable chained Access Ledger stream and checkpoint head provider (feature `store`).
//!
//! [`AccessLedger`] wraps [`Journal`] opened exclusively on [`ACCESS_LEDGER_STREAM`]
//! (`"access_ledger"`), routing every append through the exact same queue, group-commit
//! batching, store lock, `fid_store::Txn`, WAL + `synchronous=FULL` + `fullfsync=ON`,
//! append-only triggers, `expected_prev`, UTC time-order/time-ahead checks, CAS payload
//! blob staging, `CrashPoint` hooks and poison semantics as the Record Journal
//! (`REQ-CORE.JRN.STREAM.LEDGER-004`).
//!
//! [`AccessLedger`] implements [`LedgerHeadProvider`] so a Record Journal with
//! [`Journal::attach_ledger`] automatically anchors the ledger's verified `(seq, head)` into
//! every Record Journal checkpoint (`REQ-CORE.JRN.STREAM.LEDGER-005`, `AC-3`), failing closed
//! whenever the ledger is poisoned or corrupt. No rewrite, delete or compaction operation is
//! exposed (`REQ-CORE.JRN.STREAM-007`).

use super::{LedgerDraft, RecordedLedgerSalts, ACCESS_LEDGER_STREAM};
#[cfg(feature = "test-hooks")]
use crate::append::FaultHook;
use crate::append::{Clock, Durability, EntryHash, Journal, JournalError, JournalRef, SystemClock, Tail};
use crate::checkpoint::LedgerHead;
use crate::verify::{ListPage, ListQuery, ReadError, VerifyOptions, VerifyReport};
use fid_canon::Digest;
use fid_store::cas::BlobStore;
use fid_store::{Locked, ProjectLocation, Store};
use std::sync::Arc;

/// Supplies the current verified `(seq, head)` of an Access Ledger for inclusion in Record
/// Journal checkpoints (`REQ-CORE.JRN.STREAM.LEDGER-005`).
///
/// Implementations must fail closed if the ledger is poisoned or its tail does not verify,
/// and return `Ok(None)` only when the ledger is sound and empty (`seq == 0`).
pub trait LedgerHeadProvider: Send + Sync {
    /// Returns the verified Access Ledger head, or `None` if the ledger has no entries.
    fn ledger_head(&self) -> Result<Option<LedgerHead>, JournalError>;
}

/// One Access Ledger append: the draft, optional referenced blobs, optional `expected_prev`
/// concurrency guard, and optional recorded salts for deterministic replay.
#[derive(Debug, Clone, PartialEq)]
pub struct LedgerAppendRequest {
    pub draft: LedgerDraft,
    /// Digests of blobs referenced by this entry (for example an egress artifact); each must
    /// already be in the ledger store's blob store.
    pub blobs: Vec<Digest>,
    /// If set, append only if the ledger tail hash equals this (`GENESIS_PREV` for an empty
    /// ledger); otherwise `head_moved`.
    pub expected_prev: Option<Digest>,
    /// Recorded salts (replay); `None` draws fresh salts from the OS CSPRNG.
    pub salts: Option<RecordedLedgerSalts>,
}

impl LedgerAppendRequest {
    /// A request with no referenced blobs, no `expected_prev` guard and fresh OS salts.
    pub fn new(draft: LedgerDraft) -> Self {
        LedgerAppendRequest { draft, blobs: Vec::new(), expected_prev: None, salts: None }
    }
}

/// An owned, durable, hash-chained Access Ledger (`stream = "access_ledger"`).
///
/// Backed by [`Journal`] opened on [`ACCESS_LEDGER_STREAM`] so every append, durability
/// guarantee, chain walk, and verification rule is shared with the Record Journal.
/// `Send + Sync`: share behind an `Arc` and attach to a Record Journal via
/// [`Journal::attach_ledger`].
#[derive(Debug)]
pub struct AccessLedger {
    journal: Journal,
}

impl AccessLedger {
    /// Opens an Access Ledger in `location` with the system clock, taking ownership of `lock`.
    pub fn open(location: ProjectLocation, lock: Locked) -> Result<Self, JournalError> {
        AccessLedger::open_with_clock(location, lock, Arc::new(SystemClock))
    }

    /// [`AccessLedger::open`] with an injected host clock for the time-ahead rule.
    pub fn open_with_clock(
        location: ProjectLocation,
        lock: Locked,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, JournalError> {
        let journal = Journal::open_with_clock(location, lock, ACCESS_LEDGER_STREAM, clock)?;
        Ok(AccessLedger { journal })
    }

    /// Opens an Access Ledger on a lent [`Store`] with the system clock (same single-writer
    /// claim and chain checks as [`Journal::on_store`]).
    pub fn on_store<'s>(store: &'s Store) -> Result<AccessLedgerRef<'s>, JournalError> {
        AccessLedger::on_store_with_clock(store, Arc::new(SystemClock))
    }

    /// [`AccessLedger::on_store`] with an injected host clock.
    pub fn on_store_with_clock<'s>(
        store: &'s Store,
        clock: Arc<dyn Clock>,
    ) -> Result<AccessLedgerRef<'s>, JournalError> {
        let journal = Journal::on_store_with_clock(store, ACCESS_LEDGER_STREAM, clock)?;
        Ok(AccessLedgerRef { journal })
    }

    /// Always [`ACCESS_LEDGER_STREAM`] (`"access_ledger"`).
    pub fn stream(&self) -> &str {
        self.journal.stream()
    }

    /// The ledger store's location.
    pub fn location(&self) -> &ProjectLocation {
        self.journal.location()
    }

    /// The ledger store's content-addressed blob store.
    pub fn blobs(&self) -> &BlobStore {
        self.journal.blobs()
    }

    /// The SQLite durability pragmas as reported back by the underlying connection.
    pub fn durability(&self) -> Result<Durability, JournalError> {
        self.journal.durability()
    }

    /// True once a COMMIT failed with an unknown outcome; only reopening clears it.
    pub fn is_poisoned(&self) -> bool {
        self.journal.is_poisoned()
    }

    /// Installs (or removes) the fault hook called at every `CrashPoint`.
    #[cfg(feature = "test-hooks")]
    pub fn set_fault_hook(&self, hook: Option<FaultHook>) {
        self.journal.set_fault_hook(hook);
    }

    /// Appends one Access Ledger entry through the shared chained append engine and returns
    /// its hash once durable (`REQ-CORE.JRN.STREAM.LEDGER-004`).
    pub fn append(&self, req: LedgerAppendRequest) -> Result<EntryHash, JournalError> {
        self.journal.append_ledger(req)
    }

    /// The verified chain tail (`None` when the ledger is empty).
    pub fn tail(&self) -> Result<Option<Tail>, JournalError> {
        self.journal.tail()
    }

    /// The verified `(seq, head)` for anchoring in a Record Journal checkpoint (`None` when
    /// empty). Fails closed if the ledger is poisoned or corrupt.
    pub fn ledger_head(&self) -> Result<Option<LedgerHead>, JournalError> {
        self.journal.ledger_head()
    }

    /// `journal.verify_chain@1` over this Access Ledger stream (`AC-2`).
    pub fn verify_chain(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        self.journal.verify_chain(opts)
    }

    /// `journal.list_entries@1` over this Access Ledger stream.
    pub fn list_entries(&self, q: &ListQuery) -> Result<ListPage, ReadError> {
        self.journal.list_entries(q)
    }

    /// Read-only access to the underlying [`Journal`] opened on `"access_ledger"`.
    pub fn journal(&self) -> &Journal {
        &self.journal
    }
}

impl LedgerHeadProvider for AccessLedger {
    fn ledger_head(&self) -> Result<Option<LedgerHead>, JournalError> {
        AccessLedger::ledger_head(self)
    }
}

/// An Access Ledger opened on a borrowed [`Store`], holding its exclusive append claim.
#[derive(Debug)]
pub struct AccessLedgerRef<'s> {
    journal: JournalRef<'s>,
}

impl<'s> AccessLedgerRef<'s> {
    /// Always [`ACCESS_LEDGER_STREAM`] (`"access_ledger"`).
    pub fn stream(&self) -> &str {
        self.journal.stream()
    }

    /// The lent store.
    pub fn store(&self) -> &'s Store {
        self.journal.store()
    }

    /// The store's blob store.
    pub fn blobs(&self) -> &'s BlobStore {
        self.journal.blobs()
    }

    /// True once a COMMIT failed with an unknown outcome.
    pub fn is_poisoned(&self) -> bool {
        self.journal.is_poisoned()
    }

    /// Installs (or removes) the fault hook called at the `CrashPoint`s inside the transaction.
    #[cfg(feature = "test-hooks")]
    pub fn set_fault_hook(&self, hook: Option<FaultHook>) {
        self.journal.set_fault_hook(hook);
    }

    /// Appends one Access Ledger entry in its own durable transaction.
    pub fn append(&self, req: LedgerAppendRequest) -> Result<EntryHash, JournalError> {
        self.journal.append_ledger(req)
    }

    /// The verified chain tail (`None` when empty).
    pub fn tail(&self) -> Result<Option<Tail>, JournalError> {
        self.journal.tail()
    }

    /// The verified `(seq, head)` of the borrowed ledger (`None` when empty).
    pub fn ledger_head(&self) -> Result<Option<LedgerHead>, JournalError> {
        self.journal.ledger_head()
    }

    /// `journal.verify_chain@1` over this lent Access Ledger stream.
    pub fn verify(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        self.journal.verify(opts)
    }
}
