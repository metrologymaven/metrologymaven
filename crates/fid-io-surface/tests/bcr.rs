#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_io_reg::LimitRequest;
use fid_io_surface::bcr::parse_bcr;
use fid_io_surface::{RowOrder, SurfaceData, SurfaceError, SurfaceFormat};

fn read(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode(bytes, "a.bcr")
}

const FLOATS: &str = "fileformat = bcrf\nheadersize = 256\nxpixels = 3\nypixels = 2\nxlength = 1.5\nylength = 500\nxunit = m\nyunit = mm\nzunit = m\nintelmode = 1\nvoidpixels = 1\n% comment = 1\n# comment\n";
const INTEGERS: &str = "fileformat = bcrstm\nheadersize = 256\nxpixels = 3\nypixels = 2\nxlength = 1.5\nylength = 500\nxunit = m\nyunit = mm\nzunit = um\nbit2nm = 500000000\nintelmode = 0\n";

/// Pads `header` with blanks to `chars` characters.
fn pad(header: &str, chars: usize) -> String {
    format!("{header}{}", " ".repeat(chars - header.len()))
}

fn floats(header: &str) -> Vec<u8> {
    let mut b = pad(header, 256).into_bytes();
    for z in [1.0f32, 2.0, 3.0, 4.0, 3.402_823_5e38, -6.0] {
        b.extend(z.to_le_bytes());
    }
    b
}

fn integers(header: &str) -> Vec<u8> {
    let mut b = pad(header, 256).into_bytes();
    for z in [2i16, 4, 6, 8, 32767, -12] {
        b.extend(z.to_be_bytes());
    }
    b
}

#[test]
fn integers_scale_to_nanometres_and_floats_by_zunit() {
    check_map(map(read(&floats(FLOATS)).unwrap()), SurfaceFormat::Bcrf, RowOrder::FileOrderUnverified);
    // `zunit = um` must not touch `bit2nm`.
    check_map(map(read(&integers(INTEGERS)).unwrap()), SurfaceFormat::Bcr, RowOrder::FileOrderUnverified);
}

#[test]
fn unicode_header_counts_characters() {
    let header = pad(&INTEGERS.replace("bcrstm", "bcrstm_unicode"), 256);
    let mut b: Vec<u8> = header.bytes().flat_map(|c| [c, 0]).collect();
    assert_eq!(b.len(), 512);
    for z in [2i16, 4, 6, 8, 32767, -12] {
        b.extend(z.to_be_bytes());
    }
    check_map(map(read(&b).unwrap()), SurfaceFormat::Bcr, RowOrder::FileOrderUnverified);
    refuse_truncations(&b, b.len(), read);
    // The name says Unicode, the characters are single bytes.
    assert_eq!(reason(read(&integers(&INTEGERS.replace("bcrstm", "bcrstm_unicode")))), "bcr_character_width_mismatch");
}

#[test]
fn defaults_are_the_documented_ones() {
    let header = "fileformat = bcrstm\nxpixels = 1\nypixels = 2\nxlength = 10\nylength = 10\nintelmode = 1\nbit2nm = 2\nxoffset = 5\n";
    let mut b = pad(header, 2048).into_bytes();
    b.extend([3, 0, 4, 0]);
    let m = map(read(&b).unwrap());
    assert_eq!((m.dx_m, m.dy_m, m.x_offset_m), (1e-8, 5e-9, 5e-9));
    assert_eq!(m.heights_m, [Some(6e-9), Some(8e-9)]);
}

#[test]
fn hostile_files_are_refused() {
    let good = floats(FLOATS);
    refuse_truncations(&good, good.len(), read);
    refuse_truncations(&integers(INTEGERS), 256 + 12, read);
    survive_mutations(&good, read);

    let swap = |from: &str, to: &str| {
        assert!(FLOATS.contains(from));
        reason(read(&floats(&FLOATS.replace(from, to))))
    };
    assert_eq!(swap("intelmode = 1\n", ""), "bcr_missing_intelmode");
    assert_eq!(swap("zunit = m\n", "zunit = V\n"), "bcr_unit_is_not_a_length");
    assert_eq!(swap("xunit = m\nyunit = mm\n", "xyunit = m\n"), "bcr_undocumented_xyunit");
    assert_eq!(swap("% comment = 1", "forcecurve = 1"), "bcr_force_curves_are_not_a_map");
    assert_eq!(swap("% comment = 1", "data = xyscatter"), "bcr_scatter_data_are_not_a_map");
    assert_eq!(swap("xlength = 1.5", "xlength = NaN"), "bcr_bad_xlength");
    assert_eq!(swap("xpixels = 3", "xpixels = 4294967295"), "invalid_grid_dimensions");
    assert_eq!(swap("xpixels = 3", "xpixels = 2"), "bcr_surplus_data");
    assert_eq!(swap("headersize = 256", "headersize = 9999999"), "bcr_headersize_out_of_range");
    assert_eq!(reason(read(&integers(&INTEGERS.replace("bit2nm = 500000000\n", "")))), "bcr_missing_bit2nm");

    for z in [f32::NAN, f32::INFINITY] {
        let mut b = good.clone();
        b[256..260].copy_from_slice(&z.to_le_bytes());
        assert_eq!(reason(read(&b)), "non_finite_height");
    }
    let mut few = small(LimitRequest::default().elements(5));
    assert_eq!(parse_bcr(&good, &mut few).unwrap_err().code(), "limit_exceeded");
    let mut tight = small(LimitRequest::default().alloc(100));
    assert_eq!(parse_bcr(&good, &mut tight).unwrap_err().code(), "limit_exceeded");
}

#[test]
fn the_doubt_about_the_pitch_is_in_the_map() {
    for file in [floats(FLOATS), integers(INTEGERS)] {
        let m = map(read(&file).unwrap());
        assert!(m.metadata["unverified.pitch"].as_display().to_string().contains("xpixels - 1"));
    }
}
