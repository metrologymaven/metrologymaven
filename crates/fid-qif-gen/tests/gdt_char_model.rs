//! The characteristic model of `fid-gdt` (spec node GDT.CHAR.MODEL.TYPES: AC-1, REQ-001 and
//! REQ-002) against the pinned QIF 3.0 schema. These tests are here because only a tool may read
//! the schema: a crate of a lower layer may not depend on this one, not even in its tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_gdt::chars::model::charac::{
    AngleLimits, DimensionModifiers, Item, LengthLimits, LimitsAndFits, Measurement, Nominal, UserUnitTarget,
};
use fid_gdt::chars::model::enums::QIF_ENUMS;
use fid_gdt::chars::model::fcf::{
    max_segments, segment_rule, CompoundDatum, DatumUse, MeasuredDatum, RectanglePatch, SphericalZone, ZoneDetail,
    MAX_DATUMS, MAX_DEGREES_OF_FREEDOM,
};
use fid_gdt::chars::model::{json_schema, CompositeSegment, Definition, Family, FeatureControlFrame, QifKind, Wire};
use fid_qif_gen::counts::QIF3_NS;
use fid_qif_gen::flat::flatten_pinned;
use fid_qif_gen::pin::PinnedSet;
use fid_qif_ir::{IrFacet, IrMaxOccurs, IrParticle, IrQName, SchemaIr, TypeDef};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

type Set = BTreeSet<String>;

const GEOMETRIC: &str = "GeometricCharacteristicDefinitionBaseType";
const DEFINITION: &str = "CharacteristicDefinitionType";

// ------------------------------------------------------------------ the schema

fn ir() -> &'static SchemaIr {
    static IR: OnceLock<SchemaIr> = OnceLock::new();
    IR.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("xsd/qif3");
        flatten_pinned(&PinnedSet::verify(&dir).unwrap()).unwrap()
    })
}

fn find(name: &str) -> &'static TypeDef {
    &ir().types[&IrQName::new(Some(QIF3_NS.to_string()), name).canonical_key()]
}

fn definition_of(kind: QifKind) -> &'static TypeDef {
    find(&format!("{}{DEFINITION}", kind.as_str()))
}

/// The nominal, item or measurement type of a kind.
fn aspect_of(kind: QifKind, aspect: &str) -> &'static TypeDef {
    find(&format!("{}Characteristic{aspect}Type", kind.as_str()))
}

fn geometric() -> impl Iterator<Item = QifKind> {
    QifKind::ALL.iter().copied().filter(|k| k.family() == Family::Geometric)
}

/// The base types of a type, nearest first.
fn bases(t: &TypeDef) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut base = t.base.clone();
    while let Some(t) = base.and_then(|b| ir().types.get(&b.canonical_key())) {
        out.push(t.name.local.as_str());
        base = t.base.clone();
    }
    out
}

/// Every element in some content: name, type name and most occurrences.
fn elements(items: &[IrParticle]) -> BTreeMap<String, (String, IrMaxOccurs)> {
    let mut out = BTreeMap::new();
    for p in items {
        match p {
            IrParticle::Sequence { items, .. } | IrParticle::Choice { items, .. } | IrParticle::All { items, .. } => {
                out.extend(elements(items))
            }
            IrParticle::Element { name, ty, occurs, .. } => {
                out.insert(name.local.clone(), (ty.local.clone(), occurs.max));
            }
            IrParticle::ElementRef { target, occurs } => {
                out.insert(target.local.clone(), (String::new(), occurs.max));
            }
            IrParticle::Any { .. } => panic!("wildcard"),
        }
    }
    out
}

/// Every set of elements that valid content can hold.
fn contents(items: &[IrParticle]) -> BTreeSet<Set> {
    let mut out = BTreeSet::from([Set::new()]);
    for p in items {
        let next = one_content(p);
        out = out.iter().flat_map(|a| next.iter().map(move |b| a | b)).collect();
    }
    out
}

fn one_content(p: &IrParticle) -> BTreeSet<Set> {
    let one = |name: &IrQName| BTreeSet::from([Set::from([name.local.clone()])]);
    let (occurs, mut sets) = match p {
        IrParticle::Sequence { occurs, items } | IrParticle::All { occurs, items } => (occurs, contents(items)),
        IrParticle::Choice { occurs, items } => (occurs, items.iter().flat_map(one_content).collect()),
        IrParticle::Element { name, occurs, .. } => (occurs, one(name)),
        IrParticle::ElementRef { target, occurs } => (occurs, one(target)),
        IrParticle::Any { .. } => panic!("wildcard"),
    };
    if occurs.min == 0 {
        sets.insert(Set::new());
    }
    sets
}

fn enum_values(t: &TypeDef) -> Vec<String> {
    let value = |f: &IrFacet| match f {
        IrFacet::Enumeration(v) => Some(v.clone()),
        _ => None,
    };
    t.facets.iter().filter_map(value).collect()
}

fn object(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(m) => m,
        _ => panic!("not an object: {v:?}"),
    }
}

fn text(v: &CValue) -> String {
    match v {
        CValue::Str(t) => t.clone(),
        _ => panic!("not text: {v:?}"),
    }
}

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

fn set(names: &[&str]) -> Set {
    names.iter().map(|n| n.to_string()).collect()
}

fn with(v: &CValue, key: &str, value: CValue) -> CValue {
    let mut m = object(v).clone();
    m.insert(key.to_owned(), value);
    CValue::Obj(m)
}

/// The members of a record and the required ones, read from its JSON Schema.
fn members_of<T: Wire>() -> (Set, Set) {
    let schema = json_schema::<T>("t");
    let defs = object(&object(&schema)["$defs"]);
    let CValue::Arr(root) = &object(&schema)["allOf"] else { panic!("allOf") };
    let link = text(&object(&root[0])["$ref"]);
    let def = object(&defs[link.strip_prefix("#/$defs/").unwrap()]);
    let required = match def.get("required") {
        Some(CValue::Arr(names)) => names.iter().map(text).collect(),
        _ => Set::new(),
    };
    (object(&def["properties"]).keys().cloned().collect(), required)
}

// ------------------------------------------------------------------ AC-1

#[test]
fn ac1_every_characteristic_type_has_one_kind_of_the_right_family() {
    let mut expected = BTreeMap::new();
    for t in ir().types.values().filter(|t| !t.is_abstract) {
        let up = bases(t);
        if !up.contains(&"CharacteristicDefinitionBaseType") {
            continue;
        }
        let dimension = up.contains(&"DimensionalCharacteristicDefinitionBaseType");
        let tolerance = elements(&t.particles).get("Tolerance").map(|(ty, _)| ty.clone()).unwrap_or_default();
        let family = match tolerance.as_str() {
            _ if up.contains(&GEOMETRIC) => Family::Geometric,
            "LinearToleranceType" if dimension => Family::Linear,
            "AngularToleranceType" if dimension => Family::Angular,
            _ => Family::Other,
        };
        expected.insert(t.name.local.strip_suffix(DEFINITION).unwrap().to_owned(), family);
    }
    let got: BTreeMap<String, Family> = QifKind::ALL.iter().map(|k| (k.as_str().to_owned(), k.family())).collect();
    assert_eq!(got.len(), QifKind::ALL.len(), "a kind twice");
    for (name, family) in &expected {
        assert_eq!(got.get(name), Some(family), "{name}");
    }
    assert_eq!(got.len(), expected.len(), "a kind that QIF does not have");
}

// ------------------------------------------------------------------ REQ-002

/// Enumerations that a tolerance or dimension reaches but the model leaves out (see the open
/// questions of the node).
const ENUMS_LEFT_OUT: &[&str] = &[
    // Balloon, criticality and filter details.
    "CharacteristicBalloonLocationEnumType",
    "CharacteristicBalloonStyleEnumType",
    "CriticalityAreaEnumType",
    "CriticalityLevelEnumType",
    "DualNestingIndexFilterSymbolEnumType",
    "SingleNestingIndexFilterSymbolEnumType",
    // Of nominal elements in `NOMINAL_LEFT_OUT`.
    "MeasurementDirectiveEnumType",
    "PositionCoordinateMethodEnumType",
    // An attribute of every number.
    "ValidityEnumType",
];

#[test]
fn req002_every_enumeration_a_tolerance_reaches_is_mirrored() {
    for (name, values) in QIF_ENUMS {
        assert_eq!(enum_values(find(name)), values(), "{name}");
    }
    let reached = reachable().into_iter().filter(|t| !enum_values(t).is_empty());
    let reached: Set = reached.map(|t| t.name.local.clone()).collect();
    let mirrored: Set = QIF_ENUMS.iter().map(|(n, _)| n.to_string()).collect();
    assert_eq!(&reached - &mirrored, set(ENUMS_LEFT_OUT));
}

/// Every value that the schema fixes is known here, so that the model can enforce it.
#[test]
fn req002_fixed_values_are_known() {
    fn fixed(items: &[IrParticle], out: &mut BTreeSet<(String, String)>) {
        for p in items {
            match p {
                IrParticle::Sequence { items, .. }
                | IrParticle::Choice { items, .. }
                | IrParticle::All { items, .. } => fixed(items, out),
                IrParticle::Element { name, fixed: Some(v), .. } => {
                    out.insert((name.local.clone(), v.clone()));
                }
                _ => {}
            }
        }
    }
    let mut got = BTreeSet::new();
    for t in reachable() {
        fixed(&t.particles, &mut got);
        got.extend(t.attributes.iter().filter_map(|a| Some((a.name.local.clone(), a.fixed.clone()?))));
    }
    let want = [("BasicSize", "BASIC"), ("Dimensionality", "THREEDIMENSIONAL")];
    assert_eq!(got, want.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
}

/// Every type that a tolerance, a dimension or their nominal reaches.
fn reachable() -> Vec<&'static TypeDef> {
    let mut out = Vec::new();
    let mut todo: Vec<&TypeDef> =
        ["DatumReferenceFrameType", "SimultaneousRequirementGroupType", "CharacteristicStatusType"].map(find).to_vec();
    for kind in QifKind::ALL.iter().copied().filter(|k| k.family() != Family::Other) {
        todo.extend([definition_of(kind), aspect_of(kind, "Nominal")]);
    }
    let mut seen = Set::new();
    while let Some(t) = todo.pop() {
        if !seen.insert(t.name.local.clone()) {
            continue;
        }
        out.push(t);
        let names = elements(&t.particles).into_values().map(|e| e.0);
        let names = names.chain(t.attributes.iter().map(|a| a.ty.local.clone()));
        for name in names {
            todo.extend(ir().types.get(&IrQName::new(Some(QIF3_NS.to_string()), name).canonical_key()));
        }
    }
    out
}

/// The QIF elements of a tolerance and the member that holds each. An empty name marks the lower
/// segments, which are segments of their own.
const SEGMENT_ELEMENTS: &[(&str, &str)] = &[
    ("CharacteristicDesignator", "designator"),
    ("DatumReferenceFrameId", "datums"),
    ("EachElement", "each_element"),
    ("EachRadialElement", "each_radial_element"),
    ("Extent", "extent"),
    ("FourthCompositeSegmentPositionDefinition", ""),
    ("FourthCompositeSegmentProfileDefinition", ""),
    ("MaterialCondition", "material"),
    ("MaximumToleranceValue", "max_tolerance"),
    ("NotConvex", "not_convex"),
    ("OffsetZone", "offset_zone"),
    ("OrientationOnly", "orientation_only"),
    ("OuterDisposition", "outer_disposition"),
    // The lower segments of a position call the same thing by another name.
    ("ProjectedToleranceZone", "projected_zone"),
    ("ProjectedToleranceZoneValue", "projected_zone"),
    ("SecondCompositeSegmentPositionDefinition", ""),
    ("SecondCompositeSegmentProfileDefinition", ""),
    ("SecondCompositeSegmentSymmetryDefinition", ""),
    ("SizeCharacteristicDefinitionId", "size_characteristic"),
    ("TangentPlane", "tangent_plane"),
    ("ThirdCompositeSegmentPositionDefinition", ""),
    ("ThirdCompositeSegmentProfileDefinition", ""),
    ("ThirdCompositeSegmentSymmetryDefinition", ""),
    ("ToPointOuterDisposition", "to_point_outer_disposition"),
    ("ToPointToleranceValue", "to_point_tolerance"),
    ("ToPointUnequallyDisposedZone", "to_point_unequal_zone"),
    ("ToleranceDualValue", "tolerance_dual"),
    ("ToleranceValue", "tolerance"),
    ("ToleranceZonePerUnitAngle", "per_unit/angle"),
    ("ToleranceZonePerUnitArcLength", "per_unit/arc_length"),
    ("ToleranceZonePerUnitArea", "per_unit/area"),
    ("ToleranceZonePerUnitLength", "per_unit/length"),
    ("ToleranceZonePerUnitPolarArea", "per_unit/polar_area"),
    ("UnequallyDisposedZone", "unequal_zone"),
    ("VariableAngle", "variable_angle"),
    ("ZoneShape", "zone_shape"),
];

/// A valid value for a member of a segment.
fn sample(member: &str, kind: QifKind, lower: bool) -> (String, CValue) {
    let deg = r#""angle":{"text":"30","unit":"deg"}"#;
    let len = r#""length":{"text":"5","unit":"mm"}"#;
    let tol = r#""tolerance":{"text":"0.01","unit":"mm"}"#;
    if let Some(case) = member.strip_prefix("per_unit/") {
        let inner = match case {
            "angle" => format!("{tol},{deg}"),
            "polar_area" => format!("{tol},{deg},{len}"),
            "area" => format!(r#"{tol},"patch":{{"circle":{{"text":"5","unit":"mm"}}}}"#),
            _ => format!("{tol},{len}"),
        };
        return ("per_unit".to_owned(), json(&format!(r#"{{"{case}":{{{inner}}}}}"#)));
    }
    let value = match member {
        "zone_shape" => {
            let zones = segment_rule(kind, lower).map(|r| r.zones).unwrap_or_default();
            json(&format!(r#"{{"{}":{{}}}}"#, zones.first().map_or("planar", |z| z.0)))
        }
        "material" => json(r#""NONE""#),
        "size_characteristic" | "designator" => json(r#""s1""#),
        "extent" => json(r#"{"other":"J to K"}"#),
        "datums" => json(r#"[{"datum":{"nominal_feature":"f1"},"precedence":{"known":"PRIMARY"}}]"#),
        "offset_zone"
        | "variable_angle"
        | "orientation_only"
        | "tangent_plane"
        | "each_radial_element"
        | "each_element"
        | "not_convex" => CValue::Bool(true),
        _ => json(r#"{"text":"0.05","unit":"mm"}"#),
    };
    (member.to_owned(), value)
}

fn segment_value(members: &Set, kind: QifKind, lower: bool) -> CValue {
    CValue::Obj(members.iter().map(|m| sample(m, kind, lower)).collect())
}

/// The least segment that the rule allows.
fn least(kind: QifKind, lower: bool) -> CValue {
    let mut must = set(segment_rule(kind, lower).unwrap().must);
    must.insert("tolerance".to_owned());
    segment_value(&must, kind, lower)
}

fn accepts(kind: QifKind, segment: CValue, lower: bool) -> bool {
    let segments = if lower { vec![least(kind, false), segment] } else { vec![segment] };
    let frame =
        [("symbol".to_owned(), CValue::Str(kind.as_str().to_owned())), ("segments".to_owned(), CValue::Arr(segments))];
    FeatureControlFrame::from_value(&CValue::Obj(frame.into())).is_ok()
}

/// The type of the lower segments of a kind, if it has them.
fn lower_type(kind: QifKind) -> Option<&'static TypeDef> {
    let all = elements(&definition_of(kind).particles);
    let types: Set = all.into_iter().filter(|(e, _)| e.contains("CompositeSegment")).map(|(_, e)| e.0).collect();
    assert!(types.len() <= 1, "{kind:?} has different lower segments");
    types.first().map(|t| find(t))
}

/// Every content that the schema allows is accepted; changing any one member of it is accepted
/// exactly when the schema allows the result.
#[test]
fn req002_segments_hold_exactly_what_the_schema_allows() {
    let map: BTreeMap<&str, &str> = SEGMENT_ELEMENTS.iter().copied().collect();
    let all: Set = map.values().filter(|m| !m.is_empty()).map(|m| m.to_string()).collect();
    let in_model: Set = all.iter().map(|m| m.split('/').next().unwrap().to_owned()).collect();
    assert_eq!(in_model, members_of::<CompositeSegment>().0);
    // The elements that all geometric tolerances share belong to `Definition`.
    let common = elements(&find(GEOMETRIC).particles);

    let mut used = Set::new();
    for kind in geometric() {
        assert_eq!(lower_type(kind).is_some(), segment_rule(kind, true).is_some(), "{kind:?}");
        for (lower, t) in [(false, Some(definition_of(kind))), (true, lower_type(kind))] {
            let Some(t) = t else { continue };
            let is_own = |p: &&IrParticle| {
                let names = elements(std::slice::from_ref(*p));
                lower || !names.keys().all(|n| common.contains_key(n))
            };
            let own: Vec<IrParticle> = t.particles.iter().filter(is_own).cloned().collect();
            used.extend(elements(&own).into_keys());
            let member = |e: &String| {
                let m = map.get(e.as_str()).unwrap_or_else(|| panic!("{} has the new element {e}", t.name.local));
                (!m.is_empty()).then(|| m.to_string())
            };
            let allowed: BTreeSet<Set> = contents(&own).iter().map(|c| c.iter().filter_map(member).collect()).collect();
            for content in &allowed {
                let ok = accepts(kind, segment_value(content, kind, lower), lower);
                assert!(ok, "{kind:?} lower={lower} refuses {content:?}");
                for m in &all {
                    let mut other = content.clone();
                    if !other.remove(m) {
                        if m.starts_with("per_unit/") {
                            other.retain(|o| !o.starts_with("per_unit/"));
                        }
                        other.insert(m.clone());
                    }
                    let got = accepts(kind, segment_value(&other, kind, lower), lower);
                    assert_eq!(got, allowed.contains(&other), "{kind:?} lower={lower} {other:?}");
                }
            }
        }
    }
    assert_eq!(used, map.keys().map(|k| k.to_string()).collect(), "elements that no tolerance has");
}

#[test]
fn req002_zones_have_exactly_the_details_the_schema_allows() {
    let shapes = BTreeMap::from([
        ("SphericalZone", "spherical"),
        ("DiametricalZone", "diametrical"),
        ("NonDiametricalZone", "non_diametrical"),
        ("PlanarZone", "planar"),
    ]);
    let details = BTreeMap::from([
        ("BoundaryZone", "boundary"),
        ("CoordinateSystemId", "coordinate_system"),
        ("Dimensionality", "dimensionality"),
        ("ElongatedZone", "elongated"),
        ("ZoneOrientationEnum", "orientation"),
        ("ZoneOrientationVector", "direction"),
    ]);
    assert_eq!(members_of::<ZoneDetail>().0, details.values().map(|d| d.to_string()).collect());
    assert_eq!(members_of::<SphericalZone>().0, set(&["dimensionality"]));
    let mut zoned = 0;
    for kind in geometric() {
        for (lower, t) in [(false, Some(definition_of(kind))), (true, lower_type(kind))] {
            let Some(t) = t else { continue };
            let mut want: BTreeMap<String, Set> = BTreeMap::new();
            if let Some((ty, _)) = elements(&t.particles).get("ZoneShape") {
                zoned += 1;
                for (shape, (detail, _)) in elements(&find(ty).particles) {
                    let detail = &find(&detail).particles;
                    assert!(contents(detail).contains(&Set::new()), "{shape} has a required part");
                    let names = elements(detail).into_keys().map(|e| details[e.as_str()].to_owned());
                    want.insert(shapes[shape.as_str()].to_owned(), names.collect());
                }
            }
            let zones = segment_rule(kind, lower).unwrap().zones;
            let got: BTreeMap<String, Set> = zones.iter().map(|(s, d)| (s.to_string(), set(d))).collect();
            assert_eq!(got, want, "{kind:?} lower={lower}");
        }
    }
    // Three orientations, straightness, coaxiality, concentricity and position in both segments.
    assert_eq!(zoned, 8);
    // The constructor uses the table.
    let coaxiality = |zone: &str| {
        let segment = with(&least(QifKind::Coaxiality, false), "zone_shape", json(zone));
        accepts(QifKind::Coaxiality, segment, false)
    };
    assert!(coaxiality(r#"{"diametrical":{}}"#));
    assert!(!coaxiality(r#"{"diametrical":{"elongated":true}}"#));
    assert!(!coaxiality(r#"{"spherical":{}}"#));
}

/// Compares a record with a QIF type. `pairs` names the member for each element; an empty name is
/// an element that the model holds elsewhere or not at all. `extra` are members without an element.
fn mirrors(qif: &str, (members, required): (Set, Set), pairs: &[(&str, &str)], extra: &[&str]) {
    let particles = &find(qif).particles;
    let names: Set = elements(particles).into_keys().collect();
    assert_eq!(names, pairs.iter().map(|p| p.0.to_owned()).collect(), "elements of {qif}");
    let held: Vec<&(&str, &str)> = pairs.iter().filter(|p| !p.1.is_empty()).collect();
    let mapped: Set = held.iter().map(|p| p.1.to_owned()).collect();
    assert_eq!(members, &mapped | &set(extra), "members for {qif}");
    let all = contents(particles);
    let always = |e: &str| all.iter().all(|c| c.contains(e));
    let want: Set = held.iter().filter(|p| always(p.0)).map(|p| p.1.to_owned()).collect();
    assert_eq!(&required - &set(extra), want, "required for {qif}");
}

#[test]
fn req002_records_mirror_their_qif_types() {
    let datum = [
        ("Attributes", ""),
        ("ConstrainOrientation", "constrain_orientation"),
        ("ConstrainSubsequent", "constrain_subsequent"),
        ("ContactingFeature", "contacting_feature"),
        ("DatumDefinitionId", "label"),
        ("DatumFeatureSimulatorModifier", "simulator_size"),
        ("DatumFixed", "fixed"),
        ("DatumTranslation", "translation"),
        ("DegreesOfFreedom", "degrees_of_freedom"),
        ("DiameterModifier", "diameter"),
        ("DistanceVariable", "distance_variable"),
        ("MaterialModifier", "material"),
        ("ProjectedDatum", "projected"),
        ("ReducedDatum", "reduced"),
        ("ReferencedComponent", "component"),
        ("SectionModifier", "section"),
        ("SizeCharacteristicDefinitionId", "size_characteristic"),
        ("SubstituteFeatureAlgorithm", "algorithm"),
    ];
    mirrors("DatumType", members_of::<DatumUse>(), &datum, &["iso_degrees_of_freedom"]);
    mirrors(
        "CompoundDatumType",
        members_of::<CompoundDatum>(),
        &[("Datum", "members"), ("ReducedDatum", "reduced")],
        &[],
    );
    let measured = [
        ("FeatureNominalId", "feature"),
        ("MaterialModifier", "material"),
        ("SubstituteFeatureAlgorithm", "algorithm"),
    ];
    mirrors("MeasuredDatumFeatureType", members_of::<MeasuredDatum>(), &measured, &[]);
    let definition = [
        ("AssociatedTolerancedFeatureSpecificationElement", "toleranced_association"),
        ("Attributes", ""),
        ("CharacteristicDesignator", "designator"),
        ("CollectionPlane", "collection_plane"),
        ("CommonTolerance", "common_tolerance"),
        ("CommonZone", "common_zone"),
        ("Description", "description"),
        ("DirectionFeature", "direction_feature"),
        ("EnvelopeRequirement", "envelope_requirement"),
        ("FreeState", "free_state"),
        ("Independency", "independency"),
        ("IntersectionPlane", "intersection_plane"),
        ("MedianFeature", "median_feature"),
        ("Name", "name"),
        ("OrientationPlane", "orientation_plane"),
        ("ReferenceFeatureAssociationSpecificationElement", "reference_element"),
        ("SeparateZone", "separate_zone"),
        ("StatisticalCharacteristic", "statistical"),
        ("UnitedOrContinuousFeature", "united_or_continuous_feature"),
    ];
    mirrors(GEOMETRIC, members_of::<Definition>(), &definition, &[]);
    let modifiers = [
        ("DeterminationModifier", "determination"),
        ("SectionModifier", "section"),
        ("SignificanceModifier", "significance"),
    ];
    mirrors("DimensionModifiersType", members_of::<DimensionModifiers>(), &modifiers, &[]);
    let length = [
        ("Attributes", ""),
        ("DefinedAsLimit", "as_limits"),
        ("DefinitionId", ""),
        ("MaxDualValue", "max_dual"),
        ("MaxValue", "max"),
        ("MinDualValue", "min_dual"),
        ("MinValue", "min"),
    ];
    mirrors("LinearToleranceType", members_of::<LengthLimits>(), &length, &[]);
    let angle = [
        ("Attributes", ""),
        ("DefinedAsLimit", "as_limits"),
        ("DefinitionId", ""),
        ("MaxValue", "max"),
        ("MinValue", "min"),
    ];
    mirrors("AngularToleranceType", members_of::<AngleLimits>(), &angle, &[]);
    // The zone is an attribute in QIF.
    let fit = [("FormVariance", "form"), ("Grade", "grade")];
    mirrors("LimitsAndFitsSpecificationType", members_of::<LimitsAndFits>(), &fit, &["zone"]);
    let rectangle = [
        ("RectangularUnitAreaLength", "length"),
        ("RectangularUnitAreaOrientation", "orientation"),
        ("RectangularUnitAreaWidth", "width"),
    ];
    mirrors("RectangularUnitAreaType", members_of::<RectanglePatch>(), &rectangle, &[]);

    let most = |ty: &str, e: &str| elements(&find(ty).particles)[e].1;
    assert_eq!(most("DatumsType", "Datum"), IrMaxOccurs::Bounded(MAX_DATUMS as u64));
    for e in ["DegreeOfFreedom", "ISODegreeOfFreedom"] {
        assert_eq!(most("DegreesOfFreedomType", e), IrMaxOccurs::Bounded(MAX_DEGREES_OF_FREEDOM as u64));
    }
}

/// Dimensions hold their elements, each special element belongs to the kinds that have it, and the
/// constructor agrees.
#[test]
fn dimensions_hold_what_the_schema_allows() {
    let common: Set = elements(&find("CharacteristicDefinitionBaseType").particles).into_keys().collect();
    let held = set(&["DimensionModifiers", "DimensionType", "NonTolerance", "Tolerance"]);
    for kind in QifKind::ALL.iter().copied() {
        let all: Set = elements(&definition_of(kind).particles).into_keys().collect();
        assert_eq!(all.contains("WhatToMeasure"), kind.needs_description(), "{kind:?}");
        if !matches!(kind.family(), Family::Linear | Family::Angular) {
            continue;
        }
        assert!(held.is_subset(&all), "{kind:?}");
        let mut more = &(&all - &common) - &held;
        more.remove("WhatToMeasure");
        let special = match kind {
            QifKind::Diameter => set(&["LimitsAndFitsSpecification"]),
            QifKind::Radius => set(&["ControlledRadius"]),
            _ => Set::new(),
        };
        assert_eq!(more, special, "{kind:?}");
    }
}

/// The nominal of a kind has the target value that the model allows. Of an angularity the model holds the basic angle as
/// its target, which QIF has under a name of its own.
#[test]
fn targets_are_what_the_schema_allows() {
    for kind in QifKind::ALL.iter().copied() {
        let all = elements(&aspect_of(kind, "Nominal").particles);
        let own = (kind == QifKind::Angularity).then(|| all.get("Angle")).flatten();
        let target = match all.get("TargetValue").or(own).map(|e| e.0.as_str()) {
            Some("LinearValueType") => Family::Linear,
            Some("AngularValueType") => Family::Angular,
            _ => Family::Other,
        };
        assert_eq!(kind.target(), target, "{kind:?}");
        assert_eq!(kind.has_dual_target(), all.contains_key("TargetDualValue"), "{kind:?}");
    }
}

/// The QIF elements of a nominal and the member that holds each.
const NOMINAL_HELD: &[(&str, &str)] = &[
    ("AnalysisMode", "analysis_mode"),
    ("DefinedAsLimit", "user_unit"),
    ("Direction", "coordinate_direction"),
    ("Distance", "distance"),
    ("FeatureNominalIds", "features"),
    ("MaxValue", "user_unit"),
    ("MinValue", "user_unit"),
    ("SubstituteFeatureAlgorithm", "algorithm"),
    ("TargetDualValue", "target_dual"),
    ("TargetValue", "target"),
    ("Vector", "vector"),
];
/// The elements of a nominal that the model leaves out.
const NOMINAL_LEFT_OUT: &[&str] = &[
    // Those of every kind. The definition is a part of the same characteristic.
    "Attributes",
    "CharacteristicDefinitionId",
    "CharacteristicDesignator",
    "Description",
    "EntityExternalIds",
    "EntityInternalIds",
    "FeatureZoneIds",
    "Name",
    // Angles, distances, coordinates and geometric tolerances.
    "AnalysisVector",
    "Angle",
    "CoordinateMethod",
    "CoordinateSystemId",
    "DirectionCurveId",
    "FeatureNominalPairs",
    "MeasurementDirective",
    "OriginReference",
    "ProfileCurveId",
    "Vertex",
    "ZoneDirection",
    // User-defined attributes.
    "FailValues",
    "PassValues",
    // Surface texture.
    "Applicability",
    "Cutoff",
    "DirectionOfLay",
    "MinimumMaterialRemoval",
    "Obtention",
    "OtherSurfaceParameter",
    "ProductionMethod",
    "SecondaryRoughnessParameter",
    // Welds.
    "AllAround",
    "ArrowSideParameters",
    "BothSides",
    "Field",
    "LocationSignificance",
    "NonDestructiveTesting",
    "OneSide",
    "Projection",
    "SideParameters",
    "Specification",
    "WeldCharacteristicNominalIds",
    "WeldingProcess",
];
const ITEM_HELD: &[(&str, &str)] = &[
    ("CharacteristicDesignator", "designator"),
    ("FeatureItemIds", "features"),
    ("MeasurementDeviceIds", "devices"),
    ("Name", "name"),
    ("SubstituteFeatureAlgorithm", "algorithm"),
];
const ITEM_LEFT_OUT: &[&str] = &[
    "Attributes",
    "CharacteristicNominalId",
    "Description",
    "LocationOnDrawing",
    "NotableEventIds",
    "VirtualMeasurement",
    "WeldCharacteristicItemIds",
];
const MEASUREMENT_HELD: &[(&str, &str)] = &[
    ("FeatureMeasurementIds", "features"),
    ("MeasurementDeviceIds", "devices"),
    ("NonConformanceDesignator", "nonconformance"),
    ("Status", "status"),
    ("SubstituteFeatureAlgorithm", "algorithm"),
];
const MEASUREMENT_LEFT_OUT: &[&str] = &[
    "ActualComponentId",
    "Attributes",
    "CharacteristicItemId",
    "Description",
    "ManufacturingProcessId",
    "NotedEventIds",
    "TimeStamp",
    // Measured values and what belongs to them.
    "AnalysisVector",
    "Bonus",
    "DRFTransformActualId",
    "DatumsOk",
    "Distance",
    "FourthCompositeSegmentPositionMeasurement",
    "FourthCompositeSegmentProfileMeasurement",
    "FunctionalSize",
    "MaxCircularity",
    "MaxCylindricity",
    "MaxFlatness",
    "MaxStraightness",
    "MaxValue",
    "MinValue",
    "PitchDiameter",
    "PointDeviations",
    "ReferenceLength",
    "RoughnessAverageValue",
    "SecondCompositeSegmentPositionMeasurement",
    "SecondCompositeSegmentProfileMeasurement",
    "SecondCompositeSegmentSymmetryMeasurement",
    "ThirdCompositeSegmentPositionMeasurement",
    "ThirdCompositeSegmentProfileMeasurement",
    "ThirdCompositeSegmentSymmetryMeasurement",
    "TypeOfCoordinates",
    "Value",
    "Vertex",
    "WorstNegativeDeviation",
    "WorstPositiveDeviation",
    "ZoneAxis",
    "ZoneDataSet",
    "ZoneLine",
    "ZoneOrientation",
    "ZonePlane",
    "ZonePoint",
    "ZoneRadii",
    // Welds.
    "ArrowSideParameters",
    "BothSides",
    "LocationSignificance",
    "OneSide",
    "Projection",
    "SideParameters",
    "WeldCharacteristicMeasurementIds",
];

/// Every element of a nominal, an item and a measurement is held by a member or listed as left
/// out, so an importer can tell which ones it has to report.
#[test]
fn aspects_hold_or_list_every_element() {
    for (aspect, held, left_out, members) in [
        ("Nominal", NOMINAL_HELD, NOMINAL_LEFT_OUT, members_of::<Nominal>().0),
        ("Item", ITEM_HELD, ITEM_LEFT_OUT, members_of::<Item>().0),
        ("Measurement", MEASUREMENT_HELD, MEASUREMENT_LEFT_OUT, members_of::<Measurement>().0),
    ] {
        let all: Set =
            QifKind::ALL.iter().flat_map(|k| elements(&aspect_of(*k, aspect).particles).into_keys()).collect();
        let names: Set = held.iter().map(|h| h.0.to_owned()).collect();
        assert!(names.is_disjoint(&set(left_out)), "{aspect}");
        assert_eq!(all, &names | &set(left_out), "{aspect}");
        let mut mapped: Set = held.iter().map(|h| h.1.to_owned()).collect();
        mapped.insert("id".to_owned());
        assert_eq!(members, mapped, "{aspect}");
    }
}

/// A nominal of each kind has the member for what its QIF type demands; welds are left out.
#[test]
fn nominals_demand_what_the_schema_demands() {
    for kind in QifKind::ALL.iter().copied().filter(|k| !k.as_str().starts_with("Weld")) {
        let t = aspect_of(kind, "Nominal");
        let all = contents(&t.particles);
        let types = elements(&t.particles);
        let mut must: Set = types.keys().filter(|e| all.iter().all(|c| c.contains(*e))).cloned().collect();
        assert!(must.remove("CharacteristicDefinitionId"), "{kind:?}");
        let (want, ty): (Set, &str) = match kind.nominal_member() {
            None => (Set::new(), ""),
            Some("coordinate_direction/linear") => (set(&["Direction"]), "LinearCoordinateDirectionEnumType"),
            Some("coordinate_direction/angular") => (set(&["Direction"]), "AngularCoordinateDirectionEnumType"),
            Some("analysis_mode/angle") => (set(&["AnalysisMode"]), "AngleBetweenAnalysisModeEnumType"),
            Some("analysis_mode/distance") => (set(&["AnalysisMode"]), "DistanceBetweenAnalysisModeEnumType"),
            Some("distance") => (set(&["Distance"]), "LinearValueType"),
            Some("vector") => (set(&["Vector"]), "UnitVectorType"),
            Some("user_unit") => {
                assert!(all.iter().all(|c| c.contains("MaxValue") || c.contains("MinValue")));
                (set(&["TargetValue", "DefinedAsLimit"]), "")
            }
            Some(other) => panic!("{other}"),
        };
        assert_eq!(must, want, "{kind:?}");
        if !ty.is_empty() {
            assert_eq!(types[want.first().unwrap()].0, ty, "{kind:?}");
        }
    }
    let (members, must) = members_of::<UserUnitTarget>();
    assert_eq!((members, must), (set(&["value", "max", "min", "as_limits"]), set(&["value", "as_limits"])));
}

/// One element for each lower segment, plus the first.
#[test]
fn req002_frames_have_as_many_segments_as_the_schema_allows() {
    for kind in geometric() {
        let all = elements(&definition_of(kind).particles);
        let lower = all.keys().filter(|e| e.contains("CompositeSegment")).count();
        assert_eq!(max_segments(kind), lower + 1, "{kind:?}");
    }
}
