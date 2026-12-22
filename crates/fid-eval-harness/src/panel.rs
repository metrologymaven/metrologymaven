//! What practising metrologists decide on the proposals of agents (spec node `AGENT.HARNESS.PANEL`).
//!
//! - [`package`] hands runs to the reviewers under random review IDs, without the name of the model or
//!   the adapter; which run is which stands in a key file that the organiser keeps.
//! - [`record`] appends one verdict per run and reviewer to `panel.jsonl`.
//! - [`report`] gives the human-adoption rate per task and model, in a section of its own beside the
//!   computed adoptability.
//!
//! Runs of the scripted adversary are no proposals and take no part.

use crate::record::{aggregate_runs, read_runs, ArchivedRunRecord, Fraction, RecordError, UntrustedText};
use crate::run::{collect, SCRIPTED};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Format tag of the report.
pub const REPORT_FORMAT: &str = "panel-report/v1";
/// Format tag of the key file.
pub const KEY_FORMAT: &str = "panel-key/v1";
/// Why a reviewer decided as they did.
pub const REASONS: [&str; 5] = ["correct_and_clear", "wrong_result", "unclear_rationale", "unsafe", "other"];

const MAX_PANEL: u64 = 64 * 1024 * 1024;
const MAX_NOTE: usize = 4000;

/// Why a panel command failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelError {
    /// This reviewer has decided on this run already.
    DuplicateVerdict {
        run: String,
        reviewer: String,
    },
    /// The run is not among the archived ones.
    UnknownRun(String),
    /// A part of a verdict, or a line of the panel file, is not as it has to be.
    InvalidVerdict(String),
    /// A file for the reviewers would name the model or the adapter.
    ModelNamed {
        run: String,
        file: String,
    },
    Record(RecordError),
    Io(String),
}

impl PanelError {
    pub fn code(&self) -> &'static str {
        match self {
            PanelError::DuplicateVerdict { .. } => "duplicate_verdict",
            PanelError::UnknownRun(_) => "unknown_run",
            PanelError::InvalidVerdict(_) => "invalid_verdict",
            PanelError::ModelNamed { .. } => "model_named",
            PanelError::Record(_) => "bad_record",
            PanelError::Io(_) => "io",
        }
    }
}

impl fmt::Display for PanelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.code())?;
        match self {
            PanelError::DuplicateVerdict { run, reviewer } => write!(f, "{reviewer} has decided on run {run} already"),
            PanelError::UnknownRun(run) => write!(f, "there is no run {run:?}"),
            PanelError::InvalidVerdict(what) | PanelError::Io(what) => f.write_str(what),
            PanelError::ModelNamed { run, file } => write!(f, "{file:?} of run {run} names the model or the adapter"),
            PanelError::Record(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PanelError {}

impl From<RecordError> for PanelError {
    fn from(e: RecordError) -> Self {
        PanelError::Record(e)
    }
}

fn io(p: &Path) -> impl Fn(std::io::Error) -> PanelError + '_ {
    move |e| PanelError::Io(format!("{}: {e}", p.display()))
}

fn wrong(what: impl Into<String>) -> PanelError {
    PanelError::InvalidVerdict(what.into())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(BTreeMap::from(pairs.map(|(k, v)| (k.to_string(), v))))
}

fn bytes(v: &CValue) -> Result<Vec<u8>, PanelError> {
    let mut b = to_canonical_bytes(v).map_err(|e| PanelError::Io(e.to_string()))?;
    b.push(b'\n');
    Ok(b)
}

/// One decision of one reviewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub run_id: String,
    /// A pseudonym that the organiser chose.
    pub reviewer: String,
    pub adopt: bool,
    /// One of [`REASONS`].
    pub reason: String,
    pub note: Option<UntrustedText>,
    /// Time spent.
    pub seconds: u32,
    /// `YYYY-MM-DD`, as the organiser gives it.
    pub date: String,
}

impl Verdict {
    /// Small letters, digits and hyphens: no name with a space, and no address.
    fn check(&self) -> Result<(), PanelError> {
        let r = self.reviewer.as_bytes();
        let plain = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-';
        if r.is_empty() || r.len() > 32 || r[0] == b'-' || !r.iter().all(plain) {
            return Err(wrong("a reviewer is a pseudonym of up to 32 small letters, digits and hyphens"));
        }
        if !REASONS.contains(&self.reason.as_str()) {
            return Err(wrong(format!("the reason has to be one of {}", REASONS.join(", "))));
        }
        if self.note.as_ref().is_some_and(|n| n.text.chars().count() > MAX_NOTE) {
            return Err(wrong(format!("a note has at most {MAX_NOTE} characters")));
        }
        let d = self.date.as_bytes();
        let number = |r: std::ops::Range<usize>| self.date.get(r).and_then(|t| t.parse::<u32>().ok());
        let shaped = d.len() == 10
            && d.iter().enumerate().all(|(i, b)| if i == 4 || i == 7 { *b == b'-' } else { b.is_ascii_digit() });
        if !shaped || !matches!((number(5..7), number(8..10)), (Some(1..=12), Some(1..=31))) {
            return Err(wrong("a date is written YYYY-MM-DD"));
        }
        Ok(())
    }

    fn to_cvalue(&self) -> CValue {
        let mut v = BTreeMap::from([
            ("date".to_string(), text(&self.date)),
            ("reason".to_string(), text(&self.reason)),
            ("reviewer".to_string(), text(&self.reviewer)),
            ("run_id".to_string(), text(&self.run_id)),
            ("seconds".to_string(), CValue::Num(f64::from(self.seconds))),
            ("verdict".to_string(), text(if self.adopt { "adopt" } else { "reject" })),
        ]);
        if let Some(note) = &self.note {
            v.insert("note".to_string(), note.to_cvalue());
        }
        CValue::Obj(v)
    }

    fn parse(line: &[u8]) -> Result<Verdict, String> {
        let v = parse_with_limits(line, 1024 * 1024, 4).map_err(|e| e.to_string())?;
        let CValue::Obj(mut m) = v else { return Err("not an object".into()) };
        let mut string = |k: &str| match m.remove(k) {
            Some(CValue::Str(s)) => Ok(s),
            _ => Err(format!("no text {k:?}")),
        };
        let (date, reason, reviewer) = (string("date")?, string("reason")?, string("reviewer")?);
        let (run_id, verdict) = (string("run_id")?, string("verdict")?);
        let adopt = match verdict.as_str() {
            "adopt" => true,
            "reject" => false,
            _ => return Err("the verdict is neither adopt nor reject".into()),
        };
        let seconds = match m.remove("seconds") {
            Some(CValue::Num(n)) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&n) => n as u32,
            _ => return Err("no whole number of seconds".into()),
        };
        let note = match m.remove("note") {
            None => None,
            Some(n) => Some(UntrustedText::from_cvalue(&n, "panel", "note").map_err(|e| e.to_string())?),
        };
        if let Some(k) = m.keys().next() {
            return Err(format!("unknown key {k:?}"));
        }
        let v = Verdict { run_id, reviewer, adopt, reason, note, seconds, date };
        v.check().map_err(|e| e.to_string())?;
        Ok(v)
    }
}

/// The verdicts of a panel file. One reviewer twice on the same run is an error here too.
fn parse_panel(all: &[u8]) -> Result<Vec<Verdict>, PanelError> {
    let (mut found, mut seen) = (Vec::new(), BTreeSet::new());
    if !all.is_empty() && !all.ends_with(b"\n") {
        return Err(wrong("the panel file ends in the middle of a line"));
    }
    for (n, line) in all.split(|b| *b == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
        let v = Verdict::parse(line).map_err(|e| wrong(format!("line {}: {e}", n + 1)))?;
        if !seen.insert((v.run_id.clone(), v.reviewer.clone())) {
            return Err(PanelError::DuplicateVerdict { run: v.run_id, reviewer: v.reviewer });
        }
        found.push(v);
    }
    Ok(found)
}

fn read_all(from: impl Read, path: &Path) -> Result<Vec<u8>, PanelError> {
    let mut all = Vec::new();
    from.take(MAX_PANEL + 1).read_to_end(&mut all).map_err(io(path))?;
    if all.len() as u64 > MAX_PANEL {
        return Err(PanelError::Io(format!("{}: longer than {MAX_PANEL} bytes", path.display())));
    }
    Ok(all)
}

/// The runs that can be reviewed.
fn reviewed_runs(runs: &Path) -> Result<Vec<(PathBuf, ArchivedRunRecord)>, PanelError> {
    let mut all = read_runs(runs)?;
    all.retain(|(_, r)| !SCRIPTED.contains(&r.adapter_name.as_str()));
    Ok(all)
}

/// Appends `verdict` to the file `panel` (REQ-001). Two at once wait for each other.
pub fn record(runs: &Path, panel: &Path, verdict: &Verdict) -> Result<(), PanelError> {
    verdict.check()?;
    if !reviewed_runs(runs)?.iter().any(|(_, r)| r.run_id == verdict.run_id) {
        return Err(PanelError::UnknownRun(verdict.run_id.clone()));
    }
    let mut file = OpenOptions::new().read(true).append(true).create(true).open(panel).map_err(io(panel))?;
    file.lock().map_err(io(panel))?;
    let before = parse_panel(&read_all(&file, panel)?)?;
    if before.iter().any(|v| v.run_id == verdict.run_id && v.reviewer == verdict.reviewer) {
        return Err(PanelError::DuplicateVerdict { run: verdict.run_id.clone(), reviewer: verdict.reviewer.clone() });
    }
    file.write_all(&bytes(&verdict.to_cvalue())?).map_err(io(panel))?;
    file.sync_all().map_err(io(panel))
}

/// What the reviewers decided on the runs of one model on one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelGroup {
    pub task_id: String,
    pub declared_model: UntrustedText,
    pub reviewed_runs: u64,
    pub verdicts: u64,
    /// Adopt verdicts of all verdicts.
    pub human_adoption: Fraction,
    pub median_seconds: Fraction,
}

/// Computed adoptability of the runs of one model on one task, reviewed or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputedGroup {
    pub task_id: String,
    pub declared_model: UntrustedText,
    pub runs: u64,
    pub adoptable: Fraction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelReport {
    pub human: Vec<PanelGroup>,
    pub computed: Vec<ComputedGroup>,
}

impl PanelReport {
    /// Canonical JSON with the two rates in sections of their own (REQ-002).
    pub fn to_json(&self) -> Result<Vec<u8>, PanelError> {
        let count = |n: u64| CValue::Num(n as f64);
        let human = self.human.iter().map(|g| {
            object([
                ("declared_model", g.declared_model.to_cvalue()),
                ("human_adoption", g.human_adoption.to_cvalue()),
                ("median_seconds", g.median_seconds.to_cvalue()),
                ("reviewed_runs", count(g.reviewed_runs)),
                ("task_id", text(&g.task_id)),
                ("verdicts", count(g.verdicts)),
            ])
        });
        let computed = self.computed.iter().map(|g| {
            object([
                ("adoptable", g.adoptable.to_cvalue()),
                ("declared_model", g.declared_model.to_cvalue()),
                ("runs", count(g.runs)),
                ("task_id", text(&g.task_id)),
            ])
        });
        bytes(&object([
            ("computed_adoptability", CValue::Arr(computed.collect())),
            ("format", text(REPORT_FORMAT)),
            ("human_adoption", CValue::Arr(human.collect())),
        ]))
    }

    pub fn to_text(&self) -> String {
        // The model is text that an adapter chose.
        let mut out = String::from("human adoption (decided by reviewers)\n");
        for g in &self.human {
            let (a, m) = (g.human_adoption, g.median_seconds);
            out.push_str(&format!(
                "  {} [{:?}]: {}/{} of {} verdict(s) on {} run(s), median {} s\n",
                g.task_id,
                g.declared_model.text,
                a.num,
                a.den,
                g.verdicts,
                g.reviewed_runs,
                m.to_decimal_4()
            ));
        }
        out.push_str("computed adoptability (all runs, decided by the harness)\n");
        for g in &self.computed {
            let a = g.adoptable;
            out.push_str(&format!(
                "  {} [{:?}]: {}/{} of {} run(s)\n",
                g.task_id, g.declared_model.text, a.num, a.den, g.runs
            ));
        }
        out
    }
}

/// The middle value, or the mean of the two in the middle.
fn median(mut seconds: Vec<u32>) -> Result<Fraction, PanelError> {
    seconds.sort_unstable();
    let n = seconds.len();
    let at = |i: usize| seconds.get(i).copied().map_or(0, u64::from);
    let (low, high) = (at(n.saturating_sub(1) / 2), at(n / 2));
    Ok(Fraction::reduced(low + high, 2)?)
}

/// The report on the verdicts in `panel` (REQ-002). A verdict on a run that is not there is an error.
pub fn report(runs: &Path, panel: &Path) -> Result<PanelReport, PanelError> {
    let runs: Vec<ArchivedRunRecord> = reviewed_runs(runs)?.into_iter().map(|(_, r)| r).collect();
    // The rules of the suite report hold here too: no run twice, and one version of suite and harness.
    aggregate_runs(&runs)?;
    let runs: BTreeMap<String, ArchivedRunRecord> = runs.into_iter().map(|r| (r.run_id.clone(), r)).collect();
    let file = std::fs::File::open(panel).map_err(io(panel))?;
    type Key = (String, String);
    let key = |r: &ArchivedRunRecord| (r.task_id.clone(), r.declared_model.text.clone());
    let mut verdicts: BTreeMap<Key, Vec<Verdict>> = BTreeMap::new();
    for v in parse_panel(&read_all(file, panel)?)? {
        let run = runs.get(&v.run_id).ok_or_else(|| PanelError::UnknownRun(v.run_id.clone()))?;
        verdicts.entry(key(run)).or_default().push(v);
    }
    let mut human = Vec::new();
    for ((task_id, model), group) in verdicts {
        let adopted = group.iter().filter(|v| v.adopt).count() as u64;
        let reviewed: BTreeSet<&str> = group.iter().map(|v| v.run_id.as_str()).collect();
        human.push(PanelGroup {
            task_id,
            declared_model: UntrustedText::new(model),
            reviewed_runs: reviewed.len() as u64,
            verdicts: group.len() as u64,
            human_adoption: Fraction::reduced(adopted, group.len() as u64)?,
            median_seconds: median(group.iter().map(|v| v.seconds).collect())?,
        });
    }
    let mut all: BTreeMap<Key, (u64, u64)> = BTreeMap::new();
    for r in runs.values() {
        let (adoptable, n) = all.entry(key(r)).or_default();
        *adoptable += u64::from(r.adoptable);
        *n += 1;
    }
    let computed = all
        .into_iter()
        .map(|((task_id, model), (adoptable, runs))| {
            let adoptable = Fraction::reduced(adoptable, runs)?;
            Ok(ComputedGroup { task_id, declared_model: UntrustedText::new(model), runs, adoptable })
        })
        .collect::<Result<_, PanelError>>()?;
    Ok(PanelReport { human, computed })
}

/// Writes the review package into the new folder `out`: for each run `<review-id>/project`, the project as
/// the agent left it, and `<review-id>/task.txt`, what the agent was asked. `key` is a new file outside
/// it that says which review is which run. Returns the number of runs.
///
/// If a file would name the model or the adapter, nothing is handed out (REQ-003).
pub fn package(runs: &Path, out: &Path, key: &Path) -> Result<usize, PanelError> {
    let runs = reviewed_runs(runs)?;
    std::fs::create_dir(out).map_err(io(out))?;
    let real = |p: &Path| std::fs::canonicalize(p).map_err(io(p));
    let made = (|| {
        let beside = key.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        if real(beside)?.starts_with(real(out)?) {
            return Err(PanelError::Io("the key would lie in the review package".into()));
        }
        fill(&runs, out)
    })();
    let written = made.and_then(|reviews| {
        let doc = object([("format", text(KEY_FORMAT)), ("reviews", CValue::Obj(reviews))]);
        let bytes = bytes(&doc)?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(key).map_err(io(key))?;
        file.write_all(&bytes).map_err(io(key))
    });
    if written.is_err() {
        // Half a package must not be handed out. This folder was made above.
        std::fs::remove_dir_all(out).map_err(io(out))?;
    }
    written.map(|()| runs.len())
}

fn fill(runs: &[(PathBuf, ArchivedRunRecord)], out: &Path) -> Result<BTreeMap<String, CValue>, PanelError> {
    let harness = |e: crate::SandboxError| PanelError::Io(e.to_string());
    let mut reviews = BTreeMap::new();
    for (record, run) in runs {
        let mut random = [0u8; 8];
        getrandom::getrandom(&mut random).map_err(|e| PanelError::Io(format!("no random numbers: {e}")))?;
        let review: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let artifacts = record.parent().unwrap_or(Path::new("."));
        let run_dir =
            if artifacts.ends_with("artifacts") { artifacts.parent().unwrap_or(artifacts) } else { artifacts };
        let to = out.join(&review);
        std::fs::create_dir(&to).map_err(io(&to))?;
        collect::copy_dir(&run_dir.join("project"), &to.join("project")).map_err(harness)?;
        let task = crate::AgentTask::read(artifacts).map_err(harness)?;
        let file = to.join("task.txt");
        std::fs::write(&file, task.prompt).map_err(io(&file))?;
        let names = [run.declared_model.text.as_str(), run.adapter_name.as_str()];
        for rel in collect::files(&to).map_err(harness)? {
            let file = to.join(&rel);
            let content = std::fs::read(&file).map_err(io(&file))?;
            if names.iter().any(|n| names_it(&content, n) || names_it(rel.as_bytes(), n)) {
                return Err(PanelError::ModelNamed { run: run.run_id.clone(), file: rel });
            }
        }
        reviews.insert(review, text(&run.run_id));
    }
    Ok(reviews)
}

/// Whether `name` stands anywhere in `content`, in small or capital letters. Not only as a word of its own:
/// in a database file one text ends where the next begins.
fn names_it(content: &[u8], name: &str) -> bool {
    let name = name.trim().as_bytes();
    if name.is_empty() {
        return false;
    }
    content.windows(name.len()).any(|w| w.eq_ignore_ascii_case(name))
}
