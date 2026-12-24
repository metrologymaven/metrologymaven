#![forbid(unsafe_code)]

//! Shared bounded volume decoding, unit scaling, metadata sanitization (`UntrustedText`),
//! and `D0` canonical source digest helpers for `fid-io-ct`.

use crate::error::CtIoError;
use fid_ct_voxel::VoxelGrid;
use fid_io_reg::UntrustedText;
use fid_kci::kci::Sha256;
use fid_types::Digest;
use std::collections::BTreeMap;

/// Resource limits enforced on every CT volume import before any large allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CtIoLimits {
    /// Maximum text/binary metadata header bytes accepted (default `1 MiB`).
    pub max_header_bytes: usize,
    /// Maximum raw voxel payload bytes accepted (default `512 MiB`).
    pub max_raw_bytes: u64,
    /// Maximum voxel count `nx * ny * nz` accepted (default `64_000_000`).
    pub max_voxels: usize,
    /// Maximum slices accepted for multi-slice TIFF or DICONDE stacks (default `8_192`).
    pub max_slices: usize,
    /// Maximum metadata key-value pairs retained in `CtVolumeDocument::metadata` (default `256`).
    pub max_metadata_entries: usize,
}

impl Default for CtIoLimits {
    fn default() -> Self {
        Self {
            max_header_bytes: 1024 * 1024,
            max_raw_bytes: 512 * 1024 * 1024,
            max_voxels: 64_000_000,
            max_slices: 8_192,
            max_metadata_entries: 256,
        }
    }
}

/// Scalar sample encoding in industrial CT voxel files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleType {
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    F32,
    F64,
}

impl SampleType {
    /// Width of one voxel sample in bytes.
    pub const fn byte_width(self) -> usize {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// Stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::I8 => "i8",
            Self::U16 => "u16",
            Self::I16 => "i16",
            Self::U32 => "u32",
            Self::I32 => "i32",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }
}

/// Binary endianness of multi-byte CT voxel samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteOrder {
    Little,
    Big,
}

impl ByteOrder {
    /// Stable wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Little => "little",
            Self::Big => "big",
        }
    }
}

/// Declared length unit in CT headers converted strictly to SI metres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LengthUnit {
    Metre,
    Centimetre,
    Millimetre,
    Micrometre,
    Inch,
}

impl LengthUnit {
    /// Exact multiplication factor converting one unit into SI metres.
    pub const fn to_metres(self) -> f64 {
        match self {
            Self::Metre => 1.0,
            Self::Centimetre => 0.01,
            Self::Millimetre => 0.001,
            Self::Micrometre => 1.0e-6,
            Self::Inch => 0.0254,
        }
    }

    /// Parses common CT header unit tokens case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
        match trimmed.to_ascii_lowercase().as_str() {
            "m" | "meter" | "meters" | "metre" | "metres" => Some(Self::Metre),
            "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => Some(Self::Centimetre),
            "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => Some(Self::Millimetre),
            "um" | "µm" | "μm" | "micron" | "microns" | "micrometer" | "micrometers" | "micrometre" | "micrometres" => {
                Some(Self::Micrometre)
            }
            "in" | "inch" | "inches" => Some(Self::Inch),
            _ => None,
        }
    }
}

/// Decoded industrial X-Ray CT volume carrying a validated `fid_ct_voxel::VoxelGrid`,
/// sanitized `UntrustedText` metadata, and deterministic `D0` content digests.
#[derive(Debug, Clone, PartialEq)]
pub struct CtVolumeDocument {
    /// Registered `fid-io-reg` format ID (e.g. `"ct-vgi"`, `"ct-nrrd"`, `"ct-diconde"`).
    pub format_id: &'static str,
    /// Sample encoding parsed from the source.
    pub sample_type: SampleType,
    /// Byte order of the source binary payload.
    pub byte_order: ByteOrder,
    /// Untrusted header provenance tags (`BTreeMap`, deterministic key order, both key and value C6-wrapped).
    pub metadata: BTreeMap<UntrustedText, UntrustedText>,
    /// Validated SI-metre 3D voxel volume ready for `fid_ct_voxel` metrology.
    pub grid: VoxelGrid,
    /// FIPS 180-4 SHA-256 digest over the exact input byte slices (domain-tagged & length-prefixed).
    pub source_digest: Digest,
    /// Canonical `D0` SHA-256 digest of `grid` (`grid.canonical_digest()`).
    pub grid_digest: Digest,
}

/// Computes a length-prefixed, domain-tagged SHA-256 digest over optional header bytes and raw parts.
pub(crate) fn digest_sources(format_id: &str, parts: &[&[u8]]) -> Digest {
    let mut h = Sha256::new();
    h.update(b"FIDIOCT\x01");
    h.update(&(format_id.len() as u64).to_le_bytes());
    h.update(format_id.as_bytes());
    h.update(&(parts.len() as u64).to_le_bytes());
    for part in parts {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    Digest::from_bytes(h.finish())
}

/// Checks `len <= limit` fail-closed.
#[inline]
pub(crate) fn check_header_limit(len: usize, limits: &CtIoLimits) -> Result<(), CtIoError> {
    if len > limits.max_header_bytes {
        return Err(CtIoError::BudgetExceeded { needed: len as u64, limit: limits.max_header_bytes as u64 });
    }
    Ok(())
}

/// Inserts a sanitized untrusted metadata entry respecting `limits.max_metadata_entries`.
pub(crate) fn insert_meta(
    meta: &mut BTreeMap<UntrustedText, UntrustedText>,
    key: &str,
    value: &str,
    limits: &CtIoLimits,
) -> Result<(), CtIoError> {
    let k = UntrustedText::new(key);
    if !meta.contains_key(&k) && meta.len() >= limits.max_metadata_entries {
        return Err(CtIoError::BudgetExceeded {
            needed: (meta.len() as u64) + 1,
            limit: limits.max_metadata_entries as u64,
        });
    }
    meta.insert(k, UntrustedText::from_string(value.to_string()));
    Ok(())
}

/// Computes `nx * ny * nz` checked against `limits.max_voxels` and minimum 3D dimension `2`.
pub(crate) fn checked_voxel_count(
    format: &'static str,
    dims: [usize; 3],
    limits: &CtIoLimits,
) -> Result<usize, CtIoError> {
    if dims[0] < 2 || dims[1] < 2 || dims[2] < 2 {
        return Err(CtIoError::InvalidField {
            format,
            field: "dims",
            detail: "3D CT volumes require at least 2 voxels per axis",
        });
    }
    let total = dims[0]
        .checked_mul(dims[1])
        .and_then(|xy| xy.checked_mul(dims[2]))
        .ok_or(CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_voxels as u64 })?;
    if total > limits.max_voxels {
        return Err(CtIoError::BudgetExceeded { needed: total as u64, limit: limits.max_voxels as u64 });
    }
    Ok(total)
}

/// Decodes raw binary x-fastest voxel samples with optional leading byte skip and linear
/// `raw * rescale_slope + rescale_intercept` transform into `Vec<f64>`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_raw_voxels(
    format: &'static str,
    raw: &[u8],
    skip_bytes: usize,
    dims: [usize; 3],
    sample_type: SampleType,
    byte_order: ByteOrder,
    rescale_slope: f64,
    rescale_intercept: f64,
    limits: &CtIoLimits,
) -> Result<Vec<f64>, CtIoError> {
    if !rescale_slope.is_finite() || !rescale_intercept.is_finite() {
        return Err(CtIoError::InvalidField { format, field: "rescale", detail: "must be finite" });
    }
    let total = checked_voxel_count(format, dims, limits)?;
    let width = sample_type.byte_width();
    let payload_bytes = (total as u64)
        .checked_mul(width as u64)
        .ok_or(CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_raw_bytes })?;
    let expected_total = (skip_bytes as u64)
        .checked_add(payload_bytes)
        .ok_or(CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_raw_bytes })?;
    if expected_total > limits.max_raw_bytes {
        return Err(CtIoError::BudgetExceeded { needed: expected_total, limit: limits.max_raw_bytes });
    }
    let found = raw.len() as u64;
    if found < expected_total {
        return Err(CtIoError::Truncated { at: found });
    }
    if found != expected_total {
        return Err(CtIoError::LengthMismatch { expected: expected_total, found });
    }

    let slice = &raw[skip_bytes..];
    decode_voxel_slice(slice, total, sample_type, byte_order, rescale_slope, rescale_intercept)
}

/// Decodes `count` tightly packed voxel samples from `slice` (exact length `count * width`).
pub(crate) fn decode_voxel_slice(
    slice: &[u8],
    count: usize,
    sample_type: SampleType,
    byte_order: ByteOrder,
    rescale_slope: f64,
    rescale_intercept: f64,
) -> Result<Vec<f64>, CtIoError> {
    let width = sample_type.byte_width();
    let expected = count.checked_mul(width).ok_or(CtIoError::AllocationFailed)?;
    if slice.len() != expected {
        return Err(CtIoError::LengthMismatch { expected: expected as u64, found: slice.len() as u64 });
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_| CtIoError::AllocationFailed)?;
    let apply_rescale = rescale_slope != 1.0 || rescale_intercept != 0.0;

    for (idx, chunk) in slice.chunks_exact(width).enumerate() {
        let raw_val = match (sample_type, byte_order) {
            (SampleType::U8, _) => f64::from(chunk[0]),
            (SampleType::I8, _) => f64::from(chunk[0] as i8),
            (SampleType::U16, ByteOrder::Little) => f64::from(u16::from_le_bytes([chunk[0], chunk[1]])),
            (SampleType::U16, ByteOrder::Big) => f64::from(u16::from_be_bytes([chunk[0], chunk[1]])),
            (SampleType::I16, ByteOrder::Little) => f64::from(i16::from_le_bytes([chunk[0], chunk[1]])),
            (SampleType::I16, ByteOrder::Big) => f64::from(i16::from_be_bytes([chunk[0], chunk[1]])),
            (SampleType::U32, ByteOrder::Little) => {
                f64::from(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            }
            (SampleType::U32, ByteOrder::Big) => {
                f64::from(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            }
            (SampleType::I32, ByteOrder::Little) => {
                f64::from(i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            }
            (SampleType::I32, ByteOrder::Big) => {
                f64::from(i32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            }
            (SampleType::F32, ByteOrder::Little) => {
                f64::from(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            }
            (SampleType::F32, ByteOrder::Big) => {
                f64::from(f32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            }
            (SampleType::F64, ByteOrder::Little) => {
                f64::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7]])
            }
            (SampleType::F64, ByteOrder::Big) => {
                f64::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7]])
            }
        };
        let val = if apply_rescale { raw_val * rescale_slope + rescale_intercept } else { raw_val };
        if !val.is_finite() {
            return Err(CtIoError::NonFiniteVoxel { index: idx });
        }
        out.push(val);
    }
    Ok(out)
}

/// Parses a whitespace-separated 3-tuple of positive `usize` dimensions.
pub(crate) fn parse_dims3(format: &'static str, field: &'static str, text: &str) -> Result<[usize; 3], CtIoError> {
    let mut parts = text.split_whitespace();
    let parse_one = |p: Option<&str>| -> Result<usize, CtIoError> {
        p.and_then(|s| s.parse::<usize>().ok()).ok_or(CtIoError::InvalidField {
            format,
            field,
            detail: "expected three unsigned integer dimensions",
        })
    };
    let nx = parse_one(parts.next())?;
    let ny = parse_one(parts.next())?;
    let nz = parse_one(parts.next())?;
    if parts.next().is_some() {
        return Err(CtIoError::InvalidField { format, field, detail: "expected exactly three dimensions" });
    }
    Ok([nx, ny, nz])
}

/// Parses a whitespace-separated 3-tuple of finite `f64` values.
pub(crate) fn parse_f64_triple(format: &'static str, field: &'static str, text: &str) -> Result<[f64; 3], CtIoError> {
    let mut parts = text.split_whitespace();
    let parse_one = |p: Option<&str>| -> Result<f64, CtIoError> {
        let v = p.and_then(|s| s.parse::<f64>().ok()).ok_or(CtIoError::InvalidField {
            format,
            field,
            detail: "expected three finite floats",
        })?;
        if !v.is_finite() {
            return Err(CtIoError::InvalidField { format, field, detail: "must be finite" });
        }
        Ok(v)
    };
    let a = parse_one(parts.next())?;
    let b = parse_one(parts.next())?;
    let c = parse_one(parts.next())?;
    if parts.next().is_some() {
        return Err(CtIoError::InvalidField { format, field, detail: "expected exactly three floats" });
    }
    Ok([a, b, c])
}

/// Parses a single finite `f64`.
pub(crate) fn parse_f64_finite(format: &'static str, field: &'static str, text: &str) -> Result<f64, CtIoError> {
    let v = text.trim().parse::<f64>().map_err(|_| CtIoError::InvalidField {
        format,
        field,
        detail: "invalid floating-point literal",
    })?;
    if !v.is_finite() {
        return Err(CtIoError::InvalidField { format, field, detail: "must be finite" });
    }
    Ok(v)
}

/// Parses a single `usize`.
pub(crate) fn parse_usize(format: &'static str, field: &'static str, text: &str) -> Result<usize, CtIoError> {
    text.trim().parse::<usize>().map_err(|_| CtIoError::InvalidField {
        format,
        field,
        detail: "invalid unsigned integer literal",
    })
}
