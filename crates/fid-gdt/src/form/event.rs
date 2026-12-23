//! The journal event of a form check and its exact replay (`AC-5` of flatness, `AC-4` of the
//! others).
//!
//! Replay reads the request out of a recorded event, evaluates it again against the pinned
//! register, and compares the bytes of the rebuilt event with the recorded ones. Anything else
//! in the event, known or not, is therefore checked by that comparison.

use super::{canonical, commit, eval_for, Check, EvalError, EvalInputs, Evaluated, FormInput, FormRequest};
use crate::chars::dprof::store::parse_principal;
use crate::chars::interp::{InterpretationPin, RegisterView};
use crate::chars::record::ResultStore;
use crate::dim::radial::event::unhex;
use crate::dmt_flow::status::Purpose;
use crate::drf::build::ReplayRegisters;
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeMap;

const MAX_EVENT_BYTES: usize = 64 * 1024;
const MAX_EVENT_DEPTH: usize = 16;

impl Evaluated {
    /// Canonical bytes of the journal event to append (`None` on `--dry-run`). An event that replay
    /// would refuse to read is an error, so that none is journaled.
    pub fn event(&self) -> Result<Option<Vec<u8>>, EvalError> {
        if self.dry_run {
            return Ok(None);
        }
        let mut fields = self.shared();
        fields.extend([
            ("form", self.event_form.clone()),
            ("interpretation_pin", self.trial.interpretation_pin().to_cvalue()),
            ("principal", CValue::Str(self.principal.as_str().to_owned())),
            ("variant", self.variant.clone().map_or(CValue::Null, CValue::Str)),
        ]);
        let event = canonical(&CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()))?;
        if event.len() > MAX_EVENT_BYTES {
            return Err(EvalError::BadParams { reason: "event too long" });
        }
        Ok(Some(event))
    }
}

/// Result of exact replay over a sequence of journal entries.
#[derive(Debug, Clone)]
pub struct Replayed {
    pub outcome: ReplayOutcome,
    /// Entries replayed before the outcome was reached.
    pub steps: usize,
    pub store: ResultStore,
}

/// Replays `(entry_hash, principal, canonical_event_bytes)` entries in order.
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
    let Some((check, recorded_principal, pin, req)) = read_request(&event) else {
        return ReplayOutcome::NotReplayable;
    };
    if recorded_principal != principal {
        return ReplayOutcome::Divergent;
    }
    let Ok(register) = RegisterView::for_replay(&pin, regs.store, regs.sources) else {
        return ReplayOutcome::NotReplayable;
    };
    let inputs = EvalInputs { register: &register, ..*inp };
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

fn read_request(event: &BTreeMap<String, CValue>) -> Option<(Check, Principal, InterpretationPin, FormRequest<'_>)> {
    let text = |k: &str| match event.get(k) {
        Some(CValue::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    let check = Check::of_command(text("command")?)?;
    let principal = parse_principal(text("principal")?)?;
    let pin = fid_canon::to_canonical_bytes(event.get("interpretation_pin")?).ok()?;
    let pin = InterpretationPin::from_canonical_bytes(&pin)?;
    let variant = match event.get("variant")? {
        CValue::Null => None,
        CValue::Str(v) => Some(v.as_str()),
        _ => return None,
    };
    let input = match event.get("sections") {
        None => FormInput::Points(text("points")?),
        Some(v) => FormInput::Sections(section_names(v)?),
    };
    let near = match event.get("near") {
        None => None,
        Some(CValue::Arr(a)) => match a.as_slice() {
            [CValue::Str(x), CValue::Str(y), CValue::Str(z)] => Some([unhex(x).ok()?, unhex(y).ok()?, unhex(z).ok()?]),
            _ => return None,
        },
        Some(_) => return None,
    };
    Some((check, principal, pin, FormRequest { run: text("run")?, char: text("char")?, input, variant, near }))
}

/// The names in a `sections` field.
pub(super) fn section_names(v: &CValue) -> Option<Vec<&str>> {
    let CValue::Arr(items) = v else { return None };
    items.iter().map(|i| if let CValue::Str(s) = i { Some(s.as_str()) } else { None }).collect()
}
