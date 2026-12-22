//! AC-5 through report generation, including its formatter provenance and wire representation.

use super::*;
use fid_gdt::chars::record::EvaluationBasis;
use fid_kdec::{Catalog as RuleCatalog, Decision, EvidenceBasis, Outcome, RuleRef};
use fid_kunc::UncertaintyStatement;
use fid_num::{fmt::Unit, kdec::Decimal};
use fid_report::bind::FormatterVersion;
use fid_report::blocks::chart::labels::{LabelRole, SeriesBindings};
use fid_report::fmt::{
    fmt_limit, fmt_requirement, fmt_value, Characteristic, FmtContext, InterpretationStatus, Label, LimitUnit, Marker,
    SiValue, UnitOverride, ValueKind, ValueRecord, ValueText,
};

const DECLARED: &[u8] = include_bytes!("../../../../fixtures/unc/stmt/valid/uec1_declared.json");

struct DeclaredTrend {
    statement: UncertaintyStatement,
    decision: Decision,
}

impl DeclaredTrend {
    fn new() -> Self {
        let statement = UncertaintyStatement::parse_canonical(DECLARED).unwrap();
        let rules = RuleCatalog::builtin().unwrap();
        let rule = rules.resolve(&RuleRef::parse("dr:simple-acceptance@1").unwrap()).unwrap();
        let evidence = EvidenceBasis::of(&statement).unwrap();
        let decision = Decision::new(Some(&rule), Outcome::Conforms, Some(evidence)).unwrap();
        Self { statement, decision }
    }

    fn first_record(&self) -> ValueRecord<'_> {
        let id = fid_chart_series::parse(SERIES).unwrap().series.points[0].record.clone().unwrap();
        let interpretation = InterpretationStatus::test_of_record_bytes(id.as_bytes());
        ValueRecord {
            id,
            value: SiValue::from_bits(0x3f84_7b67_7f6b_1a2a), // 10.001 mm in SI
            basis: EvaluationBasis::Points,
            decision: (&self.decision).into(),
            statement: &self.statement,
            acceptance: None,
            transcription: None,
            gauge: None,
            record_digest: interpretation.record_digest(),
            interpretation,
        }
    }
}

fn bore(unit: Unit) -> Characteristic {
    Characteristic {
        id: "C1".into(),
        kind: Some(ValueKind::Length),
        unit,
        decimals: Some(3),
        nominal: Some(SiValue::from_bits(0x3f84_7ae1_47ae_147b)),
        limits: None,
    }
}

fn part() -> Characteristic {
    Characteristic {
        id: "part".into(),
        kind: Some(ValueKind::Scalar),
        unit: Unit::One,
        decimals: Some(0),
        nominal: Some(SiValue::from_bits(0x3ff0_0000_0000_0000)),
        limits: None,
    }
}

impl SeriesProvider for DeclaredTrend {
    fn series(&self, _: &SeriesRef, _: &JournalHead) -> Result<ProvidedSeries, BindError> {
        panic!("generation must pass the report's formatting context")
    }

    fn series_with_context(
        &self,
        reference: &SeriesRef,
        at: &JournalHead,
        ctx: &FmtContext<'_>,
    ) -> Result<ProvidedSeries, BindError> {
        assert_eq!(reference.as_str(), "S");
        assert_eq!(*at, head(1));
        let mut bindings = SeriesBindings::default();
        bindings.bind_record(LabelRole::Data(0), &self.first_record(), &bore(Unit::Mm), ctx).unwrap();
        bindings.bind_number(LabelRole::XTick(0), &part(), ctx).unwrap();
        bindings.bind_number(LabelRole::YTick(0), &bore(Unit::Mm), ctx).unwrap();
        // The LSL is exact in mm. Its inch label must retain FMT's rounded-limit marker.
        let lsl = Decimal::parse("0.009975").unwrap();
        bindings.bind_limit(LabelRole::Reference(1), &bore(Unit::In), lsl, LimitUnit::Si, ctx).unwrap();
        ProvidedSeries::from_bytes(SERIES, bindings)
    }
}

fn assert_printed(row: &CValue, role: &str, index: &str, expected: &ValueText) {
    assert_eq!(field(row, "role"), &CValue::Str(role.into()));
    assert_eq!(field(row, "index"), &CValue::Str(index.into()));
    let value = field(row, "value");
    let shown = expected.text();
    assert_eq!(field(value, "canonical"), &CValue::Str(shown.canonical.into()));
    assert_eq!(field(value, "display"), &CValue::Str(shown.display.into()));
    assert_eq!(field(value, "formatter"), &CValue::Str(expected.formatter().to_string()));
    assert_eq!(field(value, "unit"), &CValue::Str(shown.unit.symbol().into()));
    assert_eq!(field(value, "side"), &CValue::Str(expected.side().name().into()));
    let labels = shown.labels.iter().map(|label| CValue::Str(label.text.clone())).collect();
    assert_eq!(field(value, "labels"), &CValue::Arr(labels));
    let CValue::Arr(markers) = field(value, "markers") else { panic!("missing chart markers") };
    assert_eq!(markers.len(), shown.markers.len());
    for (actual, marker) in markers.iter().zip(shown.markers) {
        assert_eq!(field(actual, "key"), &CValue::Str(marker.marker.key().into()));
        assert_eq!(field(actual, "text"), &CValue::Str(marker.text.clone()));
    }
}

#[test]
fn ac5_generation_preserves_declared_evidence_and_localized_fmt_text_per_chart_label() {
    let mut doc = Document::new();
    doc.set("trend", "S").unwrap();
    let mut providers = SeriesProviders::new();
    providers.register(ChartType::Trend, Box::new(DeclaredTrend::new())).unwrap();
    let report = doc.generate_in(providers, "de").unwrap();
    let bytes = report.to_canonical_bytes().unwrap();
    let stored = ResolvedReport::from_canonical_bytes(&bytes).unwrap();
    let payload = &stored.pages[0].blocks[0].payload;
    assert_eq!(to_canonical_bytes(field(payload, "series")).unwrap(), SERIES);
    let CValue::Arr(rows) = field(payload, "labels") else { panic!("missing chart labels") };
    assert_eq!(rows.len(), 4);

    let ctx = FmtContext {
        locale: default_locale_rules("de").unwrap(),
        units: UnitOverride::NONE,
        default_decimals: DefaultDecimals::initial(),
        catalog: &Catalog::english(),
    };
    let data = fmt_value(&DeclaredTrend::new().first_record(), &bore(Unit::Mm), &ctx).unwrap();
    let x = fmt_requirement(&part(), &ctx).unwrap();
    let y = fmt_requirement(&bore(Unit::Mm), &ctx).unwrap();
    let limit = fmt_limit(&bore(Unit::In), Decimal::parse("0.009975").unwrap(), LimitUnit::Si, &ctx).unwrap();
    assert_ne!(data.text().canonical, data.text().display);
    assert!(limit.has_marker(Marker::RoundedLimit));
    assert_printed(&rows[0], "data", "0", &data);
    assert_printed(&rows[1], "x_tick", "0", &x);
    assert_printed(&rows[2], "y_tick", "0", &y);
    assert_printed(&rows[3], "reference", "1", &limit);
    let CValue::Arr(labels) = field(field(&rows[0], "value"), "labels") else { panic!("missing evidence labels") };
    for label in [Label::Claimed, Label::DeclaredInput] {
        assert!(labels.contains(&CValue::Str(label.text(ctx.catalog))));
    }
    assert_eq!(stored.provenance.head, head(1));
    assert_eq!(stored.provenance.locale, "de");
    assert_eq!(
        stored.provenance.formatters,
        [FormatterVersion::of(data.formatter()), FormatterVersion::of(x.formatter())]
    );
}
