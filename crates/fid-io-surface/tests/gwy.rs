#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_io_reg::LimitRequest;
use fid_io_surface::gwy::parse_gwy;
use fid_io_surface::{RowOrder, SurfaceData, SurfaceError, SurfaceFormat};

fn read(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode(bytes, "a.gwy")
}

/// Name with its NUL, type character, data.
fn part(name: &str, kind: u8, data: &[u8]) -> Vec<u8> {
    [name.as_bytes(), &[0, kind], data].concat()
}

fn object(name: &str, parts: &[Vec<u8>]) -> Vec<u8> {
    let body = parts.concat();
    [name.as_bytes(), &[0], &(body.len() as u32).to_le_bytes(), &body].concat()
}

fn doubles(values: &[f64]) -> Vec<u8> {
    let mut b = (values.len() as u32).to_le_bytes().to_vec();
    b.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    b
}

fn data_field(unit_z: &str, values: &[f64]) -> Vec<u8> {
    let unit = |u: &str| object("GwySIUnit", &[part("unitstr", b's', format!("{u}\0").as_bytes())]);
    object(
        "GwyDataField",
        &[
            part("xres", b'i', &3i32.to_le_bytes()),
            part("yres", b'i', &2i32.to_le_bytes()),
            part("xreal", b'd', &1.5f64.to_le_bytes()),
            part("yreal", b'd', &0.5f64.to_le_bytes()),
            part("xoff", b'd', &8.0f64.to_le_bytes()),
            part("si_unit_xy", b'o', &unit("m")),
            part("si_unit_z", b'o', &unit(unit_z)),
            part("data", b'D', &doubles(values)),
        ],
    )
}

const HEIGHTS: [f64; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, -6.0];

fn file(parts: &[Vec<u8>]) -> Vec<u8> {
    [b"GWYP".to_vec(), object("GwyContainer", parts)].concat()
}

/// A voltage channel first, then a later height channel, then the height channel to read.
fn good() -> Vec<u8> {
    file(&[
        part("/0/data", b'o', &data_field("V", &HEIGHTS)),
        part("/7/data", b'o', &data_field("m", &[0.0; 6])),
        part("/2/data", b'o', &data_field("m", &HEIGHTS)),
        part("/2/data/title", b's', b"Height\0"),
        part("/2/data/visible", b'b', &[1]),
        part("/2/mask", b'o', &data_field("", &[0.0; 6])),
        part("notes", b'S', b"\x02\0\0\0one\0two\0"),
        part("numbers", b'Q', &[&[1u8, 0, 0, 0][..], &[0; 8]].concat()),
    ])
}

#[test]
fn the_first_height_channel_is_read_from_the_top() {
    let m = map(read(&good()).unwrap());
    assert_eq!((m.x_offset_m, m.y_offset_m), (8.0, 0.0));
    let meta = |k: &str| m.metadata[k].as_display().to_string();
    assert_eq!((meta("gwy.channel"), meta("gwy.channels")), ("2".into(), "3".into()));
    assert!(meta("unverified.unit_field").contains("unitstr"));
    assert_eq!((meta("gwy.title"), meta("gwy.mask")), ("Height".into(), "present, not applied".into()));
    // The format has no void: put the reference void back in and compare everything else.
    let mut bare = m;
    bare.x_offset_m = 0.0;
    assert_eq!(bare.heights_m[4].take(), Some(5.0));
    check_map(bare, SurfaceFormat::GwyddionGwy, RowOrder::TopFirst);
}

#[test]
fn hostile_files_are_refused() {
    refuse_truncations(&good(), good().len(), read);
    survive_mutations(&good(), read);
    let one = |f: Vec<u8>| reason(read(&file(&[part("/0/data", b'o', &f)])));
    assert_eq!(one(data_field("nm", &HEIGHTS)), "gwy_no_channel_in_metres");
    assert_eq!(one(data_field("m", &HEIGHTS[..5])), "gwy_wrong_number_of_samples");
    assert_eq!(one(data_field("m", &[1.0, 2.0, f64::NAN, 4.0, 5.0, 6.0])), "non_finite_height");
    assert_eq!(one(data_field("m", &[1.0, 2.0, f64::INFINITY, 4.0, 5.0, 6.0])), "non_finite_height");
    assert_eq!(one(object("GwyBrick", &[])), "gwy_channel_is_not_a_data_field");
    let resized = |name: &[u8], value: i32| {
        let mut f = data_field("m", &HEIGHTS);
        let at = f.windows(name.len()).position(|w| w == name).unwrap() + name.len() + 2;
        f[at..at + 4].copy_from_slice(&value.to_le_bytes());
        one(f)
    };
    assert_eq!(resized(b"xres", -3), "gwy_bad_resolution");
    assert_eq!(resized(b"xres", i32::MAX), "invalid_grid_dimensions");
    assert_eq!(reason(read(b"GWYOGwyContainer\0\0\0\0\0")), "gwy_invalid_magic");
    assert_eq!(reason(read(&file(&[]))), "gwy_no_image_channel");
    assert_eq!(reason(read(&file(&[part("a", b'B', &[1, 0, 0, 0, 1])]))), "gwy_unknown_component_type");
    assert_eq!(reason(read(&file(&[part("a", b'D', &u32::MAX.to_le_bytes())]))), "gwy_component_exceeds_its_object");
    let mut few = small(LimitRequest::default().elements(40));
    assert_eq!(parse_gwy(&good(), &mut few).unwrap_err().code(), "limit_exceeded");
    let mut tight = small(LimitRequest::default().alloc(90));
    assert_eq!(parse_gwy(&good(), &mut tight).unwrap_err().code(), "limit_exceeded");
}

#[test]
fn array_items_are_charged() {
    let mut items = 5_000u32.to_le_bytes().to_vec();
    items.extend([0; 5_000]);
    let f = file(&[part("/2/data", b'o', &data_field("m", &HEIGHTS)), part("notes", b'S', &items)]);
    assert!(read(&f).is_ok());
    let mut few = small(LimitRequest::default().elements(1_000));
    assert_eq!(parse_gwy(&f, &mut few).unwrap_err().code(), "limit_exceeded");
}
