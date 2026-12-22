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
    /// The smallest or the largest allowed value, or the smallest or largest one that was measured.
    Extreme(Field),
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
        let text: String = text.to_lowercase().chars().map(sign).collect();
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
        "min" | "minimum" | "lower" | "low" => Name::Extreme(LowerLimit),
        "max" | "maximum" | "upper" | "high" => Name::Extreme(UpperLimit),
        "tolerance" | "tol" | "+tol" | "-tol" | "+ tol" | "- tol" | "tol +" | "tol -" | "tol+" | "tol-"
        | "upper tol" | "lower tol" | "upper tolerance" | "lower tolerance" | "plus tol" | "minus tol" | "utol"
        | "ltol" | "toleranz" | "obere toleranz" | "untere toleranz" | "oberes abma\u{df}" | "unteres abma\u{df}"
        | "tol\u{e9}rance" | "tolerancia" | "tolleranza" => Name::Tolerance,
        "deviation" | "dev" | "delta" | "error" | "abweichung" | "abw" | "\u{e9}cart" | "desviaci\u{f3}n"
        | "deviazione" => Name::Is(Deviation),
        "unit" | "units" | "uom" | "einheit" | "einheiten" | "unit\u{e9}" | "unidad" | "unit\u{e0}" => Name::Is(Unit),
        "result" | "ergebnis" | "r\u{e9}sultat" | "resultado" | "risultato" => Name::Result,
        "status" | "pass fail" | "ok nok" | "judgement" | "judgment" | "decision" | "bewertung" | "entscheidung" => {
            Name::Is(Status)
        }
        "part" | "part id" | "part no" | "part nr" | "serial" | "serial no" | "serial number" | "serial nr" | "sn"
        | "s n" | "piece" | "piece no" | "sample" | "sample no" | "teil" | "teil nr" | "teilnr" | "teile nr"
        | "seriennummer" | "serien nr" | "pi\u{e8}ce" | "pieza" | "pezzo" => Name::Is(PartId),
        "date" | "time" | "timestamp" | "date time" | "datetime" | "measured at" | "datum" | "zeit" | "messzeit"
        | "zeitpunkt" | "fecha" | "data" => Name::Is(TimestampText),
        "software" | "source software" | "program" => Name::Is(SourceSoftware),
        "comment" | "remark" | "note" | "bemerkung" | "kommentar" | "commentaire" => Name::Is(Comment),
        // The headings that this program writes itself.
        "characteristic_id" | "characteristic_name" | "lower_limit" | "upper_limit" => return None,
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

    let mut columns: BTreeMap<Field, &Heading> = BTreeMap::new();
    let mut twice: BTreeSet<Field> = BTreeSet::new();
    let mut extremes = Vec::new();
    let (mut tolerances, mut unknown) = (Vec::new(), Vec::new());
    for heading in &headings {
        let field = match name(&heading.words) {
            Some(Name::Is(field)) => field,
            Some(Name::Result) if cells(heading.column).all(|c| number(c).is_some()) => Field::Actual,
            Some(Name::Result) => Field::Status,
            Some(Name::Extreme(field)) => {
                extremes.push((field, heading));
                continue;
            }
            Some(Name::Tolerance) => {
                tolerances.push(heading.text.clone());
                continue;
            }
            None => {
                unknown.push(heading.text.clone());
                continue;
            }
        };
        if let Some(other) = columns.insert(field, heading) {
            if matches!(field, Field::Actual | Field::CharacteristicId | Field::CharacteristicName | Field::PartId) {
                return Err(refused(format!(
                    "\"{}\" and \"{}\" both look like the {}.\nRename one, or say with --map which one to read",
                    other.text,
                    heading.text,
                    field_text(field)
                )));
            }
            twice.insert(field);
            unknown.extend([other.text.clone(), heading.text.clone()]);
        }
    }
    for field in &twice {
        columns.remove(field);
    }
    if !columns.contains_key(&Field::Actual) {
        return Err(refused(
            "no column has measured values: its heading would be for example Actual or Measured".into(),
        ));
    }

    // The mark of the decimals, from every column that has numbers.
    let numeric = [Field::Actual, Field::Nominal, Field::LowerLimit, Field::UpperLimit, Field::Deviation];
    let of_numbers = columns.iter().filter(|(f, _)| numeric.contains(f)).map(|(_, h)| h.column);
    let of_numbers: Vec<usize> = of_numbers.chain(extremes.iter().map(|(_, h)| h.column)).collect();
    let marks: BTreeSet<char> = of_numbers.iter().flat_map(|c| cells(*c)).filter_map(|c| number(c)?).collect();
    if marks.len() > 1 && !native {
        return Err(refused(
            "some numbers have a decimal point and some a comma.\nSay with --map which of them the table uses".into(),
        ));
    }
    let comma = marks.contains(&',');
    if comma && delimiter == map::Delimiter::Comma {
        return Err(refused(
            "the table has a comma between the columns and in the numbers.\nExport it with semicolons between the columns"
                .into(),
        ));
    }
    let value = |row: &Row, heading: Option<&&Heading>| -> Option<f64> {
        row.cells.get(&heading?.column)?.trim().replace(',', ".").parse().ok()
    };

    // `Min` and `Max` are limits if every nominal is between them, and may be measured ones otherwise.
    if let [(Field::LowerLimit, low), (Field::UpperLimit, high)]
    | [(Field::UpperLimit, high), (Field::LowerLimit, low)] = extremes.as_slice()
    {
        let nominal = columns.get(&Field::Nominal);
        let between = |r: &Row| match (value(r, Some(low)), value(r, nominal), value(r, Some(high))) {
            (Some(l), Some(n), Some(h)) => l <= n && n <= h,
            (l, _, h) => l.is_none() && h.is_none(),
        };
        let taken = columns.contains_key(&Field::LowerLimit) || columns.contains_key(&Field::UpperLimit);
        if nominal.is_some() && !taken && data.iter().all(between) {
            columns.extend([(Field::LowerLimit, *low), (Field::UpperLimit, *high)]);
            extremes.clear();
        }
    }
    // Limits around 0 that are far from the nominal are allowed deviations, whatever the heading says.
    let limits = [Field::LowerLimit, Field::UpperLimit].map(|f| columns.get(&f).copied());
    if let [Some(low), Some(high)] = limits {
        let deviations = |r: &Row| {
            let both = value(r, Some(&low)).zip(value(r, Some(&high)));
            let nominal = value(r, columns.get(&Field::Nominal));
            both.zip(nominal).is_some_and(|((l, h), n)| l <= 0.0 && h >= 0.0 && (n < l || n > h))
        };
        if data.iter().any(deviations) {
            tolerances.extend([low.text.clone(), high.text.clone()]);
            columns.remove(&Field::LowerLimit);
            columns.remove(&Field::UpperLimit);
        }
    }

    // The unit that stands in the headings.
    let mut unit = None;
    if !columns.contains_key(&Field::Unit) {
        for (_, heading) in columns.iter().filter(|(f, h)| numeric.contains(f) && h.unit.is_some()) {
            if unit.as_ref().is_some_and(|u| Some(u) != heading.unit.as_ref()) {
                return Err(refused(
                    "the headings of the numbers name different units.\nSay with --map what to read".into(),
                ));
            }
            unit.clone_from(&heading.unit);
        }
        if unit.is_some() && columns.get(&Field::Actual).is_none_or(|h| h.unit.is_none()) {
            return Err(refused(
                "a heading names a unit, and that of the measured value names none.\nWrite it there too, for example \
                 Actual [mm]"
                    .into(),
            ));
        }
    }

    let read = columns.iter().map(|(field, h)| format!("\"{}\" as {}", h.text, field_text(*field)));
    let mut text = format!("line {}: {}", row.line, read.collect::<Vec<_>>().join(", "));
    if let Some(unit) = &unit {
        text.push_str(&format!("; all numbers in {unit}"));
    }
    if comma {
        text.push_str("; decimal comma");
    }
    let mut said = vec![("columns_recognised", text)];
    if !tolerances.is_empty() {
        let text = format!(
            "{}: these are read as allowed deviations from nominal and not as limits, so no limit is taken from them. For \
             results with limits the table needs columns such as Lower limit and Upper limit",
            quoted(tolerances.into_iter())
        );
        said.push(("tolerances_not_read", text));
    }
    if !extremes.is_empty() {
        let text = format!(
            "{}: these can be limits or measured values, and the nominals do not show which",
            quoted(extremes.iter().map(|(_, h)| h.text.clone()))
        );
        said.push(("columns_unclear", text));
    }
    if !twice.is_empty() {
        let fields: Vec<_> = twice.iter().map(|f| field_text(*f)).collect();
        said.push((
            "columns_unclear",
            format!("several columns look like the {}; none is read", fields.join(" and the ")),
        ));
    }
    let map = column_map(&columns, delimiter, comma)?;
    Ok(Found { map, before, unit, said })
}

fn object<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn column_map(columns: &BTreeMap<Field, &Heading>, delimiter: map::Delimiter, comma: bool) -> Result<ColumnMap> {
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
            ("required", Bool(*field == Field::Actual)),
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
