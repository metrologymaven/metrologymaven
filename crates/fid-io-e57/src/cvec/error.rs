//! The compressed-vector layer's closed error set (leaf Design, Errors).

use crate::error::PhysError;
use fid_io_reg::LimitKind;
use std::fmt;

/// Errors of the compressed-vector reader and writer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CvecError {
    /// The section, a packet or a decoded value disagrees with the section header or the
    /// prototype (REQ-IO.CLOUD.E57.CVEC-003, REQ-IO.CLOUD.E57.CVEC-004).
    Malformed {
        /// Physical offset of the compressed-vector section (the XML `fileOffset`).
        offset: u64,
        /// Index of the packet in section order (data, index and empty packets counted alike,
        /// from 0), when one packet is at fault.
        packet: Option<u64>,
        /// Index of the prototype field, when one field is at fault.
        field: Option<usize>,
        /// Index of the record in the section, when one record is at fault.
        record: Option<u64>,
        /// Static reason code (see the module documentation for the list).
        reason: &'static str,
    },
    /// The decoder's buffers would exceed the configured budget (REQ-IO.CLOUD.E57.CVEC-006).
    LimitExceeded {
        /// Which limit (always [`LimitKind::Alloc`] here).
        limit: LimitKind,
        /// The configured budget in bytes.
        value: u64,
        /// The bytes the prototype needs.
        required: u64,
    },
    /// The caller's input to the writer (or to a column constructor) is invalid.
    InvalidInput {
        /// Index of the field, when one field is at fault.
        field: Option<usize>,
        /// Index of the record in the section, when one record is at fault.
        record: Option<u64>,
        /// Static reason code.
        reason: &'static str,
    },
    /// The physical layer failed (page checksum, truncation, I/O).
    Phys(PhysError),
}

impl CvecError {
    /// The stable snake_case code (the physical layer's own code for [`CvecError::Phys`]).
    pub fn code(&self) -> &'static str {
        match self {
            CvecError::Malformed { .. } => "malformed",
            CvecError::LimitExceeded { .. } => "limit_exceeded",
            CvecError::InvalidInput { .. } => "invalid_input",
            CvecError::Phys(e) => e.code(),
        }
    }

    /// The reason code of a `malformed` or `invalid_input` error.
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            CvecError::Malformed { reason, .. } | CvecError::InvalidInput { reason, .. } => Some(reason),
            _ => None,
        }
    }
}

impl From<PhysError> for CvecError {
    fn from(e: PhysError) -> Self {
        CvecError::Phys(e)
    }
}

fn opt<T: fmt::Display>(f: &mut fmt::Formatter<'_>, name: &str, v: &Option<T>) -> fmt::Result {
    match v {
        Some(v) => write!(f, " {name} {v}"),
        None => Ok(()),
    }
}

impl fmt::Display for CvecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CvecError::Malformed { offset, packet, field, record, reason } => {
                write!(f, "malformed: {reason} in compressed-vector section at byte {offset}")?;
                opt(f, "packet", packet)?;
                opt(f, "field", field)?;
                opt(f, "record", record)
            }
            CvecError::LimitExceeded { limit, value, required } => {
                write!(f, "limit_exceeded: {limit} limit {value} {} (needs {required})", limit.unit())
            }
            CvecError::InvalidInput { field, record, reason } => {
                write!(f, "invalid_input: {reason}")?;
                opt(f, "field", field)?;
                opt(f, "record", record)
            }
            CvecError::Phys(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for CvecError {}
