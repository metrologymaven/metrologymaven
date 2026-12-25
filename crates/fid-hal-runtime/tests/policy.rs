//! HAL.ACQ.POLICY AC-1 through AC-6, plus UTC cutoffs and malformed inputs.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_hal_idl::caps::{gauge, tactile};
use fid_hal_idl::stamp::{AlgorithmSource, BatchRef, CalibrationStatus, MAX_METHOD_CHARS};
use fid_hal_idl::{
    CalDate, CalibrationState, DeviceText, ExternalClaim, GaugePackage, Quantity, SiUnit, TactileProbePackage,
    UntrustedText,
};
use fid_hal_runtime::policy::{
    check_calibration, classify, CalItem, CalPolicy, CalReason, CalVerdict, CapabilitySchema, Classification,
    PolicyMode, ReportedQuantity,
};
use fid_types::Digest;
use fid_uuid::Uuid;

const NOW: i64 = 1_801_440_000_000_000_000; // 2027-02-01T00:00:00Z
const NEXT: i64 = 1_798_848_000_000_000_000; // 2027-01-02T00:00:00Z

fn fixture(name: &str) -> Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/hal/acq/policy/");
    std::fs::read(format!("{path}{name}.json")).unwrap()
}

fn state(name: &str) -> CalibrationState {
    CalibrationState::from_json(&fixture(name)).unwrap()
}

fn block(item: CalItem) -> CalPolicy {
    CalPolicy { per_item: [(item, PolicyMode::Block)].into() }
}

fn evaluate(s: &CalibrationState, p: &CalPolicy) -> CalVerdict {
    let decision = check_calibration(s, p, NOW);
    let again = check_calibration(s, p, NOW);
    assert_eq!(to_canonical_bytes(&decision.to_value()).unwrap(), to_canonical_bytes(&again.to_value()).unwrap());
    decision
}

#[test]
fn expired_and_unknown_on_start() {
    let expired = state("cal_expired");
    let flag = evaluate(&expired, &CalPolicy::default());
    assert_eq!(flag, CalVerdict::Flag(CalReason::Expired));
    assert_eq!(flag.start_status(), Ok(CalibrationStatus::Expired));

    let strict = block(CalItem::Calibration);
    let denied = evaluate(&expired, &strict);
    assert_eq!(denied, CalVerdict::Block(CalReason::Expired));
    assert_eq!(denied.start_status().unwrap_err().code(), "CALIBRATION_EXPIRED");

    let mut missing = state("cal_none");
    for p in [CalPolicy::default(), strict] {
        let unknown = evaluate(&missing, &p);
        assert_eq!(unknown, CalVerdict::Flag(CalReason::Unknown));
        assert_eq!(unknown.start_status(), Ok(CalibrationStatus::Unknown));
        assert_eq!(CalReason::Unknown.code(), "CALIBRATION_UNKNOWN");
    }
    missing.valid_until = expired.valid_until;
    assert_eq!(evaluate(&missing, &CalPolicy::default()), CalVerdict::Flag(CalReason::Unknown));
}

#[test]
fn qualification_policy_and_strictest_verdict_win() {
    let mut s = state("cal_expired");
    s.qualification_ref = Some(DeviceText::new("tip-7"));
    let qual = block(CalItem::Qualification);
    assert_eq!(evaluate(&s, &qual).start_status().unwrap_err().code(), "NOT_QUALIFIED");
    assert_eq!(evaluate(&s, &block(CalItem::Calibration)), CalVerdict::Block(CalReason::Expired));
    s.dcc_digests.clear();
    assert_eq!(evaluate(&s, &block(CalItem::Calibration)), CalVerdict::Flag(CalReason::NotQualified));
    assert_eq!(evaluate(&s, &qual), CalVerdict::Block(CalReason::NotQualified));
    s.valid_until = None;
    assert_eq!(evaluate(&s, &qual), CalVerdict::Flag(CalReason::Unknown));
}

#[test]
fn inclusive_utc_days_cover_negative_time_leap_day_and_extremes() {
    let mut s = state("cal_expired");
    for (date, cutoff) in [
        ("2027-01-01", NEXT),
        ("1969-12-31", 0),
        ("2000-02-29", 951_868_800_000_000_000),
        ("1900-02-28", -2_203_891_200_000_000_000),
    ] {
        s.valid_until = CalDate::parse(date);
        let p = CalPolicy::default();
        assert_eq!(check_calibration(&s, &p, cutoff - 1).start_status(), Ok(CalibrationStatus::Valid), "{date}");
        assert_eq!(check_calibration(&s, &p, cutoff), CalVerdict::Flag(CalReason::Expired), "{date}");
    }
    s.valid_until = CalDate::parse("9999-12-31");
    assert_eq!(check_calibration(&s, &CalPolicy::default(), i64::MAX), CalVerdict::Allow);
    s.valid_until = CalDate::parse("0001-01-01");
    assert_eq!(check_calibration(&s, &CalPolicy::default(), i64::MIN), CalVerdict::Flag(CalReason::Expired));
}

#[test]
fn malformed_state_blocks_even_if_constructed_directly() {
    let mut s = state("cal_expired");
    s.dcc_digests.extend_from_within(..);
    assert_eq!(evaluate(&s, &CalPolicy::default()).start_status().unwrap_err().code(), "policy_input_invalid");
    s.dcc_digests.clear();
    for invalid in ["", "  \t", &"x".repeat(16_384)] {
        s.qualification_ref = Some(DeviceText::new(invalid));
        assert_eq!(evaluate(&s, &CalPolicy::default()), CalVerdict::Block(CalReason::InvalidInput));
    }
}

fn field<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(fields) = v else { panic!("expected object") };
    fields.get(key).unwrap()
}

fn text<'a>(v: &'a CValue, key: &str) -> &'a str {
    let CValue::Str(s) = field(v, key) else { panic!("expected string") };
    s
}

fn reports(file: &str, cap: &CapabilitySchema) -> (BatchRef, Vec<Classification>) {
    let doc = parse(&fixture(file)).unwrap();
    let b = field(&doc, "batch");
    let batch = BatchRef {
        batch_id: Uuid::parse(text(b, "batch_id")).unwrap(),
        batch_digest: Digest::parse(text(b, "batch_digest")).unwrap(),
    };
    let CValue::Arr(rows) = field(&doc, "reports") else { panic!("expected array") };
    let output = rows
        .iter()
        .map(|row| {
            let q = ReportedQuantity::new(
                text(row, "field"),
                Quantity::from_value(field(row, "value").clone()).unwrap(),
                text(row, "method"),
                batch,
            )
            .unwrap();
            let result = classify(&q, cap);
            let bytes = to_canonical_bytes(&result.to_value()).unwrap();
            assert_eq!(bytes, to_canonical_bytes(&classify(&q, cap).to_value()).unwrap());
            if let Classification::ExternalClaim(c) = &result {
                assert_eq!(c.algorithm_source, AlgorithmSource::Device);
                assert_eq!(c.batch, batch);
                assert_eq!(c.canonical_bytes().unwrap(), bytes);
                assert_eq!(ExternalClaim::from_value(parse(&bytes).unwrap()).unwrap(), *c);
            }
            result
        })
        .collect();
    (batch, output)
}

fn gauge_schema() -> CapabilitySchema {
    CapabilitySchema::from_package::<GaugePackage>(gauge::BATCH_SCHEMA_ID, &["value"]).unwrap()
}

#[test]
fn gauge_value_is_measured_mean_is_a_claim() {
    let (source, rows) = reports("gauge_report", &gauge_schema());
    let [Classification::Observation { field, value, batch }, Classification::ExternalClaim(mean)] = rows.as_slice()
    else {
        panic!("unexpected gauge classification")
    };
    assert_eq!(field, "value");
    assert_eq!(value.value(), 0.0125);
    assert_eq!(value.unit(), SiUnit::Metre);
    assert_eq!(*batch, source);
    assert_eq!(mean.quantity, "mean");
    assert_eq!(mean.value.value().to_bits(), 0x3f8999999999999b);
}

#[test]
fn arm_fit_is_an_untrusted_claim_even_when_it_uses_the_same_unit_as_position() {
    let cap = CapabilitySchema::from_package::<TactileProbePackage>(
        tactile::BATCH_SCHEMA_ID,
        &["x", "y", "z", "i", "j", "k"],
    )
    .unwrap();
    let (_, rows) = reports("arm_circle", &cap);
    let [Classification::ExternalClaim(c)] = rows.as_slice() else { panic!("unexpected arm classification") };
    assert_eq!(c.quantity, "diameter");
    assert_eq!(c.method, UntrustedText::new("on-board fit\tcircle\u{202e}"));
    assert_eq!(c.method.as_display(), "on-board fit\\u{9}circle\\u{202e}");
}

#[test]
fn scalar_rotary_report_uses_the_wire_field_and_radian_unit() {
    use fid_hal_idl::{caps::rotary, AngleReport, RotaryPackage};

    let report = AngleReport::from_json(include_bytes!("../../../fixtures/hal/idl/cnc/rot/report_ok.json")).unwrap();
    let schema = CapabilitySchema::from_package::<RotaryPackage>(rotary::REPORT_TAG, &["angle"]).unwrap();
    let (batch, _) = reports("gauge_report", &gauge_schema());
    let q = |field, value| ReportedQuantity::new(field, value, "rotary head", batch).unwrap();
    assert!(
        matches!(classify(&q("angle", report.angle), &schema), Classification::Observation { value, .. } if value == report.angle)
    );
    let length = Quantity::new(report.angle.value(), SiUnit::Metre).unwrap();
    for derived in [q("mean", report.angle), q("angle", length)] {
        assert!(matches!(classify(&derived, &schema), Classification::ExternalClaim(_)));
    }
    assert!(CapabilitySchema::from_package::<RotaryPackage>(rotary::REPORT_TAG, &["mean"]).is_err());
    assert!(CapabilitySchema::from_package::<GaugePackage>(rotary::REPORT_TAG, &["angle"]).is_err());
    for tag in [tactile::SCAN_TAG, tactile::POINT_TAG] {
        assert!(CapabilitySchema::from_package::<TactileProbePackage>(tag, &["x", "y", "z"]).is_ok());
    }
}

#[test]
fn schema_and_report_boundaries_fail_closed() {
    for (schema, fields) in [
        ("missing", &["value"][..]),
        (gauge::BATCH_SCHEMA_ID, &["mean"]),
        (gauge::BATCH_SCHEMA_ID, &["value", "value"]),
    ] {
        let err = CapabilitySchema::from_package::<GaugePackage>(schema, fields).unwrap_err();
        assert_eq!(err.code(), "policy_input_invalid");
    }
    let cap = gauge_schema();
    let (batch, _) = reports("gauge_report", &cap);
    let angle = Quantity::new(0.1, SiUnit::Radian).unwrap();
    let q = ReportedQuantity::new("value", angle, "read", batch).unwrap();
    assert!(matches!(classify(&q, &cap), Classification::ExternalClaim(_)));
    let angles = CapabilitySchema::from_package::<GaugePackage>(gauge::ANGLE_BATCH_SCHEMA_ID, &["value"]).unwrap();
    assert!(matches!(classify(&q, &angles), Classification::Observation { .. }));
    for (name, method) in [("bad\nname", "read"), ("mean", ""), ("value", &"x".repeat(MAX_METHOD_CHARS + 1))] {
        let err = ReportedQuantity::new(name, angle, method, batch).unwrap_err();
        assert_eq!(err.code(), "policy_input_invalid");
    }
}
