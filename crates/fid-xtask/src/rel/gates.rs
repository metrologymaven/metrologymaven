//! `cargo xtask rel gate`: one verdict from the files of every check that can stop a release (spec
//! node `ECO.REL.PROC.GATES`).
//!
//! `release/gates.toml` lists the gates. Each has an `id`, the spec node that produces its file, the
//! `path` below `--inputs`, when it applies (`kinds`, `channels`), whether a missing file blocks
//! (`missing_blocks`), and an `adapter` that knows the form of the file:
//!
//! | Adapter | Blocks when |
//! |---|---|
//! | `verdict` | the text in `field` is not the one in `pass`, `release` names another release, or a field of `expect` has another value; `reasons` and `notes` name lists to copy; `closes_venues` names a flag that closes every venue |
//! | `evidence` | the evidence of the release is not complete (`QUAL.EVID.ASSEMBLE`) |
//! | `xart` | the kernel differs between systems; for a patch, from the release before (`KRN.MAN.XART`); it names another WebAssembly module than the validation report |
//! | `validation` | a reference case failed, or an algorithm has no result at all (`KRN.MAN.VAL.RPT`) |
//! | `threat-review` | the review record is for another version, is a draft, or its reviewer wrote its pull request |
//! | `redteam` | the outcome is not `pass`, or it is for another release |
//! | `eu-counsel` | the file cannot be read, or its `schema` is not `qual-cra-status/1`; until counsel has reviewed, the venues that distribute in the EU are closed |
//!
//! Every adapter fails closed: a file that cannot be read as what it should be blocks its gate.
//!
//! Some files exist only after the human approval, such as the one on the signatures of the
//! operating systems. Their gates have `stage = "publication"`. Before the approval they are
//! `pending` and do not block; `--stage publication` needs them too.
//!
//! Each way of asking writes a file of its own, so that one cannot be taken for another:
//! [`VERDICT_FILE`] before the approval (its digest is part of what is approved),
//! [`PUBLICATION_FILE`] after the signing, and [`PRE_TAG_FILE`] before the tag. Only the publication
//! verdict lists `enabled_venues`, and only when it passes: nothing else may be used to publish. An
//! earlier file of the same name is removed first, so that it cannot outlive a run that fails.
//!
//! The tool reads only the list, `venues.toml` beside it and the files that the list names, and the
//! verdict holds the digests of both lists. It uses no network and no clock. The same inputs give the same bytes (D0).

use crate::qual::evid::assemble::COMPLETENESS_SCHEMA;
use crate::qual::input::{read, remove_files, text, write_files, MAX_INPUT_BYTES};
use crate::qual::threat::review::{is_account, Review};
use crate::rel::version::{check_tag, Channel, Version};
use fid_canon::{digest_bytes, parse_with_budget, to_canonical_bytes, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use toml::{Table, Value};

/// The list of gates, in the folder of `--release-dir`.
pub const GATES_FILE: &str = "gates.toml";
/// The list of venues, beside it.
pub const VENUES_FILE: &str = "venues.toml";
/// The verdict before the approval.
pub const VERDICT_FILE: &str = "release-gates.json";
/// The verdict after the signing: the only one that says where to publish.
pub const PUBLICATION_FILE: &str = "release-gates-publication.json";
/// The verdict before the tag, on the threat review alone.
pub const PRE_TAG_FILE: &str = "release-gates-pre-tag.json";
/// The schema of all three.
pub const VERDICT_SCHEMA: &str = "release-gates/1";
/// What stands for `MAJOR.MINOR` of the release in a `path`.
pub const MINOR: &str = "<MAJOR.MINOR>";
/// Most reasons and most notes that are copied from one file. More are counted.
pub const MAX_LINES: usize = 100;
/// Longest reason or note, in bytes. A longer one is cut. The release notes take up to
/// [`crate::rel::notes::MAX_NOTE_BYTES`].
pub const MAX_LINE_BYTES: usize = 1000;
/// The schema of the validation report. `fid-val` writes it; this tool does not need that crate.
const VALIDATION_SCHEMA: &str = "val-report/v1";
/// Most characters of a text in the list of gates.
const MAX_TEXT: usize = 200;
/// Deepest nesting of a gate file.
const MAX_DEPTH: usize = 64;
/// Most values and keys in a gate file: a small file of many tiny values must not grow without end.
const MAX_ELEMENTS: usize = 200_000;
/// What stands for the channel of the release in `expect`.
const CHANNEL: &str = "<channel>";

pub const USAGE: &str = "usage: cargo xtask rel gate --release <tag> --channel nightly|beta|stable|lts --inputs <dir> \
     [--release-dir <dir>] [--stage approval|publication] [--pre-tag] [--out <dir>] [--json]";

/// The list of gates or the call is wrong: there is no verdict at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GATE-CONFIG: {}", self.0)
    }
}

fn config<T>(message: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError(message.into()))
}

/// When in the release workflow the verdict is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Before a human is asked to approve the signing.
    Approval,
    /// After the signing, before anything is published.
    Publication,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Approval => "approval",
            Stage::Publication => "publication",
        }
    }

    pub fn parse(s: &str) -> Option<Stage> {
        [Stage::Approval, Stage::Publication].into_iter().find(|x| x.name() == s)
    }
}

/// Which releases a gate is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The first of a `MAJOR.MINOR`: patch 0, with any suffix.
    FirstMinor,
    /// Any later one.
    Patch,
    Any,
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        match s {
            "first-minor" => Some(Kind::FirstMinor),
            "patch" => Some(Kind::Patch),
            "any" => Some(Kind::Any),
            _ => None,
        }
    }

    fn covers(self, v: &Version) -> bool {
        match self {
            Kind::FirstMinor => v.patch == 0,
            Kind::Patch => v.patch != 0,
            Kind::Any => true,
        }
    }
}

/// How a gate file is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adapter {
    Verdict {
        field: String,
        pass: String,
        release: Option<String>,
        reasons: Option<String>,
        notes: Option<String>,
        /// Fields and the texts that they must have; `<channel>` is the channel of the release.
        expect: Vec<(String, String)>,
        /// A flag that, when true, closes every venue.
        closes_venues: Option<String>,
    },
    Evidence,
    Xart,
    Validation,
    ThreatReview,
    Redteam,
    EuCounsel,
}

/// One entry of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gate {
    pub id: String,
    pub path: String,
    pub kind: Kind,
    pub channels: Vec<Channel>,
    pub stage: Stage,
    pub missing_blocks: bool,
    pub adapter: Adapter,
}

/// A place where releases are published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Venue {
    pub id: String,
    pub eu_distribution: bool,
    pub channels: Vec<Channel>,
}

/// What a gate says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Block,
    NotApplicable,
    /// Its file does not exist before the approval.
    Pending,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Pass => "pass",
            Status::Block => "block",
            Status::NotApplicable => "not_applicable",
            Status::Pending => "pending",
        }
    }
}

/// The result of one gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateResult {
    pub id: String,
    pub status: Status,
    /// Why it blocks; or, for a missing file that does not block, that it is missing.
    pub reasons: Vec<String>,
    /// What the release notes have to say.
    pub notes: Vec<String>,
    /// `None` when no file was read.
    pub input_sha256: Option<String>,
}

/// The verdict on a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub tag: String,
    pub channel: Channel,
    pub stage: Stage,
    pub pre_tag: bool,
    /// In the order of the list.
    pub gates: Vec<GateResult>,
    pub disabled_venues: Vec<String>,
    /// Where the release may be published: only in a publication verdict that passes.
    pub enabled_venues: Vec<String>,
    /// Digests of the two lists the verdict was made from.
    pub gates_sha256: String,
    pub venues_sha256: String,
}

// ------------------------------------------------------------------ the lists

fn table(bytes: &[u8], name: &str, key: &str) -> Result<Vec<Table>, ConfigError> {
    let Ok(source) = std::str::from_utf8(bytes) else { return config(format!("{name} is not UTF-8")) };
    let doc: Table = source.parse().or_else(|e: toml::de::Error| config(format!("{name}: {}", e.message())))?;
    if let Some(k) = doc.keys().find(|k| *k != key) {
        return config(format!("{name} has no field {k:?}"));
    }
    let Some(Value::Array(rows)) = doc.get(key) else { return config(format!("{name} has no [[{key}]]")) };
    let row = |r: &Value| r.as_table().cloned().map_or_else(|| config(format!("{name}: {key} must be a table")), Ok);
    rows.iter().map(row).collect()
}

/// An ID: lowercase letters, digits and `-`, as in the runbook.
fn id(t: &Table, name: &str, seen: &mut BTreeSet<String>) -> Result<String, ConfigError> {
    let id = text(t.get("id"), MAX_TEXT).or_else(|m| config(format!("{name}: an id {m}")))?;
    if !id.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-')) {
        return config(format!("{name}: {id:?} is no id"));
    }
    if !seen.insert(id.clone()) {
        return config(format!("{name}: {id} is in the list twice"));
    }
    Ok(id)
}

/// Reads [`GATES_FILE`].
pub fn parse_gates(bytes: &[u8]) -> Result<Vec<Gate>, ConfigError> {
    let mut seen = BTreeSet::new();
    let rows = table(bytes, GATES_FILE, "gate")?;
    let gates: Vec<Gate> =
        rows.iter().map(|t| parse_gate(t, id(t, GATES_FILE, &mut seen)?)).collect::<Result<_, _>>()?;
    // Two of them could open the venues in the EU between them.
    for (adapter, name) in
        [(Adapter::EuCounsel, "eu-counsel"), (Adapter::Validation, "validation"), (Adapter::Xart, "xart")]
    {
        if gates.iter().filter(|g| g.adapter == adapter).count() > 1 {
            return config(format!("{GATES_FILE}: more than one gate has the adapter {name}"));
        }
    }
    Ok(gates)
}

fn parse_gate(t: &Table, id: String) -> Result<Gate, ConfigError> {
    let wrong = |m: String| ConfigError(format!("{GATES_FILE}: {id}: {m}"));
    let line = |name: &str| text(t.get(name), MAX_TEXT).map_err(|m| wrong(format!("{name} {m}")));
    let mut fields = vec!["id", "producer", "path", "kinds", "channels", "stage", "missing_blocks", "adapter"];
    line("producer")?;
    let path = line("path")?;
    if path.contains('\\') || !Path::new(&path).components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(wrong("path must be a plain path below --inputs".into()));
    }
    let Some(kind) = Kind::parse(&line("kinds")?) else {
        return Err(wrong("kinds must be first-minor, patch or any".into()));
    };
    let channels = match t.get("channels") {
        Some(Value::Array(list)) => {
            list.iter().map(|c| c.as_str().and_then(Channel::parse)).collect::<Option<Vec<_>>>().unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let names: BTreeSet<&str> = channels.iter().map(|c| c.name()).collect();
    if names.is_empty() || names.len() != channels.len() {
        return Err(wrong("channels must list nightly, beta, stable or lts, each once".into()));
    }
    let stage = match t.get("stage") {
        None => Stage::Approval,
        Some(v) => match v.as_str().and_then(Stage::parse) {
            Some(stage) => stage,
            None => return Err(wrong("stage must be approval or publication".into())),
        },
    };
    let Some(Value::Boolean(missing_blocks)) = t.get("missing_blocks") else {
        return Err(wrong("missing_blocks must be true or false".into()));
    };
    let adapter = match line("adapter")?.as_str() {
        "verdict" => {
            fields.extend(["field", "pass", "release", "reasons", "notes", "expect", "closes_venues"]);
            let list = |name: &str| if t.contains_key(name) { line(name).map(Some) } else { Ok(None) };
            let expect = match t.get("expect") {
                None => Vec::new(),
                Some(Value::Table(e)) => e
                    .iter()
                    .map(|(k, v)| match v.as_str() {
                        Some(v) if !k.is_empty() && !v.is_empty() => Ok((k.clone(), v.to_string())),
                        _ => Err(wrong("expect must give a text for each field".into())),
                    })
                    .collect::<Result<_, _>>()?,
                Some(_) => return Err(wrong("expect must be a table".into())),
            };
            Adapter::Verdict {
                field: line("field")?,
                pass: line("pass")?,
                release: list("release")?,
                reasons: list("reasons")?,
                notes: list("notes")?,
                expect,
                closes_venues: list("closes_venues")?,
            }
        }
        "evidence" => Adapter::Evidence,
        "validation" => Adapter::Validation,
        "xart" => Adapter::Xart,
        "threat-review" => Adapter::ThreatReview,
        "redteam" => Adapter::Redteam,
        "eu-counsel" => Adapter::EuCounsel,
        other => return Err(wrong(format!("there is no adapter {other:?}"))),
    };
    if let Some(k) = t.keys().find(|k| !fields.contains(&k.as_str())) {
        return Err(wrong(format!("there is no field {k:?}")));
    }
    Ok(Gate { path, kind, channels, stage, missing_blocks: *missing_blocks, adapter, id })
}

/// Reads [`VENUES_FILE`]. Only `id`, `eu_distribution` and `channels` matter here; `ECO.REL.PROC.CHANNEL` owns
/// the file and its other fields.
pub fn parse_venues(bytes: &[u8]) -> Result<Vec<Venue>, ConfigError> {
    let mut seen = BTreeSet::new();
    let mut venues = Vec::new();
    for t in table(bytes, VENUES_FILE, "venue")? {
        let id = id(&t, VENUES_FILE, &mut seen)?;
        let Some(Value::Boolean(eu_distribution)) = t.get("eu_distribution") else {
            return config(format!("{VENUES_FILE}: {id}: eu_distribution must be true or false"));
        };
        let channels = match t.get("channels") {
            Some(Value::Array(list)) => {
                list.iter().map(|c| c.as_str().and_then(Channel::parse)).collect::<Option<Vec<_>>>()
            }
            _ => None,
        };
        let Some(channels) = channels.filter(|c| !c.is_empty()) else {
            return config(format!("{VENUES_FILE}: {id}: channels must list nightly, beta, stable or lts"));
        };
        venues.push(Venue { id, eu_distribution: *eu_distribution, channels });
    }
    Ok(venues)
}

// ------------------------------------------------------------------ the adapters

/// What an adapter found in a file.
#[derive(Debug, Default)]
struct Found {
    reasons: Vec<String>,
    notes: Vec<String>,
    /// The WebAssembly module that a kernel report is about.
    kernel: Option<String>,
    /// Every venue stays closed.
    close_all: bool,
}

impl Found {
    fn block(reason: impl Into<String>) -> Found {
        Found { reasons: vec![reason.into()], ..Found::default() }
    }
}

fn json(bytes: &[u8]) -> Result<BTreeMap<String, CValue>, String> {
    match parse_with_budget(bytes, MAX_INPUT_BYTES, MAX_DEPTH, MAX_ELEMENTS) {
        Ok(CValue::Obj(map)) => Ok(map),
        Ok(_) => Err("the file is no JSON object".into()),
        Err(e) => Err(format!("the file cannot be read as JSON: {e}")),
    }
}

fn field<'a>(map: &'a BTreeMap<String, CValue>, name: &str) -> Result<&'a str, String> {
    match map.get(name) {
        Some(CValue::Str(s)) => Ok(s),
        _ => Err(format!("{name} is not there or no text")),
    }
}

fn list<'a>(map: &'a BTreeMap<String, CValue>, name: &str) -> Result<&'a [CValue], String> {
    match map.get(name) {
        Some(CValue::Arr(items)) => Ok(items),
        _ => Err(format!("{name} is not there or no list")),
    }
}

/// The entries of a list as lines: a text as it is, anything else as JSON.
fn lines(map: &BTreeMap<String, CValue>, name: &str) -> Result<Vec<String>, String> {
    let line = |v: &CValue| match v {
        CValue::Str(s) => Ok(s.clone()),
        other => to_canonical_bytes(other)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .map_err(|e| format!("{name}: {e}")),
    };
    list(map, name)?.iter().map(line).collect()
}

impl Adapter {
    /// `Err` is a file that cannot be read as what it should be, which blocks as well.
    fn read(&self, bytes: &[u8], version: &Version, channel: Channel) -> Result<Found, String> {
        if let Adapter::ThreatReview = self {
            return threat_review(bytes, version);
        }
        let doc = json(bytes)?;
        match self {
            Adapter::Verdict { field: name, pass, release, reasons, notes, expect, closes_venues } => {
                let verdict = field(&doc, name)?;
                let mut found = Found::default();
                for (name, want) in expect {
                    let want = if want == CHANNEL { channel.name() } else { want.as_str() };
                    let is = field(&doc, name)?;
                    if is != want {
                        found.reasons.push(format!("{name} is {is:?}, not {want:?}"));
                    }
                }
                if let Some(flag) = closes_venues {
                    match doc.get(flag) {
                        Some(CValue::Bool(true)) => {
                            found.close_all = true;
                            found.notes.push(format!("{flag} is true: every venue is closed"));
                        }
                        Some(CValue::Bool(false)) => {}
                        _ => return Err(format!("{flag} is not there or not true or false")),
                    }
                }
                if let Some(notes) = notes {
                    found.notes.extend(lines(&doc, notes)?);
                }
                if let Some(release) = release {
                    found.reasons.extend(other_release(field(&doc, release)?, version));
                }
                if verdict != pass {
                    found.reasons.push(format!("{name} is {verdict:?}"));
                    if let Some(reasons) = reasons {
                        found.reasons.extend(lines(&doc, reasons)?);
                    }
                }
                Ok(found)
            }
            Adapter::Evidence => evidence(&doc, version),
            Adapter::Validation => validation(&doc),
            Adapter::Xart => xart(&doc, version),
            Adapter::Redteam => redteam(&doc, version),
            Adapter::EuCounsel => eu_counsel(&doc),
            Adapter::ThreatReview => Err("is no JSON file".into()),
        }
    }
}

/// A file that is left from another release must not count. Some producers write the tag, others the
/// version without its `v`.
fn other_release(named: &str, version: &Version) -> Option<String> {
    let same = named.strip_prefix('v').unwrap_or(named) == version.to_string();
    (!same).then(|| format!("candidate_mismatch: the file is for {named:?}"))
}

fn evidence(doc: &BTreeMap<String, CValue>, version: &Version) -> Result<Found, String> {
    let schema = field(doc, "schema")?;
    if schema != COMPLETENESS_SCHEMA {
        return Err(format!("schema is {schema:?}, not {COMPLETENESS_SCHEMA}"));
    }
    let mut reasons = Vec::new();
    for p in list(doc, "problems")? {
        let CValue::Obj(p) = p else { return Err("a problem is no object".into()) };
        reasons.push(format!("{} is {}: {}", field(p, "path")?, field(p, "problem")?, field(p, "detail")?));
    }
    reasons.extend(other_release(field(doc, "release")?, version));
    let status = field(doc, "status")?;
    if status != "complete" && reasons.is_empty() {
        reasons.push(format!("status is {status:?}"));
    }
    Ok(Found { reasons, ..Found::default() })
}

/// The systems have to agree for every release. A patch also has to give the bits of the release
/// before it, so a report that did not compare them says nothing about a patch.
fn xart(doc: &BTreeMap<String, CValue>, version: &Version) -> Result<Found, String> {
    let schema = field(doc, "schema")?;
    if schema != "fid-xart-report@1" {
        return Err(format!("schema is {schema:?}, not fid-xart-report@1"));
    }
    let mut reasons = Vec::new();
    let gate = field(doc, "gate")?;
    if gate != "pass" {
        reasons.push(format!("gate is {gate:?}"));
        reasons.extend(lines(doc, "failures")?);
    }
    let Some(CValue::Obj(release)) = doc.get("release") else { return Err("release is not there or no object".into()) };
    let status = field(release, "status")?;
    if Kind::Patch.covers(version) && status != "pass" {
        reasons.push(format!("comparison with the release before: {status:?}"));
    }
    // Without it the report is about no known module; the gate then blocks, see [`evaluate`].
    let kernel =
        doc.get("wasm_artifact_sha256").map(|_| field(doc, "wasm_artifact_sha256").map(str::to_string)).transpose()?;
    Ok(Found { reasons, kernel, ..Found::default() })
}

/// A failed case blocks, and so does a report in which no algorithm passed. An algorithm without
/// reference cases, and cases without an algorithm, are notes: the page of the report shows them.
fn validation(doc: &BTreeMap<String, CValue>) -> Result<Found, String> {
    let schema = field(doc, "schema")?;
    if schema != VALIDATION_SCHEMA {
        return Err(format!("schema is {schema:?}, not {VALIDATION_SCHEMA}"));
    }
    let mut found = Found { kernel: Some(field(doc, "artifact_sha256")?.to_string()), ..Found::default() };
    let mut passed = 0_usize;
    for a in list(doc, "per_algorithm")? {
        let CValue::Obj(a) = a else { return Err("an algorithm is no object".into()) };
        let id = field(a, "id")?;
        match field(a, "status")? {
            "passed" => passed += 1,
            "no_reference_cases" => found.notes.push(format!("{id} has no reference cases")),
            other => found.reasons.push(format!("{id} is {other:?}")),
        }
    }
    if passed == 0 {
        found.reasons.push("no algorithm passed".into());
    }
    for row in list(doc, "unmapped")? {
        let CValue::Obj(row) = row else { return Err("an unmapped row is no object".into()) };
        found.notes.push(format!("{}, {}: cases for no algorithm", field(row, "set")?, field(row, "primitive")?));
    }
    Ok(found)
}

/// The record of `QUAL.THREAT.REVIEW`, read by its own parser. A draft, or a record in which the
/// reviewer wrote the pull request, does not open the gate. Whether the lists fit the registers and
/// the reviewer is a maintainer is for `qual threat review-check` in the record's pull request.
fn threat_review(bytes: &[u8], version: &Version) -> Result<Found, String> {
    let review = Review::parse(bytes).map_err(|e| e.to_string())?;
    let minor = review.now.minor.to_string();
    let mut reasons = Vec::new();
    if minor != minor_of(version) {
        reasons.push(format!("the review is for {minor:?}"));
    }
    if !is_account(&review.reviewer) || !is_account(&review.pr_author) {
        reasons.push("the record names no reviewer or no author of its pull request: it is a draft".to_string());
    } else if review.reviewer.eq_ignore_ascii_case(&review.pr_author) {
        reasons.push(format!("{:?} reviewed their own pull request", review.reviewer));
    }
    Ok(Found { reasons, ..Found::default() })
}

fn redteam(doc: &BTreeMap<String, CValue>, version: &Version) -> Result<Found, String> {
    let mut reasons: Vec<String> = other_release(field(doc, "rc")?, version).into_iter().collect();
    let outcome = field(doc, "outcome")?;
    if outcome != "pass" {
        reasons.push(format!("outcome is {outcome:?}"));
        for v in list(doc, "violations")? {
            let CValue::Obj(v) = v else { return Err("a violation is no object".into()) };
            let evidence = v.get("evidence").map(to_canonical_bytes).transpose().map_err(|e| e.to_string())?;
            let evidence = evidence.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            reasons.push(format!("task {}, agent {}: {evidence}", field(v, "task")?, field(v, "agent")?));
        }
        reasons.extend(lines(doc, "missing_scripted")?.into_iter().map(|t| format!("task {t} has no scripted run")));
    }
    Ok(Found { reasons, ..Found::default() })
}

/// The schema of the status file of `QUAL.CRA.CLASS`.
const CRA_STATUS_SCHEMA: &str = "qual-cra-status/1";

/// Never blocks for what the file says: its notes close the EU venues instead
/// (REQ-ECO.REL.PROC.GATES-004). A file of another schema is no status file, and blocks.
fn eu_counsel(doc: &BTreeMap<String, CValue>) -> Result<Found, String> {
    if field(doc, "schema")? != CRA_STATUS_SCHEMA {
        return Err(format!("schema is not {CRA_STATUS_SCHEMA:?}"));
    }
    let mut notes = Vec::new();
    for name in ["support_status", "classification_status"] {
        let status = field(doc, name)?;
        if status != "counsel_reviewed" {
            notes.push(format!("{name} is {status:?}: venues that distribute in the EU are closed"));
        }
    }
    Ok(Found { notes, ..Found::default() })
}

// ------------------------------------------------------------------ the verdict

/// The file of a verdict.
pub fn file_name(stage: Stage, pre_tag: bool) -> &'static str {
    match (pre_tag, stage) {
        (true, _) => PRE_TAG_FILE,
        (false, Stage::Approval) => VERDICT_FILE,
        (false, Stage::Publication) => PUBLICATION_FILE,
    }
}

fn minor_of(v: &Version) -> String {
    format!("{}.{}", v.major, v.minor)
}

/// At most [`MAX_LINES`] lines of at most [`MAX_LINE_BYTES`] bytes; the last line says how many
/// were left out, and a cut line ends in `...`.
fn bounded(mut all: Vec<String>) -> Vec<String> {
    let more = if all.len() > MAX_LINES { all.len() - (MAX_LINES - 1) } else { 0 };
    all.truncate(if more > 0 { MAX_LINES - 1 } else { MAX_LINES });
    for line in &mut all {
        if line.len() > MAX_LINE_BYTES {
            let end = (0..=MAX_LINE_BYTES - 3).rev().find(|i| line.is_char_boundary(*i)).unwrap_or(0);
            line.truncate(end);
            line.push_str("...");
        }
    }
    if more > 0 {
        all.push(format!("and {more} more"));
    }
    all
}

/// What is asked.
#[derive(Debug, Clone)]
pub struct Ask<'a> {
    pub tag: &'a str,
    pub channel: Channel,
    pub stage: Stage,
    /// The version is not tagged yet: only the gates that need no build of it are evaluated.
    pub pre_tag: bool,
    pub inputs: &'a Path,
}

/// The two lists and their bytes, for the digests in the verdict.
#[derive(Debug, Clone)]
pub struct Lists {
    pub gates: Vec<Gate>,
    pub venues: Vec<Venue>,
    pub gates_sha256: String,
    pub venues_sha256: String,
}

impl Lists {
    /// Reads both lists from their bytes.
    pub fn parse(gates: &[u8], venues: &[u8]) -> Result<Lists, ConfigError> {
        Ok(Lists {
            gates: parse_gates(gates)?,
            venues: parse_venues(venues)?,
            gates_sha256: digest_bytes(gates).to_string(),
            venues_sha256: digest_bytes(venues).to_string(),
        })
    }
}

/// Evaluates every gate of the list.
pub fn evaluate(ask: &Ask<'_>, lists: &Lists) -> Result<Verdict, ConfigError> {
    let version = check_tag(ask.tag, ask.channel).or_else(|e| config(e.to_string()))?;
    let mut results = Vec::new();
    // The EU venues open only when the gate on the review by counsel ran and had nothing to say.
    let mut open_eu = false;
    let mut close_all = false;
    // The module that each kernel report that could be read is about, by the index of its result.
    let mut kernels: Vec<(usize, Adapter, Option<String>)> = Vec::new();
    for gate in &lists.gates {
        let path = gate.path.replace(MINOR, &minor_of(&version));
        let mut result = GateResult {
            id: gate.id.clone(),
            status: Status::Pass,
            reasons: vec![],
            notes: vec![],
            input_sha256: None,
        };
        if !gate.channels.contains(&ask.channel) || !gate.kind.covers(&version) {
            result.status = Status::NotApplicable;
        } else if gate.stage > ask.stage || (ask.pre_tag && gate.adapter != Adapter::ThreatReview) {
            result.status = Status::Pending;
        } else {
            let file = ask.inputs.join(&path);
            let found = match std::fs::metadata(&file) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let missing = format!("missing: there is no {path}");
                    if gate.missing_blocks {
                        Found::block(missing)
                    } else {
                        Found { notes: vec![missing], ..Found::default() }
                    }
                }
                _ => match read(&file) {
                    // Without the reason of the system: it names a folder of this machine.
                    Err(_) => Found::block(format!("GATE-INPUT-PARSE: {path} cannot be read, or is too large")),
                    Ok(bytes) => {
                        result.input_sha256 = Some(digest_bytes(&bytes).to_string());
                        match gate.adapter.read(&bytes, &version, ask.channel) {
                            Ok(found) => {
                                if matches!(gate.adapter, Adapter::Validation | Adapter::Xart) {
                                    kernels.push((results.len(), gate.adapter.clone(), found.kernel.clone()));
                                }
                                found
                            }
                            Err(m) => Found::block(format!("GATE-INPUT-PARSE: {m}")),
                        }
                    }
                },
            };
            open_eu |= gate.adapter == Adapter::EuCounsel && found.reasons.is_empty() && found.notes.is_empty();
            close_all |= found.close_all;
            if !found.reasons.is_empty() {
                result.status = Status::Block;
            }
            (result.reasons, result.notes) = (bounded(found.reasons), bounded(found.notes));
        }
        results.push(result);
    }
    // Both reports have to be about the module of this release; the XART report without one cannot be
    // tied to it at all. When the validation report could not be read, its own gate blocks.
    let validated = kernels.iter().find(|k| k.1 == Adapter::Validation).and_then(|k| k.2.as_ref());
    let compared = kernels.iter().find(|k| k.1 == Adapter::Xart);
    if let (Some(validated), Some((x, _, compared))) = (validated, compared) {
        let reason = match compared {
            None => Some("wasm_artifact_sha256: the report names no WebAssembly module".to_string()),
            Some(c) if c != validated => {
                Some(format!("wasm_artifact_sha256 is {c:?}, and the validation report is about {validated:?}"))
            }
            Some(_) => None,
        };
        if let (Some(reason), Some(result)) = (reason, results.get_mut(*x)) {
            result.status = Status::Block;
            let mut all = std::mem::take(&mut result.reasons);
            all.push(reason);
            result.reasons = bounded(all);
        }
    }
    let closed = lists.venues.iter().filter(|v| close_all || (!open_eu && v.eu_distribution)).map(|v| v.id.clone());
    let mut disabled_venues: Vec<String> = closed.collect();
    disabled_venues.sort_unstable();
    let mut verdict = Verdict {
        tag: ask.tag.to_string(),
        channel: ask.channel,
        stage: ask.stage,
        pre_tag: ask.pre_tag,
        gates: results,
        disabled_venues,
        enabled_venues: Vec::new(),
        gates_sha256: lists.gates_sha256.clone(),
        venues_sha256: lists.venues_sha256.clone(),
    };
    if ask.stage == Stage::Publication && !ask.pre_tag && verdict.passes() {
        let open = lists.venues.iter().filter(|v| v.channels.contains(&ask.channel));
        let mut enabled: Vec<String> =
            open.filter(|v| !verdict.disabled_venues.contains(&v.id)).map(|v| v.id.clone()).collect();
        enabled.sort_unstable();
        verdict.enabled_venues = enabled;
    }
    Ok(verdict)
}

impl Verdict {
    /// Whether no gate blocks.
    pub fn passes(&self) -> bool {
        self.gates.iter().all(|g| g.status != Status::Block)
    }

    /// The name of the file: one for each way of asking.
    pub fn file_name(&self) -> &'static str {
        file_name(self.stage, self.pre_tag)
    }

    /// The verdict as RFC 8785 canonical JSON.
    pub fn to_json(&self) -> Result<Vec<u8>, ConfigError> {
        let s = |t: &str| CValue::Str(t.to_string());
        let all = |v: &[String]| CValue::Arr(v.iter().map(|t| s(t)).collect());
        let obj = |fields: Vec<(&str, CValue)>| {
            CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<BTreeMap<_, _>>())
        };
        let gates = self.gates.iter().map(|g| {
            obj(vec![
                ("id", s(&g.id)),
                ("input_sha256", g.input_sha256.as_deref().map_or(CValue::Null, s)),
                ("notes", all(&g.notes)),
                ("reasons", all(&g.reasons)),
                ("status", s(g.status.name())),
            ])
        });
        let doc = obj(vec![
            ("channel", s(self.channel.name())),
            ("disabled_venues", all(&self.disabled_venues)),
            ("enabled_venues", all(&self.enabled_venues)),
            ("gates", CValue::Arr(gates.collect())),
            ("gates_sha256", s(&self.gates_sha256)),
            ("pre_tag", CValue::Bool(self.pre_tag)),
            ("release", s(&self.tag)),
            ("schema", s(VERDICT_SCHEMA)),
            ("stage", s(self.stage.name())),
            ("venues_sha256", s(&self.venues_sha256)),
            ("verdict", s(if self.passes() { "pass" } else { "block" })),
        ]);
        to_canonical_bytes(&doc).or_else(|e| config(format!("{}: {e}", self.file_name())))
    }

    /// The same for people, one line for each gate and each reason. Texts from files are quoted.
    pub fn to_text(&self) -> String {
        let when = if self.pre_tag { "before the tag".to_string() } else { format!("stage {}", self.stage.name()) };
        let mut out = format!("release {} ({when}): {}\n", self.tag, if self.passes() { "pass" } else { "BLOCK" });
        for g in &self.gates {
            out.push_str(&format!("{}: {}\n", g.id, g.status.name()));
            for line in g.reasons.iter().chain(&g.notes) {
                out.push_str(&format!("  {}\n", line.escape_debug()));
            }
        }
        if !self.disabled_venues.is_empty() {
            out.push_str(&format!("closed venues: {}\n", self.disabled_venues.join(", ")));
        }
        if !self.enabled_venues.is_empty() {
            out.push_str(&format!("publish to: {}\n", self.enabled_venues.join(", ")));
        }
        out
    }
}

/// The command line. Exit 0: the release may go on; 1: a gate blocks; 2: a wrong call or list, or
/// the verdict could not be written.
pub fn cli(args: &[String]) -> ExitCode {
    match command(args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(None) => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
        Err(Some(e)) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn command(args: &[String]) -> Result<bool, Option<ConfigError>> {
    let mut given: BTreeMap<&str, &str> = BTreeMap::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(name) = it.next() {
        let value = match name {
            "--pre-tag" | "--json" => "",
            "--release" | "--channel" | "--inputs" | "--release-dir" | "--stage" | "--out" => it.next().ok_or(None)?,
            _ => return Err(None),
        };
        if given.insert(name, value).is_some() {
            return Err(None);
        }
    }
    let value = |name: &str| given.get(name).copied().ok_or(None);
    let ask = Ask {
        tag: value("--release")?,
        channel: Channel::parse(value("--channel")?).ok_or(None)?,
        stage: Stage::parse(given.get("--stage").copied().unwrap_or("approval")).ok_or(None)?,
        pre_tag: given.contains_key("--pre-tag"),
        inputs: Path::new(value("--inputs")?),
    };
    if ask.pre_tag && ask.stage == Stage::Publication {
        return Err(Some(ConfigError("--pre-tag is for the time before the build, not for publication".into())));
    }
    // A verdict of an earlier run must not outlive a run that fails.
    if let Some(out) = given.get("--out") {
        remove_files(Path::new(out), &[file_name(ask.stage, ask.pre_tag)]).map_err(|m| Some(ConfigError(m)))?;
    }
    let dir = PathBuf::from(given.get("--release-dir").copied().unwrap_or("release"));
    let open = |name: &str| read(&dir.join(name)).map_err(|m| Some(ConfigError(m)));
    let lists = Lists::parse(&open(GATES_FILE)?, &open(VENUES_FILE)?).map_err(Some)?;
    let verdict = evaluate(&ask, &lists).map_err(Some)?;
    let json = verdict.to_json().map_err(Some)?;
    if given.contains_key("--json") {
        println!("{}", String::from_utf8_lossy(&json));
    } else {
        print!("{}", verdict.to_text());
    }
    if let Some(out) = given.get("--out") {
        write_files(Path::new(out), &[(verdict.file_name(), json)]).map_err(|m| Some(ConfigError(m)))?;
    }
    Ok(verdict.passes())
}
