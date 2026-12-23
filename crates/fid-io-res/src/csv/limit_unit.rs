//! In which unit the limits and the nominals of a table are (REQ-IO.RES.CSV.IN-031 and 037).
//!
//! Nobody interprets a heading. It states a unit only in plain forms, `USL [mm]`, `USL (mm)`, `USL in mm`, `USL mm`,
//! `USL_mm` and `USL-mm`, behind a name that is known as a whole; or it is such a name alone. Of every other one, such
//! as `USL (max)`, `USL ±0.1` or `USL mm*100`, the unit is not known, and the caller has to say it.

use super::headings::{canonical, is_plain_name, unit_as_read};
use super::map::Field;
use super::r#in::is_unit;
use super::units::{goes, is_known_unit, is_size, same, says_none, Goes, Known};
use std::collections::{BTreeMap, BTreeSet};

/// The word by which the caller says that each row states the unit of its limits too.
pub(crate) const ROW: &str = "row";

/// The unit of the limits is not known, or that of the values.
const LIMITS: &str = "limit_unit_unknown";
pub(super) const VALUES: &str = "value_unit_unknown";
/// A number of a row is in another unit than the row.
pub(super) const ANOTHER: &str = "unit_not_of_heading";

/// What a heading of numbers says of their unit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Says {
    Unit(String),
    /// Only what the numbers are.
    Name,
    /// Something else, which nobody interprets.
    Other,
}

/// A unit in the spellings that the cells of a table have too. `M` and `NM` can be something else, and a micrometer is
/// an instrument.
fn stated(text: &str) -> Option<String> {
    let text = text.trim();
    let sure = is_unit(text) && !matches!(text, "M" | "NM" | "Nm" | "nM");
    let sure = sure && !matches!(text.to_lowercase().trim_end_matches(['s', '.']), "micrometer" | "mikrometer");
    sure.then(|| unit_as_read(text).unwrap_or_else(|| text.to_owned()))
}

fn says(heading: &str) -> Says {
    let heading = heading.trim();
    if heading.is_empty() || is_plain_name(heading) {
        return Says::Name;
    }
    let bracket = [('[', ']'), ('(', ')')].iter().find_map(|(a, b)| heading.strip_suffix(*b)?.rsplit_once(*a));
    let (name, unit) = match bracket {
        Some(parts) => parts,
        None => {
            let Some(parts) = heading.rsplit_once([' ', '_', '-']) else { return Says::Other };
            // `Actual in mm`. An inch at the end has no such word before it.
            let (name, unit) = parts;
            let name = name.trim_end();
            let cut = name.len().checked_sub(3).and_then(|at| name.split_at_checked(at));
            let shorter = cut.filter(|(_, end)| matches!(end.to_lowercase().as_str(), " in" | "_in"));
            (shorter.map_or(name, |(name, _)| name), unit)
        }
    };
    match stated(unit) {
        Some(unit) if is_plain_name(name) => Says::Unit(unit),
        _ => Says::Other,
    }
}

/// The unit of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Value<'a> {
    Unit(&'a str),
    /// The file says that there is none, with `-` or `none`.
    None,
    /// Nothing says anything of it.
    Silent,
}

/// What is said of the units of a row.
pub(super) struct RowSays<'a> {
    pub value: Value<'a>,
    /// The unit stands for every number of the row: in a column of units, above the table, or the caller gave it.
    pub of_all: bool,
    /// The caller gave it for a row that states none, or gives the one that the row states.
    pub given: bool,
    /// The units that stand beside the numbers of the row in their own cells.
    pub own: &'a BTreeMap<Field, String>,
    /// The rows of the table are in several units, one of which can be none.
    pub several: bool,
    /// What names a unit in the row and is not read.
    pub beside: &'a [Mention],
}

/// The headings of the numbers that are read, with what the caller says of the limits.
pub(super) struct Headings<'a> {
    all: Vec<(Field, String, Says)>,
    /// The units in the headings that nobody interprets.
    odd: Mentions,
    /// What the caller says of the limits. One that was said of an earlier table does not hold where the file itself
    /// says something else beside its headings.
    word: Option<&'a str>,
    /// It was said of an earlier table with these headings.
    remembered: bool,
    /// What else in the file names a unit.
    beside: Mentions,
}

/// What the numbers of a row are to each other.
pub(super) enum Judged {
    Well,
    /// In units that are known and not the same, with the reason.
    Not(String),
    /// Somebody has to say a unit.
    Ask(Ask),
}

/// What of the units of a row is not known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Ask {
    /// Headings that nobody interprets.
    odd: Vec<String>,
    /// Those of numbers of which nothing says the unit.
    bare: Vec<String>,
    /// The unit of limits or nominals, beside a value of which nothing says it.
    beside_unit: Option<String>,
    /// The row has no unit, and others do.
    empty: bool,
    /// What names another unit.
    beside: Option<String>,
}

impl Ask {
    /// Whether it is only the unit of this row, so that the others can be read without it.
    pub(super) fn is_of_row(&self) -> bool {
        self.odd.is_empty() && self.bare.is_empty()
    }
}

/// Everything that is asked about a table, so that a person answers once.
#[derive(Default)]
pub(super) struct Asked {
    odd: Vec<String>,
    bare: Vec<String>,
    /// The units of the limits beside values without one, with the first line and the number of the rows.
    limits: Vec<(String, usize, usize)>,
    beside: Option<String>,
    empty: Option<(usize, usize)>,
    /// Those of the values whose limits are asked about.
    values: BTreeSet<String>,
}

const NAMED: usize = 6;

fn listed(names: &[String]) -> String {
    let more = if names.len() > NAMED { " and others" } else { "" };
    let names: Vec<String> = names.iter().take(NAMED).map(|name| format!("{name:?}")).collect();
    format!("{}{more}", names.join(", "))
}

fn rows(line: usize, n: usize) -> String {
    match n {
        1 => format!("line {line}"),
        _ => format!("line {line} and {} more", n - 1),
    }
}

impl Asked {
    pub(super) fn add(&mut self, ask: &Ask, line: usize, unit: Option<&str>) {
        for (all, some) in [(&mut self.odd, &ask.odd), (&mut self.bare, &ask.bare)] {
            for name in some {
                if !all.contains(name) && all.len() <= NAMED {
                    all.push(name.clone());
                }
            }
        }
        if !ask.is_of_row() && self.values.len() < 2 {
            self.values.insert(unit.map(canonical_name).unwrap_or_default());
        }
        if let Some(unit) = &ask.beside_unit {
            let has_room = self.limits.len() < NAMED;
            match self.limits.iter_mut().find(|(known, ..)| known == unit) {
                Some((_, _, n)) => *n += 1,
                None if has_room => self.limits.push((unit.clone(), line, 1)),
                None => {}
            }
        }
        self.beside = self.beside.take().or_else(|| ask.beside.clone());
        if ask.empty {
            self.empty.get_or_insert((line, 0)).1 += 1;
        }
    }

    /// The code and the text with the words that answer all of it. `units`: those that the rows and the headings of
    /// the table name, `can_give`: whether the caller can give one for the rows without.
    pub(super) fn refusal(&self, units: &BTreeSet<String>, can_give: bool) -> Option<(&'static str, String)> {
        let only = units.first().filter(|_| units.len() == 1);
        let mut why = Vec::new();
        if !self.odd.is_empty() {
            let these = if self.odd.len() == 1 { "The heading" } else { "The headings" };
            let say = if self.odd.len() == 1 { "does not say" } else { "do not say" };
            why.push(format!("{these} {} {say} plainly in which unit the numbers are.", listed(&self.odd)));
        }
        if !self.bare.is_empty() {
            let names = listed(&self.bare);
            why.push(match (&self.beside, only) {
                (Some(beside), _) => format!(
                    "The unit of the numbers under {names} is not certain, because {beside}. If they are in the unit of \
                     their row all the same, say --limit-unit row."
                ),
                (None, Some(unit)) => format!(
                    "The only unit in this file is {0}, and nothing says whether the numbers under {names} are in {0} \
                     as well.",
                    shown(unit)
                ),
                (None, None) => format!("Nothing says the unit of the numbers under {names}."),
            });
        }
        for (unit, line, n) in &self.limits {
            why.push(format!(
                "Limits or nominals are in {}, and nothing says the unit of the value ({}).",
                shown(unit),
                rows(*line, *n)
            ));
        }
        if let Some((line, n)) = self.empty {
            why.push(format!(
                "Rows name no unit, and other rows or headings of the table do ({}). Write it into them, or a - if there \
                 is none.",
                rows(line, n)
            ));
        }
        if why.is_empty() {
            return None;
        }
        if let Some(beside) = self.beside.as_ref().filter(|_| self.bare.is_empty()) {
            why.push(format!(
                "The unit of the limits is not certain, because {beside}. If they are in the unit of their row all the \
                 same, say --limit-unit row."
            ));
        }
        let of_limits = !self.odd.is_empty() || !self.bare.is_empty();
        // The words that are right in most tables. A person decides, so the reason stands before them.
        let mut words = Vec::new();
        if of_limits {
            let one = self.values.first().filter(|unit| self.values.len() == 1 && is_size(unit));
            words.push(format!("--limit-unit {}", one.map_or(ROW, String::as_str)));
        }
        let of_rows = !self.limits.is_empty() || self.empty.is_some();
        let unit = match self.limits.as_slice() {
            [(unit, ..)] => Some(unit),
            [] => only,
            _ => None,
        };
        let unit = unit.and_then(|unit| can_be_given(unit)).filter(|_| can_give);
        // One unit for all of them, or none can be proposed; and nothing where the file says something else.
        let known = (!of_rows || unit.is_some()) && self.beside.is_none();
        words.extend(unit.filter(|_| of_rows).map(|unit| format!("--unit {unit}")));
        let code = if of_limits { LIMITS } else { VALUES };
        let say = if known { format!("\n{SAY}{}", words.join(" ")) } else { String::new() };
        Some((code, format!("{}{say}", why.join("\n"))))
    }
}

/// `MM` and `Millimeter` are mm.
fn canonical_name(unit: &str) -> String {
    let (name, is_length) = canonical(unit);
    if is_length {
        name
    } else {
        cut(unit)
    }
}

const WAY_OUT: &str = "Write the values, the nominals and the limits in one unit in the file, or let the map read columns that are in one.";
/// Between the reason of a refusal and the word that answers it.
pub const SAY: &str = "Say it with ";

fn cut(text: &str) -> String {
    text.trim().chars().take(30).collect()
}

fn is_limit(field: Field) -> bool {
    matches!(
        field,
        Field::LowerLimit | Field::UpperLimit | Field::LowerDeviation | Field::UpperDeviation | Field::Nominal
    )
}

/// A unit that stands somewhere in the file beside the headings and the column of units. It matters only for a row
/// whose unit measures the same in another size, so it is looked for widely: nothing is taken from it.
#[derive(Debug, Clone)]
pub(super) struct Mention {
    unit: Option<Known>,
    /// One letter can be anything where nothing else names a unit.
    plain: bool,
    /// Where it stands.
    place: String,
}

impl Mention {
    pub(super) fn new(unit: &str, place: &str) -> Self {
        Mention {
            unit: Known::read(unit),
            plain: is_unit(unit) || unit.trim().chars().count() > 1,
            place: format!("{place} names {}", shown(&canonical_name(unit))),
        }
    }

    fn against(&self, value: Value<'_>, unit: Option<&Known>) -> bool {
        match (value, &self.unit) {
            (Value::None, _) => false,
            // Too many to look at.
            (_, None) => true,
            (Value::Silent, _) => self.plain,
            (Value::Unit(_), Some(own)) => unit.is_some_and(|unit| own.differs(unit)),
        }
    }
}

/// Units beside the headings that are kept: each once.
const MOST: usize = 100;

/// The units beside the headings, each with the first place where it stands.
#[derive(Debug, Default)]
pub(super) struct Mentions(Vec<Mention>, BTreeSet<String>);

/// Texts that are remembered, so that a remark that stands in every row is read once.
const TEXTS: usize = 2000;

impl Mentions {
    pub(super) fn add(&mut self, text: &str, place: impl Fn() -> String) {
        if self.1.contains(text) {
            return;
        }
        if self.1.len() < TEXTS && text.len() < 400 {
            self.1.insert(text.to_owned());
        }
        for unit in named_in(text) {
            let Some(known) = Known::read(&unit).filter(|_| self.0.len() <= MOST) else { continue };
            if self.0.iter().any(|m| m.unit.as_ref().is_some_and(|other| other.is(&known))) {
                continue;
            }
            self.0.push(if self.0.len() == MOST {
                Mention { unit: None, plain: true, place: "the file names more than a hundred units".to_owned() }
            } else {
                Mention::new(&unit, &place())
            });
        }
    }
}

/// `3 mm` in a cell is a measurement, `1/100 mm` a unit.
pub(super) fn is_unit_cell(cell: &str) -> bool {
    let cell = cell.trim();
    (cell.starts_with("1/") || !cell.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | ',')))
        && is_size(cell)
}

/// The units that a text names, in any place of it: `Limits: um`, `Limits [um] abs`, `limits in um`, `Limits kN`.
/// `Probe: 3 mm` says how large something is.
fn named_in(text: &str) -> Vec<String> {
    // Words of English and German, and names of one letter.
    let word =
        |w: &str| w.chars().count() < 2 || matches!(w.to_lowercase().as_str(), "in" | "um" | "min" | "pa" | "st");
    let mut found = Vec::new();
    // Most cells are numbers or empty.
    if !text.contains(|c: char| c.is_alphabetic() || "\u{b0}%\"'\u{2032}\u{2033}\u{2030}".contains(c)) {
        return found;
    }
    // In `Deckel_in_Vorrichtung` a word is a word as in `Deckel in Vorrichtung`.
    let text: String = text.chars().take(400).map(|c| if c == '_' { ' ' } else { c }).collect();
    for part in text.split([':', '=', ',', ';', '(', ')', '[', ']', '{', '}', '|', '<', '>', '\'']) {
        let part = part.trim().trim_end_matches('.');
        if is_size(part) && !part.starts_with(|c: char| c.is_ascii_digit()) {
            found.push(part.to_owned());
            continue;
        }
        let words: Vec<&str> = part.split_whitespace().collect();
        for (i, one) in words.iter().enumerate() {
            let one = one.trim_matches(['.', '!', '?', '*']);
            let before = i.checked_sub(1).and_then(|i| words.get(i)).copied().unwrap_or_default();
            // `3 mm`, and `0.9 + L/350 um`.
            let number = is_number(before);
            if is_part(one) {
                // `Hundertstel` counts a length, whose name is often left out.
                let next = words.get(i + 1).copied().unwrap_or_default();
                let named = [format!("{one} {next}"), format!("{one} mm")].into_iter().find(|text| is_size(text));
                found.extend(named);
                continue;
            }
            // `1/100 mm` is a unit of its own.
            let counted = format!("{before} {one}");
            if number {
                found.extend((before.starts_with("1/") && is_size(&counted)).then_some(counted));
            } else if is_size(one) && !one.contains(|c: char| c.is_ascii_digit()) {
                let last = i + 1 == words.len() && i > 0;
                found.extend((!word(one) || last || before.eq_ignore_ascii_case("in")).then(|| one.to_owned()));
            }
        }
    }
    found
}

/// `3`, `-0.02`, `\u{d8}3`, `R5`, `L/350`, but not the name `USL2`.
fn is_number(word: &str) -> bool {
    let last = word.rsplit(['/', '*', '+', '(', '=']).next().unwrap_or_default();
    let last = last.trim_start_matches(['-', '.', ',', '\u{b1}', '\u{2212}']);
    let mut chars = last.chars();
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    digit(chars.next()) || digit(chars.next())
}

fn is_part(word: &str) -> bool {
    let word = word.to_lowercase();
    matches!(
        word.strip_suffix('s').unwrap_or(&word),
        "hundertstel" | "tausendstel" | "zehntel" | "hundredth" | "thousandth"
    )
}

/// The unit as a person reads it in a sentence.
fn shown(unit: &str) -> &str {
    if unit == "in" {
        "inch"
    } else {
        unit
    }
}

/// The units that a caller can give for the rows without one, by the schema of the command.
fn can_be_given(unit: &str) -> Option<&str> {
    match unit {
        "mil" => Some("thou"),
        "m" | "cm" | "mm" | "um" | "nm" | "in" | "ft" | "thou" => Some(unit),
        _ => None,
    }
}

impl<'a> Headings<'a> {
    /// `columns`: also those without a heading, with an empty one and a name to show.
    pub(super) fn new<'b>(
        columns: impl Iterator<Item = (Field, &'b str, String)>,
        word: Option<&'a str>,
        beside: Mentions,
        remembered: bool,
    ) -> Self {
        // A deviation is read and not kept, so its unit is that of nothing.
        let kept = columns.filter(|(field, ..)| *field != Field::Deviation);
        let mut odd = Mentions::default();
        let one = |(field, text, shown): (Field, &str, String)| {
            let (shown, says) = (shown.trim().chars().take(60).collect::<String>(), says(text));
            if says == Says::Other {
                odd.add(text, || format!("the heading {shown:?}"));
            }
            (field, shown, says)
        };
        let all = kept.map(one).collect();
        Headings { all, odd, word, remembered, beside }
    }

    /// The unit that the caller gives for the limits. `None` too if each row states it.
    fn given(&self) -> Option<&'a str> {
        self.word.filter(|word| !word.eq_ignore_ascii_case(ROW))
    }

    /// What the caller says of the limits and is no unit.
    pub(super) fn wrong_word(&self) -> Option<String> {
        let given = self.given().filter(|given| !is_known_unit(given) || says_none(given))?;
        Some(format!("{:?} is no unit that is known", cut(given)))
    }

    fn units(&self) -> impl Iterator<Item = (Field, &str, &str)> {
        self.all.iter().filter_map(|(field, shown, says)| match says {
            Says::Unit(unit) => Some((*field, shown.as_str(), unit.as_str())),
            _ => None,
        })
    }

    /// Two headings with different units, or one that is not in the unit that the caller says.
    pub(super) fn contradiction(&self) -> Option<String> {
        if let Some(word) = self.given() {
            let other = self.units().find(|(field, _, unit)| *field != Field::Actual && !same(unit, word));
            if let Some((_, shown, unit)) = other {
                return Some(format!("{shown:?} names the unit {unit}, and {} was given for the limits.", cut(word)));
            }
        }
        let (_, first, a) = self.units().next()?;
        let (_, second, b) = self.units().find(|(_, _, b)| !same(a, b))?;
        Some(format!("{first:?} and {second:?} name different units, {a} and {b}. {WAY_OUT}"))
    }

    /// The units that the headings name.
    pub(super) fn named(&self) -> impl Iterator<Item = String> + '_ {
        self.units().map(|(_, _, unit)| canonical_name(unit))
    }

    /// The unit in the heading of the measured values.
    pub(super) fn of_values(&self) -> Option<String> {
        self.units().find(|(field, ..)| *field == Field::Actual).map(|(_, _, unit)| unit.to_owned())
    }

    /// A heading with another unit than the one that the caller gives for the rows without one.
    pub(super) fn against_given(&self, given: &str) -> Option<String> {
        let (_, shown, unit) = self.units().find(|(_, _, unit)| !same(unit, given))?;
        let given = cut(given);
        Some(format!(
            "{shown:?} names the unit {unit}, and {given} was given.\nLeave out the unit, or correct the heading."
        ))
    }

    /// Whether the numbers of a row can be held against each other. `has`: the fields that the row has numbers of.
    /// They can if each is in a unit that is known and the same, or if nothing in the file names any.
    pub(super) fn judge(&self, row: &RowSays<'_>, has: impl Fn(Field) -> bool) -> Judged {
        let not = |shown: &str, named: &str, unit: &str| {
            let unit = cut(unit);
            Judged::Not(format!("{shown:?} names the unit {named}, and the unit of the row is {unit}. {WAY_OUT}"))
        };
        let of_value = self.all.iter().find(|(field, ..)| *field == Field::Actual);
        if let (Some((_, shown, Says::Unit(named))), Value::Unit(unit)) = (of_value, row.value) {
            if goes(named, unit) == Goes::Not {
                return not(shown, named, unit);
            }
        }
        let numbers = || self.all.iter().filter(|(field, ..)| is_limit(*field) && has(*field));
        if let (Some(own), Value::Unit(unit), true) = (row.own.get(&Field::Actual), row.value, numbers().count() > 0) {
            if !same(own, unit) {
                return not("the cell of the value", own, unit);
            }
        }
        let of_row = if let Value::Unit(unit) = row.value { Known::read(unit) } else { None };
        let is_other = |mention: &&Mention| mention.against(row.value, of_row.as_ref());
        // Of a heading that nobody interprets only a unit in another size is held against the caller.
        let odd = self.odd.0.iter().filter(|_| of_row.is_some()).find(is_other);
        let conflict = self.beside.0.iter().chain(row.beside).find(is_other).or(odd);
        // What was said of an earlier table does not hold where this file names another unit.
        let of_word = |word: &str| {
            Known::read(word)
                .is_some_and(|word| self.odd.0.iter().any(|m| m.unit.as_ref().is_some_and(|m| m.differs(&word))))
        };
        let holds = |word: &&str| !self.remembered || conflict.is_none() && !of_word(word);
        let word = self.word.map(|word| if word.eq_ignore_ascii_case(ROW) { ROW } else { word }).filter(holds);
        let given = word.filter(|word| *word != ROW);
        let nobody = word.is_none() && (!row.given || conflict.is_some());
        let empty = row.value == Value::Silent && row.several;
        let mut ask = Ask::default();
        for (field, shown, says) in numbers() {
            let mut is_odd = false;
            let limit = match (row.own.get(field), given, says) {
                (Some(own), _, _) => Some((own.as_str(), false)),
                (_, Some(word), _) => Some((word, true)),
                (_, _, Says::Unit(unit)) => Some((unit.as_str(), false)),
                (_, _, Says::Other) if nobody => {
                    ask.odd.push(shown.clone());
                    ask.beside = conflict.map(|mention| mention.place.clone());
                    is_odd = true;
                    None
                }
                _ => None,
            };
            if let Some((_, value, Says::Other)) = of_value.filter(|_| nobody) {
                ask.odd.push(value.clone());
                ask.beside = conflict.map(|mention| mention.place.clone());
                is_odd = true;
            }
            match (limit, row.value) {
                (Some((unit, _)), Value::Silent) => ask.beside_unit = Some(canonical_name(unit)),
                (Some((unit, true)), value) => {
                    let of_row = if let Value::Unit(of_row) = value { of_row } else { "none" };
                    if !same(unit, of_row) {
                        let (unit, of_row) = (cut(unit), cut(of_row));
                        return Judged::Not(format!(
                            "{unit} was given for the limits, and the unit of the row is {of_row}. Nothing is converted.\n\
                             If every row has its limits in the unit of its value, say --limit-unit row."
                        ));
                    }
                }
                (Some((unit, false)), Value::Unit(of_row)) if row.own.contains_key(field) && !same(unit, of_row) => {
                    return not(shown, unit, of_row);
                }
                (Some((unit, false)), Value::Unit(of_row)) if goes(unit, of_row) == Goes::Not => {
                    return not(shown, unit, of_row);
                }
                (Some(_), _) => {}
                (None, _) if empty && (is_odd || !nobody || conflict.is_some()) => {
                    ask.empty = true;
                    ask.beside = conflict.map(|mention| mention.place.clone());
                }
                (None, _) if !nobody || is_odd => {}
                (None, _) if conflict.is_some() => {
                    ask.bare.push(shown.clone());
                    ask.beside = conflict.map(|mention| mention.place.clone());
                }
                (None, Value::Unit(_)) if !row.of_all => ask.bare.push(shown.clone()),
                // Another row has a unit, and this one says nothing.
                (None, Value::Silent) if row.several || self.units().next().is_some() => ask.empty = true,
                _ => {}
            }
        }
        if ask == Ask::default() {
            Judged::Well
        } else {
            Judged::Ask(ask)
        }
    }

    /// Headings that say something else than a unit or a name. Their numbers were taken like the others.
    pub(super) fn others(&self) -> Option<String> {
        let others =
            self.all.iter().filter(|(_, _, says)| *says == Says::Other).map(|(_, shown, _)| format!("{shown:?}"));
        let all: Vec<String> = others.collect();
        let more = if all.len() > 3 { format!(" and {} more", all.len() - 3) } else { String::new() };
        let others: Vec<String> = all.into_iter().take(3).collect();
        let text = "not plainly a unit or a name, so the numbers were taken in the unit of their rows. Check it";
        (!others.is_empty()).then(|| format!("{}{more}: {text}", others.join(", ")))
    }

    /// Whether the limits are in the unit of their rows because nothing else is said of them.
    pub(super) fn by_rows(&self) -> bool {
        self.word.is_none() && self.all.iter().any(|(field, _, says)| is_limit(*field) && *says == Says::Name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_heading_states_a_unit_in_plain_forms_only() {
        let mut wrong = Vec::new();
        for (list, unit) in [
            (
                "USL [mm]|USL (mm)|USL mm|USL in mm|USL_mm|USL-mm|Upper limit [MM]|OTG [Millimeter]|Nennma\u{df} [mm]",
                "mm",
            ),
            ("USL [in]|USL in|USL_in|USL (inch)|USL [\"]|USL \"|USL ''", "in"),
            ("USL \u{b5}m|USL [\u{3bc}m]|upper_limit um", "um"),
            ("USL m|USL [m]|USL [meter]", "m"),
            ("USL deg|USL [\u{b0}]", "deg"),
        ] {
            let list = list.split('|').map(|h| (h, says(h)));
            wrong.extend(list.filter(|(_, says)| *says != Says::Unit(unit.to_owned())).map(|x| format!("{x:?}")));
        }
        let names = "USL|Upper limit|upper_limit|Upper spec. limit|Obere Grenze|Max|OTG|Soll|Stage 1 Actual|Obere Toleranzgrenze| ";
        wrong.extend(names.split('|').map(|h| (h, says(h))).filter(|x| x.1 != Says::Name).map(|x| format!("{x:?}")));
        let others = "USL (max)|USL \u{b1}0.1|M8 x 1|S/N|USL mm*100|USL 1/100 mm|USL [1/100 mm]|USL [mm] x100|USL mm/100|\
                      USL/mm|USL.\u{b5}m|USLmm|USL [mm] (inch)|USL [mm|deg]|USL [mm/in]|USL NM|USL [NM]|USL M|\
                      USL [N]|USL (20 \u{b0}C)|USL 100 mm|USL Hundertstel mm|[mm]|mm|mm USL|USL [mm|USL mm]|1000 USL|USL \u{2033}|\
                      USL: mm|USL, mm|USL abs|USL mm abs|USL [spec]|USL\u{200b}|\u{b5}|-|USL -|USL (E-3) mm|USL in in mm";
        let others = others.replace("mm|deg]", "mm;deg]");
        wrong.extend(others.split('|').map(|h| (h, says(h))).filter(|x| x.1 != Says::Other).map(|x| format!("{x:?}")));
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
