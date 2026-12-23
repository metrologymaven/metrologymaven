//! Shared checked result import and IO.REG command adapters.
pub mod command;
use crate::{
    csv::{map::Field, r#in::How, reading::Reading},
    trans::model::*,
};
use fid_canon::CValue;
use fid_io_reg::{
    env::{export, import},
    *,
};
use fid_project::{IdService, ReplaySource, Uuid};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub at: String,
    pub column: String,
}
impl From<&'static str> for Error {
    fn from(code: &'static str) -> Self {
        Self { code, at: String::new(), column: String::new() }
    }
}
impl Error {
    pub fn malformed(at: impl ToString, column: impl ToString) -> Self {
        Self { code: "malformed", at: at.to_string(), column: column.to_string() }
    }
}
/// What a person can do about a refusal that has only a code.
pub fn next_step(e: &Error) -> Option<&'static str> {
    let field = crate::csv::map::Field::parse(e.column.lines().next().unwrap_or_default());
    Some(match e.code {
        "malformed" if e.column == "duplicate_row_key" => {
            "another row has the same characteristic and part. Number different parts in a column Part, and name what \
             differs, such as X and Y, in a column Axis. Repeated readings of one part cannot be imported yet"
        }
        "malformed" if e.column == "utf8" => {
            "the file is not in UTF-8. In a spreadsheet save it as `CSV UTF-8`, or import the workbook itself"
        }
        "malformed" if e.column == "record" => {
            "a quotation mark stands inside a cell. Write it twice and the whole cell in quotation marks"
        }
        "malformed" if e.column == "empty_line" => "take the empty line out of the table",
        "malformed" if e.column == "source_software" => {
            "the table names two programs. Make one table for each, or say with --map which column to read"
        }
        "malformed" if e.column == "feature" => {
            "the row does not say its feature, and another column names a characteristic of it. Write the feature in every row"
        }
        "malformed" if e.column == "part_id" => {
            "the row does not say its part, and others do. Write it in every row, or leave such rows out with \
             --skip-bad-rows"
        }
        "malformed" if e.column == "more_cells_than_headings" => {
            "the row has a cell to the right of the last heading, so its cells can be in the wrong columns. If its \
             numbers have a decimal comma, export the table with semicolons between the columns; else give every column \
             a heading"
        }
        "date_in_a_column_of_numbers" => {
            "the spreadsheet keeps this cell as a date, which happens when 10.01 is typed. Format the column as text or \
             as numbers and type the value again"
        }
        "comma_beside_numbers" => {
            "the cell is a text and the others of the column are numbers, so 1,234 can be 1.234 or 1234. Type it as a number"
        }
        "unit_unknown" => {
            "this is nearly a unit of length or an angle. Correct it, or say with --map which column holds what: a map \
             takes units as they are"
        }
        "limits_are_deviations" => {
            "take lower= and upper= out of the reading, or write the limits themselves into the table"
        }
        "limit_unit_invalid" => "write it as in the table, for example --limit-unit mm, or --limit-unit row",
        "unit_in_cell" => "write one unit for the row, in the heading or in a column Unit",
        "unit_in_format" => "give the row the unit that the sheet shows, or the cell the format of a plain number",
        "limits_reversed" => "correct the row, or leave such rows out with --skip-bad-rows",
        "reading_of_another_file" => {
            "the file is not the one that this reading was shown for. Import it without --reading to see how it is read"
        }
        "reading_headings_missing" => {
            "none of the first rows has the headings of this reading. Import without --reading to see how the table is read"
        }
        "reading_invalid" => "import without --reading to see a right one, and change only its columns",
        "malformed" if field.is_some() => {
            "the cell is empty or not what this column holds. Correct it, or leave such rows out with --skip-bad-rows"
        }
        "characteristic_not_found" => {
            "is not a characteristic of this project. Import with --create-missing to add those of the file, or create \
             them first"
        }
        "missing_characteristic" => "the row does not say which characteristic it is of",
        "source_software_required" => {
            "the file does not name the program that the results come from. Say it with --source-software, for example \
             --source-software PC-DMIS"
        }
        "sheet_required" => "say which one to read with --sheet",
        "sheet_not_found" => "the workbook has no sheet of this name; it has to be written as in the workbook",
        "colmap_layout_unsupported" => {
            "the map is for a table with one column for each characteristic; only tables with \
             one row for each result can be read"
        }
        "limit_exceeded" if e.column.is_empty() => "the file is larger than 64 MB",
        _ => return None,
    })
}
pub type Result<T> = std::result::Result<T, Error>;
/// The limits of a table are in the unit of each row, because its column of units says so and nothing else does.
pub const LIMITS_BY_ROW: &str = "limits_in_row_unit";
/// What a person said of the limits of a table that a map read: the mark of its headings, a blank and the unit.
pub const LIMITS_SAID: &str = "limits_said";
pub use crate::csv::limit_unit::SAY;
/// The name under which the answer of an import that stored nothing has its reading.
pub const READING: &str = "reading";
pub const LINE: usize = 65536;
pub const MAX_INPUT: usize = 64 << 20;
/// Before this version of the reader a value in dm was compared with limits below `Upper limit [mm]`.
pub const UNITS_COMPARED_SINCE: u32 = 4;
pub type Warning = (&'static str, String);
/// Where a file states its units, as far as the import can see.
pub(crate) enum UnitPlace {
    /// In a place that the import reads.
    Read,
    /// In no place that is known.
    None,
    /// By its header in this column, which the map does not name.
    Unread(String),
}
#[derive(Debug)]
pub struct Batch {
    pub transcription: Transcription,
    pub warnings: Vec<Warning>,
    /// How many rows without a unit got that of the caller, if one was given.
    pub units_filled: Option<usize>,
    pub dropped: Vec<Error>,
    pub normalized: usize,
    pub map: Option<CValue>,
    /// What was said of the limits of a table that a map reads, behind the mark of its headings.
    pub limits_said: Option<(String, String)>,
    /// How the table was read, if nobody said how: then it is shown and not stored.
    pub shown: Option<Shown>,
}
/// A reading that nobody confirmed yet.
#[derive(Debug)]
pub struct Shown {
    pub reading: Reading,
    /// The first rows, as they would be stored.
    pub rows: Vec<String>,
    /// The one that deviates most and by how much. It can be among them.
    pub most: Option<(f64, String)>,
    /// Its units, each with the number of its rows and the first of them.
    pub units: BTreeMap<String, (usize, String)>,
}
/// How many results have which unit, if there are several.
pub fn units_line(units: &BTreeMap<String, (usize, String)>) -> Option<String> {
    let mut all: Vec<_> = units.iter().map(|(unit, (n, _))| (*n, unit.as_str())).collect();
    all.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let name = |unit: &str| if unit.is_empty() { "without a unit".to_owned() } else { unit.chars().take(20).collect() };
    let shown: Vec<String> = all.iter().take(15).map(|(n, unit)| format!("{} {n}", name(unit))).collect();
    let more = if all.len() > 15 { format!(" and {} more units", all.len() - 15) } else { String::new() };
    (all.len() > 1).then(|| format!("units: {}{more}", shown.join(", ")))
}
impl Shown {
    /// The rows to show: the first ones, `most` and the first one of each unit, none of them twice.
    pub fn with(
        mut rows: Vec<String>,
        most: Option<(f64, String)>,
        units: &BTreeMap<String, (usize, String)>,
    ) -> Vec<String> {
        let units = units.values().map(|(_, row)| row.clone()).take(if units.len() > 1 { 15 } else { 0 });
        for row in most.map(|(_, row)| row).into_iter().chain(units) {
            if !rows.contains(&row) {
                rows.push(row);
            }
        }
        rows
    }
}
impl Batch {
    /// The characteristic of each result, and its name if the file has one.
    pub fn characteristics(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        let name = |r: &'_ TranscribedResult| r.measurand().is_some_and(|m| !m.raw().trim().is_empty());
        self.transcription
            .results()
            .iter()
            .map(move |r| (r.characteristic().raw(), r.measurand().filter(|_| name(r)).map(SourceText::raw)))
    }
}
/// The host supplies an immutable characteristic index for the selected run and captures
/// the import timestamp once. The same observations are inputs to exact replay.
pub struct Input<'a> {
    pub project: Uuid,
    pub imported_at: &'a str,
    pub software: Option<&'a str>,
    pub version: Option<&'a str>,
    pub by_id: BTreeSet<String>,
    pub by_name: BTreeMap<String, String>,
    pub create_missing: bool,
    /// Name of the file, without its folder. The record of the import is called like it.
    pub file: Option<&'a str>,
    /// The unit that the caller gives for the rows that state none.
    pub unit: Option<&'a str>,
    /// The unit that the caller gives for the limits and the nominals of a table, or `row` if each row states it for
    /// its limits too.
    pub limit_unit: Option<&'a str>,
    /// What was said of the limits of earlier tables that a map read, the latest first.
    pub earlier_limits: &'a [EarlierLimits],
}
/// The unit of the limits of an earlier table that a map read, as a person gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierLimits {
    /// The digest of the map.
    pub map: String,
    /// The mark of the headings.
    pub headings: String,
    /// A unit, or `row`.
    pub word: String,
}

/// What people call a result: its characteristic as the file states it, then the part, then the number of the
/// reading in a series. The element keeps its ID beside it.
fn result_name(r: &crate::trans::model::TranscribedResult) -> String {
    let mut name = r.characteristic().raw().to_owned();
    if let Some(part) = r.part() {
        name.push_str(", part ");
        name.push_str(part.raw());
    }
    if let Some(n) = r.source_occurrence() {
        name.push_str(&format!(", {n}"));
    }
    name
}
/// Angles without a unit that are named one by one.
const MAX_ANGLES: usize = 20;
/// Which results got no unit because they are angles by their name, some in each line.
fn angles_named(named: &[String]) -> Vec<Warning> {
    let more = if named.len() > MAX_ANGLES { ", ..." } else { "" };
    let shown = named.get(..named.len().min(MAX_ANGLES)).unwrap_or_default();
    let last = shown.chunks(5).count();
    let line = |(i, some): (usize, &[String])| {
        let more = if i + 1 == last { more } else { "" };
        ("angle_without_unit", format!("{}{more}", some.join(", ")))
    };
    shown.chunks(5).enumerate().map(line).collect()
}
impl Input<'_> {
    /// The unit that a row without one gets from the caller. A length is none for an angle.
    pub(crate) fn unit_for(&self, row: &SourceRow) -> Option<&str> {
        self.unit.filter(|_| !Self::is_angle(row))
    }
    fn is_angle(row: &SourceRow) -> bool {
        let mut named = [&row.characteristic, &row.measurand].into_iter().flatten();
        row.angle || named.any(|name| crate::csv::headings::is_angle(name))
    }
    /// The rows with their units, how many got the caller's, and what to warn about
    /// (REQ-IO.RES.TRANS.MODEL-008 to 011). `place` says where the file could have stated a unit.
    fn units(&self, rows: &[SourceRow], place: &UnitPlace) -> Result<(Vec<SourceRow>, Option<usize>, Vec<Warning>)> {
        let mut rows = rows.to_vec();
        let total = rows.len();
        let (mut without, mut angles) = (0_usize, 0_usize);
        let mut named: Vec<String> = Vec::new();
        for row in &mut rows {
            row.unit = row.unit.take().filter(|u| !u.trim().is_empty());
            if row.unit.is_none() {
                without += 1;
                // A length for the rows without a unit is not one for an angle among them.
                let unit = self.unit_for(row);
                row.unit = unit.map(str::to_owned);
                row.unit_given = unit.is_some();
                if Self::is_angle(row) {
                    angles += 1;
                    let name = row.measurand.as_deref().or(row.characteristic.as_deref()).unwrap_or_default();
                    let name: String = name.trim().chars().take(40).collect();
                    if !named.contains(&name) && named.len() <= MAX_ANGLES {
                        named.push(name);
                    }
                }
            }
        }
        let refused = |code, column: String| Err(Error { code, at: String::new(), column });
        match (self.unit, place) {
            (Some(unit), UnitPlace::Unread(column)) if without > 0 => refused(
                "unit_column_unread",
                format!(
                    "the file has a column {column:?} that the map does not read; if it is the \
                     unit, add it to the map, because its values would be taken for {unit}; if it is something else, give \
                     it another header in the file"
                ),
            ),
            (Some(unit), _)
                if total > 0 && without == 0 && !rows.iter().any(|r| r.unit.as_deref().map(str::trim) == Some(unit)) =>
            {
                refused(
                    "unit_unused",
                    format!(
                        "every row states its unit and none is in {unit}; the unit given here is only for rows without \
                         one, and a value is never converted by it"
                    ),
                )
            }
            (Some(unit), _) => {
                let text = format!(
                    "{angles} of {total} results are angles by their name and have no unit: {unit} was not given to them, and \
                     their numbers are compared with their limits as they are written and go into no statistics. State the unit in the \
                     file"
                );
                let mut said = if angles > 0 { vec![("unit_not_stated", text)] } else { Vec::new() };
                said.extend(angles_named(&named));
                Ok((rows, Some(without.saturating_sub(angles)), said))
            }
            (None, _) if without == 0 => Ok((rows, None, Vec::new())),
            (None, _) => {
                let why = match place {
                    UnitPlace::Unread(column) => {
                        format!("the map does not read the column {column:?} of the file; add it to the map, and undo this import if it is stored")
                    }
                    UnitPlace::Read if angles == without => {
                        "they are angles by their names, and the file states only a unit of length for all rows. Give \
                         the table a column with the units, also if they are lengths".to_owned()
                    }
                    UnitPlace::Read | UnitPlace::None => {
                        "the file states none; if you know it, repeat the import with `unit`, and undo this one first if it is stored".to_owned()
                    }
                };
                let text = format!(
                    "{without} of {total} results have no unit: they are in no statistics, and limits are compared as \
                     written; {why}"
                );
                let mut said = vec![("unit_not_stated", text)];
                said.extend(angles_named(&named));
                Ok((rows, None, said))
            }
        }
    }
    pub(crate) fn link(&self, id: Option<&str>, name: Option<&str>) -> Result<String> {
        if let Some(id) = id.filter(|s| self.by_id.contains(*s)) {
            return Ok(id.to_owned());
        }
        if let Some(id) = name.and_then(|n| self.by_name.get(n)) {
            return Ok(id.clone());
        }
        if self.create_missing {
            return id.or(name).map(str::to_owned).ok_or_else(|| "missing_characteristic".into());
        }
        let named: Vec<_> = [id, name].into_iter().flatten().map(|n| n.chars().take(100).collect::<String>()).collect();
        Err(Error { code: "characteristic_not_found", at: String::new(), column: format!("{:?}", named.join(" / ")) })
    }
    /// The results of a file, with its lines and rows that are none.
    pub(crate) fn batch(
        &self,
        bytes: &[u8],
        format: &str,
        software: Option<&str>,
        rows: &[SourceRow],
        beside: BesideResults,
        place: &UnitPlace,
    ) -> Result<Batch> {
        let software = software.or(self.software).filter(|s| !s.trim().is_empty()).ok_or("source_software_required")?;
        let source = SourceInfo {
            software: software.into(),
            version: self.version.map(str::to_owned),
            file_sha256: Digest::from_bytes(fid_canon::digest_bytes(bytes).0),
            imported_at: self.imported_at.into(),
            format: format.into(),
        };
        let mut replay = ReplaySource::new(vec![]);
        let existing = Vec::new();
        let ids = IdService::new(self.project, &mut replay, &existing);
        let (mut rows, units_filled, mut warnings) = self.units(rows, place)?;
        let table = format == "results_csv";
        // DFQ and DMIS define what stands there as limits.
        for row in rows.iter_mut().filter(|_| !table) {
            row.limits_are = row.limits_are.or(Some(compare::LimitsAre::Format));
        }
        let transcription = transcribe_with_fields(&rows, &source, &ids, beside).map_err(|e| e.code())?;
        if let Some(drop) = transcription.dropped().first() {
            let line = rows.get(drop.row).and_then(|row| row.source_line).map_or(drop.row + 1, |line| line as usize);
            return Err(Error::malformed(line, drop.reason.as_str()));
        }
        warnings.extend(compare::warnings(&rows, table));
        Ok(Batch {
            transcription,
            normalized: 0,
            dropped: vec![],
            warnings,
            units_filled,
            map: None,
            limits_said: None,
            shown: None,
        })
    }
}
pub(crate) fn source_row(fields: &BTreeMap<Field, String>, characteristic: String) -> SourceRow {
    use Field::*;
    let get = |k| fields.get(&k).cloned();
    let status_text = get(Status);
    // The words that tables use. Any other is kept as it is and decides nothing.
    let word: Option<String> = status_text.as_deref().map(|s| {
        s.to_lowercase().chars().filter(|c| !c.is_whitespace() && !matches!(c, '.' | '-')).collect::<String>()
    });
    let status = match word.as_deref() {
        Some(
            "conforms" | "pass" | "passed" | "ok" | "io" | "good" | "accept" | "accepted" | "intol" | "intolerance",
        ) => SourceStatus::Pass,
        Some(
            "nonconforms" | "fail" | "failed" | "nok" | "nio" | "nichtio" | "notok" | "ng" | "bad" | "reject"
            | "rejected" | "outtol" | "outol" | "outoftol" | "outoftolerance",
        ) => SourceStatus::Fail,
        Some("indeterminate" | "not_decidable") => SourceStatus::Undecided,
        None => SourceStatus::Absent,
        _ => SourceStatus::Unrecognized,
    };
    SourceRow {
        characteristic: Some(characteristic),
        part: get(PartId),
        measurand: get(CharacteristicName),
        value: get(Actual),
        unit: get(Unit),
        status,
        status_text,
        lower_limit: get(LowerLimit),
        upper_limit: get(UpperLimit),
        nominal: get(Nominal),
        measured_at: get(TimestampText),
        decision_rule: get(DecisionRule),
        ..Default::default()
    }
}
pub enum Table<'a> {
    Csv { how: How<'a>, sheet: Option<&'a str>, skip: bool },
    Aqdef,
    Dmis { said: crate::dmis::Said },
}
pub struct Reader<'a> {
    format: FormatId,
    info: ReaderInfo,
    input: Input<'a>,
    table: Table<'a>,
}
fn malformed(reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(0), reason }
}
pub fn import_command<'a>(input: Input<'a>, table: Table<'a>) -> Result<import::ImportCommand<Reader<'a>>> {
    let format = match &table {
        Table::Csv { .. } => "results-csv",
        Table::Aqdef => "results-aqdef",
        Table::Dmis { .. } => "results-dmis",
    };
    let info = ReaderInfo {
        id: ReaderId::new(format).map_err(|_| "invalid_reader")?,
        // 2 keeps the nominal and the time of measurement, 3 says what became of rows without a unit, and
        // [`UNITS_COMPARED_SINCE`] holds the unit of a row against the headings of its numbers.
        version: VersionToken::new("4").map_err(|_| "invalid_reader")?,
    };
    import::ImportCommand::new(
        Reader { format: FormatId::new(format).map_err(|_| "invalid_reader")?, info, input, table },
        &[],
    )
    .map_err(|e| e.code().into())
}
impl import::Reader for Reader<'_> {
    fn units_per_value(&self) -> bool {
        true
    }
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn info(&self) -> &ReaderInfo {
        &self.info
    }
    fn options(&self, given: &CValue) -> std::result::Result<CValue, &'static str> {
        let CValue::Obj(mut o) = given.clone() else { return Err("bad_options") };
        o.insert("imported_at".into(), CValue::Str(self.input.imported_at.into()));
        o.insert("create_missing".into(), CValue::Bool(self.input.create_missing));
        if let Some(s) = self.input.software {
            o.insert("source_software".into(), CValue::Str(s.into()));
        }
        if let Some(s) = self.input.file {
            o.insert("file".into(), CValue::Str(s.into()));
        }
        if let Some(s) = self.input.version {
            o.insert("source_version".into(), CValue::Str(s.into()));
        }
        if let Table::Csv { how, sheet, skip } = self.table {
            let text = |s: &str| CValue::Str(s.into());
            let (id, version) = crate::csv::reading::FORM;
            let form = BTreeMap::from([("id".to_owned(), text(id)), ("version".to_owned(), text(version))]);
            let map = match how {
                How::Map(map) => map.identity().to_cvalue(),
                How::Reading(reading) => {
                    let mut form = form;
                    form.insert("reading".to_owned(), text(&reading.to_string()));
                    CValue::Obj(form)
                }
                // Nothing is stored then.
                How::Show(_) | How::Planned(_) => CValue::Obj(form),
            };
            o.insert("map".into(), map);
            o.insert("skip_bad_rows".into(), CValue::Bool(skip));
            if let Some(unit) = self.input.limit_unit {
                o.insert("limit_unit".into(), text(unit));
            }
            if let Some(name) = sheet {
                o.insert("sheet".into(), CValue::Str(name.into()));
            }
        }
        if let Table::Dmis { said } = self.table {
            let given =
                [("sizes_are", said.sizes.map(|s| s.as_str())), ("limits_are", said.limits.map(|l| l.as_str()))];
            o.extend(given.into_iter().filter_map(|(k, v)| Some((k.to_owned(), CValue::Str(v?.into())))));
        }
        Ok(CValue::Obj(o))
    }
    fn read(
        &self,
        _: &CValue,
        sink: &mut import::StageSink<'_, '_>,
        report: &mut ReportBuilder,
    ) -> std::result::Result<(), IoError> {
        let mut bytes = vec![];
        let mut buf = [0; 8192];
        loop {
            let n = sink.source().read_bounded(&mut buf)?;
            if n == 0 {
                break;
            }
            if n + bytes.len() > MAX_INPUT {
                return Err(malformed("limit_exceeded"));
            }
            sink.source().budget_mut().charge_alloc(n as u64, Position::byte(bytes.len() as u64))?;
            bytes.extend_from_slice(buf.get(..n).ok_or_else(|| malformed("read"))?);
        }
        let batch = match &self.table {
            Table::Csv { how, sheet, skip } => crate::csv::r#in::read(&bytes, *how, *sheet, *skip, &self.input),
            Table::Aqdef => crate::aqdef::r#in::import(&bytes, &self.input),
            Table::Dmis { said } => crate::dmis::import(&bytes, *said, &self.input),
        }
        .map_err(|e| {
            let at = e.at.parse::<u32>().ok().map(|line| {
                let offset = if line <= 1 {
                    0
                } else {
                    bytes
                        .iter()
                        .enumerate()
                        .filter(|(_, b)| **b == b'\n')
                        .nth((line - 2) as usize)
                        .map_or(0, |(i, _)| i + 1)
                };
                Position { byte: offset as u64, line: Some(line), col: None }
            });
            // One detail holds 256 characters, so a longer text comes in lines.
            let lines = e.column.lines().map(str::to_owned);
            let next = next_step(&e).map(str::to_owned);
            // A line stands in the position already; a cell of a workbook does not.
            let place = at.is_none().then_some(e.at);
            let details = place.into_iter().chain(lines).chain(next).filter(|s| !s.is_empty());
            sink.reject(e.code, at, details)
        })?;
        for (code, detail) in batch.warnings {
            if code == LIMITS_BY_ROW {
                // A report says so too, and has only the record.
                sink.declare(LIMITS_BY_ROW, UntrustedText::new(&detail));
            }
            report.warn(&Code::new(code).map_err(|_| malformed("code"))?, None, &UntrustedText::new(&detail));
        }
        for drop in &batch.dropped {
            report.drop_item(
                &TypeName::new("row").map_err(|_| malformed("row"))?,
                ReportPos::byte(0),
                &Code::new("row_dropped").map_err(|_| malformed("code"))?,
                &UntrustedText::new(&format!("{} {}", drop.at, drop.column.replace('\n', ": "))),
            );
        }
        if let Some((headings, word)) = &batch.limits_said {
            sink.declare(LIMITS_SAID, UntrustedText::new(&format!("{headings} {word}")));
        }
        let normalized = UntrustedText::new(&batch.normalized.to_string());
        report.metadata(Code::new("normalized_decimals").map_err(|_| malformed("code"))?, &normalized);
        sink.declare("normalized_decimals", normalized);
        if let Some(n) = batch.units_filled {
            let filled = UntrustedText::new(&n.to_string());
            report.metadata(Code::new("units_filled").map_err(|_| malformed("code"))?, &filled);
            sink.declare("units_filled", filled);
        }
        if let Some(shown) = &batch.shown {
            // Nobody has said that the table is read rightly, so nothing of it is stored.
            let results = batch.transcription.results().len().to_string();
            let mut say = |code: &str, text: &str| -> std::result::Result<(), IoError> {
                report.metadata(Code::new(code).map_err(|_| malformed("code"))?, &UntrustedText::new(text));
                Ok(())
            };
            say(READING, &shown.reading.to_string())?;
            say("results", &results)?;
            if let Some(line) = units_line(&shown.units) {
                let code = Code::new("units").map_err(|_| malformed("code"))?;
                report.warn(&code, None, &UntrustedText::new(&line));
            }
            for row in &Shown::with(shown.rows.clone(), shown.most.clone(), &shown.units) {
                let code = Code::new("as_it_would_be_stored").map_err(|_| malformed("code"))?;
                report.warn(&code, None, &UntrustedText::new(row));
            }
            return Ok(());
        }
        let record = batch.transcription.record();
        sink.add_entity(
            "results.transcription_record",
            &UntrustedText::new(&self.input.file.map_or_else(|| record.id().to_string(), str::to_owned)),
            &record.to_canonical_json().map_err(|e| malformed(e.code()))?,
            Position::byte(0),
            report,
        )?;
        for result in batch.transcription.results() {
            sink.add_entity(
                "results.transcribed_result",
                &UntrustedText::new(&result_name(result)),
                &result.to_canonical_json().map_err(|e| malformed(e.code()))?,
                Position::byte(0),
                report,
            )?;
        }
        Ok(())
    }
}
pub fn register(reg: &mut Registry, table: &str) -> Result<()> {
    for (id, dir, ext) in [
        ("results-csv", Direction::Import, "csv"),
        ("results-aqdef", Direction::Import, "dfq"),
        ("results-dmis", Direction::Import, "dmo"),
        ("results-aqdef", Direction::Export, "dfq"),
        ("results-piweb", Direction::Export, "dfq"),
    ] {
        if id == "results-piweb" && !crate::piweb::available(table) {
            continue;
        }
        let signatures = if dir == Direction::Import && ext == "dfq" {
            vec![Signature::new(0, Matcher::Bytes(b"K0100 ".to_vec()), 8).map_err(|e| e.code())?]
        } else {
            vec![]
        };
        let extensions = if ext == "csv" { vec!["csv".into(), "tsv".into(), "xlsx".into()] } else { vec![ext.into()] };
        reg.register(
            FormatDescriptor::new(
                FormatId::new(id).map_err(|_| "invalid_format")?,
                VersionRange::new("1", "*").map_err(|e| e.code())?,
                signatures,
                extensions,
                CValue::Obj(BTreeMap::new()),
                Phase::new(1).ok_or("invalid_phase")?,
                Origin::FirstParty,
                dir,
            )
            .map_err(|e| e.code())?,
        )
        .map_err(|e| e.code())?;
    }
    Ok(())
}
pub fn command_defs() -> std::result::Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let mut reg = Registry::new();
    register(&mut reg, crate::aqdef::kset::TABLE).map_err(|e| fid_registry::DefError::BadId(e.code.into()))?;
    let mut defs = vec![];
    for dir in [Direction::Import, Direction::Export] {
        for d in reg.list(dir, OriginFilter::Any) {
            let id = d.id();
            let invalid = || fid_registry::DefError::BadId(id.as_str().into());
            defs.push(command::project(if dir == Direction::Import {
                import::command::format_def(&reg, id, &[]).map_err(|_| invalid())?
            } else {
                export::command::format_def(&reg, id, &[]).map_err(|_| invalid())?
            })?);
        }
    }
    fid_registry::explain(defs, include_bytes!("help.json"))
}
