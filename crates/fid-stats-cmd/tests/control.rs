//! RPT.STATS.SPC.CHART. The same fixture drives the CLI, MCP, kernel and
//! replay paths. Reference lines are compared as IEEE bits.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::{digest, parse, to_canonical_bytes, CValue};
use fid_chart_series::{ChartSeries, Marker, RefKind, ReviewStatus, SeriesKind, SeriesStatus, UnverifiedRef};
use fid_stats::{compute_limits, ChartType, ComputeLimits, LimitsOrInsufficient, Lines, SubgroupMode};
use fid_stats_cmd::{
    control::{build_control_chart, control_json, ControlError, CHART_ALGORITHM},
    dataset::{Candidate, Column, ExclusionReason, Materialised, Reading, Snapshot},
    dispatch::{StatsSession, WriteContext},
    freeze::FrozenStore,
};
use fid_types::Digest;

const ID: &str = "019b0000-0000-7000-8000-000000000001";
const FROZEN: &str = "019b0000-0000-7000-8000-000000000002";
const BASE: &str = include_str!("../../../fixtures/rpt/stats/spc_xbar_r_25x5/values.csv");
const TAIL: &str = include_str!("../../../fixtures/rpt/stats/control_chart/spc_xbar_r_30x5_tail.csv");

fn sample(count: usize) -> Snapshot {
    let mut s = Snapshot::default();
    s.project.heads.insert("P".into(), Digest::from_bytes([7; 32]));
    s.project.columns.insert("C1".into(), Column::new("C1", "length", "mm"));
    for (i, raw) in BASE.lines().chain(TAIL.lines()).flat_map(|row| row.split(',')).take(count).enumerate() {
        let run = format!("r{}", i / 5);
        s.runs.insert(run.clone());
        let reading = Reading::new(&format!("v{i}"), "P", &run, raw.parse().unwrap(), "length", "mm");
        let mut c = Candidate::new("C1", reading);
        c.part_sequence = Some(i as i64);
        s.project.records.push(c);
    }
    s
}

fn saved(s: &Snapshot) -> StatsSession {
    let mut session = StatsSession::default();
    session
        .invoke_cli(
            s,
            &["save-dataset", "--name", "SPC", "--runs", "all", "--order", "part-sequence", "--json"],
            Some(WriteContext { principal: "operator", new_id: ID }),
        )
        .unwrap();
    session
}

fn request() -> ComputeLimits<'static> {
    ComputeLimits {
        dataset: ID,
        characteristic: "C1",
        chart: ChartType::XbarR,
        subgrouping: SubgroupMode::FixedSize(5),
        min_subgroups: None,
    }
}

fn frozen() -> (StatsSession, Materialised) {
    let s = sample(125);
    let mut session = saved(&s);
    let data = session.read(&s, ID).unwrap();
    session.frozen.freeze(&data.reader(ID), &request(), None, FROZEN, "operator").unwrap();
    (session, data)
}

fn check_lines(series: &ChartSeries, expected: Lines) {
    let actual: Vec<_> = series.ref_lines.iter().map(|l| (l.kind, l.value.to_bits())).collect();
    assert_eq!(
        actual,
        [
            (RefKind::Centre, expected.centre.to_bits()),
            (RefKind::Lcl, expected.lcl.to_bits()),
            (RefKind::Ucl, expected.ucl.to_bits()),
        ]
    );
}

#[test]
fn surfaces_agree_with_kernel_and_emit_canonical_series() {
    let s = sample(125);
    let mut session = saved(&s);
    let data = session.read(&s, ID).unwrap();
    let req = request();
    let cli = session
        .invoke_cli(
            &s,
            &[
                "build-control-chart",
                "--dataset",
                ID,
                "--char",
                "C1",
                "--chart",
                "xbar-r",
                "--subgroup",
                "fixed:5",
                "--json",
            ],
            None,
        )
        .unwrap();
    let params = format!(r#"{{"dataset":"{ID}","char":"C1","chart":"xbar-r","subgroup":"fixed:5"}}"#);
    assert_eq!(cli, session.invoke_mcp(&s, "stats_build_control_chart", params.as_bytes(), None).unwrap());
    let CValue::Obj(result) = parse(&cli).unwrap() else { panic!("chart response") };
    let chart = build_control_chart(&session, &data, &req, None, false).unwrap();
    let limits = compute_limits(&data.reader(ID), &req).unwrap();
    let LimitsOrInsufficient::Values(v) = limits.values else { panic!("sample too small") };
    check_lines(&chart.location, v.location);
    check_lines(&chart.dispersion, v.dispersion);
    for (key, series) in [("location", &chart.location), ("dispersion", &chart.dispersion)] {
        assert_eq!(to_canonical_bytes(&result[key]).unwrap(), fid_chart_series::to_canonical_bytes(series).unwrap());
        assert_eq!(series.points.len(), 25);
        assert_eq!(series.status, SeriesStatus::Ok);
        assert_eq!(series.provenance.dataset_digest, data.digest);
        assert_eq!(series.provenance.algorithm, CHART_ALGORITHM);
        assert_eq!(series.provenance.kernel_version, limits.kernel_version);
        assert_eq!(series.provenance.constants, ["spc.constants.normal@1.0.0"]);
        assert_eq!(
            series.provenance.unverified,
            [
                UnverifiedRef::Constants("spc.constants.normal@1.0.0".into()),
                UnverifiedRef::RuleSet { set_id: "beyond_limits".into(), set_version: 1 },
            ]
        );
    }
    assert_eq!(chart.location.kind, SeriesKind::ControlXbar);
    assert_eq!(chart.dispersion.kind, SeriesKind::ControlR);
    assert!(chart.violations.is_empty());
}

#[test]
fn later_point_is_flagged_only_against_the_frozen_baseline_and_replays_exactly() {
    let (session, baseline) = frozen();
    let extended = session.read(&sample(150), ID).unwrap();
    assert_ne!(baseline.digest, extended.digest);
    let chart = build_control_chart(&session, &extended, &request(), None, false).unwrap();
    let fixed = session.frozen.active_limits("C1", ChartType::XbarR).unwrap();
    let LimitsOrInsufficient::Values(v) = &fixed.limits.values else { panic!("no limits") };
    check_lines(&chart.location, v.location);
    check_lines(&chart.dispersion, v.dispersion);
    for series in [&chart.location, &chart.dispersion] {
        assert_eq!(series.provenance.frozen_limits.as_deref(), Some(FROZEN));
        assert_eq!(series.provenance.dataset_digest, extended.digest);
        assert_eq!(series.points.len(), 30);
    }
    assert_eq!(chart.location.points[29].y, 102.375);
    assert_eq!(
        chart.location.points[29].markers,
        [Marker::RuleViolation {
            set_id: "beyond_limits".into(),
            set_version: 1,
            rule_id: "1".into(),
            review: ReviewStatus::Unverified,
        }]
    );
    assert_eq!(chart.violations.len(), 1);
    assert_eq!(chart.violations[0].1.index, 29);
    let report = |session: &StatsSession, ignore| {
        digest(&control_json(session, &extended, &request(), None, ignore).unwrap()).unwrap()
    };
    let mut replay = StatsSession {
        frozen: FrozenStore::replay_exact(&baseline.reader(ID), session.frozen.journal()).unwrap(),
        ..StatsSession::default()
    };
    assert_eq!(report(&replay, false), report(&session, false));
    replay.frozen.unfreeze("C1", ChartType::XbarR, "operator").unwrap();
    assert_ne!(report(&replay, false), report(&session, false));
    assert_eq!(report(&replay, false), report(&session, true));
    let live = build_control_chart(&session, &extended, &request(), None, true).unwrap();
    assert!(live.violations.is_empty());
    assert_eq!(live.location.provenance.frozen_limits, None);
}

#[test]
fn incompatible_frozen_group_size_or_unit_is_never_relabelled() {
    let (session, mut data) = frozen();
    let req = ComputeLimits { subgrouping: SubgroupMode::FixedSize(4), ..request() };
    assert_eq!(build_control_chart(&session, &data, &req, None, false), Err(ControlError::FrozenSubgroupMismatch));
    assert!(build_control_chart(&session, &data, &req, None, true).is_ok());
    data.chars[0].unit = "in".into();
    assert_eq!(build_control_chart(&session, &data, &request(), None, false), Err(ControlError::FrozenUnitMismatch));
}

#[test]
fn short_samples_keep_points_and_exclusions_but_do_not_evaluate_rules() {
    let s = sample(52);
    let session = saved(&s);
    let mut data = session.read(&s, ID).unwrap();
    data.chars[0].excluded.push(("x".into(), ExclusionReason::User));
    let chart = build_control_chart(&session, &data, &request(), Some("nelson@1"), false).unwrap();
    for series in [&chart.location, &chart.dispersion] {
        assert_eq!(series.status, SeriesStatus::InsufficientData);
        assert_eq!(series.points.len(), 10);
        assert!(series.points.iter().all(|p| p.markers.is_empty()));
        assert!(series.ref_lines.is_empty());
        assert_eq!(series.provenance.unverified.len(), 1);
        assert_eq!(
            series.provenance.excluded.iter().map(|e| (e.source_index, e.reason.as_str())).collect::<Vec<_>>(),
            [(50, "INCOMPLETE_SUBGROUP"), (51, "INCOMPLETE_SUBGROUP"), (52, "USER")]
        );
    }
    let (frozen, _) = frozen();
    let with_baseline = build_control_chart(&frozen, &data, &request(), None, false).unwrap();
    assert_eq!(with_baseline.location.status, SeriesStatus::Ok);
    assert_eq!(with_baseline.location.ref_lines.len(), 3);
    data.chars[0].entries.clear();
    let empty = build_control_chart(&session, &data, &request(), None, false).unwrap();
    assert!(empty.location.points.is_empty() && empty.dispersion.points.is_empty());
}

#[test]
fn panel_specific_rules_and_moving_range_alignment() {
    let (session, data) = frozen();
    let req = ComputeLimits { chart: ChartType::XbarS, subgrouping: SubgroupMode::ByPiece(5), ..request() };
    let chart = build_control_chart(&session, &data, &req, Some("western_electric@1"), false).unwrap();
    assert_eq!(chart.dispersion.kind, SeriesKind::ControlS);
    assert_eq!(chart.dispersion.points[0].y, 1.);
    assert!(chart.location.points[0].piece.is_some());
    for (panel, set) in [(&chart.location, "western_electric"), (&chart.dispersion, "beyond_limits")] {
        assert_eq!(panel.provenance.frozen_limits, None);
        assert!(panel.provenance.unverified.contains(&UnverifiedRef::RuleSet { set_id: set.into(), set_version: 1 }));
    }
    let req = ComputeLimits { chart: ChartType::Imr, subgrouping: SubgroupMode::Individuals, ..request() };
    let chart = build_control_chart(&session, &data, &req, None, false).unwrap();
    assert_eq!(chart.location.kind, SeriesKind::ControlI);
    assert_eq!(chart.dispersion.kind, SeriesKind::ControlMr);
    assert_eq!((chart.location.points.len(), chart.dispersion.points.len()), (125, 124));
    assert_eq!(chart.location.points[0].record.as_deref(), Some("v0"));
    assert_eq!(chart.dispersion.points[0].x, chart.location.points[1].x);
    assert_eq!(chart.dispersion.points[0].y, 2.);
}

#[test]
fn dispersion_uses_the_default_rule_even_when_location_uses_nelson() {
    let (session, _) = frozen();
    let mut source = sample(5);
    // A single new group centred on the baseline with range 20 mm.
    for (sample, value) in source.project.records.iter_mut().zip([90., 110., 100., 110., 90.]) {
        sample.value = Some(value);
    }
    let data = session.read(&source, ID).unwrap();
    let chart = build_control_chart(&session, &data, &request(), Some("nelson@1"), false).unwrap();
    assert!(chart.location.points[0].markers.is_empty());
    assert_eq!(chart.dispersion.points[0].markers.len(), 1);
    assert_eq!(chart.violations.len(), 1);
    assert_eq!(chart.violations[0].0, SeriesKind::ControlR);
    assert_eq!(chart.violations[0].1.set_id, "beyond_limits");
}

#[test]
fn impossible_requests_fail_closed() {
    let (session, mut data) = frozen();
    let req = request();
    for rule in ["unknown@1", "nelson", "nelson@01", "beyond_limits@2"] {
        assert_eq!(control_json(&session, &data, &req, Some(rule), false).unwrap_err().code(), "stats.ruleset_invalid");
    }
    let missing = ComputeLimits { characteristic: "missing", ..req };
    let large = ComputeLimits { subgrouping: SubgroupMode::FixedSize(26), ..req };
    assert_eq!(control_json(&session, &data, &missing, None, false).unwrap_err().code(), "stats.char_not_in_dataset");
    assert_eq!(
        control_json(&session, &data, &large, None, false).unwrap_err().code(),
        "stats.subgroup_size_unsupported"
    );
    data.chars[0].entries[0].value = f64::NAN;
    assert_eq!(control_json(&session, &data, &req, None, false).unwrap_err().code(), "stats.non_finite");
}
