//! From a callout to the characteristic that `report.add_char_balloon@1` takes.
//!
//! Only a callout that was read completely, and whose whole meaning the characteristic model can
//! hold, becomes a ready characteristic. For any other a [`Remark`] says why, and a person has to
//! write it.

use super::model::Remark;
use crate::balloon::auto_parse::{
    Confidence, Datum, Dimension, Form, Frame, Modifier, ParsedCallout, Reason, Requirement, Toleranced, Unit,
    UnitSource,
};
use crate::doc::model::obj;
use fid_canon::CValue;
use fid_gdt::chars::model::charac::{AngleLimits, LengthLimits, LimitsAndFits, Target};
use fid_gdt::chars::model::enums::{FitZone, MaterialModifier, PrecedenceRank};
use fid_gdt::chars::model::fcf::{
    segment_rule, CompoundDatum, CompoundMember, DatumPrecedence, DatumTarget, DatumUse, SphericalZone, ZoneDetail,
    ZoneShape,
};
use fid_gdt::chars::model::{
    CharacteristicInput, CharacteristicKind, CompositeSegment, DatumReference, Definition, DimensionSpec, Family,
    FcfParts, FeatureControlFrame, Nominal, QifKind, Text, ToleranceLimits, Wire,
};
use fid_gdt::dmt_flow::roster::Dialect;

/// The ready characteristic, or why there is none; and what else a person should know.
pub(super) fn characteristic(
    callout: &ParsedCallout,
    dialect: Option<Dialect>,
) -> (Option<CharacteristicInput>, Vec<Remark>) {
    let mut remarks = Vec::new();
    if callout.count > 1 {
        remarks.push(Remark::SeveralFeatures);
    }
    if matches!(callout.unit, Some((_, UnitSource::Sheet))) {
        remarks.push(Remark::UnitFromSheet);
    }
    let unit = callout.unit.map(|u| u.0);
    let made = match (&callout.requirement, unit) {
        (Requirement::Other(_), _) => Err(Remark::KindNotSupported),
        _ if callout.confidence == Confidence::Low => Err(Remark::Unclear),
        _ if callout.reasons.contains(&Reason::InchStyle) => Err(Remark::UnitDoubtful),
        (Requirement::Dimension(d), Some(unit)) => dimension(d, unit),
        (Requirement::Frame(f), Some(unit)) => frame(f, unit, dialect),
        (_, None) => Err(Remark::Unclear),
    };
    if matches!(&callout.requirement, Requirement::Dimension(d) if d.form == Form::Linear) && made.is_ok() {
        remarks.push(Remark::KindAssumed);
    }
    let input = made.map_err(|why| remarks.push(why)).ok();
    (input, remarks)
}

/// A length or an angle of the model: `text` is already in its form, or it is refused.
fn quantity<Q: Wire>(text: &str, unit: Unit) -> Result<Q, Remark> {
    let s = |t: &str| CValue::Str(t.to_string());
    Q::from_value(&obj([("text", s(text)), ("unit", s(unit.as_str()))])).map_err(|_| Remark::NotCarried)
}

fn optional<Q: Wire>(text: &Option<String>, unit: Unit) -> Result<Option<Q>, Remark> {
    text.as_deref().map(|t| quantity(t, unit)).transpose()
}

fn input(kind: QifKind) -> CharacteristicInput {
    CharacteristicInput {
        kind: CharacteristicKind::Qif(kind),
        definition: Definition::default(),
        what_to_measure: None,
        fcf: None,
        dimension: None,
        nominal: None,
        item: None,
        measurement: None,
        simultaneous_groups: Vec::new(),
        ext_attrs: Vec::new(),
    }
}

fn dimension(d: &Dimension, unit: Unit) -> Result<CharacteristicInput, Remark> {
    let kind = match d.form {
        // A drawing does not say whether a length is a width, a height or a distance.
        Form::Linear => QifKind::Length,
        Form::Diameter => QifKind::Diameter,
        Form::SphericalDiameter => QifKind::SphericalDiameter,
        Form::Radius | Form::ControlledRadius => QifKind::Radius,
        Form::SphericalRadius => QifKind::SphericalRadius,
        Form::Square => QifKind::Square,
        Form::Angle => QifKind::Angle,
        Form::Depth => QifKind::Depth,
        Form::Chamfer => return Err(Remark::KindNotSupported),
    };
    let angular = kind.family() == Family::Angular;
    let limits = match d.toleranced {
        Toleranced::None => return Err(Remark::MissingLimits),
        Toleranced::Basic | Toleranced::Reference => return Err(Remark::NotMeasured),
        Toleranced::Fit => fit(kind, d.fit.as_deref().unwrap_or_default())?,
        Toleranced::Deviations | Toleranced::Limits => {
            let as_limits = d.toleranced == Toleranced::Limits;
            if angular {
                let (max, min) = (optional(&d.upper, unit)?, optional(&d.lower, unit)?);
                ToleranceLimits::Angular(AngleLimits { max, min, as_limits })
            } else {
                let (max, min) = (optional(&d.upper, unit)?, optional(&d.lower, unit)?);
                ToleranceLimits::Linear(LengthLimits { max, max_dual: None, min, min_dual: None, as_limits })
            }
        }
    };
    let target = match &d.nominal {
        None => None,
        Some(t) if angular => Some(Target::Angle(quantity(t, unit)?)),
        Some(t) => Some(Target::Length(quantity(t, unit)?)),
    };
    let controlled_radius = (d.form == Form::ControlledRadius).then_some(true);
    Ok(CharacteristicInput {
        dimension: Some(DimensionSpec { dimension_type: None, modifiers: None, controlled_radius, limits }),
        nominal: target.map(|target| Nominal { target: Some(target), ..Nominal::default() }),
        ..input(kind)
    })
}

/// A fit of one part, for example `H7`. `H7/g6` is about two parts.
fn fit(kind: QifKind, text: &str) -> Result<ToleranceLimits, Remark> {
    let digits = text.find(|c: char| c.is_ascii_digit()).unwrap_or(text.len());
    let (form, grade) = text.split_at(digits);
    let letters = |upper: bool| form.chars().all(|c| c.is_ascii_alphabetic() && c.is_ascii_uppercase() == upper);
    let zone = match (letters(true), letters(false)) {
        (true, false) => FitZone::Hole,
        (false, true) => FitZone::Shaft,
        _ => return Err(Remark::NotCarried),
    };
    if kind != QifKind::Diameter || grade.is_empty() || !grade.chars().all(|c| c.is_ascii_digit()) {
        return Err(Remark::NotCarried);
    }
    let text = |t: &str| Text::parse(t).map_err(|_| Remark::NotCarried);
    Ok(ToleranceLimits::Fit(LimitsAndFits { zone, form: text(form)?, grade: text(grade)? }))
}

fn frame(f: &Frame, unit: Unit, dialect: Option<Dialect>) -> Result<CharacteristicInput, Remark> {
    let symbol = match (f.symbol, dialect) {
        (QifKind::Concentricity, None) => return Err(Remark::DialectNeeded),
        // The same symbol is called and evaluated differently.
        (QifKind::Concentricity, Some(Dialect::Iso)) => QifKind::Coaxiality,
        (symbol, _) => symbol,
    };
    let rule = segment_rule(symbol, false).ok_or(Remark::NotCarried)?;
    let can = |shape: &str| rule.zones.iter().any(|(s, _)| *s == shape);
    let zone_shape = match f.zone {
        Some(Form::Diameter) => Some(ZoneShape::Diametrical(ZoneDetail::default())),
        Some(Form::SphericalDiameter) => Some(ZoneShape::Spherical(SphericalZone::default())),
        Some(_) => return Err(Remark::NotCarried),
        None if can("planar") => Some(ZoneShape::Planar(ZoneDetail::default())),
        None if can("non_diametrical") => Some(ZoneShape::NonDiametrical(ZoneDetail::default())),
        None => None,
    };
    let (mut material, mut definition, mut tangent_plane) = (Vec::new(), Definition::default(), None);
    for m in &f.modifiers {
        match m {
            Modifier::FreeState => definition.free_state = Some(true),
            Modifier::TangentPlane => tangent_plane = Some(true),
            Modifier::Maximum | Modifier::Least | Modifier::Regardless | Modifier::Reciprocity => material.push(*m),
            // Both need a value or a size that the parser does not give.
            Modifier::Projected | Modifier::Unequal | Modifier::Envelope => return Err(Remark::NotCarried),
        }
    }
    let material = match material_of(&material)? {
        // Nothing written stays nothing, also where a standard gives it a meaning.
        MaterialModifier::None if !rule.must.contains(&"material") => None,
        m => Some(m),
    };
    const RANKS: [PrecedenceRank; 5] = [
        PrecedenceRank::Primary,
        PrecedenceRank::Secondary,
        PrecedenceRank::Tertiary,
        PrecedenceRank::Quaternary,
        PrecedenceRank::Quinary,
    ];
    if f.datums.len() > RANKS.len() {
        return Err(Remark::NotCarried);
    }
    let datums = f
        .datums
        .iter()
        .zip(RANKS)
        .map(|(d, rank)| Ok(DatumReference { precedence: DatumPrecedence::Known(rank), datum: datum(d)? }));
    let segment = CompositeSegment {
        tolerance: Some(quantity(f.tolerance.as_deref().ok_or(Remark::Unclear)?, unit)?),
        zone_shape,
        material,
        tangent_plane,
        datums: datums.collect::<Result<_, _>>()?,
        ..CompositeSegment::default()
    };
    // What this kind of tolerance cannot have, for example a diameter for flatness, is refused here.
    let fcf = FeatureControlFrame::new(FcfParts { symbol, segments: vec![segment] }).map_err(|_| Remark::NotCarried)?;
    Ok(CharacteristicInput { definition, fcf: Some(fcf), ..input(symbol) })
}

fn material_of(modifiers: &[Modifier]) -> Result<MaterialModifier, Remark> {
    Ok(match modifiers {
        [] => MaterialModifier::None,
        [Modifier::Maximum] => MaterialModifier::Maximum,
        [Modifier::Least] => MaterialModifier::Least,
        [Modifier::Regardless] => MaterialModifier::Regardless,
        [Modifier::Maximum, Modifier::Reciprocity] => MaterialModifier::MaximumRpr,
        [Modifier::Least, Modifier::Reciprocity] => MaterialModifier::LeastRpr,
        _ => return Err(Remark::NotCarried),
    })
}

fn datum(d: &Datum) -> Result<DatumTarget, Remark> {
    let s = |t: &str| CValue::Str(t.to_string());
    let used = |label: &str, material: MaterialModifier| {
        let v = obj([("component", s("ACTUAL")), ("label", s(label)), ("material", material.to_value())]);
        DatumUse::from_value(&v).map_err(|_| Remark::NotCarried)
    };
    let labels: Vec<&str> = d.label.split('-').collect();
    if let [label] = labels.as_slice() {
        return Ok(DatumTarget::Datum(used(label, material_of(&d.modifiers)?)?));
    }
    if !d.modifiers.is_empty() {
        return Err(Remark::NotCarried);
    }
    let members = labels.iter().map(|l| Ok(CompoundMember::Datum(used(l, MaterialModifier::None)?)));
    Ok(DatumTarget::Compound(CompoundDatum { members: members.collect::<Result<_, _>>()?, reduced: None }))
}
