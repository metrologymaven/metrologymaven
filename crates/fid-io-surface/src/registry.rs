//! `fid-io-reg` format registration for clean-room surface texture decoders (`D-068`, `D-071`).
//!
//! Registers all 12 decoded first-party `Direction::Import` surface formats plus the
//! `surface.sdf.binary` `Direction::Export` writer (13 descriptors total) at `Phase::new(3)`
//! (`P3`, matching `spec/surf/NODE.md`) with `Origin::FirstParty`.
//!
//! Container-poisoning safeguards:
//! - `surface.x3p` registers with `signatures: vec![]` and `extensions: ["x3p"]` (matching
//!   `mesh-3mf`), never raw `PK\x03\x04` and never unanchored `"main.xml"`.
//! - Undocumented and closed/NDA formats (including `surface.park.psia.tiff`) are intentionally
//!   omitted here so sandboxed plugins can register them under `Origin::Plugin` without
//!   `FormatDuplicate` collisions, and plain TIFFs stay free for `ct-tiff-stack` (priority `80`).

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_io_reg::{
    DetectError, Direction, FormatDescriptor, FormatId, Matcher, Origin, Phase, Registry, Signature, VersionRange,
};

fn make_id(id: &'static str) -> Result<FormatId, DetectError> {
    FormatId::new(id).map_err(|_| DetectError::Invalid { field: "format_id", reason: "invalid_format_id" })
}

fn exts(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_string()).collect()
}

/// Registers all 12 first-party decoded surface import formats plus `surface.sdf.binary` export
/// (13 descriptors total) into `registry` atomically.
///
/// If any `(FormatId, Direction)` is already registered, returns [`DetectError::Duplicate`]
/// without mutating `registry`.
pub fn register_surface_formats(registry: &mut Registry) -> Result<Vec<FormatDescriptor>, DetectError> {
    let phase = Phase::new(3).ok_or(DetectError::Invalid { field: "phase", reason: "invalid_phase" })?;
    let empty_schema = CValue::Obj(BTreeMap::new());

    let specs = vec![
        // 1. ISO 25178-71 ASCII SDF (import)
        FormatDescriptor::new(
            make_id("surface.sdf.ascii")?,
            VersionRange::new("1.0", "1.0")?,
            vec![
                Signature::new(0, Matcher::Bytes(b"aISO-1.0".to_vec()), 95)?,
                Signature::new(0, Matcher::Bytes(b"aBCR-1.0".to_vec()), 95)?,
                Signature::new(0, Matcher::Bytes(b"aB46-1.0".to_vec()), 95)?,
            ],
            exts(&["sdf"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 2. ISO 25178-71 binary SDF (import)
        FormatDescriptor::new(
            make_id("surface.sdf.binary")?,
            VersionRange::new("1.0", "1.0")?,
            vec![
                Signature::new(0, Matcher::Bytes(b"bISO-1.0".to_vec()), 95)?,
                Signature::new(0, Matcher::Bytes(b"bBCR-1.0".to_vec()), 95)?,
            ],
            exts(&["sdf"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 3. ISO 25178-71 binary SDF (export — write_sdf_binary_f64)
        FormatDescriptor::new(
            make_id("surface.sdf.binary")?,
            VersionRange::new("1.0", "1.0")?,
            vec![],
            exts(&["sdf"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Export,
        )?,
        // 4. ISO 25178-72 X3P (ZIP container — exact mesh-3mf precedent: empty signatures, no raw PK\x03\x04)
        FormatDescriptor::new(
            make_id("surface.x3p")?,
            VersionRange::new("2017", "2020")?,
            vec![],
            exts(&["x3p"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 5. BCR-STM 16-bit integer (ASCII & UTF-16LE)
        FormatDescriptor::new(
            make_id("surface.bcr")?,
            VersionRange::new("1", "*")?,
            vec![
                Signature::new(0, Matcher::Contains { needle: b"bcrstm".to_vec(), window: 128 }, 90)?,
                Signature::new(0, Matcher::Contains { needle: b"b\0c\0r\0s\0t\0m\0".to_vec(), window: 128 }, 90)?,
            ],
            exts(&["bcr"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 6. BCR-STM 32-bit float (ASCII & UTF-16LE; may carry .bcr or .bcrf extension)
        FormatDescriptor::new(
            make_id("surface.bcrf")?,
            VersionRange::new("1", "*")?,
            vec![
                Signature::new(0, Matcher::Contains { needle: b"bcrf".to_vec(), window: 128 }, 90)?,
                Signature::new(0, Matcher::Contains { needle: b"b\0c\0r\0f\0".to_vec(), window: 128 }, 90)?,
            ],
            exts(&["bcr", "bcrf"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 7. Gwyddion GWYP container
        FormatDescriptor::new(
            make_id("surface.gwy")?,
            VersionRange::new("2", "*")?,
            vec![Signature::new(0, Matcher::Bytes(b"GWYP".to_vec()), 95)?],
            exts(&["gwy"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 8. Zygo MetroPro binary .dat (formats 1-3)
        FormatDescriptor::new(
            make_id("surface.zygo.dat")?,
            VersionRange::new("1", "3")?,
            vec![
                Signature::new(0, Matcher::Bytes(b"\x88\x1B\x03\x6F".to_vec()), 95)?,
                Signature::new(0, Matcher::Bytes(b"\x88\x1B\x03\x70".to_vec()), 95)?,
                Signature::new(0, Matcher::Bytes(b"\x88\x1B\x03\x71".to_vec()), 95)?,
            ],
            exts(&["dat"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 9. Zygo MetroPro ASCII
        FormatDescriptor::new(
            make_id("surface.zygo.ascii")?,
            VersionRange::new("1", "2")?,
            vec![Signature::new(0, Matcher::Bytes(b"Zygo ASCII Data File".to_vec()), 95)?],
            exts(&["asc", "dat", "txt"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 10. Zygo MetroPro XYZ
        FormatDescriptor::new(
            make_id("surface.zygo.xyz")?,
            VersionRange::new("1", "2")?,
            vec![Signature::new(0, Matcher::Bytes(b"Zygo XYZ Data File".to_vec()), 95)?],
            exts(&["txt", "xyz"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 11. ISO 5436-2 softgauge .smd
        FormatDescriptor::new(
            make_id("surface.smd")?,
            VersionRange::new("2000", "2012")?,
            vec![Signature::new(0, Matcher::Bytes(b"ISO 5436".to_vec()), 95)?],
            exts(&["smd"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 12. Wyko Vision ASCII
        FormatDescriptor::new(
            make_id("surface.wyko.ascii")?,
            VersionRange::new("2.0.1", "2.0.1")?,
            vec![Signature::new(0, Matcher::Bytes(b"Wyko ASCII Data File".to_vec()), 95)?],
            exts(&["asc"]),
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        // 13. Bruker / Veeco NanoScope .spm
        FormatDescriptor::new(
            make_id("surface.nanoscope.spm")?,
            VersionRange::new("1", "*")?,
            vec![Signature::new(0, Matcher::Bytes(b"\\*File list".to_vec()), 95)?],
            exts(&["000", "spm"]),
            empty_schema,
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
    ];

    // Atomic duplicate check before mutating `registry`.
    for desc in &specs {
        if registry.get(desc.id(), desc.direction()).is_some() {
            return Err(DetectError::Duplicate { id: desc.id().clone(), direction: desc.direction() });
        }
    }

    let mut out = Vec::with_capacity(specs.len());
    for desc in specs {
        registry.register(desc.clone())?;
        out.push(desc);
    }
    Ok(out)
}
