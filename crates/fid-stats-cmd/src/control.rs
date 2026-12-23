//! Control charts (RPT.STATS.SPC.CHART). Points always come from the selected
//! data set. A frozen baseline supplies only the reference lines and their
//! provenance, even when the new sample is small.

use crate::chart::{chart_exclusions, chart_unit, ordinal_axis, piece_id, quantity_axis, series_json};
use crate::dataset::{Column, LimitState, Materialised};
use crate::dispatch::StatsSession;
use crate::freeze::scoped;
use crate::invoke::{obj, text};
use fid_canon::CValue;
use fid_chart_series::{
    validate, ChartSeries, ChartSeriesError, ContractVersion, Exclusion, Marker, Point, Provenance, RefKind, RefLine,
    ReviewStatus, SeriesKind, SeriesStatus, Unit, UnverifiedRef, MAX_EXCLUDED, MAX_POINTS,
};
use fid_stats::{
    constants, default_rule_set, evaluate_rules, limits, shipped_rule_set, subgroup_stats, subgroup_with_gaps,
    ChartType, ComputeLimits, LimitsOrInsufficient, Lines, RuleSet, RuleViolation, RulesetReason, StatsError,
    SubgroupMode, Subgrouping, TableRef, DEFAULT_MIN_SUBGROUPS, SHIPPED_RULE_SETS,
};
use std::fmt;

pub const CHART_ALGORITHM: &str = "stats.spc.chart@2.0.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    Stats(StatsError),
    Series(ChartSeriesError),
    FrozenSubgroupMismatch,
    FrozenUnitMismatch,
    InvalidMinimum,
    /// Some values are in another unit or in none, and no user has left them out.
    UnitsDiffer,
    /// Some values are no finite number, and no user has left them out.
    ValuesUnreadable,
    /// Some values and their limits are a size and a deviation, and no user has left them out.
    LimitsNotComparable,
    /// The values are asked for in the order of their times, and some have none.
    TimesMissing,
    /// Some times state their zone and some do not.
    TimesNotComparable,
    /// The values state different nominals.
    NominalsDiffer,
}

impl ControlError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Stats(e) => e.code(),
            Self::Series(e) => e.code(),
            Self::FrozenSubgroupMismatch => "stats.frozen_subgroup_mismatch",
            Self::FrozenUnitMismatch => "stats.frozen_unit_mismatch",
            Self::InvalidMinimum => "stats.invalid_min_subgroups",
            Self::UnitsDiffer => "stats.units_differ",
            Self::ValuesUnreadable => "stats.values_unreadable",
            Self::LimitsNotComparable => "stats.limits_not_comparable",
            Self::TimesMissing => "stats.times_missing",
            Self::TimesNotComparable => "stats.times_not_comparable",
            Self::NominalsDiffer => "stats.nominals_differ",
        }
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stats(e) => e.fmt(f),
            Self::Series(e) => e.fmt(f),
            Self::UnitsDiffer => write!(
                f,
                "{}: some values are in another unit or in none; exclude them, with a reason, or undo their import and repeat it with `unit`",
                self.code()
            ),
            Self::ValuesUnreadable => {
                write!(f, "{}: some values are no finite number; exclude them, with a reason", self.code())
            }
            Self::LimitsNotComparable => write!(
                f,
                "{}: some values cannot be compared with their limits, because one is a size and the other a deviation, or \
                 nothing shows which it is; undo their import and repeat it with lower_deviation and upper_deviation, or \
                 exclude them, with a reason",
                self.code()
            ),
            Self::TimesMissing => write!(
                f,
                "{}: some values have no time that can be read; exclude them, with a reason, or use the order \
                 part-sequence",
                self.code()
            ),
            Self::TimesNotComparable => write!(
                f,
                "{}: some values state the zone of their time and others do not, so nothing says which came first; use \
                 the order part-sequence, or exclude the ones or the others",
                self.code()
            ),
            Self::NominalsDiffer => write!(f, "{}: the values were given with different nominals", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for ControlError {}

impl From<StatsError> for ControlError {
    fn from(e: StatsError) -> Self {
        Self::Stats(e)
    }
}

impl From<ChartSeriesError> for ControlError {
    fn from(e: ChartSeriesError) -> Self {
        Self::Series(e)
    }
}

/// Keep the source panel with each finding. Index zero on the moving-range
/// panel refers to the interval between observations one and two.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlChart {
    /// What the order of the points rests on, if that is less than a time or a sequence number.
    pub order: Option<&'static str>,
    /// How many excluded readings have no known place in this order.
    pub without_place: u32,
    /// How many readings beside these the import of their file left out.
    pub rows_left_out: u32,
    /// How many files were left out at the import of these.
    pub files_left_out: u32,
    /// How many values have a unit that their source does not state.
    pub units_given: usize,
    pub location: ChartSeries,
    pub dispersion: ChartSeries,
    pub violations: Vec<(SeriesKind, RuleViolation)>,
}

/// Whether the values say anything together: none is left out for a fault that no user has judged.
pub(crate) fn complete(column: &Column) -> Result<(), ControlError> {
    match column.limits {
        LimitState::Units => Err(ControlError::UnitsDiffer),
        LimitState::Values => Err(ControlError::ValuesUnreadable),
        LimitState::Kinds => Err(ControlError::LimitsNotComparable),
        LimitState::Times => Err(ControlError::TimesMissing),
        LimitState::TimesMixed => Err(ControlError::TimesNotComparable),
        LimitState::Nominals => Err(ControlError::NominalsDiffer),
        LimitState::Model | LimitState::Rows(_) | LimitState::Differ | LimitState::Invalid => Ok(()),
    }
}

fn rule_set(name: Option<&str>) -> Result<RuleSet, StatsError> {
    let Some(name) = name else { return default_rule_set() };
    let &(id, version, _) = SHIPPED_RULE_SETS
        .iter()
        .find(|(id, version, _)| name == format!("{id}@{version}"))
        .ok_or(StatsError::RulesetInvalid { reason: RulesetReason::UnknownRuleSet })?;
    shipped_rule_set(id, version)
}

fn review(status: fid_stats::ReviewStatus) -> ReviewStatus {
    match status {
        fid_stats::ReviewStatus::Unverified => ReviewStatus::Unverified,
        fid_stats::ReviewStatus::ExpertReviewed => ReviewStatus::ExpertReviewed,
        fid_stats::ReviewStatus::ClaimedByFile => ReviewStatus::ClaimedByFile,
    }
}

fn exclusions(column: &Column, groups: &Subgrouping) -> Result<Vec<Exclusion>, StatsError> {
    let mut result = chart_exclusions(column)?;
    for (indices, reason) in &groups.excluded {
        if result.len().saturating_add(indices.len()) > MAX_EXCLUDED {
            return Err(StatsError::TooManyPoints);
        }
        result.extend(indices.iter().map(|&source_index| Exclusion { source_index, reason: reason.as_str().into() }));
    }
    result.sort_unstable_by_key(|e| e.source_index);
    Ok(result)
}

struct Panels<'a> {
    unit: Unit,
    column: &'a Column,
    groups: &'a Subgrouping,
    provenance: Provenance,
}

impl Panels<'_> {
    fn series(
        &self,
        kind: SeriesKind,
        values: &[f64],
        // The observation at which each moving range ends.
        ends: Option<&[u32]>,
        lines: Option<Lines>,
        rules: &RuleSet,
        violations: &mut Vec<(SeriesKind, RuleViolation)>,
    ) -> Result<ChartSeries, ControlError> {
        let mut points = Vec::with_capacity(values.len());
        for (index, &y) in values.iter().enumerate() {
            // MR(1,2) aligns with observation 2. A range has two sources and
            // a fixed subgroup may span pieces, so neither names one record.
            let ordinal = match ends {
                Some(ends) => *ends.get(index).ok_or(StatsError::InvalidSubgrouping)? as usize,
                None => index,
            };
            let (record, piece) = match self.groups.mode {
                SubgroupMode::FixedSize(_) => (None, None),
                SubgroupMode::Individuals if kind == SeriesKind::ControlMr => (None, None),
                mode => {
                    let entry = self
                        .groups
                        .groups
                        .get(ordinal)
                        .and_then(|g| g.first())
                        .and_then(|&i| self.column.entries.get(i as usize))
                        .ok_or(StatsError::InvalidSubgrouping)?;
                    let record = (mode == SubgroupMode::Individuals).then(|| entry.record.clone());
                    (record, Some(piece_id(&entry.piece)))
                }
            };
            points.push(Point {
                x: (ordinal + 1) as f64,
                y,
                record,
                piece,
                x_upper: None,
                x_label: None,
                markers: Vec::new(),
            });
        }
        let mut series = ChartSeries {
            contract: ContractVersion::CURRENT,
            kind,
            status: SeriesStatus::InsufficientData,
            x: ordinal_axis("stats.subgroup"),
            y: quantity_axis(self.unit),
            points,
            ref_lines: vec![],
            provenance: self.provenance.clone(),
        };
        if let Some(lines) = lines.filter(|_| !values.is_empty()) {
            let evaluation = evaluate_rules(values, &lines, rules)?;
            series.status = SeriesStatus::Ok;
            series.ref_lines = [(RefKind::Centre, lines.centre), (RefKind::Lcl, lines.lcl), (RefKind::Ucl, lines.ucl)]
                .into_iter()
                // The chart contract has only one spelling of a zero line.
                .map(|(kind, value)| RefLine { kind, value: value + 0., unit: self.unit })
                .collect();
            if evaluation.review != fid_stats::ReviewStatus::ExpertReviewed {
                series
                    .provenance
                    .unverified
                    .push(UnverifiedRef::RuleSet { set_id: evaluation.set_id, set_version: evaluation.set_version });
            }
            for v in evaluation.violations {
                let point = series.points.get_mut(v.index as usize).ok_or(StatsError::InvalidSubgrouping)?;
                point.markers.push(Marker::RuleViolation {
                    set_id: v.set_id.clone(),
                    set_version: v.set_version,
                    rule_id: v.rule_id.clone(),
                    review: review(v.review),
                });
                violations.push((kind, v));
            }
            // Rule evaluation is in declaration order, the series wire contract
            // sorts by the rule ID instead.
            for point in &mut series.points {
                point.markers.sort_unstable_by(Marker::canonical_cmp);
            }
        }
        validate(&series)?;
        Ok(series)
    }
}

/// Build both panels against a single materialisation. Never call the limits
/// kernel when using a frozen baseline. Combining its values with a different
/// chart unit would silently rescale the basis for decisions.
pub fn build_control_chart(
    session: &StatsSession,
    data: &Materialised,
    req: &ComputeLimits<'_>,
    rules: Option<&str>,
    ignore_frozen: bool,
) -> Result<ControlChart, ControlError> {
    let minimum = req.min_subgroups.unwrap_or(DEFAULT_MIN_SUBGROUPS);
    if minimum == 0 {
        return Err(ControlError::InvalidMinimum);
    }
    let column =
        data.chars.iter().find(|c| c.characteristic == req.characteristic).ok_or(StatsError::CharNotInDataset)?;
    complete(column)?;
    let n = req.subgrouping.size()?;
    let row_n = req.chart.constants_n(n)?;
    let location_rules = rule_set(rules)?;
    let dispersion_rules = default_rule_set()?;
    let name = scoped(data.query.as_deref(), req.characteristic);
    let frozen = if ignore_frozen { None } else { session.frozen.active_limits(&name, req.chart) };
    if let Some(record) = frozen {
        if record.limits.n != n {
            return Err(ControlError::FrozenSubgroupMismatch);
        }
        if record.limits.unit != column.unit {
            return Err(ControlError::FrozenUnitMismatch);
        }
    }
    let unit = chart_unit(column)?;
    // Refuse an oversized chart before allocating the potentially much
    // larger index partition. The actual size of a by-piece partition is
    // known only after grouping.
    let width = usize::from(n);
    let max_unused = match req.subgrouping {
        SubgroupMode::ByPiece(_) => MAX_EXCLUDED.saturating_sub(column.excluded.len()),
        _ => width - 1,
    };
    if column.entries.len() > MAX_POINTS * width + max_unused || column.excluded.len() > MAX_EXCLUDED {
        return Err(StatsError::TooManyPoints.into());
    }
    let pieces: Vec<_> = column.entries.iter().map(|e| &e.piece).collect();
    let groups = subgroup_with_gaps(&pieces, &column.gaps, req.subgrouping)?;
    if groups.groups.len() > MAX_POINTS {
        return Err(StatsError::TooManyPoints.into());
    }
    let excluded = exclusions(column, &groups)?;
    let values: Vec<_> = column.entries.iter().map(|e| e.value).collect();
    let stats = match subgroup_stats(&values, &groups) {
        Ok(s) => Some(s),
        Err(StatsError::InsufficientData) => None,
        Err(error) => return Err(error.into()),
    };
    let (table, lines) = if let Some(record) = frozen {
        let LimitsOrInsufficient::Values(v) = &record.limits.values else {
            return Err(StatsError::InsufficientData.into());
        };
        (record.limits.constants.clone(), Some(*v))
    } else {
        let k = constants(row_n)?;
        let used = groups.groups.len();
        let lines = match &stats {
            Some(s) if used >= minimum as usize => match limits(s, req.chart, &k) {
                // Individuals with no two readings in succession have no moving range.
                Err(StatsError::InsufficientData) => None,
                lines => Some(lines?),
            },
            _ => None,
        };
        (TableRef::from(&k), lines)
    };
    let reference = format!("{}@{}", table.id, table.version);
    let unverified = if table.status == fid_stats::ReviewStatus::ExpertReviewed {
        Vec::new()
    } else {
        vec![UnverifiedRef::Constants(reference.clone())]
    };
    let panels = Panels {
        column,
        groups: &groups,
        unit,
        provenance: Provenance {
            dataset_digest: data.digest,
            algorithm: CHART_ALGORITHM.into(),
            kernel_version: env!("CARGO_PKG_VERSION").into(),
            frozen_limits: frozen.map(|r| r.id.to_string()),
            binning_rule: None,
            constants: vec![reference],
            unverified,
            excluded,
        },
    };
    let (location_kind, dispersion_kind) = match req.chart {
        ChartType::XbarR => (SeriesKind::ControlXbar, SeriesKind::ControlR),
        ChartType::XbarS => (SeriesKind::ControlXbar, SeriesKind::ControlS),
        ChartType::Imr => (SeriesKind::ControlI, SeriesKind::ControlMr),
    };
    let centres = stats.as_ref().map(|s| s.means()).unwrap_or_default();
    let spreads = stats
        .as_ref()
        .map(|s| match req.chart {
            ChartType::XbarR => s.ranges(),
            ChartType::XbarS => s.sds(),
            ChartType::Imr => s.moving_ranges(),
        })
        .unwrap_or_default();
    let ends = stats.as_ref().filter(|_| req.chart == ChartType::Imr).map(|s| s.moving_range_ends());
    let mut violations = Vec::new();
    let location =
        panels.series(location_kind, centres, None, lines.map(|v| v.location), &location_rules, &mut violations)?;
    let dispersion = panels.series(
        dispersion_kind,
        spreads,
        ends,
        lines.map(|v| v.dispersion),
        &dispersion_rules,
        &mut violations,
    )?;
    Ok(ControlChart {
        order: column.order_note(),
        without_place: column.without_place,
        rows_left_out: column.rows_left_out,
        files_left_out: column.files_left_out,
        units_given: column.units_given(),
        location,
        dispersion,
        violations,
    })
}

pub fn control_json(
    session: &StatsSession,
    data: &Materialised,
    req: &ComputeLimits<'_>,
    rules: Option<&str>,
    ignore_frozen: bool,
) -> Result<CValue, ControlError> {
    let chart = build_control_chart(session, data, req, rules, ignore_frozen)?;
    control_value(&chart)
}

pub(crate) fn control_value(chart: &ControlChart) -> Result<CValue, ControlError> {
    let violations = chart
        .violations
        .iter()
        .map(|(kind, v)| {
            obj([
                ("series", text(kind.as_str())),
                ("index", CValue::Num(f64::from(v.index))),
                ("from", CValue::Num(f64::from(v.from))),
                ("to", CValue::Num(f64::from(v.to))),
                ("set_id", text(&v.set_id)),
                ("set_version", CValue::Num(f64::from(v.set_version))),
                ("rule_id", text(&v.rule_id)),
                ("review", text(v.review.as_str())),
            ])
        })
        .collect();
    Ok(obj([
        ("order", chart.order.map_or(CValue::Null, text)),
        ("without_place", CValue::Num(f64::from(chart.without_place))),
        ("rows_left_out", CValue::Num(f64::from(chart.rows_left_out))),
        ("files_left_out", CValue::Num(f64::from(chart.files_left_out))),
        ("units_given", CValue::Num(chart.units_given as f64)),
        ("location", series_json(&chart.location)?),
        ("dispersion", series_json(&chart.dispersion)?),
        ("violations", CValue::Arr(violations)),
    ]))
}
