//! HAL.IDL.CNC.TACT acceptance tests. All data are synthetic.
//! make_fixtures.py checks the wire directions independently as exact rationals.

use fid_hal_idl::caps::tactile::{
    select_tip, ProbePoint, ScanPointBatch, TactileError, TactileProbePackage, TipInfo, BATCH_SCHEMA_ID, TACTILE_CORE,
};
use fid_hal_idl::{
    validate_package, CapabilityPackage, DeviceText, EncodedArray, EncodingDescriptor, ErrorCode, FrameKind,
    NumericType, PackageDescription, Quantity, SiUnit, UntrustedText, ValidityMask,
};
use fid_types::SideEffect;

const POINT: &[u8] = include_bytes!("../../../fixtures/hal/idl/cnc/tact/point_ok.json");
const BAD_DIRECTION: &[u8] = include_bytes!("../../../fixtures/hal/idl/cnc/tact/point_direction.json");
const BAD_RADIUS: &[u8] = include_bytes!("../../../fixtures/hal/idl/cnc/tact/point_radius.json");
type Test = Result<(), Box<dyn std::error::Error>>;

#[test]
fn ac1_canonical_point_and_optional_fields() -> Test {
    let mut p = ProbePoint::from_json(POINT)?;
    assert_eq!(p.to_json()?, POINT);
    assert_eq!(p.position[1].value(), -0.015);
    assert_eq!(p.direction.components(), [0.6, 0.8, 0.0]);
    assert_eq!(p.t_host, 9_007_199_254_740_993);
    assert_eq!(p.t_dev, Some(510));
    assert_eq!(p.quality, Some(0.875));
    assert!(!p.compensated);
    p.frame.kind = FrameKind::Device;
    p.compensated = true;
    p.quality = None;
    p.t_dev = None;
    assert_eq!(ProbePoint::from_json(&p.to_json()?)?, p);
    Ok(())
}

#[test]
fn ac2_ac3_direction_and_radius_errors() {
    for (record, code) in [(BAD_DIRECTION, "direction_not_unit"), (BAD_RADIUS, "tip_radius_invalid")] {
        assert_eq!(ProbePoint::from_json(record).err().map(TactileError::code), Some(code));
    }
}

#[test]
fn point_checks_frame_units_quality_and_tip() -> Test {
    let mut p = ProbePoint::from_json(POINT)?;
    for q in [0.0, 1.0] {
        p.quality = Some(q);
        assert_eq!(ProbePoint::from_json(&p.to_json()?)?, p);
    }
    for q in [f64::NAN, -0.01, 1.1] {
        p.quality = Some(q);
        assert_eq!(p.to_json(), Err(TactileError::QualityInvalid));
    }
    p.quality = None;
    p.frame.kind = FrameKind::Part;
    assert_eq!(p.validate(), Err(TactileError::FrameInvalid));
    p.frame.kind = FrameKind::Device;
    p.compensated = true;
    let angle = Quantity::new(0.25, SiUnit::Radian)?;
    assert_eq!(ProbePoint { tip_radius: angle, ..p.clone() }.validate(), Err(TactileError::TipRadiusInvalid));
    assert_eq!(
        ProbePoint { tip_id: UntrustedText::default(), ..p.clone() }.validate(),
        Err(TactileError::TipIdInvalid)
    );
    p.position[0] = angle;
    assert_eq!(p.validate(), Err(TactileError::PointInvalid));
    Ok(())
}

#[test]
fn canonical_input_is_closed_and_bounded() -> Test {
    let source = std::str::from_utf8(POINT)?;
    for invalid in [
        source.replacen('{', r#"{"origin":"device","#, 1),
        source.replacen('{', r#"{"compensated":false,"#, 1),
        source.replace("510", "0510"),
        source.replace("false", "null"),
        format!(" {source}"),
        " ".repeat(4097),
    ] {
        assert!(ProbePoint::from_json(invalid.as_bytes()).is_err());
    }
    // Even a compensated point must carry a tip radius.
    let mut v = fid_canon::parse(POINT)?;
    if let fid_canon::CValue::Obj(fields) = &mut v {
        fields.insert("compensated".into(), fid_canon::CValue::Bool(true));
        fields.remove("tip_radius");
    }
    assert_eq!(ProbePoint::from_json(&fid_canon::to_canonical_bytes(&v)?), Err(TactileError::TipRadiusInvalid));
    Ok(())
}

fn scan(n: usize) -> Result<ScanPointBatch, Box<dyn std::error::Error>> {
    let p = ProbePoint::from_json(POINT)?;
    let col = |v: f64, unit| {
        EncodingDescriptor::new(NumericType::F64, 1.0, 0.0, unit)
            .map(|descriptor| EncodedArray { descriptor, bytes: v.to_le_bytes().repeat(n) })
    };
    Ok(ScanPointBatch {
        seq_from: 11,
        seq_to: 10 + n as u64,
        tip_id: p.tip_id,
        frame: p.frame,
        x: col(0.01, SiUnit::Metre)?,
        y: col(0.005, SiUnit::Metre)?,
        z: col(0.004, SiUnit::Metre)?,
        i: col(0.0, SiUnit::One)?,
        j: col(0.0, SiUnit::One)?,
        k: col(1.0, SiUnit::One)?,
        valid: ValidityMask::all_valid(n as u64),
        t_host: vec![1100; n],
        t_dev: Some((0..n as i64).collect()),
    })
}

#[test]
fn ac4_scan_requires_exact_lengths() -> Test {
    let mut batch = scan(500)?;
    batch.validate()?;
    batch.z.bytes.truncate(499 * 8);
    assert_eq!(batch.x.len(), 500);
    assert_eq!(batch.z.len(), 499);
    assert_eq!(batch.validate().err().map(TactileError::code), Some("array_length_mismatch"));
    let b = scan(2)?;
    let mut partial = b.clone();
    partial.j.bytes.push(0);
    for bad in [
        partial,
        ScanPointBatch { seq_from: 13, ..b.clone() },
        ScanPointBatch { seq_from: 0, seq_to: u64::MAX, ..b.clone() },
        ScanPointBatch { t_dev: Some(vec![1]), ..b.clone() },
        ScanPointBatch { valid: ValidityMask::all_valid(3), ..b },
    ] {
        assert_eq!(bad.validate(), Err(TactileError::ArrayLengthMismatch));
    }
    Ok(())
}

#[test]
fn timestamps_encoding_and_mask_apply_per_point() -> Test {
    let mut b = scan(2)?;
    b.t_dev = Some(vec![1, 1]);
    assert_eq!(b.validate(), Err(TactileError::TimestampsNotMonotonic));
    b.t_dev = None;
    b.t_host = vec![10, 9];
    assert_eq!(b.validate(), Err(TactileError::TimestampsNotMonotonic));
    b.t_host = vec![9, 10];
    b.i = b.x.clone();
    assert_eq!(b.validate(), Err(TactileError::EncodingInvalid));
    b.i = EncodedArray {
        descriptor: EncodingDescriptor::new(NumericType::I16, 1e-6, 0.0, SiUnit::One)?,
        bytes: vec![0, 0, 1, 0],
    };
    assert_eq!(b.validate(), Err(TactileError::DirectionNotUnit));
    b.z.bytes[8..].copy_from_slice(&f64::NAN.to_le_bytes());
    assert_eq!(b.validate(), Err(TactileError::SampleNotFinite));
    b.valid.set(1, false);
    b.validate()?;
    Ok(())
}

#[test]
fn selection_requires_unique_tip_and_complete_reference() -> Test {
    let p = ProbePoint::from_json(POINT)?;
    let id = p.tip_id;
    let mut tip =
        TipInfo { tip_id: id.clone(), radius: p.tip_radius, qualification_ref: Some(DeviceText::new("synthetic-q")) };
    assert_eq!(select_tip(std::slice::from_ref(&tip), &id), Ok(&tip));
    assert_eq!(select_tip(&[tip.clone(), tip.clone()], &id), Err(ErrorCode::ConfigInvalid));
    assert_eq!(select_tip(&[], &id), Err(ErrorCode::OutOfRange));
    for q in [None, Some(DeviceText::new("  ")), Some(DeviceText::new(&"q".repeat(4097)))] {
        tip.qualification_ref = q;
        assert_eq!(select_tip(std::slice::from_ref(&tip), &id), Err(ErrorCode::NotQualified));
    }
    Ok(())
}

#[test]
fn ac5_package_export_and_classes() -> Test {
    let digest = validate_package::<TactileProbePackage>()?;
    let package = TactileProbePackage::description();
    let exported = PackageDescription::from_json(&package.canonical_json()?)?;
    assert_eq!(exported.digest()?, digest);
    assert_eq!(exported.manifest.name, "TactileProbe");
    assert!(exported.defs.contains_key("ProbePoint"));
    assert_eq!(
        exported.operations.iter().map(|o| (o.name.as_str(), o.class)).collect::<Vec<_>>(),
        [("get_tip", SideEffect::R0), ("list_tips", SideEffect::R0), ("select_tip", SideEffect::D1)]
    );
    assert!(exported.operations[2].errors.contains(&ErrorCode::NotQualified));
    let [scan] = exported.batch_schemas.as_slice() else { return Err("expected one scan schema".into()) };
    assert_eq!(scan.id, BATCH_SCHEMA_ID);
    assert!(scan.validity_mask && scan.seq_range);
    assert_eq!(
        scan.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["x", "y", "z", "i", "j", "k", "t_host", "t_dev"]
    );
    Ok(())
}

#[test]
fn ac6_stable_profile() {
    let profile = TactileProbePackage::description().profile;
    assert_eq!(profile.id, "TactileProbe-core@1");
    assert_eq!(profile, TACTILE_CORE.description());
    assert_eq!(
        profile.items.iter().map(|it| it.id.as_str()).collect::<Vec<_>>(),
        ["TP-01", "TP-02", "TP-03", "TP-04", "TP-05"]
    );
}
