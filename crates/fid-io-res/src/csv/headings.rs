//! A column map from the headings of a table, for an import without a map (REQ-IO.RES.CSV.IN-006 to 009).
//!
//! A heading is recognised only as a whole, by the words of [`names`]; case, signs and a unit behind it do not
//! count. Nothing is guessed in silence: what was recognised stands in the answer, what was not is named, and a
//! heading that can mean two things decides by its cells or is not read.

use super::limits;
use super::map::{self, ColumnMap, Field};
use super::r#in::{is_unit, Kind, Row};
use super::reading::{headings_mark, Reading, FIRST_ROWS};
use super::units::is_known_unit;
use crate::exchange::{Error, Result};
use fid_canon::CValue::{self, Arr, Bool, Num, Obj, Str};
use std::collections::{BTreeMap, BTreeSet};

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
    /// The characteristic, beside a column of its number and if nothing else names it.
    Label,
    /// The part; if several columns can say it, the one with the smallest number that has cells does. `Part no` is
    /// that of the drawing beside a serial number.
    Part(u8),
    /// A feature, of which another column may name the characteristic, such as D, or the axis.
    Feature,
    Axis,
    /// No heading, but the first word of a row that sums up others.
    Summary,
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

/// What each heading can say, in English, German, French, Spanish and Italian.
const NAMES: [(Name, &str); 21] = [
    (
        Name::Is(Field::CharacteristicId),
        "characteristic id|char id|characteristic no|characteristic number|characteristic nr|char no|char nr|char #|dim no|\
         dimension no|feature id|item no|balloon|balloon no|balloon number|balloon #|merkmal nr|merkmalnr|merkmalsnummer|\
         merkmalnummer|pr\u{fc}fmerkmal nr|position nr",
    ),
    (
        Name::Is(Field::CharacteristicName),
        "characteristic|characteristic name|char|char name|dimension|dim|measurand|merkmal|merkmalname|merkmalsname|\
         merkmalsbezeichnung|pr\u{fc}fmerkmal|ma\u{df}|cote|caract\u{e9}ristique|caracteristica|caracter\u{ed}stica|\
         caratteristica",
    ),
    (Name::Label, "name|bezeichnung"),
    (Name::Feature, "feature|feature name|element|elementname"),
    (Name::Axis, "axis|ax|achse|axe|eje|asse"),
    (
        Name::Is(Field::Actual),
        "actual|actual value|act|measured|measured value|measurement|meas|meas value|value|reading|ist|istwert|\
         istma\u{df}|messwert|wert|mesure|mesur\u{e9}|valeur|valeur mesur\u{e9}e|valor|valor medido|medido|medida|valore|\
         valore misurato|misurato",
    ),
    (
        Name::Is(Field::Nominal),
        "nominal|nominal value|nom|target|target value|basic|soll|sollwert|sollma\u{df}|nennwert|nennma\u{df}|nominale|\
         valeur nominale|valor nominal|valore nominale",
    ),
    (
        Name::Is(Field::LowerLimit),
        "lower limit|lsl|lower specification limit|lower spec limit|low limit|minimum limit|min limit|untere grenze|\
         untergrenze|unterer grenzwert|usg|ugw|utg|mindestma\u{df}|limite inf\u{e9}rieure|l\u{ed}mite inferior|limite inferiore",
    ),
    (
        Name::Is(Field::UpperLimit),
        "upper limit|usl|upper specification limit|upper spec limit|high limit|maximum limit|max limit|obere grenze|\
         obergrenze|oberer grenzwert|osg|ogw|otg|h\u{f6}chstma\u{df}|limite sup\u{e9}rieure|l\u{ed}mite superior|\
         limite superiore",
    ),
    (Name::Extreme, "min|minimum|lower|low|max|maximum|upper|high"),
    (
        Name::Tolerance,
        "tolerance|tol|+tol|-tol|+ tol|- tol|tol +|tol -|tol+|tol-|upper tol|lower tol|upper tolerance|lower tolerance|\
         plus tol|minus tol|utol|ltol|toleranz|obere toleranz|untere toleranz|oberes abma\u{df}|unteres abma\u{df}|\
         tol\u{e9}rance|tolerancia|tolleranza|lower deviation|upper deviation|lower dev|upper dev|lsl dev|usl dev|\
         lsl deviation|usl deviation|unteres grenzabma\u{df}|oberes grenzabma\u{df}",
    ),
    (Name::Is(Field::Unit), "unit|units|uom|einheit|einheiten|unit\u{e9}|unidad|unit\u{e0}"),
    (Name::Result, "result|results|ergebnis|r\u{e9}sultat|resultado|risultato|esito"),
    (Name::Is(Field::Status), "status|pass fail|ok nok|judgement|judgment|decision|bewertung|entscheidung"),
    (Name::Part(0), "serial|serial no|serial number|serial nr|sn|s n|seriennummer|serien nr|part id|teil id"),
    (Name::Part(1), "piece|piece no|sample|sample no|pi\u{e8}ce|pieza|pezzo"),
    (Name::Part(2), "part|part no|part nr|part number|teil|teil nr|teilnr|teile nr|teilenr|teilenummer"),
    (
        Name::Is(Field::TimestampText),
        "date|time|timestamp|date time|datetime|measured at|datum|zeit|messzeit|zeitpunkt|fecha|data",
    ),
    (Name::Is(Field::SourceSoftware), "software|source software|messsoftware"),
    (Name::Summary, "mean|average|avg|total|sum|count|min|max|range|std dev|stddev|stdev|standard deviation|sigma|cp|cpk"),
    (Name::Summary, "mittelwert|standardabweichung|summe|anzahl|spannweite|moyenne|\u{e9}cart type|promedio|media|totale"),
];

fn is_one_of(words: &str, list: &str) -> bool {
    list.split('|').any(|one| one == words)
}

fn name(words: &str) -> Option<Name> {
    // Forms number their columns, as in `5. Char No.`.
    let plain = words.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start();
    let words = if plain.is_empty() { words } else { plain };
    // `Stage 1 Measured`, as the reports of this program have it.
    let stage = words.strip_prefix("stage ").map(|w| w.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start());
    let words = stage.filter(|w| !w.is_empty()).unwrap_or(words);
    let found = NAMES.iter().find(|(name, list)| *name != Name::Summary && is_one_of(words, list));
    found.map(|(name, _)| *name)
}

/// Whether a heading is only the name of numbers, such as `USL`, `Upper limit` or `upper_limit`. The names are those
/// by which a table without a map is read, and a few that say what a map can mean with them.
pub(super) fn is_plain_name(heading: &str) -> bool {
    let sign = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.');
    let text: String = heading.trim().to_lowercase();
    // Forms number their columns, as in `9. Results`.
    let numbered = text.split_once(". ").filter(|(n, _)| n.len() < 3 && n.bytes().all(|b| b.is_ascii_digit()));
    let text = numbered.map_or(text.as_str(), |(_, rest)| rest);
    // `+Tol` and `Tol -` say which of the two deviations it is.
    let signed = [text.strip_prefix(['+', '-']), text.strip_suffix(['+', '-'])];
    let of_tolerance = |bare: &str| {
        let tolerance = NAMES.iter().any(|(name, list)| *name == Name::Tolerance && is_one_of(bare, list));
        tolerance || is_one_of(bare, "tol|tolerance|toleranz")
    };
    if signed.into_iter().flatten().any(|bare| of_tolerance(bare.trim().trim_end_matches('.'))) {
        return true;
    }
    if !text.chars().all(sign) || text.starts_with(['-', '.']) || text.ends_with(['-', '_']) {
        return false;
    }
    let words = text.replace(['_', '-', '.'], " ").split_whitespace().collect::<Vec<_>>().join(" ");
    // `Stage 1 Measured`, as the reports of this program have it.
    let stage = words.strip_prefix("stage ").and_then(|w| w.split_once(' '));
    let stage = stage.filter(|(n, _)| n.len() < 4 && n.bytes().all(|b| b.is_ascii_digit())).map(|(_, rest)| rest);
    let words = stage.unwrap_or(&words);
    const MORE: &str = "lower tolerance limit|upper tolerance limit|untere toleranzgrenze|obere toleranzgrenze|\
                        lower specification|upper specification|lower spec|upper spec|limit low|limit high|\
                        unterer grenzwert|oberer grenzwert|untergrenze|obergrenze|limits|limit|grenze|grenzwert|\
                        deviation|dev|abweichung|minimum value|maximum value|min value|max value|mindestwert|\
                        h\u{f6}chstwert|kleinstma\u{df}|gr\u{f6}\u{df}tma\u{df}";
    let number = |name: &Name| {
        matches!(
            name,
            Name::Is(Field::Actual | Field::Nominal | Field::LowerLimit | Field::UpperLimit)
                | Name::Extreme
                | Name::Tolerance
                | Name::Result
        )
    };
    is_one_of(words, MORE) || NAMES.iter().any(|(name, list)| number(name) && is_one_of(words, list))
}

/// A cell of a column of numbers without what a report of this program puts around them: an apostrophe against
/// formulas in front and a unit behind, as in `5.01 mm`. With the unit, if there is one.
pub(super) fn measure(cell: &str) -> (&str, Option<&str>) {
    let cell = cell.trim();
    let bare = cell.strip_prefix('\'').filter(|rest| rest.starts_with(['+', '-'])).unwrap_or(cell);
    let plain = |text: &str| text.find(|c: char| !matches!(c, '0'..='9' | '+' | '-' | '.' | ',')).unwrap_or(text.len());
    let mut end = plain(bare);
    // `3e-5 mm`.
    if let Some(exponent) = bare.get(end..).and_then(|rest| rest.strip_prefix(['e', 'E'])) {
        let sign = usize::from(exponent.starts_with(['+', '-']));
        let digits = exponent.get(sign..).unwrap_or_default();
        let digits = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
        end += if digits > 0 { 1 + sign + digits } else { 0 };
    }
    let (number, unit) = bare.split_at(end);
    if number.contains(|c: char| c.is_ascii_digit()) && !unit.trim().is_empty() && is_unit(unit) {
        (number, Some(unit.trim()))
    } else {
        (bare, None)
    }
}

/// Whether a cell says in words that there is no nominal or no limit.
pub(super) fn says_none(cell: &str) -> bool {
    is_one_of(
        &cell.trim().to_lowercase(),
        "none|no nominal|no limit|no limits|n/a|na|-|--|keine|kein|\u{2013}|\u{2014}",
    )
}

/// A number with a point or a comma, and which of them it has.
fn number(cell: &str) -> Option<Option<char>> {
    let (cell, _) = measure(cell);
    let digits = cell.strip_prefix(['-', '+']).unwrap_or(cell);
    let digits = digits.split_once(['e', 'E']).map_or(digits, |(n, _)| n);
    let marks: Vec<char> = digits.chars().filter(|c| !c.is_ascii_digit()).collect();
    match marks.as_slice() {
        _ if !digits.contains(|c: char| c.is_ascii_digit()) => None,
        [] => Some(None),
        [mark @ ('.' | ',')] => Some(Some(*mark)),
        _ => None,
    }
}

/// Whether the mark in a number can also stand between thousands, as in `1,234`.
pub(super) fn thousands(cell: &str, mark: char) -> bool {
    let parts = cell.trim().trim_start_matches(['-', '+']).split_once(mark);
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    parts.is_some_and(|(whole, rest)| {
        (1..=3).contains(&whole.len()) && !whole.starts_with('0') && rest.len() == 3 && digits(whole) && digits(rest)
    })
}

/// How the import reads a table.
pub(super) struct Found {
    pub map: ColumnMap,
    /// Rows before that of the headings.
    pub before: usize,
    /// The unit in the headings or above them, for rows whose own cell says none.
    pub unit: Option<String>,
    /// The decimal mark, if a number has one.
    pub decimal: Option<map::DecimalMark>,
    /// The column of the feature, if another one says which of its characteristics it is.
    pub feature: Option<usize>,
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
    has(&[Name::Is(Field::CharacteristicId), Name::Is(Field::CharacteristicName), Name::Feature])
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
    if !has(&[Name::Is(Field::CharacteristicId), Name::Is(Field::CharacteristicName), Name::Feature]) {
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

/// Which of the two deviations a heading such as `-Tol` or `oberes Abmaß` has.
fn side_of_tolerance(words: &str) -> Option<Field> {
    let has = |parts: &[&str]| parts.iter().any(|part| words.contains(part));
    if has(&["-tol", "- tol", "tol -", "tol-", "lower", "minus", "ltol", "lsl", "unter"]) {
        Some(Field::LowerDeviation)
    } else if has(&["+", "upper", "plus", "utol", "usl", "ober"]) {
        Some(Field::UpperDeviation)
    } else {
        None
    }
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
        Field::LowerDeviation => "lower deviation",
        Field::UpperDeviation => "upper deviation",
        Field::LimitsAre => "what the limits are",
        Field::Unit => "unit",
        Field::Status => "status",
        Field::PartId => "part",
        Field::TimestampText => "time",
        Field::SourceSoftware => "software",
        Field::Comment => "comment",
        other => other.as_str(),
    }
}

/// One name for the units that people write in several ways, and whether it is one of length.
pub(super) fn canonical(unit: &str) -> (String, bool) {
    const LENGTHS: [(&str, &str); 10] = [
        ("mm", "millimeter|millimetre|millimeters|millimetres"),
        ("in", "inch|inches|zoll|\"|''"),
        ("um", "\u{b5}m|\u{3bc}m|micron|microns|micrometer|micrometre|micrometers|micrometres|mikrometer"),
        ("cm", "centimeter|centimetre|centimeters|centimetres"),
        ("m", "meter|metre|meters|metres"),
        ("ft", "foot|feet"),
        ("mil", "mils|thou"),
        ("dm", "decimeter|decimetre|dezimeter"),
        ("km", "kilometer|kilometre"),
        ("uin", "\u{b5}in|\u{3bc}in|microinch|microinches|\u{b5}inch|\u{3bc}inch"),
    ];
    let unit = unit.trim().trim_end_matches('.');
    // `Nm` is a torque.
    if unit == "nm" {
        return (unit.to_owned(), true);
    }
    let unit = unit.to_lowercase();
    match LENGTHS.iter().find(|(name, others)| unit == *name || is_one_of(&unit, others)) {
        Some((name, _)) => ((*name).to_owned(), true),
        None => (unit, false),
    }
}

/// What a cell of a column of units says.
pub(super) enum UnitWord {
    /// That there is none.
    None,
    /// A unit as this program writes it: `MM` and `Millimeter` are mm, `Inches` is in. Other known ones stay.
    Known(String),
    /// A word that is no known unit. It is kept, and nothing is converted by it.
    Kept(String),
    /// Nearly a length or an angle, such as `mmm` or `inhc`.
    Misspelled,
}

pub(super) fn unit_word(text: &str) -> UnitWord {
    let text = text.trim();
    // `[mm]` and `(mm)`.
    let inside = [('[', ']'), ('(', ')')].iter().find_map(|(a, b)| text.strip_prefix(*a)?.strip_suffix(*b));
    let text = inside.unwrap_or(text).trim();
    let lower = text.trim_end_matches('.').to_lowercase();
    if text.is_empty() || is_one_of(&lower, "none|n/a|na|-|--|\u{2013}|\u{2014}|keine|kein|no unit|ohne") {
        return UnitWord::None;
    }
    let (length, is_length) = canonical(text);
    if is_length {
        return UnitWord::Known(length);
    }
    if is_one_of(&lower, "\u{b0}|deg|degs|degree|degrees") {
        return UnitWord::Known("deg".to_owned());
    }
    if is_known_unit(text) {
        return UnitWord::Known(text.to_owned());
    }
    const SPELLED: [&str; 12] = [
        "mm",
        "inch",
        "inches",
        "zoll",
        "micron",
        "microns",
        "millimeter",
        "millimetre",
        "millimeters",
        "degree",
        "degrees",
        "\u{b5}m",
    ];
    // Another unit is made of a length by a power, a quotient or a force.
    let made = |c: char| c.is_numeric() || "/^*\u{b7}\u{3a9}\u{2126}N".contains(c);
    if !text.contains(made) && SPELLED.iter().any(|unit| nearly(&lower, unit)) {
        UnitWord::Misspelled
    } else {
        UnitWord::Kept(text.to_owned())
    }
}

/// Whether two words differ by one letter that is missing, too many, another one, or by two that changed places.
fn nearly(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let same = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let (rest_a, rest_b) = (a.get(same..).unwrap_or_default(), b.get(same..).unwrap_or_default());
    let behind = |a: &[char], n: usize| a.get(n..).map(<[char]>::to_vec);
    match (rest_a, rest_b) {
        ([], []) => true,
        // Two letters are too few for another one in their place: `cm`, `Hm`.
        (x, y) if x.len() == y.len() => {
            b.len() > 2 && behind(x, 1) == behind(y, 1)
                || matches!((x, y), ([a, b, x @ ..], [c, d, y @ ..]) if (a, b) == (d, c) && x == y)
        }
        (x, y) if x.len() == y.len() + 1 => behind(x, 1).as_deref() == Some(y),
        (x, y) if x.len() + 1 == y.len() => b.len() > 2 && behind(y, 1).as_deref() == Some(x),
        _ => false,
    }
}

/// [`unit_word`], if it is known.
pub(super) fn unit_as_read(text: &str) -> Option<String> {
    match unit_word(text) {
        UnitWord::Known(unit) => Some(unit),
        _ => None,
    }
}

/// The unit that a row names in place of a result.
pub(super) fn unit_in(row: &Row) -> Option<String> {
    unit_above(std::slice::from_ref(row))
}

/// The units of length that a remark names for what follows, as in `next block in inch`. `in` alone is a word of
/// English and German, `um` one of German, and `Probe: 3 mm` says how large something else is.
pub(super) fn lengths_in(text: &str) -> Vec<String> {
    const LENGTHS: &str = "mm|cm|inch|inches|zoll|millimeter|millimeters|millimetre|millimetres";
    const SMALL: &str = "\u{b5}m|\u{3bc}m|um|micron|microns";
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let size = |i: usize| i.checked_sub(1).and_then(|i| words.get(i)).is_some_and(|w| w.parse::<u64>().is_ok());
    let after_in = |i: usize| i.checked_sub(1).and_then(|i| words.get(i)) == Some(&"in");
    let is_length = |i: usize, w: &str| is_one_of(w, LENGTHS) && !size(i) || is_one_of(w, SMALL) && after_in(i);
    let named = words.iter().enumerate().filter(|(i, w)| is_length(*i, w));
    named.map(|(_, w)| (*w).to_owned()).collect()
}

/// Whether two units are the same, however they are written.
pub(super) fn same_unit(a: &str, b: &str) -> bool {
    canonical(a) == canonical(b)
}

/// A unit that stands above the headings beside a word for it, as in `Units; inch`, `Units: inch` or
/// `Dimensions in inch`.
pub(super) fn unit_above(rows: &[Row]) -> Option<String> {
    unit_beside_its_word(rows, is_unit)
}

/// The same with every unit that is known, such as `Unit: N`.
pub(super) fn any_unit_in(row: &Row) -> Option<String> {
    unit_beside_its_word(std::slice::from_ref(row), |cell| unit_as_read(cell).is_some_and(|unit| unit != "1"))
}

fn unit_beside_its_word(rows: &[Row], is_unit: impl Fn(&str) -> bool) -> Option<String> {
    let is_word = |text: &str| {
        let text = words(text).0;
        name(&text) == Some(Name::Is(Field::Unit))
            || is_one_of(&text, "dimensions|all dimensions|values|all values|ma\u{df}e|alle ma\u{df}e|alle werte")
    };
    rows.iter().find_map(|row| {
        let cells: Vec<&str> = row.cells.values().map(|c| c.trim()).filter(|c| !c.is_empty()).collect();
        let beside = cells.windows(2).find_map(|w| match w {
            [word, unit] if is_word(word) && is_unit(unit) => Some((*unit).to_owned()),
            _ => None,
        });
        let within = || {
            let mut parts = cells.iter().filter_map(|c| c.split_once([':', '=']));
            let split =
                parts.find(|(word, unit)| is_word(word) && is_unit(unit)).map(|(_, unit)| unit.trim().to_owned());
            split.or_else(|| cells.iter().filter(|c| is_word(c)).find_map(|c| words(c).1))
        };
        beside.or_else(within)
    })
}

/// Whether a text is the first word of a row that sums up others.
pub(super) fn is_summary(text: &str) -> bool {
    let words = words(text).0;
    NAMES.iter().any(|(name, list)| *name == Name::Summary && is_one_of(&words, list))
}

/// Whether a characteristic is an angle by its name, so that a unit of length for the whole table is not its own.
/// `Rectangle` and `Rechtwinkligkeit` are none.
pub(crate) fn is_angle(characteristic: &str) -> bool {
    let name = characteristic.to_lowercase();
    let words: Vec<&str> = name.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).collect();
    // The axes A, B and C of a machine or a frame turn.
    let is_axis = |w: &str| w.ends_with("achse") || is_one_of(w, "axis|axe|eje|asse");
    let turns = |w: &[&str]| {
        matches!(w, [axis, "a" | "b" | "c"] if is_axis(axis))
            || matches!(w, ["a" | "b" | "c", axis] if is_axis(axis))
            || matches!(w, ["rotation", "a" | "b" | "c" | "x" | "y" | "z"])
    };
    let by_name = |w: &&str| {
        w.contains("winkel")
            || is_one_of(
                w,
                "axisa|axisb|axisc|ang|angle|angles|angular|neigung|tilt|inclination|\u{e1}ngulo|angulo|angolo|degree|degrees|grad",
            )
    };
    // The zone of an angularity and the length of a taper are lengths.
    let taper = words.contains(&"taper") && !words.iter().any(|w| is_one_of(w, "length|diameter|position|width|depth"));
    taper || words.iter().any(by_name) || words.windows(2).any(turns)
}

/// Whether a name can mean an angle and a length alike, so that the unit it takes from the table is worth a look.
pub(super) fn may_be_angle(characteristic: &str) -> bool {
    const EITHER: &str =
        "pitch|roll|yaw|phi|psi|theta|alpha|beta|gamma|cone|conicity|slope|helix|orientation|rotation|rot|rotx|roty|rotz|\
                          taper|rx|ry|steigung|kegel|drehung|\u{3c6}|\u{3b1}|\u{3b2}|\u{3b3}|\u{3b8}";
    let name = characteristic.to_lowercase();
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    // `CYL1 A` is a feature with its number and an axis that turns; `Datum A` and `Hole B` are none.
    let axis = matches!(words.as_slice(), [.., feature, "a" | "b" | "c" | "pa" | "rx" | "ry" | "rz"]
        if feature.ends_with(|c: char| c.is_ascii_digit()));
    let either = |w: &&str| is_one_of(w.trim_end_matches(|c: char| c.is_ascii_digit()), EITHER);
    !is_angle(characteristic) && (axis || words.iter().any(either))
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
/// `native`: cells of a workbook, whose numbers have a point whatever a text beside them has. `columns`: an
/// earlier reading of a table with the same headings says which column is what. Everything else, the unit, the
/// decimal mark and whether limits are limits, is judged by this table.
pub(super) fn recognise(
    rows: &[Row],
    delimiter: map::Delimiter,
    native: bool,
    given: Option<&Reading>,
) -> Result<Found> {
    let is_place = |r: &Row| match given {
        Some(reading) => headings_mark(r) == reading.headings,
        None => is_heading_row(&headings(r)),
    };
    let place = rows.iter().take(FIRST_ROWS).position(is_place);
    let Some((before, row)) = place.and_then(|i| Some((i, rows.get(i)?))) else { return Err(not_recognised(rows)) };
    let headings = headings(row);
    let data = rows.get(before + 1..).unwrap_or_default();
    let cells = |column: usize| {
        data.iter().filter_map(move |r| r.cells.get(&column)).map(|c| c.trim()).filter(|c| !c.is_empty())
    };
    let refused = |text: String| Error { code: "headings_unclear", at: row.line.to_string(), column: text };
    let other_value = |chosen: &Heading| {
        let measured = |h: &&Heading| {
            let first = h.words.split(' ').next().unwrap_or_default();
            h.column != chosen.column
                && name(&h.words).is_none()
                && is_one_of(first, "measured|actual|gemessener|gemessene|istwert|messwert")
                && cells(h.column).next().is_some()
                && cells(h.column).all(|c| number(c).is_some())
        };
        headings.iter().find(measured)
    };
    let both = |one: &Heading, other: &Heading, what: &str| {
        refused(format!(
            "\"{}\" and \"{}\" both look like the {what}.\nRename one, or say with --map which one to read",
            one.text, other.text
        ))
    };

    // A cell further to the right than the headings: its row was split at another sign than was meant.
    let width = headings.iter().map(|h| h.column).max().unwrap_or(0);
    // With commas an empty cell counts too: `10,01,,` is one of four headings with a number that was split.
    let outside = |r: &&Row| {
        delimiter == map::Delimiter::Comma && !native && r.width > row.width
            || r.cells.iter().any(|(i, c)| *i > width && !c.trim().is_empty())
    };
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
    // Where the deviations stand that somebody can ask for.
    let mut offered: BTreeMap<Field, usize> = BTreeMap::new();
    let mut result: Option<&Heading> = None;
    let mut parts: Vec<(u8, &Heading)> = Vec::new();
    let mut labels: Vec<&Heading> = Vec::new();
    let (mut feature, mut axis): (Option<&Heading>, Option<&Heading>) = (None, None);
    // What an earlier reading says needs no name.
    for heading in headings.iter().filter(|_| given.is_none()) {
        let field = match name(&heading.words) {
            Some(Name::Is(field)) => field,
            Some(Name::Result) => {
                if let Some(other) = result.replace(heading) {
                    return Err(both(other, heading, "result"));
                }
                continue;
            }
            Some(Name::Part(rank)) => {
                if let Some((_, other)) = parts.iter().find(|(r, _)| *r == rank) {
                    return Err(both(other, heading, "part"));
                }
                parts.push((rank, heading));
                continue;
            }
            Some(Name::Feature) => {
                if let Some(other) = feature.replace(heading) {
                    return Err(both(other, heading, "feature"));
                }
                continue;
            }
            Some(Name::Label) => {
                labels.push(heading);
                continue;
            }
            Some(Name::Axis) => {
                axis = Some(heading);
                continue;
            }
            Some(Name::Extreme) => {
                extremes.push(heading.text.clone());
                continue;
            }
            Some(Name::Tolerance) => {
                tolerances.push(heading.text.clone());
                if let Some(field) = side_of_tolerance(&heading.words) {
                    offered.insert(field, heading.column);
                }
                continue;
            }
            Some(Name::Summary) | None => continue,
        };
        if let Some(other) = columns.insert(field, heading) {
            if matches!(field, Field::Actual | Field::CharacteristicId | Field::CharacteristicName) {
                return Err(both(other, heading, field_text(field)));
            }
            twice.insert(field);
            not_read.extend([other.text.clone(), heading.text.clone()]);
        }
    }
    for field in &twice {
        columns.remove(field);
    }
    parts.sort_by_key(|(rank, _)| *rank);
    let numbered = parts.iter().find(|(_, h)| cells(h.column).next().is_some()).or(parts.first());
    columns.extend(numbered.map(|(_, h)| (Field::PartId, *h)));
    // `Feature` alone names the characteristic. Beside a characteristic or an axis both together do.
    let mut together = None;
    if let Some(feature) = feature {
        let second = columns.get(&Field::CharacteristicName).copied().or(axis);
        together = second.map(|_| feature);
        columns.insert(Field::CharacteristicName, second.unwrap_or(feature));
    }
    // `Name` can also be that of the operator, so only right behind the number of the characteristic.
    if let (Some(id), [label], false) =
        (columns.get(&Field::CharacteristicId), labels.as_slice(), columns.contains_key(&Field::CharacteristicName))
    {
        if label.column == id.column + 1 {
            columns.insert(Field::CharacteristicName, label);
        }
    }
    if let Some(reading) = given {
        let at =
            |i: usize| headings.iter().find(|h| h.column == i).ok_or_else(|| Error::from("reading_headings_missing"));
        for (field, i) in &reading.columns {
            columns.insert(*field, at(*i)?);
        }
        together = reading.feature.map(at).transpose()?;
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

    if let Some(chosen) = columns.get(&Field::Actual).filter(|_| given.is_none()) {
        if let Some(other) = other_value(chosen) {
            return Err(both(chosen, other, field_text(Field::Actual)));
        }
    }

    // The mark of the decimals, from every column that has numbers.
    let numeric = [Field::Actual, Field::Nominal, Field::LowerLimit, Field::UpperLimit];
    let of_numbers: Vec<usize> = columns.iter().filter(|(f, _)| numeric.contains(f)).map(|(_, h)| h.column).collect();
    let mut marked: BTreeMap<char, String> = BTreeMap::new();
    let mut in_texts = BTreeSet::new();
    for (column, row) in of_numbers.iter().flat_map(|c| data.iter().map(move |r| (c, r))) {
        let Some(cell) = row.cells.get(column) else { continue };
        if let Some(Some(mark)) = number(cell) {
            marked.entry(mark).or_insert_with(|| cell.trim().chars().take(30).collect());
            // A number of a workbook has a point whatever its language; a text has the mark that was typed.
            if row.kinds.get(column).is_none_or(|kind| *kind == Kind::Text) {
                in_texts.insert(mark);
            }
        }
    }
    if in_texts.len() > 1 {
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
    let under: Vec<&Heading> =
        [Field::LowerLimit, Field::UpperLimit].iter().filter_map(|f| columns.get(f).copied()).collect();
    let actual = columns.get(&Field::Actual).copied();
    let column_of = |field| columns.get(&field).map(|h| h.column);
    let judged = limits::judge(data.iter().filter(|r| !limits::sums_up(r, &column_of)), &column_of);
    if let limits::Judged::Both(deviation, limit) = judged {
        return Err(refused(limits::both(deviation, limit)));
    }
    let are_deviations = !matches!(judged, limits::Judged::Limits(_));
    let mut unclear = None;
    if are_deviations {
        let names = under.iter().map(|h| h.text.clone());
        match judged {
            limits::Judged::Unclear(line) => unclear = Some((line, names.collect::<Vec<_>>())),
            _ => tolerances.extend(names),
        }
        for (limit, deviation) in
            [(Field::LowerLimit, Field::LowerDeviation), (Field::UpperLimit, Field::UpperDeviation)]
        {
            offered.extend(columns.get(&limit).map(|h| (deviation, h.column)));
        }
        columns.remove(&Field::LowerLimit);
        columns.remove(&Field::UpperLimit);
    }

    // The unit in the headings, above them, or in both and in a column: all have to say the same.
    let mut unit: Option<(String, String)> = None;
    let of_headings = columns.iter().filter(|(f, _)| numeric.contains(f));
    let of_headings = of_headings.filter_map(|(_, h)| Some((h.unit.clone()?, format!("\"{}\"", h.text))));
    let named: Vec<(usize, String)> =
        rows.iter().take(before).filter_map(|r| Some((r.line, unit_above(std::slice::from_ref(r))?))).collect();
    // `Units: mm` and `Units: deg` go together.
    let named: Vec<(usize, String)> = named.into_iter().filter(|(_, unit)| canonical(unit).1).collect();
    if let [(first, unit), more @ ..] = named.as_slice() {
        if let Some((line, other)) = more.iter().find(|(_, other)| !same_unit(unit, other)) {
            return Err(refused(format!(
                "line {first} names the unit {unit} and line {line} the unit {other}.\nLeave the right one in the file"
            )));
        }
    }
    let above = named.into_iter().map(|(_, unit)| unit).next();
    let above = above
        .or_else(|| unit_above(rows.get(..before).unwrap_or_default()))
        .map(|u| (u, "the lines above the table".to_owned()));
    let stated = above.is_some() || actual.is_some_and(|h| h.unit.is_some());
    for (found, place) in of_headings.chain(above) {
        if let Some((known, first)) = &unit {
            if canonical(known) != canonical(&found) {
                return Err(refused(format!(
                    "{first} and {place} name different units, {known} and {found}.\nSay with --map what to read"
                )));
            }
            continue;
        }
        unit = Some((found, place));
    }
    let column = columns.get(&Field::Unit).copied();
    if let (Some((known, place)), Some(column)) = (unit.as_ref().filter(|(_, place)| place.starts_with('"')), column) {
        // An angle or a force has a unit of its own beside lengths in mm.
        let known_unit = canonical(known);
        let another = |c: &&str| canonical(c).1 && known_unit.1 && canonical(c) != known_unit;
        if let Some(other) = cells(column.column).find(another) {
            let other: String = other.chars().take(30).collect();
            return Err(refused(format!(
                "{place} names the unit {known}, and the column \"{}\" has {other}.\nCorrect the one that is wrong",
                column.text
            )));
        }
    }
    // That of a limit alone is not the one of a value whose row names none.
    let unit = unit.filter(|_| stated);

    let mut whole = None;
    // `Bore,10,01` below Characteristic, Part and Actual: the part can be the whole number.
    if let (map::Delimiter::Comma, true, Some(actual)) = (delimiter, marked.is_empty(), actual) {
        let digits = |c: &str| {
            let whole = measure(c).0.trim_start_matches(['+', '-']);
            !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_digit())
        };
        let named = [Field::CharacteristicId, Field::CharacteristicName];
        let is_name = |h: &Heading| {
            named.iter().any(|f| columns.get(f).is_some_and(|n| n.column == h.column))
                || together.is_some_and(|f| f.column == h.column)
        };
        let before =
            headings.iter().find(|h| h.column + 1 == actual.column && !is_name(h) && !of_numbers.contains(&h.column));
        let all = |h: &Heading| cells(h.column).next().is_some() && cells(h.column).all(digits);
        // `01` is written behind a comma. `45` or `12` is an ordinary value too.
        let split = |c: &str| measure(c).0.len() > 1 && measure(c).0.starts_with('0');
        let signed = |c: &str| c.trim().starts_with(['+', '-']);
        let before = before.filter(|h| !native && all(h) && all(actual));
        if let Some(before) = before.filter(|h| !cells(actual.column).any(split) && !cells(h.column).any(signed)) {
            let example =
                (cells(before.column).next().unwrap_or_default(), cells(actual.column).next().unwrap_or_default());
            whole = Some(format!(
                "no number has a decimal point. If {},{} is one number with a decimal comma, this table is read wrongly: \
                 export it with semicolons",
                example.0.chars().take(20).collect::<String>(),
                example.1.chars().take(20).collect::<String>()
            ));
        } else if let Some(before) = before {
            return Err(refused(format!(
                "no number has a decimal point, and \"{}\" in front of \"{}\" has only digits: together they can be one \
                 number with a decimal comma.\nExport the table with semicolons between the columns, or write the \
                 numbers with a point, such as 10.0",
                before.text, actual.text
            )));
        }
    }

    // `10,01` in a table with commas and an empty last cell that is not written has as many cells as headings.
    if delimiter == map::Delimiter::Comma && marked.is_empty() {
        let digits = |c: &str| c.bytes().all(|b| b.is_ascii_digit());
        let behind = headings.iter().filter(|h| h.column > 0 && of_numbers.contains(&(h.column - 1)));
        let mut decimals = behind.filter(|h| cells(h.column).next().is_some() && cells(h.column).all(digits));
        if let Some(next) = decimals.next() {
            return Err(refused(format!(
                "no number has a decimal point, and \"{}\" behind a column of numbers has only digits: they can be the \
                 decimals of the number before it.\nExport the table with semicolons between the columns, or write the \
                 numbers with a point, such as 10.0",
                next.text
            )));
        }
    }

    // In pieces, because one detail of an answer holds 256 characters.
    let mut said = Vec::new();
    let mut line = format!("headings in line {}", row.line);
    let mut pieces: Vec<String> =
        columns.iter().map(|(field, h)| format!("\"{}\" as {}", h.text, field_text(*field))).collect();
    if let (Some(feature), Some(second)) = (together, columns.get(&Field::CharacteristicName)) {
        pieces.push(format!("\"{}\" and \"{}\" together name the characteristic", feature.text, second.text));
    }
    pieces.extend(unit.as_ref().map(|(unit, place)| format!("the unit {unit} from {place}")));
    pieces.extend(marked.iter().filter(|(mark, _)| **mark == ',' || !comma).map(|(mark, example)| {
        let named = if *mark == ',' { "comma" } else { "point" };
        // `1.234` alone can also be one thousand two hundred and thirty-four.
        let mut all = of_numbers.iter().flat_map(|c| cells(*c)).filter(|c| c.contains(*mark)).peekable();
        let note = if all.peek().is_some() && all.all(|c| thousands(measure(c).0, *mark)) {
            ", not a number of thousands"
        } else {
            ""
        };
        format!("decimal {named}, so {example} is {}{note}", example.replace(',', "."))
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
    said.extend(whole.map(|text| ("comma_unclear", text)));
    let mut say = |code, names: Vec<String>, why: &str| {
        for some in names.get(..names.len().min(NAMED)).unwrap_or_default().chunks(4) {
            said.push((code, format!("{}: {why}", quoted(some.iter().map(|n| n.chars().take(25).collect())))));
        }
    };
    let offer: Vec<String> = offered.iter().map(|(field, i)| format!("{}={}", field.as_str(), i + 1)).collect();
    let offer = if offer.is_empty() || !columns.contains_key(&Field::Nominal) {
        String::new()
    } else {
        format!(", or import with the reading below and `,{}` at its end", offer.join(","))
    };
    let why = format!(
        "allowed deviations, not limits, so not read. For results with limits write Lower limit and Upper limit with \
         the limits themselves{offer}"
    );
    say("tolerances_not_read", tolerances, &why);
    if let Some((line, names)) = unclear {
        let why = format!(
            "limits or allowed deviations, which the numbers do not show, for example in line {line}, so not read. \
             Write the limits themselves, with the nominals beside them, or, if they are limits, name their columns in the reading and add `,limits_are=sizes`"
        );
        say("tolerances_not_read", names, &why);
    }
    say(
        "columns_unclear",
        extremes,
        "limits or measured values, so not read. Limits are read under Lower limit and Upper limit",
    );
    say("columns_unclear", not_read.into_iter().collect(), "several columns for the same, so none of them is read");
    let above = rows.iter().take(before).filter(|r| r.cells.values().any(|c| !c.trim().is_empty())).count();
    // `All dimensions in inches unless noted` is no unit that can be read, and not to be passed over.
    let named = rows.iter().take(before).filter(|r| unit_in(r).is_none());
    let named = named.flat_map(|r| r.cells.values().map(move |c| (r.line, c.trim())));
    for (line, text) in named.filter(|(_, c)| !lengths_in(c).is_empty()).take(5) {
        let text: String = text.chars().take(120).collect();
        said.push((
            "lines_not_read",
            format!("\"{text}\" in line {line} names a unit and is not read. Check the unit"),
        ));
    }
    if above > 0 {
        said.push(("lines_not_read", format!("{above} above the headings in line {}", row.line)));
    }
    let parts = columns.get(&Field::PartId).is_some_and(|h| cells(h.column).next().is_some());
    let places = columns.iter().map(|(field, heading)| (*field, heading.column)).collect();
    let map = column_map(&places, delimiter, comma, parts)?;
    let decimal = match (comma, marked.is_empty()) {
        (true, _) => Some(map::DecimalMark::Comma),
        (false, false) => Some(map::DecimalMark::Point),
        (false, true) => None,
    };
    let (unit, feature) = (unit.map(|(unit, _)| unit), together.map(|h| h.column));
    Ok(Found { map, before, unit, decimal, feature, said })
}

fn object<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub(super) fn column_map(
    columns: &BTreeMap<Field, usize>,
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
    let column = |(field, column): (&Field, &usize)| {
        object([
            ("field", text(field.as_str())),
            ("index", Num(*column as f64)),
            // A part that stands only in the first row of its block would be lost for the others.
            ("required", Bool(*field == Field::Actual || *field == Field::PartId && parts)),
        ])
    };
    let whole = object([
        ("schema", text(map::SCHEMA)),
        ("id", text("headings")),
        ("version", text("1.0.0")),
        ("layout", text("long")),
        ("dialect", dialect),
        ("columns", Arr(columns.iter().map(column).collect())),
    ]);
    let bytes = fid_canon::to_canonical_bytes(&whole).map_err(|_| Error::from("headings_unclear"))?;
    map::load_user_map_bytes(&bytes).map_err(|e| Error::malformed(1, e.reason().unwrap_or(e.code())))
}
