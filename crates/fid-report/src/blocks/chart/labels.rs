//! Numbers in a chart are formatted from the provider's bindings at the
//! generation head (REQ-RPT.MODEL.BLOCKS.CHART-005). The series coordinates
//! are for plotting. They are never a source of display text here.

use crate::bind::BindError;
use crate::fmt::agree;
use crate::fmt::{self as rpt_fmt, Characteristic, FmtContext, FmtError, LimitUnit, ValueRecord, ValueText};
use fid_canon::CValue;
use fid_chart_series::ChartSeries;
use fid_num::kdec::Decimal;
use std::collections::BTreeMap;

/// Destination of a printed number. Each index is zero-based in its own
/// collection. Data labels and reference lines use the series order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LabelRole {
    /// Label of a plotted point or bin.
    Data(usize),
    /// Label of an x-axis tick.
    XTick(usize),
    /// Label of a y-axis tick.
    YTick(usize),
    /// Value of a reference line.
    Reference(usize),
    /// Numeric part of an annotation.
    Annotation(usize),
    /// Numeric part of a legend.
    Legend(usize),
}

impl LabelRole {
    fn location(self) -> (&'static str, usize) {
        match self {
            Self::Data(i) => ("data", i),
            Self::XTick(i) => ("x_tick", i),
            Self::YTick(i) => ("y_tick", i),
            Self::Reference(i) => ("reference", i),
            Self::Annotation(i) => ("annotation", i),
            Self::Legend(i) => ("legend", i),
        }
    }
}

/// Printable numbers for one series, in stable role and index order. An
/// omitted position has no number to print. Keeping the whole FMT value
/// retains the labels, markers, warnings and formatter identity together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeriesBindings {
    values: BTreeMap<LabelRole, ValueText>,
}

impl SeriesBindings {
    /// Bind a journaled result, preserving its decision and evidence labels.
    pub fn bind_record(
        &mut self,
        role: LabelRole,
        record: &ValueRecord<'_>,
        characteristic: &Characteristic,
        ctx: &FmtContext<'_>,
    ) -> Result<(), FmtError> {
        self.insert(role, rpt_fmt::fmt_value(record, characteristic, ctx)?)
    }

    /// Bind a tick, bin count or other provider-supplied number with no
    /// per-record decision. Its SI value is the characteristic's nominal.
    pub fn bind_number(
        &mut self,
        role: LabelRole,
        characteristic: &Characteristic,
        ctx: &FmtContext<'_>,
    ) -> Result<(), FmtError> {
        self.insert(role, rpt_fmt::fmt_requirement(characteristic, ctx)?)
    }

    /// Bind an exact limit with FMT's limit precision and rounding marker.
    pub fn bind_limit(
        &mut self,
        role: LabelRole,
        characteristic: &Characteristic,
        limit: Decimal,
        unit: LimitUnit,
        ctx: &FmtContext<'_>,
    ) -> Result<(), FmtError> {
        self.insert(role, rpt_fmt::fmt_limit(characteristic, limit, unit, ctx)?)
    }

    fn insert(&mut self, role: LabelRole, value: ValueText) -> Result<(), FmtError> {
        let std::collections::btree_map::Entry::Vacant(entry) = self.values.entry(role) else {
            return Err(FmtError::Unformattable { record: value.record().to_owned(), reason: "duplicate_chart_label" });
        };
        entry.insert(value);
        Ok(())
    }

    /// The bound value at a given chart position, including its labels and markers.
    pub fn get(&self, role: LabelRole) -> Option<&ValueText> {
        self.values.get(&role)
    }

    /// Iterate in the same order used in the generated report.
    pub fn iter(&self) -> impl Iterator<Item = (LabelRole, &ValueText)> {
        self.values.iter().map(|(&role, text)| (role, text))
    }

    pub(super) fn validate(&self, series: &ChartSeries) -> Result<(), BindError> {
        for (role, value) in self.iter() {
            match role {
                LabelRole::Data(i) => {
                    let point = series.points.get(i).ok_or(BindError::StoreInvalid("chart label point"))?;
                    if let Some(id) = &point.record {
                        // An unlabelled nominal must not stand in for a result,
                        // even when a characteristic has the same ID.
                        if id != value.record() || value.labels().is_empty() {
                            return Err(BindError::StoreInvalid("chart label record"));
                        }
                    }
                    if !agree::shows_point(value, point, &series.y) {
                        return Err(BindError::StoreInvalid("chart label differs from its point"));
                    }
                }
                LabelRole::Reference(i) => {
                    let line = series.ref_lines.get(i).ok_or(BindError::StoreInvalid("chart label reference"))?;
                    if !agree::shows_line(value, line) {
                        return Err(BindError::StoreInvalid("chart label differs from its line"));
                    }
                }
                // The series gives no value for a tick, an annotation or a legend to compare with.
                LabelRole::XTick(_) | LabelRole::YTick(_) | LabelRole::Annotation(_) | LabelRole::Legend(_) => {}
            }
        }
        Ok(())
    }

    /// GEN supplies its normal value projection to collect formatter
    /// versions and warnings just as for text and table cells.
    pub(crate) fn to_value_with(&self, legend: bool, mut emit: impl FnMut(&ValueText) -> CValue) -> CValue {
        CValue::Arr(
            self.iter()
                .filter(|(role, _)| legend || !matches!(role, LabelRole::Legend(_)))
                .map(|(role, value)| {
                    let (name, index) = role.location();
                    CValue::Obj(
                        [
                            ("role".to_owned(), CValue::Str(name.to_owned())),
                            ("index".to_owned(), CValue::Str(index.to_string())),
                            ("value".to_owned(), emit(value)),
                        ]
                        .into_iter()
                        .collect(),
                    )
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fmt::{
        Catalog, DefaultDecimals, InterpretationStatus, Label, LocaleRules, SiValue, UnitOverride, ValueKind,
    };
    use fid_gdt::chars::record::EvaluationBasis;
    use fid_kdec::{Catalog as RuleCatalog, Decision, EvidenceBasis, Outcome, RuleRef};
    use fid_kunc::UncertaintyStatement;
    use fid_num::fmt::Unit;

    const TREND: &[u8] = include_bytes!("../../../../../fixtures/rpt/stats/trend_20parts/series.json");
    const DECLARED: &[u8] = include_bytes!("../../../../../fixtures/unc/stmt/valid/uec1_declared.json");

    fn length() -> Characteristic {
        Characteristic {
            id: "C1".into(),
            kind: Some(ValueKind::Length),
            unit: Unit::Mm,
            decimals: Some(3),
            limits: None,
            nominal: Some(SiValue::from_bits(0x3f84_7ae1_47ae_147b)), // 10 mm
        }
    }

    fn context(catalog: &Catalog) -> Result<FmtContext<'_>, crate::fmt::LocaleError> {
        Ok(FmtContext {
            locale: LocaleRules::new("de", "test-1", ',', Some('.'), 3, 3, "-")?,
            units: UnitOverride::NONE,
            default_decimals: DefaultDecimals::initial(),
            catalog,
        })
    }

    #[test]
    fn ac5_declared_data_and_every_print_role_use_fmt() -> Result<(), Box<dyn std::error::Error>> {
        let series = fid_chart_series::parse(TREND)?.series;
        let statement = UncertaintyStatement::parse_canonical(DECLARED).map_err(|_| "declared fixture")?;
        let rule = RuleRef::parse("dr:simple-acceptance@1").map_err(|_| "rule ID")?;
        let rules = RuleCatalog::builtin().map_err(|_| "catalog")?;
        let resolved = rules.resolve(&rule).map_err(|_| "decision rule")?;
        let basis = EvidenceBasis::of(&statement).map_err(|_| "evidence")?;
        let decision = Decision::new(Some(&resolved), Outcome::Conforms, Some(basis)).map_err(|_| "decision")?;
        let catalog = Catalog::english();
        let ctx = context(&catalog)?;
        let ch = length();
        let mut bindings = SeriesBindings::default();
        // SI bindings for the fixture's first two results (10.001 and 10.003 mm).
        let readings = [0x3f84_7b67_7f6b_1a2a, 0x3f84_7c73_eee5_2589];
        for (i, bits) in readings.into_iter().enumerate() {
            let id = series.points.get(i).and_then(|p| p.record.clone()).ok_or("record")?;
            let interpretation = InterpretationStatus::of_record_bytes(id.as_bytes());
            let record = ValueRecord {
                id,
                value: SiValue::from_bits(bits),
                basis: EvaluationBasis::Points,
                decision: (&decision).into(),
                statement: &statement,
                acceptance: None,
                transcription: None,
                gauge: None,
                record_digest: interpretation.record_digest(),
                interpretation,
            };
            let role = LabelRole::Data(i);
            bindings.bind_record(role, &record, &ch, &ctx)?;
            let value = bindings.get(role).ok_or("missing data label")?;
            assert_eq!(value, &rpt_fmt::fmt_value(&record, &ch, &ctx)?);
            for label in [Label::Claimed, Label::DeclaredInput] {
                assert!(value
                    .text()
                    .labels
                    .iter()
                    .any(|item| item.label == label && item.text == label.text(&catalog)));
            }
            // A second binding must not overwrite the evidence of the first.
            assert!(bindings.bind_number(role, &ch, &ctx).is_err());
        }
        let ordinal = Characteristic {
            id: "part".into(),
            kind: Some(ValueKind::Scalar),
            unit: Unit::One,
            decimals: Some(0),
            nominal: Some(SiValue::from_bits(0x3ff0_0000_0000_0000)),
            limits: None,
        };
        bindings.bind_number(LabelRole::XTick(0), &ordinal, &ctx)?;
        assert_eq!(bindings.get(LabelRole::XTick(0)), Some(&rpt_fmt::fmt_requirement(&ordinal, &ctx)?));
        for role in [LabelRole::Legend(0), LabelRole::Annotation(0), LabelRole::YTick(0)] {
            bindings.bind_number(role, &ch, &ctx)?;
            assert_eq!(bindings.get(role), Some(&rpt_fmt::fmt_requirement(&ch, &ctx)?));
        }
        let limit = Decimal::parse("0.009975").map_err(|_| "LSL")?;
        bindings.bind_limit(LabelRole::Reference(1), &ch, limit, LimitUnit::Si, &ctx)?;
        assert_eq!(bindings.get(LabelRole::Reference(1)), Some(&rpt_fmt::fmt_limit(&ch, limit, LimitUnit::Si, &ctx)?));
        bindings.validate(&series)?;
        let printed = bindings.to_value_with(true, |v| CValue::Str(v.text().display.to_owned()));
        let CValue::Arr(rows) = printed else { return Err("expected labels".into()) };
        assert_eq!(rows.len(), 7);
        for (row, expected) in rows.iter().zip(["10,001", "10,003", "1", "10,000", "9,975", "10,000", "10,000"]) {
            let CValue::Obj(fields) = row else { return Err("expected label".into()) };
            assert_eq!(fields.get("value"), Some(&CValue::Str(expected.into())));
        }
        Ok(())
    }

    #[test]
    fn hidden_legend_does_not_emit_text_or_register_a_formatter() -> Result<(), Box<dyn std::error::Error>> {
        let catalog = Catalog::english();
        let ctx = context(&catalog)?;
        let mut bindings = SeriesBindings::default();
        bindings.bind_number(LabelRole::Legend(0), &length(), &ctx)?;
        bindings.bind_number(LabelRole::YTick(0), &Characteristic { id: "tick".into(), ..length() }, &ctx)?;
        let mut emitted = Vec::new();
        let output = bindings.to_value_with(false, |value| {
            emitted.push(value.record().to_owned());
            CValue::Str(value.text().display.to_owned())
        });
        assert_eq!(emitted, ["tick"]);
        assert!(matches!(output, CValue::Arr(items) if items.len() == 1));
        Ok(())
    }

    #[test]
    fn converted_reference_keeps_its_own_rounding_marker() -> Result<(), Box<dyn std::error::Error>> {
        let catalog = Catalog::english();
        let mut ctx = context(&catalog)?;
        ctx.units = UnitOverride::new(Some(Unit::In), None).ok_or("inch override")?;
        let mut bindings = SeriesBindings::default();
        let role = LabelRole::Reference(1);
        let limit = Decimal::parse("0.009975").map_err(|_| "LSL")?;
        bindings.bind_limit(role, &length(), limit, LimitUnit::Si, &ctx)?;
        let shown = bindings.get(role).ok_or("missing reference")?;
        assert_eq!(shown.unit(), Unit::In);
        assert!(shown.has_marker(crate::fmt::Marker::RoundedLimit));
        assert_eq!(shown, &rpt_fmt::fmt_limit(&length(), limit, LimitUnit::Si, &ctx)?);
        Ok(())
    }

    #[test]
    fn a_label_must_show_the_value_that_is_drawn() -> Result<(), Box<dyn std::error::Error>> {
        let mut series = fid_chart_series::parse(TREND)?.series;
        for point in &mut series.points {
            point.record = None; // bins and bare points take a number without a decision
        }
        let catalog = Catalog::english();
        let metric = context(&catalog)?;
        let mut inch = context(&catalog)?;
        inch.units = UnitOverride::new(Some(Unit::In), None).ok_or("inch override")?;
        // 9.996 mm, the third point, and neighbours that differ by one in the last place shown.
        for (bits, same) in [
            (0x3f84_78c8_68b9_fdbd, true),  // 0.009996
            (0x3f84_7842_30fc_f80e, false), // 0.009995
            (0x3f84_794e_a077_036d, false), // 0.009997
            (0x3fef_fcb9_23a2_9c78, false), // 0.9996
        ] {
            let ch = Characteristic { nominal: Some(SiValue::from_bits(bits)), ..length() };
            let mut bindings = SeriesBindings::default();
            bindings.bind_number(LabelRole::Data(2), &ch, &metric)?;
            assert_eq!(bindings.validate(&series).is_ok(), same, "{bits:#x}");
        }
        for ctx in [&metric, &inch] {
            for (limit, same) in [("0.009975", true), ("0.010025", false), ("0.00998", false)] {
                let limit = Decimal::parse(limit).map_err(|_| "limit")?;
                let mut bindings = SeriesBindings::default();
                bindings.bind_limit(LabelRole::Reference(1), &length(), limit, LimitUnit::Si, ctx)?;
                assert_eq!(bindings.validate(&series).is_ok(), same, "{limit:?}");
            }
        }
        // A length is no count, and a count no length.
        let count = Characteristic {
            id: "part".into(),
            kind: Some(ValueKind::Scalar),
            unit: Unit::One,
            decimals: Some(0),
            nominal: Some(SiValue::from_bits(0x4024_0000_0000_0000)), // 10
            limits: None,
        };
        let mut bindings = SeriesBindings::default();
        bindings.bind_number(LabelRole::Reference(0), &count, &metric)?;
        assert!(bindings.validate(&series).is_err());
        Ok(())
    }

    #[test]
    fn rejects_dangling_and_unlabelled_record_bindings() -> Result<(), Box<dyn std::error::Error>> {
        let series = fid_chart_series::parse(TREND)?.series;
        let catalog = Catalog::english();
        let ctx = context(&catalog)?;
        SeriesBindings::default().validate(&series)?;
        for role in
            [LabelRole::Data(0), LabelRole::Data(series.points.len()), LabelRole::Reference(series.ref_lines.len())]
        {
            let mut bindings = SeriesBindings::default();
            bindings.bind_number(role, &length(), &ctx)?;
            assert!(matches!(bindings.validate(&series), Err(BindError::StoreInvalid(_))));
        }
        Ok(())
    }
}
