//! R1 summaries and capability indices over an ordered, materialised data set.
//! The two families have distinct populations. A short subgroup tail remains
//! in the overall population and is excluded only from the within estimate.

use crate::dataset::{with_lost, Column, Materialised};
use fid_canon::CValue;
use fid_stats::{
    capability, subgroup, subgroup_stats, summary, within_sigma, BadInput, EstimatorId, Family, IndexPair, IndexValue,
    Stat, StatsError, SubgroupMode, SummaryValues, TableRef, DEFAULT_MIN_N, SUMMARY_ALGORITHM_ID,
};
use fid_types::Digest;

pub const CAPABILITY_ALGORITHM_ID: &str = "stats.cap.capability@1.0.0";
const KERNEL_VERSION: &str = env!("CARGO_PKG_VERSION");
const OVERALL: &str = "overall_sd@1";

/// IDs refer to the original observations and retain data-set order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Records<'a> {
    pub used: Vec<&'a str>,
    pub excluded: Vec<(&'a str, &'static str)>,
}

impl<'a> Records<'a> {
    fn from_column(column: &'a Column) -> Self {
        Self {
            used: column.entries.iter().map(|e| e.record.as_str()).collect(),
            excluded: column.excluded.iter().map(|(record, reason)| (record.as_str(), reason.as_str())).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatSummary<'a> {
    pub characteristic: &'a str,
    pub unit: &'a str,
    pub values: SummaryValues,
    pub records: Records<'a>,
    pub algorithm: &'static str,
    pub kernel_version: &'static str,
    pub dataset_digest: Digest,
}

fn observations(column: &Column) -> Result<Vec<f64>, StatsError> {
    if column.entries.iter().any(|r| r.kind != column.kind || r.unit != column.unit) {
        return Err(StatsError::MixedUnits);
    }
    Ok(column.entries.iter().map(|entry| entry.value).collect())
}

/// Compute one summary for every characteristic, including empty ones.
pub fn compute_summary(dataset: &Materialised) -> Result<Vec<StatSummary<'_>>, StatsError> {
    dataset
        .chars
        .iter()
        .map(|c| {
            Ok(StatSummary {
                characteristic: &c.characteristic,
                unit: &c.unit,
                values: summary(&observations(c)?)?,
                records: Records::from_column(c),
                algorithm: SUMMARY_ALGORITHM_ID,
                kernel_version: KERNEL_VERSION,
                dataset_digest: dataset.digest,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Within {
    NotRequested,
    NoTolerance,
    Pair(IndexPair),
}

/// Absence of the overall pair means the characteristic has no tolerance.
#[derive(Debug, Clone, PartialEq)]
pub struct CapabilityIndex<'a> {
    pub characteristic: &'a str,
    pub unit: &'a str,
    pub lsl: Option<f64>,
    pub usl: Option<f64>,
    pub min_n: u64,
    pub overall: Option<IndexPair>,
    pub within: Within,
    pub constants: Option<TableRef>,
    pub records: Records<'a>,
    pub within_records: Records<'a>,
    pub algorithm: &'static str,
    pub kernel_version: &'static str,
    pub dataset_digest: Digest,
}

// A request must have a valid combination even when no complete group
// survives. With one option absent the spec asks for overall indices only.
pub(crate) fn validate(mode: SubgroupMode, estimator: &EstimatorId) -> Result<(), StatsError> {
    let individuals = mode.size()? == 1;
    let moving = match estimator.as_str() {
        "mrbar_d2@1" => true,
        "rbar_d2@1" | "sbar_c4@1" | "pooled_sd@1" => false,
        _ => return Err(StatsError::BadCapabilityInput { reason: BadInput::BadEstimatorId }),
    };
    if individuals != moving {
        return Err(StatsError::EstimatorMismatch);
    }
    Ok(())
}

impl<'a> CapabilityIndex<'a> {
    fn pair(
        &self,
        family: Family,
        id: EstimatorId,
        n: u64,
        moments: Option<(f64, f64)>,
    ) -> Result<IndexPair, StatsError> {
        // The kernel validates the limits and applies its count gate before
        // computing any index. Empty and singleton populations always hit
        // that gate. Their unused numeric arguments never enter a result.
        let (mean, spread) = match moments {
            Some(pair) => pair,
            None if n < self.min_n => (0.0, 0.0),
            None => return Err(StatsError::InsufficientData),
        };
        capability(mean, spread, n, self.lsl, self.usl, self.min_n, family, id)
    }

    fn add_within(
        &mut self,
        column: &'a Column,
        values: &[f64],
        mode: SubgroupMode,
        estimator: EstimatorId,
    ) -> Result<(), StatsError> {
        let pieces: Vec<_> = column.entries.iter().map(|e| &e.piece).collect();
        let groups = subgroup(&pieces, mode)?;
        let mut excluded = vec![None; values.len()];
        for (indices, reason) in &groups.excluded {
            for &index in indices {
                *excluded.get_mut(index as usize).ok_or(StatsError::InvalidSubgrouping)? = Some(reason.as_str());
            }
        }
        let mut records = Records { used: Vec::new(), excluded: self.records.excluded.clone() };
        for (&record, reason) in self.records.used.iter().zip(excluded) {
            if let Some(reason) = reason {
                records.excluded.push((record, reason));
            } else {
                records.used.push(record);
            }
        }
        let n = records.used.len() as u64;
        let moments = if n >= 2 {
            let stats = subgroup_stats(values, &groups)?;
            let estimate = within_sigma(&stats, estimator.clone())?;
            self.constants = estimate.constants;
            Some((stats.grand_mean(), estimate.sigma))
        } else {
            None
        };
        self.within = Within::Pair(self.pair(Family::C, estimator, n, moments)?);
        self.within_records = records;
        Ok(())
    }
}

/// Compute Pp/Ppk for all toleranced columns. Cp/Cpk require both a
/// subgrouping and an estimator. No within-spread convention is implicit.
pub fn compute_capability(
    dataset: &Materialised,
    subgrouping: Option<SubgroupMode>,
    estimator: Option<EstimatorId>,
    min_n: Option<u64>,
) -> Result<Vec<CapabilityIndex<'_>>, StatsError> {
    let min_n = min_n.unwrap_or(DEFAULT_MIN_N);
    if min_n < 2 {
        return Err(StatsError::BadCapabilityInput { reason: BadInput::MinNTooSmall });
    }
    let request = subgrouping.zip(estimator);
    if let Some((mode, id)) = &request {
        validate(*mode, id)?;
    }
    let mut indices = Vec::with_capacity(dataset.chars.len());
    for c in &dataset.chars {
        let values = observations(c)?;
        let stats = summary(&values)?;
        let mut row = CapabilityIndex {
            characteristic: &c.characteristic,
            unit: &c.unit,
            lsl: c.lsl,
            usl: c.usl,
            min_n,
            overall: None,
            within: Within::NotRequested,
            constants: None,
            records: Records::from_column(c),
            within_records: Records::default(),
            algorithm: CAPABILITY_ALGORITHM_ID,
            kernel_version: KERNEL_VERSION,
            dataset_digest: dataset.digest,
        };
        if c.lsl.is_none() && c.usl.is_none() {
            row.within = Within::NoTolerance;
        } else {
            let moments = match (stats.mean, stats.std_dev) {
                (Stat::Value(mean), Stat::Value(sd)) => Some((mean, sd)),
                _ => None,
            };
            row.overall = Some(row.pair(Family::P, EstimatorId::new(OVERALL)?, stats.n, moments)?);
            if let Some((mode, id)) = &request {
                row.add_within(c, &values, *mode, id.clone())?;
            }
        }
        indices.push(row);
    }
    Ok(indices)
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn used(records: &Records<'_>) -> CValue {
    CValue::Arr(records.used.iter().map(|id| text(id)).collect())
}

fn excluded(records: &Records<'_>) -> CValue {
    CValue::Arr(records.excluded.iter().map(|(id, r)| obj([("record", text(id)), ("reason", text(r))])).collect())
}

fn stat(value: Stat) -> CValue {
    match value {
        Stat::Value(n) => CValue::Num(n),
        Stat::InsufficientData => text("INSUFFICIENT_DATA"),
    }
}

pub fn summary_json(dataset: &Materialised) -> Result<CValue, StatsError> {
    let rows = compute_summary(dataset)?
        .into_iter()
        .map(|r| {
            obj([
                ("char", text(r.characteristic)),
                ("unit", text(r.unit)),
                ("n", CValue::Num(r.values.n as f64)),
                ("mean", stat(r.values.mean)),
                ("min", stat(r.values.min)),
                ("max", stat(r.values.max)),
                ("range", stat(r.values.range)),
                ("std_dev", stat(r.values.std_dev)),
                ("used", used(&r.records)),
                ("excluded", excluded(&r.records)),
                ("dataset_digest", text(r.dataset_digest.as_str())),
                ("algorithm", text(r.algorithm)),
                ("kernel_version", text(r.kernel_version)),
            ])
        })
        .collect();
    Ok(with_lost(obj([("summaries", CValue::Arr(rows))]), &dataset.without_stage))
}

fn index(v: IndexValue) -> CValue {
    match v {
        IndexValue::Value(n) => CValue::Num(n),
        IndexValue::InsufficientData => text("INSUFFICIENT_DATA"),
        IndexValue::NotApplicable => text("NOT_APPLICABLE"),
        IndexValue::UndefinedZeroSpread => text("UNDEFINED_ZERO_SPREAD"),
    }
}

fn capability_row(r: CapabilityIndex<'_>) -> CValue {
    let (pp, ppk, side, status) = match r.overall {
        Some(p) => (index(p.potential), index(p.centred), text(p.side.as_str()), "OK"),
        None => (text("NO_TOLERANCE"), text("NO_TOLERANCE"), CValue::Null, "NO_TOLERANCE"),
    };
    let (cp, cpk, estimator) = match r.within {
        Within::Pair(c) => (index(c.potential), index(c.centred), text(c.estimator.as_str())),
        Within::NotRequested => (text("NOT_REQUESTED"), text("NOT_REQUESTED"), CValue::Null),
        Within::NoTolerance => (text("NO_TOLERANCE"), text("NO_TOLERANCE"), CValue::Null),
    };
    let constants = r.constants.map_or(CValue::Null, |k| {
        obj([("id", text(k.id)), ("version", text(k.version)), ("status", text(k.status.as_str()))])
    });
    obj([
        ("char", text(r.characteristic)),
        ("unit", text(r.unit)),
        ("status", text(status)),
        ("lsl", r.lsl.map_or(CValue::Null, CValue::Num)),
        ("usl", r.usl.map_or(CValue::Null, CValue::Num)),
        ("side", side),
        ("min_n", CValue::Num(r.min_n as f64)),
        ("n", CValue::Num(r.records.used.len() as f64)),
        ("pp", pp),
        ("ppk", ppk),
        ("overall_estimator", text(OVERALL)),
        ("used", used(&r.records)),
        ("excluded", excluded(&r.records)),
        ("within_n", CValue::Num(r.within_records.used.len() as f64)),
        ("cp", cp),
        ("cpk", cpk),
        ("within_estimator", estimator),
        ("within_used", used(&r.within_records)),
        ("within_excluded", excluded(&r.within_records)),
        ("constants", constants),
        ("dataset_digest", text(r.dataset_digest.as_str())),
        ("algorithm", text(r.algorithm)),
        ("kernel_version", text(r.kernel_version)),
    ])
}

pub fn capability_json(
    dataset: &Materialised,
    subgrouping: Option<SubgroupMode>,
    estimator: Option<EstimatorId>,
    min_n: Option<u64>,
) -> Result<CValue, StatsError> {
    let rows = compute_capability(dataset, subgrouping, estimator, min_n)?.into_iter().map(capability_row).collect();
    Ok(with_lost(obj([("indices", CValue::Arr(rows))]), &dataset.without_stage))
}
