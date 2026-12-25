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

/// Typed errors returned by [`crate::a11y::tree`] (`VIZ.SHELL.A11Y.AXTREE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AxTreeError {
    /// Widget identifier violated `<panel_id>[/<key>...]` grammar or byte/segment bounds.
    InvalidWidgetId(String),
    /// Structured standards reference violated non-prose `{ designator, edition, clause }` grammar (`CONSTITUTION §5`).
    InvalidStandardsRef(String),
    /// Reason code violated `^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$` (`FLOW.DEADEND.CATALOG`).
    InvalidReasonCode(String),
    /// Accessibility role string was unrecognized.
    InvalidRole(String),
    /// Bounds contained non-finite, negative, or out-of-range coordinates.
    InvalidBounds(String),
    /// `REQ-VIZ.SHELL.A11Y.AXTREE-003` / `AC-3`: duplicate widget ID recorded in frame diagnostics.
    DuplicateWidgetId { original: String, assigned: String },
    /// Platform projection node lacked a non-empty accessible name (`AC-4`).
    EmptyAccessibleName { id: String },
    /// Tree node count exceeded `MAX_AX_NODES`.
    MaxNodesExceeded { limit: usize },
    /// Tree nesting depth exceeded `MAX_AX_DEPTH`.
    MaxDepthExceeded { limit: usize },
    /// Referenced widget ID does not exist in the `AxTree`.
    UnknownWidget(String),
    /// Tree contained no root or zero nodes.
    EmptyTree,
    /// Platform projection and inspection projection node sets differed (`REQ-007`, `AC-5`).
    ProjectionParityMismatch(String),
    /// Platform AccessKit update violated structural or AC-4 invariants.
    InvalidPlatformUpdate(String),
    /// Canonical JSON serialization/deserialization failed.
    Serialization(String),
}

impl AxTreeError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidWidgetId(_) => "InvalidWidgetId",
            Self::InvalidStandardsRef(_) => "InvalidStandardsRef",
            Self::InvalidReasonCode(_) => "InvalidReasonCode",
            Self::InvalidRole(_) => "InvalidRole",
            Self::InvalidBounds(_) => "InvalidBounds",
            Self::DuplicateWidgetId { .. } => "DuplicateWidgetId",
            Self::EmptyAccessibleName { .. } => "EmptyAccessibleName",
            Self::MaxNodesExceeded { .. } => "MaxNodesExceeded",
            Self::MaxDepthExceeded { .. } => "MaxDepthExceeded",
            Self::UnknownWidget(_) => "UnknownWidget",
            Self::EmptyTree => "EmptyTree",
            Self::ProjectionParityMismatch(_) => "ProjectionParityMismatch",
            Self::InvalidPlatformUpdate(_) => "InvalidPlatformUpdate",
            Self::Serialization(_) => "Serialization",
        }
    }
}

impl fmt::Display for AxTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWidgetId(msg) => write!(f, "InvalidWidgetId: {msg}"),
            Self::InvalidStandardsRef(msg) => write!(f, "InvalidStandardsRef: {msg}"),
            Self::InvalidReasonCode(msg) => write!(f, "InvalidReasonCode: {msg}"),
            Self::InvalidRole(msg) => write!(f, "InvalidRole: {msg}"),
            Self::InvalidBounds(msg) => write!(f, "InvalidBounds: {msg}"),
            Self::DuplicateWidgetId { original, assigned } => {
                write!(f, "DuplicateWidgetId: {original:?} collided and was reassigned to {assigned:?}")
            }
            Self::EmptyAccessibleName { id } => {
                write!(f, "EmptyAccessibleName: widget {id:?} has an empty accessible name")
            }
            Self::MaxNodesExceeded { limit } => {
                write!(f, "MaxNodesExceeded: accessibility tree exceeded {limit} nodes")
            }
            Self::MaxDepthExceeded { limit } => {
                write!(f, "MaxDepthExceeded: accessibility tree exceeded depth {limit}")
            }
            Self::UnknownWidget(id) => write!(f, "UnknownWidget: widget {id:?} not found in AxTree"),
            Self::EmptyTree => f.write_str("EmptyTree: accessibility tree has no nodes"),
            Self::ProjectionParityMismatch(msg) => write!(f, "ProjectionParityMismatch: {msg}"),
            Self::InvalidPlatformUpdate(msg) => write!(f, "InvalidPlatformUpdate: {msg}"),
            Self::Serialization(msg) => write!(f, "Serialization: {msg}"),
        }
    }
}

impl std::error::Error for AxTreeError {}

/// Typed errors returned by [`crate::theme::l10n`] (`VIZ.SHELL.THEME.L10N`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L10nError {
    /// Language tag violated BCP 47 grammar or length bounds (`2..=35` ASCII bytes).
    InvalidLocaleTag(String),
    /// Localization catalog JSON was missing, symlinked, oversized, malformed, or exceeded limits.
    InvalidCatalog { source: String, detail: String },
    /// Locale number presentation rules broke injectivity or bounds (parity with `I18N.LOCALE`).
    InvalidLocaleRules(&'static str),
    /// Input numeric string was not a canonical kernel decimal or DMS string.
    NotCanonical(String),
    /// Kernel value-of-record string failed canonical format or C6 validation.
    InvalidKernelValue(String),
    /// Input numeric string was ambiguous for the active locale (`REQ-I18N.LOCALE-005`).
    AmbiguousNumber(String),
    /// Input numeric string violated decimal syntax.
    InvalidNumber(String),
    /// Input numeric string exceeded `CORE.BUS.UNIT` byte, significant-digit, or exponent bounds.
    NumberOutOfRange(String),
    /// Script font fallback chain JSON was missing, symlinked, oversized, or malformed.
    InvalidScriptFonts { source: String, detail: String },
    /// `viz.shell.language` setting validation or bus exchange failed.
    SettingError(String),
}

impl L10nError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidLocaleTag(_) => "InvalidLocaleTag",
            Self::InvalidCatalog { .. } => "InvalidCatalog",
            Self::InvalidLocaleRules(_) => "InvalidLocaleRules",
            Self::NotCanonical(_) => "NotCanonical",
            Self::InvalidKernelValue(_) => "InvalidKernelValue",
            Self::AmbiguousNumber(_) => "locale.ambiguous_number",
            Self::InvalidNumber(_) => "locale.invalid_number",
            Self::NumberOutOfRange(_) => "locale.number_out_of_range",
            Self::InvalidScriptFonts { .. } => "InvalidScriptFonts",
            Self::SettingError(_) => "SettingError",
        }
    }
}

impl fmt::Display for L10nError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLocaleTag(msg) => write!(f, "InvalidLocaleTag: {msg}"),
            Self::InvalidCatalog { source, detail } => write!(f, "InvalidCatalog ({source}): {detail}"),
            Self::InvalidLocaleRules(field) => write!(f, "InvalidLocaleRules: {field}"),
            Self::NotCanonical(msg) => write!(f, "NotCanonical: {msg}"),
            Self::InvalidKernelValue(msg) => write!(f, "InvalidKernelValue: {msg}"),
            Self::AmbiguousNumber(msg) => write!(f, "locale.ambiguous_number: {msg}"),
            Self::InvalidNumber(msg) => write!(f, "locale.invalid_number: {msg}"),
            Self::NumberOutOfRange(msg) => write!(f, "locale.number_out_of_range: {msg}"),
            Self::InvalidScriptFonts { source, detail } => write!(f, "InvalidScriptFonts ({source}): {detail}"),
            Self::SettingError(msg) => write!(f, "SettingError: {msg}"),
        }
    }
}

impl std::error::Error for L10nError {}

/// Typed errors returned by [`crate::palette::search`] (`VIZ.SHELL.PALETTE.SEARCH`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteError {
    /// Registry manifest failed canonical RFC 8785, digest, schema, or structural validation.
    ManifestInvalid(String),
    /// Registry manifest or command set exceeded `MAX_MANIFEST_COMMANDS`.
    TooManyCommands { count: usize, limit: usize },
    /// Local recency profile file failed format, size, depth, or CommandId validation.
    InvalidRecency(String),
    /// Requested command ID is not present in the palette's visible command index.
    UnknownCommand(String),
    /// Filesystem I/O failure while reading or saving local palette state (e.g. symlink refusal).
    Io(String),
    /// Canonical JSON serialization failure.
    Serialization(String),
}

impl PaletteError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ManifestInvalid(_) => "ManifestInvalid",
            Self::TooManyCommands { .. } => "TooManyCommands",
            Self::InvalidRecency(_) => "InvalidRecency",
            Self::UnknownCommand(_) => "UnknownCommand",
            Self::Io(_) => "Io",
            Self::Serialization(_) => "Serialization",
        }
    }
}

impl fmt::Display for PaletteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ManifestInvalid(msg) => write!(f, "ManifestInvalid: {msg}"),
            Self::TooManyCommands { count, limit } => {
                write!(f, "TooManyCommands: {count} commands exceeds limit {limit}")
            }
            Self::InvalidRecency(msg) => write!(f, "InvalidRecency: {msg}"),
            Self::UnknownCommand(cmd) => write!(f, "UnknownCommand: {cmd:?} is not visible in the palette"),
            Self::Io(msg) => write!(f, "Io: {msg}"),
            Self::Serialization(msg) => write!(f, "Serialization: {msg}"),
        }
    }
}

impl std::error::Error for PaletteError {}

/// Typed errors returned by [`crate::palette::forms`] (`VIZ.SHELL.PALETTE.FORMS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormError {
    /// Command parameter schema was malformed or violated JSON Schema 2020-12 / `CORE.REG.DEF.SCHEMA` structure.
    InvalidSchema(String),
    /// Schema used a construct unsupported by the form generator (`REQ-VIZ.SHELL.PALETTE.FORMS-003`).
    UnsupportedConstruct { pointer: String, construct: String, reason: String },
    /// Submitted or selected unit did not belong to the field's declared `x-quantity` kind (`REQ-001`, `AC-4`).
    UnitKindMismatch { path: String, quantity_kind: String, unit: String, allowed_units: Vec<String> },
    /// Schema exceeded `MAX_SCHEMA_BYTES` (`1 MiB`).
    SchemaTooLarge { bytes: usize, limit: usize },
    /// Schema nesting exceeded `MAX_SCHEMA_DEPTH` (`64`).
    DepthExceeded { limit: usize },
    /// Compiled form exceeded `MAX_FORM_FIELDS` (`4_096`).
    MaxFieldsExceeded { limit: usize },
    /// Local `$ref` cycle detected while walking schema.
    CyclicRef { pointer: String },
    /// Local `$ref` could not be resolved inside the schema document.
    UnresolvedRef { pointer: String },
    /// Quantity catalogue (`fid-quantity-catalogue/1` or `fid-quantity-kinds/1`) failed validation.
    InvalidCatalogue(String),
    /// Caller addressed a parameter path that does not exist in the form.
    UnknownField(String),
    /// Form mutation or array/map operation was invalid for the target field kind.
    InvalidOperation(String),
    /// Registry manifest failed canonical validation during form completeness auditing.
    ManifestInvalid(String),
    /// Canonical JSON serialization failed.
    Serialization(String),
}

impl FormError {
    /// Stable machine-readable error code (`VIZ.SHELL.PALETTE.FORMS`).
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidSchema(_) => "InvalidSchema",
            Self::UnsupportedConstruct { .. } => "UnsupportedConstruct",
            Self::UnitKindMismatch { .. } => "UnitKindMismatch",
            Self::SchemaTooLarge { .. } => "SchemaTooLarge",
            Self::DepthExceeded { .. } => "DepthExceeded",
            Self::MaxFieldsExceeded { .. } => "MaxFieldsExceeded",
            Self::CyclicRef { .. } => "CyclicRef",
            Self::UnresolvedRef { .. } => "UnresolvedRef",
            Self::InvalidCatalogue(_) => "InvalidCatalogue",
            Self::UnknownField(_) => "UnknownField",
            Self::InvalidOperation(_) => "InvalidOperation",
            Self::ManifestInvalid(_) => "ManifestInvalid",
            Self::Serialization(_) => "Serialization",
        }
    }
}

impl fmt::Display for FormError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSchema(msg) => write!(f, "InvalidSchema: {msg}"),
            Self::UnsupportedConstruct { pointer, construct, reason } => {
                write!(f, "UnsupportedConstruct at {pointer:?} ({construct}): {reason}")
            }
            Self::UnitKindMismatch { path, quantity_kind, unit, allowed_units } => write!(
                f,
                "UnitKindMismatch at {path:?}: unit {unit:?} is not valid for {quantity_kind} (allowed: {})",
                allowed_units.join(", ")
            ),
            Self::SchemaTooLarge { bytes, limit } => {
                write!(f, "SchemaTooLarge: schema {bytes} bytes exceeds limit {limit}")
            }
            Self::DepthExceeded { limit } => {
                write!(f, "DepthExceeded: schema nesting exceeded depth limit {limit}")
            }
            Self::MaxFieldsExceeded { limit } => {
                write!(f, "MaxFieldsExceeded: form field count exceeded limit {limit}")
            }
            Self::CyclicRef { pointer } => write!(f, "CyclicRef: cyclic $ref at {pointer:?}"),
            Self::UnresolvedRef { pointer } => write!(f, "UnresolvedRef: unresolved $ref {pointer:?}"),
            Self::InvalidCatalogue(msg) => write!(f, "InvalidCatalogue: {msg}"),
            Self::UnknownField(path) => write!(f, "UnknownField: parameter path {path:?} does not exist"),
            Self::InvalidOperation(msg) => write!(f, "InvalidOperation: {msg}"),
            Self::ManifestInvalid(msg) => write!(f, "ManifestInvalid: {msg}"),
            Self::Serialization(msg) => write!(f, "Serialization: {msg}"),
        }
    }
}

impl std::error::Error for FormError {}

/// Typed errors returned by [`crate::palette::keymap`] (`VIZ.SHELL.PALETTE.KEYMAP`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeymapError {
    /// `REQ-VIZ.SHELL.PALETTE.KEYMAP-004` / `AC-3`: two actions bound to the same chord in the same scope.
    KeyConflict {
        scope: String,
        chord: String,
        platform: &'static str,
        existing_action: String,
        incoming_action: String,
    },
    /// `REQ-VIZ.SHELL.PALETTE.KEYMAP-004` / Design §Errors: binding collides with a reserved OS shortcut.
    ReservedKey { scope: String, chord: String, platform: &'static str, action: String, reason: &'static str },
    /// Override or lookup referenced an action ID not registered in the manifest or GUI-action registry.
    UnknownAction { action: String },
    /// Duplicate GUI action registered in [`crate::palette::keymap::GuiActionRegistry`].
    DuplicateAction { action: String },
    /// Two actions declared the exact same menu path.
    DuplicateMenuPath { path: Vec<String>, existing_action: String, incoming_action: String },
    /// Unbinding would leave a `palette: false` action with zero keyboard bindings (`REQ-VIZ.SHELL-003`).
    UnreachableAfterUnbind { action: String },
    /// Key chord string could not be parsed or violated modifier/key normalization rules.
    InvalidKeyChord(String),
    /// Keymap dispatch scope string was invalid.
    InvalidScope(String),
    /// Action identifier violated dotted lowercase `GuiActionId` or `CommandId` grammar.
    InvalidActionId(String),
    /// Menu path violated segment count, length, or C6 hygiene rules.
    InvalidMenuPath(String),
    /// `viz.shell.keymap` override payload violated version, schema, or structural rules.
    InvalidOverride(String),
    /// Manifest `x-ui` menu/shortcut/scope/palette metadata was malformed.
    InvalidManifestMetadata(String),
    /// `viz.shell.keymap` setting query or mutation via `ShellBus` failed.
    SettingError(String),
    /// Canonical JSON serialization failed.
    Serialization(String),
}

impl KeymapError {
    /// Stable machine-readable error code (`VIZ.SHELL.PALETTE.KEYMAP`).
    pub const fn code(&self) -> &'static str {
        match self {
            Self::KeyConflict { .. } => "KeyConflict",
            Self::ReservedKey { .. } => "ReservedKey",
            Self::UnknownAction { .. } => "UnknownAction",
            Self::DuplicateAction { .. } => "DuplicateAction",
            Self::DuplicateMenuPath { .. } => "DuplicateMenuPath",
            Self::UnreachableAfterUnbind { .. } => "UnreachableAfterUnbind",
            Self::InvalidKeyChord(_) => "InvalidKeyChord",
            Self::InvalidScope(_) => "InvalidScope",
            Self::InvalidActionId(_) => "InvalidActionId",
            Self::InvalidMenuPath(_) => "InvalidMenuPath",
            Self::InvalidOverride(_) => "InvalidOverride",
            Self::InvalidManifestMetadata(_) => "InvalidManifestMetadata",
            Self::SettingError(_) => "SettingError",
            Self::Serialization(_) => "Serialization",
        }
    }
}

impl fmt::Display for KeymapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyConflict { scope, chord, platform, existing_action, incoming_action } => write!(
                f,
                "KeyConflict: chord {chord} in scope {scope} ({platform}) is already bound to {existing_action}; cannot bind to {incoming_action}"
            ),
            Self::ReservedKey { scope, chord, platform, action, reason } => write!(
                f,
                "ReservedKey: chord {chord} in scope {scope} is reserved by {platform} ({reason}); cannot bind to {action}"
            ),
            Self::UnknownAction { action } => {
                write!(f, "UnknownAction: action {action:?} is not registered in manifest or GUI-action registry")
            }
            Self::DuplicateAction { action } => {
                write!(f, "DuplicateAction: GUI action {action:?} is already registered")
            }
            Self::DuplicateMenuPath { path, existing_action, incoming_action } => write!(
                f,
                "DuplicateMenuPath: menu path {:?} is already claimed by {existing_action}; cannot assign to {incoming_action}",
                path.join(" > ")
            ),
            Self::UnreachableAfterUnbind { action } => write!(
                f,
                "UnreachableAfterUnbind: unbinding {action:?} leaves a non-palette action with no keyboard binding"
            ),
            Self::InvalidKeyChord(msg) => write!(f, "InvalidKeyChord: {msg}"),
            Self::InvalidScope(msg) => write!(f, "InvalidScope: {msg}"),
            Self::InvalidActionId(msg) => write!(f, "InvalidActionId: {msg}"),
            Self::InvalidMenuPath(msg) => write!(f, "InvalidMenuPath: {msg}"),
            Self::InvalidOverride(msg) => write!(f, "InvalidOverride: {msg}"),
            Self::InvalidManifestMetadata(msg) => write!(f, "InvalidManifestMetadata: {msg}"),
            Self::SettingError(msg) => write!(f, "SettingError: {msg}"),
            Self::Serialization(msg) => write!(f, "Serialization: {msg}"),
        }
    }
}

impl std::error::Error for KeymapError {}

/// Typed errors returned by [`crate::dock::layout`] (`VIZ.SHELL.DOCK.LAYOUT` Design §Errors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    /// Requested layout ID does not exist in built-in or user layouts (`NODE.md` Errors).
    UnknownLayout(String),
    /// Layout name was empty, whitespace-only, oversized, or held a C6-forbidden character (`NODE.md` Errors).
    InvalidName(String),
    /// Policy refused layout mutation (for example an agent principal, `REQ-VIZ.SHELL.DOCK.LAYOUT-006`).
    PolicyError(String),
    /// Layout identifier violated `^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)*$` or exceeded `128` bytes.
    InvalidLayoutId(String),
    /// Layout record, dock state, or catalogue payload failed structural or invariant validation.
    InvalidLayout(String),
    /// Monitor specification or screen configuration was empty, duplicate, out of bounds, or tampered.
    InvalidScreenConfig(String),
    /// Caller attempted to overwrite an immutable built-in role layout ID.
    ReservedBuiltInId(String),
    /// Underlying dock host or dock tree error.
    Dock(DockError),
    /// Canonical JSON serialization or deserialization failed.
    Serialization(String),
}

impl LayoutError {
    /// Stable machine-readable error code (`VIZ.SHELL.DOCK.LAYOUT` Design §Errors).
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnknownLayout(_) => "UnknownLayout",
            Self::InvalidName(_) => "InvalidName",
            Self::PolicyError(_) => "policy",
            Self::InvalidLayoutId(_) => "InvalidLayoutId",
            Self::InvalidLayout(_) => "InvalidLayout",
            Self::InvalidScreenConfig(_) => "InvalidScreenConfig",
            Self::ReservedBuiltInId(_) => "ReservedBuiltInId",
            Self::Dock(e) => e.code(),
            Self::Serialization(_) => "Serialization",
        }
    }
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownLayout(id) => write!(f, "UnknownLayout: layout {id:?} does not exist"),
            Self::InvalidName(msg) => write!(f, "InvalidName: {msg}"),
            Self::PolicyError(msg) => write!(f, "policy: {msg}"),
            Self::InvalidLayoutId(msg) => write!(f, "InvalidLayoutId: {msg}"),
            Self::InvalidLayout(msg) => write!(f, "InvalidLayout: {msg}"),
            Self::InvalidScreenConfig(msg) => write!(f, "InvalidScreenConfig: {msg}"),
            Self::ReservedBuiltInId(id) => {
                write!(f, "ReservedBuiltInId: built-in layout {id:?} cannot be overwritten")
            }
            Self::Dock(e) => write!(f, "{e}"),
            Self::Serialization(msg) => write!(f, "Serialization: {msg}"),
        }
    }
}

impl std::error::Error for LayoutError {}

impl From<DockError> for LayoutError {
    fn from(value: DockError) -> Self {
        Self::Dock(value)
    }
}

impl From<fid_canon::CanonError> for LayoutError {
    fn from(value: fid_canon::CanonError) -> Self {
        Self::Serialization(value.to_string())
    }
}

/// Typed errors returned by [`crate::tree::problems`] (`VIZ.SHELL.TREE.PROBLEMS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemsError {
    /// Fix catalogue (`fix-catalogue@1`) failed to load, parse, or validate.
    CatalogueLoad { code: String, source: String, detail: String },
    /// Entity identifier was empty, whitespace-only, oversized, or contained a C6-forbidden character.
    InvalidEntityId(String),
    /// Reason code violated `^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$` (`FLOW.DEADEND.CATALOG`).
    InvalidReasonCode(String),
    /// Message identifier violated `MessageId` grammar.
    InvalidMessageId(String),
    /// Problems panel reached its hard `MAX_PROBLEMS` entry bound.
    TooManyProblems { count: usize, limit: usize },
    /// Caller addressed a problem index outside the current sorted problems list.
    UnknownProblem(usize),
    /// Caller addressed a problem stable key not present in the current problems list.
    UnknownProblemKey(String),
    /// Caller addressed a fix index outside the problem's resolved fix list.
    UnknownFix { problem_index: usize, fix_index: usize },
    /// Pre-filling a [`crate::palette::forms::CommandForm`] failed.
    FormPrefill(FormError),
    /// Underlying dock host or panel registration error.
    Dock(DockError),
}

impl ProblemsError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::CatalogueLoad { .. } => "CatalogueLoad",
            Self::InvalidEntityId(_) => "InvalidEntityId",
            Self::InvalidReasonCode(_) => "InvalidReasonCode",
            Self::InvalidMessageId(_) => "InvalidMessageId",
            Self::TooManyProblems { .. } => "TooManyProblems",
            Self::UnknownProblem(_) => "UnknownProblem",
            Self::UnknownProblemKey(_) => "problems.unknown_problem",
            Self::UnknownFix { .. } => "UnknownFix",
            Self::FormPrefill(e) => e.code(),
            Self::Dock(e) => e.code(),
        }
    }
}

impl fmt::Display for ProblemsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CatalogueLoad { code, source, detail } => {
                write!(f, "CatalogueLoad ({code}, {source}): {detail}")
            }
            Self::InvalidEntityId(msg) => write!(f, "InvalidEntityId: {msg}"),
            Self::InvalidReasonCode(msg) => write!(f, "InvalidReasonCode: {msg}"),
            Self::InvalidMessageId(msg) => write!(f, "InvalidMessageId: {msg}"),
            Self::TooManyProblems { count, limit } => {
                write!(f, "TooManyProblems: {count} problems exceeds limit {limit}")
            }
            Self::UnknownProblem(idx) => write!(f, "UnknownProblem: problem index {idx} out of bounds"),
            Self::UnknownProblemKey(key) => {
                write!(f, "problems.unknown_problem: problem key {key:?} not found")
            }
            Self::UnknownFix { problem_index, fix_index } => {
                write!(f, "UnknownFix: fix index {fix_index} out of bounds for problem {problem_index}")
            }
            Self::FormPrefill(e) => write!(f, "{e}"),
            Self::Dock(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ProblemsError {}

impl From<FormError> for ProblemsError {
    fn from(value: FormError) -> Self {
        Self::FormPrefill(value)
    }
}

impl From<DockError> for ProblemsError {
    fn from(value: DockError) -> Self {
        Self::Dock(value)
    }
}

/// Typed errors returned by [`crate::tree::results`] (`VIZ.SHELL.TREE.RESULTS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultsError {
    /// Characteristic identifier violated `^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`.
    InvalidCharacteristicId(String),
    /// Entity identifier was not a canonical lowercase RFC 4122 UUID.
    InvalidEntityId(String),
    /// Duplicate characteristic identifier in a results table.
    DuplicateCharacteristic(String),
    /// Kernel numeric sort/sparkbar value was NaN or infinite.
    NonFiniteKernelValue { field: &'static str },
    /// Kernel-formatted numeric string failed canonical `KRN.NUM.FMT` validation.
    InvalidKernelValue(String),
    /// Tolerance limits violated `lsl < usl`.
    InvalidToleranceRange { lsl: String, usl: String },
    /// Expanded uncertainty was non-positive or invalid.
    InvalidUncertainty(String),
    /// `UEC-0` result illegally carried a numeric expanded uncertainty (`REQ-UNC.UEC-002`).
    Uec0WithUncertainty,
    /// `NOT_DECIDABLE` row lacked a validated `reason_code`.
    MissingReasonCode,
    /// Reason code violated `^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$`.
    InvalidReasonCode(String),
    /// Structured standards citation violated non-prose `CONSTITUTION §5` grammar.
    InvalidStandardsRef(String),
    /// Results table exceeded its hard `MAX_RESULT_ROWS` bound.
    TooManyRows { count: usize, limit: usize },
    /// Caller addressed a visible row index outside the current filtered/sorted view.
    UnknownRow(usize),
    /// Caller addressed a characteristic identifier not present in the results table.
    UnknownCharacteristic(String),
    /// Caller addressed a fix index outside the row's resolved fix list.
    UnknownFix { row_index: usize, fix_index: usize },
    /// Viewport identifier violated `^[A-Za-z0-9._-]{1,64}$`.
    InvalidViewportId(String),
    /// Results fixture JSON was missing, symlinked, oversized, malformed, or violated schema invariants.
    FixtureLoad { source: String, detail: String },
    /// Search query exceeded `MAX_SEARCH_QUERY_BYTES`.
    QueryTooLong { bytes: usize, limit: usize },
    /// Writing TSV text to [`crate::dock::ClipboardSink`] failed.
    ClipboardFailed(String),
    /// Underlying dock host or panel registration error.
    Dock(DockError),
}

impl ResultsError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidCharacteristicId(_) => "InvalidCharacteristicId",
            Self::InvalidEntityId(_) => "InvalidEntityId",
            Self::DuplicateCharacteristic(_) => "DuplicateCharacteristic",
            Self::NonFiniteKernelValue { .. } => "NonFiniteKernelValue",
            Self::InvalidKernelValue(_) => "InvalidKernelValue",
            Self::InvalidToleranceRange { .. } => "InvalidToleranceRange",
            Self::InvalidUncertainty(_) => "InvalidUncertainty",
            Self::Uec0WithUncertainty => "Uec0WithUncertainty",
            Self::MissingReasonCode => "MissingReasonCode",
            Self::InvalidReasonCode(_) => "InvalidReasonCode",
            Self::InvalidStandardsRef(_) => "InvalidStandardsRef",
            Self::TooManyRows { .. } => "TooManyRows",
            Self::UnknownRow(_) => "UnknownRow",
            Self::UnknownCharacteristic(_) => "UnknownCharacteristic",
            Self::UnknownFix { .. } => "UnknownFix",
            Self::InvalidViewportId(_) => "InvalidViewportId",
            Self::FixtureLoad { .. } => "FixtureLoad",
            Self::QueryTooLong { .. } => "QueryTooLong",
            Self::ClipboardFailed(_) => "ClipboardFailed",
            Self::Dock(e) => e.code(),
        }
    }
}

impl fmt::Display for ResultsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCharacteristicId(msg) => write!(f, "InvalidCharacteristicId: {msg}"),
            Self::InvalidEntityId(msg) => write!(f, "InvalidEntityId: {msg}"),
            Self::DuplicateCharacteristic(id) => write!(f, "DuplicateCharacteristic: {id:?} already exists"),
            Self::NonFiniteKernelValue { field } => {
                write!(f, "NonFiniteKernelValue: field {field:?} must be finite")
            }
            Self::InvalidKernelValue(msg) => write!(f, "InvalidKernelValue: {msg}"),
            Self::InvalidToleranceRange { lsl, usl } => {
                write!(f, "InvalidToleranceRange: lsl ({lsl}) must be strictly less than usl ({usl})")
            }
            Self::InvalidUncertainty(msg) => write!(f, "InvalidUncertainty: {msg}"),
            Self::Uec0WithUncertainty => {
                f.write_str("Uec0WithUncertainty: UEC-0 results must not carry numeric uncertainty")
            }
            Self::MissingReasonCode => f.write_str("MissingReasonCode: NOT_DECIDABLE row requires a reason_code"),
            Self::InvalidReasonCode(msg) => write!(f, "InvalidReasonCode: {msg}"),
            Self::InvalidStandardsRef(msg) => write!(f, "InvalidStandardsRef: {msg}"),
            Self::TooManyRows { count, limit } => write!(f, "TooManyRows: {count} rows exceeds limit {limit}"),
            Self::UnknownRow(idx) => write!(f, "UnknownRow: visible row index {idx} out of bounds"),
            Self::UnknownCharacteristic(id) => write!(f, "UnknownCharacteristic: {id:?} not found"),
            Self::UnknownFix { row_index, fix_index } => {
                write!(f, "UnknownFix: fix index {fix_index} out of bounds for row {row_index}")
            }
            Self::InvalidViewportId(msg) => write!(f, "InvalidViewportId: {msg}"),
            Self::FixtureLoad { source, detail } => write!(f, "FixtureLoad ({source}): {detail}"),
            Self::QueryTooLong { bytes, limit } => {
                write!(f, "QueryTooLong: search query {bytes} bytes exceeds limit {limit}")
            }
            Self::ClipboardFailed(msg) => write!(f, "ClipboardFailed: {msg}"),
            Self::Dock(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ResultsError {}

impl From<DockError> for ResultsError {
    fn from(value: DockError) -> Self {
        Self::Dock(value)
    }
}

/// Top-level typed error for shell operations, viewport hosting, theme tokens, localization, accessibility, command palette, keymap, role layouts, element tree panel, problems panel, results table, bus queries, and artifact export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellError {
    /// Dock or panel registration failure.
    Dock(DockError),
    /// Role layout persistence, adaptation, validation, or command failure.
    Layout(LayoutError),
    /// Theme token package, alias resolution, skin validation, logo decoding, or setting failure.
    Theme(ThemeTokenError),
    /// Localization catalog, locale tag/rules, kernel value validation, or script font table failure.
    L10n(L10nError),
    /// Accessibility widget tree or projection failure.
    A11y(AxTreeError),
    /// Command palette manifest, recency, or execution failure.
    Palette(PaletteError),
    /// Schema-generated command argument form failure.
    Form(FormError),
    /// Generated menu, keymap, override, or completeness failure.
    Keymap(KeymapError),
    /// Problems panel or fix-catalogue service failure.
    Problems(ProblemsError),
    /// Results table panel or results fixture failure.
    Results(ResultsError),
    /// Element tree panel or tree fixture failure (`VIZ.SHELL.TREE.ELTREE`).
    ElTree(ElTreeError),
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
            Self::Layout(e) => e.code(),
            Self::Theme(e) => e.code(),
            Self::L10n(e) => e.code(),
            Self::A11y(e) => e.code(),
            Self::Palette(e) => e.code(),
            Self::Form(e) => e.code(),
            Self::Keymap(e) => e.code(),
            Self::Problems(e) => e.code(),
            Self::Results(e) => e.code(),
            Self::ElTree(e) => e.code(),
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
            Self::Layout(e) => write!(f, "{e}"),
            Self::Theme(e) => write!(f, "{e}"),
            Self::L10n(e) => write!(f, "{e}"),
            Self::A11y(e) => write!(f, "{e}"),
            Self::Palette(e) => write!(f, "{e}"),
            Self::Form(e) => write!(f, "{e}"),
            Self::Keymap(e) => write!(f, "{e}"),
            Self::Problems(e) => write!(f, "{e}"),
            Self::Results(e) => write!(f, "{e}"),
            Self::ElTree(e) => write!(f, "{e}"),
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

impl From<LayoutError> for ShellError {
    fn from(value: LayoutError) -> Self {
        Self::Layout(value)
    }
}

impl From<ThemeTokenError> for ShellError {
    fn from(value: ThemeTokenError) -> Self {
        Self::Theme(value)
    }
}

impl From<L10nError> for ShellError {
    fn from(value: L10nError) -> Self {
        Self::L10n(value)
    }
}

impl From<AxTreeError> for ShellError {
    fn from(value: AxTreeError) -> Self {
        Self::A11y(value)
    }
}

impl From<PaletteError> for ShellError {
    fn from(value: PaletteError) -> Self {
        Self::Palette(value)
    }
}

impl From<FormError> for ShellError {
    fn from(value: FormError) -> Self {
        Self::Form(value)
    }
}

impl From<KeymapError> for ShellError {
    fn from(value: KeymapError) -> Self {
        Self::Keymap(value)
    }
}

impl From<ProblemsError> for ShellError {
    fn from(value: ProblemsError) -> Self {
        Self::Problems(value)
    }
}

impl From<ResultsError> for ShellError {
    fn from(value: ResultsError) -> Self {
        Self::Results(value)
    }
}

impl From<ElTreeError> for ShellError {
    fn from(value: ElTreeError) -> Self {
        Self::ElTree(value)
    }
}

/// Typed errors returned by [`crate::tree::eltree`] (`VIZ.SHELL.TREE.ELTREE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElTreeError {
    /// Entity identifier violated widget-key grammar (`^[A-Za-z0-9._:-]{1,128}$`, not `.` or `..`).
    InvalidEntityId(String),
    /// Duplicate entity identifier in an element tree load.
    DuplicateEntity(String),
    /// Referenced entity identifier does not exist in the element tree.
    UnknownEntity(String),
    /// Element declared a parent entity identifier that does not exist in the tree.
    UnknownParent { entity: String, parent: String },
    /// Element hierarchy contained a cycle (an element was its own ancestor).
    HierarchyCycle { entity: String },
    /// Element tree exceeded its hard `MAX_TREE_ITEMS` bound.
    TooManyItems { count: usize, limit: usize },
    /// Filter query exceeded `MAX_FILTER_BYTES`.
    FilterTooLong { bytes: usize, limit: usize },
    /// Edit action was blocked because `ReadOnlyInfo` marks the entity read-only (`REQ-005`, `AC-4`).
    ReadOnlyBlocked { entity: String, reason: String },
    /// Invalid rename value (exceeded length bound or contained forbidden control/bidi characters).
    InvalidRename(String),
    /// Invalid entity batch or target for move, regroup, delete, or visibility operations.
    InvalidMove(String),
    /// Invalid viewport identifier for `view.set_visibility@1`.
    InvalidViewport(String),
    /// Fixture load or parsing failed (`fixtures/viz/tree-10k`).
    FixtureLoad { source: String, detail: String },
}

impl ElTreeError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidEntityId(_) => "InvalidEntityId",
            Self::DuplicateEntity(_) => "DuplicateEntity",
            Self::UnknownEntity(_) => "UnknownEntity",
            Self::UnknownParent { .. } => "UnknownParent",
            Self::HierarchyCycle { .. } => "HierarchyCycle",
            Self::TooManyItems { .. } => "TooManyItems",
            Self::FilterTooLong { .. } => "FilterTooLong",
            Self::ReadOnlyBlocked { .. } => "ReadOnlyBlocked",
            Self::InvalidRename(_) => "InvalidRename",
            Self::InvalidMove(_) => "InvalidMove",
            Self::InvalidViewport(_) => "InvalidViewport",
            Self::FixtureLoad { .. } => "FixtureLoad",
        }
    }
}

impl fmt::Display for ElTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEntityId(msg) => write!(f, "InvalidEntityId: {msg}"),
            Self::DuplicateEntity(id) => write!(f, "DuplicateEntity: {id}"),
            Self::UnknownEntity(id) => write!(f, "UnknownEntity: {id}"),
            Self::UnknownParent { entity, parent } => {
                write!(f, "UnknownParent: entity {entity} references missing parent {parent}")
            }
            Self::HierarchyCycle { entity } => write!(f, "HierarchyCycle: entity {entity} participates in a cycle"),
            Self::TooManyItems { count, limit } => {
                write!(f, "TooManyItems: {count} items exceed limit {limit}")
            }
            Self::FilterTooLong { bytes, limit } => {
                write!(f, "FilterTooLong: {bytes} bytes exceed limit {limit}")
            }
            Self::ReadOnlyBlocked { entity, reason } => {
                write!(f, "ReadOnlyBlocked: entity {entity} is read-only ({reason})")
            }
            Self::InvalidRename(msg) => write!(f, "InvalidRename: {msg}"),
            Self::InvalidMove(msg) => write!(f, "InvalidMove: {msg}"),
            Self::InvalidViewport(msg) => write!(f, "InvalidViewport: {msg}"),
            Self::FixtureLoad { source, detail } => write!(f, "FixtureLoad ({source}): {detail}"),
        }
    }
}

impl std::error::Error for ElTreeError {}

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
