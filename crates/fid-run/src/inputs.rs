//! Which elements of a run came from an input (decision D-125, 14).
//!
//! A run on the very part that its program was recorded from makes the values that were there before. Whether such a
//! value was measured now or written into the program does not show in the value, so the run says it: for each
//! element that a step made, the inputs that reached an argument of the step ([`fid_program::given`]). An element
//! that was made from others only has no row; whoever asks follows it to those.
//!
//! A report is made by a step, when the run has no outcome yet. So the host writes the rows so far down before a
//! step that makes one ([`RECORD_INPUTS`]), and all of them with the outcome.

use crate::bus::{run_of, runs_at, schema, RunProject};
use crate::record::Outcome;
use fid_bus::error::{BusError, Detail, NotFoundReason, PolicyReason, PreconditionReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, StateView, ValidParams};
use fid_canon::{parse, CValue};
use fid_program::Uuid7;
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The command of the host, with its version.
pub const RECORD_INPUTS: &str = "project.record_run_inputs@1";
pub const RUN_INPUTS_RECORDED: &str = "RunInputsRecorded";
/// Most rows. A run with more says nothing of them, and is read like one that nobody recorded.
pub const MAX_ROWS: usize = 10_000;

/// The schema of the rows.
pub(crate) const ROWS: &str = r#"{"type":"array","maxItems":10000,"description":"The elements that steps of the run made with a value of an input, sorted by element: a parameter of the program that the run was given, or what an operator entered. An element that is not listed came from the program or from other elements.","items":{"type":"object","additionalProperties":false,"required":["digest","element","input","parameter","step"],"properties":{"digest":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$","description":"Of the file, or of the value."},"element":{"type":"string"},"input":{"type":"string","minLength":1,"maxLength":256,"description":"The parameter of the program, or answer:<step_id>."},"parameter":{"type":"string","minLength":1,"maxLength":256,"description":"The argument of the command that got it."},"step":{"type":"string"}}}}"#;

pub(crate) const DEF: &str = r#"{
 "id":"project.record_run_inputs","major":1,"title":"Record run inputs",
 "description":"Notes on the run's own branch which elements its steps made from its inputs so far and what they calculated with, before a step makes a report. The process that runs the program issues it.",
 "params_schema":{"type":"object","additionalProperties":false,"required":["run"],
  "examples":[{"from_inputs":[],"run":"0193a5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b"}],
  "properties":{"calculated":{CALCULATED},"changed":{"type":"string","minLength":1,"maxLength":500,"description":"What of it is not as in the runs before, in words, for the report."},"from_inputs":{ROWS},"run":{"type":"string","description":"The run, by its run_id."}}},
 "result_schema":{"type":"object","additionalProperties":false,"required":["run"],"properties":{"run":{"type":"string"}}},
 "side_effect":"W2","mcp_projection":"never","determinism":"D0","idempotency":"none","fs_effect":"none","undo":"not_undoable",
 "preconditions":[],"effects":["RunInputsRecorded"],"algorithms":[],"exposure":["cli"],
 "lifecycle":{"state":"active","since":"2026-12-23"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

pub(crate) fn command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_value(
        parse(DEF.replace("{ROWS}", ROWS).replace("{CALCULATED}", crate::recalc::SCHEMA).as_bytes())
            .unwrap_or(CValue::Null),
    )
}

/// An element that a step made with a value of an input.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FromInput {
    /// Also a scan or a mesh, which is not in the tree of elements.
    pub element: String,
    pub step: Uuid7,
    /// The argument of the step's command.
    pub parameter: String,
    /// The parameter of the program, or `answer:<step_id>`.
    pub input: String,
    /// Of the file or the value.
    pub digest: Digest,
}

impl FromInput {
    pub(crate) fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        let members = [
            ("digest", text(self.digest.as_str())),
            ("element", text(&self.element)),
            ("input", text(&self.input)),
            ("parameter", text(&self.parameter)),
            ("step", text(&self.step.to_string())),
        ];
        CValue::Obj(members.map(|(k, v)| (k.to_owned(), v)).into())
    }

    fn read(v: &CValue) -> Option<FromInput> {
        let CValue::Obj(o) = v else { return None };
        let text = |k: &str| if let Some(CValue::Str(s)) = o.get(k) { Some(s.clone()) } else { None };
        Some(FromInput {
            element: text("element")?,
            step: Uuid7::parse(&text("step")?)?,
            parameter: text("parameter")?,
            input: text("input")?,
            digest: Digest::parse(&text("digest")?).ok()?,
        })
    }

    /// The member `from_inputs` of an event; `None` if one of its rows does not read.
    pub(crate) fn rows(v: &CValue) -> Option<Vec<FromInput>> {
        if let CValue::Arr(rows) = v {
            rows.iter().map(FromInput::read).collect()
        } else {
            None
        }
    }
}

/// The rows as the member of an event; `None` if there are too many.
pub(crate) fn member(rows: &[FromInput]) -> Option<CValue> {
    (rows.len() <= MAX_ROWS).then(|| CValue::Arr(rows.iter().map(FromInput::to_value).collect()))
}

pub(crate) struct Record(pub Arc<dyn RunProject>);

impl Record {
    fn answer(&self, view: &dyn StateView, params: &CValue, ctx: &HandlerCtx) -> Result<Event, BusError> {
        let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
        let run = match o.get("run") {
            Some(CValue::Str(run)) => Uuid7::parse(run),
            _ => None,
        };
        let run = run.ok_or_else(|| schema(&"run is no run ID"))?;
        let refuse = |what: &str| Err(BusError::Precondition(PreconditionReason::False, Detail::new(what)));
        if run_of(self.0.branch()) != Some(run) {
            return refuse("the inputs of a run are noted on its own branch");
        }
        let record = runs_at(self.0.as_ref(), view, run)?
            .ok_or_else(|| BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("the run is not started")))?;
        if record.outcome() != Outcome::Pending {
            return refuse("already_final: the run has ended");
        }
        if *record.principal() != ctx.principal().reference() {
            return Err(BusError::Policy(PolicyReason::NotJobOwner, Detail::new("the run is another principal's")));
        }
        if o.get("from_inputs").is_some_and(|rows| FromInput::rows(rows).is_none()) {
            return Err(schema(&"a row of from_inputs does not read"));
        }
        if o.get("calculated").is_some_and(|v| crate::recalc::Calculated::read(v).is_none()) {
            return Err(schema(&"what the steps calculated with does not read"));
        }
        Ok(Event::new(EventType::new(RUN_INPUTS_RECORDED)?, params.clone()))
    }
}

impl Handler for Record {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(view, p.value(), ctx).map(|e| vec![e]).map_err(HandlerError::Refused)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let event = self.answer(view, p.value(), ctx).map_err(HandlerError::Refused)?;
        let run = if let CValue::Obj(o) = p.value() { o.get("run").cloned() } else { None };
        let result = BTreeMap::from([("run".to_owned(), run.unwrap_or(CValue::Null))]);
        Ok((vec![event], Some(CValue::Obj(result))))
    }
}
