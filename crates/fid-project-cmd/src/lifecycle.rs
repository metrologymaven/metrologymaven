//! Project lifecycle commands on disk and on the bus (`CORE.PRJ.CONT.LIFE`, Part 2):
//! `project.create_project@1` (W2, `write_root`), `project.open_project@1` (R0, `read_root`),
//! `project.close_project@1` (R0), `project.save_project_as@1` (W1, `write_root`, long-running)
//! and `project.list_projects@1` (R0).
//!
//! Store-free identity records and the fail-closed genesis verifier live in
//! `fid_project::lifecycle`. This module wires them to `fid_bus::policy::fs::resolve_folder`,
//! `fid_store::Store` (`create_at`, `open_at`, `copy_to`), `fid_journal` (`Journal::on_store`,
//! `session_start`, `Checkpoint`, `verify_store`) and the recent-projects user setting.

use crate::{created_by, created_event, BusView};
use fid_bus::error::{
    BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason,
    ValidationReason,
};
use fid_bus::handler::{EntityId, EntityRef, Event, SettingKey, StateView};
use fid_bus::policy::fs::{resolve_folder, Roots};
use fid_bus::principal::{Principal, PrincipalRef};
use fid_bus::{append_outcome, AppendOutcome};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, Digest as CanonDigest, MAX_DEPTH};
use fid_journal::append::{AppendRequest, Clock, Journal, JournalError};
use fid_journal::checkpoint::{Checkpoint, Format as CheckpointFormat, Reason as CheckpointReason};
use fid_journal::entry::{
    parse_digest, session_start, AiAssistance, CommandDraft, DraftBody, EntryDraft, EntryTime, Field, Manifests,
    OsSalts, OutputDigest, PrincipalDraft, RecordedSalts, SaltSource, SessionInfo, GENESIS_PREV,
};
use fid_journal::verify::{
    damage_beside_newer, verify_store, verify_store_with, CancelFlag, VerifyOptions, VerifyReport, Walked,
};
use fid_project::container::ID_PATTERN;
use fid_project::id::{uuid_v7, ObservationSource};
use fid_project::lifecycle::{
    read_identity, Identity, IdentityError, IdentityRecord, JournalEntry, RecordBlobs, Refusal, SavedAsRecord,
    SourceRef, CLOSE_PROJECT, CREATE_PROJECT, LIST_PROJECTS, MAIN, OPEN_PROJECT, PROJECT_COPIED_FROM,
    PROJECT_IDENTIFIED, PROJECT_SAVED_AS, RECORD_STREAM, SAVE_PROJECT_AS,
};
use fid_project::{ContainerKind, Uuid};
use fid_registry::{CommandDef, DefError};
use fid_store::cas::{BlobStore, CasError, PutOpts};
use fid_store::layout::{is_nameless, Published};
use fid_store::schema::SchemaError;
use fid_store::{OpenMode, Store, StoreError, StoreWarning, TxnError, Value};
use fid_types::{Determinism, Digest as StoreDigest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex};

const LIFECYCLE_SINCE: &str = "2026-11-23";
const MAX_RECENT_PROJECTS: usize = 100;
const MAX_PAYLOAD_BYTES: u64 = 16 * 1024 * 1024;
const RECENT_FORMAT: &str = "fid-recent-projects/1";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn strs(xs: &[&str]) -> CValue {
    CValue::Arr(xs.iter().map(|s| text(s)).collect())
}

fn d(msg: impl fmt::Display) -> Detail {
    Detail::new(&msg.to_string())
}

fn store_digest(dig: CanonDigest) -> StoreDigest {
    StoreDigest::from_bytes(dig.0)
}

/// The rule of every label ([`fid_project::Label`]), also for the check of a dry run.
pub fn validate_label(label: &str) -> Result<(), BusError> {
    fid_project::Label::new(label)
        .map(drop)
        .map_err(|e| BusError::Validation(ValidationReason::Label, d(format!("project {e}"))))
}

/// Formats a Unix timestamp (seconds) as RFC 3339 UTC `YYYY-MM-DDTHH:MM:SSZ`.
pub fn format_utc_rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    // Howard Hinnant's civil-from-days algorithm (exact, no external chrono dep).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

// ------------------------------------------------------------------ command definitions

fn path_like_prop(desc: &str) -> CValue {
    obj([
        ("description", text(desc)),
        ("maxLength", CValue::Num(1024.0)),
        ("minLength", CValue::Num(1.0)),
        ("path_like", CValue::Bool(true)),
        ("type", text("string")),
    ])
}

fn label_prop(desc: &str) -> CValue {
    obj([
        ("description", text(desc)),
        ("maxLength", CValue::Num(fid_project::MAX_LABEL_CHARS as f64)),
        ("minLength", CValue::Num(1.0)),
        ("type", text("string")),
        ("x-untrusted", CValue::Bool(true)),
    ])
}

/// Which project a result is about, for a person: its folder and its name. The ID is `project`.
fn folder_prop() -> CValue {
    obj([("description", text("Handle of the project folder.")), ("type", text("string"))])
}

fn name_prop() -> CValue {
    obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))])
}

fn id_prop(desc: &str) -> CValue {
    obj([("description", text(desc)), ("pattern", text(ID_PATTERN)), ("type", text("string"))])
}

/// What an agent is told beside a project that it made or opened: its session does not go there. A text of the
/// program, which the schema fixes, so that it does not count as something found in a project.
pub const SESSION_STAYS: &str = "Your session has not moved: it stays in the project it was started with, or \
without one. To work in this project, fid mcp has to be started with it: in the settings of the AI client, put \
--project and the handle into the args of the entry that starts fid, as settings_line shows, keep its other args, \
and restart the client. Tell the person this, unless you can do it yourself.";

/// Adds [`SESSION_STAYS`] to what an agent is told of a project, and the line for the settings of its client.
pub fn tell_the_way(result: &mut CValue) {
    let CValue::Obj(result) = result else { return };
    let handle = result.get("handle").and_then(|h| to_canonical_bytes(h).ok());
    let Some(handle) = handle.and_then(|h| String::from_utf8(h).ok()) else { return };
    result.insert("next".to_owned(), text(SESSION_STAYS));
    let line = format!(r#""args": ["mcp", "--project", {handle}]"#);
    result.insert("settings_line".to_owned(), CValue::Str(line));
}

fn next_prop() -> CValue {
    obj([
        ("const", text(SESSION_STAYS)),
        ("description", text("For an agent: how to work in this project.")),
        ("type", text("string")),
    ])
}

fn settings_line_prop() -> CValue {
    let what = "For an agent: the line for the settings of the AI client that starts a session in this project.";
    obj([("description", text(what)), ("type", text("string"))])
}

/// Whether an agent has a lifecycle command (REQ-014). It does not have the save-as yet: the entry of a
/// save-as belongs on `main`, and the bus lets an agent write to a branch of its own only.
#[derive(Clone, Copy)]
enum Agents {
    Yes,
    No,
}

#[allow(clippy::too_many_arguments)]
fn base_def(
    agents: Agents,
    id: &str,
    title: &str,
    description: &str,
    side_effect: &str,
    fs_effect: &str,
    undo: &str,
    effects: &[&str],
    params_schema: CValue,
    result_schema: CValue,
) -> Result<CommandDef, DefError> {
    let (exposure, projection): (&[&str], _) = match agents {
        Agents::Yes => (&["cli", "mcp"], "exposed"),
        Agents::No => (&["cli"], "never"),
    };
    CommandDef::from_value(obj([
        ("algorithms", CValue::Arr(Vec::new())),
        ("cli_bare", CValue::Bool(false)),
        ("description", text(description)),
        ("determinism", text("D0")),
        ("effects", strs(effects)),
        ("exposure", strs(exposure)),
        ("fs_effect", text(fs_effect)),
        ("human_only", CValue::Bool(false)),
        ("id", text(id)),
        ("idempotency", text("none")),
        ("lifecycle", obj([("since", text(LIFECYCLE_SINCE)), ("state", text("active"))])),
        ("major", CValue::Num(1.0)),
        ("mcp_projection", text(projection)),
        ("network", text("none")),
        ("params_schema", params_schema),
        ("preconditions", CValue::Arr(Vec::new())),
        ("result_schema", result_schema),
        ("side_effect", text(side_effect)),
        ("title", text(title)),
        ("undo", text(undo)),
        ("web", text("available")),
    ]))
}

/// What open and close write themselves: neither is an event that the bus commits.
const SESSION_START: &str = "session_start";
const CHECKPOINT: &str = "checkpoint";

/// Registry definition of `project.create_project@1` (W2, D0, `write_root`).
pub fn create_project_def() -> Result<CommandDef, DefError> {
    let params = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([("label", label_prop("Project label.")), ("target", path_like_prop("Target folder handle."))]),
        ),
        ("required", strs(&["label", "target"])),
        ("type", text("object")),
    ]);
    let result = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                (
                    "folder",
                    obj([("description", text("Where the project is on this computer.")), ("type", text("string"))]),
                ),
                ("handle", folder_prop()),
                ("head", obj([("type", text("string"))])),
                ("label", name_prop()),
                ("namespace", id_prop("Project namespace UUID.")),
                ("next", next_prop()),
                ("project", id_prop("New UUIDv7 project ID.")),
                ("settings_line", settings_line_prop()),
            ]),
        ),
        ("required", strs(&["handle", "head", "label", "namespace", "project"])),
        ("type", text("object")),
    ]);
    base_def(
        Agents::Yes,
        CREATE_PROJECT,
        "Create project",
        "Creates an empty project in an approved root with a new UUIDv7 project ID and random namespace UUID. It never replaces what is at the target. A session of an agent does not move into the new project: to work in it, fid mcp has to be started with --project and its handle, and the answer says how.",
        "W2",
        "write_root",
        "head_move",
        &[PROJECT_IDENTIFIED],
        params,
        result,
    )
}

/// Registry definition of `project.open_project@1` (W1, D0, `read_root`). It writes nothing in the project that
/// this bus commits to, but a session entry in the one it opens, and the user's list of recent projects.
pub fn open_project_def() -> Result<CommandDef, DefError> {
    let params = obj([
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj([("source", path_like_prop("Project folder handle."))])),
        ("required", strs(&["source"])),
        ("type", text("object")),
    ]);
    let result = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("branches", obj([("items", obj([("type", text("string"))])), ("type", text("array"))])),
                ("handle", folder_prop()),
                ("head", obj([("type", text("string"))])),
                ("label", name_prop()),
                ("next", next_prop()),
                ("project", id_prop("Project UUIDv7 ID.")),
                ("settings_line", settings_line_prop()),
                ("read_only", obj([("type", text("boolean"))])),
            ]),
        ),
        ("required", strs(&["branches", "handle", "head", "label", "project", "read_only"])),
        ("type", text("object")),
    ]);
    base_def(
        Agents::Yes,
        OPEN_PROJECT,
        "Open project",
        "Opens a project folder, says what is in it and closes it again. In an export root this takes the write lock, adds a session entry to the project's journal and puts the project in the user's list of recent projects. In an import root it only reads. A session of an agent does not move into the project: to work in it, fid mcp has to be started with --project and its handle, and the answer says how.",
        "W1",
        "read_root",
        "not_undoable",
        &[SESSION_START],
        params,
        result,
    )
}

/// Registry definition of `project.close_project@1` (W1, D0).
pub fn close_project_def() -> Result<CommandDef, DefError> {
    let params = obj([
        ("additionalProperties", CValue::Bool(false)),
        ("properties", CValue::Obj(BTreeMap::new())),
        ("type", text("object")),
    ]);
    let result = obj([
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj([("checkpointed", obj([("type", text("boolean"))]))])),
        ("required", strs(&["checkpointed"])),
        ("type", text("object")),
    ]);
    base_def(
        Agents::Yes,
        CLOSE_PROJECT,
        "Close project",
        "Writes a checkpoint of the journal into the project when it is writable. No entry is added. The command line then ends and releases the project. The app and fid mcp keep the project open until they end.",
        "W1",
        "none",
        "not_undoable",
        &[CHECKPOINT],
        params,
        result,
    )
}

/// Registry definition of `project.save_project_as@1` (W1, D0, `write_root`).
pub fn save_project_as_def() -> Result<CommandDef, DefError> {
    let params = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("label", label_prop("Optional new label for the copy.")),
                ("target", path_like_prop("Destination folder handle in an approved export root.")),
            ]),
        ),
        ("required", strs(&["target"])),
        ("type", text("object")),
    ]);
    let result = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("handle", folder_prop()),
                ("label", name_prop()),
                ("namespace", id_prop("Preserved namespace UUID.")),
                ("project", id_prop("New UUIDv7 project ID of the copy.")),
                ("source_head", obj([("type", text("string"))])),
                ("source_project", id_prop("Source project UUIDv7 ID.")),
                ("whole_paths", whole_paths_prop()),
            ]),
        ),
        ("required", strs(&["handle", "label", "namespace", "project", "source_head", "source_project"])),
        ("type", text("object")),
    ]);
    base_def(
        Agents::No,
        SAVE_PROJECT_AS,
        "Save project as",
        "Atomically copies the open project into an approved export root with a new project ID and identical entity IDs. The copy also holds the source files of imports, which the project keeps.",
        "W1",
        "write_root",
        "not_undoable",
        &[PROJECT_COPIED_FROM, PROJECT_SAVED_AS],
        params,
        result,
    )
}

/// Registry definition of `project.list_projects@1` (R0, D0).
pub fn list_projects_def() -> Result<CommandDef, DefError> {
    let params = obj([
        ("additionalProperties", CValue::Bool(false)),
        ("properties", CValue::Obj(BTreeMap::new())),
        ("type", text("object")),
    ]);
    let item = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("handle", folder_prop()),
                ("label", name_prop()),
                ("last_opened", obj([("type", text("string"))])),
                ("project", id_prop("Project UUIDv7 ID.")),
            ]),
        ),
        ("required", strs(&["handle", "label", "last_opened", "project"])),
        ("type", text("object")),
    ]);
    let result = obj([
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj([("projects", obj([("items", item), ("type", text("array"))]))])),
        ("required", strs(&["projects"])),
        ("type", text("object")),
    ]);
    base_def(
        Agents::Yes,
        LIST_PROJECTS,
        "List projects",
        "Lists the user's recent projects sorted by last opened, newest first, at most 100.",
        "R0",
        "none",
        "not_undoable",
        &[],
        params,
        result,
    )
}

/// All five lifecycle command definitions of `CORE.PRJ.CONT.LIFE`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![
        create_project_def()?,
        open_project_def()?,
        close_project_def()?,
        save_project_as_def()?,
        list_projects_def()?,
    ])
}

// ------------------------------------------------------------------ recent projects (REQ-006)

/// One entry in the user's recent-projects setting (`REQ-CORE.PRJ.CONT.LIFE-006`, `AC-5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentProject {
    pub handle: String,
    pub project: Uuid,
    pub label: String,
    pub last_opened: String,
    /// Monotonic sequence tie-breaker when two projects are opened within the same second.
    order: u64,
}

impl RecentProject {
    pub fn to_value(&self) -> CValue {
        obj([
            ("handle", text(&self.handle)),
            ("label", text(&self.label)),
            ("last_opened", text(&self.last_opened)),
            ("project", text(&self.project.to_string())),
        ])
    }
}

/// Bounded (<= 100) recent-projects list stored as a user setting, sorted newest first.
#[derive(Debug, Clone, Default)]
pub struct RecentProjects {
    entries: Vec<RecentProject>,
    counter: u64,
}

impl RecentProjects {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an open/create/save-as touch of `project`, keeping newest first and at most 100. The
    /// row of the same folder is replaced. Another folder with the same project ID, which is a plain
    /// copy of it, gets a row of its own.
    pub fn record(&mut self, handle: &str, project: Uuid, label: &str, last_opened_utc: String) {
        self.counter = self.counter.saturating_add(1);
        self.entries.retain(|e| e.handle != handle);
        self.entries.push(RecentProject {
            handle: handle.to_owned(),
            project,
            label: label.to_owned(),
            last_opened: last_opened_utc,
            order: self.counter,
        });
        self.entries.sort_by(|a, b| {
            b.last_opened
                .cmp(&a.last_opened)
                .then_with(|| b.order.cmp(&a.order))
                .then_with(|| a.project.cmp(&b.project))
        });
        if self.entries.len() > MAX_RECENT_PROJECTS {
            self.entries.truncate(MAX_RECENT_PROJECTS);
        }
    }

    /// Returns the recent projects sorted newest first, at most 100 (`REQ-006`).
    pub fn list(&self) -> &[RecentProject] {
        &self.entries
    }

    /// Records what `later` holds, oldest first: the touches of one command, on a list that others
    /// may have written since.
    pub fn merge(&mut self, later: &RecentProjects) {
        for e in later.entries.iter().rev() {
            self.record(&e.handle, e.project, &e.label, e.last_opened.clone());
        }
    }

    /// Reads the wire form back ([`RecentProjects::to_value`]). Anything else than a list of this
    /// format is `Err` with what is wrong; a caller that only shows the list starts an empty one.
    pub fn from_value(v: &CValue) -> Result<RecentProjects, String> {
        let CValue::Obj(o) = v else { return Err("recent projects are an object".into()) };
        if o.get("format") != Some(&text(RECENT_FORMAT)) {
            return Err(format!("recent projects are not of format {RECENT_FORMAT}"));
        }
        let Some(CValue::Arr(rows)) = o.get("projects") else { return Err("projects is an array".into()) };
        if rows.len() > MAX_RECENT_PROJECTS {
            return Err(format!("more than {MAX_RECENT_PROJECTS} recent projects"));
        }
        let mut out = RecentProjects::new();
        // Oldest first, so that the tie-breaker of one second keeps the order of the list.
        for row in rows.iter().rev() {
            let field = |key: &str| match row {
                CValue::Obj(o) => match o.get(key) {
                    Some(CValue::Str(s)) if !s.chars().any(char::is_control) => Ok(s.as_str()),
                    _ => Err(format!("a recent project has no text {key:?}")),
                },
                _ => Err("a recent project is an object".to_owned()),
            };
            let project = Uuid::parse(field("project")?).map_err(|e| format!("recent project ID: {e:?}"))?;
            out.record(field("handle")?, project, field("label")?, field("last_opened")?.to_owned());
        }
        Ok(out)
    }

    /// Canonical JSON wire form of the user setting.
    pub fn to_value(&self) -> CValue {
        obj([
            ("format", text(RECENT_FORMAT)),
            ("projects", CValue::Arr(self.entries.iter().map(RecentProject::to_value).collect())),
        ])
    }
}

/// Runs `project.list_projects@1` (`REQ-006`, `AC-5`).
pub fn list_projects(recent: &RecentProjects) -> CValue {
    obj([("projects", CValue::Arr(recent.list().iter().map(RecentProject::to_value).collect()))])
}

// ------------------------------------------------------------------ store identity read

/// The records of a project's blob store, for the read of its identity.
pub struct StoreRecordBlobs<'a>(pub &'a BlobStore);

impl RecordBlobs for StoreRecordBlobs<'_> {
    fn object(&self, digest: &CanonDigest, max_bytes: usize) -> Result<Option<Vec<u8>>, String> {
        match self.0.read_object(&store_digest(*digest), max_bytes as u64) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(CasError::NotFound(_) | CasError::OutOfRange { .. }) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

fn identity_bus_error(e: &IdentityError) -> BusError {
    match e.refusal {
        // Its detail says what to do.
        Refusal::Newer => BusError::Precondition(PreconditionReason::False, d(&e.detail)),
        _ => BusError::Internal(InternalReason::InvariantViolated, d(e)),
    }
}

/// What can be done about a lock that this computer cannot check (`CORE.STO.LAYOUT`, "Manual
/// recovery"), or `None` if `e` is not one: the lock file names a process on another computer, or cannot be
/// read. On the computer that left it, the next command that writes takes it over.
///
/// The text can reach an agent as well as a person. Neither may skip the first step, and so it comes first.
pub fn lock_advice(e: &StoreError) -> Option<String> {
    const BY_HAND: &str = "make sure that no computer has the project open, copy the project folder to a safe \
                           place, and delete the file `lock` in it";
    match e {
        StoreError::LockedElsewhere(i) if is_nameless(&i.host) => Some(format!(
            "Process {} opened the project for writing at {}, on a computer without a name of its own (`{}`), which \
             can be this one or a different one. If no computer has the project open, the lock is left over: \
             {BY_HAND}. Give the computer a name of its own, and fid clears later locks of a crashed program there without help",
            i.pid,
            format_utc_rfc3339(i.started),
            i.host
        )),
        StoreError::LockedElsewhere(i) => Some(format!(
            "Process {} on the computer {} opened the project for writing at {}. Whether it still has the project \
             open cannot be seen from this computer. Close the project there. If the program ended there without \
             closing it, run `fid project close-project` for the project on that computer. If that computer no \
             longer exists, or is this one under an older name, the lock is left over: {BY_HAND}",
            i.pid,
            i.host,
            format_utc_rfc3339(i.started)
        )),
        StoreError::LockFileInvalid => Some(format!(
            "The file `lock` in the project folder cannot be read, so it does not say which computer has the project \
             open. If none has, the lock is left over: {BY_HAND}"
        )),
        _ => None,
    }
}

/// What a person has to know about the write lock that was taken.
pub fn lock_warning(w: &StoreWarning) -> String {
    match w {
        StoreWarning::StaleLockTaken(i) => format!(
            "process {} on {}, which opened this project for writing at {}, seems to have ended without closing it; \
             its lock was taken over. If a different computer has the same name, make sure that it does not have the \
             project open",
            i.pid,
            i.host,
            format_utc_rfc3339(i.started)
        ),
        StoreWarning::UnknownDrive(name) => {
            format!("the program does not know this kind of drive ({name}); do not open the project from two computers")
        }
        StoreWarning::ForeignFolder(name) => format!(
            "the folder {name}, beside the project, is named like a copy that was not finished, but something in it \
             is not from fid. It was left as it is. If nobody needs it, delete it"
        ),
        StoreWarning::KernelsMade => "the project had no folder `kernels`, and an empty one was made. This \
                                      version puts nothing there. If a later version did, its files are missing \
                                      now: compare the project with the original"
            .to_owned(),
        StoreWarning::CutLockTaken => "a program on this computer ended while it opened this project, as when the \
                                       power fails; its lock was taken over"
            .to_owned(),
        StoreWarning::LogLost => {
            "the last changes of this project are lost: the file project.db-wal, in which they were, is missing or \
             was cut. It belongs to the project as long as a program has it open or ended without closing it, so \
             copy the whole folder. What is there is sound. If you still have that file, end every program that has \
             the project open and put the file back, but only if nothing has been written to the project since: this \
             command must have changed nothing either. Otherwise the old file would damage the project; put it into \
             a copy of the folder from before"
                .to_owned()
        }
    }
}

fn store_error_to_bus(e: StoreError) -> BusError {
    match e {
        StoreError::Locked(_) => BusError::Precondition(PreconditionReason::ProjectLocked, d(e)),
        StoreError::LockedElsewhere(_) | StoreError::LockFileInvalid => {
            let advice = lock_advice(&e).map(|a| format!(". {a}")).unwrap_or_default();
            BusError::Precondition(PreconditionReason::ProjectLocked, d(format!("the project is locked{advice}")))
        }
        StoreError::NotEmpty => BusError::Policy(PolicyReason::WouldOverwrite, d(e)),
        StoreError::FolderSwapped | StoreError::SymlinkRefused => BusError::Policy(PolicyReason::OutsideRoot, d(e)),
        StoreError::ReadOnlyUnavailable(_) => BusError::Precondition(PreconditionReason::False, d(e)),
        StoreError::NotAProject(_) => BusError::NotFound(NotFoundReason::UnknownEntity, d(e)),
        StoreError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound => {
            BusError::NotFound(NotFoundReason::UnknownEntity, d(e))
        }
        StoreError::Io(ref io)
            if matches!(io.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem) =>
        {
            BusError::Precondition(PreconditionReason::False, d(format!("the folder cannot be written: {e}")))
        }
        StoreError::NetworkFsUnsupported
        | StoreError::RenameUnsupported
        | StoreError::NotPermitted { .. }
        | StoreError::PartMissing(_)
        | StoreError::PartEmpty(_)
        | StoreError::FormatInvalid(_)
        | StoreError::LayoutTooNew { .. }
        | StoreError::LeftoverJournal(_) => BusError::Precondition(PreconditionReason::False, d(e)),
        other => BusError::Internal(InternalReason::Storage, d(other)),
    }
}

fn txn_error_to_bus(e: TxnError) -> BusError {
    match e {
        TxnError::Store(se) | TxnError::Schema(SchemaError::Store(se)) => store_error_to_bus(se),
        TxnError::ReadOnly => BusError::Policy(PolicyReason::BadRoot, d("read-only store")),
        // The state of the project, and no fault of this program.
        TxnError::Schema(SchemaError::SchemaInvalid(_) | SchemaError::SchemaTooNew { .. }) => {
            BusError::Precondition(PreconditionReason::False, d(e))
        }
        other => BusError::Internal(InternalReason::Storage, d(other)),
    }
}

fn journal_error_to_bus(e: JournalError) -> BusError {
    match e {
        JournalError::HeadMoved { .. } => BusError::Conflict(ConflictReason::HeadMoved, d(e)),
        JournalError::ReadOnly(_) => BusError::Policy(PolicyReason::BadRoot, d(e)),
        JournalError::Newer(_) => BusError::Precondition(PreconditionReason::False, d(e)),
        other => BusError::Internal(InternalReason::Storage, d(other)),
    }
}

/// Reads and verifies the project's identity from `store` using `fid_project::lifecycle::read_identity`
/// (`REQ-008`, `REQ-009`, AC-6, AC-7), supplying `promoted_from` from each verified entry header
/// and loading payloads and record blobs through the safe CAS object reader.
pub fn read_store_identity(store: &Store) -> Result<Identity, BusError> {
    let rows: Vec<(String, Vec<u8>)> = store
        .read(|conn| {
            let mut st = conn.prepare("SELECT hash, header FROM entries WHERE stream = ?1 ORDER BY seq ASC")?;
            let iter = st.query_map([RECORD_STREAM], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
            let mut out = Vec::new();
            for row in iter {
                out.push(row?);
            }
            Ok(out)
        })
        .map_err(txn_error_to_bus)?;

    let payload_map: BTreeMap<String, String> = store
        .read(|conn| {
            let mut st = conn.prepare("SELECT entry_hash, digest FROM entry_blobs WHERE role = 'payload'")?;
            let iter = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            let mut map = BTreeMap::new();
            for row in iter {
                let (h, dig) = row?;
                map.insert(h, dig);
            }
            Ok(map)
        })
        .map_err(txn_error_to_bus)?;

    let blobs = store.blobs();
    let mut entries = Vec::with_capacity(rows.len());
    for (hash, hdr_bytes) in rows {
        let header = parse_with_limits(&hdr_bytes, 1024 * 1024, MAX_DEPTH)
            .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))?;
        let promoted_from = match &header {
            CValue::Obj(o) => match o.get("promoted_from") {
                Some(CValue::Str(s)) => parse_digest(s),
                _ => None,
            },
            _ => None,
        };
        let payload = if let Some(pdig_str) = payload_map.get(&hash) {
            let pdig = parse_digest(pdig_str)
                .ok_or_else(|| BusError::Internal(InternalReason::InvariantViolated, d("bad payload digest")))?;
            match blobs.read_object(&store_digest(pdig), MAX_PAYLOAD_BYTES) {
                Ok(bytes) => {
                    let pv = parse_with_limits(&bytes, MAX_PAYLOAD_BYTES as usize, MAX_DEPTH)
                        .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))?;
                    Some(pv)
                }
                Err(CasError::NotFound(_)) => None,
                Err(e) => return Err(BusError::Internal(InternalReason::Storage, d(e))),
            }
        } else {
            None
        };
        entries.push(JournalEntry { header, payload, promoted_from });
    }

    read_identity(entries, StoreRecordBlobs(blobs)).map_err(|e| {
        let newer = e.refusal == Refusal::Newer;
        match newer.then(|| damage_beside_newer(store, RECORD_STREAM)).flatten() {
            Some(damage) => BusError::Internal(InternalReason::InvariantViolated, d(damage)),
            None => identity_bus_error(&e),
        }
    })
}

fn read_branches_and_head(store: &Store) -> Result<(Vec<String>, CanonDigest), BusError> {
    let rows: Vec<(String, String)> = store
        .read(|conn| {
            let mut st = conn.prepare("SELECT branch, hash FROM entries WHERE stream = ?1 ORDER BY seq ASC")?;
            let iter = st.query_map([RECORD_STREAM], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            let mut out = Vec::new();
            for row in iter {
                out.push(row?);
            }
            Ok(out)
        })
        .map_err(txn_error_to_bus)?;

    let mut branches = BTreeSet::new();
    let mut last_hash = GENESIS_PREV;
    for (br, h) in rows {
        branches.insert(br);
        if let Some(dig) = parse_digest(&h) {
            last_hash = dig;
        }
    }
    Ok((branches.into_iter().collect(), last_hash))
}

// A lifecycle command extends its branch's active undo path. The stream
// tail used for the append CAS can belong to a different branch.
fn branch_parent(store: &Store, branch: &str) -> Result<Option<CanonDigest>, BusError> {
    let hash = store
        .read(|conn| {
            let mut query =
                conn.prepare("SELECT hash FROM entries WHERE stream=?1 AND branch=?2 ORDER BY seq DESC LIMIT 1")?;
            let mut rows = query.query_map([RECORD_STREAM, branch], |row| row.get::<_, String>(0))?;
            rows.next().transpose()
        })
        .map_err(txn_error_to_bus)?;
    hash.map(|value| {
        parse_digest(&value).ok_or_else(|| BusError::Internal(InternalReason::Storage, d("invalid branch head")))
    })
    .transpose()
}

/// The project's label: that of its latest genesis that names one (a copy without a label of its own
/// keeps the source's). Only the identity commands count; a part or a stage has a label too.
pub fn read_project_label(store: &Store) -> String {
    let rows: Vec<(Vec<u8>, String)> = store
        .read(|conn| {
            let mut st = conn.prepare(
                "SELECT e.header, eb.digest FROM entries e JOIN entry_blobs eb ON eb.entry_hash = e.hash \
                 WHERE e.stream = ?1 AND e.kind = 'command' AND eb.role = 'payload' ORDER BY e.seq DESC",
            )?;
            let iter = st.query_map([RECORD_STREAM], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?)))?;
            let mut out = Vec::new();
            for r in iter {
                out.push(r?);
            }
            Ok(out)
        })
        .unwrap_or_default();

    for (header, digest) in rows {
        if let Some(label) = genesis_label(store, &header, &digest) {
            return label;
        }
    }
    "Untitled Project".to_owned()
}

/// The label a genesis entry gave its project. `None` for every other entry, also for the
/// source's side of a save-as, whose label is that of the copy.
fn genesis_label(store: &Store, header: &[u8], payload: &str) -> Option<String> {
    let member = |v: &CValue, key: &str| match v {
        CValue::Obj(o) => o.get(key).cloned(),
        _ => None,
    };
    let header = parse_with_limits(header, 1024 * 1024, MAX_DEPTH).ok()?;
    let id = member(&member(&header, "command")?, "id")?;
    if id != text(CREATE_PROJECT) && id != text(SAVE_PROJECT_AS) {
        return None;
    }
    let bytes = store.blobs().read_object(&store_digest(parse_digest(payload)?), 64 * 1024).ok()?;
    let payload = parse_with_limits(&bytes, 64 * 1024, MAX_DEPTH).ok()?;
    let CValue::Arr(events) = member(&payload, "events")? else { return None };
    if events.iter().any(|e| member(e, "type") == Some(text(PROJECT_SAVED_AS))) {
        return None;
    }
    match member(&member(&payload, "args")?, "label")? {
        CValue::Str(label) => Some(label),
        _ => None,
    }
}

fn to_journal_principal(p: &Principal) -> PrincipalDraft {
    PrincipalDraft {
        kind: p.kind(),
        identity: text(p.id().as_str()),
        on_behalf_of: p.on_behalf_of().map(PrincipalRef::to_value),
    }
}

fn make_time(clock: &dyn Clock, mono_bump: u64) -> EntryTime {
    let now = clock.now();
    EntryTime {
        // Bus entries retain nanoseconds. Rounding a lifecycle entry down to
        // the second can make an immediate reopen regress behind that head.
        utc: fid_journal::stream::format_utc(now),
        mono_ns: (now.as_nanos() as u64).saturating_add(mono_bump),
        sync: "synced".to_owned(),
    }
}

fn draw_uuid_v4(source: &mut dyn ObservationSource) -> Result<Uuid, BusError> {
    let bits = source.random_bits(128).map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;
    let mut b = bits.value().to_be_bytes();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Ok(Uuid::from_bytes(b))
}

fn draw_uuid_v7(source: &mut dyn ObservationSource) -> Result<Uuid, BusError> {
    let (ms, bits) = source.draw_v7().map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;
    uuid_v7(ms, &bits).map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))
}

fn draw_shared_salts(has_obo: bool) -> Result<(RecordedSalts, RecordedSalts), BusError> {
    let mut os = OsSalts;
    let id_salt = os.salt(Field::Identity).map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;
    let obo_salt = if has_obo {
        Some(os.salt(Field::OnBehalfOf).map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?)
    } else {
        None
    };
    let args_salt = os.salt(Field::Args).map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;
    let events_salt = os.salt(Field::Events).map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;

    let mut s_map = BTreeMap::new();
    s_map.insert(Field::Identity, id_salt);
    if let Some(s) = obo_salt {
        s_map.insert(Field::OnBehalfOf, s);
    }
    let mut g_map = s_map.clone();
    g_map.insert(Field::Args, args_salt);
    g_map.insert(Field::Events, events_salt);
    Ok((RecordedSalts(s_map), RecordedSalts(g_map)))
}

fn event_envelope(ev_type: &str, body: CValue) -> CValue {
    obj([("body", body), ("type", text(ev_type))])
}

// ------------------------------------------------------------------ session & results

/// Result of `project.create_project@1` (`REQ-001`, `AC-1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateResult {
    pub project: Uuid,
    pub namespace: Uuid,
    pub head: CanonDigest,
    pub label: String,
    pub handle: String,
}

impl CreateResult {
    pub fn to_value(&self) -> CValue {
        obj([
            ("handle", text(&self.handle)),
            ("head", text(&self.head.to_string())),
            ("label", text(&self.label)),
            ("namespace", text(&self.namespace.to_string())),
            ("project", text(&self.project.to_string())),
        ])
    }
}

/// Result of `project.open_project@1` (`REQ-002`, `REQ-012`, `AC-2`, `AC-8`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenResult {
    pub project: Uuid,
    pub namespace: Uuid,
    pub branches: Vec<String>,
    pub head: CanonDigest,
    pub label: String,
    pub handle: String,
    pub read_only: bool,
}

impl OpenResult {
    pub fn to_value(&self) -> CValue {
        obj([
            ("branches", CValue::Arr(self.branches.iter().map(|b| text(b)).collect())),
            ("handle", text(&self.handle)),
            ("head", text(&self.head.to_string())),
            ("label", text(&self.label)),
            ("project", text(&self.project.to_string())),
            ("read_only", CValue::Bool(self.read_only)),
        ])
    }
}

/// Result of `project.close_project@1` (`REQ-003`, `REQ-012`, `AC-2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseResult {
    pub checkpoint: Option<Checkpoint>,
}

impl CloseResult {
    pub fn to_value(&self) -> CValue {
        obj([("checkpointed", CValue::Bool(self.checkpoint.is_some()))])
    }
}

/// Result of `project.save_project_as@1` (`REQ-004`, `REQ-011`, `AC-3`, `AC-6`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveAsResult {
    pub project: Uuid,
    pub namespace: Uuid,
    pub source_project: Uuid,
    pub source_head: CanonDigest,
    /// The source's `ProjectSavedAs` entry.
    pub entry: CanonDigest,
    pub target_handle: String,
    /// What was found of old entries with whole paths, if somebody looked ([`WholePaths::of`]).
    pub whole_paths: Option<WholePaths>,
    /// The label of the copy.
    pub label: String,
    /// The folder of the copy, for what the user has to know about its place. Not in the answer.
    pub published: Option<Published>,
}

impl SaveAsResult {
    pub fn to_value(&self) -> CValue {
        let mut out = obj([
            ("handle", text(&self.target_handle)),
            ("label", text(&self.label)),
            ("namespace", text(&self.namespace.to_string())),
            ("project", text(&self.project.to_string())),
            ("source_head", text(&self.source_head.to_string())),
            ("source_project", text(&self.source_project.to_string())),
        ]);
        if let (CValue::Obj(o), Some(paths)) = (&mut out, &self.whole_paths) {
            o.insert("whole_paths".to_string(), paths.to_value());
        }
        out
    }
}

/// Most entries that [`WholePaths`] names.
const MAX_NAMED: usize = 100;

/// The entries of older programs that hold the whole path of a file or folder of a person (D-110, 7). The
/// copy holds them too. The paths themselves are not told: the answer may be passed on as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholePaths {
    /// Every entry was looked at. Else the project could not be read to its end, or is too large.
    pub complete: bool,
    pub count: u64,
    /// The sequence numbers of the first ones.
    pub first: Vec<u64>,
}

/// The schema of [`WholePaths::to_value`].
fn whole_paths_prop() -> CValue {
    let described = |ty: &str, d: &str| obj([("type", text(ty)), ("description", text(d))]);
    obj([
        ("type", text("object")),
        (
            "description",
            text(
                "Entries of older programs that hold whole paths of files, which can tell names of people and \
                  customers. The copy holds them too.",
            ),
        ),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["complete", "count", "first"])),
        (
            "properties",
            obj([
                ("complete", described("boolean", "Every entry was looked at.")),
                ("count", described("string", "How many there are (decimal).")),
                (
                    "first",
                    obj([
                        ("type", text("array")),
                        ("items", described("string", "Sequence of an entry (decimal).")),
                        ("description", text("The first ones, at most 100.")),
                    ]),
                ),
            ]),
        ),
    ])
}

/// Whether `value` is a path that names a folder: more than a project keeps of one today.
fn tells_a_folder(value: &CValue) -> bool {
    match value {
        CValue::Str(s) => s.contains(['/', '\\']) && fid_types::kept_path(s) != *s,
        _ => false,
    }
}

/// Whether an object in `value` has a whole path as its `source`, as the events of imports and exports did.
fn a_source_tells(value: &CValue) -> bool {
    match value {
        CValue::Obj(o) => o.get("source").is_some_and(tells_a_folder) || o.values().any(a_source_tells),
        CValue::Arr(items) => items.iter().any(a_source_tells),
        _ => false,
    }
}

impl WholePaths {
    /// Looks at every entry in `store`. `names` gives the parameters of a command (`name@major`) that name a
    /// file or folder; `None` for a command that it does not know, of which every parameter counts.
    pub fn of(store: &Store, names: &dyn Fn(&str) -> Option<Vec<String>>, cancel: CancelFlag) -> WholePaths {
        let opts = VerifyOptions { cancel: Some(cancel), ..VerifyOptions::default() };
        let (mut count, mut first) = (0_u64, Vec::new());
        let mut each = |entry: Walked<'_>| {
            let member = |v: Option<&CValue>, k: &str| match v {
                Some(CValue::Obj(o)) => o.get(k).cloned(),
                _ => None,
            };
            let (Some(payload), command) = (entry.payload, entry.header.get("command")) else { return };
            let (Some(CValue::Str(id)), Some(CValue::Num(major))) = (member(command, "id"), member(command, "major"))
            else {
                return;
            };
            let Some(CValue::Obj(args)) = payload.get("args") else { return };
            let names = names(&format!("{id}@{major}"));
            let named = |k: &String| names.as_ref().is_none_or(|names| names.contains(k));
            let file = names.as_ref().is_none_or(|names| !names.is_empty());
            let told = args.iter().any(|(k, v)| named(k) && tells_a_folder(v))
                || (file && payload.get("events").is_some_and(a_source_tells));
            if told {
                count += 1;
                if first.len() < MAX_NAMED {
                    first.push(entry.seq);
                }
            }
        };
        let done = verify_store_with(store, RECORD_STREAM, &opts, &mut each);
        WholePaths { complete: done.is_ok_and(|report| report.ok()), count, first }
    }

    pub fn to_value(&self) -> CValue {
        obj([
            ("complete", CValue::Bool(self.complete)),
            ("count", text(&self.count.to_string())),
            ("first", CValue::Arr(self.first.iter().map(|n| text(&n.to_string())).collect())),
        ])
    }
}

/// An open project session holding the store (and its OS write lock when writable).
pub struct ProjectSession {
    store: Store,
    identity: Identity,
    label: String,
    handle: String,
    read_only: bool,
    branch: String,
    commit_lock: Mutex<()>,
    clock: Arc<dyn Clock>,
    manifests: Manifests,
    /// The `session_header` of a project that was opened, until the first entry of the session.
    opening: Mutex<Option<EntryDraft>>,
}

impl fmt::Debug for ProjectSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectSession")
            .field("project", &self.identity.project())
            .field("handle", &self.handle)
            .field("read_only", &self.read_only)
            .field("branch", &self.branch)
            .finish_non_exhaustive()
    }
}

impl ProjectSession {
    pub fn project_id(&self) -> Uuid {
        self.identity.project()
    }

    pub fn namespace(&self) -> Uuid {
        self.identity.namespace()
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The label the project was given; untrusted text.
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn branch(&self) -> &str {
        &self.branch
    }

    pub fn set_branch(&mut self, branch: &str) {
        self.branch = branch.to_owned();
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Refuses any write command when the session was opened read-only from an import root
    /// (`REQ-CORE.PRJ.CONT.LIFE-012`, `AC-8`).
    pub fn require_writable(&self) -> Result<(), BusError> {
        if self.read_only {
            return Err(BusError::Policy(
                PolicyReason::BadRoot,
                d("session is read-only (opened from an import root)"),
            ));
        }
        Ok(())
    }

    /// Appends an entry, with the header of this session directly before it in the same transaction if it is
    /// the first one (D-077). A session that appends nothing leaves the project as it was.
    fn append(&self, mut req: AppendRequest) -> Result<CanonDigest, JournalError> {
        let jr = Journal::on_store_with_clock(&self.store, RECORD_STREAM, Arc::clone(&self.clock))?;
        let mut opening = self
            .opening
            .lock()
            .map_err(|_| JournalError::AppendFailed("the session header lock is poisoned".into()))?;
        if let Some(header) = opening.as_ref() {
            let mut first = AppendRequest::new(header.clone());
            first.draft.time = req.draft.time.clone();
            // The entry follows the header, and the header what the entry was to follow.
            first.expected_prev = req.expected_prev.take();
            req.opening = Some(Box::new(first));
        }
        let hash = jr.append(req)?;
        *opening = None;
        Ok(hash)
    }

    /// Runs `fid journal verify-chain` over this session's store (`AC-3`).
    pub fn verify_chain(&self) -> Result<VerifyReport, BusError> {
        verify_store(&self.store, RECORD_STREAM, &VerifyOptions::default())
            .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))
    }

    /// Reads the latest verified chain head on stream `record`.
    pub fn head(&self) -> Result<CanonDigest, BusError> {
        let (_, head) = read_branches_and_head(&self.store)?;
        Ok(head)
    }

    /// Reconstructs all container entities committed in this project's Record Journal
    /// (`REQ-007`, `AC-2`, `AC-3`).
    pub fn load_containers(&self) -> Result<BTreeMap<Uuid, (String, CValue)>, BusError> {
        let rows: Vec<String> = self
            .store
            .read(|conn| {
                let mut st = conn.prepare(
                    "SELECT eb.digest FROM entries e JOIN entry_blobs eb ON eb.entry_hash = e.hash \
                     WHERE e.stream = ?1 AND e.kind = 'command' AND eb.role = 'payload' ORDER BY e.seq ASC",
                )?;
                let iter = st.query_map([RECORD_STREAM], |r| r.get::<_, String>(0))?;
                let mut out = Vec::new();
                for row in iter {
                    out.push(row?);
                }
                Ok(out)
            })
            .map_err(txn_error_to_bus)?;

        let mut entities: BTreeMap<Uuid, (String, CValue)> = BTreeMap::new();
        for dig_s in rows {
            let Some(dig) = parse_digest(&dig_s) else { continue };
            let bytes = self
                .store
                .blobs()
                .read_object(&store_digest(dig), MAX_PAYLOAD_BYTES)
                .map_err(|e| BusError::Internal(InternalReason::Storage, d(e)))?;
            let val = parse_with_limits(&bytes, MAX_PAYLOAD_BYTES as usize, MAX_DEPTH)
                .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))?;
            if let CValue::Obj(o) = val {
                if let Some(CValue::Arr(evs)) = o.get("events") {
                    for ev in evs {
                        if let CValue::Obj(eo) = ev {
                            if eo.get("type") == Some(&text("ContainerCreated")) {
                                if let Some(body @ CValue::Obj(bo)) = eo.get("body") {
                                    if let (Some(CValue::Str(id_s)), Some(CValue::Str(kind_s))) =
                                        (bo.get("id"), bo.get("kind"))
                                    {
                                        if let Ok(uid) = Uuid::parse(id_s) {
                                            entities.insert(uid, (kind_s.clone(), body.clone()));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(entities)
    }

    /// Commits a container create command (`create-part`, `create-revision`, `create-plan`, `create-run`)
    /// onto this session's journal, enforcing `REQ-012` (read-only refusal) and preserving stable
    /// entity IDs (`AC-2`, `AC-3`, `AC-8`).
    pub fn commit_container(
        &self,
        kind: ContainerKind,
        principal: &Principal,
        params: &CValue,
        source: &mut dyn ObservationSource,
    ) -> Result<(Uuid, CanonDigest), BusError> {
        self.require_writable()?;
        let _guard = self
            .commit_lock
            .lock()
            .map_err(|_| BusError::Internal(InternalReason::InvariantViolated, d("commit lock poisoned")))?;
        let existing = self.load_containers()?;
        // Given back before the append, which takes the store's append path itself.
        let tail = Journal::on_store_with_clock(&self.store, RECORD_STREAM, Arc::clone(&self.clock))
            .and_then(|jr| jr.tail())
            .map_err(journal_error_to_bus)?;
        let expected_prev = tail.map(|t| t.hash).unwrap_or(GENESIS_PREV);

        let mut indexed: BTreeMap<Uuid, (EntityId, String, CValue)> = BTreeMap::new();
        for (uid, (k, body)) in existing {
            let eid = EntityId::new(&uid.to_string())?;
            indexed.insert(uid, (eid, k, body));
        }
        let view = ContainerMapView { entities: &indexed, head: expected_prev };
        let who = created_by(principal).map_err(|e| crate::to_bus_error(&e))?;
        let c = fid_project::container::create(kind, &BusView(&view), params, &who, self.identity.namespace(), source)
            .map_err(|e| crate::to_bus_error(&e))?;
        let ev: Event = created_event(&c)?;
        let ev_env = event_envelope(ev.type_id().as_str(), ev.body().clone());
        let body_bytes =
            to_canonical_bytes(ev.body()).map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;
        let out_digest = fid_canon::digest_bytes(&body_bytes);
        let draft = EntryDraft {
            stream: RECORD_STREAM.to_owned(),
            branch: self.branch.clone(),
            logical_parent: branch_parent(&self.store, &self.branch)?,
            time: make_time(&*self.clock, 0),
            principal: to_journal_principal(principal),
            ai_assistance: AiAssistance::None,
            manifests: self.manifests,
            reason: None,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body: DraftBody::Command(CommandDraft {
                id: kind.command().to_owned(),
                major: 1,
                class: SideEffect::W2,
                determinism: Determinism::D0,
                seed: 0,
                args: params.clone(),
                events: vec![ev_env],
                inputs: Vec::new(),
                consumed_r1: Vec::new(),
                outputs: vec![OutputDigest { entity: Some(c.id().to_string()), digest: out_digest }],
                algorithms: Vec::new(),
                event_sources: Vec::new(),
                replay: None,
            }),
        };
        let mut req = AppendRequest::new(draft);
        req.expected_prev = Some(expected_prev);
        let h = self.append(req).map_err(journal_error_to_bus)?;
        Ok((c.id(), h))
    }

    /// Reads the latest `close` checkpoint stored in this project (for `AC-2` verification).
    pub fn latest_close_checkpoint(&self) -> Result<Option<Checkpoint>, BusError> {
        let rows: Vec<Vec<u8>> = self
            .store
            .read(|conn| {
                let mut st = conn.prepare("SELECT body FROM checkpoints WHERE stream = ?1 ORDER BY id DESC")?;
                let iter = st.query_map([RECORD_STREAM], |r| r.get::<_, Vec<u8>>(0))?;
                let mut out = Vec::new();
                for r in iter {
                    out.push(r?);
                }
                Ok(out)
            })
            .map_err(txn_error_to_bus)?;
        for body in rows {
            let cp = Checkpoint::from_bytes(&body)
                .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))?;
            if cp.reason == CheckpointReason::Close {
                return Ok(Some(cp));
            }
        }
        Ok(None)
    }
}

struct ContainerMapView<'a> {
    entities: &'a BTreeMap<Uuid, (EntityId, String, CValue)>,
    head: CanonDigest,
}

impl StateView for ContainerMapView<'_> {
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        let uid = Uuid::parse(id.as_str()).ok()?;
        let (eid, kind, body) = self.entities.get(&uid)?;
        Some(EntityRef { id: eid, kind: kind.as_str(), body })
    }

    fn head(&self) -> CanonDigest {
        self.head
    }

    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

// ------------------------------------------------------------------ the five lifecycle operations

fn req_str_param<'a>(params: &'a CValue, key: &str) -> Result<&'a str, BusError> {
    match params {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => Ok(s.as_str()),
            _ => Err(BusError::Validation(ValidationReason::Schema, d(format!("missing or invalid string {key:?}")))),
        },
        _ => Err(BusError::Validation(ValidationReason::Schema, d("params must be an object"))),
    }
}

fn opt_str_param<'a>(params: &'a CValue, key: &str) -> Result<Option<&'a str>, BusError> {
    match params {
        CValue::Obj(o) => match o.get(key) {
            None | Some(CValue::Null) => Ok(None),
            Some(CValue::Str(s)) => Ok(Some(s.as_str())),
            _ => Err(BusError::Validation(ValidationReason::Schema, d(format!("invalid string {key:?}")))),
        },
        _ => Err(BusError::Validation(ValidationReason::Schema, d("params must be an object"))),
    }
}

/// Runs `project.create_project@1` (`REQ-001`, `REQ-008`, `REQ-011`, `AC-1`) and opens what it made.
pub fn create_project(
    principal: &Principal,
    roots: &Roots,
    recent: &mut RecentProjects,
    params: &CValue,
    source: &mut dyn ObservationSource,
    clock: Arc<dyn Clock>,
    manifests: Manifests,
) -> Result<(ProjectSession, CreateResult), BusError> {
    let by = Program { manifests, profile: None };
    let (made, published) = make_project(principal, roots, recent, params, source, Arc::clone(&clock), by)?;
    let store = published.open().map_err(txn_error_to_bus)?;
    let identity = read_store_identity(&store)?;
    let session = ProjectSession {
        store,
        identity,
        label: made.label.clone(),
        handle: made.handle.clone(),
        read_only: false,
        branch: MAIN.to_owned(),
        commit_lock: Mutex::new(()),
        clock,
        manifests,
        opening: Mutex::new(None),
    };
    Ok((session, made))
}

/// What the entries that make a project say of the program that writes them.
#[derive(Debug, Clone, Copy)]
pub struct Program {
    pub manifests: Manifests,
    /// The profile that governs the session, if the program knows one (CORE.JRN.ENTRY REQ-020).
    pub profile: Option<CanonDigest>,
}

/// The work of `project.create_project@1`. The project appears at its target with both its first
/// entries or not at all ([`Store::create_into`]). If this fails, it did not appear, or the error
/// says that it could not be taken back.
pub fn make_project(
    principal: &Principal,
    roots: &Roots,
    recent: &mut RecentProjects,
    params: &CValue,
    source: &mut dyn ObservationSource,
    clock: Arc<dyn Clock>,
    by: Program,
) -> Result<(CreateResult, Published), BusError> {
    let Program { manifests, profile } = by;
    let target_handle = req_str_param(params, "target")?;
    let label = req_str_param(params, "label")?;
    validate_label(label)?;

    let def = create_project_def().map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))?;
    let target = resolve_folder(principal, &def, "target", target_handle, roots)?.into_copy_target()?;

    let project_id = draw_uuid_v7(source)?;
    let namespace = draw_uuid_v4(source)?;
    let record = IdentityRecord::create(project_id, namespace)
        .map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;
    let record_bytes = record.to_bytes();
    let record_digest = record.digest();

    let j_prin = to_journal_principal(principal);
    let (s_salts, g_salts) = draw_shared_salts(j_prin.on_behalf_of.is_some())?;
    let sess_id = draw_uuid_v7(source)?.to_string();

    let first_entries = |store: &Store| -> Result<CanonDigest, BusError> {
        store
            .blobs()
            .put_bytes(&record_bytes, PutOpts::default())
            .map_err(|e| BusError::Internal(InternalReason::Storage, d(e)))?;
        let jr =
            Journal::on_store_with_clock(store, RECORD_STREAM, Arc::clone(&clock)).map_err(journal_error_to_bus)?;
        let s_draft = session_start(
            RECORD_STREAM,
            MAIN,
            make_time(&*clock, 0),
            j_prin.clone(),
            AiAssistance::None,
            manifests,
            SessionInfo {
                session_id: sess_id,
                app_version: env!("CARGO_PKG_VERSION").to_owned(),
                profile_digest: profile,
            },
        );
        let mut s_req = AppendRequest::new(s_draft);
        s_req.expected_prev = Some(GENESIS_PREV);
        s_req.salts = Some(s_salts);
        let s_hash = jr.append(s_req).map_err(journal_error_to_bus)?;

        let g_args = obj([("label", text(label)), ("target", text(&fid_types::kept_path(target_handle)))]);
        let g_draft = EntryDraft {
            stream: RECORD_STREAM.to_owned(),
            branch: MAIN.to_owned(),
            logical_parent: None,
            time: make_time(&*clock, 1),
            principal: j_prin,
            ai_assistance: AiAssistance::None,
            manifests,
            reason: None,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body: DraftBody::Command(CommandDraft {
                id: CREATE_PROJECT.to_owned(),
                major: 1,
                class: SideEffect::W2,
                determinism: Determinism::D0,
                seed: 0,
                args: g_args,
                events: vec![event_envelope(PROJECT_IDENTIFIED, record.to_value())],
                inputs: Vec::new(),
                consumed_r1: Vec::new(),
                outputs: vec![OutputDigest { entity: Some(project_id.to_string()), digest: record_digest }],
                algorithms: Vec::new(),
                event_sources: Vec::new(),
                replay: None,
            }),
        };
        let mut g_req = AppendRequest::new(g_draft);
        g_req.blobs = vec![record_digest];
        g_req.expected_prev = Some(s_hash);
        g_req.salts = Some(g_salts);
        let head = jr.append(g_req).map_err(journal_error_to_bus)?;
        read_store_identity(store)?;
        Ok(head)
    };
    let mut done: Option<Result<CanonDigest, BusError>> = None;
    let published = Store::create_into(&target, |store| {
        let entries = first_entries(store);
        let failed = entries.is_err();
        done = Some(entries);
        if failed {
            return Err(TxnError::Io(std::io::Error::other("the first entries were not written")));
        }
        Ok(())
    });
    let (head, published) = match (done, published) {
        // The cause, not what the store makes of it.
        (Some(Err(e)), _) => return Err(e),
        (_, Err(e)) => return Err(txn_error_to_bus(e)),
        (Some(Ok(head)), Ok(published)) => (head, published),
        (None, Ok(_)) => {
            return Err(BusError::Internal(InternalReason::InvariantViolated, d("a project without entries")))
        }
    };
    recent.record(target_handle, project_id, label, format_utc_rfc3339(clock.now().as_secs()));
    let made = CreateResult {
        project: project_id,
        namespace,
        head,
        label: label.to_owned(),
        handle: target_handle.to_owned(),
    };
    Ok((made, published))
}

/// Runs `project.open_project@1` (`REQ-002`, `REQ-012`, `AC-2`, `AC-8`).
pub fn open_project(
    principal: &Principal,
    roots: &Roots,
    recent: &mut RecentProjects,
    params: &CValue,
    source: &mut dyn ObservationSource,
    clock: Arc<dyn Clock>,
    manifests: Manifests,
) -> Result<(ProjectSession, OpenResult), BusError> {
    let source_handle = req_str_param(params, "source")?;
    let def = open_project_def().map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))?;
    let ft = resolve_folder(principal, &def, "source", source_handle, roots)?;
    let folder = ft.open_project()?;
    let read_only = folder.is_read_only();

    let mode = if read_only { OpenMode::Read } else { OpenMode::Write };
    let store = Store::open_at(&folder, mode).map_err(txn_error_to_bus)?;

    // Fail closed on any corrupt chain or forged identity before accepting the session.
    verify_store(&store, RECORD_STREAM, &VerifyOptions::default())
        .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))?;
    let identity = read_store_identity(&store)?;
    let label = read_project_label(&store);

    // Written with the first entry: opening alone changes nothing (REQ-002).
    let opening = if read_only {
        None
    } else {
        let sess_id = draw_uuid_v7(source)?.to_string();
        Some(session_start(
            RECORD_STREAM,
            MAIN,
            make_time(&*clock, 0),
            // The program, not whoever opens it (D-077, 3).
            PrincipalDraft { kind: fid_types::PrincipalKind::System, identity: text("fid"), on_behalf_of: None },
            AiAssistance::None,
            manifests,
            SessionInfo {
                session_id: sess_id,
                app_version: env!("CARGO_PKG_VERSION").to_owned(),
                profile_digest: None,
            },
        ))
    };

    let (branches, head) = read_branches_and_head(&store)?;
    recent.record(source_handle, identity.project(), &label, format_utc_rfc3339(clock.now().as_secs()));

    let res = OpenResult {
        project: identity.project(),
        namespace: identity.namespace(),
        branches,
        head,
        label: label.clone(),
        handle: source_handle.to_owned(),
        read_only,
    };
    let session = ProjectSession {
        store,
        identity,
        label,
        handle: source_handle.to_owned(),
        read_only,
        branch: MAIN.to_owned(),
        commit_lock: Mutex::new(()),
        clock,
        manifests,
        opening: Mutex::new(opening),
    };
    Ok((session, res))
}

/// Runs `project.close_project@1` (`REQ-003`, `REQ-012`, `AC-2`): writes a `close` checkpoint
/// (skipped on read-only sessions, and if the newest entry has one) and drops the store to release the OS
/// lock.
pub fn close_project(session: ProjectSession) -> Result<CloseResult, BusError> {
    let sealed = match session.read_only {
        true => None,
        false => Journal::on_store_with_clock(&session.store, RECORD_STREAM, Arc::clone(&session.clock))
            .and_then(|jr| jr.sealed(CheckpointReason::Close))
            .map_err(journal_error_to_bus)?,
    };
    let checkpoint = if session.read_only || sealed.is_some() {
        sealed
    } else {
        let tail_row: Option<(i64, String)> = session
            .store
            .read(|conn| {
                let mut st =
                    conn.prepare("SELECT seq, hash FROM entries WHERE stream = ?1 ORDER BY seq DESC LIMIT 1")?;
                let mut rows = st.query_map([RECORD_STREAM], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
                rows.next().transpose()
            })
            .map_err(txn_error_to_bus)?;
        let Some((seq_i, hash_s)) = tail_row else {
            return Err(BusError::Internal(InternalReason::InvariantViolated, d("cannot checkpoint empty journal")));
        };
        let seq = u64::try_from(seq_i)
            .map_err(|_| BusError::Internal(InternalReason::InvariantViolated, d("negative sequence")))?;
        let head = parse_digest(&hash_s)
            .ok_or_else(|| BusError::Internal(InternalReason::InvariantViolated, d("invalid tail hash")))?;
        let count_i: i64 = session
            .store
            .read(|conn| {
                conn.query_row("SELECT count(*) FROM entries WHERE stream = ?1", [RECORD_STREAM], |r| r.get(0))
            })
            .map_err(txn_error_to_bus)?;
        let count = u64::try_from(count_i)
            .map_err(|_| BusError::Internal(InternalReason::InvariantViolated, d("negative count")))?;
        let cp = Checkpoint {
            format: CheckpointFormat::LinearV1,
            stream: RECORD_STREAM.to_owned(),
            seq,
            head,
            count,
            ledger: None,
            reason: CheckpointReason::Close,
            time: format_utc_rfc3339(session.clock.now().as_secs()),
        };
        let body = cp.canonical_bytes().map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;
        let mut txn = session.store.transaction();
        txn.insert(
            "checkpoints",
            &[
                ("stream", Value::Text(RECORD_STREAM.to_owned())),
                ("entry_hash", Value::Text(head.to_string())),
                ("body", Value::Blob(body)),
            ],
        );
        txn.commit().map_err(txn_error_to_bus)?;
        Some(cp)
    };
    drop(session);
    Ok(CloseResult { checkpoint })
}

/// Runs `project.save_project_as@1` (`REQ-004`, `REQ-005`, `REQ-008`..`REQ-011`, `AC-3`, `AC-4`, `AC-6`, `AC-7`).
pub fn save_project_as(
    session: &ProjectSession,
    principal: &Principal,
    roots: &Roots,
    recent: &mut RecentProjects,
    params: &CValue,
    source: &mut dyn ObservationSource,
) -> Result<SaveAsResult, BusError> {
    save_project_as_with_hook(session, principal, roots, recent, params, source, None)
}

/// [`save_project_as`] with an optional hook executed between copy finalisation and the
/// source compare-and-swap publish step, enabling deterministic testing of `conflict/head_moved`
/// (`REQ-011`, `AC-7`).
pub fn save_project_as_with_hook(
    session: &ProjectSession,
    principal: &Principal,
    roots: &Roots,
    recent: &mut RecentProjects,
    params: &CValue,
    source: &mut dyn ObservationSource,
    before_publish: Option<&dyn Fn(&ProjectSession)>,
) -> Result<SaveAsResult, BusError> {
    session.require_writable()?;
    let append = |req: AppendRequest| session.append(req);
    let open = SaveSource {
        store: &session.store,
        blobs: session.store.blobs(),
        append: &append,
        lock: Some(&session.commit_lock),
        // The journal refuses every later append itself, and nothing else is remembered here.
        unknown: &|| {},
        branch: &session.branch,
        clock: Arc::clone(&session.clock),
        manifests: session.manifests,
        profile: None,
    };
    let hook = || {
        if let Some(hook) = before_publish {
            hook(session);
        }
    };
    save_open_project_as(&open, principal, roots, recent, params, source, &hook)
}

/// The open, writable project that [`save_open_project_as`] copies, whoever holds it: a
/// [`ProjectSession`], or the bus of a host, whose journal owns the store and the lock.
pub struct SaveSource<'a> {
    /// The project's store; it is only read, so a read-only one of the same folder will do.
    pub store: &'a Store,
    /// The project's objects, for the record of the source's entry.
    pub blobs: &'a BlobStore,
    /// Appends to the project's Record Journal.
    pub append: &'a dyn Fn(AppendRequest) -> Result<CanonDigest, JournalError>,
    /// The commit lock taken around the publish step. `None` if the caller holds it throughout.
    pub lock: Option<&'a Mutex<()>>,
    /// Called if appending failed in a way that leaves open whether the entry is in the journal: the
    /// caller must not go on with what it knows of the project.
    pub unknown: &'a dyn Fn(),
    /// The branch of the call; only `main` is accepted.
    pub branch: &'a str,
    pub clock: Arc<dyn Clock>,
    pub manifests: Manifests,
    /// The profile that the session of the copy names, if the program knows one.
    pub profile: Option<CanonDigest>,
}

/// [`save_project_as`] for a project that a [`SaveSource`] describes. `before_publish` runs between
/// the finished copy and the compare-and-swap.
pub fn save_open_project_as(
    session: &SaveSource<'_>,
    principal: &Principal,
    roots: &Roots,
    recent: &mut RecentProjects,
    params: &CValue,
    source: &mut dyn ObservationSource,
    before_publish: &dyn Fn(),
) -> Result<SaveAsResult, BusError> {
    // Review of #414: refuse save-as off branch `main` before anything is copied or written.
    if session.branch != MAIN {
        return Err(BusError::Policy(
            PolicyReason::BadRoot,
            d("project.save_project_as@1 is only allowed on branch main"),
        ));
    }

    let target_handle = req_str_param(params, "target")?;
    let label_override = opt_str_param(params, "label")?;
    if let Some(lbl) = label_override {
        validate_label(lbl)?;
    }

    let def = save_project_as_def().map_err(|e| BusError::Internal(InternalReason::InvariantViolated, d(e)))?;
    let ft = resolve_folder(principal, &def, "target", target_handle, roots)?;
    let copy_target = ft.into_copy_target()?;

    // Step 1 (Precommit): read source identity and source head H0.
    let identity = read_store_identity(session.store)?;
    let source_project = identity.project();
    let namespace = identity.namespace();
    let (_, h0) = read_branches_and_head(session.store)?;

    let mut copy_id = draw_uuid_v7(source)?;
    if copy_id == source_project {
        copy_id = draw_uuid_v7(source)?;
    }
    let copy_record = IdentityRecord::copy(copy_id, namespace, SourceRef { project: source_project, head: h0 })
        .map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;
    let saved_as_record = SavedAsRecord::new(source_project, copy_id, h0)
        .map_err(|e| BusError::Internal(InternalReason::HandlerFailed, d(e)))?;

    let j_prin = to_journal_principal(principal);
    let (s_salts, g_salts) = draw_shared_salts(j_prin.on_behalf_of.is_some())?;
    let copy_sess_id = draw_uuid_v7(source)?.to_string();

    let mut args_map = BTreeMap::new();
    args_map.insert("target".to_owned(), text(&fid_types::kept_path(target_handle)));
    if let Some(lbl) = label_override {
        args_map.insert("label".to_owned(), text(lbl));
    }
    let cmd_args = CValue::Obj(args_map);

    let clock = Arc::clone(&session.clock);
    let manifests = session.manifests;
    let bus_err: Mutex<Option<BusError>> = Mutex::new(None);
    let appended: Mutex<Option<CanonDigest>> = Mutex::new(None);

    let copy_res = session.store.copy_into(
        &copy_target,
        // Step 2: finish callback on the temporary copy store (appends S and G with source.head = H0).
        |copy_store| {
            let jr = Journal::on_store_with_clock(copy_store, RECORD_STREAM, Arc::clone(&clock))
                .map_err(|e| TxnError::Store(StoreError::Io(std::io::Error::other(e.to_string()))))?;
            let snap_tail = jr
                .tail()
                .map_err(|e| TxnError::Store(StoreError::Io(std::io::Error::other(e.to_string()))))?
                .map(|t| t.hash)
                .unwrap_or(GENESIS_PREV);
            if snap_tail != h0 {
                if let Ok(mut slot) = bus_err.lock() {
                    *slot = Some(BusError::Conflict(ConflictReason::HeadMoved, d("source head moved during snapshot")));
                }
                return Err(TxnError::Store(StoreError::Io(std::io::Error::other("head_moved"))));
            }
            let copy_rec_bytes = copy_record.to_bytes();
            let copy_rec_digest = copy_record.digest();
            copy_store
                .blobs()
                .put_bytes(&copy_rec_bytes, PutOpts::default())
                .map_err(|e| TxnError::Store(StoreError::Io(std::io::Error::other(e.to_string()))))?;

            let s_draft = session_start(
                RECORD_STREAM,
                MAIN,
                make_time(&*clock, 1),
                j_prin.clone(),
                AiAssistance::None,
                manifests,
                SessionInfo {
                    session_id: copy_sess_id.clone(),
                    app_version: env!("CARGO_PKG_VERSION").to_owned(),
                    profile_digest: session.profile,
                },
            );
            let mut s_req = AppendRequest::new(s_draft);
            s_req.expected_prev = Some(h0);
            s_req.salts = Some(s_salts.clone());
            let s_hash =
                jr.append(s_req).map_err(|e| TxnError::Store(StoreError::Io(std::io::Error::other(e.to_string()))))?;

            let g_draft = EntryDraft {
                stream: RECORD_STREAM.to_owned(),
                branch: MAIN.to_owned(),
                logical_parent: Some(s_hash),
                time: make_time(&*clock, 2),
                principal: j_prin.clone(),
                ai_assistance: AiAssistance::None,
                manifests,
                reason: None,
                human_assertion: None,
                agent_coedited: false,
                promoted: None,
                body: DraftBody::Command(CommandDraft {
                    id: SAVE_PROJECT_AS.to_owned(),
                    major: 1,
                    class: SideEffect::W1,
                    determinism: Determinism::D0,
                    seed: 0,
                    args: cmd_args.clone(),
                    events: vec![event_envelope(PROJECT_COPIED_FROM, copy_record.to_value())],
                    inputs: Vec::new(),
                    consumed_r1: Vec::new(),
                    outputs: vec![OutputDigest { entity: Some(copy_id.to_string()), digest: copy_rec_digest }],
                    algorithms: Vec::new(),
                    event_sources: Vec::new(),
                    replay: None,
                }),
            };
            let mut g_req = AppendRequest::new(g_draft);
            g_req.blobs = vec![copy_rec_digest];
            g_req.expected_prev = Some(s_hash);
            g_req.salts = Some(g_salts.clone());
            jr.append(g_req).map_err(|e| TxnError::Store(StoreError::Io(std::io::Error::other(e.to_string()))))?;
            Ok(())
        },
        // Steps 3-5: lock source, CAS check H == H0, atomic no-replace rename, append source ProjectSavedAs.
        |rename_fn| {
            before_publish();
            let _lock = session
                .lock
                .map(Mutex::lock)
                .transpose()
                .map_err(|_| TxnError::Store(StoreError::Io(std::io::Error::other("commit lock poisoned"))))?;
            let (_, cur_head) = read_branches_and_head(session.store)
                .map_err(|e| TxnError::Store(StoreError::Io(std::io::Error::other(e.to_string()))))?;
            if cur_head != h0 {
                if let Ok(mut slot) = bus_err.lock() {
                    *slot = Some(BusError::Conflict(ConflictReason::HeadMoved, d("source head moved before publish")));
                }
                return Err(TxnError::Store(StoreError::Io(std::io::Error::other("head_moved"))));
            }

            // Step 4: atomic no-replace rename.
            if let Err(se) = rename_fn() {
                if let Ok(mut slot) = bus_err.lock() {
                    *slot = Some(store_error_to_bus(se));
                }
                return Err(TxnError::Store(StoreError::Io(std::io::Error::other("rename_failed"))));
            }

            // Step 5: append source ProjectSavedAs decided against H0.
            let append_source = || -> Result<(), BusError> {
                let sa_bytes = saved_as_record.to_bytes();
                let sa_digest = saved_as_record.digest();
                session
                    .blobs
                    .put_bytes(&sa_bytes, PutOpts::default())
                    .map_err(|e| BusError::Internal(InternalReason::Storage, d(e)))?;
                let sa_draft = EntryDraft {
                    stream: RECORD_STREAM.to_owned(),
                    branch: MAIN.to_owned(),
                    logical_parent: branch_parent(session.store, MAIN)?,
                    time: make_time(&*clock, 3),
                    principal: j_prin.clone(),
                    ai_assistance: AiAssistance::None,
                    manifests,
                    reason: None,
                    human_assertion: None,
                    agent_coedited: false,
                    promoted: None,
                    body: DraftBody::Command(CommandDraft {
                        id: SAVE_PROJECT_AS.to_owned(),
                        major: 1,
                        class: SideEffect::W1,
                        determinism: Determinism::D0,
                        seed: 0,
                        args: cmd_args.clone(),
                        events: vec![event_envelope(PROJECT_SAVED_AS, saved_as_record.to_value())],
                        inputs: Vec::new(),
                        consumed_r1: Vec::new(),
                        outputs: vec![OutputDigest { entity: Some(source_project.to_string()), digest: sa_digest }],
                        algorithms: Vec::new(),
                        event_sources: Vec::new(),
                        replay: None,
                    }),
                };
                let mut sa_req = AppendRequest::new(sa_draft);
                sa_req.blobs = vec![sa_digest];
                sa_req.expected_prev = Some(h0);
                match (session.append)(sa_req) {
                    Ok(hash) => {
                        if let Ok(mut slot) = appended.lock() {
                            *slot = Some(hash);
                        }
                        Ok(())
                    }
                    // The entry may be in the source's journal, and then it names the copy: keep it.
                    Err(e) if append_outcome(&e) == AppendOutcome::Unknown => {
                        (session.unknown)();
                        if let Ok(mut slot) = bus_err.lock() {
                            *slot = Some(BusError::Internal(
                                InternalReason::Storage,
                                d(format!(
                                    "the copy {target_handle} is complete and was kept, but it is not known \
                                     whether the source recorded it ({e}); open the source again and look \
                                     for project.save_project_as in its journal"
                                )),
                            ));
                        }
                        Ok(())
                    }
                    Err(e) => Err(journal_error_to_bus(e)),
                }
            };

            // Nothing was appended, so the store takes the copy back.
            append_source().map_err(|err| {
                if let Ok(mut slot) = bus_err.lock() {
                    *slot = Some(err);
                }
                TxnError::Store(StoreError::Io(std::io::Error::other("source_append_failed")))
            })
        },
    );

    let published = copy_res.as_ref().ok().cloned();
    let entry = appended.into_inner().ok().flatten();
    let refused = bus_err.into_inner().ok().flatten();
    let entry = match (entry, refused, copy_res) {
        // With its entry in the source the save-as is done, whatever came after it.
        (Some(entry), _, _) => entry,
        // It failed with the copy in place, and the store could not take it back: say both.
        (None, refused, Err(te @ TxnError::Store(StoreError::CopyRemains(_)))) => {
            let cause = refused.map(|e| format!("{}; ", e.detail().as_untrusted_str())).unwrap_or_default();
            let m = format!(
                "{cause}{te}. {target_handle} is a complete copy that this project does not list; delete the \
                 folder before you save under that name again"
            );
            return Err(BusError::Internal(InternalReason::Storage, d(m)));
        }
        (None, Some(e), _) => return Err(e),
        (None, None, Err(te)) => return Err(txn_error_to_bus(te)),
        (None, None, Ok(_)) => {
            return Err(BusError::Internal(InternalReason::InvariantViolated, d("save-as left no source entry")))
        }
    };
    let copy_label = label_override.map_or_else(|| read_project_label(session.store), str::to_owned);
    recent.record(target_handle, copy_id, &copy_label, format_utc_rfc3339(session.clock.now().as_secs()));

    Ok(SaveAsResult {
        project: copy_id,
        namespace,
        source_project,
        source_head: h0,
        entry,
        target_handle: target_handle.to_owned(),
        whole_paths: None,
        label: copy_label,
        published,
    })
}
