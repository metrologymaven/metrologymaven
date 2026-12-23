//! Replay execution loop, old-major dispatch, and step cursor. Spec node `CORE.RPL.EXEC.LOOP`.
//!
//! Walks a journal [`Span`] in strictly increasing sequence order, skips non-W entries
//! (`R0`, `R1`, non-command entries such as `session_header`, `principal_upgrade`, `head_move`,
//! and non-W side-effect classes `X1`/`I1`/`D1`/`M1`/`S1`/`A0`), verifies each W-class
//! (`W1`/`W2`/`W3`) entry's recorded arguments and events against its header commitments,
//! resolves command lifecycle state (`Active`/`Deprecated`/`Hidden`/`Removed`) and migrator
//! chains via [`ReplayCatalog`], dispatches through [`ReplayBus`] as principal `system`
//! (`id = "replay"`, `on_behalf_of = requester`) with class-N observations from
//! [`ObservationSource`], routes every replayed commit to a replay-owned [`JournalSink`]
//! (never appending to the source project), and assembles a [`StepComparison`] for
//! [`crate::classify::classify`].
//!
//! [`ReplayCursor`] advances exactly one W-class entry per [`ReplayCursor::step`] call and
//! returns the step comparison plus post-step scratch [`DocState::digest`]. Cooperative
//! cancellation via [`CancelCheck`] is checked before starting each step, returning completed
//! steps marked `cancelled: true` without poisoning [`ObservationSource`].
//!
//! Everything in the default feature set is deterministic (`D0`), `wasm32-wasip1`-clean,
//! panics-free, `unsafe`-free, and uses ordered collections (`BTreeMap`/`BTreeSet`) only.

pub mod bus;
pub mod catalog;
#[cfg(feature = "store")]
pub mod store_adapter;
pub mod types;

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::CValue;
use fid_journal::promote::{PROMOTE_BRANCH, PROMOTE_PROTECTED_BRANCH};
use fid_journal::{
    commitment, same_attested_kernel, validate_header_value, verify_commitment, EntryHeader, EntryPayload, Field,
    HeaderBody, Manifests, FIRST_SEQ, GENESIS_PREV,
};
use fid_types::{CommandId, CommandName, Determinism, Digest};

use crate::classify::{Decision, DeterminismExt, Limit, Output, StepComparison};
use crate::snapshot::DocState;
use crate::subst::{ObservationSource, SubstError};

pub use bus::{
    BusStepError, DispatchOutput, MemSpanSource, ReplayBus, ReplayDispatchContext, ReplayDispatchTable, ReplayHandler,
    ReplayHandlerCtx, SpanSource,
};
pub use catalog::{MigratorRegistry, MigratorTransform, ReplayCatalog, ReplayMigrator, ResolvedCommand};
#[cfg(feature = "store")]
pub use store_adapter::{StoreBlobSource, StoreSpanSource};
#[cfg(feature = "test-support")]
pub use types::span_to_recorded_span_trusting;
pub use types::{
    entry_to_recorded_step, is_replay_engine_principal, is_w_class, payload_from_value, span_to_recorded_span,
    span_to_recorded_span_but, CallerPrincipal, CancelCheck, JournalSink, MigratorId, NeverCancel, PrincipalCheck,
    RecordedOutput, RecordingSink, ReplayCall, ReplayCancelSource, ReplayCancelToken, ReplayConfig, ReplayEntry,
    ReplayLimits, ReplayPrincipal, ReplayRun, Requester, RunError, ScratchCommit, ScratchSink, Span, StepError,
    StepRecord, DEFAULT_MAX_COMMANDS, DEFAULT_MAX_COMMITS, DEFAULT_MAX_DECISIONS_PER_STEP, DEFAULT_MAX_ERROR_MSG_BYTES,
    DEFAULT_MAX_EVENTS_PER_STEP, DEFAULT_MAX_LIMITS_PER_STEP, DEFAULT_MAX_MIGRATORS, DEFAULT_MAX_MIGRATOR_HOPS,
    DEFAULT_MAX_OUTPUTS_PER_STEP, MAX_BRANCH_BYTES, MAX_COMMANDS_CAP, MAX_DECISION_BYTES, MAX_ERROR_MSG_BYTES_CAP,
    MAX_MIGRATORS_CAP, MAX_MIGRATOR_HOPS_CAP, MAX_MIGRATOR_ID_BYTES, MAX_PER_STEP_CAP, MAX_REQUESTER_ID_BYTES,
    REPLAY_PRINCIPAL_ID,
};

use types::{truncate_utf8, validate_clean_id};

// ------------------------------------------------------------------ validation helpers

fn validate_decisions(label: &str, decisions: &[String], max_decisions: usize) -> Result<(), RunError> {
    if decisions.len() > max_decisions {
        return Err(RunError::LimitExceeded(format!(
            "{label}: {} decisions exceeds max_decisions_per_step ({max_decisions})",
            decisions.len()
        )));
    }
    for (idx, d) in decisions.iter().enumerate() {
        validate_clean_id(d, MAX_DECISION_BYTES, &format!("{label} decision[{idx}]"))?;
    }
    Ok(())
}

/// Whether `entry` is a promotion that gives its branch the state `parent` of another one, as its event
/// says. Without a payload that cannot be seen, and such an entry is not replayable anyway.
fn brings_state(entry: &ReplayEntry, parent: &fid_canon::Digest) -> bool {
    let HeaderBody::Command(command) = &entry.header.body else { return false };
    if ![PROMOTE_BRANCH, PROMOTE_PROTECTED_BRANCH].contains(&command.id.as_str()) {
        return false;
    }
    let Some(payload) = &entry.payload else { return true };
    let Some(CValue::Arr(events)) = payload.values.get(&Field::Events) else { return false };
    let head = CValue::Str(parent.to_string());
    events.iter().any(|event| match event {
        CValue::Obj(o) => matches!(o.get("body"), Some(CValue::Obj(body)) if body.get("source_head") == Some(&head)),
        _ => false,
    })
}

fn validate_span_entries(span: &Span, entries: &[ReplayEntry], limits: &ReplayLimits) -> Result<(), RunError> {
    span.validate()?;
    limits.validate()?;
    if entries.len() > limits.max_steps {
        return Err(RunError::LimitExceeded(format!(
            "span contains {} entries, exceeding max_steps ({})",
            entries.len(),
            limits.max_steps
        )));
    }
    let started_at_genesis = entries.first().is_some_and(|e| e.header.seq == FIRST_SEQ);
    let mut expected_stream: Option<&str> = None;
    let mut last: Option<(u64, fid_canon::Digest)> = None;
    let mut last_state: Option<fid_canon::Digest> = None;
    // The entries after the last state. A session or a confirmation changes no state, but the work that
    // follows can start from any of them: others may have come and gone since, as an agent does whose work
    // is on a branch of its own (CORE.BUS.ROUTE).
    let mut since_state: BTreeSet<[u8; 32]> = BTreeSet::new();
    let mut seen_hashes: BTreeSet<[u8; 32]> = BTreeSet::new();
    let mut saw_head_move = false;

    for entry in entries {
        let hdr = &entry.header;
        if hdr.seq < FIRST_SEQ {
            return Err(RunError::SpanInvalid(format!("entry seq {} is below FIRST_SEQ ({FIRST_SEQ})", hdr.seq)));
        }
        if hdr.branch != span.branch {
            return Err(RunError::SpanInvalid(format!(
                "entry {} belongs to branch {:?}, expected {:?}",
                hdr.seq, hdr.branch, span.branch
            )));
        }
        if hdr.seq < span.from_seq || hdr.seq > span.to_seq {
            return Err(RunError::SpanInvalid(format!(
                "entry seq {} is outside span {}..={}",
                hdr.seq, span.from_seq, span.to_seq
            )));
        }
        match expected_stream {
            None => expected_stream = Some(&hdr.stream),
            Some(s) if s != hdr.stream => {
                return Err(RunError::SpanInvalid(format!(
                    "entry {}: stream {:?} differs from span stream {:?}",
                    hdr.seq, hdr.stream, s
                )));
            }
            Some(_) => {}
        }
        if (hdr.seq == FIRST_SEQ) != (hdr.prev == GENESIS_PREV) {
            return Err(RunError::SpanInvalid(format!(
                "entry {}: genesis prev rule violated (seq={}, prev={})",
                hdr.seq, hdr.seq, hdr.prev
            )));
        }
        if hdr.seq == FIRST_SEQ && hdr.logical_parent.is_some() {
            return Err(RunError::SpanInvalid(format!(
                "entry {}: genesis entry must not have a logical_parent",
                hdr.seq
            )));
        }
        if let Some(lp) = hdr.logical_parent {
            if lp == hdr.hash {
                return Err(RunError::SpanInvalid(format!(
                    "entry {}: logical_parent {lp} must not reference the entry itself",
                    hdr.seq
                )));
            }
        }
        hdr.verify_hash()
            .map_err(|e| RunError::SpanInvalid(format!("entry {}: header hash check failed: {e}", hdr.seq)))?;
        validate_header_value(&hdr.to_value())
            .map_err(|e| RunError::SpanInvalid(format!("entry {}: header schema invalid: {e}", hdr.seq)))?;

        if let HeaderBody::HeadMove(hm) = &hdr.body {
            if hm.to == hdr.hash {
                return Err(RunError::SpanInvalid(format!(
                    "entry {}: head_move target {} must not reference the entry itself",
                    hdr.seq, hm.to
                )));
            }
            saw_head_move = true;
            seen_hashes.insert(hm.to.0);
        }

        if let Some((prev_seq, prev_hash)) = last {
            if hdr.seq <= prev_seq {
                return Err(RunError::SpanInvalid(format!(
                    "non-monotonic sequence: entry {} follows {}",
                    hdr.seq, prev_seq
                )));
            }
            if prev_seq.checked_add(1) == Some(hdr.seq) {
                if hdr.prev != prev_hash {
                    return Err(RunError::SpanInvalid(format!(
                        "entry {}: broken prev link (expected {}, found {})",
                        hdr.seq, prev_hash, hdr.prev
                    )));
                }
            } else if hdr.prev == prev_hash {
                return Err(RunError::SpanInvalid(format!(
                    "entry {}: prev {} skips missing sequence numbers after {}",
                    hdr.seq, hdr.prev, prev_seq
                )));
            }
            if let Some(lp) = hdr.logical_parent {
                let lp_ok = if saw_head_move {
                    seen_hashes.contains(&lp.0)
                } else if let Some(last_st) = last_state {
                    lp == last_st || lp == prev_hash || since_state.contains(&lp.0)
                } else if started_at_genesis {
                    seen_hashes.contains(&lp.0)
                } else {
                    // Sub-span or forked branch before its first logical-state entry:
                    // `lp` may legitimately point to a prior state before `span.from_seq`
                    // or on a parent branch (physical `prev` chain is verified by
                    // `StoreSpanSource` / `MemSpanSource`).
                    true
                };
                if !lp_ok && !brings_state(entry, &lp) {
                    return Err(RunError::SpanInvalid(format!(
                        "entry {}: logical_parent {lp} does not link to prior branch state (prev_seq={prev_seq})",
                        hdr.seq
                    )));
                }
            }
        }

        if let HeaderBody::Command(cmd) = &hdr.body {
            let name = CommandName::parse(&cmd.id).map_err(|e| {
                RunError::SpanInvalid(format!("entry {}: invalid command name {:?}: {e}", hdr.seq, cmd.id))
            })?;
            CommandId::new(&name, cmd.major).map_err(|e| {
                RunError::SpanInvalid(format!("entry {}: invalid command id {}@{}: {e}", hdr.seq, cmd.id, cmd.major))
            })?;
        }
        validate_decisions(
            &format!("entry {} recorded", hdr.seq),
            &entry.recorded_decisions,
            limits.max_decisions_per_step,
        )?;
        seen_hashes.insert(hdr.hash.0);
        if matches!(hdr.body, HeaderBody::Command(_) | HeaderBody::HeadMove(_)) {
            last_state = Some(hdr.hash);
            since_state.clear();
        } else if hdr.body.says_who_works() {
            since_state.insert(hdr.hash.0);
        }
        last = Some((hdr.seq, hdr.hash));
    }
    Ok(())
}

fn verify_recorded_payload(header: &EntryHeader, payload: &EntryPayload) -> Result<CValue, String> {
    for &field in Field::ALL {
        let has_salt = payload.salts.contains_key(&field);
        let has_val = payload.values.contains_key(&field);
        if header.commitment(field).is_some() {
            verify_commitment(header, field, payload.salts.get(&field), payload.values.get(&field))
                .map_err(|e| format!("{} commitment check failed: {e}", field.as_str()))?;
        } else if has_salt || has_val {
            return Err(format!("unexpected uncommitted payload field {}", field.as_str()));
        }
    }

    if header.commitment(Field::Events).is_some() {
        let Some(CValue::Arr(ev)) = payload.values.get(&Field::Events) else {
            return Err("committed events value is not an array".to_string());
        };
        header.event_sources(ev.len()).map_err(|e| format!("events count disagrees with header event_sources: {e}"))?;
    }

    payload.values.get(&Field::Args).cloned().ok_or_else(|| "payload missing committed args value".to_string())
}

fn extract_recorded_outputs(entry: &ReplayEntry) -> Result<Vec<RecordedOutput>, String> {
    let HeaderBody::Command(cmd) = &entry.header.body else {
        if !entry.recorded_outputs.is_empty() {
            return Err("non-command entry carries recorded_outputs".to_string());
        }
        return Ok(Vec::new());
    };

    if entry.recorded_outputs.is_empty() {
        return Ok(cmd
            .outputs
            .iter()
            .map(|o| RecordedOutput {
                kind: o.entity.clone().unwrap_or_else(|| "output".to_string()),
                value: None,
                digest: Digest::from_bytes(o.digest.0),
            })
            .collect());
    }

    if entry.recorded_outputs.len() != cmd.outputs.len() {
        return Err(format!(
            "recorded_outputs count ({}) disagrees with header.command.outputs count ({})",
            entry.recorded_outputs.len(),
            cmd.outputs.len()
        ));
    }

    for (i, (rec, hdr_out)) in entry.recorded_outputs.iter().zip(cmd.outputs.iter()).enumerate() {
        let hdr_digest = Digest::from_bytes(hdr_out.digest.0);
        if rec.digest != hdr_digest {
            return Err(format!(
                "recorded_outputs[{i}] digest ({}) disagrees with committed header digest ({hdr_digest})",
                rec.digest
            ));
        }
        if let Some(ref ent) = hdr_out.entity {
            if rec.kind != *ent {
                return Err(format!(
                    "recorded_outputs[{i}] kind ({:?}) disagrees with committed header entity ({ent:?})",
                    rec.kind
                ));
            }
        } else if validate_clean_id(&rec.kind, MAX_DECISION_BYTES, "recorded output kind").is_err() {
            return Err(format!("recorded_outputs[{i}] kind ({:?}) is invalid", rec.kind));
        }
    }

    Ok(entry.recorded_outputs.clone())
}

fn check_finite_outputs(label: &str, outputs: &[RecordedOutput]) -> Result<(), String> {
    for (idx, out) in outputs.iter().enumerate() {
        if let Some(v) = out.value {
            if !v.is_finite() {
                return Err(format!("{label} output[{idx}] ({}) has non-finite value", out.kind));
            }
        }
    }
    Ok(())
}

fn check_finite_limits(label: &str, limits: &[Limit]) -> Result<(), String> {
    for (idx, lim) in limits.iter().enumerate() {
        if !lim.value.is_finite() {
            return Err(format!("{label} limit[{idx}] ({}) has non-finite value", lim.kind));
        }
    }
    Ok(())
}

fn merge_limits(
    seq: u64,
    recorded_limits: &[Limit],
    replayed_limits: &[Limit],
    max_limits: usize,
) -> Result<Vec<Limit>, RunError> {
    let mut merged = Vec::new();
    let mut seen: BTreeSet<(String, u64)> = BTreeSet::new();
    for lim in recorded_limits.iter().chain(replayed_limits.iter()) {
        let norm_bits = if lim.value == 0.0 { 0.0_f64.to_bits() } else { lim.value.to_bits() };
        if seen.insert((lim.kind.clone(), norm_bits)) {
            if merged.len() >= max_limits {
                return Err(RunError::LimitExceeded(format!(
                    "entry {seq}: merged decision limits exceed max_limits_per_step ({max_limits})"
                )));
            }
            merged.push(lim.clone());
        }
    }
    Ok(merged)
}

fn divergent_comparison(
    class: Determinism,
    same_kernel: bool,
    same_platform_class: bool,
    replayed_tag: &str,
) -> StepComparison {
    StepComparison {
        class,
        same_kernel,
        same_platform_class,
        outputs: Vec::new(),
        decisions: vec![Decision { recorded: "ok".to_string(), replayed: replayed_tag.to_string() }],
        limits: Vec::new(),
        missing: None,
    }
}

fn missing_comparison(
    class: Determinism,
    same_kernel: bool,
    same_platform_class: bool,
    missing: String,
) -> StepComparison {
    StepComparison {
        class,
        same_kernel,
        same_platform_class,
        outputs: Vec::new(),
        decisions: Vec::new(),
        limits: Vec::new(),
        missing: Some(missing),
    }
}

struct ComparisonInputs<'a> {
    class: Determinism,
    same_kernel: bool,
    same_platform_class: bool,
    recorded_outputs: &'a [RecordedOutput],
    replayed_outputs: &'a [RecordedOutput],
    recorded_decisions: &'a [String],
    replayed_decisions: &'a [String],
    limits: Vec<Limit>,
    events_commit_mismatch: Option<(String, String)>,
}

fn assemble_comparison(inp: ComparisonInputs<'_>) -> StepComparison {
    let ComparisonInputs {
        class,
        same_kernel,
        same_platform_class,
        recorded_outputs,
        replayed_outputs,
        recorded_decisions,
        replayed_decisions,
        limits,
        events_commit_mismatch,
    } = inp;
    let mut outputs = Vec::new();
    let mut decisions = Vec::new();

    let out_len = recorded_outputs.len().max(replayed_outputs.len());
    for i in 0..out_len {
        match (recorded_outputs.get(i), replayed_outputs.get(i)) {
            (Some(rec), Some(rep)) if rec.kind == rep.kind => match (rec.value, rep.value) {
                (Some(rv), Some(pv)) => {
                    outputs.push(Output {
                        kind: rec.kind.clone(),
                        recorded: rv,
                        replayed: pv,
                        recorded_digest: rec.digest.as_str().to_string(),
                        replayed_digest: rep.digest.as_str().to_string(),
                    });
                }
                (None, Some(pv)) => {
                    if rec.digest == rep.digest {
                        outputs.push(Output {
                            kind: rec.kind.clone(),
                            recorded: pv,
                            replayed: pv,
                            recorded_digest: rec.digest.as_str().to_string(),
                            replayed_digest: rep.digest.as_str().to_string(),
                        });
                    } else {
                        // Cannot prove tolerance equivalence without the recorded numeric value;
                        // fail closed to Divergent while preserving real numeric `pv` for Marginal.
                        decisions.push(Decision {
                            recorded: format!("output[{i}]:{}", rec.digest),
                            replayed: format!("output[{i}]:{}", rep.digest),
                        });
                        outputs.push(Output {
                            kind: rec.kind.clone(),
                            recorded: 0.0,
                            replayed: pv,
                            recorded_digest: rec.digest.as_str().to_string(),
                            replayed_digest: rep.digest.as_str().to_string(),
                        });
                    }
                }
                (rec_val, None) => {
                    if rec.digest != rep.digest {
                        decisions.push(Decision {
                            recorded: format!("output[{i}]:{}", rec.digest),
                            replayed: format!("output[{i}]:{}", rep.digest),
                        });
                    }
                    // Tag digest-only outputs so fabricated `0.0` can never falsely match numeric
                    // decision limits for `rec.kind` and emit a spurious `Annotation::Marginal`.
                    outputs.push(Output {
                        kind: format!("digest_only:{}", rec.kind),
                        recorded: rec_val.unwrap_or(0.0),
                        replayed: 0.0,
                        recorded_digest: rec.digest.as_str().to_string(),
                        replayed_digest: rep.digest.as_str().to_string(),
                    });
                }
            },
            (Some(rec), Some(rep)) => {
                let kind = if rep.value.is_some() { rep.kind.clone() } else { format!("digest_only:{}", rec.kind) };
                outputs.push(Output {
                    kind,
                    recorded: rec.value.unwrap_or(0.0),
                    replayed: rep.value.unwrap_or(0.0),
                    recorded_digest: rec.digest.as_str().to_string(),
                    replayed_digest: rep.digest.as_str().to_string(),
                });
                decisions.push(Decision {
                    recorded: format!("output[{i}]:{}", rec.kind),
                    replayed: format!("output[{i}]:{}", rep.kind),
                });
            }
            (Some(rec), None) => {
                outputs.push(Output {
                    kind: format!("digest_only:{}", rec.kind),
                    recorded: rec.value.unwrap_or(0.0),
                    replayed: 0.0,
                    recorded_digest: rec.digest.as_str().to_string(),
                    replayed_digest: "<missing>".to_string(),
                });
                decisions.push(Decision {
                    recorded: format!("output[{i}]:{}", rec.kind),
                    replayed: "<missing>".to_string(),
                });
            }
            (None, Some(rep)) => {
                let kind = if rep.value.is_some() { rep.kind.clone() } else { format!("digest_only:{}", rep.kind) };
                outputs.push(Output {
                    kind,
                    recorded: 0.0,
                    replayed: rep.value.unwrap_or(0.0),
                    recorded_digest: "<missing>".to_string(),
                    replayed_digest: rep.digest.as_str().to_string(),
                });
                decisions.push(Decision {
                    recorded: "<missing>".to_string(),
                    replayed: format!("output[{i}]:{}", rep.kind),
                });
            }
            (None, None) => {}
        }
    }

    let min_dec = recorded_decisions.len().min(replayed_decisions.len());
    for i in 0..min_dec {
        if let (Some(rec_s), Some(rep_s)) = (recorded_decisions.get(i), replayed_decisions.get(i)) {
            decisions.push(Decision { recorded: rec_s.clone(), replayed: rep_s.clone() });
        }
    }
    if recorded_decisions.len() != replayed_decisions.len() {
        for i in min_dec..recorded_decisions.len() {
            if let Some(rec_s) = recorded_decisions.get(i) {
                decisions.push(Decision { recorded: rec_s.clone(), replayed: "<missing>".to_string() });
            }
        }
        for i in min_dec..replayed_decisions.len() {
            if let Some(rep_s) = replayed_decisions.get(i) {
                decisions.push(Decision { recorded: "<missing>".to_string(), replayed: rep_s.clone() });
            }
        }
        decisions.push(Decision {
            recorded: format!("decision_count:{}", recorded_decisions.len()),
            replayed: format!("decision_count:{}", replayed_decisions.len()),
        });
    }

    if let Some((rec_ev, rep_ev)) = events_commit_mismatch {
        decisions.push(Decision { recorded: format!("events:{rec_ev}"), replayed: format!("events:{rep_ev}") });
    }

    StepComparison { class, same_kernel, same_platform_class, outputs, decisions, limits, missing: None }
}

fn is_w_entry(entry: &ReplayEntry) -> bool {
    matches!(&entry.header.body, HeaderBody::Command(cmd) if is_w_class(cmd.class))
}

fn find_next_w_index(entries: &[ReplayEntry], from: usize) -> Option<usize> {
    (from..entries.len()).find(|&i| entries.get(i).is_some_and(is_w_entry))
}

// ------------------------------------------------------------------ ReplayCursor

/// Step-by-step replay execution cursor (`CORE.RPL.EXEC.LOOP` REQ-006, REQ-007, AC-4, AC-5).
///
/// Advances exactly one W-class journal entry per [`ReplayCursor::step`] call, applies replayed
/// events transactionally to a replay-owned scratch [`DocState`], emits every replayed commit to
/// the caller's [`JournalSink`], and returns the [`StepRecord`] containing both the
/// [`StepComparison`] and post-step scratch `state_digest`.
pub struct ReplayCursor<'a, 'obs, S, B, K, C>
where
    S: DocState,
    B: ReplayBus,
    K: JournalSink,
    C: CancelCheck,
{
    span: Span,
    entries: Vec<ReplayEntry>,
    index: usize,
    scratch: S,
    sink: K,
    bus: B,
    catalog: &'a ReplayCatalog,
    observations: &'a ObservationSource<'obs>,
    cancel: C,
    principal: ReplayPrincipal,
    config: ReplayConfig,
    cancelled: bool,
    failed: Option<String>,
    steps_completed: usize,
    commits_written: usize,
    skipped_entries: usize,
}

impl<'a, 'obs, S, B, K, C> ReplayCursor<'a, 'obs, S, B, K, C>
where
    S: DocState,
    B: ReplayBus,
    K: JournalSink,
    C: CancelCheck,
{
    /// Opens a validated cursor over `span` read from `source`.
    ///
    /// Fails closed up front if `span`, `config.limits`, or the entries returned by `source`
    /// violate sequence monotonicity, branch/stream match, header hash/schema, `prev` /
    /// `logical_parent` linkage, decision text validity, or `max_steps` bounds.
    #[allow(clippy::too_many_arguments)]
    pub fn new<Src: SpanSource + ?Sized>(
        span: Span,
        source: &Src,
        observations: &'a ObservationSource<'obs>,
        catalog: &'a ReplayCatalog,
        bus: B,
        requester: Requester,
        initial_state: S,
        sink: K,
        cancel: C,
        config: ReplayConfig,
    ) -> Result<Self, RunError> {
        span.validate()?;
        config.limits.validate()?;
        let entries = source.entries(&span)?;
        validate_span_entries(&span, &entries, &config.limits)?;
        Ok(Self {
            span,
            entries,
            index: 0,
            scratch: initial_state,
            sink,
            bus,
            catalog,
            observations,
            cancel,
            principal: ReplayPrincipal::new(requester),
            config,
            cancelled: false,
            failed: None,
            steps_completed: 0,
            commits_written: 0,
            skipped_entries: 0,
        })
    }

    pub fn span(&self) -> &Span {
        &self.span
    }

    /// Sequence number of the next pending W-class entry, or `None` if exhausted, cancelled, or failed.
    pub fn next_seq(&self) -> Option<u64> {
        if self.cancelled || self.failed.is_some() {
            return None;
        }
        find_next_w_index(&self.entries, self.index).and_then(|i| self.entries.get(i)).map(|e| e.header.seq)
    }

    pub fn scratch(&self) -> &S {
        &self.scratch
    }

    pub fn sink(&self) -> &K {
        &self.sink
    }

    pub fn into_parts(self) -> (S, K) {
        (self.scratch, self.sink)
    }

    pub fn principal(&self) -> &ReplayPrincipal {
        &self.principal
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    /// Returns `true` iff a fatal error halted this cursor (`StateApplyFailed`, `SinkFailed`, etc.).
    pub fn is_failed(&self) -> bool {
        self.failed.is_some()
    }

    pub fn steps_completed(&self) -> usize {
        self.steps_completed
    }

    pub fn commits_written(&self) -> usize {
        self.commits_written
    }

    pub fn skipped_entries(&self) -> usize {
        self.skipped_entries
    }

    /// Current scratch [`DocState::digest`].
    pub fn state_digest(&self) -> Digest {
        self.scratch.digest()
    }

    /// Advances the cursor by exactly one W-class entry (`REQ-006`).
    ///
    /// Skips non-W entries (`R0`, `R1`, `session_header`, `principal_upgrade`, `head_move`,
    /// and non-W classes) cleanly without emitting commits or mutating scratch state.
    /// Checks cancellation BEFORE opening the next step's [`crate::subst::StepObservations`]
    /// (`REQ-007`). If a fatal [`RunError`] occurs, the cursor latches into a failed state
    /// without advancing `index` or mutating `scratch`.
    pub fn step(&mut self) -> Result<Option<StepRecord>, RunError> {
        if let Some(ref why) = self.failed {
            return Err(RunError::CursorFailed(why.clone()));
        }
        if self.cancelled {
            return Ok(None);
        }

        // Skip non-W entries until we reach either a W-class entry or the end of the span.
        while let Some(entry) = self.entries.get(self.index) {
            if is_w_entry(entry) {
                break;
            }
            self.skipped_entries = self.skipped_entries.saturating_add(1);
            self.index += 1;
        }

        let Some(entry) = self.entries.get(self.index) else {
            return Ok(None);
        };

        // Check cancellation BEFORE executing the next step or opening StepObservations (REQ-007).
        if self.cancel.is_cancelled() {
            self.cancelled = true;
            return Ok(None);
        }

        match execute_one_step(
            entry,
            &self.principal,
            self.catalog,
            self.observations,
            &self.bus,
            &mut self.scratch,
            &mut self.sink,
            &self.cancel,
            &self.config,
            &mut self.commits_written,
        ) {
            Ok(record) => {
                self.index += 1;
                self.steps_completed = self.steps_completed.saturating_add(1);
                Ok(Some(record))
            }
            Err(err) => {
                self.failed = Some(err.to_string());
                Err(err)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_one_step<S, B, K, C>(
    entry: &ReplayEntry,
    principal: &ReplayPrincipal,
    catalog: &ReplayCatalog,
    observations: &ObservationSource<'_>,
    bus: &B,
    scratch: &mut S,
    sink: &mut K,
    cancel: &C,
    config: &ReplayConfig,
    commits_written: &mut usize,
) -> Result<StepRecord, RunError>
where
    S: DocState,
    B: ReplayBus,
    K: JournalSink,
    C: CancelCheck,
{
    let seq = entry.header.seq;
    let entry_hash = Digest::from_bytes(entry.header.hash.0);
    let HeaderBody::Command(cmd) = &entry.header.body else {
        return Err(RunError::SpanInvalid(format!("entry {seq}: expected command entry")));
    };
    let cmd_name = CommandName::parse(&cmd.id)
        .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: invalid command name {:?}: {e}", cmd.id)))?;
    let recorded_command = CommandId::new(&cmd_name, cmd.major)
        .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: invalid command id {}@{}: {e}", cmd.id, cmd.major)))?;

    let recorded = entry.header.manifests;
    let replaying = Manifests {
        registry: recorded.registry,
        kernel: fid_canon::Digest(config.replay_kernel.to_bytes()),
        kernel_state: None,
    };
    let same_kernel = same_attested_kernel(&recorded, &replaying);
    let same_platform = config.same_platform_class;
    let class = cmd.determinism;
    let limits = &config.limits;

    // Step 1: Check recorded metadata bounds, verify recorded_outputs against committed header,
    // and check presence of detachable payload.
    if entry.recorded_outputs.len() > limits.max_outputs_per_step || cmd.outputs.len() > limits.max_outputs_per_step {
        return Err(RunError::LimitExceeded(format!(
            "entry {seq}: recorded outputs exceed max_outputs_per_step ({})",
            limits.max_outputs_per_step
        )));
    }
    validate_decisions(&format!("entry {seq} recorded"), &entry.recorded_decisions, limits.max_decisions_per_step)?;
    if entry.recorded_limits.len() > limits.max_limits_per_step {
        return Err(RunError::LimitExceeded(format!(
            "entry {seq}: {} recorded limits exceeds max_limits_per_step ({})",
            entry.recorded_limits.len(),
            limits.max_limits_per_step
        )));
    }

    let recorded_outputs = match extract_recorded_outputs(entry) {
        Ok(outs) => outs,
        Err(why) => {
            let msg = truncate_utf8(&why, limits.max_error_msg_bytes);
            return Ok(StepRecord {
                seq,
                entry_hash,
                recorded_command: recorded_command.clone(),
                dispatched_command: recorded_command,
                hidden_major: false,
                migrators: Vec::new(),
                comparison: divergent_comparison(class, same_kernel, same_platform, "recorded_outputs_mismatch"),
                state_digest: scratch.digest(),
                committed: false,
                dispatched: false,
                events_compared: false,
                events_differ: false,
                error: Some(StepError::PayloadCommitmentMismatch(msg)),
                observation_fault: None,
            });
        }
    };

    let Some(payload) = &entry.payload else {
        let missing = format!("payload {entry_hash}");
        return Ok(StepRecord {
            seq,
            entry_hash,
            recorded_command: recorded_command.clone(),
            dispatched_command: recorded_command,
            hidden_major: false,
            migrators: Vec::new(),
            comparison: missing_comparison(class, same_kernel, same_platform, missing),
            state_digest: scratch.digest(),
            committed: false,
            dispatched: false,
            events_compared: false,
            events_differ: false,
            error: Some(StepError::PayloadMissing(entry_hash)),
            observation_fault: None,
        });
    };

    // Step 2: Verify recorded payload commitments 1-to-1 BEFORE dispatch (fail closed).
    let recorded_args = match verify_recorded_payload(&entry.header, payload) {
        Ok(args) => args,
        Err(why) => {
            let msg = truncate_utf8(&why, limits.max_error_msg_bytes);
            return Ok(StepRecord {
                seq,
                entry_hash,
                recorded_command: recorded_command.clone(),
                dispatched_command: recorded_command,
                hidden_major: false,
                migrators: Vec::new(),
                comparison: divergent_comparison(class, same_kernel, same_platform, "payload_commitment_mismatch"),
                state_digest: scratch.digest(),
                committed: false,
                dispatched: false,
                events_compared: false,
                events_differ: false,
                error: Some(StepError::PayloadCommitmentMismatch(msg)),
                observation_fault: None,
            });
        }
    };

    // Step 3: Validate finiteness of recorded numeric outputs and limits.
    if let Err(why) = check_finite_outputs("recorded", &recorded_outputs)
        .and_then(|()| check_finite_limits("recorded", &entry.recorded_limits))
    {
        let msg = truncate_utf8(&why, limits.max_error_msg_bytes);
        return Ok(StepRecord {
            seq,
            entry_hash,
            recorded_command: recorded_command.clone(),
            dispatched_command: recorded_command,
            hidden_major: false,
            migrators: Vec::new(),
            comparison: divergent_comparison(class, same_kernel, same_platform, "non_finite_value"),
            state_digest: scratch.digest(),
            committed: false,
            dispatched: false,
            events_compared: false,
            events_differ: false,
            error: Some(StepError::NonFiniteValue(msg)),
            observation_fault: None,
        });
    }

    // Step 4: Resolve command lifecycle and apply migrator chain if removed/absent (REQ-002/003).
    let (dispatched_command, hidden_major, migrators_used, final_args) =
        match catalog.resolve(&recorded_command, limits.max_migrator_hops) {
            ResolvedCommand::Direct { command, hidden_major } => (command, hidden_major, Vec::new(), recorded_args),
            ResolvedCommand::Migrated { target, hidden_major, chain } => {
                let mut current_args = recorded_args;
                let mut applied_ids = Vec::with_capacity(chain.len());
                for m in chain {
                    match m.apply(&current_args) {
                        Ok(next_args) => {
                            current_args = next_args;
                            applied_ids.push(m.id.clone());
                        }
                        Err(why) => {
                            let msg = truncate_utf8(&why, limits.max_error_msg_bytes);
                            return Ok(StepRecord {
                                seq,
                                entry_hash,
                                recorded_command: recorded_command.clone(),
                                dispatched_command: target,
                                hidden_major,
                                migrators: applied_ids,
                                comparison: divergent_comparison(class, same_kernel, same_platform, "migration_failed"),
                                state_digest: scratch.digest(),
                                committed: false,
                                dispatched: false,
                                events_compared: false,
                                events_differ: false,
                                error: Some(StepError::MigrationFailed { migrator: m.id.clone(), message: msg }),
                                observation_fault: None,
                            });
                        }
                    }
                }
                (target, hidden_major, applied_ids, current_args)
            }
            ResolvedCommand::Missing => {
                let missing = format!("command {recorded_command}");
                return Ok(StepRecord {
                    seq,
                    entry_hash,
                    recorded_command: recorded_command.clone(),
                    dispatched_command: recorded_command.clone(),
                    hidden_major: false,
                    migrators: Vec::new(),
                    comparison: missing_comparison(class, same_kernel, same_platform, missing),
                    state_digest: scratch.digest(),
                    committed: false,
                    dispatched: false,
                    events_compared: false,
                    events_differ: false,
                    error: Some(StepError::CommandMissing(recorded_command)),
                    observation_fault: None,
                });
            }
        };

    let call = ReplayCall {
        command: dispatched_command.clone(),
        recorded_command: recorded_command.clone(),
        args: final_args,
        migrators: migrators_used.clone(),
        hidden_major,
    };

    // Step 5: Open StepObservations and execute through ReplayBus.
    let mut step_obs = match observations.step(seq) {
        Ok(obs) => obs,
        Err(SubstError::MissingItem(m)) => {
            let missing_str = m.to_string();
            return Ok(StepRecord {
                seq,
                entry_hash,
                recorded_command,
                dispatched_command,
                hidden_major,
                migrators: migrators_used,
                comparison: missing_comparison(class, same_kernel, same_platform, missing_str.clone()),
                state_digest: scratch.digest(),
                committed: false,
                dispatched: false,
                events_compared: false,
                events_differ: false,
                error: Some(StepError::MissingItem(missing_str.clone())),
                observation_fault: Some(truncate_utf8(&missing_str, limits.max_error_msg_bytes)),
            });
        }
        Err(err) => {
            let msg = truncate_utf8(&err.to_string(), limits.max_error_msg_bytes);
            return Ok(StepRecord {
                seq,
                entry_hash,
                recorded_command,
                dispatched_command,
                hidden_major,
                migrators: migrators_used,
                comparison: divergent_comparison(class, same_kernel, same_platform, "observation_mismatch"),
                state_digest: scratch.digest(),
                committed: false,
                dispatched: false,
                events_compared: false,
                events_differ: false,
                error: Some(StepError::ObservationMismatch(msg.clone())),
                observation_fault: Some(msg),
            });
        }
    };

    let bus_result = bus.execute(ReplayDispatchContext {
        principal,
        call: &call,
        seed: cmd.seed,
        side_effect: cmd.class,
        hidden_major,
        observations: &mut step_obs,
        cancel,
    });

    // If bus succeeded, validate bounds/finiteness/decisions and draw recorded commitment salts
    // through StepObservations (SUBST REQ-004), verifying exact byte equality against `payload.salts`.
    let mut replayed_commitments: BTreeMap<Field, Digest> = BTreeMap::new();
    let mut drawn_salts: BTreeSet<Field> = BTreeSet::new();
    let mut replayed_fatal_err: Option<RunError> = None;
    let mut replayed_non_finite: Option<String> = None;
    let mut salt_mismatch: Option<String> = None;
    let mut merged_limits: Vec<Limit> = Vec::new();

    if let Ok(ref out) = bus_result {
        if out.events.len() > limits.max_events_per_step {
            replayed_fatal_err = Some(RunError::LimitExceeded(format!(
                "entry {seq}: {} replayed events exceeds max_events_per_step ({})",
                out.events.len(),
                limits.max_events_per_step
            )));
        } else if out.outputs.len() > limits.max_outputs_per_step {
            replayed_fatal_err = Some(RunError::LimitExceeded(format!(
                "entry {seq}: {} replayed outputs exceeds max_outputs_per_step ({})",
                out.outputs.len(),
                limits.max_outputs_per_step
            )));
        } else if let Err(err) =
            validate_decisions(&format!("entry {seq} replayed"), &out.decisions, limits.max_decisions_per_step)
        {
            replayed_fatal_err = Some(err);
        } else if out.limits.len() > limits.max_limits_per_step {
            replayed_fatal_err = Some(RunError::LimitExceeded(format!(
                "entry {seq}: {} replayed limits exceeds max_limits_per_step ({})",
                out.limits.len(),
                limits.max_limits_per_step
            )));
        } else if let Err(why) =
            check_finite_outputs("replayed", &out.outputs).and_then(|()| check_finite_limits("replayed", &out.limits))
        {
            replayed_non_finite = Some(why);
        } else {
            match merge_limits(seq, &entry.recorded_limits, &out.limits, limits.max_limits_per_step) {
                Err(err) => replayed_fatal_err = Some(err),
                Ok(ml) => {
                    merged_limits = ml;
                    for (&field, &expected_salt) in &payload.salts {
                        match step_obs.commitment_salt(field) {
                            Ok(salt) => {
                                drawn_salts.insert(field);
                                if salt != expected_salt {
                                    salt_mismatch = Some(format!(
                                        "step {seq}: observation source commitment salt for {} differs from recorded entry payload",
                                        field.as_str()
                                    ));
                                    break;
                                }
                                let val = match field {
                                    Field::Args => call.args.clone(),
                                    Field::Events => CValue::Arr(out.events.clone()),
                                    Field::Identity => CValue::Str(principal.id().to_string()),
                                    Field::OnBehalfOf => principal.on_behalf_of().to_value(),
                                    Field::Reason => {
                                        payload.values.get(&Field::Reason).cloned().unwrap_or(CValue::Null)
                                    }
                                    // The record is not computed again here: the observations were
                                    // served from it, and its decisions and values are compared.
                                    Field::Replay => {
                                        payload.values.get(&Field::Replay).cloned().unwrap_or(CValue::Null)
                                    }
                                    Field::UpgradeIdentity => {
                                        payload.values.get(&Field::UpgradeIdentity).cloned().unwrap_or(CValue::Null)
                                    }
                                };
                                match commitment(&salt, &val) {
                                    Ok(d) => {
                                        replayed_commitments.insert(field, Digest::from_bytes(d.0));
                                    }
                                    Err(e) => {
                                        replayed_non_finite =
                                            Some(format!("replayed {} is non-canonical: {e}", field.as_str()));
                                        break;
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        }
    }

    // Drain any remaining loop-owned commitment salts on BusError / NonFiniteValue / salt mismatch /
    // fatal validation errors so pure domain/value faults do not trigger spurious `observation_fault`
    // while genuine handler observation faults remain intact (`StepObservations` never overwrites
    // an existing fault and `finish()` still catches unconsumed class-N observations).
    if bus_result.is_err() || replayed_non_finite.is_some() || replayed_fatal_err.is_some() || salt_mismatch.is_some() {
        for &field in payload.salts.keys() {
            if !drawn_salts.contains(&field) {
                let _ = step_obs.commitment_salt(field);
            }
        }
    }

    // ALWAYS call finish() so StepObservations is never dropped unfinished (never poisons source).
    let finish_result = step_obs.finish();

    // Propagate hard per-step bound / invalid-decision errors fail-closed AFTER finish().
    if let Some(fatal_err) = replayed_fatal_err {
        return Err(fatal_err);
    }

    // Step 6: Evaluate observation / bus / non-finite errors without committing or mutating scratch.
    if let Err(SubstError::MissingItem(m)) = finish_result {
        let missing_str = m.to_string();
        return Ok(StepRecord {
            seq,
            entry_hash,
            recorded_command,
            dispatched_command,
            hidden_major,
            migrators: migrators_used,
            comparison: missing_comparison(class, same_kernel, same_platform, missing_str.clone()),
            state_digest: scratch.digest(),
            committed: false,
            dispatched: true,
            events_compared: false,
            events_differ: false,
            error: Some(StepError::MissingItem(missing_str.clone())),
            observation_fault: Some(truncate_utf8(&missing_str, limits.max_error_msg_bytes)),
        });
    }

    if let Err(bus_err) = bus_result {
        // The bus says that it cannot replay the step, which is no divergence.
        if bus_err.code == BusStepError::NOT_REPLAYABLE && finish_result.is_ok() {
            let missing = truncate_utf8(&bus_err.message, limits.max_error_msg_bytes);
            return Ok(StepRecord {
                seq,
                entry_hash,
                recorded_command,
                dispatched_command,
                hidden_major,
                migrators: migrators_used,
                comparison: missing_comparison(class, same_kernel, same_platform, missing.clone()),
                state_digest: scratch.digest(),
                committed: false,
                dispatched: false,
                events_compared: false,
                events_differ: false,
                error: Some(StepError::MissingItem(missing)),
                observation_fault: None,
            });
        }
        // Check exact untruncated code and genuine `finish_result` mismatch BEFORE truncating strings.
        let is_obs_mismatch = bus_err.code == "observation_mismatch"
            || matches!(finish_result, Err(SubstError::ObservationMismatch { .. }));
        let code = truncate_utf8(&bus_err.code, limits.max_error_msg_bytes);
        let msg = truncate_utf8(&bus_err.message, limits.max_error_msg_bytes);
        let obs_fault = finish_result.err().map(|e| truncate_utf8(&e.to_string(), limits.max_error_msg_bytes));
        let (step_err, tag) = if is_obs_mismatch {
            let detail = obs_fault.clone().unwrap_or_else(|| msg.clone());
            (StepError::ObservationMismatch(detail), "observation_mismatch")
        } else {
            (StepError::BusError { code, message: msg }, "bus_error")
        };
        return Ok(StepRecord {
            seq,
            entry_hash,
            recorded_command,
            dispatched_command,
            hidden_major,
            migrators: migrators_used,
            comparison: divergent_comparison(class, same_kernel, same_platform, tag),
            state_digest: scratch.digest(),
            committed: false,
            dispatched: true,
            events_compared: false,
            events_differ: false,
            error: Some(step_err),
            observation_fault: obs_fault,
        });
    }

    if let Some(why) = salt_mismatch {
        let msg = truncate_utf8(&why, limits.max_error_msg_bytes);
        return Ok(StepRecord {
            seq,
            entry_hash,
            recorded_command,
            dispatched_command,
            hidden_major,
            migrators: migrators_used,
            comparison: divergent_comparison(class, same_kernel, same_platform, "observation_mismatch"),
            state_digest: scratch.digest(),
            committed: false,
            dispatched: true,
            events_compared: false,
            events_differ: false,
            error: Some(StepError::ObservationMismatch(msg.clone())),
            observation_fault: Some(msg),
        });
    }

    if let Some(why) = replayed_non_finite {
        let msg = truncate_utf8(&why, limits.max_error_msg_bytes);
        let obs_fault = finish_result.err().map(|e| truncate_utf8(&e.to_string(), limits.max_error_msg_bytes));
        return Ok(StepRecord {
            seq,
            entry_hash,
            recorded_command,
            dispatched_command,
            hidden_major,
            migrators: migrators_used,
            comparison: divergent_comparison(class, same_kernel, same_platform, "non_finite_value"),
            state_digest: scratch.digest(),
            committed: false,
            dispatched: true,
            events_compared: false,
            events_differ: false,
            error: Some(StepError::NonFiniteValue(msg)),
            observation_fault: obs_fault,
        });
    }

    if let Err(subst_err) = finish_result {
        let msg = truncate_utf8(&subst_err.to_string(), limits.max_error_msg_bytes);
        return Ok(StepRecord {
            seq,
            entry_hash,
            recorded_command,
            dispatched_command,
            hidden_major,
            migrators: migrators_used,
            comparison: divergent_comparison(class, same_kernel, same_platform, "observation_mismatch"),
            state_digest: scratch.digest(),
            committed: false,
            dispatched: true,
            events_compared: false,
            events_differ: false,
            error: Some(StepError::ObservationMismatch(msg.clone())),
            observation_fault: Some(msg),
        });
    }

    // Both bus_result and finish_result succeeded and outputs are valid and finite.
    let Ok(out) = bus_result else {
        return Err(RunError::SpanInvalid(format!("entry {seq}: unreachable bus result state")));
    };

    if *commits_written >= limits.max_commits {
        return Err(RunError::LimitExceeded(format!(
            "entry {seq}: commits_written reached max_commits ({})",
            limits.max_commits
        )));
    }

    // Capture replayed events commitment before moving `replayed_commitments` into `ScratchCommit`.
    let recorded_events_commit = entry.header.commitment(Field::Events).map(|d| Digest::from_bytes(d.0));
    let replayed_events_commit = replayed_commitments.get(&Field::Events).copied();

    // Step 7: Transactionally stage scratch DocState mutations and emit ScratchCommit to JournalSink
    // (REQ-004). Neither `scratch` nor `commits_written` changes unless all events apply AND
    // `sink.commit` succeeds.
    let (staged_opt, state_digest) = if out.events.is_empty() {
        (None, scratch.digest())
    } else {
        let mut staged = S::decode(&scratch.encode(), S::format_version())
            .map_err(|e| RunError::StateApplyFailed { seq, detail: format!("stage scratch state: {e}") })?;
        for event in &out.events {
            staged.apply(event).map_err(|e| RunError::StateApplyFailed { seq, detail: e.to_string() })?;
        }
        let d = staged.digest();
        (Some(staged), d)
    };

    let emitted_events = !out.events.is_empty();
    let scratch_commit = ScratchCommit {
        seq,
        source_entry_hash: entry_hash,
        branch: entry.header.branch.clone(),
        principal: principal.clone(),
        recorded_command: recorded_command.clone(),
        dispatched_command: dispatched_command.clone(),
        hidden_major,
        migrators: migrators_used.clone(),
        args: call.args,
        events: out.events,
        commitments: replayed_commitments,
        state_digest,
    };
    sink.commit(scratch_commit)?;
    if let Some(staged) = staged_opt {
        *scratch = staged;
    }
    *commits_written = commits_written.saturating_add(1);

    // Step 8: compare the events commitment of a non-migrated step, then assemble StepComparison
    // (REQ-005). Changed events are divergent whenever nothing else explains them: every output
    // is unchanged, or the step must be bit-identical. Only when an output itself differs and
    // tolerances may apply is the difference left to the classifier, because the events carry
    // the same slightly different value; such a step is at best EQUIVALENT, never IDENTICAL.
    let uncommitted_events = recorded_events_commit.is_none() && emitted_events;
    let events_differ = recorded_events_commit != replayed_events_commit || uncommitted_events;
    let outputs_unchanged = recorded_outputs.iter().map(|o| o.digest).eq(out.outputs.iter().map(|o| o.digest));
    let must_be_bit_identical = class.requires_bit_identity() && same_kernel && same_platform;
    let events_commit_mismatch =
        if migrators_used.is_empty() && events_differ && (outputs_unchanged || must_be_bit_identical) {
            let rec_ev = recorded_events_commit.map(|d| d.to_string()).unwrap_or_else(|| "<missing>".to_string());
            let rep_ev = match replayed_events_commit {
                Some(d) => d.to_string(),
                None if uncommitted_events => "<uncommitted>".to_string(),
                None => "<missing>".to_string(),
            };
            Some((rec_ev, rep_ev))
        } else {
            None
        };
    // A migrated step runs another major, so its events are not comparable with the recording.
    // Without outputs or decisions there is nothing left to compare.
    let nothing_compared = !migrators_used.is_empty()
        && recorded_outputs.is_empty()
        && out.outputs.is_empty()
        && entry.recorded_decisions.is_empty()
        && out.decisions.is_empty();

    let not_migrated = migrators_used.is_empty();
    // The step decides something and nobody knows what was decided before. If anything else differs,
    // that is the finding.
    let decisions_unknown =
        entry.decisions_unavailable && !out.decisions.is_empty() && !events_differ && outputs_unchanged;
    let mut comparison = assemble_comparison(ComparisonInputs {
        class,
        same_kernel,
        same_platform_class: same_platform,
        recorded_outputs: &recorded_outputs,
        replayed_outputs: &out.outputs,
        recorded_decisions: &entry.recorded_decisions,
        replayed_decisions: if decisions_unknown { &[] } else { &out.decisions },
        limits: merged_limits,
        events_commit_mismatch,
    });
    if decisions_unknown {
        comparison.missing = Some("the recorded decisions".to_string());
    }
    if nothing_compared {
        comparison.missing = Some("comparable outputs of a migrated step".to_string());
    }

    Ok(StepRecord {
        seq,
        entry_hash,
        recorded_command,
        dispatched_command,
        hidden_major,
        migrators: migrators_used,
        comparison,
        state_digest,
        committed: true,
        dispatched: true,
        events_compared: not_migrated,
        events_differ: not_migrated && events_differ,
        error: None,
        observation_fault: None,
    })
}

// ------------------------------------------------------------------ replay_span

/// Replays every W-class entry in `span` in sequence order (`CORE.RPL.EXEC.LOOP` REQ-001..007).
///
/// Drives [`ReplayCursor`] to exhaustion or cooperative cancellation, never writing to the
/// source journal. Returns every completed step's [`StepRecord`], whether cancellation stopped
/// the run early, commit/skip counters, and the final scratch state digest.
#[allow(clippy::too_many_arguments)]
pub fn replay_span<S, Src, B, K, C>(
    span: Span,
    source: &Src,
    observations: &ObservationSource<'_>,
    catalog: &ReplayCatalog,
    bus: &B,
    requester: Requester,
    initial_state: S,
    sink: &mut K,
    cancel: &C,
    config: ReplayConfig,
) -> Result<ReplayRun, RunError>
where
    S: DocState,
    Src: SpanSource + ?Sized,
    B: ReplayBus + ?Sized,
    K: JournalSink + ?Sized,
    C: CancelCheck + ?Sized,
{
    let mut cursor = ReplayCursor::new(
        span.clone(),
        source,
        observations,
        catalog,
        bus,
        requester,
        initial_state,
        sink,
        cancel,
        config,
    )?;
    let mut steps = Vec::new();
    while let Some(step) = cursor.step()? {
        steps.push(step);
    }
    Ok(ReplayRun {
        span,
        principal: cursor.principal().clone(),
        steps,
        cancelled: cursor.is_cancelled(),
        commits_written: cursor.commits_written(),
        skipped_entries: cursor.skipped_entries(),
        final_state_digest: cursor.state_digest(),
    })
}
