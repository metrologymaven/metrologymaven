//! Choosing a file to import (VIZ.SHELL.DOCK.WINDOW): a folder that was approved for imports, by its
//! approved name, and then a file from the list that `import.list_files@1` gives. The window sees
//! handles and never a path, and it reads no folder itself.
use crate::session::{lock, Session};
use crate::{names, DesktopError};
use fid_canon::CValue;
use fid_shell::{Args, DockArea, MessageId, PanelDecl, PanelId, UiNumber, UiStyleToken, UntrustedText};
use fid_surface::Outcome;
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const FILES_PANEL_ID: &str = "viz.files";
/// The files on show at once.
const PAGE: usize = 8;

/// Lists the files of a folder, given as its handle: the result of `import.list_files@1`.
pub type Lister = Box<dyn FnMut(&str) -> Result<CValue, String> + Send>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct File {
    name: String,
    /// None for a file that nothing here can read.
    handle: Option<String>,
    /// The formats that a file of this kind can have, as `import.list_formats@1` calls them.
    kinds: Vec<String>,
    /// Why it cannot be read, as a sentence.
    reason: Option<String>,
    bytes: Option<u64>,
    changed: String,
    /// The commands that bring it in, each for one of its formats, as far as this version has them.
    commands: Vec<(String, CommandId)>,
}

/// A folder below the one on show.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Below {
    name: String,
    /// What the command takes to list it; none with a reason.
    folder: Option<String>,
    reason: Option<String>,
}

/// An answer of the command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Listing {
    files: Vec<File>,
    below: Vec<Below>,
    /// Sentences to show: that the folder is empty, or that there are more files.
    notes: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Files {
    folders: Vec<String>,
    /// The folder on show, with those below the approved one that lead to it.
    folder: Option<usize>,
    path: Vec<String>,
    listing: Listing,
    /// A file whose format only the person knows.
    asking: Option<usize>,
    first: usize,
    problem: Option<String>,
}

impl Files {
    pub fn of(folders: Vec<String>) -> Self {
        Self { folders, ..Self::default() }
    }
}

fn string(v: &CValue, key: &str) -> Option<String> {
    match v {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// The command that imports a format: they have the same name.
fn command_for(kind: &str) -> Option<CommandId> {
    CommandId::parse(&format!("import.{}@1", kind.replace('-', "_"))).ok()
}

/// The files and folders of an answer, in its order. What it says beyond that is not needed here.
fn read(answer: &CValue, known: impl Fn(&CommandId) -> bool) -> Option<Listing> {
    let CValue::Obj(o) = answer else { return None };
    let list = |key: &str| match o.get(key) {
        Some(CValue::Arr(rows)) => Some(rows.as_slice()),
        _ => None,
    };
    let handle = |row: &CValue, key: &str| string(row, key).filter(|h| h.starts_with("root:"));
    let file = |row: &CValue| {
        let member = |key: &str| match row {
            CValue::Obj(o) => o.get(key),
            _ => None,
        };
        let bytes = match member("size") {
            Some(CValue::Num(n)) if *n >= 0. => Some(*n as u64),
            Some(CValue::Str(n)) => n.parse().ok(),
            _ => None,
        };
        let mut kinds: Vec<String> = string(row, "kind").filter(|k| k != "not_readable").into_iter().collect();
        if let Some(CValue::Arr(others)) = member("other_kinds") {
            kinds.extend(others.iter().filter_map(|k| if let CValue::Str(k) = k { Some(k.clone()) } else { None }));
        }
        let handle = handle(row, "handle");
        let command = |k: &String| Some((k.clone(), command_for(k).filter(|c| known(c))?));
        Some(File {
            name: string(row, "name")?,
            commands: if handle.is_some() { kinds.iter().filter_map(command).collect() } else { Vec::new() },
            handle,
            kinds,
            reason: string(row, "reason"),
            bytes,
            changed: string(row, "modified").unwrap_or_default(),
        })
    };
    let below = |row: &CValue| {
        Some(Below { name: string(row, "name")?, folder: handle(row, "folder"), reason: string(row, "reason") })
    };
    let note = |n: &CValue| if let CValue::Str(n) = n { Some(n.clone()) } else { None };
    Some(Listing {
        files: list("files")?.iter().filter_map(file).collect(),
        below: list("folders").unwrap_or_default().iter().filter_map(below).collect(),
        notes: list("notes").unwrap_or_default().iter().filter_map(note).collect(),
    })
}

/// What a format holds, in words: a name such as `cloud-ascii` tells a person nothing.
fn holds(kind: &str) -> &'static str {
    match kind.split('-').next().unwrap_or_default() {
        "cloud" => "desktop.files.holds_points",
        "mesh" => "desktop.files.holds_surface",
        "cad" | "step" | "iges" => "desktop.files.holds_cad",
        "results" | "qif" => "desktop.files.holds_values",
        _ => "desktop.files.holds_other",
    }
}

pub(crate) fn panel(files: Arc<Mutex<Files>>) -> Result<PanelDecl, DesktopError> {
    let id = |id: &str| MessageId::parse(&format!("desktop.files.{id}"));
    let (title, choose) = (id("title")?, id("choose")?);
    let (empty, next, back, close) = (id("empty")?, id("next")?, id("back")?, id("close")?);
    let (up, not_now) = (id("up")?, id("not_now")?);
    Ok(PanelDecl {
        id: PanelId::parse(FILES_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title,
        default_area: DockArea::Top,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            let files = lock(&files);
            let (ink, soft, ground) =
                (UiStyleToken::TextPrimary, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            let say = |ui: &fid_shell::PanelUi, id: &str, args: &Args| {
                UntrustedText::from_content(names::say(ui.ui_text(), &format!("desktop.files.{id}"), args))
            };
            ui.heading("choose", choose.clone(), None);
            if let Some(problem) = &files.problem {
                ui.text("problem", UntrustedText::from_content(problem), UiStyleToken::StatusNonconforms, ground);
            }
            if files.folders.is_empty() {
                let line = say(ui, "no_folder", &Args::new());
                ui.text("no_folder", line, ink, ground);
            }
            for (i, folder) in files.folders.iter().enumerate() {
                let id = if files.folder == Some(i) { "folder_chosen" } else { "folder" };
                let line = say(ui, id, &Args::new().with_text("folder", folder));
                ui.button(&format!("folder_{i}"), line, None, "enabled");
            }
            if let Some(file) = files.asking.and_then(|i| files.listing.files.get(i)) {
                // Nothing is chosen beforehand: a table of results that is read as points would be wrong
                // without a word.
                let line = say(ui, "which", &Args::new().with_text("name", &file.name));
                ui.text("which", line, ink, ground);
                for (k, (kind, _)) in file.commands.iter().enumerate() {
                    let words = names::say(ui.ui_text(), holds(kind), &Args::new().with_text("kind", kind));
                    ui.button(&format!("as_{k}"), UntrustedText::from_content(words), None, "enabled");
                }
                ui.button("not_now", not_now.clone(), None, "enabled");
                return;
            }
            let listing = &files.listing;
            if files.folder.is_some() && listing.files.is_empty() && files.problem.is_none() && listing.notes.is_empty()
            {
                ui.text("empty", empty.clone(), ink, ground);
            }
            for (i, note) in listing.notes.iter().enumerate() {
                ui.text(&format!("note_{i}"), UntrustedText::from_content(note), ink, ground);
            }
            if !files.path.is_empty() {
                ui.button("up", up.clone(), None, "enabled");
            }
            // Folders and files are one list for the pages.
            let folders = listing.below.len();
            let page = files.first..files.first + PAGE;
            for (i, below) in listing.below.iter().enumerate().filter(|(i, _)| page.contains(i)) {
                let args = Args::new().with_text("folder", &below.name);
                if below.folder.is_some() {
                    let line = say(ui, "below", &args);
                    ui.button(&format!("below_{i}"), line, None, "enabled");
                } else {
                    let reason = below.reason.as_deref().unwrap_or_default();
                    let line = say(ui, "below_closed", &args.with_text("reason", reason));
                    ui.text(&format!("below_{i}"), line, soft, ground);
                }
            }
            for (i, file) in listing.files.iter().enumerate().filter(|(i, _)| page.contains(&(i + folders))) {
                let size = names::say(ui.ui_text(), size_words(file.bytes), &size_args(file.bytes));
                let day = file.changed.get(..10).unwrap_or_default();
                let args = Args::new().with_text("name", &file.name).with_text("size", size).with_text("day", day);
                if !file.commands.is_empty() {
                    let line = say(ui, "file", &args);
                    ui.button(&format!("file_{i}"), line, None, "enabled");
                    continue;
                }
                // What cannot be read is in the list, so that nobody looks for it in vain.
                let line = match (&file.reason, file.kinds.first()) {
                    (Some(reason), _) => say(ui, "file_closed", &args.with_text("reason", reason)),
                    (None, Some(kind)) => say(ui, "file_not_read", &args.with_text("kind", kind)),
                    (None, None) => say(ui, "file_unknown", &args),
                };
                ui.text(&format!("file_{i}"), line, soft, ground);
            }
            if files.first > 0 {
                ui.button("back", back.clone(), None, "enabled");
            }
            if files.first + PAGE < listing.files.len() + folders {
                ui.button("next", next.clone(), None, "enabled");
            }
            ui.button("close", close.clone(), None, "enabled");
        }),
    })
}

fn size_words(bytes: Option<u64>) -> &'static str {
    match bytes {
        None => "desktop.files.size_unknown",
        Some(..1000) => "desktop.files.size_bytes",
        Some(1000..1_000_000) => "desktop.files.size_kb",
        Some(_) => "desktop.files.size_mb",
    }
}
/// Whole kilobytes or megabytes, rounded up so that no file has none.
fn size_args(bytes: Option<u64>) -> Args {
    let bytes = bytes.unwrap_or_default();
    let shown = match bytes {
        ..1000 => bytes,
        1000..1_000_000 => bytes.div_ceil(1000),
        _ => bytes.div_ceil(1_000_000),
    };
    Args::new().with_ui_number("size", UiNumber::Count(i64::try_from(shown).unwrap_or(i64::MAX)))
}

impl Session {
    /// Lists files another way than through the registry command, for tests.
    pub fn set_file_lister(&mut self, lister: Lister) {
        self.lister = Some(lister);
    }

    /// Shows the files that can be imported. A version without the command that lists them goes on to
    /// the search for the import commands, whose forms take a handle.
    pub fn open_files(&mut self) {
        if self.is_busy() {
            return;
        }
        let listed = CommandId::parse("import.list_files@1").is_ok_and(|c| self.dialogs.knows(&c));
        if self.lister.is_none() && !listed {
            self.open_palette();
            for c in "import".chars() {
                self.key(crate::input::Key::Char(c), Default::default());
            }
            return;
        }
        self.close_dialog();
        let only = {
            let mut files = lock(&self.files);
            *files = Files { folders: std::mem::take(&mut files.folders), ..Files::default() };
            files.folders.len() == 1
        };
        // With one folder there is nothing to choose.
        if only {
            self.show_folder(0);
        }
        self.show_dialog(FILES_PANEL_ID);
    }

    fn show_folder(&mut self, at: usize) {
        let mut files = lock(&self.files);
        (files.folder, files.path) = (Some(at), Vec::new());
        drop(files);
        self.list_folder();
    }

    /// Lists the folder on show.
    fn list_folder(&mut self) {
        let (name, handle) = {
            let files = lock(&self.files);
            let Some(name) = files.folder.and_then(|at| files.folders.get(at)).cloned() else { return };
            let handle = files.path.last().cloned().unwrap_or_else(|| format!("root:{name}"));
            (name, handle)
        };
        let answer = match self.lister.as_mut() {
            Some(lister) => lister(&handle),
            None => {
                let args = BTreeMap::from([("folder".to_string(), CValue::Str(handle))]);
                match self.ask("import.list_files@1", args) {
                    Ok(r) if matches!(r.outcome, Outcome::Computed) => Ok(r.result.unwrap_or(CValue::Null)),
                    Ok(r) => Err(r.error.map(|e| e.message).unwrap_or_default()),
                    Err(e) => Err(e.to_string()),
                }
            }
        };
        let read = answer.and_then(|a| {
            let known = |c: &CommandId| self.dialogs.knows(c);
            read(&a, known).ok_or_else(|| "the answer has no list of files".to_string())
        });
        let (listing, problem) = match read {
            Ok(listing) => (listing, None),
            Err(why) => {
                let args = Args::new().with_text("folder", &name).with_text("why", why);
                (Listing::default(), Some(names::say(self.words(), "desktop.files.cannot_list", &args)))
            }
        };
        let mut shown = lock(&self.files);
        (shown.listing, shown.first, shown.problem, shown.asking) = (listing, 0, problem, None);
    }

    pub(crate) fn press_files(&mut self, widget: &str) {
        let number = |prefix: &str| widget.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok());
        if let Some(at) = number("folder_") {
            self.show_folder(at);
        } else if let Some(at) = number("below_") {
            let below = lock(&self.files).listing.below.get(at).and_then(|b| b.folder.clone());
            if let Some(below) = below {
                lock(&self.files).path.push(below);
                self.list_folder();
            }
        } else if widget == "up" {
            lock(&self.files).path.pop();
            self.list_folder();
        } else if let Some(at) = number("file_") {
            let ways = lock(&self.files).listing.files.get(at).map_or(0, |f| f.kinds.len().min(f.commands.len() + 1));
            match ways {
                0 => {}
                1 => self.import_file(at, 0),
                _ => lock(&self.files).asking = Some(at),
            }
        } else if let Some(way) = number("as_") {
            let asking = lock(&self.files).asking;
            if let Some(at) = asking {
                self.import_file(at, way);
            }
        } else if widget == "not_now" {
            lock(&self.files).asking = None;
        } else if widget == "next" {
            lock(&self.files).first += PAGE;
        } else if widget == "back" {
            let mut files = lock(&self.files);
            files.first = files.first.saturating_sub(PAGE);
        } else if widget == "close" {
            self.close_dialog();
        }
    }

    fn import_file(&mut self, at: usize, way: usize) {
        let chosen = {
            let files = lock(&self.files);
            let file = files.listing.files.get(at);
            file.and_then(|f| Some((f.commands.get(way)?.1.clone(), f.handle.clone()?)))
        };
        let Some((command, handle)) = chosen else { return };
        // The form runs at once when the file is all that it needs, and otherwise asks for the rest.
        self.open_form(&command, &BTreeMap::from([("source".to_string(), CValue::Str(handle))]));
        self.key(crate::input::Key::Enter, Default::default());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_as_it_comes() {
        let answer = br#"{"files":[
            {"name":"scan2.3mf","handle":"root:in/scan2.3mf","kind":"mesh-3mf","size":"2048","modified":"2026-12-22T10:00:00Z"},
            {"name":"part.csv","handle":"root:in/part.csv","kind":"cloud-ascii","other_kinds":["results-csv","qif-json"]},
            {"name":"notes.txt","kind":"not_readable","reason":"Nothing here reads text files."},
            {"name":"out","handle":"/etc/passwd","kind":"mesh-3mf"},
            {"handle":"root:in/unnamed"}],
            "folders":[{"name":"today","folder":"root:in/today"},{"name":"away","reason":"It leads out of the folder."}],
            "notes":["There are more files."],"complete":false,"kinds_from":"extension","files_total":5}"#;
        let known = |c: &CommandId| c.as_str() != "import.cloud_ascii@1";
        let list = read(&fid_canon::parse(answer).unwrap(), known).unwrap();
        let seen: Vec<_> = list.files.iter().map(|f| (f.name.as_str(), f.bytes, f.commands.len())).collect();
        // A path is no handle, so what has one cannot be chosen.
        let expected = [("scan2.3mf", Some(2048), 1), ("part.csv", None, 2), ("notes.txt", None, 0), ("out", None, 0)];
        assert_eq!(seen, expected);
        assert_eq!(list.files[1].kinds.len(), 3);
        assert_eq!(list.below.iter().map(|b| b.folder.is_some()).collect::<Vec<_>>(), [true, false]);
        assert_eq!(list.notes, ["There are more files."]);
        assert!(read(&CValue::Null, |_| true).is_none());
    }
}
