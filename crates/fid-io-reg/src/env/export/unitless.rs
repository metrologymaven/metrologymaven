//! The unit of the lengths in a file whose format does not say it: STL, PLY, OBJ and tables of points.
//!
//! Other programs take the numbers of such a file as millimetres, so that is what an export without `unit`
//! writes, whatever unit the project is displayed in. The recorded options name the unit. In an entry from
//! before this rule an export without a chosen unit has no `unit`, and its file is in metres: a replay takes
//! the recorded options as they are, and writes metres again.
use crate::prov::LengthUnit;
use crate::report::{Code, ReportBuilder};
use crate::untrusted::UntrustedText;
use fid_canon::CValue;

/// The unit without a choice.
pub const DEFAULT: LengthUnit = LengthUnit::Mm;

/// The schema of the option `unit`.
pub fn schema() -> CValue {
    let text = |s: &str| CValue::Str(s.to_string());
    let units = LengthUnit::ALL.iter().map(|u| text(u.symbol())).collect();
    let said = "The unit of the numbers in the file. The format does not say it, and most programs take millimetres.";
    CValue::Obj(
        [("default", text(DEFAULT.symbol())), ("description", text(said)), ("enum", CValue::Arr(units))]
            .into_iter()
            .chain([("type", text("string"))])
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// The option `unit` of an export: the given one, or [`DEFAULT`].
pub fn chosen(options: &CValue) -> CValue {
    match recorded(options) {
        Some(unit) => unit.clone(),
        None => CValue::Str(DEFAULT.symbol().to_string()),
    }
}

fn recorded(options: &CValue) -> Option<&CValue> {
    if let CValue::Obj(o) = options {
        o.get("unit")
    } else {
        None
    }
}

const fn in_words(unit: LengthUnit) -> &'static str {
    match unit {
        LengthUnit::M => "metres",
        LengthUnit::Cm => "centimetres",
        LengthUnit::Mm => "millimetres",
        LengthUnit::Um => "micrometres",
        LengthUnit::Nm => "nanometres",
        LengthUnit::In => "inches",
        LengthUnit::Ft => "feet",
        LengthUnit::Thou => "thousandths of an inch",
    }
}

/// Says in the report which unit was written. `options` are the effective ones. Those of an entry from
/// before the rule above may have no unit: then the report is the one of that time.
pub fn say(options: &CValue, report: &mut ReportBuilder) {
    match recorded(options) {
        Some(CValue::Str(symbol)) => {
            if let Some(unit) = LengthUnit::ALL.into_iter().find(|u| u.symbol() == symbol) {
                report.note(&format!("written in {}; the format does not say its unit", in_words(unit)));
            }
        }
        Some(_) => {}
        None => {
            if let Ok(code) = Code::new("unit_assumed") {
                report.warn(
                    &code,
                    None,
                    &UntrustedText::new("m: the file does not hold its unit, and none was chosen"),
                );
            }
        }
    }
}
