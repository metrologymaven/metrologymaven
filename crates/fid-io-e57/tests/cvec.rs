//! Acceptance criteria of spec node IO.CLOUD.E57.CVEC (AC-1 .. AC-4, AC-6; AC-5 is in
//! `cvec_memory.rs`) and the requirements behind them. Fixture files and every expected
//! outcome or value come from the independent stdlib Python reference
//! `fixtures/io/cloud/e57/cvec/make_fixtures.py`; none is produced by this crate. Sections
//! built by hand in this file are labelled from the leaf's rules.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_e57::cvec::{
    required_buffer_bytes, scaled_value, CvecError, CvecOptions, CvecReader, CvecWriter, FieldColumn, FieldPrecision,
    LogicalSource, PacketCounts, RecordBatch, ScaledColumn, SliceSource, BATCH_RECORDS, DEFAULT_BUFFER_BUDGET,
};
use fid_io_e57::xml::{read_section, FieldDesc, FieldKind, Key, Precision, ScanDesc, SectionRef, XmlText};
use fid_io_e57::{LogicalReader, LogicalWriter, PhysError};
use fid_io_reg::{Budget, LimitKind, LimitRequest, Principal};
use std::cell::Cell;
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cloud/e57/cvec").join(name)
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

fn text(name: &str) -> String {
    String::from_utf8(read(name)).unwrap()
}

fn budget() -> Budget {
    Budget::new(Principal::Human, &LimitRequest::default()).unwrap()
}

/// The first scan of an E57 file held in memory.
fn first_scan(file: &[u8]) -> ScanDesc {
    let mut r = LogicalReader::open(Cursor::new(file.to_vec())).unwrap();
    read_section(&mut r, budget()).unwrap().scans()[0].clone()
}

/// Opens a fixture's first scan and drains it: every batch, or the first error.
fn drain_fixture(name: &str) -> (ScanDesc, Result<Vec<RecordBatch>, CvecError>) {
    let file = read(name);
    let scan = first_scan(&file);
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let out = CvecReader::open_scan(&mut r, &scan, CvecOptions::default()).and_then(|mut c| drain(&mut c));
    (scan, out)
}

fn drain<S: LogicalSource>(c: &mut CvecReader<'_, S>) -> Result<Vec<RecordBatch>, CvecError> {
    let mut out = Vec::new();
    while let Some(b) = c.next_batch()? {
        out.push(b);
    }
    Ok(out)
}

/// One line per record, in the Python reference's notation.
fn rows(batches: &[RecordBatch]) -> Vec<String> {
    let mut out = Vec::new();
    for b in batches {
        for r in 0..b.len() {
            let cells: Vec<String> = b
                .fields
                .iter()
                .map(|c| match c {
                    FieldColumn::F64(v) => format!("{:016x}", v[r].to_bits()),
                    FieldColumn::F32(v) => format!("{:08x}", v[r].to_bits()),
                    FieldColumn::I64(v) => v[r].to_string(),
                    FieldColumn::Scaled(s) => format!("{}:{:016x}", s.raw()[r], s.values()[r].to_bits()),
                })
                .collect();
            out.push(cells.join(" "));
        }
    }
    out
}

fn dash<T: ToString>(v: Option<T>) -> String {
    v.map_or("-".to_string(), |v| v.to_string())
}

fn outcome(name: &str, res: &Result<Vec<RecordBatch>, CvecError>) -> String {
    match res {
        Ok(b) => format!("{name} ok records={}", b.iter().map(RecordBatch::len).sum::<usize>()),
        Err(CvecError::LimitExceeded { required, .. }) => format!("{name} limit_exceeded required={required}"),
        Err(CvecError::Malformed { packet, field, record, reason, .. }) => format!(
            "{name} malformed packet={} field={} record={} reason={reason}",
            dash(*packet),
            dash(*field),
            dash(*record)
        ),
        Err(e) => format!("{name} unexpected {e}"),
    }
}

// ---- every fixture against the reference outcome ---------------------------------------------

#[test]
fn every_fixture_matches_the_reference_outcome() {
    let cases = text("cases.txt");
    let mut checked = 0;
    for line in cases.lines().filter(|l| !l.starts_with('#')) {
        let name = line.split(' ').next().unwrap();
        let (scan, res) = drain_fixture(name);
        assert_eq!(outcome(name, &res), line);
        if let Ok(b) = &res {
            if scan.points.records > 0 {
                let stem = name.rsplit_once('.').unwrap().0;
                let want = text(&format!("{stem}.expected"));
                assert_eq!(rows(b), want.lines().collect::<Vec<_>>(), "{name}");
            }
        }
        if let Err(CvecError::Malformed { offset, .. }) = &res {
            assert_eq!(*offset, scan.points.offset, "{name}: the error names the section offset");
        }
        checked += 1;
    }
    assert_eq!(checked, 39);
}

#[test]
fn mixed_fixture_reports_fields_and_packets() {
    let file = read("ok_mixed.e57");
    let scan = first_scan(&file);
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let c = CvecReader::open_scan(&mut r, &scan, CvecOptions::default()).unwrap();
    assert_eq!(c.packet_counts(), PacketCounts { data: 3, index: 1, empty: 1 });
    assert_eq!(c.records(), 150);
    let p: Vec<FieldPrecision> = c.fields().iter().map(|f| f.precision()).collect();
    assert_eq!(
        p,
        [
            FieldPrecision::F64,
            FieldPrecision::F32,
            FieldPrecision::Scaled { scale: 1e-4 },
            FieldPrecision::Integer,
            FieldPrecision::Integer,
            FieldPrecision::Integer,
            FieldPrecision::Integer,
            FieldPrecision::Integer
        ]
    );
    let bits: Vec<u32> = c.fields().iter().map(|f| f.bits_per_record()).collect();
    assert_eq!(bits, [64, 32, 21, 8, 10, 0, 64, 1]);
    assert_eq!(c.fields()[6].range(), Some((i64::MIN, i64::MAX)), "absent limits take the full range");
    assert_eq!(c.fields()[2].scale_offset(), Some((1e-4, 2.5)));
    assert_eq!(c.fields()[0].scale_offset(), None);
    assert_eq!(c.fields()[0].range(), None);
    assert_eq!(c.fields()[3].name(), &Key::new("colorRed"));
    assert_eq!(c.budget_bytes(), DEFAULT_BUFFER_BUDGET);
    assert_eq!(c.required_bytes(), required_buffer_bytes(c.fields()));
}

// ---- AC-1 and REQ-001/REQ-005: encode -> decode is bit-identical --------------------------------

/// SplitMix64, so the data is seeded and repeatable.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn float(name: &str, precision: Option<Precision>) -> FieldDesc {
    FieldDesc { name: Key::new(name), kind: FieldKind::Float { precision, minimum: None, maximum: None } }
}

fn int(name: &str, minimum: Option<i64>, maximum: Option<i64>) -> FieldDesc {
    FieldDesc { name: Key::new(name), kind: FieldKind::Integer { minimum, maximum } }
}

fn scaled(name: &str, minimum: i64, maximum: i64, scale: f64, offset: f64) -> FieldDesc {
    FieldDesc {
        name: Key::new(name),
        kind: FieldKind::ScaledInteger {
            minimum: Some(minimum),
            maximum: Some(maximum),
            scale: Some(scale),
            offset: Some(offset),
        },
    }
}

/// Writes one section (records given as batches) and a placeholder XML section; returns the
/// file and the section reference.
fn write_file(prototype: &[FieldDesc], batches: &[RecordBatch], page_size: u64) -> (Vec<u8>, SectionRef) {
    let records = batches.iter().map(|b| b.len() as u64).sum();
    let mut w = LogicalWriter::new(Cursor::new(Vec::new()), page_size).unwrap();
    w.append(&[0x5A; 13]).unwrap();
    let mut cw = CvecWriter::new(&mut w, prototype, records).unwrap();
    for b in batches {
        cw.push(b).unwrap();
    }
    assert_eq!(cw.records_written(), records);
    assert_eq!(cw.fields().len(), prototype.len());
    let sref = cw.finish().unwrap();
    let xml_at = w.physical_position().unwrap();
    let xml = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<placeholder/>\n";
    w.append(xml).unwrap();
    let (cur, _) = w.finish(xml_at, xml.len() as u64).unwrap();
    (cur.into_inner(), sref)
}

fn read_file(file: Vec<u8>, sref: SectionRef, prototype: &[FieldDesc]) -> (Vec<RecordBatch>, PacketCounts, u64) {
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let mut c = CvecReader::open(&mut r, sref, prototype, CvecOptions::default()).unwrap();
    let b = drain(&mut c).unwrap();
    assert_eq!(c.records_decoded(), sref.records);
    assert!(c.peak_buffer_bytes() <= c.required_bytes());
    assert!(c.peak_buffer_bytes() > 0 || sref.records == 0);
    (b, c.packet_counts(), c.peak_buffer_bytes())
}

/// Concatenates the batches column by column (one batch).
fn concat(batches: &[RecordBatch]) -> RecordBatch {
    let mut out: Vec<FieldColumn> = Vec::new();
    for b in batches {
        if out.is_empty() {
            out = b.fields.clone();
            continue;
        }
        for (o, c) in out.iter_mut().zip(b.fields.iter()) {
            match (o, c) {
                (FieldColumn::F64(a), FieldColumn::F64(b)) => a.extend_from_slice(b),
                (FieldColumn::F32(a), FieldColumn::F32(b)) => a.extend_from_slice(b),
                (FieldColumn::I64(a), FieldColumn::I64(b)) => a.extend_from_slice(b),
                (FieldColumn::Scaled(a), FieldColumn::Scaled(b)) => {
                    let mut raw = a.raw().to_vec();
                    raw.extend_from_slice(b.raw());
                    *a = ScaledColumn::new(raw, a.scale(), a.offset()).unwrap();
                }
                _ => panic!("column kinds differ"),
            }
        }
    }
    RecordBatch { fields: out }
}

/// Bitwise equality of two batches (NaN payloads and signed zeros included).
fn assert_bit_identical(a: &RecordBatch, b: &RecordBatch) {
    assert_eq!(a.fields.len(), b.fields.len());
    for (i, (x, y)) in a.fields.iter().zip(b.fields.iter()).enumerate() {
        match (x, y) {
            (FieldColumn::F64(x), FieldColumn::F64(y)) => {
                assert!(x.len() == y.len() && x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits()), "field {i}")
            }
            (FieldColumn::F32(x), FieldColumn::F32(y)) => {
                assert!(x.len() == y.len() && x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits()), "field {i}")
            }
            (FieldColumn::I64(x), FieldColumn::I64(y)) => assert_eq!(x, y, "field {i}"),
            (FieldColumn::Scaled(x), FieldColumn::Scaled(y)) => {
                assert_eq!(x.raw(), y.raw(), "field {i}");
                assert!(x.values().iter().zip(y.values()).all(|(p, q)| p.to_bits() == q.to_bits()), "field {i}");
                assert_eq!(x.scale().to_bits(), y.scale().to_bits());
                assert_eq!(x.offset().to_bits(), y.offset().to_bits());
            }
            _ => panic!("field {i}: column kinds differ"),
        }
    }
}

#[test]
fn ac1_one_million_records_round_trip_bit_identical() {
    let n = 1_000_000usize;
    let proto = [
        float("cartesianX", Some(Precision::Double)),
        float("cartesianY", None),
        float("cartesianZ", Some(Precision::Double)),
        float("intensity", Some(Precision::Single)),
        int("colorRed", Some(0), Some(255)),
        int("colorGreen", Some(0), Some(255)),
        int("colorBlue", Some(0), Some(255)),
    ];
    let mut g = SplitMix(2807);
    let mut cols: [Vec<f64>; 3] = [Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n)];
    let mut inten = Vec::with_capacity(n);
    let mut rgb: [Vec<i64>; 3] = [Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n)];
    for k in 0..n {
        for c in cols.iter_mut() {
            // Any bit pattern: NaN payloads, infinities, subnormals and signed zeros included.
            c.push(f64::from_bits(g.next()));
        }
        inten.push(f32::from_bits((g.next() >> 32) as u32));
        for c in rgb.iter_mut() {
            c.push((g.next() >> 56) as i64);
        }
        if k == 0 {
            cols[0][0] = -0.0;
            cols[1][0] = f64::from_bits(0x7FF0_0000_0000_0001);
            inten[0] = f32::from_bits(0xFFC0_0001);
        }
    }
    let [x, y, z] = cols;
    let [r, gr, b] = rgb;
    let all = RecordBatch {
        fields: vec![
            FieldColumn::F64(x),
            FieldColumn::F64(y),
            FieldColumn::F64(z),
            FieldColumn::F32(inten),
            FieldColumn::I64(r),
            FieldColumn::I64(gr),
            FieldColumn::I64(b),
        ],
    };
    // Pushed in uneven pieces so packets and batches do not line up with the pushes.
    let mut pieces = Vec::new();
    let mut from = 0usize;
    for len in [1usize, 63, 65_537, 300_001].iter().cycle() {
        if from >= n {
            break;
        }
        let to = (from + len).min(n);
        pieces.push(slice(&all, from, to));
        from = to;
    }
    let (file, sref) = write_file(&proto, &pieces, 1024);
    assert_eq!(sref.records, n as u64);
    let (got, counts, _) = read_file(file, sref, &proto);
    assert!(got.iter().all(|b| b.len() <= BATCH_RECORDS));
    assert_eq!(got.len(), n.div_ceil(BATCH_RECORDS));
    assert_eq!(counts.index, 0);
    assert_eq!(counts.empty, 0);
    assert!(counts.data > 1);
    assert_bit_identical(&concat(&got), &all);
}

fn slice(b: &RecordBatch, from: usize, to: usize) -> RecordBatch {
    RecordBatch {
        fields: b
            .fields
            .iter()
            .map(|c| match c {
                FieldColumn::F64(v) => FieldColumn::F64(v[from..to].to_vec()),
                FieldColumn::F32(v) => FieldColumn::F32(v[from..to].to_vec()),
                FieldColumn::I64(v) => FieldColumn::I64(v[from..to].to_vec()),
                FieldColumn::Scaled(s) => {
                    FieldColumn::Scaled(ScaledColumn::new(s.raw()[from..to].to_vec(), s.scale(), s.offset()).unwrap())
                }
            })
            .collect(),
    }
}

#[test]
fn req005_every_field_kind_round_trips() {
    let n = BATCH_RECORDS + 4_465;
    let proto = [
        float("cartesianX", None),
        float("intensity", Some(Precision::Single)),
        int("timeStamp", None, None),
        int("columnIndex", Some(-9), Some(-9)),
        int("rowIndex", Some(-3), Some(1000)),
        int("cartesianInvalidState", Some(0), Some(1)),
        int("wide", Some(i64::MIN), Some(i64::MAX - 1)),
        scaled("sphericalRange", -(1 << 40), 1 << 40, 1e-4, 2.5),
        scaled("sphericalAzimuth", i64::MIN, i64::MAX, f64::from_bits(1), -0.0),
    ];
    let mut g = SplitMix(57);
    let x = (0..n).map(|_| f64::from_bits(g.next())).collect();
    let inten = (0..n).map(|_| f32::from_bits(g.next() as u32)).collect();
    let time = (0..n).map(|_| g.next() as i64).collect();
    let row = (0..n).map(|_| (g.next() % 1004) as i64 - 3).collect();
    let flag = (0..n).map(|_| (g.next() & 1) as i64).collect();
    let wide = (0..n).map(|k| if k % 2 == 0 { i64::MIN } else { i64::MAX - 1 }).collect();
    let range: Vec<i64> = (0..n).map(|_| (g.next() % (1 << 41)) as i64 - (1 << 40)).collect();
    let azimuth: Vec<i64> = (0..n).map(|_| g.next() as i64).collect();
    let all = RecordBatch {
        fields: vec![
            FieldColumn::F64(x),
            FieldColumn::F32(inten),
            FieldColumn::I64(time),
            FieldColumn::I64(vec![-9; n]),
            FieldColumn::I64(row),
            FieldColumn::I64(flag),
            FieldColumn::I64(wide),
            FieldColumn::Scaled(ScaledColumn::new(range, 1e-4, 2.5).unwrap()),
            FieldColumn::Scaled(ScaledColumn::new(azimuth, f64::from_bits(1), -0.0).unwrap()),
        ],
    };
    let pieces = [slice(&all, 0, 1000), slice(&all, 1000, n)];
    for page in [64u64, 1024, 1 << 20] {
        let (file, sref) = write_file(&proto, &pieces, page);
        let (got, counts, _) = read_file(file, sref, &proto);
        assert_eq!(got.len(), 2);
        assert!(counts.data >= 2);
        assert_bit_identical(&concat(&got), &all);
    }
}

#[test]
fn zero_width_and_empty_sections_round_trip() {
    let proto = [int("columnIndex", Some(4), Some(4))];
    let batch = RecordBatch { fields: vec![FieldColumn::I64(vec![4; 70_000])] };
    let (file, sref) = write_file(&proto, std::slice::from_ref(&batch), 1024);
    let (got, counts, _) = read_file(file, sref, &proto);
    assert_eq!(counts, PacketCounts::default(), "zero-width fields need no packets");
    assert_bit_identical(&concat(&got), &batch);
    let (file, sref) = write_file(&[float("x", None)], &[], 1024);
    assert_eq!(sref.records, 0);
    let (got, counts, peak) = read_file(file, sref, &[float("x", None)]);
    assert!(got.is_empty());
    assert_eq!(counts, PacketCounts::default());
    assert_eq!(peak, 0);
}

#[test]
fn writer_packets_hold_a_multiple_of_64_records() {
    // One f64 field: 64 records take 512 bytes, and (65,536 - 8) / 512 = 127 groups fit, so
    // a full packet holds 8,128 records (65,024 bytes, packet length 65,032).
    let proto = [float("x", None)];
    let n = 3 * 8_128 + 5;
    let batch = RecordBatch { fields: vec![FieldColumn::F64((0..n).map(|k| k as f64).collect())] };
    let (file, sref) = write_file(&proto, std::slice::from_ref(&batch), 1024);
    let (_, counts, _) = read_file(file.clone(), sref, &proto);
    assert_eq!(counts.data, 4);
    // The first packet's header, read through the physical layer: type 1, length 65536.
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let start = r.layout().logical_of(sref.offset).unwrap();
    let mut h = [0u8; 10];
    r.read_at(start + 32, &mut h).unwrap();
    assert_eq!(h, [1, 0, 0x07, 0xFE, 1, 0, 0x00, 0xFE, 0, 0]);
}

// ---- AC-2 and REQ-002: scaled integers, one rounding, precision reported ------------------------

fn f64_hex(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

#[test]
fn ac2_scaled_fixture_values_and_precision() {
    let (scan, res) = drain_fixture("scaled.e57");
    let batches = res.unwrap();
    assert_eq!(rows(&batches), text("scaled.expected").lines().collect::<Vec<_>>());
    let file = read("scaled.e57");
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let c = CvecReader::open_scan(&mut r, &scan, CvecOptions::default()).unwrap();
    assert_eq!(c.fields()[0].precision(), FieldPrecision::Scaled { scale: 1e-4 });
    assert_eq!(c.fields()[0].scale_offset(), Some((1e-4, 0.0)));
    assert_eq!(c.fields()[0].range(), Some((-(1 << 20), 1 << 20)));
    let FieldColumn::Scaled(col) = &batches[0].fields[0] else { panic!("scaled column") };
    assert_eq!(col.raw()[0], -(1 << 20));
    assert_eq!(col.raw()[1], 1 << 20);
    assert_eq!(col.values()[1].to_bits(), 0x405a_36e2_eb1c_432d, "1e-4 * 2^20 rounded once");
}

#[test]
fn scaled_value_matches_the_exact_reference() {
    let cases = text("scaled_cases.txt");
    let mut checked = 0;
    let mut differ = 0;
    for line in cases.lines().filter(|l| !l.starts_with('#')) {
        let t: Vec<&str> = line.split(' ').collect();
        let (s, o, raw) = (f64_hex(t[0]), f64_hex(t[1]), t[2].parse::<i64>().unwrap());
        let got = scaled_value(s, o, raw).map(f64::to_bits);
        let want = (t[3] != "none").then(|| u64::from_str_radix(t[3], 16).unwrap());
        assert_eq!(got, want, "{line}");
        // The same sum rounded twice (raw to binary64, the product, then the sum).
        let twice = o + s * raw as f64;
        if want.is_some_and(|w| w != twice.to_bits()) {
            differ += 1;
        }
        checked += 1;
    }
    assert_eq!(checked, 400);
    assert_eq!(differ, 41, "finite cases where one rounding and two roundings differ");
}

#[test]
fn negative_scale_reports_its_magnitude_as_precision() {
    let proto = [scaled("s", 0, 3, -0.25, 1.0)];
    let bytes = section_bytes(&[data_packet(&[&[0b1110_0100]])], 0);
    let mut src = SliceSource::new(&bytes);
    let mut c =
        CvecReader::open(&mut src, SectionRef { offset: 48, records: 4 }, &proto, CvecOptions::default()).unwrap();
    assert_eq!(c.fields()[0].precision(), FieldPrecision::Scaled { scale: 0.25 });
    assert_eq!(c.fields()[0].scale_offset(), Some((-0.25, 1.0)), "the signed scale stays available");
    let b = drain(&mut c).unwrap();
    let FieldColumn::Scaled(col) = &b[0].fields[0] else { panic!("scaled column") };
    assert_eq!(col.values(), [1.0, 0.75, 0.5, 0.25]);
}

#[test]
fn scaled_column_refusals() {
    let e = ScaledColumn::new(vec![1], 0.0, 0.0).unwrap_err();
    assert_eq!(e, CvecError::InvalidInput { field: None, record: None, reason: "field_scale" });
    assert_eq!(ScaledColumn::new(vec![1], f64::NAN, 0.0).unwrap_err().reason(), Some("field_scale"));
    assert_eq!(ScaledColumn::new(vec![1], 1.0, f64::INFINITY).unwrap_err().reason(), Some("field_offset"));
    let e = ScaledColumn::new(vec![0, 1, 2], 1e308, 0.0).unwrap_err();
    assert_eq!(e, CvecError::InvalidInput { field: None, record: Some(2), reason: "scaled_value_not_finite" });
    assert_eq!(e.code(), "invalid_input");
    let c = ScaledColumn::new(vec![3], 0.5, 1.0).unwrap();
    assert_eq!((c.values()[0], c.scale(), c.offset()), (2.5, 0.5, 1.0));
}

// ---- AC-3, AC-4 and REQ-003/REQ-004: error paths ---------------------------------------------------

#[test]
fn ac3_short_packet_names_packet_3() {
    let (scan, res) = drain_fixture("short_packet.bin");
    let e = res.unwrap_err();
    assert_eq!(e.code(), "malformed");
    assert_eq!(
        e,
        CvecError::Malformed {
            offset: scan.points.offset,
            packet: Some(3),
            field: None,
            record: None,
            reason: "bytestream_past_packet"
        }
    );
}

#[test]
fn ac4_integer_above_its_maximum() {
    let (_, res) = drain_fixture("value_out_of_range.e57");
    let e = res.unwrap_err();
    assert_eq!(e.reason(), Some("value_out_of_range"));
    assert!(matches!(e, CvecError::Malformed { field: Some(1), record: Some(9), packet: Some(0), .. }), "{e:?}");
}

#[test]
fn an_error_is_returned_again_on_every_later_call() {
    let file = read("value_out_of_range.e57");
    let scan = first_scan(&file);
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let mut c = CvecReader::open_scan(&mut r, &scan, CvecOptions::default()).unwrap();
    let first = c.next_batch().unwrap_err();
    assert_eq!(c.next_batch().unwrap_err(), first);
    assert_eq!(c.next_batch().unwrap_err(), first);
    assert_eq!(c.records_decoded(), 0);
}

#[test]
fn a_damaged_page_is_the_physical_layers_error() {
    let mut file = read("ok_mixed.e57");
    let scan = first_scan(&file);
    // Page 1 holds field 0's bytes inside data packet 0; flip one payload byte there. The
    // checks at open read packet headers and padding only, so decoding meets the page.
    file[256 + 10] ^= 0x20;
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let mut c = CvecReader::open_scan(&mut r, &scan, CvecOptions::default()).unwrap();
    let e = c.next_batch().unwrap_err();
    assert_eq!(e, CvecError::Phys(PhysError::ChecksumMismatch { offset: 256 }));
    assert_eq!(e.code(), "checksum_mismatch");
    assert_eq!(e.reason(), None);
}

/// A hand-built section at logical offset 48 of an in-memory stream.
fn section_bytes(packets: &[Vec<u8>], index_physical: u64) -> Vec<u8> {
    let body: Vec<u8> = packets.concat();
    let mut out = vec![0u8; 48];
    out.push(1);
    out.extend_from_slice(&[0; 7]);
    out.extend_from_slice(&(32 + body.len() as u64).to_le_bytes());
    out.extend_from_slice(&80u64.to_le_bytes());
    out.extend_from_slice(&index_physical.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn data_packet(buffers: &[&[u8]]) -> Vec<u8> {
    let used = 6 + 2 * buffers.len() + buffers.iter().map(|b| b.len()).sum::<usize>();
    let len = used.next_multiple_of(4);
    let mut p = vec![1u8, 0];
    p.extend_from_slice(&((len - 1) as u16).to_le_bytes());
    p.extend_from_slice(&(buffers.len() as u16).to_le_bytes());
    for b in buffers {
        p.extend_from_slice(&(b.len() as u16).to_le_bytes());
    }
    for b in buffers {
        p.extend_from_slice(b);
    }
    p.resize(len, 0);
    p
}

fn decode_slice(bytes: &[u8], records: u64, proto: &[FieldDesc]) -> Result<Vec<RecordBatch>, CvecError> {
    let mut src = SliceSource::new(bytes);
    let mut c = CvecReader::open(&mut src, SectionRef { offset: 48, records }, proto, CvecOptions::default())?;
    drain(&mut c)
}

#[test]
fn errors_are_reported_lowest_field_first_then_lowest_record() {
    // Two 3-bit fields with maximum 5, 8 records each (24 bits = 3 bytes, word 8). Field 0 is
    // out of range at record 6, field 1 at record 2: field 0's error is reported, although a
    // record-major decoder would meet field 1's first.
    let pack = |vals: [u8; 8]| -> Vec<u8> {
        let mut acc = 0u32;
        for (k, v) in vals.iter().enumerate() {
            acc |= u32::from(*v) << (3 * k);
        }
        acc.to_le_bytes()[..3].to_vec()
    };
    let a = pack([0, 1, 2, 3, 4, 5, 7, 0]);
    let b = pack([0, 1, 6, 3, 4, 5, 0, 0]);
    let proto = [int("a", Some(0), Some(5)), int("b", Some(0), Some(5))];
    let bytes = section_bytes(&[data_packet(&[&a, &b])], 0);
    let e = decode_slice(&bytes, 8, &proto).unwrap_err();
    assert!(matches!(e, CvecError::Malformed { field: Some(0), record: Some(6), packet: Some(0), .. }), "{e:?}");
    // With field 0 fixed, field 1's record 2 is reported.
    let a = pack([0, 1, 2, 3, 4, 5, 5, 0]);
    let bytes = section_bytes(&[data_packet(&[&a, &b])], 0);
    let e = decode_slice(&bytes, 8, &proto).unwrap_err();
    assert!(matches!(e, CvecError::Malformed { field: Some(1), record: Some(2), .. }), "{e:?}");
    // Values above the maximum are refused only when the width allows them: 0..=7 fits 3 bits.
    let proto7 = [int("a", Some(0), Some(7)), int("b", Some(0), Some(7))];
    assert_eq!(rows(&decode_slice(&bytes, 8, &proto7).unwrap())[2], "2 6");
}

#[test]
fn value_at_the_range_boundaries_is_accepted() {
    // Field minimum -2, maximum 5 (span 7, 3 bits): stored 0 is -2 and stored 7 is 5.
    let proto = [int("a", Some(-2), Some(5))];
    let bytes = section_bytes(&[data_packet(&[&[0b0011_1000]])], 0);
    let b = decode_slice(&bytes, 2, &proto).unwrap();
    assert_eq!(rows(&b), ["-2", "5"]);
    // Span 6 (minimum -1): stored 7 would be 6 > 5.
    let proto = [int("a", Some(-1), Some(5))];
    let e = decode_slice(&bytes, 2, &proto).unwrap_err();
    assert!(matches!(e, CvecError::Malformed { record: Some(1), reason: "value_out_of_range", .. }));
    // A scaled raw value above its maximum is refused the same way.
    let proto = [scaled("s", -1, 5, 0.5, 0.0)];
    let e = decode_slice(&bytes, 2, &proto).unwrap_err();
    assert!(matches!(e, CvecError::Malformed { record: Some(1), reason: "value_out_of_range", .. }));
}

#[test]
fn prototype_refusals_name_the_field() {
    let bytes = section_bytes(&[], 0);
    let cases: [(Vec<FieldDesc>, Option<usize>, &str); 6] = [
        (vec![], None, "prototype_empty"),
        (vec![float("x", None), int("i", Some(3), Some(2))], Some(1), "field_min_gt_max"),
        (vec![scaled("s", 2, 1, 1.0, 0.0)], Some(0), "field_min_gt_max"),
        (vec![float("x", None), scaled("s", 0, 1, 0.0, 0.0)], Some(1), "field_scale"),
        (vec![scaled("s", 0, 1, f64::INFINITY, 0.0)], Some(0), "field_scale"),
        (vec![scaled("s", 0, 1, 1.0, f64::NAN)], Some(0), "field_offset"),
    ];
    for (proto, field, reason) in cases {
        let e = decode_slice(&bytes, 0, &proto).unwrap_err();
        assert_eq!(e, CvecError::Malformed { offset: 48, packet: None, field, record: None, reason });
    }
    // Absent scale and offset default to 1 and 0.
    let proto = [FieldDesc {
        name: Key::new("s"),
        kind: FieldKind::ScaledInteger { minimum: Some(0), maximum: Some(3), scale: None, offset: None },
    }];
    let b = decode_slice(&section_bytes(&[data_packet(&[&[0b1110_0100]])], 0), 4, &proto).unwrap();
    assert_eq!(rows(&b), ["0:0000000000000000", "1:3ff0000000000000", "2:4000000000000000", "3:4008000000000000"]);
}

#[test]
fn budget_option_and_limit() {
    let bytes = section_bytes(&[], 0);
    let proto = [float("x", None)];
    let mut src = SliceSource::new(&bytes);
    let sref = SectionRef { offset: 48, records: 0 };
    for b in [0, DEFAULT_BUFFER_BUDGET + 1] {
        let e = CvecReader::open(&mut src, sref, &proto, CvecOptions { budget_bytes: b }).unwrap_err();
        assert_eq!(e, CvecError::InvalidInput { field: None, record: None, reason: "budget_out_of_range" });
    }
    // One f64 field: 65,536 (packet buffer) + 65,536 x 8 (column) + 2 (table).
    let need = 65_536 + 65_536 * 8 + 2;
    let c = CvecReader::open(&mut src, sref, &proto, CvecOptions { budget_bytes: need }).unwrap();
    assert_eq!(c.required_bytes(), need);
    let e = CvecReader::open(&mut src, sref, &proto, CvecOptions { budget_bytes: need - 1 }).unwrap_err();
    assert_eq!(e, CvecError::LimitExceeded { limit: LimitKind::Alloc, value: need - 1, required: need });
    assert_eq!(e.code(), "limit_exceeded");
    assert!(CvecReader::open(&mut src, sref, &proto, CvecOptions { budget_bytes: DEFAULT_BUFFER_BUDGET }).is_ok());
}

#[test]
fn a_truncated_logical_stream_is_a_physical_error() {
    let bytes = section_bytes(&[data_packet(&[&[1, 2, 3, 4, 5, 6, 7, 8]])], 0);
    // Cut the stream inside the section: the header's length now runs past the end.
    let cut = &bytes[..bytes.len() - 4];
    let e = decode_slice(cut, 1, &[float("x", None)]).unwrap_err();
    assert_eq!(e.reason(), Some("section_length"));
    let mut src = SliceSource::new(cut);
    let mut buf = [0u8; 8];
    assert_eq!(
        src.read_logical(cut.len() as u64 - 4, &mut buf),
        Err(PhysError::TruncatedFile { at: cut.len() as u64 })
    );
    assert_eq!(src.read_logical(u64::MAX, &mut buf), Err(PhysError::TruncatedFile { at: cut.len() as u64 }));
    assert_eq!((src.logical_of(7), src.physical_of(9), src.logical_len()), (Some(7), Some(9), cut.len() as u64));
}

/// A source whose bytes change after the reader's checks: once `armed`, the type byte at
/// `packet1` reads as an empty packet. Models a file modified between the check pass and decoding.
struct Changing {
    bytes: Vec<u8>,
    armed: Rc<Cell<bool>>,
    packet1: usize,
}

impl LogicalSource for Changing {
    fn read_logical(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), PhysError> {
        let at = offset as usize;
        buf.copy_from_slice(&self.bytes[at..at + buf.len()]);
        if self.armed.get() && at <= self.packet1 && self.packet1 < at + buf.len() {
            buf[self.packet1 - at] = 2;
        }
        Ok(())
    }
    fn logical_len(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn logical_of(&self, physical: u64) -> Option<u64> {
        Some(physical)
    }
    fn physical_of(&self, logical: u64) -> Option<u64> {
        Some(logical)
    }
}

#[test]
fn a_section_changed_after_the_checks_is_still_refused() {
    // Three data packets of one record each; after the checks, packet 2 reads as empty, so
    // record 2 finds no bytes. The error names the record and the packet of the stream's last
    // buffer (packet 1).
    let p0 = data_packet(&[&[1, 0, 0, 0, 0, 0, 0, 0]]);
    let p1 = data_packet(&[&[2, 0, 0, 0, 0, 0, 0, 0]]);
    let p2 = data_packet(&[&[3, 0, 0, 0, 0, 0, 0, 0]]);
    let packet1 = 48 + 32 + p0.len() + p1.len();
    let bytes = section_bytes(&[p0, p1, p2], 0);
    let armed = Rc::new(Cell::new(false));
    let mut src = Changing { bytes, armed: Rc::clone(&armed), packet1 };
    let proto = [int("i", None, None)];
    let mut c =
        CvecReader::open(&mut src, SectionRef { offset: 48, records: 3 }, &proto, CvecOptions::default()).unwrap();
    armed.set(true);
    let e = c.next_batch().unwrap_err();
    assert_eq!(
        e,
        CvecError::Malformed {
            offset: 48,
            packet: Some(1),
            field: Some(0),
            record: Some(2),
            reason: "bytestream_short"
        }
    );
}

#[test]
fn errors_display_their_parts() {
    let e = CvecError::Malformed { offset: 48, packet: Some(3), field: Some(1), record: Some(9), reason: "x" };
    assert_eq!(e.to_string(), "malformed: x in compressed-vector section at byte 48 packet 3 field 1 record 9");
    let e = CvecError::Malformed { offset: 48, packet: None, field: None, record: None, reason: "x" };
    assert_eq!(e.to_string(), "malformed: x in compressed-vector section at byte 48");
    let e = CvecError::LimitExceeded { limit: LimitKind::Alloc, value: 10, required: 11 };
    assert_eq!(e.to_string(), "limit_exceeded: alloc limit 10 bytes (needs 11)");
    let e = CvecError::InvalidInput { field: Some(2), record: None, reason: "column_kind" };
    assert_eq!(e.to_string(), "invalid_input: column_kind field 2");
    let e = CvecError::from(PhysError::TruncatedFile { at: 5 });
    assert_eq!(e.to_string(), "truncated_file: at byte 5");
    assert_eq!(e.code(), "truncated_file");
}

#[test]
fn data_offset_zero_is_accepted_only_without_packets() {
    let proto = [float("x", None)];
    // No packets: the header's data packet offset may be 0 or the byte after the header.
    let mut empty = section_bytes(&[], 0);
    assert!(decode_slice(&empty, 0, &proto).unwrap().is_empty());
    empty[48 + 16..48 + 24].copy_from_slice(&0u64.to_le_bytes());
    assert!(decode_slice(&empty, 0, &proto).unwrap().is_empty());
    empty[48 + 16..48 + 24].copy_from_slice(&81u64.to_le_bytes());
    assert_eq!(decode_slice(&empty, 0, &proto).unwrap_err().reason(), Some("data_offset"));
    // With a packet, 0 is refused.
    let mut one = section_bytes(&[data_packet(&[&[0; 8]])], 0);
    assert_eq!(rows(&decode_slice(&one, 1, &proto).unwrap()), ["0000000000000000"]);
    one[48 + 16..48 + 24].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(decode_slice(&one, 1, &proto).unwrap_err().reason(), Some("data_offset"));
}

// ---- writer refusals ---------------------------------------------------------------------------

fn writer_err(proto: &[FieldDesc], records: u64, batches: &[RecordBatch]) -> CvecError {
    let mut w = LogicalWriter::new(Cursor::new(Vec::new()), 1024).unwrap();
    let mut cw = match CvecWriter::new(&mut w, proto, records) {
        Ok(cw) => cw,
        Err(e) => return e,
    };
    for b in batches {
        if let Err(e) = cw.push(b) {
            return e;
        }
    }
    cw.finish().unwrap_err()
}

fn inv(field: Option<usize>, record: Option<u64>, reason: &'static str) -> CvecError {
    CvecError::InvalidInput { field, record, reason }
}

#[test]
fn writer_refusals() {
    let proto = [float("x", None), int("i", Some(0), Some(9))];
    let ok = RecordBatch { fields: vec![FieldColumn::F64(vec![1.0, 2.0]), FieldColumn::I64(vec![0, 9])] };
    assert_eq!(writer_err(&proto, 3, std::slice::from_ref(&ok)), inv(None, None, "record_count"));
    let one = RecordBatch { fields: vec![FieldColumn::F64(vec![1.0])] };
    assert_eq!(writer_err(&proto, 2, &[one]), inv(None, None, "field_count"));
    let kind = RecordBatch { fields: vec![FieldColumn::F32(vec![1.0]), FieldColumn::I64(vec![0])] };
    assert_eq!(writer_err(&proto, 1, &[kind]), inv(Some(0), None, "column_kind"));
    let len = RecordBatch { fields: vec![FieldColumn::F64(vec![1.0]), FieldColumn::I64(vec![0, 1])] };
    assert_eq!(writer_err(&proto, 2, &[len]), inv(Some(1), None, "column_length"));
    assert_eq!(writer_err(&proto, 1, std::slice::from_ref(&ok)), inv(None, None, "too_many_records"));
    let high = RecordBatch { fields: vec![FieldColumn::F64(vec![1.0, 2.0]), FieldColumn::I64(vec![9, 10])] };
    assert_eq!(writer_err(&proto, 4, &[ok.clone(), high]), inv(Some(1), Some(3), "value_out_of_range"));
    let low = RecordBatch { fields: vec![FieldColumn::F64(vec![1.0]), FieldColumn::I64(vec![-1])] };
    assert_eq!(writer_err(&proto, 1, &[low]), inv(Some(1), Some(0), "value_out_of_range"));
    let sproto = [scaled("s", 0, 9, 0.5, 1.0)];
    let wrong = RecordBatch { fields: vec![FieldColumn::Scaled(ScaledColumn::new(vec![1], 0.5, 2.0).unwrap())] };
    assert_eq!(writer_err(&sproto, 1, &[wrong]), inv(Some(0), None, "column_scale"));
    let wrong = RecordBatch { fields: vec![FieldColumn::Scaled(ScaledColumn::new(vec![1], 0.25, 1.0).unwrap())] };
    assert_eq!(writer_err(&sproto, 1, &[wrong]), inv(Some(0), None, "column_scale"));
    let high = RecordBatch { fields: vec![FieldColumn::Scaled(ScaledColumn::new(vec![10], 0.5, 1.0).unwrap())] };
    assert_eq!(writer_err(&sproto, 1, &[high]), inv(Some(0), Some(0), "value_out_of_range"));
    // Prototype checks are the reader's, as invalid_input.
    let text = FieldDesc { name: Key::new("t"), kind: FieldKind::String };
    assert_eq!(writer_err(&[text], 0, &[]), inv(Some(0), None, "string_field_unsupported"));
    assert_eq!(writer_err(&[], 0, &[]), inv(None, None, "prototype_empty"));
    // The writer refuses what the reader could not decode within its largest budget: every
    // field costs 589,826 bytes (65,536 + 65,536 x 8 + 2), so 113 fields fit 64 MiB
    // (66,650,338 bytes) and 114 (67,240,164 bytes) do not, zero-width fields included.
    let per_field = 65_536 + 65_536 * 8 + 2;
    for (proto, fits) in [
        ((0..113).map(|i| float(&format!("f{i}"), None)).collect::<Vec<_>>(), true),
        ((0..114).map(|i| float(&format!("f{i}"), None)).collect(), false),
        ((0..127).map(|i| float(&format!("f{i}"), None)).collect(), false),
        ((0..113).map(|i| int(&format!("c{i}"), Some(0), Some(0))).collect(), true),
        ((0..114).map(|i| int(&format!("c{i}"), Some(0), Some(0))).collect(), false),
        ((0..32_766).map(|i| int(&format!("c{i}"), Some(0), Some(0))).collect(), false),
    ] {
        let required = per_field * proto.len() as u64;
        let mut w = LogicalWriter::new(Cursor::new(Vec::new()), 1024).unwrap();
        let got = CvecWriter::new(&mut w, &proto, 0).map(|_| ());
        if fits {
            assert_eq!(got, Ok(()), "{} fields", proto.len());
        } else {
            let want = CvecError::LimitExceeded { limit: LimitKind::Alloc, value: DEFAULT_BUFFER_BUDGET, required };
            assert_eq!(got, Err(want), "{} fields", proto.len());
        }
    }
    // What the writer accepts at the boundary, the reader decodes.
    let wide: Vec<FieldDesc> = (0..113).map(|i| float(&format!("f{i}"), None)).collect();
    let batch = RecordBatch { fields: (0..113).map(|i| FieldColumn::F64(vec![f64::from(i); 70])).collect() };
    let (file, sref) = write_file(&wide, std::slice::from_ref(&batch), 1024);
    let (got, _, _) = read_file(file, sref, &wide);
    assert_bit_identical(&concat(&got), &batch);
    assert_eq!(writer_err(&[float("x", None)], u64::MAX, &[]), inv(None, None, "section_too_large"));
    // A refused batch changes nothing: the next good batch is still accepted.
    let mut w = LogicalWriter::new(Cursor::new(Vec::new()), 1024).unwrap();
    let mut cw = CvecWriter::new(&mut w, &proto, 2).unwrap();
    let bad = RecordBatch { fields: vec![FieldColumn::F64(vec![1.0, 2.0]), FieldColumn::I64(vec![0, 99])] };
    assert!(cw.push(&bad).is_err());
    assert_eq!(cw.records_written(), 0);
    cw.push(&ok).unwrap();
    assert_eq!(cw.finish().unwrap().records, 2);
}

#[test]
fn writer_passes_on_physical_write_failures() {
    // 16 pages of 64 bytes, then the sink is full.
    let mut sink = vec![0u8; 1024];
    let mut w = LogicalWriter::new(Cursor::new(&mut sink[..]), 64).unwrap();
    let proto = [float("x", None)];
    let mut cw = CvecWriter::new(&mut w, &proto, 10_000).unwrap();
    let batch = RecordBatch { fields: vec![FieldColumn::F64(vec![1.5; 10_000])] };
    let e = cw.push(&batch).unwrap_err();
    assert!(matches!(e, CvecError::Phys(PhysError::Io { kind: std::io::ErrorKind::WriteZero, .. })), "{e:?}");
}

// ---- AC-6: in-tree mutation fuzzing (the cargo-fuzz target is crates/fid-io-e57/fuzz) --------

#[test]
fn ac6_mutated_sections_never_panic() {
    // The section of ok_mixed.e57 as logical bytes at offset 48 of an in-memory stream.
    let file = read("ok_mixed.e57");
    let scan = first_scan(&file);
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let start = r.layout().logical_of(scan.points.offset).unwrap();
    let mut len = [0u8; 8];
    r.read_at(start + 8, &mut len).unwrap();
    let len = u64::from_le_bytes(len) as usize;
    let mut base = vec![0u8; 48 + len];
    r.read_at(start, &mut base[48..]).unwrap();
    // The data packet offset is physical in the file; in the slice it is logical 80.
    base[48 + 16..48 + 24].copy_from_slice(&80u64.to_le_bytes());
    // Packet 0 (data) starts at 80; packet 1 is a 12-byte empty packet; packet 2 is the index.
    let p0_len = u16::from_le_bytes([base[82], base[83]]) as usize + 1;
    let index_at = 80 + p0_len + 12;
    base[48 + 24..48 + 32].copy_from_slice(&(index_at as u64).to_le_bytes());
    let want = rows(&decode_slice(&base, 150, &scan.prototype).unwrap());
    assert_eq!(want, text("ok_mixed.expected").lines().collect::<Vec<_>>(), "the slice copy decodes");

    let mut g = SplitMix(6);
    let mut ok = 0;
    let mut codes = std::collections::BTreeMap::new();
    for _ in 0..3000 {
        let mut m = base.clone();
        let records = match g.next() % 8 {
            0 => 149,
            1 => 151,
            2 => g.next() % 400,
            _ => 150,
        };
        match g.next() % 4 {
            0 => {
                let cut = 48 + (g.next() as usize % (m.len() - 48));
                m.truncate(cut);
            }
            1 => {
                let at = 48 + (g.next() as usize % (m.len() - 48));
                m.insert(at, g.next() as u8);
            }
            _ => {
                for _ in 0..1 + g.next() % 4 {
                    let at = 48 + (g.next() as usize % (m.len() - 48));
                    m[at] ^= 1 << (g.next() % 8);
                }
            }
        }
        match decode_slice(&m, records, &scan.prototype) {
            Ok(b) => {
                assert_eq!(b.iter().map(RecordBatch::len).sum::<usize>() as u64, records);
                ok += 1;
            }
            Err(e) => *codes.entry(e.reason().unwrap_or_else(|| e.code())).or_insert(0) += 1,
        }
    }
    assert!(ok > 0, "some mutations only change values");
    assert!(codes.len() > 8, "mutations reach many checks: {codes:?}");
}

#[test]
fn open_scan_passes_on_the_scan_fields() {
    let file = read("ok_mixed.e57");
    let mut scan = first_scan(&file);
    scan.guid = XmlText::new("{C0000000-0000-4000-8000-000000000009}");
    let mut r = LogicalReader::open(Cursor::new(file)).unwrap();
    let c = CvecReader::open_scan(&mut r, &scan, CvecOptions::default()).unwrap();
    assert_eq!(c.records(), scan.points.records);
    assert_eq!(c.fields().len(), scan.prototype.len());
}
