use super::layout_error;
use fid_geo_ooc::{
    to_chunks, ChannelSet, ChunkManifest, ChunkStore, ChunkWriter, CloudHeader, LayoutParams, PointAttrs, WriterConfig,
};
use fid_geo_types::{Aabb, AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_io_reg::{Budget, IoError, LimitKind, Position};
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Points of one scan, in file order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PointBatch {
    pub points: Vec<[f64; 3]>,
    /// One entry per point with exactly the channels of the scan, or empty for a scan without any.
    pub attrs: Vec<PointAttrs>,
}

/// A scan of the import, in the order of [`PointSink::begin_scan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScanKey(usize);

/// How much memory a sink uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinkConfig {
    /// Points beyond this many bytes, over all scans, go to a temporary file.
    pub memory_bytes: u64,
    /// The cap on the memory that the chunks of a scan in a temporary file are made in.
    pub cap_bytes: u64,
    /// Bytes of points that any import may have, however small its file is.
    pub small_file_bytes: u64,
    /// The most bytes of points of one scan: a command holds a cloud in memory.
    pub scan_bytes: u64,
}
impl Default for SinkConfig {
    fn default() -> SinkConfig {
        SinkConfig { memory_bytes: 64 << 20, cap_bytes: 1 << 30, small_file_bytes: 1 << 30, scan_bytes: 2 << 30 }
    }
}
impl SinkConfig {
    /// The most bytes of points for `read` bytes of file. The points of a file can take more room than
    /// the file, but a file that makes them thousands of times larger is there to fill the disk.
    pub fn most_bytes(&self, read: u64) -> u64 {
        self.small_file_bytes.max(read.saturating_mul(POINTS_PER_FILE))
    }
}

/// Bytes of points for each byte of the file. A point in memory has 24 to 65 bytes, and the scans of
/// real instruments have noise, which no coding brings below about a byte.
const POINTS_PER_FILE: u64 = 64;

/// One scan in the chunk store. Nothing refers to its chunks until the import commits.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedCloud {
    pub scan: ScanKey,
    pub manifest: ChunkManifest,
}

/// A folder for this process alone, removed with everything in it.
pub(crate) struct TempDir(PathBuf);
impl TempDir {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn new() -> std::io::Result<TempDir> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let name = format!("fid-cloud-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let dir = std::env::temp_dir().join(name);
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(TempDir(dir)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Scan {
    channels: ChannelSet,
    points: u64,
    low: [f64; 3],
    high: [f64; 3],
    /// Records that are not in `file` yet.
    buffer: Vec<u8>,
    file: Option<PathBuf>,
}

/// Collects the points of an import. Dropping it before [`PointSink::commit`] discards them.
pub struct PointSink {
    config: SinkConfig,
    frame: FrameRef,
    scans: Vec<Scan>,
    resident: u64,
    /// Bytes of points so far, in memory or not.
    total: u64,
    charged: u64,
    dir: Option<TempDir>,
}

impl std::fmt::Debug for PointSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PointSink").field("scans", &self.scans.len()).field("resident", &self.resident).finish()
    }
}

fn io(at: Position) -> impl Fn(std::io::Error) -> IoError {
    move |e| IoError::Io { kind: e.kind(), at }
}

impl PointSink {
    pub fn new(frame: FrameRef, config: SinkConfig) -> PointSink {
        PointSink { config, frame, scans: Vec::new(), resident: 0, total: 0, charged: 0, dir: None }
    }

    /// Starts a scan whose points all carry `channels`.
    pub fn begin_scan(&mut self, channels: ChannelSet) -> ScanKey {
        self.scans.push(Scan {
            channels,
            points: 0,
            low: [f64::INFINITY; 3],
            high: [f64::NEG_INFINITY; 3],
            buffer: Vec::new(),
            file: None,
        });
        ScanKey(self.scans.len() - 1)
    }

    /// Points in `scan` so far.
    pub fn points(&self, scan: ScanKey) -> u64 {
        self.scans.get(scan.0).map_or(0, |s| s.points)
    }

    /// The folder of the points that are not in memory, if there are any.
    pub fn spill_dir(&self) -> Option<&Path> {
        self.dir.as_ref().map(|d| d.0.as_path())
    }

    /// Bytes of points held in memory.
    pub fn resident_bytes(&self) -> u64 {
        self.resident
    }

    /// Adds `batch` to the end of `scan`. Batches of several scans may alternate. `at` is how far the
    /// file has been read: see [`SinkConfig::most_bytes`].
    pub fn push(
        &mut self,
        scan: ScanKey,
        batch: &PointBatch,
        budget: &mut Budget,
        at: Position,
    ) -> Result<(), IoError> {
        let target = self.scans.get_mut(scan.0).ok_or(IoError::Malformed { at, reason: "unknown_scan" })?;
        let bare = batch.attrs.is_empty() && target.channels == ChannelSet::EMPTY;
        if !bare && batch.attrs.len() != batch.points.len() {
            return Err(IoError::Malformed { at, reason: "attribute_count" });
        }
        let count = batch.points.len() as u64;
        budget.charge_elements(count, at)?;
        let added = count.saturating_mul(record_bytes(target.channels));
        let most = self.config.most_bytes(at.byte);
        self.total = self.total.saturating_add(added);
        if self.total > most {
            return Err(IoError::LimitExceeded { limit: LimitKind::Bytes, value: most, at });
        }
        self.resident = self.resident.saturating_add(added);
        if self.resident > self.charged {
            budget.charge_alloc(self.resident - self.charged, at)?;
            self.charged = self.resident;
        }
        target.buffer.try_reserve(added as usize).map_err(|_| IoError::Io { kind: ErrorKind::OutOfMemory, at })?;
        let none = PointAttrs::default();
        for (i, p) in batch.points.iter().enumerate() {
            if !p.iter().all(|v| v.is_finite()) {
                return Err(IoError::Malformed { at, reason: "non_finite_coordinate" });
            }
            for ((low, high), v) in target.low.iter_mut().zip(&mut target.high).zip(p) {
                *low = low.min(*v);
                *high = high.max(*v);
            }
            put(&mut target.buffer, *p, batch.attrs.get(i).unwrap_or(&none), target.channels)
                .ok_or(IoError::Malformed { at, reason: "attribute_missing" })?;
        }
        target.points += count;
        if self.resident > self.config.memory_bytes {
            self.spill(at)?;
        }
        Ok(())
    }

    fn spill(&mut self, at: Position) -> Result<(), IoError> {
        let dir = match &mut self.dir {
            Some(dir) => dir,
            empty => empty.insert(TempDir::new().map_err(io(at))?),
        };
        for (i, scan) in self.scans.iter_mut().enumerate().filter(|(_, s)| !s.buffer.is_empty()) {
            let path = scan.file.get_or_insert_with(|| dir.0.join(format!("scan-{i}")));
            let mut file = OpenOptions::new().create(true).append(true).open(path).map_err(io(at))?;
            file.write_all(&scan.buffer).map_err(io(at))?;
            scan.buffer = Vec::new();
        }
        self.resident = 0;
        Ok(())
    }

    /// The first scan that no command could load: how many points it has, and how many it could have.
    pub fn too_large(&self) -> Option<[u64; 2]> {
        let most = |s: &Scan| self.config.scan_bytes / record_bytes(s.channels).max(1);
        self.scans.iter().find(|s| s.points > most(s)).map(|s| [s.points, most(s)])
    }

    /// Memory that [`PointSink::commit`] needs beyond what `push` charged to its budget. The caller
    /// charges it first.
    pub fn commit_memory(&self) -> u64 {
        match self.dir {
            // The buffers of `push` are free again.
            Some(_) => self.config.cap_bytes.saturating_sub(self.charged),
            // The largest scan once more as columns, and once as a chunk.
            None => self.scans.iter().map(|s| s.buffer.len() as u64).max().unwrap_or(0).saturating_mul(2),
        }
    }

    /// Writes the chunks of every scan to `store`, in the order the scans began. A scan without
    /// points has no cloud and is left out.
    pub fn commit(mut self, store: &dyn ChunkStore, at: Position) -> Result<Vec<StagedCloud>, IoError> {
        if self.dir.is_some() {
            self.spill(at)?;
        }
        let mut out = Vec::new();
        for (i, scan) in std::mem::take(&mut self.scans).into_iter().enumerate().filter(|(_, s)| s.points > 0) {
            let manifest = match (&scan.file, &self.dir) {
                (Some(path), Some(dir)) => self.chunk_file(&scan, path, &dir.0.join(format!("chunks-{i}")), store, at),
                _ => self.chunk_memory(&scan, store, at),
            }?;
            if let Some(path) = &scan.file {
                fs::remove_file(path).map_err(io(at))?;
            }
            out.push(StagedCloud { scan: ScanKey(i), manifest });
        }
        Ok(out)
    }

    fn chunk_memory(&self, scan: &Scan, store: &dyn ChunkStore, at: Position) -> Result<ChunkManifest, IoError> {
        let mut columns = Columns::new(scan.channels);
        let mut rest = scan.buffer.as_slice();
        while !rest.is_empty() {
            let (p, a) = take(&mut rest, scan.channels).ok_or(IoError::Malformed { at, reason: "point_record" })?;
            columns.push(p, &a);
        }
        let cloud = PointCloud::new(self.frame, PointBuffer::new(columns.x, columns.y, columns.z), columns.attrs)
            .map_err(|e| layout_error(e.into(), at))?;
        to_chunks(&cloud, store, &LayoutParams::default()).map_err(|e| layout_error(e, at))
    }

    fn chunk_file(
        &self,
        scan: &Scan,
        path: &Path,
        dir: &Path,
        store: &dyn ChunkStore,
        at: Position,
    ) -> Result<ChunkManifest, IoError> {
        let header = CloudHeader {
            frame: self.frame,
            bounds: Aabb::new(scan.low, scan.high).map_err(|e| layout_error(e.into(), at))?,
            channels: scan.channels,
            scan_origins: Vec::new(),
            grid: None,
        };
        let config = WriterConfig { spill_budget: self.config.cap_bytes, ..WriterConfig::default() };
        let mut writer = ChunkWriter::new(store, dir, header, config).map_err(|e| layout_error(e, at))?;
        let mut file = BufReader::with_capacity(1 << 20, File::open(path).map_err(io(at))?);
        let mut record = vec![0u8; record_bytes(scan.channels) as usize];
        for _ in 0..scan.points {
            file.read_exact(&mut record).map_err(io(at))?;
            let (p, a) =
                take(&mut record.as_slice(), scan.channels).ok_or(IoError::Malformed { at, reason: "point_record" })?;
            writer.push(p, &a).map_err(|e| layout_error(e, at))?;
        }
        writer.finish().map(|(manifest, _)| manifest).map_err(|e| layout_error(e, at))
    }
}

/// Bytes of a record of [`put`]: a point of the layout without its index.
pub(crate) fn record_bytes(channels: ChannelSet) -> u64 {
    channels.record_bytes() - 8
}

/// Appends a record: the coordinates, then the channels of the scan in field order. `None` when the
/// point lacks one.
fn put(out: &mut Vec<u8>, p: [f64; 3], a: &PointAttrs, channels: ChannelSet) -> Option<()> {
    use fid_geo_ooc::Channel::*;
    p.iter().for_each(|v| out.extend(v.to_le_bytes()));
    for channel in channels.iter() {
        match channel {
            Normal => a.normal?.iter().for_each(|v| out.extend(v.to_le_bytes())),
            Intensity => out.extend(a.intensity?.to_le_bytes()),
            Colour => out.extend(a.colour?),
            ScannerId => out.extend(a.scanner_id?.to_le_bytes()),
            TimestampNs => out.extend(a.timestamp_ns?.to_le_bytes()),
            Quality => out.extend(a.quality?.to_le_bytes()),
        }
    }
    Some(())
}

fn bytes<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (head, tail) = rest.split_first_chunk::<N>()?;
    *rest = tail;
    Some(*head)
}

fn vector(rest: &mut &[u8]) -> Option<[f64; 3]> {
    Some([f64::from_le_bytes(bytes(rest)?), f64::from_le_bytes(bytes(rest)?), f64::from_le_bytes(bytes(rest)?)])
}

/// Reads back what [`put`] wrote.
fn take(rest: &mut &[u8], channels: ChannelSet) -> Option<([f64; 3], PointAttrs)> {
    use fid_geo_ooc::Channel::*;
    let p = vector(rest)?;
    let mut a = PointAttrs::default();
    for channel in channels.iter() {
        match channel {
            Normal => a.normal = Some(vector(rest)?),
            Intensity => a.intensity = Some(f32::from_le_bytes(bytes(rest)?)),
            Colour => a.colour = Some(bytes(rest)?),
            ScannerId => a.scanner_id = Some(u32::from_le_bytes(bytes(rest)?)),
            TimestampNs => a.timestamp_ns = Some(i64::from_le_bytes(bytes(rest)?)),
            Quality => a.quality = Some(u16::from_le_bytes(bytes(rest)?)),
        }
    }
    Some((p, a))
}

#[derive(Default)]
struct Columns {
    x: Vec<f64>,
    y: Vec<f64>,
    z: Vec<f64>,
    attrs: AttributeSet,
}
impl Columns {
    fn new(channels: ChannelSet) -> Columns {
        use fid_geo_ooc::Channel::*;
        let has = |c| channels.contains(c);
        let attrs = AttributeSet {
            normal: has(Normal).then(Default::default),
            intensity: has(Intensity).then(Vec::new),
            colour: has(Colour).then(Vec::new),
            scanner_id: has(ScannerId).then(Vec::new),
            timestamp_ns: has(TimestampNs).then(Vec::new),
            quality: has(Quality).then(Vec::new),
            ..AttributeSet::default()
        };
        Columns { attrs, ..Columns::default() }
    }
    fn push(&mut self, [x, y, z]: [f64; 3], a: &PointAttrs) {
        fn add<T>(column: &mut Option<Vec<T>>, value: Option<T>) {
            if let (Some(column), Some(value)) = (column, value) {
                column.push(value);
            }
        }
        self.x.push(x);
        self.y.push(y);
        self.z.push(z);
        if let (Some(columns), Some(n)) = (&mut self.attrs.normal, a.normal) {
            columns.iter_mut().zip(n).for_each(|(c, v)| c.push(v));
        }
        add(&mut self.attrs.intensity, a.intensity);
        add(&mut self.attrs.colour, a.colour);
        add(&mut self.attrs.scanner_id, a.scanner_id);
        add(&mut self.attrs.timestamp_ns, a.timestamp_ns);
        add(&mut self.attrs.quality, a.quality);
    }
}
