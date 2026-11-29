//! IO.CLOUD.E57.CVEC AC-6: the compressed-vector reader on arbitrary bytes never panics,
//! aborts or hangs. The input starts with a prototype selector, a record count, the bits of
//! a scale and an offset, and two integer limits (8 bytes each, little-endian), so the
//! scaled field's scale and offset and the integer fields' limits vary with the input (NaN,
//! infinite or zero scales and inverted limits included, which the reader must refuse); the
//! rest is the section, placed at logical offset 48 of an in-memory stream. Every batch is
//! drained until the end or the first error.
#![no_main]

use fid_io_e57::cvec::{CvecOptions, CvecReader, SliceSource};
use fid_io_e57::xml::{FieldDesc, FieldKind, Key, Precision, SectionRef};
use libfuzzer_sys::fuzz_target;

/// The prototype parameters taken from the input.
struct Params {
    sel: u8,
    records: u64,
    scale: f64,
    offset: f64,
    lo: i64,
    hi: i64,
}

fn word(b: &[u8]) -> [u8; 8] {
    let mut w = [0u8; 8];
    w.copy_from_slice(b);
    w
}

fn params(data: &[u8]) -> Option<(Params, &[u8])> {
    let (head, rest) = data.split_at_checked(2 + 4 * 8)?;
    let w = |i: usize| word(&head[2 + 8 * i..10 + 8 * i]);
    let p = Params {
        sel: head[0],
        records: u64::from(head[1]) * 7,
        scale: f64::from_bits(u64::from_le_bytes(w(0))),
        offset: f64::from_bits(u64::from_le_bytes(w(1))),
        lo: i64::from_le_bytes(w(2)),
        hi: i64::from_le_bytes(w(3)),
    };
    Some((p, rest))
}

fn field(name: &str, kind: FieldKind) -> FieldDesc {
    FieldDesc { name: Key::new(name), kind }
}

fn prototype(p: &Params) -> Vec<FieldDesc> {
    let float = |n, precision| field(n, FieldKind::Float { precision: Some(precision), minimum: None, maximum: None });
    let int = |n, lo, hi| field(n, FieldKind::Integer { minimum: Some(lo), maximum: Some(hi) });
    let scaled = field(
        "s",
        FieldKind::ScaledInteger {
            minimum: Some(p.lo),
            maximum: Some(p.hi),
            scale: Some(p.scale),
            offset: Some(p.offset),
        },
    );
    match p.sel % 4 {
        0 => vec![float("x", Precision::Double), int("c", p.lo, p.hi)],
        1 => vec![float("i", Precision::Single), int("r", p.lo, p.hi), int("k", p.lo, p.lo)],
        2 => vec![scaled, int("b", 0, 1)],
        _ => {
            vec![field("t", FieldKind::Integer { minimum: None, maximum: None }), float("y", Precision::Double), scaled]
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((p, rest)) = params(data) else { return };
    let mut bytes = vec![0u8; 48];
    bytes.extend_from_slice(rest);
    let mut src = SliceSource::new(&bytes);
    let sref = SectionRef { offset: 48, records: p.records };
    if let Ok(mut c) = CvecReader::open(&mut src, sref, &prototype(&p), CvecOptions::default()) {
        while let Ok(Some(_)) = c.next_batch() {}
    }
});
