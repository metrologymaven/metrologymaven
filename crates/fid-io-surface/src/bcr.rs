//! BCR-STM `.bcr` (16-bit integer) and `.bcrf` (32-bit float) height maps.
//!
//! Document: Image Metrology, *SPIP 6 Reference Guide*, "BCR-STM File Format",
//! <https://www.imagemet.com/WebHelp6/Content/Reference_Guide/BCR_STM_File_Format.htm>.
//!
//! What it says and this reader does:
//! - `fileformat` is `bcrstm`, `bcrf`, `bcrstm_unicode` or `bcrf_unicode`. `headersize` counts
//!   **characters** (2048 when absent); a Unicode character takes two bytes. The data follow
//!   directly and end the file, so any other file length is refused.
//! - `xunit`, `yunit` and `zunit` are separate; nm is the documented default of each.
//! - `bit2nm` turns the integers into **nm**, whatever `zunit` says.
//! - `xoffset` and `yoffset` are in nm.
//! - Void is 32767 for integers and 3.402823466E+38 (the largest `f32`) for floats.
//! - `intelmode` 1 is little endian, 0 big endian. No default is documented: it must be there.
//! - `forcecurve = 1` and `data = xyscatter` are not height maps and are refused.
//!
//! Left open by the document `[unverified]`:
//! - which row comes first: the map says [`RowOrder::FileOrderUnverified`];
//! - whether `xlength` spans `xpixels` or `xpixels - 1` steps: read as `xpixels`, and
//!   `unverified.pitch` in the metadata says so;
//! - the byte order of the Unicode header: only little endian (with or without a byte order mark
//!   that `headersize` counts) is read.

use fid_io_reg::{Budget, IoError, Position};

use crate::read::{bad, build_heights, byte_len, count, finite, height, once, per_metre, positive, take, Meta};
use crate::{alloc_vec, checked_grid_cells, HeightSign, RowOrder, SurfaceFormat, SurfaceMap};

const NM_PER_M: f64 = 1e9;
const DEFAULT_HEADER_CHARS: usize = 2048;
const MAX_HEADER_CHARS: usize = 65_536;

/// How many bytes one header character takes, and how many mark the byte order.
fn char_width(bytes: &[u8]) -> (usize, usize) {
    match bytes {
        [0xFF, 0xFE, ..] => (2, 2),
        [b'f' | b'F', 0, ..] => (2, 0),
        _ => (1, 0),
    }
}

/// The header characters `0..chars`. Characters outside Latin-1 become `?`; no keyword or number
/// has any.
fn header_text(bytes: &[u8], chars: usize, budget: &mut Budget) -> Result<String, IoError> {
    let (width, skip) = char_width(bytes);
    let end = byte_len(chars, width, 0)?.min(bytes.len());
    let raw = bytes.get(skip..end).unwrap_or_default();
    // A Latin-1 character takes at most two bytes of UTF-8.
    let buf: Vec<u8> = alloc_vec(raw.len().saturating_mul(2), budget, Position::byte(0))?;
    let mut text = String::from_utf8(buf).unwrap_or_default();
    if width == 1 {
        match std::str::from_utf8(raw) {
            Ok(s) => text.push_str(s),
            Err(_) => text.extend(raw.iter().map(|&b| char::from(b))),
        }
    } else {
        text.extend(raw.as_chunks::<2>().0.iter().map(|c| match c {
            [lo, 0] => char::from(*lo),
            [0xBC, 0x03] => '\u{3bc}',
            _ => '?',
        }));
    }
    Ok(text)
}

/// `key` and `value` of one header line; `None` for comments, padding and blank lines.
fn field(line: &str) -> Option<(String, &str)> {
    let line = line.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if line.starts_with(['%', '#']) {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some((key.trim().to_ascii_lowercase(), value.trim()))
}

fn file_format(value: &str) -> Option<(SurfaceFormat, usize)> {
    // The document writes both `bcrstm_unicode` and `bcrstm Unicode`.
    match value.to_ascii_lowercase().replace(' ', "_").as_str() {
        "bcrstm" => Some((SurfaceFormat::Bcr, 1)),
        "bcrf" => Some((SurfaceFormat::Bcrf, 1)),
        "bcrstm_unicode" => Some((SurfaceFormat::Bcr, 2)),
        "bcrf_unicode" => Some((SurfaceFormat::Bcrf, 2)),
        _ => None,
    }
}

/// Recognizes the first header line.
pub(crate) fn sniff(bytes: &[u8]) -> Option<SurfaceFormat> {
    let (width, skip) = char_width(bytes);
    let raw = bytes.get(skip..)?;
    let line: String = raw.chunks(width).take(64).filter_map(|c| c.first()).map(|&b| char::from(b)).collect();
    let (key, value) = field(line.lines().next()?)?;
    if key != "fileformat" {
        return None;
    }
    file_format(value).map(|(format, _)| format)
}

/// Parses a BCR-STM `.bcr` or `.bcrf` height map into SI metres under `budget`.
pub fn parse_bcr(bytes: &[u8], budget: &mut Budget) -> Result<SurfaceMap, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let (width, _) = char_width(bytes);

    // The header size is itself in the header, within the smallest header there is.
    let mut chars = DEFAULT_HEADER_CHARS;
    let probe = header_text(bytes, DEFAULT_HEADER_CHARS, budget)?;
    if let Some((_, value)) = probe.lines().filter_map(field).find(|(key, _)| key == "headersize") {
        chars = value.parse().map_err(|_| bad(0, "bcr_bad_headersize"))?;
        if !(32..=MAX_HEADER_CHARS).contains(&chars) {
            return Err(bad(0, "bcr_headersize_out_of_range"));
        }
    }
    let header_bytes = byte_len(chars, width, 0)?;
    let text = header_text(bytes, chars, budget)?;

    let mut format = None;
    let (mut nx, mut ny) = (None, None);
    let (mut xlength, mut ylength) = (None, None);
    let (mut xunit, mut yunit, mut zunit) = (None, None, None);
    let (mut xoffset, mut yoffset) = (None, None);
    let mut bit2nm = None;
    let mut little_endian = None;
    let mut meta = Meta::default();
    for (i, line) in text.lines().enumerate() {
        let at = Position::line_col(0, u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1), 1);
        let err = |reason| IoError::Malformed { at, reason };
        let Some((key, val)) = field(line) else { continue };
        let unit = || per_metre(val).ok_or(err("bcr_unit_is_not_a_length"));
        match key.as_str() {
            "fileformat" => once(&mut format, file_format(val).ok_or(err("bcr_unknown_fileformat"))?, at)?,
            "xpixels" => once(&mut nx, count(val, at, "bcr_bad_xpixels")?, at)?,
            "ypixels" => once(&mut ny, count(val, at, "bcr_bad_ypixels")?, at)?,
            "xlength" => once(&mut xlength, positive(val, at, "bcr_bad_xlength")?, at)?,
            "ylength" => once(&mut ylength, positive(val, at, "bcr_bad_ylength")?, at)?,
            "xunit" => once(&mut xunit, unit()?, at)?,
            "yunit" => once(&mut yunit, unit()?, at)?,
            "zunit" => once(&mut zunit, unit()?, at)?,
            // Not in the document. Ignoring it would fall back to nm in silence.
            "xyunit" => return Err(err("bcr_undocumented_xyunit")),
            "xoffset" => once(&mut xoffset, finite(val, at, "bcr_bad_xoffset")?, at)?,
            "yoffset" => once(&mut yoffset, finite(val, at, "bcr_bad_yoffset")?, at)?,
            "bit2nm" => {
                let scale = finite(val, at, "bcr_bad_bit2nm")?;
                if scale == 0.0 {
                    return Err(err("bcr_bad_bit2nm"));
                }
                once(&mut bit2nm, scale, at)?;
            }
            "intelmode" => {
                let mode = match val {
                    "1" => true,
                    "0" => false,
                    _ => return Err(err("bcr_bad_intelmode")),
                };
                once(&mut little_endian, mode, at)?;
            }
            "forcecurve" if val != "0" => return Err(err("bcr_force_curves_are_not_a_map")),
            "data" => return Err(err("bcr_scatter_data_are_not_a_map")),
            "voidpixels" | "starttime" | "xlabel" | "ylabel" | "zlabel" => {
                meta.put(budget, at, &key, val.as_bytes())?;
            }
            // The document says unknown parameters are ignored.
            _ => {}
        }
    }

    let (format, declared_width) = format.ok_or(bad(0, "bcr_missing_fileformat"))?;
    if declared_width != width {
        return Err(bad(0, "bcr_character_width_mismatch"));
    }
    let nx = nx.ok_or(bad(0, "bcr_missing_xpixels"))?;
    let ny = ny.ok_or(bad(0, "bcr_missing_ypixels"))?;
    let xlength = xlength.ok_or(bad(0, "bcr_missing_xlength"))?;
    let ylength = ylength.ok_or(bad(0, "bcr_missing_ylength"))?;
    let little_endian = little_endian.ok_or(bad(0, "bcr_missing_intelmode"))?;
    let integers = format == SurfaceFormat::Bcr;
    let (scale, z_per_m) = if integers {
        (bit2nm.ok_or(bad(0, "bcr_missing_bit2nm"))?, NM_PER_M)
    } else {
        (1.0, zunit.unwrap_or(NM_PER_M))
    };

    let n = checked_grid_cells(nx, ny, Position::byte(0))?;
    let sample = if integers { 2 } else { 4 };
    let end = header_bytes.checked_add(byte_len(n, sample, 0)?).ok_or(bad(0, "grid_overflow"))?;
    if bytes.len() < end {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }
    if bytes.len() > end {
        return Err(bad(end, "bcr_surplus_data"));
    }
    let dx_m = xlength / f64::from(nx) / xunit.unwrap_or(NM_PER_M);
    let dy_m = ylength / f64::from(ny) / yunit.unwrap_or(NM_PER_M);
    let x_offset_m = xoffset.unwrap_or(0.0) / NM_PER_M;
    let y_offset_m = yoffset.unwrap_or(0.0) / NM_PER_M;
    if !(dx_m.is_finite() && dx_m > 0.0 && dy_m.is_finite() && dy_m > 0.0) {
        return Err(bad(0, "bcr_bad_spacing"));
    }

    let doubt = b"length / pixels; the document does not say whether the length spans xpixels or xpixels - 1 steps";
    meta.put(budget, Position::byte(0), "unverified.pitch", doubt)?;
    let heights_m = build_heights(n, Position::byte(header_bytes as u64), budget, |i| {
        let off = header_bytes + i * sample;
        let raw = if integers {
            let b = take::<2>(bytes, off)?;
            let v = if little_endian { i16::from_le_bytes(b) } else { i16::from_be_bytes(b) };
            if v == i16::MAX {
                return Ok(None);
            }
            f64::from(v)
        } else {
            let b = take::<4>(bytes, off)?;
            let v = if little_endian { f32::from_le_bytes(b) } else { f32::from_be_bytes(b) };
            if v == f32::MAX {
                return Ok(None);
            }
            f64::from(v)
        };
        height(raw * scale / z_per_m, Position::byte(off as u64))
    })?;
    Ok(SurfaceMap {
        format,
        nx,
        ny,
        dx_m,
        dy_m,
        x_offset_m,
        y_offset_m,
        row_order: RowOrder::FileOrderUnverified,
        sign: HeightSign::Stated,
        heights_m,
        metadata: meta.0,
    })
}
