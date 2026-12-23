//! Entry model, salted commitments and session entries. Spec node `CORE.JRN.ENTRY`.
//!
//! An entry is a hashed [`EntryHeader`] plus a detachable [`EntryPayload`]. Every
//! detachable field (arguments, event bodies, reason, identities) appears in the header
//! only as a commitment: SHA-256 over a 128-bit salt followed by the field's RFC 8785
//! bytes. The salts and values live in the payload, so deleting the payload leaves the
//! header hash and every commitment verifiable (REQ-010). The entry hash is SHA-256 over
//! the RFC 8785 header with `hash` omitted (REQ-002); headers are checked against the
//! rules of `schema/entry.schema.json` before they are hashed (REQ-011).
//!
//! Salt generation is class N; the salts are recorded in the payload, and replay passes
//! them back through [`RecordedSalts`], which makes building D0 given the salts.
//!
//! **Schema versions (maintainer decision, REQ-013..REQ-015).** Version 2 adds two hashed
//! fields: `agent_coedited` (a boolean at the top of the header) and, in a `command` body,
//! `event_sources`, one [`EventSource`] per committed event in event order. Version 1 has
//! neither, and a version 1 entry means "every event from the handler, not co-edited". A
//! header is written as version 2 exactly when it records something version 1 cannot: some
//! event not from the handler, or `agent_coedited: true`. Otherwise it is written as version
//! 1, byte for byte as before, so each content has one encoding and old entries are never
//! rewritten. Readers accept both versions; a version 2 header holding only the defaults is
//! a `schema` error.
//!
//! Version 3 (decision D-076, REQ-016..REQ-018) is a `command` header with
//! `command.replay_commit`, the commitment to the [replay record](ReplayRecord) in the payload.
//! It always has `agent_coedited` and `command.event_sources`. A header is version 3 exactly
//! when its entry has a replay record; without one nothing changes.
//!
//! Version 6 (decision D-128, REQ-025..REQ-027) is any header with `manifests.kernel_state`. It always has
//! `agent_coedited`, and every other member that versions 2 to 5 brought exactly when it says something.

use fid_canon::{digest_bytes, to_canonical_bytes, CValue, CanonError, Digest};
use fid_kci::AlgorithmId;
use fid_types::{Determinism, SideEffect};
use std::collections::BTreeMap;
use std::fmt;

mod json;
mod replay;
mod shape;

pub(crate) use json::known_version;
pub use json::{
    validate_header_value, verify_header_value, ALGORITHM_PATTERN, BODY_KEYS, BRANCH_PATTERN, COMMAND_ID_PATTERN,
    DIGEST_PATTERN, IDENT_PATTERN, SEQ_PATTERN, U64_PATTERN, UTC_PATTERN,
};
pub use replay::{
    ObservedInput, OutputValue, ReplayRecord, MAX_CONTEXT, MAX_DECISIONS, MAX_GAPS, MAX_GAP_BYTES,
    MAX_INLINE_OBSERVATION_BYTES, MAX_NAME_BYTES, MAX_OBSERVATIONS, MAX_OUTPUT_VALUES, MAX_TEXT_BYTES,
    REPLAY_RECORD_SCHEMA,
};
pub use shape::{
    ObjectShape, COMMAND_SHAPE, HEADER_SHAPE, HEAD_MOVE_SHAPE, INPUT_SHAPE, MANIFESTS_SHAPE, OUTPUT_SHAPE,
    PRINCIPAL_SHAPE, SESSION_SHAPE, SHAPES, TIME_SHAPE, UPGRADE_SHAPE,
};

/// The highest header schema version this module reads and writes (module docs).
pub const SCHEMA_VERSION: u32 = 6;
/// Schema version 1: no `agent_coedited`, no `event_sources` (every event from the handler).
pub const SCHEMA_V1: u32 = 1;
/// Schema version 2: `agent_coedited` and, on a `command` entry, `event_sources`.
pub const SCHEMA_V2: u32 = 2;
/// Schema version 3: `command.replay_commit`, with both fields of version 2 (D-076).
pub const SCHEMA_V3: u32 = 3;
/// Schema version 4: `session.profile_digest`, on a `session_header` only.
pub const SCHEMA_V4: u32 = 4;
/// Schema version 5: version 3 with `promoted_from` and `promoted_entry` (D-126).
pub const SCHEMA_V5: u32 = 5;
/// Schema version 6: `manifests.kernel_state`, with each other member that says something (D-128).
pub const SCHEMA_V6: u32 = 6;
/// Reserved output digest of a deleted entity: `sha256:` followed by 64 zeros (REQ-012).
/// Only an output that names its entity may carry it.
pub const TOMBSTONE: Digest = Digest([0; 32]);
/// `prev` of sequence 1, the first entry of a stream: also `sha256:` followed by 64 zeros
/// (`CORE.JRN.CHAIN.APPEND` REQ-002). `prev` is always a digest, never null.
pub const GENESIS_PREV: Digest = Digest([0; 32]);
/// Reserved `manifests.kernel` value meaning "no kernel manifest attested": the SHA-256 of
/// the empty string (`sha256:e3b0c442...b855`), a value no kernel manifest can have. An entry
/// recording it attests no kernel; readers take the kernel only through
/// [`Manifests::kernel_attestation`], never from the raw digest. Re-exported as
/// `fid_compose::NO_KERNEL_MANIFEST`.
pub const NO_KERNEL_MANIFEST: Digest = Digest([
    0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9, 0x24, 0x27, 0xae, 0x41,
    0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b, 0x78, 0x52, 0xb8, 0x55,
]);
/// The first sequence number of a stream.
pub const FIRST_SEQ: u64 = 1;
/// Input-digest tag of a consumed R1 result (REQ-008, D-031).
pub const R1_RESULT_TAG: &str = "r1_result";
/// Salt length in bytes (128 bits, REQ-003).
pub const SALT_BYTES: usize = 16;

// ------------------------------------------------------------------ errors

/// Typed errors with stable codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryError {
    /// The header or draft does not match `entry.schema.json`.
    Schema(String),
    /// A committed or hashed value holds NaN or infinity (from `fid-canon`).
    NonFiniteNumber,
    /// Replay was given no recorded salt for this field.
    MissingSalt(Field),
    /// The operating system's random source failed.
    RngUnavailable,
    /// A header's `hash` field does not equal the recomputed entry hash.
    HashMismatch,
    /// The entry has this schema version, which is higher than any that this program knows.
    Newer(u64),
}

impl EntryError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            EntryError::Schema(_) => "schema",
            EntryError::NonFiniteNumber => "non_finite_number",
            EntryError::MissingSalt(_) => "missing_salt",
            EntryError::RngUnavailable => "rng_unavailable",
            EntryError::HashMismatch => "hash_mismatch",
            EntryError::Newer(_) => "newer_version",
        }
    }
}

impl fmt::Display for EntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EntryError::Schema(m) => write!(f, "schema: {m}"),
            EntryError::MissingSalt(field) => write!(f, "missing_salt: {field}"),
            EntryError::Newer(version) => write!(
                f,
                "{NEWER_SAYS} (entry version {version}; this one reads up to \
                 {SCHEMA_VERSION}); update the program to open it"
            ),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for EntryError {}

impl From<CanonError> for EntryError {
    fn from(e: CanonError) -> Self {
        match e {
            CanonError::NonFiniteNumber => EntryError::NonFiniteNumber,
            other => EntryError::Schema(other.to_string()),
        }
    }
}

/// How the message of [`EntryError::Newer`] begins.
pub(crate) const NEWER_SAYS: &str = "this was written by a newer version of the program";

/// Why [`verify_commitment`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitError {
    /// The header holds no commitment for this field.
    NotCommitted,
    /// The salt or the value is gone (the payload was removed).
    PayloadMissing,
    /// Salt and value are present but do not reproduce the commitment.
    Mismatch,
    /// The value holds NaN or infinity.
    NonFiniteNumber,
}

impl CommitError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            CommitError::NotCommitted => "not_committed",
            CommitError::PayloadMissing => "payload_missing",
            CommitError::Mismatch => "commitment_mismatch",
            CommitError::NonFiniteNumber => "non_finite_number",
        }
    }
}

impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for CommitError {}

// ------------------------------------------------------------------ enums

macro_rules! wire_enum {
    ($(#[$m:meta])* $name:ident, $field:literal { $($variant:ident => $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $($variant,)+
        }

        impl $name {
            /// Every value, in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// The wire string.
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $s,)+
                }
            }

            /// Parses the wire string; anything else is a `schema` error.
            pub fn parse(s: &str) -> Result<Self, EntryError> {
                match s {
                    $($s => Ok($name::$variant),)+
                    other => Err(EntryError::Schema(format!("{}: unknown value {other:?}", $field))),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

wire_enum!(
    /// Entry kind.
    EntryKind, "kind" {
        Command => "command", SessionHeader => "session_header",
        PrincipalUpgrade => "principal_upgrade", HeadMove => "head_move",
    }
);
wire_enum!(
    /// AI-assistance level; mandatory on every entry (REQ-004).
    AiAssistance, "ai_assistance" { None => "none", Suggested => "suggested", Authored => "authored", Executed => "executed" }
);
/// Principal kind (CONSTITUTION §3, D-012): the one shared type from `fid-types`, with the
/// same six wire strings this module always wrote, so entry bytes and digests are unchanged.
pub use fid_types::PrincipalKind;

/// Parses a `principal.kind` wire string; anything else is a `schema` error, with the same
/// message as before `PrincipalKind` moved to `fid-types`.
pub(crate) fn parse_principal_kind(s: &str) -> Result<PrincipalKind, EntryError> {
    PrincipalKind::parse(s).map_err(|_| EntryError::Schema(format!("principal.kind: unknown value {s:?}")))
}
wire_enum!(
    /// How a person confirmed a session upgrade (REQ-007).
    ConfirmMethod, "upgrade.method" { GuiPrompt => "gui_prompt", OsPresence => "os_presence" }
);
wire_enum!(
    /// Which pipeline stage added an event to its entry, recorded per event in the hashed
    /// header (`command.event_sources`, schema version 2; absent in version 1, which means
    /// `handler` for every event). Readers take it from the verified header, never from the
    /// event body.
    ///
    /// - `handler`: the handler of the entry's command returned it.
    /// - `bus_route`: the bus routing module (`CORE.BUS.ROUTE`) added it; the only source of
    ///   agent branches.
    /// - `bus_release`: the bus commit stage added it to a W3 entry on `main`
    ///   (`CORE.JRN.BR.NAME` REQ-006).
    /// - `bus_approval`: the bus authorisation stage added it to the command entry of an
    ///   approved request (the `RequestApproved` event, `CORE.BUS.POL.PROJ`).
    EventSource, "command.event_sources" {
        Handler => "handler", BusRoute => "bus_route", BusRelease => "bus_release", BusApproval => "bus_approval",
    }
);
wire_enum!(
    /// A detachable field. Its name keys the salt and the value in the payload.
    Field, "field" {
        Args => "args", Events => "events", Identity => "identity",
        OnBehalfOf => "on_behalf_of", Reason => "reason", UpgradeIdentity => "upgrade_identity",
        Replay => "replay",
    }
);

// ------------------------------------------------------------------ digests and salts

/// Parses `sha256:` + 64 lowercase hex digits.
pub fn parse_digest(s: &str) -> Option<Digest> {
    let hex = s.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(is_lower_hex) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(Digest(out))
}

fn is_lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

/// A 128-bit commitment salt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Salt(pub [u8; SALT_BYTES]);

impl Salt {
    /// 32 lowercase hex digits.
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Parses exactly 32 lowercase hex digits.
    pub fn from_hex(s: &str) -> Result<Salt, EntryError> {
        let bad = || EntryError::Schema(format!("salt: expected 32 lowercase hex digits, got {s:?}"));
        if s.len() != 2 * SALT_BYTES || !s.bytes().all(is_lower_hex) {
            return Err(bad());
        }
        let mut out = [0u8; SALT_BYTES];
        for (i, o) in out.iter_mut().enumerate() {
            let pair = s.get(2 * i..2 * i + 2).ok_or_else(bad)?;
            *o = u8::from_str_radix(pair, 16).map_err(|_| bad())?;
        }
        Ok(Salt(out))
    }
}

/// SHA-256 over the salt followed by the value's RFC 8785 bytes (REQ-003).
pub fn commitment(salt: &Salt, value: &CValue) -> Result<Digest, EntryError> {
    let canonical = to_canonical_bytes(value)?;
    let mut bytes = Vec::with_capacity(SALT_BYTES + canonical.len());
    bytes.extend_from_slice(&salt.0);
    bytes.extend_from_slice(&canonical);
    Ok(digest_bytes(&bytes))
}

/// Where commitment salts come from: fresh ones when recording, recorded ones on replay.
pub trait SaltSource {
    /// The salt for `field`.
    fn salt(&mut self, field: Field) -> Result<Salt, EntryError>;
}

/// Fresh salts from the operating system's CSPRNG (class N).
#[derive(Debug, Clone, Copy, Default)]
pub struct OsSalts;

impl SaltSource for OsSalts {
    fn salt(&mut self, _field: Field) -> Result<Salt, EntryError> {
        let mut b = [0u8; SALT_BYTES];
        getrandom::getrandom(&mut b).map_err(|_| EntryError::RngUnavailable)?;
        Ok(Salt(b))
    }
}

/// Salts recorded in a payload, for replay (AC-7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordedSalts(pub BTreeMap<Field, Salt>);

impl SaltSource for RecordedSalts {
    fn salt(&mut self, field: Field) -> Result<Salt, EntryError> {
        self.0.get(&field).copied().ok_or(EntryError::MissingSalt(field))
    }
}

// ------------------------------------------------------------------ shared parts

/// Entry time as recorded by the host (REQ-005).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryTime {
    /// RFC 3339 UTC instant ending in `Z`.
    pub utc: String,
    /// Monotonic timestamp in nanoseconds (a decimal string on the wire).
    pub mono_ns: u64,
    /// Clock-sync state as the host reports it.
    pub sync: String,
}

wire_enum!(
    /// What a header says of the kernel that it names, beside its digest (D-128).
    KernelState, "manifests.kernel_state" { Development => "development" }
);

/// Registry and kernel manifest digests in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Manifests {
    pub registry: Digest,
    pub kernel: Digest,
    /// [`KernelState::Development`] if `kernel` names a kernel that has not been released (schema version 6).
    /// `None` for a released one and for [`NO_KERNEL_MANIFEST`].
    pub kernel_state: Option<KernelState>,
}

/// What an entry's `manifests.kernel` attests about the kernel it ran under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelAttestation {
    /// The header records [`NO_KERNEL_MANIFEST`]: no kernel manifest was in force.
    Unattested,
    /// The header attests the kernel manifest with this digest.
    Attested(Digest),
    /// The header names a kernel in development, which attests nothing (REQ-027). Whoever shows it says so.
    Development(Digest),
}

impl KernelAttestation {
    /// Reads the `manifests.kernel` digest of a header without `kernel_state`: [`NO_KERNEL_MANIFEST`] is
    /// [`KernelAttestation::Unattested`], anything else an attestation of that digest. Of a header use
    /// [`Manifests::kernel_attestation`], which sees the state.
    pub fn of(kernel: &Digest) -> KernelAttestation {
        if *kernel == NO_KERNEL_MANIFEST {
            KernelAttestation::Unattested
        } else {
            KernelAttestation::Attested(*kernel)
        }
    }

    /// The attested kernel manifest digest, `None` when no kernel is attested.
    pub fn digest(&self) -> Option<Digest> {
        match self {
            KernelAttestation::Unattested | KernelAttestation::Development(_) => None,
            KernelAttestation::Attested(d) => Some(*d),
        }
    }

    /// Whether a kernel manifest is attested.
    pub fn is_attested(&self) -> bool {
        matches!(self, KernelAttestation::Attested(_))
    }
}

impl Manifests {
    /// What `kernel` attests: [`KernelAttestation::Unattested`] for [`NO_KERNEL_MANIFEST`], and
    /// [`KernelAttestation::Development`] for a kernel in development.
    pub fn kernel_attestation(&self) -> KernelAttestation {
        match self.kernel_state {
            Some(KernelState::Development) => KernelAttestation::Development(self.kernel),
            None => KernelAttestation::of(&self.kernel),
        }
    }

    /// The attested kernel manifest digest, `None` when the entry attests no kernel.
    pub fn attested_kernel(&self) -> Option<Digest> {
        self.kernel_attestation().digest()
    }

    /// [`Manifests::attested_kernel`] for a reader that knows no state: [`NO_KERNEL_MANIFEST`] if there is none.
    pub fn attested_or_none(&self) -> Digest {
        self.attested_kernel().unwrap_or(NO_KERNEL_MANIFEST)
    }
}

/// Whether a replay ran under the same attested kernel as its recording: both digests
/// attest a kernel and they are equal. [`NO_KERNEL_MANIFEST`] on either side is never the
/// same kernel, not even as itself, because it says nothing about the code that ran; a
/// replay must then not claim the bit-identity owed to the same kernel. The same holds for a kernel in
/// development (REQ-027).
pub fn same_attested_kernel(recorded: &Manifests, replayed: &Manifests) -> bool {
    matches!((recorded.attested_kernel(), replayed.attested_kernel()), (Some(a), Some(b)) if a == b)
}

/// An input digest with its role tag, e.g. `param`, `entity` or `r1_result`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedDigest {
    pub tag: String,
    pub digest: Digest,
}

/// An output digest, with the stable ID of the entity it belongs to when there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDigest {
    pub entity: Option<String>,
    pub digest: Digest,
}

impl OutputDigest {
    /// The output recording that `entity` was deleted: the tombstone digest (REQ-012).
    pub fn deleted(entity: impl Into<String>) -> Self {
        OutputDigest { entity: Some(entity.into()), digest: TOMBSTONE }
    }
}

/// Session facts written by a `session_header` entry (REQ-006).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub session_id: String,
    pub app_version: String,
    /// The profile that governed the project when the session started (`TRUST.PROFILE.GATE.STAMP`). `None`
    /// means that it was not recorded, and never that there was none.
    pub profile_digest: Option<Digest>,
}

/// A head move between two logical states (the rules belong to `CORE.JRN.UNDO`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadMove {
    pub from: Digest,
    pub to: Digest,
}

/// Where a promoted copy comes from (D-126).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Promoted {
    /// The head of the source branch that was promoted.
    pub from: Digest,
    /// The entry of that branch that this one is a copy of. It may be a copy itself.
    pub entry: Digest,
}

// ------------------------------------------------------------------ drafts

/// The acting principal as the bus supplies it; the identities are committed, never stored.
#[derive(Debug, Clone, PartialEq)]
pub struct PrincipalDraft {
    pub kind: PrincipalKind,
    pub identity: CValue,
    pub on_behalf_of: Option<CValue>,
}

/// The command part of a draft.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandDraft {
    pub id: String,
    pub major: u32,
    pub class: SideEffect,
    pub determinism: Determinism,
    pub seed: u64,
    pub args: CValue,
    pub events: Vec<CValue>,
    pub inputs: Vec<TaggedDigest>,
    /// Digests of R1 results the command consumed; appended to the inputs tagged `r1_result`.
    pub consumed_r1: Vec<Digest>,
    pub outputs: Vec<OutputDigest>,
    pub algorithms: Vec<AlgorithmId>,
    /// The stage that added each event, in event order. Empty means every event came from
    /// the handler; otherwise it has exactly one source per event (else `schema`).
    pub event_sources: Vec<EventSource>,
    /// The replay record (D-076). `None` writes a header of version 1 or 2, which a replay
    /// reports as not replayable; a command that observed nothing records an empty one.
    pub replay: Option<Box<ReplayRecord>>,
}

/// The `principal_upgrade` part of a draft (REQ-007, D-012).
#[derive(Debug, Clone, PartialEq)]
pub struct UpgradeDraft {
    pub session_id: String,
    pub method: ConfirmMethod,
    /// The confirming person's identity; committed, never stored in the header.
    pub identity: CValue,
    /// RFC 3339 UTC instant of the confirmation.
    pub confirmed_at: String,
}

/// The kind-specific part of a draft.
#[derive(Debug, Clone, PartialEq)]
pub enum DraftBody {
    Command(CommandDraft),
    SessionHeader(SessionInfo),
    PrincipalUpgrade(UpgradeDraft),
    HeadMove(HeadMove),
}

/// What the bus supplies: an entry without sequence, previous hash and hash.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryDraft {
    pub stream: String,
    pub branch: String,
    pub logical_parent: Option<Digest>,
    pub time: EntryTime,
    pub principal: PrincipalDraft,
    pub ai_assistance: AiAssistance,
    pub manifests: Manifests,
    pub reason: Option<String>,
    pub human_assertion: Option<String>,
    /// An agent commit the bus routed to a non-agent branch under a human opt-in
    /// (`CORE.BUS.ROUTE` REQ-002).
    pub agent_coedited: bool,
    /// Set by the commit stage on the entries of a promotion, and by nobody else.
    pub promoted: Option<Promoted>,
    pub body: DraftBody,
}

impl EntryDraft {
    /// The draft's entry kind.
    pub fn kind(&self) -> EntryKind {
        match self.body {
            DraftBody::Command(_) => EntryKind::Command,
            DraftBody::SessionHeader(_) => EntryKind::SessionHeader,
            DraftBody::PrincipalUpgrade(_) => EntryKind::PrincipalUpgrade,
            DraftBody::HeadMove(_) => EntryKind::HeadMove,
        }
    }

    /// Reads a draft from JSON (the shape used by the fixture). A missing field, an
    /// unknown field or a value outside its enum is a `schema` error.
    pub fn from_value(v: &CValue) -> Result<Self, EntryError> {
        json::draft_from_value(v)
    }
}

/// The draft of the `session_header` entry that starts a session (REQ-006, AC-5).
pub fn session_start(
    stream: &str,
    branch: &str,
    time: EntryTime,
    principal: PrincipalDraft,
    ai_assistance: AiAssistance,
    manifests: Manifests,
    session: SessionInfo,
) -> EntryDraft {
    EntryDraft {
        stream: stream.to_string(),
        branch: branch.to_string(),
        logical_parent: None,
        time,
        principal,
        ai_assistance,
        manifests,
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::SessionHeader(session),
    }
}

// ------------------------------------------------------------------ header and payload

/// The principal in the header: kind plus identity commitments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrincipalCommit {
    pub kind: PrincipalKind,
    pub commit: Digest,
    pub on_behalf_of_commit: Option<Digest>,
}

/// The command part of a header (REQ-001).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandHeader {
    pub id: String,
    pub major: u32,
    pub class: SideEffect,
    pub determinism: Determinism,
    pub seed: u64,
    pub args_commit: Digest,
    pub events_commit: Digest,
    pub inputs: Vec<TaggedDigest>,
    pub outputs: Vec<OutputDigest>,
    pub algorithms: Vec<AlgorithmId>,
    /// `event_sources` of a version 2 header, one per event; `None` in version 1 (every
    /// event from the handler).
    pub event_sources: Option<Vec<EventSource>>,
    /// The commitment to the replay record (versions 3, 5 and 6).
    pub replay_commit: Option<Digest>,
}

/// The `principal_upgrade` part of a header (REQ-007).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeHeader {
    pub session_id: String,
    pub method: ConfirmMethod,
    pub identity_commit: Digest,
    pub confirmed_at: String,
}

/// The kind-specific part of a header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderBody {
    Command(CommandHeader),
    SessionHeader(SessionInfo),
    PrincipalUpgrade(UpgradeHeader),
    HeadMove(HeadMove),
}

/// The hashed header of one entry (REQ-001).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryHeader {
    pub stream: String,
    pub seq: u64,
    /// Hash of the previous entry of the stream; [`GENESIS_PREV`] for sequence 1.
    pub prev: Digest,
    pub branch: String,
    pub logical_parent: Option<Digest>,
    pub time: EntryTime,
    pub principal: PrincipalCommit,
    pub ai_assistance: AiAssistance,
    pub manifests: Manifests,
    pub reason_commit: Option<Digest>,
    pub human_assertion: Option<String>,
    /// `agent_coedited` (version 2; `false` in version 1).
    pub agent_coedited: bool,
    /// Where a promoted copy comes from (versions 5 and 6).
    pub promoted: Option<Promoted>,
    pub body: HeaderBody,
    pub hash: Digest,
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_string())
}

fn dg(d: &Digest) -> CValue {
    CValue::Str(d.to_string())
}

fn opt_dg(d: Option<Digest>) -> CValue {
    d.as_ref().map_or(CValue::Null, dg)
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> BTreeMap<String, CValue> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

impl HeaderBody {
    /// Whether the entry only says who works on the project, as a session header and an upgrade do. It
    /// changes no state, so it is not the head that work on a branch starts from.
    pub fn says_who_works(&self) -> bool {
        matches!(self, HeaderBody::SessionHeader(_) | HeaderBody::PrincipalUpgrade(_))
    }
}

impl EntryHeader {
    /// The header's entry kind.
    pub fn kind(&self) -> EntryKind {
        match self.body {
            HeaderBody::Command(_) => EntryKind::Command,
            HeaderBody::SessionHeader(_) => EntryKind::SessionHeader,
            HeaderBody::PrincipalUpgrade(_) => EntryKind::PrincipalUpgrade,
            HeaderBody::HeadMove(_) => EntryKind::HeadMove,
        }
    }

    /// The schema version this header is written in: 6 when it names a kernel in development, 5 when it is a
    /// promoted copy, 4 when it records a profile, 3 when it commits to a replay record, else 2 when it records
    /// a non-handler event source or `agent_coedited: true` (or holds `event_sources` at all), else 1.
    pub fn schema_version(&self) -> u32 {
        if self.manifests.kernel_state.is_some() {
            return SCHEMA_V6;
        }
        if self.promoted.is_some() {
            return SCHEMA_V5;
        }
        if matches!(&self.body, HeaderBody::Command(c) if c.replay_commit.is_some()) {
            return SCHEMA_V3;
        }
        if matches!(&self.body, HeaderBody::SessionHeader(s) if s.profile_digest.is_some()) {
            return SCHEMA_V4;
        }
        let sources = matches!(&self.body, HeaderBody::Command(c) if c.event_sources.is_some());
        if self.agent_coedited || sources {
            SCHEMA_V2
        } else {
            SCHEMA_V1
        }
    }

    /// The recorded source of event `index` (0-based, in event order) of a `command` entry:
    /// [`EventSource::Handler`] for every event of a version 1 entry. `schema` for an entry
    /// that is not a command entry, or an index outside a version 2 `event_sources`.
    pub fn event_source(&self, index: usize) -> Result<EventSource, EntryError> {
        let HeaderBody::Command(c) = &self.body else {
            return Err(EntryError::Schema(format!("{} entries carry no events", self.kind())));
        };
        match &c.event_sources {
            None => Ok(EventSource::Handler),
            Some(v) => v.get(index).copied().ok_or_else(|| {
                EntryError::Schema(format!("command.event_sources has {} sources, no event {index}", v.len()))
            }),
        }
    }

    /// The recorded source of every event of a `command` entry with `events` events (the
    /// count of the opened payload). `schema` if a version 2 header records a different
    /// number of sources.
    pub fn event_sources(&self, events: usize) -> Result<Vec<EventSource>, EntryError> {
        let HeaderBody::Command(c) = &self.body else {
            return Err(EntryError::Schema(format!("{} entries carry no events", self.kind())));
        };
        match &c.event_sources {
            None => Ok(vec![EventSource::Handler; events]),
            Some(v) if v.len() == events => Ok(v.clone()),
            Some(v) => {
                Err(EntryError::Schema(format!("command.event_sources has {} sources for {events} events", v.len())))
            }
        }
    }

    /// Reads a recorded header: the schema rules of either version, the entry hash, then the
    /// fields. `to_value` of the result gives back the same value.
    pub fn from_value(v: &CValue) -> Result<EntryHeader, EntryError> {
        json::header_from_value(v)
    }

    /// The header as JSON without the `hash` field: the entry-hash pre-image.
    pub fn unhashed_value(&self) -> CValue {
        let mut principal = obj([("kind", s(self.principal.kind.as_str())), ("commit", dg(&self.principal.commit))]);
        if let Some(c) = &self.principal.on_behalf_of_commit {
            principal.insert("on_behalf_of_commit".into(), dg(c));
        }
        let mut manifests = obj([("registry", dg(&self.manifests.registry)), ("kernel", dg(&self.manifests.kernel))]);
        if let Some(state) = self.manifests.kernel_state {
            manifests.insert("kernel_state".into(), s(state.as_str()));
        }
        let version = self.schema_version();
        let mut o = obj([
            ("schema_version", CValue::Num(f64::from(version))),
            ("kind", s(self.kind().as_str())),
            ("stream", s(&self.stream)),
            ("seq", CValue::U64(self.seq)),
            ("prev", dg(&self.prev)),
            ("branch", s(&self.branch)),
            ("logical_parent", opt_dg(self.logical_parent)),
            (
                "time",
                CValue::Obj(obj([
                    ("utc", s(&self.time.utc)),
                    ("mono_ns", CValue::U64(self.time.mono_ns)),
                    ("sync", s(&self.time.sync)),
                ])),
            ),
            ("principal", CValue::Obj(principal)),
            ("ai_assistance", s(self.ai_assistance.as_str())),
            ("manifests", CValue::Obj(manifests)),
        ]);
        if let Some(c) = &self.reason_commit {
            o.insert("reason_commit".into(), dg(c));
        }
        if let Some(a) = &self.human_assertion {
            o.insert("human_assertion".into(), s(a));
        }
        if version != SCHEMA_V1 {
            o.insert("agent_coedited".into(), CValue::Bool(self.agent_coedited));
        }
        if let Some(p) = &self.promoted {
            o.insert("promoted_from".into(), dg(&p.from));
            o.insert("promoted_entry".into(), dg(&p.entry));
        }
        let (key, body) = match &self.body {
            HeaderBody::Command(c) => ("command", command_value(c)),
            HeaderBody::SessionHeader(si) => {
                let mut o = obj([("session_id", s(&si.session_id)), ("app_version", s(&si.app_version))]);
                if let Some(d) = &si.profile_digest {
                    o.insert("profile_digest".into(), dg(d));
                }
                ("session", o)
            }
            HeaderBody::PrincipalUpgrade(u) => (
                "upgrade",
                obj([
                    ("session_id", s(&u.session_id)),
                    ("method", s(u.method.as_str())),
                    ("identity_commit", dg(&u.identity_commit)),
                    ("confirmed_at", s(&u.confirmed_at)),
                ]),
            ),
            HeaderBody::HeadMove(h) => ("head_move", obj([("from", dg(&h.from)), ("to", dg(&h.to))])),
        };
        o.insert(key.into(), CValue::Obj(body));
        CValue::Obj(o)
    }

    /// The full header as JSON, including `hash`.
    pub fn to_value(&self) -> CValue {
        match self.unhashed_value() {
            CValue::Obj(mut o) => {
                o.insert("hash".into(), dg(&self.hash));
                CValue::Obj(o)
            }
            other => other,
        }
    }

    /// SHA-256 of the RFC 8785 header with `hash` omitted (REQ-002).
    pub fn compute_hash(&self) -> Result<Digest, EntryError> {
        Ok(digest_bytes(&to_canonical_bytes(&self.unhashed_value())?))
    }

    /// Checks that `hash` equals the recomputed entry hash.
    pub fn verify_hash(&self) -> Result<(), EntryError> {
        if self.compute_hash()? == self.hash {
            Ok(())
        } else {
            Err(EntryError::HashMismatch)
        }
    }

    /// The digest a human assertion signs: the entry hash of this header with the
    /// `human_assertion` field omitted (REQ-009). It covers `seq` and `prev`, so an
    /// assertion can only be made once the entry's place in the chain is fixed.
    pub fn assertion_preimage(&self) -> Result<Digest, EntryError> {
        let mut bare = self.clone();
        bare.human_assertion = None;
        bare.compute_hash()
    }

    /// The header's commitment for a detachable field, if it has one.
    pub fn commitment(&self, field: Field) -> Option<Digest> {
        match (field, &self.body) {
            (Field::Identity, _) => Some(self.principal.commit),
            (Field::OnBehalfOf, _) => self.principal.on_behalf_of_commit,
            (Field::Reason, _) => self.reason_commit,
            (Field::Args, HeaderBody::Command(c)) => Some(c.args_commit),
            (Field::Events, HeaderBody::Command(c)) => Some(c.events_commit),
            (Field::Replay, HeaderBody::Command(c)) => c.replay_commit,
            (Field::UpgradeIdentity, HeaderBody::PrincipalUpgrade(u)) => Some(u.identity_commit),
            _ => None,
        }
    }
}

fn command_value(c: &CommandHeader) -> BTreeMap<String, CValue> {
    let inputs = c.inputs.iter().map(|t| CValue::Obj(obj([("tag", s(&t.tag)), ("digest", dg(&t.digest))]))).collect();
    let outputs = c
        .outputs
        .iter()
        .map(|out| {
            let mut o = obj([("digest", dg(&out.digest))]);
            if let Some(e) = &out.entity {
                o.insert("entity".into(), s(e));
            }
            CValue::Obj(o)
        })
        .collect();
    let mut o = obj([
        ("id", s(&c.id)),
        ("major", CValue::Num(f64::from(c.major))),
        ("class", s(c.class.as_str())),
        ("determinism", s(c.determinism.as_str())),
        ("seed", CValue::U64(c.seed)),
        ("args_commit", dg(&c.args_commit)),
        ("events_commit", dg(&c.events_commit)),
        ("inputs", CValue::Arr(inputs)),
        ("outputs", CValue::Arr(outputs)),
        ("algorithms", CValue::Arr(c.algorithms.iter().map(|a| CValue::Str(a.to_string())).collect())),
    ]);
    if let Some(sources) = &c.event_sources {
        o.insert("event_sources".into(), CValue::Arr(sources.iter().map(|e| s(e.as_str())).collect()));
    }
    if let Some(c) = &c.replay_commit {
        o.insert("replay_commit".into(), dg(c));
    }
    o
}

/// The detachable payload: each committed value with its salt.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EntryPayload {
    pub salts: BTreeMap<Field, Salt>,
    pub values: BTreeMap<Field, CValue>,
}

impl EntryPayload {
    /// The payload as JSON: `{"salts": {field: hex}, field: value, ...}`.
    pub fn to_value(&self) -> CValue {
        let mut o: BTreeMap<String, CValue> =
            self.values.iter().map(|(f, v)| (f.as_str().to_string(), v.clone())).collect();
        let salts = self.salts.iter().map(|(f, salt)| (f.as_str().to_string(), CValue::Str(salt.to_hex()))).collect();
        o.insert("salts".into(), CValue::Obj(salts));
        CValue::Obj(o)
    }

    /// The recorded salts, for replay.
    pub fn recorded_salts(&self) -> RecordedSalts {
        RecordedSalts(self.salts.clone())
    }
}

/// A built entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub header: EntryHeader,
    pub payload: EntryPayload,
}

/// Builds an entry from a draft: commits every detachable field with a salt from
/// `salts`, checks the header against the schema rules and hashes it. `seq` starts at
/// [`FIRST_SEQ`] and `prev` of the first entry of a stream is [`GENESIS_PREV`].
pub fn build(draft: &EntryDraft, seq: u64, prev: Digest, salts: &mut dyn SaltSource) -> Result<Entry, EntryError> {
    let mut payload = EntryPayload::default();
    let mut commit = |field: Field, value: CValue| -> Result<Digest, EntryError> {
        let salt = salts.salt(field)?;
        let c = commitment(&salt, &value)?;
        payload.salts.insert(field, salt);
        payload.values.insert(field, value);
        Ok(c)
    };
    let principal = PrincipalCommit {
        kind: draft.principal.kind,
        commit: commit(Field::Identity, draft.principal.identity.clone())?,
        on_behalf_of_commit: match &draft.principal.on_behalf_of {
            Some(v) => Some(commit(Field::OnBehalfOf, v.clone())?),
            None => None,
        },
    };
    let reason_commit = match &draft.reason {
        Some(r) => Some(commit(Field::Reason, CValue::Str(r.clone()))?),
        None => None,
    };
    let body = match &draft.body {
        DraftBody::Command(c) => {
            if c.inputs.iter().any(|t| t.tag == R1_RESULT_TAG) {
                return Err(EntryError::Schema(format!(
                    "draft.command.inputs: tag {R1_RESULT_TAG} comes only from consumed_r1"
                )));
            }
            if !c.event_sources.is_empty() && c.event_sources.len() != c.events.len() {
                return Err(EntryError::Schema(format!(
                    "draft.command.event_sources: {} sources for {} events",
                    c.event_sources.len(),
                    c.events.len()
                )));
            }
            if let Some(record) = &c.replay {
                let named = |v: &OutputValue| c.outputs.iter().any(|o| o.entity.as_deref() == Some(&v.entity));
                if c.outputs.len() <= MAX_OUTPUT_VALUES && !record.values.iter().all(named) {
                    return Err(EntryError::Schema("draft.command.replay.values: an entity is not an output".into()));
                }
            }
            // Version 2 only when it records something version 1 cannot (module docs).
            let bus_added = c.event_sources.iter().any(|e| *e != EventSource::Handler);
            // Version 3 and those after it leave them out if the handler made every event (D-076).
            let version_2 = draft.agent_coedited && c.replay.is_none() && draft.manifests.kernel_state.is_none();
            let event_sources = (bus_added || version_2).then(|| {
                if c.event_sources.is_empty() {
                    vec![EventSource::Handler; c.events.len()]
                } else {
                    c.event_sources.clone()
                }
            });
            let mut inputs = c.inputs.clone();
            inputs.extend(c.consumed_r1.iter().map(|d| TaggedDigest { tag: R1_RESULT_TAG.to_string(), digest: *d }));
            HeaderBody::Command(CommandHeader {
                id: c.id.clone(),
                major: c.major,
                class: c.class,
                determinism: c.determinism,
                seed: c.seed,
                args_commit: commit(Field::Args, c.args.clone())?,
                events_commit: commit(Field::Events, CValue::Arr(c.events.clone()))?,
                inputs,
                outputs: c.outputs.clone(),
                algorithms: c.algorithms.clone(),
                event_sources,
                replay_commit: match &c.replay {
                    Some(record) => Some(commit(Field::Replay, record.to_value()?)?),
                    None => None,
                },
            })
        }
        DraftBody::SessionHeader(si) => HeaderBody::SessionHeader(si.clone()),
        DraftBody::PrincipalUpgrade(u) => HeaderBody::PrincipalUpgrade(UpgradeHeader {
            session_id: u.session_id.clone(),
            method: u.method,
            identity_commit: commit(Field::UpgradeIdentity, u.identity.clone())?,
            confirmed_at: u.confirmed_at.clone(),
        }),
        DraftBody::HeadMove(h) => HeaderBody::HeadMove(*h),
    };
    let mut header = EntryHeader {
        stream: draft.stream.clone(),
        seq,
        prev,
        branch: draft.branch.clone(),
        logical_parent: draft.logical_parent,
        time: draft.time.clone(),
        principal,
        ai_assistance: draft.ai_assistance,
        manifests: draft.manifests,
        reason_commit,
        human_assertion: draft.human_assertion.clone(),
        agent_coedited: draft.agent_coedited,
        promoted: draft.promoted,
        body,
        hash: TOMBSTONE,
    };
    header.hash = header.compute_hash()?;
    validate_header_value(&header.to_value())?;
    Ok(Entry { header, payload })
}

/// Checks one detachable field against its header commitment. With the payload
/// removed (`salt` or `value` is `None`) this fails with [`CommitError::PayloadMissing`]
/// while the header itself still verifies (REQ-010, AC-2).
pub fn verify_commitment(
    header: &EntryHeader,
    field: Field,
    salt: Option<&Salt>,
    value: Option<&CValue>,
) -> Result<(), CommitError> {
    let want = header.commitment(field).ok_or(CommitError::NotCommitted)?;
    let (Some(salt), Some(value)) = (salt, value) else {
        return Err(CommitError::PayloadMissing);
    };
    match commitment(salt, value) {
        Ok(got) if got == want => Ok(()),
        Ok(_) => Err(CommitError::Mismatch),
        Err(_) => Err(CommitError::NonFiniteNumber),
    }
}
