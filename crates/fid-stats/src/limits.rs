//! Shewhart control limits and the statistics shared with capability estimates
//! (`RPT.STATS.SPC.LIM`, REQ-001 to -005). Method reference: Shewhart (1931).
//!
//! Each reduction follows data-set or subgroup order. The grand mean is the
//! mean of subgroup means; all complete groups have the same size. Each sample
//! standard deviation uses a second pass over the residuals with divisor n − 1.
//! The limits use the shipped, rounded factors, whose review status travels
//! with the command result.

use crate::{
    constants, subgroup::blocks, Lines, SpcConstants, StatsError, SubgroupExclusion, SubgroupMode, Subgrouping,
    SPC_MAX_N, SPC_MIN_N,
};
use fid_num::{f, red};

/// Paired location and dispersion charts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartType {
    /// Means and ranges.
    XbarR,
    /// Means and sample standard deviations.
    XbarS,
    /// Individual observations and successive moving ranges.
    Imr,
}

impl ChartType {
    /// Chart identifier in control-limit records.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::XbarR => "XBAR_R",
            Self::XbarS => "XBAR_S",
            Self::Imr => "IMR",
        }
    }

    /// Validate the subgroup size, then return the table row. A moving
    /// range spans two consecutive individuals, so I-MR uses row 2.
    pub fn constants_n(self, n: u8) -> Result<u8, StatsError> {
        match (self, n) {
            (Self::Imr, 1) => Ok(2),
            (_, 1) => Err(StatsError::ChartNeedsSubgroups),
            (Self::Imr, SPC_MIN_N..=SPC_MAX_N) => Err(StatsError::ChartNeedsIndividuals),
            (_, SPC_MIN_N..=SPC_MAX_N) => Ok(n),
            _ => Err(StatsError::SubgroupSizeUnsupported { n }),
        }
    }
}

/// Points and aggregate statistics in used-subgroup order. Constructed only
/// from validated data by [`subgroup_stats`].
#[derive(Debug, Clone, PartialEq)]
pub struct SubgroupStats {
    pub(crate) n: u8,
    pub(crate) means: Vec<f64>,
    pub(crate) ranges: Vec<f64>,
    pub(crate) sds: Vec<f64>,
    pub(crate) moving_ranges: Vec<f64>,
    pub(crate) moving_range_ends: Vec<u32>,
    pub(crate) grand_mean: f64,
    pub(crate) rbar: Option<f64>,
    pub(crate) sbar: Option<f64>,
    pub(crate) mrbar: Option<f64>,
}

impl SubgroupStats {
    /// Common subgroup size, 1 for individuals.
    pub fn n(&self) -> u8 {
        self.n
    }

    /// Subgroup means or the observations themselves for individuals.
    pub fn means(&self) -> &[f64] {
        &self.means
    }

    /// Within-subgroup ranges, empty for individuals.
    pub fn ranges(&self) -> &[f64] {
        &self.ranges
    }

    /// Within-subgroup sample standard deviations, empty for individuals.
    pub fn sds(&self) -> &[f64] {
        &self.sds
    }

    /// Absolute differences of adjacent individuals, empty for larger groups.
    pub fn moving_ranges(&self) -> &[f64] {
        &self.moving_ranges
    }

    /// For each moving range, the index of the later of its two observations. Two observations with
    /// an excluded reading between them have no range.
    pub fn moving_range_ends(&self) -> &[u32] {
        &self.moving_range_ends
    }

    /// Mean of the location points.
    pub fn grand_mean(&self) -> f64 {
        self.grand_mean
    }

    /// Mean range, absent for individuals.
    pub fn rbar(&self) -> Option<f64> {
        self.rbar
    }

    /// Mean sample standard deviation, absent for individuals.
    pub fn sbar(&self) -> Option<f64> {
        self.sbar
    }

    /// Mean moving range, defined only for at least two individuals.
    pub fn mrbar(&self) -> Option<f64> {
        self.mrbar
    }
}

/// Control lines for both panels of one chart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimitValues {
    /// X-bar or individual chart.
    pub location: Lines,
    /// Range, sample standard deviation or moving-range chart.
    pub dispersion: Lines,
}

// The partition is public input. Never count a repeated index twice or
// silently drop a point, including points in excluded groups.
fn check_partition(groups: &Subgrouping, count: u32, n: usize) -> Result<(), StatsError> {
    let by_piece = matches!(groups.mode, SubgroupMode::ByPiece(_));
    if groups.groups.iter().any(|g| g.len() != n) {
        return Err(StatsError::InvalidSubgrouping);
    }
    for (g, reason) in &groups.excluded {
        let valid = match reason {
            SubgroupExclusion::IncompleteSubgroup => !g.is_empty() && g.len() < n,
            SubgroupExclusion::OversizedSubgroup => by_piece && g.len() > n,
        };
        if !valid {
            return Err(StatsError::InvalidSubgrouping);
        }
    }

    let used = groups.groups.iter();
    let excluded = groups.excluded.iter().map(|(g, _)| g);
    if !by_piece {
        // Consecutive blocks. Which of them are short follows from the gaps alone.
        let size = u8::try_from(n).map_err(|_| StatsError::InvalidSubgrouping)?;
        if !groups.gaps.is_sorted() {
            return Err(StatsError::InvalidSubgrouping);
        }
        let (blocks, short) = blocks(count, &groups.gaps, size)?;
        if blocks != groups.groups || short != groups.excluded {
            return Err(StatsError::InvalidSubgrouping);
        }
        return Ok(());
    }

    // Piece groups can interleave. Both lists preserve first-occurrence
    // order, and the points of each piece stay in data-set order.
    if !used.clone().map(|g| g.first()).is_sorted() || !excluded.clone().map(|g| g.first()).is_sorted() {
        return Err(StatsError::InvalidSubgrouping);
    }
    let mut seen = vec![false; count as usize];
    for g in used.chain(excluded) {
        if !g.is_sorted() {
            return Err(StatsError::InvalidSubgrouping);
        }
        for &index in g {
            let slot = seen.get_mut(index as usize).ok_or(StatsError::InvalidSubgrouping)?;
            if *slot {
                return Err(StatsError::InvalidSubgrouping);
            }
            *slot = true;
        }
    }
    if seen.contains(&false) {
        return Err(StatsError::InvalidSubgrouping);
    }
    Ok(())
}

pub(crate) fn mean(values: &[f64]) -> Result<f64, StatsError> {
    // A sum rounded before division can move an identical observation by
    // one ulp (e.g. three copies of 0.1), inventing a nonzero spread.
    if let Some(&first) = values.first() {
        if first.is_finite() && values.iter().all(|x| x.to_bits() == first.to_bits()) {
            return Ok(first);
        }
    }
    red::mean(values).map_err(|_| StatsError::NonFiniteResult)
}

/// Compute subgroup statistics. The slice includes the values at excluded
/// indices. A non-finite input reports its original index even in a short tail.
/// With no complete groups there are no statistics to return.
pub fn subgroup_stats(values: &[f64], groups: &Subgrouping) -> Result<SubgroupStats, StatsError> {
    let n = groups.mode.size()?;
    let count = u32::try_from(values.len()).map_err(|_| StatsError::TooManyPoints)?;
    if let Some(index) = values.iter().position(|x| !x.is_finite()) {
        return Err(StatsError::NonFinite { index });
    }
    check_partition(groups, count, usize::from(n))?;
    let k = groups.groups.len();
    if k == 0 {
        return Err(StatsError::InsufficientData);
    }
    if n == 1 {
        let pairs = values.iter().zip(values.iter().skip(1)).zip(1u32..);
        let (moving_ranges, moving_range_ends): (Vec<_>, Vec<_>) =
            pairs.filter(|(_, end)| groups.follows_directly(*end)).map(|((a, b), end)| ((b - a).abs(), end)).unzip();
        let mrbar = if moving_ranges.is_empty() { None } else { Some(mean(&moving_ranges)?) };
        return Ok(SubgroupStats {
            n,
            means: values.to_vec(),
            ranges: Vec::new(),
            sds: Vec::new(),
            moving_ranges,
            moving_range_ends,
            grand_mean: mean(values)?,
            rbar: None,
            sbar: None,
            mrbar,
        });
    }

    let mut means = Vec::with_capacity(k);
    let mut ranges = Vec::with_capacity(k);
    let mut sds = Vec::with_capacity(k);
    let mut sample = Vec::with_capacity(usize::from(n));
    for group in &groups.groups {
        sample.clear();
        for &index in group {
            sample.push(*values.get(index as usize).ok_or(StatsError::InvalidSubgrouping)?);
        }
        let centre = mean(&sample)?;
        let mut low = *sample.first().ok_or(StatsError::InvalidSubgrouping)?;
        let mut high = low;
        for x in &mut sample {
            low = f::total_min(low, *x).map_err(|_| StatsError::NonFiniteResult)?;
            high = f::total_max(high, *x).map_err(|_| StatsError::NonFiniteResult)?;
            *x -= centre;
        }
        let ss = red::sum_sq(&sample).map_err(|_| StatsError::NonFiniteResult)?;
        let sd = f::sqrt(ss / f64::from(n - 1)).map_err(|_| StatsError::NonFiniteResult)?;
        means.push(centre);
        ranges.push(high - low);
        sds.push(sd);
    }
    Ok(SubgroupStats {
        n,
        grand_mean: mean(&means)?,
        rbar: Some(mean(&ranges)?),
        sbar: Some(mean(&sds)?),
        mrbar: None,
        means,
        ranges,
        sds,
        moving_ranges: Vec::new(),
        moving_range_ends: Vec::new(),
    })
}

/// Compute the paired limits using the matching released constants. The
/// command applies its minimum-count policy separately. Zero spread yields
/// coincident limits; judging run rules on those lines is a separate decision.
pub fn limits(stats: &SubgroupStats, chart: ChartType, k: &SpcConstants) -> Result<LimitValues, StatsError> {
    let row_n = chart.constants_n(stats.n)?;
    if *k != constants(row_n)? {
        return Err(StatsError::ConstantsMismatch);
    }
    let row = k.row;
    let (spread, factor, lower, upper) = match chart {
        ChartType::XbarR => (stats.rbar, row.a2, row.d3_factor.value(), row.d4),
        ChartType::XbarS => (stats.sbar, row.a3, row.b3.value(), row.b4),
        ChartType::Imr => (stats.mrbar, row.e2.ok_or(StatsError::ConstantsMismatch)?, 0.0, row.d4),
    };
    let spread = spread.ok_or(StatsError::InsufficientData)?;
    let centre = stats.grand_mean;
    let delta = factor.value() * spread;
    let location = Lines { centre, lcl: centre - delta, ucl: centre + delta };
    let dispersion = Lines { centre: spread, lcl: lower * spread, ucl: upper.value() * spread };
    if ![location.lcl, location.ucl, dispersion.lcl, dispersion.ucl].iter().all(|x| x.is_finite()) {
        return Err(StatsError::NonFiniteResult);
    }
    Ok(LimitValues { location, dispersion })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subgroup;
    use SubgroupMode::{ByPiece, FixedSize, Individuals};

    #[test]
    fn interleaved_pieces_keep_first_occurrence_order_and_skip_exclusions() -> Result<(), StatsError> {
        let partition = subgroup(&[9, 7, 0, 7, 9, 9, 7], ByPiece(3))?;
        let stats = subgroup_stats(&[10., 1., -500., 3., 11., 12., 5.], &partition)?;
        assert_eq!(stats.means(), &[11., 3.]);
        assert_eq!(stats.ranges(), &[2., 4.]);
        assert_eq!(stats.sds(), &[1., 2.]);
        assert_eq!(stats.grand_mean(), 7.);
        assert_eq!(stats.rbar(), Some(3.));
        assert_eq!(stats.sbar(), Some(1.5));
        assert_eq!(stats.mrbar(), None);
        assert!(stats.moving_ranges().is_empty());
        Ok(())
    }

    #[test]
    fn sample_variance_uses_residuals_even_at_large_offsets() -> Result<(), StatsError> {
        let partition = subgroup(&[0; 3], FixedSize(3))?;
        let base = 1_000_000_000_000.;
        let stats = subgroup_stats(&[base - 1., base, base + 1.], &partition)?;
        assert_eq!(stats.grand_mean(), base);
        assert_eq!(stats.sds(), &[1.]);
        Ok(())
    }

    #[test]
    fn individual_points_need_a_pair_for_moving_range() -> Result<(), StatsError> {
        let stats = subgroup_stats(&[8.], &subgroup(&[0], Individuals)?)?;
        assert_eq!(stats.means(), &[8.]);
        assert!(stats.sds().is_empty());
        assert_eq!(stats.mrbar(), None);
        assert_eq!(limits(&stats, ChartType::Imr, &constants(2)?), Err(StatsError::InsufficientData));
        let stats = subgroup_stats(&[8., 3., 11.], &subgroup(&[0; 3], Individuals)?)?;
        assert_eq!(stats.moving_ranges(), &[5., 8.]);
        assert_eq!(stats.mrbar(), Some(6.5));
        assert_eq!(stats.rbar(), None);
        assert_eq!(stats.sbar(), None);
        Ok(())
    }

    #[test]
    fn larger_subgroups_use_positive_lower_range_factor() -> Result<(), StatsError> {
        let stats = subgroup_stats(&[0., 1., 2., 3., 4., 5., 6., 7.], &subgroup(&[0; 8], FixedSize(8))?)?;
        let k = constants(8)?;
        let lines = limits(&stats, ChartType::XbarR, &k)?;
        assert!(lines.dispersion.lcl > 0.);
        assert_eq!(lines.dispersion.lcl, k.row.d3_factor.value() * 7.);
        assert_eq!(lines.dispersion.ucl, k.row.d4.value() * 7.);
        Ok(())
    }

    #[test]
    fn repeated_decimal_readings_have_zero_spread() -> Result<(), StatsError> {
        let stats = subgroup_stats(&[0.1; 9], &subgroup(&[0; 9], FixedSize(3))?)?;
        assert_eq!(stats.grand_mean(), 0.1);
        assert_eq!(stats.sds(), &[0.; 3]);
        for id in ["sbar_c4@1", "pooled_sd@1"] {
            assert_eq!(crate::within_sigma(&stats, crate::EstimatorId::new(id)?)?.sigma, 0.);
        }
        let imr = subgroup_stats(&[0.1; 3], &subgroup(&[0; 3], Individuals)?)?;
        assert_eq!(imr.grand_mean(), 0.1);
        assert_eq!(imr.mrbar(), Some(0.));
        Ok(())
    }

    #[test]
    fn zero_spread_is_distinct_from_too_few_points() -> Result<(), StatsError> {
        let stats = subgroup_stats(&[9.; 4], &subgroup(&[0; 4], FixedSize(2))?)?;
        for chart in [ChartType::XbarR, ChartType::XbarS] {
            let lines = limits(&stats, chart, &constants(2)?)?;
            assert_eq!(lines.location, Lines { centre: 9., lcl: 9., ucl: 9. });
            assert_eq!(lines.dispersion, Lines { centre: 0., lcl: 0., ucl: 0. });
        }
        assert_eq!(subgroup_stats(&[9.], &subgroup(&[0], FixedSize(2))?), Err(StatsError::InsufficientData));
        Ok(())
    }

    #[test]
    fn chart_and_table_must_match_subgroups() -> Result<(), StatsError> {
        let pair = subgroup_stats(&[1., 2.], &subgroup(&[0; 2], FixedSize(2))?)?;
        let individuals = subgroup_stats(&[1., 2.], &subgroup(&[0; 2], Individuals)?)?;
        let k = constants(2)?;
        assert_eq!(limits(&pair, ChartType::Imr, &k), Err(StatsError::ChartNeedsIndividuals));
        for chart in [ChartType::XbarR, ChartType::XbarS] {
            assert_eq!(limits(&individuals, chart, &k), Err(StatsError::ChartNeedsSubgroups));
            assert_eq!(limits(&pair, chart, &constants(3)?), Err(StatsError::ConstantsMismatch));
        }
        let wrong = SpcConstants { table_version: "unknown", ..k };
        assert_eq!(limits(&individuals, ChartType::Imr, &wrong), Err(StatsError::ConstantsMismatch));
        Ok(())
    }

    #[test]
    fn invalid_partition_never_silently_changes_the_sample() -> Result<(), StatsError> {
        let values = [0., 1., 2., 3., 4.];
        let original = subgroup(&[1, 2, 1, 2, 3], ByPiece(2))?;
        for groups in [
            vec![vec![0, 2], vec![1, 5]], // out of bounds
            vec![vec![0, 2], vec![1, 4]], // overlaps excluded
            vec![vec![1, 3], vec![0, 2]], // wrong first occurrence
            vec![vec![2, 0], vec![1, 3]], // reversed piece
            vec![vec![0, 2]],             // missing indices
            vec![vec![0, 2], vec![1, 1]], // duplicate
            vec![vec![0], vec![1, 2, 3]], // wrong sizes
        ] {
            let bad = Subgrouping { groups, ..original.clone() };
            assert_eq!(subgroup_stats(&values, &bad), Err(StatsError::InvalidSubgrouping));
        }
        let fixed = Subgrouping { mode: FixedSize(2), ..original.clone() };
        assert_eq!(subgroup_stats(&values, &fixed), Err(StatsError::InvalidSubgrouping));
        let bad = Subgrouping { excluded: vec![(vec![4], SubgroupExclusion::OversizedSubgroup)], ..original };
        assert_eq!(subgroup_stats(&values, &bad), Err(StatsError::InvalidSubgrouping));
        Ok(())
    }

    #[test]
    fn invalid_inputs_and_arithmetic_overflow_are_distinct() -> Result<(), StatsError> {
        let groups = subgroup(&[0; 3], FixedSize(2))?;
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(subgroup_stats(&[1., 2., bad], &groups), Err(StatsError::NonFinite { index: 2 }));
        }
        assert_eq!(subgroup_stats(&[1e200, -1e200, 0.], &groups), Err(StatsError::NonFiniteResult));
        let individuals = subgroup(&[0; 2], Individuals)?;
        assert_eq!(subgroup_stats(&[f64::MAX, -f64::MAX], &individuals), Err(StatsError::NonFiniteResult));
        let stats = subgroup_stats(&[0., f64::MAX], &individuals)?;
        assert_eq!(limits(&stats, ChartType::Imr, &constants(2)?), Err(StatsError::NonFiniteResult));
        Ok(())
    }
}
