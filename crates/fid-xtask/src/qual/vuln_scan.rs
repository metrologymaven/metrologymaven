//! `cargo xtask qual vuln-scan`: which components have a known vulnerability, and whether a release
//! may go out with them (spec node `QUAL.SBOM.SCAN`).
//!
//! Below `--inputs`:
//!
//! - `sbom/*.spdx.json`: what the downloads are made of (`rel sbom`);
//! - `vex/statements.toml`: what we say about the findings ([`crate::qual::vex`]);
//! - `db/`: a copy of an advisory database, one OSV file for each advisory, with `db/meta.json`:
//!   `{"schema":"qual-advisory-db/1","source":"...","snapshot_time":"...","sha256":"sha256:..."}`.
//!   `sha256` is the digest of the lines `<sha256 of the file>  <name>\n` for every advisory file,
//!   sorted by the bytes of the name (`LC_ALL=C`), as `sha256sum` writes them. `snapshot_time` is
//!   `YYYY-MM-DDThh:mm:ssZ`.
//!
//! Output below `--out`: [`FINDINGS_FILE`] in every mode, and [`GATE_FILE`] in `release` mode, which
//! the release gate `qual-sbom` reads. Without a whole and fresh database a release is blocked.
//!
//! A critical finding is cleared by a statement `not_affected` or `fixed` that keeps the review
//! rules. Whatever cannot be evaluated counts as a finding.
//!
//! The same inputs give the same bytes (D0). The time is an argument; no clock, no network.

pub mod cvss;
pub mod osv;

use crate::qual::input::{read, remove_files, write_files, MAX_INPUT_BYTES};
use crate::qual::vex::{self, is_purl, Key, Moment, Statements, VexError, FINDINGS_SCHEMA};
use crate::rel::sbom::REPO;
use crate::rel::version::parse_tag;
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use osv::{Advisory, Hit};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::process::ExitCode;

/// The schema of `db/meta.json`.
pub const DB_SCHEMA: &str = "qual-advisory-db/1";
/// The schema of [`GATE_FILE`].
pub const GATE_SCHEMA: &str = "qual-sbom-gate/1";
/// Every finding, for `qual vex`.
pub const FINDINGS_FILE: &str = "sbom/findings.json";
/// The verdict for the release gate.
pub const GATE_FILE: &str = "sbom/vuln-gate.json";
const SBOM_SUFFIX: &str = ".spdx.json";
/// Oldest database for a release: 24 hours.
const MAX_AGE_SECONDS: i64 = 86_400;
const MAX_DEPTH: usize = 32;
/// More files than any database of one ecosystem has today.
const MAX_FILES: usize = 100_000;

pub const USAGE: &str =
    "usage: cargo xtask qual vuln-scan --mode pr|nightly --inputs <dir> --now <rfc3339> --out <dir>\n       \
     cargo xtask qual vuln-scan --mode release --rc <tag> --inputs <dir> --now <rfc3339> --out <dir>";

/// The band of a vulnerability, from the least to the worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    None,
    /// The advisory says nothing. It still needs a statement.
    Unknown,
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub fn name(self) -> &'static str {
        match self {
            Severity::None => "none",
            Severity::Unknown => "unknown",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
            Severity::Critical => "critical",
        }
    }

    /// The band of a CVSS 3 score in tenths.
    pub fn of_score(tenths: u32) -> Severity {
        match tenths {
            0 => Severity::None,
            1..=39 => Severity::Low,
            40..=69 => Severity::Medium,
            70..=89 => Severity::High,
            _ => Severity::Critical,
        }
    }
}

/// Why there is no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    /// A list of components is missing or cannot be read.
    Sbom(String),
    /// The database is missing, not whole, or cannot be read. A release is blocked instead.
    Db(String),
    /// The statements cannot be read.
    Vex(VexError),
    Config(String),
    Io(String),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScanError::Sbom(m) => write!(f, "SCAN-SBOM-PARSE: {m}"),
            ScanError::Db(m) => write!(f, "SCAN-DB-UNAVAILABLE: {m}"),
            ScanError::Vex(e) => write!(f, "{e}"),
            ScanError::Config(m) => write!(f, "SCAN-CONFIG: {m}"),
            ScanError::Io(m) => write!(f, "SCAN-IO: {m}"),
        }
    }
}

/// What the scan is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Pr,
    Nightly,
    /// The tag of the release candidate.
    Release(String),
}

/// Where the advisories come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotMeta {
    pub source: String,
    pub snapshot_time: String,
    pub sha256: String,
}

/// The database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub meta: SnapshotMeta,
    advisories: Vec<Advisory>,
}

/// A component that a known vulnerability is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub aliases: Vec<String>,
    pub severity: Severity,
    /// The CVSS 3 base score, in tenths.
    pub score: Option<u32>,
    /// The advisory or the version could not be evaluated.
    pub unclear: bool,
    /// Our statement, when it keeps the review rules.
    pub vex: Option<vex::Status>,
    /// [`vex::clears`]: the statement takes the finding out of the gate.
    pub cleared: bool,
}

impl Finding {
    /// Whether it stops a release.
    pub fn blocks(&self) -> bool {
        self.severity == Severity::Critical && !self.cleared
    }
}

/// The result of a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
    pub findings: BTreeMap<Key, Finding>,
    /// Components that the database cannot know: no package URL, or of another registry.
    pub unscanned: BTreeSet<String>,
    /// What stops a release, `db_stale` and `db_unavailable` first.
    pub reasons: Vec<String>,
    /// For a person; not in the gate file, whose text is the same for the same inputs.
    pub notes: Vec<String>,
}

/// The packages of the SBOMs and the digest of each file, by its name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Components {
    /// Package URLs.
    pub purls: BTreeSet<String>,
    /// Names of packages that have none.
    pub unnamed: BTreeSet<String>,
    pub sbom_sha256: BTreeMap<String, String>,
}

/// Reads every list of components in `dir`.
pub fn load_components(dir: &Path) -> Result<Components, ScanError> {
    let mut out = Components::default();
    for name in names(dir, SBOM_SUFFIX).map_err(ScanError::Sbom)? {
        let bytes = read(&dir.join(&name)).map_err(ScanError::Sbom)?;
        parse_sbom(&bytes, &mut out).map_err(|m| ScanError::Sbom(format!("{name}: {m}")))?;
        out.sbom_sha256.insert(name, digest_bytes(&bytes).to_string());
    }
    if out.sbom_sha256.is_empty() {
        return Err(ScanError::Sbom(format!("there is no sbom/*{SBOM_SUFFIX}")));
    }
    Ok(out)
}

/// The names of the files in `dir` that end in `suffix`, sorted.
fn names(dir: &Path, suffix: &str) -> Result<Vec<String>, String> {
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let name = entry.map_err(io)?.file_name();
        let name = name.to_str().ok_or_else(|| format!("{}: a file name is not UTF-8", dir.display()))?;
        if name.ends_with(suffix) {
            out.push(name.to_string());
        }
        if out.len() > MAX_FILES {
            return Err(format!("{}: more than {MAX_FILES} files", dir.display()));
        }
    }
    out.sort_unstable();
    Ok(out)
}

fn get<'a>(of: &'a CValue, name: &str) -> Option<&'a CValue> {
    match of {
        CValue::Obj(o) => o.get(name),
        _ => None,
    }
}

fn get_str<'a>(of: &'a CValue, name: &str) -> Option<&'a str> {
    match get(of, name) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

fn list<'a>(of: &'a CValue, name: &str) -> &'a [CValue] {
    match get(of, name) {
        Some(CValue::Arr(a)) => a,
        _ => &[],
    }
}

/// SPDX 2.3 JSON. The package that the document describes is the download itself.
fn parse_sbom(bytes: &[u8], out: &mut Components) -> Result<(), String> {
    let doc = parse_with_limits(bytes, MAX_INPUT_BYTES, MAX_DEPTH).map_err(|e| e.to_string())?;
    if get_str(&doc, "spdxVersion") != Some("SPDX-2.3") {
        return Err("is no SPDX 2.3 document".into());
    }
    let described: BTreeSet<&str> = list(&doc, "relationships")
        .iter()
        .filter(|r| get_str(r, "relationshipType") == Some("DESCRIBES"))
        .filter_map(|r| get_str(r, "relatedSpdxElement"))
        .collect();
    let packages = list(&doc, "packages");
    if packages.is_empty() {
        return Err("has no packages".into());
    }
    for package in packages {
        let (Some(id), Some(name)) = (get_str(package, "SPDXID"), get_str(package, "name")) else {
            return Err("has a package without SPDXID or name".into());
        };
        let mut purls = list(package, "externalRefs")
            .iter()
            .filter(|r| get_str(r, "referenceType") == Some("purl"))
            .map(|r| get_str(r, "referenceLocator").filter(|p| is_purl(p)))
            .peekable();
        if purls.peek().is_none() && !described.contains(id) {
            out.unnamed.insert(name.chars().take(100).collect());
        }
        for purl in purls {
            out.purls.insert(purl.ok_or_else(|| format!("{id} has a wrong package URL"))?.to_string());
        }
    }
    Ok(())
}

/// A package URL as the database names the package.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    Known {
        ecosystem: &'static str,
        name: String,
        version: String,
    },
    /// A crate of this repository. No registry has it.
    Own,
    Unknown,
}

fn place(purl: &str) -> Place {
    let (main, qualifiers) = purl.split_once(['?', '#']).unwrap_or((purl, ""));
    let parts = main.strip_prefix("pkg:cargo/").and_then(|r| r.split_once('@'));
    let Some((name, version)) = parts else { return Place::Unknown };
    if qualifiers == format!("repository_url={REPO}") {
        return Place::Own;
    }
    if qualifiers.contains("repository_url=") {
        return Place::Unknown;
    }
    match (decode(name), decode(version)) {
        (Some(name), Some(version)) => Place::Known { ecosystem: "crates.io", name, version },
        _ => Place::Unknown,
    }
}

/// `%2B` is `+`.
fn decode(s: &str) -> Option<String> {
    let mut parts = s.split('%');
    let mut out = parts.next()?.to_string();
    for part in parts {
        let code = part.get(..2).filter(|c| c.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let byte = u8::from_str_radix(code, 16).ok().filter(u8::is_ascii_graphic)?;
        out.push(char::from(byte));
        out.push_str(part.get(2..)?);
    }
    Some(out)
}

/// Reads the database. Nothing of it counts unless it is whole.
pub fn load_snapshot(dir: &Path) -> Result<Snapshot, String> {
    const META: &str = "meta.json";
    let doc = parse_with_limits(&read(&dir.join(META))?, MAX_INPUT_BYTES, MAX_DEPTH)
        .map_err(|e| format!("db/{META} cannot be read as JSON: {e}"))?;
    if get_str(&doc, "schema") != Some(DB_SCHEMA) {
        return Err(format!("db/{META} needs schema {DB_SCHEMA}"));
    }
    let field = |name: &str| {
        let text =
            get_str(&doc, name).filter(|s| (1..=200).contains(&s.len()) && s.bytes().all(|b| matches!(b, b' '..=b'~')));
        text.map(str::to_string).ok_or_else(|| format!("db/{META} has no {name}"))
    };
    let meta =
        SnapshotMeta { source: field("source")?, snapshot_time: field("snapshot_time")?, sha256: field("sha256")? };
    if Moment::parse(&meta.snapshot_time).is_none() {
        return Err(format!("db/{META}: snapshot_time must be like 2027-03-02T06:00:00Z"));
    }
    let mut lines = String::new();
    let mut advisories = Vec::new();
    let files = names(dir, ".json")?;
    for name in files.iter().filter(|n| *n != META) {
        let bytes = read(&dir.join(name))?;
        let digest = digest_bytes(&bytes).to_string();
        lines.push_str(&format!("{}  {name}\n", digest.strip_prefix("sha256:").unwrap_or(&digest)));
        advisories.extend(Advisory::parse(&bytes).map_err(|m| format!("db/{name} {m}"))?);
    }
    // Two files of one advisory: one finding would hide the other.
    let mut ids = BTreeSet::new();
    if let Some(twice) = advisories.iter().find(|a| !ids.insert(a.id.as_str())) {
        return Err(format!("db has {} twice", twice.id));
    }
    if advisories.is_empty() {
        return Err("db has no advisories".into());
    }
    let sha256 = digest_bytes(lines.as_bytes()).to_string();
    if sha256 != meta.sha256 {
        return Err(format!("the files of db have the digest {sha256}, and db/{META} says {}", meta.sha256));
    }
    Ok(Snapshot { meta, advisories })
}

/// Looks every component up. `statements` are ours; one that fails the review rules does not count.
pub fn scan(components: &Components, snapshot: &Snapshot, statements: &Statements, now: Moment) -> Scan {
    // By ecosystem and plain name, so that a component meets only the advisories about it.
    let mut index: BTreeMap<(&str, String), Vec<&Advisory>> = BTreeMap::new();
    for advisory in &snapshot.advisories {
        let names: BTreeSet<_> =
            advisory.affected.iter().map(|a| (a.ecosystem.as_str(), osv::plain(&a.name))).collect();
        for name in names {
            index.entry(name).or_default().push(advisory);
        }
    }
    let mut out = Scan {
        findings: BTreeMap::new(),
        unscanned: components.unnamed.clone(),
        reasons: Vec::new(),
        notes: Vec::new(),
    };
    for purl in &components.purls {
        let (ecosystem, name, version) = match place(purl) {
            Place::Known { ecosystem, name, version } => (ecosystem, name, version),
            Place::Own => continue,
            Place::Unknown => {
                out.unscanned.insert(purl.clone());
                continue;
            }
        };
        for key in [(ecosystem, osv::plain(&name)), (ecosystem, "*".to_string())] {
            for advisory in index.get(&key).into_iter().flatten() {
                let (hit, severity, score) = advisory.hit(ecosystem, &name, &version);
                if hit != Hit::No {
                    let finding = Finding {
                        aliases: advisory.aliases.clone(),
                        severity,
                        score,
                        unclear: hit == Hit::Unclear,
                        vex: None,
                        cleared: false,
                    };
                    out.findings.insert((advisory.id.clone(), purl.clone()), finding);
                }
            }
        }
    }
    let keys: BTreeSet<Key> = out.findings.keys().cloned().collect();
    let wrong: BTreeSet<Key> = vex::check(statements, &keys, now)
        .into_iter()
        .filter_map(|e| match e {
            VexError::Review(key, _) => Some(key),
            _ => None,
        })
        .collect();
    for (key, finding) in &mut out.findings {
        finding.vex = statements.get(key).filter(|_| !wrong.contains(key)).map(|s| s.status);
        // The one rule of QUAL.SBOM.VEX: the status and every review rule.
        finding.cleared = vex::clears(statements, key, now);
        if finding.unclear {
            out.notes.push(format!("SCAN-RANGE({}): {} could not be compared and counts as affected", key.0, key.1));
        }
        if finding.blocks() {
            out.reasons.push(format!("critical_finding: {} in {}", key.0, key.1));
        }
    }
    out
}

/// `db_stale` when the copy of the database is too old for a release, or from the future.
fn stale(meta: &SnapshotMeta, now: Moment) -> bool {
    let age = Moment::parse(&meta.snapshot_time).map(|t| now.instant.saturating_sub(t.instant));
    !age.is_some_and(|a| (0..=MAX_AGE_SECONDS).contains(&a))
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_string())
}

fn texts<'a>(list: impl IntoIterator<Item = &'a String>) -> CValue {
    CValue::Arr(list.into_iter().map(|t| s(t)).collect())
}

fn obj(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn json(doc: &CValue) -> Result<Vec<u8>, ScanError> {
    to_canonical_bytes(doc).map_err(|e| ScanError::Io(e.to_string()))
}

impl Scan {
    /// The findings, sorted by vulnerability and component.
    fn list(&self, source: &str) -> CValue {
        let findings = self.findings.iter().map(|((id, purl), f)| {
            let mut fields = vec![
                ("aliases", texts(&f.aliases)),
                ("purl", s(purl)),
                ("severity", s(f.severity.name())),
                ("source_db", s(source)),
                ("unclear", CValue::Bool(f.unclear)),
                ("vuln_id", s(id)),
            ];
            fields.extend(f.score.map(|t| ("score", s(&format!("{}.{}", t / 10, t % 10)))));
            fields.extend(f.vex.map(|v| ("vex_status", s(v.name()))));
            obj(fields)
        });
        CValue::Arr(findings.collect())
    }
}

/// Everything that a run read and found.
#[derive(Debug)]
pub struct Run {
    pub scan: Scan,
    /// Whether the release or the change may go on.
    pub pass: bool,
}

/// Reads the inputs, scans, and writes the files for `mode` to `out`.
pub fn run(mode: &Mode, inputs: &Path, checked_at: &str, out: &Path) -> Result<Run, ScanError> {
    // A verdict of an earlier run must not outlive a run that fails.
    remove_files(out, &[GATE_FILE, FINDINGS_FILE]).map_err(ScanError::Io)?;
    let Some(now) = Moment::parse(checked_at) else {
        return Err(ScanError::Config("--now must be like 2027-03-02T09:00:00Z".into()));
    };
    if let Mode::Release(tag) = mode {
        parse_tag(tag).map_err(|e| ScanError::Config(e.to_string()))?;
    }
    let components = load_components(&inputs.join("sbom"))?;
    let source = read(&inputs.join("vex/statements.toml")).map_err(|m| ScanError::Vex(VexError::Io(m)))?;
    let statements = vex::parse_statements(&source).map_err(ScanError::Vex)?;
    let snapshot = match (load_snapshot(&inputs.join("db")), mode) {
        (Ok(snapshot), _) => Some(snapshot),
        // Nobody can say anything then. The gate file says so, and the release stops.
        (Err(m), Mode::Release(_)) => {
            eprintln!("{}", ScanError::Db(m));
            None
        }
        (Err(m), _) => return Err(ScanError::Db(m)),
    };
    let mut scan = match &snapshot {
        Some(snapshot) => scan(&components, snapshot, &statements, now),
        None => Scan {
            findings: BTreeMap::new(),
            unscanned: BTreeSet::new(),
            reasons: vec!["db_unavailable".into()],
            notes: Vec::new(),
        },
    };
    if let Some(snapshot) = &snapshot {
        match (stale(&snapshot.meta, now), mode) {
            (true, Mode::Release(_)) => scan.reasons.insert(0, "db_stale".into()),
            (true, _) => scan.notes.push(format!("the database is from {}", snapshot.meta.snapshot_time)),
            _ => {}
        }
    }
    let pass = scan.reasons.is_empty();
    let mut files = Vec::new();
    if let Some(snapshot) = &snapshot {
        let list = scan.list(&snapshot.meta.source);
        files.push((FINDINGS_FILE, json(&obj(vec![("findings", list), ("schema", s(FINDINGS_SCHEMA))]))?));
    }
    if let Mode::Release(tag) = mode {
        let meta = snapshot.as_ref().map(|d| &d.meta);
        let mut fields = vec![
            ("checked_at", s(checked_at)),
            ("findings", scan.list(meta.map_or("", |m| &m.source))),
            ("rc", s(tag)),
            ("reasons", texts(&scan.reasons)),
            ("sbom_sha256", texts(components.sbom_sha256.values())),
            ("schema", s(GATE_SCHEMA)),
            ("unscanned", texts(&scan.unscanned)),
            ("verdict", s(if pass { "pass" } else { "block" })),
            ("vex_sha256", s(&digest_bytes(&source).to_string())),
        ];
        fields.extend(meta.map(|m| {
            let db = vec![("sha256", s(&m.sha256)), ("snapshot_time", s(&m.snapshot_time)), ("source", s(&m.source))];
            ("db", obj(db))
        }));
        files.push((GATE_FILE, json(&obj(fields))?));
    }
    write_files(out, &files).map_err(ScanError::Io)?;
    Ok(Run { scan, pass })
}

/// The command line after `qual vuln-scan`. Exit 0: nothing stops the change or the release; 1: an
/// open critical finding, or no good database for a release; 2: bad usage, or an input or output that
/// cannot be read or written.
pub fn cli(args: &[String]) -> ExitCode {
    let Some((mode, inputs, now, out)) = arguments(args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(&mode, Path::new(inputs), now, Path::new(out)) {
        Ok(run) => {
            for note in &run.scan.notes {
                println!("note: {note}");
            }
            for name in &run.scan.unscanned {
                println!("note: no advisory database for {name}");
            }
            for reason in &run.scan.reasons {
                println!("{reason}");
            }
            println!("vuln-scan: {}, {} findings", if run.pass { "pass" } else { "block" }, run.scan.findings.len());
            ExitCode::from(u8::from(!run.pass))
        }
        Err(e) => {
            println!("{e}");
            ExitCode::from(2)
        }
    }
}

fn arguments(args: &[String]) -> Option<(Mode, &str, &str, &str)> {
    const NAMES: [&str; 5] = ["--mode", "--rc", "--inputs", "--now", "--out"];
    let mut given: BTreeMap<&str, &str> = BTreeMap::new();
    for pair in args.chunks(2) {
        let [name, value] = pair else { return None };
        if !NAMES.contains(&name.as_str()) || given.insert(name, value).is_some() {
            return None;
        }
    }
    let get = |n: &str| given.get(n).copied();
    let mode = match (get("--mode")?, get("--rc")) {
        ("pr", None) => Mode::Pr,
        ("nightly", None) => Mode::Nightly,
        ("release", Some(tag)) => Mode::Release(tag.to_string()),
        _ => return None,
    };
    let now = get("--now").filter(|t| Moment::parse(t).is_some())?;
    Some((mode, get("--inputs")?, now, get("--out")?))
}
