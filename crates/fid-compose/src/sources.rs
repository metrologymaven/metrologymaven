//! The handler sources, the pinned list of unwired command majors and their stubs
//! (REQ-AUTO.SURF.COMPOSE-001 .. -005).
//!
//! [`HANDLER_SOURCES`] has one entry per `fid_registry_build::SOURCES` entry, naming the same
//! crate in the same order. An entry registers its crate's handlers for an open project
//! ([`ProjectParts`]) and, optionally, for no project ([`FreeParts`]). Every manifest major no
//! entry registers is listed in [`UNWIRED`] with a reason, and gets a stub that fails with
//! `internal/invariant_violated` and detail `handler not wired: <name@major>`
//! ([`not_wired_detail`]). [`coverage`] is the check behind the coverage test: every major has
//! exactly one handler or one `UNWIRED` entry.
//!
//! On the no-project bus every major that no entry registers without a project gets a stub
//! that fails with `precondition/false` and detail [`NO_PROJECT_OPEN`].

use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_journal_cmd::{BranchSource, DiffSource, HistorySource, PromoteWiring, UndoSource};
use fid_project::Uuid;
use fid_project_cmd::SharedSource;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use crate::reads::{self, Commands};

/// The detail of every no-project stub (REQ-005).
pub const NO_PROJECT_OPEN: &str =
    "no project open; a person names one with `--project root:<root id>/<project>` when `fid` is started, or opens it in the app if the session goes through the app";

/// The detail of the stub of an unwired major (REQ-003).
pub fn not_wired_detail(id: &str) -> String {
    format!("handler not wired: {id}")
}

/// An isolated, pinned document fold, including untouched imported geometry.
pub struct Revision {
    pub view: Box<dyn StateView>,
    pub tree: Arc<fid_project_cmd::tree::TreeState>,
    pub geometry: Arc<fid_geo_cmd::geometry::bus::GeometryState>,
}

/// Project history for branch and entry-bound viewport reads.
pub trait RevisionSource: Send + Sync {
    fn revision(&self, head: fid_types::Digest) -> Result<Revision, BusError>;
}

/// What an entry's `project` registration gets from one open project.
#[derive(Clone)]
pub struct ProjectParts {
    /// Unavailable in registration-only coverage checks.
    pub revisions: Option<Arc<dyn RevisionSource>>,
    /// The host-owned scan snapshot and project store. Absent only when checking coverage.
    pub scan: Option<Arc<crate::scan::Host>>,
    /// Read the tree at this call's exact head for staged document imports.
    pub tree: Option<crate::TreeSnapshot>,
    /// Committed CAD state at the bus view head.
    pub geometry: Arc<dyn fid_geo_cmd::geometry::bus::GeometryHost>,
    /// The project namespace (the identity record's, or the layout UUID of a project whose
    /// Record Journal is empty).
    pub namespace: Uuid,
    /// The ID that names the project to people and in reports: the identity record's, or the layout
    /// UUID. A copy made by save-as has another one, but the same namespace.
    pub project: Uuid,
    /// The observation source of new IDs (the system clock and the OS CSPRNG).
    pub ids: SharedSource,
    /// The working branch calls commit to.
    pub branch: String,
    /// The branch table of the project's journal.
    pub branches: Arc<dyn BranchSource>,
    /// What two branches of that journal differ in.
    pub diffs: Arc<dyn DiffSource>,
    /// The entries of that journal.
    pub history: Arc<dyn HistorySource>,
    /// Full verified entries for the proposal history.
    pub entries: Arc<dyn fid_inbox::EntrySource>,
    /// What the open project has read of its journal; none without a project.
    pub seen: Option<Arc<crate::seen::Seen>>,
    /// The states that those entries lead through.
    pub undo: Arc<dyn UndoSource>,
    /// What replays that journal. None on the bus that a replay runs its commands on.
    pub replay: Option<Arc<dyn fid_journal_cmd::ReplaySource>>,
    /// What the reads get, with a project as without one.
    pub free: FreeParts,
}

impl fmt::Debug for ProjectParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectParts")
            .field("namespace", &self.namespace)
            .field("branch", &self.branch)
            .finish_non_exhaustive()
    }
}

/// What an entry's `free` registration gets when no project is open: the composition's own
/// manifest. The other reads ([`crate::reads`]) need only what is built into the program.
#[derive(Debug, Clone)]
pub struct FreeParts {
    pub displays: crate::views::interactive::Displays,
    pub inspection: Arc<crate::inspection::Inputs>,
    /// Whether the host supplied `inspection`; no entry holds it (D-076).
    pub(crate) host_inspection: bool,
    pub(crate) catalog_path: Option<std::path::PathBuf>,
    /// Set only by project composition, never from command parameters.
    pub project_root: Option<Arc<std::path::PathBuf>>,
    /// Initial viewport state provided by the host.
    pub viewport: Arc<fid_view::named::Store>,
    pub roots: Arc<fid_bus::policy::fs::Roots>,
    pub commands: Arc<Commands>,
    /// The org recording policy the capture commands ask first.
    pub capture_policy: fid_capture::rec::policy::RecordingPolicy,
    /// Makes the encoder for videos, in a host that has one.
    pub video_encoder: Option<crate::capture::VideoEncoder>,
    /// The recording of the open project.
    pub live: crate::capture::session::Live,
    pub(crate) life: crate::lifecycle::LifeParts,
    /// The version of the program, for session headers and for the texts that name it. A handler asks
    /// [`crate::observe::program_version`], because a replay has the recorded one.
    pub(crate) version: Arc<str>,
}

/// Registers a crate's handlers for an open project.
pub type ProjectRegister = fn(&mut HandlerSet, &ProjectParts) -> Result<(), BusError>;
/// Registers a crate's handlers for the no-project bus.
pub type FreeRegister = fn(&mut HandlerSet, &FreeParts) -> Result<(), BusError>;

/// One crate of `fid_registry_build::SOURCES` and its handler registrations.
#[derive(Clone, Copy)]
pub struct HandlerSource {
    /// The crate name, as in `fid_registry_build::SOURCES`.
    pub krate: &'static str,
    /// Its handlers for an open project.
    pub project: ProjectRegister,
    /// Its handlers for the no-project bus, if any.
    pub free: Option<FreeRegister>,
}

impl fmt::Debug for HandlerSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandlerSource").field("krate", &self.krate).field("free", &self.free.is_some()).finish()
    }
}

/// A crate none of whose majors is wired yet: every one is in [`UNWIRED`].
fn none(_set: &mut HandlerSet, _parts: &ProjectParts) -> Result<(), BusError> {
    Ok(())
}

/// `fid-construct-cmd`: the six construction operations (`KRN.CONS.OPS.CMD`), the lengths and angles
/// between two features (`KRN.CONS.REL.CMD`), the fit through centres (`KRN.CONS.ELEM.FITC`) and the five builds by
/// definition (`KRN.CONS.ELEM.PRIM`), all W2.
fn construct_cmd(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    fid_construct_cmd::register(set, parts.namespace, &parts.ids)?;
    crate::inspection::compound(set, parts)
}

/// `fid-fit-cmd`: the least-squares fits (`KRN.LSQ.CMD`, W2).
fn fit_cmd(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    fid_fit_cmd::register(set, parts.namespace, &parts.ids)
}

/// Point creation, inline NURBS operations and the journal-backed CAD document.
fn geo_cmd(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    crate::scan::chunks(set, parts)?;
    fid_geo_cmd::given::register(set, parts.namespace, &parts.ids)?;
    fid_geo_cmd::nurbs_cmds::register(set)?;
    fid_geo_cmd::geometry::bus::register(set, parts.namespace, &parts.ids, &parts.branch, Arc::clone(&parts.geometry))
}

/// `fid-project-cmd`: every command of the crate: the containers (`CORE.PRJ.CONT.HIER`), the stages
/// (`CORE.PRJ.STAGE.MODEL`, `.SWITCH`), the groups, moves, names and visibility of the element tree
/// (`CORE.PRJ.TREE.GROUP`), its two queries (`CORE.PRJ.TREE.QUERY`) and the project lifecycle
/// (`CORE.PRJ.CONT.LIFE`).
fn project_cmd(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let scans = parts.scan.clone().map(|host| -> fid_project_cmd::query::ScanResults {
        Arc::new(move |view, check, ctx| crate::scan::list(&host, view, check, ctx.cancel()))
    });
    fid_project_cmd::register_with(set, parts.namespace, &parts.ids, scans)?;
    crate::lifecycle::project(set, parts)
}

/// `fid-journal`: its branch commands, the diff, the two reads of the whole journal and undo,
/// whose handlers are in `fid-journal-cmd`.
/// Promotion has no rebaser and no check of a human assertion yet, so a promotion that is no
/// fast-forward and one into a protected branch are refused with `capability_missing`. Superseding
/// lacks its source.
fn journal_cmd(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    fid_journal_cmd::register(set, &parts.branches)?;
    fid_journal_cmd::register_diff(set, &parts.branches, &parts.diffs)?;
    fid_journal_cmd::register_promote(set, &parts.branches, &parts.diffs, &PromoteWiring::default())?;
    fid_journal_cmd::register_history(set, &parts.history)?;
    fid_journal_cmd::register_undo(set, &parts.undo)?;
    fid_journal_cmd::register_replay(set, parts.replay.as_ref())
}

fn mig(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    reads::mig(set, &parts.free.roots)?;
    crate::quality::declare(set, &parts.free)?;
    crate::interop::forms(set, parts)
}

const fn src(krate: &'static str, project: ProjectRegister) -> HandlerSource {
    HandlerSource { krate, project, free: None }
}

/// A crate whose handlers are reads of what is built into the program, with a project or without.
macro_rules! reads {
    ($krate:literal, $register:expr) => {
        HandlerSource {
            krate: $krate,
            project: |set, parts| $register(set, &parts.free),
            free: Some(|set, parts| $register(set, parts)),
        }
    };
}

/// One entry per `fid_registry_build::SOURCES` entry, same crates, same order (REQ-001).
pub const HANDLER_SOURCES: [HandlerSource; 49] = [
    HandlerSource {
        krate: "fid-accept",
        project: |set, parts| crate::quality::accept(set, &parts.free, true),
        free: Some(|set, parts| crate::quality::accept(set, parts, false)),
    },
    src("fid-agent", crate::proposals::agent),
    src("fid-align", crate::inspection::align::register),
    src("fid-bus", crate::requests::register),
    src("fid-capture", crate::capture::register),
    src("fid-catalog", crate::inspection::catalog),
    src("fid-construct-cmd", construct_cmd),
    src("fid-dec", crate::decisions::register),
    src("fid-dep", none),
    reads!("fid-doctor", |set, _| crate::doctor::register(set)),
    src("fid-esig", none),
    src("fid-fit-cmd", fit_cmd),
    src("fid-geo-cmd", geo_cmd),
    src("fid-hal-runtime", none),
    src("fid-inbox", crate::proposals::inbox),
    src("fid-io-cad", crate::interop::formats::cad),
    src("fid-io-cad-export", crate::quality_io::cad),
    src("fid-io-cloud", crate::interop::formats::clouds),
    HandlerSource {
        krate: "fid-io-formats",
        project: crate::interop::formats::generic,
        free: Some(|set, parts| crate::interop::formats::listings(set, &parts.roots)),
    },
    HandlerSource { krate: "fid-io-mesh", project: crate::quality_io::mesh, free: Some(crate::quality_io::score) },
    src("fid-io-res", crate::interop::results),
    src("fid-jobs", none),
    src("fid-journal", journal_cmd),
    HandlerSource { krate: "fid-mig", project: mig, free: Some(|set, parts| reads::mig(set, &parts.roots)) },
    reads!("fid-ors", crate::uncertainty::suites),
    src("fid-overlay", crate::scan::overlay),
    src("fid-pick", crate::views::interactive::picks),
    src("fid-pkg", crate::package::register),
    src("fid-profile-cmd", none),
    src("fid-program", crate::programs::check),
    src("fid-program-rec", crate::programs::records),
    HandlerSource { krate: "fid-project-cmd", project: project_cmd, free: Some(crate::lifecycle::free) },
    src("fid-qif", crate::interop::qif),
    src("fid-qual", none),
    HandlerSource { krate: "fid-rdl", project: crate::refdata::project, free: Some(crate::refdata::register) },
    reads!("fid-registry", |set, parts: &FreeParts| reads::registry(set, &parts.commands, &parts.roots)),
    src("fid-report", crate::inspection::report),
    src("fid-report-forms", crate::inspection::forms),
    src("fid-report-out", crate::reporting::exports),
    src("fid-run", crate::programs::runs),
    src("fid-scan-cmd", crate::scan::commands),
    src("fid-scan-cpt", crate::scan::points::commands),
    src("fid-scan-preview", crate::scan::preview),
    src("fid-stats-cmd", none),
    src("fid-store", none),
    HandlerSource { krate: "fid-unc", project: crate::uncertainty::models, free: Some(|set, _| reads::unc(set)) },
    src("fid-unc-fit", |set, parts| fid_unc_fit::register(set, parts.namespace)),
    src("fid-unc-inst", crate::uncertainty::instruments),
    src("fid-view", crate::views::register),
];

/// The manifest majors with no handler yet, as `(name@major, reason)`, sorted by command
/// (REQ-003). Removing an entry is part of the change that wires its handler.
pub const UNWIRED: &[(&str, &str)] = &[
    ("device.show_devices@1", "no handler in fid-hal-runtime"),
    ("geo.apply_transform@1", "no handler in fid-geo-cmd"),
    ("geo.build_index@1", "no handler in fid-geo-cmd"),
    ("geo.combine_selection@1", "no handler in fid-geo-cmd"),
    ("geo.convert_units@1", "no handler in fid-geo-cmd"),
    ("geo.create_frame@1", "no handler in fid-geo-cmd"),
    ("geo.create_selection@1", "no handler in fid-geo-cmd"),
    ("geo.delete_frame@1", "no handler in fid-geo-cmd"),
    ("geo.describe_element@1", "no handler in fid-geo-cmd"),
    ("geo.describe_selection@1", "no handler in fid-geo-cmd"),
    ("geo.grow_selection@1", "no handler in fid-geo-cmd"),
    ("geo.query_box@1", "no handler in fid-geo-cmd"),
    ("geo.query_knn@1", "no handler in fid-geo-cmd"),
    ("geo.query_radius@1", "no handler in fid-geo-cmd"),
    ("geo.resolve_selection@1", "no handler in fid-geo-cmd"),
    ("geo.resolve_transform@1", "no handler in fid-geo-cmd"),
    ("geo.set_transform@1", "no handler in fid-geo-cmd"),
    ("job.cancel_job@1", "no handler in fid-jobs"),
    ("job.list_jobs@1", "no handler in fid-jobs"),
    ("job.show_status@1", "no handler in fid-jobs"),
    ("job.wait_job@1", "no handler in fid-jobs"),
    ("journal.supersede_record@1", "no supersession adapter yet"),
    ("migrate.generate_coverage@1", "no handler in fid-mig"),
    ("project.set_recompute_mode@1", "no handler in fid-dep"),
    ("project.show_dependencies@1", "no handler in fid-dep"),
    ("report.add_balloon@1", "no handler in fid-report"),
    ("report.add_char_balloon@1", "no handler in fid-report"),
    ("report.add_drawing_balloon@1", "no handler in fid-report"),
    ("report.align_block_layout@1", "no project report layout adapter yet"),
    ("report.carry_drawing_balloon@1", "no handler in fid-report"),
    ("report.check_gauge@1", "no handler in fid-report"),
    ("report.enter_reading@1", "no handler in fid-report"),
    ("report.enter_series_reading@1", "no handler in fid-report"),
    ("report.export_balloon_pack@1", "no handler in fid-report"),
    ("report.generate_fai@1", "no project FAI, balloon register and run snapshot adapter yet"),
    ("report.group_block_layout@1", "no project report layout adapter yet"),
    ("report.list_balloon@1", "no handler in fid-report"),
    ("report.list_drawing_balloon@1", "no handler in fid-report"),
    ("report.list_reading@1", "no handler in fid-report"),
    ("report.move_balloon@1", "no handler in fid-report"),
    ("report.move_block_layout@1", "no handler in fid-report"),
    ("report.order_block_layout@1", "no project report layout adapter yet"),
    ("report.propose_balloons@1", "no handler in fid-report"),
    ("report.relink_balloon@1", "no handler in fid-report"),
    ("report.remove_balloon@1", "no handler in fid-report"),
    ("report.renumber_balloon@1", "no handler in fid-report"),
    ("report.set_break_block_layout@1", "no project report layout adapter yet"),
    ("report.set_chart_block@1", "no project chart provider and report backend adapter yet"),
    ("report.set_drawing_balloon@1", "no handler in fid-report"),
    ("report.set_page_layout@1", "no handler in fid-report"),
    ("report.set_size_drawing_balloon@1", "no handler in fid-report"),
    ("report.set_view_block@1", "no project capture index and report backend adapter yet"),
    ("report.show_page_layout@1", "no handler in fid-report"),
    ("report.void_reading@1", "no handler in fid-report"),
    ("settings.list_values@1", "no handler in fid-store"),
    ("settings.reset_value@1", "no handler in fid-store"),
    ("settings.set_admin_value@1", "no handler in fid-store"),
    ("settings.set_telemetry_consent@1", "no handler in fid-store"),
    ("settings.set_value@1", "no handler in fid-store"),
    ("settings.show_privacy@1", "no handler in fid-store"),
    ("sign.list_meanings@1", "no handler in fid-esig"),
    ("sign.set_profile@1", "no profile source adapter yet"),
    ("sign.show_profile@1", "no profile source adapter yet"),
    ("stats.build_chart@1", "no project data-set reader adapter yet"),
    ("stats.build_control_chart@1", "no project data-set reader adapter yet"),
    ("stats.compare_parts@1", "no project data-set reader adapter yet"),
    ("stats.compare_reference@1", "no project data-set reader adapter yet"),
    ("stats.compute_capability@1", "no project data-set reader adapter yet"),
    ("stats.compute_dataset@1", "no project data-set reader adapter yet"),
    ("stats.compute_limits@1", "no project data-set reader adapter yet"),
    ("stats.compute_summary@1", "no project data-set reader adapter yet"),
    ("stats.exclude_dataset@1", "no project data-set store adapter yet"),
    ("stats.freeze_limits@1", "no project frozen-limits store adapter yet"),
    ("stats.list_dashboard@1", "no project dashboard store adapter yet"),
    ("stats.list_dataset@1", "no project data-set store adapter yet"),
    ("stats.open_dashboard@1", "no project dashboard store adapter yet"),
    ("stats.reinclude_dataset@1", "no project data-set store adapter yet"),
    ("stats.save_dashboard@1", "no project dashboard store adapter yet"),
    ("stats.save_dataset@1", "no project data-set store adapter yet"),
    ("stats.step_dataset@1", "no project data-set reader adapter yet"),
    ("stats.unfreeze_limits@1", "no project frozen-limits store adapter yet"),
    ("validate.show_record@1", "no handler in fid-qual"),
];

/// The stub of an unwired major (REQ-003).
pub(crate) struct Unwired(pub(crate) String);

impl Handler for Unwired {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(HandlerError::Refused(BusError::Internal(
            InternalReason::InvariantViolated,
            Detail::new(&not_wired_detail(&self.0)),
        )))
    }
}

/// The stub of a major on the no-project bus (REQ-005).
pub(crate) struct NoProject;

impl Handler for NoProject {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(HandlerError::Refused(BusError::Precondition(PreconditionReason::NoProject, Detail::new(NO_PROJECT_OPEN))))
    }
}

/// The coverage check (REQ-004): every major of `majors` has exactly one handler in `handled`
/// or one entry in `unwired`, and every `unwired` entry names a major of `majors` with no
/// handler, once, in sorted order. Returns one finding per problem, each naming the major;
/// empty when the composition is covered.
pub fn coverage(majors: &BTreeSet<String>, handled: &BTreeSet<String>, unwired: &[(String, String)]) -> Vec<String> {
    let mut findings = Vec::new();
    let mut listed = BTreeSet::new();
    let mut previous: Option<&str> = None;
    for (id, reason) in unwired {
        if previous.is_some_and(|p| p >= id.as_str()) {
            findings.push(format!("{id}: UNWIRED is not sorted or lists it twice"));
        }
        previous = Some(id);
        if reason.is_empty() {
            findings.push(format!("{id}: UNWIRED entry has no reason"));
        }
        if !majors.contains(id) {
            findings.push(format!("{id}: UNWIRED entry is not a major of the manifest in force"));
        }
        if handled.contains(id) {
            findings.push(format!("{id}: UNWIRED entry has a handler"));
        }
        listed.insert(id.clone());
    }
    for id in majors {
        if !handled.contains(id) && !listed.contains(id) {
            findings.push(format!("{id}: no handler and no UNWIRED entry"));
        }
    }
    for id in handled {
        if !majors.contains(id) {
            findings.push(format!("{id}: a handler is registered for a major the manifest does not hold"));
        }
    }
    findings
}

/// [`UNWIRED`] as owned pairs.
pub fn unwired_list() -> Vec<(String, String)> {
    UNWIRED.iter().map(|(id, reason)| ((*id).to_string(), (*reason).to_string())).collect()
}
