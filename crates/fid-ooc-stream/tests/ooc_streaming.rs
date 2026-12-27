//! Integration tests for `fid-ooc-stream` (Wave 5 PR 5.1):
//! 1. 1,000,000-point LAS streaming into disk `BlobStore` under tight 24 MiB `spill_budget` + `< 512 MiB` RSS check
//! 2. Exact `D0` bit-identical parity against in-memory `fid_geo_ooc::to_chunks` + LAS Format-2 RGB `max_points` invariance
//! 3. Multi-scan posed ASTM E57 streaming (pose + `cartesianInvalidState` + `ext:` isolation + heterogeneous RGB `colorLimits` + `isColorInvalid`) -> `FullResMetroQuery` oracle
//! 4. View-frustum `OocPageStreamer` bounded-LRU trajectory (zero overlap, strict byte & per-frame upload caps, verified LRU eviction, refinement past root, determinism)
//! 5. Corrupt leaf blob + oversized page fail-closed handling in `OocPageStreamer`, hostile LAS headers, `open_disk_blob_store` & trailing-slash symlink defense

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_geo_frame::LengthUnit;
use fid_geo_ooc::lod::LodParams;
use fid_geo_ooc::{to_chunks, to_memory, ChunkCache, LayoutParams, MemStore, WriterConfig};
use fid_geo_types::{Aabb, AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_io_e57::cvec::{CvecWriter, FieldColumn, RecordBatch};
use fid_io_e57::xml::{FieldDesc, FieldKind, Key, Precision};
use fid_io_e57::LogicalWriter;
use fid_ooc_stream::{
    open_disk_blob_store, stream_e57_to_ooc, stream_las_file_to_ooc, stream_las_to_ooc, FullResMetroQuery,
    OocIngestConfig, OocPageStreamer, StreamerConfig,
};
use fid_view_state::state::{default_view_state, Camera, Projection, ViewState};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufWriter, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("fid-ooc-stream-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_las_format0_stream<W: Write>(
    mut out: W,
    scale: [f64; 3],
    offset: [f64; 3],
    count: u32,
    mut point_fn: impl FnMut(u32) -> ([i32; 3], u16),
) {
    let mut hdr = vec![0u8; 227];
    hdr[0..4].copy_from_slice(b"LASF");
    hdr[24] = 1;
    hdr[25] = 2;
    hdr[94..96].copy_from_slice(&227u16.to_le_bytes());
    hdr[96..100].copy_from_slice(&227u32.to_le_bytes());
    hdr[104] = 0; // Format 0 (20 bytes/record)
    hdr[105..107].copy_from_slice(&20u16.to_le_bytes());
    hdr[107..111].copy_from_slice(&count.to_le_bytes());
    hdr[131..139].copy_from_slice(&scale[0].to_le_bytes());
    hdr[139..147].copy_from_slice(&scale[1].to_le_bytes());
    hdr[147..155].copy_from_slice(&scale[2].to_le_bytes());
    hdr[155..163].copy_from_slice(&offset[0].to_le_bytes());
    hdr[163..171].copy_from_slice(&offset[1].to_le_bytes());
    hdr[171..179].copy_from_slice(&offset[2].to_le_bytes());
    out.write_all(&hdr).expect("write LAS header");

    let mut rec = [0u8; 20];
    for i in 0..count {
        let ([xi, yi, zi], inten) = point_fn(i);
        rec[0..4].copy_from_slice(&xi.to_le_bytes());
        rec[4..8].copy_from_slice(&yi.to_le_bytes());
        rec[8..12].copy_from_slice(&zi.to_le_bytes());
        rec[12..14].copy_from_slice(&inten.to_le_bytes());
        out.write_all(&rec).expect("write LAS record");
    }
    out.flush().expect("flush LAS");
}

fn write_las_format2_rgb_stream<W: Write>(
    mut out: W,
    scale: [f64; 3],
    offset: [f64; 3],
    count: u32,
    mut point_fn: impl FnMut(u32) -> ([i32; 3], u16, [u16; 3]),
) {
    let mut hdr = vec![0u8; 227];
    hdr[0..4].copy_from_slice(b"LASF");
    hdr[24] = 1;
    hdr[25] = 2;
    hdr[94..96].copy_from_slice(&227u16.to_le_bytes());
    hdr[96..100].copy_from_slice(&227u32.to_le_bytes());
    hdr[104] = 2; // Format 2 (26 bytes/record: Format 0 + 3×u16 RGB)
    hdr[105..107].copy_from_slice(&26u16.to_le_bytes());
    hdr[107..111].copy_from_slice(&count.to_le_bytes());
    hdr[131..139].copy_from_slice(&scale[0].to_le_bytes());
    hdr[139..147].copy_from_slice(&scale[1].to_le_bytes());
    hdr[147..155].copy_from_slice(&scale[2].to_le_bytes());
    hdr[155..163].copy_from_slice(&offset[0].to_le_bytes());
    hdr[163..171].copy_from_slice(&offset[1].to_le_bytes());
    hdr[171..179].copy_from_slice(&offset[2].to_le_bytes());
    out.write_all(&hdr).expect("write LAS format-2 header");

    let mut rec = [0u8; 26];
    for i in 0..count {
        let ([xi, yi, zi], inten, [r, g, b]) = point_fn(i);
        rec[0..4].copy_from_slice(&xi.to_le_bytes());
        rec[4..8].copy_from_slice(&yi.to_le_bytes());
        rec[8..12].copy_from_slice(&zi.to_le_bytes());
        rec[12..14].copy_from_slice(&inten.to_le_bytes());
        rec[20..22].copy_from_slice(&r.to_le_bytes());
        rec[22..24].copy_from_slice(&g.to_le_bytes());
        rec[24..26].copy_from_slice(&b.to_le_bytes());
        out.write_all(&rec).expect("write LAS format-2 record");
    }
    out.flush().expect("flush LAS format-2");
}

fn current_rss_mib() -> Option<f64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1024.0);
        }
    }
    None
}

fn has_ancestor_descendant_overlap(draw: &[u64]) -> bool {
    let set: BTreeSet<u64> = draw.iter().copied().collect();
    for &id in draw {
        if id == 0 {
            if draw.len() > 1 {
                return true;
            }
            continue;
        }
        let mut anc = id >> 3;
        while anc > 0 {
            if set.contains(&anc) {
                return true;
            }
            anc >>= 3;
        }
    }
    false
}

#[test]
fn million_point_las_streams_to_disk_blob_store_under_bounded_memory() {
    let tmp = TempDirGuard::new("1m-las");
    let las_path = tmp.path().join("million.las");
    let blob_dir = tmp.path().join("blobs");
    let spill_dir = tmp.path().join("spill");

    let n_points: u32 = 1_000_000;
    {
        let f = BufWriter::with_capacity(256 * 1024, File::create(&las_path).expect("create LAS"));
        write_las_format0_stream(f, [1e-4, 1e-4, 1e-4], [0.0, 0.0, 0.0], n_points, |i| {
            let x = ((i.wrapping_mul(2_654_435_761)) % 100_000) as i32;
            let y = ((i.wrapping_mul(1_597_334_677)) % 100_000) as i32;
            let z = ((i.wrapping_mul(3_266_489_917)) % 100_000) as i32;
            ([x, y, z], (i & 0xFFFF) as u16)
        });
    }

    let store = open_disk_blob_store(&blob_dir).expect("open disk BlobStore");
    let spill_budget = 24 * 1024 * 1024; // Tight 24 MiB spill budget (< 1M * 32B = 32 MiB)
    let cfg = OocIngestConfig {
        unit: LengthUnit::M,
        writer: WriterConfig { max_chunk_points: 65_536, spill_budget },
        preserve_channels: false,
        batch_points: 65_536,
        ..OocIngestConfig::default()
    };

    let res = stream_las_file_to_ooc(&las_path, &store, &spill_dir, &cfg).expect("1M LAS OOC stream");
    assert_eq!(res.manifest.n_points, u64::from(n_points));
    assert_eq!(res.writer_stats.points, u64::from(n_points));
    assert!(res.writer_stats.chunks >= 16, "expected >= 16 octree chunks, got {}", res.writer_stats.chunks);
    assert!(res.writer_stats.spilled_bytes > 0, "1M points under 24 MiB spill budget MUST spill out-of-core (got 0)");
    assert!(
        res.writer_stats.peak_working_bytes <= spill_budget,
        "peak working bytes {} exceeded spill budget {}",
        res.writer_stats.peak_working_bytes,
        spill_budget
    );
    if let Some(rss_mib) = current_rss_mib() {
        assert!(rss_mib < 512.0, "process RSS {rss_mib:.1} MiB exceeded 512 MiB OOC streaming target");
    }

    // Verify full-resolution exact k-NN query works on the 1M-point on-disk store with bounded 64 MiB cache.
    let cache = ChunkCache::new(64 * 1024 * 1024);
    let query = FullResMetroQuery::open_verified(&res.manifest, &store, &cache, 32 * 1024 * 1024)
        .expect("open verified ChunkedIndex");
    let nn = query.knn([5.0, 5.0, 5.0], 4).expect("1M k-NN query");
    assert_eq!(nn.len(), 4);
    assert!(nn[0].dist2 <= nn[1].dist2 && nn[1].dist2 <= nn[2].dist2 && nn[2].dist2 <= nn[3].dist2);
    if let Some(rss_mib) = current_rss_mib() {
        assert!(rss_mib < 512.0, "post-query RSS {rss_mib:.1} MiB exceeded 512 MiB ceiling");
    }
}

#[test]
fn streaming_las_matches_in_memory_to_chunks_d0_bit_identical_and_rgb_batch_invariance() {
    use fid_io_las::quant::{Axis as LasAxis, QuantPlan};
    let tmp = TempDirGuard::new("d0-parity");
    let spill_dir = tmp.path().join("spill");
    let count: u32 = 25_000;
    let scale = [0.001, 0.001, 0.001];
    let offset = [-5.0, -5.0, -5.0];
    let plan = QuantPlan::new(scale, offset).expect("QuantPlan");
    let mut las_bytes = Vec::new();
    let mut xs = Vec::with_capacity(count as usize);
    let mut ys = Vec::with_capacity(count as usize);
    let mut zs = Vec::with_capacity(count as usize);
    write_las_format0_stream(&mut las_bytes, scale, offset, count, |i| {
        let xi = ((i.wrapping_mul(1103515245).wrapping_add(12345)) % 10_000) as i32;
        let yi = ((i.wrapping_mul(1664525).wrapping_add(1013904223)) % 10_000) as i32;
        let zi = ((i.wrapping_mul(214013).wrapping_add(2531011)) % 10_000) as i32;
        xs.push(plan.decode(LasAxis::X, xi));
        ys.push(plan.decode(LasAxis::Y, yi));
        zs.push(plan.decode(LasAxis::Z, zi));
        ([xi, yi, zi], 0)
    });

    let frame = FrameRef::from_bytes([7u8; 16]);
    let pb = PointBuffer::new(xs, ys, zs);
    let cloud = PointCloud::new(frame, pb, AttributeSet::default()).expect("PointCloud");
    let ref_store = MemStore::new();
    let ref_manifest = to_chunks(&cloud, &ref_store, &LayoutParams { max_chunk_points: 4_096 }).expect("to_chunks");

    let stream_store = MemStore::new();
    let cfg = OocIngestConfig {
        unit: LengthUnit::M,
        frame,
        writer: WriterConfig { max_chunk_points: 4_096, spill_budget: 16 * 1024 * 1024 },
        preserve_channels: false,
        batch_points: 2_048,
        max_points: None,
        ..OocIngestConfig::default()
    };
    let res = stream_las_to_ooc(Cursor::new(&las_bytes), &stream_store, &spill_dir, &cfg).expect("stream LAS");

    assert_eq!(res.manifest.original_digest, ref_manifest.original_digest, "D0 element digest must match bit-for-bit");
    assert_eq!(
        res.manifest.to_bytes(),
        ref_manifest.to_bytes(),
        "D0 streaming ChunkManifest bytes must equal in-memory to_chunks bit-for-bit"
    );

    // Format-2 RGB LAS: first 50 points use 8-bit values <= 255; point 60 uses 16-bit 65535.
    // With `max_points = Some(50)`, RGB scaling MUST be invariant to `batch_points` (16 vs 128).
    let mut rgb_las = Vec::new();
    write_las_format2_rgb_stream(&mut rgb_las, [0.001, 0.001, 0.001], [0.0, 0.0, 0.0], 80, |i| {
        let rgb = if i < 50 { [100, 150, 200] } else { [65535, 32768, 16384] };
        ([i as i32 * 10, i as i32 * 5, i as i32], 1234, rgb)
    });
    let st_small = MemStore::new();
    let r_small = stream_las_to_ooc(
        Cursor::new(&rgb_las),
        &st_small,
        &spill_dir,
        &OocIngestConfig {
            writer: WriterConfig { max_chunk_points: 32, spill_budget: 16 * 1024 * 1024 },
            preserve_channels: true,
            batch_points: 16,
            max_points: Some(50),
            ..OocIngestConfig::default()
        },
    )
    .expect("RGB LAS batch=16");
    let st_large = MemStore::new();
    let r_large = stream_las_to_ooc(
        Cursor::new(&rgb_las),
        &st_large,
        &spill_dir,
        &OocIngestConfig {
            writer: WriterConfig { max_chunk_points: 32, spill_budget: 16 * 1024 * 1024 },
            preserve_channels: true,
            batch_points: 128,
            max_points: Some(50),
            ..OocIngestConfig::default()
        },
    )
    .expect("RGB LAS batch=128");
    assert_eq!(r_small.manifest.original_digest, r_large.manifest.original_digest);
    assert_eq!(r_small.manifest.to_bytes(), r_large.manifest.to_bytes());
    let reconstructed = to_memory(&r_small.manifest, &st_small, 4 * 1024 * 1024).expect("to_memory RGB LAS");
    assert_eq!(reconstructed.attributes().colour.as_deref().unwrap()[0], [100, 150, 200]);
}

#[test]
fn multi_scan_posed_e57_streams_heterogeneous_colors_and_exact_knn_oracle() {
    let tmp = TempDirGuard::new("e57-multi");
    let spill_dir = tmp.path().join("spill");

    let proto_8bit = vec![
        FieldDesc {
            name: Key::new("cartesianX"),
            kind: FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None },
        },
        FieldDesc {
            name: Key::new("cartesianY"),
            kind: FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None },
        },
        FieldDesc {
            name: Key::new("cartesianZ"),
            kind: FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None },
        },
        FieldDesc {
            name: Key::new("cartesianInvalidState"),
            kind: FieldKind::Integer { minimum: Some(0), maximum: Some(1) },
        },
        FieldDesc {
            name: Key::new("intensity"),
            kind: FieldKind::Float { precision: Some(Precision::Single), minimum: None, maximum: None },
        },
        FieldDesc { name: Key::new("colorRed"), kind: FieldKind::Integer { minimum: Some(0), maximum: Some(65535) } },
        FieldDesc { name: Key::new("colorGreen"), kind: FieldKind::Integer { minimum: Some(0), maximum: Some(65535) } },
        FieldDesc { name: Key::new("colorBlue"), kind: FieldKind::Integer { minimum: Some(0), maximum: Some(65535) } },
        FieldDesc { name: Key::new("isColorInvalid"), kind: FieldKind::Integer { minimum: Some(0), maximum: Some(1) } },
        FieldDesc {
            name: Key::prefixed("ext", "cartesianX"),
            kind: FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None },
        },
    ];

    let mut lw = LogicalWriter::new(Cursor::new(Vec::new()), 1024).expect("LogicalWriter");

    // Scan 0 (8-bit colorLimits 0..255):
    // - pt 0: valid (0,0,0), RGB [100, 150, 200], isColorInvalid=0 -> [100, 150, 200]
    // - pt 1: valid (1,0,0), poisoned RGB [65535, 65535, 65535] with isColorInvalid=1 -> [0, 0, 0] (MUST NOT poison scan!)
    // - pt 2: cartesianInvalidState=1 -> skipped
    let b0 = RecordBatch {
        fields: vec![
            FieldColumn::F64(vec![0.0, 1.0, 99.0]),
            FieldColumn::F64(vec![0.0, 0.0, 99.0]),
            FieldColumn::F64(vec![0.0, 0.0, 99.0]),
            FieldColumn::I64(vec![0, 0, 1]),
            FieldColumn::F32(vec![0.25, 0.50, 1.0]),
            FieldColumn::I64(vec![100, 65535, 0]),
            FieldColumn::I64(vec![150, 65535, 0]),
            FieldColumn::I64(vec![200, 65535, 0]),
            FieldColumn::I64(vec![0, 1, 0]),
            FieldColumn::F64(vec![-888.0, -888.0, -888.0]),
        ],
    };
    let mut cw0 = CvecWriter::new(&mut lw, &proto_8bit, 3).expect("cw0");
    cw0.push(&b0).expect("push b0");
    let sref0 = cw0.finish().expect("finish cw0");

    // Scan 1 (16-bit colorLimits 0..65535, +90 deg Z pose + translation (10, 20, 30)):
    // - pt 0: local (2, 0, 0) -> world (10, 22, 30), 16-bit RGB [32896, 16448, 65535] -> [128, 64, 255]
    // - pt 1: local (0, 3, 1) -> world (7, 20, 31), 16-bit RGB [65535, 0, 0] -> [255, 0, 0]
    let b1 = RecordBatch {
        fields: vec![
            FieldColumn::F64(vec![2.0, 0.0]),
            FieldColumn::F64(vec![0.0, 3.0]),
            FieldColumn::F64(vec![0.0, 1.0]),
            FieldColumn::I64(vec![0, 0]),
            FieldColumn::F32(vec![0.75, 1.0]),
            FieldColumn::I64(vec![32896, 65535]),
            FieldColumn::I64(vec![16448, 0]),
            FieldColumn::I64(vec![65535, 0]),
            FieldColumn::I64(vec![0, 0]),
            FieldColumn::F64(vec![777.0, 777.0]),
        ],
    };
    let mut cw1 = CvecWriter::new(&mut lw, &proto_8bit, 2).expect("cw1");
    cw1.push(&b1).expect("push b1");
    let sref1 = cw1.finish().expect("finish cw1");

    let half_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<e57Root type=\"Structure\" xmlns=\"http://www.astm.org/COMMIT/E57/2010-e57-v1.0\" xmlns:ext=\"urn:mm:test\">\n\
  <formatName type=\"String\">ASTM E57 3D Imaging Data File</formatName>\n\
  <guid type=\"String\">{{11111111-2222-3333-4444-555555555555}}</guid>\n\
  <versionMajor type=\"Integer\">1</versionMajor>\n\
  <versionMinor type=\"Integer\">0</versionMinor>\n\
  <data3D type=\"Vector\" allowHeterogeneousChildren=\"1\">\n\
    <vectorChild type=\"Structure\">\n\
      <guid type=\"String\">{{aaaaaaaa-0000-0000-0000-000000000001}}</guid>\n\
      <colorLimits type=\"Structure\">\n\
        <colorRedMinimum type=\"Integer\">0</colorRedMinimum>\n\
        <colorRedMaximum type=\"Integer\">255</colorRedMaximum>\n\
        <colorGreenMinimum type=\"Integer\">0</colorGreenMinimum>\n\
        <colorGreenMaximum type=\"Integer\">255</colorGreenMaximum>\n\
        <colorBlueMinimum type=\"Integer\">0</colorBlueMinimum>\n\
        <colorBlueMaximum type=\"Integer\">255</colorBlueMaximum>\n\
      </colorLimits>\n\
      <points type=\"CompressedVector\" fileOffset=\"{}\" recordCount=\"{}\">\n\
        <prototype type=\"Structure\">\n\
          <cartesianX type=\"Float\"/>\n\
          <cartesianY type=\"Float\"/>\n\
          <cartesianZ type=\"Float\"/>\n\
          <cartesianInvalidState type=\"Integer\" minimum=\"0\" maximum=\"1\"/>\n\
          <intensity type=\"Float\" precision=\"single\"/>\n\
          <colorRed type=\"Integer\" minimum=\"0\" maximum=\"65535\"/>\n\
          <colorGreen type=\"Integer\" minimum=\"0\" maximum=\"65535\"/>\n\
          <colorBlue type=\"Integer\" minimum=\"0\" maximum=\"65535\"/>\n\
          <isColorInvalid type=\"Integer\" minimum=\"0\" maximum=\"1\"/>\n\
          <ext:cartesianX type=\"Float\"/>\n\
        </prototype>\n\
        <codecs type=\"Vector\" allowHeterogeneousChildren=\"1\"/>\n\
      </points>\n\
    </vectorChild>\n\
    <vectorChild type=\"Structure\">\n\
      <guid type=\"String\">{{aaaaaaaa-0000-0000-0000-000000000002}}</guid>\n\
      <pose type=\"Structure\">\n\
        <rotation type=\"Structure\">\n\
          <w type=\"Float\">{half_sqrt2:.17e}</w>\n\
          <x type=\"Float\">0e0</x>\n\
          <y type=\"Float\">0e0</y>\n\
          <z type=\"Float\">{half_sqrt2:.17e}</z>\n\
        </rotation>\n\
        <translation type=\"Structure\">\n\
          <x type=\"Float\">1e1</x>\n\
          <y type=\"Float\">2e1</y>\n\
          <z type=\"Float\">3e1</z>\n\
        </translation>\n\
      </pose>\n\
      <colorLimits type=\"Structure\">\n\
        <colorRedMinimum type=\"Integer\">0</colorRedMinimum>\n\
        <colorRedMaximum type=\"Integer\">65535</colorRedMaximum>\n\
        <colorGreenMinimum type=\"Integer\">0</colorGreenMinimum>\n\
        <colorGreenMaximum type=\"Integer\">65535</colorGreenMaximum>\n\
        <colorBlueMinimum type=\"Integer\">0</colorBlueMinimum>\n\
        <colorBlueMaximum type=\"Integer\">65535</colorBlueMaximum>\n\
      </colorLimits>\n\
      <points type=\"CompressedVector\" fileOffset=\"{}\" recordCount=\"{}\">\n\
        <prototype type=\"Structure\">\n\
          <cartesianX type=\"Float\"/>\n\
          <cartesianY type=\"Float\"/>\n\
          <cartesianZ type=\"Float\"/>\n\
          <cartesianInvalidState type=\"Integer\" minimum=\"0\" maximum=\"1\"/>\n\
          <intensity type=\"Float\" precision=\"single\"/>\n\
          <colorRed type=\"Integer\" minimum=\"0\" maximum=\"65535\"/>\n\
          <colorGreen type=\"Integer\" minimum=\"0\" maximum=\"65535\"/>\n\
          <colorBlue type=\"Integer\" minimum=\"0\" maximum=\"65535\"/>\n\
          <isColorInvalid type=\"Integer\" minimum=\"0\" maximum=\"1\"/>\n\
          <ext:cartesianX type=\"Float\"/>\n\
        </prototype>\n\
        <codecs type=\"Vector\" allowHeterogeneousChildren=\"1\"/>\n\
      </points>\n\
    </vectorChild>\n\
  </data3D>\n\
</e57Root>\n",
        sref0.offset, sref0.records, sref1.offset, sref1.records
    );
    let xml_at = lw.physical_position().expect("xml pos");
    lw.append(xml.as_bytes()).expect("append XML");
    let (cur, _) = lw.finish(xml_at, xml.len() as u64).expect("finish E57");
    let e57_bytes = cur.into_inner();

    let store = MemStore::new();
    let cfg = OocIngestConfig {
        writer: WriterConfig { max_chunk_points: 2, spill_budget: 16 * 1024 * 1024 },
        ..OocIngestConfig::default()
    };
    let res = stream_e57_to_ooc(Cursor::new(&e57_bytes), &store, &spill_dir, &cfg).expect("stream E57");
    assert_eq!(res.scan_count, 2);
    assert_eq!(res.skipped_invalid_points, 1);
    assert_eq!(res.manifest.n_points, 4);
    assert_eq!(res.manifest.scan_origins.len(), 1);
    assert_eq!(res.manifest.scan_origins[0].0, 1);

    // Verify per-scan heterogeneous color scaling + isColorInvalid isolation!
    let full = to_memory(&res.manifest, &store, 4 * 1024 * 1024).expect("reconstruct E57 cloud");
    let colours = full.attributes().colour.as_deref().expect("RGB channel preserved");
    assert_eq!(colours[0], [100, 150, 200], "Scan 0 8-bit color must not be crushed by Scan 1 16-bit range");
    assert_eq!(colours[1], [0, 0, 0], "isColorInvalid=1 row must zero color without poisoning Scan 0");
    assert_eq!(colours[2], [128, 64, 255], "Scan 1 16-bit color must scale cleanly to 8-bit");
    assert_eq!(colours[3], [255, 0, 0]);

    let cache = ChunkCache::new(4 * 1024 * 1024);
    let query = FullResMetroQuery::open_verified(&res.manifest, &store, &cache, 4 * 1024 * 1024).expect("verified idx");
    let nn = query.knn([10.0, 22.0, 30.0], 1).expect("knn");
    assert_eq!(nn.len(), 1);
    assert_eq!(nn[0].index, 2);
    assert!(nn[0].dist2 < 1e-24, "exact transformed point distance sq: {}", nn[0].dist2);

    let rad = query.radius([0.0, 0.0, 0.0], 1.5).expect("radius");
    assert_eq!(rad.len(), 2);

    let bx = query.in_box(&Aabb::new([6.5, 19.5, 29.5], [10.5, 22.5, 31.5]).unwrap()).expect("in_box");
    assert_eq!(bx, vec![2, 3]);
}

fn camera_view(eye: [f64; 3], target: [f64; 3]) -> ViewState {
    let mut v = default_view_state(1280, 720);
    v.camera = Camera {
        eye_m: eye,
        target_m: target,
        up: [0.0, 0.0, 1.0],
        projection: Projection::Perspective { fov_y_rad: std::f64::consts::FRAC_PI_3 },
        near_m: 0.01,
        far_m: 500.0,
    };
    v
}

#[test]
fn view_frustum_page_streamer_enforces_lru_eviction_zero_overlap_and_determinism() {
    let tmp = TempDirGuard::new("lod-stream");
    let spill_dir = tmp.path().join("spill");
    let count: u32 = 40_000;
    let mut las_bytes = Vec::new();
    write_las_format0_stream(&mut las_bytes, [0.001, 0.001, 0.001], [0.0, 0.0, 0.0], count, |i| {
        let xi = ((i.wrapping_mul(2_654_435_761)) % 10_000) as i32;
        let yi = ((i.wrapping_mul(1_597_334_677)) % 10_000) as i32;
        let zi = ((i.wrapping_mul(3_266_489_917)) % 10_000) as i32;
        ([xi, yi, zi], 0)
    });

    let store = MemStore::new();
    let ingest_cfg = OocIngestConfig {
        writer: WriterConfig { max_chunk_points: 1_024, spill_budget: 16 * 1024 * 1024 },
        preserve_channels: false,
        batch_points: 4_096,
        ..OocIngestConfig::default()
    };
    let ingested = stream_las_to_ooc(Cursor::new(&las_bytes), &store, &spill_dir, &ingest_cfg).expect("ingest");

    // 240 KiB page budget & 128 KiB per-frame upload cap fits root + 8 depth-1 octants + 1 refined
    // corner (~199 KiB), so panning across corners forces multi-level refinement AND real LRU evictions!
    let stream_cfg =
        StreamerConfig { budget_bytes: 240 * 1024, per_frame_upload_bytes: 128 * 1024, point_budget: 6_500 };
    let lod_params = LodParams { seed: 42, node_budget: 128 };

    type FrameTrace = (Vec<u64>, Vec<u64>, Vec<u64>, u64);
    let run_trajectory = || -> Vec<FrameTrace> {
        let mut streamer =
            OocPageStreamer::from_manifest(&ingested.manifest, &store, lod_params, 8 * 1024 * 1024, stream_cfg, None)
                .expect("build OocPageStreamer");
        let trajectory = [
            camera_view([5.0, -20.0, 5.0], [5.0, 5.0, 5.0]),
            camera_view([5.0, -8.0, 5.0], [5.0, 5.0, 5.0]),
            camera_view([1.0, -0.5, 2.5], [1.0, 1.0, 1.0]),
            camera_view([1.0, -0.2, 2.0], [1.0, 1.0, 1.0]),
            camera_view([1.0, -0.1, 1.6], [1.0, 1.0, 1.0]),
            camera_view([9.0, 7.5, 9.5], [9.0, 9.0, 9.0]),
            camera_view([9.0, 8.2, 9.2], [9.0, 9.0, 9.0]),
            camera_view([9.0, 8.4, 9.1], [9.0, 9.0, 9.0]),
            camera_view([1.0, 7.5, 2.0], [1.0, 9.0, 1.0]),
            camera_view([1.0, 8.2, 1.8], [1.0, 9.0, 1.0]),
            camera_view([9.0, -0.5, 2.0], [9.0, 1.0, 1.0]),
            camera_view([9.0, 0.2, 1.8], [9.0, 1.0, 1.0]),
        ];
        let mut log = Vec::new();
        for view in &trajectory {
            let f = streamer.step_frame(view).expect("step_frame");
            assert!(
                f.resident_bytes <= stream_cfg.budget_bytes,
                "resident {} B exceeded budget {} B",
                f.resident_bytes,
                stream_cfg.budget_bytes
            );
            assert!(
                f.uploaded_bytes <= stream_cfg.per_frame_upload_bytes,
                "uploaded {} B exceeded per-frame cap {} B",
                f.uploaded_bytes,
                stream_cfg.per_frame_upload_bytes
            );
            assert!(f.cut.stats.displayed <= stream_cfg.point_budget);
            assert!(
                !has_ancestor_descendant_overlap(&f.cut.draw),
                "LOD cut has ancestor/descendant overlap: {:?}",
                f.cut.draw
            );
            assert!(streamer.resident_page(0).is_some(), "pinned root 0 must never be evicted");
            for &id in &f.cut.draw {
                assert!(streamer.resident_page(id).is_some(), "drawn page {id} must be resident");
            }
            log.push((f.cut.draw, f.uploaded_pages, f.evicted_pages, f.resident_bytes));
        }
        log
    };

    let run1 = run_trajectory();
    let run2 = run_trajectory();
    assert_eq!(run1, run2, "view-frustum streaming cuts and LRU evictions must be 100% deterministic");
    let total_uploaded: usize = run1.iter().map(|r| r.1.len()).sum();
    let total_evicted: usize = run1.iter().map(|r| r.2.len()).sum();
    let max_draw_len: usize = run1.iter().map(|r| r.0.len()).max().unwrap_or(0);
    assert!(total_uploaded > 8, "expected dynamic page uploads along zoom trajectory, got {total_uploaded}");
    assert!(max_draw_len > 1, "expected LOD cut to refine beyond pinned root 0, got max_draw_len={max_draw_len}");
    assert!(total_evicted > 0, "expected real LRU evictions under tight 240 KiB budget, got {total_evicted}");
}

#[test]
fn streamer_memoizes_corrupt_leaf_and_oversized_pages_without_infinite_misses() {
    let tmp = TempDirGuard::new("streamer-edge");
    let spill_dir = tmp.path().join("spill");
    let mut las_bytes = Vec::new();
    write_las_format0_stream(&mut las_bytes, [0.001, 0.001, 0.001], [0.0, 0.0, 0.0], 8_000, |i| {
        let xi = ((i.wrapping_mul(2_654_435_761)) % 10_000) as i32;
        let yi = ((i.wrapping_mul(1_597_334_677)) % 10_000) as i32;
        let zi = ((i.wrapping_mul(3_266_489_917)) % 10_000) as i32;
        ([xi, yi, zi], 0)
    });

    let store = MemStore::new();
    let ingested = stream_las_to_ooc(
        Cursor::new(&las_bytes),
        &store,
        &spill_dir,
        &OocIngestConfig {
            writer: WriterConfig { max_chunk_points: 1_024, spill_budget: 16 * 1024 * 1024 },
            preserve_channels: false,
            ..OocIngestConfig::default()
        },
    )
    .expect("ingest");

    // Case 1: Oversized page exceeding per_frame_upload_bytes (strictly < single leaf cost, > root cost)
    // MUST be marked failed & unavailable on first miss, and MUST NOT climb cache_misses on repeated frames!
    let tight_cfg = StreamerConfig { budget_bytes: 512 * 1024, per_frame_upload_bytes: 2 * 1024, point_budget: 10_000 };
    let mut s_over = OocPageStreamer::from_manifest(
        &ingested.manifest,
        &store,
        LodParams { seed: 1, node_budget: 32 },
        8 * 1024 * 1024,
        tight_cfg,
        None,
    )
    .expect("streamer with tight per_frame_upload_bytes");
    let view = camera_view([5.0, -5.0, 5.0], [5.0, 5.0, 5.0]);
    // Step until leaves are requested (after small LOD children finish loading)
    let mut saw_unavailable = false;
    let mut prev_misses = 0u64;
    let mut stable_frames = 0u32;
    for _ in 0..12 {
        let f = s_over.step_frame(&view).expect("step");
        if !f.unavailable_pages.is_empty() {
            saw_unavailable = true;
            if f.cache_misses == prev_misses {
                stable_frames += 1;
            }
        }
        prev_misses = f.cache_misses;
    }
    assert!(saw_unavailable, "oversized leaf exceeding per_frame_upload_bytes must report unavailable_pages");
    assert!(!s_over.failed_pages().is_empty(), "oversized pages must be memoized in failed_pages");
    assert!(stable_frames >= 2, "memoized oversized pages must NOT climb cache_misses infinitely");

    // Case 2: Corrupt a leaf blob in the store AFTER building the streamer -> step_frame catches integrity failure,
    // keeps parent drawn without holes, and memoizes the corrupt leaf in failed_pages!
    let ok_cfg =
        StreamerConfig { budget_bytes: 4 * 1024 * 1024, per_frame_upload_bytes: 2 * 1024 * 1024, point_budget: 10_000 };
    let mut s_corrupt = OocPageStreamer::from_manifest(
        &ingested.manifest,
        &store,
        LodParams { seed: 2, node_budget: 32 },
        8 * 1024 * 1024,
        ok_cfg,
        None,
    )
    .expect("build streamer before corruption");
    let target_chunk = ingested.manifest.chunks[0];
    store.replace(target_chunk.blob, vec![0xBA, 0xAD, 0xF0, 0x0D]);
    let mut caught_corrupt = false;
    for _ in 0..8 {
        let f = s_corrupt.step_frame(&view).expect("step with corrupt leaf must not crash");
        assert!(!has_ancestor_descendant_overlap(&f.cut.draw));
        assert!(!f.cut.draw.is_empty(), "parent must remain drawn without holes on corrupt child");
        if f.unavailable_pages.contains(&target_chunk.cell.raw()) {
            caught_corrupt = true;
        }
    }
    assert!(caught_corrupt, "corrupt leaf chunk must be reported in unavailable_pages");
    assert!(s_corrupt.failed_pages().contains(&target_chunk.cell.raw()));
}

#[test]
fn hostile_las_tampered_chunk_and_symlink_defenses_fail_closed() {
    let tmp = TempDirGuard::new("security");
    let spill_dir = tmp.path().join("spill");
    let store = MemStore::new();
    let cfg = OocIngestConfig::default();

    // max_points == Some(0) fails upfront cleanly.
    let err_zero = stream_las_to_ooc(
        Cursor::new(Vec::new()),
        &store,
        &spill_dir,
        &OocIngestConfig { max_points: Some(0), ..OocIngestConfig::default() },
    )
    .expect_err("max_points == Some(0) must fail closed");
    assert_eq!(err_zero.code(), "ooc_stream.decode");

    // Hostile NaN scale in LAS header -> fail closed.
    let mut bad_las = Vec::new();
    write_las_format0_stream(&mut bad_las, [f64::NAN, 0.001, 0.001], [0.0, 0.0, 0.0], 2, |i| ([i as i32, 0, 0], 0));
    let err =
        stream_las_to_ooc(Cursor::new(&bad_las), &store, &spill_dir, &cfg).expect_err("NaN LAS scale must fail closed");
    assert_eq!(err.code(), "ooc_stream.decode");

    // Tampered chunk blob in store -> caught by FullResMetroQuery::open_verified.
    let mut good_las = Vec::new();
    write_las_format0_stream(&mut good_las, [0.001, 0.001, 0.001], [0.0, 0.0, 0.0], 64, |i| {
        ([i as i32 * 10, i as i32 * 5, i as i32], 100)
    });
    let ok = stream_las_to_ooc(
        Cursor::new(&good_las),
        &store,
        &spill_dir,
        &OocIngestConfig {
            writer: WriterConfig { max_chunk_points: 16, spill_budget: 16 * 1024 * 1024 },
            ..OocIngestConfig::default()
        },
    )
    .expect("valid LAS ingest");
    let first_blob = ok.manifest.chunks[0].blob;
    store.replace(first_blob, vec![0xDE, 0xAD, 0xBE, 0xEF]);
    let cache = ChunkCache::new(4 * 1024 * 1024);
    let tamper_err = FullResMetroQuery::open_verified(&ok.manifest, &store, &cache, 4 * 1024 * 1024)
        .err()
        .expect("corrupt chunk blob MUST be rejected fail-closed");
    assert_eq!(tamper_err.code(), "ooc_stream.query");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let real_las = tmp.path().join("real.las");
        fs::write(&real_las, &good_las).unwrap();
        let sym_las = tmp.path().join("sym.las");
        symlink(&real_las, &sym_las).unwrap();
        let err_sym =
            stream_las_file_to_ooc(&sym_las, &store, &spill_dir, &cfg).expect_err("symlink LAS input must be refused");
        assert_eq!(err_sym.code(), "ooc_stream.io");

        let real_dir = tmp.path().join("real_spill");
        fs::create_dir(&real_dir).unwrap();
        let sym_dir = tmp.path().join("sym_spill");
        symlink(&real_dir, &sym_dir).unwrap();

        // Direct symlink, trailing slash (`sym_spill/`), and trailing dot (`sym_spill/.`) MUST ALL be refused!
        for candidate in [sym_dir.clone(), PathBuf::from(format!("{}/", sym_dir.display())), sym_dir.join(".")] {
            let err_dir = stream_las_to_ooc(Cursor::new(&good_las), &store, &candidate, &cfg)
                .expect_err("symlink spill_dir variant must be refused");
            assert_eq!(err_dir.code(), "ooc_stream.io");

            let err_store = open_disk_blob_store(&candidate).expect_err("symlink blob_dir variant must be refused");
            assert_eq!(err_store.code(), "ooc_stream.io");
        }
    }

    // E57 `cfg.io_limits` enforcement: (a) lowered `bytes` cap rejects file; (b) zero-width
    // `minimum == maximum` CVEC zip-bomb with huge `recordCount` + `cartesianInvalidState = 1`
    // is rejected upfront by `io_limits.elements()` without spinning Pass 1!
    let mut lw = LogicalWriter::new(Cursor::new(Vec::new()), 1024).expect("LogicalWriter");
    let bomb_records: u64 = 10_000_000_000;
    let bomb_offset = lw.physical_position().expect("cvec pos");
    // CompressedVector section header (32 bytes = SECTION_HEADER_LEN: type=1, sectionLength=32, dataPhysicalOffset=0, indexPhysicalOffset=0)
    let mut cvec_hdr = [0u8; 32];
    cvec_hdr[0] = 1; // CompressedVector section ID
    cvec_hdr[8..16].copy_from_slice(&32u64.to_le_bytes());
    lw.append(&cvec_hdr).expect("append zero-width cvec header");
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<e57Root type=\"Structure\" xmlns=\"http://www.astm.org/COMMIT/E57/2010-e57-v1.0\">\n\
  <formatName type=\"String\">ASTM E57 3D Imaging Data File</formatName>\n\
  <guid type=\"String\">{{99999999-2222-3333-4444-555555555555}}</guid>\n\
  <versionMajor type=\"Integer\">1</versionMajor>\n\
  <versionMinor type=\"Integer\">0</versionMinor>\n\
  <data3D type=\"Vector\" allowHeterogeneousChildren=\"1\">\n\
    <vectorChild type=\"Structure\">\n\
      <guid type=\"String\">{{bbbbbbbb-0000-0000-0000-000000000001}}</guid>\n\
      <points type=\"CompressedVector\" fileOffset=\"{bomb_offset}\" recordCount=\"{bomb_records}\">\n\
        <prototype type=\"Structure\">\n\
          <cartesianX type=\"Integer\" minimum=\"0\" maximum=\"0\"/>\n\
          <cartesianY type=\"Integer\" minimum=\"0\" maximum=\"0\"/>\n\
          <cartesianZ type=\"Integer\" minimum=\"0\" maximum=\"0\"/>\n\
          <cartesianInvalidState type=\"Integer\" minimum=\"1\" maximum=\"1\"/>\n\
        </prototype>\n\
        <codecs type=\"Vector\" allowHeterogeneousChildren=\"1\"/>\n\
      </points>\n\
    </vectorChild>\n\
  </data3D>\n\
</e57Root>\n"
    );
    let xml_at = lw.physical_position().expect("xml pos");
    lw.append(xml.as_bytes()).expect("append xml");
    let (cur, _) = lw.finish(xml_at, xml.len() as u64).expect("finish e57 bomb");
    let e57_bomb = cur.into_inner();
    assert!(e57_bomb.len() > 512, "expected E57 bomb fixture > 512 bytes, got {}", e57_bomb.len());

    // (a) Lowered byte limit refuses the E57 upfront before reading any page.
    let tight_bytes =
        fid_io_reg::Limits::resolve(fid_io_reg::Principal::Human, &fid_io_reg::LimitRequest::default().bytes(512))
            .expect("resolve bytes limit");
    let err_bytes = stream_e57_to_ooc(
        Cursor::new(&e57_bomb),
        &store,
        &spill_dir,
        &OocIngestConfig { io_limits: tight_bytes, ..OocIngestConfig::default() },
    )
    .expect_err("E57 exceeding lowered io_limits.bytes() must fail closed");
    assert_eq!(err_bytes.code(), "ooc_stream.decode");
    assert!(
        err_bytes.to_string().contains("E57 physical header failed: limit_exceeded: bytes"),
        "expected byte-limit error, got: {err_bytes}"
    );

    // (b) Both lowered and default io_limits.elements() reject the 10e9 zero-width zip-bomb instantaneously!
    let tight_elems = fid_io_reg::Limits::resolve(
        fid_io_reg::Principal::Human,
        &fid_io_reg::LimitRequest::default().elements(10_000),
    )
    .expect("resolve elements limit");
    for bomb_cfg in
        [OocIngestConfig { io_limits: tight_elems, ..OocIngestConfig::default() }, OocIngestConfig::default()]
    {
        let err_bomb = stream_e57_to_ooc(Cursor::new(&e57_bomb), &store, &spill_dir, &bomb_cfg)
            .expect_err("zero-width E57 recordCount exceeding io_limits.elements() must fail closed");
        assert_eq!(err_bomb.code(), "ooc_stream.decode");
        assert!(err_bomb.to_string().contains("io_limits.elements"), "expected element-limit error, got: {err_bomb}");
    }
}
