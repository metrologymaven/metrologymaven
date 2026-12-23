//! The generic import command `import.file@1` and the import skeleton every
//! `import.<format>@1` command is built from (spec node `IO.REG.ENV.IMPORT`,
//! REQ-IO.REG.ENV-001 to -005 and -007).
//!
//! A format reader implements [`Reader`]: it reads the untrusted file through
//! [`StageSink::source`] (a [`HashingSource`] over a [`BoundedSource`] under the
//! `IO.REG.LIMITS` budget) and stages entities, the declared unit and the format version in
//! the [`StageSink`]; warnings go to a [`ReportBuilder`]. The skeleton runs every import the
//! same way, whichever command started it, in two phases (the EXPORT pattern, #329).
//!
//! **Prepare** ([`prepare_import`]); nothing in the project changes:
//!
//! 1. the target stage is resolved **before the source is opened** (REQ-004): `stage` is a
//!    stage ID or a stage label (untrusted text); [`fid_project::Tree::target_stage`] or
//!    [`fid_project::Tree::stage_by_label`]; none is `stage_not_found`, several labels
//!    `stage_ambiguous`; no `stage` is the active stage. The limit request is checked here
//!    too (an agent raising a limit is `limit_raise_forbidden`), before any file is opened;
//! 2. the source is resolved through [`RootSet::resolve_import`] (`IO.REG.ROOTS`): agents and
//!    scripts pass `root://` handles only (`raw_path_forbidden`), inside the root, links
//!    included (`path_outside_root`). A component holding `~` and a digit (a Windows 8.3
//!    short-name alias), and a human raw path's file name that is not a plain name (trailing
//!    dot or space, `:` as in `a.ftp::$DATA`, a device name) fail `path_outside_root` too.
//!    A [`crate::RootWarning`] (a hard-linked file) becomes a report warning;
//! 3. every `IO.REG.LIMITS` bound is set up before anything is allocated for the content:
//!    the file's size is checked against the byte limit first, the detection prefix is read
//!    bounded at [`DETECT_PREFIX_LEN`], and the reader reads through a [`HashingSource`] over a
//!    [`BoundedSource`] whose every read first checks the cancel flag ([`CancelRead`]);
//! 4. the format is detected or checked, consistently: with no `format`, the
//!    `IO.REG.DETECT` rule (content signature, then the extension cross-check); with a
//!    `format` (or a per-format command), the content signatures and the extension must not
//!    name another format (`format_mismatch`);
//! 5. the reader reads. **One budget pays for everything**: the reader's own charges, and,
//!    per staged entity, [`STAGED_ENTITY_COST`] plus [`COMMIT_ENTITY_COST`] (the commit's two
//!    events, the tree element in the checked copy and in the project, the record's entity ID
//!    and manifest entry; measured, see `tests/import_alloc.rs`), its texts and its payload
//!    bytes, all charged before the entity is kept; after the read, the copy of the existing
//!    tree is charged before it is made. At most [`MAX_IMPORT_ENTITIES`] entities are staged
//!    (`limit_exceeded{elements}`). A cancel (checked before reading, on every read of the
//!    file, on every staged entity, after the reader returns) or any error ends the import
//!    with nothing to commit;
//! 6. payloads go to the content-addressed store through a [`BlobSink`] (`CORE.STO.CAS`;
//!    a dry run hashes them and stores nothing), and so does the blob manifest, the canonical
//!    JSON array of the payload addresses. A blob written by a failed or cancelled import is
//!    referenced by nothing (REQ-007);
//! 7. the [`SourceProvenance`] (`IO.REG.PROV`, with the reader's format version), the
//!    [`ImportReport`] and the commit's events are built: one `ElementCreated` (its `meta`
//!    holds the [`PROVENANCE_META_KEY`] marker: the value is claimed, never measured) and one
//!    `ElementSlotSet` (state `current`, the payload's digest) **in the target stage only** per
//!    entity (REQ-003), then the one [`ImportEvent`] record holding the provenance, the report
//!    digest, the entity IDs and the manifest's digest and count (REQ-002). The record is
//!    read back through [`ImportEvent::from_json`] before anything is returned, so a committed
//!    record is always readable. The events are applied to a copy of the tree, so a commit
//!    cannot fail on the tree's rules.
//!
//! **Commit** ([`PreparedImport::commit`]): the events go to the tree as one all-or-nothing
//! commit; for a dry run nothing happens (REQ-005). The bus adapter
//! (`CORE.BUS.PIPE.STAGE`, REQ-011, not built yet) commits the same events as one journal
//! entry.
//!
//! File content is untrusted: names are kept verbatim as untrusted text (`ElementName`). A
//! name holding a [`fid_types::text::FORBIDDEN_RANGES`] character, longer than
//! [`fid_project::MAX_NAME_CHARS`] or not NFC never loses its entity: the entity is kept as
//! `unnamed-<index>` and the report warns (`name_forbidden_character`, `name_too_long`,
//! `name_not_nfc`) with the position and the original text. Nothing in the content is
//! interpreted as a command, path or option, and the only events an import yields are the
//! three kinds above. Every failure maps to a `code/reason` pair of the bus error catalogue
//! v3 ([`ImportError::bus_code`]).

pub mod command;
#[cfg(any(test, feature = "test-hooks"))]
pub mod conformance;

use crate::budget::Budget;
use crate::detect::{read_prefix, DetectError, OriginFilter, Registry, DETECT_PREFIX_LEN};
use crate::error::{IoError, Position};
use crate::limits::{LimitKind, LimitRequest, Principal};
use crate::prov::{
    Detection, EffectiveOptions, HashingSource, LengthUnit, PrincipalCommit, ProvError, ReaderInfo, SourceProvenance,
    VersionToken,
};
use crate::report::{Code, FormatId, ImportReport, Location, ReportBuilder, ReportError, ReportPos, TypeName};
use crate::roots::{plain_name, Direction, RootHandle, RootSet, RootWarning};
use crate::source::BoundedSource;
use crate::untrusted::UntrustedText;
use fid_canon::CValue;
use fid_project::{ElementName, ElementTypeRegistry, Tree, TreeError, TreeEvent, Uuid, MAX_NAME_CHARS};
use fid_replay::ReplayOutcome;
use fid_types::{CommandId, Digest};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use unicode_normalization::UnicodeNormalization;

/// Command ID of the generic import command.
pub const IMPORT_FILE: &str = "import.file@1";
/// Import command names no format command may take.
pub const RESERVED_IMPORT_NAMES: &[&str] = &["import.file", "import.list_formats"];
/// Largest single content-addressed blob, in bytes (`CORE.STO.CAS` `CHUNK_SIZE`). The blob
/// manifest of an import is one blob. A larger payload is a chunked object ([`content_address`]).
pub const MAX_PAYLOAD_BYTES: u64 = 8 * 1024 * 1024;
/// Largest payload of one entity, in bytes. The caller's allocation limit usually stops an import
/// earlier: every payload byte is charged to it.
pub const MAX_ENTITY_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Most entities one import stages: an `IO.REG.LIMITS` element bound of this command (it
/// fails `limit_exceeded{elements}` with this value), below the caller's element limit and
/// not raisable. It keeps the record's entity ID list and the blob manifest (one blob, at
/// most [`MAX_PAYLOAD_BYTES`]) readable; both bounds are tested.
pub const MAX_IMPORT_ENTITIES: u64 = 100_000;
/// Tracked allocation charged per staged entity for the staged entry itself: at least the
/// size of a [`StagedEntity`] plus a Vec slot (tested).
pub const STAGED_ENTITY_COST: u64 = 256;
/// Tracked allocation charged per staged entity for building and checking the commit: its
/// two events, its element in the checked copy of the tree and in the project, its ID in the
/// record and its manifest entry (texts and payload are charged on top). Measured by
/// `tests/import_alloc.rs`, which fails if the real peak exceeds what was charged.
pub const COMMIT_ENTITY_COST: u64 = 24 * 1024;
/// How many copies of an entity's name and type text the import holds at once (staged entry,
/// event, checked copy, project), charged per byte.
pub const TEXT_COPIES: u64 = 4;
/// Tracked allocation charged once per import for the copy of the tree's fixed parts and the
/// record (besides [`COMMIT_ENTITY_COST`] per element already in the tree).
pub const TREE_BASE_COST: u64 = 64 * 1024;
/// Longest `source` text, in bytes.
pub const MAX_SOURCE_BYTES: usize = 4096;
/// Longest stage label given as `stage`, in bytes.
pub const MAX_STAGE_TEXT_BYTES: usize = 1024;
/// Largest params document or record [`ImportParams::from_json`] / [`ImportEvent::from_json`]
/// accept.
pub const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
/// Deepest nesting of a params document or record.
pub const MAX_JSON_DEPTH: usize = 64;
/// Kind tag of the entity ID derivation.
pub const ENTITY_ID_KIND: &str = "io.reg.import.entity";
/// Key of the provenance marker in an imported element's `meta`:
/// `{"claimed": true, "evidence": <IO.REG.PROV evidence>, "provenance_sha256": <digest>}`.
/// An imported value is claimed, never measured (VIZ.OVERLAY.STATUS REQ-007).
pub const PROVENANCE_META_KEY: &str = "provenance";
/// Key of the marker for the [`settings_digest`] of the import.
pub const SETTINGS_META_KEY: &str = "settings_sha256";
/// The warning about a file that is in the stage already with another unit, role or option.
const IMPORTED_AGAIN: &str = "imported_again";
/// Prefix of the placeholder name of an entity whose name is refused.
pub const PLACEHOLDER_PREFIX: &str = "unnamed-";
/// Warning code: a name holding a forbidden character.
pub const NAME_FORBIDDEN: &str = "name_forbidden_character";
/// Warning code: a name longer than [`MAX_NAME_CHARS`].
pub const NAME_TOO_LONG: &str = "name_too_long";
/// Warning code: a name not in NFC.
pub const NAME_NOT_NFC: &str = "name_not_nfc";
/// Warning code of a hard-linked source file (`IO.REG.ROOTS`).
pub const HARD_LINKED: &str = "hard_linked";

// ---------------------------------------------------------------------------------------
// Errors

/// Why an import failed. Nothing was committed and nothing is to be journaled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// A harness error: root resolution, limits, detection, the source, the blob store.
    Io(IoError),
    /// The reader itself failed on the content (an error it returned).
    Reader(IoError),
    /// A reader-specific validation refusal. Details are untrusted JSON pointers,
    /// cell addresses or column names, kept separate from the static code.
    Diagnostic {
        /// Stable format-specific code.
        code: &'static str,
        /// Line and byte position when the source is line oriented.
        at: Option<Position>,
        /// Ordered and capped at a hundred entries.
        details: Vec<crate::ReportText>,
    },
    /// The import was cancelled.
    Cancelled,
    /// The named stage is not a live stage of the project.
    StageNotFound,
    /// More than one live stage has the given label.
    StageAmbiguous,
    /// The parameters do not fit the command's params schema.
    BadParams(&'static str),
    /// The reader refused the options.
    BadOptions(&'static str),
    /// A record could not be read back.
    BadEvent(&'static str),
    /// The provenance record could not be built (an oversized untrusted text and the like).
    Provenance(String),
    /// The tree refused the commit (an unregistered element type, an ID already taken).
    Tree(TreeError),
    /// The file declares no unit and names one in a text, which is not enough to go by.
    UnitOnlyInText {
        /// The text, cut to a length for a sentence.
        said: String,
        /// The unit that it names.
        unit: LengthUnit,
    },
    /// The stage has this import already.
    AlreadyImported {
        /// The first element of it.
        id: Uuid,
        /// What that element is called now.
        name: String,
        /// Whether this import was to keep the file itself ([`ImportParams::keep_source`]).
        keep: bool,
    },
    /// A per-format command ID is reserved or already registered.
    CommandIdTaken,
    /// A broken invariant (a bug, never a caller mistake).
    Internal(&'static str),
}

impl From<IoError> for ImportError {
    fn from(e: IoError) -> ImportError {
        ImportError::Io(e)
    }
}

impl From<ProvError> for ImportError {
    fn from(e: ProvError) -> ImportError {
        ImportError::Provenance(e.code().to_string())
    }
}

impl ImportError {
    /// The leaf's own stable code.
    pub fn code(&self) -> &'static str {
        match self {
            ImportError::Io(e) => e.code(),
            ImportError::Reader(e) => match e {
                IoError::Malformed { .. } | IoError::TruncatedFile { .. } | IoError::LimitExceeded { .. } => e.code(),
                // A reader that needs the unit to read at all finds this before the stage does.
                IoError::UnitRequired | IoError::UnitConflict | IoError::ReaderCrashed => e.code(),
                _ => "reader_failed",
            },
            ImportError::Diagnostic { code, .. } => code,
            ImportError::Cancelled => "cancelled",
            ImportError::StageNotFound => "stage_not_found",
            ImportError::StageAmbiguous => "stage_ambiguous",
            ImportError::BadParams(_) => "bad_params",
            ImportError::BadOptions(_) => "bad_options",
            ImportError::BadEvent(_) => "bad_event",
            ImportError::Provenance(_) => "bad_provenance",
            ImportError::Tree(e) => e.code(),
            ImportError::AlreadyImported { .. } => "id_collision",
            ImportError::UnitOnlyInText { .. } => "unit_required",
            ImportError::CommandIdTaken => "command_id_taken",
            ImportError::Internal(_) => "internal",
        }
    }

    /// The bus error `(code, reason)` of catalogue v3 (CORE.BUS.PIPE.ERR). Content the file
    /// gets wrong (malformed, truncated, an oversized text) is `validation/bad_artifact`; a
    /// limit is `validation/effect_limit` (`cancelled/timeout` for wall time); a stage that is
    /// not there or not unique is `validation/bad_stage`; root, raw-path and extension
    /// refusals are `policy`; a reader's own fault is `internal/handler_failed`.
    pub fn bus_code(&self) -> (&'static str, &'static str) {
        match self {
            ImportError::Io(e) | ImportError::Reader(e) => io_bus_code(e, matches!(self, ImportError::Reader(_))),
            ImportError::Diagnostic { code: "limit_exceeded", .. } => ("validation", "effect_limit"),
            ImportError::Diagnostic { code: "unit_required" | "unit_conflict" | SOURCE_NOT_HERE, .. } => {
                ("precondition", "false")
            }
            ImportError::Diagnostic { code: "format_ambiguous", .. } => ("validation", "schema"),
            ImportError::Diagnostic { .. } => ("validation", "bad_artifact"),
            ImportError::Cancelled => ("cancelled", "requested"),
            ImportError::StageNotFound | ImportError::StageAmbiguous => ("validation", "bad_stage"),
            ImportError::BadParams(_) | ImportError::BadOptions(_) | ImportError::BadEvent(_) => {
                ("validation", "schema")
            }
            ImportError::Provenance(_) => ("validation", "bad_artifact"),
            ImportError::Tree(e) => tree_bus_code(e),
            ImportError::AlreadyImported { .. } => ("conflict", "id_collision"),
            ImportError::UnitOnlyInText { .. } => ("precondition", "false"),
            ImportError::CommandIdTaken | ImportError::Internal(_) => ("internal", "invariant_violated"),
        }
    }
}

fn io_bus_code(e: &IoError, from_reader: bool) -> (&'static str, &'static str) {
    match e {
        IoError::RawPathForbidden => ("policy", "raw_path_refused"),
        IoError::PathOutsideRoot => ("policy", "outside_root"),
        IoError::RootNotFound => ("policy", "bad_root"),
        IoError::FormatMismatch => ("policy", "extension_refused"),
        IoError::LimitRaiseForbidden { .. } => ("policy", "human_only"),
        IoError::FormatUnknown | IoError::FormatAmbiguous => ("validation", "schema"),
        IoError::LimitExceeded { limit: LimitKind::Wall, .. } => ("cancelled", "timeout"),
        IoError::LimitExceeded { .. } => ("validation", "effect_limit"),
        IoError::Malformed { .. } | IoError::TruncatedFile { .. } => ("validation", "bad_artifact"),
        IoError::UnitRequired | IoError::UnitConflict => ("precondition", "false"),
        IoError::Io { kind: io::ErrorKind::NotFound, .. } => ("precondition", "false"),
        IoError::Io { .. } if from_reader => ("internal", "handler_failed"),
        IoError::Io { .. } => ("internal", "storage"),
        IoError::ReaderCrashed => ("internal", "handler_failed"),
        IoError::TargetExists | IoError::FormatDuplicate => ("internal", "invariant_violated"),
    }
}

/// What to do about a file that does not say its unit.
const UNIT_HELP: &str = "the file does not say its unit of length. Give it as `unit`, for example `mm`";

/// What to do about a second import of the same thing into the same stage.
pub const REPEATED_IMPORT_HELP: &str = "It was imported with the same settings, so use that one. With another \
                                        unit, role or option the file can be imported again; to have the same \
                                        twice, import it into another stage";
/// What to do when only the file itself is wanted in addition.
const KEEP_AFTERWARDS: &str = "The file itself can only be kept with its import. If the first import did not keep \
                               it, undo that one, then import the file again with `keep_source`";
/// What to do with the first of two imports of one file.
const REMOVE_FIRST: &str = "If the first was wrong, do not use it any more, or undo its import if nothing was made \
                            from it";

/// The most of an element's name that a sentence quotes.
const MAX_NAME_IN_TEXT: usize = 80;

fn tree_bus_code(e: &TreeError) -> (&'static str, &'static str) {
    match e {
        TreeError::UnregisteredType(_) => ("validation", "unregistered_type"),
        TreeError::Name => ("validation", "name"),
        TreeError::BadStage(_) | TreeError::StageNotFound(_) | TreeError::AmbiguousStage(_) => {
            ("validation", "bad_stage")
        }
        TreeError::IdCollision(_) => ("conflict", "id_collision"),
        _ => ("internal", "invariant_violated"),
    }
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Io(IoError::UnitRequired) | ImportError::Reader(IoError::UnitRequired) => {
                f.write_str(UNIT_HELP)
            }
            ImportError::Io(
                e @ IoError::LimitExceeded { limit: LimitKind::Bytes | LimitKind::Alloc | LimitKind::Elements, .. },
            ) => {
                write!(f, "{e}. Export the file again with fewer points or triangles, or in several parts")
            }
            ImportError::Io(e) => write!(f, "{e}"),
            ImportError::Reader(e) => write!(f, "{}: {e}", self.code()),
            ImportError::Diagnostic { code, at, details } => {
                f.write_str(code)?;
                if let Some(pos) = at {
                    write!(f, " at {pos}")?;
                }
                for (i, detail) in details.iter().enumerate() {
                    let between = if i == 0 { ": " } else { " " };
                    write!(f, "{between}{}", detail.text().as_display())?;
                }
                Ok(())
            }
            ImportError::BadParams(r) | ImportError::BadOptions(r) | ImportError::BadEvent(r) => {
                write!(f, "{}: {r}", self.code())
            }
            ImportError::Provenance(c) => write!(f, "bad_provenance: {c}"),
            ImportError::UnitOnlyInText { said, unit } => write!(
                f,
                "the file has no unit of its own, but it says \"{said}\". If that is right, give the unit as `unit`: `{}`",
                unit.symbol()
            ),
            ImportError::AlreadyImported { id, name, keep } => {
                let name: String = name.chars().take(MAX_NAME_IN_TEXT).collect();
                let help = if *keep { KEEP_AFTERWARDS } else { REPEATED_IMPORT_HELP };
                write!(f, "this file is already imported into this stage, as \"{name}\" (element {id}). {help}")
            }
            ImportError::Tree(e) => write!(f, "{e}"),
            ImportError::Internal(r) => write!(f, "internal: {r}"),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for ImportError {}

// ---------------------------------------------------------------------------------------
// Blobs, the cancellable source and the stage sink

/// Where payloads are stored: the content-addressed store. `put` returns the content
/// address (SHA-256 of the bytes).
pub trait BlobSink {
    fn put(&mut self, bytes: &[u8]) -> Result<Digest, IoError>;

    /// Stores all that `reader` gives and returns the address that `put` would return for it. A store that
    /// can take a large file in pieces has its own way to do this.
    fn put_from(&mut self, reader: &mut dyn Read) -> Result<Digest, IoError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).map_err(|e| IoError::Io { kind: e.kind(), at: Position::byte(0) })?;
        self.put(&bytes)
    }
}

/// An in-memory [`BlobSink`] (tests, conformance kit): digest to bytes.
#[derive(Debug, Clone, Default)]
pub struct MemoryBlobs {
    /// The stored blobs.
    pub blobs: BTreeMap<Digest, Vec<u8>>,
}

impl BlobSink for MemoryBlobs {
    fn put(&mut self, bytes: &[u8]) -> Result<Digest, IoError> {
        let d =
            content_address(bytes).ok_or(IoError::Malformed { at: Position::byte(0), reason: "payload address" })?;
        self.blobs.entry(d).or_insert_with(|| bytes.to_vec());
        Ok(d)
    }
}

/// [`BlobSink`] over the project blob store (feature `cas`). A payload of at most
/// [`MAX_PAYLOAD_BYTES`] is one blob; a larger one is a chunked object, named by the digest of
/// its chunk manifest. Both are read back with `BlobStore::read_object`.
#[cfg(feature = "cas")]
#[derive(Debug)]
pub struct CasBlobs<'a>(pub &'a fid_store::cas::BlobStore);

#[cfg(feature = "cas")]
impl BlobSink for CasBlobs<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<Digest, IoError> {
        self.put_from(&mut &*bytes)
    }

    fn put_from(&mut self, reader: &mut dyn Read) -> Result<Digest, IoError> {
        match self.0.put(reader, fid_store::cas::PutOpts::default()) {
            Ok(fid_store::cas::Address::Blob(b)) => Ok(b.digest),
            Ok(fid_store::cas::Address::Object(o)) => Ok(o.manifest_digest),
            Err(e) => Err(IoError::Io { kind: e.io_kind().unwrap_or(io::ErrorKind::Other), at: Position::byte(0) }),
        }
    }
}

fn sha256_of(bytes: &[u8]) -> Digest {
    Digest::from_bytes(Sha256::digest(bytes).into())
}

/// The address `CORE.STO.CAS` gives `bytes`, without a store: the SHA-256 of one blob, or, above
/// [`MAX_PAYLOAD_BYTES`], the SHA-256 of the canonical `fid-chunks@1` manifest. A dry run and a
/// replay name a payload as the commit does. Tested against `fid_store::cas::address_of`.
pub fn content_address(bytes: &[u8]) -> Option<Digest> {
    let size = len64(bytes.len());
    if size <= MAX_PAYLOAD_BYTES {
        return Some(sha256_of(bytes));
    }
    let chunk = usize::try_from(MAX_PAYLOAD_BYTES).ok()?;
    object_address(bytes.chunks(chunk).map(sha256_of).collect(), size)
}

/// [`content_address`] of all that `reader` gives, with one chunk of it in memory.
fn stream_address(reader: &mut dyn Read) -> io::Result<Option<Digest>> {
    let (mut chunks, mut size, mut chunk) = (Vec::new(), 0u64, Vec::new());
    loop {
        chunk.clear();
        reader.take(MAX_PAYLOAD_BYTES).read_to_end(&mut chunk)?;
        if chunk.is_empty() && !chunks.is_empty() {
            break;
        }
        size = size.saturating_add(len64(chunk.len()));
        chunks.push(sha256_of(&chunk));
        if len64(chunk.len()) < MAX_PAYLOAD_BYTES {
            break;
        }
    }
    Ok(match chunks.as_slice() {
        [one] => Some(*one),
        _ => object_address(chunks, size),
    })
}

fn object_address(chunks: Vec<Digest>, size: u64) -> Option<Digest> {
    let chunks = chunks.iter().map(|c| CValue::Str(c.as_str().to_string())).collect();
    let manifest = CValue::Obj(BTreeMap::from([
        ("chunk_size".to_string(), CValue::U64(MAX_PAYLOAD_BYTES)),
        ("chunks".to_string(), CValue::Arr(chunks)),
        ("format".to_string(), CValue::Str("fid-chunks@1".to_string())),
        ("size".to_string(), CValue::U64(size)),
    ]));
    Some(sha256_of(&fid_canon::to_canonical_bytes(&manifest).ok()?))
}

fn len64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// The file under the bounded source: every read first checks the cancel flag, so a long
/// read is cancellable between any two reads, whatever the reader does.
pub struct CancelRead<'s> {
    inner: &'s mut dyn Read,
    cancel: Option<&'s AtomicBool>,
}

impl fmt::Debug for CancelRead<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelRead").field("cancel", &self.cancel.is_some()).finish_non_exhaustive()
    }
}

impl Read for CancelRead<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if is_set(self.cancel) {
            return Err(io::Error::other("import cancelled"));
        }
        self.inner.read(buf)
    }
}

/// The source a reader reads: the untrusted file through the cancellable, hashing, bounded
/// source.
pub type ImportSource<'s> = HashingSource<CancelRead<'s>>;

/// One entity a reader staged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedEntity {
    /// Registered element type ID.
    pub type_id: String,
    /// The checked name (a placeholder if the file's name was refused).
    pub name: ElementName,
    /// Content address of the payload.
    pub payload: Digest,
    /// Its place in the file, which its ID comes from.
    pub index: u64,
    /// Whether the file has no name for it, so that its name is that of the file.
    unnamed: bool,
}

/// `text` in NFC, as macOS does not write the names of files, and without the characters that a name
/// cannot hold.
fn clean(text: &str) -> String {
    text.nfc().filter(|c| !fid_types::text::is_forbidden_char(*c)).collect::<String>().nfc().collect()
}

/// The name of an element after the file called `name`: without its ending when that is the ending of a
/// format that is read here, so that `part.v2.stl` is called `part.v2`. Empty when nothing is left.
fn file_label(name: &str, known: impl Fn(&str) -> bool) -> String {
    let ending = crate::detect::extension_of(name).filter(|e| known(e.as_str()));
    let stem = match (ending, name.rfind('.')) {
        (Some(_), Some(dot)) if dot > 0 => name.get(..dot).unwrap_or(name),
        _ => name,
    };
    clean(stem).trim().chars().take(MAX_LABEL_CHARS).collect::<String>().trim_end().to_string()
}

/// Room for a space and a number after the name of a file.
const MAX_LABEL_CHARS: usize = MAX_NAME_CHARS - 24;

/// The type names of geometry, whose names a person picks elements by.
const GEOMETRY: &str = "geo.";

/// Gives every new element a name that tells it apart. Several of a file without names of their own are
/// numbered from 1. A mesh, a cloud or a body whose name another element of the project or of the file has
/// already gets a number after it, from 2 on. Entities of a document keep the names that it gives them.
fn unique_names<'a>(entities: &mut [StagedEntity], project: impl Iterator<Item = &'a str>) -> Result<(), ImportError> {
    let several = entities.iter().filter(|e| e.unnamed).count() > 1;
    let named = entities.iter().any(|e| e.type_id.starts_with(GEOMETRY));
    if !several && !named {
        return Ok(());
    }
    let mut taken: BTreeSet<String> = project.map(str::to_string).collect();
    // A number is not given when another element of the file is called that already.
    let own: BTreeSet<String> =
        entities.iter().filter(|e| !e.unnamed).map(|e| e.name.as_untrusted_str().to_string()).collect();
    // The last number of each name, so that many equal names do not take many rounds.
    let mut last = BTreeMap::<String, u64>::new();
    for e in entities.iter_mut() {
        let name = e.name.as_untrusted_str().to_string();
        let alone = !(several && e.unnamed);
        if alone && (!e.type_id.starts_with(GEOMETRY) || taken.insert(name.clone())) {
            continue;
        }
        let base: String = name.chars().take(MAX_LABEL_CHARS).collect();
        let number = last.entry(name).or_insert(u64::from(alone));
        let numbered = loop {
            *number = number.saturating_add(1);
            let numbered = format!("{} {number}", base.trim_end());
            if !own.contains(&numbered) && taken.insert(numbered.clone()) {
                break numbered;
            }
        };
        e.name = ElementName::new(&numbered).map_err(|_| ImportError::Internal("numbered name"))?;
    }
    Ok(())
}

/// Gives the name of the caller to the one element of the import. In an import of several it is only for
/// those to which the file gives no name, and the report says that the others keep theirs.
fn call_it(name: &str, entities: &mut [StagedEntity], report: &mut ReportBuilder) -> Result<(), ImportError> {
    if let [only] = entities {
        only.name = ElementName::new(name).map_err(|_| ImportError::BadParams(BAD_NAME))?;
        only.unnamed = true;
        return Ok(());
    }
    let kept = entities.iter().filter(|e| !e.unnamed).count();
    if kept > 0 {
        let code = Code::new(NAME_NOT_FOR_ALL).map_err(|_| ImportError::Internal("warning code"))?;
        let all = entities.len();
        let said = format!("{kept} of the {all} new elements keep the names that the file gives them");
        report.warn(&code, None, &UntrustedText::new(&said));
    }
    Ok(())
}

/// Names the elements that are empty, or larger than anything that is measured: the file was cut or damaged,
/// or its unit is another one.
fn doubt_sizes(
    sizes: &BTreeMap<usize, (SizeIn, ElementSize)>,
    entities: &[StagedEntity],
    length: LengthUnit,
    report: &mut ReportBuilder,
) -> Result<(), ImportError> {
    for (place, (unit, size)) in sizes {
        let metres =
            if *unit == SizeIn::File { f64::from(length.ratio().0) / f64::from(length.ratio().1) } else { 1.0 };
        let long = size.extent.map_or(0.0, |e| e.into_iter().fold(0.0, f64::max)) * metres;
        let (code, why) = match size.count {
            0 => ("element_empty", "has nothing in it".to_string()),
            _ if long > MAX_LIKELY_M => ("size_unlikely", format!("is {long:.1e} m long. Check the file and its unit")),
            _ => continue,
        };
        let code = Code::new(code).map_err(|_| ImportError::Internal("warning code"))?;
        let name = entities.get(*place).map_or("", |e| e.name.as_untrusted_str());
        report.warn(&code, None, &UntrustedText::new(&format!("\"{name}\" {why}")));
    }
    Ok(())
}
/// The longest element that is not doubted, in metres.
const MAX_LIKELY_M: f64 = 1e5;

/// The sentence about a file that declares another unit than the caller gave.
pub fn unit_differs(declared: LengthUnit, given: LengthUnit) -> String {
    let (declared, given) = (declared.symbol(), given.symbol());
    format!("leave the unit out: the file says that it is in `{declared}`, and the unit given is `{given}`")
}

/// The warning about a unit in a comment or a title that is not the one the caller gave.
const UNIT_TEXT_DIFFERS: &str = "unit_text_differs";

/// The warning of an import of several elements, some of which keep their names.
const NAME_NOT_FOR_ALL: &str = "name_not_for_all";

/// What the size of an element counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counted {
    Points,
    Triangles,
    Faces,
}

impl Counted {
    pub fn as_str(self) -> &'static str {
        match self {
            Counted::Points => "points",
            Counted::Triangles => "triangles",
            Counted::Faces => "faces",
        }
    }
}

/// How large an element is: what a person tells two of them apart by, and sees a wrong unit from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElementSize {
    pub of: Counted,
    pub count: u64,
    /// The box around it along the axes of the file, when it has one.
    pub extent: Option<[f64; 3]>,
}

impl ElementSize {
    /// The size of `count` things around `points`.
    pub fn around(of: Counted, count: u64, points: impl IntoIterator<Item = [f64; 3]>) -> ElementSize {
        let mut points = points.into_iter();
        let extent = points.next().map(|first| {
            let (mut min, mut max) = (first, first);
            for p in points {
                for ((low, high), x) in min.iter_mut().zip(max.iter_mut()).zip(p) {
                    if x < *low {
                        *low = x;
                    }
                    if x > *high {
                        *high = x;
                    }
                }
            }
            [max[0] - min[0], max[1] - min[1], max[2] - min[2]]
        });
        ElementSize { of, count, extent }
    }
}

/// The unit in which a reader gives the size of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SizeIn {
    File,
    Metres,
}

/// A fault injected for the conformance kit and tests (feature `test-hooks`): the real
/// command path runs, only the sink misbehaves.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The sink takes `n` entities, then fails with `io{Other}` (a failing store).
    FailAfter(u64),
    /// A cancel arrives right after the `n`-th entity.
    CancelAfter(u64),
}

/// The test seams of an import; empty unless the `test-hooks` feature is on.
#[derive(Debug, Clone, Copy, Default)]
struct Hooks {
    #[cfg(any(test, feature = "test-hooks"))]
    fault: Option<Fault>,
}

#[cfg(any(test, feature = "test-hooks"))]
impl Hooks {
    fn fail_at(&self, staged: u64) -> bool {
        matches!(self.fault, Some(Fault::FailAfter(k)) if staged >= k)
    }

    fn cancel_after(&self, staged: u64) -> bool {
        matches!(self.fault, Some(Fault::CancelAfter(k)) if staged >= k)
    }
}

#[cfg(not(any(test, feature = "test-hooks")))]
impl Hooks {
    fn fail_at(&self, _staged: u64) -> bool {
        false
    }

    fn cancel_after(&self, _staged: u64) -> bool {
        false
    }
}

/// Tracked allocation of one part: its address in the import and in the event of the commit.
const PART_COST: u64 = 512;

/// Tracked allocation of one staged entity with `text` bytes of name and type and a payload
/// of `payload` bytes (see [`COMMIT_ENTITY_COST`]).
pub fn entity_cost(text: u64, payload: u64) -> u64 {
    STAGED_ENTITY_COST
        .saturating_add(COMMIT_ENTITY_COST)
        .saturating_add(text.saturating_mul(TEXT_COPIES))
        .saturating_add(payload)
}

/// Why a name from the file cannot be an element name, if it cannot.
fn name_problem(raw: &str) -> Option<&'static str> {
    if raw.chars().any(fid_types::text::is_forbidden_char) {
        Some(NAME_FORBIDDEN)
    } else if raw.chars().nth(MAX_NAME_CHARS).is_some() {
        Some(NAME_TOO_LONG)
    } else if ElementName::new(raw).is_err() {
        Some(NAME_NOT_NFC)
    } else {
        None
    }
}

/// Where a reader reads from and puts what it read: the source, entities with their
/// payloads, the length unit and format version the file declares, untrusted metadata.
/// Every entity is charged to the source's budget before it is kept.
pub struct StageSink<'s, 'b> {
    src: ImportSource<'s>,
    blobs: Option<&'b mut dyn BlobSink>,
    entities: Vec<StagedEntity>,
    /// By the place of the entity in `entities`.
    sizes: BTreeMap<usize, (SizeIn, ElementSize)>,
    /// The places of the entities that a comparison refuses.
    not_comparable: BTreeSet<usize>,
    parts: BTreeSet<Digest>,
    /// What the reader needs to know first.
    asks: Option<(&'static str, crate::ReportText)>,
    declared_unit: Option<LengthUnit>,
    caller_unit: Option<LengthUnit>,
    role: Option<String>,
    flip: Option<bool>,
    format_version: Option<VersionToken>,
    declared: BTreeMap<String, UntrustedText>,
    refusal: Option<ImportError>,
    cancel: Option<&'s AtomicBool>,
    hooks: Hooks,
    cancelled: bool,
    file_label: String,
    /// Bytes of the file's name, which every element keeps.
    file_name_bytes: u64,
    file_bytes: u64,
    /// The first text of the file that names a unit, and that unit.
    named_unit: Option<(String, LengthUnit)>,
}

impl fmt::Debug for StageSink<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StageSink").field("entities", &self.entities.len()).finish_non_exhaustive()
    }
}

impl<'s> StageSink<'s, '_> {
    /// The name for what the file itself gives no name: that of the caller, or else that of the file
    /// without its folder and its ending.
    pub fn file_label(&self) -> &str {
        &self.file_label
    }

    /// The size of the file, as the file system has it. The file may end earlier or later.
    pub fn file_bytes(&self) -> u64 {
        self.file_bytes
    }

    /// The caller's requested length unit, for readers that materialise SI geometry before staging.
    pub fn caller_unit(&self) -> Option<LengthUnit> {
        self.caller_unit
    }

    /// Whether points or a mesh are the design or a measurement, when the caller said so and the reader has no
    /// option for it.
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }

    /// Whether the caller wants a mesh turned round, or left as it is in the file; `None` leaves it to the reader.
    pub fn flip(&self) -> Option<bool> {
        self.flip
    }

    /// Abort staging with a format-specific diagnostic. Preserve the closed
    /// IO.REG.LIMITS taxonomy at the reader boundary and propagate the richer
    /// refusal through the command envelope. Cancellation still takes priority.
    pub fn reject(
        &mut self,
        code: &'static str,
        at: Option<Position>,
        details: impl IntoIterator<Item = String>,
    ) -> IoError {
        let details = details.into_iter().take(100).map(|s| crate::ReportText::new(&UntrustedText::new(&s))).collect();
        self.refusal = Some(ImportError::Diagnostic { code, at, details });
        IoError::Malformed { at: at.unwrap_or_default(), reason: code }
    }
    /// The flag that cancels the import, for work that reads no file and stages nothing.
    pub fn cancel_flag(&self) -> Option<&'s AtomicBool> {
        self.cancel
    }

    /// The file, through the cancellable, hashing, bounded source. Its budget
    /// ([`HashingSource::budget_mut`]) is the one budget of the import.
    pub fn source(&mut self) -> &mut ImportSource<'s> {
        &mut self.src
    }

    /// Stages one entity of a registered element type with a name and its payload bytes.
    /// The payload goes to the store (hashed only on a dry run). The entity and its texts and
    /// payload are charged to the budget first ([`entity_cost`], one element). A name that
    /// cannot be an element name keeps the entity under `unnamed-<index>`, with a report
    /// warning holding the position, the reason and the original text. An empty name says that the
    /// file has none: the entity is called after the file, with a number when there are several.
    ///
    /// The ID of the entity comes from its position among those staged. A reader that can leave
    /// something out of the import uses [`Self::add_entity_at`].
    pub fn add_entity(
        &mut self,
        type_id: &str,
        name: &UntrustedText,
        payload: &[u8],
        at: Position,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        self.add_entity_at(len64(self.entities.len()), type_id, name, payload, at, report)
    }

    /// [`Self::add_entity`] for the entity at place `index` of the file. Its ID comes from that place,
    /// so it is the same whatever else is selected: two selections of one file can both be
    /// imported into a stage, and the same thing twice cannot. Two entities at one place are refused.
    pub fn add_entity_at(
        &mut self,
        index: u64,
        type_id: &str,
        name: &UntrustedText,
        payload: &[u8],
        at: Position,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        if self.cancelled || is_set(self.cancel) {
            self.cancelled = true;
            return Err(IoError::Io { kind: io::ErrorKind::Interrupted, at });
        }
        let n = len64(self.entities.len());
        if self.hooks.fail_at(n) {
            return Err(IoError::Io { kind: io::ErrorKind::Other, at });
        }
        if n >= MAX_IMPORT_ENTITIES {
            return Err(IoError::LimitExceeded { limit: LimitKind::Elements, value: MAX_IMPORT_ENTITIES, at });
        }
        let size = len64(payload.len());
        if size > MAX_ENTITY_BYTES {
            return Err(IoError::LimitExceeded { limit: LimitKind::Alloc, value: MAX_ENTITY_BYTES, at });
        }
        let kind =
            TypeName::new(type_id).map_err(|_| IoError::Malformed { at, reason: "entity type is not a type name" })?;
        let unnamed = name.raw().trim().is_empty() && !self.file_label.is_empty();
        let after_file = UntrustedText::new(&self.file_label);
        let name = if unnamed { &after_file } else { name };
        let placeholder = format!("{PLACEHOLDER_PREFIX}{n}");
        let text =
            len64(name.raw().len().saturating_add(24).max(placeholder.len())).saturating_add(len64(type_id.len()));
        let text = text.saturating_add(self.file_name_bytes);
        let budget = self.src.budget_mut();
        budget.charge_elements(1, at)?;
        budget.charge_alloc(entity_cost(text, size), at)?;
        let element_name = match name_problem(name.raw()) {
            None => ElementName::new(name.raw()).map_err(|_| IoError::Malformed { at, reason: "name" })?,
            Some(reason) => {
                let pos = ReportPos::new(at).map_err(|_| IoError::Malformed { at, reason: "bad position" })?;
                let code = Code::new(reason).map_err(|_| IoError::Malformed { at, reason: "bad code" })?;
                report.warn(&code, Some(pos), &UntrustedText::new(&format!("{placeholder}: {}", name.raw())));
                ElementName::new(&placeholder).map_err(|_| IoError::Malformed { at, reason: "placeholder" })?
            }
        };
        let payload = match self.blobs.as_deref_mut() {
            Some(b) => b.put(payload)?,
            None => content_address(payload).ok_or(IoError::Malformed { at, reason: "payload address" })?,
        };
        self.entities.try_reserve(1).map_err(|_| IoError::Io { kind: io::ErrorKind::OutOfMemory, at })?;
        self.entities.push(StagedEntity { type_id: type_id.to_string(), name: element_name, payload, index, unnamed });
        report.count(&kind, 1);
        if self.hooks.cancel_after(len64(self.entities.len())) {
            self.cancelled = true;
        }
        Ok(())
    }

    /// Says how large the entity is that was staged last, with lengths in the unit of the file.
    pub fn size_in_file_unit(&mut self, size: ElementSize) {
        self.size(SizeIn::File, size);
    }

    /// Says how large the entity is that was staged last, with lengths in metres.
    pub fn size_in_metres(&mut self, size: ElementSize) {
        self.size(SizeIn::Metres, size);
    }

    /// Says that a comparison refuses the entity that was staged last. A warning says why.
    pub fn not_comparable(&mut self) {
        self.not_comparable.extend(self.entities.len().checked_sub(1));
    }

    fn size(&mut self, unit: SizeIn, size: ElementSize) {
        if let Some(last) = self.entities.len().checked_sub(1) {
            self.sizes.insert(last, (unit, size));
        }
    }

    /// Stores bytes that the payload of an entity names by their address, such as one chunk of a
    /// large cloud. They become reachable with the entities of the import
    /// ([`PreparedImport::parts`]). The caller charges the memory it holds them in; a part itself
    /// does not stay in memory.
    pub fn add_part(&mut self, bytes: &[u8]) -> Result<Digest, IoError> {
        let at = Position::byte(self.src.bytes_hashed());
        if self.cancelled || is_set(self.cancel) {
            self.cancelled = true;
            return Err(IoError::Io { kind: io::ErrorKind::Interrupted, at });
        }
        if len64(bytes.len()) > MAX_ENTITY_BYTES {
            return Err(IoError::LimitExceeded { limit: LimitKind::Alloc, value: MAX_ENTITY_BYTES, at });
        }
        let address = match self.blobs.as_deref_mut() {
            Some(b) => b.put(bytes)?,
            None => content_address(bytes).ok_or(IoError::Malformed { at, reason: "payload address" })?,
        };
        if self.parts.insert(address) {
            self.src.budget_mut().charge_alloc(PART_COST, at)?;
        }
        Ok(address)
    }

    /// The reader needs an answer from the caller first. A dry run reports what it has found so far. Any
    /// other import is refused with `code` and `why`, because it would look as if something was imported.
    /// Call it before anything is staged.
    pub fn ask(&mut self, code: &'static str, why: &str) {
        self.asks = Some((code, crate::ReportText::new(&UntrustedText::new(why))));
    }

    /// A comment or a title of a file whose format has no unit. When it names one that is not the one the
    /// caller gave, the report says so.
    pub fn free_text(&mut self, text: &UntrustedText) {
        if self.named_unit.is_none() {
            let said = || clean(text.raw()).trim().replace('"', "'").chars().take(MAX_NAME_IN_TEXT).collect();
            self.named_unit = crate::unit_text::named_unit(text.raw()).map(|unit| (said(), unit));
        }
    }

    /// The length unit the file declares.
    pub fn declare_unit(&mut self, unit: LengthUnit) {
        self.declared_unit = Some(unit);
    }

    /// The format version the reader identified (recorded in the provenance, PROV-001).
    pub fn declare_format_version(&mut self, version: VersionToken) {
        self.format_version = Some(version);
    }

    /// Untrusted metadata the file declares, kept in the provenance record.
    pub fn declare(&mut self, key: &str, value: UntrustedText) {
        self.declared.insert(key.to_string(), value);
    }

    /// Entities staged so far.
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }
}

// ---------------------------------------------------------------------------------------
// Readers

/// One format reader.
pub trait Reader {
    /// Readers must explicitly opt into unit replacement. A caller cannot
    /// silently override a file declaration via unchecked option keys.
    fn override_unit(&self, _effective: &CValue) -> bool {
        false
    }
    /// The format it reads; must be registered for import.
    fn format(&self) -> &FormatId;

    /// Reader ID and version, journaled with every import.
    fn info(&self) -> &ReaderInfo;

    /// Checks the caller's options and returns the effective options (defaults filled in).
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        match given {
            CValue::Obj(_) => Ok(given.clone()),
            _ => Err("options must be an object"),
        }
    }

    /// The effective options of a recorded import. A reader that writes something else than an earlier
    /// version did shows it by an option, and reads as before when an entry does not have it.
    fn recorded_options(&self, recorded: &CValue) -> Result<CValue, &'static str> {
        self.options(recorded)
    }

    /// Reads [`StageSink::source`] with the effective options into `sink`, reporting to
    /// `report`. Must be deterministic for the same bytes and options, must treat every byte
    /// as untrusted data, and must charge what it allocates to the source's budget.
    fn read(&self, opts: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError>;
}

// ---------------------------------------------------------------------------------------
// Parameters

/// The parameters of `import.file@1` (with optional `format`) or `import.<format>@1`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportParams {
    /// A `root://` handle, or for a human principal also a raw path.
    pub source: String,
    /// The format (`import.file@1` only; detected when absent).
    pub format: Option<FormatId>,
    /// The caller's length unit.
    pub unit: Option<LengthUnit>,
    /// Whether points or a mesh are the design or a measurement: one of [`ROLES`]. It is kept among the
    /// effective options, as the option `role` of a reader that has one.
    pub role: Option<String>,
    /// What to call the new element, in place of the name in the file or of the file.
    pub name: Option<String>,
    /// The target stage: a stage ID or label; the active stage when absent.
    pub stage: Option<String>,
    /// Reader options; `{}` when not given.
    pub options: CValue,
    /// Read and report only; commit nothing, store no blob.
    pub dry_run: bool,
    /// Store the file itself in the project too. Without it the record names the file by its digest only.
    pub keep_source: bool,
}

fn unit_of(symbol: &str) -> Option<LengthUnit> {
    LengthUnit::ALL.into_iter().find(|u| u.symbol() == symbol)
}

/// The parameter, and the option, that says what points and meshes are.
const ROLE: &str = "role";
/// What points and meshes are: the design, or a measurement.
pub const ROLES: [&str; 2] = ["nominal", "actual"];
const BAD_ROLE: &str = "role: nominal or actual";

fn role_of(v: &CValue) -> Option<String> {
    match v {
        CValue::Str(s) if ROLES.contains(&s.as_str()) => Some(s.clone()),
        _ => None,
    }
}

/// Whether what is read from `format` is either the design or a measurement. A CAD body is always the
/// design, and results say themselves what they are.
pub fn takes_role(format: &FormatId) -> bool {
    ["mesh-", "cloud-"].iter().any(|kind| format.as_str().starts_with(kind))
}

/// The options for the reader, and the role when the reader has no option for it. A recorded import has the
/// role among its options, so a replay finds it there.
fn split_role(
    params: &ImportParams,
    format: &FormatId,
    reg: &Registry,
) -> Result<(CValue, Option<String>), ImportError> {
    let mut options = params.options.clone();
    if !takes_role(format) {
        return match params.role {
            None => Ok((options, None)),
            Some(_) => Err(ImportError::BadParams("role: only points and meshes take one; a CAD body is the design")),
        };
    }
    let schema = reg.get(format, Direction::Import).map(|d| d.options_schema());
    let own = matches!(schema, Some(CValue::Obj(s)) if matches!(s.get("properties"), Some(CValue::Obj(p)) if p.contains_key(ROLE)));
    let CValue::Obj(o) = &mut options else { return Err(ImportError::BadParams("options must be an object")) };
    let given = match o.remove(ROLE) {
        None => params.role.clone(),
        Some(v) => {
            let role = role_of(&v).ok_or(ImportError::BadOptions(BAD_ROLE))?;
            if params.role.as_ref().is_some_and(|other| *other != role) {
                return Err(ImportError::BadParams("role: the option of that name says something else"));
            }
            Some(role)
        }
    };
    match given {
        Some(role) if own => {
            o.insert(ROLE.to_string(), CValue::Str(role));
            Ok((options, None))
        }
        role => Ok((options, role)),
    }
}

/// The parameter, and the option, that turns a mesh round or leaves it as it is.
const FLIP: &str = "flip";
/// Whether `format` holds meshes, which have an outer side.
pub fn takes_flip(format: &FormatId) -> bool {
    format.as_str().starts_with("mesh-")
}
/// What the caller decided about the outer side of a mesh. The reader finds it in the sink and not among its options.
fn take_flip(options: &mut CValue, format: &FormatId) -> Result<Option<bool>, ImportError> {
    let CValue::Obj(o) = options else { return Err(ImportError::BadParams("options must be an object")) };
    match o.remove(FLIP) {
        None => Ok(None),
        Some(CValue::Bool(flip)) if takes_flip(format) => Ok(Some(flip)),
        Some(_) => Err(ImportError::BadOptions("flip: true or false, and only for a mesh")),
    }
}

const BAD_NAME: &str = "name: 1 to 232 characters that can be seen, in Unicode NFC, with no space at the ends";

/// A name that the caller gives, when an element can have it with a number after it.
fn element_name(s: &str) -> Option<String> {
    let fits = !s.is_empty() && s.trim() == s && s.chars().count() <= MAX_LABEL_CHARS;
    (fits && clean(s) == s && ElementName::new(s).is_ok()).then(|| s.to_string())
}

impl ImportParams {
    /// Parameters with the given source and every optional field at its default.
    pub fn new(source: &str) -> ImportParams {
        ImportParams {
            source: source.to_string(),
            format: None,
            unit: None,
            role: None,
            name: None,
            stage: None,
            options: CValue::Obj(BTreeMap::new()),
            dry_run: false,
            keep_source: false,
        }
    }

    /// Reads a params object strictly (unknown fields, wrong types: `bad_params`).
    /// `with_format` is true for `import.file@1`; per-format commands refuse `format`.
    pub fn from_value(v: &CValue, with_format: bool) -> Result<ImportParams, ImportError> {
        let CValue::Obj(o) = v else { return Err(ImportError::BadParams("params must be an object")) };
        const KEYS: [&str; 10] =
            ["dry_run", "flip", "format", KEEP_SOURCE, "name", "options", "role", "source", "stage", "unit"];
        if o.keys().any(|k| !KEYS.contains(&k.as_str()) || (k == "format" && !with_format)) {
            return Err(ImportError::BadParams("unknown field"));
        }
        let source = match o.get("source") {
            Some(CValue::Str(s)) if !s.is_empty() && s.len() <= MAX_SOURCE_BYTES => s.clone(),
            _ => return Err(ImportError::BadParams("source: a non-empty string")),
        };
        let format = match o.get("format") {
            None => None,
            Some(CValue::Str(s)) => {
                Some(FormatId::new(s).map_err(|_| ImportError::BadParams("format: not a format ID"))?)
            }
            Some(_) => return Err(ImportError::BadParams("format must be a string")),
        };
        let unit =
            match o.get("unit") {
                None => None,
                Some(CValue::Str(s)) => Some(unit_of(s).ok_or(ImportError::BadParams(
                    "unit: give one of `m`, `cm`, `mm`, `um`, `nm`, `in`, `ft`, `thou`",
                ))?),
                Some(_) => return Err(ImportError::BadParams("unit must be a string")),
            };
        let role = match o.get(ROLE) {
            None => None,
            Some(v) => Some(role_of(v).ok_or(ImportError::BadParams(BAD_ROLE))?),
        };
        let name = match o.get("name") {
            None => None,
            Some(CValue::Str(s)) => Some(element_name(s).ok_or(ImportError::BadParams(BAD_NAME))?),
            Some(_) => return Err(ImportError::BadParams("name must be a string")),
        };
        let stage = match o.get("stage") {
            None => None,
            Some(CValue::Str(s)) if !s.is_empty() && s.len() <= MAX_STAGE_TEXT_BYTES => Some(s.clone()),
            Some(_) => return Err(ImportError::BadParams("stage: a non-empty string")),
        };
        let options = match o.get("options") {
            None => CValue::Obj(BTreeMap::new()),
            Some(v @ CValue::Obj(_)) => v.clone(),
            Some(_) => return Err(ImportError::BadParams("options must be an object")),
        };
        let options = match (o.get(FLIP), options) {
            (Some(flip), CValue::Obj(mut all)) => {
                if all.insert(FLIP.to_string(), flip.clone()).is_some_and(|other| other != *flip) {
                    return Err(ImportError::BadParams("flip: the option of that name says something else"));
                }
                CValue::Obj(all)
            }
            (_, options) => options,
        };
        let dry_run = match o.get("dry_run") {
            None => false,
            Some(CValue::Bool(b)) => *b,
            Some(_) => return Err(ImportError::BadParams("dry_run must be a boolean")),
        };
        let keep_source = match o.get(KEEP_SOURCE) {
            None => false,
            Some(CValue::Bool(b)) => *b,
            Some(_) => return Err(ImportError::BadParams("keep_source must be a boolean")),
        };
        Ok(ImportParams { source, format, unit, role, name, stage, options, dry_run, keep_source })
    }

    /// Parses params JSON (bounded, duplicate keys refused), then [`ImportParams::from_value`].
    pub fn from_json(bytes: &[u8], with_format: bool) -> Result<ImportParams, ImportError> {
        let v = fid_canon::parse_with_limits(bytes, MAX_JSON_BYTES, MAX_JSON_DEPTH)
            .map_err(|_| ImportError::BadParams("not acceptable JSON"))?;
        ImportParams::from_value(&v, with_format)
    }

    /// Folds the bus's own `dry_run` into the import's (the adapter calls it first).
    pub fn apply_bus_dry_run(&mut self, bus_dry_run: bool) {
        self.dry_run |= bus_dry_run;
    }
}

// ---------------------------------------------------------------------------------------
// The record

/// The journal record of one committed import: the last event of its commit, of type
/// `command` (`import.file@1` or `import.<format>@1`).
#[derive(Debug, Clone, PartialEq)]
pub struct ImportEvent {
    /// The command that ran (also the event type).
    pub command: CommandId,
    /// The principal kind that ran it.
    pub principal: Principal,
    /// The source handle (or a human's raw path).
    pub source: Location,
    /// The format read.
    pub format: FormatId,
    /// The `format` parameter, if one was given (replay passes it again).
    pub format_named: bool,
    /// The caller's unit, if given.
    pub unit: Option<LengthUnit>,
    /// The name that the caller gave, if any (`name` is absent from the record otherwise).
    pub name: Option<String>,
    /// The stage the entities went to.
    pub stage: Uuid,
    /// The effective options.
    pub options: CValue,
    /// The provenance record (`IO.REG.PROV` canonical value, with the format version).
    pub provenance: CValue,
    /// SHA-256 of the provenance record's canonical bytes.
    pub provenance_sha256: Digest,
    /// SHA-256 of the canonical [`ImportReport`] without its `dry_run` flag.
    pub report_sha256: Digest,
    /// The created elements, in entity order (at most [`MAX_IMPORT_ENTITIES`]).
    pub entities: Vec<Uuid>,
    /// Content address of the blob manifest: the canonical JSON array of the entities'
    /// payload addresses, in entity order (the blobs the commit makes reachable).
    pub blob_manifest: Digest,
    /// Number of addresses in the manifest (one per entity).
    pub blob_count: u64,
    /// Where the file itself is in the store, if the caller wanted it kept ([`ImportParams::keep_source`]).
    pub kept_source: Option<Digest>,
}

const EVENT_KEYS: [&str; 14] = [
    "blob_count",
    "blob_manifest",
    "command",
    "entities",
    "format",
    "format_named",
    "options",
    "principal",
    "provenance",
    "provenance_sha256",
    "report_sha256",
    "source",
    "stage",
    "unit",
];

/// In a record only when the caller gave a name.
const NAME_KEY: &str = "name";
/// In a record only when the file was kept.
const KEPT_KEY: &str = "kept_source";
/// The parameter that keeps the file.
const KEEP_SOURCE: &str = "keep_source";
/// What the report says under this name when the file itself was kept.
const KEPT_SOURCE: &str = "kept_source";

fn bad_event(r: &'static str) -> ImportError {
    ImportError::BadEvent(r)
}

fn str_field<'a>(o: &'a BTreeMap<String, CValue>, key: &str) -> Result<&'a str, ImportError> {
    match o.get(key) {
        Some(CValue::Str(s)) => Ok(s),
        _ => Err(bad_event("a field is missing or not a string")),
    }
}

fn principal_from_wire(s: &str) -> Option<Principal> {
    [Principal::Human, Principal::Agent, Principal::Script].into_iter().find(|p| p.as_str() == s)
}

fn canonical_uuid(s: &str) -> Option<Uuid> {
    Uuid::parse(s).ok().filter(|u| u.to_string() == s)
}

/// A `u64` field: the value, or its canonical decimal text (the read-back form).
fn u64_field(v: Option<&CValue>) -> Option<u64> {
    match v {
        Some(CValue::U64(n)) => Some(*n),
        Some(CValue::Str(s)) => s.parse::<u64>().ok().filter(|n| n.to_string() == *s),
        _ => None,
    }
}

/// The blob manifest of `payloads`: canonical JSON array of the addresses.
pub fn blob_manifest(payloads: &[Digest]) -> Result<Vec<u8>, ImportError> {
    let v = CValue::Arr(payloads.iter().map(|d| CValue::Str(d.as_str().to_string())).collect());
    fid_canon::to_canonical_bytes(&v).map_err(|_| ImportError::Internal("manifest is not canonical"))
}

impl ImportEvent {
    /// The record as JSON.
    pub fn to_value(&self) -> CValue {
        let s = |v: &str| CValue::Str(v.to_string());
        let mut o = BTreeMap::new();
        o.insert("blob_count".to_string(), CValue::U64(self.blob_count));
        o.insert("blob_manifest".to_string(), s(self.blob_manifest.as_str()));
        o.insert("command".to_string(), s(self.command.as_str()));
        o.insert("entities".to_string(), CValue::Arr(self.entities.iter().map(|u| s(&u.to_string())).collect()));
        o.insert("format".to_string(), s(self.format.as_str()));
        o.insert("format_named".to_string(), CValue::Bool(self.format_named));
        if let Some(name) = &self.name {
            o.insert(NAME_KEY.to_string(), s(name));
        }
        if let Some(kept) = &self.kept_source {
            o.insert(KEPT_KEY.to_string(), s(kept.as_str()));
        }
        o.insert("options".to_string(), self.options.clone());
        o.insert("principal".to_string(), s(self.principal.as_str()));
        o.insert("provenance".to_string(), self.provenance.clone());
        o.insert("provenance_sha256".to_string(), s(self.provenance_sha256.as_str()));
        o.insert("report_sha256".to_string(), s(self.report_sha256.as_str()));
        o.insert("source".to_string(), s(&self.source.wire()));
        o.insert("stage".to_string(), s(&self.stage.to_string()));
        o.insert("unit".to_string(), self.unit.map_or(CValue::Null, |u| s(u.symbol())));
        CValue::Obj(o)
    }

    /// RFC 8785 canonical bytes.
    pub fn to_json(&self) -> Result<Vec<u8>, ImportError> {
        fid_canon::to_canonical_bytes(&self.to_value()).map_err(|_| ImportError::Internal("record is not canonical"))
    }

    /// The tree event of this record (type = the command ID).
    pub fn tree_event(&self) -> TreeEvent {
        TreeEvent::new(self.command.as_str(), self.to_value())
    }

    /// Reads a record back strictly: canonical bytes, exactly the keys, valid values, and a
    /// provenance whose digest matches `provenance_sha256`.
    pub fn from_json(bytes: &[u8]) -> Result<ImportEvent, ImportError> {
        let v = fid_canon::parse_with_limits(bytes, MAX_JSON_BYTES, MAX_JSON_DEPTH)
            .map_err(|_| bad_event("not acceptable JSON"))?;
        match fid_canon::to_canonical_bytes(&v) {
            Ok(c) if c == bytes => {}
            _ => return Err(bad_event("not in canonical form")),
        }
        ImportEvent::from_value(&v)
    }

    /// Reads a record value strictly (see [`ImportEvent::from_json`]).
    pub fn from_value(v: &CValue) -> Result<ImportEvent, ImportError> {
        let CValue::Obj(o) = v else { return Err(bad_event("must be an object")) };
        let more = [NAME_KEY, KEPT_KEY];
        let given = more.iter().filter(|k| o.contains_key(**k)).count();
        let known = |k: &str| EVENT_KEYS.contains(&k) || more.contains(&k);
        if o.len() != EVENT_KEYS.len() + given || !o.keys().all(|k| known(k)) {
            return Err(bad_event("unknown or missing field"));
        }
        let command = CommandId::parse(str_field(o, "command")?).map_err(|_| bad_event("invalid command ID"))?;
        let principal = principal_from_wire(str_field(o, "principal")?).ok_or(bad_event("invalid principal"))?;
        let source = Location::from_wire(str_field(o, "source")?).map_err(|_| bad_event("invalid source"))?;
        let format = FormatId::new(str_field(o, "format")?).map_err(|_| bad_event("invalid format"))?;
        let format_named = match o.get("format_named") {
            Some(CValue::Bool(b)) => *b,
            _ => return Err(bad_event("format_named must be a boolean")),
        };
        let unit = match o.get("unit") {
            Some(CValue::Null) => None,
            Some(CValue::Str(s)) => Some(unit_of(s).ok_or(bad_event("invalid unit"))?),
            _ => return Err(bad_event("unit must be a string or null")),
        };
        let name = match o.get(NAME_KEY) {
            None => None,
            Some(CValue::Str(s)) => Some(element_name(s).ok_or(bad_event("invalid name"))?),
            Some(_) => return Err(bad_event("name must be a string")),
        };
        let stage = canonical_uuid(str_field(o, "stage")?).ok_or(bad_event("stage"))?;
        let options = match o.get("options") {
            Some(v @ CValue::Obj(_)) => v.clone(),
            _ => return Err(bad_event("options must be an object")),
        };
        let provenance = match o.get("provenance") {
            Some(v @ CValue::Obj(_)) => v.clone(),
            _ => return Err(bad_event("provenance must be an object")),
        };
        let provenance_sha256 =
            Digest::parse(str_field(o, "provenance_sha256")?).map_err(|_| bad_event("invalid provenance_sha256"))?;
        let canon = fid_canon::to_canonical_bytes(&provenance).map_err(|_| bad_event("provenance not canonical"))?;
        if sha256_of(&canon) != provenance_sha256 {
            return Err(bad_event("provenance does not match its digest"));
        }
        let report_sha256 =
            Digest::parse(str_field(o, "report_sha256")?).map_err(|_| bad_event("invalid report_sha256"))?;
        let Some(CValue::Arr(items)) = o.get("entities") else { return Err(bad_event("entities must be an array")) };
        if len64(items.len()) > MAX_IMPORT_ENTITIES {
            return Err(bad_event("too many entities"));
        }
        let entities = items
            .iter()
            .map(|i| match i {
                CValue::Str(s) => canonical_uuid(s).ok_or(bad_event("invalid entity ID")),
                _ => Err(bad_event("entity ID must be a string")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let blob_manifest =
            Digest::parse(str_field(o, "blob_manifest")?).map_err(|_| bad_event("invalid blob_manifest"))?;
        let blob_count = u64_field(o.get("blob_count")).ok_or(bad_event("blob_count must be a u64"))?;
        if blob_count != len64(entities.len()) {
            return Err(bad_event("blob_count is not the entity count"));
        }
        let kept_source = match o.get(KEPT_KEY) {
            None => None,
            Some(_) => Some(Digest::parse(str_field(o, KEPT_KEY)?).map_err(|_| bad_event("invalid kept_source"))?),
        };
        Ok(ImportEvent {
            command,
            principal,
            source,
            format,
            format_named,
            unit,
            name,
            stage,
            options,
            provenance,
            provenance_sha256,
            report_sha256,
            entities,
            blob_manifest,
            blob_count,
            kept_source,
        })
    }
}

/// Registers the record event types of `commands` (`import.file@1`, `import.<format>@1`)
/// with the element tree, translated into no tree change: the tree refuses any event type a
/// domain did not register, so every project that journals imports registers them at
/// start-up.
pub fn register_import_events(reg: &mut ElementTypeRegistry, commands: &[&CommandId]) -> Result<(), ImportError> {
    for c in commands {
        reg.register_event(c.as_str(), |_| Ok(Vec::new())).map_err(ImportError::Tree)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// The skeleton

/// What an import runs against. Built with [`ImportEnv::new`]; the public fields may then be
/// changed.
pub struct ImportEnv<'a> {
    /// The format registry (import descriptors decide detection).
    pub registry: &'a Registry,
    /// The configured import roots.
    pub roots: &'a RootSet,
    /// Who is calling.
    pub principal: Principal,
    /// The principal's journal header commitment (`IO.REG.PROV`).
    pub principal_commit: PrincipalCommit,
    /// The caller's limit overrides (`IO.REG.LIMITS`; only a human may raise one).
    pub limits: LimitRequest,
    /// The project state (read only): stages and the IDs already taken.
    pub tree: &'a Tree,
    /// The project namespace (entity ID derivation).
    pub namespace: Uuid,
    /// Set to cancel; checked before reading, on every read of the file, on every staged
    /// entity and after the reader. Stands in for the `CORE.JOB` cancel token until the bus
    /// adapter passes the job's flag.
    pub cancel: Option<&'a AtomicBool>,
    hooks: Hooks,
}

impl fmt::Debug for ImportEnv<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImportEnv").field("principal", &self.principal).finish_non_exhaustive()
    }
}

impl<'a> ImportEnv<'a> {
    /// An environment with the default limits and no cancel flag.
    pub fn new(
        registry: &'a Registry,
        roots: &'a RootSet,
        principal: Principal,
        principal_commit: PrincipalCommit,
        tree: &'a Tree,
        namespace: Uuid,
    ) -> ImportEnv<'a> {
        ImportEnv {
            registry,
            roots,
            principal,
            principal_commit,
            limits: LimitRequest::default(),
            tree,
            namespace,
            cancel: None,
            hooks: Hooks::default(),
        }
    }

    /// Test seam: injects a sink fault. Exists only with the `test-hooks` feature.
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn set_fault(&mut self, fault: Option<Fault>) {
        self.hooks.fault = fault;
    }
}

/// The outcome of a successful import.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportOutput {
    /// The command result.
    pub report: ImportReport,
    /// The record a real run commits (the would-be record for a dry run).
    pub event: ImportEvent,
}

/// A prepared import: entities staged, events built and checked against a copy of the tree,
/// nothing committed. [`PreparedImport::commit`] applies them; dropping it commits nothing.
#[derive(Debug, Clone)]
pub struct PreparedImport {
    events: Vec<TreeEvent>,
    out: ImportOutput,
    unit: LengthUnit,
    sizes: BTreeMap<usize, ElementSize>,
    not_comparable: BTreeSet<usize>,
    parts: Vec<Digest>,
    manifest: Vec<u8>,
    alloc_charged: u64,
}

impl PreparedImport {
    /// The report the import will return.
    pub fn report(&self) -> &ImportReport {
        &self.out.report
    }

    /// The record (the would-be record for a dry run).
    pub fn event(&self) -> &ImportEvent {
        &self.out.event
    }

    /// Every event of the commit, the record last; empty for a dry run.
    pub fn events(&self) -> &[TreeEvent] {
        &self.events
    }

    /// The unit of the lengths of the file: the one it declares, or the one the caller gave.
    pub fn unit(&self) -> LengthUnit {
        self.unit
    }

    /// How large the entity at `place` of [`ImportEvent::entities`] is, with lengths in [`Self::unit`].
    /// `None` when its reader does not say it.
    pub fn size(&self, place: usize) -> Option<&ElementSize> {
        self.sizes.get(&place)
    }

    /// Whether the entity at `place` can be compared with, as far as its reader knows
    /// ([`StageSink::not_comparable`]).
    pub fn comparable(&self, place: usize) -> bool {
        !self.not_comparable.contains(&place)
    }

    /// The bytes of the blob manifest (stored unless a dry run).
    pub fn manifest(&self) -> &[u8] {
        &self.manifest
    }

    /// The addresses of what the payloads refer to ([`StageSink::add_part`]), sorted. A commit must
    /// keep them reachable together with the payloads.
    pub fn parts(&self) -> &[Digest] {
        &self.parts
    }

    /// The tracked allocation the import charged to its budget, in bytes.
    pub fn alloc_charged(&self) -> u64 {
        self.alloc_charged
    }

    /// Applies the commit to `tree`, all or nothing (nothing for a dry run).
    pub fn commit(self, tree: &mut Tree) -> Result<ImportOutput, ImportError> {
        if !self.events.is_empty() {
            tree.apply_commit(&self.events).map_err(ImportError::Tree)?;
        }
        Ok(self.out)
    }
}

/// True for a name holding `~` followed by a digit (a Windows 8.3 short-name alias), refused
/// on every platform as EXPORT does.
fn short_name_alias(name: &str) -> bool {
    name.as_bytes().windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit())
}

fn requested_components(source: &str) -> Vec<String> {
    match RootHandle::parse(source) {
        Ok(h) => h.rel.components().to_vec(),
        Err(_) => {
            std::path::Path::new(source).file_name().map(|n| vec![n.to_string_lossy().into_owned()]).unwrap_or_default()
        }
    }
}

/// Step 2's lexical checks, before anything is resolved: agents and scripts pass handles
/// only, no component with a short-name alias, and a human raw path's file name must be a
/// plain name.
fn confine(principal: Principal, source: &str) -> Result<(), ImportError> {
    if principal != Principal::Human && !source.starts_with(crate::roots::SCHEME) {
        return Err(IoError::RawPathForbidden.into());
    }
    if requested_components(source).iter().any(|c| short_name_alias(c)) {
        return Err(IoError::PathOutsideRoot.into());
    }
    if RootHandle::parse(source).is_err() && !source.starts_with(crate::roots::SCHEME) {
        let name = std::path::Path::new(source).file_name().and_then(|n| n.to_str());
        // `Path::file_name` drops a trailing `.` component; check the text's last part too.
        let last = source.rsplit(['/', '\\']).next().unwrap_or(source);
        if !name.is_some_and(plain_name) || !plain_name(last) {
            return Err(IoError::PathOutsideRoot.into());
        }
    }
    Ok(())
}

fn location_of(source: &str) -> Result<Location, ImportError> {
    let loc = match RootHandle::parse(source) {
        Ok(h) => Location::handle(h),
        Err(_) => Location::file_of(source),
    };
    loc.map_err(|_: ReportError| ImportError::BadParams("source: not a representable location"))
}

/// The target stage (step 1).
fn target_stage(tree: &Tree, stage: Option<&str>) -> Result<Uuid, ImportError> {
    let Some(text) = stage else { return Ok(tree.active_stage()) };
    if let Some(id) = canonical_uuid(text) {
        return tree.target_stage(Some(&id)).map_err(|_| ImportError::StageNotFound);
    }
    tree.stage_by_label(text).map_err(|e| match e {
        TreeError::AmbiguousStage(_) => ImportError::StageAmbiguous,
        _ => ImportError::StageNotFound,
    })
}

fn detect_error(e: DetectError) -> ImportError {
    match e {
        DetectError::Unknown | DetectError::NotRegistered { .. } => IoError::FormatUnknown.into(),
        DetectError::Ambiguous { candidates, .. } => {
            let both = candidates.iter().map(FormatId::as_str).collect::<Vec<_>>().join(" and ");
            let said = format!("the file fits {both}; give the format");
            let details = vec![crate::ReportText::new(&UntrustedText::new(&said))];
            ImportError::Diagnostic { code: "format_ambiguous", at: None, details }
        }
        DetectError::Mismatch { .. } => IoError::FormatMismatch.into(),
        _ => ImportError::Io(IoError::FormatUnknown),
    }
}

/// Step 4: the format, detected or named, consistently with content and extension.
fn choose_format(
    reg: &Registry,
    prefix: &[u8],
    len: u64,
    name: Option<&str>,
    named: Option<&FormatId>,
) -> Result<Detection, ImportError> {
    let Some(named) = named else {
        return Detection::detect(reg, prefix, len, name, None).map_err(detect_error);
    };
    if reg.get(named, Direction::Import).is_none() {
        return Err(IoError::FormatUnknown.into());
    }
    match reg.detect(prefix, len, None, None) {
        // The caller knows better than a guess from the lines of a text.
        Ok(f) if f != *named && reg.guess(&f, prefix, len).is_none() => return Err(IoError::FormatMismatch.into()),
        Err(DetectError::Ambiguous { candidates, .. }) if !candidates.contains(named) => {
            return Err(IoError::FormatMismatch.into())
        }
        Ok(_) | Err(DetectError::Unknown) | Err(DetectError::Ambiguous { .. }) => {}
        Err(e) => return Err(detect_error(e)),
    }
    if let Some(ext) = name.and_then(crate::detect::extension_of) {
        let by_ext: Vec<&FormatId> = reg
            .list(Direction::Import, crate::detect::OriginFilter::Any)
            .into_iter()
            .filter(|d| d.extensions().contains(&ext))
            .map(|d| d.id())
            .collect();
        if !by_ext.is_empty() && !by_ext.contains(&named) {
            return Err(IoError::FormatMismatch.into());
        }
    }
    Detection::detect(reg, prefix, len, name, Some(named)).map_err(detect_error)
}

fn report_digest(report: &ImportReport) -> Result<Digest, ImportError> {
    let mut v = report.to_cvalue();
    if let CValue::Obj(o) = &mut v {
        o.remove("dry_run");
    }
    let bytes = fid_canon::to_canonical_bytes(&v).map_err(|_| ImportError::Internal("report is not canonical"))?;
    Ok(sha256_of(&bytes))
}

/// The effective options in read-back form, within the `IO.REG.PROV` option bounds (so the
/// record, which nests them twice, stays within [`MAX_JSON_DEPTH`]).
fn normalise(v: &CValue) -> Result<CValue, ImportError> {
    let bytes = fid_canon::to_canonical_bytes(v).map_err(|_| ImportError::BadOptions("options are not canonical"))?;
    if bytes.len() > crate::prov::MAX_OPTIONS_BYTES {
        return Err(ImportError::BadOptions("options are too large"));
    }
    fid_canon::parse_with_limits(&bytes, crate::prov::MAX_OPTIONS_BYTES, crate::prov::MAX_OPTIONS_DEPTH)
        .map_err(|_| ImportError::BadOptions("options are too large or too deep"))
}

fn is_set(flag: Option<&AtomicBool>) -> bool {
    flag.is_some_and(|f| f.load(Ordering::SeqCst))
}

/// The ID of the entity at place `index` of the file `source`, imported into `stage`. A second import of
/// the same thing into the same stage is a conflict, not a silent copy or a replacement. When the file is
/// there with other settings, such as a wrong unit, `settings` ([`settings_digest`]) makes another ID.
pub fn entity_id(
    namespace: Uuid,
    source: &Digest,
    stage: &Uuid,
    index: u64,
    settings: Option<&Digest>,
) -> Result<Uuid, ImportError> {
    let mut o = BTreeMap::new();
    if let Some(settings) = settings {
        o.insert("settings".to_string(), CValue::Str(settings.as_str().to_string()));
    }
    o.insert("index".to_string(), CValue::U64(index));
    o.insert("kind".to_string(), CValue::Str(ENTITY_ID_KIND.to_string()));
    o.insert("source".to_string(), CValue::Str(source.as_str().to_string()));
    o.insert("stage".to_string(), CValue::Str(stage.to_string()));
    let bytes = fid_canon::to_canonical_bytes(&CValue::Obj(o)).map_err(|_| ImportError::Internal("id input"))?;
    Ok(fid_project::uuid_v5(&namespace, &bytes))
}

/// The digest of what decides how the content of a file is taken: the effective options, with the role,
/// and the unit of its lengths.
pub fn settings_digest(options: &CValue, unit: LengthUnit) -> Result<Digest, ImportError> {
    let o = BTreeMap::from([
        ("options".to_string(), options.clone()),
        ("unit".to_string(), CValue::Str(unit.symbol().to_string())),
    ]);
    let bytes = fid_canon::to_canonical_bytes(&CValue::Obj(o)).map_err(|_| ImportError::Internal("settings"))?;
    Ok(sha256_of(&bytes))
}

/// The [`settings_digest`] with which an element was imported. Older projects do not have it.
fn settings_of(e: &fid_project::Element) -> Option<&str> {
    let CValue::Obj(meta) = e.meta() else { return None };
    let Some(CValue::Obj(marker)) = meta.get(PROVENANCE_META_KEY) else { return None };
    if let Some(CValue::Str(s)) = marker.get(SETTINGS_META_KEY) {
        Some(s)
    } else {
        None
    }
}

/// The IDs of the entities at `places` of a file. If the file is in the stage already with other settings,
/// or with settings that an earlier version did not record, the entities get IDs of their own, and the
/// first of those that are there is the second value.
fn entity_ids<'a>(
    env: &ImportEnv<'a>,
    source: &Digest,
    stage: &Uuid,
    places: impl Iterator<Item = u64> + Clone,
    settings: Option<&Digest>,
) -> Result<(Vec<Uuid>, Option<&'a fid_project::Element>), ImportError> {
    let all = |settings| {
        places.clone().map(|i| entity_id(env.namespace, source, stage, i, settings)).collect::<Result<Vec<_>, _>>()
    };
    let there = |ids: &[Uuid]| ids.iter().find_map(|id| env.tree.element(id));
    let (plain, own) = (all(None)?, all(settings)?);
    let (first, again) = (there(&plain), there(&own));
    let same = |e: &&fid_project::Element| settings.is_none_or(|s| settings_of(e) == Some(s.as_str()));
    if let Some(e) = again.or(first.filter(same)) {
        return Err(ImportError::AlreadyImported {
            id: e.id(),
            name: e.name().as_untrusted_str().to_string(),
            keep: false,
        });
    }
    Ok(if first.is_some() { (own, first) } else { (plain, None) })
}

/// The provenance marker of an imported element's `meta` (see [`PROVENANCE_META_KEY`]). `file` is the
/// name of the file, never with its folder, which can name a person or a customer. Entries of earlier
/// versions have no `settings`, and the first ones no `file`.
pub fn provenance_meta(
    evidence: &str,
    provenance_sha256: &Digest,
    settings: Option<&Digest>,
    file: Option<&str>,
) -> CValue {
    let mut marker = BTreeMap::new();
    if let Some(settings) = settings {
        marker.insert(SETTINGS_META_KEY.to_string(), CValue::Str(settings.as_str().to_string()));
    }
    marker.insert("claimed".to_string(), CValue::Bool(true));
    marker.insert("evidence".to_string(), CValue::Str(evidence.to_string()));
    marker.insert("provenance_sha256".to_string(), CValue::Str(provenance_sha256.as_str().to_string()));
    if let Some(file) = file {
        marker.insert(fid_project::SOURCE_FILE_META_KEY.to_string(), CValue::Str(clean(file)));
    }
    let mut meta = BTreeMap::new();
    meta.insert(PROVENANCE_META_KEY.to_string(), CValue::Obj(marker));
    CValue::Obj(meta)
}

fn entity_events(
    root: &Uuid,
    stage: &Uuid,
    ids: &[Uuid],
    staged: &[StagedEntity],
    meta: &CValue,
) -> Result<Vec<TreeEvent>, ImportError> {
    let s = |v: String| CValue::Str(v);
    let root = root.to_string();
    let mut out = Vec::new();
    out.try_reserve(staged.len().saturating_mul(2).saturating_add(1))
        .map_err(|_| ImportError::Internal("cannot reserve the commit"))?;
    for (id, e) in ids.iter().zip(staged) {
        let id = id.to_string();
        let mut created = BTreeMap::new();
        created.insert("id".to_string(), s(id.clone()));
        created.insert("meta".to_string(), meta.clone());
        created.insert("name".to_string(), s(e.name.as_untrusted_str().to_string()));
        created.insert("parent".to_string(), s(root.clone()));
        created.insert("type".to_string(), s(e.type_id.clone()));
        created.insert("visible".to_string(), CValue::Bool(true));
        out.push(TreeEvent::new(fid_project::ELEMENT_CREATED, CValue::Obj(created)));
        let mut set = BTreeMap::new();
        set.insert("digest".to_string(), s(e.payload.as_str().to_string()));
        set.insert("element".to_string(), s(id));
        set.insert("stage".to_string(), s(stage.to_string()));
        set.insert("state".to_string(), s("current".to_string()));
        out.push(TreeEvent::new(fid_project::ELEMENT_SLOT_SET, CValue::Obj(set)));
    }
    Ok(out)
}

/// `size` with its lengths in `unit`, that of the file.
fn in_file_unit(given: SizeIn, size: ElementSize, unit: LengthUnit) -> ElementSize {
    if given == SizeIn::File {
        return size;
    }
    let (metres, parts) = unit.ratio();
    let extent = size.extent.map(|e| e.map(|x| x * f64::from(parts) / f64::from(metres)));
    ElementSize { extent, ..size }
}

/// A rough upper bound of the heap a value holds (BTreeMap nodes counted at twice the entry
/// size for their slack).
fn value_heap(v: &CValue) -> u64 {
    let slot = len64(std::mem::size_of::<CValue>());
    let key = len64(std::mem::size_of::<String>());
    match v {
        CValue::Str(s) => len64(s.len()),
        CValue::Arr(a) => {
            a.iter().fold(len64(a.len()).saturating_mul(slot), |acc, x| acc.saturating_add(value_heap(x)))
        }
        CValue::Obj(o) => o.iter().fold(len64(o.len()).saturating_mul(2 * (slot + key)), |acc, (k, x)| {
            acc.saturating_add(len64(k.len())).saturating_add(value_heap(x))
        }),
        _ => 0,
    }
}

/// Tracked allocation of the copy of `tree` the commit is checked on.
fn tree_copy_cost(tree: &Tree) -> u64 {
    tree.elements().fold(TREE_BASE_COST, |acc, e| {
        acc.saturating_add(COMMIT_ENTITY_COST)
            .saturating_add(len64(e.name().as_untrusted_str().len()).saturating_mul(TEXT_COPIES))
            .saturating_add(value_heap(e.meta()))
    })
}

/// How a run records: normally the caller; on replay the recorded principal and commitment.
struct Authority {
    record_as: Principal,
    commit: PrincipalCommit,
    replays: bool,
    /// The reader that an entry names, where the present one is a later version of it. What this one reads
    /// is compared with what that one recorded.
    reader: Option<ReaderInfo>,
}

/// The reader of a recorded import, when it is an earlier version of `now`.
fn earlier_reader(event: &ImportEvent, now: &ReaderInfo) -> Option<ReaderInfo> {
    let CValue::Obj(provenance) = &event.provenance else { return None };
    let (Some(CValue::Str(id)), Some(CValue::Str(version))) =
        (provenance.get("reader"), provenance.get("reader_version"))
    else {
        return None;
    };
    let parts = |v: &str| v.split('.').map(|n| n.parse::<u64>().ok()).collect::<Option<Vec<_>>>();
    let older = parts(version)? < parts(now.version.as_str())?;
    (older && id == now.id.as_str())
        .then_some(ReaderInfo { id: now.id.clone(), version: VersionToken::new(version).ok()? })
}

fn finished<T>(env: &ImportEnv<'_>, r: Result<T, IoError>) -> Result<T, ImportError> {
    match r {
        _ if is_set(env.cancel) => Err(ImportError::Cancelled),
        Ok(v) => Ok(v),
        Err(e) => Err(e.into()),
    }
}

/// What an entry of an earlier version says by rules that have changed since. The entry shows that by its
/// marker, which has no [`SETTINGS_META_KEY`]. A replay takes two things from the entry: the names of the
/// elements, and whether the marker has the name of the file. What was read from the file, and with what,
/// is compared like in any other entry.
struct Earlier {
    names: Vec<ElementName>,
    file: bool,
}

impl Earlier {
    fn of(recorded: &[TreeEvent]) -> Option<Self> {
        let mut found = Self { names: Vec::new(), file: false };
        for created in recorded.iter().filter(|e| e.event_type == fid_project::ELEMENT_CREATED) {
            let CValue::Obj(o) = &created.body else { return None };
            let Some(CValue::Str(name)) = o.get("name") else { return None };
            let Some(CValue::Obj(meta)) = o.get("meta") else { return None };
            let Some(CValue::Obj(marker)) = meta.get(PROVENANCE_META_KEY) else { return None };
            if marker.contains_key(SETTINGS_META_KEY) {
                return None;
            }
            found.file = marker.contains_key(fid_project::SOURCE_FILE_META_KEY);
            found.names.push(ElementName::new(name).ok()?);
        }
        (!found.names.is_empty()).then_some(found)
    }

    fn name(&self, entities: &mut [StagedEntity]) {
        if entities.len() == self.names.len() {
            for (e, name) in entities.iter_mut().zip(&self.names) {
                e.name = name.clone();
            }
        }
    }
}

fn prepare_with<R: Reader + ?Sized>(
    env: &ImportEnv<'_>,
    auth: &Authority,
    command: &CommandId,
    reader: &R,
    params: &ImportParams,
    blobs: Option<&mut dyn BlobSink>,
    earlier: Option<&Earlier>,
) -> Result<PreparedImport, ImportError> {
    // 1. The stage and the limit request, before anything touches the source.
    let stage = target_stage(env.tree, params.stage.as_deref())?;
    let budget = Budget::new(env.principal, &env.limits)?;
    let format = reader.format().clone();
    if params.format.as_ref().is_some_and(|f| *f != format) {
        return Err(ImportError::Internal("the reader does not read the requested format"));
    }
    if env.registry.get(&format, Direction::Import).is_none() {
        return Err(IoError::FormatUnknown.into());
    }
    let (mut asked, role) = split_role(params, &format, env.registry)?;
    let flip = take_flip(&mut asked, &format)?;
    let effective = if auth.replays { reader.recorded_options(&asked) } else { reader.options(&asked) };
    let for_reader = normalise(&effective.map_err(ImportError::BadOptions)?)?;
    // What the record keeps: the options of the reader, with the role.
    let mut options = for_reader.clone();
    if let CValue::Obj(o) = &mut options {
        o.extend(role.iter().map(|role| (ROLE.to_string(), CValue::Str(role.clone()))));
        o.extend(flip.map(|flip| (FLIP.to_string(), CValue::Bool(flip))));
    }
    if is_set(env.cancel) {
        return Err(ImportError::Cancelled);
    }

    // 2. The source, confined.
    confine(env.principal, &params.source)?;
    let mut file = env.roots.resolve_import(env.principal, &params.source)?;
    let location = location_of(&params.source)?;
    let name = file.path.file_name().and_then(|n| n.to_str()).map(str::to_string);
    if file.root.is_none() && !name.as_deref().is_some_and(plain_name) {
        return Err(IoError::PathOutsideRoot.into());
    }
    let mut report = ReportBuilder::new();
    for w in &file.warnings {
        let code = Code::new(HARD_LINKED).map_err(|_| ImportError::Internal("warning code"))?;
        let RootWarning::HardLinked { links } = w;
        report.warn(&code, None, &UntrustedText::new(&format!("{links} links")));
    }

    // 3. Limits before allocation: the size first, then a bounded prefix.
    let len = file.file.metadata().map_err(|e| IoError::Io { kind: e.kind(), at: Position::byte(0) })?.len();
    if len > budget.limits().bytes() {
        return Err(IoError::LimitExceeded {
            limit: LimitKind::Bytes,
            value: budget.limits().bytes(),
            at: Position::byte(0),
        }
        .into());
    }
    let prefix = read_prefix((&mut file.file).take(DETECT_PREFIX_LEN as u64))
        .map_err(|_| IoError::Io { kind: io::ErrorKind::Other, at: Position::byte(0) })?;
    file.file.seek(SeekFrom::Start(0)).map_err(|e| IoError::Io { kind: e.kind(), at: Position::byte(0) })?;

    // 4. The format, consistently.
    let named = if params.format.is_some() || command.as_str() != IMPORT_FILE { Some(&format) } else { None };
    let detection = choose_format(env.registry, &prefix, len, name.as_deref(), named)?;
    if *detection.format() != format {
        return Err(IoError::FormatMismatch.into());
    }
    // What was only guessed is said, so that a wrong guess is seen.
    if let Some(why) = env.registry.guess(&format, &prefix, len).filter(|_| named.is_none()) {
        let code = Code::new("read_as").map_err(|_| ImportError::Internal("metadata code"))?;
        report.metadata(code, &UntrustedText::new(&format!("read as {format}, because {why}")));
    }
    drop(prefix);

    // 5. Read, under the one budget.
    let inner = CancelRead { inner: &mut file.file, cancel: env.cancel };
    let src = HashingSource::new(BoundedSource::new(inner, budget))?;
    let known = |ending: &str| {
        env.registry
            .list(Direction::Import, OriginFilter::Any)
            .iter()
            .any(|d| d.extensions().iter().any(|e| e == ending))
    };
    let mut sink = StageSink {
        src,
        blobs: if params.dry_run { None } else { blobs },
        entities: Vec::new(),
        sizes: BTreeMap::new(),
        not_comparable: BTreeSet::new(),
        parts: BTreeSet::new(),
        asks: None,
        declared_unit: None,
        caller_unit: params.unit,
        role: role.clone(),
        flip,
        format_version: None,
        declared: BTreeMap::new(),
        refusal: None,
        cancel: env.cancel,
        hooks: env.hooks,
        cancelled: false,
        file_label: params.name.clone().unwrap_or_else(|| file_label(name.as_deref().unwrap_or_default(), known)),
        file_name_bytes: len64(name.as_ref().map_or(0, String::len)),
        file_bytes: len,
        named_unit: None,
    };
    // A panic is a defect of a reader. It fails this import, which has staged nothing yet, and
    // not the program that has the project open.
    let work = std::panic::AssertUnwindSafe(|| reader.read(&for_reader, &mut sink, &mut report));
    let r = std::panic::catch_unwind(work).unwrap_or(Err(IoError::ReaderCrashed));
    if sink.cancelled || is_set(env.cancel) {
        return Err(ImportError::Cancelled);
    }
    if let Some(error) = sink.refusal.take() {
        return Err(error);
    }
    match r {
        Ok(()) => {}
        Err(e @ (IoError::LimitExceeded { .. } | IoError::Io { .. })) => return Err(e.into()),
        Err(e) => return Err(ImportError::Reader(e)),
    }
    let StageSink {
        src,
        blobs,
        mut entities,
        sizes,
        not_comparable,
        mut parts,
        asks,
        declared_unit,
        format_version,
        declared,
        named_unit,
        ..
    } = sink;
    if let Some(name) = &params.name {
        call_it(name, &mut entities, &mut report)?;
    }
    match earlier {
        Some(earlier) => earlier.name(&mut entities),
        None => unique_names(&mut entities, env.tree.elements().map(|e| e.name().as_untrusted_str()))?,
    }
    let dry_run = params.dry_run;
    if let Some((code, why)) = asks.filter(|_| !dry_run) {
        return Err(ImportError::Diagnostic { code, at: None, details: vec![why] });
    }
    let mut blobs = blobs.filter(|_| !dry_run);
    let (digest, mut budget) = finished(env, src.finish())?;
    let mut kept_source = None;
    if params.keep_source {
        finished(env, budget.charge_alloc(MAX_PAYLOAD_BYTES, Position::byte(0)))?;
        let kept = keep(env, &mut file.file, &digest, blobs.as_mut().map(|b| &mut **b as &mut dyn BlobSink))?;
        parts.insert(kept);
        kept_source = Some(kept);
        let said = format!("the file itself, {} bytes, is kept in the project", digest.bytes());
        let code = Code::new(KEPT_SOURCE).map_err(|_| ImportError::Internal("code"))?;
        report.metadata(code, &UntrustedText::new(&said));
    }
    // The checked copy of the tree, before it is made.
    finished(env, budget.charge_alloc(tree_copy_cost(env.tree), Position::byte(digest.bytes())))?;

    // 6./7. Provenance, report, manifest, events, record.
    let unit =
        match (crate::prov::resolve_unit(declared_unit, params.unit, reader.override_unit(&for_reader)), &named_unit) {
            (Err(IoError::UnitConflict), _) => {
                let why = declared_unit.zip(params.unit).map(|(declared, given)| unit_differs(declared, given));
                let details = why.iter().map(|why| crate::ReportText::new(&UntrustedText::new(why))).collect();
                return Err(ImportError::Diagnostic { code: "unit_conflict", at: None, details });
            }
            (Err(IoError::UnitRequired), Some((said, unit))) if declared_unit.is_none() => {
                return Err(ImportError::UnitOnlyInText { said: said.clone(), unit: *unit })
            }
            (unit, _) => unit?,
        };
    let length = unit.unit();
    if let Some((said, named)) = named_unit.filter(|(_, named)| *named != length && declared_unit.is_none()) {
        let code = Code::new(UNIT_TEXT_DIFFERS).map_err(|_| ImportError::Internal("warning code"))?;
        let (read, named) = (length.symbol(), named.symbol());
        let said = format!(
            "the file says \"{said}\", and its numbers were read in {read}. If the file is right, undo \
                            this import and give the unit {named}"
        );
        report.warn(&code, None, &UntrustedText::new(&said));
    }
    doubt_sizes(&sizes, &entities, length, &mut report)?;
    let effective = EffectiveOptions::new(options.clone())?;
    let mut b = SourceProvenance::builder(
        digest,
        detection,
        auth.reader.clone().unwrap_or_else(|| reader.info().clone()),
        auth.commit,
        effective,
        unit,
    );
    if let Some(n) = &name {
        b.source_name(UntrustedText::new(n))?;
    }
    if let Some(v) = format_version {
        b.format_version(v);
    }
    for (k, v) in &declared {
        b.declare(k, v.clone())?;
    }
    let provenance = b.build();
    // The record holds the provenance in its journal (canonical, read-back) form, so a record
    // read from the journal compares equal.
    let provenance_value = fid_canon::parse_with_limits(&provenance.canonical_bytes()?, MAX_JSON_BYTES, MAX_JSON_DEPTH)
        .map_err(|_| ImportError::Internal("provenance does not read back"))?;
    let provenance_sha256 = provenance.digest()?;
    let places: BTreeSet<u64> = entities.iter().map(|e| e.index).collect();
    if places.len() != entities.len() {
        return Err(ImportError::Internal("two entities at one place of the file"));
    }
    let settings = settings_digest(&options, length)?;
    let settings = earlier.is_none().then_some(&settings);
    let ids = entity_ids(env, &digest.sha256(), &stage, entities.iter().map(|e| e.index), settings);
    let (ids, first) = ids.map_err(|e| match e {
        ImportError::AlreadyImported { id, name, .. } => {
            ImportError::AlreadyImported { id, name, keep: params.keep_source }
        }
        e => e,
    })?;
    if let Some(first) = first {
        let code = Code::new(IMPORTED_AGAIN).map_err(|_| ImportError::Internal("warning code"))?;
        let name: String = first.name().as_untrusted_str().chars().take(MAX_NAME_IN_TEXT).collect();
        let how = match settings_of(first) {
            Some(_) => "imported with another unit, role or option",
            None => "imported by an earlier version, which did not record the unit, the role and the options",
        };
        let said = format!(
            "this file is in the project already, as \"{name}\" (element {}), {how}. That one stays as it is, and \
             this is a second one. {REMOVE_FIRST}",
            first.id()
        );
        report.warn(&code, None, &UntrustedText::new(&said));
    }
    let report = report.finish_import(format.clone(), location.clone(), dry_run);
    let report_sha256 = report_digest(&report)?;
    let payloads: Vec<Digest> = entities.iter().map(|e| e.payload).collect();
    let manifest = blob_manifest(&payloads)?;
    if len64(manifest.len()) > MAX_PAYLOAD_BYTES {
        return Err(ImportError::Internal("blob manifest above one blob"));
    }
    let blob_manifest = match blobs {
        Some(b) => b.put(&manifest)?,
        None => sha256_of(&manifest),
    };
    let event = ImportEvent {
        command: command.clone(),
        principal: auth.record_as,
        source: location,
        format,
        format_named: params.format.is_some(),
        unit: params.unit,
        name: params.name.clone(),
        stage,
        options,
        provenance: provenance_value,
        provenance_sha256,
        report_sha256,
        entities: ids,
        blob_manifest,
        blob_count: len64(payloads.len()),
        kept_source,
    };
    // Every committed record must read back: check it now, on the bytes the journal keeps.
    let json = event.to_json()?;
    finished(env, budget.charge_alloc(len64(json.len()).saturating_mul(4), Position::byte(digest.bytes())))?;
    match ImportEvent::from_json(&json) {
        Ok(back) if back == event => {}
        _ => return Err(ImportError::Internal("the record does not read back")),
    }
    drop(json);
    let file = name.as_deref().filter(|_| earlier.is_none_or(|e| e.file));
    let meta = provenance_meta(provenance.evidence().as_str(), &provenance_sha256, settings, file);
    let mut events = entity_events(&env.tree.root(), &stage, &event.entities, &entities, &meta)?;
    drop(entities);
    events.push(event.tree_event());
    // The commit must succeed on the tree's rules: try it on a copy.
    env.tree.clone().apply_commit(&events).map_err(ImportError::Tree)?;
    if is_set(env.cancel) {
        return Err(ImportError::Cancelled);
    }
    Ok(PreparedImport {
        events: if dry_run { Vec::new() } else { events },
        out: ImportOutput { report, event },
        unit: length,
        sizes: sizes.into_iter().map(|(place, (unit, size))| (place, in_file_unit(unit, size, length))).collect(),
        not_comparable,
        parts: parts.into_iter().collect(),
        manifest,
        alloc_charged: budget.alloc_used(),
    })
}

/// Reads the file a second time, in pieces, into `blobs`, or only works out its address.
fn keep(
    env: &ImportEnv<'_>,
    file: &mut (impl Read + Seek),
    read: &crate::prov::SourceDigest,
    blobs: Option<&mut dyn BlobSink>,
) -> Result<Digest, ImportError> {
    let failed = |e: io::Error| match is_set(env.cancel) {
        true => ImportError::Cancelled,
        false => IoError::Io { kind: e.kind(), at: Position::byte(0) }.into(),
    };
    file.seek(SeekFrom::Start(0)).map_err(failed)?;
    // One byte more than was read shows that the file has grown; the rest of it is not wanted.
    let left = read.bytes().saturating_add(1);
    let inner = CancelRead { inner: file, cancel: env.cancel };
    let mut again = Again { inner, hash: Sha256::new(), bytes: 0, left };
    let address = match blobs {
        Some(blobs) => finished(env, blobs.put_from(&mut again))?,
        None => stream_address(&mut again).map_err(failed)?.ok_or(ImportError::Internal("address of the file"))?,
    };
    if again.bytes != read.bytes() || Digest::from_bytes(again.hash.finalize().into()) != read.sha256() {
        let why = crate::ReportText::new(&UntrustedText::new("the file has changed while it was imported"));
        return Err(ImportError::Diagnostic { code: "source_changed", at: None, details: vec![why] });
    }
    Ok(address)
}

/// A file that is read again, to see whether it is still the same.
struct Again<'s> {
    inner: CancelRead<'s>,
    hash: Sha256,
    bytes: u64,
    /// How much may still be read.
    left: u64,
}

impl Read for Again<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let most = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let n = self.inner.read(buf.get_mut(..most).unwrap_or_default())?;
        self.hash.update(buf.get(..n).unwrap_or_default());
        self.bytes = self.bytes.saturating_add(len64(n));
        self.left = self.left.saturating_sub(len64(n));
        Ok(n)
    }
}

/// The refusal of a replay whose file is not where the entry says, or is another one by now. That says nothing
/// against the entry, so it is no difference.
fn needs_the_file(env: &ImportEnv<'_>, event: &ImportEvent) -> Option<ImportError> {
    let CValue::Obj(provenance) = &event.provenance else { return None };
    let Some(CValue::Str(wanted)) = provenance.get("sha256") else { return None };
    let here = || -> Option<bool> {
        let mut file = env.roots.resolve_import(env.principal, &event.source.as_handle()?.to_string()).ok()?.file;
        let mut again = Again {
            inner: CancelRead { inner: &mut file, cancel: env.cancel },
            hash: Sha256::new(),
            bytes: 0,
            left: u64::MAX,
        };
        io::copy(&mut again, &mut io::sink()).ok()?;
        Some(Digest::from_bytes(again.hash.finalize().into()).as_str() == wanted)
    };
    if here() == Some(true) {
        return None;
    }
    let name = match provenance.get("source_name") {
        Some(CValue::Str(name)) => name.as_str(),
        _ => "of the import",
    };
    let why = format!("needs the file {name} with digest {wanted}, which is not here");
    let details = vec![crate::ReportText::new(&UntrustedText::new(&why))];
    Some(ImportError::Diagnostic { code: SOURCE_NOT_HERE, at: None, details })
}

/// The code of a replay that needs a file which is not here.
pub const SOURCE_NOT_HERE: &str = "source_not_here";

fn caller(env: &ImportEnv<'_>) -> Authority {
    Authority { record_as: env.principal, commit: env.principal_commit, replays: false, reader: None }
}

/// Phase one of the skeleton (see the module docs). Nothing in the project changes.
pub fn prepare_import<R: Reader + ?Sized>(
    env: &ImportEnv<'_>,
    command: &CommandId,
    reader: &R,
    params: &ImportParams,
    blobs: Option<&mut dyn BlobSink>,
) -> Result<PreparedImport, ImportError> {
    prepare_with(env, &caller(env), command, reader, params, blobs, None)
}

/// Exact-mode replay of a recorded import: the same command, reader, source and parameters
/// read again (with the recorded principal and commitment) give the same record and events.
///
/// **Trust:** `event` must come from the verified journal, never from a caller.
/// `env.tree` is the state before the recorded commit and `env.principal_commit` the
/// recorded entry header's commitment (the bus reads both from the journal). `IDENTICAL`
/// when the new record and events equal the recorded ones, `DIVERGENT` otherwise;
/// `NOT_REPLAYABLE` for another command or format, or a human's raw path.
///
/// An entry of an earlier version is replayed in the form that it has. When only the texts
/// of its report have changed since, it is `EQUIVALENT`.
///
/// The file is looked for where the entry has it. When it is not there, or is another one by now, the replay
/// fails [`SOURCE_NOT_HERE`] with its name and digest, and is never `DIVERGENT`.
pub fn replay_import<R: Reader + ?Sized>(
    env: &ImportEnv<'_>,
    command: &CommandId,
    reader: &R,
    event: &ImportEvent,
    recorded_events: &[TreeEvent],
) -> Result<ReplayOutcome, ImportError> {
    if event.command != *command || event.format != *reader.format() {
        return Ok(ReplayOutcome::NotReplayable);
    }
    let Some(handle) = event.source.as_handle() else { return Ok(ReplayOutcome::NotReplayable) };
    let mut params = ImportParams::new(&handle.to_string());
    params.format = if event.format_named { Some(event.format.clone()) } else { None };
    params.unit = event.unit;
    params.name = event.name.clone();
    params.stage = Some(event.stage.to_string());
    params.options = event.options.clone();
    params.keep_source = event.kept_source.is_some();
    let auth = Authority {
        record_as: event.principal,
        commit: env.principal_commit,
        replays: true,
        reader: earlier_reader(event, reader.info()),
    };
    let earlier = Earlier::of(recorded_events);
    let mut p = match prepare_with(env, &auth, command, reader, &params, None, earlier.as_ref()) {
        Ok(p) => p,
        Err(ImportError::Cancelled) => return Err(ImportError::Cancelled),
        Err(e) => return Err(needs_the_file(env, event).unwrap_or(e)),
    };
    if p.out.event == *event && p.events == recorded_events {
        return Ok(ReplayOutcome::Identical);
    }
    // An earlier version of the reader, or of this module, did not warn of all that this one warns of. Then
    // the report may have another digest, if everything that was read is the same to the bit. The same
    // version has to give the same report.
    if (auth.reader.is_some() || earlier.is_some()) && p.out.event.report_sha256 != event.report_sha256 {
        p.out.event.report_sha256 = event.report_sha256;
        if let (Some(last), true) = (p.events.last_mut(), p.out.event == *event) {
            *last = event.tree_event();
            if p.events == recorded_events {
                return Ok(ReplayOutcome::Equivalent);
            }
        }
    }
    match needs_the_file(env, event) {
        Some(refusal) => Err(refusal),
        None => Ok(ReplayOutcome::Divergent),
    }
}

/// The command ID `import.<format>@1` of a per-format command (`-` written as `_`); fails
/// `command_id_taken` for a reserved or registered name.
pub fn format_command_id(format: &FormatId, taken: &[&str]) -> Result<CommandId, ImportError> {
    let name = format!("import.{}", format.as_str().replace('-', "_"));
    let base = |s: &str| s.split('@').next().unwrap_or(s).to_string();
    if RESERVED_IMPORT_NAMES.contains(&name.as_str()) || taken.iter().any(|t| base(t) == name) {
        return Err(ImportError::CommandIdTaken);
    }
    CommandId::parse(&format!("{name}@1")).map_err(|_| ImportError::BadParams("format: no valid command ID"))
}

/// The command ID of `import.file@1`.
pub fn import_file_id() -> Result<CommandId, ImportError> {
    CommandId::parse(IMPORT_FILE).map_err(|_| ImportError::Internal("import.file@1 is not a command ID"))
}

/// An import command as the conformance kit and the bus adapter see it.
pub trait ImportRun {
    /// The command ID (also its record's event type).
    fn command_id(&self) -> Result<CommandId, ImportError>;
    /// Whether its params take `format` (`import.file@1`).
    fn takes_format(&self) -> bool;
    /// The format a per-format command reads (`None` for `import.file@1`).
    fn fixed_format(&self) -> Option<&FormatId>;
    /// Phase one ([`prepare_import`]).
    fn prepare(
        &self,
        env: &ImportEnv<'_>,
        params: &ImportParams,
        blobs: Option<&mut dyn BlobSink>,
    ) -> Result<PreparedImport, ImportError>;
    /// Exact-mode replay ([`replay_import`]).
    fn replay(
        &self,
        env: &ImportEnv<'_>,
        event: &ImportEvent,
        recorded_events: &[TreeEvent],
    ) -> Result<ReplayOutcome, ImportError>;
}

/// `import.file@1`: one skeleton, the reader picked by detection or by `format`.
#[derive(Default)]
pub struct ImportFile<'r> {
    readers: BTreeMap<FormatId, Box<dyn Reader + 'r>>,
}

impl fmt::Debug for ImportFile<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImportFile").field("formats", &self.readers.keys().collect::<Vec<_>>()).finish()
    }
}

impl<'r> ImportFile<'r> {
    pub fn new() -> Self {
        ImportFile::default()
    }

    /// Adds a reader; a second reader for the same format fails `format_duplicate`.
    pub fn add(&mut self, reader: Box<dyn Reader + 'r>) -> Result<(), ImportError> {
        let id = reader.format().clone();
        if self.readers.contains_key(&id) {
            return Err(IoError::FormatDuplicate.into());
        }
        self.readers.insert(id, reader);
        Ok(())
    }

    /// The reader for `params`: the named format's, or the one detection picks. The stage
    /// and the limit request are checked first, before the source is opened, and detection
    /// runs again inside the skeleton.
    fn reader_for(&self, env: &ImportEnv<'_>, params: &ImportParams) -> Result<&(dyn Reader + 'r), ImportError> {
        target_stage(env.tree, params.stage.as_deref())?;
        let budget = Budget::new(env.principal, &env.limits)?;
        let format = match &params.format {
            Some(f) => f.clone(),
            None => {
                confine(env.principal, &params.source)?;
                let mut f = env.roots.resolve_import(env.principal, &params.source)?;
                let len = f.file.metadata().map_err(|e| IoError::Io { kind: e.kind(), at: Position::byte(0) })?.len();
                if len > budget.limits().bytes() {
                    return Err(IoError::LimitExceeded {
                        limit: LimitKind::Bytes,
                        value: budget.limits().bytes(),
                        at: Position::byte(0),
                    }
                    .into());
                }
                let prefix = read_prefix((&mut f.file).take(DETECT_PREFIX_LEN as u64))
                    .map_err(|_| IoError::Io { kind: io::ErrorKind::Other, at: Position::byte(0) })?;
                let name = f.path.file_name().and_then(|n| n.to_str()).map(str::to_string);
                env.registry.detect(&prefix, len, name.as_deref(), None).map_err(detect_error)?
            }
        };
        self.readers.get(&format).map(|r| r.as_ref()).ok_or(ImportError::Io(IoError::FormatUnknown))
    }
}

impl ImportRun for ImportFile<'_> {
    fn command_id(&self) -> Result<CommandId, ImportError> {
        import_file_id()
    }

    fn takes_format(&self) -> bool {
        true
    }

    fn fixed_format(&self) -> Option<&FormatId> {
        None
    }

    fn prepare(
        &self,
        env: &ImportEnv<'_>,
        params: &ImportParams,
        blobs: Option<&mut dyn BlobSink>,
    ) -> Result<PreparedImport, ImportError> {
        let reader = self.reader_for(env, params)?;
        prepare_import(env, &import_file_id()?, reader, params, blobs)
    }

    fn replay(
        &self,
        env: &ImportEnv<'_>,
        event: &ImportEvent,
        recorded_events: &[TreeEvent],
    ) -> Result<ReplayOutcome, ImportError> {
        match self.readers.get(&event.format) {
            Some(r) => replay_import(env, &import_file_id()?, r.as_ref(), event, recorded_events),
            None => Ok(ReplayOutcome::NotReplayable),
        }
    }
}

/// `import.<format>@1`: the skeleton with one fixed reader.
#[derive(Debug)]
pub struct ImportCommand<R> {
    reader: R,
    id: CommandId,
}

impl<R: Reader> ImportCommand<R> {
    /// The command for `reader`, named by [`format_command_id`].
    pub fn new(reader: R, taken: &[&str]) -> Result<ImportCommand<R>, ImportError> {
        let id = format_command_id(reader.format(), taken)?;
        Ok(ImportCommand { reader, id })
    }

    pub fn id(&self) -> &CommandId {
        &self.id
    }

    pub fn reader(&self) -> &R {
        &self.reader
    }
}

impl<R: Reader> ImportRun for ImportCommand<R> {
    fn command_id(&self) -> Result<CommandId, ImportError> {
        Ok(self.id.clone())
    }

    fn takes_format(&self) -> bool {
        false
    }

    fn fixed_format(&self) -> Option<&FormatId> {
        Some(self.reader.format())
    }

    fn prepare(
        &self,
        env: &ImportEnv<'_>,
        params: &ImportParams,
        blobs: Option<&mut dyn BlobSink>,
    ) -> Result<PreparedImport, ImportError> {
        if params.format.as_ref().is_some_and(|f| f != self.reader.format()) {
            return Err(ImportError::BadParams("format is fixed by the command"));
        }
        prepare_import(env, &self.id, &self.reader, params, blobs)
    }

    fn replay(
        &self,
        env: &ImportEnv<'_>,
        event: &ImportEvent,
        recorded_events: &[TreeEvent],
    ) -> Result<ReplayOutcome, ImportError> {
        replay_import(env, &self.id, &self.reader, event, recorded_events)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_file_in_pieces_has_the_address_of_the_whole() {
        let blob = usize::try_from(MAX_PAYLOAD_BYTES).unwrap();
        for n in [0, 1, blob - 1, blob, blob + 1, 2 * blob] {
            let bytes: Vec<u8> = (0..n).map(|i| (i % 253) as u8).collect();
            assert_eq!(stream_address(&mut &*bytes).unwrap(), content_address(&bytes), "{n}");
        }
    }

    #[test]
    fn a_file_that_grows_is_not_followed() {
        let mut endless = io::repeat(7);
        let inner = CancelRead { inner: &mut endless, cancel: None };
        let mut again = Again { inner, hash: Sha256::new(), bytes: 0, left: 100_001 };
        assert_eq!(io::copy(&mut again, &mut io::sink()).unwrap(), 100_001);
        assert_eq!(again.bytes, 100_001);
    }

    #[test]
    fn the_name_of_a_file_is_an_element_name() {
        let file_label = |name: &str| file_label(name, |ending| ["stl", "ply"].contains(&ending));
        assert_eq!(file_label("part 1.stl"), "part 1");
        assert_eq!(file_label("Gehäuse.PLY"), "Gehäuse");
        // Only the ending of a format goes, and only one.
        assert_eq!(file_label("part.v2.stl"), "part.v2");
        assert_eq!(file_label("part.v2"), "part.v2");
        assert_eq!(file_label(".stl"), ".stl");
        assert_eq!(file_label(" .stl"), "");
        // A control character, a direction override, and an accent that is not composed.
        assert_eq!(file_label("a\u{7}b\u{202e}c.stl"), "abc");
        assert_eq!(file_label("Geha\u{308}use.stl"), "Gehäuse");
        assert_eq!(file_label("a\u{200d}\u{308}.stl"), "ä");
        let long = file_label(&"x".repeat(5000));
        assert_eq!(long.len(), MAX_LABEL_CHARS);
        assert!(ElementName::new(&format!("{long} {MAX_IMPORT_ENTITIES}")).is_ok());
        assert_eq!(file_label(""), "");
    }

    #[test]
    fn new_geometry_has_a_name_of_its_own() {
        let names = |project: &[&str], file: &[(&str, &str)]| -> Vec<String> {
            let mut entities: Vec<StagedEntity> = file
                .iter()
                .filter_map(|(type_id, name)| {
                    Some(StagedEntity {
                        type_id: (*type_id).to_string(),
                        // A name that begins with `=` is that of the file.
                        name: ElementName::new(name.trim_start_matches('=')).ok()?,
                        payload: sha256_of(b"x"),
                        index: 0,
                        unnamed: name.starts_with('='),
                    })
                })
                .collect();
            assert_eq!(unique_names(&mut entities, project.iter().copied()), Ok(()));
            entities.iter().map(|e| e.name.as_untrusted_str().to_string()).collect()
        };
        let mesh = |name| ("geo.mesh", name);
        assert_eq!(names(&[], &[mesh("=a.stl")]), ["a.stl"]);
        assert_eq!(names(&["a.stl"], &[mesh("=a.stl")]), ["a.stl 2"]);
        assert_eq!(names(&["a.stl", "a.stl 2"], &[mesh("=a.stl")]), ["a.stl 3"]);
        assert_eq!(names(&[], &[mesh("=b"), mesh("=b")]), ["b 1", "b 2"]);
        assert_eq!(names(&["b 1", "b 2"], &[mesh("=b"), mesh("=b")]), ["b 3", "b 4"]);
        assert_eq!(names(&["Lid"], &[mesh("Lid"), mesh("Lid"), mesh("Lid 2")]), ["Lid 3", "Lid 4", "Lid 2"]);
        // A long name keeps room for its number.
        let long = "x".repeat(MAX_NAME_CHARS);
        assert_eq!(names(&[&long], &[mesh(&long)]), [format!("{} 2", "x".repeat(MAX_LABEL_CHARS))]);
        // A measured value is called what its document calls it.
        assert_eq!(names(&["Dia 1"], &[("qif.entity", "Dia 1"), ("qif.entity", "Dia 1")]), ["Dia 1", "Dia 1"]);
    }

    #[test]
    fn staged_entity_cost_covers_its_size() {
        let size = std::mem::size_of::<StagedEntity>() as u64;
        // The struct, plus Vec growth (at most doubling: one more struct's worth).
        assert!(STAGED_ENTITY_COST >= 2 * size, "{} < 2 * {size}", STAGED_ENTITY_COST);
        // The commit cost holds at least two events and the two element copies.
        let event = std::mem::size_of::<TreeEvent>() as u64;
        assert!(COMMIT_ENTITY_COST >= 4 * event, "{} < 4 * {event}", COMMIT_ENTITY_COST);
    }

    #[test]
    fn the_manifest_of_the_entity_cap_is_one_blob() {
        let d = sha256_of(b"x");
        let n = usize::try_from(MAX_IMPORT_ENTITIES).unwrap_or(usize::MAX);
        let manifest = blob_manifest(&vec![d; n]).unwrap_or_default();
        assert!(!manifest.is_empty());
        assert!(len64(manifest.len()) <= MAX_PAYLOAD_BYTES, "{}", manifest.len());
    }

    #[test]
    fn hooks_are_off_by_default() {
        let h = Hooks::default();
        assert!(!h.fail_at(u64::MAX) && !h.cancel_after(u64::MAX));
    }
}
