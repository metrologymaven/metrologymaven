//! One open project in the shell: its bus, its panels, the scene and the camera
//! (REQ-VIZ.SHELL.DOCK.WINDOW-001, -002, -006, -008).
use crate::details::{self, Selected, DETAILS_PANEL_ID};
use crate::dialog::{self, Dialogs, Step};
use crate::files::FILES_PANEL_ID;
use crate::findings::FINDINGS_PANEL_ID;
use crate::fits;
use crate::guide::Offered;
use crate::input::{Key, Mods};
use crate::notice::{Does, Next, NOTICE_PANEL_ID};
use crate::paint::{paint_window, Fonts, Frame, Hit, Layers, Look, PanelContent, Pattern, Rect, Stands, Target};
use crate::place::{self, Read};
use crate::remove::REMOVE_PANEL_ID;
use crate::start::START_PANEL_ID;
use crate::view3d::View3d;
use crate::worker::{Worker, WorkerPort};
use crate::DesktopError;
use crate::{names, triad, worst};
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{
    DisplayFrame, Displays, Extreme, HostError, InProcessHost, KeyRow, Moves, ProjectRef, MAP_BACKGROUND,
    NEIGHBOUR_COLOUR, NO_DATA_COLOURS,
};
use fid_geo_frame::{FrameId, FrameTree};
use fid_overlay::cmap::metal;
use fid_render::scene::idtab::Slot;
use fid_render::shade::real::{self, Instead};
use fid_shell::{
    Args, AxTree, Catalog, CatalogSet, CatalogUiText, DockArea, DockHost, DockTree, ElementState, ElementTree,
    EntityRef, FixActivation, FixContext, LanguageTag, MessageId, PanelDecl, PanelHost, PanelId, PanelScaleContext,
    PanelUi, ProblemSeverity, ProblemsPanel, RailSpec, ResultOutcome, ResultRow, ResultsPanel, Rgb8, ScriptFontTable,
    SelectMode, ShellBus, SplitAxis, StatusBar, ThemeId, ThemeRuntime, ThemeSetting, TreeRowModel, UiNode, UiNumber,
    UiStyleToken, UiText, WhyPanel, WidgetId, WindowRect, WorkflowRail, EXPLAIN_RESULT_CMD, PROBLEMS_PANEL_ID,
    RAIL_PANEL_ID, RESULTS_PANEL_ID, TREE_PANEL_ID, WHY_PANEL_ID,
};
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::{CommandId, Digest};
use fid_uuid::Uuid;
use fid_view::draw::{dot, sub, unit, Id, MeshDisplayMode, Point, Scene};
use fid_view::nav::{fit_camera, BoundingSphere, CameraController, StdView};
use fid_view::state::{default_view_state, Camera, ViewState};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The panel with the 3D view.
pub const VIEWPORT_PANEL_ID: &str = "viz.viewport";
/// The viewport whose frames the bus publishes.
pub(crate) const VIEWPORT: &str = "main";
/// The ID of the colour key at a place in the list, and the start of the IDs of its lines.
fn key_id(at: usize) -> String {
    if at == 0 {
        "key".into()
    } else {
        format!("key_{}", at + 1)
    }
}
const HIGHLIGHT_CMD: &str = "view.highlight@1";
const CREATE_REPORT_CMD: &str = "report.create_report@1";
const EXPORT_PDF_CMD: &str = "report.export_pdf@1";
const READOUT_CMD: &str = "view.get_readout@1";
/// Physical pixels that a drag turns by one radian.
const PIXELS_PER_RADIAN: f64 = 220.;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
fn msg(id: &str) -> Result<MessageId, DesktopError> {
    Ok(MessageId::parse(id)?)
}
fn panel(id: &str) -> Result<PanelId, DesktopError> {
    Ok(PanelId::parse(id)?)
}

/// What the viewport panel shows besides the scene.
#[derive(Debug, Clone, Default)]
struct ViewportChrome {
    mode: MeshDisplayMode,
    cpu: bool,
    empty: bool,
    /// Only one part is there, and every step needs two.
    alone: bool,
    /// Why something of the project is not in the view, when it cannot be drawn.
    not_drawn: Option<String>,
    /// How many things the host has to tell.
    remarks: usize,
    /// Whether the elements behind a coloured surface are shown; none where there are none.
    reference: Option<bool>,
    /// Why the scene cannot be drawn.
    fault: Option<String>,
    /// The deviation whose place cannot be seen from any direction that was tried.
    hidden: Option<String>,
    /// A search for a direction runs.
    searching: bool,
    /// The last refresh failed: the panels show the project as it was before.
    stale: bool,
    /// The project was opened only to look at it.
    read_only: bool,
    /// There is a way to the other projects.
    has_home: bool,
    /// The deviation fields whose colours are shown.
    keys: Vec<Key3d>,
    /// What is drawn without a colour map beside something that has one: a target, and anything else.
    neighbour: [bool; 2],
    /// The same for what is selected, which has a colour of its own.
    selected: bool,
    /// The realistic look is chosen, why it is not drawn, and whether it waits until the part stands still.
    realistic: bool,
    look: (Option<&'static str>, bool),
    /// The measuring look is drawn while the part is turned.
    look_waits: bool,
    /// The viewport is too small for a key.
    key_missing: bool,
    /// How little of the keys is on show, see [`KEY_LEVELS`].
    key_level: u8,
    /// What runs, for how many seconds, and whether it can be cancelled.
    running: Option<(String, u64, bool)>,
    /// Something was asked for that must wait for that command.
    wait: bool,
    /// The window closes when nothing runs any more.
    closing: bool,
}

impl ViewportChrome {
    /// Whether the picture has the realistic look, and not the measuring one in its place.
    fn is_realistic(&self) -> bool {
        self.realistic && !self.cpu && self.look.0.is_none() && !self.look_waits
    }
}

/// The key of a colour map.
#[derive(Debug, Clone, PartialEq)]
struct Key3d {
    /// The realistic look may darken its colours a little where the sky is hidden.
    hollows: bool,
    element: String,
    field: String,
    /// The names in the tree of the scan and of the field.
    scan: String,
    name: String,
    /// The same for the title, cut where they are too long.
    short_scan: String,
    short_name: String,
    unit: &'static str,
    rows: Vec<KeyRow>,
    no_data: u64,
    /// Those that were not judged because nothing of the target was found near them, and how far was looked, as
    /// text.
    not_judged: Option<(u64, String)>,
    /// What it was compared with has an edge, where no value has a sign.
    unsigned_edge: bool,
    /// Another part on show has another scale.
    other_scale: bool,
    /// The field colours a surface, not points.
    surface: bool,
    /// Lines of the nominal shape are drawn on it.
    nominal: bool,
    /// The tolerance limits, or none when none were given.
    limits: Option<[Option<String>; 2]>,
    /// How many of all samples are outside the limits, when there are any.
    outside: Option<[u64; 2]>,
    /// The alignment of the comparison has changed since, and whether there were doubts about it.
    outdated: bool,
    doubtful: bool,
    /// It was made without an alignment.
    no_fit: bool,
    /// There is a newer alignment of the two, and whether that is only a rough move.
    newer_fit: Option<bool>,
    /// Distances were taken straight out from the target, and not to its nearest place.
    straight: bool,
    /// It was compared with a target, and not with another scan.
    against_target: bool,
    /// The highest and the lowest deviation as text, and their places.
    extremes: Vec<(String, Extreme)>,
}

/// Tells the shapes of one scene and their places from those of another. Colours are not in it: those of a
/// selection may follow later, and those of a map are in the keys.
fn fingerprint(scene: &Scene) -> u64 {
    let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23);
    let at = |h: u64, p: [f64; 3]| p.iter().fold(h, |h, v| mix(h, v.to_bits()));
    let id = |h: u64, id: &Uuid| id.as_bytes().iter().fold(h, |h, v| mix(h, (*v).into()));
    let h = scene.meshes.iter().fold(0xcbf2_9ce4_8422_2325, |h, m| {
        let h = m.vertices.iter().fold(id(h, &m.entity), |h, v| at(h, v.position));
        mix(h, m.triangles.len() as u64)
    });
    let h = scene.points.iter().fold(h, |h, (e, all)| all.iter().fold(id(h, e), |h, p| at(h, p.position)));
    scene.lines.iter().fold(h, |h, l| l.segments.iter().fold(h, |h, s| s.ends.iter().fold(h, |h, p| at(h, *p))))
}

/// Whether two sets of keys stand for the same colours on the same elements.
fn same_colours(a: &[Key3d], b: &[Key3d]) -> bool {
    let of = |k: &Key3d| (k.element.clone(), k.field.clone(), k.rows.clone(), k.outdated, k.newer_fit);
    a.iter().map(of).eq(b.iter().map(of))
}

/// What of a scene can hide a place: its bodies and their sizes. Colours and modes hide nothing.
fn shapes(scene: &Scene) -> Vec<(Uuid, usize)> {
    let meshes = scene.meshes.iter().map(|m| (m.entity, m.triangles.len()));
    meshes.chain(scene.points.iter().map(|(id, points)| (*id, points.len()))).collect()
}

/// Shows a folder of this computer to the person. Returns whether that began.
pub type FolderOpener = Arc<dyn Fn(&std::path::Path) -> bool + Send + Sync>;

/// The size of the view with its scale, and for each key its field and what makes it long.
type KeyRoom = (Option<([u32; 2], u32)>, Vec<String>);

/// A search for a direction from which a place can be seen.
struct Search {
    /// The button that asked for it.
    button: String,
    stop: Arc<AtomicBool>,
    /// The deviation as text.
    value: String,
    place: Extreme,
    answer: std::sync::mpsc::Receiver<Option<Point>>,
}
/// Whoever gives a search up ends its work too.
impl Drop for Search {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The colours of the second part and those after it (linear RGB); then the first one comes again. None is near the
/// yellow of what is selected, nor red or green, which would judge.
const OTHERS: [[f32; 3]; 2] = [[0.62, 0.45, 0.78], [0.5, 0.52, 0.55]];

/// Whether elements of a kind are CAD models.
fn is_cad(kind: &str) -> bool {
    matches!(kind, "scan.cad" | "geo.cad_body")
}

/// After so many seconds a person wonders whether it goes on.
const LONG_S: u64 = 10;

/// Turns the faces of a mesh round.
const TURN_CMD: &str = "mesh.invert_normals@1";

/// So long after it was turned a part stands still.
const STANDS: Duration = Duration::from_millis(250);

/// The buttons of a key that show an extreme, after the ID of the key.
const EXTREMES: [&str; 2] = ["_highest", "_lowest"];

/// What a call is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    /// Someone asked for it.
    Command,
    /// The view is published.
    View,
    /// Has the project changed elsewhere?
    Look,
    /// The start screen makes a project.
    Create,
    /// A place was clicked, and its deviation is read.
    Place,
    /// The pointer rests on a place.
    Rest,
}

/// Other lines took the place of those that were pressed.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Replaced {
    /// They are not painted yet, so nobody can mean them.
    Unseen,
    /// They are painted, and a window has not shown them yet.
    Painted(Instant),
    Seen(Instant),
}

/// A call whose reply comes later.
#[derive(Debug, Clone)]
struct Waiting {
    ticket: u64,
    command: CommandId,
    since: Instant,
    what: What,
    /// The form of the command is kept, to come back if the command fails.
    form: bool,
    cancelled: bool,
    /// The widget that asked for it.
    near: Option<String>,
}

/// Gives the heads of the branches of the project.
const HEADS_CMD: &str = "journal.list_branches@1";
/// How often the window looks for changes that others make.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// The head of the working branch in an answer of [`HEADS_CMD`].
fn head_in(reply: &Envelope) -> Option<String> {
    let member = |v: &CValue, key: &str| match v {
        CValue::Obj(o) => o.get(key).cloned(),
        _ => None,
    };
    let Some(CValue::Arr(rows)) = reply.result.as_ref().and_then(|r| member(r, "branches")) else { return None };
    let main = rows.iter().find(|r| member(r, "name") == Some(CValue::Str(fid_compose::WORKING_BRANCH.into())));
    match main.and_then(|r| member(r, "head")) {
        Some(CValue::Str(head)) => Some(head),
        _ => None,
    }
}

/// The most characters of an answer that the window shows.
const MAX_RESULT_CHARS: usize = 400;

/// How the pointer moves the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    Orbit,
    Pan,
}

/// The names of the messages the viewport panel uses, checked once at start.
struct ViewportText {
    title: MessageId,
    tools: MessageId,
    canvas: MessageId,
    cpu: MessageId,
    empty: MessageId,
    alone: MessageId,
    realistic: MessageId,
    /// What is said of a band that is metal, and of colours in hollows.
    metal: MessageId,
    hollows: MessageId,
    look: MessageId,
    /// Both in a small view.
    look_short: [MessageId; 2],
    fault: MessageId,
    read_only: MessageId,
    stale: MessageId,
    projects: MessageId,
    buttons: Vec<(&'static str, MessageId)>,
    modes: [(&'static str, MeshDisplayMode, MessageId); 2],
    reference: MessageId,
    key_missing: MessageId,
    running: MessageId,
    running_long: MessageId,
    wait: MessageId,
    closing: MessageId,
    cancel: MessageId,
    /// Title, above, at, below, up to, between, with a count, no value.
    key: [MessageId; 8],
    /// No tolerance, a tolerance, and how a triangle is coloured.
    limits: [MessageId; 3],
    nominal: MessageId,
    /// The title of a key without room.
    small: MessageId,
    /// What plus and minus mean, against a target and against another scan.
    sign: [MessageId; 2],
    /// Where the sign says nothing.
    unsigned: MessageId,
    /// The other keys have other scales, and what a key without room leaves out.
    other_scale: MessageId,
    /// What the colour of a body without a map is.
    /// For another part, for the target, and for both.
    neighbour: [MessageId; 3],
    selected: MessageId,
    no_fit: MessageId,
    neither: MessageId,
    more: MessageId,
    /// A place that nothing shows, and the search for a direction that does.
    hidden: MessageId,
    searching: MessageId,
    /// A comparison that is out of date, one in a doubtful alignment, and one with a newer alignment.
    doubt: [MessageId; 4],
    /// What is said of points that found nothing of the target, and the names of the extremes beside them.
    not_judged: [MessageId; 5],
    judged: [MessageId; 2],
    /// The count outside the limits, the highest and the lowest deviation.
    worst: [MessageId; 3],
}

/// An open project, its panels and its camera. It draws nothing on a screen itself:
/// [`Session::paint`] gives the window's pixels and the slots of the 3D view.
pub struct Session {
    bus: ShellBus,
    worker: Worker,
    /// Whether commands run while the window goes on.
    background: bool,
    /// The calls that have not answered yet, in order.
    waiting: VecDeque<Waiting>,
    /// The view must be published again when nothing waits any more.
    publish_again: bool,
    /// The rows of the project that the tree does not show yet.
    listed: Option<Vec<TreeRowModel>>,
    displays: Displays,
    namespace: Option<Uuid>,
    dock: DockHost,
    theme: ThemeRuntime,
    text: Arc<CatalogUiText>,
    pub(crate) tree: Arc<Mutex<ElementTree>>,
    results: Arc<Mutex<ResultsPanel>>,
    problems: Arc<Mutex<ProblemsPanel>>,
    /// What is said about the last action.
    notice: Arc<Mutex<crate::notice::Notice>>,
    notice_floats: bool,
    status: Arc<Mutex<StatusBar>>,
    chrome: Arc<Mutex<ViewportChrome>>,
    pub(crate) frame: Option<Arc<DisplayFrame>>,
    /// An alignment that was just made, until its result is told.
    fitted: Option<Uuid>,
    /// Where the picture moves each scan.
    moves: Option<Moves>,
    /// Shared with a search that runs beside the window.
    scene: Arc<Scene>,
    /// The same with metal within its band, while the realistic look is asked for (D-135).
    dressed: Option<Arc<Scene>>,
    /// When a person or an animation turned the view last.
    turned: Option<Instant>,
    revision: u64,
    /// Counts the changes of what the scene shows: other elements, or other colours. A highlight, the way
    /// a body is drawn and the camera change nothing of that.
    content: u64,
    print: u64,
    /// The size of the element that was selected last, and the revision of its scene.
    measured: Option<(String, u64, Option<details::Extent>)>,
    /// The bounds of the scene, measured once for each scene.
    extent: Option<BoundingSphere>,
    camera: CameraController,
    /// The size of the viewport in the last painted frame, in physical pixels.
    viewport: [u32; 2],
    scroll: BTreeMap<PanelId, [f32; 2]>,
    /// The scale of the last painting.
    scale: f32,
    focus: Option<WidgetId>,
    /// The whole text of the field with the focus is marked: what is typed takes its place.
    pub(crate) whole: bool,
    /// When other lines last took the place of those that were pressed.
    pub(crate) replaced: Option<Replaced>,
    /// The keys moved the focus, and the next frame scrolls to it.
    follow_focus: bool,
    /// The widgets of the last accessibility tree that take the focus, in order.
    focusable: Vec<WidgetId>,
    /// Those of it that take text.
    fields: BTreeSet<WidgetId>,
    /// The commands of its widgets.
    commands: BTreeMap<WidgetId, CommandId>,
    hover: Option<String>,
    pub(crate) dialogs: Dialogs,
    /// The dialog over the window, which takes every key and press while it is open.
    dialog: Option<PanelId>,
    pub(crate) theme_id: ThemeId,
    /// The start screen, and how what is chosen there is opened.
    pub(crate) start: Arc<Mutex<crate::start::Start>>,
    pub(crate) opener: Option<crate::start::Opener>,
    pub(crate) files: Arc<Mutex<crate::files::Files>>,
    pub(crate) findings: Arc<Mutex<crate::findings::Findings>>,
    pub(crate) lister: Option<crate::files::Lister>,
    pub(crate) removal: Arc<Mutex<crate::remove::Removal>>,
    pub(crate) remover: Option<crate::remove::Remover>,
    why: Arc<Mutex<WhyPanel>>,
    rail: Arc<Mutex<WorkflowRail>>,
    pub(crate) read_only: bool,
    /// What the host has to tell the person, and what it has told so far.
    messages: fid_compose::HostMessages,
    remarks: Vec<String>,
    /// The open project, in words.
    pub(crate) place: Option<String>,
    /// Elements whose saved visibility flag is off, which no viewport shows.
    saved_off: BTreeSet<String>,
    /// The camera waits for the first painted size to fit the scene.
    unfitted: bool,
    /// What the coloured surfaces were made from and compared with, which the view leaves out
    /// until it is asked for: it would cover the colours.
    behind: BTreeSet<String>,
    /// What would lie in another scan, and in which, see [`Moves::aside`].
    aside: BTreeMap<String, String>,
    /// Those of them that have just gone from the view.
    gone: Vec<String>,
    /// What was switched on last: at least one of these is seen.
    asked: Vec<String>,
    /// Those that make no room for others because they were asked for, the last one first.
    first: Vec<Uuid>,
    /// Where the approved folders are.
    pub(crate) places: fid_compose::Places,
    /// How the window gets to another project, and that it is about to.
    pub(crate) home: Option<crate::start::Home>,
    pub(crate) leaving: Option<crate::start::Next>,
    /// The dialog of the system for files and folders, and the one that is open.
    pub(crate) chooser: Option<crate::chooser::Chooser>,
    pub(crate) choosing: Option<crate::chooser::Choosing>,
    /// Where that is kept until the project is opened again.
    kept: Option<crate::kept::Kept>,
    /// What makes room for what, as long as nothing has moved.
    rooms: fid_compose::Rooms,
    /// What was selected when a fit was made, until something is selected again: that is not chosen for the step
    /// after it.
    before_fit: Option<BTreeSet<String>>,
    /// The scales that were on show when one of them was changed, by their fields.
    scales: BTreeMap<Uuid, String>,
    /// The elements that the view shows as selected.
    lit: BTreeSet<String>,
    /// What the last import brought beside a comparison: the next step means it, and it is not selected, because its
    /// colour would look like a finding.
    brought: BTreeSet<String>,
    /// Scans that were just found to be inside out.
    inverted: Vec<String>,
    /// The folders that were approved for writing, by their names.
    outputs: Vec<String>,
    /// The names of the files that were written there since.
    written: BTreeSet<String>,
    /// A report that was just made. Its next step is to be saved as a file.
    report_made: Option<String>,
    /// The elements that were listed and those that were selected when the last import was answered.
    imported: Option<(BTreeSet<String>, BTreeSet<String>)>,
    /// A mesh that was just turned round, until the view has it.
    turned_mesh: Option<String>,
    fit_is_usable: bool,
    /// The names of the rows of the tree, alone and with what they stand in, to tell cut ones apart.
    names: Vec<String>,
    /// What the hint under the pointer says: what the program said, by the plain words shown for it, and more
    /// about a control, by its ID.
    originals: Mutex<BTreeMap<String, String>>,
    show_folder: FolderOpener,
    /// The names of the steps that this window took, by their entries in the history.
    steps: BTreeMap<String, String>,
    /// Something was committed in this window.
    has_changed: bool,
    /// The shapes that the view has had.
    met: BTreeSet<String>,
    /// The commands that were refused and have not succeeded since.
    refused: BTreeSet<String>,
    /// The elements of `behind` and `aside` that are shown.
    uncovered: BTreeSet<String>,
    /// The size of the view, the scale and the fields for which the keys were last made to fit.
    key_room: Option<KeyRoom>,
    /// The part of the width of the viewport that the colour key covers.
    key_share: f64,
    /// The fields of the keys that were painted last.
    keys_seen: BTreeSet<String>,
    /// The view as it was last fitted to what is shown. While nobody turned it since, it is fitted again
    /// when a key comes to cover a part of it.
    framed: Option<Camera>,
    details: Arc<Mutex<details::Shown>>,
    /// The new name of an element while the bus decides about it.
    naming: Option<(String, String)>,
    /// The journal head that is shown, and when the window last looked at it.
    head: Option<String>,
    looked: Instant,
    /// The view is marked as old only because that look failed.
    unseen: bool,
    /// The search for a direction to an extreme; dropping it lets its answer go.
    search: Option<Search>,
    pub(crate) wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The place in the 3D view that has a ring.
    mark: Option<Point>,
    /// The place that was clicked last, as it was read.
    clicked: Option<Read>,
    /// A place was clicked, and nothing else since.
    place_wanted: bool,
    /// Where in the 3D view the pointer rests, and what is said of that place.
    resting: Option<[f64; 2]>,
    rest: Option<(String, [f32; 2])>,
    /// The keys have asked for the place in the middle of the view.
    aimed: bool,
    /// The mapped elements that were left out of the last highlight.
    unlit: BTreeSet<String>,
    /// The last answer of a command, whole.
    answer: Option<(String, String)>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("bus", &self.bus).field("revision", &self.revision).finish_non_exhaustive()
    }
}

fn open_error(e: &HostError) -> DesktopError {
    let detail = match e {
        HostError::Bus(e) => e.detail().to_string(),
        HostError::Store { detail, .. } => detail.clone(),
        HostError::Internal(detail) => detail.clone(),
    };
    let code = match e {
        HostError::Bus(e) => e.reason().to_string(),
        other => other.code().to_string(),
    };
    DesktopError::Open { code, detail }
}

/// The host of this process, without a project.
pub(crate) fn process_host() -> Result<InProcessHost, DesktopError> {
    InProcessHost::for_process(PortKind::Cli).map_err(|e| open_error(&e))
}

/// A project that is open, before a window shows it. A person opened it, so it is a recent one.
pub(crate) fn open_host(handle: &str, write: bool) -> Result<InProcessHost, DesktopError> {
    open_in(process_host()?.remembering(), handle, write)
}

/// How a window of this process gets to its projects.
pub(crate) fn home() -> crate::start::Home {
    crate::start::Home { host: Arc::new(process_host), opener: Arc::new(open_host) }
}

/// Opens a project in a host that has none.
pub fn open_in(mut host: InProcessHost, handle: &str, write: bool) -> Result<InProcessHost, DesktopError> {
    let mode = if write { OpenMode::Write } else { OpenMode::Read };
    // Asked first: opening it can take the changes in.
    let unmerged = host.has_unmerged_changes(handle);
    host.open_project(ProjectRef::Handle(handle.into()), mode).map_err(|e| match open_error(&e) {
        DesktopError::Open { code, detail } if unmerged => {
            DesktopError::Open { code, detail: format!("{detail}; {}", crate::refusal::UNMERGED) }
        }
        e => e,
    })?;
    Ok(host)
}

impl Session {
    /// Opens a project below an approved root of this machine, as the user of this process. The
    /// session is a `script` one: no code can start it as `human` (REQ-CORE.BUS.PORT-001).
    pub fn open(handle: &str, write: bool) -> Result<Self, DesktopError> {
        let mut session = Self::over(open_host(handle, write)?)?;
        session.set_read_only(!write);
        session.place = Some(crate::refusal::place(handle));
        session.set_home(Some(home()));
        Ok(session)
    }

    /// Whether the project can only be looked at. The window says so, and offers nothing that writes.
    pub(crate) fn set_read_only(&mut self, on: bool) {
        self.read_only = on;
        lock(&self.chrome).read_only = on;
        let reason = names::say(self.text.as_ref(), "desktop.read_only.reason", &Args::new());
        let lock = fid_shell::CommandLock { commands: self.dialogs.writing().clone(), reason };
        self.dock.set_command_lock(on.then_some(lock));
    }
    /// Says why nothing can be changed, when that is so. Returns whether it is.
    pub(crate) fn refuse_write(&self) -> bool {
        if self.read_only {
            let said = names::say(self.text.as_ref(), "desktop.read_only.reason", &Args::new());
            self.say(&said);
            self.remark("read_only", &said);
        }
        self.read_only
    }
    /// The same for one command: what only reads is not refused.
    fn refuse(&self, command: Option<&CommandId>) -> bool {
        command.is_some_and(|c| self.dialogs.writing().contains(c)) && self.refuse_write()
    }
    pub(crate) fn show_way_home(&self, on: bool) {
        lock(&self.chrome).has_home = on;
    }
    /// The title of the window: the project, and whether it can only be looked at.
    pub fn title(&self) -> String {
        let id = if self.read_only { "desktop.title_read_only" } else { "desktop.title" };
        match &self.place {
            Some(place) => {
                let name = place.rsplit('/').next().unwrap_or_default();
                names::say(self.text.as_ref(), id, &Args::new().with_text("name", name))
            }
            None => "Metrology Maven".into(),
        }
    }

    /// The application over a host that may have a project open.
    pub fn over(host: InProcessHost) -> Result<Self, DesktopError> {
        let mut session = Self::unread(host, false)?;
        session.refresh();
        Ok(session)
    }

    /// The application before it has read anything of the project, or the start screen, which stands
    /// alone: without a project the other panels have nothing to show, and a screen reader would offer
    /// them all the same.
    pub(crate) fn unread(host: InProcessHost, is_start: bool) -> Result<Self, DesktopError> {
        let fault = |what: &str, e: &dyn std::fmt::Display| DesktopError::Shell(format!("{what}: {e}"));
        let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| fault("catalogue", &e))?;
        let manifest = fid_registry_build::build_workspace(&catalogue).map_err(|e| fault("manifest", &e))?;
        let (displays, namespace) = (host.displays(), host.project_namespace());
        let files = crate::files::Files::of(host.import_roots());
        let (outputs, places) = (host.export_roots(), host.places());
        let kept = host.window_folder().zip(namespace).map(|(folder, id)| crate::kept::Kept::of(&folder, id));
        let dialogs = Dialogs::new(&manifest.bytes, &catalogue)?;
        let port = host.into_port();
        let messages = port.messages();
        let (port, worker) = WorkerPort::start(port).map_err(|e| fault("thread", &e))?;
        let bus = ShellBus::new(Box::new(port)).with_manifest_bytes(&manifest.bytes)?;

        let mut catalogs = CatalogSet::bundled_english();
        let own = Catalog::parse_json(include_bytes!("../l10n/catalog-en.json"), "fid-desktop")
            .map_err(|e| fault("text", &e))?;
        catalogs.insert(own);
        let text = Arc::new(CatalogUiText::new(Arc::new(catalogs), LanguageTag::english(), ScriptFontTable::bundled()));

        let tree = Arc::new(Mutex::new(ElementTree::default()));
        let results = Arc::new(Mutex::new(ResultsPanel::with_shipped_fixes()));
        let problems = Arc::new(Mutex::new(ProblemsPanel::with_shipped_fixes()));
        let status = Arc::new(Mutex::new(StatusBar::new()));
        // A mapped surface is drawn unlit, so that it has the colours of the key. Its creases give it
        // shape.
        let mode = MeshDisplayMode::ShadedEdges;
        let look_hint = names::say(text.as_ref(), "desktop.view.look_on", &Args::new());
        let chrome = Arc::new(Mutex::new(ViewportChrome {
            mode,
            realistic: kept.as_ref().is_some_and(crate::kept::Kept::has_look),
            ..ViewportChrome::default()
        }));
        let mut dock = DockHost::new(1);
        let start = Arc::new(Mutex::new(crate::start::Start::default()));
        // The dock wants a main view: the 3D view of a project, or the start screen in its place.
        dock.register(if is_start {
            crate::start::panel(Arc::clone(&start))?
        } else {
            viewport_panel(Arc::clone(&chrome))?
        })?;
        dock.register(ElementTree::panel_decl(Arc::clone(&tree))?)?;
        dock.register(ResultsPanel::panel_decl(Arc::clone(&results))?)?;
        dock.register(ProblemsPanel::panel_decl(Arc::clone(&problems))?)?;
        let mut why = WhyPanel::new(Arc::clone(lock(&results).fix_service()));
        why.set_branch(Some(fid_compose::WORKING_BRANCH.into()));
        let why = Arc::new(Mutex::new(why));
        dock.register(WhyPanel::panel_decl(Arc::clone(&why))?)?;
        let findings = Arc::new(Mutex::new(crate::findings::Findings::default()));
        dock.register(crate::findings::panel(Arc::clone(&findings))?)?;
        let files = Arc::new(Mutex::new(files));
        dock.register(crate::files::panel(Arc::clone(&files))?)?;
        let removal = Arc::new(Mutex::new(crate::remove::Removal::default()));
        dock.register(crate::remove::panel(Arc::clone(&removal))?)?;
        let notice = Arc::new(Mutex::new(crate::notice::Notice::default()));
        dock.register(crate::notice::panel(Arc::clone(&notice))?)?;
        for panel in dialogs.panels()? {
            dock.register(panel)?;
        }
        let details = Arc::new(Mutex::new(details::Shown::default()));
        dock.register(details::panel(Arc::clone(&details), Arc::clone(&status))?)?;
        lock(&status).set_brief(true);
        lock(&status).set_known_only(true);
        let steps = RailSpec::from_json_bytes(include_bytes!("../rail-scan.json")).map_err(|e| fault("steps", &e))?;
        let rail = Arc::new(Mutex::new(WorkflowRail::new(steps)));
        dock.register(WorkflowRail::panel_decl(Arc::clone(&rail))?)?;
        dock.set_status_bar(Arc::clone(&status));
        if is_start {
            dock.apply_dock_snapshot(Some(DockTree::single(panel(START_PANEL_ID)?)), Vec::new())?;
        } else {
            dock.apply_dock_snapshot(Some(default_layout()?), Vec::new())?;
            // The bar across the window is no part of the dock layout.
            dock.float_panel(&panel(RAIL_PANEL_ID)?, 0, WindowRect { x: 0, y: 0, width: 640, height: 48 })?;
        }

        let theme = ThemeRuntime::load_or_fallback(None, ThemeSetting::Light, ThemeId::Light);
        let camera = default_view_state(1280, 720).camera;
        let mut session = Self {
            bus,
            worker,
            background: false,
            waiting: VecDeque::new(),
            publish_again: false,
            listed: None,
            displays,
            namespace,
            dock,
            theme,
            text,
            tree,
            results,
            problems,
            status,
            chrome,
            frame: None,
            moves: None,
            fitted: None,
            scene: Arc::default(),
            dressed: None,
            turned: None,
            revision: 0,
            content: 0,
            print: 0,
            measured: None,
            extent: None,
            camera: CameraController::new(camera),
            viewport: [1280, 720],
            scroll: BTreeMap::new(),
            scale: 1.,
            focus: None,
            whole: false,
            follow_focus: false,
            replaced: None,
            focusable: Vec::new(),
            fields: BTreeSet::new(),
            commands: BTreeMap::new(),
            hover: None,
            dialogs,
            theme_id: ThemeId::Light,
            dialog: None,
            start,
            opener: None,
            files,
            notice,
            notice_floats: false,
            findings,
            lister: None,
            removal,
            remover: None,
            why,
            rail,
            read_only: false,
            messages,
            remarks: Vec::new(),
            place: None,
            saved_off: BTreeSet::new(),
            unfitted: true,
            behind: BTreeSet::new(),
            aside: BTreeMap::new(),
            gone: Vec::new(),
            asked: Vec::new(),
            first: Vec::new(),
            kept,
            places,
            home: None,
            leaving: None,
            chooser: None,
            choosing: None,
            rooms: fid_compose::Rooms::default(),
            before_fit: None,
            scales: BTreeMap::new(),
            lit: BTreeSet::new(),
            brought: BTreeSet::new(),
            inverted: Vec::new(),
            outputs,
            written: BTreeSet::new(),
            report_made: None,
            imported: None,
            turned_mesh: None,
            fit_is_usable: false,
            names: Vec::new(),
            originals: Mutex::new(BTreeMap::from([("viz.viewport/realistic".to_string(), look_hint)])),
            show_folder: Arc::new(crate::system::show_folder),
            steps: BTreeMap::new(),
            has_changed: false,
            met: BTreeSet::new(),
            refused: BTreeSet::new(),
            uncovered: BTreeSet::new(),
            key_room: None,
            key_share: 0.,
            keys_seen: BTreeSet::new(),
            framed: None,
            details,
            naming: None,
            head: None,
            looked: Instant::now(),
            unseen: false,
            mark: None,
            clicked: None,
            place_wanted: false,
            resting: None,
            rest: None,
            aimed: false,
            search: None,
            wake: None,
            unlit: BTreeSet::new(),
            answer: None,
        };
        session.look_along(StdView::Isometric);
        session.gather_remarks();
        Ok(session)
    }

    // ------------------------------------------------------------------ reading the project

    /// Reads everything the panels and the view show from the project again. A read that fails
    /// is a row in the problems panel, and what was shown before stays.
    pub fn refresh(&mut self) {
        {
            let mut status = lock(&self.status);
            status.set_project_open(self.namespace.is_some());
            status.sync_manifest_from_bus_projection(&self.bus);
            status.sync_head_from_bus(&self.bus);
            status.refresh_display_units_from_bus(&mut self.bus);
        }
        if self.namespace.is_none() {
            return;
        }
        // What was read at a place may be another number now.
        if self.clicked.is_some() {
            self.unmark();
        }
        self.read_head();
        self.looked = Instant::now();
        lock(&self.chrome).stale = false;
        self.unseen = false;
        match ElementTree::read(&mut self.bus) {
            Ok(rows) => {
                self.saved_off = rows.iter().filter(|r| !r.visible).map(|r| r.entity_id.clone()).collect();
                self.listed = Some(rows);
                self.publish();
            }
            Err(e) => self.out_of_date(e.code(), &e.to_string()),
        }
    }

    /// Gives the tree and the workflow bar the rows of the project as the view shows them.
    fn place_rows(&mut self) {
        let Some(rows) = &self.listed else { return };
        let (rows, labels) = self.with_view(rows.clone());
        let replaced = self.frame.as_ref().map(|f| fits::replaced(&f.fits, &f.made)).unwrap_or_default();
        let has_shape = |kind: &str| {
            matches!(kind, "scan.mesh" | "scan.cloud" | "scan.cad" | "element.point_set") || kind.starts_with("geo.")
        };
        let parts = rows.iter().filter(|r| has_shape(&r.kind)).filter_map(|r| Uuid::parse(&r.entity_id).ok());
        let parts: Vec<Uuid> = parts.collect();
        let models = rows.iter().filter(|r| is_cad(&r.kind)).filter_map(|r| Uuid::parse(&r.entity_id).ok()).collect();
        let (behind, waiting) = self.frame.as_ref().map(|f| fits::behind(f, &parts, &models)).unwrap_or_default();
        // Which scans a step still waits for stands in the hint at its button.
        for (step, scans) in ["fit", "compare"].into_iter().zip(waiting) {
            let names: Vec<&str> =
                scans.iter().filter_map(|id| labels.get(&id.to_string())).map(String::as_str).collect();
            let said = names::say(
                self.text.as_ref(),
                "desktop.step.waiting",
                &Args::new().with_text("names", names.join(", ")),
            );
            let mut originals = lock(&self.originals);
            let button = format!("viz.rail/{step}/start");
            if names.is_empty() {
                originals.remove(&button);
            } else {
                originals.insert(button, said);
            }
        }
        let facts = fid_shell::RailFacts { replaced, behind };
        lock(&self.rail).update_with(&rows, &facts);
        let replaced = facts.replaced;
        self.list_failed_fits(&labels, &replaced);
        self.names = labels.values().cloned().collect();
        let set = {
            let mut tree = lock(&self.tree);
            tree.set_labels(labels);
            tree.set_rows(rows)
        };
        if let Err(e) = set {
            self.out_of_date(e.code(), &e.to_string());
        }
        {
            let tree = lock(&self.tree);
            let paths = tree.rows().filter(|r| r.parent.is_some()).filter_map(|r| names::path(&tree, &r.entity_id));
            self.names.extend(paths);
        }
        self.name_missing();
        self.name_keys();
    }

    /// Names what has a shape and is not in the view although nobody has hidden it.
    fn name_missing(&self) {
        let Some(frame) = &self.frame else { return };
        let drawn = |id: &str| {
            let is = |e: &Uuid| e.to_string() == id;
            frame.scene.meshes.iter().any(|m| is(&m.entity))
                || frame.scene.points.iter().any(|(e, _)| is(e))
                || frame.hidden.keys().any(is)
        };
        let tree = lock(&self.tree);
        let has_shape = |kind: &str| is_cad(kind) || matches!(kind, "geo.mesh" | "scan.mesh" | "scan.cloud");
        let missing = tree.rows().filter(|r| has_shape(&r.kind) && r.visible && !drawn(&r.entity_id));
        let missing: Vec<&TreeRowModel> = missing.collect();
        let say = |id: &str, args: &Args| names::say(self.text.as_ref(), id, args);
        lock(&self.chrome).not_drawn = match missing.as_slice() {
            [] => None,
            [one] if is_cad(&one.kind) => Some(say("desktop.view.cad_not_drawn", &Args::new())),
            all => {
                let label = |r: &&TreeRowModel| tree.label(&r.entity_id).unwrap_or_else(|| r.name.clone());
                let names = all.iter().take(3).map(label).collect::<Vec<_>>().join(", ");
                Some(say("desktop.view.not_drawn", &Args::new().with_text("names", names)))
            }
        };
    }

    /// A read failed: what is shown may not be the project any more.
    fn out_of_date(&self, code: &str, detail: &str) {
        lock(&self.chrome).stale = true;
        self.report(code, detail);
    }

    /// The journal head that the window shows from now on.
    fn read_head(&mut self) {
        let Ok(command) = CommandId::parse(HEADS_CMD) else { return };
        let Ok(reply) = self.bus.query(command, CValue::Obj(BTreeMap::new())) else {
            lock(&self.findings).project_checked(false);
            return;
        };
        let head = head_in(&reply);
        {
            let mut findings = lock(&self.findings);
            findings.project_checked(head.is_some());
            if head.is_some() && self.head != head {
                findings.project_changed();
            }
        }
        self.head = head;
        lock(&self.status).apply_journal_head(self.head.as_deref().and_then(|h| Digest::parse(h).ok()));
    }

    /// Asks now and then whether someone else has changed the project. Returns whether it asked.
    pub fn look_for_changes(&mut self) -> bool {
        if self.namespace.is_none() || self.is_waiting() || self.looked.elapsed() < LOOK_EVERY {
            return false;
        }
        self.looked = Instant::now();
        self.ask_for_head();
        true
    }
    pub(crate) fn ask_for_head(&mut self) {
        let Ok(command) = CommandId::parse(HEADS_CMD) else { return };
        let empty = CValue::Obj(BTreeMap::new());
        let reply = self.later(|s| s.bus.submit(command, empty));
        match Worker::ticket(&reply) {
            Some(ticket) => self.wait_for(ticket, HEADS_CMD, What::Look, false),
            None => {
                self.compare_head(&reply);
            }
        }
    }
    /// Reads the project again when its head is not the one shown. While the head cannot be read,
    /// what is shown is marked: it may be old. Returns whether there is something new to show.
    fn compare_head(&mut self, reply: &Envelope) -> bool {
        let changed = lock(&self.findings).project_checked(head_in(reply).is_some());
        match head_in(reply) {
            Some(head) if self.head.as_ref() == Some(&head) => {
                // Only the look itself had failed.
                if std::mem::take(&mut self.unseen) {
                    lock(&self.chrome).stale = false;
                    return true;
                }
                changed
            }
            Some(_) => {
                self.refresh();
                true
            }
            None => {
                let mut chrome = lock(&self.chrome);
                let news = !chrome.stale;
                self.unseen |= news;
                chrome.stale = true;
                drop(chrome);
                if news {
                    self.note(reply);
                }
                news || changed
            }
        }
    }

    /// The rows with what the viewport does not show marked, and one for each element that scan
    /// commands made, which the element list does not have.
    fn with_view(&self, rows: Vec<TreeRowModel>) -> (Vec<TreeRowModel>, BTreeMap<String, String>) {
        let Some(frame) = &self.frame else { return (rows, BTreeMap::new()) };
        let (mut rows, labels) =
            names::with_made(rows, &frame.made, &frame.fits, &frame.reports, &frame.files, self.text.as_ref());
        let hidden: BTreeSet<String> = frame.hidden.keys().map(ToString::to_string).collect();
        for row in &mut rows {
            let id = &row.entity_id;
            row.visible &= !hidden.contains(id) && (!self.is_kept_back(id) || self.uncovered.contains(id));
        }
        (rows, labels)
    }

    /// Gives each colour key the names that its scan and its field have in the tree. Where two would
    /// read alike, the groups of the scan come before it, and then the coloured element after it. A coloured
    /// scan that another one keeps from being shown counts too: only one of the two is ever in the view.
    fn name_keys(&self) {
        self.list_compared();
        let tree = lock(&self.tree);
        let keys = &mut lock(&self.chrome).keys;
        // The scan, the groups above it from the outside in, and the element itself.
        let place = |id: &str| {
            let row = tree.row(id)?;
            let scan = row.parent.as_deref().and_then(|p| tree.row(p)).filter(|p| p.kind != "group").unwrap_or(row);
            let mut groups = Vec::new();
            let mut above = scan.parent.as_deref();
            while let Some(group) = above.and_then(|p| tree.row(p)).filter(|_| groups.len() < 64) {
                groups.insert(0, tree.label(&group.entity_id)?);
                above = group.parent.as_deref();
            }
            Some((groups, tree.label(&scan.entity_id)?, tree.label(id)?, scan.entity_id.clone()))
        };
        let places: Vec<_> = keys.iter().map(|k| place(&k.element)).collect();
        let coloured = self.frame.iter().flat_map(|f| f.fields.iter()).map(|f| f.element.to_string());
        let aside: Vec<_> = coloured.filter(|id| self.aside.contains_key(id)).filter_map(|id| place(&id)).collect();
        let is_on_show = |scan: &String| places.iter().flatten().any(|p| p.3 == *scan);
        let aside: Vec<_> = aside.into_iter().filter(|p| !is_on_show(&p.3)).collect();
        for how in 0..3 {
            let title = |(groups, scan, element, _): &(Vec<_>, _, _, _)| {
                let mut words: Vec<String> = if how > 0 { groups.clone() } else { Vec::new() };
                words.push(String::clone(scan));
                if how == 2 && element != scan {
                    words.push(String::clone(element));
                }
                words.join(" / ")
            };
            for (key, place) in keys.iter_mut().zip(&places) {
                let Some(place) = place else { continue };
                key.scan = title(place);
                key.name = tree.label(&key.field).unwrap_or_default();
            }
            let titles: BTreeSet<_> = keys.iter().map(|k| &k.scan).collect();
            if titles.len() == keys.len() && !aside.iter().any(|p| titles.contains(&title(p))) {
                break;
            }
        }
        // Names that leave room for the part, and still tell one from the other. The tree and the details have
        // them whole.
        let short = |name: &str| names::cut(name, &self.names, "...", |t| t.chars().count() <= KEY_NAME_CHARS);
        for key in keys.iter_mut() {
            (key.short_scan, key.short_name) = (short(&key.scan), short(&key.name));
        }
    }

    /// Asks the bus to publish the viewport with the selection highlighted, and takes the frame.
    /// A selected element that shows a colour map keeps its colours.
    fn publish(&mut self) {
        if self.namespace.is_none() {
            return;
        }
        // One view at a time: what changes meanwhile is in the next one.
        if !self.waiting.is_empty() {
            self.publish_again = true;
            return;
        }
        let mapped: BTreeSet<String> =
            self.frame.iter().flat_map(|f| f.fields.iter()).map(|f| f.element.to_string()).collect();
        self.unlit.clone_from(&mapped);
        self.lit = lock(&self.tree).selection().difference(&mapped).cloned().collect();
        let selected: Vec<CValue> = {
            let tree = lock(&self.tree);
            // Fields, alignments, sections and other results have no shape to highlight.
            let shape = |id: &String| tree.row(id).is_some_and(|r| r.kind == "scan.cad" || !names::shapeless(&r.kind));
            let chosen = tree.selection().iter().filter(|id| !mapped.contains(*id) && shape(id));
            chosen.cloned().map(CValue::Str).collect()
        };
        let args = CValue::Obj(BTreeMap::from([
            ("viewport".to_string(), CValue::Str(VIEWPORT.into())),
            ("entities".to_string(), CValue::Arr(selected)),
        ]));
        let Ok(command) = CommandId::parse(HIGHLIGHT_CMD) else { return };
        self.worker.later(self.background);
        let reply = self.bus.submit(command.clone(), args);
        self.worker.later(false);
        match Worker::ticket(&reply) {
            Some(ticket) => self.wait_for(ticket, command.as_str(), What::View, false),
            None => self.published(&reply),
        }
    }

    /// Takes the frame that the bus has published.
    fn published(&mut self, reply: &Envelope) {
        let Some(namespace) = self.namespace else { return };
        if reply.outcome != Outcome::Computed {
            lock(&self.chrome).stale = true;
            self.note(reply);
            // The rows are still those of the project.
            self.place_rows();
            return;
        }
        match self.displays.frame(namespace, VIEWPORT) {
            Ok(Some(frame)) => {
                // The colour of a selection must not cover a map that has just been set.
                let covered = {
                    let tree = lock(&self.tree);
                    let mut mapped = frame.fields.iter().map(|f| f.element.to_string());
                    mapped.any(|id| tree.selection().contains(&id) && !self.unlit.contains(&id))
                };
                self.frame = Some(frame);
                if covered {
                    return self.publish();
                }
                self.take_scene();
            }
            Ok(None) => {}
            Err(e) => self.out_of_date(&e.code().to_string(), &e.to_string()),
        }
        self.place_rows();
        self.tell_fit();
        if let Some(id) = self.turned_mesh.take() {
            // It takes the place of the other one wherever a scan is meant.
            if lock(&self.tree).select(&id, SelectMode::Replace).is_ok() {
                self.before_fit = None;
                self.publish();
            }
        }
        self.select_new();
        self.save_report();
    }

    /// Goes on from a report that was just made to the form that saves it.
    fn save_report(&mut self) {
        let is_there = |id: &String| self.frame.iter().any(|f| f.reports.iter().any(|(of, _)| of.to_string() == *id));
        let Some(id) = self.report_made.take_if(|id| is_there(id)) else { return };
        // It is the last of the list, which can be longer than the panel.
        let _ = lock(&self.tree).select(&id, SelectMode::Replace);
        let Ok(export) = CommandId::parse(EXPORT_PDF_CMD) else { return };
        if self.dialog.is_none() && !self.is_busy() && self.dialogs.knows(&export) {
            self.open_form(&export, &BTreeMap::from([("resolved".to_string(), CValue::Str(id))]));
        }
    }

    /// Says where a file went that was written.
    fn tell_file(&mut self, reply: &Envelope) {
        let Some(CValue::Obj(result)) = &reply.result else { return };
        let Some(CValue::Obj(file)) = result.get("file") else { return };
        if let (Some(CValue::Str(name)), Some(CValue::Str(root))) = (file.get("name"), file.get("root")) {
            let folder = root.trim_start_matches("root:").trim_start_matches('/');
            let args = Args::new().with_text("name", name.as_str()).with_text("folder", folder);
            self.say(&names::say(self.text.as_ref(), "desktop.file_saved", &args));
            self.written.insert(name.clone());
            let label = names::say(self.text.as_ref(), "desktop.show_folder", &args);
            let mut notice = lock(&self.notice);
            notice.outcome = true;
            notice.next = Some(Next { label, does: Does::Folder(folder.into()) });
        }
    }

    /// Takes the colours of a map away until the view is read again: after an undo they may be of a comparison
    /// that is gone.
    fn fade(&mut self) {
        if lock(&self.chrome).keys.is_empty() {
            return;
        }
        let grey = [0.35; 3];
        let scene = Arc::make_mut(&mut self.scene);
        for t in scene.meshes.iter_mut().flat_map(|m| &mut m.triangles) {
            (t.colour, t.paint) = (grey, fid_view::draw::Paint::Lit);
        }
        scene.points.iter_mut().flat_map(|(_, points)| points).for_each(|p| p.colour = grey);
        scene.lines.clear();
        lock(&self.chrome).keys.clear();
        self.unmark();
        self.revision += 1;
        self.content += 1;
        // The next scene is a new one, whatever it shows.
        self.print = 0;
    }

    /// Says what the alignment that was just made came to: the row in the tree alone is easy to miss.
    fn tell_fit(&mut self) {
        let Some(frame) = &self.frame else { return };
        let fit = self.fitted.take().and_then(|id| frame.fits.iter().find(|f| f.id == id));
        if let Some(fit) = fit {
            self.before_fit = Some(lock(&self.tree).selection().clone());
            self.brought.clear();
            self.fit_is_usable = fit.is_usable();
        }
        let next = fit.and_then(|fit| fits::next(frame, fit));
        let mut said: Vec<String> =
            fit.map(|fit| fits::told(frame, fit, &lock(&self.tree), self.text.as_ref())).into_iter().collect();
        let gone = std::mem::take(&mut self.gone);
        // By the coloured one that they would cover, or none for another scan in the same place.
        let mut names: BTreeMap<Option<String>, BTreeSet<String>> = BTreeMap::new();
        {
            let tree = lock(&self.tree);
            let scan = |id: &String| {
                let row = tree.row(id)?;
                let above = row.parent.as_deref().and_then(|p| tree.row(p)).filter(|p| p.kind != "group");
                names::path(&tree, &above.unwrap_or(row).entity_id)
            };
            let coloured = |id: &&String| frame.fields.iter().any(|f| f.element.to_string() == **id);
            for id in &gone {
                let by = self.aside.get(id).filter(coloured);
                // Two that were made from one scan are told apart by what they are.
                let (of, own) = match (by.and_then(scan), scan(id)) {
                    (Some(of), Some(own)) if of == own => {
                        (by.and_then(|by| names::path(&tree, by)), names::path(&tree, id))
                    }
                    other => other,
                };
                names.entry(of).or_default().extend(own);
            }
        }
        // Opening a project shows it as it is: only what went just now is told.
        for (of, names) in names.into_iter().filter(|_| self.has_changed) {
            let args = Args::new().with_text("name", names.into_iter().collect::<Vec<_>>().join(", "));
            let id = if of.is_some() { "desktop.view.aside_colours" } else { "desktop.view.aside" };
            said.push(names::say(self.text.as_ref(), id, &args.with_text("scan", of.unwrap_or_default())));
        }
        // Comparisons with one target have one scale. The one that was changed is on show and known.
        let before = std::mem::take(&mut self.scales);
        if !before.is_empty() {
            let shown: BTreeSet<String> = lock(&self.chrome).keys.iter().map(|k| k.field.clone()).collect();
            let tree = lock(&self.tree);
            let others = self
                .scales_now()
                .into_iter()
                .filter(|(id, now)| before.get(id).is_some_and(|was| was != now) && !shown.contains(&id.to_string()));
            let others: Vec<String> = others.filter_map(|(id, _)| names::path(&tree, &id.to_string())).collect();
            drop(tree);
            if !others.is_empty() {
                let args = Args::new().with_text("names", others.join(", "));
                said.push(names::say(self.text.as_ref(), "desktop.view.scale_shared", &args));
            }
        }
        // That comes first: the numbers after it can be wrong.
        let mut turn = None;
        for id in std::mem::take(&mut self.inverted) {
            let name = names::path(&lock(&self.tree), &id).unwrap_or_default();
            said.insert(
                0,
                names::say(self.text.as_ref(), "desktop.view.inside_out", &Args::new().with_text("name", name)),
            );
            turn = Some(id);
        }
        if !said.is_empty() {
            self.say(&said.join(". "));
            lock(&self.notice).outcome = true;
            if let Some(id) = turn {
                self.offer(TURN_CMD, BTreeMap::from([("mesh".to_string(), CValue::Str(id))]));
            } else if let Some(command) = next {
                self.offer(command, BTreeMap::new());
            }
        }
    }

    /// Puts the next step under what was just said, as a button.
    fn offer(&self, command: &str, args: BTreeMap<String, CValue>) {
        let Ok(command) = CommandId::parse(command) else { return };
        if !self.dialogs.knows(&command) || self.refuse_quietly(&command) {
            return;
        }
        let label = self.dialogs.title(&command, self.text.as_ref());
        lock(&self.notice).next = Some(Next { label, does: Does::Command(command, args) });
    }
    fn refuse_quietly(&self, command: &CommandId) -> bool {
        self.read_only && self.dialogs.writing().contains(command)
    }
    /// Does the step that was offered.
    fn take_offer(&mut self, next: &Next) {
        match &next.does {
            Does::Command(command, _) if command.name() == "journal.undo" => self.step_back(),
            Does::Command(command, _) if command.name() == "journal.redo" => {
                if !self.must_wait() && !self.refuse_write() {
                    let _ = self.later(|s| s.submit("journal.redo@1", CValue::Obj(BTreeMap::new())));
                }
            }
            Does::Command(command, args) => self.open_form(command, args),
            Does::Folder(name) => {
                if !self.places.folder(name).is_some_and(|folder| (self.show_folder)(folder)) {
                    let args = Args::new().with_text("folder", name);
                    self.say(&names::say(self.text.as_ref(), "desktop.folder_not_shown", &args));
                }
            }
        }
    }
    /// What shows a folder, in place of the program of the system for files.
    pub fn set_folder_opener(&mut self, show: FolderOpener) {
        self.show_folder = show;
    }
    /// Notes a step that was taken, by its place in the history, and for one that went back or forth says which it was,
    /// with the way to the other side as a button.
    fn step_taken(&mut self, reply: &Envelope) -> Option<(String, Option<Next>)> {
        let hash = |key: &str| match &reply.result {
            Some(CValue::Obj(o)) => match o.get(key) {
                Some(CValue::Str(s)) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        };
        // Going back leaves the state that a step made, and going forth comes to it.
        let (id, other, at) = match reply.command_id.as_str() {
            "journal.undo@1" => ("undone", "journal.redo@1", hash("from")),
            "journal.redo@1" => ("redone", "journal.undo@1", hash("to")),
            _ => {
                let title = self.dialogs.title(&CommandId::parse(&reply.command_id).ok()?, self.text.as_ref());
                self.steps.insert(reply.journal_entry_hash.clone()?, title);
                return None;
            }
        };
        let text = self.text.as_ref();
        let said = match at.and_then(|at| self.steps.get(&at)) {
            Some(name) => names::say(text, &format!("desktop.undo.{id}"), &Args::new().with_text("name", name)),
            // It was made before this window was opened, or by someone else.
            None => names::say(text, &format!("desktop.undo.{id}_one"), &Args::new()),
        };
        let other = CommandId::parse(other).ok().filter(|c| self.dialogs.knows(c));
        let next = other.map(|c| Next { label: self.dialogs.title(&c, text), does: Does::Command(c, BTreeMap::new()) });
        Some((said, next))
    }

    /// Undoes the last step of the project.
    pub(crate) fn step_back(&mut self) {
        if !self.must_wait() && !self.refuse_write() {
            let _ = self.later(|s| s.submit("journal.undo@1", CValue::Obj(BTreeMap::new())));
        }
    }

    /// Whether an element is a scan that lies inside out, or its comparison.
    pub(crate) fn is_inside_out(&self, id: &str) -> bool {
        let Ok(id) = Uuid::parse(id) else { return false };
        let field = self.frame.iter().flat_map(|f| f.fields.iter()).find(|f| f.field == id);
        self.rooms.is_inside_out(&field.map_or(id, |f| f.element))
    }

    /// The scale of each comparison, as something that tells whether it has changed.
    fn scales_now(&self) -> BTreeMap<Uuid, String> {
        let fields = self.frame.iter().flat_map(|f| f.fields.iter());
        fields.map(|f| (f.field, format!("{:?}", f.spec.input()))).collect()
    }

    /// Gives the parts of the project colours of their own, in the order in which they came. What was made from one has
    /// the colour of that. The colours say nothing else: neither is one the target, nor is one good.
    fn tell_apart(&self, frame: &DisplayFrame, scene: &mut Scene) {
        let from = fid_compose::beginnings(&frame.made);
        let began = |id: &Uuid| from.get(id).copied().unwrap_or(*id);
        let mut order: Vec<Uuid> = Vec::new();
        let listed = self.listed.iter().flatten().filter_map(|r| Uuid::parse(&r.entity_id).ok());
        for id in listed.filter(|id| scene.meshes.iter().any(|m| began(&m.entity) == *id)) {
            order.push(id);
        }
        for mesh in &mut scene.meshes {
            let at = order.iter().position(|id| *id == began(&mesh.entity)).unwrap_or(0);
            let Some(colour) = at.checked_sub(1).and_then(|n| OTHERS.get(n % (OTHERS.len() + 1))) else { continue };
            // A selected one keeps the colour that says so.
            for t in mesh.triangles.iter_mut().filter(|t| t.colour == fid_compose::BODY) {
                t.colour = *colour;
            }
        }
    }

    /// Takes the scene of the frame, without what would cover a coloured surface.
    fn take_scene(&mut self) {
        let Some(frame) = &self.frame.clone() else { return };
        // A coloured surface that the view hides has no colours to cover.
        let shown = || frame.fields.iter().filter(|f| !frame.hidden.contains_key(&f.element));
        let ids = |of: fn(&fid_compose::MappedField) -> Uuid| shown().map(|f| of(f).to_string()).collect();
        self.behind = names::behind(&frame.made, &ids(|f| f.element), &ids(|f| f.field));
        let mut scene = frame.scene.clone();
        let moves = Moves::of_frame(frame);
        moves.apply(&mut scene);
        self.inverted.extend(self.rooms.look_inside(&moves, &scene, &frame.facings).iter().map(Uuid::to_string));
        let mut left_out = 0_usize;
        let mut keep = |id: &Uuid| {
            let id = id.to_string();
            let covers = self.behind.contains(&id);
            left_out += usize::from(covers);
            !covers || self.uncovered.contains(&id)
        };
        scene.meshes.retain(|m| keep(&m.entity));
        scene.points.retain(|(id, _)| keep(id));
        self.make_room(frame, &scene, &moves);
        let shows = |id: &Uuid| {
            let id = id.to_string();
            !self.aside.contains_key(&id) || self.uncovered.contains(&id)
        };
        scene.meshes.retain(|m| shows(&m.entity));
        scene.points.retain(|(id, _)| shows(id));
        scene.lines.retain(|l| shows(&l.entity));
        // Without a coloured part in the view nothing has to stand back from it.
        let is_drawn =
            |id: &Uuid| scene.meshes.iter().any(|m| m.entity == *id) || scene.points.iter().any(|(e, _)| e == id);
        if !frame.fields.iter().any(|f| is_drawn(&f.element)) {
            let grey = fid_compose::neighbour_colour();
            let own = |c: &mut [f32; 3]| {
                if *c == grey {
                    *c = fid_compose::BODY;
                }
            };
            scene.meshes.iter_mut().flat_map(|m| &mut m.triangles).for_each(|t| own(&mut t.colour));
            scene.points.iter_mut().flat_map(|(_, all)| all).for_each(|p| own(&mut p.colour));
            self.tell_apart(frame, &mut scene);
        }
        let target_shown = self.uncovered.iter().any(|id| self.behind.contains(id));
        lock(&self.chrome).reference = (left_out > 0).then_some(target_shown);
        // Another set of bodies can hide a place that was seen, or show one that was hidden; and one that
        // has moved is somewhere else.
        let has_moved = self.moves.as_ref().is_some_and(|before| *before != moves);
        let changed = shapes(&scene) != shapes(&self.scene) || has_moved;
        self.moves = Some(moves);
        let print = fingerprint(&scene);
        self.content += u64::from(print != self.print);
        self.print = print;
        self.scene = Arc::new(scene);
        let again = self.search.as_ref().map(|s| s.button.clone()).filter(|_| changed);
        if changed {
            self.unmark();
        }
        self.restyle();
        if let Some(button) = again {
            self.show_extreme(&button);
        }
    }

    /// Finds out what is left out of the view because its surface is there already, and what has just gone for it.
    fn make_room(&mut self, frame: &DisplayFrame, scene: &fid_view::draw::Scene, moves: &Moves) {
        // Who has asked for one sees it, until something is fitted or compared again.
        if self.moves.as_ref().is_some_and(|before| moves.differs(before)) {
            self.first.clear();
            self.uncovered.retain(|id| self.behind.contains(id));
        }
        if let Some(kept) = self.kept.as_mut().filter(|_| self.moves.is_none()) {
            self.first = kept.read(frame);
        }
        let there = || scene.meshes.iter().map(|m| &m.entity).chain(scene.points.iter().map(|(id, _)| id));
        let mut aside = self.rooms.aside(moves, scene, &frame.facings, &self.first);
        // What was just switched on is seen: of several the one that was worked on last.
        let asked: Vec<&Uuid> = there().filter(|id| self.asked.contains(&id.to_string())).collect();
        if !asked.is_empty() {
            if asked.iter().all(|id| aside.contains_key(id)) {
                self.first.splice(0..0, moves.newest(asked).copied());
                aside = self.rooms.aside(moves, scene, &frame.facings, &self.first);
            }
            self.asked.clear();
        }
        // A scan and the same one turned round have the same surface, so that the picture would show some of each.
        for m in frame.made.iter().filter(|m| m.command == TURN_CMD) {
            let Some(from) =
                m.from.first().filter(|from| [*from, &m.element].iter().all(|id| there().any(|t| t == *id)))
            else {
                continue;
            };
            let (back, front) = if self.first.contains(from) { (m.element, *from) } else { (*from, m.element) };
            if !aside.contains_key(&back) && !aside.contains_key(&front) {
                aside.insert(back, front);
            }
        }
        self.aside = aside.iter().map(|(id, of)| (id.to_string(), of.to_string())).collect();
        self.uncovered.retain(|id| self.behind.contains(id) || self.aside.contains_key(id));
        // What was in the view or is new, and is not there now. The target and the like are behind the colours, and
        // come and go with a button of their own.
        let was_drawn = |id: &Uuid| {
            self.scene.meshes.iter().any(|m| m.entity == *id) || self.scene.points.iter().any(|(of, _)| of == id)
        };
        let is_made = |id: &Uuid| frame.made.iter().any(|m| m.element == *id);
        let mut gone = Vec::new();
        for id in aside.keys() {
            let name = id.to_string();
            let is_new = !self.met.contains(&name);
            if is_new && self.has_changed && !is_made(id) {
                // What has just been imported is seen, whatever it covers: who brought it looks for it.
                self.uncovered.insert(name);
            } else if (is_new || was_drawn(id)) && !self.behind.contains(&name) && !self.uncovered.contains(&name) {
                gone.push(name);
            }
        }
        self.gone = gone;
        if let Some(kept) = &mut self.kept {
            kept.write(frame, &self.first);
        }
        let all = frame.scene.meshes.iter().map(|m| &m.entity).chain(frame.scene.points.iter().map(|(id, _)| id));
        self.met.extend(all.chain(frame.hidden.keys()).map(ToString::to_string));
    }

    /// Selects what an import has brought, once the rows and the view have it: the next step means it. They can
    /// come later than the answer of the import, and whoever has selected something else meanwhile keeps that.
    fn select_new(&mut self) {
        let Some((before, selection)) = &self.imported else { return };
        let mut tree = lock(&self.tree);
        let is_new = |id: &&String| !before.contains(*id) && tree.row(id).is_some();
        let new: Vec<String> = self
            .listed
            .iter()
            .flatten()
            .filter(|r| r.kind != "group")
            .map(|r| &r.entity_id)
            .filter(is_new)
            .cloned()
            .collect();
        let is_same = tree.selection() == selection;
        if new.is_empty() && is_same {
            return;
        }
        let beside = !lock(&self.chrome).keys.is_empty();
        if is_same {
            tree.set_selection(new.iter().map(String::as_str).filter(|_| !beside));
        }
        drop(tree);
        self.imported = None;
        if is_same {
            self.before_fit = None;
            self.brought = if beside { new.iter().cloned().collect() } else { BTreeSet::new() };
            self.publish();
        }
        self.tell_unit(&new);
        // Who has just brought it in sees it, also where it lies far from the rest.
        if new.iter().any(|id| self.is_out_of_view(id)) {
            self.fit();
        }
    }

    /// Where a place of the project is in the 3D view, in its pixels; none for what lies behind the eye.
    pub fn place_in_view(&self, at: Point) -> Option<[f64; 2]> {
        crate::worst::pixel(&self.camera.live, at, self.viewport.map(f64::from))
    }

    /// The unit of the file that an element was read from, where it is another one than that of the window: its name
    /// and how many millimetres it has.
    fn unit_of_file(&self, id: &str) -> Option<(String, f64)> {
        let units = [("in", 25.4), ("ft", 304.8), ("cm", 10.), ("m", 1000.), ("um", 0.001)];
        let said = self.frame.as_ref()?.units.get(&Uuid::parse(id).ok()?)?;
        let (sign, mm) = units.into_iter().find(|(sign, _)| sign == said)?;
        Some((names::say(self.text.as_ref(), &format!("desktop.unit.{sign}"), &Args::new()), mm))
    }
    /// Says that the lengths of a file were converted, with one length of it in both units: a wrong unit in a file is
    /// seen by its size, and by nothing else.
    fn tell_unit(&mut self, new: &[String]) {
        let Some((unit, mm)) = new.iter().find_map(|id| self.unit_of_file(id)) else { return };
        let is_new = |id: &Uuid| new.contains(&id.to_string());
        let of = |m: &fid_view::draw::Mesh| m.vertices.iter().map(|v| v.position).collect::<Vec<_>>();
        let at = self.scene.meshes.iter().filter(|m| is_new(&m.entity)).flat_map(of);
        let Some(extent) = details::Extent::of(at, None, None) else { return };
        let longest = extent.size_m.into_iter().fold(0., f64::max);
        let text = self.text.as_ref();
        let name = new.first().and_then(|id| names::path(&lock(&self.tree), id)).unwrap_or_default();
        let args = Args::new().with_text("name", name);
        let args = args.with_text("unit", unit);
        let args = args.with_text("own", details::about_mm(longest / mm)).with_text("mm", details::about_mm(longest));
        let said = names::say(text, "desktop.import.converted", &args);
        self.say(&said);
        lock(&self.notice).outcome = true;
        self.remark("import", &said);
    }

    /// Whether an element is drawn and nothing of it is within the view.
    fn is_out_of_view(&self, id: &str) -> bool {
        let is = |e: &Uuid| e.to_string() == id;
        let mesh =
            self.scene.meshes.iter().filter(|m| is(&m.entity)).flat_map(|m| m.vertices.iter().map(|v| v.position));
        let cloud = self.scene.points.iter().filter(|(e, _)| is(e)).flat_map(|(_, all)| all.iter().map(|p| p.position));
        let size = self.viewport.map(f64::from);
        let within =
            |at: Point| self.place_in_view(at).is_some_and(|[x, y]| x >= 0. && y >= 0. && x <= size[0] && y <= size[1]);
        // Some hundred places of it tell.
        let count = mesh.clone().chain(cloud.clone()).count();
        count > 0 && !mesh.chain(cloud).step_by(count.div_ceil(500)).any(within)
    }

    /// Whether an element is left out of the view although it is switched on.
    fn is_kept_back(&self, id: &str) -> bool {
        self.behind.contains(id) || self.aside.contains_key(id)
    }

    /// Shows or leaves out elements behind the coloured surfaces. The project does not change.
    fn uncover(&mut self, ids: &[String], show: bool) {
        for id in ids {
            if show {
                self.uncovered.insert(id.clone());
            } else {
                self.uncovered.remove(id);
            }
        }
        self.take_scene();
        self.place_rows();
    }

    /// Makes the scene ready for the realistic look, or forgets that.
    fn dress(&mut self) {
        self.dressed = lock(&self.chrome).realistic.then(|| {
            let mut scene = Scene::clone(&self.scene);
            // A comparison that is not in the view takes the metal from nothing.
            let shown =
                |id: &Uuid| scene.meshes.iter().any(|m| m.entity == *id) || scene.points.iter().any(|(e, _)| e == id);
            let fields = self.frame.iter().flat_map(|f| f.fields.iter()).filter(|f| shown(&f.element));
            let maps = fields.map(|f| (f.element, f.metal)).collect();
            metal::dress(&mut scene, &maps);
            Arc::new(scene)
        });
    }

    /// Whether the part stands still after it was turned.
    pub(crate) fn stands_still(&self) -> bool {
        self.camera.anim.is_none() && self.turned.is_none_or(|t| t.elapsed() >= STANDS)
    }

    /// Chooses the look of the next picture and gives it to whoever draws. The realistic one, where it is chosen; but
    /// while the part is turned the measuring one, if the other would hold the person up. Returns whether the
    /// realistic look still has to come when the part stands still.
    pub fn choose_look(&mut self, view: &mut View3d) -> bool {
        let waits = self.dressed.is_some() && !self.stands_still() && view.is_look_slow();
        view.set_look(self.dressed.clone().filter(|_| !waits));
        lock(&self.chrome).look_waits = waits;
        waits
    }

    /// Applies the display mode to the scene, which makes it a new one.
    fn restyle(&mut self) {
        let mut chrome = lock(&self.chrome);
        for mesh in &mut Arc::make_mut(&mut self.scene).meshes {
            mesh.mode = chrome.mode;
        }
        // Every field whose colours are in the view has a key of its own.
        let mut keys = Vec::new();
        for f in self.frame.iter().flat_map(|f| f.fields.iter()) {
            let mut f = f.clone();
            if let Some(moves) = &self.moves {
                moves.apply_to(&mut f);
            }
            let shown = self.scene.meshes.iter().any(|m| m.entity == f.element)
                || self.scene.points.iter().any(|(e, _)| *e == f.element);
            if let Some((rows, limits)) = f.key().ok().zip(f.limits().ok()).filter(|_| shown) {
                let surface = self.scene.meshes.iter().any(|m| m.entity == f.element);
                let (element, field) = (f.element.to_string(), f.field.to_string());
                let (scan, name) = Default::default();
                let made = self.frame.iter().flat_map(|w| w.made.iter()).rfind(|m| m.element == f.field);
                let applied = made.and_then(|m| m.alignment.as_ref());
                keys.push(Key3d {
                    element,
                    field,
                    scan,
                    name,
                    short_scan: String::new(),
                    short_name: String::new(),
                    unit: f.unit(),
                    rows,
                    no_data: f.no_data,
                    not_judged: (f.no_match > 0).then(|| (f.no_match, f.text(f.search_m).unwrap_or_default())),
                    unsigned_edge: f.unsigned_edge,
                    other_scale: false,
                    surface,
                    hollows: surface && real::has_hollows(&self.scene, fid_overlay::cmap::hollow::HOLLOWS),
                    against_target: made.is_none_or(|m| !m.command.starts_with("compare.surface_actual")),
                    nominal: self.scene.lines.iter().any(|l| l.entity == f.element),
                    limits,
                    newer_fit: self.frame.iter().find_map(|w| {
                        let newer = w.fits.iter().filter(|fit| fits::is_newer(w, &f, fit));
                        newer.max_by_key(|fit| fit.at).map(|fit| fit.coarse)
                    }),
                    straight: f.straight,
                    outdated: applied.is_some_and(|a| a.current == Some(false)),
                    no_fit: made.is_some_and(|m| m.alignment.is_none()),
                    doubtful: made
                        .and_then(|m| fits::doubts(self.frame.as_deref()?, m))
                        .is_some_and(|w| w.iter().any(|w| w != fits::ABOVE_BEST)),
                    // A point without a value is neither inside nor outside.
                    outside: f.outside.map(|n| [n, f.samples.saturating_sub(f.no_data)]),
                    extremes: f.extremes.iter().filter_map(|e| Some((f.text(e.value).ok()?, e.clone()))).collect(),
                });
            }
        }
        // One colour then means two things in one picture.
        let edges = |k: &Key3d| k.rows.iter().map(|r| (r.from.clone(), r.to.clone())).collect::<Vec<_>>();
        let differ = keys.windows(2).any(|two| match two {
            [a, b] => (a.unit, edges(a)) != (b.unit, edges(b)),
            _ => false,
        });
        keys.iter_mut().for_each(|k| k.other_scale = differ);
        // A ring stays only on a place that a key still names.
        let named = |at: &Point| keys.iter().flat_map(|k| &k.extremes).any(|(_, e)| e.at == *at);
        if self.clicked.is_none() {
            self.mark = self.mark.filter(named);
        }
        self.content += u64::from(!same_colours(&chrome.keys, &keys));
        chrome.keys = keys;
        let plain = |id: &Uuid| !chrome.keys.iter().any(|k| k.element == id.to_string());
        let drawn = self.scene.meshes.iter().map(|m| &m.entity).chain(self.scene.points.iter().map(|(id, _)| id));
        let made = || self.frame.iter().flat_map(|f| f.made.iter());
        let is_target = |id: &Uuid| {
            let of_key = |m: &&fid_compose::Made| chrome.keys.iter().any(|k| k.field == m.element.to_string());
            made().filter(of_key).any(|m| m.from.get(1) == Some(id))
        };
        let lit = |id: &&Uuid| self.lit.contains(&id.to_string());
        let (selected, drawn): (Vec<&Uuid>, Vec<&Uuid>) = drawn.filter(|id| plain(id)).partition(lit);
        let any_selected = !selected.is_empty() && !chrome.keys.is_empty();
        let (targets, others): (Vec<&Uuid>, Vec<&Uuid>) = drawn.into_iter().partition(|id| is_target(id));
        let neighbour = [!targets.is_empty(), !others.is_empty()].map(|any| any && !chrome.keys.is_empty());
        (chrome.selected, chrome.neighbour) = (any_selected, neighbour);
        chrome.empty = self.scene.meshes.is_empty() && self.scene.points.is_empty();
        let bodies = ["scan.cloud", "scan.mesh", "scan.cad", "geo.mesh", "element.point_set"];
        let listed = self.listed.iter().flatten().filter(|r| bodies.contains(&r.kind.as_str())).count();
        chrome.alone = !chrome.empty && listed == 1;
        self.revision += 1;
        drop(chrome);
        self.dress();
        self.end_rest();
        self.name_keys();
        self.extent = self.measure();
    }

    /// What the hint at a control says beside its name, by the ID of the control.
    pub fn hint(&self, widget: &str) -> Option<String> {
        lock(&self.originals).get(widget).cloned()
    }

    /// Shows a failed reply in the problems panel.
    fn note(&self, reply: &Envelope) {
        let text = self.text.as_ref();
        let mut said = reply.clone();
        if let Ok(command) = CommandId::parse(&said.command_id) {
            said.command_id = self.dialogs.title(&command, text);
        }
        if let Some(error) = &mut said.error {
            let was = format!("{} {}: {}", reply.command_id, error.code.as_str(), error.message);
            error.message = self.dialogs.plain(&error.message, &self.names, text);
            let args = Args::new().with_text("command", &said.command_id).with_text("code", error.code.as_str());
            let line = names::say(text, "problems.msg.bus_error", &args.with_text("detail", &error.message));
            lock(&self.originals).insert(line, was);
        }
        let pushed = lock(&self.problems).push_bus_envelope(&said, None, FixContext::new());
        if let Err(e) = pushed {
            self.report("problems", &e.to_string());
        }
    }
    pub(crate) fn report(&self, code: &str, detail: &str) {
        let diagnostic = fid_shell::ProblemDiagnostic::new(code, "fid-desktop", detail);
        // The panel holds a bounded number of rows; a full one already asks for attention.
        let _ = lock(&self.problems).push_diagnostic(ProblemSeverity::Error, None, diagnostic);
    }

    /// Lists the fits that failed and were not replaced by a better one, as long as that is so.
    fn list_failed_fits(&self, labels: &BTreeMap<String, String>, replaced: &BTreeSet<String>) {
        lock(&self.problems).clear_source(fid_shell::ProblemSource::CataloguedState);
        for fit in self.frame.iter().flat_map(|f| f.fits.iter()) {
            let failed = !matches!(fit.status.as_str(), "ok" | "outdated") && !replaced.contains(&fit.id.to_string());
            if !failed {
                continue;
            }
            let name = |id: Option<Uuid>| id.and_then(|id| labels.get(&id.to_string()).cloned()).unwrap_or_default();
            let args = Args::new().with_text("scan", name(fit.measured)).with_text("target", name(fit.reference));
            let id = if fit.status == "not_converged" { "desktop.fit.failed_to_settle" } else { "desktop.fit.failed" };
            let said = names::say(self.text.as_ref(), id, &args);
            self.list("fit", &said, fid_shell::ProblemSource::CataloguedState);
        }
        // The faces of a scan that is inside out can find the wrong side of the target, or none.
        for f in self.frame.iter().flat_map(|f| f.fields.iter()).filter(|f| self.rooms.is_inside_out(&f.element)) {
            let name = labels.get(&f.element.to_string()).cloned().unwrap_or_default();
            let said =
                names::say(self.text.as_ref(), "desktop.compared_inside_out", &Args::new().with_text("name", name));
            self.list_as(ProblemSeverity::Warning, "inside_out", &said, fid_shell::ProblemSource::CataloguedState);
        }
    }

    /// Lists something that was refused, until something else was done: it was about the state before.
    pub(crate) fn list_refusal(&self, key: &str, text: &str) {
        self.list_as(ProblemSeverity::Warning, key, text, fid_shell::ProblemSource::BusError);
    }

    /// Says something to the person in the problems panel: a sentence, without a code.
    pub(crate) fn remark(&self, key: &str, text: &str) {
        self.list(key, text, fid_shell::ProblemSource::Diagnostic);
    }
    fn list(&self, key: &str, text: &str, source: fid_shell::ProblemSource) {
        // A fit that failed is one of these; everything else that is told here stops nobody.
        let is_failure = source == fid_shell::ProblemSource::CataloguedState;
        self.list_as(if is_failure { ProblemSeverity::Error } else { ProblemSeverity::Info }, key, text, source);
    }
    fn list_as(&self, severity: ProblemSeverity, key: &str, text: &str, source: fid_shell::ProblemSource) {
        let (Ok(reason), Ok(message)) =
            (fid_shell::ReasonCode::parse(&format!("desktop.{key}")), MessageId::parse("desktop.note"))
        else {
            return;
        };
        let args = Args::new().with_text("text", text);
        let note =
            fid_shell::Problem::new(severity, None, reason, message, args, source, FixContext::new(), None, false);
        let _ = lock(&self.problems).push_problem(note);
    }

    /// Takes what the host has to tell. It waits behind a control, so that it stops nobody.
    fn gather_remarks(&mut self) {
        let new = self.messages.take();
        if new.is_empty() {
            return;
        }
        self.remarks.extend(new.iter().map(|text| {
            let mut letters = text.chars();
            let first: String = letters.next().into_iter().flat_map(char::to_uppercase).collect();
            format!("{first}{}.", letters.as_str().trim_end_matches('.'))
        }));
        lock(&self.chrome).remarks = self.remarks.len();
        lock(&self.start).remarks = self.remarks.len();
    }
    /// Shows it at the control.
    pub(crate) fn show_remarks(&mut self) {
        let all = std::mem::take(&mut self.remarks);
        self.say(&all.join(" "));
        // What was read needs no control any more; it stays with the other messages.
        for (i, text) in all.iter().enumerate() {
            self.remark(&format!("opening_{i}"), text);
        }
        lock(&self.chrome).remarks = 0;
        lock(&self.start).remarks = 0;
    }

    /// Says something at the place where the person just acted.
    pub(crate) fn say(&self, text: &str) {
        let mut notice = lock(&self.notice);
        notice.said = Some(text.into());
        notice.outcome = false;
        notice.place = None;
        notice.next = None;
        notice.count += 1;
    }
    /// Who asks for it to be saved learns that it is.
    pub(crate) fn say_saved(&self) {
        let id = if self.read_only { "desktop.read_only.reason" } else { "desktop.saved" };
        self.say(&names::say(self.text.as_ref(), id, &Args::new()));
    }
    /// Whether the message on show has a button.
    pub(crate) fn offers_step(&self) -> bool {
        lock(&self.notice).next.is_some()
    }
    /// Ends it. Returns whether there was something.
    pub(crate) fn end_notice(&mut self) -> bool {
        let mut notice = lock(&self.notice);
        (notice.near, notice.next) = (None, None);
        notice.said.take().is_some() | notice.attention.take().is_some()
    }
    /// What a person asked for did not work: it is said where they are, and the problems panel has why.
    pub(crate) fn fail(&self, code: &str, detail: &str) {
        self.report(code, detail);
        self.say(&names::say(self.text.as_ref(), "desktop.not_done", &Args::new()));
    }

    /// Submits a command and shows the project as it is afterwards.
    pub fn submit(&mut self, command: &str, params: CValue) -> Result<Envelope, DesktopError> {
        let command = CommandId::parse(command).map_err(|e| DesktopError::Shell(e.to_string()))?;
        let reply = self.bus.submit(command, params);
        self.after(&reply);
        Ok(reply)
    }
    fn after(&mut self, reply: &Envelope) {
        self.gather_remarks();
        if let Some(ticket) = Worker::ticket(reply) {
            return self.wait_for(ticket, &reply.command_id, What::Command, false);
        }
        if let Some(next) = self.leads_to(reply) {
            return self.leave(next);
        }
        match reply.outcome {
            Outcome::Committed => {
                if ["journal.undo@1", "journal.redo@1"].contains(&reply.command_id.as_str()) {
                    self.fade();
                    self.before_fit = None;
                }
                self.fitted = match &reply.result {
                    Some(CValue::Obj(o)) if reply.command_id.starts_with("align.run_") => match o.get("alignment") {
                        Some(CValue::Str(id)) => Uuid::parse(id).ok(),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(CValue::Obj(result)) = &reply.result {
                    match result.get("report_id") {
                        Some(CValue::Str(id)) if reply.command_id == CREATE_REPORT_CMD => {
                            self.report_made = Some(id.clone());
                        }
                        _ => {}
                    }
                }
                self.has_changed = true;
                // What was said of the project before may not hold any more.
                lock(&self.notice).said = None;
                // What was refused before was about another state of the project.
                lock(&self.problems).clear_source(fid_shell::ProblemSource::BusError);
                // What was listed before may not hold, also when the new head cannot be read.
                lock(&self.findings).project_changed();
                // A scan that was turned the right way round is what the next step is about.
                if let (TURN_CMD, Some(CValue::Obj(made))) = (reply.command_id.as_str(), &reply.result) {
                    let id = |v: &CValue| if let CValue::Str(id) = v { Some(id.clone()) } else { None };
                    let first = match made.get("outputs") {
                        Some(CValue::Arr(rows)) => rows.first(),
                        _ => None,
                    };
                    let first =
                        first.and_then(|row| if let CValue::Obj(row) = row { row.get("element") } else { None });
                    self.turned_mesh = first.or_else(|| made.get("element")).and_then(id);
                }
                self.imported = reply.command_id.starts_with("import.").then(|| {
                    let listed = self.listed.iter().flatten().map(|r| r.entity_id.clone()).collect();
                    (listed, lock(&self.tree).selection().clone())
                });
                if reply.command_id == format!("{}@1", crate::scale::COMMAND) {
                    self.scales = self.scales_now();
                }
                let undone = self.step_taken(reply);
                self.refresh();
                if let Some((said, next)) = undone {
                    self.say(&said);
                    let mut notice = lock(&self.notice);
                    (notice.outcome, notice.next) = (true, next);
                }
                self.tell_file(reply);
                self.say_attention(reply);
                if Self::is_removal(&reply.command_id) {
                    let count = match &reply.result {
                        Some(CValue::Obj(o)) => match o.get("ids") {
                            Some(CValue::Arr(ids)) => ids.len(),
                            _ => 1,
                        },
                        _ => 1,
                    };
                    self.removed(count);
                }
                if reply.command_id.starts_with("import.") {
                    self.import_next();
                }
            }
            Outcome::Failed => {
                self.forget_files();
                self.refused.insert(reply.command_id.clone());
                // That there is nothing to undo is no problem of the project.
                let barrier = |e: &fid_surface::ErrorBody| {
                    ["cannot undo across", "no command was committed"].iter().any(|w| e.message.contains(w))
                };
                if reply.command_id == "journal.undo@1" && reply.error.as_ref().is_some_and(barrier) {
                    return self.say(&names::say(self.text.as_ref(), "desktop.undo.not_this", &Args::new()));
                }
                self.note(reply);
                // A form that came back says it itself.
                if self.dialog.is_none() {
                    let name = CommandId::parse(&reply.command_id).map(|c| self.dialogs.title(&c, self.text.as_ref()));
                    let args = Args::new().with_text("name", name.unwrap_or_default());
                    // After a fault of the program itself nobody knows, and a second import would be wrong.
                    let unsure = reply.error.as_ref().is_some_and(|e| e.code == ErrorCode::InternalError);
                    let id = if unsure { "desktop.not_certain" } else { "desktop.not_done_named" };
                    self.say(&names::say(self.text.as_ref(), id, &args));
                }
                // After a fault inside the bus the entry may be written or not: read the project.
                if reply.error.as_ref().is_some_and(|e| e.code == ErrorCode::InternalError) {
                    self.refresh();
                }
            }
            _ => {
                if reply.command_id.starts_with("import.") {
                    self.forget_files();
                }
                self.say_result(reply);
                self.say_attention(reply);
            }
        }
    }

    /// Says what an answer wants to be noticed before its numbers are read, such as a scan that is 25 times as large as
    /// its target. The words are those of the command. They stand in the message, before what it says else, and stay in
    /// the problems panel.
    fn say_attention(&self, reply: &Envelope) {
        let Some(CValue::Obj(result)) = &reply.result else { return };
        let words = match result.get("attention") {
            Some(CValue::Str(one)) => vec![one.clone()],
            Some(CValue::Arr(all)) => {
                all.iter().filter_map(|w| if let CValue::Str(w) = w { Some(w.clone()) } else { None }).collect()
            }
            _ => return,
        };
        let said = words.iter().filter(|w| !w.trim().is_empty()).map(String::as_str).collect::<Vec<_>>().join(" ");
        if said.is_empty() {
            return;
        }
        {
            let mut notice = lock(&self.notice);
            (notice.attention, notice.outcome) = (Some(said.clone()), true);
            notice.count += 1;
        }
        self.list_as(ProblemSeverity::Warning, "attention", &said, fid_shell::ProblemSource::Diagnostic);
    }

    /// Says what a command answered that changed nothing in the project.
    fn say_result(&mut self, reply: &Envelope) {
        let Ok(command) = CommandId::parse(&reply.command_id) else { return };
        let name = self.dialogs.title(&command, self.text.as_ref());
        let args = Args::new().with_text("name", &name);
        let (id, args) = match &reply.request_id {
            Some(request) => ("desktop.requested", args.with_text("id", request)),
            None => {
                let whole = reply.result.as_ref().map(details::brief).unwrap_or_default();
                let mut short: String = whole.chars().take(MAX_RESULT_CHARS).collect();
                if short.len() < whole.len() {
                    short.push_str("...");
                }
                match reply.result.as_ref().map(details::written) {
                    Some((text, left_out)) => {
                        self.answer = Some((name, text));
                        if short.is_empty() {
                            return self.remark("result", &names::say(self.text.as_ref(), "desktop.done_look", &args));
                        }
                        // What Details holds is said as it is.
                        let id = if left_out { "desktop.done_part" } else { "desktop.done" };
                        (id, args.with_text("result", short))
                    }
                    None => ("desktop.done_plain", args),
                }
            }
        };
        self.remark("result", &names::say(self.text.as_ref(), id, &args));
    }

    // ------------------------------------------------------------------ commands that take time

    /// From now on commands run while the window goes on. `wake` is called, on another thread,
    /// when [`Session::poll`] has something to take.
    pub fn run_in_background(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.background = true;
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        self.wake = Some(Arc::clone(&wake));
        self.worker.on_done(Box::new(move || wake()));
    }

    pub(crate) fn wait_for(&mut self, ticket: u64, command: &str, what: What, form: bool) {
        // A command that was submitted has a valid name.
        let Ok(command) = CommandId::parse(command) else { return };
        let near = lock(&self.notice).near.clone();
        let since = Instant::now();
        self.waiting.push_back(Waiting { ticket, command, since, what, form, cancelled: false, near });
        self.show_running();
    }

    /// Whether calls have not answered yet.
    pub fn is_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// The same for what a person just asked for, who is told so.
    pub(crate) fn must_wait(&mut self) -> bool {
        let busy = self.is_busy();
        if busy {
            self.say(&names::say(self.text.as_ref(), "desktop.busy", &Args::new()));
        }
        busy
    }
    /// Whether a command runs, so that nothing else can be started. The window then says so.
    pub(crate) fn is_busy(&mut self) -> bool {
        let busy = self.is_closing() || self.waiting.iter().any(|w| w.what == What::Command);
        lock(&self.chrome).wait |= busy;
        busy
    }

    /// Runs a part of the session whose first command may take time.
    pub(crate) fn later<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        self.worker.later(self.background);
        let done = run(self);
        self.worker.later(false);
        done
    }

    /// Shows what runs. A view is named only when it takes long. Returns whether that is news.
    pub fn show_running(&mut self) -> bool {
        // A cancel that came before the call began is asked again.
        for w in self.waiting.iter().filter(|w| w.cancelled) {
            self.worker.cancel(w.ticket);
        }
        let shown = self.waiting.iter().find(|w| match w.what {
            What::Command => true,
            What::View => w.since.elapsed().as_millis() > 400,
            // The start screen says it itself.
            What::Look | What::Create | What::Place | What::Rest => false,
        });
        let shown = shown.map(|w| {
            let name = if w.what == What::View {
                names::say(self.text.as_ref(), "desktop.view.updating", &Args::new())
            } else {
                self.dialogs.title(&w.command, self.text.as_ref())
            };
            (name, w.since.elapsed().as_secs(), w.what == What::Command)
        });
        let mut chrome = lock(&self.chrome);
        let news = chrome.running != shown;
        chrome.running = shown;
        news
    }

    /// Begins to close: asks a running command to stop. Returns whether the window can go at once;
    /// if not, it says what it waits for, because the project stays locked until then.
    pub fn begin_close(&mut self) -> bool {
        self.cancel();
        let busy = self.waiting.iter().any(|w| w.what == What::Command);
        lock(&self.chrome).closing = busy;
        !busy
    }
    pub(crate) fn is_closing(&self) -> bool {
        lock(&self.chrome).closing
    }

    /// Asks the command that runs to stop.
    pub fn cancel(&mut self) {
        if let Some(w) = self.waiting.iter_mut().find(|w| w.what == What::Command) {
            w.cancelled = true;
            self.worker.cancel(w.ticket);
        }
    }

    /// Takes the replies that have come. Returns whether there were any.
    pub fn poll(&mut self) -> bool {
        let mut any = self.found_direction() | self.take_files();
        while let Some((ticket, reply)) = self.worker.done() {
            let Some(at) = self.waiting.iter().position(|w| w.ticket == ticket) else { continue };
            let Some(waited) = self.waiting.remove(at) else { continue };
            let reply = self.bus.answered(&waited.command, &reply);
            any |= waited.what != What::Look;
            match waited.what {
                What::View => self.published(&reply),
                What::Look => any |= self.compare_head(&reply),
                What::Create => self.created(&reply),
                What::Place => self.placed(&reply),
                What::Rest => self.rested(&reply),
                What::Command => {
                    lock(&self.chrome).wait = false;
                    self.answered(&waited, &reply);
                }
            }
            if self.waiting.is_empty() && std::mem::take(&mut self.publish_again) {
                self.publish();
            }
        }
        if any {
            self.show_running();
        }
        any
    }

    /// Takes every reply, for tests and still images.
    pub fn finish(&mut self) {
        while self.is_waiting() || self.search.is_some() {
            if !self.poll() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn answered(&mut self, waited: &Waiting, reply: &Envelope) {
        let stopped = reply.outcome == Outcome::Cancelled;
        let failed = stopped || reply.outcome == Outcome::Failed;
        if stopped {
            let name = self.dialogs.title(&waited.command, self.text.as_ref());
            let said = names::say(self.text.as_ref(), "desktop.view.cancelled", &Args::new().with_text("name", name));
            self.remark("cancelled", &said);
            self.forget_files();
        }
        // Only what was written is news: a failure has its own row, and an answer changed nothing.
        if waited.cancelled && reply.outcome == Outcome::Committed {
            let name = self.dialogs.title(&waited.command, self.text.as_ref());
            // Undo takes back what an undo did only as a redo, so it is not offered there.
            let steps = ["journal.undo@1", "journal.redo@1"].contains(&waited.command.as_str());
            let id = if steps { "desktop.view.too_late" } else { "desktop.view.too_late_undo" };
            let said = names::say(self.text.as_ref(), id, &Args::new().with_text("name", name));
            self.remark("cancelled", &said);
        }
        // What was typed is not lost: the form comes back, with what the bus says about it.
        // After a fault of the program nobody knows whether it was done, and a form that is ready to be sent
        // again invites to do it twice.
        let unsure = reply.error.as_ref().is_some_and(|e| e.code == ErrorCode::InternalError);
        // Nothing in the form of a fit helps where the two lie too far apart: another step does.
        if waited.form && failed && !stopped && dialog::lies_too_far(reply) && self.dialog.is_none() {
            let args = self.dialogs.parts();
            self.dialogs.close();
            let said = names::say(self.text.as_ref(), "desktop.fit.too_far", &Args::new());
            self.say(&said);
            lock(&self.notice).outcome = true;
            self.list_refusal("fit", &said);
            return self.offer("align.run_prealign@1", args);
        }
        if waited.form && failed && !unsure && self.dialog.is_none() {
            self.dialogs.refused(reply, &self.names, self.text.as_ref());
            self.show_dialog(dialog::FORM);
        } else if waited.form && self.dialog.is_none() {
            self.dialogs.close();
        }
        if !stopped {
            if failed {
                // It belongs to what asked for it, whatever was pressed meanwhile.
                lock(&self.notice).near.clone_from(&waited.near);
            }
            self.after(reply);
        }
        // A name that was refused comes back to be corrected.
        if let Some((id, name)) = self.naming.take().filter(|_| failed) {
            let mut tree = lock(&self.tree);
            if tree.begin_rename(&id).is_ok() {
                tree.set_rename_text(&name);
            }
        }
    }

    // ------------------------------------------------------------------ the camera

    pub fn camera(&self) -> &CameraController {
        &self.camera
    }
    fn view_port(&self) -> fid_view::state::Viewport {
        fid_view::state::Viewport { width_px: self.viewport[0], height_px: self.viewport[1] }
    }

    /// The bounding sphere of what is shown.
    fn bounds(&self) -> Option<BoundingSphere> {
        self.extent
    }
    fn measure(&self) -> Option<BoundingSphere> {
        let meshes = self.scene.meshes.iter().flat_map(|m| m.vertices.iter().map(|v| v.position));
        let points = self.scene.points.iter().flat_map(|(_, p)| p.iter().map(|s| s.position));
        BoundingSphere::from_points(&meshes.chain(points).collect::<Vec<_>>())
    }

    /// Turns the view to the extreme that a button of a key names, and marks its place.
    pub(crate) fn show_extreme(&mut self, button: &str) {
        let place = {
            let chrome = lock(&self.chrome);
            let of = |(k, key): (usize, &Key3d)| {
                let at = EXTREMES.iter().position(|e| button == format!("{}{e}", key_id(k)))?;
                key.extremes.get(at).cloned()
            };
            chrome.keys.iter().enumerate().find_map(of)
        };
        let (Some((value, place)), Some(bounds)) = (place, self.bounds()) else { return };
        self.unmark();
        let towards = unit(sub(self.camera.live.eye_m, self.camera.live.target_m));
        let (scene, at, facing, reach) = (Arc::clone(&self.scene), place.at, place.facing, bounds.radius_m);
        let stop = Arc::new(AtomicBool::new(false));
        let told = Arc::clone(&stop);
        let look = move || worst::eye_direction(&scene, at, facing, towards, reach, &told);
        let Some(wake) = self.wake.clone() else {
            let from = look();
            return self.see_extreme(&value, &place, from);
        };
        // A large mesh takes seconds, so the window goes on meanwhile.
        let (tell, answer) = std::sync::mpsc::channel();
        let search = std::thread::Builder::new().name("free view".into()).spawn(move || {
            // Nobody waits any more when the search was given up.
            if tell.send(look()).is_ok() {
                wake();
            }
        });
        match search {
            Ok(_) => {
                self.search = Some(Search { button: button.to_string(), stop, value, place, answer });
                lock(&self.chrome).searching = true;
            }
            Err(e) => self.report("thread", &e.to_string()),
        }
    }

    /// Takes the direction that a search has found. Returns whether there is something new to show.
    fn found_direction(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let from = match self.search.as_ref().map(|s| s.answer.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return false,
            Some(Ok(from)) => from,
            // The search ended with a fault: nothing was found.
            Some(Err(TryRecvError::Disconnected)) => None,
        };
        if let Some(search) = self.search.take() {
            lock(&self.chrome).searching = false;
            self.see_extreme(&search.value, &search.place, from);
        }
        true
    }

    /// Turns the view to a place from a direction that shows it, or says that there is none.
    fn see_extreme(&mut self, value: &str, place: &Extreme, from: Option<Point>) {
        let Some(bounds) = self.bounds() else { return };
        let (now, view_port) = (self.camera.live, self.view_port());
        let towards = unit(sub(now.eye_m, now.target_m));
        // A ring on what lies before the place would name the wrong one.
        lock(&self.chrome).hidden = from.is_none().then(|| value.to_string());
        let Some(from) = from else { return };
        // The present view, seen from there: the up direction is Z, or Y when the eye looks along Z.
        let up = if from == towards {
            now.up
        } else if from[2].abs() > 0.99 {
            [0., 1., 0.]
        } else {
            [0., 0., 1.]
        };
        let eye_m = std::array::from_fn(|k| place.at[k] + from[k]);
        let turned = Camera { eye_m, target_m: place.at, up, ..now };
        // Near enough to see the spot, far enough to see where on the part it is.
        let around = BoundingSphere { center_m: place.at, radius_m: bounds.radius_m * 0.35 };
        self.camera.fit_bounds(around, view_port, false);
        if let Some(anim) = &mut self.camera.anim {
            anim.end = fit_camera(&turned, around, view_port);
        }
        self.mark = Some(place.at);
    }

    /// Who turns the view is looking at something else, so a late answer must not turn it again.
    fn give_up_search(&mut self) {
        if self.search.take().is_some() {
            lock(&self.chrome).searching = false;
        }
    }
    fn unmark(&mut self) {
        // What was asked about a place comes too late now.
        self.place_wanted = false;
        (self.mark, self.search, self.clicked) = (None, None, None);
        let mut chrome = lock(&self.chrome);
        (chrome.hidden, chrome.searching) = (None, false);
    }
    pub fn fit(&mut self) {
        self.unmark();
        self.fit_all();
    }
    /// The same without an end to what was asked about a place.
    fn fit_all(&mut self) {
        if let Some(bounds) = self.bounds() {
            self.camera.fit_bounds(bounds, self.view_port(), false);
            self.fill_view();
        }
    }
    pub fn look_along(&mut self, view: StdView) {
        self.unmark();
        let (tree, world) = (FrameTree::new(), None::<FrameId>);
        self.camera.apply_std_view(view, &tree, world, self.bounds(), self.view_port(), false);
        self.fill_view();
    }

    /// Moves the end of the camera transition so that what is shown fills the part of the view
    /// beside the colour key. A sphere around a flat part would leave most of the view empty.
    fn fill_view(&mut self) {
        let (Some(bounds), Some(anim)) = (self.bounds(), &mut self.camera.anim) else { return };
        let meshes = self.scene.meshes.iter().flat_map(|m| m.vertices.iter().map(|v| v.position));
        let points = self.scene.points.iter().flat_map(|(_, p)| p.iter().map(|s| s.position));
        let aspect = f64::from(self.viewport[0]) / f64::from(self.viewport[1].max(1));
        let key = if self.key_share < 0.4 { self.key_share } else { 0. };
        if let Some(end) = fill(&anim.end, bounds.center_m, meshes.chain(points), aspect, key) {
            anim.end = end;
            self.camera.set_pivot(bounds.center_m);
        }
        self.framed = self.camera.anim.as_ref().map(|a| a.end);
    }
    /// Moves the camera with the pointer. Nothing is journaled (REQ-008).
    pub fn drag(&mut self, how: Drag, dx: f64, dy: f64) {
        self.give_up_search();
        self.turned = Some(Instant::now());
        match how {
            Drag::Orbit => self.camera.orbit(dx / PIXELS_PER_RADIAN, dy / PIXELS_PER_RADIAN),
            Drag::Pan => self.camera.pan(dx, dy, self.view_port()),
        }
    }
    /// Zooms by wheel steps towards a point of the viewport in pixels.
    pub fn zoom(&mut self, steps: f64, at: Option<[f64; 2]>) {
        self.give_up_search();
        self.turned = Some(Instant::now());
        let [w, h] = self.viewport.map(f64::from);
        let ndc = at.map(|[x, y]| [2. * x / w - 1., 1. - 2. * y / h]);
        self.camera.zoom(1.15_f64.powf(steps.clamp(-10., 10.)), ndc, self.view_port());
    }
    /// Advances a camera transition. Returns whether the camera moved.
    pub fn step(&mut self, dt_ms: f64) -> bool {
        self.camera.step(dt_ms)
    }
    /// Ends a camera transition at once, for a still image.
    pub fn settle(&mut self) {
        self.camera.step(1e6);
    }

    /// The scene of the measuring look and its revision, and the view of it at a size.
    pub fn scene(&self) -> (&Scene, u64) {
        (&self.scene, self.revision)
    }
    /// The number of what the scene shows, for [`View3d::can_follow`].
    pub fn content(&self) -> u64 {
        self.content
    }
    pub fn view_state(&self, size: [u32; 2]) -> ViewState {
        let mut view = self.frame.as_ref().map_or_else(|| default_view_state(size[0], size[1]), |f| f.view.clone());
        view.viewport = fid_view::state::Viewport { width_px: size[0], height_px: size[1] };
        view.camera = self.camera.live;
        // Zooming in moves the eye into the range that the last fit gave, so the range follows.
        if let Some(b) = self.bounds() {
            let forward = fid_view::draw::unit(sub(view.camera.target_m, view.camera.eye_m));
            let depth = dot(sub(b.center_m, view.camera.eye_m), forward);
            let radius = b.radius_m.max(1e-4) * 1.1;
            let far = (depth + radius).max(radius);
            view.camera.near_m = (depth - radius).max(far * 1e-4);
            view.camera.far_m = far.max(view.camera.near_m * 2.);
        }
        view
    }

    /// The colour behind the scene.
    pub(crate) fn backdrop(&self) -> Result<fid_shell::Rgb8, DesktopError> {
        let tokens = self.theme.active_tokens().ok_or_else(|| DesktopError::Shell("no theme".into()))?;
        // Every map stands on the same background, whatever the theme (D-094).
        let mapped = !lock(&self.chrome).keys.is_empty();
        Ok(hex(MAP_BACKGROUND).filter(|_| mapped).unwrap_or(tokens.color_of(UiStyleToken::SurfaceSunken)))
    }

    /// The element shown at a point of the viewport, in its pixels, at the live camera.
    pub fn element_at(&self, view: &mut View3d, at: [f64; 2]) -> Result<Option<String>, DesktopError> {
        Ok(self.hit_at(view, at)?.map(|(entity, _)| entity.to_string()))
    }

    /// The same with the triangle or the point of it.
    fn hit_at(&self, view: &mut View3d, at: [f64; 2]) -> Result<Option<(Uuid, Id)>, DesktopError> {
        let size = self.viewport;
        let pixel = at.map(|v| v.max(0.) as u32);
        let id = view.pick(self.scene(), &self.view_state(size), size, self.backdrop()?, pixel)?;
        let Some((hit, frame)) = id.zip(self.frame.as_ref()) else { return Ok(None) };
        // A retired ID is a miss; a drawable made from an element, such as a glyph, stands for it.
        let slot = frame.table.resolve(hit[0]).map_err(|e| DesktopError::Render(e.to_string()))?;
        Ok(match slot {
            Some(Slot::Live(identity)) => Some((identity.entity(), hit)),
            _ => None,
        })
    }

    /// Selects what a click in the viewport points at. A plain click beside everything clears
    /// the selection.
    pub fn pick(&mut self, view: &mut View3d, at: [f64; 2], mode: SelectMode) -> Result<(), DesktopError> {
        self.dock.focus(&panel(VIEWPORT_PANEL_ID)?)?;
        let hit = self.hit_at(view, at)?;
        // The place of the last click is not the one of this.
        self.unmark();
        if let Some((entity, id)) = hit.filter(|_| mode == SelectMode::Replace) {
            self.place_wanted = true;
            self.read_place(entity, id, at, What::Place);
        }
        match hit.map(|(entity, _)| entity.to_string()) {
            // A range of rows has no meaning between points of a picture: Shift adds.
            Some(entity) if mode == SelectMode::Extend => {
                if !self.selection().contains(&entity) {
                    self.press_tree(&entity, false, SelectMode::Toggle)?;
                }
            }
            Some(entity) => self.press_tree(&entity, false, mode)?,
            None if mode == SelectMode::Replace && !self.selection().is_empty() => {
                lock(&self.tree).set_selection([]);
                self.publish();
            }
            None => {}
        }
        Ok(())
    }

    /// Reads the place in the middle of the view, if a key has asked for it. That needs the picture, which whoever
    /// shows the window has. Returns whether it was so.
    pub fn read_aimed(&mut self, view: &mut View3d) -> Result<bool, DesktopError> {
        if !std::mem::take(&mut self.aimed) {
            return Ok(false);
        }
        let middle = self.viewport.map(|v| f64::from(v) / 2.);
        if self.hit_at(view, middle)?.is_some() {
            self.pick(view, middle, SelectMode::Replace)?;
        } else {
            self.unmark();
            self.say(&names::say(self.text.as_ref(), "desktop.place.nothing", &Args::new()));
        }
        Ok(true)
    }

    /// Reads the place on which the pointer rests, for a hint beside it. Nothing is selected and nothing is said.
    /// It gives way to everything that someone asked for.
    pub fn rest(&mut self, view: &mut View3d, at: [f64; 2]) -> Result<(), DesktopError> {
        let gives_way = |w: &Waiting| matches!(w.what, What::Command | What::Place | What::Rest);
        if self.dialog.is_some() || self.camera.anim.is_some() || self.waiting.iter().any(gives_way) {
            return Ok(());
        }
        if let Some((entity, id)) = self.hit_at(view, at)? {
            self.resting = Some(at);
            self.read_place(entity, id, at, What::Rest);
        }
        Ok(())
    }
    /// The pointer went on, or the view did. Returns whether a hint was on show.
    pub fn end_rest(&mut self) -> bool {
        self.resting = None;
        self.rest.take().is_some()
    }
    /// The hint at the place on which the pointer rests.
    pub fn rest_said(&self) -> Option<&str> {
        self.rest.as_ref().map(|(said, _)| said.as_str())
    }
    /// Takes what was read where the pointer rests. A fault is no news to whoever only moved the pointer.
    fn rested(&mut self, reply: &Envelope) {
        let Some(at) = self.resting else { return };
        let Some(read) = reply.result.as_ref().and_then(Read::of) else { return };
        let say = |id: &str, args: &Args| names::say(self.text.as_ref(), id, args);
        let said = self.place_words(&read, true).unwrap_or_else(|| {
            let name = names::path(&lock(&self.tree), &read.entity).unwrap_or_default();
            let [x, y, z] = &read.coords;
            let args = Args::new().with_text("x", x.as_str()).with_text("y", y.as_str()).with_text("z", z.as_str());
            say("desktop.place.rest", &args.with_text("name", name).with_text("unit", read.unit.as_str()))
        });
        self.rest = Some((said, at.map(|v| v as f32)));
    }

    /// Asks what is at a place that was clicked, or on which the pointer rests.
    fn read_place(&mut self, entity: Uuid, id: Id, at: [f64; 2], what: What) {
        let size = self.viewport.map(f64::from);
        let Some(hit) = place::hit(&self.scene, &self.camera.live, id, at, size) else { return };
        let mut args = BTreeMap::from([("entity".to_string(), CValue::Str(entity.to_string()))]);
        let (name, value) = match hit {
            place::Hit::Point(i) => ("index", CValue::Num(i.into())),
            place::Hit::On(p) => {
                let Some(p) = self.moves.as_ref().map_or(Some(p), |m| m.in_file(&entity, p)) else { return };
                ("point_m", CValue::Arr(p.map(CValue::Num).to_vec()))
            }
        };
        args.insert(name.into(), value);
        // The coordinates are those of the picture: where the comparison or the fit has put the part.
        let by = self.fit_that_placed(&entity).map(|f| f.id.to_string());
        args.insert("frame".into(), CValue::Str(by.unwrap_or_else(|| "none".into())));
        let shown = self.frame.iter().flat_map(|f| f.fields.iter()).find(|f| f.element == entity);
        if let Some(field) = shown {
            args.insert("field".into(), CValue::Str(field.field.to_string()));
            args.insert("unit".into(), CValue::Str(field.unit().into()));
        }
        let Ok(command) = CommandId::parse(READOUT_CMD) else { return };
        self.worker.later(self.background);
        let reply = self.bus.submit(command.clone(), CValue::Obj(args));
        self.worker.later(false);
        match Worker::ticket(&reply) {
            Some(ticket) => self.wait_for(ticket, command.as_str(), what, false),
            None if what == What::Rest => self.rested(&reply),
            None => self.placed(&reply),
        }
    }

    /// The alignment that put an element where it is drawn, if it still holds.
    fn fit_that_placed(&self, id: &Uuid) -> Option<&fid_compose::Fit> {
        let by = self.moves.as_ref()?.placed_by(id)?;
        self.frame.as_ref()?.fits.iter().find(|f| f.id == *by && f.is_usable())
    }

    /// Takes what was read at a place: a ring marks it, a sentence says it, and the details keep it.
    fn placed(&mut self, reply: &Envelope) {
        // Another place was clicked since.
        if !self.place_wanted || self.waiting.iter().any(|w| w.what == What::Place) {
            return;
        }
        if reply.outcome != Outcome::Computed {
            return self.note(reply);
        }
        let Some(read) = reply.result.as_ref().and_then(Read::of) else { return };
        let Ok(entity) = Uuid::parse(&read.entity) else { return };
        let still = self.moves.as_ref().map_or(read.sample_m, |m| m.in_picture(&entity, read.sample_m));
        self.mark = Some(still);
        // Beside colours a part without them raises the question why. Without any the click has selected the part, and
        // that is all there is to say; whoever does not see that has asked with a key.
        let by_key = self.focused_widget() == Some("viz.viewport/canvas") || !lock(&self.chrome).keys.is_empty();
        let plain = || {
            let name = names::path(&lock(&self.tree), &read.entity).unwrap_or_default();
            names::say(self.text.as_ref(), "desktop.place.not_compared", &Args::new().with_text("name", name))
        };
        if let Some(said) = self.place_words(&read, false).or_else(|| by_key.then(plain)) {
            self.say(&said);
            let size = self.viewport.map(f64::from);
            let at = crate::worst::pixel(&self.camera.live, still, size);
            lock(&self.notice).place = at.map(|at| at.map(|v| v as f32));
        }
        self.clicked = Some(read);
        self.content += 1;
    }

    /// The deviation at a place in a sentence; none without one. The `short` one is for a hint, which must not cover
    /// much of the part: without the name, and with a tolerance only where there is one.
    fn place_words(&self, read: &Read, short: bool) -> Option<String> {
        let deviation = read.deviation.as_ref()?;
        let say = |id: &str, args: &Args| names::say(self.text.as_ref(), id, args);
        let name = names::path(&lock(&self.tree), &read.entity).unwrap_or_default();
        let args = Args::new().with_text("name", name).with_text("unit", read.unit.as_str());
        let Some(value) = &deviation.value else {
            let id = if deviation.excluded { "desktop.place.left_out" } else { "desktop.place.not_judged" };
            return Some(say(id, &args));
        };
        let args = args.with_text("value", place::signed(value));
        let id = match (read.nearest, short) {
            (true, false) => "desktop.place.nearest",
            (false, false) => "desktop.place.here",
            (true, true) => "desktop.place.short_nearest",
            (false, true) => "desktop.place.short_here",
        };
        let or = |side: &Option<String>| side.clone().unwrap_or_else(|| "...".into());
        let [lower, upper] = &deviation.limits;
        let limits = Args::new().with_text("lower", or(lower)).with_text("upper", or(upper));
        let limits = match deviation.inside {
            Some(true) => say("desktop.place.inside", &limits),
            Some(false) => say("desktop.place.outside", &limits),
            None if short => return Some(say(id, &args)),
            None => say("desktop.key.no_limits", &Args::new()),
        };
        Some([say(id, &args), limits].join(". "))
    }

    /// The place that was clicked, for the details of its element.
    fn place_lines(&self, tree: &ElementTree, row: &TreeRowModel) -> Vec<(&'static str, String)> {
        let Some(read) = self.clicked.as_ref().filter(|p| p.entity == row.entity_id) else { return Vec::new() };
        let say = |id: &str, args: &Args| names::say(self.text.as_ref(), id, args);
        let mut lines = Vec::new();
        if let Some(d) = &read.deviation {
            let value = d.value.as_ref().map(|v| format!("{} {}", place::signed(v), read.unit));
            let value = value.unwrap_or_else(|| say("desktop.details.place_not_judged", &Args::new()));
            lines.push(("place_deviation", value));
        }
        let [x, y, z] = &read.coords;
        let args = Args::new().with_text("x", x.as_str()).with_text("y", y.as_str()).with_text("z", z.as_str());
        let args = args.with_text("unit", read.unit.as_str());
        let id = Uuid::parse(&read.entity).ok();
        let onto = id.and_then(|id| self.fit_that_placed(&id)?.reference);
        let onto = onto.and_then(|target| names::path(tree, &target.to_string()));
        let said = match onto {
            Some(onto) => say("desktop.details.place_on", &args.with_text("name", onto)),
            None => say("desktop.details.place_own", &args),
        };
        lines.push(("place", said));
        if read.nearest {
            lines.push(("place_nearest", say("desktop.details.place_nearest_point", &Args::new())));
        }
        lines
    }

    /// Notes that the scene cannot be drawn, or that it can. Returns whether that is news.
    pub(crate) fn view_failed(&self, why: Option<String>) -> bool {
        let mut chrome = lock(&self.chrome);
        let news = chrome.fault != why;
        chrome.fault = why;
        news
    }

    // ------------------------------------------------------------------ painting

    pub fn theme(&self) -> &ThemeRuntime {
        &self.theme
    }
    pub fn set_theme(&mut self, theme: ThemeId) {
        self.theme_id = theme;
        self.theme = ThemeRuntime::load_or_fallback(None, setting(theme), theme);
        lock(&self.status).sync_layout_mode_from_theme(theme);
    }
    /// What the renderer reports, for the status bar and the notice of the CPU fallback. Returns
    /// whether a panel shows something else now.
    pub fn set_renderer(&mut self, view: &View3d, now_ms: u64) -> bool {
        let before = std::mem::replace(&mut lock(&self.chrome).cpu, view.is_cpu());
        let counted = view.render_info().is_some_and(|mut info| {
            // The renderer leaves out only triangles that face away or lie outside the view. The bar
            // would warn that the part is not shown whole.
            info.triangles.displayed = info.triangles.total;
            lock(&self.status).apply_render_info(&info, now_ms)
        });
        let instead = view.instead().map(|why| match why {
            Instead::Transparent => "transparent",
            Instead::Cut => "cut",
            Instead::Room => "room",
        });
        let slow = view.is_look_slow();
        let mut chrome = lock(&self.chrome);
        let look = std::mem::replace(&mut chrome.look, (instead, slow));
        let news = chrome.realistic && look != chrome.look;
        counted || before != view.is_cpu() || news
    }

    fn scale_context(&self) -> PanelScaleContext {
        self.theme.panel_scale_context().unwrap_or_default()
    }

    /// The table with every column stands behind the results as soon as it has a row: an empty one only asks what is
    /// missing.
    fn show_table(&mut self) -> Result<(), DesktopError> {
        let (table, results) = (panel(RESULTS_PANEL_ID)?, panel(FINDINGS_PANEL_ID)?);
        if self.is_start() || lock(&self.results).total_len() == 0 || self.dock.open_panel_ids().contains(&table) {
            return Ok(());
        }
        let before = self.dock.focused().cloned();
        self.dock.tab_panel(&results, &table)?;
        self.dock.focus(&results)?;
        if let Some(before) = before {
            self.dock.focus(&before)?;
        }
        Ok(())
    }

    /// The notice is a panel of its own while something is said, so that a screen reader has it too.
    fn float_notice(&mut self) -> Result<(), DesktopError> {
        let id = panel(NOTICE_PANEL_ID)?;
        let wanted = {
            let notice = lock(&self.notice);
            notice.said.is_some() || notice.attention.is_some()
        };
        let there = self.notice_floats;
        if wanted && !there {
            let before = self.dock.focused().cloned();
            self.dock.float_panel(&id, 0, WindowRect { x: 0, y: 0, width: 420, height: 48 })?;
            if let Some(before) = before {
                self.dock.focus(&before)?;
            }
        } else if there && !wanted {
            self.dock.close(&id)?;
        }
        self.notice_floats = wanted;
        Ok(())
    }

    /// Paints the window at a size and a scale. Panels that scroll by rows get as many rows as
    /// fit, so a second pass runs when the number changes.
    pub fn paint(&mut self, fonts: &mut Fonts, size: [u32; 2], scale: f32) -> Result<Frame, DesktopError> {
        self.scale = scale;
        self.fill_details();
        self.float_notice()?;
        self.show_table()?;
        let mut frame = self.paint_once(fonts, size, scale)?;
        // A key that hides much of the part, or does not fit, says less.
        let room = frame.viewports.first().map(|v| (pixels(v.rect), scale.to_bits()));
        let said = |k: &Key3d| {
            let notes =
                [k.not_judged.is_some(), k.unsigned_edge, k.other_scale, k.outdated, k.newer_fit.is_some(), k.doubtful];
            format!("{} {} {} {notes:?}", k.field, k.rows.len(), k.scan)
        };
        // The realistic look has more to say.
        let look = lock(&self.chrome).realistic.then(|| "realistic".to_string());
        let keys = lock(&self.chrome).keys.iter().map(said).chain(look).collect::<Vec<_>>();
        if self.key_room.as_ref() != Some(&(room, keys.clone())) {
            self.key_room = Some((room, keys));
            if std::mem::replace(&mut lock(&self.chrome).key_level, 0) != 0 {
                frame = self.paint_once(fonts, size, scale)?;
            }
            while !self.keys_leave_room(&frame) && lock(&self.chrome).key_level + 1 < KEY_LEVELS {
                lock(&self.chrome).key_level += 1;
                frame = self.paint_once(fonts, size, scale)?;
            }
        }
        // A coloured surface without its key can be misread, so the window says that it is missing.
        let missing = {
            let mut chrome = lock(&self.chrome);
            let missing = key_bounds(&frame).count() < chrome.keys.len();
            std::mem::replace(&mut chrome.key_missing, missing) != missing
        };
        if self.fit_rows(&frame, scale) || missing {
            frame = self.paint_once(fonts, size, scale)?;
        }
        // The keys may have led to a widget that is scrolled away: it is brought into view, once.
        if std::mem::take(&mut self.follow_focus) {
            let by_rows = [TREE_PANEL_ID, RESULTS_PANEL_ID, PROBLEMS_PANEL_ID];
            if let Some((id, by)) = frame.focus_is_off().filter(|(id, _)| !by_rows.contains(&id.as_str())) {
                let at = self.scroll.entry(id).or_default();
                at[1] = (at[1] + by).max(0.);
                frame = self.paint_once(fonts, size, scale)?;
            }
        }
        if self.scrolled_past(&frame) {
            frame = self.paint_once(fonts, size, scale)?;
        }
        if matches!(self.replaced, Some(Replaced::Unseen)) {
            self.replaced = Some(Replaced::Painted(Instant::now()));
        }
        if let Some(slot) = frame.viewports.first() {
            self.viewport = pixels(slot.rect);
            let right = key_bounds(&frame).map(Rect::right).fold(slot.rect.x, f32::max);
            let key = right - slot.rect.x;
            let share = f64::from((key / slot.rect.w).clamp(0., 1.));
            let grew = share - std::mem::replace(&mut self.key_share, share) > 0.02;
            let keys: BTreeSet<String> = lock(&self.chrome).keys.iter().map(|k| k.field.clone()).collect();
            let is_new = !keys.is_subset(&std::mem::replace(&mut self.keys_seen, keys.clone()));
            let ends = self.camera.anim.as_ref().map_or(&self.camera.live, |a| &a.end);
            if grew && is_new && !self.unfitted && self.framed.as_ref() == Some(ends) {
                // From where the view is going to, and not from where it is on the way.
                self.settle();
                self.fit_all();
                self.settle();
            }
            if self.unfitted && self.bounds().is_some() {
                self.unfitted = false;
                self.look_along(StdView::Isometric);
                self.settle();
            }
        }
        Ok(frame)
    }

    /// Whether all keys are there and leave most of the view to the part.
    fn keys_leave_room(&self, frame: &Frame) -> bool {
        let Some(slot) = frame.viewports.first() else { return true };
        let (mut count, mut area) = (0, 0.);
        for key in key_bounds(frame) {
            count += 1;
            area += key.w * key.h;
        }
        // The part is drawn beside one key that is not too wide. Several keys may take a little more, before
        // they lose what plus and minus mean.
        let is_beside = count == 1 && key_bounds(frame).all(|k| k.right() - slot.rect.x < 0.4 * slot.rect.w);
        let share = if count > 1 { 0.45 } else { 0.3 };
        count == lock(&self.chrome).keys.len() && (is_beside || area <= share * slot.rect.w * slot.rect.h)
    }

    /// The window shows what was painted last: from now on a person can mean what is new there.
    pub fn presented(&mut self) {
        if matches!(self.replaced, Some(Replaced::Painted(_))) {
            self.replaced = Some(Replaced::Seen(Instant::now()));
        }
    }

    /// Brings panels back that are scrolled past their end. Returns whether there was one: what was
    /// painted of it is empty.
    fn scrolled_past(&mut self, frame: &Frame) -> bool {
        let mut any = false;
        for (id, placed) in &frame.panels {
            if let Some(at) = self.scroll.get_mut(id) {
                let to = [0, 1].map(|i| {
                    let room = [placed.content[0] - placed.body.w, placed.content[1] - placed.body.h];
                    at.get(i).copied().unwrap_or(0.).clamp(0., room.get(i).copied().unwrap_or(0.).max(0.))
                });
                any |= *at != to;
                *at = to;
            }
        }
        any
    }

    /// Whether other lines took the place of those on show so shortly ago that a click was still
    /// meant for the old ones.
    pub(crate) fn just_replaced(&self) -> bool {
        const DOUBLE_CLICK: Duration = Duration::from_millis(600);
        match self.replaced {
            None => false,
            Some(Replaced::Unseen) => true,
            Some(Replaced::Painted(at) | Replaced::Seen(at)) => at.elapsed() < DOUBLE_CLICK,
        }
    }

    /// The size of an element that is drawn. The view draws all of its triangles and points, so their
    /// number is right; the corners of a mesh are doubled at its creases, so they are not counted.
    fn extent_of(&self, id: &str) -> Option<details::Extent> {
        let scene = &self.frame.as_ref()?.scene;
        if let Some(mesh) = scene.meshes.iter().find(|m| m.entity.to_string() == id) {
            return details::Extent::of(mesh.vertices.iter().map(|v| v.position), None, Some(mesh.triangles.len()));
        }
        let (_, points) = scene.points.iter().find(|(e, _)| e.to_string() == id)?;
        details::Extent::of(points.iter().map(|p| p.position), Some(points.len()), None)
    }

    fn fill_details(&mut self) {
        // Measured once for each scene: this runs for every frame.
        let one = {
            let tree = lock(&self.tree);
            let mut chosen = tree.selection().iter();
            chosen.next().filter(|_| chosen.next().is_none()).cloned()
        };
        if let Some(id) = one {
            if self.measured.as_ref().is_none_or(|(of, at, _)| *of != id || *at != self.revision) {
                let extent = self.extent_of(&id);
                self.measured = Some((id, self.revision, extent));
            }
        }
        let id = |shown: &details::Shown| shown.selected.as_ref().map(|s| s.row.entity_id.clone());
        let before = id(&lock(&self.details));
        self.describe_selected();
        // What must be read about another element is at the top.
        if before != id(&lock(&self.details)) {
            self.scroll.retain(|panel, _| panel.as_str() != DETAILS_PANEL_ID);
        }
    }
    fn describe_selected(&self) {
        let tree = lock(&self.tree);
        let mut chosen = tree.selection().iter().filter_map(|id| tree.row(id));
        let row = chosen.next().filter(|_| chosen.next().is_none());
        let selected = row.map(|row| {
            let mut made = self.frame.iter().flat_map(|f| f.made.iter());
            let made = made.rfind(|m| m.element.to_string() == row.entity_id).cloned();
            let name = |id: &Uuid| names::path(&tree, &id.to_string()).unwrap_or_else(|| id.to_string());
            let from = made.iter().flat_map(|m| &m.from).map(name).collect();
            // What a scan command made is known only to be old when its source is.
            let known = made.is_none() || row.state != ElementState::Current;
            let state = (known && row.kind != "group").then_some(row.state);
            let label = tree.label(&row.entity_id).unwrap_or_default();
            let mut caveats = self.place_lines(&tree, row);
            if self.is_inside_out(&row.entity_id) {
                let said = names::say(self.text.as_ref(), "desktop.details.is_inside_out", &Args::new());
                caveats.push(("inside_out", said));
            }
            caveats.extend(self.unit_of_file(&row.entity_id).map(|(unit, _)| ("file_unit", unit)));
            caveats.extend(self.caveats(&tree, row, made.as_ref()));
            let extent = self.measured.as_ref().filter(|(id, _, _)| *id == row.entity_id);
            let extent = extent.and_then(|(_, _, e)| e.clone());
            let id = Uuid::parse(&row.entity_id).ok();
            let file = id.and_then(|id| self.frame.as_ref()?.files.get(&id).cloned());
            let fit = self.frame.as_ref().and_then(|frame| {
                let fit = frame.fits.iter().find(|f| Some(f.id) == id)?;
                Some(fits::told(frame, fit, &tree, self.text.as_ref()))
            });
            let made_by = made.as_ref().and_then(|m| CommandId::parse(&m.command).ok());
            let made_by = made_by.map(|command| self.dialogs.title(&command, self.text.as_ref()));
            Selected { row: row.clone(), label, file, fit, state, made, made_by, from, caveats, extent }
        });
        let support_open = lock(&self.details).support_open;
        *lock(&self.details) = details::Shown {
            support_open,
            // A report is no element of the tree of the project.
            removable: !self.read_only
                && self.can_remove()
                && selected.as_ref().is_some_and(|s: &Selected| s.row.kind != "report"),
            selected,
            answer: self.answer_lines(),
        };
    }

    /// What a reader must know about a deviation before trusting its colours, as lines of the
    /// details: nothing here waits for a click, and what is not known is said.
    fn caveats(
        &self,
        tree: &ElementTree,
        row: &TreeRowModel,
        made: Option<&fid_compose::Made>,
    ) -> Vec<(&'static str, String)> {
        let say = |id: &str, args: &Args| names::say(self.text.as_ref(), id, args);
        let mapped = self.frame.iter().flat_map(|f| f.fields.iter());
        let mapped = mapped.into_iter().find(|f| [f.field, f.element].iter().any(|id| id.to_string() == row.entity_id));
        let made = match mapped {
            // The caveats of a coloured element are those of its field.
            Some(f) => self.frame.iter().flat_map(|w| w.made.iter()).rfind(|m| m.element == f.field),
            None if row.kind == "scan.field" => made,
            None => return Vec::new(),
        };
        let mut lines = Vec::new();
        match mapped {
            Some(f) => {
                lines.push(("unit", f.unit().to_string()));
                let limits = match f.limits() {
                    Ok(Some([lower, upper])) => {
                        let or = |side: Option<String>| side.unwrap_or_else(|| "...".into());
                        say("desktop.key.between", &Args::new().with_text("from", or(lower)).with_text("to", or(upper)))
                    }
                    _ => say("desktop.details.no_tolerance", &Args::new()),
                };
                lines.push(("tolerance", limits));
                let count = |n: u64| UiNumber::Count(i64::try_from(n).unwrap_or(i64::MAX));
                let args =
                    Args::new().with_ui_number("missing", count(f.no_data)).with_ui_number("all", count(f.samples));
                lines.push(("missing", say("desktop.details.missing_of", &args)));
                if f.no_match > 0 {
                    let args = Args::new().with_ui_number("count", count(f.no_match)).with_text("unit", f.unit());
                    let args = args.with_text("limit", f.text(f.search_m).unwrap_or_default());
                    let straight = f.straight;
                    let advice = match (made.is_some_and(|m| m.alignment.is_none()), straight) {
                        (true, _) => "desktop.key.fit_first",
                        (_, true) => "desktop.key.search_nearest",
                        _ => "desktop.key.search_further",
                    };
                    let both = ["desktop.key.not_judged", advice].map(|id| say(id, &args));
                    lines.push(("not_judged", both.join(". ")));
                }
                // Also where the key is too small to say it.
                let drawn = |l: &fid_view::draw::NominalLines| l.entity == f.element;
                let surface = self.scene.meshes.iter().any(|m| m.entity == f.element);
                let notes =
                    [("desktop.key.worst", surface), ("desktop.key.nominal", self.scene.lines.iter().any(drawn))];
                let notes: Vec<_> = notes.iter().filter(|(_, on)| *on).map(|(id, _)| say(id, &Args::new())).collect();
                if !notes.is_empty() {
                    lines.push(("picture", notes.join(". ")));
                }
            }
            None => {
                lines.push(("unit", say("desktop.details.no_map", &Args::new())));
                lines.push(("tolerance", say("desktop.details.no_tolerance", &Args::new())));
                lines.push(("missing", say("desktop.details.no_map", &Args::new())));
            }
        }
        match made.and_then(|m| m.alignment.as_ref()) {
            Some(applied) => {
                // The tree lists no alignments yet; the line with the inputs has the identifier.
                let unnamed = || say("desktop.details.alignment_unnamed", &Args::new());
                let args = Args::new().with_text("name", tree.label(&applied.id).unwrap_or_else(unnamed));
                let id = match applied.current {
                    Some(true) => "desktop.details.alignment_current",
                    Some(false) => "desktop.details.alignment_outdated",
                    None => "desktop.details.alignment_unknown",
                };
                lines.push(("alignment", say(id, &args)));
                let doubts = made.and_then(|m| fits::doubts(self.frame.as_deref()?, m));
                let doubts = match doubts.as_deref() {
                    None => say("desktop.doubt.unknown", &Args::new()),
                    Some([]) => say("desktop.doubt.none", &Args::new()),
                    Some(all) => {
                        // The same words for two codes are said once.
                        let words: BTreeSet<_> = all.iter().map(|w| say(names::doubt(w), &Args::new())).collect();
                        words.into_iter().collect::<Vec<_>>().join("; ")
                    }
                };
                lines.push(("doubts", doubts));
            }
            None => lines.push(("alignment", say("desktop.details.no_alignment", &Args::new()))),
        }
        let limits = mapped.is_some_and(|f| f.limits.are_known());
        let id = if limits { "desktop.details.no_decision_limits" } else { "desktop.details.no_decision" };
        lines.push(("decision", say(id, &Args::new())));
        // What a small key leaves out.
        if let Some(f) = mapped {
            let scans = made.is_some_and(|m| m.command.starts_with("compare.surface_actual"));
            let mut sign = vec![if scans { "desktop.key.sign_scan" } else { "desktop.key.sign_target" }];
            sign.extend(f.unsigned_edge.then_some("desktop.key.unsigned_target"));
            let sign = sign.iter().map(|id| say(id, &Args::new())).collect::<Vec<_>>();
            lines.push(("sign", sign.join(". ")));
            let names = if f.no_match > 0 { ["highest_judged", "lowest_judged"] } else { ["highest", "lowest"] };
            for (name, e) in names.into_iter().zip(&f.extremes) {
                lines.extend(f.text(e.value).ok().map(|value| (name, value)));
            }
        }
        lines
    }

    /// The last answer of a command, for the details.
    pub(crate) fn answer_lines(&self) -> Option<(String, String)> {
        self.answer.clone()
    }

    /// The images that lie over the 3D view at a place of the window: the axes, and the ring around a
    /// place that was asked for.
    pub(crate) fn over_view(&self, slot: Rect, scale: f32) -> Vec<(Rect, Vec<u8>)> {
        let ring = self.mark.and_then(|at| {
            let [x, y] = worst::pixel(&self.camera.live, at, [slot.w.into(), slot.h.into()])?;
            let side = (36. * scale).round();
            let corner = |from: f32, v: f64| (from + v as f32 - side / 2.).round();
            let at = Rect::new(corner(slot.x, x), corner(slot.y, y), side, side);
            let inside = at.x >= slot.x && at.y >= slot.y && at.right() <= slot.right() && at.bottom() <= slot.bottom();
            inside.then(|| (at, worst::ring(side as u32)))
        });
        // Who reads with the keys turns the part until the place is in the middle.
        let aims = self.focused_widget() == Some("viz.viewport/canvas") && self.dialog.is_none();
        let cross = aims.then(|| {
            let side = (24. * scale).round();
            let at = |from: f32, wide: f32| (from + (wide - side) / 2.).round();
            (Rect::new(at(slot.x, slot.w), at(slot.y, slot.h), side, side), worst::middle(side as u32))
        });
        ring.into_iter().chain(cross).chain(self.triad(slot, scale)).collect()
    }

    /// The directions of the project's axes, as an image in the corner of a 3D view.
    fn triad(&self, slot: Rect, scale: f32) -> Option<(Rect, Vec<u8>)> {
        let tokens = self.theme.active_tokens()?;
        let side = (80. * scale).round();
        let room = slot.w > side * 4. && slot.h > side * 2.;
        let at = Rect::new((slot.right() - side).round(), (slot.bottom() - side).round(), side, side);
        let colours = [UiStyleToken::StatusNonconforms, UiStyleToken::StatusConforms, UiStyleToken::BrandAccent];
        // The colours of the theme are made for its own surfaces, not for the background of a map.
        let plate = (!lock(&self.chrome).keys.is_empty()).then(|| tokens.color_of(UiStyleToken::SurfaceRaised));
        let image = || triad::image(&self.camera.live, colours.map(|c| tokens.color_of(c)), plate, side as u32);
        (room && self.extent.is_some()).then(|| (at, image()))
    }

    fn row_height(&self, scale: f32) -> f32 {
        self.theme.active_tokens().map_or(24., |t| t.target_min_px.max(t.body_font_size_px() * 1.6)) * scale
    }

    fn fit_rows(&mut self, frame: &Frame, scale: f32) -> bool {
        let row = self.row_height(scale).round().max(1.);
        let rows = |id: &str, chrome: f32| {
            let body = frame.panels.iter().find(|(p, _)| p.as_str() == id).map(|(_, p)| p.body)?;
            Some(((body.h / row - chrome).floor().max(1.)) as usize)
        };
        // The rows above the list: the filter of the tree; the counts, filters and header of the
        // results; the count of the problems.
        let mut changed = false;
        if let Some(n) = rows(TREE_PANEL_ID, 1.5) {
            let mut tree = lock(&self.tree);
            let before = tree.max_visible_rows();
            tree.set_max_visible_rows(n);
            changed |= before != tree.max_visible_rows();
        }
        if let Some(n) = rows(RESULTS_PANEL_ID, 4.) {
            lock(&self.results).set_max_visible_rows(n.max(4));
        }
        if let Some(n) = rows(PROBLEMS_PANEL_ID, 1.5) {
            lock(&self.problems).set_max_visible_rows(n.max(4));
        }
        changed
    }

    fn paint_once(&mut self, fonts: &mut Fonts, size: [u32; 2], scale: f32) -> Result<Frame, DesktopError> {
        let context = self.scale_context();
        let text: Arc<dyn UiText> = self.text.clone();
        let mut panels = BTreeMap::new();
        for meta in self.dock.panel_metas() {
            if self.dock.hidden_panels().contains(&meta.id) {
                continue;
            }
            let title = text.message(&meta.title, &fid_shell::Args::empty()).into_owned();
            let nodes = self.dock.render_panel_with_l10n(&meta.id, context, Arc::clone(&text))?;
            let scroll = self.scroll.get(&meta.id).copied().unwrap_or_default();
            let mut samples = BTreeMap::new();
            let rows = if meta.id.as_str() == START_PANEL_ID {
                lock(&self.start).rows(self.text.as_ref())
            } else {
                BTreeMap::new()
            };
            if meta.id.as_str() == VIEWPORT_PANEL_ID {
                let chrome = lock(&self.chrome);
                let is_realistic = chrome.is_realistic();
                for (k, key) in chrome.keys.iter().enumerate() {
                    let id = key_id(k);
                    for (i, r) in key.rows.iter().enumerate() {
                        let how = if r.hatched { Pattern::Hatched } else { Pattern::Plain };
                        let as_metal = r.metal && is_realistic;
                        samples.extend(
                            hex(if as_metal { METAL } else { r.colour })
                                .map(|c| (format!("viz.viewport/{id}_bin_{i}"), (c, how))),
                        );
                    }
                    // As it is seen in the light of the view.
                    if let Some(yellow) = hex([222, 180, 47]) {
                        samples.insert(format!("viz.viewport/{id}_selected"), (yellow, Pattern::Plain));
                    }
                    if let Some(grey) = hex(NEIGHBOUR_COLOUR) {
                        samples.insert(format!("viz.viewport/{id}_neighbour"), (grey, Pattern::Plain));
                    }
                    // The mark lies over any band, so its sample has the background of the map.
                    if let [Some(ground), Some(dark), Some(light)] = [MAP_BACKGROUND, [0; 3], [255; 3]].map(hex) {
                        samples.insert(format!("viz.viewport/{id}_outside"), (ground, Pattern::Crossed([dark, light])));
                    }
                    if let [Some(first), Some(second)] = NO_DATA_COLOURS.map(hex) {
                        for line in ["no_data", "not_judged_0"] {
                            samples.insert(format!("viz.viewport/{id}_{line}"), (first, Pattern::NoData(second)));
                        }
                    }
                }
            }
            panels.insert(meta.id, PanelContent { title, nodes, scroll, samples, rows });
        }
        let status: Vec<UiNode> = lock(&self.status).render_chrome_nodes(context, text)?;
        let tokens = self.theme.active_tokens().ok_or_else(|| DesktopError::Shell("no theme".into()))?;
        let focus = self.focus.as_ref().map(WidgetId::as_str);
        let mut originals = lock(&self.originals).clone();
        if self.dialog.is_some() {
            originals.extend(self.dialogs.originals(self.text.as_ref()));
        }
        let (hover, names) = (self.hover.as_deref(), &self.names);
        let rest = self.rest.as_ref().filter(|_| self.dialog.is_none()).map(|(said, at)| (said.as_str(), *at));
        let look = Look { tokens, scale, focus, hover, whole: self.whole, names, originals: &originals, rest };
        let top = panels.remove(&panel(RAIL_PANEL_ID)?).map(|p| p.nodes).unwrap_or_default();
        let dialog = self.dialog.as_ref().and_then(|id| panels.get_key_value(id));
        let (near, stands) = {
            let notice = lock(&self.notice);
            let stands = if notice.outcome { Stands::ClearOfView } else { Stands::AtControl };
            (notice.near.clone(), notice.place.map_or(stands, Stands::InView))
        };
        let notice = panels.get_key_value(&panel(NOTICE_PANEL_ID)?);
        let notice = notice.map(|(id, content)| (id, content, near.as_deref(), stands));
        let dock = self.dock.primary_tree();
        let layers = Layers { dock, panels: &panels, top: &top, status: Some(&status), dialog, notice };
        let mut frame = paint_window(fonts, look, size, layers)?;
        // The title of the bar takes its whole width. It is a word and no step.
        if let Some(bar) = frame.bounds.get("viz.rail/title").copied() {
            frame.bounds.insert(RAIL_PANEL_ID.into(), bar);
        }
        Ok(frame)
    }

    /// The accessibility tree of the painted window.
    pub fn ax_tree(&mut self, frame: &Frame) -> Result<AxTree, DesktopError> {
        let bounds = |r: &Rect| fid_shell::AxBounds::from_sanitized(r.x.into(), r.y.into(), r.w.into(), r.h.into());
        let by_id = frame.bounds.iter().map(|(id, r)| (id.clone(), bounds(r))).collect();
        let window = bounds(&frame.canvas.bounds());
        let (context, text) = (self.scale_context(), self.text.clone());
        let tree = self.dock.build_ax_tree_with_l10n(context, text, self.focus.as_ref(), &by_id, window)?;
        let types = |n: &&fid_shell::AxNode| n.role == fid_shell::AxRole::TextField;
        self.fields = tree.iter().filter(types).map(|n| n.id.clone()).collect();
        self.focusable = tree.focusable_order().into_iter().cloned().collect();
        let command = |n: &fid_shell::AxNode| Some((n.id.clone(), n.attrs.command.clone()?));
        self.commands = tree.iter().filter_map(command).collect();
        Ok(tree)
    }

    // ------------------------------------------------------------------ input

    /// The widget under the pointer. Returns whether it changed.
    pub fn set_hover(&mut self, hit: Option<&Hit>) -> bool {
        let id = hit.and_then(|h| match &h.target {
            Target::Widget { id, .. } | Target::Expand(id) => Some(id.clone()),
            Target::Tab(_) | Target::Outside | Target::Locked { .. } | Target::Notice => None,
        });
        let changed = self.hover != id;
        self.hover = id;
        changed
    }

    /// Scrolls the panel at a point by text lines.
    pub fn scroll(&mut self, frame: &Frame, x: f32, y: f32, lines: [f32; 2], scale: f32) {
        self.scale = scale;
        // What lies under an open dialog does not move.
        let on_top = self.dialog.as_ref().and_then(|id| Some((id.clone(), frame.panels.get(id)?.body)));
        match on_top {
            Some((id, body)) if body.contains(x, y) => self.scroll_panel(id.as_str(), lines),
            Some(_) => {}
            None => {
                if let Some(id) = frame.panel_at(x, y) {
                    self.scroll_panel(id.as_str(), lines);
                }
            }
        }
    }
    pub(crate) fn scroll_panel(&mut self, panel: &str, lines: [f32; 2]) {
        let Ok(id) = PanelId::parse(panel) else { return };
        self.follow_focus = false;
        if id.as_str() == dialog::PALETTE {
            return self.dialogs.scroll_palette(lines[1]);
        }
        let rows = |offset: usize| {
            let step = (lines[1].abs().round() as usize).max(usize::from(lines[1] != 0.));
            if lines[1] < 0. {
                offset + step
            } else {
                offset.saturating_sub(step)
            }
        };
        match id.as_str() {
            TREE_PANEL_ID => {
                let mut tree = lock(&self.tree);
                let to = rows(tree.scroll_offset());
                return tree.set_scroll_offset(to);
            }
            RESULTS_PANEL_ID if lines[1] != 0. => {
                let mut results = lock(&self.results);
                let to = rows(results.scroll_offset());
                results.set_scroll_offset(to);
            }
            PROBLEMS_PANEL_ID => {
                // Rows of several lines can be taller than the panel: at the last ones it goes on by
                // lines, and back up by those first.
                let mut problems = lock(&self.problems);
                let last = problems.len().saturating_sub(problems.max_visible_rows());
                let within = self.scroll.get(&id).is_some_and(|at| at[1] > 0.);
                let by_lines = if lines[1] < 0. { problems.scroll_offset() >= last } else { within };
                if !by_lines {
                    let to = rows(problems.scroll_offset()).min(last);
                    return problems.set_scroll_offset(to);
                }
            }
            _ => {}
        }
        let step = self.row_height(self.scale);
        let at = self.scroll.entry(id.clone()).or_default();
        at[0] = (at[0] - lines[0] * step).max(0.);
        if id.as_str() != RESULTS_PANEL_ID {
            at[1] = (at[1] - lines[1] * step).max(0.);
        }
    }

    /// Acts on a press on a region of the window.
    pub fn press(&mut self, hit: &Hit, mode: SelectMode) -> Result<(), DesktopError> {
        let offered = if crate::notice::is_button(hit) { lock(&self.notice).next.take() } else { None };
        if let Some(next) = offered {
            self.end_notice();
            if !self.must_wait() {
                self.take_offer(&next);
            }
            return Ok(());
        }
        self.end_notice();
        lock(&self.notice).near = match &hit.target {
            Target::Widget { id, .. } | Target::Locked { id, .. } => Some(id.clone()),
            _ => None,
        };
        if let Some(panel) = &hit.panel {
            self.dock.focus(panel)?;
        }
        let id = match &hit.target {
            Target::Tab(_) | Target::Notice => return Ok(()),
            Target::Locked { why, .. } => {
                self.say(why);
                self.list_refusal("locked", why);
                return Ok(());
            }
            Target::Outside => {
                // A press beside a form does not throw away what was typed into it.
                if self.dialog.as_ref().is_some_and(|d| d.as_str() == dialog::PALETTE) {
                    self.close_dialog();
                }
                return Ok(());
            }
            Target::Expand(id) => {
                if let Some(entity) = tree_entity(id) {
                    let mut tree = lock(&self.tree);
                    let open = tree.is_open(entity);
                    tree.set_open(entity, !open).map_err(|e| DesktopError::Shell(e.to_string()))?;
                }
                return Ok(());
            }
            Target::Widget { id, .. } => id,
        };
        self.focus = WidgetId::parse(id).ok();
        let command = match &hit.target {
            Target::Widget { command, .. } => command.clone(),
            _ => None,
        };
        if let Some(part) = id.strip_prefix(&format!("{}/", dialog::FORM)) {
            if part == "action/submit" && self.must_wait() {
                return Ok(());
            }
            let done = self.later(|s| s.dialogs.press_form(part, &mut s.bus, s.text.as_ref()));
            self.dialog_step(done);
        } else if let Some(part) = id.strip_prefix("viz.findings/") {
            let part = part.to_string();
            self.press_findings(&part);
        } else if let Some(part) = id.strip_prefix("viz.files/") {
            let part = part.to_string();
            self.press_files(&part);
        } else if let Some(part) = id.strip_prefix("viz.remove/") {
            let part = part.to_string();
            self.press_remove(&part);
        } else if id == "viz.details/support" {
            let mut details = lock(&self.details);
            details.support_open = !details.support_open;
        } else if id == "viz.details/remove" {
            self.ask_to_remove();
        } else if let Some(part) = id.strip_prefix("viz.start/") {
            let part = part.to_string();
            self.press_start(&part);
        } else if id.starts_with(dialog::PALETTE) {
            if let Some(command) = command {
                if self.must_wait() {
                    return Ok(());
                }
                let done = self.later(|s| s.dialogs.run(&command, &mut s.bus));
                self.dialog_step(done);
            }
        } else if let Some(step) = id.strip_prefix("viz.rail/").and_then(|p| p.split('/').next()) {
            let start = lock(&self.rail).start_of(step).cloned();
            match start {
                Some(_) if self.refuse_write() => {}
                // The first step brings in a file of any kind.
                Some(start) if start.as_str().starts_with("import.") => self.open_files(),
                // Only a scan that is points needs a surface.
                Some(start) if start.as_str() == "mesh.polygonize_cloud@1" && !self.has_points() => {
                    self.say(&names::say(self.text.as_ref(), "desktop.surface.not_needed", &Args::new()));
                }
                // A page without a result is no report that anybody wants.
                Some(start)
                    if start.as_str() == CREATE_REPORT_CMD && self.frame.iter().all(|f| f.fields.is_empty()) =>
                {
                    self.say(&names::say(self.text.as_ref(), "desktop.report.nothing", &Args::new()));
                }
                Some(start) => {
                    // A report that is there is filled in when it is saved, so it is not made twice.
                    let has_report = self.frame.as_ref().is_some_and(|f| !f.reports.is_empty());
                    let saves = CommandId::parse(EXPORT_PDF_CMD).ok();
                    let saves = saves.filter(|_| has_report && start.as_str() == CREATE_REPORT_CMD);
                    self.open_form(&saves.unwrap_or(start), &BTreeMap::new());
                }
                None => {}
            }
        } else if id.starts_with(PROBLEMS_PANEL_ID) || id.starts_with(WHY_PANEL_ID) {
            self.press_action(id, command);
        } else if let Some(name) = id.strip_prefix("viz.viewport/") {
            self.press_view(name);
        } else if let Some(entity) = tree_entity(id) {
            self.press_tree(entity, id.ends_with("/visibility"), mode)?;
        } else if let Some(name) = id.strip_prefix("viz.results/") {
            let name = name.to_string();
            self.press_results(&name, command)?;
        }
        Ok(())
    }

    /// Whether the project has points without a surface.
    fn has_points(&self) -> bool {
        let is_points = |kind: &str| matches!(kind, "scan.cloud" | "element.point_set");
        lock(&self.tree).rows().any(|r| is_points(&r.kind))
    }

    fn press_view(&mut self, name: &str) {
        let mode = match name {
            "commands" => return self.open_palette(),
            "undo" => return self.step_back(),
            "projects" => return self.leave(crate::start::Next::Start),
            "remarks" => return self.show_remarks(),
            "cancel" => return self.cancel(),
            "canvas" => {
                self.aimed = true;
                return;
            }
            "fit" => return self.fit(),
            "iso" => return self.look_along(StdView::Isometric),
            "top" => return self.look_along(StdView::Top),
            "front" => return self.look_along(StdView::Front),
            "right" => return self.look_along(StdView::Right),
            "shaded" => MeshDisplayMode::Shaded,
            "edges" => MeshDisplayMode::ShadedEdges,
            "realistic" => {
                let on = !lock(&self.chrome).realistic;
                return self.set_realistic(on);
            }
            "reference" => {
                let all: Vec<String> = self.behind.iter().cloned().collect();
                let shown = self.uncovered.iter().any(|id| self.behind.contains(id));
                return self.uncover(&all, !shown);
            }
            _ => return self.show_extreme(name),
        };
        lock(&self.chrome).mode = mode;
        // The three ways to draw a part are one choice.
        self.set_realistic(false);
    }

    /// Chooses the realistic look or the measuring one, and keeps that for the project on this computer.
    pub fn set_realistic(&mut self, on: bool) {
        lock(&self.chrome).realistic = on;
        if let Some(kept) = &self.kept {
            kept.keep_look(on);
        }
        self.restyle();
    }

    fn press_tree(&mut self, entity: &str, eye: bool, mode: SelectMode) -> Result<(), DesktopError> {
        if !eye {
            self.before_fit = None;
            let picked = lock(&self.tree).select(entity, mode);
            if let Err(e) = picked {
                self.fail(e.code(), &e.to_string());
            }
            self.publish();
            return Ok(());
        }
        if lock(&self.tree).row(entity).is_some_and(|r| r.kind == "group") {
            return self.press_group(entity);
        }
        let hidden = self.frame.as_ref().is_some_and(|f| f.hidden.keys().any(|id| id.to_string() == entity));
        if hidden || self.saved_off.contains(entity) {
            self.asked = vec![entity.to_string()];
        }
        if self.is_kept_back(entity) && hidden {
            // Shown by the view and kept back by the colours it would cover: one press does both.
            if self.behind.contains(entity) {
                self.uncovered.insert(entity.to_string());
            }
        } else if self.aside.contains_key(entity) && !self.uncovered.contains(entity) {
            self.asked = vec![entity.to_string()];
            self.take_scene();
            self.place_rows();
            self.tell_fit();
            return Ok(());
        } else if self.is_kept_back(entity) {
            self.uncover(&[entity.to_string()], !self.uncovered.contains(entity));
            return Ok(());
        }
        if self.saved_off.contains(entity) {
            if self.refuse_write() {
                return Ok(());
            }
            let ids = CValue::Arr(vec![CValue::Str(entity.into())]);
            let args = BTreeMap::from([("ids".into(), ids), ("visible".into(), CValue::Bool(true))]);
            if !self.must_wait() {
                self.later(|s| s.submit("project.set_visibility@1", CValue::Obj(args)))?;
            }
            return Ok(());
        }
        if self.must_wait() || self.refuse_write() {
            return Ok(());
        }
        let reply = self.later(|s| {
            let tree = lock(&s.tree);
            let visible = tree.row(entity).is_some_and(|r| r.visible);
            tree.set_visible(&mut s.bus, VIEWPORT, &[entity], !visible)
        });
        match reply {
            Ok(reply) => self.after(&reply),
            Err(e) => self.fail(e.code(), &e.to_string()),
        }
        Ok(())
    }

    /// Selects an element, and shows it where it is not in the view.
    pub(crate) fn show_element(&mut self, id: &str) {
        let is_shown = lock(&self.tree).row(id).is_none_or(|r| r.visible);
        let shown = if is_shown { Ok(()) } else { self.press_tree(id, true, SelectMode::Replace) };
        if let Err(e) = shown.and_then(|()| self.press_tree(id, false, SelectMode::Replace)) {
            self.fail(e.code(), &e.to_string());
        }
    }

    /// Hides everything in a group, or shows all of it, with what colours keep back.
    fn press_group(&mut self, group: &str) -> Result<(), DesktopError> {
        let (shapes, visible) = {
            let tree = lock(&self.tree);
            (tree.shapes(group), tree.row(group).is_some_and(|r| r.visible))
        };
        let hidden: BTreeSet<String> =
            self.frame.iter().flat_map(|f| f.hidden.keys()).map(ToString::to_string).collect();
        if !visible {
            self.asked = shapes.clone();
        }
        let is_hidden = |id: &String| hidden.contains(id) || self.saved_off.contains(id);
        if !visible && shapes.iter().all(|id| self.behind.contains(id)) {
            self.uncover(&shapes, true);
        } else if !visible && !shapes.iter().any(is_hidden) {
            self.take_scene();
            self.place_rows();
            self.tell_fit();
            return Ok(());
        }
        let saved: Vec<CValue> =
            shapes.iter().filter(|id| !visible && self.saved_off.contains(*id)).cloned().map(CValue::Str).collect();
        let change: Vec<&str> =
            shapes.iter().filter(|id| hidden.contains(*id) != visible).map(String::as_str).collect();
        if (change.is_empty() && saved.is_empty()) || self.must_wait() || self.refuse_write() {
            return Ok(());
        }
        // A saved flag is changed first; the next press shows what the view itself hides.
        if !saved.is_empty() {
            let args = BTreeMap::from([("ids".into(), CValue::Arr(saved)), ("visible".into(), CValue::Bool(true))]);
            self.later(|s| s.submit("project.set_visibility@1", CValue::Obj(args)))?;
            return Ok(());
        }
        let reply = self.later(|s| lock(&s.tree).set_visible(&mut s.bus, VIEWPORT, &change, !visible));
        match reply {
            Ok(reply) => self.after(&reply),
            Err(e) => self.fail(e.code(), &e.to_string()),
        }
        Ok(())
    }

    fn press_results(&mut self, name: &str, command: Option<CommandId>) -> Result<(), DesktopError> {
        let mut results = lock(&self.results);
        if name == "filter_all" || name == "clear_filters" {
            results.clear_filters();
            return Ok(());
        }
        if let Some(outcome) = ResultOutcome::ALL.into_iter().find(|o| o.filter_widget_key() == name) {
            results.toggle_outcome_filter(outcome);
            return Ok(());
        }
        // Everything else belongs to a row, which its first segment names.
        let key = name.split('/').next().unwrap_or_default();
        let row = results.visible_rows().position(|r| r.stable_key() == key);
        let Some((at, row)) = row.and_then(|i| Some((i, results.visible_row_at(i)?.clone()))) else { return Ok(()) };
        let _ = results.select_visible_row(at);
        // The Why? panel follows the selected row.
        lock(&self.why).open(row.clone());
        match command.as_ref().map(CommandId::as_str) {
            Some(EXPLAIN_RESULT_CMD) => {
                drop(results);
                self.show_why(row)?;
            }
            Some(_) if name.contains("/fix_") => {
                drop(results);
                if self.must_wait() || self.refuse(command.as_ref()) {
                    return Ok(());
                }
                self.worker.later(self.background);
                let results = lock(&self.results);
                let index = fix_number(name);
                let palette = self.dialogs.palette_index();
                let done = results.activate_fix(at, index, Some(&palette), None, self.text.as_ref(), &mut self.bus);
                drop(results);
                self.worker.later(false);
                match done {
                    Ok(done) => self.follow(done),
                    Err(e) => self.fail("results", &e.to_string()),
                }
            }
            _ => {
                let entity = row.entity_id().as_str().to_string();
                drop(results);
                if lock(&self.tree).row(&entity).is_some() {
                    self.press_tree(&entity, false, SelectMode::Replace)?;
                }
            }
        }
        Ok(())
    }

    /// Shows where a result comes from, beside the problems.
    pub fn show_why(&mut self, row: ResultRow) -> Result<(), DesktopError> {
        lock(&self.why).open(row);
        self.dock.focus(&panel(WHY_PANEL_ID)?)?;
        Ok(())
    }

    /// Runs a fix or replay action of the problems panel or the Why? panel.
    fn press_action(&mut self, id: &str, command: Option<CommandId>) {
        if command.is_none() || self.must_wait() || self.refuse(command.as_ref()) {
            return;
        }
        self.worker.later(self.background);
        let palette = self.dialogs.palette_index();
        let text = Arc::clone(&self.text);
        let done = if id == "viz.why/actions/replay" {
            lock(&self.why).activate_replay(Some(&palette))
        } else if id.starts_with(WHY_PANEL_ID) {
            let index = fix_number(id);
            lock(&self.why).activate_fix(index, Some(&palette), None, text.as_ref(), &mut self.bus)
        } else {
            // viz.problems/<row>/fix_<n>_<command>
            let Some((key, _)) = id.strip_prefix("viz.problems/").and_then(|p| p.split_once("/fix_")) else {
                return self.worker.later(false);
            };
            let done = lock(&self.problems).activate_fix_by_key(
                key,
                fix_number(id),
                Some(&palette),
                None,
                text.as_ref(),
                &mut self.bus,
            );
            match done {
                Ok(done) => Some(done),
                Err(e) => {
                    self.fail("problems", &e.to_string());
                    None
                }
            }
        };
        self.worker.later(false);
        if let Some(done) = done {
            self.follow(done);
        }
    }

    /// What an activated action asks for: a form, or nothing more than its reply.
    fn follow(&mut self, done: FixActivation) {
        match done {
            FixActivation::Submitted(reply) => self.after(&reply),
            FixActivation::OpenForm { command, prefilled_args, .. } => self.open_form(&command, &prefilled_args),
            FixActivation::Disabled { command, reason } => {
                self.fail("command.disabled", &format!("{command}: {}", reason.text));
            }
            // The form tells the person what the command needs; the bus refuses it from here.
            FixActivation::RequiresHuman { command, prefilled_args, .. } => self.open_form(&command, &prefilled_args),
            FixActivation::CommandNotInScope { command } => {
                self.fail("command.unavailable", &format!("{command} is not part of this version"));
            }
        }
    }

    // ------------------------------------------------------------------ dialogs

    /// The kinds and IDs of the selected elements, for pickers and preconditions.
    fn picked(&self) -> Vec<EntityRef> {
        let tree = lock(&self.tree);
        // Every row but a group is an element to the bus, whatever its geometry.
        let rows = tree.selection().iter().filter_map(|id| tree.row(id));
        rows.filter(|r| r.kind != "group").map(|r| EntityRef::new(r.entity_id.clone(), "element")).collect()
    }
    /// The words of the application.
    pub(crate) fn words(&self) -> &dyn UiText {
        self.text.as_ref()
    }
    /// Sends a command and waits for its answer, whatever is shown of it.
    /// Runs a command while the window goes on.
    pub(crate) fn run_apart(&mut self, command: &str, args: BTreeMap<String, CValue>) {
        let done = self.later(|s| s.ask(command, args));
        match done {
            Ok(reply) => self.after(&reply),
            Err(e) => self.fail(e.code(), &e.to_string()),
        }
    }

    /// Whether the registry in force has a command.
    pub(crate) fn knows(&self, command: &CommandId) -> bool {
        self.dialogs.knows(command)
    }

    pub(crate) fn ask(&mut self, command: &str, args: BTreeMap<String, CValue>) -> Result<Envelope, DesktopError> {
        let command = CommandId::parse(command).map_err(|e| DesktopError::Shell(e.to_string()))?;
        Ok(self.bus.submit(command, CValue::Obj(args)))
    }

    /// Whether this is the start screen.
    pub fn is_start(&self) -> bool {
        self.opener.is_some()
    }

    pub(crate) fn show_dialog(&mut self, id: &str) {
        // What was said about the picture would lie over it.
        self.end_rest();
        self.end_notice();
        let shown = panel(id).and_then(|id| {
            let rect = WindowRect { x: 0, y: 0, width: 640, height: 480 };
            self.dock.float_panel(&id, 0, rect)?;
            Ok(id)
        });
        match shown {
            Ok(id) => {
                // The keys go where something is to be entered.
                let first = match id.as_str() {
                    dialog::PALETTE => Some(format!("{id}/query")),
                    dialog::FORM => self.dialogs.first_open(),
                    _ => None,
                };
                self.focus = first.and_then(|w| WidgetId::parse(&w).ok());
                self.whole = id.as_str() == dialog::FORM;
                self.dialog = Some(id);
            }
            Err(e) => self.fail(e.code(), &e.to_string()),
        }
    }
    pub fn open_palette(&mut self) {
        if self.must_wait() {
            return;
        }
        self.close_dialog();
        let picked = self.picked();
        self.dialogs.set_context(picked, self.read_only);
        let kinds: Vec<String> = lock(&self.tree).rows().map(|r| r.kind.clone()).collect();
        let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
        self.dialogs.open_palette(&kinds, self.text.as_ref());
        self.show_dialog(dialog::PALETTE);
    }
    /// The commands that the window offers.
    pub fn offered_commands(&self) -> Vec<CommandId> {
        self.dialogs.palette_index().commands().iter().map(|c| c.command.clone()).collect()
    }
    /// Opens the form of a command with some of its arguments filled in.
    pub fn open_form(&mut self, command: &CommandId, args: &BTreeMap<String, CValue>) {
        if self.must_wait() {
            return;
        }
        self.close_dialog();
        let picked = self.picked();
        self.dialogs.set_context(picked, self.read_only);
        let elements: Vec<Offered> = {
            let tree = lock(&self.tree);
            // Who has fitted a scan and goes on to compare means that one, and not what was selected before. So
            // does who has moved one roughly and goes on to fit; after a whole fit the next one is of another.
            let is_rough = self.frame.iter().flat_map(|f| f.fits.last()).any(|f| f.coarse);
            let compares =
                command.name().starts_with("compare.") || (is_rough && command.name() == "align.run_bestfit");
            let is_old = compares && self.fit_is_usable && self.before_fit.as_ref() == Some(tree.selection());
            let offered = |r: &fid_shell::TreeRowModel| Offered {
                id: r.entity_id.clone(),
                // After those of all that it stands in, as "Surface" alone can be any.
                label: names::path(&tree, &r.entity_id).unwrap_or_else(|| r.name.clone()),
                kind: r.kind.clone(),
                selected: !is_old
                    && (tree.selection().contains(&r.entity_id)
                        || (tree.selection().is_empty() && self.brought.contains(&r.entity_id))),
                samples: self.frame.as_deref().and_then(|f| fits::samples(f, &r.entity_id)),
                across_m: self
                    .frame
                    .as_deref()
                    .filter(|_| ["align.", "compare."].iter().any(|area| command.name().starts_with(area)))
                    .and_then(|frame| fits::across(frame, &Uuid::parse(&r.entity_id).ok()?)),
            };
            tree.rows().map(offered).collect()
        };
        let mut units = self.units();
        let mut args = args.clone();
        // What a fit that failed advises is about the same two parts.
        let failed = self.frame.iter().flat_map(|f| f.fits.last());
        let failed = failed.filter(|f| !matches!(f.status.as_str(), "ok" | "outdated")).find(|f| {
            // Unless another one was selected since.
            let tree = lock(&self.tree);
            let is_part = |id: &String| [f.measured, f.reference].iter().flatten().any(|part| part.to_string() == *id);
            self.before_fit.as_ref() == Some(tree.selection()) || tree.selection().iter().all(is_part)
        });
        if let Some(fit) = failed.filter(|_| command.name() == "align.run_prealign" && args.is_empty()) {
            let parts = [("measured", fit.measured), ("reference", fit.reference)];
            args.extend(parts.into_iter().filter_map(|(n, id)| Some((n.to_string(), CValue::Str(id?.to_string())))));
        }
        if command.name() == crate::scale::COMMAND {
            // The scale that is on show: of the field that is given or selected, or else of the only one.
            let fields = || self.frame.iter().flat_map(|f| f.fields.iter());
            let given = args.get("field").cloned();
            let keys: BTreeSet<String> = lock(&self.chrome).keys.iter().map(|k| k.field.clone()).collect();
            let is_given = |f: &&fid_compose::MappedField| {
                let id = f.field.to_string();
                given.as_ref().is_some_and(|g| *g == CValue::Str(id.clone()))
                    || (given.is_none() && lock(&self.tree).selection().contains(&id))
            };
            let on_show = |f: &&fid_compose::MappedField| keys.contains(&f.field.to_string());
            let of_scan = |f: &&fid_compose::MappedField| {
                on_show(f) && lock(&self.tree).selection().contains(&f.element.to_string())
            };
            let only = || {
                let mut all = fields().filter(on_show);
                all.next().filter(|_| given.is_none() && all.next().is_none())
            };
            let scan = || if given.is_none() { fields().find(of_scan) } else { None };
            if let Some(field) = fields().find(is_given).or_else(scan).or_else(only) {
                // In the unit of its key: a scale in inches does not become another by looking at it.
                units = units.with_unit("length", field.unit());
                for (name, value) in crate::scale::entries(field) {
                    args.entry(name).or_insert(value);
                }
            }
        }
        if command.name() == "report.create_report" {
            // A report is called as its project, unless its maker knows better.
            let name = self.place.as_deref().and_then(|p| p.rsplit('/').next()).unwrap_or("Report");
            args.entry("title".into()).or_insert_with(|| CValue::Str(name.into()));
        }
        let fits = fits::offered(self.frame.as_deref());
        let reports =
            self.frame.iter().flat_map(|f| f.reports.iter()).map(|(id, title)| (id.to_string(), title.clone()));
        let out = crate::guide::Output {
            reports: reports.collect(),
            folders: self.outputs.clone(),
            written: self.written.clone(),
        };
        match self.dialogs.open_form(command, &args, &elements, &fits, &out, &units) {
            Ok(()) => {
                if command.name().starts_with("import.") {
                    self.dialogs.hint("source", lock(&self.files).hint());
                }
                self.dialogs.check(self.text.as_ref());
                self.show_dialog(dialog::FORM);
            }
            Err(e) => self.fail(e.code(), &e.to_string()),
        }
    }
    /// The units that the person has chosen, or those of the window: it shows millimetres and degrees.
    fn units(&self) -> fid_shell::DisplayUnitPrefs {
        let status = lock(&self.status);
        let units = status.model().units.clone().unwrap_or_else(fid_shell::DisplayUnits::metric_default);
        fid_shell::DisplayUnitPrefs::new().with_unit("length", units.length).with_unit("angle", units.angle)
    }
    pub fn close_dialog(&mut self) {
        self.dialogs.close();
        self.hide_dialog();
    }
    fn hide_dialog(&mut self) {
        if let Some(id) = self.dialog.take() {
            if let Err(e) = self.dock.close(&id) {
                self.fail("dock", &e.to_string());
            }
            self.focus = None;
        }
    }
    /// The open dialog.
    pub fn dialog(&self) -> Option<&str> {
        self.dialog.as_ref().map(PanelId::as_str)
    }
    /// The form on show, for tests.
    pub fn form(&self) -> Option<fid_shell::CommandForm> {
        self.dialogs.form()
    }

    pub(crate) fn dialog_key(&mut self, key: Key, mods: Mods) {
        if key == Key::Tab {
            return self.focus_next(mods.shift);
        }
        if key == Key::Enter && self.must_wait() {
            return;
        }
        if let Some(list) = [FILES_PANEL_ID, REMOVE_PANEL_ID].into_iter().find(|id| self.dialog() == Some(*id)) {
            match key {
                Key::Escape => self.close_dialog(),
                Key::Enter | Key::Char(' ') => {
                    self.press_focused();
                }
                _ => {
                    self.scroll_key(list, key);
                }
            }
            return;
        }
        let in_palette = self.dialog() == Some(dialog::PALETTE);
        // Nothing that is typed is lost: without a focus it goes where something is to be entered.
        if !in_palette && self.focus.is_none() && matches!(key, Key::Char(_)) {
            if let Some(first) = self.dialogs.first_open() {
                self.focus_on(&first);
            }
        }
        let done = self.later(|s| {
            if in_palette {
                return s.dialogs.palette_key(key, &mut s.bus);
            }
            let focus = s.focus.as_ref().map(WidgetId::as_str);
            s.dialogs.form_key(key, mods, focus, &mut s.bus, s.text.as_ref())
        });
        self.dialog_step(done);
    }

    fn dialog_step(&mut self, done: Result<Step, DesktopError>) {
        match done {
            // An edit answers what was wrong before, so the form is judged again.
            Ok(Step::Stay) if self.dialog() == Some(dialog::FORM) => self.dialogs.check(self.text.as_ref()),
            Ok(Step::Refused) => {
                if let Some(first) = self.dialogs.first_open() {
                    self.focus_on(&first);
                }
            }
            Ok(Step::Stay) => {}
            Ok(Step::Close) => {
                self.close_dialog();
                self.forget_files();
            }
            // The start screen asks for less than their forms, and shows what there is.
            Ok(Step::Form(command)) if self.home.is_some() && crate::start::belongs_to_start(&command) => {
                self.close_dialog();
                self.leave(crate::start::Next::Start);
            }
            Ok(Step::Form(command)) => {
                self.forget_files();
                self.open_form(&command, &BTreeMap::new());
            }
            Ok(Step::Focus(widget)) => {
                self.focus_on(&widget);
                self.dialogs.check(self.text.as_ref());
            }
            Ok(Step::Done(reply)) => {
                if let Some(ticket) = Worker::ticket(&reply) {
                    // The dialog makes room for the view, and the form waits for the reply.
                    let form = self.dialog() == Some(dialog::FORM);
                    self.hide_dialog();
                    return self.wait_for(ticket, &reply.command_id, What::Command, form);
                }
                self.close_dialog();
                self.after(&reply);
            }
            Err(e) => {
                self.close_dialog();
                self.fail(e.code(), &e.to_string());
            }
        }
    }

    // ------------------------------------------------------------------ focus and names

    /// Whether a space goes into a text, and presses nothing.
    pub(crate) fn is_typing(&self) -> bool {
        self.dialog() == Some(dialog::PALETTE)
            || self.tree().renaming().is_some()
            || self.focus.as_ref().is_some_and(|f| self.fields.contains(f))
    }
    pub fn focused_widget(&self) -> Option<&str> {
        self.focus.as_ref().map(WidgetId::as_str)
    }
    /// The panel that was pressed last.
    pub(crate) fn pressed_panel(&self) -> Option<String> {
        self.dock.focused().map(|p| p.as_str().to_string())
    }
    pub(crate) fn focused_panel(&self) -> Option<String> {
        self.focus.as_ref().map(|f| f.panel_id().to_string())
    }
    pub(crate) fn focus_on(&mut self, widget: &str) {
        self.focus = WidgetId::parse(widget).ok();
    }
    /// The field that takes what is typed now.
    pub(crate) fn text_field(&self) -> Option<String> {
        if self.is_start() {
            let finds = self.focused_widget() == Some("viz.start/find");
            return Some(if finds { "viz.start/find" } else { "viz.start/name" }.into());
        }
        if self.dialog() == Some(dialog::PALETTE) {
            return Some(format!("{}/query", dialog::PALETTE));
        }
        if self.dialog.is_none() {
            if let Some((id, _)) = self.tree().renaming() {
                return Some(format!("viz.tree/{id}/rename"));
            }
        }
        self.focus.as_ref().filter(|f| self.fields.contains(f)).map(|f| f.as_str().to_string())
    }
    pub(crate) fn clear_focus(&mut self) {
        self.focus = None;
    }
    /// Moves the keyboard focus to the next widget of the last accessibility tree.
    pub(crate) fn focus_next(&mut self, back: bool) {
        let within = self.dialog.as_ref().map(|d| d.as_str().to_string());
        let order: Vec<&WidgetId> =
            self.focusable.iter().filter(|w| within.as_deref().is_none_or(|d| w.panel_id() == d)).collect();
        if order.is_empty() {
            return;
        }
        let at = self.focus.as_ref().and_then(|f| order.iter().position(|o| *o == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
        };
        self.focus = order.get(next).map(|w| (*w).clone());
        // On a button nothing is marked, also where a field takes what is typed from anywhere.
        self.whole = self.text_field().is_some() && self.text_field().as_deref() == self.focused_widget();
        self.follow_focus = true;
    }
    /// Does what a press on the focused widget does.
    pub(crate) fn press_focused(&mut self) -> bool {
        match self.focus.clone() {
            Some(widget) => self.activate(widget.as_str()),
            None => false,
        }
    }
    /// Does what a press on a widget does. Returns whether the widget is known.
    pub fn activate(&mut self, widget: &str) -> bool {
        let Ok(id) = WidgetId::parse(widget) else { return false };
        // The start screen stands alone: nothing else can be asked for, by an old identifier either.
        if self.is_start() && id.panel_id() != START_PANEL_ID {
            return false;
        }
        let panel = PanelId::parse(id.panel_id()).ok().filter(|p| self.dock.is_registered(p));
        let target = Target::Widget { id: widget.to_string(), command: self.commands.get(&id).cloned() };
        self.press(&Hit { panel, target, rect: Rect::default() }, SelectMode::Replace).is_ok()
    }

    /// Does what assistive technology asks of a widget. Every action that the accessibility tree
    /// offers is here. Returns whether anything was done.
    pub fn accessible_action(&mut self, widget: &str, action: accesskit::Action, value: Option<&str>) -> bool {
        use accesskit::Action;
        match action {
            Action::Click => self.activate(widget),
            Action::Focus => {
                self.focus = WidgetId::parse(widget).ok();
                self.follow_focus = true;
                if let Some(entity) = tree_entity(widget) {
                    self.before_fit = None;
                    let _ = lock(&self.tree).select(entity, SelectMode::Replace);
                    self.publish();
                }
                self.focus.is_some()
            }
            Action::Expand | Action::Collapse => match tree_entity(widget) {
                Some(entity) => lock(&self.tree).set_open(entity, action == Action::Expand).is_ok(),
                // A choice has no list to open: opening it takes the next option.
                None => action == Action::Expand && self.activate(widget),
            },
            Action::SetValue => {
                let Some(value) = value else { return false };
                self.focus = WidgetId::parse(widget).ok();
                if widget == "viz.start/name" {
                    self.set_start_name(value);
                    true
                } else if widget == "viz.start/find" {
                    self.set_find(value);
                    true
                } else if widget == "viz.tree/filter" {
                    lock(&self.tree).set_filter(value).is_ok()
                } else if widget.starts_with("viz.tree/") && widget.ends_with("/rename") {
                    lock(&self.tree).set_rename_text(value);
                    true
                } else {
                    let set = self.dialogs.set_text(widget, value);
                    self.dialogs.check(self.text.as_ref());
                    set
                }
            }
            _ => false,
        }
    }

    pub(crate) fn begin_rename(&mut self) {
        if self.refuse_write() {
            return;
        }
        let mut tree = lock(&self.tree);
        let focused = tree.focused().map(str::to_string);
        // The project stores no name for what a scan command made.
        let listed = |id: &str| self.listed.iter().flatten().any(|r| r.entity_id == id);
        if let Some(id) = focused.as_deref().filter(|id| !listed(id)) {
            let args = Args::new().with_text("name", tree.label(id).unwrap_or_default());
            let said = names::say(self.text.as_ref(), "desktop.no_rename", &args);
            drop(tree);
            self.say(&said);
            return self.remark("rename", &said);
        }
        if let Some(id) = focused {
            match tree.begin_rename(&id) {
                Ok(()) => self.whole = true,
                Err(e) => {
                    drop(tree);
                    self.fail(e.code(), &e.to_string());
                }
            }
        }
    }
    pub(crate) fn finish_rename(&mut self) {
        if self.must_wait() {
            return;
        }
        self.naming = lock(&self.tree).renaming().map(|(id, name)| (id.to_string(), name.to_string()));
        let done = self.later(|s| lock(&s.tree).commit_rename(&mut s.bus));
        if !matches!(&done, Ok(Some(reply)) if Worker::ticket(reply).is_some()) {
            self.naming = None;
        }
        match done {
            Ok(Some(reply)) => self.after(&reply),
            Ok(None) => {}
            Err(e) => self.fail(e.code(), &e.to_string()),
        }
    }
    /// Shows a selection made with the keys: the focus follows it, and the view highlights it.
    pub(crate) fn selection_changed(&mut self) {
        let id = lock(&self.tree).focused().map(|id| format!("{TREE_PANEL_ID}/{id}"));
        self.focus = id.and_then(|id| WidgetId::parse(&id).ok());
        self.publish();
    }

    /// The selected elements.
    pub fn selection(&self) -> BTreeSet<String> {
        lock(&self.tree).selection().clone()
    }
    /// The element tree, for keys and for tests.
    pub fn tree(&self) -> MutexGuard<'_, ElementTree> {
        lock(&self.tree)
    }
    pub fn results(&self) -> MutexGuard<'_, ResultsPanel> {
        lock(&self.results)
    }
    pub fn rail(&self) -> MutexGuard<'_, WorkflowRail> {
        lock(&self.rail)
    }
    pub fn problems(&self) -> MutexGuard<'_, ProblemsPanel> {
        lock(&self.problems)
    }
}

/// Where the colour keys are.
pub(crate) fn key_bounds(frame: &Frame) -> impl Iterator<Item = Rect> + '_ {
    (0..).map_while(|k| frame.bounds.get(&format!("viz.viewport/{}", key_id(k))).copied())
}

/// The number in the last `fix_<n>` of a widget ID.
fn fix_number(id: &str) -> usize {
    let after = id.rsplit_once("fix_").map(|(_, n)| n).unwrap_or_default();
    after.split('_').next().and_then(|n| n.parse().ok()).unwrap_or(usize::MAX)
}

/// The entity of a widget in the element tree.
fn tree_entity(widget: &str) -> Option<&str> {
    let id = widget.strip_prefix("viz.tree/")?.split('/').next()?;
    Uuid::parse(id).is_ok().then_some(id)
}

/// Whole pixels of a slot, at least the smallest size the renderer draws.
pub fn pixels(rect: Rect) -> [u32; 2] {
    [rect.w, rect.h].map(|v| (v.round() as u32).max(16))
}

fn setting(theme: ThemeId) -> ThemeSetting {
    match theme {
        ThemeId::Light => ThemeSetting::Light,
        ThemeId::Dark => ThemeSetting::Dark,
        ThemeId::Hc => ThemeSetting::HighContrast,
        ThemeId::Floor => ThemeSetting::ShopFloor,
    }
}

/// The camera of `camera`'s direction in which `points` fill the view but for a margin and the
/// share `key` of its width at the left.
fn fill(
    camera: &fid_view::state::Camera,
    centre: [f64; 3],
    points: impl Iterator<Item = [f64; 3]>,
    aspect: f64,
    key: f64,
) -> Option<fid_view::state::Camera> {
    use fid_view::draw::{cross, unit};
    use fid_view::state::Projection;
    const SHARE: f64 = 0.92;
    let forward = unit(sub(camera.target_m, camera.eye_m));
    let right = unit(cross(forward, camera.up));
    let up = cross(right, forward);
    // The slopes of the four sides of the room, right and up. All slopes are zero for parallel
    // rays, and the sides are then lengths in units of the half height.
    let (parallel, tan) = match camera.projection {
        Projection::Perspective { fov_y_rad } => (false, (fov_y_rad / 2.).tan()),
        Projection::Ortho { .. } => (true, 1.),
    };
    let sides = [[-(1. - 2. * key) * aspect * tan * SHARE, aspect * tan * SHARE], [-tan * SHARE, tan * SHARE]];
    let mut reach = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    let mut near = f64::INFINITY;
    for p in points {
        let p = sub(p, centre);
        let depth = dot(p, forward);
        near = near.min(depth);
        let bend = if parallel { 0. } else { depth };
        for ((r, s), axis) in reach.iter_mut().zip(sides).zip([right, up]) {
            let x = dot(p, axis);
            *r = [r[0].min(x - s[0] * bend), r[1].max(x - s[1] * bend)];
        }
    }
    let size = reach.iter().zip(sides).map(|(r, s)| (r[1] - r[0]) / (s[1] - s[0])).fold(0., f64::max);
    if !size.is_finite() || size <= 0. {
        return None;
    }
    // The middle of the room for the eye that is left on each axis.
    let shift = |k: usize| {
        let (r, s): ([f64; 2], [f64; 2]) = (reach[k], sides[k]);
        (r[1] - s[1] * size + r[0] - s[0] * size) / 2.
    };
    let [x, y] = [shift(0), shift(1)];
    let along = |a: f64| std::array::from_fn(|i| centre[i] + right[i] * x + up[i] * y + forward[i] * a);
    let mut out = *camera;
    let distance = if parallel { dot(sub(camera.target_m, camera.eye_m), forward) } else { size.max(-near * 1.01) };
    if parallel {
        out.projection = Projection::Ortho { height_m: 2. * size };
    }
    (out.eye_m, out.target_m) = (along(-distance), along(0.));
    Some(out)
}

/// The tree at the left with the details below it, which are always seen: they hold what a reader
/// must know about a result. The 3D view over the results and the problems, with Why? behind them.
fn default_layout() -> Result<DockTree, DesktopError> {
    let leaf = |id: &str| Ok::<_, DesktopError>(DockTree::single(panel(id)?));
    let split = |axis, ratio_bps, first, second| DockTree::Split {
        axis,
        ratio_bps,
        first: Box::new(first),
        second: Box::new(second),
    };
    let tabs = vec![panel(PROBLEMS_PANEL_ID)?, panel(WHY_PANEL_ID)?];
    let beside = DockTree::Leaf { tabs, active: 0 };
    let results = leaf(FINDINGS_PANEL_ID)?;
    let below = split(SplitAxis::Horizontal, 6500, results, beside);
    let main = split(SplitAxis::Vertical, 6800, leaf(VIEWPORT_PANEL_ID)?, below);
    let left = split(SplitAxis::Vertical, 5000, leaf(TREE_PANEL_ID)?, leaf(DETAILS_PANEL_ID)?);
    Ok(split(SplitAxis::Horizontal, 2600, left, main))
}

fn viewport_panel(chrome: Arc<Mutex<ViewportChrome>>) -> Result<PanelDecl, DesktopError> {
    let mut buttons = Vec::new();
    for name in ["commands", "undo", "fit", "iso", "top", "front", "right"] {
        buttons.push((name, msg(&format!("desktop.view.{name}"))?));
    }
    let text = ViewportText {
        title: msg("desktop.view.title")?,
        tools: msg("desktop.view.tools")?,
        canvas: msg("desktop.view.canvas")?,
        cpu: msg("desktop.view.cpu")?,
        empty: msg("desktop.view.empty")?,
        alone: msg("desktop.view.alone")?,
        realistic: msg("desktop.view.realistic")?,
        metal: msg("desktop.key.metal")?,
        hollows: msg("desktop.key.hollows")?,
        look: msg("desktop.key.look")?,
        look_short: [msg("desktop.key.look_short")?, msg("desktop.key.look_hollows")?],
        fault: msg("desktop.view.fault")?,
        stale: msg("desktop.view.stale")?,
        read_only: msg("desktop.read_only.sign")?,
        buttons,
        reference: msg("desktop.view.reference")?,
        key_missing: msg("desktop.key.missing")?,
        running: msg("desktop.view.running")?,
        running_long: msg("desktop.view.running_long")?,
        projects: msg("desktop.view.projects")?,
        wait: msg("desktop.view.wait")?,
        closing: msg("desktop.view.closing")?,
        cancel: msg("desktop.view.cancel")?,
        key: [
            msg("desktop.key.title")?,
            msg("desktop.key.above")?,
            msg("desktop.key.at")?,
            msg("desktop.key.below")?,
            msg("desktop.key.up_to")?,
            msg("desktop.key.between")?,
            msg("desktop.key.count")?,
            msg("desktop.key.no_data")?,
        ],
        limits: [msg("desktop.key.no_limits")?, msg("desktop.key.limits")?, msg("desktop.key.worst")?],
        nominal: msg("desktop.key.nominal")?,
        small: msg("desktop.key.small")?,
        sign: [msg("desktop.key.sign_target")?, msg("desktop.key.sign_scan")?],
        unsigned: msg("desktop.key.unsigned_target")?,
        other_scale: msg("desktop.key.other_scale")?,
        selected: msg("desktop.key.selected")?,
        no_fit: msg("desktop.key.no_fit")?,
        neither: msg("desktop.key.no_fit_no_limits")?,
        neighbour: [
            msg("desktop.key.neighbour")?,
            msg("desktop.key.neighbour_target")?,
            msg("desktop.key.neighbour_both")?,
        ],
        more: msg("desktop.key.more")?,
        hidden: msg("desktop.key.hidden")?,
        searching: msg("desktop.view.searching")?,
        doubt: [
            msg("desktop.key.outdated")?,
            msg("desktop.key.doubtful")?,
            msg("desktop.key.newer_fit")?,
            msg("desktop.key.moved")?,
        ],
        not_judged: [
            msg("desktop.key.not_judged")?,
            msg("desktop.key.search_further")?,
            msg("desktop.key.not_judged_short")?,
            msg("desktop.key.search_nearest")?,
            msg("desktop.key.fit_first")?,
        ],
        judged: [msg("desktop.key.highest_judged")?, msg("desktop.key.lowest_judged")?],
        worst: [msg("desktop.key.outside")?, msg("desktop.key.highest")?, msg("desktop.key.lowest")?],
        modes: [
            ("shaded", MeshDisplayMode::Shaded, msg("desktop.view.mode_shaded")?),
            ("edges", MeshDisplayMode::ShadedEdges, msg("desktop.view.mode_edges")?),
        ],
    };
    Ok(PanelDecl {
        id: panel(VIEWPORT_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title: text.title.clone(),
        default_area: DockArea::Center,
        is_viewport: true,
        redact_in_capture: false,
        render: Box::new(move |ui| draw_viewport(ui, &text, &lock(&chrome))),
    })
}

fn draw_viewport(ui: &mut PanelUi, text: &ViewportText, chrome: &ViewportChrome) {
    let raised = UiStyleToken::SurfaceRaised;
    ui.heading("title", text.title.clone(), None);
    ui.ax_group("tools", text.tools.clone(), "group", |ui| {
        if chrome.read_only {
            let label = text.read_only.clone();
            ui.ax_status_chip("read_only", "[!]", label, UiStyleToken::StatusStale, raised, None, None);
        }
        if chrome.has_home {
            ui.button("projects", text.projects.clone(), None, "enabled");
        }
        for (name, label) in text.buttons.iter().filter(|(name, _)| *name != "undo" || !chrome.read_only) {
            ui.button(name, label.clone(), None, "enabled");
        }
        let modes = text
            .modes
            .iter()
            .map(|(name, mode, label)| (*name, *mode == chrome.mode && (!chrome.realistic || chrome.cpu), label));
        let realistic = (!chrome.cpu).then_some(("realistic", chrome.realistic, &text.realistic));
        let reference = chrome.reference.map(|on| ("reference", on, &text.reference));
        for (name, on, label) in modes.chain(realistic).chain(reference) {
            let (ink, under) = if on {
                (UiStyleToken::BrandOnAccent, UiStyleToken::BrandAccent)
            } else {
                (UiStyleToken::TextPrimary, raised)
            };
            let state = if on { "pressed" } else { "enabled" };
            ui.ax_button_described(name, label.clone(), None, None, None, ink, under, state);
        }
        // Why the measuring look is drawn although the other one was chosen.
        let turned = chrome.look_waits.then_some("turned");
        if let Some(why) = chrome.look.0.or(turned).filter(|_| chrome.realistic && !chrome.cpu) {
            if let Ok(id) = MessageId::parse(&format!("desktop.view.look_{why}")) {
                ui.text("look", id, UiStyleToken::TextSecondary, raised);
            }
        }
        if let Some((name, seconds, can_cancel)) = &chrome.running {
            let is_long = *seconds >= LONG_S;
            let seconds = UiNumber::Count(i64::try_from(*seconds).unwrap_or(i64::MAX));
            let args = Args::new().with_text("name", name).with_ui_number("seconds", seconds);
            let how = match (chrome.closing, chrome.wait) {
                (true, _) => &text.closing,
                (_, true) => &text.wait,
                _ if is_long => &text.running_long,
                _ => &text.running,
            };
            let line = ui.message(how, &args);
            if *can_cancel {
                ui.button("cancel", text.cancel.clone(), None, "enabled");
            }
            ui.text("running", line, UiStyleToken::TextPrimary, raised);
        }
        if chrome.cpu {
            ui.text("cpu", text.cpu.clone(), UiStyleToken::StatusIndeterminate, raised);
        }
        if chrome.remarks > 0 {
            let label = names::remarks(ui.ui_text(), chrome.remarks);
            let label = fid_shell::UntrustedText::from_content(&label);
            ui.ax_button_described("remarks", label, None, None, None, UiStyleToken::StatusStale, raised, "enabled");
        }
        if chrome.stale {
            ui.text("stale", text.stale.clone(), UiStyleToken::StatusStale, raised);
        }
        if chrome.key_missing {
            ui.text("key_missing", text.key_missing.clone(), UiStyleToken::StatusStale, raised);
        }
        if let Some(why) = &chrome.fault {
            let why = ui.message(&text.fault, &Args::new().with_text("why", why));
            ui.text("fault", why, UiStyleToken::StatusNonconforms, raised);
        }
        if chrome.searching {
            ui.text("searching", text.searching.clone(), UiStyleToken::TextPrimary, raised);
        }
        if let Some(value) = &chrome.hidden {
            let line = ui.message(&text.hidden, &Args::new().with_text("value", value));
            ui.text("hidden", line, UiStyleToken::StatusStale, raised);
        }
        if let Some(said) = &chrome.not_drawn {
            let said = fid_shell::UntrustedText::from_content(said);
            ui.text("not_drawn", said, UiStyleToken::TextPrimary, raised);
        } else if chrome.empty {
            ui.text("empty", text.empty.clone(), UiStyleToken::TextSecondary, raised);
        } else if chrome.alone && !chrome.read_only {
            ui.text("alone", text.alone.clone(), UiStyleToken::TextSecondary, raised);
        }
    });
    ui.viewport_slot("canvas", text.canvas.clone(), "active");
    for (k, key) in chrome.keys.iter().enumerate() {
        let beside = match chrome.neighbour {
            _ if k + 1 < chrome.keys.len() => None,
            [false, false] => None,
            [false, true] => Some(&text.neighbour[0]),
            [true, false] => Some(&text.neighbour[1]),
            [true, true] => Some(&text.neighbour[2]),
        };
        let selected = chrome.selected && k + 1 == chrome.keys.len();
        let beside = [selected.then_some(&text.selected), beside];
        let realistic = chrome.is_realistic();
        draw_key(ui, text, key, &key_id(k), chrome.key_level, beside, realistic);
    }
}

fn hex([r, g, b]: [u8; 3]) -> Option<Rgb8> {
    Rgb8::parse_hex(&format!("#{r:02x}{g:02x}{b:02x}")).ok()
}

/// Metal in the key, as it is seen from the front in the middle of the light.
const METAL: [u8; 3] = [0xa6, 0xa7, 0xa8];

/// The most characters of a name in the title of a key.
const KEY_NAME_CHARS: usize = 44;

/// How much of the keys is on show: everything; no notes and counts; of the bands only the ends and the middle;
/// short names; nothing but these bands, and a word where the rest is; and without that word.
const KEY_LEVELS: u8 = 6;

fn draw_key(
    ui: &mut PanelUi,
    text: &ViewportText,
    key: &Key3d,
    id: &str,
    level: u8,
    beside: [Option<&MessageId>; 2],
    realistic: bool,
) {
    let [title, above, at, below, up_to, between, counted, no_data] = &text.key;
    let small = &text.small;
    let (scan, name) = (&key.short_scan, &key.short_name);
    let title = if level < 3 { title } else { small };
    let title =
        ui.message(title, &Args::new().with_text("scan", scan).with_text("name", name).with_text("unit", key.unit));
    // In the title, where it takes no line from the other key.
    let title = match key.other_scale {
        true => ui.message(&text.other_scale, &Args::new().with_text("title", title.as_str())),
        false => title,
    };
    let whole = |n: u64| UiNumber::Count(i64::try_from(n).unwrap_or(i64::MAX));
    ui.ax_list(id, title, "legend", |ui| {
        let line = |ui: &mut PanelUi, name: &str, label| {
            ui.text(name, label, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
        };
        // Before the colours, what makes them unfit to judge by.
        for (is, name, message) in [
            (key.outdated, "outdated", 0),
            (key.newer_fit == Some(false) && !key.outdated, "newer_fit", 2),
            (key.newer_fit == Some(true) && !key.outdated, "newer_fit", 3),
            (key.doubtful, "doubtful", 1),
        ] {
            if let (true, Some(message)) = (is, text.doubt.get(message)) {
                line(ui, &format!("{id}_{name}"), ui.message(message, &Args::new()));
            }
        }
        // The highest bin first, as on a scale that stands upright.
        // Where not all are listed, the one in which most of the part lies is.
        let most = key.rows.iter().enumerate().max_by_key(|(_, r)| r.count).map_or(0, |(i, _)| i);
        let few = [0, key.rows.len() / 2, key.rows.len().saturating_sub(1), most];
        for (i, row) in key.rows.iter().enumerate().rev().filter(|(i, _)| level < 2 || few.contains(i)) {
            let args = |mut args: Args| {
                for (name, value) in [("from", &row.from), ("to", &row.to)] {
                    if let Some(value) = value {
                        args = args.with_text(name, value);
                    }
                }
                args
            };
            let range = match (&row.from, &row.to) {
                // A kernel bin holds its upper edge; what is beyond a ramp does not.
                (None, _) if row.hatched => below,
                (None, _) => up_to,
                (_, None) => above,
                (Some(a), Some(b)) if a == b => at,
                _ => between,
            };
            let mut label = ui.message(range, &args(Args::new()));
            if let Some(count) = row.count.filter(|_| level == 0) {
                let args = Args::new().with_text("range", label.as_str()).with_ui_number("count", whole(count));
                label = ui.message(counted, &args);
            }
            if row.metal && realistic {
                label = ui.message(&text.metal, &Args::new().with_text("range", label.as_str()));
            }
            line(ui, &format!("{id}_bin_{i}"), label);
        }
        if realistic && level >= 3 {
            let [look, hollows] = &text.look_short;
            line(ui, &format!("{id}_look"), ui.message(if key.hollows { hollows } else { look }, &Args::new()));
        }
        if realistic && level < 3 {
            line(ui, &format!("{id}_look"), ui.message(&text.look, &Args::new()));
        }
        if realistic && key.hollows && level < 3 {
            line(ui, &format!("{id}_hollows"), ui.message(&text.hollows, &Args::new()));
        }
        // Points that found nothing can be the worst of the part, so they are never left out.
        if let Some((count, limit)) = &key.not_judged {
            let args = Args::new().with_ui_number("count", whole(*count)).with_text("limit", limit);
            let [whole, further, short, nearest, fit_first] = &text.not_judged;
            let advice = match (key.no_fit, key.straight) {
                (true, _) => fit_first,
                (_, true) => nearest,
                _ => further,
            };
            let said = if level < 3 { vec![whole, advice] } else { vec![short] };
            for (i, message) in said.into_iter().enumerate() {
                line(
                    ui,
                    &format!("{id}_not_judged_{i}"),
                    ui.message(message, &args.clone().with_text("unit", key.unit)),
                );
            }
        }
        // Shown at zero too, where there is room: it says that every point has a value.
        let not_judged = key.not_judged.as_ref().map_or(0, |(count, _)| *count);
        let others = key.no_data.saturating_sub(not_judged);
        if others > 0 || (level == 0 && not_judged == 0) {
            let label = ui.message(no_data, &Args::new().with_ui_number("count", whole(others)));
            line(ui, &format!("{id}_no_data"), label);
        }
        for (name, message) in ["selected", "neighbour"].into_iter().zip(beside) {
            if let Some(message) = message {
                line(ui, &format!("{id}_{name}"), ui.message(message, &Args::new()));
            }
        }
        // The distances then have the whole error of the position too.
        if key.no_fit && key.limits.is_some() && level < 5 {
            line(ui, &format!("{id}_no_fit"), ui.message(&text.no_fit, &Args::new()));
        }
        // Which side is which. On the key itself, because the wrong way round looks as good.
        if level < 4 {
            let of = usize::from(!key.against_target);
            line(ui, &format!("{id}_sign"), ui.message(&text.sign[of], &Args::new()));
            if key.unsigned_edge {
                line(ui, &format!("{id}_unsigned"), ui.message(&text.unsigned, &Args::new()));
            }
        }
        // Without limits no colour says that the part is good.
        let label = match &key.limits {
            // In one line, so that a small window keeps the bands.
            None if key.no_fit => ui.message(&text.neither, &Args::new()),
            None => ui.message(&text.limits[0], &Args::new()),
            Some([lower, upper]) => {
                let or = |side: &Option<String>| side.clone().unwrap_or_else(|| "...".into());
                ui.message(&text.limits[1], &Args::new().with_text("lower", or(lower)).with_text("upper", or(upper)))
            }
        };
        if level < 4 || key.limits.is_some() || (key.no_fit && level < 5) {
            line(ui, &format!("{id}_limits"), label);
        }
        if let Some([count, all]) = key.outside {
            let args = Args::new().with_ui_number("count", whole(count)).with_ui_number("all", whole(all));
            line(ui, &format!("{id}_outside"), ui.message(&text.worst[0], &args));
        }
        if key.surface && level == 0 {
            line(ui, &format!("{id}_worst"), ui.message(&text.limits[2], &Args::new()));
        }
        if key.nominal && level == 0 {
            line(ui, &format!("{id}_nominal"), ui.message(&text.nominal, &Args::new()));
        }
        // In a cloud a nearer point can hide a worse one, and a small spot is easy to miss.
        let extremes = key.extremes.iter().filter(|_| level < 4);
        let named = if key.not_judged.is_some() { &text.judged[..] } else { &text.worst[1..] };
        for (((value, _), name), message) in extremes.zip(EXTREMES).zip(named) {
            let label = ui.message(message, &Args::new().with_text("value", value));
            ui.button(&format!("{id}{name}"), label, None, "enabled");
        }
        if level == 4 {
            line(ui, &format!("{id}_more"), ui.message(&text.more, &Args::new()));
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::still::compose;
    use fid_view::draw::{Mesh, Paint, Triangle, Vertex};

    /// What an answer wants to be noticed stands above the message that comes later with the view, and in the problems.
    #[test]
    fn what_needs_attention_is_said_first_and_stays() {
        let mut session = Session::over(InProcessHost::for_process(PortKind::Cli).unwrap()).unwrap();
        let words = "The scan is about 25 times as large as the nominal.";
        let result = CValue::Obj(BTreeMap::from([("attention".to_string(), CValue::Str(words.into()))]));
        let reply = Envelope {
            envelope_version: 1,
            command_id: "compare.surface_cad@1".into(),
            outcome: Outcome::Computed,
            error: None,
            journal_entry_hash: None,
            job_id: None,
            request_id: None,
            result: Some(result),
        };
        session.after(&reply);
        session.say("It was compared.");
        let mut fonts = Fonts::bundled().unwrap();
        let frame = session.paint(&mut fonts, [1000, 700], 1.).unwrap();
        let ax = session.ax_tree(&frame).unwrap();
        let above = frame.bounds["viz.notice/attention"];
        let said = ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).unwrap();
        assert_eq!(
            (ax.get_str("viz.notice/attention").unwrap().name.as_str(), said.name.as_str()),
            (words, "It was compared.")
        );
        assert!(above.y < frame.bounds[said.id.as_str()].y);
        assert!(ax.iter().any(|n| n.id.as_str().starts_with("viz.problems/") && n.name.contains(words)));
        assert!(session.end_notice() && !session.end_notice());
    }

    /// The project follows no scan results, so they take the state of what they were made from.
    #[test]
    fn what_is_made_from_an_old_element_is_not_done() {
        let session = Session::over(InProcessHost::for_process(PortKind::Cli).unwrap()).unwrap();
        let id = Uuid::from_u128;
        let row = |n: u128, state| TreeRowModel {
            entity_id: id(n).to_string(),
            parent: None,
            kind: "geo.mesh".into(),
            name: format!("Part {n}"),
            status: fid_shell::ResultOutcome::NotEvaluated,
            state,
            within: Vec::new(),
            visible: true,
        };
        let made = |n: u128, from: &[u128]| fid_compose::Made {
            element: id(n),
            kind: "scan.field",
            command: "compare.surface_actual@1".into(),
            from: from.iter().map(|n| id(*n)).collect(),
            alignment: None,
        };
        let rows = vec![row(1, ElementState::Current), row(2, ElementState::Failed), row(3, ElementState::Current)];
        let made = [made(4, &[1, 3]), made(5, &[1, 2]), made(6, &[5])];
        let (rows, _) = names::with_made(rows, &made, &[], &[], &BTreeMap::new(), session.text.as_ref());
        let states: Vec<_> = rows.iter().skip(3).map(|r| r.state).collect();
        assert_eq!(states, [ElementState::Current, ElementState::Outdated, ElementState::Outdated]);
    }

    /// No command gives limits yet, so the key is made by hand.
    #[test]
    fn a_key_with_limits_counts_what_is_outside_and_shows_its_mark() {
        let mut session = Session::over(InProcessHost::for_process(PortKind::Cli).unwrap()).unwrap();
        lock(&session.chrome).keys = vec![Key3d {
            hollows: false,
            element: String::new(),
            field: String::new(),
            scan: "Scan".into(),
            name: "Deviation".into(),
            short_scan: "Scan".into(),
            short_name: "Deviation".into(),
            unit: "mm",
            rows: Vec::new(),
            no_data: 0,
            not_judged: None,
            unsigned_edge: false,
            other_scale: false,
            surface: true,
            against_target: true,
            nominal: false,
            limits: Some([Some("-0.1".into()), None]),
            outside: Some([3, 40]),
            outdated: true,
            no_fit: true,
            newer_fit: None,
            straight: false,
            doubtful: true,
            extremes: Vec::new(),
        }];
        let mut fonts = Fonts::bundled().unwrap();
        let still = compose(&mut session, &mut View3d::cpu(), &mut fonts, [900, 700], 1.).unwrap();
        let ax = session.ax_tree(&still.frame).unwrap();
        let line = ax.get_str("viz.viewport/key_outside").unwrap();
        assert_eq!(line.name, "Beyond the limits: 3 of 40 measured points, no decision");
        for (id, text) in [("outdated", "Out of date: compare again"), ("doubtful", "Doubtful alignment, see Details")]
        {
            assert_eq!(ax.get_str(&format!("viz.viewport/key_{id}")).unwrap().name, text);
        }
        assert_eq!(ax.get_str("viz.viewport/key_limits").unwrap().name, "Tolerance -0.1 to ...");
        // The sample before the text has the lines and the ground of the map.
        let at = still.frame.bounds.iter().find(|(w, _)| w.as_str() == "viz.viewport/key_outside").unwrap().1;
        let row = (at.y + at.h / 2.) as usize * 900;
        let seen: BTreeSet<[u8; 4]> = still.rgba[(row + at.x as usize) * 4..(row + at.x as usize + 16) * 4]
            .chunks(4)
            .map(|p| <[u8; 4]>::try_from(p).unwrap())
            .collect();
        let [r, g, b] = MAP_BACKGROUND;
        assert!([[0, 0, 0, 255], [255; 4], [r, g, b, 255]].iter().all(|c| seen.contains(c)), "{seen:?}");
    }

    #[test]
    fn a_failed_look_marks_the_view_until_the_next_one() {
        let mut session = Session::over(InProcessHost::for_process(PortKind::Cli).unwrap()).unwrap();
        let command = CommandId::parse(HEADS_CMD).unwrap();
        let mut reply = session.bus.submit(command, CValue::Obj(BTreeMap::new()));
        reply.result = None;
        assert!(session.show_findings(&fid_canon::parse(br#"{"results":[{"id":"a"}]}"#).unwrap()));
        let mut fonts = Fonts::bundled().unwrap();
        let mut unsure = |session: &mut Session| {
            let frame = session.paint(&mut fonts, [1280, 800], 1.).unwrap();
            frame.bounds.contains_key("viz.findings/unsure")
        };
        assert!(!unsure(&mut session));
        assert!(session.compare_head(&reply), "marked");
        assert!(lock(&session.chrome).stale && unsure(&mut session), "the results say it too");
        assert!(session.show_findings(&fid_canon::parse(br#"{"results":[]}"#).unwrap()));
        assert!(unsure(&mut session), "also when there is none");
        assert!(!session.compare_head(&reply), "nothing new");
        session.head = Some("sha256:1".into());
        let row = [("name", fid_compose::WORKING_BRANCH), ("head", "sha256:1")];
        let row = CValue::Obj(row.map(|(k, v)| (k.to_string(), CValue::Str(v.into()))).into());
        reply.result = Some(CValue::Obj([("branches".to_string(), CValue::Arr(vec![row]))].into()));
        assert!(session.compare_head(&reply), "the mark goes");
        assert!(!lock(&session.chrome).stale && !unsure(&mut session));
        assert!(!session.compare_head(&reply), "nothing new");
        // A mark for another reason stays.
        session.out_of_date("test", "the read failed");
        assert!(!session.compare_head(&reply));
        assert!(lock(&session.chrome).stale);
    }

    #[test]
    fn a_scene_that_cannot_be_drawn_and_a_failed_refresh_are_said_and_nothing_ends() {
        let mut session = Session::over(InProcessHost::for_process(PortKind::Cli).unwrap()).unwrap();
        let at = |x: f64, y: f64| Vertex::at([x, y, 0.], [0., 0., 1.]);
        let good = Mesh {
            entity: Uuid::from_u128(1),
            vertices: vec![at(0., 0.), at(1., 0.), at(0., 1.)],
            triangles: vec![Triangle { id: [1, 0], corners: [0, 1, 2], colour: [1.; 3], paint: Paint::Lit }],
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        };
        let mut bad = good.clone();
        bad.triangles[0].corners = [0, 1, 9];
        let mut fonts = Fonts::bundled().unwrap();
        let source = fid_render::frame::graph::WgpuSource::new();
        for mut view in [View3d::cpu(), View3d::new(&source)] {
            let mut said = |session: &mut Session, mesh: &Mesh| {
                Arc::make_mut(&mut session.scene).meshes = vec![mesh.clone()];
                session.restyle();
                let still = compose(session, &mut view, &mut fonts, [900, 600], 1.).unwrap();
                let ax = session.ax_tree(&still.frame).unwrap();
                ["fault", "stale"].map(|id| ax.get_str(&format!("viz.viewport/{id}")).is_some())
            };
            assert_eq!(said(&mut session, &bad), [true, false]);
            session.out_of_date("test", "the read failed");
            assert_eq!(said(&mut session, &good), [false, true]);
            lock(&session.chrome).stale = false;
        }
    }
}
