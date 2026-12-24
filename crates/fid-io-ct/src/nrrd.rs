#![forbid(unsafe_code)]

//! Clean-room bounded NRRD (`NRRD0001`..`NRRD0005`) 3D CT volume reader (`D0`).
//!
//! Supports inline `.nrrd` and detached `.nhdr` + raw payload, both `encoding: raw` and
//! `encoding: ascii`, `spacings` or axis-aligned `space directions`, `space origin`, and
//! `space units`. Rejects sheared/rotated non-axis-aligned grids and compressed encodings
//! fail-closed.

use crate::common::{
    check_header_limit, checked_voxel_count, decode_raw_voxels, digest_sources, insert_meta, parse_dims3,
    parse_f64_triple, parse_usize, ByteOrder, CtIoLimits, CtVolumeDocument, LengthUnit, SampleType,
};
use crate::error::CtIoError;
use fid_ct_voxel::VoxelGrid;
use fid_geo_types::FrameRef;
use std::collections::BTreeMap;

/// Registered format ID for NRRD 3D CT volumes.
pub const FORMAT_CT_NRRD: &str = "ct-nrrd";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NrrdEncoding {
    Raw,
    Ascii,
}

/// Reads an inline `.nrrd` (with `detached_raw = None`) or detached `.nhdr` + `.raw`
/// (`detached_raw = Some(raw)`) into a validated `VoxelGrid`.
pub fn read_nrrd(
    bytes: &[u8],
    detached_raw: Option<&[u8]>,
    frame: FrameRef,
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    if !bytes.starts_with(b"NRRD000") || bytes.len() < 8 || !matches!(bytes[7], b'1'..=b'5') {
        return Err(CtIoError::FormatUnknown { format: FORMAT_CT_NRRD });
    }

    let (header_slice, inline_payload) = split_nrrd_header(bytes, limits)?;
    let header_text = std::str::from_utf8(header_slice).map_err(|_| CtIoError::InvalidField {
        format: FORMAT_CT_NRRD,
        field: "header",
        detail: "must be valid UTF-8",
    })?;

    let mut sample_type: Option<SampleType> = None;
    let mut dimension: Option<usize> = None;
    let mut sizes: Option<[usize; 3]> = None;
    let mut spacings: Option<[f64; 3]> = None;
    let mut space_dirs: Option<[f64; 3]> = None;
    let mut origin_raw = [0.0, 0.0, 0.0];
    let mut units = [LengthUnit::Millimetre; 3];
    let mut byte_order: Option<ByteOrder> = None;
    let mut encoding: Option<NrrdEncoding> = None;
    let mut byte_skip: usize = 0;
    let mut has_data_file = false;
    let mut metadata = BTreeMap::new();

    for (line_idx, raw_line) in header_text.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line_idx == 0 {
            let b = line.as_bytes();
            if b.len() != 8 || !b.starts_with(b"NRRD000") || !matches!(b[7], b'1'..=b'5') {
                return Err(CtIoError::FormatUnknown { format: FORMAT_CT_NRRD });
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k_raw, v_raw)) = trimmed.split_once(":=") {
            insert_meta(&mut metadata, k_raw.trim(), v_raw.trim(), limits)?;
            continue;
        }
        let Some((k_raw, v_raw)) = trimmed.split_once(':') else {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_NRRD,
                field: "header",
                detail: "expected 'field: value' or 'key:=value' line",
            });
        };
        let key = k_raw.trim().to_ascii_lowercase();
        let val = v_raw.trim();
        match key.as_str() {
            "type" => sample_type = Some(parse_nrrd_type(val)?),
            "dimension" => dimension = Some(parse_usize(FORMAT_CT_NRRD, "dimension", val)?),
            "sizes" => sizes = Some(parse_dims3(FORMAT_CT_NRRD, "sizes", val)?),
            "spacings" => spacings = Some(parse_f64_triple(FORMAT_CT_NRRD, "spacings", val)?),
            "space directions" => space_dirs = Some(parse_axis_aligned_space_dirs(val)?),
            "space origin" => origin_raw = parse_nrrd_vec3(val, "space origin")?,
            "space units" => units = parse_nrrd_units(val)?,
            "endian" => {
                byte_order = Some(match val.to_ascii_lowercase().as_str() {
                    "little" => ByteOrder::Little,
                    "big" => ByteOrder::Big,
                    _ => {
                        return Err(CtIoError::InvalidField {
                            format: FORMAT_CT_NRRD,
                            field: "endian",
                            detail: "expected little or big",
                        });
                    }
                });
            }
            "encoding" => {
                encoding = Some(match val.to_ascii_lowercase().as_str() {
                    "raw" => NrrdEncoding::Raw,
                    "ascii" | "txt" | "text" => NrrdEncoding::Ascii,
                    "gzip" | "gz" => {
                        return Err(CtIoError::UnsupportedEncoding { format: FORMAT_CT_NRRD, encoding: "gzip" });
                    }
                    "bzip2" | "bz2" => {
                        return Err(CtIoError::UnsupportedEncoding { format: FORMAT_CT_NRRD, encoding: "bzip2" });
                    }
                    _ => {
                        return Err(CtIoError::UnsupportedEncoding { format: FORMAT_CT_NRRD, encoding: "unknown" });
                    }
                });
            }
            "byte skip" => {
                if val.starts_with('-') {
                    return Err(CtIoError::InvalidField {
                        format: FORMAT_CT_NRRD,
                        field: "byte skip",
                        detail: "negative byte skip is not supported",
                    });
                }
                byte_skip = parse_usize(FORMAT_CT_NRRD, "byte skip", val)?;
            }
            "data file" | "datafile" => {
                has_data_file = true;
                insert_meta(&mut metadata, "data_file", val, limits)?;
            }
            "space" | "content" | "kinds" => {
                insert_meta(&mut metadata, &key, val, limits)?;
            }
            _ => {}
        }
    }

    if dimension != Some(3) {
        return Err(CtIoError::InvalidField { format: FORMAT_CT_NRRD, field: "dimension", detail: "must be 3" });
    }
    let sample_type = sample_type.ok_or(CtIoError::MissingField { format: FORMAT_CT_NRRD, field: "type" })?;
    let dims = sizes.ok_or(CtIoError::MissingField { format: FORMAT_CT_NRRD, field: "sizes" })?;
    let encoding = encoding.ok_or(CtIoError::MissingField { format: FORMAT_CT_NRRD, field: "encoding" })?;
    let byte_order = match byte_order {
        Some(bo) => bo,
        None if sample_type.byte_width() == 1 || encoding == NrrdEncoding::Ascii => ByteOrder::Little,
        None => return Err(CtIoError::MissingField { format: FORMAT_CT_NRRD, field: "endian" }),
    };

    let spacing_raw = space_dirs
        .or(spacings)
        .ok_or(CtIoError::MissingField { format: FORMAT_CT_NRRD, field: "spacings or space directions" })?;
    let spacing_m = [
        spacing_raw[0] * units[0].to_metres(),
        spacing_raw[1] * units[1].to_metres(),
        spacing_raw[2] * units[2].to_metres(),
    ];
    let origin_m = [
        origin_raw[0] * units[0].to_metres(),
        origin_raw[1] * units[1].to_metres(),
        origin_raw[2] * units[2].to_metres(),
    ];

    let payload = if has_data_file {
        detached_raw.ok_or(CtIoError::MissingField { format: FORMAT_CT_NRRD, field: "detached_raw" })?
    } else {
        inline_payload.ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?
    };

    let values = match encoding {
        NrrdEncoding::Raw => {
            decode_raw_voxels(FORMAT_CT_NRRD, payload, byte_skip, dims, sample_type, byte_order, 1.0, 0.0, limits)?
        }
        NrrdEncoding::Ascii => decode_ascii_voxels(payload, byte_skip, dims, limits)?,
    };

    let grid = VoxelGrid::new(frame, dims, origin_m, spacing_m, values, Some(limits.max_voxels))?;
    let grid_digest = grid.canonical_digest();
    let source_digest = match detached_raw {
        Some(raw) if has_data_file => digest_sources(FORMAT_CT_NRRD, &[bytes, raw]),
        _ => digest_sources(FORMAT_CT_NRRD, &[bytes]),
    };

    Ok(CtVolumeDocument {
        format_id: FORMAT_CT_NRRD,
        sample_type,
        byte_order,
        metadata,
        grid,
        source_digest,
        grid_digest,
    })
}

fn split_nrrd_header<'a>(bytes: &'a [u8], limits: &CtIoLimits) -> Result<(&'a [u8], Option<&'a [u8]>), CtIoError> {
    let scan_end = bytes.len().min(limits.max_header_bytes.saturating_add(4));
    let head = &bytes[..scan_end];
    let mut i = 0usize;
    while i < head.len() {
        if i + 1 < head.len() && head[i] == b'\n' && head[i + 1] == b'\n' {
            check_header_limit(i, limits)?;
            return Ok((&bytes[..i], Some(&bytes[i + 2..])));
        }
        if i + 3 < head.len()
            && head[i] == b'\r'
            && head[i + 1] == b'\n'
            && head[i + 2] == b'\r'
            && head[i + 3] == b'\n'
        {
            check_header_limit(i, limits)?;
            return Ok((&bytes[..i], Some(&bytes[i + 4..])));
        }
        i += 1;
    }
    check_header_limit(bytes.len(), limits)?;
    Ok((bytes, None))
}

fn parse_nrrd_type(s: &str) -> Result<SampleType, CtIoError> {
    match s.to_ascii_lowercase().as_str() {
        "uchar" | "unsigned char" | "uint8" | "uint8_t" => Ok(SampleType::U8),
        "signed char" | "int8" | "int8_t" => Ok(SampleType::I8),
        "ushort" | "unsigned short" | "unsigned short int" | "uint16" | "uint16_t" => Ok(SampleType::U16),
        "short" | "short int" | "signed short" | "signed short int" | "int16" | "int16_t" => Ok(SampleType::I16),
        "uint" | "unsigned int" | "uint32" | "uint32_t" => Ok(SampleType::U32),
        "int" | "signed int" | "int32" | "int32_t" => Ok(SampleType::I32),
        "float" => Ok(SampleType::F32),
        "double" => Ok(SampleType::F64),
        _ => Err(CtIoError::InvalidField { format: FORMAT_CT_NRRD, field: "type", detail: "unsupported scalar type" }),
    }
}

fn parse_nrrd_vec3(s: &str, field: &'static str) -> Result<[f64; 3], CtIoError> {
    let inner = s.trim().strip_prefix('(').and_then(|t| t.strip_suffix(')')).ok_or(CtIoError::InvalidField {
        format: FORMAT_CT_NRRD,
        field,
        detail: "expected '(x,y,z)' vector",
    })?;
    let mut parts = inner.split(',');
    let mut out = [0.0; 3];
    for slot in &mut out {
        let tok = parts.next().ok_or(CtIoError::InvalidField {
            format: FORMAT_CT_NRRD,
            field,
            detail: "expected 3 comma-separated components",
        })?;
        let v = tok.trim().parse::<f64>().map_err(|_| CtIoError::InvalidField {
            format: FORMAT_CT_NRRD,
            field,
            detail: "invalid float component",
        })?;
        if !v.is_finite() {
            return Err(CtIoError::InvalidField { format: FORMAT_CT_NRRD, field, detail: "must be finite" });
        }
        *slot = v;
    }
    if parts.next().is_some() {
        return Err(CtIoError::InvalidField { format: FORMAT_CT_NRRD, field, detail: "expected exactly 3 components" });
    }
    Ok(out)
}

fn parse_axis_aligned_space_dirs(s: &str) -> Result<[f64; 3], CtIoError> {
    let mut vecs = [[0.0; 3]; 3];
    let mut count = 0usize;
    let mut rest = s.trim();
    while !rest.is_empty() {
        if count >= 3 || !rest.starts_with('(') {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_NRRD,
                field: "space directions",
                detail: "expected exactly 3 '(x,y,z)' direction vectors",
            });
        }
        let Some(end) = rest.find(')') else {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_NRRD,
                field: "space directions",
                detail: "unclosed '(' in vector",
            });
        };
        vecs[count] = parse_nrrd_vec3(&rest[..=end], "space directions")?;
        count += 1;
        rest = rest[end + 1..].trim();
    }
    if count != 3 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_NRRD,
            field: "space directions",
            detail: "expected 3 direction vectors",
        });
    }
    // Fail closed if non-axis-aligned / sheared or negative-axis: VoxelGrid is strictly positive axis-aligned.
    let diag_only = vecs[0][0] > 0.0
        && vecs[0][1] == 0.0
        && vecs[0][2] == 0.0
        && vecs[1][0] == 0.0
        && vecs[1][1] > 0.0
        && vecs[1][2] == 0.0
        && vecs[2][0] == 0.0
        && vecs[2][1] == 0.0
        && vecs[2][2] > 0.0;
    if !diag_only {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_NRRD,
            field: "space directions",
            detail: "only positive axis-aligned diagonal space directions are supported",
        });
    }
    Ok([vecs[0][0], vecs[1][1], vecs[2][2]])
}

fn parse_nrrd_units(s: &str) -> Result<[LengthUnit; 3], CtIoError> {
    let mut out = [LengthUnit::Millimetre; 3];
    let mut count = 0usize;
    for tok in s.split_whitespace() {
        if count >= 3 {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_NRRD,
                field: "space units",
                detail: "expected 3 unit tokens",
            });
        }
        out[count] = LengthUnit::parse(tok).ok_or(CtIoError::InvalidField {
            format: FORMAT_CT_NRRD,
            field: "space units",
            detail: "unrecognized unit token",
        })?;
        count += 1;
    }
    if count != 3 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_NRRD,
            field: "space units",
            detail: "expected 3 unit tokens",
        });
    }
    Ok(out)
}

fn decode_ascii_voxels(
    payload: &[u8],
    skip_bytes: usize,
    dims: [usize; 3],
    limits: &CtIoLimits,
) -> Result<Vec<f64>, CtIoError> {
    if (payload.len() as u64) > limits.max_raw_bytes {
        return Err(CtIoError::BudgetExceeded { needed: payload.len() as u64, limit: limits.max_raw_bytes });
    }
    if skip_bytes > payload.len() {
        return Err(CtIoError::Truncated { at: payload.len() as u64 });
    }
    let total = checked_voxel_count(FORMAT_CT_NRRD, dims, limits)?;
    let text = std::str::from_utf8(&payload[skip_bytes..]).map_err(|_| CtIoError::InvalidField {
        format: FORMAT_CT_NRRD,
        field: "ascii_payload",
        detail: "must be valid UTF-8",
    })?;
    let mut out = Vec::new();
    out.try_reserve_exact(total).map_err(|_| CtIoError::AllocationFailed)?;
    for tok in text.split_whitespace() {
        if out.len() >= total {
            return Err(CtIoError::LengthMismatch { expected: total as u64, found: (out.len() as u64) + 1 });
        }
        let v = tok.parse::<f64>().map_err(|_| CtIoError::InvalidField {
            format: FORMAT_CT_NRRD,
            field: "ascii_payload",
            detail: "invalid numeric token",
        })?;
        if !v.is_finite() {
            return Err(CtIoError::NonFiniteVoxel { index: out.len() });
        }
        out.push(v);
    }
    if out.len() != total {
        return Err(CtIoError::LengthMismatch { expected: total as u64, found: out.len() as u64 });
    }
    Ok(out)
}
