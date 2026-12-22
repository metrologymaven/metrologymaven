//! One atomic report edit. Replay uses the stored chart payload without a provider.

use super::{invalid, ChartError, ChartPayload, ChartType, SeriesRef, MAX_LABEL_BYTES};
use crate::doc::defs::ID_PATTERN;
use crate::doc::model::parse_canonical_uuid;
use crate::doc::{
    BlockId, KindRegistry, Op, ReportBackend, ReportError, ReportEvent, ReportId, StoredReport, SET_CHART_BLOCK,
};
use fid_canon::CValue;
use fid_chart_series::MAX_ID_BYTES;
use fid_registry::{fid_command, fid_commands, CommandDef, DefError, FidSchema};
use std::collections::BTreeMap;

pub const CLI_SET_CHART: &str = "set-chart-block";

/// The project's definition catalogue supplies the type even when the optional
/// provider for generating its current values is absent.
pub struct ChartCmdCtx<'a> {
    pub backend: &'a mut dyn ReportBackend,
    pub kinds: &'a KindRegistry,
    pub series: &'a BTreeMap<SeriesRef, ChartType>,
}

#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct SetChartBlockParams {
    #[fid(description = "Report ID (UUIDv7).", pattern = ID_PATTERN)]
    pub report: String,
    #[fid(description = "Chart block ID (UUIDv7).", pattern = ID_PATTERN)]
    pub block: String,
    #[fid(description = "Chart type of the referenced series.", pattern = "^(trend|histogram|control|vector_group)$")]
    pub chart_type: String,
    #[fid(description = "Stable series definition ID.", pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")]
    pub series: String,
    #[fid(description = "Untrusted title, at most 128 UTF-8 bytes.", max_length = MAX_LABEL_BYTES)]
    pub title: String,
    #[fid(description = "Untrusted horizontal axis label, at most 128 UTF-8 bytes.", max_length = MAX_LABEL_BYTES)]
    pub x_label: String,
    #[fid(description = "Untrusted vertical axis label, at most 128 UTF-8 bytes.", max_length = MAX_LABEL_BYTES)]
    pub y_label: String,
    #[fid(description = "Show the legend.")]
    pub legend: bool,
}

impl SetChartBlockParams {
    /// Bound the input before copying either wire strings or CLI arguments.
    fn read<'a>(get: impl Fn(&str) -> Option<&'a str>, legend: bool) -> Result<Self, ChartError> {
        let string = |key, field, limit| {
            let s = get(key).ok_or(ChartError::BadParams("missing or non-string chart parameter"))?;
            if s.len() > limit {
                return Err(invalid(field, "too_long"));
            }
            Ok(s.to_owned())
        };
        Ok(Self {
            report: string("report", "/report", 36)?,
            block: string("block", "/block", 36)?,
            chart_type: string("chart_type", "/chart_type", "vector_group".len())?,
            series: string("series", "/series", MAX_ID_BYTES)?,
            title: string("title", "/title", MAX_LABEL_BYTES)?,
            x_label: string("x_label", "/x_label", MAX_LABEL_BYTES)?,
            y_label: string("y_label", "/y_label", MAX_LABEL_BYTES)?,
            legend,
        })
    }

    pub fn from_value(params: &CValue) -> Result<Self, ChartError> {
        let CValue::Obj(o) = params else {
            return Err(ChartError::BadParams("params is not an object"));
        };
        if o.len() != 8 {
            return Err(ChartError::BadParams("missing or unknown chart parameter"));
        }
        let Some(CValue::Bool(legend)) = o.get("legend") else {
            return Err(ChartError::BadParams("legend must be boolean"));
        };
        Self::read(
            |key| match o.get(key) {
                Some(CValue::Str(s)) => Some(s.as_str()),
                _ => None,
            },
            *legend,
        )
    }
}

#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct SetChartBlockResult {
    #[fid(description = "Updated chart block ID (UUIDv7).", pattern = ID_PATTERN)]
    pub block_id: String,
    #[fid(description = "SHA-256 digest of the stored report after the update.")]
    pub report_digest: String,
}

impl SetChartBlockResult {
    pub fn to_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("block_id".into(), CValue::Str(self.block_id.clone())),
            ("report_digest".into(), CValue::Str(self.report_digest.clone())),
        ]))
    }
}

#[fid_command(
    id = "report.set_chart_block",
    major = 1,
    title = "Set chart block",
    description = "Replaces a chart block's series reference and display options and journals one event.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [SET_CHART_BLOCK],
    algorithms = [],
    exposure = [Cli, Mcp],
    lifecycle(state = "active", since = "2026-12-14"),
    web = Available,
)]
pub fn set_chart_block(
    ctx: &mut ChartCmdCtx<'_>,
    params: SetChartBlockParams,
) -> Result<SetChartBlockResult, ChartError> {
    let report = parse_canonical_uuid(&params.report).ok_or(ChartError::BadParams("invalid report UUID"))?;
    let block = parse_canonical_uuid(&params.block).ok_or(ChartError::BadParams("invalid block UUID"))?;
    let report = ReportId::new(report).ok_or(ReportError::NotFound(report))?;
    let block = BlockId::new(block).ok_or(ReportError::NotFound(block))?;
    let chart = ChartPayload::new(
        ChartType::parse(&params.chart_type)?,
        SeriesRef::new(&params.series)?,
        &params.title,
        &params.x_label,
        &params.y_label,
        params.legend,
    )?;
    let actual = ctx.series.get(&chart.series).ok_or(ChartError::SeriesUnavailable { block })?;
    if *actual != chart.chart_type {
        return Err(ChartError::ChartTypeMismatch { block });
    }

    let stored = ctx.backend.load(&report)?.ok_or(ReportError::NotFound(report.uuid()))?;
    let current = stored.open(&report, ctx.kinds)?;
    let op = Op::SetChartBlock { report, block, payload: chart.to_canonical()? };
    let next = StoredReport::of(&op.apply(Some(current), ctx.kinds)?)?;
    let digest = next.digest;
    ctx.backend.commit(&report, next, ReportEvent::new(op, digest))?;
    Ok(SetChartBlockResult { block_id: block.uuid().to_string(), report_digest: digest.as_str().into() })
}

fid_commands![set_chart_block];

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(declarations().into_iter().map(|d| d.def).collect())
}

/// JSON and MCP entry point for report.set_chart_block@1.
pub fn execute_set_chart_block(ctx: &mut ChartCmdCtx<'_>, params: &CValue) -> Result<CValue, ChartError> {
    set_chart_block(ctx, SetChartBlockParams::from_value(params)?).map(|r| r.to_value())
}

/// CLI labels default to empty text and the legend is off unless requested.
pub fn invoke_cli(ctx: &mut ChartCmdCtx<'_>, args: &[&str]) -> Result<CValue, ChartError> {
    let Some((&CLI_SET_CHART, mut rest)) = args.split_first() else {
        return Err(ChartError::BadParams("expected set-chart-block"));
    };
    let mut options = BTreeMap::new();
    let mut json = false;
    while let Some((&flag, tail)) = rest.split_first() {
        rest = tail;
        let key = match flag {
            "--json" if !json => {
                json = true;
                continue;
            }
            "--report" => "report",
            "--block" => "block",
            "--type" => "chart_type",
            "--series" => "series",
            "--title" => "title",
            "--x-label" => "x_label",
            "--y-label" => "y_label",
            "--legend" => "legend",
            _ => return Err(ChartError::BadParams("unknown or repeated option")),
        };
        let Some((&value, tail)) = rest.split_first() else {
            return Err(ChartError::BadParams("option without value"));
        };
        rest = tail;
        if options.insert(key, value).is_some() {
            return Err(ChartError::BadParams("repeated option"));
        }
    }
    let legend = match options.get("legend").copied() {
        None | Some("false") => false,
        Some("true") => true,
        _ => return Err(ChartError::BadParams("--legend expects true or false")),
    };
    for key in ["title", "x_label", "y_label"] {
        options.entry(key).or_insert("");
    }
    let params = SetChartBlockParams::read(|key| options.get(key).copied(), legend)?;
    set_chart_block(ctx, params).map(|r| r.to_value())
}
