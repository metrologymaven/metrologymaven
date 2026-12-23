//! One program over many parts: `program.run_batch@1`, `program.resume_batch@1` and
//! `project.record_batch_run@1` (spec node `AUTO.RUN.BATCH`; decision D-082).
//!
//! As with one run (decision D-081), the process's host issues the commands of a batch. The batch
//! record is three events on the working branch:
//!
//! - **`BatchStarted`** of `program.run_batch@1`: the program version, every binding and the
//!   stop rule. The handler prepares every binding first, so one bad row refuses the whole batch
//!   and leaves nothing in the journal (REQ-002).
//! - **`BatchRunRecorded`** of `project.record_batch_run@1`: entry `index` is run as `run`, written
//!   before that run starts; or the start was refused with `error`. The runs themselves are started
//!   by `program.run@1` alone (REQ-010), which owns `RunStarted`.
//! - **`BatchResumed`** of `program.resume_batch@1`: whose batch it is from here on.
//!
//! No event says how a run ended: that is the outcome on the run's own branch
//! ([`RunProject::runs`]), so a batch that lost its process is described truly when it is read
//! again ([`Batch::entries`]).

use crate::bus::{invariant, plan, schema, text, Known, Request, RunProject};
use crate::exec::cmd::INPUT_CHANGED;
use crate::play::state::{remarks, standing, Standing};
use crate::record::{Outcome, RunRecord, SameFile};
use crate::table::{bindings_with_catalogue, results_table, take_serials, CellError, ResultRow, Table};
use fid_bus::error::ValidationReason;
use fid_bus::error::{BusError, ConflictReason, Detail, NotFoundReason, PolicyReason, PreconditionReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::principal::{Principal, PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::{parse, CValue};
use fid_io_res::csv::map::{DecimalMark, Delimiter, Dialect, LineEnding};
use fid_program::output::{again, is_serial, is_tables, tables_beside};
use fid_program::{binding_from_value, binding_to_value, Binding, Family, Program, Uuid7};
use fid_program_rec::bus::state_at;
use fid_program_rec::life::{ArtifactId, LifeState};
use fid_program_rec::state::ProgramState;
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// `program.run_batch@1`.
pub const RUN_BATCH: &str = "program.run_batch@1";
/// `program.resume_batch@1`.
pub const RESUME_BATCH: &str = "program.resume_batch@1";
/// `project.record_batch_run@1`.
pub const RECORD_BATCH_RUN: &str = "project.record_batch_run@1";
const STARTED: &str = "BatchStarted";
const RECORDED: &str = "BatchRunRecorded";
const RESUMED: &str = "BatchResumed";
/// The event types a batch is folded from.
pub const BATCH_EVENTS: [&str; 3] = [RESUMED, RECORDED, STARTED];
/// Most entries of one batch.
pub const MAX_ENTRIES: usize = 1_000;
/// Largest table file, in bytes.
pub const MAX_TABLE_BYTES: usize = 4 * 1024 * 1024;

const ID: &str = r#""type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$""#;
pub(crate) const RESULT: &str = r#"{"type":"object","additionalProperties":false,"required":["batch_id"],"properties":{
  "batch_id":{"type":"string"},
  "going":{GOING},
  "results_table":{"type":"object","additionalProperties":false,"required":["header","rows"],"properties":{"header":{"type":"array","items":{"type":"string"}},"rows":{"type":"array","items":{"type":"array","items":{"type":"string"}}}}},
  "runs":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["attempts","error","index","run_id","serial","state"],"properties":{
   "attempts":{"type":"array","items":{"type":"string"}},"error":{"type":["string","null"],"description":"Why the row failed or could not start; null for a failed run of an older build, which did not note it."},"index":{"type":"integer","minimum":0},
   "run_id":{"type":["string","null"]},"serial":{"type":["string","null"]},"state":{"enum":["pending","running","succeeded","failed","cancelled","not_run"]}}}},
  "warnings":{"type":"array","description":"Rows that measure one file, or files with the same content: one part may be there under two serials. Rows with one serial and different files. Rows whose runs read files that the program does not name. Rows whose runs cannot be compared with another. What the runs themselves warn of. And rows that were measured again, whose files have other names now.","items":{"type":"object","additionalProperties":false,"required":["code","files","message","rows"],"properties":{"code":{"enum":["algorithm_changed","import_warning","other_names","other_part","same_content","same_file","same_serial","steps_missing","unrecorded_files"]},"files":{"type":"array","items":{"type":"string"}},"message":{"type":"string"},"rows":{"type":"array","items":{"type":"integer","minimum":1}}}}}}}"#;

struct Row {
    id: &'static str,
    title: &'static str,
    description: &'static str,
    params: &'static str,
    result: &'static str,
    event: &'static str,
    fs_effect: &'static str,
    rest: &'static str,
}

const ROWS: [Row; 3] = [
    Row {
        id: "program.run_batch",
        title: "Run program batch",
        description: "Runs a released program once for each binding, one after the other, each run on a journal branch of its own. The bindings are listed, or the rows of a CSV table whose header names the program's parameters, a quantity with its unit in brackets; a column {serial} holds the serial of each part, which stands for {serial} in the names of the files the program writes. Every binding is checked before the first run starts. A failed run does not stop the others unless stop_on_failure is set. Returns when the batch has ended.",
        params: r#"{"type":"object","additionalProperties":false,"required":["program"],"properties":{
  "bindings":{"type":"array","minItems":1,"maxItems":1000,"items":{"type":"object","additionalProperties":false,"properties":{"binding":{"type":"object","description":"The parameters of the program by name; a quantity is {unit, value}."},"inputs":{"type":"object","additionalProperties":{"type":"string","minLength":1,"maxLength":4096}},"serial":{"type":["string","null"],"pattern":"^[A-Za-z0-9]([A-Za-z0-9._-]{0,62}[A-Za-z0-9])?$"},"variant":{"type":["string","null"],"minLength":1,"maxLength":64}}},"description":"One entry per run, as the parameters of program.run. Not together with table."},
  "program":{ID,"description":"The program, by its program_id."},
  "program_digest":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$","description":"The version to run; default: the newest released version."},
  "stop_on_failure":{"type":"boolean","description":"Start no further run after one that failed."},
  "use_recorded_inputs":{"type":"boolean","description":"Every run may read the files of the recording that its row does not name."},
  "table":{"type":"string","minLength":1,"maxLength":4096,"path_like":true,"x-extensions":["csv"],"description":"A comma-separated table with one row per run, as a read-root handle."}}}"#,
        result: RESULT,
        event: STARTED,
        fs_effect: "read_root",
        rest: r#""does":["read_files","write_files"],"mcp_projection":"exposed","exposure":["cli","gui","mcp"],"web":"partial","web_note":"Listed bindings only; the web build has no file-system roots for handles.""#,
    },
    Row {
        id: "program.resume_batch",
        title: "Resume program batch",
        description: "Continues a batch that was interrupted, cancelled or stopped by a failure: entries whose run succeeded or failed are left alone, every other entry is run again as a new run. Returns when the batch has ended.",
        params: r#"{"type":"object","additionalProperties":false,"properties":{"batch":{ID,"description":"Default: the newest batch that has an entry left to run."}}}"#,
        result: RESULT,
        event: RESUMED,
        fs_effect: "none",
        rest: r#""does":["read_files","write_files"],"mcp_projection":"exposed","exposure":["cli","gui","mcp"],"web":"available""#,
    },
    Row {
        id: "project.record_batch_run",
        title: "Record batch run",
        description: "Notes which run an entry of a batch is run as, before the run starts, or why it could not start. The process that runs the batch issues it, under the principal that started or resumed the batch.",
        params: r#"{"type":"object","additionalProperties":false,"required":["batch","index"],"properties":{"batch":{ID,"description":"The batch, by its batch_id."},"error":{"type":"string","minLength":1,"maxLength":512,"description":"Why the entry could not start. Not together with run."},"index":{"type":"integer","minimum":0,"maximum":999,"description":"The place of the entry in the batch, from 0."},"run":{ID,"description":"The run that the entry is run as. Not together with error."}}}"#,
        result: r#"{"type":"object","additionalProperties":false,"required":["batch_id"],"properties":{"batch_id":{"type":"string"}}}"#,
        event: RECORDED,
        fs_effect: "none",
        rest: r#""mcp_projection":"never","exposure":["cli"],"web":"available""#,
    },
];

/// The three commands.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let def = |r: &Row| {
        let text = format!(
            r#"{{"id":"{}","major":1,"title":"{}","description":"{}","params_schema":{},"result_schema":{},
            "side_effect":"W2","determinism":"N","idempotency":"none","fs_effect":"{}","undo":"not_undoable","preconditions":[],
            "effects":["{}"],"algorithms":[],"lifecycle":{{"state":"active","since":"2026-12-22"}},"human_only":false,
            "network":"none","cli_bare":false,{}}}"#,
            r.id,
            r.title,
            r.description,
            r.params.replace("{ID", &format!("{{{ID}")),
            crate::play::going::filled(r.result),
            r.fs_effect,
            r.event,
            r.rest,
        );
        CommandDef::from_value(parse(text.as_bytes()).unwrap_or(CValue::Null))
    };
    ROWS.iter().map(def).collect()
}

// ------------------------------------------------------------------ the batch

/// The runs of a project, by ID.
pub type Runs = BTreeMap<Uuid7, RunRecord>;

/// What one entry of a batch binds.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    pub binding: Binding,
    pub variant: Option<String>,
    pub serial: Option<String>,
    /// The files of the part with the digest each had when the batch started; none in a batch of an
    /// older build.
    pub files: Option<BTreeMap<String, Digest>>,
}

/// A try to run an entry: the run it was given, or why it did not start.
#[derive(Debug, Clone, PartialEq)]
enum Attempt {
    Run(Uuid7),
    Refused(String),
}

/// A batch as its events tell it (module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    pub id: Uuid7,
    pub program: Uuid7,
    pub digest: Digest,
    pub stop_on_failure: bool,
    pub use_recorded_inputs: bool,
    pub bindings: Vec<Bound>,
    /// Who started or last resumed it.
    principal: PrincipalRef,
    attempts: Vec<Vec<Attempt>>,
}

/// Where an entry stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not started yet.
    Pending,
    /// Started and without an outcome: running, or cut off with its process.
    Running,
    Succeeded,
    Failed,
    Cancelled,
    /// Left out because an earlier entry failed.
    NotRun,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Pending => "pending",
            State::Running => "running",
            State::Succeeded => "succeeded",
            State::Failed => "failed",
            State::Cancelled => "cancelled",
            State::NotRun => "not_run",
        }
    }
}

/// One entry of a batch as of now.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub index: usize,
    pub run_id: Option<Uuid7>,
    pub state: State,
    /// The runs noted for it before, also one that was cut off or refused before it began.
    pub attempts: Vec<Uuid7>,
    /// Why its run could not start.
    pub error: Option<String>,
    /// Its run failed because it could not write a file ([`RunRecord::could_not_write`]).
    pub not_written: bool,
}

impl Entry {
    /// Whether a resumed batch leaves the entry alone (REQ-004): its run ended. A run that could not
    /// start is no run, and what stopped it, such as a file in the way, may be gone by now. The same holds for
    /// a run that could not write a file, such as on a full disk (decision D-125, 15).
    pub fn is_final(&self) -> bool {
        self.error.is_none() && !self.not_written && matches!(self.state, State::Succeeded | State::Failed)
    }
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

/// That a run has no list of its steps, in words.
pub fn cannot_be_compared(why: &str) -> String {
    format!("the run cannot be compared with another, because its outcome does not list its steps: {why}")
}

impl Batch {
    /// Every entry, with its state from the runs of the project.
    pub fn entries(&self, runs: &Runs) -> Vec<Entry> {
        let mut failed = false;
        let one = |(index, tries): (usize, &Vec<Attempt>)| {
            let (run_id, error, state) = match tries.last() {
                None if failed && self.stop_on_failure => (None, None, State::NotRun),
                None => (None, None, State::Pending),
                Some(Attempt::Refused(e)) => (None, Some(e.clone()), State::Failed),
                Some(Attempt::Run(id)) => {
                    let state = match runs.get(id).map(RunRecord::outcome) {
                        None => State::Pending,
                        Some(Outcome::Pending) => State::Running,
                        Some(Outcome::Succeeded) => State::Succeeded,
                        Some(Outcome::Failed) => State::Failed,
                        Some(Outcome::Cancelled) => State::Cancelled,
                    };
                    (Some(*id), None, state)
                }
            };
            failed |= state == State::Failed;
            let earlier = tries.iter().take(tries.len().saturating_sub(1));
            let attempts = earlier.filter_map(|a| if let Attempt::Run(id) = a { Some(*id) } else { None }).collect();
            let not_written = run_id.and_then(|r| runs.get(&r)).is_some_and(RunRecord::could_not_write);
            Entry { index, run_id, state, attempts, error, not_written }
        };
        self.attempts.iter().enumerate().map(one).collect()
    }

    /// The parameters of `program.run@1` for entry `index`.
    pub fn run_params(&self, index: usize) -> Option<CValue> {
        let b = self.bindings.get(index)?;
        let mut o = BTreeMap::from([
            ("program".to_owned(), s(&self.program.to_string())),
            ("program_digest".to_owned(), s(self.digest.as_str())),
            ("use_recorded_inputs".to_owned(), CValue::Bool(self.use_recorded_inputs)),
        ]);
        o.insert("binding".to_owned(), binding_to_value(&b.binding));
        if let Some(v) = &b.variant {
            o.insert("variant".to_owned(), s(v));
        }
        if let Some(serial) = &b.serial {
            o.insert("serial".to_owned(), s(serial));
        }
        Some(CValue::Obj(o))
    }

    /// Why the prepared run `record` is not the one that entry `index` stands for: a file of the part
    /// holds something else than when the batch started. Under the old row, and its serial, that would
    /// be another part.
    pub fn changed(&self, index: usize, record: &RunRecord) -> Option<String> {
        let then = self.bindings.get(index)?.files.as_ref()?;
        let now = files_of(record);
        let file = now.iter().find(|(f, d)| then.get(*f) != Some(*d)).map(|(f, _)| f);
        let file = file.or_else(|| then.keys().find(|f| !now.contains_key(*f)))?;
        Some(format!("{INPUT_CHANGED}: {file} is not the file it was when the batch started"))
    }

    /// Rows that measure one file: by mistake one part is then in the results under two serials.
    fn twice(&self) -> Vec<CValue> {
        let mut rows: BTreeMap<Digest, (BTreeSet<&String>, BTreeSet<usize>)> = BTreeMap::new();
        for (i, b) in self.bindings.iter().enumerate() {
            for (file, digest) in b.files.iter().flatten() {
                let (files, at) = rows.entry(*digest).or_default();
                files.insert(file);
                at.insert(i.saturating_add(1));
            }
        }
        let one = |(files, at): (BTreeSet<&String>, BTreeSet<usize>)| {
            let same = files.len() == 1;
            let list = |all: Vec<String>| match all.as_slice() {
                [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
                all => all.concat(),
            };
            let (what, named) = (
                if same { "the same file" } else { "files with the same content," },
                list(files.iter().map(|f| (*f).clone()).collect()),
            );
            let rows = list(at.iter().map(usize::to_string).collect());
            let message = format!("rows {rows} read {what} {named}: is it one part under several serials?");
            obj([
                ("code", s(if same { "same_file" } else { "same_content" })),
                ("message", s(&message)),
                ("files", CValue::Arr(files.into_iter().map(|f| s(f)).collect())),
                ("rows", CValue::Arr(at.into_iter().map(|r| CValue::Num(r as f64)).collect())),
            ])
        };
        rows.into_values().filter(|(_, at)| at.len() > 1).map(one).chain(self.one_serial()).collect()
    }

    /// Rows with one serial that read different files: a part that was measured twice, or a wrong serial.
    fn one_serial(&self) -> Vec<CValue> {
        type Files<'a> = Option<&'a BTreeMap<String, Digest>>;
        let mut rows: BTreeMap<&str, Vec<(usize, Files<'_>)>> = BTreeMap::new();
        for (i, b) in self.bindings.iter().enumerate() {
            if let Some(serial) = &b.serial {
                rows.entry(serial).or_default().push((i.saturating_add(1), b.files.as_ref()));
            }
        }
        let content = |files: &Files<'_>| files.map(|f| f.values().copied().collect::<BTreeSet<Digest>>());
        let differ =
            |all: &Vec<(usize, Files<'_>)>| all.iter().map(|(_, f)| content(f)).collect::<BTreeSet<_>>().len() > 1;
        let one = |(serial, all): (&str, Vec<(usize, Files<'_>)>)| {
            let at: Vec<String> = all.iter().map(|(row, _)| row.to_string()).collect();
            let message = format!(
                "rows {} have the serial {serial} and different files: was one part measured twice, or is a serial wrong?",
                at.join(", ")
            );
            obj([
                ("code", s("same_serial")),
                ("files", CValue::Arr(Vec::new())),
                ("message", s(&message)),
                ("rows", CValue::Arr(all.iter().map(|(row, _)| CValue::Num(*row as f64)).collect())),
            ])
        };
        rows.into_iter().filter(|(_, all)| differ(all)).map(one).collect()
    }

    /// The result of the batch commands: the entries, and the results table over their runs. `writable` says
    /// whether a run without an outcome can still be going ([`crate::play::state`]).
    pub fn to_value(&self, runs: &Runs, writable: bool) -> CValue {
        let entries = self.entries(runs);
        // As the run itself is shown, with the reason of one that failed.
        let shown = |e: &Entry| match e.run_id.and_then(|r| runs.get(&r)) {
            Some(run) if e.error.is_none() => {
                let Standing { state, why } = standing(run, writable);
                (state, why.filter(|_| state == "failed").map(|w| format!("{}: {}", w.code, w.text)))
            }
            _ => (e.state.as_str(), e.error.clone()),
        };
        // At most so many handles: the run's own outcome has them all.
        const SHOWN: usize = 20;
        let uncompared = entries.iter().filter_map(|e| {
            let why = runs.get(&e.run_id?)?.steps_missing()?;
            let row = e.index.saturating_add(1);
            Some(obj([
                ("code", s("steps_missing")),
                ("files", CValue::Arr(Vec::new())),
                ("message", s(&format!("row {row}: {}", cannot_be_compared(why)))),
                ("rows", CValue::Arr(vec![CValue::Num(row as f64)])),
            ]))
        });
        let unnamed = entries.iter().filter_map(|e| {
            let files = runs.get(&e.run_id?)?.unrecorded();
            let row = e.index.saturating_add(1);
            let message = format!(
                "row {row} read {} files that the program does not name; the outcome of its run lists them",
                files.len()
            );
            (!files.is_empty()).then(|| {
                obj([
                    ("code", s("unrecorded_files")),
                    ("files", CValue::Arr(files.iter().take(SHOWN).map(|f| s(f)).collect())),
                    ("message", s(&message)),
                    ("rows", CValue::Arr(vec![CValue::Num(row as f64)])),
                ])
            })
        });
        // Two rows of this batch with one file are told above.
        let here: BTreeSet<Uuid7> = entries.iter().flat_map(|e| e.attempts.iter().chain(&e.run_id)).copied().collect();
        // What is true of many rows is told once.
        type Told = (String, String, Vec<String>);
        let mut noted: Vec<(Told, Vec<usize>)> = Vec::new();
        for e in &entries {
            let row = e.index.saturating_add(1);
            let run = e.run_id.and_then(|r| runs.get(&r));
            let same: Vec<SameFile> = run.map(RunRecord::same_files).unwrap_or_default().to_vec();
            let same: Vec<SameFile> = same.into_iter().filter(|f| f.run.is_none_or(|r| !here.contains(&r))).collect();
            let notes = run.map(RunRecord::notes).unwrap_or_default();
            let files: Vec<String> = same.iter().take(SHOWN).map(|f| f.file.clone()).collect();
            for (code, text) in remarks((&same, notes), None, 0) {
                let files = if code == "same_file" { files.clone() } else { Vec::new() };
                let what = (code.to_owned(), text, files);
                match noted.iter_mut().find(|(told, _)| *told == what) {
                    Some((_, rows)) => rows.push(row),
                    None => noted.push((what, vec![row])),
                }
            }
        }
        let noted = noted.into_iter().map(|((code, text, files), rows)| {
            let first: Vec<String> = rows.iter().take(SHOWN).map(usize::to_string).collect();
            let more = rows.len().saturating_sub(SHOWN);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            let which = if rows.len() == 1 { "row" } else { "rows" };
            obj([
                ("code", s(&code)),
                ("files", CValue::Arr(files.iter().map(|f| s(f)).collect())),
                ("message", s(&format!("{which} {}{more}: {text}", first.join(", ")))),
                ("rows", CValue::Arr(rows.into_iter().map(|r| CValue::Num(r as f64)).collect())),
            ])
        });
        // Whoever finds two files of a part has to know which of them counts.
        let moved = entries.iter().filter_map(|e| {
            let run = runs.get(&e.run_id?)?;
            let names = run.other_names()?;
            let row = e.index.saturating_add(1);
            let now: BTreeSet<&String> = names.values().collect();
            let list = |all: &mut dyn Iterator<Item = &String>| {
                let all: Vec<&str> = all.map(String::as_str).collect();
                all.join(", ")
            };
            let earlier: Vec<String> = e.attempts.iter().map(Uuid7::to_string).collect();
            let (id, earlier) = (run.run_id(), earlier.join(", "));
            let first = now.iter().find(|f| is_tables(f)).and_then(|f| tables_beside(f).next());
            let tables = first.map_or(String::new(), |first| {
                let first = first.rsplit('/').next().unwrap_or(&first);
                format!(" The tables of an export are beside its -meta.json under the same name, such as {first}.")
            });
            let message = if names.is_empty() {
                // The steps compute the names, so only what is common to them is known.
                format!(
                    "row {row} was measured again. The files of its run {id} have -{} in their names. One without it is \
                     not of that run: it may be of the earlier {earlier}, or of somebody else",
                    again(&id.to_string())
                )
            } else {
                format!(
                    "row {row} was measured again. The files of its run {id} are {}.{tables} What is still under {} is \
                     not of that run: it may be of the earlier {earlier}, or of somebody else",
                    list(&mut now.iter().copied()),
                    list(&mut names.keys()),
                )
            };
            Some(obj([
                ("code", s("other_names")),
                ("files", CValue::Arr(now.into_iter().map(|f| s(f)).collect())),
                ("message", s(&message)),
                ("rows", CValue::Arr(vec![CValue::Num(row as f64)])),
            ]))
        });
        let unnamed: Vec<CValue> = unnamed.chain(uncompared).chain(noted).chain(moved).collect();
        let serial = |index: usize| self.bindings.get(index).and_then(|b| b.serial.as_deref());
        // A column of its own once a part has a serial.
        let column = "serial".to_owned();
        let columns = if self.bindings.iter().any(|b| b.serial.is_some()) { vec![column.clone()] } else { vec![] };
        let ran: Vec<(usize, &RunRecord)> =
            entries.iter().filter_map(|e| Some((e.index, runs.get(&e.run_id?)?))).collect();
        let named =
            |(index, _): &(usize, _)| serial(*index).map(|v| (column.clone(), v.to_owned())).into_iter().collect();
        let results: Vec<BTreeMap<String, String>> = ran.iter().map(named).collect();
        let rows: Vec<ResultRow<'_>> =
            ran.iter().zip(&results).map(|((_, record), results)| ResultRow { record, results }).collect();
        let mut table = results_table(&rows, &columns);
        // The table counts the runs it is given; a batch counts its entries.
        for (row, (index, _)) in table.rows.iter_mut().zip(&ran) {
            if let Some(cell) = row.get_mut(1) {
                *cell = index.saturating_add(1).to_string();
            }
            let state = entries.get(*index).map(|e| shown(e).0);
            if let (Some(cell), Some(state)) = (row.get_mut(2), state) {
                state.clone_into(cell);
            }
        }
        let texts = |v: &[String]| CValue::Arr(v.iter().map(|c| s(c)).collect());
        let entry = |e: &Entry| {
            let (state, error) = shown(e);
            obj([
                ("attempts", CValue::Arr(e.attempts.iter().map(|a| s(&a.to_string())).collect())),
                ("error", error.as_deref().map_or(CValue::Null, s)),
                ("index", CValue::Num(e.index as f64)),
                ("run_id", e.run_id.map_or(CValue::Null, |r| s(&r.to_string()))),
                ("serial", serial(e.index).map_or(CValue::Null, s)),
                ("state", s(state)),
            ])
        };
        obj([
            ("batch_id", s(&self.id.to_string())),
            (
                "results_table",
                obj([
                    ("header", texts(&table.header)),
                    ("rows", CValue::Arr(table.rows.iter().map(|r| texts(r)).collect())),
                ]),
            ),
            ("runs", CValue::Arr(entries.iter().map(entry).collect())),
            ("warnings", CValue::Arr(self.twice().into_iter().chain(unnamed).collect())),
        ])
    }

    /// Whether every run given to an entry is a run of that entry's binding.
    fn owns(&self, runs: &Runs) -> bool {
        self.attempts.iter().zip(&self.bindings).all(|(tries, bound)| {
            tries.iter().all(|a| match a {
                Attempt::Refused(_) => true,
                Attempt::Run(id) => runs.get(id).is_none_or(|r| {
                    let same_binding = r.variant() == bound.variant.as_deref() && *r.binding() == bound.binding;
                    let same_part = same_binding && r.serial() == bound.serial.as_deref();
                    r.program_id() == self.program && r.program_digest() == self.digest && same_part
                }),
            })
        })
    }
}

// ------------------------------------------------------------------ the fold

/// The batches at the head of `view`, oldest first (module docs). An event outside its own command
/// or the working branch, or one that does not follow from the state before it, is
/// `internal/invariant_violated`.
pub fn batches_at(project: &dyn RunProject, view: &dyn StateView) -> Result<Vec<Batch>, BusError> {
    let mine = |e: &Event| BATCH_EVENTS.contains(&e.type_id().as_str());
    let mut out: Vec<Batch> = Vec::new();
    if !view.project_events().iter().any(|(_, e)| mine(e)) {
        return Ok(out);
    }
    let metas = project.metas()?;
    for (hash, event) in view.project_events().iter().filter(|(_, e)| mine(e)) {
        let meta = metas.get(&Digest::from_bytes(hash.0)).ok_or_else(|| invariant("a batch event has no entry"))?;
        let own = match event.type_id().as_str() {
            STARTED => RUN_BATCH,
            RECORDED => RECORD_BATCH_RUN,
            _ => RESUME_BATCH,
        };
        let applied = if meta.command == own && !meta.branch.starts_with("run/") {
            apply(&mut out, event, meta.kind)
        } else {
            Err("a batch event in an entry of another command or on a run's branch")
        };
        applied.map_err(|e| invariant(&format!("entry {}: {e}", meta.hash.as_str())))?;
    }
    Ok(out)
}

fn apply(out: &mut Vec<Batch>, event: &Event, kind: PrincipalKind) -> Result<(), &'static str> {
    let CValue::Obj(o) = event.body() else { return Err("a batch event is no object") };
    let id = text(o.get("batch")).and_then(Uuid7::parse).ok_or("no batch ID")?;
    let by = || {
        let id = text(o.get("principal")).and_then(|p| PrincipalId::new(p).ok()).ok_or("no principal")?;
        Ok::<_, &'static str>(PrincipalRef { kind, id })
    };
    if event.type_id().as_str() == STARTED {
        if out.iter().any(|b| b.id == id) {
            return Err("the batch is started already");
        }
        let Some(CValue::Arr(items)) = o.get("bindings") else { return Err("no bindings") };
        let bindings = items.iter().map(read_bound).collect::<Option<Vec<_>>>().ok_or("a bad binding")?;
        out.push(Batch {
            id,
            program: text(o.get("program")).and_then(Uuid7::parse).ok_or("no program")?,
            digest: text(o.get("program_digest")).and_then(|d| Digest::parse(d).ok()).ok_or("no digest")?,
            stop_on_failure: o.get("stop_on_failure") == Some(&CValue::Bool(true)),
            use_recorded_inputs: o.get("use_recorded_inputs") == Some(&CValue::Bool(true)),
            attempts: vec![Vec::new(); bindings.len()],
            bindings,
            principal: by()?,
        });
        return Ok(());
    }
    let batch = out.iter_mut().find(|b| b.id == id).ok_or("no such batch")?;
    if event.type_id().as_str() == RESUMED {
        batch.principal = by()?;
        return Ok(());
    }
    if kind != batch.principal.kind {
        return Err("the batch is another principal's");
    }
    let index = match o.get("index") {
        Some(CValue::Num(n)) if *n >= 0.0 && n.fract() == 0.0 => *n as usize,
        _ => return Err("no index"),
    };
    let attempt = match (text(o.get("run")).and_then(Uuid7::parse), text(o.get("error"))) {
        (Some(run), None) => Attempt::Run(run),
        (None, Some(e)) => Attempt::Refused(e.to_owned()),
        _ => return Err("either a run or an error"),
    };
    batch.attempts.get_mut(index).ok_or("no such entry")?.push(attempt);
    Ok(())
}

fn read_bound(v: &CValue) -> Option<Bound> {
    let CValue::Obj(o) = v else { return None };
    let binding = binding_from_value(o.get("binding")?.clone()).ok()?;
    let serial = match o.get("serial") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(v)) if is_serial(v) => Some(v.clone()),
        Some(_) => return None,
    };
    let files = match o.get("files") {
        None => None,
        Some(CValue::Obj(files)) => {
            let one = |(f, d): (&String, &CValue)| Some((f.clone(), Digest::parse(text(Some(d))?).ok()?));
            Some(files.iter().map(one).collect::<Option<_>>()?)
        }
        Some(_) => return None,
    };
    Some(Bound { binding, variant: text(o.get("variant")).map(str::to_owned), serial, files })
}

// ------------------------------------------------------------------ handlers

/// The rows of a comma-separated table with a header line; no field holds a line break.
fn read_csv(bytes: &[u8]) -> Result<Table, String> {
    let dialect =
        Dialect::new(Delimiter::Comma, DecimalMark::Point, true, LineEnding::Lf).map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?.trim_start_matches('\u{feff}');
    // An empty line inside may be a row whose only cell is empty: left out, it would run no part and
    // give the rows after it other numbers.
    let one_column = text.lines().next().is_some_and(|h| !h.contains(','));
    // In a table of one column a last empty line is such a row too, apart from the file's own end.
    let body = if one_column { text } else { text.trim_end_matches(['\r', '\n']) };
    let lines = body.lines().map(|l| l.strip_suffix('\r').unwrap_or(l));
    let mut rows = lines
        .enumerate()
        .map(|(i, l)| if l.is_empty() { Err(format!("line {} is empty", i.saturating_add(1))) } else { Ok((i, l)) })
        .map(|l| {
            l.and_then(|(i, l)| dialect.decode_record(l).map_err(|e| format!("line {}: {e}", i.saturating_add(1))))
        });
    let header = rows.next().ok_or("the table is empty")??;
    Ok(Table { header, rows: rows.collect::<Result<_, _>>()? })
}

/// Which of the three commands a handler answers.
type Answer =
    fn(&dyn RunProject, &CommandDef, &dyn StateView, &CValue, &Principal) -> Result<(Event, CValue), BusError>;

struct BatchCommand {
    project: Arc<dyn RunProject>,
    def: CommandDef,
    answer: Answer,
}

impl Handler for BatchCommand {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let project = self.project.as_ref();
        if project.branch().starts_with("run/") {
            let what = Detail::new("a batch is not part of a run");
            return Err(HandlerError::Refused(BusError::Precondition(PreconditionReason::False, what)));
        }
        let answered = (self.answer)(project, &self.def, view, p.value(), ctx.principal());
        answered.map(|(e, r)| (vec![e], Some(r))).map_err(HandlerError::Refused)
    }
}

fn answered(event: &str, body: CValue, batch: Uuid7) -> Result<(Event, CValue), BusError> {
    Ok((Event::new(EventType::new(event)?, body), obj([("batch_id", s(&batch.to_string()))])))
}

/// The bindings asked for: listed, or the rows of the table.
fn requests(
    project: &dyn RunProject,
    def: &CommandDef,
    state: &ProgramState,
    principal: &Principal,
    params: &BTreeMap<String, CValue>,
) -> Result<Vec<Request>, BusError> {
    let common: BTreeMap<String, CValue> = ["program", "program_digest", "use_recorded_inputs"]
        .into_iter()
        .filter_map(|k| Some((k.to_owned(), params.get(k)?.clone())))
        .collect();
    let base = Request::read(&CValue::Obj(common.clone()))?;
    match (params.get("bindings"), text(params.get("table"))) {
        (Some(CValue::Arr(items)), None) => items
            .iter()
            .map(|item| {
                let mut o = common.clone();
                if let CValue::Obj(i) = item {
                    o.extend(i.clone());
                }
                Request::read(&CValue::Obj(o))
            })
            .collect(),
        (None, Some(handle)) => {
            let mut table = read_csv(&project.read(principal, def, "table", handle, MAX_TABLE_BYTES)?)
                .map_err(|e| schema(&format!("the table does not read: {e}")))?;
            let bytes = base.version(state).and_then(|d| crate::bus::bytes_of(state, base.program, &d));
            let program = bytes.and_then(|b| Program::parse(b).ok()).ok_or_else(|| not_released(base.program))?;
            let catalogue = project.manifest().catalogue();
            let family = Family::from_program(&program, catalogue).map_err(|_| schema(&"the program's parameters"))?;
            let serials = take_serials(&mut table);
            let bindings = bindings_with_catalogue(&table, family.params(), catalogue);
            let (bindings, serials) = both(bindings, serials).map_err(|errors| {
                let one = |e: &CellError| format!("row {}, {}: {}", e.row, e.column, e.code);
                refused_rows(&errors.iter().map(one).collect::<Vec<_>>())
            })?;
            let rows = bindings.into_iter().zip(serials);
            Ok(rows.map(|(binding, serial)| Request { binding, serial, ..base.clone() }).collect())
        }
        _ => Err(schema(&"give bindings or table, one of them")),
    }
}

fn not_released(program: Uuid7) -> BusError {
    let what = format!("program_not_found: {program} has no such released version");
    BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&what))
}

/// Both values, or the errors of both in the order of the rows.
fn both<A, B>(a: Result<A, Vec<CellError>>, b: Result<B, Vec<CellError>>) -> Result<(A, B), Vec<CellError>> {
    match (a, b) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (a, b) => {
            let mut errors = a.err().unwrap_or_default();
            errors.extend(b.err().unwrap_or_default());
            errors.sort();
            Err(errors)
        }
    }
}

/// `binding_invalid`, with the first problems (a detail is short).
fn refused_rows(problems: &[String]) -> BusError {
    let shown = problems.iter().take(8).cloned().collect::<Vec<_>>().join("; ");
    let more = problems.len().saturating_sub(8);
    let more = if more == 0 { String::new() } else { format!("; and {more} more") };
    BusError::Validation(ValidationReason::Schema, Detail::new(&format!("binding_invalid: {shown}{more}")))
}

fn start(
    project: &dyn RunProject,
    def: &CommandDef,
    view: &dyn StateView,
    params: &CValue,
    principal: &Principal,
) -> Result<(Event, CValue), BusError> {
    let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
    let state = state_at(project, view)?;
    let requests = requests(project, def, &state, principal, o)?;
    if requests.is_empty() || requests.len() > MAX_ENTRIES {
        return Err(schema(&format!("a batch has 1 to {MAX_ENTRIES} entries")));
    }
    let (mut records, mut problems, mut first) = (Vec::new(), Vec::new(), None);
    let known = Known::default();
    for (i, r) in requests.iter().enumerate() {
        match plan(project, &state, principal, r, project.new_id()?, &known) {
            Ok(p) => records.push(p.record),
            Err(e) => {
                problems.push(format!("row {}: {}", i.saturating_add(1), e.detail().as_untrusted_str()));
                first.get_or_insert(e);
            }
        }
    }
    match (first, problems.len() == requests.len()) {
        // Every row refused alike is about the program, not about a row.
        (Some(e), true) if !matches!(e, BusError::Validation(..)) => return Err(e),
        (Some(_), _) => return Err(refused_rows(&problems)),
        (None, _) => {}
    }
    let Some(one) = records.first() else { return Err(invariant("a batch without a run")) };
    if records.iter().any(|r| r.lifecycle_state() != LifeState::Released) {
        return Err(not_released(one.program_id()));
    }
    let batch = project.new_id()?;
    let bound = |r: &RunRecord| {
        obj([
            ("binding", binding_to_value(r.binding())),
            ("files", CValue::Obj(files_of(r).into_iter().map(|(f, d)| (f, s(d.as_str()))).collect())),
            ("serial", r.serial().map_or(CValue::Null, s)),
            ("variant", r.variant().map_or(CValue::Null, s)),
        ])
    };
    let body = obj([
        ("batch", s(&batch.to_string())),
        ("bindings", CValue::Arr(records.iter().map(bound).collect())),
        ("principal", s(principal.id().as_str())),
        ("program", s(&one.program_id().to_string())),
        ("program_digest", s(one.program_digest().as_str())),
        ("stop_on_failure", CValue::Bool(o.get("stop_on_failure") == Some(&CValue::Bool(true)))),
        ("use_recorded_inputs", CValue::Bool(o.get("use_recorded_inputs") == Some(&CValue::Bool(true)))),
    ]);
    answered(STARTED, body, batch)
}

/// The files of the part that `record` reads, by handle.
fn files_of(record: &RunRecord) -> BTreeMap<String, Digest> {
    let inputs = record.inputs().values().map(|i| (i.handle.clone(), i.sha256));
    inputs.chain(record.step_files().iter().map(|(f, d)| (f.clone(), *d))).collect()
}

/// The batch `id` of the project and its runs; every run must be one of its entry's binding.
pub fn batch_with_runs(
    project: &dyn RunProject,
    view: &dyn StateView,
    pick: impl Fn(&Batch, &Runs) -> bool,
) -> Result<Option<(Batch, Arc<Runs>)>, BusError> {
    let batches = batches_at(project, view)?;
    let runs = if batches.is_empty() { Arc::default() } else { project.runs()? };
    let Some(batch) = batches.into_iter().rfind(|b| pick(b, &runs)) else { return Ok(None) };
    if !batch.owns(&runs) {
        return Err(invariant("a run of the batch is not a run of its entry"));
    }
    Ok(Some((batch, runs)))
}

fn not_found() -> BusError {
    BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("batch_not_found"))
}

/// Why there is no batch to resume: all have ended, or it is on a branch that the caller does not work on. The
/// branches of an agent go with its session, so a new session does not see what the last one started.
fn none_here(project: &dyn RunProject, view: &dyn StateView, named: Option<Uuid7>) -> Result<BusError, BusError> {
    let here = batches_at(project, view)?;
    let (metas, on) = (project.metas()?, project.branch());
    let others = metas.values().filter(|m| m.command == RUN_BATCH && m.branch != on && m.branch != "main");
    let others: BTreeSet<&str> = others.map(|m| m.branch.as_str()).collect();
    let others: Vec<&str> = others.iter().rev().take(5).copied().collect();
    let elsewhere = if others.is_empty() {
        String::new()
    } else {
        let on = others.join(", ");
        format!(
            ". Batches were also started on {on}: if you mean one of those, take its branch into main with \
             journal.promote_branch@1 first, then resume it by its ID"
        )
    };
    if let (None, Some(last)) = (named, here.last()) {
        let id = last.id;
        let what = format!("batch_complete: every row of every batch on {on} has ended, last of {id}{elsewhere}");
        return Ok(BusError::Precondition(PreconditionReason::False, Detail::new(&what)));
    }
    let what = format!("batch_not_found: {on} has no such batch{elsewhere}");
    Ok(BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&what)))
}

/// Whether the version that `batch` runs is still released, so that it can be resumed.
pub(crate) fn resumable(state: &ProgramState, batch: &Batch) -> bool {
    let version = state.life().by_digest(&ArtifactId::Program(batch.program), &batch.digest);
    version.map(|v| v.state) == Some(LifeState::Released)
}

fn resume(
    project: &dyn RunProject,
    _: &CommandDef,
    view: &dyn StateView,
    params: &CValue,
    principal: &Principal,
) -> Result<(Event, CValue), BusError> {
    let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
    let left = |b: &Batch, runs: &Runs| b.entries(runs).iter().any(|e| !e.is_final());
    let named = text(o.get("batch")).and_then(Uuid7::parse);
    // Without an ID the batch that was cut off, since its caller never saw one. One that only has
    // entries that could not start or could not write a file ended with an answer, so it comes after.
    let cut =
        |b: &Batch, runs: &Runs| b.entries(runs).iter().any(|e| !e.is_final() && e.error.is_none() && !e.not_written);
    let found = match named {
        Some(id) => batch_with_runs(project, view, |b, _| b.id == id)?,
        None => match batch_with_runs(project, view, cut)? {
            None => batch_with_runs(project, view, left)?,
            found => found,
        },
    };
    let (batch, runs) = match found {
        Some(found) => found,
        None => return Err(none_here(project, view, named)?),
    };
    let refuse = |what: &str| BusError::Precondition(PreconditionReason::False, Detail::new(what));
    if !left(&batch, &runs) {
        return Err(refuse("batch_complete: every entry has ended"));
    }
    if !resumable(&state_at(project, view)?, &batch) {
        return Err(refuse("program_changed: the batch's program version is no longer released"));
    }
    let body = obj([("batch", s(&batch.id.to_string())), ("principal", s(principal.id().as_str()))]);
    answered(RESUMED, body, batch.id)
}

fn record(
    project: &dyn RunProject,
    _: &CommandDef,
    view: &dyn StateView,
    params: &CValue,
    principal: &Principal,
) -> Result<(Event, CValue), BusError> {
    let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
    let id = text(o.get("batch")).and_then(Uuid7::parse).ok_or_else(|| schema(&"batch is no batch ID"))?;
    let (batch, runs) = batch_with_runs(project, view, |b, _| b.id == id)?.ok_or_else(not_found)?;
    if batch.principal != principal.reference() {
        return Err(BusError::Policy(PolicyReason::NotJobOwner, Detail::new("the batch is another principal's")));
    }
    let index = match o.get("index") {
        Some(CValue::Num(n)) => *n as usize,
        _ => return Err(schema(&"index is no number")),
    };
    let known: BTreeSet<Uuid7> = batch.entries(&runs).iter().filter_map(|e| e.run_id).collect();
    match batch.entries(&runs).get(index) {
        None => return Err(schema(&"the batch has no such entry")),
        Some(e) if e.is_final() => {
            let what = Detail::new("the entry has ended");
            return Err(BusError::Precondition(PreconditionReason::InvalidTransition, what));
        }
        Some(_) => {}
    }
    // Named before it starts, so nobody's finished run can be taken for this entry's.
    if text(o.get("run")).and_then(Uuid7::parse).is_some_and(|r| runs.contains_key(&r) || known.contains(&r)) {
        return Err(BusError::Conflict(ConflictReason::IdCollision, Detail::new("the run is there already")));
    }
    let event = Event::new(EventType::new(RECORDED)?, params.clone());
    apply(&mut vec![batch], &event, principal.kind()).map_err(|e| schema(&e))?;
    Ok((event, obj([("batch_id", s(&id.to_string()))])))
}

/// Registers the three handlers.
pub fn register(set: &mut HandlerSet, project: &Arc<dyn RunProject>) -> Result<(), BusError> {
    for def in command_defs().map_err(|e| invariant(&e.to_string()))? {
        let answer: Answer = match def.id.as_str() {
            "program.run_batch" => start,
            "program.resume_batch" => resume,
            _ => record,
        };
        set.register(def.clone(), Box::new(BatchCommand { project: Arc::clone(project), def, answer }))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic, clippy::unwrap_used)]
    use super::*;

    /// A batch started by an older build has no serials and no word on recorded files.
    #[test]
    fn a_batch_of_an_older_build_reads() {
        let id = "0190d000-0000-7000-8000-000000000001";
        let bound = |more: &str| format!(r#"{{"binding":{{}},"variant":null{more}}}"#);
        let body = |b: &str| {
            let digest = format!("sha256:{}", "a".repeat(64));
            let text = format!(
                r#"{{"batch":"{id}","bindings":[{b}],"principal":"p","program":"{id}","program_digest":"{digest}","stop_on_failure":true}}"#
            );
            Event::new(EventType::new(STARTED).unwrap(), parse(text.as_bytes()).unwrap())
        };
        let read = |b: &str| {
            let mut out = Vec::new();
            apply(&mut out, &body(b), PrincipalKind::Script).map(|()| out.remove(0))
        };
        let old = read(&bound("")).unwrap();
        assert_eq!((old.bindings[0].serial.as_deref(), old.use_recorded_inputs), (None, false));
        let CValue::Obj(params) = old.run_params(0).unwrap() else { return };
        assert!(!params.contains_key("serial"));
        assert_eq!(read(&bound(r#","serial":"SN-1""#)).unwrap().bindings[0].serial.as_deref(), Some("SN-1"));
        assert!(read(&bound(r#","serial":"../x""#)).is_err());
    }

    /// A run whose outcome has no list of steps ended well and still cannot be compared: the batch says so,
    /// with the reason, for the row.
    #[test]
    fn a_batch_says_which_run_cannot_be_compared() {
        let id = "0190d000-0000-7000-8000-000000000001";
        let digest = Digest::from_bytes([7; 32]);
        let record = format!(
            r#"{{"binding":{{}},"branch":"run/{id}","inputs":{{}},"lifecycle_state":"released","outcome":"pending","override_deprecated":false,"principal":{{"id":"p","kind":"script"}},"program_digest":"{}","program_id":"{id}","program_version":1,"run_id":"{id}","trial":false,"variant":null}}"#,
            digest.as_str()
        );
        let run = Uuid7::parse(id).unwrap();
        let mut runs = Runs::from([(run, RunRecord::from_value(&parse(record.as_bytes()).unwrap()).unwrap())]);
        let meta = fid_program_rec::state::EntryMeta {
            seq: 2,
            hash: digest,
            kind: PrincipalKind::Script,
            command: crate::FINALISE_RUN_COMMAND.to_owned(),
            branch: format!("run/{id}"),
        };
        let why = "the run sent 20001 steps, and a list has at most 20000";
        let body = format!(r#"{{"outcome":"succeeded","run":"{id}","steps_missing":"{why}"}}"#);
        crate::bus::fold_run(&mut runs, &meta, &parse(body.as_bytes()).unwrap()).unwrap();
        let bound = Bound { binding: Binding::new(), variant: None, serial: None, files: None };
        let batch = Batch {
            id: run,
            program: run,
            digest,
            stop_on_failure: false,
            use_recorded_inputs: false,
            bindings: vec![bound],
            principal: PrincipalRef { kind: PrincipalKind::Script, id: PrincipalId::new("p").unwrap() },
            attempts: vec![vec![Attempt::Run(run)]],
        };
        let CValue::Obj(shown) = batch.to_value(&runs, true) else { panic!("no object") };
        let text = String::from_utf8(fid_canon::to_canonical_bytes(&shown["warnings"]).unwrap()).unwrap();
        assert!(text.contains("steps_missing") && text.contains("row 1: the run cannot be compared"), "{text}");
        assert!(text.contains(why), "{text}");
        // The screen beside the batch and the look-up of the run say it too.
        let now = crate::play::live::BatchNow::new(&batch, &batch.entries(&runs), &runs);
        assert_eq!(now.rows[0].state, State::Succeeded);
        assert!(now.rows[0].remarks[0].contains(why), "{now:?}");
        let run = &runs[&run];
        let told = CValue::Arr(crate::play::state::warnings_of(crate::play::state::remarks_of(run)));
        assert!(matches!(&told, CValue::Arr(w) if w.len() == 1), "{told:?}");
    }
}
