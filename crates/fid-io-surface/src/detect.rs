//! Content-signature and extension detection for surface & optical metrology formats (`D-068`).

/// Recognized surface texture and optical profilometry formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceFormat {
    /// ISO 25178-71 Surfstand ASCII (`aISO-1.0` / `aBCR-1.0` style header).
    SdfAscii,
    /// ISO 25178-71 Surfstand binary (`bISO-1.0`).
    SdfBinary,
    /// ISO 25178-72 OpenGPS `.x3p` (ZIP containing `main.xml` + binary height/profile data).
    X3p,
    /// Digital Surf MountainsMap `.sur` (`DIGITAL SURF` binary header).
    DigitalSurfSur,
    /// BCR-STM 16-bit integer `.bcr`.
    Bcr,
    /// BCR-STM 32-bit float `.bcrf`.
    Bcrf,
    /// Gwyddion `.gwy` (`GWYP` container).
    GwyddionGwy,
    /// Zygo MetroPro binary `.dat`.
    ZygoDat,
    /// Zygo Mx `.datx` (HDF5 container).
    ZygoDatx,
    /// Keyence laser scanning microscope `.vk3`/`.vk4`/`.vk6`/`.vk7` (`VK4_`/`VK6_` or ZIP).
    KeyenceVk,
    /// Alicona InfiniteFocus `.al3d` (`AliconaImaging` header).
    AliconaAl3d,
    /// Sensofar `.plu` / `.plux`.
    SensofarPlu,
    /// Bruker / Veeco Wyko `.opd` / `.asc` or NanoScope `.spm`.
    BrukerSurface,
    /// Taylor Hobson stylus `.prf`.
    TaylorHobsonPrf,
    /// Mahr / Mitutoyo `.smd` / `.s3d`.
    MahrSmd,
    /// Olympus LEXT `.ols` / `.lext`.
    OlympusOls,
    /// Nanofocus `.nms` or Park Systems PSIA `.tiff`.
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
            SurfaceFormat::ZygoDatx => "surface.zygo.datx",
            SurfaceFormat::KeyenceVk => "surface.keyence.vk",
            SurfaceFormat::AliconaAl3d => "surface.alicona.al3d",
            SurfaceFormat::SensofarPlu => "surface.sensofar.plu",
            SurfaceFormat::BrukerSurface => "surface.bruker",
            SurfaceFormat::TaylorHobsonPrf => "surface.taylor_hobson.prf",
            SurfaceFormat::MahrSmd => "surface.mahr.smd",
            SurfaceFormat::OlympusOls => "surface.olympus.ols",
            SurfaceFormat::OpticalVendorOther => "surface.optical.other",
        }
    }

    /// True if this format is closed/NDA-encrypted and must route to `fid-io-plugin` (`D-068`).
    pub const fn requires_plugin(self) -> bool {
        matches!(self, SurfaceFormat::OpticalVendorOther)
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

fn extension_lower(filename: &str) -> Option<String> {
    let (_, ext) = filename.rsplit_once('.')?;
    if ext.is_empty() || ext.len() > 16 {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Detects a surface format from leading bytes (up to 64 KiB inspected) and optional filename.
pub fn detect_surface_format(bytes: &[u8], filename: Option<&str>) -> Option<FormatDetection> {
    let ext = filename.and_then(extension_lower);
    let head = if bytes.len() > 4096 { &bytes[..4096] } else { bytes };

    if head.starts_with(b"aISO-1.0") || head.starts_with(b"aBCR-1.0") {
        return Some(FormatDetection { format: SurfaceFormat::SdfAscii, by_magic: true });
    }
    if head.starts_with(b"bISO-1.0") || head.starts_with(b"bBCR-1.0") {
        return Some(FormatDetection { format: SurfaceFormat::SdfBinary, by_magic: true });
    }
    if head.starts_with(b"fileformat = bcrstm\n")
        || head.starts_with(b"fileformat = bcrstm\r\n")
        || head.starts_with(b"fileformat=bcrstm")
    {
        return Some(FormatDetection { format: SurfaceFormat::Bcr, by_magic: true });
    }
    if head.starts_with(b"fileformat = bcrf\n")
        || head.starts_with(b"fileformat = bcrf\r\n")
        || head.starts_with(b"fileformat=bcrf")
    {
        return Some(FormatDetection { format: SurfaceFormat::Bcrf, by_magic: true });
    }
    if head.starts_with(b"DIGITAL SURF") {
        return Some(FormatDetection { format: SurfaceFormat::DigitalSurfSur, by_magic: true });
    }
    if head.starts_with(b"GWYP") {
        return Some(FormatDetection { format: SurfaceFormat::GwyddionGwy, by_magic: true });
    }
    if head.starts_with(b"AliconaImaging") {
        return Some(FormatDetection { format: SurfaceFormat::AliconaAl3d, by_magic: true });
    }
    if head.starts_with(b"VK4_") || head.starts_with(b"VK6_") || head.starts_with(b"VK7_") {
        return Some(FormatDetection { format: SurfaceFormat::KeyenceVk, by_magic: true });
    }
    if head.starts_with(&[0x89, b'H', b'D', b'F', 0x0D, 0x0A, 0x1A, 0x0A]) && ext.as_deref() == Some("datx") {
        return Some(FormatDetection { format: SurfaceFormat::ZygoDatx, by_magic: true });
    }
    if head.starts_with(b"PK\x03\x04") {
        match ext.as_deref() {
            Some("x3p") => return Some(FormatDetection { format: SurfaceFormat::X3p, by_magic: true }),
            Some("plux") => return Some(FormatDetection { format: SurfaceFormat::SensofarPlu, by_magic: true }),
            Some("vk6") | Some("vk7") => {
                return Some(FormatDetection { format: SurfaceFormat::KeyenceVk, by_magic: true });
            }
            _ => {}
        }
    }
    if head.starts_with(b"\\*File list") {
        return Some(FormatDetection { format: SurfaceFormat::BrukerSurface, by_magic: true });
    }

    // Extension fallback for formats without unambiguous leading ASCII magic.
    let fmt = match ext.as_deref()? {
        "sdf" => SurfaceFormat::SdfAscii,
        "x3p" => SurfaceFormat::X3p,
        "sur" => SurfaceFormat::DigitalSurfSur,
        "bcr" => SurfaceFormat::Bcr,
        "bcrf" => SurfaceFormat::Bcrf,
        "gwy" => SurfaceFormat::GwyddionGwy,
        "dat" => SurfaceFormat::ZygoDat,
        "datx" => SurfaceFormat::ZygoDatx,
        "vk3" | "vk4" | "vk6" | "vk7" => SurfaceFormat::KeyenceVk,
        "al3d" => SurfaceFormat::AliconaAl3d,
        "plu" | "plux" => SurfaceFormat::SensofarPlu,
        "opd" | "spm" => SurfaceFormat::BrukerSurface,
        "prf" => SurfaceFormat::TaylorHobsonPrf,
        "smd" | "s3d" => SurfaceFormat::MahrSmd,
        "ols" | "lext" => SurfaceFormat::OlympusOls,
        "nms" => SurfaceFormat::OpticalVendorOther,
        _ => return None,
    };
    Some(FormatDetection { format: fmt, by_magic: false })
}
