#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_io_reg::{IoError, LimitKind, LimitRequest};
use fid_io_surface::psia::{validate_psia_tiff, PSIA_MAGIC_NUMBER, TAG_PSIA_MAGIC};
use fid_io_surface::{
    decode_surface, decode_surface_with, detect_surface_format, DecodeOptions, FormatDetection, SurfaceError,
    SurfaceFormat,
};

#[derive(Clone, Copy)]
enum Endian {
    Le,
    Be,
}

impl Endian {
    fn put_u16(self, out: &mut Vec<u8>, v: u16) {
        match self {
            Endian::Le => out.extend(v.to_le_bytes()),
            Endian::Be => out.extend(v.to_be_bytes()),
        }
    }

    fn put_u32(self, out: &mut Vec<u8>, v: u32) {
        match self {
            Endian::Le => out.extend(v.to_le_bytes()),
            Endian::Be => out.extend(v.to_be_bytes()),
        }
    }

    fn write_u32(self, buf: &mut [u8], off: usize, v: u32) {
        let bytes = match self {
            Endian::Le => v.to_le_bytes(),
            Endian::Be => v.to_be_bytes(),
        };
        buf[off..off + 4].copy_from_slice(&bytes);
    }
}

struct TagEntry {
    tag: u16,
    field_type: u16,
    count: u32,
    payload: Vec<u8>,
}

fn u32_bytes(endian: Endian, v: u32) -> Vec<u8> {
    let mut b = Vec::new();
    endian.put_u32(&mut b, v);
    b
}

fn build_tiff_single_ifd(endian: Endian, entries: &[TagEntry], next_ifd: u32) -> Vec<u8> {
    let mut out = Vec::new();
    match endian {
        Endian::Le => out.extend(b"II\x2A\x00"),
        Endian::Be => out.extend(b"MM\x00\x2A"),
    }
    endian.put_u32(&mut out, 8);
    endian.put_u16(&mut out, entries.len() as u16);

    let mut data_off = 8 + 2 + entries.len() * 12 + 4;
    let mut extra: Vec<u8> = Vec::new();
    for e in entries {
        endian.put_u16(&mut out, e.tag);
        endian.put_u16(&mut out, e.field_type);
        endian.put_u32(&mut out, e.count);
        if e.payload.len() <= 4 {
            let mut inline = [0u8; 4];
            inline[..e.payload.len()].copy_from_slice(&e.payload);
            out.extend(inline);
        } else {
            endian.put_u32(&mut out, data_off as u32);
            data_off += e.payload.len();
            extra.extend(&e.payload);
        }
    }
    endian.put_u32(&mut out, next_ifd);
    out.extend(extra);
    out
}

fn build_minimal_psia_tiff(endian: Endian) -> Vec<u8> {
    build_tiff_single_ifd(
        endian,
        &[
            TagEntry { tag: 256, field_type: 4, count: 1, payload: u32_bytes(endian, 16) },
            TagEntry { tag: 257, field_type: 4, count: 1, payload: u32_bytes(endian, 16) },
            // Standard TIFF 6.0 ImageDescription (tag 270, ASCII out-of-line payload > 4 bytes).
            TagEntry { tag: 270, field_type: 2, count: 12, payload: b"AFM scan 01\0".to_vec() },
            TagEntry { tag: TAG_PSIA_MAGIC, field_type: 4, count: 1, payload: u32_bytes(endian, PSIA_MAGIC_NUMBER) },
        ],
        0,
    )
}

fn build_multi_ifd_psia_in_second(endian: Endian) -> Vec<u8> {
    // IFD 0: plain TIFF tags; IFD 1: carries Tag 50432 = 0x0E03_1301.
    let ifd0_entries = [
        TagEntry { tag: 256, field_type: 4, count: 1, payload: u32_bytes(endian, 8) },
        TagEntry { tag: 257, field_type: 4, count: 1, payload: u32_bytes(endian, 8) },
    ];
    let ifd1_off = (8 + 2 + ifd0_entries.len() * 12 + 4) as u32;
    let mut out = build_tiff_single_ifd(endian, &ifd0_entries, ifd1_off);
    assert_eq!(out.len(), ifd1_off as usize);
    endian.put_u16(&mut out, 1);
    endian.put_u16(&mut out, TAG_PSIA_MAGIC);
    endian.put_u16(&mut out, 4);
    endian.put_u32(&mut out, 1);
    endian.put_u32(&mut out, PSIA_MAGIC_NUMBER);
    endian.put_u32(&mut out, 0);
    out
}

fn io_reason(err: IoError) -> &'static str {
    match err {
        IoError::Malformed { reason, .. } => reason,
        other => other.code(),
    }
}

#[test]
fn detects_le_and_be_psia_tiff_and_refuses_with_undocumented_layout() {
    for endian in [Endian::Le, Endian::Be] {
        for bytes in [build_minimal_psia_tiff(endian), build_multi_ifd_psia_in_second(endian)] {
            for fname in [None, Some("scan.tiff"), Some("scan.tif")] {
                assert_eq!(
                    detect_surface_format(&bytes, fname),
                    Some(FormatDetection { format: SurfaceFormat::ParkPsiaTiff, by_magic: true })
                );
            }

            // Bounded TIFF 6.0 structural validation succeeds and charges all 3 budget dimensions.
            let mut b = budget();
            validate_psia_tiff(&bytes, &mut b).unwrap();
            assert_eq!(b.bytes_used(), bytes.len() as u64);
            assert!(b.elements_used() > 0);
            assert!(b.alloc_used() > 0);

            // decode_surface and decode_surface_with (default AND caller-supplied lateral_pitch_m)
            // return SurfaceError::UndocumentedLayout with non-empty reason (D-068 Rule 3, D-071 Rule 4).
            for opts in [DecodeOptions::default(), DecodeOptions { lateral_pitch_m: Some(PITCH) }] {
                let mut dec_budget = budget();
                let err = decode_surface_with(&bytes, Some("scan.tiff"), &opts, &mut dec_budget).unwrap_err();
                assert_eq!(err.code(), "undocumented_layout");
                match err {
                    SurfaceError::UndocumentedLayout { format, reason } => {
                        assert_eq!(format, SurfaceFormat::ParkPsiaTiff);
                        assert!(!reason.is_empty());
                    }
                    other => panic!("expected UndocumentedLayout, got {other:?}"),
                }
                assert_eq!(dec_budget.bytes_used(), bytes.len() as u64);
            }

            let err_default = decode_surface(&bytes, None, &mut budget()).unwrap_err();
            assert!(matches!(
                err_default,
                SurfaceError::UndocumentedLayout { format: SurfaceFormat::ParkPsiaTiff, .. }
            ));
        }
    }
}

#[test]
fn plain_non_psia_tiff_is_never_claimed_as_park_psia() {
    for endian in [Endian::Le, Endian::Be] {
        let plain = build_tiff_single_ifd(
            endian,
            &[
                TagEntry { tag: 256, field_type: 4, count: 1, payload: u32_bytes(endian, 16) },
                TagEntry { tag: 257, field_type: 4, count: 1, payload: u32_bytes(endian, 16) },
            ],
            0,
        );
        assert_eq!(detect_surface_format(&plain, None), None);
        assert_eq!(detect_surface_format(&plain, Some("photo.tif")), None);
        assert_eq!(detect_surface_format(&plain, Some("photo.tiff")), None);

        let mut b = budget();
        let err = decode_surface(&plain, Some("photo.tiff"), &mut b).unwrap_err();
        assert_eq!(err.code(), "format_unknown");
        assert_eq!(b.bytes_used(), 0, "valid plain TIFF must not charge surface decoder budget");

        // Direct validator call rejects plain TIFF cleanly with psia_missing_magic.
        let mut vb = budget();
        assert_eq!(io_reason(validate_psia_tiff(&plain, &mut vb).unwrap_err()), "psia_missing_magic");
        assert_eq!(vb.bytes_used(), plain.len() as u64);
    }
}

#[test]
fn hostile_tiff_guards_budget_header_overlap_cycles_and_mutations() {
    let good = build_minimal_psia_tiff(Endian::Le);
    let next_ifd_pos = 8 + 2 + 4 * 12; // 4 tags in build_minimal_psia_tiff

    // 1) Budget LimitKind::Bytes regression (Auditor Violation 1 / Challenger 2 BUG-1):
    //    4,746-byte padded valid PSIA TIFF under bytes(128) MUST fail with LimitKind::Bytes!
    let mut padded = good.clone();
    padded.resize(4_746, 0u8);
    let mut byte_budget_val = small(LimitRequest { bytes: Some(128), ..LimitRequest::default() });
    assert!(matches!(
        validate_psia_tiff(&padded, &mut byte_budget_val).unwrap_err(),
        IoError::LimitExceeded { limit: LimitKind::Bytes, .. }
    ));
    let mut byte_budget_dec = small(LimitRequest { bytes: Some(128), ..LimitRequest::default() });
    assert!(matches!(
        decode_surface(&padded, Some("oversized.tiff"), &mut byte_budget_dec).unwrap_err(),
        SurfaceError::Io(IoError::LimitExceeded { limit: LimitKind::Bytes, .. })
    ));

    // 2) Budget LimitKind::Elements and LimitKind::Alloc regressions (via BOTH validate & decode):
    let mut elem_b1 = small(LimitRequest { elements: Some(1), ..LimitRequest::default() });
    assert!(matches!(
        validate_psia_tiff(&good, &mut elem_b1).unwrap_err(),
        IoError::LimitExceeded { limit: LimitKind::Elements, .. }
    ));
    let mut elem_b2 = small(LimitRequest { elements: Some(1), ..LimitRequest::default() });
    assert!(matches!(
        decode_surface(&good, Some("a.tiff"), &mut elem_b2).unwrap_err(),
        SurfaceError::Io(IoError::LimitExceeded { limit: LimitKind::Elements, .. })
    ));

    let mut alloc_b1 = small(LimitRequest { alloc: Some(4), ..LimitRequest::default() });
    assert!(matches!(
        validate_psia_tiff(&good, &mut alloc_b1).unwrap_err(),
        IoError::LimitExceeded { limit: LimitKind::Alloc, .. }
    ));
    let mut alloc_b2 = small(LimitRequest { alloc: Some(4), ..LimitRequest::default() });
    assert!(matches!(
        decode_surface(&good, Some("a.tiff"), &mut alloc_b2).unwrap_err(),
        SurfaceError::Io(IoError::LimitExceeded { limit: LimitKind::Alloc, .. })
    ));

    // 3) first_ifd == 0 -> tiff_no_ifd.
    let no_ifd = b"II\x2A\x00\x00\x00\x00\x00";
    assert_eq!(io_reason(validate_psia_tiff(no_ifd, &mut budget()).unwrap_err()), "tiff_no_ifd");

    // 4) Initial first_ifd in {1, 2, 4, 7} (LE & BE) -> detect == None, validate == tiff_ifd_inside_header,
    //    decode == FormatUnknown.
    for endian in [Endian::Le, Endian::Be] {
        let base = build_minimal_psia_tiff(endian);
        for bad_off in [1u32, 2, 4, 7] {
            let mut t = base.clone();
            endian.write_u32(&mut t, 4, bad_off);
            assert_eq!(detect_surface_format(&t, Some("a.tiff")), None);
            assert_eq!(io_reason(validate_psia_tiff(&t, &mut budget()).unwrap_err()), "tiff_ifd_inside_header");
            assert_eq!(decode(&t, "a.tiff").unwrap_err().code(), "format_unknown");
        }
    }

    // 5) Chained next_ifd in {1, 4, 7} after PSIA IFD 0 -> BOTH decode and validate return tiff_ifd_inside_header.
    for bad_next in [1u32, 4, 7] {
        let mut t = good.clone();
        Endian::Le.write_u32(&mut t, next_ifd_pos, bad_next);
        assert_eq!(io_reason(validate_psia_tiff(&t, &mut budget()).unwrap_err()), "tiff_ifd_inside_header");
        assert_eq!(reason(decode(&t, "a.tiff")), "tiff_ifd_inside_header");
    }

    // 6) Cyclic IFDs (self-loop next_ifd == 8, 2-IFD loop IFD0->IFD1->IFD0, AND plain non-PSIA cyclic TIFFs
    //    without Tag 50432 in BOTH LE & BE!) -> immediate tiff_cyclic_ifd fail-closed!
    let mut self_loop = good.clone();
    Endian::Le.write_u32(&mut self_loop, next_ifd_pos, 8);
    assert_eq!(io_reason(validate_psia_tiff(&self_loop, &mut budget()).unwrap_err()), "tiff_cyclic_ifd");
    assert_eq!(reason(decode(&self_loop, "a.tiff")), "tiff_cyclic_ifd");

    let mut two_loop = good.clone();
    let ifd1_off = two_loop.len() as u32;
    Endian::Le.write_u32(&mut two_loop, next_ifd_pos, ifd1_off);
    two_loop.extend(0u16.to_le_bytes());
    two_loop.extend(8u32.to_le_bytes());
    assert_eq!(io_reason(validate_psia_tiff(&two_loop, &mut budget()).unwrap_err()), "tiff_cyclic_ifd");
    assert_eq!(reason(decode(&two_loop, "a.tiff")), "tiff_cyclic_ifd");

    for endian in [Endian::Le, Endian::Be] {
        let plain_cyclic = build_tiff_single_ifd(
            endian,
            &[TagEntry { tag: 256, field_type: 4, count: 1, payload: u32_bytes(endian, 16) }],
            8, // self-loop back to IFD 0
        );
        // Plain cyclic TIFF is NEVER claimed as ParkPsiaTiff by detect_surface_format...
        assert_eq!(detect_surface_format(&plain_cyclic, Some("cyclic.tiff")), None);
        // ...AND still fails closed immediately with tiff_cyclic_ifd in decode_surface AND validate_psia_tiff!
        assert_eq!(io_reason(validate_psia_tiff(&plain_cyclic, &mut budget()).unwrap_err()), "tiff_cyclic_ifd");
        let mut cb = budget();
        assert_eq!(reason(decode_surface(&plain_cyclic, Some("cyclic.tiff"), &mut cb)), "tiff_cyclic_ifd");
        assert_eq!(cb.bytes_used(), plain_cyclic.len() as u64);
    }

    // 7) Out-of-line tag payload data_off in {0, 4, 7} (LE & BE) -> tiff_tag_offset_inside_header.
    //    Tag 270 (ImageDescription, 12 bytes) is entry index 2 in build_minimal_psia_tiff.
    for endian in [Endian::Le, Endian::Be] {
        let base = build_minimal_psia_tiff(endian);
        let data_off_field = 8 + 2 + 2 * 12 + 8;
        for bad_data_off in [0u32, 4, 7] {
            let mut t = base.clone();
            endian.write_u32(&mut t, data_off_field, bad_data_off);
            assert_eq!(io_reason(validate_psia_tiff(&t, &mut budget()).unwrap_err()), "tiff_tag_offset_inside_header");
            assert_eq!(reason(decode(&t, "a.tiff")), "tiff_tag_offset_inside_header");
        }
    }

    // 8) Duplicate tags -> tiff_duplicate_tag.
    let dup = build_tiff_single_ifd(
        Endian::Le,
        &[
            TagEntry {
                tag: TAG_PSIA_MAGIC,
                field_type: 4,
                count: 1,
                payload: u32_bytes(Endian::Le, PSIA_MAGIC_NUMBER),
            },
            TagEntry {
                tag: TAG_PSIA_MAGIC,
                field_type: 4,
                count: 1,
                payload: u32_bytes(Endian::Le, PSIA_MAGIC_NUMBER),
            },
        ],
        0,
    );
    assert_eq!(io_reason(validate_psia_tiff(&dup, &mut budget()).unwrap_err()), "tiff_duplicate_tag");
    assert_eq!(reason(decode(&dup, "a.tiff")), "tiff_duplicate_tag");

    // 9) Bad TAG_PSIA_MAGIC type/count/value -> psia_bad_magic.
    let bad_magic_val = build_tiff_single_ifd(
        Endian::Le,
        &[TagEntry { tag: TAG_PSIA_MAGIC, field_type: 4, count: 1, payload: u32_bytes(Endian::Le, 0xDEAD_BEEF) }],
        0,
    );
    assert_eq!(io_reason(validate_psia_tiff(&bad_magic_val, &mut budget()).unwrap_err()), "psia_bad_magic");
    let bad_magic_type = build_tiff_single_ifd(
        Endian::Le,
        &[TagEntry { tag: TAG_PSIA_MAGIC, field_type: 3, count: 1, payload: vec![1, 0] }],
        0,
    );
    assert_eq!(io_reason(validate_psia_tiff(&bad_magic_type, &mut budget()).unwrap_err()), "psia_bad_magic");
    let bad_magic_count = build_tiff_single_ifd(
        Endian::Le,
        &[TagEntry { tag: TAG_PSIA_MAGIC, field_type: 4, count: 2, payload: vec![0u8; 8] }],
        0,
    );
    assert_eq!(io_reason(validate_psia_tiff(&bad_magic_count, &mut budget()).unwrap_err()), "psia_bad_magic");

    // 10) Dual PSIA IFDs -> psia_multiple_images.
    let mut dual = good.clone();
    let second_off = dual.len() as u32;
    Endian::Le.write_u32(&mut dual, next_ifd_pos, second_off);
    Endian::Le.put_u16(&mut dual, 1);
    Endian::Le.put_u16(&mut dual, TAG_PSIA_MAGIC);
    Endian::Le.put_u16(&mut dual, 4);
    Endian::Le.put_u32(&mut dual, 1);
    Endian::Le.put_u32(&mut dual, PSIA_MAGIC_NUMBER);
    Endian::Le.put_u32(&mut dual, 0);
    assert_eq!(io_reason(validate_psia_tiff(&dual, &mut budget()).unwrap_err()), "psia_multiple_images");
    assert_eq!(reason(decode(&dual, "a.tiff")), "psia_multiple_images");

    // 11) > MAX_IFDS (65 chained IFDs) -> tiff_too_many_ifds.
    let mut chain = Vec::new();
    chain.extend(b"II\x2A\x00");
    Endian::Le.put_u32(&mut chain, 8);
    // IFD 0 has PSIA magic (1 entry = 18 bytes), followed by 64 empty IFDs (6 bytes each).
    let ifd1_start = 8 + 2 + 12 + 4;
    Endian::Le.put_u16(&mut chain, 1);
    Endian::Le.put_u16(&mut chain, TAG_PSIA_MAGIC);
    Endian::Le.put_u16(&mut chain, 4);
    Endian::Le.put_u32(&mut chain, 1);
    Endian::Le.put_u32(&mut chain, PSIA_MAGIC_NUMBER);
    Endian::Le.put_u32(&mut chain, ifd1_start as u32);
    for idx in 1..=64usize {
        let next = if idx == 64 { 0u32 } else { (ifd1_start + idx * 6) as u32 };
        Endian::Le.put_u16(&mut chain, 0);
        Endian::Le.put_u32(&mut chain, next);
    }
    assert_eq!(io_reason(validate_psia_tiff(&chain, &mut budget()).unwrap_err()), "tiff_too_many_ifds");
    assert_eq!(reason(decode(&chain, "a.tiff")), "tiff_too_many_ifds");

    // 12) > MAX_IFD_ENTRIES (513 entries declared) -> tiff_too_many_entries.
    let mut many_entries = Vec::new();
    many_entries.extend(b"II\x2A\x00");
    Endian::Le.put_u32(&mut many_entries, 8);
    Endian::Le.put_u16(&mut many_entries, 513);
    assert_eq!(io_reason(validate_psia_tiff(&many_entries, &mut budget()).unwrap_err()), "tiff_too_many_entries");

    // 13) Exhaustive prefix truncation (0..good.len()):
    //     validate_psia_tiff MUST return Err on every proper prefix, and decode_surface MUST never
    //     return Ok or UndocumentedLayout on any truncated PSIA TIFF!
    assert!(validate_psia_tiff(&good, &mut budget()).is_ok());
    for len in 0..good.len() {
        let prefix = &good[..len];
        assert!(validate_psia_tiff(prefix, &mut budget()).is_err(), "validate_psia_tiff accepted prefix len={len}");
        let dec = decode(prefix, "a.tiff");
        assert!(
            !matches!(dec, Ok(_) | Err(SurfaceError::UndocumentedLayout { .. })),
            "decode accepted or returned UndocumentedLayout on truncated prefix len={len}: {dec:?}"
        );
    }

    // 14) Byte-mutation resilience (zero panics across detect, validate, and decode).
    survive_mutations(&good, |b| {
        let _ = detect_surface_format(b, Some("a.tiff"));
        let _ = validate_psia_tiff(b, &mut budget());
        decode(b, "a.tiff")
    });
}
