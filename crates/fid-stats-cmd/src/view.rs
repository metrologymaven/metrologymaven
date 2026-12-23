//! RPT.STATS.DASH.OPEN. The definition contains no results. A single materialisation
//! feeds every tile, including those using a different display order.
use crate::analysis::{compute_capability, compute_summary, CapabilityIndex, Stability, Within, OUT_OF_RANGE};
use crate::chart::{build_chart, series_json, ChartKind};
use crate::control::{build_control_chart, control_value};
use crate::dashboard::{Dashboard, Tile, TileParams};
use crate::dashboard_format::{count, extremum, number, ref_line};
use crate::dataset::{
    comparable, key, with_lost, Column, ExclusionReason, LimitState, Materialised, Snapshot, AS_STATED,
};
use crate::definition::OrderKey;
use crate::dispatch::{DispatchError, StatsSession};
use crate::invoke::{obj, text};
use fid_canon::CValue;
use fid_chart_series::{ChartSeries, SeriesStatus};
use fid_stats::{ComputeLimits, IndexValue, Stat};
use fid_types::Digest;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

const SHORT: &str = "INSUFFICIENT_DATA";
type TileResult<T> = Result<T, &'static str>;

#[derive(Debug, Clone, PartialEq)]
pub struct DashboardView {
    pub dashboard: String,
    pub def_digest: Digest,
    pub dataset_digest: Digest,
    pub tiles: Vec<CValue>,
    /// See [`Materialised::without_stage`].
    pub without_stage: Vec<String>,
}

impl DashboardView {
    pub fn into_json(self) -> CValue {
        let view = obj([
            ("dashboard", text(&self.dashboard)),
            ("def_digest", text(self.def_digest.as_str())),
            ("dataset_digest", text(self.dataset_digest.as_str())),
            ("tiles", CValue::Arr(self.tiles)),
        ]);
        with_lost(view, &self.without_stage)
    }
}

/// A number that does not exist for one characteristic. The other cells stay as they are: one short
/// or untoleranced characteristic says nothing about its neighbours.
fn no_number(status: &str) -> CValue {
    obj([("status", text(status))])
}

fn stat(v: Stat, unit: &str) -> TileResult<CValue> {
    match v {
        Stat::Value(n) => number(n, unit),
        Stat::InsufficientData => Ok(no_number(SHORT)),
    }
}

fn index(v: IndexValue) -> TileResult<CValue> {
    match v {
        IndexValue::Value(n) => number(n, ""),
        IndexValue::InsufficientData => Ok(no_number(SHORT)),
        IndexValue::NotApplicable => Ok(no_number("NOT_APPLICABLE")),
        IndexValue::UndefinedZeroSpread => Ok(no_number("UNDEFINED_ZERO_SPREAD")),
    }
}

fn observed(v: Stat, column: &Column) -> TileResult<CValue> {
    match v {
        Stat::Value(value) => extremum(value, column),
        Stat::InsufficientData => Ok(no_number(SHORT)),
    }
}

fn row(id: &str, cells: CValue) -> CValue {
    obj([("characteristic", text(id)), ("cells", cells)])
}

/// What the indices of a characteristic rest on. A Cpk of five pieces must not look like one of fifty.
fn basis(r: &CapabilityIndex<'_>) -> TileResult<CValue> {
    let mut fields = BTreeMap::from([
        ("n".into(), count(r.records.used.len() as u64)?),
        ("n_within".into(), count(r.within_records.used.len() as u64)?),
        ("excluded".into(), count(r.records.excluded.len() as u64)?),
        (
            "stability".into(),
            text(match r.stability {
                Stability::NotChecked(_) => "NOT_CHECKED",
                Stability::Checked { beyond: 0, .. } => "NO_SIGNAL",
                Stability::Checked { .. } => "SIGNALS",
            }),
        ),
        ("uncertainty".into(), text("NOT_EVALUATED")),
        ("pieces".into(), count(r.pieces)?),
    ]);
    if r.without_place() > 0 {
        fields.insert("without_place".into(), count(u64::from(r.without_place()))?);
    }
    if r.rows_left_out() > 0 {
        fields.insert("rows_left_out".into(), count(u64::from(r.rows_left_out()))?);
    }
    if r.files_left_out() > 0 {
        fields.insert("files_left_out".into(), count(u64::from(r.files_left_out()))?);
    }
    if r.units_given() > 0 {
        fields.insert("units_given".into(), count(r.units_given() as u64)?);
    }
    if r.stated() {
        fields.insert("values".into(), text(AS_STATED));
    }
    if let Some(order) = r.order_note() {
        fields.insert("order".into(), text(order));
    }
    if let Within::Pair(pair) = &r.within {
        fields.insert("estimator".into(), text(pair.estimator.as_str()));
    }
    if let Some(table) = &r.constants {
        fields.insert("constants".into(), text(&format!("{}@{} {}", table.id, table.version, table.status.as_str())));
    }
    Ok(CValue::Obj(fields))
}

/// The status of a table in which every cell has the same one. Such a table says no more than its
/// status, so the tile carries that (REQ-RPT.STATS.DASH.OPEN-004).
fn common_status(rows: &[CValue]) -> Option<&'static str> {
    let mut common: Option<&str> = None;
    for row in rows {
        let CValue::Obj(row) = row else { return None };
        let Some(CValue::Obj(cells)) = row.get("cells") else { return None };
        for cell in cells.values() {
            let CValue::Obj(cell) = cell else { return None };
            let Some(CValue::Str(status)) = cell.get("status") else { return None };
            if common.is_some_and(|seen| seen != status) {
                return None;
            }
            common = Some(status);
        }
    }
    [
        SHORT,
        "NO_TOLERANCE",
        "LIMITS_DIFFER",
        "LIMITS_INVALID",
        "UNITS_DIFFER",
        "VALUES_UNREADABLE",
        "LIMITS_NOT_COMPARABLE",
        "TIMES_MISSING",
        "TIMES_NOT_COMPARABLE",
        "NOMINALS_DIFFER",
        OUT_OF_RANGE,
        "NOT_APPLICABLE",
        "UNDEFINED_ZERO_SPREAD",
    ]
    .into_iter()
    .find(|&s| common == Some(s))
}

fn outcomes(column: &Column) -> TileResult<CValue> {
    let mut conforms = 0;
    let mut nonconforms = 0;
    let mut indeterminate = 0;
    let mut undecidable = 0;
    for entry in &column.entries {
        match entry.outcome.as_str() {
            "CONFORMS" => conforms += 1,
            "NONCONFORMS" => nonconforms += 1,
            "INDETERMINATE" => indeterminate += 1,
            // Values that nobody has judged stay in the data set.
            "NOT_DECIDABLE" => undecidable += 1,
            _ => return Err("stats.dataset_invalid"),
        }
    }
    let excluded = column.excluded.iter().filter(|(_, reason)| *reason == ExclusionReason::NotDecidable).count();
    undecidable += excluded as u64;
    Ok(row(
        &column.characteristic,
        obj([
            ("CONFORMS", count(conforms)?),
            ("NONCONFORMS", count(nonconforms)?),
            ("INDETERMINATE", count(indeterminate)?),
            ("NOT_DECIDABLE", count(undecidable)?),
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
            col.by_time = order == OrderKey::RunTime;
            for entry in &mut col.entries {
                let missing = "stats.missing_order_key";
                let (stage, time, row) = (entry.stage_position, entry.run_time, entry.part_sequence);
                entry.key = key(order, entry.stated, stage, time, row).ok_or(missing)?;
            }
            col.entries.sort_unstable_by(|a, b| a.key.cmp(&b.key).then_with(|| a.record.cmp(&b.record)));
            // This fault is one of the order, and the tile has another one than the data set.
            if col.limits == LimitState::TimesMixed {
                col.limits = LimitState::Model;
                col.read_limits();
            }
            if !comparable(col) {
                col.limits = LimitState::TimesMixed;
            }
        }
    }
    Ok(Cow::Owned(Materialised {
        chars,
        order: reorder.unwrap_or(data.order),
        sources: data.sources.clone(),
        catalog_snapshot: data.catalog_snapshot.clone(),
        query: data.query.clone(),
        digest: data.digest,
        def_digest: data.def_digest,
        without_stage: data.without_stage.clone(),
        user_exclusions: data.user_exclusions.clone(),
        rows_are: data.rows_are,
    }))
}

/// The charts of one characteristic.
#[derive(Default)]
struct Plot {
    charts: Vec<CValue>,
    labels: Vec<CValue>,
    violations: Vec<CValue>,
    order: Option<&'static str>,
    without_place: u32,
    rows_left_out: u32,
    files_left_out: u32,
    units_given: usize,
}

fn lines(series: &ChartSeries, unit: &str) -> TileResult<Vec<CValue>> {
    if series.status == SeriesStatus::InsufficientData {
        return Err(SHORT);
    }
    series.ref_lines.iter().map(|line| ref_line(line.value, unit)).collect()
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
    let mut plots = Vec::new();
    match &tile.params {
        TileParams::SummaryTable => {
            for (s, column) in compute_summary(data).map_err(|e| e.code())?.into_iter().zip(&data.chars) {
                let v = s.values;
                if s.out_of_range {
                    let none =
                        ["mean", "min", "max", "range", "std_dev"].map(|k| (k.to_owned(), no_number(OUT_OF_RANGE)));
                    let mut cells = BTreeMap::from(none);
                    cells.insert("n".into(), count(v.n)?);
                    cells.insert("excluded".into(), count(s.records.excluded.len() as u64)?);
                    rows.push(row(s.characteristic, CValue::Obj(cells)));
                    continue;
                }
                rows.push(row(
                    s.characteristic,
                    obj([
                        ("n", count(v.n)?),
                        ("excluded", count(s.records.excluded.len() as u64)?),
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
            data.may_group().map_err(|e| e.code())?;
            let indices = compute_capability(data, Some(*subgroup), Some(estimator.clone()), Some(*min_n))
                .map_err(|e| e.code())?;
            for r in indices {
                let basis = basis(&r)?;
                let none = r.refusal().unwrap_or("NO_TOLERANCE");
                let [pp, ppk] = match r.overall {
                    Some(p) => [index(p.potential)?, index(p.centred)?],
                    None => [no_number(none), no_number(none)],
                };
                let [cp, cpk] = match r.within {
                    Within::Pair(p) => [index(p.potential)?, index(p.centred)?],
                    Within::NoTolerance => [no_number(none), no_number(none)],
                    Within::NotRequested => [no_number("NOT_REQUESTED"), no_number("NOT_REQUESTED")],
                };
                let cells = obj([("cp", cp), ("cpk", cpk), ("pp", pp), ("ppk", ppk)]);
                rows.push(obj([("characteristic", text(r.characteristic)), ("cells", cells), ("basis", basis)]));
            }
            if let Some(status) = common_status(&rows) {
                return Err(status);
            }
        }
        TileParams::Trend { .. } | TileParams::Histogram { .. } => {
            let (kind, rule) = match &tile.params {
                TileParams::Histogram { bins } => (ChartKind::Histogram, Some(*bins)),
                _ => (ChartKind::Trend, None),
            };
            for c in &data.chars {
                let shown = || {
                    let series = build_chart(data, &c.characteristic, kind, rule).map_err(|e| e.code())?;
                    Ok(Plot {
                        labels: lines(&series, &c.unit)?,
                        charts: vec![series_json(&series).map_err(|e| e.code())?],
                        violations: Vec::new(),
                        order: c.order_note(),
                        without_place: c.without_place,
                        rows_left_out: c.rows_left_out,
                        files_left_out: c.files_left_out,
                        units_given: c.units_given(),
                    })
                };
                plots.push((c.characteristic.as_str(), shown()));
            }
        }
        TileParams::ControlChart { chart, subgroup, rules } => {
            data.may_group().map_err(|e| e.code())?;
            for c in &data.chars {
                let request = ComputeLimits {
                    dataset: &dashboard.dataset,
                    characteristic: &c.characteristic,
                    chart: *chart,
                    subgrouping: *subgroup,
                    min_subgroups: None,
                };
                let shown = || {
                    let result =
                        build_control_chart(session, data, &request, Some(rules), false).map_err(|e| e.code())?;
                    let mut plot = Plot {
                        labels: lines(&result.location, &c.unit)?,
                        order: result.order,
                        without_place: result.without_place,
                        rows_left_out: result.rows_left_out,
                        files_left_out: result.files_left_out,
                        units_given: result.units_given,
                        ..Plot::default()
                    };
                    plot.labels.extend(lines(&result.dispersion, &c.unit)?);
                    let CValue::Obj(mut fields) = control_value(&result).map_err(|e| e.code())? else {
                        return Err("stats.chart_invalid");
                    };
                    for key in ["location", "dispersion"] {
                        plot.charts.push(fields.remove(key).ok_or("stats.chart_invalid")?);
                    }
                    if let Some(CValue::Arr(alerts)) = fields.remove("violations") {
                        for alert in alerts {
                            let CValue::Obj(mut item) = alert else { return Err("stats.chart_invalid") };
                            item.insert("characteristic".into(), text(&c.characteristic));
                            plot.violations.push(CValue::Obj(item));
                        }
                    }
                    Ok(plot)
                };
                plots.push((c.characteristic.as_str(), shown()));
            }
        }
    }
    if plots.is_empty() {
        return Ok((obj([("table", CValue::Arr(rows))]), Vec::new()));
    }
    let mut charts = Vec::new();
    let mut characteristics = Vec::new();
    let mut violations = Vec::new();
    let mut labels = Vec::new();
    let mut missing = Vec::new();
    let mut notes = Vec::new();
    for (id, plot) in plots {
        match plot {
            Ok(plot) => {
                notes.push((
                    id,
                    plot.order,
                    plot.without_place,
                    plot.units_given,
                    plot.rows_left_out,
                    plot.files_left_out,
                ));
                characteristics.extend(plot.charts.iter().map(|_| text(id)));
                charts.extend(plot.charts);
                violations.extend(plot.violations);
                labels.extend(plot.labels);
            }
            Err(reason) => missing.push((id, reason)),
        }
    }
    if let (true, Some((_, reason))) = (charts.is_empty(), missing.first()) {
        return Err(reason);
    }
    let mut body = BTreeMap::from([
        ("charts".to_owned(), CValue::Arr(charts)),
        ("characteristics".to_owned(), CValue::Arr(characteristics)),
        ("violations".to_owned(), CValue::Arr(violations)),
    ]);
    // One sentence for all, or one for each: what is true of one file is not true of another.
    let same = notes.windows(2).all(|n| matches!(n, [a, b] if a.1 == b.1));
    if let (true, Some((_, Some(order), ..))) = (same, notes.first()) {
        body.insert("order".to_owned(), text(order));
    }
    let of_catalog = data.query.is_some();
    let left = |n: u32| if of_catalog { Ok(CValue::Null) } else { count(u64::from(n)) };
    if !same || of_catalog || notes.iter().any(|n| n.2 > 0 || n.3 > 0 || n.4 > 0 || n.5 > 0) {
        let mut rows = Vec::with_capacity(notes.len());
        for (id, order, without, given, left_out, files) in notes {
            rows.push(obj([
                ("characteristic", text(id)),
                ("order", order.map_or(CValue::Null, text)),
                ("without_place", left(without)?),
                ("units_given", count(given as u64)?),
                ("rows_left_out", left(left_out)?),
                ("files_left_out", left(files)?),
            ]));
        }
        body.insert("notes".to_owned(), CValue::Arr(rows));
    }
    if !missing.is_empty() {
        let rows = missing
            .into_iter()
            .map(|(id, reason)| obj([("characteristic", text(id)), ("status", text(status_of(reason)))]));
        body.insert("not_shown".to_owned(), CValue::Arr(rows.collect()));
    }
    Ok((CValue::Obj(body), labels))
}

fn status_of(reason: &str) -> &str {
    if reason == "stats.insufficient_data" {
        SHORT
    } else {
        reason
    }
}

/// Missing dashboard and data-set errors apply to the whole request. Once a
/// snapshot exists, an unsuccessful tile carries only its status. A characteristic
/// without a number has a status in its cells, or a row in `not_shown` of a chart
/// tile, and the others keep theirs. There is never a numeric placeholder or a
/// label from a discarded series.
pub fn open_dashboard(session: &StatsSession, source: &Snapshot, id: &str) -> Result<DashboardView, DispatchError> {
    let dashboard = session.dashboards.get(id)?;
    let data = session.read(source, &dashboard.dataset)?;
    let tiles = dashboard
        .tiles
        .iter()
        .map(|tile| {
            let (body, refs) = evaluate(session, dashboard, &data, tile)
                .unwrap_or_else(|reason| (no_number(status_of(reason)), vec![]));
            obj([
                ("title", text(tile.title.as_str())),
                ("kind", text(tile.kind())),
                ("body", body),
                ("ref_line_text", CValue::Arr(refs)),
            ])
        })
        .collect();
    Ok(DashboardView {
        dashboard: id.into(),
        def_digest: dashboard.digest()?,
        dataset_digest: data.digest,
        tiles,
        without_stage: data.without_stage,
    })
}
