//! Content-signature and extension detection for surface & optical metrology formats (`D-068`).
//!
//! Signatures come from the documents named in the reader modules and in
//! [`crate::undocumented`]. Four have no document behind them and are used only to say *which*
//! format is refused `[unverified]`: `AliconaImaging`, `VK6_` / `VK7_`, ZIP for `.vk6` /
//! `.vk7` / `.plux` (the last seen in a published sample file), and Park Systems PSIA private
//! TIFF tag `50432` (`0x0E031301`).

use crate::bcr;

/// Recognized surface texture and optical profilometry formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceFormat {
    /// ISO 25178-71 ASCII (`aISO-1.0`, `aBCR-1.0`).
    SdfAscii,
    /// ISO 25178-71 binary (`bISO-1.0`, `bBCR-1.0`).
    SdfBinary,
    /// ISO 25178-72 `.x3p` (ZIP containing `main.xml` and usually binary data).
    X3p,
    /// Digital Surf MountainsMap `.sur` / `.pro`.
    DigitalSurfSur,
    /// BCR-STM 16-bit integer `.bcr`.
    Bcr,
    /// BCR-STM 32-bit float `.bcrf`.
    Bcrf,
    /// Gwyddion `.gwy` (`GWYP` container).
    GwyddionGwy,
    /// Zygo MetroPro binary `.dat`.
    ZygoDat,
    /// Zygo MetroPro ASCII data file.
    ZygoAscii,
    /// Zygo MetroPro XYZ data file.
    ZygoXyz,
    /// Zygo Mx `.datx` (HDF5 container).
    ZygoDatx,
    /// Keyence laser scanning microscope `.vk3` / `.vk4` / `.vk6` / `.vk7`.
    KeyenceVk,
    /// Alicona InfiniteFocus `.al3d`.
    AliconaAl3d,
    /// Sensofar `.plu` / `.plux`.
    SensofarPlu,
    /// Wyko Vision binary `.opd`.
    WykoOpd,
    /// Wyko Vision ASCII `.asc`.
    WykoAscii,
    /// Bruker / Veeco NanoScope `.spm`.
    NanoScope,
    /// Taylor Hobson stylus `.prf`.
    TaylorHobsonPrf,
    /// ISO 5436-2 softgauge `.smd`.
    Smd,
    /// `.s3d`.
    S3d,
    /// Olympus LEXT `.ols` / `.lext`.
    OlympusOls,
    /// Park Systems PSIA `.tiff` AFM height map (`[unverified]`).
    ParkPsiaTiff,
    /// Nanofocus `.nms` (closed; plugin only).
    OpticalVendorOther,
}

impl SurfaceFormat {
    /// Stable lowercase wire identifier.
    pub const fn id(self) -> &'static str {
        match self {
            SurfaceFormat::SdfAscii => "surface.sdf.ascii",
            SurfaceFormat::SdfBinary => "surface.sdf.binary",
            SurfaceFormat::X3p => "surface.x3p",
            SurfaceFormat::DigitalSurfSur => "surface.sur",
            SurfaceFormat::Bcr => "surface.bcr",
            SurfaceFormat::Bcrf => "surface.bcrf",
            SurfaceFormat::GwyddionGwy => "surface.gwy",
            SurfaceFormat::ZygoDat => "surface.zygo.dat",
            SurfaceFormat::ZygoAscii => "surface.zygo.ascii",
            SurfaceFormat::ZygoXyz => "surface.zygo.xyz",
            SurfaceFormat::ZygoDatx => "surface.zygo.datx",
            SurfaceFormat::KeyenceVk => "surface.keyence.vk",
            SurfaceFormat::AliconaAl3d => "surface.alicona.al3d",
            SurfaceFormat::SensofarPlu => "surface.sensofar.plu",
            SurfaceFormat::WykoOpd => "surface.wyko.opd",
            SurfaceFormat::WykoAscii => "surface.wyko.ascii",
            SurfaceFormat::NanoScope => "surface.nanoscope.spm",
            SurfaceFormat::TaylorHobsonPrf => "surface.taylor_hobson.prf",
            SurfaceFormat::Smd => "surface.smd",
            SurfaceFormat::S3d => "surface.s3d",
            SurfaceFormat::OlympusOls => "surface.olympus.ols",
            SurfaceFormat::ParkPsiaTiff => "surface.park.psia.tiff",
            SurfaceFormat::OpticalVendorOther => "surface.optical.other",
        }
    }

    /// True if this format is closed/NDA-encrypted and must route to `fid-io-plugin` (`D-068`).
    pub const fn requires_plugin(self) -> bool {
        matches!(self, SurfaceFormat::OpticalVendorOther)
    }

    /// True if the reader takes [`crate::DecodeOptions::lateral_pitch_m`]: always needed, except
    /// for the two Zygo text formats, which need it only when they state a resolution of zero.
    pub const fn accepts_lateral_pitch(self) -> bool {
        matches!(
            self,
            SurfaceFormat::ZygoDat
                | SurfaceFormat::ZygoAscii
                | SurfaceFormat::ZygoXyz
                | SurfaceFormat::WykoAscii
                | SurfaceFormat::NanoScope
        )
    }
}

/// Detection outcome pairing the identified format with whether magic bytes matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatDetection {
    /// Identified surface format.
    pub format: SurfaceFormat,
    /// True when content magic bytes matched (not extension alone).
    pub by_magic: bool,
}

/// Leading bytes that name one format by themselves.
const SIGNATURES: &[(&[u8], SurfaceFormat)] = &[
    (b"aISO-1.0", SurfaceFormat::SdfAscii),
    (b"aBCR-1.0", SurfaceFormat::SdfAscii),
    // The version field of the profile files NIST publishes.
    (b"aB46-1.0", SurfaceFormat::SdfAscii),
    (b"bISO-1.0", SurfaceFormat::SdfBinary),
    (b"bBCR-1.0", SurfaceFormat::SdfBinary),
    (b"DIGITAL SURF", SurfaceFormat::DigitalSurfSur),
    (b"DSCOMPRESSED", SurfaceFormat::DigitalSurfSur),
    (b"GWYP", SurfaceFormat::GwyddionGwy),
    (b"\x88\x1B\x03\x6F", SurfaceFormat::ZygoDat),
    (b"\x88\x1B\x03\x70", SurfaceFormat::ZygoDat),
    (b"\x88\x1B\x03\x71", SurfaceFormat::ZygoDat),
    (b"Zygo ASCII Data File", SurfaceFormat::ZygoAscii),
    (b"Zygo XYZ Data File", SurfaceFormat::ZygoXyz),
    (b"Wyko ASCII Data File", SurfaceFormat::WykoAscii),
    (b"\\*File list", SurfaceFormat::NanoScope),
    (b"ISO 5436", SurfaceFormat::Smd),
    (b"VK4_", SurfaceFormat::KeyenceVk),
    (b"VK6_", SurfaceFormat::KeyenceVk),
    (b"VK7_", SurfaceFormat::KeyenceVk),
    (b"AliconaImaging", SurfaceFormat::AliconaAl3d),
];

/// Containers that hold many kinds of file: the extension must name the format.
const CONTAINERS: &[(&[u8], &str, SurfaceFormat)] = &[
    (b"PK\x03\x04", "x3p", SurfaceFormat::X3p),
    (b"PK\x03\x04", "plux", SurfaceFormat::SensofarPlu),
    (b"PK\x03\x04", "vk6", SurfaceFormat::KeyenceVk),
    (b"PK\x03\x04", "vk7", SurfaceFormat::KeyenceVk),
    (b"\x89HDF\r\n\x1A\n", "datx", SurfaceFormat::ZygoDatx),
];

fn extension_lower(filename: &str) -> Option<String> {
    let (_, ext) = filename.rsplit_once('.')?;
    if ext.is_empty() || ext.len() > 16 {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Detects a surface format from its leading bytes and, failing that, the filename extension.
pub fn detect_surface_format(bytes: &[u8], filename: Option<&str>) -> Option<FormatDetection> {
    let ext = filename.and_then(extension_lower);
    let magic = SIGNATURES
        .iter()
        .find(|(sig, _)| bytes.starts_with(sig))
        .map(|&(_, format)| format)
        .or_else(|| bcr::sniff(bytes))
        .or_else(|| crate::psia::sniff(bytes))
        .or_else(|| {
            let found = CONTAINERS.iter().find(|(sig, e, _)| bytes.starts_with(sig) && ext.as_deref() == Some(*e));
            found.map(|&(_, _, format)| format)
        });
    if let Some(format) = magic {
        return Some(FormatDetection { format, by_magic: true });
    }

    // Extension fallback. A reader still checks the content.
    let format = match ext.as_deref()? {
        "sdf" => SurfaceFormat::SdfAscii,
        "x3p" => SurfaceFormat::X3p,
        "sur" | "pro" => SurfaceFormat::DigitalSurfSur,
        "bcr" => SurfaceFormat::Bcr,
        "bcrf" => SurfaceFormat::Bcrf,
        "gwy" => SurfaceFormat::GwyddionGwy,
        "dat" => SurfaceFormat::ZygoDat,
        "datx" => SurfaceFormat::ZygoDatx,
        "vk3" | "vk4" | "vk6" | "vk7" => SurfaceFormat::KeyenceVk,
        "al3d" => SurfaceFormat::AliconaAl3d,
        "plu" | "plux" => SurfaceFormat::SensofarPlu,
        "opd" => SurfaceFormat::WykoOpd,
        "spm" => SurfaceFormat::NanoScope,
        "prf" => SurfaceFormat::TaylorHobsonPrf,
        "smd" => SurfaceFormat::Smd,
        "s3d" => SurfaceFormat::S3d,
        "ols" | "lext" => SurfaceFormat::OlympusOls,
        "nms" => SurfaceFormat::OpticalVendorOther,
        _ => return None,
    };
    Some(FormatDetection { format, by_magic: false })
}
