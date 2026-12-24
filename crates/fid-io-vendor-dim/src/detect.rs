//! Content-signature and extension detection for dimensional CMM, scanner & interchange formats (`D-068`).

/// Recognized dimensional vendor & industry-standard file formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DimFormat {
    /// Leica Cyclone ungridded `.pts` point cloud.
    LeicaPts,
    /// Leica Cyclone gridded 4×4 registered `.ptx` point cloud.
    LeicaPtx,
    /// ZEISS CALYPSO tabular export (`chr.txt` / `fet.txt` / `hdr.txt`).
    ZeissCalypsoTable,
    /// ZEISS GOM / ATOS ASCII or `.g3d` interchange.
    ZeissGomAtos,
    /// Hexagon PC-DMIS XML or Stats inspection export.
    PcDmisStats,
    /// Hexagon SpatialAnalyzer `.sa` ASCII exchange.
    SpatialAnalyzer,
    /// InnovMetric PolyWorks `.pif` Portable Image Format.
    PolyWorksPif,
    /// Renishaw MODUS / Universal DMIS Output `.dmo`.
    DmisOutput,
    /// Mitutoyo MCOSMOS / Geopak `.geo` / `.asc` / `.mea`.
    MitutoyoGeo,
    /// Nikon / Metris CAMIO `.nfl` / `.npts`.
    CamioNfl,
    /// Metrolog X4 `.x4`.
    MetrologX4,
    /// OGP Measure-X / Zone3 `.rtn`.
    OgpRtn,
    /// VDA-FS `.vda` automotive curve/surface exchange.
    VdaFs,
    /// AutoCAD DXF `.dxf` 2D/3D engineering entities.
    AutoCadDxf,
    /// FARO closed binary `.fls` laser-scan container (plugin-only per `D-068`).
    FaroFlsBinary,
}

impl DimFormat {
    /// Stable lowercase wire identifier.
    pub const fn id(self) -> &'static str {
        match self {
            DimFormat::LeicaPts => "dim.leica.pts",
            DimFormat::LeicaPtx => "dim.leica.ptx",
            DimFormat::ZeissCalypsoTable => "dim.zeiss.calypso_table",
            DimFormat::ZeissGomAtos => "dim.zeiss.gom_atos",
            DimFormat::PcDmisStats => "dim.hexagon.pcdmis",
            DimFormat::SpatialAnalyzer => "dim.hexagon.spatial_analyzer",
            DimFormat::PolyWorksPif => "dim.polyworks.pif",
            DimFormat::DmisOutput => "dim.dmis.dmo",
            DimFormat::MitutoyoGeo => "dim.mitutoyo.geo",
            DimFormat::CamioNfl => "dim.nikon.camio",
            DimFormat::MetrologX4 => "dim.metrolog.x4",
            DimFormat::OgpRtn => "dim.ogp.rtn",
            DimFormat::VdaFs => "dim.vda_fs",
            DimFormat::AutoCadDxf => "dim.dxf",
            DimFormat::FaroFlsBinary => "dim.faro.fls",
        }
    }

    /// True if this format is closed/NDA-encrypted and must route to `fid-io-plugin` (`D-068`).
    pub const fn requires_plugin(self) -> bool {
        matches!(self, DimFormat::FaroFlsBinary)
    }
}

/// Detection outcome pairing the identified format with whether magic bytes matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatDetection {
    /// Identified format.
    pub format: DimFormat,
    /// True when leading content matched a known signature.
    pub by_magic: bool,
}

fn extension_lower(filename: &str) -> Option<String> {
    let (_, ext) = filename.rsplit_once('.')?;
    if ext.is_empty() || ext.len() > 16 {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Detects a dimensional vendor/standard format from leading bytes and optional filename.
pub fn detect_dim_format(bytes: &[u8], filename: Option<&str>) -> Option<FormatDetection> {
    let ext = filename.and_then(extension_lower);
    let head = if bytes.len() > 4096 { &bytes[..4096] } else { bytes };

    // Closed binary FARO .fls magic ("LSF" / IQScan signatures) — routed to fid-io-plugin.
    if head.starts_with(b"LSF\0") || ext.as_deref() == Some("fls") {
        return Some(FormatDetection { format: DimFormat::FaroFlsBinary, by_magic: head.starts_with(b"LSF\0") });
    }
    if head.starts_with(b"#PIF") {
        return Some(FormatDetection { format: DimFormat::PolyWorksPif, by_magic: true });
    }
    if let Ok(s) = core::str::from_utf8(head) {
        let trimmed = s.trim_start();
        if trimmed.starts_with("FILNAM/") || trimmed.starts_with("DMISMD/") {
            return Some(FormatDetection { format: DimFormat::DmisOutput, by_magic: true });
        }
        if trimmed.starts_with("0\nSECTION\n") || trimmed.starts_with("0\r\nSECTION\r\n") {
            return Some(FormatDetection { format: DimFormat::AutoCadDxf, by_magic: true });
        }
        if trimmed.starts_with("planid\t") || trimmed.starts_with("chr\t") || trimmed.starts_with("id\t") {
            return Some(FormatDetection { format: DimFormat::ZeissCalypsoTable, by_magic: true });
        }
    }

    let fmt = match ext.as_deref()? {
        "pts" => DimFormat::LeicaPts,
        "ptx" => DimFormat::LeicaPtx,
        "chr" | "fet" | "hdr" => DimFormat::ZeissCalypsoTable,
        "g3d" => DimFormat::ZeissGomAtos,
        "stats" => DimFormat::PcDmisStats,
        "sa" => DimFormat::SpatialAnalyzer,
        "pif" => DimFormat::PolyWorksPif,
        "dmo" => DimFormat::DmisOutput,
        "geo" | "mea" => DimFormat::MitutoyoGeo,
        "nfl" | "npts" => DimFormat::CamioNfl,
        "x4" => DimFormat::MetrologX4,
        "rtn" => DimFormat::OgpRtn,
        "vda" => DimFormat::VdaFs,
        "dxf" => DimFormat::AutoCadDxf,
        _ => return None,
    };
    Some(FormatDetection { format: fmt, by_magic: false })
}
