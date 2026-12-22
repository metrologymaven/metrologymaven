//! The start screen (VIZ.SHELL.DOCK.WINDOW): what a person sees who starts the application without a
//! project, or with one that cannot be opened. It offers a new project and the recent ones. Everything
//! goes through the registry commands `project.create_project@1` and `project.list_projects@1`; the
//! folders are those that were approved for this machine, and the person chooses between them.
use crate::input::Key;
use crate::session::{lock, Session};
use crate::{names, DesktopError};
use fid_canon::CValue;
use fid_compose::is_folder_name;
use fid_shell::{Args, DockArea, MessageId, PanelDecl, PanelId, UiStyleToken, UntrustedText};
use fid_surface::Outcome;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const START_PANEL_ID: &str = "viz.start";
/// The recent projects on show.
const MAX_RECENT: usize = 8;

/// Opens a project by its handle, to change it or only to read it.
pub type Opener = Box<dyn Fn(&str, bool) -> Result<Session, DesktopError> + Send>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Recent {
    handle: String,
    label: String,
    opened: String,
}

/// What was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chosen {
    handle: String,
    write: bool,
    /// The commands that bring a file in are shown next.
    import: bool,
}

/// What the start screen shows.
#[derive(Debug, Clone, Default)]
pub(crate) struct Start {
    /// The folders in which projects can be made, by the names they were approved under.
    places: Vec<String>,
    place: usize,
    name: String,
    recent: Vec<Recent>,
    /// What went wrong last, in words, with the detail for whoever helps.
    problem: Option<String>,
    /// A project that another program has open.
    locked: Option<String>,
    chosen: Option<Chosen>,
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
    Ok(PanelDecl {
        id: PanelId::parse(START_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title,
        default_area: DockArea::Top,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            let start = lock(&start);
            let (ink, soft, ground) =
                (UiStyleToken::TextPrimary, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            let say = |ui: &fid_shell::PanelUi, id: &str, args: &Args| {
                UntrustedText::from_content(names::say(ui.ui_text(), &format!("desktop.start.{id}"), args))
            };
            ui.heading("welcome", welcome.clone(), None);
            if let Some(problem) = &start.problem {
                ui.text("problem", UntrustedText::from_content(problem), UiStyleToken::StatusNonconforms, ground);
            }
            if start.locked.is_some() {
                ui.button("read_only", read.clone(), None, "enabled");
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
                    if let Some(folder) = folder(&start.name) {
                        let args = Args::new().with_text("place", place).with_text("folder", folder);
                        let line = say(ui, "goes_to", &args);
                        ui.text("goes_to", line, soft, ground);
                    }
                    ui.button("create", create.clone(), None, "enabled");
                    ui.button("create_import", import.clone(), None, "enabled");
                }
            }
            ui.heading("recent", recent.clone(), None);
            if start.recent.is_empty() {
                ui.text("no_recent", none.clone(), soft, ground);
            }
            for (i, r) in start.recent.iter().enumerate() {
                // The day is enough to tell them apart; the handle tells two of one name apart.
                let day = r.opened.get(..10).unwrap_or_default();
                let place = r.handle.strip_prefix("root:").unwrap_or(&r.handle);
                let args = Args::new().with_text("name", &r.label).with_text("day", day).with_text("place", place);
                let line = say(ui, "open", &args);
                ui.button(&format!("open_{i}"), line, None, "enabled");
            }
        }),
    })
}

impl Session {
    /// The application without a project: the start screen.
    pub fn start() -> Result<Self, DesktopError> {
        let host = crate::session::process_host()?;
        Self::start_over(host, Box::new(Self::open))
    }

    /// The start screen over a host, with the way to open what is chosen.
    pub fn start_over(host: fid_compose::InProcessHost, opener: Opener) -> Result<Self, DesktopError> {
        let places = host.export_roots();
        let mut session = Self::over(host)?;
        session.opener = Some(opener);
        lock(&session.start).places = places;
        session.read_recent();
        session.show_dialog(START_PANEL_ID);
        session.focus_on("viz.start/name");
        Ok(session)
    }

    /// Says on the start screen why a project did not open.
    pub fn could_not_open(&mut self, handle: &str, why: &DesktopError) {
        let place = handle.strip_prefix("root:").unwrap_or(handle);
        let args = Args::new().with_text("place", place).with_text("why", why.to_string());
        let locked = why.code() == "locked";
        let id = if locked { "desktop.start.locked" } else { "desktop.start.cannot_open" };
        let said = names::say(self.words(), id, &args);
        let mut start = lock(&self.start);
        start.problem = Some(said);
        start.locked = locked.then(|| handle.to_string());
    }

    fn read_recent(&mut self) {
        let Ok(reply) = self.ask("project.list_projects@1", BTreeMap::new()) else { return };
        let Some(CValue::Arr(rows)) = reply.result.as_ref().and_then(|r| member(r, "projects")) else { return };
        let row = |r: &CValue| {
            Some(Recent { handle: string(r, "handle")?, label: string(r, "label")?, opened: string(r, "last_opened")? })
        };
        lock(&self.start).recent = rows.iter().filter_map(row).take(MAX_RECENT).collect();
    }

    pub(crate) fn press_start(&mut self, widget: &str) {
        let number = |prefix: &str| widget.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok());
        if let Some(i) = number("place_") {
            let mut start = lock(&self.start);
            start.place = i.min(start.places.len().saturating_sub(1));
        } else if let Some(i) = number("open_") {
            let mut start = lock(&self.start);
            let handle = start.recent.get(i).map(|r| r.handle.clone());
            start.chosen = handle.map(|handle| Chosen { handle, write: true, import: false });
        } else if widget == "read_only" {
            let mut start = lock(&self.start);
            start.chosen = start.locked.take().map(|handle| Chosen { handle, write: false, import: false });
        } else if widget == "create" || widget == "create_import" {
            self.create_project(widget == "create_import");
        }
    }

    pub(crate) fn start_key(&mut self, key: Key) {
        let typing = self.focused_widget().is_none_or(|w| w == "viz.start/name");
        match key {
            // The space bar presses a button, as everywhere.
            Key::Char(' ') if !typing => {
                self.press_focused();
            }
            // There is one field, so what is typed goes into it wherever the focus was.
            Key::Char(c) if !c.is_control() => {
                self.focus_on("viz.start/name");
                let mut start = lock(&self.start);
                if start.name.chars().count() < 80 {
                    start.name.push(c);
                    start.problem = start.problem.take().filter(|_| start.locked.is_some());
                }
            }
            Key::Backspace if typing => {
                lock(&self.start).name.pop();
            }
            Key::Enter if typing => self.create_project(false),
            Key::Enter => {
                self.press_focused();
            }
            _ => {}
        }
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
            let said = problem("needs_name", &Args::new());
            lock(&self.start).problem = said;
            self.focus_on("viz.start/name");
            return;
        };
        let handle = format!("root:{place}/{folder}");
        let args = [("label", &name), ("target", &handle)];
        let args = args.map(|(k, v)| (k.to_string(), CValue::Str(v.clone())));
        let reply = self.ask("project.create_project@1", args.into());
        let why = match reply {
            Ok(r) if r.outcome == Outcome::Committed => {
                lock(&self.start).chosen = Some(Chosen { handle, write: true, import });
                return;
            }
            Ok(r) => r.error.map(|e| e.message).unwrap_or_default(),
            Err(e) => e.to_string(),
        };
        let args = Args::new().with_text("name", &name).with_text("place", &place).with_text("why", why);
        let said = names::say(self.words(), "desktop.start.cannot_create", &args);
        let mut start = lock(&self.start);
        (start.problem, start.locked) = (Some(said), None);
    }

    /// Opens what was chosen on the start screen. The session that it gives takes the place of this one;
    /// when the project does not open, this one says why.
    pub fn open_chosen(&mut self) -> Option<Session> {
        let chosen = lock(&self.start).chosen.take()?;
        let opened = self.opener.as_ref()?(&chosen.handle, chosen.write);
        match opened {
            Ok(mut session) => {
                session.set_theme(self.theme_id);
                if chosen.import {
                    session.open_palette();
                    "import".chars().for_each(|c| {
                        session.key(Key::Char(c), Default::default());
                    });
                }
                Some(session)
            }
            Err(e) => {
                self.could_not_open(&chosen.handle, &e);
                None
            }
        }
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
