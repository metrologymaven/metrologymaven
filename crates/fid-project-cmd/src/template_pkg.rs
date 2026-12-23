//! Template package bus integration and `project.list_templates@1` command
//! (`CORE.PRJ.TPL.PKG`, bus/policy/registry half; pure format, validation and streaming digest
//! verification live in `fid_project::template_pkg`).
//!
//! - [`ReadFolderPackage`]: adapts a capability-held [`ReadFolder`] from `fid-bus::policy::fs`
//!   (D-058) to [`PackageSource`] without ever exposing or retaining derived OS paths.
//! - [`load_template`], [`load_template_expected`], [`open_and_load_template`]: verify a
//!   template package through the bus file policy and map failures via [`to_bus_error`].
//! - [`list_templates_def`] / [`command_defs`]: `project.list_templates@1` (`R0`, `D0`,
//!   `fs_effect: read_root`, `mcp_projection: exposed`, `undo: not_undoable`, CLI
//!   `fid project list-templates`, MCP `project_list_templates`).
//! - [`list_templates`], [`ListTemplatesHandler`], [`register_template_pkg`]: enumerate direct
//!   child folders of approved import roots via [`resolve_root_folders`], isolating per-root
//!   errors when listing all roots, sorting by `(label, id, handle)` and marking packages that
//!   fail integrity or validation as `invalid`.

use fid_bus::error::{
    BusError, CancelledReason, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason,
    ValidationReason,
};
use fid_bus::handler::{CancelToken, Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus::policy::fs::{
    resolve_read_folder, resolve_root_folders, EntryKind, ReadFolder, Root, RootFolders, RootId, RootKind, Roots,
    MAX_FOLDER_ENTRIES,
};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_project::template_pkg::{
    sort_summaries, truncate_summary_error, LoadLimits, PackageEntry, PackageEntryKind, PackageListing, PackageSource,
    Template, TemplateError, TemplateStatus, TemplateSummary, LIST_TEMPLATES, MAX_SUMMARY_ERROR_CHARS,
};
use fid_project::Untrusted;
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::sync::Arc;

const LIFECYCLE_SINCE: &str = "2026-12-14";
const MAX_ROOT_ERRORS: usize = 256;

// ------------------------------------------------------------------ ReadFolder adapter

/// Adapts a capability-held [`ReadFolder`] to [`PackageSource`] without leaking any OS path.
pub struct ReadFolderPackage<'a>(pub &'a ReadFolder);

impl fmt::Debug for ReadFolderPackage<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadFolderPackage").field("handle", &self.0.handle()).finish_non_exhaustive()
    }
}

fn map_entry_kind(kind: EntryKind) -> PackageEntryKind {
    match kind {
        EntryKind::File => PackageEntryKind::File,
        EntryKind::Folder => PackageEntryKind::Folder,
        EntryKind::Link => PackageEntryKind::Link,
        EntryKind::Other => PackageEntryKind::Other,
    }
}

fn from_bus_list_error(err: BusError) -> TemplateError {
    match err {
        BusError::Validation(ValidationReason::InputLimit, detail) => {
            TemplateError::Validation(format!("input_limit: {}", detail.as_untrusted_str()))
        }
        BusError::Precondition(PreconditionReason::False, _) => {
            TemplateError::NotFound("template package folder is not available".to_string())
        }
        BusError::Policy(reason, detail) => TemplateError::Policy {
            code: "policy".to_string(),
            reason: reason.as_str().to_string(),
            detail: detail.as_untrusted_str().to_string(),
        },
        BusError::Internal(InternalReason::Storage, _) => {
            TemplateError::Io("storage error listing template package".to_string())
        }
        other => TemplateError::Policy {
            code: other.code().as_str().to_string(),
            reason: other.reason().to_string(),
            detail: other.detail().as_untrusted_str().to_string(),
        },
    }
}

fn from_bus_open_error(name: &str, err: BusError) -> TemplateError {
    match err {
        BusError::Precondition(PreconditionReason::False, _) => TemplateError::NotFound(format!("{name} is missing")),
        BusError::Validation(ValidationReason::InputLimit, detail) => {
            TemplateError::Validation(format!("input_limit: {}", detail.as_untrusted_str()))
        }
        BusError::Policy(reason, detail) => TemplateError::Policy {
            code: "policy".to_string(),
            reason: reason.as_str().to_string(),
            detail: detail.as_untrusted_str().to_string(),
        },
        BusError::Internal(InternalReason::Storage, _) => TemplateError::Io(format!("storage error opening {name}")),
        other => TemplateError::Policy {
            code: other.code().as_str().to_string(),
            reason: other.reason().to_string(),
            detail: other.detail().as_untrusted_str().to_string(),
        },
    }
}

impl PackageSource for ReadFolderPackage<'_> {
    fn handle(&self) -> &str {
        self.0.handle()
    }

    fn list(&self, limit: usize) -> Result<PackageListing, TemplateError> {
        let listing = self.0.list(limit).map_err(from_bus_list_error)?;
        let entries = listing
            .entries()
            .iter()
            .map(|e| PackageEntry {
                name: Untrusted::new(e.name().as_untrusted().clone()),
                kind: map_entry_kind(e.kind()),
            })
            .collect();
        Ok(PackageListing { entries, unnamed: listing.unnamed() })
    }

    fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
        let file = self.0.open_file(name).map_err(|e| from_bus_open_error(name, e))?;
        Ok(Box::new(file))
    }
}

// ------------------------------------------------------------------ template loading & error mapping

/// Loads and verifies a template package through an already-opened [`ReadFolder`] capability.
pub fn load_template(folder: &ReadFolder) -> Result<Template, TemplateError> {
    Template::load(&ReadFolderPackage(folder))
}

/// Loads and verifies a template package through `folder`, asserting its ID equals `expected_id`.
pub fn load_template_expected(folder: &ReadFolder, expected_id: Digest) -> Result<Template, TemplateError> {
    Template::load_expected(&ReadFolderPackage(folder), expected_id)
}

/// Loads and verifies a template package through `folder` under explicit [`LoadLimits`].
pub fn load_template_with_limits(
    folder: &ReadFolder,
    expected_id: Option<Digest>,
    limits: LoadLimits,
) -> Result<Template, TemplateError> {
    Template::load_with_limits(&ReadFolderPackage(folder), expected_id, limits)
}

/// Resolves a folder handle parameter through `fid-bus::policy::fs::resolve_read_folder`, opens
/// the folder read-only, and verifies the template package, mapping failures to [`BusError`].
pub fn open_and_load_template(
    principal: &Principal,
    def: &CommandDef,
    param: &str,
    value: &str,
    roots: &Roots,
) -> Result<Template, BusError> {
    let target = resolve_read_folder(principal, def, param, value, roots)?;
    let folder = target.open_read()?;
    load_template(&folder).map_err(|e| to_bus_error(&e))
}

/// Maps every [`TemplateError`] strictly onto the closed 12-code [`BusError`] catalogue.
///
/// - `Integrity` -> `validation/bad_artifact` with detail prefixed `"integrity: ..."`
/// - `Validation` -> `validation/input_limit` (when an input budget was exceeded) or `validation/schema`
/// - `NotFound` -> `not_found/unknown_entity`
/// - `Policy` -> exact wire `BusError` code/reason (fallback `policy/outside_root`)
/// - `Io` -> `internal/storage`
/// - `Cancelled` -> `cancelled/requested`
pub fn to_bus_error(e: &TemplateError) -> BusError {
    match e {
        TemplateError::Integrity { .. } => {
            BusError::Validation(ValidationReason::BadArtifact, Detail::new(&e.to_string()))
        }
        TemplateError::Validation(msg) => {
            if e.is_input_limit() {
                BusError::Validation(ValidationReason::InputLimit, Detail::new(msg))
            } else {
                BusError::Validation(ValidationReason::Schema, Detail::new(msg))
            }
        }
        TemplateError::NotFound(msg) => BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(msg)),
        TemplateError::Policy { code, reason, detail } => BusError::from_wire(code, reason, detail)
            .unwrap_or_else(|| BusError::Policy(PolicyReason::OutsideRoot, Detail::new(detail))),
        TemplateError::Io(msg) => BusError::Internal(InternalReason::Storage, Detail::new(msg)),
        TemplateError::Cancelled => cancelled_err(),
    }
}

// ------------------------------------------------------------------ roots source & listing

/// Supplies the configured [`Roots`] to [`ListTemplatesHandler`].
pub trait RootsSource: Send + Sync {
    fn roots(&self) -> Result<Roots, BusError>;
}

/// Static in-memory [`RootsSource`].
#[derive(Debug, Clone, Default)]
pub struct StaticRoots(pub Roots);

impl RootsSource for StaticRoots {
    fn roots(&self) -> Result<Roots, BusError> {
        Ok(self.0.clone())
    }
}

fn invariant(msg: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(msg))
}

fn cancelled_err() -> BusError {
    BusError::Cancelled(CancelledReason::Requested, Detail::new("listing cancelled"))
}

fn aggregate_limit_err() -> BusError {
    BusError::Validation(ValidationReason::InputLimit, Detail::new("template listing exceeds maximum aggregate limit"))
}

fn extension_refused_err() -> BusError {
    BusError::Policy(PolicyReason::ExtensionRefused, Detail::new("root extension policy forbids template.json"))
}

fn root_allows_json(root: &Root) -> bool {
    root.extensions().is_none_or(|exts| exts.iter().any(|e| e.as_str() == "json"))
}

fn root_error_value(root: &str, err: &BusError) -> CValue {
    obj([("code", text(err.code().as_str())), ("reason", text(err.reason())), ("root", text(root))])
}

enum ScanStop {
    AggregateLimit,
    Cancelled,
    Root(BusError),
}

fn scan_root_folders(
    rf: &RootFolders,
    cancel: &CancelToken,
    templates: &mut Vec<TemplateSummary>,
    max_templates: usize,
) -> Result<usize, ScanStop> {
    if cancel.is_cancelled() {
        return Err(ScanStop::Cancelled);
    }
    let listing = rf.list(MAX_FOLDER_ENTRIES).map_err(ScanStop::Root)?;
    let root_id = rf.root().as_str();
    for entry in listing.entries() {
        if cancel.is_cancelled() {
            return Err(ScanStop::Cancelled);
        }
        let name = entry.name().as_untrusted().as_str();
        match rf.open(name) {
            Ok(folder) => {
                let stop = || cancel.is_cancelled();
                let probed = Template::probe_summary_until(&ReadFolderPackage(&folder), LoadLimits::default(), &stop);
                if let Some(summary) = probed.map_err(|_| ScanStop::Cancelled)? {
                    if templates.len() >= max_templates {
                        return Err(ScanStop::AggregateLimit);
                    }
                    templates.push(summary);
                }
            }
            Err(BusError::Precondition(PreconditionReason::False, _)) => {
                // Child folder vanished concurrently after listing.
            }
            Err(err) => {
                // Entry could not be safely opened (e.g. swapped to a link or reparse point).
                // Format only `code/reason` so no derived OS path can ever leak.
                if templates.len() >= max_templates {
                    return Err(ScanStop::AggregateLimit);
                }
                templates.push(TemplateSummary {
                    handle: Untrusted::new(format!("root:{root_id}/{name}")),
                    id: None,
                    label: None,
                    created: None,
                    status: TemplateStatus::Invalid,
                    error: Some(Untrusted::new(truncate_summary_error(&format!("{err}")))),
                });
            }
        }
    }
    Ok(listing.unnamed())
}

/// Executes `project.list_templates@1` (`REQ-CORE.PRJ.TPL.PKG-005`, `AC-3`, `D-058`).
///
/// - When `params.root` is provided, resolves that single root via [`resolve_root_folders`],
///   refusing malformed, unconfigured, or export roots with `policy/bad_root` before any FS call
///   and non-JSON extension-restricted import roots with `policy/extension_refused`.
/// - When `params.root` is omitted, enumerates every configured `RootKind::Import` root in
///   sorted `RootId` order, recording any per-root error in `root_errors` without aborting the
///   other import roots, while enforcing the cross-root aggregate [`MAX_FOLDER_ENTRIES`] cap
///   without truncating (`D-058`).
/// - Returns `{ templates, unnamed_folders, root_errors }` sorted by `(label, id, handle)`.
pub fn list_templates(roots: &Roots, params: &CValue, cancel: &CancelToken) -> Result<CValue, BusError> {
    list_templates_with_limit(roots, params, cancel, MAX_FOLDER_ENTRIES)
}

/// Like [`list_templates`] with an explicit cross-root `max_templates` bound, clamped to
/// [`MAX_FOLDER_ENTRIES`] (`65,536`, matching `result_schema.properties.templates.maxItems`).
pub fn list_templates_with_limit(
    roots: &Roots,
    params: &CValue,
    cancel: &CancelToken,
    max_templates: usize,
) -> Result<CValue, BusError> {
    if cancel.is_cancelled() {
        return Err(cancelled_err());
    }
    let max_templates = max_templates.min(MAX_FOLDER_ENTRIES);
    let CValue::Obj(map) = params else {
        return Err(BusError::Validation(ValidationReason::Schema, Detail::new("params must be a JSON object")));
    };
    for key in map.keys() {
        if key != "root" {
            let safe: String = key.chars().take(64).filter(|c| c.is_ascii_graphic()).collect();
            return Err(BusError::Validation(
                ValidationReason::Schema,
                Detail::new(&format!("unknown parameter {safe:?}")),
            ));
        }
    }
    let requested_root = match map.get("root") {
        None => None,
        Some(CValue::Str(s)) => Some(s.as_str()),
        Some(_) => {
            return Err(BusError::Validation(ValidationReason::Schema, Detail::new("root parameter must be a string")));
        }
    };

    let def = list_templates_def().map_err(|e| invariant(&format!("template_pkg command def: {e}")))?;
    let mut templates: Vec<TemplateSummary> = Vec::new();
    let mut root_errors: Vec<CValue> = Vec::new();
    let mut unnamed_folders: usize = 0;

    if let Some(root_id) = requested_root {
        // Check extension policy only for configured Import roots so malformed, unknown, and
        // export roots always go through `resolve_root_folders` and fail with `policy/bad_root`
        // before any FS call, while non-JSON import roots fail with `policy/extension_refused`
        // before opening the directory (consistent with multi-root listing and D-058).
        if let Some(root) = RootId::new(root_id).and_then(|id| roots.get(&id)) {
            if root.kind() == RootKind::Import && !root_allows_json(root) {
                return Err(extension_refused_err());
            }
        }
        let rf = resolve_root_folders(&def, root_id, roots)?;
        unnamed_folders = match scan_root_folders(&rf, cancel, &mut templates, max_templates) {
            Ok(unnamed) => unnamed,
            Err(ScanStop::Cancelled) => return Err(cancelled_err()),
            Err(ScanStop::AggregateLimit) => return Err(aggregate_limit_err()),
            Err(ScanStop::Root(err)) => return Err(err),
        };
    } else {
        roots.check_usable()?;
        for root in roots.iter().filter(|r| r.kind() == RootKind::Import && !r.is_not_made_yet()) {
            if cancel.is_cancelled() {
                return Err(cancelled_err());
            }
            let rid = root.id().as_str();
            if !root_allows_json(root) {
                if root_errors.len() < MAX_ROOT_ERRORS {
                    root_errors.push(root_error_value(rid, &extension_refused_err()));
                }
                continue;
            }
            let rf = match resolve_root_folders(&def, rid, roots) {
                Ok(rf) => rf,
                Err(err) => {
                    if root_errors.len() < MAX_ROOT_ERRORS {
                        root_errors.push(root_error_value(rid, &err));
                    }
                    continue;
                }
            };
            match scan_root_folders(&rf, cancel, &mut templates, max_templates) {
                Ok(unnamed) => {
                    unnamed_folders = unnamed_folders.saturating_add(unnamed);
                }
                Err(ScanStop::Cancelled) => {
                    return Err(cancelled_err());
                }
                Err(ScanStop::AggregateLimit) => {
                    return Err(aggregate_limit_err());
                }
                Err(ScanStop::Root(err)) => {
                    if root_errors.len() < MAX_ROOT_ERRORS {
                        root_errors.push(root_error_value(rid, &err));
                    }
                }
            }
        }
    }

    sort_summaries(&mut templates);

    Ok(obj([
        ("root_errors", CValue::Arr(root_errors)),
        ("templates", CValue::Arr(templates.iter().map(TemplateSummary::to_value).collect())),
        ("unnamed_folders", CValue::Num(unnamed_folders as f64)),
    ]))
}

// ------------------------------------------------------------------ bus handler

/// Bus handler for `project.list_templates@1` (`R0`, `D0`, `fs_effect: read_root`).
pub struct ListTemplatesHandler {
    roots: Arc<dyn RootsSource>,
}

impl ListTemplatesHandler {
    pub fn new(roots: Arc<dyn RootsSource>) -> Self {
        Self { roots }
    }
}

impl fmt::Debug for ListTemplatesHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListTemplatesHandler").finish_non_exhaustive()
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
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let roots = self.roots.roots()?;
        let result = match list_templates(&roots, params.value(), ctx.cancel()) {
            Ok(v) => v,
            Err(BusError::Cancelled(..)) => return Err(HandlerError::Cancelled),
            Err(e) => return Err(HandlerError::Refused(e)),
        };
        Ok((Vec::new(), Some(result)))
    }
}

/// Registers `project.list_templates@1` into `set` backed by `roots`.
pub fn register_template_pkg(set: &mut HandlerSet, roots: &Arc<dyn RootsSource>) -> Result<(), BusError> {
    let def = list_templates_def().map_err(|e| invariant(&format!("template_pkg definition: {e}")))?;
    set.register(def, Box::new(ListTemplatesHandler::new(Arc::clone(roots))))?;
    Ok(())
}

// ------------------------------------------------------------------ registry definition

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    let mut m = BTreeMap::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    CValue::Obj(m)
}

/// Registry definition for `project.list_templates@1` (`R0`, `D0`, `fs_effect: read_root`,
/// CLI `fid project list-templates`, MCP `project_list_templates`).
pub fn list_templates_def() -> Result<CommandDef, DefError> {
    let params_schema = obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([(
                "root",
                obj([
                    ("type", text("string")),
                    ("minLength", CValue::Num(1.0)),
                    ("maxLength", CValue::Num(64.0)),
                    (
                        "description",
                        text("Optional approved import root ID; omit to list all configured import roots."),
                    ),
                ]),
            )]),
        ),
    ]);

    let summary_schema = obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["created", "error", "handle", "id", "label", "status"])),
        (
            "properties",
            obj([
                (
                    "handle",
                    obj([
                        ("type", text("string")),
                        ("x-untrusted", CValue::Bool(true)),
                        ("description", text("Opaque template package handle (`root:<root_id>/<name>`).")),
                    ]),
                ),
                (
                    "id",
                    obj([
                        ("type", strs(&["string", "null"])),
                        ("pattern", text(Digest::PATTERN)),
                        ("description", text("SHA-256 digest of canonical template.json, or null when unreadable.")),
                    ]),
                ),
                (
                    "label",
                    obj([
                        ("type", strs(&["string", "null"])),
                        ("x-untrusted", CValue::Bool(true)),
                        ("description", text("Untrusted template label, or null when unreadable.")),
                    ]),
                ),
                (
                    "created",
                    obj([
                        ("type", strs(&["string", "null"])),
                        ("description", text("RFC 3339 UTC creation timestamp, or null when unreadable.")),
                    ]),
                ),
                (
                    "status",
                    obj([
                        ("type", text("string")),
                        ("enum", strs(&["valid", "invalid"])),
                        ("description", text("Integrity and validation verdict for this package.")),
                    ]),
                ),
                (
                    "error",
                    obj([
                        ("type", strs(&["string", "null"])),
                        ("maxLength", CValue::Num(MAX_SUMMARY_ERROR_CHARS as f64)),
                        ("x-untrusted", CValue::Bool(true)),
                        ("description", text("First failure diagnostic when status is invalid, else null.")),
                    ]),
                ),
            ]),
        ),
    ]);

    let root_error_schema = obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["code", "reason", "root"])),
        (
            "properties",
            obj([
                ("root", obj([("type", text("string")), ("description", text("Import root ID that failed."))])),
                ("code", obj([("type", text("string")), ("description", text("Bus error code."))])),
                ("reason", obj([("type", text("string")), ("description", text("Bus error reason."))])),
            ]),
        ),
    ]);

    let result_schema = obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["root_errors", "templates", "unnamed_folders"])),
        (
            "properties",
            obj([
                (
                    "templates",
                    obj([
                        ("type", text("array")),
                        ("maxItems", CValue::Num(MAX_FOLDER_ENTRIES as f64)),
                        ("items", summary_schema),
                        (
                            "description",
                            text("Template packages found in approved import roots, sorted by label then ID."),
                        ),
                    ]),
                ),
                (
                    "unnamed_folders",
                    obj([
                        ("type", text("integer")),
                        ("minimum", CValue::Num(0.0)),
                        (
                            "description",
                            text("Count of direct child folders skipped because their names are not handle-safe."),
                        ),
                    ]),
                ),
                (
                    "root_errors",
                    obj([
                        ("type", text("array")),
                        ("maxItems", CValue::Num(MAX_ROOT_ERRORS as f64)),
                        ("items", root_error_schema),
                        (
                            "description",
                            text("Per-root errors encountered while listing across multiple import roots."),
                        ),
                    ]),
                ),
            ]),
        ),
    ]);

    CommandDef::from_value(obj([
        ("id", text(LIST_TEMPLATES)),
        ("major", CValue::Num(1.0)),
        ("title", text("List templates")),
        (
            "description",
            text("Lists template packages found in approved import roots, sorted by label then ID, marking packages that fail integrity or validation as invalid."),
        ),
        ("params_schema", params_schema),
        ("result_schema", result_schema),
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

/// Registry definitions owned by `CORE.PRJ.TPL.PKG` (`project.list_templates@1`).
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![list_templates_def()?])
}
