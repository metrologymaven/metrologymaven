//! RPT.STATS.DASH.OPEN. The definition contains no results. A single materialisation
//! feeds every tile, including those using a different display order.
use crate::analysis::{compute_capability, compute_summary, Within};
use crate::chart::{build_chart, series_json, ChartKind};
use crate::control::{build_control_chart, control_value};
use crate::dashboard::{Dashboard, Tile, TileParams};
use crate::dashboard_format::{count, extremum, number, ref_line};
use crate::dataset::{Column, ExclusionReason, Materialised, Snapshot};
use crate::definition::OrderKey;
use crate::dispatch::{DispatchError, StatsSession};
use crate::invoke::{obj, text};
use fid_canon::CValue;
use fid_chart_series::{ChartSeries, SeriesStatus};
use fid_stats::{ComputeLimits, IndexValue, Stat};
use fid_types::Digest;
use std::borrow::Cow;
use std::collections::BTreeSet;

const SHORT: &str = "INSUFFICIENT_DATA";
type TileResult<T> = Result<T, &'static str>;

#[derive(Debug, Clone, PartialEq)]
pub struct DashboardView {
    pub dashboard: String,
    pub def_digest: Digest,
    pub dataset_digest: Digest,
    pub tiles: Vec<CValue>,
}

impl DashboardView {
    pub fn into_json(self) -> CValue {
        obj([
            ("dashboard", text(&self.dashboard)),
            ("def_digest", text(self.def_digest.as_str())),
            ("dataset_digest", text(self.dataset_digest.as_str())),
            ("tiles", CValue::Arr(self.tiles)),
        ])
    }
}

fn stat(v: Stat, unit: &str) -> TileResult<CValue> {
    match v {
        Stat::Value(n) => number(n, unit),
        Stat::InsufficientData => Err(SHORT),
    }
}

fn index(v: IndexValue) -> TileResult<CValue> {
    match v {
        IndexValue::Value(n) => number(n, ""),
        IndexValue::InsufficientData => Err(SHORT),
        IndexValue::NotApplicable => Err("NOT_APPLICABLE"),
        IndexValue::UndefinedZeroSpread => Err("UNDEFINED_ZERO_SPREAD"),
    }
}

fn observed(v: Stat, column: &Column) -> TileResult<CValue> {
    match v {
        Stat::Value(value) => extremum(value, column),
        Stat::InsufficientData => Err(SHORT),
    }
}

fn row(id: &str, cells: CValue) -> CValue {
    obj([("characteristic", text(id)), ("cells", cells)])
}

fn outcomes(column: &Column) -> TileResult<CValue> {
    let mut conforms = 0;
    let mut nonconforms = 0;
    let mut indeterminate = 0;
    for entry in &column.entries {
        match entry.outcome.as_str() {
            "CONFORMS" => conforms += 1,
            "NONCONFORMS" => nonconforms += 1,
            "INDETERMINATE" => indeterminate += 1,
            _ => return Err("stats.dataset_invalid"),
        }
    }
    let undecidable = column.excluded.iter().filter(|(_, reason)| *reason == ExclusionReason::NotDecidable).count();
    Ok(row(
        &column.characteristic,
        obj([
            ("CONFORMS", count(conforms)?),
            ("NONCONFORMS", count(nonconforms)?),
            ("INDETERMINATE", count(indeterminate)?),
            ("NOT_DECIDABLE", count(undecidable as u64)?),
        ]),
    ))
}

/// Select columns without re-reading the journal. The digest always identifies
/// the full input. An alternate order changes only the plotted points. A missing
/// key fails that tile, because dropping an observation here would change the
/// shared population. The standalone command can materialise a new definition.
fn select<'a>(data: &'a Materialised, tile: &Tile) -> TileResult<Cow<'a, Materialised>> {
    let reorder = match tile.params {
        TileParams::Trend { order } if order != data.order => Some(order),
        _ => None,
    };
    if tile.chars.is_none() && reorder.is_none() {
        return Ok(Cow::Borrowed(data));
    }
    let ids = tile.chars.as_ref().map(|list| list.iter().collect::<BTreeSet<_>>());
    let mut chars: Vec<_> =
        data.chars.iter().filter(|c| ids.as_ref().is_none_or(|set| set.contains(&c.characteristic))).cloned().collect();
    if ids.is_some_and(|set| set.len() != chars.len()) {
        return Err("stats.char_not_in_dataset");
    }
    if let Some(order) = reorder {
        for col in &mut chars {
            for entry in &mut col.entries {
                let missing = "stats.missing_order_key";
                entry.key = match order {
                    OrderKey::RunTime => (entry.run_time.ok_or(missing)?, 0),
                    OrderKey::PartSequence => (entry.part_sequence.ok_or(missing)?, 0),
                    OrderKey::Stage => (entry.stage_position.ok_or(missing)?, entry.run_time.ok_or(missing)?),
                };
            }
            col.entries.sort_unstable_by(|a, b| a.key.cmp(&b.key).then_with(|| a.record.cmp(&b.record)));
        }
    }
    Ok(Cow::Owned(Materialised {
        chars,
        order: reorder.unwrap_or(data.order),
        sources: data.sources.clone(),
        catalog_snapshot: data.catalog_snapshot.clone(),
        digest: data.digest,
        def_digest: data.def_digest,
    }))
}

fn lines(series: &ChartSeries, unit: &str, labels: &mut Vec<CValue>) -> TileResult<()> {
    if series.status == SeriesStatus::InsufficientData {
        return Err(SHORT);
    }
    for line in &series.ref_lines {
        labels.push(ref_line(line.value, unit)?);
    }
    Ok(())
}

fn evaluate(
    session: &StatsSession,
    dashboard: &Dashboard,
    data: &Materialised,
    tile: &Tile,
) -> TileResult<(CValue, Vec<CValue>)> {
    let selected = select(data, tile)?;
    let data = selected.as_ref();
    if data.chars.is_empty() {
        return Err(SHORT);
    }
    let mut rows = Vec::new();
    let mut charts = Vec::new();
    let mut characteristics = Vec::new();
    let mut violations = Vec::new();
    let mut labels = Vec::new();
    match &tile.params {
        TileParams::SummaryTable => {
            for (s, column) in compute_summary(data).map_err(|e| e.code())?.into_iter().zip(&data.chars) {
                let v = s.values;
                rows.push(row(
                    s.characteristic,
                    obj([
                        ("n", count(v.n)?),
                        ("mean", stat(v.mean, s.unit)?),
                        ("min", observed(v.min, column)?),
                        ("max", observed(v.max, column)?),
                        ("range", stat(v.range, s.unit)?),
                        ("std_dev", stat(v.std_dev, s.unit)?),
                    ]),
                ));
            }
        }
        TileParams::OutcomeCounts => {
            for c in &data.chars {
                rows.push(outcomes(c)?);
            }
        }
        TileParams::CapabilityTable { subgroup, estimator, min_n } => {
            let indices = compute_capability(data, Some(*subgroup), Some(estimator.clone()), Some(*min_n))
                .map_err(|e| e.code())?;
            for r in indices {
                let overall = r.overall.ok_or("NO_TOLERANCE")?;
                let Within::Pair(within) = r.within else { return Err("NO_TOLERANCE") };
                rows.push(row(
                    r.characteristic,
                    obj([
                        ("cp", index(within.potential)?),
                        ("cpk", index(within.centred)?),
                        ("pp", index(overall.potential)?),
                        ("ppk", index(overall.centred)?),
                    ]),
                ));
            }
        }
        TileParams::Trend { .. } | TileParams::Histogram { .. } => {
            let (kind, rule) = match &tile.params {
                TileParams::Histogram { bins } => (ChartKind::Histogram, Some(*bins)),
                _ => (ChartKind::Trend, None),
            };
            for c in &data.chars {
                let series = build_chart(data, &c.characteristic, kind, rule).map_err(|e| e.code())?;
                lines(&series, &c.unit, &mut labels)?;
                charts.push(series_json(&series).map_err(|e| e.code())?);
                characteristics.push(text(&c.characteristic));
            }
        }
        TileParams::ControlChart { chart, subgroup, rules } => {
            for c in &data.chars {
                let request = ComputeLimits {
                    dataset: &dashboard.dataset,
                    characteristic: &c.characteristic,
                    chart: *chart,
                    subgrouping: *subgroup,
                    min_subgroups: None,
                };
                let result = build_control_chart(session, data, &request, Some(rules), false).map_err(|e| e.code())?;
                lines(&result.location, &c.unit, &mut labels)?;
                lines(&result.dispersion, &c.unit, &mut labels)?;
                let CValue::Obj(mut fields) = control_value(&result).map_err(|e| e.code())? else {
                    return Err("stats.chart_invalid");
                };
                for key in ["location", "dispersion"] {
                    charts.push(fields.remove(key).ok_or("stats.chart_invalid")?);
                    characteristics.push(text(&c.characteristic));
                }
                if let Some(CValue::Arr(alerts)) = fields.remove("violations") {
                    for alert in alerts {
                        let CValue::Obj(mut item) = alert else { return Err("stats.chart_invalid") };
                        item.insert("characteristic".into(), text(&c.characteristic));
                        violations.push(CValue::Obj(item));
                    }
                }
            }
        }
    }
    let body = if charts.is_empty() {
        obj([("table", CValue::Arr(rows))])
    } else {
        obj([
            ("charts", CValue::Arr(charts)),
            ("characteristics", CValue::Arr(characteristics)),
            ("violations", CValue::Arr(violations)),
        ])
    };
    Ok((body, labels))
}

/// Missing dashboard and data-set errors apply to the whole request. Once a
/// snapshot exists, an unsuccessful tile carries only its status, never a
/// partial table, a numeric placeholder or labels from discarded series.
pub fn open_dashboard(session: &StatsSession, source: &Snapshot, id: &str) -> Result<DashboardView, DispatchError> {
    let dashboard = session.dashboards.get(id)?;
    let data = session.read(source, &dashboard.dataset)?;
    let tiles = dashboard
        .tiles
        .iter()
        .map(|tile| {
            let (body, refs) = evaluate(session, dashboard, &data, tile).unwrap_or_else(|reason| {
                let status = if reason == "stats.insufficient_data" { SHORT } else { reason };
                (obj([("status", text(status))]), vec![])
            });
            obj([
                ("title", text(tile.title.as_str())),
                ("kind", text(tile.kind())),
                ("body", body),
                ("ref_line_text", CValue::Arr(refs)),
            ])
        })
        .collect();
    Ok(DashboardView { dashboard: id.into(), def_digest: dashboard.digest()?, dataset_digest: data.digest, tiles })
}
