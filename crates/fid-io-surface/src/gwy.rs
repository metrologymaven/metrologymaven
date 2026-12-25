//! Gwyddion native data files (`.gwy`, signature `GWYP`).
//!
//! Document: *Gwyddion User Guide*, "Gwyddion native data file format" (format text only, no
//! source code), <https://gwyddion.net/documentation/user-guide-en/gwyfile-format.html>.
//!
//! What it says and this reader does:
//! - Everything is little endian. An object is a NUL-terminated type name, a 32-bit size and its
//!   components; a component is a NUL-terminated name, a type character and the data.
//! - The top object is a `GwyContainer`. Image channel `N` is the component `/N/data`, a
//!   `GwyDataField` with `xres`, `yres`, `xreal`, `yreal`, `xoff`, `yoff`, `si_unit_xy`,
//!   `si_unit_z` and `data`, stored from **top to bottom** and left to right. The offsets are those
//!   of the top-left corner.
//! - A field may hold any quantity. The channel with the lowest number whose lateral and value
//!   units are both `m` is read; `gwy.channel` in the metadata names it.
//!
//! Left open by the document `[unverified]`:
//! - the component that holds the text of a `GwySIUnit`: `unitstr` in the sample files published
//!   on <https://gwyddion.net/download.php#sample-files>;
//! - a unit with a prefix. The old sample files write `nm` next to values that are plainly in
//!   metres, so only the plain `m` is read;
//! - what a mask means. It is a selection, not a set of void points: it is not applied, and
//!   `gwy.mask` in the metadata says that there is one. The format has no void value; a number that
//!   is not finite is refused.
//!
//! Files of Gwyddion 1.x (`GWYO`) are refused.

use fid_io_reg::{Budget, IoError, Position};

use crate::read::{bad, build_heights, byte_len, height, once, slice, take, truncated, Meta};
use crate::{checked_grid_cells, HeightSign, RowOrder, SurfaceFormat, SurfaceMap};

/// The bytes `start..end` of the file as a sequence of components.
#[derive(Clone, Copy)]
struct Object<'a> {
    file: &'a [u8],
    name: &'a [u8],
    pos: usize,
    end: usize,
}

struct Component<'a> {
    name: &'a [u8],
    kind: u8,
    /// Where the data starts, after the count of an array.
    at: usize,
    /// Items of an array, 1 otherwise.
    items: usize,
}

/// A NUL-terminated string that ends before `end`, and the position after it.
fn string(file: &[u8], at: usize, end: usize) -> Result<(&[u8], usize), IoError> {
    let area = file.get(at..end).ok_or(truncated(file.len()))?;
    let len = area.iter().position(|&b| b == 0).ok_or(bad(at, "gwy_unterminated_string"))?;
    Ok((area.get(..len).unwrap_or_default(), at + len + 1))
}

fn size(file: &[u8], at: usize) -> Result<usize, IoError> {
    usize::try_from(u32::from_le_bytes(take(file, at)?)).map_err(|_| bad(at, "gwy_size_overflow"))
}

impl<'a> Object<'a> {
    /// The object at `at`, which must end before `limit`.
    fn new(file: &'a [u8], at: usize, limit: usize) -> Result<Self, IoError> {
        let (name, at) = string(file, at, limit)?;
        let pos = at + 4;
        let end = pos.checked_add(size(file, at)?).ok_or(bad(at, "gwy_size_overflow"))?;
        if end > file.len() {
            return Err(truncated(file.len()));
        }
        if end > limit {
            return Err(bad(at, "gwy_object_exceeds_its_parent"));
        }
        Ok(Object { file, name, pos, end })
    }

    fn next(&mut self, budget: &mut Budget) -> Result<Option<Component<'a>>, IoError> {
        if self.pos >= self.end {
            return Ok(None);
        }
        budget.charge_elements(1, Position::byte(self.pos as u64))?;
        let (name, kind_at) = string(self.file, self.pos, self.end)?;
        let [kind] = take::<1>(self.file, kind_at)?;
        let mut at = kind_at + 1;
        let mut items = 1;
        if kind.is_ascii_uppercase() {
            items = size(self.file, at)?;
            at += 4;
            if items == 0 {
                return Err(bad(at, "gwy_empty_array"));
            }
        }
        let width = match kind.to_ascii_lowercase() {
            b'b' if kind == b'b' => Some(1),
            b'c' => Some(1),
            b'i' => Some(4),
            b'q' | b'd' => Some(8),
            b's' | b'o' => None,
            _ => return Err(bad(kind_at, "gwy_unknown_component_type")),
        };
        let after = match width {
            Some(w) => at.checked_add(byte_len(items, w, at)?).ok_or(bad(at, "gwy_size_overflow"))?,
            None => {
                let mut next = at;
                for _ in 0..items {
                    budget.charge_elements(1, Position::byte(next as u64))?;
                    next = if kind.eq_ignore_ascii_case(&b's') {
                        string(self.file, next, self.end)?.1
                    } else {
                        Object::new(self.file, next, self.end)?.end
                    };
                }
                next
            }
        };
        if after > self.end {
            return Err(bad(at, "gwy_component_exceeds_its_object"));
        }
        self.pos = after;
        Ok(Some(Component { name, kind, at, items }))
    }
}

/// The unit text of a `GwySIUnit`.
fn unit<'a>(parent: &Object<'a>, c: &Component<'a>, budget: &mut Budget) -> Result<&'a [u8], IoError> {
    let mut object = Object::new(parent.file, c.at, parent.end)?;
    if c.kind != b'o' || object.name != b"GwySIUnit" {
        return Err(bad(c.at, "gwy_bad_unit"));
    }
    let mut text = None;
    while let Some(part) = object.next(budget)? {
        if part.name == b"unitstr" && part.kind == b's' {
            once(&mut text, string(object.file, part.at, object.end)?.0, Position::byte(part.at as u64))?;
        }
    }
    Ok(text.unwrap_or_default())
}

struct Field {
    nx: u32,
    ny: u32,
    dx_m: f64,
    dy_m: f64,
    x_offset_m: f64,
    y_offset_m: f64,
    data_at: usize,
}

/// Reads a `GwyDataField`; `None` when its units are not metres.
fn field(mut object: Object<'_>, budget: &mut Budget) -> Result<Option<Field>, IoError> {
    if object.name != b"GwyDataField" {
        return Err(bad(object.pos, "gwy_channel_is_not_a_data_field"));
    }
    let start = object.pos;
    let missing = |reason| bad(start, reason);
    let (mut nx, mut ny, mut xreal, mut yreal, mut xoff, mut yoff) = (None, None, None, None, None, None);
    let (mut unit_xy, mut unit_z, mut data) = (None, None, None);
    while let Some(c) = object.next(budget)? {
        let at = Position::byte(c.at as u64);
        let int = |c: &Component<'_>| {
            u32::try_from(i32::from_le_bytes(take(object.file, c.at)?)).map_err(|_| bad(c.at, "gwy_bad_resolution"))
        };
        let real = |c: &Component<'_>| {
            let v = f64::from_le_bytes(take(object.file, c.at)?);
            Some(v).filter(|v| v.is_finite()).ok_or(bad(c.at, "gwy_non_finite_component"))
        };
        match (c.name, c.kind) {
            (b"xres", b'i') => once(&mut nx, int(&c)?, at)?,
            (b"yres", b'i') => once(&mut ny, int(&c)?, at)?,
            (b"xreal", b'd') => once(&mut xreal, real(&c)?, at)?,
            (b"yreal", b'd') => once(&mut yreal, real(&c)?, at)?,
            (b"xoff", b'd') => once(&mut xoff, real(&c)?, at)?,
            (b"yoff", b'd') => once(&mut yoff, real(&c)?, at)?,
            (b"si_unit_xy", _) => once(&mut unit_xy, unit(&object, &c, budget)?, at)?,
            (b"si_unit_z", _) => once(&mut unit_z, unit(&object, &c, budget)?, at)?,
            (b"data", b'D') => once(&mut data, (c.at, c.items), at)?,
            _ => {}
        }
    }
    let nx = nx.ok_or(missing("gwy_missing_xres"))?;
    let ny = ny.ok_or(missing("gwy_missing_yres"))?;
    let (data_at, items) = data.ok_or(missing("gwy_missing_data"))?;
    if checked_grid_cells(nx, ny, Position::byte(start as u64))? != items {
        return Err(bad(data_at, "gwy_wrong_number_of_samples"));
    }
    if (unit_xy, unit_z) != (Some(b"m"), Some(b"m")) {
        return Ok(None);
    }
    let dx_m = xreal.ok_or(missing("gwy_missing_xreal"))? / f64::from(nx);
    let dy_m = yreal.ok_or(missing("gwy_missing_yreal"))? / f64::from(ny);
    if !(dx_m > 0.0 && dy_m > 0.0) {
        return Err(missing("gwy_bad_physical_size"));
    }
    let (x_offset_m, y_offset_m) = (xoff.unwrap_or(0.0), yoff.unwrap_or(0.0));
    Ok(Some(Field { nx, ny, dx_m, dy_m, x_offset_m, y_offset_m, data_at }))
}

/// `N` and the rest of a component name `/N/rest`.
fn channel(name: &[u8]) -> Option<(u32, &str)> {
    let (number, rest) = std::str::from_utf8(name).ok()?.strip_prefix('/')?.split_once('/')?;
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((number.parse().ok()?, rest))
}

/// Parses the first height channel of a `.gwy` file into SI metres under `budget`.
pub fn parse_gwy(bytes: &[u8], budget: &mut Budget) -> Result<SurfaceMap, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    if slice(bytes, 0, 4)? != b"GWYP" {
        return Err(bad(0, "gwy_invalid_magic"));
    }
    let top = Object::new(bytes, 4, bytes.len())?;
    if top.name != b"GwyContainer" {
        return Err(bad(4, "gwy_top_object_is_not_a_container"));
    }
    if top.end != bytes.len() {
        return Err(bad(top.end, "gwy_surplus_data"));
    }

    let mut best: Option<(u32, Field)> = None;
    let mut channels = 0u32;
    let mut walk = top;
    while let Some(c) = walk.next(budget)? {
        if let (Some((number, "data")), b'o') = (channel(c.name), c.kind) {
            channels = channels.saturating_add(1);
            if let Some(f) = field(Object::new(bytes, c.at, top.end)?, budget)? {
                match &best {
                    Some((n, _)) if *n == number => return Err(bad(c.at, "gwy_duplicate_channel")),
                    Some((n, _)) if *n < number => {}
                    _ => best = Some((number, f)),
                }
            }
        }
    }
    if channels == 0 {
        return Err(bad(4, "gwy_no_image_channel"));
    }
    let (number, f) = best.ok_or(bad(4, "gwy_no_channel_in_metres"))?;

    let mut meta = Meta::default();
    let start = Position::byte(0);
    meta.put(budget, start, "gwy.channel", number.to_string().as_bytes())?;
    meta.put(budget, start, "gwy.channels", channels.to_string().as_bytes())?;
    let doubt = b"the name `unitstr` of the unit's text is in the sample files, not in the document";
    meta.put(budget, start, "unverified.unit_field", doubt)?;
    let mut walk = top;
    while let Some(c) = walk.next(budget)? {
        match (channel(c.name), c.kind) {
            (Some((n, "data/title")), b's') if n == number => {
                let title = string(bytes, c.at, top.end)?.0;
                meta.put(budget, Position::byte(c.at as u64), "gwy.title", title)?;
            }
            (Some((n, "mask")), _) if n == number => meta.put(budget, start, "gwy.mask", b"present, not applied")?,
            _ => {}
        }
    }

    let n = checked_grid_cells(f.nx, f.ny, start)?;
    let heights_m = build_heights(n, Position::byte(f.data_at as u64), budget, |i| {
        let off = f.data_at + i * 8;
        height(f64::from_le_bytes(take(bytes, off)?), Position::byte(off as u64))
    })?;
    Ok(SurfaceMap {
        format: SurfaceFormat::GwyddionGwy,
        nx: f.nx,
        ny: f.ny,
        dx_m: f.dx_m,
        dy_m: f.dy_m,
        x_offset_m: f.x_offset_m,
        y_offset_m: f.y_offset_m,
        row_order: RowOrder::TopFirst,
        sign: HeightSign::Stated,
        heights_m,
        metadata: meta.0,
    })
}
