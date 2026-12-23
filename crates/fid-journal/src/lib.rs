//! The semantic journal of Metrology Maven (spec node `CORE.JRN`): an append-only,
//! hash-chained record of commands (CONSTITUTION §6). Modules land one spec leaf at a
//! time; see `spec/core/jrn/`.
//!
//! Feature `store` adds module `append` (`CORE.JRN.CHAIN.APPEND`), which writes through
//! `fid-store` (on an owned project with `Journal::open`, or on a lent `fid_store::Store` with
//! `Journal::on_store`, which returns a `JournalRef`), and the head cache and checkpoint table of module `checkpoint`
//! (`CORE.JRN.CHAIN.CKPT`); without it the crate is the storage-free entry model plus the
//! checkpoint record and its verifier.
//!
//! Module `branch` (`CORE.JRN.BR.NAME`) is the branch table: name rules, the branch events and
//! their projection, and the planners of `journal.create_branch@1`, `journal.list_branches@1`,
//! `journal.protect_branch@1` and `journal.set_branch_coediting@1`; with feature `store` it
//! also declares those commands. The bus handlers are in `fid-journal-cmd`.
//!
//! Module `verify` (`CORE.JRN.CHAIN.VERIFY`) verifies the hash chain, blobs and checkpoints of
//! stored rows and lists entry headers; with feature `store` it reads them from the project
//! database and declares `journal.verify_chain@1` and `journal.list_entries@1`.
//!
//! Module `diff` (`CORE.JRN.BR.DIFF`) diffs two branches entity by entity from verified entry
//! headers (`journal.diff_branch@1`); with feature `store` it reads them from the project
//! database and declares the command. The bus handler is in `fid-journal-cmd`.
//!
//! Module `promote` (`CORE.JRN.BR.PROMO`) adopts the work of one branch into another: the planner and the
//! origin-bound fold of `journal.promote_branch@1`, `journal.promote_protected_branch@1` and
//! `journal.request_promote_branch@1`, the `Rebaser` and `AssertionCheck` traits, and with
//! feature `store` the three definitions. The bus handlers are in `fid-journal-cmd`.
//!
//! Module `supersede` (`CORE.JRN.UNDO.SUPER`) is the supersession of released records: the
//! planner and the origin-bound fold of `journal.supersede_record@1` (the released-record and
//! `superseded_by` indexes), and with feature `store` its definition. The bus handler is in
//! `fid-journal-cmd`.
//!
//! Module `stream` (`CORE.JRN.STREAM.ALOG`) routes completed calls to their stream and writes
//! the P0 Activity Log; with feature `store` it also declares the Activity Log settings.
//!
//! Module `ledger` (`CORE.JRN.STREAM.LEDGER`) defines the Access Ledger entry format
//! (`schema/access-ledger-entry.schema.json`), the per-tenant HMAC-SHA-256 [`Pseudonymiser`]
//! (`D-062`), untrusted self-asserted client bounds (C6), raw external identity rejection,
//! and with feature `store` the chained [`AccessLedger`] stream and [`LedgerHeadProvider`]
//! checkpoint anchoring.

#[cfg(feature = "store")]
pub mod append;
pub mod branch;
pub mod checkpoint;
pub mod diff;
pub mod entry;
pub mod ledger;
pub mod promote;
#[cfg(feature = "store")]
pub mod replay;
pub mod stream;
pub mod supersede;
pub mod undo;
pub mod verify;

#[cfg(feature = "store")]
pub use checkpoint::{BranchHead, HeadsRebuilt, StoredCheckpoint};
pub use checkpoint::{Checkpoint, CheckpointError, Coverage, LedgerHead, Link, Verified};
pub use verify::{
    check_heads, list_rows, plan_list, resolve_start, verify_rows, Anchor, BlobSource, BlobState, Checked,
    CheckpointRow, Failure, FailureKind, ListPage, ListPlan, ListQuery, ListedEntry, ReadError, Start, StoredEntry,
    TrustedHead, VerifyOptions, VerifyReport,
};
#[cfg(feature = "store")]
pub use verify::{command_defs, list_store, verify_store};

#[cfg(feature = "test-hooks")]
pub use append::FaultHook;
#[cfg(feature = "store")]
pub use append::{
    idempotency_no_result_digest, replay_branches_store, utc_instant, utc_order, Append, AppendRequest, Clock,
    CrashPoint, Durability, EntryHash, IdempotencyRecord, IdempotencyWrite, Journal, JournalError, JournalRef,
    RecordedCall, SystemClock, Tail, VerifiedEntry, MAX_AHEAD_SECS, MAX_BATCH, MAX_BATCH_BYTES, MAX_BLOBS,
    MAX_HEADER_BYTES, MAX_IDEMPOTENCY_KEY_BYTES, MAX_IDEMPOTENCY_RESULT_BYTES, MAX_QUEUE, ROLE_PAYLOAD, ROLE_REF,
    ROLE_SOURCE, SYNCHRONOUS_FULL,
};

pub use entry::{
    build, commitment, parse_digest, same_attested_kernel, session_start, validate_header_value, verify_commitment,
    verify_header_value, AiAssistance, CommandDraft, CommandHeader, CommitError, ConfirmMethod, DraftBody, Entry,
    EntryDraft, EntryError, EntryHeader, EntryKind, EntryPayload, EntryTime, EventSource, Field, HeadMove, HeaderBody,
    KernelAttestation, KernelState, Manifests, ObjectShape, ObservedInput, OsSalts, OutputDigest, OutputValue,
    PrincipalCommit, PrincipalDraft, PrincipalKind, Promoted, RecordedSalts, ReplayRecord, Salt, SaltSource,
    SessionInfo, TaggedDigest, UpgradeDraft, UpgradeHeader, ALGORITHM_PATTERN, BODY_KEYS, BRANCH_PATTERN,
    COMMAND_ID_PATTERN, DIGEST_PATTERN, FIRST_SEQ, GENESIS_PREV, HEADER_SHAPE, IDENT_PATTERN, NO_KERNEL_MANIFEST,
    R1_RESULT_TAG, SALT_BYTES, SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5, SCHEMA_V6, SCHEMA_VERSION,
    SEQ_PATTERN, SHAPES, TOMBSTONE, U64_PATTERN, UTC_PATTERN,
};

pub use ledger::{
    build_ledger, validate_ledger_entry_value, validate_ledger_payload_value, validate_reason_text,
    verify_ledger_commitment, verify_ledger_entry_value, BuiltLedgerEntry, EgressRecord, LedgerDecision, LedgerDraft,
    LedgerEntry, LedgerError, LedgerField, LedgerPayload, LedgerSaltSource, Pseudonym, Pseudonymiser,
    RecordedLedgerSalts, SelfAsserted, TenantKey, Untrusted, ACCESS_LEDGER_KIND, ACCESS_LEDGER_STREAM,
    COMMAND_REF_PATTERN, LEDGER_SCHEMA_VERSION, LEDGER_SHAPES, MAX_CLIENT_FIELD_BYTES, MAX_LEDGER_VALUE_DEPTH,
    MAX_TENANT_KEY_BYTES, MIN_TENANT_KEY_BYTES, PSEUDONYM_PATTERN, PSEUDONYM_PREFIX, TOOL_PATTERN, TRACE_ID_PATTERN,
};
#[cfg(feature = "store")]
pub use ledger::{AccessLedger, AccessLedgerRef, LedgerAppendRequest, LedgerHeadProvider};
