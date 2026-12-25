//! Acquisition policy (HAL.ACQ.POLICY). Both decisions use only the supplied inputs.
//! Keep the evaluation instant with the command so replay uses the same UTC day.

use fid_canon::CValue;
use fid_hal_idl::base::device::MAX_DCC_DIGESTS;
use fid_hal_idl::caps::{environment, linescan, rotary, tactile};
use fid_hal_idl::stamp::{AlgorithmSource, BatchRef, CalibrationStatus, ClaimedQuantity, MAX_METHOD_CHARS};
use fid_hal_idl::{
    CalDate, CalibrationState, CapabilityPackage, ErrorCode, ExternalClaim, Quantity, SiUnit, UntrustedText,
};
use std::collections::BTreeMap;

/// Reference to which a tenant's expiry policy applies.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum CalItem {
    Calibration,
    Qualification,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PolicyMode {
    #[default]
    Flag,
    Block,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CalPolicy {
    /// Missing entries default to flagging the affected batches.
    pub per_item: BTreeMap<CalItem, PolicyMode>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalReason {
    Expired,
    NotQualified,
    Unknown,
    InvalidInput,
}

impl CalReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::Expired => ErrorCode::CalibrationExpired.as_str(),
            Self::NotQualified => ErrorCode::NotQualified.as_str(),
            Self::Unknown => "CALIBRATION_UNKNOWN",
            Self::InvalidInput => "policy_input_invalid",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum CalVerdict {
    Allow,
    Flag(CalReason),
    Block(CalReason),
}

impl CalVerdict {
    /// Apply before creating a stream. The success value travels with every stamp.
    pub fn start_status(self) -> Result<CalibrationStatus, CalReason> {
        match self {
            Self::Allow => Ok(CalibrationStatus::Valid),
            Self::Flag(CalReason::Unknown) => Ok(CalibrationStatus::Unknown),
            Self::Flag(reason @ CalReason::InvalidInput) | Self::Block(reason) => Err(reason),
            Self::Flag(_) => Ok(CalibrationStatus::Expired),
        }
    }

    pub fn to_value(self) -> CValue {
        let (decision, reason) = match self {
            Self::Allow => ("allow", None),
            Self::Flag(r) => ("flag", Some(r)),
            Self::Block(r) => ("block", Some(r)),
        };
        let mut obj = BTreeMap::from([("decision".into(), CValue::Str(decision.into()))]);
        if let Some(r) = reason {
            obj.insert("reason".into(), CValue::Str(r.code().into()));
        }
        CValue::Obj(obj)
    }
}

// Gregorian day relative to 1970-01-01. Count from March so each leap day ends a year.
// CalDate admits only years 0001..9999. Comparing days avoids nanosecond overflow.
fn epoch_day(date: &CalDate) -> Option<i64> {
    let mut parts = date.as_str().split('-');
    let year = parts.next()?.parse::<i64>().ok()?;
    let month = parts.next()?.parse::<i64>().ok()?;
    let day = parts.next()?.parse::<i64>().ok()?;
    let y = year - i64::from(month <= 2);
    let m = if month <= 2 { month + 9 } else { month - 3 };
    Some(365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 719_469)
}

/// Device@1 has one inclusive UTC validity date for the references supplied. Missing
/// evidence (including an absent date) is unknown even under a blocking expiry policy.
/// If both items expire, a block wins over a flag, with calibration first on ties.
pub fn check_calibration(state: &CalibrationState, policy: &CalPolicy, now_utc_ns: i64) -> CalVerdict {
    use CalReason::{Expired, InvalidInput, NotQualified, Unknown};
    use CalVerdict::{Allow, Block, Flag};

    // A caller may have built the public struct directly instead of using the IDL reader.
    if state.dcc_digests.len() > MAX_DCC_DIGESTS
        || !state.dcc_digests.windows(2).all(|pair| matches!(pair, [a, b] if a < b))
        || state.qualification_ref.as_ref().is_some_and(|r| !r.is_complete_reference())
    {
        return Block(InvalidInput);
    }
    let calibration = !state.dcc_digests.is_empty();
    let qualification = state.qualification_ref.is_some();
    if !calibration && !qualification {
        return Flag(Unknown);
    }
    let Some(until) = &state.valid_until else { return Flag(Unknown) };
    let Some(last_day) = epoch_day(until) else { return Block(InvalidInput) };
    if now_utc_ns.div_euclid(86_400_000_000_000) <= last_day {
        return Allow;
    }
    for (present, item, reason) in
        [(calibration, CalItem::Calibration, Expired), (qualification, CalItem::Qualification, NotQualified)]
    {
        if present && policy.per_item.get(&item) == Some(&PolicyMode::Block) {
            return Block(reason);
        }
    }
    Flag(if calibration { Expired } else { NotQualified })
}

/// A malformed report or incompatible raw-field declaration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PolicyInputInvalid;

impl PolicyInputInvalid {
    pub fn code(self) -> &'static str {
        CalReason::InvalidInput.code()
    }
}

impl std::fmt::Display for PolicyInputInvalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for PolicyInputInvalid {}

/// Raw measurement fields for one negotiated payload, prepared once per stream.
/// The runtime supplies the package's raw field list, never the device report. Metadata
/// columns such as timestamps and resolution need not be exposed as observations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilitySchema {
    raw: BTreeMap<String, SiUnit>,
}

impl CapabilitySchema {
    /// Project the named raw fields from a compiled package. Reject unknown schemas,
    /// undeclared or duplicate fields, and packages that fail the IDL export check.
    pub fn from_package<P: CapabilityPackage>(
        payload_schema: &str,
        raw_fields: &[&str],
    ) -> Result<Self, PolicyInputInvalid> {
        let package = P::description();
        package.validate().map_err(|_| PolicyInputInvalid)?;
        // Rotary has a scalar response instead of a batch layout. Use the same field
        // and unit as its wire decoder. Require a package match even for an empty list.
        let scalar = package.manifest.name == rotary::PACKAGE_NAME && payload_schema == rotary::REPORT_TAG;
        let columns = if scalar {
            &[][..]
        } else {
            let id = match payload_schema {
                tactile::SCAN_TAG | tactile::POINT_TAG => tactile::BATCH_SCHEMA_ID,
                linescan::HEADER_TAG | "line-scan-profile/1" => linescan::BATCH_SCHEMA_ID,
                environment::BATCH_TAG | environment::READING_TAG => environment::BATCH_SCHEMA_ID,
                // Gauge's wire tag covers both lengths and angles. The caller selects
                // the batch schema with gauge::batch_schema_for before projecting it.
                id => id,
            };
            &package.batch_schemas.iter().find(|s| s.id == id).ok_or(PolicyInputInvalid)?.columns[..]
        };
        let mut raw = BTreeMap::new();
        for &field in raw_fields {
            let unit = if scalar && field == rotary::ANGLE_FIELD {
                rotary::ANGLE_UNIT
            } else {
                columns.iter().find(|c| c.name == field).ok_or(PolicyInputInvalid)?.unit
            };
            if raw.insert(field.into(), unit).is_some() {
                return Err(PolicyInputInvalid);
            }
        }
        Ok(Self { raw })
    }
}

/// One reported value, including its source batch and the device's untrusted method text.
/// Validate the possible claim before classification so an invalid claim cannot become an
/// observation as a fallback.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportedQuantity {
    value: Quantity,
    claim: ExternalClaim,
}

impl ReportedQuantity {
    pub fn new(field: &str, value: Quantity, method: &str, batch: BatchRef) -> Result<Self, PolicyInputInvalid> {
        // Bound allocation before handing the exact record to the stamp validator.
        if field.len() > 64 || method.len() > 4 * MAX_METHOD_CHARS {
            return Err(PolicyInputInvalid);
        }
        let claim = ExternalClaim {
            quantity: field.into(),
            value: ClaimedQuantity::new(value.value(), value.unit()).map_err(|_| PolicyInputInvalid)?,
            algorithm_source: AlgorithmSource::Device,
            method: UntrustedText::new(method),
            batch,
        };
        claim.canonical_bytes().map_err(|_| PolicyInputInvalid)?;
        Ok(Self { value, claim })
    }
}

/// Only the observation branch exposes a measured Quantity. The other branch retains
/// the IDL's separate ClaimedQuantity and the full source-batch reference.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum Classification {
    Observation { field: String, value: Quantity, batch: BatchRef },
    ExternalClaim(ExternalClaim),
}

impl Classification {
    pub fn to_value(&self) -> CValue {
        match self {
            Self::ExternalClaim(c) => c.to_value(),
            Self::Observation { field, value, batch } => CValue::Obj(BTreeMap::from([
                ("field".into(), CValue::Str(field.clone())),
                ("value".into(), value.to_value()),
                ("batch_id".into(), CValue::Str(batch.batch_id.to_string())),
                ("batch_digest".into(), CValue::Str(batch.batch_digest.as_str().into())),
            ])),
        }
    }
}

/// Only exact field and SI unit matches are observations.
pub fn classify(q: &ReportedQuantity, cap: &CapabilitySchema) -> Classification {
    if cap.raw.get(&q.claim.quantity) == Some(&q.value.unit()) {
        Classification::Observation { field: q.claim.quantity.clone(), value: q.value, batch: q.claim.batch }
    } else {
        Classification::ExternalClaim(q.claim.clone())
    }
}
