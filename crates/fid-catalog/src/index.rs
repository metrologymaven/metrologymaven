//! RPT.CATALOG.STORE.INDEX. The caller supplies a stable, read-only journal view.
//! A project is opened once per pass. Only its suffix is decoded.
use crate::{Catalog, CatalogEntryRow, CatalogError, CatalogText, ProjectRow, RecordStatus};
use fid_project::Uuid;
use fid_types::Digest;
use rusqlite::{params, TransactionBehavior};

mod imports;
pub use imports::{transcription_changes, Transcription};

pub const COMMAND: &str = "stats.reindex_catalog@1";
pub const CLI: &str = "fid stats reindex-catalog";
pub const MCP: &str = "stats_reindex_catalog";
pub enum Change {
    Commit(Box<CatalogEntryRow>),
    /// All changes from one journal entry share one position and transaction.
    Batch(Vec<Change>),
    Transcribed(Box<Transcription>),
    /// The records of the entry with this hash count no longer: the command was undone.
    Withdraw(Digest),
    /// The changes of an earlier entry count again, at their own position: the command was done again.
    Again {
        seq: u64,
        hash: Digest,
        change: Box<Change>,
    },
    /// Bind a released output to an indexed record if it is a result.
    Output {
        record: CatalogText,
        digest: Digest,
    },
    SupersedeDigest(Digest),
    Void(CatalogText),
    Supersede(CatalogText),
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
        out.push(match index_one(c, &p, view.as_deref()) {
            // Rows of an older program, which also took what was undone, can stand in the way of new ones. The
            // index only repeats the journal, so the project is read again from the beginning.
            Err(CatalogError::Constraint(_)) if p.indexed.is_some() => {
                let id = p.project_id.to_string();
                let tx = c.connection_mut().transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute("DELETE FROM entry WHERE project_id=?", [&id])?;
                tx.execute("UPDATE project SET last_seq=NULL,head_hash=NULL WHERE project_id=?", [&id])?;
                tx.commit()?;
                index_one(c, &ProjectRow { indexed: None, ..p }, view.as_deref())?
            }
            other => other?,
        });
    }
    Ok(out)
}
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
    let start = p.indexed.map_or(0, |h| h.0);
    let end = j.head();
    let mut hash = p.indexed.map(|h| h.1);
    if end > i64::MAX as u64 {
        return Err(CatalogError::Constraint("journal head".into()));
    }
    for seq in start + 1..=end {
        let e = j.read(seq)?;
        hash = Some(e.hash);
        // Iterate, preserving event order even for multi-result imports. The
        // cursor is advanced once only after every action has been applied.
        let mut pending = vec![(seq, e.hash, e.change)];
        while let Some((seq, from, change)) = pending.pop() {
            match change {
                Change::Other => {}
                Change::Batch(batch) => pending.extend(batch.into_iter().rev().map(|change| (seq, from, change))),
                Change::Withdraw(entry) => {
                    result.updated += tx.execute(
                        "DELETE FROM entry WHERE project_id=? AND journal_entry_hash=?",
                        params![&pid, entry.to_string()],
                    )? as u64;
                }
                Change::Again { seq, hash, change } => pending.push((seq, hash, *change)),
                Change::Output { record, digest } => {
                    if digest != Digest::TOMBSTONE {
                        tx.execute(OUTPUT_SQL, params![&pid, record.raw(), digest.as_str()])?;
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
                Change::Commit(row) => insert(&tx, &mut result, *row, seq, from)?,
                Change::Transcribed(source) => {
                    let Transcription { row, document, digest, result_entity, source_entity, source_digest } = *source;
                    let key = row.record_id.clone();
                    insert(&tx, &mut result, row, seq, from)?;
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
    tx.commit()?;
    Ok(result)
}

/// Binds an output to the record it is of, or to those of its source. Each part finds its rows by an index of
/// its own; with one condition for both columns every output went through all results of the project.
const OUTPUT_SQL: &str = "INSERT OR IGNORE INTO entry_output(project_id,record_id,digest)
    SELECT project_id,record_id,?3 FROM entry WHERE project_id=?1 AND record_id=?2
    UNION ALL
    SELECT project_id,record_id,?3 FROM entry_transcription WHERE project_id=?1 AND result_entity=?2
    UNION ALL
    SELECT project_id,record_id,?3 FROM entry_transcription WHERE project_id=?1 AND source_entity=?2";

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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// With an index only on the project the first query over 100 000 results did not end within minutes.
    #[test]
    fn an_output_finds_its_rows_by_both_columns() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        for sql in [crate::schema::V1_SQL, crate::schema::V2_SQL, crate::schema::V3_SQL] {
            db.execute_batch(sql).unwrap();
        }
        let mut plan = db.prepare(&format!("EXPLAIN QUERY PLAN {OUTPUT_SQL}")).unwrap();
        let steps = plan.query_map(["p", "r", "d"], |r| r.get::<_, String>(3)).unwrap();
        let steps: Vec<String> = steps.map(Result::unwrap).filter(|s| s.contains("entry")).collect();
        assert!(steps.len() == 3 && steps.iter().all(|s| s.matches("=?").count() == 2), "{steps:?}");
    }
}
