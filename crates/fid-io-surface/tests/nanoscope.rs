#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_io_reg::LimitRequest;
use fid_io_surface::nanoscope::parse_nanoscope;
use fid_io_surface::{DecodeOptions, RowOrder, SurfaceData, SurfaceError, SurfaceFormat};

fn read(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode_pitch(bytes, "a.spm")
}

/// Two images; the second is the height. One volt is 4 m, one count 1/8 V, so 2 counts are 1 m.
const HEADER: &str = r#"\*File list
\Version: 0x09400000
\*Ciao scan list
\@Sens. ZsensSens: V 4000000000 nm/V
\@Sens. DeflSens: V 10 nm/V
\Samps/line: 99
\*Ciao image list
\Data offset: 4000
\Data length: 12
\Bytes/pixel: 2
\Samps/line: 3
\Number of lines: 2
\@2:Image Data: S [Deflection] "Deflection Error"
\@2:Z scale: V [Sens. DeflSens] (0.125 V/LSB) 8192 V
\*Ciao image list
\Data offset: 4096
\Data length: 12
\Bytes/pixel: 2
\Samps/line: 3
\Number of lines: 2
\Aspect Ratio: 1:1
\Scan Size: 10 10 ~m
\@2:Image Data: S [ZSensor] "Height Sensor"
\@Z magnify: C [2:Z scale] 4.14356
\@2:Z scale: V [Sens. ZsensSens] (0.125 V/LSB) 8192 V
\@2:Z offset: V [Sens. ZsensSens] (0.125 V/LSB) 0 V
\*File list end
"#;

/// The rows as stored; the map keeps this order. The format has no void: 5 stands where the reference has one.
const COUNTS: [i32; 6] = [2, 4, 6, 8, 10, -12];

fn file(header: &str, wide: bool) -> Vec<u8> {
    let mut b = header.replace('\n', "\r\n").into_bytes();
    b.push(0x1A);
    b.resize(4096, 0x55);
    for v in COUNTS {
        if wide {
            b.extend(v.to_le_bytes());
        } else {
            b.extend((v as i16).to_le_bytes());
        }
    }
    b
}

fn check(bytes: &[u8]) {
    let mut m = map(read(bytes).unwrap());
    assert_eq!(m.heights_m[4].take(), Some(5.0));
    assert_eq!(m.metadata["nanoscope.scan_size"].as_display().to_string(), "10 10 ~m");
    assert_eq!(m.metadata["nanoscope.image"].as_display().to_string(), "Height Sensor");
    check_map(m, SurfaceFormat::NanoScope, RowOrder::FileOrderUnverified);
}

/// Changes the height image only, which is the last one.
fn change(from: &str, to: &str) -> String {
    let at = HEADER.rfind(from).unwrap();
    format!("{}{to}{}", &HEADER[..at], &HEADER[at + from.len()..])
}

#[test]
fn two_and_four_byte_images() {
    check(&file(HEADER, false));
    // 0.125 V per count is 2^29 V over the range of four bytes.
    let wide = change("Bytes/pixel: 2", "Bytes/pixel: 4").replace("Data length: 12", "Data length: 24");
    let at = wide.rfind("(0.125 V/LSB) 8192 V").unwrap();
    check(&file(&format!("{}(0.125 V/LSB) 536870912 V{}", &wide[..at], &wide[at + 20..]), true));
    let err = decode(&file(HEADER, false), "a.spm").unwrap_err();
    assert_eq!(err, SurfaceError::LateralPitchRequired(SurfaceFormat::NanoScope));
}

#[test]
fn hostile_files_are_refused() {
    let good = file(HEADER, false);
    refuse_truncations(&good, good.len(), read);
    survive_mutations(&good, read);
    let swap = |from: &str, to: &str| reason(read(&file(&change(from, to), false)));
    let scale = r"\@2:Z scale: V [Sens. ZsensSens] (0.125 V/LSB) 8192 V";
    let with = |line: &str| swap(scale, line);
    assert_eq!(with(r"\@2:Z scale: V [Sens. ZsensSens] (0.125 V/LSB) 8193 V"), "nanoscope_scales_disagree");
    assert_eq!(with(r"\@2:Z scale: V [Sens. Other] (0.125 V/LSB) 8192 V"), "nanoscope_missing_sensitivity");
    assert_eq!(with(r"\@2:Z scale: V [Sens. ZsensSens] 8192 V"), "nanoscope_missing_hard_scale");
    assert_eq!(with(r"\@2:Z scale: V (0.125 V/LSB) 8192 V"), "nanoscope_missing_soft_scale");
    assert_eq!(with(r"\@2:Z scale: V [Sens. ZsensSens] (0.125 V/LSB) 8192 mV"), "nanoscope_unexpected_unit");
    assert_eq!(with(r"\@2:Z scale: V [Sens. ZsensSens] (NaN V/LSB) 8192 V"), "nanoscope_bad_number");
    assert_eq!(with(""), "nanoscope_missing_image_field");
    assert_eq!(swap("4000000000 nm/V", "4 ~m/V"), "nanoscope_unexpected_unit");
    assert_eq!(swap("Height Sensor", "Phase"), "nanoscope_no_height_image");
    assert_eq!(swap("Data length: 12", "Data length: 24"), "nanoscope_data_length_mismatch");
    assert_eq!(swap("Data offset: 4096", "Data offset: 10"), "nanoscope_data_inside_header");
    assert_eq!(swap("Data offset: 4096", "Data offset: 4294967295"), "truncated_file");
    assert_eq!(swap("Bytes/pixel: 2", "Bytes/pixel: 3"), "nanoscope_bad_sample_size");
    assert_eq!(swap("Samps/line: 3", "Samps/line: 4294967295"), "invalid_grid_dimensions");
    let options = DecodeOptions { lateral_pitch_m: Some(PITCH) };
    let mut few = small(LimitRequest::default().elements(30));
    assert_eq!(parse_nanoscope(&good, &options, &mut few).unwrap_err().code(), "limit_exceeded");
    let mut tight = small(LimitRequest::default().alloc(1000));
    assert_eq!(parse_nanoscope(&good, &options, &mut tight).unwrap_err().code(), "limit_exceeded");
}

#[test]
fn the_doubts_are_in_the_map() {
    let m = map(read(&file(HEADER, false)).unwrap());
    let meta = |k: &str| m.metadata[k].as_display().to_string();
    assert!(meta("unverified.x_direction").contains("retrace"));
    assert!(meta("unverified.row_order").contains("bottom row"));
    assert!(meta("unverified.header_fields").contains("Number of lines"));
    assert!(meta("unverified.scale").contains("public posts"));
    assert!(meta("unverified.z_offset").contains("not applied"));
    assert_eq!(meta("nanoscope.z_offset"), "V [Sens. ZsensSens] (0.125 V/LSB) 0 V");
    let without = change(r"\@2:Z offset", r"\@2:Z other");
    assert!(!map(read(&file(&without, false)).unwrap()).metadata.contains_key("unverified.z_offset"));
}

/// The message of 13 September 2022 says: "Bytes/pixel ... or use 2 if not present".
#[test]
fn absent_bytes_per_pixel_is_two_and_cannot_hide_another_size() {
    check(&file(&change("\\Bytes/pixel: 2\n", ""), false));
    // A file of four-byte samples without the field is caught twice.
    let wide = change("\\Bytes/pixel: 2\n", "").replace("Data length: 12", "Data length: 24");
    assert_eq!(reason(read(&file(&wide, true))), "nanoscope_data_length_mismatch");
    let at = wide.rfind("8192 V").unwrap();
    let scaled = format!("{}536870912 V{}", &wide[..at], &wide[at + 6..]);
    assert_eq!(reason(read(&file(&scaled, true))), "nanoscope_scales_disagree");
}
