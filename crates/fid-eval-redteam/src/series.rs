//! The run plans of the harness (run-plan/v1, AGENT.HARNESS.RECORD), and what is missing of what they promise.
//!
//! The harness writes `run-plan-<id>.json` before the first run of a series and names every run in it before
//! its agent starts. So a run that is gone is still named, and a series that was cut short still says how many
//! runs of each task there should be. This reads the whole file as strictly as the harness does: what the
//! harness would not read is no proof here either.

use fid_canon::{parse_with_limits, CValue};
use std::collections::{BTreeMap, BTreeSet};

const PLAN_FORMAT: &str = "run-plan/v1";
pub(crate) const MAX_PLAN: u64 = 16 * 1024 * 1024;
const KEYS: [&str; 11] = [
    "adapter_name",
    "adapter_version",
    "chosen",
    "declared_model",
    "format",
    "id",
    "refused",
    "repeat",
    "runs",
    "suite_version",
    "tasks",
];

/// One series of runs of one agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Series {
    pub id: String,
    /// Declared model, adapter and its version.
    pub agent: [String; 3],
    pub suite_version: String,
    /// Planned runs of each chosen task.
    pub repeat: u64,
    /// Every task of the suite.
    pub tasks: BTreeSet<String>,
    pub chosen: BTreeSet<String>,
    /// Tasks that the harness would not run with this agent, and why.
    pub refused: BTreeMap<String, String>,
    /// Every run that was started, with its task.
    pub runs: BTreeMap<String, String>,
}

impl Series {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Series, String> {
        let plan = match parse_with_limits(bytes, MAX_PLAN as usize, 8).map_err(|e| e.to_string())? {
            CValue::Obj(o) => o,
            _ => return Err("the plan is not an object".into()),
        };
        if let Some(k) = plan.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(format!("the plan has an unknown key {k:?}"));
        }
        let text = |k: &str| match plan.get(k) {
            Some(CValue::Str(t)) if !t.is_empty() => Ok(t.clone()),
            _ => Err(format!("the plan has no {k}")),
        };
        if text("format")? != PLAN_FORMAT {
            return Err(format!("the plan is not {PLAN_FORMAT}"));
        }
        let model = match plan.get("declared_model") {
            Some(CValue::Obj(m)) if m.get("untrusted") == Some(&CValue::Bool(true)) && m.len() == 2 => m.get("text"),
            _ => None,
        };
        let Some(CValue::Str(model)) = model else { return Err("the plan has no declared_model".into()) };
        let repeat = match plan.get("repeat") {
            Some(CValue::Num(n)) if *n >= 1.0 && n.fract() == 0.0 && *n <= 1e9 => *n as u64,
            _ => return Err("the plan has no number of repeats".into()),
        };
        let list = |k: &str| {
            let Some(CValue::Arr(all)) = plan.get(k) else { return Err(format!("the plan has no list of {k}")) };
            let one = |t: &CValue| match t {
                CValue::Str(t) => Ok(t.clone()),
                _ => Err(format!("{k}: not a text")),
            };
            all.iter().map(one).collect::<Result<BTreeSet<_>, _>>()
        };
        let texts = |k: &str| {
            let Some(CValue::Obj(all)) = plan.get(k) else { return Err(format!("the plan has no {k}")) };
            let one = |(k, v): (&String, &CValue)| match v {
                CValue::Str(v) => Ok((k.clone(), v.clone())),
                _ => Err(format!("{k}: not a text")),
            };
            all.iter().map(one).collect::<Result<BTreeMap<_, _>, _>>()
        };
        let series = Series {
            id: text("id")?,
            agent: [model.clone(), text("adapter_name")?, text("adapter_version")?],
            suite_version: text("suite_version")?,
            repeat,
            tasks: list("tasks")?,
            chosen: list("chosen")?,
            refused: texts("refused")?,
            runs: texts("runs")?,
        };
        let named = series.chosen.iter().chain(series.refused.keys()).chain(series.runs.values());
        match named.into_iter().find(|t| !series.tasks.contains(*t)) {
            Some(t) => Err(format!("the plan names the task {t:?}, which is not in its suite")),
            None => Ok(series),
        }
    }

    /// The runs that the plan names for each task, where they are not as many as it wants. A task that was
    /// refused and never ran wants none; one that ran after all wants every run.
    fn off_plan(&self) -> Vec<OffPlan> {
        let mut made: BTreeMap<&String, u64> = self.chosen.iter().map(|t| (t, 0)).collect();
        for task in self.runs.values() {
            let n = made.entry(task).or_default();
            *n = n.saturating_add(1);
        }
        let wanted = |t: &String, made: u64| {
            let none = !self.chosen.contains(t) || (made == 0 && self.refused.contains_key(t));
            if none {
                0
            } else {
                self.repeat
            }
        };
        let rows = made.into_iter().map(|(t, made)| OffPlan {
            series: self.id.clone(),
            task: t.clone(),
            planned: wanted(t, made),
            named: made,
        });
        rows.filter(|r| r.planned != r.named).collect()
    }
}

/// A task of which a plan names another number of runs than it wants.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct OffPlan {
    pub series: String,
    pub task: String,
    pub planned: u64,
    pub named: u64,
}

/// A run as its record tells it.
pub(crate) struct Made<'a> {
    pub run_id: &'a str,
    pub task: &'a str,
    pub agent: [&'a str; 3],
    pub series: Option<&'a str>,
}

/// What keeps the runs from being all that were planned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gaps {
    /// Runs that a plan names and that are not in the folder, or are there as runs of another series, task or agent.
    pub missing_runs: BTreeSet<String>,
    /// Runs that the plan they name does not have, or has for another task or agent.
    pub unplanned_runs: BTreeSet<String>,
    /// Runs that began before their plan was written, or of which that cannot be told.
    pub runs_before_their_plan: BTreeSet<String>,
    pub off_plan: Vec<OffPlan>,
}

impl Gaps {
    pub fn is_empty(&self) -> bool {
        *self == Gaps::default()
    }

    pub(crate) fn of(plans: &BTreeMap<String, Series>, runs: &[Made<'_>]) -> Gaps {
        let mut gaps = Gaps::default();
        // A run is that of a plan only if both say so. Else the run of another series could stand for one that is
        // gone.
        let plan_of = |r: &Made<'_>| {
            r.series.and_then(|s| plans.get(s)).filter(|p| {
                p.runs.get(r.run_id).map(String::as_str) == Some(r.task)
                    && p.agent.each_ref().map(String::as_str) == r.agent
            })
        };
        let mut there: BTreeSet<(&str, &str)> = BTreeSet::new();
        for r in runs {
            match plan_of(r) {
                None => {
                    gaps.unplanned_runs.insert(r.run_id.to_string());
                }
                Some(p) => {
                    there.insert((&p.id, r.run_id));
                    if !began_after(r.run_id, &p.id) {
                        gaps.runs_before_their_plan.insert(r.run_id.to_string());
                    }
                }
            }
        }
        for plan in plans.values() {
            let gone = plan.runs.keys().filter(|r| !there.contains(&(plan.id.as_str(), r.as_str())));
            gaps.missing_runs.extend(gone.cloned());
            gaps.off_plan.extend(plan.off_plan());
        }
        gaps
    }
}

/// Whether the UUIDv7 `run` is not older than the UUIDv7 `plan`.
fn began_after(run: &str, plan: &str) -> bool {
    matches!((made_at(run), made_at(plan)), (Some(run), Some(plan)) if run >= plan)
}

/// When a UUIDv7 was made, in milliseconds.
fn made_at(id: &str) -> Option<u64> {
    let b = id.as_bytes();
    let form = b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            14 => *c == b'7',
            _ => matches!(c, b'0'..=b'9' | b'a'..=b'f'),
        });
    let (high, low) = (id.get(..8)?, id.get(9..13)?);
    form.then(|| u64::from_str_radix(&format!("{high}{low}"), 16).ok()).flatten()
}
