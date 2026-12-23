//! `program.run@1` and `project.finalise_run@1` on the project bus (spec nodes
//! `AUTO.RUN.EXEC.CMD`, `AUTO.RUN.EXEC.BRANCH`; decision D-081).
//!
//! A run is more than one command: it opens a branch, issues every step as its own command and
//! writes an outcome. No handler can do that, so the process's host does (`fid-compose`), and the
//! two commands here are its first and last entry on the run's branch:
//!
//! - **`program.run@1`** on `run/<run_id>` prepares the run again under the principal of the call
//!   ([`prepare_run`]) and returns its `RunStarted` event, the Run entity, and `RunStageOpened`, which gives the run
//!   its own stage (decision D-099). The parameters must be
//!   exactly the run's ([`crate::run_params`]), and [`RunLedger::precommit`] judges the event as the fold
//!   will. On any other branch only a **dry run** is answered: the same checks, with a new run ID
//!   and no branch in the record. The host starts with one, so that a refused run leaves nothing
//!   in the journal, and a call that is not a dry run is refused there.
//! - **`project.finalise_run@1`** on `run/<run_id>` writes the outcome of the pending run once,
//!   under the run's own principal.
//!
//! The parameters a person gives `program.run@1` may leave out what [`crate::run_params`] fills in:
//! [`Request::read`] reads both forms.

use crate::ledger::{run_started, RunEntry, RunLedger, RUN_STARTED};
use crate::prepare::{
    prepare_run, BindCtx, BindingSource, InputSource, ProgramRef, RunError, RunFlags, RunIds, RunPlan,
};
use crate::recalc::Calculated;
use crate::record::{run_branch, run_stage, NamesBefore, Outcome, RunRecord, SameFile};
use fid_bus::error::{BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PolicyReason};
use fid_bus::error::{PreconditionReason, ValidationReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::policy::projection::params_commitment;
use fid_bus::principal::Principal;
use fid_canon::{parse, CValue};
use fid_program::interp::links::{identities, Elements};
use fid_program::output::{
    call_files, has_placeholder, is_part_file, is_serial, outputs, reads, resolve, tables_beside, wants_serial,
    with_names, words, written, Output, RUN,
};
use fid_program::{
    binding_from_value, binding_to_value, Binding, BoundValue, Family, ParamType, Program, StepKind, Uuid7,
};
use fid_program_rec::bus::{state_at, ProgramHost};
use fid_program_rec::life::{ArtifactId, LifeState};
use fid_program_rec::state::{EntryMeta, ProgramState};
use fid_registry::{CommandDef, CommandRef, DefError, Manifest};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::sync::Arc;

/// `program.run@1`.
pub const PROGRAM_RUN: &str = "program.run@1";
/// The event of `project.finalise_run@1`: `{"outcome", "run"}`, `steps` or
/// `steps_missing` ([`crate::steps`]), and `unrecorded_files` if there are any.
pub const RUN_FINISHED: &str = "RunFinished";
/// The event types the runs of a branch are folded from.
pub const RUN_EVENTS: [&str; 3] = [RUN_FINISHED, crate::inputs::RUN_INPUTS_RECORDED, RUN_STARTED];
/// The event that opens the run's stage, in the entry of [`RUN_STARTED`] (decision D-099).
pub const RUN_STAGE_OPENED: &str = "RunStageOpened";

const RUN_DEF: &str = r#"{
 "id":"program.run","major":1,"title":"Run program",
 "description":"Runs a program version on the given inputs, on a journal branch of its own. A released program runs as it is; a draft or registered one only as a trial. Returns when the run has ended, with its outcome. To an assistant it answers earlier if the run takes long or asks something: see going.",
 "params_schema":{"type":"object","additionalProperties":false,"required":["program"],"properties":{
  "binding":{"type":"object","description":"The program's parameters by name; a quantity is {unit, value}. Not together with variant: inputs names the files a variant leaves open."},
  "inputs":{"type":"object","additionalProperties":{"type":"string","minLength":1,"maxLength":4096},"description":"The files of the run by parameter name, as read-root handles; the same as giving them in binding."},
  "other_names":{"type":"boolean","description":"Put -resumed- and the end of the run ID into the name of every file the run writes, unless {run} is in it. For a part whose earlier run was cut off, so that its files may still be there: no run replaces a file. program.resume_batch@1 does it by itself."},
  "override_deprecated":{"type":"boolean","description":"Run a deprecated version all the same."},
  "program":{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The program: program_id in the answer of the command that made it, or of program.list_operator_programs@1."},
  "program_digest":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$","description":"The version to run; default: the open draft for a trial run, else the newest released version."},
  "serial":{"type":["string","null"],"pattern":"^[A-Za-z0-9]([A-Za-z0-9._-]{0,62}[A-Za-z0-9])?$","description":"The serial of the part. It stands for {serial} in the names of the files the program writes."},
  "trial":{"type":"boolean","description":"Mark the run as a trial."},
  "use_recorded_inputs":{"type":"boolean","description":"Read the files of the recording that this call does not name. Without it a run names every input file."},
  "variant":{"type":["string","null"],"minLength":1,"maxLength":64,"description":"A named variant of the program's part family."}}},
 "result_schema":{"type":"object","additionalProperties":false,"required":["branch","program_digest","program_version","run_id","stage"],"properties":{
  "branch":{"type":"string"},
  "program_digest":{"type":"string","description":"The version that ran."},
  "program_version":{"type":["integer","null"],"description":"Its number; null for a draft."},
  "error":{"type":["object","null"],"additionalProperties":false,"required":["advice","code","detail","text"],"properties":{"advice":{"type":["string","null"],"description":"What a person can do about it."},"code":{"type":"string"},"detail":{"x-untrusted":true},"text":{"type":"string","description":"The reason in words."}}},
  "failed_step":{"type":["object","null"],"additionalProperties":false,"required":["iteration_path","step_id"],"properties":{"iteration_path":{"type":"array","items":{"type":"integer"}},"step_id":{"type":"string"}}},
  "going":{GOING},
  "outcome":{"enum":["succeeded","failed","cancelled"]},
  "run_id":{"type":"string"},
  "stage":{"type":"string","description":"The stage of the run, which holds its results."},
  "steps_missing":{"type":["string","null"],"description":"Why the outcome does not list the steps of the run; null if it does. Such a run cannot be compared with another."},
  "steps_run":{"type":"integer","minimum":0},
  "unrecorded_files":{"type":"array","maxItems":1000,"description":"Files that a step read although the program names them nowhere, such as those a list of files names, with what they held.","items":{"type":"object","additionalProperties":false,"required":["digest","handle","step"],"properties":{"digest":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$"},"handle":{"type":"string","minLength":1,"maxLength":4096},"step":{"type":"string"}}}},
  "warnings":{WARN},
  "whereabouts":{"x-untrusted":false,"type":"string","description":"Where the results are, and how they get into main."}}},
 "side_effect":"W2","mcp_projection":"exposed","determinism":"N","idempotency":"none","fs_effect":"none","does":["read_files","write_files"],"undo":"not_undoable",
 "preconditions":[],"effects":["RunStageOpened","RunStarted"],"algorithms":[],"exposure":["cli","gui","mcp"],
 "lifecycle":{"state":"active","since":"2026-12-22"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

const FINALISE_DEF: &str = r#"{
 "id":"project.finalise_run","major":1,"title":"Finalise run",
 "description":"Writes the outcome of a program run on the run's own branch, once. The process that runs the program issues it; on any other branch it is refused.",
 "params_schema":{"type":"object","additionalProperties":false,"required":["outcome","run"],"properties":{
  "calculated":{CALCULATED},
  "failure":{"type":"object","additionalProperties":false,"required":["code","step","text"],"description":"Why the run failed and at which step; none if it failed before its first step or at its end.","properties":{"code":{"type":"string","minLength":1,"maxLength":200},"step":{"type":["string","null"]},"text":{"type":"string","minLength":1,"maxLength":500}}},
  "from_inputs":{ROWS},
  "notes":{"type":"array","maxItems":50,"description":"What a person has to know of the run all the same: what an import warned of, or that a file names another part than the serial.","items":{"type":"object","additionalProperties":false,"required":["code","text"],"properties":{"code":{"enum":["algorithm_changed","import_warning","other_part"]},"text":{"type":"string","minLength":1,"maxLength":500}}}},
  "outcome":{"enum":["succeeded","failed","cancelled"],"description":"How the run ended."},
  "part_names":{"type":"array","maxItems":20,"items":{"type":"string","minLength":1,"maxLength":200},"description":"The names of parts and pieces in the results of the run, as its files write them."},
  "steps":{"type":"array","maxItems":20000,"description":"The steps the run sent, in that order: the entry each wrote or, if it wrote none, the digest of its result. They are compared with the entries of the branch.","items":{"type":"object","additionalProperties":false,"required":["entry","iteration_path","result","step"],"properties":{"entry":{"type":["string","null"],"pattern":"^sha256:[0-9a-f]{64}$"},"iteration_path":{"type":"array","maxItems":64,"items":{"type":"integer","minimum":0}},"result":{"type":["string","null"],"pattern":"^sha256:[0-9a-f]{64}$"},"step":{"type":"string"}}}},
  "steps_missing":{"type":"string","maxLength":500,"description":"Why there is no list of steps. Such a run cannot be compared."},
  "run":{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The run, by its run_id."},
  "unrecorded_files":{"type":"array","maxItems":1000,"description":"Files that a step read although the program names them nowhere, such as those a list of files names, with what they held.","items":{"type":"object","additionalProperties":false,"required":["digest","handle","step"],"properties":{"digest":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$"},"handle":{"type":"string","minLength":1,"maxLength":4096},"step":{"type":"string"}}}}}},
 "result_schema":{"type":"object","additionalProperties":false,"required":["outcome","run"],"properties":{
  "outcome":{"type":"string"},"run":{"type":"string"},
  "unrecorded_files":{"type":"array","maxItems":1000,"description":"Files that a step read although the program names them nowhere, such as those a list of files names, with what they held.","items":{"type":"object","additionalProperties":false,"required":["digest","handle","step"],"properties":{"digest":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$"},"handle":{"type":"string","minLength":1,"maxLength":4096},"step":{"type":"string"}}}}}},
 "side_effect":"W2","mcp_projection":"never","determinism":"D0","idempotency":"none","fs_effect":"none","undo":"not_undoable",
 "preconditions":[],"effects":["RunFinished"],"algorithms":[],"exposure":["cli"],
 "lifecycle":{"state":"active","since":"2026-12-22"},"human_only":false,"network":"none","web":"available","cli_bare":false}"#;

/// `program.run@1` and `project.finalise_run@1`, and the commands of [`crate::batch`] and
/// [`crate::play`].
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let mut defs = own_defs()?;
    defs.push(crate::inputs::command_def()?);
    defs.extend(crate::batch::command_defs()?);
    defs.extend([crate::play::answer::command_def()?, crate::play::select::command_def()?]);
    defs.extend([crate::play::results::command_def()?, crate::play::going::command_def()?]);
    defs.extend(crate::play::state::command_defs()?);
    Ok(defs)
}

fn own_defs() -> Result<Vec<CommandDef>, DefError> {
    [RUN_DEF, FINALISE_DEF]
        .into_iter()
        .map(|t| {
            crate::play::going::filled(
                &t.replace("{WARN}", crate::play::state::WARNINGS)
                    .replace("{ROWS}", crate::inputs::ROWS)
                    .replace("{CALCULATED}", crate::recalc::SCHEMA),
            )
        })
        .map(|t| CommandDef::from_value(parse(t.as_bytes()).unwrap_or(CValue::Null)))
        .collect()
}

/// What the run commands read of the project, besides the program state.
pub trait RunProject: ProgramHost {
    /// Opens the file `handle` bound to parameter `param`, through the bus file policy for
    /// `principal`; `Err` is display-safe.
    fn open_input(&self, principal: &Principal, param: &str, handle: &str) -> Result<Box<dyn Read>, String>;
    /// The digest of that file, of any size. A host that records what a command reads records it here.
    fn input_digest(&self, principal: &Principal, param: &str, handle: &str) -> Result<Digest, String> {
        crate::sha256_stream(self.open_input(principal, param, handle)?)
    }
    /// The digest of the file `handle` as `param` of the command `def` reads it, of any size; `Err` is
    /// display-safe.
    fn file_digest(&self, principal: &Principal, def: &CommandDef, param: &str, handle: &str)
        -> Result<Digest, String>;
    /// `Err` says why a step of the run could not write the file `handle`: it is there already, its
    /// folder is not, or no command may write there. Nothing is written.
    fn check_output(&self, principal: &Principal, def: &CommandDef, param: &str, handle: &str) -> Result<(), String>;
    /// The namespace of the project's derived IDs.
    fn namespace(&self) -> fid_project::Uuid;
    /// Whether this process has the project open for writing, which only one can have.
    fn is_writable(&self) -> bool;
    /// The content of every file that was imported outside of a run. The default knows none.
    fn imported(&self) -> Result<Arc<BTreeSet<Digest>>, BusError> {
        Ok(Arc::default())
    }
    /// Every run of the project, on whichever branch, with its outcome: [`fold_run`] over the
    /// verified journal.
    fn runs(&self) -> Result<Arc<BTreeMap<Uuid7, RunRecord>>, BusError>;
    /// What the stage of `run` holds at the end of its branch.
    fn results(&self, run: &RunRecord) -> Result<crate::play::results::RunResults, BusError>;
    /// The [`RUN_STAGE_OPENED`] event of a run that starts at the state `view`: a stage
    /// [`crate::run_stage`] with the label `run/<run_id>` becomes the active one, and those of the
    /// `shared` elements that are current in the stage in use have the same values in it.
    fn open_stage(
        &self,
        view: &dyn StateView,
        record: &RunRecord,
        shared: &BTreeSet<String>,
    ) -> Result<Event, BusError>;
}

pub(crate) fn schema(e: &dyn std::fmt::Display) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(&e.to_string()))
}

pub(crate) fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

pub(crate) fn text(v: Option<&CValue>) -> Option<&str> {
    match v {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// The bus error of a refused preparation; its detail starts with the library's code.
pub fn from_run(e: &RunError) -> BusError {
    let d = Detail::new(&e.to_string());
    match e {
        RunError::NotReleased { .. } | RunError::OverrideRefused { .. } | RunError::Deprecated { .. } => {
            BusError::Policy(PolicyReason::ClassForbidden, d)
        }
        RunError::BindingInvalid { .. } => BusError::Validation(ValidationReason::Schema, d),
        RunError::InputUnreadable { .. } => BusError::Precondition(PreconditionReason::False, d),
        RunError::ProgramNotFound => BusError::NotFound(NotFoundReason::UnknownEntity, d),
        RunError::Internal { .. } => BusError::Internal(InternalReason::HandlerFailed, d),
    }
}

/// A run as its caller asks for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub program: Uuid7,
    pub digest: Option<Digest>,
    pub binding: Binding,
    pub variant: Option<String>,
    /// The files named apart from the binding, by parameter.
    pub inputs: BTreeMap<String, String>,
    pub serial: Option<String>,
    pub use_recorded_inputs: bool,
    /// The names of the files may be taken by an earlier run of the part.
    pub other_names: bool,
    pub flags: RunFlags,
}

impl Request {
    /// Reads the parameters (module docs).
    pub fn read(params: &CValue) -> Result<Request, BusError> {
        let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
        let program =
            text(o.get("program")).and_then(Uuid7::parse).ok_or_else(|| schema(&"program is no program ID"))?;
        let digest = text(o.get("program_digest")).map(Digest::parse).transpose();
        let digest = digest.map_err(|_| schema(&"program_digest is no digest"))?;
        let empty = CValue::Obj(BTreeMap::new());
        let binding = o.get("binding").cloned().unwrap_or(empty);
        let binding = binding_from_value(binding).map_err(|e| schema(&e.code()))?;
        let variant = text(o.get("variant")).map(str::to_owned);
        let flag = |k: &str| matches!(o.get(k), Some(CValue::Bool(true)));
        let mut inputs = BTreeMap::new();
        if let Some(CValue::Obj(named)) = o.get("inputs") {
            for (param, handle) in named {
                let handle = text(Some(handle)).ok_or_else(|| schema(&"an input is no file handle"))?;
                inputs.insert(param.clone(), handle.to_owned());
            }
        }
        let serial = text(o.get("serial")).map(str::to_owned);
        if serial.as_deref().is_some_and(|s| !is_serial(s)) {
            return Err(schema(&"serial is no serial"));
        }
        let flags = RunFlags { trial: flag("trial"), override_deprecated: flag("override_deprecated") };
        Ok(Request {
            program,
            digest,
            binding,
            variant,
            inputs,
            serial,
            use_recorded_inputs: flag("use_recorded_inputs"),
            other_names: flag("other_names"),
            flags,
        })
    }
}

struct Files<'a>(&'a dyn RunProject);

impl InputSource for Files<'_> {
    fn open(&self, principal: &Principal, param: &str, handle: &str) -> Result<Box<dyn Read + '_>, String> {
        self.0.open_input(principal, param, handle).map(|r| r as Box<dyn Read>)
    }

    fn digest(&self, principal: &Principal, param: &str, handle: &str) -> Result<Digest, String> {
        self.0.input_digest(principal, param, handle)
    }
}

/// The elements that keep their values in the run's stage: what the program version shares and what
/// the caller gives it.
fn kept_by(state: &ProgramState, record: &RunRecord) -> Result<BTreeSet<String>, BusError> {
    let (id, digest) = (record.program_id(), record.program_digest());
    let draft = state.draft(&id).filter(|p| p.digest().ok() == Some(digest)).map(|p| p.meta.clone());
    let stored = || Some(fid_program::Program::parse(bytes_of(state, id, &digest)?).ok()?.meta);
    let meta = draft.or_else(stored).ok_or_else(|| invariant("the program version is gone"))?;
    let mut kept = Elements::read(&meta).map(|e| e.shared).map_err(schema_text)?;
    identities(&binding_to_value(record.binding()), &mut kept);
    Ok(kept)
}

fn schema_text(e: &'static str) -> BusError {
    schema(&e)
}

/// The one run ID of a preparation.
struct Given(Option<Uuid7>);

impl RunIds for Given {
    fn next_run_id(&mut self) -> Result<Uuid7, String> {
        self.0.take().ok_or_else(|| "the run ID was used".to_owned())
    }
}

impl Request {
    /// The version asked for; else for a trial run the open draft, since that is what its author
    /// tries out; else the newest released version.
    pub fn version(&self, state: &ProgramState) -> Option<Digest> {
        let versions = || state.life().versions(&ArtifactId::Program(self.program));
        let released = || versions().iter().rfind(|v| v.state == LifeState::Released).map(|v| v.digest);
        let open = || state.draft(&self.program).filter(|_| self.flags.trial).and_then(|p| p.digest().ok());
        self.digest.or_else(open).or_else(released)
    }
}

/// The digest and the number of the version a run is of, as a result shows them.
pub fn version_of(record: &RunRecord) -> (CValue, CValue) {
    let version = record.program_version().map_or(CValue::Null, |v| CValue::Num(v as f64));
    (CValue::Str(record.program_digest().as_str().to_owned()), version)
}

/// What the preparations of one call share, since a batch prepares many runs: the files that the runs
/// prepared so far will write.
#[derive(Default)]
pub struct Known {
    files: std::cell::RefCell<BTreeSet<String>>,
    /// The shared files read so far.
    shared: std::cell::RefCell<BTreeMap<String, Digest>>,
}

/// The files of the recording that a run would read and nobody named: a parameter with its default
/// and a literal in a step, but no shared file and none that an earlier step of the run writes.
///
/// `made` says whether a handle leads to the file that its link names; a default that no step uses is
/// not read.
fn recorded_inputs(
    p: &Program,
    manifest: &Manifest,
    elements: &Elements,
    bound: &Binding,
    used: &BTreeSet<String>,
    made: &dyn Fn(&str, &str) -> bool,
) -> Vec<String> {
    let followed = |file: &String| elements.files.get(file).is_some_and(|l| made(file, &l.target));
    let own = |file: &String| elements.shared.contains(file) || followed(file) || has_placeholder(file);
    // A default is one part's file, whatever the program calls it: what is shared stays in its step.
    let unnamed = defaults(p).into_iter().filter(|(param, _)| !bound.contains_key(param));
    let unnamed = unnamed.filter(|(param, _)| used.contains(param));
    let mut out: Vec<String> = unnamed.map(|(param, file)| format!("{param} ({file})")).collect();
    let mut literals: Vec<String> = reads(p, manifest).into_iter().map(|r| r.file).filter(|f| !own(f)).collect();
    literals.sort_unstable();
    literals.dedup();
    out.extend(literals.into_iter().map(|file| format!("{file} (written into a step: lift it first)")));
    out
}

/// The files that every run of `p` shares, each with what it holds now, which is what the program was made
/// with. Refused if one is another file by now, or cannot be read.
pub(crate) fn shared_files(
    project: &dyn RunProject,
    principal: &Principal,
    p: &Program,
    manifest: &Manifest,
    elements: &Elements,
    known: &Known,
) -> Result<BTreeMap<String, Digest>, BusError> {
    let mut out = BTreeMap::new();
    for r in reads(p, manifest).into_iter().filter(|r| elements.shared.contains(&r.file)) {
        if is_part_file(&r.command.id, &r.param) {
            return Err(schema(&format!("not_shareable: {} is the file of a part; every run names its own", r.file)));
        }
        let def = manifest.commands.get(&r.command).ok_or_else(|| invariant("the command is gone"))?;
        let pin = elements.pins.get(&r.file).filter(|_| !has_placeholder(&r.file));
        let pinned = pin.ok_or_else(|| {
            schema(&format!("unpinned_file: the program does not say what the shared file {} holds", r.file))
        })?;
        let seen = known.shared.borrow().get(&r.file).copied();
        let now = match seen {
            Some(d) => d,
            None => project.digest(principal, def, &r.param, &r.file).map_err(|e| {
                let what = Detail::new(&format!("input_unreadable: {}: {}", r.file, e.detail().as_untrusted_str()));
                match e {
                    BusError::Internal(reason, _) => BusError::Internal(reason, what),
                    _ => BusError::Precondition(PreconditionReason::False, what),
                }
            })?,
        };
        known.shared.borrow_mut().insert(r.file.clone(), now);
        if now != *pinned {
            let what = format!("shared_file_changed: {} is not the file the program was made with", r.file);
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&what)));
        }
        out.insert(r.file, now);
    }
    Ok(out)
}

/// Prepares `request` as run `run_id` against the program state `state` ([`prepare_run`]).
pub fn plan(
    project: &dyn RunProject,
    state: &ProgramState,
    principal: &Principal,
    request: &Request,
    run_id: Uuid7,
    known: &Known,
) -> Result<RunPlan, BusError> {
    let digest = request.version(state).ok_or_else(|| {
        let program = request.program;
        let versions = state.life().versions(&ArtifactId::Program(program));
        let registered = versions.iter().any(|v| v.state == LifeState::Registered);
        let how = match (registered, state.draft(&program).is_some()) {
            (true, _) => "it is registered: release it, or give its program_digest with trial",
            (false, true) => "it is a draft: give its program_digest with trial to try it out",
            (false, false) => "the project has no draft of it either",
        };
        let what = format!("program_not_found: {program} has no released version; {how}");
        BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&what))
    })?;
    let draft = state.draft(&request.program).filter(|p| p.digest().ok() == Some(digest));
    let program = match draft {
        Some(p) => ProgramRef::Draft(p),
        None => ProgramRef::Identified { program_id: request.program, digest },
    };
    let parsed = match (draft, bytes_of(state, request.program, &digest)) {
        (Some(p), _) => p.clone(),
        (None, Some(b)) => fid_program::Program::parse(b).map_err(|e| invariant(e.code()))?,
        (None, None) => return Err(from_run(&RunError::ProgramNotFound)),
    };
    let elements = Elements::read(&parsed.meta).map_err(|e| schema(&e))?;
    let calls: Vec<String> =
        call_files(&parsed).into_iter().map(|(step, name)| format!("{name} of step {step}")).collect();
    if !calls.is_empty() {
        let what = calls.join(", ");
        return Err(schema(&format!("file_in_call: make a parameter of the file written into the call: {what}")));
    }
    let manifest = project.manifest();
    let defaults = defaults(&parsed);
    let used = words(&parsed);
    // A file named apart is bound, unless it is only a default that this run may read unnamed.
    let with_files = |mut binding: Binding| {
        for (param, handle) in &request.inputs {
            let unnamed = request.use_recorded_inputs && used.contains(param);
            if !unnamed || defaults.get(param) != Some(handle) {
                binding.entry(param.clone()).or_insert_with(|| BoundValue::Text(handle.clone()));
            }
        }
        binding
    };
    let binding = match &request.variant {
        None => BindingSource::Binding(with_files(request.binding.clone())),
        // The files that the variant leaves open are the caller's: the variant is of the family, a
        // file is of one part.
        Some(name) => {
            let family = Family::from_program(&parsed, manifest.catalogue()).ok();
            match family.as_ref().and_then(|f| f.variant(name).ok().map(|b| (f, b))) {
                // The preparation says what is wrong with it.
                None => BindingSource::Variant(name.clone()),
                Some((family, own)) => {
                    let mut binding = own.clone();
                    let files = family.params().iter().filter(|d| d.ty == ParamType::DataHandle);
                    for d in files {
                        if let Some(v) = request.binding.get(&d.name) {
                            binding.entry(d.name.clone()).or_insert_with(|| v.clone());
                        }
                    }
                    BindingSource::Binding(with_files(binding))
                }
            }
        }
    };
    // A step's own file may have a placeholder. A bound one is opened before the run has the name.
    let handles = |d: &fid_program::Opaque| {
        let file = text(d.get("type")) == Some("data_handle");
        text(d.get("name")).filter(|_| file).map(str::to_owned)
    };
    for param in parsed.params.iter().filter_map(handles) {
        let bound = match &binding {
            BindingSource::Binding(b) => b.get(&param),
            BindingSource::Variant(_) => None,
        };
        let file = match bound {
            Some(BoundValue::Text(file)) => Some(file),
            _ => defaults.get(&param).filter(|_| used.contains(&param)),
        };
        if let Some(file) = file.filter(|f| has_placeholder(f)) {
            let what = "a parameter names a file as it is; write the placeholder into the step";
            return Err(schema(&format!("placeholder_input: {param} ({file}): {what}")));
        }
    }
    let mut ids = Given(Some(run_id));
    let mut ctx = BindCtx {
        lifecycle: state.life(),
        catalogue: manifest.catalogue(),
        inputs: &Files(project),
        run_ids: &mut ids,
    };
    let mut plan = prepare_run(&mut ctx, program, binding, principal, request.flags).map_err(|e| from_run(&e))?;
    let manifest = &*project.parsed_manifest()?;
    // The program with the names of the files that this run writes, also where a parameter gives them.
    let named = with_names(&parsed, manifest, &|param| match plan.record.binding().get(param) {
        Some(BoundValue::Text(given)) => Some(given.clone()),
        Some(_) => None,
        None => {
            let own = parsed.params.iter().find(|d| text(d.get("name")) == Some(param));
            own.and_then(|d| text(d.get("default"))).map(str::to_owned)
        }
    });
    if !request.use_recorded_inputs {
        let place =
            |file: &str| resolve(file, &run_id.to_string(), request.serial.as_deref()).and_then(|f| project.place(&f));
        let made = |read: &str, target: &str| place(read).is_some_and(|p| Some(p) == place(target));
        let mut recorded = recorded_inputs(&parsed, manifest, &elements, plan.record.binding(), &used, &made);
        // What a variant takes from the recording is still the recorded part's, however it is spelled.
        let at = |file: &str| place(file).ok_or_else(|| file.to_owned());
        let there: BTreeSet<_> =
            defaults.values().map(|f| at(f)).chain(reads(&parsed, manifest).into_iter().map(|r| at(&r.file))).collect();
        let named = |param: &String| request.inputs.contains_key(param) || request.binding.contains_key(param);
        let taken = plan.record.inputs().iter().filter(|(param, i)| {
            request.variant.is_some()
                && plan.record.binding().contains_key(*param)
                && !named(param)
                && used.contains(*param)
                && there.contains(&at(&i.handle))
        });
        recorded.extend(taken.map(|(param, i)| format!("{param} ({}, from the variant)", i.handle)));
        if !recorded.is_empty() {
            let what = recorded.join(", ");
            let text = format!(
                "recorded_input: name this run's files with inputs, such as {{\"input_1\": \"root:<folder>/<file>\"}}, or set use_recorded_inputs. Missing: {what}"
            );
            return Err(schema(&text));
        }
    }
    if request.serial.is_none() && wants_serial(&named, manifest) {
        return Err(schema(&"serial_missing: the program writes a file named by the serial, so a run needs one"));
    }
    plan.record.shared_files = shared_files(project, principal, &parsed, manifest, &elements, known)?;
    // Whatever else a step reads by its name, so that the record says it and nobody replaces it on the way.
    let here = |file: &str| resolve(file, &run_id.to_string(), request.serial.as_deref());
    let mine: BTreeSet<_> =
        written(&named, manifest).iter().filter_map(|(_, o)| project.place(&here(&o.file)?)).collect();
    let mut looked = BTreeSet::new();
    for r in reads(&parsed, manifest).into_iter().filter(|r| !elements.shared.contains(&r.file)) {
        let Some(file) = here(&r.file) else { continue };
        // What a step of the run writes is not there yet.
        let own = elements.files.contains_key(&r.file) || project.place(&file).is_some_and(|p| mine.contains(&p));
        if own || plan.record.inputs().values().any(|i| i.handle == file) || !looked.insert(file.clone()) {
            continue;
        }
        let def = manifest.commands.get(&r.command).ok_or_else(|| invariant("the command is gone"))?;
        let digest = project
            .file_digest(principal, def, &r.param, &file)
            .map_err(|why| schema(&format!("input_unreadable: {} of {} ({file}): {why}", r.param, def.id)))?;
        plan.record.step_files.insert(file, digest);
    }
    // One after the other in the main program, so both would run: the second would find the file.
    let mut twice = BTreeSet::new();
    for step in &named.main {
        let StepKind::Invoke { command, major, args, .. } = &step.kind else { continue };
        let key = CommandRef { id: command.clone(), major: *major };
        let Some(def) = manifest.commands.get(&key) else { continue };
        for Output { param: name, file, .. } in outputs(def, args) {
            if !twice.insert(file.clone()) {
                let what = format!("output_unusable: {file}: two steps write it ({name} of step {})", step.step_id);
                return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&what)));
            }
        }
    }
    // Two handles may lead to one place, and some disks do not tell capitals apart.
    let place = |file: &str| {
        let place = project.place(file).map(|p| p.to_string_lossy().into_owned());
        place.unwrap_or_else(|| file.to_owned()).to_lowercase()
    };
    let mut files = BTreeSet::new();
    let run = run_id.to_string();
    let mut others = BTreeMap::new();
    for (command, output) in written(&named, manifest) {
        if let Some(own) = here(&output.file).filter(|_| request.other_names && !output.file.contains(RUN)) {
            let other = here(&output.other(&run)).ok_or_else(|| invariant("a name lost its serial"))?;
            others.insert(plain(&own), other);
        }
        let Output { judged, file, longest, tables, .. } =
            if request.other_names { Output { file: output.other(&run), ..output } } else { output };
        let Some(file) = resolve(&file, &run_id.to_string(), request.serial.as_deref()) else { continue };
        let long = file.split('/').any(|name| name.len() > longest);
        let usable = if long {
            Err(format!("a name has more than {longest} bytes"))
        } else if known.files.borrow().contains(&place(&file)) {
            Err("an earlier run of the batch writes it, or one that differs only in capitals".into())
        } else {
            Ok(())
        };
        let def = manifest.commands.get(&command).ok_or_else(|| invariant("the command is gone"))?;
        let unusable = |file: &str, why: String| {
            BusError::Precondition(PreconditionReason::False, {
                let what = "move it to another folder or name another serial";
                let advice = if why.contains("exists") { format!("; {what}") } else { String::new() };
                Detail::new(&format!("output_unusable: {file}: {why}{advice}"))
            })
        };
        usable
            .and_then(|()| project.check_output(principal, def, &judged, &file))
            .map_err(|why| unusable(&file, why))?;
        for table in tables_beside(&file).filter(|_| tables) {
            project.check_output(principal, def, &judged, &table).map_err(|why| unusable(&table, why))?;
        }
        files.insert(place(&file));
    }
    known.files.borrow_mut().extend(files);
    if request.other_names {
        // A step that reads what an earlier one wrote may spell its place in another way.
        let own: Vec<_> = others.iter().map(|(file, other)| (project.place(file), other.clone())).collect();
        for r in reads(&parsed, manifest) {
            let Some(file) = here(&r.file) else { continue };
            let at = project.place(&file).filter(|_| !elements.shared.contains(&r.file));
            if let Some((_, other)) = own.iter().find(|(p, _)| at.is_some() && *p == at) {
                // In the folder that the step names: the other handle may be of a root that nobody reads from.
                let name = other.rsplit('/').next().unwrap_or(other);
                let folder = file.rsplit_once('/').map_or("", |(folder, _)| folder);
                others.insert(plain(&file), format!("{folder}/{name}"));
            }
        }
        plan.record.other_names = Some(others);
    }
    plan.record.variant.clone_from(&request.variant);
    plan.record.use_recorded_inputs = request.use_recorded_inputs;
    plan.record.serial.clone_from(&request.serial);
    if request.variant.is_some() && !request.binding.is_empty() && *plan.record.binding() != request.binding {
        return Err(schema(&"binding_invalid: give a variant or a binding, not two different ones"));
    }
    let bound = plan.record.inputs();
    if let Some((param, _)) = request.inputs.iter().find(|(p, h)| bound.get(*p).map(|i| &i.handle) != Some(*h)) {
        let what = "is not the file this binding or variant gives it, or no file of the program";
        return Err(schema(&format!("binding_invalid: input {param} {what}")));
    }
    Ok(plan)
}

/// `root://x` and `root:x` are one handle.
pub(crate) fn plain(handle: &str) -> String {
    handle.replacen("root://", "root:", 1)
}

/// The canonical bytes of version `digest` of program `id`, or of its open draft.
pub fn bytes_of<'a>(state: &'a ProgramState, id: Uuid7, digest: &Digest) -> Option<&'a [u8]> {
    let artifact = ArtifactId::Program(id);
    let version = state.life().by_digest(&artifact, digest)?.version;
    state.life().frozen_bytes(&artifact, version)
}

/// The default file of every data-handle parameter that has one.
fn defaults(p: &Program) -> BTreeMap<String, String> {
    let get = |d: &fid_program::Opaque, k: &str| text(d.get(k)).map(str::to_owned);
    let files = p.params.iter().filter(|d| get(d, "type").as_deref() == Some("data_handle"));
    files.filter_map(|d| Some((get(d, "name")?, get(d, "default")?))).collect()
}

// ------------------------------------------------------------------ the fold

/// The run records of the events at one head: `RunStarted` through the ledger's rules, then the
/// outcome. `state` is the program state of the same head.
pub fn runs_at(project: &dyn ProgramHost, view: &dyn StateView, run: Uuid7) -> Result<Option<RunRecord>, BusError> {
    let mine = |e: &Event| RUN_EVENTS.contains(&e.type_id().as_str());
    if !view.project_events().iter().any(|(_, e)| mine(e)) {
        return Ok(None);
    }
    let metas = project.metas()?;
    let mut runs = BTreeMap::new();
    for (hash, event) in view.project_events().iter().filter(|(_, e)| mine(e)) {
        let meta = metas.get(&Digest::from_bytes(hash.0)).ok_or_else(|| invariant("a run event has no entry"))?;
        fold_run(&mut runs, meta, event.body())?;
    }
    Ok(runs.remove(&run))
}

/// Folds the event of one entry of `program.run@1` or `project.finalise_run@1` into `runs`. The
/// entry says which of the two it is, and it is on the run's own branch.
pub fn fold_run(runs: &mut BTreeMap<Uuid7, RunRecord>, meta: &EntryMeta, body: &CValue) -> Result<(), BusError> {
    let refuse = |what: &str| invariant(&format!("entry {}: {what}", meta.hash.as_str()));
    let CValue::Obj(body) = body else { return Err(refuse("a run event is no object")) };
    let own = |id: Uuid7| meta.branch == run_branch(id);
    if meta.command == PROGRAM_RUN {
        let record = body.get("record").ok_or_else(|| refuse("no record"))?;
        let record = RunRecord::from_value(record).map_err(|e| refuse(&e.to_string()))?;
        let id = record.run_id();
        if !own(id) || record.principal().kind != meta.kind || runs.contains_key(&id) {
            return Err(refuse("the run does not follow from its entry"));
        }
        runs.insert(id, record);
        return Ok(());
    }
    let id = text(body.get("run")).and_then(Uuid7::parse).ok_or_else(|| refuse("no run ID"))?;
    let from_inputs = match body.get("from_inputs") {
        None => None,
        Some(rows) => Some(crate::inputs::FromInput::rows(rows).ok_or_else(|| refuse("an input does not read"))?),
    };
    let calculated = match body.get("calculated") {
        None => None,
        Some(v) => Some(crate::recalc::Calculated::read(v).ok_or_else(|| refuse("a calculation does not read"))?),
    };
    if meta.command == crate::inputs::RECORD_INPUTS {
        let pending = |r: &&mut RunRecord| r.outcome() == Outcome::Pending && r.principal().kind == meta.kind;
        let run = runs.get_mut(&id).filter(pending).filter(|_| own(id));
        let run = run.ok_or_else(|| refuse("the inputs do not follow from their entry"))?;
        (run.from_inputs, run.calculated) = (from_inputs, calculated);
        run.changed = text(body.get("changed")).map(str::to_owned);
        return Ok(());
    }
    let outcome = text(body.get("outcome")).and_then(Outcome::parse).ok_or_else(|| refuse("no outcome"))?;
    if meta.command != crate::FINALISE_RUN_COMMAND || !own(id) || outcome == Outcome::Pending {
        return Err(refuse("the outcome does not follow from its entry"));
    }
    let record = runs.remove(&id).filter(|r| r.outcome() == Outcome::Pending && r.principal().kind == meta.kind);
    let mut record = record.ok_or_else(|| refuse("no pending run of that principal"))?.with_outcome(outcome);
    if let Some(CValue::Arr(files)) = body.get("unrecorded_files") {
        let handle = |f: &CValue| match f {
            CValue::Obj(f) => text(f.get("handle")).map(str::to_owned),
            _ => None,
        };
        record.unrecorded =
            files.iter().map(handle).collect::<Option<_>>().ok_or_else(|| refuse("a file has no handle"))?;
    }
    if let Some(CValue::Arr(names)) = body.get("part_names") {
        record.part_names = names.iter().filter_map(|n| text(Some(n))).map(str::to_owned).collect();
    }
    if let Some(CValue::Arr(notes)) = body.get("notes") {
        let notes = notes.iter().map(crate::record::Note::read).collect::<Option<_>>();
        record.notes = notes.ok_or_else(|| refuse("a note does not read"))?;
    }
    if let Some(CValue::Arr(rows)) = body.get("steps") {
        let wrote = |r: &&CValue| matches!(r, CValue::Obj(r) if matches!(r.get("entry"), Some(CValue::Str(_))));
        record.last_row = rows.iter().rfind(wrote).cloned();
    }
    (record.from_inputs, record.calculated) = (from_inputs, calculated);
    record.steps_missing = text(body.get("steps_missing")).map(str::to_owned);
    if let Some(CValue::Obj(f)) = body.get("failure") {
        let part = |k: &str| text(f.get(k)).map(str::to_owned).ok_or_else(|| refuse("a failure without its reason"));
        let step = text(f.get("step")).and_then(Uuid7::parse);
        record.failure = Some(crate::record::Failure { code: part("code")?, text: part("text")?, step });
    }
    runs.insert(id, record);
    Ok(())
}

// ------------------------------------------------------------------ handlers

/// The run ID of `run/<run_id>`.
pub(crate) fn run_of(branch: &str) -> Option<Uuid7> {
    branch.strip_prefix("run/").and_then(Uuid7::parse)
}

/// The commands of a run's branch that are no step of its program: its start, an operator's answer, and a
/// request that the bus files in place of a step.
pub(crate) const NO_STEP: [&str; 4] =
    [PROGRAM_RUN, crate::play::answer::ANSWER_STEP, crate::inputs::RECORD_INPUTS, "request.file_request@1"];

/// The files of `record` that a run for another serial has read and finished with, or that an import before the
/// run has read: at most one of each for a file. A trial counts for trials only: a part is measured after the
/// program was tried out on it.
fn same_files(record: &RunRecord, runs: &BTreeMap<Uuid7, RunRecord>, imported: &BTreeSet<Digest>) -> Vec<SameFile> {
    let files: BTreeMap<Digest, &String> = record
        .step_files
        .iter()
        .map(|(file, digest)| (*digest, file))
        .chain(record.inputs().values().map(|i| (i.sha256, &i.handle)))
        .collect();
    let mut out = Vec::new();
    for (digest, file) in &files {
        let read = |run: &&RunRecord| {
            run.outcome() == Outcome::Succeeded
                && run.trial() == record.trial()
                && (run.serial() != record.serial() || record.serial().is_none())
                && (run.inputs().values().any(|i| i.sha256 == *digest) || run.step_files.values().any(|d| d == digest))
        };
        out.extend(runs.values().rev().find(read).map(|run| SameFile {
            file: (*file).clone(),
            run: Some(run.run_id()),
            serial: run.serial().map(str::to_owned),
        }));
    }
    let imported = files.iter().filter(|(digest, _)| imported.contains(digest));
    out.extend(imported.map(|(_, file)| SameFile { file: (*file).clone(), run: None, serial: None }));
    out
}

struct Start(Arc<dyn RunProject>);

impl Start {
    /// What is known of the steps of the program that `record` is of: from its last run, and from what that one knew.
    fn last_calculated(
        &self,
        record: &RunRecord,
        runs: &BTreeMap<Uuid7, RunRecord>,
    ) -> Result<Option<Calculated>, BusError> {
        // A trial shows a change first, and the first run after it must still tell it.
        let ended = |r: &&RunRecord| {
            let counts = record.trial || !r.trial;
            r.program_id == record.program_id && r.run_id < record.run_id && r.outcome == Outcome::Succeeded && counts
        };
        let Some(last) = runs.values().rev().find(ended) else { return Ok(None) };
        let known = last.last_calculated.clone().unwrap_or_default();
        if let Some(own) = &last.calculated {
            return Ok(Some(known.after(own)));
        }
        // A run of an older build has not noted it. What the events of its steps name is what is left.
        let project = self.0.as_ref();
        let (branch, metas) = (run_branch(last.run_id), project.metas()?);
        let steps = project.history(&branch)?;
        let own = steps.iter().filter(|c| metas.get(&c.entry).is_some_and(|m| m.branch == branch));
        Ok(Some(known.after(&Calculated::of_older_build(own.flat_map(|c| &c.events)))))
    }

    fn answer(
        &self,
        view: &dyn StateView,
        params: &CValue,
        ctx: &HandlerCtx,
        dry: bool,
    ) -> Result<HandlerOutcome, BusError> {
        let project = self.0.as_ref();
        let branch = project.branch();
        let own = run_of(branch);
        if own.is_none() && !dry {
            let what = "a run starts on its own branch: ask the project's host to run the program";
            return Err(BusError::Precondition(PreconditionReason::CapabilityMissing, Detail::new(what)));
        }
        let run_id = match own {
            Some(id) => id,
            None => project.new_id()?,
        };
        let request = Request::read(params)?;
        let state = state_at(project, view)?;
        let record = plan(project, &state, ctx.principal(), &request, run_id, &Known::default())?.record;
        let mut record = if own.is_some() { record.with_branch(branch) } else { record };
        let runs = project.runs()?;
        let same =
            |r: &&RunRecord| r.program_id == record.program_id && r.variant == record.variant && r.run_id < run_id;
        record.names_before = NamesBefore::of(runs.values().filter(same));
        record.last_calculated = self.last_calculated(&record, &runs)?;
        record.same_files = same_files(&record, &*project.runs()?, &*project.imported()?);
        let event = run_started(&record)?;
        let stage = project.open_stage(view, &record, &kept_by(&state, &record)?)?;
        if own.is_some() {
            if runs_at(project, view, run_id)?.is_some() {
                return Err(BusError::Conflict(ConflictReason::IdCollision, Detail::new("the run is started already")));
            }
            let entry =
                RunEntry::for_call(ctx.principal(), params_commitment(params)?, branch, Digest::from_bytes([0; 32]))?;
            RunLedger::new().precommit(&entry, std::slice::from_ref(&event), state.life())?;
        }
        let (digest, version) = version_of(&record);
        let result = BTreeMap::from([
            ("branch".to_owned(), CValue::Str(run_branch(run_id))),
            ("program_digest".to_owned(), digest),
            ("program_version".to_owned(), version),
            ("run_id".to_owned(), CValue::Str(run_id.to_string())),
            ("stage".to_owned(), CValue::Str(run_stage(project.namespace(), run_id))),
        ]);
        Ok(HandlerOutcome::with_result(vec![event, stage], Some(CValue::Obj(result))))
    }
}

impl Handler for Start {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(view, p.value(), ctx, false).map(|o| o.events).map_err(HandlerError::Refused)
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.answer(view, params.value(), ctx, caps.dry_run()).map_err(HandlerError::Refused)
    }
}

/// Refuses an outcome that neither lists its steps nor says why not, and one that does both (D-109).
fn one_list(outcome: &BTreeMap<String, CValue>) -> Result<(), BusError> {
    if outcome.contains_key("steps") == outcome.contains_key("steps_missing") {
        return Err(schema(&"an outcome has either steps or steps_missing"));
    }
    Ok(())
}

struct Finalise(Arc<dyn RunProject>);

impl Finalise {
    fn answer(&self, view: &dyn StateView, params: &CValue, ctx: &HandlerCtx) -> Result<(Event, CValue), BusError> {
        let CValue::Obj(o) = params else { return Err(schema(&"the parameters are no object")) };
        let run = text(o.get("run")).and_then(Uuid7::parse).ok_or_else(|| schema(&"run is no run ID"))?;
        if run_of(self.0.branch()) != Some(run) {
            let what = "a run is finalised on its own branch";
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(what)));
        }
        let record = runs_at(self.0.as_ref(), view, run)?
            .ok_or_else(|| BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("the run is not started")))?;
        if record.outcome() != Outcome::Pending {
            let what = format!("already_final: the run is {}", record.outcome().as_str());
            return Err(BusError::Precondition(PreconditionReason::InvalidTransition, Detail::new(&what)));
        }
        if *record.principal() != ctx.principal().reference() {
            return Err(BusError::Policy(PolicyReason::NotJobOwner, Detail::new("the run is another principal's")));
        }
        one_list(o)?;
        if o.contains_key("failure") && text(o.get("outcome")) != Some("failed") {
            return Err(schema(&"only a failed run has a failure"));
        }
        if let Some(CValue::Arr(rows)) = o.get("steps") {
            self.steps(view, &record, rows, text(o.get("outcome")) == Some("succeeded"))?;
        }
        let mut result = o.clone();
        result.remove("steps");
        result.remove("steps_missing");
        result.remove("failure");
        result.remove("notes");
        result.remove("part_names");
        result.remove("from_inputs");
        result.remove("calculated");
        Ok((Event::new(EventType::new(RUN_FINISHED)?, params.clone()), CValue::Obj(result)))
    }

    /// Refuses a list of steps that the entries of the run do not bear out (decision D-109).
    fn steps(&self, view: &dyn StateView, run: &RunRecord, rows: &[CValue], succeeded: bool) -> Result<(), BusError> {
        let state = state_at(self.0.as_ref(), view)?;
        let (id, digest) = (run.program_id(), run.program_digest());
        let draft = state.draft(&id).filter(|p| p.digest().ok() == Some(digest)).cloned();
        let stored = || bytes_of(&state, id, &digest).and_then(|b| Program::parse(b).ok());
        let program = draft.or_else(stored).ok_or_else(|| invariant("the program of the run is gone"))?;
        let metas = self.0.metas()?;
        let own = |m: &&EntryMeta| m.branch == self.0.branch() && !NO_STEP.contains(&m.command.as_str());
        let mut entries: Vec<&EntryMeta> = metas.values().filter(own).collect();
        entries.sort_unstable_by_key(|m| m.seq);
        let entries: Vec<(Digest, &str)> = entries.iter().map(|m| (m.hash, m.command.as_str())).collect();
        crate::steps::check(rows, &entries, &crate::steps::commands(&program), succeeded).map_err(|why| {
            BusError::Precondition(PreconditionReason::False, Detail::new(&format!("steps_mismatch: {why}")))
        })
    }
}

impl Handler for Finalise {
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

/// Registers the handlers of this crate for the branch of `project`.
pub fn register(set: &mut HandlerSet, project: &Arc<dyn RunProject>) -> Result<(), BusError> {
    crate::batch::register(set, project)?;
    let inputs = crate::inputs::command_def().map_err(|e| invariant(&e.to_string()))?;
    set.register(inputs, Box::new(crate::inputs::Record(Arc::clone(project))))?;
    crate::play::state::register(set, project)?;
    crate::play::going::register(set)?;
    let def = |d: Result<CommandDef, DefError>| d.map_err(|e| invariant(&e.to_string()));
    set.register(def(crate::play::answer::command_def())?, Box::new(crate::play::answer::Answer(Arc::clone(project))))?;
    set.register(def(crate::play::select::command_def())?, Box::new(crate::play::select::List(Arc::clone(project))))?;
    let show = crate::play::results::Show(Arc::clone(project));
    set.register(crate::play::results::definition()?, Box::new(show))?;
    for def in own_defs().map_err(|e| invariant(&e.to_string()))? {
        let handler: Box<dyn Handler> = match def.id.as_str() {
            "program.run" => Box::new(Start(Arc::clone(project))),
            _ => Box::new(Finalise(Arc::clone(project))),
        };
        set.register(def, handler)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outcome_lists_its_steps_or_says_why_not() {
        let check = |keys: &[&str]| one_list(&keys.iter().map(|k| ((*k).to_owned(), CValue::Null)).collect()).is_ok();
        assert!(check(&["outcome", "steps"]) && check(&["outcome", "steps_missing"]));
        assert!(!check(&["outcome", "run"]) && !check(&["outcome", "steps", "steps_missing"]));
    }
}
