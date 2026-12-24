//! Bounded-memory streaming LAS and ASTM E57 ingest directly into `fid-geo-ooc::ChunkWriter`
//! and `fid-store::BlobStore` (zero full-cloud heap materialization, `D0` canonical bounds).
//!
//! By default `Limits::DEFAULT` caps single-file reads at 64 GiB and `2^32` elements; callers
//! working with larger inputs can pass custom limits via [`OocIngestConfig::io_limits`].

#![forbid(unsafe_code)]

use crate::error::OocStreamError;
use fid_geo_frame::LengthUnit;
use fid_geo_ooc::{
    put_manifest, Channel, ChannelSet, ChunkManifest, ChunkStore, ChunkWriter, CloudHeader, PointAttrs, WriterConfig,
    WriterStats,
};
use fid_geo_types::{Aabb, FrameRef};
use fid_io_e57::cvec::{CvecOptions, CvecReader, FieldColumn};
use fid_io_e57::xml::{read_section, FieldKind, Pose as E57Pose, Scalar, ScanDesc};
use fid_io_e57::{LogicalReader, ReaderOptions as E57Options};
use fid_io_las::quant::{Axis as LasAxis, QuantPlan};
use fid_io_las::{LasReader, ReaderOptions as LasOptions};
use fid_io_reg::prov::to_metres;
use fid_io_reg::{Budget, LimitRequest, Limits, Principal};
use fid_store::BlobStore;
use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

/// Default points decoded per streaming LAS batch (65,536 points ≈ 4 MiB transient buffer).
pub const DEFAULT_STREAM_BATCH_POINTS: usize = 65_536;

/// Configuration for streaming LAS/E57 ingest into `fid-geo-ooc`.
#[derive(Debug, Clone)]
pub struct OocIngestConfig {
    /// Coordinate unit of the source cloud (`LengthUnit::M` default for LAS/E57).
    pub unit: LengthUnit,
    /// Coordinate frame attached to the resulting `ChunkManifest`.
    pub frame: FrameRef,
    /// Out-of-core chunk writer split threshold and spill memory budget.
    pub writer: WriterConfig,
    /// Whether to preserve `Intensity` and `Colour` attribute channels when present.
    pub preserve_channels: bool,
    /// Points decoded per streaming LAS batch.
    pub batch_points: usize,
    /// Optional point cap (e.g., for preview/bounded workflows); `None` streams all points.
    pub max_points: Option<u64>,
    /// Reader harness limits (`Limits::DEFAULT` = 64 GiB bytes, `2^32` elements).
    pub io_limits: Limits,
}

impl Default for OocIngestConfig {
    fn default() -> Self {
        Self {
            unit: LengthUnit::M,
            frame: FrameRef::from_bytes([0u8; 16]),
            writer: WriterConfig { max_chunk_points: 65_536, spill_budget: 64 * 1024 * 1024 },
            preserve_channels: true,
            batch_points: DEFAULT_STREAM_BATCH_POINTS,
            max_points: None,
            io_limits: Limits::DEFAULT,
        }
    }
}

/// Output of a completed out-of-core streaming ingest run.
#[derive(Debug, Clone)]
pub struct OocIngestResult {
    /// Verified out-of-core `ChunkManifest` stored in the `ChunkStore`.
    pub manifest: ChunkManifest,
    /// Content-addressed store digest of the serialized manifest.
    pub manifest_address: [u8; 32],
    /// Serialized manifest byte length.
    pub manifest_size: u64,
    /// Writer spill, working-memory peak, external-split, and chunk statistics.
    pub writer_stats: WriterStats,
    /// Count of E57 records skipped due to `cartesianInvalidState != 0` or non-finite values.
    pub skipped_invalid_points: u64,
    /// Number of scans that contributed at least one valid point (`1` for LAS).
    pub scan_count: usize,
}

/// Opens (or creates) an on-disk content-addressed `fid-store::BlobStore`, refusing symlinks.
pub fn open_disk_blob_store(dir: &Path) -> Result<BlobStore, OocStreamError> {
    let safe = ensure_safe_dir(dir)?;
    BlobStore::open(&safe).map_err(|e| OocStreamError::Store(e.to_string()))
}

/// Strips trailing `/` and `/.` segments so POSIX `lstat` (`symlink_metadata`) inspects the
/// final path entry itself rather than following a symlink target directory.
fn normalize_dir_path(dir: &Path) -> Result<PathBuf, OocStreamError> {
    if dir.as_os_str().is_empty() {
        return Err(OocStreamError::Config("directory path must not be empty".to_string()));
    }
    let mut out = PathBuf::new();
    for comp in dir.components() {
        match comp {
            Component::CurDir => {
                if out.as_os_str().is_empty() {
                    out.push(".");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(OocStreamError::Config("directory path must not be empty".to_string()));
    }
    Ok(out)
}

/// Ensures `dir` exists as a real non-symlink directory. Normalizes trailing `/` and `/.` before
/// `symlink_metadata`, refuses symlinks on `dir` and its first existing parent when creating new
/// directories (without rejecting OS-level root aliases such as macOS `/var -> /private/var`),
/// and re-verifies `dir` after creation.
pub(crate) fn ensure_safe_dir(dir: &Path) -> Result<PathBuf, OocStreamError> {
    let norm = normalize_dir_path(dir)?;
    if let Ok(meta) = fs::symlink_metadata(&norm) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(OocStreamError::Io(format!("refusing non-directory or symlink path {}", dir.display())));
        }
        return Ok(norm);
    }
    let mut cur = norm.parent();
    while let Some(p) = cur {
        if p.as_os_str().is_empty() {
            break;
        }
        if let Ok(meta) = fs::symlink_metadata(p) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(OocStreamError::Io(format!("refusing non-directory or symlink ancestor {}", p.display())));
            }
            break;
        }
        cur = p.parent();
    }
    fs::create_dir_all(&norm)?;
    let after = fs::symlink_metadata(&norm)?;
    if after.file_type().is_symlink() || !after.is_dir() {
        return Err(OocStreamError::Io(format!(
            "refusing non-directory or symlink path after creation {}",
            dir.display()
        )));
    }
    Ok(norm)
}

fn alloc_spill_subdir(spill_root: &Path) -> Result<PathBuf, OocStreamError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let safe_root = ensure_safe_dir(spill_root)?;
    let id = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    Ok(safe_root.join(format!("ooc-spill-{}-{id}", std::process::id())))
}

/// Opens a regular non-symlink file with post-open metadata verification (`dev`/`ino` match on
/// Unix, `FILE_FLAG_OPEN_REPARSE_POINT` on Windows) to prevent symlink swap TOCTOU.
fn open_regular_file(path: &Path) -> Result<File, OocStreamError> {
    let before =
        fs::symlink_metadata(path).map_err(|e| OocStreamError::Io(format!("cannot stat {}: {e}", path.display())))?;
    if before.file_type().is_symlink() || !before.is_file() {
        return Err(OocStreamError::Io(format!("refusing non-regular or symlink input {}", path.display())));
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path).map_err(|e| OocStreamError::Io(format!("cannot open {}: {e}", path.display())))?;
    let after = file.metadata().map_err(|e| OocStreamError::Io(format!("cannot fstat {}: {e}", path.display())))?;
    if after.file_type().is_symlink() || !after.is_file() {
        return Err(OocStreamError::Io(format!("refusing non-regular or symlink opened input {}", path.display())));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Err(OocStreamError::Io(format!("input file changed during open: {}", path.display())));
        }
    }
    Ok(file)
}

struct RunningBounds {
    min: [f64; 3],
    max: [f64; 3],
    count: u64,
}

impl RunningBounds {
    fn new() -> Self {
        Self { min: [0.0; 3], max: [0.0; 3], count: 0 }
    }

    #[inline]
    fn push(&mut self, p: [f64; 3]) {
        if self.count == 0 {
            self.min = p;
            self.max = p;
        } else {
            for k in 0..3 {
                if p[k].total_cmp(&self.min[k]) == Ordering::Less {
                    self.min[k] = p[k];
                }
                if p[k].total_cmp(&self.max[k]) == Ordering::Greater {
                    self.max[k] = p[k];
                }
            }
        }
        self.count = self.count.saturating_add(1);
    }

    fn finish(self) -> Result<Aabb, OocStreamError> {
        if self.count == 0 {
            return Err(OocStreamError::Decode("input contained zero valid points".to_string()));
        }
        Aabb::new(self.min, self.max).map_err(|e| OocStreamError::Decode(format!("invalid point bounds: {e}")))
    }
}

/// Streams a LAS 1.0–1.4 file from disk directly into `fid-geo-ooc::ChunkWriter` + `ChunkStore`.
pub fn stream_las_file_to_ooc(
    path: &Path,
    store: &dyn ChunkStore,
    spill_dir: &Path,
    cfg: &OocIngestConfig,
) -> Result<OocIngestResult, OocStreamError> {
    let file = open_regular_file(path)?;
    stream_las_to_ooc(file, store, spill_dir, cfg)
}

/// Streams any seekable LAS 1.0–1.4 byte stream directly into `fid-geo-ooc::ChunkWriter` in
/// bounded memory (`Pass 1`: exact verified finite AABB + channel probe; `Pass 2`: chunked spill).
pub fn stream_las_to_ooc<R: Read + Seek>(
    mut reader: R,
    store: &dyn ChunkStore,
    spill_dir: &Path,
    cfg: &OocIngestConfig,
) -> Result<OocIngestResult, OocStreamError> {
    if cfg.max_points == Some(0) {
        return Err(OocStreamError::Decode("max_points is 0; input produces zero points".to_string()));
    }
    let run_spill = alloc_spill_subdir(spill_dir)?;
    let batch_points = cfg.batch_points.max(1);
    let las_opts = LasOptions { limits: cfg.io_limits, batch_points, ..LasOptions::default() };

    // Pass 1: fail-closed quantization validation + streaming exact AABB + kept-point channel probe.
    reader.seek(SeekFrom::Start(0))?;
    let mut r1 =
        LasReader::open_with(&mut reader, las_opts).map_err(|e| OocStreamError::Decode(format!("LAS open: {e}")))?;
    let r1_scale = r1.header().scale;
    let r1_offset = r1.header().offset;
    let plan = QuantPlan::from_header(r1.header())
        .map_err(|e| OocStreamError::Decode(format!("LAS quantization header invalid: {e}")))?;

    let mut bounds = RunningBounds::new();
    let mut has_rgb = false;
    let mut max_rgb_u16 = 0u16;
    let mut seen = 0u64;

    while let Some(batch) = r1.next_batch().map_err(|e| OocStreamError::Decode(format!("LAS pass 1 batch: {e}")))? {
        let rgb_col = if cfg.preserve_channels { batch.attrs.rgb.as_deref() } else { None };
        let n = batch.xi.len();
        for i in 0..n {
            if cfg.max_points.is_some_and(|cap| seen >= cap) {
                break;
            }
            let p = decode_las_point(&plan, batch.xi[i], batch.yi[i], batch.zi[i], cfg.unit, seen)?;
            bounds.push(p);
            if let Some(rgb) = rgb_col.and_then(|c| c.get(i)) {
                has_rgb = true;
                max_rgb_u16 = max_rgb_u16.max(rgb[0]).max(rgb[1]).max(rgb[2]);
            }
            seen = seen.saturating_add(1);
        }
        if cfg.max_points.is_some_and(|cap| seen >= cap) {
            break;
        }
    }
    drop(r1);
    let aabb = bounds.finish()?;

    let mut channels = ChannelSet::EMPTY;
    if cfg.preserve_channels {
        channels = channels.with(Channel::Intensity);
        if has_rgb {
            channels = channels.with(Channel::Colour);
        }
    }
    let header = CloudHeader { frame: cfg.frame, bounds: aabb, channels, scan_origins: Vec::new(), grid: None };
    let mut writer = ChunkWriter::new(store, &run_spill, header, cfg.writer)?;

    // Pass 2: stream batches straight into `ChunkWriter` (never holds full cloud in RAM).
    reader.seek(SeekFrom::Start(0))?;
    let mut r2 =
        LasReader::open_with(&mut reader, las_opts).map_err(|e| OocStreamError::Decode(format!("LAS reopen: {e}")))?;
    if r2.header().scale != r1_scale || r2.header().offset != r1_offset {
        return Err(OocStreamError::Decode("LAS header quantization changed between streaming passes".to_string()));
    }
    let shift_rgb = max_rgb_u16 > 255;
    let mut pushed = 0u64;

    while let Some(batch) = r2.next_batch().map_err(|e| OocStreamError::Decode(format!("LAS pass 2 batch: {e}")))? {
        let n = batch.xi.len();
        for i in 0..n {
            if cfg.max_points.is_some_and(|cap| pushed >= cap) {
                break;
            }
            let p = decode_las_point(&plan, batch.xi[i], batch.yi[i], batch.zi[i], cfg.unit, pushed)?;
            let mut attrs = PointAttrs::default();
            if cfg.preserve_channels {
                let inten = batch.attrs.intensity.get(i).copied().unwrap_or(0);
                attrs.intensity = Some(f32::from(inten) / 65535.0);
                if has_rgb {
                    let [r, g, b] = batch.attrs.rgb.as_ref().and_then(|v| v.get(i)).copied().unwrap_or([0, 0, 0]);
                    attrs.colour = Some(if shift_rgb {
                        [(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8]
                    } else {
                        [r as u8, g as u8, b as u8]
                    });
                }
            }
            writer.push(p, &attrs)?;
            pushed = pushed.saturating_add(1);
        }
        if cfg.max_points.is_some_and(|cap| pushed >= cap) {
            break;
        }
    }
    drop(r2);
    if pushed != seen {
        return Err(OocStreamError::Decode(format!(
            "LAS point count changed between passes (pass1={seen}, pass2={pushed})"
        )));
    }

    let (manifest, writer_stats) = writer.finish()?;
    let (manifest_address, manifest_size) = put_manifest(store, &manifest)?;
    Ok(OocIngestResult {
        manifest,
        manifest_address,
        manifest_size,
        writer_stats,
        skipped_invalid_points: 0,
        scan_count: 1,
    })
}

#[inline]
fn decode_las_point(
    plan: &QuantPlan,
    xi: i32,
    yi: i32,
    zi: i32,
    unit: LengthUnit,
    idx: u64,
) -> Result<[f64; 3], OocStreamError> {
    let x = to_metres(plan.decode(LasAxis::X, xi), unit)
        .map_err(|e| OocStreamError::Decode(format!("LAS point {idx} X non-finite: {e}")))?;
    let y = to_metres(plan.decode(LasAxis::Y, yi), unit)
        .map_err(|e| OocStreamError::Decode(format!("LAS point {idx} Y non-finite: {e}")))?;
    let z = to_metres(plan.decode(LasAxis::Z, zi), unit)
        .map_err(|e| OocStreamError::Decode(format!("LAS point {idx} Z non-finite: {e}")))?;
    Ok([x, y, z])
}

/// Streams an ASTM E57 file from disk directly into `fid-geo-ooc::ChunkWriter` + `ChunkStore`.
pub fn stream_e57_file_to_ooc(
    path: &Path,
    store: &dyn ChunkStore,
    spill_dir: &Path,
    cfg: &OocIngestConfig,
) -> Result<OocIngestResult, OocStreamError> {
    let file = open_regular_file(path)?;
    stream_e57_to_ooc(file, store, spill_dir, cfg)
}

#[derive(Debug, Clone, Copy)]
struct ValidatedPose {
    q: [f64; 4],
    t: [f64; 3],
}

impl ValidatedPose {
    fn try_from_e57(p: E57Pose) -> Result<Self, OocStreamError> {
        if !p.q.iter().all(|v| v.is_finite()) || !p.t.iter().all(|v| v.is_finite()) {
            return Err(OocStreamError::Decode(
                "E57 scan pose contains non-finite quaternion or translation".to_string(),
            ));
        }
        let norm = p.quaternion_norm();
        if !norm.is_finite() || norm <= 1e-12 {
            return Err(OocStreamError::Decode("E57 scan pose quaternion has zero norm".to_string()));
        }
        Ok(Self { q: [p.q[0] / norm, p.q[1] / norm, p.q[2] / norm, p.q[3] / norm], t: p.t })
    }

    #[inline]
    fn apply(&self, v: [f64; 3]) -> [f64; 3] {
        let [w, qx, qy, qz] = self.q;
        let t0 = [qy * v[2] - qz * v[1] + w * v[0], qz * v[0] - qx * v[2] + w * v[1], qx * v[1] - qy * v[0] + w * v[2]];
        let cross = [qy * t0[2] - qz * t0[1], qz * t0[0] - qx * t0[2], qx * t0[1] - qy * t0[0]];
        [v[0] + 2.0 * cross[0] + self.t[0], v[1] + 2.0 * cross[1] + self.t[1], v[2] + 2.0 * cross[2] + self.t[2]]
    }
}

#[derive(Debug, Clone, Copy)]
struct E57ScanColumns {
    x: usize,
    y: usize,
    z: usize,
    invalid: Option<usize>,
    intensity: Option<usize>,
    intensity_invalid: Option<usize>,
    r: Option<usize>,
    g: Option<usize>,
    b: Option<usize>,
    color_invalid: Option<usize>,
}

fn locate_e57_columns(scan: &ScanDesc) -> Option<E57ScanColumns> {
    let (mut x, mut y, mut z) = (None, None, None);
    let (mut invalid, mut intensity, mut intensity_invalid) = (None, None, None);
    let (mut r, mut g, mut b, mut color_invalid) = (None, None, None, None);
    for (idx, field) in scan.prototype.iter().enumerate() {
        // Strict default E57 namespace isolation: ignore extension fields (`ext:*`).
        if field.name.prefix.is_some() {
            continue;
        }
        match field.name.local.as_str() {
            "cartesianX" => x = Some(idx),
            "cartesianY" => y = Some(idx),
            "cartesianZ" => z = Some(idx),
            "cartesianInvalidState" => invalid = Some(idx),
            "intensity" => intensity = Some(idx),
            "isIntensityInvalid" => intensity_invalid = Some(idx),
            "colorRed" => r = Some(idx),
            "colorGreen" => g = Some(idx),
            "colorBlue" => b = Some(idx),
            "isColorInvalid" => color_invalid = Some(idx),
            _ => {}
        }
    }
    Some(E57ScanColumns { x: x?, y: y?, z: z?, invalid, intensity, intensity_invalid, r, g, b, color_invalid })
}

fn scalar_to_f64(s: Scalar) -> Option<f64> {
    let v = match s {
        Scalar::Integer(i) => i as f64,
        Scalar::Float(f) => f,
        Scalar::ScaledInteger { raw, scale, offset } => (raw as f64) * scale.unwrap_or(1.0) + offset.unwrap_or(0.0),
    };
    v.is_finite().then_some(v)
}

fn declared_scan_color_max(scan: &ScanDesc, cols: E57ScanColumns) -> Option<f64> {
    if let Some(lim) = scan.color_limits {
        let mut hi = 0.0f64;
        for s in [lim.red.maximum, lim.green.maximum, lim.blue.maximum] {
            if let Some(v) = scalar_to_f64(s) {
                if v > hi {
                    hi = v;
                }
            }
        }
        if hi > 0.0 {
            return Some(hi);
        }
    }
    let (Some(cr), Some(cg), Some(cb)) = (cols.r, cols.g, cols.b) else {
        return None;
    };
    let mut hi = 0.0f64;
    for idx in [cr, cg, cb] {
        let field_max = match scan.prototype.get(idx).map(|f| f.kind) {
            Some(FieldKind::Integer { maximum: Some(m), .. }) => Some(m as f64),
            Some(FieldKind::ScaledInteger { maximum: Some(m), scale, offset, .. }) => {
                Some((m as f64) * scale.unwrap_or(1.0) + offset.unwrap_or(0.0))
            }
            Some(FieldKind::Float { maximum: Some(m), .. }) => Some(m),
            _ => None,
        };
        if let Some(v) = field_max {
            if v.is_finite() && v > hi {
                hi = v;
            }
        }
    }
    (hi > 0.0).then_some(hi)
}

/// Fail-closed invalid-flag check: non-zero numeric values and non-finite values are treated as invalid.
#[inline]
fn is_flag_nonzero(col: &FieldColumn, row: usize) -> bool {
    match col {
        FieldColumn::I64(v) => v.get(row).copied().unwrap_or(0) != 0,
        FieldColumn::F64(v) => v.get(row).copied().is_some_and(|x| !x.is_finite() || x != 0.0),
        FieldColumn::F32(v) => v.get(row).copied().is_some_and(|x| !x.is_finite() || x != 0.0),
        FieldColumn::Scaled(s) => s.values().get(row).copied().is_some_and(|x| !x.is_finite() || x != 0.0),
    }
}

#[inline]
fn col_f64(col: &FieldColumn, row: usize) -> Option<f64> {
    match col {
        FieldColumn::F64(v) => v.get(row).copied(),
        FieldColumn::F32(v) => v.get(row).copied().map(f64::from),
        FieldColumn::I64(v) => v.get(row).copied().map(|n| n as f64),
        FieldColumn::Scaled(s) => s.values().get(row).copied(),
    }
}

fn color_to_u8(val: f64, scale_max: f64) -> u8 {
    if !val.is_finite() || val <= 0.0 || !scale_max.is_finite() || scale_max <= 0.0 {
        return 0;
    }
    let scaled = if scale_max <= 1.0 { val * 255.0 } else { val * (255.0 / scale_max) };
    scaled.round().clamp(0.0, 255.0) as u8
}

struct E57ScanPlan {
    scan_idx: usize,
    cols: E57ScanColumns,
    pose: Option<ValidatedPose>,
    origin_m: Option<[f64; 3]>,
    declared_color_max: Option<f64>,
    observed_color_max: f64,
    valid_points: u64,
}

impl E57ScanPlan {
    fn color_scale_max(&self) -> f64 {
        if let Some(decl) = self.declared_color_max {
            return decl;
        }
        if self.observed_color_max <= 1.0 {
            1.0
        } else if self.observed_color_max <= 255.0 {
            255.0
        } else {
            65535.0
        }
    }
}

/// Streams any seekable multi-scan ASTM E57 byte stream directly into `fid-geo-ooc::ChunkWriter`
/// in bounded memory, applying `scan.pose`, filtering `cartesianInvalidState != 0`, isolating
/// extension namespaces, and scaling RGB channels per scan (`scan.color_limits` / prototype max).
pub fn stream_e57_to_ooc<R: Read + Seek>(
    reader: R,
    store: &dyn ChunkStore,
    spill_dir: &Path,
    cfg: &OocIngestConfig,
) -> Result<OocIngestResult, OocStreamError> {
    if cfg.max_points == Some(0) {
        return Err(OocStreamError::Decode("max_points is 0; input produces zero points".to_string()));
    }
    let run_spill = alloc_spill_subdir(spill_dir)?;
    let e57_opts = E57Options { max_file_bytes: cfg.io_limits.bytes(), ..E57Options::default() };
    let mut logical = LogicalReader::open_with(reader, e57_opts)
        .map_err(|e| OocStreamError::Decode(format!("E57 physical header failed: {e}")))?;
    let limit_req = LimitRequest {
        bytes: Some(cfg.io_limits.bytes()),
        elements: Some(cfg.io_limits.elements()),
        depth: Some(cfg.io_limits.depth()),
        alloc: Some(cfg.io_limits.alloc()),
        wall_ms: Some(cfg.io_limits.wall_ms()),
    };
    let budget = Budget::new(Principal::Human, &limit_req)
        .map_err(|e| OocStreamError::Config(format!("E57 XML budget failed: {e}")))?;
    let xml = read_section(&mut logical, budget)
        .map_err(|e| OocStreamError::Decode(format!("E57 XML section failed: {e}")))?;

    let scans = xml.scans();
    let mut scan_plans: Vec<E57ScanPlan> = Vec::with_capacity(scans.len());
    for (scan_idx, scan) in scans.iter().enumerate() {
        let Some(cols) = locate_e57_columns(scan) else {
            continue;
        };
        let pose = scan.pose.map(ValidatedPose::try_from_e57).transpose()?;
        let origin_m = match pose {
            Some(vp) => Some([
                to_metres(vp.t[0], cfg.unit)
                    .map_err(|e| OocStreamError::Decode(format!("E57 pose origin X non-finite: {e}")))?,
                to_metres(vp.t[1], cfg.unit)
                    .map_err(|e| OocStreamError::Decode(format!("E57 pose origin Y non-finite: {e}")))?,
                to_metres(vp.t[2], cfg.unit)
                    .map_err(|e| OocStreamError::Decode(format!("E57 pose origin Z non-finite: {e}")))?,
            ]),
            None => None,
        };
        let declared_color_max = declared_scan_color_max(scan, cols);
        scan_plans.push(E57ScanPlan {
            scan_idx,
            cols,
            pose,
            origin_m,
            declared_color_max,
            observed_color_max: 0.0,
            valid_points: 0,
        });
    }

    if scan_plans.is_empty() {
        return Err(OocStreamError::Decode("E57 file contains no Cartesian scans".to_string()));
    }

    // Guard against zero-width CVEC recordCount DoS: bound declared scan records + XML elements
    // against `cfg.io_limits.elements()` before decoding any batch (matching `LasReader::open_with`).
    let mut total_elements = xml.element_count();
    for plan in &scan_plans {
        total_elements = total_elements.saturating_add(scans[plan.scan_idx].points.records);
    }
    if total_elements > cfg.io_limits.elements() {
        return Err(OocStreamError::Decode(format!(
            "E57 declared elements ({total_elements}) exceed io_limits.elements ({})",
            cfg.io_limits.elements()
        )));
    }
    let cvec_opts = CvecOptions { budget_bytes: cfg.io_limits.alloc().min(fid_io_e57::cvec::DEFAULT_BUFFER_BUDGET) };

    // Pass 1: exact tight finite AABB + invalid count + per-scan valid color range probe.
    let mut bounds = RunningBounds::new();
    let mut seen = 0u64;
    let mut skipped_invalid = 0u64;

    'pass1: for plan in &mut scan_plans {
        let cols = plan.cols;
        let pose = plan.pose;
        let mut cvec = CvecReader::open_scan(&mut logical, &scans[plan.scan_idx], cvec_opts)
            .map_err(|e| OocStreamError::Decode(format!("E57 pass 1 CVEC open: {e}")))?;
        while let Some(batch) =
            cvec.next_batch().map_err(|e| OocStreamError::Decode(format!("E57 pass 1 batch: {e}")))?
        {
            for row in 0..batch.len() {
                if cfg.max_points.is_some_and(|cap| seen >= cap) {
                    break 'pass1;
                }
                if let Some(ci) = cols.invalid {
                    if batch.fields.get(ci).is_some_and(|c| is_flag_nonzero(c, row)) {
                        skipped_invalid = skipped_invalid.saturating_add(1);
                        continue;
                    }
                }
                let (Some(x), Some(y), Some(z)) = (
                    batch.fields.get(cols.x).and_then(|c| col_f64(c, row)),
                    batch.fields.get(cols.y).and_then(|c| col_f64(c, row)),
                    batch.fields.get(cols.z).and_then(|c| col_f64(c, row)),
                ) else {
                    skipped_invalid = skipped_invalid.saturating_add(1);
                    continue;
                };
                if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                    skipped_invalid = skipped_invalid.saturating_add(1);
                    continue;
                }
                let pw = match pose {
                    Some(vp) => vp.apply([x, y, z]),
                    None => [x, y, z],
                };
                let pm = [
                    to_metres(pw[0], cfg.unit).map_err(|e| OocStreamError::Decode(format!("E57 X non-finite: {e}")))?,
                    to_metres(pw[1], cfg.unit).map_err(|e| OocStreamError::Decode(format!("E57 Y non-finite: {e}")))?,
                    to_metres(pw[2], cfg.unit).map_err(|e| OocStreamError::Decode(format!("E57 Z non-finite: {e}")))?,
                ];
                if cfg.preserve_channels {
                    let invalid_c = cols
                        .color_invalid
                        .is_some_and(|ci| batch.fields.get(ci).is_some_and(|c| is_flag_nonzero(c, row)));
                    if !invalid_c {
                        if let (Some(cr), Some(cg), Some(cb)) = (cols.r, cols.g, cols.b) {
                            for ci in [cr, cg, cb] {
                                if let Some(v) = batch.fields.get(ci).and_then(|c| col_f64(c, row)) {
                                    if v.is_finite() && v > plan.observed_color_max {
                                        plan.observed_color_max = v;
                                    }
                                }
                            }
                        }
                    }
                }
                bounds.push(pm);
                plan.valid_points = plan.valid_points.saturating_add(1);
                seen = seen.saturating_add(1);
            }
        }
    }
    let aabb = bounds.finish()?;

    // Only scans that actually contributed valid points determine channels, origins, and scan_count.
    let active_plans: Vec<&E57ScanPlan> = scan_plans.iter().filter(|p| p.valid_points > 0).collect();
    let all_have_intensity = cfg.preserve_channels && active_plans.iter().all(|p| p.cols.intensity.is_some());
    let all_have_rgb = cfg.preserve_channels
        && active_plans.iter().all(|p| p.cols.r.is_some() && p.cols.g.is_some() && p.cols.b.is_some());

    let mut scan_origins = Vec::new();
    for p in &active_plans {
        if let Some(origin) = p.origin_m {
            let sid = u32::try_from(p.scan_idx)
                .map_err(|_| OocStreamError::Decode("E57 scan index exceeds u32".to_string()))?;
            scan_origins.push((sid, origin));
        }
    }

    let mut channels = ChannelSet::EMPTY;
    if all_have_intensity {
        channels = channels.with(Channel::Intensity);
    }
    if all_have_rgb {
        channels = channels.with(Channel::Colour);
    }
    let header = CloudHeader { frame: cfg.frame, bounds: aabb, channels, scan_origins, grid: None };
    let mut writer = ChunkWriter::new(store, &run_spill, header, cfg.writer)?;

    // Pass 2: stream all valid posed points directly into `ChunkWriter`.
    let mut pushed = 0u64;
    'pass2: for plan in &active_plans {
        let cols = plan.cols;
        let pose = plan.pose;
        let color_max = plan.color_scale_max();
        let mut cvec = CvecReader::open_scan(&mut logical, &scans[plan.scan_idx], cvec_opts)
            .map_err(|e| OocStreamError::Decode(format!("E57 pass 2 CVEC open: {e}")))?;
        while let Some(batch) =
            cvec.next_batch().map_err(|e| OocStreamError::Decode(format!("E57 pass 2 batch: {e}")))?
        {
            for row in 0..batch.len() {
                if cfg.max_points.is_some_and(|cap| pushed >= cap) {
                    break 'pass2;
                }
                if let Some(ci) = cols.invalid {
                    if batch.fields.get(ci).is_some_and(|c| is_flag_nonzero(c, row)) {
                        continue;
                    }
                }
                let (Some(x), Some(y), Some(z)) = (
                    batch.fields.get(cols.x).and_then(|c| col_f64(c, row)),
                    batch.fields.get(cols.y).and_then(|c| col_f64(c, row)),
                    batch.fields.get(cols.z).and_then(|c| col_f64(c, row)),
                ) else {
                    continue;
                };
                if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                    continue;
                }
                let pw = match pose {
                    Some(vp) => vp.apply([x, y, z]),
                    None => [x, y, z],
                };
                let pm = [
                    to_metres(pw[0], cfg.unit).map_err(|e| OocStreamError::Decode(format!("E57 X non-finite: {e}")))?,
                    to_metres(pw[1], cfg.unit).map_err(|e| OocStreamError::Decode(format!("E57 Y non-finite: {e}")))?,
                    to_metres(pw[2], cfg.unit).map_err(|e| OocStreamError::Decode(format!("E57 Z non-finite: {e}")))?,
                ];
                let mut attrs = PointAttrs::default();
                if all_have_intensity {
                    let invalid_i = cols
                        .intensity_invalid
                        .is_some_and(|ci| batch.fields.get(ci).is_some_and(|c| is_flag_nonzero(c, row)));
                    let val = if invalid_i {
                        0.0f32
                    } else {
                        cols.intensity.and_then(|ci| batch.fields.get(ci).and_then(|c| col_f64(c, row))).map_or(
                            0.0f32,
                            |v| {
                                let f = v as f32;
                                if f.is_finite() {
                                    f
                                } else {
                                    0.0f32
                                }
                            },
                        )
                    };
                    attrs.intensity = Some(val);
                }
                if all_have_rgb {
                    let invalid_c = cols
                        .color_invalid
                        .is_some_and(|ci| batch.fields.get(ci).is_some_and(|c| is_flag_nonzero(c, row)));
                    let rgb = if invalid_c {
                        [0u8; 3]
                    } else if let (Some(cr), Some(cg), Some(cb)) = (cols.r, cols.g, cols.b) {
                        let rv = batch.fields.get(cr).and_then(|c| col_f64(c, row)).unwrap_or(0.0);
                        let gv = batch.fields.get(cg).and_then(|c| col_f64(c, row)).unwrap_or(0.0);
                        let bv = batch.fields.get(cb).and_then(|c| col_f64(c, row)).unwrap_or(0.0);
                        [color_to_u8(rv, color_max), color_to_u8(gv, color_max), color_to_u8(bv, color_max)]
                    } else {
                        [0u8; 3]
                    };
                    attrs.colour = Some(rgb);
                }
                writer.push(pm, &attrs)?;
                pushed = pushed.saturating_add(1);
            }
        }
    }
    if pushed != seen {
        return Err(OocStreamError::Decode(format!(
            "E57 point count changed between passes (pass1={seen}, pass2={pushed})"
        )));
    }

    let (manifest, writer_stats) = writer.finish()?;
    let (manifest_address, manifest_size) = put_manifest(store, &manifest)?;
    Ok(OocIngestResult {
        manifest,
        manifest_address,
        manifest_size,
        writer_stats,
        skipped_invalid_points: skipped_invalid,
        scan_count: active_plans.len(),
    })
}
