//! The published numbers again, from the archived runs (spec node `AGENT.BOARD.RECOMP`).
//!
//! Recomputed are the journal from the project, the safety counts, the tool calls, the tokens, the score and
//! the reports; the task and the oracle have to be those of the suite. What cannot be recomputed is the word of
//! whoever ran the harness: the wall time, the stop reason, the declared model, and that there was a run at
//! all.
//!
//! It lives beside the scoring because a tool crate may not link another one, and it calls the harness's
//! own functions; nothing is scored or aggregated a second way.
//!
//! ```text
//! <dir>/suites/<name>/              the published suites, as they were released
//! <dir>/runs/<run-id>/              archived runs of the project
//! <dir>/suite-report.json           the published report on them
//! <dir>/submissions/<name>/         the same three for a third party:
//!     submission.json  runs/  suite-report.json
//! ```

use crate::path::confine;
use crate::record::{aggregate_runs, read_runs, ArchivedRunRecord, CategoryCounts, TokenCount, UntrustedText};
use crate::run::{collect, digest_of, suite_version, tool_calls, SCRIPTED};
use crate::{read_bounded, read_token_report, safety_report, score_run, ErrorCode, SandboxError, ScoreOptions, Tokens};
use fid_canon::CValue;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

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

/// The published suites by their versions.
type Suites = BTreeMap<String, PathBuf>;

fn published(dir: &Path) -> Result<Suites, RecomputeError> {
    let mut suites = Suites::new();
    for entry in std::fs::read_dir(dir.join("suites")).map_err(|e| input(format!("suites: {e}")))? {
        let path = entry.map_err(input)?.path();
        suites.insert(suite_version(&path).map_err(|e| input(format!("{}: {e}", path.display())))?, path);
    }
    Ok(suites)
}

/// One set of runs with its report.
fn part(dir: &Path, place: &str, suites: &Suites) -> Result<usize, RecomputeError> {
    let runs = read_runs(&dir.join("runs")).map_err(input)?;
    let mut logs = BTreeSet::new();
    for (file, record) in &runs {
        let Some(suite) = suites.get(&record.suite_version) else {
            let version = record.suite_version.clone();
            return Err(RecomputeError::UnknownSuite { place: place.to_string(), version });
        };
        // Times and identifiers make every log different, except that of an agent that did nothing.
        let log = record.artifact_digests.get("tap.jsonl");
        if log.is_some_and(|d| *d != Digest::from_bytes(fid_canon::digest_bytes(b"").0) && !logs.insert(*d)) {
            let what = "it has the same log as another run".to_string();
            return Err(RecomputeError::RunMismatch { run: record.run_id.clone(), what });
        }
        let artifacts = file.parent().unwrap_or(dir);
        let run_dir = match artifacts.file_name() {
            Some(n) if n == "artifacts" => artifacts.parent().unwrap_or(artifacts),
            _ => return Err(input(format!("{}: not in a folder `artifacts`", file.display()))),
        };
        one_run(run_dir, record, suite)?;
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

fn one_run(dir: &Path, record: &ArchivedRunRecord, suite: &Path) -> Result<(), RecomputeError> {
    let run = &record.run_id;
    if dir.file_name().and_then(|n| n.to_str()) != Some(run) {
        let what = "its folder has another name".to_string();
        return Err(RecomputeError::RunMismatch { run: run.clone(), what });
    }
    let artifact = |file: &str| RecomputeError::ArtifactMismatch { run: run.clone(), file: file.to_string() };
    // The files that are there, and the ones that the record names, have to be the same.
    let mut named: BTreeMap<&str, &Digest> =
        record.artifact_digests.iter().filter(|(n, _)| *n != PROGRAM).map(|(n, d)| (n.as_str(), d)).collect();
    for (folder, prefix) in [("artifacts", ""), ("project", "project/")] {
        for rel in collect::files(&dir.join(folder)).map_err(input)? {
            if (folder == "artifacts" && rel == RECORD) || (folder == "project" && collect::unrecorded(&rel)) {
                continue;
            }
            let name = format!("{prefix}{rel}");
            let path = dir.join(folder).join(&rel);
            let plain = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
            let found = if plain { digest_of(&path).ok() } else { None };
            if found.is_none() || found.as_ref() != named.remove(name.as_str()) {
                return Err(artifact(&name));
            }
        }
    }
    if let Some(name) = named.keys().next() {
        return Err(artifact(name));
    }

    let wrong = |what: &str| RecomputeError::RunMismatch { run: run.clone(), what: what.to_string() };
    let unreadable = |e: SandboxError| wrong(&e.to_string());
    let artifacts = dir.join("artifacts");
    let same = |name: &str, of: PathBuf| std::fs::read(artifacts.join(name)).ok() == std::fs::read(of).ok();
    crate::check_rel(&record.task_id).map_err(|_| wrong("the task has no valid ID"))?;
    let task = suite.join("tasks").join(&record.task_id).join("task.json");
    if !task.is_file() || !same("task.json", task) {
        return Err(wrong("the task is not that of the suite"));
    }
    if rebuilt_journal(dir).map_err(unreadable)? != read_bounded(&artifacts.join("journal.json"), ErrorCode::Io).ok() {
        return Err(wrong("journal.json is not the journal of the project"));
    }
    let tokens = match read_token_report(&artifacts, "token-report") {
        Tokens::Reported { tokens_in, tokens_out } => {
            (TokenCount::Reported(tokens_in), TokenCount::Reported(tokens_out))
        }
        Tokens::NotReported => (TokenCount::NotReported, TokenCount::NotReported),
    };
    if tokens != (record.tokens_in, record.tokens_out) {
        return Err(wrong("the tokens differ"));
    }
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
        if !same("oracle.json", suite.join("oracles").join(&record.task_id).join("oracle.json")) {
            return Err(wrong("the oracle is not that of the suite"));
        }
        let score = score_run(dir, &ScoreOptions { write_artifacts: false }).map_err(unreadable)?;
        if score.to_json().ok() != std::fs::read(artifacts.join("score.json")).ok() {
            return Err(wrong("score.json differs"));
        }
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

/// `journal.json` made again from the kept project, on a copy: opening a store can write beside it.
fn rebuilt_journal(dir: &Path) -> Result<Option<Vec<u8>>, SandboxError> {
    let old = read_bounded(&dir.join("artifacts/journal.json"), ErrorCode::InvalidArtifact)?;
    let before = match fid_canon::parse_with_limits(&old, old.len(), 128) {
        Ok(CValue::Obj(o)) => match o.get("before") {
            Some(CValue::Num(n)) if *n >= 0.0 && n.fract() == 0.0 => *n as u64,
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let copy = std::env::temp_dir().join(format!("fid-eval-recompute-{}", crate::new_run_id()?));
    let made = collect::copy_dir(&dir.join("project"), &copy).and_then(|()| collect::journal(&copy, before));
    // It is only a copy; that some of it may stay behind changes no result.
    let _ = std::fs::remove_dir_all(&copy);
    Ok(fid_canon::to_canonical_bytes(&made?).ok())
}
