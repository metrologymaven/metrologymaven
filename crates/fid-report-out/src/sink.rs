//! Writing a finished export into an approved local export root.
//!
//! The root is resolved by [`RootSet`] (`IO.REG.ROOTS`) and the file written by [`AtomicWriter`]
//! (`IO.REG.WRITE`), which is where links, stale temporary files and the atomic move are dealt with.
//! This module adds what a report export asks for on top:
//!
//! - The root is named by a handle, whoever asks. A path is refused for a person as well, because the
//!   receipt names the root.
//! - The root has to be local, twice over: the caller names the roots that are, and the folder must not
//!   be on a network file system, as `CORE.STO.LAYOUT` tells one.
//! - The file name is plain ([`ExportName`]).

use fid_canon::{digest_bytes, CValue};
use fid_io_reg::{AtomicWriter, ExportTarget, IoError, Principal, RootHandle, RootId, RootSet, WriteOptions};
use fid_store::layout::is_network_folder;
use fid_types::Digest;
use std::collections::BTreeSet;
use std::fmt;
use unicode_normalization::UnicodeNormalization as _;

/// Most bytes of an [`ExportName`].
pub const MAX_EXPORT_NAME_BYTES: usize = 128;

/// Why something is no [`ExportName`]. A person reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    /// In bytes: how long it is, and how long it may be.
    TooLong(usize, usize),
    Character(char),
    Start(char),
    End(char),
    /// The name of a Windows device.
    Reserved(String),
    /// The ending that the file has to have.
    Ending(&'static str),
}

/// `c` in a sentence. One that nobody sees is given by its number.
fn shown(c: char) -> String {
    match c {
        ' ' => "a blank".to_owned(),
        '.' => "a dot".to_owned(),
        c if hidden(c) || c.is_whitespace() => format!("the invisible character U+{:04X}", u32::from(c)),
        c => format!("the character {c}"),
    }
}

impl fmt::Display for NameProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NameProblem::Empty => f.write_str("the file has no name."),
            NameProblem::TooLong(is, most) => write!(
                f,
                "the file name is too long. It has {is} bytes, and {most} are allowed; a letter that is not a to z takes \
                 2 to 4."
            ),
            NameProblem::Character(c) => {
                write!(f, "a file name cannot have {} in it: not every computer allows it.", shown(*c))
            }
            NameProblem::Start(c) => write!(f, "a file name cannot start with {}.", shown(*c)),
            NameProblem::End(c) => write!(f, "a file name cannot end with {}.", shown(*c)),
            NameProblem::Reserved(name) => {
                write!(f, "no file can have the name {name}: Windows keeps it for a device. Take another one.")
            }
            NameProblem::Ending(ending) => write!(f, "the name of this file has to end with {ending}."),
        }
    }
}

/// Characters that a person does not see: controls, line ends, and those that turn the direction of the text, so that
/// `gpj.exe` could look like `exe.jpg`. The joiners stay, since words of some languages have them.
const fn hidden(c: char) -> bool {
    matches!(c, '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{ad}' | '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff0}'..='\u{ffff}')
}

/// Errors of the export envelope. [`ExportError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    /// The root is not given as `root://<root-id>`.
    RawPathForbidden,
    /// No export root has that ID, which a root for imports only does not count as.
    RootNotFound,
    /// The caller did not name the root as local, or it is on a network file system.
    RootNotLocal { root: RootId },
    /// The file name breaks the rule of [`ExportName`].
    NameInvalid(NameProblem),
    /// The file exists and overwriting was not asked for.
    Exists { name: ExportName },
    /// [`crate::RendererVersion`] with an ID or a version that is not allowed.
    RendererInvalid,
    /// The file system, or the code of another refusal by the writer.
    Io { kind: &'static str },
}

impl ExportError {
    pub const fn code(&self) -> &'static str {
        match self {
            ExportError::RawPathForbidden => "raw_path_forbidden",
            ExportError::RootNotFound => "root_not_found",
            ExportError::RootNotLocal { .. } => "report.export_root_not_local",
            ExportError::NameInvalid(_) => "report.export_name_invalid",
            ExportError::Exists { .. } => "report.export_exists",
            ExportError::RendererInvalid => "report.export_renderer_invalid",
            ExportError::Io { .. } => "report.export_io",
        }
    }
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::RootNotLocal { root } => write!(f, "{}{{{root}}}", self.code()),
            ExportError::Exists { name } => write!(f, "{}{{{}}}", self.code(), name.as_str()),
            ExportError::Io { kind } => write!(f, "{}{{{kind}}}", self.code()),
            ExportError::NameInvalid(problem) => write!(f, "{}: {problem}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for ExportError {}

/// The file name of an export: letters of every language, digits, blanks and signs, up to [`MAX_EXPORT_NAME_BYTES`]. It
/// is one that Windows, macOS and Linux all take and that means the same file on each (`CON.pdf` and `a.` do not), and it
/// starts with no dot, which would hide the file. A letter with a mark on it can be written as one character or as two;
/// both are the same name, which is kept in the first form (NFC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportName(String);

impl ExportName {
    pub fn parse(text: &str) -> Result<ExportName, ExportError> {
        ExportName::within(text, MAX_EXPORT_NAME_BYTES).map_err(ExportError::NameInvalid)
    }

    /// The start of the names of several files, each of which ends with something of at most `more` bytes.
    pub fn base(text: &str, more: usize) -> Result<ExportName, ExportError> {
        ExportName::within(text, MAX_EXPORT_NAME_BYTES.saturating_sub(more)).map_err(ExportError::NameInvalid)
    }

    /// `text`, which has to end with `ending`.
    pub fn ending(text: &str, ending: &'static str) -> Result<ExportName, ExportError> {
        let name = ExportName::parse(text)?;
        match name.0.ends_with(ending) {
            true => Ok(name),
            false => Err(ExportError::NameInvalid(NameProblem::Ending(ending))),
        }
    }

    fn within(text: &str, most: usize) -> Result<ExportName, NameProblem> {
        let name: String = text.nfc().collect();
        let edge = |c: char| c == '.' || c.is_whitespace();
        let (Some(first), Some(last)) = (name.chars().next(), name.chars().next_back()) else {
            return Err(NameProblem::Empty);
        };
        if let Some(c) = name.chars().find(|c| hidden(*c) || r#"/\:*?"<>|"#.contains(*c)) {
            return Err(NameProblem::Character(c));
        }
        if edge(first) {
            return Err(NameProblem::Start(first));
        }
        if edge(last) {
            return Err(NameProblem::End(last));
        }
        if name.len() > most {
            return Err(NameProblem::TooLong(name.len(), most));
        }
        // What is left of what the writer refuses is a device.
        if fid_io_reg::RelPath::parse(&name).is_err() {
            return Err(NameProblem::Reserved(name.split('.').next().unwrap_or(&name).to_owned()));
        }
        Ok(ExportName(name))
    }

    /// The name as `folder` has it: of a file whose name is composed in another way, that one. Else there would be two
    /// files that nobody can tell apart.
    fn spelled(self, folder: &std::path::Path) -> std::io::Result<ExportName> {
        if self.0.is_ascii() || folder.join(&self.0).symlink_metadata().is_ok() {
            return Ok(self);
        }
        for entry in std::fs::read_dir(folder)? {
            if let Some(name) = entry?.file_name().to_str().filter(|name| name.nfc().eq(self.0.chars())) {
                return Ok(ExportName(name.to_owned()));
            }
        }
        Ok(self)
    }

    /// Whether this is the name of a file that was there already, composed in another way than the one asked for.
    pub fn is_of_the_folder(&self) -> bool {
        !self.0.nfc().eq(self.0.chars())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An export root, named by its handle `root://<root-id>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportRoot(RootId);

impl ExportRoot {
    /// A path, or a handle of something below a root, is refused.
    pub fn parse(text: &str) -> Result<ExportRoot, ExportError> {
        match RootHandle::parse(text) {
            Ok(h) if h.rel.is_empty() => Ok(ExportRoot(h.root)),
            Ok(_) | Err(IoError::RawPathForbidden | IoError::PathOutsideRoot) => Err(ExportError::RawPathForbidden),
            Err(_) => Err(ExportError::RootNotFound),
        }
    }

    pub const fn id(&self) -> &RootId {
        &self.0
    }
}

impl fmt::Display for ExportRoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", fid_io_reg::roots::SCHEME, self.0)
    }
}

/// What was written, for the event of the command that asked for it (`REQ-RPT.OUTPUT.META-008`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReceipt {
    pub root: ExportRoot,
    pub name: ExportName,
    pub bytes: u64,
    pub sha256: Digest,
}

impl ExportReceipt {
    pub fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        let members = [
            ("bytes", CValue::U64(self.bytes)),
            ("name", text(self.name.as_str())),
            ("root", text(&self.root.to_string())),
            ("sha256", text(self.sha256.as_str())),
        ];
        CValue::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }
}

/// Writes exports into the local ones of a set of export roots.
#[derive(Debug, Clone, Copy)]
pub struct ExportSink<'a> {
    roots: &'a RootSet,
    local: &'a BTreeSet<RootId>,
}

impl<'a> ExportSink<'a> {
    /// `local` names the roots that are meant as local ones.
    pub const fn new(roots: &'a RootSet, local: &'a BTreeSet<RootId>) -> ExportSink<'a> {
        ExportSink { roots, local }
    }

    /// Writes `bytes` as the file `name` in the root `root` (`root://<root-id>`). After any error the
    /// file is as it was.
    pub fn write(
        &self,
        principal: Principal,
        root: &str,
        name: &str,
        bytes: &[u8],
        overwrite: bool,
    ) -> Result<ExportReceipt, ExportError> {
        self.prepare(principal, root, name, bytes, overwrite)?.place()
    }

    /// Everything of [`ExportSink::write`] but the move: the complete file is in the root under a
    /// temporary name. Dropping the result removes it.
    pub fn prepare(
        &self,
        principal: Principal,
        root: &str,
        name: &str,
        bytes: &[u8],
        overwrite: bool,
    ) -> Result<PreparedFile, ExportError> {
        let (root, name, target, renamed) = self.target(principal, root, name)?;
        let refused = |e| refusal(e, &name);
        let mut writer = AtomicWriter::create(target, options(overwrite)).map_err(refused)?;
        writer.write_bytes(bytes).map_err(refused)?;
        let written = writer.prepare().map_err(refused)?;
        let receipt = ExportReceipt { root, name, bytes: written.bytes, sha256: written.sha256 };
        Ok(PreparedFile { writer, receipt, renamed })
    }

    /// A dry run of [`ExportSink::write`]: its checks, and the receipt it would give. Nothing is created
    /// or changed.
    pub fn check(
        &self,
        principal: Principal,
        root: &str,
        name: &str,
        bytes: &[u8],
        overwrite: bool,
    ) -> Result<ExportReceipt, ExportError> {
        let (root, name, target, _) = self.target(principal, root, name)?;
        AtomicWriter::check(&target, options(overwrite)).map_err(|e| refusal(e, &name))?;
        let size = u64::try_from(bytes.len()).map_err(|_| ExportError::Io { kind: "too_large" })?;
        Ok(ExportReceipt { root, name, bytes: size, sha256: Digest::from_bytes(digest_bytes(bytes).0) })
    }

    /// The file `name` of the root, if it is a plain file of at most `max` bytes.
    pub(crate) fn existing(&self, root: &str, name: &str, max: u64) -> Result<Option<Vec<u8>>, ExportError> {
        let folder = self.roots.export_folder(ExportRoot::parse(root)?.id()).ok_or(ExportError::RootNotFound)?;
        let name = ExportName::parse(name)?.spelled(folder);
        let path = folder.join(name.map_err(|e| ExportError::Io { kind: kind_name(e.kind()) })?.as_str());
        // A link can lead anywhere.
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() <= max => {}
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(ExportError::Io { kind: kind_name(e.kind()) }),
        }
        std::fs::read(path).map(Some).map_err(|e| ExportError::Io { kind: kind_name(e.kind()) })
    }

    fn target(
        &self,
        principal: Principal,
        root: &str,
        name: &str,
    ) -> Result<(ExportRoot, ExportName, ExportTarget, Renamed), ExportError> {
        let name = ExportName::parse(name)?;
        let root = ExportRoot::parse(root)?;
        let folder = self.roots.export_folder(root.id()).ok_or(ExportError::RootNotFound)?;
        // Before anything is created: what a network share does not let the writer move, it may not let
        // it remove either.
        let local = self.local.contains(root.id())
            && !is_network_folder(folder).map_err(|e| ExportError::Io { kind: kind_name(e.kind()) })?;
        if !local {
            return Err(ExportError::RootNotLocal { root: root.0 });
        }
        // The receipt, and with it the journal, has the name as it was asked for, and the file gets it too. How the
        // folder spelled it before is no business of the project, and a replay could not know it.
        let there = name.clone().spelled(folder).map_err(|e| ExportError::Io { kind: kind_name(e.kind()) })?;
        let renamed = (there != name).then(|| (folder.join(there.as_str()), folder.join(name.as_str())));
        let target = self.roots.resolve_export(principal, &format!("{root}/{}", there.as_str()));
        let target = target.map_err(|e| refusal(e, &name))?;
        Ok((root, name, target, renamed))
    }
}

const fn options(overwrite: bool) -> WriteOptions {
    WriteOptions { overwrite, max_bytes: u64::MAX }
}

/// A complete file under a temporary name ([`ExportSink::prepare`]).
pub struct PreparedFile {
    writer: AtomicWriter,
    receipt: ExportReceipt,
    renamed: Renamed,
}

/// The file that is replaced, if its name was composed in another way than the one that was asked for, and that one.
type Renamed = Option<(std::path::PathBuf, std::path::PathBuf)>;

impl fmt::Debug for PreparedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PreparedFile").field(&self.receipt).finish()
    }
}

impl PreparedFile {
    /// The receipt that [`PreparedFile::place`] gives.
    pub const fn receipt(&self) -> &ExportReceipt {
        &self.receipt
    }

    /// Moves the file to its name. After an error that name is as it was.
    pub fn place(self) -> Result<ExportReceipt, ExportError> {
        self.writer.commit().map_err(|e| refusal(e, &self.receipt.name))?;
        if let Some((from, to)) = self.renamed {
            std::fs::rename(from, to).map_err(|e| ExportError::Io { kind: kind_name(e.kind()) })?;
        }
        Ok(self.receipt)
    }
}

/// What a refusal by the resolver or the writer is called here.
fn refusal(e: IoError, name: &ExportName) -> ExportError {
    match e {
        IoError::RootNotFound => ExportError::RootNotFound,
        IoError::TargetExists => ExportError::Exists { name: name.clone() },
        IoError::Io { kind, .. } => ExportError::Io { kind: kind_name(kind) },
        other => ExportError::Io { kind: other.code() },
    }
}

/// The kinds a person can act on; the rest are `other`. On Windows a file that is open in another program
/// gives `permission_denied`, as a read-only one does.
const fn kind_name(kind: std::io::ErrorKind) -> &'static str {
    use std::io::ErrorKind as K;
    match kind {
        K::NotFound => "not_found",
        K::PermissionDenied => "permission_denied",
        K::StorageFull => "storage_full",
        K::ReadOnlyFilesystem => "read_only_file_system",
        K::NotADirectory => "not_a_folder",
        K::InvalidInput => "not_a_regular_file",
        K::Unsupported => "unsupported",
        _ => "other",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::io::ErrorKind as K;

    #[test]
    fn every_refusal_has_its_name() {
        let name = ExportName::parse("a.pdf").unwrap();
        let shown = |e| refusal(e, &name).to_string();
        assert_eq!(shown(IoError::RootNotFound), "root_not_found");
        assert_eq!(shown(IoError::TargetExists), "report.export_exists{a.pdf}");
        assert_eq!(shown(IoError::PathOutsideRoot), "report.export_io{path_outside_root}");
        for (kind, text) in [
            (K::NotFound, "not_found"),
            (K::PermissionDenied, "permission_denied"),
            (K::StorageFull, "storage_full"),
            (K::ReadOnlyFilesystem, "read_only_file_system"),
            (K::NotADirectory, "not_a_folder"),
            (K::InvalidInput, "not_a_regular_file"),
            (K::Unsupported, "unsupported"),
            (K::BrokenPipe, "other"),
        ] {
            assert_eq!(shown(IoError::Io { kind, at: Default::default() }), format!("report.export_io{{{text}}}"));
        }
    }
}
