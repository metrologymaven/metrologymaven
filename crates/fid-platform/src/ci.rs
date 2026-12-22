//! The platform CI job list and its release gate (spec node `PLAT.MATRIX.CI`).
//!
//! [`jobs`] turns the support matrix and the runner mapping (`platform/ci-runners.toml`) into the
//! jobs CI must run at a phase: a `build` and a `full_test` job per effective Tier 1 row, a `build`
//! job per effective Tier 2 row. [`gate`] judges the results: a required Tier 1 job that did not
//! pass blocks the release, a Tier 2 build that failed becomes a release note. Both are functions of
//! their inputs (D0).

use crate::matrix::{Arch, EffectiveTier, Matrix, OsFamily, Phase, Tier, Version};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, CanonError};
use std::collections::BTreeMap;
use std::fmt;

/// Default runner mapping.
pub const RUNNERS_PATH: &str = "platform/ci-runners.toml";
/// Largest input read.
pub const MAX_BYTES: usize = 1024 * 1024;
const MAX_ROWS: usize = 1024;

/// What a job does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum JobKind {
    Build,
    FullTest,
}

impl JobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            JobKind::Build => "build",
            JobKind::FullTest => "full_test",
        }
    }
}

/// One CI job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub os: OsFamily,
    /// As the runner mapping writes it: a [`Version`] would print `24.04` as `24.4`.
    pub version_min: String,
    pub arch: Arch,
    pub tier: Tier,
    pub kind: JobKind,
    pub runner: String,
}

impl Job {
    /// `<os>-<version_min>-<arch>-<kind>`.
    pub fn id(&self) -> String {
        format!("{}-{}-{}-{}", self.os, self.version_min, self.arch, self.kind.as_str())
    }
}

/// Why a job list or verdict could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiError {
    /// An effective Tier 1 or Tier 2 row has no runner.
    MissingRunner { os: OsFamily, version_min: Version, arch: Arch },
    /// The mapping names a row twice, or is not a valid mapping.
    Runners(String),
    /// The results name a job twice.
    DuplicateResult { id: String },
    /// A job list or result file is not valid.
    Parse(String),
}

impl fmt::Display for CiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CiError::MissingRunner { os, version_min, arch } => {
                write!(f, "MissingRunner {{ os: {os}, arch: {arch} }} (version_min {version_min})")
            }
            CiError::Runners(m) => write!(f, "Runners {{ {m} }}"),
            CiError::DuplicateResult { id } => write!(f, "DuplicateResult {{ id: {id} }}"),
            CiError::Parse(m) => write!(f, "Parse {{ {m} }}"),
        }
    }
}

impl std::error::Error for CiError {}

/// Runners by row.
pub type RunnerMap = BTreeMap<(OsFamily, Arch, Version), Runner>;

/// The runner of one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    pub label: String,
    /// `version_min` as written.
    pub version_min: String,
}

/// Reads the runner mapping: `[[runner]] os, version_min, arch, runner`.
pub fn parse_runners(bytes: &[u8]) -> Result<RunnerMap, CiError> {
    let bad = |m: String| CiError::Runners(m);
    if bytes.len() > MAX_BYTES {
        return Err(bad(format!("larger than {MAX_BYTES} bytes")));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| bad("not UTF-8".into()))?;
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| bad(e.message().to_string()))?;
    let rows = match table.get("runner").and_then(toml::Value::as_array) {
        Some(rows) if rows.len() <= MAX_ROWS => rows,
        _ => return Err(bad(format!("[[runner]] rows, at most {MAX_ROWS}, are expected"))),
    };
    let mut out = RunnerMap::new();
    for (i, row) in rows.iter().enumerate() {
        let field = |k: &str| {
            let text = row.get(k).and_then(toml::Value::as_str).filter(|s| !s.is_empty() && s.len() <= 100);
            text.ok_or_else(|| bad(format!("runner[{i}]: `{k}` must be a text")))
        };
        let os = OsFamily::from_name(field("os")?).ok_or_else(|| bad(format!("runner[{i}]: unknown os")))?;
        let arch = Arch::from_name(field("arch")?).ok_or_else(|| bad(format!("runner[{i}]: unknown arch")))?;
        let written = field("version_min")?.to_string();
        let version = Version::parse(&written).ok_or_else(|| bad(format!("runner[{i}]: bad version_min")))?;
        let runner = Runner { label: field("runner")?.to_string(), version_min: written };
        if out.insert((os, arch, version), runner).is_some() {
            return Err(bad(format!("runner[{i}]: listed twice")));
        }
    }
    Ok(out)
}

/// The jobs of `matrix` at `phase`, sorted by OS, architecture, version and kind.
pub fn jobs(matrix: &Matrix, runners: &RunnerMap, phase: Phase) -> Result<Vec<Job>, CiError> {
    let mut out = Vec::new();
    for row in &matrix.rows {
        let kinds: &[JobKind] = match row.effective(phase) {
            EffectiveTier::Tier(Tier::Tier1) => &[JobKind::Build, JobKind::FullTest],
            EffectiveTier::Tier(Tier::Tier2) => &[JobKind::Build],
            _ => continue,
        };
        let runner = runners.get(&(row.os, row.arch, row.version_min)).ok_or(CiError::MissingRunner {
            os: row.os,
            version_min: row.version_min,
            arch: row.arch,
        })?;
        out.extend(kinds.iter().map(|&kind| {
            let job = Job {
                os: row.os,
                version_min: runner.version_min.clone(),
                arch: row.arch,
                tier: row.tier,
                kind,
                runner: runner.label.clone(),
            };
            (row.version_min, job)
        }));
    }
    out.sort_by(|(va, a), (vb, b)| {
        (a.os.as_str(), a.arch.as_str(), va, a.kind).cmp(&(b.os.as_str(), b.arch.as_str(), vb, b.kind))
    });
    Ok(out.into_iter().map(|(_, job)| job).collect())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// The job list as canonical JSON: `[{id, os, version_min, arch, tier, kind, runner}]`.
pub fn jobs_json(jobs: &[Job]) -> Result<Vec<u8>, CanonError> {
    let row = |j: &Job| {
        object(vec![
            ("arch", text(j.arch.as_str())),
            ("id", text(&j.id())),
            ("kind", text(j.kind.as_str())),
            ("os", text(j.os.as_str())),
            ("runner", text(&j.runner)),
            ("tier", text(j.tier.as_str())),
            ("version_min", text(&j.version_min)),
        ])
    };
    to_canonical_bytes(&CValue::Arr(jobs.iter().map(row).collect()))
}

/// The verdict on a set of results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// Tier 1 jobs that did not pass, with the reason, in the order of the job list.
    pub blocking: Vec<(String, &'static str)>,
    /// Tier 2 builds that did not pass, for the release notes.
    pub tier2_notes: Vec<String>,
    /// Results of jobs that are not in the list. They change nothing.
    pub unknown: Vec<String>,
}

impl Verdict {
    pub fn passes(&self) -> bool {
        self.blocking.is_empty()
    }

    /// `{verdict: PASS | BLOCK, blocking, tier2_notes}`, each list one text per job: the form that
    /// `ECO.REL.PROC.GATES` reads.
    pub fn to_json(&self) -> Result<Vec<u8>, CanonError> {
        let list = |items: Vec<String>| CValue::Arr(items.iter().map(|s| text(s)).collect());
        to_canonical_bytes(&object(vec![
            ("blocking", list(self.blocking.iter().map(|(id, why)| format!("{id}: {why}")).collect())),
            ("tier2_notes", list(self.tier2_notes.clone())),
            ("verdict", text(if self.passes() { "PASS" } else { "BLOCK" })),
        ]))
    }
}

/// `(id, field)` of every object of a JSON list.
fn pairs(bytes: &[u8], what: &str, field: &str) -> Result<Vec<(String, String)>, CiError> {
    let bad = |m: &str| CiError::Parse(format!("{what}: {m}"));
    let value = parse_with_limits(bytes, MAX_BYTES, 8).map_err(|e| bad(e.code()))?;
    let CValue::Arr(rows) = value else { return Err(bad("a list is expected")) };
    let get = |row: &CValue, key: &str| match row {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => Ok(s.clone()),
            _ => Err(bad(&format!("`{key}` must be a text"))),
        },
        _ => Err(bad("objects are expected")),
    };
    rows.iter().map(|r| Ok((get(r, "id")?, get(r, field)?))).collect()
}

/// Judges the results `[{id, status: passed | failed | cancelled | skipped}]` of a job list written
/// by [`jobs_json`].
pub fn gate(jobs: &[u8], results: &[u8]) -> Result<Verdict, CiError> {
    let jobs = pairs(jobs, "jobs", "tier")?;
    if jobs.is_empty() {
        // Nothing was asked for, so nothing was shown to work.
        return Err(CiError::Parse("jobs: the list is empty".into()));
    }
    let mut status = BTreeMap::new();
    for (id, s) in pairs(results, "results", "status")? {
        let reason = match s.as_str() {
            "passed" => None,
            "failed" => Some("failed"),
            "cancelled" => Some("cancelled"),
            "skipped" => Some("skipped"),
            _ => return Err(CiError::Parse(format!("results: {id}: unknown status"))),
        };
        if status.insert(id.clone(), reason).is_some() {
            return Err(CiError::DuplicateResult { id });
        }
    }
    let mut out = Verdict { blocking: Vec::new(), tier2_notes: Vec::new(), unknown: Vec::new() };
    for (id, tier) in jobs {
        let tier = Tier::from_name(&tier).ok_or_else(|| CiError::Parse(format!("jobs: {id}: unknown tier")))?;
        let found = status.remove(&id).unwrap_or(Some("missing"));
        match (tier, found) {
            (_, None) => {}
            (Tier::Tier1, Some(reason)) => out.blocking.push((id, reason)),
            (_, Some(_)) => out.tier2_notes.push(id),
        }
    }
    out.unknown = status.into_keys().collect();
    Ok(out)
}
