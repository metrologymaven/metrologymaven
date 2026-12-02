//! Template packages on the bus: reading them through the bus file policy, and
//! `project.list_templates@1`. Spec node `CORE.PRJ.TPL.PKG` (bus and registry half; the package
//! format, the loader and the listing summary are `fid_project::template_pkg`, layer model,
//! which has no file access).
//!
//! - [`command_defs`]: `project.list_templates@1`, R0, D0, `fs_effect: read_root`, no effect
//!   (a read: nothing is written to the Record Journal), on the CLI (`fid project
//!   list-templates`) and MCP (`project_list_templates`). Params `{root?}`, result
//!   `{templates: [{created, handle, id, label, problem, status}]}`.
//! - [`TemplateReader`]: a snapshot of the approved roots and the three reads built on them:
//!   [`TemplateReader::open`] (a package folder as a `PackageSource`), [`TemplateReader::load`]
//!   (`Template::load` behind a handle) and [`TemplateReader::list`] (the command).
//! - [`ListTemplatesHandler`] and [`register`]: the bus handler. It takes the roots, not a
//!   project: [`crate::register`] does not register it.
//! - [`to_bus_error`]: a load error on the bus's closed code set.
//!
//! # File access (`CORE.BUS.POL.FS`)
//!
//! A package is named by a handle `root:<root id>/<folder>` in an approved **import** root. A
//! raw path is refused for every principal: `raw_path_refused` by the policy for all but
//! `human`, `bad_handle` here for a human. A handle in any other root (an export root, or a
//! root that is not configured) is `bad_root`: [`TemplateReader::open`] decides that from the
//! handle and the configured roots, before the file system is looked at, so the answer is the
//! same whatever an export root holds under the name, and whether or not its folder is there.
//!
//! - **Every byte** is read from a file the policy resolved and opened
//!   (`resolve`, `ResolvedPath::open_read`): held root capability, no link followed at the
//!   opened file, no file with a second hard link, containment in the root. A blob file is
//!   `<64 hex>.blob` and the manifest `template.json`, because the policy opens no file without
//!   a declared extension.
//! - **Links at a package file.** The policy's `resolve` expands a link whose target stays
//!   inside the root and returns the place of the target. A package file must be the entry of
//!   that name in the package folder itself, so [`PolicySource`] refuses a file the policy
//!   resolved to any other place (`not_plain_file`), before a byte is read and before the
//!   folder is listed. So no byte of a package is read through a link at `template.json` or
//!   at a blob file: a link that leaves the root is refused by the policy (`not_plain_file`
//!   here), one that stays inside is refused here, and one whose target has an extension the
//!   policy does not admit keeps the policy's own refusal (`extension_refused`).
//! - **The folder handle** is checked by `resolve_folder` (lexical rules, configured root,
//!   containment, no link at the folder itself). `resolve_folder` takes a folder to open in an
//!   export root as well, so the import-only rule is the reader's own check, made before that
//!   call. A link at a folder above the package folder is the policy's to judge: it follows
//!   one that stays inside the root.
//! - **Read by path, not through the policy (an open gap).** The policy has no call that lists
//!   a folder and none that tells a folder from a file (it checks the kind of a folder target
//!   only when a project is opened). So three things are read with `std::fs` path calls,
//!   which do not go through the root capability the policy holds:
//!   - the entry names and entry types of an approved import root (`read_dir` at the root's
//!     canonical path);
//!   - the canonical path and the kind of the folder a handle names (`canonicalize` and
//!     `symlink_metadata`, right after `resolve_folder` accepted the handle; the canonical
//!     path must lie below the canonical root);
//!   - the entry names of a package folder (`read_dir` at that canonical path, right after
//!     the policy resolved the manifest in that folder).
//!
//!   A path call follows a link at every folder on its way. While no folder changes, these
//!   are the places the policy resolved. If a folder is swapped for a link while a package is
//!   read, the listing of the package folder or the kind check can be taken in another
//!   folder, also in one outside the approved root. No byte is read through such a call: a
//!   name is only text until the policy resolves it, a child of a root is resolved as a
//!   handle before it is read, and an entry the manifest does not list is named in an
//!   `integrity` error only after `resolve_folder` confirmed an entry of that name below the
//!   root ([`PackageSource::confirm`]). But the **verdict** can be wrong: a listing taken in
//!   another folder does not show an unlisted entry of the package folder, so a package that
//!   holds one can load, and can be listed `valid`. The leaf's Design asks for "directory
//!   listing through the bus file policy's resolved paths only"; that needs a folder target
//!   in `CORE.BUS.POL.FS` that lists and opens members through the held capability. Until
//!   then this half of the leaf is a partial build (the leaf's Open questions).
//! - The policy functions take a command definition to read `fs_effect` and the file
//!   parameters from. [`access_declaration`] is that declaration for package reads
//!   (`read_root`; `package`, a folder; `file`, with extensions `blob` and `json`). It is not a
//!   registry command: it is never registered, listed or dispatched.
//!
//! # Listing
//!
//! The packages of an import root are its direct child folders that hold a `template.json`;
//! folders below them are not searched. A folder is listed once its `template.json` was found:
//! opened by the policy, or present but not a plain file (then `invalid`). A folder whose
//! manifest the policy does not let be read, or that cannot be entered, is not listed: it was
//! not found to be a package.
//!
//! **Names without a handle.** A handle segment must be a plain name
//! (`fid_bus::policy::fs::plain_segment`: no trailing space or dot, no `~` before a digit, no
//! Windows device name, NFC text, and more), and no segment of a folder handle may start
//! `.fid-copy-`. A child folder of a root with any other name has no handle: it is neither
//! listed nor loadable, and the listing does not say that it was passed over. Inside a
//! package, an entry the manifest does not list is named in the `integrity` error only if the
//! policy confirms it. A link is not confirmed: if the first unlisted entry in name order is
//! one, the package is `integrity` (`unconfirmed`) on the folder (item `.`), without the name.
//! An entry whose name is not plain cannot be asked about: an unlisted entry with a plain name
//! is named in its place if there is one, else the package is `unconfirmed` on the folder.
//!
//! Roots are visited in ID order and folders in name order; the result is sorted by label,
//! then ID, then handle. A root that is not available is skipped unless `root` names it. More
//! than [`MAX_ROOT_ENTRIES`] entries of any kind in one root, or more than [`MAX_TEMPLATES`]
//! packages in all, is `validation/input_limit`, with or without `root`: the listing is whole
//! or it fails, it is never cut ([`ListLimits`]). Every listed package is fully verified,
//! blobs included; the call polls the cancel flag once before each folder it looks at, and
//! the loader polls it before and while it hashes each blob.
//!
//! Determinism D0 given the bytes below the import roots, which are an observed input.

use fid_bus::error::{
    BusError, CancelledReason, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason,
    ValidationReason,
};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::policy::fs::{
    check_raw_paths, is_handle, plain_segment, resolve, resolve_folder, FileHandle, ResolvedPath, Root, RootId,
    RootKind, Roots, HANDLE_PREFIX, MAX_REL_BYTES, MAX_ROOT_ID_BYTES,
};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_project::template_pkg::{
    listing_value, problem_reasons, sort_summaries, summarize, EntryName, Limits, PackageSource, SourceError, Template,
    TemplateError, ValidationKind, BLOB_EXTENSION, LIST_TEMPLATES, MANIFEST_FILE, PROBLEM_CODES,
};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;

const LIFECYCLE_SINCE: &str = "2026-12-01";
/// Most entries of one import root the listing looks at.
pub const MAX_ROOT_ENTRIES: usize = 65_536;
/// Most packages one listing returns.
pub const MAX_TEMPLATES: usize = 10_000;
/// The folder parameter of [`access_declaration`].
const PACKAGE_PARAM: &str = "package";
/// The file parameter of [`access_declaration`].
const FILE_PARAM: &str = "file";
/// Bytes a blob file name adds to a package handle: `/`, 64 hex digits, `.blob`.
const BLOB_NAME_ROOM: usize = 1 + 64 + 1 + BLOB_EXTENSION.len();
const ROOT_ID_PATTERN: &str = "^[a-z0-9][a-z0-9_-]{0,63}$";
const CREATED_PATTERN: &str = "^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn object(required: &[&str], properties: CValue) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", properties),
    ])
}

fn policy(reason: PolicyReason, what: &str) -> BusError {
    BusError::Policy(reason, Detail::new(what))
}

fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

fn input_limit(what: &str) -> BusError {
    BusError::Validation(ValidationReason::InputLimit, Detail::new(what))
}

fn cancelled() -> BusError {
    BusError::Cancelled(CancelledReason::Requested, Detail::new("the template read stopped on cancel"))
}

/// The detail of an I/O fault: the error kind only, since an OS message can hold a path.
fn io_kind(e: &io::Error) -> String {
    format!("file-system error: {:?}", e.kind())
}

// ------------------------------------------------------------------ errors

/// The bus error of a template load error. The bus catalogue is closed and has no `integrity`
/// code, so `integrity` is `validation/bad_artifact` (its reason for content whose digest
/// does not verify) with a detail that starts `integrity: <reason>: <item>`:
///
/// | Load error | Bus error |
/// |---|---|
/// | `validation` (`manifest_too_large`) | `validation/input_limit` |
/// | `validation` (`json`, `schema`) | `validation/schema` |
/// | `integrity` | `validation/bad_artifact` |
/// | `not_found` | `not_found/unknown_entity` |
/// | `access` | the file policy's own error, unchanged |
/// | `io` | `internal/storage` |
/// | `cancelled` | `cancelled/requested` |
/// | `internal` | `internal/invariant_violated` |
pub fn to_bus_error(e: &TemplateError) -> BusError {
    let d = Detail::new(&e.to_string());
    match e {
        TemplateError::Validation { kind: ValidationKind::TooLarge, .. } => {
            BusError::Validation(ValidationReason::InputLimit, d)
        }
        TemplateError::Validation { kind: ValidationKind::Json | ValidationKind::Schema, .. } => {
            BusError::Validation(ValidationReason::Schema, d)
        }
        TemplateError::Integrity { .. } => BusError::Validation(ValidationReason::BadArtifact, d),
        TemplateError::NotFound(_) => BusError::NotFound(NotFoundReason::UnknownEntity, d),
        TemplateError::Access { code, reason, detail } => BusError::from_wire(code, reason, detail)
            .unwrap_or_else(|| invariant("a template source reported an access error outside the bus catalogue")),
        TemplateError::Io(_) => BusError::Internal(InternalReason::Storage, d),
        TemplateError::Cancelled => cancelled(),
        TemplateError::Internal(_) => BusError::Internal(InternalReason::InvariantViolated, d),
    }
}

/// What a refused policy call means for one entry of a package.
fn source_error(e: &BusError) -> SourceError {
    let detail = e.detail().as_untrusted_str().to_string();
    match e {
        BusError::Precondition(PreconditionReason::False, _) => SourceError::Missing,
        // A link, a file with a second hard link, a folder or a special file: the entry is
        // there, but it is not a plain file of the package.
        BusError::Policy(PolicyReason::OutsideRoot | PolicyReason::BadHandle, _) => SourceError::NotPlain(detail),
        BusError::Policy(..) => {
            SourceError::Denied { code: e.code().as_str().to_string(), reason: e.reason().to_string(), detail }
        }
        _ => SourceError::Io(format!("{}/{}: {detail}", e.code(), e.reason())),
    }
}

// ------------------------------------------------------------------ the file-access declaration

/// The file-access declaration of package reads, in the form the bus file policy takes
/// (`fid_bus::policy::fs::resolve` and `resolve_folder` read `fs_effect` and the `path_like`
/// parameters from a command definition): `read_root`, a folder parameter `package`, and a
/// file parameter `file` that admits the extensions `blob` and `json`. Not a registry command:
/// it is on no surface and is never registered or collected into a manifest.
pub fn access_declaration() -> Result<CommandDef, DefError> {
    let path_like = |extensions: Option<&[&str]>| {
        let mut o = BTreeMap::new();
        o.insert("type".to_string(), text("string"));
        o.insert("path_like".to_string(), CValue::Bool(true));
        if let Some(list) = extensions {
            o.insert("x-extensions".to_string(), strs(list));
        }
        CValue::Obj(o)
    };
    CommandDef::from_value(obj([
        ("id", text("project.read_template")),
        ("major", CValue::Num(1.0)),
        ("title", text("Read template package")),
        ("description", text("File-access declaration of template package reads; not a registry command.")),
        (
            "params_schema",
            object(
                &[],
                obj([(FILE_PARAM, path_like(Some(&[BLOB_EXTENSION, "json"]))), (PACKAGE_PARAM, path_like(None))]),
            ),
        ),
        ("result_schema", obj([("type", text("object"))])),
        ("side_effect", text("R0")),
        ("mcp_projection", text("never")),
        ("determinism", text("D0")),
        ("idempotency", text("natural")),
        ("fs_effect", text("read_root")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", CValue::Arr(Vec::new())),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

// ------------------------------------------------------------------ the reader

/// Count limits of one listing. A caller can tighten a limit but never raise it above the
/// constants of this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListLimits {
    root_entries: usize,
    templates: usize,
}

impl ListLimits {
    /// [`MAX_ROOT_ENTRIES`] and [`MAX_TEMPLATES`].
    pub const DEFAULT: ListLimits = ListLimits { root_entries: MAX_ROOT_ENTRIES, templates: MAX_TEMPLATES };

    /// Limits no larger than the defaults: each argument is clamped to its constant.
    pub fn tighter(root_entries: usize, templates: usize) -> ListLimits {
        ListLimits { root_entries: root_entries.min(MAX_ROOT_ENTRIES), templates: templates.min(MAX_TEMPLATES) }
    }

    /// Most entries of one import root the listing looks at.
    pub fn root_entries(&self) -> usize {
        self.root_entries
    }

    /// Most packages one listing returns.
    pub fn templates(&self) -> usize {
        self.templates
    }
}

impl Default for ListLimits {
    fn default() -> ListLimits {
        ListLimits::DEFAULT
    }
}

/// Reads template packages below a snapshot of the approved roots (module docs).
pub struct TemplateReader {
    roots: Roots,
    access: CommandDef,
    limits: ListLimits,
}

impl fmt::Debug for TemplateReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TemplateReader").field("roots", &self.roots.len()).finish_non_exhaustive()
    }
}

/// One package folder behind the bus file policy: the [`PackageSource`] of
/// `fid_project::template_pkg`. Its `Debug` shows the handle only, never a path.
pub struct PolicySource<'a> {
    reader: &'a TemplateReader,
    principal: &'a Principal,
    handle: String,
    /// The OS-canonical path of the approved root when the source was opened.
    canonical_root: PathBuf,
    /// The OS-canonical path of the package folder when the source was opened: where entry
    /// names are read, and where a package file must lie. Never shown.
    folder: PathBuf,
}

impl fmt::Debug for PolicySource<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PolicySource").field("handle", &self.handle).finish_non_exhaustive()
    }
}

impl PolicySource<'_> {
    fn child(&self, name: &str) -> String {
        format!("{}/{name}", self.handle)
    }

    /// The policy's resolution of the package file `name`, refused unless it is the entry
    /// `name` of the package folder itself.
    ///
    /// The policy expands a link that stays inside the root (`CORE.BUS.POL.FS`, containment)
    /// and reports where the file really lies. A `template.json` or a blob file that is such a
    /// link is not a plain file of this package, and the folder of its target is not the
    /// package folder, so nothing may be read or listed there: [`SourceError::NotPlain`]. The
    /// folder part is compared after the OS made both sides canonical, so the spelling of the
    /// handle on a case-insensitive volume does not matter [unverified off Linux]; the last
    /// part must be the name the loader asked for. A folder part that cannot be made canonical
    /// (it changed since the policy resolved it) is refused the same way.
    fn resolve_file(&self, name: &str) -> Result<ResolvedPath, SourceError> {
        let resolved = resolve(self.principal, &self.reader.access, FILE_PARAM, &self.child(name), &self.reader.roots)
            .map_err(|e| source_error(&e))?;
        let rel = resolved.rel_path();
        let in_folder = rel
            .parent()
            .is_some_and(|parent| fs::canonicalize(self.canonical_root.join(parent)).is_ok_and(|p| p == self.folder));
        if in_folder && rel.file_name() == Some(OsStr::new(name)) {
            Ok(resolved)
        } else {
            Err(SourceError::NotPlain("the policy resolved the entry to another place than the package folder".into()))
        }
    }

    fn open_file(&self, name: &str) -> Result<Box<dyn Read + '_>, SourceError> {
        let file = self.resolve_file(name)?.open_read().map_err(|e| source_error(&e))?;
        Ok(Box::new(file))
    }
}

impl PackageSource for PolicySource<'_> {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn open_manifest(&self) -> Result<Box<dyn Read + '_>, SourceError> {
        self.open_file(MANIFEST_FILE)
    }

    /// The names in the package folder, read by path right after the policy resolved the
    /// manifest in it (module docs, "Read by path"). Nothing is opened and no entry type is
    /// read: what an entry is shows when the policy opens it. A folder in which the policy
    /// does not resolve `template.json` as its own plain file has no listing: `Missing`
    /// without one, `NotPlain` for a link, so the names of another folder are never returned
    /// for this one while the folders do not change.
    fn entries(&self, max: usize) -> Result<Vec<EntryName>, SourceError> {
        self.resolve_file(MANIFEST_FILE)?;
        let listing = fs::read_dir(&self.folder).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => SourceError::Missing,
            _ => SourceError::Io(io_kind(&e)),
        })?;
        let mut names = Vec::new();
        for entry in listing {
            let entry = entry.map_err(|e| SourceError::Io(io_kind(&e)))?;
            if names.len() >= max {
                return Err(SourceError::TooMany);
            }
            names.push(match entry.file_name().to_str() {
                Some(name) if plain_segment(name) => EntryName::Plain(name.to_string()),
                _ => EntryName::Other,
            });
        }
        Ok(names)
    }

    /// Whether the policy finds an entry `name` below the root in this folder: `resolve_folder`
    /// applies the lexical, containment and no-link rules and needs no extension, and it
    /// succeeds for any plain entry (it checks the entry's kind only when a project is opened).
    fn confirm(&self, name: &str) -> Result<bool, SourceError> {
        match resolve_folder(self.principal, &self.reader.access, PACKAGE_PARAM, &self.child(name), &self.reader.roots)
        {
            Ok(_) => Ok(true),
            Err(e @ BusError::Internal(..)) => Err(source_error(&e)),
            Err(_) => Ok(false),
        }
    }

    fn open_entry(&self, name: &str) -> Result<Box<dyn Read + '_>, SourceError> {
        self.open_file(name)
    }
}

impl TemplateReader {
    /// A reader over `roots`. Roots are an admin setting: nothing here adds or widens one.
    pub fn new(roots: Roots) -> Result<TemplateReader, BusError> {
        let access = access_declaration().map_err(|e| invariant(&format!("template access declaration: {e}")))?;
        Ok(TemplateReader { roots, access, limits: ListLimits::DEFAULT })
    }

    /// The same reader with these listing limits ([`ListLimits::tighter`]: never above the
    /// defaults).
    pub fn with_limits(mut self, limits: ListLimits) -> TemplateReader {
        self.limits = limits;
        self
    }

    /// The listing limits: [`ListLimits::DEFAULT`] unless tightened.
    pub fn limits(&self) -> ListLimits {
        self.limits
    }

    /// Resolves `handle` as a package folder for `principal`. Nothing is read yet.
    ///
    /// The handle text and its root are judged first, without a file-system call. A root that
    /// is not an import root is `bad_root` whatever it holds, so the answer does not show
    /// whether a folder exists in an export root, or whether the root is available.
    ///
    /// Errors: `policy` with reason `raw_path_refused` (a raw path from any principal but
    /// `human`), `bad_handle` (a raw path from a human, a malformed handle, or one too long
    /// for its blob files to be named), `bad_root` (the root is not configured, or is not an
    /// import root), `outside_root` (also when the folder is a link);
    /// `not_found/unknown_entity` when there is no such folder.
    pub fn open<'a>(&'a self, principal: &'a Principal, handle: &str) -> Result<PolicySource<'a>, BusError> {
        if !is_handle(handle) {
            check_raw_paths(principal, &self.access, &obj([(PACKAGE_PARAM, text(handle))]))?;
            return Err(policy(PolicyReason::BadHandle, "a template package is named by a root: handle"));
        }
        let parsed = FileHandle::parse(handle)?;
        if parsed.rel.to_string().len() + BLOB_NAME_ROOM > MAX_REL_BYTES {
            return Err(policy(PolicyReason::BadHandle, "the handle is too long to name the package's blob files"));
        }
        // `resolve_folder` takes a folder to open in an export root too, and it looks at the
        // file system: asked first, it would tell a folder that exists there from one that does
        // not. So the import-only rule is applied here, on the handle and the roots alone.
        match self.roots.get(&parsed.root).map(Root::kind) {
            Some(RootKind::Import) => {}
            Some(RootKind::Export) => {
                return Err(policy(PolicyReason::BadRoot, "template packages are read from import roots"))
            }
            None => return Err(policy(PolicyReason::BadRoot, "the root is not configured")),
        }
        resolve_folder(principal, &self.access, PACKAGE_PARAM, handle, &self.roots).map_err(|e| match e {
            BusError::Precondition(PreconditionReason::False, d) => {
                BusError::NotFound(NotFoundReason::UnknownEntity, d)
            }
            other => other,
        })?;
        // The policy resolved an entry that is not a link, but it checks the kind of a folder
        // target only when a project is opened, and it shows no path. So the folder's canonical
        // path and its kind are read by path here (module docs, "Read by path"): a handle to a
        // file is `not_found`, not a file-system fault of the first read. The canonical path
        // must lie strictly below the canonical root.
        let located = self.roots.get(&parsed.root).and_then(|root| {
            let canonical_root = fs::canonicalize(root.path()).ok()?;
            let mut path = canonical_root.clone();
            // Segment by segment: a canonical Windows path takes no `/` separator.
            path.extend(parsed.rel.segments());
            let folder = fs::canonicalize(path).ok()?;
            let below = folder.strip_prefix(&canonical_root).is_ok_and(|rest| !rest.as_os_str().is_empty());
            let is_folder = fs::symlink_metadata(&folder).is_ok_and(|entry| entry.is_dir());
            (below && is_folder).then_some((canonical_root, folder))
        });
        let Some((canonical_root, folder)) = located else {
            return Err(BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("the handle names no folder")));
        };
        Ok(PolicySource { reader: self, principal, handle: handle.to_string(), canonical_root, folder })
    }

    /// `Template::load` behind a handle (REQ-003, REQ-004): the verified package, or the bus
    /// error of the first failure ([`to_bus_error`]; `open`'s errors unchanged). A folder
    /// without `template.json` is `not_found/unknown_entity`.
    pub fn load(&self, principal: &Principal, handle: &str) -> Result<Template, BusError> {
        let source = self.open(principal, handle)?;
        Template::load(&source).map_err(|e| to_bus_error(&e))
    }

    /// `project.list_templates@1` (REQ-005; module docs, "Listing"). `stop` is the cancel flag.
    ///
    /// Errors: `validation/schema` (parameters), `policy/bad_root` (`root` is not a configured
    /// import root), `precondition/false` or `internal/storage` (the named root cannot be
    /// read), `validation/input_limit`, `cancelled/requested`.
    pub fn list(&self, principal: &Principal, params: &CValue, stop: &dyn Fn() -> bool) -> Result<CValue, BusError> {
        let named = root_param(params)?;
        let roots: Vec<&Root> = match &named {
            None => self.roots.iter().filter(|r| r.kind() == RootKind::Import).collect(),
            Some(id) => match self.roots.get(id) {
                Some(root) if root.kind() == RootKind::Import => vec![root],
                Some(_) => return Err(policy(PolicyReason::BadRoot, "templates are listed from import roots")),
                None => return Err(policy(PolicyReason::BadRoot, "the root is not configured")),
            },
        };
        let most = self.limits.templates;
        let mut found = Vec::new();
        for root in roots {
            let folders = match folder_names(root, self.limits.root_entries) {
                Ok(names) => names,
                // A root over the entry limit is an error also when no root is named: the
                // listing is whole or it fails, it is never cut.
                Err(e) if named.is_some() || is_input_limit(&e) => return Err(e),
                // A root that is not there now (an unplugged share) has no package to list.
                Err(_) => continue,
            };
            for folder in folders {
                if stop() {
                    return Err(cancelled());
                }
                let handle = format!("{HANDLE_PREFIX}{}/{folder}", root.id());
                // Not a folder the policy resolves below the root: not a package.
                let Ok(source) = self.open(principal, &handle) else { continue };
                match summarize(&source, &Limits::DEFAULT, stop) {
                    Ok(None) => {}
                    Ok(Some(_)) if found.len() >= most => {
                        return Err(input_limit(&format!("more than {most} template packages; name a root")));
                    }
                    Ok(Some(summary)) => found.push(summary),
                    Err(e) => return Err(to_bus_error(&e)),
                }
            }
        }
        sort_summaries(&mut found);
        Ok(listing_value(&found))
    }
}

fn is_input_limit(e: &BusError) -> bool {
    matches!(e, BusError::Validation(ValidationReason::InputLimit, _))
}

/// The optional `root` parameter: a root ID.
fn root_param(params: &CValue) -> Result<Option<RootId>, BusError> {
    let schema = |what: &str| BusError::Validation(ValidationReason::Schema, Detail::new(what));
    let CValue::Obj(o) = params else { return Err(schema("the parameters must be an object")) };
    if o.keys().any(|k| k != "root") {
        return Err(schema("the only parameter is root"));
    }
    match o.get("root") {
        None => Ok(None),
        Some(CValue::Str(s)) => RootId::new(s).map(Some).ok_or_else(|| schema("root must be a root ID")),
        Some(_) => Err(schema("root must be a string")),
    }
}

/// The names of the direct child folders of `root`, sorted: real folders only (a link is not
/// followed, so it is never a candidate) with plain names; a folder with any other name has
/// no handle and is passed over. Reads names and entry types by path (module docs, "Read by
/// path"); opens nothing. More than `most` entries of any kind is `validation/input_limit`.
fn folder_names(root: &Root, most: usize) -> Result<Vec<String>, BusError> {
    let unavailable =
        || BusError::Precondition(PreconditionReason::False, Detail::new("the approved root is not available"));
    let storage = |e: &io::Error| BusError::Internal(InternalReason::Storage, Detail::new(&io_kind(e)));
    let canonical_root = fs::canonicalize(root.path()).map_err(|_| unavailable())?;
    let mut names = Vec::new();
    for (seen, entry) in fs::read_dir(canonical_root).map_err(|e| storage(&e))?.enumerate() {
        if seen >= most {
            return Err(input_limit(&format!("root {} holds more than {most} entries", root.id())));
        }
        let entry = entry.map_err(|e| storage(&e))?;
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if let Some(name) = entry.file_name().to_str().filter(|n| plain_segment(n)) {
            names.push(name.to_string());
        }
    }
    names.sort();
    Ok(names)
}

// ------------------------------------------------------------------ handler

/// The bus handler of `project.list_templates@1` (R0): no event, the listing as its result.
pub struct ListTemplatesHandler {
    reader: TemplateReader,
}

impl ListTemplatesHandler {
    /// A handler over a snapshot of the approved roots.
    pub fn new(roots: Roots) -> Result<ListTemplatesHandler, BusError> {
        TemplateReader::new(roots).map(|reader| ListTemplatesHandler { reader })
    }
}

impl fmt::Debug for ListTemplatesHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListTemplatesHandler").field("reader", &self.reader).finish()
    }
}

impl Handler for ListTemplatesHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let stop = || ctx.cancel().is_cancelled();
        if stop() {
            return Err(HandlerError::Cancelled);
        }
        match self.reader.list(ctx.principal(), params.value(), &stop) {
            Ok(result) => Ok((Vec::new(), Some(result))),
            Err(BusError::Cancelled(..)) => Err(HandlerError::Cancelled),
            Err(e) => Err(HandlerError::Refused(e)),
        }
    }
}

/// Registers the handler of `project.list_templates@1` with its definition. A handler already
/// in `set` is `internal/invariant_violated`.
pub fn register(set: &mut HandlerSet, roots: Roots) -> Result<(), BusError> {
    let def = list_templates_def().map_err(|e| invariant(&format!("template definitions: {e}")))?;
    set.register(def, Box::new(ListTemplatesHandler::new(roots)?))
}

// ------------------------------------------------------------------ definitions

fn untrusted_text_schema(description: &str) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["text", "untrusted"])),
        ("description", text(description)),
        (
            "properties",
            obj([
                ("text", obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))])),
                ("untrusted", obj([("type", text("boolean")), ("const", CValue::Bool(true))])),
            ]),
        ),
    ])
}

fn nullable(schema: CValue) -> CValue {
    obj([("anyOf", CValue::Arr(vec![obj([("type", text("null"))]), schema]))])
}

/// The `result_schema` of `project.list_templates@1`: what `TemplateSummary::to_value` writes.
pub fn template_list_schema() -> CValue {
    let one_of = |values: &[&str], description: &str| {
        obj([("type", text("string")), ("enum", strs(values)), ("description", text(description))])
    };
    let detail = "A sentence about the failure, written by the reader; it never quotes package text.";
    let item = "The first failing item: an entry name of the package folder, or `.` for the folder \
                (untrusted text).";
    let problem = object(
        &["code", "detail", "item", "reason"],
        obj([
            ("code", one_of(&PROBLEM_CODES, "Which check failed.")),
            ("detail", obj([("type", text("string")), ("description", text(detail))])),
            ("item", nullable(untrusted_text_schema(item))),
            ("reason", one_of(&problem_reasons(), "The failed rule.")),
        ]),
    );
    let summary = object(
        &["created", "handle", "id", "label", "problem", "status"],
        obj([
            (
                "created",
                obj([
                    ("type", strs(&["string", "null"])),
                    ("pattern", text(CREATED_PATTERN)),
                    (
                        "description",
                        text("Creation time from the manifest (UTC), or null when the manifest was not accepted."),
                    ),
                ]),
            ),
            (
                "handle",
                obj([
                    ("type", text("string")),
                    ("maxLength", CValue::Num((HANDLE_PREFIX.len() + MAX_ROOT_ID_BYTES + 1 + MAX_REL_BYTES) as f64)),
                    ("x-untrusted", CValue::Bool(true)),
                    (
                        "description",
                        text("Handle of the package folder in its import root; the folder name is content."),
                    ),
                ]),
            ),
            (
                "id",
                obj([
                    ("type", strs(&["string", "null"])),
                    ("pattern", text(Digest::PATTERN)),
                    (
                        "description",
                        text("Template ID: the SHA-256 of the manifest, or null when the manifest was not accepted."),
                    ),
                ]),
            ),
            ("label", nullable(untrusted_text_schema("Template label (untrusted text)."))),
            ("problem", nullable(problem)),
            (
                "status",
                obj([
                    ("type", text("string")),
                    ("enum", strs(&["valid", "invalid"])),
                    ("description", text("`invalid` when the package fails its integrity or schema check.")),
                ]),
            ),
        ]),
    );
    object(
        &["templates"],
        obj([(
            "templates",
            obj([
                ("type", text("array")),
                ("maxItems", CValue::Num(MAX_TEMPLATES as f64)),
                ("items", summary),
                ("description", text("Template packages sorted by label, then ID, then handle.")),
            ]),
        )]),
    )
}

/// The registry definition of `project.list_templates@1` (R0, D0, `fs_effect: read_root`).
pub fn list_templates_def() -> Result<CommandDef, DefError> {
    let params = object(
        &[],
        obj([(
            "root",
            obj([
                ("type", text("string")),
                ("pattern", text(ROOT_ID_PATTERN)),
                ("description", text("Optional ID of one approved import root; all import roots when omitted.")),
            ]),
        )]),
    );
    CommandDef::from_value(obj([
        ("id", text(LIST_TEMPLATES)),
        ("major", CValue::Num(1.0)),
        ("title", text("List templates")),
        (
            "description",
            text(
                "Lists the template packages in the approved import roots with handle, ID, label and creation \
                 time, sorted by label then ID; a package that fails its integrity or schema check is listed \
                 as invalid.",
            ),
        ),
        ("params_schema", params),
        ("result_schema", template_list_schema()),
        ("side_effect", text("R0")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("natural")),
        ("fs_effect", text("read_root")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

/// The one command definition of `CORE.PRJ.TPL.PKG`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![list_templates_def()?])
}
