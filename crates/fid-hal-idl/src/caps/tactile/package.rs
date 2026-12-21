//! Language-neutral TactileProbe@1 export and stable conformance profile.

use super::POINT_TAG;
use crate::base::device::{ConformanceProfile, ProfileItem};
use crate::base::error::{ErrorCode, MAX_MESSAGE_BYTES};
use crate::caps::reading::{
    closed, def_ref, enumeration, obj, string_schema, text, INT_STRING_LEN, MAX_IDENTITY_BYTES,
};
use crate::package::{
    BatchColumnDesc, BatchSchemaDesc, CapabilityPackage, OperationDesc, PackageDescription, PackageManifest,
    SemanticsNote,
};
use crate::units::{EncodingDescriptor, NumericType, SiUnit};
use fid_canon::CValue;
use fid_types::SideEffect;
use std::collections::BTreeMap;

pub const PACKAGE_NAME: &str = "TactileProbe";
pub const PACKAGE_VERSION: &str = "1.0.0";
pub const PROFILE_ID: &str = "TactileProbe-core@1";
pub const BATCH_SCHEMA_ID: &str = "tactile.scan_points";

/// The three control operations. None moves a rack or axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TactileOperation {
    ListTips,
    GetTip,
    SelectTip,
}

impl TactileOperation {
    pub const ALL: [Self; 3] = [Self::ListTips, Self::GetTip, Self::SelectTip];

    pub const fn name(self) -> &'static str {
        match self {
            Self::ListTips => "list_tips",
            Self::GetTip => "get_tip",
            Self::SelectTip => "select_tip",
        }
    }

    pub const fn class(self) -> SideEffect {
        match self {
            Self::ListTips | Self::GetTip => SideEffect::R0,
            Self::SelectTip => SideEffect::D1,
        }
    }

    pub const fn errors(self) -> &'static [ErrorCode] {
        use ErrorCode::{CommLost, ConfigInvalid, Internal, NotQualified, OutOfRange, Transient};
        match self {
            Self::ListTips | Self::GetTip => &[Transient, CommLost, Internal],
            Self::SelectTip => &[Transient, CommLost, ConfigInvalid, OutOfRange, NotQualified, Internal],
        }
    }

    pub fn description(self) -> OperationDesc {
        let session = ("session_id", def_ref("SessionId"));
        let request = match self {
            Self::ListTips | Self::GetTip => closed(vec![session], &["session_id"]),
            Self::SelectTip => closed(vec![session, ("tip_id", def_ref("TipId"))], &["session_id", "tip_id"]),
        };
        let response = match self {
            Self::ListTips => closed(vec![("tips", array(def_ref("TipInfo")))], &["tips"]),
            Self::GetTip | Self::SelectTip => closed(vec![("tip", def_ref("TipInfo"))], &["tip"]),
        };
        OperationDesc {
            name: self.name().into(),
            class: self.class(),
            request,
            response,
            errors: self.errors().to_vec(),
            live_settings: Vec::new(),
        }
    }
}

fn array(items: CValue) -> CValue {
    obj(vec![("type", text("array")), ("items", items)])
}

fn defs() -> BTreeMap<String, CValue> {
    let boolean = || obj(vec![("type", text("boolean"))]);
    let length = closed(vec![("unit", enumeration(&["m"])), ("value", string_schema(18))], &["unit", "value"]);
    let frame = closed(vec![("id", string_schema(36)), ("kind", enumeration(&["machine", "device"]))], &["id", "kind"]);
    let reference =
        closed(vec![("bytes", string_schema(MAX_MESSAGE_BYTES)), ("truncated", boolean())], &["bytes", "truncated"]);
    let tip = closed(
        vec![("tip_id", def_ref("TipId")), ("radius", def_ref("Length")), ("qualification_ref", reference)],
        &["tip_id", "radius"],
    );
    let point = closed(
        vec![
            ("schema", enumeration(&[POINT_TAG])),
            ("frame", frame),
            ("position", array(def_ref("Length"))),
            ("direction", array(string_schema(18))),
            ("tip_id", def_ref("TipId")),
            ("tip_radius", def_ref("Length")),
            ("t_dev", string_schema(INT_STRING_LEN)),
            ("t_host", string_schema(INT_STRING_LEN)),
            ("quality", string_schema(18)),
            ("compensated", boolean()),
        ],
        &["schema", "frame", "position", "direction", "tip_id", "tip_radius", "t_host", "compensated"],
    );
    BTreeMap::from([
        ("SessionId".into(), string_schema(36)),
        ("TipId".into(), string_schema(MAX_IDENTITY_BYTES)),
        ("Length".into(), length),
        ("TipInfo".into(), tip),
        ("ProbePoint".into(), point),
    ])
}

// Reference encodings. A scan declares the actual numeric type and scale per column.
fn scan_schema() -> BatchSchemaDesc {
    let column = |name: &str, numeric, scale, unit| {
        EncodingDescriptor::new(numeric, scale, 0.0, unit).ok().map(|encoding| BatchColumnDesc {
            name: name.to_string(),
            unit,
            encoding,
        })
    };
    let columns = [
        column("x", NumericType::F64, 1.0, SiUnit::Metre),
        column("y", NumericType::F64, 1.0, SiUnit::Metre),
        column("z", NumericType::F64, 1.0, SiUnit::Metre),
        column("i", NumericType::F64, 1.0, SiUnit::One),
        column("j", NumericType::F64, 1.0, SiUnit::One),
        column("k", NumericType::F64, 1.0, SiUnit::One),
        column("t_host", NumericType::I64, 1e-9, SiUnit::Second),
        column("t_dev", NumericType::I64, 1e-9, SiUnit::Second),
    ];
    // An invalid encoding in a future revision makes the entire export fail validation.
    let columns = columns.into_iter().collect::<Option<Vec<_>>>().unwrap_or_default();
    BatchSchemaDesc { id: BATCH_SCHEMA_ID.into(), columns, validity_mask: true, seq_range: true }
}

/// Stable item IDs. Changes to the checks change the package digest.
pub const TACTILE_CORE: ConformanceProfile = ConformanceProfile {
    id: PROFILE_ID,
    items: &[
        ProfileItem {
            id: "TP-01",
            title: "Tip listing consistency",
            checks: &["each tip ID is unique and get_tip agrees with the selected list_tips entry"],
        },
        ProfileItem {
            id: "TP-02",
            title: "Tip qualification",
            checks: &["select_tip refuses a tip without a complete qualification reference with NOT_QUALIFIED"],
        },
        ProfileItem {
            id: "TP-03",
            title: "Point payload validity",
            checks: &[
                "position in m, unit outward direction, quality in [0, 1] when present",
                "tip radius is positive for uncompensated points and recorded on all points",
            ],
        },
        ProfileItem {
            id: "TP-04",
            title: "Scan array lengths",
            checks: &["each array and the validity mask cover the inclusive sequence range"],
        },
        ProfileItem {
            id: "TP-05",
            title: "Timestamp monotonicity",
            checks: &["host timestamps never decrease and device timestamps increase strictly when present"],
        },
    ],
};

pub const SEMANTICS: &str = "# TactileProbe@1 semantics\n\
\n\
- list_tips reports unique tip IDs, radii in m and optional qualification references. get_tip reports the active tip. \
select_tip selects an already qualified tip without rack or axis motion. It cannot create a qualification.\n\
- A probe-point/1 record carries three coordinates in m in a machine or device frame and a three-component \
unit direction pointing out of the material. The squared length may differ from 1 by at most 16 binary64 epsilons. \
The radius in m accompanies even a compensated point. Quality is optional and ranges from 0 to 1.\n\
- Each scan-point-batch/1 (tactile.scan_points) uses one tip and frame. Its inclusive sequence range, mask and columns share one row count. \
Valid rows carry x, y, z in m and unit directions i, j, k. Masked rows keep their timestamps.\n\
- Times are integer nanoseconds. Host time never decreases. Device time is optional and increases strictly.\n";

/// The TactileProbe@1 package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TactileProbePackage;

impl CapabilityPackage for TactileProbePackage {
    fn description() -> PackageDescription {
        PackageDescription {
            manifest: PackageManifest {
                name: PACKAGE_NAME.into(),
                version: PACKAGE_VERSION.into(),
                deprecated: false,
                tier3_usable: true,
            },
            defs: defs(),
            operations: TactileOperation::ALL.into_iter().map(TactileOperation::description).collect(),
            batch_schemas: vec![scan_schema()],
            semantics: SemanticsNote::new(SEMANTICS),
            profile: TACTILE_CORE.description(),
        }
    }
}
