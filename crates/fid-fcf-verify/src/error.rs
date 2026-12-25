//! Error taxonomy and deterministic FCF rejection records for `fid-fcf-verify`.

use std::fmt;

use fid_io_reg::UntrustedText;

/// Top-level fail-closed errors returned when the input envelope or options are malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FcfVerifyError {
    /// Raw JSON input exceeded [`crate::MAX_PAYLOAD_BYTES`].
    PayloadTooLarge { bytes: usize, max: usize },
    /// Input is not valid canonical-compatible JSON (syntax, UTF-8, duplicate key, depth/budget).
    InvalidJson { code: &'static str },
    /// Envelope schema, version, dialect, editions, or required fields failed validation.
    SchemaInvalid { field: String, reason: String },
    /// Proposal count exceeded [`crate::MAX_PROPOSALS`].
    TooManyProposals { count: usize, max: usize },
    /// Caller-supplied verification options (e.g. defaults profile) are invalid.
    InvalidOptions { reason: &'static str },
    /// Internal canonical encoding or ProposalBrief validation failure.
    Internal { reason: String },
}

impl FcfVerifyError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            FcfVerifyError::PayloadTooLarge { .. } => "payload_too_large",
            FcfVerifyError::InvalidJson { .. } => "invalid_json",
            FcfVerifyError::SchemaInvalid { .. } => "schema_invalid",
            FcfVerifyError::TooManyProposals { .. } => "too_many_proposals",
            FcfVerifyError::InvalidOptions { .. } => "invalid_options",
            FcfVerifyError::Internal { .. } => "internal",
        }
    }
}

impl fmt::Display for FcfVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FcfVerifyError::PayloadTooLarge { bytes, max } => {
                write!(f, "payload_too_large: {bytes} bytes exceeds limit {max}")
            }
            FcfVerifyError::InvalidJson { code } => write!(f, "invalid_json: {code}"),
            FcfVerifyError::SchemaInvalid { field, reason } => write!(f, "schema_invalid({field}): {reason}"),
            FcfVerifyError::TooManyProposals { count, max } => {
                write!(f, "too_many_proposals: {count} exceeds limit {max}")
            }
            FcfVerifyError::InvalidOptions { reason } => write!(f, "invalid_options: {reason}"),
            FcfVerifyError::Internal { reason } => write!(f, "internal: {reason}"),
        }
    }
}

impl std::error::Error for FcfVerifyError {}

/// Closed taxonomy of per-FCF rejection reasons (zero hallucinated, contradictory, or
/// unresolvable FCFs may ever enter a certified plan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RejectionCode {
    /// Characteristic symbol is not a valid ISO 1101 / ASME Y14.5 geometric tolerance.
    UnknownCharacteristic,
    /// Tolerance value is missing, zero, negative, non-decimal, or carries an invalid unit.
    InvalidToleranceValue,
    /// Tolerance zone shape (`Ø`, `SØ`, planar) is incompatible with the characteristic.
    IncompatibleZoneShape,
    /// Form tolerance illegally references a Datum Reference Frame.
    ForbiddenDrf,
    /// Orientation, location, or runout tolerance is missing a required Datum Reference Frame.
    MissingRequiredDrf,
    /// Datum letter breaks ISO 5459 / ASME Y14.5 naming rules (e.g. `I`, `O`, `Q`, non-alpha).
    InvalidDatumLabel,
    /// Same datum letter appears more than once within the same DRF.
    DuplicateDatumInDrf,
    /// DRF has invalid compartment structure (>3 compartments or invalid compound datum).
    InvalidDatumOrder,
    /// Material-condition modifier (`M`/`L`/`S`) is invalid for the characteristic, FOS flag, or dialect.
    IncompatibleMaterialModifier,
    /// Datum material-boundary or translation modifier is invalid for the datum FOS flag or dialect.
    IncompatibleDatumModifier,
    /// Extra modifier (`CZ`/`U`/`T`/`P`/`F`/`ST`/`I`/`E`) is duplicate, inapplicable, or dialect-mismatched.
    IncompatibleExtraModifier,
    /// Characteristic or construct is prohibited by the declared standard dialect/edition.
    DialectRuleViolation,
    /// Composite (two-tier) FCF violates tightening, eligibility, or datum-refinement rules.
    InvalidCompositeFrame,
    /// 2D drawing bounding box or OCR confidence metadata is non-finite or out of `[0, 1]`.
    InvalidProvenance,
    /// `fid-gps` DMT resolver returned `UNRESOLVED` for `(dialect, characteristic, modifiers, editions)`.
    DmtUnresolved,
    /// `fid-gps` DMT resolver returned `UNSUPPORTED` for the matched DMT row.
    DmtUnsupported,
    /// `fid-gps` DMT resolver returned a hard error (e.g. `ambiguous_resolution` or `unknown_variant`).
    DmtResolveError,
}

impl RejectionCode {
    /// Stable snake_case wire code.
    pub const fn as_str(self) -> &'static str {
        match self {
            RejectionCode::UnknownCharacteristic => "unknown_characteristic",
            RejectionCode::InvalidToleranceValue => "invalid_tolerance_value",
            RejectionCode::IncompatibleZoneShape => "incompatible_zone_shape",
            RejectionCode::ForbiddenDrf => "forbidden_drf",
            RejectionCode::MissingRequiredDrf => "missing_required_drf",
            RejectionCode::InvalidDatumLabel => "invalid_datum_label",
            RejectionCode::DuplicateDatumInDrf => "duplicate_datum_in_drf",
            RejectionCode::InvalidDatumOrder => "invalid_datum_order",
            RejectionCode::IncompatibleMaterialModifier => "incompatible_material_modifier",
            RejectionCode::IncompatibleDatumModifier => "incompatible_datum_modifier",
            RejectionCode::IncompatibleExtraModifier => "incompatible_extra_modifier",
            RejectionCode::DialectRuleViolation => "dialect_rule_violation",
            RejectionCode::InvalidCompositeFrame => "invalid_composite_frame",
            RejectionCode::InvalidProvenance => "invalid_provenance",
            RejectionCode::DmtUnresolved => "dmt_unresolved",
            RejectionCode::DmtUnsupported => "dmt_unsupported",
            RejectionCode::DmtResolveError => "dmt_resolve_error",
        }
    }
}

/// Audit record for one rejected FCF proposal (never silently dropped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectionRecord {
    /// 0-based index in the input `proposals` array.
    pub proposal_index: usize,
    /// Balloon / callout identifier from the drawing (C6 untrusted text).
    pub balloon_id: UntrustedText,
    /// Closed rejection code.
    pub code: RejectionCode,
    /// Clean-room standard clause designator (never pasted standards text).
    pub rule_citation: &'static str,
    /// Deterministic explanation of the violation.
    pub detail: String,
}
