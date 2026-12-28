//! Caller-unit ASCII `.xyz` 3-column coordinate cloud tests (`D-071` rule 4).

use crate::{changed, cloud, decode, failure, over_budget, M, MM};
use fid_io_reg::{Budget, IoError, LimitRequest, Principal};
use fid_io_vendor_dim::{decode_dimensional_with, xyz, DecodeOptions, DimError, DimFormat, LengthUnit};

const XYZ: &str = "10.5 -20.25 30.0\n\n  -1.25\t2.5\t3.75  \n0.0 0.0 -0.0\n";

#[test]
fn decodes_three_column_clouds_in_mm_in_and_m() {
    let c_mm = cloud(XYZ, "scan.xyz", MM);
    assert_eq!(c_mm.format, DimFormat::AsciiXyz);
    assert_eq!(c_mm.unit.unit(), LengthUnit::Mm);
    assert_eq!(c_mm.stations.len(), 1);
    let st = &c_mm.stations[0];
    assert_eq!(st.grid, None);
    assert_eq!(st.scanner, None);
    assert_eq!(st.missing_returns, 0);
    assert_eq!(
        st.transform_4x4,
        [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
    );
    assert_eq!(st.points.len(), 3);
    assert_eq!(st.points[0].xyz_m, [0.0105, -0.02025, 0.03]);
    assert_eq!(st.points[1].xyz_m, [-0.00125, 0.0025, 0.00375]);
    assert_eq!(st.points[2].xyz_m, [0.0, 0.0, 0.0]);
    assert_eq!((st.points[0].intensity, st.points[0].rgb, st.points[0].grid_index), (None, None, None));

    // UTF-8 BOM is accepted and produces the identical canonical digest.
    let bom = format!("\u{feff}{XYZ}");
    let c_bom = cloud(&bom, "scan.xyz", MM);
    assert_eq!(c_bom.canonical_digest(), c_mm.canonical_digest());

    // Inches and metres convert cleanly.
    let c_in = cloud("1.0 2.0 4.0\n", "scan.xyz", Some(LengthUnit::In));
    assert_eq!(c_in.stations[0].points[0].xyz_m, [0.0254, 0.0508, 0.1016]);
    let c_m = cloud("1.0 2.0 4.0\n", "scan.xyz", M);
    assert_eq!(c_m.stations[0].points[0].xyz_m, [1.0, 2.0, 4.0]);
    assert_ne!(c_in.canonical_digest(), c_m.canonical_digest());
}

#[test]
fn requires_caller_unit_and_refuses_surface_headers_comments_and_extra_columns() {
    assert_eq!(failure(XYZ, "scan.xyz", None), "unit_required");

    // Direct parse_xyz refuses Zygo/Wyko surface headers (with or without BOM).
    for surface in [
        "Zygo XYZ Data File - Format 1\n1 2 3\n",
        "\u{feff}Zygo XYZ Data File - Format 1\n1 2 3\n",
        "Zygo ASCII Data File - Format 1\n1 2 3\n",
        "Wyko ASCII Data File\n1 2 3\n",
        "\n  Zygo XYZ Data File\n1 2 3\n",
    ] {
        let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
        let err = xyz::parse_xyz(surface.as_bytes(), MM, &mut budget).unwrap_err();
        assert!(
            matches!(err, DimError::Io(IoError::Malformed { reason: "xyz_zygo_surface_format", .. })),
            "{surface:?} -> {err:?}"
        );
    }

    for (text, reason) in [
        ("", "truncated_file"),
        ("   \n\t\r\n", "truncated_file"),
        ("X Y Z\n1 2 3\n", "xyz_bad_coordinate"),
        ("# comment\n1 2 3\n", "xyz_bad_coordinate"),
        ("// header\n1 2 3\n", "xyz_bad_coordinate"),
        ("x,y,z\n1,2,3\n", "xyz_bad_coordinate"),
        ("1,25 2.0 3.0\n", "xyz_bad_coordinate"),
        ("NaN 2.0 3.0\n", "xyz_bad_coordinate"),
        ("Inf 2.0 3.0\n", "xyz_bad_coordinate"),
        ("-Inf 2.0 3.0\n", "xyz_bad_coordinate"),
        ("1e999 2.0 3.0\n", "xyz_bad_coordinate"),
        ("1.0 2.0\n", "xyz_too_few_columns"),
        ("1.0\n", "xyz_too_few_columns"),
        ("1.0 2.0 3.0\n4.0 5.0\n", "xyz_too_few_columns"),
        ("1.0 2.0 3.0 0.5\n", "xyz_undeclared_extra_columns"),
        ("1.0 2.0 3.0 0 0 1\n", "xyz_undeclared_extra_columns"),
        ("1.0 2.0 3.0 255 128 0\n", "xyz_undeclared_extra_columns"),
        ("1.0 2.0 3.0\n4.0 5.0 6.0 7.0\n", "xyz_undeclared_extra_columns"),
    ] {
        assert_eq!(failure(text, "scan.xyz", MM), reason, "{text:?}");
    }
}

#[test]
fn budget_enforcement_and_hostile_mutations() {
    // Blank-line DoS hits element budget cleanly.
    let blanks = format!("{}1 2 3\n", "\n".repeat(120));
    over_budget(&blanks, "scan.xyz", MM, 50);

    // Byte budget enforced upfront.
    let mut byte_budget = Budget::new(Principal::Agent, &LimitRequest::default().bytes(8)).unwrap();
    let err = decode_dimensional_with(
        XYZ.as_bytes(),
        Some("scan.xyz"),
        &DecodeOptions::with_unit(LengthUnit::Mm),
        &mut byte_budget,
    )
    .unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");

    // Allocation budget enforced before growing points vector.
    let mut alloc_budget = Budget::new(Principal::Agent, &LimitRequest::default().alloc(16)).unwrap();
    let err = xyz::parse_xyz(XYZ.as_bytes(), MM, &mut alloc_budget).unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");

    // Every single-byte mutation returns cleanly without panicking.
    changed(XYZ.as_bytes(), "scan.xyz", MM);
    for n in 0..XYZ.len() {
        let _ = decode(&XYZ.as_bytes()[..n], "scan.xyz", MM);
    }

    // Pinned D0 digest (verified deterministic across invocations and against independent oracle).
    let d1 = cloud(XYZ, "scan.xyz", MM).canonical_digest();
    let d2 = cloud(XYZ, "scan.xyz", MM).canonical_digest();
    assert_eq!(d1, d2);
    assert_eq!(d1.to_string(), "sha256:53b894fa1fffd0dbd182f512aad0b01e8600d54e6a941970880eb95112e00a8a");
    assert_ne!(d1, cloud("10.5 -20.25 30.0\n", "scan.xyz", MM).canonical_digest());
}
