//! In which unit the limits and the nominals of a table are (REQ-IO.RES.CSV.IN-031 and 037).
//!
//! Nobody interprets a heading. It states a unit only in plain forms, `USL [mm]`, `USL (mm)`, `USL in mm`, `USL mm`,
//! `USL_mm` and `USL-mm`, behind a name that is known as a whole; or it is such a name alone. Of every other one, such
//! as `USL (max)`, `USL ±0.1` or `USL mm*100`, the unit is not known, and the caller has to say it.

use super::headings::{canonical, is_plain_name, lengths_in, unit_above, unit_as_read};
use super::map::Field;
use super::r#in::{is_unit, Row};
use super::units::{goes, is_known_unit, same, says_none, Goes};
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
    /// The rows of the table are in several units.
    pub several: bool,
}

/// The headings of the numbers that are read, with what the caller says of the limits.
pub(super) struct Headings<'a> {
    all: Vec<(Field, String, Says)>,
    /// What the caller says of the limits. One that was said of an earlier table does not hold where the file itself
    /// says something else beside its headings.
    word: Option<&'a str>,
    /// What else in the file names a unit that is not taken for that of every number.
    beside: Option<String>,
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
    beside: Vec<(String, usize, usize)>,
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
            let has_room = self.beside.len() < NAMED;
            match self.beside.iter_mut().find(|(known, ..)| known == unit) {
                Some((_, _, n)) => *n += 1,
                None if has_room => self.beside.push((unit.clone(), line, 1)),
                None => {}
            }
        }
        if ask.empty {
            self.empty.get_or_insert((line, 0)).1 += 1;
        }
    }

    /// The code and the text with the words that answer all of it. `units`: those that the rows and the headings of
    /// the table name, `beside`: what else in the file names one.
    pub(super) fn refusal(&self, units: &BTreeSet<String>, beside: Option<&str>) -> Option<(&'static str, String)> {
        let only = units.first().filter(|_| units.len() == 1);
        let mut why = Vec::new();
        if !self.odd.is_empty() {
            let these = if self.odd.len() == 1 { "The heading" } else { "The headings" };
            let say = if self.odd.len() == 1 { "does not say" } else { "do not say" };
            why.push(format!("{these} {} {say} plainly in which unit the numbers are.", listed(&self.odd)));
        }
        if !self.bare.is_empty() {
            let names = listed(&self.bare);
            why.push(match (beside, only) {
                (Some(beside), _) => format!("The unit of the numbers under {names} is not certain, because {beside}."),
                (None, Some(unit)) => format!(
                    "The only unit in this file is {unit}, and nothing says whether the numbers under {names} are in \
                     {unit} as well."
                ),
                (None, None) => format!("Nothing says the unit of the numbers under {names}."),
            });
        }
        for (unit, line, n) in &self.beside {
            why.push(format!(
                "Limits or nominals are in {unit}, and nothing says the unit of the value ({}).",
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
        let of_limits = !self.odd.is_empty() || !self.bare.is_empty();
        // The words that are right in most tables. A person decides, so the reason stands before them.
        let mut words = Vec::new();
        if of_limits {
            let one = self.values.first().filter(|unit| self.values.len() == 1 && !unit.is_empty());
            words.push(format!("--limit-unit {}", one.map_or(ROW, String::as_str)));
        }
        let of_rows = !self.beside.is_empty() || self.empty.is_some();
        let unit = match self.beside.as_slice() {
            [(unit, ..)] => Some(unit),
            [] => only,
            _ => None,
        };
        // One unit for all of them, or none can be proposed.
        let known = !of_rows || unit.is_some();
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
    matches!(field, Field::LowerLimit | Field::UpperLimit | Field::Nominal)
}

/// The unit that a text beside a word or alone in its cell names: `Limits: um`, `um`, `Limits [um]`, `Limits in um`.
fn named_in(cell: &str) -> Option<String> {
    let cell = cell.trim();
    let behind = cell.rsplit_once([':', '=']).map(|(_, unit)| unit);
    let bracket = [('[', ']'), ('(', ')')].iter().find_map(|(a, b)| Some(cell.strip_suffix(*b)?.rsplit_once(*a)?.1));
    let whole = stated(cell).or_else(|| behind.and_then(stated)).or_else(|| bracket.and_then(stated));
    whole.or_else(|| lengths_in(cell).into_iter().next())
}

/// A line above the headings that names a unit and is not `Units: mm` alone.
pub(super) fn beside_the_unit(rows: &[Row]) -> Option<String> {
    rows.iter().find_map(|row| {
        let named: Vec<String> = row.cells.values().filter_map(|cell| named_in(cell)).collect();
        let is_plain = named.len() == 1 && unit_above(std::slice::from_ref(row)).is_some();
        let unit = named.last().filter(|_| !is_plain)?;
        Some(format!("line {} names the unit {} and is not understood", row.line, cut(unit)))
    })
}

impl<'a> Headings<'a> {
    /// `columns`: also those without a heading, with an empty one and a name to show.
    pub(super) fn new<'b>(
        columns: impl Iterator<Item = (Field, &'b str, String)>,
        word: Option<&'a str>,
        beside: Option<String>,
        remembered: bool,
    ) -> Self {
        let word = word.filter(|_| !remembered || beside.is_none());
        // A deviation is read and not kept, so its unit is that of nothing.
        let kept = columns.filter(|(field, ..)| *field != Field::Deviation);
        let one =
            |(field, text, shown): (Field, &str, String)| (field, shown.trim().chars().take(60).collect(), says(text));
        Headings { all: kept.map(one).collect(), word, beside }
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

    pub(super) fn beside(&self) -> Option<&str> {
        self.beside.as_deref()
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
            if goes(own, unit) == Goes::Not {
                return not("the cell of the value", own, unit);
            }
        }
        let nobody = self.word.is_none() && !row.given;
        let mut ask = Ask::default();
        for (field, shown, says) in numbers() {
            let mut odd = false;
            let limit = match (row.own.get(field), self.given(), says) {
                (Some(own), _, _) => Some((own.as_str(), false)),
                (_, Some(word), _) => Some((word, true)),
                (_, _, Says::Unit(unit)) => Some((unit.as_str(), false)),
                (_, _, Says::Other) if nobody => {
                    ask.odd.push(shown.clone());
                    odd = true;
                    None
                }
                _ => None,
            };
            if let Some((_, value, Says::Other)) = of_value.filter(|_| nobody) {
                ask.odd.push(value.clone());
                odd = true;
            }
            match (limit, row.value) {
                (Some((unit, _)), Value::Silent) => ask.beside_unit = Some(cut(unit)),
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
                (Some((unit, false)), Value::Unit(of_row)) if goes(unit, of_row) == Goes::Not => {
                    return not(shown, unit, of_row);
                }
                (Some(_), _) => {}
                (None, _) if !nobody || odd => {}
                (None, _) if self.beside.is_some() => ask.bare.push(shown.clone()),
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
        let others: Vec<String> = others.take(3).collect();
        let text = "not plainly a unit or a name, so the numbers were taken in the unit of their rows. Check it";
        (!others.is_empty()).then(|| format!("{}: {text}", others.join(", ")))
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
