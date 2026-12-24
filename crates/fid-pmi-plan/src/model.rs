#![forbid(unsafe_code)]

//! Deterministic (`D0`) compiled inspection-plan IR extracted from STEP AP242 semantic PMI.
//!
//! Every numeric tolerance and nominal preserves its exact authored STEP lexeme without
//! `f64` round-tripping; every untrusted string from the CAD file stays wrapped in
//! [`UntrustedText`] (`CONSTITUTION C6`); 64-bit STEP entity numbers serialize losslessly
//! via [`CValue::U64`]; and every unsupported, incompatible, or ambiguous construct is
//! recorded explicitly in [`CompiledPmiPlan::unsupported`] rather than dropped silently.

use crate::error::PmiPlanError;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_io_pmi::context::{Dialect, ProposedSpecContext, Source};
use fid_io_pmi::ValueUnit;
use fid_io_reg::UntrustedText;
use fid_io_step::{AngleUnit, StepLengthUnit};
use fid_project::Uuid;
use fid_types::Digest;
use std::collections::BTreeMap;

/// Checked-in one-to-one STEP AP242 → QIF 3.0 datum modifier table.
///
/// Any modifier absent from this table, or not faithfully representable in QIF 3.0 without
/// losing semantics, fails closed: the containing datum reference frame is emitted as
/// [`UnsupportedItem`] with no partial DRF.
pub const DATUM_MODIFIER_TABLE: &[(&str, DatumModifierKind)] = &[
    ("ANY_CROSS_SECTION", DatumModifierKind::AnyCrossSection),
    ("ANY_LONGITUDINAL_SECTION", DatumModifierKind::AnyLongitudinalSection),
    ("BASIC", DatumModifierKind::Basic),
    ("CONTACTING_FEATURE", DatumModifierKind::ContactingFeature),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_U", DatumModifierKind::DofU),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_V", DatumModifierKind::DofV),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_W", DatumModifierKind::DofW),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_X", DatumModifierKind::DofX),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_Y", DatumModifierKind::DofY),
    ("DEGREE_OF_FREEDOM_CONSTRAINT_Z", DatumModifierKind::DofZ),
    ("DISTANCE_VARIABLE", DatumModifierKind::DistanceVariable),
    ("FREE_STATE", DatumModifierKind::FreeState),
    ("LEAST_MATERIAL_BOUNDARY", DatumModifierKind::LeastMaterial),
    ("LEAST_MATERIAL_REQUIREMENT", DatumModifierKind::LeastMaterial),
    ("MAJOR_DIAMETER", DatumModifierKind::MajorDiameter),
    ("MAXIMUM_MATERIAL_BOUNDARY", DatumModifierKind::MaximumMaterial),
    ("MAXIMUM_MATERIAL_REQUIREMENT", DatumModifierKind::MaximumMaterial),
    ("MINOR_DIAMETER", DatumModifierKind::MinorDiameter),
    ("PITCH_DIAMETER", DatumModifierKind::PitchDiameter),
    ("PROJECTED", DatumModifierKind::Projected),
    ("REGARDLESS_OF_FEATURE_SIZE", DatumModifierKind::Regardless),
    ("REGARDLESS_OF_MATERIAL_BOUNDARY", DatumModifierKind::Regardless),
    ("TRANSLATION", DatumModifierKind::Translation),
];

/// Checked-in one-to-one STEP AP242 → QIF 3.0 geometric tolerance modifier table.
///
/// Any modifier absent from this table, or inapplicable/unemittable for the target tolerance
/// kind, fails closed to [`UnsupportedItem`] and creates no characteristic.
pub const TOL_MODIFIER_TABLE: &[(&str, TolModifierKind)] = &[
    ("ANY_CROSS_SECTION", TolModifierKind::AnyCrossSection),
    ("COMBINED_ZONE", TolModifierKind::CommonZone),
    ("COMMON_ZONE", TolModifierKind::CommonZone),
    ("ENVELOPE_REQUIREMENT", TolModifierKind::EnvelopeRequirement),
    ("FREE_STATE", TolModifierKind::FreeState),
    ("INDEPENDENCY", TolModifierKind::Independency),
    ("LEAST_MATERIAL_REQUIREMENT", TolModifierKind::LeastMaterial),
    ("MAXIMUM_MATERIAL_REQUIREMENT", TolModifierKind::MaximumMaterial),
    ("NOT_CONVEX", TolModifierKind::NotConvex),
    ("PROJECTED_TOLERANCE_ZONE", TolModifierKind::ProjectedZone),
    ("RECIPROCITY_REQUIREMENT", TolModifierKind::Reciprocity),
    ("REGARDLESS_OF_FEATURE_SIZE", TolModifierKind::Regardless),
    ("SEPARATE_REQUIREMENT", TolModifierKind::SeparateZone),
    ("STATISTICAL_TOLERANCE", TolModifierKind::Statistical),
    ("TANGENT_PLANE", TolModifierKind::TangentPlane),
    ("UNEQUALLY_DISPOSED", TolModifierKind::UnequallyDisposed),
];

/// Checked-in one-to-one STEP AP242 geometric tolerance entity name → [`GeomTolKind`] table.
pub const TOL_TYPE_TABLE: &[(&str, GeomTolKind)] = &[
    ("ANGULARITY_TOLERANCE", GeomTolKind::Angularity),
    ("CIRCULAR_RUNOUT_TOLERANCE", GeomTolKind::CircularRunout),
    ("COAXIALITY_TOLERANCE", GeomTolKind::Coaxiality),
    ("CONCENTRICITY_TOLERANCE", GeomTolKind::Concentricity),
    ("CYLINDRICITY_TOLERANCE", GeomTolKind::Cylindricity),
    ("FLATNESS_TOLERANCE", GeomTolKind::Flatness),
    ("LINE_PROFILE_TOLERANCE", GeomTolKind::LineProfile),
    ("PARALLELISM_TOLERANCE", GeomTolKind::Parallelism),
    ("PERPENDICULARITY_TOLERANCE", GeomTolKind::Perpendicularity),
    ("POSITION_TOLERANCE", GeomTolKind::Position),
    ("ROUNDNESS_TOLERANCE", GeomTolKind::Roundness),
    ("STRAIGHTNESS_TOLERANCE", GeomTolKind::Straightness),
    ("SURFACE_PROFILE_TOLERANCE", GeomTolKind::SurfaceProfile),
    ("SYMMETRY_TOLERANCE", GeomTolKind::Symmetry),
    ("TOTAL_RUNOUT_TOLERANCE", GeomTolKind::TotalRunout),
];

/// Checked-in one-to-one STEP AP242 dimension kind → [`DimKind`] table.
pub const DIM_KIND_TABLE: &[(&str, DimKind)] = &[
    ("angle", DimKind::AngleBetween),
    ("angular distance", DimKind::AngleBetween),
    ("angular location", DimKind::AngleBetween),
    ("curved distance", DimKind::Length),
    ("diameter", DimKind::Diameter),
    ("distance", DimKind::DistanceBetween),
    ("height", DimKind::Length),
    ("length", DimKind::Length),
    ("linear distance", DimKind::DistanceBetween),
    ("radius", DimKind::Radius),
    ("spherical diameter", DimKind::Diameter),
    ("spherical radius", DimKind::Radius),
    ("thickness", DimKind::Length),
    ("width", DimKind::Length),
];

/// Checked-in exact STEP AP242 `TOLERANCE_ZONE_FORM.name` → [`ZoneShape`] table.
///
/// Exact lowercase match only (never substring matching, so `"non-spherical"` or unknown
/// zone forms fail closed and remain in `unsupported`).
pub const ZONE_FORM_TABLE: &[(&str, ZoneShape)] = &[
    ("between two parallel lines", ZoneShape::NonDiametrical),
    ("between two parallel planes", ZoneShape::Planar),
    ("cylindrical", ZoneShape::Diametrical),
    ("cylindrical or circular", ZoneShape::Diametrical),
    ("non-cylindrical", ZoneShape::NonDiametrical),
    ("planar", ZoneShape::Planar),
    ("spherical", ZoneShape::Spherical),
    ("within a circle", ZoneShape::Diametrical),
    ("within a cylinder", ZoneShape::Diametrical),
    ("within a sphere", ZoneShape::Spherical),
];

/// Looks up a STEP AP242 datum modifier enum name in [`DATUM_MODIFIER_TABLE`].
pub fn lookup_datum_modifier(step_name: &str) -> Option<DatumModifierKind> {
    DATUM_MODIFIER_TABLE.iter().find(|&&(k, _)| k == step_name).map(|&(_, v)| v)
}

/// Looks up a STEP AP242 tolerance modifier enum name in [`TOL_MODIFIER_TABLE`].
pub fn lookup_tol_modifier(step_name: &str) -> Option<TolModifierKind> {
    TOL_MODIFIER_TABLE.iter().find(|&&(k, _)| k == step_name).map(|&(_, v)| v)
}

/// Looks up a STEP AP242 geometric tolerance entity name in [`TOL_TYPE_TABLE`].
pub fn lookup_tol_type(step_name: &str) -> Option<GeomTolKind> {
    TOL_TYPE_TABLE.iter().find(|&&(k, _)| k == step_name).map(|&(_, v)| v)
}

/// Looks up a STEP AP242 dimension kind name (ASCII case-insensitive) in [`DIM_KIND_TABLE`].
pub fn lookup_dim_kind(step_name: &str) -> Option<DimKind> {
    let lower = step_name.trim().to_ascii_lowercase();
    DIM_KIND_TABLE.iter().find(|&&(k, _)| k == lower).map(|&(_, v)| v)
}

/// Looks up a STEP AP242 `TOLERANCE_ZONE_FORM` name (exact lowercase) in [`ZONE_FORM_TABLE`].
pub fn lookup_zone_form(step_name: &str) -> Option<ZoneShape> {
    let lower = step_name.trim().to_ascii_lowercase();
    ZONE_FORM_TABLE.iter().find(|&&(k, _)| k == lower).map(|&(_, v)| v)
}

/// Datum modifier carried faithfully without standards interpretation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DatumModifierKind {
    MaximumMaterial,
    LeastMaterial,
    Regardless,
    AnyCrossSection,
    AnyLongitudinalSection,
    Basic,
    ContactingFeature,
    DistanceVariable,
    FreeState,
    MinorDiameter,
    MajorDiameter,
    PitchDiameter,
    Projected,
    Translation,
    DofX,
    DofY,
    DofZ,
    DofU,
    DofV,
    DofW,
}

impl DatumModifierKind {
    /// Stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MaximumMaterial => "maximum_material",
            Self::LeastMaterial => "least_material",
            Self::Regardless => "regardless",
            Self::AnyCrossSection => "any_cross_section",
            Self::AnyLongitudinalSection => "any_longitudinal_section",
            Self::Basic => "basic",
            Self::ContactingFeature => "contacting_feature",
            Self::DistanceVariable => "distance_variable",
            Self::FreeState => "free_state",
            Self::MinorDiameter => "minor_diameter",
            Self::MajorDiameter => "major_diameter",
            Self::PitchDiameter => "pitch_diameter",
            Self::Projected => "projected",
            Self::Translation => "translation",
            Self::DofX => "dof_x",
            Self::DofY => "dof_y",
            Self::DofZ => "dof_z",
            Self::DofU => "dof_u",
            Self::DofV => "dof_v",
            Self::DofW => "dof_w",
        }
    }

    /// True if `qif_emit` emits a lossless QIF 3.0 element for this modifier on `DatumType`.
    /// Any modifier returning `false` fails closed to `UnsupportedItem` instead of dropping silently.
    pub fn is_emittable_in_qif(self) -> bool {
        matches!(
            self,
            Self::MaximumMaterial
                | Self::LeastMaterial
                | Self::Regardless
                | Self::Translation
                | Self::MajorDiameter
                | Self::MinorDiameter
                | Self::PitchDiameter
                | Self::AnyCrossSection
                | Self::AnyLongitudinalSection
                | Self::ContactingFeature
                | Self::DistanceVariable
        )
    }

    /// QIF 3.0 `DiameterModifierEnumType` value (`MD`/`LD`/`PD`), if this is a diameter modifier.
    pub fn qif_diameter_modifier(self) -> Option<&'static str> {
        match self {
            Self::MajorDiameter => Some("MD"),
            Self::MinorDiameter => Some("LD"),
            Self::PitchDiameter => Some("PD"),
            _ => None,
        }
    }

    /// QIF 3.0 `SectionModifierEnumType` value (`ACS`/`ALS`), if this is a section modifier.
    pub fn qif_section_modifier(self) -> Option<&'static str> {
        match self {
            Self::AnyCrossSection => Some("ACS"),
            Self::AnyLongitudinalSection => Some("ALS"),
            _ => None,
        }
    }
}

/// Geometric tolerance modifier carried faithfully without standards interpretation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TolModifierKind {
    MaximumMaterial,
    LeastMaterial,
    Regardless,
    FreeState,
    Statistical,
    TangentPlane,
    ProjectedZone,
    CommonZone,
    Independency,
    EnvelopeRequirement,
    NotConvex,
    SeparateZone,
    UnequallyDisposed,
    Reciprocity,
    AnyCrossSection,
}

impl TolModifierKind {
    /// Stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MaximumMaterial => "maximum_material",
            Self::LeastMaterial => "least_material",
            Self::Regardless => "regardless",
            Self::FreeState => "free_state",
            Self::Statistical => "statistical",
            Self::TangentPlane => "tangent_plane",
            Self::ProjectedZone => "projected_zone",
            Self::CommonZone => "common_zone",
            Self::Independency => "independency",
            Self::EnvelopeRequirement => "envelope_requirement",
            Self::NotConvex => "not_convex",
            Self::SeparateZone => "separate_zone",
            Self::UnequallyDisposed => "unequally_disposed",
            Self::Reciprocity => "reciprocity",
            Self::AnyCrossSection => "any_cross_section",
        }
    }

    /// True if `qif_emit` emits this modifier losslessly on `kind`'s QIF 3.0 definition.
    /// Returning `false` fails closed to `UnsupportedItem` so no modifier is ever dropped.
    pub fn is_emittable_for(self, kind: GeomTolKind) -> bool {
        match self {
            Self::FreeState
            | Self::Statistical
            | Self::CommonZone
            | Self::EnvelopeRequirement
            | Self::Independency
            | Self::SeparateZone => true,
            Self::NotConvex => kind == GeomTolKind::Flatness,
            Self::TangentPlane => {
                matches!(kind, GeomTolKind::Perpendicularity | GeomTolKind::Parallelism | GeomTolKind::Angularity)
            }
            Self::MaximumMaterial | Self::LeastMaterial | Self::Regardless => matches!(
                kind,
                GeomTolKind::Position
                    | GeomTolKind::Perpendicularity
                    | GeomTolKind::Parallelism
                    | GeomTolKind::Angularity
                    | GeomTolKind::Flatness
                    | GeomTolKind::Straightness
            ),
            Self::ProjectedZone | Self::UnequallyDisposed | Self::Reciprocity | Self::AnyCrossSection => false,
        }
    }
}

/// QIF 3.0 `MaterialModifierEnumType` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MaterialCondition {
    Maximum,
    Least,
    Regardless,
    None,
}

impl MaterialCondition {
    /// Exact QIF 3.0 XSD enumeration spelling.
    pub fn qif_enum(self) -> &'static str {
        match self {
            Self::Maximum => "MAXIMUM",
            Self::Least => "LEAST",
            Self::Regardless => "REGARDLESS",
            Self::None => "NONE",
        }
    }

    /// Short GD&T callout suffix (`(M)`, `(L)`, or empty).
    pub fn callout_suffix(self) -> &'static str {
        match self {
            Self::Maximum => "(M)",
            Self::Least => "(L)",
            Self::Regardless | Self::None => "",
        }
    }
}

/// Exact authored numeric value plus its resolved unit context (never round-tripped via `f64`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoredScalar {
    /// Exact authored STEP lexeme (e.g. `"0.05"`, `"-0.1"`, `"5.E-01"`).
    pub lexeme: String,
    /// Exact decimal expansion suitable for `xs:decimal` in QIF 3.0 XML (computed purely by
    /// digit shifting with zero `f64` rounding).
    pub xml_decimal: String,
    /// Unit from the STEP representation context.
    pub unit: ValueUnit,
}

impl AuthoredScalar {
    /// Builds an [`AuthoredScalar`] from an authored STEP lexeme and unit, validating that
    /// the lexeme is a syntactically well-formed decimal/scientific number and computing its
    /// exact `xs:decimal` form without floating-point conversion.
    pub fn from_lexeme(lexeme: &str, unit: ValueUnit) -> Option<Self> {
        let trimmed = lexeme.trim();
        let xml_decimal = exact_lexeme_to_xs_decimal(trimmed)?;
        Some(Self { lexeme: trimmed.to_string(), xml_decimal, unit })
    }

    /// Unit label (`mm`, `um`, `in`, `radian`, `degree`, or `unresolved`).
    pub fn unit_str(&self) -> &'static str {
        self.unit.as_str()
    }
}

/// Converts a STEP real/integer lexeme (`[+-]?(\d+\.?\d*|\.\d+)([Ee][+-]?\d+)?`) into an
/// exact `xs:decimal` string by decimal-point shifting only (zero `f64` arithmetic).
pub fn exact_lexeme_to_xs_decimal(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 128 {
        return None;
    }
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (false, r)
    } else {
        (false, s)
    };
    let (mantissa, exp_part) = match rest.find(['e', 'E']) {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    if mantissa.is_empty() {
        return None;
    }
    let (int_part, frac_part) = match mantissa.find('.') {
        Some(dot) => {
            if mantissa[dot + 1..].contains('.') {
                return None;
            }
            (&mantissa[..dot], &mantissa[dot + 1..])
        }
        None => (mantissa, ""),
    };
    if (int_part.is_empty() && frac_part.is_empty())
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }

    // Fast path: no scientific exponent — keep authored decimal digits verbatim, dropping a
    // trailing dot for STEP's `10.` form and adding a leading `0` for `.25`.
    if exp_part.is_none() {
        let mut out = String::with_capacity(s.len() + 2);
        if neg {
            out.push('-');
        }
        if int_part.is_empty() {
            out.push('0');
        } else {
            out.push_str(int_part);
        }
        if !frac_part.is_empty() {
            out.push('.');
            out.push_str(frac_part);
        }
        return Some(out);
    }

    let exp: i32 = exp_part?.parse().ok()?;
    // Guard against absurd exponents that would explode output length.
    if !(-64..=64).contains(&exp) {
        return None;
    }
    let mut digits = String::with_capacity(int_part.len() + frac_part.len());
    digits.push_str(int_part);
    digits.push_str(frac_part);
    let trimmed_start = digits.trim_start_matches('0');
    if trimmed_start.is_empty() {
        return Some(if neg { "-0".to_string() } else { "0".to_string() });
    }
    let leading_zeros = digits.len() - trimmed_start.len();
    let base_dec_pos = (int_part.len() as i32) - (leading_zeros as i32);
    let new_dec_pos = base_dec_pos + exp;

    let mut out = String::with_capacity(trimmed_start.len() + 16);
    if neg {
        out.push('-');
    }
    if new_dec_pos <= 0 {
        out.push_str("0.");
        for _ in 0..(-new_dec_pos) {
            out.push('0');
        }
        out.push_str(trimmed_start);
    } else if (new_dec_pos as usize) >= trimmed_start.len() {
        out.push_str(trimmed_start);
        for _ in 0..((new_dec_pos as usize) - trimmed_start.len()) {
            out.push('0');
        }
    } else {
        let split = new_dec_pos as usize;
        out.push_str(&trimmed_start[..split]);
        out.push('.');
        out.push_str(&trimmed_start[split..]);
    }
    Some(out)
}

/// Supported geometric tolerance categories (ISO 1101 / ASME Y14.5 / AP242).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GeomTolKind {
    Flatness,
    Straightness,
    Roundness,
    Cylindricity,
    SurfaceProfile,
    LineProfile,
    Perpendicularity,
    Parallelism,
    Angularity,
    Position,
    Concentricity,
    Coaxiality,
    Symmetry,
    CircularRunout,
    TotalRunout,
}

impl GeomTolKind {
    /// Stable snake_case identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flatness => "flatness",
            Self::Straightness => "straightness",
            Self::Roundness => "roundness",
            Self::Cylindricity => "cylindricity",
            Self::SurfaceProfile => "surface_profile",
            Self::LineProfile => "line_profile",
            Self::Perpendicularity => "perpendicularity",
            Self::Parallelism => "parallelism",
            Self::Angularity => "angularity",
            Self::Position => "position",
            Self::Concentricity => "concentricity",
            Self::Coaxiality => "coaxiality",
            Self::Symmetry => "symmetry",
            Self::CircularRunout => "circular_runout",
            Self::TotalRunout => "total_runout",
        }
    }

    /// QIF 3.0 characteristic prefix (`<Prefix>Characteristic{Definition,Nominal,Item}`).
    pub fn qif_prefix(self) -> &'static str {
        match self {
            Self::Flatness => "Flatness",
            Self::Straightness => "Straightness",
            Self::Roundness => "Circularity",
            Self::Cylindricity => "Cylindricity",
            Self::SurfaceProfile => "SurfaceProfile",
            Self::LineProfile => "LineProfile",
            Self::Perpendicularity => "Perpendicularity",
            Self::Parallelism => "Parallelism",
            Self::Angularity => "Angularity",
            Self::Position => "Position",
            Self::Concentricity => "Concentricity",
            Self::Coaxiality => "Coaxiality",
            Self::Symmetry => "Symmetry",
            Self::CircularRunout => "CircularRunout",
            Self::TotalRunout => "TotalRunout",
        }
    }

    /// Registry evaluation command emitted into `fid-program`.
    pub fn eval_command(self) -> &'static str {
        match self {
            Self::Flatness => "check.eval_flatness",
            Self::Straightness => "check.eval_straightness",
            Self::Roundness => "check.eval_roundness",
            Self::Cylindricity => "check.eval_cylindricity",
            Self::SurfaceProfile => "check.eval_surface_profile",
            Self::LineProfile => "check.eval_line_profile",
            Self::Perpendicularity => "check.eval_perpendicularity",
            Self::Parallelism => "check.eval_parallelism",
            Self::Angularity => "check.eval_angularity",
            Self::Position => "check.eval_position",
            Self::Concentricity => "check.eval_concentricity",
            Self::Coaxiality => "check.eval_coaxiality",
            Self::Symmetry => "check.eval_symmetry",
            Self::CircularRunout => "check.eval_circular_runout",
            Self::TotalRunout => "check.eval_total_runout",
        }
    }

    /// Inspection planning category for topological scheduling.
    pub fn step_category(self) -> InspectionStepKind {
        match self {
            Self::Flatness | Self::Straightness | Self::Roundness | Self::Cylindricity => {
                InspectionStepKind::EvaluateForm
            }
            Self::Perpendicularity | Self::Parallelism | Self::Angularity => InspectionStepKind::EvaluateOrientation,
            Self::SurfaceProfile | Self::LineProfile => InspectionStepKind::EvaluateProfile,
            Self::Position | Self::Concentricity | Self::Coaxiality | Self::Symmetry => {
                InspectionStepKind::EvaluateLocation
            }
            Self::CircularRunout | Self::TotalRunout => InspectionStepKind::EvaluateRunout,
        }
    }

    /// True if this tolerance category is inherently form-only (requires no DRF).
    pub fn is_form(self) -> bool {
        matches!(self, Self::Flatness | Self::Straightness | Self::Roundness | Self::Cylindricity)
    }

    /// True if QIF 3.0 faithfully represents `shape` on this tolerance kind's `<ZoneShape>`.
    pub fn supports_zone_shape(self, shape: ZoneShape) -> bool {
        matches!(
            (self, shape),
            (Self::Straightness, ZoneShape::Diametrical | ZoneShape::NonDiametrical)
                | (
                    Self::Perpendicularity | Self::Parallelism | Self::Angularity,
                    ZoneShape::Diametrical | ZoneShape::Planar,
                )
                | (
                    Self::Position | Self::Concentricity,
                    ZoneShape::Diametrical | ZoneShape::Spherical | ZoneShape::NonDiametrical | ZoneShape::Planar,
                )
                | (Self::Coaxiality, ZoneShape::Diametrical | ZoneShape::NonDiametrical | ZoneShape::Planar)
        )
    }
}

/// Zone shape parsed from `TOLERANCE_ZONE_FORM` (or default for the tolerance kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ZoneShape {
    Default,
    Diametrical,
    Spherical,
    Planar,
    NonDiametrical,
}

impl ZoneShape {
    /// Stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Diametrical => "diametrical",
            Self::Spherical => "spherical",
            Self::Planar => "planar",
            Self::NonDiametrical => "non_diametrical",
        }
    }
}

/// Supported dimensional characteristic kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DimKind {
    Diameter,
    Radius,
    Length,
    DistanceBetween,
    AngleBetween,
}

impl DimKind {
    /// Stable snake_case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Diameter => "diameter",
            Self::Radius => "radius",
            Self::Length => "length",
            Self::DistanceBetween => "distance_between",
            Self::AngleBetween => "angle_between",
        }
    }

    /// QIF 3.0 characteristic prefix.
    pub fn qif_prefix(self) -> &'static str {
        match self {
            Self::Diameter => "Diameter",
            Self::Radius => "Radius",
            Self::Length => "Length",
            Self::DistanceBetween => "DistanceBetween",
            Self::AngleBetween => "AngleBetween",
        }
    }

    /// Registry evaluation command emitted into `fid-program`.
    pub fn eval_command(self) -> &'static str {
        match self {
            Self::Diameter => "check.eval_diameter",
            Self::Radius => "check.eval_radius",
            Self::Length | Self::DistanceBetween => "check.eval_distance",
            Self::AngleBetween => "check.eval_angle",
        }
    }

    /// True if `unit` matches this dimension kind's physical quantity (`Angle` for `AngleBetween`, `Length` otherwise).
    pub fn accepts_unit(self, unit: ValueUnit) -> bool {
        match self {
            Self::AngleBetween => matches!(unit, ValueUnit::Angle(_)),
            Self::Diameter | Self::Radius | Self::Length | Self::DistanceBetween => {
                matches!(unit, ValueUnit::Length(_))
            }
        }
    }
}

/// Semantic datum feature extracted from AP242 `DATUM_FEATURE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatumFeatureSpec {
    pub entity: u64,
    pub name: UntrustedText,
    pub face_entities: Vec<u64>,
    pub qif_id: u32,
    pub qpid: Uuid,
}

/// Semantic datum definition extracted from AP242 `DATUM`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatumDefSpec {
    pub entity: u64,
    /// Validated XML `NMTOKEN`-safe datum label (e.g. `"A"`, `"B"`, `"C"`).
    pub label: String,
    pub feature_entities: Vec<u64>,
    pub face_entities: Vec<u64>,
    pub target_entities: Vec<u64>,
    pub qif_id: u32,
    pub qpid: Uuid,
}

/// Semantic datum target extracted from AP242 `DATUM_TARGET`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatumTargetSpec {
    pub entity: u64,
    pub label: String,
    pub target_id: UntrustedText,
    pub sizes: Vec<AuthoredScalar>,
    pub face_entities: Vec<u64>,
    pub qif_id: u32,
    pub qpid: Uuid,
}

/// One datum reference inside a DRF compartment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatumRefEntry {
    pub datum_entity: u64,
    pub datum_qif_id: u32,
    pub datum_label: String,
    pub material_condition: MaterialCondition,
    pub modifiers: Vec<DatumModifierKind>,
}

/// One ordered compartment (Primary, Secondary, Tertiary, ...) of a DRF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatumCompartment {
    /// 1-based precedence (`1` = PRIMARY, `2` = SECONDARY, `3` = TERTIARY, ...).
    pub precedence: u8,
    /// Single datum or compound/common datum (`entries.len() >= 2`, e.g. `A-B`).
    pub entries: Vec<DatumRefEntry>,
}

impl DatumCompartment {
    /// True if this compartment represents a common/compound datum (e.g. `A-B`).
    pub fn is_compound(&self) -> bool {
        self.entries.len() >= 2
    }

    /// QIF 3.0 `PrecedenceEnumType` spelling for `1..=6`.
    pub fn qif_precedence_enum(&self) -> Option<&'static str> {
        match self.precedence {
            1 => Some("PRIMARY"),
            2 => Some("SECONDARY"),
            3 => Some("TERTIARY"),
            4 => Some("QUATERNARY"),
            5 => Some("QUINARY"),
            6 => Some("SENARY"),
            _ => None,
        }
    }
}

/// Semantic Datum Reference Frame extracted from AP242 `DATUM_SYSTEM`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrfSpec {
    pub entity: u64,
    pub name: UntrustedText,
    pub compartments: Vec<DatumCompartment>,
    /// Canonical human callout label, e.g. `"A|B|C"` or `"A(M)-B(M)|C"`.
    pub display_label: String,
    pub qif_id: u32,
    pub qpid: Uuid,
}

/// Compiled geometric tolerance characteristic (one QIF Definition + Nominal + Item).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeomCharacteristicSpec {
    pub entity: u64,
    pub kind: GeomTolKind,
    pub name: UntrustedText,
    pub tolerance_value: AuthoredScalar,
    pub material_condition: MaterialCondition,
    pub zone_shape: ZoneShape,
    pub modifiers: Vec<TolModifierKind>,
    pub drf_entity: Option<u64>,
    pub drf_qif_id: Option<u32>,
    pub drf_label: Option<String>,
    pub face_entities: Vec<u64>,
    pub qif_def_id: u32,
    pub qif_nom_id: u32,
    pub qif_item_id: u32,
    pub qpid: Uuid,
}

/// Tolerance payload of a semantic dimensional characteristic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DimTolerance {
    /// Plus-minus deviation bounds (exact authored lexemes).
    PlusMinus { lower: AuthoredScalar, upper: AuthoredScalar },
    /// ISO 286 limits-and-fits code kept strictly as authored text (never converted to limits).
    LimitsAndFits { form_variance: String, zone_variance: String, grade: String, raw_text: UntrustedText },
}

/// Compiled dimensional characteristic (size or location).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DimCharacteristicSpec {
    pub entity: u64,
    pub kind: DimKind,
    pub name: UntrustedText,
    pub nominal: Option<AuthoredScalar>,
    pub tolerance: DimTolerance,
    pub face_entities: Vec<u64>,
    pub qif_def_id: u32,
    pub qif_nom_id: u32,
    pub qif_item_id: u32,
    pub qpid: Uuid,
}

/// Basic (theoretically exact) dimension: recorded on features, never creates a characteristic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasicDimensionSpec {
    pub entity: u64,
    pub kind: DimKind,
    pub name: UntrustedText,
    pub nominal: AuthoredScalar,
    pub face_entities: Vec<u64>,
}

/// Explicit record for any unsupported, unmapped, or cascading-invalid PMI entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedItem {
    pub entity: u64,
    pub kind: String,
    pub cause: String,
    pub detail: String,
}

/// Category of one scheduled inspection step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum InspectionStepKind {
    DefineDatum,
    BuildDrf,
    EvaluateForm,
    EvaluateDimension,
    EvaluateOrientation,
    EvaluateProfile,
    EvaluateLocation,
    EvaluateRunout,
}

impl InspectionStepKind {
    /// Stable snake_case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DefineDatum => "define_datum",
            Self::BuildDrf => "build_drf",
            Self::EvaluateForm => "evaluate_form",
            Self::EvaluateDimension => "evaluate_dimension",
            Self::EvaluateOrientation => "evaluate_orientation",
            Self::EvaluateProfile => "evaluate_profile",
            Self::EvaluateLocation => "evaluate_location",
            Self::EvaluateRunout => "evaluate_runout",
        }
    }
}

/// One step in the topologically ordered inspection plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionStep {
    /// 1-based execution sequence number.
    pub sequence: u32,
    pub kind: InspectionStepKind,
    pub source_entity: u64,
    /// QIF entity ID (`DatumDefinition`, `DatumReferenceFrame`, or `CharacteristicItem`).
    pub qif_id: u32,
    /// Registry command name (without `@major`, major is `1`).
    pub command: String,
    /// Human-readable summary (e.g. `"DATUM A"`, `"DRF A|B|C"`, `"POSITION 0.1 mm [A|B|C]"`).
    pub summary: String,
    /// Step sequence numbers that must execute before this step (datums before DRFs, DRFs before GD&T).
    pub depends_on_steps: Vec<u32>,
}

/// Complete deterministic (`D0`) inspection plan compiled from a STEP AP242 file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledPmiPlan {
    pub source_digest: Digest,
    pub document_qpid: Uuid,
    /// Dialect proposal extracted from STEP evidence; NEVER adopted without human sign-off (D-031).
    pub proposed_context: Option<ProposedSpecContext>,
    pub length_unit: StepLengthUnit,
    pub angle_unit: AngleUnit,
    /// Maximum QIF integer ID allocated (`idMax` attribute on `<QIFDocument>`).
    pub id_max: u32,
    /// QIF integer ID allocated for the `<Standard>` formal standard entry.
    pub standard_qif_id: u32,
    pub datum_features: Vec<DatumFeatureSpec>,
    pub datums: Vec<DatumDefSpec>,
    pub datum_targets: Vec<DatumTargetSpec>,
    pub drfs: Vec<DrfSpec>,
    pub geometric_characteristics: Vec<GeomCharacteristicSpec>,
    pub dimensional_characteristics: Vec<DimCharacteristicSpec>,
    pub basic_dimensions: Vec<BasicDimensionSpec>,
    pub unsupported: Vec<UnsupportedItem>,
    pub graphic_only_entities: Vec<u64>,
    pub unresolved_entities: BTreeMap<u64, Vec<u64>>,
    pub steps: Vec<InspectionStep>,
}

impl CompiledPmiPlan {
    /// Total compiled characteristic items (geometric + dimensional).
    pub fn characteristic_count(&self) -> usize {
        self.geometric_characteristics.len() + self.dimensional_characteristics.len()
    }

    /// Encodes the compiled plan into deterministic RFC 8785 canonical JSON (`D0`).
    ///
    /// Every 64-bit STEP entity number uses [`CValue::U64`] (lossless decimal string encoding)
    /// so entity IDs above `2^53` never collide.
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, PmiPlanError> {
        let mut root = BTreeMap::new();
        root.insert("source_digest".to_string(), CValue::Str(self.source_digest.to_string()));
        root.insert("document_qpid".to_string(), CValue::Str(self.document_qpid.to_string()));
        root.insert("length_unit".to_string(), CValue::Str(self.length_unit.symbol().to_string()));
        root.insert("angle_unit".to_string(), CValue::Str(self.angle_unit.as_str().to_string()));
        root.insert("id_max".to_string(), CValue::Num(f64::from(self.id_max)));

        if let Some(ctx) = &self.proposed_context {
            let mut cm = BTreeMap::new();
            let d = match ctx.dialect {
                Dialect::AsmeY145 => "asme_y14_5",
                Dialect::IsoGps => "iso_gps",
                Dialect::Unknown => "unknown",
            };
            cm.insert("status".to_string(), CValue::Str(ctx.status().to_string()));
            cm.insert("dialect".to_string(), CValue::Str(d.to_string()));
            if let Some(ed) = &ctx.edition {
                cm.insert("edition".to_string(), CValue::Str(ed.clone()));
            }
            let ev = ctx
                .evidence
                .iter()
                .map(|e| {
                    let mut em = BTreeMap::new();
                    em.insert(
                        "source".to_string(),
                        match e.source {
                            Source::OriginatingSystem => CValue::Str("originating_system".to_string()),
                            Source::Entity(id) => CValue::U64(id),
                        },
                    );
                    em.insert("cue".to_string(), CValue::Str(e.cue.to_string()));
                    CValue::Obj(em)
                })
                .collect();
            cm.insert("evidence".to_string(), CValue::Arr(ev));
            root.insert("proposed_context".to_string(), CValue::Obj(cm));
        }

        let datum_features = self
            .datum_features
            .iter()
            .map(|df| {
                let mut m = BTreeMap::new();
                m.insert("entity".to_string(), CValue::U64(df.entity));
                m.insert("qif_id".to_string(), CValue::Num(f64::from(df.qif_id)));
                m.insert("qpid".to_string(), CValue::Str(df.qpid.to_string()));
                m.insert("faces".to_string(), CValue::Arr(df.face_entities.iter().map(|&f| CValue::U64(f)).collect()));
                CValue::Obj(m)
            })
            .collect();
        root.insert("datum_features".to_string(), CValue::Arr(datum_features));

        let datums = self
            .datums
            .iter()
            .map(|d| {
                let mut m = BTreeMap::new();
                m.insert("entity".to_string(), CValue::U64(d.entity));
                m.insert("label".to_string(), CValue::Str(d.label.clone()));
                m.insert("qif_id".to_string(), CValue::Num(f64::from(d.qif_id)));
                m.insert("qpid".to_string(), CValue::Str(d.qpid.to_string()));
                m.insert("faces".to_string(), CValue::Arr(d.face_entities.iter().map(|&f| CValue::U64(f)).collect()));
                m.insert(
                    "targets".to_string(),
                    CValue::Arr(d.target_entities.iter().map(|&t| CValue::U64(t)).collect()),
                );
                CValue::Obj(m)
            })
            .collect();
        root.insert("datums".to_string(), CValue::Arr(datums));

        let datum_targets = self
            .datum_targets
            .iter()
            .map(|t| {
                let mut m = BTreeMap::new();
                m.insert("entity".to_string(), CValue::U64(t.entity));
                m.insert("label".to_string(), CValue::Str(t.label.clone()));
                m.insert("qif_id".to_string(), CValue::Num(f64::from(t.qif_id)));
                m.insert("qpid".to_string(), CValue::Str(t.qpid.to_string()));
                m.insert(
                    "sizes".to_string(),
                    CValue::Arr(
                        t.sizes.iter().map(|s| CValue::Str(format!("{} {}", s.lexeme, s.unit_str()))).collect(),
                    ),
                );
                m.insert("faces".to_string(), CValue::Arr(t.face_entities.iter().map(|&f| CValue::U64(f)).collect()));
                CValue::Obj(m)
            })
            .collect();
        root.insert("datum_targets".to_string(), CValue::Arr(datum_targets));

        let drfs = self
            .drfs
            .iter()
            .map(|r| {
                let mut m = BTreeMap::new();
                m.insert("entity".to_string(), CValue::U64(r.entity));
                m.insert("label".to_string(), CValue::Str(r.display_label.clone()));
                m.insert("qif_id".to_string(), CValue::Num(f64::from(r.qif_id)));
                m.insert("qpid".to_string(), CValue::Str(r.qpid.to_string()));
                let comps = r
                    .compartments
                    .iter()
                    .map(|c| {
                        let mut cm = BTreeMap::new();
                        cm.insert("precedence".to_string(), CValue::Num(f64::from(c.precedence)));
                        let entries = c
                            .entries
                            .iter()
                            .map(|e| {
                                let mut em = BTreeMap::new();
                                em.insert("datum_entity".to_string(), CValue::U64(e.datum_entity));
                                em.insert("datum_label".to_string(), CValue::Str(e.datum_label.clone()));
                                em.insert(
                                    "material_condition".to_string(),
                                    CValue::Str(e.material_condition.qif_enum().to_string()),
                                );
                                em.insert(
                                    "modifiers".to_string(),
                                    CValue::Arr(e.modifiers.iter().map(|md| CValue::Str(md.as_str().into())).collect()),
                                );
                                CValue::Obj(em)
                            })
                            .collect();
                        cm.insert("entries".to_string(), CValue::Arr(entries));
                        CValue::Obj(cm)
                    })
                    .collect();
                m.insert("compartments".to_string(), CValue::Arr(comps));
                CValue::Obj(m)
            })
            .collect();
        root.insert("drfs".to_string(), CValue::Arr(drfs));

        let geoms = self
            .geometric_characteristics
            .iter()
            .map(|g| {
                let mut m = BTreeMap::new();
                m.insert("entity".to_string(), CValue::U64(g.entity));
                m.insert("kind".to_string(), CValue::Str(g.kind.as_str().to_string()));
                m.insert("lexeme".to_string(), CValue::Str(g.tolerance_value.lexeme.clone()));
                m.insert("unit".to_string(), CValue::Str(g.tolerance_value.unit_str().to_string()));
                m.insert("material_condition".to_string(), CValue::Str(g.material_condition.qif_enum().to_string()));
                m.insert("zone_shape".to_string(), CValue::Str(g.zone_shape.as_str().to_string()));
                m.insert(
                    "modifiers".to_string(),
                    CValue::Arr(g.modifiers.iter().map(|md| CValue::Str(md.as_str().into())).collect()),
                );
                m.insert("faces".to_string(), CValue::Arr(g.face_entities.iter().map(|&f| CValue::U64(f)).collect()));
                m.insert("qif_item_id".to_string(), CValue::Num(f64::from(g.qif_item_id)));
                m.insert("qpid".to_string(), CValue::Str(g.qpid.to_string()));
                if let Some(lbl) = &g.drf_label {
                    m.insert("drf".to_string(), CValue::Str(lbl.clone()));
                }
                CValue::Obj(m)
            })
            .collect();
        root.insert("geometric_characteristics".to_string(), CValue::Arr(geoms));

        let dims = self
            .dimensional_characteristics
            .iter()
            .map(|d| {
                let mut m = BTreeMap::new();
                m.insert("entity".to_string(), CValue::U64(d.entity));
                m.insert("kind".to_string(), CValue::Str(d.kind.as_str().to_string()));
                if let Some(nom) = &d.nominal {
                    m.insert("nominal".to_string(), CValue::Str(nom.lexeme.clone()));
                    m.insert("unit".to_string(), CValue::Str(nom.unit_str().to_string()));
                }
                match &d.tolerance {
                    DimTolerance::PlusMinus { lower, upper } => {
                        m.insert("lower".to_string(), CValue::Str(lower.lexeme.clone()));
                        m.insert("lower_unit".to_string(), CValue::Str(lower.unit_str().to_string()));
                        m.insert("upper".to_string(), CValue::Str(upper.lexeme.clone()));
                        m.insert("upper_unit".to_string(), CValue::Str(upper.unit_str().to_string()));
                    }
                    DimTolerance::LimitsAndFits { form_variance, zone_variance, grade, raw_text } => {
                        m.insert("fit_form_variance".to_string(), CValue::Str(form_variance.clone()));
                        m.insert("fit_zone_variance".to_string(), CValue::Str(zone_variance.clone()));
                        m.insert("fit_grade".to_string(), CValue::Str(grade.clone()));
                        m.insert("fit_raw_text".to_string(), CValue::Str(raw_text.as_display().to_string()));
                    }
                }
                m.insert("faces".to_string(), CValue::Arr(d.face_entities.iter().map(|&f| CValue::U64(f)).collect()));
                m.insert("qif_item_id".to_string(), CValue::Num(f64::from(d.qif_item_id)));
                m.insert("qpid".to_string(), CValue::Str(d.qpid.to_string()));
                CValue::Obj(m)
            })
            .collect();
        root.insert("dimensional_characteristics".to_string(), CValue::Arr(dims));

        let basics = self
            .basic_dimensions
            .iter()
            .map(|b| {
                let mut m = BTreeMap::new();
                m.insert("entity".to_string(), CValue::U64(b.entity));
                m.insert("kind".to_string(), CValue::Str(b.kind.as_str().to_string()));
                m.insert("nominal".to_string(), CValue::Str(b.nominal.lexeme.clone()));
                m.insert("unit".to_string(), CValue::Str(b.nominal.unit_str().to_string()));
                m.insert("faces".to_string(), CValue::Arr(b.face_entities.iter().map(|&f| CValue::U64(f)).collect()));
                CValue::Obj(m)
            })
            .collect();
        root.insert("basic_dimensions".to_string(), CValue::Arr(basics));

        let steps = self
            .steps
            .iter()
            .map(|s| {
                let mut m = BTreeMap::new();
                m.insert("sequence".to_string(), CValue::Num(f64::from(s.sequence)));
                m.insert("kind".to_string(), CValue::Str(s.kind.as_str().to_string()));
                m.insert("source_entity".to_string(), CValue::U64(s.source_entity));
                m.insert("qif_id".to_string(), CValue::Num(f64::from(s.qif_id)));
                m.insert("command".to_string(), CValue::Str(s.command.clone()));
                m.insert(
                    "depends_on".to_string(),
                    CValue::Arr(s.depends_on_steps.iter().map(|&d| CValue::Num(f64::from(d))).collect()),
                );
                CValue::Obj(m)
            })
            .collect();
        root.insert("steps".to_string(), CValue::Arr(steps));

        let unsup = self
            .unsupported
            .iter()
            .map(|u| {
                let mut m = BTreeMap::new();
                m.insert("entity".to_string(), CValue::U64(u.entity));
                m.insert("kind".to_string(), CValue::Str(u.kind.clone()));
                m.insert("cause".to_string(), CValue::Str(u.cause.clone()));
                m.insert("detail".to_string(), CValue::Str(u.detail.clone()));
                CValue::Obj(m)
            })
            .collect();
        root.insert("unsupported".to_string(), CValue::Arr(unsup));

        root.insert(
            "graphic_only_entities".to_string(),
            CValue::Arr(self.graphic_only_entities.iter().map(|&e| CValue::U64(e)).collect()),
        );

        let mut unres_map = BTreeMap::new();
        for (&ent, list) in &self.unresolved_entities {
            unres_map.insert(ent.to_string(), CValue::Arr(list.iter().map(|&u| CValue::U64(u)).collect()));
        }
        root.insert("unresolved_entities".to_string(), CValue::Obj(unres_map));

        to_canonical_bytes(&CValue::Obj(root)).map_err(|e| PmiPlanError::Canonical(format!("canonical JSON: {e}")))
    }

    /// Deterministic `D0` SHA-256 digest of the canonical inspection plan.
    pub fn canonical_plan_digest(&self) -> Result<Digest, PmiPlanError> {
        let bytes = self.to_canonical_json()?;
        Ok(Digest::from_bytes(digest_bytes(&bytes).0))
    }
}
