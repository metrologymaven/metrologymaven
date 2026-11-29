//! IO.CLOUD.E57.CVEC AC-6: the compressed-vector reader on arbitrary bytes never panics,
//! aborts or hangs. The first byte picks a prototype and the second the record count; the
//! rest is the section, placed at logical offset 48 of an in-memory stream. Every batch is
//! drained until the end or the first error.
#![no_main]

use fid_io_e57::cvec::{CvecOptions, CvecReader, SliceSource};
use fid_io_e57::xml::{FieldDesc, FieldKind, Key, Precision, SectionRef};
use libfuzzer_sys::fuzz_target;

fn field(name: &str, kind: FieldKind) -> FieldDesc {
    FieldDesc { name: Key::new(name), kind }
}

fn prototype(sel: u8) -> Vec<FieldDesc> {
    let f64_field = |n| field(n, FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None });
    let f32_field = |n| field(n, FieldKind::Float { precision: Some(Precision::Single), minimum: None, maximum: None });
    let int = |n, lo, hi| field(n, FieldKind::Integer { minimum: Some(lo), maximum: Some(hi) });
    let scaled = |n, lo, hi| {
        field(n, FieldKind::ScaledInteger { minimum: Some(lo), maximum: Some(hi), scale: Some(1e-4), offset: Some(2.5) })
    };
    match sel % 4 {
        0 => vec![f64_field("x"), int("c", 0, 255)],
        1 => vec![f32_field("i"), int("r", -3, 1000), int("k", 7, 7)],
        2 => vec![scaled("s", -1_000_000, 1_000_000), int("b", 0, 1)],
        _ => vec![field("t", FieldKind::Integer { minimum: None, maximum: None }), f64_field("y"), int("c", 0, 5)],
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else { return };
    let Some((&rec, rest)) = rest.split_first() else { return };
    let mut bytes = vec![0u8; 48];
    bytes.extend_from_slice(rest);
    let mut src = SliceSource::new(&bytes);
    let sref = SectionRef { offset: 48, records: u64::from(rec) * 7 };
    if let Ok(mut c) = CvecReader::open(&mut src, sref, &prototype(sel), CvecOptions::default()) {
        while let Ok(Some(_)) = c.next_batch() {}
    }
});
