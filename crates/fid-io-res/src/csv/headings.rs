//! A column map from the headings of a table, for an import without a map (REQ-IO.RES.CSV.IN-006 to 009).
//!
//! A heading is recognised only as a whole, by the words of [`names`]; case, signs and a unit behind it do not
//! count. Nothing is guessed in silence: what was recognised stands in the answer, what was not is named, and a
//! heading that can mean two things decides by its cells or is not read.

use super::map::{self, ColumnMap, Field};
use super::r#in::{is_unit, Row};
use crate::exchange::{Error, Result};
use fid_canon::CValue::{self, Arr, Bool, Num, Obj, Str};
use std::collections::{BTreeMap, BTreeSet};

/// Name and version of these rules, which the journal keeps in place of a map.
pub const RULES: (&str, &str) = ("fid.headings", "1.0.0");
/// The headings stand in one of the first rows that are not empty.
const FIRST_ROWS: usize = 30;
/// Headings that a message names.
const NAMED: usize = 20;

/// What a heading can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Name {
    Is(Field),
    /// The measured value, or how it was judged.
    Result,
    /// The smallest or the largest allowed value, or the smallest or largest one that was measured. No table says
    /// which, so none is read.
    Extreme,
    /// The part, or the number of its drawing if another column numbers the parts.
    PartNumber,
    /// An allowed deviation from nominal. The program compares with limits as the source states them.
    Tolerance,
}

/// The words of a heading without its unit, in small letters, and the unit.
fn words(heading: &str) -> (String, Option<String>) {
    let mut text = heading.trim();
    let mut unit = None;
    let ends = [('[', ']'), ('(', ')')];
    for (open, close) in ends {
        let inside = text.strip_suffix(close).and_then(|t| t.rsplit_once(open));
        if let Some((before, inside)) = inside.filter(|(_, inside)| is_unit(inside)) {
            (text, unit) = (before, Some(inside.trim().to_owned()));
        }
    }
    let plain = |text: &str| {
        let sign = |c: char| if c.is_alphanumeric() || matches!(c, '+' | '-' | '#') { c } else { ' ' };
        let text: Vec<char> = text.to_lowercase().chars().map(sign).collect();
        // A sign before or behind a word says something, one between two words does not.
        let between = |i: usize| {
            let word = |i: Option<usize>| i.and_then(|i| text.get(i)).is_some_and(|c| c.is_alphanumeric());
            word(i.checked_sub(1)) && word(Some(i + 1))
        };
        let text: String =
            text.iter().enumerate().map(|(i, c)| if *c == '-' && between(i) { ' ' } else { *c }).collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut plain = plain(text);
    // `Actual mm` and `Actual in mm`. A single word is a name and no unit.
    if unit.is_none() {
        if let Some((before, last)) = plain.clone().rsplit_once(' ') {
            if is_unit(last) && last != "in" {
                unit = Some(last.to_owned());
                plain = before.strip_suffix(" in").unwrap_or(before).to_owned();
            }
        }
    }
    (plain, unit)
}

fn name(words: &str) -> Option<Name> {
    use Field::*;
    Some(match words {
        "characteristic id"
        | "char id"
        | "characteristic no"
        | "characteristic number"
        | "characteristic nr"
        | "char no"
        | "char nr"
        | "char #"
        | "dim no"
        | "dimension no"
        | "feature id"
        | "item no"
        | "balloon"
        | "balloon no"
        | "balloon number"
        | "balloon #"
        | "merkmal nr"
        | "merkmalnr"
        | "merkmalsnummer"
        | "merkmalnummer"
        | "pr\u{fc}fmerkmal nr"
        | "position nr" => Name::Is(CharacteristicId),
        "characteristic"
        | "characteristic name"
        | "char"
        | "char name"
        | "feature"
        | "feature name"
        | "dimension"
        | "dim"
        | "measurand"
        | "merkmal"
        | "merkmalname"
        | "merkmalsname"
        | "merkmalsbezeichnung"
        | "pr\u{fc}fmerkmal"
        | "ma\u{df}"
        | "caract\u{e9}ristique"
        | "caracteristica"
        | "caracter\u{ed}stica"
        | "caratteristica" => Name::Is(CharacteristicName),
        "actual"
        | "actual value"
        | "act"
        | "measured"
        | "measured value"
        | "measurement"
        | "meas"
        | "meas value"
        | "value"
        | "reading"
        | "ist"
        | "istwert"
        | "istma\u{df}"
        | "messwert"
        | "wert"
        | "mesure"
        | "valeur"
        | "valeur mesur\u{e9}e"
        | "valor"
        | "valor medido"
        | "medida"
        | "valore"
        | "valore misurato" => Name::Is(Actual),
        "nominal" | "nominal value" | "nom" | "target" | "target value" | "basic" | "soll" | "sollwert"
        | "sollma\u{df}" | "nennwert" | "nennma\u{df}" | "nominale" | "valeur nominale" | "valor nominal"
        | "valore nominale" => Name::Is(Nominal),
        "lower limit"
        | "lsl"
        | "lower specification limit"
        | "lower spec limit"
        | "low limit"
        | "minimum limit"
        | "min limit"
        | "untere grenze"
        | "untergrenze"
        | "unterer grenzwert"
        | "usg"
        | "ugw"
        | "mindestma\u{df}"
        | "limite inf\u{e9}rieure"
        | "l\u{ed}mite inferior"
        | "limite inferiore" => Name::Is(LowerLimit),
        "upper limit"
        | "usl"
        | "upper specification limit"
        | "upper spec limit"
        | "high limit"
        | "maximum limit"
        | "max limit"
        | "obere grenze"
        | "obergrenze"
        | "oberer grenzwert"
        | "osg"
        | "ogw"
        | "h\u{f6}chstma\u{df}"
        | "limite sup\u{e9}rieure"
        | "l\u{ed}mite superior"
        | "limite superiore" => Name::Is(UpperLimit),
        "min" | "minimum" | "lower" | "low" | "max" | "maximum" | "upper" | "high" => Name::Extreme,
        "tolerance" | "tol" | "+tol" | "-tol" | "+ tol" | "- tol" | "tol +" | "tol -" | "tol+" | "tol-"
        | "upper tol" | "lower tol" | "upper tolerance" | "lower tolerance" | "plus tol" | "minus tol" | "utol"
        | "ltol" | "toleranz" | "obere toleranz" | "untere toleranz" | "oberes abma\u{df}" | "unteres abma\u{df}"
        | "tol\u{e9}rance" | "tolerancia" | "tolleranza" => Name::Tolerance,
        "unit" | "units" | "uom" | "einheit" | "einheiten" | "unit\u{e9}" | "unidad" | "unit\u{e0}" => Name::Is(Unit),
        "result" | "results" | "ergebnis" | "r\u{e9}sultat" | "resultado" | "risultato" | "esito" => Name::Result,
        "status" | "pass fail" | "ok nok" | "judgement" | "judgment" | "decision" | "bewertung" | "entscheidung" => {
            Name::Is(Status)
        }
        "serial" | "serial no" | "serial number" | "serial nr" | "sn" | "s n" | "piece" | "piece no" | "sample"
        | "sample no" | "seriennummer" | "serien nr" | "teil id" | "part id" | "pi\u{e8}ce" | "pieza" | "pezzo" => {
            Name::Is(PartId)
        }
        "part" | "part no" | "part nr" | "part number" | "teil" | "teil nr" | "teilnr" | "teile nr" | "teilenr"
        | "teilenummer" => Name::PartNumber,
        "date" | "time" | "timestamp" | "date time" | "datetime" | "measured at" | "datum" | "zeit" | "messzeit"
        | "zeitpunkt" | "fecha" | "data" => Name::Is(TimestampText),
        "software" | "source software" | "messsoftware" => Name::Is(SourceSoftware),
        _ => return None,
    })
}

/// A number with a point or a comma, and which of them it has.
fn number(cell: &str) -> Option<Option<char>> {
    let digits = cell.trim().strip_prefix(['-', '+']).unwrap_or(cell.trim());
    let digits = digits.split_once(['e', 'E']).map_or(digits, |(n, _)| n);
    let marks: Vec<char> = digits.chars().filter(|c| !c.is_ascii_digit()).collect();
    match marks.as_slice() {
        _ if !digits.contains(|c: char| c.is_ascii_digit()) => None,
        [] => Some(None),
        [mark @ ('.' | ',')] => Some(Some(*mark)),
        _ => None,
    }
}

/// How the import reads a table.
pub(super) struct Found {
    pub map: ColumnMap,
    /// Rows before that of the headings.
    pub before: usize,
    /// The unit in the headings of the numbers, if there is no column for it.
    pub unit: Option<String>,
    /// What was recognised and what was not, for the answer.
    pub said: Vec<(&'static str, String)>,
}

struct Heading {
    column: usize,
    text: String,
    words: String,
    unit: Option<String>,
}

fn headings(row: &Row) -> Vec<Heading> {
    let filled = row.cells.iter().filter(|(_, cell)| !cell.trim().is_empty());
    let one = |(column, cell): (&usize, &String)| {
        // The names of the fields themselves, as the export of this program writes them.
        let (words, unit) = words(&cell.replace('_', " "));
        Heading { column: *column, text: cell.trim().chars().take(100).collect(), words, unit }
    };
    filled.map(one).collect()
}

/// Whether a row can be the one of the headings: it names a value and what it is of.
fn is_heading_row(headings: &[Heading]) -> bool {
    let names: Vec<Name> = headings.iter().filter_map(|h| name(&h.words)).collect();
    let has = |any: &[Name]| names.iter().any(|n| any.contains(n));
    has(&[Name::Is(Field::CharacteristicId), Name::Is(Field::CharacteristicName)])
        && has(&[Name::Is(Field::Actual), Name::Result])
}

/// How many headings of the first rows are known, and how many there are: the table was split at the right sign
/// if there are many.
pub(super) fn known(rows: &[Row]) -> (usize, usize) {
    let rows = rows.iter().take(FIRST_ROWS).map(headings);
    rows.map(|h| (h.iter().filter(|h| name(&h.words).is_some()).count(), h.len())).max().unwrap_or((0, 0))
}

fn quoted(texts: impl Iterator<Item = String>) -> String {
    let all: Vec<String> = texts.collect();
    let more = if all.len() > NAMED { ", ..." } else { "" };
    format!("{}{more}", all.iter().take(NAMED).map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", "))
}

/// The refusal of a table without headings that are known.
fn not_recognised(rows: &[Row]) -> Error {
    let widest = rows.iter().take(FIRST_ROWS).rev().max_by_key(|r| headings(r).len());
    let found = widest.map(|r| (r.line, headings(r))).unwrap_or((1, Vec::new()));
    let names: Vec<Option<Name>> = found.1.iter().map(|h| name(&h.words)).collect();
    let has = |wanted: &[Name]| names.iter().flatten().any(|n| wanted.contains(n));
    let mut missing = Vec::new();
    if !has(&[Name::Is(Field::CharacteristicId), Name::Is(Field::CharacteristicName)]) {
        missing.push("the characteristic (for example Characteristic, Feature or Merkmal)");
    }
    if !has(&[Name::Is(Field::Actual), Name::Result]) {
        missing.push("the measured value (for example Actual, Measured or Istwert)");
    }
    let text = format!(
        "no heading was recognised for {}.\nThe table has {}.\nName the columns so, or say with a map file which column \
         holds what: --map root:in/map.json. `fid import results-csv --help` shows one",
        missing.join(" and for "),
        quoted(found.1.into_iter().map(|h| h.text)),
    );
    Error { code: "headings_not_recognised", at: found.0.to_string(), column: text }
}

fn field_text(field: Field) -> &'static str {
    match field {
        Field::CharacteristicId => "number of the characteristic",
        Field::CharacteristicName => "characteristic",
        Field::Nominal => "nominal",
        Field::Actual => "measured value",
        Field::Deviation => "deviation",
        Field::LowerLimit => "lower limit",
        Field::UpperLimit => "upper limit",
        Field::Unit => "unit",
        Field::Status => "status",
        Field::PartId => "part",
        Field::TimestampText => "time",
        Field::SourceSoftware => "software",
        Field::Comment => "comment",
        other => other.as_str(),
    }
}

/// A unit that stands above the headings beside a word for it, as in `Units; inch` or `Units: inch`.
fn unit_above(rows: &[Row]) -> Option<String> {
    let is_word = |text: &str| name(&words(text).0) == Some(Name::Is(Field::Unit));
    rows.iter().find_map(|row| {
        let cells: Vec<&str> = row.cells.values().map(|c| c.trim()).filter(|c| !c.is_empty()).collect();
        let beside = cells.windows(2).find_map(|w| match w {
            [word, unit] if is_word(word) && is_unit(unit) => Some((*unit).to_owned()),
            _ => None,
        });
        let within = || {
            let mut parts = cells.iter().filter_map(|c| c.split_once(':'));
            parts.find(|(word, unit)| is_word(word) && is_unit(unit)).map(|(_, unit)| unit.trim().to_owned())
        };
        beside.or_else(within)
    })
}

/// Rows below a table that sum it up, by their first word.
pub(super) fn is_summary(characteristic: &str) -> bool {
    const WORDS: [&str; 18] = [
        "mean",
        "average",
        "avg",
        "total",
        "sum",
        "count",
        "min",
        "max",
        "range",
        "std dev",
        "stdev",
        "cp",
        "cpk",
        "mittelwert",
        "summe",
        "anzahl",
        "moyenne",
        "promedio",
    ];
    WORDS.contains(&words(characteristic).0.as_str())
}

/// Whether the row has the headings once more, and whether they are the same.
pub(super) fn again(row: &Row, first: &Row) -> Option<bool> {
    let text = |r: &Row| -> Vec<(usize, String)> {
        let filled = r.cells.iter().filter(|(_, c)| !c.trim().is_empty());
        filled.map(|(i, c)| (*i, c.trim().to_lowercase())).collect()
    };
    is_heading_row(&headings(row)).then(|| text(row) == text(first))
}

/// The map of a table whose rows were split at `delimiter`.
///
/// `native`: cells of a workbook, whose numbers have a point whatever a text beside them has.
pub(super) fn recognise(rows: &[Row], delimiter: map::Delimiter, native: bool) -> Result<Found> {
    let place = rows.iter().take(FIRST_ROWS).position(|r| is_heading_row(&headings(r)));
    let Some((before, row)) = place.and_then(|i| Some((i, rows.get(i)?))) else { return Err(not_recognised(rows)) };
    let headings = headings(row);
    let data = rows.get(before + 1..).unwrap_or_default();
    let cells = |column: usize| {
        data.iter().filter_map(move |r| r.cells.get(&column)).map(|c| c.trim()).filter(|c| !c.is_empty())
    };
    let refused = |text: String| Error { code: "headings_unclear", at: row.line.to_string(), column: text };
    let both = |one: &Heading, other: &Heading, what: &str| {
        refused(format!(
            "\"{}\" and \"{}\" both look like the {what}.\nRename one, or say with --map which one to read",
            one.text, other.text
        ))
    };

    // A cell further to the right than the headings: its row was split at another sign than was meant.
    let width = headings.iter().map(|h| h.column).max().unwrap_or(0);
    let outside = |r: &&Row| r.cells.iter().any(|(i, c)| *i > width && !c.trim().is_empty());
    if let Some(wide) = data.iter().find(outside) {
        let why = if delimiter == map::Delimiter::Comma {
            "If its numbers have a decimal comma, export the table with semicolons between the columns"
        } else {
            "Give every column a heading"
        };
        return Err(refused(format!("line {} has more cells than there are headings.\n{why}", wide.line)));
    }

    let mut columns: BTreeMap<Field, &Heading> = BTreeMap::new();
    let (mut twice, mut not_read) = (BTreeSet::new(), BTreeSet::new());
    let (mut extremes, mut tolerances) = (Vec::new(), Vec::new());
    let (mut part_number, mut result): (Option<&Heading>, Option<&Heading>) = (None, None);
    for heading in &headings {
        let field = match name(&heading.words) {
            Some(Name::Is(field)) => field,
            Some(Name::Result) => {
                if let Some(other) = result.replace(heading) {
                    return Err(both(other, heading, "result"));
                }
                continue;
            }
            Some(Name::PartNumber) => {
                if let Some(other) = part_number.replace(heading) {
                    return Err(both(other, heading, "part"));
                }
                continue;
            }
            Some(Name::Extreme) => {
                extremes.push(heading.text.clone());
                continue;
            }
            Some(Name::Tolerance) => {
                tolerances.push(heading.text.clone());
                continue;
            }
            None => continue,
        };
        if let Some(other) = columns.insert(field, heading) {
            if matches!(field, Field::Actual | Field::CharacteristicId | Field::CharacteristicName | Field::PartId) {
                return Err(both(other, heading, field_text(field)));
            }
            twice.insert(field);
            not_read.extend([other.text.clone(), heading.text.clone()]);
        }
    }
    for field in &twice {
        columns.remove(field);
    }
    // Beside serial numbers, `Part no` is the number of the drawing.
    if let Some(heading) = part_number {
        columns.entry(Field::PartId).or_insert(heading);
    }
    if let Some(heading) = result {
        let all = || cells(heading.column);
        let field = if all().all(|c| number(c).is_none()) { Field::Status } else { Field::Actual };
        let code = field == Field::Actual && all().all(|c| c == "0" || c == "1");
        // 1 and 0 are a judgement of its own kind, and a column without cells says nothing.
        if all().next().is_some() && !code {
            if let Some(other) = columns.insert(field, heading) {
                return Err(both(other, heading, field_text(field)));
            }
        }
    }
    if !columns.contains_key(&Field::Actual) {
        return Err(refused(
            "no column has measured values: its heading would be for example Actual or Measured".into(),
        ));
    }

    // The mark of the decimals, from every column that has numbers.
    let numeric = [Field::Actual, Field::Nominal, Field::LowerLimit, Field::UpperLimit];
    let of_numbers: Vec<usize> = columns.iter().filter(|(f, _)| numeric.contains(f)).map(|(_, h)| h.column).collect();
    let mut marked: BTreeMap<char, String> = BTreeMap::new();
    for cell in of_numbers.iter().flat_map(|c| cells(*c)) {
        if let Some(Some(mark)) = number(cell) {
            marked.entry(mark).or_insert_with(|| cell.chars().take(30).collect());
        }
    }
    if marked.len() > 1 && !native {
        return Err(refused(
            "some numbers have a decimal point and some a comma.\nSay with --map which of them the table uses".into(),
        ));
    }
    let comma = marked.contains_key(&',');
    if comma && delimiter == map::Delimiter::Comma {
        return Err(refused(
            "the table has a comma between the columns and in the numbers.\nExport it with semicolons between the columns"
                .into(),
        ));
    }

    // Numbers that are allowed deviations are no limits, whatever the heading says.
    let limits: Vec<&Heading> =
        [Field::LowerLimit, Field::UpperLimit].iter().filter_map(|f| columns.get(f).copied()).collect();
    let value = |row: &Row, heading: &Heading| -> Option<f64> {
        row.cells.get(&heading.column)?.trim().replace(',', ".").parse().ok()
    };
    let nominal = columns.get(&Field::Nominal).copied();
    let actual = columns.get(&Field::Actual).copied();
    let deviations = |r: &Row| {
        let given: Vec<f64> = limits.iter().filter_map(|h| value(r, h)).collect();
        let (low, high) =
            (given.iter().copied().fold(f64::MAX, f64::min), given.iter().copied().fold(f64::MIN, f64::max));
        match nominal.and_then(|h| value(r, h)) {
            _ if given.is_empty() => false,
            // Limits are nearer to the nominal than half of it, or on both sides of it.
            Some(n) if n != 0.0 => {
                !(given.len() == 2 && low <= n && n <= high) && given.iter().all(|l| (l - n).abs() > n.abs() / 2.0)
            }
            Some(_) => false,
            None => {
                let outside = actual.and_then(|h| value(r, h)).is_some_and(|a| a < low || a > high);
                given.len() == 2 && low < 0.0 && high > 0.0 && outside
            }
        }
    };
    if data.iter().any(deviations) {
        tolerances.extend(limits.iter().map(|h| h.text.clone()));
        columns.remove(&Field::LowerLimit);
        columns.remove(&Field::UpperLimit);
    }

    // The unit in the headings, above them, or in both and in a column: all have to say the same.
    let mut unit: Option<(String, String)> = None;
    let of_headings = columns.iter().filter(|(f, _)| numeric.contains(f));
    let of_headings = of_headings.filter_map(|(_, h)| Some((h.unit.clone()?, format!("\"{}\"", h.text))));
    let above = unit_above(rows.get(..before).unwrap_or_default()).map(|u| (u, "the lines above the table".to_owned()));
    let same = |a: &str, b: &str| a.trim().trim_end_matches('.').eq_ignore_ascii_case(b.trim().trim_end_matches('.'));
    for (found, place) in of_headings.chain(above) {
        if let Some((known, first)) = &unit {
            if !same(known, &found) {
                return Err(refused(format!(
                    "{first} and {place} name different units, {known} and {found}.\nSay with --map what to read"
                )));
            }
            continue;
        }
        unit = Some((found, place));
    }
    let column = columns.get(&Field::Unit).copied();
    if let (Some((known, place)), Some(column)) = (&unit, column) {
        if let Some(other) = cells(column.column).find(|c| !same(c, known)) {
            let other: String = other.chars().take(30).collect();
            return Err(refused(format!(
                "{place} names the unit {known}, and the column \"{}\" has {other}.\nCorrect the one that is wrong",
                column.text
            )));
        }
    }
    if let (Some((known, place)), Some(actual)) = (&unit, actual) {
        if actual.unit.is_none() && column.is_none() && place.starts_with('"') {
            return Err(refused(format!(
                "{place} names the unit {known}, and the heading of the measured value names none.\nWrite it there too, for \
                 example {} [{known}]",
                actual.text
            )));
        }
    }

    // In pieces, because one detail of an answer holds 256 characters.
    let mut said = Vec::new();
    let mut line = format!("headings in line {}", row.line);
    let mut pieces: Vec<String> =
        columns.iter().map(|(field, h)| format!("\"{}\" as {}", h.text, field_text(*field))).collect();
    pieces.extend(unit.as_ref().map(|(unit, place)| format!("the unit {unit} from {place}")));
    pieces.extend(marked.iter().filter(|(mark, _)| **mark == ',' || !comma).map(|(mark, example)| {
        let named = if *mark == ',' { "comma" } else { "point" };
        format!("decimal {named}, so {example} is {}", example.replace(',', "."))
    }));
    for piece in pieces {
        if line.chars().count() + piece.chars().count() > 230 {
            said.push(("columns_recognised", std::mem::take(&mut line)));
        }
        if !line.is_empty() {
            line.push_str("; ");
        }
        line.push_str(&piece);
    }
    said.push(("columns_recognised", line));
    let mut say = |code, names: Vec<String>, why: &str| {
        for some in names.chunks(4) {
            said.push((code, format!("{}: {why}", quoted(some.iter().map(|n| n.chars().take(25).collect())))));
        }
    };
    say(
        "tolerances_not_read",
        tolerances,
        "allowed deviations, not limits. For results with limits write Lower limit and Upper limit with the limits \
         themselves",
    );
    say(
        "columns_unclear",
        extremes,
        "limits or measured values, so not read. Limits are read under Lower limit and Upper limit",
    );
    say("columns_unclear", not_read.into_iter().collect(), "several columns for the same, so none of them is read");
    let above = rows.iter().take(before).filter(|r| r.cells.values().any(|c| !c.trim().is_empty())).count();
    if above > 0 {
        said.push(("lines_not_read", format!("{above} above the headings in line {}", row.line)));
    }
    let parts = columns.get(&Field::PartId).is_some_and(|h| cells(h.column).next().is_some());
    let map = column_map(&columns, delimiter, comma, parts)?;
    Ok(Found { map, before, unit: unit.map(|(unit, _)| unit), said })
}

fn object<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn column_map(
    columns: &BTreeMap<Field, &Heading>,
    delimiter: map::Delimiter,
    comma: bool,
    parts: bool,
) -> Result<ColumnMap> {
    let text = |s: &str| Str(s.to_owned());
    let mark = if comma { map::DecimalMark::Comma } else { map::DecimalMark::Point };
    let dialect = object([
        ("delimiter", text(delimiter.as_str())),
        ("decimal_mark", text(mark.as_str())),
        ("header", Bool(true)),
        ("quote", text(map::QUOTE)),
        ("encoding", text(map::ENCODING)),
    ]);
    let column = |(field, heading): (&Field, &&Heading)| {
        object([
            ("field", text(field.as_str())),
            ("index", Num(heading.column as f64)),
            // A part that stands only in the first row of its block would be lost for the others.
            ("required", Bool(*field == Field::Actual || *field == Field::PartId && parts)),
        ])
    };
    let whole = object([
        ("schema", text(map::SCHEMA)),
        ("id", text("headings")),
        ("version", text(RULES.1)),
        ("layout", text("long")),
        ("dialect", dialect),
        ("columns", Arr(columns.iter().map(column).collect())),
    ]);
    let bytes = fid_canon::to_canonical_bytes(&whole).map_err(|_| Error::from("headings_unclear"))?;
    map::load_user_map_bytes(&bytes).map_err(|e| Error::malformed(1, e.reason().unwrap_or(e.code())))
}
