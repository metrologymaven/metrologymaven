//! FLOW.RUNNER.GATE. Only the selection is caller controlled. Package targets,
//! assistance, release and evidence come from the bound project.
use crate::{
    package::{Assistance, Gating, JobPackage, Metric},
    report::{day_index, AcceptanceStore, Verdict},
    values::{digest, fields, number, obj, s, signed_value, text, Fields},
};
use fid_canon::CValue as V;
use std::collections::{BTreeMap, BTreeSet};
pub const COMMAND: &str = "accept.evaluate_gate@1";
const STUDY: &str = "GATE-STUDY-FORMAT";
const REPORT: &str = "GATE-REPORT";
type R<T> = Result<T, &'static str>;
#[derive(Clone, Debug)]
pub struct Night {
    pub machine: String,
    pub date: String,
    pub job: String,
    pub variant: String,
    pub verdict: Verdict,
}
/// Check the backing report for each trend reference. A trend line by
/// itself is insufficient evidence for any machine.
pub fn nights(store: &AcceptanceStore) -> R<Vec<Night>> {
    let mut out = Vec::new();
    for trend in store.load_trends().map_err(|_| REPORT)? {
        store.verify_trend_record(&trend).map_err(|_| REPORT)?;
        let (report, _) = store.get_report(&trend.report).map_err(|_| REPORT)?;
        let package =
            report.packages.iter().find(|p| p.job == trend.job && p.variant == trend.variant).ok_or(REPORT)?;
        // A later promotion cannot turn an assisted or tracked pass into
        // historical evidence of an unassisted gating run.
        if package.non_gating {
            continue;
        }
        for machine in &report.machines {
            out.push(Night {
                machine: machine.id.clone(),
                date: trend.night.clone(),
                job: trend.job.clone(),
                variant: trend.variant.clone(),
                verdict: trend.verdict,
            });
        }
    }
    Ok(out)
}
pub struct Evidence<'a> {
    pub packages: &'a [JobPackage],
    pub history: &'a [Night],
    pub aggregates: &'a [V],
    pub release: &'a str,
    pub today: &'a str,
}
fn strings(reasons: &BTreeSet<&str>) -> V {
    V::Arr(reasons.iter().map(|x| s(x)).collect())
}
fn aggregate_index<'a>(e: &'a Evidence<'_>) -> R<BTreeMap<&'a str, &'a Fields>> {
    let mut index = BTreeMap::new();
    for v in e.aggregates {
        let o = fields(v).ok_or(STUDY)?;
        let mut raw = o.clone();
        let hash = raw.remove("digest").ok_or(STUDY)?;
        if text(&hash) != Some(digest(&V::Obj(raw)).ok_or(STUDY)?.as_str())
            || o.get("schema").and_then(text) != Some("study-aggregate@1")
        {
            return Err(STUDY);
        }
        if o.get("release").and_then(text).ok_or(STUDY)? != e.release {
            continue;
        }
        let job = o.get("job").and_then(text).ok_or(STUDY)?;
        if index.insert(job, o).is_some() {
            return Err(STUDY);
        }
    }
    Ok(index)
}
fn timing(summary: Option<&&Fields>, target: f64, causes: &mut BTreeSet<&'static str>) -> R<()> {
    let Some(o) = summary else {
        causes.insert("insufficient_partners");
        return Ok(());
    };
    let partners = o.get("partners").and_then(number).filter(|x| *x >= 0. && x.fract() == 0.).ok_or(STUDY)?;
    if partners < 3. {
        causes.insert("insufficient_partners");
    }
    if partners > 0. {
        let median = o.get("median_task_s").and_then(number).filter(|x| *x >= 0.).ok_or(STUDY)?;
        let max = o.get("max_partner_median_s").and_then(number).filter(|x| *x >= median).ok_or(STUDY)?;
        if median > target {
            causes.insert("median_over_target");
        }
        if max > 1.5 * target {
            causes.insert("partner_over_limit");
        }
    }
    Ok(())
}
fn machine_check(history: &[Night], p: &JobPackage, today: i64, causes: &mut BTreeSet<&'static str>) -> R<()> {
    let mut latest = BTreeMap::new();
    for n in history.iter().filter(|r| r.job == p.job_id && r.variant == p.variant_id) {
        let date = day_index(&n.date).ok_or(REPORT)?;
        if date > today || n.machine.is_empty() {
            continue;
        }
        let entry = latest.entry(&n.machine).or_insert((date, n.verdict));
        if date >= entry.0 {
            *entry = (date, n.verdict);
        }
    }
    let recent: Vec<_> = latest.values().filter(|(d, _)| today - d <= 7).collect();
    if recent.is_empty() {
        causes.insert("stale_nightly");
    } else if !recent.iter().any(|(_, v)| *v == Verdict::Pass) {
        causes.insert("job_failed");
    }
    Ok(())
}
pub fn evaluate(e: &Evidence<'_>, params: &V) -> R<V> {
    let p = fields(params).ok_or("GATE-PARAM")?;
    if p.keys().any(|k| !matches!(k.as_str(), "app" | "milestone" | "as_of")) {
        return Err("GATE-PARAM");
    }
    let arg = |k| p.get(k).and_then(text).filter(|x| !x.is_empty()).ok_or("GATE-PARAM");
    let app = arg("app")?;
    let milestone = arg("milestone")?;
    let as_of = if p.contains_key("as_of") { arg("as_of")? } else { e.today };
    let today = day_index(as_of).ok_or("GATE-PARAM")?;
    let index = aggregate_index(e)?;
    let mut excluded = BTreeMap::new();
    let mut groups: BTreeMap<&str, Vec<&JobPackage>> = BTreeMap::new();
    for package in e.packages.iter().filter(|p| p.app == app) {
        let reason = if package.gating != Gating::Gating {
            Some("tracked")
        } else if package.assistance != Assistance::Unassisted {
            Some("assisted")
        } else if !package.milestones.iter().any(|m| m == milestone) {
            Some("milestone")
        } else {
            None
        };
        if let Some(reason) = reason {
            excluded.insert(
                (&package.job_id, &package.variant_id),
                obj([("job", s(&package.job_id)), ("variant", s(&package.variant_id)), ("reason", s(reason))]),
            );
        } else {
            groups.entry(&package.job_id).or_default().push(package);
        }
    }
    let mut overall = BTreeSet::new();
    let mut jobs = vec![];
    if groups.is_empty() {
        overall.insert("no_packages");
    }
    for (job, variants) in groups {
        let mut machine = BTreeSet::new();
        let mut time = BTreeSet::new();
        for p in variants {
            machine_check(e.history, p, today, &mut machine)?;
            let target = p
                .time_targets
                .iter()
                .find(|t| t.metric == Metric::TaskS && t.seconds.is_finite() && t.seconds > 0.)
                .ok_or("GATE-TARGET")?;
            timing(index.get(job), target.seconds, &mut time)?;
        }
        let causes: BTreeSet<_> = machine.union(&time).copied().collect();
        overall.extend(&causes);
        jobs.push(obj([
            ("job", s(job)),
            ("machine", V::Bool(machine.is_empty())),
            ("time", V::Bool(time.is_empty())),
            ("causes", strings(&causes)),
        ]));
    }
    let status = if overall.is_empty() { "passed" } else { "failed" };
    signed_value(obj([
        ("app", s(app)),
        ("milestone", s(milestone)),
        ("as_of", s(as_of)),
        ("status", s(status)),
        ("jobs", V::Arr(jobs)),
        ("excluded", V::Arr(excluded.into_values().collect())),
        ("causes", strings(&overall)),
    ]))
    .ok_or(REPORT)
}
