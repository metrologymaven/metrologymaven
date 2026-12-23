//! The typed errors of the deviation field (spec node `SCAN.CMP.DEV.FIELD`) and of the
//! deviation primitive (`SCAN.CMP.DEV.PRIM`). Errors are values; nothing in this crate panics
//! (CONSTITUTION §8).

use core::fmt;

use fid_geo_dist::{BodyError, DistError, IncidError, SignError, Unanswered};
use fid_geo_frame::GeoError;

/// What is wrong with the index named by [`FieldError::Incomplete`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncompleteKind {
    /// The index was never set.
    Unset,
    /// The index was set more than once.
    SetTwice,
}

/// Every error the field builder, the provenance check or the statistics can return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldError {
    /// `finish()` found an index that is unset or was set more than once; `index` is the
    /// lowest such index (REQ-SCAN.CMP.DEV.FIELD-003). Code `scan.cmp.field_incomplete`.
    Incomplete { index: u64, kind: IncompleteKind },
    /// A `VALID` value is NaN or infinite (`index` is the point), or a statistic overflowed
    /// to infinity (`index` is `None`). Code `scan.cmp.non_finite`.
    NonFinite { index: Option<u64> },
    /// `set` was called with an index not below the point count. Code
    /// `scan.cmp.field_index_out_of_range`.
    IndexOutOfRange { index: u64, len: u64 },
    /// A provenance parameter is out of its domain: `max_distance_m` not finite or not
    /// positive, `max_angle_rad` not in `[0, PI]`, or an empty `alignment_id` or
    /// `kernel_version`. Code `scan.cmp.invalid_parameter` (shared with SCAN.CMP.DEV.PRIM).
    InvalidParameter { name: &'static str },
    /// The builder's columns could not be allocated; `needed` is their total size in
    /// bytes (`u64::MAX` if the size overflows). Code `scan.cmp.allocation_failed`.
    AllocationFailed { needed: u64 },
    /// For too many of the compared points the closest point on the nominal was not found
    /// ([`crate::NOT_JUDGED_LIMIT`]); `first` is the lowest such point and `why` its reason. The
    /// comparison ends there, so there can be more than `count`. Code `scan.cmp.not_judged`.
    NotJudged { count: u64, compared: u64, first: u64, why: Unanswered },
}

impl FieldError {
    /// A stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            FieldError::Incomplete { .. } => "scan.cmp.field_incomplete",
            FieldError::NonFinite { .. } => "scan.cmp.non_finite",
            FieldError::IndexOutOfRange { .. } => "scan.cmp.field_index_out_of_range",
            FieldError::InvalidParameter { .. } => "scan.cmp.invalid_parameter",
            FieldError::AllocationFailed { .. } => "scan.cmp.allocation_failed",
            FieldError::NotJudged { .. } => "scan.cmp.not_judged",
        }
    }
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            FieldError::Incomplete { index, kind: IncompleteKind::Unset } => write!(f, "{code}: index {index} unset"),
            FieldError::Incomplete { index, kind: IncompleteKind::SetTwice } => {
                write!(f, "{code}: index {index} set more than once")
            }
            FieldError::NonFinite { index: Some(i) } => write!(f, "{code}: value at index {i} is NaN or infinite"),
            FieldError::NonFinite { index: None } => write!(f, "{code}: statistic overflowed"),
            FieldError::IndexOutOfRange { index, len } => write!(f, "{code}: index {index} not below {len}"),
            FieldError::InvalidParameter { name } => write!(f, "{code}: {name}"),
            FieldError::AllocationFailed { needed } => write!(f, "{code}: {needed} bytes"),
            FieldError::NotJudged { count, compared, first, why } => write!(
                f,
                "{code}: the closest point was not found for at least {count} of {compared} compared points, the first is point {first} ({})",
                why.code()
            ),
        }
    }
}

impl std::error::Error for FieldError {}

/// Why the deviation of one point could not be computed.
#[derive(Debug, Clone, PartialEq)]
pub enum PointError {
    /// The closest point on the mesh (GEO.DIST.MESH).
    Dist(DistError),
    /// The closest point on the CAD faces (GEO.DIST.FACE.BODY).
    Body(BodyError),
    /// The normals at the CAD foot (GEO.DIST.FACE.INCID).
    Incid(IncidError),
    /// The sign (GEO.DIST.SIGN).
    Sign(SignError),
    /// The value overflowed.
    NonFinite,
    /// The answers of the nominal contradict each other (never expected).
    Inconsistent,
}

impl PointError {
    /// The stable code of the underlying error.
    pub fn code(&self) -> &'static str {
        match self {
            PointError::Dist(e) => e.code(),
            PointError::Body(e) => e.code(),
            PointError::Incid(e) => e.code(),
            PointError::Sign(e) => e.code(),
            PointError::NonFinite => "non_finite",
            PointError::Inconsistent => "inconsistent",
        }
    }

    /// Why the search has no answer for the point, where only this point is concerned: it is then not judged.
    /// `None` for an error of the nominal or of the program.
    pub fn of_the_point(&self) -> Option<Unanswered> {
        match self {
            PointError::Body(e) => e.of_the_point(),
            PointError::Incid(e) => e.of_the_point(),
            _ => None,
        }
    }
}

impl fmt::Display for PointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PointError::Dist(e) => write!(f, "{e}"),
            PointError::Body(e) => write!(f, "{e}"),
            PointError::Incid(e) => write!(f, "{e}"),
            PointError::Sign(e) => write!(f, "{e}"),
            PointError::NonFinite => f.write_str("the value overflowed"),
            PointError::Inconsistent => f.write_str("internal invariant failed"),
        }
    }
}

impl std::error::Error for PointError {}

/// Every error of the deviation primitive and its batch form.
#[derive(Debug, Clone, PartialEq)]
pub enum DevError {
    /// A parameter is out of its domain. Code `scan.cmp.invalid_parameter`.
    InvalidParameter { name: &'static str },
    /// The points and the nominal are in different frames. Code `geo.frame.mismatch`.
    FrameMismatch(GeoError),
    /// A coordinate is NaN or infinite. Code `scan.cmp.non_finite`.
    NonFinite { index: u64 },
    /// A coordinate exceeds `2^250` m. Code `scan.cmp.query_out_of_range`.
    QueryOutOfRange { index: u64 },
    /// The normal of the point is not a unit vector. Code `scan.cmp.invalid_normal`.
    InvalidNormal,
    /// The deviation of a point could not be computed; `index` is the lowest such point. Code
    /// `scan.cmp.projection_failed`.
    Point { index: u64, error: PointError },
    /// The cancellation flag was set. Code `scan.cmp.cancelled`.
    Cancelled,
    /// A buffer of `needed` bytes could not be allocated. Code `scan.cmp.allocation_failed`.
    AllocationFailed { needed: u64 },
    /// An error of the field or its provenance; its own code.
    Field(FieldError),
    /// A worker thread or lock failed (never expected). Code `scan.cmp.worker_failed`.
    WorkerFailed,
}

impl DevError {
    pub(crate) fn of_point(index: u64, error: PointError) -> DevError {
        match error {
            PointError::NonFinite => DevError::NonFinite { index },
            error => DevError::Point { index, error },
        }
    }

    /// As [`PointError::of_the_point`].
    pub fn of_the_point(&self) -> Option<Unanswered> {
        if let DevError::Point { error, .. } = self {
            error.of_the_point()
        } else {
            None
        }
    }

    /// A stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            DevError::InvalidParameter { .. } => "scan.cmp.invalid_parameter",
            DevError::FrameMismatch(_) => "geo.frame.mismatch",
            DevError::NonFinite { .. } => "scan.cmp.non_finite",
            DevError::QueryOutOfRange { .. } => "scan.cmp.query_out_of_range",
            DevError::InvalidNormal => "scan.cmp.invalid_normal",
            DevError::Point { .. } => "scan.cmp.projection_failed",
            DevError::Cancelled => "scan.cmp.cancelled",
            DevError::AllocationFailed { .. } => "scan.cmp.allocation_failed",
            DevError::Field(e) => e.code(),
            DevError::WorkerFailed => "scan.cmp.worker_failed",
        }
    }
}

impl fmt::Display for DevError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            DevError::InvalidParameter { name } => write!(f, "{code}: {name}"),
            DevError::FrameMismatch(e) => write!(f, "{code}: {e}"),
            DevError::NonFinite { index } => write!(f, "{code}: point {index} or its value is NaN or infinite"),
            DevError::QueryOutOfRange { index } => write!(f, "{code}: point {index} exceeds 2^250 m"),
            DevError::InvalidNormal => write!(f, "{code}: the normal is not a unit vector"),
            DevError::Point { index, error } => write!(f, "{code}: point {index}: {} ({error})", error.code()),
            DevError::Cancelled | DevError::WorkerFailed => f.write_str(code),
            DevError::AllocationFailed { needed } => write!(f, "{code}: {needed} bytes"),
            DevError::Field(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DevError {}
