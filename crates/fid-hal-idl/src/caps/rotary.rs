//! Read-only `Rotary@1` angle reports and the `Rotary-core@1` profile (`HAL.IDL.CNC.ROT`).
//! The package validator rejects non-R0 operations even in a modified description.
//! A subscription streams individual reports, without a device-control or motion operation.

use crate::base::device::{ConformanceProfile, ProfileItem};
use crate::caps::reading::{
    canonical, check_identity, closed, def_ref, enumeration, obj, string_schema, text, untrusted, Fields, ReadingError,
    INT_STRING_LEN, MAX_IDENTITY_BYTES, MAX_READING_BYTES,
};
use crate::caps::stream::ItemFailure;
use crate::package::{CapabilityPackage, OperationDesc, PackageDescription, PackageManifest, SemanticsNote};
use crate::{ErrorCode, Quantity, SiUnit, UntrustedText};
use fid_canon::CValue;
use fid_types::SideEffect;
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fmt;

pub const PACKAGE_NAME: &str = "Rotary";
pub const PACKAGE_VERSION: &str = "1.0.0";
pub const PROFILE_ID: &str = "Rotary-core@1";
pub const REPORT_TAG: &str = "angle-report/1";
/// The scalar observation field and its only permitted unit.
pub const ANGLE_FIELD: &str = "angle";
pub const ANGLE_UNIT: SiUnit = SiUnit::Radian;

/// Kind of axis declared in `describe_axes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisKind {
    Table,
    HeadA,
    HeadB,
    Other,
}

impl AxisKind {
    pub const ALL: [Self; 4] = [Self::Table, Self::HeadA, Self::HeadB, Self::Other];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::HeadA => "head_a",
            Self::HeadB => "head_b",
            Self::Other => "other",
        }
    }

    fn read(fields: &Fields<'_>) -> Result<Self, ReadingError> {
        let kind = fields.str("kind")?;
        Self::ALL.into_iter().find(|k| k.as_str() == kind).ok_or_else(|| ReadingError::invalid("/kind", "kind_unknown"))
    }
}

/// One axis in `describe_axes`. Its physical travel limits in radians may span multiple turns.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisInfo {
    pub axis_id: UntrustedText,
    pub kind: AxisKind,
    pub range: [Quantity; 2],
}

impl AxisInfo {
    pub fn validate(&self) -> Result<(), ReadingError> {
        check_identity("axis_id", &self.axis_id)?;
        for q in self.range {
            if q.unit() != SiUnit::Radian {
                return Err(ReadingError::unit("range", q.unit()));
            }
        }
        let [min, max] = self.range;
        if min.value() >= max.value() {
            return Err(ReadingError::range("range", "empty"));
        }
        Ok(())
    }

    pub fn to_value(&self) -> CValue {
        let [min, max] = self.range;
        obj(vec![
            ("axis_id", untrusted(&self.axis_id)),
            ("kind", text(self.kind.as_str())),
            ("range", obj(vec![("min", min.to_value()), ("max", max.to_value())])),
        ])
    }

    pub fn from_value(value: &CValue) -> Result<Self, ReadingError> {
        let fields = Fields::new(value, "", &["axis_id", "kind", "range"])?;
        let range = fields.get("range").ok_or_else(|| ReadingError::invalid("/range", "field_missing"))?;
        let limits = Fields::new(range, "/range", &["min", "max"])?;
        let axis = Self {
            axis_id: fields.identity("axis_id")?,
            kind: AxisKind::read(&fields)?,
            range: [limits.quantity("min")?, limits.quantity("max")?],
        };
        axis.validate()?;
        Ok(axis)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RotaryError {
    AngleNotNormalised,
    Reading(ReadingError),
}

impl RotaryError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::AngleNotNormalised => "angle_not_normalised",
            Self::Reading(e) => e.code(),
        }
    }
}

impl From<ReadingError> for RotaryError {
    fn from(e: ReadingError) -> Self {
        Self::Reading(e)
    }
}

impl fmt::Display for RotaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reading(e) => e.fmt(f),
            Self::AngleNotNormalised => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for RotaryError {}

/// One angle observed on an axis. Both device and host times are required, in ns.
#[derive(Debug, Clone, PartialEq)]
pub struct AngleReport {
    pub axis_id: UntrustedText,
    pub kind: AxisKind,
    pub angle: Quantity,
    pub t_dev: i64,
    pub t_host: i64,
    pub indexed: bool,
}

const REPORT_FIELDS: [&str; 7] = [ANGLE_FIELD, "axis_id", "indexed", "kind", "schema", "t_dev", "t_host"];

impl AngleReport {
    /// Reject angles outside (-pi, pi] without changing the device reading.
    pub fn validate(&self) -> Result<(), RotaryError> {
        check_identity("axis_id", &self.axis_id)?;
        if self.angle.unit() != ANGLE_UNIT {
            return Err(ReadingError::unit(ANGLE_FIELD, self.angle.unit()).into());
        }
        let angle = self.angle.value();
        if angle <= -PI || angle > PI {
            return Err(RotaryError::AngleNotNormalised);
        }
        Ok(())
    }

    /// Checked canonical JSON. Times use decimal strings, angles use exact binary64 bits.
    pub fn to_json(&self) -> Result<Vec<u8>, RotaryError> {
        self.validate()?;
        Ok(canonical(&obj(vec![
            ("schema", text(REPORT_TAG)),
            ("axis_id", untrusted(&self.axis_id)),
            ("kind", text(self.kind.as_str())),
            (ANGLE_FIELD, self.angle.to_value()),
            ("t_dev", CValue::I64(self.t_dev)),
            ("t_host", CValue::I64(self.t_host)),
            ("indexed", CValue::Bool(self.indexed)),
        ]))?)
    }

    /// Read a single canonical report with the same bounds as a scalar reading.
    pub fn from_json(bytes: &[u8]) -> Result<Self, RotaryError> {
        let value = fid_canon::parse_with_budget(bytes, MAX_READING_BYTES, 3, 64)
            .map_err(|_| ReadingError::invalid("", "json"))?;
        let fields = Fields::new(&value, "", &REPORT_FIELDS)?;
        fields.tag(REPORT_TAG)?;
        let Some(CValue::Bool(indexed)) = fields.get("indexed") else {
            return Err(ReadingError::invalid("/indexed", "expected_boolean").into());
        };
        let report = Self {
            axis_id: fields.identity("axis_id")?,
            kind: AxisKind::read(&fields)?,
            angle: fields.quantity(ANGLE_FIELD)?,
            t_dev: fields.i64("t_dev")?,
            t_host: fields.i64("t_host")?,
            indexed: *indexed,
        };
        if report.to_json()? != bytes {
            return Err(ReadingError::invalid("", "not_canonical").into());
        }
        Ok(report)
    }
}

pub const ITEM_ANGLE: &str = "RO-01";
pub const ITEM_AXIS: &str = "RO-02";
pub const ITEM_TIMESTAMPS: &str = "RO-03";

pub const ROTARY_CORE: ConformanceProfile = ConformanceProfile {
    id: PROFILE_ID,
    items: &[
        ProfileItem {
            id: ITEM_ANGLE,
            title: "Angle normalisation",
            checks: &["each angle is in radians in (-pi, pi]"],
        },
        ProfileItem {
            id: ITEM_AXIS,
            title: "Axis-ID consistency",
            checks: &["each axis ID matches exactly one entry in describe_axes with the same kind"],
        },
        ProfileItem {
            id: ITEM_TIMESTAMPS,
            title: "Per-axis timestamp monotonicity",
            checks: &["on each axis t_dev strictly increases and t_host never decreases"],
        },
    ],
};

/// Check all three profile items on a recording. Axes may be interleaved and multiple
/// samples may share one host receipt time. Keep just the last timestamp pair per axis.
pub fn check_reports(axes: &[AxisInfo], reports: &[AngleReport]) -> Result<(), ItemFailure> {
    let mut by_id = BTreeMap::new();
    for (i, axis) in axes.iter().enumerate() {
        axis.validate().map_err(|e| ItemFailure { item: ITEM_AXIS, reason: e.code(), index: Some(i) })?;
        if by_id.insert(&axis.axis_id, (axis.kind, None)).is_some() {
            return Err(ItemFailure { item: ITEM_AXIS, reason: "axis_duplicate", index: Some(i) });
        }
    }
    if reports.is_empty() {
        return Err(ItemFailure { item: ITEM_ANGLE, reason: "no_reports", index: None });
    }
    for (i, report) in reports.iter().enumerate() {
        let fail = |item, reason| ItemFailure { item, reason, index: Some(i) };
        let Some((kind, previous)) = by_id.get_mut(&report.axis_id) else {
            return Err(fail(ITEM_AXIS, "axis_unknown"));
        };
        if *kind != report.kind {
            return Err(fail(ITEM_AXIS, "axis_kind_mismatch"));
        }
        report.validate().map_err(|e| fail(ITEM_ANGLE, e.code()))?;
        if previous.is_some_and(|(dev, host)| report.t_dev <= dev || report.t_host < host) {
            return Err(fail(ITEM_TIMESTAMPS, "timestamps_not_monotonic"));
        }
        *previous = Some((report.t_dev, report.t_host));
    }
    Ok(())
}

fn definitions() -> BTreeMap<String, CValue> {
    let kinds = AxisKind::ALL.map(AxisKind::as_str);
    let range = closed(vec![("min", def_ref("Angle")), ("max", def_ref("Angle"))], &["min", "max"]);
    let info = closed(
        vec![("axis_id", def_ref("AxisId")), ("kind", def_ref("AxisKind")), ("range", range)],
        &["axis_id", "kind", "range"],
    );
    let report = closed(
        vec![
            (ANGLE_FIELD, def_ref("Angle")),
            ("axis_id", def_ref("AxisId")),
            ("indexed", obj(vec![("type", text("boolean"))])),
            ("kind", def_ref("AxisKind")),
            ("schema", enumeration(&[REPORT_TAG])),
            ("t_dev", string_schema(INT_STRING_LEN)),
            ("t_host", string_schema(INT_STRING_LEN)),
        ],
        &REPORT_FIELDS,
    );
    BTreeMap::from([
        ("SessionId".into(), string_schema(36)),
        ("AxisId".into(), string_schema(MAX_IDENTITY_BYTES)),
        ("AxisKind".into(), enumeration(&kinds)),
        (
            "Angle".into(),
            closed(
                vec![("unit", enumeration(&[ANGLE_UNIT.as_str()])), ("value", string_schema(18))],
                &["unit", "value"],
            ),
        ),
        ("AxisInfo".into(), info),
        ("AngleReport".into(), report),
    ])
}

pub const SEMANTICS: &str = "# Rotary@1 angle reports\n\n\
describe_axes lists axis IDs, kinds and physical travel limits in radians. get_angles reads \
a snapshot. subscribe_angles streams one angle-report/1 per response. Each report carries \
the axis ID and kind, the angle in (-pi, pi] radians, device and host timestamps in ns and \
whether the axis is indexed. All three operations are read-only. Rotation belongs to CncMotion.\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RotaryPackage;

impl CapabilityPackage for RotaryPackage {
    fn description() -> PackageDescription {
        let array = |item| obj(vec![("type", text("array")), ("items", def_ref(item))]);
        let operation = |name: &str, key: &str, payload| OperationDesc {
            name: name.to_owned(),
            class: SideEffect::R0,
            request: closed(vec![("session_id", def_ref("SessionId"))], &["session_id"]),
            response: closed(vec![(key, payload)], &[key]),
            errors: vec![ErrorCode::Transient, ErrorCode::CommLost, ErrorCode::Unsupported, ErrorCode::Internal],
            live_settings: Vec::new(),
        };
        PackageDescription {
            manifest: PackageManifest {
                name: PACKAGE_NAME.into(),
                version: PACKAGE_VERSION.into(),
                deprecated: false,
                tier3_usable: true,
            },
            defs: definitions(),
            operations: vec![
                operation("describe_axes", "axes", array("AxisInfo")),
                operation("get_angles", "reports", array("AngleReport")),
                operation("subscribe_angles", "report", def_ref("AngleReport")),
            ],
            batch_schemas: Vec::new(),
            semantics: SemanticsNote::new(SEMANTICS),
            profile: ROTARY_CORE.description(),
        }
    }
}
