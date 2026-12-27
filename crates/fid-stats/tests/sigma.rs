//! Acceptance and reduction-order tests for `RPT.STATS.CAP.SIGMA`.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use fid_num::f::sqrt;
use fid_stats::{
    subgroup, subgroup_stats, within_sigma, BadInput, EstimatorId, ReviewStatus, SigmaEstimate, StatsError,
    SubgroupMode, SubgroupStats, TableRef,
};

fn stats(values: &[f64], mode: SubgroupMode) -> SubgroupStats {
    let groups = subgroup(&vec![(); values.len()], mode).unwrap();
    subgroup_stats(values, &groups).unwrap()
}

fn estimate(stats: &SubgroupStats, name: &str) -> Result<SigmaEstimate, StatsError> {
    within_sigma(stats, EstimatorId::new(name)?)
}

fn check_corrected(stats: &SubgroupStats, name: &str, expected: f64) {
    let result = estimate(stats, name).unwrap();
    assert_eq!(result.sigma.to_bits(), expected.to_bits(), "{name}");
    assert_eq!(result.estimator.as_str(), name);
    assert_eq!(
        result.constants,
        Some(TableRef { id: "spc.constants.normal", version: "1.0.0", status: ReviewStatus::Unverified })
    );
}

#[test]
fn ac1_ac3_chart_subgroups_share_the_seed_table_and_pool_without_correction() {
    let csv = include_str!("../../../fixtures/rpt/stats/spc_xbar_r_25x5/values.csv");
    let values: Vec<f64> = csv.lines().flat_map(|row| row.split(',')).map(|s| s.trim().parse().unwrap()).collect();
    assert_eq!(values.len(), 25 * 5);
    let groups = stats(&values, SubgroupMode::FixedSize(5));

    // The five subgroup SDs 1, 2, 3, 4, 0 repeat five times. Their mean is
    // 2, their mean square is 6, and the corresponding ranges average 4.
    check_corrected(&groups, "rbar_d2@1", 4.0 / 2.326);
    check_corrected(&groups, "sbar_c4@1", 2.0 / 0.9400);
    let pooled = estimate(&groups, "pooled_sd@1").unwrap();
    assert!(pooled.sigma.to_bits().abs_diff(sqrt(6.0).unwrap().to_bits()) <= 1);
    assert_eq!(pooled.estimator.as_str(), "pooled_sd@1");
    assert_eq!(pooled.constants, None);
}

#[test]
fn ac2_individuals_use_all_consecutive_pairs_and_the_size_two_divisor() {
    let json = common::parse_json(include_str!("../../../fixtures/rpt/stats/spc_imr_30.json"));
    let values: Vec<f64> = json.get("values").arr().iter().map(|v| v.str().parse().unwrap()).collect();
    assert_eq!(values.len(), 30);
    // These values lie in [8,16), so every difference is a multiple of
    // 2^-49. Their absolute sum is below one and exactly representable.
    let total: f64 = values.windows(2).map(|p| (p[1] - p[0]).abs()).sum();
    let expected = (total / 29.0) / 1.128;
    assert_eq!(expected.to_bits(), 0x3f9b_ac1b_4bf1_399c);
    check_corrected(&stats(&values, SubgroupMode::Individuals), "mrbar_d2@1", expected);
}

#[test]
fn ac4_rejects_wrong_modes_and_unknown_versions() {
    let individuals = stats(&[1.0, 2.0, 3.0], SubgroupMode::Individuals);
    for name in ["rbar_d2@1", "sbar_c4@1", "pooled_sd@1"] {
        assert_eq!(estimate(&individuals, name), Err(StatsError::EstimatorMismatch));
    }
    let pairs = stats(&[1.0, 2.0, 3.0, 4.0], SubgroupMode::FixedSize(2));
    assert_eq!(estimate(&pairs, "mrbar_d2@1"), Err(StatsError::EstimatorMismatch));
    assert_eq!(StatsError::EstimatorMismatch.code(), "stats.estimator_mismatch");
    for name in ["rbar_d2@2", "not_an_estimator@1"] {
        assert_eq!(estimate(&pairs, name), Err(StatsError::BadCapabilityInput { reason: BadInput::BadEstimatorId }));
    }
}

#[test]
fn incomplete_pieces_are_excluded_and_zero_spread_groups_still_count() {
    let pieces = [1, 2, 3, 1, 3, 1, 2, 3];
    let grouped = subgroup(&pieces, SubgroupMode::ByPiece(3)).unwrap();
    let values = [8.0, 1e6, 101.0, 10.0, 101.0, 12.0, -1e6, 101.0];
    let groups = subgroup_stats(&values, &grouped).unwrap();
    // Piece 1 has SD 2 and range 4, piece 3 has SD and range zero.
    check_corrected(&groups, "rbar_d2@1", 2.0 / 1.693);
    check_corrected(&groups, "sbar_c4@1", 1.0 / 0.8862);
    assert_eq!(estimate(&groups, "pooled_sd@1").unwrap().sigma, sqrt(2.0).unwrap());
}

#[test]
fn a_single_observation_has_no_moving_range_but_two_identical_values_have_zero_spread() {
    let one = stats(&[3.0], SubgroupMode::Individuals);
    assert_eq!(estimate(&one, "mrbar_d2@1"), Err(StatsError::InsufficientData));
    let two = stats(&[3.0, 3.0], SubgroupMode::Individuals);
    check_corrected(&two, "mrbar_d2@1", 0.0);
}

#[test]
fn tiny_representable_spreads_survive_squaring_and_pooling() {
    // Independently rounded from 100-digit decimal arithmetic on the exact
    // binary64 inputs: sqrt((a^2 + b^2) / 2). SIGMA AC-3 permits one ULP.
    for (a, b, expected) in [
        (1e-200, 0., 0x1661_51f6_8876_f410),
        (1e-160, 0., 0x1eaf_cfe7_6481_c4b2),
        (8.7e-199, 7e-199, 0x16ce_3834_2fc6_dfad),
    ] {
        let groups = stats(&[-a, 0., a, -b, 0., b], SubgroupMode::FixedSize(3));
        assert_eq!(groups.sds(), &[a, b]);
        let pooled = estimate(&groups, "pooled_sd@1").unwrap();
        assert!(pooled.sigma.to_bits().abs_diff(expected) <= 1);
    }
}

#[test]
fn pooled_variance_applies_weights_before_reducing() {
    // For [0, 0, 0, 2d] the sample SD is d. The first weighted term
    // 3 * 80_000_001^2 rounds up by one. Cancelling the common weight
    // before the sum gives a different final bit pattern.
    let groups = stats(&[0., 0., 0., 160_000_002., 0., 0., 0., 2.], SubgroupMode::FixedSize(4));
    let pooled = estimate(&groups, "pooled_sd@1").unwrap();
    assert_eq!(pooled.sigma.to_bits(), 0x418a_f956_f99d_c237);
}

#[test]
fn overflowing_a_weighted_sum_does_not_return_an_infinite_estimate() {
    let groups = stats(&[-7e153, 7e153, -7e153, 7e153], SubgroupMode::FixedSize(2));
    assert_eq!(estimate(&groups, "pooled_sd@1"), Err(StatsError::NonFiniteResult));
}

#[test]
fn pooled_variance_retains_small_terms_across_reduction_blocks() {
    // The first subgroup has variance 10^18. Each of the next 256 variances
    // is 1, too small to affect a plain left-to-right accumulator.
    let mut values = vec![-1e9, 0.0, 1e9];
    for _ in 0..256 {
        values.extend([-1.0, 0.0, 1.0]);
    }
    let groups = stats(&values, SubgroupMode::FixedSize(3));
    let result = estimate(&groups, "pooled_sd@1").unwrap();
    let expected = sqrt((1e18 + 256.0) / 257.0).unwrap();
    assert_eq!(result.sigma.to_bits(), expected.to_bits());
}
