//! What a characteristic asks for, as the checks read it.
//!
//! A tolerance frame can say more than the checks evaluate: a projected zone, a tolerance per
//! unit, a tangent plane. A number that leaves such a thing out looks like the answer and is not,
//! so [`unread`] names the first of them and the check is refused.

use crate::chars::dprof::CharId;
use crate::chars::model::enums::{MaterialModifier, PrecedenceRank, ReferencedComponent};
use crate::chars::model::fcf::{DatumPrecedence, DatumTarget, ZoneShape};
use crate::chars::model::{Characteristic, CompositeSegment, Wire};
use crate::decide::{limits, DecideError};
use fid_canon::CValue;
use fid_gps::zone::matl::{FeatureKind, MaterialCondition};

/// What a definition may say without changing a value: names, and how the part is held.
const DEFINITION: [&str; 5] = ["description", "designator", "free_state", "independency", "name"];
/// What every segment may say.
const SEGMENT: [&str; 2] = ["tolerance", "tolerance_dual"];
/// What the segment of an orientation or a position tolerance may say besides.
const LOCATED: [&str; 4] = ["datums", "material", "size_characteristic", "zone_shape"];
/// What a datum reference may say.
const DATUM: [&str; 3] = ["component", "label", "material"];

/// The first member of `v` that is not in `known` and says something (`false` says nothing).
fn other(v: &CValue, known: &[&[&str]]) -> Option<String> {
    let CValue::Obj(o) = v else { return None };
    let says = |v: &CValue| match v {
        CValue::Bool(false) | CValue::Null => false,
        CValue::Arr(a) => !a.is_empty(),
        _ => true,
    };
    o.iter().find(|(k, v)| says(v) && !known.iter().any(|l| l.contains(&k.as_str()))).map(|(k, _)| k.clone())
}

fn plain(material: Option<MaterialModifier>) -> bool {
    matches!(material, None | Some(MaterialModifier::None | MaterialModifier::Regardless))
}

/// The first requirement of `char` that no check evaluates, or `None`. `located` is whether the
/// check is one of orientation or position, which reads the datums, the zone and the material
/// condition.
pub fn unread(char: &Characteristic, located: bool) -> Option<String> {
    let parts = char.parts();
    if let Some(k) = other(&parts.definition.to_value(), &[&DEFINITION]) {
        return Some(k);
    }
    if let Some(d) = &parts.dimension {
        if d.controlled_radius == Some(true) {
            return Some("controlled_radius".to_owned());
        }
        if let Some(k) = d.modifiers.as_ref().and_then(|m| other(&m.to_value(), &[])) {
            return Some(k);
        }
    }
    let segments = parts.fcf.as_ref().map(|f| f.parts().segments.as_slice()).unwrap_or_default();
    if segments.len() > 1 {
        return Some("composite_tolerance".to_owned());
    }
    if located && !parts.simultaneous_groups.is_empty() {
        return Some("simultaneous_groups".to_owned());
    }
    let segment = segments.first()?;
    let located: &[&str] = if located { &LOCATED } else { &[] };
    // The straightness of the lines of a surface has a zone between two lines and no other shape.
    let lines = matches!(segment.zone_shape, Some(ZoneShape::NonDiametrical(_)));
    let material = plain(segment.material).then_some("material");
    let shape = lines.then_some("zone_shape");
    if let Some(k) = other(&segment.to_value(), &[&SEGMENT, located, material.as_slice(), shape.as_slice()]) {
        return Some(k);
    }
    let detail = match &segment.zone_shape {
        Some(ZoneShape::Diametrical(d) | ZoneShape::Planar(d) | ZoneShape::NonDiametrical(d)) => d.to_value(),
        _ => CValue::Null,
    };
    if let Some(k) = other(&detail, &[&["dimensionality"]]) {
        return Some(format!("zone_shape.{k}"));
    }
    segment.datums.iter().find_map(|d| match &d.datum {
        DatumTarget::Datum(u) if u.component == ReferencedComponent::Nominal => Some("datum.component".to_owned()),
        DatumTarget::Datum(u) => other(&u.to_value(), &[&DATUM]).map(|k| format!("datum.{k}")),
        _ => Some("datum".to_owned()),
    })
}

/// The characteristic that limits the size of the feature of `char`.
pub fn size_characteristic(char: &Characteristic) -> Option<CharId> {
    CharId::parse(char.parts().fcf.as_ref()?.parts().segments.first()?.size_characteristic.as_ref()?.as_str())
}

/// The labels of the datums that `char` names, as they are written there.
pub fn datum_labels(char: &Characteristic) -> Vec<String> {
    let segments = char.parts().fcf.as_ref().map(|f| f.parts().segments.as_slice()).unwrap_or_default();
    let label = |d: &DatumTarget| if let DatumTarget::Datum(u) = d { Some(u.label.as_str().to_owned()) } else { None };
    segments.iter().flat_map(|s| s.datums.iter().filter_map(|d| label(&d.datum))).collect()
}

/// What `char` says but for its limits: two characteristics that differ in nothing else have the
/// same values.
pub fn without_limits(char: &Characteristic) -> CValue {
    let mut v = char.to_value();
    if let CValue::Obj(o) = &mut v {
        if let Some(CValue::Obj(dimension)) = o.get_mut("dimension") {
            dimension.remove("limits");
        }
        if let Some(CValue::Obj(fcf)) = o.get_mut("fcf") {
            if let Some(CValue::Arr(segments)) = fcf.get_mut("segments") {
                for s in segments {
                    if let CValue::Obj(s) = s {
                        s.remove("tolerance");
                        s.remove("tolerance_dual");
                    }
                }
            }
        }
    }
    v
}

/// The shape of the zone of an orientation or position tolerance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// Between two planes.
    Planar,
    /// A cylinder.
    Diametrical,
    /// A sphere.
    Spherical,
}

/// A tolerance with datums.
#[derive(Debug, Clone, PartialEq)]
pub struct Located {
    /// The tolerance on the drawing, in metres.
    pub stated: f64,
    /// The shape of its zone.
    pub zone: Zone,
    /// The material condition, if it has one.
    pub material: Option<MaterialCondition>,
    /// The characteristic that limits the size of the feature.
    pub size: Option<String>,
    /// The datum references in their order of precedence, as `A`, `A(M)` or `A(L)`.
    pub datums: Vec<String>,
}

/// Reads the tolerance frame of `char`, or says what in it cannot be read.
pub fn located(char: &Characteristic) -> Result<Located, String> {
    if let Some(what) = unread(char, true) {
        return Err(what);
    }
    let segment: &CompositeSegment = char
        .parts()
        .fcf
        .as_ref()
        .and_then(|f| f.parts().segments.first())
        .ok_or_else(|| "a characteristic without a tolerance frame".to_owned())?;
    let stated = limits(char).ok().and_then(|t| t.usl).and_then(|t| t.to_f64().ok());
    let zone = match &segment.zone_shape {
        Some(ZoneShape::Planar(_)) => Zone::Planar,
        Some(ZoneShape::Diametrical(_)) => Zone::Diametrical,
        Some(ZoneShape::Spherical(_)) => Zone::Spherical,
        Some(ZoneShape::NonDiametrical(_)) | None => return Err("zone_shape".to_owned()),
    };
    let material = match segment.material {
        Some(MaterialModifier::Maximum) => Some(MaterialCondition::Mmc),
        Some(MaterialModifier::Least) => Some(MaterialCondition::Lmc),
        m if plain(m) => None,
        _ => return Err("material".to_owned()),
    };
    let mut datums = Vec::with_capacity(segment.datums.len());
    for d in &segment.datums {
        let rank = match &d.precedence {
            DatumPrecedence::Known(PrecedenceRank::Primary) => 0,
            DatumPrecedence::Known(PrecedenceRank::Secondary) => 1,
            DatumPrecedence::Known(PrecedenceRank::Tertiary) => 2,
            _ => return Err("datum.precedence".to_owned()),
        };
        let DatumTarget::Datum(u) = &d.datum else { return Err("datum".to_owned()) };
        let boundary = match u.material {
            MaterialModifier::None | MaterialModifier::Regardless => "",
            MaterialModifier::Maximum => "(M)",
            MaterialModifier::Least => "(L)",
            MaterialModifier::MaximumRpr | MaterialModifier::LeastRpr => return Err("datum.material".to_owned()),
        };
        datums.push((rank, format!("{}{boundary}", u.label.as_str())));
    }
    datums.sort();
    if datums.iter().enumerate().any(|(i, (rank, _))| *rank != i) {
        return Err("datum.precedence".to_owned());
    }
    Ok(Located {
        stated: stated.ok_or_else(|| "tolerance".to_owned())?,
        zone,
        material,
        size: segment.size_characteristic.as_ref().map(|r| r.as_str().to_owned()),
        datums: datums.into_iter().map(|(_, d)| d).collect(),
    })
}

/// The sizes at maximum and at least material of a feature of size, in metres, from the limits of
/// its size characteristic.
pub fn material_sizes(size: &Characteristic, side: FeatureKind) -> Result<(f64, f64), DecideError> {
    let t = limits(size)?;
    let none = DecideError::NoLimits { reason: "a material condition needs both limits of size" };
    let (Some(low), Some(high), "si:m") = (&t.lsl, &t.usl, t.unit.as_str()) else { return Err(none) };
    let (Ok(low), Ok(high)) = (low.to_f64(), high.to_f64()) else { return Err(none) };
    Ok(match side {
        FeatureKind::Internal => (low, high),
        FeatureKind::External => (high, low),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn char(json: &str) -> Characteristic {
        Characteristic::from_value(&fid_canon::parse(json.as_bytes()).unwrap()).unwrap()
    }

    const POSITION: &str = r#"{"definition":{},"fcf":{"segments":[{"datums":[
        {"datum":{"datum":{"component":"ACTUAL","label":"B","material":"NONE"}},"precedence":{"known":"SECONDARY"}},
        {"datum":{"datum":{"component":"ACTUAL","label":"A","material":"MAXIMUM"}},"precedence":{"known":"PRIMARY"}}],
        "material":"MAXIMUM","size_characteristic":"c2","tolerance":{"text":"0.10","unit":"mm"},
        "zone_shape":{"diametrical":{}}}],"symbol":"Position"},"id":"c1","kind":{"qif":"Position"}}"#;

    #[test]
    fn a_frame_is_read_in_its_order_of_precedence() {
        let t = located(&char(POSITION)).unwrap();
        assert_eq!((t.stated, t.zone, t.material), (1e-4, Zone::Diametrical, Some(MaterialCondition::Mmc)));
        assert_eq!((t.datums, t.size.as_deref()), (vec!["A(M)".to_owned(), "B".to_owned()], Some("c2")));
        let twice = POSITION.replace("SECONDARY", "PRIMARY");
        assert_eq!(located(&char(&twice)), Err("datum.precedence".to_owned()));
    }

    /// Other limits leave a value as it is, and another definition of the size does not.
    #[test]
    fn only_the_limits_do_not_matter_to_a_value() {
        let bore = r#"{"definition":{},"dimension":{"limits":{"linear":{"as_limits":false,
            "max":{"text":"0.10","unit":"mm"}}}},"id":"c32","kind":{"qif":"Diameter"}}"#;
        let same =
            |to: &str, from: &str| without_limits(&char(&bore.replacen(from, to, 1))) == without_limits(&char(bore));
        assert!(same("0.20", "0.10"));
        assert!(!same(r#""dimension":{"modifiers":{"significance":"SN"},"#, r#""dimension":{"#));
        assert!(!same(r#""kind":{"qif":"SphericalDiameter"}"#, r#""kind":{"qif":"Diameter"}"#));
    }

    /// Whatever would change the value and is not evaluated is named, not left out.
    #[test]
    fn what_is_not_evaluated_is_named() {
        for (from, to, what) in [
            (
                r#""material":"MAXIMUM","size"#,
                r#""material":"MAXIMUM","projected_zone":{"text":"5","unit":"mm"},"size"#,
                "projected_zone",
            ),
            (r#""definition":{}"#, r#""definition":{"common_zone":true}"#, "common_zone"),
            (r#"{"diametrical":{}}"#, r#"{"diametrical":{"elongated":true}}"#, "zone_shape.elongated"),
            (r#""label":"A""#, r#""label":"A","translation":true"#, "datum.translation"),
        ] {
            assert_eq!(unread(&char(&POSITION.replacen(from, to, 1)), true).as_deref(), Some(what));
        }
        let quiet = POSITION.replace(r#""definition":{}"#, r#""definition":{"common_zone":false,"name":"hole"}"#);
        assert_eq!(unread(&char(&quiet), true), None);
        // A check of form does not look at a material condition.
        let flat = r#"{"definition":{},"fcf":{"segments":[{"material":"NONE","tolerance":{"text":"0.1","unit":"mm"}}],
            "symbol":"Flatness"},"id":"c1","kind":{"qif":"Flatness"}}"#;
        assert_eq!(unread(&char(flat), false), None);
        assert_eq!(unread(&char(&flat.replace("NONE", "MAXIMUM")), false).as_deref(), Some("material"));
    }
}
