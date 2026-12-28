//! Non-poisoning `fid-io-plugin` ABI `1.0` (`HOST_CONTRACT_VERSION`) hooks for closed/NDA and
//! undocumented dimensional vendor formats (`D-068` rule 3, `D-071` rule 4).
//!
//! # Container-Poisoning Safeguard
//! `fid_io_plugin::abi::adapter::register_descriptor` registers every `PluginFormatSpec::signatures`
//! entry into `fid-io-reg::Registry` at priority `50`. Because OLE2 CFBF
//! (`\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1`) is already shared with `fid-io-cad-ext`'s `cad-ole2-vendor`
//! (at priority `50`) and legacy Office files, **ALL** 9 dimensional vendor plugin specifications —
//! including FARO `.fls` — emit empty `descriptor_signatures: &[]`. Combined with `.fls` extension
//! declaration, `Registry::detect` actively prevents SOLIDWORKS/Inventor OLE2 misdetection of
//! `.fls` files while [`sniff_vendor_dim_container`] provides safe, bounded, panic-free container
//! routing.

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::CValue;
use fid_io_plugin::abi::adapter::register_descriptor;
use fid_io_plugin::abi::{
    negotiate_version, AbiError, ByteSignature, ContractVersion, PluginDescriptor, PluginFormatSpec, RequestedCaps,
    HOST_CONTRACT_VERSION,
};
use fid_io_reg::detect::{
    extension_of, DETECT_PREFIX_LEN, MAX_EXTENSIONS, MAX_EXTENSION_LEN, MAX_OPTIONS_SCHEMA_BYTES, MAX_SIGNATURES,
};
use fid_io_reg::{Direction, FormatDescriptor, FormatId, Origin, Phase, ReaderId, Registry, VersionToken};

use crate::detect::DimFormat;
use crate::text::Lines;

/// OLE2 Compound File Binary Format header bytes.
const OLE2_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Wire `FormatId`s owned exclusively by first-party decoded dimensional readers.
const FIRST_PARTY_FORMAT_IDS: &[&str] = &[
    DimFormat::LeicaPts.registry_id(),
    DimFormat::LeicaPtx.registry_id(),
    DimFormat::ZeissCalypsoTable.registry_id(),
    DimFormat::AutoCadDxf.registry_id(),
    DimFormat::VdaFs.registry_id(),
    DimFormat::DmisOutput.registry_id(),
    DimFormat::PcDmisGeneric.registry_id(),
    DimFormat::AsciiXyz.registry_id(),
];

/// ZIP archive entry paths identifying open/first-party ZIP formats that MUST NEVER be claimed
/// by any dimensional vendor plugin (even if misnamed `.fls`, `.pif`, `.g3d`, or `.x4`).
const PROTECTED_ZIP_ENTRIES: &[&[u8]] = &[
    b"main.xml",            // ISO 25178-72 .x3p
    b"md5checksum.hex",     // ISO 25178-72 .x3p
    b"[Content_Types].xml", // OPC (.3mf, .xlsx, .docx)
    b"_rels/.rels",         // OPC (.3mf, .xlsx, .docx)
    b"_rels\\.rels",        // OPC (.3mf, .xlsx, .docx) with Windows separator
    b"manifest.json",       // Metrology Maven .fidpkg
];

/// Maximum candidate `PK\x03\x04` / `PK\x01\x02` header inspections inside a bounded
/// `DETECT_PREFIX_LEN` window (`65_536 / 4 = 16_384`; all 4 signature bytes are distinct so
/// matches cannot overlap and every byte is scanned at most once in `O(N)` time).
const MAX_PREFIX_LOCAL_HEADERS: usize = DETECT_PREFIX_LEN / 4;

/// Identified closed/NDA or undocumented dimensional vendor format routed to `fid-io-plugin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorDimSniff {
    /// Underlying recognized [`DimFormat`].
    pub format: DimFormat,
    /// Valid `fid-io-reg` [`FormatId`] wire identifier (`[a-z0-9.-]+`, zero underscores).
    pub format_id: &'static str,
    /// Human-readable vendor / format family label.
    pub vendor: &'static str,
    /// Valid `fid-io-reg` [`ReaderId`] for the sandboxed plugin (`[a-z0-9.-]+`).
    pub plugin_id: &'static str,
    /// Unambiguous non-container byte signatures safe for `PluginFormatSpec::signatures`.
    /// Always empty (`&[]`) for OLE2/ZIP/extension-only dimensional vendor formats.
    pub descriptor_signatures: &'static [(u32, &'static [u8])],
    /// Lowercase ASCII alphanumeric file extensions (without leading dot).
    pub extensions: &'static [&'static str],
    /// Required `fid-io-plugin` ABI contract version (`HOST_CONTRACT_VERSION`, `1.0`).
    pub required_contract: ContractVersion,
}

impl VendorDimSniff {
    /// Builds and validates an ABI `1.0` [`PluginDescriptor`] (`Phase::new(2)`, bounded caps,
    /// zero container-poisoning signatures) and negotiates compatibility with [`HOST_CONTRACT_VERSION`].
    pub fn build_plugin_descriptor(
        &self,
        plugin_version: &str,
        max_memory_bytes: u64,
        max_wall_ms: u64,
    ) -> Result<PluginDescriptor, AbiError> {
        let phase = Phase::new(2).ok_or_else(|| AbiError::DescriptorInvalid {
            field: "phase".to_string(),
            detail: "invalid phase constant".to_string(),
        })?;
        let format_id = FormatId::new(self.format_id).map_err(|_| AbiError::DescriptorInvalid {
            field: "format_id".to_string(),
            detail: format!("invalid FormatId `{}`", self.format_id),
        })?;
        let plugin_id = ReaderId::new(self.plugin_id).map_err(|_| AbiError::DescriptorInvalid {
            field: "plugin_id".to_string(),
            detail: format!("invalid ReaderId `{}`", self.plugin_id),
        })?;
        let version = VersionToken::new(plugin_version).map_err(|_| AbiError::DescriptorInvalid {
            field: "version".to_string(),
            detail: "invalid plugin version token".to_string(),
        })?;
        let signatures = self
            .descriptor_signatures
            .iter()
            .map(|&(offset, bytes)| ByteSignature { offset, bytes: bytes.to_vec() })
            .collect();
        let spec = PluginFormatSpec {
            format_id,
            direction: Direction::Import,
            version_min: "*".to_string(),
            version_max: "*".to_string(),
            signatures,
            extensions: self.extensions.iter().map(|s| (*s).to_string()).collect(),
            options_schema: CValue::Obj(BTreeMap::new()),
            phase,
        };
        let desc = PluginDescriptor {
            plugin_id,
            version,
            contract: self.required_contract,
            formats: vec![spec],
            requested_caps: RequestedCaps { max_memory_bytes, max_wall_ms },
        };
        validate_plugin_descriptor(&desc)?;
        Ok(desc)
    }

    /// Builds, validates, and registers this vendor format's ABI `1.0` [`PluginDescriptor`] into
    /// `registry` under [`Origin::Plugin`].
    pub fn register_plugin(
        &self,
        registry: &mut Registry,
        plugin_version: &str,
        max_memory_bytes: u64,
        max_wall_ms: u64,
    ) -> Result<Vec<FormatDescriptor>, AbiError> {
        let desc = self.build_plugin_descriptor(plugin_version, max_memory_bytes, max_wall_ms)?;
        register_descriptor(registry, &desc, Origin::Plugin, HOST_CONTRACT_VERSION)
    }
}

/// Returns the ABI `1.0` plugin specification for closed/NDA or undocumented vendor dimensional
/// formats, or `None` for the 8 first-party decoded formats.
pub fn plugin_spec_for_format(format: DimFormat) -> Option<VendorDimSniff> {
    match format {
        DimFormat::FaroFlsBinary => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "FARO Laser Scanner (.fls)",
            plugin_id: "fid.plugin.faro.fls",
            // STRICT: NEVER emit OLE2 magic into PluginDescriptor::signatures!
            descriptor_signatures: &[],
            extensions: &["fls"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        DimFormat::ZeissGomAtos => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "ZEISS GOM / ATOS (.g3d)",
            plugin_id: "fid.plugin.zeiss.gom-atos",
            descriptor_signatures: &[],
            extensions: &["g3d"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        DimFormat::PcDmisStats => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "Hexagon PC-DMIS Stats (.stats)",
            plugin_id: "fid.plugin.hexagon.pcdmis",
            descriptor_signatures: &[],
            extensions: &["stats"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        DimFormat::SpatialAnalyzer => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "Hexagon SpatialAnalyzer (.sa)",
            plugin_id: "fid.plugin.hexagon.spatial-analyzer",
            descriptor_signatures: &[],
            extensions: &["sa"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        DimFormat::PolyWorksPif => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "InnovMetric PolyWorks (.pif)",
            plugin_id: "fid.plugin.polyworks.pif",
            descriptor_signatures: &[],
            extensions: &["pif"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        DimFormat::MitutoyoGeo => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "Mitutoyo MCOSMOS / Geopak (.geo/.mea)",
            plugin_id: "fid.plugin.mitutoyo.geo",
            descriptor_signatures: &[],
            extensions: &["geo", "mea"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        DimFormat::CamioNfl => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "Nikon / Metris CAMIO (.nfl/.npts)",
            plugin_id: "fid.plugin.nikon.camio",
            descriptor_signatures: &[],
            extensions: &["nfl", "npts"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        DimFormat::MetrologX4 => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "Metrolog X4 (.x4)",
            plugin_id: "fid.plugin.metrolog.x4",
            descriptor_signatures: &[],
            extensions: &["x4"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        DimFormat::OgpRtn => Some(VendorDimSniff {
            format,
            format_id: format.registry_id(),
            vendor: "OGP Measure-X / Zone3 (.rtn)",
            plugin_id: "fid.plugin.ogp.rtn",
            descriptor_signatures: &[],
            extensions: &["rtn"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        // All 8 first-party decoded formats return None.
        DimFormat::LeicaPts
        | DimFormat::LeicaPtx
        | DimFormat::ZeissCalypsoTable
        | DimFormat::AutoCadDxf
        | DimFormat::VdaFs
        | DimFormat::DmisOutput
        | DimFormat::PcDmisGeneric
        | DimFormat::AsciiXyz => None,
    }
}

fn eq_bytes(a: &[u8], b: &[u8], case_insensitive: bool) -> bool {
    if case_insensitive {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn starts_with_bytes(haystack: &[u8], prefix: &[u8], case_insensitive: bool) -> bool {
    haystack.get(..prefix.len()).is_some_and(|head| eq_bytes(head, prefix, case_insensitive))
}

fn strip_bom_and_ws(mut s: &[u8]) -> &[u8] {
    loop {
        let trimmed = s.trim_ascii_start();
        if let Some(rest) = trimmed.strip_prefix(b"\xef\xbb\xbf") {
            s = rest;
        } else {
            return trimmed;
        }
    }
}

fn is_poisoned_signature(offset: u32, bytes: &[u8]) -> bool {
    const MAGIC_TABLE: &[(u64, &[u8], bool)] = &[
        // Generic containers + extended fixed continuations so container-tail exploits overlap on >= 2 bytes
        (0, b"PK\x03\x04", true),
        (0, b"PK\x03\x04\x14\x00", true),
        (0, b"PK\x05\x06", true),
        (0, b"PK\x07\x08", true),
        (0, OLE2_MAGIC, false),
        (0, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1\x00\x00\x00\x00", false),
        (0, b"<?xml", true),
        (0, b"<?xml ", true),
        (0, b"\xef\xbb\xbf<?xml", true),
        (0, b"\xef\xbb\xbf<?xml ", true),
        (3, b"<?xml", true),
        (3, b"<?xml ", true),
        (0, b"II\x2A\x00", true),
        (0, b"MM\x00\x2A", true),
        (0, b"II\x2B\x00", true),
        (0, b"MM\x00\x2B", true),
        (0, b"\x89HDF\r\n\x1A\n", true),
        (0, b"%PDF-", true),
        (0, b"%PDF-1.", true),
        (0, b"%PDF-2.", true),
        (0, b"\x89PNG\r\n\x1a\n", true),
        (0, b"\x89PNG\r\n\x1a\n\x00\x00\x00", true),
        // Workspace open/first-party & BOM-shifted (offset 3) magics
        (0, b"<QIFDocument", true),
        (3, b"<QIFDocument", true),
        (0, b"id,x,y,z", true),
        (3, b"id,x,y,z", true),
        (0, b"x,y,z", true),
        (3, b"x,y,z", true),
        (0, b"DMISMN/", true),
        (3, b"DMISMN/", true),
        (0, b"ISO-10303-21;", true),
        (0, b"ASTM-E57", true),
        (0, b"LASF", true),
        (0, b"glTF", true),
        (0, b"ply\n", true),
        (0, b"ply\r\n", true),
        (0, b"OFF\n", true),
        (0, b"OFF\r\n", true),
        (0, b"solid", true),
        (3, b"solid", true),
        (0, b"K0100 ", true),
        (3, b"K0100 ", true),
        (0, b"FILNAM/", true),
        (3, b"FILNAM/", true),
        (0, b"AutoCAD Binary DXF", true),
        (0, b"NRRD000", true),
        (128, b"DICM", true),
        (0, b"DBRep_DrawableShape", true),
        (0, b"3D Geometry File        ", true),
        (0, b"**ABCDEFGHIJKLMNOPQRSTUVWXYZ", true),
        (0, b"GWYP", true),
        (0, b"ISO 5436", true),
        (0, b"aISO-1.0", true),
        (0, b"bISO-1.0", true),
        (0, b"aBCR-1.0", true),
        (0, b"bBCR-1.0", true),
        (0, b"aB46-1.0", true),
        (0, b"Zygo ", true),
        (0, b"Wyko ", true),
        (0, b"\\*File list", true),
        (0, b"FA(", true),
        (3, b"FA(", true),
        (0, b"TA(", true),
        (3, b"TA(", true),
        (0, b"DIGITAL SURF", true),
        (0, b"DSCOMPRESSED", true),
        (0, b"AliconaImaging", true),
        (0, b"VK4_", true),
        (0, b"VK6_", true),
        (0, b"VK7_", true),
        (0, b"V5_CFV2", true),
        (0, b"#UGC:2", true),
        (0, b"ACIS BinaryFile", true),
        (0, b"ASM BinaryFile", true),
        (0, b"PARASOLID_BIN", true),
    ];
    const UNANCHORED_TEXT_PREFIXES: &[&[u8]] = &[
        b"<",
        b"{",
        b"[",
        b"<?xml",
        b"?xml",
        b"qifdocument",
        b":qifdocument",
        b"dmismn/",
        b"id,x,y,z",
        b"x,y,z",
        b"solid",
        b"k0100 ",
        b"fa(",
        b"ta(",
        b"filnam/",
        b"iso-10303-21;",
        b"ply\n",
        b"ply\r\n",
        b"off\n",
        b"off\r\n",
        b"zygo ",
        b"wyko ",
    ];

    // 1. Offset-overlap check against every generic container and workspace magic.
    //    Require overlap length >= 2 (or full-signature / full-magic containment) so unrelated
    //    non-zero-offset vendor headers are not rejected on a 1-byte coincidence while all
    //    container-tail and offset-shifted hijack slices remain blocked.
    let s_start = u64::from(offset);
    let s_end = s_start.saturating_add(bytes.len() as u64);
    for &(m_off, m, ci) in MAGIC_TABLE {
        let m_end = m_off.saturating_add(m.len() as u64);
        let ov_start = s_start.max(m_off);
        let ov_end = s_end.min(m_end);
        if ov_start < ov_end {
            let ov_len = ov_end.saturating_sub(ov_start);
            if ov_len >= 2 || ov_len == bytes.len() as u64 || ov_len == m.len() as u64 {
                let s_lo = usize::try_from(ov_start.saturating_sub(s_start)).ok();
                let s_hi = usize::try_from(ov_end.saturating_sub(s_start)).ok();
                let m_lo = usize::try_from(ov_start.saturating_sub(m_off)).ok();
                let m_hi = usize::try_from(ov_end.saturating_sub(m_off)).ok();
                if let (Some(s_lo), Some(s_hi), Some(m_lo), Some(m_hi)) = (s_lo, s_hi, m_lo, m_hi) {
                    if let (Some(s_slice), Some(m_slice)) = (bytes.get(s_lo..s_hi), m.get(m_lo..m_hi)) {
                        if eq_bytes(s_slice, m_slice, ci) {
                            return true;
                        }
                    }
                }
            }
        }
    }

    // 2. Unanchored / UTF-8 BOM / leading-whitespace check at any offset.
    let trimmed = strip_bom_and_ws(bytes);
    if trimmed.is_empty() {
        return true;
    }
    if UNANCHORED_TEXT_PREFIXES.iter().any(|&p| starts_with_bytes(trimmed, p, true)) {
        return true;
    }
    MAGIC_TABLE.iter().any(|&(_, m, ci)| {
        starts_with_bytes(trimmed, m, ci) || (trimmed.len() >= 4 && starts_with_bytes(m, trimmed, ci))
    })
}

/// Validates an untrusted dimensional [`PluginDescriptor`] against ABI `1.0`, `fid-io-reg`
/// descriptor bounds, first-party ID reservation, and container/extension-poisoning rules.
pub fn validate_plugin_descriptor(desc: &PluginDescriptor) -> Result<(), AbiError> {
    desc.validate()?;
    negotiate_version(HOST_CONTRACT_VERSION, desc.contract)?;

    let prefix_cap = DETECT_PREFIX_LEN as u64;
    for spec in &desc.formats {
        if FIRST_PARTY_FORMAT_IDS.contains(&spec.format_id.as_str()) {
            return Err(AbiError::DescriptorInvalid {
                field: "formats.format_id".to_string(),
                detail: "cannot override first-party dimensional format id".to_string(),
            });
        }
        match fid_canon::to_canonical_bytes(&spec.options_schema) {
            Ok(bytes) if bytes.len() <= MAX_OPTIONS_SCHEMA_BYTES => {}
            Ok(_) => {
                return Err(AbiError::DescriptorInvalid {
                    field: "formats.options_schema".to_string(),
                    detail: "options schema exceeds registry limit".to_string(),
                });
            }
            Err(_) => {
                return Err(AbiError::DescriptorInvalid {
                    field: "formats.options_schema".to_string(),
                    detail: "options schema is not canonicalizable".to_string(),
                });
            }
        }
        if spec.signatures.len() > MAX_SIGNATURES {
            return Err(AbiError::DescriptorInvalid {
                field: "formats.signatures".to_string(),
                detail: "signature count exceeds registry limit".to_string(),
            });
        }
        if spec.extensions.len() > MAX_EXTENSIONS {
            return Err(AbiError::DescriptorInvalid {
                field: "formats.extensions".to_string(),
                detail: "extension count exceeds registry limit".to_string(),
            });
        }
        let mut seen_exts = BTreeSet::new();
        for ext in &spec.extensions {
            if ext.is_empty()
                || ext.len() > MAX_EXTENSION_LEN
                || !ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            {
                return Err(AbiError::DescriptorInvalid {
                    field: "formats.extensions".to_string(),
                    detail: "invalid registry extension syntax".to_string(),
                });
            }
            if ext == "asc" || ext == "xml" {
                return Err(AbiError::DescriptorInvalid {
                    field: "formats.extensions".to_string(),
                    detail: "ambiguous or protected extension forbidden for dimensional plugins".to_string(),
                });
            }
            if !seen_exts.insert(ext.as_str()) {
                return Err(AbiError::DescriptorInvalid {
                    field: "formats.extensions".to_string(),
                    detail: "duplicate extension in plugin format spec".to_string(),
                });
            }
        }
        for sig in &spec.signatures {
            if sig.bytes.len() < 4 {
                return Err(AbiError::DescriptorInvalid {
                    field: "formats.signatures".to_string(),
                    detail: "plugin signature must be at least 4 bytes".to_string(),
                });
            }
            let end = u64::from(sig.offset).checked_add(sig.bytes.len() as u64);
            if !end.is_some_and(|e| e <= prefix_cap) {
                return Err(AbiError::DescriptorInvalid {
                    field: "formats.signatures".to_string(),
                    detail: "signature extends beyond registry detection prefix".to_string(),
                });
            }
            if is_poisoned_signature(sig.offset, &sig.bytes) {
                return Err(AbiError::DescriptorInvalid {
                    field: "formats.signatures".to_string(),
                    detail: "generic container or open-format signature forbidden for plugins".to_string(),
                });
            }
        }
    }
    Ok(())
}

/// Suffix-first protected ZIP entry check with a shared linear byte budget across the whole
/// container scan. Fails closed (`true`) if overlapping hostile slash-prefix bombs exhaust the
/// budget, preserving strict `O(min(len, DETECT_PREFIX_LEN))` worst-case time.
fn is_protected_zip_entry(name: &[u8], remaining_prefix_budget: &mut usize) -> bool {
    let Some(prefix_len) = PROTECTED_ZIP_ENTRIES.iter().find_map(|&p| {
        let split = name.len().checked_sub(p.len())?;
        let suffix = name.get(split..)?;
        suffix.eq_ignore_ascii_case(p).then_some(split)
    }) else {
        return false;
    };
    let Some(mut leading) = name.get(..prefix_len) else {
        return true;
    };
    while !leading.is_empty() {
        if *remaining_prefix_budget == 0 {
            return true;
        }
        if let Some(rest) = leading.strip_prefix(b"./").or_else(|| leading.strip_prefix(b".\\")) {
            *remaining_prefix_budget = remaining_prefix_budget.saturating_sub(2);
            leading = rest;
        } else if let Some(rest) = leading.strip_prefix(b"/").or_else(|| leading.strip_prefix(b"\\")) {
            *remaining_prefix_budget = remaining_prefix_budget.saturating_sub(1);
            leading = rest;
        } else {
            *remaining_prefix_budget = remaining_prefix_budget.saturating_sub(1);
            return false;
        }
    }
    true
}

fn find_next_sig(scan: &[u8], from: usize, sig: &[u8; 4]) -> Option<usize> {
    let tail = scan.get(from..)?;
    let rel = tail.windows(4).position(|w| w == sig)?;
    from.checked_add(rel)
}

fn scan_cd_slice(cd_slice: &[u8], remaining_prefix_budget: &mut usize) -> bool {
    let Some(mut cd_off) = find_next_sig(cd_slice, 0, b"PK\x01\x02") else {
        return false;
    };
    for _ in 0..MAX_PREFIX_LOCAL_HEADERS {
        let Some(hdr_end) = cd_off.checked_add(46) else {
            break;
        };
        let Some(hdr_slice) = cd_slice.get(cd_off..hdr_end) else {
            break;
        };
        let Ok(hdr): Result<&[u8; 46], _> = hdr_slice.try_into() else {
            break;
        };
        if hdr.starts_with(b"PK\x01\x02") {
            let name_len = usize::from(u16::from_le_bytes([hdr[28], hdr[29]]));
            if let Some(name) = hdr_end.checked_add(name_len).and_then(|end| cd_slice.get(hdr_end..end)) {
                if is_protected_zip_entry(name, remaining_prefix_budget) {
                    return true;
                }
            }
        }
        let Some(search_start) = cd_off.checked_add(4) else {
            break;
        };
        let Some(next_off) = find_next_sig(cd_slice, search_start, b"PK\x01\x02") else {
            break;
        };
        if next_off <= cd_off || next_off >= cd_slice.len() {
            break;
        }
        cd_off = next_off;
    }
    false
}

fn eocd_cd_range(prefix: &[u8], tail_start: usize, pos: usize) -> Option<(usize, usize)> {
    let eocd_abs = tail_start.checked_add(pos)?;
    let rec_end = eocd_abs.checked_add(22)?;
    let rec: &[u8; 22] = prefix.get(eocd_abs..rec_end)?.try_into().ok()?;
    if !rec.starts_with(b"PK\x05\x06") {
        return None;
    }
    let comment_len = usize::from(u16::from_le_bytes([rec[20], rec[21]]));
    if comment_len != prefix.len().checked_sub(rec_end)? {
        return None;
    }
    let cd_size_32 = u32::from_le_bytes([rec[12], rec[13], rec[14], rec[15]]);
    let cd_off_32 = u32::from_le_bytes([rec[16], rec[17], rec[18], rec[19]]);

    let (cd_offset, cd_size) = if cd_off_32 == u32::MAX || cd_size_32 == u32::MAX {
        let loc_start = eocd_abs.checked_sub(20)?;
        let loc: &[u8; 20] = prefix.get(loc_start..eocd_abs)?.try_into().ok()?;
        if !loc.starts_with(b"PK\x06\x07") {
            return None;
        }
        let z64_eocd_off =
            usize::try_from(u64::from_le_bytes([loc[8], loc[9], loc[10], loc[11], loc[12], loc[13], loc[14], loc[15]]))
                .ok()?;
        let z64_end = z64_eocd_off.checked_add(56)?;
        if z64_end > loc_start {
            return None;
        }
        let z64: &[u8; 56] = prefix.get(z64_eocd_off..z64_end)?.try_into().ok()?;
        if !z64.starts_with(b"PK\x06\x06") {
            return None;
        }
        let cd_size = usize::try_from(u64::from_le_bytes([
            z64[40], z64[41], z64[42], z64[43], z64[44], z64[45], z64[46], z64[47],
        ]))
        .ok()?;
        let cd_offset = usize::try_from(u64::from_le_bytes([
            z64[48], z64[49], z64[50], z64[51], z64[52], z64[53], z64[54], z64[55],
        ]))
        .ok()?;
        if cd_offset > z64_eocd_off || cd_offset.checked_add(cd_size)? > z64_eocd_off {
            return None;
        }
        (cd_offset, cd_size)
    } else {
        let cd_offset = usize::try_from(cd_off_32).ok()?;
        let cd_size = usize::try_from(cd_size_32).ok()?;
        if cd_offset > eocd_abs || cd_offset.checked_add(cd_size)? > eocd_abs {
            return None;
        }
        (cd_offset, cd_size)
    };

    if cd_size > 0 && prefix.get(cd_offset..cd_offset.saturating_add(4)) != Some(b"PK\x01\x02") {
        return None;
    }
    Some((cd_offset, cd_offset.saturating_add(cd_size).min(prefix.len())))
}

/// Returns `true` if a ZIP buffer contains a protected open/first-party entry in its bounded
/// prefix local file headers (`PK\x03\x04`), bounded tail central-directory headers (`PK\x01\x02`),
/// or EOCD/ZIP64-EOCD-referenced central directory (`PK\x05\x06` / `PK\x06\x07` / `PK\x06\x06`,
/// defeating 65,535-byte archive comments and multi-EOCD sandwiches), in strictly monotonic
/// `O(min(len, DETECT_PREFIX_LEN))` time with zero heap allocations.
fn zip_contains_protected_entry(prefix: &[u8]) -> bool {
    let scan_limit = prefix.len().min(DETECT_PREFIX_LEN);
    let scan = prefix.get(..scan_limit).unwrap_or_default();
    if !scan.starts_with(b"PK\x03\x04") {
        return false;
    }

    let mut remaining_prefix_budget = DETECT_PREFIX_LEN;

    // 1. Monotonic PK\x03\x04 local-file-header scan over leading 64 KiB.
    let mut off = 0usize;
    for _ in 0..MAX_PREFIX_LOCAL_HEADERS {
        let Some(hdr_end) = off.checked_add(30) else {
            break;
        };
        let Some(hdr_slice) = scan.get(off..hdr_end) else {
            break;
        };
        let Ok(hdr): Result<&[u8; 30], _> = hdr_slice.try_into() else {
            break;
        };
        if hdr.starts_with(b"PK\x03\x04") {
            let name_len = usize::from(u16::from_le_bytes([hdr[26], hdr[27]]));
            if let Some(name) = hdr_end.checked_add(name_len).and_then(|end| scan.get(hdr_end..end)) {
                if is_protected_zip_entry(name, &mut remaining_prefix_budget) {
                    return true;
                }
            }
        }
        let Some(search_start) = off.checked_add(4) else {
            break;
        };
        let Some(next_off) = find_next_sig(scan, search_start, b"PK\x03\x04") else {
            break;
        };
        if next_off <= off || next_off >= scan.len() {
            break;
        }
        off = next_off;
    }

    // 2. Monotonic PK\x01\x02 central-directory scan over trailing 64 KiB (uncompressed filenames).
    let tail_start = prefix.len().saturating_sub(DETECT_PREFIX_LEN);
    let tail = prefix.get(tail_start..).unwrap_or_default();
    if scan_cd_slice(tail, &mut remaining_prefix_budget) {
        return true;
    }

    // 3. Locate valid classic or ZIP64 EOCDs (`PK\x05\x06`) in the trailing `22 + 65_535 = 65_557`
    //    bytes where `comment_len` matches remaining tail bytes and `cd_offset` points to a real
    //    Central Directory (`PK\x01\x02`). Deduplicate up to 2 distinct valid CD ranges and fail
    //    closed (`true`) if a 3rd distinct valid EOCD is observed (ambiguous sandwich/polyglot).
    const MAX_EOCD_WINDOW: usize = 22 + 65_535;
    const MAX_EOCD_SIGS: usize = MAX_EOCD_WINDOW / 4 + 1;
    let eocd_base = prefix.len().saturating_sub(MAX_EOCD_WINDOW);
    let eocd_tail = prefix.get(eocd_base..).unwrap_or_default();
    let mut distinct_cds: [Option<(usize, usize)>; 2] = [None, None];
    let mut eocd_off = 0usize;
    for _ in 0..MAX_EOCD_SIGS {
        let Some(found) = find_next_sig(eocd_tail, eocd_off, b"PK\x05\x06") else {
            break;
        };
        if let Some(range) = eocd_cd_range(prefix, eocd_base, found) {
            if distinct_cds[0] != Some(range) && distinct_cds[1] != Some(range) {
                if distinct_cds[0].is_none() {
                    distinct_cds[0] = Some(range);
                } else if distinct_cds[1].is_none() {
                    distinct_cds[1] = Some(range);
                } else {
                    return true;
                }
            }
        }
        let Some(next_start) = found.checked_add(4) else {
            break;
        };
        if next_start >= eocd_tail.len() {
            break;
        }
        eocd_off = next_start;
    }
    for (cd_start, cd_end) in distinct_cds.into_iter().flatten() {
        let head_end = cd_end.min(cd_start.saturating_add(DETECT_PREFIX_LEN));
        if let Some(cd_slice) = prefix.get(cd_start..head_end) {
            if scan_cd_slice(cd_slice, &mut remaining_prefix_budget) {
                return true;
            }
        }
        if cd_end > head_end {
            let tail_lo = cd_end.saturating_sub(DETECT_PREFIX_LEN).max(cd_start);
            if let Some(cd_slice) = prefix.get(tail_lo..cd_end) {
                if scan_cd_slice(cd_slice, &mut remaining_prefix_budget) {
                    return true;
                }
            }
        }
    }
    false
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn has_open_or_sibling_magic(scan: &[u8]) -> bool {
    let head = scan.get(..scan.len().min(4096)).unwrap_or(scan);

    // First-party dimensional magics (even if misnamed to a vendor extension).
    if crate::dxf::looks_like_dxf(head)
        || crate::dmo::looks_like_dmo(head)
        || Lines::new(head)
            .find(|l| !l.bytes.trim_ascii().is_empty())
            .is_some_and(|l| crate::vda_fs::header_line_count(l.bytes).is_some())
        || crate::pcdmis::looks_like_generic_export(head)
    {
        return true;
    }

    // Open / sibling binary and exact offset-0 magics.
    let no_bom = scan.strip_prefix(b"\xef\xbb\xbf").unwrap_or(scan);
    let trimmed = no_bom.trim_ascii_start();
    const PREFIX_MAGICS: &[&[u8]] = &[
        b"ISO-10303-21;",
        b"ASTM-E57",
        b"LASF",
        b"ply\n",
        b"ply\r\n",
        b"OFF\n",
        b"OFF\r\n",
        b"glTF",
        b"%PDF-",
        b"\x89PNG\r\n\x1a\n",
        b"II\x2A\x00",
        b"MM\x00\x2A",
        b"\x89HDF\r\n\x1A\n",
        b"NRRD000",
        b"DBRep_DrawableShape",
        b"3D Geometry File        ",
        b"**ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
        b"aISO-1.0",
        b"aBCR-1.0",
        b"aB46-1.0",
        b"bISO-1.0",
        b"bBCR-1.0",
        b"GWYP",
        b"\x88\x1B\x03\x6F",
        b"\x88\x1B\x03\x70",
        b"\x88\x1B\x03\x71",
        b"ISO 5436",
        b"\\*File list",
        b"DIGITAL SURF",
        b"DSCOMPRESSED",
        b"AliconaImaging",
        b"VK4_",
        b"VK6_",
        b"VK7_",
        b"V5_CFV2",
        b"#UGC:2",
        b"ACIS BinaryFile",
        b"ASM BinaryFile",
        b"PARASOLID_BIN",
    ];
    if PREFIX_MAGICS.iter().any(|&m| scan.starts_with(m) || no_bom.starts_with(m)) {
        return true;
    }
    // Text magics allowing optional UTF-8 BOM + leading ASCII whitespace.
    const TRIMMED_TEXT_MAGICS: &[&[u8]] = &[
        b"Zygo ASCII Data File",
        b"Zygo XYZ Data File",
        b"Wyko ASCII Data File",
        b"solid ",
        b"SOLID ",
        b"solid\n",
        b"solid\r\n",
        b"SOLID\n",
        b"SOLID\r\n",
        b"K0100 ",
        b"OFF\n",
        b"OFF\r\n",
        b"ply\n",
        b"ply\r\n",
    ];
    if TRIMMED_TEXT_MAGICS.iter().any(|&m| trimmed.starts_with(m)) {
        return true;
    }
    // DICONDE DICOM magic at offset 128.
    if scan.get(128..132) == Some(b"DICM") {
        return true;
    }
    // Windowed first-party sibling workspace magics (`fid-io-cad-ext`, `fid-io-surface`, `fid-io-ct`, `fid-qif`).
    let w64 = no_bom.get(..no_bom.len().min(64)).unwrap_or(no_bom);
    if contains_bytes(w64, b" JT ") {
        return true;
    }
    let w128_raw = scan.get(..scan.len().min(128)).unwrap_or(scan);
    let w128 = no_bom.get(..no_bom.len().min(128)).unwrap_or(no_bom);
    if contains_bytes(w128, b"bcrstm")
        || contains_bytes(w128, b"bcrf")
        || contains_bytes(w128_raw, b"b\0c\0r\0s\0t\0m\0")
        || contains_bytes(w128_raw, b"b\0c\0r\0f\0")
    {
        return true;
    }
    let w256 = no_bom.get(..no_bom.len().min(256)).unwrap_or(no_bom);
    if contains_bytes(w256, b"ObjectType = Image")
        || contains_bytes(w256, b"ObjectType=Image")
        || contains_bytes(w256, b"[XTekCT]")
        || contains_bytes(w256, b"{volume1}")
        || contains_bytes(w256, b"[volume1]")
        || contains_bytes(w256, b"ACIS")
    {
        return true;
    }
    let w512 = no_bom.get(..no_bom.len().min(512)).unwrap_or(no_bom);
    if contains_bytes(w512, b"Volume_SizeX") {
        return true;
    }
    // QIF XML within leading 1024 bytes.
    let qif_window = no_bom.get(..no_bom.len().min(1024)).unwrap_or(no_bom);
    contains_bytes(qif_window, b"<QIFDocument") || contains_bytes(qif_window, b":QIFDocument")
}

/// Safely sniffs closed/NDA or undocumented dimensional vendor containers from `prefix` and
/// optional `filename` in strictly `O(min(len, DETECT_PREFIX_LEN))` panic-free time.
///
/// Returns `None` for:
/// - All 8 first-party decoded dimensional formats and all open/sibling workspace magics (even
///   when misnamed to a vendor extension);
/// - Any protected ZIP archive (`.x3p`, `.3mf`, `.xlsx`, `.docx`, `.fidpkg`), even when misnamed;
/// - Any OLE2 container without an `.fls` extension (protecting Office & `cad-ole2-vendor`);
/// - Ambiguous/protected extensions (`.asc`, `.xml`, dotfiles, directories).
pub fn sniff_vendor_dim_container(prefix: &[u8], filename: Option<&str>) -> Option<VendorDimSniff> {
    let scan = prefix.get(..prefix.len().min(DETECT_PREFIX_LEN)).unwrap_or_default();

    // 1. Reject ALL first-party dimensional and open/sibling workspace magics first.
    if has_open_or_sibling_magic(scan) {
        return None;
    }

    // 2. Reject protected open/first-party ZIP containers (even if misnamed).
    if scan.starts_with(b"PK\x03\x04") && zip_contains_protected_entry(prefix) {
        return None;
    }

    // 3. Extract extension using exact `fid-io-reg` `extension_of` semantics.
    let ext = filename.and_then(extension_of)?;

    // 4. OLE2 CFBF container guard: ONLY `.fls` maps to FARO `.fls`; all other OLE2 return None.
    if scan.starts_with(OLE2_MAGIC) {
        return if ext == "fls" { plugin_spec_for_format(DimFormat::FaroFlsBinary) } else { None };
    }

    // 5. Explicitly reject first-party and ambiguous/protected extensions.
    if matches!(ext.as_str(), "pts" | "ptx" | "dxf" | "vda" | "dmo" | "txt" | "xyz" | "asc" | "xml") {
        return None;
    }

    // 6. Route remaining vendor-only extensions.
    let fmt = match ext.as_str() {
        "fls" => DimFormat::FaroFlsBinary,
        "g3d" => DimFormat::ZeissGomAtos,
        "stats" => DimFormat::PcDmisStats,
        "sa" => DimFormat::SpatialAnalyzer,
        "pif" => DimFormat::PolyWorksPif,
        "geo" | "mea" => DimFormat::MitutoyoGeo,
        "nfl" | "npts" => DimFormat::CamioNfl,
        "x4" => DimFormat::MetrologX4,
        "rtn" => DimFormat::OgpRtn,
        _ => return None,
    };
    plugin_spec_for_format(fmt)
}
