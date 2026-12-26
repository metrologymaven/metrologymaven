//! RPT.STATS.TREND.BUILD. Reference numbers and the contract digest come
//! from fixtures/rpt/stats/trend_chart/reference.py.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_chart_series::{digest, parse, validate, AxisKind, Marker, RefKind, SeriesKind, SeriesStatus};
use fid_num::rng::{Address, Cursor};
use fid_stats::BinRule;
use fid_stats_cmd::{
    chart::{build_chart, chart_json, parse_rule, ChartKind},
    dataset::{Candidate, Column, ExclusionReason, Materialised, Reading, Snapshot},
    definition::OrderKey,
    dispatch::{StatsSession, WriteContext},
};
use fid_types::Digest;

const ID: &str = "019b0000-0000-7000-8000-000000000001";

fn three_parts() -> (StatsSession, Snapshot) {
    let mut source = Snapshot::default();
    source.project.heads.insert("P".into(), Digest::from_bytes([7; 32]));
    source.stages.insert("stage-7".into());
    for row in include_str!("../../../fixtures/rpt/stats/three_part_run/values.csv").lines().skip(1) {
        let cells: Vec<_> = row.split(',').collect();
        let &[record, run, sequence, id, value, outcome] = cells.as_slice() else { panic!("bad fixture") };
        source.runs.insert(run.into());
        let column = source.project.columns.entry(id.into()).or_insert_with(|| Column::new(id, "length", "mm"));
        match id {
            "C3" => {
                column.nominal = Some(32.0);
                column.lsl = Some(28.0);
                column.usl = Some(36.0);
            }
            "C5" => {
                column.nominal = Some(52.0);
                column.usl = Some(55.0);
            }
            _ => {}
        }
        let mut c = Candidate::new(id, Reading::new(record, "P", run, value.parse().unwrap(), "length", "mm"));
        c.part_sequence = Some(sequence.parse().unwrap());
        c.run_time = c.part_sequence.map(|i| 1000 - i);
        c.stage = Some("stage-7".into());
        c.stage_name = Some("Finish".into());
        c.stage_position = Some(1);
        // AC-1 gives this record a different journal decision than the
        // summary fixture. It is deliberately inside the limits.
        c.outcome = if record == "rec-2-3" { "NONCONFORMS" } else { outcome }.into();
        source.project.records.push(c);
    }
    let mut session = StatsSession::default();
    session
        .invoke_cli(
            &source,
            &["save-dataset", "--name", "bore trend", "--runs", "all", "--order", "part-sequence", "--json"],
            Some(WriteContext { principal: "operator", new_id: ID }),
        )
        .unwrap();
    (session, source)
}

#[test]
fn ac1_ac6_decision_markers_and_canonical_series_match_on_both_surfaces() {
    let (mut session, source) = three_parts();
    let args = ["build-chart", "--dataset", ID, "--char", "C3", "--kind", "trend", "--json"];
    let wire = session.invoke_cli(&source, &args, None).unwrap();
    let mcp = format!(r#"{{"dataset":"{ID}","char":"C3","kind":"trend"}}"#);
    assert_eq!(wire, session.invoke_mcp(&source, "stats_build_chart", mcp.as_bytes(), None).unwrap());
    let chart = parse(&wire).unwrap().series;
    assert_eq!(chart.kind, SeriesKind::Trend);
    assert_eq!(chart.status, SeriesStatus::Ok);
    assert_eq!(chart.points.len(), 3);
    for (i, point) in chart.points.iter().enumerate() {
        assert_eq!(point.x, (i + 1) as f64);
        assert_eq!(point.y, (31 + i) as f64);
        assert_eq!(point.x_label, Some((i + 1).to_string()));
        assert_eq!(point.record, Some(format!("rec-{}-3", i + 1)));
        assert_eq!(point.piece, Some(format!("1:P:r{}", i + 1)));
        if i == 1 {
            assert_eq!(point.markers, vec![Marker::OutOfTolerance]);
        } else {
            assert!(point.markers.is_empty());
        }
    }
    let refs: Vec<_> = chart.ref_lines.iter().map(|r| (r.kind, r.value, r.unit.symbol())).collect();
    assert_eq!(refs, [(RefKind::Nominal, 32., "mm"), (RefKind::Lsl, 28., "mm"), (RefKind::Usl, 36., "mm")]);
    assert_eq!(chart.provenance.algorithm, "stats.trend.series@1.0.0");
    assert_eq!(chart.provenance.kernel_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(
        digest(&chart).unwrap().as_str(),
        "sha256:ce25d6a8e269d3ee426c1c4a3bde27e411407bb45429fe73ff950d11649a6236"
    );
    assert_eq!(wire, session.invoke_cli(&source, &args, None).unwrap());
}

#[test]
fn ac2_override_re_materialises_with_key_specific_labels_and_leaves_original_intact() {
    let (mut session, source) = three_parts();
    let original = session.read(&source, ID).unwrap();
    assert_eq!(original.chars[0].entries[0].stage.as_deref(), Some("stage-7"));
    let mut ordered = |order| {
        let args = ["build-chart", "--dataset", ID, "--char", "C3", "--kind", "trend", "--order", order, "--json"];
        let wire = session.invoke_cli(&source, &args, None).unwrap();
        parse(&wire).unwrap().series
    };
    let reversed = ordered("run-time");
    assert_ne!(reversed.provenance.dataset_digest, original.digest);
    assert_eq!(reversed.points.iter().map(|p| p.y).collect::<Vec<_>>(), [33., 32., 31.]);
    assert_eq!(reversed.points[0].x_label.as_deref(), Some("UTC 997 ms"));
    let staged = ordered("stage");
    assert!(staged.points.iter().all(|p| p.x_label.as_deref() == Some("Finish")));
    assert_eq!(staged.points[0].record.as_deref(), Some("rec-3-3"));
    let after = session.read(&source, ID).unwrap();
    assert_eq!(after.order, OrderKey::PartSequence);
    assert_eq!(after.digest, original.digest);
}

#[test]
fn stage_id_is_not_a_substitute_for_missing_display_metadata() {
    let (mut session, mut source) = three_parts();
    for candidate in &mut source.project.records {
        candidate.stage_name = None;
    }
    let args = ["build-chart", "--dataset", ID, "--char", "C3", "--kind", "trend", "--order", "stage", "--json"];
    let error = session.invoke_cli(&source, &args, None).unwrap_err();
    assert_eq!(error.code, "report.chart_series_invalid");
    assert!(error.detail.contains("x_label"));
}

#[test]
fn ac3_ac5_upper_only_and_missing_characteristic() {
    let (session, source) = three_parts();
    let data = session.read(&source, ID).unwrap();
    let c5 = build_chart(&data, "C5", ChartKind::Trend, None).unwrap();
    assert_eq!(c5.points.len(), 2);
    assert_eq!(c5.points[1].x, 2.0);
    assert_eq!(c5.points[1].x_label.as_deref(), Some("3"));
    assert_eq!(c5.provenance.excluded[0].reason, "NOT_DECIDABLE");
    assert_eq!(c5.provenance.excluded[0].source_index, 2);
    assert_eq!(c5.ref_lines.iter().map(|r| r.kind).collect::<Vec<_>>(), [RefKind::Nominal, RefKind::Usl]);
    let error = build_chart(&data, "unknown", ChartKind::Trend, None).unwrap_err();
    assert_eq!(error.code(), "stats.char_not_in_dataset");
}

fn fixture(xs: &[f64]) -> Materialised {
    let mut col = Column::new("A", "angle", "rad");
    col.nominal = Some(-0.0);
    col.lsl = Some(-0.5);
    col.entries = xs
        .iter()
        .enumerate()
        .map(|(i, &v)| Reading::new(&format!("obs{i}"), "sample", &format!("r{i}"), v, "angle", "rad"))
        .collect();
    let mut data = Materialised::from_columns(vec![col]);
    data.digest = Digest::from_bytes([11; 32]);
    data
}

#[test]
fn ac4_histogram_uses_the_kernel_and_records_the_rule() {
    let mut rng = Cursor::new(Address { seed: 7, stream: 0 }, 0);
    let values: Vec<_> = (0..50).map(|_| rng.uniform_f64()).collect();
    let data = fixture(&values);
    let h = build_chart(&data, "A", ChartKind::Histogram, None).unwrap();
    validate(&h).unwrap();
    assert!(matches!(h.x.kind, AxisKind::Quantity { .. }));
    assert_eq!(h.y.kind, AxisKind::Ordinal);
    assert_eq!(h.provenance.binning_rule.as_deref(), Some("sturges@1"));
    assert_eq!(h.provenance.algorithm, "stats.trend.histogram@1.0.0");
    assert_eq!(h.points.iter().map(|p| p.y).collect::<Vec<_>>(), [8., 6., 6., 5., 3., 13., 9.]);
    assert_eq!(h.points.iter().map(|p| p.y).sum::<f64>(), 50.);
    assert!(h.points.windows(2).all(|w| w[0].x_upper == Some(w[1].x)));
    assert_eq!(h.ref_lines[0].value.to_bits(), 0.0_f64.to_bits());
    assert_eq!(h.ref_lines[1].kind, RefKind::Lsl);
    for (s, count) in [("fixed_count@1:3", 3), ("fixed_width@1:0.25:0", 4)] {
        let h = build_chart(&data, "A", ChartKind::Histogram, Some(parse_rule(s).unwrap())).unwrap();
        assert_eq!(h.points.len(), count);
        assert_eq!(h.provenance.binning_rule.as_deref(), s.split(':').next());
    }
}

#[test]
fn empty_series_bad_rules_and_invalid_contract_data() {
    let mut data = fixture(&[]);
    data.chars[0].excluded.push(("r1".into(), ExclusionReason::User));
    for kind in [ChartKind::Trend, ChartKind::Histogram] {
        let chart = build_chart(&data, "A", kind, None).unwrap();
        assert!(chart.points.is_empty());
        assert_eq!(chart.status, SeriesStatus::InsufficientData);
        assert_eq!(chart.provenance.excluded[0].reason, "USER");
    }
    for rule in ["sturges@2", "fixed_count@1:0", "fixed_width@1:0:1", "fixed_count@1:1001", "fixed_width@1:1:NaN"] {
        assert_eq!(parse_rule(rule).unwrap_err().code(), "stats.bad_binning");
    }
    let bad = chart_json(&data, "A", ChartKind::Histogram, Some(BinRule::FixedCount { k: 0 })).unwrap_err();
    assert_eq!(bad.code(), "stats.bad_binning");
    data.digest = Digest::TOMBSTONE;
    assert_eq!(build_chart(&data, "A", ChartKind::Trend, None).unwrap_err().code(), "report.chart_series_invalid");
}

#[test]
fn marker_and_piece_identity_survive_a_bit_exact_round_trip() {
    let mut data = fixture(&[-0.0, 1.0, -1.0]);
    let entries = &mut data.chars[0].entries;
    entries[0].piece = ("P:a".into(), "b".into());
    entries[1].piece = ("P".into(), "a:b".into());
    entries[0].outcome = "INDETERMINATE".into();
    entries[2].outcome = "CONFORMS".into();
    entries[2].piece = ("long".repeat(100), "r".into());
    let value = chart_json(&data, "A", ChartKind::Trend, None).unwrap();
    let wire = fid_canon::to_canonical_bytes(&value).unwrap();
    let points = parse(&wire).unwrap().series.points;
    assert_eq!(points[0].markers, vec![Marker::Indeterminate]);
    assert_eq!(points[0].y.to_bits(), (-0.0_f64).to_bits());
    assert_ne!(points[0].piece, points[1].piece);
    assert!(points[2].piece.as_deref().is_some_and(|p| p.starts_with("sha256:")));
    assert!(points[2].markers.is_empty()); // below LSL, but decision is CONFORMS
}
