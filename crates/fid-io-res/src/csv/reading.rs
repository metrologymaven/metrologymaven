//! How a table is read, as one text that a person can see, change and give back (REQ-IO.RES.CSV.IN-011 to 013).
//!
//! `file=…,headings=…,separator=semicolon,decimal=comma,characteristic=1,actual=4,all=mm`: which column holds
//! what, counted from 1, and for which file. Recognising headings only makes such a text; an import stores by it
//! and by nothing else.

use super::headings::{canonical, column_map, Found};
use super::limit_unit::ROW;
use super::map::{DecimalMark, Delimiter, Field};
use super::r#in::Row;
use super::units::is_known_unit;
use crate::exchange::{Error, Result};
use crate::trans::model::compare::LimitsAre;
use std::collections::BTreeMap;
use std::fmt;

/// Name and version of this form, which the journal keeps with the text.
pub const FORM: (&str, &str) = ("fid.reading", "1.2.0");
/// Hexadecimal digits of a digest in the text.
const DIGITS: usize = 16;
/// Most characters of the text.
const MAX_TEXT: usize = 512;
/// Columns that a reading can name.
const MAX_COLUMN: usize = 16_384;
/// Rows in which the headings are looked for.
pub(super) const FIRST_ROWS: usize = 30;

const KEYS: [(&str, Field); 14] = [
    ("id", Field::CharacteristicId),
    ("characteristic", Field::CharacteristicName),
    ("part", Field::PartId),
    ("nominal", Field::Nominal),
    ("lower", Field::LowerLimit),
    ("upper", Field::UpperLimit),
    ("lower_deviation", Field::LowerDeviation),
    ("upper_deviation", Field::UpperDeviation),
    ("actual", Field::Actual),
    ("deviation", Field::Deviation),
    ("unit", Field::Unit),
    ("status", Field::Status),
    ("time", Field::TimestampText),
    ("software", Field::SourceSoftware),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// The first digits of the SHA-256 of the file. What the program shows always has them. A person can take
    /// them out: then the reading is for every table with these headings, as a map is.
    pub file: Option<String>,
    /// Those of its headings.
    pub headings: String,
    pub separator: Delimiter,
    /// Absent if no number of the table has one.
    pub decimal: Option<DecimalMark>,
    /// Counted from 0.
    pub columns: BTreeMap<Field, usize>,
    /// The column of the feature, if that of the characteristic only says what of it.
    pub feature: Option<usize>,
    /// The unit of the rows that state none.
    pub all: Option<String>,
    /// The unit that a person gave for the limits and nominals, or `row`: each row has them in the unit of its value.
    pub limits: Option<String>,
    /// What a person says of all limits: `sizes` or `deviations`. A column can say it for each row instead.
    pub limits_are: Option<LimitsAre>,
}

fn short(bytes: &[u8]) -> String {
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(bytes).0);
    digest.hex().get(..DIGITS).unwrap_or_default().to_owned()
}

/// What `file=` says of a file, and of the sheet of a workbook.
pub fn file_mark(bytes: &[u8], sheet: Option<&str>) -> String {
    let file = short(bytes);
    match sheet {
        Some(sheet) => short(format!("{file}\u{1f}{sheet}").as_bytes()),
        None => file,
    }
}

/// What `headings=` says of a row.
pub(super) fn headings_mark(row: &Row) -> String {
    marked(row.cells.iter().map(|(i, cell)| (*i, cell.as_str())))
}

/// The same of headings that stand side by side from the first column on.
pub fn headings_of(headings: &[&str]) -> String {
    marked(headings.iter().copied().enumerate())
}

fn marked<'a>(cells: impl Iterator<Item = (usize, &'a str)>) -> String {
    let mut text = String::new();
    for (i, cell) in cells.filter(|(_, c)| !c.trim().is_empty()) {
        text.push_str(&format!("{i}\u{1f}{}\u{1e}", cell.trim().to_lowercase()));
    }
    short(text.as_bytes())
}

fn invalid(why: impl fmt::Display) -> Error {
    Error { code: "reading_invalid", at: String::new(), column: why.to_string() }
}

/// A unit that can stand in the text: the word of the file, or a word in place of a sign.
fn unit(text: &str) -> String {
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphabetic()) {
        return text.to_owned();
    }
    let (unit, _) = canonical(text);
    match unit.as_str() {
        "\u{b0}" => "deg".to_owned(),
        _ => unit,
    }
}

/// What can stand behind `limits=`.
fn is_word_of_limits(word: &str) -> bool {
    word == ROW || !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphabetic()) && is_known_unit(word)
}

impl Reading {
    /// Keeps what a person says of the limits, if it can stand in the text.
    pub fn with_limits(mut self, word: &str) -> Reading {
        let word = if word.eq_ignore_ascii_case(ROW) { ROW.to_owned() } else { unit(word) };
        self.limits = Some(word).filter(|word| is_word_of_limits(word));
        self
    }

    pub(super) fn new(file: String, row: &Row, separator: Delimiter, found: &Found) -> Reading {
        let columns = found.map.columns().iter().filter_map(|c| Some((c.field, c.index? as usize))).collect();
        Reading {
            file: Some(file),
            headings: headings_mark(row),
            separator,
            decimal: found.decimal,
            columns,
            feature: found.feature,
            all: found.unit.as_deref().map(unit),
            limits: None,
            limits_are: None,
        }
    }

    pub fn parse(text: &str) -> Result<Reading> {
        if text.len() > MAX_TEXT {
            return Err(invalid(format!("it has more than {MAX_TEXT} characters")));
        }
        let mut given: BTreeMap<&str, &str> = BTreeMap::new();
        for pair in text.split(',') {
            let (key, value) = pair.split_once('=').ok_or_else(|| invalid(format!("{pair:?} is no key=value")))?;
            let (key, value) = (key.trim(), value.trim());
            if given.insert(key, value).is_some() {
                return Err(invalid(format!("{key:?} stands in it twice")));
            }
        }
        let mark = |key: &str, value: &str| {
            if value.len() == DIGITS && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                Ok(value.to_owned())
            } else {
                Err(invalid(format!("{key} has to be the {DIGITS} digits that the program showed")))
            }
        };
        let file = given.remove("file").map(|value| mark("file", value)).transpose()?;
        let headings = mark("headings", given.remove("headings").unwrap_or_default())?;
        let separator = given.remove("separator").and_then(Delimiter::parse);
        let separator = separator.ok_or_else(|| invalid("separator is semicolon, comma or tab"))?;
        let decimal = match given.remove("decimal") {
            None => None,
            Some("comma") => Some(DecimalMark::Comma),
            Some("point") => Some(DecimalMark::Point),
            Some(_) => return Err(invalid("decimal is comma or point")),
        };
        if separator == Delimiter::Comma && decimal == Some(DecimalMark::Comma) {
            return Err(invalid("a comma cannot stand between the columns and in the numbers"));
        }
        let column = |key: &str, value: &str| {
            let n = value.parse::<usize>().ok().filter(|n| (1..=MAX_COLUMN).contains(n));
            n.map(|n| n - 1).ok_or_else(|| invalid(format!("{key} is the number of a column, counted from 1")))
        };
        let mut columns = BTreeMap::new();
        for (key, field) in KEYS {
            if let Some(value) = given.remove(key) {
                columns.insert(field, column(key, value)?);
            }
        }
        let feature = given.remove("feature").map(|value| column("feature", value)).transpose()?;
        let all = given.remove("all").map(str::to_owned);
        let plain = |u: &str| u.bytes().all(|b| b.is_ascii_alphabetic());
        if all.as_deref().is_some_and(|u| !plain(u) || !super::r#in::is_unit(u)) {
            return Err(invalid("all is a unit, such as mm, in or deg"));
        }
        let limits = given.remove("limits").map(str::to_owned);
        if limits.as_deref().is_some_and(|word| !is_word_of_limits(word)) {
            return Err(invalid("limits is a unit, such as mm, or row"));
        }
        // The number of a column is one of the keys above.
        let limits_are = match given.remove("limits_are") {
            None => None,
            Some(value) if value.bytes().all(|b| b.is_ascii_digit()) => {
                columns.insert(Field::LimitsAre, column("limits_are", value)?);
                None
            }
            Some(word) => {
                Some(LimitsAre::said(word).ok_or_else(|| invalid("limits_are is sizes, deviations or a column"))?)
            }
        };
        if let Some(key) = given.keys().next() {
            let known = KEYS.map(|(key, _)| key).join(", ");
            return Err(invalid(format!("{key:?} is not known; the columns are {known}, limits_are and feature")));
        }
        let reading = Reading { file, headings, separator, decimal, columns, feature, all, limits, limits_are };
        reading.check()?;
        Ok(reading)
    }

    fn check(&self) -> Result<()> {
        let has = |f: Field| self.columns.contains_key(&f);
        if !(has(Field::Actual) || has(Field::Deviation))
            || !has(Field::CharacteristicId) && !has(Field::CharacteristicName)
        {
            return Err(invalid("it needs actual, and characteristic or id"));
        }
        if let Some(why) = super::deviations::contradiction(&has) {
            return Err(invalid(why));
        }
        if let Some(why) = super::deviations::said_twice(self.limits_are, &has) {
            return Err(invalid(why));
        }
        if self.feature.is_some() && !has(Field::CharacteristicName) {
            return Err(invalid("feature needs characteristic beside it"));
        }
        let mut all: Vec<usize> = self.columns.values().copied().chain(self.feature).collect();
        all.sort_unstable();
        if all.windows(2).any(|w| w.first() == w.last()) {
            return Err(invalid("it names one column twice"));
        }
        Ok(())
    }

    /// The same way to read for another file.
    pub fn for_file(&self, file: String) -> Reading {
        Reading { file: Some(file), ..self.clone() }
    }

    /// Whether both read a table in the same way. That one has no number with a decimal mark says nothing.
    pub fn same_way(&self, other: &Reading) -> bool {
        let decimal = self.decimal.or(other.decimal);
        let of = |r: &Reading| Reading { file: None, decimal, ..r.clone() };
        (self.decimal.is_none() || other.decimal.is_none() || self.decimal == other.decimal) && of(self) == of(other)
    }

    /// What another reading of the same headings has otherwise, for a message.
    pub fn other_than(&self, other: &Reading) -> String {
        let parts = |r: &Reading| {
            let text = Reading { file: None, headings: String::new(), ..r.clone() }.to_string();
            text.split(',').skip(1).map(str::to_owned).collect::<Vec<_>>()
        };
        let (mine, theirs) = (parts(self), parts(other));
        let only =
            |a: &[String], b: &[String]| a.iter().filter(|p| !b.contains(p)).cloned().collect::<Vec<_>>().join(", ");
        let shown = |text: String| if text.is_empty() { "nothing else".to_owned() } else { text };
        format!("{} there and {} here", shown(only(&mine, &theirs)), shown(only(&theirs, &mine)))
    }

    /// The table by this reading: nothing in it is recognised.
    pub(super) fn found(&self, rows: &[Row]) -> Result<Found> {
        let place = rows.iter().take(FIRST_ROWS).position(|r| headings_mark(r) == self.headings);
        let (before, row) =
            place.and_then(|i| Some((i, rows.get(i)?))).ok_or(Error::from("reading_headings_missing"))?;
        let beyond = self.columns.values().chain(&self.feature).find(|i| !row.cells.contains_key(i));
        if let Some(i) = beyond {
            return Err(invalid(format!("column {} has no heading in line {}", i + 1, row.line)));
        }
        let data = rows.get(before + 1..).unwrap_or_default();
        let part = self.columns.get(&Field::PartId);
        let parts = part.is_some_and(|i| data.iter().any(|r| r.cells.get(i).is_some_and(|c| !c.trim().is_empty())));
        let comma = self.decimal == Some(DecimalMark::Comma);
        let map = column_map(&self.columns, self.separator, comma, parts)?;
        Ok(Found {
            map,
            before,
            unit: self.all.clone(),
            decimal: self.decimal,
            feature: self.feature,
            said: Vec::new(),
        })
    }
}

impl fmt::Display for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "file={file},")?;
        }
        write!(f, "headings={},separator={}", self.headings, self.separator.as_str())?;
        if let Some(mark) = self.decimal {
            write!(f, ",decimal={}", if mark == DecimalMark::Comma { "comma" } else { "point" })?;
        }
        if let Some(i) = self.feature {
            write!(f, ",feature={}", i + 1)?;
        }
        for (key, field) in KEYS {
            if let Some(i) = self.columns.get(&field) {
                write!(f, ",{key}={}", i + 1)?;
            }
        }
        if let Some(unit) = &self.all {
            write!(f, ",all={unit}")?;
        }
        if let Some(unit) = &self.limits {
            write!(f, ",limits={unit}")?;
        }
        match (self.limits_are, self.columns.get(&Field::LimitsAre)) {
            (Some(word), _) => write!(f, ",limits_are={}", word.as_str()),
            (None, Some(i)) => write!(f, ",limits_are={}", i + 1),
            (None, None) => Ok(()),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const TEXT: &str = "file=0123456789abcdef,headings=fedcba9876543210,separator=semicolon,decimal=comma,\
                        feature=1,characteristic=2,lower=4,upper=5,actual=3,all=mm";

    #[test]
    fn a_reading_is_the_text_that_it_was_read_from() {
        let reading = Reading::parse(TEXT).unwrap();
        assert_eq!(reading.to_string(), TEXT);
        assert_eq!(reading.columns.get(&Field::Actual), Some(&2));
        let spaced = TEXT.replace(',', " , ");
        assert_eq!(Reading::parse(&spaced).unwrap(), reading);
        let any = TEXT.replace("file=0123456789abcdef,", "");
        assert_eq!(Reading::parse(&any).unwrap().file, None);
        assert_eq!(Reading::parse(&any).unwrap().to_string(), any);
        for (word, kept) in [("mm", Some("mm")), ("ROW", Some("row")), ("\u{b5}m", Some("um")), ("N/mm", None)] {
            let with = reading.clone().with_limits(word);
            assert_eq!(with.limits.as_deref(), kept);
            assert_eq!(Reading::parse(&with.to_string()).unwrap(), with);
        }
    }

    #[test]
    fn what_is_no_reading_is_refused_in_words() {
        for (old, new, why) in [
            ("actual=3", "actual=0", "counted from 1"),
            ("actual=3", "actual=99999999999999999999", "counted from 1"),
            (",actual=3", "", "needs actual"),
            ("characteristic=2", "nominal=2", "characteristic or id"),
            ("lower=4", "lower=5", "twice"),
            ("lower=4", "actual=4", "twice"),
            ("lower=4", "limit=4", "not known"),
            ("all=mm", "all=furlong", "is a unit"),
            ("all=mm", "all", "key=value"),
            ("all=mm", "limits=widgets", "or row"),
            ("all=mm", "limits=", "or row"),
            ("semicolon", "comma", "cannot stand between"),
            ("semicolon", "pipe", "separator is"),
            ("file=0", "file=G", "digits"),
        ] {
            let e = Reading::parse(&TEXT.replace(old, new)).unwrap_err();
            assert!(e.code == "reading_invalid" && e.column.contains(why), "{new}: {e:?}");
        }
        assert!(Reading::parse("").is_err() && Reading::parse(&"a=1,".repeat(200)).is_err());
    }

    #[test]
    fn no_decimal_mark_is_no_other_way_to_read() {
        let reading = Reading::parse(TEXT).unwrap();
        let of = |old: &str, new: &str| Reading::parse(&TEXT.replace(old, new)).unwrap();
        assert!(reading.same_way(&of("decimal=comma,", "")) && reading.same_way(&of("file=0", "file=1")));
        assert!(!reading.same_way(&of("comma", "point")) && !reading.same_way(&of("upper=5,", "")));
    }
}
