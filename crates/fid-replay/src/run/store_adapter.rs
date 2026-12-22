//! Strictly read-only `fid-store` + `BlobStore` adapters for `CORE.RPL.EXEC.LOOP`
//! (`#[cfg(feature = "store")]`).
//!
//! Opens no write transactions and provides no write methods: works directly on a
//! [`fid_store::Store`] opened with [`fid_store::OpenMode::Read`].

use std::collections::BTreeMap;

use fid_canon::{parse_with_limits, to_canonical_bytes, MAX_DEPTH};
use fid_journal::verify::MAX_PAYLOAD_BYTES;
use fid_journal::{
    parse_digest, validate_header_value, EntryHeader, Field, HeaderBody, ObservedInput, ReplayRecord, FIRST_SEQ,
    GENESIS_PREV, MAX_HEADER_BYTES, ROLE_PAYLOAD,
};
use fid_store::cas::{BlobStore, CasError, CHUNK_SIZE};
use fid_store::Store;
use fid_types::Digest;

use crate::subst::{BlobSource, ObservationKind, RecordedObservation, Storage, MAX_STEPS};

use super::bus::SpanSource;
use super::types::{payload_from_value, RecordedOutput, ReplayEntry, RunError, Span};

type Bytes = Option<Vec<u8>>;
type StoredEntryRow = (i64, Bytes, Bytes, Bytes, Bytes, Bytes, Bytes);
type LoadedRow = (EntryHeader, Option<String>);
type ReadRowsOutcome = Result<Vec<LoadedRow>, RunError>;

const RANGE_ROWS_SQL: &str = concat!(
    "SELECT seq, ",
    "CASE WHEN typeof(hash) = 'text' THEN substr(CAST(hash AS BLOB), 1, 72) ELSE NULL END, ",
    "CASE WHEN typeof(stream) = 'text' THEN substr(CAST(stream AS BLOB), 1, 65) ELSE NULL END, ",
    "CASE WHEN typeof(branch) = 'text' THEN substr(CAST(branch AS BLOB), 1, 1048577) ELSE NULL END, ",
    "CASE WHEN typeof(kind) = 'text' THEN substr(CAST(kind AS BLOB), 1, 18) ELSE NULL END, ",
    "CASE WHEN typeof(prev_hash) = 'text' THEN substr(CAST(prev_hash AS BLOB), 1, 72) ELSE NULL END, ",
    "CASE WHEN typeof(header) = 'blob' AND length(CAST(header AS BLOB)) <= ?3 ",
    "THEN header ELSE NULL END ",
    "FROM entries ",
    "WHERE seq >= ?1 AND seq <= ?2 ",
    "ORDER BY seq ASC"
);

const PAYLOAD_REF_SQL: &str = concat!(
    "SELECT CASE WHEN typeof(digest) = 'text' THEN substr(CAST(digest AS BLOB), 1, 72) ELSE NULL END ",
    "FROM entry_blobs ",
    "WHERE typeof(entry_hash) = 'text' AND entry_hash = ?1 ",
    "AND typeof(role) = 'text' AND role = ?2 ",
    "LIMIT 2"
);

const SINGLE_ROW_SQL: &str = concat!(
    "SELECT seq, ",
    "CASE WHEN typeof(hash) = 'text' THEN substr(CAST(hash AS BLOB), 1, 72) ELSE NULL END, ",
    "CASE WHEN typeof(stream) = 'text' THEN substr(CAST(stream AS BLOB), 1, 65) ELSE NULL END, ",
    "CASE WHEN typeof(branch) = 'text' THEN substr(CAST(branch AS BLOB), 1, 1048577) ELSE NULL END, ",
    "CASE WHEN typeof(kind) = 'text' THEN substr(CAST(kind AS BLOB), 1, 18) ELSE NULL END, ",
    "CASE WHEN typeof(prev_hash) = 'text' THEN substr(CAST(prev_hash AS BLOB), 1, 72) ELSE NULL END, ",
    "CASE WHEN typeof(header) = 'blob' AND length(CAST(header AS BLOB)) <= ?2 ",
    "THEN header ELSE NULL END ",
    "FROM entries ",
    "WHERE seq = ?1 ",
    "LIMIT 1"
);

fn strict_text_col(v: Bytes, seq: u64, col: &str) -> Result<String, RunError> {
    let Some(bytes) = v else {
        return Err(RunError::SpanInvalid(format!("entry {seq}: stored column {col:?} is missing or non-text")));
    };
    String::from_utf8(bytes)
        .map_err(|_| RunError::SpanInvalid(format!("entry {seq}: stored column {col:?} is not valid UTF-8")))
}

fn decode_and_verify_row(row: StoredEntryRow) -> Result<(u64, EntryHeader), RunError> {
    let (seq_i64, hash_bytes, stream_bytes, branch_bytes, kind_bytes, prev_bytes, maybe_header) = row;
    let seq =
        u64::try_from(seq_i64).map_err(|_| RunError::SpanInvalid(format!("negative entry sequence {seq_i64}")))?;
    if seq < FIRST_SEQ {
        return Err(RunError::SpanInvalid(format!("entry seq {seq} is below FIRST_SEQ ({FIRST_SEQ})")));
    }
    let Some(header_bytes) = maybe_header else {
        return Err(RunError::SpanInvalid(format!(
            "entry {seq}: header is missing, non-blob, or exceeds {MAX_HEADER_BYTES} bytes"
        )));
    };
    let hdr_val = parse_with_limits(&header_bytes, MAX_HEADER_BYTES, MAX_DEPTH)
        .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: header json: {e}")))?;
    if to_canonical_bytes(&hdr_val).ok().as_deref() != Some(header_bytes.as_slice()) {
        return Err(RunError::SpanInvalid(format!("entry {seq}: header bytes are not canonical RFC 8785")));
    }
    validate_header_value(&hdr_val)
        .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: header schema invalid: {e}")))?;
    let header = EntryHeader::from_value(&hdr_val)
        .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: header invalid: {e}")))?;
    header.verify_hash().map_err(|e| RunError::SpanInvalid(format!("entry {seq}: header hash check failed: {e}")))?;

    let hash_col = strict_text_col(hash_bytes, seq, "hash")?;
    let stream_col = strict_text_col(stream_bytes, seq, "stream")?;
    let branch_col = strict_text_col(branch_bytes, seq, "branch")?;
    let kind_col = strict_text_col(kind_bytes, seq, "kind")?;
    let prev_col = strict_text_col(prev_bytes, seq, "prev_hash")?;

    if header.seq != seq
        || parse_digest(&hash_col) != Some(header.hash)
        || stream_col != header.stream
        || branch_col != header.branch
        || kind_col != header.kind().as_str()
        || parse_digest(&prev_col) != Some(header.prev)
    {
        return Err(RunError::SpanInvalid(format!("entry {seq}: stored columns disagree with verified header")));
    }
    if (seq == FIRST_SEQ) != (header.prev == GENESIS_PREV) {
        return Err(RunError::SpanInvalid(format!(
            "entry {seq}: genesis prev rule violated (seq={seq}, prev={})",
            header.prev
        )));
    }
    if seq == FIRST_SEQ && header.logical_parent.is_some() {
        return Err(RunError::SpanInvalid(format!("entry {seq}: genesis entry must not have a logical_parent")));
    }
    Ok((seq, header))
}

/// Read-only [`SpanSource`] reading verified headers and optional detached payloads from a
/// [`fid_store::Store`] and its [`BlobStore`] (`REQ-004`, `AC-1`).
pub struct StoreSpanSource<'a> {
    store: &'a Store,
    blobs: &'a BlobStore,
    max_steps: usize,
    trust_unrecorded: bool,
}

impl<'a> StoreSpanSource<'a> {
    pub fn new(store: &'a Store, blobs: &'a BlobStore) -> Self {
        Self { store, blobs, max_steps: MAX_STEPS, trust_unrecorded: false }
    }

    pub fn from_store(store: &'a Store) -> Self {
        Self { store, blobs: store.blobs(), max_steps: MAX_STEPS, trust_unrecorded: false }
    }

    /// Takes entries without a replay record as entries that observed nothing. Only a test that
    /// wrote its entries itself can know that; any other replay would report entries of older
    /// programs as identical although nobody recorded what they read.
    #[cfg(feature = "test-support")]
    pub fn trusting_unrecorded(mut self) -> Self {
        self.trust_unrecorded = true;
        self
    }

    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.max_steps = max_steps.min(MAX_STEPS);
        self
    }

    /// Current row count on `branch` in the source SQLite database (read-only).
    pub fn branch_entry_count(&self, branch: &str) -> Result<u64, RunError> {
        let count: i64 = self
            .store
            .read(|conn| {
                conn.query_row(
                    "SELECT count(*) FROM entries WHERE typeof(branch) = 'text' AND branch = ?1",
                    [branch],
                    |r| r.get::<_, i64>(0),
                )
            })
            .map_err(|e| RunError::Storage(format!("count branch entries: {e}")))?;
        u64::try_from(count).map_err(|_| RunError::Storage("negative entry count".into()))
    }

    /// Hash of the highest-sequence entry on `branch` in the source SQLite database (read-only).
    pub fn branch_head_hash(&self, branch: &str) -> Result<Option<Digest>, RunError> {
        let raw: Option<Bytes> = self
            .store
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT CASE WHEN typeof(hash) = 'text' THEN substr(CAST(hash AS BLOB), 1, 72) ELSE NULL END \
                     FROM entries WHERE typeof(branch) = 'text' AND branch = ?1 ORDER BY seq DESC LIMIT 1",
                )?;
                let mut rows = stmt.query([branch])?;
                match rows.next()? {
                    Some(row) => Ok(Some(row.get::<_, Bytes>(0)?)),
                    None => Ok(None),
                }
            })
            .map_err(|e| RunError::Storage(format!("read branch head: {e}")))?;
        match raw {
            None => Ok(None),
            Some(None) => Err(RunError::SpanInvalid("head hash column in store is missing or non-text".into())),
            Some(Some(bytes)) => {
                let s = String::from_utf8(bytes)
                    .map_err(|_| RunError::SpanInvalid("head hash column in store is not valid UTF-8".into()))?;
                let d = Digest::parse(&s)
                    .map_err(|_| RunError::SpanInvalid(format!("invalid head hash digest in store: {s:?}")))?;
                Ok(Some(d))
            }
        }
    }
}

impl SpanSource for StoreSpanSource<'_> {
    fn entries(&self, span: &Span) -> Result<Vec<ReplayEntry>, RunError> {
        span.validate()?;
        let Ok(from_i64) = i64::try_from(span.from_seq) else {
            span.verify_coverage(None, None)?;
            return Ok(Vec::new());
        };
        let to_i64 = i64::try_from(span.to_seq).unwrap_or(i64::MAX);
        let max_hdr_i64 = i64::try_from(MAX_HEADER_BYTES).unwrap_or(i64::MAX);

        let verified_rows: Vec<LoadedRow> = self
            .store
            .read(|conn| -> Result<ReadRowsOutcome, _> {
                let mut range_stmt = conn.prepare(RANGE_ROWS_SQL)?;
                let mut prev_stmt = conn.prepare(SINGLE_ROW_SQL)?;
                let mut ref_stmt = conn.prepare(PAYLOAD_REF_SQL)?;

                let mut loaded: Vec<LoadedRow> = Vec::new();
                let mut prev: Option<(u64, fid_canon::Digest)> = None;
                let mut expected_stream: Option<String> = None;
                let mut branch_count: usize = 0;
                let mut other_count: usize = 0;
                let mut first_seq: Option<u64> = None;

                // Stream physical rows one-by-one in strictly ascending `seq` order with O(1)
                // extra memory (never filtering on the unauthenticated SQLite `branch` column
                // and never allocating a gap buffer proportional to `seq - prev_seq`).
                let mut rows = range_stmt.query((from_i64, to_i64, max_hdr_i64))?;
                while let Some(r) = rows.next()? {
                    let raw_row: StoredEntryRow =
                        (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?);
                    let (seq, header) = match decode_and_verify_row(raw_row) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };

                    match expected_stream.as_deref() {
                        None => expected_stream = Some(header.stream.clone()),
                        Some(s) if s != header.stream => {
                            return Ok(Err(RunError::SpanInvalid(format!(
                                "entry {seq}: stream {:?} disagrees with span stream {:?}",
                                header.stream, s
                            ))));
                        }
                        Some(_) => {}
                    }

                    if prev.is_none() {
                        if seq > FIRST_SEQ {
                            let pred_seq = seq - 1;
                            let Ok(pred_i64) = i64::try_from(pred_seq) else {
                                return Ok(Err(RunError::SpanInvalid(format!(
                                    "entry {seq}: predecessor sequence {pred_seq} out of SQLite i64 range"
                                ))));
                            };
                            let mut pred_rows = prev_stmt.query_map((pred_i64, max_hdr_i64), |pr| {
                                Ok((pr.get(0)?, pr.get(1)?, pr.get(2)?, pr.get(3)?, pr.get(4)?, pr.get(5)?, pr.get(6)?))
                            })?;
                            let Some(pred_row) = pred_rows.next().transpose()? else {
                                return Ok(Err(RunError::SpanInvalid(format!(
                                    "entry {seq}: missing physical predecessor at seq {pred_seq}"
                                ))));
                            };
                            let (got_pred_seq, pred_hdr) = match decode_and_verify_row(pred_row) {
                                Ok(v) => v,
                                Err(e) => return Ok(Err(e)),
                            };
                            if got_pred_seq != pred_seq {
                                return Ok(Err(RunError::SpanInvalid(format!(
                                    "entry {seq}: unexpected predecessor seq {got_pred_seq} (expected {pred_seq})"
                                ))));
                            }
                            if pred_hdr.stream != header.stream {
                                return Ok(Err(RunError::SpanInvalid(format!(
                                    "entry {pred_seq}: predecessor stream {:?} disagrees with span stream {:?}",
                                    pred_hdr.stream, header.stream
                                ))));
                            }
                            if pred_seq >= span.from_seq {
                                return Ok(Err(RunError::SpanInvalid(format!(
                                    "entry {seq}: omitted physical entry at seq {pred_seq}"
                                ))));
                            }
                            if header.prev != pred_hdr.hash {
                                return Ok(Err(RunError::SpanInvalid(format!(
                                    "entry {seq}: broken prev link to physical predecessor {pred_seq} (expected {}, found {})",
                                    pred_hdr.hash, header.prev
                                ))));
                            }
                        }
                    } else if let Some((prev_seq, prev_hash)) = prev {
                        if seq <= prev_seq {
                            return Ok(Err(RunError::SpanInvalid(format!(
                                "entry {seq}: non-monotonic or duplicate sequence after {prev_seq}"
                            ))));
                        }
                        if prev_seq.checked_add(1) != Some(seq) {
                            let missing_seq = prev_seq.saturating_add(1);
                            return Ok(Err(RunError::SpanInvalid(format!(
                                "entry {seq}: missing physical chain entry at seq {missing_seq}"
                            ))));
                        }
                        if header.prev != prev_hash {
                            return Ok(Err(RunError::SpanInvalid(format!(
                                "entry {seq}: broken physical prev link (expected {prev_hash}, found {})",
                                header.prev
                            ))));
                        }
                    }

                    first_seq.get_or_insert(seq);
                    if header.branch == span.branch {
                        branch_count = branch_count.saturating_add(1);
                        if branch_count > self.max_steps {
                            return Ok(Err(RunError::LimitExceeded(format!(
                                "span {}..={} on branch {:?} exceeds max_steps ({})",
                                span.from_seq, span.to_seq, span.branch, self.max_steps
                            ))));
                        }

                        let hash_str = header.hash.to_string();
                        let ref_mapped =
                            ref_stmt.query_map((hash_str.as_str(), ROLE_PAYLOAD), |rr| rr.get::<_, Bytes>(0))?;
                        let mut payload_refs: Vec<Bytes> = Vec::new();
                        for item in ref_mapped {
                            payload_refs.push(item?);
                        }
                        if payload_refs.len() > 1 {
                            return Ok(Err(RunError::SpanInvalid(format!(
                                "entry {seq}: duplicate payload reference"
                            ))));
                        }
                        let maybe_payload_digest = match payload_refs.into_iter().next() {
                            None => None,
                            Some(Some(bytes)) => match String::from_utf8(bytes) {
                                Ok(s) => Some(s),
                                Err(_) => {
                                    return Ok(Err(RunError::SpanInvalid(format!(
                                        "entry {seq}: payload digest column is not valid UTF-8"
                                    ))));
                                }
                            },
                            Some(None) => {
                                return Ok(Err(RunError::SpanInvalid(format!(
                                    "entry {seq}: payload digest column is missing or non-text"
                                ))));
                            }
                        };

                        prev = Some((seq, header.hash));
                        loaded.push((header, maybe_payload_digest));
                    } else {
                        other_count = other_count.saturating_add(1);
                        if other_count > self.max_steps {
                            return Ok(Err(RunError::LimitExceeded(format!(
                                "inter-branch physical chain scan exceeds max_steps ({})",
                                self.max_steps
                            ))));
                        }
                        prev = Some((seq, header.hash));
                    }
                }

                if let Err(e) = span.verify_coverage(first_seq, prev.map(|(seq, _)| seq)) {
                    return Ok(Err(e));
                }
                Ok(Ok(loaded))
            })
            .map_err(|e| RunError::Storage(format!("read span entries: {e}")))??;

        let max_payload_u64 = u64::try_from(MAX_PAYLOAD_BYTES).unwrap_or(CHUNK_SIZE).min(CHUNK_SIZE);
        let max_payload = usize::try_from(max_payload_u64).unwrap_or(MAX_PAYLOAD_BYTES);
        let mut out = Vec::with_capacity(verified_rows.len());

        for (header, maybe_payload_digest) in verified_rows {
            let seq = header.seq;
            let payload = match maybe_payload_digest {
                None => None,
                Some(ref raw_digest) => {
                    let pd = Digest::parse(raw_digest).map_err(|_| {
                        RunError::SpanInvalid(format!("entry {seq}: bad payload digest {raw_digest:?}"))
                    })?;
                    match self.blobs.read_object(&pd, max_payload_u64) {
                        Ok(bytes) => {
                            let val = parse_with_limits(&bytes, max_payload, MAX_DEPTH)
                                .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: payload json: {e}")))?;
                            if to_canonical_bytes(&val).ok().as_deref() != Some(bytes.as_slice()) {
                                return Err(RunError::SpanInvalid(format!(
                                    "entry {seq}: payload bytes are not canonical RFC 8785"
                                )));
                            }
                            Some(payload_from_value(&val)?)
                        }
                        Err(CasError::NotFound(_)) => None,
                        Err(CasError::Integrity(detail)) => {
                            return Err(RunError::SpanInvalid(format!(
                                "entry {seq}: payload blob failed integrity check: {detail}"
                            )));
                        }
                        Err(e) => {
                            return Err(RunError::Storage(format!("entry {seq}: read payload blob: {e}")));
                        }
                    }
                }
            };

            let mut entry = ReplayEntry {
                header,
                payload,
                recorded_outputs: Vec::new(),
                recorded_decisions: Vec::new(),
                recorded_limits: Vec::new(),
                observations: Vec::new(),
                inline_observations: BTreeMap::new(),
            };
            apply_record(&mut entry, self.trust_unrecorded)?;
            out.push(entry);
        }

        Ok(out)
    }
}

/// Fills `entry` from its replay record (D-076). The payload is checked against the header's
/// commitments by the loop, before anything of it is used. A command entry without a record, or
/// with a gap, gets the marker that makes its step `NOT_REPLAYABLE`.
fn apply_record(entry: &mut ReplayEntry, trust_unrecorded: bool) -> Result<(), RunError> {
    let HeaderBody::Command(command) = &entry.header.body else { return Ok(()) };
    let Some(payload) = &entry.payload else { return Ok(()) };
    let seq = entry.header.seq;
    let bad = |e: &dyn std::fmt::Display| RunError::SpanInvalid(format!("entry {seq}: replay record: {e}"));
    let record = match payload.values.get(&Field::Replay) {
        Some(value) => ReplayRecord::from_value(value).map_err(|e| bad(&e))?,
        None if trust_unrecorded => return Ok(()),
        None => {
            let (marker, bytes) = RecordedObservation::unrecorded("");
            entry.inline_observations.insert(marker.digest, bytes);
            entry.observations.push(marker);
            return Ok(());
        }
    };
    if !record.is_complete() {
        let gaps: Vec<&str> = record.gaps.iter().map(String::as_str).collect();
        let (marker, bytes) = RecordedObservation::unrecorded(&gaps.join(","));
        entry.inline_observations.insert(marker.digest, bytes);
        entry.observations.push(marker);
        return Ok(());
    }
    for o in &record.observations {
        let kind = ObservationKind::parse(o.kind()).map_err(|e| bad(&e))?;
        let digest = Digest::from_bytes(o.digest().map_err(|e| bad(&e))?.0);
        let storage = match o {
            ObservedInput::Blob { .. } => Storage::Blob,
            ObservedInput::Inline { .. } => {
                if let Some(bytes) = o.inline_bytes().map_err(|e| bad(&e))? {
                    entry.inline_observations.insert(digest, bytes);
                }
                Storage::Inline
            }
        };
        entry.observations.push(RecordedObservation { kind, digest, storage });
    }
    if !record.values.is_empty() {
        let value_of: BTreeMap<&str, f64> = record.values.iter().map(|v| (v.entity.as_str(), v.value)).collect();
        entry.recorded_outputs = command
            .outputs
            .iter()
            .map(|o| {
                let entity = o.entity.as_deref();
                let value = entity.and_then(|e| value_of.get(e)).copied();
                RecordedOutput::new(entity.unwrap_or("output"), value, Digest::from_bytes(o.digest.0))
            })
            .collect();
    }
    entry.recorded_decisions = record.decisions;
    Ok(())
}

/// Read-only [`BlobSource`] adapter backed by a [`fid_store::BlobStore`].
pub struct StoreBlobSource<'a> {
    blobs: &'a BlobStore,
    max_bytes: u64,
}

impl<'a> StoreBlobSource<'a> {
    pub fn new(blobs: &'a BlobStore) -> Self {
        Self { blobs, max_bytes: CHUNK_SIZE }
    }

    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }
}

impl BlobSource for StoreBlobSource<'_> {
    fn get(&self, digest: &Digest) -> Option<Vec<u8>> {
        self.blobs.read_object(digest, self.max_bytes).ok()
    }
}
