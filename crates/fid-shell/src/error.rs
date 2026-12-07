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

/// Typed errors returned by [`crate::theme::tokens`] and [`crate::theme::logo`]
/// (`VIZ.SHELL.THEME.TOKENS` Design §Errors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeTokenError {
    /// Design-system token package is missing, unreadable, malformed, or uses an unsupported format.
    PackageInvalid { path: String, detail: String },
    /// Token alias failed to resolve to a concrete primitive in a theme (missing target, cycle, or depth limit).
    UnresolvedAlias { theme: String, token: String, alias: String },
    /// White-label skin attempted to modify a non-brand, status, tolerance, or data-palette token.
    /// `tokens` is strictly sorted and deduplicated, naming every offending token.
    SkinRejected { tokens: Vec<String>, detail: String },
    /// Logo asset exceeded the 1 MiB (`MAX_LOGO_BYTES`) limit (`REQ-VIZ.SHELL.THEME.TOKENS-005`).
    AssetTooLarge { asset: String, bytes: usize, limit: usize },
    /// Logo asset was malformed, corrupt, hostile, or escaped path containment.
    InvalidAsset { asset: String, detail: String },
    /// Theme setting value or bus settings exchange failed.
    SettingError(String),
}

impl ThemeTokenError {
    /// Stable machine-readable error code (`VIZ.SHELL.THEME.TOKENS`).
    pub const fn code(&self) -> &'static str {
        match self {
            Self::PackageInvalid { .. } => "PackageInvalid",
            Self::UnresolvedAlias { .. } => "UnresolvedAlias",
            Self::SkinRejected { .. } => "SkinRejected",
            Self::AssetTooLarge { .. } => "AssetTooLarge",
            Self::InvalidAsset { .. } => "InvalidAsset",
            Self::SettingError(_) => "SettingError",
        }
    }
}

impl fmt::Display for ThemeTokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PackageInvalid { path, detail } => {
                write!(f, "PackageInvalid ({path}): {detail}")
            }
            Self::UnresolvedAlias { theme, token, alias } => {
                write!(f, "UnresolvedAlias (theme={theme}, token={token}): {alias}")
            }
            Self::SkinRejected { tokens, detail } => {
                write!(f, "SkinRejected [{}]: {detail}", tokens.join(", "))
            }
            Self::AssetTooLarge { asset, bytes, limit } => {
                write!(f, "AssetTooLarge ({asset}): {bytes} bytes exceeds limit {limit}")
            }
            Self::InvalidAsset { asset, detail } => {
                write!(f, "InvalidAsset ({asset}): {detail}")
            }
            Self::SettingError(msg) => write!(f, "SettingError: {msg}"),
        }
    }
}

impl std::error::Error for ThemeTokenError {}

/// Top-level typed error for shell operations, viewport hosting, theme tokens, bus queries, and artifact export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellError {
    /// Dock or panel registration failure.
    Dock(DockError),
    /// Theme token package, alias resolution, skin validation, logo decoding, or setting failure.
    Theme(ThemeTokenError),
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
            Self::Theme(e) => e.code(),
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
            Self::Theme(e) => write!(f, "{e}"),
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

impl From<ThemeTokenError> for ShellError {
    fn from(value: ThemeTokenError) -> Self {
        Self::Theme(value)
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
