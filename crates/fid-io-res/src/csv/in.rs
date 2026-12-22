//! CSV, TSV and XLSX imports via a versioned column map.
use crate::trans::model::{SourceRow, SourceStatus};
use crate::{
    csv::{
        headings,
        map::{self, ColumnMap, Field, FieldType, Layout, LineEnding, Origin},
        out, xlsx,
    },
    exchange::*,
    trans::model::{SkippedRow, SourceText},
};
use fid_io_reg::{Budget, Principal};
use std::collections::BTreeMap;
pub const COMMAND: &str = "import.results_csv@1";
pub(super) struct Row {
    pub line: usize,
    /// How many cells it has, empty ones too.
    pub width: usize,
    pub cells: BTreeMap<usize, String>,
}
/// `strict`: a map was given. If it is of a user, it says which line end the file has.
fn delimited(bytes: &[u8], d: &map::Dialect, map: Option<Origin>) -> Result<Vec<Row>> {
    let (strict, user) = (map.is_some(), map == Some(Origin::User));
    let text = map::decode_utf8(bytes).map_err(|_| Error::malformed(1, "utf8"))?;
    if let Some(i) = text.split('\n').position(|s| s.len() > LINE) {
        return Err(Error::malformed(i + 1, "line_limit"));
    }
    // Split at LF, and take the CR away where there is one. A quoted field keeps its own line ends.
    let mut records = out::split_records(text, LineEnding::Lf.terminator());
    if records.len() > crate::trans::model::MAX_ROWS + 1000 {
        return Err(Error {
            code: "limit_exceeded",
            at: String::new(),
            column: "the table has more than a million rows".into(),
        });
    }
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
        if has_end && found != wanted && !d.any_line_ending() && user {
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
            // Without a map an empty line is no row.
            let cells = if s.trim().is_empty() && !strict {
                Vec::new()
            } else {
                d.decode_record(s).map_err(|_| Error::malformed(line, "record"))?
            };
            let width = cells.len();
            // Only in the first row an empty cell says something: that its column has no heading.
            let cells = cells.into_iter().enumerate().filter(|(_, c)| line == 1 || !c.trim().is_empty()).collect();
            let row = Row { line, width, cells };
            line += 1 + s.bytes().filter(|b| *b == b'\n').count();
            Ok(row)
        })
        .collect()
}
/// The rows of a sheet, and its name. A workbook with one sheet needs no name.
fn workbook(
    bytes: &[u8],
    name: Option<&str>,
    warnings: &mut Vec<(&'static str, String)>,
) -> Result<(Vec<Row>, String)> {
    let budget = Budget::new(Principal::Script, &Default::default()).map_err(|e| e.code())?;
    let book = xlsx::selected(bytes, budget, name).map_err(|e| e.code())?;
    let names = || {
        let all: Vec<String> = book.sheets.iter().take(20).map(|s| format!("{:?}", s.name.raw())).collect();
        all.join(", ")
    };
    let sheet = match (name, book.sheets.as_slice()) {
        (Some(name), sheets) => sheets.iter().find(|s| s.name.raw() == name).ok_or("sheet_not_found")?,
        (None, [one]) => one,
        (None, _) => {
            return Err(Error {
                code: "sheet_required",
                at: String::new(),
                column: format!("the workbook has {}", names()),
            })
        }
    };
    let rows = sheet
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
            Row { line: r as usize, width: 0, cells }
        })
        .collect();
    Ok((rows, sheet.name.raw().to_owned()))
}
/// The rows of a text table, split at the sign under which most headings are known.
fn guessed(bytes: &[u8]) -> Result<(Vec<Row>, map::Delimiter)> {
    let dialect = |delimiter| {
        map::Dialect::new(delimiter, map::DecimalMark::Point, true, LineEnding::Lf)
            .map_err(|_| Error::from("malformed"))
    };
    let text = map::decode_utf8(bytes).map_err(|_| Error::malformed(1, "utf8"))?;
    let first: usize = text.split_inclusive('\n').take(60).map(str::len).sum();
    let mut best = (map::Delimiter::Comma, (0, 0));
    for delimiter in [map::Delimiter::Semicolon, map::Delimiter::Tab, map::Delimiter::Comma] {
        let of = dialect(delimiter)?;
        let records = out::split_records(text.get(..first).unwrap_or(text), LineEnding::Lf.terminator());
        // A line that cannot be read here is refused with its number afterwards.
        let row = |s: &str| -> Option<Row> {
            let cells = of.decode_record(s.strip_suffix('\r').unwrap_or(s)).ok()?;
            Some(Row { line: 0, width: cells.len(), cells: cells.into_iter().enumerate().collect() })
        };
        let known = headings::known(&records.into_iter().filter_map(row).collect::<Vec<_>>());
        if known > best.1 {
            best = (delimiter, known);
        }
    }
    Ok((delimited(bytes, &dialect(best.0)?, None)?, best.0))
}
/// Resolve an explicitly supplied map through the same root authority as the data.
pub fn load_map(roots: &fid_io_reg::RootSet, principal: Principal, source: Option<&str>) -> Result<ColumnMap> {
    let file = roots.resolve_import(principal, source.ok_or("colmap_required")?).map_err(|e| e.code())?;
    map::load_user_map(file.file).map_err(|e| e.code().into())
}
/// Whether a cell is a unit of length or angle, as people write them.
pub(super) fn is_unit(cell: &str) -> bool {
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
    if map.is_some_and(|map| map.layout() != Layout::Long) {
        return Err("colmap_layout_unsupported".into());
    }
    if bytes.len() > MAX_INPUT {
        return Err("limit_exceeded".into());
    }
    let mut warnings = vec![];
    let workbook_input = bytes.starts_with(b"PK\x03\x04");
    let (rows, sheet, delimiter) = if workbook_input {
        let (rows, name) = workbook(bytes, sheet, &mut warnings)?;
        (rows, Some(name), map::Delimiter::Semicolon)
    } else if let Some(map) = map {
        (delimited(bytes, map.dialect(), Some(map.origin()))?, None, map.dialect().delimiter())
    } else {
        let (rows, delimiter) = guessed(bytes)?;
        (rows, None, delimiter)
    };
    let sheet = sheet.as_deref();
    let found = if map.is_none() { Some(headings::recognise(&rows, delimiter, workbook_input)?) } else { None };
    let map = map.or(found.as_ref().map(|f| &f.map)).ok_or("colmap_required")?;
    let before = found.as_ref().map_or(0, |f| f.before);
    // A table without a map may have empty rows, as spreadsheets write them.
    let empty = |row: &Row| row.cells.values().all(|cell| cell.trim().is_empty());
    let guessed = found.is_some();
    let mut rows = rows.into_iter().skip(before).filter(|row| !guessed || !empty(row));
    let feature = found.as_ref().and_then(|f| f.feature);
    let unit_of_headings = found.as_ref().and_then(|f| f.unit.clone());
    let mut headers = vec![];
    let mut heading_row = Row { line: 0, width: 0, cells: BTreeMap::new() };
    if map.dialect().header() {
        let row = rows.next().ok_or("malformed")?;
        heading_row = Row { line: row.line, width: row.width, cells: row.cells.clone() };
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
    let read = |i: usize| feature == Some(i) || slots.iter().any(|(_, pos)| *pos == i);
    let header = |i: usize| hdr.get(i).copied().filter(|h| !h.trim().is_empty());
    let shown = |i: usize| header(i).map_or_else(|| format!("column {}", i + 1), |h| h.chars().take(100).collect());
    let mut rows: Vec<Row> = rows.collect();
    if guessed {
        let column = |f: Field| slots.iter().find(|(c, _)| c.field == f).map(|(_, i)| *i);
        let names = [column(Field::CharacteristicId), column(Field::CharacteristicName)];
        let actual = column(Field::Actual).unwrap_or(0);
        let (mut summaries, mut other_order) = (Vec::new(), None);
        rows.retain(|row| {
            let cell = |i: usize| row.cells.get(&i).map_or("", |c| c.trim());
            let is_number = cell(actual).contains(|c: char| c.is_ascii_digit());
            if let Some(same) = (!is_number).then(|| headings::again(row, &heading_row)).flatten() {
                other_order = other_order.or((!same).then_some(row.line));
                return false;
            }
            // `Total` can be the name of a characteristic: then its row says more than a number.
            let more = [Field::CharacteristicId, Field::Nominal, Field::LowerLimit, Field::UpperLimit, Field::Status];
            let more = more
                .into_iter()
                .chain([Field::PartId])
                .filter_map(column)
                .any(|i| !cell(i).is_empty() && !headings::is_summary(cell(i)));
            let named = names.iter().flatten().any(|i| headings::is_summary(cell(*i)));
            // `Inspector: Ada` alone in its row.
            let mut filled = row.cells.values().filter(|c| !c.trim().is_empty());
            if let (Some(remark), None) = (filled.next().filter(|c| c.contains(':')), filled.next()) {
                summaries.push(format!("{} ({})", row.line, remark.trim().chars().take(30).collect::<String>()));
                return false;
            }
            let summary = named && !more || column(Field::PartId).is_some_and(|i| headings::is_summary(cell(i)));
            if summary {
                summaries.push(format!("{} ({})", row.line, cell(names.iter().flatten().copied().next().unwrap_or(0))));
            }
            !summary
        });
        if let Some(line) = other_order {
            let column = "the headings stand here once more, in another order.\nMake two tables of it".to_owned();
            return Err(Error { code: "headings_unclear", at: line.to_string(), column });
        }
        if let Some(first) = summaries.first() {
            let text = format!("{} that sum up others or are remarks, the first in line {first}", summaries.len());
            warnings.push(("lines_not_read", text));
        }
    }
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
        None if unit_slot.is_some() || unit_of_headings.is_some() => UnitPlace::Read,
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
    let mut skipped = vec![];
    let mut values = vec![];
    let mut normalized = 0;
    let mut software = None;
    let mut dates = 0_usize;
    let mut unknown_status: BTreeMap<String, usize> = BTreeMap::new();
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
                let raw = &if guessed { raw.trim().to_owned() } else { raw.clone() };
                if guessed && workbook_input && c.field == Field::TimestampText && raw.parse::<f64>().is_ok() {
                    dates += 1;
                    continue;
                }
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
            if let Some(feature) = feature {
                // Below the first row of its block a feature is often left out, and the name would be another one.
                let feature = row.cells.get(&feature).filter(|c| !c.trim().is_empty());
                let feature = feature.ok_or_else(|| Error::malformed(row.line, "feature"))?;
                let second = fields.get(&Field::CharacteristicName).map(String::as_str).unwrap_or_default();
                let whole = format!("{} {second}", feature.trim()).trim().to_owned();
                fields.insert(Field::CharacteristicName, whole);
            }
            if let Some(unit) = &unit_of_headings {
                // An angle in a table in mm is not in mm.
                let angle = fields.get(&Field::CharacteristicName).is_some_and(|name| headings::is_angle(name));
                if !angle {
                    fields.entry(Field::Unit).or_insert_with(|| unit.clone());
                }
            }
            let named =
                [Field::CharacteristicId, Field::CharacteristicName].map(|f| fields.get(&f).map(String::as_str));
            let char_id = input.link(named[0], named[1]).map_err(|e| Error { at: row.line.to_string(), ..e })?;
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
                if let (SourceStatus::Unrecognized, Some(word)) = (r.status, &r.status_text) {
                    *unknown_status.entry(word.chars().take(30).collect()).or_default() += 1;
                }
                normalized += changed;
                values.push(r)
            }
            Err(mut e) if skip => {
                if e.at.is_empty() {
                    e.at = row.line.to_string();
                }
                let said = |field| {
                    let (_, i) = slots.iter().find(|(c, _)| c.field == field)?;
                    row.cells.get(i).filter(|s| !s.trim().is_empty()).map(|s| SourceText::new(s))
                };
                skipped.push(SkippedRow {
                    at: e.at.clone(),
                    column: e.column.clone(),
                    reason: e.code,
                    characteristic: said(Field::CharacteristicId).or_else(|| said(Field::CharacteristicName)),
                    value: said(Field::Actual),
                    status: said(Field::Status),
                });
                dropped.push(e)
            }
            Err(e) => return Err(e),
        }
    }
    if dates > 0 {
        let text = format!("{dates}: a workbook keeps a date as a number, which is not read; write it as a text");
        warnings.push(("times_not_read", text));
    }
    if !unknown_status.is_empty() {
        let words: Vec<_> = unknown_status.iter().take(5).map(|(word, n)| format!("{word:?} ({n})")).collect();
        let more = if unknown_status.len() > 5 { ", ..." } else { "" };
        let text =
            format!("{}{more}: not known as passed or failed, so these results decide nothing", words.join(", "));
        warnings.push(("status_not_known", text));
    }
    let mut batch = input.batch(bytes, "results_csv", software.as_deref(), &values, vec![], skipped, &unit_place)?;
    if let Some(found) = found {
        warnings.splice(..0, found.said);
    } else {
        batch.map = Some(map.identity().to_cvalue());
    }
    batch.dropped = dropped;
    batch.warnings.splice(..0, warnings);
    batch.normalized = normalized;
    Ok(batch)
}
