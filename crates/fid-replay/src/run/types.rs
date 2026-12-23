//! Core domain types, limits, principals, sinks, cancellation, and entry-to-span
//! conversion for the replay execution loop (`CORE.RPL.EXEC.LOOP`).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use fid_canon::CValue;
use fid_journal::{EntryHeader, EntryPayload, Field, HeaderBody, ReplayRecord, Salt, FIRST_SEQ};
use fid_registry::decl::rt::AlgorithmId;
use fid_registry::MigratorRecord;
use fid_types::text::is_forbidden_char;
use fid_types::{CommandId, CommandName, Digest, PrincipalKind, SideEffect};

use crate::classify::{
    aggregate, classify, ClassifyError, Limit, ReplayOutcome, StepComparison, StepResult, ToleranceTable,
};
use crate::snapshot::EventBody;
use crate::subst::{
    ObservationKind, ObservationSource, RecordedObservation, RecordedSpan, RecordedStep, StepPayload, Storage,
    MAX_OBSERVATIONS_PER_STEP, MAX_STEPS,
};

/// Principal subject identifier reserved for the replay engine (`CORE.BUS.PIPE.VALID`,
/// `CORE.RPL.EXEC.LOOP` REQ-001/002).
pub const REPLAY_PRINCIPAL_ID: &str = "replay";

/// Maximum accepted branch name length in bytes.
pub const MAX_BRANCH_BYTES: usize = 256;
/// Maximum accepted requester identifier length in bytes.
pub const MAX_REQUESTER_ID_BYTES: usize = 256;
/// Maximum accepted migrator identifier length in bytes.
pub const MAX_MIGRATOR_ID_BYTES: usize = 128;
/// Maximum accepted conformance decision / status label length in bytes.
pub const MAX_DECISION_BYTES: usize = 256;

/// Hard crate ceiling for [`ReplayLimits::max_migrator_hops`].
pub const MAX_MIGRATOR_HOPS_CAP: usize = 1024;
/// Hard crate ceiling for [`ReplayLimits::max_migrators`].
pub const MAX_MIGRATORS_CAP: usize = 65_536;
/// Hard crate ceiling for [`ReplayLimits::max_commands`].
pub const MAX_COMMANDS_CAP: usize = 1 << 20;
/// Hard crate ceiling for per-step collection limits (`events`, `outputs`, `decisions`, `limits`).
pub const MAX_PER_STEP_CAP: usize = 65_536;
/// Hard crate ceiling for [`ReplayLimits::max_error_msg_bytes`].
pub const MAX_ERROR_MSG_BYTES_CAP: usize = 64 * 1024;

/// Default maximum migrator chain hops per step.
pub const DEFAULT_MAX_MIGRATOR_HOPS: usize = 64;
/// Default maximum registered migrators in a catalog.
pub const DEFAULT_MAX_MIGRATORS: usize = 4096;
/// Default maximum registered commands in a catalog or dispatch table.
pub const DEFAULT_MAX_COMMANDS: usize = 16_384;
/// Default maximum events emitted by a single replayed step.
pub const DEFAULT_MAX_EVENTS_PER_STEP: usize = 4096;
/// Default maximum outputs produced or compared in a single step.
pub const DEFAULT_MAX_OUTPUTS_PER_STEP: usize = 4096;
/// Default maximum decisions recorded or compared in a single step.
pub const DEFAULT_MAX_DECISIONS_PER_STEP: usize = MAX_PER_STEP_CAP;
/// Default maximum decision limits checked in a single step.
pub const DEFAULT_MAX_LIMITS_PER_STEP: usize = 4096;
/// Default maximum byte length of error strings captured per step.
pub const DEFAULT_MAX_ERROR_MSG_BYTES: usize = 1024;
/// Default maximum scratch commits accepted by [`ScratchSink`].
pub const DEFAULT_MAX_COMMITS: usize = MAX_STEPS;

// ------------------------------------------------------------------ helpers

/// Returns `true` iff `class` is a write class (`W1`, `W2`, `W3`) re-executed by the replay
/// loop (`CORE.RPL.EXEC.LOOP` REQ-001).
pub fn is_w_class(class: SideEffect) -> bool {
    matches!(class, SideEffect::W1 | SideEffect::W2 | SideEffect::W3)
}

/// Truncates `s` on a UTF-8 character boundary to at most `max_bytes` bytes.
pub(crate) fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.get(..end).unwrap_or("").to_string()
}

pub(crate) fn validate_clean_id(value: &str, max_bytes: usize, label: &str) -> Result<(), RunError> {
    if value.trim().is_empty() {
        return Err(RunError::InvalidInput(format!("{label} must not be empty or whitespace-only")));
    }
    if value.len() > max_bytes {
        return Err(RunError::InvalidInput(format!("{label} exceeds {max_bytes} bytes ({})", value.len())));
    }
    if value.chars().any(is_forbidden_char) {
        return Err(RunError::InvalidInput(format!("{label} contains forbidden control or invisible characters")));
    }
    Ok(())
}

/// Canonical `(command_name, major)` key preventing leading-zero aliasing (e.g. `cmd@01` vs `cmd@1`).
pub(crate) fn canonical_command_key(command: &CommandId) -> (String, u32) {
    (command.name().to_string(), command.major())
}

/// Validates that `command` uses canonical `<name>@<major>` spelling (no leading zeros in major)
/// and returns its canonical `(name, major)` map key.
pub(crate) fn ensure_canonical_command_id(command: &CommandId) -> Result<(String, u32), RunError> {
    let expected = format!("{}@{}", command.name(), command.major());
    if command.as_str() != expected {
        return Err(RunError::CatalogInvalid(format!(
            "command id {:?} is non-canonical; expected {:?}",
            command.as_str(),
            expected
        )));
    }
    Ok(canonical_command_key(command))
}

// ------------------------------------------------------------------ errors

/// Fatal or validation errors returned by replay setup, span validation, catalog registration,
/// or infrastructure sinks. Per-step command/commitment/observation faults are captured in
/// [`StepError`] on [`StepRecord`] so the loop continues (`CORE.RPL.EXEC.LOOP` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// Invalid [`Span`] (empty/forbidden branch or `from_seq > to_seq`).
    InvalidSpan(String),
    /// Invalid caller input (requester, migrator ID, principal, config).
    InvalidInput(String),
    /// Catalog or dispatch-table registration error (duplicate, invalid lifecycle/migrator).
    CatalogInvalid(String),
    /// Span integrity check failed (wrong branch, out-of-range/non-monotonic seq, bad header hash,
    /// broken `prev` link, or malformed stored row).
    SpanInvalid(String),
    /// Configured resource or safety bound exceeded.
    LimitExceeded(String),
    /// Applying replayed events to the scratch [`crate::snapshot::DocState`] failed.
    StateApplyFailed { seq: u64, detail: String },
    /// Scratch [`JournalSink`] failed to accept a commit.
    SinkFailed(String),
    /// Storage read failure (`store` feature).
    Storage(String),
    /// Cursor halted after a fatal step error (`StateApplyFailed`, `SinkFailed`, `LimitExceeded`).
    CursorFailed(String),
}

impl RunError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            RunError::InvalidSpan(_) => "invalid_span",
            RunError::InvalidInput(_) => "invalid_input",
            RunError::CatalogInvalid(_) => "catalog_invalid",
            RunError::SpanInvalid(_) => "span_invalid",
            RunError::LimitExceeded(_) => "limit_exceeded",
            RunError::StateApplyFailed { .. } => "state_apply_failed",
            RunError::SinkFailed(_) => "sink_failed",
            RunError::Storage(_) => "storage_error",
            RunError::CursorFailed(_) => "cursor_failed",
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::InvalidSpan(why) => write!(f, "invalid_span: {why}"),
            RunError::InvalidInput(why) => write!(f, "invalid_input: {why}"),
            RunError::CatalogInvalid(why) => write!(f, "catalog_invalid: {why}"),
            RunError::SpanInvalid(why) => write!(f, "span_invalid: {why}"),
            RunError::LimitExceeded(why) => write!(f, "limit_exceeded: {why}"),
            RunError::StateApplyFailed { seq, detail } => write!(f, "state_apply_failed (seq {seq}): {detail}"),
            RunError::SinkFailed(why) => write!(f, "sink_failed: {why}"),
            RunError::Storage(why) => write!(f, "storage_error: {why}"),
            RunError::CursorFailed(why) => write!(f, "cursor_failed: {why}"),
        }
    }
}

impl std::error::Error for RunError {}

/// Per-step fault captured on [`StepRecord`] without aborting the replay loop
/// (`CORE.RPL.EXEC.LOOP` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepError {
    /// Recorded entry payload is detached/absent (`NOT_REPLAYABLE`).
    PayloadMissing(Digest),
    /// Recorded payload `args` or `events` failed header commitment verification (`DIVERGENT`).
    PayloadCommitmentMismatch(String),
    /// Recorded command major is removed/unknown with no migrator chain (`NOT_REPLAYABLE`).
    CommandMissing(CommandId),
    /// A migrator transform in the chain failed or produced non-canonical output (`DIVERGENT`).
    MigrationFailed { migrator: MigratorId, message: String },
    /// Bus execution returned an error (`DIVERGENT`; loop continues).
    BusError { code: String, message: String },
    /// Class-N observation or commitment salt mismatch (`DIVERGENT`, cause `input`).
    ObservationMismatch(String),
    /// Required blob or inline observation item is missing or corrupt (`NOT_REPLAYABLE`).
    MissingItem(String),
    /// A recorded or replayed numeric output or limit was `NaN` or infinite (`DIVERGENT`).
    NonFiniteValue(String),
}

impl StepError {
    /// Stable machine-readable code for this step fault.
    pub fn code(&self) -> &'static str {
        match self {
            StepError::PayloadMissing(_) => "payload_missing",
            StepError::PayloadCommitmentMismatch(_) => "payload_commitment_mismatch",
            StepError::CommandMissing(_) => "command_missing",
            StepError::MigrationFailed { .. } => "migration_failed",
            StepError::BusError { .. } => "bus_error",
            StepError::ObservationMismatch(_) => "observation_mismatch",
            StepError::MissingItem(_) => "missing_item",
            StepError::NonFiniteValue(_) => "non_finite_value",
        }
    }
}

impl fmt::Display for StepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StepError::PayloadMissing(d) => write!(f, "payload_missing: {d}"),
            StepError::PayloadCommitmentMismatch(m) => write!(f, "payload_commitment_mismatch: {m}"),
            StepError::CommandMissing(c) => write!(f, "command_missing: {c}"),
            StepError::MigrationFailed { migrator, message } => {
                write!(f, "migration_failed ({migrator}): {message}")
            }
            StepError::BusError { code, message } => write!(f, "bus_error ({code}): {message}"),
            StepError::ObservationMismatch(m) => write!(f, "observation_mismatch: {m}"),
            StepError::MissingItem(m) => write!(f, "missing_item: {m}"),
            StepError::NonFiniteValue(m) => write!(f, "non_finite_value: {m}"),
        }
    }
}

// ------------------------------------------------------------------ Span, Principal, MigratorId

/// Inclusive sequence range on one journal branch (`CORE.RPL.EXEC.LOOP` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub branch: String,
    pub from_seq: u64,
    pub to_seq: u64,
}

impl Span {
    /// Constructs a validated span (`branch` non-empty, `<= 256` bytes, no control/forbidden
    /// characters; `from_seq <= to_seq`).
    pub fn new(branch: impl Into<String>, from_seq: u64, to_seq: u64) -> Result<Self, RunError> {
        let span = Self { branch: branch.into(), from_seq, to_seq };
        span.validate()?;
        Ok(span)
    }

    /// Refuses a source that does not physically hold every sequence number of this span.
    ///
    /// `first` and `last` are the lowest and highest physical sequence numbers, on any branch,
    /// that the scan of this span itself read. They must come from that scan: a separate
    /// "journal head" lookup would miss entries deleted just before `to_seq`. Without this
    /// check a truncated journal replays as `IDENTICAL` over the entries that are left.
    pub(crate) fn verify_coverage(&self, first: Option<u64>, last: Option<u64>) -> Result<(), RunError> {
        let start = self.from_seq.max(FIRST_SEQ);
        match (first, last) {
            (Some(f), Some(l)) if f == start && l == self.to_seq => Ok(()),
            (Some(f), Some(l)) => Err(RunError::SpanInvalid(format!(
                "span {}..={} is not fully present: the source holds entries {f}..={l}",
                self.from_seq, self.to_seq
            ))),
            _ => Err(RunError::SpanInvalid(format!(
                "span {}..={} is not fully present: the source holds none of its entries",
                self.from_seq, self.to_seq
            ))),
        }
    }

    /// Re-validates this span (called fail-closed before iterating any entries).
    pub fn validate(&self) -> Result<(), RunError> {
        if self.branch.trim().is_empty() {
            return Err(RunError::InvalidSpan("branch must not be empty or whitespace-only".into()));
        }
        if self.branch.len() > MAX_BRANCH_BYTES {
            return Err(RunError::InvalidSpan(format!(
                "branch exceeds {MAX_BRANCH_BYTES} bytes ({})",
                self.branch.len()
            )));
        }
        if self.branch.chars().any(is_forbidden_char) {
            return Err(RunError::InvalidSpan("branch contains forbidden control or invisible characters".into()));
        }
        if self.from_seq > self.to_seq {
            return Err(RunError::InvalidSpan(format!("from_seq ({}) > to_seq ({})", self.from_seq, self.to_seq)));
        }
        Ok(())
    }
}

/// Validated requester recorded as `on_behalf_of` on the replay principal (`REQ-001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requester {
    kind: PrincipalKind,
    id: String,
}

impl Requester {
    /// Constructs a validated requester (`id` non-empty, not whitespace-only, `<= 256` bytes, no
    /// forbidden/control chars).
    pub fn new(kind: PrincipalKind, id: impl Into<String>) -> Result<Self, RunError> {
        let id = id.into();
        validate_clean_id(&id, MAX_REQUESTER_ID_BYTES, "requester id")?;
        Ok(Self { kind, id })
    }

    pub fn kind(&self) -> PrincipalKind {
        self.kind
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Canonical journal representation `{"id": <id>, "kind": <kind>}` matching
    /// `CORE.BUS.PRIN` (`PrincipalRef::to_value`).
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("id".to_string(), CValue::Str(self.id.clone()));
        o.insert("kind".to_string(), CValue::Str(self.kind.as_str().to_string()));
        CValue::Obj(o)
    }
}

/// Principal inspection contract enforced by [`crate::run::ReplayBus`] implementations on
/// `State::Hidden` commands (`CORE.BUS.PIPE.VALID`, `CORE.RPL.EXEC.LOOP` REQ-002).
///
/// The replay-engine predicate is intentionally NOT a trait method so external implementations
/// cannot spoof it; callers and bus tables MUST evaluate [`is_replay_engine_principal`].
pub trait PrincipalCheck {
    fn kind(&self) -> PrincipalKind;
    fn id(&self) -> &str;
    fn on_behalf_of(&self) -> Option<&Requester>;
}

/// Non-overridable predicate returning `true` iff `principal` is the replay engine
/// (`PrincipalKind::System`, subject ID [`REPLAY_PRINCIPAL_ID`] `"replay"`, and a present
/// `on_behalf_of` requester).
pub fn is_replay_engine_principal(principal: &dyn PrincipalCheck) -> bool {
    principal.kind() == PrincipalKind::System
        && principal.id() == REPLAY_PRINCIPAL_ID
        && principal.on_behalf_of().is_some()
}

/// Immutable replay principal: ALWAYS `PrincipalKind::System`, subject ID `"replay"`
/// ([`REPLAY_PRINCIPAL_ID`]), with the validated [`Requester`] as `on_behalf_of` (`REQ-001`,
/// `REQ-002`, `CORE.BUS.PRIN`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayPrincipal {
    kind: PrincipalKind,
    id: String,
    on_behalf_of: Requester,
}

impl ReplayPrincipal {
    /// Builds the replay-engine principal acting on behalf of `requester`.
    pub fn new(requester: Requester) -> Self {
        Self { kind: PrincipalKind::System, id: REPLAY_PRINCIPAL_ID.to_string(), on_behalf_of: requester }
    }

    pub fn kind(&self) -> PrincipalKind {
        self.kind
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn on_behalf_of(&self) -> &Requester {
        &self.on_behalf_of
    }

    /// Always `true` for [`ReplayPrincipal`].
    pub fn is_replay_engine(&self) -> bool {
        self.kind == PrincipalKind::System && self.id == REPLAY_PRINCIPAL_ID
    }
}

impl PrincipalCheck for ReplayPrincipal {
    fn kind(&self) -> PrincipalKind {
        self.kind
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn on_behalf_of(&self) -> Option<&Requester> {
        Some(&self.on_behalf_of)
    }
}

/// Arbitrary caller principal used when testing or verifying [`PrincipalCheck`] authorization
/// against [`crate::run::ReplayDispatchTable`] (e.g. proving non-replay principals are rejected
/// on `State::Hidden` commands).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerPrincipal {
    kind: PrincipalKind,
    id: String,
    on_behalf_of: Option<Requester>,
}

impl CallerPrincipal {
    pub fn new(kind: PrincipalKind, id: impl Into<String>, on_behalf_of: Option<Requester>) -> Result<Self, RunError> {
        let id = id.into();
        validate_clean_id(&id, MAX_REQUESTER_ID_BYTES, "principal id")?;
        Ok(Self { kind, id, on_behalf_of })
    }

    /// Returns `true` iff this principal satisfies [`is_replay_engine_principal`].
    pub fn is_replay_engine(&self) -> bool {
        is_replay_engine_principal(self)
    }
}

impl PrincipalCheck for CallerPrincipal {
    fn kind(&self) -> PrincipalKind {
        self.kind
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn on_behalf_of(&self) -> Option<&Requester> {
        self.on_behalf_of.as_ref()
    }
}

/// Validated migrator identifier (`<seg>.<seg>[.<seg>]@<major>.<minor>.<patch>`).
///
/// Accepts both canonical 3-segment `CONSTITUTION §3` [`AlgorithmId`] values (e.g.
/// `demo.cmd.migrate_1_2@1.0.0`) and 2-segment fixture migrator IDs named in
/// `CORE.RPL.EXEC.LOOP` AC-3 (`demo.migrate_cmd_1_2@1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MigratorId(String);

fn migrator_segment_ok(s: &str) -> bool {
    let mut b = s.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

fn semver_part_ok(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

impl MigratorId {
    /// Parses and validates a migrator identifier (`<= 128` bytes, 2 or 3 ASCII lowercase
    /// dot-separated segments followed by `@<u32>.<u32>.<u32>`).
    pub fn parse(s: &str) -> Result<Self, RunError> {
        let bad = || RunError::InvalidInput(format!("invalid migrator ID {s:?}"));
        if s.is_empty() || s.len() > MAX_MIGRATOR_ID_BYTES {
            return Err(bad());
        }
        let (name, version) = s.split_once('@').ok_or_else(bad)?;
        // Reject a second '@' in version (also caught by digit check below, checked explicitly).
        if version.contains('@') {
            return Err(bad());
        }
        let segs: Vec<&str> = name.split('.').collect();
        let vers: Vec<&str> = version.split('.').collect();
        if !(segs.len() == 2 || segs.len() == 3)
            || vers.len() != 3
            || !segs.iter().all(|seg| migrator_segment_ok(seg))
            || vers.iter().any(|v| semver_part_ok(v).is_none())
        {
            return Err(bad());
        }
        Ok(Self(s.to_string()))
    }

    /// Converts a canonical 3-segment [`AlgorithmId`] losslessly.
    pub fn from_algorithm_id(id: &AlgorithmId) -> Self {
        Self(id.to_string())
    }

    /// Extracts the [`MigratorId`] from a registry [`MigratorRecord`].
    pub fn from_migrator_record(record: &MigratorRecord) -> Self {
        Self::from_algorithm_id(&record.algorithm)
    }

    /// Returns `true` iff the name portion has 3 dot-separated segments (canonical
    /// `CONSTITUTION §3` `AlgorithmId` form).
    pub fn is_canonical_algorithm_id(&self) -> bool {
        self.0.split_once('@').is_some_and(|(name, _)| name.split('.').count() == 3)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MigratorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// ------------------------------------------------------------------ Limits & Config

/// Configurable resource and safety bounds enforced during replay (`CONSTITUTION §8`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayLimits {
    pub max_steps: usize,
    pub max_migrator_hops: usize,
    pub max_migrators: usize,
    pub max_commands: usize,
    pub max_events_per_step: usize,
    pub max_outputs_per_step: usize,
    pub max_decisions_per_step: usize,
    pub max_limits_per_step: usize,
    pub max_error_msg_bytes: usize,
    pub max_commits: usize,
}

impl Default for ReplayLimits {
    fn default() -> Self {
        Self {
            max_steps: MAX_STEPS,
            max_migrator_hops: DEFAULT_MAX_MIGRATOR_HOPS,
            max_migrators: DEFAULT_MAX_MIGRATORS,
            max_commands: DEFAULT_MAX_COMMANDS,
            max_events_per_step: DEFAULT_MAX_EVENTS_PER_STEP,
            max_outputs_per_step: DEFAULT_MAX_OUTPUTS_PER_STEP,
            max_decisions_per_step: DEFAULT_MAX_DECISIONS_PER_STEP,
            max_limits_per_step: DEFAULT_MAX_LIMITS_PER_STEP,
            max_error_msg_bytes: DEFAULT_MAX_ERROR_MSG_BYTES,
            max_commits: DEFAULT_MAX_COMMITS,
        }
    }
}

impl ReplayLimits {
    /// Checks that all configured bounds stay within hard crate ceilings.
    pub fn validate(&self) -> Result<(), RunError> {
        let checks = [
            ("max_steps", self.max_steps, MAX_STEPS),
            ("max_commits", self.max_commits, MAX_STEPS),
            ("max_migrator_hops", self.max_migrator_hops, MAX_MIGRATOR_HOPS_CAP),
            ("max_migrators", self.max_migrators, MAX_MIGRATORS_CAP),
            ("max_commands", self.max_commands, MAX_COMMANDS_CAP),
            ("max_events_per_step", self.max_events_per_step, MAX_PER_STEP_CAP),
            ("max_outputs_per_step", self.max_outputs_per_step, MAX_PER_STEP_CAP),
            ("max_decisions_per_step", self.max_decisions_per_step, MAX_PER_STEP_CAP),
            ("max_limits_per_step", self.max_limits_per_step, MAX_PER_STEP_CAP),
            ("max_error_msg_bytes", self.max_error_msg_bytes, MAX_ERROR_MSG_BYTES_CAP),
        ];
        for (name, val, cap) in checks {
            if val > cap {
                return Err(RunError::LimitExceeded(format!("{name} ({val}) exceeds hard ceiling ({cap})")));
            }
        }
        Ok(())
    }
}

/// Configuration for a replay execution run or step cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayConfig {
    /// Kernel manifest digest attested by the replaying engine. Use
    /// `Digest::from_bytes(fid_journal::NO_KERNEL_MANIFEST.0)` when unattested; `same_kernel`
    /// is always computed with `fid_journal::same_attested_kernel`.
    pub replay_kernel: Digest,
    /// Whether the replay host shares the recording's platform class (`CORE.RPL.CLASS`).
    pub same_platform_class: bool,
    /// Resource and safety bounds.
    pub limits: ReplayLimits,
}

impl ReplayConfig {
    pub fn new(replay_kernel: Digest, same_platform_class: bool) -> Self {
        Self { replay_kernel, same_platform_class, limits: ReplayLimits::default() }
    }

    pub fn with_limits(mut self, limits: ReplayLimits) -> Self {
        self.limits = limits;
        self
    }
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            replay_kernel: Digest::from_bytes(fid_journal::NO_KERNEL_MANIFEST.0),
            same_platform_class: true,
            limits: ReplayLimits::default(),
        }
    }
}

// ------------------------------------------------------------------ Entries, Calls, Commits

/// One recorded or replayed output with quantity kind, optional numeric value, and digest.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedOutput {
    pub kind: String,
    pub value: Option<f64>,
    pub digest: Digest,
}

impl RecordedOutput {
    pub fn new(kind: impl Into<String>, value: Option<f64>, digest: Digest) -> Self {
        Self { kind: kind.into(), value, digest }
    }
}

/// One recorded journal entry presented to the replay execution loop.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayEntry {
    /// Verified `fid-journal` entry header.
    pub header: EntryHeader,
    /// Detachable entry payload (`None` when detached/absent).
    pub payload: Option<EntryPayload>,
    /// Recorded outputs with quantity kind and optional numeric value. When empty on a command
    /// entry, outputs are derived from `header.command.outputs` (with `value: None`).
    pub recorded_outputs: Vec<RecordedOutput>,
    /// Recorded conformance decisions or characteristic statuses (e.g. `CONFORMS`,
    /// `NONCONFORMS`, `INDETERMINATE`, `NOT_DECIDABLE`), in order.
    pub recorded_decisions: Vec<String>,
    /// The source does not know what was decided, so `recorded_decisions` is empty for that reason.
    /// A step that decides something is then never a match.
    pub decisions_unavailable: bool,
    /// Recorded decision limits for marginal annotation checks (`CORE.RPL.CLASS`).
    pub recorded_limits: Vec<Limit>,
    /// Recorded class-N observations in consumption order (`CORE.RPL.EXEC.SUBST`).
    pub observations: Vec<RecordedObservation>,
    /// Inline class-N observation bytes keyed by their SHA-256 digest.
    pub inline_observations: BTreeMap<Digest, Vec<u8>>,
}

impl ReplayEntry {
    /// Wraps a bare `fid-journal` header and optional payload with empty extra metadata.
    pub fn from_journal(header: EntryHeader, payload: Option<EntryPayload>) -> Self {
        Self {
            header,
            payload,
            recorded_outputs: Vec::new(),
            recorded_decisions: Vec::new(),
            decisions_unavailable: false,
            recorded_limits: Vec::new(),
            observations: Vec::new(),
            inline_observations: BTreeMap::new(),
        }
    }
}

/// Converts one [`ReplayEntry`] into a [`RecordedStep`] for `CORE.RPL.EXEC.SUBST`
/// (`ObservationSource` / `preflight`), fulfilling the mapping deferred by `CORE.RPL.EXEC.SUBST`.
///
/// Whichever source the entry comes from, a command whose payload is present and holds no replay
/// record, or one with a gap, becomes a step that cannot be replayed (REQ-CORE.RPL.EXEC.SUBST-009,
/// D-076, 12).
pub fn entry_to_recorded_step(entry: &ReplayEntry) -> Result<RecordedStep, RunError> {
    convert(entry, true)
}

fn convert(entry: &ReplayEntry, ask_for_record: bool) -> Result<RecordedStep, RunError> {
    if entry.header.seq < FIRST_SEQ {
        return Err(RunError::SpanInvalid(format!("entry seq {} is below FIRST_SEQ ({FIRST_SEQ})", entry.header.seq)));
    }
    if entry.observations.len() > MAX_OBSERVATIONS_PER_STEP {
        return Err(RunError::LimitExceeded(format!(
            "step {}: {} observations exceeds MAX_OBSERVATIONS_PER_STEP ({MAX_OBSERVATIONS_PER_STEP})",
            entry.header.seq,
            entry.observations.len()
        )));
    }
    let entry_hash = Digest::from_bytes(entry.header.hash.0);
    let (command, kernel) = match &entry.header.body {
        HeaderBody::Command(cmd) => {
            let name = CommandName::parse(&cmd.id).map_err(|e| {
                RunError::SpanInvalid(format!("step {}: invalid command name {:?}: {}", entry.header.seq, cmd.id, e))
            })?;
            let id = CommandId::new(&name, cmd.major).map_err(|e| {
                RunError::SpanInvalid(format!(
                    "step {}: invalid command id {}@{}: {}",
                    entry.header.seq, cmd.id, cmd.major, e
                ))
            })?;
            (Some(id), Some(Digest::from_bytes(entry.header.manifests.attested_or_none().0)))
        }
        HeaderBody::SessionHeader(_) | HeaderBody::PrincipalUpgrade(_) | HeaderBody::HeadMove(_) => (None, None),
    };
    let mut payload = entry
        .payload
        .as_ref()
        .map(|p| StepPayload { salts: p.salts.clone(), inline: entry.inline_observations.clone() });
    let mut observations = entry.observations.clone();
    if let (Some(p), Some(step), true) = (&entry.payload, &mut payload, ask_for_record && command.is_some()) {
        match recorded(p, entry.header.seq)? {
            Err(gaps) => {
                let (marker, bytes) = RecordedObservation::unrecorded(&gaps);
                step.inline.insert(marker.digest, bytes);
                observations = vec![marker];
            }
            // The header commits to the record and not to what a span source says beside it.
            Ok(record) => {
                let (found, inline) = observations_of(&record, entry.header.seq)?;
                if entry.recorded_decisions != record.decisions || (!observations.is_empty() && observations != found) {
                    let why = format!("entry {}: the span source and the replay record differ", entry.header.seq);
                    return Err(RunError::SpanInvalid(why));
                }
                step.inline.extend(inline);
                observations = found;
            }
        }
    }
    Ok(RecordedStep { seq: entry.header.seq, entry: entry_hash, command, kernel, observations, payload })
}

/// The complete replay record in `payload`, or the gaps of one that is not, `""` if there is none.
pub(super) fn recorded(payload: &EntryPayload, seq: u64) -> Result<Result<ReplayRecord, String>, RunError> {
    let Some(value) = payload.values.get(&Field::Replay) else { return Ok(Err(String::new())) };
    let record = ReplayRecord::from_value(value)
        .map_err(|e| RunError::SpanInvalid(format!("entry {seq}: replay record: {e}")))?;
    if record.is_complete() {
        return Ok(Ok(record));
    }
    let gaps: Vec<&str> = record.gaps.iter().map(String::as_str).collect();
    Ok(Err(gaps.join(",")))
}

type Observed = (Vec<RecordedObservation>, BTreeMap<Digest, Vec<u8>>);

/// The observations of `record` and the bytes of those that are in it.
pub(super) fn observations_of(record: &ReplayRecord, seq: u64) -> Result<Observed, RunError> {
    let bad = |e: &dyn fmt::Display| RunError::SpanInvalid(format!("entry {seq}: replay record: {e}"));
    let mut inline = BTreeMap::new();
    let mut out = Vec::with_capacity(record.observations.len());
    for o in &record.observations {
        let kind = ObservationKind::parse(o.kind()).map_err(|e| bad(&e))?;
        let digest = Digest::from_bytes(o.digest().map_err(|e| bad(&e))?.0);
        let storage = match o.inline_bytes().map_err(|e| bad(&e))? {
            Some(bytes) => {
                inline.insert(digest, bytes);
                Storage::Inline
            }
            None => Storage::Blob,
        };
        out.push(RecordedObservation { kind, digest, storage });
    }
    Ok((out, inline))
}

/// Converts a slice of [`ReplayEntry`] values into a validated [`RecordedSpan`] for
/// [`ObservationSource`] and [`crate::subst::preflight`].
pub fn span_to_recorded_span(entries: &[ReplayEntry]) -> Result<RecordedSpan, RunError> {
    convert_span(entries, &|_| true)
}

/// [`span_to_recorded_span`] for a caller that finds out by itself what the entries `known` read: they are taken as ones
/// that observed nothing here. Whatever the caller finds, it has to give to the command, and it has to refuse an entry
/// whose command asks for anything else. Only an entry without a replay record can be one of them.
pub fn span_to_recorded_span_but(
    entries: &[ReplayEntry],
    known: &dyn Fn(&ReplayEntry) -> bool,
) -> Result<RecordedSpan, RunError> {
    let without = |e: &ReplayEntry| e.payload.as_ref().is_some_and(|p| !p.values.contains_key(&Field::Replay));
    convert_span(entries, &|e| !(without(e) && known(e)))
}

/// [`span_to_recorded_span`] that takes an entry without a replay record as one that observed
/// nothing. Only a test that wrote its entries itself can know that; any other replay would report
/// entries of older programs as identical although nobody recorded what they read.
#[cfg(feature = "test-support")]
pub fn span_to_recorded_span_trusting(entries: &[ReplayEntry]) -> Result<RecordedSpan, RunError> {
    convert_span(entries, &|_| false)
}

fn convert_span(
    entries: &[ReplayEntry],
    ask_for_record: &dyn Fn(&ReplayEntry) -> bool,
) -> Result<RecordedSpan, RunError> {
    if entries.len() > MAX_STEPS {
        return Err(RunError::LimitExceeded(format!(
            "span has {} entries, exceeds MAX_STEPS ({MAX_STEPS})",
            entries.len()
        )));
    }
    let mut steps = Vec::with_capacity(entries.len());
    for entry in entries {
        steps.push(convert(entry, ask_for_record(entry))?);
    }
    RecordedSpan::new(steps).map_err(|e| RunError::SpanInvalid(e.to_string()))
}

/// Parses a `fid-journal` [`EntryPayload`] from its canonical JSON object shape
/// `{"salts": {field: 32_hex}, field: value, ...}`.
pub fn payload_from_value(v: &CValue) -> Result<EntryPayload, RunError> {
    let CValue::Obj(obj) = v else {
        return Err(RunError::SpanInvalid("entry payload must be a JSON object".into()));
    };
    let Some(CValue::Obj(salts_obj)) = obj.get("salts") else {
        return Err(RunError::SpanInvalid("entry payload missing salts object".into()));
    };
    let mut salts = BTreeMap::new();
    for (k, sv) in salts_obj {
        let field = Field::parse(k).map_err(|_| RunError::SpanInvalid(format!("unknown payload salt field {k:?}")))?;
        let CValue::Str(hex) = sv else {
            return Err(RunError::SpanInvalid(format!("payload salt for {k:?} must be a hex string")));
        };
        let salt = Salt::from_hex(hex)
            .map_err(|_| RunError::SpanInvalid(format!("payload salt for {k:?} must be 32 lowercase hex digits")))?;
        salts.insert(field, salt);
    }
    let mut values = BTreeMap::new();
    for (k, val) in obj {
        if k == "salts" {
            continue;
        }
        let field = Field::parse(k).map_err(|_| RunError::SpanInvalid(format!("unknown payload value field {k:?}")))?;
        values.insert(field, val.clone());
    }
    if salts.len() != values.len() || !salts.keys().eq(values.keys()) {
        return Err(RunError::SpanInvalid("entry payload salts and value fields do not match".into()));
    }
    Ok(EntryPayload { salts, values })
}

/// Prepared command invocation dispatched by the replay loop (`CORE.RPL.EXEC.LOOP` Design).
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayCall {
    /// Command major actually dispatched (after any migrator chain).
    pub command: CommandId,
    /// Originally recorded command major before migration.
    pub recorded_command: CommandId,
    /// Arguments passed to `command` (migrated if `migrators` is non-empty).
    pub args: CValue,
    /// Ordered migrator IDs applied to transform recorded arguments into `args`.
    pub migrators: Vec<MigratorId>,
    /// True iff `command` is a `State::Hidden` major.
    pub hidden_major: bool,
}

// ------------------------------------------------------------------ JournalSink

/// One replayed commit emitted to a replay-owned [`JournalSink`] (never to the source journal).
#[derive(Debug, Clone, PartialEq)]
pub struct ScratchCommit {
    pub seq: u64,
    pub source_entry_hash: Digest,
    pub branch: String,
    pub principal: ReplayPrincipal,
    pub recorded_command: CommandId,
    pub dispatched_command: CommandId,
    pub hidden_major: bool,
    pub migrators: Vec<MigratorId>,
    pub args: CValue,
    pub events: Vec<EventBody>,
    pub commitments: BTreeMap<Field, Digest>,
    pub state_digest: Digest,
}

/// Commit target owned by the replay (`CORE.RPL.EXEC.LOOP` REQ-004, Design).
///
/// Separate by type from any source journal reader so the loop structurally cannot append to
/// the source project's branches.
pub trait JournalSink {
    fn commit(&mut self, commit: ScratchCommit) -> Result<(), RunError>;
}

impl<S: JournalSink + ?Sized> JournalSink for &mut S {
    fn commit(&mut self, commit: ScratchCommit) -> Result<(), RunError> {
        (**self).commit(commit)
    }
}

/// Bounded in-memory scratch [`JournalSink`] owned by the replay (`REQ-004`, `AC-1`).
#[derive(Debug, Clone, PartialEq)]
pub struct ScratchSink {
    commits: Vec<ScratchCommit>,
    max_commits: usize,
}

impl Default for ScratchSink {
    fn default() -> Self {
        Self::new()
    }
}

impl ScratchSink {
    pub fn new() -> Self {
        Self { commits: Vec::new(), max_commits: DEFAULT_MAX_COMMITS }
    }

    pub fn with_max_commits(max_commits: usize) -> Self {
        Self { commits: Vec::new(), max_commits: max_commits.min(MAX_STEPS) }
    }

    pub fn commits(&self) -> &[ScratchCommit] {
        &self.commits
    }

    pub fn len(&self) -> usize {
        self.commits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commits.is_empty()
    }
}

impl JournalSink for ScratchSink {
    fn commit(&mut self, commit: ScratchCommit) -> Result<(), RunError> {
        if self.commits.len() >= self.max_commits {
            return Err(RunError::LimitExceeded(format!("scratch sink reached max_commits ({})", self.max_commits)));
        }
        self.commits.push(commit);
        Ok(())
    }
}

/// Recording probe wrapper around any [`JournalSink`] (`AC-1`).
#[derive(Debug, Clone, PartialEq)]
pub struct RecordingSink<S> {
    inner: S,
    recorded_seqs: Vec<u64>,
    recorded_commands: Vec<CommandId>,
    recorded_commits: Vec<ScratchCommit>,
    max_records: usize,
}

impl<S> RecordingSink<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            recorded_seqs: Vec::new(),
            recorded_commands: Vec::new(),
            recorded_commits: Vec::new(),
            max_records: DEFAULT_MAX_COMMITS,
        }
    }

    pub fn with_max_records(inner: S, max_records: usize) -> Self {
        Self {
            inner,
            recorded_seqs: Vec::new(),
            recorded_commands: Vec::new(),
            recorded_commits: Vec::new(),
            max_records: max_records.min(MAX_STEPS),
        }
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut S {
        &mut self.inner
    }

    pub fn into_inner(self) -> S {
        self.inner
    }

    pub fn commit_count(&self) -> usize {
        self.recorded_seqs.len()
    }

    pub fn seqs(&self) -> &[u64] {
        &self.recorded_seqs
    }

    pub fn commands(&self) -> &[CommandId] {
        &self.recorded_commands
    }

    pub fn commits(&self) -> &[ScratchCommit] {
        &self.recorded_commits
    }
}

impl<S: JournalSink> JournalSink for RecordingSink<S> {
    fn commit(&mut self, commit: ScratchCommit) -> Result<(), RunError> {
        if self.recorded_commits.len() >= self.max_records {
            return Err(RunError::LimitExceeded(format!("recording sink reached max_records ({})", self.max_records)));
        }
        let seq = commit.seq;
        let cmd = commit.dispatched_command.clone();
        self.inner.commit(commit.clone())?;
        self.recorded_seqs.push(seq);
        self.recorded_commands.push(cmd);
        self.recorded_commits.push(commit);
        Ok(())
    }
}

// ------------------------------------------------------------------ Cancellation

/// Cooperative cancellation probe checked before every step (`REQ-007`, `AC-5`).
pub trait CancelCheck {
    fn is_cancelled(&self) -> bool;
}

/// Never-cancelled [`CancelCheck`] implementation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct NeverCancel;

impl CancelCheck for NeverCancel {
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// WASM-safe cancellation source backed by `Arc<AtomicBool>` (`Acquire`/`Release`).
#[derive(Debug, Clone)]
pub struct ReplayCancelSource {
    flag: Arc<AtomicBool>,
}

/// Read-only handle cloned from [`ReplayCancelSource`].
#[derive(Debug, Clone)]
pub struct ReplayCancelToken {
    flag: Arc<AtomicBool>,
}

impl ReplayCancelSource {
    pub fn new() -> Self {
        Self { flag: Arc::new(AtomicBool::new(false)) }
    }

    pub fn token(&self) -> ReplayCancelToken {
        ReplayCancelToken { flag: Arc::clone(&self.flag) }
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

impl Default for ReplayCancelSource {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayCancelToken {
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

impl CancelCheck for ReplayCancelToken {
    fn is_cancelled(&self) -> bool {
        self.is_cancelled()
    }
}

impl CancelCheck for ReplayCancelSource {
    fn is_cancelled(&self) -> bool {
        self.is_cancelled()
    }
}

impl CancelCheck for AtomicBool {
    fn is_cancelled(&self) -> bool {
        self.load(Ordering::Acquire)
    }
}

impl<C: CancelCheck + ?Sized> CancelCheck for &C {
    fn is_cancelled(&self) -> bool {
        (**self).is_cancelled()
    }
}

// ------------------------------------------------------------------ Results

/// Complete output produced for one replayed W-class entry (`REQ-003`, `REQ-005`, `REQ-006`).
#[derive(Debug, Clone, PartialEq)]
pub struct StepRecord {
    pub seq: u64,
    pub entry_hash: Digest,
    pub recorded_command: CommandId,
    pub dispatched_command: CommandId,
    pub hidden_major: bool,
    pub migrators: Vec<MigratorId>,
    pub comparison: StepComparison,
    pub state_digest: Digest,
    pub committed: bool,
    pub dispatched: bool,
    /// The events were compared with the recorded ones. Not for a step that did not run to its end,
    /// nor for a migrated one, whose major may emit other events.
    pub events_compared: bool,
    /// The compared events differ. An `EQUIVALENT` step can have this: its outputs explain the
    /// outcome, and a report has to show that the events changed as well.
    pub events_differ: bool,
    pub error: Option<StepError>,
    pub observation_fault: Option<String>,
}

impl StepRecord {
    /// Classifies this step with `CORE.RPL.CLASS` and optionally gates the outcome through
    /// `CORE.RPL.EXEC.SUBST`'s [`ObservationSource::gate`] (refusing `IDENTICAL`/`EQUIVALENT`
    /// if the source was poisoned or if a dispatched step failed observation checks).
    pub fn classify(
        &self,
        table: &dyn ToleranceTable,
        observations: Option<&ObservationSource<'_>>,
    ) -> Result<StepResult, ClassifyError> {
        let mut res = classify(&self.comparison, table)?;
        if let Some(obs) = observations {
            if self.dispatched {
                res.outcome = obs.gate(self.seq, res.outcome);
            }
            if obs.poisoned() && matches!(res.outcome, ReplayOutcome::Identical | ReplayOutcome::Equivalent) {
                res.outcome = ReplayOutcome::Divergent;
            }
        }
        if (!self.dispatched || self.error.is_some() || self.observation_fault.is_some())
            && matches!(res.outcome, ReplayOutcome::Identical | ReplayOutcome::Equivalent)
        {
            res.outcome = ReplayOutcome::Divergent;
        }
        Ok(res)
    }
}

/// Complete output of [`crate::run::replay_span`] (`REQ-001`..`REQ-007`).
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayRun {
    pub span: Span,
    pub principal: ReplayPrincipal,
    pub steps: Vec<StepRecord>,
    pub cancelled: bool,
    pub commits_written: usize,
    pub skipped_entries: usize,
    pub final_state_digest: Digest,
}

impl ReplayRun {
    /// Views the per-step [`StepComparison`] payloads in sequence order.
    pub fn comparisons(&self) -> Vec<&StepComparison> {
        self.steps.iter().map(|s| &s.comparison).collect()
    }

    /// Classifies every step in order, applying `ObservationSource` gating when supplied.
    pub fn classify_all(
        &self,
        table: &dyn ToleranceTable,
        observations: Option<&ObservationSource<'_>>,
    ) -> Result<Vec<StepResult>, ClassifyError> {
        self.steps.iter().map(|s| s.classify(table, observations)).collect()
    }

    /// Aggregates step outcomes via `CORE.RPL.CLASS` and gates the span via
    /// [`ObservationSource::gate_span`] when supplied.
    ///
    /// A cancelled run or a run without steps did not compare the whole span, so it is at best
    /// `NOT_REPLAYABLE`; the outcomes of the completed steps stay available per step.
    pub fn aggregate_outcome(
        &self,
        table: &dyn ToleranceTable,
        observations: Option<&ObservationSource<'_>>,
    ) -> Result<ReplayOutcome, ClassifyError> {
        let outcomes: Vec<ReplayOutcome> =
            self.classify_all(table, observations)?.into_iter().map(|r| r.outcome).collect();
        let mut agg = aggregate(&outcomes);
        if self.cancelled || self.steps.is_empty() {
            agg = agg.max(ReplayOutcome::NotReplayable);
        }
        Ok(match observations {
            Some(obs) => obs.gate_span(agg),
            None => agg,
        })
    }
}
