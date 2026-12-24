//! Choosing a file to import (VIZ.SHELL.DOCK.WINDOW): a folder that was approved for imports, by its
//! approved name, and then a file from the list that `import.list_files@1` gives. The window sees
//! handles and never a path, and it reads no folder itself.
use crate::chooser::{Choose, Chosen as FromDialog, Wanted};
use crate::findings::whole;
use crate::session::{lock, Replaced, Session};
use crate::{names, DesktopError};
use fid_canon::CValue;
use fid_shell::{Args, DockArea, MessageId, PanelDecl, PanelId, UiNumber, UiStyleToken, UntrustedText};
use fid_surface::Outcome;
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
impl File {
    /// What it may hold, in words, with the number of the command that imports it as that; none where
    /// this version has none. Formats that read alike are told apart by their name.
    fn ways(&self, words: impl Fn(&str, &Args) -> String) -> Vec<(String, Option<usize>)> {
        let what = |kind: &str| words(holds(kind), &Args::new().with_text("kind", kind));
        let all: Vec<_> = self.kinds.iter().map(|kind| what(kind)).collect();
        let named = |(kind, what): (&String, &String)| {
            let alike = all.iter().filter(|w| *w == what).count() > 1;
            let args = Args::new().with_text("what", what).with_text("kind", kind);
            let line = if alike { words("desktop.files.holds_with_format", &args) } else { what.clone() };
            (line, self.commands.iter().position(|(k, _)| k == kind))
        };
        self.kinds.iter().zip(&all).map(named).collect()
    }
}

/// A folder below the one on show.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Below {
    name: String,
    /// What the command takes to list it; none with a reason.
    folder: Option<String>,
    reason: Option<String>,
}

/// A folder that was opened: its name and its handle.
type Step = (String, String);

/// An answer of the command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Listing {
    files: Vec<File>,
    below: Vec<Below>,
    /// Sentences to show: that the folder is empty, or that there are more files.
    notes: Vec<String>,
    /// The answer is not the whole folder.
    cut: bool,
    /// Rows without a name, which cannot be shown.
    unnamed: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Files {
    folders: Vec<String>,
    /// The folder on show, with those below the approved one that lead to it.
    folder: Option<usize>,
    path: Vec<Step>,
    listing: Listing,
    /// A file whose format only the person knows.
    asking: Option<usize>,
    first: usize,
    problem: Option<String>,
    /// Whether the system has a dialog to choose files with.
    pub chooses: bool,
    /// The ends of the names of files that can be read, in a line.
    pub reads: String,
    /// Files that were chosen and are still to be brought in, as their handles.
    waiting: VecDeque<String>,
    /// What the command said about it, for whoever helps, and whether that is on show.
    support: Option<String>,
    support_open: bool,
}

impl Files {
    pub fn of(folders: Vec<String>) -> Self {
        Self { folders, ..Self::default() }
    }
    /// How a file is named in a form, with the folders that were approved for imports.
    pub fn hint(&self) -> Option<String> {
        let first = self.folders.first()?;
        let all = self.folders.join(", ");
        Some(format!("A file in an approved folder, for example root:{first}/scan.3mf. Approved folders: {all}"))
    }
    /// The folder on show, in words: the approved name and the folders that were opened in it.
    fn place(&self) -> Option<String> {
        let approved = self.folders.get(self.folder?)?;
        let names = std::iter::once(approved.as_str()).chain(self.path.iter().map(|(name, _)| name.as_str()));
        Some(names.collect::<Vec<_>>().join(" / "))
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

/// Ends of names that say nothing about what is in the file.
const MANY: &[&str] = &[".csv", ".tsv", ".txt", ".dat", ".asc", ".json", ".xml"];

/// The formats of files by the ends of their names, where this version does not tell them itself.
const ENDS: &[(&str, &[&str])] = &[
    ("mesh-3mf", &["3mf"]),
    ("mesh-stl", &["stl"]),
    ("mesh-ply", &["ply"]),
    ("mesh-obj", &["obj"]),
    ("cad-step", &["stp", "step", "p21"]),
    ("results-csv", &["csv"]),
    ("results-aqdef", &["dfq"]),
    ("qif-json", &["json"]),
];
/// Takes any file and finds out by itself what it is.
const ANY_FILE_CMD: &str = "import.file@1";

/// The command that imports a format: they have the same name.
fn command_for(kind: &str) -> Option<CommandId> {
    CommandId::parse(&format!("import.{}@1", kind.replace('-', "_"))).ok()
}

/// The files and folders of an answer, in its order.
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
        // A format that cannot be read is one more that the file can have, so the person is asked.
        let odd = matches!(member("kind"), Some(k) if !matches!(k, CValue::Str(_) | CValue::Null))
            || match member("other_kinds") {
                None | Some(CValue::Null) => false,
                Some(CValue::Arr(others)) => others.iter().any(|k| !matches!(k, CValue::Str(_))),
                Some(_) => true,
            }
            || (matches!(member("kind"), None | Some(CValue::Null)) && !kinds.is_empty());
        let name = string(row, "name")?;
        // The end of this name does not tell, and the answer does not say that it knows: a table of
        // results that is read as points would be wrong without a word.
        let unsaid = !kinds.is_empty()
            && matches!(member("other_kinds"), None | Some(CValue::Null))
            && MANY.iter().any(|end| name.to_lowercase().ends_with(end));
        if odd || unsaid {
            kinds.push("?".into());
        }
        let mut before = BTreeSet::new();
        kinds.retain(|k| before.insert(k.clone()));
        let handle = handle(row, "handle");
        let command = |k: &String| Some((k.clone(), command_for(k).filter(|c| known(c))?));
        Some(File {
            name,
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
    let (rows, folders) = (list("files")?, list("folders").unwrap_or_default());
    let files: Vec<_> = rows.iter().filter_map(file).collect();
    let below: Vec<_> = folders.iter().filter_map(below).collect();
    let notes: Vec<_> = list("notes").unwrap_or_default().iter().filter_map(note).collect();
    let unnamed = (rows.len() + folders.len()).saturating_sub(files.len() + below.len());
    // A total that cannot be read may be a larger one.
    let short = |key: &str, rows: usize| match o.get(key) {
        None => false,
        // Whoever sent `null` did not know.
        Some(CValue::Null) => true,
        total => whole(total).is_none_or(|n| usize::try_from(n).is_ok_and(|n| n > rows)),
    };
    let cut = !matches!(o.get("complete"), None | Some(CValue::Bool(true)))
        || short("files_total", rows.len())
        || short("folders_total", folders.len());
    Some(Listing { files, below, notes, cut, unnamed })
}

/// What a format holds, in words: a name such as `cloud-ascii` tells a person nothing.
fn holds(kind: &str) -> &'static str {
    match kind.split('-').next().unwrap_or_default() {
        "cloud" => "desktop.files.holds_points",
        "mesh" => "desktop.files.holds_surface",
        "cad" | "step" | "iges" => "desktop.files.holds_cad",
        "?" => "desktop.files.holds_unknown",
        "results" | "qif" => "desktop.files.holds_values",
        _ => "desktop.files.holds_other",
    }
}

pub(crate) fn panel(files: Arc<Mutex<Files>>) -> Result<PanelDecl, DesktopError> {
    let id = |id: &str| MessageId::parse(&format!("desktop.files.{id}"));
    let (title, choose) = (id("title")?, id("choose")?);
    let (empty, next, back, close) = (id("empty")?, id("next")?, id("back")?, id("close")?);
    let (up, not_now, dialog) = (id("up")?, id("not_now")?, id("dialog")?);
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
            if let Some(support) = &files.support {
                let id = if files.support_open { "support_hide" } else { "support_show" };
                let label = say(ui, id, &Args::new());
                ui.button("support", label, None, "enabled");
                if files.support_open {
                    ui.text("support_text", UntrustedText::from_content(support), soft, ground);
                }
            }
            if !files.reads.is_empty() {
                let line = say(ui, "reads", &Args::new().with_text("ends", &files.reads));
                ui.text("reads", line, soft, ground);
            }
            if files.chooses {
                ui.button("dialog", dialog.clone(), None, "enabled");
            }
            if files.folders.is_empty() {
                let line = say(ui, "no_folder", &Args::new());
                ui.text("no_folder", line, ink, ground);
            }
            let place = files.place().unwrap_or_default();
            for (i, folder) in files.folders.iter().enumerate() {
                let (id, folder) = if files.folder == Some(i) { ("folder_chosen", &place) } else { ("folder", folder) };
                let line = say(ui, id, &Args::new().with_text("folder", folder));
                ui.button(&format!("folder_{i}"), line, None, "enabled");
            }
            if let Some(file) = files.asking.and_then(|i| files.listing.files.get(i)) {
                // Nothing is chosen beforehand: a table of results that is read as points would be wrong
                // without a word.
                let line = say(ui, "which", &Args::new().with_text("name", &file.name).with_text("folder", &place));
                ui.text("which", line, ink, ground);
                for (k, (what, way)) in file.ways(|id, args| names::say(ui.ui_text(), id, args)).into_iter().enumerate()
                {
                    match way {
                        Some(way) => {
                            ui.button(&format!("as_{way}"), UntrustedText::from_content(what), None, "enabled");
                        }
                        // Without this line the answers on show would look like all that there are.
                        None => {
                            let line = say(ui, "holds_not_read", &Args::new().with_text("what", what));
                            ui.text(&format!("not_as_{k}"), line, soft, ground);
                        }
                    }
                }
                ui.button("not_now", not_now.clone(), None, "enabled");
                return;
            }
            let listing = &files.listing;
            if files.folder.is_some()
                && listing.files.is_empty()
                && files.problem.is_none()
                && listing.notes.is_empty()
                && listing.below.is_empty()
                && !listing.cut
                && listing.unnamed == 0
            {
                ui.text("empty", empty.clone(), ink, ground);
            }
            for (i, note) in listing.notes.iter().enumerate() {
                ui.text(&format!("note_{i}"), UntrustedText::from_content(note), ink, ground);
            }
            if listing.cut {
                let line = say(ui, "not_all", &Args::new());
                ui.text("not_all", line, ink, ground);
            }
            if listing.unnamed > 0 {
                let n = UiNumber::Count(i64::try_from(listing.unnamed).unwrap_or(i64::MAX));
                let line = say(ui, "unnamed", &Args::new().with_ui_number("count", n));
                ui.text("unnamed", line, ink, ground);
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
                    let line = match &below.reason {
                        Some(reason) => say(ui, "below_closed", &args.with_text("reason", reason)),
                        None => say(ui, "below_no_reason", &args),
                    };
                    ui.text(&format!("below_{i}"), line, soft, ground);
                }
            }
            for (i, file) in listing.files.iter().enumerate().filter(|(i, _)| page.contains(&(i + folders))) {
                let size = names::say(ui.ui_text(), size_words(file.bytes), &size_args(file.bytes));
                let day = file.changed.get(..10).unwrap_or_default();
                let args = Args::new().with_text("name", &file.name).with_text("size", size).with_text("day", day);
                if !file.commands.is_empty() {
                    let id = if day.is_empty() { "file_undated" } else { "file" };
                    let line = say(ui, id, &args);
                    let line = match &file.reason {
                        Some(reason) => {
                            let args = Args::new().with_text("file", line.as_str()).with_text("reason", reason);
                            say(ui, "file_with_note", &args)
                        }
                        None => line,
                    };
                    ui.button(&format!("file_{i}"), line, None, "enabled");
                    continue;
                }
                // What cannot be read is in the list, so that nobody looks for it in vain.
                let line = match (&file.reason, file.kinds.first()) {
                    (Some(reason), _) => say(ui, "file_closed", &args.with_text("reason", reason)),
                    (None, Some(kind)) if kind == "?" => say(ui, "file_unknown", &args),
                    (None, Some(_)) if file.handle.is_none() => say(ui, "file_no_handle", &args),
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
        self.start_lists_files();
    }

    /// Shows the files that can be imported. A version without the command that lists them goes on to
    /// the search for the import commands, whose forms take a handle.
    pub fn open_files(&mut self) {
        if self.must_wait() {
            return;
        }
        if !self.lists_files() {
            return if self.chooser.is_some() { self.choose_files() } else { self.search_imports() };
        }
        self.close_dialog();
        let reads = self.reads();
        let only = {
            let mut files = lock(&self.files);
            let chooses = self.chooser.is_some();
            *files = Files { folders: std::mem::take(&mut files.folders), chooses, reads, ..Files::default() };
            files.folders.len() == 1
        };
        // With one folder there is nothing to choose.
        if only {
            self.show_folder(0);
        }
        self.show_dialog(FILES_PANEL_ID);
    }

    /// Leads to the import commands, whose forms take a handle.
    fn search_imports(&mut self) {
        self.open_palette();
        for c in "import".chars() {
            self.key(crate::input::Key::Char(c), Default::default());
        }
    }

    /// The formats that this version reads, with the ends of their files' names.
    fn readable(&mut self) -> Vec<(String, Vec<String>)> {
        let formats = self.formats();
        let known = |id: &str| CommandId::parse(id).is_ok_and(|c| self.dialogs.knows(&c));
        let reads = |kind: &str| known(ANY_FILE_CMD) || command_for(kind).is_some_and(|c| self.dialogs.knows(&c));
        formats.into_iter().filter(|(kind, _)| reads(kind)).collect()
    }
    /// The ends of the names of files that this version reads, in a line.
    fn reads(&mut self) -> String {
        let ends: BTreeSet<String> = self.readable().into_iter().flat_map(|(_, ends)| ends).collect();
        ends.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ")
    }

    /// Opens the dialog of the system for files.
    fn choose_files(&mut self) {
        let mut kinds: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (kind, ends) in self.readable() {
            let what = names::say(self.words(), holds(&kind), &Args::new().with_text("kind", &kind));
            kinds.entry(what).or_default().extend(ends);
        }
        let all: BTreeSet<String> = kinds.values().flatten().cloned().collect();
        let first = (names::say(self.words(), "desktop.files.all_kinds", &Args::new()), all.into_iter().collect());
        let rest = kinds.into_iter().map(|(what, ends)| (what, ends.into_iter().collect()));
        self.close_dialog();
        let kinds = std::iter::once(first).chain(rest).collect();
        let reads = Args::new().with_text("ends", self.reads());
        let title = names::say(self.words(), "desktop.files.dialog_title", &reads);
        let all = names::say(self.words(), "desktop.files.any_file", &Args::new());
        self.choose(Choose::Files(Wanted { title, all, kinds }));
    }

    /// The formats of this version with the ends of their files' names.
    fn formats(&mut self) -> Vec<(String, Vec<String>)> {
        let asks = CommandId::parse("import.list_formats@1").is_ok_and(|c| self.dialogs.knows(&c));
        let reply = if asks { self.ask("import.list_formats@1", BTreeMap::new()).ok() } else { None };
        let rows = reply.and_then(|r| if let CValue::Obj(mut o) = r.result? { o.remove("formats") } else { None });
        let Some(CValue::Arr(rows)) = rows else {
            return ENDS
                .iter()
                .map(|(k, ends)| (k.to_string(), ends.iter().map(|e| e.to_string()).collect()))
                .collect();
        };
        let row = |r: &CValue| {
            let CValue::Obj(o) = r else { return None };
            let CValue::Arr(ends) = o.get("extensions")? else { return None };
            let ends = ends.iter().filter_map(|e| if let CValue::Str(e) = e { Some(e.clone()) } else { None });
            Some((string(r, "id")?, ends.collect()))
        };
        rows.iter().filter_map(row).collect()
    }

    /// Goes on with what the dialog of the system has given. Returns whether there was an answer.
    pub(crate) fn take_files(&mut self) -> bool {
        if self.is_start() {
            return false;
        }
        let found = match self.take_answer() {
            None => return false,
            Some((_, FromDialog::Nothing)) => return true,
            Some((_, FromDialog::NoDialog)) => {
                self.search_imports();
                return true;
            }
            Some((_, FromDialog::These(found))) => found,
        };
        let (mut handles, mut elsewhere) = (VecDeque::new(), Vec::new());
        for one in found {
            match one.handle {
                Some(handle) => handles.push_back(handle),
                None => elsewhere.push(one.name),
            }
        }
        if !elsewhere.is_empty() {
            let places = lock(&self.files).folders.join(", ");
            let id = if places.is_empty() { "desktop.files.not_approved" } else { "desktop.files.elsewhere" };
            let args = Args::new().with_text("name", elsewhere.join(", ")).with_text("places", places);
            let said = names::say(self.words(), id, &args);
            self.say(&said);
            self.remark("import", &said);
        }
        lock(&self.files).waiting = handles;
        self.import_next();
        true
    }

    /// Brings in the next of the files that were chosen.
    pub(crate) fn import_next(&mut self) {
        let Some(handle) = lock(&self.files).waiting.pop_front() else { return };
        let knows = |c: &CommandId| self.dialogs.knows(c);
        let end = handle.rsplit('.').next().unwrap_or_default().to_lowercase();
        let by_end = ENDS.iter().find(|(_, ends)| ends.contains(&end.as_str()));
        let by_end = by_end.and_then(|(kind, _)| command_for(kind)).filter(knows);
        // A table of results needs more than its file, which its own form asks for.
        let own = by_end.clone().filter(|c| c.name().starts_with("import.results"));
        let any = CommandId::parse(ANY_FILE_CMD).ok().filter(knows);
        // A file whose ending no format has would only end in the refusal of its form, and keep back the others.
        let any = any.filter(|_| self.readable().iter().any(|(_, ends)| ends.contains(&end)));
        let Some(command) = own.or(any).or(by_end) else {
            let name = handle.rsplit('/').next().unwrap_or_default();
            let args = Args::new().with_text("name", name).with_text("ends", self.reads());
            let said = names::say(self.words(), "desktop.files.no_reader", &args);
            self.say(&said);
            self.remark("import", &said);
            // The others can still be read.
            return self.import_next();
        };
        self.import_with(&command, handle);
    }
    /// After one that failed, or was not wanted, the person decides first. What was not brought in then is named.
    pub(crate) fn forget_files(&mut self) {
        let left = std::mem::take(&mut lock(&self.files).waiting);
        if left.is_empty() {
            return;
        }
        let names: Vec<&str> = left.iter().filter_map(|h| h.rsplit('/').next()).collect();
        let args = Args::new().with_text("name", names.join(", "));
        self.remark("import", &names::say(self.words(), "desktop.files.left", &args));
    }

    /// Shows an approved folder; the one that is on show is listed again where the person is in it.
    fn show_folder(&mut self, at: usize) {
        let mut files = lock(&self.files);
        if files.folder != Some(at) {
            (files.folder, files.path) = (Some(at), Vec::new());
        }
        drop(files);
        self.list_folder();
    }

    /// Lists the folder on show.
    fn list_folder(&mut self) {
        let (name, handle) = {
            let files = lock(&self.files);
            let Some(name) = files.folder.and_then(|at| files.folders.get(at)).cloned() else { return };
            let handle = files.path.last().map_or_else(|| format!("root:{name}"), |(_, handle)| handle.clone());
            (files.place().unwrap_or(name), handle)
        };
        let answer = match self.lister.as_mut() {
            Some(lister) => lister(&handle),
            None => {
                let args = BTreeMap::from([("folder".to_string(), CValue::Str(handle))]);
                match self.ask("import.list_files@1", args) {
                    Ok(r) if matches!(r.outcome, Outcome::Computed) => Ok(r.result.unwrap_or(CValue::Null)),
                    Ok(r) => Err(r.error.map(|e| self.support(e.code.as_str(), &e.message)).unwrap_or_default()),
                    Err(e) => Err(e.to_string()),
                }
            }
        };
        let read = answer.and_then(|a| {
            let known = |c: &CommandId| self.dialogs.knows(c);
            read(&a, known).ok_or_else(|| "the answer has no list of files".to_string())
        });
        let (listing, problem, support) = match read {
            Ok(listing) => (listing, None, None),
            Err(why) => {
                let said =
                    names::say(self.words(), "desktop.files.cannot_list", &Args::new().with_text("folder", &name));
                (Listing::default(), Some(said), Some(why))
            }
        };
        let mut shown = lock(&self.files);
        (shown.listing, shown.first, shown.problem, shown.asking) = (listing, 0, problem, None);
        (shown.support, shown.support_open) = (support, false);
        drop(shown);
        self.another_list();
    }

    /// Other lines stand under the same widget IDs now: the panel begins at its top, and no key acts on
    /// a line that the person did not go to.
    fn another_list(&mut self) {
        self.scroll_panel(FILES_PANEL_ID, [0., f32::MAX]);
        self.clear_focus();
        self.replaced = Some(Replaced::Unseen);
    }

    pub(crate) fn press_files(&mut self, widget: &str) {
        let number = |prefix: &str| widget.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok());
        if let Some(at) = number("folder_") {
            self.show_folder(at);
        } else if let Some(at) = number("below_") {
            let below = lock(&self.files).listing.below.get(at).and_then(|b| Some((b.name.clone(), b.folder.clone()?)));
            if let Some(below) = below {
                lock(&self.files).path.push(below);
                self.list_folder();
            }
        } else if widget == "support" {
            let mut files = lock(&self.files);
            files.support_open = !files.support_open;
        } else if widget == "up" {
            lock(&self.files).path.pop();
            self.list_folder();
        } else if let Some(at) = number("file_") {
            let ways = lock(&self.files).listing.files.get(at).map_or(0, |f| f.kinds.len().min(f.commands.len() + 1));
            match ways {
                0 => {}
                1 => self.import_file(at, 0),
                _ => {
                    lock(&self.files).asking = Some(at);
                    self.another_list();
                }
            }
        } else if let Some(way) = number("as_") {
            let asking = lock(&self.files).asking;
            if let Some(at) = asking {
                self.import_file(at, way);
            }
        } else if widget == "not_now" {
            lock(&self.files).asking = None;
            self.another_list();
        } else if widget == "next" {
            lock(&self.files).first += PAGE;
            self.another_list();
        } else if widget == "back" {
            let mut files = lock(&self.files);
            files.first = files.first.saturating_sub(PAGE);
            drop(files);
            self.another_list();
        } else if widget == "dialog" {
            self.choose_files();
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
        self.import_with(&command, handle);
    }
    fn import_with(&mut self, command: &CommandId, handle: String) {
        // The form runs at once when the file is all that it needs, and otherwise asks for the rest.
        self.open_form(command, &BTreeMap::from([("source".to_string(), CValue::Str(handle))]));
        if self.dialog() == Some(crate::dialog::FORM) {
            self.key(crate::input::Key::Enter, Default::default());
        }
        self.replaced = Some(Replaced::Unseen);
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
        assert_eq!(
            (list.notes.as_slice(), list.cut, list.unnamed),
            (["There are more files.".to_string()].as_slice(), true, 1)
        );
        let cut = read(&fid_canon::parse(br#"{"files":[],"complete":false}"#).unwrap(), known).unwrap();
        assert!(cut.cut, "an answer that is not whole says so");
        // Also when a note says something else, or only the total tells.
        for answer in [
            r#"{"files":[],"complete":false,"notes":["Two links were skipped."]}"#,
            r#"{"files":[],"files_total":3}"#,
            r#"{"files":[],"folders":[],"folders_total":"1"}"#,
        ] {
            assert!(read(&fid_canon::parse(answer.as_bytes()).unwrap(), known).unwrap().cut, "{answer}");
        }
        // A format that cannot be read leaves a question, and a file without a handle is no button.
        let odd = br#"{"files":[{"name":"a","handle":"root:in/a","kind":7,"other_kinds":["mesh-3mf"]},
            {"name":"b","handle":"root:in/b","other_kinds":["mesh-3mf"]},
            {"name":"c","handle":"root:in/c","kind":null,"other_kinds":["mesh-3mf"]}]}"#;
        let odd = read(&fid_canon::parse(odd).unwrap(), known).unwrap();
        assert!(odd.files.iter().all(|f| f.kinds.len() == 2 && f.commands.len() == 1));
        // Formats that read alike are told apart, and one that cannot be imported has no command.
        let ways = list.files[1].ways(|id, args| match args.get("what") {
            Some(what) => format!("{what:?}+"),
            None => id.to_string(),
        });
        let ways: Vec<_> = ways.iter().map(|(what, way)| (what.ends_with('+'), *way)).collect();
        assert_eq!(ways, [(false, None), (true, Some(0)), (true, Some(1))]);
        assert!(read(&CValue::Null, |_| true).is_none());
    }
}
