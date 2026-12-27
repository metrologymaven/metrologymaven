//! RPT.STATS.DESC and RPT.STATS.CAP.CMD acceptance tests on materialised columns.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_stats::{BadInput, EstimatorId, StatsError, SubgroupMode};
use fid_stats_cmd::{
    analysis::{capability_json, compute_capability, compute_summary, summary_json},
    dataset::{Column, ExclusionReason, Materialised, Reading},
};

fn field<'a>(value: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(fields) = value else { panic!("expected object for {key}") };
    fields.get(key).unwrap()
}

fn array<'a>(value: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(items) = field(value, key) else { panic!("expected array for {key}") };
    items
}

fn number(value: &CValue, key: &str) -> f64 {
    let CValue::Num(x) = field(value, key) else { panic!("expected a numeric {key}") };
    *x
}

fn check(value: &CValue, key: &str, text: &str) {
    assert_eq!(field(value, key), &CValue::Str(text.to_owned()), "{key}");
}

fn estimate() -> Option<EstimatorId> {
    Some(EstimatorId::new("rbar_d2@1").unwrap())
}

fn project(runs: usize) -> Materialised {
    let mut cols = ["C1", "C2", "C3"].map(|name| Column::new(name, "length", "mm"));
    cols[0].lsl = Some(9.7);
    cols[0].usl = Some(10.2);
    cols[1].usl = Some(10.25);
    for row in include_str!("../../../fixtures/rpt/stats/cap_project_50/values.csv").lines().skip(1).take(runs) {
        let mut cells = row.split(',');
        let run = cells.next().unwrap();
        for col in &mut cols {
            let value = cells.next().unwrap().parse().unwrap();
            let record = format!("{}-{run}", col.characteristic);
            col.entries.push(Reading::new(&record, "P", run, value, "length", "mm"));
        }
    }
    Materialised::from_columns(cols.into())
}

#[test]
fn overall_indices_one_sided_limits_and_no_tolerance() {
    let data = project(50);
    let result = capability_json(&data, None, None, None).unwrap();
    let rows = array(&result, "indices");
    assert_eq!(rows.len(), 3);
    assert_eq!(number(&rows[0], "n"), 50.0);
    assert_eq!(number(&rows[0], "min_n"), 25.0);
    assert_eq!(number(&rows[0], "lsl"), 9.7);
    assert_eq!(number(&rows[0], "usl"), 10.2);
    check(&rows[0], "overall_estimator", "overall_sd@1");
    check(&rows[0], "algorithm", "stats.cap.capability@1.0.0");
    check(&rows[0], "dataset_digest", data.digest.as_str());
    check(&rows[1], "side", "UPPER_ONLY");
    check(&rows[1], "pp", "NOT_APPLICABLE");
    assert!(number(&rows[1], "ppk").is_finite());
    for row in &rows[..2] {
        check(row, "cp", "NOT_REQUESTED");
        check(row, "cpk", "NOT_REQUESTED");
    }
    for key in ["status", "pp", "ppk", "cp", "cpk"] {
        check(&rows[2], key, "NO_TOLERANCE");
    }
    assert_eq!(result, capability_json(&data, Some(SubgroupMode::FixedSize(5)), None, None).unwrap());
    assert_eq!(result, capability_json(&data, None, estimate(), None).unwrap());
}

#[test]
fn within_and_overall_indices_match_the_independent_reference() {
    let data = project(50);
    let run = || capability_json(&data, Some(SubgroupMode::FixedSize(5)), estimate(), None).unwrap();
    let result = run();
    assert_eq!(to_canonical_bytes(&result), to_canonical_bytes(&run()));
    let rows = array(&result, "indices");
    check(&rows[0], "within_estimator", "rbar_d2@1");
    let constants = field(&rows[0], "constants");
    check(constants, "id", "spc.constants.normal");
    check(constants, "version", "1.0.0");
    check(constants, "status", "UNVERIFIED");
    check(&rows[1], "cp", "NOT_APPLICABLE");
    check(&rows[2], "cpk", "NO_TOLERANCE");
    // Byte order and expected SHA-256 from cap_project_50/reference.py.
    let mut bytes = Vec::new();
    for key in ["pp", "ppk", "cp", "cpk"] {
        bytes.extend(number(&rows[0], key).to_le_bytes());
    }
    for key in ["ppk", "cpk"] {
        bytes.extend(number(&rows[1], key).to_le_bytes());
    }
    assert_eq!(
        digest_bytes(&bytes).to_string(),
        "sha256:d221549079623bb0c2630da58e30151fb49c40e319a7158535e7e934d28c3acd"
    );
}

#[test]
fn counts_and_exclusions_follow_their_own_population() {
    let mode = Some(SubgroupMode::FixedSize(5));
    let data = project(20);
    let result = capability_json(&data, mode, estimate(), None).unwrap();
    for key in ["pp", "ppk", "cp", "cpk"] {
        check(&array(&result, "indices")[0], key, "INSUFFICIENT_DATA");
    }
    let data = project(26);
    let result = capability_json(&data, mode, estimate(), Some(26)).unwrap();
    let row = &array(&result, "indices")[0];
    assert!(number(row, "pp").is_finite());
    check(row, "cpk", "INSUFFICIENT_DATA");
    assert_eq!(number(row, "within_n"), 25.0);
    assert_eq!(array(row, "used").len(), 26);
    assert_eq!(array(row, "within_used").len(), 25);
    assert!(array(row, "excluded").is_empty());
    let tail = &array(row, "within_excluded")[0];
    check(tail, "record", "C1-r26");
    check(tail, "reason", "INCOMPLETE_SUBGROUP");

    // Excluding a high tail value must also exclude it from the Cpk mean.
    let first25 = capability_json(&project(25), mode, estimate(), None).unwrap();
    let mut extra = project(26);
    extra.chars[0].entries[25].value = 1000.0;
    let with_tail = capability_json(&extra, mode, estimate(), None).unwrap();
    let a = &array(&first25, "indices")[0];
    let b = &array(&with_tail, "indices")[0];
    assert_eq!(number(a, "cpk"), number(b, "cpk"));
    assert_ne!(number(a, "ppk"), number(b, "ppk"));
}

#[test]
fn invalid_mode_or_minimum_fails_even_for_empty_columns() {
    let data = project(0);
    let moving = Some(EstimatorId::new("mrbar_d2@1").unwrap());
    assert_eq!(
        compute_capability(&data, Some(SubgroupMode::FixedSize(5)), moving, None),
        Err(StatsError::EstimatorMismatch)
    );
    assert_eq!(
        compute_capability(&data, None, None, Some(1)),
        Err(StatsError::BadCapabilityInput { reason: BadInput::MinNTooSmall })
    );
    let result = capability_json(&data, Some(SubgroupMode::FixedSize(5)), estimate(), None).unwrap();
    for key in ["pp", "ppk", "cp", "cpk"] {
        check(&array(&result, "indices")[0], key, "INSUFFICIENT_DATA");
    }
}

#[test]
fn constant_measurements_keep_typed_statuses_for_each_family() {
    let mut data = project(30);
    data.chars[0].usl = None;
    for reading in &mut data.chars[0].entries {
        reading.value = 0.1;
    }
    let estimator = Some(EstimatorId::new("pooled_sd@1").unwrap());
    let result = capability_json(&data, Some(SubgroupMode::FixedSize(3)), estimator, None).unwrap();
    let row = &array(&result, "indices")[0];
    check(row, "side", "LOWER_ONLY");
    check(row, "within_estimator", "pooled_sd@1");
    assert_eq!(field(row, "constants"), &CValue::Null);
    for key in ["pp", "cp"] {
        check(row, key, "NOT_APPLICABLE");
    }
    for key in ["ppk", "cpk"] {
        check(row, key, "UNDEFINED_ZERO_SPREAD");
    }
}

#[test]
fn summary_identifies_used_and_excluded_records_and_absent_values() {
    let mut data = project(3);
    data.chars[0].entries.truncate(1);
    data.chars[1].entries.clear();
    let excluded = data.chars[2].entries.remove(1);
    data.chars[2].excluded.push((excluded.record, ExclusionReason::NotDecidable));
    let result = summary_json(&data).unwrap();
    let rows = array(&result, "summaries");
    assert_eq!(number(&rows[0], "n"), 1.0);
    assert_eq!(number(&rows[0], "mean"), data.chars[0].entries[0].value);
    check(&rows[0], "std_dev", "INSUFFICIENT_DATA");
    assert_eq!(number(&rows[1], "n"), 0.0);
    for key in ["min", "max", "mean", "range", "std_dev"] {
        check(&rows[1], key, "INSUFFICIENT_DATA");
    }
    check(&rows[2], "algorithm", "stats.desc.summary@1.0.0");
    check(&rows[2], "dataset_digest", data.digest.as_str());
    check(&rows[2], "kernel_version", env!("CARGO_PKG_VERSION"));
    assert_eq!(array(&rows[2], "used"), &[CValue::Str("C3-r1".into()), CValue::Str("C3-r3".into())]);
    let drop = &array(&rows[2], "excluded")[0];
    check(drop, "record", "C3-r2");
    check(drop, "reason", "NOT_DECIDABLE");
}

#[test]
fn reject_mixed_quantity_kinds_mixed_units_and_nonfinite_values() {
    let mut column = Column::new("C", "length", "mm");
    for row in include_str!("../../../fixtures/rpt/stats/mixed_units/values.csv").lines().skip(1) {
        let f: Vec<_> = row.split(',').collect();
        column.entries.push(Reading::new(f[0], "P", f[1], f[4].parse().unwrap(), f[2], f[3]));
    }
    let mut data = Materialised::from_columns(vec![column]);
    assert_eq!(compute_summary(&data), Err(StatsError::MixedUnits));
    data.chars[0].entries[1].kind = "length".to_owned();
    assert_eq!(compute_capability(&data, None, None, None), Err(StatsError::MixedUnits));
    data.chars[0].entries[1].unit = "mm".to_owned();
    data.chars[0].entries[1].value = f64::NAN;
    assert_eq!(summary_json(&data), Err(StatsError::NonFinite { index: 1 }));
}
