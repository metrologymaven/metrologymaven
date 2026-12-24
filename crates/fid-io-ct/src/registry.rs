#![forbid(unsafe_code)]

//! `fid-io-reg` format registration and content-signature detection for industrial CT volumes.

use crate::diconde::FORMAT_CT_DICONDE;
use crate::error::CtIoError;
use crate::metaimage::FORMAT_CT_METAIMAGE;
use crate::nrrd::FORMAT_CT_NRRD;
use crate::tiff_stack::FORMAT_CT_TIFF_STACK;
use crate::vgi::FORMAT_CT_VGI;
use crate::xtekct::FORMAT_CT_XTEKCT;
use crate::zeiss::FORMAT_CT_ZEISS_PCR;
use fid_canon::CValue;
use fid_io_reg::{Direction, FormatDescriptor, FormatId, Matcher, Origin, Phase, Registry, Signature, VersionRange};
use std::collections::BTreeMap;

/// Registers all 7 clean-room industrial CT volume formats in `registry` with `Origin::FirstParty`.
pub fn register_ct_formats(registry: &mut Registry) -> Result<Vec<FormatDescriptor>, CtIoError> {
    let phase = Phase::new(2).ok_or(CtIoError::InvalidField {
        format: "ct-registry",
        field: "phase",
        detail: "invalid phase constant",
    })?;
    let empty_schema = CValue::Obj(BTreeMap::new());

    let specs = vec![
        FormatDescriptor::new(
            FormatId::new(FORMAT_CT_NRRD).map_err(|_| bad_id(FORMAT_CT_NRRD))?,
            VersionRange::new("1", "5")?,
            vec![Signature::new(0, Matcher::Bytes(b"NRRD000".to_vec()), 95)?],
            vec!["nhdr".to_string(), "nrrd".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CT_DICONDE).map_err(|_| bad_id(FORMAT_CT_DICONDE))?,
            VersionRange::new("E2339", "E2339")?,
            vec![Signature::new(128, Matcher::Bytes(b"DICM".to_vec()), 95)?],
            vec!["dcm".to_string(), "diconde".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CT_METAIMAGE).map_err(|_| bad_id(FORMAT_CT_METAIMAGE))?,
            VersionRange::new("1", "*")?,
            vec![
                Signature::new(0, Matcher::Contains { needle: b"ObjectType = Image".to_vec(), window: 256 }, 90)?,
                Signature::new(0, Matcher::Contains { needle: b"ObjectType=Image".to_vec(), window: 256 }, 90)?,
            ],
            vec!["mha".to_string(), "mhd".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CT_XTEKCT).map_err(|_| bad_id(FORMAT_CT_XTEKCT))?,
            VersionRange::new("1", "*")?,
            vec![Signature::new(0, Matcher::Contains { needle: b"[XTekCT]".to_vec(), window: 256 }, 90)?],
            vec!["xtekct".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CT_VGI).map_err(|_| bad_id(FORMAT_CT_VGI))?,
            VersionRange::new("1", "*")?,
            vec![
                Signature::new(0, Matcher::Contains { needle: b"{volume1}".to_vec(), window: 256 }, 90)?,
                Signature::new(0, Matcher::Contains { needle: b"[volume1]".to_vec(), window: 256 }, 90)?,
            ],
            vec!["vgi".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CT_ZEISS_PCR).map_err(|_| bad_id(FORMAT_CT_ZEISS_PCR))?,
            VersionRange::new("1", "*")?,
            vec![Signature::new(0, Matcher::Contains { needle: b"Volume_SizeX".to_vec(), window: 512 }, 85)?],
            vec!["pcr".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CT_TIFF_STACK).map_err(|_| bad_id(FORMAT_CT_TIFF_STACK))?,
            VersionRange::new("6.0", "6.0")?,
            vec![
                Signature::new(0, Matcher::Bytes(b"II\x2A\x00".to_vec()), 80)?,
                Signature::new(0, Matcher::Bytes(b"MM\x00\x2A".to_vec()), 80)?,
            ],
            vec!["tif".to_string(), "tiff".to_string()],
            empty_schema,
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
    ];

    let mut out = Vec::with_capacity(specs.len());
    for desc in specs {
        registry.register(desc.clone())?;
        out.push(desc);
    }
    Ok(out)
}

fn bad_id(format: &'static str) -> CtIoError {
    CtIoError::InvalidField { format, field: "format_id", detail: "invalid FormatId" }
}
