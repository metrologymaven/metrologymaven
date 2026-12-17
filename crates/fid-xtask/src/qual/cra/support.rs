//! `cargo xtask qual cra support`: the support period and security-update policy of each product
//! line, checked against the app list and the LTS policy, and rendered as `SUPPORT.md` (spec node
//! `QUAL.CRA.SUPPORT`).
//!
//! The statement is `compliance/cra/support.toml`:
//!
//! ```toml
//! schema = "qual-cra-support/1"
//!
//! [[line]]
//! id = "inspect"                     # an app of the app list, or `fid`, or `fid-verify`
//! months = 36                        # whole months of security updates
//! fixes = "The latest stable minor and every supported LTS line."
//! delivery = "A new patch release through the usual channels."
//! review = { status = "draft" }      # or "counsel_reviewed" with reviewer_ref
//! ```
//!
//! The check proves that every line has a statement that fits the LTS policy and that a reviewed
//! statement names its review. Whether the period is long enough in law is for counsel.
//!
//! The same inputs give the same bytes (D0); no clock, no network.

use crate::qual::input::{read, remove_files, text, write_files};
use crate::qual::threat::{is_reference, ACTIVE};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::process::ExitCode;
use toml::{Table, Value};

/// The schema of the statement.
pub const SUPPORT_SCHEMA: &str = "qual-cra-support/1";
/// The rendered page, below `--out`.
pub const PAGE_FILE: &str = "SUPPORT.md";
/// Product lines that are in no app list: the command-line program and the verifier.
pub const ALWAYS: [&str; 2] = ["fid", "fid-verify"];
/// Longest text of a statement, in characters.
const MAX_TEXT_CHARS: usize = 500;
/// Longest period, in months: a hundred years.
const MAX_MONTHS: i64 = 1200;

pub const USAGE: &str =
    "usage: cargo xtask qual cra support --data <support.toml> --apps <apps.toml> --lts <lts.toml> --out <dir>";

/// Whether counsel has looked at a statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Review {
    Draft,
    /// With the reference of the review: a ticket or a file number, never a person's name. It is
    /// not shown on the page.
    CounselReviewed(Option<String>),
}

impl Review {
    /// Reviewed, and naming the review. A statement that says `counsel_reviewed` without its
    /// reference is read, but counts as a draft everywhere.
    pub fn is_counsel_reviewed(&self) -> bool {
        matches!(self, Review::CounselReviewed(Some(_)))
    }
}

/// The statement for one product line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub months: i64,
    /// Which versions get security fixes.
    pub fixes: String,
    /// How fixes reach users.
    pub delivery: String,
    pub review: Review,
}

/// The statements by product line.
pub type Support = BTreeMap<String, Entry>;

/// What the LTS policy says: the shortest window, and the windows of the supported lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lts {
    pub min_window_months: i64,
    /// Supported LTS lines by `(MAJOR, MINOR)`, and their windows in whole months, rounded up.
    pub supported: BTreeMap<(u64, u64), i64>,
}

/// Why there is no page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupportError {
    /// An input cannot be read as what it should be.
    Parse(String),
    /// A product line of the app list without a statement.
    Missing(String),
    /// A statement for a product line that is in no list.
    Unknown(String),
    /// A period shorter than the LTS policy asks, and why.
    Short(String, String),
    /// A reviewed statement that does not say by what.
    Reviewer(String),
    /// The page could not be written.
    Io(String),
}

impl SupportError {
    /// 1 for a statement that fails the check, 2 when nothing could be checked or written.
    pub fn exit_code(&self) -> u8 {
        match self {
            SupportError::Parse(_) | SupportError::Io(_) => 2,
            _ => 1,
        }
    }
}

impl fmt::Display for SupportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SupportError::Parse(m) => write!(f, "CRA-SUPPORT-PARSE: {m}"),
            SupportError::Missing(l) => write!(f, "CRA-SUPPORT-MISSING({l}): the support statement has no entry"),
            SupportError::Unknown(l) => {
                write!(f, "CRA-SUPPORT-UNKNOWN({l}): no such product line in the app list")
            }
            SupportError::Short(l, m) => write!(f, "CRA-SUPPORT-SHORT({l}): {m}"),
            SupportError::Reviewer(l) => {
                write!(f, "CRA-SUPPORT-REVIEWER({l}): counsel_reviewed needs reviewer_ref")
            }
            SupportError::Io(m) => write!(f, "CRA-SUPPORT-IO: {m}"),
        }
    }
}

fn parse_error<T>(m: impl Into<String>) -> Result<T, SupportError> {
    Err(SupportError::Parse(m.into()))
}

fn table(bytes: &[u8], what: &str) -> Result<Table, SupportError> {
    let Ok(source) = std::str::from_utf8(bytes) else { return parse_error(format!("{what} is not UTF-8")) };
    source.parse().or_else(|e: toml::de::Error| parse_error(format!("{what}: {}", e.message())))
}

/// The `[[app]]` IDs of the app list of `ECO.APPS.LIST`; its other fields are that node's. The shared
/// reader `fid_app_manifest::read_app_ids` takes any token of up to 128 bytes; this one holds the IDs
/// to the form of REQ-ECO.APPS.LIST-001, since each becomes a row of a public page.
pub fn parse_app_ids(bytes: &[u8]) -> Result<BTreeSet<String>, SupportError> {
    let doc = table(bytes, "the app list")?;
    let Some(Value::Array(rows)) = doc.get("app") else { return parse_error("the app list needs [[app]] entries") };
    let mut ids = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let id = row.get("id").and_then(Value::as_str).filter(|s| is_line_id(s));
        let Some(id) = id else { return parse_error(format!("app {}: id must be like inspect", i + 1)) };
        if ALWAYS.contains(&id) {
            return parse_error(format!("app {}: {id} is not an app (it is always a product line)", i + 1));
        }
        if !ids.insert(id.to_string()) {
            return parse_error(format!("app {}: {id} is there twice", i + 1));
        }
    }
    Ok(ids)
}

/// `^[a-z][a-z0-9-]{1,15}$`, the IDs of the app list (REQ-ECO.APPS.LIST-001).
fn is_line_id(s: &str) -> bool {
    (2..=16).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A text of the page: one line, and nothing that GitHub makes markup, a link or a mention of.
fn plain(v: Option<&Value>) -> Result<String, String> {
    let s = text(v, MAX_TEXT_CHARS)?;
    match ACTIVE.iter().find(|a| s.to_ascii_lowercase().contains(*a)) {
        Some(a) => Err(format!("must be plain text, without {a:?}")),
        None if is_reference(&s) => Err("must be plain text, without :name:, GH-1 or a hash".into()),
        None => Ok(s),
    }
}

/// `MAJOR.MINOR`: digits, without a leading zero.
fn major_minor(s: &str) -> Option<(u64, u64)> {
    let number = |p: &str| {
        let ok =
            !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()) && (p == "0" || !p.starts_with('0'));
        ok.then(|| p.parse().ok()).flatten()
    };
    let (major, minor) = s.split_once('.')?;
    Some((number(major)?, number(minor)?))
}

/// A whole number from `low` to `high`.
fn whole(v: Option<&Value>, low: i64, high: i64) -> Option<i64> {
    v.and_then(Value::as_integer).filter(|n| (low..=high).contains(n))
}

/// Reads the statement. A reviewed statement without its reference is read; [`check`] names it.
pub fn parse_support(bytes: &[u8]) -> Result<Support, SupportError> {
    let doc = table(bytes, "the support statement")?;
    if doc.get("schema").and_then(Value::as_str) != Some(SUPPORT_SCHEMA) {
        return parse_error(format!("the support statement needs schema = \"{SUPPORT_SCHEMA}\""));
    }
    if let Some(k) = doc.keys().find(|k| !["schema", "line"].contains(&k.as_str())) {
        return parse_error(format!("the support statement has no field {k:?}"));
    }
    let Some(Value::Array(entries)) = doc.get("line") else {
        return parse_error("the support statement needs [[line]] entries");
    };
    let mut out = Support::new();
    for (i, entry) in entries.iter().enumerate() {
        let (id, e) = parse_entry(entry).or_else(|m| parse_error(format!("line {}: {m}", i + 1)))?;
        if out.insert(id.clone(), e).is_some() {
            return parse_error(format!("line {}: {id} has an entry already", i + 1));
        }
    }
    Ok(out)
}

fn parse_entry(entry: &Value) -> Result<(String, Entry), String> {
    let Value::Table(t) = entry else { return Err("must be a table".into()) };
    if let Some(k) = t.keys().find(|k| !["id", "months", "fixes", "delivery", "review"].contains(&k.as_str())) {
        return Err(format!("there is no field {k:?}"));
    }
    let id = t.get("id").and_then(Value::as_str).filter(|s| is_line_id(s)).ok_or("id must be like inspect")?;
    let months =
        whole(t.get("months"), 1, MAX_MONTHS).ok_or(format!("months must be a whole number of 1 to {MAX_MONTHS}"))?;
    let line = |name: &str| plain(t.get(name)).map_err(|m| format!("{name} {m}"));
    let (fixes, delivery) = (line("fixes")?, line("delivery")?);
    let Some(Value::Table(r)) = t.get("review") else { return Err("review must be a table".into()) };
    if let Some(k) = r.keys().find(|k| !["status", "reviewer_ref"].contains(&k.as_str())) {
        return Err(format!("review has no field {k:?}"));
    }
    let reference = match r.get("reviewer_ref") {
        None => None,
        v => Some(text(v, MAX_TEXT_CHARS).map_err(|m| format!("review.reviewer_ref {m}"))?),
    };
    let review = match r.get("status").and_then(Value::as_str) {
        Some("draft") if reference.is_none() => Review::Draft,
        Some("draft") => return Err("a draft has no reviewer_ref".into()),
        Some("counsel_reviewed") => Review::CounselReviewed(reference),
        _ => return Err("review.status must be draft or counsel_reviewed".into()),
    };
    Ok((id.to_string(), Entry { months, fixes, delivery, review }))
}

/// `YYYY-MM-DD`, as year, month and day; a day that the month has.
pub(crate) fn date(s: &str) -> Option<(i64, i64, i64)> {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = s.get(r)?;
        part.bytes().all(|c| c.is_ascii_digit()).then(|| part.parse().ok()).flatten()
    };
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let last = *days.get(usize::try_from(m - 1).ok()?)?;
    (y >= 1 && (1..=last).contains(&d)).then_some((y, m, d))
}

/// Whole months from `start` to `end`, a part of a month counting as one.
fn months_between(start: (i64, i64, i64), end: (i64, i64, i64)) -> i64 {
    let whole = (end.0 - start.0) * 12 + (end.1 - start.1);
    if end.2 > start.2 {
        whole + 1
    } else {
        whole
    }
}

/// Reads `lts.toml` of `ECO.REL.LTS`: `[policy] min_window_months` and the `[[line]]` entries with
/// `line`, `start`, `end` and `status`. Other fields are that node's and are not read.
pub fn parse_lts(bytes: &[u8]) -> Result<Lts, SupportError> {
    let doc = table(bytes, "the LTS policy")?;
    let Some(Value::Table(policy)) = doc.get("policy") else { return parse_error("the LTS policy needs [policy]") };
    let Some(min_window_months) = whole(policy.get("min_window_months"), 1, MAX_MONTHS) else {
        return parse_error(format!("[policy] min_window_months must be a whole number of 1 to {MAX_MONTHS}"));
    };
    let mut supported = BTreeMap::new();
    let mut names = BTreeSet::new();
    let none = Vec::new();
    let lines = match doc.get("line") {
        None => &none,
        Some(Value::Array(lines)) => lines,
        Some(_) => return parse_error("the LTS lines must be [[line]]"),
    };
    for (i, l) in lines.iter().enumerate() {
        let bad = |m: &str| SupportError::Parse(format!("LTS line {}: {m}", i + 1));
        let get = |k: &str| l.get(k).and_then(Value::as_str);
        let name = get("line").and_then(major_minor).ok_or_else(|| bad("line must be MAJOR.MINOR"))?;
        if !names.insert(name) {
            return Err(bad("is there twice"));
        }
        match get("status") {
            Some("supported") => {}
            Some("ended") => continue,
            _ => return Err(bad("status must be supported or ended")),
        }
        let (start, end) = (get("start").and_then(date), get("end").and_then(date));
        let (Some(start), Some(end)) = (start, end) else { return Err(bad("start and end must be YYYY-MM-DD")) };
        if end <= start {
            return Err(bad("must end after it starts"));
        }
        supported.insert(name, months_between(start, end));
    }
    Ok(Lts { min_window_months, supported })
}

/// Everything that is wrong, line by line.
pub fn check(support: &Support, apps: &BTreeSet<String>, lts: &Lts) -> Vec<SupportError> {
    let lines: BTreeSet<String> = apps.iter().cloned().chain(ALWAYS.map(String::from)).collect();
    let mut out = Vec::new();
    for line in &lines {
        let Some(e) = support.get(line) else {
            out.push(SupportError::Missing(line.clone()));
            continue;
        };
        if e.months < lts.min_window_months {
            let m = format!("{} months, and the LTS policy asks for at least {}", e.months, lts.min_window_months);
            out.push(SupportError::Short(line.clone(), m));
        }
        for ((major, minor), window) in lts.supported.iter().filter(|(_, w)| **w > e.months) {
            let m = format!("{} months, and the supported LTS line {major}.{minor} runs for {window}", e.months);
            out.push(SupportError::Short(line.clone(), m));
        }
        if e.review == Review::CounselReviewed(None) {
            out.push(SupportError::Reviewer(line.clone()));
        }
    }
    out.extend(support.keys().filter(|l| !lines.contains(*l)).map(|l| SupportError::Unknown(l.clone())));
    out
}

/// `SUPPORT.md`: a fixed text and one row for each product line. The texts have nothing that
/// Markdown makes something of ([`parse_support`] refuses it), so they go in as they are.
pub fn render(support: &Support) -> String {
    let mut out = String::from(
        "# Support periods and security updates\n\n\
         <!-- Written by `cargo xtask qual cra support` from `compliance/cra/support.toml`. Do not edit. -->\n\n\
         For each product line: how long it gets security updates, which versions get them, and how they \
         reach you. The statements concern Regulation (EU) 2024/2847, Article 13. A statement marked \
         \"draft\" has not been reviewed by counsel and is not final.\n\n\
         | Product line | Security updates for | Versions that get fixes | How fixes are delivered | Review |\n\
         |---|---|---|---|---|\n",
    );
    for (line, e) in support {
        let review = if e.review.is_counsel_reviewed() { "reviewed by counsel" } else { "draft" };
        out.push_str(&format!("| `{line}` | {} months | {} | {} | {review} |\n", e.months, e.fixes, e.delivery));
    }
    out
}

/// `qual cra support`: checks, and writes `<out>/SUPPORT.md` when nothing is wrong. An old page is
/// removed first, so that it does not outlive a check that fails.
pub fn run(data: &Path, apps: &Path, lts: &Path, out: &Path) -> Result<usize, Vec<SupportError>> {
    let one = |e| vec![e];
    remove_files(out, &[PAGE_FILE]).map_err(|m| one(SupportError::Io(m)))?;
    let support = parse_support(&read(data).map_err(|m| one(SupportError::Io(m)))?).map_err(one)?;
    let apps = parse_app_ids(&read(apps).map_err(|m| one(SupportError::Io(m)))?).map_err(one)?;
    let lts = parse_lts(&read(lts).map_err(|m| one(SupportError::Io(m)))?).map_err(one)?;
    let errors = check(&support, &apps, &lts);
    if !errors.is_empty() {
        return Err(errors);
    }
    write_files(out, &[(PAGE_FILE, render(&support).into_bytes())]).map_err(|m| one(SupportError::Io(m)))?;
    Ok(support.len())
}

/// The command line after `qual cra support`. Exit 0: written; 1: a statement fails the check; 2: bad
/// usage, or an input or output that cannot be read or written.
pub fn cli(args: &[String]) -> ExitCode {
    let mut given: BTreeMap<&str, &str> = BTreeMap::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(name) = it.next() {
        let known = ["--data", "--apps", "--lts", "--out"].contains(&name);
        match it.next() {
            Some(value) if known && given.insert(name, value).is_none() => {}
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let path = |n: &str| given.get(n).map(Path::new);
    let (Some(data), Some(apps), Some(lts), Some(out)) = (path("--data"), path("--apps"), path("--lts"), path("--out"))
    else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(data, apps, lts, out) {
        Ok(n) => {
            println!("cra support: ok, {n} product lines");
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for e in &errors {
                println!("{e}");
            }
            ExitCode::from(errors.iter().map(SupportError::exit_code).max().unwrap_or(2))
        }
    }
}
