//! Pure-Rust bounded raster (PNG) and vector (SVG) logo decoder (`REQ-VIZ.SHELL.THEME.TOKENS-005`).
//!
//! Enforces strict memory, dimension, nesting, and content-security limits with `#![forbid(unsafe_code)]`,
//! zero third-party image/XML dependencies, and zero literal style colors:
//! - Maximum encoded asset size: [`MAX_LOGO_BYTES`] (`1 MiB`), enforced via `Read::take` before
//!   allocating the full buffer.
//! - PNG: signature, ASCII-alphabetic chunk types, chunk bounds, IEEE CRC-32 per chunk, `IHDR`
//!   dimension & pixel caps (`<= 2048x2048`), PNG color-type/ordering rules for `PLTE`/`tRNS` with
//!   full 16-bit big-endian `tRNS` sample matching, strict RFC 1950 zlib + RFC 1951 DEFLATE
//!   (stored, lazily cached fixed Huffman, dynamic Huffman up to `hdist <= 32`) bounded at
//!   [`MAX_DECOMPRESSED_BYTES`] to stop decompression bombs before OOM, Adler-32 verification,
//!   scanline unfiltering (`None`/`Sub`/`Up`/`Average`/`Paeth`), `IEND` termination with no
//!   trailing garbage, and RGBA8 normalization.
//! - SVG: strict UTF-8, rejects `<!DOCTYPE`, `<!ENTITY`, `<?xml-stylesheet`, malformed comments
//!   and processing instructions, `<script>`, `<style>`, `<foreignObject>`, SMIL animation/mutation
//!   tags (`<animate*>`, `<set>`, `<discard>`), `<handler>`, `<listener>`, `<feImage>`, HTML
//!   frame/meta/media tags, `on*=` event handlers, CSS escapes/comments/imports/bindings,
//!   external/scripted URIs (`javascript:`, `http://`, `https://`, `file://`, `data:`, `blob:`,
//!   protocol-relative `//`), non-`#id` `url(...)` references, balanced XML QName hierarchy
//!   (`depth <= 32` including self-closing leaves, `elements <= 4096`, `attrs <= 64`), and root
//!   `<svg>` with unique case-insensitive finite positive `viewBox` or `width`/`height`.

use crate::error::ThemeTokenError;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;

/// Maximum encoded size of any logo asset in bytes (`1 MiB`, `REQ-VIZ.SHELL.THEME.TOKENS-005`).
pub const MAX_LOGO_BYTES: usize = 1024 * 1024;
/// Maximum PNG width or height in pixels.
pub const MAX_LOGO_DIM: u32 = 2048;
/// Maximum total PNG pixel count (`2048 * 2048`).
pub const MAX_LOGO_PIXELS: u64 = 4_194_304;
/// Maximum uncompressed PNG scanline buffer (`16 MiB + 8 KiB` for row filter bytes).
pub const MAX_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024 + 8192;
/// Maximum number of PNG chunks accepted in one logo.
pub const MAX_PNG_CHUNKS: usize = 4_096;
/// Maximum XML element nesting depth in an SVG logo.
pub const MAX_SVG_DEPTH: usize = 32;
/// Maximum XML element count in an SVG logo.
pub const MAX_SVG_ELEMENTS: usize = 4_096;
/// Maximum attribute count on any single SVG element.
pub const MAX_SVG_ATTRS: usize = 64;
/// Maximum finite SVG `viewBox` / `width` / `height` logical extent.
pub const MAX_SVG_VIEWBOX_DIM: f32 = 16_384.0;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Supported logo asset container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogoFormat {
    Png,
    Svg,
}

impl LogoFormat {
    /// Canonical lowercase format identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Svg => "svg",
        }
    }
}

/// Decoded and validated logo payload (`REQ-VIZ.SHELL.THEME.TOKENS-005`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedLogo {
    /// Decoded 8-bit RGBA raster bitmap (`pixels.len() == width * height * 4`).
    RasterRgba { width: u32, height: u32, pixels: Vec<u8> },
    /// Validated sanitized standalone SVG document.
    VectorSvg { width: u32, height: u32, canonical_svg: String },
}

impl DecodedLogo {
    /// Container format of this decoded logo.
    pub const fn format(&self) -> LogoFormat {
        match self {
            Self::RasterRgba { .. } => LogoFormat::Png,
            Self::VectorSvg { .. } => LogoFormat::Svg,
        }
    }

    /// Logical or pixel width.
    pub const fn width(&self) -> u32 {
        match self {
            Self::RasterRgba { width, .. } | Self::VectorSvg { width, .. } => *width,
        }
    }

    /// Logical or pixel height.
    pub const fn height(&self) -> u32 {
        match self {
            Self::RasterRgba { height, .. } | Self::VectorSvg { height, .. } => *height,
        }
    }
}

/// Named, size-verified, and decoded skin logo asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogoAsset {
    pub name: String,
    pub format: LogoFormat,
    pub bytes_len: usize,
    pub decoded: DecodedLogo,
}

fn invalid_asset(asset: &str, detail: impl Into<String>) -> ThemeTokenError {
    ThemeTokenError::InvalidAsset { asset: asset.to_string(), detail: detail.into() }
}

/// Reads and decodes a logo file from disk with symlink rejection and a strict `1 MiB` pre-allocation
/// bound (`REQ-VIZ.SHELL.THEME.TOKENS-005`).
pub fn decode_logo_file(path: &Path, asset_name: &str) -> Result<LogoAsset, ThemeTokenError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| invalid_asset(asset_name, format!("cannot inspect logo file {}: {e}", path.display())))?;
    if meta.file_type().is_symlink() {
        return Err(invalid_asset(asset_name, "symbolic links are not allowed for logo assets"));
    }
    if !meta.is_file() {
        return Err(invalid_asset(asset_name, "logo path is not a regular file"));
    }
    let meta_len = meta.len();
    if meta_len > MAX_LOGO_BYTES as u64 {
        let reported = usize::try_from(meta_len).unwrap_or(usize::MAX);
        return Err(ThemeTokenError::AssetTooLarge {
            asset: asset_name.to_string(),
            bytes: reported,
            limit: MAX_LOGO_BYTES,
        });
    }

    let file = File::open(path)
        .map_err(|e| invalid_asset(asset_name, format!("cannot open logo file {}: {e}", path.display())))?;
    let cap = (MAX_LOGO_BYTES as u64).saturating_add(1);
    let initial = usize::try_from(meta_len).unwrap_or(0).min(MAX_LOGO_BYTES);
    let mut bytes = Vec::with_capacity(initial);
    file.take(cap)
        .read_to_end(&mut bytes)
        .map_err(|e| invalid_asset(asset_name, format!("failed reading logo file: {e}")))?;

    if bytes.len() > MAX_LOGO_BYTES {
        return Err(ThemeTokenError::AssetTooLarge {
            asset: asset_name.to_string(),
            bytes: bytes.len(),
            limit: MAX_LOGO_BYTES,
        });
    }

    let decoded = decode_logo_bytes(&bytes, asset_name)?;
    let format = decoded.format();
    Ok(LogoAsset { name: asset_name.to_string(), format, bytes_len: bytes.len(), decoded })
}

/// Validates and decodes raw logo bytes (PNG or SVG) bounded strictly to [`MAX_LOGO_BYTES`].
pub fn decode_logo_bytes(bytes: &[u8], asset_name: &str) -> Result<DecodedLogo, ThemeTokenError> {
    if bytes.len() > MAX_LOGO_BYTES {
        return Err(ThemeTokenError::AssetTooLarge {
            asset: asset_name.to_string(),
            bytes: bytes.len(),
            limit: MAX_LOGO_BYTES,
        });
    }
    if bytes.is_empty() {
        return Err(invalid_asset(asset_name, "logo asset is empty"));
    }
    if bytes.starts_with(&PNG_SIGNATURE) {
        return decode_png(bytes, asset_name);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let trimmed = text.trim_start_matches('\u{FEFF}').trim_start();
        if trimmed.starts_with('<') {
            return decode_svg(trimmed, asset_name);
        }
    }
    Err(invalid_asset(asset_name, "unsupported logo format: expected PNG or SVG"))
}

// ------------------------------------------------------------------ bounded PNG decoder

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn decode_png(bytes: &[u8], asset_name: &str) -> Result<DecodedLogo, ThemeTokenError> {
    if bytes.len() < 8 || bytes[..8] != PNG_SIGNATURE {
        return Err(invalid_asset(asset_name, "invalid PNG signature"));
    }

    let mut pos = 8usize;
    let mut chunks = 0usize;
    let mut ihdr: Option<(u32, u32, u8, u8)> = None;
    let mut palette: Option<Vec<[u8; 3]>> = None;
    let mut trns_data: Option<Vec<u8>> = None;
    let mut idat = Vec::new();
    let mut idat_started = false;
    let mut idat_finished = false;
    let mut saw_iend = false;

    while pos < bytes.len() {
        chunks += 1;
        if chunks > MAX_PNG_CHUNKS {
            return Err(invalid_asset(asset_name, "PNG exceeds maximum chunk limit"));
        }
        if pos.saturating_add(12) > bytes.len() {
            return Err(invalid_asset(asset_name, "truncated PNG chunk header"));
        }
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        let ctype = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start.checked_add(len).ok_or_else(|| invalid_asset(asset_name, "PNG chunk overflow"))?;
        let crc_end = data_end.checked_add(4).ok_or_else(|| invalid_asset(asset_name, "PNG chunk CRC overflow"))?;
        if crc_end > bytes.len() {
            return Err(invalid_asset(asset_name, "truncated PNG chunk payload"));
        }

        let stored_crc =
            u32::from_be_bytes([bytes[data_end], bytes[data_end + 1], bytes[data_end + 2], bytes[data_end + 3]]);
        if stored_crc != crc32(&bytes[pos + 4..data_end]) {
            return Err(invalid_asset(asset_name, "PNG chunk CRC-32 mismatch"));
        }

        if !ctype.iter().all(u8::is_ascii_alphabetic) {
            return Err(invalid_asset(asset_name, "invalid PNG chunk type"));
        }
        let cdata = &bytes[data_start..data_end];
        pos = crc_end;

        if chunks == 1 && ctype != b"IHDR" {
            return Err(invalid_asset(asset_name, "PNG must begin with IHDR chunk"));
        }
        if idat_started && ctype != b"IDAT" {
            idat_finished = true;
        }

        match ctype {
            b"IHDR" => {
                if ihdr.is_some() || cdata.len() != 13 {
                    return Err(invalid_asset(asset_name, "invalid or duplicate PNG IHDR chunk"));
                }
                let w = u32::from_be_bytes([cdata[0], cdata[1], cdata[2], cdata[3]]);
                let h = u32::from_be_bytes([cdata[4], cdata[5], cdata[6], cdata[7]]);
                let bit_depth = cdata[8];
                let color_type = cdata[9];
                let compression = cdata[10];
                let filter = cdata[11];
                let interlace = cdata[12];

                if w == 0 || h == 0 || w > MAX_LOGO_DIM || h > MAX_LOGO_DIM {
                    return Err(invalid_asset(
                        asset_name,
                        format!("PNG dimensions {w}x{h} outside 1..={MAX_LOGO_DIM}"),
                    ));
                }
                let pixels = u64::from(w).saturating_mul(u64::from(h));
                if pixels > MAX_LOGO_PIXELS {
                    return Err(invalid_asset(
                        asset_name,
                        format!("PNG pixel count {pixels} exceeds {MAX_LOGO_PIXELS}"),
                    ));
                }
                if compression != 0 || filter != 0 {
                    return Err(invalid_asset(asset_name, "unsupported PNG compression or filter method"));
                }
                if interlace != 0 {
                    return Err(invalid_asset(asset_name, "interlaced PNG logos are not supported"));
                }
                if bit_depth != 8 || !matches!(color_type, 0 | 2 | 3 | 4 | 6) {
                    return Err(invalid_asset(
                        asset_name,
                        format!("unsupported PNG bit_depth={bit_depth} color_type={color_type}"),
                    ));
                }
                ihdr = Some((w, h, bit_depth, color_type));
            }
            b"PLTE" => {
                let Some((_, _, _, color_type)) = ihdr else {
                    return Err(invalid_asset(asset_name, "PNG PLTE before IHDR"));
                };
                if matches!(color_type, 0 | 4) {
                    return Err(invalid_asset(
                        asset_name,
                        format!("PNG PLTE chunk is forbidden for color_type={color_type}"),
                    ));
                }
                if idat_started || palette.is_some() || trns_data.is_some() {
                    return Err(invalid_asset(asset_name, "invalid PNG PLTE chunk placement"));
                }
                if cdata.is_empty() || !cdata.len().is_multiple_of(3) || cdata.len() > 256 * 3 {
                    return Err(invalid_asset(asset_name, "invalid PNG PLTE chunk length"));
                }
                let mut entries = Vec::with_capacity(cdata.len() / 3);
                for rgb in cdata.as_chunks::<3>().0 {
                    entries.push([rgb[0], rgb[1], rgb[2]]);
                }
                palette = Some(entries);
            }
            b"tRNS" => {
                let Some((_, _, _, color_type)) = ihdr else {
                    return Err(invalid_asset(asset_name, "PNG tRNS before IHDR"));
                };
                if idat_started || trns_data.is_some() {
                    return Err(invalid_asset(asset_name, "invalid PNG tRNS chunk placement"));
                }
                match color_type {
                    0 => {
                        if cdata.len() != 2 {
                            return Err(invalid_asset(asset_name, "invalid grayscale PNG tRNS chunk"));
                        }
                    }
                    2 => {
                        if cdata.len() != 6 {
                            return Err(invalid_asset(asset_name, "invalid RGB PNG tRNS chunk"));
                        }
                    }
                    3 => {
                        let Some(pal) = palette.as_ref() else {
                            return Err(invalid_asset(asset_name, "indexed PNG tRNS chunk before PLTE"));
                        };
                        if cdata.len() > pal.len() {
                            return Err(invalid_asset(asset_name, "indexed PNG tRNS exceeds PLTE length"));
                        }
                    }
                    4 | 6 => {
                        return Err(invalid_asset(
                            asset_name,
                            format!("PNG tRNS chunk is forbidden for color_type={color_type}"),
                        ));
                    }
                    _ => return Err(invalid_asset(asset_name, "unsupported PNG color type")),
                }
                trns_data = Some(cdata.to_vec());
            }
            b"IDAT" => {
                if ihdr.is_none() {
                    return Err(invalid_asset(asset_name, "PNG IDAT before IHDR"));
                }
                if idat_finished {
                    return Err(invalid_asset(asset_name, "non-contiguous PNG IDAT chunks"));
                }
                idat_started = true;
                if idat.len().saturating_add(cdata.len()) > MAX_LOGO_BYTES {
                    return Err(invalid_asset(asset_name, "PNG IDAT payload exceeds compressed limit"));
                }
                idat.extend_from_slice(cdata);
            }
            b"IEND" => {
                if !cdata.is_empty() {
                    return Err(invalid_asset(asset_name, "PNG IEND chunk must be empty"));
                }
                if pos != bytes.len() {
                    return Err(invalid_asset(asset_name, "trailing bytes after PNG IEND chunk"));
                }
                saw_iend = true;
                break;
            }
            _ => {
                // Reject unknown critical chunks (bit 5 of first byte clear).
                if (ctype[0] & 0x20) == 0 {
                    return Err(invalid_asset(asset_name, "unsupported critical PNG chunk"));
                }
            }
        }
    }

    if !saw_iend {
        return Err(invalid_asset(asset_name, "PNG missing IEND chunk"));
    }
    if idat.is_empty() {
        return Err(invalid_asset(asset_name, "PNG missing IDAT image data"));
    }
    let (width, height, _bit_depth, color_type) =
        ihdr.ok_or_else(|| invalid_asset(asset_name, "PNG missing IHDR chunk"))?;
    if color_type == 3 && palette.is_none() {
        return Err(invalid_asset(asset_name, "indexed PNG missing PLTE chunk"));
    }

    let channels: usize = match color_type {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Err(invalid_asset(asset_name, "unsupported PNG color type")),
    };
    let row_bytes = (width as usize)
        .checked_mul(channels)
        .ok_or_else(|| invalid_asset(asset_name, "PNG row byte length overflow"))?;
    let stride_with_filter =
        row_bytes.checked_add(1).ok_or_else(|| invalid_asset(asset_name, "PNG scanline stride overflow"))?;
    let expected_raw = (height as usize)
        .checked_mul(stride_with_filter)
        .ok_or_else(|| invalid_asset(asset_name, "PNG raw image size overflow"))?;
    if expected_raw > MAX_DECOMPRESSED_BYTES {
        return Err(invalid_asset(asset_name, "PNG decoded scanline buffer exceeds memory bound"));
    }

    let raw = zlib_decompress(&idat, expected_raw.min(MAX_DECOMPRESSED_BYTES))
        .map_err(|e| invalid_asset(asset_name, format!("PNG zlib decode failed: {e}")))?;
    if raw.len() != expected_raw {
        return Err(invalid_asset(
            asset_name,
            format!("PNG decompressed length {} != expected {}", raw.len(), expected_raw),
        ));
    }

    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| invalid_asset(asset_name, "PNG pixel count overflow"))?;
    let out_len = pixel_count.checked_mul(4).ok_or_else(|| invalid_asset(asset_name, "PNG RGBA buffer overflow"))?;
    let mut pixels = Vec::with_capacity(out_len);
    let mut prev_row = vec![0u8; row_bytes];
    let mut cur_row = vec![0u8; row_bytes];

    let trns_gray: Option<u16> = match (color_type, trns_data.as_deref()) {
        (0, Some(t)) if t.len() == 2 => Some(u16::from_be_bytes([t[0], t[1]])),
        (0, Some(_)) => return Err(invalid_asset(asset_name, "invalid grayscale PNG tRNS chunk")),
        _ => None,
    };
    let trns_rgb: Option<[u16; 3]> = match (color_type, trns_data.as_deref()) {
        (2, Some(t)) if t.len() == 6 => {
            Some([u16::from_be_bytes([t[0], t[1]]), u16::from_be_bytes([t[2], t[3]]), u16::from_be_bytes([t[4], t[5]])])
        }
        (2, Some(_)) => return Err(invalid_asset(asset_name, "invalid RGB PNG tRNS chunk")),
        _ => None,
    };

    for row_idx in 0..(height as usize) {
        let base = row_idx * stride_with_filter;
        let filter_type = raw[base];
        let src = &raw[base + 1..base + stride_with_filter];
        unfilter_row(filter_type, src, &prev_row, &mut cur_row, channels)
            .map_err(|msg| invalid_asset(asset_name, msg))?;

        match color_type {
            0 => {
                for &g in &cur_row {
                    let a = if trns_gray == Some(u16::from(g)) { 0 } else { 255 };
                    pixels.extend_from_slice(&[g, g, g, a]);
                }
            }
            2 => {
                for rgb in cur_row.as_chunks::<3>().0 {
                    let key = [u16::from(rgb[0]), u16::from(rgb[1]), u16::from(rgb[2])];
                    let a = if trns_rgb == Some(key) { 0 } else { 255 };
                    pixels.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
                }
            }
            3 => {
                let pal = palette.as_ref().ok_or_else(|| invalid_asset(asset_name, "missing PLTE"))?;
                let trns = trns_data.as_deref().unwrap_or(&[]);
                for &idx_u8 in &cur_row {
                    let idx = usize::from(idx_u8);
                    let rgb =
                        *pal.get(idx).ok_or_else(|| invalid_asset(asset_name, "PNG palette index out of bounds"))?;
                    let a = trns.get(idx).copied().unwrap_or(255);
                    pixels.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
                }
            }
            4 => {
                for ga in cur_row.as_chunks::<2>().0 {
                    pixels.extend_from_slice(&[ga[0], ga[0], ga[0], ga[1]]);
                }
            }
            6 => pixels.extend_from_slice(&cur_row),
            _ => return Err(invalid_asset(asset_name, "unsupported PNG color type")),
        }

        prev_row.copy_from_slice(&cur_row);
    }

    Ok(DecodedLogo::RasterRgba { width, height, pixels })
}

fn unfilter_row(filter_type: u8, src: &[u8], prev: &[u8], dst: &mut [u8], bpp: usize) -> Result<(), &'static str> {
    match filter_type {
        0 => dst.copy_from_slice(src),
        1 => {
            for i in 0..src.len() {
                let a = if i >= bpp { dst[i - bpp] } else { 0 };
                dst[i] = src[i].wrapping_add(a);
            }
        }
        2 => {
            for i in 0..src.len() {
                dst[i] = src[i].wrapping_add(prev[i]);
            }
        }
        3 => {
            for i in 0..src.len() {
                let a = if i >= bpp { u16::from(dst[i - bpp]) } else { 0 };
                let b = u16::from(prev[i]);
                dst[i] = src[i].wrapping_add(((a + b) / 2) as u8);
            }
        }
        4 => {
            for i in 0..src.len() {
                let a = if i >= bpp { dst[i - bpp] } else { 0 };
                let b = prev[i];
                let c = if i >= bpp { prev[i - bpp] } else { 0 };
                dst[i] = src[i].wrapping_add(paeth_predictor(a, b, c));
            }
        }
        _ => return Err("unknown PNG scanline filter type"),
    }
    Ok(())
}

fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let ai = i32::from(a);
    let bi = i32::from(b);
    let ci = i32::from(c);
    let p = ai + bi - ci;
    let pa = (p - ai).abs();
    let pb = (p - bi).abs();
    let pc = (p - ci).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

// ------------------------------------------------------------------ bounded RFC 1950 / 1951 inflate

const LEN_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const MAX_HUFF_BITS: usize = 15;

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for chunk in data.chunks(5552) {
        for &b in chunk {
            s1 += u32::from(b);
            s2 += s1;
        }
        s1 %= MOD;
        s2 %= MOD;
    }
    (s2 << 16) | s1
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    nbits: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, buf: 0, nbits: 0 }
    }

    fn ensure(&mut self, n: u8) -> Result<(), &'static str> {
        while self.nbits < n {
            let b = *self.data.get(self.pos).ok_or("truncated deflate stream")?;
            self.pos += 1;
            self.buf |= u32::from(b) << self.nbits;
            self.nbits += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u8) -> Result<u32, &'static str> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let val = self.buf & ((1u32 << n) - 1);
        self.buf >>= n;
        self.nbits -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let drop = self.nbits & 7;
        self.buf >>= drop;
        self.nbits -= drop;
    }

    fn read_u16_le(&mut self) -> Result<u16, &'static str> {
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }

    fn read_exact_bytes(&mut self, len: usize) -> Result<Vec<u8>, &'static str> {
        self.align_byte();
        let mut out = Vec::with_capacity(len);
        while out.len() < len && self.nbits >= 8 {
            out.push((self.buf & 0xFF) as u8);
            self.buf >>= 8;
            self.nbits -= 8;
        }
        let rem = len - out.len();
        let end = self.pos.checked_add(rem).ok_or("truncated stored deflate block")?;
        let slice = self.data.get(self.pos..end).ok_or("truncated stored deflate block")?;
        self.pos = end;
        out.extend_from_slice(slice);
        Ok(out)
    }

    fn remaining_bytes(&mut self) -> &'a [u8] {
        self.align_byte();
        let rewind = usize::from(self.nbits / 8);
        self.pos = self.pos.saturating_sub(rewind);
        self.buf = 0;
        self.nbits = 0;
        &self.data[self.pos..]
    }
}

struct HuffTable {
    counts: [u16; MAX_HUFF_BITS + 1],
    symbols: Vec<u16>,
    max_bits: u8,
}

impl HuffTable {
    fn from_lengths(lengths: &[u8]) -> Result<Self, &'static str> {
        let mut counts = [0u16; MAX_HUFF_BITS + 1];
        let mut max_bits = 0u8;
        for &len in lengths {
            if usize::from(len) > MAX_HUFF_BITS {
                return Err("invalid Huffman code length");
            }
            if len > 0 {
                counts[usize::from(len)] = counts[usize::from(len)].checked_add(1).ok_or("Huffman count overflow")?;
                if len > max_bits {
                    max_bits = len;
                }
            }
        }
        if max_bits == 0 {
            return Ok(Self { counts, symbols: Vec::new(), max_bits: 0 });
        }
        let mut left: i32 = 1;
        for &c in &counts[1..=usize::from(max_bits)] {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return Err("oversubscribed Huffman table");
            }
        }
        let mut offsets = [0usize; MAX_HUFF_BITS + 1];
        let mut total = 0usize;
        for b in 1..=usize::from(max_bits) {
            offsets[b] = total;
            total += usize::from(counts[b]);
        }
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[usize::from(len)];
                symbols[idx] = sym as u16;
                offsets[usize::from(len)] += 1;
            }
        }
        Ok(Self { counts, symbols, max_bits })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, &'static str> {
        if self.max_bits == 0 {
            return Err("empty Huffman table");
        }
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for len in 1..=usize::from(self.max_bits) {
            code |= br.read_bits(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                return self.symbols.get(index + (code - first) as usize).copied().ok_or("invalid Huffman symbol");
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid Huffman code")
    }
}

fn fixed_tables() -> Result<(HuffTable, HuffTable), &'static str> {
    let mut ll = [0u8; 288];
    ll[..144].fill(8);
    ll[144..256].fill(9);
    ll[256..280].fill(7);
    ll[280..288].fill(8);
    let dist = [5u8; 32];
    Ok((HuffTable::from_lengths(&ll)?, HuffTable::from_lengths(&dist)?))
}

fn read_dynamic_tables(br: &mut BitReader<'_>) -> Result<(HuffTable, HuffTable), &'static str> {
    const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let hlit = br.read_bits(5)? as usize + 257;
    let hdist = br.read_bits(5)? as usize + 1;
    let hclen = br.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 32 {
        return Err("invalid dynamic Huffman header");
    }
    let mut cl_lens = [0u8; 19];
    for &idx in CL_ORDER.iter().take(hclen) {
        cl_lens[idx] = br.read_bits(3)? as u8;
    }
    let cl_table = HuffTable::from_lengths(&cl_lens)?;
    let total = hlit + hdist;
    let mut lens = Vec::with_capacity(total);
    while lens.len() < total {
        let sym = cl_table.decode(br)?;
        match sym {
            0..=15 => lens.push(sym as u8),
            16 => {
                let prev = *lens.last().ok_or("repeat-previous with no preceding length")?;
                let repeat = br.read_bits(2)? as usize + 3;
                if lens.len() + repeat > total {
                    return Err("dynamic Huffman length overflow");
                }
                lens.resize(lens.len() + repeat, prev);
            }
            17 => {
                let repeat = br.read_bits(3)? as usize + 3;
                if lens.len() + repeat > total {
                    return Err("dynamic Huffman length overflow");
                }
                lens.resize(lens.len() + repeat, 0);
            }
            18 => {
                let repeat = br.read_bits(7)? as usize + 11;
                if lens.len() + repeat > total {
                    return Err("dynamic Huffman length overflow");
                }
                lens.resize(lens.len() + repeat, 0);
            }
            _ => return Err("invalid code-length symbol"),
        }
    }
    Ok((HuffTable::from_lengths(&lens[..hlit])?, HuffTable::from_lengths(&lens[hlit..])?))
}

fn inflate_huffman_block(
    br: &mut BitReader<'_>,
    lit_table: &HuffTable,
    dist_table: &HuffTable,
    out: &mut Vec<u8>,
    max_out: usize,
) -> Result<(), &'static str> {
    loop {
        let sym = lit_table.decode(br)?;
        match sym {
            0..=255 => {
                if out.len() >= max_out {
                    return Err("decompressed stream exceeds maximum bound");
                }
                out.push(sym as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let li = usize::from(sym - 257);
                let length = usize::from(LEN_BASE[li]) + br.read_bits(LEN_EXTRA[li])? as usize;
                let dsym = dist_table.decode(br)? as usize;
                if dsym >= DIST_BASE.len() {
                    return Err("invalid deflate back-reference distance code");
                }
                let dist = usize::from(DIST_BASE[dsym]) + br.read_bits(DIST_EXTRA[dsym])? as usize;
                if dist == 0 || dist > out.len() {
                    return Err("invalid deflate back-reference distance");
                }
                if out.len().saturating_add(length) > max_out {
                    return Err("decompressed stream exceeds maximum bound");
                }
                for _ in 0..length {
                    let b = out[out.len() - dist];
                    out.push(b);
                }
            }
            _ => return Err("invalid deflate literal/length symbol"),
        }
    }
}

fn inflate_raw(br: &mut BitReader<'_>, max_out: usize) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    let mut cached_fixed: Option<(HuffTable, HuffTable)> = None;
    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                br.align_byte();
                let len = br.read_u16_le()?;
                let nlen = br.read_u16_le()?;
                if len != !nlen {
                    return Err("corrupt stored deflate block header");
                }
                let len_usize = usize::from(len);
                if out.len().saturating_add(len_usize) > max_out {
                    return Err("decompressed stream exceeds maximum bound");
                }
                let bytes = br.read_exact_bytes(len_usize)?;
                out.extend_from_slice(&bytes);
            }
            1 => {
                if cached_fixed.is_none() {
                    cached_fixed = Some(fixed_tables()?);
                }
                let Some((lit_table, dist_table)) = cached_fixed.as_ref() else {
                    return Err("missing fixed Huffman tables");
                };
                inflate_huffman_block(br, lit_table, dist_table, &mut out, max_out)?;
            }
            2 => {
                let (lit_table, dist_table) = read_dynamic_tables(br)?;
                inflate_huffman_block(br, &lit_table, &dist_table, &mut out, max_out)?;
            }
            _ => return Err("invalid deflate block type"),
        }
        if bfinal != 0 {
            break;
        }
    }
    Ok(out)
}

fn zlib_decompress(data: &[u8], max_out: usize) -> Result<Vec<u8>, &'static str> {
    if data.len() < 6 {
        return Err("truncated zlib stream");
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf & 0x0F) != 8 || (cmf >> 4) > 7 {
        return Err("invalid zlib compression header");
    }
    if ((u16::from(cmf) << 8) | u16::from(flg)) % 31 != 0 || (flg & 0x20) != 0 {
        return Err("invalid zlib header flags");
    }
    let mut br = BitReader::new(&data[2..]);
    let out = inflate_raw(&mut br, max_out)?;
    let rem = br.remaining_bytes();
    if rem.len() != 4 {
        return Err("invalid zlib Adler-32 trailer length");
    }
    let expected = u32::from_be_bytes([rem[0], rem[1], rem[2], rem[3]]);
    if adler32(&out) != expected {
        return Err("zlib Adler-32 checksum mismatch");
    }
    Ok(out)
}

// ------------------------------------------------------------------ bounded SVG validator

const FORBIDDEN_SVG_TAGS: &[&str] = &[
    "script",
    "style",
    "foreignobject",
    "iframe",
    "frame",
    "frameset",
    "object",
    "embed",
    "applet",
    "set",
    "animate",
    "animatetransform",
    "animatemotion",
    "animatecolor",
    "mpath",
    "discard",
    "handler",
    "listener",
    "feimage",
    "tref",
    "link",
    "meta",
    "base",
    "audio",
    "video",
    "source",
    "track",
];

fn decode_svg(trimmed: &str, asset_name: &str) -> Result<DecodedLogo, ThemeTokenError> {
    for ch in trimmed.chars() {
        let code = u32::from(ch);
        if (code < 0x20 && !matches!(ch, '\t' | '\n' | '\r')) || code == 0x7F {
            return Err(invalid_asset(asset_name, "SVG contains forbidden control character"));
        }
    }

    let bytes = trimmed.as_bytes();
    let mut pos = 0usize;
    let mut stack: Vec<String> = Vec::new();
    let mut element_count = 0usize;
    let mut saw_root = false;
    let mut root_closed = false;
    let mut root_dims: Option<(u32, u32)> = None;

    while pos < bytes.len() {
        skip_ws(bytes, &mut pos);
        if pos >= bytes.len() {
            break;
        }
        if bytes[pos] != b'<' {
            if stack.is_empty() {
                return Err(invalid_asset(asset_name, "unexpected text outside root <svg> element"));
            }
            // Scan text node up to next '<', checking XML entity syntax.
            let text_start = pos;
            while pos < bytes.len() && bytes[pos] != b'<' {
                pos += 1;
            }
            validate_xml_entities(&trimmed[text_start..pos], asset_name)?;
            continue;
        }

        // XML comment `<!-- ... -->` (XML 1.0 §2.5 + HTML5 abrupt-close smuggling defense)
        if bytes[pos..].starts_with(b"<!--") {
            let after_open = pos + 4;
            let Some(rel_end) = trimmed[after_open..].find("-->") else {
                return Err(invalid_asset(asset_name, "unterminated XML comment in SVG"));
            };
            let body = &trimmed[after_open..after_open + rel_end];
            if body.starts_with('>') || body.starts_with("->") || body.ends_with('-') || body.contains("--") {
                return Err(invalid_asset(asset_name, "malformed XML comment in SVG"));
            }
            pos = after_open + rel_end + 3;
            continue;
        }

        // Processing instruction `<?...?>` (only `<?xml ...?>` before root allowed; forbid `<?xml-stylesheet`)
        if bytes[pos..].starts_with(b"<?") {
            let after_open = pos + 2;
            let Some(rel_end) = trimmed[after_open..].find("?>") else {
                return Err(invalid_asset(asset_name, "unterminated processing instruction in SVG"));
            };
            let pi_body = &trimmed[after_open..after_open + rel_end];
            if pi_body.as_bytes().first().is_some_and(u8::is_ascii_whitespace)
                || pi_body.contains('<')
                || pi_body.contains('>')
            {
                return Err(invalid_asset(asset_name, "malformed SVG processing instruction"));
            }
            let target = pi_body.split_whitespace().next().unwrap_or("");
            let target_lower = target.to_ascii_lowercase();
            if target_lower == "xml-stylesheet" || target_lower != "xml" || saw_root {
                return Err(invalid_asset(asset_name, format!("forbidden SVG processing instruction `<?{target}`")));
            }
            pos = after_open + rel_end + 2;
            continue;
        }

        // Declaration `<!...>` (forbid DOCTYPE, ENTITY, CDATA, etc.)
        if bytes[pos..].starts_with(b"<!") {
            return Err(invalid_asset(asset_name, "forbidden XML declaration (`<!DOCTYPE`/`<!ENTITY`) in SVG"));
        }

        // Closing tag `</name>`
        if bytes[pos..].starts_with(b"</") {
            pos += 2;
            let name = parse_xml_name(trimmed, &mut pos, asset_name)?;
            skip_ws(bytes, &mut pos);
            if bytes.get(pos) != Some(&b'>') {
                return Err(invalid_asset(asset_name, format!("malformed closing tag </{name}>")));
            }
            pos += 1;
            let Some(expected) = stack.pop() else {
                return Err(invalid_asset(asset_name, format!("unexpected closing tag </{name}>")));
            };
            if expected != name {
                return Err(invalid_asset(
                    asset_name,
                    format!("mismatched SVG closing tag: expected </{expected}>, got </{name}>"),
                ));
            }
            if stack.is_empty() {
                root_closed = true;
            }
            continue;
        }

        // Opening or self-closing element `<name attrs...>`
        if root_closed {
            return Err(invalid_asset(asset_name, "unexpected extra element after root </svg>"));
        }
        pos += 1;
        let name = parse_xml_name(trimmed, &mut pos, asset_name)?;
        let local_lower = local_name(&name).to_ascii_lowercase();
        if FORBIDDEN_SVG_TAGS.contains(&local_lower.as_str()) {
            return Err(invalid_asset(asset_name, format!("forbidden SVG element <{name}>")));
        }

        element_count += 1;
        if element_count > MAX_SVG_ELEMENTS {
            return Err(invalid_asset(asset_name, format!("SVG exceeds {MAX_SVG_ELEMENTS} element limit")));
        }

        if !saw_root {
            if local_lower != "svg" {
                return Err(invalid_asset(asset_name, format!("SVG root element must be <svg>, got <{name}>")));
            }
            saw_root = true;
        }

        let mut attrs = Vec::new();
        let mut seen_attr_names = BTreeSet::new();
        let mut self_closing = false;

        loop {
            skip_ws(bytes, &mut pos);
            if pos >= bytes.len() {
                return Err(invalid_asset(asset_name, format!("unterminated SVG tag <{name}>")));
            }
            if bytes[pos] == b'>' {
                pos += 1;
                break;
            }
            if bytes[pos..].starts_with(b"/>") {
                pos += 2;
                self_closing = true;
                break;
            }
            if attrs.len() >= MAX_SVG_ATTRS {
                return Err(invalid_asset(
                    asset_name,
                    format!("SVG element <{name}> exceeds {MAX_SVG_ATTRS} attributes"),
                ));
            }
            let attr_name = parse_xml_name(trimmed, &mut pos, asset_name)?;
            if !seen_attr_names.insert(attr_name.clone()) {
                return Err(invalid_asset(asset_name, format!("duplicate attribute `{attr_name}` on <{name}>")));
            }
            skip_ws(bytes, &mut pos);
            if bytes.get(pos) != Some(&b'=') {
                return Err(invalid_asset(asset_name, format!("missing '=' after attribute `{attr_name}`")));
            }
            pos += 1;
            skip_ws(bytes, &mut pos);
            let Some(&quote) = bytes.get(pos) else {
                return Err(invalid_asset(asset_name, format!("unterminated attribute `{attr_name}`")));
            };
            if quote != b'"' && quote != b'\'' {
                return Err(invalid_asset(asset_name, format!("attribute `{attr_name}` must be quoted")));
            }
            pos += 1;
            let val_start = pos;
            while pos < bytes.len() && bytes[pos] != quote {
                if bytes[pos] == b'<' {
                    return Err(invalid_asset(asset_name, format!("raw '<' inside attribute `{attr_name}`")));
                }
                pos += 1;
            }
            if pos >= bytes.len() {
                return Err(invalid_asset(asset_name, format!("unterminated string for attribute `{attr_name}`")));
            }
            let raw_val = &trimmed[val_start..pos];
            pos += 1;

            let unescaped = decode_xml_entities(raw_val, asset_name)?;
            validate_svg_attribute(&attr_name, &unescaped, asset_name)?;
            attrs.push((attr_name, unescaped));
        }

        if root_dims.is_none() && local_lower == "svg" && stack.is_empty() {
            root_dims = Some(extract_svg_dimensions(&attrs, asset_name)?);
        }

        if stack.len().saturating_add(1) > MAX_SVG_DEPTH {
            return Err(invalid_asset(asset_name, format!("SVG nesting depth exceeds {MAX_SVG_DEPTH}")));
        }
        if !self_closing {
            stack.push(name);
        } else if stack.is_empty() {
            root_closed = true;
        }
    }

    if !saw_root || !root_closed || !stack.is_empty() {
        return Err(invalid_asset(asset_name, "SVG document is incomplete or has unclosed elements"));
    }
    let (width, height) = root_dims.ok_or_else(|| invalid_asset(asset_name, "SVG missing valid root dimensions"))?;
    Ok(DecodedLogo::VectorSvg { width, height, canonical_svg: trimmed.trim().to_string() })
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\n' | b'\r') {
        *pos += 1;
    }
}

fn local_name(qname: &str) -> &str {
    qname.rsplit_once(':').map_or(qname, |(_, local)| local)
}

fn parse_xml_name(src: &str, pos: &mut usize, asset_name: &str) -> Result<String, ThemeTokenError> {
    let bytes = src.as_bytes();
    let start = *pos;
    let Some(&first) = bytes.get(start) else {
        return Err(invalid_asset(asset_name, "unexpected EOF reading XML name"));
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return Err(invalid_asset(asset_name, "invalid start byte in XML identifier"));
    }
    *pos += 1;
    let mut saw_colon = false;
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b':' {
            if saw_colon {
                return Err(invalid_asset(asset_name, "invalid multiple colons in XML QName"));
            }
            saw_colon = true;
            *pos += 1;
            let Some(&local_start) = bytes.get(*pos) else {
                return Err(invalid_asset(asset_name, "dangling colon in XML QName"));
            };
            if !(local_start.is_ascii_alphabetic() || local_start == b'_') {
                return Err(invalid_asset(asset_name, "invalid local name after colon in XML QName"));
            }
            *pos += 1;
        } else if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') {
            *pos += 1;
        } else {
            break;
        }
    }
    Ok(src[start..*pos].to_string())
}

fn validate_xml_entities(text: &str, asset_name: &str) -> Result<(), ThemeTokenError> {
    let _ = decode_xml_entities(text, asset_name)?;
    Ok(())
}

fn decode_xml_entities(text: &str, asset_name: &str) -> Result<String, ThemeTokenError> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            return Err(invalid_asset(asset_name, "unterminated XML entity reference"));
        };
        let entity = &after[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            num if num.starts_with('#') => {
                let code = if let Some(hex) = num.strip_prefix("#x").or_else(|| num.strip_prefix("#X")) {
                    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(invalid_asset(asset_name, "invalid hex character reference"));
                    }
                    u32::from_str_radix(hex, 16)
                        .map_err(|_| invalid_asset(asset_name, "invalid hex character reference"))?
                } else {
                    let dec = &num[1..];
                    if dec.is_empty() || !dec.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(invalid_asset(asset_name, "invalid decimal character reference"));
                    }
                    dec.parse::<u32>().map_err(|_| invalid_asset(asset_name, "invalid decimal character reference"))?
                };
                if code == 0 || (code < 0x20 && !matches!(code, 0x09 | 0x0A | 0x0D)) || code == 0x7F {
                    return Err(invalid_asset(asset_name, "forbidden control character entity in SVG"));
                }
                let ch = char::from_u32(code).ok_or_else(|| invalid_asset(asset_name, "invalid Unicode scalar"))?;
                out.push(ch);
            }
            _ => return Err(invalid_asset(asset_name, format!("unknown XML entity `&{entity};`"))),
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn validate_svg_attribute(attr_name: &str, value: &str, asset_name: &str) -> Result<(), ThemeTokenError> {
    let lower_name = attr_name.to_ascii_lowercase();
    let local_lower = local_name(&lower_name);
    if local_lower.starts_with("on") && local_lower.len() > 2 {
        return Err(invalid_asset(asset_name, format!("forbidden SVG event handler attribute `{attr_name}`")));
    }
    if matches!(local_lower, "srcdoc" | "srcset" | "action" | "formaction" | "poster" | "ping" | "codebase" | "usemap")
    {
        return Err(invalid_asset(asset_name, format!("forbidden SVG resource attribute `{attr_name}`")));
    }

    // Allow XML namespace declarations (`xmlns` / `xmlns:*`) for standard SVG namespace URIs only.
    if lower_name == "xmlns" || lower_name.starts_with("xmlns:") {
        let trimmed = value.trim();
        let allowed_ns = matches!(
            trimmed,
            "http://www.w3.org/2000/svg"
                | "https://www.w3.org/2000/svg"
                | "http://www.w3.org/1999/xlink"
                | "http://www.w3.org/XML/1998/namespace"
        );
        if !allowed_ns {
            return Err(invalid_asset(asset_name, format!("disallowed XML namespace URI in `{attr_name}`")));
        }
        return Ok(());
    }

    // Reject CSS backslash escapes and CSS comments in `style` and CSS-parsed presentation attributes.
    if matches!(
        local_lower,
        "style"
            | "fill"
            | "stroke"
            | "filter"
            | "clip-path"
            | "mask"
            | "marker"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "cursor"
            | "background"
            | "background-image"
    ) && (value.contains('\\') || value.contains("/*") || value.contains("*/"))
    {
        return Err(invalid_asset(
            asset_name,
            format!("forbidden CSS escape or comment in SVG attribute `{attr_name}`"),
        ));
    }

    // Strip whitespace when scanning for obfuscated URI schemes.
    let compact: String = value.chars().filter(|c| !c.is_ascii_whitespace()).map(|c| c.to_ascii_lowercase()).collect();
    for forbidden in ["javascript:", "vbscript:", "http://", "https://", "file://", "ftp://", "data:", "blob:", "//"] {
        if compact.contains(forbidden) {
            return Err(invalid_asset(
                asset_name,
                format!("forbidden external or scripted URI (`{forbidden}`) in SVG attribute `{attr_name}`"),
            ));
        }
    }

    if local_lower == "href" || local_lower == "src" {
        let trimmed = value.trim();
        validate_local_fragment_ref(trimmed, attr_name, asset_name)?;
    }

    if local_lower == "style" {
        for forbidden_css in
            ["@import", "expression(", "behavior:", "-moz-binding", "image-set(", "-webkit-image-set(", "image("]
        {
            if compact.contains(forbidden_css) {
                return Err(invalid_asset(
                    asset_name,
                    format!("forbidden CSS construct (`{forbidden_css}`) in SVG `style` attribute"),
                ));
            }
        }
    }

    // Enforce local fragment-only `url(#id)` across EVERY SVG attribute (`fill`, `stroke`,
    // `filter`, `clip-path`, `mask`, `marker-*`, `style`, etc.).
    validate_svg_url_references(attr_name, value, asset_name)?;

    Ok(())
}

fn validate_local_fragment_ref(target: &str, attr_name: &str, asset_name: &str) -> Result<(), ThemeTokenError> {
    let Some(frag) = target.strip_prefix('#') else {
        return Err(invalid_asset(
            asset_name,
            format!("SVG `{attr_name}` must reference a local `#id`, not external resource"),
        ));
    };
    if frag.is_empty() || !frag.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return Err(invalid_asset(asset_name, format!("SVG `{attr_name}` has invalid local `#id` fragment reference")));
    }
    Ok(())
}

fn validate_svg_url_references(attr_name: &str, value: &str, asset_name: &str) -> Result<(), ThemeTokenError> {
    let lower = value.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut search = 0usize;

    while let Some(rel) = lower[search..].find("url(") {
        let idx = search + rel;
        let preceded_by_ident =
            idx > 0 && (bytes[idx - 1].is_ascii_alphanumeric() || matches!(bytes[idx - 1], b'_' | b'-'));
        if preceded_by_ident {
            search = idx + 4;
            continue;
        }

        let after_open = idx + 4;
        let Some(rel_close) = lower[after_open..].find(')') else {
            return Err(invalid_asset(
                asset_name,
                format!("unterminated `url(...)` reference in SVG attribute `{attr_name}`"),
            ));
        };
        let raw_arg = &value[after_open..after_open + rel_close];
        let trimmed = raw_arg.trim();

        let unquoted = if let Some(inner) = trimmed.strip_prefix('"') {
            let Some(inner) = inner.strip_suffix('"') else {
                return Err(invalid_asset(
                    asset_name,
                    format!("malformed quoted `url(...)` in SVG attribute `{attr_name}`"),
                ));
            };
            inner.trim()
        } else if let Some(inner) = trimmed.strip_prefix('\'') {
            let Some(inner) = inner.strip_suffix('\'') else {
                return Err(invalid_asset(
                    asset_name,
                    format!("malformed quoted `url(...)` in SVG attribute `{attr_name}`"),
                ));
            };
            inner.trim()
        } else {
            trimmed
        };

        validate_local_fragment_ref(unquoted, attr_name, asset_name)?;
        search = after_open + rel_close + 1;
    }
    Ok(())
}

fn extract_svg_dimensions(attrs: &[(String, String)], asset_name: &str) -> Result<(u32, u32), ThemeTokenError> {
    let mut vb_dims: Option<(f32, f32)> = None;
    let mut attr_w: Option<f32> = None;
    let mut attr_h: Option<f32> = None;

    for (name, val) in attrs {
        let local_lower = local_name(name).to_ascii_lowercase();
        match local_lower.as_str() {
            "viewbox" => {
                if vb_dims.is_some() {
                    return Err(invalid_asset(asset_name, "duplicate SVG viewBox attribute"));
                }
                let nums: Result<Vec<f32>, _> = val
                    .split(|c: char| c.is_ascii_whitespace() || c == ',')
                    .filter(|s| !s.is_empty())
                    .map(str::parse)
                    .collect();
                let nums = nums.map_err(|_| invalid_asset(asset_name, "invalid SVG viewBox coordinates"))?;
                if nums.len() != 4 || !nums.iter().all(|n| n.is_finite()) {
                    return Err(invalid_asset(asset_name, "SVG viewBox must have 4 finite numbers"));
                }
                let (w, h) = (nums[2], nums[3]);
                if w <= 0.0 || h <= 0.0 || w > MAX_SVG_VIEWBOX_DIM || h > MAX_SVG_VIEWBOX_DIM {
                    return Err(invalid_asset(
                        asset_name,
                        format!("SVG viewBox size {w}x{h} outside (0, {MAX_SVG_VIEWBOX_DIM}]"),
                    ));
                }
                vb_dims = Some((w, h));
            }
            "width" => {
                if attr_w.is_some() {
                    return Err(invalid_asset(asset_name, "duplicate SVG width attribute"));
                }
                let w = parse_svg_length(val, asset_name, "width")?;
                attr_w = Some(w);
            }
            "height" => {
                if attr_h.is_some() {
                    return Err(invalid_asset(asset_name, "duplicate SVG height attribute"));
                }
                let h = parse_svg_length(val, asset_name, "height")?;
                attr_h = Some(h);
            }
            _ => {}
        }
    }

    let (w, h) = match (vb_dims, attr_w, attr_h) {
        (Some(vb), _, _) => vb,
        (None, Some(w), Some(h)) => (w, h),
        _ => {
            return Err(invalid_asset(
                asset_name,
                "SVG root <svg> must specify a finite positive viewBox or width and height",
            ));
        }
    };
    Ok(((w.ceil() as u32).max(1), (h.ceil() as u32).max(1)))
}

fn parse_svg_length(raw: &str, asset_name: &str, field: &str) -> Result<f32, ThemeTokenError> {
    let trimmed = raw.trim();
    let num_str = trimmed.strip_suffix("px").unwrap_or(trimmed).trim();
    let val: f32 = num_str.parse().map_err(|_| invalid_asset(asset_name, format!("invalid SVG {field} {raw:?}")))?;
    if !val.is_finite() || val <= 0.0 || val > MAX_SVG_VIEWBOX_DIM {
        return Err(invalid_asset(asset_name, format!("SVG {field} {raw:?} outside (0, {MAX_SVG_VIEWBOX_DIM}]")));
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_stored_zlib(raw: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        let mut pos = 0usize;
        while pos < raw.len() || (raw.is_empty() && pos == 0) {
            let chunk_len = (raw.len() - pos).min(65535);
            let is_final = pos + chunk_len == raw.len();
            out.push(u8::from(is_final));
            let len_u16 = chunk_len as u16;
            out.extend_from_slice(&len_u16.to_le_bytes());
            out.extend_from_slice(&(!len_u16).to_le_bytes());
            out.extend_from_slice(&raw[pos..pos + chunk_len]);
            pos += chunk_len;
            if raw.is_empty() {
                break;
            }
        }
        out.extend_from_slice(&adler32(raw).to_be_bytes());
        out
    }

    fn png_chunk(ctype: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(ctype);
        out.extend_from_slice(data);
        let crc = crc32(&out[4..]);
        out.extend_from_slice(&crc.to_be_bytes());
        out
    }

    fn make_rgba_png(w: u32, h: u32, pixel: [u8; 4]) -> Vec<u8> {
        let mut out = PNG_SIGNATURE.to_vec();
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        let mut row = Vec::with_capacity(1 + (w as usize) * 4);
        row.push(0);
        for _ in 0..w {
            row.extend_from_slice(&pixel);
        }
        let mut raw = Vec::with_capacity((h as usize) * row.len());
        for _ in 0..h {
            raw.extend_from_slice(&row);
        }
        let z = build_stored_zlib(&raw);
        out.extend_from_slice(&png_chunk(b"IDAT", &z));
        out.extend_from_slice(&png_chunk(b"IEND", &[]));
        out
    }

    fn make_custom_png(w: u32, h: u32, color_type: u8, extra_chunks: &[(&[u8; 4], &[u8])], raw: &[u8]) -> Vec<u8> {
        let mut out = PNG_SIGNATURE.to_vec();
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);
        out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        for &(ctype, data) in extra_chunks {
            out.extend_from_slice(&png_chunk(ctype, data));
        }
        let z = build_stored_zlib(raw);
        out.extend_from_slice(&png_chunk(b"IDAT", &z));
        out.extend_from_slice(&png_chunk(b"IEND", &[]));
        out
    }

    struct BitWriter {
        out: Vec<u8>,
        buf: u32,
        nbits: u8,
    }

    impl BitWriter {
        fn new() -> Self {
            Self { out: Vec::new(), buf: 0, nbits: 0 }
        }

        fn write_bits(&mut self, val: u32, n: u8) {
            self.buf |= (val & ((1u32 << n) - 1)) << self.nbits;
            self.nbits += n;
            while self.nbits >= 8 {
                self.out.push((self.buf & 0xFF) as u8);
                self.buf >>= 8;
                self.nbits -= 8;
            }
        }

        fn write_bits_msb(&mut self, val: u32, n: u8) {
            for shift in (0..n).rev() {
                self.write_bits((val >> shift) & 1, 1);
            }
        }

        fn finish(mut self) -> Vec<u8> {
            if self.nbits > 0 {
                self.out.push((self.buf & 0xFF) as u8);
            }
            self.out
        }
    }

    #[test]
    fn decodes_valid_png_and_rejects_bad_crc_and_oversized() -> Result<(), ThemeTokenError> {
        let png = make_rgba_png(2, 2, [10, 20, 30, 255]);
        let decoded = decode_logo_bytes(&png, "brand.png")?;
        assert_eq!(
            decoded,
            DecodedLogo::RasterRgba {
                width: 2,
                height: 2,
                pixels: vec![10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255],
            }
        );

        let mut bad_crc = png.clone();
        let last = bad_crc.len() - 1;
        bad_crc[last] ^= 0xFF;
        assert!(matches!(decode_logo_bytes(&bad_crc, "bad.png"), Err(ThemeTokenError::InvalidAsset { .. })));

        let too_big = vec![0u8; MAX_LOGO_BYTES + 1];
        assert!(matches!(
            decode_logo_bytes(&too_big, "huge.png"),
            Err(ThemeTokenError::AssetTooLarge { bytes, limit: MAX_LOGO_BYTES, .. }) if bytes == MAX_LOGO_BYTES + 1
        ));
        Ok(())
    }

    #[test]
    fn svg_validator_accepts_clean_and_rejects_hostile_inputs() -> Result<(), ThemeTokenError> {
        let ok_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" fill="currentColor"/></svg>"#;
        let decoded = decode_logo_bytes(ok_svg, "mark.svg")?;
        assert_eq!(decoded.width(), 32);
        assert_eq!(decoded.height(), 32);

        let hostile: &[(&str, &[u8])] = &[
            ("script", b"<svg viewBox=\"0 0 10 10\"><script>alert(1)</script></svg>"),
            ("doctype", b"<!DOCTYPE svg><svg viewBox=\"0 0 10 10\"/>"),
            ("entity", b"<!ENTITY x \"y\"><svg viewBox=\"0 0 10 10\"/>"),
            ("onload", b"<svg viewBox=\"0 0 10 10\" onload=\"x()\"/>"),
            ("foreign", b"<svg viewBox=\"0 0 10 10\"><foreignObject/></svg>"),
            ("http_href", b"<svg viewBox=\"0 0 10 10\"><image href=\"https://example.invalid/x.png\"/></svg>"),
            ("js_uri", b"<svg viewBox=\"0 0 10 10\"><a href=\"javascript:alert(1)\"/></svg>"),
            ("data_uri", b"<svg viewBox=\"0 0 10 10\"><image href=\"data:image/png;base64,AA==\"/></svg>"),
            ("unbalanced", b"<svg viewBox=\"0 0 10 10\"><g></svg>"),
            ("no_dims", b"<svg><rect width=\"10\" height=\"10\"/></svg>"),
        ];
        for (name, bytes) in hostile {
            assert!(
                matches!(decode_logo_bytes(bytes, name), Err(ThemeTokenError::InvalidAsset { .. })),
                "expected hostile SVG `{name}` to be rejected"
            );
        }
        Ok(())
    }

    #[test]
    fn svg_accepts_legitimate_brand_marks_and_depth_32_leaf() -> Result<(), ThemeTokenError> {
        let rich_svg = br##"<?xml version="1.0" encoding="UTF-8"?>
<!-- Brand mark - clean --><!---->
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 64 64">
  <title>Acme &#65;&#x42;</title>
  <desc>Vector brand mark</desc>
  <defs>
    <linearGradient id="grad-1"><stop offset="0%" stop-color="currentColor"/></linearGradient>
    <radialGradient id="rad_2"><stop offset="100%" stop-color="currentColor"/></radialGradient>
    <clipPath id="clip.0"><rect x="0" y="0" width="64" height="64"/></clipPath>
    <mask id="mask-0"><circle cx="32" cy="32" r="24"/></mask>
    <path id="shape-1" d="M4 4 L60 60"/>
  </defs>
  <g clip-path="url(#clip.0)" mask="url('#mask-0')">
    <rect x="4" y="4" width="56" height="56" fill="url(#grad-1)" stroke="url(&quot;#grad-1&quot;)"/>
    <ellipse cx="32" cy="32" rx="16" ry="8" style="fill: url(#rad_2); opacity: 0.9;"/>
    <line x1="0" y1="0" x2="64" y2="64"/>
    <polyline points="0,0 16,16 32,0"/>
    <polygon points="8,8 56,8 32,56"/>
    <use href="#shape-1"/>
    <use xlink:href="#shape-1"/>
    <text x="8" y="20"><tspan>MM</tspan></text>
  </g>
</svg>"##;
        let decoded = decode_logo_bytes(rich_svg, "rich.svg")?;
        assert_eq!((decoded.width(), decoded.height()), (64, 64));

        // Exact depth-32 self-closing leaf: <svg> (1) + 30 <g> (31) + <rect/> (32) -> Ok.
        let mut d32 = String::from(r#"<svg viewBox="0 0 16 16">"#);
        for _ in 0..30 {
            d32.push_str("<g>");
        }
        d32.push_str(r#"<rect width="1" height="1"/>"#);
        for _ in 0..30 {
            d32.push_str("</g>");
        }
        d32.push_str("</svg>");
        let d32_dec = decode_logo_bytes(d32.as_bytes(), "d32.svg")?;
        assert_eq!((d32_dec.width(), d32_dec.height()), (16, 16));
        Ok(())
    }

    #[test]
    fn svg_rejects_content_security_bypasses_and_malformed_xml() -> Result<(), ThemeTokenError> {
        let mut d33 = String::from(r#"<svg viewBox="0 0 16 16">"#);
        for _ in 0..31 {
            d33.push_str("<g>");
        }
        d33.push_str(r#"<rect width="1" height="1"/>"#);
        for _ in 0..31 {
            d33.push_str("</g>");
        }
        d33.push_str("</svg>");

        let hostile: &[(&str, &[u8])] = &[
            ("style_import", br##"<svg viewBox="0 0 10 10"><style>@import url(http://evil)</style></svg>"##),
            ("style_bg", br##"<svg viewBox="0 0 10 10"><style>rect{background:url(https://evil/x.png)}</style></svg>"##),
            ("style_mixed_case", br##"<svg viewBox="0 0 10 10"><StYlE>rect{fill:red}</StYlE></svg>"##),
            ("comment_abrupt_1", br##"<!--><script>alert(1)</script><!--><svg viewBox="0 0 10 10"/>"##),
            ("comment_abrupt_2", br##"<!---><script>alert(1)</script><!---><svg viewBox="0 0 10 10"/>"##),
            ("comment_bang_close", br##"<!-- foo --!><script>alert(1)</script><!-- --><svg viewBox="0 0 10 10"/>"##),
            ("comment_trailing_dash", br##"<!-- foo ---><svg viewBox="0 0 10 10"/>"##),
            ("comment_five_dashes", br##"<!-----><svg viewBox="0 0 10 10"/>"##),
            ("pi_smuggle_gt", br##"<?xml ><script>alert(1)</script>?><svg viewBox="0 0 10 10"/>"##),
            ("pi_leading_ws", br##"<? xml version="1.0"?><svg viewBox="0 0 10 10"/>"##),
            ("css_esc_url", br##"<svg viewBox="0 0 10 10"><rect style="fill: url('https:\2f\2fattacker.example/x.svg#a')"/></svg>"##),
            ("css_esc_import", br##"<svg viewBox="0 0 10 10"><rect style="@\69mport 'https:\2f\2fattacker.example/x.css'"/></svg>"##),
            ("css_esc_expr", br##"<svg viewBox="0 0 10 10"><rect style="width: expr\65ssion(alert(1))"/></svg>"##),
            ("css_esc_scheme", br##"<svg viewBox="0 0 10 10"><rect style="background:url(https\3a \2f \2f evil/x.png)"/></svg>"##),
            ("css_entity_esc", br##"<svg viewBox="0 0 10 10"><rect style="background:url(https&#92;3a evil)"/></svg>"##),
            ("css_comment_expr", br##"<svg viewBox="0 0 10 10"><rect style="width: expr/**/ession(alert(1))"/></svg>"##),
            ("css_behavior", br##"<svg viewBox="0 0 10 10"><rect style="behavior: url(#x)"/></svg>"##),
            ("css_moz_binding", br##"<svg viewBox="0 0 10 10"><rect style="-moz-binding: url(#x)"/></svg>"##),
            ("css_image_set", br##"<svg viewBox="0 0 10 10"><rect style="background-image: image-set('evil.png' 1x)"/></svg>"##),
            ("css_filter_esc", br##"<svg viewBox="0 0 10 10"><rect filter="u\72l(evil.svg#f)"/></svg>"##),
            ("url_rel_style", br##"<svg viewBox="0 0 10 10"><rect style="background:url(evil.png)"/></svg>"##),
            ("url_multi_second_bad", br##"<svg viewBox="0 0 10 10"><rect style="fill:url(#ok);stroke:url(evil.svg#g)"/></svg>"##),
            ("url_ext_fill", br##"<svg viewBox="0 0 10 10"><rect fill="url(external.svg#g)"/></svg>"##),
            ("url_ext_filter", br##"<svg viewBox="0 0 10 10"><rect filter="url(external.svg#xss)"/></svg>"##),
            ("url_empty_frag", br##"<svg viewBox="0 0 10 10"><rect fill="url(#)"/></svg>"##),
            ("url_unclosed", br##"<svg viewBox="0 0 10 10"><rect fill="url(#grad"/></svg>"##),
            ("url_quote_smuggle", br##"<svg viewBox="0 0 10 10"><rect fill="url('#a' 'evil.png')"/></svg>"##),
            ("href_empty_frag", br##"<svg viewBox="0 0 10 10"><use href="#"/></svg>"##),
            ("blob_uri", br##"<svg viewBox="0 0 10 10"><rect fill="blob:https://evil/1"/></svg>"##),
            ("srcdoc_attr", br##"<svg viewBox="0 0 10 10"><rect srcdoc="x"/></svg>"##),
            ("animate", br##"<svg viewBox="0 0 10 10"><animate attributeName="x"/></svg>"##),
            ("animate_transform", br##"<svg viewBox="0 0 10 10"><animateTransform attributeName="transform"/></svg>"##),
            ("animate_motion", br##"<svg viewBox="0 0 10 10"><animateMotion path="M0 0"/></svg>"##),
            ("animate_color", br##"<svg viewBox="0 0 10 10"><animateColor attributeName="fill"/></svg>"##),
            ("discard", br##"<svg viewBox="0 0 10 10"><discard/></svg>"##),
            ("handler", br##"<svg viewBox="0 0 10 10"><handler/></svg>"##),
            ("listener", br##"<svg viewBox="0 0 10 10"><listener/></svg>"##),
            ("feimage", br##"<svg viewBox="0 0 10 10"><feImage/></svg>"##),
            ("link", br##"<svg viewBox="0 0 10 10"><link/></svg>"##),
            ("meta", br##"<svg viewBox="0 0 10 10"><meta/></svg>"##),
            ("base", br##"<svg viewBox="0 0 10 10"><base/></svg>"##),
            ("frame", br##"<svg viewBox="0 0 10 10"><frame/></svg>"##),
            ("frameset", br##"<svg viewBox="0 0 10 10"><frameset/></svg>"##),
            ("audio", br##"<svg viewBox="0 0 10 10"><audio/></svg>"##),
            ("video", br##"<svg viewBox="0 0 10 10"><video/></svg>"##),
            ("source", br##"<svg viewBox="0 0 10 10"><source/></svg>"##),
            ("depth_33_leaf", d33.as_bytes()),
            ("mixed_viewbox_nan", br##"<svg ViewBox="0 0 NaN 10" width="10" height="10"/>"##),
            ("dup_viewbox_case", br##"<svg viewBox="0 0 10 10" ViewBox="0 0 20 20"/>"##),
            ("dup_width_case", br##"<svg width="10" WIDTH="20" height="10"/>"##),
            ("plus_dec_ref", br##"<svg viewBox="0 0 10 10"><text>&#+65;</text></svg>"##),
            ("plus_hex_ref", br##"<svg viewBox="0 0 10 10"><text>&#x+41;</text></svg>"##),
            ("dangling_colon_tag", br##"<svg viewBox="0 0 10 10"><script:/></svg>"##),
            ("multi_colon_tag", br##"<svg viewBox="0 0 10 10"><a:b:c/></svg>"##),
        ];

        for &(name, payload) in hostile {
            assert!(
                matches!(decode_logo_bytes(payload, name), Err(ThemeTokenError::InvalidAsset { .. })),
                "expected hostile SVG `{name}` to be rejected"
            );
        }
        Ok(())
    }

    #[test]
    fn png_trns_checks_full_u16_and_enforces_chunk_color_type_rules() -> Result<(), ThemeTokenError> {
        // Grayscale (ct=0) with high byte != 0 ([0x01, 0x2A]) must stay opaque (alpha = 255).
        let gray_hi = make_custom_png(1, 1, 0, &[(b"tRNS", &[0x01, 0x2A])], &[0, 0x2A]);
        assert_eq!(
            decode_logo_bytes(&gray_hi, "gray_hi.png")?,
            DecodedLogo::RasterRgba { width: 1, height: 1, pixels: vec![0x2A, 0x2A, 0x2A, 255] }
        );
        // Grayscale (ct=0) exact match ([0x00, 0x2A]) becomes transparent (alpha = 0).
        let gray_lo = make_custom_png(1, 1, 0, &[(b"tRNS", &[0x00, 0x2A])], &[0, 0x2A]);
        assert_eq!(
            decode_logo_bytes(&gray_lo, "gray_lo.png")?,
            DecodedLogo::RasterRgba { width: 1, height: 1, pixels: vec![0x2A, 0x2A, 0x2A, 0] }
        );

        // RGB (ct=2) with high byte != 0 stays opaque; exact match becomes transparent.
        let rgb_hi =
            make_custom_png(1, 1, 2, &[(b"tRNS", &[0x01, 0x10, 0x00, 0x20, 0x00, 0x30])], &[0, 0x10, 0x20, 0x30]);
        assert_eq!(
            decode_logo_bytes(&rgb_hi, "rgb_hi.png")?,
            DecodedLogo::RasterRgba { width: 1, height: 1, pixels: vec![0x10, 0x20, 0x30, 255] }
        );
        let rgb_lo =
            make_custom_png(1, 1, 2, &[(b"tRNS", &[0x00, 0x10, 0x00, 0x20, 0x00, 0x30])], &[0, 0x10, 0x20, 0x30]);
        assert_eq!(
            decode_logo_bytes(&rgb_lo, "rgb_lo.png")?,
            DecodedLogo::RasterRgba { width: 1, height: 1, pixels: vec![0x10, 0x20, 0x30, 0] }
        );

        // Valid optional PLTE on ct=2 and ct=6 accepted.
        let rgb_opt_plte = make_custom_png(1, 1, 2, &[(b"PLTE", &[1, 2, 3])], &[0, 4, 5, 6]);
        assert_eq!(
            decode_logo_bytes(&rgb_opt_plte, "rgb_plte.png")?,
            DecodedLogo::RasterRgba { width: 1, height: 1, pixels: vec![4, 5, 6, 255] }
        );
        let rgba_opt_plte = make_custom_png(1, 1, 6, &[(b"PLTE", &[1, 2, 3])], &[0, 4, 5, 6, 7]);
        assert_eq!(
            decode_logo_bytes(&rgba_opt_plte, "rgba_plte.png")?,
            DecodedLogo::RasterRgba { width: 1, height: 1, pixels: vec![4, 5, 6, 7] }
        );

        // Invalid chunk color-type / ordering combinations rejected with InvalidAsset.
        let invalid_cases: &[(&str, Vec<u8>)] = &[
            ("plte_on_gray", make_custom_png(1, 1, 0, &[(b"PLTE", &[1, 2, 3])], &[0, 5])),
            ("plte_on_gray_alpha", make_custom_png(1, 1, 4, &[(b"PLTE", &[1, 2, 3])], &[0, 5, 255])),
            ("trns_on_gray_alpha", make_custom_png(1, 1, 4, &[(b"tRNS", &[0, 5])], &[0, 5, 255])),
            ("trns_on_rgba", make_custom_png(1, 1, 6, &[(b"tRNS", &[0, 5])], &[0, 1, 2, 3, 4])),
            ("trns_exceeds_plte", make_custom_png(1, 1, 3, &[(b"PLTE", &[1, 2, 3]), (b"tRNS", &[255, 128])], &[0, 0])),
            ("trns_before_plte", make_custom_png(1, 1, 3, &[(b"tRNS", &[128]), (b"PLTE", &[1, 2, 3])], &[0, 0])),
            ("non_alpha_chunk", make_custom_png(1, 1, 6, &[(b"t3s!", &[])], &[0, 1, 2, 3, 4])),
        ];
        for (name, bytes) in invalid_cases {
            assert!(
                matches!(decode_logo_bytes(bytes, name), Err(ThemeTokenError::InvalidAsset { .. })),
                "expected invalid PNG `{name}` to be rejected"
            );
        }
        Ok(())
    }

    #[test]
    fn png_deflate_accepts_hdist_31_and_reuses_fixed_tables_across_blocks() -> Result<(), ThemeTokenError> {
        // 1. Dynamic Huffman (BTYPE=10) with hdist=31 (RFC 1951 §3.2.7 permits 1..=32) for [0, 10, 20, 30, 40].
        let raw_dyn = [0u8, 10, 20, 30, 40];
        let mut bw = BitWriter::new();
        bw.write_bits(1, 1); // bfinal = 1
        bw.write_bits(2, 2); // btype = 10 (dynamic)
        bw.write_bits(0, 5); // hlit = 257
        bw.write_bits(30, 5); // hdist = 31 (index 30 present with length 0)
        bw.write_bits(15, 4); // hclen = 19
        const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
        for &idx in &CL_ORDER {
            let len = if idx <= 3 { 2 } else { 0 };
            bw.write_bits(len, 3);
        }
        // Complete lit/len code lengths: 0->2, 10->2, 20->3, 30->3, 40->3, 256->3 (all others 0).
        for sym in 0usize..257 {
            let l = match sym {
                0 | 10 => 2u32,
                20 | 30 | 40 | 256 => 3u32,
                _ => 0u32,
            };
            bw.write_bits_msb(l, 2);
        }
        // Distance lengths (hdist = 31): sym 0 -> 1, syms 1..31 -> 0.
        bw.write_bits_msb(1, 2);
        for _ in 1..31 {
            bw.write_bits_msb(0, 2);
        }
        // Canonical codes: 0->00(2), 10->01(2), 20->100(3), 30->101(3), 40->110(3), 256->111(3).
        bw.write_bits_msb(0b00, 2);
        bw.write_bits_msb(0b01, 2);
        bw.write_bits_msb(0b100, 3);
        bw.write_bits_msb(0b101, 3);
        bw.write_bits_msb(0b110, 3);
        bw.write_bits_msb(0b111, 3);
        let mut z_dyn = vec![0x78, 0x01];
        z_dyn.extend_from_slice(&bw.finish());
        z_dyn.extend_from_slice(&adler32(&raw_dyn).to_be_bytes());

        let mut png_dyn = PNG_SIGNATURE.to_vec();
        png_dyn.extend_from_slice(&png_chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]));
        png_dyn.extend_from_slice(&png_chunk(b"IDAT", &z_dyn));
        png_dyn.extend_from_slice(&png_chunk(b"IEND", &[]));
        assert_eq!(
            decode_logo_bytes(&png_dyn, "hdist31.png")?,
            DecodedLogo::RasterRgba { width: 1, height: 1, pixels: vec![10, 20, 30, 40] }
        );

        // 2. Multi-block Fixed Huffman (BTYPE=01 x2) reusing cached fixed tables for [0, 1, 2, 3, 4].
        let raw_fix = [0u8, 1, 2, 3, 4];
        let mut bw2 = BitWriter::new();
        // Block 1 (bfinal = 0, btype = 01): literals 0, 1, 2 + EOB 256.
        bw2.write_bits(0, 1);
        bw2.write_bits(1, 2);
        for lit in [0u32, 1, 2] {
            bw2.write_bits_msb(0x30 + lit, 8);
        }
        bw2.write_bits_msb(0, 7); // EOB 256
                                  // Block 2 (bfinal = 1, btype = 01): literals 3, 4 + EOB 256.
        bw2.write_bits(1, 1);
        bw2.write_bits(1, 2);
        for lit in [3u32, 4] {
            bw2.write_bits_msb(0x30 + lit, 8);
        }
        bw2.write_bits_msb(0, 7); // EOB 256
        let mut z_fix = vec![0x78, 0x01];
        z_fix.extend_from_slice(&bw2.finish());
        z_fix.extend_from_slice(&adler32(&raw_fix).to_be_bytes());

        let mut png_fix = PNG_SIGNATURE.to_vec();
        png_fix.extend_from_slice(&png_chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]));
        png_fix.extend_from_slice(&png_chunk(b"IDAT", &z_fix));
        png_fix.extend_from_slice(&png_chunk(b"IEND", &[]));
        assert_eq!(
            decode_logo_bytes(&png_fix, "fixed_multi.png")?,
            DecodedLogo::RasterRgba { width: 1, height: 1, pixels: vec![1, 2, 3, 4] }
        );
        Ok(())
    }
}
