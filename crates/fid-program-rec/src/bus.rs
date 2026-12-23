//! The bus handlers of every `program.*` and `script.*` command of this crate and of
//! `program.check@1`, and the definitions of the commands that write drafts.
//!
//! A handler reads the program state at the call's own head ([`ProgramState::fold`] over
//! [`StateView::project_events`]) and returns the event that changes it; the bus commits it.
//! Nothing is kept between calls, so undo, redo and reopening need no code here. What the state
//! view does not hold comes through [`ProgramHost`], which the composition root implements.
//!
//! **Branch.** The state is that of the project's working branch ([`ProgramHost::branch`]), where
//! people release programs. The branch rule of `AUTO.REC.LIFE` therefore refuses a lifecycle
//! command by anyone but a person there (`not_agent_branch`); an agent's own branch has no
//! program state in this build, and its request reaches a person through the bus's
//! pending-request flow.
//!
//! **Errors.** The library's stable code starts the detail of the bus error, whose own code and
//! reason are the closest of the bus catalogue.

use crate::adopt::{self, AdoptError};
use crate::conv::{convert, ConvError, Converted, Project, RecordedCommand};
use crate::draft::{text_of, DraftEvent, WrittenStep, FROM_JOURNAL, IMPORT_DRAFT, LIFT_PARAMETERS, LIFT_VALUE};
use crate::life::command::{call_of, plan, View};
use crate::life::{self, ArtifactId, CheckVerdict, LifeError, ProgramChecker};
use crate::lift::{lift, SameArguments};
use crate::state::{EntryMeta, ProgramState};
use crate::values::{lift_value, Choice, ValueError};
use fid_bus::error::{BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PolicyReason};
use fid_bus::error::{PreconditionReason, ValidationReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::principal::{Principal, PrincipalKind};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_program::check::{run_may_issue, StepClass};
use fid_program::stage::{is_known, RecordedStage, NOT_STAGE_BOUND};
use fid_program::{check_in_force, Arg, CheckDiag, CheckResult, Module, Program, Step, StepKind, Uuid7};
use fid_registry::query::Audience;
use fid_registry::{CommandDef, CommandRef, DefError, Manifest, ManifestInForce};
use fid_surface::plain::{on_the_shop_floor, plain_numbers};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Largest program file a command reads, in bytes.
pub const MAX_FILE_BYTES: usize = fid_program::MAX_BYTES;

/// What the handlers get from the project's host.
pub trait ProgramHost: Send + Sync {
    /// The verified facts of every command entry of the journal, by entry hash.
    fn metas(&self) -> Result<Arc<BTreeMap<Digest, EntryMeta>>, BusError>;
    /// The commands that lead to the head of `branch`, in order, from the verified journal.
    fn history(&self, branch: &str) -> Result<Vec<RecordedCommand>, BusError>;
    /// The branch of the bus. The state view of an agent belongs to its own branch, once it has one.
    fn branch(&self) -> &str;
    /// Whether this build has a handler for the command `name@major`.
    fn wired(&self, command: &str) -> bool;
    /// The stage a project has before one is added.
    fn default_stage(&self) -> Result<RecordedStage, BusError>;
    /// Where a file handle leads, without looking whether there is a file.
    fn place(&self, handle: &str) -> Option<PathBuf>;
    /// The digest of the file `handle` as `param` of the command `def` reads it.
    fn digest(&self, principal: &Principal, def: &CommandDef, param: &str, handle: &str) -> Result<Digest, BusError> {
        let bytes = self.read(principal, def, param, handle, MAX_SHARED_FILE_BYTES)?;
        Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
    }
    /// The manifest in force.
    fn manifest(&self) -> &ManifestInForce;
    /// The same, read back from its bytes. A host keeps it: reading takes milliseconds.
    fn parsed_manifest(&self) -> Result<Arc<Manifest>, BusError>;
    /// A new UUIDv7 from the project's ID source.
    fn new_id(&self) -> Result<Uuid7, BusError>;
    /// The bytes of the file `handle` names in parameter `param` of `def`, through the bus file
    /// policy for `principal`; at most `limit` bytes.
    fn read(
        &self,
        principal: &Principal,
        def: &CommandDef,
        param: &str,
        handle: &str,
        limit: usize,
    ) -> Result<Vec<u8>, BusError>;
}

// ------------------------------------------------------------------ definitions

const ID: &str =
    r#"{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$"}"#;
const DIGEST: &str = r#"{"type":"string","pattern":"^sha256:[0-9a-f]{64}$"}"#;

pub(crate) struct Draft {
    pub(crate) id: &'static str,
    pub(crate) title: &'static str,
    pub(crate) description: &'static str,
    /// Properties of the parameters and of the result, in which `ID`, `DIGEST`, `COUNTS`, `PROGRAM`, `SEEN`,
    /// `STEP` and `STEPS` stand for the schemas of these names.
    pub(crate) params: &'static str,
    pub(crate) required: &'static str,
    pub(crate) result: &'static str,
    pub(crate) fs_effect: &'static str,
    /// Empty when the web build has all of it, else why not.
    pub(crate) web_note: &'static str,
    /// Whether it writes a draft (W1) or only reads (R0).
    pub(crate) writes: bool,
}

/// The parameter that lists what every run shares.
pub(crate) const SHARED: &str = r#""shared":{"type":"array","maxItems":10000,"items":{"type":"string","minLength":1,"maxLength":4096},"description":"Files, by their handle, and elements, by identifier or by the name a command was given, that were there before the recording and that every run uses as they are, for example the nominal. Any other element the program does not make itself refuses the conversion."}"#;

/// The parameters that several commands have, with what a person gives there.
const PROGRAM: &str = r#"{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The program, by its program_id."}"#;
const SEEN: &str = r#"{"type":"string","pattern":"^sha256:[0-9a-f]{64}$","description":"The digest of the open draft you have looked at. If the draft has changed since, the call is refused."}"#;
const STEP: &str = r#"{"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$","description":"The step, by its step_id."}"#;
const STEPS: &str =
    r#"{"type":"array","minItems":1,"maxItems":10000,"items":ID,"description":"The steps, by their step_id."}"#;

const COUNTS: &str = r#""draft_digest":DIGEST,"program_id":ID,"step_count":{"type":"integer","minimum":0}"#;

fn drafts() -> [Draft; 4] {
    [
        Draft {
            id: "program.from_journal",
            title: "Make program from journal",
            description: "Makes a draft program from a range of a branch's journal: one step per recorded command that changed the project, with the arguments as entered.",
            params: r#""branch":{"type":"string","minLength":1,"maxLength":255,"description":"The branch to read; default: the working branch."},"from":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$","description":"The journal entry of the first command to take, by its hash."},"title":{"type":"string","minLength":1,"maxLength":256,"description":"The title of the new program."},"to":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$","description":"The journal entry of the last command to take, by its hash."},SHARED"#,
            required: r#""from","to""#,
            result: r#"COUNTS,"skipped":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["entry","reason"],"properties":{"entry":DIGEST,"reason":{"enum":["class","program_command","branch_command","stage_command","view_command","request_command"]}}}}"#,
            fs_effect: "none",
            web_note: "",
            writes: true,
        },
        Draft {
            id: "program.import_draft",
            title: "Import draft program",
            description: "Reads a program file and makes it the open draft of its program ID. A file that is not in canonical form is canonicalised. Replacing an open draft needs its digest.",
            params: r#""expected_digest":{"type":"string","pattern":"^sha256:[0-9a-f]{64}$","description":"The digest of the open draft to replace. Leave it out if the program has none."},"source":{"type":"string","minLength":1,"maxLength":4096,"path_like":true,"x-extensions":["json"],"description":"The program file, as a read-root handle."}"#,
            required: r#""source""#,
            result: r#"COUNTS,"notes":{"type":"array","items":{"type":"string"},"description":"Numbers in the steps that have no unit, and what they are read as."}"#,
            fs_effect: "read_root",
            web_note: "The web build has no file-system roots for handles.",
            writes: true,
        },
        Draft {
            id: "program.lift_parameters",
            title: "Lift program parameters",
            description: "Turns every file the steps of a draft program read into a declared program parameter whose default is the recorded file, so the program can run on another part's files.",
            params: r#""expected_digest":SEEN,"program":PROGRAM"#,
            required: r#""expected_digest","program""#,
            result: r#""draft_digest":DIGEST,"program_id":ID,"report":{"type":"object","additionalProperties":false,"required":["lifted","outcome","outputs","step_id","unlifted"],"properties":{"lifted":{"type":"array","items":{"type":"object"}},"outputs":{"type":"array","items":{"type":"object"}},"outcome":{"enum":["lifted","not_identical"]},"step_id":{"type":["string","null"]},"unlifted":{"type":"array","items":{"type":"object"}}}}"#,
            fs_effect: "none",
            web_note: "",
            writes: true,
        },
        Draft {
            id: "program.lift_value",
            title: "Lift program value",
            description: "Turns a recorded literal of a draft program into a declared program parameter whose default is the recorded value, so another part can have another one. A value of record stays a literal.",
            params: r#""all_equal":{"type":"boolean","description":"Also every other literal of the same type and value."},"arg":{"type":"string","minLength":1,"maxLength":64,"description":"The argument of the step whose value becomes the parameter."},"description":{"type":"string","minLength":1,"maxLength":1024,"description":"What the new parameter is for, as people see it who run the program."},"expected_digest":SEEN,"name":{"type":"string","pattern":"^[A-Za-z_][A-Za-z0-9_]{0,63}$","description":"The name of the new parameter: a letter or _, then letters, digits and _."},"program":PROGRAM,"step":STEP"#,
            required: r#""arg","expected_digest","name","program","step""#,
            result: r#""draft_digest":DIGEST,"program_id":ID,"rewritten":{"type":"array","items":ID}"#,
            fs_effect: "none",
            web_note: "",
            writes: true,
        },
    ]
}

/// The definitions of `program.from_journal@1`, `program.import_draft@1` and
/// `program.lift_parameters@1` and `program.lift_value@1` (W1 on drafts), and of the commands of
/// [`crate::edit`] and [`crate::record`].
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    drafts().iter().chain(&crate::edit::rows()).chain(&crate::record::rows()).map(definition).collect()
}

fn definition(d: &Draft) -> Result<CommandDef, DefError> {
    let words = [
        ("COUNTS", COUNTS),
        ("SHARED", SHARED),
        ("PROGRAM", PROGRAM),
        ("SEEN", SEEN),
        ("STEPS", STEPS),
        ("STEP", STEP),
        ("DIGEST", DIGEST),
        ("ID", ID),
    ];
    let fill = |t: &str| words.iter().fold(t.to_owned(), |t, (word, schema)| t.replace(word, schema));
    let web = if d.web_note.is_empty() {
        r#""web":"available""#.to_owned()
    } else {
        format!(r#""web":"partial","web_note":"{}""#, d.web_note)
    };
    // Every property of a result is always there.
    let result = parse(format!("{{{}}}", fill(d.result)).as_bytes()).unwrap_or(CValue::Null);
    let required: Vec<String> = match &result {
        CValue::Obj(o) => o.keys().cloned().collect(),
        _ => Vec::new(),
    };
    let effects = if d.writes { format!("\"{}@1\"", d.id) } else { String::new() };
    let (class, idempotency, undo) =
        if d.writes { ("W1", "none", "head_move") } else { ("R0", "natural", "not_undoable") };
    let text = format!(
        r#"{{"id":"{id}","major":1,"title":"{title}","description":"{description}",
        "params_schema":{{"type":"object","additionalProperties":false,"required":[{req}],"properties":{{{params}}}}},
        "result_schema":{{"type":"object","additionalProperties":false,"required":["{res}"],"properties":{{{result}}}}},
        "side_effect":"{class}","mcp_projection":"exposed","determinism":"D0","idempotency":"{idempotency}","fs_effect":"{fs}",
        "undo":"{undo}","preconditions":[],"effects":[{effects}],"algorithms":[],"exposure":["cli","mcp","gui"],
        "lifecycle":{{"state":"active","since":"2026-12-22"}},"human_only":false,"network":"none","cli_bare":false,{web}}}"#,
        id = d.id,
        title = d.title,
        description = d.description,
        req = d.required,
        params = fill(d.params),
        res = required.join("\",\""),
        result = fill(d.result),
        fs = d.fs_effect,
    );
    CommandDef::from_value(parse(text.as_bytes()).unwrap_or(CValue::Null))
}

// ------------------------------------------------------------------ errors

pub(crate) fn detail(e: &dyn std::fmt::Display) -> Detail {
    Detail::new(&e.to_string())
}

pub(crate) fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

pub(crate) fn schema(e: &dyn std::fmt::Display) -> BusError {
    BusError::Validation(ValidationReason::Schema, detail(e))
}

pub(crate) fn from_life(e: &LifeError) -> BusError {
    let d = detail(e);
    match e {
        LifeError::BadParams { .. } => BusError::Validation(ValidationReason::Schema, d),
        LifeError::PolicyRefused { reason: "class_forbidden" } => BusError::Policy(PolicyReason::ClassForbidden, d),
        LifeError::PolicyRefused { .. } => BusError::Policy(PolicyReason::HumanOnly, d),
        LifeError::ArtifactNotFound { .. } => BusError::NotFound(NotFoundReason::UnknownEntity, d),
        LifeError::IllegalTransition { .. } | LifeError::Immutable { .. } => {
            BusError::Precondition(PreconditionReason::InvalidTransition, d)
        }
        LifeError::CheckFailed { .. } | LifeError::UnadoptedSteps { .. } | LifeError::UnadoptedVersion { .. } => {
            BusError::Precondition(PreconditionReason::False, d)
        }
        LifeError::Conflict { .. } => BusError::Conflict(ConflictReason::HeadMoved, d),
        LifeError::Journal { .. } | LifeError::RequestFailed { .. } | LifeError::Internal { .. } => {
            BusError::Internal(InternalReason::HandlerFailed, d)
        }
    }
}

fn from_adopt(e: &AdoptError) -> BusError {
    let d = detail(e);
    match e {
        AdoptError::BadParams { .. } => BusError::Validation(ValidationReason::Schema, d),
        AdoptError::PolicyRefused { .. } => BusError::Policy(PolicyReason::HumanOnly, d),
        AdoptError::ProgramNotFound { .. } | AdoptError::UnknownStep { .. } | AdoptError::UnknownVersion { .. } => {
            BusError::NotFound(NotFoundReason::UnknownEntity, d)
        }
        AdoptError::StaleReview { .. } => BusError::Conflict(ConflictReason::HeadMoved, d),
        AdoptError::NothingToAdopt { .. } => BusError::Precondition(PreconditionReason::False, d),
        AdoptError::Journal { .. } | AdoptError::Internal { .. } => {
            BusError::Internal(InternalReason::HandlerFailed, d)
        }
    }
}

fn convert_error(e: &ConvError) -> BusError {
    let d = detail(e);
    match e {
        ConvError::BadRange(_) => BusError::Validation(ValidationReason::BadRange, d),
        ConvError::CommandMissing { .. } => BusError::NotFound(NotFoundReason::UnknownCommand, d),
        ConvError::BadShared(_) => BusError::Validation(ValidationReason::Schema, d),
        ConvError::SeveralStages
        | ConvError::NotShareable(_)
        | ConvError::Unreadable(_)
        | ConvError::RangeEmpty
        | ConvError::BadEntry(_)
        | ConvError::Foreign(_)
        | ConvError::InFolder(_) => BusError::Precondition(PreconditionReason::False, d),
        ConvError::TooLarge => BusError::Validation(ValidationReason::EffectLimit, d),
    }
}

// ------------------------------------------------------------------ handlers

/// The program state at the head of `view`.
pub fn state_at(host: &dyn ProgramHost, view: &dyn StateView) -> Result<ProgramState, BusError> {
    let events = view.project_events();
    if !events.iter().any(|(_, e)| crate::state::is_program_event(e.type_id().as_str())) {
        return Ok(ProgramState::default());
    }
    let metas = host.metas()?;
    ProgramState::fold(events.iter().map(|(h, e)| (Digest::from_bytes(h.0), e.as_ref())), &metas)
}

/// See `fid_program::check::UNKNOWN_COMMAND`: the manifest has the command and this build runs it not.
pub const COMMAND_UNAVAILABLE: &str = "command_unavailable";

/// Largest shared file, in bytes.
pub const MAX_SHARED_FILE_BYTES: usize = 64 * 1024 * 1024;

/// Why no run sends the resolved command of a step: this build has no handler for it, or nobody has
/// looked yet where that handler reads and writes. The second is refused too, not let through.
fn unusable(step: &StepClass, wired: bool) -> Option<CheckDiag> {
    step.class?;
    let name = step.command.split('@').next().unwrap_or_default();
    let (code, message) = if !wired {
        (COMMAND_UNAVAILABLE, format!("{COMMAND_UNAVAILABLE}: {}", step.command))
    } else if run_may_issue(name) && !is_known(&step.command) {
        let what = format!("nobody has said whether {} keeps to the run's stage", step.command);
        (NOT_STAGE_BOUND, format!("{NOT_STAGE_BOUND}: {what}"))
    } else {
        return None;
    };
    Some(CheckDiag {
        step_id: Some(step.step_id),
        slot: None,
        span: None,
        module: Module::Check,
        code,
        severity: fid_program::Severity::Error,
        names: vec![step.command.clone()],
        message,
    })
}

/// `program.check@1`, and an error for every command no run sends.
fn check(host: &dyn ProgramHost, bytes: &[u8], audience: Audience) -> Result<CheckResult, String> {
    let mut r = check_in_force(bytes, host.manifest(), audience).map_err(|e| e.to_string())?;
    let unusable: Vec<CheckDiag> = r.steps.iter().filter_map(|s| unusable(s, host.wired(&s.command))).collect();
    r.passed &= unusable.is_empty();
    r.diagnostics.extend(unusable);
    // In document order, as the checker gives them; what concerns no step comes first.
    if let Ok(p) = Program::parse(bytes) {
        let place: BTreeMap<Uuid7, usize> = p.step_ids().into_iter().enumerate().map(|(i, s)| (s, i)).collect();
        r.diagnostics.sort_by_key(|d| d.step_id.and_then(|s| place.get(&s).copied()));
    }
    Ok(r)
}

/// `program.check@1` against the manifest in force, for the release gate.
struct InForce<'a>(&'a dyn ProgramHost);

impl ProgramChecker for InForce<'_> {
    fn check(&self, program: &Program) -> CheckVerdict {
        let failed = |d: Vec<String>| CheckVerdict::Failed { diagnostics: d };
        let Ok(bytes) = program.to_canonical() else { return failed(vec!["no canonical form".into()]) };
        match check(self.0, &bytes, Audience::Person) {
            Ok(r) if r.passed => CheckVerdict::Passed,
            Ok(r) => failed(r.diagnostics.into_iter().map(|d| d.message).collect()),
            Err(e) => failed(vec![e]),
        }
    }
}

pub(crate) type Reply = Result<(Vec<Event>, Option<CValue>), BusError>;

pub(crate) struct Call<'a> {
    pub(crate) host: &'a dyn ProgramHost,
    view: &'a dyn StateView,
    pub(crate) def: &'a CommandDef,
    principal: &'a Principal,
    /// The branch that the call commits to, which for an agent is its own; that of the bus otherwise.
    branch: &'a str,
    /// See `HandlerCtx::before_request`.
    before_request: bool,
    pub(crate) params: &'a CValue,
}

struct Command {
    host: Arc<dyn ProgramHost>,
    def: CommandDef,
    run: fn(&Call<'_>) -> Reply,
}

impl Handler for Command {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let host = self.host.as_ref();
        let branch = ctx.commit_branch().or(ctx.review_branch()).unwrap_or(host.branch());
        let before_request = ctx.before_request();
        let call = Call {
            host,
            view,
            def: &self.def,
            principal: ctx.principal(),
            branch,
            before_request,
            params: params.value(),
        };
        (self.run)(&call).map_err(HandlerError::Refused)
    }
}

impl Call<'_> {
    pub(crate) fn text(&self, key: &str) -> Option<&str> {
        match self.params {
            CValue::Obj(o) => o.get(key).and_then(text_of),
            _ => None,
        }
    }

    pub(crate) fn need(&self, key: &str) -> Result<&str, BusError> {
        self.text(key).ok_or_else(|| schema(&format!("missing {key}")))
    }

    pub(crate) fn digest(&self, key: &str) -> Result<Option<Digest>, BusError> {
        self.text(key).map(|t| Digest::parse(t).map_err(|_| schema(&format!("{key} is no digest")))).transpose()
    }

    /// The commands that lead to the state of this call. An agent's branch does not exist before its first
    /// entry; until then that is the state of the bus.
    pub(crate) fn history(&self) -> Result<Vec<RecordedCommand>, BusError> {
        match self.host.history(self.branch) {
            Err(BusError::NotFound(NotFoundReason::UnknownBranch, _)) if self.branch != self.host.branch() => {
                self.host.history(self.host.branch())
            }
            found => found,
        }
    }

    pub(crate) fn state(&self) -> Result<ProgramState, BusError> {
        state_at(self.host, self.view)
    }

    pub(crate) fn manifest(&self) -> Result<Arc<Manifest>, BusError> {
        self.host.parsed_manifest()
    }

    /// The program ID in parameter `program`.
    pub(crate) fn program(&self) -> Result<Uuid7, BusError> {
        Uuid7::parse(self.need("program")?).ok_or_else(|| schema(&"program is no program ID"))
    }

    /// The open draft of `program` and its digest, which must be the caller's `expected_digest`.
    pub(crate) fn open_draft<'s>(&self, state: &'s ProgramState) -> Result<(&'s Program, Digest), BusError> {
        let id = self.program()?;
        state.life().guard_edit(&ArtifactId::Program(id)).map_err(|e| from_life(&e))?;
        let draft = state.draft(&id).ok_or_else(|| not_found(id))?;
        let digest = draft.digest().map_err(|e| schema(&e))?;
        if Some(digest) != self.digest("expected_digest")? {
            let text = format!("stale_program: the draft is {}", digest.as_str());
            return Err(BusError::Conflict(ConflictReason::HeadMoved, Detail::new(&text)));
        }
        Ok((draft, digest))
    }

    /// Whether the entry will name a person. It opens nothing: an edit of a person claims only the steps it is about,
    /// so that what a script wrote around them stays the script's ([`crate::edit::written`]). That holds for the window
    /// of the app too, whose entries name a person.
    pub(crate) fn is_person(&self) -> bool {
        adopt::is_person(self.principal.kind())
    }

    /// The registry as this caller sees it.
    pub(crate) fn audience(&self) -> Audience {
        match self.principal.kind() {
            PrincipalKind::Agent => Audience::Agent,
            _ => Audience::Person,
        }
    }

    /// The canonical bytes of the program file in parameter `key`.
    fn file(&self, key: &str, handle: &str) -> Result<Vec<u8>, BusError> {
        self.host.read(self.principal, self.def, key, handle, MAX_FILE_BYTES)
    }

    pub(crate) fn event(&self, body: CValue) -> Result<Event, BusError> {
        Ok(Event::new(EventType::new(&format!("{}@{}", self.def.id, self.def.major))?, body))
    }

    /// Calls `f` with what a conversion needs of the project.
    pub(crate) fn converting(
        &self,
        f: &dyn Fn(&Project<'_>) -> Result<Converted, ConvError>,
    ) -> Result<Converted, BusError> {
        let (manifest, default_stage) = (self.manifest()?, self.host.default_stage()?);
        let place = |handle: &str| self.host.place(handle);
        let digest =
            |def: &CommandDef, param: &str, handle: &str| self.host.digest(self.principal, def, param, handle).ok();
        let project = Project { manifest: &manifest, default_stage: &default_stage, place: &place, digest: &digest };
        f(&project).map_err(|e| convert_error(&e))
    }

    /// The identities in `shared`.
    pub(crate) fn shared(&self) -> Result<Vec<String>, BusError> {
        let CValue::Obj(o) = self.params else { return Ok(Vec::new()) };
        let Some(CValue::Arr(items)) = o.get("shared") else { return Ok(Vec::new()) };
        items.iter().map(|v| text_of(v).map(str::to_owned).ok_or_else(|| schema(&"shared lists texts"))).collect()
    }

    /// The check of a program against the manifest in force and this build's handlers.
    pub(crate) fn check(&self, bytes: &[u8]) -> Result<CheckResult, BusError> {
        check(self.host, bytes, self.audience()).map_err(|e| invariant(&e))
    }

    /// The answer of a command that made a draft from recorded entries. The program as a whole is
    /// the caller's: which entries it takes and what it shares.
    pub(crate) fn converted(&self, mut made: Converted) -> Reply {
        made.steps.insert(0, WrittenStep { step: made.program.program_id, source: None });
        let (event, mut result) = self.written(made.program, None, made.steps)?;
        result.insert("skipped".into(), CValue::Arr(made.skipped.iter().map(|s| s.to_value()).collect()));
        Ok((vec![event], Some(CValue::Obj(result))))
    }

    /// The event of a written draft and its counts.
    pub(crate) fn written(
        &self,
        program: Program,
        before: Option<Digest>,
        steps: Vec<WrittenStep>,
    ) -> Result<(Event, BTreeMap<String, CValue>), BusError> {
        let count = program.step_ids().len();
        let id = program.program_id.to_string();
        let e = DraftEvent::new(program, before, self.principal.id().as_str(), steps);
        let body = e.as_ref().and_then(DraftEvent::to_value).ok_or_else(|| schema(&"the program is too large"))?;
        let after = e.map(|e| e.after.as_str().to_owned()).unwrap_or_default();
        let result = BTreeMap::from([
            ("draft_digest".to_owned(), CValue::Str(after)),
            ("program_id".to_owned(), CValue::Str(id)),
            ("step_count".to_owned(), CValue::Num(count as f64)),
        ]);
        Ok((self.event(body)?, result))
    }
}

fn run_life(c: &Call<'_>) -> Reply {
    let state = c.state()?;
    let command = format!("{}@{}", c.def.id, c.def.major);
    let call = call_of(&command, c.params).map_err(|e| from_life(&e))?;
    let checker = InForce(c.host);
    let view = View { store: state.life(), drafts: &state, provenance: state.provenance(), checker: &checker };
    let (event, result) = plan(&view, c.principal, c.branch, c.before_request, &call).map_err(|e| from_life(&e))?;
    Ok((vec![c.event(event.to_value())?], Some(result.to_value())))
}

fn run_adopt(c: &Call<'_>) -> Reply {
    let state = c.state()?;
    let command = format!("{}@{}", c.def.id, c.def.major);
    let (event, result) = adopt::command::plan(state.provenance(), &state, c.principal, &command, c.params)
        .map_err(|e| from_adopt(&e))?;
    Ok((vec![c.event(event.to_value())?], Some(result)))
}

fn run_from_journal(c: &Call<'_>) -> Reply {
    let (from, to) = (c.digest("from")?, c.digest("to")?);
    let (Some(from), Some(to)) = (from, to) else { return Err(schema(&"from and to are required")) };
    let path = match c.text("branch") {
        Some(branch) => c.host.history(branch)?,
        None => c.history()?,
    };
    let id = c.host.new_id()?;
    let shared = c.shared()?;
    let made = c.converting(&|project| convert(&path, (&from, &to), c.text("title"), &shared, id, project))?;
    c.converted(made)
}

fn run_lift_value(c: &Call<'_>) -> Reply {
    let state = c.state()?;
    let (draft, before) = c.open_draft(&state)?;
    let choice = Choice {
        step: Uuid7::parse(c.need("step")?).ok_or_else(|| schema(&"step is no step ID"))?,
        arg: c.need("arg")?.to_owned(),
        name: c.need("name")?.to_owned(),
        description: c.text("description").map(str::to_owned),
        all_equal: matches!(c.params, CValue::Obj(o) if o.get("all_equal") == Some(&CValue::Bool(true))),
    };
    let (program, rewritten) = lift_value(draft, &*c.manifest()?, &choice).map_err(|e| {
        let d = detail(&e);
        match e {
            ValueError::UnknownStep(_) => BusError::NotFound(NotFoundReason::UnknownEntity, d),
            _ => BusError::Precondition(PreconditionReason::False, d),
        }
    })?;
    let steps = crate::edit::written(Some(draft), &program, Some(&[]), state.provenance(), c.is_person())?;
    let (event, mut result) = c.written(program, Some(before), steps)?;
    result.remove("step_count");
    let ids = rewritten.iter().map(|s| CValue::Str(s.to_string())).collect();
    result.insert("rewritten".into(), CValue::Arr(ids));
    Ok((vec![event], Some(CValue::Obj(result))))
}

fn run_import(c: &Call<'_>) -> Reply {
    let bytes = c.file("source", c.need("source")?)?;
    let doc = fid_canon::parse_with_limits(&bytes, MAX_FILE_BYTES, fid_program::MAX_DEPTH)
        .map_err(|e| schema(&format!("the file is not a JSON document: {e}")))?;
    let canonical = to_canonical_bytes(&doc).map_err(|e| schema(&e))?;
    let program = Program::parse(&canonical).map_err(|e| schema(&e))?;
    let id = program.program_id;
    let state = c.state()?;
    state.life().guard_edit(&ArtifactId::Program(id)).map_err(|e| from_life(&e))?;
    let old = state.draft(&id);
    let before = old.map(|p| p.digest().map_err(|e| schema(&e))).transpose()?;
    if before != c.digest("expected_digest")? {
        let now = before.map_or("none".to_owned(), |d| d.as_str().to_owned());
        return Err(BusError::Conflict(
            ConflictReason::HeadMoved,
            detail(&format!("stale_program: the draft is {now}")),
        ));
    }
    let steps = crate::edit::written(old, &program, None, state.provenance(), c.is_person())?;
    let notes = notes(&program, &*c.manifest()?);
    let (event, mut result) = c.written(program, before, steps)?;
    result.insert("notes".into(), notes.map_or_else(|| CValue::Arr(Vec::new()), |(_, all)| all));
    Ok((vec![event], Some(CValue::Obj(result))))
}

/// Most numbers without a unit that are told of one program.
const MOST_NOTES: usize = 20;

/// What the numbers without a unit in the steps of `program` are read as, as the member of an answer. In a program
/// they are in SI; who wrote it by hand may have meant millimetres.
fn notes(program: &Program, manifest: &Manifest) -> Option<(String, CValue)> {
    fn walk(steps: &[Step], manifest: &Manifest, out: &mut Vec<String>) {
        for step in steps {
            match &step.kind {
                StepKind::If { branches, else_body } => {
                    branches.iter().for_each(|b| walk(&b.body, manifest, out));
                    walk(else_body, manifest, out);
                }
                StepKind::Loop { body, .. } => walk(body, manifest, out),
                StepKind::Invoke { command, major, args, .. } => {
                    let of = CommandRef { id: command.clone(), major: *major };
                    let Some(def) = manifest.commands.get(&of) else { continue };
                    let value = |a: &Arg| if let Arg::Literal(v) = a { v.clone() } else { CValue::Bool(true) };
                    let args = args.iter().map(|(name, a)| (name.clone(), value(a))).collect();
                    let id = format!("{command}@{major}");
                    let plain = plain_numbers(&id, &def.params_schema, &args, &|_| true);
                    out.extend(
                        plain.iter().map(|p| format!("step {} ({id}), {}", step.step_id, p.note(&on_the_shop_floor))),
                    );
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&program.main, manifest, &mut out);
    program.subroutines.iter().for_each(|s| walk(&s.body, manifest, &mut out));
    let more = out.len().saturating_sub(MOST_NOTES);
    out.truncate(MOST_NOTES);
    if more > 0 {
        out.push(format!("and {more} more numbers without a unit"));
    }
    (!out.is_empty()).then(|| ("notes".to_string(), CValue::Arr(out.into_iter().map(CValue::Str).collect())))
}

fn run_lift(c: &Call<'_>) -> Reply {
    let state = c.state()?;
    let (draft, before) = c.open_draft(&state)?;
    let (program, _, report) = lift(draft, &*c.manifest()?, &SameArguments);
    let steps = crate::edit::written(Some(draft), &program, Some(&[]), state.provenance(), c.is_person())?;
    let (event, mut result) = c.written(program, Some(before), steps)?;
    result.remove("step_count");
    result.insert("report".into(), report.to_value());
    Ok((vec![event], Some(CValue::Obj(result))))
}

fn run_check(c: &Call<'_>) -> Reply {
    let bytes = match (c.text("program"), c.text("program_id")) {
        (Some(handle), None) => c.file("program", handle)?,
        (None, Some(id)) => {
            let id = Uuid7::parse(id).ok_or_else(|| schema(&"program_id is no program ID"))?;
            stored(&c.state()?, id)?.0
        }
        _ => return Err(schema(&"give program or program_id, one of them")),
    };
    let result = c.check(&bytes)?;
    if c.digest("manifest")?.is_some_and(|d| d != result.manifest_digest) {
        return Err(BusError::NotFound(
            NotFoundReason::UnknownEntity,
            Detail::new("this build holds only the running manifest"),
        ));
    }
    let mut value = result.to_value();
    if let (CValue::Obj(o), Ok(program)) = (&mut value, Program::parse(&bytes)) {
        o.extend(notes(&program, &*c.manifest()?));
    }
    Ok((Vec::new(), Some(value)))
}

fn not_found(id: Uuid7) -> BusError {
    let what = format!("program_not_found: the project has no program {id}, or no open draft of it");
    BusError::NotFound(NotFoundReason::UnknownEntity, detail(&what))
}

/// The open draft of program `id`, else its newest identified version, and its state.
pub(crate) fn stored(state: &ProgramState, id: Uuid7) -> Result<(Vec<u8>, life::LifeState), BusError> {
    if let Some(p) = state.draft(&id) {
        return p.to_canonical().map(|b| (b, life::LifeState::Draft)).map_err(|e| schema(&e));
    }
    let artifact = ArtifactId::Program(id);
    let newest = state.life().versions(&artifact).into_iter().rfind(|v| v.state != life::LifeState::Draft);
    newest
        .and_then(|v| Some((state.life().frozen_bytes(&artifact, v.version)?.to_vec(), v.state)))
        .ok_or_else(|| not_found(id))
}

fn add(
    set: &mut HandlerSet,
    host: &Arc<dyn ProgramHost>,
    def: CommandDef,
    run: fn(&Call<'_>) -> Reply,
) -> Result<(), BusError> {
    set.register(def.clone(), Box::new(Command { host: Arc::clone(host), def, run }))
}

/// Registers the handlers of this crate's commands.
pub fn register(set: &mut HandlerSet, host: &Arc<dyn ProgramHost>) -> Result<(), BusError> {
    for d in adopt::declarations() {
        add(set, host, d.def, run_adopt)?;
    }
    for d in life::declarations() {
        add(set, host, d.def, run_life)?;
    }
    for def in command_defs().map_err(|e| invariant(&e.to_string()))? {
        let run = match format!("{}@{}", def.id, def.major).as_str() {
            FROM_JOURNAL => run_from_journal,
            IMPORT_DRAFT => run_import,
            LIFT_PARAMETERS => run_lift,
            LIFT_VALUE => run_lift_value,
            _ => crate::edit::handler(&def.id)
                .or_else(|| crate::record::handler(&def.id))
                .ok_or_else(|| invariant(&format!("no handler for {}", def.id)))?,
        };
        add(set, host, def, run)?;
    }
    Ok(())
}

/// Registers the handler of `program.check@1`, whose definition is `fid-program`'s.
pub fn register_check(set: &mut HandlerSet, host: &Arc<dyn ProgramHost>) -> Result<(), BusError> {
    for def in fid_program::command_defs().map_err(|e| invariant(&e.to_string()))? {
        add(set, host, def, run_check)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// D-099, 9: a command that is wired, but in no list of `fid_program::stage`, is refused.
    #[test]
    fn a_command_nobody_has_looked_at_is_refused() {
        let code = |command: &str, wired| {
            let step_id = Uuid7::parse("0190d000-0000-7000-8000-000000000001").unwrap();
            let class = Some(fid_types::SideEffect::R1);
            let step =
                StepClass { step_id, command: command.to_owned(), class, human_only: Some(false), reachable: true };
            unusable(&step, wired).map(|d| d.code)
        };
        assert_eq!(code("geo.brand_new@1", true), Some(NOT_STAGE_BOUND));
        assert_eq!(code("geo.brand_new@1", false), Some(COMMAND_UNAVAILABLE));
        assert_eq!(code("geo.create_group@1", true), None);
        assert_eq!(code("export.results_aqdef@1", true), None, "the check looks at its arguments");
    }
}
