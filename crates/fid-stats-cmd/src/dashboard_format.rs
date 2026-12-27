//! Dashboard numbers use the report formatters (RPT.STATS.DASH.OPEN-003).
//! Aggregates use the unlabelled requirement path. Extrema can represent
//! nonconforming observations. Chart lines use the report's exact-limit policy.

use crate::dataset::Column;
use crate::invoke::{obj, text};
use fid_canon::CValue;
use fid_num::fmt::{self, FormatSpec, FormatterId, Precision, Unit};
use fid_num::kdec::{cmp_dec, Decimal};
use fid_report::fmt::{
    fmt_limit, fmt_requirement, Catalog, Characteristic, DefaultDecimals, FmtContext, LimitUnit, LocaleRules, Marker,
    SiValue, UnitOverride, ValueKind, ValueText,
};

const INVALID: &str = "report.unformattable";

fn context(catalog: &Catalog) -> Result<FmtContext<'_>, &'static str> {
    // The pinned English entry in fixtures/rpt/model/fmt/locale_corpus.json.
    let locale = LocaleRules::new("en", "dashboard-v1", '.', Some(','), 3, 3, "-").map_err(|_| INVALID)?;
    Ok(FmtContext { locale, units: UnitOverride::NONE, default_decimals: DefaultDecimals::initial(), catalog })
}

fn characteristic(symbol: &str) -> Result<Characteristic, &'static str> {
    let (kind, unit) = match symbol {
        "" | "1" => (ValueKind::Scalar, Unit::One),
        "m" => (ValueKind::Length, Unit::M),
        "mm" => (ValueKind::Length, Unit::Mm),
        "um" => (ValueKind::Length, Unit::Um),
        "in" => (ValueKind::Length, Unit::In),
        "rad" => (ValueKind::Angle, Unit::Rad),
        "deg" => (ValueKind::Angle, Unit::Deg),
        _ => return Err(INVALID),
    };
    Ok(Characteristic { id: "dashboard".into(), kind: Some(kind), unit, decimals: None, limits: None, nominal: None })
}

fn wire(value: &ValueText) -> CValue {
    let shown = value.text();
    let conversion = value.exact_conversion();
    obj([
        ("canonical", text(shown.canonical)),
        ("display", text(shown.display)),
        ("unit", text(shown.unit.symbol())),
        ("formatter", text(&value.formatter().to_string())),
        ("formatter_version", CValue::Num(f64::from(value.formatter().major))),
        ("digits_added", CValue::Num(f64::from(value.digits_added()))),
        ("side", text(value.side().name())),
        ("labels", CValue::Arr(shown.labels.iter().map(|l| text(&l.text)).collect())),
        ("markers", CValue::Arr(shown.markers.iter().map(|m| text(m.marker.key())).collect())),
        (
            "exact_conversion",
            obj([
                ("from", text(conversion.from.symbol())),
                ("to", text(conversion.to.symbol())),
                ("factor", text(conversion.factor)),
                ("pi_enclosure", conversion.pi_enclosure.map_or(CValue::Null, |i| CValue::Num(f64::from(i)))),
            ]),
        ),
    ])
}

fn cell(mut ch: Characteristic, si: f64) -> Result<CValue, &'static str> {
    ch.nominal = Some(SiValue::new(si));
    let value = fmt_requirement(&ch, &context(&Catalog::english())?).map_err(|e| e.code())?;
    Ok(wire(&value))
}

pub(crate) fn count(n: u64) -> Result<CValue, &'static str> {
    if n > 1 << 53 {
        return Err(INVALID);
    }
    let mut ch = characteristic("1")?;
    ch.decimals = Some(0);
    cell(ch, n as f64)
}

/// Observations are in the data-set unit. The formatter expects SI.
fn to_si(value: f64, unit: Unit) -> Result<f64, &'static str> {
    let si = match unit {
        Unit::Mm => value / 1_000.,
        Unit::Um => value / 1_000_000.,
        Unit::In => value * 0.0254,
        Unit::Deg => value * (std::f64::consts::PI / 180.),
        _ => value,
    };
    if si == 0. && value != 0. {
        return Err(INVALID);
    }
    Ok(si)
}

pub(crate) fn number(value: f64, unit: &str) -> Result<CValue, &'static str> {
    let ch = characteristic(unit)?;
    let si = to_si(value, ch.unit)?;
    cell(ch, si)
}

/// REQ-RPT-007. A minimum or maximum may identify several observations.
/// Preserve any recorded nonconformance and keep the displayed number on
/// its original side of both the exact and the displayed limits.
pub(crate) fn extremum(value: f64, column: &Column) -> Result<CValue, &'static str> {
    if !column.entries.iter().any(|e| e.value == value && e.outcome == "NONCONFORMS") {
        return number(value, &column.unit);
    }
    let mut ch = characteristic(&column.unit)?;
    ch.nominal = Some(SiValue::new(to_si(value, ch.unit)?));
    let catalog = Catalog::english();
    let ctx = context(&catalog)?;
    let default = ctx.default_decimals.get(ch.unit).ok_or(INVALID)?;
    let mut limits = Vec::new();
    for bound in [column.lsl, column.usl].into_iter().flatten() {
        let direction = value.partial_cmp(&bound).ok_or(INVALID)?;
        if direction.is_eq() {
            return Err(INVALID);
        }
        let exact = line_decimal(bound)?;
        let line = shown_limit(exact, &ch, &ctx)?;
        let displayed = Decimal::parse(line.text().canonical).map_err(|_| INVALID)?;
        limits.push((exact, displayed, direction));
    }
    for places in default..=fmt::MAX_DECIMALS {
        ch.decimals = Some(places);
        let shown = fmt_requirement(&ch, &ctx).map_err(|_| INVALID)?;
        let rendered = Decimal::parse(shown.text().canonical).map_err(|_| INVALID)?;
        if limits.iter().all(|(exact, displayed, direction)| {
            cmp_dec(&rendered, exact) == *direction && cmp_dec(&rendered, displayed) == *direction
        }) {
            let CValue::Obj(mut fields) = wire(&shown) else { return Err(INVALID) };
            fields.insert("digits_added".into(), CValue::Num(f64::from(places - default)));
            fields.insert("markers".into(), CValue::Arr(vec![text(Marker::Nonconformance.key())]));
            return Ok(CValue::Obj(fields));
        }
    }
    Err(INVALID)
}

/// Chart lines carry binary64 values, not authored decimal text. Recover
/// the shortest kernel decimal that round-trips in the line's own unit.
/// Keep all length conversions exact until fmt_limit receives the decimal.
fn line_decimal(value: f64) -> Result<Decimal, &'static str> {
    if !value.is_finite() {
        return Err(INVALID);
    }
    for n in 1..=fmt::MAX_SIG_DIGITS {
        let spec = FormatSpec {
            formatter: FormatterId::SCALAR_V1,
            unit: Unit::One,
            precision: Precision::SigDigits(n),
            limits: None,
        };
        let result = fmt::format(value, &spec).map_err(|_| INVALID)?;
        let decimal = Decimal::parse(&result.value).map_err(|_| INVALID)?;
        if decimal.to_f64().is_ok_and(|x| x == value) {
            return Ok(decimal);
        }
    }
    Err(INVALID)
}

pub(crate) fn ref_line(value: f64, unit: &str) -> Result<CValue, &'static str> {
    let ch = characteristic(unit)?;
    let raw = line_decimal(value)?;
    let shown = shown_limit(raw, &ch, &context(&Catalog::english())?)?;
    Ok(wire(&shown))
}

fn shown_limit(raw: Decimal, ch: &Characteristic, ctx: &FmtContext<'_>) -> Result<ValueText, &'static str> {
    let limit = match ch.unit {
        Unit::Mm => raw.shift10(-3),
        Unit::Um => raw.shift10(-6),
        Unit::In => raw.mul(&Decimal::new(false, 254, -4).map_err(|_| INVALID)?),
        _ => Ok(raw),
    }
    .map_err(|_| INVALID)?;
    let source = if ch.unit == Unit::Deg { LimitUnit::Deg } else { LimitUnit::Si };
    fmt_limit(ch, limit, source, ctx).map_err(|e| e.code())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field<'a>(value: &'a CValue, name: &str) -> Option<&'a CValue> {
        match value {
            CValue::Obj(map) => map.get(name),
            _ => None,
        }
    }

    #[test]
    fn counts_and_indices_have_distinct_scalar_precision() -> Result<(), &'static str> {
        let n = count(1234)?;
        assert_eq!(field(&n, "canonical"), Some(&text("1234")));
        assert_eq!(field(&n, "display"), Some(&text("1,234")));
        assert_eq!(field(&n, "formatter"), Some(&text("fmt.scalar@1")));
        assert_eq!(field(&n, "formatter_version"), Some(&CValue::Num(1.)));
        assert_eq!(field(&number(1.25, "")?, "canonical"), Some(&text("1.2500")));
        assert_eq!(count((1 << 53) + 1), Err(INVALID));
        Ok(())
    }

    #[test]
    fn values_round_trip_through_their_declared_units() -> Result<(), &'static str> {
        for (unit, expected, formatter) in [
            ("mm", "11.000", "fmt.length@1"),
            ("um", "11.0", "fmt.length@1"),
            ("in", "11.0000", "fmt.length@1"),
            ("deg", "11.0000", "fmt.angle@1"),
            ("rad", "11.000000", "fmt.angle@1"),
        ] {
            let cell = number(11., unit)?;
            assert_eq!(field(&cell, "canonical"), Some(&text(expected)));
            assert_eq!(field(&cell, "unit"), Some(&text(unit)));
            assert_eq!(field(&cell, "formatter"), Some(&text(formatter)));
            assert_eq!(field(&cell, "exact_conversion").and_then(|c| field(c, "to")), Some(&text(unit)));
        }
        Ok(())
    }

    #[test]
    fn nonconforming_extrema_stay_distinct_from_their_limits() -> Result<(), &'static str> {
        for (value, lsl, usl, expected) in
            [(16.0001, None, Some(16.), "16.0001"), (15.9999, Some(16.), None, "15.9999")]
        {
            let mut col = Column::new("C1", "length", "mm");
            col.lsl = lsl;
            col.usl = usl;
            let mut entry = crate::dataset::Reading::new("rec-1", "P", "R1", value, "length", "mm");
            entry.outcome = "NONCONFORMS".into();
            col.entries.push(entry);
            let shown = extremum(value, &col)?;
            assert_eq!(field(&shown, "canonical"), Some(&text(expected)));
            assert_ne!(field(&shown, "display"), field(&ref_line(16., "mm")?, "display"));
            assert_eq!(field(&shown, "digits_added"), Some(&CValue::Num(1.)));
            assert_eq!(field(&shown, "markers"), Some(&CValue::Arr(vec![text("report.marker.nonconformance")])));
            assert_eq!(extremum(13., &col)?, number(13., "mm")?);
        }
        Ok(())
    }

    #[test]
    fn unresolved_nonconforming_extremum_fails_closed() {
        let mut col = Column::new("C1", "length", "mm");
        col.usl = Some(0.);
        let mut entry = crate::dataset::Reading::new("rec-1", "P", "R1", 1e-28, "length", "mm");
        entry.outcome = "NONCONFORMS".into();
        col.entries.push(entry);
        assert_eq!(extremum(1e-28, &col), Err(INVALID));
    }

    #[test]
    fn reference_lines_keep_limit_precision_or_carry_a_marker() -> Result<(), &'static str> {
        let exact = ref_line(11.0001, "mm")?;
        assert_eq!(field(&exact, "canonical"), Some(&text("11.0001")));
        assert_eq!(field(&exact, "markers"), Some(&CValue::Arr(vec![])));
        let rounded = ref_line(1.234567890123456, "mm")?;
        assert_eq!(field(&rounded, "markers"), Some(&CValue::Arr(vec![text("report.marker.rounded")])));
        Ok(())
    }

    #[test]
    fn unsupported_or_non_finite_values_fail_only_the_call() {
        for (value, unit) in [(f64::NAN, "mm"), (f64::INFINITY, "1"), (2., "unknown")] {
            assert_eq!(number(value, unit), Err(INVALID));
            assert_eq!(ref_line(value, unit), Err(INVALID));
        }
    }
}
