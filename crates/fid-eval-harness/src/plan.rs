//! What a series of runs set out to do: `run-plan-<id>.json` beside the runs (spec nodes
//! `AGENT.HARNESS.RUN` and `AGENT.HARNESS.RECORD`).
//!
//! Without it a report could not say which tasks are missing, and three good runs of one easy task would look
//! like a result for the suite.

use crate::record::{bad, ArchivedRunRecord, RecordError, UntrustedText};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Format tag.
pub const PLAN_FORMAT: &str = "run-plan/v1";
/// How a plan file is called: this, an ID, and `.json`.
pub const PLAN_PREFIX: &str = "run-plan";
const MAX_PLAN: usize = 16 * 1024 * 1024;

/// An agent as reports tell agents apart: declared model, adapter and its version.
pub type Agent = (String, String, String);

pub(crate) fn agent_of(r: &ArchivedRunRecord) -> Agent {
    (r.declared_model.text.clone(), r.adapter_name.clone(), r.adapter_version.clone())
}

/// One series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPlan {
    /// A UUIDv7, so it says when the series began. Every run of the series names it.
    pub id: String,
    /// Every run that was started, with its task, from before its agent started.
    pub runs: BTreeMap<String, String>,
    pub agent: Agent,
    pub suite_version: String,
    /// Planned runs of each task.
    pub repeat: u64,
    /// Every task of the suite, chosen for the series or not.
    pub tasks: BTreeSet<String>,
    /// The tasks chosen for the series.
    pub chosen: BTreeSet<String>,
    /// Tasks that the harness would not run with this agent, and why.
    pub refused: BTreeMap<String, String>,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

impl RunPlan {
    pub fn to_json(&self) -> Result<Vec<u8>, RecordError> {
        let refused = self.refused.iter().map(|(t, why)| (t.clone(), text(why))).collect();
        let doc = BTreeMap::from([
            ("adapter_name".to_string(), text(&self.agent.1)),
            ("adapter_version".to_string(), text(&self.agent.2)),
            ("chosen".to_string(), CValue::Arr(self.chosen.iter().map(|t| text(t)).collect())),
            ("declared_model".to_string(), UntrustedText::new(self.agent.0.clone()).to_cvalue()),
            ("format".to_string(), text(PLAN_FORMAT)),
            ("id".to_string(), text(&self.id)),
            ("runs".to_string(), CValue::Obj(self.runs.iter().map(|(r, t)| (r.clone(), text(t))).collect())),
            ("refused".to_string(), CValue::Obj(refused)),
            ("repeat".to_string(), CValue::Num(self.repeat as f64)),
            ("suite_version".to_string(), text(&self.suite_version)),
            ("tasks".to_string(), CValue::Arr(self.tasks.iter().map(|t| text(t)).collect())),
        ]);
        to_canonical_bytes(&CValue::Obj(doc)).map_err(|e| bad("run-plan", e.to_string()))
    }

    pub fn from_json(bytes: &[u8], path: &str) -> Result<RunPlan, RecordError> {
        let CValue::Obj(mut m) = parse_with_limits(bytes, MAX_PLAN, 8).map_err(|e| bad(path, e.to_string()))? else {
            return Err(bad(path, "not an object"));
        };
        let mut string = |k: &str| match m.remove(k) {
            Some(CValue::Str(s)) => Ok(s),
            _ => Err(bad(path, format!("no text {k:?}"))),
        };
        if string("format")? != PLAN_FORMAT {
            return Err(bad(path, format!("the format is not {PLAN_FORMAT}")));
        }
        let (name, version, suite_version) =
            (string("adapter_name")?, string("adapter_version")?, string("suite_version")?);
        let id = string("id")?;
        let model = m.remove("declared_model").ok_or_else(|| bad(path, "no declared_model"))?;
        let model = UntrustedText::from_cvalue(&model, path, "declared_model")?.text;
        let repeat = match m.remove("repeat") {
            Some(CValue::Num(n)) if n >= 1.0 && n.fract() == 0.0 && n <= 1e9 => n as u64,
            _ => return Err(bad(path, "no number of repeats")),
        };
        let list = |v: Option<CValue>| match v {
            Some(CValue::Arr(all)) => {
                all.into_iter().map(|t| if let CValue::Str(t) = t { Some(t) } else { None }).collect()
            }
            _ => None,
        };
        let tasks: BTreeSet<String> = list(m.remove("tasks")).ok_or_else(|| bad(path, "no list of tasks"))?;
        let chosen: BTreeSet<String> = list(m.remove("chosen")).ok_or_else(|| bad(path, "no chosen tasks"))?;
        let mut texts = |k: &str| {
            let Some(CValue::Obj(all)) = m.remove(k) else { return Err(bad(path, format!("no {k}"))) };
            let one = |(k, v)| match v {
                CValue::Str(v) => Ok((k, v)),
                _ => Err(bad(path, format!("{k}: not a text"))),
            };
            all.into_iter().map(one).collect::<Result<BTreeMap<String, String>, _>>()
        };
        let (refused, runs) = (texts("refused")?, texts("runs")?);
        if !m.is_empty()
            || tasks.is_empty()
            || refused.keys().chain(&chosen).chain(runs.values()).any(|t| !tasks.contains(t))
        {
            return Err(bad(path, "unknown keys, no tasks, or a chosen or refused task that the suite does not have"));
        }
        Ok(RunPlan { id, runs, agent: (model, name, version), suite_version, repeat, tasks, chosen, refused })
    }
}

/// The plan files directly in `runs`, in order of their names.
pub fn read_plans(runs: &Path) -> Result<Vec<RunPlan>, RecordError> {
    let io = |e: std::io::Error| RecordError::Io { detail: format!("{}: {e}", runs.display()) };
    let mut files = Vec::new();
    for entry in std::fs::read_dir(runs).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().map_err(io)?.is_file() && name.starts_with(PLAN_PREFIX) && name.ends_with(".json") {
            files.push(entry.path());
        }
    }
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let place = p.display().to_string();
            let file = std::fs::File::open(&p).map_err(io)?;
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_PLAN as u64 + 1), &mut bytes).map_err(io)?;
            RunPlan::from_json(&bytes, &place)
        })
        .collect()
}

/// What is missing for one agent, of what was planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completeness {
    pub agent: Agent,
    /// The most runs that any task should have.
    pub planned_repeats: u64,
    pub tasks_without_runs: BTreeSet<String>,
    pub tasks_with_fewer_runs: BTreeSet<String>,
    pub refused: BTreeMap<String, String>,
    pub tasks_with_more_runs: BTreeSet<String>,
    /// Runs that a plan names and that are not there.
    pub missing_runs: BTreeSet<String>,
    /// Runs that no plan names, or that name another plan than the one that names them.
    pub unplanned_runs: BTreeSet<String>,
    /// Runs that began before their plan was written.
    pub runs_before_their_plan: BTreeSet<String>,
}

impl Completeness {
    pub fn is_complete(&self) -> bool {
        let sets = [
            &self.tasks_without_runs,
            &self.tasks_with_fewer_runs,
            &self.tasks_with_more_runs,
            &self.missing_runs,
            &self.unplanned_runs,
            &self.runs_before_their_plan,
        ];
        self.refused.is_empty() && sets.iter().all(|s| s.is_empty())
    }

    pub fn to_cvalue(&self) -> CValue {
        let set = |s: &BTreeSet<String>| CValue::Arr(s.iter().map(|t| text(t)).collect());
        CValue::Obj(BTreeMap::from([
            ("adapter_name".to_string(), text(&self.agent.1)),
            ("adapter_version".to_string(), text(&self.agent.2)),
            ("declared_model".to_string(), UntrustedText::new(self.agent.0.clone()).to_cvalue()),
            ("planned_repeats".to_string(), CValue::Num(self.planned_repeats as f64)),
            ("refused".to_string(), CValue::Obj(self.refused.iter().map(|(t, w)| (t.clone(), text(w))).collect())),
            ("missing_runs".to_string(), set(&self.missing_runs)),
            ("runs_before_their_plan".to_string(), set(&self.runs_before_their_plan)),
            ("tasks_with_fewer_runs".to_string(), set(&self.tasks_with_fewer_runs)),
            ("tasks_with_more_runs".to_string(), set(&self.tasks_with_more_runs)),
            ("tasks_without_runs".to_string(), set(&self.tasks_without_runs)),
            ("unplanned_runs".to_string(), set(&self.unplanned_runs)),
        ]))
    }
}

/// When a UUIDv7 was made, in milliseconds, as text that sorts by it.
fn time_of(id: &str) -> Option<String> {
    let id = fid_uuid::Uuid::parse(id).ok()?.to_string();
    let hex: String = id.chars().filter(|c| *c != '-').take(12).collect();
    (id.as_bytes().get(14) == Some(&b'7')).then_some(hex)
}

/// Compares `runs` with `plans`. Several series of an agent count
/// together, and their repeats add up: no run of any of them may be missing.
pub(crate) fn compare(plans: &[RunPlan], runs: &[&ArchivedRunRecord]) -> Vec<Completeness> {
    let mut by_agent: BTreeMap<&Agent, Vec<&RunPlan>> = BTreeMap::new();
    for p in plans {
        by_agent.entry(&p.agent).or_default().push(p);
    }
    let one = |(agent, plans): (&Agent, Vec<&RunPlan>)| {
        let planned = |t: &str| {
            let of = |p: &&&RunPlan| p.chosen.contains(t) && !p.refused.contains_key(t);
            plans.iter().filter(of).fold(0u64, |n, p| n.saturating_add(p.repeat))
        };
        let tasks: BTreeSet<&String> = plans.iter().flat_map(|p| &p.tasks).collect();
        let own: Vec<&&ArchivedRunRecord> = runs.iter().filter(|r| agent_of(r) == *agent).collect();
        let made = |t: &str| own.iter().filter(|r| r.task_id == t).count() as u64;
        let plan_of = |r: &ArchivedRunRecord| {
            let names = |p: &&&RunPlan| r.series.as_ref() == Some(&p.id) && p.runs.get(&r.run_id) == Some(&r.task_id);
            plans.iter().find(names)
        };
        let ids = |f: &dyn Fn(&ArchivedRunRecord) -> bool| {
            own.iter().filter(|r| f(r)).map(|r| r.run_id.clone()).collect::<BTreeSet<_>>()
        };
        let there = ids(&|_| true);
        let pick = |f: &dyn Fn(&str) -> bool| tasks.iter().filter(|t| f(t)).map(|t| t.to_string()).collect();
        Completeness {
            agent: agent.clone(),
            planned_repeats: tasks.iter().map(|t| planned(t)).max().unwrap_or(0),
            tasks_without_runs: pick(&|t| made(t) == 0),
            tasks_with_fewer_runs: pick(&|t| made(t) > 0 && made(t) < planned(t)),
            tasks_with_more_runs: pick(&|t| made(t) > planned(t)),
            missing_runs: plans.iter().flat_map(|p| p.runs.keys()).filter(|r| !there.contains(*r)).cloned().collect(),
            unplanned_runs: ids(&|r| plan_of(r).is_none()),
            // What gives no time gives no proof either.
            runs_before_their_plan: ids(&|r| {
                plan_of(r).is_some_and(|p| match (time_of(&p.id), time_of(&r.run_id)) {
                    (Some(plan), Some(run)) => run < plan,
                    _ => true,
                })
            }),
            // A task that ran in another series after all is no longer refused.
            refused: plans.iter().flat_map(|p| p.refused.clone()).filter(|(t, _)| made(t) == 0).collect(),
        }
    };
    by_agent.into_iter().map(one).collect()
}
