//! Typed errors for `fid-spike-gpui` (`VIZ.SHELL.SPKGPUI`).

use std::fmt;

/// Typed error surface for the GPUI toolkit gate spike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuiSpikeError {
    /// No GPU or software `wgpu` adapter was available.
    NoAdapter(String),
    /// Viewport surface configuration, dimensions, or `fid-render` frame-graph mismatch.
    SurfaceMismatch(String),
    /// Required AccessKit role, hierarchy, label, focusability, or state was missing.
    A11yMissingRole(String),
    /// Perceptual, layout, CVD, or `fid-northstar audit-ui` invariant violation.
    PerceptualViolation(String),
    /// Fixture parsing, validation, or design-token resolution failure.
    Fixture(String),
    /// Filesystem or artifact serialization I/O failure.
    Io(String),
}

impl fmt::Display for GpuiSpikeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter(msg) => write!(f, "no adapter: {msg}"),
            Self::SurfaceMismatch(msg) => write!(f, "surface mismatch: {msg}"),
            Self::A11yMissingRole(msg) => write!(f, "a11y missing role: {msg}"),
            Self::PerceptualViolation(msg) => write!(f, "perceptual violation: {msg}"),
            Self::Fixture(msg) => write!(f, "fixture error: {msg}"),
            Self::Io(msg) => write!(f, "io error: {msg}"),
        }
    }
}

impl std::error::Error for GpuiSpikeError {}

impl From<std::io::Error> for GpuiSpikeError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<fid_canon::CanonError> for GpuiSpikeError {
    fn from(err: fid_canon::CanonError) -> Self {
        Self::Fixture(format!("canonical json error: {err}"))
    }
}
