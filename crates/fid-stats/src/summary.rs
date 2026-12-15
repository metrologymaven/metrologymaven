//! Descriptive statistics for an ordered characteristic (`RPT.STATS.DESC`).
//! The two-pass sample variance follows Chan, Golub and LeVeque (1983),
//! *Algorithms for Computing the Sample Variance: Analysis and Recommendations*.

use crate::StatsError;
use fid_num::{f, red};

pub const SUMMARY_ALGORITHM_ID: &str = "stats.desc.summary@1.0.0";

/// An unavailable statistic has no floating-point payload.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stat {
    Value(f64),
    InsufficientData,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SummaryValues {
    pub n: u64,
    pub mean: Stat,
    pub min: Stat,
    pub max: Stat,
    pub range: Stat,
    pub std_dev: Stat,
}

/// Two or more observations, with a finite range. Preserve the original
/// operation order for normal variances. A squared residual can overflow or
/// lose all precision even when the standard deviation is representable.
fn sample_sd(residuals: &mut [f64], range: f64) -> Result<f64, StatsError> {
    if range == 0.0 {
        return Ok(0.0);
    }
    let divisor = (residuals.len() - 1) as f64;
    if let Ok(ss) = red::sum_sq(residuals) {
        let variance = ss / divisor;
        if variance.is_normal() {
            return f::sqrt(variance).map_err(|_| StatsError::NonFiniteResult);
        }
    }

    // The largest residual is at least half the range. Scaling before
    // squaring keeps the reduction well resolved, even for subnormal ranges.
    for r in residuals.iter_mut() {
        *r /= range;
    }
    let ss = red::sum_sq(residuals).map_err(|_| StatsError::NonFiniteResult)?;
    let sd = f::sqrt(ss / divisor).map_err(|_| StatsError::NonFiniteResult)? * range;
    // Only a constant sample may be reported to capability as zero spread.
    if sd.is_finite() && sd > 0.0 {
        Ok(sd)
    } else {
        Err(StatsError::NonFiniteResult)
    }
}

/// Summarise used entries in data-set order. A singleton has no sample
/// standard deviation. With no entries, only the count is available.
pub fn summary(values: &[f64]) -> Result<SummaryValues, StatsError> {
    use Stat::{InsufficientData, Value};
    let Some(&first) = values.first() else {
        return Ok(SummaryValues {
            n: 0,
            mean: InsufficientData,
            min: InsufficientData,
            max: InsufficientData,
            range: InsufficientData,
            std_dev: InsufficientData,
        });
    };
    if let Some(index) = values.iter().position(|x| !x.is_finite()) {
        return Err(StatsError::NonFinite { index });
    }
    let mean = crate::limits::mean(values)?;
    let (mut min, mut max) = (first, first);
    let mut residuals = Vec::new();
    residuals.try_reserve_exact(values.len()).map_err(|_| StatsError::TooManyPoints)?;
    for &value in values {
        min = f::total_min(min, value).map_err(|_| StatsError::NonFiniteResult)?;
        max = f::total_max(max, value).map_err(|_| StatsError::NonFiniteResult)?;
        residuals.push(value - mean);
    }
    let range = max - min;
    if !range.is_finite() {
        return Err(StatsError::NonFiniteResult);
    }
    let std_dev = if values.len() == 1 { InsufficientData } else { Value(sample_sd(&mut residuals, range)?) };
    Ok(SummaryValues {
        n: values.len() as u64,
        mean: Value(mean),
        min: Value(min),
        max: Value(max),
        range: Value(range),
        std_dev,
    })
}
