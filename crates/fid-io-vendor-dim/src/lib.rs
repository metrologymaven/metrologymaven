//! Clean-room dimensional CMM, laser-scanner, and engineering interchange decoders (`D-068`).
//!
//! This crate lives in the `"services"` layer (`layers.toml`). Per `D-068`, `CONSTITUTION §1 C1`,
//! and `REQ-IO.RES-001..005`:
//! - Every third-party CMM/inspection result table imported here is strictly labelled
//!   [`RecordStatus::Transcribed`] with uncertainty claim `UEC-0` (never presented as a
//!   kernel-evaluated value of record).
//! - Closed/NDA binary formats (such as FARO `.fls`) are detected by magic bytes only and
//!   routed to [`DimError::PluginRequired`] for sandboxed `fid-io-plugin` handling.
//!
//! # Implemented Clean-Room Formats
//! - **Leica Cyclone `.pts` & `.ptx`** (ungridded & gridded 4×4 registered point clouds with
//!   optional intensity/RGB): [`leica`]
//! - **ZEISS CALYPSO `chr`/`fet`/`hdr`** tab-separated inspection tables (strict `Transcribed` /
//!   `UEC-0` provenance): [`calypso`]
//! - **Format sniffer** covering 15 dimensional vendor & standard formats: [`detect`]
//!
//! # Remaining Formats Queued Under `D-068`
//! - Open/documented interchange: Renishaw/Universal DMIS Output `.dmo`, VDA-FS `.vda`,
//!   AutoCAD DXF `.dxf` (2D/3D engineering entities), PolyWorks `.pif`, SpatialAnalyzer `.sa`
//!   ASCII, OFF / glTF 2.0 geometry helpers.
//! - Vendor inspection exports (strictly `Transcribed` / `UEC-0`, verify public format docs first):
//!   Hexagon PC-DMIS (XML/Stats via existing `fid-xml` in `Cargo.lock`), Quindos ASCII,
//!   ZEISS GOM/ATOS `.asc`, Mitutoyo MCOSMOS/Geopak `.geo`/`.asc`, Nikon/Metris CAMIO
//!   `.nfl`/`.npts`, Metrolog X4 `.x4`, OGP `.rtn`, Creaform `.xyz`.

pub mod calypso;
pub mod detect;
pub mod leica;

use std::collections::BTreeMap;
use std::fmt;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};
use fid_kci::kci::Sha256;
use fid_types::Digest;

pub use detect::{detect_dim_format, DimFormat, FormatDetection};

/// Domain-separation tag for canonical registered cloud digests (version 1).
const CLOUD_DIGEST_TAG: &[u8] = b"MM-DIM-CLOUD-V1\0";
/// Domain-separation tag for canonical transcribed inspection table digests (version 1).
const TABLE_DIGEST_TAG: &[u8] = b"MM-DIM-TRANSCRIBED-V1\0";

/// Error returned by dimensional vendor decoders. Never contains raw untrusted file bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DimError {
    /// Underlying bounded-read harness error (`limit_exceeded`, `malformed`, `truncated_file`, etc.).
    Io(IoError),
    /// Recognized format queued for clean-room implementation under `D-068`.
    UnimplementedFormat(DimFormat),
    /// Closed/NDA binary vendor format routed to `fid-io-plugin` (`D-068`).
    PluginRequired(DimFormat),
}

impl DimError {
    /// Stable snake_case error code.
    pub fn code(&self) -> &'static str {
        match self {
            DimError::Io(e) => e.code(),
            DimError::UnimplementedFormat(_) => "unimplemented_format",
            DimError::PluginRequired(_) => "plugin_required",
        }
    }
}

impl fmt::Display for DimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DimError::Io(e) => write!(f, "{e}"),
            DimError::UnimplementedFormat(fmt_id) => {
                write!(f, "dimensional format `{}` is recognized but not yet implemented", fmt_id.id())
            }
            DimError::PluginRequired(fmt_id) => {
                write!(f, "dimensional format `{}` requires a sandboxed fid-io-plugin reader", fmt_id.id())
            }
        }
    }
}

impl std::error::Error for DimError {}

impl From<IoError> for DimError {
    fn from(e: IoError) -> Self {
        DimError::Io(e)
    }
}

/// Normalizes `-0.0` to `+0.0` for canonical `D0` digests.
#[inline]
pub(crate) fn norm_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

/// Provenance status for imported third-party inspection results (`REQ-IO.RES-001..005`, `D-068`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecordStatus {
    /// Transcribed verbatim from a third-party inspection report (`UEC-0`; not kernel-evaluated).
    Transcribed,
}

/// Uncertainty claim level for transcribed vendor tables (`IO.RES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UncertaintyClaim {
    /// `UEC-0`: unverified external/transcribed value without kernel uncertainty propagation.
    Uec0,
}

/// One point in a decoded scan cloud, normalized to SI metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudPoint {
    /// Coordinates `[x, y, z]` in metres (in the scan's local or registered frame).
    pub xyz_m: [f64; 3],
    /// Optional scalar reflectance / intensity.
    pub intensity: Option<f64>,
    /// Optional 8-bit sRGB color.
    pub rgb: Option<[u8; 3]>,
}

/// One scan station (or ungridded cloud) decoded from a scanner format such as Leica `.pts`/`.ptx`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanStation {
    /// Optional grid dimensions `(cols, rows)` for structured scans (e.g. `.ptx`).
    pub grid: Option<(u32, u32)>,
    /// 4×4 row-major homogeneous registration transform mapping local scan coordinates to world metres.
    pub transform_4x4: [[f64; 4]; 4],
    /// Decoded points in SI metres (invalid/void grid entries omitted or flagged).
    pub points: Vec<CloudPoint>,
}

/// Decoded point-cloud collection with deterministic `D0` canonical digest.
#[derive(Debug, Clone, PartialEq)]
pub struct RegisteredCloud {
    /// Source format.
    pub format: DimFormat,
    /// Ordered scan stations.
    pub stations: Vec<ScanStation>,
    /// Untrusted provenance metadata.
    pub metadata: BTreeMap<String, UntrustedText>,
}

impl RegisteredCloud {
    /// Computes the deterministic `D0` canonical ingest digest (`fid-kci::kci::Sha256`, `D-062`).
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(CLOUD_DIGEST_TAG);
        let id = self.format.id().as_bytes();
        h.update(&(id.len() as u32).to_le_bytes());
        h.update(id);
        h.update(&(self.stations.len() as u64).to_le_bytes());
        for st in &self.stations {
            match st.grid {
                Some((c, r)) => {
                    h.update(&[1u8]);
                    h.update(&c.to_le_bytes());
                    h.update(&r.to_le_bytes());
                }
                None => h.update(&[0u8]),
            }
            for row in &st.transform_4x4 {
                for &v in row {
                    h.update(&norm_zero(v).to_bits().to_le_bytes());
                }
            }
            h.update(&(st.points.len() as u64).to_le_bytes());
            for pt in &st.points {
                for &c in &pt.xyz_m {
                    h.update(&norm_zero(c).to_bits().to_le_bytes());
                }
                match pt.intensity {
                    Some(i) => {
                        h.update(&[1u8]);
                        h.update(&norm_zero(i).to_bits().to_le_bytes());
                    }
                    None => h.update(&[0u8]),
                }
                match pt.rgb {
                    Some(rgb) => {
                        h.update(&[1u8]);
                        h.update(&rgb);
                    }
                    None => h.update(&[0u8]),
                }
            }
        }
        Digest::from_bytes(h.finish())
    }
}

/// One transcribed characteristic row from a third-party CMM inspection report (`IO.RES`).
#[derive(Debug, Clone, PartialEq)]
pub struct TranscribedCharacteristic {
    /// Characteristic identifier / name (untrusted file text).
    pub id: UntrustedText,
    /// Characteristic type label (untrusted file text, e.g. `Diameter`, `Flatness`).
    pub kind: UntrustedText,
    /// Transcribed actual value in SI metres (or dimensionless/radians if `unit_hint` differs).
    pub actual: f64,
    /// Optional transcribed nominal value.
    pub nominal: Option<f64>,
    /// Optional upper tolerance limit (deviation from nominal).
    pub upper_tol: Option<f64>,
    /// Optional lower tolerance limit (deviation from nominal).
    pub lower_tol: Option<f64>,
    /// Optional raw unit label from the source file.
    pub unit_hint: Option<UntrustedText>,
}

/// Decoded third-party CMM inspection table carrying mandatory `Transcribed` / `UEC-0` provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscribedTable {
    /// Source format.
    pub format: DimFormat,
    /// Always [`RecordStatus::Transcribed`] (never kernel-evaluated).
    pub status: RecordStatus,
    /// Always [`UncertaintyClaim::Uec0`].
    pub uncertainty_claim: UncertaintyClaim,
    /// Transcribed characteristic rows in file order.
    pub characteristics: Vec<TranscribedCharacteristic>,
    /// Untrusted header/run metadata (`BTreeMap` for determinism).
    pub metadata: BTreeMap<String, UntrustedText>,
}

impl TranscribedTable {
    /// Computes the deterministic `D0` canonical ingest digest (`fid-kci::kci::Sha256`, `D-062`).
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(TABLE_DIGEST_TAG);
        let id = self.format.id().as_bytes();
        h.update(&(id.len() as u32).to_le_bytes());
        h.update(id);
        h.update(&(self.characteristics.len() as u64).to_le_bytes());
        for ch in &self.characteristics {
            let cid = ch.id.as_display().to_string();
            let ckind = ch.kind.as_display().to_string();
            h.update(&(cid.len() as u32).to_le_bytes());
            h.update(cid.as_bytes());
            h.update(&(ckind.len() as u32).to_le_bytes());
            h.update(ckind.as_bytes());
            h.update(&norm_zero(ch.actual).to_bits().to_le_bytes());
            for opt in [ch.nominal, ch.upper_tol, ch.lower_tol] {
                match opt {
                    Some(v) => {
                        h.update(&[1u8]);
                        h.update(&norm_zero(v).to_bits().to_le_bytes());
                    }
                    None => h.update(&[0u8]),
                }
            }
        }
        Digest::from_bytes(h.finish())
    }
}

/// Decoded dimensional payload.
#[derive(Debug, Clone, PartialEq)]
pub enum DimDocument {
    /// Point cloud / gridded scan station(s).
    Cloud(RegisteredCloud),
    /// Transcribed CMM inspection table (`record_status: transcribed`, `UEC-0`).
    Transcribed(TranscribedTable),
}

/// Auto-detects format from `bytes` (and optional `filename`) and decodes under `budget`.
pub fn decode_dimensional(bytes: &[u8], filename: Option<&str>, budget: &mut Budget) -> Result<DimDocument, DimError> {
    let det = detect_dim_format(bytes, filename).ok_or(DimError::Io(IoError::FormatUnknown))?;
    match det.format {
        DimFormat::LeicaPts => Ok(DimDocument::Cloud(leica::parse_pts(bytes, budget)?)),
        DimFormat::LeicaPtx => Ok(DimDocument::Cloud(leica::parse_ptx(bytes, budget)?)),
        DimFormat::ZeissCalypsoTable => Ok(DimDocument::Transcribed(calypso::parse_calypso_chr(bytes, budget)?)),
        fmt if fmt.requires_plugin() => Err(DimError::PluginRequired(fmt)),
        fmt => Err(DimError::UnimplementedFormat(fmt)),
    }
}

/// Allocates a `Vec<T>` fallibly after charging `budget`.
pub(crate) fn alloc_vec<T>(len: usize, budget: &mut Budget, at: Position) -> Result<Vec<T>, IoError> {
    let bytes = (len as u64).saturating_mul(core::mem::size_of::<T>() as u64);
    budget.charge_alloc(bytes, at)?;
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| IoError::Malformed { at, reason: "allocation_failed" })?;
    Ok(v)
}
