//! CLI and MCP entry points over a pinned read snapshot. The trusted host supplies
//! identity and fresh IDs for journalled operations. Neither is accepted as an
//! additional wire parameter. A session owns one project's definition and limit
//! journals, so repeated reads never implicitly switch projects.

use crate::analysis::{capability_json, summary_json};
use crate::chart::{chart_json, parse_rule, ChartKind};
use crate::compare::{compare_existing_reference_json, compare_json, step_json, CompareError};
use crate::dashboard::{Dashboard, DashboardStore};
use crate::dataset::{DataError, Materialised, Snapshot, DEFAULT_MAX_CANDIDATES};
use crate::definition::{DataSetDef, DataSetSource, DefinitionStore, OrderKey};
use crate::freeze::FrozenStore;
use crate::invoke::{obj, response, subgroup_mode, text};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_stats::{compute_limits, ChartType, ComputeLimits, EstimatorId, SubgroupMode};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

pub const MAX_REQUEST: usize = 1024 * 1024;
const MAX_DEPTH: usize = 12;
type Params = BTreeMap<String, CValue>;

/// Allocated by the host, after applying its branch and principal policy.
/// A new element requires a fresh UUIDv7. Updates use the existing element ID.
#[derive(Clone, Copy, Debug)]
pub struct WriteContext<'a> {
    pub principal: &'a str,
    pub new_id: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DispatchError {
    pub code: &'static str,
    pub detail: String,
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}
impl std::error::Error for DispatchError {}

macro_rules! forward_error {
    ($($t:ty),*) => {$(
        impl From<$t> for DispatchError {
            fn from(e:$t)->Self { Self{code:e.code(), detail:e.to_string()} }
        }
    )*}
}
forward_error!(
    DataError,
    crate::definition::DefError,
    crate::compare::CompareError,
    crate::chart::ChartError,
    crate::control::ControlError,
    crate::dashboard::DashboardError,
    crate::freeze::FreezeError,
    crate::invoke::CommandError,
    fid_stats::StatsError,
    fid_stats::LimitError,
    fid_canon::CanonError
);

fn bad(field: &'static str) -> DispatchError {
    DispatchError { code: "bad_params", detail: format!("bad_params: {field}") }
}
fn string<'a>(p: &'a Params, key: &'static str) -> Result<&'a str, DispatchError> {
    match p.get(key) {
        Some(CValue::Str(s)) if !s.trim().is_empty() => Ok(s),
        _ => Err(bad(key)),
    }
}
fn optional<'a>(p: &'a Params, key: &'static str) -> Result<Option<&'a str>, DispatchError> {
    p.get(key).map(|_| string(p, key)).transpose()
}
fn count(p: &Params, key: &'static str, min: u32) -> Result<Option<u32>, DispatchError> {
    match p.get(key) {
        None => Ok(None),
        Some(CValue::Num(n)) if (f64::from(min)..=f64::from(u32::MAX)).contains(n) && n.fract() == 0. => {
            Ok(Some(*n as u32))
        }
        _ => Err(bad(key)),
    }
}
fn chart(p: &Params) -> Result<ChartType, DispatchError> {
    match string(p, "chart")? {
        "xbar-r" => Ok(ChartType::XbarR),
        "xbar-s" => Ok(ChartType::XbarS),
        "imr" => Ok(ChartType::Imr),
        _ => Err(bad("chart")),
    }
}
fn limits_request(p: &Params) -> Result<ComputeLimits<'_>, DispatchError> {
    let chart = chart(p)?;
    let subgrouping = match optional(p, "subgroup")? {
        Some(mode) => subgroup_mode(mode)?,
        None if chart == ChartType::Imr => SubgroupMode::Individuals,
        None => return Err(bad("subgroup")),
    };
    Ok(ComputeLimits {
        dataset: string(p, "dataset")?,
        characteristic: string(p, "char")?,
        chart,
        subgrouping,
        min_subgroups: count(p, "min_subgroups", 1)?,
    })
}

fn allowed(command: &str) -> Result<&'static [&'static str], DispatchError> {
    Ok(match command {
        "build_chart" => &["dataset", "char", "kind", "order", "rule"],
        "build_control_chart" => &["dataset", "char", "chart", "subgroup", "rule_set", "ignore_frozen"],
        "list_dashboard" => &[],
        "save_dashboard" | "open_dashboard" => &["dashboard"],
        "save_dataset" => &["def"],
        "list_dataset" => &[],
        "exclude_dataset" => &["dataset", "record", "reason"],
        "reinclude_dataset" => &["dataset", "record"],
        "compute_dataset" | "compute_summary" => &["dataset"],
        "compute_limits" => &["dataset", "char", "chart", "subgroup", "min_subgroups"],
        "freeze_limits" => &["dataset", "char", "chart", "subgroup", "min_subgroups", "expect"],
        "unfreeze_limits" => &["char", "chart"],
        "compute_capability" => &["dataset", "subgroup", "estimator", "min_n"],
        "step_dataset" => &["dataset", "current", "move"],
        "compare_parts" => &["dataset", "a", "b"],
        "compare_reference" => &["dataset", "piece", "reference"],
        _ => return Err(DispatchError { code: "unknown_command", detail: "unknown statistics command".into() }),
    })
}

/// Wire names are checked before mapping a command to a method. Empty IDs,
/// duplicate options and unknown fields cannot silently change a selection.
fn cli_params(command: &str, args: &[&str]) -> Result<Params, DispatchError> {
    if args.len() > 32 || args.iter().fold(0usize, |n, s| n.saturating_add(s.len())) > MAX_REQUEST {
        return Err(bad("argument limit"));
    }
    let mut params = Params::new();
    let mut json = false;
    let mut options = args.iter().copied();
    while let Some(flag) = options.next() {
        if flag == "--json" && !json {
            json = true;
            continue;
        }
        let key = flag.strip_prefix("--").filter(|s| !s.contains('_')).ok_or_else(|| bad("flag"))?.replace('-', "_");
        if command == "build_control_chart" && key == "ignore_frozen" {
            if params.insert(key, CValue::Bool(true)).is_some() {
                return Err(bad("repeated option"));
            }
            continue;
        }
        let v = options.next().filter(|v| !v.starts_with("--")).ok_or_else(|| bad("missing option value"))?;
        let value = match key.as_str() {
            "min_subgroups" | "min_n" => CValue::Num(f64::from(v.parse::<u32>().map_err(|_| bad("integer"))?)),
            "def" => parse_with_limits(v.as_bytes(), MAX_REQUEST, MAX_DEPTH)?,
            "dashboard" if command == "save_dashboard" => parse_with_limits(v.as_bytes(), MAX_REQUEST, MAX_DEPTH)?,
            "dataset" if command == "compute_dataset" && v.trim_start().starts_with('{') => {
                parse_with_limits(v.as_bytes(), MAX_REQUEST, MAX_DEPTH)?
            }
            _ => text(v),
        };
        if params.insert(key, value).is_some() {
            return Err(bad("repeated option"));
        }
    }
    if command == "save_dataset" && !params.contains_key("def") {
        let list = |s: &str| CValue::Arr(s.split(',').map(text).collect());
        let selection = |s: &str| if s == "all" { text("all") } else { list(s) };
        if params.keys().any(|k| !matches!(k.as_str(), "name" | "id" | "chars" | "order" | "runs" | "stages" | "query"))
        {
            return Err(bad("save option"));
        }
        let source = if let Some(q) = optional(&params, "query")? {
            if params.contains_key("runs") || params.contains_key("stages") {
                return Err(bad("source"));
            }
            obj([("query", text(q))])
        } else {
            let mut fields = Params::new();
            fields.insert("runs".into(), selection(string(&params, "runs")?));
            if let Some(stages) = optional(&params, "stages")? {
                fields.insert("stages".into(), list(stages));
            }
            CValue::Obj(fields)
        };
        let mut def = Params::new();
        def.insert("name".into(), text(string(&params, "name")?));
        def.insert("source".into(), source);
        def.insert("order".into(), text(string(&params, "order")?));
        if let Some(id) = optional(&params, "id")? {
            def.insert("id".into(), text(id));
        }
        if let Some(chars) = optional(&params, "chars")? {
            def.insert("chars".into(), selection(chars));
        }
        params = Params::from([("def".into(), CValue::Obj(def))]);
    }
    Ok(params)
}

#[derive(Debug, Default)]
pub struct StatsSession {
    pub definitions: DefinitionStore,
    pub frozen: FrozenStore,
    pub dashboards: DashboardStore,
}

impl StatsSession {
    pub fn read(&self, snapshot: &Snapshot, id: &str) -> Result<Materialised, DispatchError> {
        Ok(snapshot.materialise(self.definitions.get(id)?, DEFAULT_MAX_CANDIDATES)?)
    }

    /// Arguments after `fid stats`.
    pub fn invoke_cli(
        &mut self,
        source: &Snapshot,
        args: &[&str],
        writer: Option<WriteContext<'_>>,
    ) -> Result<Vec<u8>, DispatchError> {
        self.invoke_cli_with_file(source, args, writer, |_| None)
    }

    /// The host resolves an import inside its approved roots, reads at most
    /// MAX_REQUEST bytes and supplies the content. MCP never accepts a path.
    pub fn invoke_cli_with_file(
        &mut self,
        source: &Snapshot,
        args: &[&str],
        writer: Option<WriteContext<'_>>,
        read_import: impl FnOnce(&str) -> Option<Vec<u8>>,
    ) -> Result<Vec<u8>, DispatchError> {
        let (&name, rest) = args.split_first().ok_or_else(|| bad("subcommand"))?;
        if name.len() > 64 || name.contains('_') {
            return Err(bad("subcommand"));
        }
        let command = name.replace('-', "_");
        let mut params = cli_params(&command, rest)?;
        if command == "save_dashboard" && params.contains_key("file") {
            if params.len() != 1 || writer.is_none_or(|w| w.principal.trim().is_empty()) {
                return Err(bad("file"));
            }
            let bytes = read_import(string(&params, "file")?).ok_or_else(|| bad("file"))?;
            let dashboard = parse_with_limits(&bytes, MAX_REQUEST, MAX_DEPTH)?;
            params = Params::from([("dashboard".into(), dashboard)]);
        }
        self.run(source, &command, &params, writer)
    }

    pub fn invoke_mcp(
        &mut self,
        source: &Snapshot,
        tool: &str,
        params: &[u8],
        writer: Option<WriteContext<'_>>,
    ) -> Result<Vec<u8>, DispatchError> {
        let name = tool.strip_prefix("stats_").ok_or_else(|| bad("tool"))?;
        let CValue::Obj(fields) = parse_with_limits(params, MAX_REQUEST, MAX_DEPTH)? else {
            return Err(bad("object"));
        };
        self.run(source, name, &fields, writer)
    }

    fn run(
        &mut self,
        source: &Snapshot,
        command: &str,
        p: &Params,
        writer: Option<WriteContext<'_>>,
    ) -> Result<Vec<u8>, DispatchError> {
        Ok(to_canonical_bytes(&self.execute(source, command, p, writer)?)?)
    }

    /// Run one command, named without its domain, on validated parameters.
    pub fn execute(
        &mut self,
        source: &Snapshot,
        command: &str,
        p: &Params,
        writer: Option<WriteContext<'_>>,
    ) -> Result<CValue, DispatchError> {
        let keys = allowed(command)?;
        if p.keys().any(|k| !keys.contains(&k.as_str())) {
            return Err(bad("unknown parameter"));
        }
        let write = || {
            writer.filter(|w| !w.principal.trim().is_empty()).ok_or_else(|| DispatchError {
                code: "stats.write_context_required",
                detail: "a trusted write context is required".into(),
            })
        };
        let id = || string(p, "dataset");
        let data = || self.read(source, id()?);
        let result = match command {
            "save_dashboard" => {
                let w = write()?;
                let dashboard = Dashboard::parse(p.get("dashboard").ok_or_else(|| bad("dashboard"))?)?;
                self.dashboards.save(dashboard, &self.definitions, w.new_id, w.principal)?
            }
            "list_dashboard" => self.dashboards.list(),
            "open_dashboard" => crate::view::open_dashboard(self, source, string(p, "dashboard")?)?.into_json(),
            "build_chart" => {
                let kind = ChartKind::parse(string(p, "kind")?)?;
                let rule = optional(p, "rule")?.map(parse_rule).transpose()?;
                let data = match optional(p, "order")? {
                    None => data()?,
                    Some(order) => {
                        let mut def = self.definitions.get(id()?)?.clone();
                        def.order = match order {
                            "stage" => OrderKey::Stage,
                            "run-time" => OrderKey::RunTime,
                            "part-sequence" => OrderKey::PartSequence,
                            _ => return Err(bad("order")),
                        };
                        source.materialise(&def, DEFAULT_MAX_CANDIDATES)?
                    }
                };
                chart_json(&data, string(p, "char")?, kind, rule)?
            }
            "build_control_chart" => {
                let ignore = match p.get("ignore_frozen") {
                    None => false,
                    Some(CValue::Bool(b)) => *b,
                    _ => return Err(bad("ignore_frozen")),
                };
                crate::control::control_json(self, &data()?, &limits_request(p)?, optional(p, "rule_set")?, ignore)?
            }
            "save_dataset" => {
                let w = write()?;
                let def = DataSetDef::parse(p.get("def").ok_or_else(|| bad("def"))?)?;
                self.definitions.save(def, source, w.new_id, w.principal)?
            }
            "list_dataset" => self.definitions.list()?,
            "exclude_dataset" | "reinclude_dataset" => {
                let w = write()?;
                let record = string(p, "record")?;
                let automatic = source.record_reason(self.definitions.get(id()?)?, record)?;
                if command == "exclude_dataset" {
                    let reason = match p.get("reason") {
                        Some(CValue::Str(s)) => s.as_str(),
                        _ => return Err(crate::definition::DefError::ReasonRequired.into()),
                    };
                    self.definitions.exclude(id()?, record, reason, w.principal)?
                } else {
                    self.definitions.reinclude(id()?, record, automatic, w.principal)?
                }
            }
            "compute_dataset" => {
                let set = match p.get("dataset") {
                    Some(v @ CValue::Obj(_)) => source.materialise(&DataSetDef::parse(v)?, DEFAULT_MAX_CANDIDATES)?,
                    _ => data()?,
                };
                set.to_json()
            }
            "compute_summary" => summary_json(&data()?)?,
            "compute_capability" => {
                let group = optional(p, "subgroup")?.map(subgroup_mode).transpose()?;
                let estimator = optional(p, "estimator")?.map(EstimatorId::new).transpose()?;
                capability_json(&data()?, group, estimator, count(p, "min_n", 2)?.map(u64::from))?
            }
            "compute_limits" | "freeze_limits" => {
                let request = limits_request(p)?;
                let set = data()?;
                let units = |c: &crate::dataset::Column| {
                    c.characteristic == request.characteristic && c.limits == crate::dataset::LimitState::Units
                };
                if set.chars.iter().any(units) {
                    return Err(crate::control::ControlError::UnitsDiffer.into());
                }
                let reader = set.reader(request.dataset);
                if command == "compute_limits" {
                    response(&compute_limits(&reader, &request)?)
                } else {
                    let w = write()?;
                    let expected = optional(p, "expect")?.map(Digest::parse).transpose().map_err(|_| bad("expect"))?;
                    self.frozen.freeze_json(&reader, &request, expected, w.new_id, w.principal)?
                }
            }
            "unfreeze_limits" => self.frozen.unfreeze_json(string(p, "char")?, chart(p)?, write()?.principal)?,
            "step_dataset" => step_json(&data()?, optional(p, "current")?, string(p, "move")?)?,
            "compare_parts" => compare_json(&data()?, string(p, "a")?, string(p, "b")?)?,
            "compare_reference" => {
                let set = data()?;
                let from = match &self.definitions.get(id()?)?.source {
                    DataSetSource::Catalog { query } => {
                        &source.catalogs.get(query).ok_or(DataError::InvalidSource("source.query"))?.source
                    }
                    DataSetSource::Project { .. } => &source.project,
                };
                let reference = string(p, "reference")?;
                let (project, run) = reference.split_once('/').map_or((None, reference), |(p, r)| (Some(p), r));
                let here = |c: &&crate::dataset::Candidate| project.is_none_or(|id| c.piece.0 == id);
                // The reference is one piece: the one named, or the only one that the run named has.
                let named = from.records.iter().filter(here).filter(|c| c.piece.1 == run || c.run == run);
                let pieces: std::collections::BTreeSet<_> = named.map(|c| &c.piece).collect();
                let piece = match (pieces.first(), pieces.len()) {
                    (Some(piece), 1) => (*piece).clone(),
                    (Some(_), _) => return Err(CompareError::AmbiguousRun.into()),
                    (None, _) => {
                        // A run without any reading is still a run.
                        if !source.runs.contains(run) || run.contains('/') || run.trim().is_empty() {
                            return Err(CompareError::RunNotFound.into());
                        }
                        let mut projects = from.heads.keys().filter(|p| project.is_none_or(|id| *p == id));
                        let matched = projects.next().ok_or(CompareError::RunNotFound)?;
                        if projects.next().is_some() {
                            return Err(CompareError::AmbiguousRun.into());
                        }
                        (matched.clone(), run.to_owned())
                    }
                };
                let mut records = Vec::new();
                for c in from.records.iter().filter(|c| c.piece == piece) {
                    if records.len() >= DEFAULT_MAX_CANDIDATES {
                        return Err(DataError::TooLarge.into());
                    }
                    c.validate_outcome()?;
                    let mut candidate = c.clone();
                    candidate.order_key = c.key(set.order);
                    if let Some(column) = from.columns.get(&c.characteristic) {
                        candidate.char_unit.clone_from(&column.unit);
                    }
                    records.push(candidate);
                }
                compare_existing_reference_json(&set, string(p, "piece")?, &piece, &records)?
            }
            _ => return Err(bad("command")),
        };
        Ok(result)
    }
}
