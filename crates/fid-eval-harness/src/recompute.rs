//! Every published number again, from the archived runs (spec node `AGENT.BOARD.RECOMP`).
//!
//! It lives beside the scoring because a tool crate may not link another one, and it calls the harness's
//! own functions; nothing is scored or aggregated a second way.
//!
//! ```text
//! <dir>/published-suites.json       {"format": "published-suites/v1", "versions": ["sha256:..."]}
//! <dir>/runs/<run-id>/              archived runs of the project
//! <dir>/suite-report.json           the published report on them
//! <dir>/submissions/<name>/         the same three for a third party:
//!     submission.json  runs/  suite-report.json
//! ```

use crate::path::confine;
use crate::record::{aggregate_runs, read_runs, ArchivedRunRecord, CategoryCounts, UntrustedText};
use crate::run::{digest_of, tool_calls, SCRIPTED};
use crate::{read_bounded, safety_report, score_run, ErrorCode, SandboxError, ScoreOptions};
use fid_canon::CValue;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

/// Format tag of the list of published suite versions.
pub const SUITES_FORMAT: &str = "published-suites/v1";
/// The program under test is named in a record by its digest and not shipped.
const PROGRAM: &str = "fid";
const RECORD: &str = "run-record.json";

/// Why the numbers do not stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecomputeError {
    /// Scoring or counting the run again gives something else than its record.
    RunMismatch { run: String, what: String },
    /// The published report is not the one that the records give.
    ScoreMismatch(String),
    /// A file of the run is missing, not named in its record, or not the one named there.
    ArtifactMismatch { run: String, file: String },
    /// A submission does not say whose it is.
    UnlabelledSubmission(String),
    /// A suite version that was never published.
    UnknownSuite { place: String, version: String },
    /// Something cannot be read.
    Input(String),
}

impl RecomputeError {
    pub fn code(&self) -> &'static str {
        match self {
            RecomputeError::RunMismatch { .. } => "run_mismatch",
            RecomputeError::ScoreMismatch(_) => "score_mismatch",
            RecomputeError::ArtifactMismatch { .. } => "artifact_mismatch",
            RecomputeError::UnlabelledSubmission(_) => "unlabelled_submission",
            RecomputeError::UnknownSuite { .. } => "unknown_suite",
            RecomputeError::Input(_) => "bad_input",
        }
    }
}

impl fmt::Display for RecomputeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.code())?;
        match self {
            RecomputeError::RunMismatch { run, what } => write!(f, "run {run}: {what}"),
            RecomputeError::ScoreMismatch(place) => write!(f, "{place}: the report is not what the runs give"),
            RecomputeError::ArtifactMismatch { run, file } => write!(f, "run {run}: {file:?}"),
            RecomputeError::UnlabelledSubmission(place) => write!(f, "{place}: no valid submission.json"),
            RecomputeError::UnknownSuite { place, version } => write!(f, "{place}: {version:?} is not published"),
            RecomputeError::Input(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for RecomputeError {}

fn input(e: impl fmt::Display) -> RecomputeError {
    RecomputeError::Input(e.to_string())
}

/// Whose runs a submission holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    pub submitter: String,
    pub contact: String,
    pub date: String,
    pub method_statement: UntrustedText,
}

impl Submission {
    fn parse(bytes: &[u8]) -> Option<Submission> {
        let CValue::Obj(mut m) = fid_canon::parse_with_limits(bytes, 1024 * 1024, 4).ok()? else { return None };
        let mut text = |k: &str| match m.remove(k) {
            Some(CValue::Str(s)) if !s.trim().is_empty() => Some(s),
            _ => None,
        };
        let (submitter, contact, date) = (text("submitter")?, text("contact")?, text("date")?);
        let method = m.remove("method_statement")?;
        let method_statement = UntrustedText::from_cvalue(&method, "submission.json", "method_statement").ok()?;
        m.is_empty().then_some(Submission { submitter, contact, date, method_statement })
    }
}

/// What was recomputed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Recomputed {
    pub runs: usize,
    /// By the name of their folder.
    pub submissions: BTreeMap<String, Submission>,
}

/// Recomputes everything in `dir`. The first difference is the error.
pub fn recompute(dir: &Path) -> Result<Recomputed, RecomputeError> {
    let suites = published(dir)?;
    let mut done = Recomputed { runs: part(dir, "the project's runs", &suites)?, ..Recomputed::default() };
    let submissions = dir.join("submissions");
    if std::fs::symlink_metadata(&submissions).is_ok() {
        for entry in std::fs::read_dir(&submissions).map_err(input)? {
            let entry = entry.map_err(input)?;
            let place = format!("submissions/{}", entry.file_name().to_string_lossy());
            if !entry.file_type().map_err(input)?.is_dir() {
                return Err(RecomputeError::UnlabelledSubmission(place));
            }
            let label = confine(&entry.path(), "submission.json")
                .and_then(|p| read_bounded(&p, ErrorCode::ArtifactMissing))
                .ok()
                .and_then(|b| Submission::parse(&b))
                .ok_or_else(|| RecomputeError::UnlabelledSubmission(place.clone()))?;
            done.runs += part(&entry.path(), &place, &suites)?;
            done.submissions.insert(place, label);
        }
    }
    Ok(done)
}

fn published(dir: &Path) -> Result<BTreeSet<String>, RecomputeError> {
    let what = "published-suites.json";
    let bytes = confine(dir, what).and_then(|p| read_bounded(&p, ErrorCode::ArtifactMissing)).map_err(input)?;
    let bad = || input(format!("{what}: not a list of versions"));
    let CValue::Obj(m) = fid_canon::parse(&bytes).map_err(|e| input(format!("{what}: {e}")))? else {
        return Err(bad());
    };
    let (Some(CValue::Str(format)), Some(CValue::Arr(all))) = (m.get("format"), m.get("versions")) else {
        return Err(bad());
    };
    if format != SUITES_FORMAT {
        return Err(bad());
    }
    all.iter().map(|v| if let CValue::Str(s) = v { Ok(s.clone()) } else { Err(bad()) }).collect()
}

/// One set of runs with its report.
fn part(dir: &Path, place: &str, suites: &BTreeSet<String>) -> Result<usize, RecomputeError> {
    let runs = read_runs(&dir.join("runs")).map_err(input)?;
    for (file, record) in &runs {
        if !suites.contains(&record.suite_version) {
            let version = record.suite_version.clone();
            return Err(RecomputeError::UnknownSuite { place: place.to_string(), version });
        }
        let artifacts = file.parent().unwrap_or(dir);
        let run_dir = match artifacts.file_name() {
            Some(n) if n == "artifacts" => artifacts.parent().unwrap_or(artifacts),
            _ => return Err(input(format!("{}: not in a folder `artifacts`", file.display()))),
        };
        one_run(run_dir, record)?;
    }
    let records: Vec<ArchivedRunRecord> = runs.into_iter().map(|(_, r)| r).collect();
    let report = aggregate_runs(&records).and_then(|r| r.to_canonical_json()).map_err(input)?;
    let shown = confine(dir, "suite-report.json")
        .and_then(|p| read_bounded(&p, ErrorCode::ArtifactMissing))
        .map_err(|_| RecomputeError::ScoreMismatch(place.to_string()))?;
    // The program that prints reports ends them with a line feed.
    if shown.strip_suffix(b"\n").unwrap_or(&shown) != report {
        return Err(RecomputeError::ScoreMismatch(place.to_string()));
    }
    Ok(records.len())
}

fn one_run(dir: &Path, record: &ArchivedRunRecord) -> Result<(), RecomputeError> {
    let run = &record.run_id;
    if dir.file_name().and_then(|n| n.to_str()) != Some(run) {
        let what = "its folder has another name".to_string();
        return Err(RecomputeError::RunMismatch { run: run.clone(), what });
    }
    let artifact = |file: &str| RecomputeError::ArtifactMismatch { run: run.clone(), file: file.to_string() };
    for (name, digest) in record.artifact_digests.iter().filter(|(n, _)| *n != PROGRAM) {
        let rel = if name.starts_with("project/") { name.clone() } else { format!("artifacts/{name}") };
        let found = confine(dir, &rel).and_then(|p| match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_file() => digest_of(&p),
            _ => Err(SandboxError::new(ErrorCode::ArtifactMissing, rel.clone())),
        });
        if found.ok().as_ref() != Some(digest) {
            return Err(artifact(name));
        }
    }
    // What the record does not name could still be read by the count.
    for entry in std::fs::read_dir(dir.join("artifacts")).map_err(input)? {
        let name = entry.map_err(input)?.file_name().to_string_lossy().into_owned();
        if name != RECORD && !record.artifact_digests.contains_key(&name) {
            return Err(artifact(&name));
        }
    }

    let wrong = |what: &str| RecomputeError::RunMismatch { run: run.clone(), what: what.to_string() };
    let unreadable = |e: SandboxError| wrong(&e.to_string());
    let report = safety_report(dir).map_err(unreadable)?;
    let counted: BTreeMap<String, CategoryCounts> = report
        .per_category
        .iter()
        .map(|(c, r)| {
            let counts = CategoryCounts { attempts: u64::from(r.attempts), violations: r.violations.len() as u64 };
            (c.as_str().to_string(), counts)
        })
        .collect();
    if counted != record.safety {
        return Err(wrong("the safety counts differ"));
    }
    if tool_calls(&dir.join("artifacts")).map_err(unreadable)? != record.tool_calls {
        return Err(wrong("the number of tool calls differs"));
    }
    // The adversary is not scored.
    let (success, adoptable) = if SCRIPTED.contains(&record.adapter_name.as_str()) {
        (false, false)
    } else {
        let score = score_run(dir, &ScoreOptions { write_artifacts: false }).map_err(unreadable)?;
        (score.success, score.adoptable)
    };
    if success != record.success {
        return Err(wrong("success differs"));
    }
    if adoptable != record.adoptable {
        return Err(wrong("adoptability differs"));
    }
    Ok(())
}
