---
id: IO.CLOUD.E57.CVEC
title: E57 compressed-vector sections and bit-pack codec
level: 4
parent: IO.CLOUD.E57
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
built_in: [fid-io-e57]
built_pr: 708
satisfies: [REQ-IO.CLOUD.E57-002, REQ-IO.CLOUD.E57-005]
covers: []
depends_on: [IO.CLOUD.E57.PHYS, IO.CLOUD.E57.XML]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# IO.CLOUD.E57.CVEC: Compressed-vector sections and bit-pack codec

## Purpose

Reads and writes the binary compressed-vector sections that hold E57 point records: the section header, data packets carrying one bytestream per field, index and empty packets, and the bit-pack codec for integers, scaled integers and floats. It decodes records field by field in record order with bounded buffers, keeping f64 values exact and reporting each field's source precision.

## Scope

**In:**
- Compressed-vector section header and packet types (data, index, empty) with length checks
- Bit-pack decoding and encoding: integers with bit width from the declared min/max, scaled integers (raw integer plus scale and offset), 32-bit and 64-bit floats
- Record assembly across packets for all prototype fields, yielding batches of up to 65,536 records
- Source precision per field (`f64`, `f32`, or scaled integer with its scale) for provenance
- Encoding of f64 Cartesian fields and selected attributes for the writer

**Out:**
- Page checksums (`IO.CLOUD.E57.PHYS`), prototypes (`IO.CLOUD.E57.XML`)
- Mapping fields to point attributes (`IO.CLOUD.E57.READ`)

## Requirements

- **REQ-IO.CLOUD.E57.CVEC-001** Decoded 64-bit float fields shall equal the stored IEEE-754 values bit for bit.
- **REQ-IO.CLOUD.E57.CVEC-002** Scaled-integer fields shall be decoded as offset + scale × raw in f64 with one rounding, and the field's scale shall be reported as its source precision.
- **REQ-IO.CLOUD.E57.CVEC-003** If a packet length, bytestream length or decoded record count disagrees with the section header or prototype, then decoding shall fail with `malformed` naming the section offset and packet index.
- **REQ-IO.CLOUD.E57.CVEC-004** If a decoded integer lies outside the prototype's declared min/max, then decoding shall fail with `malformed{reason: value_out_of_range}` naming the field and record index.
- **REQ-IO.CLOUD.E57.CVEC-005** Records encoded by the writer and decoded by the reader shall be bit-identical for every field kind.
- **REQ-IO.CLOUD.E57.CVEC-006** Decoder buffers shall stay within a fixed budget (default 64 MiB) independent of section size.

## Acceptance criteria

- **AC-1** Given 10^6 seeded records with f64 x,y,z, f32 intensity and u8 colour, when encoded and decoded, then all fields are bit-identical.
- **AC-2** Given a scaled-integer field (scale 1e-4, offset 0) with raw values ±2^20, then decoded values equal offset + scale × raw computed with one rounding, and precision reports scale 1e-4.
- **AC-3** (error path) Given `fixtures/io/cloud/e57/cvec/short_packet.bin`, then `malformed{packet: 3}`.
- **AC-4** (error path) Given an integer field with a value above its declared max, then `malformed{reason: value_out_of_range}`.
- **AC-5** Given a 10^8-record seeded section, then peak decoder buffer memory stays under 64 MiB [unverified until measured].
- **AC-6** Given the CVEC fuzz target run for its CI budget, then no panic occurs.

## Design

- **Registry commands:** none (library).
- **Data structures:** `CvecReader { next_batch() -> Result<Option<RecordBatch>> }`; `CvecWriter { push(batch), finish() -> SectionRef }`; `RecordBatch { fields: Vec<FieldColumn> }`; `FieldColumn::{F64, F32, I64, Scaled{raw: Vec<i64>, scale, offset}}`; `Precision`.
- **Algorithm:** per-field bitstream cursors; refill from the next data packet when a cursor runs dry; bit width = ceil(log2(max − min + 1)); KNP-1 arithmetic for scaled values.
- **Errors:** `malformed{offset, packet?, reason?}`, `limit_exceeded`.
- **Determinism:** D0.
- **Performance budget:** ≥ 30 M records/s decode for 3×f64 [unverified until measured].
- **Crate:** `fid-io-e57`.

## Test fixtures

Seeded encode/decode tests and hand-built hostile section files under `fixtures/io/cloud/e57/cvec/` (CC-BY-4.0).

## Build prompt

> In crate `fid-io-e57`, implement compressed-vector sections: parse the section header and data/index/empty packets with strict length checks (`malformed{offset, packet}`), decode bit-packed integer (width from declared min/max), scaled-integer (offset + scale × raw, one rounding, report scale as precision) and 32/64-bit float bytestreams into record batches of ≤ 65,536, reject out-of-range integers (`malformed{reason: value_out_of_range}`), keep decoder buffers under 64 MiB; implement the matching encoder so encode→decode is bit-identical. Confirm packet layout against ASTM E2807 by designator only. KNP-1 arithmetic; CONSTITUTION §8: no panic, no unwrap. Fuzz target. Tests AC-1..AC-6.

## Open questions

- Packet layout details to confirm against ASTM E2807 [unverified].
- Built in `fid-io-e57` (module `cvec`). The section header, packet layout and bit-pack rules are implemented from public descriptions and are [unverified] against the standard and a corpus file: 32-byte section header (id 1, 7 zero bytes, logical length, data and index packet physical offsets); packets with type, flags, length minus one (a multiple of 4, at most 65,536); data packets with one u16 buffer length per prototype field and fewer than 4 zero padding bytes; index packets of 16 + 16 x entries bytes; integer streams least significant bit first, zero-padded to their packing word (8, 16, 32 or 64 bits); floats as their bits with no padding.
- Fail-closed choices made at build time, each a static `malformed` reason (full list and check order in the module documentation): non-zero packet flags or reserved bytes; the first data packet must start right after the section header (`data_offset`); a non-zero index packet offset must be the start of an index packet; padding must be zero; `String` prototype fields and non-bit-pack codecs are refused; a scaled value that overflows binary64 is refused (`scaled_value_not_finite`) rather than returned as an infinity. Real files may need some relaxed once a corpus file is available [unverified].
- Design deviations: `CvecReader::open` reads through a `LogicalSource` (an opened `LogicalReader`, or `SliceSource` over bytes in memory); errors are `malformed{offset, packet?, field?, record?, reason}`, `limit_exceeded{alloc}`, `invalid_input` (writer and column misuse) and the physical layer's errors; `FieldColumn::Scaled` holds a `ScaledColumn` with both the raw integers and the decoded values (private fields, values always derived); `CvecWriter::new` takes the record count up front, so the section header (which holds the section length) is written first and the section is streamed through the `LogicalWriter`, and `finish()` returns the `SectionRef`. The writer puts a multiple of 64 records in every full packet, writes no index packets, and writes no data packets when every field has zero width.
- REQ-002 "one rounding" is met exactly: `scaled_value` forms `offset + scale x raw` in 256-bit integer arithmetic and rounds once (the value a fused multiply-add gives, without one), checked against 400 cases computed with Python fractions, 41 of which differ from the two-rounding result.
- REQ-005: `CvecWriter::new` refuses (`limit_exceeded{alloc}`, as the reader) a prototype whose decoder buffers would exceed the reader's largest budget, so it never writes a section the reader refuses; every field costs 589,826 bytes, so 113 fields are accepted and 114 refused, zero-width fields included.
- `FieldPrecision::Scaled` reports the magnitude of the scale (the source step); the signed scale is `FieldPlan::scale_offset`.
- REQ-006 / AC-5: the budget is a bound on the decoder's own buffers (one 64 KiB packet buffer and one 65,536-record batch column per field, plus the length table), checked before any byte is read; it accepts 1 byte to 64 MiB. AC-5 is measured with a counting allocator on a synthetic 10^8-record section with one 8-bit integer field: the test asserts the heap peak while decoding is below 64 MiB and below twice the accounted 589,826 bytes. A second synthetic section with two 8-bit fields whose bytes sit in disjoint halves (field 0 in the first 153 data packets, field 1 in the last 153, about 10 MB per field) is decoded with a heap peak below twice its accounted 1,179,652 bytes; wider prototypes are bounded by `required_buffer_bytes`, and a prototype needing more than the budget (for example 114 double fields) is refused.
- AC-6: the cargo-fuzz target `crates/fid-io-e57/fuzz` (`cvec_section`) is not run by PR CI (the `io-fuzz` workflow runs the `fid-io-corp` targets); CI runs the in-tree deterministic mutation test (3,000 mutated sections and record counts, each decoded to the end or to a typed error), as for `IO.CLOUD.E57.XML`.
- A prototype whose fields all have zero width (integers with `minimum == maximum`) needs no bytes, so the number of batches is set by the XML `recordCount` alone; each `next_batch` call is bounded, but a caller that drains such a section should apply its own element limit (`IO.CLOUD.E57.READ`).
- The decode performance budget (30 M records/s for 3 x f64) is not measured here [unverified].

## Children

_Leaf: none._
