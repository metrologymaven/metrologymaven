//! The dialog of the system in which a person chooses a file or a folder (D-137). What comes back is a place on this
//! computer; the window turns it into a handle of an approved folder at once ([`fid_compose::Places`]), and neither
//! shows it nor sends it to a command.
use crate::session::{lock, Session};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What is to be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choose {
    /// The folder of a project.
    Project,
    /// Files to import.
    Files(Wanted),
}
/// What a dialog for files says and offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// Its title, with the ends of the names that can be read.
    pub title: String,
    /// What the choice of all files is called. It comes first: a folder whose files cannot be read must not look empty.
    pub all: String,
    /// What a kind is called, and the ends of the names.
    pub kinds: Vec<(String, Vec<String>)>,
}
/// Takes what was chosen; nothing when the person changed their mind.
pub type Answer = Box<dyn FnOnce(Vec<PathBuf>) + Send>;
/// Opens the dialog and comes back at once.
pub type Chooser = Arc<dyn Fn(Choose, Answer) + Send + Sync>;

/// Hardly anybody closes a dialog as fast as this: it was never there. Who does gets the other way to choose, which is
/// better than a button that does nothing.
const NEVER_SEEN: Duration = Duration::from_millis(1000);

/// A dialog that is open.
#[derive(Clone)]
pub(crate) struct Choosing {
    pub what: Choose,
    since: Instant,
    answer: Arc<Mutex<Option<Vec<Found>>>>,
}
/// What was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// Its name without its place, which is nobody's business but the person's.
    pub name: String,
    /// Its handle, if it lies in an approved folder.
    pub handle: Option<String>,
    /// It is an approved folder itself.
    pub is_place: bool,
}
pub(crate) enum Chosen {
    Nothing,
    /// The dialog did not open, as on a system without one.
    NoDialog,
    These(Vec<Found>),
}

impl Session {
    /// Gives the window the dialog of the system.
    pub fn set_chooser(&mut self, chooser: Chooser) {
        self.chooser = Some(chooser);
        self.start_chooses();
    }

    /// Opens the dialog, if there is none open.
    pub(crate) fn choose(&mut self, what: Choose) {
        let Some(chooser) = self.chooser.clone().filter(|_| self.choosing.is_none()) else { return };
        let answer: Arc<Mutex<Option<Vec<Found>>>> = Arc::default();
        let (to, wake, places) = (Arc::clone(&answer), self.wake.clone(), self.places.clone());
        self.choosing = Some(Choosing { what: what.clone(), since: Instant::now(), answer });
        chooser(
            what,
            // The dialog answers on a thread of its own: a drive on the network can take long to say where a file lies.
            Box::new(move |chosen: Vec<PathBuf>| {
                let found = |path: &PathBuf| Found {
                    name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    handle: places.handle_of(path),
                    is_place: places.is_place(path),
                };
                *lock(&to) = Some(chosen.iter().map(found).collect());
                wake.iter().for_each(|w| w());
            }),
        );
    }

    /// What the dialog has given, once.
    pub(crate) fn take_answer(&mut self) -> Option<(Choose, Chosen)> {
        let found = lock(&self.choosing.as_ref()?.answer).take()?;
        let asked = self.choosing.take()?;
        let chosen = match found.is_empty() {
            true if asked.since.elapsed() < NEVER_SEEN => Chosen::NoDialog,
            true => Chosen::Nothing,
            false => Chosen::These(found),
        };
        Some((asked.what, chosen))
    }
}

/// Whether the system can have a dialog. On Linux it comes over the bus of the session, and without that nothing would
/// answer, or only after a while.
fn has_dialog() -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        return true;
    }
    let named = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|a| !a.is_empty());
    let usual = std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|dir| PathBuf::from(dir).join("bus").exists());
    named || usual
}

/// The dialog of the system over a window. Without one, as on a Linux without a desktop portal, nothing is chosen.
pub(crate) fn of_system(window: &Arc<winit::window::Window>) -> Chooser {
    let window = Arc::clone(window);
    // Where the last files were chosen, until the window closes: the next one mostly lies beside them.
    let last: Arc<Mutex<Option<PathBuf>>> = Arc::default();
    Arc::new(move |what, answer| {
        if !has_dialog() {
            return answer(Vec::new());
        }
        let last = Arc::clone(&last);
        let dialog = rfd::AsyncFileDialog::new().set_parent(window.as_ref());
        // It is made here, on the thread of the window, as macOS wants it, and waited for on another.
        let (one, many) = match what {
            Choose::Project => (Some(dialog.pick_folder()), None),
            Choose::Files(wanted) => {
                let dialog = dialog.set_title(&wanted.title).add_filter(&wanted.all, &["*"]);
                let dialog = match lock(&last).clone() {
                    Some(folder) => dialog.set_directory(folder),
                    None => dialog,
                };
                let all = wanted.kinds.iter().fold(dialog, |d, (name, ends)| d.add_filter(name, ends));
                (None, Some(all.pick_files()))
            }
        };
        let wait = move || {
            let one = one.and_then(pollster::block_on).map(|f| vec![f]);
            let many = many.and_then(pollster::block_on);
            let files = one.or(many).unwrap_or_default();
            let files: Vec<PathBuf> = files.iter().map(|f| f.path().to_path_buf()).collect();
            if let Some(folder) = files.first().filter(|f| f.is_file()).and_then(|f| f.parent()) {
                *lock(&last) = Some(folder.into());
            }
            answer(files);
        };
        let _ = std::thread::Builder::new().name("choose".into()).spawn(wait);
    })
}
