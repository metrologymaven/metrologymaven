//! The folders given on the command line, and the handles that name files in them.
//!
//! A handle is `root:<number>/<path>`, with the number of the folder in the order of the `--root` arguments. That is
//! the form of `fid mcp`, whose administrator gives the folders names.

use fid_pkg::reader::HandleTable;
use std::fmt;
use std::path::{Path, PathBuf};

/// Most folders of one server.
pub const MAX_ROOTS: usize = 64;
/// Longest handle, in bytes.
pub const MAX_HANDLE_BYTES: usize = 4096;
const SCHEME: &str = "root:";

/// `verify.bad_handle`. The text never holds the handle nor a path of the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadHandle(pub &'static str);

impl BadHandle {
    pub const CODE: &'static str = "verify.bad_handle";
}

impl fmt::Display for BadHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}; a handle looks like root:0/package.zip, and verify_list_files lists them", self.0)
    }
}

/// Whether `name` can stand between two slashes of a handle on every system.
pub(super) fn is_segment(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}

/// The folders, each with all links resolved.
#[derive(Debug, Clone)]
pub struct Roots(Vec<PathBuf>);

impl Roots {
    pub fn open<P: AsRef<Path>>(folders: &[P]) -> Result<Roots, String> {
        if folders.is_empty() || folders.len() > MAX_ROOTS {
            return Err(format!("give 1 to {MAX_ROOTS} folders with --root"));
        }
        let open = |f: &P| {
            let cannot = |why: &str| format!("--root {}: {why}", f.as_ref().display());
            let path = std::fs::canonicalize(f).map_err(|e| cannot(&e.to_string()))?;
            path.is_dir().then_some(path).ok_or_else(|| cannot("not a folder"))
        };
        folders.iter().map(open).collect::<Result<_, _>>().map(Roots)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (usize, &Path)> {
        self.0.iter().map(PathBuf::as_path).enumerate()
    }

    pub(super) fn handle(root: usize, path: &str) -> String {
        format!("{SCHEME}{root}/{path}")
    }

    /// The file that `handle` names. Its words are checked before the file system is asked, and what does not exist
    /// gets the same answer as what lies outside, so nothing is learned of the rest of the computer.
    pub fn resolve(&self, handle: &str) -> Result<PathBuf, BadHandle> {
        if handle.len() > MAX_HANDLE_BYTES {
            return Err(BadHandle("the handle is too long"));
        }
        let shape = BadHandle("this is no handle");
        let (number, path) = handle.strip_prefix(SCHEME).and_then(|h| h.split_once('/')).ok_or(shape)?;
        if !path.split('/').all(is_segment) {
            return Err(shape);
        }
        // One spelling for each folder: no sign and no leading zero.
        let index: usize = number.parse().ok().filter(|n: &usize| n.to_string() == number).ok_or(shape)?;
        let root = self.0.get(index).ok_or(BadHandle("there is no folder with this number"))?;
        let nothing = BadHandle("the handle names no file in its folder");
        let mut file = root.clone();
        file.extend(path.split('/'));
        let file = std::fs::canonicalize(file).map_err(|_| nothing)?;
        // A pipe or a device could be waited for without end.
        let is_file = file.starts_with(root) && std::fs::metadata(&file).is_ok_and(|m| m.is_file());
        is_file.then_some(file).ok_or(nothing)
    }

    /// The openable files of one call.
    pub(super) fn table<'a>(&self, handles: impl Iterator<Item = &'a str>) -> Result<HandleTable, BadHandle> {
        let mut table = HandleTable::new();
        for handle in handles {
            table.insert(handle, self.resolve(handle)?);
        }
        Ok(table)
    }
}
