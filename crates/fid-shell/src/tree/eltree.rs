//! Element tree panel `viz.tree` (spec node `VIZ.SHELL.TREE.ELTREE`).
//!
//! [`ElementTree`] is a read-only copy of the project's element list plus what only the panel
//! knows: which rows are open, selected, focused, filtered or being renamed. Every edit goes out
//! as a registry command through [`ShellBus`], and the rows change only when
//! [`ElementTree::refresh`] reads the project again (REQ-001). Only the rows in view become
//! widgets (REQ-002).

use crate::a11y::AxPositionMeta;
use crate::bus::ShellBus;
use crate::dock::host::DockHost;
use crate::error::{DockError, ShellError};
use crate::panel::{DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiStyleToken};
use crate::theme::l10n::{Args, UntrustedText};
use crate::theme::UiNumber;
use crate::tree::results::ResultOutcome;
use fid_canon::CValue;
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, Digest, PrincipalKind, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

/// The panel's stable ID.
pub const TREE_PANEL_ID: &str = "viz.tree";
/// Changes what a viewport shows.
pub const TREE_VISIBILITY_CMD: &str = "view.set_visibility@1";
/// Renames an element or a group.
pub const TREE_RENAME_CMD: &str = "project.rename_element@1";
/// Moves elements and groups under another group.
pub const TREE_MOVE_CMD: &str = "project.move_element@1";
const LIST_CMD: &str = "project.list_elements@1";
const DESCRIBE_CMD: &str = "project.describe_element@1";
/// Types of which nothing is drawn.
pub const NO_SHAPE: [&str; 11] = [
    "report",
    "scan.field",
    "scan.alignment",
    "scan.cad",
    "scan.section",
    "scan.slice",
    "scan.thickness",
    "scan.selection",
    "scan.label",
    "scan.extremes",
    "scan.result",
];
/// Most rows the panel holds.
pub const MAX_TREE_ROWS: usize = 100_000;
/// Longest filter text, in bytes.
pub const MAX_TREE_FILTER_BYTES: usize = 256;
/// Longest name the rename command takes, in characters.
pub const MAX_TREE_NAME_CHARS: usize = 256;
/// Most rows drawn at once.
pub const MAX_VISIBLE_TREE_ROWS: usize = 512;
/// Deepest nesting; a deeper row is drawn at this level.
const MAX_LEVEL: u32 = 32;

/// Why an operation of the element tree did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeError {
    /// No row has this entity ID.
    UnknownRow(String),
    /// Two rows have the same entity ID.
    DuplicateRow(String),
    /// The row is read-only: the command that made it, and why it cannot be edited.
    ReadOnly {
        entity_id: String,
        command: String,
    },
    TooManyRows {
        count: usize,
        limit: usize,
    },
    FilterTooLong {
        bytes: usize,
        limit: usize,
    },
    NameTooLong {
        chars: usize,
        limit: usize,
    },
    /// A query of the project failed.
    Query {
        code: String,
        detail: String,
    },
    /// The bus refused the call as an edit or a read.
    Shell(ShellError),
}

impl TreeError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &str {
        match self {
            Self::UnknownRow(_) => "UnknownRow",
            Self::DuplicateRow(_) => "DuplicateRow",
            Self::ReadOnly { .. } => "ReadOnly",
            Self::TooManyRows { .. } => "TooManyRows",
            Self::FilterTooLong { .. } => "FilterTooLong",
            Self::NameTooLong { .. } => "NameTooLong",
            Self::Query { code, .. } => code,
            Self::Shell(_) => "Shell",
        }
    }
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRow(id) => write!(f, "UnknownRow: no element {id}"),
            Self::DuplicateRow(id) => write!(f, "DuplicateRow: element {id} is listed twice"),
            Self::ReadOnly { entity_id, command } => write!(f, "ReadOnly: {entity_id} was made by {command}"),
            Self::TooManyRows { count, limit } => write!(f, "TooManyRows: {count} rows, at most {limit}"),
            Self::FilterTooLong { bytes, limit } => write!(f, "FilterTooLong: {bytes} bytes, at most {limit}"),
            Self::NameTooLong { chars, limit } => write!(f, "NameTooLong: {chars} characters, at most {limit}"),
            Self::Query { code, detail } => write!(f, "{code}: {detail}"),
            Self::Shell(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for TreeError {}
impl From<ShellError> for TreeError {
    fn from(e: ShellError) -> Self {
        Self::Shell(e)
    }
}

/// Why a row is read-only: the command that made the element, who called it and its journal entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyBadge {
    pub command: CommandId,
    pub principal: PrincipalKind,
    pub entry: Digest,
}

/// Tells which elements this app may not edit (implemented by `ECO.APPS.HANDOFF.RO`).
pub trait ReadOnlyInfo: Send {
    fn read_only(&self, entity_id: &str) -> Option<ReadOnlyBadge>;
}

/// An app that may edit every element.
#[derive(Debug, Clone, Copy, Default)]
pub struct AllEditable;
impl ReadOnlyInfo for AllEditable {
    fn read_only(&self, _entity_id: &str) -> Option<ReadOnlyBadge> {
        None
    }
}

/// Whether an element has a result (`CORE.PRJ.TREE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ElementState {
    #[default]
    Current,
    NotComputed,
    Outdated,
    Failed,
}

/// One element or group, as the project lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRowModel {
    /// Canonical entity ID.
    pub entity_id: String,
    /// The group it is in; a row whose parent is not listed is a root.
    pub parent: Option<String>,
    /// Registered type, for example `element.point_set`.
    pub kind: String,
    /// Untrusted name.
    pub name: String,
    pub status: ResultOutcome,
    pub state: ElementState,
    /// The names of the groups above that have no row of their own, for a group.
    pub within: Vec<String>,
    pub visible: bool,
}

#[derive(Debug, Clone)]
struct Node {
    row: TreeRowModel,
    parent: Option<usize>,
    children: Vec<usize>,
    level: u32,
    badge: Option<ReadOnlyBadge>,
}

/// How a click or key changes the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMode {
    /// This row only.
    Replace,
    /// Add the row, or take it away.
    Toggle,
    /// Every shown row from the anchor to this one.
    Extend,
}

/// A step of the keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeStep {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    /// Close the row, or go to its parent.
    Left,
    /// Open the row, or go to its first child.
    Right,
}

/// The element tree panel.
pub struct ElementTree {
    nodes: Vec<Node>,
    by_id: BTreeMap<String, usize>,
    roots: Vec<usize>,
    open: BTreeSet<String>,
    selected: BTreeSet<String>,
    anchor: Option<String>,
    focus: Option<String>,
    filter: String,
    /// What rows are called where their stored name says too little, by entity ID.
    labels: BTreeMap<String, String>,
    /// The indexes of the shown rows, in order.
    shown: Vec<usize>,
    offset: usize,
    max_rows: usize,
    renaming: Option<(String, String)>,
    read_only: Box<dyn ReadOnlyInfo>,
}

impl fmt::Debug for ElementTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ElementTree")
            .field("rows", &self.nodes.len())
            .field("shown", &self.shown.len())
            .field("selected", &self.selected)
            .field("focus", &self.focus)
            .finish_non_exhaustive()
    }
}

impl Default for ElementTree {
    fn default() -> Self {
        Self::new(Box::new(AllEditable))
    }
}

fn msg(id: &'static str) -> MessageId {
    MessageId::parse(id).unwrap_or_else(|_| MessageId::fallback_form_error())
}

fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(o) => o.get(key),
        _ => None,
    }
}
fn string<'a>(v: &'a CValue, key: &str) -> Option<&'a str> {
    match member(v, key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}
fn params<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
fn malformed(what: &str) -> TreeError {
    TreeError::Query { code: "malformed_result".into(), detail: what.into() }
}

fn command(id: &str) -> Result<CommandId, TreeError> {
    CommandId::parse(id).map_err(|e| TreeError::Shell(ShellError::Data(e.to_string())))
}

fn query(bus: &mut ShellBus, id: &str, args: CValue) -> Result<CValue, TreeError> {
    let reply = bus.query(command(id)?, args)?;
    match (reply.outcome, reply.result) {
        (Outcome::Computed, Some(v)) => Ok(v),
        (_, _) => {
            let (code, detail) = reply
                .error
                .map_or_else(|| ("no_result".to_string(), String::new()), |e| (e.code.as_str().to_string(), e.message));
            Err(TreeError::Query { code, detail })
        }
    }
}

fn state_of(state: &str) -> ElementState {
    match state {
        "current" => ElementState::Current,
        "outdated" => ElementState::Outdated,
        "failed" => ElementState::Failed,
        _ => ElementState::NotComputed,
    }
}

/// One row for each group, below the nearest group above it that is known. The names of groups in
/// between, whose IDs no command gives, stand before its own in the panel.
fn group_rows(paths: &BTreeMap<String, Vec<String>>) -> Vec<TreeRowModel> {
    let above = |path: &[String]| {
        (1..path.len()).rev().find_map(|n| {
            let mut same = paths.iter().filter(|(_, p)| p.as_slice() == &path[..n]);
            // Two groups of the same name in the same place cannot be told apart.
            same.next().filter(|_| same.next().is_none()).map(|(id, _)| (id.clone(), n))
        })
    };
    let row = |(id, path): (&String, &Vec<String>)| {
        let (parent, known) = above(path).map_or((None, 0), |(id, n)| (Some(id), n));
        TreeRowModel {
            entity_id: id.clone(),
            parent,
            kind: "group".into(),
            name: path.last().cloned().unwrap_or_default(),
            status: ResultOutcome::NotEvaluated,
            state: ElementState::Current,
            within: path.get(known..path.len().saturating_sub(1)).unwrap_or_default().to_vec(),
            visible: true,
        }
    };
    paths.iter().map(row).collect()
}

impl ElementTree {
    pub fn new(read_only: Box<dyn ReadOnlyInfo>) -> Self {
        Self {
            nodes: Vec::new(),
            by_id: BTreeMap::new(),
            roots: Vec::new(),
            open: BTreeSet::new(),
            selected: BTreeSet::new(),
            anchor: None,
            focus: None,
            filter: String::new(),
            labels: BTreeMap::new(),
            shown: Vec::new(),
            offset: 0,
            max_rows: 64,
            renaming: None,
            read_only,
        }
    }

    /// Reads the elements of the project, every page of them, and the names of their groups.
    pub fn read(bus: &mut ShellBus) -> Result<Vec<TreeRowModel>, TreeError> {
        let mut rows = Vec::new();
        let mut args = params([]);
        loop {
            let page = query(bus, LIST_CMD, args)?;
            let Some(CValue::Arr(list)) = member(&page, "elements") else { return Err(malformed("elements")) };
            if rows.len() + list.len() > MAX_TREE_ROWS {
                return Err(TreeError::TooManyRows { count: rows.len() + list.len(), limit: MAX_TREE_ROWS });
            }
            for item in list {
                let field = |key: &str| string(item, key).map(str::to_string).ok_or_else(|| malformed(key));
                rows.push(TreeRowModel {
                    entity_id: field("id")?,
                    parent: string(item, "parent").map(str::to_string),
                    kind: field("type")?,
                    name: member(item, "name").and_then(|n| string(n, "text")).unwrap_or_default().to_string(),
                    // An element is not a decision. One that is out of date says so.
                    status: match state_of(&field("state")?) {
                        ElementState::Outdated => ResultOutcome::Stale,
                        _ => ResultOutcome::NotEvaluated,
                    },
                    state: state_of(&field("state")?),
                    within: Vec::new(),
                    visible: member(item, "visible") != Some(&CValue::Bool(false)),
                });
            }
            match string(&page, "next") {
                Some(next) => args = params([("page_token", CValue::Str(next.into()))]),
                None => break,
            }
        }
        // The list names the group of each element by its ID, and a description gives the names of
        // the groups above, without their IDs. So a group is known when an element stands in it.
        let mut paths: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in &rows {
            let Some(parent) = row.parent.as_ref().filter(|p| !paths.contains_key(*p)) else { continue };
            let detail = query(bus, DESCRIBE_CMD, params([("id", CValue::Str(row.entity_id.clone()))]))?;
            let Some(CValue::Arr(path)) = member(&detail, "group_path") else { return Err(malformed("group_path")) };
            let name = |step: &CValue| match step {
                CValue::Str(s) => Some(s.clone()),
                marked => string(marked, "text").map(str::to_string),
            };
            let names: Option<Vec<String>> = path.iter().map(name).collect();
            paths.insert(parent.clone(), names.ok_or_else(|| malformed("group_path"))?);
        }
        // The top of the project has no name and no row.
        paths.retain(|_, path| !path.is_empty());
        let mut all = group_rows(&paths);
        all.append(&mut rows);
        Ok(all)
    }

    /// Reads the project again and shows what it holds now.
    pub fn refresh(&mut self, bus: &mut ShellBus) -> Result<(), TreeError> {
        let rows = Self::read(bus)?;
        self.set_rows(rows)
    }

    /// Shows these rows. What was open, selected and focused stays so while its row exists; a
    /// row starts open when it gets its first children.
    pub fn set_rows(&mut self, rows: Vec<TreeRowModel>) -> Result<(), TreeError> {
        if rows.len() > MAX_TREE_ROWS {
            return Err(TreeError::TooManyRows { count: rows.len(), limit: MAX_TREE_ROWS });
        }
        let mut by_id = BTreeMap::new();
        for (i, row) in rows.iter().enumerate() {
            if by_id.insert(row.entity_id.clone(), i).is_some() {
                return Err(TreeError::DuplicateRow(row.entity_id.clone()));
            }
        }
        let mut nodes: Vec<Node> = rows
            .into_iter()
            .map(|row| Node {
                parent: row.parent.as_ref().and_then(|p| by_id.get(p)).copied(),
                badge: self.read_only.read_only(&row.entity_id),
                children: Vec::new(),
                level: 0,
                row,
            })
            .collect();
        let links: Vec<Option<usize>> = nodes.iter().map(|n| n.parent).collect();
        let mut roots = Vec::new();
        for (i, parent) in links.iter().enumerate() {
            match parent.and_then(|p| nodes.get_mut(p)) {
                Some(node) => node.children.push(i),
                None => roots.push(i),
            }
        }
        // Levels from the roots down. Rows in a cycle are not reached; they become roots.
        let mut queue: Vec<(usize, u32)> = roots.iter().map(|&i| (i, 1)).collect();
        let mut next = 0;
        loop {
            while let Some(&(i, level)) = queue.get(next) {
                next += 1;
                let Some(node) = nodes.get_mut(i) else { continue };
                node.level = level;
                queue.extend(node.children.iter().map(|&c| (c, (level + 1).min(MAX_LEVEL))));
            }
            let Some(lost) = nodes.iter().position(|n| n.level == 0) else { break };
            if let Some(above) = nodes.get(lost).and_then(|n| n.parent).and_then(|p| nodes.get_mut(p)) {
                above.children.retain(|&c| c != lost);
            }
            if let Some(node) = nodes.get_mut(lost) {
                node.parent = None;
            }
            roots.push(lost);
            queue.push((lost, 1));
        }
        let had_none = |id: &String| {
            let before = self.by_id.get(id).and_then(|&i| self.nodes.get(i));
            before.is_none_or(|n| n.children.is_empty())
        };
        for node in &nodes {
            if !node.children.is_empty() && had_none(&node.row.entity_id) {
                self.open.insert(node.row.entity_id.clone());
            }
        }
        // A group is shown while anything in it is.
        let deepest_first: Vec<usize> = queue.iter().rev().map(|&(i, _)| i).collect();
        let mut any: Vec<bool> = nodes.iter().map(|n| n.row.kind != "group" && n.row.visible).collect();
        let shapeless: Vec<bool> = nodes.iter().map(|n| NO_SHAPE.contains(&n.row.kind.as_str())).collect();
        for i in deepest_first {
            let below = nodes.get(i).is_some_and(|n| n.children.iter().any(|&c| any.get(c) == Some(&true)));
            let own = any.get(i) == Some(&true) && shapeless.get(i) == Some(&false);
            if let (Some(any), Some(node)) = (any.get_mut(i), nodes.get_mut(i)) {
                *any = own || below;
                if node.row.kind == "group" && !node.children.is_empty() {
                    node.row.visible = below;
                }
            }
        }
        self.open.retain(|id| by_id.contains_key(id));
        self.selected.retain(|id| by_id.contains_key(id));
        for keep in [&mut self.focus, &mut self.anchor] {
            if keep.as_ref().is_some_and(|id| !by_id.contains_key(id)) {
                *keep = None;
            }
        }
        if self.renaming.as_ref().is_some_and(|(id, _)| !by_id.contains_key(id)) {
            self.renaming = None;
        }
        (self.nodes, self.by_id, self.roots) = (nodes, by_id, roots);
        self.reflow();
        Ok(())
    }

    /// Calls rows by other words than their stored names, which stay as they are for a rename.
    pub fn set_labels(&mut self, labels: BTreeMap<String, String>) {
        self.labels = labels;
        self.reflow();
    }
    /// What a row is called in the panel.
    pub fn label(&self, id: &str) -> Option<String> {
        let row = &self.node(id).ok()?.row;
        if let Some(label) = self.labels.get(id) {
            return Some(label.clone());
        }
        let own = if row.name.is_empty() { &row.kind } else { &row.name };
        Some(row.within.iter().chain([own]).map(String::as_str).collect::<Vec<_>>().join(" / "))
    }

    /// Rebuilds the list of shown rows.
    fn reflow(&mut self) {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<usize> = self.roots.iter().rev().copied().collect();
        if self.filter.is_empty() {
            while let Some(i) = stack.pop() {
                out.push(i);
                let Some(node) = self.nodes.get(i) else { continue };
                if self.open.contains(&node.row.entity_id) {
                    stack.extend(node.children.iter().rev());
                }
            }
        } else {
            // Matching rows, and the rows above them so that their place is clear.
            let wanted = self.filter.to_lowercase();
            let mut keep = vec![false; self.nodes.len()];
            for (i, node) in self.nodes.iter().enumerate() {
                let label = self.label(&node.row.entity_id).unwrap_or_default();
                let names = [label.as_str(), node.row.name.as_str(), node.row.kind.as_str()];
                if !names.iter().any(|n| n.to_lowercase().contains(&wanted)) {
                    continue;
                }
                let mut at = Some(i);
                while let Some(up) = at {
                    match keep.get_mut(up) {
                        Some(k) if !*k => *k = true,
                        _ => break,
                    }
                    at = self.nodes.get(up).and_then(|n| n.parent);
                }
            }
            while let Some(i) = stack.pop() {
                if keep.get(i) == Some(&true) {
                    out.push(i);
                    stack.extend(self.nodes.get(i).into_iter().flat_map(|n| n.children.iter().rev()));
                }
            }
        }
        self.shown = out;
        self.offset = self.offset.min(self.shown.len().saturating_sub(self.max_rows));
    }

    fn node(&self, id: &str) -> Result<&Node, TreeError> {
        self.by_id.get(id).and_then(|&i| self.nodes.get(i)).ok_or_else(|| TreeError::UnknownRow(id.to_string()))
    }
    /// The model of a row.
    pub fn row(&self, id: &str) -> Option<&TreeRowModel> {
        self.node(id).ok().map(|n| &n.row)
    }
    /// All rows, also those that are not shown now.
    pub fn rows(&self) -> impl Iterator<Item = &TreeRowModel> {
        self.nodes.iter().map(|n| &n.row)
    }
    /// How many rows the tree holds, shown or not.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    /// The IDs of the shown rows, in order.
    pub fn shown(&self) -> impl ExactSizeIterator<Item = &str> {
        self.shown.iter().map(|&i| self.nodes.get(i).map_or("", |n| n.row.entity_id.as_str()))
    }
    pub fn selection(&self) -> &BTreeSet<String> {
        &self.selected
    }
    pub fn focused(&self) -> Option<&str> {
        self.focus.as_deref()
    }
    pub fn filter(&self) -> &str {
        &self.filter
    }
    pub const fn scroll_offset(&self) -> usize {
        self.offset
    }
    pub fn set_scroll_offset(&mut self, offset: usize) {
        self.offset = offset.min(self.shown.len().saturating_sub(self.max_rows));
    }
    pub const fn max_visible_rows(&self) -> usize {
        self.max_rows
    }
    pub fn set_max_visible_rows(&mut self, rows: usize) {
        self.max_rows = rows.clamp(1, MAX_VISIBLE_TREE_ROWS);
        self.set_scroll_offset(self.offset);
    }

    /// Shows only the rows whose name or type contains `text`, and the groups they are in.
    pub fn set_filter(&mut self, text: &str) -> Result<(), TreeError> {
        if text.len() > MAX_TREE_FILTER_BYTES {
            return Err(TreeError::FilterTooLong { bytes: text.len(), limit: MAX_TREE_FILTER_BYTES });
        }
        self.filter = text.to_string();
        self.offset = 0;
        self.reflow();
        Ok(())
    }

    /// Opens or closes a row.
    pub fn set_open(&mut self, id: &str, open: bool) -> Result<(), TreeError> {
        self.node(id)?;
        if open {
            self.open.insert(id.to_string());
        } else {
            self.open.remove(id);
        }
        self.reflow();
        Ok(())
    }
    pub fn is_open(&self, id: &str) -> bool {
        self.open.contains(id)
    }
    pub fn expand_all(&mut self) {
        self.open = self.nodes.iter().filter(|n| !n.children.is_empty()).map(|n| n.row.entity_id.clone()).collect();
        self.reflow();
    }
    pub fn collapse_all(&mut self) {
        self.open.clear();
        self.reflow();
    }

    fn place(&self, id: &str) -> Option<usize> {
        let at = self.by_id.get(id)?;
        self.shown.iter().position(|i| i == at)
    }

    /// Selects a row and gives it the focus.
    pub fn select(&mut self, id: &str, mode: SelectMode) -> Result<(), TreeError> {
        self.node(id)?;
        match mode {
            SelectMode::Replace => self.selected = BTreeSet::from([id.to_string()]),
            SelectMode::Toggle => {
                if !self.selected.remove(id) {
                    self.selected.insert(id.to_string());
                }
            }
            SelectMode::Extend => {
                let from = self.anchor.as_deref().and_then(|a| self.place(a));
                let to = self.place(id);
                let (Some(from), Some(to)) = (from, to) else { return self.select(id, SelectMode::Replace) };
                let ids: Vec<String> = self.shown().map(str::to_string).collect();
                self.selected = ids.get(from.min(to)..=from.max(to)).unwrap_or_default().iter().cloned().collect();
            }
        }
        if mode != SelectMode::Extend {
            self.anchor = Some(id.to_string());
        }
        self.focus = Some(id.to_string());
        self.reveal(id);
        Ok(())
    }
    /// Takes over a selection made elsewhere. Unknown IDs are ignored.
    pub fn set_selection<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        self.selected = ids.into_iter().filter(|id| self.by_id.contains_key(*id)).map(str::to_string).collect();
        if let Some(first) = self.selected.first().cloned() {
            self.reveal(&first);
        }
    }

    fn reveal(&mut self, id: &str) {
        let Some(at) = self.place(id) else { return };
        if at < self.offset {
            self.offset = at;
        } else if at >= self.offset + self.max_rows {
            self.offset = at + 1 - self.max_rows;
        }
    }

    /// Moves the keyboard focus, and the selection with it.
    pub fn step(&mut self, step: TreeStep, mode: SelectMode) {
        let Some(last) = self.shown.len().checked_sub(1) else { return };
        let at = self.focus.as_deref().and_then(|id| self.place(id));
        let Some(here) = at else {
            let first = self.shown().next().map(str::to_string);
            if let Some(id) = first {
                let _ = self.select(&id, SelectMode::Replace);
            }
            return;
        };
        let current = self.shown.get(here).copied().and_then(|i| self.nodes.get(i));
        let Some(node) = current else { return };
        let (id, open) = (node.row.entity_id.clone(), self.open.contains(&node.row.entity_id));
        let parent = node.parent.and_then(|p| self.nodes.get(p)).map(|p| p.row.entity_id.clone());
        let to = match step {
            TreeStep::Up => here.saturating_sub(1),
            TreeStep::Down => (here + 1).min(last),
            TreeStep::PageUp => here.saturating_sub(self.max_rows),
            TreeStep::PageDown => (here + self.max_rows).min(last),
            TreeStep::Home => 0,
            TreeStep::End => last,
            TreeStep::Left if open && !node.children.is_empty() && self.filter.is_empty() => {
                let _ = self.set_open(&id, false);
                return;
            }
            TreeStep::Left => match parent.and_then(|p| self.place(&p)) {
                Some(p) => p,
                None => return,
            },
            TreeStep::Right if node.children.is_empty() => return,
            TreeStep::Right if open || !self.filter.is_empty() => (here + 1).min(last),
            TreeStep::Right => {
                let _ = self.set_open(&id, true);
                return;
            }
        };
        let target = self.shown().nth(to).map(str::to_string);
        if let Some(target) = target {
            let _ = self.select(&target, mode);
        }
    }

    // ------------------------------------------------------------------ edits

    fn editable(&self, id: &str) -> Result<(), TreeError> {
        match &self.node(id)?.badge {
            Some(b) => Err(TreeError::ReadOnly { entity_id: id.to_string(), command: b.command.as_str().to_string() }),
            None => Ok(()),
        }
    }

    /// Starts to edit the name of a row in place.
    pub fn begin_rename(&mut self, id: &str) -> Result<(), TreeError> {
        self.editable(id)?;
        let name = self.node(id)?.row.name.clone();
        self.renaming = Some((id.to_string(), name));
        Ok(())
    }
    /// The row being renamed and the text typed so far.
    pub fn renaming(&self) -> Option<(&str, &str)> {
        self.renaming.as_ref().map(|(id, text)| (id.as_str(), text.as_str()))
    }
    pub fn set_rename_text(&mut self, text: &str) {
        if let Some((_, buffer)) = &mut self.renaming {
            *buffer = text.chars().take(MAX_TREE_NAME_CHARS).collect();
        }
    }
    pub fn cancel_rename(&mut self) {
        self.renaming = None;
    }
    /// Submits the name typed so far. Nothing is sent when the name did not change.
    /// A name that is refused stays in its field, to be corrected.
    pub fn commit_rename(&mut self, bus: &mut ShellBus) -> Result<Option<Envelope>, TreeError> {
        let Some((id, name)) = self.renaming.clone() else { return Ok(None) };
        let sent = if self.node(&id)?.row.name == name { None } else { Some(self.rename(bus, &id, &name)?) };
        if sent.as_ref().is_none_or(|reply| reply.outcome != Outcome::Failed) {
            self.renaming = None;
        }
        Ok(sent)
    }

    /// Renames one element or group.
    pub fn rename(&self, bus: &mut ShellBus, id: &str, name: &str) -> Result<Envelope, TreeError> {
        self.editable(id)?;
        let chars = name.chars().count();
        if chars > MAX_TREE_NAME_CHARS {
            return Err(TreeError::NameTooLong { chars, limit: MAX_TREE_NAME_CHARS });
        }
        let args = params([("id", CValue::Str(id.into())), ("name", CValue::Str(name.into()))]);
        Ok(bus.submit(command(TREE_RENAME_CMD)?, args))
    }

    /// Moves elements and groups under the group `to`. All or none of them move.
    pub fn move_to(&self, bus: &mut ShellBus, ids: &[&str], to: &str) -> Result<Envelope, TreeError> {
        for id in ids {
            self.editable(id)?;
        }
        let list = ids.iter().map(|id| CValue::Str((*id).into())).collect();
        let args = params([("ids", CValue::Arr(list)), ("to", CValue::Str(to.into()))]);
        Ok(bus.submit(command(TREE_MOVE_CMD)?, args))
    }

    /// What the eye of a row stands for: the element, or for a group every element in it with what
    /// was made from them.
    pub fn shapes(&self, id: &str) -> Vec<String> {
        let Ok(node) = self.node(id) else { return Vec::new() };
        if node.row.kind != "group" {
            return vec![node.row.entity_id.clone()];
        }
        let mut out = Vec::new();
        let mut stack = node.children.clone();
        while let Some(node) = stack.pop().and_then(|i| self.nodes.get(i)) {
            if node.row.kind != "group" && !NO_SHAPE.contains(&node.row.kind.as_str()) {
                out.push(node.row.entity_id.clone());
            }
            stack.extend(&node.children);
        }
        out
    }

    /// Shows or hides elements in a viewport. A group stands for the elements in it.
    pub fn set_visible(
        &self,
        bus: &mut ShellBus,
        viewport: &str,
        ids: &[&str],
        visible: bool,
    ) -> Result<Envelope, TreeError> {
        for id in ids {
            self.editable(id)?;
        }
        let leaves: BTreeSet<String> = ids.iter().flat_map(|id| self.shapes(id)).collect();
        let list = leaves.into_iter().map(CValue::Str).collect();
        let op = if visible { "show" } else { "hide" };
        let args = params([
            ("viewport", CValue::Str(viewport.into())),
            ("op", CValue::Str(op.into())),
            ("entities", CValue::Arr(list)),
        ]);
        Ok(bus.submit(command(TREE_VISIBILITY_CMD)?, args))
    }

    /// The commands of the registry that act on one element, for its context menu: those with an
    /// `id`, `ids` or `element` parameter. A read-only element offers reads only.
    pub fn context_commands<'b>(&self, bus: &'b ShellBus, id: &str) -> Vec<(&'b CommandId, bool)> {
        let locked = self.node(id).is_ok_and(|n| n.badge.is_some());
        let commands = bus.manifest().map(|m| m.commands.as_slice()).unwrap_or_default();
        commands
            .iter()
            .filter(|c| c.params.iter().any(|p| matches!(p.name.as_str(), "id" | "ids" | "element")))
            .map(|c| (&c.command_id, !locked || matches!(c.side_effect, SideEffect::R0 | SideEffect::R1)))
            .collect()
    }

    // ------------------------------------------------------------------ panel

    pub fn render_ui(&self, ui: &mut PanelUi) {
        ui.heading("title", msg("panel.viz.tree.title"), None);
        ui.ax_text_field("filter", msg("tree.filter"), &self.filter, false, false, None);
        if self.nodes.is_empty() {
            ui.text("empty", msg("tree.empty"), UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            return;
        }
        if self.shown.is_empty() {
            ui.text("no_match", msg("tree.no_match"), UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            return;
        }
        let state = format!("rows={}, offset={}, visible={}", self.shown.len(), self.offset, self.max_rows);
        let size = u32::try_from(self.shown.len()).ok();
        ui.tree("items", msg("panel.viz.tree.elements"), &state, |ui| {
            for (at, &i) in self.shown.iter().enumerate().skip(self.offset).take(self.max_rows) {
                let Some(node) = self.nodes.get(i) else { continue };
                let place = AxPositionMeta {
                    level: Some(node.level),
                    position_in_set: u32::try_from(at + 1).ok(),
                    size_of_set: size,
                    ..AxPositionMeta::default()
                };
                self.render_row(ui, node, place);
            }
        });
    }

    fn render_row(&self, ui: &mut PanelUi, node: &Node, place: AxPositionMeta) {
        let id = node.row.entity_id.as_str();
        let name = self.label(id).unwrap_or_default();
        let expanded = (!node.children.is_empty()).then(|| self.open.contains(id) || !self.filter.is_empty());
        let selected = self.selected.contains(id);
        let state = if node.badge.is_some() { "read-only" } else { "editable" };
        let label = UntrustedText::from_content(&name);
        ui.ax_tree_row(id, label, selected, expanded, id, place, state, |ui| {
            if let Some((_, text)) = self.renaming.as_ref().filter(|(r, _)| r == id) {
                ui.ax_text_field("rename", msg("tree.rename"), text, false, false, None);
            }
            if !node.children.is_empty() {
                let count = UiNumber::Count(i64::try_from(node.children.len()).unwrap_or(i64::MAX));
                let text = ui.message(&msg("tree.children"), &Args::new().with_ui_number("count", count));
                ui.text("count", text, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            }
            let status = node.row.status;
            let chip = match node.row.state {
                ElementState::Failed => Some(("[!]", "tree.state.failed", UiStyleToken::StatusNonconforms)),
                ElementState::NotComputed => Some(("[ ]", "tree.state.not_computed", UiStyleToken::TextSecondary)),
                _ if status != ResultOutcome::NotEvaluated => {
                    Some((status.glyph(), status.message_key(), status.style_token()))
                }
                _ => None,
            };
            if let Some((glyph, text, token)) = chip {
                ui.ax_status_chip("status", glyph, msg(text), token, UiStyleToken::SurfaceRaised, None, None);
            }
            // Nothing of these is drawn, so there is nothing to hide.
            if NO_SHAPE.contains(&node.row.kind.as_str()) {
                return;
            }
            let eye = msg(if node.row.visible { "tree.action.hide" } else { "tree.action.show" });
            let act = command(TREE_VISIBILITY_CMD).ok();
            match (&node.badge, act) {
                (Some(badge), act) => {
                    let args = Args::new()
                        .with_text("command", badge.command.as_str())
                        .with_text("principal", badge.principal.as_str())
                        .with_text("entry", badge.entry.as_str());
                    let text = ui.message(&msg("tree.badge.read_only"), &args);
                    ui.ax_status_chip_described(
                        "read_only",
                        "",
                        msg("tree.badge.read_only_short"),
                        UiStyleToken::TextSecondary,
                        UiStyleToken::SurfaceRaised,
                        None,
                        Some(text.as_str()),
                        crate::a11y::LiveRegion::Off,
                        None,
                        "read-only",
                    );
                    if let Some(act) = act {
                        ui.ax_action_disabled("visibility", eye, act, "read-only");
                    }
                }
                (None, Some(act)) => ui.ax_action("visibility", eye, act, "enabled"),
                (None, None) => {}
            }
        });
    }

    /// The panel's registration.
    pub fn panel_decl(tree: Arc<Mutex<ElementTree>>) -> Result<PanelDecl, DockError> {
        Ok(PanelDecl {
            id: PanelId::parse(TREE_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse("panel.viz.tree.title")?,
            default_area: DockArea::Left,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| tree.lock().unwrap_or_else(PoisonError::into_inner).render_ui(ui)),
        })
    }
}

/// Registers the panel with a host.
pub fn register(host: &mut DockHost, tree: Arc<Mutex<ElementTree>>) -> Result<(), DockError> {
    use crate::dock::host::PanelHost;
    host.register(ElementTree::panel_decl(tree)?)
}
