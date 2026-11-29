//! Field plans (how each prototype field is coded) and the record batch types.

use super::error::CvecError;
use super::scaled::scaled_value;
use crate::xml::{FieldDesc, FieldKind, Key, Precision};

/// The source precision of a decoded field, kept for provenance (REQ-IO.CLOUD.E57-002).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldPrecision {
    /// IEEE-754 binary64 values.
    F64,
    /// IEEE-754 binary32 values.
    F32,
    /// Integers (exact).
    Integer,
    /// Scaled integers: the value is `offset + scale × raw`, so the source step is the
    /// magnitude of `scale`.
    Scaled {
        /// The magnitude of the field's scale (`|scale|`; the signed scale is
        /// [`FieldPlan::scale_offset`]).
        scale: f64,
    },
}

/// How one field's bytestream is coded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Codec {
    /// Little-endian binary64, 64 bits per record.
    F64,
    /// Little-endian binary32, 32 bits per record.
    F32,
    /// `value - minimum` in `width` bits, least significant bit first.
    Int { minimum: i64, maximum: i64, width: u32 },
    /// As `Int`, on the raw value; the value is `offset + scale × raw`.
    Scaled { minimum: i64, maximum: i64, width: u32, scale: f64, offset: f64 },
}

impl Codec {
    /// Bits per record in the bytestream.
    pub(crate) fn width(&self) -> u32 {
        match self {
            Codec::F64 => 64,
            Codec::F32 => 32,
            Codec::Int { width, .. } | Codec::Scaled { width, .. } => *width,
        }
    }

    /// Number of trailing bits a stream may carry after its last record: fewer than the
    /// packing word of 8, 16, 32 or 64 bits for integers (so `word` here, exclusive), and
    /// none for floats or zero-width integers (so 1, exclusive) \[unverified: word padding
    /// to confirm against ASTM E2807\].
    pub(crate) fn pad_limit(&self) -> u64 {
        match self {
            Codec::F64 | Codec::F32 => 1,
            Codec::Int { width, .. } | Codec::Scaled { width, .. } => match *width {
                0 => 1,
                w => u64::from(word_bits(w)),
            },
        }
    }

    /// Bytes per record of the decoded column.
    pub(crate) fn column_bytes(&self) -> u64 {
        match self {
            Codec::F64 | Codec::Int { .. } => 8,
            Codec::F32 => 4,
            // Raw value and decoded value.
            Codec::Scaled { .. } => 16,
        }
    }

    /// The integer range, for integer codecs.
    pub(crate) fn range(&self) -> Option<(i64, i64)> {
        match self {
            Codec::Int { minimum, maximum, .. } | Codec::Scaled { minimum, maximum, .. } => Some((*minimum, *maximum)),
            _ => None,
        }
    }
}

/// The packing word for an integer of `width` bits (1 to 64): 8, 16, 32 or 64.
pub(crate) fn word_bits(width: u32) -> u32 {
    match width {
        0..=8 => 8,
        9..=16 => 16,
        17..=32 => 32,
        _ => 64,
    }
}

/// Bits needed for `maximum - minimum` (`ceil(log2(maximum - minimum + 1))`), 0 to 64.
pub(crate) fn int_width(minimum: i64, maximum: i64) -> u32 {
    let span = (i128::from(maximum) - i128::from(minimum)) as u128;
    128 - span.leading_zeros()
}

/// One prototype field as the codec layer uses it.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldPlan {
    name: Key,
    codec: Codec,
}

impl FieldPlan {
    /// The field name.
    pub fn name(&self) -> &Key {
        &self.name
    }

    /// The source precision reported for the field (for a scaled integer, the magnitude of
    /// its scale).
    pub fn precision(&self) -> FieldPrecision {
        match self.codec {
            Codec::F64 => FieldPrecision::F64,
            Codec::F32 => FieldPrecision::F32,
            Codec::Int { .. } => FieldPrecision::Integer,
            Codec::Scaled { scale, .. } => FieldPrecision::Scaled { scale: scale.abs() },
        }
    }

    /// Bits per record in the bytestream (0 for an integer field with `minimum == maximum`).
    pub fn bits_per_record(&self) -> u32 {
        self.codec.width()
    }

    /// The integer range `[minimum, maximum]` (raw values for scaled integers), defaults
    /// applied; `None` for floats.
    pub fn range(&self) -> Option<(i64, i64)> {
        self.codec.range()
    }

    /// `(scale, offset)` of a scaled-integer field, defaults applied.
    pub fn scale_offset(&self) -> Option<(f64, f64)> {
        match self.codec {
            Codec::Scaled { scale, offset, .. } => Some((scale, offset)),
            _ => None,
        }
    }

    pub(crate) fn codec(&self) -> &Codec {
        &self.codec
    }
}

/// Plans every field, applying the format defaults the XML layer leaves absent: integer
/// limits `i64::MIN` and `i64::MAX`, scale 1, offset 0, precision double. Fails with the
/// index of the first bad field and a reason: `prototype_empty`, `string_field_unsupported`,
/// `field_min_gt_max`, `field_scale` (zero or not finite), `field_offset` (not finite).
pub(crate) fn plan(prototype: &[FieldDesc]) -> Result<Vec<FieldPlan>, (Option<usize>, &'static str)> {
    if prototype.is_empty() {
        return Err((None, "prototype_empty"));
    }
    let mut out = Vec::with_capacity(prototype.len());
    for (i, f) in prototype.iter().enumerate() {
        let codec = match f.kind {
            FieldKind::Float { precision, .. } => match precision {
                Some(Precision::Single) => Codec::F32,
                Some(Precision::Double) | None => Codec::F64,
            },
            FieldKind::Integer { minimum, maximum } => {
                let (minimum, maximum) = limits(minimum, maximum).ok_or((Some(i), "field_min_gt_max"))?;
                Codec::Int { minimum, maximum, width: int_width(minimum, maximum) }
            }
            FieldKind::ScaledInteger { minimum, maximum, scale, offset } => {
                let (minimum, maximum) = limits(minimum, maximum).ok_or((Some(i), "field_min_gt_max"))?;
                let scale = scale.unwrap_or(1.0);
                if !scale.is_finite() || scale == 0.0 {
                    return Err((Some(i), "field_scale"));
                }
                let offset = offset.unwrap_or(0.0);
                if !offset.is_finite() {
                    return Err((Some(i), "field_offset"));
                }
                Codec::Scaled { minimum, maximum, width: int_width(minimum, maximum), scale, offset }
            }
            FieldKind::String => return Err((Some(i), "string_field_unsupported")),
        };
        out.push(FieldPlan { name: f.name.clone(), codec });
    }
    Ok(out)
}

fn limits(minimum: Option<i64>, maximum: Option<i64>) -> Option<(i64, i64)> {
    let minimum = minimum.unwrap_or(i64::MIN);
    let maximum = maximum.unwrap_or(i64::MAX);
    (minimum <= maximum).then_some((minimum, maximum))
}

/// A scaled-integer column: the raw integers and the decoded values `offset + scale × raw`
/// (one rounding, [`scaled_value`]). The values are always derived from the raw integers, so
/// the fields are private.
#[derive(Debug, Clone, PartialEq)]
pub struct ScaledColumn {
    raw: Vec<i64>,
    values: Vec<f64>,
    scale: f64,
    offset: f64,
}

impl ScaledColumn {
    /// Builds a column from raw integers. Fails `invalid_input` with `field_scale` (zero or
    /// not finite), `field_offset` (not finite) or `scaled_value_not_finite{record}` (the
    /// value overflows binary64; `record` is the index in `raw`).
    pub fn new(raw: Vec<i64>, scale: f64, offset: f64) -> Result<ScaledColumn, CvecError> {
        if !scale.is_finite() || scale == 0.0 {
            return Err(CvecError::InvalidInput { field: None, record: None, reason: "field_scale" });
        }
        if !offset.is_finite() {
            return Err(CvecError::InvalidInput { field: None, record: None, reason: "field_offset" });
        }
        let mut values = Vec::with_capacity(raw.len());
        for (j, &r) in raw.iter().enumerate() {
            match scaled_value(scale, offset, r) {
                Some(v) => values.push(v),
                None => {
                    return Err(CvecError::InvalidInput {
                        field: None,
                        record: Some(j as u64),
                        reason: "scaled_value_not_finite",
                    })
                }
            }
        }
        Ok(ScaledColumn { raw, values, scale, offset })
    }

    /// An empty column with room for `n` records (decoder use; values pushed in pairs).
    pub(crate) fn with_capacity(n: usize, scale: f64, offset: f64) -> ScaledColumn {
        ScaledColumn { raw: Vec::with_capacity(n), values: Vec::with_capacity(n), scale, offset }
    }

    pub(crate) fn push(&mut self, raw: i64, value: f64) {
        self.raw.push(raw);
        self.values.push(value);
    }

    /// The raw integers.
    pub fn raw(&self) -> &[i64] {
        &self.raw
    }

    /// The decoded values.
    pub fn values(&self) -> &[f64] {
        &self.values
    }

    /// The scale.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// The offset.
    pub fn offset(&self) -> f64 {
        self.offset
    }

    pub(crate) fn capacity_bytes(&self) -> u64 {
        (self.raw.capacity() as u64).saturating_mul(8).saturating_add((self.values.capacity() as u64).saturating_mul(8))
    }
}

/// One field's values in a batch, in record order.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldColumn {
    /// A binary64 field.
    F64(Vec<f64>),
    /// A binary32 field.
    F32(Vec<f32>),
    /// An integer field.
    I64(Vec<i64>),
    /// A scaled-integer field.
    Scaled(ScaledColumn),
}

impl FieldColumn {
    /// Number of records.
    pub fn len(&self) -> usize {
        match self {
            FieldColumn::F64(v) => v.len(),
            FieldColumn::F32(v) => v.len(),
            FieldColumn::I64(v) => v.len(),
            FieldColumn::Scaled(c) => c.raw.len(),
        }
    }

    /// True if the column holds no record.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Allocated bytes of the column's buffers.
    pub(crate) fn capacity_bytes(&self) -> u64 {
        match self {
            FieldColumn::F64(v) => (v.capacity() as u64).saturating_mul(8),
            FieldColumn::F32(v) => (v.capacity() as u64).saturating_mul(4),
            FieldColumn::I64(v) => (v.capacity() as u64).saturating_mul(8),
            FieldColumn::Scaled(c) => c.capacity_bytes(),
        }
    }
}

/// Up to [`super::BATCH_RECORDS`] records, one column per prototype field in prototype order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RecordBatch {
    /// The columns.
    pub fields: Vec<FieldColumn>,
}

impl RecordBatch {
    /// Number of records (that of the first column; 0 without columns).
    pub fn len(&self) -> usize {
        self.fields.first().map_or(0, FieldColumn::len)
    }

    /// True if the batch holds no record.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
