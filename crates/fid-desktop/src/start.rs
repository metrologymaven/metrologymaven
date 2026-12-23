//! The start screen (VIZ.SHELL.DOCK.WINDOW): what a person sees who starts the application without a
//! project, or with one that cannot be opened. It offers a new project and the recent ones. Everything
//! goes through the registry commands `project.create_project@1` and `project.list_projects@1`; the
//! folders are those that were approved for this machine, and the person chooses between them.
use crate::chooser::{Choose, Chosen as FromDialog};
use crate::input::{Key, Mods};
use crate::refusal::{place, support, Cause};
use crate::session::{lock, Replaced, Session, What};
use crate::worker::Worker;
use crate::{names, DesktopError};
use fid_canon::CValue;
use fid_compose::{is_folder_name, InProcessHost};
use fid_shell::{Args, DockArea, MessageId, PanelDecl, PanelId, UiStyleToken, UntrustedText};
use fid_surface::{Envelope, Outcome};
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

pub const START_PANEL_ID: &str = "viz.start";
const CREATE_CMD: &str = "project.create_project@1";
/// The projects on show at once.
const PAGE: usize = 8;

/// How a window gets from one project to another.
#[derive(Clone)]
pub struct Home {
    /// A host without a project, for the start screen.
    pub host: Arc<dyn Fn() -> Result<InProcessHost, DesktopError> + Send + Sync>,
    pub opener: Opener,
}
/// Where the window goes from its project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Next {
    Start,
    Open(String),
}

/// Opens a project by its handle, to change it or only to read it. In a window it runs on a thread of
/// its own, because a large project takes a while.
pub type Opener = Arc<dyn Fn(&str, bool) -> Result<InProcessHost, DesktopError> + Send + Sync>;

/// A project that is being opened.
struct Opening {
    chosen: Chosen,
    answer: Receiver<Result<InProcessHost, DesktopError>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Recent {
    handle: String,
    label: String,
    /// When it was opened last here; none for one that was only found in its folder.
    opened: Option<String>,
}
impl Recent {
    fn day(&self) -> Option<&str> {
        self.opened.as_deref()?.get(..10)
    }
    fn is_named(&self, words: &str) -> bool {
        let text = format!("{} {}", self.label, place(&self.handle)).to_lowercase();
        let begins = |w: &str| text.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(w));
        text.contains(words) || words.split_whitespace().all(begins)
    }
}

/// What was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chosen {
    handle: String,
    write: bool,
    /// The commands that bring a file in are shown next.
    import: bool,
}

/// A project that is being made.
struct Creating {
    name: String,
    place: String,
    handle: String,
    import: bool,
}

/// What the start screen shows.
#[derive(Default)]
pub(crate) struct Start {
    /// The folders to import from, by their approved names.
    imports: Vec<String>,
    /// Whether this version lists the files of such a folder.
    lists_files: bool,
    opening: Option<Opening>,
    creating: Option<Creating>,
    /// Something changed since the window looked last.
    news: bool,
    /// The folders in which projects can be made, by the names they were approved under.
    places: Vec<String>,
    place: usize,
    name: String,
    recent: Vec<Recent>,
    /// What the list is narrowed to, and the first of its rows that is on show.
    find: String,
    first: usize,
    /// Whether the system has a dialog to choose a folder with.
    chooses: bool,
    /// What went wrong last, in words.
    problem: Option<String>,
    /// The code and detail of it, for whoever helps, and whether they are shown.
    support: Option<String>,
    support_open: bool,
    /// How many things the host has to tell.
    pub(crate) remarks: usize,
    /// A project that did not open, but can perhaps be read.
    readable: Option<String>,
    chosen: Option<Chosen>,
}

impl Start {
    fn say(&mut self, problem: Option<String>, support: Option<String>, readable: Option<String>) {
        (self.problem, self.support, self.readable) = (problem, support, readable);
        self.support_open = false;
        self.news = true;
    }
    /// The projects that the list has now.
    fn listed(&self) -> Vec<&Recent> {
        let words = self.find.trim().to_lowercase();
        self.recent.iter().filter(|r| r.is_named(&words)).collect()
    }
    /// Those of them that are on show.
    fn shown(&self) -> Vec<&Recent> {
        self.listed().into_iter().skip(self.first).take(PAGE).collect()
    }
    /// Adds projects that the list does not have yet, at its end.
    fn add(&mut self, more: impl Iterator<Item = Recent>) {
        let known: std::collections::BTreeSet<String> = self.recent.iter().map(|r| r.handle.clone()).collect();
        self.recent.extend(more.filter(|r| !known.contains(&r.handle)));
    }
    fn is_busy(&self) -> bool {
        self.opening.is_some() || self.creating.is_some()
    }
}

/// Whether a person does it better on the start screen than in the form of the command.
pub(crate) fn belongs_to_start(command: &CommandId) -> bool {
    matches!(command.name(), "project.create_project" | "project.open_project")
}

/// The name of the folder of a project: its own name, without the characters that a folder cannot have.
/// None when nothing usable is left.
fn folder(name: &str) -> Option<String> {
    let name = name.trim();
    if is_folder_name(name) {
        return Some(name.into());
    }
    let clean: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).take(80).collect();
    let clean = clean.trim_matches('-').to_string();
    is_folder_name(&clean).then_some(clean)
}

fn member(v: &CValue, key: &str) -> Option<CValue> {
    match v {
        CValue::Obj(o) => o.get(key).cloned(),
        _ => None,
    }
}
fn string(v: &CValue, key: &str) -> Option<String> {
    match member(v, key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// The panel. It lies over an empty window.
pub(crate) fn panel(start: Arc<Mutex<Start>>) -> Result<PanelDecl, DesktopError> {
    let id = |id: &str| MessageId::parse(&format!("desktop.start.{id}"));
    let (title, welcome, intro, fresh) = (id("title")?, id("welcome")?, id("intro")?, id("new")?);
    let (name, create, import) = (id("name")?, id("create")?, id("create_import")?);
    let (recent, none, read) = (id("recent")?, id("no_recent")?, id("read_only")?);
    let (choose, find, next, back) = (id("choose")?, id("find")?, id("next")?, id("back")?);
    Ok(PanelDecl {
        id: PanelId::parse(START_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title,
        default_area: DockArea::Top,
        // It stands where a project has its 3D view.
        is_viewport: true,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            let start = lock(&start);
            let (ink, soft, ground) =
                (UiStyleToken::TextPrimary, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            let say = |ui: &fid_shell::PanelUi, id: &str, args: &Args| {
                UntrustedText::from_content(names::say(ui.ui_text(), &format!("desktop.start.{id}"), args))
            };
            ui.heading("welcome", welcome.clone(), None);
            if let Some(creating) = &start.creating {
                let line = say(ui, "creating", &Args::new().with_text("name", &creating.name));
                ui.text("creating", line, ink, ground);
                return;
            }
            if let Some(opening) = &start.opening {
                let line = say(ui, "opening", &Args::new().with_text("place", place(&opening.chosen.handle)));
                ui.text("opening", line, ink, ground);
                return;
            }
            if let Some(problem) = &start.problem {
                ui.text("problem", UntrustedText::from_content(problem), UiStyleToken::StatusNonconforms, ground);
            }
            if start.readable.is_some() {
                ui.button("read_only", read.clone(), None, "enabled");
            }
            if let Some(support) = &start.support {
                let id = if start.support_open { "support_hide" } else { "support_show" };
                let label = say(ui, id, &Args::new());
                ui.button("support", label, None, "enabled");
                if start.support_open {
                    ui.text("support_text", UntrustedText::from_content(support), soft, ground);
                }
            }
            if start.remarks > 0 {
                let label = names::remarks(ui.ui_text(), start.remarks);
                ui.button("remarks", UntrustedText::from_content(&label), None, "enabled");
            }
            ui.text("intro", intro.clone(), soft, ground);
            ui.heading("new", fresh.clone(), None);
            match start.places.get(start.place) {
                None => {
                    let line = say(ui, "no_place", &Args::new());
                    ui.text("no_place", line, ink, ground);
                }
                Some(place) => {
                    ui.ax_text_field("name", name.clone(), &start.name, false, false, None);
                    // With one folder there is nothing to choose, but where the project goes is said.
                    if start.places.len() > 1 {
                        for (i, other) in start.places.iter().enumerate() {
                            let id = if i == start.place { "place_chosen" } else { "place" };
                            let line = say(ui, id, &Args::new().with_text("place", other));
                            ui.button(&format!("place_{i}"), line, None, "enabled");
                        }
                    }
                    // The line is there before the first letter, so that the buttons do not move under a hand.
                    let args = Args::new().with_text("place", place);
                    let line = match folder(&start.name) {
                        Some(folder) => say(ui, "goes_to", &args.with_text("folder", folder)),
                        None => say(ui, "goes_in", &args),
                    };
                    ui.text("goes_to", line, soft, ground);
                    // Without the list of files the second button would lead nowhere useful.
                    let imports = start.lists_files && !start.imports.is_empty();
                    ui.ax_group("actions", fresh.clone(), "enabled", |ui| {
                        // What Enter does looks like it.
                        let (ink, fill) = (UiStyleToken::BrandOnAccent, UiStyleToken::BrandAccent);
                        ui.ax_button_described("create", create.clone(), None, None, None, ink, fill, "enabled");
                        if imports {
                            ui.button("create_import", import.clone(), None, "enabled");
                        }
                    });
                    if start.lists_files && !imports {
                        let line = say(ui, "no_import", &Args::new());
                        ui.text("no_import", line, soft, ground);
                    }
                }
            }
            ui.heading("recent", recent.clone(), None);
            if start.chooses {
                ui.button("choose", choose.clone(), None, "enabled");
            }
            if start.recent.is_empty() {
                ui.text("no_recent", none.clone(), soft, ground);
            }
            if start.recent.len() > PAGE {
                ui.ax_text_field("find", find.clone(), &start.find, false, false, None);
            }
            let (listed, shown) = (start.listed().len(), start.shown());
            if listed == 0 && !start.recent.is_empty() {
                let line = say(ui, "none_found", &Args::new().with_text("find", start.find.trim()));
                ui.text("none_found", line, soft, ground);
            }
            for (i, r) in shown.iter().enumerate() {
                // The day is enough to tell them apart; the handle tells two of one name apart.
                let args = Args::new().with_text("name", &r.label).with_text("place", place(&r.handle));
                let line = match r.day() {
                    Some(day) => say(ui, "open", &args.with_text("day", day)),
                    None => say(ui, "open_found", &args),
                };
                ui.button(&format!("open_{i}"), line, None, "enabled");
            }
            if listed > PAGE {
                let count = |n: usize| fid_shell::UiNumber::Count(i64::try_from(n).unwrap_or(i64::MAX));
                let args = Args::new().with_ui_number("first", count(start.first + 1));
                let args = args.with_ui_number("last", count(start.first + shown.len()));
                let line = say(ui, "which", &args.with_ui_number("all", count(listed)));
                ui.ax_group("pages", recent.clone(), "enabled", |ui| {
                    if start.first > 0 {
                        ui.button("back", back.clone(), None, "enabled");
                    }
                    if start.first + PAGE < listed {
                        ui.button("next", next.clone(), None, "enabled");
                    }
                    ui.text("which", line, soft, ground);
                });
            }
        }),
    })
}

impl Start {
    /// The recent projects as rows, by widget ID: the name, the folder and when it was opened.
    pub(crate) fn rows(&self, words: &dyn fid_shell::UiText) -> BTreeMap<String, [String; 3]> {
        let row = |(i, r): (usize, &Recent)| {
            let opened = |day| names::say(words, "desktop.start.opened", &Args::new().with_text("day", day));
            let day = r.day().map(opened).unwrap_or_default();
            (format!("{START_PANEL_ID}/open_{i}"), [r.label.clone(), place(&r.handle), day])
        };
        self.shown().into_iter().enumerate().map(row).collect()
    }
}

impl Session {
    /// The application without a project: the start screen.
    pub fn start() -> Result<Self, DesktopError> {
        Self::start_at(crate::session::home())
    }
    /// The start screen of a window that comes back to it from its projects.
    pub fn start_at(home: Home) -> Result<Self, DesktopError> {
        let mut session = Self::start_over((home.host)()?, Arc::clone(&home.opener))?;
        session.set_home(Some(home));
        Ok(session)
    }

    /// The session that follows this one in its window, when it has to go: the start screen, or a project that was
    /// chosen there or made in this one. A project that is left is closed with its session, which lets others have it.
    pub fn next_session(&mut self) -> Option<Session> {
        self.take_folder();
        let Some(next) = self.leaving.take() else { return self.open_chosen() };
        let mut start = match self.home.clone().map(Self::start_at)? {
            Ok(start) => start,
            Err(e) => {
                self.fail(e.code(), &e.to_string());
                return None;
            }
        };
        start.set_theme(self.theme_id);
        start.lister = self.lister.take();
        start.start_lists_files();
        if let Some(wake) = self.wake.clone() {
            start.run_in_background(move || wake());
        }
        start.chooser = self.chooser.clone();
        start.start_chooses();
        if let Next::Open(handle) = next {
            lock(&start.start).chosen = Some(Chosen { handle, write: true, import: false });
        }
        Some(start)
    }
    /// Leaves the project for the start screen, or for another one.
    pub(crate) fn leave(&mut self, next: Next) {
        if self.home.is_some() && !self.must_wait() {
            self.leaving = Some(next);
        }
    }
    pub(crate) fn set_home(&mut self, home: Option<Home>) {
        self.show_way_home(home.is_some());
        self.home = home;
    }
    /// Where a command that makes, opens or closes a project leads the window; none for every other one, and where the
    /// window has no way there.
    pub(crate) fn leads_to(&self, reply: &Envelope) -> Option<Next> {
        let done = matches!(reply.outcome, Outcome::Committed | Outcome::Computed) && self.home.is_some();
        let handle = || string(reply.result.as_ref()?, "handle").map(Next::Open);
        match reply.command_id.as_str() {
            "project.close_project@1" if done => Some(Next::Start),
            CREATE_CMD | "project.open_project@1" if done => handle(),
            _ => None,
        }
    }
    pub(crate) fn start_chooses(&mut self) {
        lock(&self.start).chooses = self.chooser.is_some();
    }

    /// Opens the folder that was chosen in the dialog of the system.
    fn take_folder(&mut self) {
        if !self.is_start() {
            return;
        }
        let Some((_, chosen)) = self.take_answer() else { return };
        let say = |id: &str, args: &Args| Some(names::say(self.words(), &format!("desktop.start.{id}"), args));
        let found = match chosen {
            FromDialog::Nothing => return,
            FromDialog::NoDialog => {
                let said = say("no_dialog", &Args::new());
                return lock(&self.start).say(said, None, None);
            }
            FromDialog::These(all) => all.into_iter().next(),
        };
        let Some(found) = found else { return };
        if let Some(handle) = found.handle.filter(|_| !found.is_place) {
            let chosen = Chosen { handle, write: true, import: false };
            lock(&self.start).chosen = Some(chosen);
            return;
        }
        let all = lock(&self.start).places.join(", ");
        let args = Args::new().with_text("name", found.name).with_text("places", &all);
        let id = match (found.is_place, all.is_empty()) {
            (true, _) => "itself",
            (_, true) => "not_approved",
            _ => "elsewhere",
        };
        let said = say(id, &args);
        lock(&self.start).say(said, None, None);
    }

    /// The start screen over a host, with the way to open what is chosen.
    pub fn start_over(host: InProcessHost, opener: Opener) -> Result<Self, DesktopError> {
        let (places, imports) = (host.export_roots(), host.import_roots());
        let mut session = Self::unread(host, true)?;
        session.opener = Some(opener);
        let lists_files = session.lists_files();
        {
            let mut start = lock(&session.start);
            (start.places, start.imports, start.lists_files) = (places, imports, lists_files);
        }
        session.read_recent();
        session.look_for_projects();
        session.focus_on("viz.start/name");
        Ok(session)
    }

    /// Says on the start screen why a project did not open.
    pub fn could_not_open(&mut self, handle: &str, why: &DesktopError) {
        let root = handle.strip_prefix("root:").and_then(|h| h.split('/').next()).unwrap_or_default();
        let import_only = lock(&self.start).imports.iter().any(|i| i == root);
        let detail = match why {
            DesktopError::Open { detail, .. } => detail.clone(),
            other => other.to_string(),
        };
        let cause = Cause::of(why.code(), &detail, import_only);
        let id = format!("desktop.start.open_{}", cause.words());
        let said = names::say(self.words(), &id, &Args::new().with_text("place", place(handle)));
        let support = self.support(why.code(), &detail);
        let readable = cause.perhaps_readable().then(|| handle.to_string());
        lock(&self.start).say(Some(said), Some(support), readable);
        // The lines moved: the second half of a double click was meant for what stood there before.
        self.replaced = Some(Replaced::Unseen);
    }

    /// The line for whoever helps.
    pub(crate) fn support(&self, code: &str, detail: &str) -> String {
        let (line, cut) = support(code, detail);
        if !cut {
            return line;
        }
        names::say(self.words(), "desktop.start.support_cut", &Args::new().with_text("detail", line))
    }

    pub(crate) fn start_lists_files(&mut self) {
        let lists = self.lists_files();
        lock(&self.start).lists_files = lists;
    }
    /// Whether `import.list_files@1` can be asked.
    pub(crate) fn lists_files(&self) -> bool {
        self.lister.is_some() || CommandId::parse("import.list_files@1").is_ok_and(|c| self.dialogs.knows(&c))
    }

    fn read_recent(&mut self) {
        let Ok(reply) = self.ask("project.list_projects@1", BTreeMap::new()) else { return };
        let Some(CValue::Arr(rows)) = reply.result.as_ref().and_then(|r| member(r, "projects")) else { return };
        let row = |r: &CValue| {
            let opened = Some(string(r, "last_opened")?);
            Some(Recent { handle: string(r, "handle")?, label: string(r, "label")?, opened })
        };
        let mut start = lock(&self.start);
        // Those that were only found stay below the ones that were opened here.
        let found = std::mem::take(&mut start.recent).into_iter().filter(|r| r.opened.is_none());
        start.recent = rows.iter().filter_map(row).collect();
        start.add(found);
    }

    /// Looks for more projects in the approved folders, beside the window: such a drive may have to wake up first.
    fn look_for_projects(&mut self) {
        let (places, start) = (self.places.clone(), Arc::clone(&self.start));
        let look = move || {
            let found = places.projects();
            let mut start = lock(&start);
            let before = start.recent.len();
            start.add(found.into_iter().map(|(handle, label)| Recent { handle, label, opened: None }));
            start.news |= start.recent.len() > before;
        };
        // Without the thread the list has only those that were opened here.
        let _ = std::thread::Builder::new().name("projects".into()).spawn(look);
    }

    pub(crate) fn press_start(&mut self, widget: &str) {
        if lock(&self.start).is_busy() {
            return;
        }
        let number = |prefix: &str| widget.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok());
        if let Some(i) = number("place_") {
            let mut start = lock(&self.start);
            start.place = i.min(start.places.len().saturating_sub(1));
        } else if let Some(i) = number("open_") {
            let mut start = lock(&self.start);
            let handle = start.shown().get(i).map(|r| r.handle.clone());
            start.chosen = handle.map(|handle| Chosen { handle, write: true, import: false });
        } else if widget == "next" || widget == "back" {
            let mut start = lock(&self.start);
            start.first = if widget == "next" { start.first + PAGE } else { start.first.saturating_sub(PAGE) };
            drop(start);
            // Other lines stand under the same buttons now.
            self.replaced = Some(Replaced::Unseen);
        } else if widget == "choose" {
            self.choose(Choose::Project);
        } else if widget == "remarks" {
            self.show_remarks();
        } else if widget == "support" {
            let mut start = lock(&self.start);
            start.support_open = !start.support_open;
        } else if widget == "read_only" {
            let mut start = lock(&self.start);
            start.chosen = start.readable.take().map(|handle| Chosen { handle, write: false, import: false });
        } else if widget == "create" || widget == "create_import" {
            self.create_project(widget == "create_import");
        }
    }

    pub(crate) fn start_key(&mut self, key: Key, mods: Mods) {
        // A shortcut is no text.
        if mods.command || lock(&self.start).is_busy() {
            return;
        }
        let finding = self.focused_widget() == Some("viz.start/find");
        let typing = finding || self.focused_widget().is_none_or(|w| w == "viz.start/name");
        match key {
            Key::Tab => self.focus_next(mods.shift),
            // The space bar presses a button, as everywhere.
            Key::Char(' ') if !typing => {
                self.press_focused();
            }
            Key::Char(c) if finding && !c.is_control() => {
                let mut start = lock(&self.start);
                if start.find.chars().count() < 80 {
                    start.find.push(c);
                }
                start.first = 0;
            }
            Key::Backspace if finding => {
                let mut start = lock(&self.start);
                start.find.pop();
                start.first = 0;
            }
            // What is typed goes into the name of a new project, wherever else the focus was.
            Key::Char(c) if !c.is_control() => {
                self.focus_on("viz.start/name");
                let mut start = lock(&self.start);
                if start.name.chars().count() < 80 {
                    start.name.push(c);
                    if start.readable.is_none() {
                        start.say(None, None, None);
                    }
                }
            }
            Key::Backspace if typing => {
                lock(&self.start).name.pop();
            }
            // The first one that fits.
            Key::Enter if finding => self.press_start("open_0"),
            Key::Enter if typing => self.create_project(false),
            Key::Enter => {
                self.press_focused();
            }
            _ => {}
        }
    }
    pub(crate) fn set_find(&mut self, words: &str) {
        let mut start = lock(&self.start);
        start.find = words.chars().filter(|c| !c.is_control()).take(80).collect();
        start.first = 0;
    }
    pub(crate) fn set_start_name(&mut self, name: &str) {
        lock(&self.start).name = name.chars().filter(|c| !c.is_control()).take(80).collect();
    }

    fn create_project(&mut self, import: bool) {
        let (name, place) = {
            let start = lock(&self.start);
            (start.name.trim().to_string(), start.places.get(start.place).cloned())
        };
        let Some(place) = place else { return };
        let problem = |id: &str, args: &Args| Some(names::say(self.words(), &format!("desktop.start.{id}"), args));
        let Some(folder) = folder(&name) else {
            // Some names mean a device on Windows, so no project can be moved there under them.
            let id = if name.chars().any(char::is_alphanumeric) { "other_name" } else { "needs_name" };
            let said = problem(id, &Args::new().with_text("name", &name));
            lock(&self.start).say(said, None, None);
            self.focus_on("viz.start/name");
            return;
        };
        let handle = format!("root:{place}/{folder}");
        let args = [("label", &name), ("target", &handle)];
        let args = args.map(|(k, v)| (k.to_string(), CValue::Str(v.clone())));
        let reply = self.later(|s| s.ask(CREATE_CMD, args.into()));
        let mut start = lock(&self.start);
        start.say(None, None, None);
        start.creating = Some(Creating { name, place, handle, import });
        drop(start);
        match reply {
            Ok(reply) => match Worker::ticket(&reply) {
                Some(ticket) => self.wait_for(ticket, CREATE_CMD, What::Create, false),
                None => self.created(&reply),
            },
            Err(e) => self.not_created(e.code(), &e.to_string()),
        }
    }

    /// Goes on when the project is there, or says why it is not.
    pub(crate) fn created(&mut self, reply: &Envelope) {
        if reply.outcome != Outcome::Committed {
            let error = reply.error.as_ref();
            let reason = error.and_then(|e| string(e.details.as_ref()?, "bus_reason"));
            let code = reason.or_else(|| error.map(|e| e.code.as_str().to_string())).unwrap_or_default();
            let detail = error.map(|e| e.message.clone()).unwrap_or_default();
            return self.not_created(&code, &detail);
        }
        let mut start = lock(&self.start);
        if let Some(Creating { handle, import, .. }) = start.creating.take() {
            start.chosen = Some(Chosen { handle, write: true, import });
        }
    }
    fn not_created(&mut self, code: &str, detail: &str) {
        let Some(Creating { name, place, .. }) = lock(&self.start).creating.take() else { return };
        let cause = match Cause::of(code, detail, false) {
            // Other causes do not come from making a project; they have no words of their own here.
            // A link under this name leads outside; it is not followed, and the name is taken.
            Cause::Unapproved if code == "outside_root" => Cause::Taken,
            c @ (Cause::Missing
            | Cause::Denied
            | Cause::Unapproved
            | Cause::Taken
            | Cause::TooLong
            | Cause::Full
            | Cause::Network) => c,
            _ => Cause::Unknown,
        };
        let id = format!("desktop.start.create_{}", cause.words());
        let said = names::say(self.words(), &id, &Args::new().with_text("name", &name).with_text("place", &place));
        let support = self.support(code, detail);
        lock(&self.start).say(Some(said), Some(support), None);
        self.replaced = Some(Replaced::Unseen);
    }

    /// Opens what was chosen on the start screen. The session that it gives takes the place of this one;
    /// when the project does not open, this one says why. In a window the opening goes on beside it, and
    /// a later call gives the session.
    pub fn open_chosen(&mut self) -> Option<Session> {
        let chosen = lock(&self.start).chosen.take();
        if let Some(chosen) = chosen {
            let opener = Arc::clone(self.opener.as_ref()?);
            let (tell, answer) = std::sync::mpsc::channel();
            let (handle, write, wake) = (chosen.handle.clone(), chosen.write, self.wake.clone());
            let beside = wake.is_some();
            let open = move || {
                if tell.send(opener(&handle, write)).is_ok() {
                    wake.iter().for_each(|w| w());
                }
            };
            if !beside {
                open();
            } else if let Err(e) = std::thread::Builder::new().name("open".into()).spawn(open) {
                self.could_not_open(&chosen.handle, &DesktopError::Shell(e.to_string()));
                return None;
            }
            let mut start = lock(&self.start);
            start.say(None, None, None);
            start.opening = Some(Opening { chosen, answer });
        }
        let opened = match lock(&self.start).opening.as_ref()?.answer.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Ok(opened) => opened,
            Err(TryRecvError::Disconnected) => Err(DesktopError::Shell("the opening ended with a fault".into())),
        };
        let chosen = lock(&self.start).opening.take()?.chosen;
        match opened.and_then(|host| self.next_over(host, &chosen)) {
            Ok(session) => Some(session),
            Err(e) => {
                // A project that was just made is on the list now, so it can be tried again.
                self.read_recent();
                self.could_not_open(&chosen.handle, &e);
                None
            }
        }
    }

    /// The session that follows this one in its window.
    fn next_over(&mut self, host: InProcessHost, chosen: &Chosen) -> Result<Session, DesktopError> {
        let mut session = Self::unread(host, false)?;
        session.set_read_only(!chosen.write);
        session.place = Some(place(&chosen.handle));
        session.lister = self.lister.take();
        session.set_home(self.home.clone());
        session.chooser = self.chooser.clone();
        session.set_theme(self.theme_id);
        if let Some(wake) = self.wake.clone() {
            session.run_in_background(move || wake());
        }
        session.refresh();
        if chosen.import {
            session.open_files();
        }
        Ok(session)
    }

    /// Whether the start screen has something new to show since the last call.
    pub fn start_news(&self) -> bool {
        std::mem::take(&mut lock(&self.start).news)
    }
}

#[cfg(test)]
mod tests {
    use super::folder;

    #[test]
    fn a_name_becomes_a_folder_that_every_system_can_have() {
        let of = |name: &str| folder(name);
        assert_eq!(of("Flange 12").as_deref(), Some("Flange 12"));
        assert_eq!(of("  Gehäuse ").as_deref(), Some("Gehäuse"));
        assert_eq!(of("A/B: rev. 2").as_deref(), Some("A-B--rev--2"));
        assert_eq!(of("../../etc").as_deref(), Some("etc"));
        for nothing in ["", "   ", "..", "/", "con", "nul"] {
            assert_eq!(of(nothing), None, "{nothing}");
        }
    }
}
