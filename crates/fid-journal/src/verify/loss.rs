//! `journal.accept_loss@1`: going on after the last entries of a journal are lost (D-134, 14 and 15).
//!
//! The entries that are there are sound, and something else in the project still names later ones: a checkpoint,
//! a head, the files of an entry. The next entry would take the place of the first lost one, and nobody could
//! see any more that something was there. So a project like this is not written to, until somebody accepts the
//! loss: this command writes an entry that holds what is known of the lost ones. From then on the rows that name
//! exactly these are no reason to refuse the project. A verification still reports them, with the entry that
//! accepted them.

use super::store::{first_damage, orphans, storage};
use super::{decode_checkpoint, ReadError};
use crate::entry::parse_digest;
use fid_canon::{parse_with_limits, CValue, Digest, MAX_DEPTH};
use fid_store::{Store, TxnError};
use std::collections::{BTreeMap, BTreeSet};

/// The command ID.
pub const ACCEPT_LOSS: &str = "journal.accept_loss";
/// Its event, reserved to it.
pub const LOST_ENTRIES_ACCEPTED: &str = "LostEntriesAccepted";
/// Most lost entries that one acceptance names.
pub const MAX_LOST_ENTRIES: usize = 50_000;

/// A journal whose entries are sound and whose end is lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostEnd {
    /// The last entry that is there.
    pub last: (u64, Digest),
    /// The hashes of the lost ones that something still names.
    pub entries: BTreeSet<[u8; 32]>,
    /// The highest sequence that a checkpoint names, if that is after the end.
    pub known_to: Option<u64>,
}

impl LostEnd {
    /// The body of the event.
    pub fn to_value(&self) -> CValue {
        let text = |s: String| CValue::Str(s);
        let mut o = BTreeMap::from([
            ("entries".to_string(), CValue::Arr(self.entries.iter().map(|d| text(Digest(*d).to_string())).collect())),
            ("last_entry".to_string(), text(self.last.0.to_string())),
            ("last_hash".to_string(), text(self.last.1.to_string())),
        ]);
        if let Some(seq) = self.known_to {
            o.insert("known_to".to_string(), text(seq.to_string()));
        }
        CValue::Obj(o)
    }
}

/// What entries of `ACCEPT_LOSS` have accepted: each lost hash with the entry that names it. Only looked at when
/// something names an entry that is not there. The entries themselves are verified by whoever reads the chain.
pub(super) fn accepted(store: &Store) -> Result<BTreeMap<[u8; 32], u64>, TxnError> {
    let id = format!("\"id\":\"{ACCEPT_LOSS}\"");
    let found: Vec<(i64, String)> = store.read(|conn| {
        let mut st = conn.prepare(
            "SELECT e.seq, b.digest FROM entries e JOIN entry_blobs b ON b.entry_hash = e.hash \
             WHERE b.role = 'payload' AND e.kind = 'command' AND instr(e.header, CAST(?1 AS BLOB)) > 0 ORDER BY e.seq",
        )?;
        let rows = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    })?;
    let mut out = BTreeMap::new();
    for (seq, digest) in found {
        let Some(digest) = fid_types::Digest::parse(&digest).ok() else { continue };
        let limit = u64::try_from(super::MAX_PAYLOAD_BYTES).unwrap_or(u64::MAX);
        // A payload that is damaged accepts nothing, and the walk names it.
        let Ok(bytes) = store.blobs().read_object(&digest, limit) else { continue };
        let Ok(CValue::Obj(payload)) = parse_with_limits(&bytes, super::MAX_PAYLOAD_BYTES, MAX_DEPTH) else { continue };
        let Some(CValue::Arr(events)) = payload.get("events") else { continue };
        for event in events {
            let CValue::Obj(event) = event else { continue };
            let is_one = event.get("type") == Some(&CValue::Str(LOST_ENTRIES_ACCEPTED.to_string()));
            let Some(CValue::Obj(body)) = event.get("body").filter(|_| is_one) else { continue };
            let Some(CValue::Arr(entries)) = body.get("entries") else { continue };
            for entry in entries {
                if let CValue::Str(hash) = entry {
                    if let Some(hash) = parse_digest(hash) {
                        out.entry(hash.0).or_insert(u64::try_from(seq).unwrap_or(0));
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The end that the journal in `store` has lost, if that is all that is wrong with it and nobody has accepted it
/// yet. `None` for a sound journal and for one with other damage.
pub fn lost_end(store: &Store, stream: &str) -> Result<Option<LostEnd>, ReadError> {
    let (damage, last) = first_damage(store, stream)?;
    let Some(last) = last.filter(|_| damage.is_none()) else { return Ok(None) };
    let failed = |e: TxnError| storage("look for lost entries", e);
    let known = accepted(store).map_err(failed)?;
    // Before the first command there is no project to go on with.
    let any = store.read(|c| c.prepare("SELECT 1 FROM entries WHERE kind = 'command' LIMIT 1")?.exists([]));
    let later = super::store::only_names_later(store, stream, last.0, &|hash| known.contains_key(hash));
    if !any.map_err(failed)? || !later.map_err(failed)? {
        return Ok(None);
    }
    let rows = orphans(store, MAX_LOST_ENTRIES.saturating_add(known.len())).map_err(failed)?;
    let mut entries: BTreeSet<[u8; 32]> = rows.into_iter().filter(|hash| !known.contains_key(hash)).collect();
    let mut known_to = None;
    let checkpoints = super::store::checkpoint_rows(store).map_err(failed)?;
    for row in checkpoints {
        // A checkpoint that does not verify by itself is other damage.
        let Ok(cp) = decode_checkpoint(&row, stream) else { return Ok(None) };
        if known.contains_key(&cp.head.0) || cp.seq <= last.0 {
            continue;
        }
        entries.insert(cp.head.0);
        known_to = known_to.max(Some(cp.seq));
    }
    if entries.len() > MAX_LOST_ENTRIES {
        return Err(ReadError::InputLimit(format!("more than {MAX_LOST_ENTRIES} lost entries are named")));
    }
    Ok((!entries.is_empty()).then_some(LostEnd { last, entries, known_to }))
}
