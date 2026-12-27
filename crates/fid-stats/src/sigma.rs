//! Within-subgroup standard deviation for capability indices (`RPT.STATS.CAP.SIGMA`).
//! All estimators operate on the subgroups already used by the control chart.

use crate::{constants, BadInput, EstimatorId, StatsError, SubgroupStats, TableRef};
use fid_num::{f, red};

/// The estimate and the provenance needed to reproduce it.
#[derive(Debug, Clone, PartialEq)]
pub struct SigmaEstimate {
    /// Estimated within-subgroup standard deviation, in the input unit.
    pub sigma: f64,
    /// The requested estimator, including its major version.
    pub estimator: EstimatorId,
    /// The constants actually used. The pooled estimator uses no table.
    pub constants: Option<TableRef>,
}

/// Estimate within-subgroup spread without choosing a default estimator.
///
/// `mrbar_d2@1` requires individuals and at least one moving range. The other
/// estimators require complete subgroups of size 2 through 25. A mismatched
/// grouping returns `stats.estimator_mismatch`, even for groups of size two:
/// disjoint pairs are distinct from overlapping moving ranges.
pub fn within_sigma(stats: &SubgroupStats, estimator: EstimatorId) -> Result<SigmaEstimate, StatsError> {
    let (sigma, table) = match estimator.as_str() {
        "mrbar_d2@1" => {
            if stats.n != 1 {
                return Err(StatsError::EstimatorMismatch);
            }
            let k = constants(2)?;
            let mrbar = stats.mrbar.ok_or(StatsError::InsufficientData)?;
            (mrbar / k.row.d2.value(), Some(TableRef::from(&k)))
        }
        "rbar_d2@1" | "sbar_c4@1" | "pooled_sd@1" if stats.n == 1 => {
            return Err(StatsError::EstimatorMismatch);
        }
        "rbar_d2@1" | "sbar_c4@1" => {
            let k = constants(stats.n)?;
            let (average, factor) =
                if estimator.as_str() == "rbar_d2@1" { (stats.rbar, k.row.d2) } else { (stats.sbar, k.row.c4) };
            (average.ok_or(StatsError::InsufficientData)? / factor.value(), Some(TableRef::from(&k)))
        }
        "pooled_sd@1" => (pooled_sd(stats)?, None),
        _ => return Err(StatsError::BadCapabilityInput { reason: BadInput::BadEstimatorId }),
    };
    if !sigma.is_finite() {
        return Err(StatsError::NonFiniteResult);
    }
    Ok(SigmaEstimate { sigma, estimator, constants: table })
}

// SPC.SUB admits only complete subgroups of a single size. Keep the weighted
// reduction order of REQ-002, including the rounding of each squared deviation
// before multiplication. Reuse the scratch space for the degrees of freedom.
fn pooled_sd(stats: &SubgroupStats) -> Result<f64, StatsError> {
    if stats.sds.is_empty() {
        return Err(StatsError::InsufficientData);
    }
    let weight = f64::from(stats.n) - 1.0;
    let mut terms: Vec<_> = stats.sds.iter().map(|s| weight * (s * s)).collect();
    let numerator = red::sum(&terms).map_err(|_| StatsError::NonFiniteResult)?;
    terms.fill(weight);
    let denominator = red::sum(&terms).map_err(|_| StatsError::NonFiniteResult)?;
    let variance = numerator / denominator;
    if variance < f64::MIN_POSITIVE {
        // Preserve the weighted reduction when the variance underflows.
        // A constant group still contributes its full weight to the divisor.
        let mut scale = 0.0;
        for &sd in &stats.sds {
            scale = f::total_max(scale, sd).map_err(|_| StatsError::NonFiniteResult)?;
        }
        if scale == 0.0 {
            return Ok(0.0);
        }
        // Changing only the exponent avoids rounding both the division
        // and the subsequent rescaling. Subnormals use the smallest normal.
        let exponent = scale.to_bits() & 0x7ff0_0000_0000_0000;
        let scale = if exponent == 0 { f64::MIN_POSITIVE } else { f64::from_bits(exponent) };
        for (term, &sd) in terms.iter_mut().zip(&stats.sds) {
            let x = sd / scale;
            *term = weight * (x * x);
        }
        let scaled = red::sum(&terms).map_err(|_| StatsError::NonFiniteResult)?;
        let result = scale * f::sqrt(scaled / denominator).map_err(|_| StatsError::NonFiniteResult)?;
        if result == 0.0 {
            return Err(StatsError::NonFiniteResult);
        }
        return Ok(result);
    }
    f::sqrt(variance).map_err(|_| StatsError::NonFiniteResult)
}
