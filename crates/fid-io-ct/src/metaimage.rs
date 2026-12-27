#![forbid(unsafe_code)]

//! Clean-room bounded MetaImage (`.mhd` + `.raw` and single-file `.mha`) 3D CT reader (`D0`).

use crate::common::{
    check_header_limit, decode_raw_voxels, digest_sources, insert_meta, parse_dims3, parse_f64_triple, parse_usize,
    ByteOrder, CtIoLimits, CtVolumeDocument, LengthUnit, SampleType,
};
use crate::error::CtIoError;
use fid_ct_voxel::VoxelGrid;
use fid_geo_types::FrameRef;
use std::collections::BTreeMap;

/// Registered format ID for MetaImage `.mhd`/`.mha` 3D CT volumes.
pub const FORMAT_CT_METAIMAGE: &str = "ct-metaimage";

/// Reads a single-file `.mha` (`ElementDataFile = LOCAL`, `detached_raw = None`) or split
/// `.mhd` + `.raw` (`detached_raw = Some(raw)`) into a validated `VoxelGrid`.
///
/// MetaImage physical coordinates (`ElementSpacing`, `Offset`) are specified in millimetres by
/// ITK/CT convention unless overridden via `ElementUnit`.
pub fn read_metaimage(
    bytes: &[u8],
    detached_raw: Option<&[u8]>,
    frame: FrameRef,
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    let mut object_is_image = false;
    let mut ndims: Option<usize> = None;
    let mut dims: Option<[usize; 3]> = None;
    let mut spacing_raw: Option<[f64; 3]> = None;
    let mut origin_raw = [0.0, 0.0, 0.0];
    let mut sample_type: Option<SampleType> = None;
    let mut byte_order = ByteOrder::Little;
    let mut header_size: usize = 0;
    let mut unit = LengthUnit::Millimetre;
    let mut data_file: Option<String> = None;
    let mut payload_offset: Option<usize> = None;
    let mut metadata = BTreeMap::new();

    // Scan header line-by-line within `limits.max_header_bytes` so inline binary `.mha` data
    // after `ElementDataFile = LOCAL\n` is never scanned past the header cap or forced through UTF-8!
    let mut pos = 0usize;
    let scan_cap = bytes.len().min(limits.max_header_bytes.saturating_add(1));
    while pos < bytes.len() {
        check_header_limit(pos, limits)?;
        let search_end = scan_cap.max(pos);
        let rel_nl = bytes[pos..search_end].iter().position(|&b| b == b'\n');
        let (line_end, next_pos) = match rel_nl {
            Some(rel) => (pos + rel, pos + rel + 1),
            None if search_end < bytes.len() => {
                return Err(CtIoError::BudgetExceeded {
                    needed: search_end as u64,
                    limit: limits.max_header_bytes as u64,
                });
            }
            None => (bytes.len(), bytes.len()),
        };
        check_header_limit(next_pos, limits)?;

        let line_bytes = &bytes[pos..line_end];
        let line_str = std::str::from_utf8(line_bytes).map_err(|_| CtIoError::InvalidField {
            format: FORMAT_CT_METAIMAGE,
            field: "header",
            detail: "header lines must be valid UTF-8",
        })?;
        let trimmed = line_str.trim();
        pos = next_pos;

        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k_raw, v_raw)) = trimmed.split_once('=') else {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_METAIMAGE,
                field: "header",
                detail: "expected 'Key = Value' line",
            });
        };
        let key = k_raw.trim().to_ascii_lowercase();
        let val = v_raw.trim();

        match key.as_str() {
            "objecttype" => {
                if !val.eq_ignore_ascii_case("image") {
                    return Err(CtIoError::InvalidField {
                        format: FORMAT_CT_METAIMAGE,
                        field: "ObjectType",
                        detail: "must be Image",
                    });
                }
                object_is_image = true;
            }
            "ndims" => ndims = Some(parse_usize(FORMAT_CT_METAIMAGE, "NDims", val)?),
            "dimsize" => dims = Some(parse_dims3(FORMAT_CT_METAIMAGE, "DimSize", val)?),
            "elementspacing" | "elementsize" => {
                spacing_raw = Some(parse_f64_triple(FORMAT_CT_METAIMAGE, "ElementSpacing", val)?);
            }
            "offset" | "position" | "origin" => {
                origin_raw = parse_f64_triple(FORMAT_CT_METAIMAGE, "Offset", val)?;
            }
            "transformmatrix" => {
                validate_identity_transform_matrix(val)?;
            }
            "elementtype" => sample_type = Some(parse_met_type(val)?),
            "elementbyteordermsb" | "binarydatabyteordermsb" => {
                byte_order = match val.to_ascii_lowercase().as_str() {
                    "false" | "0" => ByteOrder::Little,
                    "true" | "1" => ByteOrder::Big,
                    _ => {
                        return Err(CtIoError::InvalidField {
                            format: FORMAT_CT_METAIMAGE,
                            field: "ElementByteOrderMSB",
                            detail: "expected True or False",
                        });
                    }
                };
            }
            "binarydata" => {
                if val.eq_ignore_ascii_case("false") || val == "0" {
                    return Err(CtIoError::UnsupportedEncoding {
                        format: FORMAT_CT_METAIMAGE,
                        encoding: "ascii_metaimage",
                    });
                }
            }
            "compresseddata" => {
                if val.eq_ignore_ascii_case("true") || val == "1" {
                    return Err(CtIoError::UnsupportedEncoding { format: FORMAT_CT_METAIMAGE, encoding: "zlib" });
                }
            }
            "elementnumberofchannels" => {
                if parse_usize(FORMAT_CT_METAIMAGE, "ElementNumberOfChannels", val)? != 1 {
                    return Err(CtIoError::InvalidField {
                        format: FORMAT_CT_METAIMAGE,
                        field: "ElementNumberOfChannels",
                        detail: "scalar CT volumes require 1 channel",
                    });
                }
            }
            "headersize" => header_size = parse_usize(FORMAT_CT_METAIMAGE, "HeaderSize", val)?,
            "elementunit" | "unit" => {
                unit = LengthUnit::parse(val).ok_or(CtIoError::InvalidField {
                    format: FORMAT_CT_METAIMAGE,
                    field: "ElementUnit",
                    detail: "unrecognized length unit",
                })?;
            }
            "elementdatafile" => {
                data_file = Some(val.to_string());
                insert_meta(&mut metadata, "element_data_file", val, limits)?;
                if val.eq_ignore_ascii_case("local") {
                    payload_offset = Some(pos);
                    break;
                }
            }
            "anatomicalorientation" | "modality" | "comment" => {
                insert_meta(&mut metadata, &key, val, limits)?;
            }
            _ => {}
        }
    }

    if !object_is_image {
        return Err(CtIoError::FormatUnknown { format: FORMAT_CT_METAIMAGE });
    }
    if ndims != Some(3) {
        return Err(CtIoError::InvalidField { format: FORMAT_CT_METAIMAGE, field: "NDims", detail: "must be 3" });
    }
    let dims = dims.ok_or(CtIoError::MissingField { format: FORMAT_CT_METAIMAGE, field: "DimSize" })?;
    let spacing_raw =
        spacing_raw.ok_or(CtIoError::MissingField { format: FORMAT_CT_METAIMAGE, field: "ElementSpacing" })?;
    let sample_type =
        sample_type.ok_or(CtIoError::MissingField { format: FORMAT_CT_METAIMAGE, field: "ElementType" })?;
    let data_file =
        data_file.ok_or(CtIoError::MissingField { format: FORMAT_CT_METAIMAGE, field: "ElementDataFile" })?;

    let scale_m = unit.to_metres();
    let spacing_m = [spacing_raw[0] * scale_m, spacing_raw[1] * scale_m, spacing_raw[2] * scale_m];
    let origin_m = [origin_raw[0] * scale_m, origin_raw[1] * scale_m, origin_raw[2] * scale_m];

    let is_local = data_file.eq_ignore_ascii_case("local");
    let raw_payload = if is_local {
        let off = payload_offset.ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        &bytes[off..]
    } else {
        detached_raw.ok_or(CtIoError::MissingField { format: FORMAT_CT_METAIMAGE, field: "detached_raw" })?
    };

    let values = decode_raw_voxels(
        FORMAT_CT_METAIMAGE,
        raw_payload,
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
    let source_digest = match detached_raw {
        Some(raw) if !is_local => digest_sources(FORMAT_CT_METAIMAGE, &[bytes, raw]),
        _ => digest_sources(FORMAT_CT_METAIMAGE, &[bytes]),
    };

    Ok(CtVolumeDocument {
        format_id: FORMAT_CT_METAIMAGE,
        sample_type,
        byte_order,
        metadata,
        grid,
        source_digest,
        grid_digest,
    })
}

fn parse_met_type(val: &str) -> Result<SampleType, CtIoError> {
    match val.to_ascii_uppercase().as_str() {
        "MET_UCHAR" => Ok(SampleType::U8),
        "MET_CHAR" => Ok(SampleType::I8),
        "MET_USHORT" => Ok(SampleType::U16),
        "MET_SHORT" => Ok(SampleType::I16),
        "MET_UINT" => Ok(SampleType::U32),
        "MET_INT" => Ok(SampleType::I32),
        "MET_FLOAT" => Ok(SampleType::F32),
        "MET_DOUBLE" => Ok(SampleType::F64),
        _ => Err(CtIoError::InvalidField {
            format: FORMAT_CT_METAIMAGE,
            field: "ElementType",
            detail: "unsupported MET_* scalar type",
        }),
    }
}

fn validate_identity_transform_matrix(val: &str) -> Result<(), CtIoError> {
    const IDENTITY: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    let mut vals = [0.0; 9];
    let mut count = 0usize;
    for tok in val.split_whitespace() {
        if count >= 9 {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_METAIMAGE,
                field: "TransformMatrix",
                detail: "expected 9 entries for 3x3 TransformMatrix",
            });
        }
        let v = tok.parse::<f64>().map_err(|_| CtIoError::InvalidField {
            format: FORMAT_CT_METAIMAGE,
            field: "TransformMatrix",
            detail: "invalid float entry",
        })?;
        if !v.is_finite() {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_METAIMAGE,
                field: "TransformMatrix",
                detail: "must be finite",
            });
        }
        vals[count] = v;
        count += 1;
    }
    if count != 9 || vals != IDENTITY {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_METAIMAGE,
            field: "TransformMatrix",
            detail: "only axis-aligned identity TransformMatrix is supported",
        });
    }
    Ok(())
}
