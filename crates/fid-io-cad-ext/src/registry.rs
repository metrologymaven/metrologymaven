#![forbid(unsafe_code)]

//! `fid-io-reg` format registration and content-signature detection for extended CAD formats.

use crate::acis::FORMAT_CAD_ACIS_SAT;
use crate::error::CadExtError;
use crate::jt::FORMAT_CAD_JT;
use crate::occt_brep::FORMAT_CAD_OCCT_BREP;
use crate::opennurbs::{FORMAT_CAD_OPENNURBS_3DM, OPENNURBS_MAGIC};
use crate::parasolid::{FORMAT_CAD_PARASOLID_XT, PARASOLID_TEXT_MAGIC};
use fid_canon::CValue;
use fid_io_reg::{Direction, FormatDescriptor, FormatId, Matcher, Origin, Phase, Registry, Signature, VersionRange};
use std::collections::BTreeMap;

/// Registers all 5 clean-room extended B-Rep/CAD formats in `registry` with `Origin::FirstParty`.
pub fn register_cad_ext_formats(registry: &mut Registry) -> Result<Vec<FormatDescriptor>, CadExtError> {
    let phase = Phase::new(2)
        .ok_or(CadExtError::InvalidHeader { format: "cad-ext-registry", detail: "invalid phase constant" })?;
    let empty_schema = CValue::Obj(BTreeMap::new());

    let specs = vec![
        FormatDescriptor::new(
            FormatId::new(FORMAT_CAD_PARASOLID_XT).map_err(|_| bad_id(FORMAT_CAD_PARASOLID_XT))?,
            VersionRange::new("12", "36")?,
            vec![Signature::new(0, Matcher::Bytes(PARASOLID_TEXT_MAGIC.to_vec()), 95)?],
            vec!["xmt".to_string(), "xt".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CAD_ACIS_SAT).map_err(|_| bad_id(FORMAT_CAD_ACIS_SAT))?,
            VersionRange::new("100", "35000")?,
            vec![Signature::new(0, Matcher::Contains { needle: b"ACIS".to_vec(), window: 256 }, 85)?],
            vec!["sat".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CAD_OCCT_BREP).map_err(|_| bad_id(FORMAT_CAD_OCCT_BREP))?,
            VersionRange::new("1", "3")?,
            vec![Signature::new(0, Matcher::Bytes(b"DBRep_DrawableShape".to_vec()), 95)?],
            vec!["brep".to_string(), "brp".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CAD_OPENNURBS_3DM).map_err(|_| bad_id(FORMAT_CAD_OPENNURBS_3DM))?,
            VersionRange::new("1", "80")?,
            vec![Signature::new(0, Matcher::Bytes(OPENNURBS_MAGIC.to_vec()), 95)?],
            vec!["3dm".to_string()],
            empty_schema.clone(),
            phase,
            Origin::FirstParty,
            Direction::Import,
        )?,
        FormatDescriptor::new(
            FormatId::new(FORMAT_CAD_JT).map_err(|_| bad_id(FORMAT_CAD_JT))?,
            VersionRange::new("8.0", "10.5")?,
            vec![Signature::new(0, Matcher::Contains { needle: b" JT ".to_vec(), window: 64 }, 90)?],
            vec!["jt".to_string()],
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

fn bad_id(format: &'static str) -> CadExtError {
    CadExtError::InvalidHeader { format, detail: "invalid FormatId" }
}
