//! Whether the numbers under the limits of a table are the limits of a size or allowed deviations from its nominal.
//!
//! Every row is held against both meanings. A row says clearly one of them, or it is in doubt, and the table is
//! judged by all rows together. What stays in doubt is never kept without a word.
use super::headings::{is_summary, measure};
use super::map::Field;
use super::r#in::Row;
use std::collections::BTreeMap;

/// What the numbers under the limits of a table are.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Judged {
    /// Limits. The lines are those of rows whose numbers can be allowed deviations, too.
    Limits(Vec<usize>),
    /// Allowed deviations, as the row in this line shows.
    Deviations(usize),
    /// Nothing in the table shows limits, and the numbers in this line can be allowed deviations.
    Unclear(usize),
    /// The row in the first line shows allowed deviations and the one in the second limits.
    Both(usize, usize),
}

/// What one row says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Says {
    Limits,
    Deviations,
    /// The value is so far beyond the numbers, without a nominal, that they are hardly its limits.
    Far,
    /// More likely deviations.
    Doubtful,
    /// Can be both. Worth a word, but no reason to leave the numbers out.
    Either,
    /// The value is between two numbers around zero: limits, or allowed deviations from zero.
    Fits,
    Nothing,
}

/// The numbers of a row, turned round if the nominal is negative.
struct Numbers {
    low: Option<f64>,
    high: Option<f64>,
    value: Option<f64>,
}

impl Numbers {
    fn turned(self) -> Numbers {
        let minus = |v: Option<f64>| v.map(|v| 0.0 - v);
        Numbers { low: minus(self.high), high: minus(self.low), value: minus(self.value) }
    }
    fn holds(&self, value: f64) -> bool {
        self.low.is_none_or(|l| l <= value) && self.high.is_none_or(|h| value <= h)
    }
}

/// A row with a nominal that is greater than zero.
fn beside_nominal(n: f64, numbers: &Numbers) -> Says {
    // Its value suits the deviations and not the limits.
    let only_deviation = numbers.value.is_some_and(|v| numbers.holds(v - n) && !numbers.holds(v));
    let or_either = |says: Says| if only_deviation { Says::Either } else { says };
    match (numbers.low, numbers.high) {
        (None, None) => Says::Nothing,
        (Some(l), Some(h)) if l < 0.0 && h > 0.0 => {
            if h < n {
                Says::Deviations
            } else if ((l + h) / 2.0 - n).abs() <= 1e-9 * n {
                // As far below the nominal as above it.
                or_either(Says::Nothing)
            } else {
                Says::Either
            }
        }
        (Some(l), Some(h)) if l < 0.0 => {
            // 10 with -0.05 and -0.02 or 0.
            if l > -n && h <= 0.0 {
                Says::Deviations
            } else {
                Says::Doubtful
            }
        }
        (Some(l), Some(h)) if l == 0.0 && h >= n => or_either(Says::Nothing),
        (Some(l), Some(h)) if l <= n && n <= h => or_either(Says::Limits),
        (Some(l), Some(h)) => {
            // 10 with 0.02 and 0.05, or with 9.98 and 9.99.
            if l.abs().max(h.abs()) <= n / 2.0 {
                Says::Deviations
            } else if (l - n).abs().max((h - n).abs()) <= n / 4.0 {
                Says::Limits
            } else {
                Says::Doubtful
            }
        }
        (Some(l), None) => {
            if l < 0.0 {
                if l >= -n / 2.0 {
                    Says::Deviations
                } else {
                    Says::Either
                }
            } else if l > 0.0 && l <= n / 10.0 {
                Says::Deviations
            } else if l < n / 2.0 {
                Says::Either
            } else if l <= n {
                or_either(Says::Nothing)
            } else if l <= n * 1.25 {
                Says::Limits
            } else {
                Says::Doubtful
            }
        }
        (None, Some(h)) => {
            if h >= n {
                or_either(Says::Nothing)
            } else if h.abs() <= n / 2.0 {
                Says::Deviations
            } else if h >= n * 0.75 {
                Says::Limits
            } else {
                Says::Doubtful
            }
        }
    }
}

/// A row without a nominal: only its value can show it.
fn alone(numbers: &Numbers) -> Says {
    let Some(v) = numbers.value else { return Says::Nothing };
    let given = [numbers.low, numbers.high];
    let Some(largest) = given.into_iter().flatten().map(f64::abs).reduce(f64::max) else { return Says::Nothing };
    let far = |times: f64| v.abs() > times * largest;
    if largest == 0.0 {
        // 0 and 0, or 0 alone, where nobody filled in anything.
        return if v == 0.0 { Says::Nothing } else { Says::Doubtful };
    }
    match (numbers.low, numbers.high) {
        (Some(l), Some(h)) if numbers.holds(v) => {
            // A flatness of 0.01 below 0.05: limits, and allowed deviations from 0 as well.
            if l <= 0.0 && h >= 0.0 {
                Says::Fits
            } else {
                Says::Limits
            }
        }
        (Some(_), Some(_)) if far(100.0) => Says::Far,
        (Some(l), Some(h)) if l < 0.0 && h > 0.0 => Says::Doubtful,
        _ if far(10.0) => Says::Doubtful,
        (low, high) => {
            // A shaft of 2.9 with -0.3 and 0.
            let other_side = given.into_iter().flatten().all(|l| l * v <= 0.0);
            if other_side && far(1.0) && !numbers.holds(v) {
                Says::Doubtful
            } else if numbers.holds(v) {
                Says::Nothing
            } else if far(3.0) || other_side {
                Says::Either
            } else if low.zip(high).is_some_and(|(l, h)| l * h > 0.0) {
                Says::Limits
            } else {
                // 0.03 with an upper limit of 0.02 is a flatness that is out of tolerance.
                Says::Nothing
            }
        }
    }
}

/// Judges by the numbers of all rows but those that sum up others.
pub(super) fn judge(data: &[Row], column: &dyn Fn(Field) -> Option<usize>) -> Judged {
    let number = |row: &Row, field: Field| -> Option<f64> {
        let cell = row.cells.get(&column(field)?)?;
        measure(cell).0.replace(',', ".").parse().ok().filter(|v: &f64| v.is_finite())
    };
    let cell = |row: &Row, field: Field| -> String {
        column(field).and_then(|i| row.cells.get(&i)).map_or(String::new(), |c| c.trim().to_owned())
    };
    // The characteristic and its limits, and how many of its values are between them and how many are not.
    let mut same: BTreeMap<[String; 4], (usize, usize)> = BTreeMap::new();
    let key = |row: &Row| {
        [Field::CharacteristicId, Field::CharacteristicName, Field::LowerLimit, Field::UpperLimit].map(|f| cell(row, f))
    };
    let mut rows = Vec::new();
    for row in data.iter().filter(|r| !sums_up(r, column)) {
        let numbers = Numbers {
            low: number(row, Field::LowerLimit),
            high: number(row, Field::UpperLimit),
            value: number(row, Field::Actual),
        };
        let nominal = number(row, Field::Nominal);
        let says = match nominal {
            Some(n) if n > 0.0 => beside_nominal(n, &numbers),
            Some(n) if n < 0.0 => beside_nominal(-n, &numbers.turned()),
            // A flatness; or 10.01 with a 0 where nobody filled in the nominal.
            Some(_) if alone(&numbers) == Says::Far => Says::Doubtful,
            Some(_) => Says::Nothing,
            None => alone(&numbers),
        };
        if nominal.is_none_or(|n| n == 0.0) {
            let seen = same.entry(key(row)).or_default();
            match says {
                Says::Fits | Says::Limits => seen.0 += 1,
                Says::Far | Says::Doubtful | Says::Either => seen.1 += 1,
                Says::Deviations | Says::Nothing => {}
            }
        }
        rows.push((row, nominal, says));
    }
    // The same characteristic is mostly between the same numbers: then this is a bad part.
    for (row, nominal, says) in &mut rows {
        let doubted = nominal.is_none_or(|n| n == 0.0) && matches!(says, Says::Far | Says::Doubtful);
        if doubted && same.get(&key(row)).is_some_and(|(fit, not)| fit >= not) {
            *says = Says::Either;
        }
    }
    let line = |what: Says| rows.iter().find(|(_, _, says)| *says == what).map(|(row, _, _)| row.line);
    let many = |what: Says| rows.iter().filter(|(_, _, says)| *says == what).count();
    let doubtful = || {
        let doubtful = rows.iter().filter(|(_, _, says)| matches!(says, Says::Doubtful | Says::Either));
        doubtful.map(|(row, _, _)| row.line).collect::<Vec<usize>>()
    };
    let far = line(Says::Far);
    match (line(Says::Deviations), line(Says::Limits)) {
        (Some(deviation), Some(limit)) => Judged::Both(deviation, limit),
        (Some(deviation), None) => Judged::Deviations(deviation),
        (None, Some(limit)) => far.map_or_else(|| Judged::Limits(doubtful()), |far| Judged::Both(far, limit)),
        (None, None) => match far.or(line(Says::Doubtful)) {
            // Most rows hold their value between the numbers: a table of flatnesses with one bad part.
            Some(_) if far.is_none() && many(Says::Fits) > many(Says::Doubtful) => Judged::Limits(doubtful()),
            Some(line) => Judged::Unclear(line),
            None => Judged::Limits(doubtful()),
        },
    }
}

/// Whether a row sums up others: `Mean` in the column of the parts, or as a name beside nothing but a number.
/// `Total` can be the name of a characteristic: then its row says more.
pub(super) fn sums_up(row: &Row, column: &dyn Fn(Field) -> Option<usize>) -> bool {
    let cell = |field: Field| column(field).and_then(|i| row.cells.get(&i)).map_or("", |c| c.trim());
    let more =
        [Field::CharacteristicId, Field::Nominal, Field::LowerLimit, Field::UpperLimit, Field::Status, Field::PartId];
    let more = more.into_iter().map(cell).any(|c| !c.is_empty() && !is_summary(c));
    let named = [Field::CharacteristicId, Field::CharacteristicName].into_iter().map(cell).any(is_summary);
    named && !more || is_summary(cell(Field::PartId))
}

/// Why a table with both cannot be read.
pub(super) fn both(deviation: usize, limit: usize) -> String {
    format!(
        "the limits in line {deviation} look like allowed deviations, and those in line {limit} like limits.\nWrite the \
         limits themselves in every row. If they are limits, correct the value of line {deviation} or add a column with \
         the nominals"
    )
}
