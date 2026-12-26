//! RPT.STATS.DESC, including the NIST StRD certified univariate cases.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_stats::{summary, Stat, StatsError, SummaryValues};
use Stat::{InsufficientData, Value};

fn number(stat: Stat) -> f64 {
    match stat {
        Value(x) => x,
        InsufficientData => panic!("expected a numeric summary statistic"),
    }
}

#[test]
fn certified_univariate_statistics_and_numacc4_input_resolution() {
    let data = include_str!("../../../fixtures/rpt/stats/strd_univariate/data.txt");
    let mut tokens = data.lines().skip(1).flat_map(str::split_whitespace);
    let mut count = 0;
    while let Some(name) = tokens.next() {
        let threshold = match tokens.next().unwrap() {
            "lower" => 1e-13,
            "average" | "higher" => 1e-9,
            other => panic!("unexpected difficulty {other}"),
        };
        let n: usize = tokens.next().unwrap().parse().unwrap();
        let mu: f64 = tokens.next().unwrap().parse().unwrap();
        let s: f64 = tokens.next().unwrap().parse().unwrap();
        let observations: Vec<_> = tokens.by_ref().take(n).collect();
        let xs: Vec<f64> = observations.iter().map(|t| t.parse().unwrap()).collect();
        let actual = summary(&xs).unwrap();
        assert_eq!(actual.n, n as u64, "{name}");
        assert!(((number(actual.mean) - mu) / mu).abs() <= threshold, "{name} mean");
        let sd = number(actual.std_dev);
        if name == "NumAcc4" {
            // The decimal certificate misses its proposed tolerance once the
            // original endpoints are rounded to f64. Bound the discrepancy by
            // the actual resolution of this input. See the fixture README.
            let half_range = (10_000_000.3_f64 - 10_000_000.1) / 2.0;
            assert!(sd.to_bits().abs_diff(half_range.to_bits()) <= 1);
            assert!(((sd - s) / s).abs() <= 5.59e-9);
            // Subtract the first observation in integer tenths before conversion.
            // No input is inferred from the certificate or its position relative to the mean.
            let tenths = |token: &str| {
                let (whole, fraction) = token.split_once('.').unwrap();
                assert_eq!(fraction.len(), 1);
                whole.parse::<i32>().unwrap() * 10 + fraction.parse::<i32>().unwrap()
            };
            let origin = tenths(observations[0]);
            let centred: Vec<_> = observations.iter().map(|x| f64::from(tenths(x) - origin) / 10.0).collect();
            let centred_sd = number(summary(&centred).unwrap().std_dev);
            assert!(((centred_sd - s) / s).abs() <= threshold);
        } else {
            assert!(((sd - s) / s).abs() <= threshold, "{name} standard deviation");
        }
        count += 1;
    }
    assert_eq!(count, 9);
}

#[test]
fn empty_singleton_and_signed_zero() {
    assert_eq!(
        summary(&[]).unwrap(),
        SummaryValues {
            n: 0,
            mean: InsufficientData,
            min: InsufficientData,
            max: InsufficientData,
            range: InsufficientData,
            std_dev: InsufficientData,
        }
    );
    assert_eq!(
        summary(&[-7.0]).unwrap(),
        SummaryValues {
            n: 1,
            mean: Value(-7.),
            min: Value(-7.),
            max: Value(-7.),
            range: Value(0.),
            std_dev: InsufficientData,
        }
    );
    let both = summary(&[0.0, -0.0]).unwrap();
    assert!(number(both.min).is_sign_negative());
    assert!(number(both.max).is_sign_positive());
    assert_eq!(both.std_dev, Value(0.0));
    let identical = summary(&[0.1; 3]).unwrap();
    assert_eq!(identical.mean, Value(0.1));
    assert_eq!(identical.std_dev, Value(0.0));
}

#[test]
fn rejects_the_first_non_finite_observation_and_overflow() {
    for invalid in [f64::NEG_INFINITY, f64::NAN, f64::INFINITY] {
        assert_eq!(summary(&[0.0, invalid, f64::NAN]), Err(StatsError::NonFinite { index: 1 }));
    }
    // Overflow of the fixed-order sum or of the reported range is still an error.
    for pair in [[f64::MAX, f64::MAX / 2.0], [-f64::MAX, f64::MAX]] {
        assert_eq!(summary(&pair), Err(StatsError::NonFiniteResult));
    }
}

#[test]
fn nonconstant_samples_survive_zero_subnormal_and_overflowing_squares() {
    // For [-x, x] the sample SD is sqrt(2) x. With a zero between the
    // endpoints, dividing by n - 1 = 2 makes the sample SD exactly x.
    for x in [1e-200_f64, 1e-161, 1e200, f64::from_bits(16)] {
        let pair = summary(&[-x, x]).unwrap();
        let sd = number(pair.std_dev);
        let expected = std::f64::consts::SQRT_2 * x;
        assert!(sd > 0.0 && sd.to_bits().abs_diff(expected.to_bits()) <= 1, "{x} gave {sd}");
        assert_eq!(summary(&[-x, 0., x]).unwrap().std_dev, Value(x));
        assert_eq!(summary(&[x, x, x]).unwrap().std_dev, Value(0.0));
    }
}

#[test]
fn a_spread_too_small_for_binary64_is_never_reported_as_zero() {
    let mut values = [0.0; 10];
    values[0] = f64::from_bits(1);
    assert_eq!(summary(&values), Err(StatsError::NonFiniteResult));
}

#[test]
fn three_part_summary_has_a_pinned_digest() {
    // Independent reference: Python statistics.mean, statistics.stdev, then
    // struct.pack("<Q5d", n, mean, min, max, range, sd) in characteristic order.
    let csv = include_str!("../../../fixtures/rpt/stats/three_part_run/values.csv");
    let mut bytes = Vec::new();
    for id in ["C1", "C2", "C3", "C4", "C5"] {
        let mut rows: Vec<_> = csv
            .lines()
            .skip(1)
            .map(|s| s.split(',').collect::<Vec<_>>())
            .filter(|r| r[3] == id && r[5] == "CONFORMS")
            .collect();
        rows.sort_by_key(|r| r[2].parse::<u32>().unwrap());
        let values: Vec<_> = rows.iter().map(|r| r[4].parse::<f64>().unwrap()).collect();
        let s = summary(&values).unwrap();
        bytes.extend(s.n.to_le_bytes());
        for value in [s.mean, s.min, s.max, s.range, s.std_dev] {
            bytes.extend(number(value).to_le_bytes());
        }
    }
    assert_eq!(
        fid_testkit::sha256_hex(&bytes),
        "sha256:76859048bc682264acff0c2969ebf0c2e382f6b1b65e69e2f4ee1616456a93bf"
    );
}
