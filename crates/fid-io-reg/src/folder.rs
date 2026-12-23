//! What lies in an approved import folder, for `import.list_files@1` (D-116): names, sizes and times.
//! No file is opened. A link is named and not followed, except one inside the folder to a file inside
//! it, which an import reads too.

use crate::error::{IoError, Position};
use crate::roots::{is_escape, Direction, RootHandle, RootSet};
use cap_std::fs::{Dir, Metadata};
use std::cmp::Ordering;
use std::io;
use std::path::PathBuf;
use std::time::SystemTime;

/// The most entries that are looked at in one listing.
pub const MAX_SEEN: usize = 100_000;
/// The deepest folder that is looked into, counted from the one that is listed.
pub const MAX_DEPTH: usize = 32;

/// Where a link that is not followed leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkTo {
    /// Out of the approved folder.
    Outside,
    /// To a folder inside it.
    Folder,
    /// To nothing, or to something that is neither a file nor a folder.
    Nothing,
}

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File {
        bytes: u64,
        modified: Option<SystemTime>,
        /// The names that the file has on its disk, where the system says it.
        names: Option<u64>,
    },
    Folder,
    /// A folder that may not be looked into.
    ClosedFolder,
    Link(LinkTo),
    /// A device, a pipe or a socket.
    Other,
    /// The name is no Unicode text, so no handle can hold it.
    NotText,
}

/// One entry. The names come from the file system: they are untrusted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The path below the approved folder.
    pub path: Vec<String>,
    pub kind: EntryKind,
}

/// A listing in natural order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub entries: Vec<Entry>,
    /// Whether every entry was looked at.
    pub complete: bool,
    /// The hidden files and folders that were left out.
    pub hidden: usize,
}

impl RootSet {
    /// Lists the folder at `handle` below an import root, with everything below it when `recursive`.
    /// Hidden files and folders are left out.
    pub fn list_import(&self, handle: &RootHandle, recursive: bool) -> Result<Folder, IoError> {
        let (root, canon, start) = self.resolve(Direction::Import, handle)?;
        let start: PathBuf = start.iter().collect();
        let failed = |e: io::Error| match is_escape(&e) {
            true => IoError::PathOutsideRoot,
            false => IoError::Io { kind: e.kind(), at: Position::default() },
        };
        let open = |path: &PathBuf| if path.as_os_str().is_empty() { root.try_clone() } else { root.open_dir(path) };
        let mut found = Folder { entries: Vec::new(), complete: true, hidden: 0 };
        // A folder is opened when its turn comes, so that a tree of any width needs few open files.
        let mut pending = vec![(None, handle.rel.components().to_vec(), start, 0)];
        let mut seen = 0usize;
        while let Some((place, names, path, depth)) = pending.pop() {
            let below = match (open(&path).and_then(|dir| dir.entries()), place) {
                (Ok(entries), _) => entries,
                (Err(e), None) => return Err(failed(e)),
                (Err(e), Some(place)) => {
                    match found.entries.get_mut(place) {
                        Some(Entry { kind, .. }) if e.kind() == io::ErrorKind::PermissionDenied && !is_escape(&e) => {
                            *kind = EntryKind::ClosedFolder;
                        }
                        // Gone in the meantime, or the system cannot open it now.
                        _ => found.complete = false,
                    }
                    continue;
                }
            };
            for entry in below {
                let Ok(entry) = entry else {
                    found.complete = false;
                    continue;
                };
                if seen == MAX_SEEN {
                    found.complete = false;
                    found.sort();
                    return Ok(found);
                }
                seen += 1;
                let name = entry.file_name();
                // An entry that went away in the meantime is not there.
                let Ok(meta) = entry.metadata() else { continue };
                if hidden(&name.to_string_lossy(), &meta) {
                    found.hidden += 1;
                    continue;
                }
                let mut here = names.clone();
                here.push(name.to_string_lossy().into_owned());
                let kind = if name.to_str().is_none() {
                    EntryKind::NotText
                } else if meta.is_symlink() {
                    self.linked(&root, &canon, &here)
                } else if meta.is_dir() {
                    EntryKind::Folder
                } else {
                    plain(&meta)
                };
                if kind == EntryKind::Folder && recursive {
                    if depth < MAX_DEPTH {
                        pending.push((Some(found.entries.len()), here.clone(), path.join(&name), depth + 1));
                    } else {
                        found.complete = false;
                    }
                }
                found.entries.push(Entry { path: here, kind });
            }
        }
        found.sort();
        Ok(found)
    }

    /// What a link stands for.
    fn linked(&self, root: &Dir, canon: &std::path::Path, names: &[String]) -> EntryKind {
        match self.walk(canon, names) {
            // The approved folder itself.
            Ok(target) if target.is_empty() => EntryKind::Link(LinkTo::Folder),
            Ok(target) => match root.symlink_metadata(target.iter().collect::<PathBuf>()) {
                Ok(meta) if meta.is_file() => plain(&meta),
                Ok(meta) if meta.is_dir() => EntryKind::Link(LinkTo::Folder),
                _ => EntryKind::Link(LinkTo::Nothing),
            },
            Err(IoError::PathOutsideRoot) => EntryKind::Link(LinkTo::Outside),
            Err(_) => EntryKind::Link(LinkTo::Nothing),
        }
    }
}

fn plain(meta: &Metadata) -> EntryKind {
    if !meta.is_file() {
        return EntryKind::Other;
    }
    #[cfg(unix)]
    let names = Some(cap_std::fs::MetadataExt::nlink(meta));
    #[cfg(not(unix))]
    let names = None;
    EntryKind::File { bytes: meta.len(), modified: meta.modified().ok().map(|t| t.into_std()), names }
}

#[cfg(windows)]
fn hidden(name: &str, meta: &Metadata) -> bool {
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    name.starts_with('.') || cap_std::fs::MetadataExt::file_attributes(meta) & FILE_ATTRIBUTE_HIDDEN != 0
}
#[cfg(not(windows))]
fn hidden(name: &str, _: &Metadata) -> bool {
    name.starts_with('.')
}

impl Folder {
    fn sort(&mut self) {
        self.entries.sort_by_cached_key(|e| (e.path.iter().map(|n| natural(n)).collect::<Vec<_>>(), e.path.clone()));
    }
}

/// A piece of a name: a number counts by its value, and the size of letters does not matter.
#[derive(Debug, PartialEq, Eq)]
enum Piece {
    Number(String),
    Text(String),
}
impl Ord for Piece {
    fn cmp(&self, other: &Piece) -> Ordering {
        match (self, other) {
            (Piece::Number(a), Piece::Number(b)) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
            (Piece::Text(a), Piece::Text(b)) => a.cmp(b),
            (Piece::Number(_), Piece::Text(_)) => Ordering::Less,
            (Piece::Text(_), Piece::Number(_)) => Ordering::Greater,
        }
    }
}
impl PartialOrd for Piece {
    fn partial_cmp(&self, other: &Piece) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The pieces of a name for the order in which a person expects names: `scan 2` before `scan 10`.
fn natural(name: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut rest = name;
    while let Some(first) = rest.chars().next() {
        let digits = first.is_ascii_digit();
        let end = rest.find(|c: char| c.is_ascii_digit() != digits).unwrap_or(rest.len());
        let (piece, after) = rest.split_at(end);
        pieces.push(match digits {
            true => Piece::Number(piece.trim_start_matches('0').to_string()),
            false => Piece::Text(piece.to_lowercase()),
        });
        rest = after;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::natural;

    #[test]
    fn names_are_in_the_order_of_a_person() {
        let sorted = ["1", "2.stl", "10.stl", "a", "Part 2.stl", "part 10 b.stl", "part 10 c.stl", "Part 100.stl"];
        let mut names = sorted;
        names.reverse();
        names.sort_by_key(|n| natural(n));
        assert_eq!(names, sorted);
    }
}
