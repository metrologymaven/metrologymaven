//! RPT.MODEL.BLOCKS.CHART acceptance through the document, journal and generation APIs.
#![allow(clippy::unwrap_used, clippy::panic, clippy::result_large_err)]

use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_project::{Bits, IdError, ObservationSource, Uuid};
use fid_replay::ReplayOutcome;
use fid_report::bind::{
    default_locale_rules, generate, BindError, EntityKind, GenContext, GenError, GenSource, JournalHead,
    MemoryGenMetadata, MemoryJournal, MemoryModel, ResolvedReport, ResolverRegistry, DEFAULT_KERNEL_VERSION,
};
use fid_report::blocks::chart::{
    execute_set_chart_block, invoke_cli, ChartBlockKind, ChartBlockResolver, ChartCmdCtx, ChartError, ChartPayload,
    ChartType, ProvidedSeries, SeriesProvider, SeriesProviders, SeriesRef, CHART_KIND_ID,
};
use fid_report::doc::{
    add_block, create_report, replay_exact, AddBlock, BlockKindId, CreateReport, KindRegistry, MemoryBackend,
    ReportBackend, ReportId, Untrusted, SET_CHART_BLOCK,
};
use fid_report::fmt::{Catalog, DefaultDecimals};
use fid_types::Digest;
use std::collections::BTreeMap;

const DATASET: &[u8] = include_bytes!("../../../fixtures/rpt/stats/trend_20parts/dataset.json");
const SERIES: &[u8] = include_bytes!("../../../fixtures/rpt/stats/trend_20parts/series.json");
macro_rules! example {
    ($name:literal) => {
        include_bytes!(concat!("../../../fixtures/rpt/stats/chart_series/v1_examples/", $name, ".json"))
    };
}
const HISTOGRAM: &[u8] = example!("histogram");

fn head(n: u8) -> JournalHead {
    JournalHead::new(Digest::from_bytes([n; 32]))
}

fn field<'a>(object: &'a CValue, name: &str) -> &'a CValue {
    let CValue::Obj(fields) = object else { panic!("expected object containing {name}") };
    &fields[name]
}

fn fields_mut(object: &mut CValue) -> &mut BTreeMap<String, CValue> {
    let CValue::Obj(fields) = object else { panic!("expected object") };
    fields
}

struct Ids(u64);

impl ObservationSource for Ids {
    fn now_ms(&mut self) -> Result<u64, IdError> {
        Ok(1_763_510_400_000 + self.0)
    }

    fn random_bits(&mut self, n: u32) -> Result<Bits, IdError> {
        self.0 += 1;
        Bits::new(n, u128::from(self.0))
    }
}

struct Provider(&'static [u8]);

impl SeriesProvider for Provider {
    fn series(&self, reference: &SeriesRef, at: &JournalHead) -> Result<ProvidedSeries, BindError> {
        assert_eq!(reference.as_str(), "S");
        assert_eq!(*at, head(1), "a newer head must not change a pinned report");
        ProvidedSeries::from_bytes(self.0, Default::default())
    }
}

struct Document {
    backend: MemoryBackend,
    kinds: KindRegistry,
    report: ReportId,
    block: Uuid,
    series: BTreeMap<SeriesRef, ChartType>,
}

impl Document {
    fn new() -> Self {
        let project = Uuid::parse("019a9f00-0003-7000-8000-000000000abc").unwrap();
        let mut backend = MemoryBackend::new(project);
        let mut kinds = KindRegistry::new();
        kinds.register(Box::new(ChartBlockKind)).unwrap();
        let mut ids = Ids(0);
        let create = CreateReport { project, title: Untrusted::text("Inspection").unwrap() };
        let report = create_report(&mut backend, &kinds, &mut ids, &create).unwrap();
        let trend = SeriesRef::new("S").unwrap();
        let initial = ChartPayload::new(ChartType::Trend, trend.clone(), "Original", "", "", false).unwrap();
        let add = AddBlock {
            report: report.id().uuid(),
            page: report.pages()[0].id().uuid(),
            after: None,
            kind: BlockKindId::new(CHART_KIND_ID),
            payload: initial.to_value(),
        };
        let block = add_block(&mut backend, &kinds, &mut ids, &add).unwrap().uuid();
        let series =
            BTreeMap::from([(trend, ChartType::Trend), (SeriesRef::new("V").unwrap(), ChartType::VectorGroup)]);
        Self { backend, kinds, report: report.id(), block, series }
    }

    fn command(&mut self) -> ChartCmdCtx<'_> {
        ChartCmdCtx { backend: &mut self.backend, kinds: &self.kinds, series: &self.series }
    }

    fn set(&mut self, kind: &str, series: &str) -> Result<CValue, ChartError> {
        let report = self.report.uuid().to_string();
        let block = self.block.to_string();
        invoke_cli(
            &mut self.command(),
            &[
                "set-chart-block",
                "--report",
                &report,
                "--block",
                &block,
                "--type",
                kind,
                "--series",
                series,
                "--title",
                "Bore 1",
                "--x-label",
                "Part",
                "--y-label",
                "Diameter (mm)",
                "--legend",
                "true",
                "--json",
            ],
        )
    }

    fn generate(&self, providers: SeriesProviders) -> Result<ResolvedReport, GenError> {
        self.generate_in(providers, "en")
    }

    fn generate_in(&self, providers: SeriesProviders, locale: &str) -> Result<ResolvedReport, GenError> {
        let report = self.backend.load(&self.report)?.unwrap().open(&self.report, &self.kinds)?;
        self.generate_source(GenSource::Report { report: &report, template: None }, providers, locale)
    }

    fn generate_source(
        &self,
        source: GenSource<'_>,
        providers: SeriesProviders,
        locale: &str,
    ) -> Result<ResolvedReport, GenError> {
        let project = self.backend.project();
        let mut journal = MemoryJournal::new();
        let id = Uuid::parse("019a9f00-0003-7000-8000-000000000def").unwrap();
        journal.append(head(1), project, EntityKind::Series, Some(id), SERIES.to_vec())?;
        journal.append(head(2), project, EntityKind::Series, Some(id), HISTOGRAM.to_vec())?;
        let mut resolvers = ResolverRegistry::new();
        resolvers.register(Box::new(ChartBlockResolver::new(providers)))?;
        let model = MemoryModel {
            head: head(1),
            characteristics: vec![],
            elements: vec![],
            stages: vec![],
            runs: vec![],
            results: vec![],
        };
        let ctx = GenContext {
            project,
            head: model.head,
            stages: vec![],
            runs: vec![],
            sources: vec![],
            locale: default_locale_rules(locale)?,
            units: None,
            default_decimals: DefaultDecimals::initial(),
            catalog: &Catalog::english(),
            kernel_version: DEFAULT_KERNEL_VERSION.into(),
            metadata: &MemoryGenMetadata::default(),
            query_provider: None,
        };
        generate(source, &ctx, &model, &journal, &self.kinds, &resolvers)
    }
}

#[test]
fn ac1_one_event_replays_and_generation_preserves_the_twenty_point_series_byte_for_byte() {
    let trend = fid_chart_series::parse(SERIES).unwrap().series;
    assert_eq!(trend.points.len(), 20);
    assert_eq!(trend.provenance.dataset_digest, Digest::from_bytes(digest_bytes(DATASET).0));
    assert_eq!(fid_chart_series::to_canonical_bytes(&trend).unwrap(), SERIES);
    let mut doc = Document::new();
    let before = doc.backend.journal().len();
    let reply = doc.set("trend", "S").unwrap();
    assert_eq!(doc.backend.journal().len(), before + 1);
    let event = doc.backend.journal().last().unwrap();
    assert_eq!(event.event_type(), SET_CHART_BLOCK);
    assert_eq!(event.event_type(), "report.set_chart_block@1");
    let stored = doc.backend.load(&doc.report).unwrap().unwrap();
    assert_eq!(field(&reply, "block_id"), &CValue::Str(doc.block.to_string()));
    assert_eq!(field(&reply, "report_digest"), &CValue::Str(stored.digest.as_str().into()));
    let report = stored.open(&doc.report, &doc.kinds).unwrap();
    let payload = report.block(&doc.block).unwrap().payload().value();
    let expected =
        ChartPayload::new(ChartType::Trend, SeriesRef::new("S").unwrap(), "Bore 1", "Part", "Diameter (mm)", true)
            .unwrap();
    assert_eq!(*payload, expected.to_value());
    assert_eq!(field(field(&event.to_value(), "payload"), "value"), payload);
    for key in ["title", "x_label", "y_label"] {
        assert_eq!(field(field(payload, key), "untrusted"), &CValue::Bool(true));
    }
    let replay = replay_exact(&doc.backend.journal_values(), &doc.kinds, doc.backend.project());
    assert_eq!(replay.outcome, ReplayOutcome::Identical);
    assert_eq!(replay.reports[&doc.report].1, stored.digest);

    let mut providers = SeriesProviders::new();
    providers.register(ChartType::Trend, Box::new(Provider(SERIES))).unwrap();
    assert!(providers.register(ChartType::Trend, Box::new(Provider(HISTOGRAM))).is_err());
    let generated = doc.generate(providers).unwrap();
    assert_eq!(generated.provenance.head, head(1));
    let block = &generated.pages[0].blocks[0];
    assert_eq!(block.id, doc.block);
    assert_eq!(block.kind.as_str(), "chart");
    assert_eq!(block.kind_version, 1);
    assert_eq!(field(&block.payload, "layout"), payload);
    assert_eq!(field(&block.payload, "labels"), &CValue::Arr(vec![]));
    assert_eq!(to_canonical_bytes(field(&block.payload, "series")).unwrap(), SERIES);
    let bytes = generated.to_canonical_bytes().unwrap();
    assert_eq!(ResolvedReport::from_canonical_bytes(&bytes).unwrap(), generated);
    assert_eq!(doc.backend.journal().len(), before + 1);
}

#[test]
fn cli_defaults_to_empty_axis_labels_and_no_legend_and_rejects_duplicate_series() {
    let mut doc = Document::new();
    let report = doc.report.uuid().to_string();
    let block = doc.block.to_string();
    let mut args = vec![
        "set-chart-block",
        "--report",
        &report,
        "--block",
        &block,
        "--type",
        "trend",
        "--series",
        "S",
        "--title",
        "Bore 1",
        "--json",
    ];
    invoke_cli(&mut doc.command(), &args).unwrap();
    let stored = doc.backend.load(&doc.report).unwrap().unwrap();
    let report = stored.open(&doc.report, &doc.kinds).unwrap();
    let actual = report.block(&doc.block).unwrap().payload().value();
    let expected = ChartPayload::new(ChartType::Trend, SeriesRef::new("S").unwrap(), "Bore 1", "", "", false).unwrap();
    assert_eq!(*actual, expected.to_value());
    let before = doc.backend.clone();
    args.extend(["--series", "V"]);
    assert!(invoke_cli(&mut doc.command(), &args).is_err());
    assert_eq!(doc.backend, before);
}

#[test]
fn ac2_incompatible_or_unknown_series_is_rejected_without_writing() {
    let mut doc = Document::new();
    let prior = doc.backend.clone();
    let e = doc.set("histogram", "S").unwrap_err();
    assert_eq!(e.code(), "report.chart_type_mismatch");
    assert_eq!(doc.backend, prior);
    let e = doc.set("trend", "unknown").unwrap_err();
    assert_eq!(e.code(), "report.series_unavailable");
    assert_eq!(doc.backend, prior);
}

#[test]
fn ac3_missing_vector_provider_names_the_block_during_generation() {
    let mut doc = Document::new();
    doc.set("vector_group", "V").unwrap();
    let prior = doc.backend.clone();
    let error = doc.generate(SeriesProviders::new()).unwrap_err();
    assert_eq!(error.code(), "report.series_unavailable");
    let GenError::Bind(BindError::SeriesUnavailable { block }) = error else { panic!("expected unavailable series") };
    assert_eq!(block.uuid(), doc.block);
    assert_eq!(doc.backend, prior);
}

#[test]
fn generation_rechecks_the_type_provided_at_the_pinned_head() {
    let mut doc = Document::new();
    doc.set("trend", "S").unwrap();
    let mut providers = SeriesProviders::new();
    providers.register(ChartType::Trend, Box::new(Provider(HISTOGRAM))).unwrap();
    let error = doc.generate(providers).unwrap_err();
    assert_eq!(error.code(), "report.chart_type_mismatch");
    let GenError::Bind(BindError::ChartTypeMismatch { block }) = error else { panic!("expected mismatched series") };
    assert_eq!(block.uuid(), doc.block);
}

#[test]
fn generation_preserves_unknown_fields_and_version_of_a_future_minor() {
    let future: &[u8] = example!("trend_minor9");
    assert!(!fid_chart_series::parse(future).unwrap().ignored_fields.is_empty());
    let mut providers = SeriesProviders::new();
    providers.register(ChartType::Trend, Box::new(Provider(future))).unwrap();
    let report = Document::new().generate(providers).unwrap();
    let stored = ResolvedReport::from_canonical_bytes(&report.to_canonical_bytes().unwrap()).unwrap();
    let series = field(&stored.pages[0].blocks[0].payload, "series");
    assert_eq!(field(series, "subtitle_key"), &CValue::Str("stats.chart.subtitle".into()));
    assert_eq!(to_canonical_bytes(series).unwrap(), future);
}

#[test]
fn generation_rejects_an_unsupported_major_with_the_contract_error() {
    let v2 = include_bytes!("../../../fixtures/rpt/stats/chart_series/v2_trend.json");
    let mut providers = SeriesProviders::new();
    providers.register(ChartType::Trend, Box::new(Provider(v2))).unwrap();
    let error = Document::new().generate(providers).unwrap_err();
    assert_eq!(error.code(), "report.chart_series_unsupported");
    assert!(matches!(
        error,
        GenError::Bind(BindError::ChartSeries(fid_chart_series::ChartSeriesError::Unsupported {
            major: 2, minor: 0, kind: Some(kind), ..
        })) if kind == "TREND"
    ));
}

#[test]
fn typed_series_use_the_contract_writer_and_invalid_input_keeps_the_contract_code() {
    let series = fid_chart_series::parse(SERIES).unwrap().series;
    let provided = ProvidedSeries::new(series.clone(), Default::default()).unwrap();
    assert_eq!(provided.series(), &series);
    assert_eq!(to_canonical_bytes(&provided.series_value().unwrap()).unwrap(), SERIES);
    let mut invalid = series;
    invalid.points.clear();
    let error = ProvidedSeries::new(invalid, Default::default()).unwrap_err();
    assert_eq!(error.code(), "report.chart_series_invalid");
    let error = ProvidedSeries::from_bytes(b"{}", Default::default()).unwrap_err();
    assert_eq!(error.code(), "report.chart_series_invalid");
}

#[test]
fn histogram_control_and_vector_panels_use_the_same_lossless_path() {
    let examples: &[(ChartType, &'static [u8])] = &[
        (ChartType::Histogram, HISTOGRAM),
        (ChartType::Control, example!("control_i")),
        (ChartType::Control, example!("control_mr")),
        (ChartType::Control, example!("control_r")),
        (ChartType::Control, example!("control_s")),
        (ChartType::Control, example!("control_xbar")),
        (ChartType::VectorGroup, example!("vector_group")),
    ];
    for &(kind, bytes) in examples {
        let mut doc = Document::new();
        doc.series.insert(SeriesRef::new("S").unwrap(), kind);
        doc.set(kind.as_str(), "S").unwrap();
        let mut providers = SeriesProviders::new();
        providers.register(kind, Box::new(Provider(bytes))).unwrap();
        let report = doc.generate(providers).unwrap();
        let payload = &report.pages[0].blocks[0].payload;
        assert_eq!(to_canonical_bytes(field(payload, "series")).unwrap(), bytes);
    }
}

#[test]
fn labels_are_limited_by_utf8_bytes_and_the_payload_cannot_store_measurements() {
    let mut doc = Document::new();
    let label = "é".repeat(64);
    let mut params = CValue::Obj(BTreeMap::from([
        ("report".into(), CValue::Str(doc.report.uuid().to_string())),
        ("block".into(), CValue::Str(doc.block.to_string())),
        ("chart_type".into(), CValue::Str("trend".into())),
        ("series".into(), CValue::Str("S".into())),
        ("title".into(), CValue::Str(label.clone())),
        ("x_label".into(), CValue::Str(label.clone())),
        ("y_label".into(), CValue::Str(label.clone())),
        ("legend".into(), CValue::Bool(false)),
    ]));
    execute_set_chart_block(&mut doc.command(), &params).unwrap();
    let prior = doc.backend.clone();
    for field in ["title", "x_label", "y_label"] {
        for invalid in [format!("{label}x"), "0xA".into(), "bad\0text".into()] {
            fields_mut(&mut params).insert(field.into(), CValue::Str(invalid));
            let e = execute_set_chart_block(&mut doc.command(), &params).unwrap_err();
            assert_eq!(e.code(), "report.invalid_block_payload", "{field}");
            assert_eq!(doc.backend, prior);
        }
        fields_mut(&mut params).insert(field.into(), CValue::Str(label.clone()));
    }
    let mut events = doc.backend.journal_values();
    let last = events.len() - 1;
    let envelope = fields_mut(&mut events[last]).get_mut("payload").unwrap();
    let payload = fields_mut(envelope).get_mut("value").unwrap();
    fields_mut(payload).insert("points".into(), CValue::Arr(vec![]));
    assert_eq!(ChartPayload::from_value(payload).unwrap_err().code(), "report.invalid_block_payload");
    let replay = replay_exact(&events, &doc.kinds, doc.backend.project());
    assert_eq!(replay.outcome, ReplayOutcome::Divergent);
    assert_eq!(replay.first_mismatch, Some(last));
}

#[path = "chart_block/evidence.rs"]
mod evidence;

#[path = "chart_block/templates.rs"]
mod templates;

#[path = "chart_block/bus.rs"]
mod bus;
