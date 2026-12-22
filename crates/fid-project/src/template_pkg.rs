//! Template package format (schema version 1), digest, integrity verification and summary sorting.
//! Spec node `CORE.PRJ.TPL.PKG` (`REQ-001`..`REQ-005`, `AC-1`..`AC-4`).
//!
//! A template package is a read-only directory containing:
//! - `template.json` (schema version 1) encoded in RFC 8785 (JCS) canonical form; and
//! - zero or more blob files, each named by its bare 64-character lowercase hexadecimal SHA-256
//!   digest (`digest.hex()`), with no other files, subdirectories, links or unnamed entries.
//!
//! The template ID (`Template::id`, [`TemplateManifest::id`]) is `sha256:` plus the 64 lowercase
//! hex digits of the SHA-256 of the canonical `template.json` bytes (`REQ-CORE.PRJ.TPL.PKG-002`).
//! [`TemplateManifest::content_digest`] additionally computes the canonical manifest digest
//! excluding `created`, as a pure helper for future `CORE.PRJ.TPL.SAVE` (`REQ-003`) reconciliation.
//!
//! All text originating from package content or directory names is wrapped in [`Untrusted`]
//! (CONSTITUTION C6). All collections are ordered (`BTreeMap` / `BTreeSet`) and verification order
//! is pinned so results are D0 deterministic across platforms.

use crate::container::{is_nfc, Label};
use crate::meta::{validate_meta_value, MetaKey, MetaTarget, Tag, Untrusted, MAX_TAGS_PER_TARGET, PROJECT_TARGET};
use crate::tree::{is_type_id, ElementName, MAX_GROUP_DEPTH, RESERVED_TYPE_PREFIX};
use crate::Uuid;
use fid_canon::{
    digest_bytes, parse_with_budget, to_canonical_bytes, CValue, CanonError, Sha256Hasher, MAX_DEPTH, MAX_INPUT_BYTES,
};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Cursor, Read};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Supported `template.json` schema version (`REQ-CORE.PRJ.TPL.PKG-001`).
pub const TEMPLATE_SCHEMA_VERSION: u32 = 1;
/// Required manifest filename inside every template package (`REQ-CORE.PRJ.TPL.PKG-001`).
pub const MANIFEST_FILE: &str = "template.json";
/// Command ID for listing template packages in approved import roots (`REQ-CORE.PRJ.TPL.PKG-005`).
pub const LIST_TEMPLATES: &str = "project.list_templates";

/// Maximum accepted `template.json` byte size: 64 MiB (`REQ-CORE.PRJ.TPL.PKG-004`, `AC-4`).
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024 * 1024;
/// Maximum JSON nesting depth accepted for `template.json` (well below `fid_canon::MAX_DEPTH`).
pub const MAX_MANIFEST_DEPTH: usize = 32;
/// Maximum JSON value/key element budget for `template.json` to block small-input RAM amplification.
pub const MAX_MANIFEST_ELEMENTS: usize = 2_000_000;
/// Maximum directory entries accepted in one template package (matches `fid-bus` `MAX_FOLDER_ENTRIES`).
pub const MAX_PACKAGE_ENTRIES: usize = 65_536;
/// Maximum blob digests allowed in one template manifest (leaves 1 slot for `template.json`).
pub const MAX_BLOBS: usize = MAX_PACKAGE_ENTRIES - 1;
/// Maximum groups allowed in one template manifest.
pub const MAX_GROUPS: usize = 100_000;
/// Maximum elements allowed in one template manifest.
pub const MAX_ELEMENTS: usize = 100_000;
/// Maximum project-scope settings allowed in one template manifest.
pub const MAX_SETTINGS: usize = 4_096;
/// Maximum setting key length in bytes (`CORE.STO.SET` REQ-001).
pub const MAX_SETTING_KEY_BYTES: usize = 128;
/// Default streaming size cap per blob (4 GiB) to prevent unbounded sparse-file reads.
pub const MAX_BLOB_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Most bytes of all blobs of one package together (4 GiB). A package lists up to [`MAX_BLOBS`]
/// blobs, so the cap per blob alone would allow 256 TiB.
pub const MAX_PACKAGE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Fixed streaming read buffer size (64 KiB, O(1) RAM regardless of blob size).
pub const STREAM_BUF_BYTES: usize = 64 * 1024;
/// Fixed item label used when a package contains entries with non-handle-safe names (`D-058`).
pub const UNNAMED_ENTRY_LABEL: &str = "<unnamed entry>";
/// Maximum character length (Unicode scalar values) of [`TemplateSummary::error`],
/// matching `fid_bus::error::MAX_DETAIL_CHARS`.
pub const MAX_SUMMARY_ERROR_CHARS: usize = 2_000;

const INPUT_LIMIT_PREFIX: &str = "input_limit: ";
const SUMMARY_TRUNCATION_MARKER: &str = "\u{2026}[truncated]";

/// Bounds a [`TemplateSummary::error`] diagnostic to at most [`MAX_SUMMARY_ERROR_CHARS`]
/// Unicode scalar values, cutting at a UTF-8 character boundary and appending `"…[truncated]"`
/// when shortened.
pub fn truncate_summary_error(msg: &str) -> String {
    if msg.chars().nth(MAX_SUMMARY_ERROR_CHARS).is_none() {
        return msg.to_string();
    }
    let keep = MAX_SUMMARY_ERROR_CHARS.saturating_sub(SUMMARY_TRUNCATION_MARKER.chars().count());
    let head = match msg.char_indices().nth(keep) {
        Some((at, _)) => msg.get(..at).unwrap_or(""),
        None => msg,
    };
    format!("{head}{SUMMARY_TRUNCATION_MARKER}")
}

// ------------------------------------------------------------------ errors & limits

/// Resource bounds applied by [`Template::load_with_limits`].
///
/// Every bound is clamped to the hard module constants via [`LoadLimits::clamped`] so callers
/// may tighten limits (for example in tests) but cannot disable the 64 MiB / depth / element /
/// entry / blob ceilings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadLimits {
    pub max_manifest_bytes: usize,
    pub max_manifest_depth: usize,
    pub max_manifest_elements: usize,
    pub max_package_entries: usize,
    pub max_blob_bytes: u64,
    pub max_package_bytes: u64,
}

impl LoadLimits {
    /// Clamps every field to its hard module ceiling so callers may tighten limits but can never
    /// bypass the manifest size, nesting depth, element, directory-entry, or blob-size bounds.
    pub const fn clamped(self) -> Self {
        const fn min_usize(a: usize, b: usize) -> usize {
            if a < b {
                a
            } else {
                b
            }
        }
        const fn min_u64(a: u64, b: u64) -> u64 {
            if a < b {
                a
            } else {
                b
            }
        }
        Self {
            max_manifest_bytes: min_usize(min_usize(self.max_manifest_bytes, MAX_MANIFEST_BYTES), MAX_INPUT_BYTES),
            max_manifest_depth: min_usize(min_usize(self.max_manifest_depth, MAX_MANIFEST_DEPTH), MAX_DEPTH),
            max_manifest_elements: min_usize(self.max_manifest_elements, MAX_MANIFEST_ELEMENTS),
            max_package_entries: min_usize(self.max_package_entries, MAX_PACKAGE_ENTRIES),
            max_blob_bytes: min_u64(self.max_blob_bytes, MAX_BLOB_BYTES),
            max_package_bytes: min_u64(self.max_package_bytes, MAX_PACKAGE_BYTES),
        }
    }
}

impl Default for LoadLimits {
    fn default() -> Self {
        Self {
            max_manifest_bytes: MAX_MANIFEST_BYTES,
            max_manifest_depth: MAX_MANIFEST_DEPTH,
            max_manifest_elements: MAX_MANIFEST_ELEMENTS,
            max_package_entries: MAX_PACKAGE_ENTRIES,
            max_blob_bytes: MAX_BLOB_BYTES,
            max_package_bytes: MAX_PACKAGE_BYTES,
        }
    }
}

/// Typed error returned when parsing, validating or loading a template package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    /// Non-canonical manifest, digest mismatch, missing listed blob, or unlisted/non-file/unnamed
    /// entry (`REQ-CORE.PRJ.TPL.PKG-003`, `AC-2`). `item` names the first failing item.
    Integrity { item: String, detail: String },
    /// Manifest exceeds 64 MiB, fails bounded JSON parsing, or fails schema v1 validation
    /// (`REQ-CORE.PRJ.TPL.PKG-004`, `AC-4`).
    Validation(String),
    /// Package folder or `template.json` does not exist.
    NotFound(String),
    /// Capability / file-policy refusal propagated from the storage layer (e.g. `outside_root`,
    /// `bad_handle`, `extension_refused`, `bad_root`).
    Policy { code: String, reason: String, detail: String },
    /// Storage I/O failure while reading the package (never embeds derived OS paths).
    Io(String),
    /// The caller stopped the check; nothing is known about the package.
    Cancelled,
}

impl TemplateError {
    /// Stable machine-readable error class.
    pub fn code(&self) -> &'static str {
        match self {
            TemplateError::Integrity { .. } => "integrity",
            TemplateError::Validation(_) => "validation",
            TemplateError::NotFound(_) => "not_found",
            TemplateError::Policy { .. } => "policy",
            TemplateError::Io(_) => "io",
            TemplateError::Cancelled => "cancelled",
        }
    }

    /// For [`TemplateError::Integrity`], returns the name of the first failing item.
    pub fn failing_item(&self) -> Option<&str> {
        match self {
            TemplateError::Integrity { item, .. } => Some(item.as_str()),
            _ => None,
        }
    }

    /// Returns `true` when this validation error was caused by exceeding an input size/depth/count
    /// budget rather than a schema-shape defect.
    pub fn is_input_limit(&self) -> bool {
        match self {
            TemplateError::Validation(msg) => msg.starts_with(INPUT_LIMIT_PREFIX),
            _ => false,
        }
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateError::Integrity { item, detail } => write!(f, "integrity: {item}: {detail}"),
            TemplateError::Validation(detail) => write!(f, "validation: {detail}"),
            TemplateError::NotFound(detail) => write!(f, "not_found: {detail}"),
            TemplateError::Policy { code, reason, detail } => write!(f, "{code}/{reason}: {detail}"),
            TemplateError::Io(detail) => write!(f, "io: {detail}"),
            TemplateError::Cancelled => write!(f, "cancelled: the check of the package was stopped"),
        }
    }
}

impl std::error::Error for TemplateError {}

fn input_limit_err(msg: impl fmt::Display) -> TemplateError {
    TemplateError::Validation(format!("{INPUT_LIMIT_PREFIX}{msg}"))
}

// ------------------------------------------------------------------ package source capability

/// Kind of a direct entry inside a template package directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PackageEntryKind {
    File,
    Folder,
    Link,
    Other,
}

/// One named direct entry inside a template package directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEntry {
    pub name: Untrusted<String>,
    pub kind: PackageEntryKind,
}

/// Result of listing direct entries inside a template package directory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackageListing {
    /// Handle-safe entries, expected sorted ascending by UTF-8 bytes of `name`.
    pub entries: Vec<PackageEntry>,
    /// Number of entries omitted because their names are not handle-safe or refused by policy.
    pub unnamed: usize,
}

/// Read-only capability over one template package directory (never exposes raw OS paths).
pub trait PackageSource {
    /// Opaque handle string (e.g. `root:<root_id>/<name>`).
    fn handle(&self) -> &str;

    /// Lists direct entries up to `limit`.
    fn list(&self, limit: usize) -> Result<PackageListing, TemplateError>;

    /// Opens one direct member file for streaming read. Callers pass only `"template.json"` or
    /// validated 64-lowercase-hex blob filenames.
    ///
    /// Implementations must return [`TemplateError::NotFound`] if and only if no entry with
    /// `name` exists in the folder; non-regular entries (broken or valid symlinks, directories,
    /// FIFOs, sockets, devices) must return [`TemplateError::Policy`] (matching
    /// `fid_bus::policy::fs::ReadFolder::open_file`) so [`Template::probe_summary_with_limits`]
    /// never skips a corrupted package and never scans plain non-template folders.
    fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError>;
}

/// Returns the on-disk filename of a blob digest: bare 64 lowercase hex digits (`D-058`).
pub fn blob_filename(digest: &Digest) -> &str {
    digest.hex()
}

// ------------------------------------------------------------------ in-memory source (for model tests & tools)

/// Pure in-memory [`PackageSource`] with read/list instrumentation counters.
///
/// Works identically on native targets and `wasm32-wasip1`.
#[derive(Debug)]
pub struct MemoryPackageSource {
    handle: String,
    files: BTreeMap<String, Vec<u8>>,
    non_files: BTreeMap<String, PackageEntryKind>,
    unnamed: usize,
    list_calls: AtomicUsize,
    manifest_opens: AtomicUsize,
    blob_opens: AtomicUsize,
}

impl MemoryPackageSource {
    /// Creates an empty in-memory package with the given opaque handle.
    pub fn new(handle: impl Into<String>) -> Self {
        Self {
            handle: handle.into(),
            files: BTreeMap::new(),
            non_files: BTreeMap::new(),
            unnamed: 0,
            list_calls: AtomicUsize::new(0),
            manifest_opens: AtomicUsize::new(0),
            blob_opens: AtomicUsize::new(0),
        }
    }

    /// Inserts or replaces a regular file member.
    pub fn insert_file(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        let name = name.into();
        self.non_files.remove(&name);
        self.files.insert(name, bytes);
    }

    /// Inserts or replaces a non-file entry (folder, link, or other).
    pub fn insert_non_file(&mut self, name: impl Into<String>, kind: PackageEntryKind) {
        let name = name.into();
        self.files.remove(&name);
        self.non_files.insert(name, kind);
    }

    /// Sets the number of unnamed entries reported by [`PackageSource::list`].
    pub fn set_unnamed(&mut self, unnamed: usize) {
        self.unnamed = unnamed;
    }

    /// Number of times [`PackageSource::list`] has been called.
    pub fn list_calls(&self) -> usize {
        self.list_calls.load(Ordering::Relaxed)
    }

    /// Number of times `"template.json"` has been opened.
    pub fn manifest_opens(&self) -> usize {
        self.manifest_opens.load(Ordering::Relaxed)
    }

    /// Number of times any non-manifest file (blob) has been opened.
    pub fn blob_opens(&self) -> usize {
        self.blob_opens.load(Ordering::Relaxed)
    }
}

impl PackageSource for MemoryPackageSource {
    fn handle(&self) -> &str {
        self.handle.as_str()
    }

    fn list(&self, limit: usize) -> Result<PackageListing, TemplateError> {
        self.list_calls.fetch_add(1, Ordering::Relaxed);
        let mut all: BTreeMap<&str, PackageEntryKind> = BTreeMap::new();
        for name in self.files.keys() {
            all.insert(name.as_str(), PackageEntryKind::File);
        }
        for (name, &kind) in &self.non_files {
            all.insert(name.as_str(), kind);
        }
        let total = all.len().saturating_add(self.unnamed);
        if total > limit || total > MAX_PACKAGE_ENTRIES {
            return Err(input_limit_err(format!("package listing exceeds {limit} entry limit")));
        }
        let entries =
            all.into_iter().map(|(name, kind)| PackageEntry { name: Untrusted::new(name.to_string()), kind }).collect();
        Ok(PackageListing { entries, unnamed: self.unnamed })
    }

    fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
        if name == MANIFEST_FILE {
            self.manifest_opens.fetch_add(1, Ordering::Relaxed);
        } else {
            self.blob_opens.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(bytes) = self.files.get(name) {
            return Ok(Box::new(Cursor::new(bytes.clone())));
        }
        if let Some(&kind) = self.non_files.get(name) {
            let reason = match kind {
                PackageEntryKind::Link => "outside_root",
                _ => "bad_handle",
            };
            return Err(TemplateError::Policy {
                code: "policy".to_string(),
                reason: reason.to_string(),
                detail: format!("{name} is not a regular file"),
            });
        }
        Err(TemplateError::NotFound(format!("{name} is missing")))
    }
}

// ------------------------------------------------------------------ manifest data structures

/// One element-tree group definition stored in a template (`schema_version: 1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupDef {
    pub id: Uuid,
    pub name: Untrusted<String>,
    pub parent: Option<Uuid>,
}

impl GroupDef {
    /// Serialises to its canonical JSON value shape (`{"id", "name", "parent"}`).
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("id".to_string(), CValue::Str(self.id.to_string()));
        o.insert("name".to_string(), CValue::Str(self.name.as_untrusted_str().to_string()));
        o.insert(
            "parent".to_string(),
            match self.parent {
                Some(p) => CValue::Str(p.to_string()),
                None => CValue::Null,
            },
        );
        CValue::Obj(o)
    }

    fn from_value(v: &CValue, idx: usize) -> Result<Self, TemplateError> {
        let CValue::Obj(map) = v else {
            return Err(TemplateError::Validation(format!("groups[{idx}] must be an object")));
        };
        reject_unknown_keys(map, &["id", "name", "parent"], &format!("groups[{idx}]"))?;
        let id = req_uuid(map, "id", &format!("groups[{idx}]"))?;
        let name_s = req_str(map, "name", &format!("groups[{idx}]"))?;
        let name = ElementName::new(name_s)
            .map_err(|_| TemplateError::Validation(format!("groups[{idx}].name fails text rules")))?;
        let parent = match map.get("parent") {
            Some(CValue::Null) => None,
            Some(CValue::Str(s)) => Some(parse_strict_uuid(s, &format!("groups[{idx}].parent"))?),
            Some(_) => {
                return Err(TemplateError::Validation(format!("groups[{idx}].parent must be a UUID string or null")));
            }
            None => {
                return Err(TemplateError::Validation(format!("groups[{idx}] missing required field \"parent\"")));
            }
        };
        Ok(Self { id, name: Untrusted::new(name.as_untrusted_str().to_string()), parent })
    }
}

/// One element definition stored in a template (`schema_version: 1`).
///
/// Captures definition parameters only (never measured values or per-stage slots).
#[derive(Debug, Clone, PartialEq)]
pub struct ElementDef {
    pub id: Uuid,
    /// Wire key `"type"`: dotted element type ID, never starting with `"project."`.
    pub type_id: String,
    pub name: Untrusted<String>,
    pub group: Uuid,
    pub visible: bool,
    pub parameters: BTreeMap<String, CValue>,
}

impl ElementDef {
    /// Serialises to its canonical JSON value shape (`{"group", "id", "name", "parameters", "type", "visible"}`).
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("group".to_string(), CValue::Str(self.group.to_string()));
        o.insert("id".to_string(), CValue::Str(self.id.to_string()));
        o.insert("name".to_string(), CValue::Str(self.name.as_untrusted_str().to_string()));
        o.insert("parameters".to_string(), CValue::Obj(self.parameters.clone()));
        o.insert("type".to_string(), CValue::Str(self.type_id.clone()));
        o.insert("visible".to_string(), CValue::Bool(self.visible));
        CValue::Obj(o)
    }

    fn from_value(v: &CValue, idx: usize) -> Result<Self, TemplateError> {
        let CValue::Obj(map) = v else {
            return Err(TemplateError::Validation(format!("elements[{idx}] must be an object")));
        };
        reject_unknown_keys(
            map,
            &["group", "id", "name", "parameters", "type", "visible"],
            &format!("elements[{idx}]"),
        )?;
        let id = req_uuid(map, "id", &format!("elements[{idx}]"))?;
        let type_id = req_str(map, "type", &format!("elements[{idx}]"))?.to_string();
        if !is_type_id(&type_id) || type_id.starts_with(RESERVED_TYPE_PREFIX) {
            return Err(TemplateError::Validation(format!(
                "elements[{idx}].type must be a non-reserved dotted element type ID"
            )));
        }
        let name_s = req_str(map, "name", &format!("elements[{idx}]"))?;
        let name = ElementName::new(name_s)
            .map_err(|_| TemplateError::Validation(format!("elements[{idx}].name fails text rules")))?;
        let group = req_uuid(map, "group", &format!("elements[{idx}]"))?;
        let visible = match map.get("visible") {
            Some(CValue::Bool(b)) => *b,
            Some(_) => return Err(TemplateError::Validation(format!("elements[{idx}].visible must be a boolean"))),
            None => {
                return Err(TemplateError::Validation(format!("elements[{idx}] missing required field \"visible\"")));
            }
        };
        let parameters = match map.get("parameters") {
            Some(CValue::Obj(obj)) => {
                for pv in obj.values() {
                    check_cvalue_finite(pv)?;
                }
                obj.clone()
            }
            Some(_) => {
                return Err(TemplateError::Validation(format!("elements[{idx}].parameters must be an object")));
            }
            None => {
                return Err(TemplateError::Validation(format!(
                    "elements[{idx}] missing required field \"parameters\""
                )));
            }
        };
        Ok(Self { id, type_id, name: Untrusted::new(name.as_untrusted_str().to_string()), group, visible, parameters })
    }
}

/// Parsed and validated `template.json` manifest (schema version 1).
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateManifest {
    pub schema_version: u32,
    pub label: Untrusted<String>,
    pub created: String,
    pub source_project_digest: Option<Digest>,
    pub plan: BTreeMap<String, CValue>,
    pub elements: Vec<ElementDef>,
    pub groups: Vec<GroupDef>,
    pub tags: BTreeMap<MetaTarget, BTreeSet<Tag>>,
    pub metadata: BTreeMap<MetaTarget, BTreeMap<MetaKey, Untrusted<String>>>,
    pub settings: BTreeMap<String, CValue>,
    pub blobs: Vec<Digest>,
}

impl TemplateManifest {
    /// Checks every schema version 1 invariant on an in-memory manifest.
    pub fn validate(&self) -> Result<(), TemplateError> {
        if self.schema_version != TEMPLATE_SCHEMA_VERSION {
            return Err(TemplateError::Validation(format!("unsupported schema_version: {}", self.schema_version)));
        }
        Label::new(self.label.as_untrusted_str()).map_err(|_| {
            TemplateError::Validation("label fails text rules (1..=256 chars, NFC, no control/bidi)".into())
        })?;
        validate_rfc3339_utc(&self.created)?;
        for pv in self.plan.values() {
            check_cvalue_finite(pv)?;
        }

        if self.groups.len() > MAX_GROUPS {
            return Err(input_limit_err(format!("groups count {} exceeds limit {MAX_GROUPS}", self.groups.len())));
        }
        let mut group_parents: BTreeMap<Uuid, Option<Uuid>> = BTreeMap::new();
        for (idx, g) in self.groups.iter().enumerate() {
            check_valid_uuid(g.id, &format!("groups[{idx}].id"))?;
            if let Some(pid) = g.parent {
                check_valid_uuid(pid, &format!("groups[{idx}].parent"))?;
            }
            ElementName::new(g.name.as_untrusted_str())
                .map_err(|_| TemplateError::Validation(format!("groups[{idx}].name fails text rules")))?;
            if group_parents.insert(g.id, g.parent).is_some() {
                return Err(TemplateError::Validation(format!("duplicate group id {}", g.id)));
            }
        }
        validate_group_hierarchy(&group_parents)?;

        if self.elements.len() > MAX_ELEMENTS {
            return Err(input_limit_err(format!(
                "elements count {} exceeds limit {MAX_ELEMENTS}",
                self.elements.len()
            )));
        }
        let mut element_ids: BTreeSet<Uuid> = BTreeSet::new();
        for (idx, el) in self.elements.iter().enumerate() {
            check_valid_uuid(el.id, &format!("elements[{idx}].id"))?;
            check_valid_uuid(el.group, &format!("elements[{idx}].group"))?;
            if group_parents.contains_key(&el.id) {
                return Err(TemplateError::Validation(format!("elements[{idx}].id collides with group id {}", el.id)));
            }
            if !element_ids.insert(el.id) {
                return Err(TemplateError::Validation(format!("duplicate element id {}", el.id)));
            }
            if !is_type_id(&el.type_id) || el.type_id.starts_with(RESERVED_TYPE_PREFIX) {
                return Err(TemplateError::Validation(format!(
                    "elements[{idx}].type must be a non-reserved dotted element type ID"
                )));
            }
            ElementName::new(el.name.as_untrusted_str())
                .map_err(|_| TemplateError::Validation(format!("elements[{idx}].name fails text rules")))?;
            if !group_parents.contains_key(&el.group) {
                return Err(TemplateError::Validation(format!(
                    "elements[{idx}].group references unknown group {}",
                    el.group
                )));
            }
            for pv in el.parameters.values() {
                check_cvalue_finite(pv)?;
            }
        }

        for (target, set) in &self.tags {
            if let MetaTarget::Element(eid) = target {
                check_valid_uuid(*eid, "tags target")?;
                if !element_ids.contains(eid) {
                    return Err(TemplateError::Validation(format!("tags target references unknown element {eid}")));
                }
            }
            if set.len() > MAX_TAGS_PER_TARGET {
                return Err(TemplateError::Validation(format!(
                    "target {} exceeds {MAX_TAGS_PER_TARGET} tags limit",
                    target.to_wire_string()
                )));
            }
        }

        for (target, kv) in &self.metadata {
            if let MetaTarget::Element(eid) = target {
                check_valid_uuid(*eid, "metadata target")?;
                if !element_ids.contains(eid) {
                    return Err(TemplateError::Validation(format!("metadata target references unknown element {eid}")));
                }
            }
            for (k, v) in kv {
                validate_meta_value(v.as_untrusted_str())
                    .map_err(|e| TemplateError::Validation(format!("metadata key {}: {}", k.as_str(), e.detail())))?;
            }
        }

        if self.settings.len() > MAX_SETTINGS {
            return Err(input_limit_err(format!(
                "settings count {} exceeds limit {MAX_SETTINGS}",
                self.settings.len()
            )));
        }
        for (k, v) in &self.settings {
            if !is_setting_key(k) {
                return Err(TemplateError::Validation(format!("invalid setting key {:?}", truncate_ascii(k))));
            }
            check_cvalue_finite(v)?;
        }

        if self.blobs.len() > MAX_BLOBS {
            return Err(input_limit_err(format!("blobs count {} exceeds limit {MAX_BLOBS}", self.blobs.len())));
        }
        let mut prev_blob: Option<Digest> = None;
        for &d in &self.blobs {
            if let Some(prev) = prev_blob {
                if d <= prev {
                    return Err(TemplateError::Validation(
                        "blobs must be strictly sorted ascending with no duplicates".into(),
                    ));
                }
            }
            prev_blob = Some(d);
        }

        Ok(())
    }

    /// Serialises all 11 fields of `template.json` to a [`CValue`] object.
    pub fn to_value(&self) -> CValue {
        let mut o = self.content_fields();
        o.insert("created".to_string(), CValue::Str(self.created.clone()));
        CValue::Obj(o)
    }

    fn content_fields(&self) -> BTreeMap<String, CValue> {
        let mut tags_obj = BTreeMap::new();
        for (target, set) in &self.tags {
            let arr = set.iter().map(|t| CValue::Str(t.as_untrusted_str().to_string())).collect();
            tags_obj.insert(target.to_wire_string(), CValue::Arr(arr));
        }

        let mut meta_obj = BTreeMap::new();
        for (target, kv) in &self.metadata {
            let inner = kv
                .iter()
                .map(|(k, v)| (k.as_str().to_string(), CValue::Str(v.as_untrusted_str().to_string())))
                .collect();
            meta_obj.insert(target.to_wire_string(), CValue::Obj(inner));
        }

        let mut o = BTreeMap::new();
        o.insert("blobs".to_string(), CValue::Arr(self.blobs.iter().map(|d| CValue::Str(d.to_string())).collect()));
        o.insert("elements".to_string(), CValue::Arr(self.elements.iter().map(ElementDef::to_value).collect()));
        o.insert("groups".to_string(), CValue::Arr(self.groups.iter().map(GroupDef::to_value).collect()));
        o.insert("label".to_string(), CValue::Str(self.label.as_untrusted_str().to_string()));
        o.insert("metadata".to_string(), CValue::Obj(meta_obj));
        o.insert("plan".to_string(), CValue::Obj(self.plan.clone()));
        o.insert("schema_version".to_string(), CValue::Num(f64::from(self.schema_version)));
        o.insert("settings".to_string(), CValue::Obj(self.settings.clone()));
        o.insert(
            "source_project_digest".to_string(),
            match self.source_project_digest {
                Some(d) => CValue::Str(d.to_string()),
                None => CValue::Null,
            },
        );
        o.insert("tags".to_string(), CValue::Obj(tags_obj));
        o
    }

    /// Validates and encodes `template.json` in RFC 8785 canonical JSON form (no trailing newline).
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, TemplateError> {
        self.validate()?;
        to_canonical_bytes(&self.to_value())
            .map_err(|e| TemplateError::Validation(format!("manifest canonicalisation failed: {e}")))
    }

    /// Computes the literal template ID (`REQ-CORE.PRJ.TPL.PKG-002`):
    /// `sha256:` plus the hex SHA-256 of the canonical `template.json` bytes.
    pub fn id(&self) -> Result<Digest, TemplateError> {
        let bytes = self.to_canonical_bytes()?;
        Ok(Digest::from_bytes(digest_bytes(&bytes).0))
    }

    /// Computes the canonical manifest digest **excluding `created`**.
    ///
    /// Note for future `CORE.PRJ.TPL.SAVE` (`REQ-003`) reconciliation: `CORE.PRJ.TPL.PKG` REQ-002
    /// defines [`Template::id`] / [`TemplateManifest::id`] as the SHA-256 of the full canonical
    /// `template.json` bytes, whereas `CORE.PRJ.TPL.SAVE` REQ-003 requires equal project state
    /// saved at different times to yield an equal content digest with `created` excluded. This
    /// helper provides that timestamp-independent canonical content digest without deviating from
    /// `CORE.PRJ.TPL.PKG` REQ-002.
    pub fn content_digest(&self) -> Result<Digest, TemplateError> {
        self.validate()?;
        let bytes = to_canonical_bytes(&CValue::Obj(self.content_fields()))
            .map_err(|e| TemplateError::Validation(format!("manifest content canonicalisation failed: {e}")))?;
        Ok(Digest::from_bytes(digest_bytes(&bytes).0))
    }

    /// Parses and strictly validates a schema version 1 [`TemplateManifest`] from a [`CValue`].
    pub fn from_value(v: &CValue) -> Result<Self, TemplateError> {
        let CValue::Obj(map) = v else {
            return Err(TemplateError::Validation("template.json root must be a JSON object".into()));
        };
        const FIELDS: [&str; 11] = [
            "blobs",
            "created",
            "elements",
            "groups",
            "label",
            "metadata",
            "plan",
            "schema_version",
            "settings",
            "source_project_digest",
            "tags",
        ];
        reject_unknown_keys(map, &FIELDS, "template.json")?;

        let schema_version = match map.get("schema_version") {
            Some(CValue::Num(n)) if n.is_finite() && n.fract() == 0.0 && *n == f64::from(TEMPLATE_SCHEMA_VERSION) => {
                TEMPLATE_SCHEMA_VERSION
            }
            Some(CValue::Num(n)) => {
                return Err(TemplateError::Validation(format!("unsupported schema_version: {n}")));
            }
            Some(_) => return Err(TemplateError::Validation("schema_version must be integer 1".into())),
            None => return Err(TemplateError::Validation("missing required field \"schema_version\"".into())),
        };

        let label_raw = req_str(map, "label", "template.json")?;
        let label_checked = Label::new(label_raw).map_err(|_| {
            TemplateError::Validation("label fails text rules (1..=256 chars, NFC, no control/bidi)".into())
        })?;
        let label = Untrusted::new(label_checked.as_untrusted_str().to_string());

        let created = req_str(map, "created", "template.json")?.to_string();
        validate_rfc3339_utc(&created)?;

        let source_project_digest = match map.get("source_project_digest") {
            Some(CValue::Null) => None,
            Some(CValue::Str(s)) => Some(
                Digest::parse(s)
                    .map_err(|_| TemplateError::Validation("source_project_digest must be sha256:<64 hex>".into()))?,
            ),
            Some(_) => {
                return Err(TemplateError::Validation("source_project_digest must be a digest string or null".into()));
            }
            None => {
                return Err(TemplateError::Validation("missing required field \"source_project_digest\"".into()));
            }
        };

        let plan = match map.get("plan") {
            Some(CValue::Obj(obj)) => {
                for pv in obj.values() {
                    check_cvalue_finite(pv)?;
                }
                obj.clone()
            }
            Some(_) => return Err(TemplateError::Validation("plan must be a JSON object".into())),
            None => return Err(TemplateError::Validation("missing required field \"plan\"".into())),
        };

        let groups_arr = match map.get("groups") {
            Some(CValue::Arr(a)) => a,
            Some(_) => return Err(TemplateError::Validation("groups must be an array".into())),
            None => return Err(TemplateError::Validation("missing required field \"groups\"".into())),
        };
        if groups_arr.len() > MAX_GROUPS {
            return Err(input_limit_err(format!("groups count {} exceeds limit {MAX_GROUPS}", groups_arr.len())));
        }
        let mut groups = Vec::with_capacity(groups_arr.len());
        let mut group_parents: BTreeMap<Uuid, Option<Uuid>> = BTreeMap::new();
        for (idx, item) in groups_arr.iter().enumerate() {
            let g = GroupDef::from_value(item, idx)?;
            if group_parents.insert(g.id, g.parent).is_some() {
                return Err(TemplateError::Validation(format!("duplicate group id {}", g.id)));
            }
            groups.push(g);
        }
        validate_group_hierarchy(&group_parents)?;

        let elements_arr = match map.get("elements") {
            Some(CValue::Arr(a)) => a,
            Some(_) => return Err(TemplateError::Validation("elements must be an array".into())),
            None => return Err(TemplateError::Validation("missing required field \"elements\"".into())),
        };
        if elements_arr.len() > MAX_ELEMENTS {
            return Err(input_limit_err(format!("elements count {} exceeds limit {MAX_ELEMENTS}", elements_arr.len())));
        }
        let mut elements = Vec::with_capacity(elements_arr.len());
        let mut element_ids: BTreeSet<Uuid> = BTreeSet::new();
        for (idx, item) in elements_arr.iter().enumerate() {
            let el = ElementDef::from_value(item, idx)?;
            if group_parents.contains_key(&el.id) {
                return Err(TemplateError::Validation(format!("elements[{idx}].id collides with group id {}", el.id)));
            }
            if !element_ids.insert(el.id) {
                return Err(TemplateError::Validation(format!("duplicate element id {}", el.id)));
            }
            if !group_parents.contains_key(&el.group) {
                return Err(TemplateError::Validation(format!(
                    "elements[{idx}].group references unknown group {}",
                    el.group
                )));
            }
            elements.push(el);
        }

        let tags_obj = match map.get("tags") {
            Some(CValue::Obj(m)) => m,
            Some(_) => return Err(TemplateError::Validation("tags must be an object".into())),
            None => return Err(TemplateError::Validation("missing required field \"tags\"".into())),
        };
        let mut tags: BTreeMap<MetaTarget, BTreeSet<Tag>> = BTreeMap::new();
        for (target_str, val) in tags_obj {
            let target = parse_strict_meta_target(target_str, "tags")?;
            if let MetaTarget::Element(eid) = target {
                if !element_ids.contains(&eid) {
                    return Err(TemplateError::Validation(format!("tags target references unknown element {eid}")));
                }
            }
            let CValue::Arr(items) = val else {
                return Err(TemplateError::Validation(format!(
                    "tags[{:?}] must be an array",
                    truncate_ascii(target_str)
                )));
            };
            if items.len() > MAX_TAGS_PER_TARGET {
                return Err(TemplateError::Validation(format!(
                    "tags[{:?}] exceeds {MAX_TAGS_PER_TARGET} tags limit",
                    truncate_ascii(target_str)
                )));
            }
            let mut set = BTreeSet::new();
            let mut prev: Option<Tag> = None;
            for item in items {
                let CValue::Str(s) = item else {
                    return Err(TemplateError::Validation("every tag must be a string".into()));
                };
                if !is_nfc(s) {
                    return Err(TemplateError::Validation("tags in template.json must be NFC-normalised".into()));
                }
                let tag = Tag::parse(s).map_err(|e| TemplateError::Validation(e.detail().to_string()))?;
                if let Some(p) = &prev {
                    if &tag <= p {
                        return Err(TemplateError::Validation(
                            "tags arrays must be strictly sorted ascending with no duplicates".into(),
                        ));
                    }
                }
                prev = Some(tag.clone());
                set.insert(tag);
            }
            if tags.insert(target, set).is_some() {
                return Err(TemplateError::Validation(format!("duplicate tags target {}", target.to_wire_string())));
            }
        }

        let meta_obj = match map.get("metadata") {
            Some(CValue::Obj(m)) => m,
            Some(_) => return Err(TemplateError::Validation("metadata must be an object".into())),
            None => return Err(TemplateError::Validation("missing required field \"metadata\"".into())),
        };
        let mut metadata: BTreeMap<MetaTarget, BTreeMap<MetaKey, Untrusted<String>>> = BTreeMap::new();
        for (target_str, val) in meta_obj {
            let target = parse_strict_meta_target(target_str, "metadata")?;
            if let MetaTarget::Element(eid) = target {
                if !element_ids.contains(&eid) {
                    return Err(TemplateError::Validation(format!("metadata target references unknown element {eid}")));
                }
            }
            let CValue::Obj(kv) = val else {
                return Err(TemplateError::Validation(format!(
                    "metadata[{:?}] must be an object",
                    truncate_ascii(target_str)
                )));
            };
            let mut out_kv = BTreeMap::new();
            for (k, v) in kv {
                let key = MetaKey::parse(k).map_err(|e| TemplateError::Validation(e.detail().to_string()))?;
                let CValue::Str(s) = v else {
                    return Err(TemplateError::Validation(format!(
                        "metadata value for {} must be a string",
                        key.as_str()
                    )));
                };
                let untrusted =
                    validate_meta_value(s).map_err(|e| TemplateError::Validation(e.detail().to_string()))?;
                out_kv.insert(key, untrusted);
            }
            if metadata.insert(target, out_kv).is_some() {
                return Err(TemplateError::Validation(format!(
                    "duplicate metadata target {}",
                    target.to_wire_string()
                )));
            }
        }

        let settings_obj = match map.get("settings") {
            Some(CValue::Obj(m)) => m,
            Some(_) => return Err(TemplateError::Validation("settings must be an object".into())),
            None => return Err(TemplateError::Validation("missing required field \"settings\"".into())),
        };
        if settings_obj.len() > MAX_SETTINGS {
            return Err(input_limit_err(format!("settings count {} exceeds limit {MAX_SETTINGS}", settings_obj.len())));
        }
        let mut settings = BTreeMap::new();
        for (k, v) in settings_obj {
            if !is_setting_key(k) {
                return Err(TemplateError::Validation(format!("invalid setting key {:?}", truncate_ascii(k))));
            }
            check_cvalue_finite(v)?;
            settings.insert(k.clone(), v.clone());
        }

        let blobs_arr = match map.get("blobs") {
            Some(CValue::Arr(a)) => a,
            Some(_) => return Err(TemplateError::Validation("blobs must be an array".into())),
            None => return Err(TemplateError::Validation("missing required field \"blobs\"".into())),
        };
        if blobs_arr.len() > MAX_BLOBS {
            return Err(input_limit_err(format!("blobs count {} exceeds limit {MAX_BLOBS}", blobs_arr.len())));
        }
        let mut blobs = Vec::with_capacity(blobs_arr.len());
        let mut prev_blob: Option<Digest> = None;
        for (idx, item) in blobs_arr.iter().enumerate() {
            let CValue::Str(s) = item else {
                return Err(TemplateError::Validation(format!("blobs[{idx}] must be a sha256:<64 hex> string")));
            };
            let d = Digest::parse(s).map_err(|_| {
                TemplateError::Validation(format!("blobs[{idx}] must be a valid sha256:<64 hex> digest"))
            })?;
            if let Some(prev) = prev_blob {
                if d <= prev {
                    return Err(TemplateError::Validation(
                        "blobs must be strictly sorted ascending with no duplicates".into(),
                    ));
                }
            }
            prev_blob = Some(d);
            blobs.push(d);
        }

        Ok(Self {
            schema_version,
            label,
            created,
            source_project_digest,
            plan,
            elements,
            groups,
            tags,
            metadata,
            settings,
            blobs,
        })
    }

    /// Parses, schema-validates and checks RFC 8785 canonicality of raw `template.json` bytes,
    /// returning `(manifest, template_id)`.
    pub fn parse_canonical(raw_bytes: &[u8]) -> Result<(Self, Digest), TemplateError> {
        Self::parse_canonical_with_limits(raw_bytes, LoadLimits::default())
    }

    /// Like [`TemplateManifest::parse_canonical`] with explicit [`LoadLimits`].
    pub fn parse_canonical_with_limits(raw_bytes: &[u8], limits: LoadLimits) -> Result<(Self, Digest), TemplateError> {
        let limits = limits.clamped();
        let max_bytes = limits.max_manifest_bytes;
        let max_depth = limits.max_manifest_depth;
        let max_elements = limits.max_manifest_elements;

        if raw_bytes.len() > max_bytes {
            return Err(input_limit_err(format!("{MANIFEST_FILE} exceeds {max_bytes} byte limit")));
        }
        let parsed = parse_with_budget(raw_bytes, max_bytes, max_depth, max_elements).map_err(|e| match e {
            CanonError::InputLimit => input_limit_err(format!("{MANIFEST_FILE} exceeds parser budget")),
            CanonError::DuplicateKey(k) => TemplateError::Validation(format!(
                "{MANIFEST_FILE} parse error: duplicate_key: {:?}",
                truncate_ascii(&k)
            )),
            other => TemplateError::Validation(format!("{MANIFEST_FILE} parse error: {other}")),
        })?;
        let manifest = Self::from_value(&parsed)?;
        let parsed_canon = to_canonical_bytes(&parsed)
            .map_err(|e| TemplateError::Validation(format!("{MANIFEST_FILE} canonicalisation error: {e}")))?;
        let manifest_canon = to_canonical_bytes(&manifest.to_value())
            .map_err(|e| TemplateError::Validation(format!("{MANIFEST_FILE} canonicalisation error: {e}")))?;
        if parsed_canon != raw_bytes || manifest_canon != raw_bytes {
            return Err(TemplateError::Integrity {
                item: MANIFEST_FILE.to_string(),
                detail: "template.json is not in RFC 8785 canonical form".to_string(),
            });
        }
        let id = Digest::from_bytes(digest_bytes(raw_bytes).0);
        Ok((manifest, id))
    }
}

// ------------------------------------------------------------------ loaded template & summaries

/// A verified template package loaded through a read-only [`PackageSource`] capability.
#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    /// `sha256:` + hex SHA-256 of canonical `template.json` bytes (`REQ-CORE.PRJ.TPL.PKG-002`).
    pub id: Digest,
    /// Validated schema version 1 manifest.
    pub manifest: TemplateManifest,
    /// Opaque package handle (never a policy-derived OS path).
    pub root_handle: Untrusted<String>,
}

/// Integrity and validation status reported by `project.list_templates@1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TemplateStatus {
    Valid,
    Invalid,
}

impl TemplateStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            TemplateStatus::Valid => "valid",
            TemplateStatus::Invalid => "invalid",
        }
    }
}

/// One template entry returned by `project.list_templates@1` (`REQ-CORE.PRJ.TPL.PKG-005`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateSummary {
    pub handle: Untrusted<String>,
    pub id: Option<Digest>,
    pub label: Option<Untrusted<String>>,
    pub created: Option<String>,
    pub status: TemplateStatus,
    pub error: Option<Untrusted<String>>,
}

impl TemplateSummary {
    /// Serialises to the wire object declared in `project.list_templates@1`'s `result_schema`.
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("handle".to_string(), CValue::Str(self.handle.as_untrusted_str().to_string()));
        o.insert(
            "id".to_string(),
            match self.id {
                Some(d) => CValue::Str(d.to_string()),
                None => CValue::Null,
            },
        );
        o.insert(
            "label".to_string(),
            match &self.label {
                Some(l) => CValue::Str(l.as_untrusted_str().to_string()),
                None => CValue::Null,
            },
        );
        o.insert(
            "created".to_string(),
            match &self.created {
                Some(c) => CValue::Str(c.clone()),
                None => CValue::Null,
            },
        );
        o.insert("status".to_string(), CValue::Str(self.status.as_str().to_string()));
        o.insert(
            "error".to_string(),
            match &self.error {
                Some(e) => CValue::Str(e.as_untrusted_str().to_string()),
                None => CValue::Null,
            },
        );
        CValue::Obj(o)
    }
}

/// Sorts template summaries deterministically (`D0`) by `label`, then `id`, then `handle`
/// (`REQ-CORE.PRJ.TPL.PKG-005`). Entries lacking a readable label/ID sort after entries that
/// have one, ordered by `handle`.
pub fn sort_summaries(summaries: &mut [TemplateSummary]) {
    summaries.sort_by(|a, b| {
        let ka = (
            a.label.is_none(),
            a.label.as_ref().map(Untrusted::as_untrusted_str).unwrap_or(""),
            a.id.is_none(),
            a.id.as_ref().map(Digest::as_str).unwrap_or(""),
            a.handle.as_untrusted_str(),
        );
        let kb = (
            b.label.is_none(),
            b.label.as_ref().map(Untrusted::as_untrusted_str).unwrap_or(""),
            b.id.is_none(),
            b.id.as_ref().map(Digest::as_str).unwrap_or(""),
            b.handle.as_untrusted_str(),
        );
        ka.cmp(&kb)
    });
}

struct ManifestMeta {
    id: Digest,
    label: Untrusted<String>,
    created: String,
}

struct LoadFailure {
    err: TemplateError,
    meta: Option<ManifestMeta>,
}

fn load_fail(err: TemplateError, meta: Option<ManifestMeta>) -> Box<LoadFailure> {
    Box::new(LoadFailure { err, meta })
}

impl Template {
    /// Loads and verifies a template package from `source` using [`LoadLimits::default`].
    pub fn load(source: &dyn PackageSource) -> Result<Self, TemplateError> {
        Self::load_with_limits(source, None, LoadLimits::default())
    }

    /// Loads and verifies a template package, also asserting that its manifest digest equals
    /// `expected_id`.
    pub fn load_expected(source: &dyn PackageSource, expected_id: Digest) -> Result<Self, TemplateError> {
        Self::load_with_limits(source, Some(expected_id), LoadLimits::default())
    }

    /// Loads and verifies a template package under explicit resource `limits`.
    ///
    /// Strict fail-closed check order (D0):
    /// 1. Open and bounded-read `template.json` (`<= max_manifest_bytes`), before calling `list()`
    ///    or opening any blob (`REQ-004`, `AC-4`).
    /// 2. Bounded JSON parse and strict schema v1 validation (`REQ-004`).
    /// 3. RFC 8785 canonicality check and manifest digest computation (`REQ-001`, `REQ-002`, `REQ-003`).
    /// 4. Bounded directory listing verifying exact membership, regular-file kinds, zero unnamed
    ///    entries, and presence of every listed blob (`REQ-001`, `REQ-003`, `AC-2`).
    /// 5. Streaming SHA-256 verification of every listed blob in ascending digest order using a
    ///    single reusable 64 KiB buffer (`REQ-003`, `AC-2`), up to `max_package_bytes` in all
    ///    ([`TemplateError::is_input_limit`]).
    pub fn load_with_limits(
        source: &dyn PackageSource,
        expected_id: Option<Digest>,
        limits: LoadLimits,
    ) -> Result<Self, TemplateError> {
        load_inner(source, expected_id, limits, &|| false).map_err(|f| f.err)
    }

    /// Probes one candidate package directory for `project.list_templates@1`.
    ///
    /// - Returns `Ok` summary with `status: Valid` when full verification succeeds.
    /// - Returns `None` when the folder is not a template package (`template.json` is absent from
    ///   the folder).
    /// - Returns `Some` summary with `status: Invalid` when `template.json` is present (or
    ///   refused by policy) and any validation, canonicality, membership, policy, or blob
    ///   integrity check fails — preserving `id`, `label` and `created` whenever `template.json`
    ///   itself parsed and verified canonically (`REQ-005`, `AC-3`).
    pub fn probe_summary(source: &dyn PackageSource) -> Option<TemplateSummary> {
        Self::probe_summary_with_limits(source, LoadLimits::default())
    }

    /// Like [`Template::probe_summary`] with explicit [`LoadLimits`].
    pub fn probe_summary_with_limits(source: &dyn PackageSource, limits: LoadLimits) -> Option<TemplateSummary> {
        // Never stopped, so there is always an answer.
        Self::probe_summary_until(source, limits, &|| false).ok().flatten()
    }

    /// Like [`Template::probe_summary_with_limits`], but ends with [`TemplateError::Cancelled`], its
    /// only error, soon after `stop` says so: it is asked before every [`STREAM_BUF_BYTES`] of a blob.
    pub fn probe_summary_until(
        source: &dyn PackageSource,
        limits: LoadLimits,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<TemplateSummary>, TemplateError> {
        let limits = limits.clamped();
        let handle = Untrusted::new(source.handle().to_string());
        Ok(match load_inner(source, None, limits, stop) {
            Ok(tpl) => Some(TemplateSummary {
                handle: tpl.root_handle,
                id: Some(tpl.id),
                label: Some(tpl.manifest.label),
                created: Some(tpl.manifest.created),
                status: TemplateStatus::Valid,
                error: None,
            }),
            Err(failure) => match (failure.err, failure.meta) {
                (TemplateError::Cancelled, _) => return Err(TemplateError::Cancelled),
                (TemplateError::NotFound(_), None) => None,
                (err, meta) => {
                    let (id, label, created) = match meta {
                        Some(m) => (Some(m.id), Some(m.label), Some(m.created)),
                        None => (None, None, None),
                    };
                    Some(TemplateSummary {
                        handle,
                        id,
                        label,
                        created,
                        status: TemplateStatus::Invalid,
                        error: Some(Untrusted::new(truncate_summary_error(&err.to_string()))),
                    })
                }
            },
        })
    }
}

fn load_inner(
    source: &dyn PackageSource,
    expected_id: Option<Digest>,
    limits: LoadLimits,
    stop: &dyn Fn() -> bool,
) -> Result<Template, Box<LoadFailure>> {
    let limits = limits.clamped();

    // Step 1: open and bounded-read `template.json` BEFORE listing or opening any blob (REQ-004).
    let mut manifest_reader = source.open_file(MANIFEST_FILE).map_err(|e| load_fail(e, None))?;
    let raw = read_bounded(manifest_reader.as_mut(), limits.max_manifest_bytes, MANIFEST_FILE)
        .map_err(|e| load_fail(e, None))?;

    // Steps 2 & 3: bounded JSON parse, schema v1 validation, RFC 8785 canonicality & digest.
    let (manifest, id) = TemplateManifest::parse_canonical_with_limits(&raw, limits).map_err(|e| load_fail(e, None))?;

    let meta = ManifestMeta { id, label: manifest.label.clone(), created: manifest.created.clone() };

    if let Some(exp) = expected_id {
        if id != exp {
            return Err(load_fail(
                TemplateError::Integrity {
                    item: MANIFEST_FILE.to_string(),
                    detail: format!("manifest digest {id} does not match expected {exp}"),
                },
                Some(meta),
            ));
        }
    }

    // Step 4: bounded directory listing and exact package membership check.
    let listing = source.list(limits.max_package_entries).map_err(|e| load_fail(e, Some(meta_clone(&meta))))?;
    if listing.entries.len().saturating_add(listing.unnamed) > limits.max_package_entries {
        return Err(load_fail(
            input_limit_err(format!("package listing exceeds {} entry limit", limits.max_package_entries)),
            Some(meta),
        ));
    }
    let mut listed_map: BTreeMap<&str, PackageEntryKind> = BTreeMap::new();
    for entry in &listing.entries {
        let name = entry.name.as_untrusted_str();
        if listed_map.insert(name, entry.kind).is_some() {
            return Err(load_fail(
                TemplateError::Integrity {
                    item: name.to_string(),
                    detail: "duplicate entry in package listing".to_string(),
                },
                Some(meta),
            ));
        }
    }

    let expected_blobs: BTreeMap<&str, Digest> = manifest.blobs.iter().map(|d| (d.hex(), *d)).collect();
    let mut saw_manifest = false;
    let mut listed_blobs: BTreeSet<&str> = BTreeSet::new();

    // Iterating `BTreeMap` guarantees strict ascending UTF-8 byte order (D0).
    for (&name, &kind) in &listed_map {
        if name == MANIFEST_FILE {
            if kind != PackageEntryKind::File {
                return Err(load_fail(
                    TemplateError::Integrity {
                        item: MANIFEST_FILE.to_string(),
                        detail: "template.json is not a regular file".to_string(),
                    },
                    Some(meta),
                ));
            }
            saw_manifest = true;
        } else if expected_blobs.contains_key(name) {
            if kind != PackageEntryKind::File {
                return Err(load_fail(
                    TemplateError::Integrity {
                        item: name.to_string(),
                        detail: "listed blob entry is not a regular file".to_string(),
                    },
                    Some(meta),
                ));
            }
            listed_blobs.insert(name);
        } else {
            let detail = match kind {
                PackageEntryKind::File => "unlisted file in template package",
                _ => "unlisted non-file entry in template package",
            };
            return Err(load_fail(
                TemplateError::Integrity { item: name.to_string(), detail: detail.to_string() },
                Some(meta),
            ));
        }
    }

    if !saw_manifest {
        return Err(load_fail(
            TemplateError::Integrity {
                item: MANIFEST_FILE.to_string(),
                detail: "template.json is missing from package listing".to_string(),
            },
            Some(meta),
        ));
    }

    if listing.unnamed > 0 {
        return Err(load_fail(
            TemplateError::Integrity {
                item: UNNAMED_ENTRY_LABEL.to_string(),
                detail: format!(
                    "package contains {} unnamed entry(s) (non-handle-safe name or refused by root policy)",
                    listing.unnamed
                ),
            },
            Some(meta),
        ));
    }

    // Check missing blobs in ascending digest order (`manifest.blobs` is strictly sorted).
    for &digest in &manifest.blobs {
        let fname = blob_filename(&digest);
        if !listed_blobs.contains(fname) {
            return Err(load_fail(
                TemplateError::Integrity {
                    item: fname.to_string(),
                    detail: format!("listed blob {digest} is missing"),
                },
                Some(meta),
            ));
        }
    }

    // Step 5: stream-verify every listed blob in ascending digest order with a single 64 KiB buffer.
    let mut buf = vec![0u8; STREAM_BUF_BYTES];
    let mut left = limits.max_package_bytes;
    for &digest in &manifest.blobs {
        let fname = blob_filename(&digest);
        let mut reader = match source.open_file(fname) {
            Ok(r) => r,
            Err(TemplateError::NotFound(_)) => {
                return Err(load_fail(
                    TemplateError::Integrity {
                        item: fname.to_string(),
                        detail: format!("listed blob {digest} is missing"),
                    },
                    Some(meta),
                ));
            }
            Err(e) => return Err(load_fail(e, Some(meta))),
        };
        match verify_blob_stream(reader.as_mut(), digest, (limits.max_blob_bytes, left), &mut buf, stop) {
            Ok(read) => left = left.saturating_sub(read),
            Err(e) => return Err(load_fail(e, Some(meta))),
        }
    }

    Ok(Template { id, manifest, root_handle: Untrusted::new(source.handle().to_string()) })
}

fn meta_clone(m: &ManifestMeta) -> ManifestMeta {
    ManifestMeta { id: m.id, label: m.label.clone(), created: m.created.clone() }
}

fn read_bounded(reader: &mut dyn Read, max_bytes: usize, name: &str) -> Result<Vec<u8>, TemplateError> {
    let cap = (max_bytes as u64).saturating_add(1);
    let mut limited = reader.take(cap);
    let mut out = Vec::new();
    let mut chunk = [0u8; STREAM_BUF_BYTES];
    loop {
        match limited.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(out.len());
                if n > remaining {
                    return Err(input_limit_err(format!("{name} exceeds {max_bytes} byte limit")));
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(TemplateError::Io(format!("failed reading {name}: {:?}", e.kind())));
            }
        }
    }
    Ok(out)
}

/// Checks one blob and returns its size. `limits` are the bytes a blob may have, and those that the
/// package may still have.
fn verify_blob_stream(
    reader: &mut dyn Read,
    expected: Digest,
    limits: (u64, u64),
    buf: &mut [u8],
    stop: &dyn Fn() -> bool,
) -> Result<u64, TemplateError> {
    let (max_blob_bytes, left_in_package) = limits;
    let fname = blob_filename(&expected);
    let mut hasher = Sha256Hasher::new();
    let mut total: u64 = 0;
    loop {
        if stop() {
            return Err(TemplateError::Cancelled);
        }
        match reader.read(buf) {
            Ok(0) => break,
            Ok(n) => {
                total = match total.checked_add(n as u64) {
                    Some(next) if next <= max_blob_bytes => next,
                    _ => {
                        return Err(TemplateError::Integrity {
                            item: fname.to_string(),
                            detail: format!("blob exceeds {max_blob_bytes} byte size limit"),
                        });
                    }
                };
                if total > left_in_package {
                    return Err(input_limit_err("the blobs of the package together exceed its byte limit"));
                }
                hasher.update(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(TemplateError::Io(format!("failed reading blob {fname}: {:?}", e.kind())));
            }
        }
    }
    let actual = Digest::from_bytes(hasher.finalize_bytes());
    if actual != expected {
        return Err(TemplateError::Integrity {
            item: fname.to_string(),
            detail: format!("blob digest mismatch: expected {expected}, computed {actual}"),
        });
    }
    Ok(total)
}

// ------------------------------------------------------------------ validation helpers

fn reject_unknown_keys(map: &BTreeMap<String, CValue>, allowed: &[&str], context: &str) -> Result<(), TemplateError> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(TemplateError::Validation(format!(
                "{context} contains unknown field {:?}",
                truncate_ascii(key)
            )));
        }
    }
    Ok(())
}

fn req_str<'a>(map: &'a BTreeMap<String, CValue>, field: &str, context: &str) -> Result<&'a str, TemplateError> {
    match map.get(field) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        Some(_) => Err(TemplateError::Validation(format!("{context}.{field} must be a string"))),
        None => Err(TemplateError::Validation(format!("{context} missing required field \"{field}\""))),
    }
}

fn check_valid_uuid(uuid: Uuid, field: &str) -> Result<(), TemplateError> {
    if uuid == Uuid::NIL || uuid == Uuid::MAX {
        return Err(TemplateError::Validation(format!("{field} must not be nil or max UUID")));
    }
    Ok(())
}

fn parse_strict_uuid(s: &str, field: &str) -> Result<Uuid, TemplateError> {
    let uuid = Uuid::parse(s).map_err(|_| TemplateError::Validation(format!("{field} must be a valid UUID")))?;
    if s != uuid.to_string() {
        return Err(TemplateError::Validation(format!("{field} must be lowercase canonical UUID")));
    }
    check_valid_uuid(uuid, field)?;
    Ok(uuid)
}

fn parse_strict_meta_target(s: &str, section: &str) -> Result<MetaTarget, TemplateError> {
    if s == PROJECT_TARGET {
        return Ok(MetaTarget::Project);
    }
    let uuid = Uuid::parse(s).map_err(|_| {
        TemplateError::Validation(format!(
            "{section} target must be \"project\" or a lowercase UUID, got {:?}",
            truncate_ascii(s)
        ))
    })?;
    if s != uuid.to_string() {
        return Err(TemplateError::Validation(format!(
            "{section} target {:?} must be lowercase canonical UUID",
            truncate_ascii(s)
        )));
    }
    check_valid_uuid(uuid, &format!("{section} target"))?;
    Ok(MetaTarget::Element(uuid))
}

fn req_uuid(map: &BTreeMap<String, CValue>, field: &str, context: &str) -> Result<Uuid, TemplateError> {
    let s = req_str(map, field, context)?;
    parse_strict_uuid(s, &format!("{context}.{field}"))
}

fn is_setting_key(k: &str) -> bool {
    k.len() <= MAX_SETTING_KEY_BYTES && is_type_id(k)
}

fn validate_group_hierarchy(parents: &BTreeMap<Uuid, Option<Uuid>>) -> Result<(), TemplateError> {
    for (&gid, &parent) in parents {
        let mut seen = BTreeSet::new();
        seen.insert(gid);
        let mut cur = parent;
        let mut depth = 0usize;
        while let Some(pid) = cur {
            if !seen.insert(pid) {
                return Err(TemplateError::Validation(format!("group {gid} is part of a parent cycle")));
            }
            depth += 1;
            if depth > MAX_GROUP_DEPTH {
                return Err(TemplateError::Validation(format!(
                    "group {gid} exceeds maximum hierarchy depth {MAX_GROUP_DEPTH}"
                )));
            }
            match parents.get(&pid) {
                Some(&next) => cur = next,
                None => {
                    return Err(TemplateError::Validation(format!("group {gid} references unknown parent {pid}")));
                }
            }
        }
    }
    Ok(())
}

fn check_cvalue_finite(root: &CValue) -> Result<(), TemplateError> {
    let mut stack = vec![root];
    while let Some(v) = stack.pop() {
        match v {
            CValue::Num(f) | CValue::F64Bits(f) => {
                if !f.is_finite() {
                    return Err(TemplateError::Validation("non-finite floating-point number is forbidden".into()));
                }
            }
            CValue::Arr(items) => {
                for item in items {
                    stack.push(item);
                }
            }
            CValue::Obj(map) => {
                for val in map.values() {
                    stack.push(val);
                }
            }
            CValue::Null | CValue::Bool(_) | CValue::Str(_) | CValue::I64(_) | CValue::U64(_) => {}
        }
    }
    Ok(())
}

/// Validates a strict RFC 3339 UTC timestamp: `YYYY-MM-DDTHH:MM:SSZ` or
/// `YYYY-MM-DDTHH:MM:SS.<1..=9 digits>Z`, with full Gregorian calendar and leap-year checks.
pub fn validate_rfc3339_utc(s: &str) -> Result<(), TemplateError> {
    let b = s.as_bytes();
    if b.len() < 20 || b.len() > 30 || !b.is_ascii() {
        return Err(TemplateError::Validation("created must be an RFC 3339 UTC timestamp".into()));
    }
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[b.len() - 1] != b'Z' {
        return Err(TemplateError::Validation("created must be an RFC 3339 UTC timestamp ending in Z".into()));
    }
    let year = parse_ascii_u32(&b[0..4])?;
    let month = parse_ascii_u32(&b[5..7])?;
    let day = parse_ascii_u32(&b[8..10])?;
    let hour = parse_ascii_u32(&b[11..13])?;
    let minute = parse_ascii_u32(&b[14..16])?;
    let second = parse_ascii_u32(&b[17..19])?;

    if !(1..=12).contains(&month) {
        return Err(TemplateError::Validation("created timestamp month out of range".into()));
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return Err(TemplateError::Validation("created timestamp day out of range for month/year".into()));
    }
    if hour > 23 || minute > 59 || second > 59 {
        return Err(TemplateError::Validation("created timestamp time field out of range".into()));
    }

    if b.len() > 20 {
        if b[19] != b'.' {
            return Err(TemplateError::Validation("created timestamp fractional seconds malformed".into()));
        }
        let frac = &b[20..b.len() - 1];
        if frac.is_empty() || frac.len() > 9 || !frac.iter().all(u8::is_ascii_digit) {
            return Err(TemplateError::Validation("created timestamp fractional seconds must be 1..=9 digits".into()));
        }
    }
    Ok(())
}

fn parse_ascii_u32(bytes: &[u8]) -> Result<u32, TemplateError> {
    let mut acc: u32 = 0;
    for &c in bytes {
        if !c.is_ascii_digit() {
            return Err(TemplateError::Validation("created timestamp contains non-digit in date/time field".into()));
        }
        acc = acc * 10 + u32::from(c - b'0');
    }
    Ok(acc)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn truncate_ascii(s: &str) -> String {
    s.chars().take(64).filter(|c| c.is_ascii_graphic() || *c == ' ').collect()
}
