//! `program.show_results@1`: what a run measured (spec node `AUTO.RUN.PLAY.STATE`; decision D-120).
//!
//! The results of a run are in the stage of the run, on the branch of the run, and every other command
//! reads the working branch. So without this one nobody could look at them after the run, but in a file
//! that the program itself exported. It reads the state at the end of the run's branch and changes nothing.
//!
//! A result that was imported has the outcome that its source reported, as `reported_outcome`: this
//! command decides nothing, and says of nothing that it conforms.

use crate::bus::{invariant, schema, text, RunProject};
use crate::play::state::{remarks_of, standing, warnings_of, Standing, WARNINGS};
use crate::record::{run_stage, RunRecord};
use fid_bus::error::{BusError, Detail, NotFoundReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, StateView, ValidParams};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_program::Uuid7;
use fid_registry::{CommandDef, DefError};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Most rows of each list; `results_total` and `elements_total` count all.
const MAX_ROWS: usize = 500;
/// The most bytes of values in one answer, which has to fit the 1 MiB of an envelope.
const MAX_VALUES_BYTES: usize = 256 * 1024;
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

/// Where the value of an element comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A step of the run made it.
    Run,
    /// The caller named it for this run.
    Caller,
    /// The program shares it, such as a nominal. It says nothing of this part.
    Program,
}

impl Origin {
    fn as_str(self) -> &'static str {
        match self {
            Origin::Run => "run",
            Origin::Caller => "caller",
            Origin::Program => "program",
        }
    }
}

/// An element with a value in the stage of the run.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    pub element: String,
    pub name: String,
    pub kind: String,
    pub origin: Origin,
    /// Something outside the run has just this value, or everything it is made from is such a value. For an element of the run it means that the value was
    /// written into the program, such as recorded coordinates, or follows from what the program shares.
    pub same_outside: bool,
    /// Everything it is made from is such a value or was made from them, but a number was given on the way, such
    /// as the distance of an offset. The number may be of this part; nothing else in the value is.
    pub number_given: bool,
    /// Whether the value holds with what the project has at the end of the run.
    pub current: bool,
    pub value: Option<CValue>,
}

/// A characteristic that a step of the run evaluated, and what the run decided on it. The numbers are decimal
/// texts in `unit`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// The characteristic as `<plan>/<ID>`.
    pub characteristic: String,
    pub name: Option<String>,
    /// Such as `Flatness`.
    pub kind: Option<String>,
    pub value: Option<String>,
    pub unit: Option<String>,
    pub lower_limit: Option<String>,
    pub upper_limit: Option<String>,
    pub uncertainty: Option<String>,
    pub coverage_factor: Option<String>,
    /// The outcome of the decision, or `NOT_EVALUATED` when the run made none.
    pub decision: String,
    /// What has to be true for the decision.
    pub holds_if: Option<String>,
    /// The two in one line.
    pub verdict: String,
    /// Why there is none.
    pub reason: Option<String>,
    /// Whether the rules behind the value were not reviewed.
    pub provisional: bool,
}

/// What a run left in its stage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunResults {
    pub checks: Vec<Checked>,
    pub results: Vec<Measured>,
    pub elements: Vec<Made>,
}

const DEF: &str = r#"{
 "id":"program.show_results","major":1,"title":"Show run results",
 "description":"Shows what a program run measured: the characteristics that it evaluated, each with the decision of the run and what has to be true for it, the imported values with their limits, and the elements it made, such as fitted features. The values of a run are in a stage of its own and do not appear in the working state of the project. Clouds, meshes, alignments, comparisons and reports have no stage and are not listed here. Nothing is decided here: a decision is one that a step of the run recorded, and a reported outcome is the one that was stored with an imported result.",
 "params_schema":{"type":"object","additionalProperties":false,"examples":[{"run":"RUN_ID"}],"required":["run"],"properties":{"run":{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The run: run_id in the answer of the run itself or of program.list_runs@1."}}},
 "result_schema":{"type":"object","additionalProperties":false,"required":["checks","checks_total","elements","elements_total","results","results_total","run_id","serial","stage","state","trial","warnings","why"],"properties":{
  "checks":{"type":"array","maxItems":500,"items":{"type":"object","additionalProperties":false,"required":["characteristic","coverage_factor","decision","holds_if","kind","lower_limit","name","provisional","reason","uncertainty","unit","upper_limit","value","verdict"],"properties":{"characteristic":{"type":"string"},"coverage_factor":{"type":["string","null"]},"decision":{"type":"string","description":"The outcome of the decision that the run recorded: CONFORMS, NONCONFORMS, INDETERMINATE or NOT_DECIDABLE. NOT_EVALUATED when it recorded none."},"holds_if":{"type":["string","null"],"description":"What has to be true for the decision, to be read after \"if\". Whoever shows the decision shows this beside it."},"kind":{"type":["string","null"]},"lower_limit":{"type":["string","null"]},"name":{"x-untrusted":true},"provisional":{"type":"boolean","description":"The rules behind the value were not reviewed by an expert."},"reason":{"type":["string","null"],"description":"Why there is no decision, as a code."},"uncertainty":{"type":["string","null"]},"unit":{"type":["string","null"],"description":"The unit of every number here."},"upper_limit":{"type":["string","null"]},"value":{"type":["string","null"]},"verdict":{"type":"string","description":"The decision with what has to be true for it in one line. Show this and not the bare decision."}}}},
  "checks_total":{"type":"integer","minimum":0},
  "elements":{"type":"array","maxItems":500,"items":{"type":"object","additionalProperties":false,"required":["current","element","name","origin","same_outside","type","value"],"properties":{"current":{"type":"boolean"},"origin":{"enum":["run","caller","program"],"description":"run: a step of the run made it. caller: it was named for this run. program: the program shares it, such as a nominal, and it says nothing of this part."},"same_outside":{"type":"boolean","description":"Something outside the run has just this value, or everything it is fitted to or constructed from is such a value and the construction has no number of its own. If the origin is run, the value was written into the program, such as coordinates typed in while recording, or follows from what the program shares: then it was not measured on this part. False proves nothing: program.check@1 names the steps with values that were typed in."},"element":{"type":"string"},"name":{"x-untrusted":true},"type":{"type":"string"},"value":{"description":"A fitted or constructed feature without the residual of each point, or a distance or an angle between two of them. Null if it is none of these or has no value, and if there was no room for it, which a warning says."}}}},
  "elements_total":{"type":"integer","minimum":0},
  "results":{"type":"array","maxItems":500,"items":{"type":"object","additionalProperties":false,"required":["characteristic","lower_limit","name","part","reported_outcome","source_software","unit","upper_limit","value"],"properties":{"characteristic":{"x-untrusted":true},"lower_limit":{"type":["string","null"]},"name":{"x-untrusted":true},"part":{"x-untrusted":true},"reported_outcome":{"type":["string","null"],"description":"The outcome stored with the result when it was imported: what its source reported, or that it cannot be said, as NOT_DECIDABLE. It is no decision of this program."},"source_software":{"x-untrusted":true},"unit":{"type":["string","null"]},"upper_limit":{"type":["string","null"]},"value":{"type":"string"}}}},
  "results_total":{"type":"integer","minimum":0},
  "run_id":{"type":"string"},"serial":{"type":["string","null"]},"stage":{"type":"string"},
  "warnings":{WARN},"why":{"type":["string","null"],"description":"Why the run did not succeed, in words."},
  "state":{"enum":["running","succeeded","failed","cancelled"],"description":"How the run ended. What a run measured that did not succeed may be only a part of it."},"trial":{"type":"boolean"}}},
 "side_effect":"R0","mcp_projection":"exposed","determinism":"D0","idempotency":"natural","fs_effect":"none","undo":"not_undoable",
 "preconditions":[],"effects":[],"algorithms":[],"exposure":["cli","mcp","gui"],
 "lifecycle":{"state":"active","since":"2026-12-22"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

/// The schema of the warnings here: those of a run, and what this answer leaves out.
fn warned() -> String {
    WARNINGS.replace(
        r#""algorithm_changed","import_warning","other_part","same_file","steps_missing","unrecorded_files""#,
        r#""algorithm_changed","cut","import_warning","nothing_listed","other_part","same_file","steps_missing","unrecorded_files""#,
    )
}

/// What this answer does not show.
fn left_out(found: &RunResults) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for (what, n) in
        [("checks", found.checks.len()), ("results", found.results.len()), ("elements", found.elements.len())]
    {
        if n > MAX_ROWS {
            out.push(("cut", format!("only the first {MAX_ROWS} of {n} {what} are listed")));
        }
    }
    if found.checks.is_empty() && found.results.is_empty() && found.elements.is_empty() {
        let what = "the run left no result and no element with a value; clouds, meshes, alignments, comparisons and reports are not listed here";
        out.push(("nothing_listed", what.to_owned()));
    }
    out
}

pub(crate) fn command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_value(parse(DEF.replace("{WARN}", &warned()).as_bytes()).unwrap_or(CValue::Null))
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

fn answer(run: &RunRecord, writable: bool, stage: String, found: &RunResults) -> CValue {
    let Standing { state, why } = standing(run, writable);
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
    let check = |c: &Checked| {
        obj([
            ("characteristic", s(&c.characteristic)),
            ("coverage_factor", opt(&c.coverage_factor)),
            ("decision", s(&c.decision)),
            ("holds_if", opt(&c.holds_if)),
            ("kind", opt(&c.kind)),
            ("lower_limit", opt(&c.lower_limit)),
            ("name", untrusted(c.name.as_deref())),
            ("provisional", CValue::Bool(c.provisional)),
            ("reason", opt(&c.reason)),
            ("uncertainty", opt(&c.uncertainty)),
            ("unit", opt(&c.unit)),
            ("upper_limit", opt(&c.upper_limit)),
            ("value", opt(&c.value)),
            ("verdict", s(&c.verdict)),
        ])
    };
    let (mut room, mut no_room) = (MAX_VALUES_BYTES, 0usize);
    let element = |e: &Made| {
        let mut short = |v: &&CValue| {
            let size = to_canonical_bytes(v).map_or(usize::MAX, |b| b.len());
            let left = room.checked_sub(size).filter(|_| size <= MAX_VALUE_BYTES);
            room = left.unwrap_or(room);
            no_room = no_room.saturating_add(usize::from(left.is_none()));
            left.is_some()
        };
        obj([
            ("current", CValue::Bool(e.current)),
            ("element", s(&e.element)),
            ("name", untrusted(Some(&e.name))),
            ("origin", s(e.origin.as_str())),
            ("same_outside", CValue::Bool(e.same_outside)),
            ("type", s(&e.kind)),
            ("value", e.value.as_ref().filter(&mut short).cloned().unwrap_or(CValue::Null)),
        ])
    };
    let mut warnings = warnings_of(remarks_of(run));
    warnings.extend(warnings_of(left_out(found)));
    let elements: Vec<CValue> = found.elements.iter().take(MAX_ROWS).map(element).collect();
    if no_room > 0 {
        let what = format!("the values of {no_room} listed elements are left out, because there was no room for them");
        warnings.extend(warnings_of(vec![("cut", what)]));
    }
    let count = |n: usize| CValue::Num(n as f64);
    obj([
        ("checks", CValue::Arr(found.checks.iter().take(MAX_ROWS).map(check).collect())),
        ("checks_total", count(found.checks.len())),
        ("elements", CValue::Arr(elements)),
        ("elements_total", count(found.elements.len())),
        ("results", CValue::Arr(found.results.iter().take(MAX_ROWS).map(result).collect())),
        ("results_total", count(found.results.len())),
        ("run_id", s(&run.run_id().to_string())),
        ("serial", run.serial().map_or(CValue::Null, s)),
        ("stage", s(&stage)),
        ("state", s(state)),
        ("trial", CValue::Bool(run.trial())),
        ("warnings", CValue::Arr(warnings)),
        ("why", why.map_or(CValue::Null, |w| CValue::Str(w.text))),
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
        Ok(answer(run, self.0.is_writable(), stage, &self.0.results(run)?))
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// However much a run left, the answer fits an envelope and says what it leaves out.
    #[test]
    fn a_long_answer_is_cut_and_says_so() {
        let id = "0190d000-0000-7000-8000-000000000001";
        let digest = format!("sha256:{}", "a".repeat(64));
        let record = format!(
            r#"{{"binding":{{}},"branch":"run/{id}","inputs":{{}},"lifecycle_state":"released","outcome":"pending","override_deprecated":false,"principal":{{"id":"p","kind":"script"}},"program_digest":"{digest}","program_id":"{id}","program_version":1,"run_id":"{id}","trial":false,"variant":null}}"#
        );
        let run = RunRecord::from_value(&parse(record.as_bytes()).unwrap()).unwrap();
        let long = Some(CValue::Str("x".repeat(4000)));
        let made = |n: usize| Made {
            element: id.into(),
            name: format!("e{n}"),
            kind: "feature.plane".into(),
            origin: Origin::Run,
            same_outside: false,
            number_given: false,
            current: true,
            value: long.clone(),
        };
        let row = |n: usize| Measured { characteristic: format!("C{n}"), value: "1.0".into(), ..Measured::default() };
        let found =
            RunResults { checks: vec![], results: (0..501).map(row).collect(), elements: (0..700).map(made).collect() };
        let show = |found: &RunResults| {
            let v = answer(&run, true, "stage".into(), found);
            let text = String::from_utf8(to_canonical_bytes(&v).unwrap()).unwrap();
            let CValue::Obj(o) = v else { panic!() };
            (o, text)
        };
        let (o, text) = show(&found);
        assert!(text.len() < 700_000, "{}", text.len());
        assert!(
            text.contains("only the first 500 of 501 results") && text.contains("only the first 500 of 700 elements")
        );
        let values = text.matches("xxxx\"").count();
        assert!(values > 50 && text.contains(&format!("the values of {} listed elements", 500 - values)), "{values}");
        assert_eq!((&o["state"], &o["elements_total"]), (&s("failed"), &CValue::Num(700.0)));
        assert!(matches!(&o["why"], CValue::Str(w) if w.starts_with("The program that ran it ended")));
        let (_, text) = show(&RunResults::default());
        assert!(text.contains("nothing_listed"), "{text}");
    }
}
