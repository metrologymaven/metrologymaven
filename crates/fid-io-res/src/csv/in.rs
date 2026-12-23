//! CSV, TSV and XLSX imports via a versioned column map.
use crate::trans::model::{SourceRow, SourceStatus};
use crate::{
    csv::{
        headings::{self, canonical},
        limit_unit::{
            is_unit_cell, Asked, Headings, Judged as Judging, Mention, Mentions, RowSays, Value, ANOTHER, VALUES,
        },
        limits::{self, Judged},
        map::{self, ColumnMap, Field, FieldType, Layout, LineEnding, Origin},
        out,
        reading::{file_mark, headings_mark, Reading, FIRST_ROWS},
        units, xlsx,
    },
    exchange::*,
    trans::model::{BesideResults, SkippedRow, SourceText},
};
use fid_io_reg::{Budget, Principal};
use std::collections::{BTreeMap, BTreeSet};
pub const COMMAND: &str = "import.results_csv@1";
pub(super) struct Row {
    pub line: usize,
    /// How many cells it has, empty ones too.
    pub width: usize,
    pub cells: BTreeMap<usize, String>,
    /// Cells of a workbook that are not what their text says.
    pub kinds: BTreeMap<usize, Kind>,
    /// What a workbook shows beside the number of a cell.
    pub more: BTreeMap<usize, String>,
}
/// What a cell of a workbook is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Number,
    /// A number that is shown as a date or a time.
    Date,
    Text,
    /// Yes or no, or an error.
    Other,
}
/// Where the columns of a table are said.
#[derive(Clone, Copy)]
pub enum How<'a> {
    Map(&'a ColumnMap),
    Reading(&'a Reading),
    /// Nowhere: they are recognised, or taken from one of these readings of earlier tables, the latest first.
    Show(&'a [Reading]),
    /// Shown like it, and read by the reading that a folder has for it.
    Planned(&'a Plan),
}
/// How a table would be read, with what there is to say about it.
#[derive(Debug, Clone)]
pub struct Plan {
    pub reading: Reading,
    pub said: Vec<Warning>,
}
/// Names that can be angles and are named one by one.
const MAX_ANGLES: usize = 10;
/// Rows that an answer shows first.
const SHOWN: usize = 3;
/// The map of a user says which line end the file has.
fn delimited(bytes: &[u8], d: &map::Dialect, map: Option<Origin>) -> Result<Vec<Row>> {
    let user = map == Some(Origin::User);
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
            // Without a map an empty line is no row, and with one the import says what it is.
            let cells = if s.trim().is_empty() {
                Vec::new()
            } else {
                d.decode_record(s).map_err(|_| Error::malformed(line, "record"))?
            };
            let width = cells.len();
            // Only in the first row an empty cell says something: that its column has no heading.
            let cells = cells.into_iter().enumerate().filter(|(_, c)| line == 1 || !c.trim().is_empty()).collect();
            let row = Row { line, width, cells, kinds: BTreeMap::new(), more: BTreeMap::new() };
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
    let mut rounded = Vec::new();
    let rows = sheet
        .table()
        .into_iter()
        .map(|(r, cols)| {
            let (mut kinds, mut more) = (BTreeMap::new(), BTreeMap::new());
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
                    let kind = match cell.kind {
                        _ if cell.is_date() => Kind::Date,
                        xlsx::Kind::Number => Kind::Number,
                        xlsx::Kind::Boolean | xlsx::Kind::Error => Kind::Other,
                        xlsx::Kind::Formula if value.is_ok_and(|v| v.trim().parse::<f64>().is_ok()) => Kind::Number,
                        _ => Kind::Text,
                    };
                    kinds.insert((c - 1) as usize, kind);
                    if let Some(shown) = cell.shows_more() {
                        more.insert((c - 1) as usize, shown);
                    }
                    let value = value.unwrap_or("");
                    let shown = if kind == Kind::Number { xlsx::shown_number(value) } else { None };
                    if let Some(shown) = &shown {
                        rounded.push((sheet.position((r, c)), value.trim().to_owned(), shown.clone()));
                    }
                    ((c - 1) as usize, shown.unwrap_or_else(|| value.into()))
                })
                .collect();
            Row { line: r as usize, width: 0, cells, kinds, more }
        })
        .collect();
    if let Some((place, stored, shown)) = rounded.first() {
        let text = format!(
            "{} numbers of the workbook have more digits than a spreadsheet shows and are read as it shows them, with 15: \
             {stored} in {place} as {shown}",
            rounded.len()
        );
        warnings.push(("numbers_as_shown", text));
    }
    if sheet.hidden {
        warnings.push(("hidden_cells", "the sheet is hidden in the workbook, and it is read".to_owned()));
    }
    let used = sheet.table();
    let mut hidden = sheet.hidden_rows.iter().filter(|r| used.contains_key(r)).peekable();
    if let Some(first) = hidden.peek().copied() {
        let text = format!("{} rows are hidden in the workbook and are read, the first is row {first}", hidden.count());
        warnings.push(("hidden_cells", text));
    }
    let is_used = |(a, b): &(u32, u32)| used.values().any(|cells| cells.range(*a..=(*b).max(*a)).next().is_some());
    let columns: Vec<String> =
        sheet.hidden_columns.iter().filter(|c| is_used(c)).map(|(a, _)| xlsx::a1((1, *a))).collect();
    if let Some(first) = columns.first() {
        let text =
            format!("{} hidden places with columns are read like the others, the first at {first}", columns.len());
        warnings.push(("hidden_cells", text));
    }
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
            let width = cells.len();
            Some(Row {
                line: 0,
                width,
                cells: cells.into_iter().enumerate().collect(),
                kinds: BTreeMap::new(),
                more: BTreeMap::new(),
            })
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
    const UNITS: [&str; 46] = [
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
        "meters",
        "metres",
        "millimeter",
        "millimetre",
        "millimeters",
        "millimetres",
        "centimeter",
        "centimetre",
        "centimeters",
        "centimetres",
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
/// The characteristic of a row that is left out, as its result would have it. `None` if it does not say so.
fn characteristic_of(
    row: &Row,
    said: &impl Fn(Field) -> Option<SourceText>,
    feature: Option<usize>,
    input: &Input<'_>,
) -> Option<String> {
    let text = |field| said(field).map(|t: SourceText| t.raw().to_owned());
    let mut name = text(Field::CharacteristicName);
    if let Some(feature) = feature {
        let feature = row.cells.get(&feature).map(|c| c.trim()).filter(|c| !c.is_empty())?;
        name = Some(format!("{feature} {}", name.unwrap_or_default().trim()).trim().to_owned());
    }
    let id = text(Field::CharacteristicId);
    // One that the project does not have is left out for that. It is still of its own characteristic.
    input.link(id.as_deref(), name.as_deref()).ok().or(id).or(name)
}
/// The dialect of a reading.
fn dialect_of(reading: &Reading) -> Result<map::Dialect> {
    let mark = reading.decimal.unwrap_or(map::DecimalMark::Point);
    map::Dialect::new(reading.separator, mark, true, LineEnding::Lf).map_err(|_| Error::from("reading_invalid"))
}
/// The rows of a table that nobody described, and how they are read. An earlier table with the same headings
/// says which column is what; everything else is judged by this table.
fn shown(
    bytes: &[u8],
    workbook: Option<Vec<Row>>,
    sheet: Option<&str>,
    earlier: &[Reading],
) -> Result<(Vec<Row>, Reading, Vec<Warning>)> {
    let native = workbook.is_some();
    let (rows, separator) = match workbook {
        Some(rows) => (rows, map::Delimiter::Semicolon),
        None => guessed(bytes)?,
    };
    let file = file_mark(bytes, sheet);
    let has = |rows: &[Row], r: &Reading| rows.iter().take(FIRST_ROWS).any(|row| headings_mark(row) == r.headings);
    let read = |rows: &[Row], separator, given: Option<&Reading>| {
        let found = headings::recognise(rows, separator, native, given)?;
        let row = rows.get(found.before).ok_or("malformed")?;
        Ok::<_, Error>((Reading::new(file.clone(), row, separator, &found), found.said))
    };
    let recognised = read(&rows, separator, None);
    // With headings that nobody knows, the sign between the columns is not known either.
    let mut other = None;
    let known = earlier.iter().find(|r| {
        if native || r.separator == separator {
            return has(&rows, r);
        }
        let split = dialect_of(r).and_then(|dialect| delimited(bytes, &dialect, None));
        let fits = split.as_ref().is_ok_and(|rows| has(rows, r));
        if fits {
            other = split.ok().map(|rows| (rows, r.separator));
        }
        fits
    });
    let Some(known) = known else { return recognised.map(|(reading, said)| (rows, reading, said)) };
    let (rows, separator) = other.unwrap_or((rows, separator));
    let (mut reading, mut said) = read(&rows, separator, Some(known))?;
    reading.limits.clone_from(&known.limits);
    if let Ok((plain, _)) = &recognised {
        // The reading of a table with allowed deviations has no limits, and that of a person can leave them out.
        let limits = [Field::LowerLimit, Field::UpperLimit].into_iter();
        let limits: Vec<String> = limits
            .filter(|f| !reading.columns.contains_key(f) && !known.columns.contains_key(f))
            .filter_map(|f| plain.columns.get(&f))
            .map(|i| (i + 1).to_string())
            .collect();
        if !limits.is_empty() {
            let text = format!(
                "the earlier import read no limits, and so does this one. This table has them in column {}: put them \
                 as lower= and upper= into the reading, if they shall be read",
                limits.join(" and ")
            );
            said.insert(0, ("limits_not_read", text));
        }
    }
    if let Err(e) = &recognised {
        if e.code == "headings_unclear" {
            let why = e.column.lines().next().unwrap_or_default();
            let text = format!("without the earlier import this table would be refused: {} {why}", e.at);
            said.insert(0, ("headings_unclear", text.replace("  ", " ")));
        }
    }
    if !recognised.is_ok_and(|(plain, _)| plain.same_way(&reading)) {
        let text = "the columns are those of an earlier import of a table with these headings; the unit, the decimal \
                    mark and the limits are judged by this table";
        said.insert(0, ("read_as_before", text.to_owned()));
    }
    Ok((rows, reading, said))
}
/// A result as a person reads it, before it is stored.
fn sentence(row: &SourceRow, input: &Input<'_>) -> String {
    let cut = |s: &str| s.trim().chars().take(60).collect::<String>();
    let get = |s: &Option<String>| s.as_deref().filter(|s| !s.trim().is_empty()).map(cut);
    // A characteristic that the project has already is known by its ID, which says nothing to a person.
    let id = get(&row.characteristic).filter(|id| fid_project::Uuid::parse(id).is_err());
    let name = match (id, get(&row.measurand)) {
        (Some(id), Some(name)) if id != name => format!("{id} ({name})"),
        (_, Some(name)) => name,
        (id, None) => id.unwrap_or_default(),
    };
    let mut text = format!("line {}: {name}", row.source_line.unwrap_or(0));
    if let Some(part) = get(&row.part) {
        text.push_str(&format!(", part {part}"));
    }
    let unit = get(&row.unit).or_else(|| input.unit_for(row).map(cut));
    let value = get(&row.value).unwrap_or_default();
    text.push_str(&format!(": measured {value} {}", unit.as_deref().unwrap_or("without a unit")));
    if let Some(nominal) = get(&row.nominal) {
        text.push_str(&format!(", nominal {nominal}"));
    }
    match (get(&row.lower_limit), get(&row.upper_limit)) {
        (Some(low), Some(high)) => text.push_str(&format!(", limits {low} to {high}")),
        (Some(low), None) => text.push_str(&format!(", lower limit {low}")),
        (None, Some(high)) => text.push_str(&format!(", upper limit {high}")),
        (None, None) => text.push_str(", no limits"),
    }
    let of = &row.deviations;
    if of.lower.is_some() || of.upper.is_some() {
        let stated = |d: &Option<String>| get(d).unwrap_or_else(|| "nothing".to_owned());
        text.push_str(&format!(" from {} and {}", stated(&of.lower), stated(&of.upper)));
    }
    if let Some(status) = get(&row.status_text) {
        text.push_str(&format!(", status {status}"));
    }
    text.chars().take(250).collect()
}
/// How far a result is from its nominal, or without one outside of its limits.
fn deviation(row: &SourceRow) -> Option<f64> {
    let number = |s: &Option<String>| s.as_deref()?.trim().parse::<f64>().ok();
    let value = number(&row.value)?;
    let nominal = number(&row.nominal).map(|n| (value - n).abs());
    let below = number(&row.lower_limit).map(|low| low - value);
    let above = number(&row.upper_limit).map(|high| value - high);
    nominal.or_else(|| [below, above].into_iter().flatten().reduce(f64::max))
}
/// The first rows, as they would be stored.
/// Each unit of the rows with the number of its rows and the first of them; rows without one under an empty name.
fn units_of(rows: &[SourceRow], input: &Input<'_>) -> BTreeMap<String, (usize, String)> {
    let mut all: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for row in rows {
        let unit = row.unit.as_deref().filter(|u| !u.trim().is_empty()).or_else(|| input.unit_for(row));
        let known = unit.map(|unit| (canonical(unit), unit.trim().to_owned()));
        let unit = known.map(|((name, length), unit)| if length { name } else { unit }).unwrap_or_default();
        all.entry(unit).or_insert_with(|| (0, sentence(row, input))).0 += 1;
    }
    all
}
fn samples(rows: &[SourceRow], input: &Input<'_>) -> Vec<String> {
    rows.iter().take(SHOWN).map(|r| sentence(r, input)).collect()
}
/// The row that deviates most and by how much.
fn most(rows: &[SourceRow], input: &Input<'_>) -> Option<(f64, String)> {
    let all = rows.iter().enumerate().filter_map(|(i, r)| Some((i, deviation(r)?)));
    let (i, by) = all.reduce(|a, b| if b.1 > a.1 { b } else { a })?;
    rows.get(i).map(|r| (by, sentence(r, input)))
}
/// How a table would be read that nobody described, without reading its results.
pub fn plan(bytes: &[u8], sheet: Option<&str>, earlier: &[Reading]) -> Result<Plan> {
    let cells = if bytes.starts_with(b"PK\x03\x04") { Some(workbook(bytes, sheet, &mut vec![])?) } else { None };
    let (rows, name) = cells.map_or((None, None), |(rows, name)| (Some(rows), Some(name)));
    shown(bytes, rows, name.as_deref(), earlier).map(|(_, reading, said)| Plan { reading, said })
}
/// The mark of a table, if one of its first rows has the headings of `reading`.
pub fn fits(bytes: &[u8], sheet: Option<&str>, reading: &Reading) -> Option<String> {
    let (rows, name) = if bytes.starts_with(b"PK\x03\x04") {
        let (rows, name) = workbook(bytes, sheet, &mut vec![]).ok()?;
        (rows, Some(name))
    } else {
        (delimited(bytes, &dialect_of(reading).ok()?, None).ok()?, None)
    };
    let fits = rows.iter().take(FIRST_ROWS).any(|row| headings_mark(row) == reading.headings);
    fits.then(|| file_mark(bytes, name.as_deref()))
}
/// Reads a table by `map`, or without one as [`How::Show`] does. Then the batch says how it was read.
pub fn import(
    bytes: &[u8],
    map: Option<&ColumnMap>,
    sheet: Option<&str>,
    skip: bool,
    input: &Input<'_>,
) -> Result<Batch> {
    read(bytes, map.map_or(How::Show(&[]), How::Map), sheet, skip, input)
}
pub fn read(bytes: &[u8], how: How<'_>, sheet: Option<&str>, skip: bool, input: &Input<'_>) -> Result<Batch> {
    let map = if let How::Map(map) = how { Some(map) } else { None };
    if map.is_some_and(|map| map.layout() != Layout::Long) {
        return Err("colmap_layout_unsupported".into());
    }
    if bytes.len() > MAX_INPUT {
        return Err("limit_exceeded".into());
    }
    let mut warnings = vec![];
    let workbook_input = bytes.starts_with(b"PK\x03\x04");
    let (cells, sheet) = if workbook_input {
        let (rows, name) = workbook(bytes, sheet, &mut warnings)?;
        (Some(rows), Some(name))
    } else {
        (None, None)
    };
    let sheet = sheet.as_deref();
    if let How::Reading(reading) | How::Planned(Plan { reading, .. }) = how {
        if reading.file.as_ref().is_some_and(|file| *file != file_mark(bytes, sheet)) {
            return Err("reading_of_another_file".into());
        }
    }
    let mut proposal = None;
    // What a person says now goes before what was said of an earlier table with these headings.
    let with_word = |reading: Reading| match input.limit_unit {
        Some(word) => reading.with_limits(word),
        None => reading,
    };
    let mut said = Vec::new();
    let (rows, reading) = match how {
        How::Map(map) => {
            let rows = cells.map_or_else(|| delimited(bytes, map.dialect(), Some(map.origin())), Ok)?;
            (rows, None)
        }
        How::Reading(reading) => {
            let rows = cells.map_or_else(|| delimited(bytes, &dialect_of(reading)?, None), Ok)?;
            (rows, Some(reading))
        }
        How::Planned(plan) => {
            let rows = cells.map_or_else(|| delimited(bytes, &dialect_of(&plan.reading)?, None), Ok)?;
            said.clone_from(&plan.said);
            (rows, Some(&*proposal.insert(with_word(plan.reading.clone()))))
        }
        How::Show(earlier) => {
            let (rows, reading, notes) = shown(bytes, cells, sheet, earlier)?;
            said = notes;
            (rows, Some(&*proposal.insert(with_word(reading))))
        }
    };
    // What is shown is read by its reading alone, so that the same comes out when it is stored.
    let found = reading.map(|reading| reading.found(&rows)).transpose()?;
    let map = map.or(found.as_ref().map(|f| &f.map)).ok_or("colmap_required")?;
    let before = found.as_ref().map_or(0, |f| f.before);
    let mut beside = Mentions::default();
    for row in rows.iter().take(before) {
        row.cells.values().for_each(|cell| beside.add(cell, || format!("line {}", row.line)));
    }
    let unit_above = found.is_some() && headings::unit_above(rows.get(..before).unwrap_or_default()).is_some();
    if let (Some(reading), Some(found)) = (reading, &found) {
        if let Some(why) =
            units::above(rows.get(..before).unwrap_or_default(), found.unit.as_deref(), reading.file.is_some())
        {
            return Err(Error { code: "headings_unclear", at: String::new(), column: why });
        }
    }
    // A table without a map may have empty rows, as spreadsheets write them.
    let empty = |row: &Row| row.cells.values().all(|cell| cell.trim().is_empty());
    let guessed = found.is_some();
    let mut rows = rows.into_iter().skip(before).filter(|row| !guessed || !empty(row));
    let feature = found.as_ref().and_then(|f| f.feature);
    let unit_of_headings = found.as_ref().and_then(|f| f.unit.clone());
    let unit_of_headings = unit_of_headings.map(|u| headings::unit_as_read(&u).unwrap_or(u));
    let mut headers = vec![];
    let mut heading_row =
        Row { line: 0, width: 0, cells: BTreeMap::new(), kinds: BTreeMap::new(), more: BTreeMap::new() };
    if map.dialect().header() {
        let row = rows.next().ok_or("malformed")?;
        heading_row = Row {
            line: row.line,
            width: row.width,
            cells: row.cells.clone(),
            kinds: BTreeMap::new(),
            more: BTreeMap::new(),
        };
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
    let mut rows: Vec<Row> = rows.collect();
    let mut calculated = super::deviations::Calculated::default();
    let limits_are = map.limits_are().or(reading.and_then(|r| r.limits_are));
    let limits_are_said = limits_are.is_some() || map.has_field(Field::LimitsAre);
    let read = |i: usize| feature == Some(i) || slots.iter().any(|(_, pos)| *pos == i);
    let header = |i: usize| hdr.get(i).copied().filter(|h| !h.trim().is_empty());
    let shown = |i: usize| header(i).map_or_else(|| format!("column {}", i + 1), |h| h.chars().take(100).collect());
    let of_numbers = slots.iter().filter(|(c, _)| c.field.field_type() == FieldType::Decimal);
    // Without a measured value a deviation is what is judged.
    let measured = slots.iter().any(|(c, _)| c.field == Field::Actual);
    let judged = |field| if field == Field::Deviation && !measured { Field::Actual } else { field };
    let of_numbers = of_numbers.map(|(c, i)| (judged(c.field), header(*i).unwrap_or_default(), shown(*i)));
    // Lines without a value: remarks, units below the headings, other headings.
    let column = |f: Field| slots.iter().find(|(c, _)| c.field == f).map(|(_, i)| *i);
    let value_column = column(Field::Actual).or(column(Field::Deviation));
    let (value_at, unit_at) = (value_column.unwrap_or(0), column(Field::Unit));
    let is_value = |cell: &str| {
        cell.trim().trim_start_matches(['+', '-', '\'', '.', ',']).starts_with(|c: char| c.is_ascii_digit())
    };
    let numbers: Vec<usize> =
        slots.iter().filter(|(c, _)| c.field.field_type() == FieldType::Decimal).map(|(_, i)| *i).collect();
    for row in rows.iter().filter(|row| !row.cells.get(&value_at).is_some_and(|cell| is_value(cell))) {
        // The unit of a row whose value cannot be read is that of this row. A line without any number is a remark.
        let is_row = numbers.iter().any(|i| row.cells.get(i).is_some_and(|cell| is_value(cell)));
        for (_, cell) in row.cells.iter().filter(|(i, _)| !is_row || Some(**i) != unit_at) {
            beside.add(cell, || format!("line {}", row.line));
        }
    }
    // `Name (limits um)`.
    for (_, i) in slots.iter().filter(|(c, i)| c.field.field_type() != FieldType::Decimal && Some(*i) != unit_at) {
        beside.add(header(*i).unwrap_or_default(), || format!("the heading {:?}", shown(*i)));
    }
    // A column of units that is not read can be that of the limits.
    let mut unread_cells: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for (i, cell) in rows.iter().flat_map(|row| &row.cells).filter(|(i, cell)| !read(**i) && !cell.trim().is_empty()) {
        unread_cells.entry(*i).or_default().push(cell);
    }
    unread_cells.retain(|i, cells| {
        states_units(header(*i), cells.iter().copied())
            || cells.iter().all(|cell| is_unit_cell(cell) || units::says_none(cell))
            || header(*i).is_some_and(|h| states_units(Some(h), ["mm"].into_iter()))
                && cells.iter().any(|c| is_unit_cell(c))
    });
    let unit_columns: Vec<(usize, String)> =
        unread_cells.keys().map(|i| (*i, format!("the column {:?}", shown(*i)))).collect();
    // Units in the cells of the numbers, or shown by their format.
    let of_cells = rows.iter().any(|row| {
        slots.iter().filter(|(c, _)| c.field.field_type() == FieldType::Decimal).any(|(_, i)| {
            row.cells.get(i).is_some_and(|cell| headings::measure(cell).1.is_some())
                || row.more.get(i).is_some_and(|shown| shown.split_whitespace().any(units::is_size))
        })
    });
    // What was said of an earlier table counts for one with the same headings.
    let of_map = (!guessed && map.dialect().header()).then(|| headings_mark(&heading_row));
    let earlier = of_map.as_ref().and_then(|mark| {
        let digest = map.identity().digest;
        input.earlier_limits.iter().find(|e| e.map == digest.as_str() && e.headings == *mark)
    });
    let of_reading = reading.and_then(|r| Some((r.limits.as_deref()?, true)));
    let word = input.limit_unit.map(|word| (word, false)).or(of_reading);
    let word = word.or(earlier.map(|e| (e.word.as_str(), true)));
    let remembered = word.is_some_and(|(_, remembered)| remembered);
    let units_named = Headings::new(of_numbers, word.map(|(word, _)| word), beside, remembered);
    if let Some(column) = units_named.wrong_word() {
        return Err(Error { code: "limit_unit_invalid", at: String::new(), column });
    }
    let given = input.unit.filter(|_| !guessed).and_then(|given| units_named.against_given(given));
    if let Some(column) = units_named.contradiction().or(given) {
        return Err(Error { code: "units_contradict", at: heading_row.line.to_string(), column });
    }
    // Which column is what the map says, and the heading of the values their unit, as it does without a map.
    let of_values = units_named.of_values();
    // A unit above the table, or that of a reading alone, is that of every number.
    let unit_of_all = unit_above || of_values.is_none();
    let unit_of_headings = unit_of_headings.or_else(|| of_values.filter(|_| !guessed));
    if guessed {
        let column = |f: Field| slots.iter().find(|(c, _)| c.field == f).map(|(_, i)| *i);
        let names = [column(Field::CharacteristicId), column(Field::CharacteristicName)];
        let actual = value_column.unwrap_or(0);
        let (mut summaries, mut other_order, mut other_unit) = (Vec::new(), None, None);
        rows.retain(|row| {
            let cell = |i: usize| row.cells.get(&i).map_or("", |c| c.trim());
            let is_number = cell(actual).contains(|c: char| c.is_ascii_digit());
            if let Some(same) = (!is_number).then(|| headings::again(row, &heading_row)).flatten() {
                other_order = other_order.or((!same).then_some(row.line));
                return false;
            }
            // `Units: inch` between the results: the ones below it would be read wrongly.
            let known = unit_of_headings.as_deref();
            let other = |u: &String| !known.is_some_and(|known| headings::same_unit(known, u));
            let said = if is_number { None } else { headings::unit_in(row) };
            if let Some(unit) = said.filter(other) {
                other_unit = other_unit.take().or(Some((row.line, unit)));
                return false;
            }
            // `Inspector: Ada` alone in its row.
            let mut filled = row.cells.values().filter(|c| !c.trim().is_empty());
            if let (Some(remark), None) = (filled.next().filter(|c| c.contains([':', '=', '(', '['])), filled.next()) {
                // `Note: next block in inch`. With a column of units each row says its own.
                let named = if column(Field::Unit).is_none() { headings::lengths_in(remark) } else { Vec::new() };
                if let Some(unit) = named.into_iter().find(other) {
                    other_unit = other_unit.take().or(Some((row.line, unit)));
                }
                summaries.push(format!("{} ({})", row.line, remark.trim().chars().take(30).collect::<String>()));
                return false;
            }
            let summary = limits::sums_up(row, &column);
            if summary {
                summaries.push(format!("{} ({})", row.line, cell(names.iter().flatten().copied().next().unwrap_or(0))));
            }
            !summary
        });
        if let Some((line, unit)) = other_unit {
            let known = unit_of_headings.as_deref();
            let column = format!("the table names the unit {unit} here, and {} above it.\nPut the unit above the headings. If rows with another unit follow, make two tables of it", known.map_or_else(|| "no other one".to_owned(), |u| format!("the unit {u}")));
            return Err(Error { code: "headings_unclear", at: line.to_string(), column });
        }
        if let Some(line) = other_order {
            let column = "the headings stand here once more, in another order.\nMake two tables of it".to_owned();
            return Err(Error { code: "headings_unclear", at: line.to_string(), column });
        }
        if let Some(first) = summaries.first() {
            let text = format!("{} that sum up others or are remarks, the first in line {first}", summaries.len());
            warnings.push(("lines_not_read", text));
        }
    }
    // Also a reading that a person wrote, or one for every table with these headings, stores no deviations as limits.
    let place_of = |field| slots.iter().find(|(c, _)| c.field == field).map(|(_, i)| *i);
    let unclear = |lines: &[usize]| {
        lines.first().map(|first| {
            let text = format!(
                "the numbers under the limits can be allowed deviations from the nominal, too, in {} of the lines, the first \
                 is line {first}. They are read as limits. Check them",
                lines.len()
            );
            ("limits_unclear", text)
        })
    };
    let judged = if limits_are_said { Judged::Limits(vec![]) } else { limits::judge(rows.iter(), &place_of) };
    let why = match judged {
        Judged::Limits(lines) => {
            warnings.extend(unclear(&lines));
            None
        }
        Judged::Deviations(line) => Some(format!("the numbers under the limits in line {line} are allowed deviations")),
        Judged::Unclear(line) => Some(format!(
            "the numbers under the limits in line {line} can be allowed deviations, and no row shows that they are limits"
        )),
        Judged::Both(deviation, limit) => Some(limits::both(deviation, limit)),
    };
    if let Some(why) = why {
        if guessed {
            return Err(Error { code: "limits_are_deviations", at: String::new(), column: why });
        }
        let why = why.split('\n').next().unwrap_or_default().trim_end_matches('.');
        warnings.push(("limits_unclear", format!("{why}. The map says that they are limits, and so they are read")));
    }
    // Text with a comma among numbers of the same column is 1.234 or 1234, and nothing says which.
    let numeric: Vec<usize> = slots
        .iter()
        .filter(|(c, _)| c.field.field_type() == FieldType::Decimal)
        .map(|(_, i)| *i)
        .filter(|i| rows.iter().any(|row| row.kinds.get(i) == Some(&Kind::Number)))
        .collect();
    let commas = !workbook_input && map.dialect().delimiter() == map::Delimiter::Comma;
    let last_heading = hdr.iter().rposition(|h| !h.trim().is_empty());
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
    // Whether the rows are in several units, one of which can be none.
    let mut row_units = BTreeSet::new();
    for row in &rows {
        let cell = unit_slot.and_then(|i| row.cells.get(&i)).map_or("", |cell| cell.trim());
        if row_units.len() < 2 && !row.cells.is_empty() {
            row_units.insert(canonical(cell).0);
        }
    }
    let several = row_units.len() > 1 || of_cells;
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
    let mut left_out = vec![];
    let mut by_column = false;
    let mut asked = Asked::default();
    let mut units_seen: BTreeSet<String> = units_named.named().collect();
    let mut values = vec![];
    let mut normalized = 0;
    let mut software = None;
    let mut dates = 0_usize;
    let mut angles: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut more_angles = BTreeSet::new();
    // Units that stand in the file in another way, and cells whose format shows something beside the number.
    let mut spelled: BTreeMap<String, String> = BTreeMap::new();
    let mut formats: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut kept_units: BTreeSet<String> = BTreeSet::new();
    let mut unknown_status: BTreeMap<String, usize> = BTreeMap::new();
    for row in rows {
        let mut changed = 0;
        let mut fields = BTreeMap::new();
        let place = |i: usize| match sheet {
            Some(s) => format!("{s}!{}", xlsx::a1((row.line as u32, i as u32 + 1))),
            None => row.line.to_string(),
        };
        let says = |i: usize| {
            let cell: String = row.cells.get(&i).map_or("", |c| c.trim()).chars().take(60).collect();
            let cell = if cell.is_empty() { "nothing".to_owned() } else { format!("\"{cell}\"") };
            format!("{cell} stands under \"{}\"", shown(i))
        };
        let mut parse = || -> Result<_> {
            if row.cells.is_empty() {
                return Err(Error::malformed(row.line, "empty_line"));
            }
            let wide = row.cells.iter().rfind(|(_, c)| !c.trim().is_empty()).map(|(i, _)| *i);
            // Between commas an empty cell too can come from a number that was split at its comma.
            let split = commas && map.dialect().header() && row.width > heading_row.width;
            let wide = wide.filter(|i| last_heading.is_some_and(|last| *i > last));
            if let Some(i) = wide.or(split.then(|| row.width.saturating_sub(1))) {
                return Err(Error { code: "malformed", at: place(i), column: "more_cells_than_headings".into() });
            }
            // `5.01 mm` in a cell of numbers, as reports have it.
            let mut in_cells: Option<(Field, String)> = None;
            let mut own = BTreeMap::new();
            let mut shown_beside: Vec<(Field, String, String, String)> = Vec::new();
            let mut no_unit = false;
            for &(c, i) in &slots {
                let fail = || Error::malformed(place(i), format!("{}\n{}", c.field, says(i)));
                let Some(raw) = row.cells.get(&i).filter(|s| !s.trim().is_empty()) else {
                    // A unit that the caller gives is for exactly these rows.
                    if c.required && !(c.field == Field::Unit && input.unit.is_some()) {
                        return Err(fail());
                    }
                    continue;
                };
                let mut raw = if guessed { raw.trim().to_owned() } else { raw.clone() };
                if guessed && c.field.field_type() == FieldType::Decimal {
                    if c.field != Field::Actual && headings::says_none(&raw) {
                        continue;
                    }
                    let (number, unit) = headings::measure(&raw);
                    if let Some(unit) = unit {
                        own.insert(c.field, headings::unit_as_read(unit).unwrap_or_else(|| unit.to_owned()));
                        let first = in_cells.get_or_insert((c.field, unit.to_owned()));
                        if !headings::same_unit(&first.1, unit) {
                            return Err(fail());
                        }
                        if c.field == Field::Actual {
                            first.0 = c.field;
                        }
                    }
                    raw = number.to_owned();
                }
                if guessed && c.field == Field::Unit {
                    match headings::unit_word(&raw) {
                        headings::UnitWord::None => {
                            no_unit = true;
                            continue;
                        }
                        headings::UnitWord::Known(known) => {
                            if known != raw {
                                spelled.entry(raw.chars().take(20).collect()).or_insert_with(|| known.clone());
                            }
                            raw = known;
                        }
                        headings::UnitWord::Kept(kept) => {
                            kept_units.insert(kept.chars().take(20).collect());
                            raw = kept;
                        }
                        headings::UnitWord::Misspelled => {
                            return Err(Error { code: "unit_unknown", at: place(i), column: says(i) });
                        }
                    }
                }
                // The export of this program puts an apostrophe before a text that could be a formula.
                if guessed && !workbook_input && c.field.field_type() != FieldType::Decimal {
                    raw = out::unneutralise(&raw).to_owned();
                }
                let raw = &raw;
                if let (Some(shown), FieldType::Decimal) = (row.more.get(&i), c.field.field_type()) {
                    shown_beside.push((c.field, place(i), raw.clone(), shown.chars().take(30).collect::<String>()));
                }
                if guessed && workbook_input && c.field == Field::TimestampText && raw.parse::<f64>().is_ok() {
                    dates += 1;
                    continue;
                }
                let kind = row.kinds.get(&i);
                // A typed 10.1 becomes a day in a column of names too.
                if c.field != Field::TimestampText && kind == Some(&Kind::Date) {
                    return Err(Error { code: "date_in_a_column_of_numbers", at: place(i), column: says(i) });
                }
                if kind == Some(&Kind::Other) {
                    return Err(fail());
                }
                let comma = map.dialect().decimal_mark() == map::DecimalMark::Comma;
                if kind == Some(&Kind::Text)
                    && comma
                    && headings::thousands(raw, '.')
                    && c.field.field_type() == FieldType::Decimal
                {
                    return Err(Error { code: "comma_beside_numbers", at: place(i), column: says(i) });
                }
                if kind == Some(&Kind::Text) && headings::thousands(raw, ',') && numeric.contains(&i) {
                    return Err(Error { code: "comma_beside_numbers", at: place(i), column: says(i) });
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
            // The axis of a feature, such as A or PA of a machine program, is an angle.
            let mut turned = false;
            let mut of_table = false;
            let in_column = fields.contains_key(&Field::Unit);
            if let Some(feature) = feature {
                // Below the first row of its block a feature is often left out, and the name would be another one.
                if matches!(row.kinds.get(&feature), Some(Kind::Date | Kind::Other)) {
                    return Err(Error {
                        code: "date_in_a_column_of_numbers",
                        at: place(feature),
                        column: says(feature),
                    });
                }
                let feature = row.cells.get(&feature).filter(|c| !c.trim().is_empty());
                let feature = feature.ok_or_else(|| Error::malformed(row.line, "feature"))?;
                let second = fields.get(&Field::CharacteristicName).map(String::as_str).unwrap_or_default();
                turned = matches!(second.trim().to_lowercase().as_str(), "a" | "b" | "c" | "pa" | "an" | "ang");
                let whole = format!("{} {second}", feature.trim()).trim().to_owned();
                fields.insert(Field::CharacteristicName, whole);
            }
            let given = input
                .unit
                .filter(|given| no_unit && !unit_of_headings.as_ref().is_some_and(|u| headings::same_unit(u, given)));
            if let (Some(heading), Some(given)) = (&unit_of_headings, given) {
                let column =
                    format!("the row says that it has no unit, the headings name {heading}, and {given} was given");
                return Err(Error { code: "unit_in_cell", at: row.line.to_string(), column });
            }
            if let Some(unit) = &unit_of_headings {
                // An angle in a table in mm is not in mm.
                let named = [Field::CharacteristicId, Field::CharacteristicName].map(|f| fields.get(&f));
                let angle = turned || named.into_iter().flatten().any(|name| headings::is_angle(name));
                if !(angle && canonical(unit).1) && !no_unit {
                    of_table = !fields.contains_key(&Field::Unit);
                    fields.entry(Field::Unit).or_insert_with(|| unit.clone());
                }
            }
            if let Some((field, unit)) = in_cells {
                let unit = headings::unit_as_read(&unit).unwrap_or(unit);
                match fields.get(&Field::Unit) {
                    Some(known) if headings::same_unit(known, &unit) => {}
                    None if field == Field::Actual => drop(fields.insert(Field::Unit, unit)),
                    known => {
                        let known = known.map_or_else(|| "none".to_owned(), |u| format!("the unit {u}"));
                        let column = format!("a number of this row has the unit {unit} beside it, and the row {known}");
                        return Err(Error { code: "unit_in_cell", at: row.line.to_string(), column });
                    }
                }
            }
            // What the sheet shows beside the number has to go with the unit of the row.
            let angle = turned
                || [Field::CharacteristicId, Field::CharacteristicName]
                    .iter()
                    .filter_map(|f| fields.get(f))
                    .any(|name| headings::is_angle(name));
            let given = input.unit.filter(|_| !angle);
            let row_unit = fields.get(&Field::Unit).map(String::as_str).or(given).map(|u| canonical(u).0);
            for (field, at, number, shown) in shown_beside {
                let words = shown.split_whitespace().chain([shown.trim()]);
                // It is held against the units of the other numbers, and not kept.
                let known: Vec<String> = words.filter_map(headings::unit_as_read).collect();
                // 0.05 is shown as 5 %.
                let unit = if shown == xlsx::PERCENT { Some("100 %".to_owned()) } else { known.first().cloned() };
                if let Some(unit) = unit {
                    own.entry(field).or_insert(unit);
                }
                let beside = known.into_iter().find(|u| canonical(u).1 || u == "deg" || u == "%");
                let percent = shown == xlsx::PERCENT;
                let unit = row_unit.clone();
                let same = beside.as_ref().zip(unit.as_ref()).is_some_and(|(b, u)| canonical(b).0 == *u);
                let scaled = percent && unit.as_deref() == Some("%");
                let another = unit.is_some() && beside.as_ref().is_some_and(|b| canonical(b).1 || b == "deg");
                if scaled || another && !same {
                    let unit = unit.unwrap_or_default();
                    let column = format!("the sheet shows {number} with {shown}, and the unit of the row is {unit}");
                    return Err(Error { code: "unit_in_format", at, column });
                }
                if same {
                    continue;
                }
                formats.entry(shown).or_insert_with(|| (0, format!("{number} in {at}"))).0 += 1;
            }
            // The units of the headings are those of the numbers in the file, before anything is added.
            let in_file: Vec<Field> = fields.keys().copied().collect();
            let (deviations, limits_are) = calculated.apply(&mut fields, measured, row.line, limits_are)?;
            if deviations.value.is_some() {
                if let Some(unit) = own.remove(&Field::Deviation) {
                    own.insert(Field::Actual, unit);
                }
            }
            let limit = |f| fields.get(&f).and_then(|v: &String| v.trim().parse::<f64>().ok());
            if let (Some(low), Some(high)) = (limit(Field::LowerLimit), limit(Field::UpperLimit)) {
                if low > high {
                    let column = format!("the lower limit {low} is above the upper limit {high}");
                    return Err(Error { code: "limits_reversed", at: row.line.to_string(), column });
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
            let source_line = u32::try_from(row.line).ok();
            let result =
                SourceRow { source_line, angle: turned, deviations, limits_are, ..source_row(&fields, char_id) };
            let result = result.into_form();
            // An angle by its name gets no length of the table, and its numbers stand in the same columns all the same.
            let stated = result.unit.as_deref().or(own.get(&Field::Actual).map(String::as_str));
            let of_table_too = unit_of_headings.as_deref().filter(|_| !no_unit);
            let unit = stated.or(of_table_too).or(input.unit.filter(|_| !no_unit));
            let row_mentions: Vec<Mention> = unit_columns
                .iter()
                .filter_map(|(i, place)| Some((row.cells.get(i).filter(|cell| is_unit_cell(cell))?, place)))
                .map(|(cell, place)| Mention::new(cell, place))
                .collect();
            let row_says = RowSays {
                value: match unit {
                    Some(unit) if units::says_none(unit) => Value::None,
                    Some(unit) => Value::Unit(unit),
                    None if no_unit => Value::None,
                    None => Value::Silent,
                },
                of_all: in_column || unit_of_all && unit.is_some() && stated.is_none_or(|_| of_table),
                given: unit.zip(input.unit).is_some_and(|(unit, given)| units::same(unit, given)),
                own: &own,
                several,
                beside: &row_mentions,
            };
            let stated = [unit].into_iter().flatten().filter(|unit| !units::says_none(unit));
            for unit in stated.chain(own.values().map(String::as_str)) {
                let (name, is_length) = canonical(unit);
                let name = if is_length { name } else { unit.chars().take(30).collect() };
                if units_seen.len() < 2 {
                    units_seen.insert(name);
                }
            }
            match units_named.judge(&row_says, |f| in_file.contains(&f)) {
                Judging::Well => {}
                Judging::Not(column) => {
                    return Err(Error { code: ANOTHER, at: row.line.to_string(), column });
                }
                // The row is asked about with all others, or left out if it is only its own unit.
                Judging::Ask(ask) => {
                    let mut own = Asked::default();
                    let all = if skip && ask.is_of_row() { &mut own } else { &mut asked };
                    all.add(&ask, row.line, unit);
                    let column = "unit\nthe row names no unit, and its limits or other rows do".to_owned();
                    return Err(Error { code: VALUES, at: row.line.to_string(), column });
                }
            }
            by_column |= in_column;
            Ok((result, of_table))
        };
        match parse() {
            Ok((r, of_table)) => {
                let unit = if of_table { r.unit.as_deref() } else { input.unit_for(&r).filter(|_| r.unit.is_none()) };
                let unit = unit.filter(|unit| canonical(unit).1);
                let name = r.measurand.as_ref().or(r.characteristic.as_ref());
                if let (Some(unit), Some(name)) = (unit, name.filter(|name| headings::may_be_angle(name))) {
                    let known = angles.contains_key(name);
                    if known || angles.len() < MAX_ANGLES {
                        angles.entry(name.clone()).or_insert_with(|| (row.line, unit.to_owned()));
                    } else {
                        more_angles.insert(name.clone());
                    }
                }
                if let (SourceStatus::Unrecognized, Some(word)) = (r.status, &r.status_text) {
                    *unknown_status.entry(word.chars().take(30).collect()).or_default() += 1;
                }
                normalized += changed;
                values.push(r)
            }
            // It is the same for every row, and one word of the caller answers it.
            // Other headings below a map: the rows behind them would be read by the first ones.
            Err(_) if headings::again(&row, &heading_row) == Some(false) => {
                let column =
                    "the headings stand here once more, in another order or with other units.\nMake two tables of it";
                return Err(Error { code: "headings_unclear", at: row.line.to_string(), column: column.to_owned() });
            }
            Err(e) if e.code == VALUES && !skip => {}
            Err(mut e) if skip => {
                if e.at.is_empty() {
                    e.at = row.line.to_string();
                }
                let said = |field| {
                    let (_, i) = slots.iter().find(|(c, _)| c.field == field)?;
                    row.cells.get(i).filter(|s| !s.trim().is_empty()).map(|s| SourceText::new(s))
                };
                // An empty line or a remark is no reading: it has no value and names no characteristic.
                let name = characteristic_of(&row, &said, feature, input);
                if name.is_some() || said(Field::Actual).is_some() {
                    left_out.push((values.len(), name));
                }
                skipped.push(SkippedRow {
                    at: e.at.clone(),
                    // A field, and not the sentence about it.
                    column: match e.code {
                        "unit_not_of_heading" => "unit".to_owned(),
                        _ => e.column.lines().next().unwrap_or_default().to_owned(),
                    },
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
    if let Some((code, column)) = asked.refusal(&units_seen, !matches!(unit_place, UnitPlace::Unread(_))) {
        return Err(Error { code, at: heading_row.line.to_string(), column });
    }
    if dates > 0 {
        let text = format!("{dates}: a workbook keeps a date as a number, which is not read; write it as a text");
        warnings.push(("times_not_read", text));
    }
    if !spelled.is_empty() {
        let all: Vec<String> = spelled.iter().take(8).map(|(text, unit)| format!("{text} as {unit}")).collect();
        let more = if spelled.len() > 8 { ", ..." } else { "" };
        warnings.push(("units_read_as", format!("{}{more}", all.join(", "))));
    }
    for (shown, (n, first)) in formats.iter().take(8) {
        let text =
            format!("{n} numbers are shown with {shown:?} in the workbook, the first is {first}. The number is read");
        warnings.push(("cell_format", text));
    }
    if formats.len() > 8 {
        warnings
            .push(("cell_format", format!("and {} more formats that show more than the number", formats.len() - 8)));
    }
    if !kept_units.is_empty() {
        let all: Vec<&str> = kept_units.iter().take(8).map(String::as_str).collect();
        let more = if kept_units.len() > 8 { ", ..." } else { "" };
        let text =
            format!("{}{more}: not known as units. They are kept, and nothing is converted by them", all.join(", "));
        warnings.push(("units_not_known", text));
    }
    for (name, (line, unit)) in &angles {
        let name: String = name.chars().take(60).collect();
        let from = if unit_of_headings.is_some() { "the unit of the table" } else { "the unit that you gave" };
        let text = format!(
            "{name} in line {line} takes {unit}, {from}. If it is an angle, give the table a column with the units"
        );
        warnings.push(("angle_or_length", text));
    }
    if !more_angles.is_empty() {
        let text = format!("{} more names can be angles or lengths and take the same unit", more_angles.len());
        warnings.push(("angle_or_length", text));
    }
    if !unknown_status.is_empty() {
        let words: Vec<_> = unknown_status.iter().take(5).map(|(word, n)| format!("{word:?} ({n})")).collect();
        let more = if unknown_status.len() > 5 { ", ..." } else { "" };
        let text =
            format!("{}{more}: not known as passed or failed, so these results decide nothing", words.join(", "));
        warnings.push(("status_not_known", text));
    }
    warnings.extend(calculated.say());
    if let Some(i) = unit_slot.filter(|_| by_column && units_named.by_rows()) {
        let text = format!("limits and nominals are read in the unit of their row, from the column {:?}", shown(i));
        warnings.push((LIMITS_BY_ROW, text));
    }
    if let Some((word, true)) = word {
        let text =
            format!("limits and nominals are read in {word}, as it was said of an earlier table with these headings");
        warnings.push(("limits_as_before", text.replace("in row", "in the unit of their row")));
    }
    warnings.extend(units_named.others().map(|text| ("unit_of_heading_unclear", text)));
    let gone = crate::trans::model::place_left_out(&mut values, &left_out);
    let beside = BesideResults { skipped, gone, ..Default::default() };
    let mut batch = input.batch(bytes, "results_csv", software.as_deref(), &values, beside, &unit_place)?;
    warnings.splice(..0, said);
    if !guessed {
        batch.map = Some(map.identity().to_cvalue());
        batch.limits_said = of_map.zip(word.map(|(word, _)| word.to_owned()));
    }
    batch.shown = proposal.map(|reading| Shown {
        reading,
        rows: samples(&values, input),
        most: most(&values, input),
        units: units_of(&values, input),
    });
    batch.dropped = dropped;
    if batch.shown.is_none() {
        warnings.extend(units_line(&units_of(&values, input)).map(|line| ("units", line)));
    }
    batch.warnings.splice(..0, warnings);
    batch.normalized = normalized;
    Ok(batch)
}
