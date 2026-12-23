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

/// Most bytes of an [`ExportName`].
pub const MAX_EXPORT_NAME_BYTES: usize = 128;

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
    NameInvalid,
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
            ExportError::NameInvalid => "report.export_name_invalid",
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
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for ExportError {}

/// The file name of an export: 1 to 128 ASCII letters, digits, `.`, `_` and `-`, not starting with
/// `.`, and a name that means the same file on every platform (`CON.pdf` and `a.` do not).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportName(String);

impl ExportName {
    pub fn parse(text: &str) -> Result<ExportName, ExportError> {
        let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
        let ok = !text.is_empty()
            && text.len() <= MAX_EXPORT_NAME_BYTES
            && !text.starts_with('.')
            && text.bytes().all(plain)
            && fid_io_reg::RelPath::parse(text).is_ok();
        if ok {
            Ok(ExportName(text.to_owned()))
        } else {
            Err(ExportError::NameInvalid)
        }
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
        let (root, name, target) = self.target(principal, root, name)?;
        let refused = |e| refusal(e, &name);
        let mut writer = AtomicWriter::create(target, options(overwrite)).map_err(refused)?;
        writer.write_bytes(bytes).map_err(refused)?;
        let written = writer.prepare().map_err(refused)?;
        Ok(PreparedFile { writer, receipt: ExportReceipt { root, name, bytes: written.bytes, sha256: written.sha256 } })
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
        let (root, name, target) = self.target(principal, root, name)?;
        AtomicWriter::check(&target, options(overwrite)).map_err(|e| refusal(e, &name))?;
        let size = u64::try_from(bytes.len()).map_err(|_| ExportError::Io { kind: "too_large" })?;
        Ok(ExportReceipt { root, name, bytes: size, sha256: Digest::from_bytes(digest_bytes(bytes).0) })
    }

    /// The file `name` of the root, if it is a plain file of at most `max` bytes.
    pub(crate) fn existing(&self, root: &str, name: &str, max: u64) -> Result<Option<Vec<u8>>, ExportError> {
        let folder = self.roots.export_folder(ExportRoot::parse(root)?.id()).ok_or(ExportError::RootNotFound)?;
        let path = folder.join(ExportName::parse(name)?.as_str());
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
    ) -> Result<(ExportRoot, ExportName, ExportTarget), ExportError> {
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
        let target = self.roots.resolve_export(principal, &format!("{root}/{}", name.as_str()));
        let target = target.map_err(|e| refusal(e, &name))?;
        Ok((root, name, target))
    }
}

const fn options(overwrite: bool) -> WriteOptions {
    WriteOptions { overwrite, max_bytes: u64::MAX }
}

/// A complete file under a temporary name ([`ExportSink::prepare`]).
pub struct PreparedFile {
    writer: AtomicWriter,
    receipt: ExportReceipt,
}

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
