#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_vendor_dim::{
    calypso::parse_calypso_chr,
    decode_dimensional, detect_dim_format,
    leica::{parse_pts, parse_ptx},
    DimDocument, DimError, DimFormat, RecordStatus, UncertaintyClaim,
};

fn default_budget() -> Budget {
    Budget::new(Principal::Human, &LimitRequest::default()).unwrap()
}

#[test]
fn leica_pts_and_ptx_decode_and_digest_stability() {
    let pts = "3\n0.0 0.0 0.0 0.5 255 128 0\n0.1 0.2 0.3 0.8 10 20 30\n-0.5 0.0 1.25\n";
    let mut b = default_budget();
    let cloud = parse_pts(pts.as_bytes(), &mut b).unwrap();
    assert_eq!(cloud.format, DimFormat::LeicaPts);
    assert_eq!(cloud.stations.len(), 1);
    assert_eq!(cloud.stations[0].points.len(), 3);
    assert_eq!(cloud.stations[0].points[0].rgb, Some([255, 128, 0]));
    let d1 = cloud.canonical_digest();
    let mut b2 = default_budget();
    assert_eq!(d1, parse_pts(pts.as_bytes(), &mut b2).unwrap().canonical_digest());

    let ptx = concat!(
        "2\n2\n",
        "0 0 0\n1 0 0\n0 1 0\n0 0 1\n",
        "1 0 0 0\n0 1 0 0\n0 0 1 0\n0.1 0.2 0.3 1\n",
        "0.0 0.0 0.0 0.5\n",
        "0.1 0.0 0.0 0.5\n",
        "0.0 0.1 0.0 0.5\n",
        "0.1 0.1 0.0 0.5\n"
    );
    let mut b3 = default_budget();
    let gridded = parse_ptx(ptx.as_bytes(), &mut b3).unwrap();
    assert_eq!(gridded.stations[0].grid, Some((2, 2)));
    assert_eq!(gridded.stations[0].points.len(), 4);
    assert!((gridded.stations[0].transform_4x4[3][0] - 0.1).abs() < 1e-15);
}

#[test]
fn zeiss_calypso_table_enforces_transcribed_uec0_and_si_scaling() {
    let chr = concat!(
        "id\ttype\tnominal\tactual\tuppertol\tlowertol\tunit\n",
        "Bore_A\tDiameter\t25.000\t25.012\t0.025\t-0.025\tmm\n",
        "Face_1\tFlatness\t0.000\t0.004\t0.010\t0.000\tmm\n"
    );
    let mut b = default_budget();
    let doc = decode_dimensional(chr.as_bytes(), Some("run_chr.txt"), &mut b).unwrap();
    let table = match doc {
        DimDocument::Transcribed(t) => t,
        DimDocument::Cloud(_) => panic!("expected transcribed table"),
    };
    assert_eq!(table.status, RecordStatus::Transcribed);
    assert_eq!(table.uncertainty_claim, UncertaintyClaim::Uec0);
    assert_eq!(table.characteristics.len(), 2);
    assert!((table.characteristics[0].actual - 0.025012).abs() < 1e-15);
    assert_eq!(table.canonical_digest(), table.canonical_digest());
}

#[test]
fn detect_and_plugin_routing_for_closed_binaries() {
    assert_eq!(detect_dim_format(b"#PIF 2.0\n", Some("scan.pif")).unwrap().format, DimFormat::PolyWorksPif);
    assert_eq!(detect_dim_format(b"FILNAM/'part'\n", Some("run.dmo")).unwrap().format, DimFormat::DmisOutput);
    let mut b = default_budget();
    let err = decode_dimensional(b"LSF\0binarypayload", Some("scan.fls"), &mut b).unwrap_err();
    assert_eq!(err, DimError::PluginRequired(DimFormat::FaroFlsBinary));
}

#[test]
fn hostile_inputs_fail_closed_without_panic() {
    let mut b = default_budget();
    assert_eq!(parse_pts(b"5\n0 0 0\n1 1 1\n", &mut b).unwrap_err().code(), "truncated_file");

    let mut b2 = default_budget();
    assert_eq!(parse_pts(b"1\nNaN 0 0\n", &mut b2).unwrap_err().code(), "malformed");

    let mut b3 = default_budget();
    assert_eq!(parse_calypso_chr(b"id\tactual\nB1\tInf\n", &mut b3).unwrap_err().code(), "malformed");

    let req = LimitRequest::default().elements(1);
    let mut tiny = Budget::new(Principal::Agent, &req).unwrap();
    assert_eq!(parse_pts(b"2\n0 0 0\n1 1 1\n", &mut tiny).unwrap_err().code(), "limit_exceeded");
}
