//! Clean-room GLB 2.0 binary container parser and encoder (Khronos glTF 2.0 §4.4).

use fid_io_reg::{Budget, IoError, LimitKind, Position};

/// GLB 2.0 4-byte file magic (`"glTF"`, LE `0x46546C67`).
pub(crate) const GLB_MAGIC: [u8; 4] = *b"glTF";
/// GLB 2.0 container format version.
pub(crate) const GLB_VERSION: u32 = 2;
/// GLB JSON chunk type (`"JSON"`, LE `0x4E4F534A`).
pub(crate) const CHUNK_TYPE_JSON: u32 = 0x4E4F_534A;
/// GLB BIN chunk type (`"BIN\0"`, LE `0x004E4942`).
pub(crate) const CHUNK_TYPE_BIN: u32 = 0x004E_4942;
/// Maximum GLB chunks accepted (defends against empty unknown-chunk floods).
pub(crate) const MAX_GLB_CHUNKS: usize = 64;

/// Parsed slices of a validated GLB 2.0 container.
pub(crate) struct GlbChunks<'a> {
    /// Byte slice of chunk 0 (`JSON`), starting at byte offset 20.
    pub(crate) json: &'a [u8],
    /// Starting byte offset of the JSON payload (always `20`).
    pub(crate) json_offset: u64,
    /// Optional byte slice of chunk 1 (`BIN\0`) and its ending byte offset.
    pub(crate) bin: Option<(&'a [u8], u64)>,
    /// Number of unknown chunks validated and skipped per glTF 2.0 §4.4.4.
    pub(crate) unknown_chunks: u64,
}

fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, IoError> {
    let end = off
        .checked_add(4)
        .ok_or(IoError::TruncatedFile { at: Position::byte(u64::try_from(bytes.len()).unwrap_or(u64::MAX)) })?;
    let slice = bytes
        .get(off..end)
        .ok_or(IoError::TruncatedFile { at: Position::byte(u64::try_from(bytes.len()).unwrap_or(u64::MAX)) })?;
    let raw: [u8; 4] = slice
        .try_into()
        .map_err(|_| IoError::TruncatedFile { at: Position::byte(u64::try_from(bytes.len()).unwrap_or(u64::MAX)) })?;
    Ok(u32::from_le_bytes(raw))
}

/// Parses and validates a GLB 2.0 container from `bytes`.
pub(crate) fn parse_glb<'a>(bytes: &'a [u8], budget: &mut Budget) -> Result<GlbChunks<'a>, IoError> {
    let actual_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if bytes.len() < 12 {
        return Err(IoError::TruncatedFile { at: Position::byte(actual_len) });
    }
    if bytes.get(..4) != Some(GLB_MAGIC.as_slice()) {
        return Err(IoError::Malformed { at: Position::byte(0), reason: "invalid_glb_magic" });
    }
    let version = read_u32_le(bytes, 4)?;
    if version != GLB_VERSION {
        return Err(IoError::Malformed { at: Position::byte(4), reason: "unsupported_glb_version" });
    }
    let total_length_u32 = read_u32_le(bytes, 8)?;
    let total_length = u64::from(total_length_u32);
    if total_length < 20 || total_length % 4 != 0 {
        return Err(IoError::Malformed { at: Position::byte(8), reason: "invalid_glb_length" });
    }
    if total_length > actual_len {
        return Err(IoError::TruncatedFile { at: Position::byte(actual_len) });
    }
    if total_length < actual_len {
        return Err(IoError::Malformed { at: Position::byte(total_length), reason: "glb_trailing_bytes" });
    }

    let total_usize = usize::try_from(total_length)
        .map_err(|_| IoError::Malformed { at: Position::byte(8), reason: "invalid_glb_length" })?;

    let mut offset = 12usize;
    let mut chunk_idx = 0usize;
    let mut json_slice: Option<&'a [u8]> = None;
    let mut bin_slice: Option<(&'a [u8], u64)> = None;
    let mut unknown_chunks = 0u64;

    while offset < total_usize {
        let off_u64 = u64::try_from(offset).unwrap_or(u64::MAX);
        let at = Position::byte(off_u64);
        if chunk_idx >= MAX_GLB_CHUNKS {
            return Err(IoError::Malformed { at, reason: "glb_too_many_chunks" });
        }
        budget.charge_elements(1, at)?;

        let header_end = offset.checked_add(8).ok_or(IoError::Malformed { at, reason: "glb_chunk_overflow" })?;
        if header_end > total_usize {
            return Err(IoError::TruncatedFile { at: Position::byte(total_length) });
        }
        let chunk_len_u32 = read_u32_le(bytes, offset)?;
        let chunk_type = read_u32_le(bytes, offset + 4)?;
        if chunk_len_u32 % 4 != 0 {
            return Err(IoError::Malformed { at, reason: "glb_unaligned_chunk" });
        }
        let header_end_u32 =
            u32::try_from(header_end).map_err(|_| IoError::Malformed { at, reason: "glb_chunk_overflow" })?;
        let chunk_end_u32 =
            header_end_u32.checked_add(chunk_len_u32).ok_or(IoError::Malformed { at, reason: "glb_chunk_overflow" })?;
        if chunk_end_u32 > total_length_u32 {
            return Err(IoError::TruncatedFile { at: Position::byte(total_length) });
        }
        let chunk_end =
            usize::try_from(chunk_end_u32).map_err(|_| IoError::Malformed { at, reason: "glb_chunk_overflow" })?;
        let payload =
            bytes.get(header_end..chunk_end).ok_or(IoError::TruncatedFile { at: Position::byte(total_length) })?;

        if chunk_idx == 0 {
            if chunk_type != CHUNK_TYPE_JSON || chunk_len_u32 == 0 {
                return Err(IoError::Malformed { at: Position::byte(16), reason: "glb_first_chunk_not_json" });
            }
            json_slice = Some(payload);
        } else if chunk_type == CHUNK_TYPE_JSON {
            return Err(IoError::Malformed { at, reason: "glb_duplicate_json_chunk" });
        } else if chunk_type == CHUNK_TYPE_BIN {
            if bin_slice.is_some() {
                return Err(IoError::Malformed { at, reason: "glb_duplicate_bin_chunk" });
            }
            if chunk_idx != 1 {
                return Err(IoError::Malformed { at, reason: "glb_bin_chunk_order" });
            }
            bin_slice = Some((payload, u64::try_from(chunk_end).unwrap_or(u64::MAX)));
        } else {
            unknown_chunks = unknown_chunks.saturating_add(1);
        }

        offset = chunk_end;
        chunk_idx += 1;
    }

    let json = json_slice.ok_or(IoError::Malformed { at: Position::byte(12), reason: "glb_first_chunk_not_json" })?;
    Ok(GlbChunks { json, json_offset: 20, bin: bin_slice, unknown_chunks })
}

/// Validates GLB `BIN\0` chunk length and zero padding against `buffers[0].byteLength`.
pub(crate) fn slice_glb_bin(bin_chunk: Option<(&[u8], u64)>, byte_length: u64, at: Position) -> Result<&[u8], IoError> {
    let (bin, bin_end) = bin_chunk.ok_or(IoError::Malformed { at, reason: "glb_missing_bin_chunk" })?;
    let bin_len = u64::try_from(bin.len()).unwrap_or(u64::MAX);
    if bin_len < byte_length {
        return Err(IoError::TruncatedFile { at: Position::byte(bin_end) });
    }
    let pad = bin_len - byte_length;
    if pad > 3 {
        return Err(IoError::Malformed { at, reason: "glb_invalid_bin_padding" });
    }
    let len_usize =
        usize::try_from(byte_length).map_err(|_| IoError::Malformed { at, reason: "glb_invalid_bin_padding" })?;
    let padding = bin.get(len_usize..).ok_or(IoError::TruncatedFile { at: Position::byte(bin_end) })?;
    if padding.iter().any(|&b| b != 0) {
        return Err(IoError::Malformed { at, reason: "glb_invalid_bin_padding" });
    }
    bin.get(..len_usize).ok_or(IoError::TruncatedFile { at: Position::byte(bin_end) })
}

/// Encodes canonical JSON bytes and an optional binary buffer into a GLB 2.0 byte buffer.
pub(crate) fn encode_glb(json_bytes: &[u8], bin_bytes: Option<&[u8]>) -> Result<Vec<u8>, IoError> {
    let at0 = Position::byte(0);
    let json_pad = (4 - (json_bytes.len() % 4)) % 4;
    let json_chunk_len = json_bytes
        .len()
        .checked_add(json_pad)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(IoError::LimitExceeded { limit: LimitKind::Bytes, value: u64::from(u32::MAX), at: at0 })?;

    let (bin_chunk_len, bin_pad) = match bin_bytes {
        Some(bin) if !bin.is_empty() => {
            let pad = (4 - (bin.len() % 4)) % 4;
            let len = bin.len().checked_add(pad).and_then(|n| u32::try_from(n).ok()).ok_or(IoError::LimitExceeded {
                limit: LimitKind::Bytes,
                value: u64::from(u32::MAX),
                at: at0,
            })?;
            (Some(len), pad)
        }
        _ => (None, 0),
    };

    let mut total = 12u32.checked_add(8).and_then(|n| n.checked_add(json_chunk_len)).ok_or(IoError::LimitExceeded {
        limit: LimitKind::Bytes,
        value: u64::from(u32::MAX),
        at: at0,
    })?;
    if let Some(blen) = bin_chunk_len {
        total = total.checked_add(8).and_then(|n| n.checked_add(blen)).ok_or(IoError::LimitExceeded {
            limit: LimitKind::Bytes,
            value: u64::from(u32::MAX),
            at: at0,
        })?;
    }

    let total_usize = usize::try_from(total).map_err(|_| IoError::LimitExceeded {
        limit: LimitKind::Bytes,
        value: u64::from(u32::MAX),
        at: at0,
    })?;
    let mut out = Vec::new();
    out.try_reserve_exact(total_usize).map_err(|_| IoError::LimitExceeded {
        limit: LimitKind::Alloc,
        value: u64::from(total),
        at: at0,
    })?;

    out.extend_from_slice(&GLB_MAGIC);
    out.extend_from_slice(&GLB_VERSION.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());

    out.extend_from_slice(&json_chunk_len.to_le_bytes());
    out.extend_from_slice(&CHUNK_TYPE_JSON.to_le_bytes());
    out.extend_from_slice(json_bytes);
    out.resize(out.len() + json_pad, b' ');

    if let (Some(bin), Some(blen)) = (bin_bytes, bin_chunk_len) {
        out.extend_from_slice(&blen.to_le_bytes());
        out.extend_from_slice(&CHUNK_TYPE_BIN.to_le_bytes());
        out.extend_from_slice(bin);
        out.resize(out.len() + bin_pad, 0u8);
    }

    Ok(out)
}
