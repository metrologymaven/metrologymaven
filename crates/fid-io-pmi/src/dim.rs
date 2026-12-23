//! Dimensions of a [`PmiGraph`] as characteristics (spec node `IO.CAD.PMI.DIM`).
//!
//! [`map_dimensions`] puts every dimension into exactly one of four lists: a characteristic, a
//! basic value, a dimension without a tolerance, or an unsupported one with the reason. Values
//! keep the digits and the unit of the file. What the file does not say is not supplied: it is
//! named in `asks`. What looks wrong is not corrected: it is named in `doubts`.
//!
//! The tables hold the words that an independent exporter writes [unverified: against the CAx-IF
//! recommended practices], so the mapping is provisional ([`INTERPRETATION`]).

use crate::callouts::{self, lines};
use crate::dat::own;
use crate::names::{ATTRIBUTES, SIZE_AND_DATUM, TOLERANCE_TYPES};
use crate::read::Meter;
use crate::texts::FaceTexts;
use crate::{
    PmiClass, PmiError, PmiGraph, PmiItem, PmiKind, PmiNote, PmiOptions, PmiPlane, PmiValue, ValueUnit, INDEX_COST,
};
use fid_gdt::chars::dprof::CharId;
use fid_gdt::chars::model::charac::{
    AngleLimits, DimensionModifiers, Item, LengthLimits, LimitsAndFits, Nominal, Target, ToleranceLimits,
};
use fid_gdt::chars::model::enums::{DimensionDetermination, FitZone, SectionModifier, SignificantDimension};
use fid_gdt::chars::model::{
    Angle, Characteristic, CharacteristicInput, CharacteristicKind, Definition, DimensionSpec, Family, Length,
    ModelError, QifKind, Text,
};
use fid_gdt::drf::datum::RefId;
use fid_geo_frame::units::{AngleUnit as FrameAngle, AuthoredQuantity, LengthUnit, Unit};
use fid_io_reg::UntrustedText;
use fid_io_step::{AngleUnit, Ident, Param, StepLengthUnit, StepText};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The state of the tables (AGENTS.md rule 13).
pub const INTERPRETATION: &str = "provisional";
/// The state of every result (REQ-IO.CAD.PMI.DIM-008).
pub const STATE: &str = "read_from_file_not_confirmed";
/// Digits of the file digest in an ID.
const ID_DIGITS: usize = 32;
/// Largest power of ten that is written out.
const MAX_SHIFT: i64 = 400;

/// Bytes charged for a face of a dimension: its numbers and its ID in the characteristic.
pub const FACE_COST: u64 = 256;
/// Bytes charged for a dimension.
pub const DIMENSION_COST: u64 = 4096;

/// Bytes charged for an entry beside a dimension, and for each byte of its texts, which can be
/// longer when shown.
pub const REMARK_COST: u64 = 512;
/// See [`REMARK_COST`].
pub const TEXT_COST: u64 = 8;

/// The sizes by their name in the file.
pub const SIZE_KINDS: &[(&str, QifKind)] = &[
    ("curve length", QifKind::CurveLength),
    ("diameter", QifKind::Diameter),
    ("radius", QifKind::Radius),
    ("spherical diameter", QifKind::SphericalDiameter),
    ("spherical radius", QifKind::SphericalRadius),
    ("thickness", QifKind::Thickness),
];

/// The locations by their name in the file.
pub const LOCATION_KINDS: &[(&str, QifKind)] = &[("linear distance", QifKind::DistanceBetween)];

/// What a word beside a dimension means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    /// The dimension is theoretically exact.
    Basic,
    /// The dimension is for information.
    Reference,
    /// A thickness is that of a square.
    Square,
    /// Statistical tolerance.
    Statistical,
    /// Free state.
    FreeState,
    /// Controlled radius.
    ControlledRadius,
    /// Common tolerance.
    CommonTolerance,
    /// Continuous feature.
    ContinuousFeature,
    /// How the size is found.
    Determination(DimensionDetermination),
    /// Which size counts.
    Significant(SignificantDimension),
    /// The cross section.
    Section(SectionModifier),
}

/// The words beside a dimension.
pub const WORDS: &[(&str, Word)] = &[
    ("any cross section", Word::Section(SectionModifier::Acs)),
    ("area diameter calculated size", Word::Determination(DimensionDetermination::Ca)),
    ("auxiliary", Word::Reference),
    ("average rank order size", Word::Significant(SignificantDimension::Sa)),
    ("circumference diameter calculated size", Word::Determination(DimensionDetermination::Cc)),
    ("common tolerance", Word::CommonTolerance),
    ("continuous feature", Word::ContinuousFeature),
    ("controlled radius", Word::ControlledRadius),
    ("free state condition", Word::FreeState),
    ("least squares association criteria", Word::Determination(DimensionDetermination::Gg)),
    ("local size defined by a sphere", Word::Determination(DimensionDetermination::Ls)),
    ("maximum inscribed association criteria", Word::Determination(DimensionDetermination::Gx)),
    ("maximum rank order size", Word::Significant(SignificantDimension::Sx)),
    ("median rank order size", Word::Significant(SignificantDimension::Sm)),
    ("mid range rank order size", Word::Significant(SignificantDimension::Sd)),
    ("minimum circumscribed association criteria", Word::Determination(DimensionDetermination::Gn)),
    ("minimum rank order size", Word::Significant(SignificantDimension::Sn)),
    ("range rank order size", Word::Significant(SignificantDimension::Sr)),
    ("specific fixed cross section", Word::Section(SectionModifier::Scs)),
    ("square", Word::Square),
    ("statistical", Word::Statistical),
    ("theoretical", Word::Basic),
    ("two point size", Word::Determination(DimensionDetermination::Lp)),
    ("volume diameter calculated size", Word::Determination(DimensionDetermination::Cv)),
];

/// A number with the digits and the unit of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthoredValue {
    /// The number without an exponent, and its unit.
    pub quantity: AuthoredQuantity,
    /// The spelling in the file.
    pub lexeme: Box<str>,
}

/// What the model demands and the file does not say (REQ-IO.CAD.PMI.DIM-007).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ask {
    /// Whether a distance or an angle between features is taken along a line, in a plane or in
    /// space. Without it the characteristic has no nominal record.
    AnalysisMode,
    /// Whether a datum is taken from the nominal or from the measured feature.
    ReferencedComponent,
    /// Whether the number of an unequal profile zone is its part outside the material or the shift
    /// of its middle.
    DisplacementMeaning,
}

impl Ask {
    /// The stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            Ask::AnalysisMode => "analysis_mode",
            Ask::ReferencedComponent => "referenced_component",
            Ask::DisplacementMeaning => "displacement_meaning",
        }
    }
}

/// What looks wrong in the file and was kept (REQ-IO.CAD.PMI.DIM-010).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Doubt {
    /// An angle above a half turn in radians, as degrees with that unit give, or above a full turn.
    AngleOverHalfTurn,
    /// A limit is more than half as far from the nominal value as that value is large.
    LargeTolerance,
    /// The limits have another unit than the nominal value.
    UnitsDiffer,
    /// The name of the unit is not known, and it was read by its factor alone.
    UnitByFactor,
    /// The nominal value is not between the limits of size.
    NominalOutsideLimits,
    /// Both limits are one number.
    ZeroWidth,
    /// A size below zero.
    NegativeSize,
    /// A capital letter for a shaft or a small one for a hole.
    FitLetterCase,
    /// The two features have a face in common.
    FeaturesShareAFace,
    /// The faces of the dimension have another size in the model, outside the limits.
    DiffersFromModel,
    /// Some faces of the dimension have another size in the model, and others the one it says.
    FaceOfOtherSize,
    /// A diameter or a radius belongs to a plane face, too.
    PlaneInRoundSize,
    /// A curve length lies on plane faces only.
    CurveLengthOnPlanes,
    /// The file has no value and no limit for the dimension.
    WithoutValue,
    /// An angle in radians with few digits, as degrees with the wrong unit give.
    ShortNumberInRadians,
    /// The two features belong to different products, so nothing was compared with the model.
    FeaturesOfTwoProducts,
    /// Too many planes to compare the value with the model.
    ModelNotCompared,
    /// The text of a callout has another value, limit or sign.
    DiffersFromCallout,
    /// The text of a callout says something that no dimension has.
    CalloutSaysMore,
}

impl Doubt {
    /// The stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            Doubt::AngleOverHalfTurn => "angle_over_half_turn",
            Doubt::LargeTolerance => "large_tolerance",
            Doubt::UnitsDiffer => "units_differ",
            Doubt::UnitByFactor => "unit_by_factor",
            Doubt::NominalOutsideLimits => "nominal_outside_limits",
            Doubt::ZeroWidth => "zero_width",
            Doubt::NegativeSize => "negative_size",
            Doubt::FitLetterCase => "fit_letter_case",
            Doubt::FeaturesShareAFace => "features_share_a_face",
            Doubt::DiffersFromModel => "differs_from_model",
            Doubt::FaceOfOtherSize => "face_of_other_size",
            Doubt::PlaneInRoundSize => "plane_in_round_size",
            Doubt::CurveLengthOnPlanes => "curve_length_on_planes",
            Doubt::WithoutValue => "without_value",
            Doubt::ShortNumberInRadians => "short_number_in_radians",
            Doubt::FeaturesOfTwoProducts => "features_of_two_products",
            Doubt::ModelNotCompared => "model_not_compared",
            Doubt::DiffersFromCallout => "differs_from_callout",
            Doubt::CalloutSaysMore => "callout_says_more",
        }
    }
}

/// Something the file says about a dimension that the model has no member for
/// (REQ-IO.CAD.PMI.DIM-012).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remark {
    /// The entity that says it.
    pub entity: u64,
    /// What it is, for a dimension: `designed`, `direction`, `datum_feature`, `value_format`, `other_geometry`, `modifier`, `angle_selection`, `name`, `description` or `fit_source`; beside a datum or tolerance also `qualifier`, `zone`, `projection_end`, `runout_direction`, `all_around`, `placement` or `relationship`.
    pub what: &'static str,
    /// The words of the file.
    pub text: UntrustedText,
}

/// A dimension that became a characteristic.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedDimension {
    /// The entity number of the dimension.
    pub entity: u64,
    /// The characteristic.
    pub characteristic: Characteristic,
    /// The nominal value, also where the characteristic has no nominal record.
    pub value: Option<AuthoredValue>,
    /// The faces and edges by entity number.
    pub faces: Vec<u64>,
    /// The faces of the first and of the second feature of a dimension between two.
    pub sides: Option<[Vec<u64>; 2]>,
    /// What the model has no member for.
    pub remarks: Vec<Remark>,
    /// What has to be asked for.
    pub asks: Vec<Ask>,
    /// What looks wrong.
    pub doubts: Vec<Doubt>,
}

/// A dimension without a characteristic: theoretically exact, or without a tolerance.
#[derive(Debug, Clone, PartialEq)]
pub struct PlainDimension {
    /// The entity number of the dimension.
    pub entity: u64,
    /// The kind it would have.
    pub kind: QifKind,
    /// The value.
    pub value: Option<AuthoredValue>,
    /// The faces and edges by entity number.
    pub faces: Vec<u64>,
    /// The faces of the first and of the second feature of a dimension between two.
    pub sides: Option<[Vec<u64>; 2]>,
    /// What the model has no member for, and every modifier.
    pub remarks: Vec<Remark>,
    /// The file marks it as for information only.
    pub reference: bool,
    /// What looks wrong.
    pub doubts: Vec<Doubt>,
}

/// A dimension that could not be taken over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedDimension {
    /// The entity number of the dimension.
    pub entity: u64,
    /// The entity that is the reason; the dimension itself if no other is.
    pub because: u64,
    /// The stable reason.
    pub cause: &'static str,
    /// The word or type of the file that has no row in the tables.
    pub name: Option<UntrustedText>,
}

/// Something that should belong to a dimension and does not (REQ-IO.CAD.PMI.DIM-016). A dimension
/// that lost it this way looks like one without a tolerance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusedValue {
    /// The entity number.
    pub entity: u64,
    /// What it is: the name of a [`PmiKind`] or of a [`LooseKind`].
    pub kind: &'static str,
    /// The entity that is the reason; the item itself if no other is.
    pub because: u64,
    /// The stable reason: `reference_undefined`, `type_not_supported`, `no_dimension`, `not_named`,
    /// or `value_not_used` for a qualification of something that is no value of an item.
    pub cause: &'static str,
    /// Its numbers as the file spells them, with their units.
    pub values: Vec<(Box<str>, ValueUnit)>,
    /// The code of a fit.
    pub fit: Option<UntrustedText>,
    /// The names and qualifiers of what the reader lists as loose, such as `maximum`.
    pub texts: Vec<UntrustedText>,
}

/// Every dimension of a graph, each in one list, each list by entity number.
#[derive(Debug, Clone, PartialEq)]
pub struct DimMapOut {
    /// SHA-256 of the file that all of it was read from.
    pub file: Digest,
    /// [`STATE`]: nobody has confirmed any of it.
    pub state: &'static str,
    /// [`INTERPRETATION`] of the tables.
    pub interpretation: &'static str,
    /// Toleranced dimensions.
    pub characteristics: Vec<MappedDimension>,
    /// Theoretically exact dimensions.
    pub basics: Vec<PlainDimension>,
    /// Dimensions for which the file has no tolerance and no mark as exact.
    pub untoleranced: Vec<PlainDimension>,
    /// Dimensions that could not be taken over.
    pub unsupported: Vec<UnsupportedDimension>,
    /// Tolerances, limits, fits and values that belong to no dimension of the file.
    pub unused: Vec<UnusedValue>,
    /// The callouts that say the same as these dimensions, by the entity number of the property.
    pub callouts: Vec<u64>,
}

pub(crate) struct Refused {
    pub(crate) because: u64,
    pub(crate) cause: &'static str,
    pub(crate) name: Option<UntrustedText>,
}

pub(crate) fn refuse<T>(because: u64, cause: &'static str) -> Result<T, Refused> {
    Err(Refused { because, cause, name: None })
}

pub(crate) fn unknown<T>(because: u64, cause: &'static str, name: UntrustedText) -> Result<T, Refused> {
    Err(Refused { because, cause, name: Some(name) })
}

/// The ID of an entity of the file with this digest: `step.<digits of the digest>.<entity>`.
pub fn entity_id(file: &Digest, entity: u64) -> String {
    let digits = file.hex();
    format!("step.{}.{entity}", digits.get(..ID_DIGITS).unwrap_or(digits))
}

/// Writes a STEP number without exponent and without a bare point, by moving digits only.
/// `None` if it is no number or its power of ten is above 400.
pub fn plain_number(lexeme: &str) -> Option<String> {
    let (sign, rest) = match lexeme.as_bytes().first()? {
        b'-' => ("-", lexeme.get(1..)?),
        b'+' => ("", lexeme.get(1..)?),
        _ => ("", lexeme),
    };
    let (mantissa, exponent) = match rest.split_once(['E', 'e']) {
        Some((m, e)) => (m, e.parse::<i64>().ok().filter(|e| e.abs() <= MAX_SHIFT)?),
        None => (rest, 0),
    };
    let (whole, part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{part}");
    if whole.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let point = i64::try_from(whole.len()).ok()?.checked_add(exponent)?;
    let length = i64::try_from(digits.len()).ok()?;
    let zeros = |n: i64| "0".repeat(usize::try_from(n).unwrap_or(0));
    let (whole, part) = if point <= 0 {
        (String::new(), zeros(point.checked_neg()?) + &digits)
    } else if point >= length {
        (digits.clone() + &zeros(point.checked_sub(length)?), String::new())
    } else {
        let (a, b) = digits.split_at_checked(usize::try_from(point).ok()?)?;
        (a.to_string(), b.to_string())
    };
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let zero = digits.bytes().all(|b| b == b'0');
    let sign = if zero { "" } else { sign };
    Some(if part.is_empty() { format!("{sign}{whole}") } else { format!("{sign}{whole}.{part}") })
}

pub(crate) fn unit_of(u: ValueUnit) -> Option<Unit> {
    Some(match u {
        ValueUnit::Length(l) => Unit::Length(match l {
            StepLengthUnit::M => LengthUnit::M,
            StepLengthUnit::Cm => LengthUnit::Cm,
            StepLengthUnit::Mm => LengthUnit::Mm,
            StepLengthUnit::Um => LengthUnit::Um,
            StepLengthUnit::Nm => LengthUnit::Nm,
            StepLengthUnit::In => LengthUnit::In,
            StepLengthUnit::Ft => LengthUnit::Ft,
            StepLengthUnit::Thou => LengthUnit::Thou,
        }),
        ValueUnit::Angle(AngleUnit::Radian) => Unit::Angle(FrameAngle::Rad),
        ValueUnit::Angle(AngleUnit::Degree) => Unit::Angle(FrameAngle::Deg),
        ValueUnit::Unresolved => return None,
    })
}

/// The value of a measure, whose unit must be one of `family`.
pub(crate) fn authored(v: &PmiValue, family: Family) -> Result<AuthoredValue, Refused> {
    let Some(unit) = unit_of(v.unit) else { return refuse(v.measure, "unit_unresolved") };
    if matches!(unit, Unit::Length(_)) != (family == Family::Linear) {
        return refuse(v.measure, "unit_mismatch");
    }
    let types: &[&str] = if family == Family::Linear {
        &["LENGTH_MEASURE", "NON_NEGATIVE_LENGTH_MEASURE", "POSITIVE_LENGTH_MEASURE"]
    } else {
        &["PLANE_ANGLE_MEASURE", "POSITIVE_PLANE_ANGLE_MEASURE"]
    };
    if let Some(t) = v.measure_type.as_ref().filter(|t| !types.contains(&t.as_str())) {
        return unknown(v.measure, "measure_mismatch", UntrustedText::new(t.as_str()));
    }
    match &v.lexeme {
        Some(lexeme) => number(lexeme, unit, v.measure),
        None => refuse(v.measure, "value_is_no_number"),
    }
}

/// A number of entity `n` as the file spells it, in `unit`.
pub(crate) fn number(lexeme: &str, unit: Unit, n: u64) -> Result<AuthoredValue, Refused> {
    let Some(text) = plain_number(lexeme) else {
        let number = lexeme.parse::<f64>().is_ok();
        return refuse(n, if number { "value_beyond_model" } else { "value_is_no_number" });
    };
    match AuthoredQuantity::parse(&text, unit) {
        Ok(quantity) => Ok(AuthoredValue { quantity, lexeme: Box::from(lexeme) }),
        Err(_) => refuse(n, "value_beyond_model"),
    }
}

/// Text of the file as a table key.
pub(crate) fn word(t: &StepText) -> String {
    t.to_untrusted().as_display().to_string()
}

pub(crate) fn joined(types: &[Ident]) -> UntrustedText {
    let names: Vec<&str> = types.iter().map(|t| t.as_str()).collect();
    UntrustedText::from_string(names.join("+"))
}

pub(crate) fn types(item: &PmiItem) -> UntrustedText {
    joined(&item.types)
}

/// The type names that make an instance a dimension, whether or not the reader models it.
fn dimension_types(item: &PmiItem) -> usize {
    let is = |n: &str| {
        ["ANGULAR_SIZE", "DIMENSIONAL_SIZE"].iter().any(|p| n == *p || n.starts_with(&format!("{p}_WITH_")))
            || n.ends_with("DIMENSIONAL_LOCATION")
            || n.ends_with("ANGULAR_LOCATION")
            || n.starts_with("DIMENSIONAL_LOCATION_WITH_")
            || n == "EXTERNALLY_DEFINED_DIMENSION_DEFINITION"
    };
    let count = item.types.iter().filter(|t| is(t.as_str())).count();
    // The complex form of a size with a datum feature has the size as a part of its own.
    let both = |a: &str, b: &str| [a, b].iter().all(|n| item.types.iter().any(|t| t.as_str() == *n));
    let twice = both(SIZE_AND_DATUM, "DIMENSIONAL_SIZE") || both(DIRECTED, "DIMENSIONAL_LOCATION");
    count.saturating_sub(usize::from(twice))
}

fn is_dimension(item: &PmiItem) -> bool {
    item.kind == PmiKind::Dimension || (item.class == PmiClass::Unsupported && dimension_types(item) > 0)
}

/// Parameter `i` of the part `name`.
pub(crate) fn param<'a>(item: &'a PmiItem, name: &str, i: usize) -> Option<&'a Param> {
    item.raw.iter().find(|(n, _)| n.as_str() == name).and_then(|(_, p)| p.get(i))
}

pub(crate) fn text_of(p: Option<&Param>) -> Option<&StepText> {
    match p {
        Some(Param::Str(t)) => Some(t),
        _ => None,
    }
}

pub(crate) fn ref_of(p: Option<&Param>) -> Option<u64> {
    match p {
        Some(Param::Ref(r)) => Some(*r),
        _ => None,
    }
}

/// A location that runs from its first to its second feature.
const DIRECTED: &str = "DIRECTED_DIMENSIONAL_LOCATION";

/// The two features of a dimension between two, and its description; `None` for a size.
fn between(item: &PmiItem) -> Option<([Option<u64>; 2], Option<&StepText>)> {
    let name =
        ["DIMENSIONAL_LOCATION", DIRECTED, "ANGULAR_LOCATION"].into_iter().find(|n| param(item, n, 0).is_some())?;
    let feature = |i| ref_of(param(item, name, i));
    Some(([feature(2), feature(3)], text_of(param(item, name, 1))))
}

/// The kind of a dimension from its type and name.
fn kind(item: &PmiItem) -> Result<QifKind, Refused> {
    if dimension_types(item) != 1 {
        return unknown(item.entity, "kind_unknown", types(item));
    }
    let has = |n: &str| item.types.iter().any(|t| t.as_str() == n);
    if has("ANGULAR_SIZE") {
        return Ok(QifKind::Angle);
    }
    if has("ANGULAR_LOCATION") {
        return Ok(QifKind::AngleBetween);
    }
    let (table, name) = if has("DIMENSIONAL_SIZE") {
        (SIZE_KINDS, text_of(param(item, "DIMENSIONAL_SIZE", 1)))
    } else if has(SIZE_AND_DATUM) {
        (SIZE_KINDS, text_of(param(item, SIZE_AND_DATUM, 5)))
    } else {
        let part = if has(DIRECTED) { DIRECTED } else { "DIMENSIONAL_LOCATION" };
        (LOCATION_KINDS, text_of(param(item, part, 0)))
    };
    let Some(name) = name else { return unknown(item.entity, "kind_unknown", types(item)) };
    match table.iter().find(|(n, _)| *n == word(name)) {
        Some((_, k)) => Ok(*k),
        None => unknown(item.entity, "kind_unknown", name.to_untrusted()),
    }
}

/// The items that belong to the dimensions, by dimension.
#[derive(Default)]
struct Companions<'g> {
    representations: BTreeMap<u64, Vec<&'g PmiItem>>,
    tolerances: BTreeMap<u64, Vec<&'g PmiItem>>,
    unsupported: BTreeMap<u64, u64>,
}

impl<'g> Companions<'g> {
    fn of(graph: &'g PmiGraph) -> Companions<'g> {
        let mut out = Companions::default();
        for item in graph.items.values() {
            for &r in &item.refs {
                if graph.items.get(&r).is_none_or(|d| !is_dimension(d)) {
                    continue;
                }
                if item.class == PmiClass::Unsupported {
                    out.unsupported.entry(r).or_insert(item.entity);
                } else if item.kind == PmiKind::DimensionRepresentation {
                    out.representations.entry(r).or_default().push(item);
                } else if item.kind == PmiKind::PlusMinus {
                    out.tolerances.entry(r).or_default().push(item);
                }
            }
        }
        out
    }
}

/// The values of a dimension by their part.
#[derive(Default)]
struct Values<'g> {
    nominal: Option<&'g PmiValue>,
    lower: Option<&'g PmiValue>,
    upper: Option<&'g PmiValue>,
}

fn values(rep: &PmiItem) -> Result<Values<'_>, Refused> {
    let mut out = Values::default();
    for v in &rep.values {
        // The part a value plays: by its name, or by a qualifier.
        let mut parts = Vec::new();
        for n in rep.notes.iter().filter(|n| n.measure == Some(v.measure) && is_qualifier(n)) {
            match n.text.as_ref().map(word).as_deref() {
                Some("maximum") => parts.push(2),
                Some("minimum") => parts.push(1),
                Some(other) => return unknown(n.entity, "qualifier_unknown", UntrustedText::new(other)),
                None => return unknown(n.entity, "qualifier_unknown", joined(&n.types)),
            }
        }
        match v.name.as_ref().map(word).as_deref() {
            None | Some("nominal value") => {}
            Some("upper limit") => parts.push(2),
            Some("lower limit") => parts.push(1),
            Some(other) => return unknown(v.measure, "value_name_unknown", UntrustedText::new(other)),
        }
        parts.sort_unstable();
        parts.dedup();
        let slot = match parts.as_slice() {
            [] => &mut out.nominal,
            [1] => &mut out.lower,
            [2] => &mut out.upper,
            _ => return refuse(v.measure, "tolerance_conflict"),
        };
        if slot.replace(v).is_some() {
            return refuse(v.measure, "several_values");
        }
    }
    Ok(out)
}

/// What the words beside a dimension say together.
#[derive(Default)]
struct Said {
    definition: Definition,
    modifiers: DimensionModifiers,
    controlled_radius: Option<bool>,
    square: bool,
    basic: bool,
    reference: bool,
    /// The entity of the controlled radius.
    radius_only: Option<u64>,
    names: Vec<Remark>,
    words: Vec<Remark>,
}

fn has_type(n: &PmiNote, name: &str) -> bool {
    n.types.iter().any(|t| t.as_str() == name)
}

/// The entity that ties qualifiers to a value. It is no qualifier itself.
const TIE: &str = "MEASURE_QUALIFICATION";
/// How many digits the author wants shown. It says nothing about the value.
const FORMAT: &str = "VALUE_FORMAT_TYPE_QUALIFIER";

pub(crate) fn is_qualifier(n: &PmiNote) -> bool {
    !has_type(n, TIE) && (!has_type(n, FORMAT) || has_type(n, "TYPE_QUALIFIER")) && !is_design(n)
}

/// The value is the one that the design states, which every value here is.
fn is_design(n: &PmiNote) -> bool {
    has_type(n, "TYPE_QUALIFIER") && n.text.as_ref().is_some_and(|t| word(t) == "designed")
}

/// The number formats, and the name and description of what ties a qualifier to a value.
pub(crate) fn tie_remarks(notes: &[PmiNote], out: &mut Vec<Remark>) {
    for n in notes.iter().filter(|n| is_design(n)) {
        out.push(Remark { entity: n.entity, what: "designed", text: UntrustedText::new("designed") });
    }
    for n in notes.iter().filter(|n| has_type(n, FORMAT)) {
        let text = n.text.as_ref().map_or_else(|| joined(&n.types), StepText::to_untrusted);
        out.push(Remark { entity: n.entity, what: "value_format", text });
    }
    for n in notes.iter().filter(|n| has_type(n, TIE)) {
        for (what, text) in [("name", &n.name), ("description", &n.text)] {
            out.extend(text.as_ref().map(|t| Remark { entity: n.entity, what, text: t.to_untrusted() }));
        }
    }
}

/// Sets a member once.
fn once<T>(slot: &mut Option<T>, value: T, entity: u64) -> Result<(), Refused> {
    match slot.replace(value) {
        None => Ok(()),
        Some(_) => refuse(entity, "modifier_conflict"),
    }
}

fn said(rep: &PmiItem) -> Result<Said, Refused> {
    let mut s = Said::default();
    for n in rep.notes.iter().filter(|n| n.measure.is_none()) {
        // The usual name of a word says nothing more.
        if let Some(name) = n.name.as_ref().filter(|t| n.text.is_none() || word(t) != "dimensional note") {
            s.names.push(Remark { entity: n.entity, what: "name", text: name.to_untrusted() });
        }
        let Some(t) = &n.text else {
            // The representation itself is noted for its name.
            let whole = ref_of(param(rep, "DIMENSIONAL_CHARACTERISTIC_REPRESENTATION", 1)) == Some(n.entity);
            if whole || (has_type(n, "COMPOUND_REPRESENTATION_ITEM") && n.name.is_some()) {
                continue;
            }
            return unknown(n.entity, "representation_item_unknown", joined(&n.types));
        };
        let key = word(t);
        let Some((_, w)) = WORDS.iter().find(|(k, _)| *k == key) else {
            return unknown(n.entity, "modifier_unknown", t.to_untrusted());
        };
        if !matches!(w, Word::Basic | Word::Reference) {
            s.words.push(Remark { entity: n.entity, what: "modifier", text: t.to_untrusted() });
        }
        match *w {
            Word::Basic => s.basic = true,
            Word::Reference => s.reference = true,
            Word::Square => s.square = true,
            Word::Statistical => once(&mut s.definition.statistical, true, n.entity)?,
            Word::FreeState => once(&mut s.definition.free_state, true, n.entity)?,
            Word::ControlledRadius => {
                once(&mut s.controlled_radius, true, n.entity)?;
                s.radius_only = Some(n.entity);
            }
            Word::CommonTolerance => once(&mut s.definition.common_tolerance, true, n.entity)?,
            Word::ContinuousFeature => once(&mut s.definition.united_or_continuous_feature, true, n.entity)?,
            Word::Determination(d) => once(&mut s.modifiers.determination, d, n.entity)?,
            Word::Significant(d) => once(&mut s.modifiers.significance, d, n.entity)?,
            Word::Section(d) => once(&mut s.modifiers.section, d, n.entity)?,
        }
    }
    tie_remarks(&rep.notes, &mut s.names);
    if s.basic && s.reference {
        return refuse(rep.entity, "modifier_conflict");
    }
    Ok(s)
}

/// Lower and upper limit as authored, and whether they are limits of size.
struct Limits {
    lower: Option<AuthoredValue>,
    upper: Option<AuthoredValue>,
    as_limits: bool,
}

pub(crate) fn model(entity: u64) -> impl Fn(ModelError) -> Refused {
    move |e| {
        let reason = match e {
            ModelError::InvalidFcf { reason } | ModelError::InvalidCharacteristic { reason, .. } => reason,
            ModelError::FieldTooLong { field } => field,
            ModelError::UnknownExtensionOwner => "extension",
        };
        Refused { because: entity, cause: "model_refuses", name: Some(UntrustedText::new(reason)) }
    }
}

impl Limits {
    fn into_model(self, family: Family, entity: u64) -> Result<ToleranceLimits, Refused> {
        let bad = model(entity);
        let length = |v: Option<AuthoredValue>| v.map(|v| Length::new(v.quantity)).transpose();
        let angle = |v: Option<AuthoredValue>| v.map(|v| Angle::new(v.quantity)).transpose();
        let as_limits = self.as_limits;
        Ok(if family == Family::Linear {
            let (max, min) = (length(self.upper).map_err(&bad)?, length(self.lower).map_err(&bad)?);
            ToleranceLimits::Linear(LengthLimits { max, max_dual: None, min, min_dual: None, as_limits })
        } else {
            let (max, min) = (angle(self.upper).map_err(&bad)?, angle(self.lower).map_err(&bad)?);
            ToleranceLimits::Angular(AngleLimits { max, min, as_limits })
        })
    }

    /// What looks wrong about the limits beside this nominal value.
    fn doubts(&self, nominal: Option<&AuthoredValue>, family: Family, out: &mut Vec<Doubt>) {
        let si = |v: &Option<AuthoredValue>| v.as_ref().map(|v| v.quantity.si());
        let (lower, upper) = (si(&self.lower), si(&self.upper));
        let ends = || [lower, upper].into_iter().flatten();
        let value = nominal.map(|v| v.quantity.si());
        if family == Family::Angular {
            let all = || [nominal, self.lower.as_ref(), self.upper.as_ref()].into_iter().flatten();
            let most = |v: &AuthoredValue| core::f64::consts::PI * if in_radians(v) { 1.0 } else { 2.0 };
            if all().any(|v| v.quantity.si().abs() > most(v) * (1.0 + 1e-9)) {
                out.push(Doubt::AngleOverHalfTurn);
            } else if nominal
                .map_or_else(|| all().collect(), |v| vec![v])
                .into_iter()
                .any(|v| in_radians(v) && (1..=3).contains(&digits(v)))
            {
                out.push(Doubt::ShortNumberInRadians);
            }
        }
        if let Some(value) = value.filter(|v| *v != 0.0) {
            let from = if self.as_limits { value } else { 0.0 };
            if ends().any(|l| (l - from).abs() > LARGE * value.abs() * (1.0 + 1e-9)) {
                out.push(Doubt::LargeTolerance);
            }
        }
        let unit = |v: &Option<AuthoredValue>| v.as_ref().map(|v| v.quantity.unit());
        let units = [nominal.map(|v| v.quantity.unit()), unit(&self.lower), unit(&self.upper)];
        let mut units = units.into_iter().flatten();
        if units.next().is_some_and(|first| units.any(|u| u != first)) {
            out.push(Doubt::UnitsDiffer);
        }
        if let Some(value) = value.filter(|_| self.as_limits) {
            if lower.is_some_and(|l| value < l) || upper.is_some_and(|u| value > u) {
                out.push(Doubt::NominalOutsideLimits);
            }
        }
        if lower.is_some() && lower == upper {
            out.push(Doubt::ZeroWidth);
        }
        if value.is_some_and(|v| v < 0.0) || (self.as_limits && ends().any(|v| v < 0.0)) {
            out.push(Doubt::NegativeSize);
        }
    }
}

fn in_radians(v: &AuthoredValue) -> bool {
    matches!(v.quantity.unit(), Unit::Angle(FrameAngle::Rad))
}

/// The digits of a number without the zeros at both ends.
fn digits(v: &AuthoredValue) -> usize {
    let digits: String = v.quantity.text().chars().filter(char::is_ascii_digit).collect();
    digits.trim_matches('0').len()
}

/// Half of the last digit of a value that is written with two or more decimals, in SI units.
fn half_digit(v: &AuthoredValue) -> f64 {
    let text = v.quantity.text();
    let decimals = text.split_once('.').map_or(0, |(_, d)| d.len());
    match (i32::try_from(decimals), text.parse::<f64>()) {
        (Ok(d), Ok(number)) if d >= 2 && number != 0.0 => 0.5 * 10f64.powi(-d) * (v.quantity.si() / number).abs(),
        _ => 0.0,
    }
}

/// The part of a value that a tolerance on it does not reach on a usual drawing.
const LARGE: f64 = 0.5;

/// Relative difference between a value and the model that is not yet doubted.
const MODEL_ROUNDING: f64 = 1e-3;

/// The lowest and the highest value that limits allow around `value`.
fn allowed(limits: &ToleranceLimits, value: f64) -> [Option<f64>; 2] {
    match limits {
        ToleranceLimits::Linear(l) => [&l.min, &l.max].map(|v| {
            let v = v.as_ref()?.quantity().si();
            Some(if l.as_limits { v } else { value + v })
        }),
        _ => [None; 2],
    }
}

/// What the faces say against a value or, without one, against its `limits`, which are the lowest
/// and the highest value allowed (REQ-IO.CAD.PMI.DIM-014 and -015).
fn against_model(
    graph: &PmiGraph,
    kind: QifKind,
    faces: &[u64],
    sides: Option<&[Vec<u64>; 2]>,
    nominal: Option<&AuthoredValue>,
    limits: [Option<f64>; 2],
    pairs: &mut usize,
) -> Vec<Doubt> {
    let rounding = nominal.map_or(0.0, half_digit) * (1.0 + 1e-6);
    let value = match (nominal.map(|v| v.quantity.si()), limits) {
        (Some(v), _) => v,
        (None, [Some(a), Some(b)]) => f64::midpoint(a, b),
        _ => return Vec::new(),
    };
    let other = |m: f64| {
        let allowed = limits[0].is_none_or(|l| m >= l) && limits[1].is_none_or(|l| m <= l);
        let limited = limits.iter().any(Option::is_some);
        (m - value).abs() > rounding.max(MODEL_ROUNDING * value.abs()) && !(limited && allowed)
    };
    // The planes of a feature, if it has nothing else.
    let planes = |faces: &[u64]| -> Option<Vec<PmiPlane>> {
        faces.iter().map(|f| graph.planes.get(f).copied()).collect::<Option<_>>().filter(|p: &Vec<_>| !p.is_empty())
    };
    let mut out = Vec::new();
    let per_radius = match kind {
        QifKind::Diameter | QifKind::SphericalDiameter => 2.0,
        QifKind::Radius | QifKind::SphericalRadius => 1.0,
        QifKind::CurveLength => {
            out.extend(planes(faces).map(|_| Doubt::CurveLengthOnPlanes));
            return out;
        }
        QifKind::Thickness | QifKind::Square | QifKind::DistanceBetween => {
            let ends = match sides {
                Some([a, b]) => planes(a).zip(planes(b)),
                None => planes(faces).map(|p| (p.clone(), p)),
            };
            if let Some((mut a, mut b)) = ends {
                if sides.is_some() {
                    a.extend(middle(&a));
                    b.extend(middle(&b));
                }
                let count = a.len().saturating_mul(b.len());
                let left = pairs.checked_sub(count).filter(|_| count <= MAX_PAIRS);
                let Some(left) = left else {
                    out.push(Doubt::ModelNotCompared);
                    return out;
                };
                *pairs = left;
                out.extend(apart(&a, &b, sides.is_none(), other).then_some(Doubt::DiffersFromModel));
            }
            return out;
        }
        _ => return out,
    };
    let size = |f: &u64| {
        let r = graph.radii.get(f)?;
        Some(number(&r.lexeme, unit_of(r.unit)?, *f).ok()?.quantity.si() * per_radius)
    };
    let sizes = || faces.iter().filter_map(size);
    if sizes().any(other) {
        out.push(if sizes().all(other) { Doubt::DiffersFromModel } else { Doubt::FaceOfOtherSize });
    }
    if faces.iter().any(|f| graph.planes.contains_key(f)) && sizes().all(other) {
        out.push(Doubt::PlaneInRoundSize);
    }
    out
}

/// Most pairs of planes that are compared for one dimension.
const MAX_PAIRS: usize = 10_000;
/// Most pairs of planes that are compared for one file.
const MAX_FILE_PAIRS: usize = 1_000_000;

/// The plane in the middle between the outermost ones that are parallel to the first.
fn middle(planes: &[PmiPlane]) -> Option<PmiPlane> {
    let first = planes.first()?;
    let unit = metres(first.unit)?;
    let (mut low, mut high) = (0.0f64, 0.0f64);
    for p in planes.iter().filter(|p| dot(p.normal, first.normal).abs() >= PARALLEL) {
        let at = dot(p.point, first.normal) * metres(p.unit)? / unit - dot(first.point, first.normal);
        (low, high) = (low.min(at), high.max(at));
    }
    let half = f64::midpoint(low, high);
    let mut point = first.point;
    for (x, n) in point.iter_mut().zip(first.normal) {
        *x += half * n;
    }
    (low < high).then_some(PmiPlane { point, ..*first })
}

/// The cosine from which on two directions count as parallel.
const PARALLEL: f64 = 1.0 - 1e-9;

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Whether some of these planes are parallel and every parallel pair is as far apart as `other`
/// refuses. `same` if both lists are those of one feature.
fn apart(a: &[PmiPlane], b: &[PmiPlane], same: bool, other: impl Fn(f64) -> bool) -> bool {
    let mut parallel = false;
    for (i, p) in a.iter().enumerate() {
        for q in b.iter().skip(if same { i.saturating_add(1) } else { 0 }) {
            let (Some(p_unit), Some(q_unit)) = (metres(p.unit), metres(q.unit)) else { return false };
            if dot(p.normal, q.normal).abs() < PARALLEL {
                continue;
            }
            let between = (dot(q.point, p.normal) * q_unit - dot(p.point, p.normal) * p_unit).abs();
            if !other(between) {
                return false;
            }
            parallel = true;
        }
    }
    parallel
}

/// A length unit in metres.
fn metres(u: ValueUnit) -> Option<f64> {
    match u {
        ValueUnit::Length(l) => Some(l.factor_m()),
        _ => None,
    }
}

/// A fit such as H7, whether its letter suits its zone, and the source it names.
fn fit(item: &PmiItem) -> Result<(LimitsAndFits, bool, Option<Remark>), Refused> {
    let text = |i: usize| text_of(param(item, "LIMITS_AND_FITS", i)).map(word).unwrap_or_default();
    let zone = match text(1).as_str() {
        "hole" => FitZone::Hole,
        "shaft" => FitZone::Shaft,
        other => return unknown(item.entity, "fit_zone_unknown", UntrustedText::new(other)),
    };
    let field = |i: usize| {
        let t = text(i);
        // A code has letters and digits. Any other text would be shown in another form than it has.
        if t.is_empty() || !t.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return unknown(item.entity, "fit_code_unknown", UntrustedText::from_string(t));
        }
        Text::parse(&t).map_err(model(item.entity))
    };
    let (form, grade) = (field(0)?, field(2)?);
    let capital = form.as_str().bytes().any(|b| b.is_ascii_uppercase());
    let source = text_of(param(item, "LIMITS_AND_FITS", 3)).filter(|t| !t.is_empty());
    let source = source.map(|t| Remark { entity: item.entity, what: "fit_source", text: t.to_untrusted() });
    Ok((LimitsAndFits { zone, form, grade }, capital == (zone == FitZone::Hole), source))
}

/// What a dimension itself says beside its kind.
fn own_remarks(item: &PmiItem) -> Vec<Remark> {
    let mut out = Vec::new();
    let mut add = |what, text| out.push(Remark { entity: item.entity, what, text });
    for (part, name, selection) in [("ANGULAR_SIZE", 1, 2), ("ANGULAR_LOCATION", 0, 4)] {
        if let Some(t) = text_of(param(item, part, name)).filter(|t| !t.is_empty()) {
            add("name", t.to_untrusted());
        }
        if let Some(Param::Enum(e)) = param(item, part, selection) {
            add("angle_selection", UntrustedText::new(e.as_str()));
        }
    }
    let has = |n: &str| item.types.iter().any(|t| t.as_str() == n);
    if let (true, Some(([Some(a), Some(b)], _))) = (has(DIRECTED), between(item)) {
        add("direction", UntrustedText::from_string(format!("from #{a} to #{b}")));
    }
    if has(SIZE_AND_DATUM) {
        add("datum_feature", types(item));
    }
    if let Some(t) = between(item).and_then(|(_, t)| t).filter(|t| !t.is_empty()) {
        add("description", t.to_untrusted());
    }
    out
}

/// Which list a dimension belongs to.
enum Mapped {
    Characteristic(Box<MappedDimension>),
    Basic(PlainDimension),
    Untoleranced(PlainDimension),
}

fn map(
    graph: &PmiGraph,
    with: &Companions<'_>,
    file: &Digest,
    item: &PmiItem,
    about: About,
    pairs: &mut usize,
) -> Result<Mapped, Refused> {
    let n = item.entity;
    if item.class == PmiClass::Unsupported {
        return unknown(n, "type_not_supported", types(item));
    }
    if let Some(&missing) = item.link_unresolved.first() {
        return refuse(missing, "reference_undefined");
    }
    if let Some(&other) = with.unsupported.get(&n) {
        let name = graph.items.get(&other).map(types);
        return Err(Refused { because: other, cause: "companion_not_supported", name });
    }
    let mut kind = kind(item)?;
    counted(item)?;
    about.modelled(graph)?;
    // A gap is a feature without geometry, or geometry that is neither a face nor an edge.
    let is_other = |e: &u64| item.link_gaps.binary_search(e).is_ok();
    if let Some(&gap) = item.link_gaps.iter().find(|g| item.links.binary_search(g).is_err()) {
        return refuse(gap, "no_geometry");
    }
    let faces: Vec<u64> = item.links.iter().copied().filter(|f| !is_other(f)).collect();
    if faces.is_empty() {
        return refuse(item.link_gaps.first().copied().unwrap_or(n), "no_geometry");
    }
    let sides = match between(item) {
        None => None,
        Some(([Some(a), Some(b)], _)) if a != b => {
            let of = |f: u64| -> Vec<u64> {
                let links = graph.items.get(&f).map(|i| i.links.as_slice()).unwrap_or_default();
                links.iter().copied().filter(|f| !is_other(f)).collect()
            };
            let (first, second) = (of(a), of(b));
            if let Some((empty, _)) = [(a, &first), (b, &second)].into_iter().find(|(_, f)| f.is_empty()) {
                return refuse(empty, "no_geometry");
            }
            Some([first, second])
        }
        Some(_) => return refuse(n, "one_feature"),
    };
    let family = kind.family();
    let (values, said) = match with.representations.get(&n).map(Vec::as_slice) {
        None | Some([]) => (Values::default(), Said::default()),
        Some([rep]) => {
            counted(rep)?;
            if let Some(&missing) = rep.link_unresolved.first() {
                return refuse(missing, "reference_undefined");
            }
            (values(rep)?, said(rep)?)
        }
        Some([_, second, ..]) => return refuse(second.entity, "several_representations"),
    };
    if said.square {
        if kind != QifKind::Thickness {
            return refuse(n, "modifier_conflict");
        }
        kind = QifKind::Square;
    }
    if let Some(e) = said.radius_only.filter(|_| kind != QifKind::Radius) {
        return refuse(e, "modifier_conflict");
    }
    let mut remarks = own_remarks(item);
    remarks.extend(about.remarks);
    remarks.extend(about.around.iter().map(|&entity| Remark {
        entity,
        what: "all_around",
        text: UntrustedText::from_string(format!("#{entity}")),
    }));
    remarks.extend(said.names);
    remarks.extend(item.link_gaps.iter().map(|&entity| Remark {
        entity,
        what: "other_geometry",
        text: UntrustedText::from_string(format!("#{entity}")),
    }));
    let read = |v: Option<&PmiValue>| v.map(|v| authored(v, family)).transpose();
    let guessed = |v: &PmiValue| v.unit_entity.is_some_and(|u| graph.guessed_units.contains(&u));
    let value = read(values.nominal)?;
    let sized = Limits { lower: read(values.lower)?, upper: read(values.upper)?, as_limits: true };
    let has_sizes = sized.lower.is_some() || sized.upper.is_some();

    let mut doubts = Vec::new();
    if [values.nominal, values.lower, values.upper].into_iter().flatten().any(guessed) {
        doubts.push(Doubt::UnitByFactor);
    }
    if let Some([a, b]) = &sides {
        // Both lists are sorted.
        if a.iter().any(|f| b.binary_search(f).is_ok()) {
            doubts.push(Doubt::FeaturesShareAFace);
        }
    }
    let product = |f: Option<u64>| f.and_then(|f| graph.items.get(&f)).and_then(|f| product(graph, f));
    let products = between(item).map(|([a, b], _)| [product(a), product(b)]);
    let one_product = !matches!(products, Some([Some(a), Some(b)]) if a != b);
    if !one_product {
        doubts.push(Doubt::FeaturesOfTwoProducts);
    }
    let mut compare = |value: Option<&AuthoredValue>, limits| match one_product {
        true => against_model(graph, kind, &faces, sides.as_ref(), value, limits, pairs),
        false => Vec::new(),
    };
    let tolerance = match with.tolerances.get(&n).map(Vec::as_slice) {
        None | Some([]) => None,
        Some([t]) => Some(*t),
        Some([_, second, ..]) => return refuse(second.entity, "tolerance_conflict"),
    };
    let limits = match tolerance {
        Some(t) if has_sizes => return refuse(t.entity, "tolerance_conflict"),
        Some(t) => {
            counted(t)?;
            if ref_of(param(t, "PLUS_MINUS_TOLERANCE", 1)) != Some(n) {
                return refuse(t.entity, "tolerance_incomplete");
            }
            let range = ref_of(param(t, "PLUS_MINUS_TOLERANCE", 0)).and_then(|r| graph.items.get(&r));
            range.map_or(Ok(()), counted)?;
            let undefined = |i: &PmiItem| i.link_unresolved.first().copied();
            if let Some(missing) = undefined(t).or_else(|| range.and_then(undefined)) {
                return refuse(missing, "reference_undefined");
            }
            if value.is_none() {
                return refuse(n, "no_value");
            }
            match range {
                Some(r) if r.class != PmiClass::Semantic => {
                    return unknown(r.entity, "type_not_supported", types(r));
                }
                Some(r) if r.kind == PmiKind::LimitsAndFits => {
                    let (code, suits, source) = fit(r)?;
                    if !suits {
                        doubts.push(Doubt::FitLetterCase);
                    }
                    if value.as_ref().is_some_and(|v| v.quantity.si() < 0.0) {
                        doubts.push(Doubt::NegativeSize);
                    }
                    remarks.extend(source);
                    ToleranceLimits::Fit(code)
                }
                Some(r) if r.kind == PmiKind::ToleranceValue => {
                    let [lower, upper] = r.values.as_slice() else { return refuse(r.entity, "tolerance_incomplete") };
                    if let Some(q) = r.notes.iter().find(|n| is_qualifier(n)) {
                        let name = q.text.as_ref().map_or_else(|| joined(&q.types), StepText::to_untrusted);
                        return unknown(q.entity, "qualifier_unknown", name);
                    }
                    let l = Limits {
                        lower: Some(authored(lower, family)?),
                        upper: Some(authored(upper, family)?),
                        as_limits: false,
                    };
                    l.doubts(value.as_ref(), family, &mut doubts);
                    if [lower, upper].into_iter().any(guessed) && !doubts.contains(&Doubt::UnitByFactor) {
                        doubts.push(Doubt::UnitByFactor);
                    }
                    tie_remarks(&r.notes, &mut remarks);
                    for v in [lower, upper] {
                        let name = v.name.as_ref().map(StepText::to_untrusted);
                        remarks.extend(name.map(|text| Remark { entity: v.measure, what: "name", text }));
                    }
                    l.into_model(family, n)?
                }
                _ => return refuse(t.entity, "tolerance_incomplete"),
            }
        }
        None if has_sizes => {
            sized.doubts(value.as_ref(), family, &mut doubts);
            sized.into_model(family, n)?
        }
        None => {
            if said.basic && value.is_none() {
                return refuse(n, "no_value");
            }
            sized.doubts(value.as_ref(), family, &mut doubts);
            if value.is_none() {
                doubts.push(Doubt::WithoutValue);
            }
            doubts.extend(compare(value.as_ref(), [None; 2]));
            remarks.extend(said.words);
            let reference = said.reference;
            let plain = PlainDimension { entity: n, kind, value, faces, sides, remarks, reference, doubts };
            return Ok(if said.basic { Mapped::Basic(plain) } else { Mapped::Untoleranced(plain) });
        }
    };
    if said.basic || said.reference {
        return refuse(n, "tolerance_conflict");
    }

    let nominal_si = value.as_ref().map(|v| v.quantity.si());
    let ends = allowed(&limits, nominal_si.unwrap_or(0.0));
    doubts.extend(compare(value.as_ref(), ends));

    // The nominal record of a kind between two features demands what no file says.
    let mut asks = Vec::new();
    let nominal = match &value {
        _ if kind.nominal_member().is_some() => {
            asks.push(Ask::AnalysisMode);
            None
        }
        Some(v) => {
            let q = v.quantity.clone();
            let target = if family == Family::Linear {
                Length::new(q).map(Target::Length)
            } else {
                Angle::new(q).map(Target::Angle)
            };
            Some(Nominal { target: Some(target.map_err(model(n))?), ..Nominal::default() })
        }
        None => None,
    };
    let features: Option<Vec<RefId>> = faces.iter().map(|&f| RefId::parse(&entity_id(file, f))).collect();
    let (Some(features), Some(id)) = (features, CharId::parse(&entity_id(file, n))) else {
        return refuse(n, "identity");
    };
    let modifiers = Some(said.modifiers).filter(|m| *m != DimensionModifiers::default());
    let parts = CharacteristicInput {
        kind: CharacteristicKind::Qif(kind),
        definition: said.definition,
        what_to_measure: None,
        fcf: None,
        dimension: Some(DimensionSpec {
            dimension_type: None,
            modifiers,
            controlled_radius: said.controlled_radius,
            limits,
        }),
        nominal,
        item: Some(Item { features, ..Item::default() }),
        measurement: None,
        simultaneous_groups: Vec::new(),
        ext_attrs: Vec::new(),
    };
    let characteristic = Characteristic::new(parts.with_id(id)).map_err(model(n))?;
    characteristic.check_limit_order().map_err(model(n))?;
    Ok(Mapped::Characteristic(Box::new(MappedDimension {
        entity: n,
        characteristic,
        value,
        faces,
        sides,
        remarks,
        asks,
        doubts,
    })))
}

/// Refuses an instance with an attribute that nobody would read, or without one of its type.
pub(crate) fn counted(item: &PmiItem) -> Result<(), Refused> {
    let simple = item.raw.len() == 1;
    let wrong = item.raw.iter().any(|(name, params)| {
        let row = ATTRIBUTES.iter().find(|(n, ..)| *n == name.as_str());
        match row {
            // One exporter leaves the direction of a runout zone out.
            Some((n, own, all))
                if *n == "RUNOUT_ZONE_DEFINITION" && params.len() < if simple { *all } else { *own } =>
            {
                false
            }
            Some((_, own, all)) => params.len() != if simple { *all } else { *own },
            None if TOLERANCE_TYPES.contains(&name.as_str()) => {
                if simple {
                    !(4..=5).contains(&params.len())
                } else {
                    !params.is_empty()
                }
            }
            None => false,
        }
    });
    if wrong {
        return refuse(item.entity, "attribute_count");
    }
    Ok(())
}

/// The product definition that an aspect or a datum item belongs to, if the file names one.
pub(crate) fn product(graph: &PmiGraph, aspect: &PmiItem) -> Option<u64> {
    let shape = match aspect.raw.as_slice() {
        [(n, p)] if !matches!(n.as_str(), "DIMENSIONAL_SIZE") => ref_of(p.get(2)),
        _ => ref_of(param(aspect, "SHAPE_ASPECT", 2)),
    };
    graph.products.get(&shape?).copied()
}

/// The one or two features of a dimension.
fn features_of(item: &PmiItem) -> Vec<u64> {
    match between(item) {
        Some((ends, _)) => ends.into_iter().flatten().collect(),
        None => {
            let simple = item.raw.len() == 1 && item.types.iter().any(|t| t.as_str() == SIZE_AND_DATUM);
            let part = |n: &str, i| ref_of(param(item, n, i));
            let size = part("DIMENSIONAL_SIZE", 0).or_else(|| part("ANGULAR_SIZE", 0));
            (if simple { part(SIZE_AND_DATUM, 4) } else { size }).into_iter().collect()
        }
    }
}

/// How exporters describe the usual aspects. It says nothing about the feature.
const USUAL: &[&str] = &[
    "",
    "GDT",
    "datum feature",
    "multiple elements",
    "pattern of features",
    "single feature",
    "unified geometric item",
];

/// What the file says about the features of a dimension or a tolerance and all their members.
#[derive(Default)]
pub(crate) struct About {
    pub(crate) remarks: Vec<Remark>,
    /// Whether one of them, or the item itself, has a text of the drawing.
    pub(crate) has_text: bool,
    /// Those that are all around.
    pub(crate) around: Vec<u64>,
    /// The first of a type that the reader does not model.
    unsupported: Option<u64>,
}

impl About {
    pub(crate) fn of(graph: &PmiGraph, item: u64, features: &[u64], meter: &mut Meter) -> Result<About, PmiError> {
        let mut out = About::default();
        out.has_text = texts_of(graph, item, meter, &mut out.remarks)?;
        let mut seen = BTreeSet::from([item]);
        let mut todo: Vec<u64> = features.iter().rev().copied().collect();
        while let Some(n) = todo.pop() {
            meter.step(1)?;
            if !seen.insert(n) {
                continue;
            }
            let Some(aspect) = graph.items.get(&n) else {
                out.unsupported.get_or_insert(n);
                continue;
            };
            meter.charge(INDEX_COST)?;
            if aspect.class == PmiClass::Unsupported {
                out.unsupported.get_or_insert(n);
            }
            if aspect.types.iter().any(|t| t.as_str() == "ALL_AROUND_SHAPE_ASPECT") {
                out.around.push(n);
            }
            out.has_text |= texts_of(graph, n, meter, &mut out.remarks)?;
            // A dimension has its name and description elsewhere.
            if aspect.kind != PmiKind::Dimension {
                for (i, what) in ["feature_name", "feature_description"].into_iter().enumerate() {
                    let text = text_of(own(aspect, "SHAPE_ASPECT", i, 0));
                    if let Some(t) = text.filter(|t| !USUAL.contains(&word(t).as_str())) {
                        charge_text(t, meter)?;
                        out.remarks.push(Remark { entity: n, what, text: t.to_untrusted() });
                    }
                }
            }
            meter.step(u64::try_from(aspect.members.len()).unwrap_or(u64::MAX))?;
            todo.extend(aspect.members.iter().rev());
            // A tolerance can be tied to a dimension or a datum, and has the faces of its features.
            match aspect.kind {
                PmiKind::Dimension => todo.extend(features_of(aspect).iter().rev()),
                PmiKind::Datum | PmiKind::DatumTarget => {
                    meter.step(u64::try_from(aspect.defined_by.len()).unwrap_or(u64::MAX))?;
                    todo.extend(aspect.defined_by.iter().rev());
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Refuses features of a type that the reader does not model.
    pub(crate) fn modelled(&self, graph: &PmiGraph) -> Result<(), Refused> {
        match self.unsupported.map(|n| (n, graph.items.get(&n))) {
            Some((n, Some(aspect))) => unknown(n, "type_not_supported", types(aspect)),
            // A type that is not even known as one of PMI.
            Some((n, None)) => refuse(n, "type_not_supported"),
            None => Ok(()),
        }
    }
}

fn charge_text(t: &StepText, meter: &mut Meter) -> Result<(), PmiError> {
    let bytes = u64::try_from(t.len()).unwrap_or(u64::MAX);
    meter.charge(TEXT_COST.saturating_mul(bytes).saturating_add(REMARK_COST))
}

/// The texts that the file ties to an entity, one remark for each property. Says whether there is one.
pub(crate) fn texts_of(
    graph: &PmiGraph,
    entity: u64,
    meter: &mut Meter,
    out: &mut Vec<Remark>,
) -> Result<bool, PmiError> {
    texts_as(graph, entity, "text", meter, out)
}

/// The same as remarks of the name `what`.
pub(crate) fn texts_as(
    graph: &PmiGraph,
    entity: u64,
    what: &'static str,
    meter: &mut Meter,
    out: &mut Vec<Remark>,
) -> Result<bool, PmiError> {
    let before = out.len();
    for property in graph.texts.get(&entity).into_iter().flatten() {
        meter.step(1)?;
        for t in &property.texts {
            charge_text(t, meter)?;
        }
        let text = if property.texts.is_empty() { "not read".to_string() } else { lines(&property.texts) };
        if !text.trim().is_empty() {
            meter.charge(REMARK_COST)?;
            out.push(Remark { entity: property.entity, what, text: UntrustedText::from_string(text) });
        }
    }
    Ok(out.len() > before)
}

/// Charges the entries and texts of an item that a result can hold.
pub(crate) fn charge_texts(item: &PmiItem, meter: &mut Meter) -> Result<(), PmiError> {
    let mut charge = |t: Option<&StepText>| {
        meter.step(1)?;
        let bytes = t.map_or(0, |t| u64::try_from(t.len()).unwrap_or(u64::MAX));
        meter.charge(TEXT_COST.saturating_mul(bytes).saturating_add(REMARK_COST))
    };
    for n in &item.notes {
        charge(n.name.as_ref())?;
        charge(n.text.as_ref())?;
    }
    for r in &item.relations {
        charge(r.name.as_ref())?;
        charge(r.description.as_ref())?;
    }
    item.placements.iter().try_for_each(|p| charge(p.name.as_ref()))?;
    item.values.iter().try_for_each(|v| charge(v.name.as_ref()))?;
    let params = item.raw.iter().flat_map(|(_, p)| p);
    params.filter_map(|p| text_of(Some(p))).try_for_each(|t| charge(Some(t)))?;
    // A result can repeat the type names, and looking for a part goes through all of them.
    for t in item.types.iter().chain(item.notes.iter().flat_map(|n| &n.types)) {
        meter.step(1)?;
        let bytes = u64::try_from(t.as_str().len()).unwrap_or(u64::MAX);
        meter.charge(TEXT_COST.saturating_mul(bytes).saturating_add(TEXT_COST))?;
    }
    Ok(())
}

/// What a plus-minus tolerance names as its range.
fn range_of<'g>(graph: &'g PmiGraph, tolerance: &PmiItem) -> Option<&'g PmiItem> {
    ref_of(param(tolerance, "PLUS_MINUS_TOLERANCE", 0)).and_then(|r| graph.items.get(&r))
}

/// The tolerances, limits, fits and representations that no dimension uses.
fn unused(graph: &PmiGraph, meter: &mut Meter) -> Result<Vec<UnusedValue>, PmiError> {
    let of = |kind: PmiKind| graph.items.values().filter(move |i| i.kind == kind);
    // A range is told with the tolerance that names it.
    let mut named = BTreeSet::new();
    for t in of(PmiKind::PlusMinus) {
        meter.charge(INDEX_COST)?;
        named.extend(range_of(graph, t).map(|r| r.entity));
    }
    let mut out = Vec::new();
    let ranges = of(PmiKind::ToleranceValue).chain(of(PmiKind::LimitsAndFits)).filter(|i| !named.contains(&i.entity));
    for item in of(PmiKind::PlusMinus).chain(of(PmiKind::DimensionRepresentation)).chain(ranges) {
        meter.step(u64::try_from(item.refs.len()).unwrap_or(u64::MAX))?;
        if item.refs.iter().any(|r| graph.items.get(r).is_some_and(is_dimension)) {
            continue;
        }
        let range = range_of(graph, item).unwrap_or(item);
        charge_texts(item, meter)?;
        charge_texts(range, meter)?;
        let count = u64::try_from(range.values.len()).unwrap_or(u64::MAX);
        meter.charge(REMARK_COST.saturating_mul(count.saturating_add(1)))?;
        let (because, cause) = match item.link_unresolved.first() {
            _ if item.class != PmiClass::Semantic => (item.entity, "type_not_supported"),
            Some(&missing) => (missing, "reference_undefined"),
            None if matches!(item.kind, PmiKind::ToleranceValue | PmiKind::LimitsAndFits) => (item.entity, "not_named"),
            None => (item.entity, "no_dimension"),
        };
        let values = range.values.iter().filter_map(|v| Some((v.lexeme.clone()?, v.unit))).collect();
        let part = |i| text_of(param(range, "LIMITS_AND_FITS", i)).map(word).unwrap_or_default();
        let fit = (range.kind == PmiKind::LimitsAndFits)
            .then(|| UntrustedText::from_string(format!("{}{} {}", part(0), part(2), part(1))));
        let kind = item.kind.as_str();
        out.push(UnusedValue { entity: item.entity, kind, because, cause, values, fit, texts: Vec::new() });
    }
    for l in &graph.loose {
        let bytes = l.texts.iter().fold(0u64, |a, t| a.saturating_add(u64::try_from(t.len()).unwrap_or(u64::MAX)));
        let count = u64::try_from(l.values.len().saturating_add(l.texts.len())).unwrap_or(u64::MAX);
        meter.step(count)?;
        meter.charge(REMARK_COST.saturating_mul(count.saturating_add(1)))?;
        meter.charge(TEXT_COST.saturating_mul(bytes))?;
        let (because, cause) = match l.of {
            Some(v) if l.of_is_defined => (v, "value_not_used"),
            Some(v) => (v, "reference_undefined"),
            None => (l.entity, "not_named"),
        };
        out.push(UnusedValue {
            entity: l.entity,
            kind: l.what.as_str(),
            because,
            cause,
            values: l.values.iter().filter_map(|v| Some((v.lexeme.clone()?, v.unit))).collect(),
            fit: None,
            texts: l.texts.iter().map(StepText::to_untrusted).collect(),
        });
    }
    out.sort_by_key(|u| u.entity);
    Ok(out)
}

/// Maps every dimension of `graph` within the default bounds. `file` is the SHA-256 of the file
/// the graph was read from.
pub fn map_dimensions(graph: &PmiGraph, file: &Digest) -> Result<DimMapOut, PmiError> {
    map_dimensions_with(graph, file, &PmiOptions::default())
}

/// Maps every dimension of `graph`. The result is charged to `max_alloc_bytes` before it is made
/// (REQ-IO.CAD.PMI.DIM-013).
pub fn map_dimensions_with(graph: &PmiGraph, file: &Digest, opts: &PmiOptions) -> Result<DimMapOut, PmiError> {
    let mut meter = Meter::new(opts);
    let with = Companions::of(graph);
    let mut out = DimMapOut {
        file: *file,
        state: STATE,
        interpretation: INTERPRETATION,
        characteristics: Vec::new(),
        basics: Vec::new(),
        untoleranced: Vec::new(),
        unsupported: Vec::new(),
        unused: unused(graph, &mut meter)?,
        callouts: Vec::new(),
    };
    let mut pairs = MAX_FILE_PAIRS;
    let by_face = FaceTexts::of(graph, &mut meter)?;
    for item in graph.items.values().filter(|i| is_dimension(i)) {
        let faces = u64::try_from(item.links.len()).unwrap_or(u64::MAX);
        meter.step(faces)?;
        meter.charge(DIMENSION_COST.saturating_add(FACE_COST.saturating_mul(faces)))?;
        // Each dimension gets its own copy of the texts that it shares with others.
        let companions = [&with.representations, &with.tolerances];
        for c in companions.into_iter().filter_map(|m| m.get(&item.entity)).flatten() {
            charge_texts(c, &mut meter)?;
            if let Some(r) = ref_of(param(c, "PLUS_MINUS_TOLERANCE", 0)).and_then(|r| graph.items.get(&r)) {
                charge_texts(r, &mut meter)?;
            }
        }
        charge_texts(item, &mut meter)?;
        if let Some(other) = with.unsupported.get(&item.entity).and_then(|o| graph.items.get(o)) {
            charge_texts(other, &mut meter)?;
        }
        let mut about = About::of(graph, item.entity, &features_of(item), &mut meter)?;
        by_face.tell(graph, &item.links, &mut meter, &mut about.remarks)?;
        match map(graph, &with, file, item, about, &mut pairs) {
            Ok(Mapped::Characteristic(m)) => out.characteristics.push(*m),
            Ok(Mapped::Basic(b)) => out.basics.push(b),
            Ok(Mapped::Untoleranced(b)) => out.untoleranced.push(b),
            Err(Refused { because, cause, name }) => {
                out.unsupported.push(UnsupportedDimension { entity: item.entity, because, cause, name })
            }
        }
    }
    callouts::dimensions(graph, &mut out, &mut meter)?;
    Ok(out)
}
