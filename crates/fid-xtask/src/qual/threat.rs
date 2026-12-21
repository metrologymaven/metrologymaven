//! `cargo xtask qual threat`: the threat register, its check and the public threat model (spec
//! node `QUAL.THREAT.REG`).
//!
//! The register is `security/threat/register.toml`:
//!
//! ```toml
//! schema = "qual-threat-register/1"
//!
//! [[threat]]
//! id = "TM-001"
//! area = "control_channel"             # one of AREAS
//! boundary = "Another program of the same computer to the app"
//! vector = "..."                       # how it would be done
//! residual = "low"                     # low, medium or high, with all controls in place
//! owner = "maintainers"
//! issue = "https://github.com/metrologymaven/metrologymaven/issues/1"  # needed for high
//! advisory = "FID-2027-0001"           # optional
//! embargoed = false                    # optional
//!
//! [[threat.controls]]
//! text = "The listener binds to loopback only."
//! node = "AUTO.CTRL.WIRE"
//! requirements = ["REQ-AUTO.CTRL.WIRE-001"]
//! ```
//!
//! `check` compares it with the spec tree and the feed of published advisories and writes
//! [`SUMMARY_FILE`]. `render` writes [`MODEL_FILE`]: the text of the preamble and the register for
//! people. An embargoed entry shows its ID, area and residual risk there and nothing else. An entry
//! that names an advisory which is not published has to be embargoed; `check` says so and `render`,
//! which does not read the feed, does not.
//!
//! Texts are plain: what Markdown or GitHub makes a link, a picture, a mention, a formula or markup of
//! is refused, so they can stand in the page as they are. Output is a pure function of the inputs (D0). Nothing is
//! written when a check fails. The tool uses no network and no clock.

pub mod review;
pub mod trigger;

use crate::qual::input::{read, remove_files, text, write_files};
use crate::rel::notes::{THREAT_FILE, THREAT_SCHEMA};
use crate::rel::sbom::REPO;
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use toml::{Table, Value};

/// The schema of the register.
pub const SCHEMA: &str = "qual-threat-register/1";
/// The schema of the feed of published advisories (`QUAL.VULN.ADVIS`).
pub const FEED_SCHEMA: &str = "qual-advisory-feed/1";
/// The summary that the release notes read.
pub const SUMMARY_FILE: &str = THREAT_FILE;
/// The public threat model.
pub const MODEL_FILE: &str = "MODEL.md";
/// The areas that need a threat each, with their names for people.
pub const AREAS: [(&str, &str); 10] = [
    ("mcp", "MCP servers and tools"),
    ("control_channel", "Control channel"),
    ("plugins_wasm", "Plugins and WASM components"),
    ("driver_hosts", "Driver hosts"),
    ("file_cad_import", "File and CAD import"),
    ("motion_approval", "Motion and its approval"),
    ("signing_keys", "Signing keys"),
    ("build_supply_chain", "Build and supply chain"),
    ("journal_admin_tamper", "Journal and local administrators"),
    ("export_controlled_data", "Export-controlled data"),
];
const LEVELS: [&str; 3] = ["low", "medium", "high"];
/// Longest text of a field, in characters.
pub const MAX_TEXT_CHARS: usize = 1000;
/// Deepest folder of a spec tree.
const MAX_FOLDERS: usize = 32;

pub const USAGE: &str = "usage: cargo xtask qual threat check --register <register.toml> --spec <dir> \
                         --advisories <feed.json> --out <dir>\n       \
                         cargo xtask qual threat render --register <register.toml> --preamble <md> --out <dir>";

/// Why a check fails. [`fmt::Display`] gives the line the tool prints.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThreatError {
    /// An input cannot be read as what it should be.
    Parse(String),
    /// An area without a threat.
    Area(&'static str),
    /// What is wrong with a field of an entry: entry, field, reason.
    Field(String, String, String),
    /// A requirement that the spec tree does not have under the named node: entry, ID.
    Req(String, String),
    /// A `high` entry without an issue.
    Issue(String),
    /// An entry about an advisory that is not published, in clear: entry, advisory.
    Leak(String, String),
    /// An output could not be written.
    Io(String),
}

impl ThreatError {
    /// 1 for a register that fails the check, 2 when there was nothing to check or to write to.
    pub fn exit_code(&self) -> u8 {
        match self {
            ThreatError::Parse(_) | ThreatError::Io(_) => 2,
            _ => 1,
        }
    }
}

impl fmt::Display for ThreatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThreatError::Parse(m) => write!(f, "THREAT-PARSE: {m}"),
            ThreatError::Area(a) => write!(f, "THREAT-AREA {a}: no entry for this area"),
            ThreatError::Field(e, field, m) => write!(f, "THREAT-FIELD {e} {field}: {m}"),
            ThreatError::Req(e, id) => write!(f, "THREAT-REQ {e} {id}: no node of the spec tree has this requirement"),
            ThreatError::Issue(e) => write!(f, "THREAT-ISSUE {e}: a high residual risk needs an issue"),
            ThreatError::Leak(e, a) => {
                write!(f, "THREAT-LEAK {e}: {a} is not published, so the entry must be embargoed")
            }
            ThreatError::Io(m) => write!(f, "THREAT-IO: {m}"),
        }
    }
}

/// One control against a threat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    pub text: String,
    /// The spec node that has the requirements.
    pub node: String,
    pub requirements: Vec<String>,
}

/// One entry of the register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Threat {
    pub id: String,
    /// Index in [`AREAS`].
    pub area: usize,
    pub boundary: String,
    pub vector: String,
    pub controls: Vec<Control>,
    /// Index in `low`, `medium`, `high`.
    pub residual: usize,
    pub owner: String,
    pub issue: Option<String>,
    pub advisory: Option<String>,
    pub embargoed: bool,
}

impl Threat {
    pub fn area(&self) -> &'static str {
        AREAS.get(self.area).map_or("", |a| a.0)
    }

    pub fn residual(&self) -> &'static str {
        LEVELS.get(self.residual).copied().unwrap_or("")
    }
}

/// Characters and strings from which Markdown or the pages of GitHub make something else than text.
pub(crate) const ACTIVE: [&str; 16] =
    ["`", "*", "[", "]", "<", ">", "\\", "|", "@", "#", "&", "://", "www.", "_", "~", "$"];

/// What else GitHub makes something of: `:name:` a picture, `GH-12` an issue, and the start of a
/// commit's hash a link to it.
pub(crate) fn is_reference(s: &str) -> bool {
    let picture = s.split(':').skip(1).any(|after| after.starts_with(|c: char| c.is_ascii_alphanumeric()));
    let mut words = s.split(|c: char| !c.is_ascii_alphanumeric());
    let commit = words.any(|w| {
        (7..=40).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_hexdigit()) && w.bytes().any(|b| b.is_ascii_digit())
    });
    let issue = s.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').any(|w| {
        let w = w.to_ascii_lowercase();
        w.strip_prefix("gh-").is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
    });
    picture || commit || issue
}

fn plain(v: Option<&Value>) -> Result<String, String> {
    let s = text(v, MAX_TEXT_CHARS)?;
    match ACTIVE.iter().find(|a| s.to_ascii_lowercase().contains(*a)) {
        Some(a) => Err(format!("must be plain text, without {a:?}")),
        None if is_reference(&s) => Err("must be plain text, without :name:, GH-1 or a hash".into()),
        None => Ok(s),
    }
}

fn digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_advisory(s: &str) -> bool {
    s.strip_prefix("FID-").and_then(|s| s.split_once('-')).is_some_and(|(y, n)| digits(y, 4) && digits(n, 4))
}

fn is_node(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
}

/// The node of a requirement ID: `REQ-AUTO.CTRL-001` belongs to `AUTO.CTRL`.
fn node_of(req: &str) -> Option<&str> {
    let (node, n) = req.strip_prefix("REQ-")?.rsplit_once('-')?;
    (is_node(node) && digits(n, 3)).then_some(node)
}

fn unknown(t: &Table, known: &[&str]) -> Vec<(String, String)> {
    t.keys().filter(|k| !known.contains(&k.as_str())).map(|k| (format!("{k:?}"), "unknown field".to_string())).collect()
}

type Wrong = Vec<(String, String)>;

/// `r`, or a default after its fault was added to `wrong`.
fn take<T: Default>(wrong: &mut Wrong, field: &str, r: Result<T, String>) -> T {
    r.unwrap_or_else(|m| {
        wrong.push((field.to_string(), m));
        T::default()
    })
}

fn optional(v: Option<&Value>, ok: impl Fn(&str) -> bool, form: &str) -> Result<Option<String>, String> {
    match v {
        None => Ok(None),
        Some(Value::String(s)) if ok(s) => Ok(Some(s.clone())),
        Some(_) => Err(format!("must be {form}")),
    }
}

fn choice(v: Option<&Value>, among: &[&str]) -> Result<usize, String> {
    v.and_then(Value::as_str)
        .and_then(|s| among.iter().position(|a| *a == s))
        .ok_or_else(|| format!("must be one of {}", among.join(", ")))
}

fn controls(v: Option<&Value>, wrong: &mut Wrong) -> Vec<Control> {
    let list = match v {
        Some(Value::Array(a)) if !a.is_empty() => a,
        _ => {
            wrong.push(("controls".into(), "must be a list of at least one control".into()));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for (i, v) in list.iter().enumerate() {
        let at = |field: &str| format!("controls[{}].{field}", i + 1);
        let Value::Table(t) = v else {
            wrong.push((at("").trim_end_matches('.').to_string(), "must be a table".into()));
            continue;
        };
        wrong.extend(unknown(t, &["text", "node", "requirements"]).into_iter().map(|(k, m)| (at(&k), m)));
        let said = take(wrong, &at("text"), plain(t.get("text")));
        let node = t.get("node").and_then(Value::as_str).filter(|n| is_node(n));
        let node =
            take(wrong, &at("node"), node.map(str::to_string).ok_or_else(|| "must be the ID of a spec node".into()));
        let requirements = match t.get("requirements") {
            Some(Value::Array(a)) if !a.is_empty() => {
                let ids: Option<Vec<String>> = a
                    .iter()
                    .map(|v| v.as_str().filter(|s| node_of(s) == Some(node.as_str())).map(str::to_string))
                    .collect();
                ids.ok_or_else(|| "each must be a requirement of the node".to_string())
            }
            _ => Err("must be a list of at least one requirement".into()),
        };
        // A node that is wrong itself would make each of its requirements wrong too.
        let requirements = if node.is_empty() { Vec::new() } else { take(wrong, &at("requirements"), requirements) };
        out.push(Control { text: said, node, requirements });
    }
    out
}

const KEYS: [&str; 10] =
    ["id", "area", "boundary", "vector", "controls", "residual", "owner", "issue", "advisory", "embargoed"];

fn threat(t: &Table, id: String) -> Result<Threat, Wrong> {
    let mut wrong = unknown(t, &KEYS);
    let w = &mut wrong;
    let issue = |s: &str| {
        let n = s.strip_prefix(REPO).and_then(|s| s.strip_prefix("/issues/"));
        n.is_some_and(|n| n.len() <= 9 && !n.starts_with('0') && digits(n, n.len().max(1)))
    };
    let embargoed = match t.get("embargoed") {
        None => Ok(false),
        Some(Value::Boolean(b)) => Ok(*b),
        Some(_) => Err("must be true or false".into()),
    };
    let out = Threat {
        id,
        area: take(w, "area", choice(t.get("area"), &AREAS.map(|a| a.0))),
        boundary: take(w, "boundary", plain(t.get("boundary"))),
        vector: take(w, "vector", plain(t.get("vector"))),
        controls: controls(t.get("controls"), w),
        residual: take(w, "residual", choice(t.get("residual"), &LEVELS)),
        owner: take(w, "owner", plain(t.get("owner"))),
        issue: take(w, "issue", optional(t.get("issue"), issue, &format!("an issue of {REPO}"))),
        advisory: take(w, "advisory", optional(t.get("advisory"), is_advisory, "an advisory ID, FID-YYYY-NNNN")),
        embargoed: take(w, "embargoed", embargoed),
    };
    if wrong.is_empty() {
        Ok(out)
    } else {
        Err(wrong)
    }
}

/// Reads the register, sorted by ID. All faults of all fields are given.
pub fn parse_register(bytes: &[u8]) -> Result<Vec<Threat>, Vec<ThreatError>> {
    let bad = |m: String| vec![ThreatError::Parse(format!("the register: {m}"))];
    let s = std::str::from_utf8(bytes).map_err(|e| bad(e.to_string()))?;
    let table: Table = s.parse().map_err(|e: toml::de::Error| bad(e.message().to_string()))?;
    if table.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(bad(format!("schema must be {SCHEMA:?}")));
    }
    if let Some(k) = table.keys().find(|k| !matches!(k.as_str(), "schema" | "threat")) {
        return Err(bad(format!("unknown field {k:?}")));
    }
    let entries = match table.get("threat") {
        None => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(bad("threat must be a list of tables".into())),
    };
    let (mut out, mut errors, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (i, v) in entries.iter().enumerate() {
        let place = format!("entry {}", i + 1);
        let Value::Table(t) = v else { return Err(bad(format!("{place} is no table"))) };
        let id = t.get("id").and_then(Value::as_str).filter(|s| s.strip_prefix("TM-").is_some_and(|n| digits(n, 3)));
        // Without an ID the other faults of the entry go by its place.
        let id = id.unwrap_or_else(|| {
            errors.push(ThreatError::Field(place.clone(), "id".into(), "must be TM-NNN".into()));
            &place
        });
        if !seen.insert(id.to_string()) {
            errors.push(ThreatError::Field(id.to_string(), "id".into(), "is there twice".into()));
        }
        match threat(t, id.to_string()) {
            Ok(t) => out.push(t),
            Err(w) => errors.extend(w.into_iter().map(|(field, m)| ThreatError::Field(id.to_string(), field, m))),
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// The requirements of every `NODE.md` under `dir`: the lines `- **REQ-<node>-NNN** …` outside of
/// fenced blocks. Links are not followed.
pub fn requirements(dir: &Path) -> Result<BTreeSet<String>, ThreatError> {
    let bad = |p: &Path, m: String| ThreatError::Parse(format!("the spec tree: {}: {m}", p.display()));
    let (mut out, mut found) = (BTreeSet::new(), false);
    let mut todo = vec![(dir.to_path_buf(), 0)];
    while let Some((folder, depth)) = todo.pop() {
        if depth > MAX_FOLDERS {
            return Err(bad(&folder, format!("more than {MAX_FOLDERS} folders deep")));
        }
        for entry in std::fs::read_dir(&folder).map_err(|e| bad(&folder, e.to_string()))? {
            let entry = entry.map_err(|e| bad(&folder, e.to_string()))?;
            let kind = entry.file_type().map_err(|e| bad(&entry.path(), e.to_string()))?;
            if kind.is_dir() {
                todo.push((entry.path(), depth + 1));
            } else if kind.is_file() && entry.file_name() == "NODE.md" {
                found = true;
                let bytes = read(&entry.path()).map_err(ThreatError::Parse)?;
                let text = String::from_utf8(bytes).map_err(|e| bad(&entry.path(), e.to_string()))?;
                let mut fenced = false;
                for line in text.lines() {
                    if line.trim_start().starts_with("```") {
                        fenced = !fenced;
                    }
                    let id = line.strip_prefix("- **").and_then(|l| l.split_once("**")).map(|(id, _)| id);
                    if let Some(id) = id.filter(|id| !fenced && node_of(id).is_some()) {
                        out.insert(id.to_string());
                    }
                }
            }
        }
    }
    if found {
        Ok(out)
    } else {
        Err(bad(dir, "no NODE.md".into()))
    }
}

/// The IDs of the published advisories.
pub fn parse_feed(bytes: &[u8]) -> Result<BTreeSet<String>, ThreatError> {
    let bad = |m: &str| ThreatError::Parse(format!("the advisories: {m}"));
    let CValue::Obj(feed) = parse_with_limits(bytes, bytes.len(), 16).map_err(|e| bad(&e.to_string()))? else {
        return Err(bad("not a JSON object"));
    };
    if !matches!(feed.get("schema"), Some(CValue::Str(s)) if s == FEED_SCHEMA) {
        return Err(bad(&format!("schema must be {FEED_SCHEMA:?}")));
    }
    let Some(CValue::Arr(list)) = feed.get("advisories") else { return Err(bad("advisories is not a list")) };
    let ids = list.iter().map(|a| match a {
        CValue::Obj(o) => match o.get("id") {
            Some(CValue::Str(id)) if is_advisory(id) => Ok(id.clone()),
            _ => Err(bad("an advisory has no id FID-YYYY-NNNN")),
        },
        _ => Err(bad("an advisory is not an object")),
    });
    ids.collect()
}

/// Every rule that needs more than one entry or another file (REQ-QUAL.THREAT.REG-001, -003, -004
/// and -007).
pub fn check(list: &[Threat], reqs: &BTreeSet<String>, published: &BTreeSet<String>) -> Vec<ThreatError> {
    let covered: BTreeSet<&str> = list.iter().map(Threat::area).collect();
    let mut errors: Vec<ThreatError> =
        AREAS.iter().filter(|(a, _)| !covered.contains(a)).map(|(a, _)| ThreatError::Area(a)).collect();
    for t in list {
        let missing = t.controls.iter().flat_map(|c| &c.requirements).filter(|r| !reqs.contains(*r));
        errors.extend(missing.map(|r| ThreatError::Req(t.id.clone(), r.clone())));
        if t.residual() == "high" && t.issue.is_none() {
            errors.push(ThreatError::Issue(t.id.clone()));
        }
        if let Some(a) = t.advisory.as_ref().filter(|a| !t.embargoed && !published.contains(*a)) {
            errors.push(ThreatError::Leak(t.id.clone(), a.clone()));
        }
    }
    errors
}

/// [`SUMMARY_FILE`] (REQ-QUAL.THREAT.REG-005) of the register with these bytes.
pub fn summary(register: &[u8], list: &[Threat]) -> Result<Vec<u8>, ThreatError> {
    let s = |t: &str| CValue::Str(t.to_string());
    let counts = LEVELS.iter().map(|l| {
        let n = list.iter().filter(|t| t.residual() == *l).count();
        // At most 1000 IDs of the form TM-NNN exist.
        (l.to_string(), CValue::Num(n as f64))
    });
    let high = list.iter().filter(|t| t.residual() == "high").map(|t| s(&t.id));
    let doc = CValue::Obj(BTreeMap::from([
        ("counts".to_string(), CValue::Obj(counts.collect())),
        ("high_ids".to_string(), CValue::Arr(high.collect())),
        ("register_sha256".to_string(), s(&digest_bytes(register).to_string())),
        ("schema".to_string(), s(THREAT_SCHEMA)),
    ]));
    to_canonical_bytes(&doc).map_err(|e| ThreatError::Parse(format!("canonical JSON: {e}")))
}

/// [`MODEL_FILE`]: `preamble` and the register. An embargoed entry shows no more than its ID, area
/// and residual risk (REQ-QUAL.THREAT.REG-006).
pub fn render(preamble: &str, list: &[Threat]) -> String {
    let mut s = format!("{}\n\n## Register\n\n", preamble.trim_end());
    s.push_str("| ID | Area | Residual risk |\n|---|---|---|\n");
    for t in list {
        let area = AREAS.get(t.area).map_or("", |a| a.1);
        s.push_str(&format!("| {} | {area} | {} |\n", t.id, t.residual()));
    }
    for t in list {
        let area = AREAS.get(t.area).map_or("", |a| a.1);
        s.push_str(&format!("\n### {}: {area}\n\n", t.id));
        if t.embargoed {
            s.push_str(&format!("- **Residual risk:** {}\n- Details follow when a fix is published.\n", t.residual()));
            continue;
        }
        s.push_str(&format!("- **Boundary:** {}\n- **Threat:** {}\n- **Controls:**\n", t.boundary, t.vector));
        for c in &t.controls {
            let ids: Vec<String> = c.requirements.iter().map(|r| format!("`{r}`")).collect();
            s.push_str(&format!("  - {} ({})\n", c.text, ids.join(", ")));
        }
        s.push_str(&format!("- **Residual risk:** {}\n- **Owner:** {}\n", t.residual(), t.owner));
        if let Some(issue) = &t.issue {
            s.push_str(&format!("- **Issue:** <{issue}>\n"));
        }
        if let Some(advisory) = &t.advisory {
            s.push_str(&format!("- **Advisory:** {advisory}\n"));
        }
    }
    s
}

fn one(e: ThreatError) -> Vec<ThreatError> {
    vec![e]
}

fn open(path: &Path) -> Result<Vec<u8>, Vec<ThreatError>> {
    read(path).map_err(|m| one(ThreatError::Parse(m)))
}

/// `qual threat check`. Gives the number of entries.
pub fn run_check(register: &Path, spec: &Path, advisories: &Path, out: &Path) -> Result<usize, Vec<ThreatError>> {
    remove_files(out, &[SUMMARY_FILE]).map_err(|m| one(ThreatError::Io(m)))?;
    let bytes = open(register)?;
    let published = parse_feed(&open(advisories)?).map_err(one)?;
    let reqs = requirements(spec).map_err(one)?;
    let list = parse_register(&bytes)?;
    let errors = check(&list, &reqs, &published);
    if !errors.is_empty() {
        return Err(errors);
    }
    let files = [(SUMMARY_FILE, summary(&bytes, &list).map_err(one)?)];
    write_files(out, &files).map_err(|m| one(ThreatError::Io(m)))?;
    Ok(list.len())
}

/// `qual threat render`. Gives the number of entries.
pub fn run_render(register: &Path, preamble: &Path, out: &Path) -> Result<usize, Vec<ThreatError>> {
    let list = parse_register(&open(register)?)?;
    let preamble = String::from_utf8(open(preamble)?)
        .map_err(|e| one(ThreatError::Parse(format!("{}: {e}", preamble.display()))))?;
    let files = [(MODEL_FILE, render(&preamble, &list).into_bytes())];
    write_files(out, &files).map_err(|m| one(ThreatError::Io(m)))?;
    Ok(list.len())
}

/// The command line after `qual threat`. Exit 0: written; 1: the register fails; 2: bad usage, an
/// input that cannot be read or an output that cannot be written.
pub fn cli(args: &[String]) -> ExitCode {
    let usage = || {
        eprintln!("{USAGE}\n{}\n{}", review::USAGE, trigger::USAGE);
        ExitCode::from(2)
    };
    let Some((verb, rest)) = args.split_first() else { return usage() };
    let names: &[&str] = match verb.as_str() {
        "check" => &["--register", "--spec", "--advisories", "--out"],
        "render" => &["--register", "--preamble", "--out"],
        "review-draft" | "review-check" => return review::cli(verb, rest),
        "trigger" => return trigger::cli(rest),
        _ => return usage(),
    };
    let mut given: BTreeMap<&str, PathBuf> = BTreeMap::new();
    let mut it = rest.iter();
    while let Some(name) = it.next() {
        let (true, Some(v)) = (names.contains(&name.as_str()), it.next()) else { return usage() };
        given.insert(name, PathBuf::from(v));
    }
    let get = |n: &str| given.get(n);
    // `names` lets no option of the other command through.
    let done = match (get("--register"), get("--spec"), get("--advisories"), get("--preamble"), get("--out")) {
        (Some(r), Some(spec), Some(a), _, Some(out)) => run_check(r, spec, a, out),
        (Some(r), _, _, Some(p), Some(out)) => run_render(r, p, out),
        _ => return usage(),
    };
    match done {
        Ok(n) => {
            println!("threat {verb}: ok, {n} entries");
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for e in &errors {
                println!("{e}");
            }
            ExitCode::from(errors.iter().map(ThreatError::exit_code).max().unwrap_or(2))
        }
    }
}
