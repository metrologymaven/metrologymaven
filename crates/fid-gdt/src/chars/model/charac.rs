//! The characteristic: definition, nominal, item and measurement, as QIF splits it.

use super::enums::{
    AngleAnalysisMode, AngularCoordinateDirection, DimensionDetermination, DimensionType, DistanceAnalysisMode,
    FitZone, IntersectionRelation, LinearCoordinateDirection, NonTolerance, PlaneRelation, ReferenceAssociation,
    ReferenceParameter, SectionModifier, SignificantDimension, StatusValue, TolerancedAssociation,
};
use super::fcf::{Algorithm, Direction, FeatureControlFrame};
use super::kind::{CharacteristicKind, Family, QifKind};
use super::wire::invalid;
use super::{Angle, DatumRefLabel, Defs, Length, ModelError, Note, PlainDecimal, Text, Wire};
use crate::chars::dprof::CharId;
use crate::drf::datum::RefId;
use fid_canon::CValue;

record!(
    /// A plane or direction that modifies a tolerance (ISO), given by its relation to a datum.
    PlaneReference { relation: PlaneRelation, datum: DatumRefLabel }
);
record!(
    /// An intersection plane (ISO).
    IntersectionReference { relation: IntersectionRelation, datum: DatumRefLabel }
);
record!(
    /// The reference feature of a form tolerance (ISO). The filter QIF allows here is not modelled.
    ReferenceElement { association: ReferenceAssociation, parameter: ReferenceParameter }
);

record!(
    /// What QIF lets a characteristic definition say whatever its kind, and the ISO modifiers of
    /// geometric tolerances. An absent flag is not the same as `false`, so flags are optional.
    #[derive(Default)]
    Definition {
        name: Option<Text>,
        designator: Option<Text>,
        description: Option<Note>,
        free_state: Option<bool>,
        statistical: Option<bool>,
        common_zone: Option<bool>,
        common_tolerance: Option<bool>,
        median_feature: Option<bool>,
        envelope_requirement: Option<bool>,
        independency: Option<bool>,
        united_or_continuous_feature: Option<bool>,
        separate_zone: Option<bool>,
        toleranced_association: Option<TolerancedAssociation>,
        reference_element: Option<ReferenceElement>,
        direction_feature: Option<PlaneReference>,
        collection_plane: Option<PlaneReference>,
        intersection_plane: Option<IntersectionReference>,
        orientation_plane: Option<PlaneReference>,
    }
);

impl Definition {
    fn has_geometric_modifier(&self) -> bool {
        self.toleranced_association.is_some()
            || self.reference_element.is_some()
            || self.direction_feature.is_some()
            || self.collection_plane.is_some()
            || self.intersection_plane.is_some()
            || self.orientation_plane.is_some()
    }
}

record!(
    /// How a size is meant (ISO).
    #[derive(Default)]
    DimensionModifiers {
        determination: Option<DimensionDetermination>,
        significance: Option<SignificantDimension>,
        section: Option<SectionModifier>,
    }
);

record!(
    /// Limits of a length. With `as_limits` they are limits of size, else deviations.
    LengthLimits {
        max: Option<Length>,
        /// The same limit in the other unit system, as drawn.
        max_dual: Option<Length>,
        min: Option<Length>,
        min_dual: Option<Length>,
        as_limits: bool,
    }
);
record!(
    /// Limits of an angle. With `as_limits` they are limits of size, else deviations.
    AngleLimits {
        max: Option<Angle>,
        min: Option<Angle>,
        as_limits: bool,
    }
);
record!(
    /// A fit, for example a hole with form `H` and grade `7`.
    LimitsAndFits { zone: FitZone, form: Text, grade: Text }
);
record!(
    /// Limits that are defined once elsewhere in the document.
    DefinedLimits { definition: RefId, as_limits: bool }
);
choice!(
    /// How a dimension is limited.
    ToleranceLimits {
        /// Limits of length.
        Linear(LengthLimits) = "linear",
        /// Limits of angle.
        Angular(AngleLimits) = "angular",
        /// A fit (diameters only).
        Fit(LimitsAndFits) = "fit",
        /// Shared limits.
        Defined(DefinedLimits) = "defined",
        /// Not toleranced.
        NotToleranced(NonTolerance) = "not_toleranced",
    }
);
record!(
    /// The tolerance of a dimension.
    DimensionSpec {
        dimension_type: Option<DimensionType>,
        modifiers: Option<DimensionModifiers>,
        /// The controlled radius modifier (a radius only).
        controlled_radius: Option<bool>,
        limits: ToleranceLimits,
    }
);

choice!(
    /// A nominal value.
    Target {
        /// A length.
        Length(Length) = "length",
        /// An angle.
        Angle(Angle) = "angle",
    }
);
choice!(
    /// The coordinate that a coordinate characteristic is about.
    CoordinateDirection {
        /// Of a linear coordinate.
        Linear(LinearCoordinateDirection) = "linear",
        /// Of an angular coordinate.
        Angular(AngularCoordinateDirection) = "angular",
    }
);
choice!(
    /// In how many dimensions a distance or an angle between features is taken.
    AnalysisMode {
        /// Of an angle.
        Angle(AngleAnalysisMode) = "angle",
        /// Of a distance.
        Distance(DistanceAnalysisMode) = "distance",
    }
);
record!(
    /// A value in a unit that only the document defines.
    UserUnitValue { text: PlainDecimal, unit: Text }
);
record!(
    /// The target and limits of a characteristic with its own unit (QIF keeps both in the nominal).
    UserUnitTarget {
        value: UserUnitValue,
        max: Option<UserUnitValue>,
        min: Option<UserUnitValue>,
        as_limits: bool,
    }
);
record!(
    /// The characteristic applied to nominal features. The members from `coordinate_direction`
    /// to `user_unit` belong to the kinds that QIF demands them of ([`QifKind::nominal_member`]).
    #[derive(Default)]
    Nominal {
        /// The id of the nominal itself, if a document gave it one.
        id: Option<RefId>,
        target: Option<Target>,
        /// The same length in the other unit system, as drawn.
        target_dual: Option<Length>,
        coordinate_direction: Option<CoordinateDirection>,
        analysis_mode: Option<AnalysisMode>,
        /// The distance a taper is given over.
        distance: Option<Length>,
        /// The direction that a line profile is taken along.
        vector: Option<Direction>,
        user_unit: Option<UserUnitTarget>,
        features: Vec<RefId>,
        algorithm: Option<Algorithm>,
    }
);
record!(
    /// One instance to inspect.
    #[derive(Default)]
    Item {
        /// The id of the item itself, if a document gave it one.
        id: Option<RefId>,
        name: Option<Text>,
        designator: Option<Text>,
        features: Vec<RefId>,
        algorithm: Option<Algorithm>,
        devices: Vec<RefId>,
    }
);
choice!(
    /// The status an imported measurement states.
    Status {
        /// A QIF value.
        Known(StatusValue) = "known",
        /// Given in words.
        Other(Text) = "other",
    }
);
record!(
    /// What a QIF document says about a measured instance. Results of this software are
    /// ResultRecords (`GDT.CHAR.RECORD`), never this. Measured values are not held.
    Measurement {
        /// The id of the measurement itself, if the document gave it one.
        id: Option<RefId>,
        status: Status,
        features: Vec<RefId>,
        algorithm: Option<Algorithm>,
        devices: Vec<RefId>,
        nonconformance: Option<Note>,
    }
);
record!(
    /// A named text that travels with the characteristic (a QIF `Attributes` entry). Names may
    /// repeat, as in QIF.
    ExtAttribute {
        name: Text,
        /// Left out for an empty text.
        value: Option<Note>,
    }
);

record!(
    /// The parts of a characteristic.
    CharacteristicParts {
        id: CharId,
        kind: CharacteristicKind,
        definition: Definition,
        /// What to measure: required for the user-defined kinds whose name does not say it
        /// ([`QifKind::needs_description`]) and refused for any other.
        what_to_measure: Option<Note>,
        /// The tolerance frame: required for a geometric kind and refused for any other.
        fcf: Option<FeatureControlFrame>,
        /// The limits: required for a linear or angular kind and refused for any other.
        dimension: Option<DimensionSpec>,
        nominal: Option<Nominal>,
        item: Option<Item>,
        measurement: Option<Measurement>,
        /// The [`super::SimultaneousGroup`]s the characteristic belongs to. A composite tolerance
        /// can be in one group with its first segment and in others with its lower segments.
        simultaneous_groups: Vec<RefId>,
        ext_attrs: Vec<ExtAttribute>,
    }
);

record!(
    /// The parts without the identity, which `gdt.create_characteristic@1` gives.
    CharacteristicInput {
        kind: CharacteristicKind,
        definition: Definition,
        what_to_measure: Option<Note>,
        fcf: Option<FeatureControlFrame>,
        dimension: Option<DimensionSpec>,
        nominal: Option<Nominal>,
        item: Option<Item>,
        measurement: Option<Measurement>,
        simultaneous_groups: Vec<RefId>,
        ext_attrs: Vec<ExtAttribute>,
    }
);

impl CharacteristicInput {
    /// The parts with this identity.
    pub fn with_id(self, id: CharId) -> CharacteristicParts {
        let CharacteristicInput {
            kind,
            definition,
            what_to_measure,
            fcf,
            dimension,
            nominal,
            item,
            measurement,
            simultaneous_groups,
            ext_attrs,
        } = self;
        CharacteristicParts {
            id,
            kind,
            definition,
            what_to_measure,
            fcf,
            dimension,
            nominal,
            item,
            measurement,
            simultaneous_groups,
            ext_attrs,
        }
    }
}

impl From<CharacteristicParts> for CharacteristicInput {
    fn from(parts: CharacteristicParts) -> CharacteristicInput {
        let CharacteristicParts {
            id: _,
            kind,
            definition,
            what_to_measure,
            fcf,
            dimension,
            nominal,
            item,
            measurement,
            simultaneous_groups,
            ext_attrs,
        } = parts;
        CharacteristicInput {
            kind,
            definition,
            what_to_measure,
            fcf,
            dimension,
            nominal,
            item,
            measurement,
            simultaneous_groups,
            ext_attrs,
        }
    }
}

/// A characteristic whose parts agree with its kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Characteristic(CharacteristicParts);

fn ensure(ok: bool, at: &'static str, reason: &'static str) -> Result<(), ModelError> {
    if ok {
        Ok(())
    } else {
        Err(invalid(at, reason))
    }
}

impl Characteristic {
    /// Checks the parts (`invalid_characteristic`).
    pub fn new(parts: CharacteristicParts) -> Result<Characteristic, ModelError> {
        let kind = match &parts.kind {
            CharacteristicKind::Qif(k) => Some(*k),
            CharacteristicKind::Extension(_) => None,
        };
        let family = kind.map_or(Family::Other, QifKind::family);
        let geometric = family == Family::Geometric;
        ensure(parts.fcf.is_some() || !geometric, "fcf", "missing")?;
        ensure(parts.fcf.is_none() || geometric, "fcf", "not_for_this_kind")?;
        ensure(parts.fcf.as_ref().is_none_or(|f| Some(f.parts().symbol) == kind), "fcf", "other_symbol")?;
        ensure(geometric || !parts.definition.has_geometric_modifier(), "definition", "not_for_this_kind")?;
        let d = &parts.definition;
        ensure(d.toleranced_association.is_none() || d.reference_element.is_none(), "definition", "alternatives")?;

        let described = kind.is_some_and(QifKind::needs_description);
        ensure(parts.what_to_measure.is_some() || !described, "what_to_measure", "missing")?;
        ensure(parts.what_to_measure.is_none() || described, "what_to_measure", "not_for_this_kind")?;

        let sized = matches!(family, Family::Linear | Family::Angular);
        ensure(parts.dimension.is_some() || !sized, "dimension", "missing")?;
        ensure(parts.dimension.is_none() || sized, "dimension", "not_for_this_kind")?;
        if let Some(d) = &parts.dimension {
            check_limits(&d.limits, family, kind)?;
            let radius = d.controlled_radius.is_none() || kind == Some(QifKind::Radius);
            ensure(radius, "controlled_radius", "not_for_this_kind")?;
        }
        if let Some(nominal) = &parts.nominal {
            let want = kind.map_or(Family::Other, QifKind::target);
            let fits = match &nominal.target {
                Some(Target::Length(_)) => want == Family::Linear,
                Some(Target::Angle(_)) => want == Family::Angular,
                None => true,
            };
            ensure(fits, "target", "not_for_this_kind")?;
            let dual = kind.is_some_and(QifKind::has_dual_target);
            ensure(dual || nominal.target_dual.is_none(), "target_dual", "not_for_this_kind")?;
            check_nominal_members(nominal, kind.and_then(QifKind::nominal_member))?;
        }
        parts.check()?;
        Ok(Characteristic(parts))
    }

    /// The parts.
    pub fn parts(&self) -> &CharacteristicParts {
        &self.0
    }

    /// Refuses a lower limit above the upper one (`min_above_max`). QIF can express that, so
    /// [`Characteristic::new`] accepts it; a command that takes limits from a person asks here.
    /// The SI values are compared: limits closer than one rounding count as equal.
    pub fn check_limit_order(&self) -> Result<(), ModelError> {
        let si = |q: &Option<Length>| q.as_ref().map(|q| q.quantity().si());
        let pairs = match self.0.dimension.as_ref().map(|d| &d.limits) {
            Some(ToleranceLimits::Linear(l)) => [(si(&l.min), si(&l.max)), (si(&l.min_dual), si(&l.max_dual))],
            Some(ToleranceLimits::Angular(l)) => {
                let si = |q: &Option<Angle>| q.as_ref().map(|q| q.quantity().si());
                [(si(&l.min), si(&l.max)), (None, None)]
            }
            _ => return Ok(()),
        };
        let reversed = |(min, max): &(Option<f64>, Option<f64>)| matches!((min, max), (Some(a), Some(b)) if a > b);
        ensure(!pairs.iter().any(reversed), "limits", "min_above_max")
    }

    /// Takes the parts out, for a change that is checked again.
    pub fn into_parts(self) -> CharacteristicParts {
        self.0
    }
}

/// The nominal has the one member its kind must have and no such member of another kind.
fn check_nominal_members(nominal: &Nominal, must: Option<&str>) -> Result<(), ModelError> {
    let direction = nominal.coordinate_direction.as_ref().map(|d| match d {
        CoordinateDirection::Linear(_) => "coordinate_direction/linear",
        CoordinateDirection::Angular(_) => "coordinate_direction/angular",
    });
    let mode = nominal.analysis_mode.as_ref().map(|m| match m {
        AnalysisMode::Angle(_) => "analysis_mode/angle",
        AnalysisMode::Distance(_) => "analysis_mode/distance",
    });
    let distance = nominal.distance.as_ref().map(|_| "distance");
    let vector = nominal.vector.as_ref().map(|_| "vector");
    let unit = nominal.user_unit.as_ref().map(|_| "user_unit");
    let present = [direction, mode, distance, vector, unit];
    ensure(present.iter().flatten().all(|m| Some(*m) == must), "nominal", "member_not_for_this_kind")?;
    ensure(must.is_none() || present.contains(&must), "nominal", "member_missing")?;
    let limited = nominal.user_unit.as_ref().is_none_or(|u| u.max.is_some() || u.min.is_some());
    ensure(limited, "user_unit", "no_limit")
}

fn check_limits(limits: &ToleranceLimits, family: Family, kind: Option<QifKind>) -> Result<(), ModelError> {
    match limits {
        ToleranceLimits::Linear(l) => {
            ensure(family == Family::Linear, "limits", "other_quantity")?;
            ensure(l.max.is_some() || l.min.is_some(), "limits", "no_limit")?;
            let max = l.max.is_some() || l.max_dual.is_none();
            ensure(max && (l.min.is_some() || l.min_dual.is_none()), "limits", "dual_without_limit")
        }
        ToleranceLimits::Angular(l) => {
            ensure(family == Family::Angular, "limits", "other_quantity")?;
            ensure(l.max.is_some() || l.min.is_some(), "limits", "no_limit")
        }
        ToleranceLimits::Fit(_) => ensure(kind == Some(QifKind::Diameter), "limits", "fit_only_for_diameter"),
        ToleranceLimits::Defined(_) | ToleranceLimits::NotToleranced(_) => Ok(()),
    }
}

impl Wire for Characteristic {
    fn to_value(&self) -> CValue {
        self.0.to_value()
    }
    fn from_value(v: &CValue) -> Result<Self, ModelError> {
        Characteristic::new(CharacteristicParts::from_value(v)?)
    }
    fn schema(defs: &mut Defs) -> CValue {
        CharacteristicParts::schema(defs)
    }
}
