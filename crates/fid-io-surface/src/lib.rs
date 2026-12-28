//! Clean-room surface texture and optical height-map decoders (decision `D-068`).
//!
//! This crate lives in the `"services"` layer (`layers.toml`) and performs **bounded I/O
//! decoding and provenance capture only**. Per `CONSTITUTION §1 C1` and `D-068`, official
//! ISO 25178-2 / ISO 4287 / ISO 21920 values of record belong strictly in KNP-1 `kernel`
//! crates; [`SurfaceMap::preview_stats`] computes an explicitly non-record ingest preview
//! (`interpretation: provisional` per `D-045`).
//!
//! # Formats
//! | Format | Module | Read |
//! |---|---|---|
//! | ISO 25178-71 `.sdf`, ASCII and binary | [`sdf`] | maps and profiles |
//! | BCR-STM `.bcr` / `.bcrf`, ASCII and Unicode header | [`bcr`] | maps |
//! | ISO 25178-72 `.x3p` | [`x3p`] | maps and profiles, one layer, no validity bit field |
//! | Gwyddion `.gwy` (`GWYP`) | [`gwy`] | the first height channel |
//! | Zygo MetroPro `.dat`, ASCII and XYZ data files | [`zygo`] | maps; `.dat` needs a pitch from the caller |
//! | ISO 5436-2 softgauge `.smd` | [`smd`] | cartesian profiles |
//! | Wyko Vision ASCII `.asc`, format 2 0 1 | [`wyko`] | maps; needs a pitch from the caller |
//! | NanoScope `.spm` | [`nanoscope`] | the first height image; needs a pitch from the caller |
//! | Park Systems PSIA `.tiff` `[unverified]` | [`psia`] | detected & TIFF 6.0 validated, refused with `UndocumentedLayout` |
//! | everything without a public layout document | [`undocumented`] | detected, refused with a reason |
//!
//! Record-grade ISO 25178-2 areal and ISO 21920-2 / ISO 4287 profile evaluation delegates strictly
//! to the KNP-1 `fid-surf` kernel crate via [`bridge`] (`D-071` Rule 3). `fid-io-reg` registration
//! lives in [`registry`] and non-poisoning `fid-io-plugin` ABI `1.0` hooks live in [`plugin_hook`].
//!
//! A layout is only read when a public document describes it (`D-068` rule 3). Two readers rest in
//! part on a weaker source: public posts give the scale and the row order of [`nanoscope`], and a
//! blog gives the order of the axes in [`wyko`]. Park Systems PSIA `.tiff` ([`psia`]) performs
//! bounded detection and TIFF 6.0 structural validation before refusing with
//! [`SurfaceError::UndocumentedLayout`] (`D-071` rule 4). Each module names its documents and
//! marks what they leave open with `[unverified]`. A doubt that touches the numbers of a map or
//! profile goes with it: as a typed field ([`SurfaceMap::row_order`], [`SurfaceMap::sign`]) or as
//! a metadata entry whose key starts with `unverified.`.
//!
//! # Orientation
//! [`SurfaceMap::heights_m`] is row-major, X fastest, X to the right. Row 0 is the **top row seen
//! from above**. A reader whose format stores the bottom row first turns the rows around. When the
//! format's document does not say which row comes first, the file order is kept and
//! [`SurfaceMap::row_order`] is [`RowOrder::FileOrderUnverified`].

pub mod bcr;
pub mod bridge;
pub mod detect;
pub mod gwy;
mod md5;
pub mod nanoscope;
pub mod plugin_hook;
pub mod psia;
mod read;
pub mod registry;
pub mod sdf;
pub mod smd;
pub mod undocumented;
pub mod wyko;
pub mod x3p;
mod zip;
pub mod zygo;

use std::collections::BTreeMap;
use std::fmt;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};
use fid_kci::kci::Sha256;
use fid_types::Digest;

pub use bridge::{BridgedArealEvaluation, BridgedProfileEvaluation, SurfaceBridgeError};
pub use detect::{detect_surface_format, FormatDetection, SurfaceFormat};
pub use plugin_hook::{plugin_spec_for_format, sniff_vendor_surface_container, VendorSurfaceSniff};
pub use registry::register_surface_formats;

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
    /// The format (or this variant of it) is recognized, but no public document confirms its
    /// layout, so it is not read (`D-068` rule 3).
    UndocumentedLayout {
        /// The recognized format.
        format: SurfaceFormat,
        /// Static text saying what is missing.
        reason: &'static str,
    },
    /// The file holds heights, but its public documentation does not say where or in which unit
    /// the lateral pitch is stored. The caller must give it in [`DecodeOptions::lateral_pitch_m`].
    LateralPitchRequired(SurfaceFormat),
    /// The caller gave a lateral pitch for a format that declares its own.
    LateralPitchConflict(SurfaceFormat),
    /// The caller gave a lateral pitch that is not positive and finite.
    LateralPitchInvalid,
    /// The detected format is closed/NDA-only and must be dispatched via `fid-io-plugin` (`D-068`).
    PluginRequired(SurfaceFormat),
}

impl SurfaceError {
    /// Stable snake_case error code.
    pub fn code(&self) -> &'static str {
        match self {
            SurfaceError::Io(e) => e.code(),
            SurfaceError::UndocumentedLayout { .. } => "undocumented_layout",
            SurfaceError::LateralPitchRequired(_) => "lateral_pitch_required",
            SurfaceError::LateralPitchConflict(_) => "lateral_pitch_conflict",
            SurfaceError::LateralPitchInvalid => "lateral_pitch_invalid",
            SurfaceError::PluginRequired(_) => "plugin_required",
        }
    }
}

impl fmt::Display for SurfaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SurfaceError::Io(e) => write!(f, "{e}"),
            SurfaceError::UndocumentedLayout { format, reason } => {
                write!(f, "surface format `{}` is recognized but not read: {reason}", format.id())
            }
            SurfaceError::LateralPitchRequired(fmt_id) => {
                write!(f, "surface format `{}` needs a lateral pitch from the caller", fmt_id.id())
            }
            SurfaceError::LateralPitchConflict(fmt_id) => {
                write!(f, "surface format `{}` declares its own lateral pitch", fmt_id.id())
            }
            SurfaceError::LateralPitchInvalid => write!(f, "lateral pitch must be positive and finite"),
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

/// Which row of the surface [`SurfaceMap::heights_m`] starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowOrder {
    /// Row 0 is the top row seen from above. The format's document says so.
    TopFirst,
    /// Rows are in file order. The format's document does not say whether that is top or bottom
    /// first `[unverified]`, so the map may be mirrored in Y.
    FileOrderUnverified,
}

impl RowOrder {
    pub(crate) const fn tag(self) -> u8 {
        match self {
            RowOrder::TopFirst => 0,
            RowOrder::FileOrderUnverified => 1,
        }
    }
}

/// Whether the sign of the heights is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HeightSign {
    /// The heights have the sign the file gives them, and no place where this format may say
    /// "inverted" was left unread.
    Stated,
    /// The format has a place where the file may say that the data are inverted, and this reader
    /// does not read it: peaks and valleys may be exchanged. Do not use such heights where the
    /// sign matters without asking for it.
    NotRead,
}

impl HeightSign {
    pub(crate) const fn tag(self) -> u8 {
        match self {
            HeightSign::Stated => 0,
            HeightSign::NotRead => 1,
        }
    }
}

/// Caller-supplied facts that some files do not carry in a documented way.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DecodeOptions {
    /// Lateral pitch `[dx, dy]` in metres. Needed for the formats that answer
    /// [`SurfaceError::LateralPitchRequired`]; refused for formats that declare their own.
    pub lateral_pitch_m: Option<[f64; 2]>,
}

impl DecodeOptions {
    /// The pitch for a format that does not declare one.
    pub(crate) fn required_pitch(&self, format: SurfaceFormat) -> Result<[f64; 2], SurfaceError> {
        let pitch = self.lateral_pitch_m.ok_or(SurfaceError::LateralPitchRequired(format))?;
        if pitch.iter().all(|p| p.is_finite() && *p > 0.0) {
            Ok(pitch)
        } else {
            Err(SurfaceError::LateralPitchInvalid)
        }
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
    /// X offset the file states, in metres (`0` when it states none). Its reference point is the
    /// format's; see the reader module.
    pub x_offset_m: f64,
    /// Y offset the file states, in metres (`0` when it states none).
    pub y_offset_m: f64,
    /// Which row [`Self::heights_m`] starts with.
    pub row_order: RowOrder,
    /// Whether the sign of the heights is known.
    pub sign: HeightSign,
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
    ///
    /// The source format is not part of the digest: the same map with the same metadata has the
    /// same digest whichever file format it came from. The row order and the state of the sign are
    /// part of it, because the same numbers mean another surface when either is unknown.
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(MAP_DIGEST_TAG);
        h.update(&self.nx.to_le_bytes());
        h.update(&self.ny.to_le_bytes());
        h.update(&norm_zero(self.dx_m).to_bits().to_le_bytes());
        h.update(&norm_zero(self.dy_m).to_bits().to_le_bytes());
        h.update(&norm_zero(self.x_offset_m).to_bits().to_le_bytes());
        h.update(&norm_zero(self.y_offset_m).to_bits().to_le_bytes());
        h.update(&[self.row_order.tag(), self.sign.tag()]);
        hash_heights(&mut h, &self.heights_m);
        hash_metadata(&mut h, &self.metadata);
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
    /// Position of the first sample along the trace in metres. `0` when the file states none, and
    /// also when it states one in a way no document settles: the metadata then has the key
    /// `unverified.x_offset`.
    pub x_offset_m: f64,
    /// Whether the sign of the heights is known.
    pub sign: HeightSign,
    /// Height samples along the trace in metres (`None` = invalid/drop-out).
    pub heights_m: Vec<Option<f64>>,
    /// Untrusted file-derived provenance metadata.
    pub metadata: BTreeMap<String, UntrustedText>,
}

impl Profile1D {
    /// Computes the deterministic `D0` canonical ingest digest (`fid-kci::kci::Sha256`, `D-062`).
    ///
    /// The source format is not part of the digest; the metadata is.
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(PROFILE_DIGEST_TAG);
        h.update(&norm_zero(self.dx_m).to_bits().to_le_bytes());
        h.update(&norm_zero(self.x_offset_m).to_bits().to_le_bytes());
        h.update(&[self.sign.tag()]);
        hash_heights(&mut h, &self.heights_m);
        hash_metadata(&mut h, &self.metadata);
        Digest::from_bytes(h.finish())
    }
}

fn hash_heights(h: &mut Sha256, heights: &[Option<f64>]) {
    h.update(&(heights.len() as u64).to_le_bytes());
    for &cell in heights {
        match cell {
            Some(z) => {
                h.update(&[1u8]);
                h.update(&norm_zero(z).to_bits().to_le_bytes());
            }
            None => h.update(&[0u8]),
        }
    }
}

pub(crate) fn hash_metadata(h: &mut Sha256, metadata: &BTreeMap<String, UntrustedText>) {
    h.update(&(metadata.len() as u64).to_le_bytes());
    for (k, v) in metadata {
        let kb = k.as_bytes();
        let vb = v.as_display().to_string();
        h.update(&(kb.len() as u64).to_le_bytes());
        h.update(kb);
        h.update(&(vb.len() as u64).to_le_bytes());
        h.update(vb.as_bytes());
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

/// Auto-detects format from `bytes` (and optional `filename`) and decodes under `budget` with
/// default [`DecodeOptions`].
pub fn decode_surface(bytes: &[u8], filename: Option<&str>, budget: &mut Budget) -> Result<SurfaceData, SurfaceError> {
    decode_surface_with(bytes, filename, &DecodeOptions::default(), budget)
}

/// Auto-detects format from `bytes` (and optional `filename`) and decodes under `budget`.
pub fn decode_surface_with(
    bytes: &[u8],
    filename: Option<&str>,
    options: &DecodeOptions,
    budget: &mut Budget,
) -> Result<SurfaceData, SurfaceError> {
    let format = match detect_surface_format(bytes, filename) {
        Some(det) => det.format,
        None => {
            if let Some(ptr_pos) = psia::detect_tiff_cycle_pos(bytes) {
                budget.charge_bytes(bytes.len() as u64)?;
                return Err(read::bad(ptr_pos, "tiff_cyclic_ifd").into());
            }
            return Err(SurfaceError::Io(IoError::FormatUnknown));
        }
    };
    if format == SurfaceFormat::ParkPsiaTiff {
        psia::validate_psia_tiff(bytes, budget)?;
    }
    if format.requires_plugin() {
        return Err(SurfaceError::PluginRequired(format));
    }
    if let Some(reason) = undocumented::reason(format) {
        return Err(SurfaceError::UndocumentedLayout { format, reason });
    }
    if options.lateral_pitch_m.is_some() && !format.accepts_lateral_pitch() {
        return Err(SurfaceError::LateralPitchConflict(format));
    }
    match format {
        SurfaceFormat::SdfAscii | SurfaceFormat::SdfBinary => Ok(sdf::parse_sdf(bytes, budget)?),
        SurfaceFormat::Bcr | SurfaceFormat::Bcrf => Ok(SurfaceData::Map(bcr::parse_bcr(bytes, budget)?)),
        SurfaceFormat::X3p => Ok(x3p::parse_x3p(bytes, budget)?),
        SurfaceFormat::GwyddionGwy => Ok(SurfaceData::Map(gwy::parse_gwy(bytes, budget)?)),
        SurfaceFormat::ZygoDat => zygo::parse_dat(bytes, options, budget).map(SurfaceData::Map),
        SurfaceFormat::ZygoAscii => zygo::parse_ascii(bytes, options, budget).map(SurfaceData::Map),
        SurfaceFormat::ZygoXyz => zygo::parse_xyz(bytes, options, budget).map(SurfaceData::Map),
        SurfaceFormat::Smd => Ok(SurfaceData::Profile(smd::parse_smd(bytes, budget)?)),
        SurfaceFormat::WykoAscii => wyko::parse_ascii(bytes, options, budget).map(SurfaceData::Map),
        SurfaceFormat::NanoScope => nanoscope::parse_nanoscope(bytes, options, budget).map(SurfaceData::Map),
        // Every other format has left above: it has a reason or a plugin.
        _ => Err(SurfaceError::Io(IoError::FormatUnknown)),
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
