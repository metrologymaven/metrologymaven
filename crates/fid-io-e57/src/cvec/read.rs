//! `CvecReader`: decodes a compressed-vector section into record batches.

use super::error::CvecError;
use super::packet::{
    buffer_len, read_packet, read_section, Section, DATA_HEADER_LEN, DATA_PACKET, INDEX_PACKET, MAX_PACKET_LEN,
};
use super::plan::{plan, Codec, FieldColumn, FieldPlan, RecordBatch, ScaledColumn};
use super::scaled::scaled_value;
use super::source::LogicalSource;
use crate::xml::{FieldDesc, ScanDesc, SectionRef};
use fid_io_reg::LimitKind;

/// Most records in one [`RecordBatch`].
pub const BATCH_RECORDS: usize = 65_536;
/// Default (and largest) decoder buffer budget: 64 MiB (REQ-IO.CLOUD.E57.CVEC-006).
pub const DEFAULT_BUFFER_BUDGET: u64 = 64 << 20;

/// Options of [`CvecReader::open`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CvecOptions {
    /// Byte budget for the decoder's buffers, 1 to [`DEFAULT_BUFFER_BUDGET`] (default).
    pub budget_bytes: u64,
}

impl Default for CvecOptions {
    fn default() -> Self {
        CvecOptions { budget_bytes: DEFAULT_BUFFER_BUDGET }
    }
}

/// Packets found in the section, by type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PacketCounts {
    /// Data packets.
    pub data: u64,
    /// Index packets (checked for structure, entries not used).
    pub index: u64,
    /// Empty packets.
    pub empty: u64,
}

/// The decoder buffer bytes a prototype needs: per field one packet buffer
/// ([`MAX_PACKET_LEN`]), one batch column ([`BATCH_RECORDS`] values of 8 bytes, 4 for
/// binary32, 16 for scaled integers: raw and value) and 2 bytes of the shared length table.
/// This bound does not depend on the section size.
pub fn required_buffer_bytes(fields: &[FieldPlan]) -> u64 {
    fields.iter().fold(0u64, |acc, f| {
        let column = f.codec().column_bytes().saturating_mul(BATCH_RECORDS as u64);
        acc.saturating_add(MAX_PACKET_LEN).saturating_add(column).saturating_add(2)
    })
}

/// One field's bytestream cursor: the buffer of the data packet it is reading and where the
/// next packet to examine starts. Each cursor walks the packets on its own, so a writer that
/// puts one field's bytes far ahead of another's costs time, not memory.
#[derive(Debug)]
struct Stream {
    next_at: u64,
    next_index: u64,
    buf: Vec<u8>,
    bit: u64,
    packet: Option<u64>,
}

/// What a cursor reads with.
struct Ctx<'s, S> {
    src: &'s mut S,
    sec: Section,
    table: &'s mut Vec<u8>,
    fields: usize,
}

impl<S: LogicalSource> Ctx<'_, S> {
    /// `bytestream_short` for `record` of stream `field`, naming the packet of the stream's
    /// last buffer (`None` if it never had one).
    fn short(&self, s: &Stream, field: usize, record: u64) -> CvecError {
        CvecError::Malformed {
            offset: self.sec.offset,
            packet: s.packet,
            field: Some(field),
            record: Some(record),
            reason: "bytestream_short",
        }
    }

    /// Loads stream `field`'s next non-empty buffer. `Ok(false)` at the end of the section.
    fn refill(&mut self, s: &mut Stream, field: usize) -> Result<bool, CvecError> {
        while s.next_at < self.sec.end {
            let at = s.next_at;
            let index = s.next_index;
            let p = read_packet(self.src, &self.sec, at, index, self.fields, self.table)?;
            s.next_at = at + p.len;
            s.next_index = index + 1;
            if p.kind != DATA_PACKET {
                continue;
            }
            let len = buffer_len(self.table, field);
            if len == 0 {
                continue;
            }
            let before: u64 = (0..field).map(|j| buffer_len(self.table, j)).sum();
            let off = at + DATA_HEADER_LEN + 2 * self.fields as u64 + before;
            // len <= u16::MAX, so it fits usize.
            let n = len as usize;
            s.buf.clear();
            s.buf.reserve_exact(n);
            s.buf.resize(n, 0);
            self.src.read_logical(off, &mut s.buf)?;
            s.bit = 0;
            s.packet = Some(index);
            return Ok(true);
        }
        Ok(false)
    }

    /// The next `w` bits (0 to 64) of stream `field`, least significant first; they belong to
    /// `record` (for the error if the stream runs out).
    fn take(&mut self, s: &mut Stream, field: usize, w: u32, record: u64) -> Result<u64, CvecError> {
        let mut v = 0u64;
        let mut got = 0u32;
        while got < w {
            let have = (s.buf.len() as u64) * 8 - s.bit;
            if have == 0 {
                if !self.refill(s, field)? {
                    return Err(self.short(s, field, record));
                }
                continue;
            }
            let byte = s.buf.get((s.bit / 8) as usize).copied().unwrap_or(0);
            let off = (s.bit % 8) as u32;
            let n = (8 - off).min(w - got);
            let bits = (u64::from(byte) >> off) & ((1u64 << n) - 1);
            v |= bits << got;
            got += n;
            s.bit += u64::from(n);
        }
        Ok(v)
    }

    /// Checks that every bit left in stream `field` after its last record is zero.
    fn check_padding(&mut self, s: &mut Stream, field: usize) -> Result<(), CvecError> {
        loop {
            let from = (s.bit / 8) as usize;
            let rest = s.buf.get(from..).unwrap_or(&[]);
            let first_ok = rest.first().map_or(true, |&b| (u32::from(b) >> (s.bit % 8)) == 0);
            if !first_ok || rest.iter().skip(1).any(|&b| b != 0) {
                return Err(self.sec.malformed(s.packet, Some(field), "padding_not_zero"));
            }
            s.bit = (s.buf.len() as u64) * 8;
            if !self.refill(s, field)? {
                return Ok(());
            }
        }
    }
}

/// Decodes a compressed-vector section, field by field in record order, into batches of up
/// to [`BATCH_RECORDS`] records, with buffers bounded by [`CvecOptions::budget_bytes`]
/// independent of the section size.
///
/// [`CvecReader::open`] checks the prototype, the budget, the section header and every packet
/// header before any record is decoded, and that each field's bytestreams together hold
/// exactly the declared record count (plus integer word padding). Values are checked while
/// decoding: an integer outside the prototype's `[minimum, maximum]` fails
/// `malformed{reason: value_out_of_range}` naming the field and record; a scaled value that
/// overflows binary64 fails `scaled_value_not_finite`. Within a batch fields are decoded in
/// prototype order, so the error reported is the one of the lowest field, then the lowest
/// record. After the last record, every padding bit must be zero (`padding_not_zero`). Once an
/// error is returned, every later call returns it again.
#[derive(Debug)]
pub struct CvecReader<'a, S: LogicalSource> {
    src: &'a mut S,
    sec: Section,
    plans: Vec<FieldPlan>,
    streams: Vec<Stream>,
    table: Vec<u8>,
    records: u64,
    done: u64,
    finished: bool,
    failed: Option<CvecError>,
    counts: PacketCounts,
    budget: u64,
    required: u64,
    peak: u64,
}

impl<'a, S: LogicalSource> CvecReader<'a, S> {
    /// Opens the section a scan's `points` describes. Fails `malformed{reason:
    /// codec_unsupported}` if the scan declares codecs (only bit-pack is supported), then as
    /// [`CvecReader::open`].
    pub fn open_scan(src: &'a mut S, scan: &ScanDesc, opts: CvecOptions) -> Result<Self, CvecError> {
        if scan.codecs != 0 {
            return Err(CvecError::Malformed {
                offset: scan.points.offset,
                packet: None,
                field: None,
                record: None,
                reason: "codec_unsupported",
            });
        }
        Self::open(src, scan.points, &scan.prototype, opts)
    }

    /// Opens the compressed-vector section at physical offset `points.offset` holding
    /// `points.records` records of `prototype`.
    ///
    /// Order of checks (the first failure is reported): the budget option
    /// (`invalid_input{budget_out_of_range}`); the prototype (`malformed{field, reason}`:
    /// `prototype_empty`, `string_field_unsupported`, `field_min_gt_max`, `field_scale`,
    /// `field_offset`); the buffer budget (`limit_exceeded{alloc}`); the section header (see
    /// the module documentation); every packet in section order (`malformed{packet,
    /// reason}`); the header's index packet offset (`index_offset`: not 0 and not the start
    /// of an index packet); each field's byte total in field order (`bytestream_short`,
    /// `bytestream_long`, naming the last data packet).
    pub fn open(
        src: &'a mut S,
        points: SectionRef,
        prototype: &[FieldDesc],
        opts: CvecOptions,
    ) -> Result<Self, CvecError> {
        if opts.budget_bytes == 0 || opts.budget_bytes > DEFAULT_BUFFER_BUDGET {
            return Err(CvecError::InvalidInput { field: None, record: None, reason: "budget_out_of_range" });
        }
        let plans = plan(prototype).map_err(|(field, reason)| CvecError::Malformed {
            offset: points.offset,
            packet: None,
            field,
            record: None,
            reason,
        })?;
        let required = required_buffer_bytes(&plans);
        if required > opts.budget_bytes {
            return Err(CvecError::LimitExceeded { limit: LimitKind::Alloc, value: opts.budget_bytes, required });
        }
        let sec = read_section(src, points.offset)?;
        let n = plans.len();
        let mut table = Vec::new();
        let mut totals = vec![0u64; n];
        let mut counts = PacketCounts::default();
        let mut last_data = None;
        let mut index_found = false;
        let mut at = sec.first_packet();
        let mut index = 0u64;
        while at < sec.end {
            let p = read_packet(src, &sec, at, index, n, &mut table)?;
            match p.kind {
                DATA_PACKET => {
                    counts.data += 1;
                    last_data = Some(index);
                    for (i, t) in totals.iter_mut().enumerate() {
                        *t = t.saturating_add(buffer_len(&table, i));
                    }
                }
                INDEX_PACKET => {
                    counts.index += 1;
                    index_found |= src.physical_of(at) == Some(sec.index_physical);
                }
                _ => counts.empty += 1,
            }
            at += p.len;
            index += 1;
        }
        if sec.index_physical != 0 && !index_found {
            return Err(sec.malformed(None, None, "index_offset"));
        }
        for (i, (f, &t)) in plans.iter().zip(totals.iter()).enumerate() {
            let needed = u128::from(points.records) * u128::from(f.codec().width());
            let have = u128::from(t) * 8;
            if have < needed {
                return Err(sec.malformed(last_data, Some(i), "bytestream_short"));
            }
            if have - needed >= u128::from(f.codec().pad_limit()) {
                return Err(sec.malformed(last_data, Some(i), "bytestream_long"));
            }
        }
        let first = sec.first_packet();
        let streams =
            (0..n).map(|_| Stream { next_at: first, next_index: 0, buf: Vec::new(), bit: 0, packet: None }).collect();
        Ok(CvecReader {
            src,
            sec,
            plans,
            streams,
            table,
            records: points.records,
            done: 0,
            finished: false,
            failed: None,
            counts,
            budget: opts.budget_bytes,
            required,
            peak: 0,
        })
    }

    /// The fields, in prototype order, with their source precision.
    pub fn fields(&self) -> &[FieldPlan] {
        &self.plans
    }

    /// Number of records in the section.
    pub fn records(&self) -> u64 {
        self.records
    }

    /// Number of records returned so far.
    pub fn records_decoded(&self) -> u64 {
        self.done
    }

    /// Packets in the section, by type.
    pub fn packet_counts(&self) -> PacketCounts {
        self.counts
    }

    /// The configured buffer budget.
    pub fn budget_bytes(&self) -> u64 {
        self.budget
    }

    /// The buffer bytes this prototype may need at most ([`required_buffer_bytes`]).
    pub fn required_bytes(&self) -> u64 {
        self.required
    }

    /// The largest allocated size of the decoder's buffers seen so far (packet buffers,
    /// length table and the batch being built), measured from their capacities.
    pub fn peak_buffer_bytes(&self) -> u64 {
        self.peak
    }

    fn live_bytes(&self, batch: &[FieldColumn]) -> u64 {
        let streams = self.streams.iter().fold(0u64, |a, s| a.saturating_add(s.buf.capacity() as u64));
        let columns = batch.iter().fold(0u64, |a, c| a.saturating_add(c.capacity_bytes()));
        streams.saturating_add(self.table.capacity() as u64).saturating_add(columns)
    }

    /// The next batch of records, `Ok(None)` after the last one.
    pub fn next_batch(&mut self) -> Result<Option<RecordBatch>, CvecError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        match self.step() {
            Ok(b) => Ok(b),
            Err(e) => {
                self.failed = Some(e.clone());
                Err(e)
            }
        }
    }

    fn step(&mut self) -> Result<Option<RecordBatch>, CvecError> {
        if self.finished {
            return Ok(None);
        }
        if self.done == self.records {
            self.finished = true;
            self.finish_padding()?;
            return Ok(None);
        }
        let remaining = self.records - self.done;
        let count = usize::try_from(remaining).map_or(BATCH_RECORDS, |r| r.min(BATCH_RECORDS));
        let mut columns = Vec::with_capacity(self.plans.len());
        let n = self.plans.len();
        let mut ctx = Ctx { src: &mut *self.src, sec: self.sec, table: &mut self.table, fields: n };
        for (i, (f, s)) in self.plans.iter().zip(self.streams.iter_mut()).enumerate() {
            let col = decode_column(&mut ctx, s, i, f.codec(), count, self.done)?;
            columns.push(col);
        }
        self.done += count as u64;
        let live = self.live_bytes(&columns);
        self.peak = self.peak.max(live);
        if self.done == self.records {
            self.finished = true;
            self.finish_padding()?;
        }
        Ok(Some(RecordBatch { fields: columns }))
    }

    fn finish_padding(&mut self) -> Result<(), CvecError> {
        let n = self.plans.len();
        let mut ctx = Ctx { src: &mut *self.src, sec: self.sec, table: &mut self.table, fields: n };
        for (i, s) in self.streams.iter_mut().enumerate() {
            ctx.check_padding(s, i)?;
        }
        let live = self.live_bytes(&[]);
        self.peak = self.peak.max(live);
        Ok(())
    }
}

fn decode_column<S: LogicalSource>(
    ctx: &mut Ctx<'_, S>,
    s: &mut Stream,
    field: usize,
    codec: &Codec,
    count: usize,
    first: u64,
) -> Result<FieldColumn, CvecError> {
    let section_offset = ctx.sec.offset;
    let bad = |s: &Stream, k: usize, reason| CvecError::Malformed {
        offset: section_offset,
        packet: s.packet,
        field: Some(field),
        record: Some(first + k as u64),
        reason,
    };
    Ok(match *codec {
        Codec::F64 => {
            let mut v = Vec::with_capacity(count);
            for k in 0..count {
                v.push(f64::from_bits(ctx.take(s, field, 64, first + k as u64)?));
            }
            FieldColumn::F64(v)
        }
        Codec::F32 => {
            let mut v = Vec::with_capacity(count);
            for k in 0..count {
                v.push(f32::from_bits(ctx.take(s, field, 32, first + k as u64)? as u32));
            }
            FieldColumn::F32(v)
        }
        Codec::Int { minimum, maximum, width } => {
            let mut v = Vec::with_capacity(count);
            for k in 0..count {
                let value = i128::from(minimum) + i128::from(ctx.take(s, field, width, first + k as u64)?);
                if value > i128::from(maximum) {
                    return Err(bad(s, k, "value_out_of_range"));
                }
                v.push(value as i64);
            }
            FieldColumn::I64(v)
        }
        Codec::Scaled { minimum, maximum, width, scale, offset } => {
            let mut c = ScaledColumn::with_capacity(count, scale, offset);
            for k in 0..count {
                let raw = i128::from(minimum) + i128::from(ctx.take(s, field, width, first + k as u64)?);
                if raw > i128::from(maximum) {
                    return Err(bad(s, k, "value_out_of_range"));
                }
                let raw = raw as i64;
                match scaled_value(scale, offset, raw) {
                    Some(value) => c.push(raw, value),
                    None => return Err(bad(s, k, "scaled_value_not_finite")),
                }
            }
            FieldColumn::Scaled(c)
        }
    })
}
