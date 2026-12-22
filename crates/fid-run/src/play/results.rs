//! `program.show_results@1`: what a run measured (spec node `AUTO.RUN.PLAY.STATE`; decision D-120).
//!
//! The results of a run are in the stage of the run, on the branch of the run, and every other command
//! reads the working branch. So without this one nobody could look at them after the run, but in a file
//! that the program itself exported. It reads the state at the end of the run's branch and changes nothing.
//!
//! A result that was imported has the outcome that its source reported, as `reported_outcome`: this
//! command decides nothing, and says of nothing that it conforms.

use crate::bus::{invariant, schema, text, RunProject};
use crate::record::{run_stage, RunRecord};
use fid_bus::error::{BusError, Detail, NotFoundReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, StateView, ValidParams};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_program::Uuid7;
use fid_registry::{CommandDef, DefError};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Most rows of each list; `results_total` and `elements_total` count all.
const MAX_ROWS: usize = 1000;
/// The longest value of an element that is shown, in canonical bytes. A cloud has millions of points.
const MAX_VALUE_BYTES: usize = 4096;

/// A characteristic with its value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Measured {
    pub characteristic: String,
    pub name: Option<String>,
    /// The part as the file of the results calls it.
    pub part: Option<String>,
    /// The number as it was given.
    pub value: String,
    pub unit: Option<String>,
    pub lower_limit: Option<String>,
    pub upper_limit: Option<String>,
    /// What was stored of it at the import.
    pub reported_outcome: Option<String>,
    pub source_software: Option<String>,
}

/// An element with a value in the stage of the run.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    pub element: String,
    pub name: String,
    pub kind: String,
    /// It has the same value outside the run: the program shares it, such as a nominal. It says nothing of
    /// this part.
    pub shared: bool,
    /// Whether the value holds with what the project has at the end of the run.
    pub current: bool,
    pub value: Option<CValue>,
}

/// What a run left in its stage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunResults {
    pub results: Vec<Measured>,
    pub elements: Vec<Made>,
}

const DEF: &str = r#"{
 "id":"program.show_results","major":1,"title":"Show run results",
 "description":"Shows what a program run measured: the characteristics with their values and limits, and the elements it made, such as fitted features. The values of a run are in a stage of its own and do not appear in the working state of the project. Nothing is decided here: an outcome is the one that was stored with an imported result.",
 "params_schema":{"type":"object","additionalProperties":false,"required":["run"],"properties":{"run":{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The run: run_id in the answer of program.run@1 or program.list_runs@1."}}},
 "result_schema":{"type":"object","additionalProperties":false,"required":["elements","elements_total","results","results_total","run_id","serial","stage","state","trial"],"properties":{
  "elements":{"type":"array","maxItems":1000,"items":{"type":"object","additionalProperties":false,"required":["current","element","name","shared","type","value"],"properties":{"current":{"type":"boolean"},"shared":{"type":"boolean","description":"It has the same value outside the run, such as a nominal that the program shares, and says nothing of this part."},"element":{"type":"string"},"name":{"x-untrusted":true},"type":{"type":"string"},"value":{"description":"Null if it is no fitted feature, or too long to show."}}}},
  "elements_total":{"type":"integer","minimum":0},
  "results":{"type":"array","maxItems":1000,"items":{"type":"object","additionalProperties":false,"required":["characteristic","lower_limit","name","part","reported_outcome","source_software","unit","upper_limit","value"],"properties":{"characteristic":{"x-untrusted":true},"lower_limit":{"type":["string","null"]},"name":{"x-untrusted":true},"part":{"x-untrusted":true},"reported_outcome":{"type":["string","null"],"description":"The outcome stored with the result when it was imported: what its source reported, or that it cannot be said, as NOT_DECIDABLE. It is no decision of this program."},"source_software":{"x-untrusted":true},"unit":{"type":["string","null"]},"upper_limit":{"type":["string","null"]},"value":{"type":"string"}}}},
  "results_total":{"type":"integer","minimum":0},
  "run_id":{"type":"string"},"serial":{"type":["string","null"]},"stage":{"type":"string"},
  "state":{"enum":["pending","succeeded","failed","cancelled"],"description":"How the run ended. What a run measured that did not succeed may be only a part of it."},"trial":{"type":"boolean"}}},
 "side_effect":"R0","mcp_projection":"exposed","determinism":"D0","idempotency":"natural","fs_effect":"none","undo":"not_undoable",
 "preconditions":[],"effects":[],"algorithms":[],"exposure":["cli","mcp","gui"],
 "lifecycle":{"state":"active","since":"2026-12-22"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

pub(crate) fn command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_value(parse(DEF.as_bytes()).unwrap_or(CValue::Null))
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
}

fn untrusted(t: Option<&str>) -> CValue {
    t.map_or(CValue::Null, |t| obj([("text", s(t)), ("untrusted", CValue::Bool(true))]))
}

fn answer(run: &RunRecord, stage: String, found: &RunResults) -> CValue {
    let opt = |t: &Option<String>| t.as_deref().map_or(CValue::Null, s);
    let result = |r: &Measured| {
        obj([
            ("characteristic", untrusted(Some(&r.characteristic))),
            ("lower_limit", opt(&r.lower_limit)),
            ("name", untrusted(r.name.as_deref())),
            ("part", untrusted(r.part.as_deref())),
            ("reported_outcome", opt(&r.reported_outcome)),
            ("source_software", untrusted(r.source_software.as_deref())),
            ("unit", opt(&r.unit)),
            ("upper_limit", opt(&r.upper_limit)),
            ("value", s(&r.value)),
        ])
    };
    let element = |e: &Made| {
        let short = |v: &&CValue| to_canonical_bytes(v).is_ok_and(|b| b.len() <= MAX_VALUE_BYTES);
        obj([
            ("current", CValue::Bool(e.current)),
            ("element", s(&e.element)),
            ("name", untrusted(Some(&e.name))),
            ("shared", CValue::Bool(e.shared)),
            ("type", s(&e.kind)),
            ("value", e.value.as_ref().filter(short).cloned().unwrap_or(CValue::Null)),
        ])
    };
    let count = |n: usize| CValue::Num(n as f64);
    obj([
        ("elements", CValue::Arr(found.elements.iter().take(MAX_ROWS).map(element).collect())),
        ("elements_total", count(found.elements.len())),
        ("results", CValue::Arr(found.results.iter().take(MAX_ROWS).map(result).collect())),
        ("results_total", count(found.results.len())),
        ("run_id", s(&run.run_id().to_string())),
        ("serial", run.serial().map_or(CValue::Null, s)),
        ("stage", s(&stage)),
        ("state", s(run.outcome().as_str())),
        ("trial", CValue::Bool(run.trial())),
    ])
}

pub(crate) struct Show(pub(crate) Arc<dyn RunProject>);

impl Show {
    fn show(&self, params: &CValue) -> Result<CValue, BusError> {
        let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
        let id = text(o.get("run")).and_then(Uuid7::parse).ok_or_else(|| schema(&"run is no run ID"))?;
        let runs = self.0.runs()?;
        let run = runs
            .get(&id)
            .ok_or_else(|| BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("run_not_found")))?;
        let stage = run_stage(self.0.namespace(), id);
        Ok(answer(run, stage, &self.0.results(run)?))
    }
}

impl Handler for Show {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.show(p.value()).map(|v| (Vec::new(), Some(v))).map_err(HandlerError::Refused)
    }
}

pub(crate) fn definition() -> Result<CommandDef, BusError> {
    command_def().map_err(|e| invariant(&e.to_string()))
}
