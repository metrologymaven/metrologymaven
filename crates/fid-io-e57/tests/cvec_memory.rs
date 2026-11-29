//! IO.CLOUD.E57.CVEC AC-5 and REQ-006: decoding a 10^8-record seeded section keeps the
//! decoder's buffers under 64 MiB. The section (one 8-bit integer field, 1,527 data packets,
//! about 100 MB) is generated on the fly by a synthetic [`LogicalSource`], so the test holds
//! no copy of it; the counting allocator measures the real heap peak while every batch is
//! decoded, checked and dropped. The expected checksum is computed from the generator here,
//! not by the crate.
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

#[test]
fn ac5_peak_decoder_memory_stays_under_64_mib_for_1e8_records() {
    let mut src = Synthetic::new();
    assert_eq!(src.full + 1, 1_527);
    let proto =
        [FieldDesc { name: Key::new("colorRed"), kind: FieldKind::Integer { minimum: Some(0), maximum: Some(255) } }];
    let want: u64 = (0..RECORDS).map(|r| u64::from(value(r))).sum();
    // Ballast: raise the allocator's recorded maximum to the current level, so the maximum
    // seen afterwards is the peak of the decoding below.
    let ballast: Vec<u8> = vec![0u8; ALLOC.max_allocated() - ALLOC.allocated()];
    drop(ballast);
    let base = ALLOC.allocated();
    let sref = SectionRef { offset: SECTION_AT, records: RECORDS };
    let mut c = CvecReader::open(&mut src, sref, &proto, CvecOptions::default()).unwrap();
    assert_eq!(c.packet_counts().data, 1_527);
    let mut sum = 0u64;
    let mut count = 0u64;
    while let Some(b) = c.next_batch().unwrap() {
        let FieldColumn::I64(v) = &b.fields[0] else { panic!("integer column") };
        count += v.len() as u64;
        sum += v.iter().map(|&x| x as u64).sum::<u64>();
    }
    let peak = (ALLOC.max_allocated() - base) as u64;
    assert_eq!(count, RECORDS);
    assert_eq!(sum, want);
    assert!(c.peak_buffer_bytes() <= c.required_bytes());
    // One 64 KiB packet buffer, one 512 KiB batch column, the length table.
    assert_eq!(c.required_bytes(), 65_536 + 65_536 * 8 + 2);
    assert!(peak < DEFAULT_BUFFER_BUDGET, "heap peak {peak} bytes while decoding 1e8 records");
    assert!(peak < 2 * c.required_bytes(), "heap peak {peak} bytes is near the accounted buffers");
}
