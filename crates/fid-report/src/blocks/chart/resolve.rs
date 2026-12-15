//! Resolution of a chart at an explicit journal head (RPT.MODEL.BLOCKS.CHART).
//!
//! The structural layout remains value-free. The binding engine attaches the provider's
//! typed series separately, so the ordinary no-value check still applies to every layout.

use super::labels::SeriesBindings;
use super::{ChartPayload, ChartType, SeriesRef, CHART_KIND_ID};
use crate::bind::{BindError, Binding, BlockResolver, JournalHead, Lookup, ResolveContext, Resolved, ValueBinding};
use crate::doc::{Block, BlockKindId, CanonicalJson, PayloadError, ReportError};
use crate::fmt::FmtContext;
use fid_canon::CValue;
use fid_chart_series::{ChartSeries, MAX_DEPTH, MAX_ELEMENTS, MAX_SERIES_BYTES};
use std::collections::{btree_map::Entry, BTreeMap};

/// The series and the FMT bindings for numbers to be printed, from the same head.
#[derive(Clone, Debug, PartialEq)]
pub struct ProvidedSeries {
    // Only the constructors can pair these. A provider cannot mutate a coordinate
    // after validation or replace the bytes while keeping a different typed view.
    series: ChartSeries,
    wire: Vec<u8>,
    pub bindings: SeriesBindings,
}

impl ProvidedSeries {
    /// A typed source uses the contract writer to validate and encode its series.
    pub fn new(series: ChartSeries, bindings: SeriesBindings) -> Result<Self, BindError> {
        let wire = fid_chart_series::to_canonical_bytes(&series)?;
        Ok(Self { series, wire, bindings })
    }

    /// Retain the validated document itself. A newer minor may contain optional
    /// fields absent from the typed view, including inside a point or its provenance.
    pub fn from_bytes(series_bytes: &[u8], bindings: SeriesBindings) -> Result<Self, BindError> {
        let series = fid_chart_series::parse(series_bytes)?.series;
        Ok(Self { series, wire: series_bytes.to_vec(), bindings })
    }

    /// The fields understood by this version of the chart contract.
    pub fn series(&self) -> &ChartSeries {
        &self.series
    }

    /// Embed the contract's own canonical representation in the generated report. In
    /// particular, point order, bit patterns, markers and provenance belong to the provider.
    pub fn series_value(&self) -> Result<CValue, BindError> {
        fid_canon::parse_with_budget(&self.wire, MAX_SERIES_BYTES, MAX_DEPTH, MAX_ELEMENTS)
            .map_err(|_| BindError::StoreInvalid("chart series encoding"))
    }
}

/// A project-scoped STATS or LVM source. Resolve the reference and its label bindings
/// against exactly `head`, even when newer journal entries are available.
pub trait SeriesProvider {
    fn series(&self, reference: &SeriesRef, head: &JournalHead) -> Result<ProvidedSeries, BindError>;

    /// Generation supplies its selected units, precision and locale. Sources with
    /// printable numbers must override this method and build their [`SeriesBindings`]
    /// with that context. The default accepts only series without printed numbers.
    fn series_with_context(
        &self,
        reference: &SeriesRef,
        head: &JournalHead,
        _fmt_ctx: &FmtContext<'_>,
    ) -> Result<ProvidedSeries, BindError> {
        let provided = self.series(reference, head)?;
        if provided.bindings.iter().next().is_some() {
            return Err(BindError::StoreInvalid("chart labels require generation context"));
        }
        Ok(provided)
    }
}

/// One provider per chart type, installed by the host.
#[derive(Default)]
pub struct SeriesProviders {
    providers: BTreeMap<ChartType, Box<dyn SeriesProvider>>,
}

impl SeriesProviders {
    pub fn new() -> Self {
        Self::default()
    }

    /// A duplicate registration is refused without replacing the first provider.
    pub fn register(&mut self, kind: ChartType, provider: Box<dyn SeriesProvider>) -> Result<(), BindError> {
        match self.providers.entry(kind) {
            Entry::Occupied(_) => Err(BindError::BadParams("duplicate series provider")),
            Entry::Vacant(slot) => {
                slot.insert(provider);
                Ok(())
            }
        }
    }
}

/// Resolver for chart payload v1. An empty registry lets documents be authored and
/// replayed on a host without any chart sources. Generating one requires its source.
#[derive(Default)]
pub struct ChartBlockResolver {
    providers: SeriesProviders,
}

impl ChartBlockResolver {
    pub fn new(providers: SeriesProviders) -> Self {
        Self { providers }
    }
}

impl BlockResolver for ChartBlockResolver {
    fn kind(&self) -> BlockKindId {
        BlockKindId::from_literal(CHART_KIND_ID)
    }

    fn series_providers(&self) -> Option<&SeriesProviders> {
        Some(&self.providers)
    }

    fn place(
        &self,
        payload: &CanonicalJson,
        binding: &Binding,
        values: &[ValueBinding],
    ) -> Result<CValue, PayloadError> {
        // The series reference is the chart's sole source. A generic block binding
        // must never silently replace it or introduce a second source of values.
        if !binding.refs().is_empty() || !values.is_empty() {
            return Err(PayloadError::new("/binding", "chart_uses_series_ref"));
        }
        ChartPayload::from_value(payload.value())
            .map(|chart| chart.to_value())
            .map_err(|_| PayloadError::new("", "invalid_chart_payload"))
    }

    fn resolve(&self, view: &Resolved, _ctx: &ResolveContext<'_>, _lookup: &dyn Lookup) -> Result<CValue, BindError> {
        let payload = view
            .chart_payload()
            .ok_or_else(|| ReportError::InvalidBlockPayload(PayloadError::new("", "invalid_chart_payload")))?;
        Ok(payload.to_value())
    }
}

/// Called by the binding engine after the ordinary journal and layout checks.
pub(crate) fn fetch(
    block: &Block,
    ctx: &ResolveContext<'_>,
    providers: Option<&SeriesProviders>,
    fmt_ctx: Option<&FmtContext<'_>>,
    payload: &ChartPayload,
) -> Result<ProvidedSeries, BindError> {
    let provider = providers
        .and_then(|registry| registry.providers.get(&payload.chart_type))
        .ok_or_else(|| BindError::SeriesUnavailable { block: block.id() })?;
    let provided = match fmt_ctx {
        Some(fmt) => provider.series_with_context(&payload.series, &ctx.head, fmt)?,
        None => provider.series(&payload.series, &ctx.head)?,
    };
    if ChartType::from_kind(provided.series.kind) != payload.chart_type {
        return Err(BindError::ChartTypeMismatch { block: block.id() });
    }
    provided.bindings.validate(&provided.series)?;
    Ok(provided)
}
