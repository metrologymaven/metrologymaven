//! `cargo xtask qual vex check` and `publish`: whether a vulnerability in a component matters for
//! what the project ships (spec node `QUAL.SBOM.VEX`).
//!
//! The statements are `security/vex/statements.toml`:
//!
//! ```toml
//! schema = "qual-vex/1"
//!
//! [[statement]]
//! vuln_id = "TEST-0001"
//! purl = "pkg:cargo/example@1.2.3"
//! status = "not_affected"          # or "affected", "fixed", "under_investigation"
//! justification = "vulnerable_code_not_present"   # only and always for "not_affected"
//! author = "ada"                  # GitHub account names
//! reviewer = "grace"               # for "not_affected" and "fixed": they open the release gate
//! timestamp = "2027-03-01T09:00:00Z"              # since when this status holds
//! # action = "..."                 # only and always for "affected": what a user should do
//! # triage_ref = "..."             # for "affected", after one working day
//! # note = "..."
//! ```
//!
//! A statement is about one version of one component: after an update of the component somebody has
//! to look again. The findings come from `QUAL.SBOM.SCAN`, which uses the types of this module.
//!
//! - `check` compares the statements with the findings and writes `sbom/affected.json` for the
//!   vulnerability process, also when the check fails.
//! - `publish` writes `sbom/vex.json` for a release: an OpenVEX 0.2.0 document with the statement for
//!   each finding. It writes nothing when a finding has none, or a review is missing. Without
//!   findings the document has no statements, which the OpenVEX JSON schema does not allow (D-066).
//! - Both first remove their own file from `--out`, so that an old one does not outlive a failed run.
//! - [`clears`] says whether a statement takes a finding out of the release gate of `QUAL.SBOM.SCAN`:
//!   the status and the review rules together.
//!
//! The check proves who is named as the reviewer. It cannot prove that this person looked.
//!
//! The same inputs give the same bytes (D0). The time is an argument; no clock, no network.

use crate::bots::block::parse_timestamp;
use crate::qual::input::{read, remove_files, text, write_files, MAX_INPUT_BYTES};
use crate::rel::sbom::REPO;
use crate::rel::version::parse_tag;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::process::ExitCode;
use toml::{Table, Value};

/// The schema of the statements.
pub const VEX_SCHEMA: &str = "qual-vex/1";
/// The schema of the findings file.
pub const FINDINGS_SCHEMA: &str = "qual-findings/1";
/// The schema of [`AFFECTED_FILE`].
pub const AFFECTED_SCHEMA: &str = "qual-vex-affected/1";
/// Every `affected` statement, for the vulnerability process.
pub const AFFECTED_FILE: &str = "sbom/affected.json";
/// The published document. The release evidence takes it from here.
pub const VEX_FILE: &str = "sbom/vex.json";
const OPENVEX_CONTEXT: &str = "https://openvex.dev/ns/v0.2.0";
/// An `affected` statement may be this old without a triage reference: one working day.
const TRIAGE_SECONDS: i64 = 86_400;
const MAX_ID_BYTES: usize = 64;
const MAX_PURL_BYTES: usize = 300;
const MAX_TEXT_CHARS: usize = 1000;
const MAX_DEPTH: usize = 16;

pub const USAGE: &str = "usage: cargo xtask qual vex check --source <statements.toml> --findings <findings.json> --now <rfc3339> --out <dir>\n       \
     cargo xtask qual vex publish --release <tag> --timestamp <rfc3339> --source <statements.toml> --findings <findings.json> --out <dir>";

/// What the statement says about the component in our product.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotAffected,
    Affected,
    Fixed,
    UnderInvestigation,
}

impl Status {
    const ALL: [Status; 4] = [Status::NotAffected, Status::Affected, Status::Fixed, Status::UnderInvestigation];

    pub fn name(self) -> &'static str {
        match self {
            Status::NotAffected => "not_affected",
            Status::Affected => "affected",
            Status::Fixed => "fixed",
            Status::UnderInvestigation => "under_investigation",
        }
    }

    /// Whether this status can take a finding out of the release gate, if the statement keeps the
    /// review rules too: see [`clears`].
    fn may_clear(self) -> bool {
        matches!(self, Status::NotAffected | Status::Fixed)
    }
}

/// The five reasons of OpenVEX for `not_affected`.
pub const JUSTIFICATIONS: [&str; 5] = [
    "component_not_present",
    "vulnerable_code_not_present",
    "vulnerable_code_not_in_execute_path",
    "vulnerable_code_cannot_be_controlled_by_adversary",
    "inline_mitigations_already_exist",
];

/// A vulnerability and the component that has it, by its package URL with the version.
pub type Key = (String, String);

/// One statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub status: Status,
    /// One of [`JUSTIFICATIONS`].
    pub justification: Option<String>,
    pub action: Option<String>,
    pub author: String,
    pub reviewer: Option<String>,
    /// As written, and in seconds of working days.
    pub timestamp: String,
    work_seconds: i64,
    instant: i64,
    pub triage_ref: Option<String>,
    pub note: Option<String>,
}

/// The statements by vulnerability and component.
pub type Statements = BTreeMap<Key, Statement>;

/// Why there is no result, or what is wrong with a statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VexError {
    Parse(String),
    Io(String),
    /// A finding without a statement.
    Uncovered(Key),
    /// A statement that nobody may rely on, and why.
    Review(Key, String),
    /// An `affected` statement that nobody triaged in time.
    TriageLate(Key),
}

impl VexError {
    /// 1 when the statements fail the check, 2 when nothing could be checked or written.
    pub fn exit_code(&self) -> u8 {
        match self {
            VexError::Parse(_) | VexError::Io(_) => 2,
            VexError::Uncovered(_) | VexError::Review(..) | VexError::TriageLate(_) => 1,
        }
    }
}

impl fmt::Display for VexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VexError::Parse(m) => write!(f, "VEX-PARSE: {m}"),
            VexError::Io(m) => write!(f, "VEX-IO: {m}"),
            VexError::Uncovered((id, purl)) => write!(f, "VEX-UNCOVERED({id}, {purl}): no statement"),
            VexError::Review((id, purl), m) => write!(f, "VEX-REVIEW({id}, {purl}): {m}"),
            VexError::TriageLate((id, purl)) => {
                write!(f, "VEX-TRIAGE-LATE({id}, {purl}): affected for more than one working day, without triage_ref")
            }
        }
    }
}

fn parse_error<T>(m: impl Into<String>) -> Result<T, VexError> {
    Err(VexError::Parse(m.into()))
}

/// A moment: seconds since 1970, and seconds of working days (Monday to Friday, UTC) since then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub instant: i64,
    work_seconds: i64,
}

impl Moment {
    /// `YYYY-MM-DDThh:mm:ssZ`.
    pub fn parse(s: &str) -> Option<Moment> {
        let (days, second, _) = parse_timestamp(s).filter(|_| s.len() == 20)?;
        // No leap second: `23:59:60` would be the first second of the next day.
        let second = Some(i64::from(second)).filter(|s| *s < 86_400)?;
        // 1970-01-01 was a Thursday, so day -3 was a Monday.
        let (week, weekday) = (days.saturating_add(3).div_euclid(7), days.saturating_add(3).rem_euclid(7));
        let today = if weekday < 5 { second } else { 0 };
        Some(Moment { instant: days * 86_400 + second, work_seconds: (week * 5 + weekday.min(5)) * 86_400 + today })
    }
}

/// The characters of an ID in the OSV format.
pub fn is_vuln_id(s: &str) -> bool {
    (1..=MAX_ID_BYTES).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'.' | b'-'))
}

/// A GitHub account name: 1 to 39 ASCII letters, digits and `-`, not starting or ending with `-`.
/// Compared without regard to case.
pub fn is_account(s: &str) -> bool {
    (1..=39).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// `pkg:<type>/<name>@<version>` with printable ASCII only.
pub fn is_purl(s: &str) -> bool {
    let rest = s.strip_prefix("pkg:").and_then(|r| r.split_once('/'));
    let named = rest.and_then(|(kind, r)| r.split_once('@').map(|(name, version)| [kind, name, version]));
    s.len() <= MAX_PURL_BYTES
        && s.bytes().all(|b| {
            b.is_ascii_graphic() && !matches!(b, b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}')
        })
        && named.is_some_and(|parts| parts.iter().all(|p| !p.is_empty()))
}

/// Reads the statements. A statement that lacks what its status needs is read all the same when a
/// person may still add it (a reviewer, a triage reference); [`check`] names it.
pub fn parse_statements(bytes: &[u8]) -> Result<Statements, VexError> {
    let Ok(source) = std::str::from_utf8(bytes) else { return parse_error("the statements are not UTF-8") };
    let doc: Table =
        source.parse().or_else(|e: toml::de::Error| parse_error(format!("the statements: {}", e.message())))?;
    if doc.get("schema").and_then(Value::as_str) != Some(VEX_SCHEMA) {
        return parse_error(format!("the statements need schema = \"{VEX_SCHEMA}\""));
    }
    if let Some(k) = doc.keys().find(|k| !["schema", "statement"].contains(&k.as_str())) {
        return parse_error(format!("the statements have no field {k:?}"));
    }
    let entries = match doc.get("statement") {
        // Before the first finding.
        None => return Ok(Statements::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => return parse_error("statement must be [[statement]]"),
    };
    let mut out = Statements::new();
    for (i, entry) in entries.iter().enumerate() {
        let (key, statement) = parse_statement(entry).or_else(|m| parse_error(format!("statement {}: {m}", i + 1)))?;
        if out.insert(key.clone(), statement).is_some() {
            return parse_error(format!("statement {}: {} has one for {} already", i + 1, key.1, key.0));
        }
    }
    Ok(out)
}

fn parse_statement(entry: &Value) -> Result<(Key, Statement), String> {
    const FIELDS: [&str; 10] = [
        "vuln_id",
        "purl",
        "status",
        "justification",
        "action",
        "author",
        "reviewer",
        "timestamp",
        "triage_ref",
        "note",
    ];
    let Value::Table(t) = entry else { return Err("must be a table".into()) };
    if let Some(k) = t.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(format!("there is no field {k:?}"));
    }
    let line = |name: &str| text(t.get(name), MAX_TEXT_CHARS).map_err(|m| format!("{name} {m}"));
    let optional = |name: &str| t.contains_key(name).then(|| line(name)).transpose();
    let (vuln_id, purl) = (line("vuln_id")?, line("purl")?);
    if !is_vuln_id(&vuln_id) {
        return Err(format!("vuln_id must have at most {MAX_ID_BYTES} letters, digits, `:`, `_`, `.` or `-`"));
    }
    if !is_purl(&purl) {
        return Err("purl must be like pkg:cargo/name@1.2.3".into());
    }
    let status = line("status")?;
    let status = Status::ALL.into_iter().find(|s| s.name() == status).ok_or("status is none of the four")?;
    let justification = optional("justification")?;
    if justification.as_ref().is_some_and(|j| !JUSTIFICATIONS.contains(&j.as_str())) {
        return Err(format!("justification must be one of {}", JUSTIFICATIONS.join(", ")));
    }
    if justification.is_some() && status != Status::NotAffected {
        return Err("only not_affected has a justification".into());
    }
    let action = optional("action")?;
    if action.is_some() != (status == Status::Affected) {
        return Err("affected, and nothing else, needs action: what a user should do".into());
    }
    let timestamp = line("timestamp")?;
    let at = Moment::parse(&timestamp).ok_or("timestamp must be like 2027-03-01T09:00:00Z")?;
    let account = |name: &str, v: String| match is_account(&v) {
        true => Ok(v),
        false => Err(format!("{name} must be a GitHub account name: letters, digits and -, at most 39")),
    };
    let author = account("author", line("author")?)?;
    let reviewer = optional("reviewer")?.map(|r| account("reviewer", r)).transpose()?;
    let statement = Statement {
        status,
        justification,
        action,
        author,
        reviewer,
        timestamp,
        work_seconds: at.work_seconds,
        instant: at.instant,
        triage_ref: optional("triage_ref")?,
        note: optional("note")?,
    };
    Ok(((vuln_id, purl), statement))
}

/// Reads which components have which vulnerabilities. The other fields of a finding (severity,
/// score, aliases, source) are for the gate of `QUAL.SBOM.SCAN`.
pub fn parse_findings(bytes: &[u8]) -> Result<BTreeSet<Key>, VexError> {
    let doc = parse_with_limits(bytes, MAX_INPUT_BYTES, MAX_DEPTH)
        .or_else(|e| parse_error(format!("the findings cannot be read as JSON: {e}")))?;
    let CValue::Obj(doc) = doc else { return parse_error("the findings are no object") };
    if !matches!(doc.get("schema"), Some(CValue::Str(s)) if s == FINDINGS_SCHEMA) {
        return parse_error(format!("the findings need schema {FINDINGS_SCHEMA}"));
    }
    let Some(CValue::Arr(list)) = doc.get("findings") else { return parse_error("the findings have no list") };
    let mut out = BTreeSet::new();
    for (i, finding) in list.iter().enumerate() {
        let field = |name: &str| match finding {
            CValue::Obj(f) => match f.get(name) {
                Some(CValue::Str(s)) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        };
        let key = field("vuln_id").filter(|s| is_vuln_id(s)).zip(field("purl").filter(|s| is_purl(s)));
        let Some(key) = key else {
            return parse_error(format!("finding {} has no vuln_id and purl of the right form", i + 1));
        };
        if !out.insert(key) {
            return parse_error(format!("finding {} is there twice", i + 1));
        }
    }
    Ok(out)
}

/// What is wrong with one statement at the moment `now`.
fn faults(key: &Key, s: &Statement, now: Moment) -> Vec<VexError> {
    let mut out = Vec::new();
    let mut review = |m: &str| out.push(VexError::Review(key.clone(), m.to_string()));
    if s.status == Status::NotAffected && s.justification.is_none() {
        review("not_affected needs a justification");
    }
    match &s.reviewer {
        None if s.status.may_clear() => review("this status needs a reviewer"),
        // The names of accounts do not differ by case alone.
        Some(r) if r.eq_ignore_ascii_case(&s.author) => review("the reviewer is the author"),
        _ => {}
    }
    if s.instant > now.instant {
        review("the timestamp is after the time of the check");
    }
    let age = now.work_seconds.saturating_sub(s.work_seconds);
    if s.status == Status::Affected && s.triage_ref.is_none() && age > TRIAGE_SECONDS {
        out.push(VexError::TriageLate(key.clone()));
    }
    out
}

/// Everything that is wrong at the moment `now`, sorted by vulnerability and component. All
/// statements are checked, not only those with a finding.
pub fn check(statements: &Statements, findings: &BTreeSet<Key>, now: Moment) -> Vec<VexError> {
    let all: BTreeSet<&Key> = statements.keys().chain(findings).collect();
    all.into_iter()
        .flat_map(|key| match statements.get(key) {
            None => vec![VexError::Uncovered(key.clone())],
            Some(s) => faults(key, s, now),
        })
        .collect()
}

/// Whether the statement for `key` takes the finding out of the release gate at `now`: it says
/// `not_affected` or `fixed`, and it keeps every review rule. The only function that `QUAL.SBOM.SCAN`
/// may ask.
pub fn clears(statements: &Statements, key: &Key, now: Moment) -> bool {
    statements.get(key).is_some_and(|s| {
        let reviewed = faults(key, s, now).iter().all(|e| !matches!(e, VexError::Review(..)));
        s.status.may_clear() && reviewed
    })
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_string())
}

fn obj(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn json(doc: &CValue) -> Result<Vec<u8>, VexError> {
    to_canonical_bytes(doc).map_err(|e| VexError::Io(e.to_string()))
}

/// [`AFFECTED_FILE`]: what the vulnerability process has to look at.
pub fn affected(statements: &Statements) -> Result<Vec<u8>, VexError> {
    let list = statements.iter().filter(|(_, v)| v.status == Status::Affected).map(|((id, purl), v)| {
        let mut fields = vec![("affected_since", s(&v.timestamp)), ("purl", s(purl)), ("vuln_id", s(id))];
        fields.extend(v.triage_ref.as_deref().map(|r| ("triage_ref", s(r))));
        obj(fields)
    });
    json(&obj(vec![("affected", CValue::Arr(list.collect())), ("schema", s(AFFECTED_SCHEMA))]))
}

/// [`VEX_FILE`] for the release `tag`: the statements for `findings`, in the OpenVEX format. The
/// product is the release, the component is a part of it.
pub fn document(
    tag: &str,
    timestamp: &str,
    statements: &Statements,
    findings: &BTreeSet<Key>,
) -> Result<Vec<u8>, VexError> {
    let product = format!("pkg:github/metrologymaven/metrologymaven@{tag}");
    let list = statements.iter().filter(|(key, _)| findings.contains(*key)).map(|((id, purl), v)| {
        let component = obj(vec![("@id", s(purl))]);
        let product = obj(vec![("@id", s(&product)), ("subcomponents", CValue::Arr(vec![component]))]);
        let mut fields = vec![
            ("products", CValue::Arr(vec![product])),
            ("status", s(v.status.name())),
            ("timestamp", s(&v.timestamp)),
            ("vulnerability", obj(vec![("name", s(id))])),
        ];
        fields.extend(v.justification.as_deref().map(|j| ("justification", s(j))));
        fields.extend(v.action.as_deref().map(|a| ("action_statement", s(a))));
        fields.extend(v.note.as_deref().map(|n| ("status_notes", s(n))));
        obj(fields)
    });
    json(&obj(vec![
        ("@context", s(OPENVEX_CONTEXT)),
        ("@id", s(&format!("{REPO}/releases/tag/{tag}#openvex"))),
        ("author", s("Metrology Maven")),
        ("statements", CValue::Arr(list.collect())),
        ("timestamp", s(timestamp)),
        ("version", CValue::Num(1.0)),
    ]))
}

/// Both inputs.
fn load(source: &Path, findings: &Path) -> Result<(Statements, BTreeSet<Key>), VexError> {
    let statements = parse_statements(&read(source).map_err(VexError::Io)?)?;
    Ok((statements, parse_findings(&read(findings).map_err(VexError::Io)?)?))
}

/// `qual vex check`. Returns how many findings there are.
pub fn run_check(source: &Path, findings: &Path, now: Moment, out: &Path) -> Result<usize, Vec<VexError>> {
    let one = |e| vec![e];
    remove_files(out, &[AFFECTED_FILE]).map_err(|m| one(VexError::Io(m)))?;
    let (statements, findings) = load(source, findings).map_err(one)?;
    let file = affected(&statements).map_err(one)?;
    write_files(out, &[(AFFECTED_FILE, file)]).map_err(|m| one(VexError::Io(m)))?;
    let errors = check(&statements, &findings, now);
    if errors.is_empty() {
        Ok(findings.len())
    } else {
        Err(errors)
    }
}

/// `qual vex publish`. `timestamp` is the time of the commit that is released. Whether triage is
/// late is for [`run_check`]: it needs the time of the day and not that of the commit.
pub fn run_publish(
    tag: &str,
    timestamp: &str,
    source: &Path,
    findings: &Path,
    out: &Path,
) -> Result<usize, Vec<VexError>> {
    let one = |e| vec![e];
    remove_files(out, &[VEX_FILE]).map_err(|m| one(VexError::Io(m)))?;
    parse_tag(tag).map_err(|e| one(VexError::Parse(e.to_string())))?;
    let Some(at) = Moment::parse(timestamp) else {
        return Err(one(VexError::Parse("--timestamp must be like 2027-03-01T09:00:00Z".into())));
    };
    let (statements, findings) = load(source, findings).map_err(one)?;
    let mut errors = check(&statements, &findings, at);
    errors.retain(|e| match e {
        VexError::TriageLate(_) => false,
        VexError::Review(key, _) => findings.contains(key),
        _ => true,
    });
    if !errors.is_empty() {
        return Err(errors);
    }
    let file = document(tag, timestamp, &statements, &findings).map_err(one)?;
    write_files(out, &[(VEX_FILE, file)]).map_err(|m| one(VexError::Io(m)))?;
    Ok(findings.len())
}

/// The command line after `qual vex`. Exit 0: written, and nothing is wrong; 1: a finding or a
/// statement fails the check; 2: bad usage, or an input or output that cannot be read or written.
pub fn cli(args: &[String]) -> ExitCode {
    let Some(done) = command(args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match done {
        Ok(findings) => {
            println!("vex: ok, {findings} findings");
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for e in &errors {
                println!("{e}");
            }
            ExitCode::from(errors.iter().map(VexError::exit_code).max().unwrap_or(2))
        }
    }
}

/// `None`: bad usage.
fn command(args: &[String]) -> Option<Result<usize, Vec<VexError>>> {
    let (verb, rest) = args.split_first()?;
    let names: &[&str] = match verb.as_str() {
        "check" => &["--source", "--findings", "--now", "--out"],
        "publish" => &["--release", "--timestamp", "--source", "--findings", "--out"],
        _ => return None,
    };
    let mut given: BTreeMap<&str, &str> = BTreeMap::new();
    for pair in rest.chunks(2) {
        let [name, value] = pair else { return None };
        if !names.contains(&name.as_str()) || given.insert(name, value).is_some() {
            return None;
        }
    }
    let get = |n: &str| given.get(n).copied();
    let (source, findings, out) = (get("--source")?, get("--findings")?, get("--out")?);
    let (source, findings, out) = (Path::new(source), Path::new(findings), Path::new(out));
    Some(match verb.as_str() {
        "check" => run_check(source, findings, Moment::parse(get("--now")?)?, out),
        _ => run_publish(get("--release")?, get("--timestamp")?, source, findings, out),
    })
}
