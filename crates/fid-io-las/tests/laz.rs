//! Acceptance criteria of IO.CLOUD.LAS.LAZ. The files under `fixtures/io/cloud/las/laz` and the digests
//! of their records come from LASzip itself (`make_fixtures.py`), not from the codec under test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_las::{
    fuzz_options, read_slice, write_file, CountUnit, ExtraKind, LasError, LasField, LasHeader, LasReader, LazWriter,
    PointFormat, RawPointBatch, ReaderOptions, Vlr, CHUNK_POINTS, USER_LASF_SPEC,
};
use fid_io_reg::{LimitKind, LimitRequest, Limits, Principal};
use laz::laszip::ChunkTable;
use laz::LazVlr;
use std::io::Cursor;
use std::path::PathBuf;

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cloud/las/laz").join(name);
    std::fs::read(path).unwrap()
}

fn open(data: &[u8]) -> Result<LasReader<Cursor<&[u8]>>, LasError> {
    LasReader::open_laz(Cursor::new(data), ReaderOptions::default())
}

/// The records of a file as they stand in uncompressed LAS.
fn records(data: &[u8]) -> Result<Vec<u8>, LasError> {
    let plain = write_file(&open(data)?.into_file()?)?;
    Ok(plain[u32_at(&plain, 96) as usize..].to_vec())
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// Xorshift: enough to make records that no codec can guess.
struct Seeded(u64);
impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// `n` records of `format` as uncompressed LAS 1.4, half walking and half random, with `extra` bytes.
fn plain(format: u8, n: usize, extra: u16) -> Vec<u8> {
    let format = PointFormat::new(format).unwrap();
    let mut header = LasHeader::new(4, format, extra);
    header.point_count = n as u64;
    if !format.is_extended() {
        header.legacy_point_count = n as u32;
    }
    let vlrs = if extra == 0 { vec![] } else { vec![quality()] };
    let empty = RawPointBatch::with_capacity(format, &[], 0);
    assert!(empty.is_empty());
    let mut head = header.clone();
    head.point_count = 0;
    head.legacy_point_count = 0;
    let mut out = fid_io_las::LasWriter::new(Vec::new(), &head, &vlrs, &[], &[]).unwrap().finish().unwrap();
    out[247..255].copy_from_slice(&header.point_count.to_le_bytes());
    out[107..111].copy_from_slice(&header.legacy_point_count.to_le_bytes());
    let mut s = Seeded(0x9e37_79b9_7f4a_7c15);
    let mut at = [0i32; 3];
    for i in 0..n {
        let from = out.len();
        for v in &mut at {
            let step = s.next();
            *v = if i % 2 == 0 { v.wrapping_add((step % 64) as i32 - 32) } else { step as i32 };
            out.extend(v.to_le_bytes());
        }
        while out.len() < from + usize::from(header.point_data_record_length) {
            out.push(if i % 5 == 0 { s.next() as u8 } else { 7 });
        }
    }
    out
}

/// One 16-bit extra attribute.
fn quality() -> Vlr {
    let mut payload = vec![0u8; 192];
    payload[2] = 3;
    payload[4..11].copy_from_slice(b"quality");
    Vlr::new(USER_LASF_SPEC, 4, b"extra", payload).unwrap()
}

fn compress(data: &[u8], batch: usize) -> Vec<u8> {
    let options = ReaderOptions { batch_points: batch, ..ReaderOptions::default() };
    let mut from = LasReader::open_with(Cursor::new(data), options).unwrap();
    let mut to = LazWriter::new(Cursor::new(Vec::new()), from.header(), from.vlrs()).unwrap();
    while let Some(b) = from.next_batch().unwrap() {
        to.write_batch(&b).unwrap();
    }
    to.finish().unwrap().into_inner()
}

#[test]
fn ac1_a_million_records_come_back_byte_for_byte() {
    let data = plain(6, 1_000_000, 0);
    let packed = compress(&data, 65_536);
    assert!(packed.len() < data.len());
    assert!(records(&packed).unwrap() == data[u32_at(&data, 96) as usize..]);
    // The size of the batches is no part of the file.
    assert!(compress(&data, 33_333) == packed);
}

/// The formats 4, 5, 9 and 10 have a wave packet, whose reserved values the reader keeps too.
#[test]
fn every_point_format_comes_back_byte_for_byte() {
    for format in 0..=10 {
        for extra in [0, 2] {
            let data = plain(format, 3_000, extra);
            let back = records(&compress(&data, 1_000)).unwrap();
            assert!(back == data[u32_at(&data, 96) as usize..], "format {format}, {extra} extra bytes");
        }
    }
}

#[test]
fn files_of_laszip_give_the_records_that_laszip_was_given() {
    let list = String::from_utf8(fixture("expected.txt")).unwrap();
    assert_eq!(list.lines().count(), 6);
    for line in list.lines() {
        let [name, count, digest] = line.split(' ').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let data = fixture(name);
        let file = open(&data).unwrap();
        assert!(file.is_compressed());
        assert_eq!(file.point_count().to_string(), count, "{name}");
        assert_eq!(file.extra_layout().len(), 1, "{name}");
        assert_eq!(file.extra_layout()[0].kind, ExtraKind::U16);
        assert_eq!(fid_canon::digest_bytes(&records(&data).unwrap()).to_string(), format!("sha256:{digest}"), "{name}");
        // Without being asked, the reader of LAS still refuses the file.
        let field = LasField::PointDataFormat;
        assert_eq!(read_slice(&data, ReaderOptions::default()), Err(LasError::Malformed { field }));
    }
}

#[test]
fn ac3_a_chunk_outside_the_data_is_named() {
    assert_eq!(open(&fixture("bad_chunk_table.laz")).unwrap_err(), LasError::MalformedChunk { chunk: 2 });
}

/// A file whose chunk `cut` lost its last `lost` bytes, with a chunk table that agrees.
fn shortened(data: &[u8], cut: usize, lost: usize) -> Vec<u8> {
    let start = u32_at(data, 96) as usize;
    let mut record = &data[..start];
    while !record.starts_with(b"laszip encoded") {
        record = &record[1..];
    }
    let vlr = LazVlr::from_buffer(&record[52..]).unwrap();
    let mut from = Cursor::new(data);
    from.set_position(start as u64);
    let table = ChunkTable::read_from(&mut from, &vlr).unwrap();
    let (mut out, mut made) = (data[..start + 8].to_vec(), ChunkTable::default());
    let mut at = start + 8;
    for (i, entry) in table.as_ref().iter().enumerate() {
        let mut entry = *entry;
        let end = at + entry.byte_count as usize;
        if i == cut {
            entry.byte_count -= lost as u64;
        }
        out.extend(&data[at..at + entry.byte_count as usize]);
        made.push(entry);
        at = end;
    }
    let place = out.len() as u64;
    out[start..start + 8].copy_from_slice(&place.to_le_bytes());
    made.write_to(&mut out, &vlr).unwrap();
    out
}

#[test]
fn ac4_a_shortened_chunk_fails_after_the_chunks_before_it() {
    for name in ["chunks2.laz", "chunks6.laz"] {
        let data = fixture(name);
        assert_eq!(records(&shortened(&data, 9, 0)).unwrap(), records(&data).unwrap());
        let options = ReaderOptions { batch_points: CHUNK_POINTS as usize, ..ReaderOptions::default() };
        let cut = shortened(&data, 1, 100);
        let mut file = LasReader::open_laz(Cursor::new(&cut), options).unwrap();
        assert_eq!(file.next_batch().unwrap().unwrap().len(), CHUNK_POINTS as usize, "{name}");
        assert_eq!(file.next_batch().unwrap_err(), LasError::MalformedChunk { chunk: 1 }, "{name}");
        // A caller that goes on gets no point of the chunk either.
        assert_eq!(file.next_batch().unwrap_err(), LasError::MalformedChunk { chunk: 1 }, "{name}");
        let first = shortened(&data, 0, 100);
        assert_eq!(records(&first).unwrap_err(), LasError::MalformedChunk { chunk: 0 }, "{name}");
    }
}

#[test]
fn a_file_cut_short_says_so() {
    let data = fixture("format6.laz");
    let start = u32_at(&data, 96) as usize;
    let table = u64_at(&data, start);
    let cut = &data[..data.len() - 100];
    let unit = CountUnit::Bytes;
    assert_eq!(open(cut).unwrap_err(), LasError::TruncatedFile { declared: table + 8, actual: cut.len() as u64, unit });
    // More points than the chunks hold.
    let mut more = fixture("chunks6.laz");
    more[247..255].copy_from_slice(&200_000u64.to_le_bytes());
    let unit = CountUnit::Points;
    assert_eq!(open(&more).unwrap_err(), LasError::TruncatedFile { declared: 200_000, actual: 100_000, unit });
}

#[test]
fn unknown_compression_is_refused() {
    let data = fixture("format1.laz");
    let record = data.windows(14).position(|w| w == b"laszip encoded").unwrap() + 52;
    let changed = |at: usize, to: u8| {
        let mut d = data.clone();
        d[record + at] = to;
        open(&d).unwrap_err()
    };
    assert_eq!(changed(0, 1), LasError::LazCompressorUnsupported);
    assert_eq!(changed(0, 9), LasError::LazCompressorUnsupported);
    assert_eq!(changed(2, 1), LasError::LazCompressorUnsupported);
    // Items of another record than the header has.
    assert_eq!(changed(34, 8), LasError::Malformed { field: LasField::LazRecord });
    let mut unnamed = data.clone();
    unnamed[record - 52] = b'L';
    assert_eq!(open(&unnamed).unwrap_err(), LasError::Malformed { field: LasField::LazRecord });
}

/// The writer of a stream cannot go back, and leaves the place of the table at the end.
#[test]
fn the_place_of_the_table_may_stand_at_the_end() {
    let mut data = fixture("format6.laz");
    let start = u32_at(&data, 96) as usize;
    let place = data[start..start + 8].to_vec();
    data[start..start + 8].copy_from_slice(&(-1i64).to_le_bytes());
    assert_eq!(open(&data).unwrap_err(), LasError::Malformed { field: LasField::LazChunkTable });
    data.extend(place);
    assert_eq!(records(&data).unwrap(), records(&fixture("format6.laz")).unwrap());
}

#[test]
fn memory_is_that_of_one_chunk() {
    let data = compress(&plain(6, 1_000_000, 0), 65_536);
    let chunk = u64::from(CHUNK_POINTS) * 30;
    let read = |alloc: u64| {
        let limits = Limits::resolve(Principal::Script, &LimitRequest::default().alloc(alloc)).unwrap();
        let options = ReaderOptions { limits, batch_points: 1_000, ..ReaderOptions::default() };
        let mut file = LasReader::open_laz(Cursor::new(&data), options)?;
        let mut n = 0;
        while let Some(b) = file.next_batch()? {
            n += b.len();
        }
        Ok(n)
    };
    // A twelfth of the points; the packed and the plain bytes of one chunk are in it.
    assert_eq!(read(chunk * 5 / 2), Ok(1_000_000));
    let e: LasError = read(chunk).unwrap_err();
    assert!(matches!(e, LasError::LimitExceeded { limit: LimitKind::Alloc, .. }), "{e:?}");
}

/// Damaged files end in an error or in points, not in a panic and not in much memory.
#[test]
fn damaged_files_do_not_crash() {
    let mut s = Seeded(77);
    for name in ["format1.laz", "format3.laz", "format6.laz", "format8.laz"] {
        let data = fixture(name);
        let start = u32_at(&data, 96) as usize;
        for round in 0..1_500 {
            let mut d = data.clone();
            let from = if round % 3 == 0 { 90 } else { start };
            for _ in 0..=s.next() % 4 {
                let at = from + (s.next() as usize) % (d.len() - from);
                d[at] = s.next() as u8;
            }
            if round % 7 == 0 {
                d.truncate(start + (s.next() as usize) % (d.len() - start));
            }
            if let Ok(mut file) = LasReader::open_laz(Cursor::new(&d), fuzz_options()) {
                let mut read = 0;
                while let Ok(Some(b)) = file.next_batch() {
                    read += b.len() as u64;
                }
                assert!(read <= file.point_count());
            }
        }
    }
}

/// What a file of a stranger may be: cut anywhere, a chunk table that is wrong or points elsewhere, counts that
/// no file holds, noise, and 10,000 random changes. Each is an answer, with the limits of a person's import, in
/// bounded memory.
#[test]
fn hostile_files_end_in_an_answer_and_little_memory() {
    let mut s = Seeded(2_026);
    let mut answers = [0u32; 2];
    let mut read = |d: &[u8]| {
        let whole = LasReader::open_laz(Cursor::new(d), ReaderOptions::default()).and_then(|mut file| {
            let mut n = 0;
            while let Some(b) = file.next_batch()? {
                n += b.len() as u64;
            }
            assert!(n <= file.point_count());
            Ok(n)
        });
        answers[usize::from(whole.is_err())] += 1;
        whole
    };
    for name in ["format1.laz", "format3.laz", "format6.laz", "format8.laz", "chunks2.laz", "chunks6.laz"] {
        let data = fixture(name);
        let start = u32_at(&data, 96) as usize;
        let table = u64_at(&data, start) as usize;
        let record = data.windows(14).position(|w| w == b"laszip encoded").unwrap() + 52;
        for i in 0..=100 {
            let cut = data.len() * i / 101;
            assert!(read(&data[..cut]).is_err(), "{name} cut at {cut}");
        }
        let mut put = |at: usize, bytes: &[u8]| {
            let mut d = data.clone();
            d[at..at + bytes.len()].copy_from_slice(bytes);
            let _ = read(&d);
        };
        // Where the table is, how many chunks it names, and what it says about them.
        for place in [0, 1, start as u64, start as u64 + 8, table as u64 - 1, data.len() as u64, 1 << 62, u64::MAX] {
            put(start, &place.to_le_bytes());
        }
        for n in [0, 1, 1 << 20, 1 << 31, u32::MAX] {
            put(table + 4, &n.to_le_bytes());
            // The points of a chunk.
            put(record + 12, &n.to_le_bytes());
            put(107, &n.to_le_bytes());
        }
        if data[25] == 4 {
            for n in [0, 1 << 32, 1 << 40, u64::MAX] {
                put(247, &n.to_le_bytes());
            }
        }
        for _ in 0..50 {
            let noise = |s: &mut Seeded, n: usize| (0..n).map(|_| s.next() as u8).collect::<Vec<_>>();
            let _ = read(&[&data[..table + 8], &noise(&mut s, data.len() - table - 8)].concat());
            let _ = read(&[&data[..start], &noise(&mut s, data.len() - start)].concat());
            let _ = read(&[&data[..start + 8], &noise(&mut s, table - start - 8), &data[table..]].concat());
            let _ = read(&noise(&mut s, 5_000));
        }
    }
    for round in 0..10_000 {
        let name = ["format1.laz", "format3.laz", "format6.laz", "format8.laz"][round % 4];
        let mut d = fixture(name);
        let start = u32_at(&d, 96) as usize;
        let from = if round % 3 == 0 { 0 } else { start };
        for _ in 0..=s.next() % 6 {
            let at = from + (s.next() as usize) % (d.len() - from);
            d[at] = s.next() as u8;
        }
        let _ = read(&d);
    }
    println!("points {}, refused {}", answers[0], answers[1]);
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    if let Some(peak) = status.lines().find(|l| l.starts_with("VmHWM")) {
        println!("{peak}");
        let kib: u64 = peak.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert!(kib < 256 << 10, "{peak}");
    }
}
