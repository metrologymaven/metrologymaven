//! `import.list_files@1` (D-116): the files of an approved import folder, with the handles that an
//! import takes. It never answers with a path of this computer.
use super::*;
use fid_bus::error::PolicyReason;
use fid_bus::policy::fs::{file_ext, FileHandle, Root};
use fid_io_formats::files::MAX_LISTED;
use fid_io_reg::detect::OriginFilter;
use fid_io_reg::folder::{Entry, EntryKind, LinkTo};
use fid_io_reg::roots::{Direction, RootHandle};
use fid_io_reg::IoError;

/// It needs the approved folders only, so it works before there is a project.
pub(crate) struct ListFiles(pub Arc<Roots>);

fn refused(reason: PolicyReason, text: &str) -> BusError {
    BusError::Policy(reason, Detail::new(text))
}

/// The import folder of that name, or the only one.
fn root<'a>(roots: &'a Roots, name: Option<&str>) -> Result<&'a Root, BusError> {
    let import: Vec<&Root> = roots.iter().filter(|r| r.kind() == RootKind::Import).collect();
    let names = || import.iter().map(|r| format!("root:{}", r.id().as_str())).collect::<Vec<_>>().join(", ");
    match (name, import.as_slice()) {
        (_, []) => Err(missing(
            "no_import_folder: no import folder is approved on this computer. Who set it up adds one to the setting \
             bus.fs_roots, with the kind import.",
        )),
        (None, [one]) => Ok(one),
        (None, _) => Err(bad(format!("folder_required: there are several import folders. Give folder: {}", names()))),
        (Some(name), _) => import.iter().find(|r| r.id().as_str() == name).copied().ok_or_else(|| {
            let what = match roots.iter().any(|r| r.id().as_str() == name) {
                true => "an export folder, which is not listed",
                false => "no approved folder",
            };
            refused(PolicyReason::BadRoot, &format!("root:{name} is {what}. The import folders are: {}", names()))
        }),
    }
}

/// Why no import reads a file, or `None`.
fn obstacle(entry: &Entry, handle: &str, formats: &[&str], advice: Option<&str>, root: &Root) -> Option<String> {
    let name = entry.path.last().map_or("", String::as_str);
    Some(match entry.kind {
        EntryKind::Link(LinkTo::Outside) => "a link that leads out of the folder; it is not followed".into(),
        EntryKind::Link(LinkTo::Folder) => "a link to a folder; it is not followed".into(),
        EntryKind::Link(LinkTo::Nothing) => "a link that leads to no file".into(),
        EntryKind::Other => "not an ordinary file".into(),
        EntryKind::NotText => "its name is no readable text; rename it".into(),
        _ if FileHandle::parse(handle).is_err() => {
            "its name, or that of its folder, has something that no handle can hold; rename it".into()
        }
        EntryKind::File { names: Some(2..), .. } => {
            "it has a second name on the disk (a hard link), which an import refuses; copy it".into()
        }
        _ => match file_ext(name) {
            None => "its name has no extension".into(),
            Some(ext) if root.extensions().is_some_and(|all| !all.contains(&ext)) => {
                format!("files with the extension {} are not approved in this folder", ext.as_str())
            }
            Some(_) if advice.is_some() => advice?.into(),
            Some(ext) if formats.is_empty() => format!("no import reads files with the extension {}", ext.as_str()),
            Some(_) => return None,
        },
    })
}

fn time(t: std::time::SystemTime) -> Option<String> {
    let since = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(fid_project_cmd::lifecycle::format_utc_rfc3339(since.as_secs()))
}

fn number(n: usize) -> CValue {
    Str(n.to_string())
}

impl Handler for ListFiles {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|r| r.0)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let p = fields(p.value())?;
        let given = |k: &str| p.get(k).and_then(|v| if let Str(s) = v { Some(s.as_str()) } else { None });
        let recursive = matches!(p.get("recursive"), Some(Bool(true)));
        Ok((Vec::new(), Some(wire(&list(&self.0, given("folder"), given("name"), recursive)?)?)))
    }
}

fn list(roots: &Roots, folder: Option<&str>, part: Option<&str>, recursive: bool) -> Result<CValue, BusError> {
    // A path of the computer is no folder here, whoever asks.
    let (name, asked) = match folder.map(|f| f.strip_prefix("root:").map(|f| f.split_once('/').unwrap_or((f, "")))) {
        None => (None, ""),
        Some(Some((name, below))) => (Some(name), below.strip_suffix('/').unwrap_or(below)),
        Some(None) => {
            let text = "folder: give an approved import folder as root:NAME, or a folder below it as root:NAME/FOLDER";
            return Err(refused(PolicyReason::BadHandle, text));
        }
    };
    let root = root(roots, name)?;
    let id = root.id().as_str();
    let outside = || {
        let text = "folder: give a folder below the approved one, such as root:NAME/today/left, without `..`";
        refused(PolicyReason::OutsideRoot, text)
    };
    // Text that a handle would read in another way does not get here.
    if asked.contains(['\\', ':']) || asked.split('/').any(|c| c == "." || c.is_empty() && !asked.is_empty()) {
        return Err(outside());
    }
    let handle = RootHandle::parse(&format!("root://{id}/{asked}")).map_err(|_| outside())?;
    let found = root_set(roots)?.list_import(&handle, recursive).map_err(|e| match e {
        IoError::PathOutsideRoot => {
            refused(PolicyReason::OutsideRoot, "folder: a link that leads out of the approved folder")
        }
        IoError::Io { .. } if asked.is_empty() => missing(&format!(
            "import_folder_missing: the approved import folder {id} does not exist or cannot be read. Who set up this \
             computer finds its place in the setting bus.fs_roots."
        )),
        IoError::Io { .. } => missing(&format!("folder_missing: there is no such folder that can be read in {id}")),
        e => failure(e),
    })?;

    let registry = fid_io_formats::registry().map_err(|e| failure(format!("{} {}", e.family, e.code)))?;
    let import = registry.list(Direction::Import, OriginFilter::Any);
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    let (mut files_total, mut folders_total) = (0usize, 0usize);
    let part = part.map(str::to_lowercase);
    for entry in &found.entries {
        let Some((name, above)) = entry.path.split_last() else { continue };
        if part.as_ref().is_some_and(|part| !name.to_lowercase().contains(part)) {
            continue;
        }
        let path = entry.path.join("/");
        if matches!(entry.kind, EntryKind::Folder | EntryKind::ClosedFolder) {
            folders_total += 1;
            if folders.len() < MAX_LISTED {
                let folder = Str(format!("root:{id}/{path}"));
                let mut item = Fields::from([("name".into(), Str(name.clone())), ("folder".into(), folder)]);
                if entry.kind == EntryKind::ClosedFolder {
                    item.insert("reason".into(), Str("this user may not look into it".into()));
                }
                folders.push(Obj(item));
            }
            continue;
        }
        files_total += 1;
        if files.len() == MAX_LISTED {
            continue;
        }
        let handle = format!("root:{id}/{path}");
        let extension = fid_io_reg::detect::extension_of(name);
        let formats = import.iter().filter(|d| extension.as_ref().is_some_and(|e| d.extensions().contains(e)));
        let formats: Vec<&str> = formats.map(|d| d.id().as_str()).collect();
        let partly = import.iter().flat_map(|d| d.partly()).find(|(e, _)| Some(e) == extension.as_ref());
        let advice = partly.map(|(_, advice)| advice.as_str()).filter(|_| formats.is_empty());
        let why = obstacle(entry, &handle, &formats, advice, root);
        let above = if above.is_empty() { format!("root:{id}") } else { format!("root:{id}/{}", above.join("/")) };
        let mut item = Fields::from([("name".into(), Str(name.clone())), ("folder".into(), Str(above))]);
        match (why, formats.as_slice()) {
            (None, [kind, others @ ..]) => {
                item.insert("kind".into(), Str((*kind).into()));
                item.insert("handle".into(), Str(handle));
                if !others.is_empty() {
                    let others = others.iter().map(|f| Str((*f).into())).collect();
                    item.insert("other_kinds".into(), Arr(others));
                }
            }
            (why, _) => {
                item.insert("kind".into(), Str("not_readable".into()));
                item.insert("reason".into(), Str(why.unwrap_or_default()));
            }
        }
        if let EntryKind::File { bytes, modified, .. } = entry.kind {
            item.insert("size".into(), Str(bytes.to_string()));
            if let Some(text) = modified.and_then(time) {
                item.insert("modified".into(), Str(text));
            }
        }
        files.push(Obj(item));
    }

    let mut notes = Vec::new();
    if files_total == 0 && part.is_some() {
        notes.push("No file here has this text in its name.".into());
    } else if files_total == 0 {
        let place = if asked.is_empty() { "the import folder" } else { "a folder of the import folder" };
        notes.push(match folders_total {
            0 => format!(
                "There are no files here. Copy or save your scans and CAD files into {place} {id} of this computer with \
                 the file manager, then list again. Who set up this computer knows where it is."
            ),
            _ => "There are no files here, only folders. Give one of them as folder, or list all with recursive.".into(),
        });
    }
    for (total, shown, what) in [(files_total, files.len(), "files"), (folders_total, folders.len(), "folders")] {
        if total > shown {
            notes.push(format!(
                "There are {total} {what}, and the first {shown} are listed. To see the others, name a folder or give a \
                 part of their name."
            ));
        }
    }
    match found.hidden {
        0 => {}
        1 => notes.push("One hidden file or folder is left out.".into()),
        n => notes.push(format!("{n} hidden files or folders are left out.")),
    }
    if !found.complete {
        notes.push(
            "The folder is too large or could not be read to its end, so there are more files than these.".into(),
        );
    }
    if files_total > 0 {
        notes.push("The kind of a file is taken from its extension. No file was opened.".into());
    }
    Ok(obj([
        ("complete", Bool(found.complete && files_total == files.len() && folders_total == folders.len())),
        ("files_total", number(files_total)),
        ("folders_total", number(folders_total)),
        ("files", Arr(files)),
        ("folders", Arr(folders)),
        ("kinds_from", Str("extension".into())),
        ("notes", Arr(notes.into_iter().map(Str).collect())),
        ("folder", Str(if asked.is_empty() { format!("root:{id}") } else { format!("root:{id}/{asked}") })),
    ]))
}
