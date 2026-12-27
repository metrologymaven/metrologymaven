//! Non-poisoning `fid-io-plugin` ABI `1.0` (`HOST_CONTRACT_VERSION`) hooks for closed/NDA and
//! undocumented vendor surface formats (`D-068` Rule 3, `D-071` Rule 3).
//!
//! # Container-Poisoning Safeguard
//! `fid_io_plugin::abi::adapter::register_descriptor` registers every `PluginFormatSpec::signatures`
//! entry into `fid-io-reg::Registry` at priority `50`. Therefore generic container headers — ZIP
//! (`PK\x03\x04`), HDF5 (`\x89HDF\r\n\x1A\n`), and TIFF (`II\x2A\x00`/`MM\x00\x2A`) — MUST NEVER
//! appear in [`VendorSurfaceSniff::descriptor_signatures`]. Only unambiguous vendor magics
//! (`DIGITAL SURF`, `DSCOMPRESSED`, `AliconaImaging`, `VK4_`, `VK6_`, `VK7_`) are emitted as
//! descriptor signatures; ZIP/HDF5/extension-only vendor formats use empty `descriptor_signatures`
//! (`&[]`) and are routed safely via [`sniff_vendor_surface_container`].

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_io_plugin::abi::adapter::register_descriptor;
use fid_io_plugin::abi::{
    negotiate_version, AbiError, ByteSignature, ContractVersion, PluginDescriptor, PluginFormatSpec, RequestedCaps,
    HOST_CONTRACT_VERSION,
};
use fid_io_reg::{
    Budget, Direction, FormatDescriptor, FormatId, LimitRequest, Origin, Phase, Principal, ReaderId, Registry,
    VersionToken,
};

use crate::detect::{detect_surface_format, SurfaceFormat};
use crate::zip::Archive;

/// ZIP archive entry paths identifying open/first-party ZIP formats that MUST NEVER be claimed
/// by any proprietary vendor surface plugin (even if misnamed `.plux` or `.vk6`/`.vk7`).
const PROTECTED_ZIP_ENTRIES: &[&[u8]] = &[
    b"main.xml",            // ISO 25178-72 .x3p
    b"md5checksum.hex",     // ISO 25178-72 .x3p
    b"[Content_Types].xml", // OPC (.3mf, .xlsx, .docx)
    b"_rels/.rels",         // OPC (.3mf, .xlsx, .docx)
    b"_rels\\.rels",        // OPC (.3mf, .xlsx, .docx) with Windows separator
    b"manifest.json",       // Metrology Maven .fidpkg
];

/// Maximum candidate `PK\x03\x04` local-file-header inspections inside a bounded
/// `DETECT_PREFIX_LEN` prefix (`65_536 / 4 = 16_384` because `b"PK\x03\x04"` has four distinct
/// bytes and cannot self-overlap, so every occurrence inside the 64 KiB prefix is visited at most
/// once in strictly monotonic `O(N)` time).
const MAX_PREFIX_LOCAL_HEADERS: usize = fid_io_reg::DETECT_PREFIX_LEN / 4;

/// Identified closed/NDA or undocumented vendor surface format requiring sandboxed plugin dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorSurfaceSniff {
    /// Underlying recognized [`SurfaceFormat`].
    pub format: SurfaceFormat,
    /// Valid `fid-io-reg` [`FormatId`] wire identifier (`[a-z0-9.-]+`, zero underscores).
    pub format_id: &'static str,
    /// Human-readable vendor / format family label.
    pub vendor: &'static str,
    /// Valid `fid-io-reg` [`ReaderId`] for the sandboxed plugin (`[a-z0-9.-]+`).
    pub plugin_id: &'static str,
    /// Unambiguous non-container byte signatures SAFE for `PluginFormatSpec::signatures`.
    /// Always empty (`&[]`) for ZIP/HDF5/TIFF and extension-only containers.
    pub descriptor_signatures: &'static [(u32, &'static [u8])],
    /// Lowercase ASCII alphanumeric file extensions (without leading dot).
    pub extensions: &'static [&'static str],
    /// Required `fid-io-plugin` ABI contract version (`HOST_CONTRACT_VERSION`, `1.0`).
    pub required_contract: ContractVersion,
}

impl VendorSurfaceSniff {
    /// Builds and validates an ABI `1.0` [`PluginDescriptor`] (`Phase::new(3)`, bounded caps,
    /// zero container-poisoning signatures) and negotiates compatibility with [`HOST_CONTRACT_VERSION`].
    pub fn build_plugin_descriptor(
        &self,
        plugin_version: &str,
        max_memory_bytes: u64,
        max_wall_ms: u64,
    ) -> Result<PluginDescriptor, AbiError> {
        let phase = Phase::new(3).ok_or_else(|| AbiError::DescriptorInvalid {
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
        desc.validate()?;
        negotiate_version(HOST_CONTRACT_VERSION, desc.contract)?;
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

/// Returns the ABI `1.0` plugin specification for a closed/NDA or undocumented vendor
/// [`SurfaceFormat`], or `None` for all 12 first-party decoded formats.
pub fn plugin_spec_for_format(format: SurfaceFormat) -> Option<VendorSurfaceSniff> {
    match format {
        SurfaceFormat::DigitalSurfSur => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.sur",
            vendor: "Digital Surf MountainsMap (.sur / .pro)",
            plugin_id: "fid.plugin.digitalsurf.sur",
            descriptor_signatures: &[(0, b"DIGITAL SURF"), (0, b"DSCOMPRESSED")],
            extensions: &["pro", "sur"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::AliconaAl3d => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.alicona.al3d",
            vendor: "Bruker Alicona InfiniteFocus (.al3d)",
            plugin_id: "fid.plugin.alicona.al3d",
            descriptor_signatures: &[(0, b"AliconaImaging")],
            extensions: &["al3d"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::KeyenceVk => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.keyence.vk",
            vendor: "Keyence VK Laser Scanning Microscope (.vk3/.vk4/.vk6/.vk7)",
            plugin_id: "fid.plugin.keyence.vk",
            // STRICT: ONLY non-container VK4_/VK6_/VK7_ magics; NEVER raw PK\x03\x04!
            descriptor_signatures: &[(0, b"VK4_"), (0, b"VK6_"), (0, b"VK7_")],
            extensions: &["vk3", "vk4", "vk6", "vk7"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::SensofarPlu => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.sensofar.plu",
            vendor: "Sensofar (.plu / .plux)",
            plugin_id: "fid.plugin.sensofar.plu",
            descriptor_signatures: &[],
            extensions: &["plu", "plux"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::ZygoDatx => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.zygo.datx",
            vendor: "Zygo Mx HDF5 (.datx)",
            plugin_id: "fid.plugin.zygo.datx",
            descriptor_signatures: &[],
            extensions: &["datx"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::WykoOpd => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.wyko.opd",
            vendor: "Bruker / Veeco Wyko Vision Binary (.opd)",
            plugin_id: "fid.plugin.wyko.opd",
            descriptor_signatures: &[],
            extensions: &["opd"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::TaylorHobsonPrf => Some(VendorSurfaceSniff {
            format,
            // FormatId / ReaderId strictly forbid underscores; use hyphenated wire ID.
            format_id: "surface.taylor-hobson.prf",
            vendor: "Taylor Hobson Stylus Profile (.prf)",
            plugin_id: "fid.plugin.taylor-hobson.prf",
            descriptor_signatures: &[],
            extensions: &["prf"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::S3d => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.s3d",
            vendor: "Surface 3D (.s3d)",
            plugin_id: "fid.plugin.surface.s3d",
            descriptor_signatures: &[],
            extensions: &["s3d"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::OlympusOls => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.olympus.ols",
            vendor: "Olympus / Evident LEXT (.ols / .lext)",
            plugin_id: "fid.plugin.olympus.ols",
            descriptor_signatures: &[],
            extensions: &["lext", "ols"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::ParkPsiaTiff => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.park.psia.tiff",
            vendor: "Park Systems PSIA AFM (.tiff)",
            plugin_id: "fid.plugin.park.psia.tiff",
            // STRICT: NEVER emit bare TIFF magic (II*\0 / MM\0*) into PluginDescriptor::signatures!
            descriptor_signatures: &[],
            extensions: &["tif", "tiff"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        SurfaceFormat::OpticalVendorOther => Some(VendorSurfaceSniff {
            format,
            format_id: "surface.optical.other",
            vendor: "Nanofocus (.nms) Closed Optical Vendor Container",
            plugin_id: "fid.plugin.surface.optical",
            descriptor_signatures: &[],
            extensions: &["nms"],
            required_contract: HOST_CONTRACT_VERSION,
        }),
        // All 12 first-party decoded formats return None.
        SurfaceFormat::SdfAscii
        | SurfaceFormat::SdfBinary
        | SurfaceFormat::X3p
        | SurfaceFormat::Bcr
        | SurfaceFormat::Bcrf
        | SurfaceFormat::GwyddionGwy
        | SurfaceFormat::ZygoDat
        | SurfaceFormat::ZygoAscii
        | SurfaceFormat::ZygoXyz
        | SurfaceFormat::Smd
        | SurfaceFormat::WykoAscii
        | SurfaceFormat::NanoScope => None,
    }
}

fn extension_lower(filename: &str) -> Option<String> {
    let last = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let (stem, ext) = last.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() || ext.len() > 16 {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn is_protected_zip_entry(mut name: &[u8]) -> bool {
    // Strip bounded redundant leading path prefixes (`./`, `/`, `.\`, `\`) in O(1) time.
    for _ in 0..16 {
        if let Some(rest) = name.strip_prefix(b"./").or_else(|| name.strip_prefix(b".\\")) {
            name = rest;
        } else if let Some(rest) = name.strip_prefix(b"/").or_else(|| name.strip_prefix(b"\\")) {
            name = rest;
        } else {
            break;
        }
    }
    // All `PROTECTED_ZIP_ENTRIES` have byte length in `8..=19`.
    if !(8..=19).contains(&name.len()) {
        return false;
    }
    PROTECTED_ZIP_ENTRIES.iter().any(|&p| p.eq_ignore_ascii_case(name))
}

fn find_next_local_header(scan: &[u8], from: usize) -> Option<usize> {
    let tail = scan.get(from..)?;
    let rel = tail.windows(4).position(|w| w == b"PK\x03\x04")?;
    from.checked_add(rel)
}

/// Returns `true` if `prefix` (starting with `PK\x03\x04`) visibly belongs to an open/first-party
/// ZIP format (`.x3p`, `.3mf`, `.xlsx`, `.docx`, `.fidpkg`) by monotonically scanning all
/// candidate `PK\x03\x04` local file headers inside `prefix[..min(len, DETECT_PREFIX_LEN)]`
/// (panic-free, `O(N)`, immune to streaming data descriptors `flags & 0x0008`, ZIP64 sentinels
/// `comp_size == u32::MAX`, local/CD size mismatches, and false `PK\x03\x04` bytes inside entry
/// payloads) and, when complete, scanning the ZIP central directory.
fn zip_contains_protected_entry(prefix: &[u8]) -> bool {
    // 1. Panic-free monotonic PK\x03\x04 local-file-header scan inside the bounded prefix.
    let scan_limit = prefix.len().min(fid_io_reg::DETECT_PREFIX_LEN);
    let scan = prefix.get(..scan_limit).unwrap_or_default();
    if !scan.starts_with(b"PK\x03\x04") {
        return false;
    }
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
                if is_protected_zip_entry(name) {
                    return true;
                }
            }
        }

        // Advance strictly monotonically from `off + 4` (`b"PK\x03\x04"` has four distinct bytes,
        // so consecutive matches cannot overlap and every byte of `scan` is scanned at most once).
        let Some(search_start) = off.checked_add(4) else {
            break;
        };
        let Some(next_off) = find_next_local_header(scan, search_start) else {
            break;
        };
        if next_off <= off || next_off >= scan.len() {
            break;
        }
        off = next_off;
    }

    // 2. Full central-directory scan when `prefix` contains a complete ZIP32 archive.
    if let Ok(mut budget) = Budget::new(Principal::Agent, &LimitRequest::default()) {
        if let Ok(archive) = Archive::open(prefix, &mut budget) {
            if archive.files().any(is_protected_zip_entry) {
                return true;
            }
        }
    }
    false
}

/// Safely sniffs closed/NDA or undocumented vendor surface containers from `prefix` and optional
/// `filename`, returning `None` for:
/// - All 12 decoded first-party surface formats (including `.x3p`);
/// - Plain non-PSIA TIFF containers (`II\x2A\x00` / `MM\x00\x2A`) and cyclic TIFF containers;
/// - Generic HDF5 files without `.datx`;
/// - Generic ZIP files OR any ZIP containing `main.xml`, `md5checksum.hex`, `[Content_Types].xml`,
///   `_rels/.rels`, or `manifest.json` — even if misnamed `.plux`, `.vk6`, or `.vk7`.
pub fn sniff_vendor_surface_container(prefix: &[u8], filename: Option<&str>) -> Option<VendorSurfaceSniff> {
    // 1. Unambiguous non-container vendor magics (filename optional).
    if prefix.starts_with(b"DIGITAL SURF") || prefix.starts_with(b"DSCOMPRESSED") {
        return plugin_spec_for_format(SurfaceFormat::DigitalSurfSur);
    }
    if prefix.starts_with(b"AliconaImaging") {
        return plugin_spec_for_format(SurfaceFormat::AliconaAl3d);
    }
    if prefix.starts_with(b"VK4_") || prefix.starts_with(b"VK6_") || prefix.starts_with(b"VK7_") {
        return plugin_spec_for_format(SurfaceFormat::KeyenceVk);
    }

    // 2. Never claim any decoded first-party format.
    if let Some(det) = detect_surface_format(prefix, filename) {
        plugin_spec_for_format(det.format)?;
    }

    let ext = filename.and_then(extension_lower);

    // 3. ZIP container guard: reject all open/first-party ZIPs (even if renamed) and require vendor ext.
    if prefix.starts_with(b"PK\x03\x04") {
        if zip_contains_protected_entry(prefix) {
            return None;
        }
        return match ext.as_deref() {
            Some("plux") => plugin_spec_for_format(SurfaceFormat::SensofarPlu),
            Some("vk6" | "vk7") => plugin_spec_for_format(SurfaceFormat::KeyenceVk),
            _ => None,
        };
    }

    // 4. HDF5 container guard: require explicit `.datx` extension.
    if prefix.starts_with(b"\x89HDF\r\n\x1A\n") {
        return match ext.as_deref() {
            Some("datx") => plugin_spec_for_format(SurfaceFormat::ZygoDatx),
            _ => None,
        };
    }

    // 5. TIFF container guard: plain non-PSIA TIFFs and cyclic TIFFs MUST never be claimed!
    if prefix.starts_with(b"II\x2A\x00") || prefix.starts_with(b"MM\x00\x2A") {
        if crate::psia::detect_tiff_cycle_pos(prefix).is_none()
            && crate::psia::sniff(prefix) == Some(SurfaceFormat::ParkPsiaTiff)
        {
            return plugin_spec_for_format(SurfaceFormat::ParkPsiaTiff);
        }
        return None;
    }

    // 6. Remaining extension-only closed/undocumented vendor formats.
    let fmt = match ext.as_deref()? {
        "nms" => SurfaceFormat::OpticalVendorOther,
        "opd" => SurfaceFormat::WykoOpd,
        "prf" => SurfaceFormat::TaylorHobsonPrf,
        "s3d" => SurfaceFormat::S3d,
        "ols" | "lext" => SurfaceFormat::OlympusOls,
        "plu" => SurfaceFormat::SensofarPlu,
        "sur" | "pro" => SurfaceFormat::DigitalSurfSur,
        "al3d" => SurfaceFormat::AliconaAl3d,
        "vk3" | "vk4" => SurfaceFormat::KeyenceVk,
        _ => return None,
    };
    plugin_spec_for_format(fmt)
}
