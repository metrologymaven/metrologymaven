//! The entity-name tables and the classification of one instance by its part names.
//!
//! Names only; the tables carry no standards or recommended-practice text. Which names
//! count as PMI-related, and which of those the reader models, is pinned in the leaf's
//! "Pinned at build" section (spec/io/cad/pmi/read/NODE.md) [unverified: the complete
//! entity list is still to be confirmed against the CAx-IF recommended practices].

use crate::{PmiKind, UnsupportedReason};
use fid_io_step::Ident;

/// The geometric tolerance types (at most one per instance).
pub const TOLERANCE_TYPES: &[&str] = &[
    "ANGULARITY_TOLERANCE",
    "CIRCULAR_RUNOUT_TOLERANCE",
    "COAXIALITY_TOLERANCE",
    "CONCENTRICITY_TOLERANCE",
    "CYLINDRICITY_TOLERANCE",
    "FLATNESS_TOLERANCE",
    "LINE_PROFILE_TOLERANCE",
    "PARALLELISM_TOLERANCE",
    "PERPENDICULARITY_TOLERANCE",
    "POSITION_TOLERANCE",
    "ROUNDNESS_TOLERANCE",
    "STRAIGHTNESS_TOLERANCE",
    "SURFACE_PROFILE_TOLERANCE",
    "SYMMETRY_TOLERANCE",
    "TOTAL_RUNOUT_TOLERANCE",
];

/// The supported semantic entity names and their kinds. A semantic instance is supported
/// only when every part name is in this table.
pub const SUPPORTED: &[(&str, PmiKind)] = &[
    ("ALL_AROUND_SHAPE_ASPECT", PmiKind::ShapeAspect),
    ("ANGULARITY_TOLERANCE", PmiKind::Tolerance),
    ("ANGULAR_LOCATION", PmiKind::Dimension),
    ("ANGULAR_SIZE", PmiKind::Dimension),
    ("CIRCULAR_RUNOUT_TOLERANCE", PmiKind::Tolerance),
    ("COAXIALITY_TOLERANCE", PmiKind::Tolerance),
    ("COMPOSITE_GROUP_SHAPE_ASPECT", PmiKind::ShapeAspect),
    ("COMPOSITE_SHAPE_ASPECT", PmiKind::ShapeAspect),
    ("CONCENTRICITY_TOLERANCE", PmiKind::Tolerance),
    ("CYLINDRICITY_TOLERANCE", PmiKind::Tolerance),
    ("DATUM", PmiKind::Datum),
    ("DATUM_FEATURE", PmiKind::DatumFeature),
    ("DATUM_REFERENCE_COMPARTMENT", PmiKind::DatumReference),
    ("DATUM_REFERENCE_ELEMENT", PmiKind::DatumReference),
    (MODIFIER_WITH_VALUE, PmiKind::DatumReference),
    ("DATUM_SYSTEM", PmiKind::DatumSystem),
    ("DATUM_TARGET", PmiKind::DatumTarget),
    ("DIMENSIONAL_CHARACTERISTIC_REPRESENTATION", PmiKind::DimensionRepresentation),
    ("DIMENSIONAL_LOCATION", PmiKind::Dimension),
    ("DIMENSIONAL_SIZE", PmiKind::Dimension),
    ("DIMENSIONAL_SIZE_WITH_DATUM_FEATURE", PmiKind::Dimension),
    ("DIRECTED_DIMENSIONAL_LOCATION", PmiKind::Dimension),
    ("FLATNESS_TOLERANCE", PmiKind::Tolerance),
    ("GENERAL_DATUM_REFERENCE", PmiKind::DatumReference),
    ("GEOMETRIC_TOLERANCE", PmiKind::Tolerance),
    ("GEOMETRIC_TOLERANCE_RELATIONSHIP", PmiKind::ToleranceRelation),
    ("GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE", PmiKind::Tolerance),
    ("GEOMETRIC_TOLERANCE_WITH_DEFINED_AREA_UNIT", PmiKind::Tolerance),
    ("GEOMETRIC_TOLERANCE_WITH_DEFINED_UNIT", PmiKind::Tolerance),
    ("GEOMETRIC_TOLERANCE_WITH_MAXIMUM_TOLERANCE", PmiKind::Tolerance),
    ("GEOMETRIC_TOLERANCE_WITH_MODIFIERS", PmiKind::Tolerance),
    ("LIMITS_AND_FITS", PmiKind::LimitsAndFits),
    ("LINE_PROFILE_TOLERANCE", PmiKind::Tolerance),
    ("PARALLELISM_TOLERANCE", PmiKind::Tolerance),
    ("PERPENDICULARITY_TOLERANCE", PmiKind::Tolerance),
    ("PLACED_DATUM_TARGET_FEATURE", PmiKind::DatumTarget),
    ("PLUS_MINUS_TOLERANCE", PmiKind::PlusMinus),
    ("POSITION_TOLERANCE", PmiKind::Tolerance),
    ("PROJECTED_ZONE_DEFINITION", PmiKind::ToleranceZone),
    ("ROUNDNESS_TOLERANCE", PmiKind::Tolerance),
    ("RUNOUT_ZONE_DEFINITION", PmiKind::ToleranceZone),
    ("RUNOUT_ZONE_ORIENTATION", PmiKind::ToleranceZone),
    ("SHAPE_ASPECT", PmiKind::ShapeAspect),
    ("STRAIGHTNESS_TOLERANCE", PmiKind::Tolerance),
    ("SURFACE_PROFILE_TOLERANCE", PmiKind::Tolerance),
    ("SYMMETRY_TOLERANCE", PmiKind::Tolerance),
    ("TOLERANCE_VALUE", PmiKind::ToleranceValue),
    ("TOLERANCE_ZONE", PmiKind::ToleranceZone),
    ("TOLERANCE_ZONE_DEFINITION", PmiKind::ToleranceZone),
    ("TOLERANCE_ZONE_FORM", PmiKind::ToleranceZone),
    ("TOTAL_RUNOUT_TOLERANCE", PmiKind::Tolerance),
    ("UNEQUALLY_DISPOSED_GEOMETRIC_TOLERANCE", PmiKind::Tolerance),
];

/// Further PMI-related names that the word rules below do not catch (all unsupported).
pub const EXTRA_RELATED: &[&str] = &[
    "APEX",
    "CENTRE_OF_SYMMETRY",
    "EXTENSION",
    "EXTERNALLY_DEFINED_DIMENSION_DEFINITION",
    "GEOMETRIC_ALIGNMENT",
    "GEOMETRIC_INTERSECTION",
    "NON_UNIFORM_ZONE_DEFINITION",
    "PARALLEL_OFFSET",
    "PERPENDICULAR_TO",
    "TANGENT",
];

/// Dimensions of one feature; the others are between two.
pub const SIZES: &[&str] = &["ANGULAR_SIZE", "DIMENSIONAL_SIZE", SIZE_AND_DATUM];
/// A size that is a datum feature too. Written as one part it has the four attributes of a shape
/// aspect before those of the size.
pub const SIZE_AND_DATUM: &str = "DIMENSIONAL_SIZE_WITH_DATUM_FEATURE";

/// A modifier of a datum reference that has a value. It stands as an entity of its own.
pub const MODIFIER_WITH_VALUE: &str = "DATUM_REFERENCE_MODIFIER_WITH_VALUE";

/// Entities that tie one shape aspect to another. The attributes sit in the first part named here.
pub const RELATIONSHIPS: &[&str] = &["SHAPE_ASPECT_RELATIONSHIP", FEATURE_FOR_TARGET];
/// The relationship that gives a datum target (related) the aspect it lies on (relating).
pub const FEATURE_FOR_TARGET: &str = "FEATURE_FOR_DATUM_TARGET_RELATIONSHIP";

/// How a relationship is described that leads from a datum feature to the aspect it is.
pub const SAME_FEATURE: &str = "datum feature";

/// Shape-aspect names whose members (related aspects of a `SHAPE_ASPECT_RELATIONSHIP`)
/// contribute their geometry.
pub const COMPOSITE_ASPECTS: &[&str] =
    &["ALL_AROUND_SHAPE_ASPECT", "COMPOSITE_GROUP_SHAPE_ASPECT", "COMPOSITE_SHAPE_ASPECT"];

/// Usage entities that tie a shape aspect to geometry (or, for the associations, a
/// semantic item to a presentation). The attributes sit in the first part named here.
pub const USAGE_ROOT: &str = "ITEM_IDENTIFIED_REPRESENTATION_USAGE";
/// The types an identified item list may be written with.
pub const ITEM_LISTS: &[&str] = &["LIST_REPRESENTATION_ITEM", "SET_REPRESENTATION_ITEM"];
/// Usage entity names.
pub const USAGE_NAMES: &[&str] = &[
    "DRAUGHTING_MODEL_ITEM_ASSOCIATION",
    "DRAUGHTING_MODEL_ITEM_ASSOCIATION_WITH_PLACEHOLDER",
    "GEOMETRIC_ITEM_SPECIFIC_USAGE",
    "ITEM_IDENTIFIED_REPRESENTATION_USAGE",
];
/// The usage names that link a semantic item to a presentation.
pub const ASSOCIATION_NAMES: &[&str] =
    &["DRAUGHTING_MODEL_ITEM_ASSOCIATION", "DRAUGHTING_MODEL_ITEM_ASSOCIATION_WITH_PLACEHOLDER"];

/// How many attributes the types of dimensions, datums and tolerances declare themselves, and how many an instance of the type
/// alone has with those of its supertypes. The types of [`TOLERANCE_TYPES`] have none of their own and
/// four or, with a datum system, five.
pub const ATTRIBUTES: &[(&str, usize, usize)] = &[
    ("ALL_AROUND_SHAPE_ASPECT", 0, 4),
    ("ANGULAR_LOCATION", 1, 5),
    ("ANGULAR_SIZE", 1, 3),
    ("COMPOSITE_GROUP_SHAPE_ASPECT", 0, 4),
    ("COMPOSITE_SHAPE_ASPECT", 0, 4),
    ("DATUM", 1, 5),
    ("DATUM_FEATURE", 0, 4),
    ("DATUM_REFERENCE_COMPARTMENT", 0, 6),
    ("DATUM_REFERENCE_ELEMENT", 0, 6),
    (MODIFIER_WITH_VALUE, 2, 2),
    ("DATUM_SYSTEM", 1, 5),
    ("DATUM_TARGET", 1, 5),
    ("DIMENSIONAL_CHARACTERISTIC_REPRESENTATION", 2, 2),
    ("DIMENSIONAL_LOCATION", 0, 4),
    ("DIMENSIONAL_SIZE", 2, 2),
    (SIZE_AND_DATUM, 0, 6),
    ("DIRECTED_DIMENSIONAL_LOCATION", 0, 4),
    ("GENERAL_DATUM_REFERENCE", 2, 6),
    ("GEOMETRIC_TOLERANCE", 4, 4),
    ("GEOMETRIC_TOLERANCE_RELATIONSHIP", 4, 4),
    ("GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE", 1, 5),
    ("GEOMETRIC_TOLERANCE_WITH_DEFINED_AREA_UNIT", 2, 7),
    ("GEOMETRIC_TOLERANCE_WITH_DEFINED_UNIT", 1, 5),
    ("GEOMETRIC_TOLERANCE_WITH_MAXIMUM_TOLERANCE", 1, 6),
    ("GEOMETRIC_TOLERANCE_WITH_MODIFIERS", 1, 5),
    ("LIMITS_AND_FITS", 4, 4),
    ("PLACED_DATUM_TARGET_FEATURE", 0, 5),
    ("PLUS_MINUS_TOLERANCE", 2, 2),
    ("PROJECTED_ZONE_DEFINITION", 2, 4),
    ("RUNOUT_ZONE_DEFINITION", 1, 3),
    ("RUNOUT_ZONE_ORIENTATION", 1, 1),
    ("SHAPE_ASPECT", 4, 4),
    ("TOLERANCE_VALUE", 2, 2),
    ("TOLERANCE_ZONE", 2, 6),
    ("TOLERANCE_ZONE_DEFINITION", 2, 2),
    ("TOLERANCE_ZONE_FORM", 1, 1),
    ("UNEQUALLY_DISPOSED_GEOMETRIC_TOLERANCE", 1, 5),
];

/// The representation of a dimension.
pub const DIMENSION_SHAPE: &str = "SHAPE_DIMENSION_REPRESENTATION";
/// The name of a property that has a text of the drawing.
pub const TEXT_PROPERTY: &str = "semantic text";
/// The name of a property that checks what was read.
pub const VALIDATION_PROPERTY: &str = "pmi validation property";
/// The name of the text of a callout in such a property.
pub const CALLOUT_TEXT: &str = "equivalent unicode string";
/// The name of the list of its datums.
pub const CALLOUT_DATUMS: &str = "datum references";
/// A property of an item in a drawing.
pub const ITEM_WITHIN: &str = "CHARACTERIZED_ITEM_WITHIN_REPRESENTATION";
/// The names of the values of a dimension.
pub const VALUE_NAMES: &[&str] = &["lower limit", "nominal value", "upper limit"];

/// The kind of a supported semantic name.
pub fn supported_kind(name: &str) -> Option<PmiKind> {
    SUPPORTED.iter().find(|(n, _)| *n == name).map(|(_, k)| *k)
}

/// A presentation name: a callout, or an annotation occurrence.
pub fn is_presentation_name(name: &str) -> bool {
    is_callout_name(name)
        || name.ends_with("ANNOTATION_OCCURRENCE")
        || (name.starts_with("ANNOTATION_") && name.ends_with("_OCCURRENCE"))
}

/// A callout name (`DRAUGHTING_CALLOUT` or any `..._CALLOUT`).
pub fn is_callout_name(name: &str) -> bool {
    name == "DRAUGHTING_CALLOUT" || name.ends_with("_CALLOUT")
}

/// A semantic PMI-related name (supported or not).
pub fn is_semantic_name(name: &str) -> bool {
    if is_presentation_name(name) {
        return false;
    }
    if supported_kind(name).is_some() || EXTRA_RELATED.contains(&name) {
        return true;
    }
    if name == "DIMENSIONAL_EXPONENTS" || RELATIONSHIPS.contains(&name) {
        return false;
    }
    name.ends_with("SHAPE_ASPECT") || name.split('_').any(|w| w == "TOLERANCE" || w == "DATUM" || w == "DIMENSIONAL")
}

/// How the reader treats one instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Not PMI-related.
    NotPmi,
    /// A presentation item (linked or graphic-only, decided later).
    Presentation,
    /// A supported semantic item.
    Supported(PmiKind),
    /// A PMI-related item the reader does not model.
    Unsupported(PmiKind, UnsupportedReason),
}

impl Class {
    /// True for a definition an association may present: a supported or unsupported
    /// semantic item that is a characteristic, so not a bare shape aspect, not of unknown
    /// kind and not a presentation-semantic mix [unverified: against the CAx-IF
    /// recommended practices].
    pub(crate) fn is_characteristic(self) -> bool {
        match self {
            Class::Supported(k) => !matches!(k, PmiKind::ShapeAspect | PmiKind::Unknown | PmiKind::Presentation),
            Class::Unsupported(k, r) => {
                !matches!(k, PmiKind::ShapeAspect | PmiKind::Unknown | PmiKind::Presentation)
                    && r != UnsupportedReason::MixedPresentation
            }
            Class::Presentation | Class::NotPmi => false,
        }
    }
}

/// The single kind the supported names of an instance agree on (`ShapeAspect` yields to
/// any other kind), or `Unknown`.
fn kind_of(names: &[&Ident]) -> PmiKind {
    let mut kinds: Vec<PmiKind> = Vec::new();
    for n in names {
        if let Some(k) = supported_kind(n.as_str()) {
            if !kinds.contains(&k) {
                kinds.push(k);
            }
        }
    }
    // One instance is a size and a datum feature; the datum mapping finds it by its type.
    if names.iter().any(|n| n.as_str() == SIZE_AND_DATUM) {
        kinds.retain(|k| *k != PmiKind::DatumFeature);
    }
    if kinds.len() > 1 {
        kinds.retain(|k| *k != PmiKind::ShapeAspect);
    }
    match kinds.as_slice() {
        [k] => *k,
        _ => PmiKind::Unknown,
    }
}

/// Classifies an instance by its part names.
pub(crate) fn classify(names: &[&Ident]) -> Class {
    let has_p = names.iter().any(|n| is_presentation_name(n.as_str()));
    let has_s = names.iter().any(|n| is_semantic_name(n.as_str()));
    match (has_p, has_s) {
        (false, false) => return Class::NotPmi,
        (true, true) => return Class::Unsupported(kind_of(names), UnsupportedReason::MixedPresentation),
        (true, false) => return Class::Presentation,
        (false, true) => {}
    }
    if names.iter().any(|n| supported_kind(n.as_str()).is_none()) {
        return Class::Unsupported(kind_of(names), UnsupportedReason::TypeNotSupported);
    }
    let kind = kind_of(names);
    if kind == PmiKind::Unknown {
        return Class::Unsupported(kind, UnsupportedReason::MixedKinds);
    }
    let types = names.iter().filter(|n| TOLERANCE_TYPES.contains(&n.as_str())).count();
    if types > 1 {
        return Class::Unsupported(kind, UnsupportedReason::TwoToleranceTypes);
    }
    Class::Supported(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_table_is_sorted_and_unique() {
        assert!(SUPPORTED.windows(2).all(|w| matches!(w, [a, b] if a.0 < b.0)));
        assert!(TOLERANCE_TYPES.iter().all(|t| supported_kind(t) == Some(PmiKind::Tolerance)));
    }

    #[test]
    fn name_rules() {
        assert!(is_semantic_name("TOLERANCE_ZONE"));
        assert!(is_semantic_name("CENTRE_OF_SYMMETRY"));
        assert!(is_semantic_name("DERIVED_SHAPE_ASPECT"));
        assert!(!is_semantic_name("DIMENSIONAL_EXPONENTS"));
        assert!(!is_semantic_name("SHAPE_ASPECT_RELATIONSHIP"));
        assert!(!is_semantic_name("LENGTH_MEASURE_WITH_UNIT"));
        assert!(!is_semantic_name("DATUM_FEATURE_CALLOUT"));
        assert!(is_presentation_name("DATUM_FEATURE_CALLOUT"));
        assert!(is_presentation_name("TESSELLATED_ANNOTATION_OCCURRENCE"));
        assert!(is_presentation_name("ANNOTATION_FILL_AREA_OCCURRENCE"));
        assert!(!is_presentation_name("STYLED_ITEM"));
    }
}
