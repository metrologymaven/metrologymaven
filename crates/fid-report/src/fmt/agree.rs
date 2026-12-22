//! Whether the number printed on a chart is the one that is drawn. Only a comparison: the text stays
//! the formatter's, and no value of a series is changed.

use super::ValueText;
use fid_chart_series::{Axis, AxisKind, Point, RefLine, Unit as AxisUnit};
use fid_num::fmt::Unit;

/// How many `label` units one `axis` unit is. `None` if they are not of one quantity.
fn label_units_per_axis_unit(axis: Option<AxisUnit>, label: Unit) -> Option<f64> {
    let half_turn = |units: Option<u32>| units.map_or(core::f64::consts::PI, f64::from);
    match (axis, label) {
        (None, Unit::One) => Some(1.0),
        (Some(AxisUnit::Length(axis)), _) => {
            // Exact ratios to the metre.
            let (n, d) = match label {
                Unit::M => (1u32, 1u32),
                Unit::Mm => (1, 1_000),
                Unit::Um => (1, 1_000_000),
                Unit::In => (127, 5_000),
                _ => return None,
            };
            let (an, ad) = axis.ratio();
            Some((f64::from(an) * f64::from(d)) / (f64::from(ad) * f64::from(n)))
        }
        (Some(AxisUnit::Angle(axis)), Unit::Rad) => Some(half_turn(None) / half_turn(axis.per_half_turn())),
        (Some(AxisUnit::Angle(axis)), Unit::Deg) => Some(180.0 / half_turn(axis.per_half_turn())),
        _ => None,
    }
}

/// Whether `text` shows the drawn ordinate of `point`.
pub(crate) fn shows_point(text: &ValueText, point: &Point, axis: &Axis) -> bool {
    let unit = match axis.kind {
        AxisKind::Quantity { unit, .. } => Some(unit),
        AxisKind::Ordinal => None,
    };
    shows_number(text, point.y, unit)
}

/// Whether `text` shows the value that `line` is drawn at.
pub(crate) fn shows_line(text: &ValueText, line: &RefLine) -> bool {
    shows_number(text, line.value, Some(line.unit))
}

/// Whether `text` shows `value`, to the last place that it prints. A text that is not one decimal
/// number (degrees, minutes and seconds) cannot be compared and is refused.
fn shows_number(text: &ValueText, value: f64, axis: Option<AxisUnit>) -> bool {
    let canonical = text.text().canonical;
    let digits = canonical.strip_prefix(['+', '-']).unwrap_or(canonical);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return false;
    }
    let (Some(factor), Ok(printed)) = (label_units_per_axis_unit(axis, text.unit()), canonical.parse::<f64>()) else {
        return false;
    };
    let places = digits.split_once('.').map_or(0, |(_, f)| f.len());
    let Ok(half) = format!("5e-{}", places + 1).parse::<f64>() else { return false };
    let drawn = value * factor;
    // The conversion and the binary forms of both numbers cost a few units of the last bit.
    (drawn - printed).abs() <= half + 8.0 * f64::EPSILON * drawn.abs()
}
