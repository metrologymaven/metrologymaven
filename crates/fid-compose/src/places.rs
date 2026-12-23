//! Where the approved folders of this computer are, for a window that lets a person choose with the dialog of the
//! system (`VIZ.SHELL.DOCK.WINDOW`): a chosen place becomes a handle, as every command takes it, or nothing. The
//! commands go on to check the handle themselves; this only finds its name.
use fid_bus::policy::fs::{is_handle, RootKind, Roots};
use fid_store::layout::{DB_FILE, FORMAT_FILE};
use std::path::{Path, PathBuf};

/// Folders that are looked through in one approved folder, and how deep.
const MOST: usize = 5_000;
const DEEP: usize = 4;

#[derive(Debug, Clone)]
struct Place {
    name: String,
    kind: RootKind,
    path: PathBuf,
}

/// The approved folders, by their names.
#[derive(Debug, Clone, Default)]
pub struct Places(Vec<Place>);

impl Places {
    pub(crate) fn of(roots: &Roots) -> Self {
        let place = |r: &fid_bus::policy::fs::Root| Place {
            name: r.id().as_str().into(),
            kind: r.kind(),
            path: r.path().into(),
        };
        Self(roots.iter().map(place).collect())
    }

    /// The handle of a file or folder, if it lies in a folder that was approved: one for projects first, where it can
    /// be changed, or, for a file, one for imports first.
    pub fn handle_of(&self, path: &Path) -> Option<String> {
        let real = path.canonicalize().ok()?;
        let first = if real.is_dir() { RootKind::Export } else { RootKind::Import };
        let of = |place: &&Place| {
            let below = real.strip_prefix(place.path.canonicalize().ok()?).ok()?.to_owned();
            let parts: Option<Vec<&str>> = below.components().map(|c| c.as_os_str().to_str()).collect();
            let handle = format!("root:{}/{}", place.name, parts?.join("/"));
            is_handle(&handle).then_some(handle)
        };
        let (wanted, other): (Vec<_>, Vec<_>) = self.0.iter().partition(|p| p.kind == first);
        wanted.iter().chain(&other).find_map(of)
    }

    /// Whether this is an approved folder itself.
    pub fn is_place(&self, path: &Path) -> bool {
        let Ok(real) = path.canonicalize() else { return false };
        self.0.iter().any(|p| p.path.canonicalize().is_ok_and(|place| place == real))
    }

    /// The place of an approved folder, by its name, to show it in the program of the system for files.
    pub fn folder(&self, name: &str) -> Option<&Path> {
        self.0.iter().find(|p| p.name == name).map(|p| p.path.as_path())
    }

    /// The projects that lie in the folders for projects, by handle and by the name of their folder, with the folders
    /// between. It reads the
    /// disk, which can take a while on a drive that sleeps.
    pub fn projects(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for place in self.0.iter().filter(|p| p.kind == RootKind::Export) {
            let (mut left, mut open) = (MOST, std::collections::VecDeque::from([(place.path.clone(), Vec::new())]));
            // The upper folders first, so that a large one does not hide those beside it.
            while let Some((folder, above)) = open.pop_front() {
                let Ok(entries) = std::fs::read_dir(&folder) else { continue };
                for entry in entries.flatten() {
                    // A link can lead anywhere, and is not followed.
                    if left == 0 || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                        continue;
                    }
                    left -= 1;
                    let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
                    let within = [above.as_slice(), &[name]].concat();
                    let handle = format!("root:{}/{}", place.name, within.join("/"));
                    let has = |file: &str| entry.path().join(file).is_file();
                    if !is_handle(&handle) {
                        continue;
                    }
                    // Nothing in a project is another one.
                    if has(FORMAT_FILE) && has(DB_FILE) {
                        out.push((handle, within.join("/")));
                    } else if within.len() < DEEP {
                        open.push_back((entry.path(), within));
                    }
                }
            }
        }
        out.sort_by_key(|(_, name)| name.to_lowercase());
        out
    }
}
