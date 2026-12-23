//! Journal segment and checkpoint choice (spec node `TRUST.PKG.CONTENT.JSEG`).
//!
//! [`choose`] takes the journal entries that produced the included results and returns the
//! slice of the journal a verifier needs offline:
//!
//! - **Start:** the latest checkpoint at or before the earliest referenced entry; without one,
//!   the nearest `session_header` at or before it.
//! - **End:** the latest referenced entry.
//! - **Between:** every entry of the stream, whatever its branch. `prev` links run across the
//!   whole stream, so leaving out another branch's entry would break the chain.
//!
//! Numbers are sequence numbers, which start at 1. A checkpoint file is named by the sequence
//! it anchors.
//!
//! A redacted field loses its body **and its salt**: with the salt, a short body could be
//! guessed from the commitment. The commitment stays in the header, so the entry hash is
//! unchanged.
//!
//! The source is not trusted to be intact. Every entry must follow its predecessor and match
//! its stored hash, every body must match its commitment, and a body that is gone must be marked as
//! redacted; otherwise nothing is exported, so a damaged journal cannot pass for a redacted one.
//! Only entries in the chosen range are read.

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_types::Digest;
use sha2::{Digest as Sha2Digest, Sha256};

use crate::container::MemberInput;
use crate::error::{kept, PkgError};
use crate::manifest::JSON_MEDIA_TYPE;
use crate::path::PkgPath;

/// Package path of the segment.
pub const SEGMENT_PATH: &str = "journal/segment.jsonl";
/// Media type of the segment.
pub const SEGMENT_MEDIA_TYPE: &str = "application/x-ndjson";
const SALT_BYTES: usize = 16;

/// The journal entry behind one included result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRef {
    /// Result identifier, named in errors.
    pub record: String,
    /// The record's journal entry hash.
    pub entry: Digest,
}

/// Where an entry lies.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EntryPosition {
    pub stream: String,
    pub branch: String,
    pub seq: u64,
}

/// A stored checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorBytes {
    pub seq: u64,
    /// Hash of the entry at `seq`.
    pub head: Digest,
    /// The checkpoint file (plain or in its signature envelope), in RFC 8785 form.
    pub bytes: Vec<u8>,
}

/// One entry as the journal holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceEntry {
    /// The header, including `hash`.
    pub header: CValue,
    /// `{"salts": {field: hex}, field: body, ...}`, or `None` when nothing was detached.
    pub payload: Option<CValue>,
    /// Fields marked as redacted. Their bodies may be absent already; no other committed field may.
    pub redacted: BTreeSet<String>,
}

/// What [`choose`] needs to read from a journal.
pub trait JournalRead {
    /// The position of an entry, or `None` if the journal does not hold it.
    fn position(&self, entry: &Digest) -> Result<Option<EntryPosition>, PkgError>;
    /// The checkpoint of `stream` with the greatest sequence not above `seq`.
    fn checkpoint_at_or_before(&self, stream: &str, seq: u64) -> Result<Option<AnchorBytes>, PkgError>;
    /// The sequence of the nearest `session_header` of `stream` not above `seq`.
    fn session_header_at_or_before(&self, stream: &str, seq: u64) -> Result<Option<u64>, PkgError>;
    /// Hands over the entries of `stream` from `first` through `last` in sequence order,
    /// stopping at the first error `each` returns.
    fn read_range(
        &self,
        stream: &str,
        first: u64,
        last: u64,
        each: &mut dyn FnMut(SourceEntry) -> Result<(), PkgError>,
    ) -> Result<(), PkgError>;
}

/// The chosen slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalSegment {
    pub stream: String,
    /// Branch of the referenced entries. Entries of other branches in between are included.
    pub branch: String,
    pub first_seq: u64,
    pub last_seq: u64,
    /// `{"header": ..., "payload": ...}` in RFC 8785 form, without line ends.
    pub entries: Vec<Vec<u8>>,
    /// Anchoring checkpoints as (sequence, file bytes).
    pub checkpoints: Vec<(u64, Vec<u8>)>,
}

impl JournalSegment {
    /// The package members `journal/segment.jsonl` and `journal/checkpoints/<seq>.json`.
    pub fn into_members(self) -> Result<Vec<MemberInput>, PkgError> {
        let mut body = Vec::with_capacity(self.entries.iter().map(|e| e.len().saturating_add(1)).sum());
        for entry in &self.entries {
            body.extend_from_slice(entry);
            body.push(b'\n');
        }
        let mut out =
            vec![MemberInput { path: PkgPath::parse(SEGMENT_PATH)?, media_type: SEGMENT_MEDIA_TYPE.to_owned(), body }];
        for (seq, body) in self.checkpoints {
            out.push(MemberInput {
                path: PkgPath::parse(&format!("journal/checkpoints/{seq}.json"))?,
                media_type: JSON_MEDIA_TYPE.to_owned(),
                body,
            });
        }
        Ok(out)
    }
}

/// Chooses the journal segment for `records` (see the module documentation).
///
/// Errors: [`PkgError::EntryMissing`] for an unknown entry, [`PkgError::SegmentSplit`] when the
/// entries lie on more than one stream or branch, and [`PkgError::SchemaInvalid`] when there is
/// nothing to anchor the segment or the journal fails its own integrity rules.
pub fn choose(journal: &dyn JournalRead, records: &[EntryRef]) -> Result<JournalSegment, PkgError> {
    choose_from(journal, records, false)
}

/// [`choose`] for entries on any branches of one stream: a value that came with a promotion was made on the branch of
/// its source. [`JournalSegment::branch`] is then that of the latest one.
pub fn choose_across_branches(journal: &dyn JournalRead, records: &[EntryRef]) -> Result<JournalSegment, PkgError> {
    choose_from(journal, records, true)
}

fn choose_from(journal: &dyn JournalRead, records: &[EntryRef], across: bool) -> Result<JournalSegment, PkgError> {
    let mut latest: Option<(u64, String)> = None;
    let mut places: BTreeSet<(String, String)> = BTreeSet::new();
    let mut range: Option<(u64, u64)> = None;
    for r in records {
        let Some(at) = journal.position(&r.entry)? else {
            return Err(PkgError::EntryMissing { record: kept(&r.record), entry: r.entry });
        };
        range = Some(range.map_or((at.seq, at.seq), |(lo, hi)| (lo.min(at.seq), hi.max(at.seq))));
        if latest.as_ref().is_none_or(|(seq, _)| *seq < at.seq) {
            latest = Some((at.seq, at.branch.clone()));
        }
        places.insert((at.stream, at.branch));
    }
    let streams: BTreeSet<&String> = places.iter().map(|(stream, _)| stream).collect();
    if streams.len() > 1 || (!across && places.len() > 1) {
        return Err(PkgError::SegmentSplit(places.iter().map(|(s, b)| kept(&format!("{s}/{b}"))).collect()));
    }
    let (Some((stream, _)), Some((_, branch)), Some((earliest, last_seq))) = (places.pop_first(), latest, range) else {
        return Err(PkgError::schema("no included record names a journal entry"));
    };

    let anchor = journal.checkpoint_at_or_before(&stream, earliest)?;
    let first_seq = match &anchor {
        Some(cp) => cp.seq,
        None => journal.session_header_at_or_before(&stream, earliest)?.ok_or_else(|| {
            PkgError::schema(format!("neither a checkpoint nor a session header comes before entry {earliest}"))
        })?,
    };
    if first_seq == 0 || first_seq > earliest {
        return Err(PkgError::schema(format!("the segment cannot start at entry {first_seq}")));
    }

    let mut walk = Walk { stream: &stream, next: first_seq, prev: None, entries: Vec::new() };
    journal.read_range(&stream, first_seq, last_seq, &mut |entry| walk.push(entry, last_seq))?;
    if walk.next != last_seq.saturating_add(1) {
        return Err(PkgError::schema(format!("the journal ends before entry {last_seq}")));
    }
    let mut checkpoints = Vec::new();
    let entries = walk.entries;
    if let Some(cp) = anchor {
        let first = entries.first().and_then(|(hash, _)| *hash);
        if first != Some(cp.head) {
            return Err(PkgError::schema(format!("checkpoint {} does not match the entry it anchors", cp.seq)));
        }
        canonical_or_err(&cp.bytes, cp.seq)?;
        checkpoints.push((cp.seq, cp.bytes));
    }
    let entries = entries.into_iter().map(|(_, bytes)| bytes).collect();
    Ok(JournalSegment { stream, branch, first_seq, last_seq, entries, checkpoints })
}

fn canonical_or_err(bytes: &[u8], seq: u64) -> Result<(), PkgError> {
    let same = parse(bytes).ok().and_then(|v| to_canonical_bytes(&v).ok()).is_some_and(|c| c == bytes);
    if same {
        Ok(())
    } else {
        Err(PkgError::schema(format!("checkpoint {seq} is not in canonical form")))
    }
}

struct Walk<'a> {
    stream: &'a str,
    next: u64,
    prev: Option<Digest>,
    /// The hash is kept for the first entry only.
    entries: Vec<(Option<Digest>, Vec<u8>)>,
}

impl Walk<'_> {
    fn push(&mut self, entry: SourceEntry, last: u64) -> Result<(), PkgError> {
        let at = self.next;
        let bad = |why: &str| PkgError::schema(format!("journal entry {at}: {why}"));
        if at > last {
            return Err(bad("the journal returned more than it was asked for"));
        }
        let CValue::Obj(header) = &entry.header else { return Err(bad("the header is not an object")) };
        if text(header, "seq") != Some(at.to_string()) {
            return Err(bad("sequence numbers are not consecutive"));
        }
        if text(header, "stream").as_deref() != Some(self.stream) {
            return Err(bad("the entry belongs to another stream"));
        }
        let hash = digest(header, "hash").ok_or_else(|| bad("the entry hash is missing"))?;
        let mut unhashed = header.clone();
        unhashed.remove("hash");
        if canonical(&CValue::Obj(unhashed)).map(|b| Digest::from_bytes(digest_bytes(&b).0))? != hash {
            return Err(bad("the header does not match its hash"));
        }
        if self.prev.is_some_and(|p| digest(header, "prev") != Some(p)) {
            return Err(bad("the entry does not link to the one before it"));
        }

        let held = match &entry.payload {
            Some(CValue::Obj(fields)) => Some(fields),
            _ => None,
        };
        let lost = |f: &&&str| !entry.redacted.contains(**f) && !held.is_some_and(|h| h.contains_key(**f));
        if let Some(field) = FIELDS.iter().filter(|f| committed(header, f)).find(lost) {
            return Err(bad(&format!("the body of {field} is missing and not marked as redacted")));
        }

        let mut line = BTreeMap::new();
        if let Some(payload) = entry.payload {
            line.insert("payload".to_owned(), CValue::Obj(shipped(header, payload, &entry.redacted, &bad)?));
        }
        line.insert("header".to_owned(), entry.header);
        let keep = self.entries.is_empty().then_some(hash);
        self.entries.push((keep, canonical(&CValue::Obj(line))?));
        self.prev = Some(hash);
        self.next = at.checked_add(1).ok_or_else(|| bad("the sequence number is too large"))?;
        Ok(())
    }
}

/// The payload without its redacted fields. Every remaining body is checked against its
/// commitment, and a field the header does not commit to is refused: it could be unredacted
/// content that nobody would notice.
fn shipped(
    header: &BTreeMap<String, CValue>,
    payload: CValue,
    redacted: &BTreeSet<String>,
    bad: &dyn Fn(&str) -> PkgError,
) -> Result<BTreeMap<String, CValue>, PkgError> {
    let CValue::Obj(mut fields) = payload else { return Err(bad("the payload is not an object")) };
    let Some(CValue::Obj(mut salts)) = fields.remove("salts") else {
        return Err(bad("the payload has no salts"));
    };
    fields.retain(|name, _| !redacted.contains(name));
    salts.retain(|name, _| fields.contains_key(name));
    for (name, body) in &fields {
        let want = commitment(header, name).ok_or_else(|| bad("a payload field has no commitment"))?;
        let salt = salts.get(name).and_then(salt_bytes).ok_or_else(|| bad("a payload salt is missing or malformed"))?;
        let mut hasher = Sha256::new();
        hasher.update(salt);
        hasher.update(canonical(body)?);
        let got: [u8; 32] = hasher.finalize().into();
        if Digest::from_bytes(got) != want {
            return Err(bad("a payload field does not match its commitment"));
        }
    }
    fields.insert("salts".to_owned(), CValue::Obj(salts));
    Ok(fields)
}

/// The detachable fields of an entry (CORE.JRN.ENTRY).
const FIELDS: [&str; 6] = ["identity", "on_behalf_of", "reason", "args", "events", "upgrade_identity"];

/// What the header holds as its commitment to a detachable field.
fn commit_value<'a>(header: &'a BTreeMap<String, CValue>, field: &str) -> Option<&'a CValue> {
    let nested = |object: &str, key: &str| match header.get(object) {
        Some(CValue::Obj(o)) => o.get(key),
        _ => None,
    };
    match field {
        "identity" => nested("principal", "commit"),
        "on_behalf_of" => nested("principal", "on_behalf_of_commit"),
        "reason" => header.get("reason_commit"),
        "args" => nested("command", "args_commit"),
        "events" => nested("command", "events_commit"),
        "upgrade_identity" => nested("upgrade", "identity_commit"),
        _ => None,
    }
}

fn committed(header: &BTreeMap<String, CValue>, field: &str) -> bool {
    !matches!(commit_value(header, field), None | Some(CValue::Null))
}

fn commitment(header: &BTreeMap<String, CValue>, field: &str) -> Option<Digest> {
    match commit_value(header, field) {
        Some(CValue::Str(s)) => Digest::parse(s).ok(),
        _ => None,
    }
}

fn salt_bytes(value: &CValue) -> Option<[u8; SALT_BYTES]> {
    let CValue::Str(s) = value else { return None };
    if s.len() != 2 * SALT_BYTES || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0u8; SALT_BYTES];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

fn canonical(value: &CValue) -> Result<Vec<u8>, PkgError> {
    to_canonical_bytes(value).map_err(|e| PkgError::schema(e.to_string()))
}

fn text(o: &BTreeMap<String, CValue>, key: &str) -> Option<String> {
    match o.get(key) {
        Some(CValue::Str(s)) => Some(s.clone()),
        Some(CValue::U64(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn digest(o: &BTreeMap<String, CValue>, key: &str) -> Option<Digest> {
    match o.get(key) {
        Some(CValue::Str(s)) => Digest::parse(s).ok(),
        _ => None,
    }
}
