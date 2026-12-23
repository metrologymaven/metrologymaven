//! The call that an entry records (decision D-111).

use super::{failed, Journal, JournalError, VerifiedEntry};
use crate::entry::{Field, HeaderBody};
use fid_canon::{CValue, Digest};
use fid_store::Store;
use fid_types::{CommandId, FILE_LABEL};

/// The command of an entry with all that it takes to run it again on another state.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedCall {
    pub command: CommandId,
    /// The parameters as the entry holds them.
    pub params: CValue,
    pub seed: u64,
    /// The registry manifest in force then.
    pub registry: Digest,
    /// The kernel manifest in force then, [`crate::NO_KERNEL_MANIFEST`] if none was attested.
    pub kernel: Digest,
    /// Whether this is the whole call. It is not if a path of the computer was shortened or the
    /// arguments were kept in another form (D-110), if the entry has another gap, or if it has no
    /// replay record, which would say so.
    pub whole: bool,
}

impl RecordedCall {
    /// The call of the command entry `entry` in `store`. The hash of the entry and the commitments of its
    /// payload are checked. An entry that is missing or damaged, or that records no
    /// command is `chain_invalid`, one whose payload is gone `missing_blob`.
    pub fn of(store: &Store, entry: &Digest) -> Result<RecordedCall, JournalError> {
        let sql = "SELECT seq, prev_hash, stream FROM entries WHERE hash = ?1";
        let row: Option<(i64, Option<String>, String)> = store
            .read(|conn| {
                let mut st = conn.prepare(sql)?;
                let mut rows = st.query_map([entry.to_string()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                rows.next().transpose()
            })
            .map_err(|e| failed("find an entry", e))?;
        let bad = |why: &str| JournalError::ChainInvalid(format!("entry {entry}: {why}"));
        let (seq, prev, stream) = row.ok_or_else(|| bad("not in the journal"))?;
        let before = u64::try_from(seq).ok().and_then(|s| s.checked_sub(1)).ok_or_else(|| bad("its sequence"))?;
        let prev = prev.as_deref().and_then(crate::parse_digest).ok_or_else(|| bad("the entry before it"))?;
        let mut found = None;
        let read = Journal::visit_verified_range(store, &stream, (before > 0).then_some((before, prev)), seq, |e| {
            found = Some(e);
            Ok::<(), std::convert::Infallible>(())
        })?;
        match read {
            Ok(()) => {}
            Err(never) => match never {},
        }
        let found = found.filter(|e| e.header().hash == *entry).ok_or_else(|| bad("its hash"))?;
        RecordedCall::from_entry(&found)
    }

    /// [`RecordedCall::of`] for an entry that was read already.
    pub fn from_entry(entry: &VerifiedEntry) -> Result<RecordedCall, JournalError> {
        let header = entry.header();
        let bad = |why: &str| JournalError::ChainInvalid(format!("entry {}: {why}", header.hash));
        let HeaderBody::Command(command) = &header.body else { return Err(bad("it records no command")) };
        let id = CommandId::parse(&format!("{}@{}", command.id, command.major)).map_err(|e| bad(&e.to_string()))?;
        let values = &entry.payload().values;
        let params = values.get(&Field::Args).ok_or_else(|| bad("its payload is gone"))?.clone();
        // The registry says which parameters are paths, and it is not here: a text that only looks like one
        // counts as well.
        let shortened = match &params {
            CValue::Obj(all) => all.values().any(|v| matches!(v, CValue::Str(s) if s.starts_with(FILE_LABEL))),
            _ => false,
        };
        let complete = match values.get(&Field::Replay) {
            Some(CValue::Obj(record)) => matches!(record.get("gaps"), Some(CValue::Arr(gaps)) if gaps.is_empty()),
            _ => false,
        };
        Ok(RecordedCall {
            command: id,
            params,
            seed: command.seed,
            registry: header.manifests.registry,
            kernel: header.manifests.attested_or_none(),
            whole: complete && !shortened,
        })
    }
}
