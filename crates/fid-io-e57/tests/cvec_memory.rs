//! IO.CLOUD.E57.CVEC AC-5 and REQ-006: decoding a 10^8-record seeded section keeps the
//! decoder's buffers under 64 MiB. The section (one 8-bit integer field, 1,527 data packets,
//! about 100 MB) is generated on the fly by a synthetic [`LogicalSource`], so the test holds
//! no copy of it; the counting allocator measures the real heap peak while every batch is
//! decoded, checked and dropped. The expected checksum is computed from the generator here,
//! not by the crate. A second synthetic section has two fields whose bytes sit in disjoint
//! halves of the section (field 0 in the first 153 data packets, field 1 in the last 153),
//! and its heap peak must also stay below twice the accounted buffers.
//!
//! Own test binary with one test function, because it installs a counting global allocator
//! (the ballast technique of `fid-geo-ooc/tests/cache_budget.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cap::Cap;
use fid_io_e57::cvec::{CvecOptions, CvecReader, FieldColumn, LogicalSource, DEFAULT_BUFFER_BUDGET};
use fid_io_e57::xml::{FieldDesc, FieldKind, Key, SectionRef};
use fid_io_e57::PhysError;
use std::alloc::System;

#[global_allocator]
static ALLOC: Cap<System> = Cap::new(System, usize::MAX);

const RECORDS: u64 = 100_000_000;
/// Records (bytes) per full data packet: 65,536 - 6 (header) - 2 (one length).
const PER_PACKET: u64 = 65_528;
const SECTION_AT: u64 = 48;
const FIRST_PACKET: u64 = SECTION_AT + 32;

/// The seeded value of record `r`.
fn value(r: u64) -> u8 {
    (r.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8
}

/// The section, computed byte by byte on demand: section header, then full data packets of
/// 65,536 bytes and a last packet of `8 + rest` bytes.
struct Synthetic {
    full: u64,
    rest: u64,
    end: u64,
}

impl Synthetic {
    fn new() -> Synthetic {
        let full = RECORDS / PER_PACKET;
        let rest = RECORDS % PER_PACKET;
        assert_eq!(rest % 4, 0, "the last packet needs no padding");
        let end = FIRST_PACKET + full * 65_536 + 8 + rest;
        Synthetic { full, rest, end }
    }

    fn byte(&self, at: u64) -> u8 {
        if at < SECTION_AT {
            return 0;
        }
        if at < FIRST_PACKET {
            let mut h = vec![1u8, 0, 0, 0, 0, 0, 0, 0];
            h.extend_from_slice(&(self.end - SECTION_AT).to_le_bytes());
            h.extend_from_slice(&FIRST_PACKET.to_le_bytes());
            h.extend_from_slice(&0u64.to_le_bytes());
            return h[(at - SECTION_AT) as usize];
        }
        let rel = at - FIRST_PACKET;
        let p = rel / 65_536;
        let within = rel % 65_536;
        let records = if p < self.full { PER_PACKET } else { self.rest };
        if within < 8 {
            let len = 8 + records;
            let h = [
                1u8,
                0,
                ((len - 1) & 0xFF) as u8,
                ((len - 1) >> 8) as u8,
                1,
                0,
                (records & 0xFF) as u8,
                (records >> 8) as u8,
            ];
            return h[within as usize];
        }
        value(p * PER_PACKET + within - 8)
    }
}

impl LogicalSource for Synthetic {
    fn read_logical(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), PhysError> {
        if offset + buf.len() as u64 > self.end {
            return Err(PhysError::TruncatedFile { at: self.end });
        }
        let mut at = offset;
        let mut k = 0usize;
        while k < buf.len() {
            let rel = at.saturating_sub(FIRST_PACKET);
            let within = rel % 65_536;
            if at >= FIRST_PACKET && within >= 8 {
                // A run of record bytes up to the end of this packet.
                let first = (rel / 65_536) * PER_PACKET + within - 8;
                let run = ((65_536 - within) as usize).min(buf.len() - k);
                for (j, slot) in buf[k..k + run].iter_mut().enumerate() {
                    *slot = value(first + j as u64);
                }
                k += run;
                at += run as u64;
            } else {
                buf[k] = self.byte(at);
                k += 1;
                at += 1;
            }
        }
        Ok(())
    }
    fn logical_len(&self) -> u64 {
        self.end
    }
    fn logical_of(&self, physical: u64) -> Option<u64> {
        Some(physical)
    }
    fn physical_of(&self, logical: u64) -> Option<u64> {
        Some(logical)
    }
}

/// A section of two 8-bit integer fields where field 0's bytes all sit in the first
/// [`SPLIT_PACKETS`] data packets and field 1's all in the last ones: each packet carries one
/// 65,526-byte buffer for one field and an empty buffer for the other. A decoder that kept
/// field 0's bytes while looking for field 1's would hold the whole first half.
struct Split;

const SPLIT_PACKETS: u64 = 153;
const SPLIT_PER_PACKET: u64 = 65_526;
const SPLIT_RECORDS: u64 = SPLIT_PACKETS * SPLIT_PER_PACKET;

fn split_value(field: u64, r: u64) -> u8 {
    value(r.wrapping_add(field.wrapping_mul(0x0005_DEEC_E66D)))
}

impl Split {
    fn end() -> u64 {
        FIRST_PACKET + 2 * SPLIT_PACKETS * 65_536
    }

    fn header_byte(at: u64) -> u8 {
        let mut h = vec![1u8, 0, 0, 0, 0, 0, 0, 0];
        h.extend_from_slice(&(Split::end() - SECTION_AT).to_le_bytes());
        h.extend_from_slice(&FIRST_PACKET.to_le_bytes());
        h.extend_from_slice(&0u64.to_le_bytes());
        h[(at - SECTION_AT) as usize]
    }
}

impl LogicalSource for Split {
    fn read_logical(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), PhysError> {
        if offset + buf.len() as u64 > Split::end() {
            return Err(PhysError::TruncatedFile { at: Split::end() });
        }
        for (j, slot) in buf.iter_mut().enumerate() {
            let at = offset + j as u64;
            *slot = if at < SECTION_AT {
                0
            } else if at < FIRST_PACKET {
                Split::header_byte(at)
            } else {
                let rel = at - FIRST_PACKET;
                let p = rel / 65_536;
                let within = rel % 65_536;
                let field = p / SPLIT_PACKETS;
                let (l0, l1) = if field == 0 { (SPLIT_PER_PACKET, 0) } else { (0, SPLIT_PER_PACKET) };
                match within {
                    0 => 1,
                    1 => 0,
                    2 | 3 => 0xFF,
                    4 => 2,
                    5 => 0,
                    6 => (l0 & 0xFF) as u8,
                    7 => (l0 >> 8) as u8,
                    8 => (l1 & 0xFF) as u8,
                    9 => (l1 >> 8) as u8,
                    _ => split_value(field, (p % SPLIT_PACKETS) * SPLIT_PER_PACKET + within - 10),
                }
            };
        }
        Ok(())
    }
    fn logical_len(&self) -> u64 {
        Split::end()
    }
    fn logical_of(&self, physical: u64) -> Option<u64> {
        Some(physical)
    }
    fn physical_of(&self, logical: u64) -> Option<u64> {
        Some(logical)
    }
}

fn int_field(name: &str) -> FieldDesc {
    FieldDesc { name: Key::new(name), kind: FieldKind::Integer { minimum: Some(0), maximum: Some(255) } }
}

/// Decodes the whole section and returns the heap peak above the start, the per-field value
/// sums and the reader's accounted bytes. The ballast stays allocated while measuring, so
/// the allocator's recorded maximum starts at the current level.
fn measure<S: LogicalSource>(src: &mut S, proto: &[FieldDesc], records: u64) -> (u64, Vec<u64>, u64) {
    let ballast: Vec<u8> = vec![0u8; ALLOC.max_allocated() - ALLOC.allocated()];
    let base = ALLOC.allocated();
    let sref = SectionRef { offset: SECTION_AT, records };
    let mut c = CvecReader::open(src, sref, proto, CvecOptions::default()).unwrap();
    let mut sums = vec![0u64; proto.len()];
    let mut count = 0u64;
    while let Some(b) = c.next_batch().unwrap() {
        count += b.len() as u64;
        for (sum, col) in sums.iter_mut().zip(b.fields.iter()) {
            let FieldColumn::I64(v) = col else { panic!("integer column") };
            *sum += v.iter().map(|&x| x as u64).sum::<u64>();
        }
    }
    let peak = (ALLOC.max_allocated() - base) as u64;
    drop(ballast);
    assert_eq!(count, records);
    assert!(c.peak_buffer_bytes() <= c.required_bytes());
    (peak, sums, c.required_bytes())
}

/// Both runs are in one test function, so no other test allocates while one is measured.
#[test]
fn ac5_peak_decoder_memory_stays_under_64_mib_for_1e8_records() {
    let mut src = Synthetic::new();
    assert_eq!(src.full + 1, 1_527);
    let want: u64 = (0..RECORDS).map(|r| u64::from(value(r))).sum();
    let (peak, sums, required) = measure(&mut src, &[int_field("colorRed")], RECORDS);
    assert_eq!(sums, [want]);
    // One 64 KiB packet buffer, one 512 KiB batch column, the length table.
    assert_eq!(required, 65_536 + 65_536 * 8 + 2);
    assert!(peak < DEFAULT_BUFFER_BUDGET, "heap peak {peak} bytes while decoding 1e8 records");
    assert!(peak < 2 * required, "heap peak {peak} bytes is near the accounted buffers");

    // Two fields, field 0 all in the first 153 packets, field 1 all in the last 153.
    let want: Vec<u64> = (0..2).map(|f| (0..SPLIT_RECORDS).map(|r| u64::from(split_value(f, r))).sum()).collect();
    let (peak, sums, required) = measure(&mut Split, &[int_field("colorRed"), int_field("colorGreen")], SPLIT_RECORDS);
    assert_eq!(sums, want);
    assert_eq!(required, 2 * (65_536 + 65_536 * 8 + 2));
    assert!(SPLIT_PACKETS * SPLIT_PER_PACKET > 4 * required, "half the section is far above the bound");
    assert!(peak < 2 * required, "heap peak {peak} bytes with fields in disjoint packets");
}
