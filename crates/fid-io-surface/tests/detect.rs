#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::{budget, decode, decode_pitch};
use fid_io_surface::{decode_surface_with, detect_surface_format, DecodeOptions, SurfaceError, SurfaceFormat as F};

#[test]
fn signatures_beat_extensions() {
    let cases: [(&[u8], &str, F); 16] = [
        (b"aISO-1.0\r\n", "x.dat", F::SdfAscii),
        (b"aBCR-1.0   ; first line", "x", F::SdfAscii),
        (b"bISO-1.0", "x.txt", F::SdfBinary),
        (b"fileformat = bcrstm\r\n", "x", F::Bcr),
        (b"fileformat=bcrf\n", "x.bcr", F::Bcrf),
        (b"f\0i\0l\0e\0f\0o\0r\0m\0a\0t\0=\0b\0c\0r\0f\0_\0u\0n\0i\0c\0o\0d\0e\0\n\0", "x", F::Bcrf),
        (b"DIGITAL SURF", "x", F::DigitalSurfSur),
        (b"DSCOMPRESSED", "x", F::DigitalSurfSur),
        (b"GWYP", "x", F::GwyddionGwy),
        (b"\x88\x1B\x03\x6F\0\x01", "x", F::ZygoDat),
        (b"Zygo ASCII Data File - Format 2", "x", F::ZygoAscii),
        (b"Zygo XYZ Data File - Format 1", "x", F::ZygoXyz),
        (b"Wyko ASCII Data File Format 2\t0\t1", "x.asc", F::WykoAscii),
        (b"\\*File list\r\n", "x.000", F::NanoScope),
        (b"ISO 5436 - 2000\0", "x", F::Smd),
        (b"VK4_", "x", F::KeyenceVk),
    ];
    for (bytes, name, format) in cases {
        let got = detect_surface_format(bytes, Some(name)).unwrap();
        assert_eq!((got.format, got.by_magic), (format, true), "{name}");
    }
    // A ZIP or HDF5 file needs its extension.
    assert_eq!(detect_surface_format(b"PK\x03\x04", Some("a.x3p")).unwrap().format, F::X3p);
    assert_eq!(detect_surface_format(b"PK\x03\x04", Some("a.PLUX")).unwrap().format, F::SensofarPlu);
    assert_eq!(detect_surface_format(b"PK\x03\x04", Some("a.docx")), None);
    assert_eq!(detect_surface_format(b"\x89HDF\r\n\x1A\n", None), None);
    let by_name = detect_surface_format(b"", Some("a.prf")).unwrap();
    assert_eq!((by_name.format, by_name.by_magic), (F::TaylorHobsonPrf, false));
}

#[test]
fn formats_without_a_document_are_refused_with_a_reason() {
    for name in ["a.sur", "a.opd", "a.datx", "a.al3d", "a.plu", "a.plux", "a.vk4", "a.vk6", "a.prf", "a.s3d", "a.lext"]
    {
        match decode(b"some bytes", name).unwrap_err() {
            SurfaceError::UndocumentedLayout { reason, .. } => assert!(!reason.is_empty()),
            other => panic!("{name}: {other:?}"),
        }
    }
    assert_eq!(decode(b"x", "a.nms").unwrap_err(), SurfaceError::PluginRequired(F::OpticalVendorOther));
    assert_eq!(decode(b"x", "a.unknown").unwrap_err().code(), "format_unknown");
}

#[test]
fn a_pitch_is_refused_for_a_format_that_has_its_own() {
    let err = decode_pitch(b"aISO-1.0\r\n", "a.sdf").unwrap_err();
    assert_eq!(err, SurfaceError::LateralPitchConflict(F::SdfAscii));
    let options = DecodeOptions::default();
    assert!(decode_surface_with(b"", None, &options, &mut budget()).is_err());
}
