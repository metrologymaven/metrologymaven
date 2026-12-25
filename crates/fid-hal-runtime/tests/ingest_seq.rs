//! HAL.ACQ.INGEST.SEQ AC-1 .. AC-6. The two hand-labelled header scripts in
//! `fixtures/hal/acq/ingest/seq` are project-authored, CC-BY-4.0.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::CValue;
use fid_hal_idl::negotiate::{Negotiated, Outcome, RuntimeSupport};
use fid_hal_idl::stamp::{self, Gap, GapReason, Record, SeqRange};
use fid_hal_idl::{negotiate_json, NegotiationResult};
use fid_hal_runtime::ingest::seq::{Admission, BatchHeader, SeqState, SessionEvent, MAX_BATCH_BYTES};

fn session() -> NegotiationResult {
    let support = RuntimeSupport::from_json(include_bytes!("../../../fixtures/hal/idl/neg/support_v1.json")).unwrap();
    negotiate_json(&support, include_bytes!("../../../fixtures/hal/idl/neg/decl_gocator.json")).unwrap()
}

fn headers(bytes: &[u8]) -> Vec<BatchHeader> {
    let CValue::Arr(rows) = fid_canon::parse(bytes).unwrap() else { panic!("script") };
    rows.iter()
        .map(|v| {
            let CValue::Obj(o) = v else { panic!("header") };
            let text = |key: &str| match &o[key] {
                CValue::Str(s) => s.as_str(),
                _ => panic!("invalid {key}"),
            };
            BatchHeader {
                seq_from: text("seq_from").parse().unwrap(),
                seq_to: text("seq_to").parse().unwrap(),
                bytes: text("bytes").parse().unwrap(),
                payload_schema: text("payload_schema").to_owned(),
            }
        })
        .collect()
}

fn batch(seq_from: u64, seq_to: u64) -> BatchHeader {
    BatchHeader { seq_from, seq_to, bytes: 1, payload_schema: "linescan-batch/1".into() }
}

fn dropped(events: &[SessionEvent]) -> SeqState {
    let granted = session();
    let mut stream = SeqState::default();
    let script = headers(include_bytes!("../../../fixtures/hal/acq/ingest/seq/drop.json"));
    assert_eq!(script.len(), 3);
    for (i, h) in script.iter().enumerate() {
        assert!(stream.pending_gaps().is_empty());
        assert_eq!(stream.check(h, if i == 2 { events } else { &[] }, &granted), Admission::Admit);
    }
    assert_eq!(stream.expected(), Some(400));
    stream
}

#[test]
fn ac1_jump_reaches_valid_stamp_and_only_once() {
    let mut stream = dropped(&[]);
    let granted = session();
    for _ in 0..3 {
        let duplicate = Gap { from: 300, to: 399, reason: GapReason::Rejected };
        assert_eq!(stream.check(&batch(300, 399), &[], &granted), Admission::Reject(duplicate));
    }
    let gap = Gap { from: 200, to: 299, reason: GapReason::DeviceDrop };
    assert_eq!(stream.pending_gaps(), [gap]);
    // The sink's enclosing interval includes both the missing and the received profiles.
    let raw = include_bytes!("../../../fixtures/hal/idl/stamp/valid_linescan.json");
    let Record::Batch(mut envelope) = stamp::validate(raw).unwrap() else { panic!("batch") };
    envelope.seq = SeqRange { first: 200, last: 399 };
    envelope.stamp.seq = envelope.seq;
    envelope.gaps = stream.take_pending_gaps();
    envelope.stamp.gaps.clone_from(&envelope.gaps);
    let bytes = envelope.canonical_bytes().unwrap();
    assert_eq!(stamp::validate(&bytes).unwrap(), Record::Batch(envelope));
    assert!(stream.take_pending_gaps().is_empty());
}

#[test]
fn ac2_last_session_event_explains_the_jump_and_replays() {
    use SessionEvent::{CommLost, DriverRestart};
    for (events, reason) in [
        (vec![CommLost], GapReason::CommLost),
        (vec![CommLost, DriverRestart], GapReason::DriverRestart),
        (vec![DriverRestart, CommLost], GapReason::CommLost),
    ] {
        let first = dropped(&events);
        assert_eq!(first.pending_gaps(), [Gap { from: 200, to: 299, reason }]);
        assert_eq!(dropped(&events), first);
    }
}

#[test]
fn ac3_ac4_ac5_overlap_size_and_schema_fail_but_stream_continues() {
    let granted = session();
    let mut stream = SeqState::new(100);
    assert_eq!(stream.check(&batch(100, 199), &[], &granted), Admission::Admit);
    let script = headers(include_bytes!("../../../fixtures/hal/acq/ingest/seq/rejections.json"));
    let rejected = |from, to| Gap { from, to, reason: GapReason::Rejected };
    let overlap = rejected(150, 249);
    assert_eq!(stream.check(&script[0], &[], &granted), Admission::Reject(overlap));
    assert_eq!(stream.expected(), Some(200));
    assert!(stream.pending_gaps().is_empty());

    let too_large = rejected(200, 299);
    let unsupported = rejected(300, 399);
    assert_eq!(stream.check(&script[1], &[], &granted), Admission::Reject(too_large));
    assert_eq!(stream.expected(), Some(200));
    assert_eq!(stream.check(&script[2], &[], &granted), Admission::Reject(unsupported));
    assert_eq!(stream.expected(), Some(200));
    assert_eq!(stream.check(&script[3], &[], &granted), Admission::Admit);
    assert_eq!(stream.take_pending_gaps(), [too_large, unsupported]);
    assert_eq!(stream.expected(), Some(500));
}

#[test]
fn ac6_stop_drains_only_its_own_stream() {
    let mut stopped = dropped(&[]);
    let other = dropped(&[SessionEvent::DriverRestart]);
    assert_eq!(stopped.take_pending_gaps(), [Gap { from: 200, to: 299, reason: GapReason::DeviceDrop }]);
    assert!(stopped.take_pending_gaps().is_empty());
    assert_eq!(other.pending_gaps(), [Gap { from: 200, to: 299, reason: GapReason::DriverRestart }]);
}

#[test]
fn sink_can_reserve_space_for_both_gaps_before_checking() {
    let granted = session();
    let mut stream = SeqState::default();
    for n in 0..stamp::MAX_GAPS as u64 - 2 {
        let h = BatchHeader { bytes: u64::MAX, ..batch(n, n) };
        assert!(matches!(stream.check(&h, &[], &granted), Admission::Reject(_)));
    }
    assert!(!stream.needs_drain());
    let mut one_left = stream.clone();
    let n = stamp::MAX_GAPS as u64 - 2;
    let h = BatchHeader { bytes: u64::MAX, ..batch(n, n) };
    assert!(matches!(one_left.check(&h, &[], &granted), Admission::Reject(_)));
    assert!(one_left.needs_drain());
    let jump = BatchHeader { bytes: u64::MAX, ..batch(n + 1, n + 1) };
    assert!(matches!(stream.check(&jump, &[], &granted), Admission::Reject(_)));
    assert!(stream.needs_drain());
    assert_eq!(stream.take_pending_gaps().len(), stamp::MAX_GAPS);
    assert!(!stream.needs_drain());
    assert_eq!(stream.expected(), Some(0));
    assert_eq!(stream.check(&batch(n + 2, n + 3), &[], &granted), Admission::Admit);
    assert!(stream.pending_gaps().is_empty());
}

#[test]
fn rejected_end_of_space_cannot_exhaust_a_stream() {
    let granted = session();
    for invalid in [
        BatchHeader { bytes: u64::MAX, ..batch(200, u64::MAX) },
        BatchHeader { payload_schema: "unknown/1".into(), ..batch(200, u64::MAX) },
    ] {
        let mut stream = SeqState::new(200);
        let rejected = Gap { from: 200, to: u64::MAX, reason: GapReason::Rejected };
        assert_eq!(stream.check(&invalid, &[], &granted), Admission::Reject(rejected));
        assert_eq!(stream.expected(), Some(200));
        assert_eq!(stream.pending_gaps(), [rejected]);
        assert_eq!(stream.check(&batch(200, 249), &[], &granted), Admission::Admit);
        assert_eq!(stream.expected(), Some(250));
        assert!(stream.take_stamp_gaps().is_empty());
        assert_eq!(stream.pending_gaps(), [Gap { from: 250, ..rejected }]);
        assert_eq!(stream.check(&batch(250, u64::MAX), &[], &granted), Admission::Admit);
        assert!(stream.take_pending_gaps().is_empty());
    }
}

#[test]
fn a_retry_recovers_only_its_own_span() {
    let granted = session();
    let mut stream = SeqState::default();
    for h in [batch(0, 99), batch(100, 199)] {
        let invalid = BatchHeader { bytes: u64::MAX, ..h };
        assert!(matches!(stream.check(&invalid, &[], &granted), Admission::Reject(_)));
    }
    assert_eq!(stream.check(&batch(0, 99), &[], &granted), Admission::Admit);
    assert!(stream.take_stamp_gaps().is_empty());
    let later = Gap { from: 100, to: 199, reason: GapReason::Rejected };
    let mut stopped = stream.clone();
    assert_eq!(stopped.take_pending_gaps(), [later]);
    assert_eq!(stopped.check(&batch(100, 199), &[], &granted), Admission::Reject(later));
    assert!(stopped.pending_gaps().is_empty());

    assert_eq!(stream.check(&batch(200, 299), &[], &granted), Admission::Admit);
    assert_eq!(stream.take_stamp_gaps(), [later]);
    assert!(stream.take_pending_gaps().is_empty());
}

#[test]
fn a_middle_retry_splits_the_loss_between_stamps() {
    let granted = session();
    let mut stream = SeqState::default();
    let invalid = BatchHeader { bytes: u64::MAX, ..batch(0, 299) };
    assert!(matches!(stream.check(&invalid, &[], &granted), Admission::Reject(_)));
    assert_eq!(stream.check(&batch(100, 199), &[], &granted), Admission::Admit);
    assert_eq!(stream.take_stamp_gaps(), [Gap { from: 0, to: 99, reason: GapReason::Rejected }]);
    assert_eq!(stream.check(&batch(300, 399), &[], &granted), Admission::Admit);
    assert_eq!(stream.take_stamp_gaps(), [Gap { from: 200, to: 299, reason: GapReason::Rejected }]);
}

#[test]
fn a_late_invalid_offer_refines_an_inferred_loss() {
    let granted = session();
    let mut stream = SeqState::new(100);
    for h in [batch(200, 299), batch(130, 149)] {
        let invalid = BatchHeader { bytes: u64::MAX, ..h };
        assert!(matches!(stream.check(&invalid, &[SessionEvent::CommLost], &granted), Admission::Reject(_)));
    }
    assert_eq!(stream.check(&batch(300, 399), &[], &granted), Admission::Admit);
    assert_eq!(
        stream.take_pending_gaps(),
        [
            Gap { from: 100, to: 129, reason: GapReason::CommLost },
            Gap { from: 130, to: 149, reason: GapReason::Rejected },
            Gap { from: 150, to: 199, reason: GapReason::CommLost },
            Gap { from: 200, to: 299, reason: GapReason::Rejected },
        ]
    );
}

#[test]
fn exact_and_partial_retries_keep_only_unrecovered_prefixes() {
    let granted = session();
    let mut stream = SeqState::new(100);
    let invalid = BatchHeader { bytes: u64::MAX, ..batch(200, 299) };
    for _ in 0..2 {
        assert!(matches!(stream.check(&invalid, &[SessionEvent::CommLost], &granted), Admission::Reject(_)));
    }
    let mut partial = stream.clone();
    let lost = Gap { from: 100, to: 199, reason: GapReason::CommLost };
    assert_eq!(stream.check(&batch(200, 299), &[], &granted), Admission::Admit);
    assert_eq!(stream.take_pending_gaps(), [lost]);
    assert_eq!(partial.check(&batch(250, 349), &[], &granted), Admission::Admit);
    assert_eq!(partial.take_pending_gaps(), [lost, Gap { from: 200, to: 249, reason: GapReason::Rejected }]);
    assert_eq!(partial.expected(), Some(350));
}

#[test]
fn known_schema_requires_exact_negotiated_capability_and_major() {
    let granted = session();
    for schema in ["", "LineScan@1", "linescan-batch/2", "linescan-batch/01", "linescan-batch/1.extra", "gauge-batch/1"]
    {
        let h = BatchHeader { payload_schema: schema.into(), ..batch(0, 1) };
        assert!(matches!(SeqState::default().check(&h, &[], &granted), Admission::Reject(_)));
    }
    let support = RuntimeSupport::from_json(include_bytes!("../../../fixtures/hal/idl/neg/support_v1.json")).unwrap();
    let failed = negotiate_json(&support, include_bytes!("../../../fixtures/hal/idl/neg/decl_future.json")).unwrap();
    assert!(matches!(SeqState::default().check(&batch(0, 1), &[], &failed), Admission::Reject(_)));
    let raw = include_bytes!("../../../fixtures/hal/idl/stamp/valid_linescan.json");
    let Record::Batch(mut envelope) = stamp::validate(raw).unwrap() else { panic!("batch") };
    for (name, schema, wire) in [
        ("LineScan", "linescan.profile_batch", "linescan-batch/1"),
        ("LineScan", "linescan-batch/1", "linescan-batch/1"),
        ("LineScan", "line-scan-profile/1", "line-scan-profile/1"),
        ("Gauge", "gauge-reading/1", "gauge-reading/1"),
        ("Gauge", "gauge-batch/1", "gauge-batch/1"),
        ("Gauge", "gauge.readings", "gauge-batch/1"),
        ("Gauge", "gauge.readings.angle", "gauge-batch/1"),
        ("Environment", "env-reading/1", "env-reading/1"),
        ("Environment", "env-batch/1", "env-batch/1"),
        ("Environment", "environment.readings", "env-batch/1"),
        ("TactileProbe", "tactile.scan_points", "scan-point-batch/1"),
        ("TactileProbe", "scan-point-batch/1", "scan-point-batch/1"),
        ("TactileProbe", "probe-point/1", "probe-point/1"),
        ("Rotary", "angle-report/1", "angle-report/1"),
    ] {
        let h = BatchHeader { payload_schema: schema.into(), ..batch(0, 1) };
        assert_eq!(h.stamp_schema(), Some(wire));
        envelope.payload_schema = h.stamp_schema().unwrap().into();
        envelope.stamp.payload_schema.clone_from(&envelope.payload_schema);
        envelope.stamp.capability.name = name.into();
        let bytes = envelope.canonical_bytes().unwrap();
        assert!(stamp::validate(&bytes).is_ok(), "{schema}");
        let mut result = granted.clone();
        for major in [1, 2] {
            let grant = Negotiated { major, minor: 0, features: vec![], deprecated: false };
            result.per_capability.insert(name.into(), Outcome::Negotiated(grant));
            assert_eq!(SeqState::default().check(&h, &[], &result) == Admission::Admit, major == 1, "{schema}");
        }
    }
}

#[test]
fn size_boundary_and_jump_before_a_rejected_range() {
    let granted = session();
    assert_eq!(MAX_BATCH_BYTES, 64_000_000);
    for bytes in [MAX_BATCH_BYTES + 1, u64::MAX] {
        let h = BatchHeader { bytes, ..batch(2, 3) };
        let mut stream = SeqState::default();
        let rejected = Gap { from: 2, to: 3, reason: GapReason::Rejected };
        assert_eq!(stream.check(&h, &[SessionEvent::CommLost], &granted), Admission::Reject(rejected));
        assert_eq!(stream.check(&batch(4, 5), &[], &granted), Admission::Admit);
        assert_eq!(stream.take_pending_gaps(), [Gap { from: 0, to: 1, reason: GapReason::CommLost }, rejected]);
    }
}

#[test]
fn reversed_range_does_not_poison_queue_and_successor_never_wraps() {
    let granted = session();
    let mut stream = SeqState::default();
    assert!(matches!(stream.check(&batch(u64::MAX, 0), &[], &granted), Admission::Reject(_)));
    assert_eq!(stream, SeqState::default());
    let last = batch(u64::MAX, u64::MAX);
    assert_eq!(stream.check(&last, &[], &granted), Admission::Admit);
    assert_eq!(stream.take_pending_gaps(), [Gap { from: 0, to: u64::MAX - 1, reason: GapReason::DeviceDrop }]);
    assert_eq!(stream.expected(), None);
    for h in [last, batch(0, 0)] {
        let gap = Gap { from: h.seq_from, to: h.seq_to, reason: GapReason::Rejected };
        assert_eq!(stream.check(&h, &[], &granted), Admission::Reject(gap));
        assert_eq!(stream.expected(), None);
    }
}

// Compare the interval implementation to individual sequence numbers. The two rejected
// ranges can overlap or arrive out of order. A retry may cover all or part of either one.
#[test]
fn short_retry_scripts_match_individual_samples() {
    let granted = session();
    let spans = || (0..5).flat_map(|from| (from..5).map(move |to| (from, to)));
    for a in spans() {
        for b in spans() {
            let mut initial = SeqState::default();
            for (first, last) in [a, b] {
                let h = BatchHeader { bytes: u64::MAX, ..batch(first, last) };
                assert!(matches!(initial.check(&h, &[], &granted), Admission::Reject(_)));
            }
            for (first, last) in spans() {
                let mut state = initial.clone();
                assert_eq!(state.check(&batch(first, last), &[], &granted), Admission::Admit);
                let mut losses = state.take_stamp_gaps();
                assert!(losses.iter().all(|g| g.to < first));
                assert!(state.pending_gaps().iter().all(|g| g.from > last));
                losses.extend(state.take_pending_gaps());
                let actual: Vec<_> = losses.iter().flat_map(|g| (g.from..=g.to).map(move |i| (i, g.reason))).collect();
                let expected: Vec<_> = (0..=a.1.max(b.1).max(last))
                    .filter(|i| !(first..=last).contains(i))
                    .map(|i| {
                        let rejected = (a.0..=a.1).contains(&i) || (b.0..=b.1).contains(&i);
                        (i, if rejected { GapReason::Rejected } else { GapReason::DeviceDrop })
                    })
                    .collect();
                assert_eq!(actual, expected, "reject {a:?} and {b:?}, admit {first}..={last}");
            }
        }
    }
}
