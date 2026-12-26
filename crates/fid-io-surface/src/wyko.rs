//! Wyko Vision ASCII data files (`.asc`), format 2 0 1 with pixel triplets.
//!
//! Documents:
//! - LIGO, *SIS Manual* T070039-v3, section 4.10.1.2.1 "Wyko ASCII
//!   data", <https://dcc.ligo.org/public/0000/T070039/003/T070039-v3-SISManual.pdf>: the first line,
//!   the header names, the scale and the bad points.
//! - Blog "rokalog", "Wyko Vision ASCII file format" (2009),
//!   <http://rokalog.blogspot.com/2009/04/wyko-vision-ascii-file-format-httpddmal.html>: the lines
//!   of the header (title, type, length, value, separated by tabs or commas), the data block
//!   `RAW_DATA` or `OPD`, and the triplets `X,Y,value` with X and Y as pixel numbers from 0, Y
//!   fastest, and `Bad` for a bad point.
//!
//! What they say and this reader does: height in metres = value * `Wavelength` / 1e9.
//!
//! The blog is a secondary source (`D-068` rule 3). That the first number of a triplet is X and the
//! second Y rests on it alone, and `unverified.axes` says so. Numbers in another order are noticed
//! only when the two sizes of the map differ.
//!
//! Left open by the documents:
//! - The unit of `Pixel_size`: the caller must give the pitch
//!   ([`crate::DecodeOptions::lateral_pitch_m`]). `Pixel_size` and `Aspect` are in the metadata.
//! - Whether Y runs up or down: the map says [`RowOrder::FileOrderUnverified`], row 0 is `Y = 0`.
//! - What the other version numbers mean (values already in a length unit, perhaps): refused.
//! - How a `Mult` block scales integer data: a file with that title anywhere is refused.
//!
//! Triplets with real coordinates are refused too.

use fid_io_reg::{Budget, IoError, Position};

use crate::read::{ascii, bad, build_heights, count, finite, height, once, positive, truncated, Line, Lines, Meta};
use crate::{
    alloc_vec, checked_grid_cells, DecodeOptions, HeightSign, RowOrder, SurfaceError, SurfaceFormat, SurfaceMap,
};

fn cells<'a>(line: &Line<'a>) -> impl Iterator<Item = (Position, &'a [u8])> + 'a {
    line.fields(|b| b == b',' || b == b'\t').map(|(at, f)| (at, f.trim_ascii()))
}

/// Whether the title of a line is `Mult`, which marks integer data. The title is the first word of
/// the first cell, in any case, so that no other separator hides it.
fn is_mult(line: &Line<'_>) -> bool {
    let title = line.fields(|b| b == b',' || b.is_ascii_whitespace()).next();
    title.is_some_and(|(_, t)| t.eq_ignore_ascii_case(b"Mult"))
}

fn refuse_mult(line: &Line<'_>) -> Result<(), IoError> {
    if is_mult(line) {
        return Err(IoError::Malformed { at: line.at(), reason: "wyko_integer_data_undocumented" });
    }
    Ok(())
}

/// Parses a Wyko Vision ASCII height map.
pub fn parse_ascii(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<SurfaceMap, SurfaceError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let mut lines = Lines::new(bytes);
    let title = lines.need()?;
    let version = title.bytes.strip_prefix(b"Wyko ASCII Data File Format").ok_or(bad(0, "wyko_unknown_title"))?;
    let numbers = version.split(|b| matches!(b, b' ' | b'\t' | b',')).filter(|n| !n.is_empty());
    if !numbers.eq([b"2", b"0", b"1"]) {
        return Err(SurfaceError::UndocumentedLayout {
            format: SurfaceFormat::WykoAscii,
            reason: "only Wyko ASCII format 2 0 1 has a documented height unit",
        });
    }

    let (mut nx, mut ny, mut wavelength) = (None, None, None);
    let mut meta = Meta::default();
    loop {
        let line = lines.need()?;
        refuse_mult(&line)?;
        let Some((at, key)) = cells(&line).next() else { continue };
        let (value_at, value) = cells(&line).last().unwrap_or((at, key));
        match key {
            b"X Size" => once(&mut nx, count(ascii(value, value_at)?, value_at, "wyko_bad_size")?, at)?,
            b"Y Size" => once(&mut ny, count(ascii(value, value_at)?, value_at, "wyko_bad_size")?, at)?,
            b"Wavelength" => {
                once(&mut wavelength, positive(ascii(value, value_at)?, value_at, "wyko_bad_wavelength")?, at)?;
            }
            b"Pixel_size" => meta.put(budget, at, "wyko.pixel_size", value)?,
            b"Aspect" => meta.put(budget, at, "wyko.aspect", value)?,
            b"Title" => meta.put(budget, at, "title", value)?,
            b"RAW_DATA" | b"OPD" => {
                meta.put(budget, at, "wyko.data_block", key)?;
                let doubt = b"X first, then Y, both from 0: only a blog says so; a square map could be transposed";
                meta.put(budget, Position::byte(0), "unverified.axes", doubt)?;
                break;
            }
            _ => {}
        }
    }
    let at = Position::byte(lines.pos as u64);
    let missing = |reason| IoError::Malformed { at, reason };
    let nx = nx.ok_or(missing("wyko_missing_size"))?;
    let ny = ny.ok_or(missing("wyko_missing_size"))?;
    let wavelength = wavelength.ok_or(missing("wyko_missing_wavelength"))?;
    let [dx_m, dy_m] = options.required_pitch(SurfaceFormat::WykoAscii)?;
    let n = checked_grid_cells(nx, ny, at)?;
    if n > bytes.len() {
        return Err(truncated(bytes.len()).into());
    }

    // The file runs along Y first; the map runs along X first.
    let mut stored: Vec<Option<f64>> = alloc_vec(n, budget, at)?;
    for x in 0..nx {
        for y in 0..ny {
            let line = lines.need()?;
            let err = |reason| IoError::Malformed { at: line.at(), reason };
            // Without its end the last number may be cut short.
            if !line.terminated {
                return Err(truncated(bytes.len()).into());
            }
            refuse_mult(&line)?;
            let mut f = cells(&line);
            let (Some((_, a)), Some((_, b)), Some((at, v)), None) = (f.next(), f.next(), f.next(), f.next()) else {
                return Err(err("wyko_bad_triplet").into());
            };
            let index = |t: &[u8]| std::str::from_utf8(t).ok().and_then(|t| t.parse::<u32>().ok());
            if (index(a), index(b)) != (Some(x), Some(y)) {
                return Err(err("wyko_points_do_not_fill_the_grid").into());
            }
            stored.push(if v.eq_ignore_ascii_case(b"Bad") {
                None
            } else {
                height(finite(ascii(v, at)?, at, "wyko_bad_value")? * wavelength / 1e9, at)?
            });
        }
    }
    // Other blocks may follow; more points may not.
    let mut behind = lines.filter(|l| !l.trimmed().is_empty()).peekable();
    if let Some(line) = behind.peek().filter(|l| l.trimmed().first().is_some_and(u8::is_ascii_digit)) {
        return Err(IoError::Malformed { at: line.at(), reason: "wyko_surplus_points" }.into());
    }
    for line in behind {
        refuse_mult(&line)?;
    }
    let (columns, rows) = (nx as usize, ny as usize);
    let heights_m =
        build_heights(n, at, budget, |i| Ok(stored.get((i % columns) * rows + i / columns).copied().flatten()))?;
    Ok(SurfaceMap {
        format: SurfaceFormat::WykoAscii,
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
