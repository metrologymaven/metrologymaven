#![forbid(unsafe_code)]

//! Clean-room bounded Nikon XT `.xtekct` + `.raw` industrial CT volume reader (`D0`).
//!
//! Parses `[XTekCT]` key-value geometry (`VoxelsX/Y/Z`, `VoxelSizeX/Y/Z`, `OffsetX/Y/Z`,
//! `BitsPerVoxel`, `DataType`, `Endian`, `Unit`, `SkipHeader`) and converts directly into
//! an SI-metre `fid_ct_voxel::VoxelGrid`.

use crate::common::{
    check_header_limit, decode_raw_voxels, digest_sources, insert_meta, parse_f64_finite, parse_usize, ByteOrder,
    CtIoLimits, CtVolumeDocument, LengthUnit, SampleType,
};
use crate::error::CtIoError;
use fid_ct_voxel::VoxelGrid;
use fid_geo_types::FrameRef;
use std::collections::BTreeMap;

/// Registered format ID for Nikon XT `.xtekct` + `.raw` CT volumes.
pub const FORMAT_CT_XTEKCT: &str = "ct-xtekct";

/// Reads a Nikon XT `.xtekct` parameter file and its `.raw` binary payload into a `VoxelGrid`.
pub fn read_xtekct(
    xtekct_bytes: &[u8],
    raw_bytes: &[u8],
    frame: FrameRef,
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    check_header_limit(xtekct_bytes.len(), limits)?;
    let text = std::str::from_utf8(xtekct_bytes).map_err(|_| CtIoError::InvalidField {
        format: FORMAT_CT_XTEKCT,
        field: "header",
        detail: "must be valid UTF-8",
    })?;

    let mut saw_xtek_header = false;
    let mut nx: Option<usize> = None;
    let mut ny: Option<usize> = None;
    let mut nz: Option<usize> = None;
    let mut dx: Option<f64> = None;
    let mut dy: Option<f64> = None;
    let mut dz: Option<f64> = None;
    let mut ox = 0.0;
    let mut oy = 0.0;
    let mut oz = 0.0;
    let mut bits_per_voxel: usize = 16;
    let mut data_type_hint: Option<String> = None;
    let mut byte_order = ByteOrder::Little;
    let mut skip_header: usize = 0;
    let mut unit = LengthUnit::Millimetre;
    let mut metadata = BTreeMap::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if line[1..line.len() - 1].trim().eq_ignore_ascii_case("xtekct") {
                saw_xtek_header = true;
            }
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            continue;
        };
        let key = k_raw.trim().to_ascii_lowercase();
        let val = v_raw.trim();
        match key.as_str() {
            "voxelsx" => nx = Some(parse_usize(FORMAT_CT_XTEKCT, "VoxelsX", val)?),
            "voxelsy" => ny = Some(parse_usize(FORMAT_CT_XTEKCT, "VoxelsY", val)?),
            "voxelsz" => nz = Some(parse_usize(FORMAT_CT_XTEKCT, "VoxelsZ", val)?),
            "voxelsizex" => dx = Some(parse_f64_finite(FORMAT_CT_XTEKCT, "VoxelSizeX", val)?),
            "voxelsizey" => dy = Some(parse_f64_finite(FORMAT_CT_XTEKCT, "VoxelSizeY", val)?),
            "voxelsizez" => dz = Some(parse_f64_finite(FORMAT_CT_XTEKCT, "VoxelSizeZ", val)?),
            "offsetx" => ox = parse_f64_finite(FORMAT_CT_XTEKCT, "OffsetX", val)?,
            "offsety" => oy = parse_f64_finite(FORMAT_CT_XTEKCT, "OffsetY", val)?,
            "offsetz" => oz = parse_f64_finite(FORMAT_CT_XTEKCT, "OffsetZ", val)?,
            "bitspervoxel" => bits_per_voxel = parse_usize(FORMAT_CT_XTEKCT, "BitsPerVoxel", val)?,
            "datatype" | "voxeltype" => data_type_hint = Some(val.to_ascii_lowercase()),
            "endian" | "byteorder" => {
                byte_order = match val.to_ascii_lowercase().as_str() {
                    "little" | "le" | "0" => ByteOrder::Little,
                    "big" | "be" | "1" => ByteOrder::Big,
                    _ => {
                        return Err(CtIoError::InvalidField {
                            format: FORMAT_CT_XTEKCT,
                            field: "Endian",
                            detail: "expected little or big",
                        });
                    }
                };
            }
            "skipheader" | "headersize" => skip_header = parse_usize(FORMAT_CT_XTEKCT, "SkipHeader", val)?,
            "unit" | "units" => {
                unit = LengthUnit::parse(val).ok_or(CtIoError::InvalidField {
                    format: FORMAT_CT_XTEKCT,
                    field: "Unit",
                    detail: "unrecognized length unit",
                })?;
            }
            "name" | "srctoobject" | "srctodetector" | "xraykv" | "xrayua" | "operatorid" | "inputname" => {
                insert_meta(&mut metadata, &key, val, limits)?;
            }
            _ => {}
        }
    }

    if !saw_xtek_header {
        return Err(CtIoError::FormatUnknown { format: FORMAT_CT_XTEKCT });
    }
    let dims = [
        nx.ok_or(CtIoError::MissingField { format: FORMAT_CT_XTEKCT, field: "VoxelsX" })?,
        ny.ok_or(CtIoError::MissingField { format: FORMAT_CT_XTEKCT, field: "VoxelsY" })?,
        nz.ok_or(CtIoError::MissingField { format: FORMAT_CT_XTEKCT, field: "VoxelsZ" })?,
    ];
    let scale_m = unit.to_metres();
    let spacing_m = [
        dx.ok_or(CtIoError::MissingField { format: FORMAT_CT_XTEKCT, field: "VoxelSizeX" })? * scale_m,
        dy.ok_or(CtIoError::MissingField { format: FORMAT_CT_XTEKCT, field: "VoxelSizeY" })? * scale_m,
        dz.ok_or(CtIoError::MissingField { format: FORMAT_CT_XTEKCT, field: "VoxelSizeZ" })? * scale_m,
    ];
    let origin_m = [ox * scale_m, oy * scale_m, oz * scale_m];

    let sample_type = match (data_type_hint.as_deref(), bits_per_voxel) {
        (None | Some("uint" | "unsigned" | "uint8"), 8) => SampleType::U8,
        (None | Some("uint" | "unsigned" | "uint16"), 16) => SampleType::U16,
        (None | Some("float" | "float32" | "f32"), 32) => SampleType::F32,
        (Some("int" | "signed" | "int16"), 16) => SampleType::I16,
        (Some("uint" | "unsigned" | "uint32"), 32) => SampleType::U32,
        (Some("float" | "double" | "f64"), 64) => SampleType::F64,
        _ => {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_XTEKCT,
                field: "BitsPerVoxel",
                detail: "unsupported BitsPerVoxel/DataType combination",
            });
        }
    };

    let values =
        decode_raw_voxels(FORMAT_CT_XTEKCT, raw_bytes, skip_header, dims, sample_type, byte_order, 1.0, 0.0, limits)?;
    let grid = VoxelGrid::new(frame, dims, origin_m, spacing_m, values, Some(limits.max_voxels))?;
    let grid_digest = grid.canonical_digest();
    let source_digest = digest_sources(FORMAT_CT_XTEKCT, &[xtekct_bytes, raw_bytes]);

    Ok(CtVolumeDocument {
        format_id: FORMAT_CT_XTEKCT,
        sample_type,
        byte_order,
        metadata,
        grid,
        source_digest,
        grid_digest,
    })
}
