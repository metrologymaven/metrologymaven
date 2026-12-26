#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_io_reg::LimitRequest;
use fid_io_surface::smd::parse_smd;
use fid_io_surface::{SurfaceData, SurfaceError, SurfaceFormat};

fn read(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode(bytes, "a.smd")
}

/// A file after the PTB description. `body` holds records 1 to 3; the checksum is added here.
fn file(axes: &str, values: &[&str]) -> Vec<u8> {
    let body = format!(
        "ISO 5436 - 2000\0RN505\0\r\nPRF\0 0 PTB_2d_k\0\r\n{axes}\x03\r\n\
         DATE 21 November 2000\0\r\nCREATED_BY PTB\0\r\nCOMMENT /* This is a comment */\0\r\n\x03\r\n\
         {}\r\n\x03\r\n",
        values.join("\r\n")
    );
    close(body)
}

fn close(mut body: String) -> Vec<u8> {
    let sum = body.bytes().map(u64::from).sum::<u64>() % 65535;
    body.push_str(&format!("{sum}\r\n\x03\r\n\x1A"));
    body.into_bytes()
}

const ABSOLUTE: &str = "CX\0 A 4 mm\0 1.0e0 D\r\nCZ\0 A 4 um\0 0.5 D\r\n";
const INCREMENTAL: &str = "CX\0 I 4 mm\0 1.0e0 D 500\r\nCZ\0 A 4 um\0 0.5 D\r\n";
const X: [&str; 4] = ["1000", "1500", "2000", "2500.0"];
const Z: [&str; 4] = ["2000000", "4000000", "-3.0e6", "8000000"];

fn interleaved() -> Vec<u8> {
    let values: Vec<&str> = X.iter().zip(&Z).flat_map(|(x, z)| [*x, *z]).collect();
    file(ABSOLUTE, &values)
}

#[test]
fn all_three_orders_give_the_same_profile() {
    let a = profile(read(&interleaved()).unwrap());
    let b = profile(read(&file(ABSOLUTE, &[X, Z].concat())).unwrap());
    let mut c = profile(read(&file(INCREMENTAL, &Z)).unwrap());
    assert_eq!(a.format, SurfaceFormat::Smd);
    assert_eq!((a.dx_m, a.x_offset_m), (0.5, 1.0));
    assert_eq!(a.heights_m, [1.0, 2.0, -1.5, 4.0].map(Some));
    assert_eq!(a.metadata["name"].as_display().to_string(), "RN505");
    assert_eq!(a.metadata["date"].as_display().to_string(), "21 November 2000");
    assert_eq!(a, b);
    assert_eq!(c.x_offset_m, 0.0);
    c.x_offset_m = 1.0;
    assert_eq!(a.canonical_digest(), c.canonical_digest());
    c.metadata.clear();
    assert_ne!(a.canonical_digest(), c.canonical_digest());
    // Computed outside this crate from the documented byte layout of the digest input.
    c.x_offset_m = 0.0;
    assert_eq!(
        c.canonical_digest().to_string(),
        "sha256:c42ece5aef3ffe388e9b0272ab245cefab9262fd1f96c840060d4c18b7a37f62"
    );
}

#[test]
fn an_x_axis_that_is_not_even_or_not_clear_is_refused() {
    let jitter = ["1000", "1", "1501", "2", "2000", "3", "2500", "9"];
    assert_eq!(reason(read(&file(ABSOLUTE, &jitter))), "smd_uneven_spacing");
    // 0 2 4 6 as X with 1 3 5 7 as Z, or 0 1 2 3 as X with 4 5 6 7 as Z.
    let both = ["0", "1", "2", "3", "4", "5", "6", "7"];
    assert_eq!(reason(read(&file(ABSOLUTE, &both))), "smd_ambiguous_value_order");
}

#[test]
fn hostile_files_are_refused() {
    let good = interleaved();
    refuse_truncations(&good, good.len(), read);
    survive_mutations(&good, read);
    let mut wrong = good.clone();
    let at = wrong.windows(4).position(|w| w == b"4000").unwrap();
    wrong[at] = b'5';
    assert_eq!(reason(read(&wrong)), "smd_checksum_mismatch");

    let axes = |from: &str, to: &str| {
        assert!(INCREMENTAL.contains(from));
        reason(read(&file(&INCREMENTAL.replace(from, to), &Z)))
    };
    assert_eq!(axes(" um", " inch"), "smd_unknown_unit");
    assert_eq!(axes("CZ\0 A", "PA\0 A"), "smd_polar_data");
    assert_eq!(axes("CZ\0 A", "CZ\0 R"), "smd_relative_axis");
    assert_eq!(axes("mm\0 1.0e0", "mm\0 2.0"), "smd_scaled_increment");
    assert_eq!(axes(" D 500", " D 0"), "smd_bad_increment");
    assert_eq!(axes(" D 500", " D"), "smd_short_axis_line");
    assert_eq!(axes("um\0 0.5", "um\0 NaN"), "smd_bad_scale");
    assert_eq!(axes("CZ\0 A 4", "CZ\0 A 5"), "smd_axis_lengths_differ");
    assert_eq!(reason(read(&file(&INCREMENTAL.replace(" 4 ", " 1000000 "), &Z))), "truncated_file");
    assert_eq!(reason(read(&file(&INCREMENTAL.replace(" 4 ", " 4294967295 "), &Z))), "invalid_grid_dimensions");
    assert_eq!(reason(read(&file(INCREMENTAL, &["1", "2", "inf", "4"]))), "smd_bad_value");
    assert_eq!(reason(read(&file(INCREMENTAL, &["1", "2", "3", "4", "5"]))), "smd_surplus_values");
    assert_eq!(reason(read(&close("ISO 5436 - 2000\0A\0\r\nSUR\0 0 X\0\r\n".into()))), "smd_areal_layout_undocumented");
    assert_eq!(reason(read(&close("ISO 5436 - 1999\0A\0\r\n".into()))), "smd_unknown_revision");
    let mut few = small(LimitRequest::default().elements(9));
    assert_eq!(parse_smd(&good, &mut few).unwrap_err().code(), "limit_exceeded");
    let mut tight = small(LimitRequest::default().alloc(100));
    assert_eq!(parse_smd(&good, &mut tight).unwrap_err().code(), "limit_exceeded");
}

#[test]
fn an_offset_that_is_not_applied_is_named() {
    let with = |line: &str| {
        let text = String::from_utf8(interleaved()).unwrap().replace("COMMENT", &format!("{line}\r\nCOMMENT"));
        read(&close(
            text[..text.rfind("\x03\r\n\x1A").unwrap()].rsplit_once("\x03\r\n").unwrap().0.to_string() + "\x03\r\n",
        ))
    };
    // The keyword as in the table and as in the example of the description.
    for (line, key) in [("OFFSET_mm 1.5", "smd.offset_mm"), ("OFFSET\x001.5 ", "smd.offset")] {
        let p = profile(with(line).unwrap());
        assert_eq!(p.x_offset_m, 1.0, "the X values of the file alone");
        assert_eq!(p.metadata[key].as_display().to_string(), "1.5");
        assert!(p.metadata["unverified.x_offset"].as_display().to_string().contains("not applied"));
    }
    assert!(!profile(read(&interleaved()).unwrap()).metadata.contains_key("unverified.x_offset"));
    assert_eq!(reason(with("OFFSET_mm 1\r\nOFFSET_mm 2")), "duplicate_header_field");
}
