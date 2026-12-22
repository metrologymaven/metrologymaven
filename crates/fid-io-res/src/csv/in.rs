//! CSV, TSV and XLSX imports via a versioned column map.
use crate::trans::model::SourceRow;
use crate::{
    csv::{
        map::{self, ColumnMap, Field, FieldType, Layout, LineEnding, Origin},
        out, xlsx,
    },
    exchange::*,
};
use fid_io_reg::{Budget, Principal};
use std::collections::BTreeMap;
pub const COMMAND: &str = "import.results_csv@1";
struct Row {
    line: usize,
    cells: BTreeMap<usize, String>,
}
fn delimited(bytes: &[u8], map: &ColumnMap) -> Result<Vec<Row>> {
    let d = map.dialect();
    let text = map::decode_utf8(bytes).map_err(|_| Error::malformed(1, "utf8"))?;
    if let Some(i) = text.split('\n').position(|s| s.len() > LINE) {
        return Err(Error::malformed(i + 1, "line_limit"));
    }
    // Split at LF, and take the CR away where there is one. A quoted field keeps its own line ends.
    let mut records = out::split_records(text, LineEnding::Lf.terminator());
    let ended = text.ends_with('\n');
    let last = records.len();
    let wanted = d.line_ending();
    let mut line = 1;
    for (i, record) in records.iter_mut().enumerate() {
        let (body, found) = match record.strip_suffix('\r') {
            Some(body) => (body, LineEnding::Crlf),
            None => (*record, LineEnding::Lf),
        };
        let has_end = i + 1 < last || ended;
        // The built-in maps have a line end for writing. Only a map of the user insists on it.
        if has_end && found != wanted && !d.any_line_ending() && map.origin() == Origin::User {
            return Err(Error::malformed(
                line,
                format!(
                    "line_ending: the file has {} and the map says {}; leave line_ending out of the map to read both",
                    found.as_str(),
                    wanted.as_str()
                ),
            ));
        }
        line += 1 + body.bytes().filter(|b| *b == b'\n').count();
        if has_end {
            *record = body;
        }
    }
    line = 1;
    records
        .into_iter()
        .map(|s| {
            if s.len() > LINE {
                return Err(Error::malformed(line, "line_limit"));
            }
            let cells =
                d.decode_record(s).map_err(|_| Error::malformed(line, "record"))?.into_iter().enumerate().collect();
            let row = Row { line, cells };
            line += 1 + s.bytes().filter(|b| *b == b'\n').count();
            Ok(row)
        })
        .collect()
}
fn workbook(bytes: &[u8], name: &str, warnings: &mut Vec<(&'static str, String)>) -> Result<Vec<Row>> {
    let book =
        xlsx::selected(bytes, Budget::new(Principal::Script, &Default::default()).map_err(|e| e.code())?, Some(name))
            .map_err(|e| e.code())?;
    let sheet = book.sheets.iter().find(|s| s.name.raw() == name).ok_or("sheet_not_found")?;
    Ok(sheet
        .table()
        .into_iter()
        .map(|(r, cols)| {
            let cells = cols
                .into_iter()
                .map(|(c, cell)| {
                    let value = cell.value();
                    if cell.kind == xlsx::Kind::Formula {
                        warnings.push((
                            if value.is_ok() { "formula_cached_value_used" } else { "no_cached_value" },
                            sheet.position((r, c)),
                        ))
                    }
                    ((c - 1) as usize, value.unwrap_or("").into())
                })
                .collect();
            Row { line: r as usize, cells }
        })
        .collect())
}
/// Resolve an explicitly supplied map through the same root authority as the data.
pub fn load_map(roots: &fid_io_reg::RootSet, principal: Principal, source: Option<&str>) -> Result<ColumnMap> {
    let file = roots.resolve_import(principal, source.ok_or("colmap_required")?).map_err(|e| e.code())?;
    map::load_user_map(file.file).map_err(|e| e.code().into())
}
/// Whether a cell is a unit of length or angle, as people write them.
fn is_unit(cell: &str) -> bool {
    const UNITS: [&str; 42] = [
        "m",
        "dm",
        "cm",
        "mm",
        "um",
        "\u{b5}m",
        "\u{3bc}m",
        "nm",
        "in",
        "inch",
        "inches",
        "\"",
        "''",
        "ft",
        "foot",
        "feet",
        "thou",
        "mil",
        "mils",
        "zoll",
        "deg",
        "degs",
        "\u{b0}",
        "grad",
        "rad",
        "degree",
        "degrees",
        "meter",
        "metre",
        "millimeter",
        "millimetre",
        "millimeters",
        "millimetres",
        "centimeter",
        "centimetre",
        "micrometer",
        "micrometre",
        "micrometers",
        "micrometres",
        "mikrometer",
        "micron",
        "microns",
    ];
    let cell = cell.trim().to_lowercase();
    UNITS.contains(&cell.strip_suffix('.').unwrap_or(&cell))
}
/// Whether a column that the map does not read may state units: under a header that says nothing else, always;
/// under one that names a unit among other things, if any cell is a unit; without a header, if every cell is
/// one. Blank cells say nothing.
fn states_units<'a>(header: Option<&str>, cells: impl Iterator<Item = &'a str>) -> bool {
    const NAMES: [&str; 9] =
        ["unit", "units", "uom", "einheit", "einheiten", "unit\u{e9}", "unite", "unidad", "unit\u{e0}"];
    let mut cells = cells.filter(|c| !c.trim().is_empty()).peekable();
    if cells.peek().is_none() {
        return false;
    }
    let Some(header) = header else { return cells.all(is_unit) };
    let header = header.trim().to_lowercase();
    let mut words = header.split(|c: char| !c.is_alphanumeric());
    NAMES.contains(&header.as_str())
        || (header.contains("einheit") || words.any(|w| NAMES.contains(&w))) && cells.any(is_unit)
}
pub fn import(
    bytes: &[u8],
    map: Option<&ColumnMap>,
    sheet: Option<&str>,
    skip: bool,
    input: &Input<'_>,
) -> Result<Batch> {
    let map = map.ok_or("colmap_required")?;
    if map.layout() != Layout::Long {
        return Err("colmap_layout_unsupported".into());
    }
    if bytes.len() > MAX_INPUT {
        return Err("limit_exceeded".into());
    }
    let mut warnings = vec![];
    let workbook_input = bytes.starts_with(b"PK\x03\x04");
    let sheet = sheet.filter(|_| workbook_input);
    let mut rows = if workbook_input {
        workbook(bytes, sheet.ok_or("sheet_required")?, &mut warnings)?
    } else {
        delimited(bytes, map)?
    }
    .into_iter();
    let mut headers = vec![];
    if map.dialect().header() {
        let row = rows.next().ok_or("malformed")?;
        for (i, v) in row.cells {
            headers.resize(i + 1, String::new());
            if let Some(h) = headers.get_mut(i) {
                *h = v
            }
        }
    }
    let hdr = headers.iter().map(String::as_str).collect::<Vec<_>>();
    let mut slots = vec![];
    for (i, c) in map.columns().iter().enumerate() {
        let pos = if map.dialect().header() {
            c.locate(&hdr, i).map_err(|_| Error::malformed(1, c.field))?
        } else {
            c.index.map(|i| i as usize)
        };
        if pos.is_none() && c.required {
            return Err(Error::malformed(1, c.field));
        }
        if let Some(pos) = pos {
            slots.push((c, pos))
        }
    }
    let read = |i: usize| slots.iter().any(|(_, pos)| *pos == i);
    let header = |i: usize| hdr.get(i).copied().filter(|h| !h.trim().is_empty());
    let shown = |i: usize| header(i).map_or_else(|| format!("column {}", i + 1), |h| h.chars().take(100).collect());
    let rows: Vec<Row> = rows.collect();
    let unit_slot = slots.iter().find(|(c, _)| c.field == Field::Unit).map(|(_, pos)| *pos);
    let filled = |row: &Row, i: usize| row.cells.get(&i).is_some_and(|c| !c.trim().is_empty());
    // The columns that the map does not read, with their cells in the rows that a given unit would be for:
    // where the map finds a unit, another column may say anything.
    let mut unread: BTreeMap<usize, Vec<&str>> =
        (0..hdr.len()).filter(|i| !read(*i) && header(*i).is_some()).map(|i| (i, Vec::new())).collect();
    let mut stray = 0_usize;
    let mut first_stray = 0;
    for row in &rows {
        let without_unit = unit_slot.is_none_or(|i| !filled(row, i));
        let mut nameless = false;
        for (i, cell) in row.cells.iter().filter(|(i, cell)| !read(**i) && !cell.trim().is_empty()) {
            nameless |= header(*i).is_none();
            let cells = unread.entry(*i).or_default();
            if without_unit {
                cells.push(cell);
            }
        }
        if nameless && !hdr.is_empty() {
            stray += 1;
            first_stray = if stray == 1 { row.line } else { first_stray };
        }
    }
    let unit_column = unread.iter().find(|(i, cells)| states_units(header(**i), cells.iter().copied()));
    let unit_place = match unit_column {
        Some((i, _)) => UnitPlace::Unread(shown(*i)),
        None if unit_slot.is_some() => UnitPlace::Read,
        None => UnitPlace::None,
    };
    if stray > 0 {
        warnings.push(("cells_without_header", format!("{stray}, the first in line {first_stray}")));
    }
    // Cells without a header in a table with headers are named above by their line.
    let names: Vec<usize> = unread.keys().copied().filter(|i| hdr.is_empty() || header(*i).is_some()).collect();
    if !names.is_empty() {
        let more = if names.len() > 20 { ", ..." } else { "" };
        let names: Vec<String> = names.iter().take(20).map(|i| shown(*i)).collect();
        warnings.push(("columns_not_read", format!("{}{more}", names.join(", "))));
    }
    let mut dropped = vec![];
    let mut values = vec![];
    let mut normalized = 0;
    let mut software = None;
    for row in rows {
        let mut changed = 0;
        let mut fields = BTreeMap::new();
        let mut parse = || -> Result<_> {
            for &(c, i) in &slots {
                let fail = || {
                    Error::malformed(
                        sheet.map_or_else(
                            || row.line.to_string(),
                            |s| format!("{s}!{}", xlsx::a1((row.line as u32, i as u32 + 1))),
                        ),
                        c.field,
                    )
                };
                let Some(raw) = row.cells.get(&i).filter(|s| !s.trim().is_empty()) else {
                    // A unit that the caller gives is for exactly these rows.
                    if c.required && !(c.field == Field::Unit && input.unit.is_some()) {
                        return Err(fail());
                    }
                    continue;
                };
                let v = if c.field.field_type() == FieldType::Decimal {
                    let s = if workbook_input && raw.contains('.') {
                        // Native numeric cells are point-decimal regardless of the CSV dialect.
                        map.dialect().from_point_decimal(raw).map_err(|_| fail())?;
                        raw.clone()
                    } else {
                        map.dialect().to_point_decimal(raw).map_err(|_| fail())?
                    };
                    changed += usize::from(&s != raw);
                    s
                } else {
                    raw.clone()
                };
                fields.insert(c.field, v);
            }
            let char_id = input.link(
                fields.get(&Field::CharacteristicId).map(String::as_str),
                fields.get(&Field::CharacteristicName).map(String::as_str),
            )?;
            if let Some(name) = fields.get(&Field::SourceSoftware) {
                if software.as_ref().is_some_and(|old| old != name) {
                    return Err(Error::malformed(row.line, "source_software"));
                }
                software = Some(name.clone())
            }
            Ok(SourceRow { source_line: u32::try_from(row.line).ok(), ..source_row(&fields, char_id) })
        };
        match parse() {
            Ok(r) => {
                normalized += changed;
                values.push(r)
            }
            Err(e) if skip => dropped.push(e),
            Err(e) => return Err(e),
        }
    }
    let mut batch = input.batch(bytes, "results_csv", software.as_deref(), &values, vec![], &unit_place)?;
    batch.map = Some(map.identity().to_cvalue());
    batch.dropped = dropped;
    batch.warnings.splice(..0, warnings);
    batch.normalized = normalized;
    Ok(batch)
}
