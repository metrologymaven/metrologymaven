//! Committed records, one per (run, characteristic) or one per stage of it, per branch, and
//! `gdt.get_result@1`.

use super::builder::ResultRecord;
use super::fields::{EvaluationBasis, RunId, StageId};
use super::RecordError;
use crate::chars::dprof::{Branch, CharId};
use fid_io_reg::Principal;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// Command ID of the read command (R0; CLI `fid gdt get-result --run <R> --char <C> --json`,
/// MCP `gdt_get_result`).
pub const GET_RESULT_COMMAND: &str = "gdt.get_result@1";
/// Where a record is held. `None` is the result of the whole run, and sorts before every stage.
type Key = (Branch, RunId, CharId, Option<StageId>);

/// Most records one store holds.
pub const MAX_RECORDS: usize = 1_000_000;

/// The committed ResultRecords, keyed by (branch, run, characteristic, stage). A characteristic
/// has one result in a run, or one for each stage that was measured, never both. The branch is
/// derived from the principal ([`Branch::for_principal`]), with the overlay rule of
/// `chars::dprof`:
///
/// - a person commits to and reads from the working branch only, so agent work never
///   reaches it; a person may commit for a (run, characteristic) an agent already proposed
///   a record for, and that agent record stays on the agent branch, shadowed;
/// - an agent or a script commits to the agent branch, refused with `duplicate_result` when
///   either branch already holds a record in its way; it reads the agent branch
///   first, then the working branch.
#[derive(Debug, Clone, Default)]
pub struct ResultStore {
    records: BTreeMap<Key, ResultRecord>,
    /// Voided direct readings of all stages, in the order in which they were voided.
    voided: BTreeMap<(Branch, RunId, CharId), Vec<ResultRecord>>,
    voided_count: usize,
    /// Places a committed record holds whose content is not loaded ([`ResultStore::reserve`]).
    reserved: BTreeSet<(Branch, RunId, CharId)>,
}

impl ResultStore {
    /// An empty store.
    pub fn new() -> ResultStore {
        ResultStore::default()
    }

    /// Commits `record` on `principal`'s branch and returns its digest. `duplicate_result`
    /// (REQ-GDT.CHAR.RECORD-006), whatever the content, when a record for the same
    /// (run, characteristic) and stage, or one for the whole run where this one names a stage or
    /// the other way round, is visible to the committer: on the working branch for a
    /// person; on the agent or the working branch for an agent or a script. A full store is
    /// `store_full`.
    pub fn commit(&mut self, principal: Principal, record: ResultRecord) -> Result<Digest, RecordError> {
        let branch = Branch::for_principal(principal);
        if self.is_taken(principal, record.run(), record.characteristic(), record.stage()) {
            return Err(RecordError::DuplicateResult);
        }
        if self.records.len().saturating_add(self.voided_count) >= MAX_RECORDS {
            return Err(RecordError::StoreFull);
        }
        let digest = record.digest();
        self.records.insert(key(branch, &record), record);
        Ok(digest)
    }

    /// Marks the place of a committed record of the whole run without its content, for a host that
    /// reads the journal and does not evaluate every earlier result again. A second record there is
    /// then `duplicate_result`; [`ResultStore::get`] still answers `not_found`.
    pub fn reserve(&mut self, principal: Principal, run: RunId, char: CharId) {
        self.reserved.insert((Branch::for_principal(principal), run, char));
    }

    /// Commits all of `records`, as [`ResultStore::commit`] does one, or none of them.
    pub fn commit_all(&mut self, principal: Principal, records: Vec<ResultRecord>) -> Result<(), RecordError> {
        let mut added = ResultStore::new();
        for record in records {
            if self.is_taken(principal, record.run(), record.characteristic(), record.stage()) {
                return Err(RecordError::DuplicateResult);
            }
            added.commit(principal, record)?;
        }
        if self.records.len().saturating_add(self.voided_count).saturating_add(added.records.len()) > MAX_RECORDS {
            return Err(RecordError::StoreFull);
        }
        self.records.append(&mut added.records);
        Ok(())
    }

    /// Voids `record` on `principal`'s own branch (REQ-GDT.CHAR.RECORD-009). Only a direct reading
    /// can be voided (`not_voidable`), also one that was evaluated through a DMT row. The record is
    /// kept ([`ResultStore::voided`]), is no longer read by [`ResultStore::get`], and another one can
    /// be committed in its place. `not_found` when the branch has none for its run, characteristic and
    /// stage, also when an agent would void what a person committed; `not_current` when another record
    /// is in place, such as the one entered after the first was voided.
    pub fn void(&mut self, principal: Principal, record: &ResultRecord) -> Result<(), RecordError> {
        let key = key(Branch::for_principal(principal), record);
        let current = self.records.get(&key).ok_or(RecordError::NotFound)?;
        if current.digest() != record.digest() {
            return Err(RecordError::NotCurrent);
        }
        if current.evaluation_basis() != EvaluationBasis::DirectReading {
            return Err(RecordError::NotVoidable);
        }
        if let Some(record) = self.records.remove(&key) {
            let (branch, run, char, _) = key;
            self.voided.entry((branch, run, char)).or_default().push(record);
            self.voided_count = self.voided_count.saturating_add(1);
        }
        Ok(())
    }

    /// The voided records of (run, characteristic), of every stage, that `principal` sees, for each
    /// branch in the order in which they were voided. A person sees those of the working branch; an
    /// agent or a script those of the agent branch, then those of the working branch, as with
    /// [`ResultStore::get`].
    pub fn voided(&self, principal: Principal, run: &RunId, char: &CharId) -> Vec<&ResultRecord> {
        let of = |b: &Branch| self.voided.get(&(*b, run.clone(), char.clone()));
        seen_by(Branch::for_principal(principal)).iter().filter_map(of).flatten().collect()
    }

    /// The record of (run, characteristic) for the whole run as `principal` sees it (`not_found`,
    /// also when its stages have results): a person reads the working branch only; an agent or a
    /// script reads the agent branch, then the working branch.
    pub fn get(&self, principal: Principal, run: &RunId, char: &CharId) -> Result<&ResultRecord, RecordError> {
        self.get_stage(principal, run, char, None)
    }

    /// [`ResultStore::get`] for one stage of the run, or for the whole run without one. A record of
    /// the working branch that cannot stand beside one of the agent branch, because one of them is
    /// for a stage and the other for the whole run, is `not_found` to an agent or a script.
    pub fn get_stage(
        &self,
        principal: Principal,
        run: &RunId,
        char: &CharId,
        stage: Option<&StageId>,
    ) -> Result<&ResultRecord, RecordError> {
        for b in seen_by(Branch::for_principal(principal)) {
            if let Some(record) = self.records.get(&(*b, run.clone(), char.clone(), stage.cloned())) {
                return Ok(record);
            }
            if self.in_the_way(*b, run, char, stage) {
                break;
            }
        }
        Err(RecordError::NotFound)
    }

    /// Whether a record that `principal` sees is in the way of one for (run, characteristic) and
    /// `stage`, so that [`ResultStore::commit`] would answer `duplicate_result`.
    pub fn is_taken(&self, principal: Principal, run: &RunId, char: &CharId, stage: Option<&StageId>) -> bool {
        seen_by(Branch::for_principal(principal)).iter().any(|b| self.in_the_way(*b, run, char, stage))
    }

    fn in_the_way(&self, branch: Branch, run: &RunId, char: &CharId, stage: Option<&StageId>) -> bool {
        let at = |stage: Option<&StageId>| (branch, run.clone(), char.clone(), stage.cloned());
        if self.reserved.contains(&(branch, run.clone(), char.clone())) {
            return true;
        }
        match stage {
            Some(_) => self.records.contains_key(&at(None)) || self.records.contains_key(&at(stage)),
            // The stages sort right after the whole run.
            None => {
                let next = self.records.range(at(None)..).next();
                next.is_some_and(|((b, r, c, _), _)| (b, r, c) == (&branch, run, char))
            }
        }
    }

    /// Number of records on all branches, without the voided ones.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether the store holds no record.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

fn key(branch: Branch, record: &ResultRecord) -> Key {
    (branch, record.run().clone(), record.characteristic().clone(), record.stage().cloned())
}

/// The branches whose records are read from `branch`, in this order.
fn seen_by(branch: Branch) -> &'static [Branch] {
    match branch {
        Branch::Working => &[Branch::Working],
        Branch::Agent => &[Branch::Agent, Branch::Working],
    }
}

/// The record of (`run`, `char`), for `stage` if given, as `principal` sees it, with the ID
/// grammar checks of [`get_result`].
pub fn get_record<'s>(
    store: &'s ResultStore,
    principal: Principal,
    run: &str,
    char: &str,
    stage: Option<&str>,
) -> Result<&'s ResultRecord, RecordError> {
    let run = RunId::parse(run)?;
    let char = CharId::parse(char).ok_or(RecordError::InvalidField { field: "char" })?;
    let stage = stage.map(StageId::parse).transpose()?;
    store.get_stage(principal, &run, &char, stage.as_ref())
}

/// `gdt.get_result@1` (R0, REQ-GDT.CHAR.RECORD-007): the stored canonical JSON of the record
/// of (`run`, `char`), for one stage of the run if `stage` is given, as `principal` sees it
/// ([`ResultStore::get_stage`]). Errors: `invalid_field{run}`, `invalid_field{char}` and
/// `invalid_field{stage}` for IDs outside their grammar, `not_found`. Read-only.
pub fn get_result<'s>(
    store: &'s ResultStore,
    principal: Principal,
    run: &str,
    char: &str,
    stage: Option<&str>,
) -> Result<&'s [u8], RecordError> {
    get_record(store, principal, run, char, stage).map(ResultRecord::canonical_json)
}
