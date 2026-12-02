//! Template packages: format, digest, integrity checks and the listing summary. Spec node
//! `CORE.PRJ.TPL.PKG` (CONSTITUTION C6 untrusted text, §4 ordered collections only, §8 bounded
//! parsing and no panics).
//!
//! **Package** (REQ-001). A template package is a folder that holds exactly
//!
//! - [`MANIFEST_FILE`] (`template.json`): the manifest, schema version 1, in RFC 8785 canonical
//!   form as `fid-canon` writes it, with no byte before or after;
//! - one blob file for every entry of the manifest's `blobs`, named by the blob's SHA-256:
//!   its 64 lowercase hex digits followed by `.blob` ([`blob_file_name`]);
//!
//! and nothing else. The template ID is `sha256:` plus the hex SHA-256 of the manifest bytes
//! ([`template_id`], REQ-002), so the same content always has the same ID.
//!
//! **Manifest, schema version 1** ([`TemplateManifest`]). An object with exactly these eleven
//! members; every object in it is closed (an unknown member is refused):
//!
//! - `schema_version`: the number `1`.
//! - `label`: a string under the container label rules of `CORE.PRJ.CONT.HIER` (1 to 256
//!   characters, no control or bidi control character, NFC).
//! - `created`: the UTC time `YYYY-MM-DDTHH:MM:SSZ` of a real calendar second
//!   ([`is_utc_timestamp`]).
//! - `source_project_digest`: the `sha256:` digest of the project state the template was
//!   taken from.
//! - `plan`: `{"id", "label"}`, the template's Plan; `label` is a label string or `null`.
//! - `groups`: an array of `{"id", "name", "parent"}`, ascending by `id`; `parent` is another
//!   group's `id`, or `null` for the tree root; at most [`MAX_GROUP_DEPTH`] deep, no cycle.
//! - `elements`: an array of `{"definition", "id", "meta", "name", "parent", "type",
//!   "visible"}`, ascending by `id`: the `ElementCreated` body of `CORE.PRJ.TREE.MODEL`
//!   (`parent` a group `id`, or `null` for the root) plus `definition`, which is `null` or the
//!   digest of the blob that holds the element's parameters and must be listed in `blobs`.
//! - `tags`: an object from a target (`"project"` or an element `id`) to a non-empty ascending
//!   array of tags under the `CORE.PRJ.META` rules (1 to 64 characters, NFC, at most 64).
//! - `metadata`: an object from a target to a non-empty object of metadata key to string
//!   value under the `CORE.PRJ.META` rules (key `[a-z0-9_.-]{1,64}`, value at most 4,096 bytes).
//!   `CORE.PRJ.META` sets no count of keys per target, so this schema sets none either: the
//!   byte and node limits of the manifest bound it.
//! - `settings`: an object of at most [`MAX_SETTINGS`] members, from a project-scope setting
//!   key to any JSON value. The key and the count are the settings layer's (`CORE.STO.SET`
//!   REQ-001 and `fid_store::settings`; [`is_setting_key`]): dotted lowercase segments
//!   `[a-z][a-z0-9_]*`, at least two, at most 128 bytes, and at most 4,096 settings. A value
//!   is content: it is checked against its setting's schema when the template is
//!   instantiated, not here.
//! - `blobs`: an array of `sha256:` digests, ascending, no repeat: the blob files of the
//!   package.
//!
//! IDs are canonical lowercase UUID text and are pairwise distinct across the plan, the groups
//! and the elements. Arrays that stand for sets are sorted and an empty tag list or metadata
//! object is left out, so one content has one canonical manifest. Version 1 treats the groups
//! and the elements as sets too: it has no member for the order of the children of a group
//! (`child_order` of `CORE.PRJ.TREE.MODEL`), and the array position cannot carry it because
//! both arrays ascend by `id`. Whether a template keeps that order is open (the leaf's Open
//! questions). A template holds no measured data, no stage and no Run: the schema has no
//! member for them. Checks run in this order and the first failure is returned:
//! `schema_version`, the member names, `blobs`, `label`, `created`, `source_project_digest`,
//! `plan`, `groups`, `elements`, `tags`, `metadata`, `settings`.
//!
//! **Loading** ([`Template::load`], REQ-003, REQ-004). This crate is in the model layer and has
//! no file access: a package is read through a [`PackageSource`]. `fid-project-cmd` implements
//! it over the bus file policy (`CORE.BUS.POL.FS`); tests implement it in memory. The steps, in
//! order, each failing closed:
//!
//! 1. Read `template.json`, at most [`MAX_MANIFEST_BYTES`] (64 MiB) plus one byte. A longer
//!    file is `validation` (`manifest_too_large`). No folder listing and no blob is read before
//!    step 5. A read that fails, here or in step 6, is `io`: a fault is never taken for the
//!    end of the data, and a short read is not the end either.
//! 2. Parse it as JSON within [`MAX_MANIFEST_DEPTH`] and [`MAX_MANIFEST_NODES`] (duplicate keys
//!    refused): `validation` (`json`).
//! 3. Check it against the schema above: `validation` (`schema`).
//! 4. Recompute the canonical form and compare it with the stored bytes: a manifest that is not
//!    its own canonical form has another digest than its content, `integrity`
//!    (`not_canonical`) naming `template.json`. The ID is the digest of the stored bytes.
//! 5. List the folder (at most [`MAX_PACKAGE_ENTRIES`] entries, else `too_many_entries`). The
//!    first entry, in name order, that is neither `template.json` nor a listed blob file is
//!    `integrity` (`unlisted`), named only once the source confirms it
//!    ([`PackageSource::confirm`]); if the source does not confirm it, the package is
//!    `integrity` (`unconfirmed`) on the folder, with no name. Entries whose names the source
//!    cannot address ([`EntryName::Other`]) are looked at after those: one of them alone is
//!    `unconfirmed` on the folder too. Then the first listed blob, in manifest order, with no
//!    file is `integrity` (`missing`). A listing that cannot be had is never read as "nothing
//!    unlisted": a folder that is gone, and a listing without the `template.json` that was
//!    just read, are `integrity` (`unconfirmed`) on the folder; a folder the source reports as
//!    not plain is `not_plain_file` on the folder; a refused or failed listing or confirmation
//!    is the source's `access` or `io`.
//! 6. Hash every blob file in manifest order by streaming SHA-256, at most [`MAX_BLOB_BYTES`]
//!    per blob and [`MAX_PACKAGE_BLOB_BYTES`] per package (`too_large`). The first one whose
//!    digest differs from its name is `integrity` (`digest_mismatch`); one the source will not
//!    open as a plain file is `integrity` (`not_plain_file`).
//!
//! Every `integrity` error names its item: an entry name of the package folder, or `.` for the
//! folder itself. Determinism D0 given the package bytes.
//!
//! **Untrusted text (C6).** Every string of a package is content: the label, names, tags,
//! metadata, `meta`, `settings` and the entry names of the folder. They are typed
//! [`Untrusted`] or documented as such, stored and returned verbatim, never interpreted. Error
//! details written here never quote package text; the one channel for it is the `item` of an
//! `integrity` error, which results carry as untrusted text.
//!
//! **Listing** ([`summarize`], [`sort_summaries`], REQ-005). One [`TemplateSummary`] per
//! package that was found, that is, whose `template.json` the source opened or reported as
//! not a plain file: handle, ID, label and creation time, `valid` or `invalid` with the
//! problem. The order is by label, then ID, then handle, each compared as UTF-8 bytes (code
//! point order, no locale); a missing label or ID sorts as the empty string.

use crate::container::Label;
use crate::id::Uuid;
use crate::meta::{validate_meta_value, MetaKey, MetaTarget, Tag, Untrusted, MAX_TAGS_PER_TARGET, PROJECT_TARGET};
use crate::tree::{is_type_id, ElementName, MAX_GROUP_DEPTH, RESERVED_TYPE_PREFIX};
use fid_canon::{digest_bytes, parse_with_budget, to_canonical_bytes, CValue, CanonError};
use fid_types::Digest;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{ErrorKind, Read};

/// Command name, without major: the listing of template packages.
pub const LIST_TEMPLATES: &str = "project.list_templates";
/// The manifest file of a package.
pub const MANIFEST_FILE: &str = "template.json";
/// The manifest schema version this module reads.
pub const SCHEMA_VERSION: u32 = 1;
/// The extension of a blob file (after the 64 hex digits and a dot).
pub const BLOB_EXTENSION: &str = "blob";
/// The item of an `integrity` error about the package folder itself.
pub const PACKAGE_ITEM: &str = ".";
/// Largest `template.json`, in bytes (REQ-004): 64 MiB, the `fid-canon` input limit.
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024 * 1024;
/// Deepest nesting of arrays and objects in a manifest.
pub const MAX_MANIFEST_DEPTH: usize = 32;
/// Most JSON values and object keys in a manifest; bounds the parsed tree.
pub const MAX_MANIFEST_NODES: usize = 4_000_000;
/// Most groups in a manifest.
pub const MAX_GROUPS: usize = 100_000;
/// Most element definitions in a manifest.
pub const MAX_ELEMENTS: usize = 100_000;
/// Most project-scope settings in a manifest: as many as the settings layer declares at most
/// (`fid_store::settings::MAX_SETTINGS`, `CORE.STO.SET`). This crate links no store; a test in
/// `fid-project-cmd` holds the two values, and the two key rules, against each other.
pub const MAX_SETTINGS: usize = 4_096;
/// Longest setting key, in bytes (`fid_store::settings::MAX_KEY_BYTES`).
pub const MAX_SETTING_KEY_BYTES: usize = 128;
/// Most blobs of a package.
pub const MAX_BLOBS: usize = 65_536;
/// Most entries of a package folder: every blob and the manifest.
pub const MAX_PACKAGE_ENTRIES: usize = MAX_BLOBS + 1;
/// Largest blob, in bytes: 1 GiB.
pub const MAX_BLOB_BYTES: u64 = 1024 * 1024 * 1024;
/// Most blob bytes of one package: 4 GiB.
pub const MAX_PACKAGE_BLOB_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Bytes hashed between two looks at the cancel flag.
const HASH_CHUNK: usize = 64 * 1024;

const TOP_MEMBERS: [&str; 11] = [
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
const PLAN_MEMBERS: [&str; 2] = ["id", "label"];
const GROUP_MEMBERS: [&str; 3] = ["id", "name", "parent"];
const ELEMENT_MEMBERS: [&str; 7] = ["definition", "id", "meta", "name", "parent", "type", "visible"];

// ------------------------------------------------------------------ errors

/// Why a manifest is `validation`. Wire strings are stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValidationKind {
    /// `template.json` is longer than the manifest limit (`manifest_too_large`).
    TooLarge,
    /// The bytes are not acceptable JSON, or exceed the nesting or node budget (`json`).
    Json,
    /// The value breaks the schema of version 1 (`schema`).
    Schema,
}

impl ValidationKind {
    /// Every kind, in declaration order.
    pub const ALL: [ValidationKind; 3] = [ValidationKind::TooLarge, ValidationKind::Json, ValidationKind::Schema];

    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            ValidationKind::TooLarge => "manifest_too_large",
            ValidationKind::Json => "json",
            ValidationKind::Schema => "schema",
        }
    }
}

/// Why a package is `integrity`. Wire strings are stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntegrityKind {
    /// The stored manifest is not its own canonical form (`not_canonical`).
    NotCanonical,
    /// The folder holds an entry the manifest does not list (`unlisted`).
    Unlisted,
    /// A listed blob has no file (`missing`).
    Missing,
    /// A blob file's bytes do not hash to its name (`digest_mismatch`).
    DigestMismatch,
    /// An entry is not a plain regular file the source may open: a link, a file with a second
    /// hard link, a folder or a special file (`not_plain_file`).
    NotPlainFile,
    /// A blob, or all blobs together, exceed the byte limit (`too_large`).
    TooLarge,
    /// The folder holds more than [`MAX_PACKAGE_ENTRIES`] entries (`too_many_entries`).
    TooManyEntries,
    /// The folder holds an entry that is not a package file and whose name is not reported:
    /// the source could not confirm it (for example the folder changed while it was read),
    /// or it is not a plain file name (`unconfirmed`).
    Unconfirmed,
}

impl IntegrityKind {
    /// Every kind, in declaration order.
    pub const ALL: [IntegrityKind; 8] = [
        IntegrityKind::NotCanonical,
        IntegrityKind::Unlisted,
        IntegrityKind::Missing,
        IntegrityKind::DigestMismatch,
        IntegrityKind::NotPlainFile,
        IntegrityKind::TooLarge,
        IntegrityKind::TooManyEntries,
        IntegrityKind::Unconfirmed,
    ];

    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            IntegrityKind::NotCanonical => "not_canonical",
            IntegrityKind::Unlisted => "unlisted",
            IntegrityKind::Missing => "missing",
            IntegrityKind::DigestMismatch => "digest_mismatch",
            IntegrityKind::NotPlainFile => "not_plain_file",
            IntegrityKind::TooLarge => "too_large",
            IntegrityKind::TooManyEntries => "too_many_entries",
            IntegrityKind::Unconfirmed => "unconfirmed",
        }
    }

    /// A sentence for people; it never quotes package text.
    pub const fn describe(self) -> &'static str {
        match self {
            IntegrityKind::NotCanonical => "the manifest is not in RFC 8785 canonical form",
            IntegrityKind::Unlisted => "the folder holds an entry the manifest does not list",
            IntegrityKind::Missing => "a blob the manifest lists has no file",
            IntegrityKind::DigestMismatch => "the bytes of a blob file do not hash to its name",
            IntegrityKind::NotPlainFile => "an entry is not a plain regular file",
            IntegrityKind::TooLarge => "the blobs exceed the byte limit",
            IntegrityKind::TooManyEntries => "the folder holds too many entries",
            IntegrityKind::Unconfirmed => "the folder holds an entry that is not a package file; its name is withheld",
        }
    }
}

/// Why a template package was refused. Codes are stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    /// The manifest is too large, not JSON or breaks its schema (`validation`). The detail
    /// names the member; it never quotes package text.
    Validation { kind: ValidationKind, detail: String },
    /// The package is not intact (`integrity`). `item` is the first failing item: an entry
    /// name of the package folder (untrusted text) or [`PACKAGE_ITEM`].
    Integrity { kind: IntegrityKind, item: String },
    /// There is no package: no such folder, or no `template.json` in it (`not_found`).
    NotFound(String),
    /// The source refused the read by its access rules (`access`); `code` and `reason` are
    /// the source's own, for `fid-project-cmd` the bus error's.
    Access { code: String, reason: String, detail: String },
    /// The source failed to read (`io`).
    Io(String),
    /// The caller's cancel flag was set (`cancelled`).
    Cancelled,
    /// A bug: a value that parsed has no canonical form, or the source broke its contract
    /// (`internal`).
    Internal(String),
}

impl TemplateError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            TemplateError::Validation { .. } => "validation",
            TemplateError::Integrity { .. } => "integrity",
            TemplateError::NotFound(_) => "not_found",
            TemplateError::Access { .. } => "access",
            TemplateError::Io(_) => "io",
            TemplateError::Cancelled => "cancelled",
            TemplateError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            TemplateError::Validation { kind, detail } => write!(f, "{code}: {}: {detail}", kind.as_str()),
            TemplateError::Integrity { kind, item } => write!(f, "{code}: {}: {item}", kind.as_str()),
            TemplateError::Access { code: c, reason, detail } => write!(f, "{code}: {c}/{reason}: {detail}"),
            TemplateError::NotFound(m) | TemplateError::Io(m) | TemplateError::Internal(m) => write!(f, "{code}: {m}"),
            TemplateError::Cancelled => f.write_str(code),
        }
    }
}

impl std::error::Error for TemplateError {}

fn integrity(kind: IntegrityKind, item: &str) -> TemplateError {
    TemplateError::Integrity { kind, item: item.to_string() }
}

// ------------------------------------------------------------------ the source port

/// Why a [`PackageSource`] could not serve a read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// No such entry (or, for the folder, no such folder).
    Missing,
    /// The entry exists but is not a plain regular file the source may open.
    NotPlain(String),
    /// The folder holds more entries than asked for.
    TooMany,
    /// The source's access rules refuse the read; `code` and `reason` are the source's own.
    Denied { code: String, reason: String, detail: String },
    /// The read failed.
    Io(String),
}

/// One entry name of a package folder, as a source reports it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryName {
    /// A name the source can address (for the bus file policy: a plain file name).
    Plain(String),
    /// Any other name: not UTF-8, or not a plain file name. It cannot be a package file.
    Other,
}

/// Read access to one package folder. The loader reads a package only through this trait, so
/// the model layer needs no file system and no bus. Every name it receives and every byte it
/// reads is untrusted (C6).
pub trait PackageSource {
    /// The handle of the package folder, for results. Never a file-system path.
    fn handle(&self) -> &str;
    /// Opens `template.json`.
    fn open_manifest(&self) -> Result<Box<dyn Read + '_>, SourceError>;
    /// The name of every entry of the folder (files, folders, links alike), in any order;
    /// [`SourceError::TooMany`] if there are more than `max`.
    fn entries(&self, max: usize) -> Result<Vec<EntryName>, SourceError>;
    /// Whether an entry called `name` is in the folder, checked by the source's own access
    /// rules. The loader asks before it names an unlisted entry in an error, so a name is
    /// never reported unless the source vouches for it.
    fn confirm(&self, name: &str) -> Result<bool, SourceError>;
    /// Opens the entry `name` (a blob file) for reading.
    fn open_entry(&self, name: &str) -> Result<Box<dyn Read + '_>, SourceError>;
}

/// Byte limits of one load. A caller can tighten a limit but never raise it above the
/// constants of this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    manifest_bytes: usize,
    blob_bytes: u64,
    package_bytes: u64,
}

impl Limits {
    /// [`MAX_MANIFEST_BYTES`], [`MAX_BLOB_BYTES`] and [`MAX_PACKAGE_BLOB_BYTES`].
    pub const DEFAULT: Limits = Limits {
        manifest_bytes: MAX_MANIFEST_BYTES,
        blob_bytes: MAX_BLOB_BYTES,
        package_bytes: MAX_PACKAGE_BLOB_BYTES,
    };

    /// Limits no larger than the defaults: each argument is clamped to its constant.
    pub fn tighter(manifest_bytes: usize, blob_bytes: u64, package_bytes: u64) -> Limits {
        Limits {
            manifest_bytes: manifest_bytes.min(MAX_MANIFEST_BYTES),
            blob_bytes: blob_bytes.min(MAX_BLOB_BYTES),
            package_bytes: package_bytes.min(MAX_PACKAGE_BLOB_BYTES),
        }
    }

    /// Largest manifest, in bytes.
    pub fn manifest_bytes(&self) -> usize {
        self.manifest_bytes
    }

    /// Largest blob, in bytes.
    pub fn blob_bytes(&self) -> u64 {
        self.blob_bytes
    }

    /// Most blob bytes of the package.
    pub fn package_bytes(&self) -> u64 {
        self.package_bytes
    }
}

impl Default for Limits {
    fn default() -> Limits {
        Limits::DEFAULT
    }
}

// ------------------------------------------------------------------ names and IDs

/// The template ID of manifest bytes: `sha256:` plus the hex SHA-256 (REQ-002). For a loaded
/// package these are the stored bytes, which are the canonical ones.
pub fn template_id(manifest_bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(manifest_bytes).0)
}

/// The file name of the blob with this digest: 64 hex digits, a dot, [`BLOB_EXTENSION`].
pub fn blob_file_name(digest: &Digest) -> String {
    format!("{}.{BLOB_EXTENSION}", digest.hex())
}

/// The digest a blob file name stands for; `None` if `name` is not a blob file name.
pub fn blob_digest_of(name: &str) -> Option<Digest> {
    let hex = name.strip_suffix(BLOB_EXTENSION)?.strip_suffix('.')?;
    Digest::parse(&format!("sha256:{hex}")).ok()
}

/// Whether `s` is `YYYY-MM-DDTHH:MM:SSZ` and names a real second of the proleptic Gregorian
/// calendar (no leap second). One instant has one spelling, as content addressing needs.
pub fn is_utc_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    let number = |from: usize, to: usize| -> Option<u32> {
        let mut n = 0u32;
        for c in b.get(from..to)? {
            if !c.is_ascii_digit() {
                return None;
            }
            n = n * 10 + u32::from(c - b'0');
        }
        Some(n)
    };
    let punctuation = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':'), (19, b'Z')];
    if b.len() != 20 || punctuation.iter().any(|(at, c)| b.get(*at) != Some(c)) {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (number(0, 4), number(5, 7), number(8, 10)) else {
        return false;
    };
    let (Some(hour), Some(minute), Some(second)) = (number(11, 13), number(14, 16), number(17, 19)) else {
        return false;
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day) && hour < 24 && minute < 60 && second < 60
}

/// Whether `s` is a project-scope setting key as the settings layer declares one (`CORE.STO.SET`
/// REQ-001): `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$`, that is at least two dotted segments,
/// each starting with a lowercase letter, and at most [`MAX_SETTING_KEY_BYTES`] bytes. The rule
/// is restated here because this crate links no store; a test in `fid-project-cmd` holds it
/// against `fid_store::settings::is_valid_key`.
pub fn is_setting_key(s: &str) -> bool {
    let segment_ok = |segment: &str| {
        let b = segment.as_bytes();
        b.first().is_some_and(u8::is_ascii_lowercase)
            && b.iter().all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    };
    s.len() <= MAX_SETTING_KEY_BYTES && s.split('.').count() >= 2 && s.split('.').all(segment_ok)
}

// ------------------------------------------------------------------ manifest records

/// The Plan of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanDef {
    pub id: Uuid,
    /// Untrusted text, or `None`.
    pub label: Option<Label>,
}

/// A group of a template. `parent` is another group, or `None` for the tree root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupDef {
    pub id: Uuid,
    /// Untrusted text.
    pub name: ElementName,
    pub parent: Option<Uuid>,
}

/// An element definition of a template: what `ElementCreated` needs, and no measured data.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementDef {
    pub id: Uuid,
    /// The element type ID, e.g. `geo.plane`; whether a domain registers it is checked when
    /// the template is instantiated.
    pub type_id: String,
    /// Untrusted text.
    pub name: ElementName,
    /// The parent group, or `None` for the tree root.
    pub parent: Option<Uuid>,
    pub visible: bool,
    /// The metadata slot: a JSON object of untrusted content.
    pub meta: CValue,
    /// The blob that holds the element's parameters, if any; listed in the manifest's blobs.
    pub definition: Option<Digest>,
}

/// A checked manifest of schema version 1 (see the module docs). Built only by
/// [`TemplateManifest::from_value`], so every invariant of the schema holds.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateManifest {
    label: Untrusted<String>,
    created: String,
    source_project_digest: Digest,
    plan: PlanDef,
    groups: Vec<GroupDef>,
    elements: Vec<ElementDef>,
    tags: BTreeMap<MetaTarget, Vec<Tag>>,
    metadata: BTreeMap<MetaTarget, BTreeMap<MetaKey, Untrusted<String>>>,
    settings: BTreeMap<String, CValue>,
    blobs: Vec<Digest>,
}

/// A position in the manifest, for error details: a member path with numeric indices only,
/// so no package text is quoted. Formatted only when a check fails.
#[derive(Clone, Copy)]
struct At<'a> {
    list: &'a str,
    index: Option<usize>,
    member: &'a str,
}

impl<'a> At<'a> {
    const fn top(member: &'a str) -> At<'a> {
        At { list: "", index: None, member }
    }

    const fn within(list: &'a str, member: &'a str) -> At<'a> {
        At { list, index: None, member }
    }

    const fn item(list: &'a str, index: usize) -> At<'a> {
        At { list, index: Some(index), member: "" }
    }

    const fn of(list: &'a str, index: usize, member: &'a str) -> At<'a> {
        At { list, index: Some(index), member }
    }
}

impl fmt::Display for At<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.list.is_empty() && self.member.is_empty() {
            return f.write_str("the manifest");
        }
        if !self.list.is_empty() {
            write!(f, "/{}", self.list)?;
        }
        if let Some(i) = self.index {
            write!(f, "/{i}")?;
        }
        if !self.member.is_empty() {
            write!(f, "/{}", self.member)?;
        }
        Ok(())
    }
}

fn fail(at: At<'_>, what: &str) -> TemplateError {
    TemplateError::Validation { kind: ValidationKind::Schema, detail: format!("{at}: {what}") }
}

/// The members of a closed object with exactly `names`.
fn members<'a>(v: &'a CValue, at: At<'_>, names: &[&str]) -> Result<&'a BTreeMap<String, CValue>, TemplateError> {
    let CValue::Obj(o) = v else { return Err(fail(at, "must be an object")) };
    if o.len() != names.len() || !names.iter().all(|n| o.contains_key(*n)) {
        return Err(fail(at, &format!("must have exactly the members {}", names.join(", "))));
    }
    Ok(o)
}

fn member<'a>(o: &'a BTreeMap<String, CValue>, at: At<'_>) -> Result<&'a CValue, TemplateError> {
    o.get(at.member).ok_or_else(|| fail(at, "is missing"))
}

fn string<'a>(v: &'a CValue, at: At<'_>) -> Result<&'a str, TemplateError> {
    match v {
        CValue::Str(s) => Ok(s),
        _ => Err(fail(at, "must be a string")),
    }
}

fn array<'a>(v: &'a CValue, at: At<'_>, max: usize) -> Result<&'a [CValue], TemplateError> {
    match v {
        CValue::Arr(items) if items.len() <= max => Ok(items),
        CValue::Arr(_) => Err(fail(at, &format!("has more than {max} items"))),
        _ => Err(fail(at, "must be an array")),
    }
}

fn object<'a>(v: &'a CValue, at: At<'_>, max: usize) -> Result<&'a BTreeMap<String, CValue>, TemplateError> {
    match v {
        CValue::Obj(o) if o.len() <= max => Ok(o),
        CValue::Obj(_) => Err(fail(at, &format!("has more than {max} members"))),
        _ => Err(fail(at, "must be an object")),
    }
}

/// A UUID in canonical text: lowercase, hyphenated.
fn uuid(v: &CValue, at: At<'_>) -> Result<Uuid, TemplateError> {
    let s = string(v, at)?;
    match Uuid::parse(s) {
        Ok(id) if id.to_string() == s => Ok(id),
        _ => Err(fail(at, "must be a UUID in canonical lowercase text")),
    }
}

fn optional_uuid(v: &CValue, at: At<'_>) -> Result<Option<Uuid>, TemplateError> {
    match v {
        CValue::Null => Ok(None),
        other => uuid(other, at).map(Some),
    }
}

fn digest(v: &CValue, at: At<'_>) -> Result<Digest, TemplateError> {
    Digest::parse(string(v, at)?).map_err(|_| fail(at, "must be sha256: and 64 lowercase hex digits"))
}

fn label(v: &CValue, at: At<'_>) -> Result<Label, TemplateError> {
    Label::new(string(v, at)?)
        .map_err(|_| fail(at, "must be 1 to 256 characters with no control or bidi control character, in NFC"))
}

fn name(v: &CValue, at: At<'_>) -> Result<ElementName, TemplateError> {
    ElementName::new(string(v, at)?)
        .map_err(|_| fail(at, "must be at most 256 characters with no control or bidi control character, in NFC"))
}

/// The target a `tags` or `metadata` member name stands for: `project`, or an element of
/// the template in canonical text.
fn target(key: &str, elements: &[ElementDef]) -> Option<MetaTarget> {
    if key == PROJECT_TARGET {
        return Some(MetaTarget::Project);
    }
    let id = Uuid::parse(key).ok().filter(|id| id.to_string() == key)?;
    elements.binary_search_by(|e| e.id.cmp(&id)).ok().map(|_| MetaTarget::Element(id))
}

/// Group depths from parent indices: `Err` with the index of a group that is deeper than
/// [`MAX_GROUP_DEPTH`] or on a cycle. Linear: a depth is computed once.
fn check_depths(parents: &[Option<usize>]) -> Result<(), usize> {
    let mut depth = vec![0usize; parents.len()];
    for start in 0..parents.len() {
        let mut chain = Vec::new();
        let mut above = 0usize;
        let mut cursor = Some(start);
        while let Some(i) = cursor {
            let known = depth.get(i).copied().unwrap_or(0);
            if known != 0 {
                above = known;
                break;
            }
            if chain.len() >= MAX_GROUP_DEPTH {
                return Err(start);
            }
            chain.push(i);
            cursor = parents.get(i).copied().flatten();
        }
        for (step, i) in chain.iter().rev().enumerate() {
            let d = above + step + 1;
            if d > MAX_GROUP_DEPTH {
                return Err(*i);
            }
            if let Some(slot) = depth.get_mut(*i) {
                *slot = d;
            }
        }
    }
    Ok(())
}

impl TemplateManifest {
    /// Checks a parsed manifest against schema version 1 (module docs). The first failure, in
    /// the documented order, is `validation` (`schema`); its detail names the member.
    pub fn from_value(v: &CValue) -> Result<TemplateManifest, TemplateError> {
        let CValue::Obj(top) = v else { return Err(fail(At::top(""), "must be an object")) };
        match top.get("schema_version") {
            Some(CValue::Num(n)) if *n == f64::from(SCHEMA_VERSION) => {}
            Some(CValue::Num(_)) => {
                return Err(fail(At::top("schema_version"), "is not supported; this reader knows version 1"))
            }
            _ => return Err(fail(At::top("schema_version"), "must be the number 1")),
        }
        let top = members(v, At::top(""), &TOP_MEMBERS)?;

        let mut blobs: Vec<Digest> = Vec::new();
        for (i, item) in array(member(top, At::top("blobs"))?, At::top("blobs"), MAX_BLOBS)?.iter().enumerate() {
            let d = digest(item, At::item("blobs", i))?;
            if blobs.last().is_some_and(|previous| *previous >= d) {
                return Err(fail(At::item("blobs", i), "must be in ascending order with no repeat"));
            }
            blobs.push(d);
        }

        let manifest_label = label(member(top, At::top("label"))?, At::top("label"))?;
        let created = string(member(top, At::top("created"))?, At::top("created"))?;
        if !is_utc_timestamp(created) {
            return Err(fail(At::top("created"), "must be a UTC time YYYY-MM-DDTHH:MM:SSZ of a real calendar second"));
        }
        let at = At::top("source_project_digest");
        let source_project_digest = digest(member(top, at)?, at)?;

        let plan_members = members(member(top, At::top("plan"))?, At::top("plan"), &PLAN_MEMBERS)?;
        let plan = PlanDef {
            id: uuid(member(plan_members, At::within("plan", "id"))?, At::within("plan", "id"))?,
            label: match member(plan_members, At::within("plan", "label"))? {
                CValue::Null => None,
                other => Some(label(other, At::within("plan", "label"))?),
            },
        };

        let groups = read_groups(member(top, At::top("groups"))?, &plan)?;
        let elements = read_elements(member(top, At::top("elements"))?, &plan, &groups, &blobs)?;

        let mut tags = BTreeMap::new();
        let tag_members = object(member(top, At::top("tags"))?, At::top("tags"), MAX_ELEMENTS + 1)?;
        for (n, (key, value)) in tag_members.iter().enumerate() {
            let at = At::item("tags", n);
            let who = target(key, &elements)
                .ok_or_else(|| fail(at, "is not named \"project\" or by the id of an element of this template"))?;
            let items = array(value, at, MAX_TAGS_PER_TARGET)?;
            if items.is_empty() {
                return Err(fail(at, "must not be empty; leave the target out instead"));
            }
            let mut list: Vec<Tag> = Vec::with_capacity(items.len());
            for item in items {
                let text = string(item, at)?;
                let tag = Tag::parse(text).map_err(|_| fail(at, "holds a tag that is not 1 to 64 characters"))?;
                if tag.as_untrusted_str() != text {
                    return Err(fail(at, "holds a tag that is not in NFC"));
                }
                if list.last().is_some_and(|previous| *previous >= tag) {
                    return Err(fail(at, "must be in ascending order with no repeat"));
                }
                list.push(tag);
            }
            tags.insert(who, list);
        }

        let mut metadata = BTreeMap::new();
        let metadata_members = object(member(top, At::top("metadata"))?, At::top("metadata"), MAX_ELEMENTS + 1)?;
        for (n, (key, value)) in metadata_members.iter().enumerate() {
            let at = At::item("metadata", n);
            let who = target(key, &elements)
                .ok_or_else(|| fail(at, "is not named \"project\" or by the id of an element of this template"))?;
            // No count of keys: `CORE.PRJ.META` sets none, and the parse budget bounds the object.
            let pairs = object(value, at, usize::MAX)?;
            if pairs.is_empty() {
                return Err(fail(at, "must not be empty; leave the target out instead"));
            }
            let mut map = BTreeMap::new();
            for (k, item) in pairs {
                let k = MetaKey::parse(k).map_err(|_| fail(at, "holds a key that does not match [a-z0-9_.-]{1,64}"))?;
                let text = validate_meta_value(string(item, at)?)
                    .map_err(|_| fail(at, "holds a value longer than 4096 bytes"))?;
                map.insert(k, text);
            }
            metadata.insert(who, map);
        }

        let mut settings = BTreeMap::new();
        for (n, (key, value)) in
            object(member(top, At::top("settings"))?, At::top("settings"), MAX_SETTINGS)?.iter().enumerate()
        {
            if !is_setting_key(key) {
                return Err(fail(At::item("settings", n), "is not named by a setting key"));
            }
            settings.insert(key.clone(), value.clone());
        }

        Ok(TemplateManifest {
            label: Untrusted::new(manifest_label.as_untrusted_str().to_string()),
            created: created.to_string(),
            source_project_digest,
            plan,
            groups,
            elements,
            tags,
            metadata,
            settings,
            blobs,
        })
    }

    /// The schema version: always [`SCHEMA_VERSION`].
    pub fn schema_version(&self) -> u32 {
        SCHEMA_VERSION
    }

    /// The label (untrusted text).
    pub fn label(&self) -> &Untrusted<String> {
        &self.label
    }

    /// The creation time, `YYYY-MM-DDTHH:MM:SSZ`.
    pub fn created(&self) -> &str {
        &self.created
    }

    /// The digest of the project state the template was taken from.
    pub fn source_project_digest(&self) -> &Digest {
        &self.source_project_digest
    }

    pub fn plan(&self) -> &PlanDef {
        &self.plan
    }

    /// The groups, ascending by ID.
    pub fn groups(&self) -> &[GroupDef] {
        &self.groups
    }

    /// The element definitions, ascending by ID.
    pub fn elements(&self) -> &[ElementDef] {
        &self.elements
    }

    /// The tags of each target that has any, ascending (untrusted text).
    pub fn tags(&self) -> &BTreeMap<MetaTarget, Vec<Tag>> {
        &self.tags
    }

    /// The metadata of each target that has any (untrusted values).
    pub fn metadata(&self) -> &BTreeMap<MetaTarget, BTreeMap<MetaKey, Untrusted<String>>> {
        &self.metadata
    }

    /// The project-scope settings: key to JSON value (untrusted content).
    pub fn settings(&self) -> &BTreeMap<String, CValue> {
        &self.settings
    }

    /// The blobs of the package, ascending.
    pub fn blobs(&self) -> &[Digest] {
        &self.blobs
    }

    /// The manifest as a JSON value; [`TemplateManifest::from_value`] of it gives this
    /// manifest back.
    pub fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_string());
        let id = |u: &Uuid| CValue::Str(u.to_string());
        let parent = |p: &Option<Uuid>| p.as_ref().map_or(CValue::Null, id);
        let groups = self
            .groups
            .iter()
            .map(|g| obj([("id", id(&g.id)), ("name", text(g.name.as_untrusted_str())), ("parent", parent(&g.parent))]))
            .collect();
        let elements = self
            .elements
            .iter()
            .map(|e| {
                obj([
                    ("definition", e.definition.as_ref().map_or(CValue::Null, |d| text(d.as_str()))),
                    ("id", id(&e.id)),
                    ("meta", e.meta.clone()),
                    ("name", text(e.name.as_untrusted_str())),
                    ("parent", parent(&e.parent)),
                    ("type", text(&e.type_id)),
                    ("visible", CValue::Bool(e.visible)),
                ])
            })
            .collect();
        let tags = self
            .tags
            .iter()
            .map(|(who, list)| {
                (who.to_wire_string(), CValue::Arr(list.iter().map(|t| text(t.as_untrusted_str())).collect()))
            })
            .collect();
        let metadata = self
            .metadata
            .iter()
            .map(|(who, map)| {
                let pairs = map.iter().map(|(k, v)| (k.as_str().to_string(), text(v.as_untrusted_str()))).collect();
                (who.to_wire_string(), CValue::Obj(pairs))
            })
            .collect();
        obj([
            ("blobs", CValue::Arr(self.blobs.iter().map(|d| text(d.as_str())).collect())),
            ("created", text(&self.created)),
            ("elements", CValue::Arr(elements)),
            ("groups", CValue::Arr(groups)),
            ("label", text(self.label.as_untrusted_str())),
            ("metadata", CValue::Obj(metadata)),
            (
                "plan",
                obj([
                    ("id", id(&self.plan.id)),
                    ("label", self.plan.label.as_ref().map_or(CValue::Null, |l| text(l.as_untrusted_str()))),
                ]),
            ),
            ("schema_version", CValue::Num(f64::from(SCHEMA_VERSION))),
            ("settings", CValue::Obj(self.settings.clone())),
            ("source_project_digest", text(self.source_project_digest.as_str())),
            ("tags", CValue::Obj(tags)),
        ])
    }

    /// The RFC 8785 canonical bytes of the manifest: the content of `template.json`.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, TemplateError> {
        to_canonical_bytes(&self.to_value()).map_err(|e| TemplateError::Internal(format!("manifest: {}", e.code())))
    }

    /// The template ID: the digest of [`TemplateManifest::to_canonical_bytes`] (REQ-002).
    pub fn id(&self) -> Result<Digest, TemplateError> {
        self.to_canonical_bytes().map(|bytes| template_id(&bytes))
    }
}

fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn read_groups(v: &CValue, plan: &PlanDef) -> Result<Vec<GroupDef>, TemplateError> {
    let items = array(v, At::top("groups"), MAX_GROUPS)?;
    let mut groups: Vec<GroupDef> = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let o = members(item, At::item("groups", i), &GROUP_MEMBERS)?;
        let at = At::of("groups", i, "id");
        let id = uuid(member(o, at)?, at)?;
        if groups.last().is_some_and(|previous| previous.id >= id) {
            return Err(fail(at, "groups must be in ascending id order with no repeat"));
        }
        if id == plan.id {
            return Err(fail(at, "is also the id of the plan"));
        }
        let at = At::of("groups", i, "name");
        let group_name = name(member(o, at)?, at)?;
        let at = At::of("groups", i, "parent");
        let parent = optional_uuid(member(o, at)?, at)?;
        groups.push(GroupDef { id, name: group_name, parent });
    }
    let mut parents = Vec::with_capacity(groups.len());
    for (i, g) in groups.iter().enumerate() {
        let index = match g.parent {
            None => None,
            Some(p) => match groups.binary_search_by(|other| other.id.cmp(&p)) {
                Ok(j) if j != i => Some(j),
                _ => return Err(fail(At::of("groups", i, "parent"), "must be null or the id of another group")),
            },
        };
        parents.push(index);
    }
    check_depths(&parents)
        .map_err(|i| fail(At::of("groups", i, "parent"), "the group is on a cycle or more than 64 groups deep"))?;
    Ok(groups)
}

fn read_elements(
    v: &CValue,
    plan: &PlanDef,
    groups: &[GroupDef],
    blobs: &[Digest],
) -> Result<Vec<ElementDef>, TemplateError> {
    let items = array(v, At::top("elements"), MAX_ELEMENTS)?;
    let is_group = |id: &Uuid| groups.binary_search_by(|g| g.id.cmp(id)).is_ok();
    let mut elements: Vec<ElementDef> = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let o = members(item, At::item("elements", i), &ELEMENT_MEMBERS)?;
        let at = At::of("elements", i, "definition");
        let definition = match member(o, at)? {
            CValue::Null => None,
            other => {
                let d = digest(other, at)?;
                if blobs.binary_search(&d).is_err() {
                    return Err(fail(at, "is not listed in blobs"));
                }
                Some(d)
            }
        };
        let at = At::of("elements", i, "id");
        let id = uuid(member(o, at)?, at)?;
        if elements.last().is_some_and(|previous| previous.id >= id) {
            return Err(fail(at, "elements must be in ascending id order with no repeat"));
        }
        if id == plan.id || is_group(&id) {
            return Err(fail(at, "is also the id of the plan or of a group"));
        }
        let at = At::of("elements", i, "meta");
        let meta = match member(o, at)? {
            m @ CValue::Obj(_) => m.clone(),
            _ => return Err(fail(at, "must be an object")),
        };
        let at = At::of("elements", i, "name");
        let element_name = name(member(o, at)?, at)?;
        let at = At::of("elements", i, "parent");
        let parent = optional_uuid(member(o, at)?, at)?;
        if parent.as_ref().is_some_and(|p| !is_group(p)) {
            return Err(fail(at, "must be null or the id of a group"));
        }
        let at = At::of("elements", i, "type");
        let type_id = string(member(o, at)?, at)?;
        if !is_type_id(type_id) || type_id.starts_with(RESERVED_TYPE_PREFIX) {
            return Err(fail(at, "must be an element type id (dotted lowercase segments, not under project.)"));
        }
        let at = At::of("elements", i, "visible");
        let visible = match member(o, at)? {
            CValue::Bool(b) => *b,
            _ => return Err(fail(at, "must be true or false")),
        };
        elements.push(ElementDef {
            id,
            type_id: type_id.to_string(),
            name: element_name,
            parent,
            visible,
            meta,
            definition,
        });
    }
    Ok(elements)
}

// ------------------------------------------------------------------ loading

fn io_error(what: &str, e: &std::io::Error) -> TemplateError {
    // The error kind only: an OS message can hold a path.
    TemplateError::Io(format!("{what}: {:?}", e.kind()))
}

/// The error of a failed open of the entry `item`.
fn open_error(e: SourceError, item: &str) -> TemplateError {
    match e {
        SourceError::Missing => integrity(IntegrityKind::Missing, item),
        SourceError::NotPlain(_) => integrity(IntegrityKind::NotPlainFile, item),
        SourceError::TooMany => TemplateError::Internal("the source reported too many entries for one file".into()),
        SourceError::Denied { code, reason, detail } => TemplateError::Access { code, reason, detail },
        SourceError::Io(m) => TemplateError::Io(m),
    }
}

/// Reads and checks `template.json` (steps 1 to 4 of the module docs): the template ID and
/// the manifest. No folder listing and no blob is read. A folder without `template.json` is
/// `not_found`.
pub fn read_manifest(source: &dyn PackageSource, limits: &Limits) -> Result<(Digest, TemplateManifest), TemplateError> {
    let reader = source.open_manifest().map_err(|e| match e {
        SourceError::Missing => TemplateError::NotFound(format!("no {MANIFEST_FILE}: not a template package")),
        other => open_error(other, MANIFEST_FILE),
    })?;
    read_opened_manifest(reader, limits)
}

/// [`read_manifest`] from the opened `template.json`.
fn read_opened_manifest(
    reader: Box<dyn Read + '_>,
    limits: &Limits,
) -> Result<(Digest, TemplateManifest), TemplateError> {
    let limit = limits.manifest_bytes.min(MAX_MANIFEST_BYTES);
    let mut bytes = Vec::new();
    let cap = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    reader.take(cap).read_to_end(&mut bytes).map_err(|e| io_error("reading the manifest", &e))?;
    if bytes.len() > limit {
        return Err(TemplateError::Validation {
            kind: ValidationKind::TooLarge,
            detail: format!("{MANIFEST_FILE} is longer than {limit} bytes"),
        });
    }
    let value = parse_with_budget(&bytes, limit, MAX_MANIFEST_DEPTH, MAX_MANIFEST_NODES).map_err(|e| {
        let detail = match e {
            CanonError::Syntax(at) => format!("{MANIFEST_FILE} is not JSON: syntax error at byte {at}"),
            CanonError::InputLimit => format!(
                "{MANIFEST_FILE} is nested deeper than {MAX_MANIFEST_DEPTH} or holds more than \
                 {MAX_MANIFEST_NODES} values and keys"
            ),
            // The key of a duplicate is package text: only the code is reported.
            other => format!("{MANIFEST_FILE} is not acceptable JSON: {}", other.code()),
        };
        TemplateError::Validation { kind: ValidationKind::Json, detail }
    })?;
    let manifest = TemplateManifest::from_value(&value)?;
    let canonical =
        to_canonical_bytes(&value).map_err(|e| TemplateError::Internal(format!("manifest: {}", e.code())))?;
    if canonical != bytes {
        return Err(integrity(IntegrityKind::NotCanonical, MANIFEST_FILE));
    }
    Ok((template_id(&bytes), manifest))
}

enum Hashed {
    Done(Digest, u64),
    OverLimit,
}

/// Streaming SHA-256 of `reader`, at most `limit` bytes; the cancel flag is read once per
/// [`HASH_CHUNK`].
fn hash_stream(reader: &mut dyn Read, limit: u64, cancelled: &dyn Fn() -> bool) -> Result<Hashed, TemplateError> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; HASH_CHUNK];
    let mut total = 0u64;
    loop {
        if cancelled() {
            return Err(TemplateError::Cancelled);
        }
        let n = match reader.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(io_error("reading a blob", &e)),
        };
        if n == 0 {
            return Ok(Hashed::Done(Digest::from_bytes(hasher.finalize().into()), total));
        }
        // A reader that claims more than the buffer holds broke the `Read` contract.
        let chunk = buffer.get(..n).ok_or_else(|| TemplateError::Internal("a read overran its buffer".into()))?;
        total = total.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        if total > limit {
            return Ok(Hashed::OverLimit);
        }
        hasher.update(chunk);
    }
}

/// Checks the folder against a manifest that [`read_manifest`] accepted (steps 5 and 6 of the
/// module docs): no unlisted entry, no missing blob, every blob hashing to its name.
/// `cancelled` is polled between blobs and while hashing.
pub fn verify_contents(
    source: &dyn PackageSource,
    manifest: &TemplateManifest,
    limits: &Limits,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), TemplateError> {
    let entries = source.entries(MAX_PACKAGE_ENTRIES).map_err(|e| match e {
        SourceError::TooMany => integrity(IntegrityKind::TooManyEntries, PACKAGE_ITEM),
        SourceError::Missing => integrity(IntegrityKind::Unconfirmed, PACKAGE_ITEM),
        other => open_error(other, PACKAGE_ITEM),
    })?;
    if entries.len() > MAX_PACKAGE_ENTRIES {
        return Err(integrity(IntegrityKind::TooManyEntries, PACKAGE_ITEM));
    }
    let mut present: BTreeSet<&str> = BTreeSet::new();
    let mut others = 0usize;
    for entry in &entries {
        match entry {
            EntryName::Plain(n) => {
                present.insert(n);
            }
            EntryName::Other => others += 1,
        }
    }
    let expected: Vec<String> = manifest.blobs.iter().map(blob_file_name).collect();
    let listed: BTreeSet<&str> = expected.iter().map(String::as_str).collect();
    if let Some(extra) = present.iter().find(|n| **n != MANIFEST_FILE && !listed.contains(*n)) {
        // Named only when the source vouches for the entry: a name is never taken on trust
        // from a listing alone.
        return Err(match source.confirm(extra) {
            Ok(true) => integrity(IntegrityKind::Unlisted, extra),
            Ok(false) | Err(SourceError::Missing) => integrity(IntegrityKind::Unconfirmed, PACKAGE_ITEM),
            Err(e) => open_error(e, PACKAGE_ITEM),
        });
    }
    if others > 0 || !present.contains(MANIFEST_FILE) {
        // An entry with no usable name, or a listing without the manifest that was just read.
        return Err(integrity(IntegrityKind::Unconfirmed, PACKAGE_ITEM));
    }
    if let Some(gone) = expected.iter().find(|n| !present.contains(n.as_str())) {
        return Err(integrity(IntegrityKind::Missing, gone));
    }
    let mut package_total = 0u64;
    for (wanted, file) in manifest.blobs.iter().zip(&expected) {
        if cancelled() {
            return Err(TemplateError::Cancelled);
        }
        let mut reader = source.open_entry(file).map_err(|e| open_error(e, file))?;
        let room = limits.package_bytes.saturating_sub(package_total).min(limits.blob_bytes);
        match hash_stream(&mut *reader, room, cancelled)? {
            Hashed::OverLimit => return Err(integrity(IntegrityKind::TooLarge, file)),
            Hashed::Done(got, bytes) => {
                if got != *wanted {
                    return Err(integrity(IntegrityKind::DigestMismatch, file));
                }
                package_total = package_total.saturating_add(bytes);
            }
        }
    }
    Ok(())
}

/// A loaded, verified template package.
#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    id: Digest,
    manifest: TemplateManifest,
    root_handle: String,
}

impl Template {
    /// Loads and verifies the package behind `source` with the default limits (module docs).
    /// Errors: `validation`, `integrity` (naming the first failing item), `not_found`, and the
    /// source's own `access` and `io`.
    pub fn load(source: &dyn PackageSource) -> Result<Template, TemplateError> {
        Template::load_with(source, &Limits::DEFAULT, &|| false)
    }

    /// [`Template::load`] with tighter limits and a cancel flag (`cancelled` when it is set).
    pub fn load_with(
        source: &dyn PackageSource,
        limits: &Limits,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Template, TemplateError> {
        let (id, manifest) = read_manifest(source, limits)?;
        verify_contents(source, &manifest, limits, cancelled)?;
        Ok(Template { id, manifest, root_handle: source.handle().to_string() })
    }

    /// The template ID: `sha256:` plus the hex SHA-256 of the manifest bytes.
    pub fn id(&self) -> &Digest {
        &self.id
    }

    pub fn manifest(&self) -> &TemplateManifest {
        &self.manifest
    }

    /// The handle the package was loaded from.
    pub fn root_handle(&self) -> &str {
        &self.root_handle
    }
}

// ------------------------------------------------------------------ listing

/// The `code` values of a listed problem.
pub const PROBLEM_CODES: [&str; 4] = ["validation", "integrity", "access", "io"];
/// The `reason` of a listed `access` problem.
pub const REASON_REFUSED: &str = "refused";
/// The `reason` of a listed `io` problem.
pub const REASON_READ_FAILED: &str = "read_failed";

/// Every `reason` a listed problem can have: the [`ValidationKind`] and [`IntegrityKind`]
/// wire strings, [`REASON_REFUSED`] and [`REASON_READ_FAILED`].
pub fn problem_reasons() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = ValidationKind::ALL.iter().map(|k| k.as_str()).collect();
    all.extend(IntegrityKind::ALL.iter().map(|k| k.as_str()));
    all.push(REASON_REFUSED);
    all.push(REASON_READ_FAILED);
    all
}

/// Why a listed package is `invalid`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// One of [`PROBLEM_CODES`].
    pub code: &'static str,
    /// One of [`problem_reasons`].
    pub reason: &'static str,
    /// The first failing item of an `integrity` problem (untrusted text).
    pub item: Option<Untrusted<String>>,
    /// A sentence written by this module; it never quotes package text.
    pub detail: String,
}

impl Problem {
    /// The listed problem of a load error; `None` for `not_found`, `cancelled` and
    /// `internal`, which are not properties of a package.
    pub fn of(e: &TemplateError) -> Option<Problem> {
        match e {
            TemplateError::Validation { kind, detail } => {
                Some(Problem { code: "validation", reason: kind.as_str(), item: None, detail: detail.clone() })
            }
            TemplateError::Integrity { kind, item } => Some(Problem {
                code: "integrity",
                reason: kind.as_str(),
                item: Some(Untrusted::new(item.clone())),
                detail: kind.describe().to_string(),
            }),
            TemplateError::Access { code, reason, .. } => Some(Problem {
                code: "access",
                reason: REASON_REFUSED,
                item: None,
                detail: format!("the file policy refused a read: {code}/{reason}"),
            }),
            TemplateError::Io(m) => {
                Some(Problem { code: "io", reason: REASON_READ_FAILED, item: None, detail: m.clone() })
            }
            TemplateError::NotFound(_) | TemplateError::Cancelled | TemplateError::Internal(_) => None,
        }
    }
}

/// One package of a listing (REQ-005).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateSummary {
    handle: String,
    id: Option<Digest>,
    label: Option<Untrusted<String>>,
    created: Option<String>,
    problem: Option<Problem>,
}

impl TemplateSummary {
    /// The handle of the package folder.
    pub fn handle(&self) -> &str {
        &self.handle
    }

    /// The template ID; `None` when the manifest could not be accepted.
    pub fn id(&self) -> Option<&Digest> {
        self.id.as_ref()
    }

    /// The label (untrusted text); `None` when the manifest could not be accepted.
    pub fn label(&self) -> Option<&Untrusted<String>> {
        self.label.as_ref()
    }

    /// The creation time; `None` when the manifest could not be accepted.
    pub fn created(&self) -> Option<&str> {
        self.created.as_deref()
    }

    /// Why the package is invalid; `None` for a valid one.
    pub fn problem(&self) -> Option<&Problem> {
        self.problem.as_ref()
    }

    /// Whether the package passed every check.
    pub fn is_valid(&self) -> bool {
        self.problem.is_none()
    }

    /// The result form: `{"created", "handle", "id", "label", "problem", "status"}`. `status`
    /// is `valid` or `invalid`; `label` is `{"text", "untrusted": true}` or `null`; `problem`
    /// is `null` or `{"code", "detail", "item", "reason"}` with `item` in the same untrusted
    /// form or `null`.
    pub fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_string());
        let untrusted = |u: &Untrusted<String>| u.to_wire_value();
        let problem = self.problem.as_ref().map_or(CValue::Null, |p| {
            obj([
                ("code", text(p.code)),
                ("detail", text(&p.detail)),
                ("item", p.item.as_ref().map_or(CValue::Null, untrusted)),
                ("reason", text(p.reason)),
            ])
        });
        obj([
            ("created", self.created.as_deref().map_or(CValue::Null, text)),
            ("handle", text(&self.handle)),
            ("id", self.id.as_ref().map_or(CValue::Null, |d| text(d.as_str()))),
            ("label", self.label.as_ref().map_or(CValue::Null, untrusted)),
            ("problem", problem),
            ("status", text(if self.is_valid() { "valid" } else { "invalid" })),
        ])
    }
}

/// The listing entry of the folder behind `source`.
///
/// `None` if the folder was not found to be a package: it has no `template.json`, or the
/// source could not show one (its access rules refuse the read, or the open failed, as for a
/// folder the process may not enter). A `template.json` that is there but is not a plain file
/// is a package, and an invalid one. Otherwise the summary, `invalid` with its problem when a
/// check fails; a package whose manifest is accepted keeps its ID, label and creation time
/// even when its contents fail. Only `cancelled` and `internal` are errors.
pub fn summarize(
    source: &dyn PackageSource,
    limits: &Limits,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<TemplateSummary>, TemplateError> {
    let mut summary =
        TemplateSummary { handle: source.handle().to_string(), id: None, label: None, created: None, problem: None };
    let opened = match source.open_manifest() {
        Ok(reader) => Ok(reader),
        Err(SourceError::NotPlain(_)) => Err(integrity(IntegrityKind::NotPlainFile, MANIFEST_FILE)),
        Err(_) => return Ok(None),
    };
    let failure = match opened.and_then(|reader| read_opened_manifest(reader, limits)) {
        Err(e) => Some(e),
        Ok((id, manifest)) => {
            summary.id = Some(id);
            summary.label = Some(manifest.label.clone());
            summary.created = Some(manifest.created.clone());
            verify_contents(source, &manifest, limits, cancelled).err()
        }
    };
    if let Some(e) = failure {
        match Problem::of(&e) {
            Some(problem) => summary.problem = Some(problem),
            None => return Err(e),
        }
    }
    Ok(Some(summary))
}

/// Sorts a listing by label, then ID, then handle (REQ-005): UTF-8 byte order, a missing
/// label or ID as the empty string.
pub fn sort_summaries(list: &mut [TemplateSummary]) {
    fn label_of(s: &TemplateSummary) -> &str {
        s.label.as_ref().map_or("", |l| l.as_untrusted_str())
    }
    fn id_of(s: &TemplateSummary) -> &str {
        s.id.as_ref().map_or("", |d| d.as_str())
    }
    list.sort_by(|a, b| {
        label_of(a).cmp(label_of(b)).then_with(|| id_of(a).cmp(id_of(b))).then_with(|| a.handle.cmp(&b.handle))
    });
}

/// The result of `project.list_templates@1`: `{"templates": [...]}` in the given order.
pub fn listing_value(list: &[TemplateSummary]) -> CValue {
    obj([("templates", CValue::Arr(list.iter().map(TemplateSummary::to_value).collect()))])
}
