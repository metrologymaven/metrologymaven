//! The commands `program.edit_*@1` (W1 on drafts) and `program.show@1` (R0) of `AUTO.PROG.EDIT`.
//!
//! The edits themselves and the views are pure functions of `fid_program::edit`. Here are their
//! definitions, the rules every edit shares (only an open draft, only from the digest the caller
//! saw, new step IDs from the project's ID source) and who counts as the author of what.
//!
//! **Authorship.** The caller authored every step the edit added or changed ([`written`]). A person
//! vouches only for what they said themselves: a step nobody had adopted stays unadopted when the
//! edit was about another one and changed this one only along with it, as a loop changes with a step
//! inside it and a renamed variable changes every step that reads it. Moving a step changes the
//! order of the program and not the step.
//!
//! The program itself is authored like a step: its header and the order of its steps
//! ([`step_contents`]). So a changed default, variant, variable or link, a moved step and a deleted
//! one all need a person before a release, and `program.show@1` names their author.

use crate::adopt::{is_person, step_contents, ProvenanceStore, Target};
use crate::bus::{detail, invariant, schema, stored, Call, Draft, Reply};
use crate::draft::{text_of, WrittenStep};
use fid_bus::error::{BusError, InternalReason, NotFoundReason, PreconditionReason, ValidationReason};
use fid_canon::CValue;
use fid_program::edit::changes::{changes, Change, MAX_CHANGES};
use fid_program::edit::views::{command_view, page, summary_view, Block, Facts, Row, Tag};
use fid_program::edit::{self, EditError, Edited, Position, Wrapper};
use fid_program::{Program, Step, StepKind, Uuid7};
use std::collections::BTreeMap;

const EDITED: &str = r#""changed":{"type":"array","items":ID},"diagnostics":{"type":"array","items":{"type":"object"}},"digest":DIGEST,"new_ids":{"type":"array","items":ID}"#;

/// The definitions' texts.
pub(crate) fn rows() -> [Draft; 8] {
    let edit = |id, title, description, params, required| Draft {
        id,
        title,
        description,
        params,
        required,
        result: EDITED,
        fs_effect: "none",
        web_note: "",
        writes: true,
    };
    [
        edit(
            "program.edit_insert_steps",
            "Insert program steps",
            "Inserts new steps into a draft program at a place written <block>:<index> or <block>:end, where a block is main, sub/<name>, <step>/body, <step>/branch<n> or <step>/else. Returns the new step identifiers and the diagnostics of the edited draft, which do not block the edit.",
            r#""at":{"type":"string","minLength":1,"maxLength":256,"description":"Where the first new step goes, for example main:0 or main:end."},"expected_digest":SEEN,"program":PROGRAM,"steps":{"type":"array","minItems":1,"maxItems":10000,"items":{"type":"object"},"description":"Steps in the stored form, without step_id at any nesting."}"#,
            r#""at","expected_digest","program","steps""#,
        ),
        edit(
            "program.edit_delete_steps",
            "Delete program steps",
            "Deletes steps of a draft program, each with the steps inside it.",
            r#""expected_digest":SEEN,"program":PROGRAM,"steps":STEPS"#,
            r#""expected_digest","program","steps""#,
        ),
        edit(
            "program.edit_move_steps",
            "Move program steps",
            "Moves steps of a draft program, in the order listed, to a place written <block>:<index> or <block>:end. The index counts the steps of the block without the moved ones. The steps keep their identifiers.",
            r#""expected_digest":SEEN,"program":PROGRAM,"steps":STEPS,"to":{"type":"string","minLength":1,"maxLength":256,"description":"Where the steps go, for example main:0 or main:end."}"#,
            r#""expected_digest","program","steps","to""#,
        ),
        edit(
            "program.edit_update_step",
            "Update program step",
            "Replaces fields of one step of a draft program. A null removes a field. Steps inside a replaced body keep their identifiers, and none may be left out.",
            r#""expected_digest":SEEN,"patch":{"type":"object","minProperties":1,"description":"The fields to replace, in the stored form of a step."},"program":PROGRAM,"step":STEP"#,
            r#""expected_digest","patch","program","step""#,
        ),
        edit(
            "program.edit_wrap_steps",
            "Wrap program steps",
            "Puts a contiguous run of steps of a draft program into a new loop, with its largest number of iterations, or into an if with a condition.",
            r#""expected_digest":SEEN,"program":PROGRAM,"steps":STEPS,"wrapper":{"type":"object","description":"A loop or if step in the stored form, without step_id and body."}"#,
            r#""expected_digest","program","steps","wrapper""#,
        ),
        edit(
            "program.edit_extract_subroutine",
            "Extract program subroutine",
            "Moves a contiguous run of steps of a draft program into a new subroutine and calls it in their place. The variables the run reads become parameters; one variable it declares may be read after it and becomes the return value.",
            r#""expected_digest":SEEN,"name":{"type":"string","minLength":1,"maxLength":64,"description":"The name of the new subroutine."},"program":PROGRAM,"steps":STEPS"#,
            r#""expected_digest","name","program","steps""#,
        ),
        edit(
            "program.edit_rename_variable",
            "Rename program variable",
            "Renames a variable of a draft program everywhere it is visible: the one a step binds or a loop counts with, or without declaration_step a variable of the program.",
            r#""declaration_step":{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The step that binds the variable or the loop that counts with it. Without it, a variable of the program is meant."},"expected_digest":SEEN,"new":{"type":"string","minLength":1,"maxLength":64,"description":"The new name."},"old":{"type":"string","minLength":1,"maxLength":64,"description":"The name the variable has now."},"program":PROGRAM"#,
            r#""expected_digest","new","old","program""#,
        ),
        Draft {
            id: "program.show",
            title: "Show program",
            description: "Shows the open draft of a program, else its newest version, as one row per step or as a summary of blocks of steps, with diagnostics and with who wrote what nobody has adopted. At most 500 items a page.",
            params: r#""cursor":{"type":"string","minLength":1,"maxLength":128,"description":"The next of the page before. Leave it out for the first page."},"program":PROGRAM,"view":{"enum":["command","summary"],"default":"command","description":"command shows a row for each step, summary shows blocks of steps."}"#,
            required: r#""program""#,
            result: r#""items":{"type":"array","maxItems":500,"items":{"type":"object"}},"next":{"type":["string","null"]},"program_digest":DIGEST,"program_id":ID,"provenance":{"type":["object","null"],"description":"Who wrote the program's header and step order, while nobody has adopted them."},"unadopted":{"type":"object","additionalProperties":false,"required":["changes","changes_total","steps","steps_total"],"properties":{"changes":{"type":"array","maxItems":500,"items":{"type":"object"},"description":"What the header and the step order have that no person wrote or adopted, against the last state a person did."},"changes_total":{"type":"integer","minimum":0},"steps":{"type":"array","maxItems":500,"items":ID,"description":"The steps nobody has adopted."},"steps_total":{"type":"integer","minimum":0}}},"state":{"enum":["draft","registered","released","deprecated"]},"view":{"enum":["command","summary"]}"#,
            fs_effect: "none",
            web_note: "",
            writes: false,
        },
    ]
}

/// The handler of the command `id`, if it is one of this module.
pub(crate) fn handler(id: &str) -> Option<fn(&Call<'_>) -> Reply> {
    match id {
        "program.show" => Some(run_show),
        id if id.starts_with("program.edit_") => Some(run_edit),
        _ => None,
    }
}

fn from_edit(e: &EditError) -> BusError {
    let d = detail(e);
    match e {
        EditError::Invalid(_) => BusError::Validation(ValidationReason::Schema, d),
        EditError::BadPosition(_) => BusError::Validation(ValidationReason::BadRange, d),
        EditError::UnknownStep(_) => BusError::NotFound(NotFoundReason::UnknownEntity, d),
        EditError::NotContiguous
        | EditError::JumpCrossesBoundary(_)
        | EditError::MultipleOutputs(_)
        | EditError::NameConflict(_) => BusError::Precondition(PreconditionReason::False, d),
        EditError::Ids(_) => BusError::Internal(InternalReason::HandlerFailed, d),
    }
}

// ------------------------------------------------------------------ authorship

/// What a step is without the steps inside it.
fn own(kind: &StepKind) -> StepKind {
    let mut k = kind.clone();
    match &mut k {
        StepKind::If { branches, else_body } => {
            branches.iter_mut().for_each(|b| b.body.clear());
            else_body.clear();
        }
        StepKind::Loop { body, .. } => body.clear(),
        _ => {}
    }
    k
}

/// Every step that holds steps, without them.
fn containers(p: &Program) -> BTreeMap<Uuid7, StepKind> {
    fn walk(steps: &[Step], out: &mut BTreeMap<Uuid7, StepKind>) {
        for s in steps {
            match &s.kind {
                StepKind::If { branches, else_body } => {
                    branches.iter().for_each(|b| walk(&b.body, out));
                    walk(else_body, out);
                }
                StepKind::Loop { body, .. } => walk(body, out),
                _ => continue,
            }
            out.insert(s.step_id, own(&s.kind));
        }
    }
    let mut out = BTreeMap::new();
    walk(&p.main, &mut out);
    p.subroutines.iter().for_each(|s| walk(&s.body, &mut out));
    out
}

/// The steps of `after` that the caller who made it from `before` wrote (module docs). `about` are
/// the steps the caller gave new content; `None`: the whole document is the caller's.
pub(crate) fn written(
    before: Option<&Program>,
    after: &Program,
    about: Option<&[Uuid7]>,
    provenance: &ProvenanceStore,
    person: bool,
) -> Result<Vec<WrittenStep>, BusError> {
    let contents = |p: &Program| step_contents(p).ok_or_else(|| invariant("the steps have no digests"));
    let was = before.map(contents).transpose()?.unwrap_or_default();
    let now = contents(after)?;
    let (own_was, own_now) = (before.map(containers).unwrap_or_default(), containers(after));
    let program = after.program_id;
    let wrote = |s: &Uuid7| {
        let Some(old) = was.get(s) else { return true };
        if now.get(s) == Some(old) {
            return false;
        }
        // Neither does a person's edit vouch for the rest of a header a script wrote.
        let along = person && (*s == program || about.is_some_and(|a| !a.contains(s)));
        let only_inside = own_now.get(s).is_some_and(|k| own_was.get(s) == Some(k)) || along;
        !(only_inside && provenance.is_unadopted(&Target::Step { program, step: *s }, old))
    };
    Ok(std::iter::once(program)
        .chain(after.step_ids())
        .filter(wrote)
        .map(|step| WrittenStep { step, source: None })
        .collect())
}

/// Who wrote each unadopted step of `p`.
fn tags(p: &Program, provenance: &ProvenanceStore) -> BTreeMap<Uuid7, Tag> {
    let mut last = BTreeMap::new();
    for a in provenance.authorships() {
        match a.target {
            Target::Step { program, step } if program == p.program_id => last.insert(step, a),
            _ => None,
        };
    }
    let tag = |s: &Uuid7| match last.get(s) {
        Some(a) if !is_person(a.principal_kind) => {
            Tag { kind: a.principal_kind.as_str().to_owned(), id: Some(a.principal_id.clone()) }
        }
        // Nothing says who wrote what the step is now.
        _ => Tag { kind: "unknown".to_owned(), id: None },
    };
    provenance.unadopted_steps(p).into_iter().map(|s| (s, tag(&s))).collect()
}

// ------------------------------------------------------------------ handlers

fn param<'a>(c: &'a Call<'_>, key: &str) -> Option<&'a CValue> {
    match c.params {
        CValue::Obj(o) => o.get(key),
        _ => None,
    }
}

fn step(text: &str) -> Result<Uuid7, BusError> {
    Uuid7::parse(text).ok_or_else(|| schema(&"a step is named by its ID"))
}

fn steps(c: &Call<'_>) -> Result<Vec<Uuid7>, BusError> {
    let Some(CValue::Arr(items)) = param(c, "steps") else { return Err(schema(&"steps is a list")) };
    items.iter().map(|v| step(text_of(v).unwrap_or_default())).collect()
}

fn position(c: &Call<'_>, key: &str) -> Result<Position, BusError> {
    Position::parse(c.need(key)?).map_err(|e| from_edit(&e))
}

fn run_edit(c: &Call<'_>) -> Reply {
    let state = c.state()?;
    let (draft, before) = c.open_draft(&state)?;
    let mut ids = || c.host.new_id().map_err(|e| e.detail().as_untrusted_str().to_owned());
    let mut about = Vec::new();
    let edited = match c.def.id.as_str() {
        "program.edit_insert_steps" => {
            let Some(CValue::Arr(new)) = param(c, "steps") else { return Err(schema(&"steps is a list")) };
            edit::insert_steps(draft, &position(c, "at")?, new.clone(), &mut ids)
        }
        "program.edit_delete_steps" => edit::delete_steps(draft, &steps(c)?),
        "program.edit_move_steps" => edit::move_steps(draft, &steps(c)?, &position(c, "to")?),
        "program.edit_update_step" => {
            let patch = param(c, "patch").cloned().unwrap_or(CValue::Null);
            about.push(step(c.need("step")?)?);
            edit::update_step(draft, step(c.need("step")?)?, patch, &mut ids)
        }
        "program.edit_wrap_steps" => {
            let run = steps(c)?;
            Wrapper::from_value(param(c, "wrapper").unwrap_or(&CValue::Null))
                .and_then(|w| edit::wrap_steps(draft, &run, w, &mut ids))
        }
        "program.edit_extract_subroutine" => {
            let (manifest, catalogue) = (c.manifest()?, c.host.manifest().catalogue());
            edit::extract_subroutine(draft, &steps(c)?, c.need("name")?, &manifest, catalogue, &mut ids)
        }
        "program.edit_rename_variable" => {
            let declared_by = c.text("declaration_step").map(step).transpose()?;
            edit::rename_variable(draft, declared_by, c.need("old")?, c.need("new")?)
        }
        other => return Err(invariant(&format!("no edit {other}"))),
    };
    let Edited { program, changed, new_ids } = edited.map_err(|e| from_edit(&e))?;
    let bytes = program.to_canonical().map_err(|e| schema(&e))?;
    let check = c.check(&bytes)?;
    let wrote = written(Some(draft), &program, Some(&about), state.provenance(), c.is_person())?;
    let (event, _) = c.written(program, Some(before), wrote)?;
    let list = |ids: &[Uuid7]| CValue::Arr(ids.iter().map(|i| CValue::Str(i.to_string())).collect());
    let result = crate::draft::obj([
        ("changed", list(&changed)),
        ("diagnostics", CValue::Arr(check.diagnostics.iter().map(|d| d.to_value()).collect())),
        ("digest", CValue::Str(check.program_digest.as_str().to_owned())),
        ("new_ids", list(&new_ids)),
    ]);
    Ok((vec![event], Some(result)))
}

fn run_show(c: &Call<'_>) -> Reply {
    let (id, state) = (c.program()?, c.state()?);
    let (bytes, life) = stored(&state, id)?;
    let program = Program::parse(&bytes).map_err(|e| invariant(&e.to_string()))?;
    let check = c.check(&bytes)?;
    let (manifest, unadopted) = (c.manifest()?, tags(&program, state.provenance()));
    let facts = Facts { manifest: &manifest, check: &check, unadopted: &unadopted };
    let view = c.text("view").unwrap_or("command");
    let items: Vec<CValue> = match view {
        "summary" => summary_view(&program, &facts).iter().map(Block::to_value).collect(),
        _ => command_view(&program, &facts).iter().map(Row::to_value).collect(),
    };
    let digest = check.program_digest.as_str();
    let short = digest.trim_start_matches("sha256:").get(..16).unwrap_or_default();
    let (start, end, next) = page(items.len(), &format!("{view}-{short}"), c.text("cursor")).ok_or_else(|| {
        BusError::Validation(
            ValidationReason::BadRange,
            detail(&"bad_cursor: not a cursor of this view of the program"),
        )
    })?;
    let changed = if unadopted.contains_key(&id) { changes(state.vouched(&id), &program) } else { Vec::new() };
    let steps: Vec<CValue> = program
        .step_ids()
        .into_iter()
        .filter(|s| unadopted.contains_key(s))
        .map(|s| CValue::Str(s.to_string()))
        .collect();
    let count = |n: usize| CValue::Num(n as f64);
    let review = crate::draft::obj([
        ("changes_total", count(changed.len())),
        ("changes", CValue::Arr(changed.iter().take(MAX_CHANGES).map(Change::to_value).collect())),
        ("steps_total", count(steps.len())),
        ("steps", CValue::Arr(steps.into_iter().take(MAX_CHANGES).collect())),
    ]);
    let result = crate::draft::obj([
        ("items", CValue::Arr(items.into_iter().take(end).skip(start).collect())),
        ("next", next.map_or(CValue::Null, CValue::Str)),
        ("program_digest", CValue::Str(digest.to_owned())),
        ("program_id", CValue::Str(id.to_string())),
        ("provenance", unadopted.get(&id).map_or(CValue::Null, Tag::to_value)),
        ("unadopted", review),
        ("state", CValue::Str(life.as_str().to_owned())),
        ("view", CValue::Str(view.to_owned())),
    ]);
    Ok((Vec::new(), Some(result)))
}
