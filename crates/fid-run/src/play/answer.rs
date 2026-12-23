//! `program.answer_step@1`: an operator's answer as an entry of the run's branch (spec node
//! `AUTO.RUN.PLAY.ANSWER`).
//!
//! Whoever runs the program answers, an agent too (decision D-072). The entry names who did, so nobody
//! takes a reading that an agent entered for one that a person read off.
//!
//! The process that runs the program issues it, on the run's branch, while the interpreter waits at
//! the step ([`OperatorStep::submit`]). The interpreter decides whether it waits at that step and
//! takes one answer; the handler decides what the journal can tell: the run is pending and the
//! caller's own, the step is an operator step of its program, no answer to it is there yet, and the
//! descriptor accepts the answer. The event `OperatorAnswered` is the parameters as sent, so a
//! number stays the text the operator wrote.

use crate::bus::{bytes_of, invariant, runs_at, schema, text, RunProject};
use crate::exec::branch::{RunBus, RunTarget};
use crate::exec::retarget::StepKey;
use crate::record::Outcome;
use fid_bus::error::ValidationReason;
use fid_bus::error::{BusError, ConflictReason, Detail, NotFoundReason, PolicyReason, PreconditionReason};
use fid_bus::handler::{CancelToken, Event, EventType, Handler, HandlerCtx, HandlerError, StateView, ValidParams};
use fid_bus::Invocation;
use fid_canon::{parse, CValue};
use fid_program::interp::{OperatorInputError, RunHandle, RunInput, RunJournal};
use fid_program::{validate, FieldError, OperatorDescriptor, Program, Step, StepKind, Uuid7};
use fid_program_rec::bus::state_at;
use fid_registry::{CommandDef, DefError};
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::sync::Arc;

/// `program.answer_step@1`.
pub const ANSWER_STEP: &str = "program.answer_step@1";
/// Its event.
pub const OPERATOR_ANSWERED: &str = "OperatorAnswered";

const DEF: &str = r#"{
 "id":"program.answer_step","major":1,"title":"Answer program step",
 "description":"Answers the operator step a program run waits at. The process that runs the program issues it on the run's branch, under the operator; a refused answer names every field that is wrong and leaves the run waiting.",
 "params_schema":{"type":"object","additionalProperties":false,"required":["answer","iteration_path","run","step_id"],"properties":{
  "answer":{"type":"object","description":"The answers by field name; a number is given as its decimal text, a quantity as {unit, value}."},
  "iteration_path":{"type":"array","maxItems":64,"items":{"type":"integer","minimum":0},"description":"In which pass of the loops around it the step waits: the count of each loop, the outermost first. An empty list outside loops."},
  "run":{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The run that waits, by its run_id."},
  "step_id":{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The operator step that is answered."}},
  "examples":[{"answer":{"gap":{"unit":"mm","value":"20.0"}},"iteration_path":[],"run":"0193a5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b","step_id":"0193a5b0-1c2d-7e3f-8a4b-0123456789ab"}]},
 "result_schema":{"type":"object","additionalProperties":false,"required":["run","step_id"],"properties":{"going":{GOING},"result":{ENDED},"run":{"type":"string"},"step_id":{"type":"string"}}},
 "side_effect":"W2","mcp_projection":"exposed","determinism":"D0","idempotency":"none","fs_effect":"none","does":["read_files","write_files"],"undo":"not_undoable",
 "preconditions":[],"effects":["OperatorAnswered"],"algorithms":[],"exposure":["cli","mcp","gui"],
 "lifecycle":{"state":"active","since":"2026-12-22"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

pub(crate) fn command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_value(parse(crate::play::going::filled(DEF).as_bytes()).unwrap_or(CValue::Null))
}

/// One line naming every field that is wrong and why (codes only: a field name is untrusted text,
/// so it is shown escaped).
pub fn field_errors(errors: &[FieldError]) -> String {
    let one = |e: &FieldError| match &e.field {
        Some(f) => format!("{f:?} {}", e.code()),
        None => e.code().to_owned(),
    };
    errors.iter().map(one).collect::<Vec<_>>().join(", ")
}

// ------------------------------------------------------------------ the process's side

/// The operator step a run waits at.
pub struct OperatorStep<'a> {
    pub(crate) run: &'a mut RunHandle,
    pub(crate) key: &'a StepKey,
    pub(crate) bus: &'a dyn RunBus,
    pub(crate) target: &'a RunTarget,
    pub(crate) elements: &'a mut crate::exec::cmd::Own,
    pub(crate) cancel: &'a CancelToken,
}

/// Commits a run input as `program.answer_step@1`.
struct Entries<'a> {
    bus: &'a dyn RunBus,
    target: &'a RunTarget,
}

impl RunJournal for Entries<'_> {
    fn append_run_input(&mut self, input: &RunInput) -> Result<String, String> {
        let command = CommandId::parse(ANSWER_STEP).map_err(|_| "command id")?;
        let path = input.step.iteration_path.iter().map(|n| CValue::Num(f64::from(*n))).collect();
        let params = BTreeMap::from([
            ("answer".to_owned(), input.answer.clone()),
            ("iteration_path".to_owned(), CValue::Arr(path)),
            ("run".to_owned(), CValue::Str(input.run_id.to_string())),
            ("step_id".to_owned(), CValue::Str(input.step.step_id.to_string())),
        ]);
        let entry = self.target.answer(self.bus, &Invocation::new(command, CValue::Obj(params)));
        entry.map(|h| h.to_string()).map_err(|e| e.to_string())
    }
}

impl OperatorStep<'_> {
    /// The step, with its place in the loops around it.
    pub fn key(&self) -> &StepKey {
        self.key
    }

    /// What the step asks.
    pub fn descriptor(&self) -> Option<&OperatorDescriptor> {
        self.run.waiting().map(|(_, d)| d)
    }

    /// Whether the run was cancelled. A host that waits here for a person looks at this now and then, and
    /// returns `true` without an answer once it is set.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Hands in an answer: field name to value, a number as its text. An answer the descriptor
    /// refuses comes back with every field error, and nothing is journaled. An accepted one is
    /// journaled first and then bound, and the run goes on.
    pub fn submit(&mut self, answer: &CValue) -> Result<(), OperatorInputError> {
        let descriptor = self.descriptor().ok_or(OperatorInputError::NotWaiting)?;
        let valid = validate(descriptor, answer).map_err(OperatorInputError::AnswerInvalid)?;
        let mut entries = Entries { bus: self.bus, target: self.target };
        let who = self.target.principal().reference();
        self.run.submit_operator_input(self.key, &valid, &who, &mut entries)?;
        self.elements.answered(self.key.step_id, answer);
        Ok(())
    }
}

// ------------------------------------------------------------------ the handler

pub(crate) struct Answer(pub(crate) Arc<dyn RunProject>);

fn find(steps: &[Step], id: Uuid7) -> Option<&Step> {
    steps.iter().find_map(|s| match &s.kind {
        _ if s.step_id == id => Some(s),
        StepKind::Loop { body, .. } => find(body, id),
        StepKind::If { branches, else_body } => {
            branches.iter().find_map(|b| find(&b.body, id)).or_else(|| find(else_body, id))
        }
        _ => None,
    })
}

impl Answer {
    fn answer(&self, view: &dyn StateView, params: &CValue, ctx: &HandlerCtx) -> Result<(Event, CValue), BusError> {
        let project = self.0.as_ref();
        let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
        let id = |k: &str| text(o.get(k)).and_then(Uuid7::parse).ok_or_else(|| schema(&format!("{k} is no ID")));
        let (run, step) = (id("run")?, id("step_id")?);
        let not_waiting = |what: &str| {
            BusError::Precondition(PreconditionReason::False, Detail::new(&format!("not_waiting: {what}")))
        };
        if project.branch() != crate::record::run_branch(run) {
            return Err(not_waiting("an answer is given in the process that runs the program"));
        }
        let record = runs_at(project, view, run)?.ok_or_else(|| not_waiting("the run is not started"))?;
        if record.outcome() != Outcome::Pending {
            return Err(not_waiting("the run has ended"));
        }
        if *record.principal() != ctx.principal().reference() {
            return Err(BusError::Policy(PolicyReason::NotJobOwner, Detail::new("the run is another principal's")));
        }
        let state = state_at(project, view)?;
        let (program_id, digest) = (record.program_id(), record.program_digest());
        let program = match state.draft(&program_id).filter(|p| p.digest().ok() == Some(digest)) {
            Some(p) => p.clone(),
            None => bytes_of(&state, program_id, &digest)
                .and_then(|b| Program::parse(b).ok())
                .ok_or_else(|| invariant("the run's program version is gone"))?,
        };
        let bodies = std::iter::once(&program.main).chain(program.subroutines.iter().map(|s| &s.body));
        let Some(Step { kind: StepKind::Operator { descriptor }, .. }) = bodies.into_iter().find_map(|b| find(b, step))
        else {
            let what = Detail::new("unknown_step: the program has no such operator step");
            return Err(BusError::NotFound(NotFoundReason::UnknownEntity, what));
        };
        let descriptor = OperatorDescriptor::from_object(descriptor, project.manifest().catalogue())
            .map_err(|_| invariant("the step's descriptor does not read"))?;
        let answer = o.get("answer").unwrap_or(&CValue::Null);
        if let Err(errors) = validate(&descriptor, answer) {
            let what = format!("answer_invalid: {}", field_errors(&errors));
            return Err(BusError::Validation(ValidationReason::Schema, Detail::new(&what)));
        }
        let same = |e: &Event| {
            let CValue::Obj(b) = e.body() else { return false };
            ["iteration_path", "run", "step_id"].iter().all(|k| b.get(*k) == o.get(*k))
        };
        let answered = |e: &Event| e.type_id().as_str() == OPERATOR_ANSWERED && same(e);
        if view.project_events().iter().any(|(_, e)| answered(e)) {
            return Err(BusError::Conflict(ConflictReason::IdCollision, Detail::new("not_waiting: answered already")));
        }
        let result = ["run", "step_id"].iter().filter_map(|k| Some(((*k).to_owned(), o.get(*k)?.clone()))).collect();
        Ok((Event::new(EventType::new(OPERATOR_ANSWERED)?, params.clone()), CValue::Obj(result)))
    }
}

impl Handler for Answer {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(view, p.value(), ctx).map(|(e, _)| vec![e]).map_err(HandlerError::Refused)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.answer(view, p.value(), ctx).map(|(e, r)| (vec![e], Some(r))).map_err(HandlerError::Refused)
    }
}
