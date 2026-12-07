//! Toolkit-neutral panel registration descriptors and declarative [`PanelUi`] facade
//! (`REQ-VIZ.SHELL.DOCK.HOST-002`, `D-055` §2).
//!
//! Panel crates interact exclusively through [`PanelId`], [`MessageId`], [`PanelDecl`],
//! [`UiStyleToken`], and [`PanelUi`] without ever depending on a UI toolkit or literal colors.

use crate::error::DockError;
use fid_types::CommandId;
use std::fmt;

/// Stable dotted lowercase panel identifier matching `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$`
/// (`<= 128` bytes, strictly compatible with `fid_app_manifest::is_token`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PanelId(String);

impl PanelId {
    /// Normative regular expression (`REQ-VIZ.SHELL.DOCK.HOST-002`).
    pub const PATTERN: &'static str = r"^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$";
    /// Maximum encoded UTF-8 byte length (matches `fid_app_manifest::is_token` and `schemas/panels-1.json`).
    pub const MAX_BYTES: usize = 128;

    /// Validates and constructs a [`PanelId`].
    pub fn parse(raw: &str) -> Result<Self, DockError> {
        if !is_dotted_lowercase_id(raw, Self::MAX_BYTES) {
            return Err(DockError::InvalidPanelId(format!(
                "panel ID {raw:?} must match {} and be <= {} bytes",
                Self::PATTERN,
                Self::MAX_BYTES
            )));
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrowed identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for PanelId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for PanelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Localisation message identifier matching `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$` (`<= 128` bytes).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MessageId(String);

impl MessageId {
    /// Maximum encoded UTF-8 byte length (matches `schemas/panels-1.json`).
    pub const MAX_BYTES: usize = 128;

    /// Validates and constructs a [`MessageId`].
    pub fn parse(raw: &str) -> Result<Self, DockError> {
        if !is_dotted_lowercase_id(raw, Self::MAX_BYTES) {
            return Err(DockError::InvalidIdentifier(format!(
                "message ID {raw:?} must be dotted lowercase and <= {} bytes",
                Self::MAX_BYTES
            )));
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrowed message identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for MessageId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validates Cargo crate name matching `^[a-z][a-z0-9_-]*$` (`1..=64` bytes, `schemas/panels-1.json`).
pub fn validate_crate_name(raw: &str) -> Result<(), DockError> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return Err(DockError::InvalidIdentifier(format!("owning crate {raw:?} must be 1..=64 bytes")));
    }
    if !bytes[0].is_ascii_lowercase() {
        return Err(DockError::InvalidIdentifier(format!("owning crate {raw:?} must start with [a-z]")));
    }
    if !bytes[1..].iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') {
        return Err(DockError::InvalidIdentifier(format!("owning crate {raw:?} contains invalid characters")));
    }
    Ok(())
}

/// Pure ASCII matcher for `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$` bounded by `max_bytes`.
fn is_dotted_lowercase_id(raw: &str, max_bytes: usize) -> bool {
    if raw.len() < 3 || raw.len() > max_bytes || !raw.is_ascii() {
        return false;
    }
    let mut segments = 0usize;
    for seg in raw.split('.') {
        let bytes = seg.as_bytes();
        let Some(&first) = bytes.first() else {
            return false;
        };
        if !first.is_ascii_lowercase() {
            return false;
        }
        if !bytes[1..].iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
            return false;
        }
        segments = segments.saturating_add(1);
    }
    segments >= 2
}

/// Sanitizes untrusted display text under `CONSTITUTION C6` using `fid_types::text::is_forbidden_char`,
/// replacing invisible control/bidi/noncharacter code points with explicit `\u{xxxx}` escapes.
pub fn sanitize_untrusted_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if fid_types::text::is_forbidden_char(ch) {
            out.push_str(&format!("\\u{{{:04x}}}", u32::from(ch)));
        } else {
            out.push(ch);
        }
    }
    out
}

/// Initial dock placement hint for newly registered panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DockArea {
    Left,
    Right,
    Top,
    Bottom,
    Center,
}

impl DockArea {
    /// Canonical lowercase wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Center => "center",
        }
    }

    /// Parses a canonical wire string.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            "center" => Some(Self::Center),
            _ => None,
        }
    }
}

/// Semantic style token slots (`VIZ.SHELL.THEME.TOKENS` REQ-001, all 29 `sem.*` color roles).
///
/// Panels reference these slots exclusively; concrete sRGB values are resolved strictly inside
/// [`crate::theme::map`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UiStyleToken {
    AgentAccent,
    AgentSurface,
    AgentText,
    BorderStrong,
    BorderSubtle,
    BorderValueClaimed,
    BrandAccent,
    BrandAccentHover,
    BrandOnAccent,
    BrandSubtle,
    FocusRing,
    StatusConforms,
    StatusIndeterminate,
    StatusNonconforms,
    StatusNotDecidable,
    StatusNotEvaluated,
    StatusStale,
    SurfaceBase,
    SurfaceInverse,
    SurfaceRaised,
    SurfaceSunken,
    SurfaceValueClaimed,
    TextInverse,
    TextLink,
    TextMuted,
    TextPrimary,
    TextSecondary,
    TextValueClaimed,
    TextValueMeasured,
}

/// AccessKit-aligned semantic UI roles, including all 6 `REQUIRED_A11Y_ROLES`
/// (`Tree`, `TreeItem`, `Table`, `RowHeader`, `ColumnHeader`, `Cell`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UiRole {
    Window,
    Region,
    Toolbar,
    Heading,
    Button,
    StaticText,
    Tree,
    TreeItem,
    Table,
    Row,
    ColumnHeader,
    RowHeader,
    Cell,
    Canvas,
    Status,
}

impl UiRole {
    /// Canonical AccessKit PascalCase role name accepted by `fid-northstar audit-ui`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Window => "Window",
            Self::Region => "Region",
            Self::Toolbar => "Toolbar",
            Self::Heading => "Heading",
            Self::Button => "Button",
            Self::StaticText => "StaticText",
            Self::Tree => "Tree",
            Self::TreeItem => "TreeItem",
            Self::Table => "Table",
            Self::Row => "Row",
            Self::ColumnHeader => "ColumnHeader",
            Self::RowHeader => "RowHeader",
            Self::Cell => "Cell",
            Self::Canvas => "Canvas",
            Self::Status => "Status",
        }
    }
}

/// Forward-compatible semantic accessibility attributes (`VIZ.SHELL.A11Y.AXTREE`, `DOCK.STATBAR`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AxMeta {
    pub command: Option<CommandId>,
    pub description: Option<String>,
    pub reason_code: Option<String>,
    pub entity_id: Option<String>,
    pub message_id: Option<MessageId>,
}

/// One declarative display-list + semantic-tree node emitted through [`PanelUi`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiNode {
    /// Stable widget identifier in `<panel_id>/<scope...>/<key>` form (`VIZ.SHELL.A11Y.AXTREE`).
    pub widget_id: String,
    pub parent_id: Option<String>,
    pub role: UiRole,
    /// Display text sanitized under `C6` (`fid_types::text::is_forbidden_char`).
    pub label: String,
    pub interactive: bool,
    pub keyboard_focusable: bool,
    pub state_summary: String,
    pub fg: UiStyleToken,
    pub bg: UiStyleToken,
    pub border: Option<UiStyleToken>,
    pub decimal_column: Option<String>,
    pub is_viewport_slot: bool,
    /// Enforced logical dimensions in logical pixels (`REQ-VIZ.SHELL.THEME.SCALE-002`).
    pub logical_size: crate::theme::LogicalSize,
    /// Physical dimensions derived from `logical_size` × OS display scale (`AC-1`).
    pub physical_size: crate::theme::PhysicalSize,
    pub ax: AxMeta,
    pub children: Vec<UiNode>,
}

/// Toolkit-neutral declarative UI builder passed to [`PanelDecl::render`] (`NODE.md` Design).
///
/// Panel crates build their chrome and data trees solely through this facade and never reference
/// toolkit widget types or literal RGB colors. Every interactive widget created through `PanelUi`
/// helpers enforces the active [`crate::theme::PanelScaleContext`]'s minimum logical target size
/// (`REQ-VIZ.SHELL.THEME.SCALE-002`).
pub struct PanelUi {
    panel_id: PanelId,
    scale_ctx: crate::theme::PanelScaleContext,
    scopes: Vec<String>,
    stack: Vec<UiNode>,
    roots: Vec<UiNode>,
}

impl PanelUi {
    /// Starts a fresh declarative render pass for `panel_id` with default scale context.
    pub fn new(panel_id: PanelId) -> Self {
        Self::with_scale_context(panel_id, crate::theme::PanelScaleContext::default())
    }

    /// Starts a fresh declarative render pass for `panel_id` using an explicit
    /// [`crate::theme::PanelScaleContext`] (`REQ-VIZ.SHELL.THEME.SCALE-002`, `AC-1`, `AC-4`).
    pub fn with_scale_context(panel_id: PanelId, scale_ctx: crate::theme::PanelScaleContext) -> Self {
        Self { panel_id, scale_ctx, scopes: Vec::new(), stack: Vec::new(), roots: Vec::new() }
    }

    /// Active [`crate::theme::PanelScaleContext`] governing target floors, scaling, and motion.
    pub const fn scale_context(&self) -> crate::theme::PanelScaleContext {
        self.scale_ctx
    }

    /// Active [`crate::theme::MotionPolicy`] propagated to animation consumers (`REQ-003`).
    pub const fn motion_policy(&self) -> crate::theme::MotionPolicy {
        self.scale_ctx.motion
    }

    /// The owning panel's stable [`PanelId`].
    pub fn panel_id(&self) -> &PanelId {
        &self.panel_id
    }

    /// Pushes a stable scope segment onto the widget-ID prefix stack (`<panel_id>/<scope...>/<key>`).
    pub fn push_scope(&mut self, segment: &str) {
        self.scopes.push(sanitize_key(segment));
    }

    /// Pops the most recent scope segment.
    pub fn pop_scope(&mut self) {
        let _ = self.scopes.pop();
    }

    fn make_widget_id(&self, key: &str) -> String {
        let mut id = String::from(self.panel_id.as_str());
        for seg in &self.scopes {
            id.push('/');
            id.push_str(seg);
        }
        id.push('/');
        id.push_str(&sanitize_key(key));
        id
    }

    fn current_parent_id(&self) -> Option<String> {
        self.stack.last().map(|n| n.widget_id.clone())
    }

    fn push_leaf(&mut self, node: UiNode) {
        if let Some(parent) = self.stack.last_mut() {
            parent.children.push(node);
        } else {
            self.roots.push(node);
        }
    }

    fn with_container(&mut self, container: UiNode, body: impl FnOnce(&mut PanelUi)) {
        self.stack.push(container);
        body(self);
        if let Some(done) = self.stack.pop() {
            self.push_leaf(done);
        }
    }

    fn text_intrinsic_width(&self, text: &str) -> f64 {
        let char_adv = (self.scale_ctx.body_font_size_px * 0.6).max(6.0);
        (text.chars().count() as f64) * char_adv + self.scale_ctx.space_inset_md_px * 2.0
    }

    fn nominal_interactive_row_size(&self, label: &str) -> crate::theme::LogicalSize {
        let min_t = self.scale_ctx.min_target_logical_px;
        let w = self.text_intrinsic_width(label).max(min_t);
        let h = (self.scale_ctx.body_font_size_px + self.scale_ctx.space_gap_sm_px * 2.0).max(min_t);
        crate::theme::LogicalSize::new(w, h)
    }

    /// Emits a panel heading.
    pub fn heading(&mut self, key: &str, text: &str, message_id: Option<MessageId>) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let clean = sanitize_untrusted_text(text);
        let intrinsic = crate::theme::LogicalSize::new(
            self.text_intrinsic_width(&clean),
            (self.scale_ctx.body_font_size_px + 8.0).max(16.0),
        );
        let (logical_size, physical_size) = self.scale_ctx.scale_non_interactive_size(intrinsic);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::Heading,
            label: clean,
            interactive: false,
            keyboard_focusable: false,
            state_summary: "heading".to_string(),
            fg: UiStyleToken::TextPrimary,
            bg: UiStyleToken::SurfaceRaised,
            border: None,
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta { message_id, ..AxMeta::default() },
            children: Vec::new(),
        });
    }

    /// Emits a static text label styled purely via semantic tokens.
    pub fn text(&mut self, key: &str, text: &str, fg: UiStyleToken, bg: UiStyleToken) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let clean = sanitize_untrusted_text(text);
        let intrinsic = crate::theme::LogicalSize::new(
            self.text_intrinsic_width(&clean),
            (self.scale_ctx.body_font_size_px + 4.0).max(12.0),
        );
        let (logical_size, physical_size) = self.scale_ctx.scale_non_interactive_size(intrinsic);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::StaticText,
            label: clean,
            interactive: false,
            keyboard_focusable: false,
            state_summary: "text".to_string(),
            fg,
            bg,
            border: None,
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        });
    }

    /// Emits a `P-NOCOLOR` status chip carrying both non-color glyph and text label.
    pub fn status_chip(&mut self, key: &str, glyph: &str, text: &str, fg: UiStyleToken, bg: UiStyleToken) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let combined = format!("{} {}", sanitize_untrusted_text(glyph), sanitize_untrusted_text(text));
        let intrinsic = crate::theme::LogicalSize::new(
            self.text_intrinsic_width(&combined),
            (self.scale_ctx.body_font_size_px + 6.0).max(16.0),
        );
        let (logical_size, physical_size) = self.scale_ctx.scale_non_interactive_size(intrinsic);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::Status,
            label: combined,
            interactive: false,
            keyboard_focusable: false,
            state_summary: format!("status={}", sanitize_untrusted_text(text)),
            fg,
            bg,
            border: Some(UiStyleToken::BorderStrong),
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        });
    }

    /// Emits a keyboard-focusable action button optionally bound to a registry [`CommandId`],
    /// enforcing the active theme's minimum interactive target size (`REQ-002`).
    pub fn button(&mut self, key: &str, label: &str, command: Option<CommandId>, state: &str) {
        let nominal = self.nominal_interactive_row_size(label);
        self.button_sized(key, label, command, state, nominal);
    }

    /// Emits a keyboard-focusable action button with explicit nominal `requested` dimensions,
    /// enforcing the active theme's minimum interactive target size at every scale (`REQ-002`, `AC-1`, `AC-4`).
    pub fn button_sized(
        &mut self,
        key: &str,
        label: &str,
        command: Option<CommandId>,
        state: &str,
        requested: crate::theme::LogicalSize,
    ) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let state_summary = non_empty_state(state, "enabled");
        let (logical_size, physical_size) = self.scale_ctx.enforce_interactive_size(requested);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::Button,
            label: sanitize_untrusted_text(label),
            interactive: true,
            keyboard_focusable: true,
            state_summary,
            fg: UiStyleToken::TextPrimary,
            bg: UiStyleToken::SurfaceRaised,
            border: Some(UiStyleToken::BorderStrong),
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta { command, ..AxMeta::default() },
            children: Vec::new(),
        });
    }

    /// Emits an external 3D viewport canvas slot (`ExternalViewportSurface`), enforcing the active
    /// theme's minimum interactive target size (`REQ-002`).
    pub fn viewport_slot(&mut self, key: &str, label: &str, state: &str) {
        self.viewport_slot_sized(key, label, state, crate::theme::LogicalSize::new(320.0, 220.0));
    }

    /// Emits an external 3D viewport canvas slot with explicit nominal `requested` dimensions,
    /// enforcing the active theme's minimum interactive target size (`REQ-002`).
    pub fn viewport_slot_sized(&mut self, key: &str, label: &str, state: &str, requested: crate::theme::LogicalSize) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let state_summary = non_empty_state(state, "ready");
        let (logical_size, physical_size) = self.scale_ctx.enforce_interactive_size(requested);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::Canvas,
            label: sanitize_untrusted_text(label),
            interactive: true,
            keyboard_focusable: true,
            state_summary,
            fg: UiStyleToken::TextPrimary,
            bg: UiStyleToken::SurfaceSunken,
            border: Some(UiStyleToken::BorderStrong),
            decimal_column: None,
            is_viewport_slot: true,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        });
    }

    /// Emits a `Tree` container node whose child closure populates `TreeItem` rows.
    pub fn tree(&mut self, key: &str, name: &str, state: &str, body: impl FnOnce(&mut PanelUi)) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let (logical_size, physical_size) =
            self.scale_ctx.scale_non_interactive_size(crate::theme::LogicalSize::new(240.0, 160.0));
        let container = UiNode {
            widget_id,
            parent_id,
            role: UiRole::Tree,
            label: sanitize_untrusted_text(name),
            interactive: false,
            keyboard_focusable: true,
            state_summary: non_empty_state(state, "tree"),
            fg: UiStyleToken::TextPrimary,
            bg: UiStyleToken::SurfaceRaised,
            border: Some(UiStyleToken::BorderSubtle),
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        };
        self.with_container(container, body);
    }

    /// Emits one selectable `TreeItem` row inside a [`Self::tree`] container, enforcing the active
    /// theme's minimum interactive target size (`REQ-002`, `AC-4`).
    pub fn tree_item(&mut self, key: &str, name: &str, state: &str, selected: bool) {
        let nominal = self.nominal_interactive_row_size(name);
        self.tree_item_sized(key, name, state, selected, nominal);
    }

    /// Emits one selectable `TreeItem` row with explicit nominal `requested` dimensions,
    /// enforcing the active theme's minimum interactive target size (`REQ-002`, `AC-4`).
    pub fn tree_item_sized(
        &mut self,
        key: &str,
        name: &str,
        state: &str,
        selected: bool,
        requested: crate::theme::LogicalSize,
    ) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let fallback = if selected { "selected" } else { "unselected" };
        let (logical_size, physical_size) = self.scale_ctx.enforce_interactive_size(requested);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::TreeItem,
            label: sanitize_untrusted_text(name),
            interactive: true,
            keyboard_focusable: true,
            state_summary: non_empty_state(state, fallback),
            fg: UiStyleToken::TextPrimary,
            bg: UiStyleToken::SurfaceRaised,
            border: Some(UiStyleToken::BorderSubtle),
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        });
    }

    /// Emits a `Table` container node whose child closure populates headers and cells.
    pub fn table(&mut self, key: &str, name: &str, state: &str, body: impl FnOnce(&mut PanelUi)) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let (logical_size, physical_size) =
            self.scale_ctx.scale_non_interactive_size(crate::theme::LogicalSize::new(360.0, 160.0));
        let container = UiNode {
            widget_id,
            parent_id,
            role: UiRole::Table,
            label: sanitize_untrusted_text(name),
            interactive: false,
            keyboard_focusable: true,
            state_summary: non_empty_state(state, "table"),
            fg: UiStyleToken::TextPrimary,
            bg: UiStyleToken::SurfaceRaised,
            border: Some(UiStyleToken::BorderSubtle),
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        };
        self.with_container(container, body);
    }

    /// Emits a `ColumnHeader` inside a [`Self::table`].
    pub fn column_header(&mut self, key: &str, name: &str, state: &str) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let clean = sanitize_untrusted_text(name);
        let intrinsic = crate::theme::LogicalSize::new(
            self.text_intrinsic_width(&clean),
            (self.scale_ctx.body_font_size_px + 8.0).max(16.0),
        );
        let (logical_size, physical_size) = self.scale_ctx.scale_non_interactive_size(intrinsic);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::ColumnHeader,
            label: clean,
            interactive: false,
            keyboard_focusable: false,
            state_summary: non_empty_state(state, "column-header"),
            fg: UiStyleToken::TextPrimary,
            bg: UiStyleToken::SurfaceBase,
            border: Some(UiStyleToken::BorderSubtle),
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        });
    }

    /// Emits a `RowHeader` inside a [`Self::table`].
    pub fn row_header(&mut self, key: &str, name: &str, state: &str) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let clean = sanitize_untrusted_text(name);
        let intrinsic = crate::theme::LogicalSize::new(
            self.text_intrinsic_width(&clean),
            (self.scale_ctx.body_font_size_px + 8.0).max(16.0),
        );
        let (logical_size, physical_size) = self.scale_ctx.scale_non_interactive_size(intrinsic);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::RowHeader,
            label: clean,
            interactive: false,
            keyboard_focusable: false,
            state_summary: non_empty_state(state, "row-header"),
            fg: UiStyleToken::TextPrimary,
            bg: UiStyleToken::SurfaceRaised,
            border: Some(UiStyleToken::BorderSubtle),
            decimal_column: None,
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        });
    }

    /// Emits a `Cell` inside a [`Self::table`], optionally participating in tabular decimal alignment.
    pub fn table_cell(&mut self, key: &str, text: &str, state: &str, decimal_column: Option<&str>) {
        let widget_id = self.make_widget_id(key);
        let parent_id = self.current_parent_id();
        let fg = if decimal_column.is_some() { UiStyleToken::TextValueMeasured } else { UiStyleToken::TextPrimary };
        let clean = sanitize_untrusted_text(text);
        let intrinsic = crate::theme::LogicalSize::new(
            self.text_intrinsic_width(&clean),
            (self.scale_ctx.body_font_size_px + 8.0).max(16.0),
        );
        let (logical_size, physical_size) = self.scale_ctx.scale_non_interactive_size(intrinsic);
        self.push_leaf(UiNode {
            widget_id,
            parent_id,
            role: UiRole::Cell,
            label: clean,
            interactive: false,
            keyboard_focusable: false,
            state_summary: non_empty_state(state, "cell"),
            fg,
            bg: UiStyleToken::SurfaceRaised,
            border: Some(UiStyleToken::BorderSubtle),
            decimal_column: decimal_column.map(str::to_string),
            is_viewport_slot: false,
            logical_size,
            physical_size,
            ax: AxMeta::default(),
            children: Vec::new(),
        });
    }

    /// Finalizes and returns the root [`UiNode`] display list.
    pub fn finish(self) -> Vec<UiNode> {
        self.roots
    }
}

/// Collects every interactive [`UiNode`] in deterministic pre-order traversal across `roots`
/// and all nested children (`AC-4`, `VIZ.SHELL.THEME.CHECK`).
pub fn collect_interactive_nodes(roots: &[UiNode]) -> Vec<&UiNode> {
    fn walk<'a>(nodes: &'a [UiNode], out: &mut Vec<&'a UiNode>) {
        for node in nodes {
            if node.interactive {
                out.push(node);
            }
            walk(&node.children, out);
        }
    }
    let mut out = Vec::new();
    walk(roots, &mut out);
    out
}

/// Verifies that every interactive node in `roots` meets `min_target_logical_px` in both width
/// and height, returning all violating nodes in deterministic pre-order (`REQ-002`, `AC-4`).
pub fn verify_interactive_targets(
    roots: &[UiNode],
    min_target_logical_px: f64,
) -> Vec<crate::theme::TargetSizeViolation> {
    collect_interactive_nodes(roots)
        .into_iter()
        .filter(|node| !node.logical_size.is_at_least(min_target_logical_px))
        .map(|node| crate::theme::TargetSizeViolation {
            widget_id: node.widget_id.clone(),
            logical_size: node.logical_size,
            min_target_logical_px,
        })
        .collect()
}

fn sanitize_key(raw: &str) -> String {
    let cleaned: String =
        raw.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' }).collect();
    if cleaned.is_empty() {
        "node".to_string()
    } else {
        cleaned
    }
}

fn non_empty_state(raw: &str, fallback: &str) -> String {
    let cleaned = sanitize_untrusted_text(raw);
    if cleaned.trim().is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

/// Static catalogue metadata exported into `panels.json` (`REQ-VIZ.SHELL.DOCK.HOST-005`, `AC-4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelMeta {
    pub id: PanelId,
    pub owning_crate: String,
    pub title: MessageId,
    pub default_area: DockArea,
    pub is_viewport: bool,
}

/// Registration payload accepted by [`crate::dock::host::PanelHost::register`] (`NODE.md` Design).
pub struct PanelDecl {
    pub id: PanelId,
    pub owning_crate: String,
    pub title: MessageId,
    pub default_area: DockArea,
    pub is_viewport: bool,
    pub render: Box<dyn FnMut(&mut PanelUi)>,
}

impl PanelDecl {
    /// Extracts the static [`PanelMeta`] descriptor.
    pub fn meta(&self) -> PanelMeta {
        PanelMeta {
            id: self.id.clone(),
            owning_crate: self.owning_crate.clone(),
            title: self.title.clone(),
            default_area: self.default_area,
            is_viewport: self.is_viewport,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_id_and_c6_sanitization() {
        assert!(PanelId::parse("viz.tree").is_ok());
        assert!(PanelId::parse("viz.demo_1.results_2").is_ok());
        for bad in ["", "viz", "Viz.tree", "viz..tree", "viz.tree.", "1viz.tree", "viz.tree-1", "a"] {
            assert!(PanelId::parse(bad).is_err(), "expected invalid PanelId for {bad:?}");
        }
        let too_long = format!("a.{}", "b".repeat(127));
        assert!(PanelId::parse(&too_long).is_err());

        let sanitized = sanitize_untrusted_text("Bore\u{202e}1\n");
        assert_eq!(sanitized, "Bore\\u{202e}1\\u{000a}");
    }
}
