//! Geometric tolerances of a [`PmiGraph`] as characteristics (spec node `IO.CAD.PMI.TOL`).
//!
//! [`map_tolerances`] makes every geometric tolerance a segment of one [`MappedTolerance`] or
//! names it with the reason. Values keep the digits and the unit of the file. A characteristic is
//! made by [`MappedTolerance::characteristic`], which takes the answers to what the file does not
//! say. The tables are provisional ([`INTERPRETATION`]).

use crate::callouts::{self, lines, plain, raw};
use crate::dat::{own, say, usable, BoxMember, DatMapOut, DatumBox, MappedSystem, ASPECT};
use crate::dim::{
    authored, charge_texts, entity_id, is_qualifier, joined, model, param, ref_of, refuse, text_of, tie_remarks, types,
    unit_of, unknown, word, About, Ask, AuthoredValue, Refused, Remark, DIMENSION_COST, FACE_COST, INTERPRETATION,
    STATE,
};
use crate::read::Meter;
use crate::texts::FaceTexts;
use crate::{PmiClass, PmiError, PmiGraph, PmiItem, PmiKind, PmiOptions, PmiText, PmiValue, ValueUnit, INDEX_COST};
use fid_gdt::chars::dprof::CharId;
use fid_gdt::chars::model::charac::Item;
use fid_gdt::chars::model::enums::{ExtentValue, MaterialModifier, ReferencedComponent};
use fid_gdt::chars::model::fcf::{
    segment_rule, AreaUnitZone, CompositeSegment, Extent, FcfParts, FeatureControlFrame, LengthUnitZone, Patch,
    PerUnit, RectanglePatch, SegmentRule, SphericalZone, ZoneDetail, ZoneShape,
};
use fid_gdt::chars::model::{
    Characteristic, CharacteristicInput, CharacteristicKind, Definition, Family, Length, ModelError, QifKind,
};
use fid_gdt::drf::datum::RefId;
use fid_io_reg::UntrustedText;
use fid_io_step::{Param, StepLengthUnit, StepText};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The tolerance types with their kind.
pub const KINDS: &[(&str, QifKind)] = &[
    ("ANGULARITY_TOLERANCE", QifKind::Angularity),
    ("CIRCULAR_RUNOUT_TOLERANCE", QifKind::CircularRunout),
    ("COAXIALITY_TOLERANCE", QifKind::Coaxiality),
    ("CONCENTRICITY_TOLERANCE", QifKind::Concentricity),
    ("CYLINDRICITY_TOLERANCE", QifKind::Cylindricity),
    ("FLATNESS_TOLERANCE", QifKind::Flatness),
    ("LINE_PROFILE_TOLERANCE", QifKind::LineProfile),
    ("PARALLELISM_TOLERANCE", QifKind::Parallelism),
    ("PERPENDICULARITY_TOLERANCE", QifKind::Perpendicularity),
    ("POSITION_TOLERANCE", QifKind::Position),
    ("ROUNDNESS_TOLERANCE", QifKind::Circularity),
    ("STRAIGHTNESS_TOLERANCE", QifKind::Straightness),
    ("SURFACE_PROFILE_TOLERANCE", QifKind::SurfaceProfile),
    ("SYMMETRY_TOLERANCE", QifKind::Symmetry),
    ("TOTAL_RUNOUT_TOLERANCE", QifKind::TotalRunout),
];

/// What a modifier of a tolerance sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToleranceModifier {
    /// The material condition.
    Material(MaterialModifier),
    /// Reciprocity beside a material condition.
    Reciprocity,
    /// Free state.
    FreeState,
    /// Statistical tolerance.
    Statistical,
    /// Common zone.
    CommonZone,
    /// Tangent plane.
    TangentPlane,
    /// Each radial element.
    EachRadialElement,
    /// Not convex.
    NotConvex,
    /// Separate requirement: a remark.
    Separate,
}

/// The modifiers by their name in the file.
pub const MODIFIERS: &[(&str, ToleranceModifier)] = &[
    ("COMMON_ZONE", ToleranceModifier::CommonZone),
    ("EACH_RADIAL_ELEMENT", ToleranceModifier::EachRadialElement),
    ("FREE_STATE", ToleranceModifier::FreeState),
    ("LEAST_MATERIAL_REQUIREMENT", ToleranceModifier::Material(MaterialModifier::Least)),
    ("MAXIMUM_MATERIAL_REQUIREMENT", ToleranceModifier::Material(MaterialModifier::Maximum)),
    ("NOT_CONVEX", ToleranceModifier::NotConvex),
    ("RECIPROCITY_REQUIREMENT", ToleranceModifier::Reciprocity),
    ("SEPARATE_REQUIREMENT", ToleranceModifier::Separate),
    ("STATISTICAL_TOLERANCE", ToleranceModifier::Statistical),
    ("TANGENT_PLANE", ToleranceModifier::TangentPlane),
];

/// The shape that the name of a zone form says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneForm {
    /// With a diameter sign.
    Round,
    /// With the sign of a spherical diameter.
    Spherical,
    /// Without a sign.
    Between,
    /// Between two circles or cylinders with one axis, which the kind of the tolerance says already.
    Ring,
}

/// The zone forms by their name in the file.
pub const ZONES: &[(&str, ZoneForm)] = &[
    ("between two coaxial cylinders", ZoneForm::Ring),
    ("between two concentric circles", ZoneForm::Ring),
    ("between two equidistant curves", ZoneForm::Between),
    ("between two equidistant surfaces", ZoneForm::Between),
    ("between two parallel planes", ZoneForm::Between),
    ("cylindrical or circular", ZoneForm::Round),
    ("spherical", ZoneForm::Spherical),
    ("within a circle", ZoneForm::Round),
    ("within a cylinder", ZoneForm::Round),
    ("within a sphere", ZoneForm::Spherical),
];

/// What looks wrong in the file and was kept (REQ-IO.CAD.PMI.TOL-007 and -008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToleranceDoubt {
    /// A value has another length unit than most values of the dimensions.
    UnitNotOfDimensions,
    /// A value has a unit at least a hundred times larger than that of the geometry.
    UnitBeyondPart,
    /// The name of a unit is not known, and it was read by its factor alone.
    UnitByFactor,
    /// A value is below zero.
    NegativeTolerance,
    /// The tolerance is zero, and no material condition adds to it.
    ZeroTolerance,
    /// The file has no zone, so none with a diameter sign, for a tolerance on a round feature.
    NoDiameterSign,
    /// A lower segment allows more than the one above it.
    LowerSegmentLarger,
    /// A tolerance of this kind needs a datum, and the file has none.
    DatumMissing,
    /// The datum system has doubts of its own.
    DatumSystemDoubted,
    /// The file has a text at the tolerance or its feature, which can limit it.
    TextAtFeature,
    /// Another tolerance has the same kind, faces and datums, and nothing ties the two.
    SecondFrameAlike,
    /// A relationship of an unknown name ties the tolerance to another.
    RelationshipUnknown,
    /// The file has a text at a datum of the tolerance, which can limit it.
    TextAtDatum,
    /// The maximum is below the value.
    MaximumBelowTolerance,
    /// The displacement of an unequal zone is larger than the zone.
    DisplacementBeyondZone,
    /// Two lengths of the frame have different units.
    UnitsDiffer,
    /// The text of a callout has another kind, value, sign, modifier or datum.
    DiffersFromCallout,
    /// The text of a callout says something that no tolerance has.
    CalloutSaysMore,
}

impl ToleranceDoubt {
    /// The stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            ToleranceDoubt::UnitNotOfDimensions => "unit_not_of_dimensions",
            ToleranceDoubt::UnitBeyondPart => "unit_beyond_part",
            ToleranceDoubt::UnitByFactor => "unit_by_factor",
            ToleranceDoubt::NegativeTolerance => "negative_tolerance",
            ToleranceDoubt::ZeroTolerance => "zero_tolerance",
            ToleranceDoubt::NoDiameterSign => "no_diameter_sign",
            ToleranceDoubt::LowerSegmentLarger => "lower_segment_larger",
            ToleranceDoubt::DatumMissing => "datum_missing",
            ToleranceDoubt::DatumSystemDoubted => "datum_system_doubted",
            ToleranceDoubt::TextAtFeature => "text_at_feature",
            ToleranceDoubt::SecondFrameAlike => "second_frame_alike",
            ToleranceDoubt::RelationshipUnknown => "relationship_unknown",
            ToleranceDoubt::TextAtDatum => "text_at_datum",
            ToleranceDoubt::MaximumBelowTolerance => "maximum_below_tolerance",
            ToleranceDoubt::DisplacementBeyondZone => "displacement_beyond_zone",
            ToleranceDoubt::UnitsDiffer => "units_differ",
            ToleranceDoubt::DiffersFromCallout => "differs_from_callout",
            ToleranceDoubt::CalloutSaysMore => "callout_says_more",
        }
    }
}

/// What the number of an unequal profile zone means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplacementMeaning {
    /// The part of the zone outside the material.
    Outside,
    /// The shift of the middle of the zone.
    Shift,
}

/// The answers to what the file does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Answers {
    /// Whether datums are taken from the nominal or from the measured features.
    pub component: Option<ReferencedComponent>,
    /// What the number of an unequal zone means.
    pub displacement: Option<DisplacementMeaning>,
}

/// Why a characteristic was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToleranceError {
    /// This has to be answered first.
    Unanswered(Ask),
    /// The datum system of the segment is not in the datums given.
    SystemMissing(u64),
    /// The datums given are those of another file.
    OtherFile,
    /// The model refuses it.
    Model(ModelError),
}

/// A segment of a feature control frame.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedSegment {
    /// The entity number of the tolerance.
    pub entity: u64,
    /// Every member that the file states, except the datums.
    pub segment: CompositeSegment,
    /// The tolerance value, for the whole or per unit.
    pub value: AuthoredValue,
    /// The number of an unequal zone.
    pub displacement: Option<AuthoredValue>,
    /// The entity number of its datum system.
    pub system: Option<u64>,
}

/// A geometric tolerance, with several segments if the file ties them as composite.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedTolerance {
    /// SHA-256 of the file it was read from.
    pub file: Digest,
    /// The entity number of the first segment.
    pub entity: u64,
    /// The ID of its characteristic.
    pub id: CharId,
    /// The kind.
    pub kind: QifKind,
    /// What holds for the whole frame.
    pub definition: Definition,
    /// The segments, top to bottom.
    pub segments: Vec<MappedSegment>,
    /// The toleranced faces and edges by entity number.
    pub faces: Vec<u64>,
    /// Their IDs, as in the characteristic.
    pub features: Vec<RefId>,
    /// What the characteristic has no member for.
    pub remarks: Vec<Remark>,
    /// What has to be asked for.
    pub asks: Vec<Ask>,
    /// What looks wrong.
    pub doubts: Vec<ToleranceDoubt>,
}

impl MappedTolerance {
    /// The characteristic, with the datums of `datums` and the answers put in.
    pub fn characteristic(&self, datums: &DatMapOut, answers: &Answers) -> Result<Characteristic, ToleranceError> {
        if datums.file != self.file {
            return Err(ToleranceError::OtherFile);
        }
        let mut segments = Vec::new();
        for s in &self.segments {
            let mut segment = s.segment.clone();
            if let Some(entity) = s.system {
                let system = system(datums, entity).ok_or(ToleranceError::SystemMissing(entity))?;
                let component = answers.component.ok_or(ToleranceError::Unanswered(Ask::ReferencedComponent))?;
                segment.datums = system.references(component);
            }
            if let Some(d) = &s.displacement {
                let length = Length::new(d.quantity.clone()).map_err(ToleranceError::Model)?;
                match answers.displacement {
                    None => return Err(ToleranceError::Unanswered(Ask::DisplacementMeaning)),
                    Some(DisplacementMeaning::Outside) => segment.outer_disposition = Some(length),
                    Some(DisplacementMeaning::Shift) => segment.unequal_zone = Some(length),
                }
            }
            segments.push(segment);
        }
        let fcf = FeatureControlFrame::new(FcfParts { symbol: self.kind, segments }).map_err(ToleranceError::Model)?;
        let input = CharacteristicInput {
            kind: CharacteristicKind::Qif(self.kind),
            definition: self.definition.clone(),
            what_to_measure: None,
            fcf: Some(fcf),
            dimension: None,
            nominal: None,
            item: Some(Item { features: self.features.clone(), ..Item::default() }),
            measurement: None,
            simultaneous_groups: Vec::new(),
            ext_attrs: Vec::new(),
        };
        Characteristic::new(input.with_id(self.id.clone())).map_err(ToleranceError::Model)
    }
}

fn system(datums: &DatMapOut, entity: u64) -> Option<&MappedSystem> {
    datums.systems.binary_search_by_key(&entity, |s| s.entity).ok().and_then(|i| datums.systems.get(i))
}

/// A tolerance that could not be taken over, or a companion that no tolerance uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedTolerance {
    /// The entity number.
    pub entity: u64,
    /// What it is.
    pub kind: PmiKind,
    /// The entity that is the reason; the item itself if no other is.
    pub because: u64,
    /// The stable reason.
    pub cause: &'static str,
    /// The word or type of the file that has no row in the tables.
    pub name: Option<UntrustedText>,
}

/// Every geometric tolerance of a graph, each list by entity number.
#[derive(Debug, Clone, PartialEq)]
pub struct TolMapOut {
    /// SHA-256 of the file that all of it was read from.
    pub file: Digest,
    /// [`STATE`]: nobody has confirmed any of it.
    pub state: &'static str,
    /// [`INTERPRETATION`] of the tables.
    pub interpretation: &'static str,
    /// The tolerances.
    pub tolerances: Vec<MappedTolerance>,
    /// Tolerances that could not be taken over.
    pub unsupported: Vec<UnsupportedTolerance>,
    /// Zones, forms, projected zones and relationships that no tolerance uses.
    pub unused: Vec<UnsupportedTolerance>,
    /// The callouts that say the same as these tolerances, by the entity number of the property.
    pub callouts: Vec<u64>,
}

fn has(item: &PmiItem, name: &str) -> bool {
    item.types.iter().any(|t| t.as_str() == name)
}

/// The ratio of the units of a tolerance and of the part from which on it is doubted: the metre
/// beside the millimetre, not the inch.
const BEYOND: f64 = 99.0;

/// The items that belong to tolerances.
#[derive(Default)]
struct Companions<'g> {
    /// Tolerance to its zones.
    zones: BTreeMap<u64, Vec<&'g PmiItem>>,
    /// Zone to its projections.
    projections: BTreeMap<u64, Vec<&'g PmiItem>>,
    /// Tolerance or zone to an item about it that the reader does not model.
    unsupported: BTreeMap<u64, &'g PmiItem>,
    /// Composite relationships, from the upper to the lower tolerance and back.
    lower: BTreeMap<u64, BTreeSet<u64>>,
    upper: BTreeMap<u64, BTreeSet<u64>>,
    /// Tolerance to its relationships of another name.
    relations: BTreeMap<u64, Vec<&'g PmiItem>>,
    /// How many values of dimensions and of their limits have each length unit.
    units: BTreeMap<StepLengthUnit, usize>,
    /// The unit that most of them have; none if two are equally frequent.
    unit: Option<StepLengthUnit>,
    /// The datums, and what establishes them, that have a text of the drawing.
    texts_at: BTreeSet<u64>,
    /// The ends of relationships with an unknown name.
    unknown_relations: BTreeSet<u64>,
    /// Everything of the kinds above that is used.
    used: BTreeSet<u64>,
}

/// The direction in which a runout is measured.
const RUNOUT: &str = "RUNOUT_ZONE_DEFINITION";
const RELATION: &str = "GEOMETRIC_TOLERANCE_RELATIONSHIP";

impl<'g> Companions<'g> {
    fn of(graph: &'g PmiGraph, meter: &mut Meter) -> Result<Companions<'g>, PmiError> {
        let mut out = Companions::default();
        let tolerance = |r: &u64| graph.items.get(r).is_some_and(|i| i.kind == PmiKind::Tolerance);
        let zone = |r: &u64| graph.items.get(r).is_some_and(|i| has(i, "TOLERANCE_ZONE"));
        for item in graph.items.values() {
            meter.step(1)?;
            if matches!(item.kind, PmiKind::DimensionRepresentation | PmiKind::ToleranceValue) {
                meter.step(u64::try_from(item.values.len()).unwrap_or(u64::MAX))?;
                let unit = |v: &PmiValue| if let ValueUnit::Length(u) = v.unit { Some(u) } else { None };
                for u in item.values.iter().filter_map(unit) {
                    let n = out.units.entry(u).or_default();
                    *n = n.saturating_add(1);
                }
            }
            let about = matches!(item.kind, PmiKind::ToleranceZone | PmiKind::ToleranceRelation);
            if item.kind == PmiKind::Tolerance || !(about || item.class == PmiClass::Unsupported) {
                continue;
            }
            meter.step(u64::try_from(item.refs.len()).unwrap_or(u64::MAX))?;
            meter.charge(INDEX_COST.saturating_mul(u64::try_from(item.refs.len()).unwrap_or(u64::MAX)))?;
            if item.class == PmiClass::Unsupported {
                for r in item.refs.iter().filter(|r| tolerance(r) || zone(r)) {
                    out.unsupported.entry(*r).or_insert(item);
                    out.used.insert(item.entity);
                }
            } else if has(item, "TOLERANCE_ZONE") {
                for r in item.refs.iter().filter(|r| tolerance(r)) {
                    out.zones.entry(*r).or_default().push(item);
                    out.used.insert(item.entity);
                    out.used.extend(ref_of(own(item, "TOLERANCE_ZONE", 1, ASPECT)));
                }
            } else if item.kind == PmiKind::ToleranceRelation {
                let end = |i| ref_of(param(item, RELATION, i)).filter(|r| tolerance(r));
                let (Some(upper), Some(lower)) = (end(2), end(3)) else { continue };
                out.used.insert(item.entity);
                let name = text_of(param(item, RELATION, 0)).map(raw).unwrap_or_default();
                if name.trim().eq_ignore_ascii_case("composite") {
                    out.lower.entry(upper).or_default().insert(lower);
                    out.upper.entry(lower).or_default().insert(upper);
                    if text_of(param(item, RELATION, 1)).is_none_or(StepText::is_empty) {
                        continue;
                    }
                } else {
                    out.unknown_relations.extend([upper, lower]);
                }
                out.relations.entry(upper).or_default().push(item);
                out.relations.entry(lower).or_default().push(item);
            } else if let Some(z) = zone_of(item) {
                // A projection counts as used only if its zone is that of a tolerance.
                out.projections.entry(z).or_default().push(item);
            }
        }
        let most = out.units.values().copied().max();
        let mut frequent = out.units.iter().filter(|(_, n)| Some(**n) == most).map(|(u, _)| *u);
        out.unit = frequent.next().filter(|_| frequent.next().is_none());
        let zones: BTreeSet<u64> = out.zones.values().flatten().map(|z| z.entity).collect();
        for zone in zones {
            for p in out.projections.get(&zone).into_iter().flatten() {
                meter.step(1)?;
                meter.charge(INDEX_COST.saturating_mul(2))?;
                out.used.insert(p.entity);
                out.used.extend(ref_of(own(p, RUNOUT, 0, 2)).filter(|_| has(p, RUNOUT)));
            }
        }
        Ok(out)
    }
}

/// The datums and datum systems that have a text of the drawing (REQ-IO.CAD.PMI.TOL-016).
fn datums_with_texts(graph: &PmiGraph, datums: &DatMapOut, meter: &mut Meter) -> Result<BTreeSet<u64>, PmiError> {
    let mut out = BTreeSet::new();
    let text = |r: &Remark| matches!(r.what, "text" | "text_on_these_faces");
    for d in &datums.datums {
        meter.step(u64::try_from(d.remarks.len().saturating_add(d.targets.len())).unwrap_or(u64::MAX))?;
        if d.remarks.iter().chain(d.targets.iter().flat_map(|t| &t.remarks)).any(text) {
            meter.charge(INDEX_COST)?;
            out.insert(d.entity);
        }
    }
    for s in &datums.systems {
        let parts = s.boxes.iter().flat_map(|b| {
            // A box says the label of its datum, or those of a common datum.
            let label = b.members.iter().map(|m| m.label.as_str()).collect::<Vec<_>>().join("-");
            let own = b.members.iter().map(|m| (m.entity, m.label.as_str().to_owned()));
            own.chain([(b.entity, label)]).collect::<Vec<_>>()
        });
        let mut any = s.remarks.iter().any(text);
        for (n, label) in parts {
            meter.step(1)?;
            let said = |p: &PmiText| {
                let words = plain(&lines(&p.texts));
                p.texts.is_empty() || !(words.is_empty() || words == label)
            };
            any |= graph.texts.get(&n).is_some_and(|all| all.iter().any(said));
        }
        if any {
            meter.charge(INDEX_COST)?;
            out.insert(s.entity);
        }
    }
    Ok(out)
}

/// The zone that a zone definition is about.
fn zone_of(item: &PmiItem) -> Option<u64> {
    let is = ["PROJECTED_ZONE_DEFINITION", RUNOUT, "TOLERANCE_ZONE_DEFINITION"].iter().any(|n| has(item, n));
    is.then(|| ref_of(own(item, "TOLERANCE_ZONE_DEFINITION", 0, 0))).flatten()
}

/// One tolerance before it is put into a frame.
struct Draft {
    kind: QifKind,
    segment: MappedSegment,
    definition: Definition,
    faces: Vec<u64>,
    remarks: Vec<Remark>,
    doubts: Vec<ToleranceDoubt>,
}

/// The value whose measure `p` refers to.
fn value(item: &PmiItem, p: Option<&Param>) -> Result<AuthoredValue, Refused> {
    let Some(measure) = ref_of(p) else { return refuse(item.entity, "value_missing") };
    match item.values.iter().find(|v| v.measure == measure) {
        Some(v) => authored(v, Family::Linear),
        None => refuse(measure, "value_missing"),
    }
}

fn length(item: &PmiItem, p: Option<&Param>) -> Result<Length, Refused> {
    Length::new(value(item, p)?.quantity).map_err(model(item.entity))
}

fn allows(rule: &SegmentRule, member: &str) -> bool {
    rule.may.contains(&member) || rule.must.contains(&member)
}

/// Sets a member once, if the kind has it.
fn set<T>(
    slot: &mut Option<T>,
    to: T,
    member: &str,
    rule: Option<&SegmentRule>,
    n: u64,
    name: &str,
) -> Result<(), Refused> {
    if rule.is_some_and(|r| !allows(r, member)) {
        return unknown(n, "modifier_not_for_this_tolerance", UntrustedText::new(name));
    }
    match slot.replace(to) {
        None => Ok(()),
        Some(_) => unknown(n, "modifier_conflict", UntrustedText::new(name)),
    }
}

fn modifiers(
    item: &PmiItem,
    rule: &SegmentRule,
    segment: &mut CompositeSegment,
    definition: &mut Definition,
    remarks: &mut Vec<Remark>,
) -> Result<(), Refused> {
    let n = item.entity;
    let list = match param(item, "GEOMETRIC_TOLERANCE_WITH_MODIFIERS", 0) {
        Some(Param::List(list)) => list.as_slice(),
        None if !has(item, "GEOMETRIC_TOLERANCE_WITH_MODIFIERS") => &[],
        _ => return refuse(n, "modifier_unknown"),
    };
    let mut reciprocity = false;
    for p in list {
        let Param::Enum(e) = p else { return refuse(n, "modifier_unknown") };
        let name = e.as_str();
        let Some((_, m)) = MODIFIERS.iter().find(|(k, _)| *k == name) else {
            return unknown(n, "modifier_unknown", UntrustedText::new(name));
        };
        let rule = Some(rule);
        match *m {
            ToleranceModifier::Material(m) => set(&mut segment.material, m, "material", rule, n, name)?,
            ToleranceModifier::TangentPlane => {
                set(&mut segment.tangent_plane, true, "tangent_plane", rule, n, name)?;
            }
            ToleranceModifier::EachRadialElement => {
                set(&mut segment.each_radial_element, true, "each_radial_element", rule, n, name)?;
            }
            ToleranceModifier::NotConvex => set(&mut segment.not_convex, true, "not_convex", rule, n, name)?,
            ToleranceModifier::FreeState => set(&mut definition.free_state, true, "", None, n, name)?,
            ToleranceModifier::Statistical => set(&mut definition.statistical, true, "", None, n, name)?,
            ToleranceModifier::CommonZone => set(&mut definition.common_zone, true, "", None, n, name)?,
            ToleranceModifier::Reciprocity => reciprocity = true,
            ToleranceModifier::Separate => {
                remarks.push(Remark { entity: n, what: "modifier", text: UntrustedText::new(name) });
            }
        }
    }
    if reciprocity {
        segment.material = Some(match segment.material {
            Some(MaterialModifier::Maximum) => MaterialModifier::MaximumRpr,
            Some(MaterialModifier::Least) => MaterialModifier::LeastRpr,
            _ => return unknown(n, "modifier_conflict", UntrustedText::new("RECIPROCITY_REQUIREMENT")),
        });
    }
    if segment.material.is_none() && rule.must.contains(&"material") {
        segment.material = Some(MaterialModifier::None);
    }
    Ok(())
}

/// The value for each length or area of the feature.
fn per_unit(item: &PmiItem, kind: QifKind, tolerance: Length) -> Result<PerUnit, Refused> {
    let n = item.entity;
    let first = length(item, param(item, "GEOMETRIC_TOLERANCE_WITH_DEFINED_UNIT", 0))?;
    let area = "GEOMETRIC_TOLERANCE_WITH_DEFINED_AREA_UNIT";
    if !has(item, area) {
        if kind != QifKind::Straightness {
            return refuse(n, "unit_not_for_this_tolerance");
        }
        return Ok(PerUnit::Length(LengthUnitZone { tolerance, length: first }));
    }
    if kind != QifKind::Flatness {
        return refuse(n, "unit_not_for_this_tolerance");
    }
    let Some(Param::Enum(shape)) = param(item, area, 0) else { return refuse(n, "area_unknown") };
    let second = match param(item, area, 1) {
        None | Some(Param::Unset) => None,
        p => Some(length(item, p)?),
    };
    let patch = match (shape.as_str(), second) {
        ("CIRCULAR", None) => Patch::Circle(first),
        ("SQUARE", None) => Patch::Rectangle(RectanglePatch { length: first.clone(), width: first, orientation: None }),
        ("RECTANGULAR", Some(width)) => Patch::Rectangle(RectanglePatch { length: first, width, orientation: None }),
        (other, _) => return unknown(n, "area_unknown", UntrustedText::new(other)),
    };
    Ok(PerUnit::Area(AreaUnitZone { tolerance, patch }))
}

/// The aspects that bound a zone.
fn boundaries(item: &PmiItem, remarks: &mut Vec<Remark>) {
    let Some(Param::List(list)) = own(item, "TOLERANCE_ZONE_DEFINITION", 1, 0) else { return };
    let all: Vec<String> = list.iter().filter_map(|p| ref_of(Some(p))).map(|r| format!("#{r}")).collect();
    if !all.is_empty() {
        let text = UntrustedText::from_string(all.join(" "));
        remarks.push(Remark { entity: item.entity, what: "zone_boundary", text });
    }
}

/// The form of the only zone, its projection and what it says else.
fn zone<'g>(
    item: &PmiItem,
    graph: &'g PmiGraph,
    with: &Companions<'g>,
    rule: &SegmentRule,
    segment: &mut CompositeSegment,
    remarks: &mut Vec<Remark>,
) -> Result<Option<ZoneForm>, Refused> {
    let zone = match with.zones.get(&item.entity).map(Vec::as_slice) {
        None | Some([]) => None,
        Some([zone]) => Some(*zone),
        Some([_, second, ..]) => return refuse(second.entity, "several_zones"),
    };
    let mut form = None;
    if let Some(zone) = zone {
        usable(zone)?;
        say(zone, "", remarks);
        if let Some(other) = with.unsupported.get(&zone.entity) {
            return unknown(other.entity, "companion_not_supported", types(other));
        }
        let named = ref_of(own(zone, "TOLERANCE_ZONE", 1, ASPECT)).and_then(|f| graph.items.get(&f));
        let named = named.filter(|f| has(f, "TOLERANCE_ZONE_FORM"));
        let Some(name) = named.and_then(|f| text_of(param(f, "TOLERANCE_ZONE_FORM", 0))) else {
            return refuse(zone.entity, "zone_form_unknown");
        };
        let Some((_, f)) = ZONES.iter().find(|(k, _)| *k == word(name)) else {
            return unknown(zone.entity, "zone_form_unknown", name.to_untrusted());
        };
        if rule.zones.is_empty() {
            remarks.push(Remark { entity: zone.entity, what: "zone", text: name.to_untrusted() });
        }
        form = Some(*f);
        let about = with.projections.get(&zone.entity).into_iter().flatten();
        let (runouts, projections): (Vec<_>, Vec<_>) = about.copied().partition(|p: &&PmiItem| has(p, RUNOUT));
        for r in runouts {
            usable(r)?;
            boundaries(r, remarks);
            let Some(direction) = ref_of(own(r, RUNOUT, 0, 2)) else {
                // One exporter writes it so on every round zone.
                remarks.push(Remark {
                    entity: r.entity,
                    what: "runout_direction",
                    text: UntrustedText::new("not given"),
                });
                continue;
            };
            let angle = graph.items.get(&direction);
            let Some(angle) = angle.filter(|a| has(a, "RUNOUT_ZONE_ORIENTATION")) else {
                return unknown(r.entity, "companion_not_supported", types(r));
            };
            usable(angle)?;
            let value = |v: &PmiValue| format!("{} {}", v.lexeme.as_deref().unwrap_or("-"), v.unit.as_str());
            let values: Vec<String> = angle.values.iter().map(value).collect();
            let text = UntrustedText::from_string(values.join(" "));
            remarks.push(Remark { entity: angle.entity, what: "runout_direction", text });
        }
        match projections.as_slice() {
            [] => {}
            [p] => {
                usable(p)?;
                boundaries(p, remarks);
                if !has(p, "PROJECTED_ZONE_DEFINITION") {
                    return unknown(p.entity, "companion_not_supported", types(p));
                }
                if !allows(rule, "projected_zone") {
                    return unknown(p.entity, "modifier_not_for_this_tolerance", types(p));
                }
                segment.projected_zone = Some(length(p, own(p, "PROJECTED_ZONE_DEFINITION", 1, 2))?);
                if let Some(end) = ref_of(own(p, "PROJECTED_ZONE_DEFINITION", 0, 2)) {
                    let text = UntrustedText::from_string(format!("#{end}"));
                    remarks.push(Remark { entity: p.entity, what: "projection_end", text });
                }
            }
            [_, second, ..] => return refuse(second.entity, "several_zones"),
        }
    }
    let shape = |name: &str| rule.zones.iter().any(|(s, _)| *s == name);
    segment.zone_shape = match form {
        _ if rule.zones.is_empty() => None,
        Some(ZoneForm::Round) if shape("diametrical") => Some(ZoneShape::Diametrical(ZoneDetail::default())),
        Some(ZoneForm::Spherical) if shape("spherical") => Some(ZoneShape::Spherical(SphericalZone::default())),
        Some(ZoneForm::Between) | None if shape("planar") => Some(ZoneShape::Planar(ZoneDetail::default())),
        Some(ZoneForm::Between) | None => Some(ZoneShape::NonDiametrical(ZoneDetail::default())),
        Some(_) => return refuse(item.entity, "zone_not_for_this_tolerance"),
    };
    Ok(form)
}

/// The datum system that a tolerance names.
fn datum_system(graph: &PmiGraph, item: &PmiItem, datums: &DatMapOut) -> Result<Option<u64>, Refused> {
    let n = item.entity;
    let list = match param(item, "GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE", 0) {
        Some(p) => Some(p),
        // The types that need a datum have the attribute after their own.
        None => match item.raw.as_slice() {
            [(_, p)] => p.get(4),
            _ => None,
        },
    };
    let entity = match list {
        None if has(item, "GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE") => return refuse(n, "datum_system_unknown"),
        None => return Ok(None),
        Some(Param::List(list)) => match list.as_slice() {
            [Param::Ref(r), ..] if graph.items.get(r).is_some_and(|i| i.kind != PmiKind::DatumSystem) => {
                // Older files name the datum references one by one.
                return unknown(*r, "datum_system_unknown", graph.items.get(r).map_or_else(|| types(item), types));
            }
            [Param::Ref(r)] => *r,
            [_, _, ..] => return refuse(n, "several_datum_systems"),
            _ => return refuse(n, "datum_system_unknown"),
        },
        Some(_) => return refuse(n, "datum_system_unknown"),
    };
    if system(datums, entity).is_some() {
        return Ok(Some(entity));
    }
    let known = datums.unsupported.iter().any(|u| u.entity == entity);
    refuse(entity, if known { "datum_system_unsupported" } else { "datum_system_unknown" })
}

fn draft<'g>(
    graph: &'g PmiGraph,
    with: &Companions<'g>,
    datums: &DatMapOut,
    item: &PmiItem,
    lower: bool,
    about: About,
) -> Result<Draft, Refused> {
    usable(item)?;
    let n = item.entity;
    if let Some(other) = with.unsupported.get(&n) {
        return unknown(other.entity, "companion_not_supported", types(other));
    }
    let Some((_, kind)) = KINDS.iter().find(|(k, _)| has(item, k)) else {
        return unknown(n, "kind_unknown", types(item));
    };
    let kind = *kind;
    let Some(rule) = segment_rule(kind, lower) else { return refuse(n, "no_composite_of_this_kind") };

    let base = "GEOMETRIC_TOLERANCE";
    let target = ref_of(own(item, base, 3, 0));
    let aspect = target.and_then(|t| graph.items.get(&t));
    let Some(aspect) = aspect else { return refuse(target.unwrap_or(n), "target_is_no_feature") };
    about.modelled(graph)?;
    if let Some(&gap) = item.link_gaps.iter().find(|g| item.links.binary_search(g).is_err()) {
        return refuse(gap, "no_geometry");
    }
    let mut remarks = about.remarks;
    let mut faces = Vec::new();
    for &l in &item.links {
        if item.link_gaps.binary_search(&l).is_ok() {
            let text = UntrustedText::from_string(format!("#{l}"));
            remarks.push(Remark { entity: l, what: "other_geometry", text });
        } else {
            faces.push(l);
        }
    }
    if faces.is_empty() {
        return refuse(item.link_gaps.first().copied().unwrap_or(n), "no_geometry");
    }
    let said = |i| text_of(own(item, base, i, 0)).filter(|t| !t.is_empty());
    for (what, t) in [("name", said(0)), ("description", said(1))] {
        remarks.extend(t.map(|t| Remark { entity: n, what, text: t.to_untrusted() }));
    }
    for v in &item.values {
        remarks.extend(v.name.as_ref().map(|t| Remark { entity: v.measure, what: "name", text: t.to_untrusted() }));
    }
    tie_remarks(&item.notes, &mut remarks);
    for q in item.notes.iter().filter(|q| is_qualifier(q)) {
        let text = q.text.as_ref().map_or_else(|| joined(&q.types), StepText::to_untrusted);
        remarks.push(Remark { entity: q.entity, what: "qualifier", text });
    }
    if aspect.kind == PmiKind::Dimension {
        remarks.push(Remark { entity: aspect.entity, what: "dimension", text: types(aspect) });
    }
    for r in with.relations.get(&n).into_iter().flatten() {
        let end = |i| ref_of(param(r, RELATION, i)).unwrap_or(0);
        let name = text_of(param(r, RELATION, 0)).map(raw).unwrap_or_default();
        let description = text_of(param(r, RELATION, 1)).filter(|t| !t.is_empty());
        let description = description.map_or_else(String::new, |t| format!(": {}", raw(t)));
        let text = UntrustedText::from_string(format!("#{} to #{} {name}{description}", end(2), end(3)));
        remarks.push(Remark { entity: r.entity, what: "relationship", text });
    }

    let mut segment = CompositeSegment::default();
    let mut definition = Definition::default();
    let magnitude = value(item, own(item, base, 2, 0))?;
    let magnitude_measure = ref_of(own(item, base, 2, 0)).unwrap_or(n);
    let tolerance = Length::new(magnitude.quantity.clone()).map_err(model(n))?;
    if has(item, "GEOMETRIC_TOLERANCE_WITH_DEFINED_UNIT") || has(item, "GEOMETRIC_TOLERANCE_WITH_DEFINED_AREA_UNIT") {
        segment.per_unit = Some(per_unit(item, kind, tolerance)?);
    } else {
        segment.tolerance = Some(tolerance);
    }
    modifiers(item, &rule, &mut segment, &mut definition, &mut remarks)?;
    let form = zone(item, graph, with, &rule, &mut segment, &mut remarks)?;
    if has(item, "GEOMETRIC_TOLERANCE_WITH_MAXIMUM_TOLERANCE") {
        if !allows(&rule, "max_tolerance") {
            return unknown(n, "modifier_not_for_this_tolerance", types(item));
        }
        let max = length(item, param(item, "GEOMETRIC_TOLERANCE_WITH_MAXIMUM_TOLERANCE", 0))?;
        segment.max_tolerance = Some(max);
    }
    let unequal = "UNEQUALLY_DISPOSED_GEOMETRIC_TOLERANCE";
    let displacement = match has(item, unequal) {
        true if !allows(&rule, "outer_disposition") || !allows(&rule, "unequal_zone") => {
            return unknown(n, "modifier_not_for_this_tolerance", UntrustedText::new(unequal));
        }
        true => Some(value(item, param(item, unequal, 0))?),
        false => None,
    };
    for &entity in &about.around {
        // A member of a group does not make the whole group all around.
        if entity == aspect.entity && allows(&rule, "extent") {
            segment.extent = Some(Extent::Known(ExtentValue::AllAround));
        } else {
            remarks.push(Remark { entity, what: "all_around", text: UntrustedText::new("ALL_AROUND_SHAPE_ASPECT") });
        }
    }
    let system_entity = datum_system(graph, item, datums)?;

    let mut doubts = Vec::new();
    if about.has_text {
        doubts.push(ToleranceDoubt::TextAtFeature);
    }
    let projections =
        || with.zones.get(&n).into_iter().flatten().filter_map(|z| with.projections.get(&z.entity)).flatten();
    for v in item.values.iter().chain(projections().flat_map(|p| &p.values)) {
        if let ValueUnit::Length(u) = v.unit {
            if !with.units.is_empty() && with.unit != Some(u) {
                doubts.push(ToleranceDoubt::UnitNotOfDimensions);
            }
            let body = graph.body_units.iter().map(|b| b.factor_m()).reduce(f64::max);
            if body.is_some_and(|b| u.factor_m() > BEYOND * b) {
                doubts.push(ToleranceDoubt::UnitBeyondPart);
            }
        }
        if v.unit_entity.is_some_and(|u| graph.guessed_units.contains(&u)) {
            doubts.push(ToleranceDoubt::UnitByFactor);
        }
        // A displacement can go into the material.
        let sign = v.lexeme.as_ref().is_some_and(|l| l.starts_with('-'));
        if sign && displacement.is_none() {
            doubts.push(ToleranceDoubt::NegativeTolerance);
        }
        let zero = v.lexeme.as_ref().is_some_and(|l| l.parse() == Ok(0.0f64));
        if zero && displacement.is_none() && v.measure != magnitude_measure {
            doubts.push(ToleranceDoubt::ZeroTolerance);
        }
    }
    if magnitude.quantity.si() < 0.0 {
        doubts.push(ToleranceDoubt::NegativeTolerance);
    }
    let conditioned = segment.material.is_some_and(|m| m != MaterialModifier::None);
    if magnitude.quantity.si() == 0.0 && !conditioned {
        doubts.push(ToleranceDoubt::ZeroTolerance);
    }
    let sign = matches!(
        kind,
        QifKind::Position
            | QifKind::Coaxiality
            | QifKind::Concentricity
            | QifKind::Angularity
            | QifKind::Parallelism
            | QifKind::Perpendicularity
            | QifKind::Straightness
    );
    if sign && form.is_none() && faces.iter().any(|f| graph.radii.contains_key(f)) {
        doubts.push(ToleranceDoubt::NoDiameterSign);
    }
    let needs_datum = matches!(
        kind,
        QifKind::Angularity
            | QifKind::Parallelism
            | QifKind::Perpendicularity
            | QifKind::Coaxiality
            | QifKind::Concentricity
            | QifKind::Symmetry
            | QifKind::CircularRunout
            | QifKind::TotalRunout
    );
    match system_entity.and_then(|s| system(datums, s)) {
        None if needs_datum => doubts.push(ToleranceDoubt::DatumMissing),
        Some(s) => {
            if !s.doubts.is_empty() {
                doubts.push(ToleranceDoubt::DatumSystemDoubted);
            }
            let named = s.boxes.iter().flat_map(|b| &b.members).map(|m| m.datum);
            if named.chain([s.entity]).any(|n| with.texts_at.contains(&n)) {
                doubts.push(ToleranceDoubt::TextAtDatum);
            }
        }
        None => {}
    }
    if with.unknown_relations.contains(&n) {
        doubts.push(ToleranceDoubt::RelationshipUnknown);
    }
    let whole = magnitude.quantity.si().abs();
    if segment.max_tolerance.as_ref().is_some_and(|m| m.quantity().si() < whole) {
        doubts.push(ToleranceDoubt::MaximumBelowTolerance);
    }
    if displacement.as_ref().is_some_and(|d| d.quantity.si().abs() > whole * (1.0 + 1e-9)) {
        doubts.push(ToleranceDoubt::DisplacementBeyondZone);
    }
    let first = magnitude.quantity.unit();
    let lengths = item.values.iter().chain(projections().flat_map(|p| &p.values));
    if lengths.filter(|v| matches!(v.unit, ValueUnit::Length(_))).any(|v| unit_of(v.unit) != Some(first)) {
        doubts.push(ToleranceDoubt::UnitsDiffer);
    }
    let segment = MappedSegment { entity: n, segment, value: magnitude, displacement, system: system_entity };
    Ok(Draft { kind, segment, definition, faces, remarks, doubts })
}

/// Puts the drafts of a frame together, top to bottom. The model has to accept it with every answer.
fn frame(drafts: Vec<Draft>, datums: &DatMapOut, file: &Digest) -> Result<MappedTolerance, Refused> {
    let mut drafts = drafts.into_iter();
    let Some(first) = drafts.next() else { return refuse(0, "no_segment") };
    let n = first.segment.entity;
    let features: Option<Vec<RefId>> = first.faces.iter().map(|&f| RefId::parse(&entity_id(file, f))).collect();
    let (Some(features), Some(id)) = (features, CharId::parse(&entity_id(file, n))) else {
        return refuse(n, "identity");
    };
    let mut out = MappedTolerance {
        file: *file,
        entity: n,
        id,
        kind: first.kind,
        definition: first.definition,
        segments: vec![first.segment],
        faces: first.faces,
        features,
        remarks: first.remarks,
        asks: Vec::new(),
        doubts: first.doubts,
    };
    for d in drafts {
        let entity = d.segment.entity;
        if d.kind != out.kind || d.faces != out.faces {
            return refuse(entity, "composite_unlike");
        }
        if d.definition != out.definition {
            return refuse(entity, "modifier_conflict");
        }
        let above = out.segments.last().map(|s| s.value.quantity.si());
        if above.is_some_and(|a| a < d.segment.value.quantity.si()) {
            out.doubts.push(ToleranceDoubt::LowerSegmentLarger);
        }
        out.segments.push(d.segment);
        out.remarks.extend(d.remarks);
        out.doubts.extend(d.doubts);
    }
    out.doubts.sort_unstable();
    out.doubts.dedup();
    if out.segments.iter().any(|s| s.system.is_some()) {
        out.asks.push(Ask::ReferencedComponent);
    }
    if out.segments.iter().any(|s| s.displacement.is_some()) {
        out.asks.push(Ask::DisplacementMeaning);
    }
    for meaning in [DisplacementMeaning::Outside, DisplacementMeaning::Shift] {
        let answers = Answers { component: Some(ReferencedComponent::Actual), displacement: Some(meaning) };
        match out.characteristic(datums, &answers) {
            Ok(_) => {}
            Err(ToleranceError::Model(e)) => return Err(model(n)(e)),
            Err(ToleranceError::SystemMissing(s)) => return refuse(s, "datum_system_unknown"),
            Err(ToleranceError::Unanswered(_)) => return refuse(n, "unanswered"),
            Err(ToleranceError::OtherFile) => return refuse(n, "datums_of_another_file"),
        }
    }
    Ok(out)
}

/// Charges what a tolerance and its companions can add to the result.
fn charge(item: &PmiItem, with: &Companions<'_>, datums: &DatMapOut, meter: &mut Meter) -> Result<(), PmiError> {
    let links = u64::try_from(item.links.len()).unwrap_or(u64::MAX);
    meter.step(links)?;
    meter.charge(DIMENSION_COST.saturating_add(FACE_COST.saturating_mul(links)))?;
    charge_texts(item, meter)?;
    let zones = with.zones.get(&item.entity).into_iter().flatten();
    for z in zones {
        charge_texts(z, meter)?;
        with.projections.get(&z.entity).into_iter().flatten().try_for_each(|p| charge_texts(p, meter))?;
        if let Some(u) = with.unsupported.get(&z.entity) {
            charge_texts(u, meter)?;
        }
    }
    with.relations.get(&item.entity).into_iter().flatten().try_for_each(|r| charge_texts(r, meter))?;
    if let Some(u) = with.unsupported.get(&item.entity) {
        charge_texts(u, meter)?;
    }
    // Its datum system is built and thrown away to try it.
    let systems = item.refs.iter().filter_map(|r| system(datums, *r));
    for m in systems.flat_map(|s| &s.boxes).map(|b| b.members.len()) {
        meter.step(u64::try_from(m).unwrap_or(u64::MAX))?;
    }
    Ok(())
}

/// Doubts tolerances of one kind on the same faces to the same datums. A drawing has one frame, or
/// one that the file ties as composite.
fn alike(all: &mut [MappedTolerance], datums: &DatMapOut, meter: &mut Meter) -> Result<(), PmiError> {
    let mut by_place: BTreeMap<(&str, &[u64], String), Vec<usize>> = BTreeMap::new();
    for (i, t) in all.iter().enumerate() {
        let Some(first) = t.segments.first().filter(|s| s.segment.per_unit.is_none()) else { continue };
        let boxes = first.system.and_then(|s| system(datums, s)).map(|s| s.boxes.as_slice()).unwrap_or_default();
        let one = |m: &BoxMember| format!("#{}{:?}", m.datum, m.modifiers);
        let place = |b: &DatumBox| format!("{:?} {}", b.reduced, b.members.iter().map(one).collect::<String>());
        let s = &first.segment;
        let shape = (s.tangent_plane, s.each_radial_element, s.not_convex);
        let place = format!("{:?} {shape:?} {}", t.definition, boxes.iter().map(place).collect::<Vec<_>>().join("|"));
        meter.step(u64::try_from(t.faces.len()).unwrap_or(u64::MAX))?;
        meter.charge(INDEX_COST.saturating_add(u64::try_from(place.len()).unwrap_or(u64::MAX)))?;
        by_place.entry((t.kind.as_str(), &t.faces, place)).or_default().push(i);
    }
    let twice: BTreeSet<usize> = by_place.into_values().filter(|l| l.len() > 1).flatten().collect();
    for (_, t) in all.iter_mut().enumerate().filter(|(i, _)| twice.contains(i)) {
        t.doubts.push(ToleranceDoubt::SecondFrameAlike);
    }
    Ok(())
}

/// The tolerances tied to `start` as composite, from top to bottom, and whether that is a chain.
fn chain(start: u64, with: &Companions<'_>, meter: &mut Meter) -> Result<(Vec<u64>, bool), PmiError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut clear = true;
    let mut todo = vec![start];
    while let Some(n) = todo.pop() {
        meter.step(1)?;
        if !seen.insert(n) {
            clear = false;
            continue;
        }
        meter.charge(INDEX_COST)?;
        out.push(n);
        let below = with.lower.get(&n);
        clear &= below.is_none_or(|l| l.len() <= 1) && with.upper.get(&n).is_none_or(|u| u.len() <= 1);
        todo.extend(below.into_iter().flatten());
    }
    Ok((out, clear))
}

/// Maps every geometric tolerance of `graph` within the default bounds. `datums` and `file` are
/// those of the same graph.
pub fn map_tolerances(graph: &PmiGraph, datums: &DatMapOut, file: &Digest) -> Result<TolMapOut, PmiError> {
    map_tolerances_with(graph, datums, file, &PmiOptions::default())
}

/// Maps every geometric tolerance of `graph`. The result is charged to `max_alloc_bytes` before it
/// is made (REQ-IO.CAD.PMI.TOL-011).
pub fn map_tolerances_with(
    graph: &PmiGraph,
    datums: &DatMapOut,
    file: &Digest,
    opts: &PmiOptions,
) -> Result<TolMapOut, PmiError> {
    let mut meter = Meter::new(opts);
    let mut with = Companions::of(graph, &mut meter)?;
    with.texts_at = datums_with_texts(graph, datums, &mut meter)?;
    let by_face = FaceTexts::of(graph, &mut meter)?;
    let mut tolerances = Vec::new();
    let mut unsupported: BTreeMap<u64, UnsupportedTolerance> = BTreeMap::new();
    let mut done: BTreeSet<u64> = BTreeSet::new();
    let mut report = |entity: u64, r: Refused| {
        let Refused { because, cause, name } = r;
        let kind = PmiKind::Tolerance;
        unsupported.entry(entity).or_insert(UnsupportedTolerance { entity, kind, because, cause, name });
    };
    let all = || graph.items.values().filter(|i| i.kind == PmiKind::Tolerance);
    // First from the top of each frame, then what is left of rings.
    let tops = all().filter(|i| !with.upper.contains_key(&i.entity));
    for item in tops.chain(all()) {
        if done.contains(&item.entity) {
            continue;
        }
        let (parts, clear) = chain(item.entity, &with, &mut meter)?;
        done.extend(&parts);
        if !clear || with.upper.contains_key(&item.entity) {
            for p in parts {
                report(p, Refused { because: item.entity, cause: "composite_unclear", name: None });
            }
            continue;
        }
        let mut drafts = Vec::new();
        let mut failed = None;
        for (i, p) in parts.iter().filter_map(|p| graph.items.get(p)).enumerate() {
            charge(p, &with, datums, &mut meter)?;
            let target = ref_of(own(p, "GEOMETRIC_TOLERANCE", 3, 0));
            let mut about = About::of(graph, p.entity, target.as_slice(), &mut meter)?;
            about.has_text |= by_face.tell(graph, &p.links, &mut meter, &mut about.remarks)?;
            match draft(graph, &with, datums, p, i > 0, about) {
                Ok(d) => drafts.push(d),
                Err(r) => {
                    failed = Some((p.entity, r));
                    break;
                }
            }
        }
        let failed = match failed {
            Some(f) => f,
            None => match frame(drafts, datums, file) {
                Ok(t) => {
                    tolerances.push(t);
                    continue;
                }
                Err(r) => (item.entity, r),
            },
        };
        let (at, r) = failed;
        report(at, r);
        for p in parts {
            report(p, Refused { because: at, cause: "composite_part_unsupported", name: None });
        }
    }
    tolerances.sort_by_key(|t| t.entity);
    alike(&mut tolerances, datums, &mut meter)?;

    let mut unused = Vec::new();
    let zone_like = |i: &PmiItem| {
        matches!(i.kind, PmiKind::ToleranceZone | PmiKind::ToleranceRelation)
            || (i.class == PmiClass::Unsupported && i.types.iter().any(|t| t.as_str().split('_').any(|w| w == "ZONE")))
    };
    for item in graph.items.values().filter(|i| zone_like(i) && !with.used.contains(&i.entity)) {
        charge_texts(item, &mut meter)?;
        meter.charge(DIMENSION_COST)?;
        let (entity, kind) = (item.entity, item.kind);
        let r = usable(item).err().unwrap_or(Refused { because: entity, cause: "no_tolerance", name: None });
        unused.push(UnsupportedTolerance { entity, kind, because: r.because, cause: r.cause, name: r.name });
    }
    let unsupported = unsupported.into_values().collect();
    let mut out = TolMapOut {
        file: *file,
        state: STATE,
        interpretation: INTERPRETATION,
        tolerances,
        unsupported,
        unused,
        callouts: Vec::new(),
    };
    callouts::tolerances(graph, datums, &mut out, &mut meter)?;
    for t in &mut out.tolerances {
        t.doubts.sort_unstable();
        t.doubts.dedup();
    }
    Ok(out)
}
