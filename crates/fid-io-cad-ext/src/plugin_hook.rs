#![forbid(unsafe_code)]

//! Clean-room NDA-encrypted / closed binary proprietary CAD container sniffer and
//! `fid-io-plugin` sandbox dispatch contract (`IO.REG.PLUGIN.ABI`).
//!
//! Metrology Maven never links proprietary vendor DLLs or reverse-engineers NDA-encrypted CAD
//! payloads in-process. Instead, [`sniff_vendor_cad_container`] identifies closed proprietary
//! containers strictly by leading magic bytes and produces a validated
//! [`fid_io_plugin::abi::PluginDescriptor`] contract so an isolated external sandboxed plugin
//! can decode the stream with zero filesystem, network, clock, or document capabilities.

use crate::error::CadExtError;
use fid_canon::CValue;
use fid_io_plugin::abi::{
    ByteSignature, ContractVersion, PluginDescriptor, PluginFormatSpec, RequestedCaps, HOST_CONTRACT_VERSION,
};
use fid_io_reg::{Direction, FormatId, Phase, ReaderId, VersionToken};
use std::collections::BTreeMap;

/// Identified closed/binary proprietary vendor CAD container requiring sandboxed plugin dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorContainerSniff {
    /// Registered plugin format ID (e.g. `"cad-catia-v5"`, `"cad-creo"`, `"cad-ole2-cad"`).
    pub format_id: &'static str,
    /// Human-readable vendor / container family label.
    pub vendor: &'static str,
    /// Canonical sandboxed plugin ID expected to handle this format.
    pub plugin_id: &'static str,
    /// Matching magic signature bytes and offset.
    pub magic_offset: u32,
    pub magic_bytes: &'static [u8],
    /// Lowercase alphanumeric extensions associated with this container.
    pub extensions: &'static [&'static str],
    /// Minimum host plugin ABI contract required (`IO.REG.PLUGIN.ABI`).
    pub required_contract: ContractVersion,
}

impl VendorContainerSniff {
    /// Builds a validated [`PluginDescriptor`] matching `IO.REG.PLUGIN.ABI` (bounded memory and
    /// wall-clock caps, zero host capabilities) ready to verify or register a sandboxed plugin.
    pub fn build_plugin_descriptor(
        &self,
        plugin_version: &str,
        max_memory_bytes: u64,
        max_wall_ms: u64,
    ) -> Result<PluginDescriptor, CadExtError> {
        let phase =
            Phase::new(2).ok_or(CadExtError::InvalidHeader { format: self.format_id, detail: "invalid phase" })?;
        let spec = PluginFormatSpec {
            format_id: FormatId::new(self.format_id)
                .map_err(|_| CadExtError::InvalidHeader { format: self.format_id, detail: "invalid format_id" })?,
            direction: Direction::Import,
            version_min: "*".to_string(),
            version_max: "*".to_string(),
            signatures: vec![ByteSignature { offset: self.magic_offset, bytes: self.magic_bytes.to_vec() }],
            extensions: self.extensions.iter().map(|s| (*s).to_string()).collect(),
            options_schema: CValue::Obj(BTreeMap::new()),
            phase,
        };
        let desc = PluginDescriptor {
            plugin_id: ReaderId::new(self.plugin_id)
                .map_err(|_| CadExtError::InvalidHeader { format: self.format_id, detail: "invalid plugin_id" })?,
            version: VersionToken::new(plugin_version)
                .map_err(|_| CadExtError::InvalidHeader { format: self.format_id, detail: "invalid plugin_version" })?,
            contract: self.required_contract,
            formats: vec![spec],
            requested_caps: RequestedCaps { max_memory_bytes, max_wall_ms },
        };
        desc.validate()?;
        Ok(desc)
    }
}

/// Identifies closed binary or NDA-encrypted proprietary CAD containers strictly from their
/// leading magic bytes (`prefix`), returning `None` for open/text or unrecognized bytes.
pub fn sniff_vendor_cad_container(prefix: &[u8]) -> Option<VendorContainerSniff> {
    if prefix.starts_with(b"V5_CFV2") {
        return Some(VendorContainerSniff {
            format_id: "cad-catia-v5",
            vendor: "Dassault Systemes CATIA V5",
            plugin_id: "fid.plugin.catia.v5",
            magic_offset: 0,
            magic_bytes: b"V5_CFV2",
            extensions: &["catpart", "catproduct"],
            required_contract: HOST_CONTRACT_VERSION,
        });
    }
    if prefix.starts_with(b"#UGC:2") {
        return Some(VendorContainerSniff {
            format_id: "cad-creo-proe",
            vendor: "PTC Creo / ProENGINEER",
            plugin_id: "fid.plugin.ptc.creo",
            magic_offset: 0,
            magic_bytes: b"#UGC:2",
            extensions: &["asm", "prt"],
            required_contract: HOST_CONTRACT_VERSION,
        });
    }
    if prefix.starts_with(b"ACIS BinaryFile") || prefix.starts_with(b"ASM BinaryFile") {
        let magic: &'static [u8] =
            if prefix.starts_with(b"ASM BinaryFile") { b"ASM BinaryFile" } else { b"ACIS BinaryFile" };
        return Some(VendorContainerSniff {
            format_id: "cad-acis-sab",
            vendor: "Spatial ACIS / Autodesk ASM Binary (.sab)",
            plugin_id: "fid.plugin.acis.sab",
            magic_offset: 0,
            magic_bytes: magic,
            extensions: &["sab"],
            required_contract: HOST_CONTRACT_VERSION,
        });
    }
    if prefix.starts_with(b"PARASOLID_BIN") {
        return Some(VendorContainerSniff {
            format_id: "cad-parasolid-xb",
            vendor: "Siemens Parasolid Binary (.x_b)",
            plugin_id: "fid.plugin.parasolid.xb",
            magic_offset: 0,
            magic_bytes: b"PARASOLID_BIN",
            extensions: &["xb", "xmtbin"],
            required_contract: HOST_CONTRACT_VERSION,
        });
    }
    // Microsoft OLE2 Compound File Binary Format (CFBF) used by SOLIDWORKS, Inventor, Solid Edge, NX.
    if prefix.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        return Some(VendorContainerSniff {
            format_id: "cad-ole2-vendor",
            vendor: "OLE2 Compound CAD (SOLIDWORKS / Inventor / Solid Edge / NX)",
            plugin_id: "fid.plugin.cad.ole2",
            magic_offset: 0,
            magic_bytes: b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1",
            extensions: &["iam", "ipt", "par", "prt", "sldasm", "sldprt"],
            required_contract: HOST_CONTRACT_VERSION,
        });
    }
    None
}
