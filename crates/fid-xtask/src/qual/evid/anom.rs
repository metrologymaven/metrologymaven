//! `cargo xtask qual evidence anomalies`: the list of known defects that affect values of record,
//! checked against the issues of the repository (spec node `QUAL.EVID.ANOM`).
//!
//! The list is `release/anomalies.toml`:
//!
//! ```toml
//! schema = "qual-anomalies/1"
//!
//! [[anomaly]]
//! issue = 12
//! title = "Cylinder fit: radius off by 2 nm for less than 10 points"
//! algorithm_ids = ["fit.cylinder.ls@1.0.0"]
//! versions = ["0.3.0..0.4.1", "0.5.0.."]  # first..last, first.. (still affected) or one version
//! workaround = "Measure 10 points or more."  # or "none"
//! reviewed_on = "2026-12-15"
//! ```
//!
//! The export is a JSON array with `number`, `state` (`open` or `closed`), `labels` and `title` of
//! each issue, open **and** closed. Labels are names or objects with a `name`, so both
//! `gh issue list --state all --json number,state,labels,title` and the REST API give one. Other
//! fields are not read.
//!
//! The check fails for an open issue with the label [`LABEL`] that has no entry, for an entry that
//! lacks something, and for an entry whose issue is not in the export: then either the number is
//! wrong or the export is not whole, and an export that is not whole proves nothing.
//!
//! Output: [`JSON_FILE`] and [`MD_FILE`], a pure function of the two inputs (D0). Nothing is
//! written when the check fails. The tool uses no network and no clock.

use crate::rel::keys::is_date;
use crate::rel::notes::{code_span, escape_title, is_unsafe_char};
use crate::rel::version::{parse_version, Pre};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kci::AlgorithmId;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use toml::{Table, Value};

/// The label of an issue about a defect that affects values of record.
pub const LABEL: &str = "affects-values-of-record";
/// The schema of the list and of [`JSON_FILE`].
pub const SCHEMA: &str = "qual-anomalies/1";
/// The evidence bundle member.
pub const JSON_FILE: &str = "anomalies.json";
/// The same list for people.
pub const MD_FILE: &str = "anomalies.md";
/// Largest list or export read, in bytes.
pub const MAX_INPUT_BYTES: usize = 16 << 20;
/// Deepest nesting of the export.
const MAX_DEPTH: usize = 16;
/// Longest title, in characters (GitHub's own limit).
pub const MAX_TITLE_CHARS: usize = 256;
/// Longest workaround, in characters.
pub const MAX_WORKAROUND_CHARS: usize = 2000;

pub const USAGE: &str =
    "usage: cargo xtask qual evidence anomalies --list <anomalies.toml> --issues <issues.json> --out <dir>";

/// Why the check fails. [`fmt::Display`] gives the line the tool prints.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum AnomError {
    /// The list or the export cannot be read as what it should be.
    Parse(String),
    /// An open issue with the label that the list does not have, and its title.
    Unlisted(u64, String),
    /// What is wrong with the entry of an issue, or with the entry at a place of the list.
    Field(String, String),
    /// An output could not be written.
    Io(String),
}

impl AnomError {
    /// 1 for a list that fails the check, 2 when there was nothing to check or to write to.
    pub fn exit_code(&self) -> u8 {
        match self {
            AnomError::Unlisted(..) | AnomError::Field(..) => 1,
            AnomError::Parse(_) | AnomError::Io(_) => 2,
        }
    }
}

impl fmt::Display for AnomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AnomError::Parse(m) => write!(f, "ANOM-PARSE: {m}"),
            AnomError::Unlisted(n, title) => {
                write!(f, "ANOM-UNLISTED #{n}: open and labelled {LABEL}, but not in the list: {}", escape_title(title))
            }
            AnomError::Field(at, m) => write!(f, "ANOM-FIELD {at}: {m}"),
            AnomError::Io(m) => write!(f, "ANOM-IO: {m}"),
        }
    }
}

/// Releases with the defect, both ends included. Without `to` every later one has it too.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct VersionRange {
    pub from: String,
    pub to: Option<String>,
}

impl VersionRange {
    /// `"1.2.0"`, `"1.2.0..1.4.1"` or `"1.2.0.."`. The two ends may not be a beta and a nightly:
    /// those come from different channels, so nothing lies between them.
    pub fn parse(s: &str) -> Option<VersionRange> {
        let (from, to) = match s.split_once("..") {
            None => (s, Some(s)),
            Some((from, "")) => (from, None),
            Some((from, to)) => (from, Some(to)),
        };
        let first = parse_version(from).ok()?;
        if let Some(to) = to {
            let last = parse_version(to).ok()?;
            let channels = matches!(
                (first.pre, last.pre),
                (Some(Pre::Beta(_)), Some(Pre::Nightly(_))) | (Some(Pre::Nightly(_)), Some(Pre::Beta(_)))
            );
            if channels || first.precedence(&last) == Ordering::Greater {
                return None;
            }
        }
        Some(VersionRange { from: from.to_string(), to: to.map(str::to_string) })
    }
}

impl fmt::Display for VersionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.to {
            None => write!(f, "{} and later", self.from),
            Some(to) if *to == self.from => write!(f, "{to}"),
            Some(to) => write!(f, "{} to {to}", self.from),
        }
    }
}

/// One entry of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anomaly {
    pub issue: u64,
    /// The title of the issue. Anyone can open an issue, so this is text from outside.
    pub title: String,
    pub algorithm_ids: Vec<String>,
    pub versions: Vec<VersionRange>,
    /// `none` when there is none.
    pub workaround: String,
    pub reviewed_on: String,
}

/// One issue of the export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub open: bool,
    pub labelled: bool,
    pub title: String,
}

/// A list that passed the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The entries by issue number, each with whether its issue was closed since the review.
    pub entries: Vec<(Anomaly, bool)>,
    pub warnings: Vec<String>,
}

fn text(v: Option<&Value>, max: usize) -> Result<String, String> {
    let Some(Value::String(s)) = v else { return Err("must be a text".into()) };
    if s.trim().is_empty() {
        return Err("must not be empty".into());
    }
    if s.trim() != s || s.chars().any(is_unsafe_char) {
        return Err("must be one line without spaces around it and without hidden characters".into());
    }
    if s.chars().count() > max {
        return Err(format!("must have at most {max} characters"));
    }
    Ok(s.clone())
}

/// The texts of a list with at least one item, each read by `item`, none twice in any spelling.
fn items<T: Clone + Ord>(v: Option<&Value>, what: &str, item: impl Fn(&str) -> Option<T>) -> Result<Vec<T>, String> {
    let Some(Value::Array(a)) = v else { return Err(format!("must be a list, each item: {what}")) };
    if a.is_empty() {
        return Err(format!("must have at least one item: {what}"));
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (i, v) in a.iter().enumerate() {
        let Some(t) = v.as_str().and_then(&item) else { return Err(format!("item {} must be: {what}", i + 1)) };
        if !seen.insert(t.clone()) {
            return Err(format!("item {} is there twice", i + 1));
        }
        out.push(t);
    }
    Ok(out)
}

const KEYS: [&str; 6] = ["issue", "title", "algorithm_ids", "versions", "workaround", "reviewed_on"];

/// One entry, or everything that is wrong with it.
fn entry(t: &Table, issue: u64) -> Result<Anomaly, Vec<String>> {
    let mut wrong: Vec<String> =
        t.keys().filter(|k| !KEYS.contains(&k.as_str())).map(|k| format!("unknown field {k:?}")).collect();
    let mut note = |key: &str, m: String| wrong.push(format!("{key} {m}"));
    let title = text(t.get("title"), MAX_TITLE_CHARS).map_err(|m| note("title", m));
    let algorithm_ids = items(t.get("algorithm_ids"), "algorithm ID module.feature.method@x.y.z", |s| {
        AlgorithmId::parse(s).ok().map(|_| s.to_string())
    })
    .map_err(|m| note("algorithm_ids", m));
    let versions = items(t.get("versions"), "version x.y.z, range x.y.z..x.y.z or x.y.z..", VersionRange::parse)
        .map_err(|m| note("versions", m));
    let workaround = text(t.get("workaround"), MAX_WORKAROUND_CHARS).map_err(|m| note("workaround", m));
    let reviewed_on = match t.get("reviewed_on") {
        Some(Value::String(s)) if is_date(s) => Ok(s.clone()),
        Some(Value::Datetime(d)) if is_date(&d.to_string()) => Ok(d.to_string()),
        _ => {
            note("reviewed_on", "must be a day, YYYY-MM-DD".into());
            Err(())
        }
    };
    match (title, algorithm_ids, versions, workaround, reviewed_on) {
        (Ok(title), Ok(mut algorithm_ids), Ok(versions), Ok(workaround), Ok(reviewed_on)) if wrong.is_empty() => {
            algorithm_ids.sort();
            Ok(Anomaly { issue, title, algorithm_ids, versions, workaround, reviewed_on })
        }
        _ => Err(wrong),
    }
}

/// Reads the list. All faults of all entries are given.
pub fn parse_list(bytes: &[u8]) -> Result<Vec<Anomaly>, Vec<AnomError>> {
    let bad = |m: String| vec![AnomError::Parse(format!("the list: {m}"))];
    let s = std::str::from_utf8(bytes).map_err(|e| bad(e.to_string()))?;
    let table: Table = s.parse().map_err(|e: toml::de::Error| bad(e.message().to_string()))?;
    if table.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(bad(format!("schema must be {SCHEMA:?}")));
    }
    if let Some(k) = table.keys().find(|k| !matches!(k.as_str(), "schema" | "anomaly")) {
        return Err(bad(format!("unknown field {k:?}")));
    }
    let entries = match table.get("anomaly") {
        None => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(bad("anomaly must be a list of tables".into())),
    };
    let (mut out, mut errors, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (i, v) in entries.iter().enumerate() {
        let place = format!("entry {}", i + 1);
        let Value::Table(t) = v else { return Err(bad(format!("{place} is no table"))) };
        let Some(issue) =
            t.get("issue").and_then(Value::as_integer).and_then(|n| u64::try_from(n).ok()).filter(|n| *n > 0)
        else {
            errors.push(AnomError::Field(place, "issue must be the number of an issue".into()));
            continue;
        };
        if !seen.insert(issue) {
            errors.push(AnomError::Field(format!("#{issue}"), "is in the list twice".into()));
        }
        match entry(t, issue) {
            Ok(a) => out.push(a),
            Err(m) => errors.extend(m.into_iter().map(|m| AnomError::Field(format!("#{issue}"), m))),
        }
    }
    out.sort_by_key(|a| a.issue);
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

fn number(v: Option<&CValue>) -> Option<u64> {
    match v {
        // Whole and exact: the largest number of an issue that a double holds is 2^53.
        Some(CValue::Num(n)) if *n >= 1.0 && *n <= 9_007_199_254_740_992.0 && n.fract() == 0.0 => Some(*n as u64),
        _ => None,
    }
}

fn label(v: &CValue) -> Option<&str> {
    match v {
        CValue::Str(s) => Some(s),
        CValue::Obj(o) => match o.get("name") {
            Some(CValue::Str(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

/// Reads the export of the issues.
pub fn parse_issues(bytes: &[u8]) -> Result<BTreeMap<u64, Issue>, AnomError> {
    let bad = |m: String| AnomError::Parse(format!("the issues: {m}"));
    let CValue::Arr(items) = parse_with_limits(bytes, MAX_INPUT_BYTES, MAX_DEPTH).map_err(|e| bad(e.to_string()))?
    else {
        return Err(bad("not a JSON array".into()));
    };
    let mut out = BTreeMap::new();
    for (i, v) in items.iter().enumerate() {
        let at = |what: &str| bad(format!("item {}: {what}", i + 1));
        let CValue::Obj(o) = v else { return Err(at("not an object")) };
        let n = number(o.get("number")).ok_or_else(|| at("number is not the number of an issue"))?;
        let open = match o.get("state") {
            Some(CValue::Str(s)) if s.eq_ignore_ascii_case("open") => true,
            Some(CValue::Str(s)) if s.eq_ignore_ascii_case("closed") => false,
            _ => return Err(at("state is neither open nor closed")),
        };
        let Some(CValue::Arr(labels)) = o.get("labels") else { return Err(at("labels is not a list")) };
        let names: Option<Vec<&str>> = labels.iter().map(label).collect();
        let names = names.ok_or_else(|| at("a label has no name"))?;
        let Some(CValue::Str(title)) = o.get("title") else { return Err(at("title is not a text")) };
        let issue = Issue { open, labelled: names.iter().any(|l| l.eq_ignore_ascii_case(LABEL)), title: title.clone() };
        if out.insert(n, issue).is_some() {
            return Err(at(&format!("#{n} is there twice")));
        }
    }
    Ok(out)
}

/// Compares the list with the issues (REQ-QUAL.EVID.ANOM-002, -003).
pub fn check(list: Vec<Anomaly>, issues: &BTreeMap<u64, Issue>) -> Result<Checked, Vec<AnomError>> {
    let listed: BTreeSet<u64> = list.iter().map(|a| a.issue).collect();
    let mut errors: Vec<AnomError> = issues
        .iter()
        .filter(|(n, i)| i.open && i.labelled && !listed.contains(n))
        .map(|(n, i)| AnomError::Unlisted(*n, i.title.clone()))
        .collect();
    let (mut entries, mut warnings) = (Vec::new(), Vec::new());
    if issues.is_empty() {
        warnings.push("the export holds no issue at all; is it whole?".to_string());
    }
    for a in list {
        let Some(issue) = issues.get(&a.issue) else {
            let m = "the export has no such issue; it must hold the closed ones too";
            errors.push(AnomError::Field(format!("#{}", a.issue), m.into()));
            continue;
        };
        if !issue.open {
            warnings.push(format!("#{} was closed since the review; remove the entry or review it again", a.issue));
        } else if !issue.labelled {
            warnings.push(format!("#{} is in the list, but does not have the label {LABEL}", a.issue));
        }
        if issue.title != a.title {
            warnings.push(format!("#{} now has the title {}", a.issue, escape_title(&issue.title)));
        }
        entries.push((a, !issue.open));
    }
    if errors.is_empty() {
        Ok(Checked { entries, warnings })
    } else {
        Err(errors)
    }
}

impl Checked {
    /// [`JSON_FILE`] (REQ-QUAL.EVID.ANOM-004).
    pub fn json(&self) -> Result<Vec<u8>, AnomError> {
        let s = |t: &str| CValue::Str(t.to_string());
        let obj = |fields: Vec<(&str, CValue)>| {
            CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<BTreeMap<_, _>>())
        };
        let entries = self.entries.iter().map(|(a, closed)| {
            let versions = a
                .versions
                .iter()
                .map(|v| obj(vec![("from", s(&v.from)), ("to", v.to.as_deref().map_or(CValue::Null, s))]));
            obj(vec![
                ("algorithm_ids", CValue::Arr(a.algorithm_ids.iter().map(|i| s(i)).collect())),
                // Checked against 2^53 when the number was found in the export.
                ("issue", CValue::Num(a.issue as f64)),
                ("reviewed_on", s(&a.reviewed_on)),
                ("status", s(if *closed { "closed_since_review" } else { "open" })),
                ("title", s(&a.title)),
                ("versions", CValue::Arr(versions.collect())),
                ("workaround", s(&a.workaround)),
            ])
        });
        let doc = obj(vec![("anomalies", CValue::Arr(entries.collect())), ("schema", s(SCHEMA))]);
        to_canonical_bytes(&doc).map_err(|e| AnomError::Parse(format!("canonical JSON: {e}")))
    }

    /// [`MD_FILE`]. Text from the list is shown as code, so nothing in it becomes a link, a
    /// picture or a mention.
    pub fn markdown(&self) -> String {
        let mut s = String::from("# Known anomalies\n\nDefects that affect values of record.\n");
        if self.entries.is_empty() {
            s.push_str("\nNone is known.\n");
        }
        for (a, closed) in &self.entries {
            let ids: Vec<String> = a.algorithm_ids.iter().map(|i| code_span(i)).collect();
            let versions: Vec<String> = a.versions.iter().map(VersionRange::to_string).collect();
            let workaround = if a.workaround == "none" { "none".to_string() } else { code_span(&a.workaround) };
            s.push_str(&format!("\n## Issue {}\n\n{}\n\n", a.issue, code_span(&a.title)));
            if *closed {
                s.push_str("- **Closed since the review** (`closed_since_review`)\n");
            }
            s.push_str(&format!("- Algorithms: {}\n", ids.join(", ")));
            s.push_str(&format!("- Releases: {}\n", versions.join(", ")));
            s.push_str(&format!("- Workaround: {workaround}\n- Reviewed: {}\n", a.reviewed_on));
        }
        s
    }
}

fn read(path: &Path) -> Result<Vec<u8>, AnomError> {
    let bad = |m: String| AnomError::Parse(format!("{}: {m}", path.display()));
    let file = std::fs::File::open(path).map_err(|e| bad(e.to_string()))?;
    let mut bytes = Vec::new();
    let cap = u64::try_from(MAX_INPUT_BYTES).unwrap_or(u64::MAX).saturating_add(1);
    file.take(cap).read_to_end(&mut bytes).map_err(|e| bad(e.to_string()))?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(bad(format!("larger than {MAX_INPUT_BYTES} bytes")));
    }
    Ok(bytes)
}

fn remove(out: &Path) -> Result<(), Vec<AnomError>> {
    for path in [out.join(JSON_FILE), out.join(MD_FILE)] {
        match std::fs::remove_file(&path) {
            Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                return Err(vec![AnomError::Io(format!("{}: {e}", path.display()))]);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Checks `list` against `issues` and writes the two files to `out`. Gives the warnings.
///
/// The files of an earlier run are removed first, so that a list which is no longer right is not
/// taken for the result of a check that failed.
pub fn run(list: &Path, issues: &Path, out: &Path) -> Result<Vec<String>, Vec<AnomError>> {
    let one = |e: AnomError| vec![e];
    remove(out)?;
    let issues = parse_issues(&read(issues).map_err(one)?).map_err(one)?;
    let checked = check(parse_list(&read(list).map_err(one)?)?, &issues)?;
    let files = [(JSON_FILE, checked.json().map_err(one)?), (MD_FILE, checked.markdown().into_bytes())];
    let io = |p: &Path, e: std::io::Error| vec![AnomError::Io(format!("{}: {e}", p.display()))];
    std::fs::create_dir_all(out).map_err(|e| io(out, e))?;
    for (name, bytes) in files {
        let (tmp, dest) = (out.join(format!(".{name}.tmp")), out.join(name));
        if let Err(e) = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &dest)) {
            let _ = std::fs::remove_file(&tmp);
            let _ = remove(out); // not one file without the other
            return Err(io(&dest, e));
        }
    }
    Ok(checked.warnings)
}

/// The command line. Exit 0: written; 1: the list fails the check; 2: bad usage, an input that
/// cannot be read or an output that cannot be written.
pub fn cli(args: &[String]) -> ExitCode {
    let (mut list, mut issues, mut out): (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) = (None, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match (a.as_str(), it.next()) {
            ("--list", Some(v)) => list = Some(v.into()),
            ("--issues", Some(v)) => issues = Some(v.into()),
            ("--out", Some(v)) => out = Some(v.into()),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let (Some(list), Some(issues), Some(out)) = (list, issues, out) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(&list, &issues, &out) {
        Ok(warnings) => {
            for w in &warnings {
                println!("warning: {w}");
            }
            println!("anomalies: ok {}", out.join(JSON_FILE).display());
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for e in &errors {
                println!("{e}");
            }
            ExitCode::from(errors.iter().map(AnomError::exit_code).max().unwrap_or(2))
        }
    }
}
