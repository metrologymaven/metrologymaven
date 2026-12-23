//! The characteristic kinds of QIF 3.0 and the extension case.

use super::wire::{as_text, define, invalid, obj, s};
use super::{Defs, ExtKind, ModelError, Wire};
use crate::chars::dprof::SemVer;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, MAX_INPUT_BYTES};

/// What a kind's tolerance is, read from its QIF base type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// A geometric tolerance, which has a feature control frame.
    Geometric,
    /// A dimension with limits of length.
    Linear,
    /// A dimension with limits of angle.
    Angular,
    /// Neither: an attribute, a thread, a weld, surface texture, or a quantity other than length
    /// and angle. The model keeps the kind and the common data, not the tolerance.
    Other,
}

impl QifKind {
    /// What a target value of this kind is: `Linear`, `Angular`, or `Other` if the model holds none.
    pub const fn target(self) -> Family {
        match self {
            QifKind::LineProfile
            | QifKind::PointProfile
            | QifKind::SurfaceProfile
            | QifKind::SurfaceProfileNonUniform => Family::Linear,
            // The basic angle of the drawing. No other member of the model holds it, and without it nobody can
            // tell whether a check was made at the right one.
            QifKind::Angularity => Family::Angular,
            _ => match self.family() {
                Family::Geometric => Family::Other,
                family => family,
            },
        }
    }

    /// Whether a target value of this kind may be given in two unit systems.
    pub const fn has_dual_target(self) -> bool {
        matches!(self.family(), Family::Linear) && !matches!(self, QifKind::LinearCoordinate)
    }

    /// The member that QIF demands of the nominal of this kind, as `member` or `member/case`. A
    /// nominal of another kind has none of these members.
    pub const fn nominal_member(self) -> Option<&'static str> {
        match self {
            QifKind::LinearCoordinate => Some("coordinate_direction/linear"),
            QifKind::AngularCoordinate => Some("coordinate_direction/angular"),
            QifKind::AngleFrom | QifKind::AngleBetween => Some("analysis_mode/angle"),
            QifKind::DistanceFrom | QifKind::DistanceBetween => Some("analysis_mode/distance"),
            QifKind::ConicalTaper | QifKind::FlatTaper => Some("distance"),
            QifKind::LineProfile => Some("vector"),
            QifKind::UserDefinedUnit => Some("user_unit"),
            _ => None,
        }
    }

    /// Whether QIF demands a description of what to measure for this kind.
    pub const fn needs_description(self) -> bool {
        matches!(
            self,
            QifKind::UserDefinedAttribute
                | QifKind::UserDefinedLinear
                | QifKind::UserDefinedAngular
                | QifKind::UserDefinedTemperature
                | QifKind::UserDefinedArea
                | QifKind::UserDefinedForce
                | QifKind::UserDefinedMass
                | QifKind::UserDefinedPressure
                | QifKind::UserDefinedSpeed
                | QifKind::UserDefinedTime
        )
    }
}

macro_rules! kinds {
    ($($v:ident => $family:ident,)*) => {
        /// The concrete characteristic types of the QIF 3.0 schema. The QIF names are this name
        /// plus `CharacteristicDefinitionType`, `CharacteristicNominalType` and so on.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum QifKind { $(#[doc = concat!("QIF `", stringify!($v), "CharacteristicDefinitionType`.")] $v,)* }

        impl QifKind {
            /// Every kind, in schema order.
            pub const ALL: &'static [QifKind] = &[$(QifKind::$v),*];

            /// The stem of the QIF names.
            pub const fn as_str(self) -> &'static str {
                match self { $(QifKind::$v => stringify!($v),)* }
            }

            /// What the kind's tolerance is.
            pub const fn family(self) -> Family {
                match self { $(QifKind::$v => Family::$family,)* }
            }
        }
    };
}

kinds! {
    UserDefinedAttribute => Other,
    UserDefinedLinear => Linear,
    UserDefinedAngular => Angular,
    UserDefinedTemperature => Other,
    UserDefinedArea => Other,
    UserDefinedForce => Other,
    UserDefinedMass => Other,
    UserDefinedPressure => Other,
    UserDefinedSpeed => Other,
    UserDefinedTime => Other,
    UserDefinedUnit => Other,
    SurfaceTexture => Other,
    Angularity => Geometric,
    Perpendicularity => Geometric,
    Parallelism => Geometric,
    Straightness => Geometric,
    Flatness => Geometric,
    Circularity => Geometric,
    Conicity => Geometric,
    Cylindricity => Geometric,
    Ellipticity => Geometric,
    Sphericity => Geometric,
    Toroidicity => Geometric,
    OtherForm => Geometric,
    Position => Geometric,
    Angle => Angular,
    AngleFrom => Angular,
    AngleBetween => Angular,
    LinearCoordinate => Linear,
    AngularCoordinate => Angular,
    CurveLength => Linear,
    Diameter => Linear,
    SphericalDiameter => Linear,
    Length => Linear,
    Width => Linear,
    Height => Linear,
    Depth => Linear,
    Thickness => Linear,
    Square => Linear,
    DistanceFrom => Linear,
    DistanceBetween => Linear,
    Radius => Linear,
    SphericalRadius => Linear,
    Chord => Linear,
    ConicalTaper => Linear,
    FlatTaper => Linear,
    CircularRunout => Geometric,
    TotalRunout => Geometric,
    Coaxiality => Geometric,
    Concentricity => Geometric,
    Symmetry => Geometric,
    LineProfile => Geometric,
    PointProfile => Geometric,
    SurfaceProfile => Geometric,
    SurfaceProfileNonUniform => Geometric,
    Thread => Other,
    WeldFillet => Other,
    WeldPlug => Other,
    WeldSlot => Other,
    WeldSpot => Other,
    WeldStud => Other,
    WeldSeam => Other,
    WeldSurfacing => Other,
    WeldEdge => Other,
    WeldSquare => Other,
    WeldBevel => Other,
    WeldV => Other,
    WeldU => Other,
    WeldJ => Other,
    WeldFlareV => Other,
    WeldFlareBevel => Other,
    WeldScarf => Other,
    WeldCompound => Other,
}

impl Wire for QifKind {
    fn to_value(&self) -> CValue {
        s(self.as_str())
    }
    fn from_value(v: &CValue) -> Result<Self, ModelError> {
        let t = as_text(v, "kind")?;
        QifKind::ALL.iter().copied().find(|k| k.as_str() == t).ok_or_else(|| invalid("kind", "unknown_value"))
    }
    fn schema(defs: &mut Defs) -> CValue {
        define(defs, "QifKind", |_| obj([("enum", CValue::Arr(QifKind::ALL.iter().map(|k| s(k.as_str())).collect()))]))
    }
}

/// The domains that may own an extension characteristic. The list is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExtOwner {
    /// Scan comparison points (`SCAN.CMP`).
    ScanCmp,
}

impl ExtOwner {
    /// Every owner.
    pub const ALL: &'static [ExtOwner] = &[ExtOwner::ScanCmp];

    /// The owner tag.
    pub const fn as_str(self) -> &'static str {
        match self {
            ExtOwner::ScanCmp => "scan.cmp",
        }
    }
}

impl Wire for ExtOwner {
    fn to_value(&self) -> CValue {
        s(self.as_str())
    }
    fn from_value(v: &CValue) -> Result<Self, ModelError> {
        let t = as_text(v, "owner")?;
        ExtOwner::ALL.iter().copied().find(|o| o.as_str() == t).ok_or(ModelError::UnknownExtensionOwner)
    }
    fn schema(_: &mut Defs) -> CValue {
        obj([("enum", CValue::Arr(ExtOwner::ALL.iter().map(|o| s(o.as_str())).collect()))])
    }
}

/// Deepest nesting of a payload. It leaves room for the records around it below the limit of the
/// JSON reader.
pub const MAX_PAYLOAD_DEPTH: usize = 64;

/// JSON that belongs to another domain. This crate stores it and gives it back unread.
#[derive(Debug, Clone, PartialEq)]
pub struct Payload(CValue);

impl Payload {
    /// Wraps a payload. Refuses one that would not come back equal from its canonical JSON (a
    /// number that is not finite, an integer not held as `Num`) or that is too deep.
    pub fn new(value: CValue) -> Result<Payload, ModelError> {
        let bytes = to_canonical_bytes(&value).map_err(|_| invalid("payload", "not_canonical_json"))?;
        match parse_with_limits(&bytes, MAX_INPUT_BYTES, MAX_PAYLOAD_DEPTH) {
            Ok(again) if again == value => Ok(Payload(value)),
            Ok(_) => Err(invalid("payload", "not_canonical_json")),
            Err(_) => Err(invalid("payload", "too_deep_or_large")),
        }
    }

    /// Gives the payload back, for its owner.
    pub fn into_inner(self) -> CValue {
        self.0
    }
}

impl Wire for Payload {
    fn to_value(&self) -> CValue {
        self.0.clone()
    }
    fn from_value(v: &CValue) -> Result<Self, ModelError> {
        Payload::new(v.clone())
    }
    fn schema(_: &mut Defs) -> CValue {
        CValue::Bool(true)
    }
}

record!(
    /// A characteristic that another domain defines.
    Extension {
        /// The domain that reads the payload.
        owner: ExtOwner,
        /// The owner's name for this kind of characteristic.
        kind: ExtKind,
        /// Version of the payload's format.
        schema_version: SemVer,
        /// The owner's data.
        payload: Payload,
    }
);

choice!(
    /// What a characteristic is.
    CharacteristicKind {
        /// A QIF 3.0 characteristic.
        Qif(QifKind) = "qif",
        /// A characteristic of another domain.
        Extension(Extension) = "extension",
    }
);
