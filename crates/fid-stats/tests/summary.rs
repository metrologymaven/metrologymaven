//! RPT.STATS.DESC against exact references, and against a local copy of the NIST StRD files.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use fid_stats::{summary, Stat, StatsError, SummaryValues};
use Stat::{InsufficientData, Value};

fn number(stat: Stat) -> f64 {
    match stat {
        Value(x) => x,
        InsufficientData => panic!("expected a numeric summary statistic"),
    }
}

fn threshold(difficulty: &str) -> f64 {
    match difficulty {
        "lower" => 1e-13,
        "average" | "higher" => 1e-9,
        other => panic!("unexpected difficulty {other}"),
    }
}

/// References are exact for these binary64 inputs, so no part of a difference is the input's.
#[test]
fn mean_and_standard_deviation_match_the_exact_references() {
    let doc = common::parse_json(include_str!("../../../fixtures/rpt/stats/summary_cases.json"));
    let cases = doc.get("cases").arr();
    assert_eq!(cases.len(), 8);
    for case in cases {
        let name = case.get("name").str();
        let limit = threshold(case.get("difficulty").str());
        let bits = |v: &common::Json| f64::from_bits(u64::from_str_radix(v.str(), 16).unwrap());
        let values: Vec<f64> = case.get("values").arr().iter().map(bits).collect();
        let actual = summary(&values).unwrap();
        assert_eq!(actual.n, values.len() as u64, "{name}");
        for (key, stat) in [("mean", actual.mean), ("std_dev", actual.std_dev)] {
            let exact: f64 = case.get(key).str().parse().unwrap();
            let error = ((number(stat) - exact) / exact).abs();
            assert!(error <= limit, "{name} {key}: relative error {error:e}");
        }
    }
}

/// AC-1 on the NIST StRD univariate files, which are not committed (decision D-038). Put the nine
/// `.dat` files of <https://www.itl.nist.gov/div898/strd/univ/homepage.html> in one folder, then run
/// `FID_NIST_STRD_UNIVARIATE=<folder> cargo test -p fid-stats --test summary -- --ignored`.
#[test]
#[ignore = "needs a local copy of the NIST StRD univariate files (D-038: not redistributed)"]
fn nist_strd_univariate_local() {
    let dir = std::env::var("FID_NIST_STRD_UNIVARIATE").expect("set FID_NIST_STRD_UNIVARIATE to the folder");
    for (name, difficulty) in [
        ("PiDigits", "lower"),
        ("Lottery", "lower"),
        ("Lew", "lower"),
        ("Mavro", "lower"),
        ("Michelso", "lower"),
        ("NumAcc1", "lower"),
        ("NumAcc2", "average"),
        ("NumAcc3", "average"),
        ("NumAcc4", "higher"),
    ] {
        let text = std::fs::read_to_string(std::path::Path::new(&dir).join(format!("{name}.dat"))).unwrap();
        let certified = |label: &str| -> f64 {
            let line = text.lines().find(|l| l.starts_with(label)).unwrap_or_else(|| panic!("{name}: no {label}"));
            let (_, value) = line.rsplit_once(':').unwrap();
            value.split_whitespace().next().unwrap().parse().unwrap()
        };
        let (mean, sd) = (certified("Sample Mean"), certified("Sample Standard Deviation"));
        let count = certified("Number of Observations") as usize;
        let data = text.lines().skip_while(|l| !l.starts_with("Data: Y")).skip(2);
        let xs: Vec<f64> = data.flat_map(str::split_whitespace).map(|t| t.parse().unwrap()).collect();
        assert_eq!(xs.len(), count, "{name}");
        let actual = summary(&xs).unwrap();
        assert!(((number(actual.mean) - mean) / mean).abs() <= threshold(difficulty), "{name} mean");
        // The observations of NumAcc4 are no binary64 values. Rounding them alone moves the standard
        // deviation by 5.59e-9 of the certified one, so no kernel can meet the 1e-9 of AC-1 there.
        let limit = if name == "NumAcc4" { 5.6e-9 } else { threshold(difficulty) };
        let error = ((number(actual.std_dev) - sd) / sd).abs();
        assert!(error <= limit, "{name} standard deviation: {error:e}");
    }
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
