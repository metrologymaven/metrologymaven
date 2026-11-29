//! `CvecWriter`: encodes record batches into a compressed-vector section.

use super::error::CvecError;
use super::packet::{COMPRESSED_VECTOR_SECTION_ID, DATA_HEADER_LEN, DATA_PACKET, MAX_PACKET_LEN, SECTION_HEADER_LEN};
use super::plan::{plan, word_bits, Codec, FieldColumn, FieldPlan, RecordBatch};
use super::read::{required_buffer_bytes, DEFAULT_BUFFER_BUDGET};
use crate::header::PageLayout;
use crate::writer::LogicalWriter;
use crate::xml::{FieldDesc, SectionRef};
use fid_io_reg::LimitKind;
use std::io::{Seek, Write};

fn invalid(field: Option<usize>, record: Option<u64>, reason: &'static str) -> CvecError {
    CvecError::InvalidInput { field, record, reason }
}

/// Bytes of field `codec`'s buffer for `k` records: whole packing words,
/// `ceil(k × width / word) × word / 8` (so `k × 8` and `k × 4` for floats, whose word is
/// their width).
fn buffer_bytes(codec: &Codec, k: u64) -> u64 {
    match codec.width() {
        0 => 0,
        w => {
            let word = u64::from(word_bits(w));
            (k * u64::from(w)).div_ceil(word) * (word / 8)
        }
    }
}

/// Logical length of a data packet holding `k` records.
fn packet_len(plans: &[FieldPlan], k: u64) -> u64 {
    let body: u64 = plans.iter().map(|f| buffer_bytes(f.codec(), k)).sum();
    (DATA_HEADER_LEN + 2 * plans.len() as u64 + body).next_multiple_of(4)
}

/// Writes one compressed-vector section through a [`LogicalWriter`].
///
/// The record count is declared up front, so the section header (which holds the section
/// length) is written first and the section is streamed with bounded memory. Every data
/// packet but the last holds the same number of records, a multiple of 64 chosen as large as
/// fits in one 64 KiB packet, so every field's buffer in a full packet ends on a word
/// boundary; only the last packet's integer buffers are zero-padded to their packing word.
/// No index packets are written. A prototype whose fields all have zero width (integers
/// with `minimum == maximum`) gets no data packets at all.
#[derive(Debug)]
pub struct CvecWriter<'w, W: Write + Seek> {
    out: &'w mut LogicalWriter<W>,
    plans: Vec<FieldPlan>,
    records: u64,
    written: u64,
    per_packet: u64,
    /// Encoded values (`value - minimum`, or the float bits) waiting for the next packet.
    pending: Vec<Vec<u64>>,
    pending_len: u64,
    offset: u64,
    planned: u64,
    emitted: u64,
    packet: Vec<u8>,
}

impl<'w, W: Write + Seek> CvecWriter<'w, W> {
    /// Starts a section of `records` records of `prototype` at `out`'s current position and
    /// writes its header. Fails `invalid_input` with the prototype reasons of
    /// [`super::CvecReader::open`]; `limit_exceeded{alloc}` if the reader could not decode the
    /// prototype within its largest budget ([`required_buffer_bytes`] above
    /// [`DEFAULT_BUFFER_BUDGET`]), so the writer never writes a section the reader refuses;
    /// `invalid_input` with `prototype_too_wide` (64 records do not fit in one packet; not
    /// reachable for a prototype within the budget, checked anyway) or `section_too_large`
    /// (the section length overflows `u64`); and the physical layer's errors.
    pub fn new(out: &'w mut LogicalWriter<W>, prototype: &[FieldDesc], records: u64) -> Result<Self, CvecError> {
        let plans = plan(prototype).map_err(|(field, reason)| invalid(field, None, reason))?;
        let required = required_buffer_bytes(&plans);
        if required > DEFAULT_BUFFER_BUDGET {
            return Err(CvecError::LimitExceeded { limit: LimitKind::Alloc, value: DEFAULT_BUFFER_BUDGET, required });
        }
        let n = plans.len() as u64;
        let bits_per_record: u64 = plans.iter().map(|f| u64::from(f.codec().width())).sum();
        let per_packet = if bits_per_record == 0 {
            0
        } else {
            let head = (DATA_HEADER_LEN + 2 * n).next_multiple_of(4);
            let room = MAX_PACKET_LEN.checked_sub(head).ok_or_else(|| invalid(None, None, "prototype_too_wide"))?;
            // Every 64 records take 64 × bits_per_record bits = 8 × bits_per_record bytes.
            let groups = room / (8 * bits_per_record);
            if groups == 0 {
                return Err(invalid(None, None, "prototype_too_wide"));
            }
            groups * 64
        };
        // per_packet == 0 (no packets) gives None here.
        let planned = match (records.checked_div(per_packet), records.checked_rem(per_packet)) {
            (Some(full), Some(rem)) => {
                let last = if rem > 0 { packet_len(&plans, rem) } else { 0 };
                full.checked_mul(packet_len(&plans, per_packet))
                    .and_then(|b| b.checked_add(last))
                    .and_then(|b| b.checked_add(SECTION_HEADER_LEN))
                    .ok_or_else(|| invalid(None, None, "section_too_large"))?
            }
            _ => SECTION_HEADER_LEN,
        };
        let start = out.logical_position();
        let offset = out.physical_position().ok_or_else(|| invalid(None, None, "section_too_large"))?;
        let layout = PageLayout::new(out.page_size(), 0)?;
        let data = start
            .checked_add(SECTION_HEADER_LEN)
            .and_then(|l| layout.physical_of(l))
            .ok_or_else(|| invalid(None, None, "section_too_large"))?;
        let mut h = Vec::with_capacity(SECTION_HEADER_LEN as usize);
        h.push(COMPRESSED_VECTOR_SECTION_ID);
        h.extend_from_slice(&[0u8; 7]);
        h.extend_from_slice(&planned.to_le_bytes());
        h.extend_from_slice(&data.to_le_bytes());
        h.extend_from_slice(&0u64.to_le_bytes());
        out.append(&h)?;
        let pending = plans.iter().map(|_| Vec::new()).collect();
        Ok(CvecWriter {
            out,
            plans,
            records,
            written: 0,
            per_packet,
            pending,
            pending_len: 0,
            offset,
            planned,
            emitted: SECTION_HEADER_LEN,
            packet: Vec::new(),
        })
    }

    /// The fields, in prototype order.
    pub fn fields(&self) -> &[FieldPlan] {
        &self.plans
    }

    /// Records accepted so far.
    pub fn records_written(&self) -> u64 {
        self.written
    }

    /// Appends a batch. The whole batch is checked before any of it is taken, so a refused
    /// batch changes nothing: `invalid_input` with `field_count` (not one column per field),
    /// `column_kind{field}` (`F64` for double floats, `F32` for single, `I64` for integers,
    /// `Scaled` for scaled integers), `column_length{field}` (columns of unequal length),
    /// `too_many_records` (more than declared), `column_scale{field}` (scale or offset not
    /// bit-identical to the prototype's), `value_out_of_range{field, record}` (an integer
    /// outside `[minimum, maximum]`; `record` counts from the start of the section).
    pub fn push(&mut self, batch: &RecordBatch) -> Result<(), CvecError> {
        if batch.fields.len() != self.plans.len() {
            return Err(invalid(None, None, "field_count"));
        }
        let len = batch.len();
        for (i, (f, c)) in self.plans.iter().zip(batch.fields.iter()).enumerate() {
            let kind_ok = matches!(
                (f.codec(), c),
                (Codec::F64, FieldColumn::F64(_))
                    | (Codec::F32, FieldColumn::F32(_))
                    | (Codec::Int { .. }, FieldColumn::I64(_))
                    | (Codec::Scaled { .. }, FieldColumn::Scaled(_))
            );
            if !kind_ok {
                return Err(invalid(Some(i), None, "column_kind"));
            }
            if c.len() != len {
                return Err(invalid(Some(i), None, "column_length"));
            }
        }
        if self.records - self.written < len as u64 {
            return Err(invalid(None, None, "too_many_records"));
        }
        for (i, (f, c)) in self.plans.iter().zip(batch.fields.iter()).enumerate() {
            let raw: &[i64] = match (f.codec(), c) {
                (Codec::Int { .. }, FieldColumn::I64(v)) => v,
                (Codec::Scaled { scale, offset, .. }, FieldColumn::Scaled(s)) => {
                    if s.scale().to_bits() != scale.to_bits() || s.offset().to_bits() != offset.to_bits() {
                        return Err(invalid(Some(i), None, "column_scale"));
                    }
                    s.raw()
                }
                _ => continue,
            };
            if let Some((lo, hi)) = f.range() {
                if let Some(j) = raw.iter().position(|v| !(lo..=hi).contains(v)) {
                    return Err(invalid(Some(i), Some(self.written + j as u64), "value_out_of_range"));
                }
            }
        }
        if self.per_packet == 0 {
            self.written += len as u64;
            return Ok(());
        }
        let mut from = 0usize;
        while from < len {
            let room = usize::try_from(self.per_packet - self.pending_len).unwrap_or(usize::MAX);
            let take = room.min(len - from);
            for ((f, c), p) in self.plans.iter().zip(batch.fields.iter()).zip(self.pending.iter_mut()) {
                encode_into(f.codec(), c, from, take, p);
            }
            from += take;
            self.pending_len += take as u64;
            self.written += take as u64;
            if self.pending_len == self.per_packet {
                self.emit()?;
            }
        }
        Ok(())
    }

    /// Writes the pending records as one data packet.
    fn emit(&mut self) -> Result<(), CvecError> {
        let k = self.pending_len;
        let len = packet_len(&self.plans, k);
        // len <= MAX_PACKET_LEN by the choice of per_packet, so len - 1, the field count and
        // every buffer length fit u16; checked anyway.
        let u16_of = |v: u64| u16::try_from(v).map_err(|_| invalid(None, None, "prototype_too_wide"));
        let p = &mut self.packet;
        p.clear();
        p.push(DATA_PACKET);
        p.push(0);
        p.extend_from_slice(&u16_of(len - 1)?.to_le_bytes());
        p.extend_from_slice(&u16_of(self.plans.len() as u64)?.to_le_bytes());
        for f in &self.plans {
            p.extend_from_slice(&u16_of(buffer_bytes(f.codec(), k))?.to_le_bytes());
        }
        for (f, values) in self.plans.iter().zip(self.pending.iter_mut()) {
            let start = p.len();
            pack(f.codec(), values, p);
            let want = buffer_bytes(f.codec(), k) as usize;
            p.resize(start + want, 0);
            values.clear();
        }
        p.resize(len as usize, 0);
        self.out.append(p)?;
        self.emitted += len;
        self.pending_len = 0;
        Ok(())
    }

    /// Writes the last packet and returns where the section is. Fails `invalid_input
    /// {record_count}` if fewer records were pushed than declared.
    pub fn finish(mut self) -> Result<SectionRef, CvecError> {
        if self.written != self.records {
            return Err(invalid(None, None, "record_count"));
        }
        if self.pending_len > 0 {
            self.emit()?;
        }
        if self.emitted != self.planned {
            return Err(invalid(None, None, "section_length_mismatch"));
        }
        Ok(SectionRef { offset: self.offset, records: self.records })
    }
}

/// Appends `take` records of column `c` from `from` to `out`, as stored values.
fn encode_into(codec: &Codec, c: &FieldColumn, from: usize, take: usize, out: &mut Vec<u64>) {
    let minimum = codec.range().map_or(0, |(lo, _)| lo);
    let stored = |v: i64| (i128::from(v) - i128::from(minimum)) as u64;
    match c {
        FieldColumn::F64(v) => out.extend(v.iter().skip(from).take(take).map(|x| x.to_bits())),
        FieldColumn::F32(v) => out.extend(v.iter().skip(from).take(take).map(|x| u64::from(x.to_bits()))),
        FieldColumn::I64(v) => out.extend(v.iter().skip(from).take(take).map(|&x| stored(x))),
        FieldColumn::Scaled(s) => out.extend(s.raw().iter().skip(from).take(take).map(|&x| stored(x))),
    }
}

/// Packs stored values least significant bit first, little-endian (floats are whole bytes).
fn pack(codec: &Codec, values: &[u64], out: &mut Vec<u8>) {
    let w = codec.width();
    if w == 0 {
        return;
    }
    let mut acc: u128 = 0;
    let mut nbits = 0u32;
    let mask = if w == 64 { u64::MAX } else { (1u64 << w) - 1 };
    for &v in values {
        acc |= u128::from(v & mask) << nbits;
        nbits += w;
        while nbits >= 8 {
            out.push(acc as u8);
            acc >>= 8;
            nbits -= 8;
        }
    }
    if nbits > 0 {
        out.push(acc as u8);
    }
}
