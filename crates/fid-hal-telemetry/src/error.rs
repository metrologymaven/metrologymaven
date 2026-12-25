//! Closed, C6-safe error model for `fid-hal-telemetry`.

use std::fmt;

use fid_io_reg::UntrustedText;

/// Stable machine-readable errors produced by MTConnect, OPC UA, timestamp, and replay-chain
/// operations. Every untrusted string placed inside an error detail is C6-escaped via
/// [`UntrustedText::as_display`] before formatting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelemetryError {
    /// Hardened XML reader failure (`xml_forbidden_construct`, `malformed`, `limit_exceeded`, ...).
    Xml { code: &'static str, detail: String },
    /// Protocol grammar, state, or structural violation.
    ProtocolViolation { protocol: &'static str, reason: &'static str, detail: String },
    /// Explicit size, count, or allocation budget exceeded.
    BudgetExceeded { reason: &'static str },
    /// Invalid RFC 3339 or Windows FILETIME timestamp.
    InvalidTimestamp { detail: String },
    /// Non-finite or unparseable numeric telemetry value.
    InvalidNumber { field: &'static str, detail: String },
    /// MTConnect or OPC UA unit string outside the known clean-room SI mapping table.
    UnsupportedUnit { unit: String },
    /// Non-monotonic sequence or backdated host clock detected.
    SequenceRegression { prev: u64, got: u64 },
    /// Host clock timestamp regressed below the previous chained entry.
    ClockRegression { prev_ns: i64, got_ns: i64 },
    /// Truncated binary frame or payload.
    TruncatedFrame { expected: usize, actual: usize },
    /// Malformed OPC UA Part 6 binary encoding.
    InvalidWireEncoding { reason: &'static str, offset: usize },
    /// Bounded canonical JSON parsing or encoding failure.
    JsonError { code: &'static str, detail: String },
    /// Hash-chain verification failure at a specific entry index.
    ChainIntegrity { index: usize, reason: &'static str },
    /// `fid-pkg` Result Package build failure.
    PackageError { detail: String },
}

impl TelemetryError {
    /// Stable snake_case machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            TelemetryError::Xml { code, .. } => code,
            TelemetryError::ProtocolViolation { .. } => "protocol_violation",
            TelemetryError::BudgetExceeded { .. } => "budget_exceeded",
            TelemetryError::InvalidTimestamp { .. } => "invalid_timestamp",
            TelemetryError::InvalidNumber { .. } => "invalid_number",
            TelemetryError::UnsupportedUnit { .. } => "unsupported_unit",
            TelemetryError::SequenceRegression { .. } => "sequence_regression",
            TelemetryError::ClockRegression { .. } => "clock_regression",
            TelemetryError::TruncatedFrame { .. } => "truncated_frame",
            TelemetryError::InvalidWireEncoding { .. } => "invalid_wire_encoding",
            TelemetryError::JsonError { code, .. } => code,
            TelemetryError::ChainIntegrity { .. } => "chain_integrity",
            TelemetryError::PackageError { .. } => "package_error",
        }
    }
}

/// Sanitizes untrusted wire/XML text for bounded, C6-safe error diagnostics.
pub(crate) fn sanitize_detail(raw: &str) -> String {
    const MAX_CHARS: usize = 96;
    let mut prefix = String::new();
    let mut truncated = false;
    for (i, ch) in raw.chars().enumerate() {
        if i >= MAX_CHARS {
            truncated = true;
            break;
        }
        prefix.push(ch);
    }
    let mut out = UntrustedText::new(&prefix).as_display().to_string();
    if truncated {
        out.push_str("...");
    }
    out
}

impl fmt::Display for TelemetryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TelemetryError::Xml { code, detail } => write!(f, "xml({code}): {detail}"),
            TelemetryError::ProtocolViolation { protocol, reason, detail } => {
                write!(f, "protocol_violation({protocol}/{reason}): {detail}")
            }
            TelemetryError::BudgetExceeded { reason } => write!(f, "budget_exceeded: {reason}"),
            TelemetryError::InvalidTimestamp { detail } => write!(f, "invalid_timestamp: {detail}"),
            TelemetryError::InvalidNumber { field, detail } => write!(f, "invalid_number({field}): {detail}"),
            TelemetryError::UnsupportedUnit { unit } => write!(f, "unsupported_unit: {unit}"),
            TelemetryError::SequenceRegression { prev, got } => {
                write!(f, "sequence_regression: prev={prev}, got={got}")
            }
            TelemetryError::ClockRegression { prev_ns, got_ns } => {
                write!(f, "clock_regression: prev_ns={prev_ns}, got_ns={got_ns}")
            }
            TelemetryError::TruncatedFrame { expected, actual } => {
                write!(f, "truncated_frame: expected={expected}, actual={actual}")
            }
            TelemetryError::InvalidWireEncoding { reason, offset } => {
                write!(f, "invalid_wire_encoding({reason}) at byte {offset}")
            }
            TelemetryError::JsonError { code, detail } => write!(f, "json({code}): {detail}"),
            TelemetryError::ChainIntegrity { index, reason } => {
                write!(f, "chain_integrity(entry {index}): {reason}")
            }
            TelemetryError::PackageError { detail } => write!(f, "package_error: {detail}"),
        }
    }
}

impl std::error::Error for TelemetryError {}
