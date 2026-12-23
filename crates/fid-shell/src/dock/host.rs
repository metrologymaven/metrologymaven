//! Window frame, binary split/tab dock tree, [`PanelHost`] trait, [`DockHost`], multi-monitor
//! tear-off [`FloatingWindow`]s, menu-bar / dialog surfaces, and canonical `panels.json` export
//! (`spec/viz/shell/dock/host/NODE.md`, `REQ-002`, `REQ-003`, `REQ-005`, `AC-1`, `AC-2`, `AC-4`).

use crate::error::{DockError, ShellError};
use crate::panel::{validate_crate_name, DockArea, MessageId, PanelDecl, PanelId, PanelMeta, PanelUi, UiNode};
use crate::theme::l10n::{Args, CatalogUiText, KernelFormattedValue, UiText, UntrustedText};
use crate::viewport::SharedGpuContext;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue, Digest};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

/// Built-in demo panel ID for the 3D metrology viewport (`AC-1`, `AC-4`, `AC-5`).
pub const DEMO_PANEL_VIEWPORT: &str = "viz.viewport";
/// Built-in demo panel ID for the element tree (`AC-1`, `AC-2`, `AC-4`).
pub const DEMO_PANEL_TREE: &str = "viz.tree";
/// Built-in demo panel ID for the characteristic results table (`AC-1`, `AC-4`).
pub const DEMO_PANEL_RESULTS: &str = "viz.results";
/// Maximum binary split nesting depth permitted in a [`DockTree`] (`CONSTITUTION §8` bounded parsing).
pub const MAX_DOCK_DEPTH: usize = 64;

/// Orientation of a binary split node inside [`DockTree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

impl SplitAxis {
    /// Canonical lowercase wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }

    /// Parses a canonical wire string.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "horizontal" => Some(Self::Horizontal),
            "vertical" => Some(Self::Vertical),
            _ => None,
        }
    }
}

/// Stable identifier of a host OS window (`WindowId(0)` = primary window; `>= 1` = torn-off).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub u32);

/// Logical screen rectangle for a floating / secondary window (`VIZ.SHELL.DOCK.LAYOUT` ready).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl WindowRect {
    /// Validates non-zero dimensions.
    pub fn validate(self) -> Result<Self, DockError> {
        if self.width == 0 || self.height == 0 {
            return Err(DockError::InvalidWindowGeometry(format!(
                "window rect width={} height={} must be > 0",
                self.width, self.height
            )));
        }
        Ok(self)
    }

    /// Serializes to RFC 8785 [`CValue`].
    pub fn to_cvalue(self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("height".to_string(), CValue::Num(f64::from(self.height)));
        m.insert("width".to_string(), CValue::Num(f64::from(self.width)));
        m.insert("x".to_string(), CValue::Num(f64::from(self.x)));
        m.insert("y".to_string(), CValue::Num(f64::from(self.y)));
        CValue::Obj(m)
    }

    /// Parses a [`WindowRect`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, DockError> {
        let obj = as_obj(v, "window rect")?;
        let x = req_i32(obj, "x")?;
        let y = req_i32(obj, "y")?;
        let width = req_u32(obj, "width")?;
        let height = req_u32(obj, "height")?;
        Self { x, y, width, height }.validate()
    }
}

/// How [`DockHost::redock_panel`] attaches a floating panel back into the primary dock tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedockMode {
    /// Append as the active tab inside `target`'s leaf.
    Tab,
    /// Split `target`'s leaf with the given axis and ratio in basis points (`1..=9999`).
    Split(SplitAxis, u16),
}

/// Canonical binary split/tab dock tree (`REQ-VIZ.SHELL.DOCK.HOST-003`, `VIZ.SHELL.DOCK.LAYOUT`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockTree {
    /// Tabbed stack of one or more panels.
    Leaf { tabs: Vec<PanelId>, active: usize },
    /// Binary split between `first` and `second` at integer basis points (`1..=9999`, D0 exact).
    Split { axis: SplitAxis, ratio_bps: u16, first: Box<DockTree>, second: Box<DockTree> },
}

impl DockTree {
    /// Creates a single-tab leaf.
    pub fn single(id: PanelId) -> Self {
        Self::Leaf { tabs: vec![id], active: 0 }
    }

    /// Returns `true` if `id` appears anywhere in this tree.
    pub fn contains(&self, id: &PanelId) -> bool {
        match self {
            Self::Leaf { tabs, .. } => tabs.iter().any(|t| t == id),
            Self::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    /// Collects all panel IDs in deterministic pre-order traversal.
    pub fn collect_panels(&self, out: &mut Vec<PanelId>) {
        match self {
            Self::Leaf { tabs, .. } => out.extend(tabs.iter().cloned()),
            Self::Split { first, second, .. } => {
                first.collect_panels(out);
                second.collect_panels(out);
            }
        }
    }

    /// Activates `id`'s tab if present in this tree, returning `true` when found.
    pub fn activate(&mut self, id: &PanelId) -> bool {
        match self {
            Self::Leaf { tabs, active } => {
                if let Some(pos) = tabs.iter().position(|t| t == id) {
                    *active = pos;
                    true
                } else {
                    false
                }
            }
            Self::Split { first, second, .. } => first.activate(id) || second.activate(id),
        }
    }

    /// Appends `moved` as the active tab inside `target`'s leaf.
    fn insert_tab(&mut self, target: &PanelId, moved: &PanelId) -> bool {
        match self {
            Self::Leaf { tabs, active } => {
                if tabs.iter().any(|t| t == target) {
                    tabs.push(moved.clone());
                    *active = tabs.len().saturating_sub(1);
                    true
                } else {
                    false
                }
            }
            Self::Split { first, second, .. } => first.insert_tab(target, moved) || second.insert_tab(target, moved),
        }
    }

    /// Splits `target`'s leaf into `Split { axis, ratio_bps, first: old_leaf, second: Leaf([moved]) }`.
    fn split_at(&mut self, target: &PanelId, moved: &PanelId, axis: SplitAxis, ratio_bps: u16) -> bool {
        match self {
            Self::Leaf { tabs, .. } => {
                if tabs.iter().any(|t| t == target) {
                    let existing = std::mem::replace(self, Self::Leaf { tabs: Vec::new(), active: 0 });
                    *self = Self::Split {
                        axis,
                        ratio_bps,
                        first: Box::new(existing),
                        second: Box::new(Self::single(moved.clone())),
                    };
                    true
                } else {
                    false
                }
            }
            Self::Split { first, second, .. } => {
                first.split_at(target, moved, axis, ratio_bps) || second.split_at(target, moved, axis, ratio_bps)
            }
        }
    }

    /// Removes `id` from the tree, collapsing any emptied leaf into its sibling.
    /// Returns `(remaining_tree, was_removed)`.
    fn detach(self, id: &PanelId) -> (Option<Self>, bool) {
        match self {
            Self::Leaf { mut tabs, mut active } => {
                let Some(pos) = tabs.iter().position(|t| t == id) else {
                    return (Some(Self::Leaf { tabs, active }), false);
                };
                tabs.remove(pos);
                if tabs.is_empty() {
                    (None, true)
                } else {
                    if pos < active {
                        active = active.saturating_sub(1);
                    }
                    active = active.min(tabs.len().saturating_sub(1));
                    (Some(Self::Leaf { tabs, active }), true)
                }
            }
            Self::Split { axis, ratio_bps, first, second } => {
                let (first_rem, removed_l) = first.detach(id);
                let (second_rem, removed_r) = if removed_l { (Some(*second), false) } else { second.detach(id) };
                let removed = removed_l || removed_r;
                let tree = match (first_rem, second_rem) {
                    (Some(a), Some(b)) => {
                        Some(Self::Split { axis, ratio_bps, first: Box::new(a), second: Box::new(b) })
                    }
                    (Some(only), None) | (None, Some(only)) => Some(only),
                    (None, None) => None,
                };
                (tree, removed)
            }
        }
    }

    /// Validates structural invariants recursively: nesting `depth <= MAX_DOCK_DEPTH`, non-empty
    /// `tabs`, `active < tabs.len()`, `ratio_bps` in `1..=9999`, and globally unique `PanelId`s
    /// across `seen`.
    pub fn validate_invariants(&self, depth: usize, seen: &mut BTreeSet<PanelId>) -> Result<(), DockError> {
        if depth > MAX_DOCK_DEPTH {
            return Err(DockError::InvalidDockOperation(format!(
                "dock tree nesting depth {depth} exceeds max {MAX_DOCK_DEPTH}"
            )));
        }
        match self {
            Self::Leaf { tabs, active } => {
                if tabs.is_empty() {
                    return Err(DockError::InvalidDockOperation("leaf tabs must be non-empty".into()));
                }
                if *active >= tabs.len() {
                    return Err(DockError::InvalidDockOperation(format!(
                        "active tab index {active} out of bounds for {} tabs",
                        tabs.len()
                    )));
                }
                for id in tabs {
                    if !seen.insert(id.clone()) {
                        return Err(DockError::InvalidDockOperation(format!("duplicate panel id {id} in dock tree")));
                    }
                }
                Ok(())
            }
            Self::Split { ratio_bps, first, second, .. } => {
                if !(1..=9999).contains(ratio_bps) {
                    return Err(DockError::InvalidDockOperation(format!(
                        "invalid ratio_bps {ratio_bps}; must be in 1..=9999"
                    )));
                }
                first.validate_invariants(depth.saturating_add(1), seen)?;
                second.validate_invariants(depth.saturating_add(1), seen)?;
                Ok(())
            }
        }
    }

    pub(crate) fn max_depth(&self) -> usize {
        match self {
            Self::Leaf { .. } => 0,
            Self::Split { first, second, .. } => 1 + first.max_depth().max(second.max_depth()),
        }
    }

    pub(crate) fn append_to_first_leaf(&mut self, id: PanelId) {
        match self {
            Self::Leaf { tabs, active } => {
                tabs.push(id);
                *active = tabs.len().saturating_sub(1);
            }
            Self::Split { first, .. } => first.append_to_first_leaf(id),
        }
    }

    /// Retains only panel IDs present in `registered`, recording any omitted IDs in `skipped`.
    fn filter_registered(self, registered: &BTreeSet<PanelId>, skipped: &mut BTreeSet<PanelId>) -> Option<Self> {
        match self {
            Self::Leaf { tabs, active } => {
                let active_id = tabs.get(active).cloned();
                let mut kept = Vec::new();
                for id in tabs {
                    if registered.contains(&id) {
                        kept.push(id);
                    } else {
                        skipped.insert(id);
                    }
                }
                if kept.is_empty() {
                    None
                } else {
                    let new_active = active_id.and_then(|aid| kept.iter().position(|t| t == &aid)).unwrap_or(0);
                    Some(Self::Leaf { tabs: kept, active: new_active })
                }
            }
            Self::Split { axis, ratio_bps, first, second } => {
                let left = first.filter_registered(registered, skipped);
                let right = second.filter_registered(registered, skipped);
                match (left, right) {
                    (Some(a), Some(b)) => {
                        Some(Self::Split { axis, ratio_bps, first: Box::new(a), second: Box::new(b) })
                    }
                    (Some(only), None) | (None, Some(only)) => Some(only),
                    (None, None) => None,
                }
            }
        }
    }

    /// Deterministic RFC 8785 [`CValue`] representation (`VIZ.SHELL.DOCK.LAYOUT` bit-exact D0).
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        match self {
            Self::Leaf { tabs, active } => {
                m.insert("active".to_string(), CValue::Num(*active as f64));
                m.insert("kind".to_string(), CValue::Str("leaf".to_string()));
                m.insert(
                    "tabs".to_string(),
                    CValue::Arr(tabs.iter().map(|t| CValue::Str(t.as_str().to_string())).collect()),
                );
            }
            Self::Split { axis, ratio_bps, first, second } => {
                m.insert("axis".to_string(), CValue::Str(axis.as_str().to_string()));
                m.insert("first".to_string(), first.to_cvalue());
                m.insert("kind".to_string(), CValue::Str("split".to_string()));
                m.insert("ratio_bps".to_string(), CValue::Num(f64::from(*ratio_bps)));
                m.insert("second".to_string(), second.to_cvalue());
            }
        }
        CValue::Obj(m)
    }

    /// Parses a [`DockTree`] from RFC 8785 [`CValue`], enforcing [`MAX_DOCK_DEPTH`] and unique
    /// [`PanelId`]s across the entire tree.
    pub fn from_cvalue(v: &CValue) -> Result<Self, DockError> {
        let mut seen = BTreeSet::new();
        Self::from_cvalue_depth(v, 0, &mut seen)
    }

    fn from_cvalue_depth(v: &CValue, depth: usize, seen: &mut BTreeSet<PanelId>) -> Result<Self, DockError> {
        if depth > MAX_DOCK_DEPTH {
            return Err(DockError::InvalidDockOperation(format!(
                "dock tree nesting depth {depth} exceeds max {MAX_DOCK_DEPTH}"
            )));
        }
        let obj = as_obj(v, "dock tree")?;
        let kind = req_str(obj, "kind")?;
        match kind {
            "leaf" => {
                let tabs_arr = match obj.get("tabs") {
                    Some(CValue::Arr(a)) => a,
                    _ => return Err(DockError::InvalidDockOperation("leaf missing tabs array".into())),
                };
                if tabs_arr.is_empty() {
                    return Err(DockError::InvalidDockOperation("leaf tabs must be non-empty".into()));
                }
                let mut tabs = Vec::with_capacity(tabs_arr.len());
                for item in tabs_arr {
                    let CValue::Str(raw) = item else {
                        return Err(DockError::InvalidDockOperation("leaf tab must be string".into()));
                    };
                    let id = PanelId::parse(raw)?;
                    if !seen.insert(id.clone()) {
                        return Err(DockError::InvalidDockOperation(format!("duplicate panel id {id} in dock tree")));
                    }
                    tabs.push(id);
                }
                let active_u32 = req_u32(obj, "active")?;
                let active = usize::try_from(active_u32)
                    .map_err(|_| DockError::InvalidDockOperation("active tab index overflow".into()))?;
                if active >= tabs.len() {
                    return Err(DockError::InvalidDockOperation("active tab index out of bounds".into()));
                }
                Ok(Self::Leaf { tabs, active })
            }
            "split" => {
                let axis_str = req_str(obj, "axis")?;
                let axis = SplitAxis::parse(axis_str)
                    .ok_or_else(|| DockError::InvalidDockOperation(format!("unknown split axis {axis_str:?}")))?;
                let ratio_u32 = req_u32(obj, "ratio_bps")?;
                let ratio_bps = u16::try_from(ratio_u32)
                    .ok()
                    .filter(|&r| (1..=9999).contains(&r))
                    .ok_or_else(|| DockError::InvalidDockOperation(format!("invalid ratio_bps {ratio_u32}")))?;
                let first_v = obj
                    .get("first")
                    .ok_or_else(|| DockError::InvalidDockOperation("split missing first child".into()))?;
                let second_v = obj
                    .get("second")
                    .ok_or_else(|| DockError::InvalidDockOperation("split missing second child".into()))?;
                let next_depth = depth.saturating_add(1);
                Ok(Self::Split {
                    axis,
                    ratio_bps,
                    first: Box::new(Self::from_cvalue_depth(first_v, next_depth, seen)?),
                    second: Box::new(Self::from_cvalue_depth(second_v, next_depth, seen)?),
                })
            }
            other => Err(DockError::InvalidDockOperation(format!("unknown dock node kind {other:?}"))),
        }
    }

    /// RFC 8785 canonical JSON bytes of this dock tree.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, ShellError> {
        Ok(to_canonical_bytes(&self.to_cvalue())?)
    }

    /// SHA-256 content digest over [`Self::canonical_bytes`].
    pub fn digest(&self) -> Result<Digest, ShellError> {
        Ok(digest_bytes(&self.canonical_bytes()?))
    }
}

/// Secondary / floating OS window sharing the host's single GPU context (`REQ-VIZ.SHELL.DOCK.HOST-003`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatingWindow {
    pub window_id: WindowId,
    pub monitor_index: u32,
    pub rect: WindowRect,
    pub tree: DockTree,
    pub shared_gpu_context_id: u64,
}

impl FloatingWindow {
    /// Deterministic RFC 8785 [`CValue`] snapshot of this floating window.
    pub fn to_cvalue(&self, primary_gpu_context_id: u64) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("monitor_index".to_string(), CValue::Num(f64::from(self.monitor_index)));
        m.insert("rect".to_string(), self.rect.to_cvalue());
        m.insert(
            "shares_primary_gpu_context".to_string(),
            CValue::Bool(self.shared_gpu_context_id == primary_gpu_context_id),
        );
        m.insert("tree".to_string(), self.tree.to_cvalue());
        m.insert("window_id".to_string(), CValue::Num(f64::from(self.window_id.0)));
        CValue::Obj(m)
    }
}

/// Menu-bar entry hosted by the shell for command palette and focused apps (`NODE.md` Scope).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub id: String,
    pub title: MessageId,
    pub command: CommandId,
}

/// Dialog descriptor hosted by the shell (`NODE.md` Scope).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogSpec {
    pub id: String,
    pub title: MessageId,
    pub modal: bool,
}

/// Panel host registration and lifecycle trait (`NODE.md` Design).
pub trait PanelHost {
    /// Registers a new panel; duplicate [`PanelId`] returns [`DockError::DuplicatePanel`].
    fn register(&mut self, decl: PanelDecl) -> Result<(), DockError>;
    /// Shows and focuses a registered panel (re-docking it if previously closed).
    fn show(&mut self, id: &PanelId) -> Result<(), DockError>;
    /// Moves focus to an open registered panel (activating its tab if tabbed).
    fn focus(&mut self, id: &PanelId) -> Result<(), DockError>;
    /// Closes an open panel while keeping it registered; refuses [`DockError::LastViewport`].
    fn close(&mut self, id: &PanelId) -> Result<(), DockError>;
}

struct RegisteredPanel {
    meta: PanelMeta,
    render: Box<dyn FnMut(&mut PanelUi)>,
}

/// Validated, pure plan produced by [`DockHost::preview_apply_dock_snapshot`] and
/// [`DockHost::preview_apply_dock_snapshot_with_focus`] (`VIZ.SHELL.DOCK.LAYOUT` Stage-6 /
/// `dry_run` planning without mutating [`DockHost`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockSnapshotPlan {
    pub primary_tree: Option<DockTree>,
    pub floating: BTreeMap<WindowId, FloatingWindow>,
    pub hidden: BTreeSet<PanelId>,
    pub focused: Option<PanelId>,
    pub skipped: Vec<PanelId>,
    pub next_window_id: u32,
}

/// Registered/viewport panel sets and GPU context ID passed to [`plan_dock_snapshot_for_panels`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct SnapshotPanelTarget<'a> {
    pub registered: &'a BTreeSet<PanelId>,
    pub viewports: &'a BTreeSet<PanelId>,
    pub shared_gpu_context_id: u64,
}

/// Pure, `Send + Sync` dock snapshot planner shared by [`DockHost`] and
/// [`crate::dock::layout::LayoutCatalog`].
///
/// Validates `primary` and `floating`, skips panel IDs absent from `target.registered`, preserves
/// the `LastViewport` invariant using `target.viewports`, and resolves `focused` either
/// deterministically (`preferred_focus` -> first open panel) or while preserving `existing_focus`
/// when `preserve_existing_focus` is true.
pub(crate) fn plan_dock_snapshot_for_panels(
    target: SnapshotPanelTarget<'_>,
    primary: Option<DockTree>,
    floating: Vec<FloatingWindow>,
    preferred_focus: Option<&PanelId>,
    existing_focus: Option<&PanelId>,
    preserve_existing_focus: bool,
) -> Result<DockSnapshotPlan, DockError> {
    let registered = target.registered;
    let viewports = target.viewports;
    let shared_gpu_context_id = target.shared_gpu_context_id;
    let mut seen_panels = BTreeSet::new();
    if let Some(tree) = &primary {
        tree.validate_invariants(0, &mut seen_panels)?;
    }
    let mut seen_wids = BTreeSet::new();
    for win in &floating {
        if win.window_id == WindowId(0) {
            return Err(DockError::InvalidDockOperation(
                "floating window cannot use reserved primary WindowId(0)".into(),
            ));
        }
        if !seen_wids.insert(win.window_id) {
            return Err(DockError::InvalidDockOperation(format!("duplicate floating window_id {}", win.window_id.0)));
        }
        let _ = win.rect.validate()?;
        win.tree.validate_invariants(0, &mut seen_panels)?;
    }

    let mut skipped = BTreeSet::new();
    let filtered_primary = primary.and_then(|t| t.filter_registered(registered, &mut skipped));
    let mut filtered_floating = BTreeMap::new();
    let mut max_wid = 0u32;
    for win in floating {
        if let Some(tree) = win.tree.filter_registered(registered, &mut skipped) {
            max_wid = max_wid.max(win.window_id.0);
            filtered_floating.insert(
                win.window_id,
                FloatingWindow {
                    window_id: win.window_id,
                    monitor_index: win.monitor_index,
                    rect: win.rect,
                    tree,
                    shared_gpu_context_id,
                },
            );
        }
    }

    let mut open = BTreeSet::new();
    if let Some(t) = &filtered_primary {
        let mut v = Vec::new();
        t.collect_panels(&mut v);
        open.extend(v);
    }
    for win in filtered_floating.values() {
        let mut v = Vec::new();
        win.tree.collect_panels(&mut v);
        open.extend(v);
    }

    // Preserve `LastViewport` invariant if at least one viewport panel is registered.
    let has_open_viewport = open.iter().any(|id| viewports.contains(id));
    let mut final_primary = filtered_primary;
    if !has_open_viewport {
        if let Some(vp_id) = viewports.iter().next().cloned() {
            open.insert(vp_id.clone());
            final_primary = match final_primary {
                None => Some(DockTree::single(vp_id)),
                Some(mut existing) if existing.max_depth() >= MAX_DOCK_DEPTH => {
                    existing.append_to_first_leaf(vp_id);
                    Some(existing)
                }
                Some(existing) => Some(DockTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio_bps: 5000,
                    first: Box::new(existing),
                    second: Box::new(DockTree::single(vp_id)),
                }),
            };
        }
    }

    let next_window_id = if max_wid == u32::MAX { 1 } else { max_wid + 1 };
    let hidden: BTreeSet<PanelId> = registered.difference(&open).cloned().collect();
    let focused = if let Some(pref) = preferred_focus.filter(|p| open.contains(*p)) {
        Some(pref.clone())
    } else if preserve_existing_focus {
        if let Some(cur) = existing_focus.filter(|f| open.contains(*f)) {
            Some(cur.clone())
        } else {
            open.iter().next().cloned()
        }
    } else {
        open.iter().next().cloned()
    };

    Ok(DockSnapshotPlan {
        primary_tree: final_primary,
        floating: filtered_floating,
        hidden,
        focused,
        skipped: skipped.into_iter().collect(),
        next_window_id,
    })
}

/// Production-contract dock and panel host (`VIZ.SHELL.DOCK.HOST`).
pub struct DockHost {
    panels: BTreeMap<PanelId, RegisteredPanel>,
    primary_tree: Option<DockTree>,
    primary_monitor_index: u32,
    primary_rect: Option<WindowRect>,
    floating: BTreeMap<WindowId, FloatingWindow>,
    next_window_id: u32,
    shared_gpu_context_id: u64,
    focused: Option<PanelId>,
    hidden: BTreeSet<PanelId>,
    menu_bar: Vec<MenuEntry>,
    generated_menu_bar: Option<crate::palette::keymap::MenuBar>,
    status_bar: Option<Arc<Mutex<crate::dock::statbar::StatusBar>>>,
    active_dialog: Option<DialogSpec>,
    announcements: std::collections::VecDeque<&'static str>,
    command_lock: Option<Arc<crate::panel::CommandLock>>,
}

impl std::fmt::Debug for DockHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DockHost")
            .field("registered_panels", &self.panels.keys().collect::<Vec<_>>())
            .field("primary_tree", &self.primary_tree)
            .field("primary_monitor_index", &self.primary_monitor_index)
            .field("primary_rect", &self.primary_rect)
            .field("floating_count", &self.floating.len())
            .field("shared_gpu_context_id", &self.shared_gpu_context_id)
            .field("focused", &self.focused)
            .field("hidden", &self.hidden)
            .field("has_status_bar", &self.status_bar.is_some())
            .finish()
    }
}

impl DockHost {
    /// Queue one announcement for the next successful tree projection.
    pub fn announce(&mut self, text: &'static str) {
        self.announcements.push_back(text);
    }

    /// Invoke the reserved final composition pass on the primary and all torn-off
    /// windows. Its target does not expose any panel, theme, layout or skin API.
    pub fn finish_windows(
        &self,
        layer: &impl crate::reserved::ReservedLayer,
        mono_ns: u64,
        target: &mut impl crate::reserved::WindowTarget,
    ) {
        for id in std::iter::once(WindowId(0)).chain(self.floating.keys().copied()) {
            layer.draw(id, mono_ns, target);
        }
    }
}

impl DockHost {
    /// Creates an empty [`DockHost`] bound to `shared_gpu_context_id`.
    pub fn new(shared_gpu_context_id: u64) -> Self {
        Self {
            panels: BTreeMap::new(),
            primary_tree: None,
            primary_monitor_index: 0,
            primary_rect: None,
            floating: BTreeMap::new(),
            next_window_id: 1,
            shared_gpu_context_id,
            focused: None,
            hidden: BTreeSet::new(),
            menu_bar: Vec::new(),
            generated_menu_bar: None,
            status_bar: None,
            active_dialog: None,
            announcements: std::collections::VecDeque::new(),
            command_lock: None,
        }
    }

    /// Creates an empty [`DockHost`] bound directly to a live [`SharedGpuContext`].
    pub fn from_shared_context(ctx: &SharedGpuContext) -> Self {
        Self::new(ctx.context_id())
    }

    /// Shared GPU context ID inherited by every primary and torn-off floating window.
    pub const fn shared_gpu_context_id(&self) -> u64 {
        self.shared_gpu_context_id
    }

    /// Primary window's binary split/tab dock tree.
    pub fn primary_tree(&self) -> Option<&DockTree> {
        self.primary_tree.as_ref()
    }

    /// Primary OS window monitor index (default `0`).
    pub const fn primary_monitor_index(&self) -> u32 {
        self.primary_monitor_index
    }

    /// Primary OS window logical screen rectangle, if explicitly set or restored from a layout.
    pub const fn primary_rect(&self) -> Option<WindowRect> {
        self.primary_rect
    }

    /// Sets the primary OS window monitor index and logical rectangle (validated non-zero).
    pub fn set_primary_window_geometry(&mut self, monitor_index: u32, rect: WindowRect) -> Result<(), DockError> {
        let rect = rect.validate()?;
        self.primary_monitor_index = monitor_index;
        self.primary_rect = Some(rect);
        Ok(())
    }

    /// Active floating / secondary OS windows ordered by [`WindowId`].
    pub fn floating_windows(&self) -> &BTreeMap<WindowId, FloatingWindow> {
        &self.floating
    }

    /// Currently focused panel ID, if any.
    pub fn focused(&self) -> Option<&PanelId> {
        self.focused.as_ref()
    }

    /// Registered panel IDs currently hidden (closed, still registered).
    pub fn hidden_panels(&self) -> &BTreeSet<PanelId> {
        &self.hidden
    }

    /// Returns `true` if `id` is registered (whether docked, floating, or closed).
    pub fn is_registered(&self, id: &PanelId) -> bool {
        self.panels.contains_key(id)
    }

    /// Static catalogue metadata of all registered panels in ascending [`PanelId`] order.
    pub fn panel_metas(&self) -> Vec<PanelMeta> {
        self.panels.values().map(|p| p.meta.clone()).collect()
    }

    /// Invokes a registered panel's toolkit-neutral [`PanelUi`] render callback.
    pub fn render_panel(&mut self, id: &PanelId) -> Result<Vec<UiNode>, DockError> {
        self.render_panel_with_scale(id, crate::theme::PanelScaleContext::default())
    }

    /// Invokes a registered panel's toolkit-neutral [`PanelUi`] render callback under an explicit
    /// [`crate::theme::PanelScaleContext`] (`REQ-VIZ.SHELL.THEME.SCALE-002`, `AC-1`, `AC-4`).
    pub fn render_panel_with_scale(
        &mut self,
        id: &PanelId,
        ctx: crate::theme::PanelScaleContext,
    ) -> Result<Vec<UiNode>, DockError> {
        self.render_panel_with_l10n(id, ctx, CatalogUiText::bundled_english_arc())
    }

    /// Invokes a registered panel's toolkit-neutral [`PanelUi`] render callback under an explicit
    /// [`crate::theme::PanelScaleContext`] and [`UiText`] localization hook
    /// (`REQ-VIZ.SHELL.THEME.L10N-001`, `REQ-004`).
    pub fn render_panel_with_l10n(
        &mut self,
        id: &PanelId,
        ctx: crate::theme::PanelScaleContext,
        ui_text: Arc<dyn UiText>,
    ) -> Result<Vec<UiNode>, DockError> {
        let Some(panel) = self.panels.get_mut(id) else {
            return Err(DockError::UnknownPanel(id.clone()));
        };
        let mut ui = PanelUi::with_l10n(id.clone(), ctx, ui_text);
        ui.set_command_lock(self.command_lock.clone());
        (panel.render)(&mut ui);
        Ok(ui.finish())
    }

    /// Locks commands in every panel: their actions are drawn disabled, and the reason is their
    /// description. A host shows it when such an action is pressed.
    pub fn set_command_lock(&mut self, lock: Option<crate::panel::CommandLock>) {
        self.command_lock = lock.map(Arc::new);
    }

    /// Returns all currently open panel IDs in deterministic pre-order: primary dock tree first,
    /// followed by active floating windows in ascending [`WindowId`] order.
    pub fn open_panel_ids(&self) -> Vec<PanelId> {
        let mut out = Vec::new();
        if let Some(tree) = &self.primary_tree {
            tree.collect_panels(&mut out);
        }
        for win in self.floating.values() {
            win.tree.collect_panels(&mut out);
        }
        out
    }

    /// Builds a single-frame semantic [`crate::a11y::AxTree`] from all open panels (plus any hosted
    /// menu bar or active dialog) in deterministic panel and declaration order (`VIZ.SHELL.A11Y.AXTREE`).
    pub fn build_ax_tree(
        &mut self,
        scale_ctx: crate::theme::PanelScaleContext,
        focus: Option<&crate::a11y::WidgetId>,
    ) -> Result<crate::a11y::AxTree, crate::error::AxTreeError> {
        self.build_ax_tree_with_bounds(scale_ctx, focus, &BTreeMap::new(), crate::a11y::AxBounds::ZERO)
    }

    /// Builds a single-frame semantic [`crate::a11y::AxTree`] binding explicit layout [`crate::a11y::AxBounds`]
    /// for the window and each widget ID (`VIZ.SHELL.A11Y.AXTREE`, `REQ-001`..`REQ-007`).
    pub fn build_ax_tree_with_bounds(
        &mut self,
        scale_ctx: crate::theme::PanelScaleContext,
        focus: Option<&crate::a11y::WidgetId>,
        bounds_by_id: &BTreeMap<String, crate::a11y::AxBounds>,
        window_bounds: crate::a11y::AxBounds,
    ) -> Result<crate::a11y::AxTree, crate::error::AxTreeError> {
        self.build_ax_tree_with_l10n(
            scale_ctx,
            CatalogUiText::bundled_english_arc(),
            focus,
            bounds_by_id,
            window_bounds,
        )
    }

    /// Builds a single-frame semantic [`crate::a11y::AxTree`] localized via `ui_text` with explicit
    /// layout [`crate::a11y::AxBounds`] (`VIZ.SHELL.A11Y.AXTREE`, `VIZ.SHELL.THEME.L10N`).
    pub fn build_ax_tree_with_l10n(
        &mut self,
        scale_ctx: crate::theme::PanelScaleContext,
        ui_text: Arc<dyn UiText>,
        focus: Option<&crate::a11y::WidgetId>,
        bounds_by_id: &BTreeMap<String, crate::a11y::AxBounds>,
        window_bounds: crate::a11y::AxBounds,
    ) -> Result<crate::a11y::AxTree, crate::error::AxTreeError> {
        let empty_args = Args::empty();
        let win_msg = MessageId::parse("shell.window.title")
            .map_err(|e| crate::error::AxTreeError::InvalidWidgetId(e.to_string()))?;
        let win_title = ui_text.message(&win_msg, &empty_args);
        let mut builder = crate::a11y::AxTreeBuilder::new(win_title.as_ref(), window_bounds);
        let root_id = builder.root_id().clone();

        if let Some(gen_bar) = self.generated_menu_bar.as_ref().filter(|b| !b.groups().is_empty()) {
            let mb_msg = MessageId::parse("shell.menu_bar.title")
                .map_err(|e| crate::error::AxTreeError::InvalidWidgetId(e.to_string()))?;
            let mb_title = ui_text.message(&mb_msg, &empty_args);
            let mut mb_spec =
                crate::a11y::AxNodeSpec::new("shell.menu_bar", crate::a11y::AxRole::MenuBar, mb_title.as_ref());
            mb_spec.bounds = bounds_by_id.get("shell.menu_bar").copied().unwrap_or(crate::a11y::AxBounds::ZERO);
            mb_spec.state.detail = Some("visible".to_string());
            mb_spec.attrs.message_id = Some(mb_msg);
            let mb_id = builder.add_node(&root_id, mb_spec)?;
            for group in gen_bar.groups() {
                project_generated_menu_group(
                    &mut builder,
                    &mb_id,
                    "shell.menu_bar",
                    group,
                    ui_text.as_ref(),
                    &empty_args,
                    bounds_by_id,
                )?;
            }
        } else if !self.menu_bar.is_empty() {
            let mb_msg = MessageId::parse("shell.menu_bar.title")
                .map_err(|e| crate::error::AxTreeError::InvalidWidgetId(e.to_string()))?;
            let mb_title = ui_text.message(&mb_msg, &empty_args);
            let mut mb_spec =
                crate::a11y::AxNodeSpec::new("shell.menu_bar", crate::a11y::AxRole::MenuBar, mb_title.as_ref());
            mb_spec.bounds = bounds_by_id.get("shell.menu_bar").copied().unwrap_or(crate::a11y::AxBounds::ZERO);
            mb_spec.state.detail = Some("visible".to_string());
            mb_spec.attrs.message_id = Some(mb_msg);
            let mb_id = builder.add_node(&root_id, mb_spec)?;
            for entry in &self.menu_bar {
                let key = sanitize_dock_key(&entry.id);
                let item_id = format!("shell.menu_bar/{key}");
                let item_label = ui_text.message(&entry.title, &empty_args);
                let mut item_spec =
                    crate::a11y::AxNodeSpec::new(item_id.clone(), crate::a11y::AxRole::MenuItem, item_label.as_ref());
                item_spec.bounds = bounds_by_id.get(&item_id).copied().unwrap_or(crate::a11y::AxBounds::ZERO);
                item_spec.state.interactive = true;
                item_spec.state.keyboard_focusable = true;
                item_spec.attrs.command = Some(entry.command.clone());
                item_spec.attrs.message_id = Some(entry.title.clone());
                let _ = builder.add_node(&mb_id, item_spec)?;
            }
        }

        let open_ids = self.open_panel_ids();
        for panel_id in &open_ids {
            let ui_nodes = self
                .render_panel_with_l10n(panel_id, scale_ctx, Arc::clone(&ui_text))
                .map_err(|e| crate::error::AxTreeError::UnknownWidget(e.to_string()))?;
            let meta = self
                .panels
                .get(panel_id)
                .map(|p| p.meta.clone())
                .ok_or_else(|| crate::error::AxTreeError::UnknownWidget(panel_id.as_str().to_string()))?;
            let panel_name = ui_nodes
                .iter()
                .find(|n| n.role == crate::panel::UiRole::Heading && !n.label.trim().is_empty())
                .map_or_else(|| ui_text.message(&meta.title, &empty_args).into_owned(), |n| n.label.clone());
            let panel_bounds = bounds_by_id.get(panel_id.as_str()).copied().unwrap_or(crate::a11y::AxBounds::ZERO);
            let _ =
                builder.add_panel(panel_id, &panel_name, Some(meta.title), panel_bounds, &ui_nodes, bounds_by_id)?;
        }

        if let Some(bar_arc) = &self.status_bar {
            let bar = bar_arc.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = bar.project_into_ax_tree(&mut builder, &root_id, scale_ctx, Arc::clone(&ui_text), bounds_by_id)?;
        }

        if let Some(dialog) = &self.active_dialog {
            let key = sanitize_dock_key(&dialog.id);
            let dlg_id = format!("shell.dialog/{key}");
            let dlg_label = ui_text.message(&dialog.title, &empty_args);
            let mut dlg_spec =
                crate::a11y::AxNodeSpec::new(dlg_id.clone(), crate::a11y::AxRole::Dialog, dlg_label.as_ref());
            dlg_spec.bounds = bounds_by_id.get(&dlg_id).copied().unwrap_or(crate::a11y::AxBounds::ZERO);
            dlg_spec.state.modal = dialog.modal;
            dlg_spec.state.detail = Some(if dialog.modal { "modal" } else { "open" }.to_string());
            dlg_spec.attrs.message_id = Some(dialog.title.clone());
            let _ = builder.add_node(&root_id, dlg_spec)?;
        }

        if let Some(label) = self.announcements.front() {
            let mut event = crate::a11y::AxNodeSpec::new("shell.reserved.status", crate::a11y::AxRole::Status, *label);
            event.state.live = crate::a11y::LiveRegion::Assertive;
            builder.add_node(&root_id, event)?;
        }
        let tree = builder.finish(focus, self.focused())?;
        self.announcements.pop_front();
        Ok(tree)
    }

    /// Shows and focuses a registered panel while constructing its deterministic
    /// [`crate::theme::PanelTransition`] under `policy` (`REQ-VIZ.SHELL.THEME.SCALE-003`, `AC-3`).
    ///
    /// Fails atomically if `id` is unregistered or `tokens` lacks `motion.panel.open`.
    pub fn show_with_motion(
        &mut self,
        id: &PanelId,
        tokens: &crate::theme::ThemeTokens,
        policy: crate::theme::MotionPolicy,
    ) -> Result<crate::theme::PanelTransition, DockError> {
        self.require_registered(id)?;
        let transition = crate::theme::PanelTransition::panel_open(tokens, policy).ok_or_else(|| {
            DockError::InvalidDockOperation(format!(
                "theme {} missing required motion token {}",
                tokens.id.as_str(),
                crate::theme::MOTION_PANEL_OPEN
            ))
        })?;
        self.show(id)?;
        Ok(transition)
    }

    /// Sets hosted menu-bar entries.
    pub fn set_menu_bar(&mut self, entries: Vec<MenuEntry>) {
        self.menu_bar = entries;
    }

    /// Current hosted menu-bar entries.
    pub fn menu_bar(&self) -> &[MenuEntry] {
        &self.menu_bar
    }

    /// Attaches the single-source generated [`crate::palette::keymap::MenuBar`] (`REQ-VIZ.SHELL.PALETTE.KEYMAP-001`).
    pub fn set_generated_menu_bar(&mut self, bar: crate::palette::keymap::MenuBar) {
        self.generated_menu_bar = Some(bar);
    }

    /// Currently attached single-source generated menu bar, if set.
    pub fn generated_menu_bar(&self) -> Option<&crate::palette::keymap::MenuBar> {
        self.generated_menu_bar.as_ref()
    }

    /// Attaches an optional provenance [`crate::dock::statbar::StatusBar`] to shell chrome
    /// (`VIZ.SHELL.DOCK.STATBAR`). Leaving it unset keeps default `DockHost` accessibility trees
    /// unchanged.
    pub fn set_status_bar(&mut self, bar: Arc<Mutex<crate::dock::statbar::StatusBar>>) {
        self.status_bar = Some(bar);
    }

    /// Detaches and returns the hosted provenance status bar, if any.
    pub fn clear_status_bar(&mut self) -> Option<Arc<Mutex<crate::dock::statbar::StatusBar>>> {
        self.status_bar.take()
    }

    /// Currently attached provenance status bar, if set.
    pub fn status_bar(&self) -> Option<&Arc<Mutex<crate::dock::statbar::StatusBar>>> {
        self.status_bar.as_ref()
    }

    /// Opens a dialog on the host dialog surface.
    pub fn open_dialog(&mut self, dialog: DialogSpec) {
        self.active_dialog = Some(dialog);
    }

    /// Closes the active dialog, returning it if one was open.
    pub fn close_dialog(&mut self) -> Option<DialogSpec> {
        self.active_dialog.take()
    }

    /// Currently open dialog, if any.
    pub fn active_dialog(&self) -> Option<&DialogSpec> {
        self.active_dialog.as_ref()
    }

    /// Splits `target`'s leaf to place `moved` alongside it (`ratio_bps` in `1..=9999`).
    pub fn split_panel(
        &mut self,
        target: &PanelId,
        moved: &PanelId,
        axis: SplitAxis,
        ratio_bps: u16,
    ) -> Result<(), DockError> {
        if !(1..=9999).contains(&ratio_bps) {
            return Err(DockError::InvalidDockOperation(format!("ratio_bps {ratio_bps} must be in 1..=9999")));
        }
        if target == moved {
            return Err(DockError::InvalidDockOperation("cannot split a panel against itself".into()));
        }
        self.require_registered(target)?;
        self.require_registered(moved)?;
        if self.hidden.contains(target) {
            return Err(DockError::InvalidDockOperation(format!("split target {target} is currently closed")));
        }

        // Snapshot before mutation so any error stays atomic.
        let prev_primary = self.primary_tree.clone();
        let prev_floating = self.floating.clone();
        let prev_hidden = self.hidden.clone();

        self.detach_anywhere(moved);
        self.hidden.remove(moved);

        let inserted = self.split_anywhere(target, moved, axis, ratio_bps);
        if !inserted {
            self.primary_tree = prev_primary;
            self.floating = prev_floating;
            self.hidden = prev_hidden;
            return Err(DockError::InvalidDockOperation(format!("split target {target} not docked")));
        }
        self.focused = Some(moved.clone());
        Ok(())
    }

    /// Moves `moved` into `target`'s leaf as its active tab.
    pub fn tab_panel(&mut self, target: &PanelId, moved: &PanelId) -> Result<(), DockError> {
        if target == moved {
            return Err(DockError::InvalidDockOperation("cannot tab a panel into itself".into()));
        }
        self.require_registered(target)?;
        self.require_registered(moved)?;
        if self.hidden.contains(target) {
            return Err(DockError::InvalidDockOperation(format!("tab target {target} is currently closed")));
        }

        let prev_primary = self.primary_tree.clone();
        let prev_floating = self.floating.clone();
        let prev_hidden = self.hidden.clone();

        self.detach_anywhere(moved);
        self.hidden.remove(moved);

        let inserted = self.tab_anywhere(target, moved);
        if !inserted {
            self.primary_tree = prev_primary;
            self.floating = prev_floating;
            self.hidden = prev_hidden;
            return Err(DockError::InvalidDockOperation(format!("tab target {target} not docked")));
        }
        self.focused = Some(moved.clone());
        Ok(())
    }

    /// Tears off `id` into a new secondary / floating OS window sharing `self.shared_gpu_context_id`
    /// (`REQ-VIZ.SHELL.DOCK.HOST-003`, `AC-1`).
    pub fn float_panel(&mut self, id: &PanelId, monitor_index: u32, rect: WindowRect) -> Result<WindowId, DockError> {
        self.require_registered(id)?;
        let rect = rect.validate()?;
        let wid = self.allocate_window_id()?;

        self.detach_anywhere(id);
        self.hidden.remove(id);

        self.floating.insert(
            wid,
            FloatingWindow {
                window_id: wid,
                monitor_index,
                rect,
                tree: DockTree::single(id.clone()),
                shared_gpu_context_id: self.shared_gpu_context_id,
            },
        );
        self.focused = Some(id.clone());
        Ok(wid)
    }

    fn allocate_window_id(&mut self) -> Result<WindowId, DockError> {
        if (self.floating.len() as u64) >= u64::from(u32::MAX) {
            return Err(DockError::InvalidDockOperation("floating window ID space exhausted".into()));
        }
        let mut cand = self.next_window_id.max(1);
        let max_probes = self.floating.len().saturating_add(1);
        for _ in 0..max_probes {
            let wid = WindowId(cand);
            if !self.floating.contains_key(&wid) {
                self.next_window_id = if cand == u32::MAX { 1 } else { cand + 1 };
                return Ok(wid);
            }
            cand = if cand == u32::MAX { 1 } else { cand + 1 };
        }
        Err(DockError::InvalidDockOperation("failed to allocate unused floating window ID".into()))
    }

    /// Re-docks a floating or docked panel `id` back into the primary window alongside or tabbed
    /// with `target`, automatically closing any floating window that becomes empty (`AC-1`).
    pub fn redock_panel(&mut self, id: &PanelId, target: &PanelId, mode: RedockMode) -> Result<(), DockError> {
        if id == target {
            return Err(DockError::InvalidDockOperation("cannot redock a panel onto itself".into()));
        }
        self.require_registered(id)?;
        self.require_registered(target)?;
        if let RedockMode::Split(_, ratio_bps) = mode {
            if !(1..=9999).contains(&ratio_bps) {
                return Err(DockError::InvalidDockOperation(format!("ratio_bps {ratio_bps} must be in 1..=9999")));
            }
        }
        if !self.primary_tree.as_ref().is_some_and(|t| t.contains(target)) {
            return Err(DockError::InvalidDockOperation(format!(
                "redock target {target} is not in the primary dock tree"
            )));
        }

        let prev_primary = self.primary_tree.clone();
        let prev_floating = self.floating.clone();
        let prev_hidden = self.hidden.clone();

        self.detach_anywhere(id);
        self.hidden.remove(id);

        let ok = match (&mut self.primary_tree, mode) {
            (Some(tree), RedockMode::Tab) => tree.insert_tab(target, id),
            (Some(tree), RedockMode::Split(axis, ratio_bps)) => tree.split_at(target, id, axis, ratio_bps),
            (None, _) => false,
        };
        if !ok {
            self.primary_tree = prev_primary;
            self.floating = prev_floating;
            self.hidden = prev_hidden;
            return Err(DockError::InvalidDockOperation(format!("failed to redock {id} onto {target}")));
        }
        self.focused = Some(id.clone());
        Ok(())
    }

    /// Re-docks a floated (or hidden) panel directly as the root of an empty primary window
    /// (`self.primary_tree.is_none()`), pruning its now-empty floating window.
    ///
    /// Returns [`DockError::InvalidDockOperation`] if the primary dock tree is already non-empty
    /// (use [`Self::redock_panel`] to target an existing primary panel).
    pub fn redock_to_primary_root(&mut self, id: &PanelId) -> Result<(), DockError> {
        self.require_registered(id)?;
        if self.primary_tree.is_some() {
            return Err(DockError::InvalidDockOperation(
                "primary dock tree is not empty; use redock_panel with a target".into(),
            ));
        }
        self.detach_anywhere(id);
        self.hidden.remove(id);
        self.primary_tree = Some(DockTree::single(id.clone()));
        self.focused = Some(id.clone());
        Ok(())
    }

    /// Pure, zero-mutation preview of [`Self::apply_dock_snapshot`], preserving `self.focused`
    /// when it remains open (`VIZ.SHELL.DOCK.LAYOUT` Stage-6 / `dry_run` planning).
    pub fn preview_apply_dock_snapshot(
        &self,
        primary: Option<DockTree>,
        floating: Vec<FloatingWindow>,
    ) -> Result<DockSnapshotPlan, DockError> {
        let registered: BTreeSet<PanelId> = self.panels.keys().cloned().collect();
        let viewports: BTreeSet<PanelId> =
            self.panels.iter().filter(|(_, p)| p.meta.is_viewport).map(|(id, _)| id.clone()).collect();
        plan_dock_snapshot_for_panels(
            SnapshotPanelTarget {
                registered: &registered,
                viewports: &viewports,
                shared_gpu_context_id: self.shared_gpu_context_id,
            },
            primary,
            floating,
            None,
            self.focused.as_ref(),
            true,
        )
    }

    /// Pure, zero-mutation preview of [`Self::apply_dock_snapshot_with_focus`]: restores
    /// `preferred_focus` when present and open, otherwise picks deterministically from open panels.
    pub fn preview_apply_dock_snapshot_with_focus(
        &self,
        primary: Option<DockTree>,
        floating: Vec<FloatingWindow>,
        preferred_focus: Option<&PanelId>,
    ) -> Result<DockSnapshotPlan, DockError> {
        let registered: BTreeSet<PanelId> = self.panels.keys().cloned().collect();
        let viewports: BTreeSet<PanelId> =
            self.panels.iter().filter(|(_, p)| p.meta.is_viewport).map(|(id, _)| id.clone()).collect();
        plan_dock_snapshot_for_panels(
            SnapshotPanelTarget {
                registered: &registered,
                viewports: &viewports,
                shared_gpu_context_id: self.shared_gpu_context_id,
            },
            primary,
            floating,
            preferred_focus,
            None,
            false,
        )
    }

    /// Applies a persisted dock snapshot (Wave 1 `VIZ.SHELL.DOCK.LAYOUT` AC-3 hook), skipping any
    /// unregistered panel IDs and returning them in ascending order.
    ///
    /// Fails closed and atomically (leaving `self` untouched) if any tree violates
    /// [`DockTree::validate_invariants`], if any `PanelId` appears more than once across primary
    /// and floating windows, if any floating window uses reserved `WindowId(0)`, if floating
    /// window IDs collide, or if any floating [`WindowRect`] has zero width/height.
    pub fn apply_dock_snapshot(
        &mut self,
        primary: Option<DockTree>,
        floating: Vec<FloatingWindow>,
    ) -> Result<Vec<PanelId>, DockError> {
        let plan = self.preview_apply_dock_snapshot(primary, floating)?;
        self.primary_tree = plan.primary_tree;
        self.floating = plan.floating;
        self.next_window_id = plan.next_window_id;
        self.hidden = plan.hidden;
        self.focused = plan.focused;
        Ok(plan.skipped)
    }

    /// Applies a persisted dock snapshot and restores `focused` to `preferred_focus` when still
    /// open (otherwise falling back deterministically to the first open panel), returning any
    /// skipped unregistered panel IDs sorted ascending (`REQ-VIZ.SHELL.DOCK.LAYOUT-002`, `AC-1`).
    pub fn apply_dock_snapshot_with_focus(
        &mut self,
        primary: Option<DockTree>,
        floating: Vec<FloatingWindow>,
        preferred_focus: Option<&PanelId>,
    ) -> Result<Vec<PanelId>, DockError> {
        let plan = self.preview_apply_dock_snapshot_with_focus(primary, floating, preferred_focus)?;
        self.primary_tree = plan.primary_tree;
        self.floating = plan.floating;
        self.next_window_id = plan.next_window_id;
        self.hidden = plan.hidden;
        self.focused = plan.focused;
        Ok(plan.skipped)
    }

    /// Canonical RFC 8785 dock snapshot value for `AC-1` golden verification.
    pub fn snapshot_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert(
            "floating".to_string(),
            CValue::Arr(self.floating.values().map(|w| w.to_cvalue(self.shared_gpu_context_id)).collect()),
        );
        m.insert(
            "focused".to_string(),
            match &self.focused {
                Some(id) => CValue::Str(id.as_str().to_string()),
                None => CValue::Null,
            },
        );
        m.insert("format".to_string(), CValue::Str("fid.dock.snapshot".to_string()));
        m.insert(
            "hidden".to_string(),
            CValue::Arr(self.hidden.iter().map(|id| CValue::Str(id.as_str().to_string())).collect()),
        );
        m.insert(
            "primary".to_string(),
            match &self.primary_tree {
                Some(tree) => tree.to_cvalue(),
                None => CValue::Null,
            },
        );
        m.insert(
            "registered".to_string(),
            CValue::Arr(self.panels.keys().map(|id| CValue::Str(id.as_str().to_string())).collect()),
        );
        m.insert("version".to_string(), CValue::Num(1.0));
        CValue::Obj(m)
    }

    /// Canonical RFC 8785 JSON bytes of [`Self::snapshot_cvalue`].
    pub fn snapshot_canonical_json(&self) -> Result<Vec<u8>, ShellError> {
        Ok(to_canonical_bytes(&self.snapshot_cvalue())?)
    }

    /// Exports registered panels as RFC 8785 canonical `panels.json` (`fid.panels` v1, sorted
    /// ascending by `id`, item keys `crate`, `id`, `title`), matching `schemas/panels-1.json` and
    /// `fid_app_manifest::read_id_list` (`REQ-VIZ.SHELL.DOCK.HOST-005`, `AC-4`).
    pub fn export_panels_json(&self) -> Result<Vec<u8>, ShellError> {
        let panels: Vec<CValue> = self
            .panels
            .values()
            .map(|entry| {
                let mut item = BTreeMap::new();
                item.insert("crate".to_string(), CValue::Str(entry.meta.owning_crate.clone()));
                item.insert("id".to_string(), CValue::Str(entry.meta.id.as_str().to_string()));
                item.insert("title".to_string(), CValue::Str(entry.meta.title.as_str().to_string()));
                CValue::Obj(item)
            })
            .collect();

        let mut root = BTreeMap::new();
        root.insert("format".to_string(), CValue::Str("fid.panels".to_string()));
        root.insert("panels".to_string(), CValue::Arr(panels));
        root.insert("version".to_string(), CValue::Num(1.0));
        Ok(to_canonical_bytes(&CValue::Obj(root))?)
    }

    /// Registers the 3 built-in demo panels (`viz.viewport`, `viz.tree`, `viz.results`) matching
    /// `build.rs` and producing all 6 `REQUIRED_A11Y_ROLES` via [`PanelUi`].
    pub fn register_demo_panels(&mut self) -> Result<(), DockError> {
        // Document-content demo fixtures (simulated CAD/project entity names and kernel values,
        // NOT UI chrome strings — UI chrome comes strictly from MessageId via UiText).
        const DEMO_TREE_ENTITIES: [(&str, &str, &str, bool); 3] = [
            ("datum_a", "Datum A Plane", "selected, conforms", true),
            ("bore_cyl", "Bore Cylinder", "unselected, conforms", false),
            ("pos_tol", "Position 0.100", "unselected, nonconforms", false),
        ];
        const DEMO_RESULT_ROWS: [(&str, &str, &str, &str, &str, &str); 3] = [
            ("row_1", "Bore Dia", "row 1", "val_1", "12.0000", "conforms"),
            ("row_2", "Flatness A", "row 2", "val_2", "0.0500", "conforms"),
            ("row_3", "Position B", "row 3", "val_3", "-0.0120", "nonconforms"),
        ];

        let vp_title = MessageId::parse("panel.viz.viewport.title")?;
        let vp_canvas = MessageId::parse("panel.viz.viewport.canvas")?;
        let vp_fit = MessageId::parse("panel.viz.viewport.fit_view")?;
        let fit_cmd = CommandId::parse("view.fit@1").ok();
        let vp_title_render = vp_title.clone();
        self.register(PanelDecl {
            id: PanelId::parse(DEMO_PANEL_VIEWPORT)?,
            owning_crate: "fid-shell".to_string(),
            title: vp_title,
            default_area: DockArea::Center,
            is_viewport: true,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                ui.heading("title", vp_title_render.clone(), None);
                ui.viewport_slot("canvas", vp_canvas.clone(), "active");
                ui.button("fit_view", vp_fit.clone(), fit_cmd.clone(), "enabled");
            }),
        })?;

        let tree_title = MessageId::parse("panel.viz.tree.title")?;
        let tree_elements = MessageId::parse("panel.viz.tree.elements")?;
        let tree_title_render = tree_title.clone();
        self.register(PanelDecl {
            id: PanelId::parse(DEMO_PANEL_TREE)?,
            owning_crate: "fid-shell".to_string(),
            title: tree_title,
            default_area: DockArea::Left,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                ui.heading("title", tree_title_render.clone(), None);
                ui.tree("elements", tree_elements.clone(), "3 items", |tree| {
                    for &(key, entity_name, state, selected) in &DEMO_TREE_ENTITIES {
                        tree.tree_item(key, UntrustedText::from_content(entity_name), state, selected);
                    }
                });
            }),
        })?;

        let res_title = MessageId::parse("panel.viz.results.title")?;
        let res_chars = MessageId::parse("panel.viz.results.characteristics")?;
        let col_char = MessageId::parse("panel.viz.results.col_characteristic")?;
        let col_actual = MessageId::parse("panel.viz.results.col_actual_mm")?;
        let mut parsed_rows = Vec::with_capacity(DEMO_RESULT_ROWS.len());
        for &(rkey, rname, rstate, ckey, kval, cstate) in &DEMO_RESULT_ROWS {
            let kv = KernelFormattedValue::from_kernel_string(kval)
                .map_err(|e| DockError::InvalidIdentifier(e.to_string()))?;
            parsed_rows.push((rkey, rname, rstate, ckey, kv, cstate));
        }
        let res_title_render = res_title.clone();
        self.register(PanelDecl {
            id: PanelId::parse(DEMO_PANEL_RESULTS)?,
            owning_crate: "fid-shell".to_string(),
            title: res_title,
            default_area: DockArea::Bottom,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                ui.heading("title", res_title_render.clone(), None);
                ui.table("characteristics", res_chars.clone(), "3 rows", |tbl| {
                    tbl.column_header("col_char", col_char.clone(), "column 1");
                    tbl.column_header("col_actual", col_actual.clone(), "column 2");
                    for &(rkey, rname, rstate, ckey, ref kv, cstate) in &parsed_rows {
                        tbl.row_header(rkey, UntrustedText::from_content(rname), rstate);
                        tbl.table_cell(ckey, kv.clone(), cstate, Some("actual_mm"));
                    }
                });
            }),
        })?;
        Ok(())
    }

    fn require_registered(&self, id: &PanelId) -> Result<(), DockError> {
        if self.panels.contains_key(id) {
            Ok(())
        } else {
            Err(DockError::UnknownPanel(id.clone()))
        }
    }

    fn open_viewport_count(&self) -> usize {
        self.panels.iter().filter(|(id, p)| p.meta.is_viewport && !self.hidden.contains(*id)).count()
    }

    fn attach_default(&mut self, id: PanelId, area: DockArea) {
        let Some(existing) = self.primary_tree.take() else {
            self.primary_tree = Some(DockTree::single(id));
            return;
        };
        let leaf = Box::new(DockTree::single(id));
        let next = match area {
            DockArea::Left => DockTree::Split {
                axis: SplitAxis::Horizontal,
                ratio_bps: 2500,
                first: leaf,
                second: Box::new(existing),
            },
            DockArea::Right => DockTree::Split {
                axis: SplitAxis::Horizontal,
                ratio_bps: 7500,
                first: Box::new(existing),
                second: leaf,
            },
            DockArea::Top => {
                DockTree::Split { axis: SplitAxis::Vertical, ratio_bps: 2500, first: leaf, second: Box::new(existing) }
            }
            DockArea::Bottom => {
                DockTree::Split { axis: SplitAxis::Vertical, ratio_bps: 7000, first: Box::new(existing), second: leaf }
            }
            DockArea::Center => DockTree::Split {
                axis: SplitAxis::Horizontal,
                ratio_bps: 5000,
                first: Box::new(existing),
                second: leaf,
            },
        };
        self.primary_tree = Some(next);
    }

    fn detach_anywhere(&mut self, id: &PanelId) {
        if let Some(tree) = self.primary_tree.take() {
            let (rem, removed) = tree.detach(id);
            self.primary_tree = rem;
            if removed {
                return;
            }
        }
        let mut empty_wid = None;
        for (wid, win) in &mut self.floating {
            if win.tree.contains(id) {
                let old = std::mem::replace(&mut win.tree, DockTree::Leaf { tabs: Vec::new(), active: 0 });
                let (rem, _) = old.detach(id);
                if let Some(t) = rem {
                    win.tree = t;
                } else {
                    empty_wid = Some(*wid);
                }
                break;
            }
        }
        if let Some(wid) = empty_wid {
            self.floating.remove(&wid);
        }
    }

    fn split_anywhere(&mut self, target: &PanelId, moved: &PanelId, axis: SplitAxis, ratio_bps: u16) -> bool {
        if let Some(tree) = &mut self.primary_tree {
            if tree.split_at(target, moved, axis, ratio_bps) {
                return true;
            }
        }
        for win in self.floating.values_mut() {
            if win.tree.split_at(target, moved, axis, ratio_bps) {
                return true;
            }
        }
        false
    }

    fn tab_anywhere(&mut self, target: &PanelId, moved: &PanelId) -> bool {
        if let Some(tree) = &mut self.primary_tree {
            if tree.insert_tab(target, moved) {
                return true;
            }
        }
        for win in self.floating.values_mut() {
            if win.tree.insert_tab(target, moved) {
                return true;
            }
        }
        false
    }

    fn first_open_panel(&self) -> Option<PanelId> {
        if let Some(tree) = &self.primary_tree {
            let mut v = Vec::new();
            tree.collect_panels(&mut v);
            if let Some(first) = v.into_iter().next() {
                return Some(first);
            }
        }
        for win in self.floating.values() {
            let mut v = Vec::new();
            win.tree.collect_panels(&mut v);
            if let Some(first) = v.into_iter().next() {
                return Some(first);
            }
        }
        None
    }
}

impl PanelHost for DockHost {
    fn register(&mut self, decl: PanelDecl) -> Result<(), DockError> {
        validate_crate_name(&decl.owning_crate)?;
        if self.panels.contains_key(&decl.id) {
            return Err(DockError::DuplicatePanel(decl.id));
        }
        let id = decl.id.clone();
        let area = decl.default_area;
        let meta = decl.meta();
        self.panels.insert(id.clone(), RegisteredPanel { meta, render: decl.render });
        self.attach_default(id.clone(), area);
        self.focused = Some(id);
        Ok(())
    }

    fn show(&mut self, id: &PanelId) -> Result<(), DockError> {
        let area = self.panels.get(id).ok_or_else(|| DockError::UnknownPanel(id.clone()))?.meta.default_area;
        if self.hidden.remove(id) {
            self.attach_default(id.clone(), area);
        } else {
            let _ = self.focus(id);
        }
        self.focused = Some(id.clone());
        Ok(())
    }

    fn focus(&mut self, id: &PanelId) -> Result<(), DockError> {
        self.require_registered(id)?;
        if self.hidden.contains(id) {
            return Err(DockError::InvalidDockOperation(format!("cannot focus closed panel {id}")));
        }
        if let Some(tree) = &mut self.primary_tree {
            let _ = tree.activate(id);
        }
        for win in self.floating.values_mut() {
            let _ = win.tree.activate(id);
        }
        self.focused = Some(id.clone());
        Ok(())
    }

    fn close(&mut self, id: &PanelId) -> Result<(), DockError> {
        let is_viewport = self.panels.get(id).ok_or_else(|| DockError::UnknownPanel(id.clone()))?.meta.is_viewport;
        if self.hidden.contains(id) {
            return Ok(());
        }
        if is_viewport && self.open_viewport_count() <= 1 {
            return Err(DockError::LastViewport);
        }
        self.detach_anywhere(id);
        self.hidden.insert(id.clone());
        if self.focused.as_ref() == Some(id) {
            self.focused = self.first_open_panel();
        }
        Ok(())
    }
}

/// Static metadata descriptors for the 3 built-in demo panels, sorted ascending by ID.
pub fn demo_panel_metas() -> Result<Vec<PanelMeta>, DockError> {
    let mut host = DockHost::new(1);
    host.register_demo_panels()?;
    Ok(host.panel_metas())
}

fn as_obj<'a>(v: &'a CValue, ctx: &str) -> Result<&'a BTreeMap<String, CValue>, DockError> {
    match v {
        CValue::Obj(m) => Ok(m),
        _ => Err(DockError::InvalidDockOperation(format!("expected JSON object for {ctx}"))),
    }
}

fn req_str<'a>(obj: &'a BTreeMap<String, CValue>, key: &str) -> Result<&'a str, DockError> {
    match obj.get(key) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(DockError::InvalidDockOperation(format!("missing or non-string field {key:?}"))),
    }
}

fn req_u32(obj: &BTreeMap<String, CValue>, key: &str) -> Result<u32, DockError> {
    match obj.get(key) {
        Some(CValue::Num(f)) if f.is_finite() && f.fract() == 0.0 && *f >= 0.0 && *f <= f64::from(u32::MAX) => {
            Ok(*f as u32)
        }
        _ => Err(DockError::InvalidDockOperation(format!("missing or invalid u32 field {key:?}"))),
    }
}

fn req_i32(obj: &BTreeMap<String, CValue>, key: &str) -> Result<i32, DockError> {
    match obj.get(key) {
        Some(CValue::Num(f))
            if f.is_finite() && f.fract() == 0.0 && *f >= f64::from(i32::MIN) && *f <= f64::from(i32::MAX) =>
        {
            Ok(*f as i32)
        }
        _ => Err(DockError::InvalidDockOperation(format!("missing or invalid i32 field {key:?}"))),
    }
}

fn sanitize_dock_key(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '@') { c } else { '_' })
        .take(crate::a11y::MAX_KEY_SEGMENT_BYTES)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "item".to_string()
    } else {
        cleaned
    }
}

fn resolve_menu_label(title_id: Option<&MessageId>, fallback: &str, ui_text: &dyn UiText, empty_args: &Args) -> String {
    if let Some(id) = title_id {
        let rendered = ui_text.message(id, empty_args);
        let sentinel = format!("[{}]", id.as_str());
        if rendered.as_ref() != sentinel.as_str() {
            return crate::panel::sanitize_untrusted_text(rendered.as_ref());
        }
    }
    crate::panel::sanitize_untrusted_text(fallback)
}

fn menu_item_widget_path(group_path: &str, action: &crate::palette::keymap::KeyAction) -> String {
    let raw = action.as_str();
    if raw.len() <= crate::a11y::MAX_KEY_SEGMENT_BYTES {
        return format!("{group_path}/{}", sanitize_dock_key(raw));
    }
    match action {
        crate::palette::keymap::KeyAction::Command(cid) => {
            let name = cid.name();
            let name_seg = if name.len() <= crate::a11y::MAX_KEY_SEGMENT_BYTES {
                sanitize_dock_key(name)
            } else {
                let h = fid_canon::digest_bytes(name.as_bytes()).0;
                let suffix = format!("_{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3]);
                let max_prefix = crate::a11y::MAX_KEY_SEGMENT_BYTES.saturating_sub(suffix.len());
                let prefix: String = name
                    .chars()
                    .map(
                        |c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '@') { c } else { '_' },
                    )
                    .take(max_prefix)
                    .collect();
                format!("{prefix}{suffix}")
            };
            format!("{group_path}/{name_seg}/{}", cid.major())
        }
        crate::palette::keymap::KeyAction::GuiAction(_) => {
            let h = fid_canon::digest_bytes(raw.as_bytes()).0;
            let suffix = format!("_{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3]);
            let max_prefix = crate::a11y::MAX_KEY_SEGMENT_BYTES.saturating_sub(suffix.len());
            let prefix: String = raw
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '@') { c } else { '_' })
                .take(max_prefix)
                .collect();
            format!("{group_path}/{prefix}{suffix}")
        }
    }
}

fn project_generated_menu_group(
    builder: &mut crate::a11y::AxTreeBuilder,
    parent_ax_id: &crate::a11y::WidgetId,
    parent_path: &str,
    group: &crate::palette::keymap::MenuGroup,
    ui_text: &dyn UiText,
    empty_args: &Args,
    bounds_by_id: &BTreeMap<String, crate::a11y::AxBounds>,
) -> Result<(), crate::error::AxTreeError> {
    let group_key = sanitize_dock_key(group.slug());
    let group_path = format!("{parent_path}/{group_key}");
    let group_label = resolve_menu_label(group.title_id(), group.label(), ui_text, empty_args);
    let mut group_spec =
        crate::a11y::AxNodeSpec::new(group_path.clone(), crate::a11y::AxRole::Menu, group_label.as_str());
    group_spec.bounds = bounds_by_id.get(&group_path).copied().unwrap_or(crate::a11y::AxBounds::ZERO);
    group_spec.attrs.message_id = group.title_id().cloned();
    let group_ax_id = builder.add_node(parent_ax_id, group_spec)?;

    for sub in group.subgroups() {
        project_generated_menu_group(builder, &group_ax_id, &group_path, sub, ui_text, empty_args, bounds_by_id)?;
    }

    for item in group.items() {
        let item_path = menu_item_widget_path(&group_path, item.action());
        let item_label = resolve_menu_label(item.title_id(), item.label(), ui_text, empty_args);
        let mut item_spec =
            crate::a11y::AxNodeSpec::new(item_path.clone(), crate::a11y::AxRole::MenuItem, item_label.as_str());
        item_spec.bounds = bounds_by_id.get(&item_path).copied().unwrap_or(crate::a11y::AxBounds::ZERO);
        item_spec.state.interactive = true;
        item_spec.state.enabled = item.enabled();
        item_spec.state.keyboard_focusable = item.enabled();
        if !item.enabled() {
            item_spec.state.detail = Some("disabled".to_string());
        }
        item_spec.attrs.command = item.command_id().cloned();
        item_spec.attrs.message_id = item.title_id().cloned();
        item_spec.attrs.keyboard_shortcut = item.shortcut().map(str::to_string);
        item_spec.attrs.description = item.disabled_reason().map(str::to_string);
        let _ = builder.add_node(&group_ax_id, item_spec)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_tree_round_trips_canonical_json() -> Result<(), ShellError> {
        let a = PanelId::parse("viz.tree")?;
        let b = PanelId::parse("viz.viewport")?;
        let c = PanelId::parse("viz.results")?;
        let tree = DockTree::Split {
            axis: SplitAxis::Horizontal,
            ratio_bps: 3000,
            first: Box::new(DockTree::single(a)),
            second: Box::new(DockTree::Leaf { tabs: vec![b, c], active: 1 }),
        };
        let bytes = tree.canonical_bytes()?;
        let parsed = fid_canon::parse(&bytes)?;
        let restored = DockTree::from_cvalue(&parsed)?;
        assert_eq!(restored, tree);
        assert_eq!(restored.canonical_bytes()?, bytes);
        Ok(())
    }

    #[test]
    fn apply_dock_snapshot_skips_unknown_panels_and_preserves_viewport() -> Result<(), DockError> {
        let mut host = DockHost::new(7);
        host.register_demo_panels()?;
        let ghost = PanelId::parse("ghost.panel")?;
        let tree_id = PanelId::parse(DEMO_PANEL_TREE)?;
        let snapshot_tree = DockTree::Split {
            axis: SplitAxis::Horizontal,
            ratio_bps: 5000,
            first: Box::new(DockTree::single(ghost.clone())),
            second: Box::new(DockTree::single(tree_id)),
        };
        let skipped = host.apply_dock_snapshot(Some(snapshot_tree), Vec::new())?;
        assert_eq!(skipped, vec![ghost]);
        let vp_id = PanelId::parse(DEMO_PANEL_VIEWPORT)?;
        assert!(!host.hidden_panels().contains(&vp_id), "viewport must stay open");
        Ok(())
    }

    #[test]
    fn from_cvalue_rejects_duplicate_panel_ids_and_excessive_depth() -> Result<(), ShellError> {
        let same_leaf = fid_canon::parse(br#"{"active":0,"kind":"leaf","tabs":["viz.tree","viz.tree"]}"#)?;
        assert!(matches!(DockTree::from_cvalue(&same_leaf), Err(DockError::InvalidDockOperation(_))));

        let across_split = fid_canon::parse(
            br#"{"axis":"horizontal","first":{"active":0,"kind":"leaf","tabs":["viz.tree"]},"kind":"split","ratio_bps":5000,"second":{"active":0,"kind":"leaf","tabs":["viz.tree"]}}"#,
        )?;
        assert!(matches!(DockTree::from_cvalue(&across_split), Err(DockError::InvalidDockOperation(_))));

        // Build nested CValue trees at exact MAX_DOCK_DEPTH (accepted) and MAX_DOCK_DEPTH + 1 (rejected).
        let build_nested = |depth: usize| -> Result<CValue, DockError> {
            let mut node = DockTree::single(PanelId::parse("p.leaf_base")?).to_cvalue();
            for level in 0..depth {
                let sibling = DockTree::single(PanelId::parse(&format!("p.sib_{level}"))?).to_cvalue();
                let mut m = BTreeMap::new();
                m.insert("axis".to_string(), CValue::Str("horizontal".to_string()));
                m.insert("first".to_string(), node);
                m.insert("kind".to_string(), CValue::Str("split".to_string()));
                m.insert("ratio_bps".to_string(), CValue::Num(5000.0));
                m.insert("second".to_string(), sibling);
                node = CValue::Obj(m);
            }
            Ok(node)
        };

        let at_limit = build_nested(MAX_DOCK_DEPTH)?;
        assert!(DockTree::from_cvalue(&at_limit).is_ok(), "depth == MAX_DOCK_DEPTH must succeed");

        let over_limit = build_nested(MAX_DOCK_DEPTH + 1)?;
        assert!(
            matches!(DockTree::from_cvalue(&over_limit), Err(DockError::InvalidDockOperation(_))),
            "depth > MAX_DOCK_DEPTH must fail closed"
        );
        Ok(())
    }

    #[test]
    fn apply_dock_snapshot_is_atomic_and_rejects_invalid_inputs() -> Result<(), ShellError> {
        let mut host = DockHost::new(9);
        host.register_demo_panels()?;
        let before = host.snapshot_canonical_json()?;

        let vp = PanelId::parse(DEMO_PANEL_VIEWPORT)?;
        let tree = PanelId::parse(DEMO_PANEL_TREE)?;
        let res = PanelId::parse(DEMO_PANEL_RESULTS)?;
        let rect = WindowRect { x: 100, y: 100, width: 640, height: 480 };

        let make_win = |wid: u32, r: WindowRect, t: DockTree| FloatingWindow {
            window_id: WindowId(wid),
            monitor_index: 1,
            rect: r,
            tree: t,
            shared_gpu_context_id: 9,
        };

        // 1. Duplicate PanelId across primary & floating.
        assert!(matches!(
            host.apply_dock_snapshot(
                Some(DockTree::single(tree.clone())),
                vec![make_win(1, rect, DockTree::single(tree.clone()))],
            ),
            Err(DockError::InvalidDockOperation(_))
        ));
        assert_eq!(host.snapshot_canonical_json()?, before);

        // 2. Duplicate PanelId across two floating windows.
        assert!(matches!(
            host.apply_dock_snapshot(
                Some(DockTree::single(vp.clone())),
                vec![
                    make_win(1, rect, DockTree::single(res.clone())),
                    make_win(2, rect, DockTree::single(res.clone())),
                ],
            ),
            Err(DockError::InvalidDockOperation(_))
        ));
        assert_eq!(host.snapshot_canonical_json()?, before);

        // 3. Reserved WindowId(0).
        assert!(matches!(
            host.apply_dock_snapshot(
                Some(DockTree::single(vp.clone())),
                vec![make_win(0, rect, DockTree::single(tree.clone()))],
            ),
            Err(DockError::InvalidDockOperation(_))
        ));
        assert_eq!(host.snapshot_canonical_json()?, before);

        // 4. Duplicate WindowId(1).
        assert!(matches!(
            host.apply_dock_snapshot(
                Some(DockTree::single(vp.clone())),
                vec![
                    make_win(1, rect, DockTree::single(tree.clone())),
                    make_win(1, rect, DockTree::single(res.clone())),
                ],
            ),
            Err(DockError::InvalidDockOperation(_))
        ));
        assert_eq!(host.snapshot_canonical_json()?, before);

        // 5. Out-of-range ratio_bps (0 and 10000).
        for bad_ratio in [0u16, 10000u16] {
            let bad_split = DockTree::Split {
                axis: SplitAxis::Horizontal,
                ratio_bps: bad_ratio,
                first: Box::new(DockTree::single(vp.clone())),
                second: Box::new(DockTree::single(tree.clone())),
            };
            assert!(matches!(
                host.apply_dock_snapshot(Some(bad_split), Vec::new()),
                Err(DockError::InvalidDockOperation(_))
            ));
            assert_eq!(host.snapshot_canonical_json()?, before);
        }

        // 6. Empty tabs & out-of-bounds active index.
        assert!(matches!(
            host.apply_dock_snapshot(Some(DockTree::Leaf { tabs: Vec::new(), active: 0 }), Vec::new()),
            Err(DockError::InvalidDockOperation(_))
        ));
        assert!(matches!(
            host.apply_dock_snapshot(Some(DockTree::Leaf { tabs: vec![vp.clone()], active: 1 }), Vec::new()),
            Err(DockError::InvalidDockOperation(_))
        ));
        assert_eq!(host.snapshot_canonical_json()?, before);

        // 7. Zero-dimension WindowRect.
        let bad_rect = WindowRect { x: 0, y: 0, width: 0, height: 0 };
        assert!(matches!(
            host.apply_dock_snapshot(Some(DockTree::single(vp)), vec![make_win(1, bad_rect, DockTree::single(tree))],),
            Err(DockError::InvalidWindowGeometry(_))
        ));
        assert_eq!(host.snapshot_canonical_json()?, before);

        // 8. Nesting depth > MAX_DOCK_DEPTH.
        let mut deep = DockTree::single(PanelId::parse("p.deep_base")?);
        for level in 0..=MAX_DOCK_DEPTH {
            let sib = DockTree::single(PanelId::parse(&format!("p.deep_{level}"))?);
            deep = DockTree::Split {
                axis: SplitAxis::Horizontal,
                ratio_bps: 5000,
                first: Box::new(deep),
                second: Box::new(sib),
            };
        }
        assert!(matches!(host.apply_dock_snapshot(Some(deep), Vec::new()), Err(DockError::InvalidDockOperation(_))));
        assert_eq!(host.snapshot_canonical_json()?, before);
        Ok(())
    }

    #[test]
    fn float_panel_wraps_u32_max_window_id_without_overwriting_or_orphaning_viewport() -> Result<(), DockError> {
        let mut host = DockHost::new(3);
        host.register_demo_panels()?;
        let vp = PanelId::parse(DEMO_PANEL_VIEWPORT)?;
        let tree = PanelId::parse(DEMO_PANEL_TREE)?;
        let res = PanelId::parse(DEMO_PANEL_RESULTS)?;
        let rect = WindowRect { x: 1920, y: 0, width: 800, height: 600 };

        // Load snapshot placing the lone viewport in WindowId(u32::MAX).
        let _ = host.apply_dock_snapshot(
            Some(DockTree::Split {
                axis: SplitAxis::Horizontal,
                ratio_bps: 5000,
                first: Box::new(DockTree::single(tree.clone())),
                second: Box::new(DockTree::single(res.clone())),
            }),
            vec![FloatingWindow {
                window_id: WindowId(u32::MAX),
                monitor_index: 1,
                rect,
                tree: DockTree::single(vp.clone()),
                shared_gpu_context_id: 3,
            }],
        )?;

        // Floating `res` must wrap cleanly to WindowId(1) without overwriting WindowId(u32::MAX).
        let wid1 = host.float_panel(&res, 1, rect)?;
        assert_eq!(wid1, WindowId(1));
        assert!(host.floating_windows().get(&WindowId(u32::MAX)).is_some_and(|w| w.tree.contains(&vp)));
        assert!(host.floating_windows().get(&WindowId(1)).is_some_and(|w| w.tree.contains(&res)));
        assert_eq!(host.close(&vp), Err(DockError::LastViewport));

        // Even if WindowId(1) and WindowId(u32::MAX) are both occupied and next_window_id points at u32::MAX,
        // float_panel skips occupied IDs and allocates WindowId(2).
        host.next_window_id = u32::MAX;
        let wid2 = host.float_panel(&tree, 1, rect)?;
        assert_eq!(wid2, WindowId(2));
        assert_eq!(host.floating_windows().len(), 3);
        assert!(host.floating_windows().get(&WindowId(u32::MAX)).is_some_and(|w| w.tree.contains(&vp)));
        Ok(())
    }

    #[test]
    fn detach_preserves_active_tab_and_redock_to_primary_root_restores_lone_floated_viewport() -> Result<(), DockError>
    {
        let a = PanelId::parse("viz.alpha")?;
        let b = PanelId::parse("viz.beta")?;
        let c = PanelId::parse("viz.gamma")?;

        // Removing tab before `active` decrements `active` so the same tab stays active.
        let leaf = DockTree::Leaf { tabs: vec![a.clone(), b.clone(), c.clone()], active: 2 };
        let (rem, removed) = leaf.detach(&a);
        assert!(removed);
        assert_eq!(rem, Some(DockTree::Leaf { tabs: vec![b.clone(), c.clone()], active: 1 }));

        // Removing tab after `active` keeps `active` unchanged.
        let leaf2 = DockTree::Leaf { tabs: vec![a.clone(), b.clone(), c.clone()], active: 0 };
        let (rem2, removed2) = leaf2.detach(&c);
        assert!(removed2);
        assert_eq!(rem2, Some(DockTree::Leaf { tabs: vec![a, b], active: 0 }));

        // Float all panels (including lone viewport) so primary_tree becomes None, then redock viewport to primary root.
        let mut host = DockHost::new(5);
        host.register_demo_panels()?;
        let vp = PanelId::parse(DEMO_PANEL_VIEWPORT)?;
        let tree = PanelId::parse(DEMO_PANEL_TREE)?;
        let res = PanelId::parse(DEMO_PANEL_RESULTS)?;
        let rect = WindowRect { x: 100, y: 100, width: 640, height: 480 };

        let _ = host.float_panel(&tree, 1, rect)?;
        let _ = host.float_panel(&res, 1, rect)?;
        let vp_wid = host.float_panel(&vp, 1, rect)?;
        assert!(host.primary_tree().is_none());
        assert!(host.floating_windows().contains_key(&vp_wid));

        host.redock_to_primary_root(&vp)?;
        assert_eq!(host.primary_tree(), Some(&DockTree::single(vp.clone())));
        assert!(!host.floating_windows().contains_key(&vp_wid), "empty floating window must be pruned");
        assert_eq!(host.focused(), Some(&vp));

        // Once primary_tree is non-empty, redock_to_primary_root fails closed.
        assert!(matches!(host.redock_to_primary_root(&tree), Err(DockError::InvalidDockOperation(_))));
        Ok(())
    }
}
