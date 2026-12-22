//! Frozen releases: a named list of data sets with their digests, and one digest over it
//! (spec node `UNC.RDL.FREEZE.SET`; the format is pinned in that node's Design).
//!
//! [`RdlRelease::freeze`] makes a release from a selection and a store, [`RdlRelease::from_json`]
//! reads one and accepts only the exact bytes that freezing writes. [`RdlRelease::open_record`]
//! and [`check_input`] tie the files of a release to its digests. Nothing here reads or writes a
//! file, and nothing here decides who may freeze: that is `UNC.RDL.FREEZE.CMD`.

use crate::command::RdlStore;
use crate::error::RdlError;
use crate::record::{obj, parse_id, BlobRef, CrossOutcome, RdlDataset, Tier};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Format tag of a release file.
pub const RELEASE_SCHEMA: &str = "rdl-release/v1";
/// What every release name starts with; a semantic version follows.
pub const RELEASE_NAME_PREFIX: &str = "rdl-release-";
/// Longest release name, in bytes.
pub const MAX_RELEASE_NAME: usize = 64;
/// Most lines of a selection, and most members of a release.
pub const MAX_SELECTION_LINES: usize = 100_000;
/// Largest selection file, in bytes: [`MAX_SELECTION_LINES`] of the longest IDs fit.
pub const MAX_SELECTION_BYTES: usize = 24 * 1024 * 1024;
/// Largest release file, in bytes: [`MAX_SELECTION_LINES`] of the longest members fit.
pub const MAX_RELEASE_BYTES: usize = 32 * 1024 * 1024;
const MAX_RELEASE_DEPTH: usize = 4;

/// Every way a release is refused. IDs in it match the ID grammar, so they are printable ASCII.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseError {
    /// The name is not `rdl-release-` and a semantic version.
    InvalidName,
    /// The selection has too many lines or bytes.
    SelectionTooLarge,
    /// A line of the selection is not a dataset ID. Lines count from 1; 0 if there is none.
    SelectionInvalid { line: usize },
    /// The selection names no data set.
    SelectionEmpty,
    /// The store has no data set with this ID.
    DatasetNotFound { id: String },
    /// A generated record that no other oracle has checked, or that one disagrees with.
    CrossCheckOpen { id: String },
    /// Tier B records are blind and never part of a release.
    BlindNotAllowed { id: String },
    /// The file is not a release as [`RdlRelease::canonical_bytes`] writes it.
    ReleaseInvalid { reason: &'static str },
    /// The release has no member with this ID.
    NotAMember { id: String },
    /// The frozen bytes of a member are not a valid record.
    RecordInvalid { id: String, error: RdlError },
    /// The record is not the one that was frozen.
    RecordMismatch { id: String },
    /// The bytes are not those that the record names.
    InputMismatch { role: String },
    /// Canonical encoding failed on a value this crate built.
    Internal,
}

impl ReleaseError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            ReleaseError::InvalidName => "invalid_name",
            ReleaseError::SelectionTooLarge => "selection_too_large",
            ReleaseError::SelectionInvalid { .. } => "selection_invalid",
            ReleaseError::SelectionEmpty => "selection_empty",
            ReleaseError::DatasetNotFound { .. } => "dataset_not_found",
            ReleaseError::CrossCheckOpen { .. } => "cross_check_open",
            ReleaseError::BlindNotAllowed { .. } => "blind_not_allowed",
            ReleaseError::ReleaseInvalid { .. } => "release_invalid",
            ReleaseError::NotAMember { .. } => "not_a_member",
            ReleaseError::RecordInvalid { .. } => "record_invalid",
            ReleaseError::RecordMismatch { .. } => "record_mismatch",
            ReleaseError::InputMismatch { .. } => "input_mismatch",
            ReleaseError::Internal => "internal_error",
        }
    }
}

impl fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.code())?;
        match self {
            ReleaseError::InvalidName => f.write_str("not rdl-release-<major>.<minor>.<patch>"),
            ReleaseError::SelectionTooLarge => {
                write!(f, "more than {MAX_SELECTION_LINES} lines or {MAX_SELECTION_BYTES} bytes")
            }
            ReleaseError::SelectionInvalid { line: 0 } => f.write_str("not text, or not a dataset ID"),
            ReleaseError::SelectionInvalid { line } => write!(f, "line {line} is not a dataset ID"),
            ReleaseError::SelectionEmpty => f.write_str("no dataset ID"),
            ReleaseError::DatasetNotFound { id } => write!(f, "no data set {id}"),
            ReleaseError::CrossCheckOpen { id } => write!(f, "no oracle agrees with {id}, or one disagrees"),
            ReleaseError::BlindNotAllowed { id } => write!(f, "{id} is blind"),
            ReleaseError::ReleaseInvalid { reason } => f.write_str(reason),
            ReleaseError::NotAMember { id } => write!(f, "{id} is not part of the release"),
            ReleaseError::RecordInvalid { id, error } => write!(f, "{id}: {error}"),
            ReleaseError::RecordMismatch { id } => write!(f, "{id} is not the record that was frozen"),
            ReleaseError::InputMismatch { role } => write!(f, "{role}: not the bytes that the record names"),
            ReleaseError::Internal => f.write_str("canonical encoding"),
        }
    }
}

impl std::error::Error for ReleaseError {}

/// A number of a semantic version: decimal digits without a leading zero.
fn number_ok(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'))
}

/// Whether `s` is a release name: `rdl-release-<major>.<minor>.<patch>`, with an optional
/// pre-release part after a hyphen. Build metadata (`+…`) is refused, because two versions that
/// differ only in it have the same precedence.
pub fn release_name_ok(s: &str) -> bool {
    let Some(version) = s.strip_prefix(RELEASE_NAME_PREFIX) else { return false };
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    // An empty part is refused as a number without digits.
    let part_ok = |p: &str| {
        p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && (number_ok(p) || !p.bytes().all(|b| b.is_ascii_digit()))
    };
    s.len() <= MAX_RELEASE_NAME
        && core.split('.').count() == 3
        && core.split('.').all(number_ok)
        && pre.map_or(true, |p| p.split('.').all(part_ok))
}

/// The dataset IDs of a selection file: one per line, sorted and without repeats. Empty lines
/// are skipped and lines may end in CR LF; anything else that is not an ID is refused.
pub fn parse_selection(bytes: &[u8]) -> Result<Vec<String>, ReleaseError> {
    if bytes.len() > MAX_SELECTION_BYTES {
        return Err(ReleaseError::SelectionTooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ReleaseError::SelectionInvalid { line: 0 })?;
    let mut ids = BTreeSet::new();
    for (i, line) in text.lines().enumerate() {
        if i >= MAX_SELECTION_LINES {
            return Err(ReleaseError::SelectionTooLarge);
        }
        if line.is_empty() {
            continue;
        }
        if parse_id(line).is_none() {
            return Err(ReleaseError::SelectionInvalid { line: i + 1 });
        }
        ids.insert(line.to_string());
    }
    Ok(ids.into_iter().collect())
}

/// A frozen release. Its fields are private, so there is none whose members are unsorted, blind
/// or not covered by its digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RdlRelease {
    name: String,
    members: BTreeMap<String, Digest>,
    suite_digest: Digest,
}

fn canonical(v: &CValue) -> Result<Vec<u8>, ReleaseError> {
    to_canonical_bytes(v).map_err(|_| ReleaseError::Internal)
}

fn sha256(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

/// Whether the cross-checks of a record allow to freeze it: none may disagree, and a generated
/// record needs one that agrees and is not by the generator itself (`UNC.RDL.GEN.XCHECK`).
fn checked(record: &RdlDataset) -> bool {
    let checks = record.cross_check();
    let other = |oracle: &str| record.generator().is_some_and(|g| g.id != oracle);
    checks.iter().all(|c| c.outcome == CrossOutcome::Agree)
        && (record.tier() != Tier::G || checks.iter().any(|c| other(&c.oracle)))
}

fn members_value(members: &BTreeMap<String, Digest>) -> CValue {
    CValue::Arr(
        members
            .iter()
            .map(|(id, digest)| {
                obj([("digest", CValue::Str(digest.as_str().to_string())), ("id", CValue::Str(id.clone()))])
            })
            .collect(),
    )
}

impl RdlRelease {
    /// The release of data sets that were checked already.
    pub(crate) fn new(name: &str, members: BTreeMap<String, Digest>) -> Result<RdlRelease, ReleaseError> {
        let covered = obj([
            ("members", members_value(&members)),
            ("name", CValue::Str(name.to_string())),
            ("schema", CValue::Str(RELEASE_SCHEMA.to_string())),
        ]);
        Ok(RdlRelease { name: name.to_string(), suite_digest: sha256(&canonical(&covered)?), members })
    }

    /// Freezes the data sets `ids` of `store` under `name`. Order and repeats of `ids` do not
    /// matter. The error names the first ID in byte order that cannot be frozen.
    pub fn freeze<'a>(
        name: &str,
        ids: impl IntoIterator<Item = &'a str>,
        store: &RdlStore,
    ) -> Result<RdlRelease, ReleaseError> {
        if !release_name_ok(name) {
            return Err(ReleaseError::InvalidName);
        }
        let ids: BTreeSet<&str> = ids.into_iter().collect();
        if ids.is_empty() {
            return Err(ReleaseError::SelectionEmpty);
        }
        if ids.len() > MAX_SELECTION_LINES {
            return Err(ReleaseError::SelectionTooLarge);
        }
        let mut members = BTreeMap::new();
        for id in ids {
            match parse_id(id) {
                None => return Err(ReleaseError::SelectionInvalid { line: 0 }),
                Some((Tier::B, _)) => return Err(ReleaseError::BlindNotAllowed { id: id.to_string() }),
                Some(_) => {}
            }
            let record = store.get(id).ok_or_else(|| ReleaseError::DatasetNotFound { id: id.to_string() })?;
            if !checked(record) {
                return Err(ReleaseError::CrossCheckOpen { id: id.to_string() });
            }
            members.insert(id.to_string(), record.digest());
        }
        RdlRelease::new(name, members)
    }

    /// Reads a release file. Only the canonical bytes of a valid release are accepted, and the
    /// digest in the file has to be that of its members and name.
    pub fn from_json(bytes: &[u8]) -> Result<RdlRelease, ReleaseError> {
        let bad = |reason| ReleaseError::ReleaseInvalid { reason };
        let value = parse_with_limits(bytes, MAX_RELEASE_BYTES, MAX_RELEASE_DEPTH)
            .map_err(|_| bad("not JSON within the limits of size and depth"))?;
        let CValue::Obj(o) = &value else { return Err(bad("not an object")) };
        let text = |key: &str| match o.get(key) {
            Some(CValue::Str(s)) => Ok(s.as_str()),
            _ => Err(bad("schema, name and suite_digest have to be strings")),
        };
        if text("schema")? != RELEASE_SCHEMA {
            return Err(bad("not rdl-release/v1"));
        }
        let name = text("name")?;
        if !release_name_ok(name) {
            return Err(ReleaseError::InvalidName);
        }
        let Some(CValue::Arr(items)) = o.get("members") else { return Err(bad("members has to be an array")) };
        if items.is_empty() || items.len() > MAX_SELECTION_LINES {
            return Err(bad("no members or too many"));
        }
        let mut members = BTreeMap::new();
        for item in items {
            let CValue::Obj(m) = item else { return Err(bad("a member is not an object")) };
            let (Some(CValue::Str(id)), Some(CValue::Str(digest))) = (m.get("id"), m.get("digest")) else {
                return Err(bad("a member has no id or no digest"));
            };
            match parse_id(id) {
                None => return Err(bad("a member's id is not a dataset ID")),
                Some((Tier::B, _)) => return Err(ReleaseError::BlindNotAllowed { id: id.clone() }),
                Some(_) => {}
            }
            let digest = Digest::parse(digest).map_err(|_| bad("a member's digest is malformed"))?;
            members.insert(id.clone(), digest);
        }
        let release = RdlRelease::new(name, members)?;
        if text("suite_digest")? != release.suite_digest.as_str() {
            return Err(bad("suite_digest is not that of the members and the name"));
        }
        // Order, repeated or unknown keys and white space: all that a digest does not see.
        if release.canonical_bytes()? != bytes {
            return Err(bad("not the canonical form"));
        }
        Ok(release)
    }

    /// The release file: RFC 8785 JSON of `{members, name, schema, suite_digest}`.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, ReleaseError> {
        canonical(&self.to_value())
    }

    /// The release file as a value.
    pub fn to_value(&self) -> CValue {
        obj([
            ("members", members_value(&self.members)),
            ("name", CValue::Str(self.name.clone())),
            ("schema", CValue::Str(RELEASE_SCHEMA.to_string())),
            ("suite_digest", CValue::Str(self.suite_digest.as_str().to_string())),
        ])
    }

    /// The name, `rdl-release-<version>`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the version in the name has a pre-release part, such as `-candidate.1`.
    /// [`release_name_ok`] allows a `-` nowhere else in it.
    pub fn is_pre_release(&self) -> bool {
        self.name.trim_start_matches(RELEASE_NAME_PREFIX).contains('-')
    }

    /// ID and digest of every data set, ascending by ID.
    pub fn members(&self) -> impl ExactSizeIterator<Item = (&str, &Digest)> {
        self.members.iter().map(|(id, digest)| (id.as_str(), digest))
    }

    /// SHA-256 over the canonical JSON of `{members, name, schema}`: what the kernel manifest records.
    pub fn suite_digest(&self) -> &Digest {
        &self.suite_digest
    }

    /// SHA-256 over the canonical JSON of the members alone. Releases with different names and
    /// the same data sets have the same one.
    pub fn members_digest(&self) -> Result<Digest, ReleaseError> {
        Ok(sha256(&canonical(&members_value(&self.members))?))
    }

    /// The record of the member `id` from `bytes`, which have to be the canonical bytes that were
    /// frozen. A release file can be written by hand, so the rules of [`RdlRelease::freeze`] are
    /// checked again: the record has the ID of the member, so it is not blind, and its
    /// cross-checks are done.
    pub fn open_record(&self, id: &str, bytes: &[u8]) -> Result<RdlDataset, ReleaseError> {
        if parse_id(id).is_none() {
            return Err(ReleaseError::SelectionInvalid { line: 0 });
        }
        let frozen = self.members.get(id).ok_or_else(|| ReleaseError::NotAMember { id: id.to_string() })?;
        if sha256(bytes) != *frozen {
            return Err(ReleaseError::RecordMismatch { id: id.to_string() });
        }
        let record =
            RdlDataset::from_json(bytes).map_err(|error| ReleaseError::RecordInvalid { id: id.to_string(), error })?;
        // The digest of a record is that of its canonical bytes.
        if record.id() != id || record.digest() != *frozen {
            return Err(ReleaseError::RecordMismatch { id: id.to_string() });
        }
        if !checked(&record) {
            return Err(ReleaseError::CrossCheckOpen { id: id.to_string() });
        }
        Ok(record)
    }
}

/// Checks that `bytes` are the input that a record names.
pub fn check_input(input: &BlobRef, bytes: &[u8]) -> Result<(), ReleaseError> {
    if sha256(bytes) == input.digest {
        Ok(())
    } else {
        Err(ReleaseError::InputMismatch { role: input.role.clone() })
    }
}

/// Path of the release file in a release directory.
pub const RELEASE_FILE: &str = "release.json";

fn hex_of(digest: &Digest) -> &str {
    digest.as_str().trim_start_matches("sha256:")
}

/// Path of a record in a release directory: `records/<64 hexadecimal digits>.json`.
pub fn record_path(digest: &Digest) -> String {
    format!("records/{}.json", hex_of(digest))
}

/// Path of an input in a release directory: `inputs/<64 hexadecimal digits>`.
pub fn input_path(digest: &Digest) -> String {
    format!("inputs/{}", hex_of(digest))
}
