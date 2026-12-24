#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_surface::{
    bcr::parse_bcr,
    decode_surface, detect_surface_format,
    sdf::{parse_sdf, write_sdf_binary_f64},
    SurfaceData, SurfaceError, SurfaceFormat,
};

fn default_budget() -> Budget {
    Budget::new(Principal::Human, &LimitRequest::default()).unwrap()
}

#[test]
fn sdf_ascii_roundtrip_and_preview_stats() {
    let input = concat!(
        "aISO-1.0\n",
        "ManufacID   MetroLab\n",
        "NumPoints   4\n",
        "NumProfiles 2\n",
        "Xscale      1.0e-6\n",
        "Yscale      2.0e-6\n",
        "Zscale      1.0e-6\n",
        "Compression 0\n",
        "*\n",
        "-1.0 1.0 -1.0 1.0\n",
        "-1.0 BAD  1.0 1.0\n",
        "*\n"
    );
    let mut budget = default_budget();
    let map = parse_sdf(input.as_bytes(), &mut budget).unwrap();
    assert_eq!(map.format, SurfaceFormat::SdfAscii);
    assert_eq!((map.nx, map.ny), (4, 2));
    assert_eq!(map.heights_m.len(), 8);
    assert_eq!(map.heights_m[5], None);
    let stats = map.preview_stats().unwrap();
    assert_eq!(stats.valid_count, 7);
    assert_eq!(stats.void_count, 1);
    assert!((stats.sz_preview_m - 2.0e-6).abs() < 1e-18);

    // Binary f64 round-trip preserves exact SI heights and void mask.
    let bin = write_sdf_binary_f64(&map).unwrap();
    let mut b2 = default_budget();
    let decoded = match decode_surface(&bin, Some("sample.sdf"), &mut b2).unwrap() {
        SurfaceData::Map(m) => m,
        SurfaceData::Profile(_) => panic!("expected areal map"),
    };
    assert_eq!(decoded.format, SurfaceFormat::SdfBinary);
    assert_eq!(decoded.heights_m, map.heights_m);
    assert_eq!(decoded.canonical_digest(), decoded.canonical_digest());
}

#[test]
fn bcr_and_bcrf_decode_and_digest_stability() {
    let mut buf = Vec::new();
    let header = "fileformat = bcrf\nheadersize = 256\nxpixels = 2\nypixels = 2\nxlength = 10.0\nylength = 10.0\nxyunit = um\nzunit = um\nintelmode = 1\n";
    buf.extend_from_slice(header.as_bytes());
    buf.resize(256, 0);
    for z in [0.0_f32, 1.0_f32, -1.0_f32, f32::NAN] {
        buf.extend_from_slice(&z.to_le_bytes());
    }
    let mut b = default_budget();
    let map = parse_bcr(&buf, &mut b).unwrap();
    assert_eq!(map.format, SurfaceFormat::Bcrf);
    assert!((map.dx_m - 5.0e-6).abs() < 1e-18);
    assert_eq!(map.heights_m[3], None);
    let d1 = map.canonical_digest();
    let mut b2 = default_budget();
    let map2 = parse_bcr(&buf, &mut b2).unwrap();
    assert_eq!(d1, map2.canonical_digest());
}

#[test]
fn detect_covers_magic_and_plugin_routing() {
    assert_eq!(
        detect_surface_format(b"DIGITAL SURF...", Some("part.sur")).unwrap().format,
        SurfaceFormat::DigitalSurfSur
    );
    assert_eq!(detect_surface_format(b"PK\x03\x04...", Some("part.x3p")).unwrap().format, SurfaceFormat::X3p);
    assert_eq!(
        detect_surface_format(b"AliconaImaging...", Some("part.al3d")).unwrap().format,
        SurfaceFormat::AliconaAl3d
    );
    let mut b = default_budget();
    let err = decode_surface(b"PK\x03\x04...", Some("part.x3p"), &mut b).unwrap_err();
    assert_eq!(err, SurfaceError::UnimplementedFormat(SurfaceFormat::X3p));
    let mut b2 = default_budget();
    let err2 = decode_surface(b"rawbytes", Some("scan.nms"), &mut b2).unwrap_err();
    assert_eq!(err2, SurfaceError::PluginRequired(SurfaceFormat::OpticalVendorOther));
}

#[test]
fn hostile_inputs_fail_closed_without_panic() {
    let mut b = default_budget();
    assert_eq!(
        parse_sdf(b"aISO-1.0\nNumPoints 10\nNumProfiles 10\nXscale 1\nYscale 1\n*\n1 2", &mut b).unwrap_err().code(),
        "truncated_file"
    );

    let mut b2 = default_budget();
    assert_eq!(
        parse_sdf(b"aISO-1.0\nNumPoints 2000000\nNumProfiles 2000000\nXscale 1\nYscale 1\n*\n", &mut b2)
            .unwrap_err()
            .code(),
        "malformed"
    );

    let mut b3 = default_budget();
    assert_eq!(
        parse_sdf(b"aISO-1.0\nNumPoints 1\nNumProfiles 1\nXscale 1\nYscale 1\n*\nNaN\n", &mut b3).unwrap_err().code(),
        "malformed"
    );

    let req = LimitRequest::default().elements(2);
    let mut tiny_budget = Budget::new(Principal::Agent, &req).unwrap();
    let valid_4 = b"aISO-1.0\nNumPoints 2\nNumProfiles 2\nXscale 1\nYscale 1\n*\n1 2 3 4\n";
    assert_eq!(parse_sdf(valid_4, &mut tiny_budget).unwrap_err().code(), "limit_exceeded");
}
