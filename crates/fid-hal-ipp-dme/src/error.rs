//! Error taxonomy and I++ DME 4-digit wire error code mapping for `fid-hal-ipp-dme`.

use std::fmt;

/// Every refusal of the I++ DME parser, H1 motion gate, CMM state machine, or package exporter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IppError {
    /// Raw ASCII command line exceeded [`crate::MAX_LINE_BYTES`].
    LineTooLong { bytes: usize, max: usize },
    /// Command line contained non-printable ASCII or control characters.
    InvalidCharacter,
    /// Invalid or non-monotonic 5-digit I++ DME command tag.
    BadTag { reason: &'static str },
    /// Malformed I++ DME command syntax or mismatched parentheses.
    Syntax { detail: String },
    /// Unrecognized I++ DME command verb.
    UnknownCommand { name: String },
    /// Non-finite, missing, or out-of-range numeric/string command argument.
    InvalidArgument { field: &'static str, detail: String },
    /// Command is illegal in the current CMM session state (e.g. motion before `Home`).
    StateViolation { state: &'static str, detail: &'static str },
    /// Physical motion or probing command rejected by the mandatory `H1` human motion gate.
    MotionGateDenied { reason: &'static str },
    /// Commanded position or scan lies outside the declared CMM working envelope.
    EnvelopeExceeded { detail: String },
    /// Swept motion trajectory intersects a declared fixture/machine keep-out collision zone.
    CollisionDetected { zone_id: String },
    /// Requested stylus/tip is unknown or lacks valid qualification (`fid_hal_idl::select_tip`).
    TipNotQualified { tip_id: String },
    /// Virtual tactile probe ray failed to intersect any target surface within search range.
    TargetMiss { detail: &'static str },
    /// Underlying `fid-hal-idl` validation or `fid-pkg` packaging failure.
    PackageError { detail: String },
}

impl IppError {
    /// Stable machine-readable snake_case code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::LineTooLong { .. } => "line_too_long",
            Self::InvalidCharacter => "invalid_character",
            Self::BadTag { .. } => "bad_tag",
            Self::Syntax { .. } => "syntax",
            Self::UnknownCommand { .. } => "unknown_command",
            Self::InvalidArgument { .. } => "invalid_argument",
            Self::StateViolation { .. } => "state_violation",
            Self::MotionGateDenied { .. } => "motion_gate_denied",
            Self::EnvelopeExceeded { .. } => "envelope_exceeded",
            Self::CollisionDetected { .. } => "collision_detected",
            Self::TipNotQualified { .. } => "tip_not_qualified",
            Self::TargetMiss { .. } => "target_miss",
            Self::PackageError { .. } => "package_error",
        }
    }

    /// Standard 4-digit I++ DME error code (`! Error(severity, code, text)`).
    pub const fn ipp_code(&self) -> u16 {
        match self {
            Self::LineTooLong { .. } | Self::InvalidCharacter | Self::BadTag { .. } | Self::Syntax { .. } => 1,
            Self::UnknownCommand { .. } => 2,
            Self::InvalidArgument { .. } => 3,
            Self::StateViolation { .. } => 506,
            Self::EnvelopeExceeded { .. } => 513,
            Self::MotionGateDenied { .. } | Self::CollisionDetected { .. } => 514,
            Self::TipNotQualified { .. } => 1005,
            Self::TargetMiss { .. } => 1502,
            Self::PackageError { .. } => 9001,
        }
    }

    /// I++ DME severity level (`0` = warning, `1` = recoverable error, `2` = critical/fault).
    pub const fn ipp_severity(&self) -> u8 {
        match self {
            Self::CollisionDetected { .. } => 2,
            Self::MotionGateDenied { .. }
            | Self::EnvelopeExceeded { .. }
            | Self::StateViolation { .. }
            | Self::TipNotQualified { .. }
            | Self::TargetMiss { .. } => 1,
            _ => 1,
        }
    }
}

impl fmt::Display for IppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LineTooLong { bytes, max } => write!(f, "line_too_long: {bytes} > {max}"),
            Self::InvalidCharacter => f.write_str("invalid_character: non-printable ASCII in command line"),
            Self::BadTag { reason } => write!(f, "bad_tag: {reason}"),
            Self::Syntax { detail } => write!(f, "syntax: {detail}"),
            Self::UnknownCommand { name } => write!(f, "unknown_command: {name}"),
            Self::InvalidArgument { field, detail } => write!(f, "invalid_argument({field}): {detail}"),
            Self::StateViolation { state, detail } => write!(f, "state_violation({state}): {detail}"),
            Self::MotionGateDenied { reason } => write!(f, "motion_gate_denied: {reason}"),
            Self::EnvelopeExceeded { detail } => write!(f, "envelope_exceeded: {detail}"),
            Self::CollisionDetected { zone_id } => write!(f, "collision_detected: {zone_id}"),
            Self::TipNotQualified { tip_id } => write!(f, "tip_not_qualified: {tip_id}"),
            Self::TargetMiss { detail } => write!(f, "target_miss: {detail}"),
            Self::PackageError { detail } => write!(f, "package_error: {detail}"),
        }
    }
}

impl std::error::Error for IppError {}
