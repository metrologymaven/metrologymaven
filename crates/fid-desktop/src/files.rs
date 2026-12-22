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
    handle: String,
    /// The format, as `import.list_formats@1` calls it; none when nothing knows the file.
    kind: Option<String>,
    bytes: Option<u64>,
    changed: String,
    /// The command that brings it in; none when this version has none.
    command: Option<CommandId>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Files {
    folders: Vec<String>,
    folder: Option<usize>,
    files: Vec<File>,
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

/// The files of an answer, in its order. A row without a name or a handle is left out.
fn read(answer: &CValue, known: impl Fn(&CommandId) -> bool) -> Option<Vec<File>> {
    let CValue::Obj(o) = answer else { return None };
    let Some(CValue::Arr(rows)) = o.get("files") else { return None };
    let file = |row: &CValue| {
        let kind = string(row, "kind");
        let bytes = match row {
            CValue::Obj(o) => match o.get("size") {
                Some(CValue::Num(n)) if *n >= 0. => Some(*n as u64),
                Some(CValue::Str(n)) => n.parse().ok(),
                _ => None,
            },
            _ => None,
        };
        Some(File {
            name: string(row, "name")?,
            handle: string(row, "handle").filter(|h| h.starts_with("root:"))?,
            command: kind.as_deref().and_then(command_for).filter(|c| known(c)),
            kind,
            bytes,
            changed: string(row, "modified").unwrap_or_default(),
        })
    };
    Some(rows.iter().filter_map(file).collect())
}

pub(crate) fn panel(files: Arc<Mutex<Files>>) -> Result<PanelDecl, DesktopError> {
    let id = |id: &str| MessageId::parse(&format!("desktop.files.{id}"));
    let (title, choose) = (id("title")?, id("choose")?);
    let (empty, next, back, close) = (id("empty")?, id("next")?, id("back")?, id("close")?);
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
            if files.folder.is_some() && files.files.is_empty() && files.problem.is_none() {
                ui.text("empty", empty.clone(), ink, ground);
            }
            for (i, file) in files.files.iter().enumerate().skip(files.first).take(PAGE) {
                let size = names::say(ui.ui_text(), size_words(file.bytes), &size_args(file.bytes));
                let day = file.changed.get(..10).unwrap_or_default();
                let args = Args::new().with_text("name", &file.name).with_text("size", size).with_text("day", day);
                match (&file.command, &file.kind) {
                    (Some(_), _) => {
                        let line = say(ui, "file", &args);
                        ui.button(&format!("file_{i}"), line, None, "enabled");
                    }
                    // What cannot be read is in the list, so that nobody looks for it in vain.
                    (None, kind) => {
                        let id = if kind.is_some() { "file_not_read" } else { "file_unknown" };
                        let line = say(ui, id, &args.with_text("kind", kind.as_deref().unwrap_or_default()));
                        ui.text(&format!("file_{i}"), line, soft, ground);
                    }
                }
            }
            if files.first > 0 {
                ui.button("back", back.clone(), None, "enabled");
            }
            if files.first + PAGE < files.files.len() {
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
        let Some(name) = lock(&self.files).folders.get(at).cloned() else { return };
        let handle = format!("root:{name}");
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
        let (files, problem) = match read {
            Ok(files) => (files, None),
            Err(why) => {
                let args = Args::new().with_text("folder", &name).with_text("why", why);
                (Vec::new(), Some(names::say(self.words(), "desktop.files.cannot_list", &args)))
            }
        };
        let mut shown = lock(&self.files);
        (shown.folder, shown.files, shown.first, shown.problem) = (Some(at), files, 0, problem);
    }

    pub(crate) fn press_files(&mut self, widget: &str) {
        let number = |prefix: &str| widget.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok());
        if let Some(at) = number("folder_") {
            self.show_folder(at);
        } else if let Some(at) = number("file_") {
            let file = lock(&self.files).files.get(at).cloned();
            if let Some((command, handle)) = file.and_then(|f| Some((f.command?, f.handle))) {
                // The form runs at once when the file is all that it needs, and otherwise asks for the rest.
                self.open_form(&command, &BTreeMap::from([("source".to_string(), CValue::Str(handle))]));
                self.key(crate::input::Key::Enter, Default::default());
            }
        } else if widget == "next" {
            lock(&self.files).first += PAGE;
        } else if widget == "back" {
            let mut files = lock(&self.files);
            files.first = files.first.saturating_sub(PAGE);
        } else if widget == "close" {
            self.close_dialog();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_read_as_they_come_and_an_odd_one_is_left_out() {
        let answer = br#"{"files":[
            {"name":"scan2.3mf","handle":"root:in/scan2.3mf","kind":"mesh-3mf","size":2048,"modified":"2026-12-22T10:00:00Z"},
            {"name":"scan10.stl","handle":"root:in/scan10.stl","kind":"mesh-stl","size":"12"},
            {"name":"notes.txt","handle":"root:in/notes.txt","kind":null},
            {"name":"out","handle":"/etc/passwd","kind":"mesh-3mf"},
            {"handle":"root:in/unnamed"}]}"#;
        let files = read(&fid_canon::parse(answer).unwrap(), |c| c.as_str() == "import.mesh_3mf@1").unwrap();
        let seen: Vec<_> = files.iter().map(|f| (f.name.as_str(), f.bytes, f.command.is_some())).collect();
        assert_eq!(
            seen,
            [("scan2.3mf", Some(2048), true), ("scan10.stl", Some(12), false), ("notes.txt", None, false)]
        );
        assert!(read(&CValue::Null, |_| true).is_none());
    }
}
