//! The characteristic: definition, nominal, item and measurement, as QIF splits it.

use super::enums::{
    DimensionDetermination, DimensionType, FitZone, IntersectionRelation, NonTolerance, PlaneRelation,
    ReferenceAssociation, ReferenceParameter, SectionModifier, SignificantDimension, StatusValue,
    TolerancedAssociation,
};
use super::fcf::{Algorithm, FeatureControlFrame};
use super::kind::{CharacteristicKind, Family, QifKind};
use super::wire::invalid;
use super::{Angle, DatumRefLabel, Defs, Length, ModelError, Note, Text, Wire};
use crate::chars::dprof::CharId;
use crate::drf::datum::RefId;
use fid_canon::CValue;

record!(
    /// A plane or direction that modifies a tolerance (ISO), given by its relation to a datum.
    PlaneReference {
        relation: PlaneRelation,
        datum: DatumRefLabel,
    }
);
record!(
    /// An intersection plane (ISO).
    IntersectionReference {
        relation: IntersectionRelation,
        datum: DatumRefLabel,
    }
);
record!(
    /// The reference feature of a form tolerance (ISO). The filter QIF allows here is not modelled.
    ReferenceElement {
        association: ReferenceAssociation,
        parameter: ReferenceParameter,
    }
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
    LimitsAndFits {
        zone: FitZone,
        form: Text,
        grade: Text,
    }
);
record!(
    /// Limits that are defined once elsewhere in the document.
    DefinedLimits {
        definition: RefId,
        as_limits: bool,
    }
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
record!(
    /// The characteristic applied to nominal features.
    #[derive(Default)]
    Nominal {
        target: Option<Target>,
        /// The same length in the other unit system, as drawn.
        target_dual: Option<Length>,
        features: Vec<RefId>,
        algorithm: Option<Algorithm>,
    }
);
record!(
    /// One instance to inspect.
    #[derive(Default)]
    Item {
        name: Option<Text>,
        designator: Option<Text>,
        features: Vec<RefId>,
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
    /// ResultRecords (`GDT.CHAR.RECORD`), never this.
    Measurement {
        status: Status,
        features: Vec<RefId>,
        devices: Vec<RefId>,
        nonconformance: Option<Note>,
    }
);
record!(
    /// A named text that travels with the characteristic (a QIF `Attributes` entry).
    ExtAttribute {
        name: Text,
        value: Text,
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
        ext_attrs: Vec<ExtAttribute>,
    }
);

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
            let dual = kind.is_some_and(QifKind::has_dual_target) && nominal.target.is_some();
            ensure(dual || nominal.target_dual.is_none(), "target_dual", "not_for_this_kind")?;
        }
        for (i, a) in parts.ext_attrs.iter().enumerate() {
            ensure(parts.ext_attrs[..i].iter().all(|b| b.name != a.name), "ext_attrs", "name_twice")?;
        }
        Ok(Characteristic(parts))
    }

    /// The parts.
    pub fn parts(&self) -> &CharacteristicParts {
        &self.0
    }

    /// Takes the parts out, for a change that is checked again.
    pub fn into_parts(self) -> CharacteristicParts {
        self.0
    }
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
