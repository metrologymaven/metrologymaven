//! Dashboard definitions (RPT.STATS.DASH.DEF). This branch-local projection
//! sees only the saved data-set definitions. A tile's variant determines both
//! its kind and its entire parameter schema, leaving no place for cached data.

use crate::chart::parse_rule;
use crate::definition::{DefinitionStore, OrderKey, UntrustedText};
use crate::invoke::{obj, subgroup_mode, text};
use fid_canon::CValue;
use fid_stats::{BinRule, ChartType, EstimatorId, SubgroupMode, HISTOGRAM_MAX_BINS, SHIPPED_RULE_SETS};
use fid_types::{text::is_forbidden_char, Digest};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const DASHBOARD_ELEMENT: &str = "stats.dashboard";
pub const SAVE_DASHBOARD: &str = "stats.save_dashboard@1";
pub const MAX_TILES: usize = 64;
const MAX_CHARS: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DashboardError {
    Invalid { field: String },
    NotFound,
    ReplayMismatch,
}

impl DashboardError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid { .. } => "stats.dashboard_invalid",
            Self::NotFound => "stats.dashboard_not_found",
            Self::ReplayMismatch => "stats.replay_mismatch",
        }
    }
}

impl fmt::Display for DashboardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        if let Self::Invalid { field } = self {
            write!(f, " {field}")?;
        }
        Ok(())
    }
}
impl std::error::Error for DashboardError {}

fn invalid(field: &str) -> DashboardError {
    DashboardError::Invalid { field: field.to_owned() }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dashboard {
    /// Empty on creation. The host supplies a fresh UUIDv7 when saving.
    pub id: String,
    pub schema: u32,
    pub name: UntrustedText,
    pub dataset: String,
    pub tiles: Vec<Tile>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub title: UntrustedText,
    pub chars: Option<Vec<String>>,
    pub params: TileParams,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TileParams {
    SummaryTable,
    Trend { order: OrderKey },
    Histogram { bins: BinRule },
    ControlChart { chart: ChartType, subgroup: SubgroupMode, rules: String },
    CapabilityTable { subgroup: SubgroupMode, estimator: EstimatorId, min_n: u64 },
    OutcomeCounts,
}

type Fields = BTreeMap<String, CValue>;

fn valid(s: &str, limit: usize) -> bool {
    s.len() <= 4 * limit && !s.trim().is_empty() && s.chars().count() <= limit && !s.chars().any(is_forbidden_char)
}

fn closed<'a>(v: &'a CValue, keys: &[&str], path: &str) -> Result<&'a Fields, DashboardError> {
    let CValue::Obj(fields) = v else { return Err(invalid(path)) };
    if fields.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(invalid(path));
    }
    Ok(fields)
}

fn string<'a>(v: Option<&'a CValue>, path: &str, limit: usize) -> Result<&'a str, DashboardError> {
    match v {
        Some(CValue::Str(s)) if valid(s, limit) => Ok(s),
        _ => Err(invalid(path)),
    }
}

fn group_text(mode: SubgroupMode) -> CValue {
    match mode {
        SubgroupMode::Individuals => text("individuals"),
        SubgroupMode::FixedSize(n) => text(&format!("fixed:{n}")),
        SubgroupMode::ByPiece(n) => text(&format!("piece:{n}")),
    }
}

impl TileParams {
    fn parse(kind: &str, value: &CValue, path: &str) -> Result<Self, DashboardError> {
        let keys: &[&str] = match kind {
            "SUMMARY_TABLE" | "OUTCOME_COUNTS" => &[],
            "TREND" => &["order"],
            "HISTOGRAM" => &["rule"],
            "CONTROL_CHART" => &["chart", "subgroup", "rules"],
            "CAPABILITY_TABLE" => &["subgroup", "estimator", "min_n"],
            _ => return Err(invalid(&format!("{path}.kind"))),
        };
        let fields = closed(value, keys, &format!("{path}.params"))?;
        let bad = |key: &str| invalid(&format!("{path}.params.{key}"));
        let get = |key: &str| string(fields.get(key), &format!("{path}.params.{key}"), 256);
        let group = || subgroup_mode(get("subgroup")?).map_err(|_| bad("subgroup"));
        Ok(match kind {
            "SUMMARY_TABLE" => Self::SummaryTable,
            "OUTCOME_COUNTS" => Self::OutcomeCounts,
            "TREND" => Self::Trend {
                order: match get("order")? {
                    "stage" => OrderKey::Stage,
                    "run-time" => OrderKey::RunTime,
                    "part-sequence" => OrderKey::PartSequence,
                    _ => return Err(bad("order")),
                },
            },
            "HISTOGRAM" => Self::Histogram { bins: parse_rule(get("rule")?).map_err(|_| bad("rule"))? },
            "CONTROL_CHART" => Self::ControlChart {
                chart: match get("chart")? {
                    "imr" => ChartType::Imr,
                    "xbar-r" => ChartType::XbarR,
                    "xbar-s" => ChartType::XbarS,
                    _ => return Err(bad("chart")),
                },
                subgroup: group()?,
                rules: get("rules")?.into(),
            },
            "CAPABILITY_TABLE" => Self::CapabilityTable {
                subgroup: group()?,
                estimator: EstimatorId::new(get("estimator")?).map_err(|_| bad("estimator"))?,
                min_n: match fields.get("min_n") {
                    Some(CValue::Num(n)) if (2.0..=f64::from(u32::MAX)).contains(n) && n.fract() == 0.0 => *n as u64,
                    _ => return Err(bad("min_n")),
                },
            },
            _ => return Err(invalid(&format!("{path}.kind"))),
        })
    }

    fn validate(&self, path: &str) -> Result<(), DashboardError> {
        let bad = |key: &str| invalid(&format!("{path}.params.{key}"));
        match self {
            Self::SummaryTable | Self::OutcomeCounts | Self::Trend { .. } => {}
            Self::Histogram { bins } => {
                let ok = match bins {
                    BinRule::Sturges => true,
                    BinRule::FixedCount { k } => (1..=HISTOGRAM_MAX_BINS).contains(&(*k as usize)),
                    BinRule::FixedWidth { width, anchor } => width.is_finite() && *width > 0.0 && anchor.is_finite(),
                };
                if !ok {
                    return Err(bad("rule"));
                }
            }
            Self::ControlChart { chart, subgroup, rules } => {
                let n = subgroup.size().map_err(|_| bad("subgroup"))?;
                chart.constants_n(n).map_err(|_| bad("chart"))?;
                if !SHIPPED_RULE_SETS.iter().any(|(name, major, _)| rules == &format!("{name}@{major}")) {
                    return Err(bad("rules"));
                }
            }
            Self::CapabilityTable { subgroup, estimator, min_n } => {
                subgroup.size().map_err(|_| bad("subgroup"))?;
                crate::analysis::validate(*subgroup, estimator).map_err(|_| bad("estimator"))?;
                if !(2..=u64::from(u32::MAX)).contains(min_n) {
                    return Err(bad("min_n"));
                }
            }
        }
        Ok(())
    }

    fn to_value(&self) -> CValue {
        match self {
            Self::SummaryTable | Self::OutcomeCounts => obj([]),
            Self::Trend { order } => obj([("order", text(order.as_str()))]),
            Self::Histogram { bins } => {
                let rule = match bins {
                    BinRule::Sturges => text("sturges@1"),
                    BinRule::FixedCount { k } => text(&format!("fixed_count@1:{k}")),
                    BinRule::FixedWidth { width, anchor } => text(&format!("fixed_width@1:{width:e}:{anchor:e}")),
                };
                obj([("rule", rule)])
            }
            Self::ControlChart { chart, subgroup, rules } => {
                let chart = match chart {
                    ChartType::Imr => "imr",
                    ChartType::XbarR => "xbar-r",
                    ChartType::XbarS => "xbar-s",
                };
                obj([("chart", text(chart)), ("subgroup", group_text(*subgroup)), ("rules", text(rules))])
            }
            Self::CapabilityTable { subgroup, estimator, min_n } => obj([
                ("subgroup", group_text(*subgroup)),
                ("estimator", text(estimator.as_str())),
                ("min_n", CValue::Num(*min_n as f64)),
            ]),
        }
    }
}

impl Tile {
    pub fn kind(&self) -> &'static str {
        match self.params {
            TileParams::SummaryTable => "SUMMARY_TABLE",
            TileParams::Trend { .. } => "TREND",
            TileParams::Histogram { .. } => "HISTOGRAM",
            TileParams::ControlChart { .. } => "CONTROL_CHART",
            TileParams::CapabilityTable { .. } => "CAPABILITY_TABLE",
            TileParams::OutcomeCounts => "OUTCOME_COUNTS",
        }
    }

    fn parse(value: &CValue, index: usize) -> Result<Self, DashboardError> {
        let path = format!("tiles[{index}]");
        let o = closed(value, &["title", "kind", "chars", "params"], &path)?;
        let title = string(o.get("title"), &format!("{path}.title"), 200)?.into();
        let kind = string(o.get("kind"), &format!("{path}.kind"), 64)?;
        let params = o.get("params").ok_or_else(|| invalid(&format!("{path}.params")))?;
        let chars = match o.get("chars") {
            None => None,
            Some(CValue::Arr(ids)) if (1..=MAX_CHARS).contains(&ids.len()) => {
                let key = format!("{path}.chars");
                Some(ids.iter().map(|v| string(Some(v), &key, 256).map(str::to_owned)).collect::<Result<_, _>>()?)
            }
            _ => return Err(invalid(&format!("{path}.chars"))),
        };
        Ok(Self { title, chars, params: TileParams::parse(kind, params, &path)? })
    }

    fn to_value(&self) -> CValue {
        let mut fields = Fields::from([
            ("title".into(), text(self.title.as_str())),
            ("kind".into(), text(self.kind())),
            ("params".into(), self.params.to_value()),
        ]);
        if let Some(ids) = &self.chars {
            fields.insert("chars".into(), CValue::Arr(ids.iter().cloned().map(CValue::Str).collect()));
        }
        CValue::Obj(fields)
    }
}

impl Dashboard {
    pub fn parse(value: &CValue) -> Result<Self, DashboardError> {
        let o = closed(value, &["schema", "id", "name", "dataset", "tiles"], "dashboard")?;
        if !matches!(o.get("schema"), None | Some(CValue::Num(1.0))) {
            return Err(invalid("schema"));
        }
        let id = match o.get("id") {
            None => String::new(),
            Some(CValue::Str(s)) if s.is_empty() => String::new(),
            other => string(other, "id", 256)?.into(),
        };
        let name = string(o.get("name"), "name", 200)?.into();
        let dataset = string(o.get("dataset"), "dataset", 256)?.into();
        let tiles = match o.get("tiles") {
            Some(CValue::Arr(tiles)) if (1..=MAX_TILES).contains(&tiles.len()) => {
                tiles.iter().enumerate().map(|(i, v)| Tile::parse(v, i)).collect::<Result<_, _>>()?
            }
            _ => return Err(invalid("tiles")),
        };
        let dashboard = Self { id, schema: 1, name, dataset, tiles };
        dashboard.validate()?;
        Ok(dashboard)
    }

    /// Recheck typed callers too. No access to readings is needed to validate a tile.
    fn validate(&self) -> Result<(), DashboardError> {
        if self.schema != 1 {
            return Err(invalid("schema"));
        }
        if !self.id.is_empty() && !valid(&self.id, 256) {
            return Err(invalid("id"));
        }
        if !valid(self.name.as_str(), 200) {
            return Err(invalid("name"));
        }
        if !valid(&self.dataset, 256) {
            return Err(invalid("dataset"));
        }
        if !(1..=MAX_TILES).contains(&self.tiles.len()) {
            return Err(invalid("tiles"));
        }
        for (i, tile) in self.tiles.iter().enumerate() {
            let path = format!("tiles[{i}]");
            if !valid(tile.title.as_str(), 200) {
                return Err(invalid(&format!("{path}.title")));
            }
            if let Some(ids) = &tile.chars {
                let mut seen = BTreeSet::new();
                if !(1..=MAX_CHARS).contains(&ids.len()) || ids.iter().any(|id| !valid(id, 256) || !seen.insert(id)) {
                    return Err(invalid(&format!("{path}.chars")));
                }
            }
            tile.params.validate(&path)?;
        }
        Ok(())
    }

    pub fn to_value(&self) -> CValue {
        obj([
            ("id", text(&self.id)),
            ("schema", CValue::Num(f64::from(self.schema))),
            ("name", text(self.name.as_str())),
            ("dataset", text(&self.dataset)),
            ("tiles", CValue::Arr(self.tiles.iter().map(Tile::to_value).collect())),
        ])
    }

    pub fn digest(&self) -> Result<Digest, DashboardError> {
        self.validate()?;
        fid_canon::digest(&self.to_value()).map(|hash| Digest::from_bytes(hash.0)).map_err(|_| invalid("dashboard"))
    }
}

/// Each accepted save records the entire definition, the assigned ID and the
/// digest. Replay uses the recorded ID even when the original request omitted it.
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardEvent {
    pub principal: String,
    pub created: bool,
    pub dashboard: Dashboard,
    pub def_digest: Digest,
}

impl DashboardEvent {
    pub fn command(&self) -> &'static str {
        SAVE_DASHBOARD
    }
}

/// One project branch. The latest-event index avoids a second copy of every definition.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DashboardStore {
    latest: BTreeMap<String, usize>,
    events: Vec<DashboardEvent>,
}

impl DashboardStore {
    pub fn journal(&self) -> &[DashboardEvent] {
        &self.events
    }

    pub fn get(&self, id: &str) -> Result<&Dashboard, DashboardError> {
        self.latest.get(id).and_then(|&i| self.events.get(i)).map(|e| &e.dashboard).ok_or(DashboardError::NotFound)
    }

    /// The host supplies the authenticated principal and the next project UUIDv7.
    /// An update always retains its ID. Nothing is published before validation succeeds.
    pub fn save(
        &mut self,
        mut dashboard: Dashboard,
        definitions: &DefinitionStore,
        new_id: &str,
        principal: &str,
    ) -> Result<CValue, DashboardError> {
        if !valid(principal, 256) {
            return Err(invalid("principal"));
        }
        definitions.get(&dashboard.dataset).map_err(|_| invalid("dataset"))?;
        let created = dashboard.id.is_empty();
        if created {
            let id = Uuid::parse(new_id).map_err(|_| invalid("id"))?;
            if id.version() != 7 || id.variant_bits() != 0b10 || self.latest.contains_key(&id.to_string()) {
                return Err(invalid("id"));
            }
            dashboard.id = id.to_string();
        } else {
            self.get(&dashboard.id)?;
        }
        let def_digest = dashboard.digest()?;
        let result = obj([("id", text(&dashboard.id)), ("def_digest", text(def_digest.as_str()))]);
        self.latest.insert(dashboard.id.clone(), self.events.len());
        self.events.push(DashboardEvent { principal: principal.into(), created, dashboard, def_digest });
        Ok(result)
    }

    pub fn list(&self) -> CValue {
        // The initial order is by ID. Stable sorting retains this order for duplicate names.
        let mut dashboards: Vec<_> =
            self.latest.values().filter_map(|&i| self.events.get(i)).map(|e| &e.dashboard).collect();
        dashboards.sort_by(|a, b| a.name.cmp(&b.name));
        let rows = dashboards
            .into_iter()
            .map(|d| {
                obj([
                    ("id", text(&d.id)),
                    ("name", text(d.name.as_str())),
                    ("dataset", text(&d.dataset)),
                    ("tile_count", CValue::Num(d.tiles.len() as f64)),
                ])
            })
            .collect();
        obj([("dashboards", CValue::Arr(rows))])
    }

    pub fn replay(events: &[DashboardEvent], definitions: &DefinitionStore) -> Result<Self, DashboardError> {
        let mut store = Self::default();
        for event in events {
            store.restore(event.clone(), definitions)?;
        }
        Ok(store)
    }

    /// Repeat one accepted save. It must give the event that was stored.
    pub fn restore(&mut self, event: DashboardEvent, definitions: &DefinitionStore) -> Result<(), DashboardError> {
        let mut request = event.dashboard.clone();
        if event.created {
            request.id.clear();
        }
        self.save(request, definitions, &event.dashboard.id, &event.principal)?;
        if self.events.last() == Some(&event) {
            Ok(())
        } else {
            Err(DashboardError::ReplayMismatch)
        }
    }
}
