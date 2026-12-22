//! Edits of a program document. Spec node `AUTO.PROG.EDIT`.
//!
//! Every edit here is a pure function of the program it changes: it returns the program after the
//! edit, or an error and nothing. The commands `program.edit_*@1`, their draft-only and digest
//! rules, authorship and the journal are in `fid-program-rec` (`edit`), where drafts live.
//!
//! An edit works on the program's stored JSON form and ends in [`Program::parse`], so whatever it
//! returns is a valid stored program and `AUTO.PROG.FMT` is the only judge of that.

pub mod changes;
pub mod ops;
pub mod refactor;
pub mod views;

pub use ops::{delete_steps, insert_steps, move_steps, update_step};
pub use refactor::{extract_subroutine, rename_variable, wrap_steps, Wrapper};

use crate::fmt::{Program, Uuid7, MAX_BYTES, MAX_DEPTH};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Where new step IDs come from: the project's ID source, or a reason there is none.
pub type NewIds<'a> = &'a mut dyn FnMut() -> Result<Uuid7, String>;

/// Why an edit was refused. The program is unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// The edited document is no valid program, or the edit itself is malformed.
    Invalid(String),
    /// No step of the program has this ID.
    UnknownStep(Uuid7),
    /// The position does not parse, or names no place of the program.
    BadPosition(String),
    /// The ID source failed.
    Ids(String),
    /// The steps are not a run of neighbours in one block.
    NotContiguous,
    /// This jump leaves or enters the run.
    JumpCrossesBoundary(Uuid7),
    /// More than one name the run declares is read after it.
    MultipleOutputs(Vec<String>),
    /// The name is taken where it would be used.
    NameConflict(String),
}

impl EditError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            EditError::Invalid(_) => "invalid_edit",
            EditError::UnknownStep(_) => "unknown_step",
            EditError::BadPosition(_) => "bad_position",
            EditError::Ids(_) => "id_source",
            EditError::NotContiguous => "not_contiguous",
            EditError::JumpCrossesBoundary(_) => "jump_crosses_boundary",
            EditError::MultipleOutputs(_) => "multiple_outputs",
            EditError::NameConflict(_) => "name_conflict",
        }
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::UnknownStep(id) | EditError::JumpCrossesBoundary(id) => write!(f, "{}: {id}", self.code()),
            EditError::Invalid(t) | EditError::BadPosition(t) | EditError::Ids(t) | EditError::NameConflict(t) => {
                write!(f, "{}: {t}", self.code())
            }
            EditError::MultipleOutputs(names) => write!(f, "{}: {}", self.code(), names.join(", ")),
            EditError::NotContiguous => write!(f, "{}: the steps are not neighbours in one block", self.code()),
        }
    }
}

impl std::error::Error for EditError {}

/// A program after an edit.
#[derive(Debug, Clone, PartialEq)]
pub struct Edited {
    pub program: Program,
    /// The steps the edit was about: inserted, moved, updated or deleted, in the order of the
    /// request (deleted ones with every step they held, in document order).
    pub changed: Vec<Uuid7>,
    /// The IDs of new steps, in document order.
    pub new_ids: Vec<Uuid7>,
}

/// A list of steps of a program.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlockRef {
    Main,
    /// The body of the subroutine with this name.
    Subroutine(String),
    /// The body of a loop step.
    Body(Uuid7),
    /// The body of branch `n` of an `if` step, from 0.
    Branch(Uuid7, usize),
    /// The `else` body of an `if` step.
    Else(Uuid7),
}

/// A place between the steps of a block. Text form `<block>:<index>` or `<block>:end`, where the
/// block is `main`, `sub/<name>`, `<step_id>/body`, `<step_id>/branch<n>` or `<step_id>/else`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    pub block: BlockRef,
    /// How many steps of the block come before the place; `None` for its end.
    pub index: Option<usize>,
}

impl Position {
    /// Reads the text form.
    pub fn parse(text: &str) -> Result<Position, EditError> {
        let read = || {
            let (block, index) = text.split_once(':')?;
            let index = if index == "end" { None } else { Some(number(index)?) };
            let block = match block.split_once('/') {
                None => (block == "main").then_some(BlockRef::Main)?,
                Some(("sub", name)) => BlockRef::Subroutine(name.to_owned()),
                Some((step, slot)) => {
                    let step = Uuid7::parse(step)?;
                    match slot {
                        "body" => BlockRef::Body(step),
                        "else" => BlockRef::Else(step),
                        _ => BlockRef::Branch(step, number(slot.strip_prefix("branch")?)?),
                    }
                }
            };
            Some(Position { block, index })
        };
        read().ok_or_else(|| EditError::BadPosition("write <block>:<index> or <block>:end".to_owned()))
    }
}

/// A decimal number without sign or leading zeros.
fn number(s: &str) -> Option<usize> {
    let ok = s == "0" || (s.bytes().all(|b| b.is_ascii_digit()) && !s.starts_with('0'));
    if ok {
        s.parse().ok()
    } else {
        None
    }
}

// ------------------------------------------------------------------ the document

/// A program as its stored JSON, for editing.
pub(crate) struct Doc(BTreeMap<String, CValue>);

pub(crate) type Steps = Vec<CValue>;

fn invalid(e: impl fmt::Display) -> EditError {
    EditError::Invalid(e.to_string())
}

impl Doc {
    pub(crate) fn of(program: &Program) -> Result<Doc, EditError> {
        let bytes = program.to_canonical().map_err(invalid)?;
        match parse_with_limits(&bytes, MAX_BYTES, MAX_DEPTH).map_err(invalid)? {
            CValue::Obj(o) => Ok(Doc(o)),
            _ => Err(invalid("the program is no object")),
        }
    }

    /// The program this document is, if it is one.
    pub(crate) fn finish(self) -> Result<Program, EditError> {
        let bytes = to_canonical_bytes(&CValue::Obj(self.0)).map_err(invalid)?;
        Program::parse(&bytes).map_err(invalid)
    }

    /// The steps of `block`.
    pub(crate) fn block(&mut self, block: &BlockRef) -> Option<&mut Steps> {
        let (step, key) = match block {
            BlockRef::Main => return array(self.0.get_mut("main")?),
            BlockRef::Subroutine(name) => {
                let name = CValue::Str(name.clone());
                let subs = array(self.0.get_mut("subroutines")?)?.iter_mut().filter_map(object);
                return array(subs.into_iter().find(|s| s.get("name") == Some(&name))?.get_mut("body")?);
            }
            BlockRef::Body(step) => (step, "body"),
            BlockRef::Else(step) => (step, "else_body"),
            BlockRef::Branch(step, _) => (step, "branches"),
        };
        let found = object(self.step(*step)?)?;
        let list = array(found.get_mut(key)?)?;
        match block {
            BlockRef::Branch(_, n) => array(object(list.get_mut(*n)?)?.get_mut("body")?),
            _ => Some(list),
        }
    }

    /// The step with this ID.
    pub(crate) fn step(&mut self, id: Uuid7) -> Option<&mut CValue> {
        let id = CValue::Str(id.to_string());
        self.top_blocks().into_iter().find_map(|b| find(b, &id))
    }

    /// `main` and the subroutine bodies.
    pub(crate) fn top_blocks(&mut self) -> Vec<&mut Steps> {
        let mut out = Vec::new();
        let mut subs = Vec::new();
        for (key, v) in &mut self.0 {
            match key.as_str() {
                "main" => out.extend(array(v)),
                "subroutines" => {
                    let bodies = array(v).into_iter().flatten().filter_map(object);
                    subs.extend(bodies.filter_map(|s| array(s.get_mut("body")?)));
                }
                _ => {}
            }
        }
        out.extend(subs);
        out
    }

    /// Takes the steps in `ids` out, each with the steps it holds. A step inside another taken one
    /// stays there and is not in the result.
    pub(crate) fn take(&mut self, ids: &BTreeSet<Uuid7>) -> BTreeMap<Uuid7, CValue> {
        let mut out = BTreeMap::new();
        for b in self.top_blocks() {
            take(b, ids, &mut out);
        }
        out
    }
}

pub(crate) fn array(v: &mut CValue) -> Option<&mut Vec<CValue>> {
    match v {
        CValue::Arr(a) => Some(a),
        _ => None,
    }
}

pub(crate) fn object(v: &mut CValue) -> Option<&mut BTreeMap<String, CValue>> {
    match v {
        CValue::Obj(o) => Some(o),
        _ => None,
    }
}

pub(crate) fn id_of(step: &CValue) -> Option<Uuid7> {
    match step {
        CValue::Obj(o) => match o.get("step_id") {
            Some(CValue::Str(s)) => Uuid7::parse(s),
            _ => None,
        },
        _ => None,
    }
}

/// The step lists inside `step`, in document order.
pub(crate) fn inner(step: &mut CValue) -> Vec<&mut Steps> {
    let Some(o) = object(step) else { return Vec::new() };
    let (mut out, mut other) = (Vec::new(), None);
    for (key, v) in o {
        match key.as_str() {
            "body" => out.extend(array(v)),
            "branches" => {
                let branches = array(v).into_iter().flatten().filter_map(object);
                out.extend(branches.filter_map(|b| array(b.get_mut("body")?)));
            }
            "else_body" => other = array(v),
            _ => {}
        }
    }
    out.extend(other);
    out
}

fn find<'a>(steps: &'a mut Steps, id: &CValue) -> Option<&'a mut CValue> {
    for s in steps {
        if matches!(s, CValue::Obj(o) if o.get("step_id") == Some(id)) {
            return Some(s);
        }
        if let Some(found) = inner(s).into_iter().find_map(|b| find(b, id)) {
            return Some(found);
        }
    }
    None
}

fn take(steps: &mut Steps, ids: &BTreeSet<Uuid7>, out: &mut BTreeMap<Uuid7, CValue>) {
    let mut kept = Vec::with_capacity(steps.len());
    for mut s in std::mem::take(steps) {
        match id_of(&s).filter(|id| ids.contains(id)) {
            Some(id) => {
                out.insert(id, s);
            }
            None => {
                for b in inner(&mut s) {
                    take(b, ids, out);
                }
                kept.push(s);
            }
        }
    }
    *steps = kept;
}

/// Every step ID in `step`, itself first, in document order.
pub(crate) fn ids_in(step: &mut CValue, out: &mut Vec<Uuid7>) {
    out.extend(id_of(step));
    for b in inner(step) {
        for s in b {
            ids_in(s, out);
        }
    }
}
