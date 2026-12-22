//! The journal event of a command that writes a draft program (`AUTO.REC.CONV`,
//! `AUTO.REC.LIFT.PASS`, `AUTO.PROG.EDIT`, the draft import of decision D-080).
//!
//! The event type is the command ID with major. The body is
//!
//! ```text
//! {"after": "sha256:..", "before": "sha256:.." | null, "by": "<principal id>",
//!  "content": "<canonical program>", "program": "<program_id>",
//!  "steps": [{"principal": {"id", "kind"}, "source_entry": "sha256:..", "step_id": ".."}, ..]}
//! ```
//!
//! `content` is the whole draft after the command, so the journal alone rebuilds it; `before` is
//! the digest the command was decided against. `steps` names every step the command wrote, and the
//! program ID when it wrote the header or the order of the steps.
//! `source_entry` and `principal` are present when a step was converted from a journal entry:
//! that entry's principal is then the step's author, else the command's own principal is.

use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::CValue;
use fid_program::{Program, Uuid7};
use fid_types::Digest;
use std::collections::BTreeMap;

/// `program.from_journal@1`.
pub const FROM_JOURNAL: &str = "program.from_journal@1";
/// `program.import_draft@1`.
pub const IMPORT_DRAFT: &str = "program.import_draft@1";
/// `program.lift_parameters@1`.
pub const LIFT_PARAMETERS: &str = "program.lift_parameters@1";
/// `program.lift_value@1`.
pub const LIFT_VALUE: &str = "program.lift_value@1";
/// Every event type of this module: the commands above, the edits of [`crate::edit`] and
/// the end of a recording ([`crate::record`]).
pub const DRAFT_EVENTS: [&str; 12] = [
    FROM_JOURNAL,
    IMPORT_DRAFT,
    LIFT_PARAMETERS,
    "program.edit_delete_steps@1",
    "program.edit_extract_subroutine@1",
    "program.edit_insert_steps@1",
    "program.edit_move_steps@1",
    "program.edit_rename_variable@1",
    "program.edit_update_step@1",
    "program.edit_wrap_steps@1",
    LIFT_VALUE,
    crate::record::RECORD_STOP,
];

/// The journal entry a step was converted from, and who committed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepSource {
    pub entry: Digest,
    pub principal: PrincipalRef,
}

/// One step a command wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenStep {
    pub step: Uuid7,
    pub source: Option<StepSource>,
}

/// A draft written by a command (module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct DraftEvent {
    pub program: Program,
    pub before: Option<Digest>,
    pub after: Digest,
    pub by: String,
    pub steps: Vec<WrittenStep>,
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

pub(crate) fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

impl DraftEvent {
    /// The event of `program`; `None` when it has no canonical form.
    pub fn new(program: Program, before: Option<Digest>, by: &str, steps: Vec<WrittenStep>) -> Option<DraftEvent> {
        let after = program.digest().ok()?;
        Some(DraftEvent { program, before, after, by: by.to_owned(), steps })
    }

    /// The body (module docs); `None` when the program has no canonical form.
    pub fn to_value(&self) -> Option<CValue> {
        let content = String::from_utf8(self.program.to_canonical().ok()?).ok()?;
        let steps = self
            .steps
            .iter()
            .map(|w| {
                let mut o = BTreeMap::from([("step_id".to_owned(), s(&w.step.to_string()))]);
                if let Some(src) = &w.source {
                    o.insert("principal".into(), src.principal.to_value());
                    o.insert("source_entry".into(), s(src.entry.as_str()));
                }
                CValue::Obj(o)
            })
            .collect();
        Some(obj([
            ("after", s(self.after.as_str())),
            ("before", self.before.as_ref().map_or(CValue::Null, |d| s(d.as_str()))),
            ("by", s(&self.by)),
            ("content", s(&content)),
            ("program", s(&self.program.program_id.to_string())),
            ("steps", CValue::Arr(steps)),
        ]))
    }

    /// Reads a body strictly: exactly its keys, a program whose digest is `after` and whose ID is
    /// `program`, and steps of that program.
    pub fn from_value(v: &CValue) -> Result<DraftEvent, &'static str> {
        let CValue::Obj(o) = v else { return Err("not an object") };
        if o.keys().map(String::as_str).ne(["after", "before", "by", "content", "program", "steps"]) {
            return Err("unknown or missing key");
        }
        let text = |k: &str| match o.get(k) {
            Some(CValue::Str(s)) => Ok(s.as_str()),
            _ => Err("mistyped key"),
        };
        let digest = |t: &str| Digest::parse(t).map_err(|_| "bad digest");
        let program = Program::parse(text("content")?.as_bytes()).map_err(|_| "the content is not a program")?;
        let after = digest(text("after")?)?;
        if program.digest().ok() != Some(after) || program.program_id.to_string() != text("program")? {
            return Err("the content is not the program named");
        }
        let before = match o.get("before") {
            Some(CValue::Null) => None,
            Some(CValue::Str(t)) => Some(digest(t)?),
            _ => return Err("mistyped key"),
        };
        let Some(CValue::Arr(items)) = o.get("steps") else { return Err("mistyped key") };
        let ids = std::iter::once(program.program_id).chain(program.step_ids());
        let known: std::collections::BTreeSet<Uuid7> = ids.collect();
        let steps = items.iter().map(read_step).collect::<Result<Vec<_>, _>>()?;
        if steps.iter().any(|w| !known.contains(&w.step)) {
            return Err("a written step is not in the program");
        }
        Ok(DraftEvent { after, before, by: text("by")?.to_owned(), steps, program })
    }
}

fn read_step(v: &CValue) -> Result<WrittenStep, &'static str> {
    const BAD: &str = "bad step";
    let CValue::Obj(o) = v else { return Err(BAD) };
    let Some(step) = o.get("step_id").and_then(text_of).and_then(Uuid7::parse) else { return Err(BAD) };
    let source = match (o.len(), o.get("source_entry").and_then(text_of), o.get("principal")) {
        (1, None, None) => None,
        (3, Some(entry), Some(CValue::Obj(p))) => {
            let (Some(id), Some(kind)) = (p.get("id").and_then(text_of), p.get("kind").and_then(text_of)) else {
                return Err(BAD);
            };
            Some(StepSource {
                entry: Digest::parse(entry).map_err(|_| BAD)?,
                principal: PrincipalRef {
                    kind: PrincipalKind::parse(kind).map_err(|_| BAD)?,
                    id: PrincipalId::new(id).map_err(|_| BAD)?,
                },
            })
        }
        _ => return Err(BAD),
    };
    Ok(WrittenStep { step, source })
}

pub(crate) fn text_of(v: &CValue) -> Option<&str> {
    match v {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}
