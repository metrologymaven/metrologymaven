#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_io_reg::LimitRequest;
use fid_io_surface::wyko::parse_ascii;
use fid_io_surface::{DecodeOptions, RowOrder, SurfaceData, SurfaceError, SurfaceFormat};

fn read(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode_pitch(bytes, "a.asc")
}

/// 3 columns, 2 rows; one wave is half a metre. Y runs fastest.
const FILE: &str = "\
Wyko ASCII Data File Format 2,0,1
X Size,3
Y Size,2
Block Name,Type,Length,Value
Wavelength,7,4,500000000
Aspect,7,4,1.000000
Pixel_size,7,4,0.000494
Title,5,20,Sample
RAW_DATA,3,24
0,0,2
0,1,8.0
1,0,4
1,1,Bad
2,0,6
2,1,-1.2e1
";

#[test]
fn both_separators_give_the_map() {
    let m = map(read(FILE.as_bytes()).unwrap());
    assert_eq!(m.metadata["wyko.pixel_size"].as_display().to_string(), "0.000494");
    assert!(m.metadata["unverified.axes"].as_display().to_string().contains("transposed"));
    check_map(m, SurfaceFormat::WykoAscii, RowOrder::FileOrderUnverified);
    let tabs = FILE.replace(',', "\t").replace("RAW_DATA", "OPD").replace('\n', "\r\n");
    let more = format!("{tabs}Intensity\t3\t24\r\n0\t0\t14.3\r\n");
    for text in [tabs, more] {
        check_map(map(read(text.as_bytes()).unwrap()), SurfaceFormat::WykoAscii, RowOrder::FileOrderUnverified);
    }
    let err = decode(FILE.as_bytes(), "a.asc").unwrap_err();
    assert_eq!(err, SurfaceError::LateralPitchRequired(SurfaceFormat::WykoAscii));
}

#[test]
fn hostile_files_are_refused() {
    refuse_truncations(FILE.as_bytes(), FILE.len(), read);
    survive_mutations(FILE.as_bytes(), read);
    let swap = |from: &str, to: &str| {
        assert!(FILE.contains(from));
        reason(read(FILE.replace(from, to).as_bytes()))
    };
    assert_eq!(swap("2,0,1\n", "1,0,1\n"), "undocumented_layout");
    assert_eq!(swap("Format 2", "Firmat 2"), "wyko_unknown_title");
    assert_eq!(swap("RAW_DATA,3,24\n", "RAW_DATA,3,24\nMult,6,2,1000\n"), "wyko_integer_data_undocumented");
    assert_eq!(swap("Wavelength,7,4,500000000\n", ""), "wyko_missing_wavelength");
    assert_eq!(swap("500000000", "NaN"), "wyko_bad_wavelength");
    assert_eq!(swap("8.0", "NaN"), "wyko_bad_value");
    assert_eq!(swap("1,0,4\n", ""), "wyko_points_do_not_fill_the_grid");
    assert_eq!(swap("0,1,8.0", "0,0.5,8.0"), "wyko_points_do_not_fill_the_grid");
    assert_eq!(swap("0,1,8.0", "0,1"), "wyko_bad_triplet");
    assert_eq!(swap("2,1,-1.2e1\n", "2,1,-1.2e1\n3,0,1\n"), "wyko_surplus_points");
    assert_eq!(swap("X Size,3", "X Size,4000000000"), "invalid_grid_dimensions");
    assert_eq!(swap("X Size,3", "X Size,1000000"), "truncated_file");
    let options = DecodeOptions { lateral_pitch_m: Some(PITCH) };
    let mut few = small(LimitRequest::default().elements(5));
    assert_eq!(parse_ascii(FILE.as_bytes(), &options, &mut few).unwrap_err().code(), "limit_exceeded");
    let mut tight = small(LimitRequest::default().alloc(100));
    assert_eq!(parse_ascii(FILE.as_bytes(), &options, &mut tight).unwrap_err().code(), "limit_exceeded");
}

#[test]
fn a_mult_block_is_refused_wherever_it_stands() {
    let with = |before: &str, line: &str| {
        assert!(FILE.contains(before));
        reason(read(FILE.replacen(before, &format!("{line}\n{before}"), 1).as_bytes()))
    };
    for line in ["Mult,6,2,1000", "MULT,6,2,1000", "Mult 6 2 1000", " Mult\t6\t2\t1000"] {
        for before in ["X Size", "RAW_DATA", "0,0,2", "1,0,4"] {
            assert_eq!(with(before, line), "wyko_integer_data_undocumented", "{line} before {before}");
        }
    }
    let behind = format!("{FILE}Intensity,3,24\nMult,6,2,1000\n0,0,1\n");
    assert_eq!(reason(read(behind.as_bytes())), "wyko_integer_data_undocumented");
    let other = FILE.replace("Title,", "Multiplier,5,20,Sample\nTitle,");
    assert!(read(other.as_bytes()).is_ok());
}
