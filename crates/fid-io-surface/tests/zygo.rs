#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_io_reg::LimitRequest;
use fid_io_surface::zygo::parse_dat;
use fid_io_surface::{DecodeOptions, RowOrder, SurfaceData, SurfaceError, SurfaceFormat, SurfaceMap};

const VOID: i32 = 2_147_483_640;
/// Zygos of the reference map for 4096 counts per fringe and a height of one metre per fringe.
const PHASE: [i32; 6] = [4096, 8192, 12288, 16384, VOID, -24576];

/// Writes `bytes` where the guide says "bytes `first`-..." (it counts from 1).
fn put(file: &mut [u8], first: usize, bytes: &[u8]) {
    file[first - 1..first - 1 + bytes.len()].copy_from_slice(bytes);
}

/// Magic, format and size of the header; intensity frames; phase matrix.
fn dat(magic: u32, format: u16, size: u32, phase_res: u16, phase: &[i32; 6]) -> Vec<u8> {
    let mut f = vec![0u8; size as usize];
    put(&mut f, 1, &magic.to_be_bytes());
    put(&mut f, 5, &format.to_be_bytes());
    put(&mut f, 7, &size.to_be_bytes());
    // Intensity: 2 x 1 pixels, 2 buckets.
    put(&mut f, 53, &2u16.to_be_bytes());
    put(&mut f, 55, &1u16.to_be_bytes());
    put(&mut f, 57, &2u16.to_be_bytes());
    put(&mut f, 61, &8u32.to_be_bytes());
    // Phase: 3 wide, 2 high.
    put(&mut f, 69, &3u16.to_be_bytes());
    put(&mut f, 71, &2u16.to_be_bytes());
    put(&mut f, 73, &24u32.to_be_bytes());
    // Scale 0.5, wavelength 1 m, obliquity 2.
    put(&mut f, 165, &0.5f32.to_be_bytes());
    put(&mut f, 169, &1.0f32.to_be_bytes());
    put(&mut f, 177, &2.0f32.to_be_bytes());
    put(&mut f, 219, &phase_res.to_be_bytes());
    f.extend([0xAB; 8]);
    f.extend(phase.iter().flat_map(|v| v.to_be_bytes()));
    f
}

fn format_2() -> Vec<u8> {
    dat(0x881B_0370, 2, 834, 0, &PHASE)
}

fn read(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode_pitch(bytes, "a.dat")
}

fn check(got: SurfaceMap, format: SurfaceFormat) {
    check_map(got, format, RowOrder::TopFirst);
}

#[test]
fn binary_files_of_all_three_header_formats() {
    // Where the header keeps the sign of the data is not documented, and the map says so.
    let sign = map(read(&format_2()).unwrap()).metadata["zygo.data_sign"].as_display().to_string();
    assert!(sign.starts_with("not read"), "{sign}");
    check_map_without_sign(map(read(&format_2()).unwrap()), SurfaceFormat::ZygoDat);
    let scaled = |by: i32| PHASE.map(|v| if v == VOID { i32::MAX } else { v * by });
    check_map_without_sign(map(read(&dat(0x881B_036F, 1, 834, 1, &scaled(8))).unwrap()), SurfaceFormat::ZygoDat);
    check_map_without_sign(map(read(&dat(0x881B_0371, 3, 4096, 2, &scaled(32))).unwrap()), SurfaceFormat::ZygoDat);
}

#[test]
fn the_pitch_of_a_binary_file_comes_from_the_caller() {
    let err = decode(&format_2(), "a.dat").unwrap_err();
    assert_eq!(err, SurfaceError::LateralPitchRequired(SurfaceFormat::ZygoDat));
    for pitch in [[0.0, 1.0], [1.0, f64::NAN], [-1.0, 1.0]] {
        let options = DecodeOptions { lateral_pitch_m: Some(pitch) };
        assert_eq!(parse_dat(&format_2(), &options, &mut budget()).unwrap_err(), SurfaceError::LateralPitchInvalid);
    }
    let mut moved = format_2();
    put(&mut moved, 65, &4u16.to_be_bytes());
    put(&mut moved, 67, &8u16.to_be_bytes());
    let m = map(read(&moved).unwrap());
    assert_eq!((m.x_offset_m, m.y_offset_m), (2.0, 2.0));
}

#[test]
fn a_second_data_set_is_named_and_other_surplus_refused() {
    let two = [format_2(), format_2()].concat();
    assert!(map(read(&two).unwrap()).metadata.contains_key("zygo.further_data_sets"));
    let junk = [format_2(), vec![0; 16]].concat();
    assert_eq!(reason(read(&junk)), "zygo_surplus_data");
}

#[test]
fn hostile_binary_files_are_refused() {
    let good = format_2();
    refuse_truncations(&good, good.len(), read);
    survive_mutations(&good, read);
    let with = |first: usize, bytes: &[u8]| {
        let mut f = good.clone();
        put(&mut f, first, bytes);
        reason(read(&f))
    };
    assert_eq!(with(5, &[0, 3]), "zygo_invalid_signature");
    assert_eq!(with(69, &[0xFF; 4]), "zygo_matrix_size_mismatch");
    assert_eq!(with(53, &[0xFF; 6]), "zygo_matrix_size_mismatch");
    assert_eq!(with(69, &[0; 8]), "zygo_no_phase_data");
    assert_eq!(with(169, &f32::NAN.to_be_bytes()), "zygo_bad_scale");
    assert_eq!(with(165, &0f32.to_be_bytes()), "zygo_bad_scale");
    assert_eq!(with(219, &[0, 3]), "zygo_bad_phase_res");
    assert_eq!(reason(read(&dat(0x881B_036F, 1, 834, 2, &PHASE))), "zygo_bad_phase_res");
    let options = DecodeOptions { lateral_pitch_m: Some(PITCH) };
    let mut few = small(LimitRequest::default().elements(5));
    assert_eq!(parse_dat(&good, &options, &mut few).unwrap_err().code(), "limit_exceeded");
    let mut tight = small(LimitRequest::default().alloc(90));
    assert_eq!(parse_dat(&good, &options, &mut tight).unwrap_err().code(), "limit_exceeded");
}

const HEAD: &str = "\
1 1 6 6 \"Thu May 23 15:36:21 EDT 1991 \"
0 0 2 1 2 1023
0 0 3 2
\"A comment   \"
\"  \"
\"4001896  \"
0 0.5 1.0 0 2 0 0.5 671819076
262 235 1 0 5555 0 \"Sm Aperture\"
0 0 1 1686 3 1 0.1 40 71 50
0 0 20 1 0 0 0 0 0
0 \"   \"
0 0
0
#
";

fn ascii() -> String {
    format!(
        "Zygo ASCII Data File - Format 1\n{HEAD}404 414 65535\n423\n#\n4096 8192 12288 16384\n2147483640 -24576\n#\n"
    )
}

fn xyz() -> String {
    let points = "0 0 1000000\n1 0 2e6\n2 0 3000000.0\n0 1 4000000\n1 1 No Data\n2 1 -6000000\n#\n";
    format!("Zygo XYZ Data File - Format 1\n{HEAD}{points}")
}

fn read_text(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode(bytes, "a.txt")
}

#[test]
fn text_files_give_the_same_map() {
    for (text, format) in [(ascii(), SurfaceFormat::ZygoAscii), (xyz(), SurfaceFormat::ZygoXyz)] {
        let mut m = map(read_text(text.as_bytes()).unwrap());
        assert_eq!((m.dx_m, m.dy_m), (0.5, 0.5));
        assert_eq!(m.metadata["part_number"].as_display().to_string(), "4001896");
        // `CameraRes` is one number for both directions; the reference map has two.
        m.dy_m = PITCH[1];
        check(m, format);
        // An unknown pitch must come from the caller, a known one must not.
        let unknown = text.replace("0 2 0 0.5 ", "0 2 0 0 ");
        assert_eq!(read_text(unknown.as_bytes()).unwrap_err(), SurfaceError::LateralPitchRequired(format));
        check(map(read(unknown.as_bytes()).unwrap()), format);
        assert_eq!(read(text.as_bytes()).unwrap_err(), SurfaceError::LateralPitchConflict(format));
        let inverted = text.replace("0 0 20 1 0 0 0 0 0", "0 0 20 1 0 0 0 1 0");
        let refused = read_text(inverted.as_bytes()).unwrap_err();
        assert!(matches!(refused, SurfaceError::UndocumentedLayout { format: f, .. } if f == format));
    }
    // The guide's own XYZ example names the sizes the other way round.
    let swapped = map(read_text(xyz().replace("\n0 0 3 2\n", "\n0 0 2 3\n").as_bytes()).unwrap());
    assert_eq!((swapped.nx, swapped.ny), (3, 2));
}

#[test]
fn hostile_text_files_are_refused() {
    for text in [ascii(), xyz()] {
        refuse_truncations(text.as_bytes(), text.len() - 1, read_text);
        survive_mutations(text.as_bytes(), read_text);
        let swap = |from: &str, to: &str| {
            assert!(text.contains(from));
            reason(read_text(text.replace(from, to).as_bytes()))
        };
        assert_eq!(swap("Format 1", "Format 9"), "zygo_unknown_title");
        assert_eq!(swap("\n0 0 3 2\n", "\n0 0 4294967295 2\n"), "invalid_grid_dimensions");
        assert_eq!(swap("\n0 0 3 2\n", "\n0 0 1000000 2\n"), "truncated_file");
        assert_eq!(swap("0 0.5 1.0 0 2", "0 0.5 inf 0 2"), "zygo_bad_scale");
        assert_eq!(swap("0 2 0 0.5 ", "0 2 0 -0.5 "), "zygo_bad_camera_resolution");
        assert_eq!(swap("0 0 20 1 ", "3 0 20 1 "), "zygo_bad_phase_res");
        assert_eq!(swap("\n0\n#\n", "\n0\n"), "zygo_missing_section_mark");
    }
    let a = |from: &str, to: &str| reason(read_text(ascii().replace(from, to).as_bytes()));
    assert_eq!(a("404 414", "404"), "zygo_wrong_number_of_intensities");
    assert_eq!(a("4096 8192", "4096 NaN"), "zygo_bad_phase");
    assert_eq!(a("4096 8192", "4096 4294967296"), "zygo_bad_phase");
    assert_eq!(a("-24576\n", "-24576 1\n"), "zygo_surplus_data");
    let x = |from: &str, to: &str| reason(read_text(xyz().replace(from, to).as_bytes()));
    assert_eq!(x("2e6", "NaN"), "zygo_bad_height");
    assert_eq!(x("1 1 No Data", "1 1 No"), "zygo_bad_height");
    assert_eq!(x("1 1 No Data\n", ""), "zygo_points_do_not_fill_the_grid");
    assert_eq!(x("1 1 No Data", "0 1 No Data"), "zygo_points_do_not_fill_the_grid");
    assert_eq!(x("-6000000\n", "-6000000\n3 1 1\n"), "zygo_surplus_data");
}
