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
//! `human`, `bad_handle` here for a human.
//!
//! - **Every byte** is read from a file the policy resolved and opened
//!   (`resolve`, `ResolvedPath::open_read`): held root capability, no link followed at the
//!   file, no file with a second hard link, containment in the root. A blob file is
//!   `<64 hex>.blob` and the manifest `template.json`, because the policy opens no file without
//!   a declared extension.
//! - **The folder handle** is checked by `resolve_folder` (lexical rules, configured root,
//!   containment, no link at the folder itself). The policy checks what kind of entry a folder
//!   target is only when a project is opened, so one `std::fs::symlink_metadata` call on the
//!   resolved handle tells a folder from a file (`not_found` for a file).
//! - **Names.** The policy has no call that lists a folder. Entry names are read with
//!   `std::fs::read_dir` at two places only: an approved import root's own path, and the folder
//!   the policy resolved the manifest in (`ResolvedPath::rel_path`, link-free, below the root).
//!   A listing opens nothing and follows nothing: a name is only text until the policy
//!   resolves it. A child of a root is a candidate only if it is a real folder (never a link)
//!   with a plain name, and it is then resolved as a handle; a package file is opened as
//!   above; an entry the manifest does not list is named in an `integrity` error only after
//!   `resolve_folder` confirmed an entry of that name below the root
//!   ([`PackageSource::confirm`]). So no name and no byte from outside an approved root reaches
//!   a result or an error, even if a folder is swapped for a link between two steps.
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
//! not found to be a package. Roots are visited in ID order and folders in name order; the
//! result is sorted by label, then ID, then handle. A root that is not available is skipped
//! unless `root` names it. More than [`MAX_ROOT_ENTRIES`] entries in a root or
//! [`MAX_TEMPLATES`] packages in all is `validation/input_limit`, never a silently cut list.
//! Every listed package is fully verified, blobs included; the call polls the cancel flag.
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
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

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

/// Reads template packages below a snapshot of the approved roots (module docs).
pub struct TemplateReader {
    roots: Roots,
    access: CommandDef,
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
    root: RootId,
    handle: String,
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

    /// The policy's resolution of the package file `name`.
    fn resolve_file(&self, name: &str) -> Result<ResolvedPath, BusError> {
        resolve(self.principal, &self.reader.access, FILE_PARAM, &self.child(name), &self.reader.roots)
    }

    fn open_file(&self, name: &str) -> Result<Box<dyn Read + '_>, SourceError> {
        let file = self.resolve_file(name).and_then(|p| p.open_read()).map_err(|e| source_error(&e))?;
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

    /// The names in the folder the policy resolves the manifest in (module docs, "Names").
    /// Nothing is opened and no entry type is read: what an entry is shows when the policy
    /// opens it.
    fn entries(&self, max: usize) -> Result<Vec<EntryName>, SourceError> {
        let manifest = self.resolve_file(MANIFEST_FILE).map_err(|e| source_error(&e))?;
        let root = self.reader.roots.get(&self.root).ok_or(SourceError::Missing)?;
        let canonical_root = fs::canonicalize(root.path()).map_err(|e| SourceError::Io(io_kind(&e)))?;
        let folder = canonical_root.join(manifest.rel_path().parent().unwrap_or(Path::new("")));
        let listing = fs::read_dir(folder).map_err(|e| match e.kind() {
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
        Ok(TemplateReader { roots, access })
    }

    /// Resolves `handle` as a package folder for `principal`. Nothing is read yet.
    ///
    /// Errors: `policy` with reason `raw_path_refused` (a raw path from any principal but
    /// `human`), `bad_handle` (a raw path from a human, a malformed handle, or one too long
    /// for its blob files to be named), `bad_root`, `outside_root` (also when the folder is a
    /// link); `not_found/unknown_entity` when there is no such folder.
    pub fn open<'a>(&'a self, principal: &'a Principal, handle: &str) -> Result<PolicySource<'a>, BusError> {
        if !is_handle(handle) {
            check_raw_paths(principal, &self.access, &obj([(PACKAGE_PARAM, text(handle))]))?;
            return Err(policy(PolicyReason::BadHandle, "a template package is named by a root: handle"));
        }
        let parsed = FileHandle::parse(handle)?;
        if parsed.rel.to_string().len() + BLOB_NAME_ROOM > MAX_REL_BYTES {
            return Err(policy(PolicyReason::BadHandle, "the handle is too long to name the package's blob files"));
        }
        resolve_folder(principal, &self.access, PACKAGE_PARAM, handle, &self.roots).map_err(|e| match e {
            BusError::Precondition(PreconditionReason::False, d) => {
                BusError::NotFound(NotFoundReason::UnknownEntity, d)
            }
            other => other,
        })?;
        // The policy resolved an entry that is not a link, but it checks the kind of a folder
        // target only when a project is opened: tell a folder from a file here, so a handle
        // to a file is `not_found` and not a file-system fault of the first read.
        let is_folder = self.roots.get(&parsed.root).is_some_and(|root| {
            fs::canonicalize(root.path())
                .and_then(|mut path| {
                    // Segment by segment: a canonical Windows path takes no `/` separator.
                    path.extend(parsed.rel.segments());
                    fs::symlink_metadata(path)
                })
                .is_ok_and(|entry| entry.is_dir())
        });
        if !is_folder {
            return Err(BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("the handle names no folder")));
        }
        Ok(PolicySource { reader: self, principal, root: parsed.root, handle: handle.to_string() })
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
        let mut found = Vec::new();
        for root in roots {
            let folders = match folder_names(root) {
                Ok(names) => names,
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
                    Ok(Some(_)) if found.len() >= MAX_TEMPLATES => {
                        return Err(input_limit(&format!("more than {MAX_TEMPLATES} template packages; name a root")));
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
/// followed, so it is never a candidate) with plain names. Reads names and entry types;
/// opens nothing.
fn folder_names(root: &Root) -> Result<Vec<String>, BusError> {
    let unavailable =
        || BusError::Precondition(PreconditionReason::False, Detail::new("the approved root is not available"));
    let storage = |e: &io::Error| BusError::Internal(InternalReason::Storage, Detail::new(&io_kind(e)));
    let canonical_root = fs::canonicalize(root.path()).map_err(|_| unavailable())?;
    let mut names = Vec::new();
    for (seen, entry) in fs::read_dir(canonical_root).map_err(|e| storage(&e))?.enumerate() {
        if seen >= MAX_ROOT_ENTRIES {
            return Err(input_limit(&format!("root {} holds more than {MAX_ROOT_ENTRIES} entries", root.id())));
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
