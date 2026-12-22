//! `verify.list_files@1`: the files that a handle can name.

use super::roots::{is_segment, Roots, MAX_HANDLE_BYTES};
use fid_canon::{to_canonical_bytes, CValue};
use fid_registry::{fid_command, fid_commands, FidSchema};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

/// Command ID.
pub const COMMAND_ID: &str = "verify.list_files@1";
/// MCP tool name.
pub const MCP_TOOL: &str = "verify_list_files";
/// Most files in one answer.
pub const PAGE: usize = 500;
/// Most entries of folders that one call looks at.
pub const MAX_ENTRIES: usize = 100_000;
/// Deepest folder below a root.
const MAX_DEPTH: usize = 32;

/// Parameters of `verify.list_files@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct ListParams {
    #[fid(
        description = "Continue after this handle: `next` of the answer before.",
        min_length = 1,
        max_length = 4096,
        untrusted = true
    )]
    pub after: Option<String>,
}

/// One file.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ListedFile {
    #[fid(description = "The handle for the other commands. It holds the name of the file.", untrusted = true)]
    pub handle: String,
}

/// The answer.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct FileList {
    #[fid(description = "In the order of the handles.")]
    pub files: Vec<ListedFile>,
    #[fid(description = "Give this as `after` for the rest. Absent when nothing is left.", untrusted = true)]
    pub next: Option<String>,
    #[fid(
        description = "How many entries are not listed: links, devices, folders that cannot be read or are too deep, and names that no handle can hold."
    )]
    pub skipped: u32,
}

impl FileList {
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        let text = |s: &str| CValue::Str(s.to_string());
        let file = |f: &ListedFile| CValue::Obj(BTreeMap::from([("handle".to_string(), text(&f.handle))]));
        let mut o = BTreeMap::from([
            ("files".to_string(), CValue::Arr(self.files.iter().map(file).collect())),
            ("skipped".to_string(), CValue::Num(f64::from(self.skipped))),
        ]);
        if let Some(next) = &self.next {
            o.insert("next".to_string(), text(next));
        }
        // Text and small whole numbers: canonicalisation cannot fail.
        to_canonical_bytes(&CValue::Obj(o)).unwrap_or_default()
    }
}

/// Why nothing is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListError {
    /// The folders hold more than [`MAX_ENTRIES`] entries.
    TooMany,
    /// A folder of the command line can no longer be read.
    Unreadable,
}

impl ListError {
    pub fn code(self) -> &'static str {
        match self {
            ListError::TooMany => "verify.too_many_files",
            ListError::Unreadable => "verify.io",
        }
    }
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ListError::TooMany => write!(f, "the folders hold more than {MAX_ENTRIES} entries; give smaller ones"),
            ListError::Unreadable => write!(f, "a folder given with --root cannot be read"),
        }
    }
}

impl std::error::Error for ListError {}

#[fid_command(
    id = "verify.list_files",
    major = 1,
    title = "List files",
    description = "Lists the files in the folders that the person gave when starting the verifier, each with the handle for the other commands. Opens no file, follows no link and cannot change the folders.",
    side_effect = R0,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = Natural,
    fs_effect = ReadRoot,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = [],
    exposure = [Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Unavailable,
    web_note = "Lists folders of the local file system, which the web build cannot reach.",
)]
pub fn list_files(ctx: &Roots, params: ListParams) -> Result<FileList, ListError> {
    let mut walk = Walk { after: params.after.unwrap_or_default(), files: BTreeSet::new(), skipped: 0, seen: 0 };
    for (index, root) in ctx.iter() {
        if !walk.folder(root, &Roots::handle(index, ""), 0)? {
            return Err(ListError::Unreadable);
        }
    }
    let mut rest = walk.files.into_iter();
    let files: Vec<ListedFile> = rest.by_ref().take(PAGE).map(|handle| ListedFile { handle }).collect();
    let next = rest.next().and_then(|_| files.last()).map(|f| f.handle.clone());
    Ok(FileList { files, next, skipped: walk.skipped })
}

fid_commands![list_files];

struct Walk {
    after: String,
    /// The first handles after `after`: one page, and one more if there is one.
    files: BTreeSet<String>,
    skipped: u32,
    seen: usize,
}

impl Walk {
    /// Adds what is in `folder`, whose handles begin with `prefix`. False if it cannot be read.
    fn folder(&mut self, folder: &Path, prefix: &str, depth: usize) -> Result<bool, ListError> {
        let Ok(entries) = std::fs::read_dir(folder) else { return Ok(false) };
        for entry in entries {
            self.seen += 1;
            if self.seen > MAX_ENTRIES {
                return Err(ListError::TooMany);
            }
            let Ok(entry) = entry else {
                self.skipped += 1;
                continue;
            };
            let name = entry.file_name().into_string().ok().filter(|n| is_segment(n));
            let handle = name.map(|n| format!("{prefix}{n}")).filter(|h| h.len() <= MAX_HANDLE_BYTES);
            // Of the link itself, not of what it points to.
            let listed = match (handle, entry.metadata()) {
                (Some(handle), Ok(m)) if m.is_file() => {
                    if handle > self.after {
                        self.files.insert(handle);
                    }
                    if self.files.len() > PAGE + 1 {
                        self.files.pop_last();
                    }
                    true
                }
                (Some(handle), Ok(m)) if m.is_dir() && depth < MAX_DEPTH => {
                    self.folder(&entry.path(), &format!("{handle}/"), depth + 1)?
                }
                _ => false,
            };
            self.skipped += u32::from(!listed);
        }
        Ok(true)
    }
}
