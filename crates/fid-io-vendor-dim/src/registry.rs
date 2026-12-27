//! `fid-io-reg` descriptor registration for first-party dimensional formats (`D-068`, `D-071`).
//!
//! Registers ONLY the 8 first-party decoded import formats (`Phase::new(2)`, `Origin::FirstParty`,
//! `Direction::Import`). Closed/NDA and undocumented vendor formats (FARO `.fls` and the 8
//! unimplemented vendor stubs) are intentionally omitted here so sandboxed plugins can register
//! them under `Origin::Plugin` via [`crate::plugin_hook`] without `FormatDuplicate` collisions.
//!
//! Container- and priority-poisoning safeguards:
//! - Text-without-magic formats (`dim.leica.pts`, `dim.leica.ptx`, `dim.zeiss.calypso-table`,
//!   `dim.hexagon.pcdmis-generic`, `dim.ascii.xyz`) register with `signatures: vec![]` so they
//!   never hijack generic text, `"MAX:"`, or Zygo/Wyko surface headers.
//! - `.asc` and `.xml` are NEVER claimed by any dimensional descriptor.
//! - Strict non-tying priority hierarchy: DXF binary offset-0 (`95`) > DXF/DMIS offset-0 (`94`,
//!   mutually exclusive prefixes) > DXF `Contains` (`93`) > DMIS `Contains` (`92`) > VDA-FS
//!   `Contains` (`91`) > `cad-jt`/`ct-metaimage` (`90`) > `cad-acis-sat` (`85`) > plugin (`50`) >
//!   `fid-mig` `dmis-output` (`10`).
//! - Per `D-068` rule 6, `.dmo` and `.ptx` project-import ownership remains with `IO.DMIS.OUT`
//!   and `IO.CLOUD.PTX` once those nodes land.

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_io_reg::detect::MAX_DESCRIPTORS;
use fid_io_reg::{
    DetectError, Direction, FormatDescriptor, FormatId, Matcher, Origin, Phase, Registry, Signature, VersionRange,
};

use crate::DimFormat;

fn make_id(format: DimFormat) -> Result<FormatId, DetectError> {
    FormatId::new(format.registry_id()).map_err(|_| DetectError::Invalid { field: "format_id", reason: "invalid" })
}

fn exts(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_string()).collect()
}

/// Registers all 8 first-party decoded dimensional import formats into `registry` atomically.
///
/// Pre-checks both duplicate `(FormatId, Direction)` entries and registry capacity
/// ([`MAX_DESCRIPTORS`]) before mutating `registry`.
pub fn register_vendor_dim_formats(registry: &mut Registry) -> Result<Vec<FormatDescriptor>, DetectError> {
    let phase = Phase::new(2).ok_or(DetectError::Invalid { field: "phase", reason: "invalid_phase" })?;
    let empty_schema = CValue::Obj(BTreeMap::new());

    let specs = vec![
        // 1. Leica Cyclone .pts (numeric ASCII; no magic)
        FormatDescriptor::new(
            make_id(DimFormat::LeicaPts)?,
            VersionRange::new("1", "*")?,
            vec![],
            exts(&["pts"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 2. Leica Cyclone .ptx (gridded 4x4 numeric ASCII; no magic; D-068 rule 6)
        FormatDescriptor::new(
            make_id(DimFormat::LeicaPtx)?,
            VersionRange::new("1", "*")?,
            vec![],
            exts(&["ptx"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 3. ZEISS CALYPSO tables (*_chr.txt, *_fet.txt, *_hdr.txt; caller-stated layout, no magic)
        FormatDescriptor::new(
            make_id(DimFormat::ZeissCalypsoTable)?,
            VersionRange::new("1", "*")?,
            vec![],
            exts(&["txt"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 4. AutoCAD DXF (binary offset-0 prio 95; ASCII offset-0 prio 94; Contains prio 93)
        FormatDescriptor::new(
            make_id(DimFormat::AutoCadDxf)?,
            VersionRange::new("1", "*")?,
            vec![
                Signature::new(0, Matcher::Bytes(b"AutoCAD Binary DXF\r\n\x1a\0".to_vec()), 95)?,
                Signature::new(0, Matcher::Bytes(b"0\nSECTION\n".to_vec()), 94)?,
                Signature::new(0, Matcher::Bytes(b"0\r\nSECTION\r\n".to_vec()), 94)?,
                Signature::new(0, Matcher::Bytes(b"  0\nSECTION\n".to_vec()), 94)?,
                Signature::new(0, Matcher::Bytes(b"  0\r\nSECTION\r\n".to_vec()), 94)?,
                Signature::new(0, Matcher::Contains { needle: b"0\nSECTION\n".to_vec(), window: 512 }, 93)?,
                Signature::new(0, Matcher::Contains { needle: b"0\r\nSECTION\r\n".to_vec(), window: 512 }, 93)?,
            ],
            exts(&["dxf"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 5. VDA-FS 1.0 / 2.0 (DIN 66301; columns 1..=72 header; prio 91 below DXF/DMIS, above cad-jt 90)
        FormatDescriptor::new(
            make_id(DimFormat::VdaFs)?,
            VersionRange::new("1.0", "2.0")?,
            vec![
                Signature::new(0, Matcher::Contains { needle: b"= HEADER /".to_vec(), window: 72 }, 91)?,
                Signature::new(0, Matcher::Contains { needle: b"=HEADER/".to_vec(), window: 72 }, 91)?,
                Signature::new(0, Matcher::Contains { needle: b"= HEADER/".to_vec(), window: 72 }, 91)?,
                Signature::new(0, Matcher::Contains { needle: b"=HEADER /".to_vec(), window: 72 }, 91)?,
            ],
            exts(&["vda"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 6. DMIS output .dmo (offset-0 incl. UTF-8 BOM prio 94; after comments prio 92; D-068 rule 6)
        FormatDescriptor::new(
            make_id(DimFormat::DmisOutput)?,
            VersionRange::new("1", "*")?,
            vec![
                Signature::new(0, Matcher::Bytes(b"FILNAM/".to_vec()), 94)?,
                Signature::new(0, Matcher::Bytes(b"filnam/".to_vec()), 94)?,
                Signature::new(0, Matcher::Bytes(b"\xef\xbb\xbfFILNAM/".to_vec()), 94)?,
                Signature::new(0, Matcher::Bytes(b"\xef\xbb\xbffilnam/".to_vec()), 94)?,
                Signature::new(0, Matcher::Contains { needle: b"\nFILNAM/".to_vec(), window: 512 }, 92)?,
                Signature::new(0, Matcher::Contains { needle: b"\nfilnam/".to_vec(), window: 512 }, 92)?,
            ],
            exts(&["dmo"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 7. Hexagon PC-DMIS Generic text export (no generic ASCII or `AX:` signatures)
        FormatDescriptor::new(
            make_id(DimFormat::PcDmisGeneric)?,
            VersionRange::new("1", "*")?,
            vec![],
            exts(&["txt"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 8. Caller-unit ASCII .xyz coordinate cloud (no magic; Zygo XYZ wins by magic prio 95)
        FormatDescriptor::new(
            make_id(DimFormat::AsciiXyz)?,
            VersionRange::new("1", "*")?,
            vec![],
            exts(&["xyz"]),
            empty_schema,
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
    ];

    // Atomic duplicate and capacity pre-checks before mutating `registry`.
    for desc in &specs {
        if registry.get(desc.id(), desc.direction()).is_some() {
            return Err(DetectError::Duplicate { id: desc.id().clone(), direction: desc.direction() });
        }
    }
    if registry.len().saturating_add(specs.len()) > MAX_DESCRIPTORS {
        return Err(DetectError::Invalid { field: "registry", reason: "registry is full" });
    }

    let mut out = Vec::with_capacity(specs.len());
    for desc in specs {
        registry.register(desc.clone())?;
        out.push(desc);
    }
    Ok(out)
}
