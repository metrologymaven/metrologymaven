//! Verification and listing over a project database (feature `store`).
//!
//! # Pinned rules
//!
//! - **Read only (REQ-006).** Both commands only run `SELECT`s through
//!   [`fid_store::Store::read`] and read blob files; they open no transaction that commits
//!   and write nothing to the Record Journal, the head cache or the blob store. They work on
//!   a project opened read-only ([`fid_store::OpenMode::Read`]) and do not need a [`Journal`]
//!   (whose open refuses a broken chain): [`verify_store`] and [`list_store`] take the store.
//! - **Rows.** Entries are streamed in `seq` order from the first sequence verified, one row
//!   in memory at a time; a header longer than the bound is not loaded (its length is read
//!   with `length(header)`). Columns are read by type without trusting the declared types: a
//!   text column that is not text reads as empty, which never matches a header. The
//!   `entry_blobs` rows of an entry are read by its stored `hash` column (at most
//!   [`super::MAX_ENTRY_REFS`] + 1). Checkpoint rows are read twice, one at
//!   a time: in id order, bodies cut after 4097 bytes, and then in the order of their sequence
//!   numbers next to the entries. Their number has no bound (D-077).
//! - **Blobs.** A referenced blob is checked with the store's pre-commit check
//!   ([`fid_store::cas::BlobStore::check_object`]: the file hashes to its address; for a chunked
//!   object the manifest and every chunk), which the cancel flag also stops. A payload blob is
//!   read from its file (at most [`super::MAX_PAYLOAD_BYTES`] + 1 bytes; a link or other
//!   non-regular file reads as corrupt) and hashed by the verifier.
//! - **Stream.** One stream per database (`CORE.JRN.CHAIN.APPEND`): the journal's stream is
//!   given by the caller (a [`Journal`]'s own); a `stream` parameter naming another is
//!   `not_found/unknown_stream`.
//! - **from_seq.** Anchored as [`super::resolve_start`] pins: only a caller's trusted head at
//!   `from_seq - 1`, whose stored row is read and checked; anything else is
//!   `validation/bad_range`.
//! - **Head cache.** After a successful walk the `heads` rows are checked with
//!   [`super::check_heads`], each entry looked up by its stored hash.
//! - **Verification blocks appends.** The whole walk, blob checks included, runs inside one
//!   [`fid_store::Store::read`], which holds the store's connection mutex: appends and other
//!   reads of the same open project wait until it ends (other processes read the WAL snapshot).
//!   A bounded-window verification that releases the lock between windows is a follow-up.
//! - **Branch.** A `branch` filter naming no entry is `not_found/unknown_branch`.

use super::damage::{self, Damage, Reading, MAX_NAMED};
use super::{
    check_heads, is_stream_name, list_rows, plan_list, resolve_start, BlobSource, BlobState, CancelFlag, CheckpointRow,
    CheckpointScan, FailureKind, Found, ListPage, ListQuery, ReadError, StoredEntry, VerifyOptions, VerifyReport,
    Walked, MAX_HEADER_BYTES, MAX_PAYLOAD_BYTES, MAX_SCAN,
};
use crate::append::Journal;
use crate::entry::{ObjectShape, COMMAND_ID_PATTERN, DIGEST_PATTERN, HEADER_SHAPE, IDENT_PATTERN, SHAPES, UTC_PATTERN};
use fid_canon::{CValue, Digest};
use fid_registry::{CommandDef, DefError};
use fid_store::{cas::CasError, Store, TxnError};
use fid_types::Digest as StoreDigest;
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;

/// Command ID of the verify command.
pub const VERIFY_CHAIN: &str = "journal.verify_chain";
/// Command ID of the list command.
pub const LIST_ENTRIES: &str = "journal.list_entries";
const LIFECYCLE_SINCE: &str = "2026-11-20";

pub(crate) fn storage(what: &str, e: impl std::fmt::Display) -> ReadError {
    ReadError::Storage(format!("{what}: {e}"))
}

/// A column read as bytes (`CAST(.. AS BLOB)`): UTF-8 text, else empty.
pub(crate) fn text_of(v: Option<Vec<u8>>) -> String {
    v.and_then(|b| String::from_utf8(b).ok()).unwrap_or_default()
}

/// `seq, hash, stream, branch, kind, prev_hash, header (if within the bound), length(header)`.
/// Every unverified column is cast to bytes (a value of another type cannot fail the read, and is read as
/// empty: the queries of the state compare text and would pass over such a row without a word) and
/// cut one byte past its longest valid length, so an over-long value stays longer than any
/// valid one and never matches: digests 71 bytes, stream 64, kind 16, branch at most the
/// header bound (a branch is part of its header).
pub(crate) const ROWS_SQL: &str = concat!(
    "SELECT seq, ",
    "CASE typeof(hash) WHEN 'text' THEN substr(CAST(hash AS BLOB), 1, 72) ELSE X'' END, ",
    "CASE typeof(stream) WHEN 'text' THEN substr(CAST(stream AS BLOB), 1, 65) ELSE X'' END, ",
    "CASE typeof(branch) WHEN 'text' THEN substr(CAST(branch AS BLOB), 1, 1048577) ELSE X'' END, ",
    "CASE typeof(kind) WHEN 'text' THEN substr(CAST(kind AS BLOB), 1, 17) ELSE X'' END, ",
    "CASE typeof(prev_hash) WHEN 'text' THEN substr(CAST(prev_hash AS BLOB), 1, 72) WHEN 'null' THEN NULL ELSE X'' END, ",
    "CASE WHEN typeof(header) = 'blob' AND length(header) <= ?2 THEN header ELSE NULL END, ",
    "length(CAST(header AS BLOB)) FROM entries WHERE seq >= ?1 ORDER BY seq LIMIT ?3"
);
/// At most `MAX_ENTRY_REFS` + 1 rows; role cut at 17 bytes, digest at 72.
const REFS_SQL: &str = concat!(
    "SELECT CASE typeof(role) WHEN 'text' THEN substr(CAST(role AS BLOB), 1, 17) ELSE X'' END, ",
    "CASE typeof(digest) WHEN 'text' THEN substr(CAST(digest AS BLOB), 1, 72) ELSE X'' END FROM entry_blobs ",
    "WHERE entry_hash = ?1 ORDER BY role, digest LIMIT 4098"
);
/// Every row; stream cut at 65 bytes, entry hash at 72, body after
/// `MAX_CHECKPOINT_BYTES` + 1.
const CHECKPOINTS_SQL: &str = concat!(
    "SELECT id, CASE typeof(stream) WHEN 'text' THEN substr(CAST(stream AS BLOB), 1, 65) ELSE X'' END, ",
    "CASE typeof(entry_hash) WHEN 'text' THEN substr(CAST(entry_hash AS BLOB), 1, 72) ELSE X'' END, ",
    "substr(CAST(body AS BLOB), 1, 4097) FROM checkpoints ORDER BY id"
);
/// The same rows in the order of their sequence numbers, which are decimal strings without a
/// leading zero. Only read once every body has passed the checks of a checkpoint. SQLite sorts
/// them in a temporary file if they are many.
const ORDERED_CHECKPOINTS_SQL: &str = concat!(
    "SELECT id, CASE typeof(stream) WHEN 'text' THEN substr(CAST(stream AS BLOB), 1, 65) ELSE X'' END, ",
    "CASE typeof(entry_hash) WHEN 'text' THEN substr(CAST(entry_hash AS BLOB), 1, 72) ELSE X'' END, ",
    "CAST(body AS BLOB), json_extract(CAST(body AS TEXT), '$.seq') AS s FROM checkpoints ",
    "ORDER BY length(s), s, id"
);
/// The head cache in branch order, at most `MAX_HEADS` + 1 rows.
const HEADS_SQL: &str = concat!(
    "SELECT substr(CAST(branch AS BLOB), 1, 1048577), substr(CAST(entry_hash AS BLOB), 1, 72) ",
    "FROM heads ORDER BY branch LIMIT 65537"
);
/// The branch column of the entry with a given stored hash.
const BRANCH_OF_SQL: &str = "SELECT substr(CAST(branch AS BLOB), 1, 1048577) FROM entries WHERE hash = ?1 LIMIT 1";

pub(crate) type Bytes = Option<Vec<u8>>;
pub(crate) type RowTuple = (i64, Bytes, Bytes, Bytes, Bytes, Bytes, Bytes, Option<i64>);

pub(crate) fn to_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub(crate) fn stored(t: RowTuple) -> StoredEntry {
    let (seq, hash, stream, branch, kind, prev_hash, header, len) = t;
    StoredEntry {
        seq,
        hash: text_of(hash),
        stream: text_of(stream),
        branch: text_of(branch),
        kind: text_of(kind),
        prev_hash: prev_hash.map(|b| text_of(Some(b))),
        header: header.unwrap_or_default(),
        header_len: len.and_then(|n| u64::try_from(n).ok()).unwrap_or(0),
        refs: Vec::new(),
    }
}

fn checkpoint_row((id, stream, hash, body): (i64, Bytes, Bytes, Bytes)) -> CheckpointRow {
    CheckpointRow { id, stream: text_of(stream), entry_hash: text_of(hash), body: body.unwrap_or_default() }
}

/// The tail sequence (0 for an empty journal).
fn tail_seq(store: &Store) -> Result<u64, ReadError> {
    let max: i64 = store
        .read(|conn| conn.query_row("SELECT coalesce(max(seq), 0) FROM entries", [], |r| r.get(0)))
        .map_err(|e| storage("read tail", e))?;
    u64::try_from(max).map_err(|_| ReadError::Storage("negative tail sequence".into()))
}

pub(crate) fn check_stream(stream: &str, asked: Option<&String>) -> Result<(), ReadError> {
    if !is_stream_name(stream) {
        return Err(ReadError::BadParam(format!("journal stream {stream:?} is not an identifier")));
    }
    match asked {
        Some(s) if s != stream => Err(ReadError::UnknownStream(s.chars().take(64).collect())),
        _ => Ok(()),
    }
}

/// The store's blob files as a [`BlobSource`].
struct StoreBlobs<'a> {
    store: &'a Store,
    /// Asked inside a blob, which may have many parts.
    cancel: Option<CancelFlag>,
}

impl BlobSource for StoreBlobs<'_> {
    fn check(&mut self, digest: &Digest) -> Result<BlobState, ReadError> {
        let stop = || self.cancel.as_ref().is_some_and(|c| c());
        match self.store.blobs().check_object(&StoreDigest::from_bytes(digest.0), &stop) {
            Ok(()) => Ok(BlobState::Sound),
            Err(CasError::NotFound(_)) => Ok(BlobState::Missing),
            Err(CasError::Integrity(_)) => Ok(BlobState::Corrupt),
            Err(CasError::Io(e)) if e.kind() == std::io::ErrorKind::Interrupted => Err(ReadError::Cancelled),
            Err(e) => {
                let path = self.store.blobs().path_of(&StoreDigest::from_bytes(digest.0));
                match e {
                    CasError::Io(e) if holds_nothing(&path, &e) => Ok(BlobState::Corrupt),
                    e => Err(storage(&format!("check blob {digest}"), e)),
                }
            }
        }
    }

    fn payload(&mut self, digest: &Digest) -> Result<Option<Vec<u8>>, ReadError> {
        let path = self.store.blobs().path_of(&StoreDigest::from_bytes(digest.0));
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => {}
            // A link, directory or device where the blob should be: not the blob's content.
            Ok(_) => return Ok(Some(Vec::new())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if holds_nothing(&path, &e) => return Ok(Some(Vec::new())),
            Err(e) => return Err(storage(&format!("stat payload {digest}"), e)),
        }
        let mut bytes = Vec::new();
        let limit = u64::try_from(MAX_PAYLOAD_BYTES).unwrap_or(u64::MAX).saturating_add(1);
        match fs::File::open(&path).and_then(|file| file.take(limit).read_to_end(&mut bytes)) {
            Ok(_) => Ok(Some(bytes)),
            Err(e) if holds_nothing(&path, &e) => Ok(Some(Vec::new())),
            Err(e) => Err(storage(&format!("read payload {digest}"), e)),
        }
    }
}

/// Whether `e`, met when the file of a blob was read, says that there is no content: something else than a file
/// is there, or the disk cannot read this part of itself. Everything else, as too many open files, a computer
/// that does not answer or a missing permission, can be over the next time and is no damage.
fn holds_nothing(path: &std::path::Path, e: &std::io::Error) -> bool {
    /// On Windows `ERROR_CRC`, `ERROR_SECTOR_NOT_FOUND`, `ERROR_IO_DEVICE` and `ERROR_DISK_CORRUPT`; elsewhere
    /// `EIO`, a link that leads to itself, and what a file system says of damage that it has found itself.
    const UNREADABLE: &[i32] = if cfg!(windows) {
        &[23, 27, 1117, 1393]
    } else if cfg!(target_os = "linux") {
        // EIO, ELOOP, ENODATA, EBADMSG, EUCLEAN
        &[5, 40, 61, 74, 117]
    } else {
        // EIO, ELOOP, EBADMSG, ENODATA
        &[5, 62, 94, 96]
    };
    let other = fs::symlink_metadata(path).is_ok_and(|m| !m.is_file());
    let no_folder = e.kind() == std::io::ErrorKind::NotADirectory;
    other || no_folder || e.raw_os_error().is_some_and(|code| UNREADABLE.contains(&code))
}

/// Verifies the chain of `stream` in `store` (module documentation; [`super::verify_rows`]).
/// Holds the store's connection mutex for the whole walk, so appends through the same open
/// store wait until it returns.
pub fn verify_store(store: &Store, stream: &str, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
    verify_store_with(store, stream, opts, &mut |_| {})
}

/// [`verify_store`] that also gives each entry that it found sound to `each`, in the order of the
/// journal. `each` runs inside the read of the store and must not use it.
pub fn verify_store_with(
    store: &Store,
    stream: &str,
    opts: &VerifyOptions,
    each: &mut dyn FnMut(Walked<'_>),
) -> Result<VerifyReport, ReadError> {
    check_stream(stream, opts.stream.as_ref())?;
    let tail = tail_seq(store)?;
    let from = opts.from_seq.unwrap_or(1);
    let max_entries = to_i64(opts.max_entries.saturating_add(1));
    let mut blobs = StoreBlobs { store, cancel: opts.cancel.clone() };
    store
        .read(|conn| {
            // The anchoring row of a partial verification (entry from_seq - 1).
            let mut below_st = conn.prepare(ROWS_SQL)?;
            let header_cap = to_i64(u64::try_from(MAX_HEADER_BYTES).unwrap_or(1 << 20));
            let below: Option<StoredEntry> = if from > 1 {
                let mut rows = below_st.query_map([to_i64(from - 1), header_cap, 1], |r| {
                    Ok(stored((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))
                })?;
                rows.next().transpose()?
            } else {
                None
            };
            let start = match resolve_start(stream, from, tail, opts.trusted, below.as_ref()) {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
            let mut cps = conn.prepare(CHECKPOINTS_SQL)?;
            let mut scan = CheckpointScan::new(stream, start, opts);
            for row in cps.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))? {
                match scan.row(&checkpoint_row(row?)) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => return Ok(Err(e)),
                }
            }
            let failed = scan.failed();
            let mut ordered = conn.prepare(if failed { CHECKPOINTS_SQL } else { ORDERED_CHECKPOINTS_SQL })?;
            let checkpoints = ordered.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            let checkpoints = checkpoints.map(|r| r.map(checkpoint_row).map_err(|e| storage("read checkpoints", e)));
            let mut refs_st = conn.prepare(REFS_SQL)?;
            let mut st = conn.prepare(ROWS_SQL)?;
            // A full verification reads every row, so a row stored below sequence 1 is seen (and
            // fails as `sequence/reorder`) instead of being skipped by the range.
            let first = if start.seq == 1 { i64::MIN } else { to_i64(start.seq) };
            let rows = st.query_map([first, header_cap, max_entries], |r| {
                Ok(stored((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))
            })?;
            let rows = rows.map(|row| -> Result<StoredEntry, ReadError> {
                let mut row = row.map_err(|e| storage("read entries", e))?;
                let refs = refs_st
                    .query_map([row.hash.as_str()], |r| Ok((text_of(r.get(0)?), text_of(r.get(1)?))))
                    .map_err(|e| storage("read entry_blobs", e))?;
                for r in refs {
                    row.refs.push(r.map_err(|e| storage("read entry_blobs", e))?);
                }
                Ok(row)
            });
            let mut report = match scan.walk(checkpoints, rows, &mut blobs, each) {
                Ok(r) => r,
                Err(e) => return Ok(Err(e)),
            };
            // The head cache.
            let mut heads_st = conn.prepare(HEADS_SQL)?;
            let heads = heads_st.query_map([], |r| Ok((text_of(r.get(0)?), text_of(r.get(1)?))))?;
            let heads = heads.map(|r| r.map_err(|e| storage("read heads", e)));
            let mut branch_st = conn.prepare(BRANCH_OF_SQL)?;
            let lookup = |hash: &str| -> Result<Option<String>, ReadError> {
                let mut rows =
                    branch_st.query_map([hash], |r| r.get::<_, Bytes>(0)).map_err(|e| storage("read entries", e))?;
                match rows.next() {
                    None => Ok(None),
                    Some(b) => Ok(Some(text_of(b.map_err(|e| storage("read entries", e))?))),
                }
            };
            if let Err(e) = check_heads(&mut report, heads, lookup) {
                return Ok(Err(e));
            }
            Ok(Ok(report))
        })
        .map_err(|e| storage("verify", e))?
}

/// The tables besides `heads` whose rows name an entry, with the reason if the journal does not have it.
const NAMING: [(&str, &str); 5] = [
    ("entry_blobs", "blob_row_without_entry"),
    ("checkpoints", "checkpoint_without_entry"),
    ("idempotency", "key_without_entry"),
    ("settings_current", "setting_without_entry"),
    ("snapshots", "snapshot_without_entry"),
];
/// The stored hash at a sequence.
const HASH_AT_SQL: &str = "SELECT substr(CAST(hash AS BLOB), 1, 72) FROM entries WHERE seq = ?1";
/// Every head with the branch of the entry that it names.
const HEAD_ENTRIES_SQL: &str = concat!(
    "SELECT substr(CAST(h.branch AS BLOB), 1, 1048577), substr(CAST(e.branch AS BLOB), 1, 1048577), ",
    "substr(CAST(h.entry_hash AS BLOB), 1, 72) FROM heads h LEFT JOIN entries e ON e.hash = CAST(h.entry_hash AS TEXT) ORDER BY h.branch"
);

/// [`verify_store`] that does not end with the first failure: the report names everything that is damaged, what
/// depends on it and the entries without payload ([`VerifyReport::damage`]), and rows of other tables that name
/// an entry which is not there count as damage as well (REQ-013 to REQ-016). A verification from a later entry
/// on, or against a trusted head, is that of [`verify_store`].
pub fn verify_whole_store(store: &Store, stream: &str, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
    let first = verify_store(store, stream, opts);
    // A blob table that no program has written ends that walk with a refusal, and this one names it.
    let refused = matches!(first, Err(ReadError::InputLimit(_)));
    if refused && opts.from_seq.is_none_or(|n| n <= 1) && opts.trusted.is_none() {
        let mut damage = Damage::new();
        walk_all(store, stream, opts, &mut damage, None)
            .or_else(|_| first.as_ref().map(|_| ()).map_err(Clone::clone))?;
        if damage.count == 0 {
            return first;
        }
        others(store, stream, &mut damage, false).map_err(|e| storage("check the other tables", e))?;
        return Ok(VerifyReport {
            stream: stream.to_string(),
            from_seq: 1,
            anchor: super::Anchor::Genesis,
            failure: damage.first.first().cloned(),
            checked: super::Checked::default(),
            damage: Some(Box::new(damage)),
        });
    }
    let mut report = first?;
    if opts.from_seq.is_some_and(|n| n > 1) || opts.trusted.is_some() {
        return Ok(report);
    }
    let mut damage = Damage::new();
    if !report.ok() || report.checked.without_payload > 0 {
        match walk_all(store, stream, opts, &mut damage, None) {
            Ok(()) => {}
            Err(ReadError::Cancelled) => return Err(ReadError::Cancelled),
            // The failure that is known stays the answer.
            Err(_) => damage.complete = false,
        }
    }
    others(store, stream, &mut damage, false).map_err(|e| storage("check the other tables", e))?;
    if report.ok() {
        report.failure = damage.first.first().cloned();
    }
    let said = damage.count > 0 || damage.without_payload.count > 0;
    report.damage = said.then(|| Box::new(damage));
    Ok(report)
}

/// Reads the entries of a damaged journal for `reading` ([`Reading`]). The damage comes back as in
/// [`verify_whole_store`].
pub fn read_damaged_store(store: &Store, stream: &str, reading: &mut Reading<'_>) -> Result<Damage, ReadError> {
    let mut damage = Damage::new();
    walk_all(store, stream, &VerifyOptions::default(), &mut damage, Some(reading))?;
    others(store, stream, &mut damage, false).map_err(|e| storage("check the other tables", e))?;
    Ok(damage)
}

/// The first thing that keeps the state of a journal from being read as if it were whole: a header, a column
/// or a link that does not fit, an entry without the row of its payload, a checkpoint or a head that names an
/// entry which is not there. No blob is read, so this takes as long as opening the project for writing.
pub fn first_failure(store: &Store, stream: &str) -> Result<Option<super::Failure>, ReadError> {
    if let (Some(f), _) = first_damage(store, stream)? {
        return Ok(Some(f));
    }
    let mut damage = Damage::new();
    others(store, stream, &mut damage, true).map_err(|e| storage("check the other tables", e))?;
    Ok(damage.first.into_iter().next())
}

/// The last entry of a journal: its sequence and its hash.
type Last = Option<(u64, Digest)>;

/// The entries' part of [`first_failure`], and the last entry if there is no failure.
pub(super) fn first_damage(store: &Store, stream: &str) -> Result<(Option<super::Failure>, Last), ReadError> {
    let header_cap = to_i64(u64::try_from(MAX_HEADER_BYTES).unwrap_or(1 << 20));
    let found = store.read(|conn| {
        let mut payload = conn.prepare(
            "SELECT count(*), coalesce(sum(typeof(digest) = 'text'), 0) FROM entry_blobs \
             WHERE entry_hash = ?1 AND role = 'payload'",
        )?;
        let mut st = conn.prepare(ROWS_SQL)?;
        let mut rows = st.query([i64::MIN, header_cap, i64::MAX])?;
        let (mut seq, mut prev, mut last) = (1u64, crate::entry::GENESIS_PREV, None);
        while let Some(r) = rows.next()? {
            let row = stored((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?));
            match super::check_linked(&row, seq, stream, &prev) {
                Ok((_, hash)) => prev = hash,
                Err(f) => return Ok((Some(f), None)),
            }
            let rows: (i64, i64) = payload.query_row([row.hash.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if rows != (1, 1) {
                let f = match rows.0 {
                    1 => super::found(FailureKind::Blob, "bad_ref", "the payload row names no digest"),
                    0 => super::found(FailureKind::Blob, "payload_ref_missing", "no payload blob row"),
                    _ => super::found(FailureKind::Blob, "payload_ref_duplicate", "several payload rows"),
                };
                return Ok((Some(super::located(stream, Some(seq), f)), None));
            }
            last = Some((seq, prev));
            seq = seq.saturating_add(1);
        }
        Ok((None, last))
    });
    found.map_err(|e| storage("read entries", e))
}

/// Every checkpoint row.
pub(super) fn checkpoint_rows(store: &Store) -> Result<Vec<CheckpointRow>, TxnError> {
    store.read(|conn| {
        let mut st = conn.prepare(CHECKPOINTS_SQL)?;
        let rows = st.query_map([], |r| Ok(checkpoint_row((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))))?;
        rows.collect()
    })
}

/// At most `max` and one more of the hashes that a row names and that no entry has, each once.
pub(super) fn orphans(store: &Store, max: usize) -> Result<Vec<[u8; 32]>, TxnError> {
    let one = |table: &str| {
        format!("SELECT entry_hash AS h FROM {table} t WHERE NOT EXISTS (SELECT 1 FROM entries e WHERE e.hash = CAST(t.entry_hash AS TEXT))")
    };
    let tables: Vec<String> = NAMING.iter().map(|(table, _)| *table).chain(["heads"]).map(one).collect();
    let sql = format!("SELECT DISTINCT substr(CAST(h AS BLOB), 1, 72) FROM ({}) LIMIT ?1", tables.join(" UNION ALL "));
    let limit = to_i64(u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1));
    let found: Vec<Bytes> = store.read(|conn| {
        let mut st = conn.prepare(&sql)?;
        let rows = st.query_map([limit], |r| r.get(0))?;
        rows.collect()
    })?;
    // One that is no digest never named an entry.
    Ok(found.into_iter().filter_map(|h| crate::entry::parse_digest(&text_of(h)).map(|d| d.0)).collect())
}

/// The entries, for [`verify_whole_store`].
fn walk_all(
    store: &Store,
    stream: &str,
    opts: &VerifyOptions,
    damage: &mut Damage,
    reading: Option<&mut Reading<'_>>,
) -> Result<(), ReadError> {
    let mut blobs = StoreBlobs { store, cancel: opts.cancel.clone() };
    let header_cap = to_i64(u64::try_from(MAX_HEADER_BYTES).unwrap_or(1 << 20));
    let max_entries = to_i64(opts.max_entries.saturating_add(1));
    let walked = store.read(|conn| {
        let mut refs_st = conn.prepare(REFS_SQL)?;
        let mut st = conn.prepare(ROWS_SQL)?;
        let rows = st.query_map([i64::MIN, header_cap, max_entries], |r| {
            Ok(stored((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))
        })?;
        let rows = rows.map(|row| {
            let mut row = row.map_err(|e| storage("read entries", e))?;
            row.refs = refs_st
                .query_map([row.hash.as_str()], |r| Ok((text_of(r.get(0)?), text_of(r.get(1)?))))
                .and_then(Iterator::collect)
                .map_err(|e| storage("read entry_blobs", e))?;
            Ok(row)
        });
        Ok(damage::walk(stream, opts, rows, &mut blobs, damage, reading))
    });
    walked.map_err(|e| storage("verify", e))?
}

/// Most hashes of entries that are not there which are compared with the accepted ones.
const MAX_ORPHANS: usize = 1_000_000;

/// The checkpoints, the heads and the other rows that name an entry, for [`verify_whole_store`]. With
/// `leave_out`, what somebody has accepted is no failure.
fn others(store: &Store, stream: &str, damage: &mut Damage, leave_out: bool) -> Result<(), TxnError> {
    let mut found = Vec::new();
    other_tables(store, stream, &mut found)?;
    if found.is_empty() && leave_out {
        return Ok(());
    }
    // Somebody may have accepted that the entries which these name are lost.
    let accepted = super::loss::accepted(store)?;
    let mut by = BTreeSet::new();
    let named = |hash: &[u8; 32]| accepted.get(hash);
    let left = if accepted.is_empty() { Vec::new() } else { orphans(store, MAX_ORPHANS)? };
    let all_rows_accepted =
        !accepted.is_empty() && left.len() <= MAX_ORPHANS && left.iter().all(|hash| named(hash).is_some());
    for (seq, names, f) in found {
        let accepted_by = match names {
            Names::Entry(hash) => named(&hash.0).copied(),
            Names::Rows if all_rows_accepted => left.first().and_then(&named).copied(),
            Names::Rows | Names::Cache | Names::Nothing => None,
        };
        by.extend(accepted_by);
        // The journal wins over the cache, so a wrong row of it does not close a project.
        if leave_out && matches!(names, Names::Cache) {
            continue;
        }
        if accepted_by.is_none() || !leave_out {
            damage.add(super::located(stream, seq, f), 1);
        }
    }
    if !leave_out {
        // A row that names the lost entry can be written again, as a head is. The entry that accepted the loss
        // stays, so the project never verifies as a whole one again.
        for entry in accepted.values().copied().collect::<BTreeSet<u64>>() {
            if by.insert(entry) {
                let f = "the entries after the one before this were lost, and this entry accepted that".to_string();
                damage.add(super::located(stream, Some(entry), super::found(FailureKind::Link, "lost_end", f)), 1);
            }
        }
    }
    for entry in by {
        damage.accepted.add(entry);
    }
    Ok(())
}

/// What a failure of [`other_tables`] is about.
enum Names {
    /// This entry, which is not there or is another one.
    Entry(Digest),
    /// Some rows of a table, whose entries are not there.
    Rows,
    /// A wrong row of the head cache that is no trace of an entry. Whoever writes puts it right from the entries.
    Cache,
    Nothing,
}

/// Whether what is wrong besides the entries, which are sound up to `last`, is only that something names entries
/// after them. `known` are the lost ones that somebody has accepted.
pub(super) fn only_names_later(
    store: &Store,
    stream: &str,
    last: u64,
    known: &dyn Fn(&[u8; 32]) -> bool,
) -> Result<bool, TxnError> {
    let mut found = Vec::new();
    other_tables(store, stream, &mut found)?;
    Ok(found.iter().all(|(seq, names, _)| match names {
        Names::Entry(hash) => known(&hash.0) || seq.is_some_and(|seq| seq > last),
        Names::Rows | Names::Cache => true,
        Names::Nothing => false,
    }))
}

/// The failures of [`others`], whether somebody has accepted them or not.
fn other_tables(store: &Store, stream: &str, found: &mut Vec<(Option<u64>, Names, Found)>) -> Result<(), TxnError> {
    store.read(|conn| {
        let tail: i64 = conn.query_row("SELECT coalesce(max(seq), 0) FROM entries", [], |r| r.get(0))?;
        let mut hash_at = conn.prepare(HASH_AT_SQL)?;
        let mut cps = conn.prepare(CHECKPOINTS_SQL)?;
        for row in cps.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))? {
            let cp = match super::decode_checkpoint(&checkpoint_row(row?), stream) {
                Ok(cp) => cp,
                Err(f) => {
                    found.push((None, Names::Nothing, f));
                    continue;
                }
            };
            let at = |reason, detail| Found { kind: FailureKind::Checkpoint, reason, checkpoint: Some(cp.id), detail };
            let mut there = hash_at.query_map([to_i64(cp.seq)], |r| r.get::<_, Bytes>(0))?;
            match there.next().transpose()?.map(text_of) {
                Some(hash) if hash == cp.head.to_string() => {}
                Some(_) => {
                    let f = at("forked_head", format!("checkpoint head {}", cp.head));
                    found.push((Some(cp.seq), Names::Entry(cp.head), f));
                }
                None if to_i64(cp.seq) > tail => {
                    let f = at("truncated", format!("the journal ends at {tail}"));
                    found.push((Some(cp.seq), Names::Entry(cp.head), f));
                }
                // The entry is gone from the middle, which is named already.
                None => {}
            }
        }
        let mut heads = conn.prepare(HEAD_ENTRIES_SQL)?;
        for row in heads.query_map([], |r| Ok((text_of(r.get(0)?), r.get::<_, Bytes>(1)?, text_of(r.get(2)?))))? {
            let (branch, of, hash) = row?;
            let reason = match of.map(|b| text_of(Some(b))) {
                None => "head_past_chain",
                Some(of) if of != branch => "head_branch",
                Some(_) => continue,
            };
            // Only a digest that no entry has can tell of a lost one. Any other wrong row is a copy gone wrong.
            let trace = reason == "head_past_chain" && crate::entry::parse_digest(&hash).is_some();
            let names = if trace { Names::Rows } else { Names::Cache };
            found.push((
                None,
                names,
                super::found(FailureKind::Link, reason, format!("head of branch {:?}", super::echo(&branch))),
            ));
        }
        for (table, reason) in NAMING {
            let sql = format!(
                "SELECT EXISTS (SELECT 1 FROM {table} t WHERE NOT EXISTS (SELECT 1 FROM entries e WHERE e.hash = t.entry_hash))"
            );
            if conn.query_row(&sql, [], |r| r.get::<_, bool>(0))? {
                let f = super::found(FailureKind::Link, reason, format!("a row of {table} names no entry"));
                found.push((None, Names::Rows, f));
            }
        }
        Ok(())
    })
}

/// What to say of the journal in `store`, which has an entry of a newer version of the program, if something is
/// damaged as well or could not be checked: that entry must hide neither (REQ-012). `None` if everything up to
/// it is sound.
pub fn damage_beside_newer(store: &Store, stream: &str) -> Option<String> {
    let damage = match verify_store(store, stream, &VerifyOptions::default()) {
        Ok(report) => format!("the project is damaged: {}", report.failure.filter(|f| f.newer().is_none())?),
        Err(why) => format!("the project could not be checked for damage: {why}"),
    };
    Some(format!("{damage}. Besides, an entry of it claims to be of a newer version of the program"))
}

/// One page of `journal.list_entries@1` over `stream` in `store` (module documentation;
/// [`super::list_rows`]).
pub fn list_store(store: &Store, stream: &str, q: &ListQuery) -> Result<ListPage, ReadError> {
    check_stream(stream, q.stream.as_ref())?;
    let tail = tail_seq(store)?;
    let plan = plan_list(stream, tail, q)?;
    if let Some(b) = plan.branch() {
        let known: bool = store
            .read(|conn| conn.query_row("SELECT EXISTS (SELECT 1 FROM entries WHERE branch = ?1)", [b], |r| r.get(0)))
            .map_err(|e| storage("read branches", e))?;
        if !known {
            return Err(ReadError::UnknownBranch(b.chars().take(64).collect()));
        }
    }
    let scan = to_i64(u64::try_from(MAX_SCAN).unwrap_or(100_000).saturating_add(1));
    store
        .read(|conn| {
            let mut st = conn.prepare(ROWS_SQL)?;
            let header_cap = to_i64(u64::try_from(MAX_HEADER_BYTES).unwrap_or(1 << 20));
            let rows = st.query_map([to_i64(plan.start), header_cap, scan], |r| {
                Ok(stored((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))
            })?;
            Ok(list_rows(&plan, rows.map(|r| r.map_err(|e| storage("read entries", e)))))
        })
        .map_err(|e| storage("list", e))?
}

impl Journal {
    /// `journal.verify_chain@1` over this journal's stream ([`verify_store`]). Holds the store's
    /// connection for the whole walk: appends to this journal wait until it returns.
    pub fn verify_chain(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        self.check_poison().map_err(|e| ReadError::Storage(e.to_string()))?;
        verify_store(&self.store, &self.stream, opts)
    }

    /// `journal.list_entries@1` over this journal's stream ([`list_store`]).
    pub fn list_entries(&self, q: &ListQuery) -> Result<ListPage, ReadError> {
        self.check_poison().map_err(|e| ReadError::Storage(e.to_string()))?;
        list_store(&self.store, &self.stream, q)
    }
}

// ------------------------------------------------------------------ registry definitions

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn string(pattern: &str, description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(pattern)), ("description", text(description))])
}

fn object(required: &[&str], properties: CValue) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", properties),
    ])
}

const SEQ: &str = "^[1-9][0-9]{0,19}$";
const COUNT: &str = "^(0|[1-9][0-9]{0,19})$";
const STREAM: &str = "^[a-z][a-z0-9_]{0,63}$";
/// A SQLite row id as stored: any 64-bit integer, so a tampered id is still reported.
const ROW_ID: &str = "^(0|-?[1-9][0-9]{0,18})$";

fn verify_params() -> CValue {
    object(
        &[],
        obj([
            ("stream", string(STREAM, "Stream to verify; the project's Record Journal when omitted.")),
            (
                "from_seq",
                string(
                    SEQ,
                    "First sequence to verify (decimal); 1 when omitted. A later one is refused: it needs a trusted \
                     head to start from, which no parameter can name yet.",
                ),
            ),
        ]),
    )
}

/// The shape of a failure.
fn failure_schema() -> CValue {
    object(
        &["kind", "reason", "seq", "stream"],
        obj([
            ("stream", string(STREAM, "The verified stream.")),
            (
                "seq",
                obj([
                    ("type", strs(&["string", "null"])),
                    ("description", text("Sequence of the first failure; null when not at an entry.")),
                ]),
            ),
            (
                "kind",
                obj([
                    ("type", text("string")),
                    ("enum", strs(&["hash", "link", "sequence", "blob", "checkpoint"])),
                    ("description", text("What failed.")),
                ]),
            ),
            ("reason", string("^[a-z][a-z_]*$", "Finer reason within the kind.")),
            ("checkpoint", string(ROW_ID, "Checkpoint row id of a checkpoint failure, as stored (untrusted).")),
            (
                "note",
                obj([
                    ("type", text("string")),
                    ("description", text("That a newer version of the program wrote the entry, so it is not damaged.")),
                ]),
            ),
        ]),
    )
}

/// The shape of [`Damage::to_value`].
fn damage_schema() -> CValue {
    let count = |d: &str| string(COUNT, d);
    let list = |items: CValue, d: &str| {
        obj([
            ("type", text("array")),
            ("maxItems", CValue::Num(MAX_NAMED as f64)),
            ("items", items),
            ("description", text(d)),
        ])
    };
    let entries = |what: &str, d: &str| {
        let first = list(string(SEQ, "Sequence of the entry."), "The first of them.");
        let mut out = object(&["count", "first"], obj([("count", count(what)), ("first", first)]));
        if let CValue::Obj(o) = &mut out {
            o.insert("description".to_string(), text(d));
        }
        out
    };
    object(
        &["accepted", "complete", "count", "dependants", "first", "without_payload"],
        obj([
            (
                "accepted",
                entries(
                    "How many entries accepted a loss.",
                    "Entries of journal.accept_loss that name some of the lost entries. The project can be \
                     written, and what is lost stays lost.",
                ),
            ),
            (
                "complete",
                obj([
                    ("type", text("boolean")),
                    (
                        "description",
                        text("False when the journal could not be walked to its end, so there may be more."),
                    ),
                ]),
            ),
            ("count", count("Failures found. An entry that is gone counts as one.")),
            ("first", list(failure_schema(), "The first of them: entries in their order, then other rows.")),
            (
                "dependants",
                entries(
                    "How many entries depend on them.",
                    "Sound entries that name something which a damaged or unreadable entry wrote, or which follow \
                     from an entry whose header is lost.",
                ),
            ),
            (
                "without_payload",
                entries(
                    "How many entries have no payload any more.",
                    "Entries that verify and whose content is not in the project, so that nobody can read it.",
                ),
            ),
        ]),
    )
}

fn verify_result() -> CValue {
    let count = |d: &str| string(COUNT, d);
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["anchor", "checked", "from_seq", "ok"])),
        (
            "properties",
            obj([
                ("ok", obj([("type", text("boolean")), ("description", text("True when the chain verified."))])),
                ("from_seq", string(SEQ, "First sequence verified; 1 for a full verification.")),
                (
                    "anchor",
                    object(
                        &["kind"],
                        obj([
                            (
                                "kind",
                                obj([
                                    ("type", text("string")),
                                    ("enum", strs(&["genesis", "trusted"])),
                                    ("description", text("What the first verified entry links to.")),
                                ]),
                            ),
                            ("seq", string(SEQ, "Sequence of the trusted anchoring entry (from_seq - 1).")),
                        ]),
                    ),
                ),
                ("failure", failure_schema()),
                ("damage", damage_schema()),
                (
                    "checked",
                    object(
                        &["blobs", "checkpoints", "entries", "without_payload"],
                        obj([
                            ("entries", count("Entries checked.")),
                            ("blobs", count("Distinct referenced blobs checked.")),
                            ("checkpoints", count("Checkpoints checked.")),
                            (
                                "last_checkpoint",
                                string(SEQ, "Sequence of the last checkpoint; absent without one and after a failure."),
                            ),
                            (
                                "after_checkpoint",
                                count(
                                    "Entries after the last checkpoint. Nothing in the project tells whether more \
                                     followed and were removed.",
                                ),
                            ),
                            ("without_payload", count("Entries whose payload has been removed.")),
                        ]),
                    ),
                ),
            ]),
        ),
    ])
}

fn list_params() -> CValue {
    object(
        &[],
        obj([
            ("stream", string(STREAM, "Stream to list; the project's Record Journal when omitted.")),
            ("branch", string("^[A-Za-z0-9][A-Za-z0-9._/-]*$", "Only entries on this branch.")),
            ("from_seq", string(SEQ, "First sequence (decimal), inclusive.")),
            ("to_seq", string(SEQ, "Last sequence (decimal), inclusive.")),
            ("command", string("^[a-z0-9]([a-z0-9_.]*[a-z0-9])?@[0-9]{1,5}$", "Only entries of this command ID.")),
            (
                "principal_kind",
                obj([
                    ("type", text("string")),
                    ("enum", strs(&["human", "agent", "script", "service", "device", "system"])),
                    ("description", text("Only entries by this principal kind.")),
                ]),
            ),
            (
                "page_token",
                string("^jl1\\.[0-9a-f]{16}\\.[1-9][0-9]{0,19}$", "Continuation token of the previous page."),
            ),
        ]),
    )
}

/// The schema of an entry header, from the shapes that the header checker reads. It leaves out what
/// depends on the kind or the version of an entry, because a listed header has passed that checker.
/// Names that a person or an agent chose are marked as untrusted; what the checker holds to a narrow
/// alphabet, such as a sequence number or a command ID, is marked as trusted.
fn header_schema() -> CValue {
    shape_schema(&HEADER_SHAPE)
}

fn shape_schema(shape: &ObjectShape) -> CValue {
    let property = |(key, schema): &(&str, &str)| {
        let at = format!("{}/properties/{key}", shape.pointer);
        // A nested object is written as the bare word.
        let quoted = if *schema == "object" { "\"object\"" } else { schema };
        let value = fid_canon::parse(quoted.as_bytes()).map_or(CValue::Bool(false), |v| plain_schema(v, &at));
        ((*key).to_string(), value)
    };
    object(shape.required, CValue::Obj(shape.props.iter().map(property).collect()))
}

/// `schema`, at the pointer `at` of the published schema, without references to it.
fn plain_schema(schema: CValue, at: &str) -> CValue {
    let word = |pattern: &str| {
        let pattern = ("pattern", text(pattern));
        obj([("type", text("string")), pattern, ("x-untrusted", CValue::Bool(false))])
    };
    let CValue::Obj(mut o) = schema else {
        return SHAPES.iter().find(|s| s.pointer == at).map_or(CValue::Bool(false), shape_schema);
    };
    if let Some(CValue::Str(name)) = o.get("$ref") {
        return match name.trim_start_matches("#/$defs/") {
            "digest" => obj([("type", text("string")), ("pattern", text(DIGEST_PATTERN))]),
            "seq" => word(SEQ),
            "u64" => word(COUNT),
            "utc" => word(UTC_PATTERN),
            "ident" => word(IDENT_PATTERN),
            "command_id" => word(COMMAND_ID_PATTERN),
            "algorithm" => word("^[a-z][a-z0-9_.]*@[0-9.]+$"),
            _ => obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))]),
        };
    }
    for (key, value) in &mut o {
        let held = std::mem::replace(value, CValue::Null);
        *value = match (key.as_str(), held) {
            ("items", items) => plain_schema(items, &format!("{at}/items")),
            ("anyOf", CValue::Arr(all)) => CValue::Arr(all.into_iter().map(|v| plain_schema(v, at)).collect()),
            (_, held) => held,
        };
    }
    CValue::Obj(o)
}

fn list_result() -> CValue {
    object(
        &["headers"],
        obj([
            (
                "headers",
                obj([
                    ("type", text("array")),
                    ("maxItems", CValue::Num(1000.0)),
                    ("items", header_schema()),
                    ("description", text("Entry headers in sequence order, at most 1000.")),
                ]),
            ),
            (
                "incomplete",
                obj([
                    ("type", text("string")),
                    ("description", text("Present if the project is damaged: entries may be missing from the list.")),
                ]),
            ),
            ("next", string("^jl1\\.[0-9a-f]{16}\\.[1-9][0-9]{0,19}$", "Token of the next page, when there is one.")),
        ]),
    )
}

/// The registry definitions of `journal.verify_chain@1` and `journal.list_entries@1`, both
/// R0 and D0 on the CLI and MCP (REQ-006), built through [`CommandDef::from_value`].
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let specs = [
        (
            VERIFY_CHAIN,
            "Verify journal chain",
            "Recomputes every entry hash and checks every link, sequence step, referenced blob and checkpoint; \
             reports the first failure (stream, sequence, kind) or success with counts.",
            verify_params(),
            verify_result(),
        ),
        (
            LIST_ENTRIES,
            "List journal entries",
            "Lists entry headers in sequence order filtered by stream, branch, sequence range, command and \
             principal kind, at most 1000 per page with a continuation token.",
            list_params(),
            list_result(),
        ),
    ];
    let reads: Result<Vec<_>, _> = specs
        .into_iter()
        .map(|(id, title, description, params, result)| {
            CommandDef::from_value(obj([
                ("id", text(id)),
                ("major", CValue::Num(1.0)),
                ("title", text(title)),
                ("description", text(description)),
                ("params_schema", params),
                ("result_schema", result),
                ("side_effect", text("R0")),
                ("mcp_projection", text("exposed")),
                ("determinism", text("D0")),
                ("idempotency", text("natural")),
                ("fs_effect", text("none")),
                ("undo", text("not_undoable")),
                ("preconditions", CValue::Arr(Vec::new())),
                ("effects", CValue::Arr(Vec::new())),
                ("algorithms", CValue::Arr(Vec::new())),
                ("exposure", strs(&["cli", "mcp"])),
                ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
                ("human_only", CValue::Bool(false)),
                ("network", text("none")),
                ("web", text("available")),
                ("cli_bare", CValue::Bool(false)),
            ]))
        })
        .collect();
    let mut defs = reads?;
    defs.push(accept_loss_def()?);
    Ok(defs)
}

fn accept_loss_def() -> Result<CommandDef, DefError> {
    let last = string(SEQ, "The last entry that is there, as the refusal of the project names it.");
    let mut params = object(&["last_entry"], obj([("last_entry", last)]));
    if let CValue::Obj(o) = &mut params {
        o.insert("examples".to_string(), CValue::Arr(vec![obj([("last_entry", text("41"))])]));
    }
    let result = object(
        &["known_lost", "last_entry"],
        obj([
            ("known_lost", string(COUNT, "How many lost entries something in the project still names.")),
            ("last_entry", string(SEQ, "The last entry that was there.")),
        ]),
    );
    CommandDef::from_value(obj([
        ("id", text(super::loss::ACCEPT_LOSS)),
        ("major", CValue::Num(1.0)),
        ("title", text("Go on without lost entries")),
        (
            "description",
            text(
                "For a project whose last entries are lost, so that it is not written to: records what is known of \
                 them in a new entry, after which the project can be written again. Nothing is restored. A sound \
                 copy of the project is the better way.",
            ),
        ),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[super::loss::LOST_ENTRIES_ACCEPTED])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-23"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::holds_nothing;
    use std::io::{Error, ErrorKind};
    use std::path::Path;

    /// What can be over the next time is not called damage, which would send somebody to look for a sound copy.
    #[test]
    fn a_file_that_cannot_be_read_now_is_not_damaged() {
        let file = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        for kind in
            [ErrorKind::PermissionDenied, ErrorKind::TimedOut, ErrorKind::OutOfMemory, ErrorKind::HostUnreachable]
        {
            assert!(!holds_nothing(file, &Error::from(kind)), "{kind}");
        }
        #[cfg(unix)]
        for (code, damaged) in [(24, false), (23, false), (12, false), (110, false), (5, true)] {
            assert_eq!(holds_nothing(file, &Error::from_raw_os_error(code)), damaged, "{code}");
        }
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(holds_nothing(folder, &Error::from(ErrorKind::Other)));
    }
}
