//! What the uncertainty and decision commands read of a project: its characteristics and its
//! results. The host gives them ([`Results`]); nothing here computes a value of record.
//!
//! [`Results::result`] takes the text of a call. It is the ID of a result, or the ID of a
//! characteristic that has exactly one result, which is what people have at hand.
//!
//! [`to_si`] turns an authored value into the exact decimal and the nearest binary64 of the
//! coherent SI unit. Units that are π times a ratio (degrees) have no exact decimal, so a
//! tolerance in degrees cannot be decided on yet ([`ResultsError::UnitNotExact`]).

use fid_kunc::{Uec0Reason, UncertaintyStatement};
use fid_num::kdec::Decimal;
use fid_registry::QuantityCatalogue;
use std::fmt;

/// Longest ID of a characteristic or a result, in bytes.
pub const MAX_ID_BYTES: usize = 256;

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
    /// Its ID.
    pub id: String,
    /// Its quantity, if the project says.
    pub quantity: Option<Quantity>,
    /// Its dialect, if the project says.
    pub dialect: Option<Dialect>,
    /// The IDs of its results.
    pub results: Vec<String>,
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
    /// The characteristic it is a result of.
    pub characteristic: Characteristic,
    /// The value, or why it is no number.
    pub value: Result<Si, ResultsError>,
    /// The quantity of value and limits.
    pub quantity: Option<Quantity>,
    /// The limits, lower and upper, or why one is no number.
    pub limits: Result<(Option<Si>, Option<Si>), ResultsError>,
    /// The stored uncertainty statement.
    pub statement: Option<UncertaintyStatement>,
    /// Why there is no uncertainty, for a result without a statement.
    pub missing: Uec0Reason,
    /// Where it comes from.
    pub basis: Basis,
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
    /// The characteristic `id`, or [`ResultsError::CharNotFound`].
    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError>;
    /// The result `id` (see the module docs), or [`ResultsError::ResultNotFound`].
    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError>;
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
    if factor.times_pi {
        return Err(ResultsError::UnitNotExact);
    }
    let value = Decimal::parse(text).map_err(|_| ResultsError::NotANumber)?;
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

/// A binary64 as the shortest decimal that reads back as the same number.
pub fn shortest(x: f64) -> String {
    format!("{x:?}")
}
