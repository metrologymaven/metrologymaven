//! A range of a journal branch as a draft program (spec node `AUTO.REC.CONV`), and a program file
//! as a draft (decision D-080).
//!
//! [`convert`] is pure: the commands that lead to the branch's head go in, a [`Converted`] comes
//! out. The range runs from `from` to `to`, both included, along that path; an entry that is not
//! on it (another branch, or undone since) is `bad_range`, so the range is one contiguous piece
//! of one branch without undone work.
//!
//! **Kept**: every W1 and W2 entry but those of the `program.*` and `script.*` commands (they
//! write programs, they are no part of an inspection) and of the `journal.*` commands (a run may
//! not manage branches, `fid_run::step_allowed`). Every other entry of the range is listed as
//! skipped with its reason. One `invoke` step per kept entry, in journal order, each argument a
//! literal of the parameters as they were entered.
//!
//! **Step IDs.** A program step ID is a UUIDv7 (`AUTO.PROG.FMT`), so the UUIDv5 the leaf names
//! cannot be one. It is a UUIDv7 with the program ID's timestamp and, as its random bits, the
//! first 10 bytes of SHA-256 over the program ID's bytes and the source entry's hash bytes: as
//! reproducible, and as unlikely to collide.
//!
//! **Element links.** When a later kept step names an element that an earlier one made, the
//! program's `meta.recorded_elements` links the recorded ID to that step's result field, so that
//! a new run uses its own element (`fid_program::interp::links`). The field is `element`, else
//! `id`, else the only one of `part`, `revision`, `plan`, `run`, `stage`, `group` the command's
//! result has; the recorded ID is the `id` of the entry's only event with one.

use crate::draft::{obj, text_of, StepSource, WrittenStep};
use fid_bus::principal::PrincipalRef;
use fid_canon::{digest_bytes, CValue};
use fid_program::interp::links::{links_value, Link, RECORDED_ELEMENTS};
use fid_program::{Arg, Program, Step, StepKind, Uuid7, FORMAT_VERSION, MAX_STEPS};
use fid_registry::{CommandDef, CommandRef, Manifest};
use fid_types::{Digest, SideEffect};
use std::collections::BTreeMap;
use std::fmt;

/// One command entry, read from the verified journal.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedCommand {
    pub entry: Digest,
    pub principal: PrincipalRef,
    pub command: String,
    pub major: u32,
    pub class: SideEffect,
    /// The parameters as entered.
    pub args: CValue,
    /// The bodies of the entry's events, in order.
    pub events: Vec<CValue>,
}

/// An entry of the range that is no step, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub entry: Digest,
    /// `class`, `program_command` or `branch_command`.
    pub reason: &'static str,
}

/// The result of [`convert`].
#[derive(Debug, Clone, PartialEq)]
pub struct Converted {
    pub program: Program,
    pub steps: Vec<WrittenStep>,
    pub skipped: Vec<Skipped>,
}

/// Why a range has no draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvError {
    /// `bad_range`: the range is not one contiguous piece of the branch's current history.
    BadRange(&'static str),
    /// `command_missing`: the manifest in force has no such command.
    CommandMissing { entry: Digest, command: String },
    /// `range_empty`: no entry of the range is a step.
    RangeEmpty,
    /// `range_too_large`: more steps than a program holds.
    TooLarge,
    /// `bad_entry`: an entry's parameters are no JSON object.
    BadEntry(Digest),
}

impl ConvError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            ConvError::BadRange(_) => "bad_range",
            ConvError::CommandMissing { .. } => "command_missing",
            ConvError::RangeEmpty => "range_empty",
            ConvError::TooLarge => "range_too_large",
            ConvError::BadEntry(_) => "bad_entry",
        }
    }
}

impl fmt::Display for ConvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            ConvError::BadRange(why) => write!(f, "{code}: {why}"),
            ConvError::CommandMissing { entry, command } => write!(f, "{code}: {command} of entry {}", entry.as_str()),
            ConvError::BadEntry(e) => write!(f, "{code}: {}", e.as_str()),
            ConvError::RangeEmpty | ConvError::TooLarge => f.write_str(code),
        }
    }
}

impl std::error::Error for ConvError {}

fn skip_reason(c: &RecordedCommand) -> Option<&'static str> {
    let domain = c.command.split('.').next().unwrap_or_default();
    match (c.class, domain) {
        (SideEffect::W1 | SideEffect::W2, "program" | "script") => Some("program_command"),
        (SideEffect::W1 | SideEffect::W2, "journal") => Some("branch_command"),
        (SideEffect::W1 | SideEffect::W2, _) => None,
        _ => Some("class"),
    }
}

/// The ID of the step converted from `entry` (module docs).
pub fn step_id(program: Uuid7, entry: &Digest) -> Uuid7 {
    let mut bytes = program.as_bytes().to_vec();
    bytes.extend_from_slice(&entry.to_bytes());
    let hash = digest_bytes(&bytes).0;
    let mut rand = [0u8; 10];
    rand.copy_from_slice(&hash[..10]);
    Uuid7::from_parts(program.unix_ms(), rand)
}

/// The result field that names what a command made (module docs).
fn made_field(def: &CommandDef) -> Option<&'static str> {
    let CValue::Obj(schema) = &def.result_schema else { return None };
    let Some(CValue::Obj(props)) = schema.get("properties") else { return None };
    let has =
        |f: &str| matches!(props.get(f), Some(CValue::Obj(p)) if p.get("type").and_then(text_of) == Some("string"));
    if let Some(f) = ["element", "id"].into_iter().find(|f| has(f)) {
        return Some(f);
    }
    let mut named = ["part", "revision", "plan", "run", "stage", "group"].into_iter().filter(|f| has(f));
    named.next().filter(|_| named.next().is_none())
}

/// The ID an entry gave what it made: the `id` of its only event that has one, unless the caller
/// chose it.
fn made_id(c: &RecordedCommand) -> Option<&str> {
    let mut ids = c.events.iter().filter_map(|e| match e {
        CValue::Obj(o) => o.get("id").and_then(text_of),
        _ => None,
    });
    let id = ids.next().filter(|_| ids.next().is_none())?;
    (!mentions(&c.args, id)).then_some(id)
}

/// Whether a string equal to `id` is anywhere in `v`.
fn mentions(v: &CValue, id: &str) -> bool {
    match v {
        CValue::Str(s) => s == id,
        CValue::Arr(xs) => xs.iter().any(|x| mentions(x, id)),
        CValue::Obj(m) => m.values().any(|x| mentions(x, id)),
        _ => false,
    }
}

/// Converts the entries from `from` to `to` of `path`, the commands that lead to the branch's
/// head in order, into the draft `program_id` (module docs).
pub fn convert(
    path: &[RecordedCommand],
    from: &Digest,
    to: &Digest,
    title: Option<&str>,
    program_id: Uuid7,
    manifest: &Manifest,
) -> Result<Converted, ConvError> {
    let at = |d: &Digest| path.iter().position(|c| c.entry == *d);
    const OFF: ConvError = ConvError::BadRange("an entry is not on the branch, or was undone");
    let (first, last) = (at(from).ok_or(OFF)?, at(to).ok_or(OFF)?);
    let range = path.get(first..=last).ok_or(ConvError::BadRange("the range ends before it starts"))?;
    let (mut main, mut steps, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    let mut made: Vec<(Uuid7, Link)> = Vec::new();
    let mut linked = BTreeMap::new();
    for c in range {
        if let Some(reason) = skip_reason(c) {
            skipped.push(Skipped { entry: c.entry, reason });
            continue;
        }
        let key = CommandRef { id: c.command.clone(), major: c.major };
        let def = manifest.commands.get(&key).ok_or_else(|| ConvError::CommandMissing {
            entry: c.entry,
            command: format!("{}@{}", c.command, c.major),
        })?;
        let CValue::Obj(args) = &c.args else { return Err(ConvError::BadEntry(c.entry)) };
        for (step, link) in &made {
            if mentions(&c.args, &link.id) {
                linked.insert(*step, link.clone());
            }
        }
        let id = step_id(program_id, &c.entry);
        if let (Some(field), Some(made_id)) = (made_field(def), made_id(c)) {
            made.push((id, Link { field: field.to_owned(), id: made_id.to_owned() }));
        }
        let args = args.iter().map(|(k, v)| (k.clone(), Arg::Literal(v.clone()))).collect();
        let kind = StepKind::Invoke { command: c.command.clone(), major: c.major, args, bind: None };
        main.push(Step { step_id: id, kind });
        let source = StepSource { entry: c.entry, principal: c.principal.clone() };
        steps.push(WrittenStep { step: id, source: Some(source) });
    }
    if main.is_empty() {
        return Err(ConvError::RangeEmpty);
    }
    if main.len() > MAX_STEPS {
        return Err(ConvError::TooLarge);
    }
    let title = title.map_or_else(|| format!("Recorded program ({} steps)", main.len()), str::to_owned);
    let mut meta = BTreeMap::from([("title".to_owned(), CValue::Str(title))]);
    if !linked.is_empty() {
        meta.insert(RECORDED_ELEMENTS.to_owned(), links_value(&linked));
    }
    let program = Program {
        format_version: FORMAT_VERSION,
        program_id,
        meta,
        params: Vec::new(),
        variants: None,
        variables: Vec::new(),
        subroutines: Vec::new(),
        main,
    };
    Ok(Converted { program, steps, skipped })
}

impl Skipped {
    pub(crate) fn to_value(&self) -> CValue {
        obj([("entry", CValue::Str(self.entry.as_str().to_owned())), ("reason", CValue::Str(self.reason.to_owned()))])
    }
}
