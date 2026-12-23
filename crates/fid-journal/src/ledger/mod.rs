//! Access Ledger format, per-tenant HMAC-SHA-256 pseudonymiser, untrusted client metadata,
//! and chained-stream / checkpoint-anchoring integration. Spec node `CORE.JRN.STREAM.LEDGER`.
//!
//! # Pinned rules
//!
//! - **Format (REQ-001).** Published as `schema/access-ledger-entry.schema.json` (version 1).
//!   Extends the common journal entry header (`CORE.JRN.ENTRY`) with `kind: "access_ledger"`,
//!   `stream: "access_ledger"`, `principal_pseudonym`, `client` (`Untrusted<SelfAsserted>`),
//!   `tool`, `inner_command`, `args_commit`, `result_commit`, `decision`, optional
//!   `consent_ref`, optional `approval_ref`, optional `egress: { artifact, destination }`,
//!   `trace_id`, and optional `linked_entry`. The entry hash is SHA-256 over the RFC 8785
//!   canonical JSON of the full object with `hash` omitted.
//! - **Per-tenant pseudonyms (REQ-002, D-062).** [`Pseudonymiser`] computes HMAC-SHA-256
//!   over `fid_canon::to_canonical_bytes(identity)` using the vetted workspace `hmac` + `sha2`
//!   crates (never an in-house SHA-256, per D-062), formatted `hmac-sha256:<64 lowercase hex>`.
//!   [`TenantKey`] requires at least 256 bits (`32..=4096` bytes), zeroises its bytes on drop,
//!   redacts `Debug`, and exposes no `Display` or raw byte accessor.
//! - **Untrusted self-asserted client data (REQ-003, CONSTITUTION C6).** [`SelfAsserted`] is
//!   always wrapped in [`Untrusted`] (shared from `fid-types`), validates every field to at most
//!   [`MAX_CLIENT_FIELD_BYTES`] (1,024) UTF-8 bytes without truncation, forbids display control
//!   and bidi characters, and is type-isolated from [`LedgerDecision`].
//! - **No raw external identities & depth bounds (REQ-006, §8).** Pseudonym fields require the
//!   exact `hmac-sha256:<64 lower hex>` grammar, detachable payload fields store pseudonyms only
//!   (never raw external identities), every string field is scanned to reject e-mail addresses,
//!   identity URI schemes, URL userinfo and identity claims with `schema`, and `args`/`result`
//!   values are iteratively validated to nesting depth at most [`MAX_LEDGER_VALUE_DEPTH`] (`127`,
//!   so the wrapped payload object stays within `fid_canon::MAX_DEPTH` = `128`), finite numbers,
//!   and freedom from raw external identities.
//! - **Chained stream & checkpoint anchoring (REQ-004, REQ-005, feature `store`).**
//!   [`AccessLedger`] and [`AccessLedgerRef`] append through the exact same `Journal` / `Core`
//!   engine on stream `"access_ledger"`, verify via `journal.verify_chain@1 --stream access_ledger`,
//!   and supply [`LedgerHeadProvider`] so Record Journal checkpoints automatically anchor the
//!   ledger's verified `(seq, head)` whenever non-empty (failing closed if poisoned or corrupt).

use crate::entry::{
    commitment, AiAssistance, CommitError, EntryError, EntryTime, Manifests, OsSalts, PrincipalCommit, PrincipalKind,
    Salt, FIRST_SEQ, SALT_BYTES, TOMBSTONE,
};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue, CanonError, Digest};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use zeroize::Zeroize;

pub mod json;
pub mod shape;
#[cfg(feature = "store")]
mod store;

pub use fid_types::Untrusted;
pub use json::{
    validate_ledger_entry_value, validate_ledger_payload_value, validate_reason_text, verify_ledger_entry_value,
    COMMAND_REF_PATTERN, MAX_BRANCH_BYTES, MAX_COMMAND_REF_BYTES, MAX_DESTINATION_BYTES, MAX_REASON_BYTES,
    MAX_REF_BYTES, MAX_TEXT_BYTES, MAX_TOOL_BYTES, MAX_TRACE_ID_BYTES, PSEUDONYM_PATTERN, TOOL_PATTERN,
    TRACE_ID_PATTERN,
};
pub use shape::{
    LEDGER_CLIENT_SHAPE, LEDGER_EGRESS_SHAPE, LEDGER_ENTRY_SHAPE, LEDGER_MANIFESTS_SHAPE, LEDGER_PRINCIPAL_SHAPE,
    LEDGER_SHAPES, LEDGER_TIME_SHAPE,
};
#[cfg(feature = "store")]
pub use store::{AccessLedger, AccessLedgerRef, LedgerAppendRequest, LedgerHeadProvider};

/// Wire name of the Access Ledger stream (`StreamId::AccessLedger::as_str()`).
pub const ACCESS_LEDGER_STREAM: &str = "access_ledger";
/// Wire `kind` of Access Ledger entries (`schema/access-ledger-entry.schema.json`).
pub const ACCESS_LEDGER_KIND: &str = "access_ledger";
/// Schema version of `schema/access-ledger-entry.schema.json`.
pub const LEDGER_SCHEMA_VERSION: u32 = 1;
/// Minimum per-tenant HMAC key length in bytes (256 bits, REQ-002).
pub const MIN_TENANT_KEY_BYTES: usize = 32;
/// Maximum per-tenant HMAC key length in bytes (bounded input, CONSTITUTION §8).
pub const MAX_TENANT_KEY_BYTES: usize = 4096;
/// Maximum UTF-8 byte length of each self-asserted client field (REQ-003, AC-5).
pub const MAX_CLIENT_FIELD_BYTES: usize = 1024;
/// Maximum container nesting depth of `args` and `result` values (`127`), ensuring the wrapped
/// [`LedgerPayload`] object stays within `fid_canon::MAX_DEPTH` (`128`) during chain verification.
pub const MAX_LEDGER_VALUE_DEPTH: usize = fid_canon::MAX_DEPTH - 1;
/// Required prefix of every external identity pseudonym (REQ-002).
pub const PSEUDONYM_PREFIX: &str = "hmac-sha256:";

// ------------------------------------------------------------------ errors

/// Typed errors of the Access Ledger model and pseudonymiser, with stable codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerError {
    /// Schema, format, size-bound, key-length or raw-identity violation (`code: "schema"`).
    Schema(String),
    /// A committed or pseudonymised value contains NaN or infinity (from `fid-canon`).
    NonFiniteNumber,
    /// Deterministic replay was given no recorded salt for this detachable field.
    MissingSalt(LedgerField),
    /// The operating system's random source failed.
    RngUnavailable,
    /// An entry's `hash` field does not equal its recomputed canonical hash.
    HashMismatch,
}

impl LedgerError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            LedgerError::Schema(_) => "schema",
            LedgerError::NonFiniteNumber => "non_finite_number",
            LedgerError::MissingSalt(_) => "missing_salt",
            LedgerError::RngUnavailable => "rng_unavailable",
            LedgerError::HashMismatch => "hash_mismatch",
        }
    }
}

impl fmt::Display for LedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LedgerError::Schema(m) => write!(f, "schema: {m}"),
            LedgerError::MissingSalt(field) => write!(f, "missing_salt: {field}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for LedgerError {}

impl From<CanonError> for LedgerError {
    fn from(e: CanonError) -> Self {
        match e {
            CanonError::NonFiniteNumber => LedgerError::NonFiniteNumber,
            other => LedgerError::Schema(other.to_string()),
        }
    }
}

impl From<EntryError> for LedgerError {
    fn from(e: EntryError) -> Self {
        match e {
            EntryError::Schema(m) => LedgerError::Schema(m),
            EntryError::NonFiniteNumber => LedgerError::NonFiniteNumber,
            EntryError::RngUnavailable => LedgerError::RngUnavailable,
            EntryError::HashMismatch => LedgerError::HashMismatch,
            EntryError::MissingSalt(f) => LedgerError::Schema(format!("missing salt for {f}")),
            newer @ EntryError::Newer(_) => LedgerError::Schema(newer.to_string()),
        }
    }
}

// ------------------------------------------------------------------ tenant key & pseudonymiser

/// Per-tenant secret HMAC-SHA-256 key (`32..=4096` bytes, REQ-002).
///
/// Secret bytes are zeroised on drop (including rejected inputs), redacted in `Debug`,
/// and never exposed through `Display` or a public byte accessor.
pub struct TenantKey(Vec<u8>);

impl TenantKey {
    /// Wraps raw per-tenant key material. Rejects keys shorter than 32 bytes (256 bits) or
    /// longer than 4,096 bytes with `LedgerError::Schema`, zeroising rejected key bytes.
    pub fn from_bytes(mut bytes: Vec<u8>) -> Result<Self, LedgerError> {
        let len = bytes.len();
        if len < MIN_TENANT_KEY_BYTES {
            bytes.zeroize();
            return Err(LedgerError::Schema(format!(
                "tenant key must be at least {MIN_TENANT_KEY_BYTES} bytes (256 bits), got {len}"
            )));
        }
        if len > MAX_TENANT_KEY_BYTES {
            bytes.zeroize();
            return Err(LedgerError::Schema(format!(
                "tenant key must be at most {MAX_TENANT_KEY_BYTES} bytes, got {len}"
            )));
        }
        Ok(TenantKey(bytes))
    }

    /// Key length in bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Always `false` for a constructed key (minimum length is [`MIN_TENANT_KEY_BYTES`]).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for TenantKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for TenantKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TenantKey([REDACTED])")
    }
}

fn is_lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

/// An external identity pseudonym formatted on the wire as `hmac-sha256:<64 lowercase hex>`
/// (`REQ-CORE.JRN.STREAM.LEDGER-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pseudonym([u8; 32]);

impl Pseudonym {
    /// Parses `hmac-sha256:` followed by exactly 64 lowercase hex digits. Any other value
    /// (including raw e-mail addresses, usernames, uppercase hex, or `sha256:` digests) fails
    /// with `LedgerError::Schema` (`REQ-006`, `AC-4`).
    pub fn parse(s: &str) -> Result<Self, LedgerError> {
        let bad = || {
            LedgerError::Schema(
                "pseudonym must be `hmac-sha256:` followed by 64 lowercase hex digits; raw external identities are forbidden"
                    .into(),
            )
        };
        let Some(hex) = s.strip_prefix(PSEUDONYM_PREFIX) else {
            return Err(bad());
        };
        if hex.len() != 64 || !hex.bytes().all(is_lower_hex) {
            return Err(bad());
        }
        let mut out = [0u8; 32];
        for (i, o) in out.iter_mut().enumerate() {
            let pair = hex.get(2 * i..2 * i + 2).ok_or_else(bad)?;
            *o = u8::from_str_radix(pair, 16).map_err(|_| bad())?;
        }
        Ok(Pseudonym(out))
    }

    /// Raw 32-byte HMAC-SHA-256 tag.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Wire representation: `hmac-sha256:<64 lowercase hex>`.
    pub fn to_wire(&self) -> String {
        let mut out = String::with_capacity(PSEUDONYM_PREFIX.len() + 64);
        out.push_str(PSEUDONYM_PREFIX);
        for b in self.0 {
            let _ = fmt::Write::write_fmt(&mut out, format_args!("{b:02x}"));
        }
        out
    }
}

impl fmt::Display for Pseudonym {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_wire())
    }
}

impl FromStr for Pseudonym {
    type Err = LedgerError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Pseudonym::parse(s)
    }
}

/// Computes and verifies per-tenant HMAC-SHA-256 pseudonyms over canonical identity bytes
/// (`REQ-CORE.JRN.STREAM.LEDGER-002`, `D-062`). Deterministic (`D0`) given the [`TenantKey`].
#[derive(Debug)]
pub struct Pseudonymiser {
    key: TenantKey,
}

impl Pseudonymiser {
    /// Creates a pseudonymiser bound to `key`.
    pub fn new(key: TenantKey) -> Self {
        Pseudonymiser { key }
    }

    /// Computes `HMAC-SHA-256(key, fid_canon::to_canonical_bytes(identity))` formatted as
    /// [`Pseudonym`] (`hmac-sha256:<64 lowercase hex>`).
    pub fn pseudonymise(&self, identity: &CValue) -> Result<Pseudonym, LedgerError> {
        let canonical = to_canonical_bytes(identity)?;
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.key.0)
            .map_err(|_| LedgerError::Schema("invalid HMAC key length".into()))?;
        mac.update(&canonical);
        let tag = mac.finalize().into_bytes();
        if tag.len() != 32 {
            return Err(LedgerError::Schema("unexpected HMAC-SHA-256 output length".into()));
        }
        let mut out = [0u8; 32];
        for (dst, src) in out.iter_mut().zip(tag.iter()) {
            *dst = *src;
        }
        Ok(Pseudonym(out))
    }

    /// Convenience helper: canonicalises `identity` as a JSON string (`CValue::Str`) via RFC
    /// 8785 and computes its per-tenant HMAC-SHA-256 pseudonym.
    pub fn pseudonymise_str(&self, identity: &str) -> Result<Pseudonym, LedgerError> {
        self.pseudonymise(&CValue::Str(identity.to_string()))
    }

    /// Constant-time check that `pseudonym` is the HMAC-SHA-256 pseudonym of `identity` under
    /// this tenant key.
    pub fn verify(&self, identity: &CValue, pseudonym: &Pseudonym) -> Result<bool, LedgerError> {
        let canonical = to_canonical_bytes(identity)?;
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.key.0)
            .map_err(|_| LedgerError::Schema("invalid HMAC key length".into()))?;
        mac.update(&canonical);
        Ok(mac.verify_slice(&pseudonym.0).is_ok())
    }
}

// ------------------------------------------------------------------ untrusted client & decision

/// Self-asserted client metadata (CONSTITUTION C6, `REQ-CORE.JRN.STREAM.LEDGER-003`).
///
/// Always returned wrapped in [`Untrusted`]. Every present field is validated to at most
/// [`MAX_CLIENT_FIELD_BYTES`] (1,024) UTF-8 bytes (rejected on overflow, never truncated),
/// free of forbidden control/bidi characters, and free of raw external identities.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SelfAsserted {
    client_name: Option<String>,
    client_version: Option<String>,
    model_name: Option<String>,
}

impl SelfAsserted {
    /// Constructs validated untrusted self-asserted client metadata with optional `client_name`
    /// and `model_name`. Rejects fields exceeding 1,024 UTF-8 bytes, forbidden display chars,
    /// or raw external identities with `LedgerError::Schema`.
    pub fn try_new(client_name: Option<String>, model_name: Option<String>) -> Result<Untrusted<Self>, LedgerError> {
        SelfAsserted::try_new_with_version(client_name, None, model_name)
    }

    /// Constructs validated untrusted self-asserted client metadata including optional
    /// `client_version`.
    pub fn try_new_with_version(
        client_name: Option<String>,
        client_version: Option<String>,
        model_name: Option<String>,
    ) -> Result<Untrusted<Self>, LedgerError> {
        if let Some(ref s) = client_name {
            json::validate_client_field("client.client_name", s)?;
        }
        if let Some(ref s) = client_version {
            json::validate_client_field("client.client_version", s)?;
        }
        if let Some(ref s) = model_name {
            json::validate_client_field("client.model_name", s)?;
        }
        Ok(Untrusted::new(SelfAsserted { client_name, client_version, model_name }))
    }

    /// Empty self-asserted client metadata wrapped in [`Untrusted`].
    pub fn empty() -> Untrusted<Self> {
        Untrusted::new(SelfAsserted::default())
    }

    /// Self-asserted client name, for display and logging only.
    pub fn client_name(&self) -> Option<&str> {
        self.client_name.as_deref()
    }

    /// Self-asserted client version, for display and logging only.
    pub fn client_version(&self) -> Option<&str> {
        self.client_version.as_deref()
    }

    /// Self-asserted model name, for display and logging only.
    pub fn model_name(&self) -> Option<&str> {
        self.model_name.as_deref()
    }

    pub(crate) fn validate(&self, at: &str) -> Result<(), LedgerError> {
        if let Some(ref s) = self.client_name {
            json::validate_client_field(&format!("{at}.client_name"), s)?;
        }
        if let Some(ref s) = self.client_version {
            json::validate_client_field(&format!("{at}.client_version"), s)?;
        }
        if let Some(ref s) = self.model_name {
            json::validate_client_field(&format!("{at}.model_name"), s)?;
        }
        Ok(())
    }

    pub(crate) fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        if let Some(ref v) = self.client_name {
            o.insert("client_name".to_string(), CValue::Str(v.clone()));
        }
        if let Some(ref v) = self.client_version {
            o.insert("client_version".to_string(), CValue::Str(v.clone()));
        }
        if let Some(ref v) = self.model_name {
            o.insert("model_name".to_string(), CValue::Str(v.clone()));
        }
        CValue::Obj(o)
    }
}

/// Authorisation / gateway decision recorded in an Access Ledger entry (`REQ-001`, `REQ-003`).
///
/// Closed three-variant enum type-isolated from [`Untrusted<SelfAsserted>`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LedgerDecision {
    Allowed,
    Denied,
    RequestFiled,
}

impl LedgerDecision {
    /// Every decision value, in declaration order.
    pub const ALL: &'static [LedgerDecision] =
        &[LedgerDecision::Allowed, LedgerDecision::Denied, LedgerDecision::RequestFiled];

    /// Stable wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            LedgerDecision::Allowed => "allowed",
            LedgerDecision::Denied => "denied",
            LedgerDecision::RequestFiled => "request_filed",
        }
    }

    /// Parses a wire decision string; anything else is `LedgerError::Schema`.
    pub fn parse(s: &str) -> Result<Self, LedgerError> {
        match s {
            "allowed" => Ok(LedgerDecision::Allowed),
            "denied" => Ok(LedgerDecision::Denied),
            "request_filed" => Ok(LedgerDecision::RequestFiled),
            other => Err(LedgerError::Schema(format!("decision: unknown value {other:?}"))),
        }
    }
}

impl fmt::Display for LedgerDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Egress metadata recorded when an Access Ledger entry records an X1 egress event (`REQ-001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressRecord {
    /// SHA-256 digest of the staged artifact sent to `destination`.
    pub artifact: Digest,
    /// Declared destination identifier or endpoint (1..=512 UTF-8 bytes, no raw identity).
    pub destination: String,
}

// ------------------------------------------------------------------ detachable fields & salts

/// A detachable committed field of an Access Ledger entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LedgerField {
    Identity,
    OnBehalfOf,
    Reason,
    Args,
    Result,
}

impl LedgerField {
    /// Every detachable field, in declaration order.
    pub const ALL: &'static [LedgerField] =
        &[LedgerField::Identity, LedgerField::OnBehalfOf, LedgerField::Reason, LedgerField::Args, LedgerField::Result];

    /// Stable wire key in `LedgerPayload`.
    pub const fn as_str(self) -> &'static str {
        match self {
            LedgerField::Identity => "identity",
            LedgerField::OnBehalfOf => "on_behalf_of",
            LedgerField::Reason => "reason",
            LedgerField::Args => "args",
            LedgerField::Result => "result",
        }
    }

    /// Parses a wire key; anything else is `LedgerError::Schema`.
    pub fn parse(s: &str) -> Result<Self, LedgerError> {
        match s {
            "identity" => Ok(LedgerField::Identity),
            "on_behalf_of" => Ok(LedgerField::OnBehalfOf),
            "reason" => Ok(LedgerField::Reason),
            "args" => Ok(LedgerField::Args),
            "result" => Ok(LedgerField::Result),
            other => Err(LedgerError::Schema(format!("ledger_field: unknown value {other:?}"))),
        }
    }
}

impl fmt::Display for LedgerField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where commitment salts for Access Ledger entries come from: fresh OS entropy when
/// recording, or recorded salts on deterministic replay.
pub trait LedgerSaltSource {
    /// Returns the 128-bit commitment salt for `field`.
    fn salt(&mut self, field: LedgerField) -> Result<Salt, LedgerError>;
}

impl LedgerSaltSource for OsSalts {
    fn salt(&mut self, _field: LedgerField) -> Result<Salt, LedgerError> {
        let mut b = [0u8; SALT_BYTES];
        getrandom::getrandom(&mut b).map_err(|_| LedgerError::RngUnavailable)?;
        Ok(Salt(b))
    }
}

/// Recorded salts for deterministic (`D0`) replay of Access Ledger entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordedLedgerSalts(pub BTreeMap<LedgerField, Salt>);

impl LedgerSaltSource for RecordedLedgerSalts {
    fn salt(&mut self, field: LedgerField) -> Result<Salt, LedgerError> {
        self.0.get(&field).copied().ok_or(LedgerError::MissingSalt(field))
    }
}

// ------------------------------------------------------------------ draft, entry & payload

/// An Access Ledger entry before sequence assignment, previous-hash linking and hashing.
#[derive(Debug, Clone, PartialEq)]
pub struct LedgerDraft {
    pub branch: String,
    pub logical_parent: Option<Digest>,
    pub time: EntryTime,
    pub principal_kind: PrincipalKind,
    /// Per-tenant HMAC-SHA-256 pseudonym of the acting external principal (REQ-002).
    pub principal_pseudonym: Pseudonym,
    /// Optional per-tenant HMAC-SHA-256 pseudonym of the principal acted on behalf of.
    pub on_behalf_of_pseudonym: Option<Pseudonym>,
    pub ai_assistance: AiAssistance,
    pub manifests: Manifests,
    pub reason: Option<String>,
    pub human_assertion: Option<String>,
    /// Self-asserted untrusted client metadata (C6, REQ-003).
    pub client: Untrusted<SelfAsserted>,
    pub tool: String,
    pub inner_command: String,
    pub args: CValue,
    pub result: CValue,
    pub decision: LedgerDecision,
    pub consent_ref: Option<String>,
    pub approval_ref: Option<String>,
    pub egress: Option<EgressRecord>,
    pub trace_id: String,
    pub linked_entry: Option<Digest>,
}

impl LedgerDraft {
    /// Parses and validates a [`LedgerDraft`] from canonical/parsed JSON, failing with
    /// `LedgerError::Schema` on any invalid pseudonym, raw external identity, or oversize
    /// untrusted client field (`REQ-002`, `REQ-003`, `REQ-006`, `AC-4`, `AC-5`).
    pub fn from_value(v: &CValue) -> Result<Self, LedgerError> {
        json::ledger_draft_from_value(v)
    }
}

/// The hashed header of one Access Ledger entry (`schema/access-ledger-entry.schema.json` v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerEntry {
    pub stream: String,
    pub seq: u64,
    pub prev: Digest,
    pub branch: String,
    pub logical_parent: Option<Digest>,
    pub time: EntryTime,
    pub principal: PrincipalCommit,
    pub ai_assistance: AiAssistance,
    pub manifests: Manifests,
    pub reason_commit: Option<Digest>,
    pub human_assertion: Option<String>,
    pub principal_pseudonym: Pseudonym,
    pub client: Untrusted<SelfAsserted>,
    pub tool: String,
    pub inner_command: String,
    pub args_commit: Digest,
    pub result_commit: Digest,
    pub decision: LedgerDecision,
    pub consent_ref: Option<String>,
    pub approval_ref: Option<String>,
    pub egress: Option<EgressRecord>,
    pub trace_id: String,
    pub linked_entry: Option<Digest>,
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

impl LedgerEntry {
    /// Schema version (`1`).
    pub const fn schema_version(&self) -> u32 {
        LEDGER_SCHEMA_VERSION
    }

    /// Entry kind (`"access_ledger"`).
    pub const fn kind(&self) -> &'static str {
        ACCESS_LEDGER_KIND
    }

    /// Parses and verifies a recorded [`LedgerEntry`] from JSON: validates every schema rule,
    /// recomputes and checks `hash`, and verifies canonical round-trip byte equality.
    pub fn from_value(v: &CValue) -> Result<Self, LedgerError> {
        json::ledger_entry_from_value(v)
    }

    /// The entry as JSON with `hash` omitted: the entry-hash pre-image.
    pub fn unhashed_value(&self) -> CValue {
        let mut principal = obj([("kind", s(self.principal.kind.as_str())), ("commit", dg(&self.principal.commit))]);
        if let Some(c) = &self.principal.on_behalf_of_commit {
            principal.insert("on_behalf_of_commit".into(), dg(c));
        }
        let mut o = obj([
            ("schema_version", CValue::Num(f64::from(LEDGER_SCHEMA_VERSION))),
            ("kind", s(ACCESS_LEDGER_KIND)),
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
            (
                "manifests",
                // Its form knows no state, so a kernel in development is none here.
                CValue::Obj(obj([
                    ("registry", dg(&self.manifests.registry)),
                    ("kernel", dg(&self.manifests.attested_or_none())),
                ])),
            ),
            ("principal_pseudonym", s(&self.principal_pseudonym.to_wire())),
            ("client", self.client.as_untrusted().to_value()),
            ("tool", s(&self.tool)),
            ("inner_command", s(&self.inner_command)),
            ("args_commit", dg(&self.args_commit)),
            ("result_commit", dg(&self.result_commit)),
            ("decision", s(self.decision.as_str())),
            ("trace_id", s(&self.trace_id)),
        ]);
        if let Some(c) = &self.reason_commit {
            o.insert("reason_commit".into(), dg(c));
        }
        if let Some(a) = &self.human_assertion {
            o.insert("human_assertion".into(), s(a));
        }
        if let Some(r) = &self.consent_ref {
            o.insert("consent_ref".into(), s(r));
        }
        if let Some(r) = &self.approval_ref {
            o.insert("approval_ref".into(), s(r));
        }
        if let Some(e) = &self.egress {
            o.insert(
                "egress".into(),
                CValue::Obj(obj([("artifact", dg(&e.artifact)), ("destination", s(&e.destination))])),
            );
        }
        if let Some(l) = &self.linked_entry {
            o.insert("linked_entry".into(), dg(l));
        }
        CValue::Obj(o)
    }

    /// The full entry as JSON, including `hash`.
    pub fn to_value(&self) -> CValue {
        match self.unhashed_value() {
            CValue::Obj(mut o) => {
                o.insert("hash".into(), dg(&self.hash));
                CValue::Obj(o)
            }
            other => other,
        }
    }

    /// SHA-256 over the RFC 8785 canonical JSON of this entry with `hash` omitted.
    pub fn compute_hash(&self) -> Result<Digest, LedgerError> {
        Ok(digest_bytes(&to_canonical_bytes(&self.unhashed_value())?))
    }

    /// Verifies that `self.hash` matches [`LedgerEntry::compute_hash`].
    pub fn verify_hash(&self) -> Result<(), LedgerError> {
        if self.compute_hash()? == self.hash {
            Ok(())
        } else {
            Err(LedgerError::HashMismatch)
        }
    }

    /// Returns the salted commitment recorded for `field`, if present.
    pub fn commitment(&self, field: LedgerField) -> Option<Digest> {
        match field {
            LedgerField::Identity => Some(self.principal.commit),
            LedgerField::OnBehalfOf => self.principal.on_behalf_of_commit,
            LedgerField::Reason => self.reason_commit,
            LedgerField::Args => Some(self.args_commit),
            LedgerField::Result => Some(self.result_commit),
        }
    }
}

/// Detachable payload of an Access Ledger entry: each committed field with its salt.
///
/// `Identity` and optional `OnBehalfOf` store ONLY the `hmac-sha256:` pseudonym wire strings,
/// never raw external identities (`REQ-002`, `REQ-006`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LedgerPayload {
    pub salts: BTreeMap<LedgerField, Salt>,
    pub values: BTreeMap<LedgerField, CValue>,
}

impl LedgerPayload {
    /// Serialises to canonicalisable JSON: `{"salts": {field: hex}, field: value, ...}`.
    pub fn to_value(&self) -> CValue {
        let mut o: BTreeMap<String, CValue> =
            self.values.iter().map(|(f, v)| (f.as_str().to_string(), v.clone())).collect();
        let salts = self.salts.iter().map(|(f, salt)| (f.as_str().to_string(), CValue::Str(salt.to_hex()))).collect();
        o.insert("salts".into(), CValue::Obj(salts));
        CValue::Obj(o)
    }

    /// Extracts the recorded salts for deterministic replay.
    pub fn recorded_salts(&self) -> RecordedLedgerSalts {
        RecordedLedgerSalts(self.salts.clone())
    }
}

/// A built Access Ledger entry together with its detachable payload.
#[derive(Debug, Clone, PartialEq)]
pub struct BuiltLedgerEntry {
    pub entry: LedgerEntry,
    pub payload: LedgerPayload,
}

/// Builds an Access Ledger entry from `draft`: validates every field (including UTF-8 byte
/// bounds, forbidden display characters and raw external identity rejection), commits
/// detachable fields with `salts` (storing pseudonyms only for identities), hashes the
/// canonical header, and verifies it against `schema/access-ledger-entry.schema.json`.
pub fn build_ledger(
    draft: &LedgerDraft,
    seq: u64,
    prev: Digest,
    salts: &mut dyn LedgerSaltSource,
) -> Result<BuiltLedgerEntry, LedgerError> {
    if seq < FIRST_SEQ {
        return Err(LedgerError::Schema("ledger.seq: sequences start at 1".into()));
    }
    json::validate_branch("ledger.branch", &draft.branch)?;
    if draft.logical_parent == Some(TOMBSTONE) {
        return Err(LedgerError::Schema("ledger.logical_parent: use null, not the zero digest".into()));
    }
    json::validate_utc("ledger.time.utc", &draft.time.utc)?;
    json::validate_bounded_text("ledger.time.sync", &draft.time.sync, MAX_TEXT_BYTES)?;
    if let Some(ref reason) = draft.reason {
        json::validate_reason_text(reason)?;
    }
    if let Some(ref assertion) = draft.human_assertion {
        json::validate_bounded_text("ledger.human_assertion", assertion, MAX_TEXT_BYTES)?;
    }
    draft.client.as_untrusted().validate("ledger.client")?;
    json::validate_tool("ledger.tool", &draft.tool)?;
    json::validate_command_ref("ledger.inner_command", &draft.inner_command)?;
    json::validate_ledger_payload_value("ledger.args", &draft.args)?;
    json::validate_ledger_payload_value("ledger.result", &draft.result)?;
    if let Some(ref r) = draft.consent_ref {
        json::validate_bounded_text("ledger.consent_ref", r, MAX_REF_BYTES)?;
    }
    if let Some(ref r) = draft.approval_ref {
        json::validate_bounded_text("ledger.approval_ref", r, MAX_REF_BYTES)?;
    }
    if let Some(ref e) = draft.egress {
        json::validate_bounded_text("ledger.egress.destination", &e.destination, MAX_DESTINATION_BYTES)?;
    }
    json::validate_trace_id("ledger.trace_id", &draft.trace_id)?;
    if draft.linked_entry == Some(TOMBSTONE) {
        return Err(LedgerError::Schema("ledger.linked_entry: must not be the zero digest".into()));
    }

    let mut payload = LedgerPayload::default();
    let mut commit = |field: LedgerField, value: CValue| -> Result<Digest, LedgerError> {
        let salt = salts.salt(field)?;
        let c = commitment(&salt, &value)?;
        payload.salts.insert(field, salt);
        payload.values.insert(field, value);
        Ok(c)
    };

    let principal = PrincipalCommit {
        kind: draft.principal_kind,
        commit: commit(LedgerField::Identity, CValue::Str(draft.principal_pseudonym.to_wire()))?,
        on_behalf_of_commit: match draft.on_behalf_of_pseudonym {
            Some(p) => Some(commit(LedgerField::OnBehalfOf, CValue::Str(p.to_wire()))?),
            None => None,
        },
    };
    let reason_commit = match &draft.reason {
        Some(r) => Some(commit(LedgerField::Reason, CValue::Str(r.clone()))?),
        None => None,
    };
    let args_commit = commit(LedgerField::Args, draft.args.clone())?;
    let result_commit = commit(LedgerField::Result, draft.result.clone())?;

    let mut entry = LedgerEntry {
        stream: ACCESS_LEDGER_STREAM.to_string(),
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
        principal_pseudonym: draft.principal_pseudonym,
        client: draft.client.clone(),
        tool: draft.tool.clone(),
        inner_command: draft.inner_command.clone(),
        args_commit,
        result_commit,
        decision: draft.decision,
        consent_ref: draft.consent_ref.clone(),
        approval_ref: draft.approval_ref.clone(),
        egress: draft.egress.clone(),
        trace_id: draft.trace_id.clone(),
        linked_entry: draft.linked_entry,
        hash: TOMBSTONE,
    };
    entry.hash = entry.compute_hash()?;
    validate_ledger_entry_value(&entry.to_value())?;
    Ok(BuiltLedgerEntry { entry, payload })
}

/// Checks one detachable field of a [`LedgerEntry`] against its salted header commitment.
pub fn verify_ledger_commitment(
    entry: &LedgerEntry,
    field: LedgerField,
    salt: Option<&Salt>,
    value: Option<&CValue>,
) -> Result<(), CommitError> {
    let want = entry.commitment(field).ok_or(CommitError::NotCommitted)?;
    let (Some(salt), Some(value)) = (salt, value) else {
        return Err(CommitError::PayloadMissing);
    };
    match commitment(salt, value) {
        Ok(got) if got == want => Ok(()),
        Ok(_) => Err(CommitError::Mismatch),
        Err(_) => Err(CommitError::NonFiniteNumber),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{GENESIS_PREV, NO_KERNEL_MANIFEST};

    #[test]
    fn pseudonymiser_determinism_and_key_bounds() {
        assert_eq!(TenantKey::from_bytes(vec![0u8; 31]).err().map(|e| e.code()), Some("schema"));
        assert_eq!(TenantKey::from_bytes(vec![0u8; MAX_TENANT_KEY_BYTES + 1]).err().map(|e| e.code()), Some("schema"));
        let key_res = TenantKey::from_bytes(vec![0x11; MIN_TENANT_KEY_BYTES]);
        assert!(key_res.is_ok());
        let Ok(key_a) = key_res else {
            return;
        };
        assert_eq!(format!("{key_a:?}"), "TenantKey([REDACTED])");
        let p_a = Pseudonymiser::new(key_a);
        let id1_res = p_a.pseudonymise_str("alice@example.com");
        assert!(id1_res.is_ok());
        let Ok(id1) = id1_res else {
            return;
        };
        let id2_res = p_a.pseudonymise(&CValue::Str("alice@example.com".into()));
        assert!(id2_res.is_ok());
        let Ok(id2) = id2_res else {
            return;
        };
        assert_eq!(id1, id2);
        assert!(id1.to_wire().starts_with(PSEUDONYM_PREFIX));
        assert_eq!(id1.to_wire().len(), PSEUDONYM_PREFIX.len() + 64);
        assert_eq!(p_a.verify(&CValue::Str("alice@example.com".into()), &id1), Ok(true));
        assert_eq!(p_a.verify(&CValue::Str("bob@example.com".into()), &id1), Ok(false));
    }

    #[test]
    fn storage_free_build_and_reject_guards() {
        let key_res = TenantKey::from_bytes(vec![0x22; MIN_TENANT_KEY_BYTES]);
        assert!(key_res.is_ok());
        let Ok(key) = key_res else {
            return;
        };
        let p = Pseudonymiser::new(key);
        let pseudo_res = p.pseudonymise_str("alice@example.com");
        assert!(pseudo_res.is_ok());
        let Ok(pseudo) = pseudo_res else {
            return;
        };
        assert_eq!(Pseudonym::parse("alice@example.com").err().map(|e| e.code()), Some("schema"));
        assert_eq!(SelfAsserted::try_new(Some("a".repeat(2000)), None).err().map(|e| e.code()), Some("schema"));
        assert_eq!(SelfAsserted::try_new(Some("中".repeat(500)), None).err().map(|e| e.code()), Some("schema"));
        let client_res = SelfAsserted::try_new(Some("a".repeat(MAX_CLIENT_FIELD_BYTES)), Some("model-1".into()));
        assert!(client_res.is_ok());
        let Ok(client) = client_res else {
            return;
        };
        let draft = LedgerDraft {
            branch: "main".into(),
            logical_parent: None,
            time: EntryTime { utc: "2026-12-14T12:00:00Z".into(), mono_ns: 42, sync: "ntp".into() },
            principal_kind: PrincipalKind::Script,
            principal_pseudonym: pseudo,
            on_behalf_of_pseudonym: None,
            ai_assistance: AiAssistance::None,
            manifests: Manifests { registry: digest_bytes(b"reg"), kernel: NO_KERNEL_MANIFEST, kernel_state: None },
            reason: None,
            human_assertion: None,
            client,
            tool: "journal_list_entries".into(),
            inner_command: "journal.list_entries@1".into(),
            args: CValue::Obj(BTreeMap::new()),
            result: CValue::Obj(BTreeMap::new()),
            decision: LedgerDecision::Allowed,
            consent_ref: None,
            approval_ref: None,
            egress: None,
            trace_id: "trace-0001".into(),
            linked_entry: None,
        };
        let mut salts = OsSalts;
        let built = build_ledger(&draft, 1, GENESIS_PREV, &mut salts);
        assert!(built.is_ok());
        if let Ok(built) = built {
            assert_eq!(verify_ledger_entry_value(&built.entry.to_value()), Ok(built.entry.hash));
            assert_eq!(LedgerEntry::from_value(&built.entry.to_value()), Ok(built.entry));
        }

        // Depth boundary (storage-free): 127 nested containers succeed, 128 fail with `schema`.
        let mut arr_127 = CValue::Num(1.0);
        for _ in 0..MAX_LEDGER_VALUE_DEPTH {
            arr_127 = CValue::Arr(vec![arr_127]);
        }
        assert_eq!(validate_ledger_payload_value("args", &arr_127), Ok(()));
        let arr_128 = CValue::Arr(vec![arr_127]);
        assert_eq!(validate_ledger_payload_value("args", &arr_128).err().map(|e| e.code()), Some("schema"));

        let mut obj_127 = CValue::Num(1.0);
        for _ in 0..MAX_LEDGER_VALUE_DEPTH {
            obj_127 = CValue::Obj(BTreeMap::from([("k".into(), obj_127)]));
        }
        assert_eq!(validate_ledger_payload_value("result", &obj_127), Ok(()));
        let obj_128 = CValue::Obj(BTreeMap::from([("k".into(), obj_127)]));
        assert_eq!(validate_ledger_payload_value("result", &obj_128).err().map(|e| e.code()), Some("schema"));

        // Raw identity evasions caught in storage-free mode.
        for bad in [
            "\"alice\"@example.com",
            "alice'@example.com",
            "alice@[192.0.2.1]",
            "a@b.c.d",
            "trace-mailto:alice",
            "email = alice",
            "//alice:secret@internal-host/api",
        ] {
            assert_eq!(SelfAsserted::try_new(Some(bad.into()), None).err().map(|e| e.code()), Some("schema"), "{bad}");
        }
    }
}
