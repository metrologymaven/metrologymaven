//! Wall and material thickness of Metrology Maven (spec node `SCAN.THK`). Pure Rust, `f64` metres
//! and radians, no I/O, no `unsafe`; kernel layer, KNP-1 (no FMA, no std `HashMap`, functions only
//! through `fid-num`). Every value of record is computed on the CPU, class D0.
//!
//! - [`field`]: the [`ThicknessField`] every method writes and its statistics (`SCAN.THK.TFIELD`);
//! - [`wall`]: the surface both wall methods read;
//! - [`ray`]: distance along the inward normal to the opposite surface (`SCAN.THK.RAY`);
//! - [`sphere`]: diameter of the largest inscribed ball at a point (`SCAN.THK.SPHERE`);
//! - [`material`]: a deviation field against the nominal opposite side, turned into thickness
//!   (`SCAN.THK.MAT`).

pub mod field;
pub mod material;
pub mod ray;
pub mod sphere;
pub mod wall;

pub use field::{stats, Definition, Limits, RegionStats, ThicknessField, ThicknessFieldBuilder, ThicknessProvenance};
pub use wall::{Cancel, SurfaceView, WallParams};

/// Failures of this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThkError {
    /// A thickness that is negative, NaN or infinite, or an index out of range or left unset.
    BadValue {
        index: u64,
    },
    /// The limits are not finite or the lower one is above the upper one.
    BadLimits,
    BadParameter(&'static str),
    /// The source has no normals.
    NoNormals,
    /// A region mask has another length than the field.
    BadRegion,
    /// The surface cannot be indexed or queried.
    Surface(&'static str),
    Cancelled,
}

impl ThkError {
    pub fn code(&self) -> &'static str {
        match self {
            ThkError::BadValue { .. } => "scan.thk.bad_value",
            ThkError::BadLimits => "scan.thk.bad_limits",
            ThkError::BadParameter(_) => "scan.thk.bad_parameter",
            ThkError::NoNormals => "scan.thk.no_normals",
            ThkError::BadRegion => "geo.selection.stale",
            ThkError::Surface(_) => "scan.thk.bad_surface",
            ThkError::Cancelled => "scan.thk.cancelled",
        }
    }
}

impl std::fmt::Display for ThkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThkError::BadValue { index } => write!(f, "{}: point {index}", self.code()),
            ThkError::BadParameter(name) => write!(f, "{}: {name}", self.code()),
            ThkError::Surface(what) => write!(f, "{}: {what}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}
impl std::error::Error for ThkError {}
