//! `cargo xtask qual cra check-class` and `qual cra status`: the project's position under the EU
//! Cyber Resilience Act as fields that each carry a review, and the status file that closes the EU
//! venues of a release until counsel has reviewed it (spec node `QUAL.CRA.CLASS`).
//!
//! The record is `compliance/cra/classification.toml`:
//!
//! ```toml
//! schema = "qual-cra-class/1"
//! final = false
//!
//! [product_class]
//! value = "..."
//! status = "draft"                   # or "counsel_reviewed" with reviewer_ref and reviewed_on
//!
//! [role]
//! value = "..."
//! status = "counsel_reviewed"
//! reviewer_ref = "..."
//! reviewed_on = "2027-01-10"
//! ```
//!
//! The record stores what counsel concluded; nothing here draws a conclusion. `qual cra status`
//! writes `cra/status.json` (schema `qual-cra-status/1`), which gate `qual-cra` of
//! `ECO.REL.PROC.GATES` reads. That file says `counsel_reviewed` only for what is wholly reviewed:
//! a missing or unreadable input gives `draft` with a reason, never an error exit.
//!
//! The same inputs give the same bytes (D0); no clock, no network.

use crate::qual::cra::support::{date, parse_support, Review, ALWAYS};
use crate::qual::input::{read, remove_files, text, write_files};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use std::collections::BTreeMap;
use std::fmt;
use std::io::ErrorKind;
use std::path::Path;
use std::process::ExitCode;
use toml::{Table, Value};

/// The schema of the record.
pub const CLASS_SCHEMA: &str = "qual-cra-class/1";
/// The schema of the status file.
pub const STATUS_SCHEMA: &str = "qual-cra-status/1";
/// The status file, below `--out`.
pub const STATUS_FILE: &str = "cra/status.json";
/// The fields of the record, in this order.
pub const FIELDS: [&str; 2] = ["product_class", "role"];
/// Longest text of a field, in characters.
const MAX_TEXT_CHARS: usize = 200;
/// The status that counts.
const REVIEWED: &str = "counsel_reviewed";
const DRAFT: &str = "draft";

pub const USAGE: &str = "usage: cargo xtask qual cra check-class --class <toml>\n       \
                         cargo xtask qual cra status --support <toml> --class <toml> --out <dir>";

/// One field of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub value: String,
    pub reviewed: bool,
    /// The reference of counsel's review, such as a ticket or a letter.
    pub reviewer_ref: Option<String>,
    /// `YYYY-MM-DD`.
    pub reviewed_on: Option<String>,
}

impl Field {
    /// Reviewed, and with what names the review.
    fn whole(&self) -> bool {
        self.reviewed && self.reviewer_ref.is_some() && self.reviewed_on.is_some()
    }
}

/// The record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification {
    pub product_class: Field,
    pub role: Field,
    /// `final` of the file: the maintainers take the record as counsel's last word.
    pub is_final: bool,
}

impl Classification {
    fn fields(&self) -> [(&'static str, &Field); 2] {
        [(FIELDS[0], &self.product_class), (FIELDS[1], &self.role)]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClassError {
    /// The record cannot be read as what it should be.
    Parse(String),
    /// The record is final and the field is a draft.
    Final(String),
    /// The field says `counsel_reviewed` and does not name the review.
    Reviewer(String),
    Io(String),
}

impl ClassError {
    pub fn exit_code(&self) -> u8 {
        match self {
            ClassError::Final(_) | ClassError::Reviewer(_) => 1,
            ClassError::Parse(_) | ClassError::Io(_) => 2,
        }
    }
}

impl fmt::Display for ClassError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClassError::Parse(m) => write!(f, "CRA-CLASS-PARSE: {m}"),
            ClassError::Final(field) => {
                write!(f, "CRA-CLASS-FINAL({field}): the record is final and the field is a draft")
            }
            ClassError::Reviewer(field) => {
                write!(f, "CRA-CLASS-REVIEWER({field}): counsel_reviewed needs reviewer_ref and reviewed_on")
            }
            ClassError::Io(m) => write!(f, "CRA-CLASS-IO: {m}"),
        }
    }
}

fn parse_error<T>(m: impl Into<String>) -> Result<T, ClassError> {
    Err(ClassError::Parse(m.into()))
}

/// Reads the record. A field that says `counsel_reviewed` without its reference is read; [`check`]
/// names it.
pub fn parse_class(bytes: &[u8]) -> Result<Classification, ClassError> {
    let Ok(source) = std::str::from_utf8(bytes) else { return parse_error("the record is not UTF-8") };
    let doc: Table =
        source.parse().or_else(|e: toml::de::Error| parse_error(format!("the record: {}", e.message())))?;
    if let Some(k) = doc.keys().find(|k| !["schema", "final", FIELDS[0], FIELDS[1]].contains(&k.as_str())) {
        return parse_error(format!("the record has no field {k:?}"));
    }
    if doc.get("schema").and_then(Value::as_str) != Some(CLASS_SCHEMA) {
        return parse_error(format!("the record needs schema = \"{CLASS_SCHEMA}\""));
    }
    let Some(is_final) = doc.get("final").and_then(Value::as_bool) else {
        return parse_error("final must be true or false");
    };
    let field = |name: &str| parse_field(doc.get(name)).map_err(|m| ClassError::Parse(format!("{name}: {m}")));
    Ok(Classification { product_class: field(FIELDS[0])?, role: field(FIELDS[1])?, is_final })
}

fn parse_field(v: Option<&Value>) -> Result<Field, String> {
    let Some(Value::Table(t)) = v else { return Err("must be a table".into()) };
    if let Some(k) = t.keys().find(|k| !["value", "status", "reviewer_ref", "reviewed_on"].contains(&k.as_str())) {
        return Err(format!("there is no field {k:?}"));
    }
    let value = text(t.get("value"), MAX_TEXT_CHARS).map_err(|m| format!("value {m}"))?;
    let optional = |name: &str| match t.get(name) {
        None => Ok(None),
        v => text(v, MAX_TEXT_CHARS).map(Some).map_err(|m| format!("{name} {m}")),
    };
    let reviewer_ref = optional("reviewer_ref")?;
    let reviewed_on = optional("reviewed_on")?;
    if reviewed_on.as_deref().is_some_and(|d| date(d).is_none()) {
        return Err("reviewed_on must be a day like 2027-01-10".into());
    }
    let reviewed = match t.get("status").and_then(Value::as_str) {
        Some(DRAFT) if reviewer_ref.is_none() && reviewed_on.is_none() => false,
        Some(DRAFT) => return Err("a draft has no reviewer_ref and no reviewed_on".into()),
        Some(REVIEWED) => true,
        _ => return Err(format!("status must be {DRAFT} or {REVIEWED}")),
    };
    Ok(Field { value, reviewed, reviewer_ref, reviewed_on })
}

/// What is wrong with a record that can be read, field by field in the order of [`FIELDS`].
pub fn check(class: &Classification) -> Vec<ClassError> {
    let mut errors = Vec::new();
    for (name, field) in class.fields() {
        if field.reviewed && !field.whole() {
            errors.push(ClassError::Reviewer(name.to_string()));
        }
        if class.is_final && !field.reviewed {
            errors.push(ClassError::Final(name.to_string()));
        }
    }
    errors
}

/// An input of `qual cra status`: its bytes, or why there are none.
enum Input {
    Bytes(Vec<u8>),
    Missing,
    Unreadable,
}

/// The status file names no path and no message of the system: it is the same on every machine.
fn load(path: &Path) -> Input {
    match std::fs::metadata(path) {
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Input::Missing,
        _ => read(path).map_or(Input::Unreadable, Input::Bytes),
    }
}

/// One status of the file, with its reasons and the digest of its input.
struct Folded {
    reviewed: bool,
    reasons: Vec<String>,
    sha256: Option<String>,
}

fn fold(input: Input, name: &str, judge: impl Fn(&[u8]) -> Result<Vec<String>, String>) -> Folded {
    let bytes = match input {
        Input::Bytes(bytes) => bytes,
        Input::Missing => return Folded { reviewed: false, reasons: vec![format!("{name}: missing")], sha256: None },
        Input::Unreadable => {
            return Folded { reviewed: false, reasons: vec![format!("{name}: unreadable")], sha256: None };
        }
    };
    let reasons = judge(&bytes).unwrap_or_else(|m| vec![format!("unparsable: {m}")]);
    Folded {
        reviewed: reasons.is_empty(),
        reasons: reasons.into_iter().map(|r| format!("{name}: {r}")).collect(),
        sha256: Some(digest_bytes(&bytes).to_string()),
    }
}

/// Why the support statement is not wholly reviewed: a product line that is always there and has no
/// entry (so an empty statement is never reviewed), and each entry that is a draft or names no
/// review. Whether every app has an entry is for `qual cra support`, which runs first.
fn support_reasons(bytes: &[u8]) -> Result<Vec<String>, String> {
    let support = parse_support(bytes).map_err(|e| e.to_string())?;
    let missing = ALWAYS.iter().filter(|id| !support.contains_key(**id)).map(|id| format!("{id} has no entry"));
    let reviews = support.iter().filter_map(|(id, entry)| match &entry.review {
        Review::Draft => Some(format!("{id} is a draft")),
        Review::CounselReviewed(None) => Some(format!("{id} names no reviewer_ref")),
        Review::CounselReviewed(Some(_)) => None,
    });
    Ok(missing.chain(reviews).collect())
}

/// Why the record is not wholly reviewed: each field that is a draft or names no review, and a
/// record that is not final.
fn class_reasons(bytes: &[u8]) -> Result<Vec<String>, String> {
    let class = parse_class(bytes).map_err(|e| e.to_string())?;
    let mut reasons = Vec::new();
    for (name, field) in class.fields() {
        if !field.reviewed {
            reasons.push(format!("{name} is a draft"));
        } else if !field.whole() {
            reasons.push(format!("{name} names no reviewer_ref and reviewed_on"));
        }
    }
    if !class.is_final {
        reasons.push("not final".into());
    }
    Ok(reasons)
}

/// The bytes of `cra/status.json` for these inputs.
pub fn status(support: &Path, class: &Path) -> Result<(Vec<u8>, bool, bool), String> {
    let support = fold(load(support), "support", support_reasons);
    let class = fold(load(class), "classification", class_reasons);
    let word = |reviewed: bool| CValue::Str(if reviewed { REVIEWED } else { DRAFT }.into());
    let digest = |d: &Option<String>| d.clone().map_or(CValue::Null, CValue::Str);
    let reasons = support.reasons.iter().chain(&class.reasons).map(|r| CValue::Str(r.clone())).collect();
    let doc = CValue::Obj(BTreeMap::from([
        ("class_sha256".to_string(), digest(&class.sha256)),
        ("classification_status".to_string(), word(class.reviewed)),
        ("reasons".to_string(), CValue::Arr(reasons)),
        ("schema".to_string(), CValue::Str(STATUS_SCHEMA.into())),
        ("support_sha256".to_string(), digest(&support.sha256)),
        ("support_status".to_string(), word(support.reviewed)),
    ]));
    let bytes = to_canonical_bytes(&doc).map_err(|e| format!("canonical JSON: {e}"))?;
    Ok((bytes, support.reviewed, class.reviewed))
}

/// The options of a command line: each name once, each with a value, all of them given.
fn options<'a>(args: &'a [String], names: &[&str]) -> Option<BTreeMap<&'a str, &'a str>> {
    let mut given = BTreeMap::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(name) = it.next() {
        let value = it.next()?;
        if !names.contains(&name) || given.insert(name, value).is_some() {
            return None;
        }
    }
    (given.len() == names.len()).then_some(given)
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// The command line after `qual cra check-class`. Exit 0: the record is in order; 1: it is final
/// with a draft field, or a review is not named; 2: bad usage, or a record that cannot be read.
pub fn check_cli(args: &[String]) -> ExitCode {
    let Some(given) = options(args, &["--class"]) else { return usage() };
    let class = given.get("--class").map(Path::new).unwrap_or(Path::new(""));
    let errors = match read(class).map_err(ClassError::Io).and_then(|b| parse_class(&b)) {
        Ok(record) => check(&record),
        Err(e) => vec![e],
    };
    for e in &errors {
        println!("{e}");
    }
    match errors.iter().map(ClassError::exit_code).max() {
        None => {
            println!("cra check-class: ok");
            ExitCode::SUCCESS
        }
        Some(code) => ExitCode::from(code),
    }
}

/// The command line after `qual cra status`. Exit 0: written, whatever the inputs say; 2: bad usage,
/// or the file cannot be written.
pub fn status_cli(args: &[String]) -> ExitCode {
    let Some(given) = options(args, &["--support", "--class", "--out"]) else { return usage() };
    let path = |n: &str| given.get(n).map(Path::new).unwrap_or(Path::new(""));
    // A file of an earlier run must not stand for a run whose file cannot be written.
    let written = remove_files(path("--out"), &[STATUS_FILE])
        .and_then(|()| status(path("--support"), path("--class")))
        .and_then(|(bytes, s, c)| write_files(path("--out"), &[(STATUS_FILE, bytes)]).map(|()| (s, c)));
    match written {
        Ok((s, c)) => {
            let word = |reviewed: bool| if reviewed { REVIEWED } else { DRAFT };
            println!("cra status: support_status {}, classification_status {}", word(s), word(c));
            ExitCode::SUCCESS
        }
        Err(m) => {
            println!("{}", ClassError::Io(m));
            ExitCode::from(2)
        }
    }
}
