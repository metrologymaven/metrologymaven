//! Clean-room surface texture and optical height-map decoders (decision `D-068`).
//!
//! This crate lives in the `"services"` layer (`layers.toml`) and performs **bounded I/O
//! decoding and provenance capture only**. Per `CONSTITUTION §1 C1` and `D-068`, official
//! ISO 25178-2 / ISO 4287 / ISO 21920 values of record belong strictly in KNP-1 `kernel`
//! crates; [`SurfaceMap::preview_stats`] computes an explicitly non-record ingest preview
//! (`interpretation: provisional` per `D-045`).
//!
//! # Implemented Clean-Room Formats
//! - **ISO 25178-71 `.sdf`** (Surfstand ASCII `aISO-1.0` and binary `bISO-1.0` int16/int32/f32/f64): [`sdf`]
//! - **BCR-STM `.bcr` / `.bcrf`** (16-bit integer and 32-bit IEEE-754 height maps): [`bcr`]
//! - **Format sniffer** covering 16 surface & optical metrology formats (including plugin-routed
//!   closed/NDA vendor formats): [`detect`]
//!
//! # Remaining Formats Queued Under `D-068`
//! - Open/ISO containers: ISO 25178-72 `.x3p` (ZIP + `main.xml` + binary height/profile via
//!   existing workspace `flate2` + `crc32fast` + `fid-xml`), Gwyddion `.gwy`.
//! - Documented vendor formats (verify clean-room public specification first): Digital Surf `.sur`,
//!   Zygo `.dat`/`.datx`, Keyence `.vk3`/`.vk4`/`.vk6`/`.vk7`, Alicona `.al3d`, Sensofar
//!   `.plu`/`.plux`, Bruker/Wyko `.opd`/`.asc`/`.spm`, Taylor Hobson `.prf`, Mahr/Mitutoyo
//!   `.smd`/`.s3d`, Olympus `.ols`/`.lext`, Nanofocus `.nms`, Park PSIA `.tiff`.

pub mod bcr;
pub mod detect;
pub mod sdf;

use std::collections::BTreeMap;
use std::fmt;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};
use fid_kci::kci::Sha256;
use fid_types::Digest;

pub use detect::{detect_surface_format, FormatDetection, SurfaceFormat};

/// Maximum grid side accepted by default sanity checks (`2^20` points per axis).
pub const MAX_GRID_SIDE: u32 = 1 << 20;

/// Domain-separation tag for canonical surface map digests (version 1).
const MAP_DIGEST_TAG: &[u8] = b"MM-SURFACE-MAP-V1\0";
/// Domain-separation tag for canonical 1D profile digests (version 1).
const PROFILE_DIGEST_TAG: &[u8] = b"MM-SURFACE-PROFILE-V1\0";

/// Error returned by surface decoders. Never contains raw untrusted file bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SurfaceError {
    /// Underlying bounded-read harness error (`limit_exceeded`, `malformed`, `truncated_file`, etc.).
    Io(IoError),
    /// The detected format is recognized by magic bytes/extension but not yet implemented in core.
    UnimplementedFormat(SurfaceFormat),
    /// The detected format is closed/NDA-only and must be dispatched via `fid-io-plugin` (`D-068`).
    PluginRequired(SurfaceFormat),
}

impl SurfaceError {
    /// Stable snake_case error code.
    pub fn code(&self) -> &'static str {
        match self {
            SurfaceError::Io(e) => e.code(),
            SurfaceError::UnimplementedFormat(_) => "unimplemented_format",
            SurfaceError::PluginRequired(_) => "plugin_required",
        }
    }
}

impl fmt::Display for SurfaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SurfaceError::Io(e) => write!(f, "{e}"),
            SurfaceError::UnimplementedFormat(fmt_id) => {
                write!(f, "surface format `{}` is recognized but not yet implemented", fmt_id.id())
            }
            SurfaceError::PluginRequired(fmt_id) => {
                write!(f, "surface format `{}` requires a sandboxed fid-io-plugin reader", fmt_id.id())
            }
        }
    }
}

impl std::error::Error for SurfaceError {}

impl From<IoError> for SurfaceError {
    fn from(e: IoError) -> Self {
        SurfaceError::Io(e)
    }
}

/// Normalizes `-0.0` to `+0.0` so canonical digests are invariant to signed zeros.
#[inline]
pub(crate) fn norm_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

/// Decoded areal surface height map normalized to SI metres (`z(x, y)` in row-major `y * nx + x`).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceMap {
    /// Source format that produced this map.
    pub format: SurfaceFormat,
    /// Number of samples along X (`>= 1`).
    pub nx: u32,
    /// Number of samples along Y (`>= 1`).
    pub ny: u32,
    /// Lateral sample spacing along X in metres (`> 0`, finite).
    pub dx_m: f64,
    /// Lateral sample spacing along Y in metres (`> 0`, finite).
    pub dy_m: f64,
    /// Optional origin X offset in metres.
    pub x_offset_m: f64,
    /// Optional origin Y offset in metres.
    pub y_offset_m: f64,
    /// Row-major height samples in metres (`len == nx * ny`). `None` denotes an invalid/void pixel.
    pub heights_m: Vec<Option<f64>>,
    /// Untrusted file-derived provenance metadata (sorted by key for determinism).
    pub metadata: BTreeMap<String, UntrustedText>,
}

/// Non-record provisional ingest preview of an areal surface map (`D-068`, `CONSTITUTION C1`).
///
/// These values are strictly diagnostic previews (never values of record); official ISO 25178-2
/// parameters must be evaluated in a KNP-1 kernel crate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewStats {
    /// Count of valid (non-void) height samples.
    pub valid_count: u64,
    /// Count of void/missing height samples.
    pub void_count: u64,
    /// Arithmetic mean height in metres (before mean-plane removal).
    pub mean_m: f64,
    /// Non-record provisional arithmetic mean height deviation (`Sa`-like, metres).
    pub sa_preview_m: f64,
    /// Non-record provisional root-mean-square height deviation (`Sq`-like, metres).
    pub sq_preview_m: f64,
    /// Maximum peak above mean height (`Sp`-like, metres).
    pub sp_preview_m: f64,
    /// Maximum valley depth below mean height (`Sv`-like, positive metres).
    pub sv_preview_m: f64,
    /// Peak-to-valley height (`Sp + Sv`, metres).
    pub sz_preview_m: f64,
}

impl SurfaceMap {
    /// Computes the deterministic `D0` canonical ingest digest (`fid-kci::kci::Sha256`, `D-062`).
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(MAP_DIGEST_TAG);
        let id = self.format.id().as_bytes();
        h.update(&(id.len() as u32).to_le_bytes());
        h.update(id);
        h.update(&self.nx.to_le_bytes());
        h.update(&self.ny.to_le_bytes());
        h.update(&norm_zero(self.dx_m).to_bits().to_le_bytes());
        h.update(&norm_zero(self.dy_m).to_bits().to_le_bytes());
        h.update(&norm_zero(self.x_offset_m).to_bits().to_le_bytes());
        h.update(&norm_zero(self.y_offset_m).to_bits().to_le_bytes());
        h.update(&(self.heights_m.len() as u64).to_le_bytes());
        for &cell in &self.heights_m {
            match cell {
                Some(z) => {
                    h.update(&[1u8]);
                    h.update(&norm_zero(z).to_bits().to_le_bytes());
                }
                None => h.update(&[0u8]),
            }
        }
        h.update(&(self.metadata.len() as u64).to_le_bytes());
        for (k, v) in &self.metadata {
            let kb = k.as_bytes();
            let vb = v.as_display().to_string();
            h.update(&(kb.len() as u32).to_le_bytes());
            h.update(kb);
            h.update(&(vb.len() as u32).to_le_bytes());
            h.update(vb.as_bytes());
        }
        Digest::from_bytes(h.finish())
    }

    /// Computes non-record provisional ingest preview statistics (`None` if zero valid samples).
    pub fn preview_stats(&self) -> Option<PreviewStats> {
        let mut valid_count = 0u64;
        let mut void_count = 0u64;
        let mut sum = 0.0_f64;
        for &cell in &self.heights_m {
            match cell {
                Some(z) => {
                    valid_count += 1;
                    sum += z;
                }
                None => void_count += 1,
            }
        }
        if valid_count == 0 {
            return None;
        }
        let mean_m = sum / (valid_count as f64);
        let mut abs_sum = 0.0_f64;
        let mut sq_sum = 0.0_f64;
        let mut max_dev = f64::NEG_INFINITY;
        let mut min_dev = f64::INFINITY;
        for &cell in &self.heights_m {
            if let Some(z) = cell {
                let d = z - mean_m;
                abs_sum += d.abs();
                sq_sum += d * d;
                if d > max_dev {
                    max_dev = d;
                }
                if d < min_dev {
                    min_dev = d;
                }
            }
        }
        let n = valid_count as f64;
        let sa_preview_m = abs_sum / n;
        let sq_preview_m = (sq_sum / n).sqrt();
        let sp_preview_m = if max_dev > 0.0 { max_dev } else { 0.0 };
        let sv_preview_m = if min_dev < 0.0 { -min_dev } else { 0.0 };
        let sz_preview_m = sp_preview_m + sv_preview_m;
        Some(PreviewStats {
            valid_count,
            void_count,
            mean_m,
            sa_preview_m,
            sq_preview_m,
            sp_preview_m,
            sv_preview_m,
            sz_preview_m,
        })
    }
}

/// Decoded 1D stylus or optical surface profile normalized to SI metres.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile1D {
    /// Source format that produced this profile.
    pub format: SurfaceFormat,
    /// Lateral sample spacing along the trace in metres (`> 0`, finite).
    pub dx_m: f64,
    /// Height samples along the trace in metres (`None` = invalid/drop-out).
    pub heights_m: Vec<Option<f64>>,
    /// Untrusted file-derived provenance metadata.
    pub metadata: BTreeMap<String, UntrustedText>,
}

impl Profile1D {
    /// Computes the deterministic `D0` canonical ingest digest (`fid-kci::kci::Sha256`, `D-062`).
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(PROFILE_DIGEST_TAG);
        let id = self.format.id().as_bytes();
        h.update(&(id.len() as u32).to_le_bytes());
        h.update(id);
        h.update(&norm_zero(self.dx_m).to_bits().to_le_bytes());
        h.update(&(self.heights_m.len() as u64).to_le_bytes());
        for &cell in &self.heights_m {
            match cell {
                Some(z) => {
                    h.update(&[1u8]);
                    h.update(&norm_zero(z).to_bits().to_le_bytes());
                }
                None => h.update(&[0u8]),
            }
        }
        Digest::from_bytes(h.finish())
    }
}

/// Decoded surface payload (areal height map or 1D stylus/optical profile).
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceData {
    /// 2D areal height map (`z(x, y)`).
    Map(SurfaceMap),
    /// 1D surface profile (`z(x)`).
    Profile(Profile1D),
}

/// Auto-detects format from `bytes` (and optional `filename`) and decodes under `budget`.
pub fn decode_surface(bytes: &[u8], filename: Option<&str>, budget: &mut Budget) -> Result<SurfaceData, SurfaceError> {
    let det = detect_surface_format(bytes, filename).ok_or(SurfaceError::Io(IoError::FormatUnknown))?;
    match det.format {
        SurfaceFormat::SdfAscii | SurfaceFormat::SdfBinary => Ok(SurfaceData::Map(sdf::parse_sdf(bytes, budget)?)),
        SurfaceFormat::Bcr | SurfaceFormat::Bcrf => Ok(SurfaceData::Map(bcr::parse_bcr(bytes, budget)?)),
        fmt if fmt.requires_plugin() => Err(SurfaceError::PluginRequired(fmt)),
        fmt => Err(SurfaceError::UnimplementedFormat(fmt)),
    }
}

/// Allocates a `Vec<T>` fallibly after charging `budget` for its exact byte footprint.
pub(crate) fn alloc_vec<T>(len: usize, budget: &mut Budget, at: Position) -> Result<Vec<T>, IoError> {
    let bytes = (len as u64).saturating_mul(core::mem::size_of::<T>() as u64);
    budget.charge_alloc(bytes, at)?;
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| IoError::Malformed { at, reason: "allocation_failed" })?;
    Ok(v)
}

/// Validates grid dimensions (`1..=MAX_GRID_SIDE`) and returns checked cell count `nx * ny`.
pub(crate) fn checked_grid_cells(nx: u32, ny: u32, at: Position) -> Result<usize, IoError> {
    if nx == 0 || ny == 0 || nx > MAX_GRID_SIDE || ny > MAX_GRID_SIDE {
        return Err(IoError::Malformed { at, reason: "invalid_grid_dimensions" });
    }
    let total = u64::from(nx).checked_mul(u64::from(ny)).ok_or(IoError::Malformed { at, reason: "grid_overflow" })?;
    usize::try_from(total).map_err(|_| IoError::Malformed { at, reason: "grid_overflow" })
}
