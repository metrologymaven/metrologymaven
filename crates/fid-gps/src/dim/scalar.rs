//! Pure KNP-1 scalar property registry and min/max/range checks (spec node `GDT.DIM.SCALAR`,
//! `REQ-001`..`REQ-007`; the chain check of `REQ-008` is in `fid-gdt`).
//!
//! Values are SI (`si:m`, `si:rad`, `1`). The values themselves come from the caller: this
//! module checks that they are possible, not that they were measured. Diameters and radii are
//! left to `GDT.DIM.RADIAL`, which fits them from points, and point coordinates and plane
//! areas have no entry (see the node's open points).

use super::angle::{AuthoredUnit, RAD_TO_DEG};
use super::linear::LengthUnit;
use core::cmp::Ordering;
use core::fmt;

/// Algorithm ID for scalar property checks (`GDT.DIM.SCALAR`).
pub const SCALAR_ALGORITHM_ID: &str = "gdt.dim.scalar@1.0.0";
/// Algorithm ID for min/max/range checks (`GDT.DIM.SCALAR`).
pub const MINMAX_ALGORITHM_ID: &str = "gdt.dim.minmax@1.0.0";

/// Quantity kind of a registered property or value set (`REQ-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum QuantityKind {
    Length,
    Angle,
    Dimensionless,
}

impl QuantityKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            QuantityKind::Length => "length",
            QuantityKind::Angle => "angle",
            QuantityKind::Dimensionless => "dimensionless",
        }
    }

    pub const fn si_unit(self) -> &'static str {
        match self {
            QuantityKind::Length => "si:m",
            QuantityKind::Angle => "si:rad",
            QuantityKind::Dimensionless => "si:1",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "length" => Some(QuantityKind::Length),
            "angle" => Some(QuantityKind::Angle),
            "dimensionless" => Some(QuantityKind::Dimensionless),
            _ => None,
        }
    }
}

/// Unit the characteristic's tolerance is written in, in which the value is also reported
/// (`REQ-002`, `REQ-GDT.DIM-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarUnit {
    Length(LengthUnit),
    Angle(AuthoredUnit),
    One,
}

impl ScalarUnit {
    pub const fn as_str(self) -> &'static str {
        match self {
            ScalarUnit::Length(u) => u.as_str(),
            ScalarUnit::Angle(u) => u.as_str(),
            ScalarUnit::One => "1",
        }
    }

    pub const fn quantity_kind(self) -> QuantityKind {
        match self {
            ScalarUnit::Length(_) => QuantityKind::Length,
            ScalarUnit::Angle(_) => QuantityKind::Angle,
            ScalarUnit::One => QuantityKind::Dimensionless,
        }
    }

    pub fn parse(s: &str) -> Result<Self, ScalarError> {
        if matches!(s, "1" | "si:1") {
            return Ok(ScalarUnit::One);
        }
        LengthUnit::parse(s)
            .map(ScalarUnit::Length)
            .or_else(|| AuthoredUnit::parse(s).map(ScalarUnit::Angle))
            .ok_or_else(|| ScalarError::UnknownUnit { unit: s.to_owned() })
    }

    /// Converts an SI value into this unit with one rounding.
    pub fn from_si(self, value_si: f64) -> f64 {
        canonical_zero(match self {
            ScalarUnit::Length(u) => u.from_si(value_si),
            ScalarUnit::Angle(AuthoredUnit::Deg) => value_si * RAD_TO_DEG,
            ScalarUnit::Angle(AuthoredUnit::Rad) | ScalarUnit::One => value_si,
        })
    }

    /// Refuses a value of another quantity kind (`REQ-002`, `AC-3`).
    fn require(self, expected: QuantityKind) -> Result<(), ScalarError> {
        if self.quantity_kind() == expected {
            Ok(())
        } else {
            Err(ScalarError::QuantityKindMismatch { expected, got_unit: self.as_str() })
        }
    }
}

/// Element carrying the numeric properties in [`PROPERTY_REGISTRY`]. Lengths are metres, angles
/// radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScalarElement {
    /// `half_angle_rad` is between the axis and the surface, in (0, pi/2); `length` is the
    /// distance between the two end planes along the axis, not the slant length.
    Cone { half_angle_rad: f64, length: f64 },
    /// `length` is the distance between the two end planes along the axis.
    Cylinder { length: f64 },
    /// `length` is the distance between the two end points.
    Line { length: f64 },
    /// `length` is the overall length including rounded ends; `width` is the distance between
    /// the parallel sides.
    Slot { length: f64, width: f64 },
}

impl ScalarElement {
    pub const fn kind_str(&self) -> &'static str {
        match self {
            ScalarElement::Cone { .. } => "cone",
            ScalarElement::Cylinder { .. } => "cylinder",
            ScalarElement::Line { .. } => "line",
            ScalarElement::Slot { .. } => "slot",
        }
    }

    /// The independent values in field-name order, as `(name, value)`.
    pub fn fields(&self) -> Vec<(&'static str, f64)> {
        match *self {
            ScalarElement::Cone { half_angle_rad, length } => {
                vec![("half_angle_rad", half_angle_rad), ("length", length)]
            }
            ScalarElement::Cylinder { length } | ScalarElement::Line { length } => vec![("length", length)],
            ScalarElement::Slot { length, width } => vec![("length", length), ("width", width)],
        }
    }

    /// Refuses values no such element can have: not finite, a size that is not positive, a cone
    /// half-angle outside (0, pi/2), or a slot wider than its overall length (`REQ-006`).
    pub fn validate(&self) -> Result<(), ScalarError> {
        for (field, v) in self.fields() {
            check_finite(v, None)?;
            if v <= 0.0 || (field == "half_angle_rad" && v >= core::f64::consts::FRAC_PI_2) {
                return Err(ScalarError::InvalidElement { field });
            }
        }
        if matches!(*self, ScalarElement::Slot { length, width } if width > length) {
            return Err(ScalarError::InvalidElement { field: "width" });
        }
        Ok(())
    }
}

/// One entry in the static, sorted property registry (`REQ-001`, Design).
#[derive(Clone, Copy)]
pub struct PropertyEntry {
    pub element_kind: &'static str,
    pub property: &'static str,
    pub quantity_kind: QuantityKind,
    pub accessor: fn(&ScalarElement) -> Option<f64>,
}

/// Static property registry `(element_kind, property) -> (quantity_kind, accessor)`.
/// Entries MUST stay sorted lexicographically by `(element_kind, property)`.
pub const PROPERTY_REGISTRY: &[PropertyEntry] = &[
    PropertyEntry {
        element_kind: "cone",
        property: "apex_angle",
        quantity_kind: QuantityKind::Angle,
        accessor: |e| match *e {
            ScalarElement::Cone { half_angle_rad, .. } => Some(2.0 * half_angle_rad),
            _ => None,
        },
    },
    PropertyEntry {
        element_kind: "cone",
        property: "half_angle",
        quantity_kind: QuantityKind::Angle,
        accessor: |e| match *e {
            ScalarElement::Cone { half_angle_rad, .. } => Some(half_angle_rad),
            _ => None,
        },
    },
    PropertyEntry {
        element_kind: "cone",
        property: "length",
        quantity_kind: QuantityKind::Length,
        accessor: |e| match *e {
            ScalarElement::Cone { length, .. } => Some(length),
            _ => None,
        },
    },
    PropertyEntry {
        element_kind: "cylinder",
        property: "length",
        quantity_kind: QuantityKind::Length,
        accessor: |e| match *e {
            ScalarElement::Cylinder { length } => Some(length),
            _ => None,
        },
    },
    PropertyEntry {
        element_kind: "line",
        property: "length",
        quantity_kind: QuantityKind::Length,
        accessor: |e| match *e {
            ScalarElement::Line { length } => Some(length),
            _ => None,
        },
    },
    PropertyEntry {
        element_kind: "slot",
        property: "length",
        quantity_kind: QuantityKind::Length,
        accessor: |e| match *e {
            ScalarElement::Slot { length, .. } => Some(length),
            _ => None,
        },
    },
    PropertyEntry {
        element_kind: "slot",
        property: "width",
        quantity_kind: QuantityKind::Length,
        accessor: |e| match *e {
            ScalarElement::Slot { width, .. } => Some(width),
            _ => None,
        },
    },
];

/// Binary-search lookup in [`PROPERTY_REGISTRY`].
pub fn lookup_property(element_kind: &str, property: &str) -> Option<&'static PropertyEntry> {
    let idx = PROPERTY_REGISTRY
        .binary_search_by(|entry| entry.element_kind.cmp(element_kind).then_with(|| entry.property.cmp(property)))
        .ok()?;
    PROPERTY_REGISTRY.get(idx)
}

/// Statistic requested by `check.eval_minmax@1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MinMaxStat {
    Min,
    Max,
    Range,
}

impl MinMaxStat {
    pub const fn as_str(self) -> &'static str {
        match self {
            MinMaxStat::Min => "min",
            MinMaxStat::Max => "max",
            MinMaxStat::Range => "range",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "min" => Some(MinMaxStat::Min),
            "max" => Some(MinMaxStat::Max),
            "range" => Some(MinMaxStat::Range),
            _ => None,
        }
    }
}

/// Result of [`evaluate_scalar`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScalarValue {
    pub element_kind: &'static str,
    pub property: &'static str,
    pub quantity_kind: QuantityKind,
    pub value_si: f64,
    pub authored_unit: ScalarUnit,
    pub value_authored: f64,
}

/// Result of [`evaluate_minmax`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinMaxValue {
    pub statistic: MinMaxStat,
    pub quantity_kind: QuantityKind,
    pub value_si: f64,
    pub authored_unit: ScalarUnit,
    pub value_authored: f64,
    pub min_si: f64,
    pub max_si: f64,
    pub range_si: f64,
    pub min_index: u64,
    pub max_index: u64,
}

/// Errors of [`evaluate_scalar`] and [`evaluate_minmax`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScalarError {
    UnknownProperty {
        property: String,
    },
    UnknownUnit {
        unit: String,
    },
    QuantityKindMismatch {
        expected: QuantityKind,
        got_unit: &'static str,
    },
    /// The element has a value no such element can have.
    InvalidElement {
        field: &'static str,
    },
    EmptyValueSet,
    NanValue {
        index: Option<u64>,
    },
    /// An infinite input, or a result beyond the `f64` range.
    NonFinite {
        index: Option<u64>,
    },
}

impl ScalarError {
    pub const fn code(&self) -> &'static str {
        match self {
            ScalarError::UnknownProperty { .. } => "unknown_property",
            ScalarError::UnknownUnit { .. } => "unknown_unit",
            ScalarError::QuantityKindMismatch { .. } => "quantity_kind_mismatch",
            ScalarError::InvalidElement { .. } => "invalid_element",
            ScalarError::EmptyValueSet => "empty_value_set",
            ScalarError::NanValue { .. } => "nan_value",
            ScalarError::NonFinite { .. } => "non_finite",
        }
    }
}

impl fmt::Display for ScalarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            ScalarError::UnknownProperty { property } => write!(f, "{code}{{{property}}}"),
            ScalarError::UnknownUnit { unit } => write!(f, "{code}{{{unit}}}"),
            ScalarError::QuantityKindMismatch { expected, got_unit } => {
                write!(f, "{code}{{expected={}, got_unit={got_unit}}}", expected.as_str())
            }
            ScalarError::InvalidElement { field } => write!(f, "{code}{{{field}}}"),
            ScalarError::NanValue { index: Some(i) } | ScalarError::NonFinite { index: Some(i) } => {
                write!(f, "{code}{{index={i}}}")
            }
            ScalarError::EmptyValueSet
            | ScalarError::NanValue { index: None }
            | ScalarError::NonFinite { index: None } => f.write_str(code),
        }
    }
}

impl std::error::Error for ScalarError {}

/// Evaluates a registered scalar property of `element` (`REQ-001`, `REQ-002`, `REQ-006`).
///
/// `property` may be either bare (`"length"`) or qualified (`"cylinder.length"`). `unit` is the
/// unit the tolerance is written in; its quantity kind must be the property's.
pub fn evaluate_scalar(element: &ScalarElement, property: &str, unit: ScalarUnit) -> Result<ScalarValue, ScalarError> {
    element.validate()?;
    let unknown = || ScalarError::UnknownProperty { property: property.to_owned() };
    let kind = element.kind_str();
    let name = match property.split_once('.') {
        Some((prefix, rest)) if prefix == kind => rest,
        Some(_) => return Err(unknown()),
        None => property,
    };
    let entry = lookup_property(kind, name).ok_or_else(unknown)?;
    unit.require(entry.quantity_kind)?;
    let value_si = canonical_zero((entry.accessor)(element).ok_or_else(unknown)?);
    let value_authored = unit.from_si(value_si);
    check_finite(value_authored, None)?;
    Ok(ScalarValue {
        element_kind: entry.element_kind,
        property: entry.property,
        quantity_kind: entry.quantity_kind,
        value_si,
        authored_unit: unit,
        value_authored,
    })
}

/// Evaluates min, max, and range in one fixed-order pass over `values`, with the lowest index on
/// ties. Zeros of either sign are equal (`REQ-003`, `REQ-004`).
pub fn evaluate_minmax(
    values: &[f64],
    statistic: MinMaxStat,
    quantity_kind: QuantityKind,
    unit: ScalarUnit,
) -> Result<MinMaxValue, ScalarError> {
    unit.require(quantity_kind)?;
    let first = *values.first().ok_or(ScalarError::EmptyValueSet)?;
    let (mut min_si, mut max_si) = (canonical_zero(first), canonical_zero(first));
    let (mut min_index, mut max_index) = (0u64, 0u64);
    for (index, &raw) in (0u64..).zip(values) {
        check_finite(raw, Some(index))?;
        let v = canonical_zero(raw);
        if v.total_cmp(&min_si) == Ordering::Less {
            (min_si, min_index) = (v, index);
        }
        if v.total_cmp(&max_si) == Ordering::Greater {
            (max_si, max_index) = (v, index);
        }
    }
    let range_si = canonical_zero(max_si - min_si);
    check_finite(range_si, None)?;
    let value_si = match statistic {
        MinMaxStat::Min => min_si,
        MinMaxStat::Max => max_si,
        MinMaxStat::Range => range_si,
    };
    let value_authored = unit.from_si(value_si);
    check_finite(value_authored, None)?;
    Ok(MinMaxValue {
        statistic,
        quantity_kind,
        value_si,
        authored_unit: unit,
        value_authored,
        min_si,
        max_si,
        range_si,
        min_index,
        max_index,
    })
}

fn check_finite(v: f64, index: Option<u64>) -> Result<(), ScalarError> {
    if v.is_nan() {
        Err(ScalarError::NanValue { index })
    } else if v.is_infinite() {
        Err(ScalarError::NonFinite { index })
    } else {
        Ok(())
    }
}

fn canonical_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}
