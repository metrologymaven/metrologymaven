//! The journal event of a check in a datum reference frame and its exact replay (AC-5 of
//! `GDT.LOC.ORIENT.CMDS` and of `GDT.LOC.POS.CMD`).
//!
//! Replay reads the parameters out of a recorded event, evaluates them again against the pinned
//! register, and compares the bytes of the rebuilt event with the recorded ones, so whatever else
//! the event says is checked too.

use super::command::read_request;
use super::{bad, canonical, commit, eval_for, Check, EvalError, EvalInputs, Evaluated};
use crate::chars::dprof::store::parse_principal;
use crate::chars::interp::{InterpretationPin, RegisterView};
use crate::chars::record::ResultStore;
use crate::dmt_flow::status::Purpose;
use crate::drf::build::{BuildInputs, ReplayRegisters};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeMap;

const MAX_EVENT_BYTES: usize = 64 * 1024;
const MAX_EVENT_DEPTH: usize = 16;

impl Evaluated {
    /// Canonical bytes of the journal event to append (`None` on a dry run).
    pub fn event(&self) -> Result<Option<Vec<u8>>, EvalError> {
        if self.dry_run {
            return Ok(None);
        }
        let mut fields = self.shared();
        fields.extend([
            ("interpretation_pin", self.trial.interpretation_pin().to_cvalue()),
            ("params", self.request.clone()),
            ("principal", CValue::Str(self.principal.as_str().to_owned())),
        ]);
        let event = canonical(&CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()))?;
        if event.len() > MAX_EVENT_BYTES {
            return Err(bad("event too long"));
        }
        Ok(Some(event))
    }
}

/// Result of exact replay over a sequence of journal entries.
#[derive(Debug, Clone)]
pub struct Replayed {
    /// The outcome.
    pub outcome: ReplayOutcome,
    /// Entries replayed before the outcome was reached.
    pub steps: usize,
    /// The records.
    pub store: ResultStore,
}

/// Replays `(entry_hash, principal, canonical_event_bytes)` entries in order. `inp` has the
/// characteristic of the entries.
pub fn replay(inp: &EvalInputs<'_>, regs: &ReplayRegisters<'_>, entries: &[(Digest, Principal, &[u8])]) -> Replayed {
    let mut store = ResultStore::new();
    for (steps, entry) in entries.iter().enumerate() {
        let outcome = replay_one(inp, regs, &mut store, entry);
        if outcome != ReplayOutcome::Identical {
            return Replayed { outcome, steps, store };
        }
    }
    Replayed { outcome: ReplayOutcome::Identical, steps: entries.len(), store }
}

fn replay_one(
    inp: &EvalInputs<'_>,
    regs: &ReplayRegisters<'_>,
    results: &mut ResultStore,
    &(entry_hash, principal, raw): &(Digest, Principal, &[u8]),
) -> ReplayOutcome {
    let Ok(CValue::Obj(event)) = fid_canon::parse_with_limits(raw, MAX_EVENT_BYTES, MAX_EVENT_DEPTH) else {
        return ReplayOutcome::NotReplayable;
    };
    let Some((check, recorded_principal, pin, params)) = read_event(&event) else {
        return ReplayOutcome::NotReplayable;
    };
    if recorded_principal != principal {
        return ReplayOutcome::Divergent;
    }
    let Ok(register) = RegisterView::for_replay(&pin, regs.store, regs.sources) else {
        return ReplayOutcome::NotReplayable;
    };
    let inputs = EvalInputs { frame: BuildInputs { register: &register, ..inp.frame }, ..*inp };
    let Ok(req) = read_request(check, params) else { return ReplayOutcome::NotReplayable };
    let Ok(ev) = eval_for(check, results, &inputs, principal, &req, false, Purpose::Replay) else {
        return ReplayOutcome::Divergent;
    };
    if !matches!(ev.event(), Ok(Some(rebuilt)) if rebuilt == raw) {
        return ReplayOutcome::Divergent;
    }
    match commit(results, principal, &ev, entry_hash) {
        Ok(_) => ReplayOutcome::Identical,
        Err(_) => ReplayOutcome::Divergent,
    }
}

type Recorded<'a> = (Check, Principal, InterpretationPin, &'a BTreeMap<String, CValue>);

fn read_event(event: &BTreeMap<String, CValue>) -> Option<Recorded<'_>> {
    let text = |k: &str| match event.get(k) {
        Some(CValue::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    let command = text("command")?;
    let check = Check::ALL.into_iter().find(|c| c.command() == command)?;
    let pin = fid_canon::to_canonical_bytes(event.get("interpretation_pin")?).ok()?;
    let Some(CValue::Obj(params)) = event.get("params") else { return None };
    Some((check, parse_principal(text("principal")?)?, InterpretationPin::from_canonical_bytes(&pin)?, params))
}
