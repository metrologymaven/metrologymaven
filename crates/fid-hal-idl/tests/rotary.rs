//! HAL.IDL.CNC.ROT acceptance tests. The invented EX-T1 table reports pi/2 radians.
//! Project-authored report fixture under CC-BY-4.0.

use fid_hal_idl::caps::rotary::{
    check_reports, AngleReport, AxisInfo, AxisKind, RotaryError, RotaryPackage, ITEM_ANGLE, ITEM_AXIS, ITEM_TIMESTAMPS,
    ROTARY_CORE,
};
use fid_hal_idl::{validate_and_digest_json, validate_package, CapabilityPackage, Quantity, SiUnit, UntrustedText};
use fid_types::SideEffect;
use std::f64::consts::{FRAC_PI_2, PI};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const REPORT: &str = include_str!("../../../fixtures/hal/idl/cnc/rot/report_ok.json");

#[test]
fn ac1_angle_report_round_trips_exactly() -> TestResult {
    let mut report = AngleReport::from_json(REPORT.as_bytes())?;
    assert_eq!(report.axis_id, UntrustedText::new("EX-T1"));
    assert_eq!(report.kind, AxisKind::Table);
    assert_eq!(report.angle, Quantity::new(FRAC_PI_2, SiUnit::Radian)?);
    assert_eq!((report.t_dev, report.t_host), (18_400_000_001, 1_764_000_000_000_000_000));
    assert!(report.indexed);
    assert_eq!(report.to_json()?, REPORT.as_bytes());
    report.indexed = false;
    report.t_dev = i64::MIN;
    report.t_host = i64::MAX;
    for kind in AxisKind::ALL {
        report.kind = kind;
        assert_eq!(AngleReport::from_json(&report.to_json()?)?, report);
    }
    Ok(())
}

#[test]
fn ac2_half_open_interval_is_checked_on_both_wire_paths() -> TestResult {
    let mut report = AngleReport::from_json(REPORT.as_bytes())?;
    for value in [4.0, -PI, PI.next_up()] {
        report.angle = Quantity::new(value, SiUnit::Radian)?;
        assert_eq!(report.to_json().map_err(|e| e.code()), Err("angle_not_normalised"));
        let bytes = REPORT.replace("3ff921fb54442d18", &format!("{:016x}", value.to_bits()));
        assert_eq!(AngleReport::from_json(bytes.as_bytes()), Err(RotaryError::AngleNotNormalised));
    }
    for value in [-0.0, (-PI).next_up(), PI] {
        report.angle = Quantity::new(value, SiUnit::Radian)?;
        let decoded = AngleReport::from_json(&report.to_json()?)?;
        assert_eq!(decoded.angle.value().to_bits(), value.to_bits());
    }
    report.angle = Quantity::new(1.0, SiUnit::Metre)?;
    assert_eq!(report.validate().map_err(|e| e.code()), Err("unit_unsupported"));
    Ok(())
}

#[test]
fn ac3_export_and_import_refuse_actuation() -> TestResult {
    let mut description = RotaryPackage::description();
    let wire = String::from_utf8(description.canonical_json()?)?;
    assert_eq!(validate_and_digest_json(wire.as_bytes())?, validate_package::<RotaryPackage>()?);
    let mut rotate = description.operations.first().ok_or("missing operations")?.clone();
    rotate.name = "rotate_to".into();
    for class in [SideEffect::M1, SideEffect::D1, SideEffect::R1] {
        rotate.class = class;
        description.operations.push(rotate.clone());
        let e = description.canonical_json().err().ok_or("non-R0 export accepted")?;
        assert_eq!(e.reason, "rotary_has_actuation");
        assert_eq!(e.pointer, "/operations/3/class");
        description.operations.pop();
        let modified = wire.replacen("\"R0\"", &format!("\"{}\"", class.as_str()), 1);
        let err = validate_and_digest_json(modified.as_bytes()).err().ok_or("non-R0 import accepted")?;
        assert_eq!(err.reason, "rotary_has_actuation");
    }
    Ok(())
}

#[test]
fn ac4_export_lists_only_the_three_read_operations_and_profile_items() {
    let package = RotaryPackage::description();
    assert_eq!(package.manifest.name, "Rotary");
    assert_eq!(package.manifest.version, "1.0.0");
    let ops: Vec<_> = package.operations.iter().map(|op| (op.name.as_str(), op.class)).collect();
    assert_eq!(
        ops,
        [("describe_axes", SideEffect::R0), ("get_angles", SideEffect::R0), ("subscribe_angles", SideEffect::R0)]
    );
    assert_eq!(package.profile, ROTARY_CORE.description());
    assert_eq!(package.profile.id, "Rotary-core@1");
    let items: Vec<_> = package.profile.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(items, ["RO-01", "RO-02", "RO-03"]);
}

#[test]
fn profile_tracks_clocks_and_identity_per_axis() -> TestResult {
    let table = AngleReport::from_json(REPORT.as_bytes())?;
    let head = AngleReport {
        axis_id: UntrustedText::new("EX-H"),
        kind: AxisKind::HeadA,
        t_dev: 1,
        t_host: 2,
        ..table.clone()
    };
    let range = [Quantity::new(-PI, SiUnit::Radian)?, Quantity::new(PI, SiUnit::Radian)?];
    let axes = [&table, &head].map(|r| AxisInfo { axis_id: r.axis_id.clone(), kind: r.kind, range });
    for axis in &axes {
        let wire = fid_canon::to_canonical_bytes(&axis.to_value())?;
        assert_eq!(AxisInfo::from_value(&fid_canon::parse(&wire)?)?, *axis);
    }
    let next = AngleReport { t_dev: table.t_dev + 1, ..table.clone() };
    let mut log = vec![table.clone(), head, next.clone()];
    check_reports(&axes, &log)?;
    for (bad, item, reason) in [
        (table.clone(), ITEM_TIMESTAMPS, "timestamps_not_monotonic"),
        (AngleReport { t_host: table.t_host - 1, ..next.clone() }, ITEM_TIMESTAMPS, "timestamps_not_monotonic"),
        (AngleReport { axis_id: UntrustedText::new("EX-X"), ..next.clone() }, ITEM_AXIS, "axis_unknown"),
        (AngleReport { kind: AxisKind::Other, ..next.clone() }, ITEM_AXIS, "axis_kind_mismatch"),
        (AngleReport { angle: Quantity::new(4.0, SiUnit::Radian)?, ..next }, ITEM_ANGLE, "angle_not_normalised"),
    ] {
        *log.last_mut().ok_or("missing last report")? = bad;
        let e = check_reports(&axes, &log).err().ok_or("invalid recording accepted")?;
        assert_eq!((e.item, e.reason, e.index), (item, reason, Some(2)));
    }
    let [table_axis, _] = axes;
    assert!(check_reports(&[table_axis.clone(), table_axis], &[table]).is_err());
    Ok(())
}

#[test]
fn malformed_or_noncanonical_reports_are_rejected() {
    for bad in [
        REPORT.replace("table", "head_c"),
        REPORT.replace("EX-T1", ""),
        REPORT.replace("EX-T1", &"x".repeat(257)),
        REPORT.replace("rad", "deg"),
        REPORT.replace("3ff921fb54442d18", "7ff0000000000000"),
        REPORT.replace("true", "1"),
        REPORT.replace("\"t_dev\":\"18400000001\",", ""),
        REPORT.replace(",\"t_host\":\"1764000000000000000\"", ""),
        REPORT.replace("18400000001", "018400000001"),
        REPORT.replace("18400000001", "9223372036854775808"),
        REPORT.replace("angle-report/1", "angle-report/2"),
        REPORT.replacen('{', "{\"origin\":\"device\",", 1),
        format!("{REPORT}\n"),
        " ".repeat(4097),
    ] {
        assert!(AngleReport::from_json(bad.as_bytes()).is_err());
    }
}
