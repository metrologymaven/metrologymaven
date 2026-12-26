//! Bruker / Veeco NanoScope images (`.spm`, `.000` ...): the first height image.
//!
//! Documents:
//! - Bruker, *NanoScope software help*, "Force Volume Image File Format",
//!   <https://www.nanophys.kth.se/nanolab/afm/icon/bruker-help/Content/ForceVolume/ForceVolImgFileFormat.htm>:
//!   header lists that end with Ctrl-Z, `\Data offset`, little-endian two's complement samples.
//! - A Gwyddion developer on the gwyddion-users mailing list (prose, no code), 15 September 2013,
//!   <https://www.mail-archive.com/gwyddion-users@lists.sourceforge.net/msg01214.html>: one
//!   `\*Ciao image list` per image with its own `Data offset` and `Data length`, `Bytes/pixel`,
//!   rows stored from **bottom to top**.
//! - The same, 13 September 2022,
//!   <https://www.mail-archive.com/gwyddion-users@lists.sourceforge.net/msg01950.html>: a value line
//!   reads `\@Key: V [SoftScale] (HardScale) HardValue`, and there are two ways to the height of one
//!   count: hard value of `Z scale` * sensitivity / 256^bytes, or hard scale * sensitivity.
//!
//! The two messages are public posts of a developer of another reader, not a vendor document: a weak
//! source. The second one says that sometimes only one of the two ways is right. This reader takes
//! a file only when both agree within 1e-4 and then uses the hard scale. Both ways use the same
//! sensitivity, so a wrong one in the file is not noticed.
//!
//! Left open by the documents `[unverified]`, and said in the metadata of the map:
//! - the scale rests on those posts (`unverified.scale`);
//! - so does the order of the rows, and nothing in the file confirms it: the file order is kept
//!   ([`RowOrder::FileOrderUnverified`], `unverified.row_order`), by the first message with the bottom
//!   row first;
//! - the field names `Number of lines` and `@2:Image Data`, and that a name which starts with
//!   `Height` marks heights, are in none of the pages above (`unverified.header_fields`). Only a
//!   header that a user posted shows them,
//!   <https://sourceforge.net/p/gwyddion/mailman/gwyddion-users/thread/584b7594-d777-e4e4-8291-67d48cf7d7df@utc.fr/>;
//! - the direction of X for retrace images (`unverified.x_direction`);
//! - `Z offset`, which neither way uses (`unverified.z_offset`, only when the image has one).
//!
//! The unit and order of the `Scan Size` numbers (files write `~m`), and whether it spans the pixels
//! or the steps between them, are open too: the caller must give the pitch
//! ([`crate::DecodeOptions::lateral_pitch_m`]); `Scan Size` is in the metadata.
//!
//! A sample takes `Bytes/pixel` bytes, or 2 when the image has no such field (second message). A
//! wrong size cannot pass: `Data length` and both ways to the scale depend on it. Refused: other
//! sizes than 2 and 4, force curves, and files without the bracketed scales. No sample file was
//! available to check this reader `[unverified]`.

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position};

use crate::read::{
    ascii, bad, build_heights, byte_len, count, height, once, per_metre, positive, take, truncated, Lines, Meta,
};
use crate::{checked_grid_cells, DecodeOptions, HeightSign, RowOrder, SurfaceError, SurfaceFormat, SurfaceMap};

const AGREEMENT: f64 = 1e-4;

/// `V [SoftScale] (HardScale) HardValue`, each part as text.
struct Value<'a> {
    soft_scale: Option<&'a str>,
    hard_scale: Option<&'a str>,
    hard_value: &'a str,
    at: Position,
}

fn value(raw: &[u8], at: Position) -> Result<Value<'_>, IoError> {
    let err = IoError::Malformed { at, reason: "nanoscope_bad_value_line" };
    let text = ascii(raw, at)?.strip_prefix("V ").ok_or(err.clone())?.trim();
    let part = |text: &'_ str, open: char, close: char| -> Option<(usize, usize)> {
        text.starts_with(open).then(|| text.find(close)).flatten().map(|i| (i, i + close.len_utf8()))
    };
    let (mut rest, mut soft_scale, mut hard_scale) = (text, None, None);
    if let Some((end, next)) = part(rest, '[', ']') {
        soft_scale = rest.get(1..end);
        rest = rest.get(next..).unwrap_or_default().trim_start();
    }
    if let Some((end, next)) = part(rest, '(', ')') {
        hard_scale = rest.get(1..end);
        rest = rest.get(next..).unwrap_or_default().trim_start();
    }
    if rest.is_empty() {
        return Err(err);
    }
    Ok(Value { soft_scale, hard_scale, hard_value: rest, at })
}

/// A positive number followed by exactly `unit`.
fn quantity(text: &str, unit: &str, at: Position) -> Result<f64, IoError> {
    let number = text.strip_suffix(unit).filter(|t| t.ends_with(' '));
    let number = number.ok_or(IoError::Malformed { at, reason: "nanoscope_unexpected_unit" })?;
    positive(number.trim(), at, "nanoscope_bad_number")
}

/// One `\*Ciao image list`.
#[derive(Default)]
struct Image<'a> {
    offset: Option<u32>,
    length: Option<u32>,
    bytes_per_pixel: Option<u32>,
    columns: Option<u32>,
    lines: Option<u32>,
    name: Option<&'a [u8]>,
    z_scale: Option<Value<'a>>,
    scan_size: Option<&'a [u8]>,
    z_offset: Option<&'a [u8]>,
}

/// The text between the double quotes of an `Image Data` line.
fn quoted(raw: &[u8]) -> Option<&[u8]> {
    raw.split(|&b| b == b'"').nth(1)
}

/// Metres per count, when the sensitivity is a length per volt.
fn metres_per_count(z: &Value<'_>, width: u32, sensitivities: &BTreeMap<&str, Value<'_>>) -> Result<f64, IoError> {
    let err = |reason| IoError::Malformed { at: z.at, reason };
    let soft = z.soft_scale.ok_or(err("nanoscope_missing_soft_scale"))?;
    let hard = z.hard_scale.ok_or(err("nanoscope_missing_hard_scale"))?;
    let s = sensitivities.get(soft).ok_or(err("nanoscope_missing_sensitivity"))?;
    let (number, unit) =
        s.hard_value.split_once(' ').ok_or(IoError::Malformed { at: s.at, reason: "nanoscope_bad_number" })?;
    let per_metre = unit
        .trim()
        .strip_suffix("/V")
        .and_then(per_metre)
        .ok_or(IoError::Malformed { at: s.at, reason: "nanoscope_unexpected_unit" })?;
    let sensitivity = positive(number, s.at, "nanoscope_bad_number")? / per_metre;
    let by_scale = quantity(hard, "V/LSB", z.at)? * sensitivity;
    let by_value = quantity(z.hard_value, "V", z.at)? * sensitivity / 256f64.powi(if width == 4 { 4 } else { 2 });
    if (by_scale - by_value).abs() > AGREEMENT * by_scale {
        return Err(err("nanoscope_scales_disagree"));
    }
    Ok(by_scale)
}

/// Parses the first height image of a NanoScope file.
pub fn parse_nanoscope(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<SurfaceMap, SurfaceError> {
    budget.charge_bytes(bytes.len() as u64)?;
    if !bytes.starts_with(b"\\*File list") {
        return Err(bad(0, "nanoscope_invalid_magic").into());
    }
    let end = bytes.iter().position(|&b| b == 0x1A).ok_or(truncated(bytes.len()))?;
    let mut sensitivities = BTreeMap::new();
    let mut images: Vec<Image<'_>> = Vec::new();
    let mut in_image = false;
    let mut version = None;
    for line in Lines::new(bytes.get(..end).unwrap_or_default()) {
        let at = line.at();
        budget.charge_elements(1, at)?;
        let Some(text) = line.trimmed().strip_prefix(b"\\") else { continue };
        if let Some(list) = text.strip_prefix(b"*") {
            in_image = list == b"Ciao image list";
            if in_image {
                budget.charge_alloc(2 * std::mem::size_of::<Image<'_>>() as u64, at)?;
                images.push(Image::default());
            }
            continue;
        }
        // Keys such as `@2:Z scale` hold a colon themselves; a blank follows the one that ends them.
        let Some(colon) = text.windows(2).position(|w| w == b": ") else { continue };
        let (key, raw) =
            (text.get(..colon).unwrap_or_default(), text.get(colon + 1..).unwrap_or_default().trim_ascii());
        if key.starts_with(b"@Sens. ") {
            let name = ascii(key.get(1..).unwrap_or_default(), at)?;
            budget.charge_alloc(160, at)?;
            // Sensitivities in other units are written in ways this reader does not need.
            if let Ok(v) = value(raw, at) {
                if sensitivities.insert(name, v).is_some() {
                    return Err(IoError::Malformed { at, reason: "duplicate_header_field" }.into());
                }
            }
            continue;
        }
        if key == b"Version" && version.is_none() {
            version = Some((at, raw));
        }
        let Some(image) = images.last_mut().filter(|_| in_image) else { continue };
        let int = || count(ascii(raw, at)?, at, "nanoscope_bad_number");
        match key {
            b"Data offset" => once(&mut image.offset, int()?, at)?,
            b"Data length" => once(&mut image.length, int()?, at)?,
            b"Bytes/pixel" => once(&mut image.bytes_per_pixel, int()?, at)?,
            b"Samps/line" => once(&mut image.columns, int()?, at)?,
            b"Number of lines" => once(&mut image.lines, int()?, at)?,
            b"Scan Size" => once(&mut image.scan_size, raw, at)?,
            b"@2:Image Data" => once(&mut image.name, quoted(raw).unwrap_or_default(), at)?,
            b"@2:Z offset" => once(&mut image.z_offset, raw, at)?,
            b"@2:Z scale" => once(&mut image.z_scale, value(raw, at)?, at)?,
            _ => {}
        }
    }

    let image = images
        .iter()
        .find(|i| i.name.is_some_and(|n| n.starts_with(b"Height")))
        .ok_or(bad(end, "nanoscope_no_height_image"))?;
    let missing = || bad(end, "nanoscope_missing_image_field");
    let (nx, ny) = (image.columns.ok_or_else(missing)?, image.lines.ok_or_else(missing)?);
    let start = image.offset.ok_or_else(missing)? as usize;
    let width = match image.bytes_per_pixel.unwrap_or(2) {
        w @ (2 | 4) => w,
        _ => return Err(bad(end, "nanoscope_bad_sample_size").into()),
    };
    let scale = metres_per_count(image.z_scale.as_ref().ok_or_else(missing)?, width, &sensitivities)?;
    let n = checked_grid_cells(nx, ny, Position::byte(end as u64))?;
    let size = byte_len(n, width as usize, end)?;
    if image.length.ok_or_else(missing)? as usize != size {
        return Err(bad(end, "nanoscope_data_length_mismatch").into());
    }
    if start <= end {
        return Err(bad(end, "nanoscope_data_inside_header").into());
    }
    crate::read::slice(bytes, start, size)?;
    let [dx_m, dy_m] = options.required_pitch(SurfaceFormat::NanoScope)?;

    let mut meta = Meta::default();
    let at = Position::byte(start as u64);
    meta.put(budget, at, "nanoscope.image", image.name.unwrap_or_default())?;
    meta.put(budget, at, "nanoscope.scan_size", image.scan_size.unwrap_or_default())?;
    if let Some((at, text)) = version {
        meta.put(budget, at, "nanoscope.version", text)?;
    }
    let doubts: [(&str, &[u8]); 4] = [
        ("unverified.scale", b"both ways to the scale agree, but only public posts describe them, no vendor document"),
        ("unverified.row_order", b"as stored; only a public post says that the bottom row comes first"),
        (
            "unverified.header_fields",
            b"no cited document names `Number of lines`, `@2:Image Data` or images called `Height`",
        ),
        ("unverified.x_direction", b"as stored; no document says how a retrace image runs"),
    ];
    for (key, text) in doubts {
        meta.put(budget, at, key, text)?;
    }
    if let Some(raw) = image.z_offset {
        meta.put(budget, at, "nanoscope.z_offset", raw)?;
        meta.put(budget, at, "unverified.z_offset", b"stated, not applied: no document says how it enters")?;
    }
    let width = width as usize;
    let heights_m = build_heights(n, at, budget, |i| {
        let off = start + i * width;
        let v = if width == 2 {
            f64::from(i16::from_le_bytes(take(bytes, off)?))
        } else {
            f64::from(i32::from_le_bytes(take(bytes, off)?))
        };
        height(v * scale, Position::byte(off as u64))
    })?;
    Ok(SurfaceMap {
        format: SurfaceFormat::NanoScope,
        nx,
        ny,
        dx_m,
        dy_m,
        x_offset_m: 0.0,
        y_offset_m: 0.0,
        row_order: RowOrder::FileOrderUnverified,
        sign: HeightSign::Stated,
        heights_m,
        metadata: meta.0,
    })
}
