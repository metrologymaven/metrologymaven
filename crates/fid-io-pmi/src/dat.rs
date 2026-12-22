//! Datums, datum targets and datum systems of a [`PmiGraph`] (spec node `IO.CAD.PMI.DAT`).
//!
//! [`map_datums`] lists every datum with what establishes it and every datum system with its
//! boxes, as the file has them, and names every other datum item with the reason. What a modifier
//! means is not decided here. The tables are provisional ([`INTERPRETATION`]).

use crate::callouts::{self, raw};
use crate::dim::{
    authored, charge_texts, counted, entity_id, is_qualifier, joined, model, number, param, product, ref_of, refuse,
    text_of, texts_of, tie_remarks, types, unit_of, unknown, word, Ask, AuthoredValue, Refused, Remark, DIMENSION_COST,
    FACE_COST, INTERPRETATION, STATE,
};
use crate::names::{MODIFIER_WITH_VALUE, SIZE_AND_DATUM};
use crate::read::Meter;
use crate::texts::FaceTexts;
use crate::{PmiClass, PmiError, PmiGraph, PmiItem, PmiKind, PmiOptions, INDEX_COST};
use fid_gdt::chars::model::enums::{
    DegreeOfFreedom, DiameterModifier, MaterialModifier, PrecedenceRank, ReducedDatum, ReferencedComponent,
    SectionModifier,
};
use fid_gdt::chars::model::fcf::{
    CompoundDatum, CompoundMember, DatumPrecedence, DatumReference, DatumTarget, DatumUse, SimulatorSize,
};
use fid_gdt::chars::model::{BasicSize, DatumRefLabel, Family, Length};
use fid_gdt::drf::datum::{DatumLabel, DatumTargetRef, TargetKind};
use fid_io_reg::UntrustedText;
use fid_io_step::{Param, StepText};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::mem::discriminant;

/// Bytes charged for a datum in a box of a system, with its modifiers.
pub const MEMBER_COST: u64 = 2048;

/// A modifier of a datum in a datum system.
#[derive(Debug, Clone, PartialEq)]
pub enum DatumModifier {
    /// Material boundary.
    Material(MaterialModifier),
    /// Cross section.
    Section(SectionModifier),
    /// The simpler geometry that is used.
    Reduced(ReducedDatum),
    /// Which diameter of a thread.
    Diameter(DiameterModifier),
    /// A degree of freedom that is constrained.
    Freedom(DegreeOfFreedom),
    /// The simulator has the basic size.
    Basic,
    /// Contacting feature.
    ContactingFeature,
    /// Variable distance.
    DistanceVariable,
    /// Translation.
    Translation,
    /// Only the orientation is constrained.
    Orientation,
    /// A projected datum, with its length.
    Projected(Length),
}

/// The modifiers without a value by their name in the file.
pub const MODIFIERS: &[(&str, DatumModifier)] = &[
    ("ANY_CROSS_SECTION", DatumModifier::Section(SectionModifier::Acs)),
    ("ANY_LONGITUDINAL_SECTION", DatumModifier::Section(SectionModifier::Als)),
    ("BASIC", DatumModifier::Basic),
    ("CONTACTING_FEATURE", DatumModifier::ContactingFeature),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_U", DatumModifier::Freedom(DegreeOfFreedom::U)),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_V", DatumModifier::Freedom(DegreeOfFreedom::V)),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_W", DatumModifier::Freedom(DegreeOfFreedom::W)),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_X", DatumModifier::Freedom(DegreeOfFreedom::X)),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_Y", DatumModifier::Freedom(DegreeOfFreedom::Y)),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_Z", DatumModifier::Freedom(DegreeOfFreedom::Z)),
    ("DISTANCE_VARIABLE", DatumModifier::DistanceVariable),
    ("LEAST_MATERIAL_REQUIREMENT", DatumModifier::Material(MaterialModifier::Least)),
    ("LINE", DatumModifier::Reduced(ReducedDatum::Sl)),
    ("MAJOR_DIAMETER", DatumModifier::Diameter(DiameterModifier::Md)),
    ("MAXIMUM_MATERIAL_REQUIREMENT", DatumModifier::Material(MaterialModifier::Maximum)),
    ("MINOR_DIAMETER", DatumModifier::Diameter(DiameterModifier::Ld)),
    ("ORIENTATION", DatumModifier::Orientation),
    ("PITCH_DIAMETER", DatumModifier::Diameter(DiameterModifier::Pd)),
    ("PLANE", DatumModifier::Reduced(ReducedDatum::Pl)),
    ("POINT", DatumModifier::Reduced(ReducedDatum::Pt)),
    ("TRANSLATION", DatumModifier::Translation),
];

/// The forms of a datum target by their name in the file, each with the names of its sizes.
pub const FORMS: &[(&str, TargetKind, &[&str])] = &[
    ("area", TargetKind::Area, &[]),
    ("circle", TargetKind::Area, &["target diameter"]),
    ("line", TargetKind::Line, &["target length"]),
    ("point", TargetKind::Point, &[]),
    ("rectangle", TargetKind::Area, &["target length", "target width"]),
];

const RANKS: [PrecedenceRank; 5] = [
    PrecedenceRank::Primary,
    PrecedenceRank::Secondary,
    PrecedenceRank::Tertiary,
    PrecedenceRank::Quaternary,
    PrecedenceRank::Quinary,
];

/// What looks wrong in the file and was kept (REQ-IO.CAD.PMI.DAT-008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DatumDoubt {
    /// Two datums of the file have this label.
    LabelOfTwoDatums,
    /// Nothing establishes the datum.
    NoFeature,
    /// The datum has more than one datum feature.
    SeveralFeatures,
    /// A feature of the datum is that of another datum too.
    FeatureOfTwoDatums,
    /// The file ties faces to the datum itself that are not those of its feature.
    FacesBesideFeature,
    /// A datum feature, or a part of it, leads to no face or edge.
    FeatureWithoutFace,
    /// A target of the datum is unsupported, so the ones listed are not all.
    TargetUnsupported,
    /// Two targets of the datum have one number.
    TargetNumberTwice,
    /// All or a part of what a target lies on leads to no face or edge.
    TargetWithoutFace,
    /// A target that is no area of a face has no position.
    TargetWithoutPosition,
    /// A size of the form of the target is not given.
    SizeMissing,
    /// The name of a unit is not known, and it was read by its factor alone.
    UnitByFactor,
    /// The position is in another representation context than the geometry of the part.
    PositionInOtherContext,
    /// A size is zero or less.
    SizeNotPositive,
    /// A system names one datum twice.
    DatumTwice,
    /// A face belongs to another datum too.
    FaceOfTwoDatums,
    /// A feature or a datum belongs to another product than what names it.
    OtherProduct,
    /// The text of a callout has another label.
    DiffersFromCallout,
}

impl DatumDoubt {
    /// The stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            DatumDoubt::LabelOfTwoDatums => "label_of_two_datums",
            DatumDoubt::NoFeature => "no_feature",
            DatumDoubt::SeveralFeatures => "several_features",
            DatumDoubt::FeatureOfTwoDatums => "feature_of_two_datums",
            DatumDoubt::FacesBesideFeature => "faces_beside_feature",
            DatumDoubt::FeatureWithoutFace => "feature_without_face",
            DatumDoubt::TargetUnsupported => "target_unsupported",
            DatumDoubt::TargetNumberTwice => "target_number_twice",
            DatumDoubt::TargetWithoutFace => "target_without_face",
            DatumDoubt::TargetWithoutPosition => "target_without_position",
            DatumDoubt::SizeMissing => "size_missing",
            DatumDoubt::UnitByFactor => "unit_by_factor",
            DatumDoubt::PositionInOtherContext => "position_in_other_context",
            DatumDoubt::SizeNotPositive => "size_not_positive",
            DatumDoubt::DatumTwice => "datum_twice",
            DatumDoubt::FaceOfTwoDatums => "face_of_two_datums",
            DatumDoubt::OtherProduct => "other_product",
            DatumDoubt::DiffersFromCallout => "differs_from_callout",
        }
    }
}

/// A datum feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatumFeature {
    /// The entity number.
    pub entity: u64,
    /// Its faces and edges by entity number.
    pub faces: Vec<u64>,
}

/// The position of a datum target.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetPlacement {
    /// The entity number.
    pub entity: u64,
    /// The representation context it is given in.
    pub context: Option<u64>,
    /// The coordinates of its point.
    pub point: [AuthoredValue; 3],
    /// The direction of its axis as the file spells it.
    pub axis: Option<[Box<str>; 3]>,
    /// Its reference direction as the file spells it.
    pub ref_direction: Option<[Box<str>; 3]>,
}

/// A datum target.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedTarget {
    /// The entity number.
    pub entity: u64,
    /// Label and number, kind, and the ID of the target as its geometry.
    pub target: DatumTargetRef,
    /// Its form, one of [`FORMS`].
    pub form: &'static str,
    /// Its sizes by their name in [`FORMS`], in that order.
    pub sizes: Vec<(&'static str, AuthoredValue)>,
    /// Its position.
    pub placement: Option<TargetPlacement>,
    /// The faces and edges it lies on, by entity number.
    pub faces: Vec<u64>,
    /// What this type has no member for.
    pub remarks: Vec<Remark>,
    /// What looks wrong.
    pub doubts: Vec<DatumDoubt>,
}

/// A datum with what establishes it.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedDatum {
    /// The entity number.
    pub entity: u64,
    /// The label.
    pub label: DatumLabel,
    /// The faces and edges that the file ties to the datum itself, except those of its features
    /// and targets.
    pub faces: Vec<u64>,
    /// The datum features.
    pub features: Vec<DatumFeature>,
    /// The datum targets.
    pub targets: Vec<MappedTarget>,
    /// What this type has no member for.
    pub remarks: Vec<Remark>,
    /// What looks wrong.
    pub doubts: Vec<DatumDoubt>,
}

/// A datum in a box.
#[derive(Debug, Clone, PartialEq)]
pub struct BoxMember {
    /// The entity that refers to the datum: the box, or the element of a common datum.
    pub entity: u64,
    /// The entity number of the datum.
    pub datum: u64,
    /// Its label.
    pub label: DatumRefLabel,
    /// Its modifiers in the order of the file.
    pub modifiers: Vec<DatumModifier>,
}

/// A box of a datum system.
#[derive(Debug, Clone, PartialEq)]
pub struct DatumBox {
    /// The entity number.
    pub entity: u64,
    /// Its place in the system.
    pub rank: PrecedenceRank,
    /// One datum, or the two or more of a common datum, in the order of the file.
    pub members: Vec<BoxMember>,
    /// The simpler geometry that a common datum as a whole is reduced to.
    pub reduced: Option<ReducedDatum>,
}

/// A datum system (datum reference frame).
#[derive(Debug, Clone, PartialEq)]
pub struct MappedSystem {
    /// The entity number.
    pub entity: u64,
    /// Its boxes in order.
    pub boxes: Vec<DatumBox>,
    /// What this type has no member for.
    pub remarks: Vec<Remark>,
    /// What has to be asked for.
    pub asks: Vec<Ask>,
    /// What looks wrong.
    pub doubts: Vec<DatumDoubt>,
}

impl MappedSystem {
    /// The datum references of a tolerance frame. The file does not say whether the datums are
    /// taken from the nominal or from the measured features, so the caller does
    /// (REQ-IO.CAD.PMI.DAT-006).
    pub fn references(&self, component: ReferencedComponent) -> Vec<DatumReference> {
        let one = |b: &DatumBox| {
            let datum = match b.members.as_slice() {
                [m] => DatumTarget::Datum(m.as_use(component)),
                members => DatumTarget::Compound(CompoundDatum {
                    members: members.iter().map(|m| CompoundMember::Datum(m.as_use(component))).collect(),
                    reduced: b.reduced,
                }),
            };
            DatumReference { precedence: DatumPrecedence::Known(b.rank), datum }
        };
        self.boxes.iter().map(one).collect()
    }
}

impl BoxMember {
    fn as_use(&self, component: ReferencedComponent) -> DatumUse {
        let mut u = DatumUse {
            label: self.label.clone(),
            material: MaterialModifier::None,
            component,
            size_characteristic: None,
            algorithm: None,
            simulator_size: None,
            translation: None,
            degrees_of_freedom: Vec::new(),
            iso_degrees_of_freedom: Vec::new(),
            projected: None,
            diameter: None,
            section: None,
            contacting_feature: None,
            distance_variable: None,
            fixed: None,
            reduced: None,
            constrain_orientation: None,
            constrain_subsequent: None,
        };
        for m in &self.modifiers {
            match m {
                DatumModifier::Material(m) => u.material = *m,
                DatumModifier::Section(s) => u.section = Some(*s),
                DatumModifier::Reduced(r) => u.reduced = Some(*r),
                DatumModifier::Diameter(d) => u.diameter = Some(*d),
                DatumModifier::Freedom(f) => u.degrees_of_freedom.push(*f),
                DatumModifier::Basic => u.simulator_size = Some(SimulatorSize::Basic(BasicSize)),
                DatumModifier::ContactingFeature => u.contacting_feature = Some(true),
                DatumModifier::DistanceVariable => u.distance_variable = Some(true),
                DatumModifier::Translation => u.translation = Some(true),
                DatumModifier::Orientation => u.constrain_orientation = Some(true),
                DatumModifier::Projected(l) => u.projected = Some(l.clone()),
            }
        }
        u
    }
}

/// A datum, feature, target, system or reference that could not be taken over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedDatum {
    /// The entity number.
    pub entity: u64,
    /// What it is.
    pub kind: PmiKind,
    /// The entity that is the reason; the item itself if no other is.
    pub because: u64,
    /// The stable reason.
    pub cause: &'static str,
    /// The label, if it is a datum that has one.
    pub label: Option<UntrustedText>,
    /// The word or type of the file that has no row in the tables.
    pub name: Option<UntrustedText>,
}

/// Every datum item of a graph, each list by entity number.
#[derive(Debug, Clone, PartialEq)]
pub struct DatMapOut {
    /// SHA-256 of the file that all of it was read from.
    pub file: Digest,
    /// [`STATE`]: nobody has confirmed any of it.
    pub state: &'static str,
    /// [`INTERPRETATION`] of the tables.
    pub interpretation: &'static str,
    /// The datums.
    pub datums: Vec<MappedDatum>,
    /// The datum systems.
    pub systems: Vec<MappedSystem>,
    /// What could not be taken over.
    pub unsupported: Vec<UnsupportedDatum>,
    /// The callouts that have the labels of these datums, by the entity number of the property.
    pub callouts: Vec<u64>,
}

fn is_size_feature(item: &PmiItem) -> bool {
    item.types.iter().any(|t| t.as_str() == SIZE_AND_DATUM)
}

fn is_datum_item(item: &PmiItem) -> bool {
    match item.kind {
        PmiKind::DatumFeature
        | PmiKind::Datum
        | PmiKind::DatumTarget
        | PmiKind::DatumSystem
        | PmiKind::DatumReference => true,
        PmiKind::Tolerance => false,
        // A size that is a datum feature as well. The dimensions list it too.
        PmiKind::Dimension => is_size_feature(item),
        _ => {
            item.class == PmiClass::Unsupported
                && item.types.iter().any(|t| t.as_str().split('_').any(|w| w == "DATUM"))
        }
    }
}

/// Attribute `i` that `part` declares. An instance of one part has the `inherited` ones before it.
pub(crate) fn own<'a>(item: &'a PmiItem, part: &str, i: usize, inherited: usize) -> Option<&'a Param> {
    match item.raw.as_slice() {
        [(_, p)] => p.get(i.checked_add(inherited)?),
        _ => param(item, part, i),
    }
}

/// Attributes of a shape aspect before those of its subtypes.
pub(crate) const ASPECT: usize = 4;

/// An item that can be used as it is: of a known type, and with nothing undefined.
pub(crate) fn usable(item: &PmiItem) -> Result<(), Refused> {
    if item.class != PmiClass::Semantic {
        return unknown(item.entity, "type_not_supported", types(item));
    }
    counted(item)?;
    match item.link_unresolved.first() {
        Some(&missing) => refuse(missing, "reference_undefined"),
        None => Ok(()),
    }
}

/// The texts that the file ties to an item, except `known`, such as the label of a datum.
/// They were charged with the item.
fn drawing_texts(graph: &PmiGraph, item: &PmiItem, known: &str, out: &mut Vec<Remark>) {
    let mut all = Vec::new();
    let mut meter = Meter::new(&PmiOptions::default());
    if texts_of(graph, item.entity, &mut meter, &mut all).is_ok() {
        out.extend(all.into_iter().filter(|r| r.text != UntrustedText::new(known)));
    }
}

/// Whether an item belongs to another product than `product`.
fn is_elsewhere(graph: &PmiGraph, item: &PmiItem, owner: Option<u64>) -> bool {
    owner.is_some() && product(graph, item).is_some_and(|p| Some(p) != owner)
}

/// Name and description of a shape aspect, except empty ones and `known`.
pub(crate) fn say(item: &PmiItem, known: &str, out: &mut Vec<Remark>) {
    for (i, what) in ["name", "description"].into_iter().enumerate() {
        if let Some(t) = text_of(own(item, "SHAPE_ASPECT", i, 0)).filter(|t| !t.is_empty() && word(t) != known) {
            out.push(Remark { entity: item.entity, what, text: t.to_untrusted() });
        }
    }
}

/// The relationships that lead to an item or give it no geometry, as far as they say something.
fn relationships(item: &PmiItem, out: &mut Vec<Remark>) {
    for r in &item.relations {
        let usual = |t: &&StepText| !matches!(word(t).as_str(), "datum feature" | "datum target");
        let texts = [("name", r.name.as_ref()), ("description", r.description.as_ref().filter(usual))];
        if !r.followed {
            let said: Vec<String> = texts.iter().filter_map(|(_, t)| t.map(|t| format!(" {}", raw(t)))).collect();
            let text = UntrustedText::from_string(format!("#{} to #{}{}", r.relating, r.related, said.concat()));
            out.push(Remark { entity: r.entity, what: "relationship", text });
            continue;
        }
        for (what, t) in texts {
            out.extend(t.map(|t| Remark { entity: r.entity, what, text: t.to_untrusted() }));
        }
    }
}

/// Whether something the item stands on leads to no geometry.
fn has_gap(item: &PmiItem) -> bool {
    item.link_gaps.iter().any(|g| item.links.binary_search(g).is_err())
}

/// The faces and edges of an item. Other geometry becomes a remark.
fn faces(item: &PmiItem, out: &mut Vec<Remark>) -> Vec<u64> {
    let (other, faces): (Vec<u64>, Vec<u64>) = item.links.iter().partition(|l| item.link_gaps.binary_search(l).is_ok());
    out.extend(other.into_iter().map(|entity| Remark {
        entity,
        what: "other_geometry",
        text: UntrustedText::from_string(format!("#{entity}")),
    }));
    faces
}

fn target(
    graph: &PmiGraph,
    item: &PmiItem,
    label: &DatumLabel,
    owners: &[u64],
    file: &Digest,
) -> Result<MappedTarget, Refused> {
    usable(item)?;
    let n = item.entity;
    if let [_, second, ..] = owners {
        return refuse(*second, "target_of_two_datums");
    }
    let Some(form) = text_of(own(item, "SHAPE_ASPECT", 1, 0)) else { return refuse(n, "target_form_unknown") };
    let Some((form, kind, names)) = FORMS.iter().find(|(f, ..)| *f == word(form)) else {
        return unknown(n, "target_form_unknown", form.to_untrusted());
    };
    let Some(digits) = text_of(own(item, "DATUM_TARGET", 0, ASPECT)) else {
        return refuse(n, "target_number_unknown");
    };
    // Digits only: a letter would become part of the label.
    let number_text = Some(word(digits)).filter(|d| d.bytes().all(|b| b.is_ascii_digit()));
    let id = format!("{label}{}", number_text.unwrap_or_default());
    let Ok(target) = DatumTargetRef::new(&id, kind.as_str(), &entity_id(file, n)) else {
        return unknown(n, "target_number_unknown", digits.to_untrusted());
    };

    let mut remarks = Vec::new();
    let mut doubts = Vec::new();
    say(item, form, &mut remarks);
    drawing_texts(graph, item, "", &mut remarks);
    relationships(item, &mut remarks);
    let mut found: BTreeMap<usize, AuthoredValue> = BTreeMap::new();
    for v in &item.values {
        let name = v.name.as_ref().map(word);
        let Some(i) = names.iter().position(|s| name.as_deref() == Some(s)) else {
            let name = v.name.as_ref().map_or_else(|| UntrustedText::new(""), StepText::to_untrusted);
            return unknown(v.measure, "target_size_unknown", name);
        };
        let value = authored(v, Family::Linear)?;
        if value.quantity.si() <= 0.0 {
            doubts.push(DatumDoubt::SizeNotPositive);
        }
        if found.insert(i, value).is_some() {
            return refuse(v.measure, "several_values");
        }
    }
    tie_remarks(&item.notes, &mut remarks);
    for n in item.notes.iter().filter(|n| n.measure.is_none() || is_qualifier(n)) {
        let text = match (&n.name, &n.text) {
            (None, None) => joined(&n.types),
            (Some(t), None) | (None, Some(t)) => t.to_untrusted(),
            (Some(name), Some(t)) => UntrustedText::from_string(format!("{}: {}", raw(name), raw(t))),
        };
        let what = if n.measure.is_some() { "qualifier" } else { "other_geometry" };
        remarks.push(Remark { entity: n.entity, what, text });
    }
    // Only the usual name, or none, makes a placement the position of the target.
    let (positions, others): (Vec<_>, Vec<_>) =
        item.placements.iter().partition(|p| p.name.as_ref().is_none_or(|t| word(t) == "orientation"));
    for p in others {
        let text = p.name.as_ref().map_or_else(|| UntrustedText::new(""), StepText::to_untrusted);
        remarks.push(Remark { entity: p.entity, what: "placement", text });
    }
    let placement = match positions.as_slice() {
        [] => None,
        [p] => {
            let Some(unit) = unit_of(p.unit) else { return refuse(p.entity, "unit_unresolved") };
            let [x, y, z] = &p.location;
            let point = [number(x, unit, p.entity)?, number(y, unit, p.entity)?, number(z, unit, p.entity)?];
            let (axis, ref_direction) = (p.axis.clone(), p.ref_direction.clone());
            if p.unit_ctx.is_none_or(|c| !graph.body_contexts.contains(&c)) && !graph.body_contexts.is_empty() {
                doubts.push(DatumDoubt::PositionInOtherContext);
            }
            Some(TargetPlacement { entity: p.entity, context: p.unit_ctx, point, axis, ref_direction })
        }
        [_, second, ..] => return refuse(second.entity, "several_positions"),
    };
    // The shape of an area is that of its faces. Any other form is its position with its sizes, or
    // else the geometry that the file ties to it.
    if placement.is_some() && *form != "area" {
        if let Some(name) = (0..names.len()).find(|i| !found.contains_key(i)).and_then(|i| names.get(i)) {
            return unknown(n, "target_size_missing", UntrustedText::new(name));
        }
    } else if item.links.is_empty() {
        return refuse(n, "no_geometry");
    }
    let faces = faces(item, &mut remarks);
    if (faces.is_empty() && placement.is_some()) || has_gap(item) {
        doubts.push(DatumDoubt::TargetWithoutFace);
    }
    if placement.is_none() && *form != "area" {
        doubts.push(DatumDoubt::TargetWithoutPosition);
    }
    if found.len() < names.len() {
        doubts.push(DatumDoubt::SizeMissing);
    }
    let mut units = item.values.iter().filter_map(|v| v.unit_entity).chain(placement.iter().filter_map(|p| p.context));
    if units.any(|u| graph.guessed_units.contains(&u)) {
        doubts.push(DatumDoubt::UnitByFactor);
    }
    doubts.sort_unstable();
    doubts.dedup();
    let sizes = found.into_iter().filter_map(|(i, v)| names.get(i).map(|n| (*n, v))).collect();
    Ok(MappedTarget { entity: n, target, form, sizes, placement, faces, remarks, doubts })
}

/// The label of a datum as the file has it.
fn label_of(item: &PmiItem) -> Option<&StepText> {
    if item.kind != PmiKind::Datum {
        return None;
    }
    text_of(own(item, "DATUM", 0, ASPECT))
}

/// Collects the unsupported items, each once.
type Refusals = BTreeMap<u64, UnsupportedDatum>;

fn report(out: &mut Refusals, item: &PmiItem, r: Refused) {
    let Refused { because, cause, name } = r;
    let kind = item.kind;
    let label = label_of(item).map(StepText::to_untrusted);
    out.entry(item.entity).or_insert(UnsupportedDatum { entity: item.entity, kind, because, cause, label, name });
}

fn datum(
    graph: &PmiGraph,
    file: &Digest,
    item: &PmiItem,
    owners: &BTreeMap<u64, Vec<u64>>,
    refused: &mut Refusals,
) -> Result<MappedDatum, Refused> {
    if item.class != PmiClass::Semantic {
        return unknown(item.entity, "type_not_supported", types(item));
    }
    counted(item)?;
    // What is undefined below a target is the fault of that target alone.
    let parts = || item.defined_by.iter().filter_map(|p| graph.items.get(p));
    let of_target =
        |m: &u64| parts().any(|p| p.kind == PmiKind::DatumTarget && p.link_unresolved.binary_search(m).is_ok());
    if let Some(&missing) = item.link_unresolved.iter().find(|m| !of_target(m)) {
        return refuse(missing, "reference_undefined");
    }
    let n = item.entity;
    let Some(text) = label_of(item) else { return refuse(n, "label_unknown") };
    let Ok(label) = DatumLabel::parse(&word(text)) else {
        return unknown(n, "label_unknown", text.to_untrusted());
    };
    let mut out = MappedDatum {
        entity: n,
        label,
        faces: Vec::new(),
        features: Vec::new(),
        targets: Vec::new(),
        remarks: Vec::new(),
        doubts: Vec::new(),
    };
    say(item, out.label.as_str(), &mut out.remarks);
    drawing_texts(graph, item, out.label.as_str(), &mut out.remarks);
    if parts().any(|p| is_elsewhere(graph, p, product(graph, item))) {
        out.doubts.push(DatumDoubt::OtherProduct);
    }
    relationships(item, &mut out.remarks);
    // The links of a datum are its own and those of its parts.
    out.faces = faces(item, &mut Vec::new());
    out.faces.retain(|f| !parts().any(|p| p.links.binary_search(f).is_ok()));
    // Whatever establishes the datum has to be known before a target of it is reported.
    let mut targets = Vec::new();
    for &by in &item.defined_by {
        let Some(part) = graph.items.get(&by) else { return refuse(by, "feature_unknown") };
        if part.kind == PmiKind::DatumTarget {
            targets.push(part);
        } else if part.kind == PmiKind::DatumFeature || is_size_feature(part) {
            usable(part)?;
            say(part, out.label.as_str(), &mut out.remarks);
            drawing_texts(graph, part, out.label.as_str(), &mut out.remarks);
            relationships(part, &mut out.remarks);
            if owners.get(&by).is_some_and(|o| o.len() > 1) {
                out.doubts.push(DatumDoubt::FeatureOfTwoDatums);
            }
            let faces = faces(part, &mut out.remarks);
            // Some exporters tie the face to the datum and leave the feature without one.
            if (faces.is_empty() && out.faces.is_empty()) || (!faces.is_empty() && has_gap(part)) {
                out.doubts.push(DatumDoubt::FeatureWithoutFace);
            }
            out.features.push(DatumFeature { entity: by, faces });
        } else {
            return unknown(by, "feature_unknown", types(part));
        }
    }
    for part in targets {
        let owners = owners.get(&part.entity).map(Vec::as_slice).unwrap_or_default();
        match target(graph, part, &out.label, owners, file) {
            Ok(t) => out.targets.push(t),
            Err(r) => {
                out.doubts.push(DatumDoubt::TargetUnsupported);
                report(refused, part, r);
            }
        }
    }
    if item.defined_by.is_empty() {
        out.doubts.push(DatumDoubt::NoFeature);
    }
    if !out.faces.is_empty() && out.features.iter().any(|f| !f.faces.is_empty()) {
        out.doubts.push(DatumDoubt::FacesBesideFeature);
    }
    if out.features.len() > 1 {
        out.doubts.push(DatumDoubt::SeveralFeatures);
    }
    let mut ids: Vec<&str> = out.targets.iter().map(|t| t.target.id()).collect();
    ids.sort_unstable();
    if ids.windows(2).any(|w| w.first() == w.last()) {
        out.doubts.push(DatumDoubt::TargetNumberTwice);
    }
    out.doubts.sort_unstable();
    out.doubts.dedup();
    Ok(out)
}

/// One modifier, whose way to be written depends on whether it has a value.
fn modifier(graph: &PmiGraph, n: u64, p: &Param) -> Result<DatumModifier, Refused> {
    let simple = |p: &Param| match p {
        Param::Enum(e) => match MODIFIERS.iter().find(|(name, _)| *name == e.as_str()) {
            Some((_, m)) => Ok(m.clone()),
            None => unknown(n, "modifier_unknown", UntrustedText::new(e.as_str())),
        },
        _ => refuse(n, "modifier_unknown"),
    };
    match p {
        // One exporter writes the type, another leaves it out.
        Param::Typed(t, inner) if t.as_str() == "SIMPLE_DATUM_REFERENCE_MODIFIER" => simple(inner),
        Param::Typed(t, _) => unknown(n, "modifier_unknown", UntrustedText::new(t.as_str())),
        Param::Ref(r) => {
            let Some(item) = graph.items.get(r) else { return refuse(*r, "modifier_unknown") };
            usable(item)?;
            match param(item, MODIFIER_WITH_VALUE, 0) {
                Some(Param::Enum(e)) if e.as_str() == "PROJECTED" => {}
                Some(Param::Enum(e)) => return unknown(*r, "modifier_unknown", UntrustedText::new(e.as_str())),
                _ => return unknown(*r, "modifier_unknown", types(item)),
            }
            let [value] = item.values.as_slice() else { return refuse(*r, "modifier_without_value") };
            let length = Length::new(authored(value, Family::Linear)?.quantity).map_err(model(*r))?;
            Ok(DatumModifier::Projected(length))
        }
        p => simple(p),
    }
}

fn modifiers(graph: &PmiGraph, item: &PmiItem) -> Result<Vec<DatumModifier>, Refused> {
    let n = item.entity;
    let list = match own(item, "GENERAL_DATUM_REFERENCE", 1, ASPECT) {
        // The attribute is there and says that there are none.
        Some(Param::Unset) if item.raw.len() > 1 || item.raw.iter().all(|(_, p)| p.len() == ASPECT + 2) => {
            return Ok(Vec::new())
        }
        None | Some(Param::Unset) => return refuse(n, "reference_incomplete"),
        Some(Param::List(list)) => list,
        Some(_) => return refuse(n, "modifier_unknown"),
    };
    let mut out: Vec<DatumModifier> = Vec::new();
    for p in list {
        let m = modifier(graph, n, p)?;
        // Degrees of freedom add up; any other member has room for one.
        let same = |o: &DatumModifier| match (o, &m) {
            (DatumModifier::Freedom(a), DatumModifier::Freedom(b)) => a == b,
            (a, b) => discriminant(a) == discriminant(b),
        };
        if out.iter().any(same) {
            return refuse(n, "modifier_conflict");
        }
        out.push(m);
    }
    Ok(out)
}

/// The labels of the datums that were taken over, and whether another datum has the same.
type Labels = BTreeMap<u64, (DatumRefLabel, bool)>;

fn member(graph: &PmiGraph, labels: &Labels, item: &PmiItem) -> Result<BoxMember, Refused> {
    let n = item.entity;
    let Some(datum) = ref_of(own(item, "GENERAL_DATUM_REFERENCE", 0, ASPECT)) else {
        return refuse(n, "datum_unknown");
    };
    let Some((label, _)) = labels.get(&datum) else {
        let is_datum = graph.items.get(&datum).is_some_and(|d| d.kind == PmiKind::Datum);
        return refuse(datum, if is_datum { "datum_unsupported" } else { "datum_unknown" });
    };
    Ok(BoxMember { entity: n, datum, label: label.clone(), modifiers: modifiers(graph, item)? })
}

/// The item that `p` refers to, which must be of type `name`.
fn part<'g>(graph: &'g PmiGraph, n: u64, p: &Param, name: &str) -> Result<&'g PmiItem, Refused> {
    let Param::Ref(r) = p else { return refuse(n, "system_incomplete") };
    let Some(item) = graph.items.get(r) else { return refuse(*r, "reference_unknown") };
    usable(item)?;
    if !item.types.iter().any(|t| t.as_str() == name) {
        return unknown(*r, "reference_unknown", types(item));
    }
    Ok(item)
}

/// The datums of a common datum.
fn common(p: Option<&Param>) -> Option<&[Param]> {
    match p {
        Some(Param::Typed(t, list)) if t.as_str() == "COMMON_DATUM_LIST" => common(Some(list)),
        Some(Param::List(list)) => Some(list),
        _ => None,
    }
}

fn system(graph: &PmiGraph, labels: &Labels, item: &PmiItem) -> Result<MappedSystem, Refused> {
    usable(item)?;
    let n = item.entity;
    let list = match own(item, "DATUM_SYSTEM", 0, ASPECT) {
        Some(Param::List(list)) if !list.is_empty() => list,
        _ => return refuse(n, "system_incomplete"),
    };
    if list.len() > RANKS.len() {
        return refuse(n, "too_many_datums");
    }
    let mut out = MappedSystem {
        entity: n,
        boxes: Vec::new(),
        remarks: Vec::new(),
        asks: vec![Ask::ReferencedComponent],
        doubts: Vec::new(),
    };
    say(item, "", &mut out.remarks);
    drawing_texts(graph, item, "", &mut out.remarks);
    for (p, rank) in list.iter().zip(RANKS) {
        let b = part(graph, n, p, "DATUM_REFERENCE_COMPARTMENT")?;
        say(b, "", &mut out.remarks);
        let mut reduced = None;
        let members = match common(own(b, "GENERAL_DATUM_REFERENCE", 0, ASPECT)) {
            None => vec![member(graph, labels, b)?],
            Some([]) | Some([_]) => return refuse(b.entity, "system_incomplete"),
            Some(elements) => {
                for m in modifiers(graph, b)? {
                    match m {
                        DatumModifier::Reduced(r) => reduced = Some(r),
                        _ => return refuse(b.entity, "modifier_on_common_datum"),
                    }
                }
                let one = |p: &Param| {
                    let e = part(graph, b.entity, p, "DATUM_REFERENCE_ELEMENT")?;
                    say(e, "", &mut out.remarks);
                    member(graph, labels, e)
                };
                elements.iter().map(one).collect::<Result<_, _>>()?
            }
        };
        out.boxes.push(DatumBox { entity: b.entity, rank, members, reduced });
    }
    let mut datums: Vec<u64> = out.boxes.iter().flat_map(|b| &b.members).map(|m| m.datum).collect();
    if datums.iter().any(|d| labels.get(d).is_some_and(|(_, twice)| *twice)) {
        out.doubts.push(DatumDoubt::LabelOfTwoDatums);
    }
    datums.sort_unstable();
    if datums.windows(2).any(|w| w.first() == w.last()) {
        out.doubts.push(DatumDoubt::DatumTwice);
    }
    let boxes = out.boxes.iter().map(|b| b.entity);
    let members = out.boxes.iter().flat_map(|b| &b.members).flat_map(|m| [m.entity, m.datum]);
    let named: Vec<&PmiItem> = boxes.chain(members).filter_map(|n| graph.items.get(&n)).collect();
    if named.iter().any(|i| is_elsewhere(graph, i, product(graph, item))) {
        out.doubts.push(DatumDoubt::OtherProduct);
    }
    // The lengths of projected modifiers, which are entities of their own.
    for i in named.into_iter().filter(|i| i.kind == PmiKind::DatumReference) {
        let Some(Param::List(list)) = own(i, "GENERAL_DATUM_REFERENCE", 1, ASPECT) else { continue };
        for v in list.iter().filter_map(|p| graph.items.get(&ref_of(Some(p))?)).flat_map(|m| &m.values) {
            if v.unit_entity.is_some_and(|u| graph.guessed_units.contains(&u)) {
                out.doubts.push(DatumDoubt::UnitByFactor);
            }
            if authored(v, Family::Linear).is_ok_and(|v| v.quantity.si() <= 0.0) {
                out.doubts.push(DatumDoubt::SizeNotPositive);
            }
        }
    }
    out.doubts.sort_unstable();
    out.doubts.dedup();
    Ok(out)
}

/// What stands in the attributes of an item that name its parts: the features and targets of a
/// datum, the boxes of a system, the elements and modifiers of a box.
fn parts_of(item: &PmiItem, meter: &mut Meter) -> Result<Vec<u64>, PmiError> {
    let mut out = Vec::new();
    let mut todo: Vec<&Param> = match item.kind {
        PmiKind::Datum => {
            meter.step(u64::try_from(item.defined_by.len()).unwrap_or(u64::MAX))?;
            return Ok(item.defined_by.clone());
        }
        PmiKind::DatumSystem => own(item, "DATUM_SYSTEM", 0, ASPECT).into_iter().collect(),
        PmiKind::DatumReference => {
            [0, 1].into_iter().filter_map(|i| own(item, "GENERAL_DATUM_REFERENCE", i, ASPECT)).collect()
        }
        _ => Vec::new(),
    };
    while let Some(p) = todo.pop() {
        meter.step(1)?;
        match p {
            Param::Ref(r) => out.push(*r),
            Param::Typed(_, inner) => todo.push(inner),
            Param::List(list) => todo.extend(list),
            _ => {}
        }
    }
    Ok(out)
}

/// Which items belong to a listed datum or system, and which to one that was refused.
#[derive(Default)]
struct Parts {
    listed: BTreeMap<u64, ()>,
    refused: BTreeMap<u64, u64>,
}

impl Parts {
    /// Marks the references below `item`; `refused` if it is. Each is visited once for each mark.
    fn mark(&mut self, graph: &PmiGraph, item: &PmiItem, refused: bool, meter: &mut Meter) -> Result<(), PmiError> {
        let mut todo = vec![item];
        while let Some(at) = todo.pop() {
            meter.step(1)?;
            for p in parts_of(at, meter)? {
                let Some(part) = graph.items.get(&p) else { continue };
                // A system has references, a datum has features and targets.
                if (part.kind == PmiKind::DatumReference) == (item.kind == PmiKind::Datum) || !is_datum_item(part) {
                    continue;
                }
                let new = if refused {
                    self.refused.insert(p, item.entity).is_none()
                } else {
                    self.listed.insert(p, ()).is_none()
                };
                if new {
                    meter.charge(INDEX_COST)?;
                    todo.push(part);
                }
            }
        }
        Ok(())
    }
}

/// Charges what an item can add to a result.
fn charge(graph: &PmiGraph, item: &PmiItem, meter: &mut Meter) -> Result<(), PmiError> {
    // The texts of the item are copied into its remarks.
    texts_of(graph, item.entity, meter, &mut Vec::new())?;
    let links = u64::try_from(item.links.len()).unwrap_or(u64::MAX);
    meter.step(links)?;
    meter.charge(DIMENSION_COST.saturating_add(FACE_COST.saturating_mul(links)))?;
    charge_texts(item, meter)
}

/// Charges the boxes and elements of a system.
fn charge_system(graph: &PmiGraph, item: &PmiItem, meter: &mut Meter) -> Result<(), PmiError> {
    charge(graph, item, meter)?;
    let lists = |i: &PmiItem| -> u64 {
        let size = |p: &Param| match common(Some(p)) {
            Some(l) => u64::try_from(l.len()).unwrap_or(u64::MAX),
            None => 1,
        };
        i.raw.iter().flat_map(|(_, p)| p).fold(0, |a, p| a.saturating_add(size(p)))
    };
    // An entity that stands as a modifier.
    let with_modifiers = |i: &PmiItem, meter: &mut Meter| -> Result<(), PmiError> {
        charge(graph, i, meter)?;
        meter.charge(MEMBER_COST.saturating_mul(lists(i)))?;
        let Some(Param::List(list)) = own(i, "GENERAL_DATUM_REFERENCE", 1, ASPECT) else { return Ok(()) };
        for m in list {
            meter.step(1)?;
            if let Some(m) = ref_of(Some(m)).and_then(|m| graph.items.get(&m)) {
                charge(graph, m, meter)?;
            }
        }
        Ok(())
    };
    // More boxes than ranks are refused before any is read.
    let boxes = match own(item, "DATUM_SYSTEM", 0, ASPECT) {
        Some(Param::List(list)) if list.len() <= RANKS.len() => list.as_slice(),
        _ => &[],
    };
    for b in boxes.iter().filter_map(|p| graph.items.get(&ref_of(Some(p))?)) {
        with_modifiers(b, meter)?;
        for e in common(own(b, "GENERAL_DATUM_REFERENCE", 0, ASPECT)).unwrap_or_default() {
            meter.step(1)?;
            if let Some(e) = ref_of(Some(e)).and_then(|e| graph.items.get(&e)) {
                with_modifiers(e, meter)?;
            }
        }
    }
    Ok(())
}

/// Maps every datum item of `graph` within the default bounds. `file` is the SHA-256 of the file
/// the graph was read from.
pub fn map_datums(graph: &PmiGraph, file: &Digest) -> Result<DatMapOut, PmiError> {
    map_datums_with(graph, file, &PmiOptions::default())
}

/// Maps every datum item of `graph`. The result is charged to `max_alloc_bytes` before it is made
/// (REQ-IO.CAD.PMI.DAT-010).
pub fn map_datums_with(graph: &PmiGraph, file: &Digest, opts: &PmiOptions) -> Result<DatMapOut, PmiError> {
    let mut meter = Meter::new(opts);
    let items = |kind: PmiKind| graph.items.values().filter(move |i| i.kind == kind);
    let mut refused = Refusals::new();
    let mut parts = Parts::default();

    let mut owners: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for item in items(PmiKind::Datum) {
        charge(graph, item, &mut meter)?;
        for by in &item.defined_by {
            meter.charge(INDEX_COST)?;
            owners.entry(*by).or_default().push(item.entity);
            if let Some(part) = graph.items.get(by) {
                charge(graph, part, &mut meter)?;
            }
        }
    }
    let mut datums: Vec<MappedDatum> = Vec::new();
    for item in items(PmiKind::Datum) {
        match datum(graph, file, item, &owners, &mut refused) {
            Ok(d) => datums.push(d),
            Err(r) => report(&mut refused, item, r),
        }
    }
    let by_face = FaceTexts::of(graph, &mut meter)?;
    for d in &mut datums {
        let mut faces: Vec<u64> = d.features.iter().flat_map(|f| &f.faces).chain(&d.faces).copied().collect();
        faces.sort_unstable();
        faces.dedup();
        by_face.tell(graph, &faces, &mut meter, &mut d.remarks)?;
    }
    let mut on_face: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (i, d) in datums.iter().enumerate() {
        for f in d.features.iter().flat_map(|f| &f.faces).chain(&d.faces) {
            meter.charge(INDEX_COST)?;
            let on = on_face.entry(*f).or_default();
            if on.last() != Some(&i) {
                on.push(i);
            }
        }
    }
    let shared: BTreeSet<usize> = on_face.into_values().filter(|on| on.len() > 1).flatten().collect();
    for i in shared {
        if let Some(d) = datums.get_mut(i).filter(|d| !d.doubts.contains(&DatumDoubt::FeatureOfTwoDatums)) {
            d.doubts.push(DatumDoubt::FaceOfTwoDatums);
            d.doubts.sort_unstable();
        }
    }
    // The labels of all datums, also of those that were refused.
    let mut uses: BTreeMap<String, u32> = BTreeMap::new();
    for label in items(PmiKind::Datum).filter_map(label_of) {
        let n = uses.entry(word(label)).or_default();
        *n = n.saturating_add(1);
    }
    let mut labels = Labels::new();
    for d in &mut datums {
        let twice = uses.get(d.label.as_str()).is_some_and(|n| *n > 1);
        if twice {
            d.doubts.insert(0, DatumDoubt::LabelOfTwoDatums);
        }
        if let Ok(label) = DatumRefLabel::parse(d.label.as_str()) {
            labels.insert(d.entity, (label, twice));
        }
    }

    let mut systems = Vec::new();
    for item in items(PmiKind::DatumSystem) {
        charge_system(graph, item, &mut meter)?;
        match system(graph, &labels, item) {
            Ok(s) => systems.push(s),
            Err(r) => report(&mut refused, item, r),
        }
    }

    // Everything else belongs to one of these, or is reported (REQ-IO.CAD.PMI.DAT-007).
    for item in items(PmiKind::Datum).chain(items(PmiKind::DatumSystem)) {
        parts.mark(graph, item, refused.contains_key(&item.entity), &mut meter)?;
    }
    for item in graph.items.values().filter(|i| is_datum_item(i)) {
        if matches!(item.kind, PmiKind::Datum | PmiKind::DatumSystem) || refused.contains_key(&item.entity) {
            continue;
        }
        if parts.listed.contains_key(&item.entity) {
            continue;
        }
        charge(graph, item, &mut meter)?;
        let cause = match item.kind {
            PmiKind::DatumFeature | PmiKind::Dimension => "feature_without_datum",
            PmiKind::DatumTarget => "target_without_datum",
            _ => "reference_without_system",
        };
        let r = match (usable(item), parts.refused.get(&item.entity)) {
            (Err(r), _) => r,
            (_, Some(&owner)) => Refused { because: owner, cause: "owner_unsupported", name: None },
            _ => Refused { because: item.entity, cause, name: None },
        };
        report(&mut refused, item, r);
    }
    let unsupported = refused.into_values().collect();
    let mut out = DatMapOut {
        file: *file,
        state: STATE,
        interpretation: INTERPRETATION,
        datums,
        systems,
        unsupported,
        callouts: Vec::new(),
    };
    callouts::datums(graph, &mut out, &mut meter)?;
    Ok(out)
}
