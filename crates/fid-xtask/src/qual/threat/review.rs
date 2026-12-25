//! `cargo xtask qual threat review-draft` and `review-check`: the record of the threat-model review
//! before the first release of each `MAJOR.MINOR` (spec node `QUAL.THREAT.REVIEW`).
//!
//! The record is `security/threat/reviews/<MAJOR.MINOR>.toml`:
//!
//! ```toml
//! schema = "qual-threat-review/1"
//! minor = "1.4"
//! reviewer = "ada"                     # a maintainer, and not the author of the pull request
//! pr_author = "grace"
//! register_sha256 = "sha256:..."       # the register that was reviewed
//! changed_areas = ["mcp"]
//! added = ["TM-011"]
//! changed = ["TM-004"]
//! closed = []
//! notes = ""
//!
//! [previous]                           # not there for the first review of all
//! minor = "1.3"
//! register_sha256 = "sha256:..."
//! ```
//!
//! The tool works out the lists from the registers of the two reviews, so a reviewer confirms them
//! and does not copy them. `review-draft` leaves `reviewer` and `pr_author` empty, and
//! `review-check` refuses a record in which either is empty or no single account name. The records
//! of all reviews lie in one folder: `previous` has to be the record of the greatest earlier
//! `MAJOR.MINOR` there, signed, and about the register that `--previous-register` gives. The check
//! proves that the record fits the registers and names a person who may review. It cannot prove
//! that anybody read the model.
//!
//! The same inputs give the same bytes (D0); no network, no clock.

use super::{open, parse_register, Threat, ThreatError, AREAS};
use crate::bots::block::parse_maintainers;
use crate::qual::input::{text, write_files};
use fid_canon::digest_bytes;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use toml::{Table, Value};

/// The schema of the record. The release gate `qual-threat` looks for it too.
pub const REVIEW_SCHEMA: &str = "qual-threat-review/1";
/// Longest note, in characters.
const MAX_NOTES_CHARS: usize = 2000;
/// Longest name of an account, in characters.
const MAX_NAME_CHARS: usize = 64;
/// Largest list of maintainers, in bytes, as for `ECO.CI.BOTS.BLOCK`.
const MAX_MAINTAINERS_BYTES: usize = 64 * 1024;

pub const USAGE: &str = "usage: cargo xtask qual threat review-draft --minor <MAJOR.MINOR> --register <register.toml> \
     [--previous <review.toml> --previous-register <register.toml>] --out <dir>\n       \
     cargo xtask qual threat review-check --record <review.toml> --register <register.toml> \
     [--previous-register <register.toml>] --maintainers <txt> --pr-author <account>";

/// Why there is no draft, or why a record is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewError {
    /// An input cannot be read as what it should be.
    Parse(String),
    /// A field of the record that does not fit the registers or the call, and why.
    Mismatch(&'static str, String),
    /// The reviewer may not review this.
    Reviewer(String),
    /// The draft could not be written.
    Io(String),
}

impl ReviewError {
    /// 1 for a record that fails the check, 2 when nothing could be checked or written.
    pub fn exit_code(&self) -> u8 {
        match self {
            ReviewError::Parse(_) | ReviewError::Io(_) => 2,
            ReviewError::Mismatch(..) | ReviewError::Reviewer(_) => 1,
        }
    }
}

impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReviewError::Parse(m) => write!(f, "REVIEW-PARSE: {m}"),
            ReviewError::Mismatch(field, m) => write!(f, "REVIEW-MISMATCH({field}): {m}"),
            ReviewError::Reviewer(m) => write!(f, "REVIEW-REVIEWER: {m}"),
            ReviewError::Io(m) => write!(f, "REVIEW-IO: {m}"),
        }
    }
}

/// `MAJOR.MINOR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Minor(pub u32, pub u32);

impl Minor {
    /// Two numbers of at most nine digits, without a zero in front.
    pub fn parse(s: &str) -> Option<Minor> {
        let number = |s: &str| {
            let plain = (1..=9).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
            (plain && (s == "0" || !s.starts_with('0'))).then(|| s.parse().ok()).flatten()
        };
        let (major, minor) = s.split_once('.')?;
        Some(Minor(number(major)?, number(minor)?))
    }
}

impl fmt::Display for Minor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.0, self.1)
    }
}

/// A review and the register it was about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    pub minor: Minor,
    /// `sha256:<hex>` of the file.
    pub register_sha256: String,
}

/// What changed between two registers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    /// In the order of [`AREAS`].
    pub changed_areas: Vec<String>,
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub closed: Vec<String>,
}

/// The record of one review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub now: Point,
    pub reviewer: String,
    pub pr_author: String,
    pub previous: Option<Point>,
    pub diff: Diff,
    pub notes: String,
}

/// Compares two registers by ID. An entry is changed when anything but its owner and its issue
/// differs: those two say who works on it and not what the threat is.
pub fn diff(before: &[Threat], after: &[Threat]) -> Diff {
    let by_id = |list: &[Threat]| -> BTreeMap<String, Threat> {
        let plain = |t: &Threat| Threat { owner: String::new(), issue: None, ..t.clone() };
        list.iter().map(|t| (t.id.clone(), plain(t))).collect()
    };
    let (old, new) = (by_id(before), by_id(after));
    let mut out = Diff::default();
    let mut areas = BTreeSet::new();
    for (id, t) in &new {
        match old.get(id) {
            Some(o) if o == t => continue,
            Some(o) => {
                // An entry that moved to another area touches both.
                areas.insert(o.area);
                out.changed.push(id.clone());
            }
            None => out.added.push(id.clone()),
        }
        areas.insert(t.area);
    }
    for (id, t) in old.iter().filter(|(id, _)| !new.contains_key(*id)) {
        areas.insert(t.area);
        out.closed.push(id.clone());
    }
    out.changed_areas = areas.iter().filter_map(|i| AREAS.get(*i)).map(|a| a.0.to_string()).collect();
    out
}

impl Review {
    /// Reads a record.
    pub fn parse(bytes: &[u8]) -> Result<Review, ReviewError> {
        let bad = |m: String| ReviewError::Parse(format!("the record: {m}"));
        let source = std::str::from_utf8(bytes).map_err(|e| bad(e.to_string()))?;
        let doc: Table = source.parse().map_err(|e: toml::de::Error| bad(e.message().to_string()))?;
        if doc.get("schema").and_then(Value::as_str) != Some(REVIEW_SCHEMA) {
            return Err(bad(format!("schema must be {REVIEW_SCHEMA:?}")));
        }
        const FIELDS: [&str; 11] = [
            "schema",
            "minor",
            "reviewer",
            "pr_author",
            "register_sha256",
            "changed_areas",
            "added",
            "changed",
            "closed",
            "notes",
            "previous",
        ];
        if let Some(k) = doc.keys().find(|k| !FIELDS.contains(&k.as_str())) {
            return Err(bad(format!("unknown field {k:?}")));
        }
        let list = |name: &str| -> Result<Vec<String>, ReviewError> {
            let items = doc.get(name).and_then(Value::as_array);
            let all = items.and_then(|a| a.iter().map(|v| v.as_str().map(str::to_string)).collect());
            all.ok_or_else(|| bad(format!("{name} must be a list of texts")))
        };
        // Empty in a draft.
        let name = |field: &str| match doc.get(field) {
            Some(Value::String(s)) if s.is_empty() => Ok(String::new()),
            v => text(v, MAX_NAME_CHARS).map_err(|m| bad(format!("{field} {m}"))),
        };
        let notes = match doc.get("notes") {
            Some(Value::String(s)) if s.chars().count() <= MAX_NOTES_CHARS => s.clone(),
            _ => return Err(bad(format!("notes must be a text of at most {MAX_NOTES_CHARS} characters"))),
        };
        let previous = match doc.get("previous") {
            None => None,
            Some(Value::Table(t)) if t.len() == 2 => Some(point(t).map_err(|m| bad(format!("previous: {m}")))?),
            Some(_) => return Err(bad("previous must have minor and register_sha256, and nothing else".into())),
        };
        Ok(Review {
            now: point(&doc).map_err(bad)?,
            reviewer: name("reviewer")?,
            pr_author: name("pr_author")?,
            previous,
            diff: Diff {
                changed_areas: list("changed_areas")?,
                added: list("added")?,
                changed: list("changed")?,
                closed: list("closed")?,
            },
            notes,
        })
    }

    /// The draft: the record without reviewer, author and notes.
    pub fn draft(now: Point, previous: Option<Point>, diff: Diff) -> Review {
        let empty = String::new;
        Review { now, reviewer: empty(), pr_author: empty(), previous, diff, notes: empty() }
    }

    /// The record as TOML, with the fields in one order. Only a draft is ever written, so every text
    /// is a number, an ID, an area or a digest and needs no escape.
    fn to_toml(&self) -> String {
        let list = |items: &[String]| items.iter().map(|i| format!("{i:?}")).collect::<Vec<_>>().join(", ");
        let mut out = format!(
            "schema = \"{REVIEW_SCHEMA}\"\nminor = \"{}\"\nreviewer = \"\"\npr_author = \"\"\nregister_sha256 = \"{}\"\n",
            self.now.minor, self.now.register_sha256
        );
        let d = &self.diff;
        for (name, items) in
            [("changed_areas", &d.changed_areas), ("added", &d.added), ("changed", &d.changed), ("closed", &d.closed)]
        {
            out.push_str(&format!("{name} = [{}]\n", list(items)));
        }
        out.push_str("notes = \"\"\n");
        if let Some(p) = &self.previous {
            out.push_str(&format!(
                "\n[previous]\nminor = \"{}\"\nregister_sha256 = \"{}\"\n",
                p.minor, p.register_sha256
            ));
        }
        out
    }
}

fn point(t: &Table) -> Result<Point, String> {
    let minor = t.get("minor").and_then(Value::as_str).and_then(Minor::parse);
    let sha = t.get("register_sha256").and_then(Value::as_str).filter(|s| {
        s.strip_prefix("sha256:")
            .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    });
    Ok(Point {
        minor: minor.ok_or("minor must be MAJOR.MINOR")?,
        register_sha256: sha.ok_or("register_sha256 must be sha256: and 64 hexadecimal digits")?.to_string(),
    })
}

/// A register and its digest.
struct Register {
    sha256: String,
    threats: Vec<Threat>,
}

/// All faults of a register, each as the line that `qual threat check` would print.
fn faults(errors: Vec<ThreatError>) -> ReviewError {
    ReviewError::Parse(errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
}

fn register(path: &Path) -> Result<Register, ReviewError> {
    let bytes = open(path).map_err(faults)?;
    Ok(Register { sha256: digest_bytes(&bytes).to_string(), threats: parse_register(&bytes).map_err(faults)? })
}

fn record(path: &Path) -> Result<Review, ReviewError> {
    Review::parse(&open(path).map_err(faults)?)
}

/// One account name: no space, no control character, printable ASCII.
pub fn is_account(s: &str) -> bool {
    (1..=MAX_NAME_CHARS).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}

/// The record of the greatest `MAJOR.MINOR` before `minor` in the folder of `path`, other than
/// `path` itself. Files that are not named `<MAJOR.MINOR>.toml` are not records.
fn earlier(path: &Path, minor: Minor) -> Result<Option<(Minor, PathBuf)>, ReviewError> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let io = |e: std::io::Error| ReviewError::Parse(format!("the folder of the record: {e}"));
    let own = path.file_name();
    let mut best: Option<(Minor, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let file = entry.map_err(io)?.path();
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(m) = name.strip_suffix(".toml").and_then(Minor::parse) else { continue };
        if file.file_name() != own && m < minor && best.as_ref().is_none_or(|(b, _)| m > *b) {
            best = Some((m, file));
        }
    }
    Ok(best)
}

/// `review-draft`: writes `<out>/<minor>.toml`. `previous` is the record of the review before and the
/// register it was about.
pub fn run_draft(
    minor: Minor,
    now: &Path,
    previous: Option<(&Path, &Path)>,
    out: &Path,
) -> Result<Review, ReviewError> {
    let now = register(now)?;
    let (point, before) = match previous {
        None => (None, Vec::new()),
        Some((review, old)) => {
            let (review, old) = (record(review)?, register(old)?);
            if review.reviewer.is_empty() {
                let m = format!("the review of {} is a draft that nobody signed", review.now.minor);
                return Err(ReviewError::Mismatch("previous", m));
            }
            if review.now.minor >= minor {
                return Err(ReviewError::Mismatch("minor", format!("{minor} is not after {}", review.now.minor)));
            }
            if review.now.register_sha256 != old.sha256 {
                let m = format!("the review of {} was about another register", review.now.minor);
                return Err(ReviewError::Mismatch("previous", m));
            }
            (Some(review.now), old.threats)
        }
    };
    let review = Review::draft(Point { minor, register_sha256: now.sha256 }, point, diff(&before, &now.threats));
    let name = format!("{minor}.toml");
    write_files(out, &[(&name, review.to_toml().into_bytes())]).map_err(ReviewError::Io)?;
    Ok(review)
}

/// `review-check`: everything that is wrong with a record.
pub fn run_check(
    path: &Path,
    now: &Path,
    previous: Option<&Path>,
    maintainers: &Path,
    pr_author: &str,
) -> Result<Review, Vec<ReviewError>> {
    let one = |e| vec![e];
    let review = record(path).map_err(one)?;
    let now = register(now).map_err(one)?;
    let before = previous.map(register).transpose().map_err(one)?;
    let bytes = open(maintainers).map_err(faults).map_err(one)?;
    if bytes.len() > MAX_MAINTAINERS_BYTES {
        return Err(one(ReviewError::Parse(format!("the maintainers: more than {MAX_MAINTAINERS_BYTES} bytes"))));
    }
    if !is_account(pr_author) {
        return Err(one(ReviewError::Parse(format!("--pr-author {pr_author:?} is no account name"))));
    }
    let list = String::from_utf8(bytes).map_err(|e| one(ReviewError::Parse(format!("the maintainers: {e}"))))?;
    let maintainers = parse_maintainers(&list).map_err(|m| one(ReviewError::Parse(m)))?;

    let mut errors = Vec::new();
    let mut wrong = |field, m: String| errors.push(ReviewError::Mismatch(field, m));
    // The gate finds the record by its name.
    let name = format!("{}.toml", review.now.minor);
    if path.file_name().and_then(|n| n.to_str()) != Some(&name) {
        wrong("minor", format!("the file has to be called {name}"));
    }
    if review.now.register_sha256 != now.sha256 {
        wrong("register_sha256", format!("the register has {}", now.sha256));
    }
    // The record before, from the folder: the record cannot choose it.
    let before_record = match earlier(path, review.now.minor) {
        Ok(None) => None,
        Ok(Some((minor, file))) => match record(&file) {
            Ok(r) if r.now.minor == minor => Some(r),
            Ok(_) => {
                wrong("previous", format!("the record {minor}.toml says another MAJOR.MINOR"));
                None
            }
            Err(e) => {
                wrong("previous", format!("the record {minor}.toml cannot be read: {e}"));
                None
            }
        },
        Err(e) => return Err(vec![e]),
    };
    match (&review.previous, &before, &before_record) {
        (None, None, None) => {}
        (None, _, Some(r)) => wrong("previous", format!("is not there, but there is the review of {}", r.now.minor)),
        (None, Some(_), None) => wrong("previous", "is not there, but --previous-register is given".into()),
        (Some(_), None, _) => wrong("previous", "is there: give its register with --previous-register".into()),
        (Some(p), Some(_), _) if p.minor >= review.now.minor => {
            wrong("previous", format!("{} is not before {}", p.minor, review.now.minor));
        }
        (Some(p), Some(_), None) => wrong("previous", format!("there is no record of {} beside this one", p.minor)),
        (Some(p), Some(old), Some(r)) => {
            if p.minor != r.now.minor {
                wrong("previous", format!("is {}, and the review before is that of {}", p.minor, r.now.minor));
            } else if r.reviewer.is_empty() {
                wrong("previous", format!("the review of {} is a draft that nobody signed", r.now.minor));
            } else if p.register_sha256 != r.now.register_sha256 {
                wrong("previous", format!("the review of {} was about {}", r.now.minor, r.now.register_sha256));
            } else if old.sha256 != r.now.register_sha256 {
                wrong(
                    "previous",
                    format!("--previous-register has {}, not the register of {}", old.sha256, r.now.minor),
                );
            }
        }
    }
    let right = diff(before.as_ref().map_or(&[], |r| r.threats.as_slice()), &now.threats);
    let d = &review.diff;
    for (field, said, is) in [
        ("changed_areas", &d.changed_areas, &right.changed_areas),
        ("added", &d.added, &right.added),
        ("changed", &d.changed, &right.changed),
        ("closed", &d.closed, &right.closed),
    ] {
        if said != is {
            wrong(field, format!("has to be [{}]", is.join(", ")));
        }
    }
    // The names of accounts do not differ by case alone.
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if !is_account(&review.pr_author) {
        wrong("pr_author", format!("{:?} is no account name", review.pr_author));
    } else if !same(&review.pr_author, pr_author) {
        wrong("pr_author", format!("is {:?}, and the pull request is by {pr_author:?}", review.pr_author));
    }
    if review.reviewer.is_empty() {
        errors.push(ReviewError::Reviewer("nobody is named".into()));
    } else if !is_account(&review.reviewer) {
        errors.push(ReviewError::Reviewer(format!("{:?} is no account name", review.reviewer)));
    } else if same(&review.reviewer, pr_author) || same(&review.reviewer, &review.pr_author) {
        errors.push(ReviewError::Reviewer(format!("{:?} wrote the pull request", review.reviewer)));
    } else if !maintainers.iter().any(|m| same(m, &review.reviewer)) {
        errors.push(ReviewError::Reviewer(format!("{:?} is no maintainer", review.reviewer)));
    }
    if errors.is_empty() {
        Ok(review)
    } else {
        Err(errors)
    }
}

/// The command line after `qual threat`, with the verb. Exit 0: written, or the record is right; 1:
/// the record is not right; 2: bad usage, or an input or output that cannot be read or written.
pub fn cli(verb: &str, args: &[String]) -> ExitCode {
    let done = match command(verb, args) {
        Some(done) => done,
        None => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for e in &errors {
                println!("{e}");
            }
            ExitCode::from(errors.iter().map(ReviewError::exit_code).max().unwrap_or(2))
        }
    }
}

/// `None`: bad usage.
fn command(verb: &str, args: &[String]) -> Option<Result<String, Vec<ReviewError>>> {
    let draft = verb == "review-draft";
    let names: &[&str] = if draft {
        &["--minor", "--register", "--previous", "--previous-register", "--out"]
    } else {
        &["--record", "--register", "--previous-register", "--maintainers", "--pr-author"]
    };
    let mut given: BTreeMap<&str, &str> = BTreeMap::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(name) = it.next() {
        let value = it.next()?;
        if !names.contains(&name) || given.insert(name, value).is_some() {
            return None;
        }
    }
    let get = |n: &str| given.get(n).copied();
    let path = |n: &str| get(n).map(PathBuf::from);
    let now = path("--register")?;
    let before = path("--previous-register");
    if draft {
        let (minor, out) = (Minor::parse(get("--minor")?)?, path("--out")?);
        let previous = path("--previous");
        let previous = match (&previous, &before) {
            (None, None) => None,
            (Some(review), Some(old)) => Some((review.as_path(), old.as_path())),
            _ => return None,
        };
        let done = run_draft(minor, &now, previous, &out).map_err(|e| vec![e]);
        return Some(done.map(|r| {
            let d = &r.diff;
            let counts = format!("{} added, {} changed, {} closed", d.added.len(), d.changed.len(), d.closed.len());
            format!("threat review-draft: {minor}: {counts}; add reviewer and pr_author")
        }));
    }
    let (record, maintainers, author) = (path("--record")?, path("--maintainers")?, get("--pr-author")?);
    let done = run_check(&record, &now, before.as_deref(), &maintainers, author);
    Some(done.map(|r| format!("threat review-check: {} ok", r.now.minor)))
}
