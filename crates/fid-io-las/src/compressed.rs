//! LAZ, the compressed form of LAS point records (spec node IO.CLOUD.LAS.LAZ).
//!
//! The codec is the crate `laz` (D-139). This module keeps it behind bounds: it reads the LAZ record
//! and the chunk table itself, checks them against the header and the file, and gives the codec one
//! chunk at a time, in memory whose size is charged first. A chunk that does not give exactly its
//! records is refused as a whole, so no point of a damaged chunk is ever delivered. A panic inside the
//! codec is a refusal of the chunk too.

use crate::bytes::{u16_at, u32_at, u64_at};
use crate::error::{CountUnit, LasError, LasField};
use crate::format::PointFormat;
use crate::header::{LasHeader, FORMAT_AT};
use crate::points::RawPointBatch;
use crate::vlr::Vlr;
use crate::writer::LasWriter;
use laz::laszip::{ChunkTable, CompressorType};
use laz::record::{LayeredPointRecordDecompressor, RecordDecompressor, SequentialPointRecordDecompressor};
use laz::{LasZipCompressor, LazItemType, LazVlr, LazVlrBuilder};
use std::io::{Cursor, Seek, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// The bit of the point format byte that marks compressed records.
pub const COMPRESSED_BIT: u8 = 0x80;
/// Points of a chunk that the writer makes.
pub const CHUNK_POINTS: u32 = 50_000;
/// The offset of the chunk table, in front of the first chunk.
const TABLE_OFFSET_LEN: u64 = 8;
/// Tracked bytes per entry of the chunk table: the codec's entry and ours.
pub(crate) const ENTRY_COST: u64 = 64;

/// One chunk of compressed records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chunk {
    /// Where its bytes start in the file.
    pub at: u64,
    pub bytes: u64,
    pub points: u64,
}

/// What a file says about its compression.
#[derive(Debug, Clone)]
pub(crate) struct Compression {
    vlr: LazVlr,
}

fn bad(field: LasField) -> LasError {
    LasError::malformed(field)
}

/// Whether `vlr` is the record that describes the compression.
pub(crate) fn is_laz(vlr: &Vlr) -> bool {
    vlr.is_user(LazVlr::USER_ID.as_bytes()) && vlr.record_id == LazVlr::RECORD_ID
}

/// The items of a record of `format`, whatever the version of their coding.
fn items(format: PointFormat, extra: u16) -> Option<Vec<LazItemType>> {
    let vlr = LazVlrBuilder::default().with_point_format(format.id(), extra).ok()?.build();
    Some(vlr.items().iter().map(|i| i.item_type()).collect())
}

impl Compression {
    /// Reads the LAZ record. Its items must be those of the point format in the header.
    pub fn read(vlrs: &[Vlr], format: PointFormat, extra: u16) -> Result<Compression, LasError> {
        let record = vlrs.iter().find(|v| is_laz(v)).and_then(|v| v.payload.bytes());
        let record = record.ok_or_else(|| bad(LasField::LazRecord))?.as_bytes();
        if record.len() < 4 {
            return Err(bad(LasField::LazRecord));
        }
        // Asked first: the codec has one error for a compressor it does not know and for a broken record.
        let layered = match u16_at(record, 0) {
            k if k == CompressorType::PointWiseChunked as u16 => false,
            k if k == CompressorType::LayeredChunked as u16 => true,
            // Including the first files of all, with every point in one run: it has no chunks.
            _ => return Err(LasError::LazCompressorUnsupported),
        };
        let vlr = LazVlr::from_buffer(record).map_err(|_| bad(LasField::LazRecord))?;
        let versions: &[u16] = if layered { &[3, 4] } else { &[1, 2] };
        if u16_at(record, 2) != 0 || vlr.items().iter().any(|i| !versions.contains(&i.version())) {
            return Err(LasError::LazCompressorUnsupported);
        }
        let has: Vec<LazItemType> = vlr.items().iter().map(|i| i.item_type()).collect();
        if items(format, extra).as_ref() != Some(&has) {
            return Err(bad(LasField::LazRecord));
        }
        Ok(Compression { vlr })
    }

    fn layered(&self) -> bool {
        self.vlr.items().first().is_some_and(|i| i.version() >= 3)
    }

    /// The number of entries of the chunk table whose first 8 bytes are `head`. `points` points cannot
    /// need more, unless the table is wrong.
    pub fn entries(&self, head: &[u8], points: u64) -> Result<u64, LasError> {
        let size = if self.vlr.uses_variable_size_chunks() { 1 } else { u64::from(self.vlr.chunk_size()).max(1) };
        let entries = u64::from(u32_at(head, 4));
        if head.len() < 8 || entries > points.div_ceil(size) {
            return Err(bad(LasField::LazChunkTable));
        }
        Ok(entries)
    }

    /// Reads the chunk table from its bytes. The chunks start at `first`, end at or before `end`, and
    /// hold `points` points.
    pub fn table(&self, raw: &[u8], first: u64, end: u64, points: u64) -> Result<Vec<Chunk>, LasError> {
        let broken = || bad(LasField::LazChunkTable);
        self.entries(raw, points)?;
        let variable = self.vlr.uses_variable_size_chunks();
        let read = || ChunkTable::read(&mut Cursor::new(raw), variable);
        let table = catch_unwind(AssertUnwindSafe(read)).ok().and_then(Result::ok).ok_or_else(broken)?;
        let (mut at, mut left) = (first, points);
        let mut chunks = Vec::new();
        chunks.try_reserve_exact(table.len()).map_err(|_| broken())?;
        for (i, entry) in table.as_ref().iter().enumerate() {
            let chunk = i as u64;
            let holds = if variable { entry.point_count } else { left.min(self.vlr.chunk_size().into()) };
            let after = at.checked_add(entry.byte_count).filter(|a| *a <= end);
            let (Some(after), Some(rest)) = (after, left.checked_sub(holds)) else {
                return Err(LasError::MalformedChunk { chunk });
            };
            chunks.push(Chunk { at, bytes: entry.byte_count, points: holds });
            (at, left) = (after, rest);
        }
        if left > 0 {
            return Err(LasError::TruncatedFile { declared: points, actual: points - left, unit: CountUnit::Points });
        }
        Ok(chunks)
    }

    /// The records of a chunk, in `out`, whose length is that of the records it must hold.
    pub fn decompress(&self, chunk: u64, bytes: &[u8], out: &mut [u8]) -> Result<(), LasError> {
        let broken = || LasError::MalformedChunk { chunk };
        let record = usize::try_from(self.vlr.items_size()).map_err(|_| broken())?;
        if self.layered() {
            // After the first record comes the number of records.
            let count = bytes.get(record..record.saturating_add(4)).ok_or_else(broken)?;
            if u64::from(u32_at(count, 0)) != (out.len() / record.max(1)) as u64 {
                return Err(broken());
            }
        }
        let run = || {
            let input = Cursor::new(bytes);
            if self.layered() {
                self.fill(LayeredPointRecordDecompressor::new(input), out)
            } else {
                self.fill(SequentialPointRecordDecompressor::new(input), out)
            }
        };
        catch_unwind(AssertUnwindSafe(run)).ok().and_then(Result::ok).ok_or_else(broken)
    }

    fn fill<'b>(&self, mut codec: impl RecordDecompressor<Cursor<&'b [u8]>>, out: &mut [u8]) -> laz::Result<()> {
        codec.set_fields_from(self.vlr.items())?;
        codec.decompress_many(out)?;
        Ok(())
    }
}

/// Where the chunk table starts: the offset in front of the first chunk, or, when the writer could not
/// go back, the one in the last bytes of the point data.
pub(crate) fn table_start(in_front: &[u8], at_end: &[u8], first: u64, end: u64) -> Result<u64, LasError> {
    let (front, last) = (u64_at(in_front, 0), u64_at(at_end, 0));
    let inside = |s: &u64| *s >= first && s.saturating_add(8) <= end;
    if let Some(start) = [front, last].into_iter().find(inside) {
        return Ok(start);
    }
    match i64::try_from(front) {
        Ok(_) if front >= first => {
            Err(LasError::TruncatedFile { declared: front.saturating_add(8), actual: end, unit: CountUnit::Bytes })
        }
        _ => Err(bad(LasField::LazChunkTable)),
    }
}

/// The first byte of the first chunk of point data that starts at `data_start`.
pub(crate) fn first_chunk(data_start: u64) -> u64 {
    data_start.saturating_add(TABLE_OFFSET_LEN)
}

/// The record that describes the compression of `format` with `extra` extra bytes.
fn record(format: PointFormat, extra: u16) -> Result<(Vlr, LazVlr), LasError> {
    let broken = |_| bad(LasField::LazRecord);
    let vlr = LazVlrBuilder::default().with_point_format(format.id(), extra).map_err(broken)?;
    let vlr = vlr.with_fixed_chunk_size(CHUNK_POINTS).build();
    let mut payload = Vec::new();
    vlr.write_to(&mut payload).map_err(|e| LasError::io(&e, 0))?;
    let kept = Vlr::new(LazVlr::USER_ID.as_bytes(), LazVlr::RECORD_ID, LazVlr::DESCRIPTION.as_bytes(), payload)?;
    Ok((kept, vlr))
}

/// Writes a LAZ file in chunks of [`CHUNK_POINTS`], with the checks of [`LasWriter`]. The sink stands
/// at its start and can go back, because the place of the chunk table is only known at the end. EVLRs
/// are not written.
pub struct LazWriter<W: Write + Seek + Send + Sync + 'static> {
    /// Checks and encodes the records, in memory.
    records: LasWriter<Vec<u8>>,
    codec: LasZipCompressor<'static, W>,
}

impl<W: Write + Seek + Send + Sync + 'static> LazWriter<W> {
    /// Writes the header block and the VLRs, with the record that describes the compression.
    pub fn new(mut out: W, header: &LasHeader, vlrs: &[Vlr]) -> Result<Self, LasError> {
        let format = header.format().ok_or_else(|| bad(LasField::PointDataFormat))?;
        let extra = header.point_data_record_length.checked_sub(format.base_len());
        let (described, vlr) = record(format, extra.ok_or_else(|| bad(LasField::PointDataRecordLength))?)?;
        let mut vlrs: Vec<Vlr> = vlrs.iter().filter(|v| !is_laz(v)).cloned().collect();
        vlrs.push(described);
        let mut records = LasWriter::new(Vec::new(), header, &vlrs, &[], &[])?;
        let mut head = records.take_sink();
        if let Some(format) = head.get_mut(FORMAT_AT) {
            *format |= COMPRESSED_BIT;
        }
        out.write_all(&head).map_err(|e| LasError::io(&e, 0))?;
        let codec = LasZipCompressor::new(out, vlr).map_err(|_| bad(LasField::LazRecord))?;
        Ok(LazWriter { records, codec })
    }

    /// Compresses the batch's points. Refuses what [`LasWriter::write_batch`] refuses.
    pub fn write_batch(&mut self, batch: &RawPointBatch) -> Result<(), LasError> {
        self.records.write_batch(batch)?;
        let raw = self.records.take_sink();
        self.codec.compress_many(&raw).map_err(|e| LasError::io(&e, 0))
    }

    /// Checks the point count, writes the chunk table and flushes; returns the sink.
    pub fn finish(mut self) -> Result<W, LasError> {
        self.records.finish()?;
        self.codec.done().map_err(|e| LasError::io(&e, 0))?;
        let mut out = self.codec.into_inner();
        out.flush().map_err(|e| LasError::io(&e, 0))?;
        Ok(out)
    }
}
