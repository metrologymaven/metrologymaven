#![forbid(unsafe_code)]

//! Clean-room bounded DICONDE / ASTM E2339 (`.dcm`) industrial CT reader (`D0`).
//!
//! Supports standard Part-10 files (128-byte preamble + `"DICM"` magic) across uncompressed
//! Transfer Syntaxes:
//! - `1.2.840.10008.1.2` (Implicit VR Little-Endian)
//! - `1.2.840.10008.1.2.1` (Explicit VR Little-Endian)
//! - `1.2.840.10008.1.2.2` (Explicit VR Big-Endian)
//!
//! Handles both multi-frame 3D DICONDE volumes (`read_diconde`) and multi-slice 2D stacks
//! (`read_diconde_stack`), applying `RescaleSlope` and `RescaleIntercept` and rejecting
//! compressed/encapsulated transfer syntaxes fail-closed.

use crate::common::{
    checked_voxel_count, decode_voxel_slice, digest_sources, insert_meta, ByteOrder, CtIoLimits, CtVolumeDocument,
    SampleType,
};
use crate::error::CtIoError;
use fid_ct_voxel::VoxelGrid;
use fid_geo_types::FrameRef;
use fid_io_reg::UntrustedText;
use std::collections::BTreeMap;

/// Registered format ID for DICONDE / ASTM E2339 CT volumes.
pub const FORMAT_CT_DICONDE: &str = "ct-diconde";

const MAX_DICONDE_TAGS: usize = 4_096;
const TS_IMPLICIT_LE: &str = "1.2.840.10008.1.2";
const TS_EXPLICIT_LE: &str = "1.2.840.10008.1.2.1";
const TS_EXPLICIT_BE: &str = "1.2.840.10008.1.2.2";

#[derive(Debug, Clone)]
struct ParsedDicondeSlice<'a> {
    nx: usize,
    ny: usize,
    frames: usize,
    dx_m: f64,
    dy_m: f64,
    dz_m: Option<f64>,
    origin_m: Option<[f64; 3]>,
    sample_type: SampleType,
    byte_order: ByteOrder,
    rescale_slope: f64,
    rescale_intercept: f64,
    pixel_data: &'a [u8],
    metadata: BTreeMap<UntrustedText, UntrustedText>,
}

/// Reads a single multi-frame 3D DICONDE / ASTM E2339 `.dcm` file (`NumberOfFrames >= 2`)
/// into a validated `VoxelGrid`.
pub fn read_diconde(bytes: &[u8], frame: FrameRef, limits: &CtIoLimits) -> Result<CtVolumeDocument, CtIoError> {
    if (bytes.len() as u64) > limits.max_raw_bytes {
        return Err(CtIoError::BudgetExceeded { needed: bytes.len() as u64, limit: limits.max_raw_bytes });
    }
    let parsed = parse_diconde_object(bytes, limits)?;
    if parsed.frames < 2 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_DICONDE,
            field: "NumberOfFrames",
            detail: "3D multi-frame DICONDE requires at least 2 frames (use read_diconde_stack for 2D slices)",
        });
    }
    let dz_m = parsed
        .dz_m
        .ok_or(CtIoError::MissingField { format: FORMAT_CT_DICONDE, field: "SliceThickness/SpacingBetweenSlices" })?;
    let dims = [parsed.nx, parsed.ny, parsed.frames];
    let total = checked_voxel_count(FORMAT_CT_DICONDE, dims, limits)?;
    let values = decode_voxel_slice(
        parsed.pixel_data,
        total,
        parsed.sample_type,
        parsed.byte_order,
        parsed.rescale_slope,
        parsed.rescale_intercept,
    )?;
    let origin_m = parsed.origin_m.unwrap_or([0.0, 0.0, 0.0]);
    let spacing_m = [parsed.dx_m, parsed.dy_m, dz_m];
    let grid = VoxelGrid::new(frame, dims, origin_m, spacing_m, values, Some(limits.max_voxels))?;
    let grid_digest = grid.canonical_digest();
    let source_digest = digest_sources(FORMAT_CT_DICONDE, &[bytes]);

    Ok(CtVolumeDocument {
        format_id: FORMAT_CT_DICONDE,
        sample_type: parsed.sample_type,
        byte_order: parsed.byte_order,
        metadata: parsed.metadata,
        grid,
        source_digest,
        grid_digest,
    })
}

/// Reads a stack of 2D single-frame DICONDE `.dcm` slices (`slices.len() >= 2`) into a single
/// 3D `VoxelGrid`. When every slice declares `ImagePositionPatient`, slices are sorted
/// deterministically by ascending Z and verified to have strictly increasing uniform Z spacing.
pub fn read_diconde_stack(
    slices: &[&[u8]],
    fallback_z_spacing_m: Option<f64>,
    frame: FrameRef,
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    if slices.len() < 2 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_DICONDE,
            field: "slices",
            detail: "3D DICONDE stack requires at least 2 slices",
        });
    }
    if slices.len() > limits.max_slices {
        return Err(CtIoError::BudgetExceeded { needed: slices.len() as u64, limit: limits.max_slices as u64 });
    }
    let mut total_bytes = 0u64;
    for s in slices {
        total_bytes = total_bytes.saturating_add(s.len() as u64);
        if total_bytes > limits.max_raw_bytes {
            return Err(CtIoError::BudgetExceeded { needed: total_bytes, limit: limits.max_raw_bytes });
        }
    }

    let mut parsed_slices = Vec::new();
    parsed_slices.try_reserve_exact(slices.len()).map_err(|_| CtIoError::AllocationFailed)?;
    for (idx, s) in slices.iter().enumerate() {
        let p = parse_diconde_object(s, limits)?;
        if p.frames != 1 {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_DICONDE,
                field: "NumberOfFrames",
                detail: "slice stack entries must be single-frame 2D slices",
            });
        }
        parsed_slices.push((idx, p));
    }

    let all_have_z = parsed_slices.iter().all(|(_, p)| p.origin_m.is_some());
    if all_have_z {
        parsed_slices.sort_by(|(ia, pa), (ib, pb)| {
            let za = pa.origin_m.map_or(0.0, |o| o[2]);
            let zb = pb.origin_m.map_or(0.0, |o| o[2]);
            za.total_cmp(&zb).then_with(|| ia.cmp(ib))
        });
    }

    let first = &parsed_slices[0].1;
    let nx = first.nx;
    let ny = first.ny;
    let dx_m = first.dx_m;
    let dy_m = first.dy_m;
    let sample_type = first.sample_type;
    let byte_order = first.byte_order;
    let origin_m = first.origin_m.unwrap_or([0.0, 0.0, 0.0]);

    for (_, p) in &parsed_slices[1..] {
        if p.nx != nx || p.ny != ny {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_DICONDE,
                field: "dims",
                detail: "all slices in a DICONDE stack must share identical Rows and Columns",
            });
        }
        if (p.dx_m - dx_m).abs() > 1e-12 || (p.dy_m - dy_m).abs() > 1e-12 {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_DICONDE,
                field: "PixelSpacing",
                detail: "all slices in a DICONDE stack must share identical PixelSpacing",
            });
        }
    }

    let inferred_dz = if all_have_z {
        let z0 = parsed_slices[0].1.origin_m.map_or(0.0, |o| o[2]);
        let z1 = parsed_slices[1].1.origin_m.map_or(0.0, |o| o[2]);
        let dz = z1 - z0;
        if !(dz.is_finite() && dz > 0.0) {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_DICONDE,
                field: "ImagePositionPatient",
                detail: "slice Z positions must be strictly increasing",
            });
        }
        let tol = dz * 1e-6 + 1e-12;
        for w in parsed_slices.windows(2) {
            let za = w[0].1.origin_m.map_or(0.0, |o| o[2]);
            let zb = w[1].1.origin_m.map_or(0.0, |o| o[2]);
            let step = zb - za;
            if !(step.is_finite() && step > 0.0 && (step - dz).abs() <= tol) {
                return Err(CtIoError::InvalidField {
                    format: FORMAT_CT_DICONDE,
                    field: "ImagePositionPatient",
                    detail: "DICONDE slice stack Z spacing must be strictly increasing and uniform",
                });
            }
        }
        Some(dz)
    } else {
        None
    };
    let dz_m = inferred_dz
        .or(first.dz_m)
        .or(fallback_z_spacing_m)
        .ok_or(CtIoError::MissingField { format: FORMAT_CT_DICONDE, field: "SliceThickness" })?;

    let dims = [nx, ny, parsed_slices.len()];
    let total = checked_voxel_count(FORMAT_CT_DICONDE, dims, limits)?;
    let slice_voxels = nx.checked_mul(ny).ok_or(CtIoError::AllocationFailed)?;

    let mut values = Vec::new();
    values.try_reserve_exact(total).map_err(|_| CtIoError::AllocationFailed)?;
    for (_, p) in &parsed_slices {
        let slice_vals = decode_voxel_slice(
            p.pixel_data,
            slice_voxels,
            p.sample_type,
            p.byte_order,
            p.rescale_slope,
            p.rescale_intercept,
        )?;
        values.extend_from_slice(&slice_vals);
    }

    let grid = VoxelGrid::new(frame, dims, origin_m, [dx_m, dy_m, dz_m], values, Some(limits.max_voxels))?;
    let grid_digest = grid.canonical_digest();
    let ordered_raw: Vec<&[u8]> = parsed_slices.iter().map(|(i, _)| slices[*i]).collect();
    let source_digest = digest_sources(FORMAT_CT_DICONDE, &ordered_raw);

    Ok(CtVolumeDocument {
        format_id: FORMAT_CT_DICONDE,
        sample_type,
        byte_order,
        metadata: first.metadata.clone(),
        grid,
        source_digest,
        grid_digest,
    })
}

fn parse_diconde_object<'a>(bytes: &'a [u8], limits: &CtIoLimits) -> Result<ParsedDicondeSlice<'a>, CtIoError> {
    if bytes.len() < 132 || &bytes[128..132] != b"DICM" {
        return Err(CtIoError::FormatUnknown { format: FORMAT_CT_DICONDE });
    }

    let mut pos = 132usize;
    let mut in_meta_group = true;
    let mut explicit_vr = true;
    let mut byte_order = ByteOrder::Little;
    let mut ts_uid: Option<String> = None;

    let mut samples_per_pixel: u16 = 1;
    let mut frames: usize = 1;
    let mut rows: Option<usize> = None;
    let mut cols: Option<usize> = None;
    let mut dx_m: Option<f64> = None;
    let mut dy_m: Option<f64> = None;
    let mut slice_thickness_m: Option<f64> = None;
    let mut spacing_between_m: Option<f64> = None;
    let mut origin_m: Option<[f64; 3]> = None;
    let mut bits_allocated: Option<u16> = None;
    let mut pixel_rep: u16 = 0;
    let mut rescale_intercept = 0.0;
    let mut rescale_slope = 1.0;
    let mut pixel_data: Option<&'a [u8]> = None;
    let mut metadata = BTreeMap::new();

    let mut tag_count = 0usize;
    while pos < bytes.len() {
        tag_count += 1;
        if tag_count > MAX_DICONDE_TAGS {
            return Err(CtIoError::BudgetExceeded { needed: tag_count as u64, limit: MAX_DICONDE_TAGS as u64 });
        }
        let header_end = pos.checked_add(4).ok_or(CtIoError::Truncated { at: pos as u64 })?;
        if header_end > bytes.len() {
            return Err(CtIoError::Truncated { at: pos as u64 });
        }
        // Group 0002 (File Meta Information) is ALWAYS Explicit VR Little-Endian per DICOM PS3.10.
        // Once we leave group 0002, never flip back (e.g. a BE dataset group 0x0200 starts with `02 00`).
        if in_meta_group {
            let peek_group_le = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
            if peek_group_le != 0x0002 {
                in_meta_group = false;
            }
        }
        let tag_bo = if in_meta_group { ByteOrder::Little } else { byte_order };
        let tag_explicit = if in_meta_group { true } else { explicit_vr };

        let group = read_u16(bytes, pos, tag_bo)?;
        let elem = read_u16(bytes, pos + 2, tag_bo)?;
        pos = header_end;

        let val_len: u32 = if tag_explicit {
            let vr_end = pos.checked_add(2).ok_or(CtIoError::Truncated { at: pos as u64 })?;
            if vr_end > bytes.len() {
                return Err(CtIoError::Truncated { at: pos as u64 });
            }
            let vr = [bytes[pos], bytes[pos + 1]];
            pos = vr_end;
            if is_long_vr(vr) {
                let long_end = pos.checked_add(6).ok_or(CtIoError::Truncated { at: pos as u64 })?;
                if long_end > bytes.len() {
                    return Err(CtIoError::Truncated { at: pos as u64 });
                }
                let len = read_u32(bytes, pos + 2, tag_bo)?;
                pos = long_end;
                len
            } else {
                let short_end = pos.checked_add(2).ok_or(CtIoError::Truncated { at: pos as u64 })?;
                if short_end > bytes.len() {
                    return Err(CtIoError::Truncated { at: pos as u64 });
                }
                let len = u32::from(read_u16(bytes, pos, tag_bo)?);
                pos = short_end;
                len
            }
        } else {
            let imp_end = pos.checked_add(4).ok_or(CtIoError::Truncated { at: pos as u64 })?;
            if imp_end > bytes.len() {
                return Err(CtIoError::Truncated { at: pos as u64 });
            }
            let len = read_u32(bytes, pos, tag_bo)?;
            pos = imp_end;
            len
        };

        if val_len == 0xFFFF_FFFF {
            if (group, elem) == (0x7FE0, 0x0010) {
                return Err(CtIoError::UnsupportedEncoding {
                    format: FORMAT_CT_DICONDE,
                    encoding: "encapsulated_pixel_data",
                });
            }
            return Err(CtIoError::UnsupportedEncoding {
                format: FORMAT_CT_DICONDE,
                encoding: "undefined_length_sequence",
            });
        }
        let len_usize = usize::try_from(val_len).map_err(|_| CtIoError::Truncated { at: bytes.len() as u64 })?;
        let end = pos.checked_add(len_usize).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        if end > bytes.len() {
            return Err(CtIoError::Truncated { at: bytes.len() as u64 });
        }
        let val_bytes = &bytes[pos..end];
        pos = end;

        match (group, elem) {
            (0x0002, 0x0010) => {
                let uid = trim_dicom_str(val_bytes)?;
                match uid {
                    TS_IMPLICIT_LE => {
                        explicit_vr = false;
                        byte_order = ByteOrder::Little;
                    }
                    TS_EXPLICIT_LE => {
                        explicit_vr = true;
                        byte_order = ByteOrder::Little;
                    }
                    TS_EXPLICIT_BE => {
                        explicit_vr = true;
                        byte_order = ByteOrder::Big;
                    }
                    _ => {
                        return Err(CtIoError::UnsupportedEncoding {
                            format: FORMAT_CT_DICONDE,
                            encoding: "compressed_transfer_syntax",
                        });
                    }
                }
                ts_uid = Some(uid.to_string());
                insert_meta(&mut metadata, "transfer_syntax_uid", uid, limits)?;
            }
            (0x0008, 0x0070) => {
                insert_meta(&mut metadata, "manufacturer", trim_dicom_str(val_bytes)?, limits)?;
            }
            (0x0010, 0x0010) => {
                insert_meta(&mut metadata, "component_name", trim_dicom_str(val_bytes)?, limits)?;
            }
            (0x0018, 0x0050) => {
                let mm = parse_ds_single(val_bytes, "SliceThickness")?;
                slice_thickness_m = Some(mm * 0.001);
            }
            (0x0018, 0x0088) => {
                let mm = parse_ds_single(val_bytes, "SpacingBetweenSlices")?;
                spacing_between_m = Some(mm * 0.001);
            }
            (0x0020, 0x0032) => {
                let s = trim_dicom_str(val_bytes)?;
                let vals: [f64; 3] = parse_ds_fixed(s, "ImagePositionPatient")?;
                origin_m = Some([vals[0] * 0.001, vals[1] * 0.001, vals[2] * 0.001]);
            }
            (0x0028, 0x0002) => {
                samples_per_pixel = read_u16_exact(val_bytes, tag_bo, "SamplesPerPixel")?;
            }
            (0x0028, 0x0008) => {
                let s = trim_dicom_str(val_bytes)?;
                frames = s.parse::<usize>().map_err(|_| CtIoError::InvalidField {
                    format: FORMAT_CT_DICONDE,
                    field: "NumberOfFrames",
                    detail: "invalid integer string",
                })?;
            }
            (0x0028, 0x0010) => {
                rows = Some(usize::from(read_u16_exact(val_bytes, tag_bo, "Rows")?));
            }
            (0x0028, 0x0011) => {
                cols = Some(usize::from(read_u16_exact(val_bytes, tag_bo, "Columns")?));
            }
            (0x0028, 0x0030) => {
                let s = trim_dicom_str(val_bytes)?;
                let vals: [f64; 2] = parse_ds_fixed(s, "PixelSpacing")?;
                // DICOM PixelSpacing order is (RowSpacing \ ColumnSpacing) = (dy, dx) in mm!
                dy_m = Some(vals[0] * 0.001);
                dx_m = Some(vals[1] * 0.001);
            }
            (0x0028, 0x0100) => {
                bits_allocated = Some(read_u16_exact(val_bytes, tag_bo, "BitsAllocated")?);
            }
            (0x0028, 0x0103) => {
                pixel_rep = read_u16_exact(val_bytes, tag_bo, "PixelRepresentation")?;
            }
            (0x0028, 0x1052) => {
                rescale_intercept = parse_ds_single(val_bytes, "RescaleIntercept")?;
            }
            (0x0028, 0x1053) => {
                rescale_slope = parse_ds_single(val_bytes, "RescaleSlope")?;
            }
            (0x7FE0, 0x0010) => {
                pixel_data = Some(val_bytes);
                break;
            }
            _ => {}
        }
    }

    let _ = ts_uid;
    if samples_per_pixel != 1 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_DICONDE,
            field: "SamplesPerPixel",
            detail: "scalar CT requires SamplesPerPixel = 1",
        });
    }
    let ny = rows.ok_or(CtIoError::MissingField { format: FORMAT_CT_DICONDE, field: "Rows" })?;
    let nx = cols.ok_or(CtIoError::MissingField { format: FORMAT_CT_DICONDE, field: "Columns" })?;
    let dx_m = dx_m.ok_or(CtIoError::MissingField { format: FORMAT_CT_DICONDE, field: "PixelSpacing" })?;
    let dy_m = dy_m.ok_or(CtIoError::MissingField { format: FORMAT_CT_DICONDE, field: "PixelSpacing" })?;
    let bits = bits_allocated.ok_or(CtIoError::MissingField { format: FORMAT_CT_DICONDE, field: "BitsAllocated" })?;
    let pixel_data = pixel_data.ok_or(CtIoError::MissingField { format: FORMAT_CT_DICONDE, field: "PixelData" })?;

    let sample_type = match (bits, pixel_rep) {
        (8, 0) => SampleType::U8,
        (8, 1) => SampleType::I8,
        (16, 0) => SampleType::U16,
        (16, 1) => SampleType::I16,
        (32, 0) => SampleType::U32,
        (32, 1) => SampleType::I32,
        _ => {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_DICONDE,
                field: "BitsAllocated",
                detail: "supported BitsAllocated are 8, 16, or 32 with PixelRepresentation 0 or 1",
            });
        }
    };

    Ok(ParsedDicondeSlice {
        nx,
        ny,
        frames,
        dx_m,
        dy_m,
        dz_m: spacing_between_m.or(slice_thickness_m),
        origin_m,
        sample_type,
        byte_order,
        rescale_slope,
        rescale_intercept,
        pixel_data,
        metadata,
    })
}

#[inline]
fn is_long_vr(vr: [u8; 2]) -> bool {
    matches!(&vr, b"OB" | b"OD" | b"OF" | b"OL" | b"OV" | b"OW" | b"SQ" | b"SV" | b"UC" | b"UN" | b"UR" | b"UT" | b"UV")
}

#[inline]
fn read_u16(b: &[u8], off: usize, bo: ByteOrder) -> Result<u16, CtIoError> {
    let end = off.checked_add(2).ok_or(CtIoError::Truncated { at: b.len() as u64 })?;
    let slice = b.get(off..end).ok_or(CtIoError::Truncated { at: b.len() as u64 })?;
    let arr = [slice[0], slice[1]];
    Ok(match bo {
        ByteOrder::Little => u16::from_le_bytes(arr),
        ByteOrder::Big => u16::from_be_bytes(arr),
    })
}

#[inline]
fn read_u32(b: &[u8], off: usize, bo: ByteOrder) -> Result<u32, CtIoError> {
    let end = off.checked_add(4).ok_or(CtIoError::Truncated { at: b.len() as u64 })?;
    let slice = b.get(off..end).ok_or(CtIoError::Truncated { at: b.len() as u64 })?;
    let arr = [slice[0], slice[1], slice[2], slice[3]];
    Ok(match bo {
        ByteOrder::Little => u32::from_le_bytes(arr),
        ByteOrder::Big => u32::from_be_bytes(arr),
    })
}

fn read_u16_exact(b: &[u8], bo: ByteOrder, field: &'static str) -> Result<u16, CtIoError> {
    if b.len() != 2 {
        return Err(CtIoError::InvalidField { format: FORMAT_CT_DICONDE, field, detail: "expected 2-byte US tag" });
    }
    read_u16(b, 0, bo)
}

fn trim_dicom_str(b: &[u8]) -> Result<&str, CtIoError> {
    let s = std::str::from_utf8(b).map_err(|_| CtIoError::InvalidField {
        format: FORMAT_CT_DICONDE,
        field: "string_tag",
        detail: "invalid UTF-8 string tag",
    })?;
    Ok(s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace()))
}

fn parse_ds_single(b: &[u8], field: &'static str) -> Result<f64, CtIoError> {
    let s = trim_dicom_str(b)?;
    let v = s.parse::<f64>().map_err(|_| CtIoError::InvalidField {
        format: FORMAT_CT_DICONDE,
        field,
        detail: "invalid decimal string",
    })?;
    if !v.is_finite() {
        return Err(CtIoError::InvalidField { format: FORMAT_CT_DICONDE, field, detail: "must be finite" });
    }
    Ok(v)
}

/// Zero-allocation fixed-arity `\`-delimited DICOM DS parser (fails immediately on excess tokens).
fn parse_ds_fixed<const N: usize>(s: &str, field: &'static str) -> Result<[f64; N], CtIoError> {
    let mut out = [0.0; N];
    let mut count = 0usize;
    for tok in s.split('\\') {
        if count >= N {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_DICONDE,
                field,
                detail: "unexpected component count",
            });
        }
        let v = tok.trim().parse::<f64>().map_err(|_| CtIoError::InvalidField {
            format: FORMAT_CT_DICONDE,
            field,
            detail: "invalid decimal string component",
        })?;
        if !v.is_finite() {
            return Err(CtIoError::InvalidField { format: FORMAT_CT_DICONDE, field, detail: "must be finite" });
        }
        out[count] = v;
        count += 1;
    }
    if count != N {
        return Err(CtIoError::InvalidField { format: FORMAT_CT_DICONDE, field, detail: "unexpected component count" });
    }
    Ok(out)
}
