//! What a table says of its units beside the unit of a row, held against that unit (REQ-IO.RES.CSV.IN-031).
//!
//! Nothing is converted, so a value and its limits are compared as numbers. A heading `Upper limit [mm]` above the
//! limits of a value in dm would make a wrong decision of it. This holds however the table is read: recognised, by a
//! reading or by a map.

pub use super::headings::is_known_unit;
use super::headings::{canonical, heading_unit, lengths_in, same_unit, unit_as_read, unit_in, unit_word, UnitWord};
use super::map::Field;
use super::r#in::Row;

/// Of what a unit is one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    Length,
    Angle,
    Else,
}

/// `None` for a word that is no known unit.
fn of(unit: &str) -> Option<Of> {
    const ANGLES: [&str; 10] = ["deg", "\u{b0}", "grad", "gon", "rad", "mrad", "arcmin", "arcsec", "min", "sec"];
    if canonical(unit).1 {
        return Some(Of::Length);
    }
    let known = matches!(unit_word(unit), UnitWord::Known(_));
    let word = unit.trim().trim_end_matches('.').to_lowercase();
    if ANGLES.contains(&word.as_str()) || matches!(unit_word(unit), UnitWord::Known(u) if u == "deg") {
        return Some(Of::Angle);
    }
    known.then_some(Of::Else)
}

fn spelled(unit: &str) -> String {
    match unit_word(unit) {
        UnitWord::Known(unit) => unit,
        _ => unit.trim().to_owned(),
    }
}

/// Whether a number under a heading with the first unit cannot stand in a row with the second one. A row in degrees
/// or newtons below `Actual [mm]` has a unit of its own: the heading is for the lengths of the table.
fn apart(heading: &str, row: &str) -> bool {
    if same_unit(&spelled(heading), &spelled(row)) {
        return false;
    }
    match (of(heading), of(row)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// The units that the headings of the numbers name, each with its heading.
pub(super) struct Named(Vec<(Field, String, String)>);

impl Named {
    /// Of the columns that are read as numbers.
    pub(super) fn new<'a>(columns: impl Iterator<Item = (Field, &'a str)>) -> Named {
        let shown = |heading: &str| heading.trim().chars().take(60).collect::<String>();
        let named = columns.filter_map(|(field, h)| Some((field, shown(h), heading_unit(h)?)));
        // `Actual [Channel 1]` says where the value is from.
        Named(named.filter(|(field, _, unit)| *field != Field::Actual || of(unit).is_some()).collect())
    }

    /// The unit in the heading of the measured values.
    pub(super) fn of_values(&self) -> Option<String> {
        let (_, _, unit) = self.0.iter().find(|(field, ..)| *field == Field::Actual)?;
        unit_as_read(unit)
    }

    /// Two headings with different units, or one with another unit than the one that the caller gives.
    pub(super) fn contradiction(&self, given: Option<&str>) -> Option<String> {
        let (_, first, unit) = self.0.first()?;
        if let Some((_, other, second)) = self.0.iter().find(|(_, _, u)| !same_unit(&spelled(unit), &spelled(u))) {
            return Some(format!(
                "\"{first}\" and \"{other}\" name different units, {unit} and {second}, and nothing is converted.\nWrite \
                 the numbers in one unit"
            ));
        }
        given.filter(|given| !same_unit(&spelled(unit), &spelled(given))).map(|given| {
            format!(
                "\"{first}\" names the unit {unit}, and {given} was given.\nLeave out the unit, or correct the heading"
            )
        })
    }

    /// Why the numbers of a row with this unit do not go with the headings.
    pub(super) fn against(&self, unit: &str, has: impl Fn(Field) -> bool) -> Option<String> {
        let said = matches!(unit_word(unit), UnitWord::None);
        let (_, heading, named) = self.0.iter().filter(|(f, ..)| has(*f)).find(|(.., u)| !said && apart(u, unit))?;
        let unit: String = unit.trim().chars().take(30).collect();
        Some(format!("\"{heading}\" names the unit {named}, and the unit of the row is {unit}"))
    }
}

/// Why the lines above the headings do not go with the unit that a reading states for the whole table. A person has
/// seen a reading for this file, `seen`, with its lines; one for every table with these headings nobody has.
pub(super) fn above(rows: &[Row], all: Option<&str>, seen: bool) -> Option<String> {
    let lengths = |row: &Row| match unit_in(row) {
        Some(unit) => Some(unit).filter(|u| canonical(u).1).into_iter().collect(),
        None if seen => Vec::new(),
        None => row.cells.values().flat_map(|c| lengths_in(c)).collect::<Vec<_>>(),
    };
    let named: Vec<(usize, String)> = rows.iter().flat_map(|r| lengths(r).into_iter().map(|u| (r.line, u))).collect();
    let goes = |unit: &String| all.is_some_and(|all| same_unit(all, unit));
    let (line, unit) = named.iter().find(|(_, unit)| !goes(unit))?;
    if seen && named.iter().any(|(_, unit)| goes(unit)) {
        return None;
    }
    let all = all.map_or_else(|| "none".to_owned(), |all| format!("all={all}"));
    Some(format!(
        "line {line} names the unit {unit}, and the reading has {all}.\nImport the table without a reading to get the one \
         for it, or correct the line"
    ))
}
