//! R1 summaries and capability indices over an ordered, materialised data set.
//! The two families have distinct populations. A short subgroup tail remains
//! in the overall population and is excluded only from the within estimate.

use crate::dataset::{with_lost, Column, LimitState, Materialised, AS_STATED};
use fid_canon::CValue;
use fid_stats::{
    capability, constants, default_rule_set, evaluate_rules, limits, subgroup_stats, subgroup_with_gaps, summary,
    within_sigma, BadInput, ChartType, EstimatorId, Family, IndexPair, IndexValue, Stat, StatsError, SubgroupMode,
    SummaryValues, TableRef, DEFAULT_MIN_N, DEFAULT_MIN_SUBGROUPS, DEFAULT_RULE_SET, SUMMARY_ALGORITHM_ID,
};
use fid_types::Digest;

pub const CAPABILITY_ALGORITHM_ID: &str = "stats.cap.capability@2.0.0";
const KERNEL_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The status of values that are too far apart to compute with.
pub(crate) const OUT_OF_RANGE: &str = "OUT_OF_RANGE";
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
    /// The values are too far apart for their mean or spread to be a number. `values` then has only n.
    pub out_of_range: bool,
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
            let values = observations(c)?;
            let (found, out_of_range) = match summary(&values) {
                Err(StatsError::NonFiniteResult) => (SummaryValues { n: values.len() as u64, ..summary(&[])? }, true),
                found => (found?, false),
            };
            Ok(StatSummary {
                characteristic: &c.characteristic,
                unit: &c.unit,
                values: found,
                out_of_range,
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
    /// The limits give no index. The status is that of [`CapabilityIndex::refusal`].
    NoTolerance,
    Pair(IndexPair),
}

/// What a control chart of the same values says about the process. An index describes the parts to
/// come only while the process is stable, so every row says what was looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stability {
    /// No chart could be judged, for the reason named.
    NotChecked(&'static str),
    /// The points of the chart, and how many of them lie beyond its limits. None is no proof.
    Checked { chart: ChartType, points: u32, beyond: u32 },
}

/// Judge the subgroups that the within-subgroup estimate uses, or the single values without one,
/// against limits from the same data.
fn stability(
    column: &Column,
    values: &[f64],
    request: Option<&(SubgroupMode, EstimatorId)>,
) -> Result<Stability, StatsError> {
    let (mode, chart) = match request {
        None => (SubgroupMode::Individuals, ChartType::Imr),
        Some((mode, id)) => match id.as_str() {
            "mrbar_d2@1" => (*mode, ChartType::Imr),
            "rbar_d2@1" => (*mode, ChartType::XbarR),
            _ => (*mode, ChartType::XbarS),
        },
    };
    if column.of_catalog {
        return Ok(Stability::NotChecked("CATALOG"));
    }
    let few = Stability::NotChecked("TOO_FEW_SUBGROUPS");
    let pieces: Vec<_> = column.entries.iter().map(|e| &e.piece).collect();
    let groups = subgroup_with_gaps(&pieces, &column.gaps, mode)?;
    let points = u32::try_from(groups.groups.len()).map_err(|_| StatsError::TooManyPoints)?;
    if points < DEFAULT_MIN_SUBGROUPS {
        return Ok(few);
    }
    let stats = subgroup_stats(values, &groups)?;
    let lines = match limits(&stats, chart, &constants(chart.constants_n(mode.size()?)?)?) {
        Err(StatsError::InsufficientData) => return Ok(few),
        lines => lines?,
    };
    if lines.location.check().is_err() || lines.dispersion.check().is_err() {
        return Ok(Stability::NotChecked("ZERO_SPREAD"));
    }
    let spreads = match chart {
        ChartType::Imr => stats.moving_ranges(),
        ChartType::XbarR => stats.ranges(),
        ChartType::XbarS => stats.sds(),
    };
    let rules = default_rule_set()?;
    // Two panels, one point each per subgroup. A moving range ends at the later of its values.
    let mut beyond = std::collections::BTreeSet::new();
    for v in evaluate_rules(stats.means(), &lines.location, &rules)?.violations {
        beyond.insert(v.index);
    }
    for v in evaluate_rules(spreads, &lines.dispersion, &rules)?.violations {
        let ends = stats.moving_range_ends();
        beyond.insert(ends.get(v.index as usize).copied().unwrap_or(v.index));
    }
    let beyond = u32::try_from(beyond.len()).map_err(|_| StatsError::TooManyPoints)?;
    Ok(Stability::Checked { chart, points, beyond })
}

/// Absence of the overall pair means that the limits give no index: see [`Self::refusal`].
#[derive(Debug, Clone, PartialEq)]
pub struct CapabilityIndex<'a> {
    pub characteristic: &'a str,
    pub unit: &'a str,
    pub lsl: Option<f64>,
    pub usl: Option<f64>,
    pub limits: LimitState,
    pub stability: Stability,
    /// How many different pieces the used values are of. Repeats on one piece say nothing about others.
    pub pieces: u64,
    out_of_range: bool,
    column: &'a Column,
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
    pub(crate) fn stated(&self) -> bool {
        self.column.entries.iter().any(|e| e.stated)
    }

    pub(crate) fn units_given(&self) -> usize {
        self.column.units_given()
    }

    pub(crate) fn without_place(&self) -> u32 {
        self.column.without_place
    }

    pub(crate) fn rows_left_out(&self) -> u32 {
        self.column.rows_left_out
    }

    pub(crate) fn files_left_out(&self) -> u32 {
        self.column.files_left_out
    }

    pub(crate) fn order_note(&self) -> Option<&'static str> {
        self.column.order_note()
    }

    /// The status in place of every index, when the characteristic has no limits to compute one from.
    pub fn refusal(&self) -> Option<&'static str> {
        let faults = self.limits.refusal().or(self.out_of_range.then_some(OUT_OF_RANGE));
        faults.or((self.lsl.is_none() && self.usl.is_none()).then_some("NO_TOLERANCE"))
    }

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
        let (n, (mean, spread)) = match moments {
            Some(pair) => (n, pair),
            // Enough values, but none of them gives a spread.
            None => (0, (0.0, 0.0)),
        };
        // The pieces count, and not how often each was measured.
        let n = n.min(self.pieces);
        capability(mean, spread, n, self.lsl, self.usl, self.min_n, family, id)
    }

    fn compute(&mut self, values: &[f64], request: Option<&(SubgroupMode, EstimatorId)>) -> Result<(), StatsError> {
        let stats = summary(values)?;
        self.stability = match self.limits.fault() {
            Some(fault) => Stability::NotChecked(fault),
            None => stability(self.column, values, request)?,
        };
        if self.refusal().is_some() {
            self.within = Within::NoTolerance;
            return Ok(());
        }
        let moments = match (stats.mean, stats.std_dev) {
            (Stat::Value(mean), Stat::Value(sd)) => Some((mean, sd)),
            _ => None,
        };
        self.overall = Some(self.pair(Family::P, EstimatorId::new(OVERALL)?, stats.n, moments)?);
        if let Some((mode, id)) = request {
            self.add_within(self.column, values, *mode, id.clone())?;
        }
        Ok(())
    }

    fn add_within(
        &mut self,
        column: &'a Column,
        values: &[f64],
        mode: SubgroupMode,
        estimator: EstimatorId,
    ) -> Result<(), StatsError> {
        let pieces: Vec<_> = column.entries.iter().map(|e| &e.piece).collect();
        let groups = subgroup_with_gaps(&pieces, &column.gaps, mode)?;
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
            match within_sigma(&stats, estimator.clone()) {
                // Individuals with no two readings in succession have no moving range.
                Err(StatsError::InsufficientData) => None,
                estimate => {
                    let estimate = estimate?;
                    self.constants = estimate.constants;
                    Some((stats.grand_mean(), estimate.sigma))
                }
            }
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
        let mut row = CapabilityIndex {
            characteristic: &c.characteristic,
            unit: &c.unit,
            lsl: c.lsl,
            usl: c.usl,
            limits: c.limits,
            stability: Stability::NotChecked(OUT_OF_RANGE),
            pieces: c.entries.iter().map(|e| &e.piece).collect::<std::collections::BTreeSet<_>>().len() as u64,
            out_of_range: false,
            column: c,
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
        match row.compute(&values, request.as_ref()) {
            // One characteristic with values that are too far apart says nothing about the others.
            Err(StatsError::NonFiniteResult) => {
                row.out_of_range = true;
                (row.overall, row.within, row.constants) = (None, Within::NoTolerance, None);
                row.within_records = Records::default();
            }
            done => done?,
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

fn excluded(dataset: &Materialised, records: &Records<'_>) -> CValue {
    dataset.excluded_json(records.excluded.iter().copied())
}

fn stat(value: Stat) -> CValue {
    match value {
        Stat::Value(n) => CValue::Num(n),
        Stat::InsufficientData => text("INSUFFICIENT_DATA"),
    }
}

fn column_of<'a>(dataset: &'a Materialised, characteristic: &str) -> Option<&'a Column> {
    dataset.chars.iter().find(|c| c.characteristic == characteristic)
}

fn units_given(dataset: &Materialised, characteristic: &str) -> CValue {
    CValue::Num(column_of(dataset, characteristic).map_or(0, Column::units_given) as f64)
}

pub fn summary_json(dataset: &Materialised) -> Result<CValue, StatsError> {
    let rows = compute_summary(dataset)?
        .into_iter()
        .map(|r| {
            let stat = |v| if r.out_of_range { text(OUT_OF_RANGE) } else { stat(v) };
            let column = column_of(dataset, r.characteristic);
            obj([
                ("rows_left_out", column.map_or(CValue::Null, |c| c.left_out(c.rows_left_out))),
                ("files_left_out", column.map_or(CValue::Null, |c| c.left_out(c.files_left_out))),
                ("units_given", units_given(dataset, r.characteristic)),
                ("char", text(r.characteristic)),
                ("unit", text(r.unit)),
                ("n", CValue::Num(r.values.n as f64)),
                ("mean", stat(r.values.mean)),
                ("min", stat(r.values.min)),
                ("max", stat(r.values.max)),
                ("range", stat(r.values.range)),
                ("std_dev", stat(r.values.std_dev)),
                ("used", used(&r.records)),
                ("excluded", excluded(dataset, &r.records)),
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

/// What a reader must know of values that another program or a person has stated.
fn source(column: &Column) -> CValue {
    if !column.entries.iter().any(|e| e.stated) {
        return CValue::Null;
    }
    let without = column.entries.iter().filter(|e| e.outcome == "NOT_DECIDABLE" && !e.contradicted).count();
    obj([
        ("values", text(AS_STATED)),
        ("order", column.order_note().map_or(CValue::Null, text)),
        ("without_status", CValue::Num(without as f64)),
        ("without_place", column.left_out(column.without_place)),
        ("rows_left_out", column.left_out(column.rows_left_out)),
        ("files_left_out", column.left_out(column.files_left_out)),
        ("contradicted", column.contradicted()),
    ])
}

fn stability_json(s: Stability) -> CValue {
    let (status, reason, chart, points, beyond) = match s {
        Stability::NotChecked(reason) => ("NOT_CHECKED", text(reason), CValue::Null, 0, 0),
        Stability::Checked { chart, points, beyond } => {
            let status = if beyond == 0 { "NO_SIGNAL" } else { "SIGNALS" };
            (status, CValue::Null, text(chart.as_str()), points, beyond)
        }
    };
    obj([
        ("status", text(status)),
        ("reason", reason),
        ("chart", chart),
        ("rule_set", text(&format!("{}@{}", DEFAULT_RULE_SET.0, DEFAULT_RULE_SET.1))),
        ("points", CValue::Num(f64::from(points))),
        ("points_beyond_limits", CValue::Num(f64::from(beyond))),
    ])
}

fn capability_row(dataset: &Materialised, r: CapabilityIndex<'_>) -> CValue {
    let refusal = r.refusal().unwrap_or("NO_TOLERANCE");
    let none = || text(refusal);
    let (pp, ppk, side, status) = match r.overall {
        Some(p) => (index(p.potential), index(p.centred), text(p.side.as_str()), "OK"),
        None => (none(), none(), CValue::Null, refusal),
    };
    let (cp, cpk, estimator) = match r.within {
        Within::Pair(c) => (index(c.potential), index(c.centred), text(c.estimator.as_str())),
        Within::NotRequested => (text("NOT_REQUESTED"), text("NOT_REQUESTED"), CValue::Null),
        Within::NoTolerance => (none(), none(), CValue::Null),
    };
    let constants = r.constants.map_or(CValue::Null, |k| {
        obj([("id", text(&k.id)), ("version", text(&k.version)), ("status", text(k.status.as_str()))])
    });
    obj([
        ("char", text(r.characteristic)),
        ("unit", text(r.unit)),
        ("status", text(status)),
        ("lsl", r.lsl.map_or(CValue::Null, CValue::Num)),
        ("usl", r.usl.map_or(CValue::Null, CValue::Num)),
        (
            "limits_stated",
            match r.limits {
                LimitState::Rows(rows) => CValue::Num(f64::from(rows)),
                _ => CValue::Null,
            },
        ),
        ("side", side),
        ("stability", stability_json(r.stability)),
        ("uncertainty", text("NOT_EVALUATED")),
        ("pieces", CValue::Num(r.pieces as f64)),
        ("source", source(r.column)),
        ("units_given", CValue::Num(r.column.units_given() as f64)),
        ("min_n", CValue::Num(r.min_n as f64)),
        ("n", CValue::Num(r.records.used.len() as f64)),
        ("pp", pp),
        ("ppk", ppk),
        ("overall_estimator", text(OVERALL)),
        ("used", used(&r.records)),
        ("excluded", excluded(dataset, &r.records)),
        ("within_n", CValue::Num(r.within_records.used.len() as f64)),
        ("cp", cp),
        ("cpk", cpk),
        ("within_estimator", estimator),
        ("within_used", used(&r.within_records)),
        ("within_excluded", excluded(dataset, &r.within_records)),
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
    let rows = compute_capability(dataset, subgrouping, estimator, min_n)?;
    let rows = rows.into_iter().map(|r| capability_row(dataset, r)).collect();
    Ok(with_lost(obj([("indices", CValue::Arr(rows))]), &dataset.without_stage))
}
