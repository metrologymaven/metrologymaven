#![forbid(unsafe_code)]

//! Clean-room bounded ZEISS Metrotom / Phoenix Datos `.pcr` + `.vol` CT volume reader (`D0`).

use crate::common::{
    check_header_limit, decode_raw_voxels, digest_sources, insert_meta, parse_f64_finite, parse_usize, ByteOrder,
    CtIoLimits, CtVolumeDocument, LengthUnit, SampleType,
};
use crate::error::CtIoError;
use fid_ct_voxel::VoxelGrid;
use fid_geo_types::FrameRef;
use std::collections::BTreeMap;

/// Registered format ID for ZEISS Metrotom / Datos `.pcr` + `.vol` CT volumes.
pub const FORMAT_CT_ZEISS_PCR: &str = "ct-zeiss-pcr";

/// Reads a ZEISS Metrotom / Datos `.pcr` descriptor and `.vol` raw payload into a `VoxelGrid`.
pub fn read_zeiss_pcr(
    pcr_bytes: &[u8],
    vol_bytes: &[u8],
    frame: FrameRef,
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    check_header_limit(pcr_bytes.len(), limits)?;
    let text = std::str::from_utf8(pcr_bytes).map_err(|_| CtIoError::InvalidField {
        format: FORMAT_CT_ZEISS_PCR,
        field: "header",
        detail: "must be valid UTF-8",
    })?;

    let mut nx: Option<usize> = None;
    let mut ny: Option<usize> = None;
    let mut nz: Option<usize> = None;
    let mut iso_voxel: Option<f64> = None;
    let mut dx: Option<f64> = None;
    let mut dy: Option<f64> = None;
    let mut dz: Option<f64> = None;
    let mut ox = 0.0;
    let mut oy = 0.0;
    let mut oz = 0.0;
    let mut sample_type = SampleType::U16;
    let mut byte_order = ByteOrder::Little;
    let mut header_size: usize = 0;
    let mut unit = LengthUnit::Millimetre;
    let mut saw_pcr_key = false;
    let mut metadata = BTreeMap::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[') {
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            continue;
        };
        let key = k_raw.trim().to_ascii_lowercase();
        let val = v_raw.trim();
        match key.as_str() {
            "volume_sizex" | "sizex" => {
                nx = Some(parse_usize(FORMAT_CT_ZEISS_PCR, "Volume_SizeX", val)?);
                saw_pcr_key = true;
            }
            "volume_sizey" | "sizey" => {
                ny = Some(parse_usize(FORMAT_CT_ZEISS_PCR, "Volume_SizeY", val)?);
                saw_pcr_key = true;
            }
            "volume_sizez" | "sizez" => {
                nz = Some(parse_usize(FORMAT_CT_ZEISS_PCR, "Volume_SizeZ", val)?);
                saw_pcr_key = true;
            }
            "voxel_size" | "voxelsize" | "volume_voxelsize" => {
                iso_voxel = Some(parse_f64_finite(FORMAT_CT_ZEISS_PCR, "Voxel_Size", val)?);
                saw_pcr_key = true;
            }
            "voxel_sizex" | "voxelsizex" => {
                dx = Some(parse_f64_finite(FORMAT_CT_ZEISS_PCR, "Voxel_SizeX", val)?);
                saw_pcr_key = true;
            }
            "voxel_sizey" | "voxelsizey" => {
                dy = Some(parse_f64_finite(FORMAT_CT_ZEISS_PCR, "Voxel_SizeY", val)?);
                saw_pcr_key = true;
            }
            "voxel_sizez" | "voxelsizez" => {
                dz = Some(parse_f64_finite(FORMAT_CT_ZEISS_PCR, "Voxel_SizeZ", val)?);
                saw_pcr_key = true;
            }
            "originx" | "volume_originx" => ox = parse_f64_finite(FORMAT_CT_ZEISS_PCR, "OriginX", val)?,
            "originy" | "volume_originy" => oy = parse_f64_finite(FORMAT_CT_ZEISS_PCR, "OriginY", val)?,
            "originz" | "volume_originz" => oz = parse_f64_finite(FORMAT_CT_ZEISS_PCR, "OriginZ", val)?,
            "format" | "volume_format" | "datatype" => {
                sample_type = match val.to_ascii_lowercase().as_str() {
                    "uint8" | "uchar" | "8" => SampleType::U8,
                    "int8" | "char" => SampleType::I8,
                    "uint16" | "ushort" | "16" => SampleType::U16,
                    "int16" | "short" => SampleType::I16,
                    "uint32" => SampleType::U32,
                    "int32" => SampleType::I32,
                    "float" | "float32" | "real" | "32" => SampleType::F32,
                    "double" | "float64" | "64" => SampleType::F64,
                    _ => {
                        return Err(CtIoError::InvalidField {
                            format: FORMAT_CT_ZEISS_PCR,
                            field: "Format",
                            detail: "unsupported voxel scalar format",
                        });
                    }
                };
            }
            "byteorder" | "endian" => {
                byte_order = match val.to_ascii_lowercase().as_str() {
                    "little" | "intel" | "le" | "0" => ByteOrder::Little,
                    "big" | "motorola" | "be" | "1" => ByteOrder::Big,
                    _ => {
                        return Err(CtIoError::InvalidField {
                            format: FORMAT_CT_ZEISS_PCR,
                            field: "ByteOrder",
                            detail: "expected little or big",
                        });
                    }
                };
            }
            "headersize" | "skipheader" => header_size = parse_usize(FORMAT_CT_ZEISS_PCR, "HeaderSize", val)?,
            "unit" | "units" => {
                unit = LengthUnit::parse(val).ok_or(CtIoError::InvalidField {
                    format: FORMAT_CT_ZEISS_PCR,
                    field: "Unit",
                    detail: "unrecognized length unit",
                })?;
            }
            "system" | "scanner" | "voltage" | "current" | "partname" | "filename" => {
                insert_meta(&mut metadata, &key, val, limits)?;
            }
            _ => {}
        }
    }

    if !saw_pcr_key {
        return Err(CtIoError::FormatUnknown { format: FORMAT_CT_ZEISS_PCR });
    }
    let dims = [
        nx.ok_or(CtIoError::MissingField { format: FORMAT_CT_ZEISS_PCR, field: "Volume_SizeX" })?,
        ny.ok_or(CtIoError::MissingField { format: FORMAT_CT_ZEISS_PCR, field: "Volume_SizeY" })?,
        nz.ok_or(CtIoError::MissingField { format: FORMAT_CT_ZEISS_PCR, field: "Volume_SizeZ" })?,
    ];
    let sx = dx.or(iso_voxel).ok_or(CtIoError::MissingField { format: FORMAT_CT_ZEISS_PCR, field: "Voxel_SizeX" })?;
    let sy = dy.or(iso_voxel).ok_or(CtIoError::MissingField { format: FORMAT_CT_ZEISS_PCR, field: "Voxel_SizeY" })?;
    let sz = dz.or(iso_voxel).ok_or(CtIoError::MissingField { format: FORMAT_CT_ZEISS_PCR, field: "Voxel_SizeZ" })?;
    let scale_m = unit.to_metres();
    let spacing_m = [sx * scale_m, sy * scale_m, sz * scale_m];
    let origin_m = [ox * scale_m, oy * scale_m, oz * scale_m];

    let values = decode_raw_voxels(
        FORMAT_CT_ZEISS_PCR,
        vol_bytes,
        header_size,
        dims,
        sample_type,
        byte_order,
        1.0,
        0.0,
        limits,
    )?;
    let grid = VoxelGrid::new(frame, dims, origin_m, spacing_m, values, Some(limits.max_voxels))?;
    let grid_digest = grid.canonical_digest();
    let source_digest = digest_sources(FORMAT_CT_ZEISS_PCR, &[pcr_bytes, vol_bytes]);

    Ok(CtVolumeDocument {
        format_id: FORMAT_CT_ZEISS_PCR,
        sample_type,
        byte_order,
        metadata,
        grid,
        source_digest,
        grid_digest,
    })
}
