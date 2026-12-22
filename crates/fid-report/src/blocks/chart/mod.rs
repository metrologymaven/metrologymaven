//! Report chart blocks (RPT.MODEL.BLOCKS.CHART). The document holds a reference and
//! display options. Only generation fetches the series and resolves its value bindings.

mod command;
pub mod labels;
pub mod resolve;

/// The command and resolver share the same mismatch and unavailable-series errors.
pub use crate::bind::BindError as ChartError;
pub use command::{
    command_defs, execute_set_chart_block, invoke_cli, set_chart_block, ChartCmdCtx, SetChartBlockParams,
    SetChartBlockResult, CLI_SET_CHART,
};
pub use resolve::{ChartBlockResolver, ProvidedSeries, SeriesProvider, SeriesProviders};

use crate::doc::{BlockKind, BlockKindId, CanonicalJson, PayloadError, ReportError, Text, Untrusted};
use fid_canon::CValue;
use fid_chart_series::{SeriesKind, MAX_ID_BYTES};
use std::collections::BTreeMap;

pub const CHART_KIND_ID: &str = "chart";
pub const CHART_SCHEMA: &str = "chart_block@1";
/// Maximum UTF-8 byte length of each title or axis label.
pub const MAX_LABEL_BYTES: usize = 128;

/// The type recorded in the document. All five control subtypes share one provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChartType {
    Trend,
    Histogram,
    Control,
    VectorGroup,
}

impl ChartType {
    pub const fn from_kind(kind: SeriesKind) -> Self {
        match kind {
            SeriesKind::Trend => Self::Trend,
            SeriesKind::Histogram => Self::Histogram,
            SeriesKind::ControlXbar
            | SeriesKind::ControlR
            | SeriesKind::ControlS
            | SeriesKind::ControlI
            | SeriesKind::ControlMr => Self::Control,
            SeriesKind::VectorGroup => Self::VectorGroup,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trend => "trend",
            Self::Histogram => "histogram",
            Self::Control => "control",
            Self::VectorGroup => "vector_group",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ChartError> {
        match s {
            "trend" => Ok(Self::Trend),
            "histogram" => Ok(Self::Histogram),
            "control" => Ok(Self::Control),
            "vector_group" => Ok(Self::VectorGroup),
            _ => Err(invalid("/chart_type", "unknown_chart_type")),
        }
    }
}

/// A stable definition ID, using the ID grammar of the ChartSeries contract.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SeriesRef(String);

impl SeriesRef {
    pub fn new(s: &str) -> Result<Self, ChartError> {
        if s.len() > MAX_ID_BYTES
            || !s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            || !s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
        {
            return Err(invalid("/series", "bad_series_id"));
        }
        Ok(Self(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn invalid(field: &str, reason: &'static str) -> ChartError {
    ReportError::InvalidBlockPayload(PayloadError::new(field, reason)).into()
}

fn label(field: &str, text: Result<Untrusted<Text>, ReportError>) -> Result<Untrusted<Text>, ChartError> {
    let text = text.map_err(|err| match err {
        ReportError::TextInvalid(fault) => invalid(field, fault.as_str()),
        _ => invalid(field, "bad_untrusted_text"),
    })?;
    if text.untrusted_value().as_str().len() > MAX_LABEL_BYTES {
        return Err(invalid(field, "too_long"));
    }
    Ok(text)
}

/// Chart payload v1. Values and their bindings belong to the referenced series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartPayload {
    pub chart_type: ChartType,
    pub series: SeriesRef,
    pub title: Untrusted<Text>,
    pub x_label: Untrusted<Text>,
    pub y_label: Untrusted<Text>,
    pub legend: bool,
}

impl ChartPayload {
    pub fn new(
        chart_type: ChartType,
        series: SeriesRef,
        title: &str,
        x_label: &str,
        y_label: &str,
        legend: bool,
    ) -> Result<Self, ChartError> {
        Ok(Self {
            chart_type,
            series,
            title: label("/title", Untrusted::text(title))?,
            x_label: label("/x_label", Untrusted::text(x_label))?,
            y_label: label("/y_label", Untrusted::text(y_label))?,
            legend,
        })
    }

    pub fn to_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("schema".into(), CValue::Str(CHART_SCHEMA.into())),
            ("chart_type".into(), CValue::Str(self.chart_type.as_str().into())),
            ("series".into(), CValue::Str(self.series.as_str().into())),
            ("title".into(), self.title.to_value()),
            ("x_label".into(), self.x_label.to_value()),
            ("y_label".into(), self.y_label.to_value()),
            ("legend".into(), CValue::Bool(self.legend)),
        ]))
    }

    /// Requires every field exactly once and checks the untrusted markers on read.
    pub fn from_value(v: &CValue) -> Result<Self, ChartError> {
        let CValue::Obj(o) = v else {
            return Err(invalid("", "not_object"));
        };
        if o.len() != 7 {
            return Err(invalid("", "unexpected_keys"));
        }
        if !matches!(o.get("schema"), Some(CValue::Str(s)) if s == CHART_SCHEMA) {
            return Err(invalid("/schema", "bad_schema"));
        }
        let Some(CValue::Str(chart_type)) = o.get("chart_type") else {
            return Err(invalid("/chart_type", "not_string"));
        };
        let Some(CValue::Str(series)) = o.get("series") else {
            return Err(invalid("/series", "not_string"));
        };
        let Some(CValue::Bool(legend)) = o.get("legend") else {
            return Err(invalid("/legend", "not_boolean"));
        };
        let read = |key: &str, field: &str| {
            let v = o.get(key).ok_or_else(|| invalid(field, "missing_label"))?;
            label(field, Untrusted::from_value(v))
        };
        Ok(Self {
            chart_type: ChartType::parse(chart_type)?,
            series: SeriesRef::new(series)?,
            title: read("title", "/title")?,
            x_label: read("x_label", "/x_label")?,
            y_label: read("y_label", "/y_label")?,
            legend: *legend,
        })
    }

    pub fn to_canonical(&self) -> Result<CanonicalJson, ChartError> {
        let payload = CanonicalJson::new(&self.to_value()).ok_or_else(|| invalid("", "payload_bounds"))?;
        ChartBlockKind.validate(&payload).map_err(ReportError::InvalidBlockPayload)?;
        Ok(payload)
    }
}

/// Registered chart kind. No literal data or value fields live in a chart definition.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChartBlockKind;

impl BlockKind for ChartBlockKind {
    fn id(&self) -> BlockKindId {
        BlockKindId::from_literal(CHART_KIND_ID)
    }

    fn version(&self) -> u32 {
        1
    }

    fn validate(&self, payload: &CanonicalJson) -> Result<(), PayloadError> {
        ChartPayload::from_value(payload.value()).map_err(|e| match e {
            ChartError::Report(ReportError::InvalidBlockPayload(p)) => p,
            _ => PayloadError::new("", "invalid_chart_payload"),
        })?;
        // Apply the same literal-value rule as generation before the edit can commit.
        if let Some((field, reason)) = crate::bind::find_value(payload.value(), false) {
            return Err(PayloadError::new(&field, reason));
        }
        Ok(())
    }

    fn value_fields(&self, _payload: &CanonicalJson) -> Result<Vec<String>, PayloadError> {
        Ok(Vec::new())
    }
}
