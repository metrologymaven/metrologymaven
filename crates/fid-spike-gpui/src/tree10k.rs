//! Self-contained 10,000-item element tree loader and WAI-ARIA keyboard state machine
//! (`fixtures/viz/tree-10k`, `REQ-VIZ.SHELL.SPKGPUI-002`, `AC-2`, `CONSTITUTION C6`).
//!
//! Zero dependency on `fid-spike-ui`, deterministic `BTreeSet<u32>` selection, and
//! every item name is wrapped in `fid_hal_idl::UntrustedText` and exposed strictly through
//! [`TreeItem::display`] (`UntrustedText::as_display()`).

use crate::error::GpuiSpikeError;
use crate::panel::PanelUi;
use fid_hal_idl::UntrustedText;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

pub const MAX_TREE_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TREE_LINE_BYTES: usize = 1024;
pub const MAX_TREE_ITEMS: usize = 200_000;
pub const MAX_TREE_DEPTH: usize = 32;
pub const MAX_NAME_BYTES: usize = 256;
pub const MAX_TOKEN_BYTES: usize = 32;
pub const MAX_FILTER_BYTES: usize = 256;
pub const MAX_SCRIPT_BYTES: usize = 1024 * 1024;
pub const MAX_SCRIPT_STEPS: usize = 10_000;

/// One item in the element tree. Untrusted names are escaped via `UntrustedText::as_display()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeItem {
    pub id: u32,
    pub parent: Option<u32>,
    pub name: UntrustedText,
    pub kind: String,
    pub status: String,
    pub level: usize,
    raw: String,
    display: String,
    search_key: String,
}

impl TreeItem {
    /// Escaped display name safe for screen and accessibility output (`CONSTITUTION C6`).
    pub fn display(&self) -> &str {
        &self.display
    }

    /// Raw unescaped name (used only for verifying fixture assertions and rename-seed check).
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// ASCII-lowercased search key for case-insensitive filtering.
    pub fn search_key(&self) -> &str {
        &self.search_key
    }

    /// Rename seed: returns the raw name only when it requires zero escaping, else empty so
    /// control/bidirectional characters never enter an edit buffer unescaped.
    pub fn rename_seed(&self) -> &str {
        if self.raw == self.display {
            &self.raw
        } else {
            ""
        }
    }

    fn set_name(&mut self, raw: &str) {
        self.raw = raw.to_string();
        self.name = UntrustedText::new(raw);
        self.display = self.name.as_display();
        self.search_key = raw.to_ascii_lowercase();
    }
}

/// Validates an item name: 1..=256 UTF-8 bytes without tab, CR, or LF.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_NAME_BYTES && !s.contains(['\t', '\r', '\n'])
}

fn valid_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_TOKEN_BYTES && s.bytes().all(|b| b.is_ascii_lowercase())
}

/// Element tree loaded from `fixtures/viz/tree-10k/tree.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementTree {
    items: Vec<TreeItem>,
    children: Vec<Vec<u32>>,
    roots: Vec<u32>,
}

impl ElementTree {
    /// Reads and parses `tree.tsv` from disk.
    pub fn load_file(path: &Path) -> Result<Self, GpuiSpikeError> {
        let text = fs::read_to_string(path)
            .map_err(|e| GpuiSpikeError::Io(format!("failed reading tree fixture {}: {e}", path.display())))?;
        Self::parse(&text)
    }

    /// Parses TSV text (`id\tparent\tkind\tstatus\tname`, `#` comment lines).
    pub fn parse(text: &str) -> Result<Self, GpuiSpikeError> {
        if text.len() > MAX_TREE_FILE_BYTES {
            return Err(GpuiSpikeError::Fixture(format!("tree fixture exceeds {MAX_TREE_FILE_BYTES} bytes")));
        }
        let mut items: Vec<TreeItem> = Vec::new();
        let mut children: Vec<Vec<u32>> = Vec::new();
        let mut roots: Vec<u32> = Vec::new();
        let body = text.strip_suffix('\n').unwrap_or(text);
        for (idx_line, line) in body.split('\n').enumerate() {
            let ln = idx_line + 1;
            if line.len() > MAX_TREE_LINE_BYTES {
                return Err(GpuiSpikeError::Fixture(format!("tree line {ln}: exceeds {MAX_TREE_LINE_BYTES} bytes")));
            }
            if line.starts_with('#') {
                continue;
            }
            if items.len() >= MAX_TREE_ITEMS {
                return Err(GpuiSpikeError::Fixture(format!("tree exceeds {MAX_TREE_ITEMS} items")));
            }
            let fields: Vec<&str> = line.splitn(5, '\t').collect();
            let [id_s, parent_s, kind, status, name] = fields.as_slice() else {
                return Err(GpuiSpikeError::Fixture(format!("tree line {ln}: expected 5 tab-separated fields")));
            };
            let next = items.len() + 1;
            if *id_s != next.to_string() {
                return Err(GpuiSpikeError::Fixture(format!("tree line {ln}: expected id {next}, got {id_s:?}")));
            }
            let parent_num: usize = parent_s
                .parse()
                .map_err(|_| GpuiSpikeError::Fixture(format!("tree line {ln}: invalid parent {parent_s:?}")))?;
            if parent_num >= next || (parent_num != 0 && *parent_s != parent_num.to_string()) {
                return Err(GpuiSpikeError::Fixture(format!("tree line {ln}: bad parent {parent_s:?}")));
            }
            let level = match parent_num {
                0 => 1,
                p => items.get(p - 1).map_or(usize::MAX, |it| it.level + 1),
            };
            if level > MAX_TREE_DEPTH {
                return Err(GpuiSpikeError::Fixture(format!("tree line {ln}: depth {level} exceeds {MAX_TREE_DEPTH}")));
            }
            if !valid_token(kind) || !valid_token(status) {
                return Err(GpuiSpikeError::Fixture(format!("tree line {ln}: invalid kind/status token")));
            }
            if !valid_name(name) {
                return Err(GpuiSpikeError::Fixture(format!("tree line {ln}: invalid item name")));
            }
            let id = u32::try_from(next).map_err(|_| GpuiSpikeError::Fixture("tree item id overflow".into()))?;
            let parent = if parent_num == 0 {
                None
            } else {
                Some(u32::try_from(parent_num).map_err(|_| GpuiSpikeError::Fixture("tree parent id overflow".into()))?)
            };
            match parent {
                None => roots.push(id),
                Some(p) => {
                    if let Some(slot) = children.get_mut(p as usize - 1) {
                        slot.push(id);
                    }
                }
            }
            let mut item = TreeItem {
                id,
                parent,
                name: UntrustedText::default(),
                kind: (*kind).to_string(),
                status: (*status).to_string(),
                level,
                raw: String::new(),
                display: String::new(),
                search_key: String::new(),
            };
            item.set_name(name);
            items.push(item);
            children.push(Vec::new());
        }
        if items.is_empty() {
            return Err(GpuiSpikeError::Fixture("tree fixture is empty".into()));
        }
        Ok(Self { items, children, roots })
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, id: u32) -> Option<&TreeItem> {
        (id as usize).checked_sub(1).and_then(|i| self.items.get(i))
    }

    pub fn items(&self) -> &[TreeItem] {
        &self.items
    }

    pub fn children(&self, id: u32) -> &[u32] {
        (id as usize).checked_sub(1).and_then(|i| self.children.get(i)).map_or(&[], Vec::as_slice)
    }

    pub fn roots(&self) -> &[u32] {
        &self.roots
    }

    pub fn siblings(&self, id: u32) -> &[u32] {
        match self.get(id).and_then(|i| i.parent) {
            Some(p) => self.children(p),
            None => &self.roots,
        }
    }

    pub fn rename(&mut self, id: u32, name: &str) -> Result<(), GpuiSpikeError> {
        if !valid_name(name) {
            return Err(GpuiSpikeError::Fixture("invalid rename value".into()));
        }
        let item = (id as usize)
            .checked_sub(1)
            .and_then(|i| self.items.get_mut(i))
            .ok_or_else(|| GpuiSpikeError::Fixture(format!("unknown tree id {id}")))?;
        item.set_name(name);
        Ok(())
    }
}

/// WAI-ARIA tree keyboard actions matching `fixtures/viz/tree-10k/keyboard.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeAction {
    Down,
    Up,
    Home,
    End,
    Right,
    Left,
    ShiftDown,
    ShiftUp,
    CtrlDown,
    CtrlUp,
    Space,
    F2,
    Enter,
    Escape,
    ExpandAll,
    CollapseAll,
    Type(String),
    Filter(String),
}

/// One visible flattened row in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeRow {
    pub id: u32,
    pub level: usize,
}

/// Accessibility metadata exposed per visible `TreeItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeA11yInfo {
    pub name: String,
    pub level: usize,
    pub expanded: Option<bool>,
    pub selected: bool,
    pub position_in_set: usize,
    pub size_of_set: usize,
}

/// Flattened visible-row tree view state using `BTreeSet<u32>` for selection.
#[derive(Debug, Clone)]
pub struct TreeView {
    expanded: Vec<bool>,
    filter: String,
    rows: Vec<TreeRow>,
    row_of: Vec<Option<usize>>,
    focus: Option<u32>,
    selection: BTreeSet<u32>,
    anchor: Option<u32>,
    editing: Option<(u32, String)>,
    rebuilds: u64,
    ops_applied: u64,
}

fn slot_idx(id: u32) -> usize {
    (id as usize).wrapping_sub(1)
}

impl TreeView {
    /// Initializes collapsed view focused on the first root with empty selection.
    pub fn new(tree: &ElementTree) -> Self {
        let mut view = Self {
            expanded: vec![false; tree.len()],
            filter: String::new(),
            rows: Vec::new(),
            row_of: vec![None; tree.len()],
            focus: None,
            selection: BTreeSet::new(),
            anchor: None,
            editing: None,
            rebuilds: 0,
            ops_applied: 0,
        };
        view.rebuild(tree);
        view.focus = view.rows.first().map(|r| r.id);
        view
    }

    pub fn rows(&self) -> &[TreeRow] {
        &self.rows
    }

    pub fn focus(&self) -> Option<u32> {
        self.focus
    }

    pub fn selection(&self) -> &BTreeSet<u32> {
        &self.selection
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn editing(&self) -> Option<(u32, &str)> {
        self.editing.as_ref().map(|(id, s)| (*id, s.as_str()))
    }

    pub fn row_of(&self, id: u32) -> Option<usize> {
        self.row_of.get(slot_idx(id)).copied().flatten()
    }

    pub fn rebuilds(&self) -> u64 {
        self.rebuilds
    }

    pub fn ops_applied(&self) -> u64 {
        self.ops_applied
    }

    pub fn is_expanded(&self, id: u32) -> bool {
        self.expanded.get(slot_idx(id)).copied().unwrap_or(false)
    }

    /// Rebuilds the flattened visible row list in O(items).
    pub fn rebuild(&mut self, tree: &ElementTree) {
        self.rebuilds = self.rebuilds.saturating_add(1);
        let n = tree.len();
        self.expanded.resize(n, false);
        let keep: Option<Vec<bool>> = if self.filter.is_empty() {
            None
        } else {
            let f = self.filter.to_ascii_lowercase();
            let mut keep = vec![false; n];
            for item in tree.items().iter().rev() {
                let i = slot_idx(item.id);
                if item.search_key().contains(f.as_str()) {
                    if let Some(slot) = keep.get_mut(i) {
                        *slot = true;
                    }
                }
                if keep.get(i).copied().unwrap_or(false) {
                    if let Some(p) = item.parent {
                        if let Some(pslot) = keep.get_mut(slot_idx(p)) {
                            *pslot = true;
                        }
                    }
                }
            }
            Some(keep)
        };

        self.rows.clear();
        self.row_of.clear();
        self.row_of.resize(n, None);
        let mut stack: Vec<u32> = tree.roots().iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let i = slot_idx(id);
            if let Some(k) = &keep {
                if !k.get(i).copied().unwrap_or(false) {
                    continue;
                }
            }
            let level = tree.get(id).map_or(1, |it| it.level);
            if let Some(slot) = self.row_of.get_mut(i) {
                *slot = Some(self.rows.len());
            }
            self.rows.push(TreeRow { id, level });
            if keep.is_some() || self.expanded.get(i).copied().unwrap_or(false) {
                stack.extend(tree.children(id).iter().rev());
            }
        }
    }

    fn step(&self, delta: isize) -> Option<u32> {
        let first = self.rows.first()?.id;
        let Some(k) = self.focus.and_then(|f| self.row_of(f)) else {
            return Some(first);
        };
        let target = k.checked_add_signed(delta)?;
        self.rows.get(target).map(|r| r.id)
    }

    fn focus_select(&mut self, id: u32) {
        self.focus = Some(id);
        self.selection.clear();
        self.selection.insert(id);
        self.anchor = Some(id);
    }

    fn refocus_if_hidden(&mut self) {
        if self.focus.and_then(|f| self.row_of(f)).is_none() {
            self.focus = self.rows.first().map(|r| r.id);
        }
    }

    fn focus_first_if_none(&mut self) -> bool {
        if self.focus.is_some() {
            return false;
        }
        if let Some(r) = self.rows.first() {
            self.focus_select(r.id);
        }
        true
    }

    /// Applies one keyboard/toolbar action.
    pub fn apply(&mut self, tree: &mut ElementTree, action: &TreeAction) {
        self.ops_applied = self.ops_applied.saturating_add(1);
        if let Some((eid, buf)) = self.editing.as_mut() {
            match action {
                TreeAction::Type(t) => *buf = t.clone(),
                TreeAction::Enter => {
                    let (eid, buf) = (*eid, std::mem::take(buf));
                    self.editing = None;
                    if valid_name(&buf) && tree.rename(eid, &buf).is_ok() && !self.filter.is_empty() {
                        self.rebuild(tree);
                        self.refocus_if_hidden();
                    }
                }
                TreeAction::Escape => self.editing = None,
                _ => {}
            }
            return;
        }

        match action {
            TreeAction::Down | TreeAction::Up => {
                if self.focus_first_if_none() {
                    return;
                }
                if let Some(t) = self.step(if *action == TreeAction::Down { 1 } else { -1 }) {
                    self.focus_select(t);
                }
            }
            TreeAction::Home | TreeAction::End => {
                let r = if *action == TreeAction::Home { self.rows.first() } else { self.rows.last() };
                if let Some(r) = r.copied() {
                    self.focus_select(r.id);
                }
            }
            TreeAction::Right => {
                if self.focus_first_if_none() {
                    return;
                }
                let Some(f) = self.focus else { return };
                if tree.children(f).is_empty() {
                    return;
                }
                if !self.filter.is_empty() || self.is_expanded(f) {
                    if let Some(t) = self.step(1) {
                        if tree.get(t).and_then(|i| i.parent) == Some(f) {
                            self.focus_select(t);
                        }
                    }
                } else {
                    if let Some(e) = self.expanded.get_mut(slot_idx(f)) {
                        *e = true;
                    }
                    self.rebuild(tree);
                }
            }
            TreeAction::Left => {
                if self.focus_first_if_none() {
                    return;
                }
                let Some(f) = self.focus else { return };
                if self.filter.is_empty() && !tree.children(f).is_empty() && self.is_expanded(f) {
                    if let Some(e) = self.expanded.get_mut(slot_idx(f)) {
                        *e = false;
                    }
                    self.rebuild(tree);
                } else if let Some(p) = tree.get(f).and_then(|i| i.parent) {
                    self.focus_select(p);
                }
            }
            TreeAction::ShiftDown | TreeAction::ShiftUp => {
                if self.focus_first_if_none() {
                    return;
                }
                let Some(t) = self.step(if *action == TreeAction::ShiftDown { 1 } else { -1 }) else {
                    return;
                };
                if self.anchor.and_then(|a| self.row_of(a)).is_none() {
                    self.anchor = self.focus;
                }
                self.focus = Some(t);
                if let (Some(a), Some(b)) = (self.anchor.and_then(|a| self.row_of(a)), self.row_of(t)) {
                    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                    self.selection = self.rows.get(lo..=hi).unwrap_or(&[]).iter().map(|r| r.id).collect();
                }
            }
            TreeAction::CtrlDown | TreeAction::CtrlUp => {
                if self.focus_first_if_none() {
                    return;
                }
                if let Some(t) = self.step(if *action == TreeAction::CtrlDown { 1 } else { -1 }) {
                    self.focus = Some(t);
                }
            }
            TreeAction::Space => {
                if let Some(f) = self.focus {
                    if !self.selection.remove(&f) {
                        self.selection.insert(f);
                    }
                    self.anchor = Some(f);
                }
            }
            TreeAction::ExpandAll | TreeAction::CollapseAll => {
                let on = *action == TreeAction::ExpandAll;
                for (i, e) in self.expanded.iter_mut().enumerate() {
                    let id = u32::try_from(i + 1).unwrap_or(u32::MAX);
                    *e = on && !tree.children(id).is_empty();
                }
                if !on {
                    let mut f = self.focus;
                    while let Some(p) = f.and_then(|id| tree.get(id)).and_then(|i| i.parent) {
                        f = Some(p);
                    }
                    self.focus = f;
                }
                self.rebuild(tree);
            }
            TreeAction::Filter(text) => self.set_filter(tree, text),
            TreeAction::F2 => {
                if let Some(f) = self.focus {
                    let seed = tree.get(f).map(|i| i.rename_seed().to_string()).unwrap_or_default();
                    self.editing = Some((f, seed));
                }
            }
            TreeAction::Type(_) | TreeAction::Enter | TreeAction::Escape => {}
        }
    }

    pub fn set_filter(&mut self, tree: &ElementTree, text: &str) {
        let mut end = text.len().min(MAX_FILTER_BYTES);
        while !text.is_char_boundary(end) {
            end = end.saturating_sub(1);
        }
        self.filter = text.get(..end).unwrap_or("").to_string();
        self.rebuild(tree);
        self.refocus_if_hidden();
    }

    /// Accessibility metadata for visible row `row_idx`.
    pub fn a11y(&self, tree: &ElementTree, row_idx: usize) -> Option<TreeA11yInfo> {
        let row = self.rows.get(row_idx)?;
        let item = tree.get(row.id)?;
        let sibs = tree.siblings(row.id);
        let pos = sibs.iter().position(|&s| s == row.id).map_or(1, |p| p + 1);
        let expanded = if tree.children(row.id).is_empty() {
            None
        } else {
            Some(!self.filter.is_empty() || self.is_expanded(row.id))
        };
        Some(TreeA11yInfo {
            name: item.display().to_string(),
            level: row.level,
            expanded,
            selected: self.selection.contains(&row.id),
            position_in_set: pos,
            size_of_set: sibs.len(),
        })
    }
}

/// One step from `fixtures/viz/tree-10k/keyboard.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeKeyboardStep {
    pub step: usize,
    pub action: TreeAction,
    pub expected_focus: Option<u32>,
    pub expected_selection: Vec<u32>,
    pub expected_name: Option<String>,
}

fn parse_action(key: &str, arg: &str) -> Option<TreeAction> {
    let simple = match key {
        "Down" => TreeAction::Down,
        "Up" => TreeAction::Up,
        "Home" => TreeAction::Home,
        "End" => TreeAction::End,
        "Right" => TreeAction::Right,
        "Left" => TreeAction::Left,
        "ShiftDown" => TreeAction::ShiftDown,
        "ShiftUp" => TreeAction::ShiftUp,
        "CtrlDown" => TreeAction::CtrlDown,
        "CtrlUp" => TreeAction::CtrlUp,
        "Space" => TreeAction::Space,
        "F2" => TreeAction::F2,
        "Enter" => TreeAction::Enter,
        "Escape" => TreeAction::Escape,
        "ExpandAll" => TreeAction::ExpandAll,
        "CollapseAll" => TreeAction::CollapseAll,
        "Type" => return Some(TreeAction::Type(arg.to_string())),
        "Filter" => return Some(TreeAction::Filter(arg.to_string())),
        _ => return None,
    };
    arg.is_empty().then_some(simple)
}

fn parse_pos_id(s: &str) -> Option<u32> {
    let v: u32 = s.parse().ok()?;
    (v > 0 && v.to_string() == s).then_some(v)
}

/// Loads and parses `fixtures/viz/tree-10k/keyboard.tsv`.
pub fn load_tree_keyboard(path: &Path) -> Result<Vec<TreeKeyboardStep>, GpuiSpikeError> {
    let text =
        fs::read_to_string(path).map_err(|e| GpuiSpikeError::Io(format!("failed reading {}: {e}", path.display())))?;
    parse_tree_keyboard(&text)
}

/// Parses `keyboard.tsv` steps for `tree-10k`.
pub fn parse_tree_keyboard(text: &str) -> Result<Vec<TreeKeyboardStep>, GpuiSpikeError> {
    if text.len() > MAX_SCRIPT_BYTES {
        return Err(GpuiSpikeError::Fixture("tree keyboard script too large".into()));
    }
    let mut steps = Vec::new();
    let body = text.strip_suffix('\n').unwrap_or(text);
    for (idx_line, line) in body.split('\n').enumerate() {
        let ln = idx_line + 1;
        if line.starts_with('#') {
            continue;
        }
        if steps.len() >= MAX_SCRIPT_STEPS {
            return Err(GpuiSpikeError::Fixture("too many tree keyboard steps".into()));
        }
        let fields: Vec<&str> = line.splitn(6, '\t').collect();
        let [n, key, arg, focus_s, sel_s, name_s] = fields.as_slice() else {
            return Err(GpuiSpikeError::Fixture(format!("tree keyboard line {ln}: expected 6 fields")));
        };
        let step_num = steps.len() + 1;
        if *n != step_num.to_string() {
            return Err(GpuiSpikeError::Fixture(format!(
                "tree keyboard line {ln}: expected step {step_num}, got {n:?}"
            )));
        }
        let action = parse_action(key, arg)
            .ok_or_else(|| GpuiSpikeError::Fixture(format!("tree keyboard line {ln}: unknown action {key:?}")))?;
        let expected_focus =
            if *focus_s == "-" {
                None
            } else {
                Some(parse_pos_id(focus_s).ok_or_else(|| {
                    GpuiSpikeError::Fixture(format!("tree keyboard line {ln}: bad focus {focus_s:?}"))
                })?)
            };
        let expected_selection = if *sel_s == "-" {
            Vec::new()
        } else {
            let v: Vec<u32> =
                sel_s.split(',').map(parse_pos_id).collect::<Option<Vec<u32>>>().ok_or_else(|| {
                    GpuiSpikeError::Fixture(format!("tree keyboard line {ln}: bad selection {sel_s:?}"))
                })?;
            if !v.windows(2).all(|w| w[0] < w[1]) {
                return Err(GpuiSpikeError::Fixture(format!(
                    "tree keyboard line {ln}: selection not strictly ascending"
                )));
            }
            v
        };
        let expected_name = match (expected_focus, *name_s) {
            (None, "-") => None,
            (Some(_), nm) if !nm.is_empty() => Some(nm.to_string()),
            _ => {
                return Err(GpuiSpikeError::Fixture(format!("tree keyboard line {ln}: bad expected name {name_s:?}")));
            }
        };
        steps.push(TreeKeyboardStep { step: step_num, action, expected_focus, expected_selection, expected_name });
    }
    Ok(steps)
}

/// Toolkit-neutral `PanelUi` wrapper over `(ElementTree, TreeView)`.
#[derive(Debug, Clone)]
pub struct ElementTreePanel {
    pub tree: ElementTree,
    pub view: TreeView,
}

impl ElementTreePanel {
    pub fn new(tree: ElementTree) -> Self {
        let view = TreeView::new(&tree);
        Self { tree, view }
    }
}

impl PanelUi for ElementTreePanel {
    fn panel_id(&self) -> &'static str {
        "element-tree"
    }

    fn title(&self) -> &'static str {
        "Element Tree"
    }

    fn visible_count(&self) -> usize {
        self.view.rows().len()
    }

    fn total_count(&self) -> usize {
        self.tree.len()
    }

    fn focus_summary(&self) -> Option<String> {
        let id = self.view.focus()?;
        let item = self.tree.get(id)?;
        Some(format!("#{id} {}", item.display()))
    }

    fn selection_summary(&self) -> String {
        format!("{} selected", self.view.selection().len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_rejects_malformed_lines_and_escapes_hostile_names() -> Result<(), GpuiSpikeError> {
        for bad in [
            "",
            "# only comment",
            "2\t0\tpart\tpass\tA",
            "1\t1\tpart\tpass\tA",
            "1\t0\tPart\tpass\tA",
            "1\t0\tpart\tpass\t",
            "1\t0\tpart\tpass\tA\tB",
        ] {
            assert!(ElementTree::parse(bad).is_err(), "expected error for {bad:?}");
        }
        let tree = ElementTree::parse("1\t0\tpart\tpass\tp \u{202e}exe\\x")?;
        let item = tree.get(1).ok_or_else(|| GpuiSpikeError::Fixture("missing id 1".into()))?;
        assert_eq!(item.display(), "p \\u{202e}exe\\\\x");
        assert_eq!(item.rename_seed(), "");
        Ok(())
    }
}
