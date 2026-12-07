//! Typed errors for `fid-shell` (`DockError`, `ShellError`) with stable machine-readable codes.

use crate::panel::PanelId;
use std::fmt;

/// Typed errors returned by [`crate::dock::host::PanelHost`] and [`crate::dock::host::DockHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockError {
    /// `REQ-VIZ.SHELL.DOCK.HOST-002` / `AC-2`: second registration of an existing [`PanelId`].
    DuplicatePanel(PanelId),
    /// Operation named a panel ID not registered in this host.
    UnknownPanel(PanelId),
    /// `REQ-VIZ.SHELL.DOCK.HOST-003`: closing the final open viewport panel is refused.
    LastViewport,
    /// `PanelId` violated `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$` or exceeded 128 bytes.
    InvalidPanelId(String),
    /// `MessageId` or owning crate name failed validation.
    InvalidIdentifier(String),
    /// Invalid split ratio (outside `1..=9999` bps), self-split/self-tab, or invalid dock state.
    InvalidDockOperation(String),
    /// Invalid floating/secondary window geometry (e.g. zero width or height).
    InvalidWindowGeometry(String),
}

impl DockError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::DuplicatePanel(_) => "DuplicatePanel",
            Self::UnknownPanel(_) => "UnknownPanel",
            Self::LastViewport => "LastViewport",
            Self::InvalidPanelId(_) => "InvalidPanelId",
            Self::InvalidIdentifier(_) => "InvalidIdentifier",
            Self::InvalidDockOperation(_) => "InvalidDockOperation",
            Self::InvalidWindowGeometry(_) => "InvalidWindowGeometry",
        }
    }
}

impl fmt::Display for DockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicatePanel(id) => write!(f, "DuplicatePanel: panel {id} is already registered"),
            Self::UnknownPanel(id) => write!(f, "UnknownPanel: panel {id} is not registered"),
            Self::LastViewport => f.write_str("LastViewport: cannot close the last open viewport panel"),
            Self::InvalidPanelId(msg) => write!(f, "InvalidPanelId: {msg}"),
            Self::InvalidIdentifier(msg) => write!(f, "InvalidIdentifier: {msg}"),
            Self::InvalidDockOperation(msg) => write!(f, "InvalidDockOperation: {msg}"),
            Self::InvalidWindowGeometry(msg) => write!(f, "InvalidWindowGeometry: {msg}"),
        }
    }
}

impl std::error::Error for DockError {}

/// Top-level typed error for shell operations, viewport hosting, bus queries, and artifact export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellError {
    /// Dock or panel registration failure.
    Dock(DockError),
    /// Strict GPU initialization found no `wgpu` adapter.
    NoAdapter(String),
    /// Viewport size, `FrameGraph`, or offscreen target contract violation.
    SurfaceMismatch(String),
    /// `ShellBus::query` refused a non-R0 command or received an unexpected `Committed` reply.
    QueryMutated { command: String, reason: String },
    /// `ContextActionStrip` shortcut outside `1..=5` or unbound slot.
    InvalidActionSlot(u8),
    /// Malformed token, manifest, dependency-graph payload, or canonical JSON data.
    Data(String),
    /// Filesystem I/O failure.
    Io(String),
}

impl ShellError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Dock(e) => e.code(),
            Self::NoAdapter(_) => "NoAdapter",
            Self::SurfaceMismatch(_) => "SurfaceMismatch",
            Self::QueryMutated { .. } => "QueryMutated",
            Self::InvalidActionSlot(_) => "InvalidActionSlot",
            Self::Data(_) => "Data",
            Self::Io(_) => "Io",
        }
    }
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dock(e) => write!(f, "{e}"),
            Self::NoAdapter(msg) => write!(f, "NoAdapter: {msg}"),
            Self::SurfaceMismatch(msg) => write!(f, "SurfaceMismatch: {msg}"),
            Self::QueryMutated { command, reason } => {
                write!(f, "QueryMutated: R0 query {command} refused ({reason})")
            }
            Self::InvalidActionSlot(slot) => {
                write!(f, "InvalidActionSlot: shortcut slot {slot} is invalid or unbound")
            }
            Self::Data(msg) => write!(f, "Data: {msg}"),
            Self::Io(msg) => write!(f, "Io: {msg}"),
        }
    }
}

impl std::error::Error for ShellError {}

impl From<DockError> for ShellError {
    fn from(value: DockError) -> Self {
        Self::Dock(value)
    }
}

impl From<fid_canon::CanonError> for ShellError {
    fn from(value: fid_canon::CanonError) -> Self {
        Self::Data(value.to_string())
    }
}

impl From<std::io::Error> for ShellError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value.to_string())
    }
}
