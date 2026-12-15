//! The single subtraction used by part comparison (RPT.STATS.CMP.DIFF).

use crate::StatsError;

/// Subtract two readings after the caller has matched their units. Preserve
/// the sign of zero and reject a result outside the finite binary64 range.
pub fn difference(a: f64, b: f64) -> Result<f64, StatsError> {
    if !a.is_finite() {
        return Err(StatsError::NonFinite { index: 0 });
    }
    if !b.is_finite() {
        return Err(StatsError::NonFinite { index: 1 });
    }
    let diff = a - b;
    if diff.is_finite() {
        Ok(diff)
    } else {
        Err(StatsError::NonFiniteResult)
    }
}
