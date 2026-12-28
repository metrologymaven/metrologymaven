//! `manifest.json`, `statement.json` and member digests (REQ-TRUST.PKG.MANIFEST-001 to -004, -008).
//!
//! Wire form of the manifest (keys in RFC 8785 order when written):
//!
//! ```text
//! { "created_by": "...", "evidence_tier": "results" | "features" | "points",
//!   "format": FORMAT_NAME, "format_version": "1.0.0",
//!   "kernel_manifest_digest": "sha256:<hex>",
//!   "members": [ { "length": "<decimal>", "media_type": "type/subtype",
//!                  "path": "<PkgPath>", "sha256": "<64 lowercase hex>" }, ... ],
//!   "profile_digest": "sha256:<hex>" }
//! ```
//!
//! The statement is an in-toto Statement v1: `_type` [`STATEMENT_TYPE`], `subject` (each a
//! `name` and a `digest` object holding only `sha256`), `predicateType` [`PREDICATE_TYPE`]
//! and `predicate` [`PackagePredicate`].

use crate::casefold::casefold;
use crate::error::PkgError;
use crate::path::PkgPath;
use crate::version::{check_compatible, SemVer};
use fid_canon::CValue;
use fid_types::Digest;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read};

/// The fixed package format name carried in every manifest's `format`.
pub const FORMAT_NAME: &str = "metrologymaven-result-package";
/// The in-toto Statement v1 type URI.
pub const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";
/// The predicate type of `statement.json`. A placeholder until the public URI is registered
/// (spec open question, D-002); this is the only place it is spelled.
pub const PREDICATE_TYPE: &str = "https://metrologymaven.io/result-package/predicate/v1";
/// Path of the manifest member (first in the container).
pub const MANIFEST_PATH: &str = "manifest.json";
/// Path of the statement member (last in the container, before any signatures).
pub const STATEMENT_PATH: &str = "statement.json";
/// Folder of DSSE envelopes, added after export and never listed in the manifest.
pub const SIGNATURES_DIR: &str = "signatures";
/// Media type of `manifest.json` and `statement.json`.
pub const JSON_MEDIA_TYPE: &str = "application/json";
/// The reserved top-level folders a manifest member may live in, sorted.
pub const MEMBER_DIRS: [&str; 6] = ["interp", "journal", "kernel", "points", "profile", "results"];

const MAX_MEDIA_TYPE_BYTES: usize = 255;

/// How much evidence a package carries (matches `evaluation_basis`, TRUST.PKG.CONTENT).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EvidenceTier {
    Results,
    Features,
    Points,
}

impl EvidenceTier {
    /// Wire string.
    pub fn as_str(&self) -> &'static str {
        match self {
            EvidenceTier::Results => "results",
            EvidenceTier::Features => "features",
            EvidenceTier::Points => "points",
        }
    }

    /// Parses the wire string; anything else is [`PkgError::SchemaInvalid`].
    pub fn parse(s: &str) -> Result<EvidenceTier, PkgError> {
        match s {
            "results" => Ok(EvidenceTier::Results),
            "features" => Ok(EvidenceTier::Features),
            "points" => Ok(EvidenceTier::Points),
            _ => Err(PkgError::schema(format!("evidence_tier: unknown tier {s:?}"))),
        }
    }
}

/// One manifest entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub path: PkgPath,
    pub media_type: String,
    pub length: u64,
    pub sha256: Digest,
}

/// The package manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub format: String,
    pub format_version: SemVer,
    pub created_by: String,
    pub evidence_tier: EvidenceTier,
    pub profile_digest: Digest,
    pub kernel_manifest_digest: Digest,
    /// Sorted by the UTF-8 bytes of the path, unique.
    pub members: Vec<Member>,
}

// ------------------------------------------------------------------ digests

/// SHA-256 of a byte slice.
pub fn hash_bytes(bytes: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0)
}

/// Streaming SHA-256 of everything `reader` yields, with the byte count. A read error is
/// [`PkgError::Io`].
pub fn hash_reader<R: Read>(reader: &mut R) -> Result<(u64, Digest), PkgError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(PkgError::Io(e.to_string())),
        };
        let chunk = buf.get(..n).ok_or_else(|| PkgError::Io("reader returned more bytes than asked".into()))?;
        hasher.update(chunk);
        total = total.saturating_add(n as u64);
    }
    Ok((total, Digest::from_bytes(hasher.finalize().into())))
}

// ------------------------------------------------------------------ rules

/// Layout rule for a manifest member: it lives inside one of [`MEMBER_DIRS`] (so it is never
/// `manifest.json`, `statement.json` or under `signatures/`). Otherwise [`PkgError::BadPath`].
pub fn check_member_path(path: &PkgPath) -> Result<(), PkgError> {
    let top = path.top_level();
    if top.len() == path.as_str().len() {
        return Err(PkgError::bad_path(path.as_str(), "not_in_member_folder"));
    }
    if !MEMBER_DIRS.contains(&top) {
        return Err(PkgError::bad_path(path.as_str(), "not_in_member_folder"));
    }
    Ok(())
}

/// A media type is `type/subtype` in lowercase ASCII, without parameters, at most 255 bytes.
/// Otherwise [`PkgError::SchemaInvalid`].
pub fn check_media_type(s: &str) -> Result<(), PkgError> {
    fn token(t: &str) -> bool {
        let mut bytes = t.bytes();
        let first_ok = matches!(bytes.next(), Some(b'a'..=b'z' | b'0'..=b'9'));
        first_ok && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"!#$&^_.+-".contains(&b))
    }
    let ok = s.len() <= MAX_MEDIA_TYPE_BYTES
        && match s.split_once('/') {
            Some((t, sub)) => token(t) && token(sub),
            None => false,
        };
    if ok {
        Ok(())
    } else {
        Err(PkgError::schema(format!("media_type: not a lowercase type/subtype: {s:?}")))
    }
}

/// Returns `true` iff `bp < ap ++ [b'/']` in lexicographical byte order, without allocation.
#[inline]
fn lt_slash_prefix(bp: &[u8], ap: &[u8]) -> bool {
    match bp.get(..ap.len()) {
        Some(head) => match head.cmp(ap) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Greater => false,
            std::cmp::Ordering::Equal => bp.get(ap.len()).is_none_or(|&c| c < b'/'),
        },
        None => bp < ap,
    }
}

/// Finds the first element in a strictly ascending lowercase-ASCII slice whose path is also a
/// folder (`"<path>/"`) of a later element, in `O(N)` typical / `O(N log N)` worst-case time
/// and zero heap allocations.
pub(crate) fn first_ascii_folder_conflict<T>(items: &[T], path_bytes: impl Fn(&T) -> &[u8]) -> Option<&T> {
    for (i, a) in items.iter().enumerate() {
        let ap = path_bytes(a);
        let tail = items.get(i + 1..).unwrap_or_default();
        let Some(first) = tail.first() else {
            continue;
        };
        let fp = path_bytes(first);
        if !fp.starts_with(ap) {
            continue;
        }
        match fp.get(ap.len()) {
            Some(&b'/') => return Some(a),
            Some(&c) if c > b'/' => continue,
            _ => {}
        }
        // `fp` starts with `ap` and its next byte is `< b'/'` (e.g. `'-'`, `'.'`); binary-search
        // the remainder of `tail` for the first entry `>= ap ++ "/"` without allocating.
        let rest = tail.get(1..).unwrap_or_default();
        let pos = rest.partition_point(|b| lt_slash_prefix(path_bytes(b), ap));
        if let Some(cand) = rest.get(pos) {
            let cp = path_bytes(cand);
            if cp.starts_with(ap) && cp.get(ap.len()) == Some(&b'/') {
                return Some(a);
            }
        }
    }
    None
}

/// Order and uniqueness of manifest members: strictly increasing by path bytes
/// ([`PkgError::DuplicatePath`] for a repeat, [`PkgError::SchemaInvalid`] for disorder), and
/// no two member paths collide on a case-insensitive file system: paths that differ only by
/// case, or a path that is a folder of another up to case, are [`PkgError::DuplicatePath`].
///
/// Case folding is full Unicode case folding (CaseFolding.txt statuses C and F) from a pinned
/// table, applied to the whole path, so final and medial sigma, long s and `s`, and sharp s
/// and `ss` collide.
pub fn check_members(members: &[Member]) -> Result<(), PkgError> {
    let mut all_ascii_lower = true;
    for pair in members.windows(2) {
        if let [a, b] = pair {
            if a.path == b.path {
                return Err(PkgError::duplicate(a.path.as_str()));
            }
            if a.path > b.path {
                return Err(PkgError::schema(format!("members: not sorted at {:?}", b.path.as_str())));
            }
        }
    }
    for m in members {
        if m.path.as_str().bytes().any(|b| b >= 0x80 || b.is_ascii_uppercase()) {
            all_ascii_lower = false;
            break;
        }
    }
    if all_ascii_lower {
        // Sorted lowercase ASCII paths are already in exact casefold order; check folder prefix
        // collisions without allocating a BTreeMap or folded strings.
        if let Some(a) = first_ascii_folder_conflict(members, |m| m.path.as_str().as_bytes()) {
            return Err(PkgError::duplicate(a.path.as_str()));
        }
        return Ok(());
    }
    let mut folded: BTreeMap<String, &str> = BTreeMap::new();
    for m in members {
        let p = m.path.as_str();
        if let Some(earlier) = folded.insert(casefold(p), p) {
            return Err(PkgError::duplicate(earlier));
        }
    }
    // One range query per key: the first key after `<key>/` shows whether `key` is a folder
    // of another path.
    let mut below = String::new();
    for (f, p) in &folded {
        below.clear();
        below.reserve(f.len() + 1);
        below.push_str(f);
        below.push('/');
        if folded
            .range::<str, _>((std::ops::Bound::Included(below.as_str()), std::ops::Bound::Unbounded))
            .next()
            .is_some_and(|(k, _)| k.starts_with(below.as_str()))
        {
            return Err(PkgError::duplicate(p));
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ manifest

fn s(v: &str) -> CValue {
    CValue::Str(v.to_string())
}

fn obj(entries: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

/// Appends an RFC 8785 §3.2.2.2 canonical JSON string literal directly to `out`.
fn push_json_str(out: &mut Vec<u8>, s: &str) {
    out.push(b'"');
    let bytes = s.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b < 0x20 || b == b'"' || b == b'\\' {
            if start < i {
                out.extend_from_slice(&bytes[start..i]);
            }
            match b {
                b'"' => out.extend_from_slice(b"\\\""),
                b'\\' => out.extend_from_slice(b"\\\\"),
                0x08 => out.extend_from_slice(b"\\b"),
                0x09 => out.extend_from_slice(b"\\t"),
                0x0A => out.extend_from_slice(b"\\n"),
                0x0C => out.extend_from_slice(b"\\f"),
                0x0D => out.extend_from_slice(b"\\r"),
                c => {
                    out.extend_from_slice(&[
                        b'\\',
                        b'u',
                        b'0',
                        b'0',
                        HEX_LOWER[(c >> 4) as usize],
                        HEX_LOWER[(c & 0xF) as usize],
                    ]);
                }
            }
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.extend_from_slice(&bytes[start..]);
    }
    out.push(b'"');
}

/// Appends decimal ASCII digits of `v` without allocation.
fn push_u64_decimal(out: &mut Vec<u8>, mut v: u64) {
    let mut buf = [0u8; 20];
    let mut pos = 20usize;
    loop {
        pos -= 1;
        buf[pos] = b'0' + ((v % 10) as u8);
        v /= 10;
        if v == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[pos..]);
}

/// Appends `"MAJOR.MINOR.PATCH"` (without surrounding quotes).
fn push_semver(out: &mut Vec<u8>, v: SemVer) {
    push_u64_decimal(out, v.major);
    out.push(b'.');
    push_u64_decimal(out, v.minor);
    out.push(b'.');
    push_u64_decimal(out, v.patch);
}

impl Manifest {
    /// Checks every rule a written manifest must meet: format name, a supported major
    /// version, a non-empty `created_by`, member layout, media types, order and uniqueness.
    pub fn validate(&self) -> Result<(), PkgError> {
        if self.format != FORMAT_NAME {
            return Err(PkgError::schema(format!("format: expected {FORMAT_NAME:?}, got {:?}", self.format)));
        }
        check_compatible(&self.format_version)?;
        if self.created_by.is_empty() {
            return Err(PkgError::schema("created_by: empty"));
        }
        for m in &self.members {
            check_member_path(&m.path)?;
            check_media_type(&m.media_type)?;
        }
        check_members(&self.members)
    }

    /// The JSON value of the manifest.
    pub fn to_value(&self) -> CValue {
        let members = self
            .members
            .iter()
            .map(|m| {
                obj(vec![
                    ("path", s(m.path.as_str())),
                    ("media_type", s(&m.media_type)),
                    ("length", CValue::U64(m.length)),
                    ("sha256", s(m.sha256.hex())),
                ])
            })
            .collect();
        obj(vec![
            ("format", s(&self.format)),
            ("format_version", s(&self.format_version.to_string())),
            ("created_by", s(&self.created_by)),
            ("evidence_tier", s(self.evidence_tier.as_str())),
            ("profile_digest", s(self.profile_digest.as_str())),
            ("kernel_manifest_digest", s(self.kernel_manifest_digest.as_str())),
            ("members", CValue::Arr(members)),
        ])
    }

    /// Validates, then writes RFC 8785 canonical bytes with no trailing newline.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, PkgError> {
        self.validate()?;
        Ok(self.to_canonical_bytes_unchecked())
    }

    /// Writes RFC 8785 canonical bytes with no trailing newline; caller must have already
    /// validated every [`Manifest::validate`] invariant.
    pub(crate) fn to_canonical_bytes_unchecked(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(320 + self.members.len().saturating_mul(160));
        out.extend_from_slice(b"{\"created_by\":");
        push_json_str(&mut out, &self.created_by);
        out.extend_from_slice(b",\"evidence_tier\":\"");
        out.extend_from_slice(self.evidence_tier.as_str().as_bytes());
        out.extend_from_slice(b"\",\"format\":\"");
        out.extend_from_slice(FORMAT_NAME.as_bytes());
        out.extend_from_slice(b"\",\"format_version\":\"");
        push_semver(&mut out, self.format_version);
        out.extend_from_slice(b"\",\"kernel_manifest_digest\":\"");
        out.extend_from_slice(self.kernel_manifest_digest.as_str().as_bytes());
        out.extend_from_slice(b"\",\"members\":[");
        for (i, m) in self.members.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.extend_from_slice(b"{\"length\":\"");
            push_u64_decimal(&mut out, m.length);
            out.extend_from_slice(b"\",\"media_type\":");
            push_json_str(&mut out, &m.media_type);
            out.extend_from_slice(b",\"path\":");
            push_json_str(&mut out, m.path.as_str());
            out.extend_from_slice(b",\"sha256\":\"");
            out.extend_from_slice(m.sha256.hex().as_bytes());
            out.extend_from_slice(b"\"}");
        }
        out.extend_from_slice(b"],\"profile_digest\":\"");
        out.extend_from_slice(self.profile_digest.as_str().as_bytes());
        out.extend_from_slice(b"\"}");
        out
    }

    /// Reads a manifest. The format name is checked first, then the version (a different
    /// major is [`PkgError::UnsupportedVersion`]), then the rest. Properties this version
    /// does not know are ignored, so later minor versions stay readable.
    pub fn parse(bytes: &[u8]) -> Result<Manifest, PkgError> {
        let root = fid_canon::parse(bytes).map_err(|e| PkgError::schema(format!("manifest: {e}")))?;
        Manifest::from_value(&root)
    }

    /// [`Manifest::parse`] from an already parsed JSON value (a bounded reader parses with
    /// its own budget first).
    pub fn from_value(root: &CValue) -> Result<Manifest, PkgError> {
        let o = as_obj(root, "manifest")?;
        let format = get_str(o, "format")?;
        if format != FORMAT_NAME {
            return Err(PkgError::schema(format!("format: expected {FORMAT_NAME:?}, got {format:?}")));
        }
        let format_version = SemVer::parse(get_str(o, "format_version")?)?;
        check_compatible(&format_version)?;
        let list = match o.get("members") {
            Some(CValue::Arr(a)) => a,
            _ => return Err(PkgError::schema("members: missing or not an array")),
        };
        let mut members = Vec::with_capacity(list.len());
        for item in list {
            let m = as_obj(item, "member")?;
            members.push(Member {
                path: PkgPath::parse(get_str(m, "path")?)?,
                media_type: get_str(m, "media_type")?.to_string(),
                length: parse_length(get_str(m, "length")?)?,
                sha256: parse_hex_digest(get_str(m, "sha256")?)?,
            });
        }
        let manifest = Manifest {
            format: format.to_string(),
            format_version,
            created_by: get_str(o, "created_by")?.to_string(),
            evidence_tier: EvidenceTier::parse(get_str(o, "evidence_tier")?)?,
            profile_digest: parse_digest(get_str(o, "profile_digest")?, "profile_digest")?,
            kernel_manifest_digest: parse_digest(get_str(o, "kernel_manifest_digest")?, "kernel_manifest_digest")?,
            members,
        };
        manifest.validate()?;
        Ok(manifest)
    }

    /// Zero-tree fast-path parser for canonical `manifest.json` written in exact RFC 8785 key
    /// order with no whitespace, no extra keys and no JSON backslash escapes. Returns `None`
    /// on any deviation (including errors, budget overruns, future minor-version fields, or
    /// escapes) so the caller falls back to `fid_canon::parse_with_budget` + [`Manifest::from_value`].
    pub(crate) fn try_parse_canonical(bytes: &[u8], max_elements: usize, members_hint: usize) -> Option<Manifest> {
        if bytes.len() > fid_canon::MAX_INPUT_BYTES {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?;
        let b = text.as_bytes();
        let mut pos = 0usize;

        let eat = |pos: &mut usize, lit: &[u8]| -> Option<()> {
            if b.get(*pos..)?.starts_with(lit) {
                *pos += lit.len();
                Some(())
            } else {
                None
            }
        };
        let eat_plain_str = |pos: &mut usize| -> Option<&str> {
            if b.get(*pos) != Some(&b'"') {
                return None;
            }
            *pos += 1;
            let start = *pos;
            while let Some(&c) = b.get(*pos) {
                if c == b'"' {
                    let s = text.get(start..*pos)?;
                    *pos += 1;
                    return Some(s);
                }
                if c == b'\\' || c < 0x20 {
                    return None;
                }
                *pos += 1;
            }
            None
        };

        // Root object (1) + 7 root keys (7) + 6 scalar values + 1 members array = 15 elements.
        let mut elements = 15usize;
        if elements > max_elements {
            return None;
        }
        eat(&mut pos, b"{\"created_by\":")?;
        let created_by = eat_plain_str(&mut pos)?;
        eat(&mut pos, b",\"evidence_tier\":")?;
        let evidence_tier = EvidenceTier::parse(eat_plain_str(&mut pos)?).ok()?;
        eat(&mut pos, b",\"format\":")?;
        let format = eat_plain_str(&mut pos)?;
        if format != FORMAT_NAME {
            return None;
        }
        eat(&mut pos, b",\"format_version\":")?;
        let format_version = SemVer::parse(eat_plain_str(&mut pos)?).ok()?;
        check_compatible(&format_version).ok()?;
        eat(&mut pos, b",\"kernel_manifest_digest\":")?;
        let kernel_manifest_digest = parse_digest(eat_plain_str(&mut pos)?, "kernel_manifest_digest").ok()?;
        eat(&mut pos, b",\"members\":[")?;
        let mut members = Vec::with_capacity(members_hint.min(max_elements / 9));
        if b.get(pos) != Some(&b']') {
            loop {
                elements = elements.checked_add(9)?;
                if elements > max_elements {
                    return None;
                }
                eat(&mut pos, b"{\"length\":")?;
                let length = parse_length(eat_plain_str(&mut pos)?).ok()?;
                eat(&mut pos, b",\"media_type\":")?;
                let media_type = eat_plain_str(&mut pos)?;
                eat(&mut pos, b",\"path\":")?;
                let path = PkgPath::parse(eat_plain_str(&mut pos)?).ok()?;
                eat(&mut pos, b",\"sha256\":")?;
                let sha256 = parse_hex_digest(eat_plain_str(&mut pos)?).ok()?;
                eat(&mut pos, b"}")?;
                members.push(Member { path, media_type: media_type.to_string(), length, sha256 });
                match b.get(pos) {
                    Some(&b',') => pos += 1,
                    Some(&b']') => break,
                    _ => return None,
                }
            }
        }
        eat(&mut pos, b"],\"profile_digest\":")?;
        let profile_digest = parse_digest(eat_plain_str(&mut pos)?, "profile_digest").ok()?;
        eat(&mut pos, b"}")?;
        if pos != b.len() {
            return None;
        }
        let manifest = Manifest {
            format: format.to_string(),
            format_version,
            created_by: created_by.to_string(),
            evidence_tier,
            profile_digest,
            kernel_manifest_digest,
            members,
        };
        manifest.validate().ok()?;
        Some(manifest)
    }
}

fn as_obj<'a>(v: &'a CValue, what: &str) -> Result<&'a BTreeMap<String, CValue>, PkgError> {
    match v {
        CValue::Obj(o) => Ok(o),
        _ => Err(PkgError::schema(format!("{what}: not an object"))),
    }
}

fn get_str<'a>(o: &'a BTreeMap<String, CValue>, key: &str) -> Result<&'a str, PkgError> {
    match o.get(key) {
        Some(CValue::Str(v)) => Ok(v),
        Some(_) => Err(PkgError::schema(format!("{key}: not a string"))),
        None => Err(PkgError::schema(format!("{key}: missing"))),
    }
}

pub(crate) fn parse_length_str(v: &str) -> Option<u64> {
    let digits = !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    if !digits || (v.len() > 1 && v.starts_with('0')) {
        return None;
    }
    v.parse::<u64>().ok()
}

fn parse_length(v: &str) -> Result<u64, PkgError> {
    let digits = !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    if !digits || (v.len() > 1 && v.starts_with('0')) {
        return Err(PkgError::schema(format!("length: not a decimal string: {v:?}")));
    }
    v.parse::<u64>().map_err(|_| PkgError::schema(format!("length: out of range: {v:?}")))
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

pub(crate) fn parse_hex_digest_raw(hex: &str) -> Option<[u8; 32]> {
    let raw = hex.as_bytes();
    if raw.len() != 64 {
        return None;
    }
    let mut bytes = [0u8; 32];
    for (slot, pair) in bytes.iter_mut().zip(raw.as_chunks::<2>().0) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        *slot = (hi << 4) | lo;
    }
    Some(bytes)
}

fn parse_hex_digest(hex: &str) -> Result<Digest, PkgError> {
    parse_hex_digest_raw(hex)
        .map(Digest::from_bytes)
        .ok_or_else(|| PkgError::schema(format!("sha256: not 64 lowercase hex: {hex:?}")))
}

fn parse_digest(v: &str, key: &str) -> Result<Digest, PkgError> {
    Digest::parse(v).map_err(|_| PkgError::schema(format!("{key}: not a sha256: digest: {v:?}")))
}

// ------------------------------------------------------------------ statement

/// One in-toto subject: a member path and its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub name: String,
    pub sha256: Digest,
}

/// The package predicate carried by the statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackagePredicate {
    pub manifest_sha256: Digest,
    pub format_version: SemVer,
    pub result_count: u64,
    pub evidence_tier: EvidenceTier,
}

/// The in-toto Statement v1 written to `statement.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// Written as `_type`; always [`STATEMENT_TYPE`] when built here.
    pub statement_type: String,
    pub subject: Vec<Subject>,
    /// Written as `predicateType`; always [`PREDICATE_TYPE`] when built here.
    pub predicate_type: String,
    pub predicate: PackagePredicate,
}

impl Statement {
    /// The statement for `manifest`, whose canonical bytes are `manifest_bytes`: subjects are
    /// `manifest.json` then every member in manifest order.
    pub fn for_manifest(manifest: &Manifest, manifest_bytes: &[u8], result_count: u64) -> Statement {
        let manifest_sha256 = hash_bytes(manifest_bytes);
        let mut subject = Vec::with_capacity(manifest.members.len() + 1);
        subject.push(Subject { name: MANIFEST_PATH.to_string(), sha256: manifest_sha256 });
        for m in &manifest.members {
            subject.push(Subject { name: m.path.as_str().to_string(), sha256: m.sha256 });
        }
        Statement {
            statement_type: STATEMENT_TYPE.to_string(),
            subject,
            predicate_type: PREDICATE_TYPE.to_string(),
            predicate: PackagePredicate {
                manifest_sha256,
                format_version: manifest.format_version,
                result_count,
                evidence_tier: manifest.evidence_tier,
            },
        }
    }

    /// Whether `bytes` are the canonical statement for `manifest`, whose bytes are
    /// `manifest_bytes`, with any result count: the manifest does not hold that one. Everything
    /// else has one possible form, so the bytes are compared, not parsed.
    pub fn is_for_manifest(bytes: &[u8], manifest: &Manifest, manifest_bytes: &[u8]) -> bool {
        const COUNT: &[u8] = b"\",\"result_count\":\"";
        // Ahead of the count are only constants, the tier, the version and a digest.
        let Some(at) = bytes.windows(COUNT.len()).position(|w| w == COUNT) else { return false };
        let digits = bytes.iter().skip(at + COUNT.len()).take_while(|b| b.is_ascii_digit()).take(20);
        let Ok(count) = digits.map(|b| char::from(*b)).collect::<String>().parse::<u64>() else { return false };
        Statement::for_manifest(manifest, manifest_bytes, count).to_canonical_bytes().is_ok_and(|want| want == bytes)
    }

    /// The JSON value of the statement.
    pub fn to_value(&self) -> CValue {
        let subject = self
            .subject
            .iter()
            .map(|sub| obj(vec![("name", s(&sub.name)), ("digest", obj(vec![("sha256", s(sub.sha256.hex()))]))]))
            .collect();
        let p = &self.predicate;
        obj(vec![
            ("_type", s(&self.statement_type)),
            ("subject", CValue::Arr(subject)),
            ("predicateType", s(&self.predicate_type)),
            (
                "predicate",
                obj(vec![
                    ("manifest_sha256", s(p.manifest_sha256.hex())),
                    ("format_version", s(&p.format_version.to_string())),
                    ("result_count", CValue::U64(p.result_count)),
                    ("evidence_tier", s(p.evidence_tier.as_str())),
                ]),
            ),
        ])
    }

    /// RFC 8785 canonical bytes with no trailing newline.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, PkgError> {
        let p = &self.predicate;
        let mut out = Vec::with_capacity(280 + self.subject.len().saturating_mul(112));
        out.extend_from_slice(b"{\"_type\":");
        push_json_str(&mut out, &self.statement_type);
        out.extend_from_slice(b",\"predicate\":{\"evidence_tier\":\"");
        out.extend_from_slice(p.evidence_tier.as_str().as_bytes());
        out.extend_from_slice(b"\",\"format_version\":\"");
        push_semver(&mut out, p.format_version);
        out.extend_from_slice(b"\",\"manifest_sha256\":\"");
        out.extend_from_slice(p.manifest_sha256.hex().as_bytes());
        out.extend_from_slice(b"\",\"result_count\":\"");
        push_u64_decimal(&mut out, p.result_count);
        out.extend_from_slice(b"\"},\"predicateType\":");
        push_json_str(&mut out, &self.predicate_type);
        out.extend_from_slice(b",\"subject\":[");
        for (i, sub) in self.subject.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.extend_from_slice(b"{\"digest\":{\"sha256\":\"");
            out.extend_from_slice(sub.sha256.hex().as_bytes());
            out.extend_from_slice(b"\"},\"name\":");
            push_json_str(&mut out, &sub.name);
            out.push(b'}');
        }
        out.extend_from_slice(b"]}");
        Ok(out)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn media_types() {
        for ok in ["application/json", "application/x-ndjson", "image/png", "application/vnd.a+json"] {
            assert!(check_media_type(ok).is_ok(), "{ok}");
        }
        for bad in ["", "json", "Application/json", "application/", "/json", "text/plain; charset=utf-8", "a/b/c"] {
            assert_eq!(check_media_type(bad).map_err(|e| e.code()), Err("pkg.schema_invalid"), "{bad:?}");
        }
        assert!(check_media_type(&format!("a/{}", "b".repeat(254))).is_err());
    }

    #[test]
    fn member_layout() {
        for ok in ["results/a.json", "points/x/y.e57", "journal/checkpoints/0.json"] {
            assert!(check_member_path(&PkgPath::parse(ok).unwrap()).is_ok(), "{ok}");
        }
        for bad in ["manifest.json", "statement.json", "signatures/0.dsse.json", "results", "other/x", "Results/x"] {
            assert_eq!(check_member_path(&PkgPath::parse(bad).unwrap()).map_err(|e| e.code()), Err("pkg.bad_path"));
        }
    }

    #[test]
    fn tiers_round_trip() {
        for t in [EvidenceTier::Results, EvidenceTier::Features, EvidenceTier::Points] {
            assert_eq!(EvidenceTier::parse(t.as_str()), Ok(t));
        }
        assert!(EvidenceTier::parse("all").is_err());
    }

    fn members(paths: &[&str]) -> Vec<Member> {
        let m = |p: &&str| Member {
            path: PkgPath::parse(p).unwrap(),
            media_type: "application/json".into(),
            length: 0,
            sha256: hash_bytes(b""),
        };
        paths.iter().map(m).collect()
    }

    #[test]
    fn case_fold_collisions() {
        let code = |paths: &[&str]| check_members(&members(paths)).map_err(|e| e.code());
        assert_eq!(code(&["results/A.json", "results/a.json"]), Err("pkg.duplicate_path"));
        assert_eq!(code(&["Results/x", "results/x"]), Err("pkg.duplicate_path"));
        assert_eq!(code(&["results/\u{c9}", "results/\u{e9}"]), Err("pkg.duplicate_path"));
        assert_eq!(code(&["results/Dir", "results/dir/x"]), Err("pkg.duplicate_path"));
        assert_eq!(code(&["results/a", "results/a/b"]), Err("pkg.duplicate_path"));
        assert_eq!(code(&["results/a.json", "results/b.json", "results/c/d.json"]), Ok(()));
        // Full folding, not lowercasing: final sigma, long s, sharp s.
        assert_eq!(code(&["results/\u{3c2}", "results/\u{3c3}"]), Err("pkg.duplicate_path"));
        assert_eq!(code(&["results/s", "results/\u{17f}"]), Err("pkg.duplicate_path"));
        assert_eq!(code(&["results/ss", "results/\u{df}"]), Err("pkg.duplicate_path"));
    }

    #[test]
    fn lengths() {
        assert_eq!(parse_length("0"), Ok(0));
        assert_eq!(parse_length("18446744073709551615"), Ok(u64::MAX));
        for bad in ["", "01", "-1", "1.0", "18446744073709551616", " 1"] {
            assert!(parse_length(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn try_parse_canonical_matches_full_parser_and_falls_back_safely() {
        let m = Manifest {
            format: FORMAT_NAME.into(),
            format_version: SemVer::new(1, 0, 0),
            created_by: "test-writer".into(),
            evidence_tier: EvidenceTier::Points,
            profile_digest: hash_bytes(b"profile"),
            kernel_manifest_digest: hash_bytes(b"kernel"),
            members: vec![
                Member {
                    path: PkgPath::parse("points/a.bin").unwrap(),
                    media_type: "application/octet-stream".into(),
                    length: 3,
                    sha256: hash_bytes(b"abc"),
                },
                Member {
                    path: PkgPath::parse("results/records.json").unwrap(),
                    media_type: "application/json".into(),
                    length: 2,
                    sha256: hash_bytes(b"[]"),
                },
            ],
        };
        let bytes = m.to_canonical_bytes().unwrap();
        // Fast path matches full Manifest::parse identically.
        assert_eq!(Manifest::try_parse_canonical(&bytes, 100, 2), Some(m.clone()));
        assert_eq!(Manifest::parse(&bytes).unwrap(), m);
        // Budget exceeded -> None (triggers full parser's manifest_budget error).
        assert_eq!(Manifest::try_parse_canonical(&bytes, 32, 2), None); // 15 + 2*9 = 33 > 32
        assert_eq!(Manifest::try_parse_canonical(&bytes, 33, 2), Some(m));
        // Escaped created_by -> None (falls back to full parser).
        let escaped = String::from_utf8(bytes.clone()).unwrap().replace("test-writer", r#"test\"writer"#);
        assert_eq!(Manifest::try_parse_canonical(escaped.as_bytes(), 100, 2), None);
        assert!(Manifest::parse(escaped.as_bytes()).is_ok());
        // Extra field or unsupported major -> None (falls back to full parser).
        let v2 = String::from_utf8(bytes.clone()).unwrap().replace("1.0.0", "2.0.0");
        assert_eq!(Manifest::try_parse_canonical(v2.as_bytes(), 100, 2), None);
        let extra = format!("{{\"extra\":1,{}}}", &String::from_utf8(bytes).unwrap()[1..]);
        assert_eq!(Manifest::try_parse_canonical(extra.as_bytes(), 100, 2), None);
    }

    #[test]
    fn direct_canonical_writers_match_to_value_including_escapes() {
        let mut special_created = String::from("fid-writer/1.0 \"quoted\" \\slash\\ café 日本 ");
        for b in 0u8..0x20 {
            special_created.push(char::from(b));
        }
        let m = Manifest {
            format: FORMAT_NAME.into(),
            format_version: SemVer::new(1, 23, 456),
            created_by: special_created,
            evidence_tier: EvidenceTier::Features,
            profile_digest: hash_bytes(b"p"),
            kernel_manifest_digest: hash_bytes(b"k"),
            members: vec![
                Member {
                    path: PkgPath::parse("points/café\"quote\"\t\n.bin").unwrap(),
                    media_type: "application/octet-stream".into(),
                    length: 0,
                    sha256: hash_bytes(b""),
                },
                Member {
                    path: PkgPath::parse("results/records.json").unwrap(),
                    media_type: "application/json".into(),
                    length: u64::MAX,
                    sha256: hash_bytes(b"{}"),
                },
            ],
        };
        let m_direct = m.to_canonical_bytes().unwrap();
        let m_tree = fid_canon::to_canonical_bytes(&m.to_value()).unwrap();
        assert_eq!(m_direct, m_tree);

        let mut st = Statement::for_manifest(&m, &m_direct, u64::MAX);
        st.statement_type = "https://in-toto.io/\"v1\"\\test\n\u{0001}日本".into();
        st.predicate_type = "https://example.com/\t\r\u{0008}\u{000c}\u{001f}".into();
        let st_direct = st.to_canonical_bytes().unwrap();
        let st_tree = fid_canon::to_canonical_bytes(&st.to_value()).unwrap();
        assert_eq!(st_direct, st_tree);
    }

    #[test]
    fn lt_slash_prefix_boundaries() {
        let ap = b"a";
        for less in [&b""[..], b"a", b"a-", b"a."] {
            assert!(lt_slash_prefix(less, ap), "expected {less:?} < a/");
        }
        for ge in [&b"a/"[..], b"a/x", b"a0", b"b"] {
            assert!(!lt_slash_prefix(ge, ap), "expected {ge:?} >= a/");
        }
        assert!(lt_slash_prefix(b"0", b"ab"));
        assert!(lt_slash_prefix(b"a", b"ab"));
        assert!(!lt_slash_prefix(b"z", b"ab"));
    }

    #[test]
    fn ascii_folder_conflict_intervening_bytes_and_ordering() {
        // Intervening '-' (0x2D) and '.' (0x2E) sort before '/' (0x2F).
        let err = check_members(&members(&["results/a", "results/a-b", "results/a.json", "results/a/x", "results/a0"]))
            .unwrap_err();
        assert_eq!(err, PkgError::duplicate("results/a"));

        // Without "results/a/x", intervening '-' and '.' are valid.
        assert!(check_members(&members(&["results/a", "results/a-b", "results/a.json", "results/a0"])).is_ok());

        // Multi-conflict ordering reports the earliest path in UTF-8 / BTreeMap order.
        let err = check_members(&members(&["results/a", "results/a-b", "results/a-b/c", "results/a/x"])).unwrap_err();
        assert_eq!(err, PkgError::duplicate("results/a"));
    }

    #[test]
    fn ascii_folder_conflict_nested_prefix_chains() {
        // Both 'a'-chain (> '/') and '-'-chain (< '/') must complete cleanly with zero conflict.
        for ch in ['a', '-'] {
            let mut paths = Vec::with_capacity(1000);
            for len in 1..=1000 {
                let mut s = String::with_capacity(8 + len);
                s.push_str("results/");
                for _ in 0..len {
                    s.push(ch);
                }
                paths.push(s);
            }
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            assert!(check_members(&members(&refs)).is_ok(), "chain {ch:?}");
        }
    }
}
