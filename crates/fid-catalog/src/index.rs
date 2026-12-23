//! RPT.CATALOG.STORE.INDEX. The caller supplies a stable, read-only journal view.
//! A project is opened once per pass. Only its suffix is decoded.
use crate::{Catalog, CatalogEntryRow, CatalogError, CatalogText, ProjectRow, RecordStatus};
use fid_project::Uuid;
use fid_types::Digest;
use rusqlite::{params, OptionalExtension, TransactionBehavior};

mod imports;
pub use imports::{transcription_changes, Transcription};

pub const COMMAND: &str = "stats.reindex_catalog@1";
pub const CLI: &str = "fid stats reindex-catalog";
/// The tag of an entry on whose result a decision is stored. `decision_outcome` is that of the record,
/// which was made before anybody decided.
pub const DECIDED_TAG: &str = "a decision was stored, see the project";
pub enum Change {
    Commit(Box<CatalogEntryRow>),
    /// All changes from one journal entry share one position and transaction.
    Batch(Vec<Change>),
    Transcribed(Box<Transcription>),
    /// Bind a released output to an indexed record if it is a result.
    Output {
        record: CatalogText,
        digest: Digest,
    },
    SupersedeDigest(Digest),
    /// Somebody decided on the result with this digest after it was made. The entry keeps the outcome
    /// of its record and gets the tag [`DECIDED_TAG`].
    Decided(Digest),
    Void(CatalogText),
    Supersede(CatalogText),
    /// `new` is a later result of the same characteristic. It supersedes `old` if both are of the same stage:
    /// each stage is a piece, and a check of the next piece leaves the result of this one as it is.
    Replace {
        old: CatalogText,
        new: CatalogText,
    },
    /// The project was taken back or forward to another state by undo or redo. Its entries are forgotten, and
    /// the [`Change::At`] that follow bring in those of the new state.
    Restart,
    /// A change of the earlier journal entry at `position`, which the row keeps as its place.
    At {
        position: u64,
        hash: Digest,
        change: Box<Change>,
    },
    Other,
}
pub struct JournalEntry {
    pub change: Change,
    pub hash: Digest,
}
pub trait JournalView {
    fn project_id(&self) -> Uuid;
    fn head(&self) -> u64;
    fn hash_at(&self, position: u64) -> Option<Digest>;
    fn read(&self, position: u64) -> Result<JournalEntry, CatalogError>;
}
/// Implementations must open read-only, using approved roots for handles. No project
/// mutation capability is passed to the indexer. The reader pins its head on open.
pub trait Sources {
    fn open_approved(&self, handle: &str) -> Option<Box<dyn JournalView + '_>>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Available,
    Unavailable,
    HeadMismatch,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indexed {
    pub project_id: Uuid,
    pub added: u64,
    pub updated: u64,
    pub status: Status,
}
pub fn catch_up(c: &mut Catalog, sources: &dyn Sources) -> Result<Vec<Indexed>, CatalogError> {
    reindex(c, sources, None)
}
pub fn reindex(c: &mut Catalog, sources: &dyn Sources, only: Option<Uuid>) -> Result<Vec<Indexed>, CatalogError> {
    let mut out = Vec::new();
    for p in c.projects()? {
        if only.is_some_and(|id| id != p.project_id) {
            continue;
        }
        let view = sources.open_approved(p.handle.raw());
        out.push(index_one(c, &p, view.as_deref())?);
    }
    Ok(out)
}
/// The number of what is taken from a journal. Raise it when that changes, such as when the catalog keeps
/// something more of an entry: every project is then read again from its first entry, once and by itself.
pub const CONTENT: i64 = 1;

fn index_one(c: &mut Catalog, p: &ProjectRow, source: Option<&dyn JournalView>) -> Result<Indexed, CatalogError> {
    let mut result = Indexed { project_id: p.project_id, added: 0, updated: 0, status: Status::Available };
    let pid = p.project_id.to_string();
    let tx = c.connection_mut().transaction_with_behavior(TransactionBehavior::Immediate)?;
    // A competing pass might have advanced between listing and taking the lock.
    let cur: (String, Option<i64>, Option<String>) =
        tx.query_row("SELECT handle,last_seq,head_hash FROM project WHERE project_id=?", [&pid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    if cur.0 != p.handle.raw() || cur.1 != p.indexed.map(|x| x.0 as i64) || cur.2 != p.indexed.map(|x| x.1.to_string())
    {
        return Err(CatalogError::Locked);
    }
    let Some(j) = source.filter(|j| {
        j.project_id() == p.project_id && p.indexed.is_none_or(|(seq, h)| seq <= j.head() && j.hash_at(seq) == Some(h))
    }) else {
        result.status = if source.is_some() { Status::HeadMismatch } else { Status::Unavailable };
        tx.execute("UPDATE project SET availability='unavailable' WHERE project_id=?", [&pid])?;
        tx.execute("UPDATE entry SET entry_status='unverified' WHERE project_id=? AND entry_status='ok'", [&pid])?;
        tx.commit()?;
        return Ok(result);
    };
    let known: Option<(i64, i64)> = tx
        .query_row("SELECT number,seq FROM project_content WHERE project_id=?", [&pid], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    // Also when a newer program took something else: this one does not know what its rows leave out. And when an
    // older one, which had the catalog open since before it was converted, went on by its own rules.
    let ours = known == Some((CONTENT, p.indexed.map_or(0, |h| h.0 as i64)));
    let indexed = p.indexed.filter(|_| ours);
    if !ours {
        forget(&tx, &pid)?;
    }
    let start = indexed.map_or(0, |h| h.0);
    let end = j.head();
    let mut hash = indexed.map(|h| h.1);
    if end > i64::MAX as u64 {
        return Err(CatalogError::Constraint("journal head".into()));
    }
    for seq in start + 1..=end {
        let e = j.read(seq)?;
        hash = Some(e.hash);
        // Iterate, preserving event order even for multi-result imports. The
        // cursor is advanced once only after every action has been applied.
        let mut pending = vec![(seq, e.hash, e.change)];
        while let Some((seq, hash, change)) = pending.pop() {
            match change {
                Change::Other => {}
                Change::Batch(batch) => pending.extend(batch.into_iter().rev().map(|c| (seq, hash, c))),
                Change::Restart => {
                    result.updated += forget(&tx, &pid)?;
                }
                Change::At { position, hash, change } => pending.push((position, hash, *change)),
                Change::Output { record, digest } => {
                    if digest != Digest::TOMBSTONE {
                        tx.execute(
                            "INSERT OR IGNORE INTO entry_output(project_id,record_id,digest)
                             SELECT project_id,record_id,?3 FROM entry WHERE project_id=?1 AND record_id=?2
                             UNION ALL
                             SELECT project_id,record_id,?3 FROM entry_transcription
                             WHERE project_id=?1 AND (result_entity=?2 OR source_entity=?2)",
                            params![&pid, record.raw(), digest.as_str()],
                        )?;
                    }
                }
                Change::SupersedeDigest(digest) => {
                    if digest == Digest::TOMBSTONE {
                        continue;
                    }
                    // CORE.JRN.UNDO.SUPER can replace any released object.
                    // An unrelated release is not a missing catalog record.
                    let updated = tx.execute(
                        "UPDATE entry SET record_status='superseded'
                         WHERE project_id=?1 AND record_status<>'superseded' AND
                         (record_id=?2 OR record_id IN
                         (SELECT record_id FROM entry_output WHERE project_id=?1 AND digest=?2))",
                        params![&pid, digest.as_str()],
                    )?;
                    result.updated += updated as u64;
                }
                Change::Decided(digest) => {
                    let updated = tx.execute(
                        "INSERT OR IGNORE INTO entry_tag(project_id,record_id,tag)
                         SELECT project_id,record_id,?3 FROM entry_output WHERE project_id=?1 AND digest=?2",
                        params![&pid, digest.as_str(), DECIDED_TAG],
                    )?;
                    result.updated += updated as u64;
                }
                Change::Commit(row) => insert(&tx, &mut result, *row, seq, hash)?,
                Change::Transcribed(source) => {
                    let Transcription { row, document, digest, result_entity, source_entity, source_digest } = *source;
                    let key = row.record_id.clone();
                    insert(&tx, &mut result, row, seq, hash)?;
                    tx.execute(
                        "INSERT INTO entry_transcription (project_id,record_id,document,result_entity,source_entity) VALUES(?1,?2,?3,?4,?5)",
                        params![&pid, key.raw(), document,result_entity.to_string(),source_entity.to_string()],
                    )?;

                    tx.execute(
                        "INSERT INTO entry_output(project_id,record_id,digest) VALUES (?1,?2,?3),(?1,?2,?4)",
                        params![&pid, key.raw(), digest.as_str(), source_digest.as_str()],
                    )?;
                }
                Change::Void(id) => status(&tx, &mut result, id, RecordStatus::Voided)?,
                Change::Supersede(id) => status(&tx, &mut result, id, RecordStatus::Superseded)?,
                Change::Replace { old, new } => {
                    let updated = tx.execute(
                        "UPDATE entry SET record_status='superseded'
                         WHERE project_id=?1 AND record_id=?2 AND record_status<>'superseded' AND
                         stage=(SELECT stage FROM entry WHERE project_id=?1 AND record_id=?3)",
                        params![&pid, old.raw(), new.raw()],
                    )?;
                    result.updated += updated as u64;
                }
            }
        }
    }
    if end > 0 && hash != j.hash_at(end) {
        return Err(CatalogError::Corrupt("journal head changed".into()));
    }
    if p.availability == crate::Availability::Unavailable {
        tx.execute("UPDATE entry SET entry_status='ok' WHERE project_id=? AND entry_status='unverified'", [&pid])?;
    }
    if start != end || p.availability == crate::Availability::Unavailable {
        tx.execute(
            "UPDATE project SET availability='available',last_seq=?,head_hash=? WHERE project_id=?",
            params![hash.map(|_| end as i64), hash.map(|h| h.to_string()), pid],
        )?;
    }
    if !ours || start != end {
        tx.execute(
            "INSERT OR REPLACE INTO project_content (project_id,number,seq) VALUES (?,?,?)",
            params![&pid, CONTENT, end as i64],
        )?;
    }
    tx.commit()?;
    Ok(result)
}

/// Removes everything that was taken from the journal of the project, before it is read again.
fn forget(tx: &rusqlite::Transaction<'_>, pid: &str) -> Result<u64, CatalogError> {
    // The other tables go with their entry.
    Ok(tx.execute("DELETE FROM entry WHERE project_id=?", [pid])? as u64)
}

fn insert(
    tx: &rusqlite::Transaction<'_>,
    result: &mut Indexed,
    mut row: CatalogEntryRow,
    seq: u64,
    hash: Digest,
) -> Result<(), CatalogError> {
    if row.project_id != result.project_id {
        return Err(CatalogError::Constraint("foreign record".into()));
    }
    row.journal_seq = seq;
    row.journal_entry_hash = hash;
    row.entry_status = crate::EntryStatus::Ok;
    Catalog::insert_into(tx, &row)?;
    result.added += 1;
    Ok(())
}
fn status(
    tx: &rusqlite::Transaction<'_>,
    result: &mut Indexed,
    id: CatalogText,
    status: RecordStatus,
) -> Result<(), CatalogError> {
    let changed = tx.execute(
        "UPDATE entry SET record_status=? WHERE project_id=? AND record_id=?",
        params![status.as_str(), result.project_id.to_string(), id.raw()],
    )?;
    if changed != 1 {
        return Err(CatalogError::Constraint("unknown record".into()));
    }
    result.updated += 1;
    Ok(())
}
