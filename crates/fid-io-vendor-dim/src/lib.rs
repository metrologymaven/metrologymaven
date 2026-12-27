//! Clean-room dimensional CMM, laser-scanner, and engineering interchange decoders (`D-068`).
//!
//! This crate lives in the `"services"` layer (`layers.toml`). Per `D-068`, `CONSTITUTION §1 C1`,
//! and `REQ-IO.RES-001..005`:
//! - Every third-party CMM/inspection result table imported here is strictly labelled
//!   [`RecordStatus::Transcribed`] with uncertainty claim `UEC-0` (never presented as a
//!   kernel-evaluated value of record). A pass/fail word is carried as the file's own word.
//! - Lengths become metres and angles radians. A unit is read from the file or taken from
//!   [`DecodeOptions::length_unit`]; it is never assumed.
//! - What a reader does not carry is counted and named in the result.
//!
//! # Formats
//!
//! Each module names the public document its layout rests on.
//!
//! | Format | State | Module |
//! |---|---|---|
//! | Leica `.pts`, `.ptx` | read; the caller gives the unit | [`leica`] |
//! | ASCII `.xyz` | 3-column coordinate clouds; the caller gives the unit | [`xyz`] |
//! | AutoCAD DXF, ASCII | `POINT`, `LINE`, `CIRCLE`, `ARC`, `3DFACE`, `POLYLINE`, `LWPOLYLINE` | [`dxf`] |
//! | VDA-FS 1.0 and 2.0 | `POINT`, `PSET`, `MDI`, `CURVE`, `SURF`; the caller gives the unit | [`vda_fs`] |
//! | DMIS output `.dmo` | feature nominals and actuals, tolerance results | [`dmo`] |
//! | PC-DMIS generic text export | dimensions, circles and hits; the caller gives the unit | [`pcdmis`] |
//! | ZEISS CALYPSO `*_chr.txt`, `*_fet.txt`, `*_hdr.txt` | characteristics, features, and header tables; the caller states their layouts | [`calypso`] |
//!
//! Every other [`DimFormat`] is recognised and refused: [`DimError::UnimplementedFormat`]
//! names the format and [`DimFormat::stub_reason`] says what is missing.

pub mod calypso;
pub mod detect;
mod digest;
pub mod dmo;
pub mod dxf;
pub mod geometry;
pub mod leica;
pub mod pcdmis;
pub mod plugin_hook;
pub mod registry;
mod text;
mod units;
pub mod vda_fs;
pub mod xyz;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use detect::CalypsoTable;
use fid_io_reg::{Budget, IoError, UntrustedText};
use fid_types::Digest;

pub use calypso::{
    CalypsoFeatureLayout, CalypsoFeatureUnits, CalypsoHeaderLayout, CalypsoLayout, CalypsoLimits, CalypsoUnits,
};
pub use detect::{detect_dim_format, is_ambiguous_extension, DimFormat, FormatDetection};
pub use fid_geo_frame::LengthUnit;
pub use geometry::{GeomEntity, GeomShape, GeometrySet};
pub use plugin_hook::{plugin_spec_for_format, sniff_vendor_dim_container, validate_plugin_descriptor, VendorDimSniff};
pub use registry::register_vendor_dim_formats;
pub use units::{FileUnit, Quantity, TableUnit};

/// What the caller knows about a file that the file itself may not say.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DecodeOptions {
    /// The unit of the file's lengths. Needed for formats that declare none; a value that
    /// contradicts a declared unit is refused with `unit_conflict`. Not used for CALYPSO tables, whose layout says the units.
    pub length_unit: Option<LengthUnit>,
    /// The layout of a CALYPSO characteristics table (`*_chr.txt`), which no public document gives.
    /// Without it such a table is refused.
    pub calypso_layout: Option<CalypsoLayout>,
    /// The layout of a CALYPSO feature table (`*_fet.txt`), which no public document gives.
    /// Without it such a table is refused.
    pub calypso_feature_layout: Option<CalypsoFeatureLayout>,
    /// The layout of a CALYPSO header table (`*_hdr.txt`), which no public document gives.
    /// Without it such a table is refused.
    pub calypso_header_layout: Option<CalypsoHeaderLayout>,
}

impl DecodeOptions {
    /// Options with a length unit.
    pub fn with_unit(unit: LengthUnit) -> Self {
        DecodeOptions { length_unit: Some(unit), ..DecodeOptions::default() }
    }

    /// Options with a caller-stated CALYPSO characteristics (`*_chr.txt`) layout.
    pub fn with_calypso_layout(layout: CalypsoLayout) -> Self {
        DecodeOptions { calypso_layout: Some(layout), ..DecodeOptions::default() }
    }

    /// Options with a caller-stated CALYPSO feature (`*_fet.txt`) layout.
    pub fn with_calypso_feature_layout(layout: CalypsoFeatureLayout) -> Self {
        DecodeOptions { calypso_feature_layout: Some(layout), ..DecodeOptions::default() }
    }

    /// Options with a caller-stated CALYPSO header (`*_hdr.txt`) layout.
    pub fn with_calypso_header_layout(layout: CalypsoHeaderLayout) -> Self {
        DecodeOptions { calypso_header_layout: Some(layout), ..DecodeOptions::default() }
    }
}

/// Domain-separation tag for canonical registered cloud digests (version 2).
const CLOUD_DIGEST_TAG: &[u8] = b"MM-DIM-CLOUD-V2\0";
/// Domain-separation tag for canonical transcribed inspection table digests (version 2).
const TABLE_DIGEST_TAG: &[u8] = b"MM-DIM-TRANSCRIBED-V2\0";

/// Error returned by dimensional vendor decoders. Never contains raw untrusted file bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DimError {
    /// Underlying bounded-read harness error (`limit_exceeded`, `malformed`, `truncated_file`, etc.).
    Io(IoError),
    /// Recognized format without a reader ([`DimFormat::stub_reason`] says why).
    UnimplementedFormat(DimFormat),
    /// The format has a reader, but not for the variant this file uses.
    UnsupportedVariant {
        /// The format.
        format: DimFormat,
        /// Stable snake_case name of the variant.
        variant: &'static str,
    },
    /// Closed/NDA binary vendor format routed to `fid-io-plugin` (`D-068`).
    PluginRequired(DimFormat),
}

impl DimError {
    /// Stable snake_case error code.
    pub fn code(&self) -> &'static str {
        match self {
            DimError::Io(e) => e.code(),
            DimError::UnimplementedFormat(_) => "unimplemented_format",
            DimError::UnsupportedVariant { .. } => "unsupported_variant",
            DimError::PluginRequired(_) => "plugin_required",
        }
    }
}

impl fmt::Display for DimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DimError::Io(e) => write!(f, "{e}"),
            DimError::UnimplementedFormat(fmt_id) => {
                write!(
                    f,
                    "dimensional format `{}` is recognized but not read: {}",
                    fmt_id.id(),
                    fmt_id.stub_reason().unwrap_or("no reader yet")
                )
            }
            DimError::UnsupportedVariant { format, variant } => {
                write!(f, "dimensional format `{}`: variant `{variant}` is not supported", format.id())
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
    /// Coordinates `[x, y, z]` in metres in the scan's own frame. Apply
    /// [`ScanStation::transform_4x4`] to get registered coordinates.
    pub xyz_m: [f64; 3],
    /// Optional scalar reflectance / intensity, exactly as written: the formats do not
    /// declare its scale.
    pub intensity: Option<f64>,
    /// Optional 8-bit red, green, blue.
    pub rgb: Option<[u8; 3]>,
    /// For a gridded scan, the 0-based place of this point in the file's order of grid
    /// points, missing returns included.
    pub grid_index: Option<u64>,
}

/// Where the scanner stood, from the header of a gridded scan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScannerPose {
    /// Registered scanner position in metres.
    pub position_m: [f64; 3],
    /// Registered directions of the scanner's X, Y and Z axes.
    pub axes: [[f64; 3]; 3],
    /// True when position and axes agree with the registration transform within 1e-9.
    pub agrees_with_transform: bool,
}

/// One scan station (or ungridded cloud) decoded from a scanner format such as Leica `.pts`/`.ptx`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanStation {
    /// Optional grid dimensions `(cols, rows)` for structured scans (e.g. `.ptx`).
    pub grid: Option<(u32, u32)>,
    /// Registration transform `T`, indexed `[row][column]`, for column vectors:
    /// `world = T * (x, y, z, 1)`, so the translation in metres is the last **column**.
    pub transform_4x4: [[f64; 4]; 4],
    /// Scanner position and axes, if the format gives them.
    pub scanner: Option<ScannerPose>,
    /// Decoded points in SI metres, without the missing returns.
    pub points: Vec<CloudPoint>,
    /// Grid places the scanner got no return for; they are not in [`ScanStation::points`].
    pub missing_returns: u64,
}

/// Decoded point-cloud collection with deterministic `D0` canonical digest.
#[derive(Debug, Clone, PartialEq)]
pub struct RegisteredCloud {
    /// Source format.
    pub format: DimFormat,
    /// The unit the file's coordinates were in.
    pub unit: FileUnit,
    /// Ordered scan stations.
    pub stations: Vec<ScanStation>,
    /// Untrusted provenance metadata.
    pub metadata: BTreeMap<String, UntrustedText>,
}

impl RegisteredCloud {
    /// Computes the deterministic `D0` canonical ingest digest (`fid-kci::kci::Sha256`, `D-062`).
    pub fn canonical_digest(&self) -> Digest {
        let mut h = digest::Fields::new(CLOUD_DIGEST_TAG);
        h.str(self.format.id());
        h.len(self.stations.len());
        for st in &self.stations {
            match st.grid {
                Some((c, r)) => {
                    h.byte(1);
                    h.count(u64::from(c));
                    h.count(u64::from(r));
                }
                None => h.byte(0),
            }
            for row in &st.transform_4x4 {
                h.numbers(row);
            }
            match &st.scanner {
                Some(pose) => {
                    h.byte(1);
                    h.numbers(&pose.position_m);
                    for axis in &pose.axes {
                        h.numbers(axis);
                    }
                }
                None => h.byte(0),
            }
            h.count(st.missing_returns);
            h.len(st.points.len());
            for pt in &st.points {
                h.numbers(&pt.xyz_m);
                h.opt_number(pt.intensity);
                match pt.rgb {
                    Some([r, g, b]) => {
                        for v in [1, r, g, b] {
                            h.byte(v);
                        }
                    }
                    None => h.byte(0),
                }
                match pt.grid_index {
                    Some(i) => {
                        h.byte(1);
                        h.count(i);
                    }
                    None => h.byte(0),
                }
            }
        }
        h.finish()
    }
}

/// One transcribed characteristic row from a third-party CMM inspection report (`IO.RES`).
///
/// Nothing here is computed by the reader except the unit conversion [`Quantity`] names:
/// the deviation, the out-of-tolerance amount and the verdict are the file's own.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscribedCharacteristic {
    /// Characteristic identifier / name (untrusted file text).
    pub id: UntrustedText,
    /// Characteristic type label (untrusted file text, e.g. `Diameter`, `Flatness`).
    pub kind: UntrustedText,
    /// The feature the row belongs to, if the file says; rows of one feature share it.
    pub feature: Option<Arc<UntrustedText>>,
    /// What the numbers of this row measure, and so their unit.
    pub quantity: Quantity,
    /// The measured value of a table column named as such.
    pub actual: Option<f64>,
    /// A result number whose meaning the format's public documentation leaves open (a DMIS
    /// tolerance result reports a deviation, a zone or a size depending on the tolerance).
    pub reported: Option<f64>,
    /// Optional transcribed nominal value.
    pub nominal: Option<f64>,
    /// Optional upper tolerance limit (signed deviation from nominal).
    pub upper_tol: Option<f64>,
    /// Optional lower tolerance limit (signed deviation from nominal).
    pub lower_tol: Option<f64>,
    /// The deviation the file states.
    pub deviation: Option<f64>,
    /// The out-of-tolerance amount the file states.
    pub out_of_tol: Option<f64>,
    /// The file's own pass/fail word.
    pub verdict: Option<UntrustedText>,
    /// Further fields of the row this reader does not interpret, as written.
    pub extra: Vec<UntrustedText>,
    /// Optional raw unit label from the source file.
    pub unit_hint: Option<UntrustedText>,
    /// Written lexical source tokens for decoded numeric/unit fields (`D-068` rule 2, `D-071` rule 4).
    pub lexical_values: BTreeMap<String, UntrustedText>,
}

/// Whether a transcribed feature is the file's nominal or its measured feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FeatureRole {
    /// The nominal feature.
    Nominal,
    /// The feature as the third-party software reported it.
    Actual,
}

/// One feature transcribed from a third-party inspection file.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscribedFeature {
    /// Feature label.
    pub label: UntrustedText,
    /// Kind word of the file, with its material side where it has one.
    pub kind: UntrustedText,
    /// Nominal or actual.
    pub role: FeatureRole,
    /// Location in metres, in the coordinate system the file had active.
    pub position_m: [f64; 3],
    /// Axis, normal or line direction as written (not normalized).
    pub direction: Option<[f64; 3]>,
    /// Second direction of a line (normal of its plane) as written.
    pub normal: Option<[f64; 3]>,
    /// Diameter in metres.
    pub diameter_m: Option<f64>,
    /// Measured points of the feature: location in metres and direction as written.
    pub hits: Vec<([f64; 3], [f64; 3])>,
    /// Written lexical source tokens for decoded numeric/unit fields (`D-068` rule 2, `D-071` rule 4).
    pub lexical_values: BTreeMap<String, UntrustedText>,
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
    /// Transcribed features in file order.
    pub features: Vec<TranscribedFeature>,
    /// Decoded header `(key, value)` pairs verbatim as written (e.g. CALYPSO `*_hdr.txt`), empty otherwise.
    pub header_entries: Vec<(UntrustedText, UntrustedText)>,
    /// Statements, rows or columns the reader met and did not carry, by name.
    pub skipped: BTreeMap<UntrustedText, u64>,
    /// Untrusted header/run metadata (`BTreeMap` for determinism).
    pub metadata: BTreeMap<String, UntrustedText>,
}

impl TranscribedTable {
    pub(crate) fn new(format: DimFormat) -> Self {
        TranscribedTable {
            format,
            status: RecordStatus::Transcribed,
            uncertainty_claim: UncertaintyClaim::Uec0,
            characteristics: Vec::new(),
            features: Vec::new(),
            header_entries: Vec::new(),
            skipped: BTreeMap::new(),
            metadata: BTreeMap::new(),
        }
    }

    /// Computes the deterministic `D0` canonical ingest digest (`fid-kci::kci::Sha256`, `D-062`).
    pub fn canonical_digest(&self) -> Digest {
        let mut h = digest::Fields::new(TABLE_DIGEST_TAG);
        h.str(self.format.id());
        h.len(self.characteristics.len());
        for ch in &self.characteristics {
            h.text(&ch.id);
            h.text(&ch.kind);
            h.opt_text(ch.feature.as_deref());
            h.byte(ch.quantity.tag());
            for v in [ch.actual, ch.reported, ch.nominal, ch.upper_tol, ch.lower_tol, ch.deviation, ch.out_of_tol] {
                h.opt_number(v);
            }
            h.opt_text(ch.verdict.as_ref());
            h.len(ch.extra.len());
            for e in &ch.extra {
                h.text(e);
            }
            h.opt_text(ch.unit_hint.as_ref());
        }
        h.len(self.features.len());
        for f in &self.features {
            h.text(&f.label);
            h.text(&f.kind);
            h.byte(match f.role {
                FeatureRole::Nominal => 0,
                FeatureRole::Actual => 1,
            });
            h.numbers(&f.position_m);
            for v in [f.direction, f.normal] {
                match v {
                    Some(v) => {
                        h.byte(1);
                        h.numbers(&v);
                    }
                    None => h.byte(0),
                }
            }
            h.opt_number(f.diameter_m);
            h.len(f.hits.len());
            for (p, d) in &f.hits {
                h.numbers(p);
                h.numbers(d);
            }
        }
        h.tally(&self.skipped);
        if !self.header_entries.is_empty() {
            h.byte(1);
            h.str("MM-DIM-HEADER-ENTRIES-V1");
            h.len(self.header_entries.len());
            for (key, value) in &self.header_entries {
                h.text(key);
                h.text(value);
            }
        }
        h.finish()
    }
}

/// Decoded dimensional payload.
#[derive(Debug, Clone, PartialEq)]
pub enum DimDocument {
    /// Point cloud / gridded scan station(s).
    Cloud(RegisteredCloud),
    /// Transcribed CMM inspection table (`record_status: transcribed`, `UEC-0`).
    Transcribed(TranscribedTable),
    /// Points, curves and surfaces of a CAD interchange file.
    Geometry(GeometrySet),
}

/// Auto-detects the format of `bytes` (and optional `filename`) and decodes under `budget`
/// without a caller's length unit: a format that declares none fails with `unit_required`.
pub fn decode_dimensional(bytes: &[u8], filename: Option<&str>, budget: &mut Budget) -> Result<DimDocument, DimError> {
    decode_dimensional_with(bytes, filename, &DecodeOptions::default(), budget)
}

/// As [`decode_dimensional`], with what the caller knows about the file.
pub fn decode_dimensional_with(
    bytes: &[u8],
    filename: Option<&str>,
    options: &DecodeOptions,
    budget: &mut Budget,
) -> Result<DimDocument, DimError> {
    let Some(det) = detect_dim_format(bytes, filename) else {
        let ambiguous = filename.is_some_and(is_ambiguous_extension);
        return Err(if ambiguous { IoError::FormatAmbiguous } else { IoError::FormatUnknown }.into());
    };
    match det.format {
        DimFormat::LeicaPts => Ok(DimDocument::Cloud(leica::parse_pts(bytes, options, budget)?)),
        DimFormat::LeicaPtx => Ok(DimDocument::Cloud(leica::parse_ptx(bytes, options, budget)?)),
        DimFormat::AsciiXyz => Ok(DimDocument::Cloud(xyz::parse_xyz(bytes, options.length_unit, budget)?)),
        DimFormat::ZeissCalypsoTable => {
            let variant = match filename.and_then(detect::calypso_table) {
                Some(CalypsoTable::Header) => match &options.calypso_header_layout {
                    Some(layout) => {
                        return Ok(DimDocument::Transcribed(calypso::parse_calypso_hdr(bytes, layout, budget)?))
                    }
                    None => "calypso_header_table",
                },
                Some(CalypsoTable::Features) => match &options.calypso_feature_layout {
                    Some(layout) => {
                        return Ok(DimDocument::Transcribed(calypso::parse_calypso_fet(bytes, layout, budget)?))
                    }
                    None => "calypso_feature_table",
                },
                Some(CalypsoTable::Characteristics) | None => match &options.calypso_layout {
                    Some(layout) => {
                        return Ok(DimDocument::Transcribed(calypso::parse_calypso_chr(bytes, layout, budget)?))
                    }
                    None => "calypso_layout_not_stated",
                },
            };
            Err(DimError::UnsupportedVariant { format: DimFormat::ZeissCalypsoTable, variant })
        }
        DimFormat::AutoCadDxf => Ok(DimDocument::Geometry(dxf::parse_dxf(bytes, options, budget)?)),
        DimFormat::VdaFs => Ok(DimDocument::Geometry(vda_fs::parse_vda_fs(bytes, options, budget)?)),
        DimFormat::DmisOutput => Ok(DimDocument::Transcribed(dmo::parse_dmo(bytes, options, budget)?)),
        DimFormat::PcDmisGeneric => Ok(DimDocument::Transcribed(pcdmis::parse_generic_export(bytes, options, budget)?)),
        fmt if fmt.requires_plugin() => Err(DimError::PluginRequired(fmt)),
        fmt => Err(DimError::UnimplementedFormat(fmt)),
    }
}
