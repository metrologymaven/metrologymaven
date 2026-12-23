//! Atomic hook rebuild on project reopen (`CORE.BUS.PIPE.STAGE` "Reopen",
//! `REQ-CORE.RPL.RECON.FOLD-008 (d)`).

use super::{invariant, Bus, CommitRecord};
use crate::error::BusError;
use crate::handler::Event;
use crate::policy::projection::{params_commitment, EntryOrigin, RequestBook};
use crate::principal::{PrincipalId, PrincipalRef};
use fid_canon::CValue;
use fid_journal::branch::{EntryOrigin as JournalOrigin, EventSource};
use fid_journal::{Field, HeaderBody, VerifiedEntry, GENESIS_PREV};
use fid_types::CommandId;

/// Reconstructs the [`CommitRecord`] and decoded [`Event`] list for one verified journal entry.
fn record_from_verified<'a>(entry: &'a VerifiedEntry) -> Result<(CommitRecord<'a>, Vec<Event>), BusError> {
    match &entry.header().body {
        HeaderBody::Command(cmd) => {
            let Some(CValue::Arr(raw_events)) = entry.payload().values.get(&Field::Events) else {
                return Err(invariant(&format!("verified command entry {} lacks events array", entry.header().seq)));
            };
            let events = raw_events
                .iter()
                .map(|v| {
                    Event::from_value(v.clone())
                        .map_err(|e| invariant(&format!("verified entry {} event envelope: {e}", entry.header().seq)))
                })
                .collect::<Result<Vec<_>, BusError>>()?;
            let Some(args) = entry.payload().values.get(&Field::Args) else {
                return Err(invariant(&format!("verified command entry {} lacks args opening", entry.header().seq)));
            };
            let Some(CValue::Str(ident_str)) = entry.payload().values.get(&Field::Identity) else {
                return Err(invariant(&format!(
                    "verified command entry {} principal identity is not a string",
                    entry.header().seq
                )));
            };
            let pid = PrincipalId::new(ident_str).map_err(|_| {
                invariant(&format!("verified command entry {} identity is malformed", entry.header().seq))
            })?;
            let command = CommandId::parse(&format!("{}@{}", cmd.id, cmd.major)).map_err(|_| {
                invariant(&format!("verified command entry {} command id is malformed", entry.header().seq))
            })?;
            let pc = params_commitment(args).map_err(|_| {
                invariant(&format!("verified command entry {} arguments have no canonical form", entry.header().seq))
            })?;
            let origin = EntryOrigin::new(PrincipalRef { kind: entry.header().principal.kind, id: pid }, command, pc);
            let journal = JournalOrigin {
                kind: entry.header().principal.kind,
                command: cmd.id.clone(),
                major: cmd.major,
                class: cmd.class,
                branch: entry.header().branch.clone(),
                source: EventSource::Handler,
                human_assertion: entry.header().human_assertion.clone(),
            };
            let record = CommitRecord {
                origin: Some(origin),
                journal: Some(journal),
                decided_at: entry.decided_at(),
                header: entry.header(),
                payload: entry.payload(),
                args: Some(args),
            };
            Ok((record, events))
        }
        HeaderBody::SessionHeader(_) | HeaderBody::PrincipalUpgrade(_) | HeaderBody::HeadMove(_) => {
            let record = CommitRecord {
                origin: None,
                journal: None,
                decided_at: entry.decided_at(),
                header: entry.header(),
                payload: entry.payload(),
                args: None,
            };
            let events = match &entry.header().body {
                HeaderBody::HeadMove(moved) => vec![super::head_move::event_of(&entry.header().branch, moved)?],
                _ => Vec::new(),
            };
            Ok((record, events))
        }
    }
}

impl RequestBook {
    /// [`RequestBook::apply_entry`] for an entry of the journal; an entry that is no command changes
    /// nothing.
    pub fn apply_verified(&mut self, entry: &VerifiedEntry) -> Result<(), BusError> {
        let (record, events) = record_from_verified(entry)?;
        record.origin().map_or(Ok(()), |origin| self.apply_entry(origin, &events))
    }
}

impl Bus {
    /// Atomically rebuilds every registered [`crate::pipeline::CommitHook`] by streaming all
    /// verified entries from the Record Journal in append order and folding them through the
    /// same staged `precommit` + `install` contract used during live commits
    /// (`CORE.BUS.PIPE.STAGE` "Reopen").
    ///
    /// - Acquires the bus's commit lock and refuses if the bus is poisoned.
    /// - Stages every registered hook ONCE; if any entry fails verification or any hook's
    ///   `precommit` refuses, aborts immediately and drops all staged copies so live hook
    ///   states remain completely untouched.
    /// - Calls `install()` on every staged hook only after all entries succeed (poisoning the
    ///   bus if `install()` itself refuses).
    /// - Returns the number of verified journal entries folded.
    pub fn rebuild_hooks(&self) -> Result<u64, BusError> {
        let Ok(_lock) = self.handle.sync.commit_lock.lock() else {
            self.handle.poison();
            return Err(invariant(
                "an earlier commit panicked while holding the commit lock; the bus is poisoned; reopen the project",
            ));
        };
        self.handle.refuse_if_poisoned()?;
        let mut staged = self.handle.hooks.stage_all()?;
        let mut count: u64 = 0;
        let mut last_hash = GENESIS_PREV;
        self.handle.journal.for_each_verified_entry(&mut |entry| {
            let hash = entry.header().hash;
            let (record, events) = record_from_verified(&entry)?;
            staged.precommit_entry(&record, &events)?;
            last_hash = hash;
            count = count.saturating_add(1);
            Ok(())
        })?;
        if let Err(e) = staged.install(last_hash) {
            self.handle.poison();
            return Err(e);
        }
        Ok(count)
    }
}
