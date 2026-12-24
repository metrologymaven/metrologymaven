//! ISO 5436-2 softgauge profiles (`.smd`).
//!
//! Documents: PTB, *Description smd-data format* (a subset of ISO 5436-2:2000),
//! <https://www.ptb.de/cms/fileadmin/internet/fachabteilungen/abteilung_5/5.1_oberflaechenmesstechnik/5.15/smd_description_internet.pdf>;
//! ISO 5436-2:2012, clause 5 (public summary).
//!
//! What they say and this reader does:
//! - Four records of text lines. Each record ends with a line holding the byte 3, the last also
//!   with the byte 26. Strings end with NUL; fields are separated by white space.
//! - Record 1 names the revision, the file, the feature and one line per axis: name, type
//!   (absolute, incremental, relative), number of points, unit, scale factor, data type and, for an
//!   incremental axis, the increment. Record 2 is information. Record 3 has one value per line.
//! - A value times the scale factor is in the unit of its axis: m, mm, um or nm.
//! - Record 4 is the sum of all bytes of records 1 to 3 modulo 65535. A wrong sum is refused.
//!
//! Left open by the documents:
//! - The text puts the values of an absolute X axis in a block before those of Z, the example
//!   alternates X and Z. Both readings are tried; the file is read only if exactly one of them
//!   gives evenly spaced, rising X values (within a thousandth of the spacing).
//! - Whether the scale factor applies to an increment: refused unless it is 1.
//! - The keyword `OFFSET_mm` of record 2 (table 4; `OFFSET` without a unit in the example) is the
//!   offset of the start of the measurement from "the origin". The description says neither which
//!   way it counts nor whether an absolute X axis contains it already, and calls record 2
//!   information only. It is not applied: the metadata has the number as `smd.offset_mm` or
//!   `smd.offset`, and `unverified.x_offset` says so.
//! - No mark for a missing point exists; anything that is not a number is refused.
//!
//! Refused: polar data, relative axes, and the areal files the 2012 edition allows, because no
//! document that could be read gives their order.

use fid_io_reg::{Budget, IoError, Position};

use crate::read::{
    ascii, bad, build_heights, count, finite, height, once, per_metre, positive, truncated, Line, Lines, Meta,
};
use crate::{alloc_vec, checked_grid_cells, HeightSign, Profile1D, SurfaceFormat};

const END_OF_RECORD: &[u8] = b"\x03";

struct Axis {
    /// The increment of an incremental axis, `None` for an absolute one.
    increment: Option<f64>,
    points: u32,
    per_metre: f64,
    scale: f64,
}

fn fields<'a>(line: &Line<'a>) -> impl Iterator<Item = (Position, &'a [u8])> + 'a {
    line.fields(|b| b == 0 || b.is_ascii_whitespace())
}

fn axis(line: &Line<'_>) -> Result<(u8, Axis), IoError> {
    let mut parts = fields(line);
    let mut next = || {
        let (at, raw) = parts.next().ok_or(IoError::Malformed { at: line.at(), reason: "smd_short_axis_line" })?;
        Ok::<_, IoError>((ascii(raw, at)?, at))
    };
    let (name, at) = next()?;
    let name = match name {
        "CX" => b'X',
        "CZ" => b'Z',
        "PR" | "PA" => return Err(IoError::Malformed { at, reason: "smd_polar_data" }),
        _ => return Err(IoError::Malformed { at, reason: "smd_unknown_axis" }),
    };
    let (kind, kind_at) = next()?;
    let (points, at) = next()?;
    let points = count(points, at, "smd_bad_number_of_points")?;
    let (unit, at) = next()?;
    let per_metre = per_metre(unit).ok_or(IoError::Malformed { at, reason: "smd_unknown_unit" })?;
    let (scale, at) = next()?;
    let scale = finite(scale, at, "smd_bad_scale")?;
    if scale == 0.0 {
        return Err(IoError::Malformed { at, reason: "smd_bad_scale" });
    }
    let (data_type, at) = next()?;
    if !matches!(data_type, "I" | "L" | "F" | "D") {
        return Err(IoError::Malformed { at, reason: "smd_bad_data_type" });
    }
    let increment = match kind {
        "A" => None,
        "I" => {
            let (text, at) = next()?;
            Some(positive(text, at, "smd_bad_increment")?)
        }
        "R" => return Err(IoError::Malformed { at: kind_at, reason: "smd_relative_axis" }),
        _ => return Err(IoError::Malformed { at: kind_at, reason: "smd_bad_axis_type" }),
    };
    Ok((name, Axis { increment, points, per_metre, scale }))
}

/// First value and spacing of `n` evenly spaced, rising values.
fn even_spacing(n: usize, x: impl Fn(usize) -> Option<f64>) -> Option<(f64, f64)> {
    let (first, last) = (x(0)?, x(n.checked_sub(1)?)?);
    let step = (last - first) / (n - 1) as f64;
    if !(step.is_finite() && step > 0.0) {
        return None;
    }
    let even = |i| x(i).is_some_and(|v: f64| (v - (first + i as f64 * step)).abs() <= step * 1e-3);
    (0..n).all(even).then_some((first, step))
}

/// The revision without blanks and dashes of any kind.
fn revision(raw: &[u8]) -> Vec<u8> {
    raw.iter().copied().filter(u8::is_ascii_alphanumeric).collect()
}

/// Parses a cartesian softgauge profile into SI metres under `budget`.
pub fn parse_smd(bytes: &[u8], budget: &mut Budget) -> Result<Profile1D, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let mut lines = Lines::new(bytes);
    let mut meta = Meta::default();

    // Record 1.
    let first = lines.need()?;
    let mut names = first.bytes.split(|&b| b == 0);
    let rev = revision(names.next().unwrap_or_default());
    if rev != b"ISO54362000" && rev != b"ISO543622012" {
        return Err(bad(0, "smd_unknown_revision"));
    }
    meta.put(budget, first.at(), "name", names.next().unwrap_or_default())?;
    let feature = lines.need()?;
    match fields(&feature).next() {
        Some((_, b"PRF")) => {}
        Some((at, b"SUR")) => return Err(IoError::Malformed { at, reason: "smd_areal_layout_undocumented" }),
        _ => return Err(IoError::Malformed { at: feature.at(), reason: "smd_bad_feature_type" }),
    }
    let (mut x, mut z) = (None, None);
    loop {
        let line = lines.need()?;
        if line.trimmed() == END_OF_RECORD {
            break;
        }
        match axis(&line)? {
            (b'X', _) if z.is_some() => return Err(IoError::Malformed { at: line.at(), reason: "smd_bad_axis_order" }),
            (b'X', a) => once(&mut x, a, line.at())?,
            (_, a) => once(&mut z, a, line.at())?,
        }
    }
    let x = x.ok_or(bad(lines.pos, "smd_missing_axis"))?;
    let z = z.ok_or(bad(lines.pos, "smd_missing_axis"))?;
    if z.increment.is_some() {
        return Err(bad(lines.pos, "smd_incremental_heights"));
    }
    if x.points != z.points {
        return Err(bad(lines.pos, "smd_axis_lengths_differ"));
    }
    if x.increment.is_some() && x.scale != 1.0 {
        return Err(bad(lines.pos, "smd_scaled_increment"));
    }

    // Record 2.
    loop {
        let line = lines.need()?;
        if line.trimmed() == END_OF_RECORD {
            break;
        }
        let Some((_, word)) = fields(&line).next() else { continue };
        let key = match word {
            b"DATE" => "date",
            b"TIME" => "time",
            b"CREATED_BY" => "creator",
            b"INSTRUMENT_ID" => "instrument.model",
            b"INSTRUMENT_SERIAL" => "instrument.serial",
            b"LAST_CALIBRATION" => "calibration_date",
            b"COMMENT" => "comment",
            b"OFFSET_mm" => "smd.offset_mm",
            b"OFFSET" => "smd.offset",
            _ => continue,
        };
        if key.starts_with("smd.offset") {
            if meta.0.contains_key(key) {
                return Err(IoError::Malformed { at: line.at(), reason: "duplicate_header_field" });
            }
            let doubt = b"the file states an offset from an origin; not applied, its sign and origin are undocumented";
            meta.put(budget, line.at(), "unverified.x_offset", doubt)?;
        }
        let text = line.trimmed().strip_prefix(word).unwrap_or_default();
        meta.put(budget, line.at(), key, text)?;
    }

    // Record 3.
    let data_at = Position::byte(lines.pos as u64);
    let n = checked_grid_cells(z.points, 1, data_at)?;
    let stored = if x.increment.is_some() { n } else { n * 2 };
    if stored > bytes.len() {
        return Err(truncated(bytes.len()));
    }
    budget.charge_elements(stored as u64, data_at)?;
    let mut values: Vec<f64> = alloc_vec(stored, budget, data_at)?;
    for _ in 0..stored {
        let line = lines.need()?;
        values.push(finite(ascii(line.trimmed(), line.at())?, line.at(), "smd_bad_value")?);
    }
    let end = lines.need()?;
    if end.trimmed() != END_OF_RECORD {
        return Err(IoError::Malformed { at: end.at(), reason: "smd_surplus_values" });
    }

    // Record 4.
    let summed = bytes.get(..lines.pos).unwrap_or_default();
    let sum = summed.iter().map(|&b| u64::from(b)).sum::<u64>() % 65_535;
    let line = lines.need()?;
    if ascii(line.trimmed(), line.at())?.parse() != Ok(sum) {
        return Err(IoError::Malformed { at: line.at(), reason: "smd_checksum_mismatch" });
    }
    if lines.need()?.trimmed() != END_OF_RECORD || !lines.need()?.bytes.starts_with(b"\x1A") {
        return Err(IoError::Malformed { at: line.at(), reason: "smd_bad_end_of_file" });
    }

    let at = |i: usize| values.get(i).copied();
    let (start, step, interleaved) = match x.increment {
        Some(step) => (0.0, step, false),
        None => match (even_spacing(n, |i| at(2 * i)), even_spacing(n, at)) {
            (Some((a, d)), None) => (a * x.scale, d * x.scale, true),
            (None, Some((a, d))) => (a * x.scale, d * x.scale, false),
            (Some(_), Some(_)) => return Err(bad(0, "smd_ambiguous_value_order")),
            (None, None) => return Err(bad(0, "smd_uneven_spacing")),
        },
    };
    let (dx_m, x_offset_m) = (step / x.per_metre, start / x.per_metre);
    if !(dx_m.is_finite() && dx_m > 0.0 && x_offset_m.is_finite()) {
        return Err(bad(0, "smd_bad_scale"));
    }
    let first_z = stored - n;
    let heights_m = build_heights(n, data_at, budget, |i| {
        let v = at(if interleaved { 2 * i + 1 } else { first_z + i }).ok_or(truncated(bytes.len()))?;
        height(v * z.scale / z.per_metre, data_at)
    })?;
    Ok(Profile1D {
        format: SurfaceFormat::Smd,
        dx_m,
        x_offset_m,
        sign: HeightSign::Stated,
        heights_m,
        metadata: meta.0,
    })
}
