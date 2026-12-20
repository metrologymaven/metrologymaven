//! The release-evidence statement, schema `qual-evidence-statement/1` (spec node
//! `QUAL.EVID.LAYOUT`): which files belong to the evidence of a release, with their SHA-256.
//!
//! The bundle of a release is the folder `evidence/<release>/`. It holds `statement.json` and one
//! folder for each [`MemberKind`]. Every path in the statement is relative to the bundle and starts
//! with the folder of its kind, for example `sbom/fid.cdx.json`.
//!
//! The statement is signed after the human approval of the release, as a DSSE envelope with the
//! type [`PAYLOAD_TYPE`] (`ECO.REL.SIGN.CUSTODY`). The payload is the file itself: RFC 8785
//! canonical JSON with the members sorted by kind, then path. So one statement has exactly one form,
//! and [`Statement::from_json`] refuses every other one.
//!
//! A file that may not be passed on stays out of the bundle. Its member has `published` false and
//! then says whether the check passed and why the file is missing (REQ-QUAL.EVID-008).
//!
//! This module reads and writes bytes only. It neither opens the members nor checks a signature.
//! `schemas/qual/evidence-statement-1.schema.json` describes the same format for other programs and
//! says what it cannot express.

use fid_canon::{parse_with_budget, to_canonical_bytes, CValue, CanonError};
use fid_types::text::is_forbidden_char;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The schema of the statement.
pub const SCHEMA: &str = "qual-evidence-statement/1";
/// The DSSE payload type under which the statement is signed.
pub const PAYLOAD_TYPE: &str = "application/vnd.fid.release-evidence+json";
/// Largest statement, in bytes.
pub const MAX_STATEMENT_BYTES: usize = 4 << 20;
/// Most members of one statement.
pub const MAX_MEMBERS: usize = 1000;
/// Longest path, in bytes. Windows allows 260 characters for a whole path unless it is set
/// otherwise, and the bundle lies in some folder.
pub const MAX_PATH_BYTES: usize = 120;
/// Longest reason, in characters.
pub const MAX_REASON_CHARS: usize = 500;
/// Most digits of a size. Every such number is exact in a 64-bit float too.
const MAX_SIZE_DIGITS: usize = 15;
/// Deepest nesting: the statement, its list and a member.
const MAX_DEPTH: usize = 4;
/// Most values and keys: 15 for a member with every field, and a few for the statement.
const MAX_ELEMENTS: usize = 16 * (MAX_MEMBERS + 1);

/// Why a statement is refused. The texts come from the file, up to 80 characters of each: a caller
/// that shows one must not print it raw. `Display` escapes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidError {
    /// Not a statement of this schema, and what is wrong.
    Schema(String),
    /// A member kind that the schema does not have.
    Kind(String),
    /// Two members have this path.
    Dup(String),
    /// A path that is not a plain name in the folder of its kind.
    Path(String),
    /// The path of a member whose `published`, `pass_status` and `omission_reason` do not fit.
    Restricted(String),
}

impl EvidError {
    /// The stable code.
    pub fn code(&self) -> &'static str {
        match self {
            EvidError::Schema(_) => "EVID-SCHEMA",
            EvidError::Kind(_) => "EVID-KIND",
            EvidError::Dup(_) => "EVID-DUP",
            EvidError::Path(_) => "EVID-PATH",
            EvidError::Restricted(_) => "EVID-RESTRICTED",
        }
    }
}

impl fmt::Display for EvidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            EvidError::Schema(m) => write!(f, "{code}: {m}"),
            EvidError::Kind(k) => write!(f, "{code}({k:?}): no such kind of member"),
            EvidError::Dup(p) => write!(f, "{code}({p:?}): two members have this path"),
            EvidError::Path(p) => write!(f, "{code}({p:?}): must be a plain path in the folder of its kind"),
            EvidError::Restricted(p) => write!(
                f,
                "{code}({p:?}): a member that is not published needs pass_status and omission_reason, \
                 and a published one has no omission_reason"
            ),
        }
    }
}

impl std::error::Error for EvidError {}

fn schema<T>(message: impl Into<String>) -> Result<T, EvidError> {
    Err(EvidError::Schema(message.into()))
}

/// What a member is. The list is closed; the name is also the folder of the members.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemberKind {
    Anomalies,
    ChangeImpact,
    KernelManifest,
    OrsStats,
    RdlRelease,
    ReplayCorpus,
    Sbom,
    ValidationReport,
    Vex,
    VulnGate,
    XartReport,
}

impl MemberKind {
    /// All kinds, in the order of their names.
    pub const ALL: [MemberKind; 11] = [
        MemberKind::Anomalies,
        MemberKind::ChangeImpact,
        MemberKind::KernelManifest,
        MemberKind::OrsStats,
        MemberKind::RdlRelease,
        MemberKind::ReplayCorpus,
        MemberKind::Sbom,
        MemberKind::ValidationReport,
        MemberKind::Vex,
        MemberKind::VulnGate,
        MemberKind::XartReport,
    ];

    pub fn name(self) -> &'static str {
        match self {
            MemberKind::Anomalies => "anomalies",
            MemberKind::ChangeImpact => "change_impact",
            MemberKind::KernelManifest => "kernel_manifest",
            MemberKind::OrsStats => "ors_stats",
            MemberKind::RdlRelease => "rdl_release",
            MemberKind::ReplayCorpus => "replay_corpus",
            MemberKind::Sbom => "sbom",
            MemberKind::ValidationReport => "validation_report",
            MemberKind::Vex => "vex",
            MemberKind::VulnGate => "vuln_gate",
            MemberKind::XartReport => "xart_report",
        }
    }

    pub fn parse(name: &str) -> Option<MemberKind> {
        MemberKind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// The release channel. It fixes the form of the version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Nightly,
    Beta,
    Stable,
    Lts,
}

impl Channel {
    pub const ALL: [Channel; 4] = [Channel::Nightly, Channel::Beta, Channel::Stable, Channel::Lts];

    pub fn name(self) -> &'static str {
        match self {
            Channel::Nightly => "nightly",
            Channel::Beta => "beta",
            Channel::Stable => "stable",
            Channel::Lts => "lts",
        }
    }

    pub fn parse(name: &str) -> Option<Channel> {
        Channel::ALL.into_iter().find(|c| c.name() == name)
    }

    /// Whether `release` is a version of this channel: `1.4.0` for stable and lts, `1.4.0-beta.2`
    /// or `1.4.0-nightly.20261216`.
    fn allows(self, release: &str) -> bool {
        let (core, pre) = match release.split_once('-') {
            None => (release, None),
            Some((core, pre)) => (core, Some(pre)),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.len() != 3 || !parts.iter().all(|p| *p == "0" || is_number(p, 9)) {
            return false;
        }
        match (self, pre) {
            (Channel::Stable | Channel::Lts, None) => true,
            (Channel::Beta, Some(pre)) => pre.strip_prefix("beta.").is_some_and(|n| is_number(n, 9)),
            (Channel::Nightly, Some(pre)) => pre.strip_prefix("nightly.").is_some_and(is_day),
            _ => false,
        }
    }
}

/// A whole number from 1 with at most `max` digits and no zero in front.
fn is_number(s: &str, max: usize) -> bool {
    s.len() <= max && s.bytes().all(|b| b.is_ascii_digit()) && s.bytes().next().is_some_and(|b| b != b'0')
}

/// `YYYYMMDD` with a month from 1 to 12 and a day from 1 to 31. Whether the month has that day is
/// for the check of the release tag.
fn is_day(s: &str) -> bool {
    let field = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<u8>().ok()).unwrap_or(0);
    s.len() == 8 && is_number(s, 8) && (1..=12).contains(&field(4..6)) && (1..=31).contains(&field(6..8))
}

/// Whether `s` is `digits` lowercase hexadecimal digits.
fn is_hex(s: &str, digits: usize) -> bool {
    s.len() == digits && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether the check that a member reports on passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassStatus {
    Pass,
    Fail,
}

impl PassStatus {
    pub fn name(self) -> &'static str {
        match self {
            PassStatus::Pass => "pass",
            PassStatus::Fail => "fail",
        }
    }
}

/// One file of the evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub kind: MemberKind,
    /// Relative to the bundle, with `/`.
    pub path: String,
    /// 64 lowercase hexadecimal digits, as in `SHA256SUMS`.
    pub sha256: String,
    /// In bytes. An empty file is no evidence.
    pub size: u64,
    /// Whether the file is in the public bundle.
    pub published: bool,
    /// Needed when the file is not published.
    pub pass_status: Option<PassStatus>,
    /// Why the file is not published.
    pub omission_reason: Option<String>,
}

impl Member {
    /// Reads a member as it stands in the statement. This checks the form of each field;
    /// [`Statement::new`] checks the rest.
    pub fn from_value(v: &CValue) -> Result<Member, EvidError> {
        let fields = Fields::of(v, "a member")?;
        fields.only(&["kind", "path", "sha256", "size", "published", "pass_status", "omission_reason"])?;
        let kind = fields.text("kind")?;
        let kind = MemberKind::parse(kind).ok_or_else(|| EvidError::Kind(clip(kind)))?;
        let size = fields.text("size")?;
        let size = match size.parse::<u64>() {
            Ok(n) if is_number(size, MAX_SIZE_DIGITS) => n,
            _ => return schema("size must be the number of bytes, as a text of at most 15 digits"),
        };
        let Some(CValue::Bool(published)) = fields.0.get("published") else {
            return schema("published must be true or false");
        };
        let pass_status = match fields.optional("pass_status")? {
            None => None,
            Some("pass") => Some(PassStatus::Pass),
            Some("fail") => Some(PassStatus::Fail),
            Some(_) => return schema("pass_status must be pass or fail"),
        };
        Ok(Member {
            kind,
            path: fields.text("path")?.to_string(),
            sha256: fields.text("sha256")?.to_string(),
            size,
            published: *published,
            pass_status,
            omission_reason: fields.optional("omission_reason")?.map(str::to_string),
        })
    }

    /// Checks the rules that a member has to keep on its own.
    pub fn check(&self) -> Result<(), EvidError> {
        if !is_member_path(self.kind, &self.path) {
            return Err(EvidError::Path(clip(&self.path)));
        }
        if !is_hex(&self.sha256, 64) {
            return schema(format!("{}: sha256 must be 64 lowercase hexadecimal digits", self.path));
        }
        if !is_number(&self.size.to_string(), MAX_SIZE_DIGITS) {
            return schema(format!("{}: size must be from 1 to 15 digits and not 0", self.path));
        }
        let fits = match &self.omission_reason {
            None => self.published,
            Some(reason) => !self.published && self.pass_status.is_some() && !reason.is_empty(),
        };
        if !fits {
            return Err(EvidError::Restricted(self.path.clone()));
        }
        if self.omission_reason.as_deref().is_some_and(|r| !is_line(r)) {
            return schema(format!(
                "{}: omission_reason must be one line of at most {MAX_REASON_CHARS} characters, without spaces \
                 around it and without hidden characters",
                self.path
            ));
        }
        Ok(())
    }

    fn to_value(&self) -> CValue {
        let mut fields = vec![
            ("kind", text(self.kind.name())),
            ("path", text(&self.path)),
            ("published", CValue::Bool(self.published)),
            ("sha256", text(&self.sha256)),
            ("size", text(&self.size.to_string())),
        ];
        fields.extend(self.pass_status.map(|s| ("pass_status", text(s.name()))));
        fields.extend(self.omission_reason.as_deref().map(|r| ("omission_reason", text(r))));
        object(fields)
    }
}

/// `<kind>/<name>`, perhaps with more folders: lowercase letters, digits, `.`, `_` and `-`, no name
/// that begins or ends with a dot, and none that Windows keeps for a device. Such a path names the
/// same file on every system and never one outside the bundle.
fn is_member_path(kind: MemberKind, path: &str) -> bool {
    let Some(rest) = path.strip_prefix(kind.name()).and_then(|r| r.strip_prefix('/')) else {
        return false;
    };
    path.len() <= MAX_PATH_BYTES && rest.split('/').all(is_portable_name)
}

fn is_portable_name(name: &str) -> bool {
    let plain = |b: u8| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-');
    let stem = name.split('.').next().unwrap_or("");
    let device = matches!(stem, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"]
            .iter()
            .any(|d| stem.strip_prefix(d).is_some_and(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit())));
    !name.is_empty() && name.bytes().all(plain) && !name.starts_with('.') && !name.ends_with('.') && !device
}

fn is_line(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= MAX_REASON_CHARS && !s.chars().any(is_forbidden_char)
}

/// A statement that keeps all rules, with its members in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    release: String,
    channel: Channel,
    commit: String,
    members: Vec<Member>,
}

impl Statement {
    /// Checks the parts and sorts the members. `release` is the version without the `v` of the tag,
    /// `commit` the 40 hexadecimal digits of the Git commit.
    ///
    /// This does not ask for a member of every kind: which ones a release needs is for the step
    /// that collects them (`QUAL.EVID.ASSEMBLE`).
    pub fn new(release: &str, channel: Channel, commit: &str, members: Vec<Member>) -> Result<Statement, EvidError> {
        if !channel.allows(release) {
            return schema(format!("release {:?} is no version of channel {}", clip(release), channel.name()));
        }
        if !is_hex(commit, 40) {
            return schema("commit must be 40 lowercase hexadecimal digits");
        }
        if members.is_empty() || members.len() > MAX_MEMBERS {
            return schema(format!("a statement has from 1 to {MAX_MEMBERS} members"));
        }
        let mut paths = BTreeSet::new();
        for m in &members {
            m.check()?;
            if !paths.insert(m.path.as_str()) {
                return Err(EvidError::Dup(m.path.clone()));
            }
        }
        // A name cannot be a file and a folder.
        for path in &paths {
            if path.match_indices('/').any(|(i, _)| path.get(..i).is_some_and(|folder| paths.contains(folder))) {
                return Err(EvidError::Path((*path).to_string()));
            }
        }
        let mut members = members;
        members.sort_by(|a, b| (a.kind.name(), &a.path).cmp(&(b.kind.name(), &b.path)));
        Ok(Statement { release: release.to_string(), channel, commit: commit.to_string(), members })
    }

    /// Reads a statement: the bytes of `statement.json` or the payload of its envelope. Refuses
    /// anything but the bytes that [`Statement::to_json`] gives.
    pub fn from_json(bytes: &[u8]) -> Result<Statement, EvidError> {
        let value = parse_with_budget(bytes, MAX_STATEMENT_BYTES, MAX_DEPTH, MAX_ELEMENTS).or_else(|e| match e {
            CanonError::DuplicateKey(k) => schema(format!("the field {:?} is there twice", clip(&k))),
            e => schema(format!("cannot be read as JSON: {e}")),
        })?;
        let fields = Fields::of(&value, "the statement")?;
        // The schema first: another version may have other fields.
        if fields.text("schema")? != SCHEMA {
            return schema(format!("schema must be {SCHEMA}"));
        }
        fields.only(&["schema", "release", "channel", "commit", "members"])?;
        let Some(channel) = Channel::parse(fields.text("channel")?) else {
            return schema("channel must be nightly, beta, stable or lts");
        };
        let Some(CValue::Arr(members)) = fields.0.get("members") else {
            return schema("members must be a list");
        };
        let members = members.iter().map(Member::from_value).collect::<Result<Vec<_>, _>>()?;
        let statement = Statement::new(fields.text("release")?, channel, fields.text("commit")?, members)?;
        if statement.to_json()? != bytes {
            return schema("is not canonical JSON with its members sorted by kind, then path");
        }
        Ok(statement)
    }

    /// The bytes of `statement.json`, which are also the payload to sign.
    pub fn to_json(&self) -> Result<Vec<u8>, EvidError> {
        let value = object(vec![
            ("schema", text(SCHEMA)),
            ("release", text(&self.release)),
            ("channel", text(self.channel.name())),
            ("commit", text(&self.commit)),
            ("members", CValue::Arr(self.members.iter().map(Member::to_value).collect())),
        ]);
        to_canonical_bytes(&value).or_else(|e| schema(format!("cannot be written as JSON: {e}")))
    }

    pub fn release(&self) -> &str {
        &self.release
    }

    pub fn channel(&self) -> Channel {
        self.channel
    }

    pub fn commit(&self) -> &str {
        &self.commit
    }

    /// Sorted by kind, then path.
    pub fn members(&self) -> &[Member] {
        &self.members
    }
}

/// The members of a JSON object.
struct Fields<'a>(&'a BTreeMap<String, CValue>, &'static str);

impl<'a> Fields<'a> {
    fn of(v: &'a CValue, what: &'static str) -> Result<Fields<'a>, EvidError> {
        match v {
            CValue::Obj(map) => Ok(Fields(map, what)),
            _ => schema(format!("{what} must be an object")),
        }
    }

    fn only(&self, names: &[&str]) -> Result<(), EvidError> {
        match self.0.keys().find(|k| !names.contains(&k.as_str())) {
            Some(k) => schema(format!("{} has no field {:?}", self.1, clip(k))),
            None => Ok(()),
        }
    }

    fn optional(&self, name: &str) -> Result<Option<&'a str>, EvidError> {
        match self.0.get(name) {
            None => Ok(None),
            Some(CValue::Str(s)) => Ok(Some(s)),
            Some(_) => schema(format!("{name} of {} must be a text", self.1)),
        }
    }

    fn text(&self, name: &str) -> Result<&'a str, EvidError> {
        self.optional(name)?.map_or_else(|| schema(format!("{} needs the field {name}", self.1)), Ok)
    }
}

/// At most 80 characters of a text from outside, for a message.
fn clip(s: &str) -> String {
    s.chars().take(80).collect()
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
