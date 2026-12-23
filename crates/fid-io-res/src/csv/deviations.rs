//! Tolerances, and values, that a table states as deviations from the nominal. A map or a reading says so; nothing here
//! guesses it. The limits are the nominal with each deviation added, digit by digit, and the numbers of the file are
//! kept beside them.
use super::map::Field;
use crate::exchange::{Error, Result};
use crate::trans::model::{sum, Decimal, Deviations};
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Why columns of these fields cannot be read together, if they cannot.
pub(super) fn contradiction(has: &dyn Fn(Field) -> bool) -> Option<&'static str> {
    let deviations = [Field::LowerDeviation, Field::UpperDeviation];
    if has(Field::LowerLimit) && has(Field::LowerDeviation) {
        return Some("lower_limit_and_lower_deviation");
    }
    if has(Field::UpperLimit) && has(Field::UpperDeviation) {
        return Some("upper_limit_and_upper_deviation");
    }
    let needed = deviations.into_iter().any(has) || has(Field::Deviation) && !has(Field::Actual);
    (needed && !has(Field::Nominal)).then_some("deviation_without_nominal")
}

/// What the numbers of a file say. A plus before them is no other number.
fn number(text: &str) -> Option<Decimal> {
    Decimal::parse(text.trim())
}

fn against_zero(text: &str) -> Ordering {
    number(text).zip(number("0")).map_or(Ordering::Equal, |(n, zero)| n.cmp_value(&zero))
}

/// What the answer says of the rows whose limits were calculated.
#[derive(Default)]
pub(super) struct Calculated {
    rows: usize,
    first: Option<String>,
    values: usize,
    /// Rows with a lower deviation above zero, and the first of them.
    above_zero: usize,
    first_above: Option<String>,
}

impl Calculated {
    /// Puts the limits, and without a measured value the value, in the place of the deviations of a row. `measured`:
    /// the table has a column of measured values, so its deviations are a remark.
    pub(super) fn apply(
        &mut self,
        fields: &mut BTreeMap<Field, String>,
        measured: bool,
        line: usize,
    ) -> Result<Deviations> {
        let value = if measured { None } else { fields.remove(&Field::Deviation) };
        let stated = Deviations {
            lower: fields.remove(&Field::LowerDeviation),
            upper: fields.remove(&Field::UpperDeviation),
            value,
        };
        let all =
            [(Field::LowerLimit, &stated.lower), (Field::UpperLimit, &stated.upper), (Field::Actual, &stated.value)];
        if all.iter().all(|(_, deviation)| deviation.is_none()) {
            return Ok(stated);
        }
        let error = |code, column: String| Error { code, at: line.to_string(), column };
        let Some(nominal) = fields.get(&Field::Nominal).cloned() else {
            let column = "the row states deviations and no nominal that they could be added to".to_owned();
            return Err(error("nominal_missing", column));
        };
        for (field, deviation) in all {
            let Some(deviation) = deviation else { continue };
            let sum = sum(nominal.trim(), deviation.trim());
            let sum =
                sum.ok_or_else(|| error("malformed", format!("{nominal} and {deviation} have too many digits")))?;
            fields.insert(field, sum);
        }
        if let (Some(lower), Some(upper)) = (&stated.lower, &stated.upper) {
            let reversed = number(lower).zip(number(upper)).is_some_and(|(l, u)| l.cmp_value(&u).is_ge());
            // Equal deviations of zero are where nobody filled in anything.
            let zeros = [lower, upper].iter().all(|n| against_zero(n).is_eq());
            if reversed && !against_zero(lower).is_lt() && !zeros {
                let column = format!(
                    "the lower deviation {lower} is not below the upper one {upper}. If the file writes the amount \
                     without its sign, the lower one needs a minus"
                );
                return Err(error("deviations_unsigned", column));
            }
        }
        if stated.lower.as_deref().is_some_and(|lower| against_zero(lower).is_gt()) {
            self.above_zero += 1;
            self.first_above.get_or_insert_with(|| {
                let lower = stated.lower.as_deref().unwrap_or_default();
                format!("line {line}: {lower}")
            });
        }
        if stated.lower.is_some() || stated.upper.is_some() {
            self.rows += 1;
            self.first.get_or_insert_with(|| {
                let name = fields.get(&Field::CharacteristicName).or(fields.get(&Field::CharacteristicId));
                let limit = |field| fields.get(&field).map_or("no limit", String::as_str);
                let name: String = name.map_or("", String::as_str).chars().take(60).collect();
                format!("{name}: {} to {}", limit(Field::LowerLimit), limit(Field::UpperLimit))
            });
        }
        self.values += usize::from(stated.value.is_some());
        Ok(stated)
    }

    pub(super) fn say(self) -> Vec<(&'static str, String)> {
        let mut said = Vec::new();
        if let Some(first) = self.first {
            let text = format!(
                "the limits of {} rows are the nominal with each deviation of the file added, the first is {first}",
                self.rows
            );
            said.push(("limits_calculated", text));
        }
        if self.values > 0 {
            let text =
                format!("the values of {} rows are the nominal with the deviation of the file added", self.values);
            said.push(("values_calculated", text));
        }
        if let Some(first) = self.first_above {
            let text = format!(
                "{} rows have a lower deviation above zero, the first in {first}. It is read as a plus, as a fit has it. If \
                 the file writes the amount without its sign, write a minus into the file",
                self.above_zero
            );
            said.push(("lower_deviation_above_zero", text));
        }
        said
    }
}
