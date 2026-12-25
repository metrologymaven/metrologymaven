//! Characteristic and feature-control-frame types (spec node `GDT.CHAR.MODEL.TYPES`).
//!
//! Data only: nothing here evaluates a tolerance or knows a rule of a standard. The types follow
//! the pinned QIF 3.0 schema: constructors refuse what that schema cannot express. Every authored
//! number keeps its text and unit ([`Length`], [`Angle`], [`Decimal`], [`PlainDecimal`]).
//!
//! The model has some limits that QIF does not have, so that a value of any size can be read back:
//! the lengths of texts and lists ([`MAX_TEXT_CHARS`], [`MAX_NOTE_CHARS`], [`MAX_LIST`]), the depth
//! of compound datums ([`fcf::MAX_COMPOUND_DEPTH`]), no control characters in texts, and for a
//! length or an angle the number grammar of `fid-geo-frame`, which demands a digit on both sides
//! of the point and has at most 40 significant digits.
//!
//! Each type has one strict JSON form ([`Wire`]) and a JSON Schema 2020-12 ([`json_schema`]), both
//! made from the same definition. [`CharacteristicKind`] has one case per concrete QIF
//! characteristic type, plus an extension whose payload this crate carries but never reads.

#[macro_use]
pub(crate) mod wire;
pub mod charac;
pub mod enums;
pub mod fcf;
pub mod kind;

use std::fmt;

use fid_canon::CValue;

pub use charac::{
    Characteristic, CharacteristicInput, CharacteristicParts, Definition, DimensionSpec, Nominal, ToleranceLimits,
};
pub use fcf::{CompositeSegment, DatumReference, FcfParts, FeatureControlFrame, SimultaneousGroup};
pub use kind::{CharacteristicKind, ExtOwner, Extension, Family, Payload, QifKind};
pub use wire::{
    Angle, BasicSize, DatumRefLabel, Decimal, Defs, ExtKind, Field, Length, Note, PlainDecimal, Text, ThreeDimensional,
    Wire, MAX_LIST, MAX_NOTE_CHARS, MAX_TEXT_CHARS,
};

/// Why a value is refused. `reason` is stable text for programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// A tolerance frame that the QIF 3.0 schema cannot express (`invalid_fcf`).
    InvalidFcf { reason: &'static str },
    /// The owner of an extension is not in the closed list (`unknown_extension_owner`).
    UnknownExtensionOwner,
    /// A text is longer than its limit (`field_too_long`).
    FieldTooLong { field: &'static str },
    /// Any other malformed part (`invalid_characteristic`); `at` names the type or member.
    InvalidCharacteristic { at: &'static str, reason: &'static str },
}

impl ModelError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            ModelError::InvalidFcf { .. } => "invalid_fcf",
            ModelError::UnknownExtensionOwner => "unknown_extension_owner",
            ModelError::FieldTooLong { .. } => "field_too_long",
            ModelError::InvalidCharacteristic { .. } => "invalid_characteristic",
        }
    }
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModelError::InvalidFcf { reason } => write!(f, "invalid_fcf: {reason}"),
            ModelError::UnknownExtensionOwner => f.write_str("unknown_extension_owner"),
            ModelError::FieldTooLong { field } => write!(f, "field_too_long: {field}"),
            ModelError::InvalidCharacteristic { at, reason } => write!(f, "invalid_characteristic: {reason} at {at}"),
        }
    }
}

impl std::error::Error for ModelError {}

/// The JSON Schema 2020-12 document of `T`. Everything a constructor accepts is valid. The schema
/// also accepts what only a constructor can judge: rules that depend on the kind of characteristic
/// ([`fcf::segment_rule`]) or on another member, the significant digits of a quantity, the depth of
/// compound datums and the form of a payload.
pub fn json_schema<T: Wire>(title: &str) -> CValue {
    let mut defs = Defs::new();
    let root = T::schema(&mut defs);
    wire::obj([
        ("$schema", wire::s("https://json-schema.org/draft/2020-12/schema")),
        ("title", wire::s(title)),
        ("allOf", CValue::Arr(vec![root])),
        ("$defs", CValue::Obj(defs)),
    ])
}
