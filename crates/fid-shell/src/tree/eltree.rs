//! Virtualised element tree panel (`viz.tree`) with locked status chips, filter box,
//! multi-select, keyboard navigation, bus-only registry edits, and read-only provenance badges
//! (spec node `VIZ.SHELL.TREE.ELTREE`, `REQ-001`..`REQ-006`, `AC-1`..`AC-5`).
//!
//! # Architecture & Contracts
//!
//! - **Bus-only edits & zero editable document copy (`REQ-001`, `AC-2`, `C3`):**
//!   every edit action (rename, move, regroup, delete, visibility) is submitted as the owning
//!   registry command strictly through [`ShellBus::submit`]. This panel NEVER mutates its own
//!   element names, parent links, visibility flags, or element membership during command
//!   submission; the tree updates solely when the host pushes the next snapshot
//!   ([`ElementTreePanel::set_elements`]) or change batch
//!   ([`ElementTreePanel::apply_change_batch`], [`ElementTreePanel::sync_scene_graph`]).
//! - **10,000-item virtualisation & filtering (`REQ-002`, `AC-1`):**
//!   maintains a flat pre-order visible index built iteratively (zero recursion) over expanded
//!   nodes with precomputed lowercase search haystacks and bottom-up ancestor reveal, rendering
//!   only the visible scroll window (`default 64`, `cap 256` rows) per frame.
//! - **Untrusted plain text (`REQ-003`, `AC-3`, `C6`):**
//!   element names, notes, and tags are wrapped in [`UntrustedText`] (`sanitize_untrusted_text`),
//!   rendering literal characters such as `<b>x</b>` verbatim with control and bidi-override code
//!   points escaped visibly (`\u{202e}`), never interpreted as markup or links.
//! - **Locked status chips (`REQ-004`, `VIZ.OVERLAY.STATUS`, `P-NOCOLOR`):**
//!   each row renders a status chip carrying icon (`glyph_id`), non-color pattern (`pattern_id`),
//!   localized text, and locked semantic [`UiStyleToken`] matching `VIZ.OVERLAY.STATUS`.
//! - **Read-only provenance & disabled edits (`REQ-005`, `AC-4`):**
//!   elements flagged by [`ReadOnlyInfo`] display a read-only provenance badge containing creating
//!   command ID, author [`PrincipalKind`], and journal entry [`Digest`]. Edit actions (`rename`,
//!   `move`, `delete`) render disabled with the read-only reason and fail closed with
//!   [`ElTreeError::ReadOnlyBlocked`] without touching [`ShellBus`]; view-state visibility
//!   (`view.set_visibility@1`) remains enabled.
//! - **Stable widget IDs & semantic inspection attributes (`REQ-006`, `AC-5`):**
//!   every row widget uses ID `viz.tree/<entity_id>`, role `AxRole::TreeItem`, carries
//!   `attrs.entity_id = Some(<entity_id>)`, and every row action carries `attrs.command`
//!   (including `view.set_visibility@1` on the visibility eye).

use crate::a11y::{AxPositionMeta, LiveRegion};
use crate::bus::ShellBus;
use crate::error::{DockError, ElTreeError};
use crate::panel::{sanitize_untrusted_text, DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiStyleToken};
use crate::theme::{Args, CatalogUiText, UiNumber, UiText, UntrustedText};
use fid_bus_api::PrincipalKind;
use fid_canon::CValue;
use fid_kdec::Outcome as KdecOutcome;
use fid_render::scene::proj::{DisplayStatus, SceneGraph};
use fid_surface::{Envelope, Projection};
use fid_types::{CommandId, Digest};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

/// Canonical panel identifier for the element tree panel (`VIZ.SHELL.TREE.ELTREE`).
pub const ELTREE_PANEL_ID: &str = "viz.tree";
/// Registry command issued by the visibility eye (`REQ-001`, `REQ-006`, `AC-5`, `VIZ.VIEW.VISIB.CMD`).
pub const VIEW_SET_VISIBILITY_CMD: &str = "view.set_visibility@1";
/// Default owning rename command (`CORE.PRJ.TREE.GROUP`).
pub const PROJECT_RENAME_ELEMENT_CMD: &str = "project.rename_element@1";
/// Default owning move command (`CORE.PRJ.TREE.GROUP`).
pub const PROJECT_MOVE_ELEMENT_CMD: &str = "project.move_element@1";
/// Default owning regroup / create-group command (`CORE.PRJ.TREE.GROUP`).
pub const PROJECT_CREATE_GROUP_CMD: &str = "project.create_group@1";
/// Default owning delete command (overridable per [`ElementKind`] via [`DomainCommandRouting`]).
pub const DEFAULT_DELETE_ELEMENT_CMD: &str = "project.delete_element@1";
/// Default viewport targeted by `view.set_visibility@1`.
pub const DEFAULT_ELTREE_VIEWPORT: &str = "main";
/// Hard upper bound on elements loaded into [`ElementTreePanel`] (`CORE.PRJ.TREE` scale = 100k).
pub const MAX_TREE_ITEMS: usize = 100_000;
/// Default visible row window per frame (`REQ-002`, `AC-1`).
pub const DEFAULT_MAX_VISIBLE_TREE_ROWS: usize = 64;
/// Hard cap on visible rows rendered in one frame.
pub const MAX_VISIBLE_TREE_ROWS_CAP: usize = 256;
/// Maximum byte length of a [`TreeEntityId`].
pub const MAX_TREE_ENTITY_ID_BYTES: usize = 128;
/// Maximum UTF-8 byte length of a tree filter query.
pub const MAX_FILTER_BYTES: usize = 256;
/// Maximum UTF-8 scalar characters permitted in a rename payload (`CORE.PRJ.TREE` `NAME_RULE`).
pub const MAX_RENAME_CHARS: usize = 256;
/// Maximum byte size accepted when loading `fixtures/viz/tree-10k/tree.tsv` (`8 MiB`).
pub const MAX_TREE_FIXTURE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum tags kept per element row.
pub const MAX_TAGS_PER_ELEMENT: usize = 64;
/// Maximum UTF-8 bytes kept in a single note or tag string.
pub const MAX_METADATA_TEXT_BYTES: usize = 1_024;
/// Maximum IDs submitted in a single move/visibility batch (`CORE.PRJ.TREE.GROUP`).
pub const MAX_BATCH_ENTITIES: usize = 10_000;
/// Maximum context-menu actions emitted per row.
pub const MAX_CONTEXT_ACTIONS: usize = 16;

const MAX_VIEWPORT_ID_BYTES: usize = 64;

const MSG_TREE_TITLE: &str = "panel.viz.tree.title";
const MSG_TREE_ELEMENTS: &str = "panel.viz.tree.elements";
const MSG_TREE_SUMMARY: &str = "eltree.status.summary";
const MSG_TREE_EMPTY: &str = "eltree.empty";
const MSG_TREE_FILTER_LABEL: &str = "eltree.filter.label";
const MSG_TREE_CLEAR_FILTER: &str = "eltree.action.clear_filter";
const MSG_TREE_EXPAND_ALL: &str = "eltree.action.expand_all";
const MSG_TREE_COLLAPSE_ALL: &str = "eltree.action.collapse_all";
const MSG_TREE_ACTION_SHOW: &str = "eltree.action.show";
const MSG_TREE_ACTION_HIDE: &str = "eltree.action.hide";
const MSG_TREE_ACTION_ISOLATE: &str = "eltree.action.isolate";
const MSG_TREE_ACTION_RENAME: &str = "eltree.action.rename";
const MSG_TREE_ACTION_MOVE: &str = "eltree.action.move";
const MSG_TREE_ACTION_REGROUP: &str = "eltree.action.regroup";
const MSG_TREE_ACTION_DELETE: &str = "eltree.action.delete";
const MSG_TREE_READONLY_BADGE: &str = "eltree.badge.readonly";

// ------------------------------------------------------------------ Validated Identifiers & Kinds

/// Validated entity identifier safe for widget keys `viz.tree/<entity_id>`
/// (`^[A-Za-z0-9._:-]{1,128}$`, never `.` or `..`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TreeEntityId(String);

impl TreeEntityId {
    /// Parses and validates an entity identifier.
    pub fn parse(raw: &str) -> Result<Self, ElTreeError> {
        let bytes = raw.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_TREE_ENTITY_ID_BYTES {
            return Err(ElTreeError::InvalidEntityId(format!(
                "entity ID length {} must be in 1..={MAX_TREE_ENTITY_ID_BYTES}",
                bytes.len()
            )));
        }
        if raw == "." || raw == ".." {
            return Err(ElTreeError::InvalidEntityId("entity ID cannot be '.' or '..'".to_string()));
        }
        if !bytes.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':')) {
            return Err(ElTreeError::InvalidEntityId("entity ID must contain only ASCII [A-Za-z0-9._:-]".to_string()));
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrowed identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for TreeEntityId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for TreeEntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Element kind displayed in the element tree and used for domain command routing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ElementKind {
    Part,
    Group,
    Datum,
    Alignment,
    Feature,
    Characteristic,
    Result,
    Point,
    Line,
    Surface,
    Mesh,
    Other(String),
}

impl ElementKind {
    /// Parses a kind token (case-insensitive ASCII for built-in kinds; C6-sanitized fallback).
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "part" => Self::Part,
            "group" => Self::Group,
            "datum" => Self::Datum,
            "alignment" => Self::Alignment,
            "feature" => Self::Feature,
            "characteristic" => Self::Characteristic,
            "result" => Self::Result,
            "point" => Self::Point,
            "line" => Self::Line,
            "surface" => Self::Surface,
            "mesh" => Self::Mesh,
            _ => {
                let clean = sanitize_untrusted_text(&truncate_bytes(trimmed, MAX_VIEWPORT_ID_BYTES));
                if clean.is_empty() {
                    Self::Other("element".to_string())
                } else {
                    Self::Other(clean)
                }
            }
        }
    }

    /// Stable lowercase kind name.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Part => "part",
            Self::Group => "group",
            Self::Datum => "datum",
            Self::Alignment => "alignment",
            Self::Feature => "feature",
            Self::Characteristic => "characteristic",
            Self::Result => "result",
            Self::Point => "point",
            Self::Line => "line",
            Self::Surface => "surface",
            Self::Mesh => "mesh",
            Self::Other(s) => s.as_str(),
        }
    }
}

/// Locked six-state status mapping mirroring `VIZ.OVERLAY.STATUS` (`REQ-004`, `P-NOCOLOR`).
///
/// Every variant carries a distinct icon glyph ID, non-color pattern ID, message key, English
/// source text, and locked semantic [`UiStyleToken`] so status is never conveyed by colour alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LockedStatus {
    Conforms,
    Nonconforms,
    Indeterminate,
    NotDecidable,
    NotEvaluated,
    Stale,
}

impl LockedStatus {
    /// Every status in `VIZ.OVERLAY.STATUS::DisplayState::ALL` order.
    pub const ALL: [LockedStatus; 6] = [
        LockedStatus::Conforms,
        LockedStatus::Nonconforms,
        LockedStatus::Indeterminate,
        LockedStatus::NotDecidable,
        LockedStatus::NotEvaluated,
        LockedStatus::Stale,
    ];

    /// Glyph ID from `UX.ICONS.CLASS` (`state.<state>`).
    pub const fn glyph_id(self) -> &'static str {
        match self {
            Self::Conforms => "state.conforms",
            Self::Nonconforms => "state.nonconforms",
            Self::Indeterminate => "state.indeterminate",
            Self::NotDecidable => "state.not-decidable",
            Self::NotEvaluated => "state.not-evaluated",
            Self::Stale => "state.stale",
        }
    }

    /// Non-color pattern ID from `VIZ.OVERLAY.STATUS::PATTERNS` (`pattern.<state>`).
    pub const fn pattern_id(self) -> &'static str {
        match self {
            Self::Conforms => "pattern.conforms",
            Self::Nonconforms => "pattern.nonconforms",
            Self::Indeterminate => "pattern.indeterminate",
            Self::NotDecidable => "pattern.not-decidable",
            Self::NotEvaluated => "pattern.not-evaluated",
            Self::Stale => "pattern.stale",
        }
    }

    /// Exact message key from `VIZ.OVERLAY.STATUS` (`icon.state.<state>`).
    pub const fn overlay_text_key(self) -> &'static str {
        match self {
            Self::Conforms => "icon.state.conforms",
            Self::Nonconforms => "icon.state.nonconforms",
            Self::Indeterminate => "icon.state.indeterminate",
            Self::NotDecidable => "icon.state.not-decidable",
            Self::NotEvaluated => "icon.state.not-evaluated",
            Self::Stale => "icon.state.stale",
        }
    }

    /// Validated `fid-shell` [`MessageId`] key (`icon.state.<snake>`).
    pub const fn message_key(self) -> &'static str {
        match self {
            Self::Conforms => "icon.state.conforms",
            Self::Nonconforms => "icon.state.nonconforms",
            Self::Indeterminate => "icon.state.indeterminate",
            Self::NotDecidable => "icon.state.not_decidable",
            Self::NotEvaluated => "icon.state.not_evaluated",
            Self::Stale => "icon.state.stale",
        }
    }

    /// English source text matching `VIZ.OVERLAY.STATUS::STATE_TABLE`.
    pub const fn english_text(self) -> &'static str {
        match self {
            Self::Conforms => "Conforms",
            Self::Nonconforms => "Does not conform",
            Self::Indeterminate => "Indeterminate",
            Self::NotDecidable => "Not decidable",
            Self::NotEvaluated => "Not evaluated",
            Self::Stale => "Stale",
        }
    }

    /// Locked semantic foreground token (`design/tokens/status.json`).
    pub const fn style_token(self) -> UiStyleToken {
        match self {
            Self::Conforms => UiStyleToken::StatusConforms,
            Self::Nonconforms => UiStyleToken::StatusNonconforms,
            Self::Indeterminate => UiStyleToken::StatusIndeterminate,
            Self::NotDecidable => UiStyleToken::StatusNotDecidable,
            Self::NotEvaluated => UiStyleToken::StatusNotEvaluated,
            Self::Stale => UiStyleToken::StatusStale,
        }
    }

    /// Maps `fixtures/viz/tree-10k/tree.tsv` status tokens (`pass|fail|warn|none`) and canonical
    /// state strings into [`LockedStatus`].
    pub fn parse_fixture_token(raw: &str) -> Result<Self, ElTreeError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pass" | "conforms" => Ok(Self::Conforms),
            "fail" | "nonconforms" => Ok(Self::Nonconforms),
            "warn" | "indeterminate" => Ok(Self::Indeterminate),
            "not-decidable" | "not_decidable" => Ok(Self::NotDecidable),
            "none" | "not-evaluated" | "not_evaluated" => Ok(Self::NotEvaluated),
            "stale" | "outdated" => Ok(Self::Stale),
            other => Err(ElTreeError::FixtureLoad {
                source: "status".to_string(),
                detail: format!("unknown status token '{}'", sanitize_untrusted_text(other)),
            }),
        }
    }

    /// Maps a [`DisplayStatus`] from `fid-render`'s [`SceneGraph`] into [`LockedStatus`].
    pub fn from_display_status(status: &DisplayStatus) -> Self {
        match status {
            DisplayStatus::Stale { .. } => Self::Stale,
            DisplayStatus::NotEvaluated => Self::NotEvaluated,
            DisplayStatus::Error(_) => Self::NotDecidable,
            DisplayStatus::Kernel(k) => match k.outcome {
                KdecOutcome::Conforms => Self::Conforms,
                KdecOutcome::Nonconforms => Self::Nonconforms,
                KdecOutcome::Indeterminate => Self::Indeterminate,
                KdecOutcome::NotDecidable(_) => Self::NotDecidable,
            },
        }
    }
}

// ------------------------------------------------------------------ Read-Only Provenance (REQ-005, AC-4)

/// Provenance badge for an element the running app cannot edit (`REQ-005`, `AC-4`,
/// implemented downstream by `ECO.APPS.HANDOFF.RO`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyBadge {
    /// Registry command ID that created the element.
    pub creating_command: CommandId,
    /// Principal kind of the author that created the element.
    pub author_principal: PrincipalKind,
    /// Canonical journal entry digest (`sha256:...`) referencing the creation record.
    pub journal_entry: Digest,
    /// Human-readable C6-sanitized reason why edit actions are disabled.
    pub reason: String,
}

impl ReadOnlyBadge {
    /// Constructs a [`ReadOnlyBadge`], C6-sanitizing `reason` and ensuring non-empty display text.
    pub fn new(
        creating_command: CommandId,
        author_principal: PrincipalKind,
        journal_entry: Digest,
        reason: &str,
    ) -> Self {
        let clean_reason = sanitize_untrusted_text(&truncate_bytes(reason, MAX_METADATA_TEXT_BYTES));
        let reason = if clean_reason.trim().is_empty() {
            format!("{} ({})", creating_command.as_str(), author_principal.as_str())
        } else {
            clean_reason
        };
        Self { creating_command, author_principal, journal_entry, reason }
    }
}

/// Read-only provenance oracle supplied to the element tree (`NODE.md` §Design, `REQ-005`, `AC-4`).
///
/// Implemented in production by `ECO.APPS.HANDOFF.RO` and by fakes in unit/integration tests.
pub trait ReadOnlyInfo {
    /// Returns provenance metadata when `entity` cannot be edited in the running app.
    fn read_only(&self, entity: &TreeEntityId) -> Option<ReadOnlyBadge>;
}

/// Default [`ReadOnlyInfo`] reporting every element as editable.
#[derive(Debug, Clone, Copy, Default)]
pub struct AllEditableInfo;

impl ReadOnlyInfo for AllEditableInfo {
    fn read_only(&self, _entity: &TreeEntityId) -> Option<ReadOnlyBadge> {
        None
    }
}

// ------------------------------------------------------------------ Domain Command Routing (REQ-001)

/// Owning domain command IDs used when submitting edits for a given [`ElementKind`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainElementCommands {
    pub rename: CommandId,
    pub move_element: CommandId,
    pub create_group: CommandId,
    pub delete: CommandId,
}

impl Default for DomainElementCommands {
    fn default() -> Self {
        Self {
            rename: parse_cmd_id_const(PROJECT_RENAME_ELEMENT_CMD),
            move_element: parse_cmd_id_const(PROJECT_MOVE_ELEMENT_CMD),
            create_group: parse_cmd_id_const(PROJECT_CREATE_GROUP_CMD),
            delete: parse_cmd_id_const(DEFAULT_DELETE_ELEMENT_CMD),
        }
    }
}

/// Maps each [`ElementKind`] to its owning domain's edit commands (`REQ-001`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DomainCommandRouting {
    default_cmds: DomainElementCommands,
    by_kind: BTreeMap<ElementKind, DomainElementCommands>,
}

impl DomainCommandRouting {
    /// Creates routing backed by `project.*` tree commands by default.
    pub fn new() -> Self {
        Self::default()
    }

    /// Overrides the owning commands for a specific [`ElementKind`].
    pub fn with_kind_commands(mut self, kind: ElementKind, cmds: DomainElementCommands) -> Self {
        self.by_kind.insert(kind, cmds);
        self
    }

    /// Resolves owning commands for `kind`.
    pub fn commands_for(&self, kind: &ElementKind) -> &DomainElementCommands {
        self.by_kind.get(kind).unwrap_or(&self.default_cmds)
    }
}

// ------------------------------------------------------------------ Row Model & Change Batches

/// Immutable snapshot input for one element loaded into [`ElementTreePanel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeElementInput {
    pub entity_id: TreeEntityId,
    pub parent_id: Option<TreeEntityId>,
    pub kind: ElementKind,
    pub name: UntrustedText,
    pub notes: Option<UntrustedText>,
    pub tags: Vec<UntrustedText>,
    pub status: LockedStatus,
    pub visible: bool,
}

impl TreeElementInput {
    /// Convenience builder wrapping `name` in C6-safe [`UntrustedText::from_content`].
    pub fn new(
        entity_id: TreeEntityId,
        parent_id: Option<TreeEntityId>,
        kind: ElementKind,
        raw_name: &str,
        status: LockedStatus,
    ) -> Self {
        Self {
            entity_id,
            parent_id,
            kind,
            name: UntrustedText::from_content(raw_name),
            notes: None,
            tags: Vec::new(),
            status,
            visible: true,
        }
    }

    /// Attaches untrusted plain-text notes (`REQ-003`).
    pub fn with_notes(mut self, raw_notes: &str) -> Self {
        self.notes = Some(UntrustedText::from_content(truncate_bytes(raw_notes, MAX_METADATA_TEXT_BYTES)));
        self
    }

    /// Attaches untrusted plain-text tags (`REQ-003`), capped at [`MAX_TAGS_PER_ELEMENT`].
    pub fn with_tags(mut self, raw_tags: &[&str]) -> Self {
        self.tags = raw_tags
            .iter()
            .take(MAX_TAGS_PER_ELEMENT)
            .map(|t| UntrustedText::from_content(truncate_bytes(t, MAX_METADATA_TEXT_BYTES)))
            .collect();
        self
    }

    /// Sets the initial visibility flag.
    pub fn with_visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }
}

/// Read-only view model for a visible row (`NODE.md` §Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRowModel {
    pub entity_id: TreeEntityId,
    pub parent_id: Option<TreeEntityId>,
    pub kind: ElementKind,
    pub name: UntrustedText,
    pub notes: Option<UntrustedText>,
    pub tags: Vec<UntrustedText>,
    pub status: LockedStatus,
    pub visible: bool,
    pub depth: usize,
    pub children_count: usize,
    pub is_expanded: bool,
    pub is_selected: bool,
    pub read_only: Option<ReadOnlyBadge>,
}

/// One incremental projection update delivered from the engine/scene after a committed command
/// (`REQ-001`, `AC-2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeChangeOp {
    /// Inserts a new element or replaces an existing element's projection fields.
    Upsert(TreeElementInput),
    /// Updates an element's displayed name after a committed rename command.
    Rename { entity_id: TreeEntityId, name: UntrustedText },
    /// Updates parent links after a committed move/regroup command.
    Move { entity_ids: Vec<TreeEntityId>, new_parent: Option<TreeEntityId> },
    /// Updates displayed visibility after a committed `view.set_visibility@1` command.
    SetVisibility { entity_ids: Vec<TreeEntityId>, visible: bool },
    /// Updates locked status chip after evaluation/staleness change.
    SetStatus { entity_id: TreeEntityId, status: LockedStatus },
    /// Removes an element (and its descendants) after a committed delete command.
    Remove(TreeEntityId),
}

/// Ordered change batch pushed from committed engine/scene notifications (`AC-2`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeChangeBatch {
    pub ops: Vec<TreeChangeOp>,
}

impl TreeChangeBatch {
    /// Creates a batch with a single operation.
    pub fn single(op: TreeChangeOp) -> Self {
        Self { ops: vec![op] }
    }
}

/// Visibility operation mapped onto `view.set_visibility@1` (`VIZ.VIEW.VISIB.CMD`, `AC-5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibilityOp {
    Show,
    Hide,
    Isolate,
}

impl VisibilityOp {
    /// Canonical wire op name matching `VIZ.VIEW.VISIB.CMD`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Hide => "hide",
            Self::Isolate => "isolate",
        }
    }
}

/// Receipt returned when the element tree submits a registry command through [`ShellBus`] (`AC-2`).
#[derive(Debug, Clone, PartialEq)]
pub struct TreeCommandSubmission {
    pub command: CommandId,
    pub entity_ids: Vec<TreeEntityId>,
    pub params: CValue,
    pub envelope: Envelope,
    pub journal_head_before: Option<Digest>,
    pub journal_head_after: Option<Digest>,
}

/// One context-menu action derived for a tree row (`REQ-005`, `REQ-006`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeContextAction {
    pub key: String,
    pub label: String,
    pub command: CommandId,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

/// Keyboard navigation actions supported on the element tree (`fixtures/viz/tree-10k/keyboard.tsv`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeKey {
    Down,
    Up,
    Right,
    Left,
    Home,
    End,
    PageDown,
    PageUp,
    ToggleSelect,
    ToggleExpand,
}

// ------------------------------------------------------------------ Internal Virtualised Storage

#[derive(Debug, Clone)]
struct TreeNode {
    entity_id: TreeEntityId,
    parent_id: Option<TreeEntityId>,
    parent_idx: Option<usize>,
    kind: ElementKind,
    name: UntrustedText,
    notes: Option<UntrustedText>,
    tags: Vec<UntrustedText>,
    status: LockedStatus,
    visible: bool,
    children: Vec<usize>,
    /// Precomputed lowercase C6-sanitized haystack for fast 10k-item filtering (`REQ-002`).
    search_haystack: String,
}

impl TreeNode {
    fn from_input(input: TreeElementInput) -> Self {
        let kind = match input.kind {
            ElementKind::Other(raw) => ElementKind::parse(&raw),
            other => other,
        };
        let name = clamp_untrusted(input.name, MAX_METADATA_TEXT_BYTES);
        let notes = input.notes.map(|n| clamp_untrusted(n, MAX_METADATA_TEXT_BYTES));
        let tags: Vec<UntrustedText> = input
            .tags
            .into_iter()
            .take(MAX_TAGS_PER_ELEMENT)
            .map(|t| clamp_untrusted(t, MAX_METADATA_TEXT_BYTES))
            .collect();
        let search_haystack = build_search_haystack(&kind, &name, notes.as_ref(), &tags);
        Self {
            entity_id: input.entity_id,
            parent_id: input.parent_id,
            parent_idx: None,
            kind,
            name,
            notes,
            tags,
            status: input.status,
            visible: input.visible,
            children: Vec::new(),
            search_haystack,
        }
    }

    fn refresh_haystack(&mut self) {
        self.search_haystack = build_search_haystack(&self.kind, &self.name, self.notes.as_ref(), &self.tags);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VisibleRowRef {
    node_idx: usize,
    depth: usize,
    has_children: bool,
    is_expanded: bool,
    pos_in_set: u32,
    set_size: u32,
}

/// Virtualised element tree panel (`viz.tree`, `VIZ.SHELL.TREE.ELTREE`).
///
/// Holds strictly a read-only projection of document elements plus transient UI state
/// (expanded nodes, filter string, multi-selection, focus, scroll offset). Every document or
/// visibility edit is submitted exclusively through [`ShellBus::submit`].
#[derive(Debug, Clone)]
pub struct ElementTreePanel {
    nodes: Vec<TreeNode>,
    index_by_id: BTreeMap<TreeEntityId, usize>,
    roots: Vec<usize>,
    expanded: BTreeSet<TreeEntityId>,
    selected: BTreeSet<TreeEntityId>,
    focused: Option<TreeEntityId>,
    filter_query: String,
    filter_lower: String,
    visible_rows: Vec<VisibleRowRef>,
    scroll_offset: usize,
    max_visible_rows: usize,
    default_viewport: String,
    routing: DomainCommandRouting,
    scene_managed_stale: BTreeMap<TreeEntityId, LockedStatus>,
}

impl Default for ElementTreePanel {
    fn default() -> Self {
        Self::new()
    }
}

impl ElementTreePanel {
    /// Creates an empty element tree panel (`viz.tree`) with default virtualised window (64 rows).
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            index_by_id: BTreeMap::new(),
            roots: Vec::new(),
            expanded: BTreeSet::new(),
            selected: BTreeSet::new(),
            focused: None,
            filter_query: String::new(),
            filter_lower: String::new(),
            visible_rows: Vec::new(),
            scroll_offset: 0,
            max_visible_rows: DEFAULT_MAX_VISIBLE_TREE_ROWS,
            default_viewport: DEFAULT_ELTREE_VIEWPORT.to_string(),
            routing: DomainCommandRouting::new(),
            scene_managed_stale: BTreeMap::new(),
        }
    }

    /// Replaces the domain command routing table (`REQ-001`).
    pub fn set_routing(&mut self, routing: DomainCommandRouting) {
        self.routing = routing;
    }

    /// Configures the default viewport targeted by `view.set_visibility@1`.
    pub fn set_default_viewport(&mut self, viewport: &str) -> Result<(), ElTreeError> {
        self.default_viewport = validate_viewport_id(viewport)?;
        Ok(())
    }

    /// Sets the number of virtualised rows rendered per frame (clamped to `1..=256`).
    pub fn set_max_visible_rows(&mut self, max_rows: usize) {
        self.max_visible_rows = max_rows.clamp(1, MAX_VISIBLE_TREE_ROWS_CAP);
        self.clamp_scroll();
    }

    /// Builds a [`PanelDecl`] registering this panel under `viz.tree` in `DockArea::Left`
    /// (`REQ-VIZ.SHELL.DOCK.HOST-002`).
    pub fn panel_decl(
        shared: Arc<Mutex<ElementTreePanel>>,
        read_only_info: Arc<dyn ReadOnlyInfo + Send + Sync>,
        manifest: Option<Arc<Projection>>,
    ) -> Result<PanelDecl, DockError> {
        let id = PanelId::parse(ELTREE_PANEL_ID)?;
        let title = MessageId::parse(MSG_TREE_TITLE)?;
        Ok(PanelDecl {
            id,
            owning_crate: "fid-shell".to_string(),
            title,
            default_area: DockArea::Left,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui: &mut PanelUi| {
                let guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
                guard.render(ui, read_only_info.as_ref(), manifest.as_deref());
            }),
        })
    }

    // ---- Snapshot & Incremental Projection Updates (Never Driven by Local Edits) ----

    /// Loads a full read-only snapshot of project elements, validating uniqueness, parent
    /// existence, cycle freedom, and [`MAX_TREE_ITEMS`].
    pub fn set_elements(&mut self, elements: Vec<TreeElementInput>) -> Result<(), ElTreeError> {
        if elements.len() > MAX_TREE_ITEMS {
            return Err(ElTreeError::TooManyItems { count: elements.len(), limit: MAX_TREE_ITEMS });
        }
        let mut nodes = Vec::with_capacity(elements.len());
        let mut index_by_id = BTreeMap::new();
        for (idx, item) in elements.into_iter().enumerate() {
            if index_by_id.insert(item.entity_id.clone(), idx).is_some() {
                return Err(ElTreeError::DuplicateEntity(item.entity_id.as_str().to_string()));
            }
            nodes.push(TreeNode::from_input(item));
        }
        let roots = link_and_validate_hierarchy(&mut nodes, &index_by_id)?;
        self.nodes = nodes;
        self.index_by_id = index_by_id;
        self.roots = roots;
        self.scene_managed_stale.clear();

        // Prune UI state referencing removed entities.
        self.expanded.retain(|id| self.index_by_id.contains_key(id));
        self.selected.retain(|id| self.index_by_id.contains_key(id));
        if self.focused.as_ref().is_some_and(|id| !self.index_by_id.contains_key(id)) {
            self.focused = None;
        }
        self.rebuild_visible_rows();
        Ok(())
    }

    /// Applies an engine/scene [`TreeChangeBatch`] atomically (`AC-2`).
    ///
    /// On any error (unknown entity, cycle, capacity overflow), the existing tree projection is
    /// left completely unchanged.
    pub fn apply_change_batch(&mut self, batch: &TreeChangeBatch) -> Result<(), ElTreeError> {
        if batch.ops.is_empty() {
            return Ok(());
        }
        let mut next_nodes = self.nodes.clone();
        let mut next_index = self.index_by_id.clone();
        let mut status_touched: BTreeSet<TreeEntityId> = BTreeSet::new();

        for op in &batch.ops {
            match op {
                TreeChangeOp::Upsert(input) => {
                    status_touched.insert(input.entity_id.clone());
                    if let Some(&idx) = next_index.get(&input.entity_id) {
                        let slot = next_nodes
                            .get_mut(idx)
                            .ok_or_else(|| ElTreeError::UnknownEntity(input.entity_id.as_str().to_string()))?;
                        *slot = TreeNode::from_input(input.clone());
                    } else {
                        if next_nodes.len() >= MAX_TREE_ITEMS {
                            return Err(ElTreeError::TooManyItems {
                                count: next_nodes.len().saturating_add(1),
                                limit: MAX_TREE_ITEMS,
                            });
                        }
                        let idx = next_nodes.len();
                        next_index.insert(input.entity_id.clone(), idx);
                        next_nodes.push(TreeNode::from_input(input.clone()));
                    }
                }
                TreeChangeOp::Rename { entity_id, name } => {
                    let &idx = next_index
                        .get(entity_id)
                        .ok_or_else(|| ElTreeError::UnknownEntity(entity_id.as_str().to_string()))?;
                    let node = next_nodes
                        .get_mut(idx)
                        .ok_or_else(|| ElTreeError::UnknownEntity(entity_id.as_str().to_string()))?;
                    node.name = clamp_untrusted(name.clone(), MAX_METADATA_TEXT_BYTES);
                    node.refresh_haystack();
                }
                TreeChangeOp::Move { entity_ids, new_parent } => {
                    if let Some(parent) = new_parent {
                        if !next_index.contains_key(parent) {
                            return Err(ElTreeError::UnknownEntity(parent.as_str().to_string()));
                        }
                    }
                    for id in entity_ids {
                        let &idx =
                            next_index.get(id).ok_or_else(|| ElTreeError::UnknownEntity(id.as_str().to_string()))?;
                        let node = next_nodes
                            .get_mut(idx)
                            .ok_or_else(|| ElTreeError::UnknownEntity(id.as_str().to_string()))?;
                        node.parent_id = new_parent.clone();
                    }
                }
                TreeChangeOp::SetVisibility { entity_ids, visible } => {
                    for id in entity_ids {
                        let &idx =
                            next_index.get(id).ok_or_else(|| ElTreeError::UnknownEntity(id.as_str().to_string()))?;
                        let node = next_nodes
                            .get_mut(idx)
                            .ok_or_else(|| ElTreeError::UnknownEntity(id.as_str().to_string()))?;
                        node.visible = *visible;
                    }
                }
                TreeChangeOp::SetStatus { entity_id, status } => {
                    let &idx = next_index
                        .get(entity_id)
                        .ok_or_else(|| ElTreeError::UnknownEntity(entity_id.as_str().to_string()))?;
                    let node = next_nodes
                        .get_mut(idx)
                        .ok_or_else(|| ElTreeError::UnknownEntity(entity_id.as_str().to_string()))?;
                    node.status = *status;
                    status_touched.insert(entity_id.clone());
                }
                TreeChangeOp::Remove(entity_id) => {
                    let &root_idx = next_index
                        .get(entity_id)
                        .ok_or_else(|| ElTreeError::UnknownEntity(entity_id.as_str().to_string()))?;
                    // Build O(N) child adjacency list and traverse descendants iteratively (cycle-safe).
                    let n = next_nodes.len();
                    let mut children_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
                    for (idx, node) in next_nodes.iter().enumerate() {
                        if let Some(ref pid) = node.parent_id {
                            if let Some(&p_idx) = next_index.get(pid) {
                                if let Some(bucket) = children_adj.get_mut(p_idx) {
                                    bucket.push(idx);
                                }
                            }
                        }
                    }
                    let mut removed = vec![false; n];
                    let mut stack = vec![root_idx];
                    if let Some(flag) = removed.get_mut(root_idx) {
                        *flag = true;
                    }
                    while let Some(cur) = stack.pop() {
                        if let Some(kids) = children_adj.get(cur) {
                            for &kid in kids {
                                if let Some(flag) = removed.get_mut(kid) {
                                    if !*flag {
                                        *flag = true;
                                        stack.push(kid);
                                    }
                                }
                            }
                        }
                    }
                    let mut kept = Vec::with_capacity(n);
                    for (idx, node) in next_nodes.into_iter().enumerate() {
                        if !removed.get(idx).copied().unwrap_or(false) {
                            kept.push(node);
                        }
                    }
                    next_nodes = kept;
                    next_index.clear();
                    for (idx, node) in next_nodes.iter().enumerate() {
                        next_index.insert(node.entity_id.clone(), idx);
                    }
                }
            }
        }

        let roots = link_and_validate_hierarchy(&mut next_nodes, &next_index)?;
        self.nodes = next_nodes;
        self.index_by_id = next_index;
        self.roots = roots;
        self.expanded.retain(|id| self.index_by_id.contains_key(id));
        self.selected.retain(|id| self.index_by_id.contains_key(id));
        if self.focused.as_ref().is_some_and(|id| !self.index_by_id.contains_key(id)) {
            self.focused = None;
        }
        for touched in &status_touched {
            self.scene_managed_stale.remove(touched);
        }
        self.scene_managed_stale.retain(|id, _| self.index_by_id.contains_key(id));
        self.rebuild_visible_rows();
        Ok(())
    }

    /// Synchronizes row status chips against a live [`SceneGraph`] (`VIZ.RENDER.SCENE.STALE`),
    /// enforcing strict fail-closed precedence:
    ///
    /// `Stale > NonFresh (Error -> NotDecidable > NotEvaluated) > Kernel (NotDecidable > Nonconforms > Indeterminate > Conforms)`
    ///
    /// - Any entity listed in `graph.outdated()` or carrying any `DisplayStatus::Stale` node is
    ///   marked [`LockedStatus::Stale`].
    /// - A row that is already [`LockedStatus::Stale`] is NEVER un-staled by `Error` or
    ///   `NotEvaluated`, and a snapshot/batch-loaded [`LockedStatus::Stale`] row is never
    ///   silently cleared by scene sync (only scene-managed staleness may be cleared when all
    ///   scene nodes for that entity report fresh `Kernel` status or leave the scene).
    pub fn sync_scene_graph(&mut self, graph: &SceneGraph) {
        let mut stale_entities: BTreeSet<String> = BTreeSet::new();
        let mut non_fresh_entities: BTreeMap<String, LockedStatus> = BTreeMap::new();
        let mut kernel_entities: BTreeMap<String, LockedStatus> = BTreeMap::new();

        for uuid in graph.outdated() {
            stale_entities.insert(uuid.to_string());
        }
        for node in graph.nodes() {
            let key = node.identity.entity().to_string();
            match &node.status {
                DisplayStatus::Stale { .. } => {
                    kernel_entities.remove(&key);
                    non_fresh_entities.remove(&key);
                    stale_entities.insert(key);
                }
                DisplayStatus::Error(_) => {
                    if !stale_entities.contains(&key) {
                        kernel_entities.remove(&key);
                        non_fresh_entities.insert(key, LockedStatus::NotDecidable);
                    }
                }
                DisplayStatus::NotEvaluated => {
                    if !stale_entities.contains(&key) {
                        kernel_entities.remove(&key);
                        non_fresh_entities.entry(key).or_insert(LockedStatus::NotEvaluated);
                    }
                }
                DisplayStatus::Kernel(k) => {
                    if !stale_entities.contains(&key) && !non_fresh_entities.contains_key(&key) {
                        let mapped = match k.outcome {
                            KdecOutcome::Conforms => LockedStatus::Conforms,
                            KdecOutcome::Nonconforms => LockedStatus::Nonconforms,
                            KdecOutcome::Indeterminate => LockedStatus::Indeterminate,
                            KdecOutcome::NotDecidable(_) => LockedStatus::NotDecidable,
                        };
                        kernel_entities
                            .entry(key)
                            .and_modify(|cur| *cur = merge_kernel_precedence(*cur, mapped))
                            .or_insert(mapped);
                    }
                }
            }
        }

        for node in &mut self.nodes {
            let id_str = node.entity_id.as_str();
            if stale_entities.contains(id_str) {
                if node.status != LockedStatus::Stale {
                    self.scene_managed_stale.entry(node.entity_id.clone()).or_insert(node.status);
                    node.status = LockedStatus::Stale;
                }
            } else if let Some(&nf) = non_fresh_entities.get(id_str) {
                // Fail closed: never un-stale an already stale row on Error / NotEvaluated.
                if node.status != LockedStatus::Stale {
                    node.status = nf;
                }
            } else if let Some(&ks) = kernel_entities.get(id_str) {
                if node.status == LockedStatus::Stale {
                    // Only clear staleness that an earlier scene sync introduced.
                    if self.scene_managed_stale.remove(&node.entity_id).is_some() {
                        node.status = ks;
                    }
                } else {
                    node.status = ks;
                }
            } else if let Some(prev) = self.scene_managed_stale.remove(&node.entity_id) {
                node.status = prev;
            }
        }
    }

    // ---- Transient UI State (Expand / Collapse / Filter / Select / Scroll / Keyboard) ----

    /// Total number of elements loaded in the tree.
    pub fn total_len(&self) -> usize {
        self.nodes.len()
    }

    /// Number of currently flattened visible rows (after expand/collapse & filter).
    pub fn visible_len(&self) -> usize {
        self.visible_rows.len()
    }

    /// Current scroll offset (top visible row index).
    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Current visible window slice `(start, count)`.
    pub fn visible_window(&self) -> (usize, usize) {
        let len = self.visible_rows.len();
        if len == 0 {
            return (0, 0);
        }
        let start = self.scroll_offset.min(len.saturating_sub(1));
        let count = len.saturating_sub(start).min(self.max_visible_rows);
        (start, count)
    }

    /// Active filter string.
    pub fn filter(&self) -> &str {
        &self.filter_query
    }

    /// Currently selected entity IDs in deterministic ascending order.
    pub fn selected(&self) -> &BTreeSet<TreeEntityId> {
        &self.selected
    }

    /// Currently focused entity ID, if any.
    pub fn focused(&self) -> Option<&TreeEntityId> {
        self.focused.as_ref()
    }

    /// Expands one element node so its children become visible.
    pub fn expand(&mut self, entity_id: &TreeEntityId) -> Result<(), ElTreeError> {
        if !self.index_by_id.contains_key(entity_id) {
            return Err(ElTreeError::UnknownEntity(entity_id.as_str().to_string()));
        }
        if self.expanded.insert(entity_id.clone()) {
            self.rebuild_visible_rows();
        }
        Ok(())
    }

    /// Collapses one element node.
    pub fn collapse(&mut self, entity_id: &TreeEntityId) -> Result<(), ElTreeError> {
        if !self.index_by_id.contains_key(entity_id) {
            return Err(ElTreeError::UnknownEntity(entity_id.as_str().to_string()));
        }
        if self.expanded.remove(entity_id) {
            self.rebuild_visible_rows();
        }
        Ok(())
    }

    /// Toggles expand/collapse on one element node.
    pub fn toggle_expand(&mut self, entity_id: &TreeEntityId) -> Result<bool, ElTreeError> {
        if !self.index_by_id.contains_key(entity_id) {
            return Err(ElTreeError::UnknownEntity(entity_id.as_str().to_string()));
        }
        let now_expanded = if self.expanded.contains(entity_id) {
            self.expanded.remove(entity_id);
            false
        } else {
            self.expanded.insert(entity_id.clone());
            true
        };
        self.rebuild_visible_rows();
        Ok(now_expanded)
    }

    /// Expands every non-leaf node in the tree (`REQ-002`, `AC-1`).
    pub fn expand_all(&mut self) {
        self.expanded.clear();
        for node in &self.nodes {
            if !node.children.is_empty() {
                self.expanded.insert(node.entity_id.clone());
            }
        }
        self.rebuild_visible_rows();
    }

    /// Collapses every node in the tree.
    pub fn collapse_all(&mut self) {
        self.expanded.clear();
        self.rebuild_visible_rows();
    }

    /// Sets the live filter box query (`REQ-002`, `AC-1`), revealing ancestors of every matching
    /// element while keeping non-matching subtrees hidden.
    pub fn set_filter(&mut self, query: &str) -> Result<(), ElTreeError> {
        if query.len() > MAX_FILTER_BYTES {
            return Err(ElTreeError::FilterTooLong { bytes: query.len(), limit: MAX_FILTER_BYTES });
        }
        let clean = sanitize_untrusted_text(query);
        self.filter_lower = clean.trim().to_lowercase();
        self.filter_query = clean;
        self.scroll_offset = 0;
        self.rebuild_visible_rows();
        Ok(())
    }

    /// Clears the active filter box query.
    pub fn clear_filter(&mut self) {
        if !self.filter_query.is_empty() {
            self.filter_query.clear();
            self.filter_lower.clear();
            self.scroll_offset = 0;
            self.rebuild_visible_rows();
        }
    }

    /// Scrolls the virtualised window to `offset` (clamped safely to the visible range).
    pub fn scroll_to(&mut self, offset: usize) {
        self.scroll_offset = offset;
        self.clamp_scroll();
    }

    /// Replaces the selection with a single entity and focuses it.
    pub fn select_single(&mut self, entity_id: &TreeEntityId) -> Result<(), ElTreeError> {
        if !self.index_by_id.contains_key(entity_id) {
            return Err(ElTreeError::UnknownEntity(entity_id.as_str().to_string()));
        }
        self.selected.clear();
        self.selected.insert(entity_id.clone());
        self.focused = Some(entity_id.clone());
        Ok(())
    }

    /// Toggles membership of `entity_id` in the multi-selection set.
    pub fn toggle_select(&mut self, entity_id: &TreeEntityId) -> Result<bool, ElTreeError> {
        if !self.index_by_id.contains_key(entity_id) {
            return Err(ElTreeError::UnknownEntity(entity_id.as_str().to_string()));
        }
        self.focused = Some(entity_id.clone());
        if self.selected.contains(entity_id) {
            self.selected.remove(entity_id);
            Ok(false)
        } else {
            self.selected.insert(entity_id.clone());
            Ok(true)
        }
    }

    /// Selects the inclusive range of currently visible rows between `anchor` and `target`.
    pub fn select_range(&mut self, anchor: &TreeEntityId, target: &TreeEntityId) -> Result<usize, ElTreeError> {
        let Some(a_pos) = self.visible_pos_of(anchor) else {
            return Err(ElTreeError::UnknownEntity(anchor.as_str().to_string()));
        };
        let Some(t_pos) = self.visible_pos_of(target) else {
            return Err(ElTreeError::UnknownEntity(target.as_str().to_string()));
        };
        let (lo, hi) = if a_pos <= t_pos { (a_pos, t_pos) } else { (t_pos, a_pos) };
        self.selected.clear();
        for row_ref in self.visible_rows.iter().take(hi.saturating_add(1)).skip(lo) {
            if let Some(node) = self.nodes.get(row_ref.node_idx) {
                self.selected.insert(node.entity_id.clone());
            }
        }
        self.focused = Some(target.clone());
        Ok(self.selected.len())
    }

    /// Processes a keyboard navigation key against the flattened visible tree (`AC-1`).
    pub fn handle_key(&mut self, key: TreeKey) -> Option<TreeEntityId> {
        if self.visible_rows.is_empty() {
            return None;
        }
        let cur_pos = self.focused.as_ref().and_then(|id| self.visible_pos_of(id)).unwrap_or(0);
        let max_idx = self.visible_rows.len().saturating_sub(1);
        match key {
            TreeKey::Down => {
                let next = cur_pos.saturating_add(1).min(max_idx);
                self.focus_visible_pos(next);
            }
            TreeKey::Up => {
                let next = cur_pos.saturating_sub(1);
                self.focus_visible_pos(next);
            }
            TreeKey::Home => {
                self.focus_visible_pos(0);
            }
            TreeKey::End => {
                self.focus_visible_pos(max_idx);
            }
            TreeKey::PageDown => {
                let next = cur_pos.saturating_add(self.max_visible_rows).min(max_idx);
                self.focus_visible_pos(next);
            }
            TreeKey::PageUp => {
                let next = cur_pos.saturating_sub(self.max_visible_rows);
                self.focus_visible_pos(next);
            }
            TreeKey::Right => {
                if let Some(&row) = self.visible_rows.get(cur_pos) {
                    if self.focused.is_none() {
                        self.focus_visible_pos(cur_pos);
                    }
                    if row.has_children {
                        if !row.is_expanded {
                            if let Some(id) = self.nodes.get(row.node_idx).map(|n| n.entity_id.clone()) {
                                self.expanded.insert(id);
                                self.rebuild_visible_rows();
                            }
                        } else if cur_pos < max_idx {
                            self.focus_visible_pos(cur_pos.saturating_add(1));
                        }
                    }
                }
            }
            TreeKey::Left => {
                if let Some(&row) = self.visible_rows.get(cur_pos) {
                    if self.focused.is_none() {
                        self.focus_visible_pos(cur_pos);
                    }
                    if let Some(node) = self.nodes.get(row.node_idx) {
                        if row.has_children && row.is_expanded && self.filter_lower.is_empty() {
                            let id = node.entity_id.clone();
                            self.expanded.remove(&id);
                            self.rebuild_visible_rows();
                        } else if let Some(parent_id) = node.parent_id.clone() {
                            if let Some(p_pos) = self.visible_pos_of(&parent_id) {
                                self.focus_visible_pos(p_pos);
                            }
                        }
                    }
                }
            }
            TreeKey::ToggleSelect => {
                if let Some(id) =
                    self.visible_rows.get(cur_pos).and_then(|r| self.nodes.get(r.node_idx)).map(|n| n.entity_id.clone())
                {
                    let _ = self.toggle_select(&id);
                }
            }
            TreeKey::ToggleExpand => {
                if let Some(&row) = self.visible_rows.get(cur_pos) {
                    if self.focused.is_none() {
                        self.focus_visible_pos(cur_pos);
                    }
                    if row.has_children {
                        if let Some(id) = self.nodes.get(row.node_idx).map(|n| n.entity_id.clone()) {
                            let _ = self.toggle_expand(&id);
                        }
                    }
                }
            }
        }
        self.focused.clone()
    }

    /// Reads the [`TreeRowModel`] at `visible_idx`, enriched with [`ReadOnlyInfo`].
    pub fn visible_row_model(&self, visible_idx: usize, read_only_info: &dyn ReadOnlyInfo) -> Option<TreeRowModel> {
        let row_ref = self.visible_rows.get(visible_idx)?;
        let node = self.nodes.get(row_ref.node_idx)?;
        Some(self.build_row_model(node, row_ref.depth, row_ref.is_expanded, read_only_info))
    }

    /// Reads the [`TreeRowModel`] for a specific `entity_id`, enriched with [`ReadOnlyInfo`].
    pub fn row_model(&self, entity_id: &TreeEntityId, read_only_info: &dyn ReadOnlyInfo) -> Option<TreeRowModel> {
        let &idx = self.index_by_id.get(entity_id)?;
        let node = self.nodes.get(idx)?;
        let depth = self.node_depth(idx);
        let is_expanded = self.expanded.contains(entity_id);
        Some(self.build_row_model(node, depth, is_expanded, read_only_info))
    }

    fn build_row_model(
        &self,
        node: &TreeNode,
        depth: usize,
        is_expanded: bool,
        read_only_info: &dyn ReadOnlyInfo,
    ) -> TreeRowModel {
        TreeRowModel {
            entity_id: node.entity_id.clone(),
            parent_id: node.parent_id.clone(),
            kind: node.kind.clone(),
            name: node.name.clone(),
            notes: node.notes.clone(),
            tags: node.tags.clone(),
            status: node.status,
            visible: node.visible,
            depth,
            children_count: node.children.len(),
            is_expanded,
            is_selected: self.selected.contains(&node.entity_id),
            read_only: read_only_info.read_only(&node.entity_id),
        }
    }

    // ---- Bus-Only Command Submissions (REQ-001, REQ-005, AC-2, AC-4, AC-5) ----

    /// Submits a rename command through [`ShellBus`] (`REQ-001`, `AC-2`).
    ///
    /// - Refuses read-only entities with [`ElTreeError::ReadOnlyBlocked`] without touching `bus` (`AC-4`).
    /// - Never mutates local tree state; the tree updates only on the next change batch (`AC-2`).
    pub fn submit_rename(
        &self,
        entity_id: &TreeEntityId,
        new_name: &str,
        read_only_info: &dyn ReadOnlyInfo,
        bus: &mut ShellBus,
    ) -> Result<TreeCommandSubmission, ElTreeError> {
        let node = self.require_node(entity_id)?;
        ensure_editable(entity_id, read_only_info)?;
        validate_rename_text(new_name)?;
        let cmd = self.routing.commands_for(&node.kind).rename.clone();
        let mut params = BTreeMap::new();
        params.insert("id".to_string(), CValue::Str(entity_id.as_str().to_string()));
        params.insert("name".to_string(), CValue::Str(new_name.to_string()));
        Ok(dispatch_bus_command(cmd, vec![entity_id.clone()], CValue::Obj(params), bus))
    }

    /// Submits a drag-to-reorder / drag-to-move command (`project.move_element@1` or owning
    /// domain override) through [`ShellBus`] (`REQ-001`).
    ///
    /// Fails closed if `entity_ids` is empty, contains duplicates, targets an entity inside the
    /// moved subtree (would create a cycle), mixes different owning move commands, or includes
    /// any read-only entity (source or target parent).
    pub fn submit_move(
        &self,
        entity_ids: &[TreeEntityId],
        target_parent: &TreeEntityId,
        read_only_info: &dyn ReadOnlyInfo,
        bus: &mut ShellBus,
    ) -> Result<TreeCommandSubmission, ElTreeError> {
        if entity_ids.is_empty() || entity_ids.len() > MAX_BATCH_ENTITIES {
            return Err(ElTreeError::InvalidMove(format!(
                "move requires 1..={MAX_BATCH_ENTITIES} entities, got {}",
                entity_ids.len()
            )));
        }
        let target_idx = self.require_node_idx(target_parent)?;
        ensure_editable(target_parent, read_only_info)?;

        let mut seen = BTreeSet::new();
        let mut batch_cmd: Option<CommandId> = None;
        for id in entity_ids {
            if !seen.insert(id) {
                return Err(ElTreeError::InvalidMove(format!("duplicate entity '{id}' in move batch")));
            }
            let src_idx = self.require_node_idx(id)?;
            ensure_editable(id, read_only_info)?;
            if src_idx == target_idx || self.is_ancestor(src_idx, target_idx) {
                return Err(ElTreeError::InvalidMove(format!(
                    "cannot move '{id}' into itself or descendant '{target_parent}'"
                )));
            }
            let src_node =
                self.nodes.get(src_idx).ok_or_else(|| ElTreeError::UnknownEntity(id.as_str().to_string()))?;
            let cmd_for_item = &self.routing.commands_for(&src_node.kind).move_element;
            match &batch_cmd {
                None => batch_cmd = Some(cmd_for_item.clone()),
                Some(prev) if prev != cmd_for_item => {
                    return Err(ElTreeError::InvalidMove(format!(
                        "move batch mixes owning commands '{}' and '{}'",
                        prev.as_str(),
                        cmd_for_item.as_str()
                    )));
                }
                Some(_) => {}
            }
        }
        let cmd = batch_cmd.unwrap_or_else(|| parse_cmd_id_const(PROJECT_MOVE_ELEMENT_CMD));
        let mut params = BTreeMap::new();
        params.insert(
            "ids".to_string(),
            CValue::Arr(entity_ids.iter().map(|id| CValue::Str(id.as_str().to_string())).collect()),
        );
        params.insert("to".to_string(), CValue::Str(target_parent.as_str().to_string()));
        Ok(dispatch_bus_command(cmd, entity_ids.to_vec(), CValue::Obj(params), bus))
    }

    /// Submits a regroup / create-group command (`project.create_group@1` or owning domain
    /// override for `parent`'s [`ElementKind`]) through [`ShellBus`] (`REQ-001`). Fails closed
    /// if `parent` is unknown or read-only, or if `group_name` violates untrusted-name bounds.
    pub fn submit_create_group(
        &self,
        group_name: &str,
        parent: Option<&TreeEntityId>,
        read_only_info: &dyn ReadOnlyInfo,
        bus: &mut ShellBus,
    ) -> Result<TreeCommandSubmission, ElTreeError> {
        validate_rename_text(group_name)?;
        let mut entities = Vec::new();
        let mut params = BTreeMap::new();
        params.insert("name".to_string(), CValue::Str(group_name.to_string()));
        let cmd = if let Some(pid) = parent {
            let parent_node = self.require_node(pid)?;
            ensure_editable(pid, read_only_info)?;
            params.insert("parent".to_string(), CValue::Str(pid.as_str().to_string()));
            entities.push(pid.clone());
            self.routing.commands_for(&parent_node.kind).create_group.clone()
        } else {
            self.routing.commands_for(&ElementKind::Group).create_group.clone()
        };
        Ok(dispatch_bus_command(cmd, entities, CValue::Obj(params), bus))
    }

    /// Submits a delete command through [`ShellBus`] (`REQ-001`), failing closed if any entity
    /// (or any descendant inside its subtree) is read-only (`REQ-005`), or if the batch mixes
    /// distinct owning delete commands.
    pub fn submit_delete(
        &self,
        entity_ids: &[TreeEntityId],
        read_only_info: &dyn ReadOnlyInfo,
        bus: &mut ShellBus,
    ) -> Result<TreeCommandSubmission, ElTreeError> {
        if entity_ids.is_empty() || entity_ids.len() > MAX_BATCH_ENTITIES {
            return Err(ElTreeError::InvalidMove(format!(
                "delete requires 1..={MAX_BATCH_ENTITIES} entities, got {}",
                entity_ids.len()
            )));
        }
        let mut seen = BTreeSet::new();
        let mut batch_cmd: Option<CommandId> = None;
        let mut checked_subtrees: BTreeSet<usize> = BTreeSet::new();
        for id in entity_ids {
            if !seen.insert(id) {
                return Err(ElTreeError::InvalidMove(format!("duplicate entity '{id}' in delete batch")));
            }
            let root_idx = self.require_node_idx(id)?;
            let node = self.nodes.get(root_idx).ok_or_else(|| ElTreeError::UnknownEntity(id.as_str().to_string()))?;
            // Fail closed if either the entity or any descendant in its subtree is read-only.
            let mut stack = vec![root_idx];
            while let Some(cur_idx) = stack.pop() {
                if !checked_subtrees.insert(cur_idx) {
                    continue;
                }
                if let Some(cur_node) = self.nodes.get(cur_idx) {
                    ensure_editable(&cur_node.entity_id, read_only_info)?;
                    for &child_idx in &cur_node.children {
                        stack.push(child_idx);
                    }
                }
            }
            let cmd_for_item = &self.routing.commands_for(&node.kind).delete;
            match &batch_cmd {
                None => batch_cmd = Some(cmd_for_item.clone()),
                Some(prev) if prev != cmd_for_item => {
                    return Err(ElTreeError::InvalidMove(format!(
                        "delete batch mixes owning commands '{}' and '{}'",
                        prev.as_str(),
                        cmd_for_item.as_str()
                    )));
                }
                Some(_) => {}
            }
        }
        let cmd = batch_cmd.unwrap_or_else(|| parse_cmd_id_const(DEFAULT_DELETE_ELEMENT_CMD));
        let mut params = BTreeMap::new();
        params.insert(
            "ids".to_string(),
            CValue::Arr(entity_ids.iter().map(|id| CValue::Str(id.as_str().to_string())).collect()),
        );
        Ok(dispatch_bus_command(cmd, entity_ids.to_vec(), CValue::Obj(params), bus))
    }

    /// Submits `view.set_visibility@1` through [`ShellBus`] (`REQ-001`, `REQ-006`, `AC-5`).
    ///
    /// Viewer visibility is view state (not a document edit), so it remains permitted even on
    /// read-only elements. Never mutates local `visible` flags until the next change batch arrives.
    pub fn submit_visibility(
        &self,
        entity_ids: &[TreeEntityId],
        op: VisibilityOp,
        viewport: Option<&str>,
        bus: &mut ShellBus,
    ) -> Result<TreeCommandSubmission, ElTreeError> {
        if entity_ids.is_empty() || entity_ids.len() > MAX_BATCH_ENTITIES {
            return Err(ElTreeError::InvalidMove(format!(
                "visibility op requires 1..={MAX_BATCH_ENTITIES} entities, got {}",
                entity_ids.len()
            )));
        }
        let vp = match viewport {
            Some(v) => validate_viewport_id(v)?,
            None => self.default_viewport.clone(),
        };
        let mut seen = BTreeSet::new();
        for id in entity_ids {
            if !seen.insert(id) {
                return Err(ElTreeError::InvalidMove(format!("duplicate entity '{id}' in visibility batch")));
            }
            let _ = self.require_node(id)?;
        }
        let mut op_obj = BTreeMap::new();
        op_obj.insert("kind".to_string(), CValue::Str(op.as_str().to_string()));
        op_obj.insert(
            "entities".to_string(),
            CValue::Arr(entity_ids.iter().map(|id| CValue::Str(id.as_str().to_string())).collect()),
        );
        let mut params = BTreeMap::new();
        params.insert("viewport".to_string(), CValue::Str(vp));
        params.insert("op".to_string(), CValue::Obj(op_obj));
        let cmd = parse_cmd_id_const(VIEW_SET_VISIBILITY_CMD);
        Ok(dispatch_bus_command(cmd, entity_ids.to_vec(), CValue::Obj(params), bus))
    }

    /// Convenience helper toggling the visibility eye for a single entity via `view.set_visibility@1`.
    pub fn toggle_visibility(
        &self,
        entity_id: &TreeEntityId,
        viewport: Option<&str>,
        bus: &mut ShellBus,
    ) -> Result<TreeCommandSubmission, ElTreeError> {
        let node = self.require_node(entity_id)?;
        let op = if node.visible { VisibilityOp::Hide } else { VisibilityOp::Show };
        self.submit_visibility(std::slice::from_ref(entity_id), op, viewport, bus)
    }

    // ---- Registry-Generated Context Menu (Scope, REQ-005, REQ-006) ----

    /// Builds deterministic context-menu actions for `entity_id` localized through the bundled
    /// English catalog, combining owning commands, `view.set_visibility@1`, and GUI-visible
    /// commands in `manifest` matching the element kind.
    pub fn context_menu_for(
        &self,
        entity_id: &TreeEntityId,
        read_only_info: &dyn ReadOnlyInfo,
        manifest: Option<&Projection>,
    ) -> Result<Vec<TreeContextAction>, ElTreeError> {
        let english = CatalogUiText::bundled_english();
        self.context_menu_for_localized(entity_id, read_only_info, manifest, &english)
    }

    /// Builds deterministic context-menu actions for `entity_id` localized through `ui_text`
    /// (`VIZ.SHELL.THEME.L10N` `REQ-001`), combining owning commands, `view.set_visibility@1`,
    /// and GUI-visible non-hidden/non-removed commands in `manifest` matching the element kind.
    pub fn context_menu_for_localized(
        &self,
        entity_id: &TreeEntityId,
        read_only_info: &dyn ReadOnlyInfo,
        manifest: Option<&Projection>,
        ui_text: &dyn UiText,
    ) -> Result<Vec<TreeContextAction>, ElTreeError> {
        let node = self.require_node(entity_id)?;
        let ro_badge = read_only_info.read_only(entity_id);
        let ro_reason = ro_badge.as_ref().map(|b| b.reason.as_str());
        let editable = ro_badge.is_none();
        let cmds = self.routing.commands_for(&node.kind);
        let visib_cmd = parse_cmd_id_const(VIEW_SET_VISIBILITY_CMD);
        let empty_args = Args::new();
        let vis_msg = parse_msg_id_const(if node.visible { MSG_TREE_ACTION_HIDE } else { MSG_TREE_ACTION_SHOW });

        let mut actions = vec![
            TreeContextAction {
                key: "visibility".to_string(),
                label: ui_text.message(&vis_msg, &empty_args).into_owned(),
                command: visib_cmd.clone(),
                enabled: true,
                disabled_reason: None,
            },
            TreeContextAction {
                key: "isolate".to_string(),
                label: ui_text.message(&parse_msg_id_const(MSG_TREE_ACTION_ISOLATE), &empty_args).into_owned(),
                command: visib_cmd,
                enabled: true,
                disabled_reason: None,
            },
            TreeContextAction {
                key: "rename".to_string(),
                label: ui_text.message(&parse_msg_id_const(MSG_TREE_ACTION_RENAME), &empty_args).into_owned(),
                command: cmds.rename.clone(),
                enabled: editable,
                disabled_reason: ro_reason.map(str::to_string),
            },
            TreeContextAction {
                key: "move".to_string(),
                label: ui_text.message(&parse_msg_id_const(MSG_TREE_ACTION_MOVE), &empty_args).into_owned(),
                command: cmds.move_element.clone(),
                enabled: editable,
                disabled_reason: ro_reason.map(str::to_string),
            },
            TreeContextAction {
                key: "regroup".to_string(),
                label: ui_text.message(&parse_msg_id_const(MSG_TREE_ACTION_REGROUP), &empty_args).into_owned(),
                command: cmds.create_group.clone(),
                enabled: editable,
                disabled_reason: ro_reason.map(str::to_string),
            },
            TreeContextAction {
                key: "delete".to_string(),
                label: ui_text.message(&parse_msg_id_const(MSG_TREE_ACTION_DELETE), &empty_args).into_owned(),
                command: cmds.delete.clone(),
                enabled: editable,
                disabled_reason: ro_reason.map(str::to_string),
            },
        ];

        if let Some(proj) = manifest {
            actions.extend(self.collect_manifest_extra_actions(node, editable, ro_reason, proj));
        }
        Ok(actions)
    }

    fn collect_manifest_extra_actions(
        &self,
        node: &TreeNode,
        editable: bool,
        ro_reason: Option<&str>,
        proj: &Projection,
    ) -> Vec<TreeContextAction> {
        let cmds = self.routing.commands_for(&node.kind);
        let mut seen_cmds: BTreeSet<&str> = BTreeSet::new();
        seen_cmds.insert(VIEW_SET_VISIBILITY_CMD);
        seen_cmds.insert(cmds.rename.as_str());
        seen_cmds.insert(cmds.move_element.as_str());
        seen_cmds.insert(cmds.create_group.as_str());
        seen_cmds.insert(cmds.delete.as_str());

        let mut used_keys: BTreeSet<String> = BTreeSet::new();
        for reserved in ["status", "visibility", "isolate", "readonly", "rename", "move", "regroup", "delete", "notes"]
        {
            used_keys.insert(reserved.to_string());
        }

        let kind_prefix = format!("{}.", node.kind.as_str());
        let cap = MAX_CONTEXT_ACTIONS.saturating_sub(6);
        let mut out = Vec::new();
        for def in &proj.commands {
            if out.len() >= cap {
                break;
            }
            // Fail closed: only GUI-exposed, active/deprecated (or unspecified) lifecycle commands enter GUI menus.
            if !def.exposure.iter().any(|surface| surface == "gui") {
                continue;
            }
            if !matches!(def.lifecycle.as_deref(), None | Some("active" | "deprecated")) {
                continue;
            }
            let cmd_str = def.command_id.as_str();
            if !cmd_str.starts_with(&kind_prefix) || !seen_cmds.insert(cmd_str) {
                continue;
            }
            // Fail closed on read-only rows: only pure read/view classes (`R0`, `R1`) stay enabled.
            let read_only_safe = matches!(def.side_effect, fid_types::SideEffect::R0 | fid_types::SideEffect::R1);
            let enabled = read_only_safe || editable;
            let disabled_reason = if enabled { None } else { ro_reason.map(str::to_string) };
            let trimmed_title = def.help.title.trim();
            let raw_title = if trimmed_title.is_empty() { cmd_str } else { trimmed_title };
            let key = manifest_action_key(cmd_str, &mut used_keys);
            out.push(TreeContextAction {
                key,
                label: sanitize_untrusted_text(&truncate_bytes(raw_title, MAX_METADATA_TEXT_BYTES)),
                command: def.command_id.clone(),
                enabled,
                disabled_reason,
            });
        }
        out
    }

    // ---- Toolkit-Neutral PanelUi Rendering (REQ-002..REQ-006, AC-3..AC-5) ----

    /// Renders the element tree panel into `ui` behind `PanelUi` (`D-055`), emitting ONLY the
    /// virtualised visible scroll window so 10k-item scroll/filter frames stay far under 33 ms.
    ///
    /// Panel chrome lives under `viz.tree/@chrome/...` and the tree container under
    /// `viz.tree/@elements` (`@` is forbidden in [`TreeEntityId`]), guaranteeing zero widget-ID
    /// collisions with row widgets `viz.tree/<entity_id>` (`REQ-006`, `AC-5`).
    pub fn render(&self, ui: &mut PanelUi, read_only_info: &dyn ReadOnlyInfo, manifest: Option<&Projection>) {
        let title_msg = parse_msg_id_const(MSG_TREE_TITLE);
        let elements_msg = parse_msg_id_const(MSG_TREE_ELEMENTS);
        let summary_msg = parse_msg_id_const(MSG_TREE_SUMMARY);
        let empty_msg = parse_msg_id_const(MSG_TREE_EMPTY);
        let filter_lbl_msg = parse_msg_id_const(MSG_TREE_FILTER_LABEL);
        let clear_filter_msg = parse_msg_id_const(MSG_TREE_CLEAR_FILTER);
        let expand_all_msg = parse_msg_id_const(MSG_TREE_EXPAND_ALL);
        let collapse_all_msg = parse_msg_id_const(MSG_TREE_COLLAPSE_ALL);
        let show_msg = parse_msg_id_const(MSG_TREE_ACTION_SHOW);
        let hide_msg = parse_msg_id_const(MSG_TREE_ACTION_HIDE);
        let isolate_msg = parse_msg_id_const(MSG_TREE_ACTION_ISOLATE);
        let rename_msg = parse_msg_id_const(MSG_TREE_ACTION_RENAME);
        let move_msg = parse_msg_id_const(MSG_TREE_ACTION_MOVE);
        let regroup_msg = parse_msg_id_const(MSG_TREE_ACTION_REGROUP);
        let delete_msg = parse_msg_id_const(MSG_TREE_ACTION_DELETE);
        let readonly_msg = parse_msg_id_const(MSG_TREE_READONLY_BADGE);

        let visib_cmd = parse_cmd_id_const(VIEW_SET_VISIBILITY_CMD);
        let total = self.nodes.len();
        let visible = self.visible_rows.len();

        ui.with_scope("@chrome", |chrome| {
            chrome.heading("title", title_msg, None);

            let summary_args = Args::new()
                .with_ui_number("visible", UiNumber::Count(i64::try_from(visible).unwrap_or(i64::MAX)))
                .with_ui_number("total", UiNumber::Count(i64::try_from(total).unwrap_or(i64::MAX)));
            let summary_lbl = chrome.message(&summary_msg, &summary_args);
            chrome.ax_live_status("summary", summary_lbl, LiveRegion::Polite);

            let filter_state = if self.filter_query.is_empty() {
                "empty".to_string()
            } else {
                format!("query={}", sanitize_untrusted_text(&self.filter_query))
            };
            chrome.ax_group("toolbar", filter_lbl_msg.clone(), &filter_state, |bar| {
                bar.ax_text_field("filter", filter_lbl_msg, &self.filter_query, false, false, None);
                if !self.filter_query.is_empty() {
                    bar.ax_button_described(
                        "clear_filter",
                        clear_filter_msg,
                        None,
                        None,
                        None,
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceRaised,
                        "enabled",
                    );
                }
                bar.ax_button_described(
                    "expand_all",
                    expand_all_msg,
                    None,
                    None,
                    None,
                    UiStyleToken::TextPrimary,
                    UiStyleToken::SurfaceRaised,
                    "enabled",
                );
                bar.ax_button_described(
                    "collapse_all",
                    collapse_all_msg,
                    None,
                    None,
                    None,
                    UiStyleToken::TextPrimary,
                    UiStyleToken::SurfaceRaised,
                    "enabled",
                );
            });

            if visible == 0 {
                chrome.text("empty", empty_msg, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            }
        });

        if visible == 0 {
            return;
        }

        let (start, count) = self.visible_window();
        let tree_state = format!("visible={visible}, total={total}, offset={start}, window={count}");

        ui.tree("@elements", elements_msg, &tree_state, |tree| {
            for row_ref in self.visible_rows.iter().skip(start).take(count) {
                let Some(node) = self.nodes.get(row_ref.node_idx) else {
                    continue;
                };
                let id_str = node.entity_id.as_str();
                let is_selected = self.selected.contains(&node.entity_id);
                let is_focused = self.focused.as_ref() == Some(&node.entity_id);
                let expanded_opt = if row_ref.has_children { Some(row_ref.is_expanded) } else { None };
                let ro_badge = read_only_info.read_only(&node.entity_id);
                let is_read_only = ro_badge.is_some();
                let ro_reason = ro_badge.as_ref().map(|b| b.reason.as_str());
                let cmds = self.routing.commands_for(&node.kind);

                let row_state = format!(
                    "kind={}, status={}, visible={}, children={}, selected={}, focused={}, readonly={}",
                    node.kind.as_str(),
                    node.status.glyph_id(),
                    node.visible,
                    node.children.len(),
                    is_selected,
                    is_focused,
                    is_read_only
                );
                let pos = Some(AxPositionMeta {
                    level: u32::try_from(row_ref.depth.saturating_add(1)).ok(),
                    position_in_set: Some(row_ref.pos_in_set),
                    size_of_set: Some(row_ref.set_size),
                    ..AxPositionMeta::default()
                });
                let accessible_name = if node.name.as_str().trim().is_empty() {
                    UntrustedText::from_content(id_str)
                } else {
                    node.name.clone()
                };

                // Exact widget ID `viz.tree/<entity_id>` with role `TreeItem` and `entity_id` attr (`REQ-006`, `AC-5`).
                tree.ax_tree_item_container(
                    id_str,
                    accessible_name,
                    is_selected,
                    expanded_opt,
                    is_read_only,
                    id_str,
                    ro_reason,
                    pos,
                    &row_state,
                    |row_ui| {
                        // 1. Locked status chip carrying icon, pattern, and text (`REQ-004`).
                        row_ui.status_chip_with_pattern(
                            "status",
                            node.status.glyph_id(),
                            node.status.pattern_id(),
                            parse_msg_id_const(node.status.message_key()),
                            node.status.style_token(),
                            UiStyleToken::SurfaceRaised,
                        );

                        // 2. Visibility eye action carrying `command = view.set_visibility@1` (`AC-5`).
                        let vis_lbl = if node.visible { hide_msg.clone() } else { show_msg.clone() };
                        let vis_state = if node.visible { "visible" } else { "hidden" };
                        row_ui.ax_action_button(
                            "visibility",
                            vis_lbl,
                            visib_cmd.clone(),
                            Some(id_str),
                            true,
                            None,
                            UiStyleToken::TextPrimary,
                            UiStyleToken::SurfaceRaised,
                            vis_state,
                        );

                        // 3. Isolate action (`view.set_visibility@1`).
                        row_ui.ax_action_button(
                            "isolate",
                            isolate_msg.clone(),
                            visib_cmd.clone(),
                            Some(id_str),
                            true,
                            None,
                            UiStyleToken::TextPrimary,
                            UiStyleToken::SurfaceRaised,
                            "enabled",
                        );

                        // 4. Optional read-only provenance badge (`REQ-005`, `AC-4`).
                        if let Some(ref badge) = ro_badge {
                            let badge_args = Args::new()
                                .with_text("command", badge.creating_command.as_str())
                                .with_text("principal", badge.author_principal.as_str())
                                .with_text("entry", badge.journal_entry.as_str());
                            let badge_lbl = row_ui.message(&readonly_msg, &badge_args);
                            row_ui.ax_status_chip_described(
                                "readonly",
                                "",
                                badge_lbl,
                                UiStyleToken::TextSecondary,
                                UiStyleToken::SurfaceSunken,
                                None,
                                Some(&badge.reason),
                                LiveRegion::Off,
                                None,
                                "readonly",
                            );
                        }

                        // 5. Owning edit actions (disabled with read-only reason when read-only, `AC-4`).
                        let edit_state = if is_read_only { "disabled, readonly" } else { "enabled" };
                        row_ui.ax_action_button(
                            "rename",
                            rename_msg.clone(),
                            cmds.rename.clone(),
                            Some(id_str),
                            !is_read_only,
                            ro_reason,
                            UiStyleToken::TextPrimary,
                            UiStyleToken::SurfaceRaised,
                            edit_state,
                        );
                        row_ui.ax_action_button(
                            "move",
                            move_msg.clone(),
                            cmds.move_element.clone(),
                            Some(id_str),
                            !is_read_only,
                            ro_reason,
                            UiStyleToken::TextPrimary,
                            UiStyleToken::SurfaceRaised,
                            edit_state,
                        );
                        row_ui.ax_action_button(
                            "regroup",
                            regroup_msg.clone(),
                            cmds.create_group.clone(),
                            Some(id_str),
                            !is_read_only,
                            ro_reason,
                            UiStyleToken::TextPrimary,
                            UiStyleToken::SurfaceRaised,
                            edit_state,
                        );
                        row_ui.ax_action_button(
                            "delete",
                            delete_msg.clone(),
                            cmds.delete.clone(),
                            Some(id_str),
                            !is_read_only,
                            ro_reason,
                            UiStyleToken::TextPrimary,
                            UiStyleToken::SurfaceRaised,
                            edit_state,
                        );

                        // 6. Optional manifest-driven GUI domain context actions (`REQ-006`).
                        if let Some(proj) = manifest {
                            for act in self.collect_manifest_extra_actions(node, !is_read_only, ro_reason, proj) {
                                row_ui.ax_action_button(
                                    &act.key,
                                    UntrustedText::from_content(&act.label),
                                    act.command,
                                    Some(id_str),
                                    act.enabled,
                                    act.disabled_reason.as_deref(),
                                    UiStyleToken::TextPrimary,
                                    UiStyleToken::SurfaceRaised,
                                    if act.enabled { "enabled" } else { "disabled, readonly" },
                                );
                            }
                        }

                        // 7. Untrusted plain-text notes & tags (`REQ-003`, never links or markup; skip blank text to avoid EmptyAccessibleName).
                        if let Some(ref notes) = node.notes {
                            if !notes.as_str().trim().is_empty() {
                                row_ui.text(
                                    "notes",
                                    notes.clone(),
                                    UiStyleToken::TextSecondary,
                                    UiStyleToken::SurfaceRaised,
                                );
                            }
                        }
                        for (t_idx, tag) in node.tags.iter().enumerate() {
                            if !tag.as_str().trim().is_empty() {
                                row_ui.text(
                                    &format!("tag_{t_idx}"),
                                    tag.clone(),
                                    UiStyleToken::TextSecondary,
                                    UiStyleToken::SurfaceSunken,
                                );
                            }
                        }
                    },
                );
            }
        });
    }

    // ---- Internal Indexing & Flattening ----

    fn require_node_idx(&self, entity_id: &TreeEntityId) -> Result<usize, ElTreeError> {
        self.index_by_id
            .get(entity_id)
            .copied()
            .ok_or_else(|| ElTreeError::UnknownEntity(entity_id.as_str().to_string()))
    }

    fn require_node(&self, entity_id: &TreeEntityId) -> Result<&TreeNode, ElTreeError> {
        let idx = self.require_node_idx(entity_id)?;
        self.nodes.get(idx).ok_or_else(|| ElTreeError::UnknownEntity(entity_id.as_str().to_string()))
    }

    fn is_ancestor(&self, ancestor_idx: usize, mut cur_idx: usize) -> bool {
        let mut steps = 0usize;
        while let Some(p_idx) = self.nodes.get(cur_idx).and_then(|n| n.parent_idx) {
            if p_idx == ancestor_idx {
                return true;
            }
            cur_idx = p_idx;
            steps = steps.saturating_add(1);
            if steps > self.nodes.len() {
                break;
            }
        }
        false
    }

    fn node_depth(&self, mut cur_idx: usize) -> usize {
        let mut depth = 0usize;
        while let Some(p_idx) = self.nodes.get(cur_idx).and_then(|n| n.parent_idx) {
            depth = depth.saturating_add(1);
            cur_idx = p_idx;
            if depth > self.nodes.len() {
                break;
            }
        }
        depth
    }

    fn visible_pos_of(&self, entity_id: &TreeEntityId) -> Option<usize> {
        let &target_idx = self.index_by_id.get(entity_id)?;
        self.visible_rows.iter().position(|r| r.node_idx == target_idx)
    }

    fn focus_visible_pos(&mut self, pos: usize) {
        if let Some(row) = self.visible_rows.get(pos) {
            if let Some(node) = self.nodes.get(row.node_idx) {
                self.focused = Some(node.entity_id.clone());
                if pos < self.scroll_offset {
                    self.scroll_offset = pos;
                } else if pos >= self.scroll_offset.saturating_add(self.max_visible_rows) {
                    self.scroll_offset = pos.saturating_add(1).saturating_sub(self.max_visible_rows);
                }
            }
        }
    }

    fn clamp_scroll(&mut self) {
        if self.visible_rows.is_empty() {
            self.scroll_offset = 0;
        } else {
            let max_start = self.visible_rows.len().saturating_sub(1);
            if self.scroll_offset > max_start {
                self.scroll_offset = max_start;
            }
        }
    }

    fn rebuild_visible_rows(&mut self) {
        self.visible_rows.clear();
        if self.nodes.is_empty() {
            self.scroll_offset = 0;
            return;
        }

        let filtering = !self.filter_lower.is_empty();
        let include_mask: Option<Vec<bool>> = if filtering {
            let mut mask = vec![false; self.nodes.len()];
            for (idx, node) in self.nodes.iter().enumerate() {
                if node.search_haystack.contains(&self.filter_lower) {
                    let mut walk = Some(idx);
                    let mut steps = 0usize;
                    while let Some(cur) = walk {
                        let Some(flag) = mask.get_mut(cur) else {
                            break;
                        };
                        if *flag {
                            break;
                        }
                        *flag = true;
                        walk = self.nodes.get(cur).and_then(|n| n.parent_idx);
                        steps = steps.saturating_add(1);
                        if steps > self.nodes.len() {
                            break;
                        }
                    }
                }
            }
            Some(mask)
        } else {
            None
        };

        // Iterative pre-order DFS (`Vec` stack; zero recursion).
        let mut stack: Vec<(usize, usize, u32, u32)> = Vec::with_capacity(64);
        let root_count = match include_mask.as_deref() {
            Some(m) => self.roots.iter().filter(|&&r| m.get(r).copied().unwrap_or(false)).count(),
            None => self.roots.len(),
        };
        let root_set_size = u32::try_from(root_count).unwrap_or(u32::MAX);
        let mut root_pos = root_count;
        for &r_idx in self.roots.iter().rev() {
            if include_mask.as_deref().is_some_and(|m| !m.get(r_idx).copied().unwrap_or(false)) {
                continue;
            }
            stack.push((r_idx, 0, u32::try_from(root_pos).unwrap_or(u32::MAX), root_set_size));
            root_pos = root_pos.saturating_sub(1);
        }

        while let Some((node_idx, depth, pos_in_set, set_size)) = stack.pop() {
            let Some(node) = self.nodes.get(node_idx) else {
                continue;
            };
            let has_children = match include_mask.as_deref() {
                Some(m) => node.children.iter().any(|&c| m.get(c).copied().unwrap_or(false)),
                None => !node.children.is_empty(),
            };
            let is_expanded = if filtering { has_children } else { self.expanded.contains(&node.entity_id) };
            self.visible_rows.push(VisibleRowRef { node_idx, depth, has_children, is_expanded, pos_in_set, set_size });

            if has_children && is_expanded {
                let child_count = match include_mask.as_deref() {
                    Some(m) => node.children.iter().filter(|&&c| m.get(c).copied().unwrap_or(false)).count(),
                    None => node.children.len(),
                };
                let child_set_size = u32::try_from(child_count).unwrap_or(u32::MAX);
                let mut child_pos = child_count;
                for &c_idx in node.children.iter().rev() {
                    if include_mask.as_deref().is_some_and(|m| !m.get(c_idx).copied().unwrap_or(false)) {
                        continue;
                    }
                    stack.push((
                        c_idx,
                        depth.saturating_add(1),
                        u32::try_from(child_pos).unwrap_or(u32::MAX),
                        child_set_size,
                    ));
                    child_pos = child_pos.saturating_sub(1);
                }
            }
        }

        self.clamp_scroll();
    }
}

// ------------------------------------------------------------------ Fixture Loader (`fixtures/viz/tree-10k`)

/// Parses `fixtures/viz/tree-10k/tree.tsv` bytes (`id\tparent\tkind\tstatus\tname`) into
/// [`TreeElementInput`] records (`AC-1`, bounded at [`MAX_TREE_FIXTURE_BYTES`] and [`MAX_TREE_ITEMS`]).
pub fn load_tree_10k_tsv_bytes(source: &str, bytes: &[u8]) -> Result<Vec<TreeElementInput>, ElTreeError> {
    let clean_source = sanitize_untrusted_text(source);
    if bytes.len() > MAX_TREE_FIXTURE_BYTES {
        return Err(ElTreeError::FixtureLoad {
            source: clean_source,
            detail: format!("fixture size {} exceeds {MAX_TREE_FIXTURE_BYTES} bytes", bytes.len()),
        });
    }
    let text = std::str::from_utf8(bytes).map_err(|e| ElTreeError::FixtureLoad {
        source: clean_source.clone(),
        detail: format!("invalid UTF-8: {e}"),
    })?;

    let mut out = Vec::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx.saturating_add(1);
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if out.len() >= MAX_TREE_ITEMS {
            return Err(ElTreeError::TooManyItems { count: out.len().saturating_add(1), limit: MAX_TREE_ITEMS });
        }
        let mut parts = line.split('\t');
        let (Some(id_raw), Some(parent_raw), Some(kind_raw), Some(status_raw), Some(name_raw)) =
            (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(ElTreeError::FixtureLoad {
                source: clean_source,
                detail: format!("line {line_no} must have 5 tab-separated columns"),
            });
        };
        if parts.next().is_some() {
            return Err(ElTreeError::FixtureLoad {
                source: clean_source,
                detail: format!("line {line_no} has more than 5 tab-separated columns"),
            });
        }
        let entity_id = TreeEntityId::parse(id_raw)?;
        let parent_id =
            if parent_raw == "0" || parent_raw.is_empty() { None } else { Some(TreeEntityId::parse(parent_raw)?) };
        let kind = ElementKind::parse(kind_raw);
        let status = LockedStatus::parse_fixture_token(status_raw).map_err(|_| ElTreeError::FixtureLoad {
            source: clean_source.clone(),
            detail: format!("line {line_no} has unknown status '{}'", sanitize_untrusted_text(status_raw)),
        })?;
        let bounded_name = truncate_bytes(name_raw, MAX_METADATA_TEXT_BYTES);
        out.push(TreeElementInput::new(entity_id, parent_id, kind, &bounded_name, status));
    }
    Ok(out)
}

/// Reads and parses a `fixtures/viz/tree-10k/tree.tsv` file from disk, refusing symlinks,
/// non-regular files, and files exceeding [`MAX_TREE_FIXTURE_BYTES`].
pub fn load_tree_10k_tsv_file(path: &Path) -> Result<Vec<TreeElementInput>, ElTreeError> {
    let clean_source = sanitize_untrusted_text(&path.display().to_string());
    let meta = fs::symlink_metadata(path)
        .map_err(|e| ElTreeError::FixtureLoad { source: clean_source.clone(), detail: format!("stat failed: {e}") })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(ElTreeError::FixtureLoad {
            source: clean_source,
            detail: "fixture path must be a regular non-symlink file".to_string(),
        });
    }
    let file = File::open(path)
        .map_err(|e| ElTreeError::FixtureLoad { source: clean_source.clone(), detail: format!("open failed: {e}") })?;
    let mut buf = Vec::new();
    file.take((MAX_TREE_FIXTURE_BYTES as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| ElTreeError::FixtureLoad { source: clean_source.clone(), detail: format!("read failed: {e}") })?;
    load_tree_10k_tsv_bytes(&clean_source, &buf)
}

// ------------------------------------------------------------------ Helpers

fn link_and_validate_hierarchy(
    nodes: &mut [TreeNode],
    index_by_id: &BTreeMap<TreeEntityId, usize>,
) -> Result<Vec<usize>, ElTreeError> {
    for node in nodes.iter_mut() {
        node.parent_idx = None;
        node.children.clear();
    }
    let mut roots = Vec::new();
    let n = nodes.len();
    let mut parent_links: Vec<Option<usize>> = vec![None; n];
    for (idx, node) in nodes.iter().enumerate() {
        if let Some(ref pid) = node.parent_id {
            let Some(&p_idx) = index_by_id.get(pid) else {
                return Err(ElTreeError::UnknownParent {
                    entity: node.entity_id.as_str().to_string(),
                    parent: pid.as_str().to_string(),
                });
            };
            if p_idx == idx {
                return Err(ElTreeError::HierarchyCycle { entity: node.entity_id.as_str().to_string() });
            }
            if let Some(slot) = parent_links.get_mut(idx) {
                *slot = Some(p_idx);
            }
        }
    }

    // Iterative three-color cycle detection (`0 = unvisited, 1 = visiting, 2 = done`, O(N)).
    let mut color = vec![0u8; n];
    let mut path = Vec::new();
    for start in 0..n {
        if color.get(start).copied().unwrap_or(2) != 0 {
            continue;
        }
        path.clear();
        let mut cur = Some(start);
        while let Some(u) = cur {
            let state = color.get(u).copied().unwrap_or(2);
            if state == 2 {
                break;
            }
            if state == 1 {
                let entity = nodes.get(u).map_or_else(String::new, |node| node.entity_id.as_str().to_string());
                return Err(ElTreeError::HierarchyCycle { entity });
            }
            if let Some(slot) = color.get_mut(u) {
                *slot = 1;
            }
            path.push(u);
            cur = parent_links.get(u).copied().flatten();
        }
        for &u in &path {
            if let Some(slot) = color.get_mut(u) {
                *slot = 2;
            }
        }
    }

    for (idx, opt_p) in parent_links.into_iter().enumerate() {
        if let Some(node) = nodes.get_mut(idx) {
            node.parent_idx = opt_p;
        }
        if let Some(p_idx) = opt_p {
            if let Some(parent_node) = nodes.get_mut(p_idx) {
                parent_node.children.push(idx);
            }
        } else {
            roots.push(idx);
        }
    }
    Ok(roots)
}

fn build_search_haystack(
    kind: &ElementKind,
    name: &UntrustedText,
    notes: Option<&UntrustedText>,
    tags: &[UntrustedText],
) -> String {
    let cap = name.as_str().len().saturating_add(kind.as_str().len()).saturating_add(16);
    let mut s = String::with_capacity(cap);
    s.push_str(&name.as_str().to_lowercase());
    s.push(' ');
    s.push_str(&kind.as_str().to_lowercase());
    if let Some(n) = notes {
        s.push(' ');
        s.push_str(&n.as_str().to_lowercase());
    }
    for t in tags {
        s.push(' ');
        s.push_str(&t.as_str().to_lowercase());
    }
    s
}

fn ensure_editable(entity_id: &TreeEntityId, read_only_info: &dyn ReadOnlyInfo) -> Result<(), ElTreeError> {
    if let Some(badge) = read_only_info.read_only(entity_id) {
        return Err(ElTreeError::ReadOnlyBlocked { entity: entity_id.as_str().to_string(), reason: badge.reason });
    }
    Ok(())
}

fn validate_rename_text(name: &str) -> Result<(), ElTreeError> {
    if name.chars().count() > MAX_RENAME_CHARS {
        return Err(ElTreeError::InvalidRename(format!("name exceeds {MAX_RENAME_CHARS} characters")));
    }
    if name.chars().any(fid_types::text::is_forbidden_char) {
        return Err(ElTreeError::InvalidRename(
            "name contains forbidden control or bidirectional formatting characters".to_string(),
        ));
    }
    Ok(())
}

fn validate_viewport_id(raw: &str) -> Result<String, ElTreeError> {
    let bytes = raw.as_bytes();
    if bytes.is_empty()
        || bytes.len() > MAX_VIEWPORT_ID_BYTES
        || !bytes.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(ElTreeError::InvalidViewport(format!(
            "viewport '{}' must be 1..={MAX_VIEWPORT_ID_BYTES} ASCII [A-Za-z0-9._-]",
            sanitize_untrusted_text(raw)
        )));
    }
    Ok(raw.to_string())
}

fn dispatch_bus_command(
    command: CommandId,
    entity_ids: Vec<TreeEntityId>,
    params: CValue,
    bus: &mut ShellBus,
) -> TreeCommandSubmission {
    let journal_head_before = bus.last_committed_head().copied();
    let envelope = bus.submit(command.clone(), params.clone());
    let journal_head_after = bus.last_committed_head().copied();
    TreeCommandSubmission { command, entity_ids, params, envelope, journal_head_before, journal_head_after }
}

fn merge_kernel_precedence(a: LockedStatus, b: LockedStatus) -> LockedStatus {
    fn rank(s: LockedStatus) -> u8 {
        match s {
            LockedStatus::NotDecidable => 4,
            LockedStatus::Nonconforms => 3,
            LockedStatus::Indeterminate => 2,
            LockedStatus::Conforms => 1,
            LockedStatus::NotEvaluated | LockedStatus::Stale => 0,
        }
    }
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

fn manifest_action_key(cmd_str: &str, used_keys: &mut BTreeSet<String>) -> String {
    let max_len = crate::a11y::MAX_KEY_SEGMENT_BYTES;
    let raw = format!("ctx:{cmd_str}");
    let mut candidate = if raw.len() <= max_len {
        raw
    } else {
        let hash = fnv1a_64(cmd_str.as_bytes());
        let suffix = format!(":{hash:016x}");
        let prefix_cap = max_len.saturating_sub(suffix.len());
        let prefix = truncate_bytes(&raw, prefix_cap);
        format!("{prefix}{suffix}")
    };
    let mut disamb = 1u32;
    while !used_keys.insert(candidate.clone()) {
        let suffix = format!(":{disamb}");
        let prefix_cap = max_len.saturating_sub(suffix.len());
        candidate = format!("{}{suffix}", truncate_bytes(&candidate, prefix_cap));
        disamb = disamb.saturating_add(1);
    }
    candidate
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn clamp_untrusted(text: UntrustedText, max_bytes: usize) -> UntrustedText {
    if text.as_str().len() <= max_bytes {
        text
    } else {
        UntrustedText::from_content(truncate_bytes(text.as_str(), max_bytes))
    }
}

fn truncate_bytes(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    raw.get(..end).unwrap_or("").to_string()
}

fn parse_msg_id_const(raw: &str) -> MessageId {
    if let Ok(id) = MessageId::parse(raw) {
        return id;
    }
    loop {
        if let Ok(id) = MessageId::parse(MSG_TREE_TITLE) {
            return id;
        }
    }
}

fn parse_cmd_id_const(raw: &str) -> CommandId {
    if let Ok(id) = CommandId::parse(raw) {
        return id;
    }
    loop {
        if let Ok(id) = CommandId::parse(VIEW_SET_VISIBILITY_CMD) {
            return id;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn static_message_and_command_ids_are_valid() {
        for key in [
            MSG_TREE_TITLE,
            MSG_TREE_ELEMENTS,
            MSG_TREE_SUMMARY,
            MSG_TREE_EMPTY,
            MSG_TREE_FILTER_LABEL,
            MSG_TREE_CLEAR_FILTER,
            MSG_TREE_EXPAND_ALL,
            MSG_TREE_COLLAPSE_ALL,
            MSG_TREE_ACTION_SHOW,
            MSG_TREE_ACTION_HIDE,
            MSG_TREE_ACTION_ISOLATE,
            MSG_TREE_ACTION_RENAME,
            MSG_TREE_ACTION_MOVE,
            MSG_TREE_ACTION_REGROUP,
            MSG_TREE_ACTION_DELETE,
            MSG_TREE_READONLY_BADGE,
        ] {
            assert!(MessageId::parse(key).is_ok(), "invalid MessageId constant {key:?}");
        }
        for st in LockedStatus::ALL {
            assert!(MessageId::parse(st.message_key()).is_ok(), "invalid status MessageId {:?}", st.message_key());
        }
        for cmd in [
            VIEW_SET_VISIBILITY_CMD,
            PROJECT_RENAME_ELEMENT_CMD,
            PROJECT_MOVE_ELEMENT_CMD,
            PROJECT_CREATE_GROUP_CMD,
            DEFAULT_DELETE_ELEMENT_CMD,
        ] {
            assert!(CommandId::parse(cmd).is_ok(), "invalid CommandId constant {cmd:?}");
        }
    }

    #[test]
    fn hierarchy_cycle_and_atomic_batch_rollback() {
        let a = TreeEntityId::parse("a").unwrap();
        let b = TreeEntityId::parse("b").unwrap();

        let mut panel = ElementTreePanel::new();
        let err = panel
            .set_elements(vec![
                TreeElementInput::new(a.clone(), Some(b.clone()), ElementKind::Group, "A", LockedStatus::NotEvaluated),
                TreeElementInput::new(b.clone(), Some(a.clone()), ElementKind::Group, "B", LockedStatus::NotEvaluated),
            ])
            .unwrap_err();
        assert_eq!(err.code(), "HierarchyCycle");
        assert_eq!(panel.total_len(), 0);

        panel
            .set_elements(vec![
                TreeElementInput::new(a.clone(), None, ElementKind::Group, "A", LockedStatus::Conforms),
                TreeElementInput::new(b.clone(), Some(a.clone()), ElementKind::Group, "B", LockedStatus::Conforms),
            ])
            .unwrap();
        // Applying a batch that renames A and then creates a cycle MUST roll back the rename too.
        let batch = TreeChangeBatch {
            ops: vec![
                TreeChangeOp::Rename { entity_id: a.clone(), name: UntrustedText::from_content("RenamedA") },
                TreeChangeOp::Move { entity_ids: vec![a.clone()], new_parent: Some(b.clone()) },
            ],
        };
        assert_eq!(panel.apply_change_batch(&batch).unwrap_err().code(), "HierarchyCycle");
        assert_eq!(panel.row_model(&a, &AllEditableInfo).unwrap().name.as_str(), "A");
    }

    #[test]
    fn entity_id_validation_rejects_traversal_and_control_chars() {
        for bad in ["", ".", "..", "a/b", "a b", "a\x00b", "a\u{202E}b"] {
            assert!(TreeEntityId::parse(bad).is_err(), "expected invalid entity ID for {bad:?}");
        }
        assert!(TreeEntityId::parse("11111111-1111-4111-8111-111111111111").is_ok());
        assert!(TreeEntityId::parse("ent:feat.01_a-b").is_ok());
    }
}
