//! The form of `view.set_colormap@1` as a person fills it in: how far the scale reaches to both sides of zero,
//! and in how many colours (REQ-VIZ.SHELL.DOCK.WINDOW-027). The command takes a whole specification, which no
//! person writes.
use fid_canon::CValue;
use fid_compose::MappedField;
use fid_geo_frame::units::LengthUnit;
use fid_overlay::cmap::usual::{symmetric, LARGEST_M, STEPS};
use std::collections::BTreeMap;

pub(crate) const COMMAND: &str = "view.set_colormap";

fn text(t: &str) -> CValue {
    CValue::Str(t.into())
}
fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// The parameters that the form has.
pub(crate) fn schema() -> CValue {
    let steps = STEPS.iter().map(|n| CValue::Num(*n as f64)).collect();
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", CValue::Arr(vec![text("field"), text("limit"), text("steps")])),
        (
            "properties",
            obj([
                ("field", obj([("type", text("string"))])),
                (
                    "limit",
                    obj([
                        ("type", text("number")),
                        ("x-quantity", text("length")),
                        ("x-unit", text("m")),
                        ("exclusiveMinimum", CValue::Num(0.)),
                        ("maximum", CValue::Num(LARGEST_M)),
                    ]),
                ),
                ("steps", obj([("type", text("integer")), ("enum", CValue::Arr(steps))])),
            ]),
        ),
    ])
}

/// A length of a form in metres: a number with its unit.
fn metres(v: &CValue) -> Option<f64> {
    let CValue::Obj(o) = v else { return None };
    let (Some(CValue::Str(value)), Some(CValue::Str(unit))) = (o.get("value"), o.get("unit")) else { return None };
    let factor = match unit.as_str() {
        "m" => 1.,
        "cm" => 1e-2,
        "mm" => 1e-3,
        "um" | "µm" => 1e-6,
        "nm" => 1e-9,
        "in" => 0.0254,
        "thou" => 0.0254e-3,
        "ft" => 0.3048,
        _ => return None,
    };
    Some(value.parse::<f64>().ok()? * factor)
}

/// What the form holds as the parameters of the command. None when no scale is like that.
pub(crate) fn parameters(form: &CValue) -> Option<CValue> {
    let CValue::Obj(o) = form else { return None };
    let (Some(field), Some(limit), Some(CValue::Num(steps))) = (o.get("field"), o.get("limit"), o.get("steps")) else {
        return None;
    };
    // The key then has the unit that the limit was written in, where the formatter knows it.
    let unit = match limit {
        CValue::Obj(o) if [text("in"), text("thou")].iter().any(|u| o.get("unit") == Some(u)) => LengthUnit::In,
        CValue::Obj(o) if o.get("unit") == Some(&text("m")) => LengthUnit::M,
        CValue::Obj(o) if [text("um"), text("µm")].iter().any(|u| o.get("unit") == Some(u)) => LengthUnit::Um,
        _ => LengthUnit::Mm,
    };
    let scale = symmetric(metres(limit)?, *steps as usize, unit)?;
    Some(obj([("field", field.clone()), ("spec", scale.to_value())]))
}

/// The scale of a field that is on show, as the entries of the form. One that was made elsewhere can reach
/// further to one side; the form then begins with the larger one.
pub(crate) fn entries(field: &MappedField) -> BTreeMap<String, CValue> {
    let edges = &field.spec.input().edges_m;
    let ends = [edges.first(), edges.last()].into_iter().flatten().filter_map(|e| e.parse::<f64>().ok());
    let limit = ends.map(f64::abs).fold(0., f64::max);
    let steps = edges.len() + 1;
    let mut out = BTreeMap::from([("field".to_string(), CValue::Str(field.field.to_string()))]);
    if limit > 0. {
        out.insert("limit".into(), CValue::Num(limit));
    }
    if STEPS.contains(&steps) {
        out.insert("steps".into(), CValue::Num(steps as f64));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn two_entries_make_a_whole_specification() {
        let form = |limit: &str, steps| {
            let limit = obj([("value", text(limit)), ("unit", text("mm"))]);
            obj([("field", text("f")), ("limit", limit), ("steps", CValue::Num(steps))])
        };
        let CValue::Obj(made) = parameters(&form("0.3", 5.)).unwrap() else { panic!() };
        let CValue::Obj(spec) = &made["spec"] else { panic!() };
        let edges = ["-0.0003", "-0.00015", "0.00015", "0.0003"].map(text).to_vec();
        assert_eq!(spec["edges_m"], CValue::Arr(edges));
        for (unit, shown) in [("in", "in"), ("thou", "in"), ("m", "m"), ("cm", "mm"), ("nm", "mm")] {
            let limit = obj([("value", text("400")), ("unit", text(unit))]);
            let form = obj([("field", text("f")), ("limit", limit), ("steps", CValue::Num(5.))]);
            let Some(CValue::Obj(made)) = parameters(&form) else { panic!("{unit}") };
            let CValue::Obj(spec) = &made["spec"] else { panic!() };
            assert_eq!(spec["display_unit"], text(shown));
        }
        assert!(parameters(&form("0", 5.)).is_none() && parameters(&form("1", 6.)).is_none());
    }
}
