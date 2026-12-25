//! Canonical regression comparison (PLAT.HW.RUN.COMPARE).
use crate::{
    bench_schema::{BenchResult, Better, MetricResult, Status, Suite},
    os_eol::Date,
    ref_machines::{is_comparable, RefMachines},
};
use fid_canon::{to_canonical_bytes, CValue as V};
use std::collections::BTreeMap;

type Key<'a> = (&'a str, &'a str, &'a str);
pub struct Release {
    pub date: Date,
    pub results: Vec<BenchResult>,
}

impl Release {
    fn version(&self) -> Option<&str> {
        self.results.first().map(|d| d.context.app_version.as_str())
    }
    fn index(&self, machines: &RefMachines) -> Result<BTreeMap<Key<'_>, &MetricResult>, String> {
        let mut out = BTreeMap::new();
        for doc in &self.results {
            let machine = doc.context.machine.as_str();
            if !machines.machines.iter().any(|m| m.name == machine) {
                return Err(format!("UnknownMachine {machine}"));
            }
            if Some(doc.context.app_version.as_str()) != self.version() {
                return Err("mixed release versions".into());
            }
            for w in &doc.workloads {
                for m in &w.metrics {
                    if out.insert((machine, w.id.as_str(), m.name.as_str()), m).is_some() {
                        return Err(format!("duplicate metric {machine} {} {}", w.id, m.name));
                    }
                }
            }
        }
        Ok(out)
    }
}

fn string(s: &str) -> V {
    V::Str(s.into())
}
fn number(value: Option<f64>) -> V {
    value.map_or(V::Null, |x| V::Num(if x.abs() < 1e12 { (x * 1e4).round() / 1e4 } else { x }))
}

/// The signed change is always (current - previous) / previous.
/// The direction only affects classification. Zero baselines have no finite ratio.
pub fn compare(
    current: &Release,
    previous: &Release,
    machines: &RefMachines,
    suite: &Suite,
    threshold: f64,
) -> Result<Vec<u8>, String> {
    if !threshold.is_finite() || threshold < 0.0 {
        return Err("invalid threshold".into());
    }
    if current.date < previous.date {
        return Err("reversed release dates".into());
    }
    let old = previous.index(machines)?;
    let mut rows = Vec::new();
    let mut regressed = 0u32;
    let definitions: BTreeMap<_, _> = suite
        .workloads
        .iter()
        .flat_map(|w| w.metrics.iter().map(move |m| ((w.id.as_str(), m.name.as_str()), m)))
        .collect();
    let prior_machines: BTreeMap<_, _> = old.keys().map(|k| (k.0, ())).collect();
    for (key @ (machine, workload, metric), cur) in current.index(machines)? {
        let registered = machines.machines.iter().find(|m| m.name == machine).ok_or("UnknownMachine")?;
        let def =
            definitions.get(&(workload, metric)).ok_or_else(|| format!("unknown suite metric {workload}.{metric}"))?;
        if cur.unit != def.unit {
            return Err(format!("invalid unit {workload}.{metric}"));
        }
        let prev = old.get(&key);
        let mut change = None;
        let verdict = if !is_comparable(registered, previous.date, current.date)
            || prev.is_some_and(|p| p.dataset_sha256 != cur.dataset_sha256 || p.unit != cur.unit)
        {
            "not_comparable"
        } else if cur.status != Status::Ok || prev.is_some_and(|p| p.status != Status::Ok) {
            "not_ok"
        } else if let Some(prior) = prev {
            let a = prior.median.ok_or("missing previous median")?;
            let b = cur.median.ok_or("missing current median")?;
            if a == 0.0 && b != 0.0 {
                "not_comparable"
            } else {
                let delta = if a == 0.0 { 0.0 } else { (b - a) / a };
                if !delta.is_finite() {
                    return Err("non-finite regression ratio".into());
                }
                change = Some(delta);
                let worse = if def.better == Better::Lower { delta } else { -delta };
                if worse > threshold {
                    regressed += 1;
                    "regressed"
                } else if worse < 0.0 {
                    "improved"
                } else {
                    "ok"
                }
            }
        } else if prior_machines.contains_key(machine) {
            "new_metric"
        } else {
            "missing_previous"
        };
        rows.push(V::Obj(BTreeMap::from([
            ("machine".into(), string(machine)),
            ("workload".into(), string(workload)),
            ("metric".into(), string(metric)),
            ("unit".into(), string(cur.unit.as_str())),
            ("previous".into(), number(prev.and_then(|p| p.median))),
            ("current".into(), number(cur.median)),
            ("change".into(), number(change)),
            ("verdict".into(), string(verdict)),
        ])));
    }
    let out = V::Obj(BTreeMap::from([
        ("schema_version".into(), V::Num(1.0)),
        ("threshold".into(), V::Num(threshold)),
        ("regressed_count".into(), V::Num(regressed.into())),
        ("rows".into(), V::Arr(rows)),
        ("release".into(), string(current.version().ok_or("empty current results")?)),
        ("previous_release".into(), previous.version().map_or(V::Null, string)),
    ]));
    to_canonical_bytes(&out).map_err(|e| e.to_string())
}
