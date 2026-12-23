//! What a caller hears of a run that has not ended (spec node `AUTO.RUN.PLAY.STATE`, decision D-072).
//!
//! A run may take longer than a caller waits for one answer, and it may ask something in between. A
//! host that carries out a run beside its session then answers before the end, with the member
//! `going`: how far the run is, and the question it waits with. The result of the command that
//! started the run follows with the last answer.
//!
//! [`CANCEL_RUN`] ends such a run. The host answers it itself; where no run is going on, its handler
//! refuses.

use crate::bus::invariant;
use crate::exec::retarget::StepKey;
use crate::play::live::{RunInfo, StepNow};
use crate::record::RunRecord;
use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::{parse, CValue};
use fid_program::OperatorDescriptor;
use fid_registry::{CommandDef, DefError};
use fid_types::PrincipalKind;
use std::collections::BTreeMap;

/// `program.cancel_run@1`.
pub const CANCEL_RUN: &str = "program.cancel_run@1";

/// The JSON Schema of [`going`].
pub(crate) const GOING: &str = r#"{"type":["object","null"],"additionalProperties":false,"required":["next","question","row","run_id","step","steps","title"],"description":"Only while the run has not ended: how far it is, and what it asks.","properties":{
  "next":{"x-untrusted":false,"type":"string","description":"What to do now."},
  "question":{"type":["object","null"],"additionalProperties":false,"required":["fields","image","iteration_path","prompt","step_id","warning"],"description":"What the run asks before it goes on.","properties":{
   "fields":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["name","required","type"],"properties":{
    "choices":{"type":"array","items":{"type":"string"}},"default":{},"kind":{"x-untrusted":false,"type":"string","description":"The kind of quantity."},"label":{"type":"string"},"max":{"x-untrusted":false,"type":"string"},"max_length":{"type":"integer"},"min":{"x-untrusted":false,"type":"string"},"name":{"type":"string"},"required":{"type":"boolean"},"type":{"x-untrusted":false,"type":"string"},"unit":{"x-untrusted":false,"type":"string","description":"The unit in which a quantity is given, and min and max are."}}}},
   "image":{"type":["string","null"],"description":"A picture that shows what is meant, as a handle."},
   "iteration_path":{"type":"array","items":{"type":"integer"}},"prompt":{"type":"string"},"step_id":{"x-untrusted":false,"type":"string"},
   "warning":{"type":["string","null"],"description":"What can hurt somebody at this step."}}},
  "row":{"type":["integer","null"],"description":"The row of the batch that runs, from 1."},
  "run_id":{"x-untrusted":false,"type":"string"},
  "step":{"type":["integer","null"],"description":"The place of the step that runs, from 1."},"steps":{"type":"integer","description":"How many steps the program has. A loop repeats some, a condition leaves some out."},
  "title":{"x-untrusted":false,"type":["string","null"]}}}"#;

/// The JSON Schema of the member `result` of a command that carries a run on to its end.
pub(crate) const ENDED: &str = r#"{"type":["object","null"],"description":"Once the run or batch has ended: the result of the command that started it."}"#;

const DEF: &str = r#"{
 "id":"program.cancel_run","major":1,"title":"Cancel run",
 "description":"Ends the program run that is going on in this session, before its next step. What it did stays on its branch, with the outcome cancelled. A batch ends with it and can be resumed.",
 "params_schema":{"type":"object","additionalProperties":false,"required":["run"],"properties":{
  "run":{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The run, by its run_id."}},
  "examples":[{"run":"0193a5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b"}]},
 "result_schema":{"type":"object","additionalProperties":false,"required":["run"],"properties":{"going":{GOING},"result":{ENDED},"run":{"type":"string"}}},
 "side_effect":"W2","mcp_projection":"exposed","determinism":"N","idempotency":"none","fs_effect":"none","undo":"not_undoable",
 "preconditions":[],"effects":[],"algorithms":[],"exposure":["cli","gui","mcp"],
 "lifecycle":{"state":"active","since":"2026-12-23"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

/// `def` with the schemas of this module in their places.
pub(crate) fn filled(def: &str) -> String {
    def.replace("{GOING}", GOING).replace("{ENDED}", ENDED)
}

pub(crate) fn command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_value(parse(filled(DEF).as_bytes()).unwrap_or(CValue::Null))
}

fn s(text: &str) -> CValue {
    CValue::Str(text.to_owned())
}

fn obj<'a>(pairs: impl IntoIterator<Item = (&'a str, CValue)>) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
}

/// What the step `key` asks, with the unit and the limits of each field.
pub fn question(key: &StepKey, asked: &OperatorDescriptor) -> CValue {
    let field = |f: &fid_program::Field| {
        let rules = &f.rules;
        let mut out = vec![
            ("name", s(&f.name)),
            ("required", CValue::Bool(rules.required && f.default.is_none())),
            ("type", s(f.response.as_str())),
        ];
        out.extend(f.label.as_ref().map(|t| ("label", s(t.as_str()))));
        out.extend(f.quantity.iter().flat_map(|(kind, unit)| [("kind", s(kind)), ("unit", s(unit))]));
        out.extend(rules.min.as_ref().map(|d| ("min", s(d.authored()))));
        out.extend(rules.max.as_ref().map(|d| ("max", s(d.authored()))));
        out.extend(rules.max_length.map(|n| ("max_length", CValue::Num(n as f64))));
        if !rules.choices.is_empty() {
            out.push(("choices", CValue::Arr(rules.choices.iter().map(|c| s(c)).collect())));
        }
        out.extend(f.default.as_ref().map(|d| ("default", d.to_value())));
        obj(out)
    };
    obj([
        ("fields", CValue::Arr(asked.fields.iter().map(field).collect())),
        ("image", asked.image.as_deref().map_or(CValue::Null, s)),
        ("iteration_path", CValue::Arr(key.iteration_path.iter().map(|n| CValue::Num(f64::from(*n))).collect())),
        ("prompt", s(asked.prompt.as_str())),
        ("step_id", s(&key.step_id.to_string())),
        ("warning", asked.warning.as_ref().map_or(CValue::Null, |t| s(t.as_str()))),
    ])
}

/// The member `going` of an answer about `run`, which is at `step` and waits with `question` if there is one.
pub fn going(run: &RunInfo, step: Option<&StepNow>, question: Option<&CValue>) -> CValue {
    let next = match question {
        Some(_) => {
            "The run waits for an answer: send program.answer_step with run, step_id, iteration_path and answer. Give \
             only what somebody has read off or seen, and ask the person at the part if you cannot know it. The report \
             says that you entered it. program.cancel_run ends the run instead."
        }
        None => {
            "The run goes on by itself. program.get_run_state says how far it is and gives its result; \
             program.cancel_run ends it. This session takes no other command until it has ended."
        }
    };
    let at = step.and_then(|now| run.steps.iter().find(|s| s.index == now.index));
    obj([
        ("next", s(next)),
        ("question", question.cloned().unwrap_or(CValue::Null)),
        ("row", run.batch.map_or(CValue::Null, |b| CValue::Num(b.row as f64))),
        ("run_id", s(&run.run_id.to_string())),
        ("step", at.map_or(CValue::Null, |s| CValue::Num(s.index as f64))),
        ("steps", CValue::Num(run.steps.len() as f64)),
        ("title", at.map_or(CValue::Null, |p| s(&p.title))),
    ])
}

/// The answer of `program.get_run_state@1` about a `run` that is going on in this session.
pub fn state_of(run: &RunInfo, step: Option<&StepNow>, question: Option<&CValue>) -> CValue {
    let text = |t: Option<&str>| t.map_or(CValue::Null, s);
    let batch = run.batch.map(|b| {
        let n = |n: usize| CValue::Num(n as f64);
        obj([("batch_id", s(&b.batch_id.to_string())), ("count", n(b.count)), ("row", n(b.row))])
    });
    obj([
        ("advice", CValue::Null),
        ("batch", batch.unwrap_or(CValue::Null)),
        ("can_resume", CValue::Bool(false)),
        ("failed_step", CValue::Null),
        ("going", going(run, step, question)),
        ("last_committed", CValue::Null),
        ("program_digest", s(run.program_digest.as_str())),
        ("program_id", s(&run.program_id.to_string())),
        ("program_version", run.program_version.map_or(CValue::Null, |v| CValue::Num(f64::from(v)))),
        ("reason", CValue::Null),
        ("run_id", s(&run.run_id.to_string())),
        ("serial", text(run.serial.as_deref())),
        ("stage", s(&run.stage)),
        ("state", s("running")),
        ("trial", CValue::Bool(run.trial)),
        ("variant", text(run.variant.as_deref())),
        ("warnings", CValue::Arr(Vec::new())),
        ("why", CValue::Null),
    ])
}

/// Where the results of `run` are, and how they get into `main`.
pub fn whereabouts(run: &RunRecord) -> String {
    let branch = crate::record::run_branch(run.run_id());
    let agent = run.principal().kind == PrincipalKind::Agent;
    if agent {
        format!(
            "The results are on the branch {branch}, which starts from the branch of the agent. main is unchanged. \
             journal.promote_protected_branch takes them into main, with what the agent did before on its own branch, \
             as long as main has not changed since; journal.promote_branch does it if main is not protected. It is \
             protected once something has been released."
        )
    } else {
        format!("The results are on the branch {branch}. main holds none of them.")
    }
}

struct NotGoing;

impl Handler for NotGoing {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let what = "not_running: no run is going on in this session. program.get_run_state says how it ended";
        Err(HandlerError::Refused(BusError::Precondition(PreconditionReason::False, Detail::new(what))))
    }
}

pub(crate) fn register(set: &mut HandlerSet) -> Result<(), BusError> {
    set.register(command_def().map_err(|e| invariant(&e.to_string()))?, Box::new(NotGoing))
}
