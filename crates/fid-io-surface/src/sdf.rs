//! ISO 25178-71 `.sdf` surface data files, ASCII and binary: reader, and a binary writer.
//!
//! Documents:
//! - ISO 25178-71:2012, clauses 5.1 to 5.4 and Table 1 (public preview,
//!   <https://cdn.standards.iteh.ai/samples/56784/dda4355074a9424f851a21abac6ece14/ISO-25178-71-2012.pdf>).
//!   A 2026 edition exists and was not read `[unverified]`.
//! - NIST, *Surface Metrology Algorithm Testing System*, "SDF Format",
//!   <https://physics.nist.gov/VSC/Help/DataFormat/SDF_Format.jsp>.
//! - Zygo, *MetroPro Reference Guide* OMP-0347M, section 12, "SDF Data File Format", pages 12-22
//!   to 12-25, <https://www.seas.upenn.edu/~nanosop/documents/MetroProReferenceGuide0347_M.pdf>.
//!
//! What they say and this reader does:
//! - Header fields: version, manufacturer, creation and modification date, points per profile,
//!   number of profiles, X, Y and Z scale in metres, Z resolution, compression, data type, check
//!   type. Binary: 81 bytes, little endian. ASCII: one `name = value` record per line, in any
//!   order, ended by a line with `*`; `;` starts a comment. ISO, NIST and Zygo spell the names
//!   differently, so blanks, hyphens and case are ignored.
//! - Data types: 2 is an unsigned 32-bit integer, 5 a signed 16-bit and 6 a signed 32-bit integer,
//!   7 a 64-bit float. The ISO versions allow only 5, 6 and 7. The other codes of the NIST list
//!   (0, 1, 3, 4) have no documented void value and are refused.
//! - Void is `BAD` in ASCII, the smallest value of types 5 and 6, NaN of type 7, and 4294967295 of
//!   type 2 (Zygo).
//! - The data section ends with `*` in ASCII. A file without it is refused as truncated, because
//!   the last number may be cut short.
//! - What follows is the free-form trailer. It is not read, but ISO 25178-71:2012, 5.4 lets it say
//!   that the data are inverted, and MetroPro writes every field of its own header there (page
//!   12-24). A file that has one gives [`HeightSign::NotRead`] and `sdf.trailer` in the metadata.
//!   Blank text, further `*` and a comment behind `*` are no trailer.
//! - ISO 25178-71:2012, 5.1 makes the first point the **top left** seen from above, with the
//!   profiles following in Y: row 0 is the top in `aISO-1.0` and `bISO-1.0`. Neither NIST nor Zygo
//!   says so for `aBCR-1.0`, `bBCR-1.0` and `aB46-1.0`: [`RowOrder::FileOrderUnverified`].
//! - One profile is a [`Profile1D`]; its Y scale may be zero, as in the files NIST publishes.
//! - A file with more values than its header states is refused. NIST's own `sine.sdf` is one: it
//!   states 8000 points and holds 8001.
//! - A header record with an unknown name is skipped; none of the documents puts the sign of the data
//!   into the header.

use std::collections::BTreeSet;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::read::{
    ascii, bad, build_heights, byte_len, count, finite, height, once, positive, take, truncated, Line, Lines, Meta,
};
use crate::{checked_grid_cells, HeightSign, Profile1D, RowOrder, SurfaceData, SurfaceFormat, SurfaceMap};

const BINARY_HEADER_LEN: usize = 81;

#[derive(Clone, Copy, PartialEq)]
enum DataType {
    U32,
    I16,
    I32,
    F64,
}

impl DataType {
    fn new(code: u32, iso: bool, at: Position) -> Result<Self, IoError> {
        match (code, iso) {
            (2, false) => Ok(DataType::U32),
            (5, _) => Ok(DataType::I16),
            (6, _) => Ok(DataType::I32),
            (7, _) => Ok(DataType::F64),
            (0..=4, _) => Err(IoError::Malformed { at, reason: "sdf_datatype_without_documented_void" }),
            _ => Err(IoError::Malformed { at, reason: "sdf_bad_datatype" }),
        }
    }

    fn width(self) -> usize {
        match self {
            DataType::I16 => 2,
            DataType::U32 | DataType::I32 => 4,
            DataType::F64 => 8,
        }
    }

    /// Range and void value of an integer type.
    fn integers(self) -> Option<(i64, i64, i64)> {
        match self {
            DataType::U32 => Some((0, i64::from(u32::MAX), i64::from(u32::MAX))),
            DataType::I16 => Some((i64::from(i16::MIN), i64::from(i16::MAX), i64::from(i16::MIN))),
            DataType::I32 => Some((i64::from(i32::MIN), i64::from(i32::MAX), i64::from(i32::MIN))),
            DataType::F64 => None,
        }
    }
}

struct Header {
    format: SurfaceFormat,
    nx: u32,
    ny: u32,
    dx_m: f64,
    dy_m: f64,
    z_scale: f64,
    data_type: DataType,
    data_at: usize,
    iso: bool,
}

impl Header {
    /// Checks what both encodings share and returns the number of cells.
    fn cells(&self) -> Result<usize, IoError> {
        let n = checked_grid_cells(self.nx, self.ny, Position::byte(0))?;
        if !(self.dx_m.is_finite() && self.dx_m > 0.0) {
            return Err(bad(0, "sdf_bad_xscale"));
        }
        if !self.dy_m.is_finite() || self.dy_m < 0.0 || (self.dy_m == 0.0 && self.ny > 1) {
            return Err(bad(0, "sdf_bad_yscale"));
        }
        if !(self.z_scale.is_finite() && self.z_scale != 0.0) {
            return Err(bad(0, "sdf_bad_zscale"));
        }
        Ok(n)
    }

    /// The result; `trailer` is what follows the samples.
    fn data(
        self,
        heights_m: Vec<Option<f64>>,
        trailer: &[u8],
        at: usize,
        mut meta: Meta,
        budget: &mut Budget,
    ) -> Result<SurfaceData, IoError> {
        let sign = if has_text(trailer) {
            meta.put(budget, Position::byte(at as u64), "sdf.trailer", b"present, not read")?;
            HeightSign::NotRead
        } else {
            HeightSign::Stated
        };
        if self.ny == 1 {
            return Ok(SurfaceData::Profile(Profile1D {
                format: self.format,
                dx_m: self.dx_m,
                x_offset_m: 0.0,
                sign,
                heights_m,
                metadata: meta.0,
            }));
        }
        Ok(SurfaceData::Map(SurfaceMap {
            format: self.format,
            nx: self.nx,
            ny: self.ny,
            dx_m: self.dx_m,
            dy_m: self.dy_m,
            x_offset_m: 0.0,
            y_offset_m: 0.0,
            row_order: if self.iso { RowOrder::TopFirst } else { RowOrder::FileOrderUnverified },
            sign,
            heights_m,
            metadata: meta.0,
        }))
    }
}

/// Whether a trailer holds anything but blanks (with NUL) and end marks. A comment on a line of its
/// own counts: it may say what this reader must not miss.
fn has_text(trailer: &[u8]) -> bool {
    Lines::new(trailer).any(|line| {
        let blank = line.bytes.iter().all(|b| *b == 0 || b.is_ascii_whitespace());
        !blank && line.before(b';').trimmed() != b"*"
    })
}

/// Parses an ISO 25178-71 ASCII or binary `.sdf` buffer.
pub fn parse_sdf(bytes: &[u8], budget: &mut Budget) -> Result<SurfaceData, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    match &take::<8>(bytes, 0)? {
        b"aISO-1.0" => parse_ascii(bytes, true, budget),
        // `aB46-1.0` is the version field of the profile files NIST publishes.
        b"aBCR-1.0" | b"aB46-1.0" => parse_ascii(bytes, false, budget),
        b"bISO-1.0" => parse_binary(bytes, true, budget),
        b"bBCR-1.0" => parse_binary(bytes, false, budget),
        _ => Err(bad(0, "sdf_invalid_magic")),
    }
}

/// The header fields by their name without blanks, hyphens and case.
const FIELDS: [&str; 12] = [
    "manufacid",
    "createdate",
    "moddate",
    "numpoints",
    "numprofiles",
    "xscale",
    "yscale",
    "zscale",
    "zresolution",
    "compression",
    "datatype",
    "checktype",
];

fn field_name(raw: &[u8]) -> Option<&'static str> {
    let name = raw.iter().filter(|b| !matches!(b, b' ' | b'\t' | b'-' | b'_')).map(u8::to_ascii_lowercase);
    FIELDS.into_iter().find(|f| f.bytes().eq(name.clone()))
}

/// Splits a header record into field and value. The separator is `=`, or white space as in the
/// files NIST publishes; the name may then be one or two words.
fn record<'a>(line: &Line<'a>) -> Option<(&'static str, &'a [u8])> {
    let text = line.trimmed();
    if let Some(i) = text.iter().position(|&b| b == b'=') {
        return Some((field_name(text.get(..i)?)?, text.get(i + 1..)?.trim_ascii()));
    }
    text.iter().enumerate().filter(|(_, b)| b.is_ascii_whitespace()).take(2).find_map(|(i, _)| {
        let name = field_name(text.get(..i)?)?;
        Some((name, text.get(i..)?.trim_ascii()))
    })
}

fn parse_ascii(bytes: &[u8], iso: bool, budget: &mut Budget) -> Result<SurfaceData, IoError> {
    let mut lines = Lines::new(bytes);
    let mut meta = Meta::default();
    let (mut nx, mut ny) = (None, None);
    let (mut dx, mut dy, mut dz) = (None, None, None);
    let (mut compression, mut data_type, mut check) = (None, None, None);
    let version = lines.need()?.before(b';');
    meta.put(budget, version.at(), "version", version.bytes)?;
    loop {
        let line = lines.need()?.before(b';');
        if line.trimmed() == b"*" {
            break;
        }
        let at = line.at();
        // Records with other names carry nothing this reader needs.
        let Some((name, value)) = record(&line) else { continue };
        if matches!(name, "manufacid" | "createdate" | "moddate" | "zresolution") {
            meta.put(budget, at, name, value)?;
            continue;
        }
        let value = ascii(value, at)?;
        match name {
            "numpoints" => once(&mut nx, count(value, at, "sdf_bad_numpoints")?, at)?,
            "numprofiles" => once(&mut ny, count(value, at, "sdf_bad_numprofiles")?, at)?,
            "xscale" => once(&mut dx, positive(value, at, "sdf_bad_xscale")?, at)?,
            "yscale" => once(&mut dy, finite(value, at, "sdf_bad_yscale")?, at)?,
            "zscale" => once(&mut dz, finite(value, at, "sdf_bad_zscale")?, at)?,
            "compression" => once(&mut compression, count(value, at, "sdf_bad_compression")?, at)?,
            "datatype" => {
                once(&mut data_type, DataType::new(count(value, at, "sdf_bad_datatype")?, iso, at)?, at)?;
            }
            _ => once(&mut check, count(value, at, "sdf_bad_checktype")?, at)?,
        }
    }
    let data_at = lines.pos;
    let missing = |reason| bad(data_at, reason);
    let header = Header {
        format: SurfaceFormat::SdfAscii,
        nx: nx.ok_or(missing("sdf_missing_numpoints"))?,
        ny: ny.ok_or(missing("sdf_missing_numprofiles"))?,
        dx_m: dx.ok_or(missing("sdf_missing_xscale"))?,
        dy_m: dy.ok_or(missing("sdf_missing_yscale"))?,
        z_scale: dz.ok_or(missing("sdf_missing_zscale"))?,
        data_type: data_type.ok_or(missing("sdf_missing_datatype"))?,
        data_at,
        iso,
    };
    if compression.unwrap_or(0) != 0 {
        return Err(missing("sdf_unsupported_compression"));
    }
    if check.unwrap_or(0) != 0 {
        return Err(missing("sdf_unsupported_checksum"));
    }
    let n = header.cells()?;
    // A sample takes at least two bytes, so a short file cannot ask for a large allocation.
    if n > bytes.len().saturating_sub(data_at) {
        return Err(truncated(bytes.len()));
    }

    let mut words = lines.flat_map(|line| line.before(b';').words());
    let heights = build_heights(n, Position::byte(data_at as u64), budget, |_| {
        let (at, word) = words.next().ok_or_else(|| truncated(bytes.len()))?;
        if word.eq_ignore_ascii_case(b"BAD") {
            return Ok(None);
        }
        if word == b"*" {
            return Err(IoError::Malformed { at, reason: "sdf_missing_samples" });
        }
        let token = ascii(word, at)?;
        let raw = match header.data_type.integers() {
            Some((min, max, void)) => {
                let v = token.parse::<i64>().ok().filter(|v| (min..=max).contains(v));
                match v.ok_or(IoError::Malformed { at, reason: "sdf_bad_sample" })? {
                    v if v == void => return Ok(None),
                    v => v as f64,
                }
            }
            None => finite(token, at, "sdf_bad_sample")?,
        };
        height(raw * header.z_scale, at)
    })?;
    match words.next() {
        Some((at, b"*")) => {
            // The rest of the line of the end mark belongs to what follows.
            let at = usize::try_from(at.byte).unwrap_or(usize::MAX);
            header.data(heights, bytes.get(at..).unwrap_or_default(), at, meta, budget)
        }
        Some((at, _)) => Err(IoError::Malformed { at, reason: "sdf_surplus_samples" }),
        None => Err(truncated(bytes.len())),
    }
}

fn parse_binary(bytes: &[u8], iso: bool, budget: &mut Budget) -> Result<SurfaceData, IoError> {
    let mut meta = Meta::default();
    for (key, off, len) in
        [("version", 0usize, 8usize), ("manufacid", 8, 10), ("createdate", 18, 12), ("moddate", 30, 12)]
    {
        meta.put(budget, Position::byte(off as u64), key, crate::read::slice(bytes, off, len)?)?;
    }
    let u16_at = |off| take::<2>(bytes, off).map(u16::from_le_bytes);
    let f64_at = |off| take::<8>(bytes, off).map(f64::from_le_bytes);
    let u8_at = |off| take::<1>(bytes, off).map(|[b]| b);
    if u8_at(78)? != 0 {
        return Err(bad(78, "sdf_unsupported_compression"));
    }
    if u8_at(80)? != 0 {
        return Err(bad(80, "sdf_unsupported_checksum"));
    }
    let header = Header {
        format: SurfaceFormat::SdfBinary,
        nx: u32::from(u16_at(42)?),
        ny: u32::from(u16_at(44)?),
        dx_m: f64_at(46)?,
        dy_m: f64_at(54)?,
        z_scale: f64_at(62)?,
        data_type: DataType::new(u32::from(u8_at(79)?), iso, Position::byte(79))?,
        data_at: BINARY_HEADER_LEN,
        iso,
    };
    let n = header.cells()?;
    let width = header.data_type.width();
    let size = byte_len(n, width, 42)?;
    crate::read::slice(bytes, header.data_at, size)?;
    // In bounds, as the slice is.
    let end = header.data_at + size;
    let heights = build_heights(n, Position::byte(header.data_at as u64), budget, |i| {
        let off = header.data_at + i * width;
        let raw = match header.data_type {
            DataType::U32 => match u32::from_le_bytes(take(bytes, off)?) {
                u32::MAX => return Ok(None),
                v => f64::from(v),
            },
            DataType::I16 => match i16::from_le_bytes(take(bytes, off)?) {
                i16::MIN => return Ok(None),
                v => f64::from(v),
            },
            DataType::I32 => match i32::from_le_bytes(take(bytes, off)?) {
                i32::MIN => return Ok(None),
                v => f64::from(v),
            },
            DataType::F64 => match f64::from_le_bytes(take(bytes, off)?) {
                v if v.is_nan() => return Ok(None),
                v => v,
            },
        };
        height(raw * header.z_scale, Position::byte(off as u64))
    })?;
    header.data(heights, bytes.get(end..).unwrap_or_default(), end, meta, budget)
}

/// The header fields of an SDF file that a [`SurfaceMap`] does not hold. The caller must know them:
/// ISO 25178-71:2012, 5.2.2 to 5.2.4 define no value for "unknown".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdfOrigin<'a> {
    /// Where the data come from: 1 to 10 printable ASCII characters.
    pub manufacturer: &'a str,
    /// When the measurement was completed, as `DDMMYYYYHHMM`.
    pub created: &'a str,
    /// When the file was last modified, as `DDMMYYYYHHMM`.
    pub modified: &'a str,
}

/// An SDF file and what it could not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenSdf {
    /// The file.
    pub bytes: Vec<u8>,
    /// The keys of the metadata of the map that are not in the file.
    pub lost_metadata: BTreeSet<String>,
}

/// Whether `text` is a date and time `DDMMYYYYHHMM`.
fn is_date(text: &str) -> bool {
    let part = |from: usize, to: usize| text.get(from..to).and_then(|t| t.parse::<u32>().ok()).unwrap_or(u32::MAX);
    if text.len() != 12 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let (day, month, year) = (part(0, 2), part(2, 4), part(4, 8));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        1..=12 => 31,
        _ => 0,
    };
    (1..=days).contains(&day) && part(8, 10) < 24 && part(10, 12) < 60
}

/// Encodes a [`SurfaceMap`] as an ISO 25178-71 binary `bISO-1.0` file with data type 7 (64-bit
/// float) and a Z scale of one metre.
///
/// Refused, because the file would say something else than the map:
/// - a map whose row order or sign is not known (the format fixes the first row);
/// - a map with an X or Y offset, which the format has no field for;
/// - a map of one row, which reads back as a profile;
/// - a height or pitch that is not finite (NaN is the void of the format).
///
/// The metadata are not written; [`WrittenSdf::lost_metadata`] names what is lost.
pub fn write_sdf_binary_f64(map: &SurfaceMap, origin: &SdfOrigin<'_>) -> Result<WrittenSdf, IoError> {
    let (Ok(nx), Ok(ny)) = (u16::try_from(map.nx), u16::try_from(map.ny)) else {
        return Err(bad(0, "sdf_binary_dim_exceeds_u16"));
    };
    if map.row_order != RowOrder::TopFirst {
        return Err(bad(0, "sdf_needs_a_known_row_order"));
    }
    if map.sign != HeightSign::Stated {
        return Err(bad(0, "sdf_needs_a_known_sign"));
    }
    if map.x_offset_m != 0.0 || map.y_offset_m != 0.0 {
        return Err(bad(0, "sdf_cannot_hold_an_offset"));
    }
    if ny == 1 {
        return Err(bad(0, "sdf_one_row_is_a_profile"));
    }
    if ![map.dx_m, map.dy_m].iter().all(|p| p.is_finite() && *p > 0.0) {
        return Err(bad(0, "sdf_bad_pitch"));
    }
    let printable = |b: u8| b == b' ' || b.is_ascii_graphic();
    let id = origin.manufacturer;
    if id.trim().is_empty() || id.len() > 10 || !id.bytes().all(printable) {
        return Err(bad(0, "sdf_bad_manufacturer"));
    }
    if !is_date(origin.created) || !is_date(origin.modified) {
        return Err(bad(0, "sdf_bad_date"));
    }
    let expected = usize::from(nx).saturating_mul(usize::from(ny));
    if expected == 0 || map.heights_m.len() != expected {
        return Err(bad(0, "sdf_height_count_mismatch"));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(BINARY_HEADER_LEN.saturating_add(expected.saturating_mul(8)))
        .map_err(|_| bad(0, "allocation_failed"))?;
    out.extend_from_slice(b"bISO-1.0");
    out.extend_from_slice(format!("{id:<10}").as_bytes());
    out.extend_from_slice(origin.created.as_bytes());
    out.extend_from_slice(origin.modified.as_bytes());
    out.extend_from_slice(&nx.to_le_bytes());
    out.extend_from_slice(&ny.to_le_bytes());
    out.extend_from_slice(&map.dx_m.to_le_bytes());
    out.extend_from_slice(&map.dy_m.to_le_bytes());
    out.extend_from_slice(&1.0_f64.to_le_bytes());
    // A negative Z resolution means "unknown".
    out.extend_from_slice(&(-1.0_f64).to_le_bytes());
    out.extend_from_slice(&[0, 7, 0]);
    for &cell in &map.heights_m {
        if cell.is_some_and(|z| !z.is_finite()) {
            return Err(bad(0, "non_finite_height"));
        }
        out.extend_from_slice(&cell.unwrap_or(f64::NAN).to_le_bytes());
    }
    let written = [("manufacid", id.trim()), ("createdate", origin.created), ("moddate", origin.modified)];
    let kept = |key: &str, text: &UntrustedText| written.contains(&(key, text.as_display().to_string().as_str()));
    let lost_metadata = map.metadata.iter().filter(|(k, v)| !kept(k, v)).map(|(k, _)| k.clone()).collect();
    Ok(WrittenSdf { bytes: out, lost_metadata })
}
