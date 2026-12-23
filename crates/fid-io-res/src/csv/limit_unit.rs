//! In which unit the limits and the nominals of a table are (REQ-IO.RES.CSV.IN-031 and 037).
//!
//! Nobody interprets a heading. It states a unit only in plain forms, `USL [mm]`, `USL (mm)`, `USL in mm`, `USL mm`,
//! `USL_mm` and `USL-mm`, behind a name that is known as a whole; or it is such a name alone. Of every other one, such
//! as `USL (max)`, `USL ±0.1` or `USL mm*100`, the unit is not known, and the caller has to say it.

use super::headings::{is_plain_name, unit_as_read};
use super::map::Field;
use super::r#in::is_unit;
use super::units::{goes, is_known_unit, same, says_none, Goes};

/// The word by which the caller says that each row states the unit of its limits too.
const ROW: &str = "row";

/// The unit of the limits is not known, or that of the values.
pub(super) const LIMITS: &str = "limit_unit_unknown";
pub(super) const VALUES: &str = "value_unit_unknown";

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

/// What the row that is read states of its unit.
pub(super) struct RowUnit<'a> {
    pub unit: Option<&'a str>,
    /// It stands for every number of the row: in a column of units, above the table, or the caller gave it. Without a
    /// unit: nothing in the file says that there is none.
    pub of_all: bool,
    /// The caller gave it, and the file says nothing.
    pub given: bool,
}

/// The headings of the numbers that are read, with what the caller says of the limits.
pub(super) struct Headings<'a> {
    all: Vec<(Field, String, Says)>,
    word: Option<&'a str>,
}

const WAY_OUT: &str =
    "Nothing is converted. Write the values, the nominals and the limits in one unit in the file, or \
                       let the map read columns that are in one";

fn cut(text: &str) -> String {
    text.trim().chars().take(30).collect()
}

impl<'a> Headings<'a> {
    pub(super) fn new<'b>(columns: impl Iterator<Item = (Field, &'b str)>, word: Option<&'a str>) -> Self {
        // A deviation is read and not kept, so its unit is that of nothing.
        let kept = columns.filter(|(field, _)| *field != Field::Deviation);
        let one = |(field, text): (Field, &str)| (field, text.trim().chars().take(60).collect(), says(text));
        Headings { all: kept.map(one).collect(), word }
    }

    /// The unit that the caller gives for the limits. `None` too if each row states it.
    fn given(&self) -> Option<&'a str> {
        self.word.filter(|word| *word != ROW)
    }

    /// What the caller says of the limits and is no unit, or is one that no row of the table can be held against.
    pub(super) fn wrong_word(&self, any_unit: bool) -> Option<(&'static str, String)> {
        let given = self.given()?;
        if !is_known_unit(given) || says_none(given) {
            return Some(("limit_unit_invalid", format!("{:?} is no unit that is known", cut(given))));
        }
        let alone = || format!("the limits are said to be in {}, and nothing says the unit of the values", cut(given));
        (!any_unit).then(|| ("limit_unit_alone", alone()))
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
                return Some(format!("{shown:?} names the unit {unit}, and {} was given for the limits", cut(word)));
            }
        }
        let (_, first, a) = self.units().next()?;
        let (_, second, b) = self.units().find(|(_, _, b)| !same(a, b))?;
        Some(format!("{first:?} and {second:?} name different units, {a} and {b}. {WAY_OUT}"))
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
            "{shown:?} names the unit {unit}, and {given} was given.\nLeave out the unit, or correct the heading"
        ))
    }

    /// Why the numbers of a row with this unit do not go with what is said of them. `has`: the fields that the row
    /// has numbers of.
    pub(super) fn against(&self, unit: &str, has: impl Fn(Field) -> bool) -> Option<String> {
        if says_none(unit) {
            return None;
        }
        let end = |unit: &str| format!("and the unit of the row is {}. {WAY_OUT}", cut(unit));
        let named = self.units().filter(|(field, ..)| has(*field)).find(|(_, _, named)| goes(named, unit) == Goes::Not);
        if let Some((_, shown, named)) = named {
            return Some(format!("{shown:?} names the unit {named}, {}", end(unit)));
        }
        let limits = self.all.iter().any(|(field, ..)| *field != Field::Actual && has(*field));
        // What a person says of the limits holds for all of them, also for those of an angle.
        let word = self.given().filter(|word| limits && !same(word, unit))?;
        Some(format!("{} was given for the limits, {}", cut(word), end(unit)))
    }

    /// Why nobody can say the unit of the limits of a row, or of its value, and the caller has to: the code and the
    /// sentence. `own`: the fields whose cells name a unit themselves.
    pub(super) fn not_known(
        &self,
        row: &RowUnit<'_>,
        has: impl Fn(Field) -> bool,
        own: impl Fn(Field) -> bool,
    ) -> Option<(&'static str, String)> {
        let is_limit = |field: Field| matches!(field, Field::LowerLimit | Field::UpperLimit);
        let compared = |field: Field| (is_limit(field) || field == Field::Actual) && has(field) && !own(field);
        if self.word.is_some() || row.given || !self.all.iter().any(|(field, ..)| is_limit(*field) && has(*field)) {
            return None;
        }
        let mut all = self.all.iter().filter(|(field, ..)| compared(*field));
        if let Some((_, shown, _)) = all.clone().find(|(_, _, says)| *says == Says::Other) {
            let text = format!("the heading {shown:?} does not say plainly in which unit its numbers are");
            return Some((LIMITS, text));
        }
        if row.unit.is_none() && row.of_all {
            // `Actual` beside `USL [mm]`, and a column of units without a word for this row.
            let named = self.units().find(|(field, ..)| compared(*field) && is_limit(*field));
            let text = |shown: &str| format!("{shown:?} names a unit, and nothing says the unit of the value");
            return named.map(|(_, shown, _)| (VALUES, text(shown)));
        }
        let unit = row.unit.filter(|unit| !says_none(unit) && !row.of_all)?;
        let (_, shown, _) = all.find(|(field, _, says)| is_limit(*field) && *says == Says::Name)?;
        let text = format!("the values are in {}, and {shown:?} does not say in which unit its numbers are", cut(unit));
        Some((LIMITS, text))
    }

    /// Headings that say something else than a unit or a name. Their numbers were taken like the others.
    pub(super) fn others(&self) -> Option<String> {
        let others =
            self.all.iter().filter(|(_, _, says)| *says == Says::Other).map(|(_, shown, _)| format!("{shown:?}"));
        let others: Vec<String> = others.take(3).collect();
        let text = "not plainly a unit or a name, so the numbers were taken in the unit of their rows. Check it";
        (!others.is_empty()).then(|| format!("{}: {text}", others.join(", ")))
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
