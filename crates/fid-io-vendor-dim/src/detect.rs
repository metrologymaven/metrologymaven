//! Content-signature and extension detection for dimensional CMM, scanner and interchange
//! formats (`D-068`).
//!
//! A signature counts only if a public document describes it:
//!
//! | Format | Signature | Document |
//! |---|---|---|
//! | DXF, ASCII | group `0` with `SECTION` after optional `999` comments | see [`crate::dxf`] |
//! | DXF, binary | the 22-byte sentinel | see [`crate::dxf`] |
//! | VDA-FS | first line `name = HEADER / n` | see [`crate::vda_fs`] |
//! | DMIS output | first statement `FILNAM/` | see [`crate::dmo`] |
//! | PC-DMIS generic export | ` AX:` or ` HITS` rows | see [`crate::pcdmis`] |
//! | CALYPSO | file names `*_chr.txt`, `*_hdr.txt`, `*_fet.txt`; first column `planid` | see [`crate::calypso`] |
//! | FARO `.fls` | OLE2 compound file, together with the extension | PRONOM `fmt/1397`, <https://www.nationalarchives.gov.uk/PRONOM/fmt/1397> |
//!
//! Everything else is recognised by its extension alone. `.asc` belongs to several of the
//! formats, so it names none of them ([`is_ambiguous_extension`]).

use crate::text::Lines;

/// Recognized dimensional vendor & industry-standard file formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DimFormat {
    /// Leica Cyclone ungridded `.pts` point cloud.
    LeicaPts,
    /// Leica Cyclone gridded 4×4 registered `.ptx` point cloud.
    LeicaPtx,
    /// ZEISS CALYPSO table files (`*_chr.txt`, `*_fet.txt`, `*_hdr.txt`).
    ZeissCalypsoTable,
    /// ZEISS GOM / ATOS ASCII or `.g3d` interchange.
    ZeissGomAtos,
    /// Hexagon PC-DMIS XML or Stats inspection export.
    PcDmisStats,
    /// Hexagon PC-DMIS "Generic" text export (comma-separated).
    PcDmisGeneric,
    /// Hexagon SpatialAnalyzer ASCII exchange.
    SpatialAnalyzer,
    /// InnovMetric PolyWorks `.pif`.
    PolyWorksPif,
    /// DMIS output `.dmo`.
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
            DimFormat::PcDmisGeneric => "dim.hexagon.pcdmis_generic",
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

    /// Why this format has no reader (`D-068` rule 3), or `None` if it has one or goes to a
    /// plugin.
    pub const fn stub_reason(self) -> Option<&'static str> {
        match self {
            DimFormat::ZeissGomAtos => {
                Some("no public description of the columns, the header or the unit of GOM/ATOS exports was found")
            }
            DimFormat::PcDmisStats => {
                Some("Hexagon names the XML and statistics exports but publishes no layout for them")
            }
            DimFormat::SpatialAnalyzer => {
                Some("no public description of SpatialAnalyzer's predefined ASCII layouts was reachable")
            }
            DimFormat::PolyWorksPif => Some("no public description of the PIF byte layout was found"),
            DimFormat::MitutoyoGeo => {
                Some("Geopak output follows a template the user edits, so there is no fixed layout to read")
            }
            DimFormat::CamioNfl => Some("no public description of CAMIO .nfl or .npts files was found"),
            DimFormat::MetrologX4 => Some("no public description of Metrolog X4 files was found"),
            DimFormat::OgpRtn => Some("no public description of OGP .rtn files was found"),
            DimFormat::LeicaPts
            | DimFormat::LeicaPtx
            | DimFormat::ZeissCalypsoTable
            | DimFormat::PcDmisGeneric
            | DimFormat::DmisOutput
            | DimFormat::VdaFs
            | DimFormat::AutoCadDxf
            | DimFormat::FaroFlsBinary => None,
        }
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

/// How many leading bytes the text signatures look at.
const HEAD: usize = 4096;

/// The first bytes of an OLE2 compound file.
const OLE2: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

fn extension_lower(filename: &str) -> Option<String> {
    let (_, ext) = filename.rsplit_once('.')?;
    if ext.is_empty() || ext.len() > 16 {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// True for an extension that several of the formats use and that settles nothing by itself.
pub fn is_ambiguous_extension(filename: &str) -> bool {
    extension_lower(filename).as_deref() == Some("asc")
}

/// Which CALYPSO table a file name announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalypsoTable {
    Characteristics,
    Header,
    Features,
}

pub(crate) fn calypso_table(filename: &str) -> Option<CalypsoTable> {
    let name = filename.to_ascii_lowercase();
    if name.ends_with("_chr.txt") {
        Some(CalypsoTable::Characteristics)
    } else if name.ends_with("_hdr.txt") {
        Some(CalypsoTable::Header)
    } else if name.ends_with("_fet.txt") {
        Some(CalypsoTable::Features)
    } else {
        None
    }
}

fn text_signature(head: &[u8]) -> Option<DimFormat> {
    if crate::dxf::looks_like_dxf(head) {
        return Some(DimFormat::AutoCadDxf);
    }
    if crate::dmo::looks_like_dmo(head) {
        return Some(DimFormat::DmisOutput);
    }
    let first = Lines::new(head).find(|l| !l.bytes.trim_ascii().is_empty())?;
    if crate::vda_fs::header_line_count(first.bytes).is_some() {
        return Some(DimFormat::VdaFs);
    }
    if first.bytes.starts_with(b"planid\t") {
        return Some(DimFormat::ZeissCalypsoTable);
    }
    crate::pcdmis::looks_like_generic_export(head).then_some(DimFormat::PcDmisGeneric)
}

/// Detects a dimensional vendor/standard format from leading bytes and optional filename.
pub fn detect_dim_format(bytes: &[u8], filename: Option<&str>) -> Option<FormatDetection> {
    let by_name = |format| Some(FormatDetection { format, by_magic: false });
    let ext = filename.and_then(extension_lower);
    let head = bytes.get(..HEAD).unwrap_or(bytes);

    if ext.as_deref() == Some("fls") {
        return Some(FormatDetection { format: DimFormat::FaroFlsBinary, by_magic: head.starts_with(OLE2) });
    }
    if let Some(format) = text_signature(head) {
        return Some(FormatDetection { format, by_magic: true });
    }
    if filename.and_then(calypso_table).is_some() {
        return by_name(DimFormat::ZeissCalypsoTable);
    }
    by_name(match ext.as_deref()? {
        "pts" => DimFormat::LeicaPts,
        "ptx" => DimFormat::LeicaPtx,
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
    })
}
