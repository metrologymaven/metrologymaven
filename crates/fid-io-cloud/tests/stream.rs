//! `IO.CLOUD.STREAM`: AC-2, AC-4, AC-5, AC-6, the sink half of AC-3, and a cap on the points for a
//! file of a given size. AC-1 (10^8 points) is not here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::Seeded;
use fid_geo_ooc::{Channel, ChannelSet, ChunkCache, MemStore, PointAttrs};
use fid_geo_types::FrameRef;
use fid_io_cloud::stream::{
    AttributeId, AttributeSelection, AttributeType, CloudSource, Column, FormatCapabilities, PointBatch, PointSink,
    SelectionError, SinkConfig,
};
use fid_io_reg::{Budget, IoError, LimitKind, LimitRequest, Position, Principal};

const FRAME: FrameRef = FrameRef::from_bytes([0; 16]);
const AT: Position = Position::byte(0);

fn budget() -> Budget {
    Budget::new(Principal::Human, &LimitRequest::default()).unwrap()
}
fn channels() -> ChannelSet {
    ChannelSet::EMPTY.with(Channel::Intensity).with(Channel::Colour)
}
fn point(s: &mut Seeded) -> ([f64; 3], PointAttrs) {
    let p = [s.unit() * 2.0 - 1.0, s.unit() * 5.0, s.unit() * 0.01];
    let c = s.bits().to_le_bytes();
    let attrs =
        PointAttrs { intensity: Some(s.unit() as f32), colour: Some([c[0], c[1], c[2]]), ..PointAttrs::default() };
    (p, attrs)
}

/// Pushes `count` seeded points in batches of the sizes in `sizes`, in turn.
fn pushed(count: usize, sizes: &[usize], config: SinkConfig) -> (PointSink, u64) {
    let (mut sink, mut b, mut s) = (PointSink::new(FRAME, config), budget(), Seeded(11));
    let scan = sink.begin_scan(channels());
    let (mut left, mut peak) = (count, 0);
    for size in sizes.iter().cycle() {
        let mut batch = PointBatch::default();
        for _ in 0..left.min(*size) {
            let (p, a) = point(&mut s);
            batch.points.push(p);
            batch.attrs.push(a);
        }
        left -= batch.points.len();
        sink.push(scan, &batch, &mut b, AT).unwrap();
        peak = peak.max(sink.resident_bytes());
        if left == 0 {
            break;
        }
    }
    (sink, peak)
}

#[test]
fn ac2_ac5_points_come_back_in_order_with_the_selected_columns() {
    const N: usize = 1_000_000;
    let config = SinkConfig { memory_bytes: 4 << 20, ..SinkConfig::default() };
    let (sink, peak) = pushed(N, &[1, 999, 70_000, 4096, 17], config);
    assert!(peak <= config.memory_bytes, "resident {peak}");
    let store = MemStore::new();
    let staged = sink.commit(&store, AT).unwrap();
    assert_eq!(staged.len(), 1);

    let cache = ChunkCache::new(256 << 20);
    let selection = AttributeSelection { columns: vec![AttributeId::Colour, AttributeId::Intensity] };
    let mut source = CloudSource::chunks(&staged[0].manifest, &store, &cache, None, selection).unwrap();
    let (mut s, mut seen) = (Seeded(11), 0);
    while let Some(batch) = source.next_chunk() {
        let batch = batch.unwrap();
        let [(AttributeId::Colour, Column::Colour(colour)), (AttributeId::Intensity, Column::Intensity(intensity))] =
            batch.columns.as_slice()
        else {
            panic!("columns out of order")
        };
        for i in 0..batch.xyz[0].len() {
            let (p, a) = point(&mut s);
            assert_eq!(batch.xyz.each_ref().map(|c| c[i].to_bits()), p.map(f64::to_bits), "point {seen}");
            assert_eq!((Some(colour[i]), Some(intensity[i])), (a.colour, a.intensity), "point {seen}");
            seen += 1;
        }
    }
    assert_eq!(seen, N);
}

#[test]
fn ac3_a_dropped_sink_leaves_no_file() {
    let config = SinkConfig { memory_bytes: 1 << 16, ..SinkConfig::default() };
    let (sink, _) = pushed(20_000, &[1000], config);
    let dir = sink.spill_dir().expect("the points are in a file").to_path_buf();
    assert!(dir.is_dir());
    drop(sink);
    assert!(!dir.exists());
}

/// Whatever reads the file: a small one cannot fill the disk with points.
#[test]
fn a_file_has_room_for_so_many_points() {
    let config = SinkConfig { memory_bytes: 1 << 12, small_file_bytes: 1 << 16, ..SinkConfig::default() };
    let batch = PointBatch { points: vec![[1.0; 3]; 1000], attrs: vec![] };
    // 65536 bytes hold 2730 points of 24 bytes, and 64 times 2000 bytes hold 5333.
    for (read, held) in [(0, 2), (1000, 2), (2000, 5)] {
        let (mut sink, mut b) = (PointSink::new(FRAME, config), budget());
        let at = Position::byte(read);
        // The points of all scans count.
        let scans = [sink.begin_scan(ChannelSet::EMPTY), sink.begin_scan(ChannelSet::EMPTY)];
        for i in 0..held {
            sink.push(scans[i % 2], &batch, &mut b, at).unwrap();
        }
        let value = config.most_bytes(read);
        let e = sink.push(scans[0], &batch, &mut b, at).unwrap_err();
        assert_eq!(e, IoError::LimitExceeded { limit: LimitKind::Bytes, value, at });
        let dir = sink.spill_dir().expect("the points are in a file").to_path_buf();
        drop(sink);
        assert!(!dir.exists());
    }
}

#[test]
fn ac4_an_attribute_the_format_lacks_is_refused_first() {
    let format = FormatCapabilities { supported: &[(AttributeId::Intensity, AttributeType::F32)] };
    let wanted = AttributeSelection { columns: vec![AttributeId::Intensity, AttributeId::Colour] };
    let e = wanted.check(&format, channels()).unwrap_err();
    assert_eq!((e.code(), e.attribute()), ("attribute_unsupported", AttributeId::Colour));
    let absent = AttributeSelection { columns: vec![AttributeId::Intensity] };
    assert_eq!(absent.check(&format, ChannelSet::EMPTY), Err(SelectionError::Missing(AttributeId::Intensity)));
}

#[test]
fn ac6_memory_and_file_give_the_same_cloud() {
    let small = SinkConfig { memory_bytes: 1 << 16, ..SinkConfig::default() };
    let digest = |config| {
        let store = MemStore::new();
        let (sink, _) = pushed(150_000, &[1000], config);
        let staged = sink.commit(&store, AT).unwrap();
        let mut bytes = Vec::new();
        staged[0].manifest.write_bytes(&mut |b| bytes.extend_from_slice(b));
        bytes
    };
    assert_eq!(digest(SinkConfig::default()), digest(small));
}

#[test]
fn scans_stay_apart_and_bad_points_are_refused() {
    let (mut sink, mut b) = (PointSink::new(FRAME, SinkConfig::default()), budget());
    let (one, two) = (sink.begin_scan(ChannelSet::EMPTY), sink.begin_scan(ChannelSet::EMPTY));
    let empty = sink.begin_scan(ChannelSet::EMPTY);
    let batch = |x: f64| PointBatch { points: vec![[x, 0.0, 0.0]], attrs: vec![] };
    for (scan, x) in [(one, 1.0), (two, 2.0), (one, 3.0)] {
        sink.push(scan, &batch(x), &mut b, AT).unwrap();
    }
    let e = sink.push(one, &batch(f64::NAN), &mut b, AT).unwrap_err();
    assert_eq!(e, IoError::Malformed { at: AT, reason: "non_finite_coordinate" });
    assert_eq!((sink.points(one), sink.points(two), sink.points(empty)), (2, 1, 0));
}

/// A scan that no command could load is told before its chunks are made.
#[test]
fn a_scan_larger_than_a_command_can_load_is_told() {
    // 24 bytes of place, 4 of intensity and 3 of colour.
    let config = SinkConfig { scan_bytes: 31 * 1000, ..SinkConfig::default() };
    assert_eq!(pushed(1000, &[300], config).0.too_large(), None);
    assert_eq!(pushed(1001, &[300], config).0.too_large(), Some([1001, 1000]));
}
