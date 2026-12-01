//! Idempotency records, written in the same transaction as the entry they refer to. Spec
//! node `CORE.BUS.ROUTE` (REQ-006 to REQ-008); the bus reaches the project database only
//! through this crate (`CORE.BUS` Interfaces: "`CORE.STO` via JRN only").
//!
//! A keyed append ([`Journal::append_keyed`]) is [`Journal::append`] plus one record. The
//! entry itself is the same with or without a key: nothing of the record is in its header or
//! payload, so no reader of entries (verification, replay, the folds) sees a difference.
//!
//! - **The record** ([`IdempotencyRecord`]: branch, key, the digest of the call's arguments
//!   and the original reply, RFC 8785 bytes) is put into the blob store as one plain blob and
//!   referenced from the entry with role [`super::ROLE_REF`], like any blob an entry
//!   references, so `journal.verify_chain@1` checks it with the others and a project copy
//!   carries it.
//! - **Two `idempotency` rows** (schema v1: `key`, `entry_hash`), both naming the entry. The
//!   key row's `key` column holds the branch name, one space and the idempotency key
//!   ([`row_key`]); the table's primary key therefore enforces "one entry per branch and
//!   key". The record row's holds the same text, one more space and the record's digest
//!   ([`record_row_key`]), which is how the record blob is found from the key alone. Neither
//!   a branch name, a key nor a digest holds a space, so each column value has one reading,
//!   and the record rows of a branch and key are exactly the keys in the half-open range
//!   from `"<branch> <key> "` to `"<branch> <key>!"`.
//!
//! Entry, payload, record blob, blob reference and both rows are staged into one
//! [`fid_store::Txn`], so after a crash or a failed append either all of them are visible or
//! none (REQ-008). A key already recorded on the branch, in the database or earlier in the
//! same batch, refuses the request before anything of it is staged (`schema`); the bus looks
//! the key up under the branch's writer ticket first, so this only fires for a caller that
//! skipped the lookup.
//!
//! The `idempotency` table is one of the store's mutable tables and is not part of the hash
//! chain: [`Journal::idempotent`] therefore checks that a key row, its record row, the entry
//! they name and the record belong together (`chain_invalid` otherwise) and never answers
//! from a row alone. The table can be rebuilt from the entries and their referenced blobs: a
//! referenced blob that reads as a record of the entry's branch gives both rows.
//!
//! Records are never updated or deleted: `fid-store` offers no delete, and a branch, once
//! created, stays (`CORE.JRN.BR.NAME`), so a record is kept for as long as its branch exists.
//! If the record blob is removed from the blob store (detached together with the entry's
//! payload), the rows still name the entry and [`KeyedEntry::record`] is `None`: a retry can
//! then be told that the key is used, but not what it was used for.

use super::{failed, from_store, guard, to_store, Core, Journal, JournalError};
use crate::branch::{BranchName, NAME_PATTERN};
use crate::entry::{parse_digest, DraftBody, EntryDraft};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue, Digest, MAX_DEPTH};
use fid_store::cas::{CasError, CHUNK_SIZE};
use std::collections::BTreeMap;
use std::fmt;

/// `format` of an idempotency record.
pub const IDEMPOTENCY_FORMAT: &str = "fid-idempotency/1";
/// JSON Schema pattern of an idempotency key.
pub const IDEMPOTENCY_KEY_PATTERN: &str = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";
/// Longest idempotency key, in bytes.
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
/// Largest canonical record, in bytes: one plain blob, the bound of an entry payload.
pub const MAX_RECORD_BYTES: u64 = CHUNK_SIZE;

/// A checked idempotency key ([`IDEMPOTENCY_KEY_PATTERN`]): 1 to 128 ASCII letters, digits
/// and `. _ : -`, starting with a letter or digit. A UUID in its hyphenated form is one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// Checks `s` against the grammar; `schema` otherwise.
    pub fn parse(s: &str) -> Result<IdempotencyKey, JournalError> {
        let b = s.as_bytes();
        let first = b.first().is_some_and(u8::is_ascii_alphanumeric);
        let rest = b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'));
        if !first || !rest || b.len() > MAX_IDEMPOTENCY_KEY_BYTES {
            let shown: String = s.chars().take(64).collect();
            return Err(JournalError::Schema(format!(
                "idempotency key {shown:?} does not match {IDEMPOTENCY_KEY_PATTERN}"
            )));
        }
        Ok(IdempotencyKey(s.to_string()))
    }

    /// The key text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The `key` column of the key row of `(branch, key)`: the branch name, one space, the key.
/// A branch name ([`NAME_PATTERN`]) and a key ([`IDEMPOTENCY_KEY_PATTERN`]) hold no space, so
/// the pair is read back unambiguously.
pub fn row_key(branch: &BranchName, key: &IdempotencyKey) -> String {
    format!("{} {}", branch.as_str(), key.as_str())
}

/// The `key` column of the record row of `(branch, key)`: [`row_key`], one space and the
/// digest of the record blob (`sha256:` and 64 hex digits).
pub fn record_row_key(branch: &BranchName, key: &IdempotencyKey, record: &Digest) -> String {
    format!("{} {record}", row_key(branch, key))
}

/// The half-open range `[from, to)` of `key` column values that are record rows of
/// `(branch, key)`: every text starting with [`row_key`] and one space. `!` is the character
/// after the space, and no row of another pair lies in the range, because a key holds no
/// space.
fn record_row_range(branch: &BranchName, key: &IdempotencyKey) -> (String, String) {
    let base = row_key(branch, key);
    (format!("{base} "), format!("{base}!"))
}

/// The record of one keyed commit.
#[derive(Debug, Clone, PartialEq)]
pub struct IdempotencyRecord {
    /// The branch the entry is on.
    pub branch: BranchName,
    pub key: IdempotencyKey,
    /// The digest of the call's arguments, as the bus defines it (`CORE.BUS.ROUTE`).
    pub args_digest: Digest,
    /// The reply the call was answered with, as the bus encodes it.
    pub reply: CValue,
}

fn schema(why: impl Into<String>) -> JournalError {
    JournalError::Schema(why.into())
}

fn too_large(bytes: usize) -> JournalError {
    JournalError::InputLimit(format!("idempotency record of {bytes} bytes, at most {MAX_RECORD_BYTES}"))
}

impl IdempotencyRecord {
    /// `{"args_digest", "branch", "format", "key", "reply"}`.
    pub fn to_value(&self) -> CValue {
        let s = |v: &str| CValue::Str(v.to_string());
        CValue::Obj(BTreeMap::from([
            ("args_digest".to_string(), s(&self.args_digest.to_string())),
            ("branch".to_string(), s(self.branch.as_str())),
            ("format".to_string(), s(IDEMPOTENCY_FORMAT)),
            ("key".to_string(), s(self.key.as_str())),
            ("reply".to_string(), self.reply.clone()),
        ]))
    }

    /// The record's RFC 8785 bytes: the blob that is stored. `input_limit` over
    /// [`MAX_RECORD_BYTES`].
    pub fn to_bytes(&self) -> Result<Vec<u8>, JournalError> {
        let bytes = to_canonical_bytes(&self.to_value()).map_err(|e| schema(format!("idempotency record: {e}")))?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(too_large(bytes.len()));
        }
        Ok(bytes)
    }

    /// The digest of [`IdempotencyRecord::to_bytes`]: the address of the record blob.
    pub fn digest(&self) -> Result<Digest, JournalError> {
        Ok(digest_bytes(&self.to_bytes()?))
    }

    /// Reads stored record bytes strictly: canonical JSON, exactly the five keys, the known
    /// format, a branch name, a key and a digest. Anything else is `schema`.
    pub fn from_bytes(bytes: &[u8]) -> Result<IdempotencyRecord, JournalError> {
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(too_large(bytes.len()));
        }
        let value = parse_with_limits(bytes, bytes.len(), MAX_DEPTH).map_err(|e| schema(format!("record: {e}")))?;
        let CValue::Obj(o) = &value else { return Err(schema("record is not an object")) };
        let keys: Vec<&str> = o.keys().map(String::as_str).collect();
        if keys != ["args_digest", "branch", "format", "key", "reply"] {
            return Err(schema(format!("record has keys {keys:?}")));
        }
        let text = |k: &str| match o.get(k) {
            Some(CValue::Str(s)) => Ok(s.as_str()),
            _ => Err(schema(format!("record.{k} is not a string"))),
        };
        if text("format")? != IDEMPOTENCY_FORMAT {
            return Err(schema(format!("record.format is not {IDEMPOTENCY_FORMAT}")));
        }
        let branch = BranchName::parse(text("branch")?)
            .map_err(|_| schema(format!("record.branch does not match {NAME_PATTERN}")))?;
        let key = IdempotencyKey::parse(text("key")?)?;
        let args_digest = parse_digest(text("args_digest")?).ok_or_else(|| schema("record.args_digest"))?;
        let reply = o.get("reply").cloned().ok_or_else(|| schema("record.reply is missing"))?;
        let record = IdempotencyRecord { branch, key, args_digest, reply };
        // One encoding per record: the stored bytes are the canonical ones.
        if to_canonical_bytes(&record.to_value()).map_err(|e| schema(format!("record: {e}")))? != bytes {
            return Err(schema("record bytes are not their RFC 8785 form"));
        }
        Ok(record)
    }
}

/// What [`Journal::idempotent`] found for a branch and key.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyedEntry {
    /// The entry committed with the key.
    pub entry: Digest,
    /// Its sequence number.
    pub seq: u64,
    /// The digest of the record blob, as the record row names it.
    pub record_digest: Digest,
    /// The record; `None` when its blob is no longer in the blob store.
    pub record: Option<IdempotencyRecord>,
}

/// The idempotency part of a queued request: the two row keys, the record bytes and their
/// digest.
#[derive(Debug, Clone)]
pub(super) struct Keyed {
    pub(super) row_key: String,
    pub(super) record_row_key: String,
    pub(super) bytes: Vec<u8>,
    pub(super) digest: Digest,
}

/// The checks of a keyed request that need no store: the draft is a command entry on the
/// record's branch, and the record is not also listed as a referenced blob (its reference
/// row would be written twice).
pub(super) fn keyed_of(
    draft: &EntryDraft,
    blobs: &[Digest],
    record: &IdempotencyRecord,
) -> Result<Keyed, JournalError> {
    if !matches!(draft.body, DraftBody::Command(_)) {
        return Err(schema(format!("an idempotency record belongs to a command entry, not {}", draft.kind().as_str())));
    }
    if record.branch.as_str() != draft.branch {
        return Err(schema(format!(
            "idempotency record names branch {}, the draft is on {:?}",
            record.branch, draft.branch
        )));
    }
    let bytes = record.to_bytes()?;
    let digest = digest_bytes(&bytes);
    if blobs.contains(&digest) {
        return Err(schema(format!("blob {digest} is the idempotency record and is listed as a referenced blob")));
    }
    Ok(Keyed {
        row_key: row_key(&record.branch, &record.key),
        record_row_key: record_row_key(&record.branch, &record.key, &digest),
        bytes,
        digest,
    })
}

/// What the tables hold for one key row: the entry it names, that entry's `(seq, branch,
/// kind)` if it exists, and the record rows of the pair as `(key, entry_hash)` (at most two
/// are read: exactly one is expected).
struct Rows {
    entry_hash: String,
    entry: Option<(i64, String, String)>,
    records: Vec<(String, String)>,
}

impl Core<'_> {
    /// Whether the `idempotency` table holds the key row `row_key`.
    pub(super) fn key_recorded(&self, row_key: &str) -> Result<bool, JournalError> {
        self.store
            .read(|conn| {
                let mut st = conn.prepare("SELECT 1 FROM idempotency WHERE key = ?1")?;
                let mut rows = st.query_map([row_key], |r| r.get::<_, i64>(0))?;
                Ok(rows.next().transpose()?.is_some())
            })
            .map_err(|e| failed("read idempotency", e))
    }

    /// See [`Journal::idempotent`].
    pub(crate) fn idempotent(
        &self,
        branch: &BranchName,
        key: &IdempotencyKey,
    ) -> Result<Option<KeyedEntry>, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        self.check_poison()?;
        let row = row_key(branch, key);
        let (from, to) = record_row_range(branch, key);
        let found: Option<Rows> = self
            .store
            .read(|conn| {
                let mut st = conn.prepare("SELECT entry_hash FROM idempotency WHERE key = ?1")?;
                let mut rows = st.query_map([row.as_str()], |r| r.get::<_, String>(0))?;
                let Some(entry_hash) = rows.next().transpose()? else { return Ok(None) };
                let mut st = conn.prepare("SELECT seq, branch, kind FROM entries WHERE hash = ?1")?;
                let mut rows = st.query_map([entry_hash.as_str()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                let entry = rows.next().transpose()?;
                let mut st = conn.prepare(
                    "SELECT key, entry_hash FROM idempotency WHERE key >= ?1 AND key < ?2 ORDER BY key LIMIT 2",
                )?;
                let records = st
                    .query_map([from.as_str(), to.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<(String, String)>, _>>()?;
                Ok(Some(Rows { entry_hash, entry, records }))
            })
            .map_err(|e| failed("read idempotency", e))?;
        let Some(rows) = found else { return Ok(None) };
        let bad = |why: String| JournalError::ChainInvalid(format!("idempotency row {row:?}: {why}"));
        let entry_hash = parse_digest(&rows.entry_hash).ok_or_else(|| bad("entry_hash is not a digest".into()))?;
        let Some((seq, row_branch, kind)) = rows.entry else {
            return Err(bad(format!("names {entry_hash}, which is not an entry")));
        };
        let seq = u64::try_from(seq).map_err(|_| bad("negative sequence".into()))?;
        if row_branch != branch.as_str() {
            return Err(bad(format!("names an entry of branch {row_branch:?}")));
        }
        if kind != "command" {
            return Err(bad(format!("names a {kind:?} entry, not a command entry")));
        }
        let record_digest = match rows.records.as_slice() {
            [(record_key, record_entry)] => {
                if *record_entry != rows.entry_hash {
                    return Err(bad("its record row names another entry".into()));
                }
                record_key
                    .strip_prefix(from.as_str())
                    .and_then(parse_digest)
                    .ok_or_else(|| bad("its record row does not end in a digest".into()))?
            }
            [] => return Err(bad("it has no record row".into())),
            _ => return Err(bad("it has several record rows".into())),
        };
        let bytes = match self.store.blobs().read_object(&to_store(&record_digest), MAX_RECORD_BYTES) {
            Ok(bytes) => bytes,
            // The record was detached: the key is used, what for is no longer known.
            Err(CasError::NotFound(_)) => {
                return Ok(Some(KeyedEntry { entry: entry_hash, seq, record_digest, record: None }))
            }
            Err(CasError::Integrity(d)) => return Err(bad(format!("record blob {} is corrupt", from_store(&d)))),
            Err(e) => return Err(failed("read idempotency record", e)),
        };
        let record = IdempotencyRecord::from_bytes(&bytes).map_err(|e| bad(format!("record: {e}")))?;
        if record.branch != *branch || record.key != *key {
            return Err(bad(format!("its record is for branch {} and key {}", record.branch, record.key)));
        }
        Ok(Some(KeyedEntry { entry: entry_hash, seq, record_digest, record: Some(record) }))
    }
}

impl Journal {
    /// [`Journal::append`] plus the idempotency record of the entry (module documentation):
    /// the record blob, its blob reference and the two `idempotency` rows are written in the
    /// same transaction as the entry, or not at all. `schema` if the record is not the draft's
    /// (the draft is not a command entry, is on another branch, or lists the record among its
    /// referenced blobs) or if the branch already holds the key; `input_limit` if the record
    /// is over [`MAX_RECORD_BYTES`]. Nothing is appended then.
    pub fn append_keyed(
        &self,
        req: super::AppendRequest,
        record: &IdempotencyRecord,
    ) -> Result<super::EntryHash, JournalError> {
        let keyed = keyed_of(&req.draft, &req.blobs, record)?;
        self.append_with(req, Some(keyed))
    }

    /// The entry committed on `branch` with `key`, with its record, or `None` if the branch
    /// holds no entry for the key. `chain_invalid` if the key row, its record row, the entry
    /// and the record do not belong together: the key row names no entry, or an entry of
    /// another branch or kind; there is no record row, or several, or one that names another
    /// entry or ends in no digest; the record blob does not hash to its address, or is a
    /// record for another branch or key.
    pub fn idempotent(&self, branch: &BranchName, key: &IdempotencyKey) -> Result<Option<KeyedEntry>, JournalError> {
        self.core().idempotent(branch, key)
    }
}
