#![forbid(unsafe_code)]

//! Clean-room bounded 8/16/32-bit float Industrial CT TIFF volume stack reader (`D0`).
//!
//! Decodes both single multi-page TIFF stacks (`read_tiff_multipage`) and per-slice TIFF
//! buffers (`read_tiff_slices`) in Little-Endian (`II\x2A\x00`) or Big-Endian (`MM\x00\x2A`),
//! supporting uncompressed (`Compression = 1`) and PackBits (`Compression = 32773`) strips,
//! integer (`SampleFormat = 1, 2`) and IEEE-754 float (`SampleFormat = 3`) grayscale samples,
//! cumulative `max_voxels` enforcement across slices, and cycle-safe IFD traversal.

use crate::common::{
    checked_voxel_count, decode_voxel_slice, digest_sources, ByteOrder, CtIoLimits, CtVolumeDocument, SampleType,
};
use crate::error::CtIoError;
use fid_ct_voxel::VoxelGrid;
use fid_geo_types::FrameRef;
use std::collections::{BTreeMap, BTreeSet};

/// Registered format ID for 16/32-bit grayscale Industrial CT TIFF volume stacks.
pub const FORMAT_CT_TIFF_STACK: &str = "ct-tiff-stack";

const TAG_IMAGE_WIDTH: u16 = 256;
const TAG_IMAGE_LENGTH: u16 = 257;
const TAG_BITS_PER_SAMPLE: u16 = 258;
const TAG_COMPRESSION: u16 = 259;
const TAG_STRIP_OFFSETS: u16 = 273;
const TAG_SAMPLES_PER_PIXEL: u16 = 277;
const TAG_ROWS_PER_STRIP: u16 = 278;
const TAG_STRIP_BYTE_COUNTS: u16 = 279;
const TAG_X_RESOLUTION: u16 = 282;
const TAG_Y_RESOLUTION: u16 = 283;
const TAG_RESOLUTION_UNIT: u16 = 296;
const TAG_SAMPLE_FORMAT: u16 = 339;

const MAX_IFD_ENTRIES: usize = 512;

#[derive(Debug, Clone)]
struct DecodedTiffPage {
    width: usize,
    height: usize,
    sample_type: SampleType,
    byte_order: ByteOrder,
    xy_spacing_m: Option<[f64; 2]>,
    values: Vec<f64>,
}

/// Reads a single multi-page grayscale CT TIFF (`>= 2` IFD pages) into a validated `VoxelGrid`.
pub fn read_tiff_multipage(
    bytes: &[u8],
    z_spacing_m: f64,
    fallback_xy_spacing_m: Option<[f64; 2]>,
    origin_m: [f64; 3],
    frame: FrameRef,
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    if (bytes.len() as u64) > limits.max_raw_bytes {
        return Err(CtIoError::BudgetExceeded { needed: bytes.len() as u64, limit: limits.max_raw_bytes });
    }
    if !(z_spacing_m.is_finite() && z_spacing_m > 0.0) {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "z_spacing_m",
            detail: "must be finite and > 0",
        });
    }
    let mut running_voxels = 0usize;
    let pages = decode_tiff_pages(bytes, limits, &mut running_voxels)?;
    if pages.len() < 2 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "pages",
            detail: "3D multi-page CT TIFF requires at least 2 slices",
        });
    }
    assemble_tiff_volume(pages, z_spacing_m, fallback_xy_spacing_m, origin_m, frame, &[bytes], limits)
}

/// Reads a sequence of single-page grayscale CT TIFF slices (`slices.len() >= 2`) into a `VoxelGrid`.
pub fn read_tiff_slices(
    slices: &[&[u8]],
    z_spacing_m: f64,
    fallback_xy_spacing_m: Option<[f64; 2]>,
    origin_m: [f64; 3],
    frame: FrameRef,
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    if slices.len() < 2 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "slices",
            detail: "3D CT TIFF slice stack requires at least 2 slices",
        });
    }
    if slices.len() > limits.max_slices {
        return Err(CtIoError::BudgetExceeded { needed: slices.len() as u64, limit: limits.max_slices as u64 });
    }
    if !(z_spacing_m.is_finite() && z_spacing_m > 0.0) {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "z_spacing_m",
            detail: "must be finite and > 0",
        });
    }
    let mut total_bytes = 0u64;
    let mut running_voxels = 0usize;
    let mut pages = Vec::new();
    pages.try_reserve_exact(slices.len()).map_err(|_| CtIoError::AllocationFailed)?;
    for s in slices {
        total_bytes = total_bytes.saturating_add(s.len() as u64);
        if total_bytes > limits.max_raw_bytes {
            return Err(CtIoError::BudgetExceeded { needed: total_bytes, limit: limits.max_raw_bytes });
        }
        let mut p = decode_tiff_pages(s, limits, &mut running_voxels)?;
        if p.len() != 1 {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_TIFF_STACK,
                field: "slices",
                detail: "each entry in read_tiff_slices must contain exactly 1 TIFF page",
            });
        }
        if let Some(page) = p.pop() {
            pages.push(page);
        }
    }
    assemble_tiff_volume(pages, z_spacing_m, fallback_xy_spacing_m, origin_m, frame, slices, limits)
}

fn assemble_tiff_volume(
    pages: Vec<DecodedTiffPage>,
    z_spacing_m: f64,
    fallback_xy_spacing_m: Option<[f64; 2]>,
    origin_m: [f64; 3],
    frame: FrameRef,
    source_parts: &[&[u8]],
    limits: &CtIoLimits,
) -> Result<CtVolumeDocument, CtIoError> {
    let first = &pages[0];
    let nx = first.width;
    let ny = first.height;
    let nz = pages.len();
    let sample_type = first.sample_type;
    let byte_order = first.byte_order;
    let xy = first.xy_spacing_m.or(fallback_xy_spacing_m).ok_or(CtIoError::MissingField {
        format: FORMAT_CT_TIFF_STACK,
        field: "XResolution/YResolution or fallback_xy_spacing_m",
    })?;

    for p in &pages[1..] {
        if p.width != nx || p.height != ny {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_TIFF_STACK,
                field: "dims",
                detail: "all TIFF slices must have identical width and height",
            });
        }
    }

    let dims = [nx, ny, nz];
    let total = checked_voxel_count(FORMAT_CT_TIFF_STACK, dims, limits)?;
    let mut values = Vec::new();
    values.try_reserve_exact(total).map_err(|_| CtIoError::AllocationFailed)?;
    for p in pages {
        values.extend_from_slice(&p.values);
    }

    let spacing_m = [xy[0], xy[1], z_spacing_m];
    let grid = VoxelGrid::new(frame, dims, origin_m, spacing_m, values, Some(limits.max_voxels))?;
    let grid_digest = grid.canonical_digest();
    let source_digest = digest_sources(FORMAT_CT_TIFF_STACK, source_parts);

    Ok(CtVolumeDocument {
        format_id: FORMAT_CT_TIFF_STACK,
        sample_type,
        byte_order,
        metadata: BTreeMap::new(),
        grid,
        source_digest,
        grid_digest,
    })
}

fn decode_tiff_pages(
    bytes: &[u8],
    limits: &CtIoLimits,
    running_voxels: &mut usize,
) -> Result<Vec<DecodedTiffPage>, CtIoError> {
    if bytes.len() < 8 {
        return Err(CtIoError::FormatUnknown { format: FORMAT_CT_TIFF_STACK });
    }
    let bo = if &bytes[0..4] == b"II\x2A\x00" {
        ByteOrder::Little
    } else if &bytes[0..4] == b"MM\x00\x2A" {
        ByteOrder::Big
    } else {
        return Err(CtIoError::FormatUnknown { format: FORMAT_CT_TIFF_STACK });
    };

    let mut ifd_off = read_u32(bytes, 4, bo)?;
    let mut visited = BTreeSet::new();
    let mut pages = Vec::new();

    while ifd_off != 0 {
        if pages.len() >= limits.max_slices {
            return Err(CtIoError::BudgetExceeded {
                needed: (pages.len() as u64) + 1,
                limit: limits.max_slices as u64,
            });
        }
        if !visited.insert(ifd_off) {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_TIFF_STACK,
                field: "ifd_chain",
                detail: "cyclic IFD offset detected",
            });
        }
        let off = usize::try_from(ifd_off).map_err(|_| CtIoError::Truncated { at: bytes.len() as u64 })?;
        let count_end = off.checked_add(2).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        if count_end > bytes.len() {
            return Err(CtIoError::Truncated { at: bytes.len() as u64 });
        }
        let entry_count = usize::from(read_u16(bytes, off, bo)?);
        if entry_count > MAX_IFD_ENTRIES {
            return Err(CtIoError::BudgetExceeded { needed: entry_count as u64, limit: MAX_IFD_ENTRIES as u64 });
        }
        let entries_bytes = entry_count.checked_mul(12).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        let entries_end =
            count_end.checked_add(entries_bytes).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        let next_ifd_end = entries_end.checked_add(4).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        if next_ifd_end > bytes.len() {
            return Err(CtIoError::Truncated { at: bytes.len() as u64 });
        }

        let page = decode_ifd(bytes, count_end, entry_count, bo, limits, running_voxels)?;
        pages.push(page);
        ifd_off = read_u32(bytes, entries_end, bo)?;
    }

    if pages.is_empty() {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "ifd",
            detail: "TIFF contains zero image pages",
        });
    }
    Ok(pages)
}

fn decode_ifd(
    bytes: &[u8],
    entries_start: usize,
    entry_count: usize,
    bo: ByteOrder,
    limits: &CtIoLimits,
    running_voxels: &mut usize,
) -> Result<DecodedTiffPage, CtIoError> {
    let mut width: Option<usize> = None;
    let mut height: Option<usize> = None;
    let mut bits_per_sample: u16 = 16;
    let mut compression: u16 = 1;
    let mut samples_per_pixel: u16 = 1;
    let mut sample_format: u16 = 1;
    let mut rows_per_strip: Option<usize> = None;
    let mut strip_offsets: Vec<u32> = Vec::new();
    let mut strip_byte_counts: Vec<u32> = Vec::new();
    let mut x_res: Option<f64> = None;
    let mut y_res: Option<f64> = None;
    let mut res_unit: u16 = 2; // TIFF default: inch

    for i in 0..entry_count {
        let e = entries_start + i * 12;
        let tag = read_u16(bytes, e, bo)?;
        let field_type = read_u16(bytes, e + 2, bo)?;
        let count = usize::try_from(read_u32(bytes, e + 4, bo)?)
            .map_err(|_| CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_raw_bytes })?;
        let val_or_off = &bytes[e + 8..e + 12];

        match tag {
            TAG_IMAGE_WIDTH => {
                width = Some(
                    usize::try_from(read_scalar_u32(bytes, field_type, count, val_or_off, bo)?)
                        .map_err(|_| CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_voxels as u64 })?,
                );
            }
            TAG_IMAGE_LENGTH => {
                height = Some(
                    usize::try_from(read_scalar_u32(bytes, field_type, count, val_or_off, bo)?)
                        .map_err(|_| CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_voxels as u64 })?,
                );
            }
            TAG_BITS_PER_SAMPLE => {
                bits_per_sample = read_scalar_u16(bytes, field_type, count, val_or_off, bo, "BitsPerSample")?;
            }
            TAG_COMPRESSION => {
                compression = read_scalar_u16(bytes, field_type, count, val_or_off, bo, "Compression")?;
            }
            TAG_SAMPLES_PER_PIXEL => {
                samples_per_pixel = read_scalar_u16(bytes, field_type, count, val_or_off, bo, "SamplesPerPixel")?;
            }
            TAG_SAMPLE_FORMAT => {
                sample_format = read_scalar_u16(bytes, field_type, count, val_or_off, bo, "SampleFormat")?;
            }
            TAG_ROWS_PER_STRIP => {
                rows_per_strip = Some(
                    usize::try_from(read_scalar_u32(bytes, field_type, count, val_or_off, bo)?)
                        .map_err(|_| CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_voxels as u64 })?,
                );
            }
            TAG_STRIP_OFFSETS => strip_offsets = read_u32_array(bytes, field_type, count, val_or_off, bo, limits)?,
            TAG_STRIP_BYTE_COUNTS => {
                strip_byte_counts = read_u32_array(bytes, field_type, count, val_or_off, bo, limits)?;
            }
            TAG_X_RESOLUTION => x_res = Some(read_rational(bytes, field_type, count, val_or_off, bo)?),
            TAG_Y_RESOLUTION => y_res = Some(read_rational(bytes, field_type, count, val_or_off, bo)?),
            TAG_RESOLUTION_UNIT => {
                res_unit = read_scalar_u16(bytes, field_type, count, val_or_off, bo, "ResolutionUnit")?;
            }
            _ => {}
        }
    }

    if samples_per_pixel != 1 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "SamplesPerPixel",
            detail: "CT TIFF stacks must be single-channel grayscale (SamplesPerPixel = 1)",
        });
    }
    let w = width.ok_or(CtIoError::MissingField { format: FORMAT_CT_TIFF_STACK, field: "ImageWidth" })?;
    let h = height.ok_or(CtIoError::MissingField { format: FORMAT_CT_TIFF_STACK, field: "ImageLength" })?;
    if w < 2 || h < 2 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "dims",
            detail: "slice width and height must be at least 2",
        });
    }
    let page_pixels =
        w.checked_mul(h).ok_or(CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_voxels as u64 })?;
    *running_voxels = running_voxels
        .checked_add(page_pixels)
        .ok_or(CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_voxels as u64 })?;
    if *running_voxels > limits.max_voxels {
        return Err(CtIoError::BudgetExceeded { needed: *running_voxels as u64, limit: limits.max_voxels as u64 });
    }

    let sample_type = match (bits_per_sample, sample_format) {
        (8, 1) => SampleType::U8,
        (8, 2) => SampleType::I8,
        (16, 1) => SampleType::U16,
        (16, 2) => SampleType::I16,
        (32, 1) => SampleType::U32,
        (32, 2) => SampleType::I32,
        (32, 3) => SampleType::F32,
        (64, 3) => SampleType::F64,
        _ => {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_TIFF_STACK,
                field: "BitsPerSample/SampleFormat",
                detail: "unsupported grayscale sample encoding",
            });
        }
    };

    if strip_offsets.is_empty() || strip_offsets.len() != strip_byte_counts.len() {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "StripOffsets",
            detail: "missing or mismatched StripOffsets / StripByteCounts",
        });
    }
    let _rps = rows_per_strip.unwrap_or(h);
    let expected_bytes = page_pixels
        .checked_mul(sample_type.byte_width())
        .ok_or(CtIoError::BudgetExceeded { needed: u64::MAX, limit: limits.max_raw_bytes })?;
    if (expected_bytes as u64) > limits.max_raw_bytes {
        return Err(CtIoError::BudgetExceeded { needed: expected_bytes as u64, limit: limits.max_raw_bytes });
    }

    let mut raw_page = Vec::new();
    raw_page.try_reserve_exact(expected_bytes).map_err(|_| CtIoError::AllocationFailed)?;

    for (&off_u32, &cnt_u32) in strip_offsets.iter().zip(strip_byte_counts.iter()) {
        let start = usize::try_from(off_u32).map_err(|_| CtIoError::Truncated { at: bytes.len() as u64 })?;
        let cnt = usize::try_from(cnt_u32).map_err(|_| CtIoError::Truncated { at: bytes.len() as u64 })?;
        let end = start.checked_add(cnt).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        let strip = bytes.get(start..end).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        match compression {
            1 => {
                let next_len = raw_page.len().saturating_add(strip.len());
                if next_len > expected_bytes {
                    return Err(CtIoError::LengthMismatch { expected: expected_bytes as u64, found: next_len as u64 });
                }
                raw_page.extend_from_slice(strip);
            }
            32773 => decode_packbits_into(strip, &mut raw_page, expected_bytes)?,
            _ => {
                return Err(CtIoError::UnsupportedEncoding {
                    format: FORMAT_CT_TIFF_STACK,
                    encoding: "unsupported_tiff_compression",
                });
            }
        }
    }

    if raw_page.len() != expected_bytes {
        return Err(CtIoError::LengthMismatch { expected: expected_bytes as u64, found: raw_page.len() as u64 });
    }
    let values = decode_voxel_slice(&raw_page, page_pixels, sample_type, bo, 1.0, 0.0)?;

    let xy_spacing_m = match (x_res, y_res, res_unit) {
        (Some(xr), Some(yr), 2) if xr > 0.0 && yr > 0.0 => Some([0.0254 / xr, 0.0254 / yr]),
        (Some(xr), Some(yr), 3) if xr > 0.0 && yr > 0.0 => Some([0.01 / xr, 0.01 / yr]),
        _ => None,
    };

    Ok(DecodedTiffPage { width: w, height: h, sample_type, byte_order: bo, xy_spacing_m, values })
}

fn decode_packbits_into(src: &[u8], dst: &mut Vec<u8>, max_out: usize) -> Result<(), CtIoError> {
    let mut i = 0usize;
    while i < src.len() {
        let header = src[i] as i8;
        i += 1;
        if header >= 0 {
            let count = (header as usize) + 1;
            let lit_end = i.checked_add(count).ok_or(CtIoError::Truncated { at: src.len() as u64 })?;
            let lit = src.get(i..lit_end).ok_or(CtIoError::Truncated { at: src.len() as u64 })?;
            let next_len = dst.len().saturating_add(count);
            if next_len > max_out {
                return Err(CtIoError::BudgetExceeded { needed: next_len as u64, limit: max_out as u64 });
            }
            dst.extend_from_slice(lit);
            i = lit_end;
        } else if header != -128 {
            let count = (-(header as i16) + 1) as usize;
            let &val = src.get(i).ok_or(CtIoError::Truncated { at: src.len() as u64 })?;
            i += 1;
            let next_len = dst.len().saturating_add(count);
            if next_len > max_out {
                return Err(CtIoError::BudgetExceeded { needed: next_len as u64, limit: max_out as u64 });
            }
            for _ in 0..count {
                dst.push(val);
            }
        }
    }
    Ok(())
}

fn read_scalar_u16(
    bytes: &[u8],
    field_type: u16,
    count: usize,
    val_or_off: &[u8],
    bo: ByteOrder,
    field: &'static str,
) -> Result<u16, CtIoError> {
    let v = read_scalar_u32(bytes, field_type, count, val_or_off, bo)?;
    u16::try_from(v).map_err(|_| CtIoError::InvalidField {
        format: FORMAT_CT_TIFF_STACK,
        field,
        detail: "tag value exceeds 16-bit range",
    })
}

fn read_scalar_u32(
    bytes: &[u8],
    field_type: u16,
    count: usize,
    val_or_off: &[u8],
    bo: ByteOrder,
) -> Result<u32, CtIoError> {
    if count != 1 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "tag",
            detail: "expected scalar count = 1",
        });
    }
    match field_type {
        3 => Ok(u32::from(read_u16(val_or_off, 0, bo)?)),
        4 => read_u32(val_or_off, 0, bo),
        1 => Ok(u32::from(val_or_off[0])),
        _ => {
            let _ = bytes;
            Err(CtIoError::InvalidField {
                format: FORMAT_CT_TIFF_STACK,
                field: "tag",
                detail: "unexpected TIFF field type for scalar integer",
            })
        }
    }
}

fn read_u32_array(
    bytes: &[u8],
    field_type: u16,
    count: usize,
    val_or_off: &[u8],
    bo: ByteOrder,
    limits: &CtIoLimits,
) -> Result<Vec<u32>, CtIoError> {
    if count == 0 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "strip_array",
            detail: "strip array count must be at least 1",
        });
    }
    let max_entries = limits.max_slices.saturating_mul(16);
    if count > max_entries {
        return Err(CtIoError::BudgetExceeded { needed: count as u64, limit: max_entries as u64 });
    }
    let elem_size = match field_type {
        3 => 2usize,
        4 => 4usize,
        _ => {
            return Err(CtIoError::InvalidField {
                format: FORMAT_CT_TIFF_STACK,
                field: "strip_array",
                detail: "expected SHORT or LONG array",
            });
        }
    };
    let total_bytes = count.checked_mul(elem_size).ok_or(CtIoError::AllocationFailed)?;
    let slice = if total_bytes <= 4 {
        &val_or_off[..total_bytes]
    } else {
        let off = usize::try_from(read_u32(val_or_off, 0, bo)?)
            .map_err(|_| CtIoError::Truncated { at: bytes.len() as u64 })?;
        let end = off.checked_add(total_bytes).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
        bytes.get(off..end).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?
    };

    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_| CtIoError::AllocationFailed)?;
    for idx in 0..count {
        let v = if elem_size == 2 { u32::from(read_u16(slice, idx * 2, bo)?) } else { read_u32(slice, idx * 4, bo)? };
        out.push(v);
    }
    Ok(out)
}

fn read_rational(
    bytes: &[u8],
    field_type: u16,
    count: usize,
    val_or_off: &[u8],
    bo: ByteOrder,
) -> Result<f64, CtIoError> {
    if field_type != 5 || count != 1 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "resolution",
            detail: "expected single RATIONAL entry",
        });
    }
    let off =
        usize::try_from(read_u32(val_or_off, 0, bo)?).map_err(|_| CtIoError::Truncated { at: bytes.len() as u64 })?;
    let end = off.checked_add(8).ok_or(CtIoError::Truncated { at: bytes.len() as u64 })?;
    if end > bytes.len() {
        return Err(CtIoError::Truncated { at: bytes.len() as u64 });
    }
    let num = read_u32(bytes, off, bo)?;
    let den = read_u32(bytes, off + 4, bo)?;
    if den == 0 {
        return Err(CtIoError::InvalidField {
            format: FORMAT_CT_TIFF_STACK,
            field: "resolution",
            detail: "zero rational denominator",
        });
    }
    Ok(f64::from(num) / f64::from(den))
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
