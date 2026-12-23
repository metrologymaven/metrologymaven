//! What a client sees of the runs and batches of a project (spec node `AUTO.RUN.PLAY.STATE`):
//! `program.get_run_state@1`, `program.list_runs@1` and `program.show_batch@1`. All read the journal.
//!
//! While a program runs, its process has the project's one port, so in that process no command gets an
//! answer before the run has ended. Whoever draws a running program is told by the run itself
//! ([`crate::RunHost`]). These commands are for the time after it, and for another process.
//!
//! **A run without an outcome.** Only one process can have a project open for writing. If this is that
//! one, no other can still be running the program, so the run was cut off: `failed`, with the reason
//! `interrupted`. If the project is open for reading here, nobody can tell from the journal; the run is
//! `running`, with the reason `no_outcome_yet`.

use crate::batch::{batch_with_runs, batches_at, cannot_be_compared, resumable};
use crate::bus::{invariant, schema, text, RunProject, NO_STEP};
use crate::play::said::{said, Said};
use crate::record::{run_branch, run_stage, Note, Outcome, RunRecord, SameFile};
use fid_bus::error::{BusError, Detail, NotFoundReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::{parse, CValue};
use fid_program::Uuid7;
use fid_program_rec::bus::state_at;
use fid_registry::{CommandDef, DefError};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The reason of a run whose process ended before it did.
pub const INTERRUPTED: &str = "interrupted";
/// The reason of a run that another process may still be running.
pub const NO_OUTCOME_YET: &str = "no_outcome_yet";

const RUN_ID: &str =
    r#""type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$""#;
const RUN: &str = r#""advice":{"type":["string","null"],"description":"What a person can do now, if the run did not succeed."},
  "batch":{"type":["object","null"],"additionalProperties":false,"required":["batch_id","count","row"],"description":"The batch it belongs to, and its row in it, from 1.","properties":{"batch_id":{"type":"string"},"count":{"type":"integer","minimum":1},"row":{"type":"integer","minimum":1}}},
  "can_resume":{"type":"boolean","description":"Whether a person who resumes the batch gets this part measured again. No run is continued where it ended: that is a new run, from the first step."},
  "failed_step":{"type":["string","null"]},
  "program_digest":{"type":"string"},"program_id":{"type":"string"},"program_version":{"type":["integer","null"],"description":"Null for a draft."},
  "reason":{"type":["string","null"],"description":"The code of why. For a run without an outcome it is interrupted if its process ended before it, no_outcome_yet if another process may still be running it."},
  "run_id":{"type":"string"},"serial":{"type":["string","null"]},"stage":{"type":"string","description":"The stage that holds its results."},
  "state":{"enum":["running","succeeded","failed","cancelled"]},"trial":{"type":"boolean"},"variant":{"x-untrusted":true},"warnings":{WARN},
  "why":{"type":["string","null"],"description":"Why the run did not succeed, in words. Null for one that did, and for a failed run of an older build, which did not note it."}"#;
const RUN_KEYS: &str = r#""advice","batch","can_resume","failed_step","program_digest","program_id","program_version","reason","run_id","serial","stage","state","trial","variant","warnings","why""#;
const REST: &str = r#""side_effect":"R0","mcp_projection":"exposed","determinism":"D0","idempotency":"natural","fs_effect":"none","undo":"not_undoable",
 "preconditions":[],"effects":[],"algorithms":[],"exposure":["cli","mcp","gui"],
 "lifecycle":{"state":"active","since":"2026-12-22"},"human_only":false,"network":"none","web":"available","cli_bare":false"#;

/// Most runs of one list.
const MAX_LISTED: usize = 1000;
const LISTED: usize = 50;

pub(crate) fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let state = format!(
        r#"{{"id":"program.get_run_state","major":1,"title":"Get run state",
 "description":"Says how a program run ended or how far it came: its state, and the last entry it wrote with the step that wrote it. Which step that was is known only once the run has an outcome.",
 "params_schema":{{"type":"object","additionalProperties":false,"required":["run"],"properties":{{"run":{{{RUN_ID},"description":"The run, by its run_id."}}}}}},
 "result_schema":{{"type":"object","additionalProperties":false,"required":["last_committed",{RUN_KEYS}],"properties":{{
  "last_committed":{{"type":["object","null"],"additionalProperties":false,"required":["command","entry","iteration_path","step"],"properties":{{
   "command":{{"type":"string"}},"entry":{{"type":"string"}},"iteration_path":{{"type":["array","null"],"items":{{"type":"integer"}}}},"step":{{"type":["string","null"]}}}}}},
  "going":{{GOING}},"whereabouts":{{"x-untrusted":false,"type":"string","description":"Where the results are, and how they get into main."}},
  {RUN}}}}},{REST}}}"#
    );
    let list = format!(
        r#"{{"id":"program.list_runs","major":1,"title":"List program runs",
 "description":"Lists the program runs of the project, the newest first.",
 "params_schema":{{"type":"object","additionalProperties":false,"properties":{{
  "batch":{{{RUN_ID},"description":"Only the runs of this batch."}},
  "limit":{{"type":"integer","minimum":1,"maximum":{MAX_LISTED},"description":"The most runs to list. Without it, {LISTED}."}},
  "program":{{{RUN_ID},"description":"Only the runs of this program."}}}}}},
 "result_schema":{{"type":"object","additionalProperties":false,"required":["runs","total"],"properties":{{
  "runs":{{"type":"array","items":{{"type":"object","additionalProperties":false,"required":[{RUN_KEYS}],"properties":{{{RUN}}}}}}},
  "total":{{"type":"integer","minimum":0,"description":"How many runs there are, listed or not."}}}}}},{REST}}}"#
    );
    let batch = format!(
        r#"{{"id":"program.show_batch","major":1,"title":"Show program batch",
 "description":"Shows a batch with the state of every row and the table of its results, as the batch gives them at its end.",
 "params_schema":{{"type":"object","additionalProperties":false,"properties":{{"batch":{{{RUN_ID},"description":"Default: the newest batch."}}}}}},
 "result_schema":{},{REST}}}"#,
        crate::batch::RESULT
    );
    [state, list, batch]
        .iter()
        .map(|t| crate::play::going::filled(&t.replace("{WARN}", WARNINGS)))
        .map(|t| CommandDef::from_value(parse(t.as_bytes()).unwrap_or(CValue::Null)))
        .collect()
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

/// Where a run of a batch is.
struct At {
    batch: Uuid7,
    count: usize,
    /// From 1.
    row: usize,
    /// It is the row's last run, and a resumed batch runs the row again.
    again: bool,
}

type Rows = BTreeMap<Uuid7, At>;

fn rows(project: &dyn RunProject, view: &dyn StateView) -> Result<Rows, BusError> {
    let runs = project.runs()?;
    let state = state_at(project, view)?;
    let mut out = Rows::new();
    for batch in batches_at(project, view)? {
        let free = resumable(&state, &batch);
        let entries = batch.entries(&runs);
        for e in &entries {
            for run in e.attempts.iter().chain(&e.run_id) {
                // The last run of a row that is not done, also if a later try could not start.
                let last = e.run_id.as_ref().or(e.attempts.last());
                let again = free && last == Some(run) && !e.is_final();
                out.insert(*run, At { batch: batch.id, count: entries.len(), row: e.index.saturating_add(1), again });
            }
        }
    }
    Ok(out)
}

/// How a run stands, and why if it did not succeed.
pub(crate) struct Standing {
    /// `running`, `succeeded`, `failed` or `cancelled`.
    pub(crate) state: &'static str,
    pub(crate) why: Option<Said>,
}

/// The one rule for a run wherever it is shown (module docs). `writable`: this process alone can have the
/// project open for writing.
pub(crate) fn standing(run: &RunRecord, writable: bool) -> Standing {
    let say = |code: &str| Some(said(code, &CValue::Null));
    let (state, why) = match run.outcome() {
        Outcome::Succeeded => ("succeeded", None),
        Outcome::Failed => ("failed", run.failure().map(crate::record::Failure::said)),
        Outcome::Cancelled => ("cancelled", say("cancelled")),
        Outcome::Pending if writable => ("failed", say(INTERRUPTED)),
        Outcome::Pending => ("running", say(NO_OUTCOME_YET)),
    };
    Standing { state, why }
}

/// The sentence about files that were in the project before.
pub fn twice(same: &[SameFile]) -> Option<String> {
    let first = same.first()?;
    let more = same.len().saturating_sub(1);
    let more = if more > 0 { format!(" There are {more} more such files or runs.") } else { String::new() };
    let what = match (&first.run, &first.serial) {
        (None, _) => "was imported into the project without a run before, as the recorded part is".to_owned(),
        (Some(run), None) => format!("was read before by run {run}, which has no serial"),
        (Some(_), Some(serial)) => format!("was read before for serial {serial}"),
    };
    let ask = "Is it a file that all parts use, such as the nominal, or one part under two names?";
    Some(format!("The content of {} {what}. {ask}{more}", first.file))
}

/// What a person has to know of a run that ended all the same: `(code, sentence)`.
pub fn remarks(
    (same, notes): (&[SameFile], &[Note]),
    steps_missing: Option<&str>,
    unrecorded_files: usize,
) -> Vec<(&'static str, String)> {
    let notes = notes.iter().map(|n| (n.code, n.text.clone()));
    let mut out: Vec<_> = twice(same).map(|t| ("same_file", t)).into_iter().chain(notes).collect();
    out.extend(steps_missing.map(|why| ("steps_missing", cannot_be_compared(why))));
    if unrecorded_files > 0 {
        out.push(("unrecorded_files", format!("the run read {unrecorded_files} files that the program does not name")));
    }
    out
}

/// [`remarks`] of a run of the project.
pub(crate) fn remarks_of(run: &RunRecord) -> Vec<(&'static str, String)> {
    remarks((run.same_files(), run.notes()), run.steps_missing(), run.unrecorded().len())
}

/// [`remarks`] of a run that has just ended, as the `warnings` of its answer.
pub fn warnings(out: &crate::RunOutcome) -> CValue {
    CValue::Arr(warnings_of(ended(out)))
}

/// [`remarks`] of a run that has just ended.
pub(crate) fn ended(out: &crate::RunOutcome) -> Vec<(&'static str, String)> {
    remarks((&out.same_files, &out.notes), out.steps_missing.as_deref(), out.unrecorded_files.len())
}

pub(crate) fn warnings_of(remarks: Vec<(&'static str, String)>) -> Vec<CValue> {
    let one = |(code, message): (&str, String)| {
        CValue::Obj(BTreeMap::from([("code".to_owned(), s(code)), ("message".to_owned(), CValue::Str(message))]))
    };
    remarks.into_iter().map(one).collect()
}

/// The JSON Schema of [`warnings`].
pub(crate) const WARNINGS: &str = r#"{"type":"array","description":"What a person has to know of a run that ended all the same: that one of its files was in the project before for another part, that a file names another part than the serial, what an import warned of, that a step calculates with another version than in the last run, that the run cannot be compared, or read files that the program does not name.","items":{"type":"object","additionalProperties":false,"required":["code","message"],"properties":{"code":{"enum":["algorithm_changed","import_warning","other_part","same_file","steps_missing","unrecorded_files"]},"message":{"type":"string"}}}}"#;

/// The members that both commands give of a run.
fn describe(project: &dyn RunProject, rows: &Rows, run: &RunRecord) -> BTreeMap<String, CValue> {
    let id = run.run_id();
    let Standing { state, why } = standing(run, project.is_writable());
    let text = |t: Option<&str>| t.map_or(CValue::Null, s);
    let again = rows.get(&id).is_some_and(|at| at.again) && state != "running";
    let failure = run.failure();
    let general = why.as_ref().and_then(|w| w.advice.as_deref());
    let advice =
        if again { Some("Resume the batch: it measures this part again, from the first step.") } else { general };
    let batch = rows.get(&id).map(|At { batch, count, row, .. }| {
        CValue::Obj(BTreeMap::from([
            ("batch_id".to_owned(), s(&batch.to_string())),
            ("count".to_owned(), CValue::Num(*count as f64)),
            ("row".to_owned(), CValue::Num(*row as f64)),
        ]))
    });
    let members = [
        ("advice", text(advice)),
        ("batch", batch.unwrap_or(CValue::Null)),
        ("can_resume", CValue::Bool(again)),
        ("failed_step", failure.and_then(|f| f.step).map_or(CValue::Null, |id| s(&id.to_string()))),
        ("program_digest", s(run.program_digest().as_str())),
        ("program_id", s(&run.program_id().to_string())),
        ("program_version", run.program_version().map_or(CValue::Null, |v| CValue::Num(f64::from(v)))),
        ("reason", text(why.as_ref().map(|w| w.code.as_str()))),
        ("run_id", s(&id.to_string())),
        ("serial", text(run.serial())),
        ("stage", s(&run_stage(project.namespace(), id))),
        ("state", s(state)),
        ("trial", CValue::Bool(run.trial())),
        ("variant", text(run.variant())),
        ("warnings", CValue::Arr(warnings_of(remarks_of(run)))),
        ("why", text(why.as_ref().map(|w| w.text.as_str()))),
    ];
    members.map(|(k, v)| (k.to_owned(), v)).into()
}

/// The last entry that a step of `run` wrote, with the step if the outcome of the run says it.
fn last_committed(project: &dyn RunProject, run: &RunRecord) -> Result<CValue, BusError> {
    let branch = run_branch(run.run_id());
    let metas = project.metas()?;
    let own = metas.values().filter(|m| m.branch == branch && !NO_STEP.contains(&m.command.as_str()));
    let own = own.filter(|m| m.command != crate::FINALISE_RUN_COMMAND);
    let Some(last) = own.max_by_key(|m| m.seq) else { return Ok(CValue::Null) };
    let row = match run.last_row() {
        Some(CValue::Obj(row)) if row.get("entry") == Some(&s(last.hash.as_str())) => Some(row),
        _ => None,
    };
    let of = |k: &str| row.and_then(|r| r.get(k)).cloned().unwrap_or(CValue::Null);
    Ok(CValue::Obj(BTreeMap::from([
        ("command".to_owned(), s(&last.command)),
        ("entry".to_owned(), s(last.hash.as_str())),
        ("iteration_path".to_owned(), of("iteration_path")),
        ("step".to_owned(), of("step")),
    ])))
}

fn not_found(what: &str) -> BusError {
    BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(what))
}

fn answer(project: &dyn RunProject, view: &dyn StateView, id: &str, params: &CValue) -> Result<CValue, BusError> {
    let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
    let uuid = |k: &str| text(o.get(k)).and_then(Uuid7::parse);
    if id == "program.show_batch" {
        let wanted = uuid("batch");
        let found = batch_with_runs(project, view, |b, _| wanted.is_none_or(|w| w == b.id))?;
        let (batch, runs) = found.ok_or_else(|| not_found("batch_not_found"))?;
        return Ok(batch.to_value(&runs, project.is_writable()));
    }
    let (runs, rows) = (project.runs()?, rows(project, view)?);
    if id == "program.get_run_state" {
        let run = uuid("run").and_then(|r| runs.get(&r)).ok_or_else(|| not_found("run_not_found"))?;
        let mut out = describe(project, &rows, run);
        out.insert("last_committed".to_owned(), last_committed(project, run)?);
        out.insert("whereabouts".to_owned(), CValue::Str(crate::play::going::whereabouts(run)));
        return Ok(CValue::Obj(out));
    }
    let (program, batch) = (uuid("program"), uuid("batch"));
    let limit = match o.get("limit") {
        Some(CValue::Num(n)) => *n as usize,
        _ => LISTED,
    };
    // A run ID begins with its time, so the newest is the last.
    let wanted = |r: &&RunRecord| {
        program.is_none_or(|p| p == r.program_id())
            && batch.is_none_or(|b| rows.get(&r.run_id()).is_some_and(|at| at.batch == b))
    };
    let all: Vec<&RunRecord> = runs.values().rev().filter(wanted).collect();
    let listed = all.iter().take(limit).map(|r| CValue::Obj(describe(project, &rows, r))).collect();
    Ok(CValue::Obj(BTreeMap::from([
        ("runs".to_owned(), CValue::Arr(listed)),
        ("total".to_owned(), CValue::Num(all.len() as f64)),
    ])))
}

struct Read {
    project: Arc<dyn RunProject>,
    id: String,
}

impl Handler for Read {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let result = answer(self.project.as_ref(), view, &self.id, p.value());
        result.map(|r| (Vec::new(), Some(r))).map_err(HandlerError::Refused)
    }
}

pub(crate) fn register(set: &mut HandlerSet, project: &Arc<dyn RunProject>) -> Result<(), BusError> {
    for def in command_defs().map_err(|e| invariant(&e.to_string()))? {
        let read = Read { project: Arc::clone(project), id: def.id.clone() };
        set.register(def, Box::new(read))?;
    }
    Ok(())
}
