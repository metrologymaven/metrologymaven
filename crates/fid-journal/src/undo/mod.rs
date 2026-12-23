//! Undo, redo, undo tree and barriers (spec node `CORE.JRN.UNDO.MOVE`).
//!
//! Undo and redo never delete journal history (CONSTITUTION §6). `journal.undo@1` (W2) and
//! `journal.redo@1` (W2) plan a `HeadMoved` event committed as a `head_move` entry (`EntryKind::HeadMove`)
//! whose `logical_parent` equals `head_move.to` (consistent with `CORE.JRN.BR.DIFF`).
//!
//! # Pinned rules
//!
//! - **Undo tree.** Every committed `command` entry is a state node keyed by its verified entry hash,
//!   linked to its `logical_parent` (an entry of another kind stands for the state before it, a
//!   `head_move` for its `to`). A command committed after an undo sets `logical_parent` to the branch's current logical head, becoming a
//!   sibling of the undone state (`REQ-004`).
//! - **Most recently visited child.** Each state records `visited_at`, initialised to its commit
//!   sequence and updated to the sequence of any `head_move` entry whose `to` is that state. Redo
//!   without a `child` parameter selects the child that its own branch came to last, by a commit or at the end of a move (`REQ-002`, `AC-3`).
//!   `visited_at` counts the moves of all branches.
//! - **Barriers (all-or-nothing, `REQ-005`, `REQ-006`, `REQ-008`).** Walking `steps` (`1..=100`)
//!   backwards from the current head checks every crossed command entry before committing anything:
//!   - A W3 entry returns `UndoError::ReleasedRecord` (`precondition/released_record`).
//!   - A command declared `not_undoable` returns `UndoError::NotUndoable` (`precondition/not_undoable`).
//! - **Promotions (`REQ-011`, `REQ-012`).** A fast-forward promotion continues the branch that it brings, so
//!   its parent is a state of that one. An undo takes the whole of it back, to the head that the branch had
//!   before. A redo goes only to states of its own branch: what lies on another one comes by a promotion.
//! - **Tree listing (`REQ-007`).** `journal.show_undo_tree@1` (R0) walks from `from` (or the branch's
//!   root state) in deterministic breadth-first order up to `depth` (`1..=1_000`, default `1_000`) and
//!   at most [`MAX_TREE_NODES`] (`1_000`) nodes per call.

#[cfg(feature = "store")]
mod defs;

#[cfg(feature = "store")]
pub use defs::{command_defs, head_path, undo_store, undo_store_upto};

use crate::branch::NAME_PATTERN;
use crate::entry::{parse_digest, EntryHeader, HeadMove, HeaderBody, GENESIS_PREV};
use crate::promote::{PROMOTE_BRANCH, PROMOTE_PROTECTED_BRANCH, REQUEST_PROMOTE_BRANCH};
use crate::verify::{check_linked, Failure, ReadError, StoredEntry};
use fid_canon::CValue;
use fid_types::{Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

/// Command ID for undo (major 1, W2).
pub const UNDO: &str = "journal.undo";
/// Command ID for redo (major 1, W2).
pub const REDO: &str = "journal.redo";
/// Command ID for showing the undo tree (major 1, R0).
pub const SHOW_UNDO_TREE: &str = "journal.show_undo_tree";
/// Event type emitted by `journal.undo@1` and `journal.redo@1`.
pub const HEAD_MOVED: &str = "HeadMoved";
/// Default branch name.
pub const DEFAULT_BRANCH: &str = "main";
/// Minimum `steps` for undo/redo (`REQ-008`).
pub const MIN_STEPS: u32 = 1;
/// Maximum `steps` for undo/redo (`REQ-008`).
pub const MAX_STEPS: u32 = 100;
/// Maximum nodes returned by `journal.show_undo_tree@1` per call (`REQ-007`).
pub const MAX_TREE_NODES: usize = 1_000;
/// Maximum `depth` argument for `journal.show_undo_tree@1` (`REQ-007`).
pub const MAX_TREE_DEPTH: u32 = 1_000;

/// Most journal entries that [`undo_rows`] builds a tree of. A longer journal is refused: the tree
/// of its first part would name a head that is not the head.
pub const MAX_TREE_ENTRIES: u64 = 1_000_000;

/// Re-exported branch name pattern for parameter validation.
pub const BRANCH_NAME_PATTERN: &str = NAME_PATTERN;

// ------------------------------------------------------------------ errors

/// Why an undo/redo/show-undo-tree call or journal fold was refused, with its bus error
/// (catalogue v3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoError {
    /// Crossing a W3 released record is refused (`precondition/released_record`, `REQ-005`).
    ReleasedRecord { entry: Digest, command: String },
    /// Crossing a command declared `not_undoable` is refused (`precondition/not_undoable`, `REQ-006`).
    NotUndoable { entry: Digest, command: String },
    /// Redo on a head with no child state (`precondition/nothing_to_redo`, `REQ-003`).
    NothingToRedo(String),
    /// Undo past the initial state of the branch (`precondition/false`).
    NothingToUndo(String),
    /// Branch has no states (`not_found/unknown_branch`).
    UnknownBranch(String),
    /// Named state/child hash is not in the undo tree (`not_found/unknown_entity`).
    UnknownState(Digest),
    /// `steps` outside `1..=100` or `depth` outside `1..=1000` (`validation/bad_range`).
    BadRange(String),
    /// Malformed parameter (`validation/schema`).
    Schema(String),
    /// The journal is over [`MAX_TREE_ENTRIES`] (`validation/input_limit`).
    InputLimit(String),
    /// Storage read failure (`internal/storage`).
    Storage(String),
    /// Corrupt or forged journal entry (`internal/invariant_violated`).
    Tampered(String),
    /// Verification failure when scanning stored rows (`internal/invariant_violated`).
    Corrupt(Failure),
}

impl UndoError {
    /// The bus error `(code, reason)` of catalogue v3.
    pub fn bus_code(&self) -> (&'static str, &'static str) {
        match self {
            UndoError::ReleasedRecord { .. } => ("precondition", "released_record"),
            UndoError::NotUndoable { .. } => ("precondition", "not_undoable"),
            UndoError::NothingToRedo(_) => ("precondition", "nothing_to_redo"),
            UndoError::NothingToUndo(_) => ("precondition", "false"),
            UndoError::UnknownBranch(_) => ("not_found", "unknown_branch"),
            UndoError::UnknownState(_) => ("not_found", "unknown_entity"),
            UndoError::BadRange(_) => ("validation", "bad_range"),
            UndoError::Schema(_) => ("validation", "schema"),
            UndoError::InputLimit(_) => ("validation", "input_limit"),
            UndoError::Storage(_) => ("internal", "storage"),
            UndoError::Corrupt(f) => f.bus_code(),
            UndoError::Tampered(_) => ("internal", "invariant_violated"),
        }
    }

    pub fn code(&self) -> &'static str {
        self.bus_code().0
    }

    pub fn reason(&self) -> &'static str {
        self.bus_code().1
    }

    pub fn detail(&self) -> String {
        match self {
            UndoError::ReleasedRecord { entry, command } => {
                format!("cannot undo across W3 released record {entry} ({command})")
            }
            UndoError::NotUndoable { entry, command } => {
                format!("cannot undo across not_undoable entry {entry} ({command})")
            }
            UndoError::NothingToRedo(m)
            | UndoError::NothingToUndo(m)
            | UndoError::BadRange(m)
            | UndoError::Schema(m)
            | UndoError::InputLimit(m)
            | UndoError::Storage(m)
            | UndoError::Tampered(m) => m.clone(),
            UndoError::UnknownBranch(b) => format!("no command was committed on a branch {:?}", truncate(b)),
            UndoError::UnknownState(d) => format!("unknown state {d}"),
            UndoError::Corrupt(f) => f.to_string(),
        }
    }
}

impl fmt::Display for UndoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}: {}", self.code(), self.reason(), self.detail())
    }
}

impl std::error::Error for UndoError {}

impl From<ReadError> for UndoError {
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::UnknownBranch(b) => UndoError::UnknownBranch(b),
            ReadError::BadRange(m) => UndoError::BadRange(m),
            ReadError::BadParam(m) => UndoError::Schema(m),
            ReadError::Corrupt(f) => UndoError::Corrupt(f),
            other => UndoError::Storage(other.to_string()),
        }
    }
}

fn truncate(s: &str) -> String {
    s.chars().take(120).collect()
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

// ------------------------------------------------------------------ entry projection

/// Verified entry kind for building [`UndoTree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoEntryKind {
    Command {
        command: String,
        major: u32,
        class: SideEffect,
        /// `true` for `undo: "head_move"`, `false` for `undo: "not_undoable"`.
        undoable: bool,
    },
    HeadMove {
        from: Digest,
        to: Digest,
    },
    SessionHeader,
    PrincipalUpgrade,
}

/// One verified journal entry fed to [`UndoTree::apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoEntry {
    pub seq: u64,
    pub hash: Digest,
    pub branch: String,
    pub logical_parent: Option<Digest>,
    pub kind: UndoEntryKind,
}

impl UndoEntry {
    /// Builds an [`UndoEntry`] from a verified [`EntryHeader`] and a registry lookup telling
    /// whether `(command_id, major)` allows `head_move` undo (`false` means `not_undoable`).
    pub fn from_header<F>(header: &EntryHeader, is_undoable: F) -> Self
    where
        F: Fn(&str, u32) -> bool,
    {
        let hash = Digest::from_bytes(header.hash.0);
        let logical_parent = header.logical_parent.map(|d| Digest::from_bytes(d.0));
        let kind = match &header.body {
            HeaderBody::Command(c) => UndoEntryKind::Command {
                command: c.id.clone(),
                major: c.major,
                class: c.class,
                undoable: is_undoable(&c.id, c.major),
            },
            HeaderBody::HeadMove(hm) => {
                UndoEntryKind::HeadMove { from: Digest::from_bytes(hm.from.0), to: Digest::from_bytes(hm.to.0) }
            }
            HeaderBody::SessionHeader(_) => UndoEntryKind::SessionHeader,
            HeaderBody::PrincipalUpgrade(_) => UndoEntryKind::PrincipalUpgrade,
        };
        UndoEntry { seq: header.seq, hash, branch: header.branch.clone(), logical_parent, kind }
    }
}

// ------------------------------------------------------------------ event & views

/// The `HeadMoved` event planned by [`UndoTree::plan_undo`] and [`UndoTree::plan_redo`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadMovedEvent {
    pub branch: String,
    pub from: Digest,
    pub to: Digest,
}

impl HeadMovedEvent {
    /// The event type name (`"HeadMoved"`).
    pub const fn type_id(&self) -> &'static str {
        HEAD_MOVED
    }

    /// The event body `{branch, from, to}`.
    pub fn body(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("branch".to_string(), text(&self.branch)),
            ("from".to_string(), text(self.from.as_str())),
            ("to".to_string(), text(self.to.as_str())),
        ]))
    }

    /// The command result `{from, to}`.
    pub fn result_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("from".to_string(), text(self.from.as_str())),
            ("to".to_string(), text(self.to.as_str())),
        ]))
    }

    /// Converts to the journal header [`HeadMove`] payload.
    pub fn to_head_move(&self) -> HeadMove {
        HeadMove { from: fid_canon::Digest(self.from.to_bytes()), to: fid_canon::Digest(self.to.to_bytes()) }
    }
}

/// One node of the undo tree (`REQ-007`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoNode {
    pub state: Digest,
    pub branch: String,
    pub parent: Option<Digest>,
    pub children: Vec<Digest>,
    /// The head of the branch before this state if that is not its parent, as for a promotion, which
    /// continues the branch that it brought. An undo goes there.
    pub came_from: Option<Digest>,
    /// The promotions into the branch at this state, so that redo finds them.
    pub promotions: Vec<Digest>,
    pub visited_at: u64,
    pub command: String,
    pub class: SideEffect,
    pub undoable: bool,
    /// Undo and redo pass over this state without counting it ([`UndoTree::pass_over`]).
    pub passed_over: bool,
    pub seq: u64,
}

impl UndoNode {
    /// Wire representation `{state, parent, children, visited_at, command}` for
    /// `journal.show_undo_tree@1`.
    pub fn to_view_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("children".to_string(), CValue::Arr(self.children.iter().map(|d| text(d.as_str())).collect())),
            ("command".to_string(), text(&self.command)),
            ("parent".to_string(), self.parent.map_or(CValue::Null, |d| text(d.as_str()))),
            ("state".to_string(), text(self.state.as_str())),
            ("visited_at".to_string(), text(&self.visited_at.to_string())),
        ]))
    }
}

/// Result of `journal.show_undo_tree@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoTreeView {
    pub nodes: Vec<UndoNode>,
}

impl UndoTreeView {
    /// Wire result `{nodes: [{state, parent, children, visited_at, command}]}`.
    pub fn to_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([(
            "nodes".to_string(),
            CValue::Arr(self.nodes.iter().map(UndoNode::to_view_value).collect()),
        )]))
    }
}

// ------------------------------------------------------------------ UndoTree

/// Projected undo tree and logical heads across branches, derived solely from verified
/// `logical_parent` links and `head_move` entries (`REQ-001`..`REQ-008`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoTree {
    nodes: BTreeMap<Digest, UndoNode>,
    heads: BTreeMap<String, Digest>,
    /// The last sequence at which each branch came to a state. Two branches can go to the same one.
    visits: BTreeMap<String, BTreeMap<Digest, u64>>,
    /// The commands that are promoted copies, with the source head that each names (D-126).
    copies: BTreeMap<Digest, Digest>,
    /// Those of them that a promotion after them has ended. They are one step with it.
    within: BTreeSet<Digest>,
    /// The state that each entry without a state of its own stands for, because the next command
    /// names the newest entry of its branch as its `logical_parent`: for a `head_move` its `to`,
    /// for a session header or a principal upgrade the head of the branch, `None` before the first
    /// command.
    stands_for: BTreeMap<Digest, Option<Digest>>,
    seen_entries: BTreeSet<Digest>,
    last_seq: u64,
}

impl UndoTree {
    /// Creates an empty undo tree.
    pub fn new() -> Self {
        Self::default()
    }

    /// Folds an ordered sequence of verified entries into a new [`UndoTree`].
    pub fn fold<'a>(entries: impl IntoIterator<Item = &'a UndoEntry>) -> Result<Self, UndoError> {
        let mut tree = Self::new();
        for entry in entries {
            tree.apply(entry)?;
        }
        Ok(tree)
    }

    /// The state that the entry `h` is or stands for; `None` if there is no such entry.
    fn resolve_entry(&self, h: Digest) -> Option<Option<Digest>> {
        if self.nodes.contains_key(&h) {
            Some(Some(h))
        } else {
            self.stands_for.get(&h).copied()
        }
    }

    fn resolve_state(&self, h: Digest) -> Option<Digest> {
        self.resolve_entry(h).flatten()
    }

    /// Whether two entries are or stand for the same state, such as a command and an undo back to it.
    pub fn same_state(&self, a: Digest, b: Digest) -> bool {
        a == b || self.resolve_entry(a).is_some_and(|state| self.resolve_entry(b) == Some(state))
    }

    /// [`UndoTree::apply`] for a header, which also says whether the entry is a promoted copy.
    pub fn apply_header<F>(&mut self, header: &EntryHeader, is_undoable: F) -> Result<(), UndoError>
    where
        F: Fn(&str, u32) -> bool,
    {
        let entry = UndoEntry::from_header(header, is_undoable);
        self.apply(&entry)?;
        if let Some(promoted) = &header.promoted {
            self.copies.insert(entry.hash, Digest::from_bytes(promoted.from.0));
        }
        Ok(())
    }

    /// The copies directly before the promotion `command` on `branch`, the last one first, which are one step
    /// with it: those that name the same source head, without another command between (`REQ-013`).
    fn copies_of(&self, branch: &str, command: &str) -> Vec<Digest> {
        let mut out = Vec::new();
        let Some(last) = self.head(branch).filter(|_| [PROMOTE_BRANCH, PROMOTE_PROTECTED_BRANCH].contains(&command))
        else {
            return out;
        };
        let Some(from) = self.copies.get(&last) else { return out };
        let mut at = Some(last);
        while let Some(state) = at.filter(|state| self.copies.get(state) == Some(from) && !self.within.contains(state))
        {
            let Some(node) = self.nodes.get(&state).filter(|node| node.branch == branch) else { break };
            out.push(state);
            at = node.parent;
        }
        out
    }

    /// Folds one verified entry in sequence order.
    pub fn apply(&mut self, entry: &UndoEntry) -> Result<(), UndoError> {
        if entry.seq == 0 || entry.seq <= self.last_seq {
            return Err(UndoError::Tampered(format!(
                "entry {} has non-increasing sequence {} after {}",
                entry.hash, entry.seq, self.last_seq
            )));
        }
        if !self.seen_entries.insert(entry.hash) {
            return Err(UndoError::Tampered(format!("duplicate entry hash {}", entry.hash)));
        }
        self.last_seq = entry.seq;

        match &entry.kind {
            UndoEntryKind::SessionHeader | UndoEntryKind::PrincipalUpgrade => {
                let head = self.head(&entry.branch);
                let parent = match entry.logical_parent {
                    None => None,
                    Some(p) => self.resolve_entry(p).ok_or_else(|| {
                        UndoError::Tampered(format!("entry {} logical_parent {p} names no prior entry", entry.hash))
                    })?,
                };
                if entry.logical_parent.is_some() && head.is_some() && parent != head {
                    return Err(UndoError::Tampered(format!(
                        "entry {} logical_parent is not at the head of branch {}",
                        entry.hash, entry.branch
                    )));
                }
                let head = head.or(parent);
                self.stands_for.insert(entry.hash, head);
                Ok(())
            }
            UndoEntryKind::Command { command, major, class, undoable } => {
                let parent = match entry.logical_parent {
                    None => None,
                    Some(p) => self.resolve_entry(p).ok_or_else(|| {
                        UndoError::Tampered(format!("entry {} logical_parent {p} names no prior state", entry.hash))
                    })?,
                };
                if let Some(p) = parent {
                    if let Some(pnode) = self.nodes.get_mut(&p) {
                        pnode.children.push(entry.hash);
                    }
                }
                let copies = self.copies_of(&entry.branch, command);
                let came_from = match copies.last() {
                    Some(first) => self.nodes.get(first).and_then(|node| node.parent),
                    None => self.head(&entry.branch).filter(|head| Some(*head) != parent),
                };
                self.within.extend(copies);
                if let Some(before) = came_from.and_then(|head| self.nodes.get_mut(&head)) {
                    before.promotions.push(entry.hash);
                }
                let node = UndoNode {
                    state: entry.hash,
                    branch: entry.branch.clone(),
                    parent,
                    children: Vec::new(),
                    came_from,
                    promotions: Vec::new(),
                    visited_at: entry.seq,
                    command: format!("{command}@{major}"),
                    class: *class,
                    undoable: *undoable,
                    passed_over: false,
                    seq: entry.seq,
                };
                self.nodes.insert(entry.hash, node);
                self.heads.insert(entry.branch.clone(), entry.hash);
                self.visits.entry(entry.branch.clone()).or_default().insert(entry.hash, entry.seq);
                Ok(())
            }
            UndoEntryKind::HeadMove { from, to } => {
                let from_state = self.resolve_state(*from).ok_or_else(|| {
                    UndoError::Tampered(format!("head_move {} from {from} names no prior state", entry.hash))
                })?;
                let to_state = self.resolve_state(*to).ok_or_else(|| {
                    UndoError::Tampered(format!("head_move {} to {to} names no prior state", entry.hash))
                })?;
                if let Some(lp) = entry.logical_parent {
                    if self.resolve_state(lp) != Some(to_state) {
                        return Err(UndoError::Tampered(format!(
                            "head_move {} logical_parent {lp} disagrees with to {to}",
                            entry.hash
                        )));
                    }
                }
                if let Some(&cur_head) = self.heads.get(&entry.branch) {
                    if cur_head != from_state {
                        return Err(UndoError::Tampered(format!(
                            "head_move {} from {from_state} does not match branch {} head {cur_head}",
                            entry.hash, entry.branch
                        )));
                    }
                } else {
                    return Err(UndoError::Tampered(format!(
                        "head_move {} on branch {} with no logical head",
                        entry.hash, entry.branch
                    )));
                }
                if let Some(target) = self.nodes.get_mut(&to_state) {
                    target.visited_at = entry.seq;
                }
                self.stands_for.insert(entry.hash, Some(to_state));
                self.heads.insert(entry.branch.clone(), to_state);
                self.visits.entry(entry.branch.clone()).or_default().insert(to_state, entry.seq);
                Ok(())
            }
        }
    }

    /// Current logical head of `branch`, or `None` if no command has committed on it.
    pub fn head(&self, branch: &str) -> Option<Digest> {
        self.heads.get(branch).copied()
    }

    /// Commands leading to the state represented by any verified entry,
    /// including session headers, principal upgrades and undo/redo moves.
    /// An entry preceding the first command represents the empty document.
    pub fn entry_path(&self, entry: Digest) -> Result<Vec<Digest>, UndoError> {
        match self.resolve_entry(entry) {
            Some(Some(state)) => self.path(&state),
            Some(None) => Ok(vec![]),
            None => Err(UndoError::UnknownState(entry)),
        }
    }

    /// The states from the first one to `state`, each the logical parent of the next: the commands
    /// whose events make up the project at `state`.
    pub fn path(&self, state: &Digest) -> Result<Vec<Digest>, UndoError> {
        let mut path = Vec::new();
        let mut at = Some(*state);
        while let Some(state) = at {
            path.push(state);
            at = self.nodes.get(&state).ok_or(UndoError::UnknownState(state))?.parent;
        }
        path.reverse();
        Ok(path)
    }

    /// The `logical_parent` the next command committed on `branch` must carry (`REQ-004`).
    pub fn next_logical_parent(&self, branch: &str) -> Option<Digest> {
        self.head(branch)
    }

    /// Looks up a state node by hash.
    pub fn node(&self, state: &Digest) -> Option<&UndoNode> {
        self.nodes.get(state)
    }

    /// Number of command states in the undo tree.
    pub fn state_count(&self) -> usize {
        self.nodes.len()
    }

    /// Marks the W1 commands (`name@major`) that `is_export` names. They write a file and change nothing in
    /// the project, so undo and redo go over them on the way and do not count them (`REQ-009`). One that is
    /// declared `not_undoable` stays a barrier.
    pub fn pass_over(mut self, is_export: impl Fn(&str) -> bool) -> Self {
        for node in self.nodes.values_mut() {
            node.passed_over = node.class == SideEffect::W1 && node.undoable && is_export(&node.command);
        }
        self
    }

    /// Plans `journal.undo@1` on `branch` for `steps` (`1..=100`, default `1`).
    ///
    /// Checks every crossed state before returning (all-or-nothing, `REQ-005`, `REQ-006`, `REQ-008`).
    pub fn plan_undo(&self, branch: &str, steps: u32) -> Result<HeadMovedEvent, UndoError> {
        check_steps(steps)?;
        let start = self.head(branch).ok_or_else(|| UndoError::UnknownBranch(branch.to_string()))?;
        let mut cur = start;
        let mut left = steps;
        while left > 0 {
            let node = self.nodes.get(&cur).ok_or(UndoError::UnknownState(cur))?;
            // The entry of a copy is in the journal of its original as well, where something came before it.
            let makes = |(command, _): &&(&str, &str)| node.parent.is_none() && node.command == *command;
            if let Some((_, how)) = MAKE_A_PROJECT.iter().find(makes) {
                return Err(UndoError::NothingToUndo(format!("nothing to undo: the project is as it was {how}")));
            }
            barrier(node)?;
            if let Some(before) = node.came_from {
                self.check_brought(node, &before)?;
            }
            // Into a branch without a command: what it brought is not gone back through step by step, and there is
            // no entry for the empty state before it.
            let first = node.came_from.is_none()
                && [PROMOTE_BRANCH, PROMOTE_PROTECTED_BRANCH].iter().any(|c| node.command == format!("{c}@1"));
            let Some(parent) = node.came_from.or(node.parent).filter(|_| !first) else {
                return Err(UndoError::NothingToUndo(format!("nothing to undo: {cur} is the first state")));
            };
            left -= u32::from(!node.passed_over);
            cur = parent;
        }
        Ok(HeadMovedEvent { branch: branch.to_string(), from: start, to: cur })
    }

    /// Checks what the promotion `node` brought to a branch that was at `before`: an undo takes that back as
    /// well (`REQ-011`). A request changes nothing in the project, so the undo hides no deed.
    fn check_brought(&self, node: &UndoNode, before: &Digest) -> Result<(), UndoError> {
        let had: BTreeSet<Digest> = self.path(before)?.into_iter().collect();
        let mut at = node.parent;
        while let Some(state) = at.filter(|state| !had.contains(state)) {
            let brought = self.nodes.get(&state).ok_or(UndoError::UnknownState(state))?;
            if brought.command != format!("{REQUEST_PROMOTE_BRANCH}@1") && !brought.command.starts_with("request.") {
                barrier(brought)?;
            }
            at = brought.parent;
        }
        Ok(())
    }

    /// The states that undo goes over from `state` on, the first one first and `state` last: its path, but
    /// for a promotion the head that the branch had before it.
    pub fn way_back(&self, state: &Digest) -> Result<Vec<Digest>, UndoError> {
        let mut way = Vec::new();
        let mut at = Some(*state);
        while let Some(state) = at {
            way.push(state);
            let node = self.nodes.get(&state).ok_or(UndoError::UnknownState(state))?;
            at = node.came_from.or(node.parent);
        }
        way.reverse();
        Ok(way)
    }

    fn is_promotion(&self, state: &Digest) -> bool {
        self.nodes.get(state).is_some_and(|n| n.came_from.is_some())
    }

    /// Whether `state` was committed on `branch` or a state committed there follows from it (`REQ-012`).
    pub fn is_of(&self, state: &Digest, branch: &str) -> bool {
        let mut open = vec![*state];
        while let Some(node) = open.pop().and_then(|state| self.nodes.get(&state)) {
            if node.branch == branch {
                return true;
            }
            open.extend(self.after(node));
        }
        false
    }

    /// Plans `journal.redo@1` on `branch` to `child` (if given, for the first step) or the most
    /// recently visited child (`REQ-002`, `REQ-003`, `REQ-008`).
    pub fn plan_redo(&self, branch: &str, child: Option<Digest>, steps: u32) -> Result<HeadMovedEvent, UndoError> {
        check_steps(steps)?;
        let start = self.head(branch).ok_or_else(|| UndoError::UnknownBranch(branch.to_string()))?;
        // An export after an undo changed nothing, so the search also begins at the states before it.
        let mut bases = vec![start];
        let mut at = self.nodes.get(&start).ok_or(UndoError::UnknownState(start))?;
        while let (true, Some(parent)) = (at.passed_over, at.parent) {
            bases.push(parent);
            at = self.nodes.get(&parent).ok_or(UndoError::UnknownState(parent))?;
        }
        let (mut cur, mut left, mut from) = (start, steps, None);
        match child {
            Some(want) => {
                let named = self.nodes.get(&want).ok_or(UndoError::UnknownState(want))?;
                let follows = named.came_from.or(named.parent).is_some_and(|before| bases.contains(&before))
                    && !self.within.contains(&want);
                if bases.contains(&want) || !follows || !self.is_of(&want, branch) {
                    return Err(UndoError::NothingToRedo(format!(
                        "state {want} is not a child of current head {start} on branch {branch}"
                    )));
                }
                // A state that the caller names counts, whatever it is.
                (cur, left) = (want, left - 1);
            }
            None => {
                // What follows from the state after `base` was looked at already.
                let mut seen = None;
                for base in bases {
                    if self.most_recent_child(&base, branch, seen)?.is_some() {
                        (cur, from) = (base, seen);
                        break;
                    }
                    seen = Some(base);
                }
            }
        }
        while left > 0 {
            cur = self
                .most_recent_child(&cur, branch, from.take())?
                .ok_or_else(|| UndoError::NothingToRedo(format!("state {cur} has no child states")))?;
            left -= u32::from(!self.nodes.get(&cur).is_some_and(|n| n.passed_over));
        }
        Ok(HeadMovedEvent { branch: branch.to_string(), from: start, to: cur })
    }

    /// Whether redo on `branch` can stop at `state` or at a state after it: one that counts, on the way to what
    /// was committed on that branch.
    fn leads_on(&self, state: &Digest, branch: &str) -> bool {
        let mut open = vec![(*state, false)];
        while let Some((state, counted)) = open.pop() {
            let Some(node) = self.nodes.get(&state) else { continue };
            let counted = counted || !node.passed_over;
            if counted && node.branch == branch {
                return true;
            }
            open.extend(self.after(node).map(|next| (*next, counted)));
        }
        false
    }

    /// The states that a branch went on to from `node`. A promotion follows from the state that its branch had,
    /// and not from the one that it brought; its copies are no steps of their own.
    fn after<'a>(&'a self, node: &'a UndoNode) -> impl Iterator<Item = &'a Digest> {
        let step = |ch: &&Digest| !self.is_promotion(ch) && !self.within.contains(*ch);
        node.children.iter().filter(step).chain(&node.promotions)
    }

    /// The child of `state`, other than `not`, that `branch` came to last and that leads on.
    fn most_recent_child(
        &self,
        state: &Digest,
        branch: &str,
        not: Option<Digest>,
    ) -> Result<Option<Digest>, UndoError> {
        let visits = self.visits.get(branch);
        let visit = |n: &UndoNode| (visits.and_then(|v| v.get(&n.state)).copied().unwrap_or(0), n.seq);
        let mut best: Option<&UndoNode> = None;
        let node = self.nodes.get(state).ok_or(UndoError::UnknownState(*state))?;
        for ch in self.after(node).filter(|ch| Some(**ch) != not) {
            let cn = self.nodes.get(ch).ok_or(UndoError::UnknownState(*ch))?;
            let better = best.is_none_or(|b| visit(cn) > visit(b) || (visit(cn) == visit(b) && cn.state < b.state));
            if better && self.leads_on(ch, branch) {
                best = Some(cn);
            }
        }
        Ok(best.map(|n| n.state))
    }

    /// Returns the undo tree from `from` (or the root of `branch`'s current head) up to `depth`
    /// (`1..=1_000`, default `1_000`) and at most [`MAX_TREE_NODES`] (`1_000`) nodes (`REQ-007`).
    pub fn show_tree(&self, branch: &str, from: Option<Digest>, depth: Option<u32>) -> Result<UndoTreeView, UndoError> {
        let max_depth = match depth {
            None => MAX_TREE_DEPTH,
            Some(d) if (1..=MAX_TREE_DEPTH).contains(&d) => d,
            Some(d) => {
                return Err(UndoError::BadRange(format!("depth {d} must be between 1 and {MAX_TREE_DEPTH}")));
            }
        };

        let root = match from {
            Some(h) => self.resolve_state(h).ok_or(UndoError::UnknownState(h))?,
            None => {
                let head = self.head(branch).ok_or_else(|| UndoError::UnknownBranch(branch.to_string()))?;
                self.root_of(head)?
            }
        };

        let mut out = Vec::new();
        let mut visited = BTreeSet::new();
        let mut queue: VecDeque<(Digest, u32)> = VecDeque::new();
        visited.insert(root);
        queue.push_back((root, 0));

        while let Some((state, d)) = queue.pop_front() {
            if out.len() >= MAX_TREE_NODES {
                break;
            }
            let node = self.nodes.get(&state).ok_or(UndoError::UnknownState(state))?;
            // As undo and redo go, so that a caller can name a child of it (`REQ-011`).
            let children: Vec<Digest> = self.after(node).copied().collect();
            out.push(UndoNode { parent: node.came_from.or(node.parent), children: children.clone(), ..node.clone() });
            if d < max_depth {
                for child in children {
                    if visited.insert(child) {
                        queue.push_back((child, d + 1));
                    }
                }
            }
        }

        Ok(UndoTreeView { nodes: out })
    }

    fn root_of(&self, start: Digest) -> Result<Digest, UndoError> {
        let mut cur = start;
        let mut guard = 0usize;
        while let Some(node) = self.nodes.get(&cur) {
            match node.came_from.or(node.parent) {
                Some(p) => {
                    guard += 1;
                    if guard > self.nodes.len() {
                        return Err(UndoError::Tampered("cycle in logical_parent links".into()));
                    }
                    cur = p;
                }
                None => return Ok(cur),
            }
        }
        Err(UndoError::UnknownState(cur))
    }
}

/// The commands whose entry a project begins with, and what they did.
const MAKE_A_PROJECT: [(&str, &str); 2] =
    [("project.create_project@1", "created"), ("project.save_project_as@1", "saved under this name")];

/// Refuses to go back over `node` (`REQ-005`, `REQ-006`): a W3 record first, then `not_undoable`.
fn barrier(node: &UndoNode) -> Result<(), UndoError> {
    if node.class == SideEffect::W3 {
        return Err(UndoError::ReleasedRecord { entry: node.state, command: node.command.clone() });
    }
    if !node.undoable {
        return Err(UndoError::NotUndoable { entry: node.state, command: node.command.clone() });
    }
    Ok(())
}

fn check_steps(steps: u32) -> Result<(), UndoError> {
    if !(MIN_STEPS..=MAX_STEPS).contains(&steps) {
        return Err(UndoError::BadRange(format!("steps {steps} must be between {MIN_STEPS} and {MAX_STEPS}")));
    }
    Ok(())
}

// ------------------------------------------------------------------ verified row fold

/// Walks and verifies stored journal rows (in `seq` order from sequence 1) of `stream` and builds
/// their [`UndoTree`], checking every entry hash and chain link via [`check_linked`].
/// More than `max` rows are refused.
pub fn undo_rows<R, F>(stream: &str, rows: R, max: u64, is_undoable: F) -> Result<UndoTree, UndoError>
where
    R: IntoIterator<Item = Result<StoredEntry, ReadError>>,
    F: Fn(&str, u32) -> bool,
{
    let mut tree = UndoTree::new();
    let mut prev = GENESIS_PREV;
    let mut seq: u64 = 1;
    for row in rows {
        let row = row?;
        if seq > max {
            return Err(UndoError::InputLimit(format!("the journal has more than {max} entries")));
        }
        let (o, hash) = check_linked(&row, seq, stream, &prev).map_err(UndoError::Corrupt)?;
        let branch = str_field(&o, "branch")?.to_string();
        let logical_parent = match o.get("logical_parent") {
            Some(CValue::Null) | None => None,
            Some(CValue::Str(s)) => {
                let d = parse_digest(s).ok_or_else(|| UndoError::Tampered("bad logical_parent digest".into()))?;
                Some(Digest::from_bytes(d.0))
            }
            _ => return Err(UndoError::Tampered("logical_parent is not string or null".into())),
        };
        let kind_str = str_field(&o, "kind")?;
        let kind = match kind_str {
            "command" => {
                let c = obj_field(&o, "command")?;
                let id = str_field(c, "id")?.to_string();
                let major = match c.get("major") {
                    Some(CValue::Num(n)) if *n >= 0.0 && n.fract() == 0.0 && *n <= f64::from(u32::MAX) => *n as u32,
                    _ => return Err(UndoError::Tampered("command.major is not a u32".into())),
                };
                let class = SideEffect::parse(str_field(c, "class")?)
                    .map_err(|_| UndoError::Tampered("unknown command.class".into()))?;
                let undoable = is_undoable(&id, major);
                UndoEntryKind::Command { command: id, major, class, undoable }
            }
            "head_move" => {
                let hm = obj_field(&o, "head_move")?;
                let from = parse_digest(str_field(hm, "from")?)
                    .ok_or_else(|| UndoError::Tampered("bad head_move.from".into()))?;
                let to =
                    parse_digest(str_field(hm, "to")?).ok_or_else(|| UndoError::Tampered("bad head_move.to".into()))?;
                UndoEntryKind::HeadMove { from: Digest::from_bytes(from.0), to: Digest::from_bytes(to.0) }
            }
            "session_header" => UndoEntryKind::SessionHeader,
            "principal_upgrade" => UndoEntryKind::PrincipalUpgrade,
            other => return Err(UndoError::Tampered(format!("unknown entry kind {other:?}"))),
        };

        let entry = UndoEntry { seq, hash: Digest::from_bytes(hash.0), branch, logical_parent, kind };
        tree.apply(&entry)?;
        if let Some(CValue::Str(from)) = o.get("promoted_from") {
            let from = parse_digest(from).ok_or_else(|| UndoError::Tampered("bad promoted_from".into()))?;
            tree.copies.insert(entry.hash, Digest::from_bytes(from.0));
        }
        prev = hash;
        seq = seq.checked_add(1).ok_or_else(|| UndoError::Tampered("sequence overflow".into()))?;
    }
    Ok(tree)
}

fn str_field<'a>(o: &'a BTreeMap<String, CValue>, k: &str) -> Result<&'a str, UndoError> {
    match o.get(k) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(UndoError::Tampered(format!("verified header missing string field {k}"))),
    }
}

fn obj_field<'a>(o: &'a BTreeMap<String, CValue>, k: &str) -> Result<&'a BTreeMap<String, CValue>, UndoError> {
    match o.get(k) {
        Some(CValue::Obj(m)) => Ok(m),
        _ => Err(UndoError::Tampered(format!("verified header missing object field {k}"))),
    }
}
