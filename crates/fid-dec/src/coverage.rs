//! The expanded uncertainty a rule asks for.
//!
//! A guard band is `w = r U`, with U for [`K`] = 2 [unverified: the usual reading of JCGM 106, 8.3,
//! and `interpretation: provisional`]. People state U for other factors, and `U = 0.002 mm, k = 1`
//! and `U = 0.004 mm, k = 2` are the same knowledge, so both must give the same decision.
//!
//! By its definition `U = k u`, so `2 U / k` is `2 u` whatever the distribution is. What the
//! distribution decides is whether `2 u` covers what the author meant to cover. A k above 2 often
//! comes from few readings: with 2 degrees of freedom, k = 4.3 is needed for 95 %. Taking `2 u`
//! there would shrink the guard band to less than half and accept parts that it must not accept. So:
//!
//! | Declared | Used |
//! |---|---|
//! | k at most 2, without a probability | `2 u`, never less than the declared U |
//! | k above 2, without a probability | nothing: [`GuardU::Unknown`] |
//! | a probability of 95 % (to 95.5 %) | the larger of U and `2 u` |
//! | another probability that k has for a normal distribution, or a larger one | `2 u` |
//! | another probability that would need a smaller k if it were normal | nothing |
//!
//! "That k has for a normal distribution" allows 3 % [unverified], because k is rounded in use: 2 for
//! 95 %, 3 for 99.7 %. An evaluated statement with a k above 2 does not say its probability, and is
//! unknown as well.
//!
//! A Monte Carlo run has no U, because no k belongs to it, but an interval that covers a stated probability. If that is
//! at least 95 %, the distance from the value to its farther end is used as U: a guard band that wide is never too
//! narrow for the interval. The decision has the flag [`U_FROM_INTERVAL`].

use crate::DecError;
use fid_kunc::dist::{coverage_factor, P_MAX, P_MIN};
use fid_kunc::{Expanded, Method, UncertaintyStatement};
use fid_num::kdec::Decimal;

/// The coverage factor of the U in a rule.
pub const K: f64 = 2.0;
/// How far a stated k may be above that of the normal distribution.
const ROUNDING: f64 = 1.03;

/// The uncertainty for a rule.
#[derive(Debug, Clone, PartialEq)]
pub enum GuardU {
    /// The statement has no U.
    None,
    /// The statement does not say enough to know it.
    Unknown,
    /// The statement with U for k = 2, and that U as the decimal it was declared as.
    Known { statement: Box<UncertaintyStatement>, decimal: Option<Decimal> },
}

/// 15 significant digits, which every binary64 can hold: `2 U / k` for two ways to state one u can
/// differ in the last bit, and at the edge of a guard band that would be another decision.
fn digits15(x: f64) -> Result<Decimal, DecError> {
    Decimal::parse(&format!("{x:.14e}")).map_err(|_| DecError::NotEvaluable { code: "uncertainty_out_of_range" })
}

/// The U of a guard band is the farther end of a coverage interval.
pub const U_FROM_INTERVAL: &str = "u_from_interval";

/// `statement` with the distance from `y` to the farther end of its interval as U.
fn from_interval(statement: &UncertaintyStatement, y: Option<f64>) -> GuardU {
    let Some(i) = statement.interval() else { return GuardU::None };
    let Some(y) = y.filter(|_| i.p >= 0.95) else { return GuardU::Unknown };
    let (above, below) = (i.high - y, y - i.low);
    let mut parts = statement.to_parts();
    parts.expanded = Some(Expanded { value: if above > below { above } else { below }, k: K });
    match UncertaintyStatement::new(parts) {
        Ok(statement) => GuardU::Known { statement: Box::new(statement), decimal: None },
        Err(_) => GuardU::Unknown,
    }
}

/// The uncertainty a rule uses for `statement`, whose U was declared to cover `p`. `y` is the value of the result.
pub fn guard_uncertainty(statement: &UncertaintyStatement, p: Option<f64>, y: Option<f64>) -> Result<GuardU, DecError> {
    let Some(Expanded { value, k }) = statement.expanded() else { return Ok(from_interval(statement, y)) };
    let written = statement.method() == Some(Method::Declared);
    let exactly = |x: f64| -> Result<Option<Decimal>, DecError> {
        if !written {
            return Ok(None);
        }
        let shortest = Decimal::parse(&format!("{x:e}"));
        shortest.map(Some).map_err(|_| DecError::NotEvaluable { code: "uncertainty_out_of_range" })
    };
    let as_stated = |x: f64| -> Result<GuardU, DecError> {
        Ok(GuardU::Known { statement: Box::new(statement.clone()), decimal: exactly(x)? })
    };
    let scaled = || -> Result<GuardU, DecError> {
        if k == K {
            return as_stated(value);
        }
        let decimal = digits15(K * value / k)?;
        let wide = decimal.to_f64().map_err(|_| DecError::NotEvaluable { code: "uncertainty_out_of_range" })?;
        let mut parts = statement.to_parts();
        parts.expanded = Some(Expanded { value: wide, k: K });
        let statement = UncertaintyStatement::new(parts).map_err(|_| DecError::Internal("uncertainty for k = 2"))?;
        Ok(GuardU::Known { statement: Box::new(statement), decimal: written.then_some(decimal) })
    };
    let Some(p) = p else {
        return if k <= K { scaled() } else { Ok(GuardU::Unknown) };
    };
    if (0.95..=0.955).contains(&p) {
        return if k > K { as_stated(value) } else { scaled() };
    }
    if !(P_MIN..=P_MAX).contains(&p) {
        return Ok(GuardU::Unknown);
    }
    let normal = coverage_factor(p, None).map_err(|_| DecError::NotEvaluable { code: "coverage" })?;
    if k <= normal * ROUNDING {
        scaled()
    } else {
        Ok(GuardU::Unknown)
    }
}
