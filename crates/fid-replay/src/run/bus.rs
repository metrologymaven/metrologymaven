//! Replay bus dispatch boundary, built-in [`ReplayDispatchTable`], and read-only
//! [`SpanSource`] / [`MemSpanSource`] (`CORE.RPL.EXEC.LOOP` REQ-001, REQ-002, REQ-004).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;

use fid_canon::CValue;
use fid_journal::{validate_header_value, FIRST_SEQ, GENESIS_PREV};
use fid_registry::State;
use fid_types::{CommandId, Digest, PrincipalKind, SideEffect};

use crate::classify::Limit;
use crate::snapshot::EventBody;
use crate::subst::{StepObservations, SubstError, MAX_STEPS};

use super::types::{
    canonical_command_key, ensure_canonical_command_id, is_replay_engine_principal, validate_clean_id, CancelCheck,
    PrincipalCheck, RecordedOutput, ReplayCall, ReplayEntry, ReplayPrincipal, RunError, Span, DEFAULT_MAX_COMMANDS,
    MAX_COMMANDS_CAP, MAX_REQUESTER_ID_BYTES,
};

// ------------------------------------------------------------------ ReplayBus

/// Context passed to [`ReplayBus::execute`] for one replayed W-class step.
///
/// Handlers read class-N observations (clock, salt, device, human text, LLM output, external
/// file) through `observations.observe(...)`. Commitment salts (`Field::Args`, `Field::Events`,
/// `Field::Identity`, etc.) are drawn by the replay loop when assembling the [`crate::run::ScratchCommit`].
pub struct ReplayDispatchContext<'a, 'obs> {
    pub principal: &'a ReplayPrincipal,
    pub call: &'a ReplayCall,
    pub seed: u64,
    pub side_effect: SideEffect,
    pub hidden_major: bool,
    pub observations: &'a mut StepObservations<'obs>,
    pub cancel: &'a dyn CancelCheck,
}

/// Output produced by one successful [`ReplayBus::execute`] call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DispatchOutput {
    pub events: Vec<EventBody>,
    pub outputs: Vec<RecordedOutput>,
    /// Replayed conformance decisions or characteristic statuses (e.g. `CONFORMS`,
    /// `NONCONFORMS`, `INDETERMINATE`, `NOT_DECIDABLE`), in order.
    pub decisions: Vec<String>,
    pub limits: Vec<Limit>,
}

/// Per-step error returned by a [`ReplayBus`] (recorded on the step; loop continues per Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusStepError {
    pub code: String,
    pub message: String,
}

impl BusStepError {
    /// The code of a step that this bus cannot replay, for the reason in the message. The step is
    /// then `NOT_REPLAYABLE`; every other error of a bus is `DIVERGENT`, because the recorded call
    /// succeeded.
    pub const NOT_REPLAYABLE: &'static str = "not_replayable";

    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }

    pub fn hidden_command(command: &CommandId) -> Self {
        Self {
            code: "hidden_command".to_string(),
            message: format!("command {command} is hidden and may only be invoked by the replay engine"),
        }
    }

    pub fn command_not_found(command: &CommandId) -> Self {
        Self {
            code: "command_not_found".to_string(),
            message: format!("command {command} is not registered in the replay dispatch table"),
        }
    }

    pub fn unauthenticated(detail: impl Into<String>) -> Self {
        Self { code: "unauthenticated".to_string(), message: detail.into() }
    }

    pub fn from_subst(err: &SubstError) -> Self {
        Self { code: err.code().to_string(), message: err.to_string() }
    }
}

impl fmt::Display for BusStepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for BusStepError {}

/// Execution boundary through which the replay loop dispatches prepared W-class commands
/// (`REQ-001`, `REQ-002`).
pub trait ReplayBus {
    fn execute(&self, ctx: ReplayDispatchContext<'_, '_>) -> Result<DispatchOutput, BusStepError>;
}

impl<B: ReplayBus + ?Sized> ReplayBus for &B {
    fn execute(&self, ctx: ReplayDispatchContext<'_, '_>) -> Result<DispatchOutput, BusStepError> {
        (**self).execute(ctx)
    }
}

// ------------------------------------------------------------------ ReplayDispatchTable

/// Context passed to a registered command handler inside [`ReplayDispatchTable`].
pub struct ReplayHandlerCtx<'a, 'obs> {
    pub principal: &'a dyn PrincipalCheck,
    pub command: &'a CommandId,
    pub args: &'a CValue,
    pub seed: u64,
    pub side_effect: SideEffect,
    pub hidden_major: bool,
    pub observations: &'a mut StepObservations<'obs>,
    pub cancel: &'a dyn CancelCheck,
}

/// Pure replayable command handler registered in [`ReplayDispatchTable`].
pub trait ReplayHandler {
    fn handle(&self, ctx: ReplayHandlerCtx<'_, '_>) -> Result<DispatchOutput, BusStepError>;
}

impl<F> ReplayHandler for F
where
    F: Fn(ReplayHandlerCtx<'_, '_>) -> Result<DispatchOutput, BusStepError>,
{
    fn handle(&self, ctx: ReplayHandlerCtx<'_, '_>) -> Result<DispatchOutput, BusStepError> {
        self(ctx)
    }
}

struct RegisteredHandler {
    state: State,
    handler: Box<dyn ReplayHandler>,
}

/// Built-in [`ReplayBus`] dispatching commands by canonical `(name, major)` while enforcing
/// replay-engine principal checks (`CORE.BUS.PIPE.VALID`, `CORE.BUS.PRIN`, `CORE.RPL.EXEC.LOOP`
/// REQ-001/002).
///
/// Specifically:
/// - `State::Removed` majors and non-canonical leading-zero command IDs cannot be registered.
/// - `State::Hidden` majors succeed **only** when [`is_replay_engine_principal`] returns `true`
///   (`PrincipalKind::System`, subject ID `"replay"`, validated `on_behalf_of`), and fail with
///   [`BusStepError::hidden_command`] for any non-replay caller.
/// - Any `PrincipalKind::System` caller must carry a validated `on_behalf_of` requester
///   (`unauthenticated` otherwise).
pub struct ReplayDispatchTable {
    handlers: BTreeMap<(String, u32), RegisteredHandler>,
    max_commands: usize,
}

impl fmt::Debug for ReplayDispatchTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<(String, State)> =
            self.handlers.iter().map(|((name, major), v)| (format!("{name}@{major}"), v.state)).collect();
        f.debug_struct("ReplayDispatchTable")
            .field("handlers", &keys)
            .field("max_commands", &self.max_commands)
            .finish()
    }
}

impl Default for ReplayDispatchTable {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayDispatchTable {
    pub fn new() -> Self {
        Self { handlers: BTreeMap::new(), max_commands: DEFAULT_MAX_COMMANDS }
    }

    pub fn with_max_commands(max_commands: usize) -> Self {
        Self { handlers: BTreeMap::new(), max_commands: max_commands.min(MAX_COMMANDS_CAP) }
    }

    pub fn len(&self) -> usize {
        self.handlers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    /// Registers a handler for `command` in lifecycle `state` (`Active`, `Deprecated`, or `Hidden`).
    /// Refuses `State::Removed`, non-canonical leading-zero command IDs, duplicates, and exceeding
    /// `max_commands`.
    pub fn register(
        &mut self,
        command: CommandId,
        state: State,
        handler: impl ReplayHandler + 'static,
    ) -> Result<(), RunError> {
        let key = ensure_canonical_command_id(&command)?;
        if state == State::Removed {
            return Err(RunError::CatalogInvalid(format!(
                "cannot register a live handler for removed command {command}"
            )));
        }
        if self.handlers.contains_key(&key) {
            return Err(RunError::CatalogInvalid(format!("handler for command {command} is already registered")));
        }
        if self.handlers.len() >= self.max_commands {
            return Err(RunError::LimitExceeded(format!(
                "replay dispatch table reached max_commands ({})",
                self.max_commands
            )));
        }
        self.handlers.insert(key, RegisteredHandler { state, handler: Box::new(handler) });
        Ok(())
    }

    /// Registers a closure handler for `command` with higher-ranked lifetime inference on
    /// [`ReplayHandlerCtx`].
    pub fn register_fn<F>(&mut self, command: CommandId, state: State, handler: F) -> Result<(), RunError>
    where
        F: Fn(ReplayHandlerCtx<'_, '_>) -> Result<DispatchOutput, BusStepError> + 'static,
    {
        self.register(command, state, handler)
    }

    /// Authorizes `principal` for `command` (failing closed with `hidden_command` when `command`
    /// is `State::Hidden` and `!is_replay_engine_principal(principal)`).
    pub fn authorize(
        &self,
        principal: &dyn PrincipalCheck,
        command: &CommandId,
        call_hidden_major: bool,
    ) -> Result<State, BusStepError> {
        if validate_clean_id(principal.id(), MAX_REQUESTER_ID_BYTES, "principal id").is_err() {
            return Err(BusStepError::unauthenticated("principal id is invalid or empty"));
        }
        if let Some(obo) = principal.on_behalf_of() {
            if validate_clean_id(obo.id(), MAX_REQUESTER_ID_BYTES, "on_behalf_of requester id").is_err() {
                return Err(BusStepError::unauthenticated("on_behalf_of requester id is invalid"));
            }
        }
        if principal.kind() == PrincipalKind::System && principal.on_behalf_of().is_none() {
            return Err(BusStepError::unauthenticated("system principal requires on_behalf_of requester"));
        }
        let key = canonical_command_key(command);
        let Some(entry) = self.handlers.get(&key) else {
            return Err(BusStepError::command_not_found(command));
        };
        if entry.state == State::Removed {
            return Err(BusStepError::command_not_found(command));
        }
        let is_hidden = entry.state == State::Hidden || call_hidden_major;
        if is_hidden && !is_replay_engine_principal(principal) {
            return Err(BusStepError::hidden_command(command));
        }
        Ok(entry.state)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_inner(
        &self,
        principal: &dyn PrincipalCheck,
        call: &ReplayCall,
        effective_hidden_major: bool,
        seed: u64,
        side_effect: SideEffect,
        observations: &mut StepObservations<'_>,
        cancel: &dyn CancelCheck,
    ) -> Result<DispatchOutput, BusStepError> {
        let state = self.authorize(principal, &call.command, effective_hidden_major)?;
        let key = canonical_command_key(&call.command);
        let Some(entry) = self.handlers.get(&key) else {
            return Err(BusStepError::command_not_found(&call.command));
        };
        entry.handler.handle(ReplayHandlerCtx {
            principal,
            command: &call.command,
            args: &call.args,
            seed,
            side_effect,
            hidden_major: state == State::Hidden || effective_hidden_major,
            observations,
            cancel,
        })
    }

    /// Dispatches `call` under an arbitrary [`PrincipalCheck`] (used directly by [`ReplayBus`]
    /// with [`ReplayPrincipal`], and callable in tests to verify non-replay principals are
    /// rejected on `State::Hidden` majors).
    pub fn dispatch_with_principal(
        &self,
        principal: &dyn PrincipalCheck,
        call: &ReplayCall,
        seed: u64,
        side_effect: SideEffect,
        observations: &mut StepObservations<'_>,
        cancel: &dyn CancelCheck,
    ) -> Result<DispatchOutput, BusStepError> {
        self.dispatch_inner(principal, call, call.hidden_major, seed, side_effect, observations, cancel)
    }
}

impl ReplayBus for ReplayDispatchTable {
    fn execute(&self, ctx: ReplayDispatchContext<'_, '_>) -> Result<DispatchOutput, BusStepError> {
        let effective_hidden = ctx.hidden_major || ctx.call.hidden_major;
        self.dispatch_inner(
            ctx.principal,
            ctx.call,
            effective_hidden,
            ctx.seed,
            ctx.side_effect,
            ctx.observations,
            ctx.cancel,
        )
    }
}

// ------------------------------------------------------------------ SpanSource

/// Strictly read-only source of recorded journal entries for a [`Span`] (`REQ-004`).
///
/// By construction this trait offers no append, write, or branch-head mutation methods.
///
/// # Physical Chain Invariant for Custom Implementations
///
/// Custom `SpanSource` implementations returning non-adjacent sequence numbers (for example,
/// a single branch filtered out of an interleaved multi-branch journal) **must** verify
/// physical `prev`-chain continuity, header hashes, schemas, and stream uniformity across all
/// intervening sequence numbers — just like [`MemSpanSource`] and
/// [`crate::run::StoreSpanSource`] do. The replay loop validates logical branch ordering and
/// `logical_parent` linkage on the returned branch slice, relying on `SpanSource` to
/// authenticate any skipped inter-branch physical entries.
///
/// They must also refuse a span they do not hold completely (first and last physical sequence
/// number equal to the span's ends): the loop sees one branch only and cannot tell a missing
/// tail from entries of another branch.
pub trait SpanSource {
    fn entries(&self, span: &Span) -> Result<Vec<ReplayEntry>, RunError>;
}

impl<S: SpanSource + ?Sized> SpanSource for &S {
    fn entries(&self, span: &Span) -> Result<Vec<ReplayEntry>, RunError> {
        (**self).entries(span)
    }
}

/// Pure in-memory read-only [`SpanSource`] (WASM-safe).
#[derive(Debug, Clone)]
pub struct MemSpanSource {
    entries: Vec<ReplayEntry>,
    reads: Cell<usize>,
}

impl MemSpanSource {
    pub fn new(entries: Vec<ReplayEntry>) -> Self {
        Self { entries, reads: Cell::new(0) }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn read_count(&self) -> usize {
        self.reads.get()
    }

    pub fn all_entries(&self) -> &[ReplayEntry] {
        &self.entries
    }

    /// Hash of the highest-sequence entry on `branch`, if any.
    pub fn head_hash(&self, branch: &str) -> Option<Digest> {
        self.entries
            .iter()
            .filter(|e| e.header.branch == branch)
            .max_by_key(|e| e.header.seq)
            .map(|e| Digest::from_bytes(e.header.hash.0))
    }
}

impl SpanSource for MemSpanSource {
    fn entries(&self, span: &Span) -> Result<Vec<ReplayEntry>, RunError> {
        span.validate()?;
        self.reads.set(self.reads.get().saturating_add(1));

        // Build one physical-sequence map across all in-memory entries (O(N log N)),
        // rejecting duplicate physical sequence numbers immediately.
        let mut by_seq: BTreeMap<u64, &ReplayEntry> = BTreeMap::new();
        for e in &self.entries {
            if by_seq.insert(e.header.seq, e).is_some() {
                return Err(RunError::SpanInvalid(format!(
                    "duplicate physical sequence {} in memory source",
                    e.header.seq
                )));
            }
        }

        // Walk every physical entry in `[span.from_seq..=span.to_seq]` in strictly ascending
        // sequence order, unconditionally verifying hash, schema, single stream, contiguous
        // sequence numbers, and `prev` linkage across both target-branch and intervening
        // other-branch entries before filtering to `span.branch`.
        let mut filtered: Vec<ReplayEntry> = Vec::new();
        let mut prev: Option<(u64, fid_canon::Digest)> = None;
        let mut expected_stream: Option<&str> = None;
        let mut other_count: usize = 0;
        let mut first_seq: Option<u64> = None;

        for (&seq, &entry) in by_seq.range(span.from_seq..=span.to_seq) {
            let hdr = &entry.header;
            if seq < FIRST_SEQ {
                return Err(RunError::SpanInvalid(format!("entry seq {seq} is below FIRST_SEQ ({FIRST_SEQ})")));
            }
            hdr.verify_hash()
                .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: header hash check failed: {e}")))?;
            validate_header_value(&hdr.to_value())
                .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: header schema invalid: {e}")))?;
            if (seq == FIRST_SEQ) != (hdr.prev == GENESIS_PREV) {
                return Err(RunError::SpanInvalid(format!(
                    "entry {seq}: genesis prev rule violated (seq={seq}, prev={})",
                    hdr.prev
                )));
            }
            if seq == FIRST_SEQ && hdr.logical_parent.is_some() {
                return Err(RunError::SpanInvalid(format!(
                    "entry {seq}: genesis entry must not have a logical_parent"
                )));
            }

            match expected_stream {
                None => expected_stream = Some(&hdr.stream),
                Some(s) if s != hdr.stream => {
                    return Err(RunError::SpanInvalid(format!(
                        "entry {seq}: stream {:?} disagrees with span stream {:?}",
                        hdr.stream, s
                    )));
                }
                Some(_) => {}
            }

            if prev.is_none() {
                // Whenever entries earlier than the first in-range entry exist in memory,
                // require the immediate physical predecessor `seq - 1` to exist and verify
                // its hash, schema, stream, and `prev` link (blocks sub-span prev forgery
                // while still allowing standalone sub-span buffers containing no entries `< seq`).
                if by_seq.range(..seq).next().is_some() {
                    let pred_seq = seq
                        .checked_sub(1)
                        .ok_or_else(|| RunError::SpanInvalid(format!("entry {seq}: missing physical predecessor")))?;
                    let Some(&pred) = by_seq.get(&pred_seq) else {
                        return Err(RunError::SpanInvalid(format!(
                            "entry {seq}: missing physical predecessor at seq {pred_seq}"
                        )));
                    };
                    pred.header.verify_hash().map_err(|e| {
                        RunError::SpanInvalid(format!("entry {pred_seq}: predecessor header hash check failed: {e}"))
                    })?;
                    validate_header_value(&pred.header.to_value()).map_err(|e| {
                        RunError::SpanInvalid(format!("entry {pred_seq}: predecessor header schema invalid: {e}"))
                    })?;
                    if (pred_seq == FIRST_SEQ) != (pred.header.prev == GENESIS_PREV) {
                        return Err(RunError::SpanInvalid(format!(
                            "entry {pred_seq}: predecessor genesis prev rule violated"
                        )));
                    }
                    if pred_seq == FIRST_SEQ && pred.header.logical_parent.is_some() {
                        return Err(RunError::SpanInvalid(format!(
                            "entry {pred_seq}: genesis predecessor must not have a logical_parent"
                        )));
                    }
                    if pred.header.stream != hdr.stream {
                        return Err(RunError::SpanInvalid(format!(
                            "entry {pred_seq}: predecessor stream {:?} disagrees with span stream {:?}",
                            pred.header.stream, hdr.stream
                        )));
                    }
                    if pred_seq >= span.from_seq && pred.header.branch == span.branch {
                        return Err(RunError::SpanInvalid(format!(
                            "entry {seq}: omitted branch {:?} entry at seq {pred_seq}",
                            span.branch
                        )));
                    }
                    if hdr.prev != pred.header.hash {
                        return Err(RunError::SpanInvalid(format!(
                            "entry {seq}: broken prev link to physical predecessor {pred_seq} (expected {}, found {})",
                            pred.header.hash, hdr.prev
                        )));
                    }
                }
            } else if let Some((prev_seq, prev_hash)) = prev {
                if prev_seq.checked_add(1) != Some(seq) {
                    let missing_seq = prev_seq.saturating_add(1);
                    return Err(RunError::SpanInvalid(format!(
                        "entry {seq}: missing physical chain entry at seq {missing_seq}"
                    )));
                }
                if hdr.prev != prev_hash {
                    return Err(RunError::SpanInvalid(format!(
                        "entry {seq}: broken physical prev link (expected {prev_hash}, found {})",
                        hdr.prev
                    )));
                }
            }

            if hdr.branch == span.branch {
                if filtered.len() >= MAX_STEPS {
                    return Err(RunError::LimitExceeded(format!(
                        "span {}..={} on branch {:?} exceeds MAX_STEPS ({MAX_STEPS})",
                        span.from_seq, span.to_seq, span.branch
                    )));
                }
                filtered.push(entry.clone());
            } else {
                other_count = other_count.saturating_add(1);
                if other_count > MAX_STEPS {
                    return Err(RunError::LimitExceeded(format!(
                        "inter-branch gap scan exceeds MAX_STEPS ({MAX_STEPS})"
                    )));
                }
            }

            first_seq.get_or_insert(seq);
            prev = Some((seq, hdr.hash));
        }
        span.verify_coverage(first_seq, prev.map(|(seq, _)| seq))?;

        Ok(filtered)
    }
}
