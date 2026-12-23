//! What the uncertainty and decision commands read of a project: its characteristics and its
//! results. The host gives them ([`Results`]); nothing here computes a value of record.
//!
//! [`Results::result`] takes the text of a call. It is the ID of a result, or the ID of a
//! characteristic that has exactly one result, which is what people have at hand.
//!
//! [`to_si`] turns an authored value into the exact decimal and the nearest binary64 of the
//! coherent SI unit. Units that are π times a ratio (degrees) have no exact decimal; there π has
//! 20 digits, and two values in the same unit compare as they were written.

use fid_kunc::{Uec0Reason, UncertaintyStatement};
use fid_num::kdec::Decimal;
use fid_registry::{QuantityCatalogue, Rational};
use fid_types::Digest;
use std::collections::BTreeSet;
use std::fmt;

/// Longest ID of a characteristic or a result, in bytes.
pub const MAX_ID_BYTES: usize = 320;

/// Splits a project-wide ID `<plan>/<id>`, where `<plan>` is a UUID.
///
/// Characteristic IDs are local to a plan: a QIF document numbers its own from 1, so two parts have a
/// characteristic 42 each. What is declared or chosen for one must never reach the other, so whatever
/// is kept is kept under the project-wide ID. A host without plans gives IDs without one.
pub fn split_plan(id: &str) -> Option<(&str, &str)> {
    let (plan, rest) = (id.get(..36)?, id.get(36..)?.strip_prefix('/')?);
    let uuid = plan.bytes().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => b == b'-',
        _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
    });
    (uuid && !rest.is_empty()).then_some((plan, rest))
}

/// The plan of a project-wide ID, or an empty text.
pub fn plan_of(id: &str) -> &str {
    split_plan(id).map_or("", |(plan, _)| plan)
}

/// The ID within its plan.
pub fn local_id(id: &str) -> &str {
    split_plan(id).map_or(id, |(_, local)| local)
}

/// The kind of a characteristic's quantity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Quantity {
    /// A length.
    Length,
    /// An angle.
    Angle,
    /// A pure number.
    Ratio,
}

impl Quantity {
    const ALL: [Quantity; 3] = [Quantity::Length, Quantity::Angle, Quantity::Ratio];

    /// The quantity kind of the unit catalogue.
    pub fn kind(self) -> &'static str {
        match self {
            Quantity::Length => "length",
            Quantity::Angle => "angle",
            Quantity::Ratio => "dimensionless",
        }
    }

    /// The unit code of an uncertainty statement.
    pub fn si(self) -> &'static str {
        match self {
            Quantity::Length => "si:m",
            Quantity::Angle => "si:rad",
            Quantity::Ratio => "si:1",
        }
    }

    /// The quantity whose unit `unit` is.
    pub fn of_unit(unit: &str, catalogue: &dyn QuantityCatalogue) -> Option<Quantity> {
        Quantity::ALL.into_iter().find(|q| catalogue.accepts(q.kind(), unit))
    }
}

/// The standards system a characteristic is specified under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Dialect {
    /// ISO GPS.
    IsoGps,
    /// ASME Y14.5.
    Asme,
}

/// A characteristic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Characteristic {
    /// Its project-wide ID ([`split_plan`]).
    pub id: String,
    /// Its quantity, if the project says.
    pub quantity: Option<Quantity>,
    /// Its dialect, if the project says.
    pub dialect: Option<Dialect>,
    /// The IDs of its results.
    pub results: Vec<String>,
    /// Whether several files have it, and nobody has said for which part they are. It may then stand for
    /// characteristics of different parts, and what is declared or chosen for it reaches all of them.
    pub part_unclear: bool,
    /// Whether files of its plan give different limits for it. One of them is then for another part or
    /// another state of the drawing.
    pub limits_differ: bool,
}

/// A number of a result: the exact decimal and the nearest binary64, in the coherent SI unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Si {
    /// The authored value, converted exactly.
    pub decimal: Decimal,
    /// The nearest binary64.
    pub nearest: f64,
}

/// Where a result comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Basis {
    /// Evaluated here.
    Evaluated,
    /// Read from a file of another program, with the status that program gave, as untrusted text.
    Transcribed { status: Option<String> },
}

/// A result.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultFacts {
    /// Its ID.
    pub id: String,
    /// Digest of what is stored of it.
    pub digest: Digest,
    /// By which digests a change of a rule can have named this measurement: [`Results::digests`] of everything that
    /// is stored of it. Importing a file again stores something else, but measures nothing.
    pub known_as: Vec<Digest>,
    /// What the project knows about which part was measured, beyond its plan: two results that say different
    /// things may be of different parts. Empty if there is nothing to say.
    pub part: String,
    /// Which measurement it is of, as the host names it: a stage, that is one part or one repetition.
    pub measurement: String,
    /// The characteristic it is a result of.
    pub characteristic: Characteristic,
    /// The value, or why it is no number.
    pub value: Result<Si, ResultsError>,
    /// The quantity of value and limits.
    pub quantity: Option<Quantity>,
    /// The limits, lower and upper, or why one is no number.
    pub limits: Result<(Option<Si>, Option<Si>), ResultsError>,
    /// The nominal value, if its source states one that is a number.
    pub nominal: Option<Si>,
    /// The stored uncertainty statement.
    pub statement: Option<UncertaintyStatement>,
    /// The other statements there were for it, the oldest first: the one that came with it, and those that were attached
    /// before the last one.
    pub earlier: Vec<UncertaintyStatement>,
    /// The file that it comes from says something about its uncertainty, which is in no statement.
    pub uncertainty_reported: bool,
    /// Why there is no uncertainty, for a result without a statement.
    pub missing: Uec0Reason,
    /// Where it comes from.
    pub basis: Basis,
}

impl ResultFacts {
    /// Whether the value is a deviation from a nominal one and not the whole: it is less than half of a nominal value
    /// that is known, or else its lower limit is below zero and it does not lie more than ten times farther out than
    /// the limits.
    pub fn is_deviation(&self) -> bool {
        let Ok(value) = &self.value else { return false };
        match &self.nominal {
            Some(nominal) if nominal.nearest != 0.0 => 2.0 * value.nearest.abs() < nominal.nearest.abs(),
            _ => {
                let below = matches!(&self.limits, Ok((Some(lower), _)) if lower.nearest < 0.0);
                below && !self.limits_are_deviations()
            }
        }
    }

    /// Whether the limits are deviations from the nominal value and the value is a whole length, such as 300.001 with
    /// -0.01 and 0.01: the nominal value that the file states, or without one the value beside a lower limit below zero,
    /// lies more than ten times farther out than both. Read as sizes such limits would reject every part.
    pub fn limits_are_deviations(&self) -> bool {
        let (Ok(value), Ok((lower, upper))) = (&self.value, &self.limits) else { return false };
        let ends = || [lower, upper].into_iter().flatten().map(|l| l.nearest);
        let Some(widest) = ends().map(f64::abs).reduce(f64::max) else { return false };
        match &self.nominal {
            Some(nominal) if nominal.nearest != 0.0 => {
                nominal.nearest.abs() > 10.0 * widest && 2.0 * value.nearest.abs() >= nominal.nearest.abs()
            }
            _ => upper.is_some() && ends().any(|l| l < 0.0) && value.nearest.abs() > 10.0 * widest,
        }
    }
}

/// A result that was removed with its stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The characteristic, as [`Characteristic::id`].
    pub characteristic: String,
    /// Its ID.
    pub id: String,
    /// What it was known by, as [`ResultFacts::known_as`].
    pub known_as: Vec<Digest>,
}

/// What the host cannot answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultsError {
    /// No such characteristic.
    CharNotFound,
    /// No such result.
    ResultNotFound,
    /// Several results have this ID or characteristic; one has to be named.
    ResultAmbiguous,
    /// The ID is one in several plans. Which is meant is for the caller to say.
    InSeveralPlans {
        /// The project-wide IDs.
        places: Vec<String>,
    },
    /// Only another plan than that of the active stage has the ID.
    InOtherPlan {
        /// The project-wide ID.
        place: String,
    },
    /// The text is no decimal number.
    NotANumber,
    /// The unit is missing or none of the catalogue.
    UnitUnknown,
    /// The unit is π times a ratio, so a limit in it has no exact decimal.
    UnitNotExact,
    /// The host failed.
    Host(String),
}

impl ResultsError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            ResultsError::CharNotFound => "char_not_found",
            ResultsError::ResultNotFound => "result_not_found",
            ResultsError::ResultAmbiguous => "result_ambiguous",
            ResultsError::InSeveralPlans { .. } => "in_several_plans",
            ResultsError::InOtherPlan { .. } => "in_other_plan",
            ResultsError::NotANumber => "invalid_number",
            ResultsError::UnitUnknown => "unit_unknown",
            ResultsError::UnitNotExact => "unit_not_exact",
            ResultsError::Host(_) => "internal",
        }
    }
}

impl fmt::Display for ResultsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResultsError::InSeveralPlans { places } => {
                let shown: Vec<&str> = places.iter().take(10).map(String::as_str).collect();
                write!(f, "{}: name one of {} as it is here: {}", self.code(), places.len(), shown.join(", "))
            }
            ResultsError::InOtherPlan { place } => {
                write!(f, "{}: the plan of the active stage has none; the other one is {place}", self.code())
            }
            ResultsError::Host(e) => write!(f, "{}: {e}", self.code()),
            ResultsError::ResultAmbiguous => {
                write!(f, "{}: several results have this ID or characteristic; name one by its ID, or make its stage the active one", self.code())
            }
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for ResultsError {}

/// The characteristics and results of the project at the head of the call.
pub trait Results {
    /// The ID of every characteristic, in ascending order.
    fn characteristics(&self) -> Result<Vec<String>, ResultsError>;
    /// The plans, in ascending order: what the IDs of the characteristics begin with.
    fn plans(&self) -> Result<Vec<String>, ResultsError> {
        let all: BTreeSet<String> = self.characteristics()?.iter().map(|id| plan_of(id).to_owned()).collect();
        Ok(all.into_iter().collect())
    }
    /// The characteristic `id`, or [`ResultsError::CharNotFound`]. The ID may be the one within a plan,
    /// if only one plan has it; the answer has the project-wide one.
    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError>;
    /// The result `id` (see the module docs), or [`ResultsError::ResultNotFound`].
    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError>;
    /// The result of `characteristic` that is of the same measurement as `other`
    /// ([`ResultFacts::measurement`]), or [`ResultsError::ResultNotFound`]. What is active does not matter.
    fn result_beside(&self, characteristic: &str, other: &ResultFacts) -> Result<ResultFacts, ResultsError>;
    /// The statement with this digest that came with a result.
    fn stored_statement(&self, _digest: &Digest) -> Result<Option<UncertaintyStatement>, ResultsError> {
        Ok(None)
    }
    /// What names the measurements that are stored under exactly this ID: a file imported into two stages gives two
    /// results with one ID.
    fn digests(&self, id: &str) -> Result<Vec<Digest>, ResultsError> {
        Ok(self.result(id)?.known_as)
    }
    /// The results of stages that were removed. They are decided no more, but somebody has seen them, and the same file
    /// can be imported again.
    fn removed(&self) -> Result<Vec<Removed>, ResultsError> {
        Ok(Vec::new())
    }
    /// The files, by SHA-256 and in ascending order, from which the project has the same value of the characteristic of
    /// `result` for the same part under another ID. It can be another measurement or a file that was changed.
    fn same_value_from(&self, _result: &ResultFacts) -> Result<Vec<Digest>, ResultsError> {
        Ok(Vec::new())
    }
    /// Whether the result with exactly this ID comes from another program. A host with many results
    /// answers this without reading the result.
    fn is_transcribed(&self, id: &str) -> Result<bool, ResultsError> {
        Ok(matches!(self.result(id)?.basis, Basis::Transcribed { .. }))
    }
}

/// The value `text` in `unit` as [`Si`]. The unit must be one of `quantity`.
pub fn to_si(
    text: &str,
    unit: &str,
    quantity: Quantity,
    catalogue: &dyn QuantityCatalogue,
) -> Result<Si, ResultsError> {
    if !catalogue.accepts(quantity.kind(), unit) {
        return Err(ResultsError::UnitUnknown);
    }
    let factor = catalogue.factor(unit).ok_or(ResultsError::UnitUnknown)?;
    let value = Decimal::parse(text).map_err(|_| ResultsError::NotANumber)?;
    if factor.times_pi {
        let decimal = value.mul(&with_pi(factor.ratio)?).map_err(|_| ResultsError::UnitNotExact)?;
        let nearest = decimal.to_f64().map_err(|_| ResultsError::NotANumber)?;
        return Ok(Si { decimal, nearest });
    }
    // num / den as a decimal: den has to become a power of ten.
    let (mut num, mut den, mut tens) = (u128::from(factor.ratio.num()), factor.ratio.den(), 0_i32);
    while den > 1 {
        let (by, times) = match (den % 10, den % 2, den % 5) {
            (0, _, _) => (10, 1),
            (_, 0, _) => (2, 5),
            (_, _, 0) => (5, 2),
            _ => return Err(ResultsError::UnitNotExact),
        };
        den /= by;
        num = num.checked_mul(times).ok_or(ResultsError::UnitNotExact)?;
        tens -= 1;
    }
    let decimal =
        Decimal::new(false, num, tens).and_then(|factor| value.mul(&factor)).map_err(|_| ResultsError::NotANumber)?;
    let nearest = decimal.to_f64().map_err(|_| ResultsError::NotANumber)?;
    Ok(Si { decimal, nearest })
}

/// `ratio` times pi to 20 digits. Two values in the same unit compare as they were written, because both are multiplied
/// by the same number; beside a value in another unit it is wrong by 1 part in 10^20 at most, which no binary64 shows.
fn with_pi(ratio: Rational) -> Result<Decimal, ResultsError> {
    // 31 digits.
    const PI: u128 = 3_141_592_653_589_793_238_462_643_383_279;
    let (mut coeff, mut tens) =
        (PI.checked_mul(ratio.num().into()).ok_or(ResultsError::UnitNotExact)? / u128::from(ratio.den()), -30_i32);
    // As long as there are more than 20 digits.
    while coeff >= 100_000_000_000_000_000_000 {
        let next = coeff / 10;
        // The last digit that goes is rounded.
        coeff = if next < 100_000_000_000_000_000_000 { (coeff + 5) / 10 } else { next };
        tens += 1;
    }
    Decimal::new(false, coeff, tens).map_err(|_| ResultsError::UnitNotExact)
}

/// A binary64 as the shortest decimal that reads back as the same number.
pub fn shortest(x: f64) -> String {
    format!("{x:?}")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn limits_that_no_size_can_have_are_deviations() {
        let si = |x: f64| Si { decimal: Decimal::parse(&format!("{x}")).unwrap(), nearest: x };
        let facts = |value: f64, nominal: Option<f64>, lower: Option<f64>, upper: Option<f64>| ResultFacts {
            value: Ok(si(value)),
            nominal: nominal.map(si),
            limits: Ok((lower.map(si), upper.map(si))),
            id: String::new(),
            digest: Digest::from_bytes([0; 32]),
            known_as: Vec::new(),
            part: String::new(),
            measurement: String::new(),
            characteristic: Characteristic {
                id: String::new(),
                quantity: None,
                dialect: None,
                results: Vec::new(),
                part_unclear: false,
                limits_differ: false,
            },
            quantity: None,
            statement: None,
            earlier: Vec::new(),
            uncertainty_reported: false,
            missing: Uec0Reason::UMissing,
            basis: Basis::Evaluated,
        };
        for (value, nominal, lower, upper, deviations, deviation) in [
            (300.001, Some(300.0), Some(-0.01), Some(0.01), true, false),
            // A fit has both deviations above zero, and one limit can be missing.
            (300.015, Some(300.0), Some(0.01), Some(0.02), true, false),
            (300.015, Some(300.0), None, Some(0.02), true, false),
            (300.001, None, Some(-0.01), Some(0.01), true, false),
            (300.001, Some(300.0), Some(299.99), Some(300.01), false, false),
            // The value is a deviation as the limits are, or a form with the size of its feature beside it.
            (0.004, Some(300.0), Some(-0.01), Some(0.01), false, true),
            (0.004, None, Some(-0.01), Some(0.01), false, true),
            (0.03, None, None, Some(0.0001), false, false),
            (-300.0, Some(-300.0), Some(-300.1), Some(-299.9), false, false),
            // A coordinate near zero, and a value without limits.
            (0.05, Some(0.0), Some(-0.1), Some(0.1), false, true),
            (300.0, Some(300.0), None, None, false, false),
        ] {
            let f = facts(value, nominal, lower, upper);
            assert_eq!((f.limits_are_deviations(), f.is_deviation()), (deviations, deviation), "{value} {nominal:?}");
        }
    }
}
