//! RPT.STATS.SPC.LIM typed command tests. Only the data-set materialiser is stubbed.
#![allow(clippy::panic, clippy::unwrap_used)]

mod common;

use fid_stats::{
    compute_limits, CharData,
    ChartType::{self, Imr, XbarR, XbarS},
    ComputeLimits, ControlLimits, DataSet, DataSetReader, Entry, LimitError, LimitValues, LimitsOrInsufficient, Lines,
    ReviewStatus, StatsError,
    SubgroupExclusion::{IncompleteSubgroup, OversizedSubgroup},
    SubgroupMode::{self, ByPiece, FixedSize, Individuals},
    TableRef, COMPUTE_LIMITS,
};
use fid_types::Digest;

struct Reader(Vec<Entry>);

impl DataSetReader for Reader {
    fn materialise(&self, id: &str) -> Result<DataSet, StatsError> {
        if id != "inspection" {
            return Err(StatsError::DatasetNotFound);
        }
        Ok(DataSet {
            digest: Digest::from_bytes([0xab; 32]),
            chars: vec![
                CharData { characteristic: "C0".into(), unit: "deg".into(), entries: vec![], gaps: vec![] },
                CharData { characteristic: "C1".into(), unit: "mm".into(), entries: self.0.clone(), gaps: vec![] },
            ],
        })
    }
}

fn reader(values: &[f64]) -> Reader {
    Reader(
        values
            .iter()
            .enumerate()
            .map(|(i, &value)| Entry {
                record: format!("rec-{}", i + 1),
                piece: ("project".into(), format!("run-{i}")),
                value,
            })
            .collect(),
    )
}

fn request(chart: ChartType, subgrouping: SubgroupMode) -> ComputeLimits<'static> {
    ComputeLimits { dataset: "inspection", characteristic: "C1", chart, subgrouping, min_subgroups: None }
}

fn xbar_fixture() -> Vec<f64> {
    let csv = include_str!("../../../fixtures/rpt/stats/spc_xbar_r_25x5/values.csv");
    let values: Vec<_> = csv.lines().flat_map(|row| row.split(',')).map(|s| s.parse().unwrap()).collect();
    assert_eq!(values.len(), 125);
    values
}

fn numeric(result: &ControlLimits) -> LimitValues {
    match result.values {
        LimitsOrInsufficient::Values(lines) => lines,
        LimitsOrInsufficient::InsufficientData => panic!("expected numeric limits for {} groups", result.k_used),
    }
}

fn check_lines(actual: Lines, [lower, centre, upper]: [f64; 3]) {
    for (value, expected) in [(actual.lcl, lower), (actual.centre, centre), (actual.ucl, upper)] {
        assert!((value - expected).abs() <= 4. * f64::EPSILON * expected.abs(), "{value} vs {expected}");
    }
}

#[test]
fn ac1_ac2_xbar_charts_match_hand_computed_lines_and_record_the_method() -> Result<(), LimitError> {
    let data = reader(&xbar_fixture());
    assert_eq!(COMPUTE_LIMITS, "stats.compute_limits@1");
    // From the worked example in spc_xbar_r_25x5/README.md.
    for (chart, location, spread) in
        [(XbarR, [97.692, 100., 102.308], [0., 4., 8.456]), (XbarS, [97.146, 100., 102.854], [0., 2., 4.178])]
    {
        let result = compute_limits(&data, &request(chart, FixedSize(5)))?;
        assert_eq!(result.characteristic, "C1");
        assert_eq!(result.unit, "mm");
        assert_eq!(result.chart, chart);
        assert_eq!((result.n, result.k_used), (5, 25));
        assert_eq!(result.algorithm, "stats.spc.limits@2.0.0");
        assert_eq!(result.kernel_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(result.dataset_digest, Digest::from_bytes([0xab; 32]));
        assert_eq!(
            result.constants,
            TableRef { id: "spc.constants.normal".into(), version: "1.0.0".into(), status: ReviewStatus::Unverified }
        );
        assert_eq!(result.subgroups_used.len(), 25);
        assert!(result.subgroups_used.iter().all(|g| g.len() == 5));
        assert!(result.subgroups_used.iter().flatten().copied().eq(0..125));
        assert!(result.subgroups_excluded.is_empty());
        let limits = numeric(&result);
        check_lines(limits.location, location);
        check_lines(limits.dispersion, spread);
    }
    Ok(())
}

#[test]
fn ac3_individuals_use_29_adjacent_ranges_and_row_two() -> Result<(), LimitError> {
    let json = common::parse_json(include_str!("../../../fixtures/rpt/stats/spc_imr_30.json"));
    let values: Vec<f64> = json.get("values").arr().iter().map(|v| v.str().parse().unwrap()).collect();
    assert_eq!(values.len(), 30);
    let result = compute_limits(&reader(&values), &request(Imr, Individuals))?;
    assert_eq!((result.n, result.k_used), (1, 30));
    assert_eq!(result.subgroups_used, (0..30).map(|i| vec![i]).collect::<Vec<_>>());
    let limits = numeric(&result);
    // The 30 decimal inputs total 300.314. The moving ranges use the binary input differences.
    let mean = 300.314 / 30.;
    let mr = values.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / 29.;
    check_lines(limits.location, [mean - 2.660 * mr, mean, mean + 2.660 * mr]);
    check_lines(limits.dispersion, [0., mr, 3.269 * mr]);
    Ok(())
}

#[test]
fn ac4_default_and_configured_minima_count_complete_groups() -> Result<(), LimitError> {
    let values = xbar_fixture();
    let mut req = request(XbarR, FixedSize(5));
    let nineteen = reader(&values[..95]);
    let result = compute_limits(&nineteen, &req)?;
    assert_eq!((result.n, result.k_used), (5, 19));
    assert_eq!(result.values, LimitsOrInsufficient::InsufficientData);
    assert!(matches!(compute_limits(&reader(&values[..100]), &req)?.values, LimitsOrInsufficient::Values(_)));
    req.min_subgroups = Some(19);
    assert!(matches!(compute_limits(&nineteen, &req)?.values, LimitsOrInsufficient::Values(_)));
    req.min_subgroups = Some(0);
    assert_eq!(compute_limits(&nineteen, &req), Err(LimitError::InvalidMinimum));
    Ok(())
}

#[test]
fn ac5_short_tail_stays_visible_and_does_not_affect_limits() -> Result<(), LimitError> {
    let values = xbar_fixture();
    let mut req = request(XbarR, FixedSize(5));
    let data = reader(&values[..23]);
    let result = compute_limits(&data, &req)?;
    assert_eq!(result.values, LimitsOrInsufficient::InsufficientData);
    assert_eq!(result.k_used, 4);
    assert_eq!(result.subgroups_excluded, [(vec![20, 21, 22], IncompleteSubgroup)]);
    req.min_subgroups = Some(4);
    let with_tail = compute_limits(&data, &req)?;
    let without = compute_limits(&reader(&values[..20]), &req)?;
    assert_eq!(numeric(&with_tail), numeric(&without));
    assert_eq!(with_tail.subgroups_excluded, result.subgroups_excluded);
    Ok(())
}

#[test]
fn piece_identity_includes_project_and_exclusions_remove_whole_pieces() -> Result<(), LimitError> {
    let mut data = reader(&[10., 20., 999., -100., 14., 24., -100., -100.]);
    for (entry, (project, run)) in data.0.iter_mut().zip([
        ("a", "1"),
        ("b", "1"),
        ("a", "2"),
        ("b", "2"),
        ("a", "1"),
        ("b", "1"),
        ("b", "2"),
        ("b", "2"),
    ]) {
        entry.piece = (project.into(), run.into());
    }
    let req = ComputeLimits { min_subgroups: Some(2), ..request(XbarR, ByPiece(2)) };
    let result = compute_limits(&data, &req)?;
    assert_eq!(result.subgroups_used, [vec![0, 4], vec![1, 5]]);
    assert_eq!(result.subgroups_excluded, [(vec![2], IncompleteSubgroup), (vec![3, 6, 7], OversizedSubgroup)]);
    let limits = numeric(&result);
    assert_eq!(limits.location.centre, 17.);
    assert_eq!(limits.dispersion.centre, 4.);
    Ok(())
}

#[test]
fn even_minimum_one_requires_a_moving_range() -> Result<(), LimitError> {
    let req = ComputeLimits { min_subgroups: Some(1), ..request(Imr, Individuals) };
    for values in [&[][..], &[2.][..]] {
        assert_eq!(compute_limits(&reader(values), &req)?.values, LimitsOrInsufficient::InsufficientData);
    }
    let pair = compute_limits(&reader(&[2., 2.]), &req)?;
    check_lines(numeric(&pair).dispersion, [0.; 3]);
    Ok(())
}

#[test]
fn mode_mismatches_and_missing_inputs_are_errors_even_without_enough_data() {
    let data = reader(&[]);
    let req = request(Imr, Individuals);
    for (bad, error) in [
        (request(XbarR, Individuals), StatsError::ChartNeedsSubgroups),
        (request(XbarS, Individuals), StatsError::ChartNeedsSubgroups),
        (request(Imr, FixedSize(2)), StatsError::ChartNeedsIndividuals),
        (request(XbarR, ByPiece(26)), StatsError::SubgroupSizeUnsupported { n: 26 }),
        (ComputeLimits { dataset: "missing", ..req }, StatsError::DatasetNotFound),
        (ComputeLimits { characteristic: "missing", ..req }, StatsError::CharNotInDataset),
    ] {
        assert_eq!(compute_limits(&data, &bad), Err(LimitError::Stats(error)));
    }
}

#[test]
fn non_finite_values_name_the_record_even_in_an_excluded_tail() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let data = reader(&[1., 2., 3., 4., 5., bad]);
        let error = compute_limits(&data, &request(XbarR, FixedSize(5))).unwrap_err();
        assert_eq!(error.code(), "stats.non_finite");
        assert_eq!(error, LimitError::NonFinite { record: "rec-6".into() });
    }
}

/// From six readings on, the dispersion chart has a lower limit above zero (B3).
#[test]
fn xbar_s_of_six_has_a_lower_dispersion_limit() -> Result<(), LimitError> {
    // Every group is its mean and three readings each one above and one below, so its sum of squares
    // is 6 and its standard deviation sqrt(6 / 5). The means alternate between 9 and 11.
    let values: Vec<f64> = (0..20)
        .flat_map(|g| {
            let mean = if g % 2 == 0 { 9. } else { 11. };
            [-1., 1., -1., 1., -1., 1.].map(|d| mean + d)
        })
        .collect();
    let limits = numeric(&compute_limits(&reader(&values), &request(ChartType::XbarS, SubgroupMode::FixedSize(6)))?);
    let s = (6f64 / 5.).sqrt();
    // A3, B3 and B4 of six from the seed table.
    check_lines(limits.location, [10. - 1.287 * s, 10., 10. + 1.287 * s]);
    check_lines(limits.dispersion, [0.030 * s, s, 1.970 * s]);
    Ok(())
}
