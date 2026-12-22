//! Both surfaces validate the same request, call the typed R1 command once,
//! and return identical canonical JSON. No journal write or data-set mutation.

use crate::{CLI_COMPUTE_LIMITS, MCP_COMPUTE_LIMITS};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, CanonError};
use fid_stats::{
    compute_limits, ChartType, ComputeLimits, ControlLimits, DataSetReader, LimitError, LimitsOrInsufficient, Lines,
    SubgroupMode,
};
use std::collections::BTreeMap;
use std::fmt;

pub const MAX_PARAMS_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    UnknownCommand,
    BadParams(&'static str),
    InputLimit,
    Compute(LimitError),
    Encoding(CanonError),
}

impl CommandError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnknownCommand => "unknown_command",
            Self::BadParams(_) => "bad_params",
            Self::InputLimit => "input_limit",
            Self::Compute(err) => err.code(),
            Self::Encoding(err) => err.code(),
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compute(err) => err.fmt(f),
            Self::BadParams(reason) => write!(f, "{}: {reason}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}
impl std::error::Error for CommandError {}

pub(crate) fn subgroup_mode(s: &str) -> Result<SubgroupMode, CommandError> {
    if s == "individuals" {
        return Ok(SubgroupMode::Individuals);
    }
    let bad = CommandError::BadParams("subgroup");
    let (mode, size) = s.split_once(':').ok_or(bad.clone())?;
    if size.starts_with('0') || !size.bytes().all(|c| c.is_ascii_digit()) {
        return Err(bad);
    }
    let n = size.parse::<u8>().map_err(|_| bad.clone())?;
    match mode {
        "fixed" => Ok(SubgroupMode::FixedSize(n)),
        "piece" => Ok(SubgroupMode::ByPiece(n)),
        _ => Err(bad),
    }
}

fn run(reader: &dyn DataSetReader, params: &BTreeMap<String, CValue>) -> Result<Vec<u8>, CommandError> {
    if params.keys().any(|key| !matches!(key.as_str(), "dataset" | "char" | "chart" | "subgroup" | "min_subgroups")) {
        return Err(CommandError::BadParams("unknown parameter"));
    }
    let field = |key: &'static str| match params.get(key) {
        Some(CValue::Str(s)) if !s.trim().is_empty() => Ok(s.as_str()),
        _ => Err(CommandError::BadParams(key)),
    };
    let chart = match field("chart")? {
        "xbar-r" => ChartType::XbarR,
        "xbar-s" => ChartType::XbarS,
        "imr" => ChartType::Imr,
        _ => return Err(CommandError::BadParams("chart")),
    };
    let subgrouping = if chart == ChartType::Imr && !params.contains_key("subgroup") {
        SubgroupMode::Individuals
    } else {
        subgroup_mode(field("subgroup")?)?
    };
    let min_subgroups = match params.get("min_subgroups") {
        None => None,
        Some(CValue::Num(n)) if (1.0..=f64::from(u32::MAX)).contains(n) && n.fract() == 0.0 => Some(*n as u32),
        _ => return Err(CommandError::BadParams("min_subgroups")),
    };
    let request =
        ComputeLimits { dataset: field("dataset")?, characteristic: field("char")?, chart, subgrouping, min_subgroups };
    let result = compute_limits(reader, &request).map_err(CommandError::Compute)?;
    to_canonical_bytes(&response(&result)).map_err(CommandError::Encoding)
}

/// Arguments after `fid stats`, including the subcommand. JSON is also the default
/// representation for callers that do not supply the optional `--json` switch.
pub fn invoke_cli(reader: &dyn DataSetReader, args: &[&str]) -> Result<Vec<u8>, CommandError> {
    let Some((&CLI_COMPUTE_LIMITS, rest)) = args.split_first() else {
        return Err(CommandError::UnknownCommand);
    };
    if rest.len() > 11 || rest.iter().fold(0usize, |total, s| total.saturating_add(s.len())) > MAX_PARAMS_BYTES {
        return Err(CommandError::InputLimit);
    }
    let mut params = BTreeMap::new();
    let mut json = false;
    let mut args = rest.iter().copied();
    while let Some(arg) = args.next() {
        let key = match arg {
            "--json" if !json => {
                json = true;
                continue;
            }
            "--dataset" => "dataset",
            "--char" => "char",
            "--chart" => "chart",
            "--subgroup" => "subgroup",
            "--min-subgroups" => "min_subgroups",
            _ => return Err(CommandError::BadParams("unknown or repeated flag")),
        };
        let raw = args.next().filter(|s| !s.starts_with("--")).ok_or(CommandError::BadParams("missing value"))?;
        let value = if key == "min_subgroups" {
            let n = raw.parse::<u32>().map_err(|_| CommandError::BadParams("min_subgroups"))?;
            CValue::Num(f64::from(n))
        } else {
            text(raw)
        };
        if params.insert(key.to_owned(), value).is_some() {
            return Err(CommandError::BadParams("repeated option"));
        }
    }
    run(reader, &params)
}

/// A single flat, bounded JSON object. Duplicate keys and nested values fail closed.
pub fn invoke_mcp(reader: &dyn DataSetReader, tool: &str, params: &[u8]) -> Result<Vec<u8>, CommandError> {
    if tool != MCP_COMPUTE_LIMITS {
        return Err(CommandError::UnknownCommand);
    }
    match parse_with_limits(params, MAX_PARAMS_BYTES, 1) {
        Ok(CValue::Obj(fields)) => run(reader, &fields),
        Err(CanonError::InputLimit) => Err(CommandError::InputLimit),
        _ => Err(CommandError::BadParams("expected a flat JSON object with unique keys")),
    }
}

pub(crate) fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

pub(crate) fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn lines(l: Lines) -> CValue {
    obj([("centre", CValue::Num(l.centre)), ("lcl", CValue::Num(l.lcl)), ("ucl", CValue::Num(l.ucl))])
}

fn indices(v: &[u32]) -> CValue {
    CValue::Arr(v.iter().map(|&i| CValue::Num(f64::from(i))).collect())
}

pub(crate) fn response(r: &ControlLimits) -> CValue {
    let (status, values) = match &r.values {
        LimitsOrInsufficient::InsufficientData => ("INSUFFICIENT_DATA", CValue::Null),
        LimitsOrInsufficient::Values(v) => {
            ("OK", obj([("location", lines(v.location)), ("dispersion", lines(v.dispersion))]))
        }
    };
    let used = r.subgroups_used.iter().map(|g| indices(g)).collect();
    let excluded = r
        .subgroups_excluded
        .iter()
        .map(|(g, why)| obj([("indices", indices(g)), ("reason", text(why.as_str()))]))
        .collect();
    obj([
        ("char", text(&r.characteristic)),
        ("unit", text(&r.unit)),
        ("chart", text(r.chart.as_str())),
        ("n", CValue::Num(f64::from(r.n))),
        ("k_used", CValue::Num(f64::from(r.k_used))),
        ("status", text(status)),
        ("values", values),
        (
            "constants",
            obj([
                ("id", text(&r.constants.id)),
                ("version", text(&r.constants.version)),
                ("status", text(r.constants.status.as_str())),
            ]),
        ),
        ("algorithm", text(&r.algorithm)),
        ("kernel_version", text(&r.kernel_version)),
        ("dataset_digest", text(r.dataset_digest.as_str())),
        ("subgroups_used", CValue::Arr(used)),
        ("subgroups_excluded", CValue::Arr(excluded)),
    ])
}
