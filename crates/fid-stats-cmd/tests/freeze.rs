//! RPT.STATS.SPC.FREEZE, AC-1 through AC-5.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::{digest_bytes, CValue};
use fid_stats::{
    compute_limits, CharData, ChartType, ComputeLimits, DataSet, DataSetReader, Entry, LimitsOrInsufficient,
    StatsError, SubgroupMode,
};
use fid_stats_cmd::dispatch::StatsSession;
use fid_stats_cmd::freeze::{limits_digest, FreezeError, FreezeEvent, FrozenStore, FREEZE_LIMITS, UNFREEZE_LIMITS};
use fid_stats_cmd::invoke::invoke_cli;
use fid_types::Digest;
use std::sync::Arc;

const A: &str = "01932ce1-0a01-7000-8000-00000000000a";
const B: &str = "01932ce1-0a02-7000-8000-00000000000b";
const C: &str = "01932ce1-0a03-7000-8000-00000000000c";
const R: ChartType = ChartType::XbarR;
const S: ChartType = ChartType::XbarS;

/// The extra observation is in a short tail, so the lines stay unchanged
/// even though the data-set digest and exclusions both change.
struct Reader {
    extra: bool,
}

const BASE: Reader = Reader { extra: false };

impl DataSetReader for Reader {
    fn materialise(&self, id: &str) -> Result<DataSet, StatsError> {
        let (count, shift) = match id {
            "baseline" => (125 + usize::from(self.extra), 0.),
            "later" => (125, 100.),
            "short" => (50, 0.),
            "equal" | "ulp" => (125, 0.),
            _ => return Err(StatsError::DatasetNotFound),
        };
        let csv = include_str!("../../../fixtures/rpt/stats/spc_xbar_r_25x5/values.csv");
        let entries: Vec<_> = csv
            .lines()
            .flat_map(|row| row.split(','))
            .chain(["123"])
            .take(count)
            .enumerate()
            .map(|(i, value)| Entry {
                record: format!("record-{i}"),
                piece: ("project".to_owned(), (i / 5).to_string()),
                value: match id {
                    "equal" => 25.,
                    // One reading is the next binary64 number: lines apart, but by rounding only.
                    "ulp" => 25. + if i == 7 { 25. * f64::EPSILON } else { 0. },
                    _ => value.parse::<f64>().unwrap() + shift,
                },
            })
            .collect();
        let bytes: Vec<_> = entries.iter().flat_map(|e| e.value.to_be_bytes()).collect();
        Ok(DataSet {
            digest: Digest::from_bytes(digest_bytes(&bytes).0),
            chars: vec![CharData { characteristic: "C1".into(), unit: "mm".into(), entries, gaps: vec![] }],
        })
    }
}

fn request(dataset: &str) -> ComputeLimits<'_> {
    ComputeLimits {
        dataset,
        characteristic: "C1",
        chart: R,
        subgrouping: SubgroupMode::FixedSize(5),
        min_subgroups: None,
    }
}

#[test]
fn freeze_matches_compute_bytes_and_preserves_provenance() {
    let mut store = FrozenStore::default();
    let req = request("baseline");
    let limits = compute_limits(&BASE, &req).unwrap();
    let cli = invoke_cli(
        &BASE,
        &[
            "compute-limits",
            "--dataset",
            "baseline",
            "--char",
            "C1",
            "--chart",
            "xbar-r",
            "--subgroup",
            "fixed:5",
            "--json",
        ],
    )
    .unwrap();
    let expected = Digest::from_bytes(digest_bytes(&cli).0);
    assert_eq!(limits_digest(&limits).unwrap(), expected);
    let reference = store.freeze_json(None, &BASE, &req, Some(expected), A, "operator").unwrap();
    assert_eq!(
        reference,
        CValue::Obj(
            [("id".into(), CValue::Str(A.into())), ("limits_digest".into(), CValue::Str(expected.to_string()))].into()
        )
    );
    assert_eq!(store.journal().len(), 1);
    assert_eq!(store.journal()[0].command(), FREEZE_LIMITS);
    let first = store.active_limits("C1", R).unwrap();
    assert_eq!(*first.limits, limits);
    assert_eq!(first.frozen_by, "operator");
    assert!(first.active && first.supersedes.is_none());
    assert_eq!(first.limits_digest, expected);
    assert!(store.active_limits("C2", R).is_none());
    assert!(store.active_limits("C1", S).is_none());
}

#[test]
fn changed_tail_short_sample_missing_data_and_invalid_writes_do_not_mutate() {
    let mut store = FrozenStore::default();
    let req = request("baseline");
    let old = store.freeze(&BASE, &req, None, A, "operator").unwrap();
    let before = store.clone();
    let changed = Reader { extra: true };
    assert_eq!(old.limits.values, compute_limits(&changed, &req).unwrap().values);
    assert_eq!(store.freeze(&changed, &req, Some(old.limits_digest), B, "operator"), Err(FreezeError::LimitsChanged));
    assert_eq!(
        store.freeze(&BASE, &request("short"), None, B, "operator").unwrap_err().code(),
        "stats.insufficient_data"
    );
    assert_eq!(
        store.freeze(&BASE, &request("missing"), None, B, "operator").unwrap_err().code(),
        "stats.dataset_not_found"
    );
    for id in ["not-a-uuid", "01932ce1-0a02-4000-8000-00000000000b", "01932ce1-0a02-7000-c000-00000000000b"] {
        assert_eq!(store.freeze(&BASE, &req, None, id, "operator"), Err(FreezeError::BadId));
    }
    assert_eq!(store.freeze(&BASE, &req, None, &A.to_uppercase(), "operator"), Err(FreezeError::DuplicateId));
    assert_eq!(store.freeze(&BASE, &req, None, B, ""), Err(FreezeError::BadPrincipal));
    assert_eq!(store.unfreeze("C1", R, "fake\nuser"), Err(FreezeError::BadPrincipal));
    assert_eq!(store.unfreeze("C1", S, "operator").unwrap_err().code(), "stats.not_frozen");
    assert_eq!(store, before);
}

/// Equal readings, for example of a gauge that is too coarse, give lines against which no later piece
/// can be judged: a chart that used them would fail.
#[test]
fn limits_of_zero_width_are_not_frozen() {
    let mut store = FrozenStore::default();
    let old = store.freeze(&BASE, &request("baseline"), None, A, "operator").unwrap();
    let individuals =
        |dataset| ComputeLimits { chart: ChartType::Imr, subgrouping: SubgroupMode::Individuals, ..request(dataset) };
    for req in [request("equal"), individuals("equal"), request("ulp"), individuals("ulp")] {
        assert!(matches!(compute_limits(&BASE, &req).unwrap().values, LimitsOrInsufficient::Values(_)));
        let before = store.clone();
        let error = store.freeze(&BASE, &req, None, B, "operator").unwrap_err();
        assert_eq!(error.code(), "stats.bad_lines");
        assert!(matches!(error, FreezeError::Unusable(StatsError::BadLines { .. })), "{error}");
        assert_eq!(store, before);
    }
    assert_eq!(store.active_limits("C1", R), Some(&old));
}

#[test]
fn supersession_and_deactivation_replay_exactly_without_altering_old_snapshots() {
    let mut store = FrozenStore::default();
    let first = store.freeze(&BASE, &request("baseline"), None, A, "first").unwrap();
    let second = store.freeze(&BASE, &request("later"), None, B, "second").unwrap();
    assert_ne!(first.limits.values, second.limits.values);
    assert_eq!(second.supersedes, Some(first.id));
    assert_eq!(store.active_limits("C1", R), Some(&second));
    assert!(!store.record(first.id).unwrap().active);
    assert!(matches!(&store.journal()[0], FreezeEvent::Freeze { record, .. } if **record == first));
    assert_eq!(FrozenStore::replay_exact(&BASE, store.journal()).unwrap(), store);
    let other = ComputeLimits { chart: S, ..request("baseline") };
    let third = store.freeze(&BASE, &other, None, C, "third").unwrap();
    assert_eq!(third.supersedes, None);
    assert_eq!(store.unfreeze_json("C1", R, "operator").unwrap(), CValue::Obj(Default::default()));
    assert!(store.active_limits("C1", R).is_none());
    assert_eq!(store.active_limits("C1", S), Some(&third));
    assert!(!store.record(second.id).unwrap().active);
    assert_eq!(store.unfreeze("C1", R, "operator"), Err(FreezeError::NotFrozen));
    assert_eq!(store.journal().len(), 4);
    assert_eq!(store.journal()[3].command(), UNFREEZE_LIMITS);
    assert_eq!(FrozenStore::replay_exact(&BASE, store.journal()).unwrap(), store);
}

#[test]
fn replay_rejects_mismatched_input_and_broken_record_links() {
    let mut store = FrozenStore::default();
    store.freeze(&BASE, &request("baseline"), None, A, "first").unwrap();
    store.freeze(&BASE, &request("later"), None, B, "second").unwrap();
    assert_eq!(FrozenStore::replay_exact(&Reader { extra: true }, store.journal()), Err(FreezeError::Divergent));
    assert_eq!(FrozenStore::replay_exact(&BASE, &store.journal()[1..]), Err(FreezeError::Divergent));
    let mut changed = store.journal().to_vec();
    if let FreezeEvent::Freeze { record, .. } = &mut changed[0] {
        record.limits_digest = Digest::TOMBSTONE;
    }
    assert_eq!(FrozenStore::replay_exact(&BASE, &changed), Err(FreezeError::Divergent));
    assert_eq!(FrozenStore::replay_exact(&BASE, store.journal()).unwrap(), store);
}

#[test]
fn replay_checks_signed_zero_even_when_json_digests_agree() {
    let mut store = FrozenStore::default();
    store.freeze(&BASE, &request("baseline"), None, A, "first").unwrap();
    let mut changed = store.journal().to_vec();
    if let FreezeEvent::Freeze { record, .. } = &mut changed[0] {
        let limits = Arc::make_mut(&mut record.limits);
        if let LimitsOrInsufficient::Values(lines) = &mut limits.values {
            assert_eq!(lines.dispersion.lcl.to_bits(), 0);
            lines.dispersion.lcl = -0.;
        }
        assert_eq!(limits_digest(limits).unwrap(), record.limits_digest);
    }
    assert_eq!(FrozenStore::replay_exact(&BASE, &changed), Err(FreezeError::Divergent));
    assert_eq!(FrozenStore::replay_exact(&BASE, store.journal()).unwrap(), store);
}

/// Limits that a program with another table of constants has frozen are read as they are.
#[test]
fn limits_of_another_table_of_constants_stay_readable() {
    let mut store = FrozenStore::default();
    store.freeze(&BASE, &request("baseline"), None, A, "operator").unwrap();
    let [FreezeEvent::Freeze { dataset, subgrouping, min_subgroups, expect, record }] = store.journal() else {
        panic!("one event")
    };
    let mut record = record.as_ref().clone();
    let mut limits = record.limits.as_ref().clone();
    limits.constants.version = "9.9.9".into();
    record.limits_digest = limits_digest(&limits).unwrap();
    record.limits = Arc::new(limits);
    let event = FreezeEvent::Freeze {
        dataset: dataset.clone(),
        subgrouping: *subgrouping,
        min_subgroups: *min_subgroups,
        expect: *expect,
        record: Box::new(record),
    };
    let mut session = StatsSession::default();
    session.restore(event.command(), &event.to_value()).unwrap();
    let kept = session.frozen.active_limits("C1", R).unwrap();
    assert_eq!(kept.limits.constants.version, "9.9.9");
}
