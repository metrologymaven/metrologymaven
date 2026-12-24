#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_io_reg::LimitRequest;
use fid_io_surface::sdf::{parse_sdf, write_sdf_binary_f64, SdfOrigin};
use fid_io_surface::{HeightSign, RowOrder, SurfaceData, SurfaceError, SurfaceFormat, SurfaceMap};

fn read(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode(bytes, "a.sdf")
}

/// ISO spelling of the names, `=` separators, comments.
fn iso_ascii() -> String {
    concat!(
        "aISO-1.0 ; version\r\n",
        "Manufac-ID = LAB\r\n",
        "Create Date = 010220261200\r\n",
        "Mod Date = 010220261200\r\n",
        "; a comment line\r\n",
        "Num Points = 3\r\n",
        "Num Profiles = 2\r\n",
        "X-scale = 0.5 ; metres\r\n",
        "Y-scale = 0.25\r\n",
        "Z-scale = 0.5\r\n",
        "Z-resolution = -1\r\n",
        "Compression = 0\r\n",
        "Data Type = 5\r\n",
        "Check Type = 0\r\n",
        "*\r\n",
        "2 4 6 ; first profile\r\n",
        "8 BAD -12\r\n",
        "*\r\n",
        "* ; End Of File\r\n"
    )
    .to_string()
}

fn binary(version: &[u8; 8], data_type: u8, z_scale: f64, samples: &[Vec<u8>]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(version);
    b.extend(b"LAB       ");
    b.extend(b"010220261200");
    b.extend(b"010220261200");
    b.extend(3u16.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    for v in [0.5f64, 0.25, z_scale, -1.0] {
        b.extend(v.to_le_bytes());
    }
    b.extend([0, data_type, 0]);
    assert_eq!(b.len(), 81);
    b.extend(samples.concat());
    b
}

fn int16() -> Vec<u8> {
    binary(b"bISO-1.0", 5, 0.5, &[2i16, 4, 6, 8, i16::MIN, -12].map(|v| v.to_le_bytes().to_vec()))
}

#[test]
fn ascii_and_every_binary_type_give_the_same_map() {
    check_map(map(read(iso_ascii().as_bytes()).unwrap()), SurfaceFormat::SdfAscii, RowOrder::TopFirst);
    let int32 = binary(b"bISO-1.0", 6, 0.5, &[2i32, 4, 6, 8, i32::MIN, -12].map(|v| v.to_le_bytes().to_vec()));
    let double = binary(b"bISO-1.0", 7, 0.5, &[2f64, 4.0, 6.0, 8.0, f64::NAN, -12.0].map(|v| v.to_le_bytes().to_vec()));
    for file in [int16(), int32, double] {
        check_map(map(read(&file).unwrap()), SurfaceFormat::SdfBinary, RowOrder::TopFirst);
    }
}

#[test]
fn same_map_and_metadata_same_digest_whatever_the_format() {
    let mut a = map(read(iso_ascii().as_bytes()).unwrap());
    let mut b = map(read(&int16()).unwrap());
    assert_eq!(a.metadata["manufacid"].as_display().to_string(), "LAB");
    for m in [&mut a, &mut b] {
        m.metadata.retain(|k, _| k != "version" && k != "zresolution");
    }
    assert_eq!(a.canonical_digest(), b.canonical_digest());
    a.metadata.clear();
    assert_ne!(a.canonical_digest(), b.canonical_digest());
}

#[test]
fn metropro_unsigned_long_void_is_not_a_height() {
    let text = concat!(
        "aBCR-1.0                      ; This is always the first line\n",
        "ManufacID = MP6.5.6\nCreateDate = 210819971517\nModDate = 020219981407\n",
        "NumPoints = 2\nNumProfiles = 2\nXscale = 0.5\nYscale = 0.5\nZscale = 0.25\nZresolution = 0.25\n",
        "Compression = 0               ; NONE\nDataType = 2                  ; UNSIGNED LONG\nCheckType = 0\n",
        "*\n4 8\n12 4294967295      ; last point is a bad data point\n*\n* ; End Of File\n"
    );
    let m = map(read(text.as_bytes()).unwrap());
    assert_eq!(m.heights_m, [Some(1.0), Some(2.0), Some(3.0), None]);
}

#[test]
fn one_profile_is_a_profile_and_may_have_no_y_scale() {
    let text = concat!(
        "aB46-1.0\r\nManufacID    Sine\r\nCreateDate   031019971457\r\nModDate      031019971457\r\n",
        "NumPoints    3\r\nNumProfiles  1\r\nXscale       0.5\r\nYscale       0\r\nZscale       0.5\r\n",
        "Zresolution  0\r\nCompression  0\r\nDataType     5 \r\nCheckType    0\r\n*\r\n\r\n0\r\n79\r\n-3\r\n*"
    );
    let p = profile(read(text.as_bytes()).unwrap());
    assert_eq!(p.dx_m, 0.5);
    assert_eq!(p.heights_m, [Some(0.0), Some(39.5), Some(-1.5)]);
    let two = text.replace("NumProfiles  1", "NumProfiles  3").replace("NumPoints    3", "NumPoints    1");
    assert_eq!(reason(read(two.as_bytes())), "sdf_bad_yscale");
}

const ORIGIN: SdfOrigin<'_> = SdfOrigin { manufacturer: "LAB", created: "290220241559", modified: "010220261200" };

#[test]
fn the_writer_writes_what_the_reader_reads() {
    let m = map(read(&int16()).unwrap());
    let file = write_sdf_binary_f64(&m, &ORIGIN).unwrap();
    // The documented layout, byte by byte.
    let heights = [1.0, 2.0, 3.0, 4.0, f64::NAN, -6.0].map(|v: f64| v.to_le_bytes().to_vec());
    let mut wanted = binary(b"bISO-1.0", 7, 1.0, &heights);
    wanted[18..30].copy_from_slice(b"290220241559");
    assert_eq!(file.bytes, wanted);
    let back = map(read(&file.bytes).unwrap());
    check_map(back, SurfaceFormat::SdfBinary, RowOrder::TopFirst);
    // The manufacturer and the last date are the same in the file; the rest is lost and named.
    assert_eq!(file.lost_metadata.iter().collect::<Vec<_>>(), ["createdate", "version"]);
}

#[test]
fn the_writer_refuses_what_the_format_cannot_say() {
    let good = map(read(&int16()).unwrap());
    let why = |change: &dyn Fn(&mut SurfaceMap)| {
        let mut m = good.clone();
        change(&mut m);
        reason(Err(write_sdf_binary_f64(&m, &ORIGIN).unwrap_err().into()))
    };
    assert_eq!(why(&|m| m.row_order = RowOrder::FileOrderUnverified), "sdf_needs_a_known_row_order");
    assert_eq!(why(&|m| m.sign = HeightSign::NotRead), "sdf_needs_a_known_sign");
    assert_eq!(why(&|m| m.x_offset_m = 1e-3), "sdf_cannot_hold_an_offset");
    assert_eq!(why(&|m| m.y_offset_m = -1e-3), "sdf_cannot_hold_an_offset");
    assert_eq!(why(&|m| (m.nx, m.ny) = (6, 1)), "sdf_one_row_is_a_profile");
    assert_eq!(why(&|m| m.dx_m = f64::NAN), "sdf_bad_pitch");
    assert_eq!(why(&|m| m.heights_m[0] = Some(f64::NAN)), "non_finite_height");
    assert_eq!(why(&|m| m.heights_m.truncate(5)), "sdf_height_count_mismatch");
    assert_eq!(why(&|m| m.nx = 65_536), "sdf_binary_dim_exceeds_u16");

    let origin = |o: SdfOrigin<'_>| reason(Err(write_sdf_binary_f64(&good, &o).unwrap_err().into()));
    for id in ["", "   ", "ELEVEN CHAR", "L\u{e4}b", "a\nb"] {
        assert_eq!(origin(SdfOrigin { manufacturer: id, ..ORIGIN }), "sdf_bad_manufacturer");
    }
    for date in ["", "            ", "290220231559", "310420260000", "010020260000", "010120262400", "010120260060"] {
        assert_eq!(origin(SdfOrigin { created: date, ..ORIGIN }), "sdf_bad_date", "{date}");
        assert_eq!(origin(SdfOrigin { modified: date, ..ORIGIN }), "sdf_bad_date", "{date}");
    }
}

#[test]
fn hostile_files_are_refused() {
    let text = iso_ascii();
    // Only the free-form trailer may be missing.
    let complete = text.find("-12\r\n*").unwrap() + 6;
    refuse_truncations(text.as_bytes(), complete, read);
    refuse_truncations(&int16(), int16().len(), read);
    survive_mutations(text.as_bytes(), read);
    survive_mutations(&int16(), read);

    let swap = |from: &str, to: &str| {
        assert!(text.contains(from));
        reason(read(text.replace(from, to).as_bytes()))
    };
    assert_eq!(swap("2 4 6", "2 4"), "sdf_missing_samples");
    assert_eq!(swap("2 4 6", "2 4 6 7"), "sdf_surplus_samples");
    assert_eq!(swap("2 4 6", "2 NaN 6"), "sdf_bad_sample");
    assert_eq!(swap("2 4 6", "2 40000 6"), "sdf_bad_sample");
    assert_eq!(swap("Z-scale = 0.5\r\n", ""), "sdf_missing_zscale");
    assert_eq!(swap("Data Type = 5\r\n", ""), "sdf_missing_datatype");
    assert_eq!(swap("Data Type = 5", "Data Type = 2"), "sdf_datatype_without_documented_void");
    assert_eq!(swap("Data Type = 5", "Data Type = 3"), "sdf_datatype_without_documented_void");
    assert_eq!(swap("Data Type = 5", "Data Type = 8"), "sdf_bad_datatype");
    assert_eq!(swap("Compression = 0", "Compression = 1"), "sdf_unsupported_compression");
    assert_eq!(swap("Check Type = 0", "Check Type = 1"), "sdf_unsupported_checksum");
    assert_eq!(swap("X-scale = 0.5", "X-scale = inf"), "sdf_bad_xscale");
    assert_eq!(swap("X-scale = 0.5", "X-scale = 0.5\r\nXscale = 1"), "duplicate_header_field");
    assert_eq!(swap("Num Points = 3", "Num Points = 2000000"), "invalid_grid_dimensions");
    assert_eq!(swap("Num Points = 3", "Num Points = 1000000"), "truncated_file");
    assert_eq!(reason(read(b"cISO-1.0rest")), "sdf_invalid_magic");

    let mut infinite = binary(b"bISO-1.0", 7, 1.0, &vec![1f64.to_le_bytes().to_vec(); 6]);
    infinite[81..89].copy_from_slice(&f64::INFINITY.to_le_bytes());
    assert_eq!(reason(read(&infinite)), "non_finite_height");
    let mut huge = int16();
    huge[42..46].fill(0xFF);
    assert_eq!(reason(read(&huge)), "truncated_file");

    let mut few = small(LimitRequest::default().elements(5));
    assert_eq!(parse_sdf(&int16(), &mut few).unwrap_err().code(), "limit_exceeded");
    let mut tight = small(LimitRequest::default().alloc(90));
    assert_eq!(parse_sdf(&int16(), &mut tight).unwrap_err().code(), "limit_exceeded");
}

#[test]
fn preview_stats_skip_voids() {
    let stats = map(read(&int16()).unwrap()).preview_stats().unwrap();
    assert_eq!((stats.valid_count, stats.void_count), (5, 1));
    assert_eq!(stats.sz_preview_m, 10.0);
}

fn meta(data: SurfaceData, key: &str) -> Option<String> {
    map(data).metadata.get(key).map(|v| v.as_display().to_string())
}

#[test]
fn a_trailer_is_named() {
    assert_eq!(meta(read(iso_ascii().as_bytes()).unwrap(), "sdf.trailer"), None);
    assert_eq!(meta(read(&int16()).unwrap(), "sdf.trailer"), None);
    let long = "* ; End Of File";
    for trailer in ["data_sign = 1\r\n*", "; inverted\r\n*", "\r\n  x"] {
        let text = iso_ascii().replace(long, trailer);
        assert_eq!(meta(read(text.as_bytes()).unwrap(), "sdf.trailer").as_deref(), Some("present, not read"));
        let bytes = [int16(), trailer.into()].concat();
        assert_eq!(meta(read(&bytes).unwrap(), "sdf.trailer").as_deref(), Some("present, not read"));
        check_map_without_sign(map(read(text.as_bytes()).unwrap()), SurfaceFormat::SdfAscii);
        check_map_without_sign(map(read(&bytes).unwrap()), SurfaceFormat::SdfBinary);
    }
    // Blanks, NUL and end marks are no trailer.
    let padded = [int16(), b"\0\0 \r\n*\r\n".to_vec()].concat();
    check_map(map(read(&padded).unwrap()), SurfaceFormat::SdfBinary, RowOrder::TopFirst);
    let one = iso_ascii().replace("Profiles = 2", "Profiles = 1").replace("8 BAD -12\r\n", "");
    assert_eq!(profile(read(one.as_bytes()).unwrap()).sign, HeightSign::Stated);
    let one = profile(read(one.replace(long, "x = 1").as_bytes()).unwrap());
    assert_eq!((one.sign, one.metadata.contains_key("sdf.trailer")), (HeightSign::NotRead, true));
    // Text on the line of the end mark is no comment.
    let text = iso_ascii().replace("-12\r\n*\r\n", "-12\r\n* data_sign = 1\r\n");
    assert_eq!(meta(read(text.as_bytes()).unwrap(), "sdf.trailer").as_deref(), Some("present, not read"));
}

#[test]
fn only_the_iso_versions_fix_the_first_row() {
    let order = |bytes: &[u8]| map(read(bytes).unwrap()).row_order;
    assert_eq!(order(iso_ascii().as_bytes()), RowOrder::TopFirst);
    assert_eq!(order(&int16()), RowOrder::TopFirst);
    for version in ["aBCR-1.0", "aB46-1.0"] {
        assert_eq!(order(iso_ascii().replace("aISO-1.0", version).as_bytes()), RowOrder::FileOrderUnverified);
    }
    let mut old = int16();
    old[..8].copy_from_slice(b"bBCR-1.0");
    assert_eq!(order(&old), RowOrder::FileOrderUnverified);
}
