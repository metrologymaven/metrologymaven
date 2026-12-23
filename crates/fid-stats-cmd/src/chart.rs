//! Trend and histogram producers for `stats.build_chart@1` (RPT.STATS.TREND.BUILD).
//! The caller materialises the requested order first. Never re-sort here:
//! order participates in exclusions, tie-breaking and the data-set digest.

use crate::dataset::{Column, Materialised, PieceId, Reading};
use crate::definition::OrderKey;
use fid_canon::CValue;
use fid_chart_series::{
    validate, Axis, AxisKind, ChartSeries, ChartSeriesError, ContractVersion, Exclusion, InvalidReason, Marker, Point,
    Provenance, Quantity, RefKind, RefLine, SeriesKind, SeriesStatus, Unit, MAX_EXCLUDED, MAX_ID_BYTES, MAX_POINTS,
};
use fid_stats::{histogram, BinRule, StatsError};
use std::fmt;

pub const TREND_ALGORITHM_ID: &str = "stats.trend.series@1.0.0";
pub const HISTOGRAM_ALGORITHM_ID: &str = "stats.trend.histogram@1.0.0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind {
    Trend,
    Histogram,
}

impl ChartKind {
    pub fn parse(s: &str) -> Result<Self, ChartError> {
        match s {
            "trend" | "TREND" => Ok(Self::Trend),
            "histogram" | "HISTOGRAM" => Ok(Self::Histogram),
            _ => Err(ChartError::BadParams("kind")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChartError {
    Stats(StatsError),
    Series(ChartSeriesError),
    BadParams(&'static str),
    BadRule,
    /// The rows state different limits, or a pair that is none. A chart without its limit lines would
    /// look like that of a characteristic without a tolerance.
    Limits(&'static str),
}

impl ChartError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Stats(e) => e.code(),
            Self::Series(e) => e.code(),
            Self::BadParams(_) => "bad_params",
            Self::BadRule => "stats.bad_binning",
            Self::Limits("LIMITS_DIFFER") => "stats.limits_differ",
            Self::Limits("UNITS_DIFFER") => "stats.units_differ",
            Self::Limits("VALUES_UNREADABLE") => "stats.values_unreadable",
            Self::Limits("LIMITS_NOT_COMPARABLE") => "stats.limits_not_comparable",
            Self::Limits("TIMES_MISSING") => "stats.times_missing",
            Self::Limits("TIMES_NOT_COMPARABLE") => "stats.times_not_comparable",
            Self::Limits("NOMINALS_DIFFER") => "stats.nominals_differ",
            Self::Limits(_) => "stats.limits_invalid",
        }
    }
}

impl fmt::Display for ChartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stats(e) => e.fmt(f),
            Self::Series(e) => e.fmt(f),
            Self::BadParams(field) => write!(f, "{}: {field}", self.code()),
            Self::BadRule => f.write_str(self.code()),
            Self::Limits("LIMITS_DIFFER") => {
                write!(
                    f,
                    "{}: the values were given with different limits; choose the runs of one tolerance",
                    self.code()
                )
            }
            Self::Limits("UNITS_DIFFER") => {
                write!(
                    f,
                    "{}: some values are in another unit or in none; exclude them, with a reason, or undo their import and repeat it with `unit`",
                    self.code()
                )
            }
            Self::Limits("VALUES_UNREADABLE") => {
                write!(f, "{}: some values are no finite number; exclude them, with a reason", self.code())
            }
            Self::Limits("LIMITS_NOT_COMPARABLE") => write!(
                f,
                "{}: some values cannot be compared with their limits, because one is a size and the other a deviation, or \
                 nothing shows which it is; undo their import and repeat it with lower_deviation and upper_deviation, or \
                 exclude them, with a reason",
                self.code()
            ),
            Self::Limits("TIMES_MISSING") => write!(
                f,
                "{}: some values have no time that can be read; exclude them, with a reason, or use the order \
                 part-sequence",
                self.code()
            ),
            Self::Limits("TIMES_NOT_COMPARABLE") => write!(
                f,
                "{}: some values state the zone of their time and others do not, so nothing says which came first; \
                 use the order part-sequence, or exclude the ones or the others",
                self.code()
            ),
            Self::Limits("NOMINALS_DIFFER") => {
                write!(f, "{}: the values were given with different nominals", self.code())
            }
            Self::Limits(_) => write!(f, "{}: the lower limit is not below the upper one", self.code()),
        }
    }
}
impl std::error::Error for ChartError {}
impl From<StatsError> for ChartError {
    fn from(e: StatsError) -> Self {
        Self::Stats(e)
    }
}
impl From<ChartSeriesError> for ChartError {
    fn from(e: ChartSeriesError) -> Self {
        Self::Series(e)
    }
}

/// Shared CLI, MCP and dashboard syntax. The kernel checks numeric bounds
/// before checking for observations, including when a tile has no data yet.
pub fn parse_rule(s: &str) -> Result<BinRule, ChartError> {
    if s.len() > 128 {
        return Err(ChartError::BadRule);
    }
    let mut fields = s.split(':');
    let rule = match (fields.next(), fields.next(), fields.next(), fields.next()) {
        (Some("sturges@1"), None, None, None) => BinRule::Sturges,
        (Some("fixed_count@1"), Some(k), None, None) if k.bytes().all(|b| b.is_ascii_digit()) => {
            BinRule::FixedCount { k: k.parse().map_err(|_| ChartError::BadRule)? }
        }
        (Some("fixed_width@1"), Some(width), Some(anchor), None) => BinRule::FixedWidth {
            width: width.parse().map_err(|_| ChartError::BadRule)?,
            anchor: anchor.parse().map_err(|_| ChartError::BadRule)?,
        },
        _ => return Err(ChartError::BadRule),
    };
    match histogram(&[], &rule) {
        Err(StatsError::InsufficientData) | Ok(_) => Ok(rule),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn chart_unit(column: &Column) -> Result<Unit, StatsError> {
    let unit = Unit::from_symbol(&column.unit).ok_or(StatsError::MixedUnits)?;
    if !Quantity::of(unit).as_str().eq_ignore_ascii_case(&column.kind)
        || column.entries.iter().any(|e| e.unit != column.unit || e.kind != column.kind)
    {
        return Err(StatsError::MixedUnits);
    }
    Ok(unit)
}

pub(crate) fn quantity_axis(unit: Unit) -> Axis {
    Axis { kind: AxisKind::Quantity { quantity: Quantity::of(unit), unit }, label_key: "stats.value".into() }
}

pub(crate) fn ordinal_axis(label_key: &str) -> Axis {
    Axis { kind: AxisKind::Ordinal, label_key: label_key.into() }
}

/// Source indices address the materialised column: ordered used entries
/// first, then the ordered data-set exclusion list. SPC exclusions therefore
/// still index the same used entries as the subgrouping kernel.
pub(crate) fn chart_exclusions(column: &Column) -> Result<Vec<Exclusion>, StatsError> {
    if column.excluded.len() > MAX_EXCLUDED {
        return Err(StatsError::TooManyPoints);
    }
    column
        .excluded
        .iter()
        .enumerate()
        .map(|(i, (_, reason))| {
            let source_index =
                u32::try_from(column.entries.len().saturating_add(i)).map_err(|_| StatsError::TooManyPoints)?;
            Ok(Exclusion { source_index, reason: reason.as_str().into() })
        })
        .collect()
}

/// The chart ID grammar excludes the slash in a data-set piece name.
/// Prefix the project byte length so embedded colons cannot merge two
/// different pairs. Long or non-ASCII names use a disjoint digest namespace.
pub(crate) fn piece_id((project, run): &PieceId) -> String {
    let id = format!("{}:{project}:{run}", project.len());
    if id.len() <= MAX_ID_BYTES && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b)) {
        id
    } else {
        fid_canon::digest_bytes(id.as_bytes()).to_string()
    }
}

fn ref_lines(c: &Column, unit: Unit) -> Vec<RefLine> {
    [(RefKind::Nominal, c.nominal), (RefKind::Lsl, c.lsl), (RefKind::Usl, c.usl)]
        .into_iter()
        .filter_map(|(kind, value)| {
            let value = value?;
            // The contract requires a single spelling for coincident zero
            // reference lines. Point payloads retain the original sign.
            Some(RefLine { kind, unit, value: if value == 0.0 { 0.0 } else { value } })
        })
        .collect()
}

/// A time to read: in UTC with a `Z`, or without one if the source does not state the zone.
fn clock(ms: i64, local: bool) -> String {
    let (day, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    // Years that begin in March, in eras of 400 years.
    let z = day + 719_468;
    let (era, of_era) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let (d, month) = (of_year - (153 * m + 2) / 5 + 1, if m < 10 { m + 3 } else { m - 9 });
    let year = year + era * 400 + i64::from(month <= 2);
    let (s, thousandth) = (rest / 1000, rest % 1000);
    let fraction = if thousandth == 0 { String::new() } else { format!(".{thousandth:03}") };
    let zone = if local { "" } else { "Z" };
    format!("{year:04}-{month:02}-{d:02}T{:02}:{:02}:{:02}{fraction}{zone}", s / 3600, s / 60 % 60, s % 60)
}

fn trend_point(entry: &Reading, index: usize, order: OrderKey) -> Result<Point, ChartError> {
    if !entry.value.is_finite() {
        return Err(StatsError::NonFinite { index }.into());
    }
    let label = match order {
        OrderKey::PartSequence => entry.key.0.to_string(),
        OrderKey::RunTime if entry.stated => clock(entry.key.0, entry.local_time),
        OrderKey::RunTime => format!("UTC {} ms", entry.key.0),
        OrderKey::Stage => entry.stage_label.as_ref().or(entry.stage.as_ref()).cloned().ok_or_else(|| {
            ChartSeriesError::Invalid { field: format!("points[{index}].x_label"), reason: InvalidReason::Missing }
        })?,
    };
    // Decision markers always come from the journal. Tolerance lines
    // alone cannot reproduce the original decision rule or uncertainty.
    let markers = match entry.outcome.as_str() {
        "NONCONFORMS" => vec![Marker::OutOfTolerance],
        // The contract has one marker for a point without a verdict. A point without any marker conforms.
        "INDETERMINATE" | "NOT_DECIDABLE" => vec![Marker::Indeterminate],
        _ => Vec::new(),
    };
    Ok(Point {
        x: (index + 1) as f64,
        y: entry.value,
        x_upper: None,
        x_label: Some(label),
        record: Some(entry.record.clone()),
        piece: Some(piece_id(&entry.piece)),
        markers,
    })
}

fn histogram_points(column: &Column, rule: BinRule) -> Result<Vec<Point>, ChartError> {
    let values: Vec<_> = column.entries.iter().map(|e| e.value).collect();
    let bins = match histogram(&values, &rule) {
        Err(StatsError::InsufficientData) if values.is_empty() => return Ok(Vec::new()),
        other => other?,
    };
    Ok(bins
        .edges
        .windows(2)
        .zip(bins.counts)
        .map(|(edges, count)| Point {
            x: edges[0],
            x_upper: Some(edges[1]),
            y: count as f64,
            x_label: None,
            record: None,
            piece: None,
            markers: Vec::new(),
        })
        .collect())
}

/// Build a validated series against the materialised order and digest.
pub fn build_chart(
    data: &Materialised,
    characteristic: &str,
    kind: ChartKind,
    rule: Option<BinRule>,
) -> Result<ChartSeries, ChartError> {
    let column = data.chars.iter().find(|c| c.characteristic == characteristic).ok_or(StatsError::CharNotInDataset)?;
    if let Some(status) = column.limits.refusal() {
        return Err(ChartError::Limits(status));
    }
    let unit = chart_unit(column)?;
    let excluded = chart_exclusions(column)?;
    let (kind, algorithm, x, y, points, binning_rule) = match kind {
        ChartKind::Trend => {
            if rule.is_some() {
                return Err(ChartError::BadParams("rule"));
            }
            if column.entries.len() > MAX_POINTS {
                return Err(StatsError::TooManyPoints.into());
            }
            let label = match data.order {
                OrderKey::Stage => "stats.stage",
                OrderKey::RunTime => "stats.run_time",
                OrderKey::PartSequence => "stats.part_sequence",
            };
            let points = column
                .entries
                .iter()
                .enumerate()
                .map(|(i, entry)| trend_point(entry, i, data.order))
                .collect::<Result<Vec<_>, _>>()?;
            (SeriesKind::Trend, TREND_ALGORITHM_ID, ordinal_axis(label), quantity_axis(unit), points, None)
        }
        ChartKind::Histogram => {
            let rule = rule.unwrap_or_default();
            (
                SeriesKind::Histogram,
                HISTOGRAM_ALGORITHM_ID,
                quantity_axis(unit),
                ordinal_axis("stats.count"),
                histogram_points(column, rule)?,
                Some(rule.id().as_str().to_owned()),
            )
        }
    };
    let series = ChartSeries {
        contract: ContractVersion::CURRENT,
        kind,
        status: if points.is_empty() { SeriesStatus::InsufficientData } else { SeriesStatus::Ok },
        x,
        y,
        points,
        ref_lines: ref_lines(column, unit),
        provenance: Provenance {
            dataset_digest: data.digest,
            algorithm: algorithm.into(),
            kernel_version: env!("CARGO_PKG_VERSION").into(),
            frozen_limits: None,
            binning_rule,
            constants: Vec::new(),
            unverified: Vec::new(),
            excluded,
        },
    };
    validate(&series)?;
    Ok(series)
}

/// Use the contract's own wire writer, including bit strings for all f64s.
pub(crate) fn series_json(series: &ChartSeries) -> Result<CValue, ChartSeriesError> {
    let bytes = fid_chart_series::to_canonical_bytes(series)?;
    fid_canon::parse_with_budget(
        &bytes,
        fid_chart_series::MAX_SERIES_BYTES,
        fid_chart_series::MAX_DEPTH,
        fid_chart_series::MAX_ELEMENTS,
    )
    .map_err(|_| ChartSeriesError::Invalid { field: "$".into(), reason: InvalidReason::InputLimit })
}

pub fn chart_json(
    data: &Materialised,
    characteristic: &str,
    kind: ChartKind,
    rule: Option<BinRule>,
) -> Result<CValue, ChartError> {
    Ok(series_json(&build_chart(data, characteristic, kind, rule)?)?)
}
