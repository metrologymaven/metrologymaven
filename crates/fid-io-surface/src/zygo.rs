//! Zygo MetroPro height data: the binary `.dat`, ASCII and XYZ data files.
//!
//! Document: Zygo, *MetroPro Reference Guide* OMP-0347M, section 12 "Data Format and Conversion":
//! "MetroPro Binary Data File Format" (pages 12-2 to 12-6), "ASCII Data File Format" (12-7 to
//! 12-12) and "XYZ Data File Format" (12-26, 12-27),
//! <https://www.seas.upenn.edu/~nanosop/documents/MetroProReferenceGuide0347_M.pdf>.
//!
//! What it says and this reader does:
//! - The phase matrix is row-major from the **upper left**: row 0 is the top. Its origin is given
//!   in camera pixels and becomes the offset of the map.
//! - Height in metres = phase * `W * S * O / R`, with the wavelength, the interferometric scale
//!   factor, the obliquity factor and the resolution that `phase_res` stands for. Phase values from
//!   2147483640 up are void.
//! - Binary: big endian; a header of 834 or 4096 bytes, the intensity matrix, the phase matrix. A
//!   file may hold more data sets: the first is read and the metadata says that others follow.
//! - ASCII and XYZ: 14 header lines, `#`, and data sections that end with `#`. XYZ heights are in
//!   micrometres or `No Data`. `CameraRes` is the pitch in metres in both directions, 0 when
//!   unknown.
//!
//! Left open by the document:
//! - The guide does not say where the binary header keeps the lateral resolution, so the caller must
//!   give the pitch ([`crate::DecodeOptions::lateral_pitch_m`]).
//! - `DataSign` 1 means "inverted", but the guide does not say whether the stored numbers have been
//!   turned already, so a peak could be a valley. ASCII and XYZ files with the flag are refused. The
//!   guide does not say where the binary header keeps the flag: every `.dat` map has
//!   [`HeightSign::NotRead`], and its metadata says why.
//! - The XYZ example counts 412 columns and 413 rows where its header line says `413 412`. The
//!   coordinates of the points decide; the header may name the two sizes in either order.

use fid_io_reg::{Budget, IoError, Position};

use crate::read::{
    ascii, bad, build_heights, byte_len, count, finite, height, positive, take, truncated, Line, Lines, Meta,
};
use crate::{checked_grid_cells, DecodeOptions, HeightSign, RowOrder, SurfaceError, SurfaceFormat, SurfaceMap};

/// Phase values from here on mark an invalid point.
const VOID_FROM: i64 = 2_147_483_640;

/// Counts per fringe for a `phase_res` value.
fn counts_per_fringe(header_format: u16, phase_res: u32) -> Option<f64> {
    match (header_format, phase_res) {
        (_, 0) => Some(4096.0),
        (_, 1) => Some(32_768.0),
        (2 | 3, 2) => Some(131_072.0),
        _ => None,
    }
}

struct Grid {
    nx: u32,
    ny: u32,
    pitch: [f64; 2],
    origin: [u32; 2],
    sign: HeightSign,
}

impl Grid {
    fn map(self, format: SurfaceFormat, heights_m: Vec<Option<f64>>, meta: Meta) -> Result<SurfaceMap, SurfaceError> {
        let [dx_m, dy_m] = self.pitch;
        let [ox, oy] = self.origin.map(f64::from);
        let (x_offset_m, y_offset_m) = (ox * dx_m, oy * dy_m);
        if !(x_offset_m.is_finite() && y_offset_m.is_finite()) {
            return Err(SurfaceError::LateralPitchInvalid);
        }
        Ok(SurfaceMap {
            format,
            nx: self.nx,
            ny: self.ny,
            dx_m,
            dy_m,
            x_offset_m,
            y_offset_m,
            row_order: RowOrder::TopFirst,
            sign: self.sign,
            heights_m,
            metadata: meta.0,
        })
    }
}

/// `header_format` and header size of a data set that starts with a valid signature.
fn signature(bytes: &[u8]) -> Result<Option<(u16, usize)>, IoError> {
    let magic = u32::from_be_bytes(take(bytes, 0)?);
    let format = u16::from_be_bytes(take(bytes, 4)?);
    let size = u32::from_be_bytes(take(bytes, 6)?);
    Ok(match (magic, format, size) {
        (0x881B_036F, 1, 834) | (0x881B_0370, 2, 834) => Some((format, 834)),
        (0x881B_0371, 3, 4096) => Some((format, 4096)),
        _ => None,
    })
}

/// Parses the phase matrix of the first data set of a binary MetroPro file.
pub fn parse_dat(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<SurfaceMap, SurfaceError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let (header_format, header) = signature(bytes)?.ok_or(bad(0, "zygo_invalid_signature"))?;
    let u16_at = |off| take::<2>(bytes, off).map(|b| u32::from(u16::from_be_bytes(b)));
    let u32_at = |off| take::<4>(bytes, off).map(u32::from_be_bytes);
    let factor = |off| {
        let v = f64::from(f32::from_be_bytes(take(bytes, off)?));
        Some(v).filter(|v| v.is_finite() && *v > 0.0).ok_or(bad(off, "zygo_bad_scale"))
    };
    let matrix = |declared: u32, sizes: &[u32], width: usize, at: usize| {
        let mut len = width;
        for &s in sizes {
            len = byte_len(len, s as usize, at)?;
        }
        if u32::try_from(len) == Ok(declared) {
            Ok(len)
        } else {
            Err(bad(at, "zygo_matrix_size_mismatch"))
        }
    };

    // Byte offsets are those of the guide minus one: it counts from 1.
    let intensity = matrix(u32_at(60)?, &[u16_at(52)?, u16_at(54)?, u16_at(56)?], 2, 52)?;
    let (nx, ny) = (u16_at(68)?, u16_at(70)?);
    let phase = matrix(u32_at(72)?, &[nx, ny], 4, 68)?;
    if phase == 0 {
        return Err(bad(68, "zygo_no_phase_data").into());
    }
    let n = checked_grid_cells(nx, ny, Position::byte(68))?;
    let (s, w, o) = (factor(164)?, factor(168)?, factor(176)?);
    let r = counts_per_fringe(header_format, u16_at(218)?).ok_or(bad(218, "zygo_bad_phase_res"))?;
    let pitch = options.required_pitch(SurfaceFormat::ZygoDat)?;
    // The intensity matrix lies inside the file, so neither sum can overflow after its check.
    crate::read::slice(bytes, header, intensity)?;
    let start = header + intensity;
    crate::read::slice(bytes, start, phase)?;
    let end = start + phase;

    let mut meta = Meta::default();
    let sign = b"not read: an inverted map would have peaks and valleys exchanged";
    meta.put(budget, Position::byte(0), "zygo.data_sign", sign)?;
    let rest = bytes.get(end..).unwrap_or_default();
    if !rest.is_empty() {
        if signature(rest)?.is_none() {
            return Err(bad(end, "zygo_surplus_data").into());
        }
        meta.put(budget, Position::byte(end as u64), "zygo.further_data_sets", b"present, not read")?;
    }
    let heights = build_heights(n, Position::byte(start as u64), budget, |i| {
        let off = start + i * 4;
        let v = i32::from_be_bytes(take(bytes, off)?);
        if i64::from(v) >= VOID_FROM {
            return Ok(None);
        }
        height(f64::from(v) * (w * s * o / r), Position::byte(off as u64))
    })?;
    Grid { nx, ny, pitch, origin: [u16_at(64)?, u16_at(66)?], sign: HeightSign::NotRead }.map(
        SurfaceFormat::ZygoDat,
        heights,
        meta,
    )
}

/// What the ASCII and XYZ headers say.
struct TextHeader {
    intensity: u64,
    origin: [u32; 2],
    size: [u32; 2],
    /// Metres per count.
    scale: f64,
    pitch: [f64; 2],
    meta: Meta,
}

fn field<'a>(line: &Line<'a>, index: usize) -> Result<(&'a str, Position), IoError> {
    let (at, raw) =
        line.words().nth(index).ok_or(IoError::Malformed { at: line.at(), reason: "zygo_missing_header_field" })?;
    Ok((ascii(raw, at)?, at))
}

fn text_header(
    lines: &mut Lines<'_>,
    title: &[&[u8]],
    format: SurfaceFormat,
    options: &DecodeOptions,
    budget: &mut Budget,
) -> Result<TextHeader, SurfaceError> {
    const BAD: &str = "zygo_bad_header_number";
    let mut head = Vec::with_capacity(14);
    for _ in 0..14 {
        head.push(lines.need()?);
    }
    let end = lines.need()?;
    // Fourteen lines were pushed, so every pattern below matches.
    let [first, _, l3, l4, l5, l6, l7, l8, _, _, l11, ..] = head.as_slice() else {
        return Err(bad(0, "zygo_short_header").into());
    };
    if !title.contains(&first.trimmed()) {
        return Err(bad(0, "zygo_unknown_title").into());
    }
    if end.trimmed() != b"#" {
        return Err(IoError::Malformed { at: end.at(), reason: "zygo_missing_section_mark" }.into());
    }
    let int = |line: &Line<'_>, i| field(line, i).and_then(|(t, at)| count(t, at, BAD));
    let factor = |line: &Line<'_>, i| field(line, i).and_then(|(t, at)| positive(t, at, "zygo_bad_scale"));

    let mut intensity = 1u64;
    for i in 2..5 {
        intensity = intensity
            .checked_mul(u64::from(int(l3, i)?))
            .ok_or(IoError::Malformed { at: l3.at(), reason: "grid_overflow" })?;
    }
    let resolution =
        counts_per_fringe(1, int(l11, 0)?).ok_or(IoError::Malformed { at: l11.at(), reason: "zygo_bad_phase_res" })?;
    let scale = factor(l8, 2)? * factor(l8, 1)? * factor(l8, 4)? / resolution;

    let (text, at) = field(l8, 6)?;
    let camera = finite(text, at, "zygo_bad_camera_resolution")?;
    let pitch = if camera == 0.0 {
        options.required_pitch(format)?
    } else if options.lateral_pitch_m.is_some() {
        return Err(SurfaceError::LateralPitchConflict(format));
    } else if camera > 0.0 {
        [camera, camera]
    } else {
        return Err(IoError::Malformed { at, reason: "zygo_bad_camera_resolution" }.into());
    };

    let mut meta = Meta::default();
    for (key, line) in [("comment", l5), ("part_serial_number", l6), ("part_number", l7)] {
        let raw = line.trimmed();
        let raw = raw.strip_prefix(b"\"").unwrap_or(raw);
        meta.put(budget, line.at(), key, raw.strip_suffix(b"\"").unwrap_or(raw))?;
    }
    if int(l11, 7)? != 0 {
        return Err(SurfaceError::UndocumentedLayout {
            format,
            reason: "the guide does not say whether inverted data are stored inverted",
        });
    }
    let (origin, size) = ([int(l4, 0)?, int(l4, 1)?], [int(l4, 2)?, int(l4, 3)?]);
    Ok(TextHeader { intensity, origin, size, scale, pitch, meta })
}

/// Parses a MetroPro ASCII data file.
pub fn parse_ascii(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<SurfaceMap, SurfaceError> {
    let format = SurfaceFormat::ZygoAscii;
    budget.charge_bytes(bytes.len() as u64)?;
    let mut lines = Lines::new(bytes);
    let titles: [&[u8]; 2] = [b"Zygo ASCII Data File - Format 1", b"Zygo ASCII Data File - Format 2"];
    let h = text_header(&mut lines, &titles, format, options, budget)?;
    let [nx, ny] = h.size;
    let n = checked_grid_cells(nx, ny, Position::byte(0))?;
    if n > bytes.len() {
        return Err(truncated(bytes.len()).into());
    }
    let mut words = lines.flat_map(|line| line.words());
    let mut found = 0u64;
    loop {
        let (at, word) = words.next().ok_or_else(|| truncated(bytes.len()))?;
        if word == b"#" {
            break;
        }
        found += 1;
        ascii(word, at)?.parse::<u32>().map_err(|_| IoError::Malformed { at, reason: "zygo_bad_intensity" })?;
    }
    if found != h.intensity {
        return Err(bad(0, "zygo_wrong_number_of_intensities").into());
    }
    let heights = build_heights(n, Position::byte(0), budget, |_| {
        let (at, word) = words.next().ok_or_else(|| truncated(bytes.len()))?;
        let v = ascii(word, at)?.parse::<i64>().ok().filter(|v| *v >= i64::from(i32::MIN) && *v <= i64::from(i32::MAX));
        let v = v.ok_or(IoError::Malformed { at, reason: "zygo_bad_phase" })?;
        if v >= VOID_FROM {
            return Ok(None);
        }
        height(v as f64 * h.scale, at)
    })?;
    match words.next() {
        Some((_, b"#")) => {}
        Some((at, _)) => return Err(IoError::Malformed { at, reason: "zygo_surplus_data" }.into()),
        None => return Err(truncated(bytes.len()).into()),
    }
    Grid { nx, ny, pitch: h.pitch, origin: h.origin, sign: HeightSign::Stated }.map(format, heights, h.meta)
}

/// Column, row and the rest of an XYZ line.
fn point<'a>(line: &Line<'a>) -> Result<(u32, u32, &'a [u8], Position), IoError> {
    let mut words = line.words();
    let mut index = || {
        let (at, word) = words.next().ok_or(IoError::Malformed { at: line.at(), reason: "zygo_short_line" })?;
        count(ascii(word, at)?, at, "zygo_bad_index")
    };
    let (column, row) = (index()?, index()?);
    let (at, word) = words.next().ok_or(IoError::Malformed { at: line.at(), reason: "zygo_short_line" })?;
    let from = usize::try_from(at.byte).unwrap_or(usize::MAX).saturating_sub(line.offset);
    Ok((column, row, line.bytes.get(from..).unwrap_or(word).trim_ascii(), at))
}

/// Parses a MetroPro XYZ data file.
pub fn parse_xyz(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<SurfaceMap, SurfaceError> {
    let format = SurfaceFormat::ZygoXyz;
    budget.charge_bytes(bytes.len() as u64)?;
    let mut lines = Lines::new(bytes);
    let h = text_header(&mut lines, &[b"Zygo XYZ Data File - Format 1"], format, options, budget)?;
    let [ox, oy] = h.origin;
    let n = checked_grid_cells(h.size[0], h.size[1], Position::byte(0))?;
    if n > bytes.len() {
        return Err(truncated(bytes.len()).into());
    }
    // The points run along the first row before they reach the second.
    let mut nx = 0u32;
    for line in lines.clone() {
        if line.trimmed() == b"#" || point(&line)?.1 != oy {
            break;
        }
        nx = nx.saturating_add(1);
    }
    let ny = if [nx, h.size[1]] == h.size {
        h.size[1]
    } else if [h.size[0], nx] == h.size {
        h.size[0]
    } else {
        return Err(bad(lines.pos, "zygo_points_do_not_fill_the_grid").into());
    };
    let (mut column, mut row) = (0u32, 0u32);
    let heights = build_heights(n, Position::byte(lines.pos as u64), budget, |_| {
        let line = lines.need()?;
        if line.trimmed() == b"#" {
            return Err(IoError::Malformed { at: line.at(), reason: "zygo_points_do_not_fill_the_grid" });
        }
        let (x, y, value, at) = point(&line)?;
        if ox.checked_add(column) != Some(x) || oy.checked_add(row) != Some(y) {
            return Err(IoError::Malformed { at: line.at(), reason: "zygo_points_do_not_fill_the_grid" });
        }
        column += 1;
        if column == nx {
            (column, row) = (0, row + 1);
        }
        if value == b"No Data" {
            return Ok(None);
        }
        height(finite(ascii(value, at)?, at, "zygo_bad_height")? / 1e6, at)
    })?;
    let end = lines.need()?;
    if end.trimmed() != b"#" {
        return Err(IoError::Malformed { at: end.at(), reason: "zygo_surplus_data" }.into());
    }
    Grid { nx, ny, pitch: h.pitch, origin: h.origin, sign: HeightSign::Stated }.map(format, heights, h.meta)
}
