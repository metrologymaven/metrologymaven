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
    /// The value is where limits would have it, which does not show that they are none of a deviation from zero.
    Fits,
    /// The same for a value of 0, which also stands where nothing was measured.
    Zero,
    /// The value is a little beyond the numbers: a bad part, if other rows show that they are limits.
    Beyond,
    Nothing,
}

/// The numbers of a row, turned round if the nominal is negative.
struct Numbers {
    low: Option<f64>,
    high: Option<f64>,
    value: Option<f64>,
}

impl Numbers {
    fn turned(&self) -> Numbers {
        let minus = |v: Option<f64>| v.map(|v| 0.0 - v);
        Numbers { low: minus(self.high), high: minus(self.low), value: minus(self.value) }
    }
    fn holds(&self, value: f64) -> bool {
        self.low.is_none_or(|l| l <= value) && self.high.is_none_or(|h| value <= h)
    }
}

/// A row with a nominal that is greater than zero, whose value can tell more than the nominal.
fn with_nominal(n: f64, numbers: &Numbers) -> Says {
    let says = beside_nominal(n, numbers);
    // 0 is what stands where nothing was measured.
    let value = numbers.value.filter(|v| *v != 0.0);
    let (Says::Deviations, Some(v)) = (says, value) else { return says };
    match (numbers.low, numbers.high) {
        // 0.05 with 0 and 0.2 beside a nominal of 10: a position, and no deviation from 10.
        (Some(_), Some(_)) if numbers.holds(v) && !numbers.holds(v - n) => Says::Either,
        // 0.7 with an upper limit of 0.8 beside a nominal of 1.6: no size is half of its nominal.
        (None, Some(h)) if v > 0.0 && v <= h => Says::Either,
        // 102 with 5 beside a nominal of 100: every size is above a lower limit alone.
        (Some(l), None) if l > 0.0 && v >= l && v - n < l => Says::Doubtful,
        _ => says,
    }
}

fn beside_nominal(n: f64, numbers: &Numbers) -> Says {
    let as_deviation = numbers.value.is_some_and(|v| numbers.holds(v - n));
    // Its value suits the deviations and not the limits.
    let only_deviation = as_deviation && !numbers.value.is_some_and(|v| numbers.holds(v));
    let or_either = |says: Says| if only_deviation { Says::Either } else { says };
    match (numbers.low, numbers.high) {
        (None, None) => Says::Nothing,
        // Where nobody filled in anything.
        (Some(0.0), Some(0.0)) => Says::Doubtful,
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
        (Some(l), Some(h)) if l == 0.0 && h >= n => {
            if as_deviation {
                Says::Either
            } else {
                Says::Nothing
            }
        }
        (Some(l), Some(h)) if l <= n && n <= h => or_either(Says::Limits),
        (Some(l), Some(h)) => {
            // 10 with 0.02 and 0.05, or with 9.98 and 9.99.
            if l.abs().max(h.abs()) <= n / 2.0 {
                Says::Deviations
            } else if (l - n).abs().max((h - n).abs()) <= n / 4.0 {
                or_either(Says::Limits)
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
            } else if l < n * 0.75 {
                or_either(Says::Nothing)
            } else if l <= n {
                Says::Nothing
            } else if l <= n * 1.25 {
                Says::Limits
            } else {
                Says::Doubtful
            }
        }
        (None, Some(h)) => {
            if h > n * 1.25 {
                or_either(Says::Nothing)
            } else if h >= n {
                Says::Nothing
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
        // A temperature of 95 with -40 and 85, and 3 with -0.05 and 0.05.
        (Some(l), Some(h)) if l < 0.0 && h > 0.0 => {
            if far(1.25) {
                Says::Doubtful
            } else {
                Says::Either
            }
        }
        // A force of 62 that has to be 5 at least.
        (Some(l), None) if l > 0.0 && v >= l && !far(100.0) => met(far(10.0)),
        (None, Some(h)) if h < 0.0 && v <= h && !far(100.0) => met(far(10.0)),
        _ if far(10.0) => Says::Doubtful,
        (low, high) => {
            // A shaft of 2.9 with -0.3 and 0, or with -0.3 alone.
            let other_side = v != 0.0 && given.into_iter().flatten().all(|l| l * v <= 0.0);
            let close =
                low.zip(high).is_some_and(|(l, h)| l * h > 0.0 && l.abs().max(h.abs()) <= 1.5 * l.abs().min(h.abs()));
            if other_side && far(1.0) {
                Says::Doubtful
            } else if numbers.holds(v) {
                Says::Fits
            } else if v == 0.0 {
                Says::Nothing
            } else if far(3.0) || other_side {
                Says::Either
            } else if close {
                Says::Limits
            } else if low.is_some_and(|l| l != 0.0) && high.is_some_and(|h| h != 0.0) {
                // 0.08 with 0.02 and 0.05.
                Says::Either
            } else {
                // 0.03 with an upper limit of 0.02 is a flatness that is out of tolerance.
                Says::Beyond
            }
        }
    }
}

/// A value on the right side of its only limit.
fn met(far: bool) -> Says {
    if far {
        Says::Either
    } else {
        Says::Fits
    }
}

/// A row whose nominal is 0: a flatness or a position, or 10.01 where nobody filled in the nominal.
fn beside_zero(numbers: &Numbers) -> Says {
    let largest = [numbers.low, numbers.high].into_iter().flatten().map(f64::abs).reduce(f64::max);
    let (Some(largest), Some(v)) = (largest, numbers.value) else { return Says::Nothing };
    // 2.9 with -0.3 and 0.
    let other_side = [numbers.low, numbers.high].into_iter().flatten().all(|l| l * v <= 0.0);
    if v.abs() > 100.0 * largest {
        Says::Doubtful
    } else if v.abs() > 3.0 * largest || other_side && v.abs() > largest {
        Says::Either
    } else {
        Says::Nothing
    }
}

/// Judges by the numbers of all `data`. Rows that sum up others are not to be among them, unless they are read.
pub(super) fn judge<'a>(data: impl Iterator<Item = &'a Row>, column: &dyn Fn(Field) -> Option<usize>) -> Judged {
    let number = |row: &Row, field: Field| -> Option<f64> {
        let cell = row.cells.get(&column(field)?)?;
        measure(cell).0.replace(',', ".").parse().ok().filter(|v: &f64| v.is_finite())
    };
    let cell = |row: &Row, field: Field| -> String {
        column(field).and_then(|i| row.cells.get(&i)).map_or(String::new(), |c| c.trim().to_owned())
    };
    // The characteristic and its limits, and how many of its values are between them, are not, and are 0.
    let mut same: BTreeMap<[String; 4], (usize, usize, usize)> = BTreeMap::new();
    let key = |row: &Row| {
        [Field::CharacteristicId, Field::CharacteristicName, Field::LowerLimit, Field::UpperLimit].map(|f| cell(row, f))
    };
    let mut rows = Vec::new();
    for row in data {
        let numbers = Numbers {
            low: number(row, Field::LowerLimit),
            high: number(row, Field::UpperLimit),
            value: number(row, Field::Actual),
        };
        let nominal = number(row, Field::Nominal);
        let says = match nominal {
            Some(n) if n > 0.0 => with_nominal(n, &numbers),
            Some(n) if n < 0.0 => with_nominal(-n, &numbers.turned()),
            Some(_) => beside_zero(&numbers),
            None => alone(&numbers),
        };
        let limited = numbers.low.or(numbers.high).is_some();
        let says = match says {
            Says::Fits | Says::Nothing if limited && numbers.value.is_some_and(|v| numbers.holds(v)) => {
                if numbers.value == Some(0.0) {
                    Says::Zero
                } else {
                    Says::Fits
                }
            }
            Says::Fits => Says::Nothing,
            says => says,
        };
        if nominal.is_none_or(|n| n == 0.0) {
            let seen = same.entry(key(row)).or_default();
            match says {
                Says::Fits | Says::Limits => seen.0 += 1,
                Says::Far | Says::Doubtful | Says::Either => seen.1 += 1,
                Says::Zero => seen.2 += 1,
                Says::Deviations | Says::Beyond | Says::Nothing => {}
            }
        }
        rows.push((row, nominal, says));
    }
    // The same characteristic is mostly between the same numbers: then this is a bad part.
    for (row, nominal, says) in &mut rows {
        let doubted = nominal.is_none_or(|n| n == 0.0) && matches!(says, Says::Far | Says::Doubtful);
        if doubted && same.get(&key(row)).is_some_and(|(fit, not, zero)| holding(*fit, *zero) > *not) {
            *says = Says::Either;
        }
    }
    let line = |what: Says| rows.iter().find(|(_, _, says)| *says == what).map(|(row, _, _)| row.line);
    let many = |what: Says| rows.iter().filter(|(_, _, says)| *says == what).count();
    // Without one row that holds its value, those a little beyond are in doubt as well.
    let shown = many(Says::Fits) + many(Says::Limits) > 0;
    let doubtful = || {
        let doubtful = rows
            .iter()
            .filter(|(_, _, says)| matches!(says, Says::Doubtful | Says::Either) || *says == Says::Beyond && !shown);
        doubtful.map(|(row, _, _)| row.line).collect::<Vec<usize>>()
    };
    // Far beyond its numbers: that is no bad part of a table that shows nothing.
    let far = line(Says::Far);
    match (line(Says::Deviations), line(Says::Limits)) {
        (Some(deviation), Some(limit)) => Judged::Both(deviation, limit),
        (Some(deviation), None) => Judged::Deviations(deviation),
        (None, Some(limit)) => far.map_or_else(|| Judged::Limits(doubtful()), |far| Judged::Both(far, limit)),
        (None, None) => match far.or(line(Says::Doubtful)) {
            // Most rows hold their value between the numbers: a table of flatnesses with one bad part.
            Some(_) if far.is_none() && holding(many(Says::Fits), many(Says::Zero)) > many(Says::Doubtful) => {
                Judged::Limits(doubtful())
            }
            Some(line) => Judged::Unclear(line),
            None => Judged::Limits(doubtful()),
        },
    }
}

/// How many values are where limits would have them. Those that are 0 count beside others only: alone they can stand
/// where nothing was measured.
fn holding(fit: usize, zero: usize) -> usize {
    if fit > 0 {
        fit + zero
    } else {
        0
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
