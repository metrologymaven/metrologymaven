//! TactileProbe@1 payloads and tip selection (HAL.IDL.CNC.TACT).
//!
//! A point is a closed canonical JSON record. All real numbers use binary64 bit
//! strings and all timestamps use decimal nanoseconds. Omit absent fields.
//! The producer supplies the outward sign of the direction. Validation checks
//! the length without altering a reported component or applying compensation.

mod package;

use crate::base::error::{DeviceText, ErrorCode};
use crate::caps::linescan::{element_bytes, EncodedArray, ValidityMask, MAX_SAMPLES};
use crate::caps::reading::{check_identity, obj, text, time_pairs, untrusted, Fields, ReadingError, MAX_READING_BYTES};
use crate::units::{f64_bits, Frame, FrameKind, Quantity, SiUnit, Timestamp, UnitVector3};
use crate::UntrustedText;
use fid_canon::CValue;
use std::collections::BTreeSet;
use std::fmt;

pub use package::{
    TactileOperation, TactileProbePackage, BATCH_SCHEMA_ID, PACKAGE_NAME, PACKAGE_VERSION, PROFILE_ID, SEMANTICS,
    TACTILE_CORE,
};

/// Wire tag for a single probe point.
pub const POINT_TAG: &str = "probe-point/1";
/// Stamp payload tag for the `tactile.scan_points` columnar batch.
pub const SCAN_TAG: &str = "scan-point-batch/1";

/// A failed payload check. Codes are stable across the JSON and typed APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TactileError {
    PointInvalid,
    FrameInvalid,
    DirectionNotUnit,
    TipIdInvalid,
    TipRadiusInvalid,
    QualityInvalid,
    ArrayLengthMismatch,
    EncodingInvalid,
    SampleNotFinite,
    TimestampsNotMonotonic,
}

impl TactileError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::PointInvalid => "point_invalid",
            Self::FrameInvalid => "frame_invalid",
            Self::DirectionNotUnit => "direction_not_unit",
            Self::TipIdInvalid => "tip_id_invalid",
            Self::TipRadiusInvalid => "tip_radius_invalid",
            Self::QualityInvalid => "quality_invalid",
            Self::ArrayLengthMismatch => "array_length_mismatch",
            Self::EncodingInvalid => "encoding_invalid",
            Self::SampleNotFinite => "sample_not_finite",
            Self::TimestampsNotMonotonic => "timestamps_not_monotonic",
        }
    }
}

impl fmt::Display for TactileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for TactileError {}

impl From<ReadingError> for TactileError {
    fn from(_: ReadingError) -> Self {
        Self::PointInvalid
    }
}

/// One entry in list_tips. Qualification stays a reference to the device record.
#[derive(Debug, Clone, PartialEq)]
pub struct TipInfo {
    pub tip_id: UntrustedText,
    pub radius: Quantity,
    pub qualification_ref: Option<DeviceText>,
}

/// Validate the list and resolve a select_tip request, without I/O or rack motion.
/// An ambiguous list cannot authorize selection even if one matching entry is qualified.
pub fn select_tip<'a>(tips: &'a [TipInfo], tip_id: &UntrustedText) -> Result<&'a TipInfo, ErrorCode> {
    let mut ids = BTreeSet::new();
    for tip in tips {
        if check_identity("tip_id", &tip.tip_id).is_err()
            || !ids.insert(&tip.tip_id)
            || tip.radius.unit() != SiUnit::Metre
            || tip.radius.value() <= 0.0
        {
            return Err(ErrorCode::ConfigInvalid);
        }
    }
    let tip = tips.iter().find(|t| &t.tip_id == tip_id).ok_or(ErrorCode::OutOfRange)?;
    if !tip.qualification_ref.as_ref().is_some_and(DeviceText::is_complete_reference) {
        return Err(ErrorCode::NotQualified);
    }
    Ok(tip)
}

fn check_header(frame: Frame, tip: &UntrustedText) -> Result<(), TactileError> {
    if !matches!(frame.kind, FrameKind::Device | FrameKind::Machine) {
        return Err(TactileError::FrameInvalid);
    }
    check_identity("tip_id", tip).map_err(|_| TactileError::TipIdInvalid)
}

// Tactile directions must already be normalized to binary64 roundoff. The shared
// UnitVector3 tolerance admits (1, 0, 1e-6) while AC-2 explicitly excludes it.
// Allow rounding of the normalized components, three products and two additions.
fn check_direction([x, y, z]: [f64; 3]) -> Result<(), TactileError> {
    let squared = x * x + y * y + z * z;
    if (squared - 1.0).abs() <= 16.0 * f64::EPSILON {
        Ok(())
    } else {
        Err(TactileError::DirectionNotUnit)
    }
}

/// A touch point in its declared machine or device frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbePoint {
    pub frame: Frame,
    pub position: [Quantity; 3],
    /// Unit vector pointing out of the material.
    pub direction: UnitVector3,
    pub tip_id: UntrustedText,
    /// Required even when the device has already compensated the position.
    pub tip_radius: Quantity,
    pub t_dev: Option<i64>,
    pub t_host: i64,
    pub quality: Option<f64>,
    pub compensated: bool,
}

impl ProbePoint {
    pub fn validate(&self) -> Result<(), TactileError> {
        check_header(self.frame, &self.tip_id)?;
        if self.position.iter().any(|q| q.unit() != SiUnit::Metre) {
            return Err(TactileError::PointInvalid);
        }
        check_direction(self.direction.components())?;
        let radius = self.tip_radius.value();
        if self.tip_radius.unit() != SiUnit::Metre || radius < 0.0 || (!self.compensated && radius == 0.0) {
            return Err(TactileError::TipRadiusInvalid);
        }
        if self.quality.is_some_and(|q| !(0.0..=1.0).contains(&q)) {
            return Err(TactileError::QualityInvalid);
        }
        Ok(())
    }

    /// Validate and encode the canonical point record.
    pub fn to_json(&self) -> Result<Vec<u8>, TactileError> {
        self.validate()?;
        let mut fields = time_pairs(Timestamp { t_dev: self.t_dev, t_host: self.t_host });
        fields.extend([
            ("schema", text(POINT_TAG)),
            ("frame", self.frame.to_value()),
            ("position", CValue::Arr(self.position.into_iter().map(Quantity::to_value).collect())),
            ("direction", self.direction.to_value()),
            ("tip_id", untrusted(&self.tip_id)),
            ("tip_radius", self.tip_radius.to_value()),
            ("compensated", CValue::Bool(self.compensated)),
        ]);
        if let Some(q) = self.quality {
            fields.push(("quality", CValue::F64Bits(q)));
        }
        fid_canon::to_canonical_bytes(&obj(fields)).map_err(|_| TactileError::PointInvalid)
    }

    /// Read exactly one canonical point. The byte, depth and element bounds apply before decoding.
    pub fn from_json(bytes: &[u8]) -> Result<Self, TactileError> {
        use TactileError::*;
        let v = fid_canon::parse_with_budget(bytes, MAX_READING_BYTES, 4, 64).map_err(|_| PointInvalid)?;
        let f = Fields::new(
            &v,
            "",
            &[
                "schema",
                "frame",
                "position",
                "direction",
                "tip_id",
                "tip_radius",
                "t_host",
                "t_dev",
                "quality",
                "compensated",
            ],
        )?;
        f.tag(POINT_TAG)?;
        let Some(CValue::Arr(position)) = f.get("position") else { return Err(PointInvalid) };
        let [x, y, z] = position.as_slice() else { return Err(PointInvalid) };
        let coordinate = |v: &CValue| Quantity::from_value(v.clone()).map_err(|_| PointInvalid);
        let Some(CValue::Bool(compensated)) = f.get("compensated") else { return Err(PointInvalid) };
        let point = Self {
            frame: Frame::from_value(f.get("frame").ok_or(FrameInvalid)?.clone()).map_err(|_| FrameInvalid)?,
            position: [coordinate(x)?, coordinate(y)?, coordinate(z)?],
            direction: UnitVector3::from_value(f.get("direction").ok_or(DirectionNotUnit)?.clone())
                .map_err(|_| DirectionNotUnit)?,
            tip_id: f.identity("tip_id").map_err(|_| TipIdInvalid)?,
            tip_radius: f.quantity("tip_radius").map_err(|_| TipRadiusInvalid)?,
            t_dev: f.opt_i64("t_dev")?,
            t_host: f.i64("t_host")?,
            quality: f
                .get("quality")
                .map(|v| f64_bits("quality", v.clone()))
                .transpose()
                .map_err(|_| QualityInvalid)?,
            compensated: *compensated,
        };
        if point.to_json()? != bytes {
            return Err(PointInvalid);
        }
        Ok(point)
    }
}

/// One tip, one declared frame and one sequence number per scan point.
/// The validity mask covers all six components together.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanPointBatch {
    pub seq_from: u64,
    pub seq_to: u64,
    pub frame: Frame,
    pub tip_id: UntrustedText,
    pub x: EncodedArray,
    pub y: EncodedArray,
    pub z: EncodedArray,
    pub i: EncodedArray,
    pub j: EncodedArray,
    pub k: EncodedArray,
    pub valid: ValidityMask,
    pub t_dev: Option<Vec<i64>>,
    pub t_host: Vec<i64>,
}

impl ScanPointBatch {
    /// Check exact byte lengths, including partial trailing elements. Masked rows
    /// keep their sequence and time, but their numeric payload is never read.
    pub fn validate(&self) -> Result<(), TactileError> {
        use TactileError::*;
        check_header(self.frame, &self.tip_id)?;
        let n = self.t_host.len();
        if n == 0
            || n as u64 > MAX_SAMPLES
            || self.seq_to.checked_sub(self.seq_from) != Some(n as u64 - 1)
            || self.valid.bits() != n as u64
            || self.t_dev.as_ref().is_some_and(|t| t.len() != n)
        {
            return Err(ArrayLengthMismatch);
        }
        let xyz = [&self.x, &self.y, &self.z];
        let ijk = [&self.i, &self.j, &self.k];
        for (arrays, unit) in [(xyz, SiUnit::Metre), (ijk, SiUnit::One)] {
            for a in arrays {
                if a.descriptor.unit() != unit {
                    return Err(EncodingInvalid);
                }
                if element_bytes(a.descriptor.numeric()).checked_mul(n) != Some(a.bytes.len()) {
                    return Err(ArrayLengthMismatch);
                }
            }
        }
        if self.t_host.windows(2).any(|p| p[0] > p[1])
            || self.t_dev.as_ref().is_some_and(|t| t.windows(2).any(|p| p[0] >= p[1]))
        {
            return Err(TimestampsNotMonotonic);
        }
        for row in 0..n {
            if self.valid.is_valid(row as u64) {
                let decode = |a: &EncodedArray| {
                    let raw = a.raw(row).ok_or(ArrayLengthMismatch)?;
                    a.descriptor.decode(raw).map(|v| v.value()).map_err(|_| SampleNotFinite)
                };
                for a in xyz {
                    decode(a)?;
                }
                check_direction([decode(&self.i)?, decode(&self.j)?, decode(&self.k)?])?;
            }
        }
        Ok(())
    }
}
