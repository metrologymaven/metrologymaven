//! The feature control frame: segments, zones, modifiers and datum references.

use super::enums::{
    CompositeLevel, DegreeOfFreedom, DiameterModifier, Dimensionality, ExtentValue, IsoDegreeOfFreedom,
    MaterialModifier, PrecedenceRank, ReducedDatum, ReferencedComponent, SectionModifier, SimultaneousRequirement,
    SubstituteAlgorithm, ZoneOrientation,
};
use super::kind::{Family, QifKind};
use super::wire::Map;
use super::{Angle, BasicSize, DatumRefLabel, Decimal, Defs, Length, ModelError, Text, ThreeDimensional, Wire};
use crate::drf::datum::RefId;
use fid_canon::CValue;

record!(
    /// A direction given by three authored components.
    Direction { x: Decimal, y: Decimal, z: Decimal }
);

record!(
    /// What QIF says about a zone besides its shape. Which members a shape may have depends on
    /// the kind of tolerance.
    #[derive(Default)]
    ZoneDetail {
        dimensionality: Option<Dimensionality>,
        direction: Option<Direction>,
        elongated: Option<bool>,
        boundary: Option<bool>,
        orientation: Option<ZoneOrientation>,
        coordinate_system: Option<RefId>,
    }
);

record!(
    /// What QIF says about a spherical zone.
    #[derive(Default)]
    SphericalZone { dimensionality: Option<ThreeDimensional>, }
);

choice!(
    /// Shape of a tolerance zone.
    ZoneShape {
        /// Spherical (the tolerance value is a spherical diameter).
        Spherical(SphericalZone) = "spherical",
        /// Cylindrical or circular (the tolerance value is a diameter).
        Diametrical(ZoneDetail) = "diametrical",
        /// Any other shape of a position, straightness, coaxiality or concentricity zone.
        NonDiametrical(ZoneDetail) = "non_diametrical",
        /// Between two planes (orientation tolerances).
        Planar(ZoneDetail) = "planar",
    }
);

record!(
    /// A tolerance for each stretch of the given length.
    LengthUnitZone { tolerance: Length, length: Length }
);
record!(
    /// A tolerance for each sector of the given angle.
    AngleUnitZone { tolerance: Length, angle: Angle }
);
record!(
    /// A tolerance for each cylinder patch of the given angle and length.
    PolarUnitZone { tolerance: Length, angle: Angle, length: Length }
);
record!(
    /// A rectangular patch.
    RectanglePatch {
        length: Length,
        width: Length,
        orientation: Option<Direction>,
    }
);
choice!(
    /// The patch of an area-based tolerance.
    Patch {
        /// A rectangle.
        Rectangle(RectanglePatch) = "rectangle",
        /// A circle of the given diameter.
        Circle(Length) = "circle",
    }
);
record!(
    /// A tolerance for each patch of the given size.
    AreaUnitZone { tolerance: Length, patch: Patch }
);
choice!(
    /// A tolerance per unit of the feature.
    PerUnit {
        /// Per length.
        Length(LengthUnitZone) = "length",
        /// Per arc length.
        ArcLength(LengthUnitZone) = "arc_length",
        /// Per angle.
        Angle(AngleUnitZone) = "angle",
        /// Per area.
        Area(AreaUnitZone) = "area",
        /// Per cylinder patch.
        PolarArea(PolarUnitZone) = "polar_area",
    }
);

choice!(
    /// Which surfaces a profile tolerance covers.
    Extent {
        /// A QIF value.
        Known(ExtentValue) = "known",
        /// Described in words.
        Other(Text) = "other",
    }
);

choice!(
    /// How a substitute feature is found.
    Algorithm {
        /// A QIF value.
        Known(SubstituteAlgorithm) = "known",
        /// An algorithm described elsewhere in the document.
        Defined(RefId) = "defined",
        /// Named in words.
        Other(Text) = "other",
    }
);

choice!(
    /// The size in square brackets after a datum.
    SimulatorSize {
        /// A width.
        Linear(Length) = "linear",
        /// A diameter.
        Diametrical(Length) = "diametrical",
        /// The basic size.
        Basic(BasicSize) = "basic",
    }
);

record!(
    /// A datum with all its modifiers.
    DatumUse {
        label: DatumRefLabel,
        material: MaterialModifier,
        component: ReferencedComponent,
        size_characteristic: Option<RefId>,
        algorithm: Option<Algorithm>,
        simulator_size: Option<SimulatorSize>,
        translation: Option<bool>,
        degrees_of_freedom: Vec<DegreeOfFreedom> [0, 6],
        iso_degrees_of_freedom: Vec<IsoDegreeOfFreedom> [0, 6],
        projected: Option<Length>,
        diameter: Option<DiameterModifier>,
        section: Option<SectionModifier>,
        contacting_feature: Option<bool>,
        distance_variable: Option<bool>,
        fixed: Option<bool>,
        reduced: Option<ReducedDatum>,
        constrain_orientation: Option<bool>,
        constrain_subsequent: Option<bool>,
    }
);

choice!(
    /// A part of a compound datum.
    CompoundMember {
        /// One datum.
        Datum(DatumUse) = "datum",
        /// Again several datums as one.
        Compound(CompoundDatum) = "compound",
    }
);

record!(
    /// Two or more datums used as one, in order.
    CompoundDatum {
        members: Vec<CompoundMember> [2, 4096],
        reduced: Option<ReducedDatum>,
    }
);

record!(
    /// A measured feature used directly as a datum.
    MeasuredDatum {
        feature: RefId,
        material: MaterialModifier,
        algorithm: Option<Algorithm>,
    }
);

choice!(
    /// What stands in one datum box of the frame.
    DatumTarget {
        /// One datum.
        Datum(DatumUse) = "datum",
        /// Several datums as one.
        Compound(CompoundDatum) = "compound",
        /// A nominal feature without a datum definition.
        NominalFeature(RefId) = "nominal_feature",
        /// A measured feature without a datum definition.
        MeasuredFeature(MeasuredDatum) = "measured_feature",
    }
);

choice!(
    /// Rank of a datum reference.
    DatumPrecedence {
        /// A QIF value.
        Known(PrecedenceRank) = "known",
        /// Given in words.
        Other(Text) = "other",
    }
);

record!(
    /// One datum box of the frame.
    DatumReference { precedence: DatumPrecedence, datum: DatumTarget }
);

record!(
    /// One segment of a tolerance frame. Which members a segment may and must have depends on
    /// the kind of tolerance and on whether it is the first segment ([`segment_rule`]).
    #[derive(Default)]
    CompositeSegment {
        /// The tolerance value. Only a form tolerance given per unit may lack it.
        tolerance: Option<Length>,
        /// The same value in the other unit system, as drawn.
        tolerance_dual: Option<Length>,
        per_unit: Option<PerUnit>,
        zone_shape: Option<ZoneShape>,
        material: Option<MaterialModifier>,
        size_characteristic: Option<RefId>,
        max_tolerance: Option<Length>,
        projected_zone: Option<Length>,
        outer_disposition: Option<Length>,
        unequal_zone: Option<Length>,
        offset_zone: Option<bool>,
        variable_angle: Option<bool>,
        to_point_tolerance: Option<Length>,
        to_point_outer_disposition: Option<Length>,
        to_point_unequal_zone: Option<Length>,
        orientation_only: Option<bool>,
        tangent_plane: Option<bool>,
        each_radial_element: Option<bool>,
        each_element: Option<bool>,
        not_convex: Option<bool>,
        extent: Option<Extent>,
        /// In frame order.
        datums: Vec<DatumReference> [0, 5],
        /// The designator of a lower segment.
        designator: Option<Text>,
    }
);

/// Most datum boxes in one segment.
pub const MAX_DATUMS: usize = 5;
/// Most degrees of freedom listed for one datum.
pub const MAX_DEGREES_OF_FREEDOM: usize = 6;
/// Deepest nesting of compound datums. QIF has no limit.
pub const MAX_COMPOUND_DEPTH: usize = 8;

/// What the schema says about the segments of one kind of tolerance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentRule {
    /// Members that must be there.
    pub must: &'static [&'static str],
    /// Members that may be there.
    pub may: &'static [&'static str],
    /// Shapes the zone may have, each with the details it may have.
    pub zones: &'static [(&'static str, &'static [&'static str])],
    /// Ways to give a tolerance per unit.
    pub per_unit: &'static [&'static str],
}

const fn rule(must: &'static [&'static str], may: &'static [&'static str]) -> SegmentRule {
    SegmentRule { must, may, zones: &[], per_unit: &[] }
}

const POSITION_ZONES: &[(&str, &[&str])] = &[
    ("spherical", &["dimensionality"]),
    ("diametrical", &["dimensionality", "direction", "elongated"]),
    ("non_diametrical", &["dimensionality", "direction", "boundary", "orientation", "coordinate_system"]),
];

/// The rule for the first segment of a kind (`lower == false`) or for its lower segments. `None`
/// if the kind has no such segment.
pub const fn segment_rule(kind: QifKind, lower: bool) -> Option<SegmentRule> {
    if lower {
        lower_rule(kind)
    } else {
        first_rule(kind)
    }
}

const fn lower_rule(kind: QifKind) -> Option<SegmentRule> {
    match kind {
        QifKind::Position => Some(SegmentRule {
            zones: POSITION_ZONES,
            ..rule(
                &["tolerance", "material", "zone_shape"],
                &["tolerance_dual", "datums", "designator", "max_tolerance", "projected_zone"],
            )
        }),
        QifKind::LineProfile | QifKind::PointProfile | QifKind::SurfaceProfile | QifKind::SurfaceProfileNonUniform => {
            Some(rule(&["tolerance"], &["tolerance_dual", "datums", "designator", "outer_disposition"]))
        }
        QifKind::Symmetry => Some(rule(&["tolerance"], &["tolerance_dual", "datums", "designator"])),
        _ => None,
    }
}

const fn first_rule(kind: QifKind) -> Option<SegmentRule> {
    Some(match kind {
        QifKind::Angularity | QifKind::Perpendicularity | QifKind::Parallelism => SegmentRule {
            zones: &[("diametrical", &["direction"]), ("planar", &["direction"])],
            ..rule(
                &["tolerance", "material", "zone_shape"],
                &[
                    "tolerance_dual",
                    "datums",
                    "size_characteristic",
                    "tangent_plane",
                    "max_tolerance",
                    "projected_zone",
                    "each_radial_element",
                    "each_element",
                ],
            )
        },
        QifKind::Straightness => SegmentRule {
            zones: &[("diametrical", &[]), ("non_diametrical", &["direction"])],
            per_unit: &["length"],
            ..rule(
                &["zone_shape"],
                &["tolerance", "tolerance_dual", "per_unit", "material", "size_characteristic", "max_tolerance"],
            )
        },
        QifKind::Flatness => SegmentRule {
            per_unit: &["area"],
            ..rule(
                &[],
                &[
                    "tolerance",
                    "tolerance_dual",
                    "per_unit",
                    "material",
                    "size_characteristic",
                    "max_tolerance",
                    "not_convex",
                ],
            )
        },
        QifKind::Circularity => SegmentRule {
            per_unit: &["angle", "arc_length"],
            ..rule(&[], &["tolerance", "tolerance_dual", "per_unit"])
        },
        QifKind::Cylindricity => SegmentRule {
            per_unit: &["angle", "arc_length", "polar_area", "area", "length"],
            ..rule(&[], &["tolerance", "tolerance_dual", "per_unit"])
        },
        QifKind::Conicity | QifKind::Ellipticity | QifKind::Sphericity | QifKind::Toroidicity | QifKind::OtherForm => {
            rule(&["tolerance"], &["tolerance_dual"])
        }
        QifKind::Position => SegmentRule {
            zones: POSITION_ZONES,
            ..rule(
                &["tolerance", "material", "zone_shape"],
                &[
                    "tolerance_dual",
                    "datums",
                    "size_characteristic",
                    "max_tolerance",
                    "projected_zone",
                    "to_point_tolerance",
                    "orientation_only",
                ],
            )
        },
        QifKind::CircularRunout | QifKind::TotalRunout | QifKind::Symmetry => {
            rule(&["tolerance"], &["tolerance_dual", "datums"])
        }
        QifKind::Coaxiality => SegmentRule {
            zones: &[("diametrical", &[]), ("non_diametrical", &[])],
            ..rule(&["tolerance", "zone_shape"], &["tolerance_dual", "datums"])
        },
        QifKind::Concentricity => SegmentRule {
            zones: &[("spherical", &[]), ("diametrical", &[]), ("non_diametrical", &[])],
            ..rule(&["tolerance", "zone_shape"], &["tolerance_dual", "datums"])
        },
        QifKind::PointProfile => rule(
            &["tolerance"],
            &[
                "tolerance_dual",
                "outer_disposition",
                "unequal_zone",
                "offset_zone",
                "variable_angle",
                "datums",
                "orientation_only",
            ],
        ),
        QifKind::LineProfile | QifKind::SurfaceProfile => rule(
            &["tolerance"],
            &[
                "tolerance_dual",
                "outer_disposition",
                "unequal_zone",
                "offset_zone",
                "variable_angle",
                "datums",
                "orientation_only",
                "extent",
            ],
        ),
        QifKind::SurfaceProfileNonUniform => rule(
            &["tolerance", "to_point_tolerance"],
            &[
                "tolerance_dual",
                "outer_disposition",
                "unequal_zone",
                "offset_zone",
                "variable_angle",
                "datums",
                "orientation_only",
                "to_point_outer_disposition",
                "to_point_unequal_zone",
            ],
        ),
        _ => return None,
    })
}

/// Most segments a frame of this kind can have; 0 if the kind has no frame.
pub const fn max_segments(kind: QifKind) -> usize {
    match kind {
        QifKind::Position
        | QifKind::LineProfile
        | QifKind::PointProfile
        | QifKind::SurfaceProfile
        | QifKind::SurfaceProfileNonUniform => 4,
        QifKind::Symmetry => 3,
        _ => match kind.family() {
            Family::Geometric => 1,
            _ => 0,
        },
    }
}

/// Members that the schema offers as alternatives.
pub const ALTERNATIVES: &[(&str, &str)] = &[
    ("outer_disposition", "unequal_zone"),
    ("to_point_outer_disposition", "to_point_unequal_zone"),
    ("each_radial_element", "each_element"),
];

record!(
    /// The parts of a feature control frame.
    FcfParts {
        /// The geometric tolerance.
        symbol: QifKind,
        /// The segments, top to bottom.
        segments: Vec<CompositeSegment> [1, 4],
    }
);

/// A feature control frame that the QIF 3.0 schema can express.
#[derive(Debug, Clone, PartialEq)]
pub struct FeatureControlFrame(FcfParts);

fn ensure(ok: bool, reason: &'static str) -> Result<(), ModelError> {
    if ok {
        Ok(())
    } else {
        Err(ModelError::InvalidFcf { reason })
    }
}

impl FeatureControlFrame {
    /// Refuses a tolerance below zero (`tolerance_below_zero`), which no part can meet. QIF can express it, so
    /// [`FeatureControlFrame::new`] accepts it; a command that takes a tolerance from a person asks here.
    pub fn check_tolerances(&self) -> Result<(), ModelError> {
        let per_unit = |p: &PerUnit| match p {
            PerUnit::Length(z) | PerUnit::ArcLength(z) => z.tolerance.quantity().si(),
            PerUnit::Angle(z) => z.tolerance.quantity().si(),
            PerUnit::Area(z) => z.tolerance.quantity().si(),
            PerUnit::PolarArea(z) => z.tolerance.quantity().si(),
        };
        let below = |s: &CompositeSegment| {
            let own = [&s.tolerance, &s.tolerance_dual, &s.max_tolerance, &s.to_point_tolerance];
            own.into_iter().flatten().any(|t| t.quantity().si() < 0.0)
                || s.per_unit.as_ref().is_some_and(|p| per_unit(p) < 0.0)
        };
        ensure(!self.0.segments.iter().any(below), "tolerance_below_zero")
    }

    /// Checks the parts (`invalid_fcf`).
    pub fn new(parts: FcfParts) -> Result<FeatureControlFrame, ModelError> {
        let max = max_segments(parts.symbol);
        ensure(max > 0, "not_a_geometric_tolerance")?;
        ensure(!parts.segments.is_empty(), "no_segment")?;
        ensure(parts.segments.len() <= max, "composite_segment_limit")?;
        for (i, segment) in parts.segments.iter().enumerate() {
            let rule = segment_rule(parts.symbol, i > 0)
                .ok_or(ModelError::InvalidFcf { reason: "composite_segment_limit" })?;
            check_segment(segment, &rule)?;
        }
        parts.check()?;
        Ok(FeatureControlFrame(parts))
    }

    /// The parts.
    pub fn parts(&self) -> &FcfParts {
        &self.0
    }

    /// Takes the parts out, for a change that is checked again.
    pub fn into_parts(self) -> FcfParts {
        self.0
    }
}

fn members(v: CValue) -> Map {
    match v {
        CValue::Obj(m) => m,
        _ => Map::new(),
    }
}

/// The case and content of a tagged choice, read from its JSON form.
fn case(v: CValue) -> (String, CValue) {
    members(v).into_iter().next().unwrap_or((String::new(), CValue::Null))
}

fn check_segment(segment: &CompositeSegment, rule: &SegmentRule) -> Result<(), ModelError> {
    // First, so that a deep compound datum ends here and not in the writer.
    check_datums(&segment.datums)?;
    let present = members(segment.to_value());
    let allowed = |k: &String| rule.must.contains(&k.as_str()) || rule.may.contains(&k.as_str());
    ensure(present.keys().all(allowed), "member_not_for_this_tolerance")?;
    ensure(rule.must.iter().all(|k| present.contains_key(*k)), "member_missing")?;
    let both = |(a, b): &(&str, &str)| present.contains_key(*a) && present.contains_key(*b);
    ensure(!ALTERNATIVES.iter().any(both), "alternatives_together")?;
    ensure(segment.tolerance.is_some() || segment.per_unit.is_some(), "no_tolerance")?;
    ensure(segment.tolerance.is_some() || segment.tolerance_dual.is_none(), "dual_without_tolerance")?;
    if let Some(p) = &segment.per_unit {
        ensure(rule.per_unit.contains(&case(p.to_value()).0.as_str()), "per_unit_not_for_this_tolerance")?;
    }
    if let Some(zone) = &segment.zone_shape {
        let (shape, detail) = case(zone.to_value());
        let may = rule.zones.iter().find(|(s, _)| *s == shape).map(|(_, may)| *may);
        let detail = members(detail);
        let fits = may.is_some_and(|may| detail.keys().all(|k| may.contains(&k.as_str())));
        ensure(fits, "zone_not_for_this_tolerance")?;
    }
    Ok(())
}

fn check_datums(datums: &[DatumReference]) -> Result<(), ModelError> {
    ensure(datums.len() <= MAX_DATUMS, "datum_limit")?;
    datums.iter().try_for_each(|d| match &d.datum {
        DatumTarget::Datum(d) => check_datum(d),
        DatumTarget::Compound(c) => check_compound(c, 1),
        DatumTarget::NominalFeature(_) | DatumTarget::MeasuredFeature(_) => Ok(()),
    })
}

fn check_datum(d: &DatumUse) -> Result<(), ModelError> {
    let (dof, iso) = (&d.degrees_of_freedom, &d.iso_degrees_of_freedom);
    ensure(dof.is_empty() || iso.is_empty(), "alternatives_together")?;
    ensure(dof.len().max(iso.len()) <= MAX_DEGREES_OF_FREEDOM, "degree_of_freedom_limit")
}

fn check_compound(c: &CompoundDatum, depth: usize) -> Result<(), ModelError> {
    ensure(depth <= MAX_COMPOUND_DEPTH, "compound_datum_too_deep")?;
    ensure(c.members.len() >= 2, "compound_datum_needs_two")?;
    c.members.iter().try_for_each(|m| match m {
        CompoundMember::Datum(d) => check_datum(d),
        CompoundMember::Compound(c) => check_compound(c, depth + 1),
    })
}

impl Wire for FeatureControlFrame {
    fn to_value(&self) -> CValue {
        self.0.to_value()
    }
    fn from_value(v: &CValue) -> Result<Self, ModelError> {
        FeatureControlFrame::new(FcfParts::from_value(v)?)
    }
    fn schema(defs: &mut Defs) -> CValue {
        FcfParts::schema(defs)
    }
}

record!(
    /// Characteristics that are evaluated together, or explicitly apart. A characteristic names
    /// its groups (`CharacteristicParts::simultaneous_groups`).
    SimultaneousGroup {
        id: RefId,
        requirement: SimultaneousRequirement,
        /// The lower segment the requirement is about; left out for the first.
        level: Option<CompositeLevel>,
    }
);
