#![forbid(unsafe_code)]

//! Clean-room bounded Volume Graphics `.vgi` + `.raw` industrial CT volume reader (`D0`).
//!
//! Parses Volume Graphics INI-style volume descriptor blocks (`{volume1}` / `[volume1]`,
//! `[representation]`, `[geometry]`, `[file1]`) with `size`, `resolution`/`voxelsize`,
//! `bitsperelement`, `datatype`, `byteorder`/`endian`, `skipheader`, `unit`, and `origin`.

use crate::common::{
    check_header_limit, decode_raw_voxels, digest_sources, insert_meta, parse_dims3, parse_f64_triple, parse_usize,
    ByteOrder, CtIoLimits, CtVolumeDocument, LengthUnit, SampleType,
};
use crate::error::CtIoError;
use fid_ct_voxel::VoxelGrid;
use fid_geo_types::FrameRef;
use std::collections::BTreeMap;

/// Registered format ID for Volume Graphics `.vgi` + `.raw` volumes.
pub const FORMAT_CT_VGI: &str = "ct-vgi";

/// Reads a Volume Graphics `.vgi` descriptor + `.raw` binary payload into a validated `VoxelGrid`.
///
/// When `unit` is omitted in `.vgi`, lengths default to millimetres (`mm`, the standard VGStudio
/// convention) and are converted strictly to SI metres.
pub fn read_vgi(
    vgi_bytes: &[u8],
    raw_bytes: &[u8],
    frame: FrameRef,
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    check_header_limit(vgi_bytes.len(), limits)?;
    let text = std::str::from_utf8(vgi_bytes).map_err(|_| CtIoError::InvalidField {
        format: FORMAT_CT_VGI,
        field: "header",
        detail: "must be valid UTF-8",
    })?;

    let mut saw_vgi_section = false;
    let mut dims: Option<[usize; 3]> = None;
    let mut spacing_raw: Option<[f64; 3]> = None;
    let mut origin_raw = [0.0, 0.0, 0.0];
    let mut bits_per_element: Option<usize> = None;
    let mut data_type_tag: Option<String> = None;
    let mut byte_order = ByteOrder::Little;
    let mut skip_header: usize = 0;
    let mut unit = LengthUnit::Millimetre;
    let mut metadata = BTreeMap::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if (line.starts_with('{') && line.ends_with('}')) || (line.starts_with('[') && line.ends_with(']')) {
            let sec = line[1..line.len() - 1].trim().to_ascii_lowercase();
            if sec.starts_with("volume") || sec == "representation" || sec == "geometry" || sec.starts_with("file") {
                saw_vgi_section = true;
            }
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            continue;
        };
        let key = k_raw.trim().to_ascii_lowercase();
        let val = v_raw.trim();
        match key.as_str() {
            "size" => dims = Some(parse_dims3(FORMAT_CT_VGI, "size", val)?),
            "resolution" | "voxelsize" => spacing_raw = Some(parse_f64_triple(FORMAT_CT_VGI, "resolution", val)?),
            "origin" | "position" => origin_raw = parse_f64_triple(FORMAT_CT_VGI, "origin", val)?,
            "bitsperelement" => bits_per_element = Some(parse_usize(FORMAT_CT_VGI, "bitsperelement", val)?),
            "datatype" => data_type_tag = Some(val.to_ascii_lowercase()),
            "byteorder" | "endian" => {
                byte_order = match val.to_ascii_lowercase().as_str() {
                    "little" | "littleendian" | "intel" | "0" => ByteOrder::Little,
                    "big" | "bigendian" | "motorola" | "1" => ByteOrder::Big,
                    _ => {
                        return Err(CtIoError::InvalidField {
                            format: FORMAT_CT_VGI,
                            field: "byteorder",
                            detail: "expected little or big endian",
                        });
                    }
                };
            }
            "skipheader" | "headersize" => skip_header = parse_usize(FORMAT_CT_VGI, "skipheader", val)?,
            "unit" => {
                unit = LengthUnit::parse(val).ok_or(CtIoError::InvalidField {
                    format: FORMAT_CT_VGI,
                    field: "unit",
                    detail: "unrecognized length unit",
                })?;
            }
            "name" | "file" | "fileformat" | "datarange" => {
                insert_meta(&mut metadata, &key, val, limits)?;
            }
            _ => {}
        }
    }

    if !saw_vgi_section {
        return Err(CtIoError::FormatUnknown { format: FORMAT_CT_VGI });
    }
    let dims = dims.ok_or(CtIoError::MissingField { format: FORMAT_CT_VGI, field: "size" })?;
    let spacing_raw = spacing_raw.ok_or(CtIoError::MissingField { format: FORMAT_CT_VGI, field: "resolution" })?;
    let sample_type = resolve_vgi_sample_type(bits_per_element, data_type_tag.as_deref())?;

    let scale_m = unit.to_metres();
    let spacing_m = [spacing_raw[0] * scale_m, spacing_raw[1] * scale_m, spacing_raw[2] * scale_m];
    let origin_m = [origin_raw[0] * scale_m, origin_raw[1] * scale_m, origin_raw[2] * scale_m];

    let values =
        decode_raw_voxels(FORMAT_CT_VGI, raw_bytes, skip_header, dims, sample_type, byte_order, 1.0, 0.0, limits)?;
    let grid = VoxelGrid::new(frame, dims, origin_m, spacing_m, values, Some(limits.max_voxels))?;
    let grid_digest = grid.canonical_digest();
    let source_digest = digest_sources(FORMAT_CT_VGI, &[vgi_bytes, raw_bytes]);

    Ok(CtVolumeDocument {
        format_id: FORMAT_CT_VGI,
        sample_type,
        byte_order,
        metadata,
        grid,
        source_digest,
        grid_digest,
    })
}

fn resolve_vgi_sample_type(bits: Option<usize>, dtype: Option<&str>) -> Result<SampleType, CtIoError> {
    let bits = bits.ok_or(CtIoError::MissingField { format: FORMAT_CT_VGI, field: "bitsperelement" })?;
    let dt = dtype.unwrap_or("unsigned integer");
    match (dt, bits) {
        ("unsigned integer" | "uint" | "unsigned", 8) => Ok(SampleType::U8),
        ("unsigned integer" | "uint" | "unsigned", 16) => Ok(SampleType::U16),
        ("unsigned integer" | "uint" | "unsigned", 32) => Ok(SampleType::U32),
        ("signed integer" | "int" | "signed", 8) => Ok(SampleType::I8),
        ("signed integer" | "int" | "signed", 16) => Ok(SampleType::I16),
        ("signed integer" | "int" | "signed", 32) => Ok(SampleType::I32),
        ("float" | "floating point" | "ieee float", 32) => Ok(SampleType::F32),
        ("float" | "double" | "floating point" | "ieee float", 64) => Ok(SampleType::F64),
        _ => Err(CtIoError::InvalidField {
            format: FORMAT_CT_VGI,
            field: "datatype",
            detail: "unsupported datatype/bitsperelement combination",
        }),
    }
}
