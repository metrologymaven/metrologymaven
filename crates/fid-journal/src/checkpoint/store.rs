//! The derived head cache and the `checkpoints` table (feature `store`).
//!
//! # Pinned rules
//!
//! - **Branch head.** The head of a branch is the entry with the highest sequence whose
//!   `branch` is that branch (whatever its kind, `head_move` included; what a `head_move`
//!   means for the logical state belongs to `CORE.JRN.UNDO`). A branch with no entry has no
//!   head.
//! - **Derived cache (REQ-004).** The cache is the `heads` table of the project database
//!   (`CORE.STO.SQL.SCHEMA`), one `(branch, entry_hash)` row per branch. It can always be
//!   rebuilt from `entries` ([`Journal::rebuild_heads`]), and the journal always wins: every
//!   answer of [`Journal::head`] and [`Journal::heads`] is read from `entries` in the same
//!   read transaction as the cache row. Before it is returned, the cache is put right: a row that
//!   an append left behind, naming an earlier entry of its branch, is written alone, and so is the
//!   first row of a new branch; a cache without rows, or a row naming anything else, is rebuilt
//!   whole. A row naming an entry that the journal does not have is left as it is, until an append
//!   writes it or somebody asks for [`Journal::rebuild_heads`]: it is not an old copy but a trace of a
//!   lost entry, and it can be the only one (`super::super::verify::loss`). Schema v1
//!   has no `digest` column on `heads`, so the "stored digest" of the spec is this
//!   comparison of the cached entry hash with the journal's, which is at least as strong.
//!   `fid-store` offers no delete, so a stale row for a branch that has no entry cannot be
//!   removed; it is never answered (the journal says there is no head). An append writes the row of its
//!   branch in its own transaction, so a rebuild happens only for a cache that was lost or damaged, or
//!   that an earlier program left behind.
//! - **Rebuild.** One read of `entries` (the last entry of every branch, through the
//!   `entries_by_branch` index), then one transaction upserting every row that differs, both
//!   under the journal's store lock so no append interleaves. At most [`MAX_BRANCHES`]
//!   branches (`input_limit` beyond).
//! - **Checkpoint (REQ-001, REQ-002, REQ-005).** Under the store lock: the verified chain
//!   tail ([`crate::Journal::tail`]'s checks); `empty_stream` if there is none; the count of
//!   the stream's entries, which must equal the tail's sequence (`chain_invalid`
//!   otherwise); the time from the journal's clock ([`super::format_time`]); then one
//!   transaction inserting `(stream, entry_hash, body)` into `checkpoints`, where `body` is
//!   the canonical bytes. The ledger head is the caller's (`CORE.JRN.STREAM.LEDGER`), checked
//!   only for form. A failed COMMIT is `append_failed` and does not poison the journal: a
//!   checkpoint row is not part of the chain.
//! - **Poison.** While the journal is poisoned (an append COMMIT with unknown outcome), the
//!   head, checkpoint and verify calls refuse, like `tail`.

use super::{format_time, verify, Checkpoint, CheckpointError, Coverage, Format, LedgerHead, Link, Reason, Verified};
use crate::append::{failed, guard, not_saved, read_tail, Core, Journal, JournalError, MAKE_ROOM};
use crate::entry::parse_digest;
use fid_canon::Digest;
use fid_store::{Value, STRAY_HEADS};

/// Most branches the head cache holds.
pub const MAX_BRANCHES: usize = 65_536;

/// The head of one branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchHead {
    pub branch: String,
    pub seq: u64,
    pub hash: Digest,
}

/// What a rebuild of the head cache wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadsRebuilt {
    /// Branches written.
    pub branches: usize,
}

/// A checkpoint as stored in the `checkpoints` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckpoint {
    /// Row id (increasing in insertion order).
    pub id: i64,
    pub checkpoint: Checkpoint,
    /// SHA-256 of the stored body.
    pub digest: Digest,
}

/// One branch's journal head and its cached entry hash (if any).
type HeadRow = (String, i64, String, Option<String>);

/// Whether the journal has an entry with this hash.
const HAS_ENTRY: &str = "SELECT 1 FROM entries WHERE hash = ?1";

/// The last entry of every branch, with the cache row joined.
/// The entry that a row of the cache names; a value of another type than text names none and is written again.
const HEADS_SQL: &str = "SELECT e.branch, e.seq, e.hash, \
     CASE WHEN typeof(h.entry_hash) IN ('text', 'null') THEN h.entry_hash ELSE '' END FROM entries e \
     JOIN (SELECT max(seq) AS m FROM entries GROUP BY branch) t ON e.seq = t.m \
     LEFT JOIN heads h ON h.branch = e.branch ORDER BY e.branch LIMIT ?1";

fn bad_row(what: &str) -> JournalError {
    JournalError::ChainInvalid(format!("entries: {what}"))
}

fn branch_head(branch: String, seq: i64, hash: &str) -> Result<BranchHead, JournalError> {
    let seq = u64::try_from(seq).map_err(|_| bad_row("negative sequence"))?;
    let hash = parse_digest(hash).ok_or_else(|| bad_row("hash column is not a digest"))?;
    Ok(BranchHead { branch, seq, hash })
}

impl Core<'_> {
    /// The head of `branch` (module documentation): from the journal, after checking the
    /// cache row and writing it again if it is missing or names another entry.
    /// `None` if the branch has no entry.
    pub(crate) fn head(&self, branch: &str) -> Result<Option<BranchHead>, JournalError> {
        self.check_poison()?;
        let (journal, cached) = self
            .store
            .read(|conn| {
                let mut st =
                    conn.prepare("SELECT seq, hash FROM entries WHERE branch = ?1 ORDER BY seq DESC LIMIT 1")?;
                let mut rows = st.query_map([branch], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
                let journal = rows.next().transpose()?;
                let mut st = conn.prepare(
                    "SELECT CASE typeof(entry_hash) WHEN 'text' THEN entry_hash ELSE '' END FROM heads WHERE branch = ?1",
                )?;
                let mut rows = st.query_map([branch], |r| r.get::<_, String>(0))?;
                let cached = rows.next().transpose()?;
                Ok((journal, cached))
            })
            .map_err(|e| failed("read head", e))?;
        let Some((seq, hash)) = journal else { return Ok(None) };
        let head = branch_head(branch.to_string(), seq, &hash)?;
        if cached.as_deref() != Some(hash.as_str()) {
            self.cache_head(branch, cached.as_deref())?;
        }
        Ok(Some(head))
    }

    /// Writes the cache row of `branch` alone. Every append leaves the row of its own branch behind, so
    /// writing the rows of all branches here would make each command wait for every branch there is.
    ///
    /// That is for a row left behind: `cached` is an earlier entry of the branch, or the branch is new to
    /// a cache that has others. A cache without any row is missing, and a row that names anything else is
    /// wrong: then the whole cache is rebuilt (REQ-004), for the other rows may be wrong too.
    ///
    /// A row that names an entry which is not there is left alone (module documentation).
    fn cache_head(&self, branch: &str, cached: Option<&str>) -> Result<(), JournalError> {
        if cached.map_or(Ok(false), |hash| self.is_trace(hash))? {
            return Ok(());
        }
        let left_behind = self.store.read(|conn| match cached {
            None => conn.prepare("SELECT 1 FROM heads LIMIT 1")?.exists([]),
            Some(hash) => conn.prepare("SELECT 1 FROM entries WHERE hash = ?1 AND branch = ?2")?.exists([hash, branch]),
        });
        if !left_behind.map_err(|e| failed("read head cache", e))? {
            return self.write_heads(false).map(|_| ());
        }
        let _gate = guard(self.gate);
        self.check_poison()?;
        // Read again under the gate: an append may have come in between.
        let hash = self
            .store
            .read(|conn| {
                let mut st = conn.prepare("SELECT hash FROM entries WHERE branch = ?1 ORDER BY seq DESC LIMIT 1")?;
                let mut rows = st.query_map([branch], |r| r.get::<_, String>(0))?;
                rows.next().transpose()
            })
            .map_err(|e| failed("read head", e))?;
        let Some(hash) = hash else { return Ok(()) };
        branch_head(branch.to_string(), 0, &hash)?;
        let mut txn = self.store.transaction();
        txn.upsert("heads", &[("branch", Value::Text(branch.to_string()))], &[("entry_hash", Value::Text(hash))]);
        txn.commit().map_err(|e| not_saved("write head cache", e)).map(|_| ())
    }

    /// The head of every branch, in branch order, checked against the cache as
    /// `head` does (one rebuild if any row is missing or stale).
    pub(crate) fn heads(&self) -> Result<Vec<BranchHead>, JournalError> {
        self.check_poison()?;
        let rows = self.read_heads()?;
        let stale = rows.iter().any(|(_, _, hash, cached)| cached.as_deref() != Some(hash.as_str()));
        if stale || self.has_stray_heads()? {
            self.write_heads(false)?;
        }
        rows.into_iter().map(|(branch, seq, hash, _)| branch_head(branch, seq, &hash)).collect()
    }

    /// Whether a cache row with this hash is the trace of a lost entry.
    fn is_trace(&self, hash: &str) -> Result<bool, JournalError> {
        if parse_digest(hash).is_none() {
            return Ok(false);
        }
        let there = self.store.read(|conn| conn.prepare(HAS_ENTRY)?.exists([hash]));
        there.map(|there| !there).map_err(|e| failed("read head cache", e))
    }

    /// Whether the cache has rows that no entry can put right (D-134, 15).
    fn has_stray_heads(&self) -> Result<bool, JournalError> {
        let found = self.store.read(|conn| conn.prepare(&format!("SELECT 1 {STRAY_HEADS} LIMIT 1"))?.exists([]));
        found.map_err(|e| failed("read head cache", e))
    }

    fn read_heads(&self) -> Result<Vec<HeadRow>, JournalError> {
        let limit = i64::try_from(MAX_BRANCHES).unwrap_or(i64::MAX).saturating_add(1);
        let rows: Vec<HeadRow> = self
            .store
            .read(|conn| {
                let mut st = conn.prepare(HEADS_SQL)?;
                let rows = st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                rows.collect()
            })
            .map_err(|e| failed("read heads", e))?;
        if rows.len() > MAX_BRANCHES {
            return Err(JournalError::InputLimit(format!("more than {MAX_BRANCHES} branches")));
        }
        Ok(rows)
    }

    /// [`Journal::sealed`].
    pub(crate) fn sealed(&self, reason: Reason) -> Result<Option<Checkpoint>, JournalError> {
        self.check_poison()?;
        let Some(tail) = read_tail(self.store, self.stream)? else { return Ok(None) };
        let sql = "SELECT body FROM checkpoints WHERE stream = ?1 AND entry_hash = ?2 ORDER BY id DESC LIMIT 1000";
        let bodies: Vec<Vec<u8>> = self
            .store
            .read(|conn| {
                let mut st = conn.prepare(sql)?;
                let rows = st.query_map([self.stream, &tail.hash.to_string()], |r| r.get(0))?;
                rows.collect()
            })
            .map_err(|e| failed("read checkpoints", e))?;
        let seals = |c: &Checkpoint| {
            (c.stream == self.stream && c.head == tail.hash && c.seq == tail.seq && c.count == tail.seq)
                && c.reason == reason
                && c.ledger.is_none()
        };
        Ok(bodies.iter().filter_map(|b| Checkpoint::from_bytes(b).ok()).find(seals))
    }

    /// Rebuilds the head cache from the entries: one row per branch, in one transaction.
    pub(crate) fn rebuild_heads(&self) -> Result<HeadsRebuilt, JournalError> {
        self.write_heads(true)
    }

    /// Writes every row that differs; those naming a lost entry only with `traces`.
    fn write_heads(&self, traces: bool) -> Result<HeadsRebuilt, JournalError> {
        self.check_poison()?;
        let _gate = guard(self.gate);
        self.check_poison()?;
        let rows = self.read_heads()?;
        let mut txn = self.store.transaction();
        let mut behind = self.has_stray_heads()?;
        if behind {
            txn.drop_stray_heads();
        }
        for (branch, seq, hash, cached) in &rows {
            // Checked before writing: the cache only ever names well-formed rows.
            branch_head(branch.clone(), *seq, hash)?;
            if cached.as_ref() == Some(hash) {
                continue;
            }
            if !traces && cached.as_deref().map_or(Ok(false), |hash| self.is_trace(hash))? {
                continue;
            }
            behind = true;
            txn.upsert(
                "heads",
                &[("branch", Value::Text(branch.clone()))],
                &[("entry_hash", Value::Text(hash.clone()))],
            );
        }
        if !behind {
            txn.abort();
        } else {
            txn.commit().map_err(|e| not_saved("write head cache", e))?;
        }
        Ok(HeadsRebuilt { branches: rows.len() })
    }
}

impl Journal {
    /// The head of `branch` (module documentation): from the journal, after checking the
    /// cache row and writing it again if it is missing or names another entry.
    /// `None` if the branch has no entry.
    pub fn head(&self, branch: &str) -> Result<Option<BranchHead>, JournalError> {
        self.core().head(branch)
    }

    /// The head of every branch, in branch order, checked against the cache as
    /// [`Journal::head`] does (one rebuild if any row is missing or stale).
    pub fn heads(&self) -> Result<Vec<BranchHead>, JournalError> {
        self.core().heads()
    }

    /// Rebuilds the head cache from the entries: one row per branch, in one transaction.
    pub fn rebuild_heads(&self) -> Result<HeadsRebuilt, JournalError> {
        self.core().rebuild_heads()
    }

    /// Makes, stores and returns a checkpoint of this journal's stream (REQ-001).
    ///
    /// When this journal is not the Access Ledger and an Access Ledger provider is attached via
    /// [`Journal::attach_ledger`], queries the ledger's verified head under the store lock and
    /// includes it in the checkpoint (`CORE.JRN.STREAM.LEDGER` REQ-005). Fails closed if the
    /// attached ledger is poisoned or corrupt.
    pub fn checkpoint(&self, reason: Reason) -> Result<Checkpoint, JournalError> {
        self.check_poison()?;
        let _gate = guard(&self.gate);
        self.check_poison()?;
        let ledger = if self.stream == crate::ledger::ACCESS_LEDGER_STREAM {
            None
        } else if let Some(provider) = self.attached_ledger_provider() {
            provider.ledger_head()?
        } else {
            None
        };
        self.checkpoint_locked(reason, ledger)
    }

    /// [`Journal::checkpoint`] holding the Access Ledger's head too (REQ-002).
    pub fn checkpoint_with_ledger(
        &self,
        reason: Reason,
        ledger: Option<LedgerHead>,
    ) -> Result<Checkpoint, JournalError> {
        self.check_poison()?;
        let _gate = guard(&self.gate);
        self.check_poison()?;
        self.checkpoint_locked(reason, ledger)
    }

    fn checkpoint_locked(&self, reason: Reason, ledger: Option<LedgerHead>) -> Result<Checkpoint, JournalError> {
        let tail =
            read_tail(&self.store, &self.stream)?.ok_or_else(|| JournalError::EmptyStream(self.stream.clone()))?;
        let count: i64 = self
            .store
            .read(|conn| conn.query_row("SELECT count(*) FROM entries WHERE stream = ?1", [&self.stream], |r| r.get(0)))
            .map_err(|e| failed("count entries", e))?;
        let count = u64::try_from(count).map_err(|_| bad_row("negative count"))?;
        if count != tail.seq {
            return Err(JournalError::ChainInvalid(format!(
                "stream holds {count} entries but its tail is at sequence {}",
                tail.seq
            )));
        }
        let now = self.clock.now().as_secs();
        let time = format_time(now)
            .ok_or_else(|| JournalError::Schema(format!("host clock (Unix {now}) is after 9999-12-31T23:59:59Z")))?;
        let cp = Checkpoint {
            format: Format::LinearV1,
            stream: self.stream.clone(),
            seq: tail.seq,
            head: tail.hash,
            count,
            ledger,
            reason,
            time,
        };
        let body = cp.canonical_bytes().map_err(|e| JournalError::Schema(e.to_string()))?;
        let mut txn = self.store.transaction();
        txn.insert(
            "checkpoints",
            &[
                ("stream", Value::Text(self.stream.clone())),
                ("entry_hash", Value::Text(tail.hash.to_string())),
                ("body", Value::Blob(body)),
            ],
        );
        // The steps are what a person asks about: a checkpoint is no part of them.
        txn.commit().map_err(|e| {
            JournalError::AppendFailed(format!(
                "every step saved before is still there, but it is not certain whether the checkpoint after them was \
                 saved. {MAKE_ROOM} (store checkpoint: {e})"
            ))
        })?;
        Ok(cp)
    }

    /// The most recent stored checkpoint of this stream, decoded and checked against its
    /// row; `None` if there is none.
    pub fn last_checkpoint(&self) -> Result<Option<StoredCheckpoint>, JournalError> {
        self.check_poison()?;
        let row: Option<(i64, String, Vec<u8>)> = self
            .store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT id, entry_hash, body FROM checkpoints WHERE stream = ?1 ORDER BY id DESC LIMIT 1",
                )?;
                let mut rows = st.query_map([&self.stream], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                rows.next().transpose()
            })
            .map_err(|e| failed("read checkpoint", e))?;
        let Some((id, entry_hash, body)) = row else { return Ok(None) };
        let bad = |why: String| JournalError::ChainInvalid(format!("checkpoint {id}: {why}"));
        let checkpoint = Checkpoint::from_bytes(&body).map_err(|e| bad(e.to_string()))?;
        if checkpoint.stream != self.stream || Some(checkpoint.head) != parse_digest(&entry_hash) {
            return Err(bad("row columns differ from the body".into()));
        }
        Ok(Some(StoredCheckpoint { id, digest: fid_canon::digest_bytes(&body), checkpoint }))
    }

    /// The checkpoint for `reason` that seals the newest entry, if there is one: it names the entry, its
    /// sequence and the count, and no Access Ledger, whose head can be another one by now. A row that cannot
    /// be read is none; the verification names it.
    pub fn sealed(&self, reason: Reason) -> Result<Option<Checkpoint>, JournalError> {
        self.core().sealed(reason)
    }

    /// Checks `cp` against this journal's stored chain ([`super::verify`]), streaming the
    /// `seq`, `prev_hash` and `hash` columns in sequence order. It trusts the stored `hash`
    /// columns and does not recompute any hash from the entry headers; full verification of
    /// the chain is `CORE.JRN.CHAIN.VERIFY`'s job.
    pub fn verify_checkpoint(&self, cp: &Checkpoint, coverage: Coverage) -> Result<Verified, CheckpointError> {
        self.check_poison().map_err(|e| CheckpointError::Storage(e.to_string()))?;
        self.store
            .read(|conn| {
                let mut st = conn.prepare("SELECT seq, prev_hash, hash FROM entries ORDER BY seq")?;
                let rows = st.query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?))
                })?;
                let links = rows.map(|row| -> Result<Link, CheckpointError> {
                    let (seq, prev, hash) = row.map_err(|e| CheckpointError::Storage(e.to_string()))?;
                    let bad = |what: &str| CheckpointError::Storage(format!("entry {seq}: {what}"));
                    Ok(Link {
                        seq: u64::try_from(seq).map_err(|_| bad("negative sequence"))?,
                        prev: prev.as_deref().and_then(parse_digest).ok_or_else(|| bad("prev_hash is not a digest"))?,
                        hash: parse_digest(&hash).ok_or_else(|| bad("hash is not a digest"))?,
                    })
                });
                Ok(verify(cp, &self.stream, links, coverage))
            })
            .map_err(|e| CheckpointError::Storage(e.to_string()))?
    }
}
