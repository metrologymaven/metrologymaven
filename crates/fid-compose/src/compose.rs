//! Composing the project bus and the no-project bus (REQ-AUTO.SURF.COMPOSE-002, -003, -005,
//! -006, -012, -014).
//!
//! A [`Composition`] holds the command table of the manifest in force, its definitions, the
//! handler sources and the unwired list. From it:
//!
//! - [`Composition::no_project_bus`] builds the bus of a process with no project open: the
//!   handlers the sources register without a project, a [`NoProject`] stub for every other
//!   major, a Record Journal that refuses every append with `precondition/false` and detail
//!   `no project open`, and no upgrade journal, so nothing commits and no upgrade is recorded;
//! - [`Composition::compose_project`] builds the bus of one [`OpenedProject`]: every handler the
//!   sources register for it, an [`Unwired`] stub for every [`crate::UNWIRED`] major, the
//!   project's Record Journal and, for a writable project, its upgrade journal on the working
//!   branch.
//!
//! **Project state.** The state view of a call holds the containers, the element tree (groups,
//! stages, point sets and fitted features) with the values of its elements, each committed on the working branch, and
//! the branch head read from the journal. They are replayed
//! from the journal when the project is opened, then kept current by a commit hook, in both cases
//! through the rules of `fid_project::Tree`. What is not applied yet is refused, at open and at
//! commit, because a view without it would give wrong answers: the plain events of elements
//! ([`UNFOLDED_EVENTS`]; only the events of a point set and of a fitted feature are), tags, and a branch whose head was moved by an
//! undo. A commit that changes project state on another branch is refused too. No wired handler
//! emits any of it.
//!
//! Determinism N (clock, OS randomness, locks); a composition from the same workspace and
//! project is deterministic in content.

use crate::ledger::Ledger;
use crate::lifecycle::{LifeParts, Open};
use crate::pins::Pins;
use crate::reads::Commands;
use crate::session::{Opening, UpgradeAppend};
use crate::sources::{
    coverage, unwired_list, FreeParts, HandlerSource, NoProject, ProjectParts, Unwired, HANDLER_SOURCES,
    NO_PROJECT_OPEN,
};
use fid_bus::error::{BusError, ConflictReason, Detail, InternalReason, PreconditionReason};
use fid_bus::handler::{EntityId, EntityRef, Event, EventOrigin, HandlerCtx, HandlerSet, SettingKey, StateView};
use fid_bus::pipeline::{
    journal_error, AppendFailure, AppendOutcome, Bus, BusEnv, BusParts, CommitHook, CommitRecord, DecisionState,
    OutputSource, RecordJournal, SessionStart, StagedFold, Watch,
};
use fid_bus::policy::fs::ReadGuard;
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{CallParts, JournalId, LocalBus, UpgradeJournal};
use fid_bus::principal::{Channel, Principal, UpgradeClock, UpgradeContext};
use fid_bus::route::{branch_session_id, BranchHook, BranchState, SessionRouter};
use fid_bus::validate::{CommandTable, NoRoots};
use fid_bus_api::BusCall;
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue, Digest, MAX_DEPTH};
use fid_fit_cmd::{select::SELECT as POINTS_SELECTED, FEATURE_FITTED, FEATURE_VALUE_KIND};
use fid_geo_cmd::document;
use fid_geo_cmd::geometry::bus::{is_geometry_event, GeometryHost, GeometryState};
use fid_geo_cmd::given::{self, POINT_SET_CREATED, POINT_SET_VALUE_KIND};
use fid_journal::branch::BranchName;
use fid_journal::branch::Branches;
use fid_journal::diff::{diff_store, BranchDiff, DiffError, DiffOptions};
use fid_journal::promote::{Mode, PromoEvent, BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED};
use fid_journal::stream::{format_utc, ActivityLog, ActivityLogConfig, Streams};
use fid_journal::undo::{head_path, undo_store, UndoError, UndoTree, HEAD_MOVED};
use fid_journal::verify::loss::{lost_end, LostEnd};
use fid_journal::verify::{
    first_failure, list_store, verify_whole_store, ListPage, ListQuery, ReadError, VerifyOptions, VerifyReport,
};
use fid_journal::{
    parse_digest, replay_branches_store, AppendRequest, EntryHash, EntryTime, HeaderBody, Journal, Manifests,
    OutputDigest, GENESIS_PREV,
};
use fid_journal_cmd::{undo_bus_error, BranchSource, DiffSource, HistorySource, UndoSource};
use fid_project::id::{uuid_v7, ObservationSource, SystemSource};
use fid_project::lifecycle::PROJECT_IDENTIFIED;
use fid_project::meta::MetaEvent;
use fid_project::{
    ElementTypeRegistry, Tree, TreeEvent, Uuid, ACTIVE_STAGE_SET, CONTAINER_CREATED, ELEMENTS_DELETED, ELEMENTS_MOVED,
    ELEMENT_CREATED, ELEMENT_SLOT_SET, GROUP_CREATED, METADATA_SET, RENAMED, STAGES_REORDERED, STAGE_ADDED,
    STAGE_REMOVED, TAGS_SET, VISIBILITY_SET,
};
use fid_project_cmd::tree::TreeState;
use fid_project_cmd::SharedSource;
use fid_registry::manifest::ManifestInForce;
use fid_registry::{Catalogue, CommandDef, FsEffect, PredContext, Undo};
use fid_run::bus::RUN_STAGE_OPENED;
use fid_store::{OpenMode, ProjectLocation, Store, StoreWarning};
use fid_types::{CommandId, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) mod damaged;
mod proof;
mod replay;
mod worker;
pub use worker::{replay_worker, REPLAY_WORKER};

/// The Record Journal stream every bus commits to.
pub const RECORD_STREAM: &str = "record";
/// The working branch of every session composed here.
pub const WORKING_BRANCH: &str = "main";
/// Largest entry payload read while folding a project.
const MAX_PAYLOAD_BYTES: u64 = 16 * 1024 * 1024;

/// Domain events folded on the active head, including a restored or reopened revision.
const PROJECT_OPERATIONS: &[&str] = &[
    "BatchResumed",
    "BatchRunRecorded",
    "BatchStarted",
    "MetadataSet",
    "OperatorAnswered",
    "ProjectOperation",
    "decide.adopt_rule@1",
    "decide.bind_rule@1",
    "decide.change_rule@1",
    "decide.set_default_rule@1",
    "export.mesh_3mf@1",
    "rdl.freeze_release@1",
    "report.add_block@1",
    "report.add_page@1",
    "report.apply_template@1",
    "report.create_report@1",
    "report.exclude_result@1",
    // An export keeps the filled-in report, which later exports name by its digest.
    "report.export_csv@1",
    "report.export_html@1",
    "report.export_pdf@1",
    "report.export_spreadsheet@1",
    "report.include_result@1",
    "report.remove_block@1",
    "report.remove_page@1",
    "report.save_template@1",
    "unc.adopt_model@1",
    "unc.bind_instrument_model@1",
    "unc.bind_model@1",
    "unc.create_model@1",
    "unc.declare_uncertainty@1",
    "unc.derive_instrument_model@1",
    "unc.import_instrument_model@1",
    "unc.propagate_commit@1",
    "NamedViewSaved",
    "NamedViewRenamed",
    "NamedViewDeleted",
    "NamedViewRestored",
    "ViewportLayoutSet",
    "ViewportStateSet",
    "LabelAdded",
    "LabelEdited",
    "LabelRemoved",
    "LabelsLaidOut",
    "program.adopt_steps@1",
    "program.deprecate@1",
    "program.edit_delete_steps@1",
    "program.edit_extract_subroutine@1",
    "program.edit_insert_steps@1",
    "program.edit_move_steps@1",
    "program.edit_rename_variable@1",
    "program.edit_update_step@1",
    "program.edit_wrap_steps@1",
    "program.from_journal@1",
    "program.import_draft@1",
    "program.lift_parameters@1",
    "program.lift_value@1",
    "program.open_draft@1",
    "program.record_pause@1",
    "program.record_resume@1",
    "program.record_start@1",
    "program.record_stop@1",
    "program.register@1",
    "program.release@1",
    "program.unregister@1",
    "RunFinished",
    "RunInputsRecorded",
    "RunStarted",
    "script.adopt_version@1",
    "script.deprecate@1",
    "script.open_draft@1",
    "script.register@1",
    "script.release@1",
    "script.unregister@1",
    "sign.export_package@1",
];

/// Whether the project keeps an event for the commands after it: the [`PROJECT_OPERATIONS`], those of GD&T, and the
/// exports of points and meshes, which say which file holds which elements, so that an import recognises it (`role`).
fn is_operation(kind: &str) -> bool {
    PROJECT_OPERATIONS.contains(&kind) || crate::gdt::EVENTS.contains(&kind) || crate::role::EXPORTS.contains(&kind)
}

/// The events that change the element tree: its groups, its stages, the point sets and the
/// fitted features.
const TREE_EVENTS: [&str; 12] = [
    ACTIVE_STAGE_SET,
    ELEMENTS_MOVED,
    FEATURE_FITTED,
    GROUP_CREATED,
    POINT_SET_CREATED,
    POINTS_SELECTED,
    RENAMED,
    RUN_STAGE_OPENED,
    STAGES_REORDERED,
    STAGE_ADDED,
    STAGE_REMOVED,
    VISIBILITY_SET,
];

/// Whether the element tree reads events of this type: the [`TREE_EVENTS`], and those of the
/// construction commands, which have the names of their commands.
fn in_tree(kind: &str) -> bool {
    TREE_EVENTS.contains(&kind)
        || document::TREE_EVENTS.contains(&kind)
        || fid_construct_cmd::EVENTS.contains(&kind)
        || crate::interop::IMPORTS.contains(&kind)
}

/// Whether an event of this type brings a value.
fn brings_value(kind: &str) -> bool {
    [POINT_SET_CREATED, POINTS_SELECTED, FEATURE_FITTED, document::APPLY_TRANSFORM].contains(&kind)
        || fid_construct_cmd::EVENTS.contains(&kind)
        || crate::interop::IMPORTS.contains(&kind)
}

/// The events that change project state and are not applied here. A project whose working branch
/// holds one is refused at open, and so is a commit with one (module docs).
pub const UNFOLDED_EVENTS: [&str; 3] = [ELEMENT_CREATED, ELEMENT_SLOT_SET, TAGS_SET];

pub(crate) fn invariant(detail: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(detail))
}

fn storage(e: impl fmt::Display) -> BusError {
    BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string()))
}

/// Every command definition of `fid_registry_build::SOURCES`, in source order: the commands of
/// the manifest in force.
pub fn workspace_defs() -> Result<Vec<CommandDef>, BusError> {
    let mut defs = Vec::new();
    for source in &fid_registry_build::SOURCES {
        defs.extend((source.defs)().map_err(|e| invariant(&format!("{}: {e}", source.krate)))?);
    }
    Ok(defs)
}

/// The kernel manifest digest every entry records until a kernel manifest is in force: the
/// SHA-256 of the empty string (`sha256:e3b0c442...b855`), which `CORE.JRN.ENTRY` reserves as
/// "no kernel attested". Defined by `fid-journal`, whose readers take it as such.
pub use fid_journal::NO_KERNEL_MANIFEST;

// ------------------------------------------------------------------ host time and randomness

/// The process start, for monotonic readings.
fn base() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

/// The last monotonic reading handed out, so readings strictly increase across every bus and
/// clock of the process.
static LAST_MONO: AtomicU64 = AtomicU64::new(0);

/// The host time now: UTC from the system clock, a strictly increasing monotonic reading and
/// sync state `unknown` (no sync probe yet).
pub fn host_time() -> EntryTime {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let elapsed = u64::try_from(base().elapsed().as_nanos()).unwrap_or(u64::MAX);
    let mut last = LAST_MONO.load(Ordering::SeqCst);
    let mono_ns = loop {
        let next = elapsed.max(last.saturating_add(1));
        match LAST_MONO.compare_exchange_weak(last, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => break next,
            Err(actual) => last = actual,
        }
    };
    EntryTime { utc: format_utc(since), mono_ns, sync: "unknown".to_string() }
}

/// The upgrade clock of a process: [`host_time`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemUpgradeClock;

impl UpgradeClock for SystemUpgradeClock {
    fn now(&mut self) -> EntryTime {
        host_time()
    }
}

/// The host inputs of every call: [`host_time`], a seed and UUIDv7 request IDs from the OS
/// CSPRNG.
#[derive(Debug, Default)]
struct SystemEnv;

impl BusEnv for SystemEnv {
    fn now(&self) -> EntryTime {
        host_time()
    }

    fn seed(&self) -> u64 {
        // A seed is recorded in the entry, so a fallback only loses unpredictability.
        match SystemSource.random_bits(64) {
            Ok(bits) => u64::try_from(bits.value() & u128::from(u64::MAX)).unwrap_or(0),
            Err(_) => host_time().mono_ns,
        }
    }

    fn request_id(&self) -> Result<RequestId, BusError> {
        let (ms, bits) = SystemSource.draw_v7().map_err(|e| invariant(&format!("request id: {e}")))?;
        let id = uuid_v7(ms, &bits).map_err(|e| invariant(&format!("request id: {e}")))?;
        RequestId::from_uuid(id)
    }
}

// ------------------------------------------------------------------ the composition

type ScanLoader = dyn Fn(Uuid, &mut crate::scan::Inputs) -> Result<(), BusError> + Send + Sync;
type GeometryLoader = dyn Fn(Uuid, &mut GeometryState) -> Result<(), BusError> + Send + Sync;

/// The command table and handler sources every bus of a process is built from.
#[derive(Clone)]
pub struct Composition {
    scan_loader: Option<Arc<ScanLoader>>,
    geometry_loader: Option<Arc<GeometryLoader>>,
    table: Arc<CommandTable>,
    defs: BTreeMap<String, CommandDef>,
    manifests: Manifests,
    sources: Vec<HandlerSource>,
    unwired: Vec<(String, String)>,
    free: FreeParts,
    /// The program that `journal.replay_verify@1` starts as its worker.
    verifier: Option<Arc<PathBuf>>,
    /// The digest of the profile in force, if the program says which one that is.
    profile: Option<Digest>,
}

impl fmt::Debug for Composition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Composition")
            .field("manifest", &self.manifests.registry)
            .field("majors", &self.defs.len())
            .field("sources", &self.sources.len())
            .field("unwired", &self.unwired.len())
            .finish()
    }
}

/// What [`Composition::read_project`] does with a damaged project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Damage {
    Refused,
    /// It reads what is left ([`damaged::Left`]).
    LeftOut,
    /// It lets a lost end pass, and nothing else.
    EndLost,
}

impl Composition {
    /// Whether the command `id` (`name@major`) only reads. One that is not known does not count as such.
    pub(crate) fn only_reads(&self, id: &str) -> bool {
        self.defs.get(id).is_some_and(|d| matches!(d.side_effect, SideEffect::R0 | SideEffect::R1))
    }

    /// What the user has to know, of every project that this process opens.
    pub(crate) fn warnings(&self) -> &crate::lifecycle::Warnings {
        &self.free.life.warnings
    }

    /// The shipped composition: the manifest in force over `fid_registry_build::SOURCES` and
    /// its merged quantity catalogue, [`HANDLER_SOURCES`] and [`crate::UNWIRED`].
    pub fn workspace() -> Result<Composition, BusError> {
        let build = |e: fid_registry_build::BuildError| invariant(&format!("registry build: {e}"));
        let catalogue = fid_registry_build::workspace_catalogue().map_err(build)?;
        Composition::new(workspace_defs()?, catalogue, HANDLER_SOURCES.to_vec(), unwired_list())
    }

    /// A composition of `defs`, `sources` and `unwired`. The manifest in force is that of `defs`
    /// over the quantity catalogue `catalogue`: its digest is in every entry, and the registry
    /// commands show it. Tests use it with extra sources.
    pub fn new(
        defs: Vec<CommandDef>,
        catalogue: Catalogue,
        sources: Vec<HandlerSource>,
        unwired: Vec<(String, String)>,
    ) -> Result<Composition, BusError> {
        let decls: Vec<_> = defs.iter().map(fid_registry::validate::CommandDecl::from_def).collect();
        let manifest = ManifestInForce::new(&decls, catalogue.clone())
            .map_err(|e| invariant(&format!("manifest in force: {e}")))?;
        let manifest_digest = Digest(manifest.digest().to_bytes());
        let free = FreeParts {
            displays: Default::default(),
            host_inspection: false,
            inspection: Arc::default(),
            catalog_path: None,
            project_root: None,
            viewport: Arc::default(),
            roots: Arc::default(),
            commands: Arc::new(Commands::new(manifest)),
            capture_policy: crate::capture::default_policy(),
            video_encoder: None,
            live: Default::default(),
            life: LifeParts::default(),
            version: Arc::from(env!("CARGO_PKG_VERSION")),
            settings: Default::default(),
            jobs: Default::default(),
            sources: fid_types::Digest::parse(env!("FID_SOURCES")).ok(),
        };
        let table = CommandTable::build(manifest_digest, defs.clone(), catalogue, &context_types())
            .map_err(|e| invariant(&format!("command table: {e}")))?;
        let defs: BTreeMap<String, CommandDef> =
            defs.into_iter().map(|d| (format!("{}@{}", d.id, d.major), d)).collect();
        let manifests = Manifests { registry: manifest_digest, kernel: NO_KERNEL_MANIFEST, kernel_state: None };
        let path_params = |(id, def): (&String, &CommandDef)| (id.clone(), fid_bus::policy::fs::path_like_params(def));
        let life = LifeParts {
            manifests: Some(manifests),
            path_params: Arc::new(defs.iter().map(path_params).collect()),
            ..LifeParts::default()
        };
        let free = FreeParts { life, ..free };
        Ok(Composition {
            scan_loader: None,
            geometry_loader: None,
            table: Arc::new(table),
            defs,
            manifests,
            sources,
            unwired,
            free,
            verifier: None,
            profile: None,
        })
    }

    /// Every major of the manifest, as `name@major`.
    pub fn majors(&self) -> BTreeSet<String> {
        self.defs.keys().cloned().collect()
    }

    /// The definition of `id` (`name@major`).
    pub fn def(&self, id: &str) -> Option<&CommandDef> {
        self.defs.get(id)
    }

    /// The manifest digests every entry of these buses records.
    pub fn manifests(&self) -> Manifests {
        self.manifests
    }

    /// The command table.
    pub fn table(&self) -> &CommandTable {
        &self.table
    }

    /// The majors the sources register for an open project (no stubs).
    pub fn wired(&self) -> Result<BTreeSet<String>, BusError> {
        let namespace = Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0001);
        let parts = ProjectParts {
            namespace,
            project: namespace,
            revisions: None,
            scan: None,
            tree: None,
            geometry: Arc::new(GeometryState::new(namespace)),
            ids: crate::observe::source(),
            branch: WORKING_BRANCH.to_string(),
            branches: Arc::new(NoProjectJournal),
            diffs: Arc::new(NoProjectJournal),
            history: Arc::new(NoProjectJournal),
            entries: Arc::new(NoProjectJournal),
            ledger: Arc::default(),
            seen: None,
            undo: Arc::new(NoProjectJournal),
            replay: None,
            free: self.free.clone(),
        };
        let mut set = HandlerSet::new();
        for s in &self.sources {
            (s.project)(&mut set, &parts)?;
        }
        Ok(self.defs.keys().filter(|id| set.get(id).is_ok()).cloned().collect())
    }

    /// The majors the sources register without a project.
    pub fn wired_free(&self) -> Result<BTreeSet<String>, BusError> {
        let set = self.free_sources()?;
        Ok(self.defs.keys().filter(|id| set.get(id).is_ok()).cloned().collect())
    }

    /// Supply native scan inputs from the trusted project importer at open. Commands
    /// cannot choose files, replace this snapshot or inject preview data as measurements.
    pub fn with_scan_loader(
        mut self,
        load: impl Fn(Uuid, &mut crate::scan::Inputs) -> Result<(), BusError> + Send + Sync + 'static,
    ) -> Self {
        self.scan_loader = Some(Arc::new(load));
        self
    }

    /// Attach immutable imported geometry for a project namespace. Only the trusted host
    /// supplies this data. Calls cannot choose a file or replace the project's base state.
    /// The same snapshot is used for normal replay, undo and read-only head refresh.
    pub fn with_geometry_loader(
        mut self,
        load: impl Fn(Uuid, &mut GeometryState) -> Result<(), BusError> + Send + Sync + 'static,
    ) -> Self {
        self.geometry_loader = Some(Arc::new(load));
        self
    }

    /// Use the same approved filesystem snapshot as the host that opened the project.
    pub fn with_roots(mut self, roots: fid_bus::policy::fs::Roots) -> Self {
        self.free.roots = Arc::new(roots);
        self
    }

    /// Names the profile that governs the project (`TRUST.PROFILE.GATE.STAMP`), by the digest of its
    /// document. Each session header then records it, and the report of a replay compares it with the
    /// recorded ones. Without it nothing is recorded, which says nothing about a profile.
    pub fn with_profile_digest(mut self, digest: Digest) -> Self {
        self.profile = Some(digest);
        self.free.life.profile = Some(digest);
        self
    }

    /// For a program whose version is not that of this crate. Session headers record it, and texts that name
    /// the version hold it.
    pub fn with_program_version(mut self, version: &str) -> Self {
        self.free.version = Arc::from(version);
        self
    }

    /// For a program that is made of other sources than this crate: a run is compared with the last one, and says so
    /// if another program made that ([`fid_run::recalc`]).
    pub fn with_sources(mut self, sources: fid_types::Digest) -> Self {
        self.free.sources = Some(sources);
        self
    }

    /// The `fid` program, which has the worker of `journal.replay_verify@1` ([`REPLAY_WORKER`]).
    pub(crate) fn set_verifier(&mut self, program: PathBuf) {
        self.verifier = Some(Arc::new(program));
    }

    /// The org recording policy of this machine. Without this call the declared defaults hold.
    pub fn with_capture_policy(mut self, policy: fid_capture::rec::policy::RecordingPolicy) -> Self {
        self.free.capture_policy = policy;
        self
    }

    /// The encoder for videos. Without one, a command that asks for video is refused.
    pub fn with_video_encoder(mut self, encoder: crate::capture::VideoEncoder) -> Self {
        self.free.video_encoder = Some(encoder);
        self
    }

    /// Something that takes part in recordings, for a host that shows a viewport.
    pub fn with_recording_observer(mut self, observer: Arc<dyn fid_capture::rec::session::SessionObserver>) -> Self {
        self.free.live.observe(observer);
        self
    }

    pub(crate) fn recording(&self) -> (&crate::capture::session::Live, &fid_capture::rec::policy::RecordingPolicy) {
        (&self.free.live, &self.free.capture_policy)
    }

    /// Where the user's recent projects are kept.
    pub(crate) fn recent_projects(&self) -> Option<&Path> {
        self.free.life.recent.as_deref()
    }
    pub(crate) fn set_recent_projects(&mut self, path: PathBuf) {
        self.free.life.warnings.remember_in(path.with_file_name(crate::lifecycle::DRIVES_FILE));
        self.free.life.recent = Some(path);
    }

    /// The settings files of the user and the computer, and the surface of the session's port.
    pub(crate) fn set_settings(&mut self, files: Option<Arc<crate::settings::SettingsFiles>>) {
        self.free.settings.files = files;
    }

    pub(crate) fn set_port(&mut self, port: fid_bus_api::PortKind) {
        self.free.settings.port = Some(port);
    }

    pub(crate) fn set_one_command(&mut self) {
        self.free.jobs.one_command = true;
    }

    pub(crate) fn set_catalog_path(&mut self, path: Result<std::path::PathBuf, String>) {
        self.free.catalog_path = Some(path);
    }

    /// Supply the immutable, approved inspection inputs for this project.
    pub fn with_inspection(mut self, inputs: crate::inspection::Inputs) -> Self {
        self.free.inspection = Arc::new(inputs);
        self.free.host_inspection = true;
        self
    }

    /// The jobs of the process, which the job commands show.
    pub fn jobs(&self) -> &crate::JobPool {
        &self.free.jobs
    }

    /// What the reads of this composition get.
    pub fn with_viewports(mut self, initial: fid_view::named::Store) -> Self {
        self.free.viewport = Arc::new(initial);
        self
    }

    /// Project-independent configuration.
    pub fn free_parts(&self) -> &FreeParts {
        &self.free
    }

    /// The coverage findings of this composition ([`coverage`]); empty when covered.
    pub fn coverage(&self) -> Result<Vec<String>, BusError> {
        Ok(coverage(&self.majors(), &self.wired()?, &self.unwired))
    }

    fn free_sources(&self) -> Result<HandlerSet, BusError> {
        let mut set = HandlerSet::new();
        for s in &self.sources {
            if let Some(free) = s.free {
                free(&mut set, &self.free)?;
            }
        }
        Ok(set)
    }

    /// What every record of this program says of the project and its rules.
    fn replay_context(&self, namespace: Uuid) -> BTreeMap<String, String> {
        [("namespace".to_string(), namespace.to_string()), (POLICY.to_string(), policy_rules())].into()
    }

    /// The inputs of every handler that this composition's host supplied and no entry holds.
    fn host_gaps(&self) -> Vec<&'static str> {
        [
            (self.geometry_loader.is_some(), crate::observe::HOST_GEOMETRY),
            (self.scan_loader.is_some(), crate::observe::HOST_SCAN),
            // Alignments, decisions, reports and suites read them, each at a place of its own.
            (self.free.host_inspection, crate::observe::HOST_INPUTS),
            (!self.free.viewport.viewports.is_empty(), crate::observe::HOST_VIEWPORTS),
        ]
        .into_iter()
        .filter_map(|(supplied, name)| supplied.then_some(name))
        .collect()
    }

    /// The handlers of a project bus: the sources' registrations for `parts`, then one
    /// [`Unwired`] stub per unwired major (REQ-002, REQ-003). An unwired entry that is not a
    /// major of the manifest, or that has a handler, is `internal/invariant_violated`.
    pub fn project_handlers(&self, parts: &ProjectParts) -> Result<HandlerSet, BusError> {
        let mut set = HandlerSet::new();
        for s in &self.sources {
            (s.project)(&mut set, parts)?;
        }
        for (id, _) in &self.unwired {
            let def =
                self.defs.get(id).ok_or_else(|| invariant(&format!("UNWIRED names {id}, not in the manifest")))?;
            set.register(def.clone(), Box::new(Unwired(id.clone())))?;
        }
        crate::observe::watch(&mut set, &self.host_gaps(), &|id| self.only_reads(id));
        Ok(set)
    }

    /// The handlers of the no-project bus: the sources' registrations without a project, then
    /// a [`NoProject`] stub for every other major (REQ-005).
    pub fn free_handlers(&self) -> Result<HandlerSet, BusError> {
        let mut set = self.free_sources()?;
        for (id, def) in &self.defs {
            if set.get(id).is_err() {
                set.register(def.clone(), Box::new(NoProject))?;
            }
        }
        crate::observe::watch(&mut set, &[], &|id| self.only_reads(id));
        Ok(set)
    }

    /// `branches` is the branch table of the project; a bus that commits nothing needs none.
    fn bus(
        &self,
        handlers: HandlerSet,
        journal: Arc<dyn RecordJournal>,
        branches: Option<Arc<BranchHook>>,
        router: Arc<SessionRouter>,
        activity: ActivityLog,
    ) -> Result<Bus, BusError> {
        // Written only while a recording is active (`capture.start_recording@1`).
        let activity = Arc::new(activity);
        let mut bus = Bus::new(BusParts {
            table: Arc::clone(&self.table),
            handlers,
            router,
            journal,
            streams: Streams::with_flag(activity, Arc::clone(&self.free.live.flag)),
            env: Arc::new(SystemEnv),
            stream: RECORD_STREAM.to_string(),
            manifests: self.manifests,
        });
        for (id, _) in &self.unwired {
            bus.no_requests_for(CommandId::parse(id).map_err(|e| invariant(&e.to_string()))?);
        }
        if let Some(table) = branches {
            bus.register_hook(Arc::clone(&table) as Arc<dyn CommitHook>);
            bus.set_branch_state(table);
        }
        Ok(bus)
    }

    /// The bus of a process with no project open (REQ-005, REQ-006): free handlers and
    /// no-project stubs, a Record Journal that refuses every append, no upgrade journal.
    pub fn no_project_bus(&self) -> Result<Arc<LocalBus>, BusError> {
        // Never a folder of its own: one in the shared temporary folder can be made first by another user.
        let activity = ActivityLog::nowhere(self.manifests);
        let router = router_for(WORKING_BRANCH, None)?;
        let bus = self.bus(self.free_handlers()?, Arc::new(NoProjectJournal), None, router, activity)?;
        Ok(Arc::new(LocalBus::new(bus, Arc::new(NoProjectParts(self.free.jobs.clone())), None)))
    }

    /// The bus of `project` (REQ-002, REQ-003, REQ-012; the algorithm of the leaf's Design,
    /// steps 1 to 4; the caller attaches the port, step 5). A writable project gets an upgrade
    /// journal on the working branch; a read-only one gets none, so nothing can be recorded on
    /// it. Refused when the working branch holds events this composition cannot fold.
    pub fn compose_project(&self, project: OpenedProject) -> Result<ComposedProject, BusError> {
        self.compose_as(self.open_with(project, None)?)
    }

    /// The same for a project whose last entries may be lost, for the command that accepts that
    /// ([`fid_journal::verify::loss`]) and for no other: the next entry covers the loss.
    pub(crate) fn compose_with_a_lost_end(&self, project: OpenedProject) -> Result<ComposedProject, BusError> {
        self.compose_as(self.read_project(project, None, Damage::EndLost)?)
    }

    fn compose_as(&self, composed: Composed) -> Result<ComposedProject, BusError> {
        let Composed { open, held, at, hold } = composed;
        let (bus, state) = self.branch_bus(&open, WORKING_BRANCH, held, at, None)?;
        // Set once, here: the cell is new.
        let _ = open.working.set(state);
        let (namespace, opening) = (open.namespace, open.opening.clone());
        let guard =
            ProjectGuard { bus: Some(Arc::clone(&bus)), open: Some(open), hold: Some(hold), opening, namespace };
        Ok(ComposedProject { bus, guard })
    }

    /// Reads `project`; with `again` it is the scratch project of a replay.
    fn open_with(&self, project: OpenedProject, again: Option<replay::Again>) -> Result<Composed, BusError> {
        let scan = project.scan_store();
        self.read_project(project, again, Damage::Refused).map_err(|e| crate::newer::or(&scan, e))
    }

    fn read_project(
        &self,
        project: OpenedProject,
        again: Option<replay::Again>,
        damage: Damage,
    ) -> Result<Composed, BusError> {
        let scan = project.scan_store();
        // No state comes before the entry that made the project, whatever its definition says.
        let undoable: BTreeSet<String> = self
            .defs
            .iter()
            .filter(|(id, def)| def.undo == Undo::HeadMove && id.as_str() != "project.create_project@1")
            .map(|(id, _)| id.clone())
            .collect();
        let inputs_of = |namespace: Uuid| -> Result<crate::scan::Inputs, BusError> {
            let mut inputs = crate::scan::Inputs::default();
            inputs.project.namespace = namespace;
            if let Some(load) = &self.scan_loader {
                load(namespace, &mut inputs)?;
            }
            Ok(inputs)
        };
        let assets = Arc::new(crate::assets::Assets::new(Arc::clone(&scan)));
        let base_of = |namespace: Uuid| -> Result<Arc<GeometryState>, BusError> {
            let mut base = GeometryState::new(namespace);
            base.decode = crate::geometry::decoder(Some(Arc::clone(&assets)));
            if let Some(load) = &self.geometry_loader {
                load(namespace, &mut base)?;
            }
            base.know_loaded(inputs_of(namespace)?.project.elements.keys().copied())?;
            Ok(Arc::new(base))
        };
        let (at, held, base, (namespace, project_id, identified), left) = if damage == Damage::LeftOut {
            let read = |namespace, payloads| fold(&scan, payloads)?.held(namespace, base_of(namespace)?);
            let (left, held) = self.left(&scan, &undoable, &read)?;
            let base = base_of(left.namespace)?;
            (left.head(WORKING_BRANCH), held, base, (left.namespace, left.project, true), Some(Arc::new(left)))
        } else {
            if again.is_none() {
                // What the fold below does not meet, as a lost end, must not look like the whole either.
                let first = first_failure(&scan, RECORD_STREAM).map_err(|e| invariant(&e.to_string()))?;
                let accepting = damage == Damage::EndLost
                    && lost_end(&scan, RECORD_STREAM).map_err(|e| invariant(&e.to_string()))?.is_some();
                if let Some(f) = first.filter(|_| !accepting) {
                    return Err(invariant(&f.to_string()));
                }
            }
            // Read first: what is written during the fold moves the head on.
            let at = head_of(&scan, WORKING_BRANCH)?;
            let folded = fold(&scan, head_payloads(&scan, WORKING_BRANCH)?)?;
            let identity = match &again {
                Some(a) => (a.namespace, a.project, a.identified),
                None => {
                    let (namespace, id) = identity_of(&scan, folded.identified)?;
                    (namespace, id, folded.identified)
                }
            };
            let base = base_of(identity.0)?;
            (at, folded.held(identity.0, Arc::clone(&base))?, base, identity, None)
        };
        let root = scan.location().root().to_path_buf();
        // What only writes a file to an export folder changes nothing in the project.
        let exports = self.defs.iter().filter(|(_, def)| replay::only_exports(def)).map(|(id, _)| id.clone()).collect();
        let writable = matches!(project.inner, Inner::Writable { .. });
        let tree = again.as_ref().map(|a| Arc::clone(&a.tree));
        let history = Arc::new(History {
            store: Arc::clone(&scan),
            seen: Mutex::new(None),
            folds: Arc::new(crate::seen::Seen::new(Arc::clone(&scan), undoable.clone(), writable)),
            undoable,
            exports,
            damaged: left.is_some(),
            tree: tree.or_else(|| left.as_ref().map(|left| Arc::new(Mutex::new(left.tree.clone())))),
        });
        // A project open for reading commits nothing, so nothing is routed by the table. One whose
        // damage the fold above does not meet, as on another branch, still opens that way, so that
        // `journal.verify_chain@1` can name it.
        let table = match &project.inner {
            Inner::Writable { journal, .. } => {
                if damage == Damage::Refused {
                    // Commands ask for the head of their own branch only. A cache row that is wrong for a branch
                    // nobody writes to any more is put right here, once it is known that none of them tells of a
                    // lost entry. It is a cache: whoever needs a head reads the journal.
                    let _ = journal.heads();
                }
                Some(Arc::new(BranchHook::new(history.branches()?)))
            }
            Inner::ReadOnly { .. } => None,
        };
        let inputs = inputs_of(namespace)?;
        let scan_host =
            crate::scan::Host::new(namespace, inputs, Arc::clone(&base), Arc::clone(&scan), self.free.jobs.clone())?;
        let scan_host = scan_host.sharing(assets);
        let opening = match &project.inner {
            Inner::Writable { journal, .. } => {
                Some(Arc::new(Opening::new(Arc::clone(journal), self.manifests, self.profile, &self.free.version)?))
            }
            Inner::ReadOnly { .. } => None,
        };
        let life = LifeParts {
            open: Some(match (&project.inner, &opening) {
                (Inner::Writable { journal, scan }, Some(session)) => Open::Writable {
                    journal: Arc::clone(journal),
                    store: Arc::clone(scan),
                    session: Arc::clone(session),
                },
                _ => Open::ReadOnly,
            }),
            ..self.free.life.clone()
        };
        let (record, journal, hold): (Arc<dyn RecordJournal>, _, ProjectHold) = match project.inner {
            Inner::Writable { journal, .. } => {
                (journal.clone(), Some((JournalId::fresh()?, Arc::clone(&journal))), ProjectHold::Writable(journal))
            }
            Inner::ReadOnly { store } => {
                let record: Arc<dyn RecordJournal> = match &left {
                    Some(left) => Arc::new(damaged::LeftJournal(Arc::clone(left))),
                    None => Arc::new(ReadOnlyJournal(Arc::clone(&store))),
                };
                (record, None, ProjectHold::ReadOnly(store))
            }
        };
        let ledger = {
            let journal = Arc::clone(&history);
            let newest = move || Ok(last_row(&journal.store, None)?.map(|(_, hash)| hash));
            Arc::new(Ledger::new(Arc::clone(&history) as Arc<dyn fid_inbox::EntrySource>, Box::new(newest)))
        };
        let open = Arc::new(OpenProject {
            store: scan,
            record,
            journal,
            opening,
            table,
            ledger,
            history,
            namespace,
            project: project_id,
            identified,
            base,
            scan: Arc::new(scan_host),
            root,
            life,
            ids: crate::observe::source(),
            working: OnceLock::new(),
            replays: again.is_some(),
            left,
            end_lost: damage == Damage::EndLost,
        });
        Ok(Composed { open, held, at, hold })
    }

    /// The bus of the user's own journal, on which changes of the settings files are committed.
    pub(crate) fn compose_user_journal(&self, journal: OpenedProject) -> Result<ComposedProject, BusError> {
        let mut own = self.clone();
        own.free.settings.user_journal = true;
        own.compose_project(journal)
    }

    /// The bus of branch `branch` of an open project, whose state is `held` at head `at`. A
    /// run's branch has `pins`, the files it recorded, and no entry yet: until then its head is `at`, the
    /// state it was created at. Every
    /// bus of one project shares its journal, its branch table and its upgrade journal's identity,
    /// so a port keeps its grant between them (REQ-CORE.BUS.PORT-015).
    fn branch_bus(
        &self,
        open: &Arc<OpenProject>,
        branch: &str,
        held: Held,
        at: Digest,
        pins: Option<&Arc<Pins>>,
    ) -> Result<(Arc<LocalBus>, Arc<ProjectState>), BusError> {
        let upgrades = open.journal.as_ref().zip(open.opening.as_ref()).map(|((id, _), opening)| {
            let ctx = UpgradeContext {
                stream: RECORD_STREAM.to_string(),
                branch: branch.to_string(),
                manifests: self.manifests,
            };
            UpgradeJournal::new(id.clone(), Box::new(UpgradeAppend(Arc::clone(opening))), ctx)
        });
        let router = router_for(branch, open.table.as_ref())?;
        let (handlers, state) = self.branch_parts(open, branch, held, at, pins, Arc::clone(&router))?;
        let activity =
            ActivityLog::new(open.root.join("tmp").join("activity"), ActivityLogConfig::default(), self.manifests);
        let mut handlers = handlers;
        if let Some(left) = &open.left {
            damaged::on_the_rest(&mut handlers, left);
        }
        if open.end_lost {
            damaged::only_accepts_the_loss(&mut handlers, &|id| self.only_reads(id));
        }
        let mut bus = self.bus(handlers, Arc::clone(&open.record), open.table.clone(), router, activity)?;
        bus.register_hook(Arc::new(StateHook {
            state: Arc::clone(&state),
            displays: self.free.displays.clone(),
            initial: Arc::clone(&self.free.viewport),
            namespace: open.namespace,
        }));
        if open.journal.is_some() {
            let folds = &open.history.folds;
            bus.register_hook(Arc::new(crate::requests::Answers(Arc::clone(folds))));
            bus.set_requests(Arc::new(crate::requests::Asked(Arc::clone(folds))));
        }
        bus.register_hook(Arc::new(crate::ledger::Guard(Arc::clone(&open.ledger))));
        bus.register_hook(Arc::new(crate::jobs::CancelHook(self.free.jobs.clone())));
        if let Some(files) = self.free.settings.files.as_ref().filter(|_| self.free.settings.user_journal) {
            // A replay writes no settings file.
            if !open.replays {
                let warnings = self.free.life.warnings.clone();
                bus.register_hook(Arc::new(crate::settings::FileHook(Arc::clone(files), warnings)));
            }
        }
        bus.set_output_source(Arc::clone(&state) as Arc<dyn OutputSource>);
        // An agent that asks for one of these files a request, and a person should not find some that cannot work.
        bus.set_decision_state(Arc::clone(&state) as Arc<dyn DecisionState>);
        for (id, _) in self.defs.iter().filter(|(_, def)| def.side_effect == SideEffect::W3) {
            bus.check_before_filing(CommandId::parse(id).map_err(|e| invariant(&e.to_string()))?)?;
        }
        bus.set_replay_context(self.replay_context(open.namespace));
        if let Some(opening) = &open.opening {
            bus.set_session_start(Arc::clone(opening) as Arc<dyn SessionStart>);
        }
        let parts: Arc<dyn CallParts> = state.clone();
        Ok((Arc::new(LocalBus::new(bus, parts, upgrades)), state))
    }

    /// The handlers of `branch` and the state that they read ([`Composition::branch_bus`]).
    fn branch_parts(
        &self,
        open: &Arc<OpenProject>,
        branch: &str,
        held: Held,
        at: Digest,
        pins: Option<&Arc<Pins>>,
        router: Arc<SessionRouter>,
    ) -> Result<(HandlerSet, Arc<ProjectState>), BusError> {
        let past = Past {
            store: Arc::clone(&open.store),
            namespace: open.namespace,
            project: open.project,
            identified: open.identified,
            base: Arc::clone(&open.base),
            left: open.left.clone(),
        };
        let state = Arc::new(ProjectState {
            cell: Mutex::new(Cell { held, pending: 0, at, agents: BTreeMap::new() }),
            sessions: Some(Sessions { router, branch: branch.to_string(), table: open.table.clone() }),
            journal: Arc::clone(&open.record),
            branch: branch.to_string(),
            unborn: if pins.is_some() { at } else { GENESIS_PREV },
            past: Some(past.clone()),
            // A replay sets the state itself.
            reads_only: open.journal.is_none() && !open.replays,
            jobs: self.free.jobs.clone(),
        });
        let mut parts = ProjectParts {
            namespace: open.namespace,
            project: open.project,
            revisions: Some(state.clone()),
            scan: Some(Arc::clone(&open.scan)),
            geometry: if open.replays { Arc::new(Recorded(Arc::clone(&state))) } else { state.clone() },
            tree: Some({
                let source = Arc::clone(&state);
                Arc::new(move |view| {
                    let mut cell = source.cell.lock().map_err(|_| poisoned())?;
                    let Some(held) = source.held_at(&mut cell, view.head())? else {
                        return Err(BusError::Conflict(
                            ConflictReason::HeadMoved,
                            Detail::new("the element tree has changed"),
                        ));
                    };
                    Ok(Arc::clone(&held.tree))
                })
            }),
            ids: Arc::clone(&open.ids),
            branch: branch.to_string(),
            branches: Arc::clone(&open.history) as Arc<dyn BranchSource>,
            diffs: Arc::clone(&open.history) as Arc<dyn DiffSource>,
            history: Arc::clone(&open.history) as Arc<dyn HistorySource>,
            entries: Arc::clone(&open.history) as Arc<dyn fid_inbox::EntrySource>,
            ledger: Arc::clone(&open.ledger),
            seen: Some(Arc::clone(&open.history.folds)),
            undo: Arc::clone(&open.history) as Arc<dyn UndoSource>,
            replay: None,
            free: FreeParts {
                project_root: Some(Arc::new(open.root.clone())),
                life: open.life.clone(),
                roots: match pins.map(Arc::clone) {
                    Some(pins) => {
                        let told = Arc::clone(&pins);
                        let guard = ReadGuard::new(move |handle, file| pins.pass(handle, file));
                        Arc::new(self.free.roots.guarded(guard.telling(move |handle, why| told.lost(handle, why))))
                    }
                    None => Arc::clone(&self.free.roots),
                },
                ..self.free.clone()
            },
        };
        // A replay has no replay inside.
        if !open.replays {
            parts.replay = Some(Arc::new(replay::Replayer {
                composition: self.clone(),
                past,
                scratch: None,
                max_reread: replay::MAX_REREAD,
                unread: None,
            }));
        }
        Ok((self.project_handlers(&parts)?, state))
    }

    /// The bus of `branch`, which another branch's head was forked to and which has no entry of
    /// its own yet: the branch of a program run (`crate::runs`).
    pub(crate) fn forked_bus(
        &self,
        open: &Arc<OpenProject>,
        branch: &str,
        pins: &Arc<Pins>,
    ) -> Result<ForkedBus, BusError> {
        let table = open.history.branches()?;
        let from = table.head(branch).ok_or_else(|| invariant(&format!("{branch} has no fork point")))?;
        if open.record.branch_head(branch)?.is_some() {
            return Err(invariant(&format!("{branch} has entries already")));
        }
        // A run starts from the state that the working branch has in memory. The branch
        // itself was made after the state it starts from. Only a fork from an earlier one is read back.
        let held = match open.working.get().map(|w| w.at_rest()).transpose()?.flatten() {
            Some((held, head)) if open.history.folds.only_branched(from, fid_types::Digest::from_bytes(head.0)) => held,
            _ => {
                let path = match open.history.folds.path_to(from) {
                    Some(path) => path,
                    None => undo_tree(&open.store)?.entry_path(from).map_err(|e| undo_bus_error(&e))?,
                };
                fold(&open.store, payloads_of(&open.store, &path)?)?.held(open.namespace, Arc::clone(&open.base))?
            }
        };
        let from = Digest(from.to_bytes());
        let (bus, state) = self.branch_bus(open, branch, held, from, Some(pins))?;
        Ok(ForkedBus { bus, state })
    }
}

/// The geometry of a replayed state, in which a name means what it meant when it was recorded.
struct Recorded(Arc<ProjectState>);

impl GeometryHost for Recorded {
    fn snapshot(&self, view: &dyn StateView) -> Result<Arc<GeometryState>, BusError> {
        self.0.snapshot(view)
    }

    fn replays(&self) -> bool {
        true
    }
}

/// The bus of a run's branch and the state behind it.
pub(crate) struct ForkedBus {
    pub(crate) bus: Arc<LocalBus>,
    state: Arc<ProjectState>,
}

impl ForkedBus {
    /// The state at the branch's head.
    pub(crate) fn view(&self) -> Result<Box<dyn StateView>, BusError> {
        self.state.view()
    }

    /// The state and the element tree after `entry` of the branch.
    pub(crate) fn revision(&self, entry: fid_types::Digest) -> Result<crate::Revision, BusError> {
        crate::RevisionSource::revision(self.state.as_ref(), entry)
    }
}

/// What every bus of one open project is made from.
pub(crate) struct OpenProject {
    store: Arc<Store>,
    pub(crate) record: Arc<dyn RecordJournal>,
    /// The journal of a writable project and the identity its upgrade records go under.
    journal: Option<(JournalId, Arc<Journal>)>,
    /// The journal session of a project open for writing (D-077).
    opening: Option<Arc<Opening>>,
    table: Option<Arc<BranchHook>>,
    history: Arc<History>,
    ledger: Arc<Ledger>,
    namespace: Uuid,
    /// The ID that names the project to people ([`ProjectParts::project`]).
    project: Uuid,
    identified: bool,
    base: Arc<GeometryState>,
    scan: Arc<crate::scan::Host>,
    root: PathBuf,
    /// What the project commands know of this open project.
    life: LifeParts,
    ids: SharedSource,
    /// The state of the working branch.
    working: OnceLock<Arc<ProjectState>>,
    /// This is the scratch project of a replay.
    replays: bool,
    /// What is left of a damaged project, if that is what is open.
    left: Option<Arc<damaged::Left>>,
    /// It is open only to accept that its last entries are lost.
    end_lost: bool,
}

impl OpenProject {
    /// The folder of the project.
    pub(crate) fn folder(&self) -> &Path {
        &self.root
    }

    /// Where a run keeps the copies of the files it reads.
    pub(crate) fn scratch(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// Whether the project is open for writing.
    pub(crate) fn is_writable(&self) -> bool {
        self.journal.is_some()
    }

    fn working(&self) -> Result<&Arc<ProjectState>, BusError> {
        self.working.get().ok_or_else(|| invariant("the project has no working branch state"))
    }

    /// The branch that the calls over `channel` commit to: an agent's own once it has one, else the working branch.
    pub(crate) fn branch_of(&self, channel: &dyn Channel) -> Result<String, BusError> {
        let own = self.working()?.sessions.as_ref().map(|s| s.agent_branch(channel)).transpose()?.flatten();
        Ok(own.unwrap_or_else(|| WORKING_BRANCH.to_owned()))
    }

    /// The state at the head of `branch`, which [`OpenProject::branch_of`] gave.
    pub(crate) fn view_of(&self, branch: &str) -> Result<Box<dyn StateView>, BusError> {
        match branch {
            WORKING_BRANCH => self.view(),
            own => self.working()?.agent_view(own.to_owned()),
        }
    }

    /// The state at the head of the working branch.
    pub(crate) fn view(&self) -> Result<Box<dyn StateView>, BusError> {
        self.working()?.view()
    }

    /// What the program commands of `branch` read of the project.
    pub(crate) fn namespace(&self) -> Uuid {
        self.namespace
    }

    pub(crate) fn entry_events(&self, branch: &str, entry: &fid_canon::Digest) -> Result<Vec<Event>, BusError> {
        let gone = |what: &str| invariant(&format!("the events of entry {entry}: {what}"));
        let (_, journal) = self.journal.as_ref().ok_or_else(|| gone("the project is read-only"))?;
        let found = journal.read_entry_events_on_branch(branch, entry).map_err(|e| gone(&e.to_string()))?;
        let event = |v: CValue| match v {
            CValue::Obj(mut o) => match (o.remove("type"), o.remove("body")) {
                (Some(CValue::Str(t)), Some(body)) => Ok(Event::new(fid_bus::handler::EventType::new(&t)?, body)),
                _ => Err(gone("one has no type or body")),
            },
            _ => Err(gone("one is no object")),
        };
        found.ok_or_else(|| gone("not in the journal"))?.into_iter().map(event).collect()
    }

    pub(crate) fn programs(&self, free: &FreeParts, branch: &str) -> crate::programs::Host {
        let history = || Arc::clone(&self.history);
        crate::programs::Host::over(
            (history(), history(), history()),
            Some(Arc::clone(&self.history.folds)),
            free,
            Arc::clone(&self.ids),
            self.namespace,
            branch,
        )
    }
}

/// The router of one bus: every session has `branch` open, and `table` says which
/// branches there are and where a person let an agent write.
fn router_for(branch: &str, table: Option<&Arc<BranchHook>>) -> Result<Arc<SessionRouter>, BusError> {
    let branch = BranchName::parse(branch).map_err(|e| invariant(&format!("working branch: {e:?}")))?;
    Ok(Arc::new(match table {
        Some(table) => SessionRouter::with_branches(branch, Arc::clone(table) as Arc<dyn BranchState>),
        None => SessionRouter::new(branch),
    }))
}

/// The value of a replay record's context that names the rules of who may run which class.
const POLICY: &str = "policy";

/// The digest of those rules in this program. The registry does not cover them, so a replay that finds
/// a principal without the right to a command has to know whether the rules were the same (D-107, 5).
fn policy_rules() -> String {
    // The matrix is a constant of strings and flags, which always has a canonical form.
    fid_canon::digest(&fid_bus::policy::class::policy_matrix_value()).map_or_else(|_| String::new(), |d| d.to_string())
}

/// A project that was read, before it has a bus.
struct Composed {
    open: Arc<OpenProject>,
    /// The state of the working branch, and its head.
    held: Held,
    at: Digest,
    hold: ProjectHold,
}

// ------------------------------------------------------------------ opened projects

enum Inner {
    /// Opened with the write lock; the journal owns it. `scan` is a read-only store of the
    /// same folder, to fold the project and for the commands that read its history.
    Writable { journal: Arc<Journal>, scan: Arc<Store> },
    /// Opened read-only, without the lock.
    ReadOnly { store: Arc<Store> },
}

/// A project opened through `CORE.STO.LAYOUT`, before its bus is composed. It applies no
/// principal rule: [`crate::InProcessHost::open_project`] applies the raw-path and handle
/// rules before it opens one.
pub struct OpenedProject {
    inner: Inner,
    lock_warnings: Vec<StoreWarning>,
}

impl fmt::Debug for OpenedProject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (mode, root) = match &self.inner {
            Inner::Writable { scan, .. } => ("write", scan.location().root()),
            Inner::ReadOnly { store } => ("read", store.location().root()),
        };
        f.debug_struct("OpenedProject").field("mode", &mode).field("root", &root).finish()
    }
}

fn store_error(e: fid_store::TxnError) -> crate::HostError {
    crate::HostError::from_txn(&e)
}

impl OpenedProject {
    /// Opens the project in `path` in `mode` (REQ-012): read-only without the write lock, or
    /// writable with it, its Record Journal owning the lock.
    pub fn open(path: &Path, mode: OpenMode) -> Result<OpenedProject, crate::HostError> {
        match mode {
            OpenMode::Read => {
                let store = Store::open(path, OpenMode::Read).map_err(store_error)?;
                Ok(OpenedProject::read_only(store))
            }
            OpenMode::Write => {
                let (location, lock) =
                    ProjectLocation::open(path, OpenMode::Write).map_err(|e| crate::HostError::from_store(&e))?;
                let Some(lock) = lock else {
                    return Err(crate::HostError::from_store(&fid_store::StoreError::LockLost));
                };
                OpenedProject::writable(location, lock, path)
            }
        }
    }

    /// The writable form of a project whose location and lock are held.
    pub(crate) fn writable(
        location: ProjectLocation,
        lock: fid_store::Locked,
        path: &Path,
    ) -> Result<OpenedProject, crate::HostError> {
        let id = location.folder_id().map_err(|e| crate::HostError::from_store(&e))?;
        let journal = Journal::open(location, lock, RECORD_STREAM).map_err(|e| {
            let told = crate::HostError::from_journal(&e);
            let Ok(store) = Store::open(path, OpenMode::Read) else { return told };
            match e {
                fid_journal::JournalError::Newer(_) => {
                    crate::newer::about(&store).map_or(told, |e| crate::HostError::bus(&e))
                }
                fid_journal::JournalError::ChainInvalid(_) => told.about_damage(&store),
                _ => told,
            }
        })?;
        let lock_warnings = journal.lock_warnings().to_vec();
        journal.location().check_identity(id).map_err(|e| crate::HostError::from_store(&e))?;
        let scan = Store::open(path, OpenMode::Read).map_err(store_error)?;
        scan.location().check_identity(id).map_err(|e| crate::HostError::from_store(&e))?;
        let inner = Inner::Writable { journal: Arc::new(journal), scan: Arc::new(scan) };
        Ok(OpenedProject { inner, lock_warnings })
    }

    /// The read-only form of an already opened store.
    pub(crate) fn read_only(store: Store) -> OpenedProject {
        OpenedProject::of_store(Arc::new(store))
    }

    fn of_store(store: Arc<Store>) -> OpenedProject {
        let lock_warnings = store.lock_warnings().to_vec();
        OpenedProject { inner: Inner::ReadOnly { store }, lock_warnings }
    }

    /// The UUID in the `format` file, and what was found when the write lock was taken.
    pub(crate) fn lock_warnings(&self) -> (&str, &[StoreWarning]) {
        let store = match &self.inner {
            Inner::Writable { scan, .. } => scan,
            Inner::ReadOnly { store } => store,
        };
        (store.location().uuid(), &self.lock_warnings)
    }

    /// Whether the project was opened with the write lock.
    pub fn is_writable(&self) -> bool {
        matches!(self.inner, Inner::Writable { .. })
    }

    pub(crate) fn scan_store(&self) -> Arc<Store> {
        match &self.inner {
            Inner::Writable { scan, .. } => Arc::clone(scan),
            Inner::ReadOnly { store } => Arc::clone(store),
        }
    }
}

/// What keeps a project open: its journal (and write lock) or its read-only store.
enum ProjectHold {
    Writable(Arc<Journal>),
    ReadOnly(Arc<Store>),
}

impl ProjectHold {
    /// The project root.
    fn root(&self) -> &Path {
        match self {
            ProjectHold::Writable(journal) => journal.location().root(),
            ProjectHold::ReadOnly(store) => store.location().root(),
        }
    }
}

/// Holds an open project and its bus. Dropping it releases the project and, for a writable
/// project, its write lock, once no port is attached to the bus any more (REQ-013).
pub struct ProjectGuard {
    bus: Option<Arc<LocalBus>>,
    open: Option<Arc<OpenProject>>,
    hold: Option<ProjectHold>,
    /// The journal session of a project open for writing, until its checkpoint is taken.
    opening: Option<Arc<Opening>>,
    namespace: Uuid,
}

impl fmt::Debug for ProjectGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mode = match &self.hold {
            Some(ProjectHold::Writable(_)) => "write",
            Some(ProjectHold::ReadOnly(_)) => "read",
            None => "closed",
        };
        f.debug_struct("ProjectGuard")
            .field("mode", &mode)
            .field("root", &self.hold.as_ref().map(ProjectHold::root))
            .finish_non_exhaustive()
    }
}

impl ProjectGuard {
    pub(crate) fn current_bus(&self) -> Option<Arc<LocalBus>> {
        self.bus.clone()
    }
    pub(crate) fn namespace(&self) -> Uuid {
        self.namespace
    }

    pub(crate) fn open(&self) -> Option<Arc<OpenProject>> {
        self.open.clone()
    }

    /// The branches the journal knows: the ones created, and the ones with an entry.
    pub(crate) fn branch_names(&self) -> Result<Vec<String>, BusError> {
        let store = match &self.hold {
            Some(ProjectHold::Writable(journal)) => {
                Store::open(journal.location().root(), OpenMode::Read).map(Arc::new).map_err(storage)?
            }
            Some(ProjectHold::ReadOnly(store)) => Arc::clone(store),
            None => return Ok(Vec::new()),
        };
        let table = replay_branches_store(&store, RECORD_STREAM).map_err(|e| journal_error(&e))?;
        Ok(table.list().iter().map(|b| b.name.as_str().to_string()).collect())
    }

    /// Whether the project is open with the write lock.
    pub fn is_writable(&self) -> bool {
        matches!(self.hold, Some(ProjectHold::Writable(_)))
    }
}

impl ProjectGuard {
    /// Closes the project and returns the `close` checkpoint of its journal, `None` if this
    /// session appended nothing (D-077). Close every port of the bus first: what one appends
    /// after this is in no checkpoint.
    pub fn close(mut self) -> Result<Option<fid_journal::Checkpoint>, crate::HostError> {
        self.checkpoint()
    }

    /// Stores the `close` checkpoint, once.
    pub(crate) fn checkpoint(&mut self) -> Result<Option<fid_journal::Checkpoint>, crate::HostError> {
        match self.opening.take() {
            Some(opening) => opening.close().map_err(|e| crate::HostError::from_journal(&e)),
            None => Ok(None),
        }
    }
}

impl Drop for ProjectGuard {
    fn drop(&mut self) {
        // Nobody hears of a failure here. The journal then ends without a checkpoint for its
        // last entry, as after a crash, which is what a reader of it finds (D-077).
        let _ = self.checkpoint();
        // The bus and its parts first (they hold the journal), then the project.
        self.bus = None;
        self.open = None;
        self.hold = None;
    }
}

/// A composed project bus and the guard that keeps its project open.
#[derive(Debug)]
pub struct ComposedProject {
    bus: Arc<LocalBus>,
    guard: ProjectGuard,
}

impl ComposedProject {
    /// The project bus, for [`fid_bus::port::LocalPort::attach`] or
    /// [`fid_bus::port::SessionHost::open`].
    pub fn bus(&self) -> &Arc<LocalBus> {
        &self.bus
    }

    /// The bus and the guard.
    pub fn into_parts(self) -> (Arc<LocalBus>, ProjectGuard) {
        (self.bus, self.guard)
    }
}

// ------------------------------------------------------------------ reading a project

/// The namespace and the ID of a project: those of its identity record when the working branch
/// holds a `ProjectIdentified` event (a record that does not verify is refused), else the layout
/// UUID of `CORE.STO.LAYOUT` for both.
fn identity_of(store: &Store, identified: bool) -> Result<(Uuid, Uuid), BusError> {
    if identified {
        let identity = fid_project_cmd::lifecycle::read_store_identity(store)?;
        return Ok((identity.namespace(), identity.project()));
    }
    let layout = Uuid::parse(store.location().uuid()).map_err(|e| invariant(&format!("layout uuid: {e:?}")))?;
    Ok((layout, layout))
}

/// The payload digests of the commands that lead to the head of `branch`, in their order. Without
/// a moved head or a promotion they are all commands of the branch. Nothing is verified here: a damaged journal
/// still opens for reading, so that `journal.verify_chain@1` can name the damage.
fn head_payloads(store: &Store, branch: &str) -> Result<Vec<(String, String)>, BusError> {
    let moved = store.read(|conn| {
        // An entry of a promotion follows the entries of another branch.
        let mut st = conn.prepare(
            "SELECT 1 FROM entries WHERE stream = ?1 AND branch = ?2 AND (kind = 'head_move' OR (kind = 'command' \
             AND instr(header, CAST('\"id\":\"journal.promote_' AS BLOB)) > 0))",
        )?;
        st.exists([RECORD_STREAM, branch])
    });
    if !moved.map_err(storage)? {
        return command_payloads(store, branch);
    }
    payloads_of(store, &head_path(store, RECORD_STREAM, branch).map_err(|e| undo_bus_error(&e))?)
}

/// The undo tree of the Record Journal. What may be undone plays no part in where a head is.
fn undo_tree(store: &Store) -> Result<UndoTree, BusError> {
    undo_store(store, RECORD_STREAM, |_, _| false).map_err(|e| undo_bus_error(&e))
}

/// The hash of the newest command or head move ([`History::newest_state`]).
pub(crate) fn newest_state(store: &Store) -> Result<Option<String>, BusError> {
    let found = store.read(|conn| {
        let mut st = conn.prepare(
            "SELECT hash FROM entries WHERE stream = ?1 AND kind IN ('command', 'head_move') ORDER BY seq DESC LIMIT 1",
        )?;
        let mut rows = st.query_map([RECORD_STREAM], |r| r.get(0))?;
        rows.next().transpose()
    });
    found.map_err(storage)
}

/// The commands that lead to the state at the entry `head`, whichever branch that is on.
pub(crate) fn path_to(store: &Store, head: fid_types::Digest) -> Result<Vec<fid_types::Digest>, BusError> {
    undo_tree(store)?.entry_path(head).map_err(|e| undo_bus_error(&e))
}

/// The payload digests of the commands in `path`.
fn payloads_of(store: &Store, path: &[fid_types::Digest]) -> Result<Vec<(String, String)>, BusError> {
    store
        .read(|conn| {
            let mut st = conn.prepare("SELECT digest FROM entry_blobs WHERE entry_hash = ?1 AND role = 'payload'")?;
            path.iter()
                .map(|hash| st.query_row([hash.as_str()], |r| Ok((hash.as_str().to_owned(), r.get::<_, String>(0)?))))
                .collect()
        })
        .map_err(storage)
}

/// The payload digests of the command entries of `branch`, in sequence order.
fn command_payloads(store: &Store, branch: &str) -> Result<Vec<(String, String)>, BusError> {
    store
        .read(|conn| {
            let mut st = conn.prepare(
                "SELECT e.hash, eb.digest FROM entries e JOIN entry_blobs eb ON eb.entry_hash = e.hash \
                 WHERE e.stream = ?1 AND e.branch = ?2 AND e.kind = 'command' AND eb.role = 'payload' \
                 ORDER BY e.seq ASC",
            )?;
            let rows =
                st.query_map([RECORD_STREAM, branch], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
        .map_err(storage)
}

type Containers = BTreeMap<Uuid, (EntityId, String, CValue)>;

/// The values of elements that came in events, by digest. A value with the digest of an element's
/// slot is what that element is in that stage. A copy of the map shares the values.
type Values = BTreeMap<EntityId, (&'static str, Arc<CValue>)>;

/// Adds the value that an event brings, if it brings one.
fn add_value(values: &mut Values, kind: &str, body: &CValue) -> Result<(), BusError> {
    if crate::interop::IMPORTS.contains(&kind) {
        for (id, held, value) in crate::interop::values(kind, body)? {
            match values.entry(id) {
                std::collections::btree_map::Entry::Vacant(new) => drop(new.insert((held, Arc::new(value)))),
                std::collections::btree_map::Entry::Occupied(mut there) if held == crate::assets::BLOB => {
                    crate::assets::also_read_as(Arc::make_mut(&mut there.get_mut().1), &value);
                }
                std::collections::btree_map::Entry::Occupied(_) => {}
            }
        }
        for (id, file) in crate::interop::source_files(body)? {
            values.insert(id, ("SourceFile", Arc::new(file)));
        }
        // The elements name their import by the digest of its provenance.
        let (id, record) = crate::interop::import_record(body)?;
        values.entry(id).or_insert_with(|| (crate::interop::IMPORT_RECORD, Arc::new(record.clone())));
        return Ok(());
    }
    let brought = match kind {
        POINT_SET_CREATED => given::value_of(body).map(|(digest, value)| (digest, value, POINT_SET_VALUE_KIND)),
        POINTS_SELECTED => {
            fid_fit_cmd::select::value_of(body).map(|(digest, value)| (digest, value, POINT_SET_VALUE_KIND))
        }
        FEATURE_FITTED => fid_fit_cmd::value_of(body).map(|(digest, value)| (digest, value, FEATURE_VALUE_KIND)),
        document::APPLY_TRANSFORM => document::value_of(body),
        _ => match fid_construct_cmd::value_of_event(kind, body) {
            Some(brought) => brought,
            None => return Ok(()),
        },
    };
    let (digest, value, value_kind) = brought.map_err(|e| invariant(&format!("{kind}: {e}")))?;
    let id = EntityId::new(digest.as_str())?;
    values.entry(id).or_insert_with(|| (value_kind, Arc::new(value.clone())));
    Ok(())
}

/// One `ContainerCreated` body as a container entity.
fn container_of(body: &CValue) -> Result<(Uuid, (EntityId, String, CValue)), BusError> {
    let CValue::Obj(o) = body else { return Err(invariant("ContainerCreated body is not an object")) };
    let (Some(CValue::Str(id)), Some(CValue::Str(kind))) = (o.get("id"), o.get("kind")) else {
        return Err(invariant("ContainerCreated body has no id or kind"));
    };
    let uuid = Uuid::parse(id).map_err(|e| invariant(&format!("ContainerCreated id: {e:?}")))?;
    Ok((uuid, (EntityId::new(&uuid.to_string())?, kind.clone(), body.clone())))
}

/// What the geometry of a project learns from a commit, in order.
enum Step {
    Event(Event),
    /// A command of another crate made an element from others ([`crate::depend`]).
    Made(Uuid, Vec<Uuid>),
}

/// What the commands up to a state say about the project.
struct Folded {
    operations: Vec<(Digest, Arc<Event>)>,
    /// Who wrote each entry of `operations`.
    origins: BTreeMap<[u8; 32], EventOrigin>,
    geometry: Vec<Step>,
    containers: Containers,
    /// The events of the element tree ([`in_tree`]) of each commit that has any, in commit order.
    tree: Vec<Vec<TreeEvent>>,
    /// Whether a `ProjectIdentified` event is among them.
    identified: bool,
    settings: crate::settings::Values,
}

impl Folded {
    fn held(self, namespace: Uuid, mut geometry: Arc<GeometryState>) -> Result<Held, BusError> {
        let tree = replay_tree(namespace, &self.tree)?;
        let mut values = Values::new();
        for e in self.tree.iter().flatten() {
            add_value(&mut values, &e.event_type, &e.body)?;
        }
        for step in self.geometry {
            let geometry = Arc::make_mut(&mut geometry);
            match step {
                Step::Event(event) => geometry.apply(&event)?,
                Step::Made(id, inputs) => document::derive(geometry, id, inputs)?,
            }
        }
        distinct(&self.containers, &tree, &geometry)?;
        Ok(Held {
            operations: Arc::new(self.operations),
            origins: Arc::new(self.origins),
            geometry,
            containers: Arc::new(self.containers),
            tree: Arc::new(tree),
            values: Arc::new(values),
            settings: Arc::new(self.settings),
        })
    }
}

/// The refusal of what [`UNFOLDED_EVENTS`] names.
fn unfolded(kind: &str) -> BusError {
    invariant(&format!("{kind} events are not applied to the project state yet"))
}

/// Refuses a new stage with metadata: nothing here checks it or marks it as untrusted text.
fn without_metadata(event: &Event) -> Result<(), BusError> {
    let CValue::Obj(body) = event.body() else { return Ok(()) };
    match body.get("metadata") {
        Some(CValue::Obj(entries)) if !entries.is_empty() => Err(invariant(&format!(
            "the metadata in {} events is not applied to the project state yet",
            event.type_id().as_str()
        ))),
        _ => Ok(()),
    }
}

/// Refuses an operation that cannot be applied: metadata only as `project.set_metadata@1` writes it.
fn checked_operation(event: &Event) -> Result<(), BusError> {
    let kind = event.type_id().as_str();
    if kind != METADATA_SET {
        return without_metadata(event);
    }
    let read = MetaEvent::from_wire(kind, event.body()).map(|_| ());
    read.map_err(|e| invariant(&format!("a {kind} event cannot be applied: {}", e.detail())))
}

/// Reads the state events in `payloads`, one of each command in commit order; refuses an event of
/// [`UNFOLDED_EVENTS`] and a container created twice.
fn fold(store: &Store, payloads: Vec<(String, String)>) -> Result<Folded, BusError> {
    let mut out = Folded {
        operations: Vec::new(),
        origins: BTreeMap::new(),
        geometry: Vec::new(),
        containers: Containers::new(),
        tree: Vec::new(),
        identified: false,
        settings: Default::default(),
    };
    for (hash, digest) in payloads {
        let d = parse_digest(&digest).ok_or_else(|| invariant("malformed payload digest"))?;
        let bytes = store
            .blobs()
            .read_object(&fid_types::Digest::from_bytes(d.0), MAX_PAYLOAD_BYTES)
            .map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&format!("payload {digest}: {e}"))))?;
        let payload = parse_with_limits(&bytes, MAX_PAYLOAD_BYTES as usize, MAX_DEPTH)
            .map_err(|e| invariant(&format!("payload {digest}: {e}")))?;
        let CValue::Obj(mut p) = payload else { return Err(invariant("payload is not an object")) };
        let Some(CValue::Arr(events)) = p.remove("events") else { continue };
        let mut tree = Vec::new();
        for event in events {
            let event = Event::from_value(event).map_err(|e| invariant(&format!("payload {digest}: {e}")))?;
            let kind = event.type_id().as_str();
            if kind == CONTAINER_CREATED {
                let (id, entity) = container_of(event.body())?;
                if out.containers.insert(id, entity).is_some() {
                    return Err(invariant(&format!("container {id} is created twice")));
                }
            } else if kind == PROJECT_IDENTIFIED {
                out.identified = true;
            } else if is_operation(kind) {
                checked_operation(&event)?;
                let entry = entry_hash(&hash)?;
                if let std::collections::btree_map::Entry::Vacant(slot) = out.origins.entry(entry.0) {
                    slot.insert(origin_of(store, &entry)?);
                }
                out.operations.push((entry, Arc::new(event)));
            } else if is_geometry_event(kind) {
                without_metadata(&event)?;
                if in_tree(kind) {
                    tree.push(TreeEvent::new(kind, event.body().clone()));
                }
                if kind == ELEMENTS_DELETED {
                    crate::scan::check_deleted(&out.operations, &event)?;
                    let entry = entry_hash(&hash)?;
                    if let std::collections::btree_map::Entry::Vacant(slot) = out.origins.entry(entry.0) {
                        slot.insert(origin_of(store, &entry)?);
                    }
                    out.operations.push((entry, Arc::new(event.clone())));
                }
                out.geometry.push(Step::Event(event));
            } else if in_tree(kind) {
                without_metadata(&event)?;
                if let Some((id, inputs)) = crate::depend::made_from(kind, event.body()) {
                    out.geometry.push(Step::Made(id, inputs));
                }
                if kind == RUN_STAGE_OPENED {
                    let first = crate::run_stage::stage_events(event.body());
                    let first = first.map_err(|e| invariant(&format!("payload {digest}: {e}")))?;
                    tree.extend(first.map(|(kind, body)| TreeEvent::new(kind, body)));
                }
                tree.push(TreeEvent::new(kind, event.body().clone()));
            } else if crate::settings::EVENTS.contains(&kind) {
                crate::settings::fold(&mut out.settings, kind, event.body())?;
            } else if UNFOLDED_EVENTS.contains(&kind) {
                return Err(unfolded(kind));
            }
        }
        if !tree.is_empty() {
            out.tree.push(tree);
        }
    }
    Ok(out)
}

/// Who wrote `entry`, from its header, which must hash to it.
fn origin_of(store: &Store, entry: &Digest) -> Result<EventOrigin, BusError> {
    let bytes: Vec<u8> = store
        .read(|conn| conn.query_row("SELECT header FROM entries WHERE hash = ?1", [entry.to_string()], |r| r.get(0)))
        .map_err(storage)?;
    let bad = |e: &dyn fmt::Display| invariant(&format!("header of {entry}: {e}"));
    let value = parse_with_limits(&bytes, fid_journal::MAX_HEADER_BYTES, MAX_DEPTH).map_err(|e| bad(&e))?;
    let header = fid_journal::EntryHeader::from_value(&value).map_err(|e| match e {
        fid_journal::EntryError::Newer(_) => {
            BusError::Precondition(fid_bus::error::PreconditionReason::False, Detail::new(&e.to_string()))
        }
        e => bad(&e),
    })?;
    if header.hash != *entry {
        return Err(bad(&"it is the header of another entry"));
    }
    Ok(EventOrigin { principal: header.principal.kind, branch: header.branch })
}

/// Every element type of a project, with the events that make and change them.
/// What the preconditions of the commands can ask about: the job of a call, and the version of a program.
fn context_types() -> fid_registry::ContextTypes {
    let mut all = fid_jobs::commands::context_types();
    for (path, of) in fid_program_rec::life::command::context_types().0 .0 {
        all.0 .0.insert(path, of);
    }
    all
}

fn element_types() -> Result<ElementTypeRegistry, fid_project::TreeError> {
    let mut types = ElementTypeRegistry::new();
    crate::interop::register_types(&mut types)?;
    crate::run_stage::register_types(&mut types)?;
    given::register_types(&mut types)?;
    fid_fit_cmd::register_types(&mut types)?;
    fid_construct_cmd::register_types(&mut types)?;
    document::register_types(&mut types)?;
    Ok(types)
}

/// The element tree after `commits`, each applied whole or not at all.
fn replay_tree(namespace: Uuid, commits: &[Vec<TreeEvent>]) -> Result<TreeState, BusError> {
    let bad = |e| invariant(&format!("element tree: {e}"));
    let types = element_types().map_err(bad)?;
    let mut tree = Tree::new(namespace, Arc::new(types)).map_err(bad)?;
    for events in commits {
        // Whatever the code of the refusal says of a parameter, here the journal is wrong.
        tree.apply_commit(events).map_err(|e| invariant(&format!("element tree: {}: {e}", e.code())))?;
    }
    TreeState::new(tree, GENESIS_PREV)
}

/// Refuses an ID that is both a container and an entity of the tree: a call would see only one.
fn distinct(containers: &Containers, tree: &TreeState, geometry: &GeometryState) -> Result<(), BusError> {
    for (id, _) in geometry.entities() {
        if containers.contains_key(&id) || tree.tree().entity(&id).is_some() {
            return Err(invariant(&format!("{id} is both a CAD entity and an existing project entity")));
        }
    }
    match containers.keys().find(|id| tree.tree().entity(id).is_some()) {
        Some(id) => Err(invariant(&format!("{id} is a container and an entity of the element tree"))),
        None => Ok(()),
    }
}

/// The committed history of an open project, for the branch commands. The journal only grows and
/// its entries are chained, so the hash of the newest one stands for all of it: the table is
/// replayed, with every check, when that has changed, also by what another process has written.
struct History {
    store: Arc<Store>,
    /// The newest entry that was there before the replay, and the table.
    seen: Mutex<Option<(Option<String>, Branches)>>,
    /// The same journal, read on from where it was read last.
    folds: Arc<crate::seen::Seen>,
    /// The commands (`name@major`) that an undo may cross.
    undoable: BTreeSet<String>,
    /// The undo tree of a replay, which grows with its scratch project instead of being read each time.
    tree: Option<Arc<Mutex<UndoTree>>>,
    /// The commands that an undo passes over without counting them.
    exports: BTreeSet<String>,
    /// The project is damaged, and this is what is left of it.
    damaged: bool,
}

impl History {
    fn newest(&self) -> Result<Option<String>, BusError> {
        Ok(last_row(&self.store, None)?.map(|(_, hash)| hash))
    }

    /// The hash of the newest command or head move. What comes after it, a session header or an
    /// upgrade, changes nothing that a command can read.
    fn newest_state(&self) -> Result<Option<String>, BusError> {
        newest_state(&self.store)
    }

    /// Reads the journal for a running command, whose record then names the newest entry (D-076).
    /// If another command commits meanwhile, nobody can say which entries counted: a gap.
    fn observed<T>(&self, read: impl FnOnce(Option<String>) -> Result<T, BusError>) -> Result<T, BusError> {
        let newest = self.newest()?;
        crate::observe::journal_read(|| self.newest_state())?;
        let out = read(newest.clone())?;
        if self.newest()? != newest {
            crate::observe::journal_moved()?;
        }
        Ok(out)
    }
}

impl fid_inbox::EntrySource for History {
    fn read_object(&self, digest: &fid_types::Digest, max_len: usize) -> fid_inbox::ObjectRead {
        use fid_inbox::ObjectRead;
        use fid_store::CasError;
        match self.store.blobs().read_object(digest, max_len as u64) {
            Ok(b) => ObjectRead::Bytes(b),
            Err(CasError::NotFound(_)) => ObjectRead::Missing,
            Err(CasError::OutOfRange { .. }) => ObjectRead::TooLarge,
            Err(CasError::Io(e)) => ObjectRead::Unavailable(e.to_string()),
            Err(e) => ObjectRead::Corrupt(e.to_string()),
        }
    }
    fn visit(&self, visit: &mut dyn FnMut(fid_journal::VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
        self.observed(|_| {
            Journal::visit_verified_store(&self.store, RECORD_STREAM, visit).map_err(|e| journal_error(&e))?
        })
    }
}
impl fid_inbox::EntrySource for NoProjectJournal {
    fn visit(&self, _: &mut dyn FnMut(fid_journal::VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
        Err(invariant(NO_PROJECT_OPEN))
    }
}

impl BranchSource for History {
    fn branches(&self) -> Result<Branches, BusError> {
        self.observed(|newest| {
            if let Some(table) = self.folds.branches() {
                return Ok(table);
            }
            let mut seen = self.seen.lock().map_err(|_| poisoned())?;
            if let Some((at, table)) = seen.as_ref() {
                if *at == newest {
                    return Ok(table.clone());
                }
            }
            let table = replay_branches_store(&self.store, RECORD_STREAM).map_err(|e| journal_error(&e))?;
            *seen = Some((newest, table.clone()));
            Ok(table)
        })
    }

    fn is_head(&self, head: &fid_types::Digest) -> Result<bool, BusError> {
        self.observed(|_| {
            let found = self.store.read(|conn| {
                let mut st = conn.prepare("SELECT 1 FROM entries WHERE stream = ?1 AND hash = ?2")?;
                st.exists([RECORD_STREAM, head.to_string().as_str()])
            });
            found.map_err(storage)
        })
    }
}

impl UndoSource for History {
    fn tree(&self) -> Result<UndoTree, UndoError> {
        let read =
            || undo_store(&self.store, RECORD_STREAM, |id, major| self.undoable.contains(&format!("{id}@{major}")));
        let tree = match &self.tree {
            Some(tree) => {
                tree.lock().map(|t| t.clone()).map_err(|_| UndoError::Storage("a lock is poisoned".to_string()))?
            }
            None => self.folds.tree().map_or_else(read, Ok)?,
        };
        Ok(tree.pass_over(|command| self.exports.contains(command)))
    }

    /// An agent undoes what it did on its own branch; every other session works on this branch.
    fn default_branch(&self, ctx: &HandlerCtx) -> Result<String, String> {
        Ok(ctx.commit_branch().or(ctx.review_branch()).unwrap_or(WORKING_BRANCH).to_string())
    }
}

impl HistorySource for History {
    fn lost_end(&self) -> Result<Option<LostEnd>, ReadError> {
        lost_end(&self.store, RECORD_STREAM)
    }

    fn verify(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        verify_whole_store(&self.store, RECORD_STREAM, opts)
    }

    fn list(&self, query: &ListQuery) -> Result<ListPage, ReadError> {
        let incomplete = self.damaged.then_some(damaged::INCOMPLETE);
        match list_store(&self.store, RECORD_STREAM, query) {
            // The library knows the branches that have an entry; a new one has none.
            Err(ReadError::UnknownBranch(name)) => {
                let exists = query.branch.as_ref().is_some_and(|b| self.branches().is_ok_and(|t| t.get(b).is_some()));
                if exists {
                    Ok(ListPage { headers: Vec::new(), next: None, incomplete })
                } else {
                    Err(ReadError::UnknownBranch(name))
                }
            }
            page => page.map(|page| ListPage { incomplete, ..page }),
        }
    }
}

impl DiffSource for History {
    fn diff(
        &self,
        branches: &Branches,
        source: &str,
        target: &str,
        opts: &DiffOptions,
    ) -> Result<BranchDiff, DiffError> {
        diff_store(&self.store, RECORD_STREAM, branches, source, target, opts)
    }
}

// ------------------------------------------------------------------ project state and view

/// The containers, the element tree and the values of the working branch. A copy shares what it leaves as it is.
#[derive(Clone)]
struct Held {
    operations: Arc<Vec<(Digest, Arc<Event>)>>,
    origins: Arc<BTreeMap<[u8; 32], EventOrigin>>,
    geometry: Arc<GeometryState>,
    containers: Arc<Containers>,
    tree: Arc<TreeState>,
    values: Arc<Values>,
    settings: Arc<crate::settings::Values>,
}

impl Held {
    /// Applies the events of one commit, whole or with an error.
    fn apply(&mut self, events: &[Event]) -> Result<(), BusError> {
        let mut tree = Vec::new();
        for e in events {
            let kind = e.type_id().as_str();
            if kind == CONTAINER_CREATED {
                let (id, entity) = container_of(e.body())?;
                if Arc::make_mut(&mut self.containers).insert(id, entity).is_some() {
                    return Err(invariant(&format!("container {id} already exists")));
                }
            } else if is_geometry_event(kind) {
                without_metadata(e)?;
                Arc::make_mut(&mut self.geometry).apply(e)?;
                if in_tree(kind) {
                    tree.push(e.clone());
                }
            } else if in_tree(kind) {
                without_metadata(e)?;
                if let Some((id, inputs)) = crate::depend::made_from(kind, e.body()) {
                    document::derive(Arc::make_mut(&mut self.geometry), id, inputs)?;
                }
                if kind == RUN_STAGE_OPENED {
                    for (kind, body) in crate::run_stage::stage_events(e.body()).map_err(|e| invariant(e.code()))? {
                        tree.push(Event::new(fid_bus::handler::EventType::new(kind)?, body));
                    }
                }
                tree.push(e.clone());
            } else if crate::settings::EVENTS.contains(&kind) {
                crate::settings::fold(Arc::make_mut(&mut self.settings), kind, e.body())?;
            } else if UNFOLDED_EVENTS.contains(&kind) {
                return Err(unfolded(kind));
            } else if PROJECT_OPERATIONS.contains(&kind) {
                checked_operation(e)?;
            }
        }
        if !tree.is_empty() {
            Arc::make_mut(&mut self.tree).apply_commit(&tree)?;
        }
        if tree.iter().any(|e| brings_value(e.type_id().as_str())) {
            let values = Arc::make_mut(&mut self.values);
            for e in &tree {
                add_value(values, e.type_id().as_str(), e.body())?;
            }
        }
        distinct(&self.containers, &self.tree, &self.geometry)
    }

    /// Notes the operations among the `events` of the entry with `hash`, which [`Held::apply`] leaves
    /// out because an event does not know its entry, nor who wrote it.
    fn note_operations(&mut self, hash: Digest, origin: &EventOrigin, events: &[Event]) -> Result<(), BusError> {
        let noted = |kind: &str| is_operation(kind) || kind == ELEMENTS_DELETED;
        for event in events.iter().filter(|e| noted(e.type_id().as_str())) {
            checked_operation(event)?;
            if event.type_id().as_str() == ELEMENTS_DELETED {
                crate::scan::check_deleted(&self.operations, event)?;
            }
            Arc::make_mut(&mut self.operations).push((hash, Arc::new(event.clone())));
            Arc::make_mut(&mut self.origins).insert(hash.0, origin.clone());
        }
        Ok(())
    }

    fn body(&self, id: &Uuid) -> Option<&CValue> {
        self.containers
            .get(id)
            .map(|(_, _, body)| body)
            .or_else(|| self.tree.tree().entity(id).map(|(_, body)| body))
            .or_else(|| self.geometry.body(id))
    }

    /// Every container with its body.
    fn contained(&self) -> impl Iterator<Item = (Uuid, &CValue)> {
        self.containers.iter().map(|(id, (_, _, body))| (*id, body))
    }

    /// The outputs of a commit that leads from `before` to this: the digest of every entity with
    /// another body, and the tombstone of every one that is gone.
    /// In ascending order of ID, which is the order of their texts.
    fn changed_from(&self, before: &Held) -> Result<Vec<OutputDigest>, BusError> {
        let mut out = BTreeMap::new();
        // A commit that leaves the tree or the containers alone shares them with the state before.
        let containers = (!Arc::ptr_eq(&self.containers, &before.containers)).then_some([self, before]);
        let tree = (!Arc::ptr_eq(&self.tree, &before.tree)).then_some([self, before]);
        let geometry = (!Arc::ptr_eq(&self.geometry, &before.geometry)).then_some([self, before]);
        let of = |i: usize| {
            let containers = containers.iter().flat_map(move |h| h[i].contained());
            containers
                .chain(tree.iter().flat_map(move |h| h[i].tree.tree().entities()))
                .chain(geometry.iter().flat_map(move |h| h[i].geometry.entities()))
        };
        for (id, body) in of(0) {
            if before.body(&id) != Some(body) {
                let bytes = to_canonical_bytes(body)
                    .map_err(|e| invariant(&format!("the body of {id} is not canonical: {e}")))?;
                out.insert(id, OutputDigest { entity: Some(id.to_string()), digest: digest_bytes(&bytes) });
            }
        }
        for (id, _) in of(1) {
            if self.body(&id).is_none() {
                out.insert(id, OutputDigest::deleted(id.to_string()));
            }
        }
        Ok(out.into_values().collect())
    }
}

struct Cell {
    held: Held,
    /// Commits between the start and the end of their staged fold: while one runs, the journal
    /// head may already include its entry and the state not yet.
    pending: usize,
    /// The head of the branch when a session that only reads last read the state.
    at: Digest,
    /// The state of each agent branch that a session of this bus works on.
    agents: BTreeMap<String, Held>,
}

/// Where the calls of a session commit: what the view of a call has to agree with.
struct Sessions {
    router: Arc<SessionRouter>,
    /// The branch of the bus.
    branch: String,
    table: Option<Arc<BranchHook>>,
}

impl Sessions {
    /// The agent branch that the session of `channel` works on, once it has committed to one. None
    /// for a session that works on the working branch: every other, and an agent that a person let
    /// write there (REQ-CORE.BUS.ROUTE-002).
    fn agent_branch(&self, channel: &dyn Channel) -> Result<Option<String>, BusError> {
        let Some(branch) = self.router.agent_branch_of(channel.session())? else { return Ok(None) };
        if let Some(table) = &self.table {
            let id = branch_session_id(channel.session())?;
            if table.branches()?.coediting(&self.branch).is_some_and(|allowed| allowed.contains(&id)) {
                return Ok(None);
            }
        }
        Ok(Some(branch.as_str().to_string()))
    }
}

/// The state behind every call of one project bus.
struct ProjectState {
    cell: Mutex<Cell>,
    journal: Arc<dyn RecordJournal>,
    branch: String,
    /// The head of the branch while it has no entry of its own.
    unborn: Digest,
    /// Where the state at the head, or an earlier one, is read back from.
    past: Option<Past>,
    /// Set when the project is open for reading: other processes write it then, and no commit hook
    /// tells of it. The lock keeps them out of a project that is open for writing.
    reads_only: bool,
    jobs: crate::JobPool,
    sessions: Option<Sessions>,
}

/// The entries of an open project and what never changes while it is open.
#[derive(Clone)]
struct Past {
    base: Arc<GeometryState>,
    store: Arc<Store>,
    namespace: Uuid,
    /// The ID that names the project to people.
    project: Uuid,
    identified: bool,
    left: Option<Arc<damaged::Left>>,
}

impl Past {
    fn tree(&self) -> Result<UndoTree, BusError> {
        self.left.as_ref().map_or_else(|| undo_tree(&self.store), |left| Ok(left.tree.clone()))
    }

    fn payloads_of(&self, path: &[fid_types::Digest]) -> Result<Vec<(String, String)>, BusError> {
        match &self.left {
            Some(left) => payloads_of(&self.store, &left.of(path)),
            None => payloads_of(&self.store, path),
        }
    }

    fn head_payloads(&self, branch: &str) -> Result<Vec<(String, String)>, BusError> {
        let Some(left) = &self.left else { return head_payloads(&self.store, branch) };
        match left.tree.head(branch) {
            Some(head) => self.payloads_of(&left.tree.path(&head).map_err(|e| undo_bus_error(&e))?),
            None => Ok(Vec::new()),
        }
    }

    /// The project at the head of `branch`.
    fn now(&self, branch: &str) -> Result<Held, BusError> {
        let folded = fold(&self.store, self.head_payloads(branch)?)?;
        if folded.identified != self.identified {
            return Err(BusError::Conflict(
                ConflictReason::HeadMoved,
                Detail::new("the project was given its identity since it was opened; open it again"),
            ));
        }
        folded.held(self.namespace, Arc::clone(&self.base))
    }

    /// The project after the commands of `path`, from the first one on.
    fn along(&self, path: &[fid_types::Digest]) -> Result<Held, BusError> {
        fold(&self.store, self.payloads_of(path)?)?.held(self.namespace, Arc::clone(&self.base))
    }

    /// The project at the entry `head`, whichever branch that is on.
    fn at(&self, head: &Digest) -> Result<Held, BusError> {
        let path = if *head == GENESIS_PREV {
            Vec::new()
        } else {
            let head = fid_types::Digest::from_bytes(head.0);
            self.tree()?.entry_path(head).map_err(|e| undo_bus_error(&e))?
        };
        let folded = fold(&self.store, self.payloads_of(&path)?)?;
        if folded.identified != self.identified {
            return Err(invariant("a branch of the project differs from the working branch in having an identity"));
        }
        folded.held(self.namespace, Arc::clone(&self.base))
    }

    /// The project after `event` on the working branch, if that is a promotion: what its source is at
    /// the head that was approved.
    fn promoted(&self, event: &Event) -> Result<Option<Held>, BusError> {
        let kind = event.type_id().as_str();
        if ![BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED].contains(&kind) {
            return Ok(None);
        }
        match PromoEvent::from_parts(kind, event.body()).map_err(|e| invariant(&e.detail()))? {
            PromoEvent::Promoted(p) if p.mode == Mode::FastForward => {
                self.at(&Digest(p.binding.source_head.to_bytes())).map(Some)
            }
            _ => Err(invariant("only a fast-forward promotion can be applied to the project state")),
        }
    }

    /// The project after the move `from` one state `to` another on `branch`, read again from the
    /// first command on. The caller holds the commit lock, so the journal stands still.
    fn after(&self, branch: &str, from: &Digest, to: &Digest) -> Result<Held, BusError> {
        let tree = self.tree()?;
        let state = |d: &Digest| fid_types::Digest::from_bytes(d.0);
        if tree.head(branch) != Some(state(from)) {
            return Err(invariant(&format!("{from} is not the state at the head of {branch}")));
        }
        let path = tree.path(&state(to)).map_err(|e| undo_bus_error(&e))?;
        let folded = fold(&self.store, self.payloads_of(&path)?)?;
        if folded.identified != self.identified {
            return Err(BusError::Precondition(
                PreconditionReason::False,
                Detail::new("the project got its identity in between; that cannot be undone or redone"),
            ));
        }
        folded.held(self.namespace, Arc::clone(&self.base))
    }
}

impl ProjectState {
    /// The head of the branch, with the state in `cell` that belongs to it.
    fn current(&self, cell: &mut Cell) -> Result<Digest, BusError> {
        for _ in 0..4 {
            let head = self.journal.branch_head(&self.branch)?.unwrap_or(self.unborn);
            let Some(past) = self.past.as_ref().filter(|_| self.reads_only && head != cell.at) else { return Ok(head) };
            (cell.held, cell.at) = (past.now(&self.branch)?, head);
        }
        Err(BusError::Conflict(
            ConflictReason::HeadMoved,
            Detail::new("the project is being written faster than it can be read; retry"),
        ))
    }

    /// The state that belongs to `head`, if that is the head of the working branch or of an agent
    /// branch held here, and no commit is being folded.
    fn held_at<'c>(&self, cell: &'c mut Cell, head: Digest) -> Result<Option<&'c Held>, BusError> {
        if cell.pending > 0 {
            return Ok(None);
        }
        if self.current(cell)? == head {
            return Ok(Some(&cell.held));
        }
        for (branch, held) in &cell.agents {
            if self.journal.branch_head(branch)? == Some(head) {
                return Ok(Some(held));
            }
        }
        Ok(None)
    }

    /// `before` after a commit of `events` on `branch`.
    fn after(&self, before: &Held, branch: &str, events: &[Event]) -> Result<Held, BusError> {
        if let ([event], Some(past)) = (events, &self.past) {
            if let Some(held) = past.promoted(event)? {
                if branch != self.branch {
                    return Err(invariant(&format!("a promotion into {branch}, not into {}", self.branch)));
                }
                return Ok(held);
            }
        }
        let mut after = before.clone();
        after.apply(events)?;
        Ok(after)
    }

    /// The state that a commit on `branch` changes. For an agent branch that is its own state or,
    /// before its first entry, that of the working branch, which it is forked from
    /// (REQ-CORE.BUS.ROUTE-001). Nothing could judge a commit that changes any other branch.
    fn base_of(&self, cell: &Cell, branch: &str) -> Result<Held, BusError> {
        if branch == self.branch {
            return Ok(cell.held.clone());
        }
        if let Some(held) = cell.agents.get(branch) {
            return Ok(held.clone());
        }
        let agent = BranchName::parse(branch).is_ok_and(|b| b.owner() == fid_journal::branch::Owner::Agent);
        match self.past.as_ref().filter(|_| agent) {
            Some(past) => match self.journal.branch_head(branch)? {
                Some(head) => past.at(&head),
                None => Ok(cell.held.clone()),
            },
            None => Err(invariant(&format!("the project state of {branch} is not held, only that of {}", self.branch))),
        }
    }
}

/// Every event that changes a project and is applied.
#[cfg(test)]
pub(crate) fn every_event() -> BTreeSet<String> {
    let Watch::Effects(mut kinds) = state_events() else { return BTreeSet::new() };
    kinds.extend(PROJECT_OPERATIONS.iter().map(|k| k.to_string()));
    kinds.extend(crate::settings::EVENTS.map(str::to_owned));
    for other in UNFOLDED_EVENTS.iter().chain(&[BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED]) {
        kinds.remove(*other);
    }
    kinds
}

/// The events that change project state, applied here or not.
fn state_events() -> Watch {
    let kinds = [CONTAINER_CREATED, "CadCollectionsChanged", "CadNominalsExtracted"]
        .into_iter()
        .chain(TREE_EVENTS)
        .chain(fid_construct_cmd::EVENTS)
        .chain(crate::interop::IMPORTS)
        .chain(document::EVENTS)
        .chain([BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED])
        .chain(UNFOLDED_EVENTS);
    Watch::Effects(kinds.map(str::to_string).collect())
}

/// What a commit changes, found by comparing the state before and after it. An index over other
/// entities is no output of its own ([`Tree::entities`]).
impl OutputSource for ProjectState {
    fn outputs(&self, branch: &str, events: &[Event]) -> Result<Vec<OutputDigest>, BusError> {
        if !state_events().matches(events) && !events.iter().any(|e| e.type_id().as_str() == "ProjectOperation") {
            return Ok(Vec::new());
        }
        let before = self.base_of(&*self.cell.lock().map_err(|_| poisoned())?, branch)?;
        let after = self.after(&before, branch, events)?;
        outputs_between(&before, &after, events)
    }
}

/// The outputs of a commit of `events` that leads from `before` to `after`: every entity that
/// changed, and what an operation says it made.
fn outputs_between(before: &Held, after: &Held, events: &[Event]) -> Result<Vec<OutputDigest>, BusError> {
    let mut outputs = after.changed_from(before)?;
    for event in events.iter().filter(|e| e.type_id().as_str() == "ProjectOperation") {
        let CValue::Obj(m) = event.body() else { continue };
        let Some(values) = m.get("project_outputs") else { continue };
        let CValue::Arr(items) = values else { return Err(invariant("bad project output list")) };
        for item in items {
            let CValue::Obj(row) = item else { return Err(invariant("bad project output")) };
            let (Some(CValue::Str(id)), Some(CValue::Str(hash))) = (row.get("element"), row.get("digest")) else {
                return Err(invariant("incomplete project output"));
            };
            let id = Uuid::parse(id).map_err(|_| invariant("invalid project output ID"))?;
            let digest = fid_types::Digest::parse(hash).map_err(|_| invariant("invalid project output digest"))?;
            outputs.push(OutputDigest { entity: Some(id.to_string()), digest: Digest(digest.to_bytes()) });
        }
    }
    outputs.sort_by(|a, b| a.entity.cmp(&b.entity));
    if outputs.windows(2).any(|w| w[0].entity == w[1].entity) {
        return Err(invariant("duplicate project output"));
    }
    Ok(outputs)
}

fn poisoned() -> BusError {
    invariant("the project state lock is poisoned")
}

impl crate::sources::RevisionSource for ProjectState {
    fn revision(&self, head: fid_types::Digest) -> Result<crate::sources::Revision, BusError> {
        let past = self.past.as_ref().ok_or_else(|| invariant("history unavailable"))?;
        // Follow logical parents through forks, undo and redo. Reading all
        // earlier rows in stream order would mix unrelated branches.
        let path = if head.to_bytes() == GENESIS_PREV.0 {
            vec![]
        } else {
            undo_tree(&past.store)?.entry_path(head).map_err(|e| undo_bus_error(&e))?
        };
        let history = fold(&past.store, payloads_of(&past.store, &path)?)?;
        let held = history.held(past.namespace, Arc::clone(&past.base))?;
        let (geometry, tree) = (Arc::clone(&held.geometry), Arc::clone(&held.tree));
        let view = Box::new(ProjectView::new(held, Digest(head.to_bytes())));
        Ok(crate::sources::Revision { view, tree, geometry })
    }
}

impl GeometryHost for ProjectState {
    fn snapshot(&self, view: &dyn StateView) -> Result<Arc<GeometryState>, BusError> {
        let mut cell = self.cell.lock().map_err(|_| poisoned())?;
        match self.held_at(&mut cell, view.head())? {
            Some(held) => Ok(Arc::clone(&held.geometry)),
            None => Err(BusError::Conflict(ConflictReason::HeadMoved, Detail::new("geometry snapshot has changed"))),
        }
    }
}

/// What a call sees of the project, and what its predicates see.
type CallInputs = (Box<dyn StateView>, Box<dyn PredContext>);
impl DecisionState for ProjectState {
    fn view(&self) -> Result<Box<dyn StateView>, BusError> {
        ProjectState::view(self)
    }
}

impl CallParts for ProjectState {
    fn roots_of(&self, who: &Principal, call: &BusCall) -> Result<Option<Box<dyn PredContext>>, BusError> {
        // Before the parameters are checked: what is lost would only be called unknown there.
        if let Some(why) = self.past.as_ref().and_then(|p| p.left.as_ref()?.refusal(&call.params)) {
            return Err(why);
        }
        crate::jobs::roots_of(&self.jobs, who, call)
    }

    fn inputs(&self, channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        let branch = self.sessions.as_ref().map(|s| s.agent_branch(channel)).transpose()?.flatten();
        let view = match branch {
            Some(branch) => self.agent_view(branch)?,
            None => self.view()?,
        };
        Ok((view, Box::new(crate::programs::CallRoots)))
    }

    fn inputs_of(
        &self,
        command: &fid_types::CommandId,
        channel: &dyn Channel,
    ) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        if fid_bus::route::is_promotion(command.name()) {
            return Ok((self.view()?, Box::new(crate::programs::CallRoots)));
        }
        self.inputs(channel)
    }

    /// An agent branch belongs to one session, so its state is not needed any more; it can be made
    /// again from the journal. What fails here only keeps memory.
    fn end_session(&self, channel: &dyn Channel) {
        let Some(sessions) = &self.sessions else { return };
        let branch = sessions.router.agent_branch_of(channel.session()).ok().flatten();
        if let (Some(branch), Ok(mut cell)) = (branch, self.cell.lock()) {
            cell.agents.remove(branch.as_str());
        }
        let _ = sessions.router.close_session(channel.session());
    }
}

impl ProjectState {
    /// The inputs of a call on the working branch.
    fn view_of_head(&self) -> Result<CallInputs, BusError> {
        Ok((self.view()?, Box::new(crate::programs::CallRoots)))
    }

    /// The state, unless a commit is being folded into it.
    fn settled(&self) -> Result<std::sync::MutexGuard<'_, Cell>, BusError> {
        let cell = self.cell.lock().map_err(|_| poisoned())?;
        if cell.pending > 0 {
            return Err(BusError::Conflict(
                ConflictReason::HeadMoved,
                Detail::new("a commit is being folded into the project state; retry"),
            ));
        }
        Ok(cell)
    }

    /// The state with the head it belongs to; `None` while a commit is being folded.
    fn at_rest(&self) -> Result<Option<(Held, Digest)>, BusError> {
        let mut cell = self.cell.lock().map_err(|_| poisoned())?;
        if cell.pending > 0 {
            return Ok(None);
        }
        let head = self.current(&mut cell)?;
        Ok(Some((cell.held.clone(), head)))
    }

    /// The state at the head of the branch.
    fn view(&self) -> Result<Box<dyn StateView>, BusError> {
        let mut cell = self.settled()?;
        let head = self.current(&mut cell)?;
        Ok(Box::new(ProjectView::new(cell.held.clone(), head)))
    }

    /// An agent sees the project with what it has done itself, on its own `branch`.
    fn agent_view(&self, branch: String) -> Result<Box<dyn StateView>, BusError> {
        let mut cell = self.settled()?;
        let head = self
            .journal
            .branch_head(&branch)?
            .ok_or_else(|| invariant(&format!("the agent branch {branch} has no entry")))?;
        let held = self.base_of(&cell, &branch)?;
        cell.agents.insert(branch, held.clone());
        Ok(Box::new(ProjectView::new(held, head)))
    }
}

/// One call's view: the containers, the element tree, the values by digest and the branch head.
struct ProjectView {
    held: Held,
    head: Digest,
    /// The alignments among the operations, looked up when a call names one.
    alignments: std::sync::OnceLock<BTreeMap<EntityId, CValue>>,
    /// The results of scan commands among the operations, likewise.
    scans: std::sync::OnceLock<BTreeMap<EntityId, CValue>>,
}

impl ProjectView {
    fn new(held: Held, head: Digest) -> ProjectView {
        ProjectView { held, head, alignments: std::sync::OnceLock::new(), scans: std::sync::OnceLock::new() }
    }
}

impl StateView for ProjectView {
    fn project_events(&self) -> &[(Digest, Arc<Event>)] {
        &self.held.operations
    }

    fn event_origin(&self, entry: &Digest) -> Option<&EventOrigin> {
        self.held.origins.get(&entry.0)
    }
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        if let Some((eid, kind, body)) = Uuid::parse(id.as_str()).ok().and_then(|u| self.held.containers.get(&u)) {
            if eid.as_str() == id.as_str() {
                return Some(EntityRef { id: eid, kind: kind.as_str(), body });
            }
        }
        if let Some((id, (kind, body))) = self.held.values.get_key_value(id) {
            return Some(EntityRef { id, kind, body });
        }
        self.held.tree.entity(id).or_else(|| self.held.geometry.entity(id)).or_else(|| {
            use crate::inspection::align::{entities, KIND};
            let operations = &self.held.operations;
            if let Some((id, body)) = self.alignments.get_or_init(|| entities(operations)).get_key_value(id) {
                return Some(EntityRef { id, kind: KIND, body });
            }
            let (id, body) = self.scans.get_or_init(|| crate::scan::made(operations)).get_key_value(id)?;
            Some(EntityRef { id, kind: crate::scan::MADE_KIND, body })
        })
    }

    fn is_element(&self, id: &EntityId) -> bool {
        self.held.tree.is_element(id)
            || Uuid::parse(id.as_str()).is_ok_and(|id| self.held.geometry.tree.contains_key(&id))
            || self.scans.get_or_init(|| crate::scan::made(&self.held.operations)).contains_key(id)
    }

    fn head(&self) -> Digest {
        self.head
    }

    fn setting(&self, key: &SettingKey) -> Option<CValue> {
        self.held.settings.get(key.as_str()).cloned()
    }
}

/// Applies every commit on the working branch to the project state.
struct StateHook {
    state: Arc<ProjectState>,
    displays: crate::Displays,
    initial: Arc<fid_view::named::Store>,
    namespace: Uuid,
}

impl CommitHook for StateHook {
    fn name(&self) -> &str {
        "fid-compose project state"
    }

    fn watch(&self) -> Watch {
        match state_events() {
            Watch::Effects(mut kinds) => {
                kinds.insert(HEAD_MOVED.to_string());
                kinds.extend(
                    PROJECT_OPERATIONS
                        .iter()
                        .chain(crate::gdt::EVENTS)
                        .chain(&crate::role::EXPORTS)
                        .copied()
                        .map(str::to_owned),
                );
                kinds.extend(crate::settings::EVENTS.map(str::to_owned));
                Watch::Effects(kinds)
            }
            all => all,
        }
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        let mut cell = self.state.cell.lock().map_err(|_| poisoned())?;
        cell.pending = cell.pending.checked_add(1).ok_or_else(|| invariant("too many pending commits"))?;
        Ok(Box::new(StagedState { hook: self, held: cell.held.clone(), agents: BTreeMap::new(), surviving: None }))
    }
}

/// The state after the entries of one commit.
struct StagedState<'a> {
    hook: &'a StateHook,
    held: Held,
    /// The states of the agent branches that the commit has entries on.
    agents: BTreeMap<String, Held>,
    surviving: Option<BTreeSet<String>>,
}

impl StagedFold for StagedState<'_> {
    fn precommit(&mut self, record: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        let header = record.header();
        let state = &self.hook.state;
        let working = header.branch == state.branch;
        let mut held = match self.agents.remove(&header.branch) {
            Some(held) => held,
            None if working => self.held.clone(),
            None => state.base_of(&*state.cell.lock().map_err(|_| poisoned())?, &header.branch)?,
        };
        if let HeaderBody::HeadMove(moved) = &header.body {
            let past = state.past.as_ref().ok_or_else(|| invariant("the project has no earlier states"))?;
            held = past.after(&header.branch, &moved.from, &moved.to)?;
        } else {
            held = state.after(&held, &header.branch, events)?;
            let origin = EventOrigin { principal: header.principal.kind, branch: header.branch.clone() };
            held.note_operations(record.hash(), &origin, events)?;
        }
        if !working {
            // What an agent proposes closes no viewport of the working branch.
            self.agents.insert(header.branch.clone(), held);
            return Ok(());
        }
        self.held = held;
        let layout = |e: &Event| {
            matches!(
                e.type_id().as_str(),
                "ViewportLayoutSet" | "NamedViewRestored" | BRANCH_PROMOTED | PROTECTED_BRANCH_PROMOTED
            )
        };
        if !matches!(&header.body, HeaderBody::HeadMove(_)) && !events.iter().any(layout) {
            return Ok(());
        }
        // Keep only viewports that survive every layout in this commit.
        // Closing and opening a pane with the same ID creates a new surface.
        let view = ProjectView::new(self.held.clone(), record.hash());
        let store = crate::views::snapshot(&view, &self.hook.initial)?;
        if let Some(open) = &mut self.surviving {
            open.retain(|id| store.viewports.contains_key(id));
        } else {
            self.surviving = Some(store.viewports.into_keys().collect());
        }
        Ok(())
    }

    fn install(self: Box<Self>) -> Result<(), BusError> {
        let mut cell = self.hook.state.cell.lock().map_err(|_| poisoned())?;
        if let Some(open) = &self.surviving {
            self.hook.displays.retain_open(self.hook.namespace, open)?;
        }
        cell.held = self.held.clone();
        cell.agents.extend(self.agents.iter().map(|(branch, held)| (branch.clone(), held.clone())));
        Ok(())
    }
}

impl Drop for StagedState<'_> {
    fn drop(&mut self) {
        // Installed or refused, the commit is over. A poisoned lock is left as it is: the
        // count then stays raised and every later call is refused (fail closed).
        if let Ok(mut cell) = self.hook.state.cell.lock() {
            cell.pending = cell.pending.saturating_sub(1);
        }
    }
}

// ------------------------------------------------------------------ journals

/// The Record Journal of a project opened read-only: reads its tail and heads, refuses every
/// append with `precondition/project_locked`.
struct ReadOnlyJournal(Arc<Store>);

/// The last entry `(seq, hash)` of the record stream, or of `branch` on it.
pub(crate) fn last_row(store: &Store, branch: Option<&str>) -> Result<Option<(i64, String)>, BusError> {
    store
        .read(|conn| match branch {
            None => {
                let mut st =
                    conn.prepare("SELECT seq, hash FROM entries WHERE stream = ?1 ORDER BY seq DESC LIMIT 1")?;
                let mut rows = st.query_map([RECORD_STREAM], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
                rows.next().transpose()
            }
            Some(b) => {
                let mut st = conn.prepare(
                    "SELECT seq, hash FROM entries WHERE stream = ?1 AND branch = ?2 ORDER BY seq DESC LIMIT 1",
                )?;
                let mut rows =
                    st.query_map([RECORD_STREAM, b], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
                rows.next().transpose()
            }
        })
        .map_err(storage)
}

fn head_of(store: &Store, branch: &str) -> Result<Digest, BusError> {
    last_row(store, Some(branch))?.map_or(Ok(GENESIS_PREV), |(_, hash)| entry_hash(&hash))
}

fn entry_hash(hash: &str) -> Result<Digest, BusError> {
    parse_digest(hash).ok_or_else(|| invariant("malformed entry hash"))
}

impl RecordJournal for ReadOnlyJournal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        match last_row(&self.0, None)? {
            None => Ok(None),
            Some((seq, hash)) => {
                let seq = u64::try_from(seq).map_err(|_| invariant("negative sequence"))?;
                Ok(Some((seq, entry_hash(&hash)?)))
            }
        }
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        match last_row(&self.0, Some(branch))? {
            None => Ok(None),
            Some((_, hash)) => Ok(Some(entry_hash(&hash)?)),
        }
    }

    fn append(&self, _req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        Err(AppendFailure {
            error: BusError::Precondition(
                PreconditionReason::ProjectLocked,
                Detail::new("the project is open read-only"),
            ),
            outcome: AppendOutcome::NotAppended,
        })
    }
}

/// The Record Journal of the no-project bus: empty, and every append is refused with
/// `precondition/no_project` and detail [`NO_PROJECT_OPEN`] (REQ-006).
struct NoProjectJournal;

impl RecordJournal for NoProjectJournal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        Ok(None)
    }

    fn branch_head(&self, _branch: &str) -> Result<Option<Digest>, BusError> {
        Ok(None)
    }

    fn append(&self, _req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        Err(AppendFailure {
            error: BusError::Precondition(PreconditionReason::NoProject, Detail::new(NO_PROJECT_OPEN)),
            outcome: AppendOutcome::NotAppended,
        })
    }
}

impl UndoSource for NoProjectJournal {
    fn tree(&self) -> Result<UndoTree, UndoError> {
        Err(UndoError::Storage(NO_PROJECT_OPEN.to_string()))
    }

    fn default_branch(&self, _: &HandlerCtx) -> Result<String, String> {
        Err(NO_PROJECT_OPEN.to_string())
    }
}

impl HistorySource for NoProjectJournal {
    fn lost_end(&self) -> Result<Option<LostEnd>, ReadError> {
        Err(ReadError::Storage(NO_PROJECT_OPEN.to_string()))
    }

    fn verify(&self, _: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        Err(ReadError::Storage(NO_PROJECT_OPEN.to_string()))
    }

    fn list(&self, _: &ListQuery) -> Result<ListPage, ReadError> {
        Err(ReadError::Storage(NO_PROJECT_OPEN.to_string()))
    }
}

impl DiffSource for NoProjectJournal {
    fn diff(&self, _: &Branches, _: &str, _: &str, _: &DiffOptions) -> Result<BranchDiff, DiffError> {
        Err(DiffError::Tampered(NO_PROJECT_OPEN.to_string()))
    }
}

/// Stands for a project's history where handlers are only counted ([`Composition::wired`]).
impl BranchSource for NoProjectJournal {
    fn branches(&self) -> Result<Branches, BusError> {
        Err(invariant(NO_PROJECT_OPEN))
    }

    fn is_head(&self, _head: &fid_types::Digest) -> Result<bool, BusError> {
        Err(invariant(NO_PROJECT_OPEN))
    }
}

/// The call inputs of the no-project bus: no entities, the empty head, no settings.
struct NoProjectParts(crate::JobPool);

struct EmptyView;

impl StateView for EmptyView {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }

    fn head(&self) -> Digest {
        GENESIS_PREV
    }

    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

impl CallParts for NoProjectParts {
    fn roots_of(&self, who: &Principal, call: &BusCall) -> Result<Option<Box<dyn PredContext>>, BusError> {
        crate::jobs::roots_of(&self.0, who, call)
    }

    fn inputs(&self, _channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        Ok((Box::new(EmptyView), Box::new(NoRoots)))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_program_event_is_a_project_operation() {
        for kind in fid_program_rec::state::program_events() {
            assert!(PROJECT_OPERATIONS.contains(&kind), "{kind}");
        }
        assert!(fid_run::bus::RUN_EVENTS.iter().all(|kind| PROJECT_OPERATIONS.contains(kind)));
    }

    /// D-099, 4: whoever adds an element type says whether a run may take over its value. Until then it
    /// may not.
    #[test]
    fn every_element_type_is_shareable_or_a_result() {
        const RESULTS: [&str; 6] = [
            "qif.document",
            "qif.entity",
            "relation.angle",
            "relation.length",
            "results.transcribed_result",
            "results.transcription_record",
        ];
        let types = element_types().unwrap();
        let all: Vec<&str> = types.types().map(|t| t.type_id()).collect();
        let mut listed: Vec<&str> = crate::run_stage::SHAREABLE.iter().chain(&RESULTS).copied().collect();
        listed.sort_unstable();
        assert_eq!(all, listed);
    }

    fn state() -> ProjectState {
        let tree = replay_tree(Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0001), &[]).unwrap();
        ProjectState {
            cell: Mutex::new(Cell {
                held: Held {
                    operations: Arc::new(Vec::new()),
                    origins: Arc::default(),
                    geometry: Arc::new(GeometryState::new(Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0001))),
                    containers: Arc::new(Containers::new()),
                    tree: Arc::new(tree),
                    values: Arc::new(Values::new()),
                    settings: Arc::default(),
                },
                pending: 0,
                at: GENESIS_PREV,
                agents: BTreeMap::new(),
            }),
            journal: Arc::new(NoProjectJournal),
            branch: WORKING_BRANCH.to_string(),
            unborn: GENESIS_PREV,
            past: None,
            reads_only: false,
            jobs: Default::default(),
            sessions: None,
        }
    }

    fn group(state: &ProjectState, id: &str) -> Event {
        let root = state.cell.lock().unwrap().held.tree.tree().root().to_string();
        let body = [("id", id), ("name", "g"), ("parent", root.as_str())];
        let body = body.into_iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect();
        Event::new(fid_bus::handler::EventType::new(GROUP_CREATED).unwrap(), CValue::Obj(body))
    }

    const ID: &str = "0190a3b2-0000-7000-8000-000000000001";

    /// REQ-021, REQ-023: no entry for another branch than the one whose state is held, unless it
    /// leaves the project as it is. No event today deletes an entity, so the two states are
    /// compared backwards for that.
    #[test]
    fn outputs_of_another_branch_and_of_a_deletion() {
        let s = state();
        let events = [group(&s, ID)];
        let err = s.outputs("agent/x/1", &events).unwrap_err();
        assert_eq!((err.code().as_str(), err.reason()), ("internal", "invariant_violated"));
        assert_eq!(s.outputs("agent/x/1", &[]).unwrap(), []);
        assert_eq!(s.outputs(WORKING_BRANCH, &events).unwrap().len(), 1);

        let before = s.cell.lock().unwrap().held.clone();
        let mut after = before.clone();
        after.apply(&events).unwrap();
        assert_eq!(before.changed_from(&after).unwrap(), [OutputDigest::deleted(ID)]);
    }

    /// D-076, 14: a state that is rebuilt from the journal tells who wrote each event, also an agent
    /// that a person let write to `main`.
    #[test]
    fn a_rebuilt_state_says_who_wrote_each_event() {
        use fid_journal::{AiAssistance, CommandDraft, DraftBody, EntryDraft, PrincipalDraft};
        use fid_types::{Determinism, PrincipalKind, SideEffect};
        let dir = std::env::temp_dir().join(format!("fid-origins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (location, lock) = ProjectLocation::create(&dir).unwrap();
        let journal = Journal::open(location, lock, RECORD_STREAM).unwrap();
        let kinds = [PrincipalKind::Human, PrincipalKind::Agent, PrincipalKind::Script];
        let mut parent = None;
        for kind in kinds {
            let event = fid_bus::handler::EventType::new("ProjectOperation").unwrap();
            let draft = EntryDraft {
                stream: RECORD_STREAM.into(),
                branch: WORKING_BRANCH.into(),
                logical_parent: parent,
                time: fid_journal::EntryTime { utc: "2026-12-22T00:00:00Z".into(), mono_ns: 1, sync: "s".into() },
                principal: PrincipalDraft { kind, identity: CValue::Str("x".into()), on_behalf_of: None },
                ai_assistance: AiAssistance::None,
                manifests: fid_journal::Manifests {
                    registry: Digest([1; 32]),
                    kernel: Digest([2; 32]),
                    kernel_state: None,
                },
                reason: None,
                human_assertion: None,
                agent_coedited: kind == PrincipalKind::Agent,
                promoted: None,
                body: DraftBody::Command(CommandDraft {
                    id: "demo.set".into(),
                    major: 1,
                    class: SideEffect::W2,
                    determinism: Determinism::D0,
                    seed: 1,
                    args: CValue::Null,
                    events: vec![Event::new(event, CValue::Obj(BTreeMap::new())).to_value()],
                    inputs: Vec::new(),
                    consumed_r1: Vec::new(),
                    outputs: Vec::new(),
                    algorithms: Vec::new(),
                    event_sources: Vec::new(),
                    replay: None,
                }),
            };
            parent = Some(journal.append(AppendRequest::new(draft)).unwrap());
        }
        drop(journal);
        let store = Store::open(&dir, OpenMode::Read).unwrap();
        let folded = fold(&store, head_payloads(&store, WORKING_BRANCH).unwrap()).unwrap();
        let namespace = Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0001);
        let held = folded.held(namespace, Arc::new(GeometryState::new(namespace))).unwrap();
        let view = ProjectView::new(held, parent.unwrap());
        let origins: Vec<_> = view.project_events().iter().map(|(e, _)| view.event_origin(e).unwrap()).collect();
        assert_eq!(origins.iter().map(|o| o.principal).collect::<Vec<_>>(), kinds);
        assert!(origins.iter().all(|o| o.branch == WORKING_BRANCH));
        assert_eq!(view.event_origin(&GENESIS_PREV), None);
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// GEO.TYPES.GIVEN: a commit and a replay of it give the same value under the same digest. It is
    /// no output of its own, and one with another digest than its own stops the replay (AC-6).
    #[test]
    fn the_value_of_a_point_set_is_found_by_its_digest() {
        let namespace = Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0001);
        let s = state();
        let held = s.cell.lock().unwrap().held.clone();
        let (root, stage) = (held.tree.tree().root().to_string(), held.tree.tree().active_stage().to_string());
        let value = given::point_set_value(&[[0.0021, 0.0, 1.0]]);
        let digest = fid_project::value_digest(&to_canonical_bytes(&value).unwrap()).as_str().to_string();
        let body = |digest: &str| {
            let text = [("digest", digest), ("id", ID), ("name", "p"), ("parent", &root), ("stage", &stage)];
            let mut o: BTreeMap<String, CValue> =
                text.into_iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect();
            o.insert("value".to_string(), value.clone());
            CValue::Obj(o)
        };
        let event = Event::new(fid_bus::handler::EventType::new(POINT_SET_CREATED).unwrap(), body(&digest));

        let mut after = held.clone();
        after.apply(std::slice::from_ref(&event)).unwrap();
        let changed = after.changed_from(&held).unwrap();
        // The element, and the list of the stages: the first stage that is added no longer takes the
        // place of the default stage, which holds data now.
        let list = held.tree.tree().stage_list_id().to_string();
        let changed: Vec<_> = changed.iter().filter_map(|o| o.entity.as_deref()).collect();
        assert!(changed.len() == 2 && changed.contains(&ID) && changed.contains(&list.as_str()), "{changed:?}");
        let replay = |body: CValue| {
            let tree = vec![vec![TreeEvent::new(POINT_SET_CREATED, body)]];
            Folded {
                operations: Vec::new(),
                origins: BTreeMap::new(),
                geometry: Vec::new(),
                containers: Containers::new(),
                tree,
                identified: false,
                settings: Default::default(),
            }
            .held(namespace, Arc::new(GeometryState::new(namespace)))
        };
        let replayed = replay(body(&digest)).unwrap();
        // What a handler gets that looks up the digest.
        let there = |held: &Held, digest: &str, value: &CValue| {
            let view = ProjectView::new(held.clone(), GENESIS_PREV);
            let id = EntityId::new(digest).unwrap();
            let found = view.entity(&id).unwrap();
            assert_eq!((found.id, found.kind, found.body), (&id, POINT_SET_VALUE_KIND, value));
        };
        for held in [&after, &replayed] {
            there(held, &digest, &value);
        }
        // Two commits: the value of the first one stays.
        let other = given::point_set_value(&[[1.0, 0.0, 0.0]]);
        let second = fid_project::value_digest(&to_canonical_bytes(&other).unwrap()).as_str().to_string();
        let CValue::Obj(mut more) = body(&second) else { panic!() };
        more.insert("id".to_string(), CValue::Str(ID.replace('1', "2")));
        more.insert("value".to_string(), other.clone());
        let commits = [body(&digest), CValue::Obj(more)].map(|b| vec![TreeEvent::new(POINT_SET_CREATED, b)]);
        let both = Folded {
            operations: Vec::new(),
            origins: BTreeMap::new(),
            geometry: Vec::new(),
            containers: Containers::new(),
            tree: commits.to_vec(),
            identified: false,
            settings: Default::default(),
        };
        let both = both.held(namespace, Arc::new(GeometryState::new(namespace))).unwrap();
        there(&both, &digest, &value);
        there(&both, &second, &other);
        // A fit of them has a value of its own kind (KRN.LSQ.CMD).
        let view = ProjectView::new(both.clone(), GENESIS_PREV);
        let call = [("element", ID), ("id", &ID.replace('1', "3")), ("name", "c")];
        let call = call.into_iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect();
        let mut none = fid_project::ReplaySource::new(Vec::new());
        let made =
            fid_fit_cmd::run_fit(&fid_fit_cmd::FITS[0], &view, &CValue::Obj(call), namespace, &mut none).unwrap();
        let mut fitted = both.clone();
        let fit = fid_bus::handler::EventType::new(&made.event_type).unwrap();
        fitted.apply(&[Event::new(fit, made.body.clone())]).unwrap();
        let (digest_of_fit, stored) = fid_fit_cmd::value_of(&made.body).unwrap();
        let view = ProjectView::new(fitted, GENESIS_PREV);
        let id = EntityId::new(digest_of_fit.as_str()).unwrap();
        let found = view.entity(&id).unwrap();
        assert_eq!((found.kind, found.body), (FEATURE_VALUE_KIND, stored));
        let wrong = format!("sha256:{}", "0".repeat(64));
        assert!(replay(body(&wrong)).is_err());
        assert!(held.clone().apply(&[Event::new(event.type_id().clone(), body(&wrong))]).is_err());
    }
}
